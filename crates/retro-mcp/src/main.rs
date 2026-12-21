use retro_api::*;
use retro_backends::engine;
use retro_daemon::{DaemonClient, DaemonSubscription, RemoteSession};
use retro_engine::{
    Engine, EventFilter, SessionAdmin, SessionObserver, SessionOwner, Subscription,
    SubscriptionMessage,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let s = s.trim().trim_start_matches("0x");
    if !s.len().is_multiple_of(2) {
        return Err("odd number of hex digits".into());
    }
    s.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let text = std::str::from_utf8(pair).map_err(|_| "invalid hex".to_string())?;
            u8::from_str_radix(text, 16).map_err(|_| format!("invalid hex byte '{text}'"))
        })
        .collect()
}

fn event_json(msg: SubscriptionMessage) -> Value {
    match msg {
        SubscriptionMessage::Resync { info, seq, .. } => {
            json!({"kind": "resync", "seq": seq, "info": info})
        }
        SubscriptionMessage::Event(ev) => json!({
            "kind": "event",
            "seq": ev.seq,
            "revision": ev.revision,
            "payload": ev.payload,
        }),
        SubscriptionMessage::Lagged { from_seq, to_seq } => {
            json!({"kind": "lagged", "from_seq": from_seq, "to_seq": to_seq})
        }
        SubscriptionMessage::Closed => json!({"kind": "closed"}),
    }
}

fn budget_from(args: &Value) -> ExecutionBudget {
    let b = ExecutionBudget {
        max_instructions: args.get("max_instructions").and_then(|v| v.as_u64()),
        max_cycles: args.get("max_cycles").and_then(|v| v.as_u64()),
        max_frames: args.get("max_frames").and_then(|v| v.as_u64()),
    };
    if b.max_instructions.is_none() && b.max_cycles.is_none() && b.max_frames.is_none() {
        ExecutionBudget::default()
    } else {
        b
    }
}

trait SessionOps {
    fn info(&self) -> Result<SessionInfo, String>;
    fn capabilities(&self) -> Result<CapabilityCatalog, String>;
    fn start(&self) -> Result<(), String>;
    fn pause(&self) -> Result<(), String>;
    fn reset(&self) -> Result<(), String>;
    fn terminate(&self) -> Result<(), String>;
    fn step(&self, unit: &str, count: u64) -> Result<ExecutionDelta, String>;
    fn run(
        &self,
        mode: &str,
        cycles: Option<u64>,
        condition: Option<Value>,
        budget: ExecutionBudget,
    ) -> Result<RunResult, String>;
    fn metrics(&self) -> Result<MetricsView, String>;
    fn registers(&self) -> Result<CpuStateView, String>;
    fn set_register(&self, id: &str, value: u64) -> Result<(), String>;
    fn read_memory(&self, space: &str, address: u64, length: usize) -> Result<MemoryView, String>;
    fn write_memory(&self, space: &str, address: u64, bytes: Vec<u8>) -> Result<(), String>;
    fn disassemble(
        &self,
        space: &str,
        address: u64,
        count: usize,
    ) -> Result<DisassemblyView, String>;
    fn set_breakpoint(&self, space: &str, address: u64) -> Result<u64, String>;
    fn remove_breakpoint(&self, id: u64) -> Result<(), String>;
    fn breakpoints(&self) -> Result<Vec<BreakpointView>, String>;
    fn snapshot(&self) -> Result<SnapshotPayload, String>;
    fn restore(&self, snapshot: Value) -> Result<(), String>;
    fn frame_hash(&self) -> Result<Value, String>;
    fn input_key(&self, key: &str, value: bool) -> Result<(), String>;
    fn terminal_input(&self, text: &str) -> Result<(), String>;
    fn events(&self, max: usize) -> Result<Vec<Value>, String>;
}

struct LocalOps {
    owner: SessionOwner,
    admin: SessionAdmin,
    observer: SessionObserver,
    events: Subscription,
}

impl LocalOps {
    fn current_info(&self) -> Result<SessionInfo, String> {
        let sub = self
            .observer
            .subscribe(EventFilter::default(), 4)
            .map_err(|e| e.to_string())?;
        match sub.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(SubscriptionMessage::Resync { info, .. }) => Ok(info),
            other => Err(format!("no session info: {other:?}")),
        }
    }
}

impl SessionOps for LocalOps {
    fn info(&self) -> Result<SessionInfo, String> {
        self.current_info()
    }
    fn capabilities(&self) -> Result<CapabilityCatalog, String> {
        self.observer.capabilities().map_err(|e| e.to_string())
    }
    fn start(&self) -> Result<(), String> {
        self.owner.start().map_err(|e| e.to_string())
    }
    fn pause(&self) -> Result<(), String> {
        self.owner.pause().map_err(|e| e.to_string())
    }
    fn reset(&self) -> Result<(), String> {
        self.owner.reset().map_err(|e| e.to_string())
    }
    fn terminate(&self) -> Result<(), String> {
        self.admin.terminate().map_err(|e| e.to_string())
    }
    fn step(&self, unit: &str, count: u64) -> Result<ExecutionDelta, String> {
        match unit {
            "instruction" | "instructions" => self.owner.step_instruction(count),
            "cycles" | "virtual_cycles" => self.owner.step_cycles(count),
            "frames" => self.owner.step_frames(count),
            other => return Err(format!("unknown step unit '{other}'")),
        }
        .map_err(|e| e.to_string())
    }
    fn run(
        &self,
        mode: &str,
        cycles: Option<u64>,
        condition: Option<Value>,
        budget: ExecutionBudget,
    ) -> Result<RunResult, String> {
        match mode {
            "until_breakpoint" => self.owner.run_until_breakpoint(budget),
            "for_cycles" => self
                .owner
                .run_for_cycles(cycles.ok_or_else(|| "missing cycles".to_string())?, budget),
            "until_condition" => {
                let condition: RunCondition = serde_json::from_value(
                    condition.ok_or_else(|| "missing condition".to_string())?,
                )
                .map_err(|e| format!("invalid condition: {e}"))?;
                self.owner.run_until_condition(condition, budget)
            }
            other => return Err(format!("unknown run mode '{other}'")),
        }
        .map_err(|e| e.to_string())
    }
    fn metrics(&self) -> Result<MetricsView, String> {
        self.owner.metrics().map_err(|e| e.to_string())
    }
    fn registers(&self) -> Result<CpuStateView, String> {
        self.owner.read_cpu().map_err(|e| e.to_string())
    }
    fn set_register(&self, id: &str, value: u64) -> Result<(), String> {
        self.owner
            .write_register(id, value)
            .map_err(|e| e.to_string())
    }
    fn read_memory(&self, space: &str, address: u64, length: usize) -> Result<MemoryView, String> {
        self.owner
            .read_memory(space, address, length)
            .map_err(|e| e.to_string())
    }
    fn write_memory(&self, space: &str, address: u64, bytes: Vec<u8>) -> Result<(), String> {
        self.owner
            .write_memory(space, address, bytes)
            .map_err(|e| e.to_string())
    }
    fn disassemble(
        &self,
        space: &str,
        address: u64,
        count: usize,
    ) -> Result<DisassemblyView, String> {
        self.owner
            .disassemble(space, address, count)
            .map_err(|e| e.to_string())
    }
    fn set_breakpoint(&self, space: &str, address: u64) -> Result<u64, String> {
        self.owner
            .set_breakpoint(BreakpointSpec {
                space: space.into(),
                address,
                source: None,
                enabled: true,
            })
            .map_err(|e| e.to_string())
    }
    fn remove_breakpoint(&self, id: u64) -> Result<(), String> {
        self.owner.remove_breakpoint(id).map_err(|e| e.to_string())
    }
    fn breakpoints(&self) -> Result<Vec<BreakpointView>, String> {
        self.owner.breakpoints().map_err(|e| e.to_string())
    }
    fn snapshot(&self) -> Result<SnapshotPayload, String> {
        self.owner.snapshot().map_err(|e| e.to_string())
    }
    fn restore(&self, snapshot: Value) -> Result<(), String> {
        let payload: SnapshotPayload =
            serde_json::from_value(snapshot).map_err(|e| format!("invalid snapshot: {e}"))?;
        self.owner
            .restore_snapshot(payload)
            .map_err(|e| e.to_string())
    }
    fn frame_hash(&self) -> Result<Value, String> {
        let sub = self
            .observer
            .subscribe(EventFilter::default(), 4)
            .map_err(|e| e.to_string())?;
        match sub.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(SubscriptionMessage::Resync {
                frame: Some(frame), ..
            }) => Ok(json!({
                "width": frame.metadata.width,
                "height": frame.metadata.height,
                "format": frame.metadata.format,
                "revision": frame.metadata.revision,
                "hash": format!("{:016x}", fnv1a(&frame.pixels)),
            })),
            _ => Err("session has no framebuffer".into()),
        }
    }
    fn input_key(&self, key: &str, value: bool) -> Result<(), String> {
        self.owner
            .input(InputEvent {
                device_id: "keypad".into(),
                control_id: format!("key-{key}"),
                value,
            })
            .map_err(|e| e.to_string())
    }
    fn terminal_input(&self, text: &str) -> Result<(), String> {
        self.owner
            .terminal_input(text.as_bytes().to_vec())
            .map_err(|e| e.to_string())
    }
    fn events(&self, max: usize) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        while out.len() < max {
            let Some(msg) = self.events.try_recv() else {
                break;
            };
            out.push(event_json(msg));
        }
        Ok(out)
    }
}

struct RemoteOps {
    session: RemoteSession,
    events: DaemonSubscription,
}

impl SessionOps for RemoteOps {
    fn info(&self) -> Result<SessionInfo, String> {
        self.session.current_info().map_err(|e| e.to_string())
    }
    fn capabilities(&self) -> Result<CapabilityCatalog, String> {
        self.session.capabilities().map_err(|e| e.to_string())
    }
    fn start(&self) -> Result<(), String> {
        self.session.start().map_err(|e| e.to_string())
    }
    fn pause(&self) -> Result<(), String> {
        self.session.pause().map_err(|e| e.to_string())
    }
    fn reset(&self) -> Result<(), String> {
        self.session.reset().map_err(|e| e.to_string())
    }
    fn terminate(&self) -> Result<(), String> {
        self.session.terminate().map_err(|e| e.to_string())
    }
    fn step(&self, unit: &str, count: u64) -> Result<ExecutionDelta, String> {
        match unit {
            "instruction" | "instructions" => self.session.step_instruction(count),
            "cycles" | "virtual_cycles" => self.session.step_cycles(count),
            "frames" => self.session.step_frames(count),
            other => return Err(format!("unknown step unit '{other}'")),
        }
        .map_err(|e| e.to_string())
    }
    fn run(
        &self,
        mode: &str,
        cycles: Option<u64>,
        condition: Option<Value>,
        budget: ExecutionBudget,
    ) -> Result<RunResult, String> {
        match mode {
            "until_breakpoint" => self.session.run_until_breakpoint(budget),
            "for_cycles" => self
                .session
                .run_for_cycles(cycles.ok_or_else(|| "missing cycles".to_string())?, budget),
            "until_condition" => {
                let condition: RunCondition = serde_json::from_value(
                    condition.ok_or_else(|| "missing condition".to_string())?,
                )
                .map_err(|e| format!("invalid condition: {e}"))?;
                self.session.run_until_condition(condition, budget)
            }
            other => return Err(format!("unknown run mode '{other}'")),
        }
        .map_err(|e| e.to_string())
    }
    fn metrics(&self) -> Result<MetricsView, String> {
        self.session.metrics().map_err(|e| e.to_string())
    }
    fn registers(&self) -> Result<CpuStateView, String> {
        self.session.read_cpu().map_err(|e| e.to_string())
    }
    fn set_register(&self, id: &str, value: u64) -> Result<(), String> {
        self.session
            .write_register(id, value)
            .map_err(|e| e.to_string())
    }
    fn read_memory(&self, space: &str, address: u64, length: usize) -> Result<MemoryView, String> {
        self.session
            .read_memory(space, address, length)
            .map_err(|e| e.to_string())
    }
    fn write_memory(&self, space: &str, address: u64, bytes: Vec<u8>) -> Result<(), String> {
        self.session
            .write_memory(space, address, bytes)
            .map_err(|e| e.to_string())
    }
    fn disassemble(
        &self,
        space: &str,
        address: u64,
        count: usize,
    ) -> Result<DisassemblyView, String> {
        self.session
            .disassemble(space, address, count)
            .map_err(|e| e.to_string())
    }
    fn set_breakpoint(&self, space: &str, address: u64) -> Result<u64, String> {
        self.session
            .set_breakpoint(BreakpointSpec {
                space: space.into(),
                address,
                source: None,
                enabled: true,
            })
            .map_err(|e| e.to_string())
    }
    fn remove_breakpoint(&self, id: u64) -> Result<(), String> {
        self.session
            .remove_breakpoint(id)
            .map_err(|e| e.to_string())
    }
    fn breakpoints(&self) -> Result<Vec<BreakpointView>, String> {
        self.session.breakpoints().map_err(|e| e.to_string())
    }
    fn snapshot(&self) -> Result<SnapshotPayload, String> {
        self.session.snapshot().map_err(|e| e.to_string())
    }
    fn restore(&self, snapshot: Value) -> Result<(), String> {
        let payload: SnapshotPayload =
            serde_json::from_value(snapshot).map_err(|e| format!("invalid snapshot: {e}"))?;
        self.session
            .restore_snapshot(payload)
            .map_err(|e| e.to_string())
    }
    fn frame_hash(&self) -> Result<Value, String> {
        let sub = self
            .session
            .subscribe(EventFilter::default(), 4)
            .map_err(|e| e.to_string())?;
        match sub.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(SubscriptionMessage::Resync {
                frame: Some(frame), ..
            }) => Ok(json!({
                "width": frame.metadata.width,
                "height": frame.metadata.height,
                "format": frame.metadata.format,
                "revision": frame.metadata.revision,
                "hash": format!("{:016x}", fnv1a(&frame.pixels)),
            })),
            _ => Err("session has no framebuffer".into()),
        }
    }
    fn input_key(&self, key: &str, value: bool) -> Result<(), String> {
        self.session
            .input(InputEvent {
                device_id: "keypad".into(),
                control_id: format!("key-{key}"),
                value,
            })
            .map_err(|e| e.to_string())
    }
    fn terminal_input(&self, text: &str) -> Result<(), String> {
        self.session
            .terminal_input(text.as_bytes().to_vec())
            .map_err(|e| e.to_string())
    }
    fn events(&self, max: usize) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        while out.len() < max {
            let Some(msg) = self.events.try_recv() else {
                break;
            };
            out.push(event_json(msg));
        }
        Ok(out)
    }
}

enum Backend {
    Local(Engine),
    Remote(DaemonClient),
}

struct Server {
    backend: Backend,
    sessions: HashMap<String, Box<dyn SessionOps>>,
}

impl Server {
    fn local() -> Result<Self, String> {
        Ok(Self {
            backend: Backend::Local(engine().map_err(|e| e.to_string())?),
            sessions: HashMap::new(),
        })
    }

    fn remote(socket: &str) -> Result<Self, String> {
        Ok(Self {
            backend: Backend::Remote(DaemonClient::connect(socket).map_err(|e| e.to_string())?),
            sessions: HashMap::new(),
        })
    }

    fn session(&self, id: &str) -> Result<&dyn SessionOps, String> {
        self.sessions
            .get(id)
            .map(|s| s.as_ref())
            .ok_or_else(|| format!("unknown session '{id}'"))
    }

    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let s = |key: &str| -> Result<String, String> {
            args.get(key)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .ok_or_else(|| format!("missing argument '{key}'"))
        };
        let n = |key: &str| -> Result<u64, String> {
            args.get(key)
                .and_then(|v| v.as_u64())
                .ok_or_else(|| format!("missing argument '{key}'"))
        };
        match name {
            "platform.list" => match &self.backend {
                Backend::Local(engine) => Ok(json!({
                    "platforms": engine.platform_descriptors(),
                    "backends": engine.backend_descriptors(),
                    "architectures": engine.architecture_descriptors(),
                    "toolchains": engine.toolchain_descriptors(),
                })),
                Backend::Remote(client) => {
                    let (platforms, backends, architectures, toolchains) =
                        client.platforms().map_err(|e| e.to_string())?;
                    Ok(json!({
                        "platforms": platforms,
                        "backends": backends,
                        "architectures": architectures,
                        "toolchains": toolchains,
                    }))
                }
            },
            "project.build" => {
                let path = s("path")?;
                let output = match &self.backend {
                    Backend::Local(engine) => {
                        let project = engine.open_project(&path).map_err(|e| e.to_string())?;
                        engine
                            .build_project(&project, &|| false)
                            .map_err(|e| e.to_string())?
                    }
                    Backend::Remote(client) => {
                        client.build_project(&path).map_err(|e| e.to_string())?
                    }
                };
                let errors = output
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == DiagnosticSeverity::Error)
                    .count();
                Ok(json!({
                    "ok": errors == 0,
                    "artifact": output.artifact.name,
                    "bytes": output.artifact.bytes.len(),
                    "origin": output.artifact.origin,
                    "symbols": output.artifact.debug_symbols.as_ref().map(|d| d.symbols.len()),
                    "diagnostics": output.diagnostics,
                    "stdout": output.stdout,
                    "stderr": output.stderr,
                }))
            }
            "session.create" => {
                let path = s("path")?;
                let mut settings = SessionSettings::default();
                if let Some(mode) = args.get("clock_mode").and_then(|v| v.as_str()) {
                    settings.clock_mode = match mode {
                        "deterministic" => ClockMode::Deterministic,
                        "unrestricted" => ClockMode::Unrestricted,
                        "realtime" | "real_time" => ClockMode::RealTime,
                        other => return Err(format!("unknown clock_mode '{other}'")),
                    };
                }
                match &self.backend {
                    Backend::Local(engine) => {
                        let project = engine.open_project(&path).map_err(|e| e.to_string())?;
                        let output = engine
                            .build_project(&project, &|| false)
                            .map_err(|e| e.to_string())?;
                        if output
                            .diagnostics
                            .iter()
                            .any(|d| d.severity == DiagnosticSeverity::Error)
                        {
                            return Err(
                                "project build failed; run project.build for diagnostics".into()
                            );
                        }
                        let p = &project.manifest().project;
                        let request = CreateSessionRequest {
                            platform: PlatformId::new(p.platform.clone()),
                            machine_config: MachineConfigId::new(p.machine.clone()),
                            architecture: ArchitectureId::new(p.architecture.clone()),
                            backend: BackendId::new(p.backend.clone()),
                            program: ProgramImage {
                                name: output.artifact.name.clone(),
                                bytes: output.artifact.bytes.clone(),
                                entry: output.artifact.origin,
                                sha256: Some(format!("{:016x}", fnv1a(&output.artifact.bytes))),
                            },
                            settings,
                            debug_symbols: output.artifact.debug_symbols.clone(),
                        };
                        let created = engine.create_session(request).map_err(|e| e.to_string())?;
                        let session_id = created.session_id.0.clone();
                        let info = created.info.clone();
                        let events = created
                            .observer
                            .subscribe(EventFilter::default(), 1024)
                            .map_err(|e| e.to_string())?;
                        self.sessions.insert(
                            session_id.clone(),
                            Box::new(LocalOps {
                                owner: created.owner,
                                admin: created.admin,
                                observer: created.observer,
                                events,
                            }),
                        );
                        Ok(json!({"session_id": session_id, "info": info}))
                    }
                    Backend::Remote(client) => {
                        let session = client
                            .create_session(&path, settings)
                            .map_err(|e| e.to_string())?;
                        let session_id = session.session_id.0.clone();
                        let info = session.info.clone();
                        let events = session
                            .subscribe(EventFilter::default(), 1024)
                            .map_err(|e| e.to_string())?;
                        self.sessions
                            .insert(session_id.clone(), Box::new(RemoteOps { session, events }));
                        Ok(json!({"session_id": session_id, "info": info}))
                    }
                }
            }
            "session.list" => match &self.backend {
                Backend::Local(_) => {
                    let mut list = Vec::new();
                    for (session_id, session) in &self.sessions {
                        list.push(json!({
                            "session_id": session_id,
                            "info": session.info()?,
                        }));
                    }
                    Ok(json!({"sessions": list}))
                }
                Backend::Remote(client) => Ok(json!({
                    "sessions": client.list_sessions().map_err(|e| e.to_string())?,
                })),
            },
            "session.attach" => {
                let sid = s("session_id")?;
                if let Some(existing) = self.sessions.get(&sid) {
                    return Ok(json!({"session_id": sid, "info": existing.info()?}));
                }
                match &self.backend {
                    Backend::Local(_) => Err(format!("unknown session '{sid}'")),
                    Backend::Remote(client) => {
                        let session_id = SessionId::new(sid.clone());
                        let session = client
                            .attach_session(&session_id)
                            .map_err(|e| e.to_string())?;
                        let info = session.info.clone();
                        let events = session
                            .subscribe(EventFilter::default(), 1024)
                            .map_err(|e| e.to_string())?;
                        self.sessions
                            .insert(sid.clone(), Box::new(RemoteOps { session, events }));
                        Ok(json!({"session_id": sid, "info": info}))
                    }
                }
            }
            "session.info" => {
                let sid = s("session_id")?;
                Ok(json!(self.session(&sid)?.info()?))
            }
            "session.capabilities" => {
                let sid = s("session_id")?;
                Ok(json!(self.session(&sid)?.capabilities()?))
            }
            "session.step" => {
                let sid = s("session_id")?;
                let unit = args
                    .get("unit")
                    .and_then(|v| v.as_str())
                    .unwrap_or("instruction");
                let count = args.get("count").and_then(|v| v.as_u64()).unwrap_or(1);
                Ok(json!(self.session(&sid)?.step(unit, count)?))
            }
            "session.run" => {
                let sid = s("session_id")?;
                let mode = args
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("until_breakpoint");
                let cycles = args.get("cycles").and_then(|v| v.as_u64());
                let condition = args.get("condition").cloned();
                let budget = budget_from(&args);
                Ok(json!(self
                    .session(&sid)?
                    .run(mode, cycles, condition, budget)?))
            }
            "session.start" => {
                let sid = s("session_id")?;
                self.session(&sid)?.start()?;
                Ok(json!({"ok": true}))
            }
            "session.pause" => {
                let sid = s("session_id")?;
                self.session(&sid)?.pause()?;
                Ok(json!({"ok": true}))
            }
            "session.reset" => {
                let sid = s("session_id")?;
                self.session(&sid)?.reset()?;
                Ok(json!({"ok": true}))
            }
            "session.terminate" => {
                let sid = s("session_id")?;
                self.session(&sid)?.terminate()?;
                Ok(json!({"ok": true}))
            }
            "session.metrics" => {
                let sid = s("session_id")?;
                Ok(json!(self.session(&sid)?.metrics()?))
            }
            "debugger.registers" => {
                let sid = s("session_id")?;
                Ok(json!(self.session(&sid)?.registers()?))
            }
            "debugger.set_register" => {
                let sid = s("session_id")?;
                let id = s("id")?;
                let value = n("value")?;
                self.session(&sid)?.set_register(&id, value)?;
                Ok(json!({"ok": true}))
            }
            "debugger.memory.read" => {
                let sid = s("session_id")?;
                let space = args.get("space").and_then(|v| v.as_str()).unwrap_or("ram");
                let address = n("address")?;
                let length = n("length")? as usize;
                Ok(json!(self
                    .session(&sid)?
                    .read_memory(space, address, length)?))
            }
            "debugger.memory.write" => {
                let sid = s("session_id")?;
                let space = args.get("space").and_then(|v| v.as_str()).unwrap_or("ram");
                let address = n("address")?;
                let bytes: Vec<u8> = if let Some(hex) = args.get("hex").and_then(|v| v.as_str()) {
                    parse_hex(hex)?
                } else if let Some(arr) = args.get("bytes").and_then(|v| v.as_array()) {
                    arr.iter()
                        .map(|v| {
                            let x = v.as_u64().ok_or_else(|| "bad byte".to_string())?;
                            if x > 255 {
                                return Err(format!("byte value {x} is outside 0..=255"));
                            }
                            Ok(x as u8)
                        })
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    return Err("provide 'hex' or 'bytes'".into());
                };
                self.session(&sid)?.write_memory(space, address, bytes)?;
                Ok(json!({"ok": true}))
            }
            "debugger.disassemble" => {
                let sid = s("session_id")?;
                let space = args.get("space").and_then(|v| v.as_str()).unwrap_or("ram");
                let address = n("address")?;
                let count = args.get("count").and_then(|v| v.as_u64()).unwrap_or(8) as usize;
                Ok(json!(self
                    .session(&sid)?
                    .disassemble(space, address, count)?))
            }
            "debugger.breakpoint.set" => {
                let sid = s("session_id")?;
                let space = args.get("space").and_then(|v| v.as_str()).unwrap_or("ram");
                let address = n("address")?;
                let id = self.session(&sid)?.set_breakpoint(space, address)?;
                Ok(json!({"id": id, "address": address}))
            }
            "debugger.breakpoint.remove" => {
                let sid = s("session_id")?;
                let id = n("id")?;
                self.session(&sid)?.remove_breakpoint(id)?;
                Ok(json!({"ok": true}))
            }
            "debugger.breakpoint.list" => {
                let sid = s("session_id")?;
                Ok(json!(self.session(&sid)?.breakpoints()?))
            }
            "debugger.snapshot" => {
                let sid = s("session_id")?;
                Ok(json!(self.session(&sid)?.snapshot()?))
            }
            "debugger.restore" => {
                let sid = s("session_id")?;
                let snapshot = args
                    .get("snapshot")
                    .cloned()
                    .ok_or_else(|| "missing argument 'snapshot'".to_string())?;
                self.session(&sid)?.restore(snapshot)?;
                Ok(json!({"ok": true}))
            }
            "debugger.frame_hash" => {
                let sid = s("session_id")?;
                self.session(&sid)?.frame_hash()
            }
            "input.key" => {
                let sid = s("session_id")?;
                let key = s("key")?;
                let value = args
                    .get("value")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| "argument 'value' must be a bool".to_string())?;
                self.session(&sid)?.input_key(&key, value)?;
                Ok(json!({"ok": true}))
            }
            "terminal.input" => {
                let sid = s("session_id")?;
                let text = s("text")?;
                self.session(&sid)?.terminal_input(&text)?;
                Ok(json!({"ok": true}))
            }
            "session.events" => {
                let sid = s("session_id")?;
                let max = args.get("max").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
                Ok(json!({"messages": self.session(&sid)?.events(max)?}))
            }
            other => Err(format!("unknown tool '{other}'")),
        }
    }
}

fn tool_schema() -> Value {
    let obj = |properties: Value, required: Vec<&str>| {
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
        })
    };
    let tools = vec![
        json!({"name": "platform.list", "description": "List registered platforms, backends, architectures and toolchains", "inputSchema": obj(json!({}), vec![])}),
        json!({"name": "project.build", "description": "Build a RetroIDE project directory", "inputSchema": obj(json!({"path": {"type": "string"}}), vec!["path"])}),
        json!({"name": "session.create", "description": "Build a project and create a session", "inputSchema": obj(json!({"path": {"type": "string"}, "clock_mode": {"type": "string", "enum": ["deterministic", "unrestricted", "realtime"]}}), vec!["path"])}),
        json!({"name": "session.list", "description": "List sessions (including daemon sessions)", "inputSchema": obj(json!({}), vec![])}),
        json!({"name": "session.attach", "description": "Attach as an observer to an existing session", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "session.info", "description": "Get current session information and capability catalog", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "session.step", "description": "Step instructions, virtual cycles or frames", "inputSchema": obj(json!({"session_id": {"type": "string"}, "unit": {"type": "string", "enum": ["instruction", "cycles", "frames"]}, "count": {"type": "integer"}}), vec!["session_id"])}),
        json!({"name": "session.run", "description": "Run until a breakpoint, for cycles, or until a condition with a budget", "inputSchema": obj(json!({"session_id": {"type": "string"}, "mode": {"type": "string", "enum": ["until_breakpoint", "for_cycles", "until_condition"]}, "cycles": {"type": "integer"}, "condition": {"type": "object"}, "max_instructions": {"type": "integer"}, "max_cycles": {"type": "integer"}, "max_frames": {"type": "integer"}}), vec!["session_id"])}),
        json!({"name": "session.start", "description": "Start continuous execution in the configured clock mode", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "session.pause", "description": "Pause execution", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "session.reset", "description": "Reset the emulated machine", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "session.terminate", "description": "Terminate the session", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "session.metrics", "description": "Read execution metrics", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "session.events", "description": "Drain queued session events", "inputSchema": obj(json!({"session_id": {"type": "string"}, "max": {"type": "integer"}}), vec!["session_id"])}),
        json!({"name": "debugger.registers", "description": "Inspect CPU registers", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "debugger.set_register", "description": "Modify a CPU register", "inputSchema": obj(json!({"session_id": {"type": "string"}, "id": {"type": "string"}, "value": {"type": "integer"}}), vec!["session_id", "id", "value"])}),
        json!({"name": "debugger.memory.read", "description": "Read memory without side effects", "inputSchema": obj(json!({"session_id": {"type": "string"}, "space": {"type": "string"}, "address": {"type": "integer"}, "length": {"type": "integer"}}), vec!["session_id", "address", "length"])}),
        json!({"name": "debugger.memory.write", "description": "Write memory directly", "inputSchema": obj(json!({"session_id": {"type": "string"}, "space": {"type": "string"}, "address": {"type": "integer"}, "hex": {"type": "string"}, "bytes": {"type": "array"}}), vec!["session_id", "address"])}),
        json!({"name": "debugger.disassemble", "description": "Disassemble memory with source mappings", "inputSchema": obj(json!({"session_id": {"type": "string"}, "space": {"type": "string"}, "address": {"type": "integer"}, "count": {"type": "integer"}}), vec!["session_id", "address"])}),
        json!({"name": "debugger.breakpoint.set", "description": "Set an address breakpoint", "inputSchema": obj(json!({"session_id": {"type": "string"}, "space": {"type": "string"}, "address": {"type": "integer"}}), vec!["session_id", "address"])}),
        json!({"name": "debugger.breakpoint.remove", "description": "Remove a breakpoint", "inputSchema": obj(json!({"session_id": {"type": "string"}, "id": {"type": "integer"}}), vec!["session_id", "id"])}),
        json!({"name": "debugger.breakpoint.list", "description": "List breakpoints", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "debugger.snapshot", "description": "Create a snapshot", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "debugger.restore", "description": "Restore a snapshot", "inputSchema": obj(json!({"session_id": {"type": "string"}, "snapshot": {"type": "object"}}), vec!["session_id", "snapshot"])}),
        json!({"name": "debugger.frame_hash", "description": "Get the current framebuffer dimensions and hash", "inputSchema": obj(json!({"session_id": {"type": "string"}}), vec!["session_id"])}),
        json!({"name": "input.key", "description": "Press or release a CHIP-8 keypad key", "inputSchema": obj(json!({"session_id": {"type": "string"}, "key": {"type": "string"}, "value": {"type": "boolean"}}), vec!["session_id", "key", "value"])}),
        json!({"name": "terminal.input", "description": "Send bytes to a CP/M terminal session", "inputSchema": obj(json!({"session_id": {"type": "string"}, "text": {"type": "string"}}), vec!["session_id", "text"])}),
    ];
    json!({"tools": tools})
}

fn handle_line(server: &mut Server, line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": format!("parse error: {e}")}
            }));
        }
    };
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(|v| v.as_str()).unwrap_or("");
    // notification; no response
    id.as_ref()?;
    let id = id.unwrap();
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": request
                .pointer("/params/protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("2024-11-05"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "retro-mcp", "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tool_schema()),
        "tools/call" => {
            let name = request
                .pointer("/params/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = request
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match server.call(name, args) {
                Ok(value) => Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".into())
                    }],
                    "structuredContent": value,
                    "isError": false,
                })),
                Err(e) => Ok(json!({
                    "content": [{"type": "text", "text": e}],
                    "isError": true,
                })),
            }
        }
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut socket = std::env::var("RETROIDE_SOCKET").ok();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--socket" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    eprintln!("retro-mcp: --socket requires a path");
                    std::process::exit(2);
                };
                socket = Some(value.clone());
            }
            "--help" | "-h" => {
                println!("usage: retro-mcp [--socket PATH]");
                return;
            }
            other => {
                eprintln!("retro-mcp: unknown option '{other}'");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    let mut server = match socket.as_deref() {
        Some(path) => match Server::remote(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("retro-mcp: {e}");
                std::process::exit(1);
            }
        },
        None => match Server::local() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("retro-mcp: {e}");
                std::process::exit(1);
            }
        },
    };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&mut server, &line) {
            if writeln!(out, "{}", response).is_err() {
                break;
            }
            let _ = out.flush();
        }
    }
    if let Backend::Local(engine) = &server.backend {
        engine.shutdown();
    }
}
