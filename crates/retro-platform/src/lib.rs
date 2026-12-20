//! Small, composable adapter interfaces. Emulator-specific types never cross
//! this boundary. Adapters implement only the capabilities they genuinely own.

use retro_api::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchitectureDescriptor {
    pub id: ArchitectureId,
    pub name: String,
    pub address_bits: u8,
    pub registers: Vec<RegisterDescriptor>,
}

pub trait ArchitectureAdapter: Send + Sync {
    fn descriptor(&self) -> ArchitectureDescriptor;
    fn disassemble(
        &self,
        bytes: &[u8],
        address: u64,
    ) -> Result<Vec<DisassembledInstruction>, SessionError>;
    fn instruction_length(&self, bytes: &[u8]) -> Option<usize>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineConfigDescriptor {
    pub id: MachineConfigId,
    pub platform: PlatformId,
    pub name: String,
    pub architectures: Vec<ArchitectureId>,
    pub backends: Vec<BackendId>,
    pub toolchains: Vec<ToolchainId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformDescriptor {
    pub id: PlatformId,
    pub name: String,
    pub machine_configs: Vec<MachineConfigDescriptor>,
    pub toolchains: Vec<ToolchainId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendDescriptor {
    pub id: BackendId,
    pub name: String,
    pub version: String,
    pub platforms: Vec<PlatformId>,
    pub architectures: Vec<ArchitectureId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterDescriptor {
    pub backend: BackendDescriptor,
    pub platforms: Vec<PlatformDescriptor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolchainDescriptor {
    pub id: ToolchainId,
    pub name: String,
    pub version: String,
    pub platforms: Vec<PlatformId>,
    pub architectures: Vec<ArchitectureId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendCreateRequest {
    pub platform: PlatformId,
    pub machine_config: MachineConfigId,
    pub architecture: ArchitectureId,
    pub backend: BackendId,
    pub program: ProgramImage,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionState {
    pub position: ExecutionPosition,
    pub halted: bool,
}

/// CPU instruction execution. The session runtime owns breakpoint/watchpoint
/// policy; the backend only advances the machine and reports what happened.
pub trait ExecutionControl: Send {
    fn step_instruction(&mut self) -> Result<ExecutionDelta, SessionError>;
    fn step_cycles(&mut self, cycles: u64) -> Result<ExecutionDelta, SessionError>;
    fn step_frames(&mut self, frames: u64) -> Result<ExecutionDelta, SessionError>;
    /// Advance within an explicit budget until the budget is exhausted,
    /// cancelled or the backend reaches a natural stop condition.
    fn run_batch(
        &mut self,
        budget: &ExecutionBudget,
        cancel: &dyn Fn() -> bool,
    ) -> Result<RunResult, SessionError>;
    fn state(&self) -> ExecutionState;
    fn reset(&mut self) -> Result<(), SessionError>;
}

pub trait CpuInspection: Send {
    fn cpu_state(&self) -> Result<CpuStateView, SessionError>;
    fn pc(&self) -> Result<u64, SessionError>;
    fn write_register(&mut self, id: &str, value: u64) -> Result<(), SessionError>;
}

/// Debugger memory access is side-effect-free by contract. Normal emulated bus
/// access must not be used here; if a backend cannot inspect safely it must not
/// implement this capability for that address space.
pub trait MemoryAccess: Send {
    fn memory_spaces(&self) -> Vec<AddressSpaceDescriptor>;
    fn read_memory(
        &self,
        space: &str,
        address: u64,
        length: usize,
    ) -> Result<Vec<u8>, SessionError>;
    fn write_memory(&mut self, space: &str, address: u64, bytes: &[u8])
        -> Result<(), SessionError>;
}

pub trait DisplayControl: Send {
    fn framebuffer(&self) -> Option<FrameBuffer>;
    /// Returns a new frame only when the picture changed since the previous call.
    fn take_framebuffer_update(&mut self) -> Option<FrameBuffer>;
}

pub trait TerminalIo: Send {
    fn terminal_write_input(&mut self, bytes: &[u8]) -> Result<(), SessionError>;
    /// Drains ordered terminal output produced since the previous call.
    fn take_terminal_output(&mut self) -> Vec<u8>;
}

pub trait InputControl: Send {
    fn input_event(&mut self, event: &InputEvent) -> Result<(), SessionError>;
}

pub trait SnapshotControl: Send {
    fn snapshot(&self) -> Result<Vec<u8>, SessionError>;
    fn restore(&mut self, bytes: &[u8]) -> Result<(), SessionError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDescriptor {
    pub id: String,
    pub description: String,
}

pub trait ExtensionProvider: Send {
    fn extensions(&self) -> Vec<ExtensionDescriptor>;
    fn extension_command(
        &mut self,
        id: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, SessionError>;
}

/// One owned emulator instance. The optional accessors return borrowed
/// capability trait objects implemented by the same adapter state.
pub trait BackendSession: Send {
    fn descriptor(&self) -> BackendDescriptor;
    fn capabilities(&self) -> CapabilityCatalog;

    fn reset(&mut self) -> Result<(), SessionError> {
        self.execution()
            .ok_or(SessionError::UnsupportedCapability {
                capability: CapabilityKind::Execution,
            })?
            .reset()
    }

    fn execution(&mut self) -> Option<&mut dyn ExecutionControl> {
        None
    }
    fn cpu(&mut self) -> Option<&mut dyn CpuInspection> {
        None
    }
    fn memory(&mut self) -> Option<&mut dyn MemoryAccess> {
        None
    }
    fn display(&mut self) -> Option<&mut dyn DisplayControl> {
        None
    }
    fn terminal(&mut self) -> Option<&mut dyn TerminalIo> {
        None
    }
    fn input(&mut self) -> Option<&mut dyn InputControl> {
        None
    }
    fn snapshot(&mut self) -> Option<&mut dyn SnapshotControl> {
        None
    }
    fn extensions(&mut self) -> Option<&mut dyn ExtensionProvider> {
        None
    }
}

pub trait PlatformAdapter: Send + Sync {
    fn descriptor(&self) -> AdapterDescriptor;
    fn create_session(
        &self,
        request: &BackendCreateRequest,
    ) -> Result<Box<dyn BackendSession>, SessionError>;
}

pub trait ToolchainAdapter: Send + Sync {
    fn descriptor(&self) -> ToolchainDescriptor;
    fn build(
        &self,
        input: &BuildInput,
        cancel: &dyn Fn() -> bool,
    ) -> Result<BuildOutput, SessionError>;
}

pub fn check_capability(
    catalog: &CapabilityCatalog,
    kind: CapabilityKind,
) -> Result<(), SessionError> {
    match catalog.availability(kind) {
        Some(CapabilityAvailability::Available) => Ok(()),
        Some(CapabilityAvailability::TemporarilyUnavailable { reason }) => {
            Err(SessionError::TemporarilyUnavailable {
                capability: kind,
                reason: reason.clone(),
            })
        }
        None => Err(SessionError::UnsupportedCapability { capability: kind }),
    }
}

#[derive(Default)]
pub struct BackendRegistry {
    adapters: Vec<Arc<dyn PlatformAdapter>>,
    keys: BTreeMap<(String, String), Arc<dyn PlatformAdapter>>,
    descriptors: BTreeMap<String, AdapterDescriptor>,
}

impl BackendRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, adapter: Arc<dyn PlatformAdapter>) -> Result<(), SessionError> {
        let descriptor = adapter.descriptor();
        let key = (
            descriptor.backend.id.0.clone(),
            descriptor.backend.version.clone(),
        );
        // Backend IDs are globally unique implementation identities. A backend
        // may list several platforms, so key by (platform, backend) as well.
        let mut keys_to_add = Vec::new();
        for platform in &descriptor.platforms {
            let k = (platform.id.0.clone(), descriptor.backend.id.0.clone());
            if self.keys.contains_key(&k) {
                return Err(SessionError::InvalidRequest {
                    message: format!(
                        "duplicate backend registration for platform {} backend {}",
                        platform.id, descriptor.backend.id
                    ),
                });
            }
            keys_to_add.push(k);
        }
        if self.descriptors.contains_key(&key.0) {
            return Err(SessionError::InvalidRequest {
                message: format!("duplicate backend id {}", descriptor.backend.id),
            });
        }
        self.descriptors.insert(key.0.clone(), descriptor.clone());
        for k in keys_to_add {
            self.keys.insert(k, adapter.clone());
        }
        self.adapters.push(adapter);
        Ok(())
    }

    pub fn adapters(&self) -> &[Arc<dyn PlatformAdapter>] {
        &self.adapters
    }

    pub fn backend_descriptors(&self) -> Vec<BackendDescriptor> {
        self.descriptors
            .values()
            .map(|d| d.backend.clone())
            .collect()
    }

    pub fn platform_descriptors(&self) -> Vec<PlatformDescriptor> {
        let mut out: BTreeMap<String, PlatformDescriptor> = BTreeMap::new();
        for descriptor in self.descriptors.values() {
            for platform in &descriptor.platforms {
                let entry =
                    out.entry(platform.id.0.clone())
                        .or_insert_with(|| PlatformDescriptor {
                            id: platform.id.clone(),
                            name: platform.name.clone(),
                            machine_configs: Vec::new(),
                            toolchains: Vec::new(),
                        });
                for config in &platform.machine_configs {
                    if !entry
                        .machine_configs
                        .iter()
                        .any(|existing| existing.id == config.id)
                    {
                        entry.machine_configs.push(config.clone());
                    }
                }
                for toolchain in &platform.toolchains {
                    if !entry.toolchains.contains(toolchain) {
                        entry.toolchains.push(toolchain.clone());
                    }
                }
            }
        }
        out.into_values().collect()
    }

    pub fn adapter_for(
        &self,
        platform: &PlatformId,
        backend: &BackendId,
    ) -> Option<Arc<dyn PlatformAdapter>> {
        self.keys
            .get(&(platform.0.clone(), backend.0.clone()))
            .cloned()
    }
}

pub fn find_machine_config<'a>(
    descriptor: &'a AdapterDescriptor,
    platform: &PlatformId,
    machine: &MachineConfigId,
) -> Option<&'a MachineConfigDescriptor> {
    descriptor
        .platforms
        .iter()
        .find(|p| &p.id == platform)?
        .machine_configs
        .iter()
        .find(|c| &c.id == machine)
}

pub fn validate_create_request(
    descriptor: &AdapterDescriptor,
    request: &BackendCreateRequest,
) -> Result<(), SessionError> {
    if descriptor.backend.id != request.backend {
        return Err(SessionError::UnknownBackend {
            platform: request.platform.clone(),
            backend: request.backend.clone(),
        });
    }
    let Some(config) = find_machine_config(descriptor, &request.platform, &request.machine_config)
    else {
        return Err(SessionError::UnknownPlatform {
            platform: request.platform.clone(),
        });
    };
    if !config.backends.contains(&request.backend)
        || !config.architectures.contains(&request.architecture)
    {
        return Err(SessionError::InvalidRequest {
            message: format!(
                "backend {} cannot create {}/{}/{}",
                request.backend, request.platform, request.machine_config, request.architecture
            ),
        });
    }
    Ok(())
}

#[derive(Default)]
pub struct ArchitectureRegistry {
    adapters: BTreeMap<String, Arc<dyn ArchitectureAdapter>>,
}

impl ArchitectureRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(&mut self, adapter: Arc<dyn ArchitectureAdapter>) -> Result<(), SessionError> {
        let id = adapter.descriptor().id;
        if self.adapters.contains_key(&id.0) {
            return Err(SessionError::InvalidRequest {
                message: format!("duplicate architecture registration {}", id),
            });
        }
        self.adapters.insert(id.0, adapter);
        Ok(())
    }
    pub fn get(&self, id: &ArchitectureId) -> Option<Arc<dyn ArchitectureAdapter>> {
        self.adapters.get(&id.0).cloned()
    }
    pub fn descriptors(&self) -> Vec<ArchitectureDescriptor> {
        self.adapters.values().map(|a| a.descriptor()).collect()
    }
}

#[derive(Default)]
pub struct ToolchainRegistry {
    adapters: BTreeMap<String, Arc<dyn ToolchainAdapter>>,
}

impl ToolchainRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(&mut self, adapter: Arc<dyn ToolchainAdapter>) -> Result<(), SessionError> {
        let id = adapter.descriptor().id;
        if self.adapters.contains_key(&id.0) {
            return Err(SessionError::InvalidRequest {
                message: format!("duplicate toolchain registration {}", id),
            });
        }
        self.adapters.insert(id.0, adapter);
        Ok(())
    }
    pub fn get(&self, id: &ToolchainId) -> Option<Arc<dyn ToolchainAdapter>> {
        self.adapters.get(&id.0).cloned()
    }
    pub fn descriptors(&self) -> Vec<ToolchainDescriptor> {
        self.adapters.values().map(|a| a.descriptor()).collect()
    }
}
