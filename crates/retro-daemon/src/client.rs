use crate::protocol::*;
use retro_api::*;
use retro_platform::{
    ArchitectureDescriptor, BackendDescriptor, PlatformDescriptor, ToolchainDescriptor,
};
use retro_session::{EventFilter, SubscriptionWaitError};
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub type PlatformSnapshot = (
    Vec<PlatformDescriptor>,
    Vec<BackendDescriptor>,
    Vec<ArchitectureDescriptor>,
    Vec<ToolchainDescriptor>,
);

static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);

fn unique_client_id() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
    nanos.rotate_left(17) ^ (u64::from(std::process::id()) << 32) ^ seq
}

struct ClientInner {
    socket_path: PathBuf,
    client_id: u64,
}

impl Drop for ClientInner {
    fn drop(&mut self) {
        // Best-effort disconnect notification. If the daemon is gone, there
        // is nothing to pause and no error to report.
        if let Ok(mut stream) = UnixStream::connect(&self.socket_path) {
            let request = DaemonRequest::Disconnect {
                client_id: self.client_id,
            };
            if let Ok(line) = serde_json::to_string(&request) {
                let _ = stream.write_all(line.as_bytes());
                let _ = stream.write_all(b"\n");
                let _ = stream.flush();
            }
        }
    }
}

#[derive(Clone)]
pub struct DaemonClient {
    inner: Arc<ClientInner>,
}

impl DaemonClient {
    pub fn connect(path: impl Into<PathBuf>) -> Result<Self, SessionError> {
        let client = Self {
            inner: Arc::new(ClientInner {
                socket_path: path.into(),
                client_id: unique_client_id(),
            }),
        };
        match client.request(DaemonRequest::Ping)? {
            DaemonResponse::Pong => Ok(client),
            _ => Err(SessionError::InvalidRequest {
                message: "daemon did not answer ping".into(),
            }),
        }
    }

    pub fn client_id(&self) -> u64 {
        self.inner.client_id
    }

    fn request(&self, request: DaemonRequest) -> Result<DaemonResponse, SessionError> {
        let mut stream =
            UnixStream::connect(&self.inner.socket_path).map_err(|e| SessionError::Io {
                message: format!("{}: {e}", self.inner.socket_path.display()),
            })?;
        let line = serde_json::to_string(&request).map_err(|e| SessionError::Backend {
            message: e.to_string(),
        })?;
        stream
            .write_all(line.as_bytes())
            .and_then(|_| stream.write_all(b"\n"))
            .and_then(|_| stream.flush())
            .map_err(|e| SessionError::Io {
                message: e.to_string(),
            })?;
        let mut reader = BufReader::new(stream);
        let mut response_line = String::new();
        match reader.read_line(&mut response_line) {
            Ok(0) => {
                return Err(SessionError::Io {
                    message: "daemon closed the connection".into(),
                })
            }
            Ok(_) => {}
            Err(e) => {
                return Err(SessionError::Io {
                    message: e.to_string(),
                })
            }
        }
        let response: DaemonResponse =
            serde_json::from_str(&response_line).map_err(|e| SessionError::Backend {
                message: format!("invalid daemon response: {e}"),
            })?;
        match response {
            DaemonResponse::Error { error } => Err(error),
            other => Ok(other),
        }
    }

    pub fn ping(&self) -> Result<(), SessionError> {
        match self.request(DaemonRequest::Ping)? {
            DaemonResponse::Pong => Ok(()),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected ping response".into(),
            }),
        }
    }

    pub fn platforms(&self) -> Result<PlatformSnapshot, SessionError> {
        match self.request(DaemonRequest::Platforms)? {
            DaemonResponse::Platforms {
                platforms,
                backends,
                architectures,
                toolchains,
            } => Ok((platforms, backends, architectures, toolchains)),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected platforms response".into(),
            }),
        }
    }

    pub fn build_project(&self, path: &str) -> Result<BuildOutput, SessionError> {
        match self.request(DaemonRequest::BuildProject {
            path: path.to_owned(),
        })? {
            DaemonResponse::Build(output) => Ok(output),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected build response".into(),
            }),
        }
    }

    pub fn create_session(
        &self,
        path: &str,
        settings: SessionSettings,
    ) -> Result<RemoteSession, SessionError> {
        match self.request(DaemonRequest::CreateSession {
            client_id: self.inner.client_id,
            path: path.to_owned(),
            settings,
        })? {
            DaemonResponse::SessionCreated {
                session_id,
                info,
                owner_token,
                admin_token,
            } => Ok(RemoteSession::new(
                self.clone(),
                session_id,
                info,
                Some(owner_token),
                Some(admin_token),
            )),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected create-session response".into(),
            }),
        }
    }

    pub fn list_sessions(&self) -> Result<Vec<DaemonSessionSummary>, SessionError> {
        match self.request(DaemonRequest::ListSessions)? {
            DaemonResponse::Sessions { sessions } => Ok(sessions),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected list-sessions response".into(),
            }),
        }
    }

    pub fn session_info(&self, session_id: &SessionId) -> Result<SessionInfo, SessionError> {
        match self.request(DaemonRequest::SessionInfo {
            session_id: session_id.clone(),
        })? {
            DaemonResponse::Info(info) => Ok(info),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected session-info response".into(),
            }),
        }
    }

    pub fn attach_session(&self, session_id: &SessionId) -> Result<RemoteSession, SessionError> {
        let info = self.session_info(session_id)?;
        Ok(RemoteSession::new(
            self.clone(),
            session_id.clone(),
            info,
            None,
            None,
        ))
    }

    pub fn session_with_tokens(
        &self,
        session_id: &SessionId,
        owner_token: Option<u64>,
        admin_token: Option<u64>,
    ) -> Result<RemoteSession, SessionError> {
        let info = self.session_info(session_id)?;
        Ok(RemoteSession::new(
            self.clone(),
            session_id.clone(),
            info,
            owner_token,
            admin_token,
        ))
    }

    pub fn command(
        &self,
        session_id: &SessionId,
        auth: DaemonAuth,
        command: SessionCommand,
    ) -> Result<SessionResponse, SessionError> {
        match self.request(DaemonRequest::Command {
            client_id: self.inner.client_id,
            session_id: session_id.clone(),
            auth,
            command,
        })? {
            DaemonResponse::Command { response } => Ok(response),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected command response".into(),
            }),
        }
    }

    pub fn admin(
        &self,
        session_id: &SessionId,
        admin_token: u64,
        action: DaemonAdminAction,
    ) -> Result<Option<u64>, SessionError> {
        match self.request(DaemonRequest::Admin {
            client_id: self.inner.client_id,
            session_id: session_id.clone(),
            admin_token,
            action,
        })? {
            DaemonResponse::Admin { owner_token } => Ok(owner_token),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected admin response".into(),
            }),
        }
    }

    pub fn subscribe(
        &self,
        session_id: &SessionId,
        filter: EventFilter,
        capacity: usize,
    ) -> Result<DaemonSubscription, SessionError> {
        let mut stream =
            UnixStream::connect(&self.inner.socket_path).map_err(|e| SessionError::Io {
                message: format!("{}: {e}", self.inner.socket_path.display()),
            })?;
        let request = DaemonRequest::Subscribe {
            session_id: session_id.clone(),
            filter,
            capacity,
        };
        let line = serde_json::to_string(&request).map_err(|e| SessionError::Backend {
            message: e.to_string(),
        })?;
        stream
            .write_all(line.as_bytes())
            .and_then(|_| stream.write_all(b"\n"))
            .and_then(|_| stream.flush())
            .map_err(|e| SessionError::Io {
                message: e.to_string(),
            })?;
        let shutdown_stream = stream.try_clone().map_err(|e| SessionError::Io {
            message: e.to_string(),
        })?;
        let (header, binary) = read_frame(&mut stream).map_err(|e| SessionError::Io {
            message: e.to_string(),
        })?;
        let first = frame_to_message(header, binary)?;
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(first);
        let join = thread::spawn(move || loop {
            match read_frame(&mut stream) {
                Ok((header, binary)) => {
                    let message = match frame_to_message(header, binary) {
                        Ok(m) => m,
                        Err(_) => SubscriptionMessage::Closed,
                    };
                    let closed = matches!(message, SubscriptionMessage::Closed);
                    if tx.send(message).is_err() || closed {
                        break;
                    }
                }
                Err(_) => {
                    let _ = tx.send(SubscriptionMessage::Closed);
                    break;
                }
            }
        });
        Ok(DaemonSubscription {
            rx,
            shutdown_stream,
            join: Some(join),
        })
    }
}

fn frame_to_message(
    header: DaemonSubscriptionHeader,
    binary: Vec<u8>,
) -> Result<SubscriptionMessage, SessionError> {
    match header {
        DaemonSubscriptionHeader::Resync {
            info,
            cpu,
            memory,
            frame,
            seq,
        } => {
            let frame = frame.map(|metadata| FrameBuffer {
                metadata,
                pixels: Arc::from(binary),
            });
            Ok(SubscriptionMessage::Resync {
                info,
                cpu,
                memory,
                frame,
                seq,
            })
        }
        DaemonSubscriptionHeader::Event { event } => {
            let frame = match &event.payload {
                SessionEventPayload::FramebufferUpdated { metadata } if !binary.is_empty() => {
                    Some(FrameBuffer {
                        metadata: metadata.clone(),
                        pixels: Arc::from(binary),
                    })
                }
                _ => None,
            };
            Ok(SubscriptionMessage::Event(SessionEvent {
                session_id: event.session_id,
                seq: event.seq,
                revision: event.revision,
                payload: event.payload,
                frame,
            }))
        }
        DaemonSubscriptionHeader::Lagged { from_seq, to_seq } => {
            Ok(SubscriptionMessage::Lagged { from_seq, to_seq })
        }
        DaemonSubscriptionHeader::Closed => Ok(SubscriptionMessage::Closed),
        DaemonSubscriptionHeader::Error { error } => Err(error),
    }
}

pub struct DaemonSubscription {
    rx: Receiver<SubscriptionMessage>,
    shutdown_stream: UnixStream,
    join: Option<JoinHandle<()>>,
}

impl DaemonSubscription {
    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<SubscriptionMessage, SubscriptionWaitError> {
        match self.rx.recv_timeout(timeout) {
            Ok(m) => Ok(m),
            Err(RecvTimeoutError::Timeout) => Err(SubscriptionWaitError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(SubscriptionWaitError::Closed),
        }
    }

    pub fn try_recv(&self) -> Option<SubscriptionMessage> {
        match self.rx.try_recv() {
            Ok(m) => Some(m),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(SubscriptionMessage::Closed),
        }
    }

    pub fn recv(&self) -> SubscriptionMessage {
        match self.rx.recv() {
            Ok(m) => m,
            Err(_) => SubscriptionMessage::Closed,
        }
    }
}

impl Drop for DaemonSubscription {
    fn drop(&mut self) {
        let _ = self.shutdown_stream.shutdown(Shutdown::Both);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[derive(Clone)]
pub struct RemoteSession {
    client: DaemonClient,
    pub session_id: SessionId,
    pub info: SessionInfo,
    owner_token: Arc<Mutex<Option<u64>>>,
    admin_token: Option<u64>,
}

impl RemoteSession {
    pub(crate) fn new(
        client: DaemonClient,
        session_id: SessionId,
        info: SessionInfo,
        owner_token: Option<u64>,
        admin_token: Option<u64>,
    ) -> Self {
        Self {
            client,
            session_id,
            info,
            owner_token: Arc::new(Mutex::new(owner_token)),
            admin_token,
        }
    }

    pub fn owner_token(&self) -> Option<u64> {
        *self.owner_token.lock().unwrap()
    }

    pub fn admin_token(&self) -> Option<u64> {
        self.admin_token
    }

    pub fn refresh_info(&mut self) -> Result<SessionInfo, SessionError> {
        let info = self.client.session_info(&self.session_id)?;
        self.info = info.clone();
        Ok(info)
    }

    pub fn current_info(&self) -> Result<SessionInfo, SessionError> {
        self.client.session_info(&self.session_id)
    }

    pub fn capabilities(&self) -> Result<CapabilityCatalog, SessionError> {
        Ok(self.current_info()?.capabilities)
    }

    pub fn execute(&self, command: SessionCommand) -> Result<SessionResponse, SessionError> {
        self.client.command(
            &self.session_id,
            DaemonAuth {
                owner_token: self.owner_token(),
                admin_token: self.admin_token,
            },
            command,
        )
    }

    pub fn subscribe(
        &self,
        filter: EventFilter,
        capacity: usize,
    ) -> Result<DaemonSubscription, SessionError> {
        self.client.subscribe(&self.session_id, filter, capacity)
    }

    pub fn start(&self) -> Result<(), SessionError> {
        self.execute(SessionCommand::Start).map(|_| ())
    }

    pub fn step_instruction(&self, count: u64) -> Result<ExecutionDelta, SessionError> {
        match self.execute(SessionCommand::Step(StepRequest {
            unit: StepUnit::Instruction,
            count,
        }))? {
            SessionResponse::Step(delta) => Ok(delta),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected step response".into(),
            }),
        }
    }

    pub fn step_cycles(&self, count: u64) -> Result<ExecutionDelta, SessionError> {
        match self.execute(SessionCommand::Step(StepRequest {
            unit: StepUnit::VirtualCycles,
            count,
        }))? {
            SessionResponse::Step(delta) => Ok(delta),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected step response".into(),
            }),
        }
    }

    pub fn step_frames(&self, count: u64) -> Result<ExecutionDelta, SessionError> {
        match self.execute(SessionCommand::Step(StepRequest {
            unit: StepUnit::Frames,
            count,
        }))? {
            SessionResponse::Step(delta) => Ok(delta),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected step response".into(),
            }),
        }
    }

    pub fn run(&self, request: RunRequest) -> Result<RunResult, SessionError> {
        match self.execute(SessionCommand::Run(request))? {
            SessionResponse::Run(result) => Ok(result),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected run response".into(),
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

    pub fn read_cpu(&self) -> Result<CpuStateView, SessionError> {
        match self.execute(SessionCommand::ReadCpu)? {
            SessionResponse::Cpu(state) => Ok(state),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected cpu response".into(),
            }),
        }
    }

    pub fn write_register(&self, id: &str, value: u64) -> Result<(), SessionError> {
        self.execute(SessionCommand::WriteRegister {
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
        match self.execute(SessionCommand::ReadMemory {
            space: space.to_owned(),
            address,
            length,
        })? {
            SessionResponse::Memory(view) => Ok(view),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected memory response".into(),
            }),
        }
    }

    pub fn write_memory(
        &self,
        space: &str,
        address: u64,
        bytes: Vec<u8>,
    ) -> Result<(), SessionError> {
        self.execute(SessionCommand::WriteMemory {
            space: space.to_owned(),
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
        match self.execute(SessionCommand::Disassemble {
            space: space.to_owned(),
            address,
            count,
        })? {
            SessionResponse::Disassembly(view) => Ok(view),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected disassembly response".into(),
            }),
        }
    }

    pub fn set_breakpoint(&self, spec: BreakpointSpec) -> Result<u64, SessionError> {
        match self.execute(SessionCommand::SetBreakpoint(spec))? {
            SessionResponse::BreakpointId { id } => Ok(id),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected breakpoint response".into(),
            }),
        }
    }

    pub fn remove_breakpoint(&self, id: u64) -> Result<(), SessionError> {
        self.execute(SessionCommand::RemoveBreakpoint { id })
            .map(|_| ())
    }

    pub fn breakpoints(&self) -> Result<Vec<BreakpointView>, SessionError> {
        match self.execute(SessionCommand::ListBreakpoints)? {
            SessionResponse::Breakpoints(bps) => Ok(bps),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected breakpoint list response".into(),
            }),
        }
    }

    pub fn snapshot(&self) -> Result<SnapshotPayload, SessionError> {
        match self.execute(SessionCommand::Snapshot)? {
            SessionResponse::Snapshot(snapshot) => Ok(snapshot),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected snapshot response".into(),
            }),
        }
    }

    pub fn restore_snapshot(&self, snapshot: SnapshotPayload) -> Result<(), SessionError> {
        self.execute(SessionCommand::RestoreSnapshot(snapshot))
            .map(|_| ())
    }

    pub fn terminal_input(&self, bytes: Vec<u8>) -> Result<(), SessionError> {
        self.execute(SessionCommand::TerminalInput { bytes })
            .map(|_| ())
    }

    pub fn input(&self, event: InputEvent) -> Result<(), SessionError> {
        self.execute(SessionCommand::Input(event)).map(|_| ())
    }

    pub fn metrics(&self) -> Result<MetricsView, SessionError> {
        match self.execute(SessionCommand::Metrics)? {
            SessionResponse::Metrics(metrics) => Ok(metrics),
            _ => Err(SessionError::InvalidRequest {
                message: "unexpected metrics response".into(),
            }),
        }
    }

    fn require_admin_token(&self) -> Result<u64, SessionError> {
        self.admin_token.ok_or(SessionError::NotAdmin {
            session_id: self.session_id.clone(),
        })
    }

    pub fn pause(&self) -> Result<(), SessionError> {
        self.client
            .admin(
                &self.session_id,
                self.require_admin_token()?,
                DaemonAdminAction::Pause,
            )
            .map(|_| ())
    }

    pub fn reset(&self) -> Result<(), SessionError> {
        self.client
            .admin(
                &self.session_id,
                self.require_admin_token()?,
                DaemonAdminAction::Reset,
            )
            .map(|_| ())
    }

    pub fn terminate(&self) -> Result<(), SessionError> {
        self.client
            .admin(
                &self.session_id,
                self.require_admin_token()?,
                DaemonAdminAction::Terminate,
            )
            .map(|_| ())
    }

    pub fn recover_ownership(&self) -> Result<RemoteSession, SessionError> {
        let token = self
            .client
            .admin(
                &self.session_id,
                self.require_admin_token()?,
                DaemonAdminAction::RecoverOwner,
            )?
            .ok_or_else(|| SessionError::NoOwner {
                session_id: self.session_id.clone(),
            })?;
        let next = self.clone();
        *next.owner_token.lock().unwrap() = Some(token);
        Ok(next)
    }

    pub fn transfer_ownership(&self) -> Result<RemoteSession, SessionError> {
        let token = self
            .client
            .admin(
                &self.session_id,
                self.require_admin_token()?,
                DaemonAdminAction::TransferOwner,
            )?
            .ok_or_else(|| SessionError::NoOwner {
                session_id: self.session_id.clone(),
            })?;
        let next = self.clone();
        *next.owner_token.lock().unwrap() = Some(token);
        Ok(next)
    }
}
