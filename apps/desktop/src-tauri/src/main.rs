#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use retro_api::*;
use retro_backends::engine;
use retro_daemon::{DaemonClient, DaemonSubscription, RemoteSession};
use retro_engine::{
    Engine, EventFilter, SessionAdmin, SessionObserver, SessionOwner, Subscription,
    SubscriptionMessage,
};
use retro_project::Project;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn event_json(msg: SubscriptionMessage) -> Value {
    match msg {
        SubscriptionMessage::Resync { info, seq, .. } => {
            json!({"kind": "resync", "seq": seq, "info": info})
        }
        SubscriptionMessage::Event(ev) => json!({
            "kind": "event", "seq": ev.seq, "payload": ev.payload
        }),
        SubscriptionMessage::Lagged { from_seq, to_seq } => {
            json!({"kind": "lagged", "from_seq": from_seq, "to_seq": to_seq})
        }
        SubscriptionMessage::Closed => json!({"kind": "closed"}),
    }
}

enum HostSession {
    Local {
        owner: SessionOwner,
        admin: SessionAdmin,
        observer: SessionObserver,
        events: Subscription,
    },
    Remote {
        session: RemoteSession,
        events: DaemonSubscription,
    },
}

impl HostSession {
    fn info(&self) -> Result<SessionInfo, String> {
        match self {
            HostSession::Local { observer, .. } => {
                let sub = observer.subscribe(EventFilter::default(), 4).map_err(err)?;
                match sub.recv_timeout(std::time::Duration::from_secs(1)) {
                    Ok(SubscriptionMessage::Resync { info, .. }) => Ok(info),
                    other => Err(format!("no session info: {other:?}")),
                }
            }
            HostSession::Remote { session, .. } => session.current_info().map_err(err),
        }
    }

    fn step(&self, unit: &str, count: u64) -> Result<ExecutionDelta, String> {
        match self {
            HostSession::Local { owner, .. } => match unit {
                "cycles" => owner.step_cycles(count),
                "frames" => owner.step_frames(count),
                _ => owner.step_instruction(count),
            }
            .map_err(err),
            HostSession::Remote { session, .. } => match unit {
                "cycles" => session.step_cycles(count),
                "frames" => session.step_frames(count),
                _ => session.step_instruction(count),
            }
            .map_err(err),
        }
    }

    fn run(
        &self,
        mode: &str,
        cycles: Option<u64>,
        condition: Option<Value>,
        budget: ExecutionBudget,
    ) -> Result<RunResult, String> {
        match self {
            HostSession::Local { owner, .. } => match mode {
                "for_cycles" => owner.run_for_cycles(cycles.unwrap_or(1000), budget),
                "until_condition" => {
                    let c: RunCondition = serde_json::from_value(
                        condition.ok_or_else(|| "missing condition".to_string())?,
                    )
                    .map_err(err)?;
                    owner.run_until_condition(c, budget)
                }
                _ => owner.run_until_breakpoint(budget),
            }
            .map_err(err),
            HostSession::Remote { session, .. } => match mode {
                "for_cycles" => session.run_for_cycles(cycles.unwrap_or(1000), budget),
                "until_condition" => {
                    let c: RunCondition = serde_json::from_value(
                        condition.ok_or_else(|| "missing condition".to_string())?,
                    )
                    .map_err(err)?;
                    session.run_until_condition(c, budget)
                }
                _ => session.run_until_breakpoint(budget),
            }
            .map_err(err),
        }
    }

    fn start(&self) -> Result<(), String> {
        match self {
            HostSession::Local { owner, .. } => owner.start().map_err(err),
            HostSession::Remote { session, .. } => session.start().map_err(err),
        }
    }
    fn pause(&self) -> Result<(), String> {
        match self {
            HostSession::Local { admin, .. } => admin.pause().map_err(err),
            HostSession::Remote { session, .. } => session.pause().map_err(err),
        }
    }
    fn reset(&self) -> Result<(), String> {
        match self {
            HostSession::Local { admin, .. } => admin.reset().map_err(err),
            HostSession::Remote { session, .. } => session.reset().map_err(err),
        }
    }
    fn terminate(&self) -> Result<(), String> {
        match self {
            HostSession::Local { admin, .. } => admin.terminate().map_err(err),
            HostSession::Remote { session, .. } => session.terminate().map_err(err),
        }
    }
    fn registers(&self) -> Result<CpuStateView, String> {
        match self {
            HostSession::Local { owner, .. } => owner.read_cpu().map_err(err),
            HostSession::Remote { session, .. } => session.read_cpu().map_err(err),
        }
    }
    fn memory_read(&self, address: u64, length: usize) -> Result<MemoryView, String> {
        match self {
            HostSession::Local { owner, .. } => {
                owner.read_memory("ram", address, length).map_err(err)
            }
            HostSession::Remote { session, .. } => {
                session.read_memory("ram", address, length).map_err(err)
            }
        }
    }
    fn memory_write(&self, address: u64, bytes: Vec<u8>) -> Result<(), String> {
        match self {
            HostSession::Local { owner, .. } => {
                owner.write_memory("ram", address, bytes).map_err(err)
            }
            HostSession::Remote { session, .. } => {
                session.write_memory("ram", address, bytes).map_err(err)
            }
        }
    }
    fn disassemble(&self, address: u64, count: usize) -> Result<DisassemblyView, String> {
        match self {
            HostSession::Local { owner, .. } => {
                owner.disassemble("ram", address, count).map_err(err)
            }
            HostSession::Remote { session, .. } => {
                session.disassemble("ram", address, count).map_err(err)
            }
        }
    }
    fn set_breakpoint(&self, address: u64) -> Result<u64, String> {
        let spec = BreakpointSpec {
            space: "ram".into(),
            address,
            source: None,
            enabled: true,
        };
        match self {
            HostSession::Local { owner, .. } => owner.set_breakpoint(spec).map_err(err),
            HostSession::Remote { session, .. } => session.set_breakpoint(spec).map_err(err),
        }
    }
    fn remove_breakpoint(&self, id: u64) -> Result<(), String> {
        match self {
            HostSession::Local { owner, .. } => owner.remove_breakpoint(id).map_err(err),
            HostSession::Remote { session, .. } => session.remove_breakpoint(id).map_err(err),
        }
    }
    fn snapshot(&self) -> Result<SnapshotPayload, String> {
        match self {
            HostSession::Local { owner, .. } => owner.snapshot().map_err(err),
            HostSession::Remote { session, .. } => session.snapshot().map_err(err),
        }
    }
    fn restore(&self, snapshot: Value) -> Result<(), String> {
        let payload: SnapshotPayload = serde_json::from_value(snapshot).map_err(err)?;
        match self {
            HostSession::Local { owner, .. } => owner.restore_snapshot(payload).map_err(err),
            HostSession::Remote { session, .. } => session.restore_snapshot(payload).map_err(err),
        }
    }
    fn input_key(&self, key: &str, value: bool) -> Result<(), String> {
        let event = InputEvent {
            device_id: "keypad".into(),
            control_id: format!("key-{key}"),
            value,
        };
        match self {
            HostSession::Local { owner, .. } => owner.input(event).map_err(err),
            HostSession::Remote { session, .. } => session.input(event).map_err(err),
        }
    }
    fn terminal_input(&self, text: &str) -> Result<(), String> {
        let bytes = text.as_bytes().to_vec();
        match self {
            HostSession::Local { owner, .. } => owner.terminal_input(bytes).map_err(err),
            HostSession::Remote { session, .. } => session.terminal_input(bytes).map_err(err),
        }
    }
    fn events(&self, max: usize) -> Vec<Value> {
        let mut out = Vec::new();
        match self {
            HostSession::Local { events, .. } => {
                while out.len() < max {
                    let Some(msg) = events.try_recv() else { break };
                    out.push(event_json(msg));
                }
            }
            HostSession::Remote { events, .. } => {
                while out.len() < max {
                    let Some(msg) = events.try_recv() else { break };
                    out.push(event_json(msg));
                }
            }
        }
        out
    }
    fn frame(&self) -> Result<Vec<u8>, String> {
        let filter = EventFilter {
            include_cpu: false,
            include_memory: false,
            include_framebuffer: true,
            include_terminal: false,
            include_debugger: false,
            include_metrics: false,
            include_lifecycle: false,
        };
        let msg = match self {
            HostSession::Local { observer, .. } => observer
                .subscribe(filter, 4)
                .map_err(err)?
                .recv_timeout(std::time::Duration::from_secs(1))
                .map_err(|e| format!("{e:?}"))?,
            HostSession::Remote { session, .. } => session
                .subscribe(filter, 4)
                .map_err(err)?
                .recv_timeout(std::time::Duration::from_secs(1))
                .map_err(|e| format!("{e:?}"))?,
        };
        match msg {
            SubscriptionMessage::Resync {
                frame: Some(frame), ..
            } => Ok(frame.pixels.to_vec()),
            _ => Err("session has no framebuffer".into()),
        }
    }
}

enum BackendState {
    Local(Engine),
    Remote(DaemonClient),
}

struct AppState {
    backend: BackendState,
    sessions: Mutex<HashMap<String, HostSession>>,
}

impl AppState {
    fn new() -> Result<Self, String> {
        let backend = match std::env::var("RETROIDE_SOCKET") {
            Ok(path) => BackendState::Remote(DaemonClient::connect(&path).map_err(err)?),
            Err(_) => BackendState::Local(engine().map_err(err)?),
        };
        Ok(Self {
            backend,
            sessions: Mutex::new(HashMap::new()),
        })
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.sessions.lock().unwrap().clear();
        if let BackendState::Local(engine) = &self.backend {
            engine.shutdown();
        }
    }
}

fn with_session<T>(
    state: &tauri::State<AppState>,
    sid: &str,
    f: impl FnOnce(&HostSession) -> Result<T, String>,
) -> Result<T, String> {
    let guard = state.sessions.lock().unwrap();
    let entry = guard
        .get(sid)
        .ok_or_else(|| format!("unknown session '{sid}'"))?;
    f(entry)
}

fn build_output(state: &tauri::State<AppState>, path: &str) -> Result<BuildOutput, String> {
    match &state.backend {
        BackendState::Local(engine) => {
            let project = engine.open_project(path).map_err(err)?;
            engine.build_project(&project, &|| false).map_err(err)
        }
        BackendState::Remote(client) => client.build_project(path).map_err(err),
    }
}

#[tauri::command]
fn platforms(state: tauri::State<AppState>) -> Value {
    match &state.backend {
        BackendState::Local(engine) => json!({
            "platforms": engine.platform_descriptors(),
            "backends": engine.backend_descriptors(),
            "architectures": engine.architecture_descriptors(),
            "toolchains": engine.toolchain_descriptors(),
        }),
        BackendState::Remote(client) => match client.platforms() {
            Ok((platforms, backends, architectures, toolchains)) => json!({
                "platforms": platforms,
                "backends": backends,
                "architectures": architectures,
                "toolchains": toolchains,
            }),
            Err(e) => json!({"error": e.to_string()}),
        },
    }
}

#[tauri::command]
fn open_project(_state: tauri::State<AppState>, path: String) -> Result<Value, String> {
    let project = Project::open(&path).map_err(err)?;
    let mut files = Vec::new();
    for relative in project.list_files().map_err(err)? {
        let Ok(bytes) = project.read_file(&relative) else {
            continue;
        };
        if bytes.len() > 512 * 1024 {
            continue;
        }
        if let Ok(content) = String::from_utf8(bytes) {
            files.push(json!({"path": relative, "content": content}));
        }
    }
    Ok(json!({
        "root": project.root().display().to_string(),
        "manifest": project.manifest(),
        "files": files,
    }))
}

#[tauri::command]
fn save_file(path: String, file: String, content: String) -> Result<(), String> {
    let project = Project::open(&path).map_err(err)?;
    project.write_file(&file, content.as_bytes()).map_err(err)
}

#[tauri::command]
fn build_project(state: tauri::State<AppState>, path: String) -> Result<Value, String> {
    let output = build_output(&state, &path)?;
    Ok(json!({
        "ok": !output.diagnostics.iter().any(|d| d.severity == DiagnosticSeverity::Error),
        "artifact": output.artifact.name,
        "bytes": output.artifact.bytes.len(),
        "origin": output.artifact.origin,
        "diagnostics": output.diagnostics,
        "stdout": output.stdout,
        "stderr": output.stderr,
    }))
}

#[tauri::command]
fn create_session(
    state: tauri::State<AppState>,
    path: String,
    clock_mode: Option<String>,
) -> Result<Value, String> {
    let mut settings = SessionSettings::default();
    settings.clock_mode = match clock_mode.as_deref().unwrap_or("deterministic") {
        "unrestricted" => ClockMode::Unrestricted,
        "realtime" | "real_time" => ClockMode::RealTime,
        _ => ClockMode::Deterministic,
    };
    match &state.backend {
        BackendState::Local(engine) => {
            let project = engine.open_project(&path).map_err(err)?;
            let output = engine.build_project(&project, &|| false).map_err(err)?;
            if output
                .diagnostics
                .iter()
                .any(|d| d.severity == DiagnosticSeverity::Error)
            {
                return Err("build failed".into());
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
            let created = engine.create_session(request).map_err(err)?;
            let session_id = created.session_id.0.clone();
            let info = created.info.clone();
            let events = created
                .observer
                .subscribe(EventFilter::default(), 4096)
                .map_err(err)?;
            state.sessions.lock().unwrap().insert(
                session_id.clone(),
                HostSession::Local {
                    owner: created.owner,
                    admin: created.admin,
                    observer: created.observer,
                    events,
                },
            );
            Ok(json!({"session_id": session_id, "info": info}))
        }
        BackendState::Remote(client) => {
            let session = client.create_session(&path, settings).map_err(err)?;
            let session_id = session.session_id.0.clone();
            let info = session.info.clone();
            let events = session
                .subscribe(EventFilter::default(), 4096)
                .map_err(err)?;
            state
                .sessions
                .lock()
                .unwrap()
                .insert(session_id.clone(), HostSession::Remote { session, events });
            Ok(json!({"session_id": session_id, "info": info}))
        }
    }
}

#[tauri::command]
fn list_sessions(state: tauri::State<AppState>) -> Result<Value, String> {
    match &state.backend {
        BackendState::Remote(client) => Ok(json!({
            "sessions": client.list_sessions().map_err(err)?,
        })),
        BackendState::Local(_) => {
            let guard = state.sessions.lock().unwrap();
            let mut sessions = Vec::new();
            for (session_id, session) in guard.iter() {
                if let Ok(info) = session.info() {
                    sessions.push(json!({"session_id": session_id, "info": info}));
                }
            }
            Ok(json!({"sessions": sessions}))
        }
    }
}

#[tauri::command]
fn attach_session(state: tauri::State<AppState>, session_id: String) -> Result<Value, String> {
    if let Some(existing) = state.sessions.lock().unwrap().get(&session_id) {
        return Ok(json!({"session_id": session_id, "info": existing.info()?}));
    }
    match &state.backend {
        BackendState::Local(_) => Err(format!("unknown session '{session_id}'")),
        BackendState::Remote(client) => {
            let id = SessionId::new(session_id.clone());
            let session = client.attach_session(&id).map_err(err)?;
            let info = session.info.clone();
            let events = session
                .subscribe(EventFilter::default(), 4096)
                .map_err(err)?;
            state
                .sessions
                .lock()
                .unwrap()
                .insert(session_id.clone(), HostSession::Remote { session, events });
            Ok(json!({"session_id": session_id, "info": info}))
        }
    }
}

#[tauri::command]
fn session_step(
    state: tauri::State<AppState>,
    session_id: String,
    unit: Option<String>,
    count: Option<u64>,
) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.step(unit.as_deref().unwrap_or("instruction"), count.unwrap_or(1))?)
            .map_err(err)
    })
}

#[tauri::command]
fn session_run(
    state: tauri::State<AppState>,
    session_id: String,
    mode: Option<String>,
    cycles: Option<u64>,
    condition: Option<Value>,
    max_instructions: Option<u64>,
    max_cycles: Option<u64>,
    max_frames: Option<u64>,
) -> Result<Value, String> {
    let budget = ExecutionBudget {
        max_instructions: Some(max_instructions.unwrap_or(5000)),
        max_cycles: Some(max_cycles.unwrap_or(200_000)),
        max_frames: Some(max_frames.unwrap_or(120)),
    };
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.run(
            mode.as_deref().unwrap_or("until_breakpoint"),
            cycles,
            condition,
            budget,
        )?)
        .map_err(err)
    })
}

#[tauri::command]
fn session_start(state: tauri::State<AppState>, session_id: String) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.start())
}

#[tauri::command]
fn session_pause(state: tauri::State<AppState>, session_id: String) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.pause())
}

#[tauri::command]
fn session_reset(state: tauri::State<AppState>, session_id: String) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.reset())
}

#[tauri::command]
fn session_registers(state: tauri::State<AppState>, session_id: String) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.registers()?).map_err(err)
    })
}

#[tauri::command]
fn session_memory_read(
    state: tauri::State<AppState>,
    session_id: String,
    address: u64,
    length: usize,
) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.memory_read(address, length)?).map_err(err)
    })
}

#[tauri::command]
fn session_memory_write(
    state: tauri::State<AppState>,
    session_id: String,
    address: u64,
    hex: String,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| {
        let clean = hex.trim().trim_start_matches("0x");
        let mut bytes = Vec::new();
        for chunk in clean.as_bytes().as_chunks::<2>().0 {
            let text = std::str::from_utf8(chunk).map_err(err)?;
            bytes.push(u8::from_str_radix(text, 16).map_err(err)?);
        }
        s.memory_write(address, bytes)
    })
}

#[tauri::command]
fn session_disassemble(
    state: tauri::State<AppState>,
    session_id: String,
    address: u64,
    count: usize,
) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.disassemble(address, count)?).map_err(err)
    })
}

#[tauri::command]
fn session_set_breakpoint(
    state: tauri::State<AppState>,
    session_id: String,
    address: u64,
) -> Result<u64, String> {
    with_session(&state, &session_id, |s| s.set_breakpoint(address))
}

#[tauri::command]
fn session_remove_breakpoint(
    state: tauri::State<AppState>,
    session_id: String,
    id: u64,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.remove_breakpoint(id))
}

#[tauri::command]
fn session_snapshot(state: tauri::State<AppState>, session_id: String) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.snapshot()?).map_err(err)
    })
}

#[tauri::command]
fn session_restore(
    state: tauri::State<AppState>,
    session_id: String,
    snapshot: Value,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.restore(snapshot))
}

#[tauri::command]
fn session_input_key(
    state: tauri::State<AppState>,
    session_id: String,
    key: String,
    value: bool,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.input_key(&key, value))
}

#[tauri::command]
fn session_terminal_input(
    state: tauri::State<AppState>,
    session_id: String,
    text: String,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.terminal_input(&text))
}

#[tauri::command]
fn session_terminate(state: tauri::State<AppState>, session_id: String) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.terminate())
}

#[tauri::command]
fn session_events(
    state: tauri::State<AppState>,
    session_id: String,
    max: Option<usize>,
) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        Ok(json!({"messages": s.events(max.unwrap_or(100))}))
    })
}

#[tauri::command]
fn session_frame(
    state: tauri::State<AppState>,
    session_id: String,
) -> Result<tauri::ipc::Response, String> {
    with_session(&state, &session_id, |s| {
        Ok(tauri::ipc::Response::new(s.frame()?))
    })
}

fn main() {
    let state = AppState::new().expect("initialize engine");
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            platforms,
            open_project,
            save_file,
            build_project,
            create_session,
            list_sessions,
            attach_session,
            session_step,
            session_run,
            session_start,
            session_pause,
            session_reset,
            session_registers,
            session_memory_read,
            session_memory_write,
            session_disassemble,
            session_set_breakpoint,
            session_remove_breakpoint,
            session_snapshot,
            session_restore,
            session_input_key,
            session_terminal_input,
            session_terminate,
            session_events,
            session_frame,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenRetroIDE");
}
