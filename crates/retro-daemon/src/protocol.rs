//! Daemon wire contracts. Control requests are newline-delimited JSON on a
//! Unix stream. Subscription connections use framed messages:
//! [header_len u32 LE][binary_len u32 LE][JSON header][binary pixels].
//! Framebuffer/audio payloads therefore never go through JSON.

use retro_api::*;
use retro_platform::{
    ArchitectureDescriptor, BackendDescriptor, PlatformDescriptor, ToolchainDescriptor,
};
use retro_session::EventFilter;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DaemonAuth {
    pub owner_token: Option<u64>,
    pub admin_token: Option<u64>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DaemonAdminAction {
    Pause,
    Reset,
    Terminate,
    RecoverOwner,
    TransferOwner,
    RevokeOwner,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonRequest {
    Ping,
    Platforms,
    BuildProject {
        path: String,
    },
    CreateSession {
        client_id: u64,
        path: String,
        #[serde(default)]
        settings: SessionSettings,
    },
    ListSessions,
    SessionInfo {
        session_id: SessionId,
    },
    Command {
        client_id: u64,
        session_id: SessionId,
        #[serde(default)]
        auth: DaemonAuth,
        command: SessionCommand,
    },
    Admin {
        client_id: u64,
        session_id: SessionId,
        admin_token: u64,
        action: DaemonAdminAction,
    },
    Disconnect {
        client_id: u64,
    },
    Subscribe {
        session_id: SessionId,
        filter: EventFilter,
        capacity: usize,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DaemonSessionSummary {
    pub session_id: SessionId,
    pub info: SessionInfo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonResponse {
    Pong,
    Platforms {
        platforms: Vec<PlatformDescriptor>,
        backends: Vec<BackendDescriptor>,
        architectures: Vec<ArchitectureDescriptor>,
        toolchains: Vec<ToolchainDescriptor>,
    },
    Build(BuildOutput),
    SessionCreated {
        session_id: SessionId,
        info: SessionInfo,
        owner_token: u64,
        admin_token: u64,
    },
    Sessions {
        sessions: Vec<DaemonSessionSummary>,
    },
    Info(SessionInfo),
    Command {
        response: SessionResponse,
    },
    Admin {
        owner_token: Option<u64>,
    },
    Ack,
    Error {
        error: SessionError,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DaemonEvent {
    pub session_id: SessionId,
    pub seq: u64,
    pub revision: u64,
    pub payload: SessionEventPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonSubscriptionHeader {
    Resync {
        info: SessionInfo,
        cpu: Option<CpuStateView>,
        memory: Option<MemoryView>,
        frame: Option<FrameMetadata>,
        seq: u64,
    },
    Event {
        event: DaemonEvent,
    },
    Lagged {
        from_seq: u64,
        to_seq: u64,
    },
    Closed,
    Error {
        error: SessionError,
    },
}

pub fn write_frame(
    stream: &mut UnixStream,
    header: &DaemonSubscriptionHeader,
    binary: &[u8],
) -> io::Result<()> {
    let header_bytes =
        serde_json::to_vec(header).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let header_len = header_bytes.len() as u32;
    let binary_len = binary.len() as u32;
    let mut data = Vec::with_capacity(8 + header_bytes.len() + binary.len());
    data.extend_from_slice(&header_len.to_le_bytes());
    data.extend_from_slice(&binary_len.to_le_bytes());
    data.extend_from_slice(&header_bytes);
    data.extend_from_slice(binary);
    stream.write_all(&data)?;
    stream.flush()
}

pub fn read_frame(stream: &mut UnixStream) -> io::Result<(DaemonSubscriptionHeader, Vec<u8>)> {
    let mut lengths = [0u8; 8];
    stream.read_exact(&mut lengths)?;
    let header_len = u32::from_le_bytes(lengths[0..4].try_into().unwrap()) as usize;
    let binary_len = u32::from_le_bytes(lengths[4..8].try_into().unwrap()) as usize;
    if header_len > MAX_FRAME_BYTES || binary_len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut header_bytes = vec![0u8; header_len];
    stream.read_exact(&mut header_bytes)?;
    let mut binary = vec![0u8; binary_len];
    stream.read_exact(&mut binary)?;
    let header = serde_json::from_slice(&header_bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((header, binary))
}
