use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("retro-mcp-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == "build" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(name);
        if from.is_dir() {
            copy_dir_all(&from, &to);
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

fn copy_example(platform: &str, name: &str, label: &str) -> PathBuf {
    let src = repo_root().join("examples").join(platform).join(name);
    let dst = temp_dir(label).join(name);
    copy_dir_all(&src, &dst);
    dst
}

struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn start() -> Self {
        Self::start_with_socket(None)
    }

    fn start_with_socket(socket: Option<&Path>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_retro-mcp"));
        if let Some(socket) = socket {
            command.env("RETROIDE_SOCKET", socket);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn retro-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin: Some(stdin),
            stdout,
            next_id: 1,
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", msg).unwrap();
        stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        {
            let stdin = self.stdin.as_mut().unwrap();
            writeln!(stdin, "{}", msg).unwrap();
            stdin.flush().unwrap();
        }
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], id, "response id mismatch: {response}");
        response
    }

    fn tool(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let resp = self.request("tools/call", json!({"name": name, "arguments": args}));
        let result = &resp["result"];
        if result["isError"].as_bool().unwrap_or(false) {
            return Err(result["content"][0]["text"]
                .as_str()
                .unwrap_or("tool error")
                .to_string());
        }
        Ok(result["structuredContent"].clone())
    }

    fn close(mut self) {
        self.stdin.take();
        let _ = self.child.wait();
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[test]
fn mcp_rejects_memory_bytes_outside_u8() {
    let mut mcp = Mcp::start();
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}),
    );
    mcp.notify("notifications/initialized", json!({}));
    let err = mcp
        .tool(
            "debugger.memory.write",
            json!({"session_id": "missing", "address": 0, "bytes": [256]}),
        )
        .unwrap_err();
    assert!(
        err.contains("outside 0..=255"),
        "truncated byte was accepted: {err}"
    );
    mcp.close();
}

#[test]
fn mcp_lists_tools_and_platforms() {
    let mut mcp = Mcp::start();
    let init = mcp.request(
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "retro-mcp");
    mcp.notify("notifications/initialized", json!({}));
    let list = mcp.request("tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"session.create"));
    assert!(names.contains(&"debugger.breakpoint.set"));
    assert!(names.contains(&"terminal.input"));
    let platforms = mcp.tool("platform.list", json!({})).unwrap();
    let text = platforms.to_string();
    assert!(text.contains("chip8"));
    assert!(text.contains("cpm"));
    assert!(text.contains("qwen8080"));
    assert!(text.contains("zx-spectrum"));
    assert!(text.contains("zx-spectrum-48k"));
    assert!(text.contains("z80"));
    assert!(text.contains("z80-asm"));
    mcp.close();
}

#[test]
fn mcp_can_build_run_and_debug_chip8_and_qwen8080() {
    let mut mcp = Mcp::start();
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}),
    );
    mcp.notify("notifications/initialized", json!({}));

    // CHIP-8 build + debug vertical slice.
    let chip8 = copy_example("chip8", "graphics", "chip8");
    let created = mcp
        .tool(
            "session.create",
            json!({"path": chip8.to_str().unwrap(), "clock_mode": "deterministic"}),
        )
        .unwrap();
    let sid = created["session_id"].as_str().unwrap().to_string();
    let bp = mcp
        .tool(
            "debugger.breakpoint.set",
            json!({"session_id": sid, "address": 0x20a}),
        )
        .unwrap();
    assert_eq!(bp["address"], 0x20a);
    let run = mcp
        .tool(
            "session.run",
            json!({"session_id": sid, "mode": "until_breakpoint"}),
        )
        .unwrap();
    assert_eq!(run["reason"], "Breakpoint");
    assert_eq!(run["pc"], 0x20a);
    let regs = mcp
        .tool("debugger.registers", json!({"session_id": sid}))
        .unwrap();
    assert_eq!(regs["pc"], 0x20a);
    let disasm = mcp
        .tool(
            "debugger.disassemble",
            json!({"session_id": sid, "address": 0x200, "count": 5}),
        )
        .unwrap();
    assert!(disasm["instructions"][0]["text"] == "CLS");
    assert!(disasm["instructions"][4]["source"]["file"] == "src/main.asm");
    let frame = mcp
        .tool("debugger.frame_hash", json!({"session_id": sid}))
        .unwrap();
    assert_eq!(frame["width"], 64);
    assert_eq!(frame["height"], 32);
    let snap = mcp
        .tool("debugger.snapshot", json!({"session_id": sid}))
        .unwrap();
    mcp.tool(
        "session.step",
        json!({"session_id": sid, "unit": "instruction", "count": 2}),
    )
    .unwrap();
    mcp.tool(
        "debugger.restore",
        json!({"session_id": sid, "snapshot": snap}),
    )
    .unwrap();
    let regs = mcp
        .tool("debugger.registers", json!({"session_id": sid}))
        .unwrap();
    assert_eq!(regs["pc"], 0x20a);
    let events = mcp
        .tool("session.events", json!({"session_id": sid, "max": 100}))
        .unwrap();
    assert!(events["messages"].as_array().unwrap().len() >= 2);
    mcp.tool("session.terminate", json!({"session_id": sid}))
        .unwrap();

    // Z80 CP/M example builds through the Z80 assembler toolchain.
    let cpm_z80 = copy_example("cpm", "hello-z80", "cpm-z80");
    let build = mcp
        .tool("project.build", json!({"path": cpm_z80.to_str().unwrap()}))
        .unwrap();
    assert_eq!(build["ok"], true);
    assert_eq!(build["bytes"], 33);

    // ZX Spectrum 48K example builds through the same Z80 toolchain.
    let spectrum = copy_example("zx-spectrum", "border", "spectrum");
    let build = mcp
        .tool("project.build", json!({"path": spectrum.to_str().unwrap()}))
        .unwrap();
    assert_eq!(build["ok"], true);
    assert_eq!(build["bytes"], 17);

    // Qwen8080 CP/M build + run + terminal output + debug vertical slice.
    let cpm = copy_example("cpm", "hello", "cpm");
    let build = mcp
        .tool("project.build", json!({"path": cpm.to_str().unwrap()}))
        .unwrap();
    assert_eq!(build["ok"], true);
    assert_eq!(build["bytes"], 31);
    let created = mcp
        .tool(
            "session.create",
            json!({"path": cpm.to_str().unwrap(), "clock_mode": "deterministic"}),
        )
        .unwrap();
    let sid = created["session_id"].as_str().unwrap().to_string();
    mcp.tool(
        "debugger.breakpoint.set",
        json!({"session_id": sid, "address": 0x105}),
    )
    .unwrap();
    let run = mcp
        .tool(
            "session.run",
            json!({"session_id": sid, "mode": "until_breakpoint"}),
        )
        .unwrap();
    assert_eq!(run["reason"], "Breakpoint");
    assert_eq!(run["pc"], 0x105);
    let disasm = mcp
        .tool(
            "debugger.disassemble",
            json!({"session_id": sid, "address": 0x100, "count": 4}),
        )
        .unwrap();
    assert_eq!(disasm["instructions"][0]["text"], "MVI C, 0x09");
    assert_eq!(disasm["instructions"][1]["text"], "LXI D, 0x0109");
    mcp.tool(
        "debugger.memory.write",
        json!({"session_id": sid, "address": 0x200, "hex": "DEADBEEF"}),
    )
    .unwrap();
    let mem = mcp
        .tool(
            "debugger.memory.read",
            json!({"session_id": sid, "address": 0x200, "length": 4}),
        )
        .unwrap();
    assert_eq!(mem["bytes"], json!([0xDE, 0xAD, 0xBE, 0xEF]));
    // Continue: prints through BDOS and halts.
    let run = mcp
        .tool(
            "session.run",
            json!({"session_id": sid, "mode": "until_breakpoint"}),
        )
        .unwrap();
    assert_eq!(run["reason"], "Halted");
    assert_eq!(run["pc"], 0x109);
    let events = mcp
        .tool("session.events", json!({"session_id": sid, "max": 100}))
        .unwrap();
    let found = events["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["payload"]["kind"] == "terminal_output" && m["payload"]["bytes"][0] == 72);
    assert!(found, "expected terminal output event: {events}");
    mcp.tool("session.terminate", json!({"session_id": sid}))
        .unwrap();

    let _ = std::fs::remove_dir_all(chip8.parent().unwrap());
    let _ = std::fs::remove_dir_all(cpm.parent().unwrap());
    let _ = std::fs::remove_dir_all(cpm_z80.parent().unwrap());
    let _ = std::fs::remove_dir_all(spectrum.parent().unwrap());
    mcp.close();
}

#[test]
fn mcp_daemon_session_can_be_observed_by_another_client() {
    let dir = temp_dir("mcp-daemon");
    let socket = dir.join("daemon.sock");
    let server = retro_daemon::DaemonServer::bind(&socket).unwrap();
    let control = server.control();
    let join = std::thread::spawn(move || server.serve());
    let project = copy_example("chip8", "graphics", "mcp-daemon");

    let mut mcp = Mcp::start_with_socket(Some(&socket));
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}),
    );
    mcp.notify("notifications/initialized", json!({}));
    let created = mcp
        .tool(
            "session.create",
            json!({"path": project.to_str().unwrap(), "clock_mode": "deterministic"}),
        )
        .unwrap();
    let sid = created["session_id"].as_str().unwrap().to_string();
    mcp.tool(
        "debugger.breakpoint.set",
        json!({"session_id": sid, "address": 0x20a}),
    )
    .unwrap();
    let run = mcp
        .tool(
            "session.run",
            json!({"session_id": sid, "mode": "until_breakpoint"}),
        )
        .unwrap();
    assert_eq!(run["reason"], "Breakpoint");
    assert_eq!(run["pc"], 0x20a);

    let human = retro_daemon::DaemonClient::connect(&socket).unwrap();
    let sessions = human.list_sessions().unwrap();
    assert!(sessions.iter().any(|s| s.session_id.0 == sid));
    let attached = human
        .attach_session(&retro_api::SessionId::new(sid.clone()))
        .unwrap();
    assert_eq!(attached.read_cpu().unwrap().pc, 0x20a);
    let sub = attached
        .subscribe(retro_engine::EventFilter::default(), 32)
        .unwrap();
    match sub.recv_timeout(std::time::Duration::from_secs(1)).unwrap() {
        retro_api::SubscriptionMessage::Resync {
            frame: Some(frame), ..
        } => {
            assert_eq!(frame.pixels.len(), 256);
            assert!(frame.pixels.iter().any(|&b| b != 0));
        }
        other => panic!("expected resync frame, got {other:?}"),
    }

    // Closing MCP does not delete the daemon session.
    mcp.close();
    let sessions = human.list_sessions().unwrap();
    assert!(sessions.iter().any(|s| s.session_id.0 == sid));
    drop(sub);
    drop(attached);
    drop(human);
    control.shutdown();
    join.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(project.parent().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}
