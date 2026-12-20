use crate::protocol::*;
use retro_api::*;
use retro_backends::engine;
use retro_engine::{
    Engine, EventFilter, SessionAdmin, SessionObserver, SessionOwner, Subscription,
    SubscriptionWaitError,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub struct DaemonSession {
    pub owner: Arc<SessionOwner>,
    pub admin: Arc<SessionAdmin>,
    pub observer: Arc<SessionObserver>,
    pub remote_admin_token: u64,
    pub remote_owner_token: Option<u64>,
    pub remote_owner_client: Option<u64>,
    pub disconnect_policy: OwnerDisconnectPolicy,
}

pub struct DaemonState {
    pub engine: Engine,
    pub sessions: Mutex<HashMap<String, DaemonSession>>,
    next_token: AtomicU64,
}

impl DaemonState {
    fn next_token(&self) -> u64 {
        self.next_token.fetch_add(1, Ordering::Relaxed) + 1
    }
}

pub struct DaemonControl {
    shutdown: Arc<AtomicBool>,
}

impl DaemonControl {
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

pub struct DaemonServer {
    listener: UnixListener,
    state: Arc<DaemonState>,
    shutdown: Arc<AtomicBool>,
    socket_path: PathBuf,
}

impl DaemonServer {
    pub fn bind(path: impl AsRef<Path>) -> Result<Self, SessionError> {
        let path = path.as_ref().to_path_buf();
        if path.exists() {
            match UnixStream::connect(&path) {
                Ok(_) => {
                    return Err(SessionError::Io {
                        message: format!("daemon socket {} is already in use", path.display()),
                    })
                }
                Err(_) => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| SessionError::Io {
                message: format!("{}: {e}", parent.display()),
            })?;
        }
        let listener = UnixListener::bind(&path).map_err(|e| SessionError::Io {
            message: format!("{}: {e}", path.display()),
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|e| SessionError::Io {
                message: e.to_string(),
            })?;
        let state = Arc::new(DaemonState {
            engine: engine()?,
            sessions: Mutex::new(HashMap::new()),
            next_token: AtomicU64::new(100),
        });
        Ok(Self {
            listener,
            state,
            shutdown: Arc::new(AtomicBool::new(false)),
            socket_path: path,
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn control(&self) -> DaemonControl {
        DaemonControl {
            shutdown: self.shutdown.clone(),
        }
    }

    pub fn serve(self) -> Result<(), SessionError> {
        while !self.shutdown.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let state = self.state.clone();
                    thread::spawn(move || {
                        let _ = handle_connection(state, stream);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    return Err(SessionError::Io {
                        message: e.to_string(),
                    });
                }
            }
        }
        let _ = std::fs::remove_file(&self.socket_path);
        self.state.engine.shutdown();
        Ok(())
    }
}

fn handle_connection(state: Arc<DaemonState>, stream: UnixStream) -> Result<(), SessionError> {
    let reader_stream = stream.try_clone().map_err(|e| SessionError::Io {
        message: e.to_string(),
    })?;
    let mut reader = BufReader::new(reader_stream);
    let mut writer = stream;
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(e) => {
                return Err(SessionError::Io {
                    message: e.to_string(),
                })
            }
        }
        if line.trim().is_empty() {
            continue;
        }
        let request: DaemonRequest = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                let response = DaemonResponse::Error {
                    error: SessionError::InvalidRequest {
                        message: format!("invalid daemon request: {e}"),
                    },
                };
                let _ = write_response(&mut writer, &response);
                continue;
            }
        };
        if let DaemonRequest::Subscribe {
            session_id,
            filter,
            capacity,
        } = request
        {
            return handle_subscription(state, writer, session_id, filter, capacity);
        }
        let response = handle_request(&state, request);
        if write_response(&mut writer, &response).is_err() {
            return Ok(());
        }
    }
}

fn write_response(stream: &mut UnixStream, response: &DaemonResponse) -> std::io::Result<()> {
    let line = serde_json::to_string(response)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

fn current_info(observer: &SessionObserver) -> Result<SessionInfo, SessionError> {
    let sub = observer.subscribe(EventFilter::default(), 4)?;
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
            session_id: SessionId::new("unknown"),
        }),
    }
}

fn command_requires_owner(command: &SessionCommand) -> bool {
    !matches!(
        command,
        SessionCommand::ListBreakpoints
            | SessionCommand::ReadCpu
            | SessionCommand::ReadMemory { .. }
            | SessionCommand::Disassemble { .. }
            | SessionCommand::Metrics
            | SessionCommand::GetCapabilities
            | SessionCommand::Snapshot
    )
}

fn handle_request(state: &Arc<DaemonState>, request: DaemonRequest) -> DaemonResponse {
    match handle_request_inner(state, request) {
        Ok(response) => response,
        Err(error) => DaemonResponse::Error { error },
    }
}

fn handle_request_inner(
    state: &Arc<DaemonState>,
    request: DaemonRequest,
) -> Result<DaemonResponse, SessionError> {
    match request {
        DaemonRequest::Ping => Ok(DaemonResponse::Pong),
        DaemonRequest::Platforms => Ok(DaemonResponse::Platforms {
            platforms: state.engine.platform_descriptors(),
            backends: state.engine.backend_descriptors(),
            architectures: state.engine.architecture_descriptors(),
            toolchains: state.engine.toolchain_descriptors(),
        }),
        DaemonRequest::BuildProject { path } => {
            let project = state.engine.open_project(&path).map_err(project_error)?;
            let output = state.engine.build_project(&project, &|| false)?;
            Ok(DaemonResponse::Build(output))
        }
        DaemonRequest::CreateSession {
            client_id,
            path,
            settings,
        } => {
            let project = state.engine.open_project(&path).map_err(project_error)?;
            let output = state.engine.build_project(&project, &|| false)?;
            if output
                .diagnostics
                .iter()
                .any(|d| d.severity == DiagnosticSeverity::Error)
            {
                return Err(SessionError::InvalidRequest {
                    message: "project build failed; run build for diagnostics".into(),
                });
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
                settings: settings.clone(),
                debug_symbols: output.artifact.debug_symbols.clone(),
            };
            let created = state.engine.create_session(request)?;
            let session_id = created.session_id.clone();
            let info = created.info.clone();
            let owner_token = state.next_token();
            let admin_token = state.next_token();
            let session = DaemonSession {
                owner: Arc::new(created.owner),
                admin: Arc::new(created.admin),
                observer: Arc::new(created.observer),
                remote_admin_token: admin_token,
                remote_owner_token: Some(owner_token),
                remote_owner_client: Some(client_id),
                disconnect_policy: settings.owner_disconnect_policy,
            };
            state
                .sessions
                .lock()
                .unwrap()
                .insert(session_id.0.clone(), session);
            Ok(DaemonResponse::SessionCreated {
                session_id,
                info,
                owner_token,
                admin_token,
            })
        }
        DaemonRequest::ListSessions => {
            let observers: Vec<(SessionId, Arc<SessionObserver>)> = {
                let guard = state.sessions.lock().unwrap();
                guard
                    .iter()
                    .map(|(id, s)| (SessionId::new(id.clone()), s.observer.clone()))
                    .collect()
            };
            let mut sessions = Vec::new();
            for (session_id, observer) in observers {
                if let Ok(info) = current_info(&observer) {
                    sessions.push(DaemonSessionSummary { session_id, info });
                }
            }
            sessions.sort_by(|a, b| a.session_id.0.cmp(&b.session_id.0));
            Ok(DaemonResponse::Sessions { sessions })
        }
        DaemonRequest::SessionInfo { session_id } => {
            let observer = {
                let guard = state.sessions.lock().unwrap();
                guard
                    .get(&session_id.0)
                    .ok_or_else(|| SessionError::UnknownSession {
                        session_id: session_id.clone(),
                    })?
                    .observer
                    .clone()
            };
            Ok(DaemonResponse::Info(current_info(&observer)?))
        }
        DaemonRequest::Command {
            client_id,
            session_id,
            auth,
            command,
        } => {
            let (owner, allowed) = {
                let guard = state.sessions.lock().unwrap();
                let session =
                    guard
                        .get(&session_id.0)
                        .ok_or_else(|| SessionError::UnknownSession {
                            session_id: session_id.clone(),
                        })?;
                let needs_owner = command_requires_owner(&command);
                let allowed = if needs_owner {
                    session.remote_owner_token.is_some()
                        && session.remote_owner_token == auth.owner_token
                        && session.remote_owner_client == Some(client_id)
                } else {
                    true
                };
                (session.owner.clone(), allowed)
            };
            if !allowed {
                return Err(SessionError::NotOwner {
                    session_id: session_id.clone(),
                });
            }
            let response = owner.execute(command)?;
            Ok(DaemonResponse::Command { response })
        }
        DaemonRequest::Admin {
            client_id,
            session_id,
            admin_token,
            action,
        } => {
            let session = {
                let guard = state.sessions.lock().unwrap();
                let s = guard
                    .get(&session_id.0)
                    .ok_or_else(|| SessionError::UnknownSession {
                        session_id: session_id.clone(),
                    })?;
                if s.remote_admin_token != admin_token {
                    return Err(SessionError::NotAdmin {
                        session_id: session_id.clone(),
                    });
                }
                (
                    s.admin.clone(),
                    s.remote_owner_token,
                    s.remote_owner_client,
                    s.disconnect_policy,
                )
            };
            let (admin, old_owner_token, old_owner_client, _policy) = session;
            let owner_token = match action {
                DaemonAdminAction::Pause => {
                    admin.pause()?;
                    old_owner_token
                }
                DaemonAdminAction::Reset => {
                    admin.reset()?;
                    old_owner_token
                }
                DaemonAdminAction::Terminate => {
                    admin.terminate()?;
                    let mut guard = state.sessions.lock().unwrap();
                    if let Some(s) = guard.get_mut(&session_id.0) {
                        s.remote_owner_token = None;
                        s.remote_owner_client = None;
                    }
                    None
                }
                DaemonAdminAction::RecoverOwner => {
                    admin.pause()?;
                    let token = state.next_token();
                    let mut guard = state.sessions.lock().unwrap();
                    if let Some(s) = guard.get_mut(&session_id.0) {
                        s.remote_owner_token = Some(token);
                        s.remote_owner_client = Some(client_id);
                    }
                    Some(token)
                }
                DaemonAdminAction::TransferOwner => {
                    let token = state.next_token();
                    let mut guard = state.sessions.lock().unwrap();
                    if let Some(s) = guard.get_mut(&session_id.0) {
                        s.remote_owner_token = Some(token);
                        s.remote_owner_client = Some(client_id);
                    }
                    Some(token)
                }
                DaemonAdminAction::RevokeOwner => {
                    let mut guard = state.sessions.lock().unwrap();
                    if let Some(s) = guard.get_mut(&session_id.0) {
                        s.remote_owner_token = None;
                        s.remote_owner_client = None;
                    }
                    None
                }
            };
            let _ = (old_owner_client, owner_token);
            Ok(DaemonResponse::Admin { owner_token })
        }
        DaemonRequest::Disconnect { client_id } => {
            let affected: Vec<Arc<SessionAdmin>> = {
                let mut guard = state.sessions.lock().unwrap();
                let mut admins = Vec::new();
                for session in guard.values_mut() {
                    if session.remote_owner_client == Some(client_id) {
                        let pause = session.disconnect_policy == OwnerDisconnectPolicy::Pause;
                        session.remote_owner_token = None;
                        session.remote_owner_client = None;
                        if pause {
                            admins.push(session.admin.clone());
                        }
                    }
                }
                admins
            };
            for admin in affected {
                let _ = admin.pause();
            }
            Ok(DaemonResponse::Ack)
        }
        DaemonRequest::Subscribe { .. } => Err(SessionError::InvalidRequest {
            message: "subscribe is a streaming connection".into(),
        }),
    }
}

fn project_error(e: retro_project::ProjectError) -> SessionError {
    match e {
        retro_project::ProjectError::Io { message, .. } => SessionError::Io { message },
        other => SessionError::InvalidRequest {
            message: other.to_string(),
        },
    }
}

fn handle_subscription(
    state: Arc<DaemonState>,
    mut stream: UnixStream,
    session_id: SessionId,
    filter: EventFilter,
    capacity: usize,
) -> Result<(), SessionError> {
    let observer = {
        let guard = state.sessions.lock().unwrap();
        guard
            .get(&session_id.0)
            .ok_or_else(|| SessionError::UnknownSession {
                session_id: session_id.clone(),
            })?
            .observer
            .clone()
    };
    let subscription: Subscription = match observer.subscribe(filter, capacity) {
        Ok(s) => s,
        Err(error) => {
            let _ = write_frame(&mut stream, &DaemonSubscriptionHeader::Error { error }, &[]);
            return Ok(());
        }
    };
    loop {
        match subscription.recv_timeout(Duration::from_millis(200)) {
            Ok(SubscriptionMessage::Resync {
                info,
                cpu,
                memory,
                frame,
                seq,
            }) => {
                let pixels = frame
                    .as_ref()
                    .map(|f| f.pixels.to_vec())
                    .unwrap_or_default();
                let header = DaemonSubscriptionHeader::Resync {
                    info,
                    cpu,
                    memory,
                    frame: frame.map(|f| f.metadata),
                    seq,
                };
                if write_frame(&mut stream, &header, &pixels).is_err() {
                    break;
                }
            }
            Ok(SubscriptionMessage::Event(ev)) => {
                let pixels = ev
                    .frame
                    .as_ref()
                    .map(|f| f.pixels.to_vec())
                    .unwrap_or_default();
                let header = DaemonSubscriptionHeader::Event {
                    event: DaemonEvent {
                        session_id: ev.session_id,
                        seq: ev.seq,
                        revision: ev.revision,
                        payload: ev.payload,
                    },
                };
                if write_frame(&mut stream, &header, &pixels).is_err() {
                    break;
                }
            }
            Ok(SubscriptionMessage::Lagged { from_seq, to_seq }) => {
                if write_frame(
                    &mut stream,
                    &DaemonSubscriptionHeader::Lagged { from_seq, to_seq },
                    &[],
                )
                .is_err()
                {
                    break;
                }
            }
            Ok(SubscriptionMessage::Closed) | Err(SubscriptionWaitError::Closed) => {
                let _ = write_frame(&mut stream, &DaemonSubscriptionHeader::Closed, &[]);
                break;
            }
            Err(SubscriptionWaitError::Timeout) => {
                // A write failure means the client disappeared; otherwise
                // keep waiting for the next session event.
                if stream
                    .set_write_timeout(Some(Duration::from_millis(1)))
                    .is_err()
                {
                    break;
                }
            }
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
    Ok(())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}
