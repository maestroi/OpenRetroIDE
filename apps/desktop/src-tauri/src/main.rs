#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use retro_api::*;
use retro_backends::engine;
use retro_daemon::{DaemonClient, DaemonSubscription, RemoteSession};
use retro_engine::{
    Engine, EventFilter, SessionAdmin, SessionObserver, SessionOwner, Subscription,
    SubscriptionMessage,
};
use retro_platform::{PlatformDescriptor, ToolchainDescriptor};
use retro_project::{load_user_settings, save_user_settings, Project, UserSettings};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

mod templates;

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
            HostSession::Local { observer, .. } => observer.session_info().map_err(err),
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
    fn memory_read(&self, space: &str, address: u64, length: usize) -> Result<MemoryView, String> {
        match self {
            HostSession::Local { owner, .. } => {
                owner.read_memory(space, address, length).map_err(err)
            }
            HostSession::Remote { session, .. } => {
                session.read_memory(space, address, length).map_err(err)
            }
        }
    }
    fn memory_write(&self, space: &str, address: u64, bytes: Vec<u8>) -> Result<(), String> {
        match self {
            HostSession::Local { owner, .. } => {
                owner.write_memory(space, address, bytes).map_err(err)
            }
            HostSession::Remote { session, .. } => {
                session.write_memory(space, address, bytes).map_err(err)
            }
        }
    }
    fn disassemble(
        &self,
        space: &str,
        address: u64,
        count: usize,
    ) -> Result<DisassemblyView, String> {
        match self {
            HostSession::Local { owner, .. } => {
                owner.disassemble(space, address, count).map_err(err)
            }
            HostSession::Remote { session, .. } => {
                session.disassemble(space, address, count).map_err(err)
            }
        }
    }
    fn set_breakpoint(&self, space: &str, address: u64) -> Result<u64, String> {
        let spec = BreakpointSpec {
            space: space.into(),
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
    fn breakpoints(&self) -> Result<Vec<BreakpointView>, String> {
        match self {
            HostSession::Local { owner, .. } => owner.breakpoints().map_err(err),
            HostSession::Remote { session, .. } => session.breakpoints().map_err(err),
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
    fn input_key(&self, device_id: &str, control_id: &str, value: bool) -> Result<(), String> {
        let event = InputEvent {
            device_id: device_id.into(),
            control_id: control_id.into(),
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
    let mut skipped = Vec::new();
    for relative in project.list_files().map_err(err)? {
        match project.read_file(&relative) {
            Ok(bytes) if bytes.len() > 512 * 1024 => skipped.push(json!({
                "path": relative,
                "reason": "larger than 512 KB, so it was not opened in the editor",
            })),
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(content) => files.push(json!({"path": relative, "content": content})),
                Err(_) => skipped.push(json!({
                    "path": relative,
                    "reason": "not a text file",
                })),
            },
            Err(e) => skipped.push(json!({
                "path": relative,
                "reason": e.to_string(),
            })),
        }
    }
    let artifacts = project
        .list_artifacts()
        .map_err(err)?
        .into_iter()
        .map(|(path, bytes)| json!({"path": path, "bytes": bytes}))
        .collect::<Vec<_>>();
    Ok(json!({
        "root": project
            .root()
            .canonicalize()
            .unwrap_or_else(|_| project.root().to_path_buf())
            .display()
            .to_string(),
        "manifest": project.manifest(),
        "files": files,
        "artifacts": artifacts,
        "skipped": skipped,
    }))
}

#[tauri::command]
fn save_file(path: String, file: String, content: String) -> Result<(), String> {
    let project = Project::open(&path).map_err(err)?;
    project.write_file(&file, content.as_bytes()).map_err(err)
}

fn source_map_json(output: &BuildOutput) -> Vec<Value> {
    output
        .artifact
        .debug_symbols
        .as_ref()
        .map(|symbols| {
            symbols
                .source_map
                .iter()
                .map(|entry| {
                    json!({
                        "address": entry.address,
                        "length": entry.length,
                        "file": entry.span.file,
                        "start_line": entry.span.start_line,
                        "start_column": entry.span.start_column,
                        "end_line": entry.span.end_line,
                        "end_column": entry.span.end_column,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn build_failure_message(output: &BuildOutput) -> String {
    let mut lines = vec!["The build failed, so the program was not started.".to_string()];
    for diagnostic in &output.diagnostics {
        let location = diagnostic
            .span
            .as_ref()
            .map(|span| format!("{}:{}:{}", span.file, span.start_line, span.start_column))
            .unwrap_or_else(|| "project".into());
        lines.push(format!("{location}: {}", diagnostic.message));
    }
    if !output.stderr.trim().is_empty() {
        lines.push(output.stderr.trim().to_string());
    }
    lines.join("\n")
}

#[tauri::command]
fn build_project(state: tauri::State<AppState>, path: String) -> Result<Value, String> {
    let output = build_output(&state, &path)?;
    let ok = !output
        .diagnostics
        .iter()
        .any(|d| d.severity == DiagnosticSeverity::Error);
    Ok(json!({
        "ok": ok,
        "artifact": output.artifact.name,
        "bytes": output.artifact.bytes.len(),
        "origin": output.artifact.origin,
        "diagnostics": output.diagnostics,
        "stdout": output.stdout,
        "stderr": output.stderr,
        "source_map": source_map_json(&output),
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
                return Err(build_failure_message(&output));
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
            Ok(json!({
                "session_id": session_id,
                "info": info,
                "artifact": output.artifact.name,
                "bytes": output.artifact.bytes.len(),
                "source_map": source_map_json(&output),
            }))
        }
        BackendState::Remote(client) => {
            let session = client.create_session(&path, settings).map_err(err)?;
            let session_id = session.session_id.0.clone();
            let info = session.info.clone();
            let events = session
                .subscribe(EventFilter::default(), 4096)
                .map_err(err)?;
            let artifact = Project::open(&path)
                .ok()
                .map(|project| project.manifest().build.output.clone());
            state
                .sessions
                .lock()
                .unwrap()
                .insert(session_id.clone(), HostSession::Remote { session, events });
            Ok(json!({
                "session_id": session_id,
                "info": info,
                "artifact": artifact,
                "bytes": 0,
                "source_map": [],
            }))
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
    space: Option<String>,
    address: u64,
    length: usize,
) -> Result<Value, String> {
    let space = space.unwrap_or_else(|| "ram".into());
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.memory_read(&space, address, length)?).map_err(err)
    })
}

#[tauri::command]
fn session_memory_write(
    state: tauri::State<AppState>,
    session_id: String,
    space: Option<String>,
    address: u64,
    hex: String,
) -> Result<(), String> {
    let space = space.unwrap_or_else(|| "ram".into());
    with_session(&state, &session_id, |s| {
        let clean = hex.trim().trim_start_matches("0x");
        let mut bytes = Vec::new();
        for chunk in clean.as_bytes().as_chunks::<2>().0 {
            let text = std::str::from_utf8(chunk).map_err(err)?;
            bytes.push(u8::from_str_radix(text, 16).map_err(err)?);
        }
        s.memory_write(&space, address, bytes)
    })
}

#[tauri::command]
fn session_disassemble(
    state: tauri::State<AppState>,
    session_id: String,
    space: Option<String>,
    address: u64,
    count: usize,
) -> Result<Value, String> {
    let space = space.unwrap_or_else(|| "ram".into());
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.disassemble(&space, address, count)?).map_err(err)
    })
}

#[tauri::command]
fn session_set_breakpoint(
    state: tauri::State<AppState>,
    session_id: String,
    space: Option<String>,
    address: u64,
) -> Result<u64, String> {
    let space = space.unwrap_or_else(|| "ram".into());
    with_session(&state, &session_id, |s| s.set_breakpoint(&space, address))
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
    device_id: String,
    control_id: String,
    value: bool,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| {
        s.input_key(&device_id, &control_id, value)
    })
}

#[tauri::command]
fn session_info(state: tauri::State<AppState>, session_id: String) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.info()?).map_err(err)
    })
}

#[tauri::command]
fn session_breakpoints(state: tauri::State<AppState>, session_id: String) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.breakpoints()?).map_err(err)
    })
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

fn platform_descriptors(state: &AppState) -> Result<Vec<PlatformDescriptor>, String> {
    match &state.backend {
        BackendState::Local(engine) => Ok(engine.platform_descriptors()),
        BackendState::Remote(client) => {
            let (platforms, _, _, _) = client.platforms().map_err(err)?;
            Ok(platforms)
        }
    }
}

fn toolchain_descriptors(state: &AppState) -> Result<Vec<ToolchainDescriptor>, String> {
    match &state.backend {
        BackendState::Local(engine) => Ok(engine.toolchain_descriptors()),
        BackendState::Remote(client) => {
            let (_, _, _, toolchains) = client.platforms().map_err(err)?;
            Ok(toolchains)
        }
    }
}

fn toolchain_supports(
    state: &AppState,
    platform: &str,
    architecture: &str,
    toolchain: &str,
) -> Result<(), String> {
    let toolchains = toolchain_descriptors(state)?;
    let Some(found) = toolchains.iter().find(|item| item.id.as_str() == toolchain) else {
        return Err(format!("The toolchain {toolchain} is not available."));
    };
    if !found.platforms.iter().any(|id| id.as_str() == platform)
        || !found
            .architectures
            .iter()
            .any(|id| id.as_str() == architecture)
    {
        return Err(format!(
            "{toolchain} cannot build {platform} programs for the {architecture} architecture. Choose a matching architecture and toolchain."
        ));
    }
    Ok(())
}

fn combo_allowed(
    platforms: &[PlatformDescriptor],
    platform: &str,
    machine: &str,
    architecture: &str,
    backend: &str,
    toolchain: &str,
) -> bool {
    platforms.iter().any(|item| {
        item.id.as_str() == platform
            && item.machine_configs.iter().any(|config| {
                config.id.as_str() == machine
                    && config
                        .architectures
                        .iter()
                        .any(|id| id.as_str() == architecture)
                    && config.backends.iter().any(|id| id.as_str() == backend)
                    && config.toolchains.iter().any(|id| id.as_str() == toolchain)
            })
    })
}

fn validate_project_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a project name.".into());
    }
    if name.len() > 64 {
        return Err("Use a project name of 64 characters or fewer.".into());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ')
    {
        return Err(
            "Use letters, numbers, spaces, dashes or underscores in the project name.".into(),
        );
    }
    Ok(name.to_string())
}

fn folder_slug(name: &str) -> String {
    let slug = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    if slug.is_empty() {
        "project".into()
    } else {
        slug
    }
}

fn example_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    roots.push(manifest.join("../../.."));
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd.clone());
        if let Some(parent) = cwd.parent() {
            roots.push(parent.to_path_buf());
            if let Some(grand) = parent.parent() {
                roots.push(grand.to_path_buf());
            }
        }
    }
    roots
}

fn collect_examples(dir: &Path, depth: usize, out: &mut Vec<Value>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_examples(&path, depth + 1, out);
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) != Some("retroide.toml") {
            continue;
        }
        let Some(root) = path.parent() else {
            continue;
        };
        let Ok(project) = Project::open(root) else {
            continue;
        };
        let manifest = project.manifest();
        out.push(json!({
            "name": manifest.project.name,
            "platform": manifest.project.platform,
            "architecture": manifest.project.architecture,
            "path": root.canonicalize().unwrap_or_else(|_| root.to_path_buf()).display().to_string(),
        }));
    }
}

#[tauri::command]
fn list_examples() -> Result<Value, String> {
    let mut examples = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for root in example_roots() {
        let examples_dir = root.join("examples");
        if !examples_dir.is_dir() {
            continue;
        }
        let mut found = Vec::new();
        collect_examples(&examples_dir, 0, &mut found);
        for example in found {
            let path = example
                .get("path")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            if path.is_empty() || !seen.insert(path) {
                continue;
            }
            examples.push(example);
        }
        if !examples.is_empty() {
            break;
        }
    }
    examples.sort_by(|a, b| {
        let left = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let right = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
        left.cmp(right)
    });
    Ok(json!({ "examples": examples }))
}

#[tauri::command]
fn default_projects_dir() -> Result<String, String> {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let dir = PathBuf::from(home).join("OpenRetroIDE");
    std::fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "Could not create the projects folder {}: {e}",
            dir.display()
        )
    })?;
    Ok(dir.display().to_string())
}

#[tauri::command]
fn pick_directory(title: String) -> Result<Option<String>, String> {
    let output = std::process::Command::new("zenity")
        .args(["--file-selection", "--directory", "--title", &title])
        .output()
        .map_err(|e| {
            format!("Could not open the folder picker ({e}). Type the folder path instead.")
        })?;
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if message.is_empty() {
            "The folder picker closed without a selection.".into()
        } else {
            message
        });
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        Ok(None)
    } else {
        Ok(Some(path))
    }
}

#[tauri::command]
fn project_templates(platform: String, toolchain: String) -> Result<Value, String> {
    Ok(json!({ "templates": templates::templates_for(&platform, &toolchain) }))
}

#[tauri::command]
fn create_project(
    state: tauri::State<AppState>,
    parent: String,
    name: String,
    platform: String,
    machine: String,
    architecture: String,
    backend: String,
    toolchain: String,
    template: String,
) -> Result<Value, String> {
    let name = validate_project_name(&name)?;
    let platforms = platform_descriptors(&state)?;
    if !combo_allowed(
        &platforms,
        &platform,
        &machine,
        &architecture,
        &backend,
        &toolchain,
    ) {
        return Err(
            "That combination of platform, machine, architecture and toolchain is not available."
                .into(),
        );
    }
    toolchain_supports(&state, &platform, &architecture, &toolchain)?;
    let parent_path = PathBuf::from(parent.trim());
    if parent.trim().is_empty() {
        return Err("Choose a folder for the new project.".into());
    }
    std::fs::create_dir_all(&parent_path)
        .map_err(|e| format!("Could not use {}: {e}", parent_path.display()))?;
    let folder = folder_slug(&name);
    let root = parent_path.join(&folder);
    if root.exists() {
        let empty = std::fs::read_dir(&root)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(format!(
                "A folder named {folder} already exists in that location. Choose a different name or location."
            ));
        }
    }
    let starter = templates::starter(&platform, &toolchain, &template, &name)?;
    let manifest = templates::manifest_for(
        &name,
        &folder,
        &platform,
        &machine,
        &architecture,
        &backend,
        &toolchain,
        &starter,
    );
    templates::write_starter_project(&root, &manifest, &starter.source)?;
    Ok(json!({ "path": root.display().to_string() }))
}

#[tauri::command]
fn create_project_file(
    path: String,
    file: String,
    content: String,
    include_in_build: bool,
) -> Result<(), String> {
    let mut project = Project::open(&path).map_err(err)?;
    project
        .create_file(&file, content.as_bytes(), include_in_build)
        .map_err(err)
}

#[tauri::command]
fn delete_project_file(path: String, file: String) -> Result<(), String> {
    let mut project = Project::open(&path).map_err(err)?;
    project.delete_file(&file).map_err(err)
}

#[tauri::command]
fn rename_project_file(path: String, from: String, to: String) -> Result<(), String> {
    let mut project = Project::open(&path).map_err(err)?;
    project.rename_file(&from, &to).map_err(err)
}

#[tauri::command]
fn list_artifacts(path: String) -> Result<Value, String> {
    let project = Project::open(&path).map_err(err)?;
    let artifacts = project
        .list_artifacts()
        .map_err(err)?
        .into_iter()
        .map(|(path, bytes)| json!({"path": path, "bytes": bytes}))
        .collect::<Vec<_>>();
    Ok(json!({ "artifacts": artifacts }))
}

#[tauri::command]
fn load_settings() -> Result<Value, String> {
    let settings = load_user_settings().map_err(err)?;
    serde_json::to_value(settings).map_err(err)
}

#[tauri::command]
fn save_settings(settings: UserSettings) -> Result<(), String> {
    save_user_settings(&settings).map_err(err)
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
            session_info,
            session_breakpoints,
            list_examples,
            default_projects_dir,
            pick_directory,
            project_templates,
            create_project,
            create_project_file,
            delete_project_file,
            rename_project_file,
            list_artifacts,
            load_settings,
            save_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenRetroIDE");
}
