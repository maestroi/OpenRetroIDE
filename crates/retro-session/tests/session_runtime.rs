use retro_api::*;
use retro_platform::*;
use retro_session::*;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
struct FakeConfig {
    unsupported_terminal: bool,
    temporarily_unavailable_terminal: bool,
    step_writes_memory: bool,
    frames_every: u64,
    start_halted: bool,
    /// When halted, `step_cycles` still executes instructions. Models a
    /// backend whose halt wait runs real opcodes (ZX Spectrum frame budget).
    halted_cycles_execute: bool,
}

impl Default for FakeConfig {
    fn default() -> Self {
        Self {
            unsupported_terminal: true,
            temporarily_unavailable_terminal: false,
            step_writes_memory: false,
            frames_every: 0,
            start_halted: false,
            halted_cycles_execute: false,
        }
    }
}

struct FakeAdapter {
    config: FakeConfig,
}

impl PlatformAdapter for FakeAdapter {
    fn descriptor(&self) -> AdapterDescriptor {
        let backend = BackendDescriptor {
            id: BackendId::new("fake"),
            name: "Fake backend".into(),
            version: "1.0".into(),
            platforms: vec![PlatformId::new("fake")],
            architectures: vec![ArchitectureId::new("fake")],
        };
        AdapterDescriptor {
            backend: backend.clone(),
            platforms: vec![PlatformDescriptor {
                id: PlatformId::new("fake"),
                name: "Fake platform".into(),
                machine_configs: vec![MachineConfigDescriptor {
                    id: MachineConfigId::new("fake-default"),
                    platform: PlatformId::new("fake"),
                    name: "Fake default".into(),
                    architectures: vec![ArchitectureId::new("fake")],
                    backends: vec![BackendId::new("fake")],
                    toolchains: vec![],
                }],
                toolchains: vec![],
            }],
        }
    }

    fn create_session(
        &self,
        _request: &BackendCreateRequest,
    ) -> Result<Box<dyn BackendSession>, SessionError> {
        Ok(Box::new(FakeSession {
            mem: vec![0u8; 256],
            pc: 0,
            a: 0,
            halted: self.config.start_halted,
            instructions: 0,
            cycles: 0,
            frames: 0,
            terminal_in: Vec::new(),
            terminal_out: Vec::new(),
            frame: Vec::new(),
            config: self.config.clone(),
        }))
    }
}

struct FakeArchitecture;
impl ArchitectureAdapter for FakeArchitecture {
    fn descriptor(&self) -> ArchitectureDescriptor {
        ArchitectureDescriptor {
            id: ArchitectureId::new("fake"),
            name: "Fake arch".into(),
            address_bits: 8,
            registers: vec![
                RegisterDescriptor {
                    id: "pc".into(),
                    name: "PC".into(),
                    bit_width: 16,
                    writable: true,
                    group: None,
                },
                RegisterDescriptor {
                    id: "a".into(),
                    name: "A".into(),
                    bit_width: 16,
                    writable: true,
                    group: None,
                },
            ],
        }
    }
    fn disassemble(
        &self,
        bytes: &[u8],
        address: u64,
    ) -> Result<Vec<DisassembledInstruction>, SessionError> {
        Ok(bytes
            .iter()
            .enumerate()
            .map(|(i, b)| DisassembledInstruction {
                address: address + i as u64,
                bytes: vec![*b],
                text: format!("DB 0x{b:02x}"),
                target: None,
                source: None,
            })
            .collect())
    }
    fn instruction_length(&self, bytes: &[u8]) -> Option<usize> {
        (!bytes.is_empty()).then_some(1)
    }
}

struct FakeSession {
    mem: Vec<u8>,
    pc: u64,
    a: u64,
    halted: bool,
    instructions: u64,
    cycles: u64,
    frames: u64,
    terminal_in: Vec<u8>,
    terminal_out: Vec<u8>,
    frame: Vec<u8>,
    config: FakeConfig,
}

impl FakeSession {
    fn position(&self) -> ExecutionPosition {
        ExecutionPosition {
            instructions: self.instructions,
            virtual_cycles: self.cycles,
            frames: self.frames,
        }
    }
    fn current_delta(&self, instructions: u64, cycles: u64, frames: u64) -> ExecutionDelta {
        ExecutionDelta {
            position: self.position(),
            instructions,
            cycles,
            frames,
            halted: self.halted,
        }
    }
    fn do_step(&mut self) -> ExecutionDelta {
        if self.halted {
            return self.current_delta(0, 0, 0);
        }
        self.pc += 1;
        self.instructions += 1;
        self.cycles += 1;
        if self.config.step_writes_memory && self.mem.len() > 16 {
            self.mem[16] = self.instructions as u8;
        }
        if self.config.frames_every > 0
            && self.instructions.is_multiple_of(self.config.frames_every)
        {
            self.frames += 1;
        }
        self.terminal_out.push(b'.');
        if self.frames == 0 || self.pc.is_multiple_of(5) {
            self.frame = vec![self.pc as u8];
        }
        self.current_delta(1, 1, 0)
    }
}

impl ExecutionControl for FakeSession {
    fn step_instruction(&mut self) -> Result<ExecutionDelta, SessionError> {
        Ok(self.do_step())
    }
    fn step_cycles(&mut self, cycles: u64) -> Result<ExecutionDelta, SessionError> {
        let start = self.position();
        for _ in 0..cycles {
            if self.halted && !self.config.halted_cycles_execute {
                break;
            }
            let resume_halt = self.halted && self.config.halted_cycles_execute;
            self.halted = false;
            self.do_step();
            if resume_halt {
                self.halted = true;
            }
        }
        Ok(ExecutionDelta {
            position: self.position(),
            instructions: self.instructions - start.instructions,
            cycles: self.cycles - start.virtual_cycles,
            frames: self.frames - start.frames,
            halted: self.halted,
        })
    }
    fn step_frames(&mut self, frames: u64) -> Result<ExecutionDelta, SessionError> {
        let start = self.position();
        for _ in 0..frames {
            self.frames += 1;
            self.do_step();
            self.cycle_advance_one();
        }
        Ok(ExecutionDelta {
            position: self.position(),
            instructions: self.instructions - start.instructions,
            cycles: self.cycles - start.virtual_cycles,
            frames: self.frames - start.frames,
            halted: self.halted,
        })
    }
    fn run_batch(
        &mut self,
        budget: &ExecutionBudget,
        cancel: &dyn Fn() -> bool,
    ) -> Result<RunResult, SessionError> {
        let start = self.position();
        let reason = loop {
            if cancel() {
                break StopReason::Cancelled;
            }
            if budget
                .max_instructions
                .map(|m| self.instructions - start.instructions >= m)
                .unwrap_or(false)
                || budget
                    .max_cycles
                    .map(|m| self.cycles - start.virtual_cycles >= m)
                    .unwrap_or(false)
                || budget
                    .max_frames
                    .map(|m| self.frames - start.frames >= m)
                    .unwrap_or(false)
            {
                break StopReason::BudgetExhausted;
            }
            if self.halted {
                break StopReason::Halted;
            }
            self.do_step();
        };
        Ok(RunResult {
            reason,
            delta: ExecutionDelta {
                position: self.position(),
                instructions: self.instructions - start.instructions,
                cycles: self.cycles - start.virtual_cycles,
                frames: self.frames - start.frames,
                halted: self.halted,
            },
            pc: self.pc,
        })
    }
    fn state(&self) -> ExecutionState {
        ExecutionState {
            position: self.position(),
            halted: self.halted,
        }
    }
    fn reset(&mut self) -> Result<(), SessionError> {
        self.mem.fill(0);
        self.pc = 0;
        self.a = 0;
        self.halted = false;
        self.instructions = 0;
        self.cycles = 0;
        self.frames = 0;
        self.terminal_in.clear();
        self.terminal_out.clear();
        self.frame.clear();
        Ok(())
    }
}

impl FakeSession {
    fn cycle_advance_one(&mut self) {
        self.cycles += 1;
    }
}

impl CpuInspection for FakeSession {
    fn cpu_state(&self) -> Result<CpuStateView, SessionError> {
        Ok(CpuStateView {
            architecture: ArchitectureId::new("fake"),
            pc: self.pc,
            halted: self.halted,
            registers: vec![
                RegisterValue {
                    id: "pc".into(),
                    name: "PC".into(),
                    value: self.pc,
                    bit_width: 16,
                    writable: true,
                },
                RegisterValue {
                    id: "a".into(),
                    name: "A".into(),
                    value: self.a,
                    bit_width: 16,
                    writable: true,
                },
            ],
            revision: self.instructions,
        })
    }
    fn pc(&self) -> Result<u64, SessionError> {
        Ok(self.pc)
    }
    fn write_register(&mut self, id: &str, value: u64) -> Result<(), SessionError> {
        match id {
            "pc" => self.pc = value,
            "a" => self.a = value,
            _ => return Err(SessionError::UnknownRegister { id: id.into() }),
        }
        Ok(())
    }
}

impl MemoryAccess for FakeSession {
    fn memory_spaces(&self) -> Vec<AddressSpaceDescriptor> {
        vec![AddressSpaceDescriptor {
            id: "ram".into(),
            name: "Fake RAM".into(),
            address_bits: 8,
            size: 256,
            readable: true,
            writable: true,
            side_effect_free_inspection: true,
        }]
    }
    fn read_memory(
        &self,
        space: &str,
        address: u64,
        length: usize,
    ) -> Result<Vec<u8>, SessionError> {
        if space != "ram" || address as usize + length > self.mem.len() {
            return Err(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length,
            });
        }
        Ok(self.mem[address as usize..address as usize + length].to_vec())
    }
    fn write_memory(
        &mut self,
        space: &str,
        address: u64,
        bytes: &[u8],
    ) -> Result<(), SessionError> {
        if space != "ram" || address as usize + bytes.len() > self.mem.len() {
            return Err(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length: bytes.len(),
            });
        }
        self.mem[address as usize..address as usize + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
}

impl DisplayControl for FakeSession {
    fn framebuffer(&self) -> Option<FrameBuffer> {
        Some(FrameBuffer {
            metadata: FrameMetadata {
                width: 1,
                height: 1,
                format: PixelFormat::Gray8,
                revision: self.frames,
                seq: self.frames,
            },
            pixels: Arc::from(self.frame.as_slice()),
        })
    }
    fn take_framebuffer_update(&mut self) -> Option<FrameBuffer> {
        if self.frame.is_empty() {
            return None;
        }
        Some(self.framebuffer().unwrap())
    }
}

impl TerminalIo for FakeSession {
    fn terminal_write_input(&mut self, bytes: &[u8]) -> Result<(), SessionError> {
        self.terminal_in.extend_from_slice(bytes);
        Ok(())
    }
    fn take_terminal_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.terminal_out)
    }
}

impl SnapshotControl for FakeSession {
    fn snapshot(&self) -> Result<Vec<u8>, SessionError> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.pc.to_le_bytes());
        out.extend_from_slice(&self.a.to_le_bytes());
        out.push(u8::from(self.halted));
        out.extend_from_slice(&self.instructions.to_le_bytes());
        out.extend_from_slice(&self.cycles.to_le_bytes());
        out.extend_from_slice(&self.frames.to_le_bytes());
        out.extend_from_slice(&self.mem);
        Ok(out)
    }
    fn restore(&mut self, bytes: &[u8]) -> Result<(), SessionError> {
        if bytes.len() != 8 + 8 + 1 + 8 + 8 + 8 + 256 {
            return Err(SessionError::InvalidRequest {
                message: "invalid fake snapshot".into(),
            });
        }
        let mut pos = 0;
        let read_u64 = |pos: &mut usize| {
            let v = u64::from_le_bytes(bytes[*pos..*pos + 8].try_into().unwrap());
            *pos += 8;
            v
        };
        let pc = read_u64(&mut pos);
        let a = read_u64(&mut pos);
        let halted = bytes[pos] != 0;
        pos += 1;
        let instructions = read_u64(&mut pos);
        let cycles = read_u64(&mut pos);
        let frames = read_u64(&mut pos);
        let mem = bytes[pos..].to_vec();
        self.pc = pc;
        self.a = a;
        self.halted = halted;
        self.instructions = instructions;
        self.cycles = cycles;
        self.frames = frames;
        self.mem = mem;
        Ok(())
    }
}

impl BackendSession for FakeSession {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            id: BackendId::new("fake"),
            name: "Fake backend".into(),
            version: "1.0".into(),
            platforms: vec![PlatformId::new("fake")],
            architectures: vec![ArchitectureId::new("fake")],
        }
    }
    fn capabilities(&self) -> CapabilityCatalog {
        let mut entries = vec![
            CapabilityDescriptor {
                kind: CapabilityKind::Execution,
                availability: CapabilityAvailability::Available,
                note: None,
            },
            CapabilityDescriptor {
                kind: CapabilityKind::CpuInspection,
                availability: CapabilityAvailability::Available,
                note: None,
            },
            CapabilityDescriptor {
                kind: CapabilityKind::MemoryInspection,
                availability: CapabilityAvailability::Available,
                note: None,
            },
            CapabilityDescriptor {
                kind: CapabilityKind::Breakpoints,
                availability: CapabilityAvailability::Available,
                note: None,
            },
            CapabilityDescriptor {
                kind: CapabilityKind::Watchpoints,
                availability: CapabilityAvailability::Available,
                note: None,
            },
            CapabilityDescriptor {
                kind: CapabilityKind::Disassembly,
                availability: CapabilityAvailability::Available,
                note: None,
            },
            CapabilityDescriptor {
                kind: CapabilityKind::Framebuffer,
                availability: CapabilityAvailability::Available,
                note: None,
            },
            CapabilityDescriptor {
                kind: CapabilityKind::Snapshots,
                availability: CapabilityAvailability::Available,
                note: None,
            },
            CapabilityDescriptor {
                kind: CapabilityKind::Metrics,
                availability: CapabilityAvailability::Available,
                note: None,
            },
        ];
        if self.config.unsupported_terminal {
            // Absent = genuinely unsupported.
        } else if self.config.temporarily_unavailable_terminal {
            entries.push(CapabilityDescriptor {
                kind: CapabilityKind::TerminalIo,
                availability: CapabilityAvailability::TemporarilyUnavailable {
                    reason: "serial port is not connected".into(),
                },
                note: None,
            });
        } else {
            entries.push(CapabilityDescriptor {
                kind: CapabilityKind::TerminalIo,
                availability: CapabilityAvailability::Available,
                note: None,
            });
        }
        CapabilityCatalog {
            entries,
            execution: Some(ExecutionDescriptor {
                step_units: vec![
                    StepUnit::Instruction,
                    StepUnit::VirtualCycles,
                    StepUnit::Frames,
                ],
                deterministic: true,
                supports_halt: true,
                cycle_semantics: "1 fake cycle per instruction".into(),
                frame_semantics: Some("one fake frame".into()),
            }),
            memory_spaces: self.memory_spaces(),
            registers: vec![
                RegisterDescriptor {
                    id: "pc".into(),
                    name: "PC".into(),
                    bit_width: 16,
                    writable: true,
                    group: None,
                },
                RegisterDescriptor {
                    id: "a".into(),
                    name: "A".into(),
                    bit_width: 16,
                    writable: true,
                    group: None,
                },
            ],
            display: Some(DisplayDescriptor {
                width: 1,
                height: 1,
                format: PixelFormat::Gray8,
                supports_dirty_regions: false,
            }),
            input_devices: vec![],
            snapshot: Some(SnapshotCapabilities {
                format_version: 7,
                supports_incremental: false,
            }),
        }
    }
    fn execution(&mut self) -> Option<&mut dyn ExecutionControl> {
        Some(self)
    }
    fn cpu(&mut self) -> Option<&mut dyn CpuInspection> {
        Some(self)
    }
    fn memory(&mut self) -> Option<&mut dyn MemoryAccess> {
        Some(self)
    }
    fn display(&mut self) -> Option<&mut dyn DisplayControl> {
        Some(self)
    }
    fn terminal(&mut self) -> Option<&mut dyn TerminalIo> {
        if !self.config.unsupported_terminal && !self.config.temporarily_unavailable_terminal {
            Some(self)
        } else {
            None
        }
    }
    fn snapshot(&mut self) -> Option<&mut dyn SnapshotControl> {
        Some(self)
    }
}

fn settings() -> SessionSettings {
    SessionSettings {
        clock_mode: ClockMode::Deterministic,
        owner_disconnect_policy: OwnerDisconnectPolicy::Pause,
        batch: BatchConfig {
            max_instructions: 10,
            max_cycles: 100,
            max_frames: 1,
        },
        observation: ObservationConfig::default(),
    }
}

fn manager(config: FakeConfig) -> SessionManager {
    let mut backends = BackendRegistry::new();
    backends.register(Arc::new(FakeAdapter { config })).unwrap();
    let mut archs = ArchitectureRegistry::new();
    archs.register(Arc::new(FakeArchitecture)).unwrap();
    SessionManager::new(Arc::new(backends), Arc::new(archs))
}

fn create(manager: &SessionManager, settings: SessionSettings) -> CreatedSession {
    manager
        .create_session(CreateSessionRequest {
            platform: PlatformId::new("fake"),
            machine_config: MachineConfigId::new("fake-default"),
            architecture: ArchitectureId::new("fake"),
            backend: BackendId::new("fake"),
            program: ProgramImage {
                name: "fake.bin".into(),
                bytes: vec![1, 2, 3],
                entry: None,
                sha256: Some("abc".into()),
            },
            settings,
            debug_symbols: None,
        })
        .unwrap()
}

fn drain(sub: &Subscription) -> Vec<SubscriptionMessage> {
    let mut out = Vec::new();
    while let Some(msg) = sub.try_recv() {
        out.push(msg);
    }
    out
}

fn wait_for_paused(sub: &Subscription) -> SessionInfo {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut info = None;
    while Instant::now() < deadline {
        match sub.recv_timeout(Duration::from_millis(50)) {
            Ok(SubscriptionMessage::Resync { info: i, .. }) => info = Some(i),
            Ok(SubscriptionMessage::Event(ev)) => {
                if let SessionEventPayload::StateChanged {
                    state: SessionState::Paused,
                    ..
                } = ev.payload
                {
                    if let Some(i) = info.as_mut() {
                        i.state = SessionState::Paused;
                        return i.clone();
                    }
                }
            }
            _ => {}
        }
    }
    info.expect("did not observe paused session")
}

#[test]
fn breakpoints_stop_before_instruction_and_continue_stops_at_next() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let sub = created
        .observer
        .subscribe(EventFilter::default(), 128)
        .unwrap();
    created.owner.step_instruction(2).unwrap();
    assert_eq!(created.owner.read_cpu().unwrap().pc, 2);
    created
        .owner
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 4,
            source: None,
            enabled: true,
        })
        .unwrap();
    created
        .owner
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 8,
            source: None,
            enabled: true,
        })
        .unwrap();
    let result = created
        .owner
        .run_until_breakpoint(ExecutionBudget {
            max_instructions: Some(100),
            max_cycles: Some(1000),
            max_frames: Some(100),
        })
        .unwrap();
    assert_eq!(result.reason, StopReason::Breakpoint);
    assert_eq!(result.pc, 4);
    assert_eq!(result.delta.position.instructions, 4);
    assert_eq!(created.owner.read_cpu().unwrap().pc, 4);
    // Continue executes the breakpointed instruction at 4, then stops at 8.
    let result = created
        .owner
        .run_until_breakpoint(ExecutionBudget {
            max_instructions: Some(100),
            max_cycles: Some(1000),
            max_frames: Some(100),
        })
        .unwrap();
    assert_eq!(result.reason, StopReason::Breakpoint);
    assert_eq!(result.pc, 8);
    assert_eq!(result.delta.position.instructions, 8);
    let messages = drain(&sub);
    assert!(matches!(messages[0], SubscriptionMessage::Resync { .. }));
    let hits: Vec<&SessionEvent> = messages
        .iter()
        .filter_map(|m| match m {
            SubscriptionMessage::Event(ev) => Some(ev),
            _ => None,
        })
        .collect();
    assert!(hits.iter().any(|e| matches!(
        e.payload,
        SessionEventPayload::BreakpointHit { address: 4, .. }
    )));
    assert!(hits.iter().any(|e| matches!(
        e.payload,
        SessionEventPayload::BreakpointHit { address: 8, .. }
    )));
    manager.shutdown();
}

#[test]
fn step_reports_breakpoint_at_new_pc_without_executing_it() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    created.owner.step_instruction(4).unwrap();
    created
        .owner
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 5,
            source: None,
            enabled: true,
        })
        .unwrap();
    let sub = created
        .observer
        .subscribe(EventFilter::default(), 64)
        .unwrap();
    let delta = created.owner.step_instruction(1).unwrap();
    assert_eq!(delta.position.instructions, 5);
    assert_eq!(created.owner.read_cpu().unwrap().pc, 5);
    let messages = drain(&sub);
    assert!(messages.iter().any(|m| matches!(
        m,
        SubscriptionMessage::Event(SessionEvent {
            payload: SessionEventPayload::BreakpointHit { address: 5, .. },
            ..
        })
    )));
    manager.shutdown();
}

#[test]
fn bounded_run_continues_across_frame_batches() {
    let manager = manager(FakeConfig {
        frames_every: 5,
        ..FakeConfig::default()
    });
    let created = create(&manager, settings());
    let sub = created
        .observer
        .subscribe(EventFilter::default(), 128)
        .unwrap();
    let result = created
        .owner
        .run_until_breakpoint(ExecutionBudget {
            max_instructions: Some(20),
            max_cycles: Some(1000),
            max_frames: Some(10),
        })
        .unwrap();
    assert_eq!(result.reason, StopReason::BudgetExhausted);
    assert_eq!(result.delta.position.instructions, 20);
    assert_eq!(created.owner.read_cpu().unwrap().pc, 20);
    let states: Vec<SessionState> = drain(&sub)
        .into_iter()
        .filter_map(|m| match m {
            SubscriptionMessage::Event(SessionEvent {
                payload: SessionEventPayload::StateChanged { state, .. },
                ..
            }) => Some(state),
            _ => None,
        })
        .collect();
    assert_eq!(states, vec![SessionState::Running, SessionState::Paused]);
    manager.shutdown();
}

#[test]
fn watchpoint_hit_pauses_after_write_commits() {
    let manager = manager(FakeConfig {
        step_writes_memory: true,
        ..FakeConfig::default()
    });
    let created = create(&manager, settings());
    created
        .owner
        .set_watchpoint(WatchpointSpec {
            space: "ram".into(),
            address: 16,
            length: 1,
            on_write: true,
            enabled: true,
        })
        .unwrap();
    let result = created
        .owner
        .run_until_condition(
            RunCondition::PcEquals { address: 100 },
            ExecutionBudget {
                max_instructions: Some(100),
                max_cycles: Some(1000),
                max_frames: Some(100),
            },
        )
        .unwrap();
    assert_eq!(result.reason, StopReason::Watchpoint);
    assert_eq!(
        created.owner.read_memory("ram", 16, 1).unwrap().bytes,
        vec![1]
    );
    manager.shutdown();
}

#[test]
fn owner_disconnect_pauses_and_admin_recovers_and_transfers() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let admin = created.admin.clone();
    let observer = created.observer.clone();
    let sub = observer.subscribe(EventFilter::default(), 64).unwrap();
    let _ = created.owner.start();
    drop(created.owner);
    let info = wait_for_paused(&sub);
    assert_eq!(info.state, SessionState::Paused);
    let owner = admin.recover_owner().unwrap();
    owner.step_instruction(1).unwrap();
    let old = admin.transfer_ownership().unwrap();
    assert!(matches!(
        owner.step_instruction(1),
        Err(SessionError::NotOwner { .. })
    ));
    old.step_instruction(1).unwrap();
    admin.terminate().unwrap();
    assert!(matches!(
        observer.read_cpu(),
        Err(SessionError::SessionTerminated { .. })
    ));
    manager.shutdown();
}

#[test]
fn abandoned_owner_does_not_block_admin_termination() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let admin = created.admin.clone();
    let observer = created.observer.clone();
    drop(created.owner);
    std::thread::sleep(Duration::from_millis(20));
    admin.terminate().unwrap();
    assert!(matches!(
        observer.metrics(),
        Err(SessionError::SessionTerminated { .. })
    ));
    manager.shutdown();
}

#[test]
fn background_session_can_continue_after_owner_disconnect_when_configured() {
    let manager = manager(FakeConfig::default());
    let mut s = settings();
    s.clock_mode = ClockMode::Unrestricted;
    s.owner_disconnect_policy = OwnerDisconnectPolicy::Continue;
    let created = create(&manager, s);
    let admin = created.admin.clone();
    let observer = created.observer.clone();
    created.owner.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut before = 0;
    while Instant::now() < deadline {
        before = observer.metrics().unwrap().instructions;
        if before > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(before > 0, "background session did not advance");
    drop(created.owner);
    std::thread::sleep(Duration::from_millis(40));
    let after = observer.metrics().unwrap().instructions;
    assert!(
        after > before,
        "configured background session stopped: {before} -> {after}"
    );
    admin.terminate().unwrap();
    manager.shutdown();
}

#[test]
fn slow_observer_gets_lag_and_resync_without_blocking() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let slow = created
        .observer
        .subscribe(EventFilter::default(), 2)
        .unwrap();
    let first = slow.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(matches!(first, SubscriptionMessage::Resync { seq: 0, .. }));
    let start = Instant::now();
    for _ in 0..30 {
        created.owner.step_instruction(1).unwrap();
    }
    assert!(start.elapsed() < Duration::from_secs(2));
    let mut messages = drain(&slow);
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, SubscriptionMessage::Lagged { .. })),
        "expected lag notification, got {messages:?}"
    );
    let lag_pos = messages
        .iter()
        .position(|m| matches!(m, SubscriptionMessage::Lagged { .. }))
        .unwrap();
    assert!(messages[lag_pos + 1..]
        .iter()
        .any(|m| matches!(m, SubscriptionMessage::Resync { .. })));
    // After the resync the queue can deliver new events again.
    created.owner.step_instruction(1).unwrap();
    messages = drain(&slow);
    assert!(!messages.is_empty());
    manager.shutdown();
}

#[test]
fn attachment_is_gap_free_and_events_are_ordered() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let sub = created
        .observer
        .subscribe(EventFilter::default(), 64)
        .unwrap();
    match sub.recv_timeout(Duration::from_secs(1)).unwrap() {
        SubscriptionMessage::Resync { seq, .. } => assert_eq!(seq, 0),
        other => panic!("expected resync, got {other:?}"),
    }
    created.owner.step_instruction(1).unwrap();
    created.owner.step_instruction(1).unwrap();
    let mut events = Vec::new();
    while let Some(msg) = sub.try_recv() {
        if let SubscriptionMessage::Event(ev) = msg {
            events.push(ev.seq);
        }
    }
    assert!(!events.is_empty());
    assert!(
        events.windows(2).all(|w| w[0] < w[1]),
        "events out of order: {events:?}"
    );
    assert_eq!(events[0], 1);
    manager.shutdown();
}

#[test]
fn snapshot_restore_refreshes_observers_and_rejects_mismatches() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let sub = created
        .observer
        .subscribe(EventFilter::default(), 64)
        .unwrap();
    let _ = sub.recv_timeout(Duration::from_secs(1)).unwrap();
    created.owner.step_instruction(2).unwrap();
    let snap = created.owner.snapshot().unwrap();
    created.owner.step_instruction(3).unwrap();
    assert_eq!(created.owner.read_cpu().unwrap().pc, 5);
    let mut bad = snap.clone();
    bad.metadata.backend_version = "wrong-version".into();
    assert!(matches!(
        created.owner.restore_snapshot(bad),
        Err(SessionError::InvalidRequest { .. })
    ));
    assert_eq!(created.owner.read_cpu().unwrap().pc, 5);
    created.owner.restore_snapshot(snap).unwrap();
    assert_eq!(created.owner.read_cpu().unwrap().pc, 2);
    let messages = drain(&sub);
    assert!(messages
        .iter()
        .any(|m| matches!(m, SubscriptionMessage::Resync { cpu: Some(c), .. } if c.pc == 2)));
    manager.shutdown();
}

#[test]
fn bounded_runs_cancel_and_pause_stop_progress_promptly() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let result = created
        .owner
        .run_for_cycles(
            50,
            ExecutionBudget {
                max_instructions: Some(1000),
                max_cycles: Some(1000),
                max_frames: Some(100),
            },
        )
        .unwrap();
    assert_eq!(result.reason, StopReason::Paused);
    assert!(result.delta.position.virtual_cycles >= 50);
    assert_eq!(created.owner.read_cpu().unwrap().pc, 50);

    let flag = Arc::new(AtomicBool::new(true));
    let result = created
        .owner
        .run_with_cancel(
            RunRequest::UntilBreakpoint {
                budget: ExecutionBudget::default(),
            },
            Some(flag),
        )
        .unwrap();
    assert_eq!(result.reason, StopReason::Cancelled);
    assert_eq!(created.owner.read_cpu().unwrap().pc, 50);

    let mut bg = settings();
    bg.clock_mode = ClockMode::Unrestricted;
    bg.batch.max_instructions = 5;
    let running = create(&manager, bg);
    let owner = running.owner;
    let admin = running.admin.clone();
    owner.start().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    owner.pause().unwrap();
    let m1 = owner.metrics().unwrap();
    std::thread::sleep(Duration::from_millis(30));
    let m2 = owner.metrics().unwrap();
    assert_eq!(m1.instructions, m2.instructions);
    admin.terminate().unwrap();
    manager.shutdown();
}

#[test]
fn unsupported_and_temporarily_unavailable_are_distinct() {
    let manager = manager(FakeConfig {
        unsupported_terminal: false,
        temporarily_unavailable_terminal: true,
        step_writes_memory: false,
        frames_every: 0,
        start_halted: false,
        halted_cycles_execute: false,
    });
    let created = create(&manager, settings());
    assert!(matches!(
        created.owner.terminal_input(vec![b'a']),
        Err(SessionError::TemporarilyUnavailable {
            capability: CapabilityKind::TerminalIo,
            ..
        })
    ));
    assert!(matches!(
        created.owner.input(InputEvent {
            device_id: "keypad".into(),
            control_id: "key-0".into(),
            value: true,
        }),
        Err(SessionError::UnsupportedCapability {
            capability: CapabilityKind::Input
        })
    ));
    manager.shutdown();
}

#[test]
fn shutdown_joins_workers_and_closes_subscriptions() {
    let manager = manager(FakeConfig::default());
    let a = create(&manager, settings());
    let b = create(&manager, settings());
    let sub_a = a.observer.subscribe(EventFilter::default(), 8).unwrap();
    let sub_b = b.observer.subscribe(EventFilter::default(), 8).unwrap();
    let _ = sub_a.recv_timeout(Duration::from_secs(1)).unwrap();
    let _ = sub_b.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(manager.worker_count(), 2);
    manager.shutdown();
    assert_eq!(manager.worker_count(), 0);
    let mut closed = false;
    for _ in 0..4 {
        match sub_a.recv_timeout(Duration::from_millis(100)) {
            Ok(SubscriptionMessage::Closed) | Err(SubscriptionWaitError::Closed) => {
                closed = true;
                break;
            }
            Ok(_) => {}
            Err(SubscriptionWaitError::Timeout) => break,
        }
    }
    assert!(closed, "subscription was not closed on shutdown");
    assert!(matches!(
        a.observer.read_cpu(),
        Err(SessionError::SessionTerminated { .. })
    ));
}

#[test]
fn deterministic_results_do_not_depend_on_observation_config() {
    let manager = manager(FakeConfig::default());
    let mut s1 = settings();
    s1.observation = ObservationConfig {
        cpu: CpuObservation::Off,
        memory: vec![],
        framebuffer: false,
        terminal: false,
    };
    let mut s2 = settings();
    s2.observation = ObservationConfig {
        cpu: CpuObservation::EveryInstructions(1),
        memory: vec![MemorySubscription {
            space: "ram".into(),
            address: 16,
            length: 1,
            trigger: MemoryTrigger::Change,
            every_instructions: Some(1),
        }],
        framebuffer: true,
        terminal: true,
    };
    let a = create(&manager, s1);
    let b = create(&manager, s2);
    for _ in 0..20 {
        a.owner.step_instruction(1).unwrap();
        b.owner.step_instruction(1).unwrap();
    }
    let ma = a.owner.metrics().unwrap();
    let mb = b.owner.metrics().unwrap();
    assert_eq!(ma.instructions, mb.instructions);
    assert_eq!(ma.virtual_cycles, mb.virtual_cycles);
    assert_eq!(ma.frames, mb.frames);
    assert_eq!(
        a.owner.read_cpu().unwrap().pc,
        b.owner.read_cpu().unwrap().pc
    );
    assert_eq!(
        a.owner.read_memory("ram", 0, 256).unwrap().bytes,
        b.owner.read_memory("ram", 0, 256).unwrap().bytes
    );
    manager.shutdown();
}

#[test]
fn disassembly_uses_architecture_adapter() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let view = created.owner.disassemble("ram", 0, 3).unwrap();
    assert_eq!(view.architecture.as_str(), "fake");
    assert_eq!(view.instructions.len(), 3);
    assert_eq!(view.instructions[0].address, 0);
    manager.shutdown();
}

#[test]
fn multi_step_reports_the_whole_step_and_stops_on_a_breakpoint() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let delta = created.owner.step_instruction(4).unwrap();
    assert_eq!(delta.instructions, 4);
    assert_eq!(delta.cycles, 4);
    assert_eq!(delta.position.instructions, 4);
    created
        .owner
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 6,
            source: None,
            enabled: true,
        })
        .unwrap();
    let delta = created.owner.step_instruction(10).unwrap();
    assert_eq!(
        delta.instructions, 2,
        "step must not execute the breakpoint"
    );
    assert_eq!(created.owner.read_cpu().unwrap().pc, 6);
    let cycles = created.owner.step_cycles(5).unwrap();
    // PC is already on the breakpoint, so the first instruction executes and
    // the following breakpoint (none) is not the issue: five more cycles run.
    assert_eq!(cycles.cycles, 5);
    assert_eq!(cycles.instructions, 5);
    manager.shutdown();
}

#[test]
fn frame_step_stops_before_a_breakpoint() {
    let manager = manager(FakeConfig {
        frames_every: 1,
        ..FakeConfig::default()
    });
    let created = create(&manager, settings());
    created
        .owner
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 3,
            source: None,
            enabled: true,
        })
        .unwrap();
    let delta = created.owner.step_frames(10).unwrap();
    assert_eq!(created.owner.read_cpu().unwrap().pc, 3);
    assert_eq!(delta.frames, 3);
    assert!(delta.instructions <= 3);
    manager.shutdown();
}

#[test]
fn watchpoint_stop_is_reported_once() {
    let manager = manager(FakeConfig {
        step_writes_memory: true,
        ..FakeConfig::default()
    });
    let created = create(&manager, settings());
    let sub = created
        .observer
        .subscribe(EventFilter::default(), 64)
        .unwrap();
    created
        .owner
        .set_watchpoint(WatchpointSpec {
            space: "ram".into(),
            address: 16,
            length: 1,
            on_write: true,
            enabled: true,
        })
        .unwrap();
    let result = created
        .owner
        .run_for_cycles(
            20,
            ExecutionBudget {
                max_instructions: Some(20),
                max_cycles: Some(20),
                max_frames: Some(20),
            },
        )
        .unwrap();
    assert_eq!(result.reason, StopReason::Watchpoint);
    let stops = drain(&sub)
        .into_iter()
        .filter(|m| {
            matches!(
                m,
                SubscriptionMessage::Event(SessionEvent {
                    payload: SessionEventPayload::Stopped {
                        reason: StopReason::Watchpoint,
                        ..
                    },
                    ..
                })
            )
        })
        .count();
    assert_eq!(stops, 1);
    manager.shutdown();
}

#[test]
fn unreadable_watchpoint_is_not_a_permanent_hit() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    created
        .owner
        .set_watchpoint(WatchpointSpec {
            space: "no-such-space".into(),
            address: 0,
            length: 1,
            on_write: true,
            enabled: true,
        })
        .unwrap();
    let result = created
        .owner
        .run_for_cycles(
            4,
            ExecutionBudget {
                max_instructions: Some(10),
                max_cycles: Some(10),
                max_frames: Some(10),
            },
        )
        .unwrap();
    assert_eq!(result.reason, StopReason::Paused);
    assert_eq!(result.pc, 4);
    manager.shutdown();
}

#[test]
fn failed_run_condition_is_returned_as_an_error() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let err = created.owner.run_until_condition(
        RunCondition::MemoryEquals {
            space: "no-such-space".into(),
            address: 0,
            bytes: vec![1],
        },
        ExecutionBudget {
            max_instructions: Some(10),
            max_cycles: Some(10),
            max_frames: Some(10),
        },
    );
    assert!(
        matches!(err, Err(SessionError::UnmappedMemory { .. })),
        "{err:?}"
    );
    assert_eq!(created.owner.metrics().unwrap().instructions, 0);
    created.owner.step_instruction(1).unwrap();
    manager.shutdown();
}

#[test]
fn halted_background_execution_stays_responsive() {
    let manager = manager(FakeConfig {
        start_halted: true,
        ..FakeConfig::default()
    });
    let mut s = settings();
    s.clock_mode = ClockMode::Unrestricted;
    let created = create(&manager, s);
    let sub = created
        .observer
        .subscribe(EventFilter::default(), 32)
        .unwrap();
    created.owner.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut saw_halt = false;
    while Instant::now() < deadline {
        if let Ok(SubscriptionMessage::Event(ev)) = sub.recv_timeout(Duration::from_millis(50)) {
            if matches!(
                ev.payload,
                SessionEventPayload::Stopped {
                    reason: StopReason::Halted,
                    ..
                }
            ) {
                saw_halt = true;
                break;
            }
        }
    }
    assert!(saw_halt, "a halted background session never became idle");
    assert_eq!(created.owner.read_cpu().unwrap().pc, 0);
    manager.shutdown();
}

#[test]
fn observer_session_info_reports_live_state() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    let info = created.observer.session_info().unwrap();
    assert_eq!(info.session_id, created.session_id);
    assert_eq!(info.state, SessionState::Created);
    created.owner.step_instruction(2).unwrap();
    let info = created.observer.session_info().unwrap();
    assert_eq!(info.session_id, created.session_id);
    assert_eq!(info.revision, 0);
    manager.shutdown();
}

#[test]
fn halted_execution_stops_before_a_breakpoint() {
    let manager = manager(FakeConfig {
        start_halted: true,
        halted_cycles_execute: true,
        ..FakeConfig::default()
    });
    let created = create(&manager, settings());
    created
        .owner
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 3,
            source: None,
            enabled: true,
        })
        .unwrap();
    let stepped = created.owner.step_cycles(20).unwrap();
    assert_eq!(created.owner.read_cpu().unwrap().pc, 3);
    assert_eq!(stepped.cycles, 3);
    manager.shutdown();
}

#[test]
fn halted_run_stops_before_a_breakpoint() {
    let manager = manager(FakeConfig {
        start_halted: true,
        halted_cycles_execute: true,
        ..FakeConfig::default()
    });
    let created = create(&manager, settings());
    created
        .owner
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 3,
            source: None,
            enabled: true,
        })
        .unwrap();
    let run = created
        .owner
        .run_until_breakpoint(ExecutionBudget {
            max_instructions: Some(100),
            max_cycles: Some(100),
            max_frames: Some(100),
        })
        .unwrap();
    assert_eq!(run.reason, StopReason::Breakpoint);
    assert_eq!(run.pc, 3);
    manager.shutdown();
}

#[test]
fn halted_background_stops_at_a_breakpoint() {
    let manager = manager(FakeConfig {
        start_halted: true,
        halted_cycles_execute: true,
        ..FakeConfig::default()
    });
    let mut settings = settings();
    settings.clock_mode = ClockMode::Unrestricted;
    let created = create(&manager, settings);
    created
        .owner
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 4,
            source: None,
            enabled: true,
        })
        .unwrap();
    created.owner.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut paused_at_breakpoint = false;
    while Instant::now() < deadline {
        let info = created.observer.session_info().unwrap();
        let pc = created.owner.read_cpu().unwrap().pc;
        if info.state == SessionState::Paused && pc == 4 {
            paused_at_breakpoint = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        paused_at_breakpoint,
        "background halt ran past the breakpoint: state={:?} pc={}",
        created.observer.session_info().unwrap().state,
        created.owner.read_cpu().unwrap().pc
    );
    manager.shutdown();
}

#[test]
fn terminate_releases_the_worker() {
    let manager = manager(FakeConfig::default());
    let created = create(&manager, settings());
    assert_eq!(manager.worker_count(), 1);
    created.admin.terminate().unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    while manager.worker_count() != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(manager.worker_count(), 0);
    assert!(matches!(
        created.observer.read_cpu(),
        Err(SessionError::SessionTerminated { .. })
    ));
    manager.shutdown();
}

#[test]
fn duplicate_session_ids_are_unique() {
    let manager = manager(FakeConfig::default());
    let a = create(&manager, settings());
    let b = create(&manager, settings());
    assert_ne!(a.session_id, b.session_id);
    manager.shutdown();
}

#[allow(dead_code)]
fn _keep_types_used(_: BTreeMap<String, u64>) {}
