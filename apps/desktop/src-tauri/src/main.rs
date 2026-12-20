#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use retro_api::*;
use retro_backends::engine;
use retro_engine::{
    Engine, EventFilter, SessionAdmin, SessionObserver, SessionOwner, Subscription,
    SubscriptionMessage,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

struct SessionEntry {
    owner: SessionOwner,
    admin: SessionAdmin,
    observer: SessionObserver,
    events: Subscription,
}

struct AppState {
    engine: Engine,
    sessions: Mutex<HashMap<String, SessionEntry>>,
}

impl AppState {
    fn new() -> Result<Self, String> {
        Ok(Self {
            engine: engine().map_err(|e| e.to_string())?,
            sessions: Mutex::new(HashMap::new()),
        })
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.engine.shutdown();
    }
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[tauri::command]
fn platforms(state: tauri::State<AppState>) -> Value {
    json!({
        "platforms": state.engine.platform_descriptors(),
        "backends": state.engine.backend_descriptors(),
        "architectures": state.engine.architecture_descriptors(),
        "toolchains": state.engine.toolchain_descriptors(),
    })
}

#[tauri::command]
fn open_project(state: tauri::State<AppState>, path: String) -> Result<Value, String> {
    let project = state.engine.open_project(&path).map_err(err)?;
    let files = project.read_source_files().map_err(err)?;
    Ok(json!({
        "root": project.root(),
        "manifest": project.manifest(),
        "files": files,
    }))
}

#[tauri::command]
fn save_file(
    state: tauri::State<AppState>,
    path: String,
    file: String,
    content: String,
) -> Result<(), String> {
    let project = state.engine.open_project(&path).map_err(err)?;
    project.write_file(&file, content.as_bytes()).map_err(err)
}

#[tauri::command]
fn build_project(state: tauri::State<AppState>, path: String) -> Result<Value, String> {
    let project = state.engine.open_project(&path).map_err(err)?;
    let output = state
        .engine
        .build_project(&project, &|| false)
        .map_err(err)?;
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
    let project = state.engine.open_project(&path).map_err(err)?;
    let output = state
        .engine
        .build_project(&project, &|| false)
        .map_err(err)?;
    if output
        .diagnostics
        .iter()
        .any(|d| d.severity == DiagnosticSeverity::Error)
    {
        return Err("build failed".into());
    }
    let p = &project.manifest().project;
    let mut settings = SessionSettings::default();
    settings.clock_mode = match clock_mode.as_deref().unwrap_or("deterministic") {
        "unrestricted" => ClockMode::Unrestricted,
        "realtime" | "real_time" => ClockMode::RealTime,
        _ => ClockMode::Deterministic,
    };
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
    let created = state.engine.create_session(request).map_err(err)?;
    let session_id = created.session_id.0.clone();
    let info = created.info.clone();
    let events = created
        .observer
        .subscribe(EventFilter::default(), 4096)
        .map_err(err)?;
    state.sessions.lock().unwrap().insert(
        session_id.clone(),
        SessionEntry {
            owner: created.owner,
            admin: created.admin,
            observer: created.observer,
            events,
        },
    );
    Ok(json!({"session_id": session_id, "info": info}))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn with_session<T>(
    state: &tauri::State<AppState>,
    sid: &str,
    f: impl FnOnce(&mut SessionEntry) -> Result<T, String>,
) -> Result<T, String> {
    let mut guard = state.sessions.lock().unwrap();
    let entry = guard
        .get_mut(sid)
        .ok_or_else(|| format!("unknown session '{sid}'"))?;
    f(entry)
}

#[tauri::command]
fn session_step(
    state: tauri::State<AppState>,
    session_id: String,
    unit: Option<String>,
    count: Option<u64>,
) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        let count = count.unwrap_or(1);
        let delta = match unit.as_deref().unwrap_or("instruction") {
            "cycles" => s.owner.step_cycles(count),
            "frames" => s.owner.step_frames(count),
            _ => s.owner.step_instruction(count),
        }
        .map_err(err)?;
        serde_json::to_value(delta).map_err(err)
    })
}

#[tauri::command]
fn session_run(
    state: tauri::State<AppState>,
    session_id: String,
    mode: Option<String>,
    cycles: Option<u64>,
    condition: Option<Value>,
) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        let result = match mode.as_deref().unwrap_or("until_breakpoint") {
            "for_cycles" => s
                .owner
                .run_for_cycles(cycles.unwrap_or(1000), ExecutionBudget::default()),
            "until_condition" => {
                let c: RunCondition = serde_json::from_value(
                    condition.ok_or_else(|| "missing condition".to_string())?,
                )
                .map_err(err)?;
                s.owner.run_until_condition(c, ExecutionBudget::default())
            }
            _ => s.owner.run_until_breakpoint(ExecutionBudget::default()),
        }
        .map_err(err)?;
        serde_json::to_value(result).map_err(err)
    })
}

#[tauri::command]
fn session_registers(state: tauri::State<AppState>, session_id: String) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.owner.read_cpu().map_err(err)?).map_err(err)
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
        serde_json::to_value(s.owner.read_memory("ram", address, length).map_err(err)?).map_err(err)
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
        s.owner.write_memory("ram", address, bytes).map_err(err)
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
        serde_json::to_value(s.owner.disassemble("ram", address, count).map_err(err)?).map_err(err)
    })
}

#[tauri::command]
fn session_set_breakpoint(
    state: tauri::State<AppState>,
    session_id: String,
    address: u64,
) -> Result<u64, String> {
    with_session(&state, &session_id, |s| {
        s.owner
            .set_breakpoint(BreakpointSpec {
                space: "ram".into(),
                address,
                source: None,
                enabled: true,
            })
            .map_err(err)
    })
}

#[tauri::command]
fn session_remove_breakpoint(
    state: tauri::State<AppState>,
    session_id: String,
    id: u64,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| {
        s.owner.remove_breakpoint(id).map_err(err)
    })
}

#[tauri::command]
fn session_snapshot(state: tauri::State<AppState>, session_id: String) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        serde_json::to_value(s.owner.snapshot().map_err(err)?).map_err(err)
    })
}

#[tauri::command]
fn session_restore(
    state: tauri::State<AppState>,
    session_id: String,
    snapshot: Value,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| {
        let payload: SnapshotPayload = serde_json::from_value(snapshot).map_err(err)?;
        s.owner.restore_snapshot(payload).map_err(err)
    })
}

#[tauri::command]
fn session_input_key(
    state: tauri::State<AppState>,
    session_id: String,
    key: String,
    value: bool,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| {
        s.owner
            .input(InputEvent {
                device_id: "keypad".into(),
                control_id: format!("key-{key}"),
                value,
            })
            .map_err(err)
    })
}

#[tauri::command]
fn session_terminal_input(
    state: tauri::State<AppState>,
    session_id: String,
    text: String,
) -> Result<(), String> {
    with_session(&state, &session_id, |s| {
        s.owner.terminal_input(text.into_bytes()).map_err(err)
    })
}

#[tauri::command]
fn session_terminate(state: tauri::State<AppState>, session_id: String) -> Result<(), String> {
    with_session(&state, &session_id, |s| s.admin.terminate().map_err(err))
}

#[tauri::command]
fn session_events(
    state: tauri::State<AppState>,
    session_id: String,
    max: Option<usize>,
) -> Result<Value, String> {
    with_session(&state, &session_id, |s| {
        let max = max.unwrap_or(100);
        let mut out = Vec::new();
        while out.len() < max {
            let Some(msg) = s.events.try_recv() else {
                break;
            };
            out.push(match msg {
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
            });
        }
        Ok(json!({"messages": out}))
    })
}

#[tauri::command]
fn session_frame(
    state: tauri::State<AppState>,
    session_id: String,
) -> Result<tauri::ipc::Response, String> {
    with_session(&state, &session_id, |s| {
        let sub = s
            .observer
            .subscribe(
                EventFilter {
                    include_cpu: false,
                    include_memory: false,
                    include_framebuffer: true,
                    include_terminal: false,
                    include_debugger: false,
                    include_metrics: false,
                    include_lifecycle: false,
                },
                4,
            )
            .map_err(err)?;
        match sub.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(SubscriptionMessage::Resync {
                frame: Some(frame), ..
            }) => Ok(tauri::ipc::Response::new(frame.pixels.to_vec())),
            _ => Err("session has no framebuffer".into()),
        }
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
            session_step,
            session_run,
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
