//! Unified in-process session runtime. One worker owns one emulator backend;
//! every frontend talks to it through the same public API.

use retro_api::*;
use retro_platform::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventFilter {
    pub include_cpu: bool,
    pub include_memory: bool,
    pub include_framebuffer: bool,
    pub include_terminal: bool,
    pub include_debugger: bool,
    pub include_metrics: bool,
    pub include_lifecycle: bool,
}

impl Default for EventFilter {
    fn default() -> Self {
        Self {
            include_cpu: true,
            include_memory: true,
            include_framebuffer: true,
            include_terminal: true,
            include_debugger: true,
            include_metrics: true,
            include_lifecycle: true,
        }
    }
}

impl EventFilter {
    fn matches(&self, payload: &SessionEventPayload) -> bool {
        match payload {
            SessionEventPayload::CpuState { .. } => self.include_cpu,
            SessionEventPayload::MemoryChanged { .. } => self.include_memory,
            SessionEventPayload::FramebufferUpdated { .. } => self.include_framebuffer,
            SessionEventPayload::TerminalOutput { .. } => self.include_terminal,
            SessionEventPayload::BreakpointHit { .. }
            | SessionEventPayload::WatchpointHit { .. } => self.include_debugger,
            SessionEventPayload::Metrics { .. } => self.include_metrics,
            SessionEventPayload::StateChanged { .. }
            | SessionEventPayload::Stopped { .. }
            | SessionEventPayload::CapabilitiesChanged { .. }
            | SessionEventPayload::Resynced { .. }
            | SessionEventPayload::Terminated => self.include_lifecycle,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

struct QueueInner {
    messages: VecDeque<SubscriptionMessage>,
    capacity: usize,
    closed: bool,
    first_event_seq: Option<u64>,
}

enum PushOutcome {
    Pushed,
    Closed,
    Overflow { from_seq: u64, to_seq: u64 },
}

struct SubQueue {
    inner: Mutex<QueueInner>,
    cv: Condvar,
}

impl SubQueue {
    fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(QueueInner {
                messages: VecDeque::new(),
                capacity: capacity.max(2),
                closed: false,
                first_event_seq: None,
            }),
            cv: Condvar::new(),
        }
    }

    fn close(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.closed = true;
            self.cv.notify_all();
        }
    }

    fn push_resync(&self, msg: SubscriptionMessage) {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return;
        }
        inner.messages.clear();
        inner.first_event_seq = None;
        inner.messages.push_back(msg);
        self.cv.notify_one();
    }

    fn reset_with_lag_and_resync(&self, from_seq: u64, to_seq: u64, resync: SubscriptionMessage) {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return;
        }
        inner.messages.clear();
        inner
            .messages
            .push_back(SubscriptionMessage::Lagged { from_seq, to_seq });
        inner.messages.push_back(resync);
        inner.first_event_seq = None;
        self.cv.notify_all();
    }

    fn push_event(&self, event: SessionEvent) -> PushOutcome {
        let seq = event.seq;
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return PushOutcome::Closed;
        }
        let is_coalescible = matches!(
            event.payload,
            SessionEventPayload::FramebufferUpdated { .. }
        );
        if is_coalescible {
            if let Some(pos) = inner.messages.iter().rposition(|m| {
                matches!(
                    m,
                    SubscriptionMessage::Event(SessionEvent {
                        payload: SessionEventPayload::FramebufferUpdated { .. },
                        ..
                    })
                )
            }) {
                // Remove the older frame and append the newest at the back so
                // sequence numbers remain monotonic relative to other events.
                inner.messages.remove(pos);
                inner.messages.push_back(SubscriptionMessage::Event(event));
                inner.first_event_seq = inner.messages.iter().find_map(|m| match m {
                    SubscriptionMessage::Event(e) => Some(e.seq),
                    _ => None,
                });
                self.cv.notify_one();
                return PushOutcome::Pushed;
            }
        }
        if inner.messages.len() >= inner.capacity {
            let from_seq = inner.first_event_seq.unwrap_or(seq);
            inner.messages.clear();
            inner.first_event_seq = None;
            return PushOutcome::Overflow {
                from_seq,
                to_seq: seq,
            };
        }
        if inner.first_event_seq.is_none() {
            inner.first_event_seq = Some(seq);
        }
        inner.messages.push_back(SubscriptionMessage::Event(event));
        self.cv.notify_one();
        PushOutcome::Pushed
    }

    fn wait_timeout(
        &self,
        timeout: Duration,
    ) -> Result<SubscriptionMessage, SubscriptionWaitError> {
        let deadline = Instant::now() + timeout;
        let mut inner = self.inner.lock().unwrap();
        loop {
            if let Some(msg) = self.pop_locked(&mut inner) {
                return Ok(msg);
            }
            if inner.closed {
                return Err(SubscriptionWaitError::Closed);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(SubscriptionWaitError::Timeout);
            }
            let remaining = deadline - now;
            let (guard, _) = self.cv.wait_timeout(inner, remaining).unwrap();
            inner = guard;
        }
    }

    fn pop_locked(&self, inner: &mut QueueInner) -> Option<SubscriptionMessage> {
        let msg = inner.messages.pop_front()?;
        if matches!(msg, SubscriptionMessage::Event(_)) {
            inner.first_event_seq = inner.messages.iter().find_map(|m| match m {
                SubscriptionMessage::Event(e) => Some(e.seq),
                _ => None,
            });
        }
        Some(msg)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubscriptionWaitError {
    Timeout,
    Closed,
}

pub struct Subscription {
    queue: Arc<SubQueue>,
}

impl Subscription {
    pub fn recv(&self) -> SubscriptionMessage {
        loop {
            let mut inner = self.queue.inner.lock().unwrap();
            if let Some(msg) = self.queue.pop_locked(&mut inner) {
                return msg;
            }
            if inner.closed {
                return SubscriptionMessage::Closed;
            }
            let guard = self.queue.cv.wait(inner).unwrap();
            drop(guard);
        }
    }

    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<SubscriptionMessage, SubscriptionWaitError> {
        self.queue.wait_timeout(timeout)
    }

    pub fn try_recv(&self) -> Option<SubscriptionMessage> {
        let mut inner = self.queue.inner.lock().unwrap();
        self.queue.pop_locked(&mut inner)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.queue.close();
    }
}

#[derive(Clone)]
struct Client {
    session_id: SessionId,
    tx: Sender<WorkerMessage>,
    next_id: Arc<AtomicU64>,
}

impl Client {
    fn next_command_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn command(
        &self,
        token: Option<u64>,
        command: SessionCommand,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<SessionResponse, SessionError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        let command_id = self.next_command_id();
        self.tx
            .send(WorkerMessage::Command {
                token,
                command_id,
                command: Box::new(command),
                cancel,
                reply: reply_tx,
            })
            .map_err(|_| SessionError::SessionTerminated {
                session_id: self.session_id.clone(),
            })?;
        reply_rx
            .recv()
            .map_err(|_| SessionError::SessionTerminated {
                session_id: self.session_id.clone(),
            })?
    }

    fn subscribe(
        &self,
        filter: EventFilter,
        capacity: usize,
    ) -> Result<Subscription, SessionError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerMessage::Subscribe {
                filter,
                capacity,
                reply: reply_tx,
            })
            .map_err(|_| SessionError::SessionTerminated {
                session_id: self.session_id.clone(),
            })?;
        reply_rx
            .recv()
            .map_err(|_| SessionError::SessionTerminated {
                session_id: self.session_id.clone(),
            })?
    }
}

struct Subscriber {
    queue: Arc<SubQueue>,
    filter: EventFilter,
}

type WatchpointBefore = (usize, u64, String, usize, Option<Vec<u8>>);

enum ConditionStop {
    Hit(ExecutionDelta),
    Failed(SessionError),
}

struct ActiveRun {
    reply: Sender<Result<SessionResponse, SessionError>>,
    request: RunRequest,
    cancel: Option<Arc<AtomicBool>>,
    start_position: ExecutionPosition,
    skip_first_breakpoint: bool,
    target_cycles: Option<u64>,
}

enum WorkerMessage {
    Command {
        token: Option<u64>,
        command_id: u64,
        command: Box<SessionCommand>,
        cancel: Option<Arc<AtomicBool>>,
        reply: Sender<Result<SessionResponse, SessionError>>,
    },
    Admin {
        token: u64,
        action: AdminAction,
        reply: Sender<Result<Option<u64>, SessionError>>,
    },
    Subscribe {
        filter: EventFilter,
        capacity: usize,
        reply: Sender<Result<Subscription, SessionError>>,
    },
    OwnerDisconnected {
        token: u64,
    },
    Shutdown {
        reply: Option<Sender<()>>,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum AdminAction {
    Pause,
    Reset,
    Terminate,
    RecoverOwner,
    GrantOwner,
    TransferOwner,
    RevokeOwner,
}

struct Worker {
    session_id: SessionId,
    manager: Arc<ManagerInner>,
    platform: PlatformId,
    machine_config: MachineConfigId,
    architecture: ArchitectureId,
    backend_id: BackendId,
    backend_version: String,
    backend: Box<dyn BackendSession>,
    arch: Option<Arc<dyn ArchitectureAdapter>>,
    settings: SessionSettings,
    state: SessionState,
    revision: u64,
    seq: u64,
    owner: Option<u64>,
    admin: u64,
    next_owner_token: u64,
    breakpoints: Vec<BreakpointView>,
    next_breakpoint_id: u64,
    watchpoints: Vec<WatchpointView>,
    next_watchpoint_id: u64,
    subscribers: Vec<Subscriber>,
    position: ExecutionPosition,
    halted: bool,
    program_sha256: Option<String>,
    debug_symbols: Option<DebugSymbols>,
    active_run: Option<ActiveRun>,
    shutdown: bool,
    last_cpu_emit_instruction: u64,
    memory_observe: Vec<(MemorySubscription, Vec<u8>, u64)>,
    cpu_halted: bool,
}

impl Worker {
    fn info(&self) -> SessionInfo {
        SessionInfo {
            session_id: self.session_id.clone(),
            platform: self.platform.clone(),
            machine_config: self.machine_config.clone(),
            architecture: self.architecture.clone(),
            backend: self.backend_id.clone(),
            backend_version: self.backend_version.clone(),
            state: self.state,
            revision: self.revision,
            capabilities: self.backend.capabilities(),
            program_sha256: self.program_sha256.clone(),
        }
    }

    fn position_update(&mut self, delta: &ExecutionDelta) {
        self.position = delta.position.clone();
        self.halted = delta.halted;
        self.cpu_halted = delta.halted;
    }

    fn execution_state(&mut self) -> Option<ExecutionState> {
        self.backend.execution().map(|e| e.state())
    }

    fn sync_position_from_backend(&mut self) {
        if let Some(state) = self.execution_state() {
            self.position = state.position;
            self.halted = state.halted;
            self.cpu_halted = state.halted;
        }
    }

    fn current_pc(&mut self) -> Option<u64> {
        self.backend.cpu().and_then(|cpu| cpu.pc().ok())
    }

    fn cpu_state(&mut self) -> Result<CpuStateView, SessionError> {
        check_capability(&self.backend.capabilities(), CapabilityKind::CpuInspection)?;
        self.backend
            .cpu()
            .ok_or(SessionError::UnsupportedCapability {
                capability: CapabilityKind::CpuInspection,
            })?
            .cpu_state()
    }

    fn read_memory(
        &mut self,
        space: &str,
        address: u64,
        length: usize,
    ) -> Result<MemoryView, SessionError> {
        check_capability(
            &self.backend.capabilities(),
            CapabilityKind::MemoryInspection,
        )?;
        let bytes = self
            .backend
            .memory()
            .ok_or(SessionError::UnsupportedCapability {
                capability: CapabilityKind::MemoryInspection,
            })?
            .read_memory(space, address, length)?;
        Ok(MemoryView {
            space: space.to_owned(),
            address,
            bytes,
            revision: self.revision,
        })
    }

    fn resync_snapshot(
        &mut self,
    ) -> (
        SessionInfo,
        Option<CpuStateView>,
        Option<MemoryView>,
        Option<FrameBuffer>,
    ) {
        let info = self.info();
        let catalog = info.capabilities.clone();
        let cpu = if catalog.has_available(CapabilityKind::CpuInspection) {
            self.backend.cpu().and_then(|c| c.cpu_state().ok())
        } else {
            None
        };
        let memory = if catalog.has_available(CapabilityKind::MemoryInspection) {
            let space = catalog.memory_spaces.first().cloned();
            match space {
                Some(space) if space.readable && space.size > 0 => {
                    let len = space.size.min(4096) as usize;
                    self.backend
                        .memory()
                        .and_then(|m| m.read_memory(&space.id, 0, len).ok())
                        .map(|bytes| MemoryView {
                            space: space.id,
                            address: 0,
                            bytes,
                            revision: self.revision,
                        })
                }
                _ => None,
            }
        } else {
            None
        };
        let frame = if catalog.has_available(CapabilityKind::Framebuffer) {
            self.backend.display().and_then(|d| d.framebuffer())
        } else {
            None
        };
        (info, cpu, memory, frame)
    }

    fn make_resync(&mut self) -> SubscriptionMessage {
        let (info, cpu, memory, frame) = self.resync_snapshot();
        SubscriptionMessage::Resync {
            info,
            cpu,
            memory,
            frame,
            seq: self.seq,
        }
    }

    fn send_resync_to(&mut self, idx: usize, lag: Option<(u64, u64)>) {
        if idx >= self.subscribers.len() {
            return;
        }
        let resync = self.make_resync();
        let queue = self.subscribers[idx].queue.clone();
        if let Some((from_seq, to_seq)) = lag {
            queue.reset_with_lag_and_resync(from_seq, to_seq, resync);
        } else {
            queue.push_resync(resync);
        }
    }

    fn emit(&mut self, payload: SessionEventPayload, frame: Option<FrameBuffer>) {
        self.seq += 1;
        let event = SessionEvent {
            session_id: self.session_id.clone(),
            seq: self.seq,
            revision: self.revision,
            payload,
            frame,
        };
        let mut overflow = Vec::new();
        let mut dead = Vec::new();
        for (idx, sub) in self.subscribers.iter().enumerate() {
            if !sub.filter.matches(&event.payload) {
                continue;
            }
            match sub.queue.push_event(event.clone()) {
                PushOutcome::Pushed => {}
                PushOutcome::Closed => dead.push(idx),
                PushOutcome::Overflow { from_seq, to_seq } => {
                    overflow.push((idx, from_seq, to_seq))
                }
            }
        }
        for (idx, from_seq, to_seq) in overflow {
            self.send_resync_to(idx, Some((from_seq, to_seq)));
        }
        for idx in dead.into_iter().rev() {
            self.subscribers.remove(idx);
        }
    }

    fn emit_cpu(&mut self) {
        if !self
            .backend
            .capabilities()
            .has_available(CapabilityKind::CpuInspection)
        {
            return;
        }
        if let Ok(state) = self.cpu_state() {
            self.emit(SessionEventPayload::CpuState { state }, None);
        }
    }

    fn collect_backend_io(&mut self) {
        let catalog = self.backend.capabilities();
        let terminal = if catalog.has_available(CapabilityKind::TerminalIo) {
            self.backend
                .terminal()
                .map(|t| t.take_terminal_output())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if !terminal.is_empty() && self.settings.observation.terminal {
            self.emit(
                SessionEventPayload::TerminalOutput { bytes: terminal },
                None,
            );
        }
        if self.settings.observation.framebuffer
            && catalog.has_available(CapabilityKind::Framebuffer)
        {
            if let Some(update) = self
                .backend
                .display()
                .and_then(|d| d.take_framebuffer_update())
            {
                let metadata = update.metadata.clone();
                self.emit(
                    SessionEventPayload::FramebufferUpdated { metadata },
                    Some(update),
                );
            }
        }
    }

    fn emit_stop(&mut self, reason: StopReason) {
        let position = self.position.clone();
        self.emit(
            SessionEventPayload::Stopped {
                reason,
                position,
                revision: self.revision,
            },
            None,
        );
        if matches!(self.settings.observation.cpu, CpuObservation::OnStop) {
            self.emit_cpu();
        }
        self.collect_backend_io();
    }

    fn emit_state(&mut self) {
        let state = self.state;
        let revision = self.revision;
        self.emit(SessionEventPayload::StateChanged { state, revision }, None);
    }

    fn has_breakpoint_at(&self, pc: u64) -> Option<&BreakpointView> {
        self.breakpoints
            .iter()
            .find(|bp| bp.spec.enabled && bp.spec.address == pc)
    }

    fn check_condition(&mut self, condition: &RunCondition) -> Result<bool, SessionError> {
        match condition {
            RunCondition::PcEquals { address } => Ok(self.current_pc() == Some(*address)),
            RunCondition::RegisterEquals { register_id, value } => {
                let state = self.cpu_state()?;
                Ok(state
                    .registers
                    .iter()
                    .find(|r| &r.id == register_id)
                    .map(|r| r.value == *value)
                    .unwrap_or(false))
            }
            RunCondition::MemoryEquals {
                space,
                address,
                bytes,
            } => {
                let view = self.read_memory(space, *address, bytes.len())?;
                Ok(view.bytes == *bytes)
            }
        }
    }

    fn watchpoint_snapshot(&mut self) -> Vec<WatchpointBefore> {
        if self.watchpoints.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (idx, wp) in self.watchpoints.iter().enumerate() {
            if !wp.spec.enabled {
                continue;
            }
            let old = self.backend.memory().and_then(|m| {
                m.read_memory(&wp.spec.space, wp.spec.address, wp.spec.length)
                    .ok()
            });
            out.push((idx, wp.id, wp.spec.space.clone(), wp.spec.length, old));
        }
        out
    }

    fn check_watchpoints(
        &mut self,
        before: Vec<WatchpointBefore>,
    ) -> Result<Option<WatchpointView>, SessionError> {
        for (idx, id, space, len, old) in before {
            let Some(wp) = self.watchpoints.get(idx).cloned() else {
                continue;
            };
            if !wp.spec.enabled || !wp.spec.on_write {
                continue;
            }
            let readable = self
                .backend
                .memory()
                .and_then(|m| m.read_memory(&space, wp.spec.address, len).ok());
            // A range that cannot be read before or after the instruction did
            // not change. Treating a failed read as an empty write made every
            // unmapped watchpoint fire on the first step.
            let changed = match (&old, &readable) {
                (None, None) => false,
                (Some(before), Some(after)) => before != after,
                _ => true,
            };
            if changed {
                let new = readable.unwrap_or_default();
                let pc = self.current_pc().unwrap_or(0);
                let position = self.position.clone();
                self.emit(
                    SessionEventPayload::WatchpointHit {
                        watchpoint_id: id,
                        space,
                        address: wp.spec.address,
                        old,
                        new,
                        pc,
                        position,
                    },
                    None,
                );
                return Ok(Some(wp));
            }
        }
        Ok(None)
    }

    fn observe_after_step(&mut self) {
        let inst = self.position.instructions;
        match self.settings.observation.cpu.clone() {
            CpuObservation::EveryInstructions(n)
                if n > 0 && inst >= self.last_cpu_emit_instruction + n =>
            {
                self.last_cpu_emit_instruction = inst;
                self.emit_cpu();
            }
            CpuObservation::EveryCycles(n)
                if n > 0 && self.position.virtual_cycles >= self.last_cpu_emit_instruction + n =>
            {
                self.last_cpu_emit_instruction = self.position.virtual_cycles;
                self.emit_cpu();
            }
            _ => {}
        }
        self.observe_memory();
        self.collect_backend_io();
    }

    fn observe_memory(&mut self) {
        if self.memory_observe.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        for (sub, last, last_inst) in &mut self.memory_observe {
            let should_check = match sub.every_instructions {
                Some(n) if n > 0 => self.position.instructions >= *last_inst + n,
                _ => true,
            };
            if !should_check {
                continue;
            }
            let bytes = match self
                .backend
                .memory()
                .and_then(|m| m.read_memory(&sub.space, sub.address, sub.length).ok())
            {
                Some(bytes) => bytes,
                None => continue,
            };
            let changed = bytes != *last;
            let trigger_matches = match sub.trigger {
                MemoryTrigger::Change => changed,
                MemoryTrigger::Write => changed,
            };
            if changed && trigger_matches {
                *last = bytes.clone();
                *last_inst = self.position.instructions;
                pending.push((sub.space.clone(), sub.address, bytes));
            }
        }
        for (space, address, bytes) in pending {
            self.emit(
                SessionEventPayload::MemoryChanged {
                    view: MemoryView {
                        space,
                        address,
                        bytes,
                        revision: self.revision,
                    },
                },
                None,
            );
        }
    }

    fn init_memory_observations(&mut self) {
        self.memory_observe.clear();
        for sub in self.settings.observation.memory.clone() {
            let last = self
                .backend
                .memory()
                .and_then(|m| m.read_memory(&sub.space, sub.address, sub.length).ok())
                .unwrap_or_default();
            self.memory_observe.push((sub, last, 0));
        }
    }

    fn step_one_instruction(
        &mut self,
        skip_breakpoint: bool,
    ) -> Result<
        (
            ExecutionDelta,
            Option<BreakpointView>,
            Option<WatchpointView>,
        ),
        SessionError,
    > {
        check_capability(&self.backend.capabilities(), CapabilityKind::Execution)?;
        if !skip_breakpoint {
            if let Some(pc) = self.current_pc() {
                if let Some(bp) = self.has_breakpoint_at(pc).cloned() {
                    return Ok((ExecutionDelta::default(), Some(bp), None));
                }
            }
        }
        let before = self.watchpoint_snapshot();
        let delta = self
            .backend
            .execution()
            .ok_or(SessionError::UnsupportedCapability {
                capability: CapabilityKind::Execution,
            })?
            .step_instruction()?;
        self.position_update(&delta);
        let wp = self.check_watchpoints(before)?;
        Ok((delta, None, wp))
    }

    /// One halted quantum. `cycles == 1` also checks watchpoints, so a
    /// breakpoint or watchpoint is observed before the next instruction.
    /// A larger budget is only used when no debug stop is armed; otherwise
    /// the backend would execute past the stop inside the chunk.
    fn step_halted_cycles(
        &mut self,
        cycles: u64,
    ) -> Result<Option<(ExecutionDelta, Option<WatchpointView>, bool)>, SessionError> {
        let before = self.position.clone();
        let watched = if cycles <= 1 {
            self.watchpoint_snapshot()
        } else {
            Vec::new()
        };
        let Some(delta) = self
            .backend
            .execution()
            .and_then(|execution| execution.step_cycles(cycles).ok())
        else {
            return Ok(None);
        };
        let stagnant = delta.instructions == 0
            && delta.cycles == 0
            && delta.frames == 0
            && delta.position == before;
        self.position = delta.position.clone();
        self.halted = delta.halted;
        self.cpu_halted = delta.halted;
        let watchpoint = if watched.is_empty() {
            None
        } else {
            self.check_watchpoints(watched)?
        };
        Ok(Some((delta, watchpoint, stagnant)))
    }

    fn halted_quantum(&self, unrestricted: u64) -> u64 {
        if self.debug_stops_armed() {
            1
        } else {
            unrestricted.max(1)
        }
    }

    fn advance_active_chunk(&mut self) {
        let Some(run) = self.active_run.as_ref() else {
            return;
        };
        let request = run.request.clone();
        let budget = match &request {
            RunRequest::ForCycles { budget, .. } => budget.clone(),
            RunRequest::UntilBreakpoint { budget } => budget.clone(),
            RunRequest::UntilCondition { budget, .. } => budget.clone(),
        };
        let batch = self.settings.batch.clone();
        let cancel = run.cancel.clone();
        let target_cycles = run.target_cycles;
        let start_position = run.start_position.clone();
        let mut skip_first = self
            .active_run
            .as_mut()
            .map(|r| r.skip_first_breakpoint)
            .unwrap_or(false);
        let mut completed: Option<(StopReason, ExecutionDelta)> = None;
        let mut instructions_in_chunk = 0u64;
        let mut cycles_in_chunk = 0u64;
        let frames_at_chunk_start = self.position.frames;

        // Check a condition before the first instruction too.
        if let RunRequest::UntilCondition { condition, .. } = &request {
            match self.check_condition(condition) {
                Ok(true) => {
                    completed = Some((StopReason::Condition, self.make_run_delta(&start_position)));
                }
                Ok(false) => {}
                Err(error) => {
                    self.fail_active_run(error);
                    return;
                }
            }
        }

        while completed.is_none() {
            if self.shutdown {
                completed = Some((StopReason::Terminated, ExecutionDelta::default()));
                break;
            }
            if cancel
                .as_ref()
                .map(|c| c.load(Ordering::SeqCst))
                .unwrap_or(false)
            {
                completed = Some((StopReason::Cancelled, self.make_run_delta(&start_position)));
                break;
            }
            if reqwest_budget_exhausted(&self.position, &start_position, &budget, target_cycles) {
                let reason = if let Some(target) = target_cycles {
                    if self.position.virtual_cycles >= target {
                        StopReason::Paused
                    } else {
                        StopReason::BudgetExhausted
                    }
                } else {
                    StopReason::BudgetExhausted
                };
                completed = Some((reason, self.make_run_delta(&start_position)));
                break;
            }
            if instructions_in_chunk >= batch.max_instructions
                || cycles_in_chunk >= batch.max_cycles
                || self.position.frames.saturating_sub(frames_at_chunk_start) >= batch.max_frames
            {
                break;
            }

            // Breakpoint before the next instruction. The first instruction
            // after pausing on a breakpoint is allowed to execute (Continue).
            if !skip_first {
                if let Some(pc) = self.current_pc() {
                    if let Some(bp) = self.has_breakpoint_at(pc).cloned() {
                        self.emit(
                            SessionEventPayload::BreakpointHit {
                                breakpoint_id: bp.id,
                                address: bp.spec.address,
                                pc,
                                position: self.position.clone(),
                                source: bp.spec.source.clone(),
                            },
                            None,
                        );
                        completed =
                            Some((StopReason::Breakpoint, self.make_run_delta(&start_position)));
                        break;
                    }
                }
            }
            skip_first = false;
            if let Some(run) = self.active_run.as_mut() {
                run.skip_first_breakpoint = false;
            }

            // Halted CPU: timers/peripherals may still advance. With a
            // breakpoint or watchpoint armed, advance one cycle at a time so
            // the next loop check happens before that instruction executes.
            if self.halted {
                let quantum = self.halted_quantum(batch.max_cycles.min(10_000));
                match self.step_halted_cycles(quantum) {
                    Ok(Some((delta, watchpoint, stagnant))) => {
                        if stagnant {
                            completed =
                                Some((StopReason::Halted, self.make_run_delta(&start_position)));
                            break;
                        }
                        cycles_in_chunk += delta.cycles.max(1);
                        self.observe_after_step();
                        if watchpoint.is_some() {
                            completed = Some((
                                StopReason::Watchpoint,
                                self.make_run_delta(&start_position),
                            ));
                            break;
                        }
                        if let Some(done) = self.condition_stop(&request, &start_position) {
                            match done {
                                ConditionStop::Hit(delta) => {
                                    completed = Some((StopReason::Condition, delta));
                                    break;
                                }
                                ConditionStop::Failed(error) => {
                                    self.fail_active_run(error);
                                    return;
                                }
                            }
                        }
                        continue;
                    }
                    Ok(None) => {
                        completed =
                            Some((StopReason::Halted, self.make_run_delta(&start_position)));
                        break;
                    }
                    Err(error) => {
                        self.fail_active_run(error);
                        return;
                    }
                }
            }

            let before_position = self.position.clone();
            match self.step_one_instruction(true) {
                Ok((delta, _bp, wp)) => {
                    let stagnant = self.position == before_position
                        && delta.cycles == 0
                        && delta.instructions == 0;
                    if !stagnant {
                        instructions_in_chunk += 1;
                        cycles_in_chunk += delta.cycles.max(1);
                    }
                    self.observe_after_step();
                    if wp.is_some() {
                        completed =
                            Some((StopReason::Watchpoint, self.make_run_delta(&start_position)));
                        break;
                    }
                    if stagnant {
                        if self.halted {
                            // `step_instruction` is a no-op while halted. The
                            // next iteration uses `step_cycles`, which can
                            // still service a halt-wait interrupt.
                            continue;
                        }
                        completed =
                            Some((StopReason::Halted, self.make_run_delta(&start_position)));
                        break;
                    }
                }
                Err(error) => {
                    self.fail_active_run(error);
                    return;
                }
            }
            if let Some(done) = self.condition_stop(&request, &start_position) {
                match done {
                    ConditionStop::Hit(delta) => {
                        completed = Some((StopReason::Condition, delta));
                        break;
                    }
                    ConditionStop::Failed(error) => {
                        self.fail_active_run(error);
                        return;
                    }
                }
            }
        }

        if let Some((reason, delta)) = completed {
            self.finish_active_run(reason, delta);
        }
    }

    fn make_run_delta(&self, start: &ExecutionPosition) -> ExecutionDelta {
        ExecutionDelta {
            position: self.position.clone(),
            instructions: self
                .position
                .instructions
                .saturating_sub(start.instructions),
            cycles: self
                .position
                .virtual_cycles
                .saturating_sub(start.virtual_cycles),
            frames: self.position.frames.saturating_sub(start.frames),
            halted: self.halted,
        }
    }

    fn at_breakpoint(&mut self) -> bool {
        self.current_pc()
            .is_some_and(|pc| self.has_breakpoint_at(pc).is_some())
    }

    fn debug_stops_armed(&self) -> bool {
        self.breakpoints.iter().any(|bp| bp.spec.enabled)
            || self.watchpoints.iter().any(|wp| wp.spec.enabled)
    }

    /// `Ok(true)` when an until-condition run has matched. Errors are returned
    /// to the caller instead of being reported as an exhausted budget.
    fn condition_stop(
        &mut self,
        request: &RunRequest,
        start: &ExecutionPosition,
    ) -> Option<ConditionStop> {
        let RunRequest::UntilCondition { condition, .. } = request else {
            return None;
        };
        match self.check_condition(condition) {
            Ok(true) => Some(ConditionStop::Hit(self.make_run_delta(start))),
            Ok(false) => None,
            Err(error) => Some(ConditionStop::Failed(error)),
        }
    }

    fn finish_active_run(&mut self, reason: StopReason, delta: ExecutionDelta) {
        if let Some(run) = self.active_run.take() {
            if self.state != SessionState::Terminated {
                self.state = SessionState::Paused;
                self.revision += 1;
                self.emit_state();
            }
            let pc = self.current_pc().unwrap_or(0);
            let result = RunResult { reason, delta, pc };
            let _ = run.reply.send(Ok(SessionResponse::Run(result)));
            if self.state == SessionState::Paused {
                self.emit_stop(reason);
            }
        }
        if self.state == SessionState::Terminated {
            // Reply already sent; cleanup is finished in terminate.
        }
    }

    fn fail_active_run(&mut self, error: SessionError) {
        if let Some(run) = self.active_run.take() {
            if self.state != SessionState::Terminated {
                self.state = SessionState::Paused;
                self.revision += 1;
                self.emit_state();
                self.emit_stop(StopReason::Paused);
            }
            let _ = run.reply.send(Err(error));
        }
    }

    fn pause_background(&mut self, reason: StopReason) {
        if self.state != SessionState::Running || self.active_run.is_some() {
            return;
        }
        self.state = SessionState::Paused;
        self.revision += 1;
        self.emit_state();
        self.emit_stop(reason);
    }

    fn reap_closed_subscribers(&mut self) {
        self.subscribers.retain(|sub| {
            sub.queue
                .inner
                .lock()
                .map(|inner| !inner.closed)
                .unwrap_or(false)
        });
    }

    fn advance_background_chunk(&mut self) {
        let start_position = self.position.clone();
        let batch = self.settings.batch.clone();
        let mut instructions = 0u64;
        let mut cycles = 0u64;
        while self.state == SessionState::Running
            && self.active_run.is_none()
            && instructions < batch.max_instructions
            && cycles < batch.max_cycles
            && self.position.frames.saturating_sub(start_position.frames) < batch.max_frames
        {
            if self.halted {
                if let Some(pc) = self.current_pc() {
                    if let Some(bp) = self.has_breakpoint_at(pc).cloned() {
                        self.state = SessionState::Paused;
                        self.revision += 1;
                        self.emit_state();
                        self.emit(
                            SessionEventPayload::BreakpointHit {
                                breakpoint_id: bp.id,
                                address: bp.spec.address,
                                pc,
                                position: self.position.clone(),
                                source: bp.spec.source.clone(),
                            },
                            None,
                        );
                        self.emit_stop(StopReason::Breakpoint);
                        break;
                    }
                }
                let quantum = self.halted_quantum(batch.max_cycles.min(10_000));
                match self.step_halted_cycles(quantum) {
                    Ok(Some((delta, watchpoint, stagnant))) => {
                        if stagnant {
                            // The backend cannot advance a halted machine.
                            // Spinning here never returns to the command queue.
                            self.pause_background(StopReason::Halted);
                            break;
                        }
                        cycles += delta.cycles.max(1);
                        self.observe_after_step();
                        if watchpoint.is_some() {
                            self.pause_background(StopReason::Watchpoint);
                            break;
                        }
                        continue;
                    }
                    _ => {
                        self.pause_background(StopReason::Halted);
                        break;
                    }
                }
            }
            if let Some(pc) = self.current_pc() {
                if let Some(bp) = self.has_breakpoint_at(pc).cloned() {
                    self.state = SessionState::Paused;
                    self.revision += 1;
                    self.emit_state();
                    self.emit(
                        SessionEventPayload::BreakpointHit {
                            breakpoint_id: bp.id,
                            address: bp.spec.address,
                            pc,
                            position: self.position.clone(),
                            source: bp.spec.source.clone(),
                        },
                        None,
                    );
                    self.emit_stop(StopReason::Breakpoint);
                    break;
                }
            }
            match self.step_one_instruction(true) {
                Ok((delta, _bp, wp)) => {
                    let stagnant =
                        delta.instructions == 0 && delta.cycles == 0 && delta.frames == 0;
                    if !stagnant {
                        instructions += 1;
                        cycles += delta.cycles;
                    }
                    self.observe_after_step();
                    if wp.is_some() {
                        self.state = SessionState::Paused;
                        self.revision += 1;
                        self.emit_state();
                        self.emit_stop(StopReason::Watchpoint);
                        break;
                    }
                    if stagnant {
                        if self.halted {
                            // The next loop iteration advances peripherals, or
                            // pauses when the backend cannot make progress.
                            continue;
                        }
                        self.pause_background(StopReason::Halted);
                        break;
                    }
                }
                Err(_) => {
                    self.state = SessionState::Paused;
                    self.revision += 1;
                    self.emit_state();
                    self.emit_stop(StopReason::Halted);
                    break;
                }
            }
        }
    }
}

fn reqwest_budget_exhausted(
    position: &ExecutionPosition,
    start: &ExecutionPosition,
    budget: &ExecutionBudget,
    target_cycles: Option<u64>,
) -> bool {
    if let Some(target) = target_cycles {
        if position.virtual_cycles >= target {
            return true;
        }
    }
    if let Some(max) = budget.max_instructions {
        if position.instructions.saturating_sub(start.instructions) >= max {
            return true;
        }
    }
    if let Some(max) = budget.max_cycles {
        if position.virtual_cycles.saturating_sub(start.virtual_cycles) >= max {
            return true;
        }
    }
    if let Some(max) = budget.max_frames {
        if position.frames.saturating_sub(start.frames) >= max {
            return true;
        }
    }
    false
}

impl Worker {
    fn handle_message(&mut self, msg: WorkerMessage) -> bool {
        match msg {
            WorkerMessage::Command {
                token,
                command_id,
                command,
                cancel,
                reply,
            } => {
                let result = self.handle_command(token, *command, cancel, reply.clone());
                match result {
                    Ok((response, deferred)) => {
                        if !deferred {
                            let _ = reply.send(Ok(response));
                        }
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
                let _ = command_id;
                !self.shutdown
            }
            WorkerMessage::Admin {
                token,
                action,
                reply,
            } => {
                let result = self.handle_admin(token, action);
                let _ = reply.send(result);
                !self.shutdown
            }
            WorkerMessage::Subscribe {
                filter,
                capacity,
                reply,
            } => {
                let result = self.handle_subscribe(filter, capacity);
                let _ = reply.send(result);
                true
            }
            WorkerMessage::OwnerDisconnected { token } => {
                if self.owner == Some(token) {
                    self.owner = None;
                    if self.state == SessionState::Running
                        && self.settings.owner_disconnect_policy == OwnerDisconnectPolicy::Pause
                    {
                        self.complete_active_for_non_run(StopReason::Paused);
                        self.state = SessionState::Paused;
                        self.revision += 1;
                        self.emit_state();
                        self.emit_stop(StopReason::Paused);
                    }
                }
                true
            }
            WorkerMessage::Shutdown { reply } => {
                self.shutdown = true;
                if self.state == SessionState::Running {
                    self.complete_active_for_non_run(StopReason::Terminated);
                    self.state = SessionState::Terminated;
                    self.revision += 1;
                    self.emit_state();
                    self.emit(SessionEventPayload::Terminated, None);
                }
                for sub in &self.subscribers {
                    sub.queue.close();
                }
                self.subscribers.clear();
                if let Some(reply) = reply {
                    let _ = reply.send(());
                }
                false
            }
        }
    }

    fn complete_active_for_non_run(&mut self, reason: StopReason) {
        if let Some(run) = self.active_run.take() {
            let delta = self.make_run_delta(&run.start_position);
            let pc = self.current_pc().unwrap_or(0);
            let _ = run
                .reply
                .send(Ok(SessionResponse::Run(RunResult { reason, delta, pc })));
        }
    }

    fn handle_subscribe(
        &mut self,
        filter: EventFilter,
        capacity: usize,
    ) -> Result<Subscription, SessionError> {
        let queue = Arc::new(SubQueue::new(capacity));
        let resync = self.make_resync();
        queue.push_resync(resync);
        self.subscribers.push(Subscriber {
            queue: queue.clone(),
            filter,
        });
        Ok(Subscription { queue })
    }

    fn handle_admin(
        &mut self,
        token: u64,
        action: AdminAction,
    ) -> Result<Option<u64>, SessionError> {
        if token != self.admin {
            return Err(SessionError::NotAdmin {
                session_id: self.session_id.clone(),
            });
        }
        match action {
            AdminAction::Pause => {
                if self.state == SessionState::Running {
                    self.complete_active_for_non_run(StopReason::Paused);
                    self.state = SessionState::Paused;
                    self.revision += 1;
                    self.emit_state();
                    self.emit_stop(StopReason::Paused);
                }
                Ok(None)
            }
            AdminAction::Reset => {
                if self.state == SessionState::Terminated {
                    return Err(SessionError::SessionTerminated {
                        session_id: self.session_id.clone(),
                    });
                }
                self.complete_active_for_non_run(StopReason::Paused);
                self.backend.reset()?;
                self.position = ExecutionPosition::default();
                self.sync_position_from_backend();
                self.state = SessionState::Paused;
                self.revision += 1;
                self.emit_state();
                self.emit_stop(StopReason::Paused);
                self.init_memory_observations();
                self.emit(SessionEventPayload::Resynced { info: self.info() }, None);
                Ok(None)
            }
            AdminAction::Terminate => {
                if self.state != SessionState::Terminated {
                    self.complete_active_for_non_run(StopReason::Terminated);
                    self.state = SessionState::Terminated;
                    self.revision += 1;
                    self.emit_state();
                    self.emit(SessionEventPayload::Terminated, None);
                    self.emit_stop(StopReason::Terminated);
                }
                // Leave the command loop so the backend and thread are dropped.
                // The manager joins or detaches this worker on the way out.
                self.shutdown = true;
                Ok(None)
            }
            AdminAction::RecoverOwner => {
                self.complete_active_for_non_run(StopReason::Paused);
                self.owner = None;
                if self.state == SessionState::Running {
                    self.state = SessionState::Paused;
                    self.revision += 1;
                    self.emit_state();
                    self.emit_stop(StopReason::Paused);
                }
                let token = self.grant_owner_token();
                Ok(Some(token))
            }
            AdminAction::GrantOwner => {
                if self.owner.is_some() {
                    return Err(SessionError::OwnerExists {
                        session_id: self.session_id.clone(),
                    });
                }
                Ok(Some(self.grant_owner_token()))
            }
            AdminAction::TransferOwner => {
                // Invalidate the previous owner without pausing; the new
                // lease immediately controls the still-running session.
                self.owner = None;
                Ok(Some(self.grant_owner_token()))
            }
            AdminAction::RevokeOwner => {
                self.owner = None;
                Ok(None)
            }
        }
    }

    fn grant_owner_token(&mut self) -> u64 {
        self.next_owner_token += 1;
        self.owner = Some(self.next_owner_token);
        self.next_owner_token
    }

    fn handle_command(
        &mut self,
        token: Option<u64>,
        command: SessionCommand,
        cancel: Option<Arc<AtomicBool>>,
        reply: Sender<Result<SessionResponse, SessionError>>,
    ) -> Result<(SessionResponse, bool), SessionError> {
        if self.state == SessionState::Terminated {
            return Err(SessionError::SessionTerminated {
                session_id: self.session_id.clone(),
            });
        }

        let is_owner_command = matches!(
            command,
            SessionCommand::Start
                | SessionCommand::Pause
                | SessionCommand::Reset
                | SessionCommand::Terminate
                | SessionCommand::Step(_)
                | SessionCommand::Run(_)
                | SessionCommand::SetBreakpoint(_)
                | SessionCommand::RemoveBreakpoint { .. }
                | SessionCommand::SetWatchpoint(_)
                | SessionCommand::RemoveWatchpoint { .. }
                | SessionCommand::WriteRegister { .. }
                | SessionCommand::WriteMemory { .. }
                | SessionCommand::RestoreSnapshot(_)
                | SessionCommand::TerminalInput { .. }
                | SessionCommand::Input(_)
        );
        if is_owner_command && token != self.owner {
            return Err(SessionError::NotOwner {
                session_id: self.session_id.clone(),
            });
        }
        if token != self.owner && !is_owner_command && token.is_some() && token != Some(self.admin)
        {
            // A stale owner token can still issue read-only queries, but a
            // malformed token is rejected consistently by treating it as a
            // normal observer (no power beyond read-only).
        }

        match command {
            SessionCommand::GetCapabilities => Ok((
                SessionResponse::Capabilities(self.backend.capabilities()),
                false,
            )),
            SessionCommand::ReadCpu => {
                let state = self.cpu_state()?;
                Ok((SessionResponse::Cpu(state), false))
            }
            SessionCommand::ReadMemory {
                space,
                address,
                length,
            } => {
                let view = self.read_memory(&space, address, length)?;
                Ok((SessionResponse::Memory(view), false))
            }
            SessionCommand::Disassemble {
                space,
                address,
                count,
            } => {
                check_capability(&self.backend.capabilities(), CapabilityKind::Disassembly)?;
                let Some(arch) = self.arch.clone() else {
                    return Err(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::Disassembly,
                    });
                };
                let bytes = self
                    .backend
                    .memory()
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::Disassembly,
                    })?
                    .read_memory(&space, address, count.saturating_mul(4).clamp(16, 4096))?;
                let mut instructions = arch.disassemble(&bytes, address)?;
                for ins in &mut instructions {
                    if let Some(symbols) = &self.debug_symbols {
                        if let Some(entry) = symbols.source_map.iter().find(|entry| {
                            ins.address >= entry.address
                                && ins.address < entry.address + entry.length as u64
                        }) {
                            ins.source = Some(entry.span.clone());
                        }
                    }
                }
                instructions.truncate(count);
                Ok((
                    SessionResponse::Disassembly(DisassemblyView {
                        architecture: self.architecture.clone(),
                        instructions,
                    }),
                    false,
                ))
            }
            SessionCommand::Metrics => {
                let metrics = MetricsView {
                    instructions: self.position.instructions,
                    virtual_cycles: self.position.virtual_cycles,
                    frames: self.position.frames,
                    halted: self.halted,
                };
                Ok((SessionResponse::Metrics(metrics), false))
            }
            SessionCommand::Start => {
                if self.state == SessionState::Terminated {
                    return Err(SessionError::SessionTerminated {
                        session_id: self.session_id.clone(),
                    });
                }
                if self.state == SessionState::Running {
                    return Err(SessionError::InvalidState {
                        state: self.state,
                        message: "session is already running".into(),
                    });
                }
                self.state = SessionState::Running;
                self.revision += 1;
                self.emit_state();
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::Pause => {
                if self.state == SessionState::Running {
                    self.complete_active_for_non_run(StopReason::Paused);
                    self.state = SessionState::Paused;
                    self.revision += 1;
                    self.emit_state();
                    self.emit_stop(StopReason::Paused);
                }
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::Reset => {
                self.complete_active_for_non_run(StopReason::Paused);
                self.backend.reset()?;
                self.position = ExecutionPosition::default();
                self.sync_position_from_backend();
                self.state = SessionState::Paused;
                self.revision += 1;
                self.emit_state();
                self.emit_stop(StopReason::Paused);
                self.init_memory_observations();
                self.emit(SessionEventPayload::Resynced { info: self.info() }, None);
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::Terminate => Err(SessionError::NotAdmin {
                session_id: self.session_id.clone(),
            }),
            SessionCommand::Step(request) => {
                if self.state == SessionState::Running {
                    return Err(SessionError::InvalidState {
                        state: self.state,
                        message: "pause the session before stepping".into(),
                    });
                }
                check_capability(&self.backend.capabilities(), CapabilityKind::Execution)?;
                let delta = self.perform_step_request(&request)?;
                let pc = self.current_pc().unwrap_or(0);
                if let Some(bp) = self.has_breakpoint_at(pc).cloned() {
                    self.emit(
                        SessionEventPayload::BreakpointHit {
                            breakpoint_id: bp.id,
                            address: bp.spec.address,
                            pc,
                            position: self.position.clone(),
                            source: bp.spec.source.clone(),
                        },
                        None,
                    );
                }
                if matches!(self.settings.observation.cpu, CpuObservation::OnStop) {
                    self.emit_cpu();
                }
                self.observe_memory();
                self.collect_backend_io();
                Ok((SessionResponse::Step(delta), false))
            }
            SessionCommand::Run(request) => {
                if self.active_run.is_some() {
                    return Err(SessionError::InvalidState {
                        state: self.state,
                        message: "a bounded run is already active".into(),
                    });
                }
                let start_position = self.position.clone();
                let target_cycles = match &request {
                    RunRequest::ForCycles { cycles, .. } => {
                        Some(self.position.virtual_cycles.saturating_add(*cycles))
                    }
                    _ => None,
                };
                let skip_first_breakpoint = self
                    .current_pc()
                    .and_then(|pc| self.has_breakpoint_at(pc))
                    .is_some();
                if self.state != SessionState::Running {
                    self.state = SessionState::Running;
                    self.revision += 1;
                    self.emit_state();
                }
                self.active_run = Some(ActiveRun {
                    reply,
                    request,
                    cancel: cancel.clone(),
                    start_position,
                    skip_first_breakpoint,
                    target_cycles,
                });
                Ok((SessionResponse::Ack, true))
            }
            SessionCommand::SetBreakpoint(spec) => {
                self.next_breakpoint_id += 1;
                let id = self.next_breakpoint_id;
                self.breakpoints.push(BreakpointView { id, spec });
                Ok((SessionResponse::BreakpointId { id }, false))
            }
            SessionCommand::RemoveBreakpoint { id } => {
                let before = self.breakpoints.len();
                self.breakpoints.retain(|bp| bp.id != id);
                if self.breakpoints.len() == before {
                    return Err(SessionError::InvalidRequest {
                        message: format!("no breakpoint with id {id}"),
                    });
                }
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::ListBreakpoints => Ok((
                SessionResponse::Breakpoints(self.breakpoints.clone()),
                false,
            )),
            SessionCommand::SetWatchpoint(spec) => {
                check_capability(&self.backend.capabilities(), CapabilityKind::Watchpoints)?;
                self.next_watchpoint_id += 1;
                let id = self.next_watchpoint_id;
                self.watchpoints.push(WatchpointView { id, spec });
                Ok((SessionResponse::WatchpointId { id }, false))
            }
            SessionCommand::RemoveWatchpoint { id } => {
                let before = self.watchpoints.len();
                self.watchpoints.retain(|wp| wp.id != id);
                if self.watchpoints.len() == before {
                    return Err(SessionError::InvalidRequest {
                        message: format!("no watchpoint with id {id}"),
                    });
                }
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::WriteRegister { id, value } => {
                check_capability(&self.backend.capabilities(), CapabilityKind::CpuInspection)?;
                self.backend
                    .cpu()
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::CpuInspection,
                    })?
                    .write_register(&id, value)?;
                self.revision += 1;
                if matches!(self.settings.observation.cpu, CpuObservation::OnStop) {
                    self.emit_cpu();
                }
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::WriteMemory {
                space,
                address,
                bytes,
            } => {
                check_capability(
                    &self.backend.capabilities(),
                    CapabilityKind::MemoryInspection,
                )?;
                self.backend
                    .memory()
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::MemoryInspection,
                    })?
                    .write_memory(&space, address, &bytes)?;
                self.revision += 1;
                self.observe_memory();
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::Snapshot => {
                check_capability(&self.backend.capabilities(), CapabilityKind::Snapshots)?;
                let capabilities = self.backend.capabilities();
                let snapshot_desc =
                    capabilities
                        .snapshot
                        .as_ref()
                        .ok_or(SessionError::UnsupportedCapability {
                            capability: CapabilityKind::Snapshots,
                        })?;
                let bytes = self
                    .backend
                    .snapshot()
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::Snapshots,
                    })?
                    .snapshot()?;
                let payload = SnapshotPayload {
                    metadata: SnapshotMetadata {
                        format_version: snapshot_desc.format_version,
                        backend: self.backend_id.clone(),
                        backend_version: self.backend_version.clone(),
                        platform: self.platform.clone(),
                        machine_config: self.machine_config.clone(),
                        architecture: self.architecture.clone(),
                        program_sha256: self.program_sha256.clone(),
                        position: self.position.clone(),
                        revision: self.revision,
                    },
                    bytes,
                };
                Ok((SessionResponse::Snapshot(payload), false))
            }
            SessionCommand::RestoreSnapshot(payload) => {
                if self.state == SessionState::Running {
                    return Err(SessionError::InvalidState {
                        state: self.state,
                        message: "pause the session before restoring a snapshot".into(),
                    });
                }
                check_capability(&self.backend.capabilities(), CapabilityKind::Snapshots)?;
                let capabilities = self.backend.capabilities();
                let expected_format = capabilities
                    .snapshot
                    .as_ref()
                    .map(|s| s.format_version)
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::Snapshots,
                    })?;
                let m = &payload.metadata;
                if m.format_version != expected_format
                    || m.backend != self.backend_id
                    || m.backend_version != self.backend_version
                    || m.platform != self.platform
                    || m.machine_config != self.machine_config
                    || m.architecture != self.architecture
                    || m.program_sha256 != self.program_sha256
                {
                    return Err(SessionError::InvalidRequest {
                        message: "snapshot compatibility metadata does not match this session"
                            .into(),
                    });
                }
                self.backend
                    .snapshot()
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::Snapshots,
                    })?
                    .restore(&payload.bytes)?;
                self.sync_position_from_backend();
                self.state = SessionState::Paused;
                self.revision += 1;
                self.init_memory_observations();
                self.emit_state();
                self.emit(SessionEventPayload::Resynced { info: self.info() }, None);
                for idx in 0..self.subscribers.len() {
                    self.send_resync_to(idx, None);
                }
                self.emit_stop(StopReason::Paused);
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::TerminalInput { bytes } => {
                check_capability(&self.backend.capabilities(), CapabilityKind::TerminalIo)?;
                self.backend
                    .terminal()
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::TerminalIo,
                    })?
                    .terminal_write_input(&bytes)?;
                Ok((SessionResponse::Ack, false))
            }
            SessionCommand::Input(event) => {
                check_capability(&self.backend.capabilities(), CapabilityKind::Input)?;
                self.backend
                    .input()
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::Input,
                    })?
                    .input_event(&event)?;
                Ok((SessionResponse::Ack, false))
            }
        }
    }

    fn perform_step_request(
        &mut self,
        request: &StepRequest,
    ) -> Result<ExecutionDelta, SessionError> {
        match request.unit {
            StepUnit::Instruction => {
                let start = self.position.clone();
                for _ in 0..request.count {
                    if self.position != start && self.at_breakpoint() {
                        break;
                    }
                    let (_delta, _bp, wp) = self.step_one_instruction(true)?;
                    if wp.is_some() || (self.position != start && self.at_breakpoint()) {
                        break;
                    }
                }
                Ok(self.make_run_delta(&start))
            }
            StepUnit::VirtualCycles => {
                let start = self.position.clone();
                let mut guard = 0u64;
                while self
                    .position
                    .virtual_cycles
                    .saturating_sub(start.virtual_cycles)
                    < request.count
                    && guard < request.count.max(1).saturating_mul(32).max(1)
                {
                    guard += 1;
                    if self.position != start && self.at_breakpoint() {
                        break;
                    }
                    if self.halted {
                        let remaining = request.count.saturating_sub(
                            self.position
                                .virtual_cycles
                                .saturating_sub(start.virtual_cycles),
                        );
                        let quantum = self.halted_quantum(remaining);
                        match self.step_halted_cycles(quantum) {
                            Ok(Some((_, watchpoint, stagnant))) => {
                                if stagnant || watchpoint.is_some() {
                                    break;
                                }
                                continue;
                            }
                            _ => break,
                        }
                    }
                    let (_delta, _bp, wp) = self.step_one_instruction(true)?;
                    if wp.is_some() || self.at_breakpoint() {
                        break;
                    }
                }
                Ok(self.make_run_delta(&start))
            }
            StepUnit::Frames => {
                let start = self.position.clone();
                if self.debug_stops_armed() {
                    let target = start.frames.saturating_add(request.count);
                    let mut guard = 0u64;
                    let limit = request.count.saturating_mul(200_000).max(1);
                    while self.position.frames < target && guard < limit {
                        guard += 1;
                        if self.position != start && self.at_breakpoint() {
                            break;
                        }
                        if self.halted {
                            match self.step_halted_cycles(1) {
                                Ok(Some((_, watchpoint, stagnant))) => {
                                    if stagnant || watchpoint.is_some() {
                                        break;
                                    }
                                }
                                _ => break,
                            }
                        } else {
                            let (_delta, _bp, wp) = self.step_one_instruction(true)?;
                            if wp.is_some() {
                                break;
                            }
                        }
                        if self.position != start && self.at_breakpoint() {
                            break;
                        }
                    }
                    return Ok(self.make_run_delta(&start));
                }
                let delta = self
                    .backend
                    .execution()
                    .ok_or(SessionError::UnsupportedCapability {
                        capability: CapabilityKind::Execution,
                    })?
                    .step_frames(request.count)?;
                self.position_update(&delta);
                let mut out = delta;
                out.position = self.position.clone();
                out.instructions = self
                    .position
                    .instructions
                    .saturating_sub(start.instructions);
                out.cycles = self
                    .position
                    .virtual_cycles
                    .saturating_sub(start.virtual_cycles);
                out.frames = self.position.frames.saturating_sub(start.frames);
                Ok(out)
            }
        }
    }
}

fn worker_loop(mut worker: Worker, rx: Receiver<WorkerMessage>) {
    let manager = Arc::clone(&worker.manager);
    let session_key = worker.session_id.0.clone();
    worker.init_memory_observations();
    loop {
        worker.reap_closed_subscribers();
        if worker.shutdown {
            break;
        }
        let should_advance = worker.state == SessionState::Running
            && (worker.active_run.is_some()
                || worker.settings.clock_mode != ClockMode::Deterministic);
        if should_advance {
            // Process queued control commands before advancing another chunk.
            if !worker.drain_pending(&rx) {
                break;
            }
            if worker.state != SessionState::Running {
                continue;
            }
            if worker.active_run.is_some() {
                worker.advance_active_chunk();
            } else if worker.settings.clock_mode != ClockMode::Deterministic {
                worker.advance_background_chunk();
                match worker.settings.clock_mode {
                    ClockMode::RealTime => thread::sleep(Duration::from_millis(1)),
                    _ => thread::yield_now(),
                }
            }
            continue;
        }
        match rx.recv() {
            Ok(msg) => {
                if !worker.handle_message(msg) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    // Close remaining observers so no frontend waits forever.
    for sub in worker.subscribers.drain(..) {
        sub.queue.close();
    }
    // Drop the command channel before the map entry disappears. Callers that
    // observe a zero worker count must get SessionTerminated, not a reply
    // that nobody will ever read.
    drop(rx);
    // Detach if this thread is exiting itself. `shutdown` may already have
    // removed the entry and be joining us; removing a missing key is fine.
    let removed = manager.workers.lock().unwrap().remove(&session_key);
    if let Some(entry) = removed {
        drop(entry.join);
    }
}

impl Worker {
    fn drain_pending(&mut self, rx: &Receiver<WorkerMessage>) -> bool {
        loop {
            match rx.try_recv() {
                Ok(msg) => {
                    if !self.handle_message(msg) {
                        return false;
                    }
                }
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
    }
}

struct WorkerEntry {
    tx: Sender<WorkerMessage>,
    join: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct ManagerInner {
    workers: Mutex<HashMap<String, WorkerEntry>>,
}

impl Drop for ManagerInner {
    fn drop(&mut self) {
        let entries: Vec<WorkerEntry> = {
            let mut guard = self.workers.lock().unwrap();
            guard.drain().map(|(_, v)| v).collect()
        };
        for mut entry in entries {
            let (tx, rx) = mpsc::channel();
            let _ = entry.tx.send(WorkerMessage::Shutdown { reply: Some(tx) });
            let _ = rx.recv_timeout(Duration::from_secs(2));
            if let Some(join) = entry.join.take() {
                let _ = join.join();
            }
        }
    }
}

#[derive(Clone)]
pub struct SessionManager {
    inner: Arc<ManagerInner>,
    backends: Arc<BackendRegistry>,
    architectures: Arc<ArchitectureRegistry>,
}

pub struct CreatedSession {
    pub session_id: SessionId,
    pub info: SessionInfo,
    pub admin: SessionAdmin,
    pub owner: SessionOwner,
    pub observer: SessionObserver,
}

#[derive(Clone)]
pub struct SessionAdmin {
    client: Client,
    admin_token: u64,
}

#[derive(Clone)]
pub struct SessionObserver {
    client: Client,
}

pub struct SessionOwner {
    client: Client,
    token: u64,
}

impl SessionManager {
    pub fn new(backends: Arc<BackendRegistry>, architectures: Arc<ArchitectureRegistry>) -> Self {
        Self {
            inner: Arc::new(ManagerInner::default()),
            backends,
            architectures,
        }
    }

    pub fn create_session(
        &self,
        request: CreateSessionRequest,
    ) -> Result<CreatedSession, SessionError> {
        let adapter = self
            .backends
            .adapter_for(&request.platform, &request.backend)
            .ok_or(SessionError::UnknownBackend {
                platform: request.platform.clone(),
                backend: request.backend.clone(),
            })?;
        let descriptor = adapter.descriptor();
        validate_adapter_request(&descriptor, &request)?;
        let arch = self.architectures.get(&request.architecture);
        let backend = adapter.create_session(&BackendCreateRequest {
            platform: request.platform.clone(),
            machine_config: request.machine_config.clone(),
            architecture: request.architecture.clone(),
            backend: request.backend.clone(),
            program: request.program.clone(),
        })?;
        let backend_desc = backend.descriptor();
        let capabilities = backend.capabilities();
        let session_id = SessionId::unique();
        let admin_token = 0xA11CE;
        let next_owner_token = 1;
        let owner_token = next_owner_token;
        let info = SessionInfo {
            session_id: session_id.clone(),
            platform: request.platform.clone(),
            machine_config: request.machine_config.clone(),
            architecture: request.architecture.clone(),
            backend: request.backend.clone(),
            backend_version: backend_desc.version.clone(),
            state: SessionState::Created,
            revision: 0,
            capabilities,
            program_sha256: request.program.sha256.clone(),
        };
        let (tx, rx) = mpsc::channel();
        let worker = Worker {
            session_id: session_id.clone(),
            manager: Arc::clone(&self.inner),
            platform: request.platform.clone(),
            machine_config: request.machine_config.clone(),
            architecture: request.architecture.clone(),
            backend_id: request.backend.clone(),
            backend_version: backend_desc.version,
            backend,
            arch,
            settings: request.settings.clone(),
            state: SessionState::Created,
            revision: 0,
            seq: 0,
            owner: Some(owner_token),
            admin: admin_token,
            next_owner_token,
            breakpoints: Vec::new(),
            next_breakpoint_id: 0,
            watchpoints: Vec::new(),
            next_watchpoint_id: 0,
            subscribers: Vec::new(),
            position: ExecutionPosition::default(),
            halted: false,
            program_sha256: request.program.sha256.clone(),
            debug_symbols: request.debug_symbols.clone(),
            active_run: None,
            shutdown: false,
            last_cpu_emit_instruction: 0,
            memory_observe: Vec::new(),
            cpu_halted: false,
        };
        let join = thread::Builder::new()
            .name(format!("retro-session-{session_id}"))
            .spawn(move || worker_loop(worker, rx))
            .map_err(|e| SessionError::Backend {
                message: format!("cannot spawn session worker: {e}"),
            })?;
        {
            let mut guard = self.inner.workers.lock().unwrap();
            guard.insert(
                session_id.0.clone(),
                WorkerEntry {
                    tx: tx.clone(),
                    join: Some(join),
                },
            );
        }
        let client = Client {
            session_id: session_id.clone(),
            tx,
            next_id: Arc::new(AtomicU64::new(0)),
        };
        Ok(CreatedSession {
            session_id: session_id.clone(),
            info,
            admin: SessionAdmin {
                client: client.clone(),
                admin_token,
            },
            owner: SessionOwner {
                client: client.clone(),
                token: owner_token,
            },
            observer: SessionObserver { client },
        })
    }

    pub fn session_ids(&self) -> Vec<SessionId> {
        self.inner
            .workers
            .lock()
            .unwrap()
            .keys()
            .map(|id| SessionId::new(id.clone()))
            .collect()
    }

    pub fn worker_count(&self) -> usize {
        self.inner.workers.lock().unwrap().len()
    }

    pub fn shutdown(&self) {
        let entries: Vec<WorkerEntry> = {
            let mut guard = self.inner.workers.lock().unwrap();
            guard.drain().map(|(_, v)| v).collect()
        };
        for mut entry in entries {
            let (tx, rx) = mpsc::channel();
            let _ = entry.tx.send(WorkerMessage::Shutdown { reply: Some(tx) });
            let _ = rx.recv_timeout(Duration::from_secs(2));
            if let Some(join) = entry.join.take() {
                let _ = join.join();
            }
        }
    }
}

fn validate_adapter_request(
    descriptor: &AdapterDescriptor,
    request: &CreateSessionRequest,
) -> Result<(), SessionError> {
    let Some(platform) = descriptor
        .platforms
        .iter()
        .find(|p| p.id == request.platform)
    else {
        return Err(SessionError::UnknownPlatform {
            platform: request.platform.clone(),
        });
    };
    let Some(config) = platform
        .machine_configs
        .iter()
        .find(|c| c.id == request.machine_config)
    else {
        return Err(SessionError::InvalidRequest {
            message: format!(
                "unknown machine config {} on platform {}",
                request.machine_config, request.platform
            ),
        });
    };
    if !config.architectures.contains(&request.architecture)
        || !config.backends.contains(&request.backend)
        || !descriptor
            .backend
            .architectures
            .contains(&request.architecture)
    {
        return Err(SessionError::InvalidRequest {
            message: format!(
                "machine config {} does not support architecture {} / backend {}",
                request.machine_config, request.architecture, request.backend
            ),
        });
    }
    Ok(())
}

impl SessionAdmin {
    fn admin(&self, action: AdminAction) -> Result<Option<u64>, SessionError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.client
            .tx
            .send(WorkerMessage::Admin {
                token: self.admin_token,
                action,
                reply: reply_tx,
            })
            .map_err(|_| SessionError::SessionTerminated {
                session_id: self.client.session_id.clone(),
            })?;
        reply_rx
            .recv()
            .map_err(|_| SessionError::SessionTerminated {
                session_id: self.client.session_id.clone(),
            })?
    }

    pub fn pause(&self) -> Result<(), SessionError> {
        self.admin(AdminAction::Pause).map(|_| ())
    }
    pub fn reset(&self) -> Result<(), SessionError> {
        self.admin(AdminAction::Reset).map(|_| ())
    }
    pub fn terminate(&self) -> Result<(), SessionError> {
        self.admin(AdminAction::Terminate).map(|_| ())
    }
    pub fn recover_owner(&self) -> Result<SessionOwner, SessionError> {
        let token = self
            .admin(AdminAction::RecoverOwner)?
            .ok_or(SessionError::NoOwner {
                session_id: self.client.session_id.clone(),
            })?;
        Ok(SessionOwner {
            client: self.client.clone(),
            token,
        })
    }
    pub fn transfer_ownership(&self) -> Result<SessionOwner, SessionError> {
        let token = self
            .admin(AdminAction::TransferOwner)?
            .ok_or(SessionError::NoOwner {
                session_id: self.client.session_id.clone(),
            })?;
        Ok(SessionOwner {
            client: self.client.clone(),
            token,
        })
    }
    pub fn revoke_owner(&self) -> Result<(), SessionError> {
        // Revoke current owner and keep session alive. RecoverOwner also
        // grants a fresh lease; this action only removes the old one.
        let _ = self.admin(AdminAction::RevokeOwner)?;
        Ok(())
    }
    pub fn subscribe(
        &self,
        filter: EventFilter,
        capacity: usize,
    ) -> Result<Subscription, SessionError> {
        self.client.subscribe(filter, capacity)
    }
}

impl SessionObserver {
    /// Execute a read-only command. Mutating commands still fail with
    /// `NotOwner` because no execution-owner token is attached.
    pub fn execute(&self, command: SessionCommand) -> Result<SessionResponse, SessionError> {
        self.client.command(None, command, None)
    }

    pub fn subscribe(
        &self,
        filter: EventFilter,
        capacity: usize,
    ) -> Result<Subscription, SessionError> {
        self.client.subscribe(filter, capacity)
    }
    pub fn capabilities(&self) -> Result<CapabilityCatalog, SessionError> {
        match self
            .client
            .command(None, SessionCommand::GetCapabilities, None)?
        {
            SessionResponse::Capabilities(c) => Ok(c),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn read_cpu(&self) -> Result<CpuStateView, SessionError> {
        match self.client.command(None, SessionCommand::ReadCpu, None)? {
            SessionResponse::Cpu(state) => Ok(state),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn read_memory(
        &self,
        space: &str,
        address: u64,
        length: usize,
    ) -> Result<MemoryView, SessionError> {
        match self.client.command(
            None,
            SessionCommand::ReadMemory {
                space: space.into(),
                address,
                length,
            },
            None,
        )? {
            SessionResponse::Memory(view) => Ok(view),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn metrics(&self) -> Result<MetricsView, SessionError> {
        match self.client.command(None, SessionCommand::Metrics, None)? {
            SessionResponse::Metrics(m) => Ok(m),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn session_info(&self) -> Result<SessionInfo, SessionError> {
        // The initial subscription resync is the consistent session snapshot.
        // Lifecycle events are not required; the resync itself is not filtered.
        let sub = self.subscribe(
            EventFilter {
                include_cpu: false,
                include_memory: false,
                include_framebuffer: false,
                include_terminal: false,
                include_debugger: false,
                include_metrics: false,
                include_lifecycle: false,
            },
            2,
        )?;
        match sub.recv_timeout(Duration::from_secs(2)) {
            Ok(SubscriptionMessage::Resync { info, .. }) => Ok(info),
            Ok(_) => Err(SessionError::InvalidRequest {
                message: "session did not return initial state".into(),
            }),
            Err(SubscriptionWaitError::Timeout) => Err(SessionError::TemporarilyUnavailable {
                capability: CapabilityKind::Metrics,
                reason: "session did not respond to info request".into(),
            }),
            Err(SubscriptionWaitError::Closed) => Err(SessionError::SessionTerminated {
                session_id: self.client.session_id.clone(),
            }),
        }
    }
}

impl SessionOwner {
    /// Execute a serializable session command through the public contracts.
    /// Used by the local-daemon transport without exposing emulator internals.
    pub fn execute(&self, command: SessionCommand) -> Result<SessionResponse, SessionError> {
        self.command(command)
    }

    fn command(&self, command: SessionCommand) -> Result<SessionResponse, SessionError> {
        self.command_cancellable(command, None)
    }

    fn command_cancellable(
        &self,
        command: SessionCommand,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<SessionResponse, SessionError> {
        self.client.command(Some(self.token), command, cancel)
    }

    pub fn start(&self) -> Result<(), SessionError> {
        self.command(SessionCommand::Start).map(|_| ())
    }
    pub fn pause(&self) -> Result<(), SessionError> {
        self.command(SessionCommand::Pause).map(|_| ())
    }
    pub fn reset(&self) -> Result<(), SessionError> {
        self.command(SessionCommand::Reset).map(|_| ())
    }
    pub fn read_cpu(&self) -> Result<CpuStateView, SessionError> {
        match self.command(SessionCommand::ReadCpu)? {
            SessionResponse::Cpu(s) => Ok(s),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn write_register(&self, id: &str, value: u64) -> Result<(), SessionError> {
        self.command(SessionCommand::WriteRegister {
            id: id.to_owned(),
            value,
        })
        .map(|_| ())
    }
    pub fn read_memory(
        &self,
        space: &str,
        address: u64,
        length: usize,
    ) -> Result<MemoryView, SessionError> {
        match self.command(SessionCommand::ReadMemory {
            space: space.into(),
            address,
            length,
        })? {
            SessionResponse::Memory(v) => Ok(v),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn write_memory(
        &self,
        space: &str,
        address: u64,
        bytes: Vec<u8>,
    ) -> Result<(), SessionError> {
        self.command(SessionCommand::WriteMemory {
            space: space.into(),
            address,
            bytes,
        })
        .map(|_| ())
    }
    pub fn disassemble(
        &self,
        space: &str,
        address: u64,
        count: usize,
    ) -> Result<DisassemblyView, SessionError> {
        match self.command(SessionCommand::Disassemble {
            space: space.into(),
            address,
            count,
        })? {
            SessionResponse::Disassembly(d) => Ok(d),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn set_breakpoint(&self, spec: BreakpointSpec) -> Result<u64, SessionError> {
        match self.command(SessionCommand::SetBreakpoint(spec))? {
            SessionResponse::BreakpointId { id } => Ok(id),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn remove_breakpoint(&self, id: u64) -> Result<(), SessionError> {
        self.command(SessionCommand::RemoveBreakpoint { id })
            .map(|_| ())
    }
    pub fn breakpoints(&self) -> Result<Vec<BreakpointView>, SessionError> {
        match self.command(SessionCommand::ListBreakpoints)? {
            SessionResponse::Breakpoints(b) => Ok(b),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn set_watchpoint(&self, spec: WatchpointSpec) -> Result<u64, SessionError> {
        match self.command(SessionCommand::SetWatchpoint(spec))? {
            SessionResponse::WatchpointId { id } => Ok(id),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn remove_watchpoint(&self, id: u64) -> Result<(), SessionError> {
        self.command(SessionCommand::RemoveWatchpoint { id })
            .map(|_| ())
    }
    pub fn step(&self, request: StepRequest) -> Result<ExecutionDelta, SessionError> {
        match self.command(SessionCommand::Step(request))? {
            SessionResponse::Step(delta) => Ok(delta),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn step_instruction(&self, count: u64) -> Result<ExecutionDelta, SessionError> {
        self.step(StepRequest {
            unit: StepUnit::Instruction,
            count,
        })
    }
    pub fn step_cycles(&self, cycles: u64) -> Result<ExecutionDelta, SessionError> {
        self.step(StepRequest {
            unit: StepUnit::VirtualCycles,
            count: cycles,
        })
    }
    pub fn step_frames(&self, frames: u64) -> Result<ExecutionDelta, SessionError> {
        self.step(StepRequest {
            unit: StepUnit::Frames,
            count: frames,
        })
    }
    pub fn run(&self, request: RunRequest) -> Result<RunResult, SessionError> {
        self.run_with_cancel(request, None)
    }
    pub fn run_with_cancel(
        &self,
        request: RunRequest,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<RunResult, SessionError> {
        match self.command_cancellable(SessionCommand::Run(request), cancel)? {
            SessionResponse::Run(r) => Ok(r),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn run_for_cycles(
        &self,
        cycles: u64,
        budget: ExecutionBudget,
    ) -> Result<RunResult, SessionError> {
        self.run(RunRequest::ForCycles { cycles, budget })
    }
    pub fn run_until_breakpoint(&self, budget: ExecutionBudget) -> Result<RunResult, SessionError> {
        self.run(RunRequest::UntilBreakpoint { budget })
    }
    pub fn run_until_condition(
        &self,
        condition: RunCondition,
        budget: ExecutionBudget,
    ) -> Result<RunResult, SessionError> {
        self.run(RunRequest::UntilCondition { condition, budget })
    }
    pub fn snapshot(&self) -> Result<SnapshotPayload, SessionError> {
        match self.command(SessionCommand::Snapshot)? {
            SessionResponse::Snapshot(s) => Ok(s),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
    pub fn restore_snapshot(&self, payload: SnapshotPayload) -> Result<(), SessionError> {
        self.command(SessionCommand::RestoreSnapshot(payload))
            .map(|_| ())
    }
    pub fn terminal_input(&self, bytes: Vec<u8>) -> Result<(), SessionError> {
        self.command(SessionCommand::TerminalInput { bytes })
            .map(|_| ())
    }
    pub fn input(&self, event: InputEvent) -> Result<(), SessionError> {
        self.command(SessionCommand::Input(event)).map(|_| ())
    }
    pub fn metrics(&self) -> Result<MetricsView, SessionError> {
        match self.command(SessionCommand::Metrics)? {
            SessionResponse::Metrics(m) => Ok(m),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected response".into(),
            }),
        }
    }
}

impl Drop for SessionOwner {
    fn drop(&mut self) {
        let _ = self
            .client
            .tx
            .send(WorkerMessage::OwnerDisconnected { token: self.token });
    }
}
