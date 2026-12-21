use retro_api::*;
use retro_daemon::{DaemonAdminAction, DaemonClient, DaemonControl, DaemonServer};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("retro-daemon-{label}-{}-{id}", std::process::id()));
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

struct DaemonHarness {
    socket: PathBuf,
    control: DaemonControl,
    join: Option<JoinHandle<Result<(), SessionError>>>,
    dir: PathBuf,
}

impl DaemonHarness {
    fn start(label: &str) -> Self {
        let dir = temp_dir(label);
        let socket = dir.join("daemon.sock");
        let server = DaemonServer::bind(&socket).unwrap();
        let control = server.control();
        let join = thread::spawn(move || server.serve());
        Self {
            socket,
            control,
            join: Some(join),
            dir,
        }
    }
    fn client(&self) -> DaemonClient {
        DaemonClient::connect(&self.socket).unwrap()
    }
    fn stop(mut self) {
        self.control.shutdown();
        if let Some(join) = self.join.take() {
            join.join().unwrap().unwrap();
        }
        assert!(
            !self.socket.exists(),
            "daemon socket should be removed on shutdown"
        );
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn default_settings() -> SessionSettings {
    SessionSettings::default()
}

fn task_count() -> usize {
    std::fs::read_dir("/proc/self/task")
        .map(|entries| entries.count())
        .unwrap_or(0)
}

fn wait_until(mut f: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn dropped_subscription_releases_its_handler_thread() {
    let daemon = DaemonHarness::start("sub-drop");
    let project = copy_example("chip8", "graphics", "chip8");
    let client = daemon.client();
    let session = client
        .create_session(project.to_str().unwrap(), default_settings())
        .unwrap();
    thread::sleep(Duration::from_millis(30));
    let before = task_count();
    let events = session
        .subscribe(retro_session::EventFilter::default(), 8)
        .unwrap();
    let _ = events.recv_timeout(Duration::from_millis(200));
    drop(events);
    let released = wait_until(|| task_count() <= before, Duration::from_secs(2));
    assert!(
        released,
        "subscription handler leaked: before={before} now={}",
        task_count()
    );
    drop(session);
    drop(client);
    daemon.stop();
    let _ = std::fs::remove_dir_all(project.parent().unwrap());
}

#[test]
fn remote_session_streams_binary_frames_and_rejects_non_owner_commands() {
    let daemon = DaemonHarness::start("frames");
    let project = copy_example("chip8", "graphics", "chip8");
    let client_a = daemon.client();
    let session = client_a
        .create_session(project.to_str().unwrap(), default_settings())
        .unwrap();
    let events = session
        .subscribe(retro_session::EventFilter::default(), 128)
        .unwrap();
    session
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 0x20a,
            source: None,
            enabled: true,
        })
        .unwrap();
    let run = session
        .run_until_breakpoint(ExecutionBudget::default())
        .unwrap();
    assert_eq!(run.reason, StopReason::Breakpoint);
    assert_eq!(run.pc, 0x20a);
    let mut saw_frame = false;
    for _ in 0..64 {
        match events.recv_timeout(Duration::from_millis(200)) {
            Ok(retro_api::SubscriptionMessage::Event(ev)) => {
                if let Some(frame) = ev.frame {
                    assert_eq!(frame.metadata.width, 64);
                    assert_eq!(frame.metadata.height, 32);
                    assert_eq!(frame.pixels.len(), 256);
                    assert!(frame.pixels.iter().any(|&b| b != 0));
                    saw_frame = true;
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(saw_frame, "expected a binary framebuffer event");

    let client_b = daemon.client();
    let sessions = client_b.list_sessions().unwrap();
    assert!(sessions.iter().any(|s| s.session_id == session.session_id));
    let observer = client_b.attach_session(&session.session_id).unwrap();
    assert_eq!(observer.read_cpu().unwrap().pc, 0x20a);
    assert!(matches!(
        observer.step_instruction(1),
        Err(SessionError::NotOwner { .. })
    ));
    let resync = observer
        .subscribe(retro_session::EventFilter::default(), 8)
        .unwrap()
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    match resync {
        retro_api::SubscriptionMessage::Resync {
            frame: Some(frame), ..
        } => {
            assert_eq!(frame.pixels.len(), 256);
            assert!(frame.pixels.iter().any(|&b| b != 0));
        }
        other => panic!("expected resync with frame, got {other:?}"),
    }
    session.terminate().unwrap();
    drop(events);
    drop(observer);
    drop(session);
    drop(client_a);
    drop(client_b);
    daemon.stop();
    let _ = std::fs::remove_dir_all(project.parent().unwrap());
}

#[test]
fn owner_disconnect_pauses_by_default_and_continue_policy_keeps_running() {
    let daemon = DaemonHarness::start("disconnect");
    let project = copy_example("chip8", "graphics", "chip8");
    let client_a = daemon.client();
    let paused = client_a
        .create_session(project.to_str().unwrap(), default_settings())
        .unwrap();
    let paused_id = paused.session_id.clone();
    let paused_admin = paused.admin_token().unwrap();
    paused.start().unwrap();
    drop(paused);
    drop(client_a);
    let client_b = daemon.client();
    assert!(
        wait_until(
            || {
                client_b
                    .session_info(&paused_id)
                    .map(|info| info.state == SessionState::Paused)
                    .unwrap_or(false)
            },
            Duration::from_secs(2)
        ),
        "dropping the owner should pause by default"
    );

    let client_c = daemon.client();
    let mut settings = default_settings();
    settings.clock_mode = ClockMode::Unrestricted;
    settings.owner_disconnect_policy = OwnerDisconnectPolicy::Continue;
    let running = client_c
        .create_session(project.to_str().unwrap(), settings)
        .unwrap();
    let running_id = running.session_id.clone();
    let running_admin = running.admin_token().unwrap();
    running.start().unwrap();
    let observer = client_b.attach_session(&running_id).unwrap();
    assert!(wait_until(
        || observer
            .metrics()
            .map(|m| m.instructions > 0)
            .unwrap_or(false),
        Duration::from_secs(2)
    ));
    drop(running);
    drop(client_c);
    thread::sleep(Duration::from_millis(80));
    let metrics = client_b
        .attach_session(&running_id)
        .unwrap()
        .metrics()
        .unwrap();
    assert!(metrics.instructions > 0);
    let info = client_b.session_info(&running_id).unwrap();
    assert_eq!(info.state, SessionState::Running);
    client_b
        .admin(&running_id, running_admin, DaemonAdminAction::Terminate)
        .unwrap();
    client_b
        .admin(&paused_id, paused_admin, DaemonAdminAction::Terminate)
        .unwrap();
    drop(observer);
    drop(client_b);
    daemon.stop();
    let _ = std::fs::remove_dir_all(project.parent().unwrap());
}

#[test]
fn admin_transfer_rotates_owner_and_stales_old_lease() {
    let daemon = DaemonHarness::start("transfer");
    let project = copy_example("chip8", "graphics", "chip8");
    let client_a = daemon.client();
    let session_a = client_a
        .create_session(project.to_str().unwrap(), default_settings())
        .unwrap();
    let sid = session_a.session_id.clone();
    let admin_token = session_a.admin_token().unwrap();
    session_a.step_instruction(2).unwrap();
    assert_eq!(session_a.read_cpu().unwrap().pc, 0x204);

    let client_b = daemon.client();
    assert!(matches!(
        client_b.attach_session(&sid).unwrap().step_instruction(1),
        Err(SessionError::NotOwner { .. })
    ));
    let new_owner_token = client_b
        .admin(&sid, admin_token, DaemonAdminAction::TransferOwner)
        .unwrap()
        .unwrap();
    let session_b = client_b
        .session_with_tokens(&sid, Some(new_owner_token), Some(admin_token))
        .unwrap();
    session_b.step_instruction(1).unwrap();
    assert_eq!(session_b.read_cpu().unwrap().pc, 0x206);
    assert!(matches!(
        session_a.step_instruction(1),
        Err(SessionError::NotOwner { .. })
    ));
    session_b.terminate().unwrap();
    daemon.stop();
    let _ = std::fs::remove_dir_all(project.parent().unwrap());
}

#[test]
fn remote_qwen8080_session_prints_through_cpm_and_halts() {
    let daemon = DaemonHarness::start("cpm");
    let project = copy_example("cpm", "hello", "cpm");
    let client = daemon.client();
    let build = client.build_project(project.to_str().unwrap()).unwrap();
    assert_eq!(build.artifact.bytes.len(), 31);
    let session = client
        .create_session(project.to_str().unwrap(), default_settings())
        .unwrap();
    let events = session
        .subscribe(retro_session::EventFilter::default(), 256)
        .unwrap();
    session
        .set_breakpoint(BreakpointSpec {
            space: "ram".into(),
            address: 0x105,
            source: None,
            enabled: true,
        })
        .unwrap();
    let run = session
        .run_until_breakpoint(ExecutionBudget::default())
        .unwrap();
    assert_eq!(run.reason, StopReason::Breakpoint);
    let dis = session.disassemble("ram", 0x100, 4).unwrap();
    assert_eq!(dis.instructions[0].text, "MVI C, 0x09");
    assert_eq!(dis.instructions[1].text, "LXI D, 0x0109");
    session.step_instruction(1).unwrap();
    let run = session
        .run_until_breakpoint(ExecutionBudget::default())
        .unwrap();
    assert_eq!(run.reason, StopReason::Halted);
    let mut terminal = Vec::new();
    for _ in 0..64 {
        match events.recv_timeout(Duration::from_millis(100)) {
            Ok(retro_api::SubscriptionMessage::Event(ev)) => {
                if let SessionEventPayload::TerminalOutput { bytes } = ev.payload {
                    terminal.extend(bytes);
                }
            }
            Ok(retro_api::SubscriptionMessage::Resync { .. })
            | Ok(retro_api::SubscriptionMessage::Lagged { .. }) => continue,
            Ok(retro_api::SubscriptionMessage::Closed) => break,
            Err(_) => break,
        }
    }
    assert_eq!(terminal, b"HELLO FROM RETROIDE\r\n");
    session.terminate().unwrap();
    drop(events);
    drop(session);
    drop(client);
    daemon.stop();
    let _ = std::fs::remove_dir_all(project.parent().unwrap());
}

#[test]
fn daemon_shutdown_removes_socket_and_stops_serving() {
    let daemon = DaemonHarness::start("shutdown");
    let socket = daemon.socket.clone();
    let client = daemon.client();
    assert!(client.ping().is_ok());
    drop(client);
    daemon.stop();
    assert!(!socket.exists());
}
