//! Serializable, transport-independent contracts shared by every OpenRetroIDE
//! frontend and service. This crate has no emulator, runtime or UI dependencies.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

#[cfg(feature = "ts")]
use ts_rs::TS;

/// Version of the public contracts. Envelopes carry this value so a future
/// daemon can negotiate protocol compatibility without changing the engine.
pub const API_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct PlatformId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct ArchitectureId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct BackendId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct MachineConfigId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct ToolchainId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SessionId(pub String);

macro_rules! string_id {
    ($($name:ident),*) => {
        $(
            impl $name {
                pub fn new(value: impl Into<String>) -> Self { Self(value.into()) }
                pub fn as_str(&self) -> &str { &self.0 }
            }
            impl fmt::Display for $name {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.0) }
            }
            impl From<&str> for $name {
                fn from(value: &str) -> Self { Self(value.to_owned()) }
            }
            impl From<String> for $name {
                fn from(value: String) -> Self { Self(value) }
            }
        )*
    };
}

string_id!(
    PlatformId,
    ArchitectureId,
    BackendId,
    MachineConfigId,
    ToolchainId,
    SessionId
);

impl SessionId {
    pub fn unique() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SourceSpan {
    pub file: String,
    pub start_line: u32,
    pub start_column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

impl SourceSpan {
    pub fn point(file: impl Into<String>, line: u32, column: u32) -> Self {
        Self {
            file: file.into(),
            start_line: line,
            start_column: column,
            end_line: line,
            end_column: column,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct Diagnostic {
    pub severity: DiagnosticSeverity,
    pub code: Option<String>,
    pub message: String,
    pub span: Option<SourceSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct AddressSpaceDescriptor {
    pub id: String,
    pub name: String,
    pub address_bits: u8,
    pub size: u64,
    pub readable: bool,
    pub writable: bool,
    pub side_effect_free_inspection: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct RegisterDescriptor {
    pub id: String,
    pub name: String,
    pub bit_width: u8,
    pub writable: bool,
    pub group: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct RegisterValue {
    pub id: String,
    pub name: String,
    pub value: u64,
    pub bit_width: u8,
    pub writable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct CpuStateView {
    pub architecture: ArchitectureId,
    pub pc: u64,
    pub halted: bool,
    pub registers: Vec<RegisterValue>,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct MemoryView {
    pub space: String,
    pub address: u64,
    pub bytes: Vec<u8>,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct DisassembledInstruction {
    pub address: u64,
    pub bytes: Vec<u8>,
    pub text: String,
    pub target: Option<u64>,
    pub source: Option<SourceSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct DisassemblyView {
    pub architecture: ArchitectureId,
    pub instructions: Vec<DisassembledInstruction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum CapabilityKind {
    Execution,
    CpuInspection,
    MemoryInspection,
    Breakpoints,
    Watchpoints,
    Disassembly,
    SourceDebugging,
    Framebuffer,
    TerminalIo,
    Input,
    AudioOutput,
    Storage,
    Snapshots,
    DeterministicReplay,
    Metrics,
    Profiling,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CapabilityAvailability {
    Available,
    TemporarilyUnavailable { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct CapabilityDescriptor {
    pub kind: CapabilityKind,
    pub availability: CapabilityAvailability,
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum StepUnit {
    Instruction,
    VirtualCycles,
    Frames,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct ExecutionDescriptor {
    pub step_units: Vec<StepUnit>,
    pub deterministic: bool,
    pub supports_halt: bool,
    pub cycle_semantics: String,
    pub frame_semantics: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum PixelFormat {
    Mono1,
    Gray8,
    Rgb8,
    Rgba8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct DisplayDescriptor {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub supports_dirty_regions: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct InputControlDescriptor {
    pub id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct InputDeviceDescriptor {
    pub id: String,
    pub name: String,
    pub controls: Vec<InputControlDescriptor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SnapshotCapabilities {
    pub format_version: u32,
    pub supports_incremental: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct CapabilityCatalog {
    pub entries: Vec<CapabilityDescriptor>,
    pub execution: Option<ExecutionDescriptor>,
    pub memory_spaces: Vec<AddressSpaceDescriptor>,
    pub registers: Vec<RegisterDescriptor>,
    pub display: Option<DisplayDescriptor>,
    pub input_devices: Vec<InputDeviceDescriptor>,
    pub snapshot: Option<SnapshotCapabilities>,
}

impl CapabilityCatalog {
    pub fn availability(&self, kind: CapabilityKind) -> Option<&CapabilityAvailability> {
        self.entries
            .iter()
            .find(|entry| entry.kind == kind)
            .map(|entry| &entry.availability)
    }

    pub fn has_available(&self, kind: CapabilityKind) -> bool {
        matches!(
            self.availability(kind),
            Some(CapabilityAvailability::Available)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum ClockMode {
    Deterministic,
    Unrestricted,
    RealTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum OwnerDisconnectPolicy {
    Pause,
    Continue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct BatchConfig {
    pub max_instructions: u64,
    pub max_cycles: u64,
    pub max_frames: u64,
}

impl Default for BatchConfig {
    fn default() -> Self {
        Self {
            max_instructions: 10_000,
            max_cycles: 100_000,
            max_frames: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum CpuObservation {
    OnStop,
    Off,
    EveryInstructions(u64),
    EveryCycles(u64),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum MemoryTrigger {
    Change,
    Write,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct MemorySubscription {
    pub space: String,
    pub address: u64,
    pub length: usize,
    pub trigger: MemoryTrigger,
    pub every_instructions: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct ObservationConfig {
    pub cpu: CpuObservation,
    pub memory: Vec<MemorySubscription>,
    pub framebuffer: bool,
    pub terminal: bool,
}

impl Default for ObservationConfig {
    fn default() -> Self {
        Self {
            cpu: CpuObservation::OnStop,
            memory: Vec::new(),
            framebuffer: true,
            terminal: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SessionSettings {
    pub clock_mode: ClockMode,
    pub owner_disconnect_policy: OwnerDisconnectPolicy,
    pub batch: BatchConfig,
    pub observation: ObservationConfig,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self {
            clock_mode: ClockMode::Deterministic,
            owner_disconnect_policy: OwnerDisconnectPolicy::Pause,
            batch: BatchConfig::default(),
            observation: ObservationConfig::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct ProgramImage {
    pub name: String,
    pub bytes: Vec<u8>,
    pub entry: Option<u64>,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct CreateSessionRequest {
    pub platform: PlatformId,
    pub machine_config: MachineConfigId,
    pub architecture: ArchitectureId,
    pub backend: BackendId,
    pub program: ProgramImage,
    pub settings: SessionSettings,
    #[serde(default)]
    pub debug_symbols: Option<DebugSymbols>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum SessionState {
    Created,
    Running,
    Paused,
    Terminated,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SessionInfo {
    pub session_id: SessionId,
    pub platform: PlatformId,
    pub machine_config: MachineConfigId,
    pub architecture: ArchitectureId,
    pub backend: BackendId,
    pub backend_version: String,
    pub state: SessionState,
    pub revision: u64,
    pub capabilities: CapabilityCatalog,
    pub program_sha256: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct ExecutionPosition {
    pub instructions: u64,
    pub virtual_cycles: u64,
    pub frames: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum StopReason {
    Paused,
    Breakpoint,
    Watchpoint,
    Halted,
    BudgetExhausted,
    Cancelled,
    Condition,
    Terminated,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct StepRequest {
    pub unit: StepUnit,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct ExecutionBudget {
    pub max_instructions: Option<u64>,
    pub max_cycles: Option<u64>,
    pub max_frames: Option<u64>,
}

impl Default for ExecutionBudget {
    fn default() -> Self {
        Self {
            max_instructions: Some(10_000_000),
            max_cycles: Some(100_000_000),
            max_frames: Some(10_000),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunCondition {
    PcEquals {
        address: u64,
    },
    RegisterEquals {
        register_id: String,
        value: u64,
    },
    MemoryEquals {
        space: String,
        address: u64,
        bytes: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RunRequest {
    ForCycles {
        cycles: u64,
        budget: ExecutionBudget,
    },
    UntilBreakpoint {
        budget: ExecutionBudget,
    },
    UntilCondition {
        condition: RunCondition,
        budget: ExecutionBudget,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct ExecutionDelta {
    pub position: ExecutionPosition,
    pub instructions: u64,
    pub cycles: u64,
    pub frames: u64,
    pub halted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct RunResult {
    pub reason: StopReason,
    pub delta: ExecutionDelta,
    pub pc: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct BreakpointSpec {
    pub space: String,
    pub address: u64,
    pub source: Option<SourceSpan>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct BreakpointView {
    pub id: u64,
    pub spec: BreakpointSpec,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct WatchpointSpec {
    pub space: String,
    pub address: u64,
    pub length: usize,
    pub on_write: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct WatchpointView {
    pub id: u64,
    pub spec: WatchpointSpec,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct InputEvent {
    pub device_id: String,
    pub control_id: String,
    pub value: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct MetricsView {
    pub instructions: u64,
    pub virtual_cycles: u64,
    pub frames: u64,
    pub halted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SnapshotMetadata {
    pub format_version: u32,
    pub backend: BackendId,
    pub backend_version: String,
    pub platform: PlatformId,
    pub machine_config: MachineConfigId,
    pub architecture: ArchitectureId,
    pub program_sha256: Option<String>,
    pub position: ExecutionPosition,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SnapshotPayload {
    pub metadata: SnapshotMetadata,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct FrameMetadata {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub revision: u64,
    pub seq: u64,
}

/// A framebuffer with serializable metadata and an immutable shared pixel
/// buffer. `pixels` is deliberately omitted from JSON contracts: in-process
/// consumers receive the shared buffer directly, and a future daemon sends the
/// pixels over a binary side channel.
#[derive(Clone, Debug)]
pub struct FrameBuffer {
    pub metadata: FrameMetadata,
    pub pixels: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SourceMapEntry {
    pub address: u64,
    pub length: u32,
    pub span: SourceSpan,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct DebugSymbols {
    pub symbols: BTreeMap<String, u64>,
    pub source_map: Vec<SourceMapEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub enum ArtifactKind {
    FlatBinary,
    Rom,
    DiskImage,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct BuildArtifact {
    pub name: String,
    pub kind: ArtifactKind,
    pub bytes: Vec<u8>,
    pub origin: Option<u64>,
    pub debug_symbols: Option<DebugSymbols>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct SourceFile {
    pub path: String,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct BuildInput {
    pub project_name: String,
    pub platform: PlatformId,
    pub machine_config: MachineConfigId,
    pub architecture: ArchitectureId,
    pub backend: BackendId,
    pub toolchain: ToolchainId,
    pub output_name: String,
    pub origin: Option<u64>,
    pub sources: Vec<SourceFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct BuildOutput {
    pub artifact: BuildArtifact,
    pub diagnostics: Vec<Diagnostic>,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionCommand {
    Start,
    Pause,
    Reset,
    Terminate,
    Step(StepRequest),
    Run(RunRequest),
    SetBreakpoint(BreakpointSpec),
    RemoveBreakpoint {
        id: u64,
    },
    ListBreakpoints,
    SetWatchpoint(WatchpointSpec),
    RemoveWatchpoint {
        id: u64,
    },
    ReadCpu,
    WriteRegister {
        id: String,
        value: u64,
    },
    ReadMemory {
        space: String,
        address: u64,
        length: usize,
    },
    WriteMemory {
        space: String,
        address: u64,
        bytes: Vec<u8>,
    },
    Disassemble {
        space: String,
        address: u64,
        count: usize,
    },
    Snapshot,
    RestoreSnapshot(SnapshotPayload),
    TerminalInput {
        bytes: Vec<u8>,
    },
    Input(InputEvent),
    Metrics,
    GetCapabilities,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct CommandEnvelope {
    pub protocol_version: u32,
    pub command_id: u64,
    pub session_id: SessionId,
    pub command: SessionCommand,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionResponse {
    Ack,
    SessionInfo(SessionInfo),
    Step(ExecutionDelta),
    Run(RunResult),
    BreakpointId { id: u64 },
    Breakpoints(Vec<BreakpointView>),
    WatchpointId { id: u64 },
    Cpu(CpuStateView),
    Memory(MemoryView),
    Disassembly(DisassemblyView),
    Snapshot(SnapshotPayload),
    Metrics(MetricsView),
    Capabilities(CapabilityCatalog),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct CommandResponse {
    pub protocol_version: u32,
    pub command_id: u64,
    pub session_id: SessionId,
    pub result: Result<SessionResponse, SessionError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionEventPayload {
    StateChanged {
        state: SessionState,
        revision: u64,
    },
    Stopped {
        reason: StopReason,
        position: ExecutionPosition,
        revision: u64,
    },
    CpuState {
        state: CpuStateView,
    },
    MemoryChanged {
        view: MemoryView,
    },
    FramebufferUpdated {
        metadata: FrameMetadata,
    },
    TerminalOutput {
        bytes: Vec<u8>,
    },
    BreakpointHit {
        breakpoint_id: u64,
        address: u64,
        pc: u64,
        position: ExecutionPosition,
        source: Option<SourceSpan>,
    },
    WatchpointHit {
        watchpoint_id: u64,
        space: String,
        address: u64,
        old: Option<Vec<u8>>,
        new: Vec<u8>,
        pc: u64,
        position: ExecutionPosition,
    },
    Metrics {
        metrics: MetricsView,
    },
    CapabilitiesChanged {
        capabilities: CapabilityCatalog,
    },
    Resynced {
        info: SessionInfo,
    },
    Terminated,
}

#[derive(Clone, Debug)]
pub struct SessionEvent {
    pub session_id: SessionId,
    pub seq: u64,
    pub revision: u64,
    pub payload: SessionEventPayload,
    /// Optional immutable framebuffer for `FramebufferUpdated`; never serialized
    /// through JSON. Kept separate from the serializable payload.
    pub frame: Option<FrameBuffer>,
}

#[derive(Clone, Debug)]
pub enum SubscriptionMessage {
    /// Initial consistent state at `seq`; events follow at `seq + 1`.
    Resync {
        info: SessionInfo,
        cpu: Option<CpuStateView>,
        memory: Option<MemoryView>,
        frame: Option<FrameBuffer>,
        seq: u64,
    },
    Event(SessionEvent),
    /// Reliable events were dropped because this observer was too slow. The
    /// subscription then emits a fresh `Resync` before further events.
    Lagged {
        from_seq: u64,
        to_seq: u64,
    },
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionError {
    UnsupportedCapability {
        capability: CapabilityKind,
    },
    TemporarilyUnavailable {
        capability: CapabilityKind,
        reason: String,
    },
    NotOwner {
        session_id: SessionId,
    },
    NotAdmin {
        session_id: SessionId,
    },
    OwnerExists {
        session_id: SessionId,
    },
    NoOwner {
        session_id: SessionId,
    },
    InvalidRequest {
        message: String,
    },
    InvalidState {
        state: SessionState,
        message: String,
    },
    StaleState {
        expected_revision: u64,
        actual_revision: u64,
    },
    SessionTerminated {
        session_id: SessionId,
    },
    UnknownSession {
        session_id: SessionId,
    },
    UnmappedMemory {
        space: String,
        address: u64,
        length: usize,
    },
    ReadOnlyMemory {
        space: String,
        address: u64,
        length: usize,
    },
    UnknownRegister {
        id: String,
    },
    UnknownBackend {
        platform: PlatformId,
        backend: BackendId,
    },
    UnknownPlatform {
        platform: PlatformId,
    },
    UnknownToolchain {
        toolchain: ToolchainId,
    },
    Backend {
        message: String,
    },
    Io {
        message: String,
    },
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedCapability { capability } => {
                write!(f, "unsupported capability: {capability:?}")
            }
            Self::TemporarilyUnavailable { capability, reason } => {
                write!(
                    f,
                    "capability {capability:?} is temporarily unavailable: {reason}"
                )
            }
            Self::NotOwner { session_id } => {
                write!(f, "not execution owner of session {session_id}")
            }
            Self::NotAdmin { session_id } => write!(f, "not administrator of session {session_id}"),
            Self::OwnerExists { session_id } => {
                write!(f, "session {session_id} already has an owner")
            }
            Self::NoOwner { session_id } => write!(f, "session {session_id} has no owner"),
            Self::InvalidRequest { message } => write!(f, "invalid request: {message}"),
            Self::InvalidState { state, message } => {
                write!(f, "invalid state {state:?}: {message}")
            }
            Self::StaleState {
                expected_revision,
                actual_revision,
            } => write!(
                f,
                "stale state revision: expected {expected_revision}, actual {actual_revision}"
            ),
            Self::SessionTerminated { session_id } => write!(f, "session {session_id} terminated"),
            Self::UnknownSession { session_id } => write!(f, "unknown session {session_id}"),
            Self::UnmappedMemory {
                space,
                address,
                length,
            } => {
                write!(f, "unmapped memory {space}[{address:#x}..+{length}]")
            }
            Self::ReadOnlyMemory {
                space,
                address,
                length,
            } => {
                write!(f, "read-only memory {space}[{address:#x}..+{length}]")
            }
            Self::UnknownRegister { id } => write!(f, "unknown register {id}"),
            Self::UnknownBackend { platform, backend } => {
                write!(f, "unknown backend {backend} for platform {platform}")
            }
            Self::UnknownPlatform { platform } => write!(f, "unknown platform {platform}"),
            Self::UnknownToolchain { toolchain } => write!(f, "unknown toolchain {toolchain}"),
            Self::Backend { message } => write!(f, "backend error: {message}"),
            Self::Io { message } => write!(f, "io error: {message}"),
        }
    }
}

impl std::error::Error for SessionError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_and_error_envelopes_round_trip_through_json() {
        let envelope = CommandEnvelope {
            protocol_version: API_VERSION,
            command_id: 7,
            session_id: SessionId::new("s-1"),
            command: SessionCommand::Step(StepRequest {
                unit: StepUnit::Instruction,
                count: 3,
            }),
        };
        let json = serde_json::to_string(&envelope).unwrap();
        let back: CommandEnvelope = serde_json::from_str(&json).unwrap();
        assert_eq!(back, envelope);

        let response = CommandResponse {
            protocol_version: API_VERSION,
            command_id: 7,
            session_id: SessionId::new("s-1"),
            result: Err(SessionError::UnsupportedCapability {
                capability: CapabilityKind::Snapshots,
            }),
        };
        let json = serde_json::to_string(&response).unwrap();
        let back: CommandResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(back, response);
    }

    #[test]
    fn capability_availability_and_ids_round_trip() {
        let catalog = CapabilityCatalog {
            entries: vec![CapabilityDescriptor {
                kind: CapabilityKind::TerminalIo,
                availability: CapabilityAvailability::TemporarilyUnavailable {
                    reason: "not connected".into(),
                },
                note: None,
            }],
            execution: None,
            memory_spaces: Vec::new(),
            registers: Vec::new(),
            display: None,
            input_devices: Vec::new(),
            snapshot: None,
        };
        let json = serde_json::to_string(&catalog).unwrap();
        let back: CapabilityCatalog = serde_json::from_str(&json).unwrap();
        assert_eq!(back, catalog);
        assert!(!catalog.has_available(CapabilityKind::TerminalIo));
        assert!(catalog.availability(CapabilityKind::TerminalIo).is_some());
    }
}
