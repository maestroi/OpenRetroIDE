use retro_api::*;
use retro_backends::engine;
use retro_engine::{
    Engine, EventFilter, SessionAdmin, SessionObserver, SessionOwner, Subscription,
    SubscriptionMessage,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};

struct McpSession {
    owner: SessionOwner,
    admin: SessionAdmin,
    _observer: SessionObserver,
    events: Subscription,
}

struct Server {
    engine: Engine,
    sessions: HashMap<String, McpSession>,
}

impl Server {
    fn new() -> Result<Self, String> {
        Ok(Self {
            engine: engine().map_err(|e| e.to_string())?,
            sessions: HashMap::new(),
        })
    }

    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let a = |key: &str| -> Result<&Value, String> {
            args.get(key)
                .ok_or_else(|| format!("missing argument '{key}'"))
        };
        let s = |key: &str| -> Result<String, String> {
            a(key)?
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("argument '{key}' must be a string"))
        };
        let n = |key: &str| -> Result<u64, String> {
            a(key)?
                .as_u64()
                .ok_or_else(|| format!("argument '{key}' must be a non-negative integer"))
        };
        match name {
            "platform.list" => Ok(json!({
                "platforms": self.engine.platform_descriptors(),
                "backends": self.engine.backend_descriptors(),
                "architectures": self.engine.architecture_descriptors(),
                "toolchains": self.engine.toolchain_descriptors(),
            })),
            "project.build" => {
                let path = s("path")?;
                let project = self.engine.open_project(&path).map_err(|e| e.to_string())?;
                let output = self
                    .engine
                    .build_project(&project, &|| false)
                    .map_err(|e| e.to_string())?;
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
                let project = self.engine.open_project(&path).map_err(|e| e.to_string())?;
                let output = self
                    .engine
                    .build_project(&project, &|| false)
                    .map_err(|e| e.to_string())?;
                if output
                    .diagnostics
                    .iter()
                    .any(|d| d.severity == DiagnosticSeverity::Error)
                {
                    return Err("project build failed; run project.build for diagnostics".into());
                }
                let p = &project.manifest().project;
                let mut settings = SessionSettings::default();
                if let Some(mode) = args.get("clock_mode").and_then(|v| v.as_str()) {
                    settings.clock_mode = match mode {
                        "deterministic" => ClockMode::Deterministic,
                        "unrestricted" => ClockMode::Unrestricted,
                        "realtime" | "real_time" => ClockMode::RealTime,
                        other => return Err(format!("unknown clock_mode '{other}'")),
                    };
                }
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
                let created = self
                    .engine
                    .create_session(request)
                    .map_err(|e| e.to_string())?;
                let session_id = created.session_id.0.clone();
                let info = created.info.clone();
                let events = created
                    .observer
                    .subscribe(EventFilter::default(), 1024)
                    .map_err(|e| e.to_string())?;
                self.sessions.insert(
                    session_id.clone(),
                    McpSession {
                        owner: created.owner,
                        admin: created.admin,
                        _observer: created.observer,
                        events,
                    },
                );
                Ok(json!({
                    "session_id": session_id,
                    "info": info,
                }))
            }
            "session.info" => {
                let sid = s("session_id")?;
                let session = self.session(&sid)?;
                let sub = session
                    ._observer
                    .subscribe(EventFilter::default(), 4)
                    .map_err(|e| e.to_string())?;
                match sub.recv_timeout(std::time::Duration::from_secs(1)) {
                    Ok(SubscriptionMessage::Resync { info, .. }) => Ok(json!(info)),
                    other => Err(format!("no session info: {other:?}")),
                }
            }
            "session.capabilities" => {
                let sid = s("session_id")?;
                let session = self.session(&sid)?;
                let caps = session
                    ._observer
                    .capabilities()
                    .map_err(|e| e.to_string())?;
                Ok(json!(caps))
            }
            "session.step" => {
                let sid = s("session_id")?;
                let session = self.session(&sid)?;
                let unit = args
                    .get("unit")
                    .and_then(|v| v.as_str())
                    .unwrap_or("instruction");
                let count = args.get("count").and_then(|v| v.as_u64()).unwrap_or(1);
                let delta = match unit {
                    "instruction" | "instructions" => session.owner.step_instruction(count),
                    "cycles" | "virtual_cycles" => session.owner.step_cycles(count),
                    "frames" => session.owner.step_frames(count),
                    other => return Err(format!("unknown step unit '{other}'")),
                }
                .map_err(|e| e.to_string())?;
                Ok(json!(delta))
            }
            "session.run" => {
                let sid = s("session_id")?;
                let session = self.session(&sid)?;
                let mode = args
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("until_breakpoint");
                let budget = ExecutionBudget {
                    max_instructions: args.get("max_instructions").and_then(|v| v.as_u64()),
                    max_cycles: args.get("max_cycles").and_then(|v| v.as_u64()),
                    max_frames: args.get("max_frames").and_then(|v| v.as_u64()),
                };
                let budget = if budget.max_instructions.is_none()
                    && budget.max_cycles.is_none()
                    && budget.max_frames.is_none()
                {
                    ExecutionBudget::default()
                } else {
                    budget
                };
                let result = match mode {
                    "until_breakpoint" => session.owner.run_until_breakpoint(budget),
                    "for_cycles" => {
                        let cycles = n("cycles")?;
                        session.owner.run_for_cycles(cycles, budget)
                    }
                    "until_condition" => {
                        let condition: RunCondition =
                            serde_json::from_value(a("condition")?.clone())
                                .map_err(|e| format!("invalid condition: {e}"))?;
                        session.owner.run_until_condition(condition, budget)
                    }
                    other => return Err(format!("unknown run mode '{other}'")),
                }
                .map_err(|e| e.to_string())?;
                Ok(json!(result))
            }
            "session.start" => {
                let sid = s("session_id")?;
                self.session(&sid)?
                    .owner
                    .start()
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "session.pause" => {
                let sid = s("session_id")?;
                self.session(&sid)?
                    .owner
                    .pause()
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "session.reset" => {
                let sid = s("session_id")?;
                self.session(&sid)?
                    .owner
                    .reset()
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "session.terminate" => {
                let sid = s("session_id")?;
                self.session(&sid)?
                    .admin
                    .terminate()
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "session.metrics" => {
                let sid = s("session_id")?;
                let m = self
                    .session(&sid)?
                    .owner
                    .metrics()
                    .map_err(|e| e.to_string())?;
                Ok(json!(m))
            }
            "debugger.registers" => {
                let sid = s("session_id")?;
                let cpu = self
                    .session(&sid)?
                    .owner
                    .read_cpu()
                    .map_err(|e| e.to_string())?;
                Ok(json!(cpu))
            }
            "debugger.set_register" => {
                let sid = s("session_id")?;
                let id = s("id")?;
                let value = n("value")?;
                self.session(&sid)?
                    .owner
                    .write_register(&id, value)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "debugger.memory.read" => {
                let sid = s("session_id")?;
                let space = args.get("space").and_then(|v| v.as_str()).unwrap_or("ram");
                let address = n("address")?;
                let length = n("length")? as usize;
                let view = self
                    .session(&sid)?
                    .owner
                    .read_memory(space, address, length)
                    .map_err(|e| e.to_string())?;
                Ok(json!(view))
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
                            v.as_u64()
                                .map(|x| x as u8)
                                .ok_or_else(|| "bad byte".to_string())
                        })
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    return Err("provide 'hex' or 'bytes'".into());
                };
                self.session(&sid)?
                    .owner
                    .write_memory(space, address, bytes)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "debugger.disassemble" => {
                let sid = s("session_id")?;
                let space = args.get("space").and_then(|v| v.as_str()).unwrap_or("ram");
                let address = n("address")?;
                let count = args.get("count").and_then(|v| v.as_u64()).unwrap_or(8) as usize;
                let view = self
                    .session(&sid)?
                    .owner
                    .disassemble(space, address, count)
                    .map_err(|e| e.to_string())?;
                Ok(json!(view))
            }
            "debugger.breakpoint.set" => {
                let sid = s("session_id")?;
                let space = args.get("space").and_then(|v| v.as_str()).unwrap_or("ram");
                let address = n("address")?;
                let id = self
                    .session(&sid)?
                    .owner
                    .set_breakpoint(BreakpointSpec {
                        space: space.into(),
                        address,
                        source: None,
                        enabled: true,
                    })
                    .map_err(|e| e.to_string())?;
                Ok(json!({"id": id, "address": address}))
            }
            "debugger.breakpoint.remove" => {
                let sid = s("session_id")?;
                let id = n("id")?;
                self.session(&sid)?
                    .owner
                    .remove_breakpoint(id)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "debugger.breakpoint.list" => {
                let sid = s("session_id")?;
                let bps = self
                    .session(&sid)?
                    .owner
                    .breakpoints()
                    .map_err(|e| e.to_string())?;
                Ok(json!(bps))
            }
            "debugger.snapshot" => {
                let sid = s("session_id")?;
                let snap = self
                    .session(&sid)?
                    .owner
                    .snapshot()
                    .map_err(|e| e.to_string())?;
                Ok(json!(snap))
            }
            "debugger.restore" => {
                let sid = s("session_id")?;
                let payload: SnapshotPayload = serde_json::from_value(a("snapshot")?.clone())
                    .map_err(|e| format!("invalid snapshot: {e}"))?;
                self.session(&sid)?
                    .owner
                    .restore_snapshot(payload)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "debugger.frame_hash" => {
                let sid = s("session_id")?;
                let session = self.session(&sid)?;
                let sub = session
                    ._observer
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
            "input.key" => {
                let sid = s("session_id")?;
                let key = s("key")?;
                let value = a("value")?
                    .as_bool()
                    .ok_or("argument 'value' must be a bool")?;
                self.session(&sid)?
                    .owner
                    .input(InputEvent {
                        device_id: "keypad".into(),
                        control_id: format!("key-{key}"),
                        value,
                    })
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "terminal.input" => {
                let sid = s("session_id")?;
                let text = s("text")?;
                self.session(&sid)?
                    .owner
                    .terminal_input(text.into_bytes())
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "session.events" => {
                let sid = s("session_id")?;
                let max = args.get("max").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
                let session = self.session(&sid)?;
                let mut out = Vec::new();
                while out.len() < max {
                    let Some(msg) = session.events.try_recv() else {
                        break;
                    };
                    out.push(match msg {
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
                    });
                }
                Ok(json!({"messages": out}))
            }
            other => Err(format!("unknown tool '{other}'")),
        }
    }

    fn session(&self, id: &str) -> Result<&McpSession, String> {
        self.sessions
            .get(id)
            .ok_or_else(|| format!("unknown session '{id}'"))
    }
}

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
        json!({"name": "session.create", "description": "Build a project and create an in-process session", "inputSchema": obj(json!({"path": {"type": "string"}, "clock_mode": {"type": "string", "enum": ["deterministic", "unrestricted", "realtime"]}}), vec!["path"])}),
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
    let mut server = match Server::new() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("retro-mcp: {e}");
            std::process::exit(1);
        }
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
    server.sessions.clear();
    server.engine.shutdown();
}
