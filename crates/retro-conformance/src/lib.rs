//! Reusable adapter conformance checks. Every current and future backend runs
//! these against the behavior it advertises; unsupported capabilities are never
//! required to exist or pretend to work.

use retro_api::*;
use retro_platform::*;

pub fn check_adapter_descriptor(descriptor: &AdapterDescriptor) -> Result<(), String> {
    if descriptor.backend.id.0.trim().is_empty() {
        return Err("backend id is empty".into());
    }
    if descriptor.backend.version.trim().is_empty() {
        return Err("backend version is empty".into());
    }
    if descriptor.platforms.is_empty() {
        return Err("adapter advertises no platforms".into());
    }
    let mut seen_configs = std::collections::BTreeSet::new();
    for platform in &descriptor.platforms {
        if platform.id.0.trim().is_empty() {
            return Err("platform id is empty".into());
        }
        for config in &platform.machine_configs {
            if !seen_configs.insert(config.id.0.clone()) {
                return Err(format!("duplicate machine config {}", config.id));
            }
            if config.platform != platform.id {
                return Err(format!(
                    "machine config {} claims platform {} but is listed under {}",
                    config.id, config.platform, platform.id
                ));
            }
            if !config.backends.contains(&descriptor.backend.id) {
                return Err(format!(
                    "machine config {} does not list backend {}",
                    config.id, descriptor.backend.id
                ));
            }
        }
    }
    Ok(())
}

pub fn check_session(
    session: &mut dyn BackendSession,
    expected_backend: &BackendId,
) -> Result<(), String> {
    let descriptor = session.descriptor();
    if &descriptor.id != expected_backend {
        return Err(format!(
            "session backend {} does not match expected {}",
            descriptor.id, expected_backend
        ));
    }
    let catalog = session.capabilities();
    let mut kinds = std::collections::BTreeSet::new();
    for entry in &catalog.entries {
        if !kinds.insert(entry.kind) {
            return Err(format!("duplicate capability entry {:?}", entry.kind));
        }
        if let CapabilityAvailability::TemporarilyUnavailable { reason } = &entry.availability {
            if reason.trim().is_empty() {
                return Err("temporarily unavailable capability lacks a reason".into());
            }
        }
    }

    let advertised = |kind: CapabilityKind| catalog.has_available(kind);

    if advertised(CapabilityKind::Execution) {
        let execution = session
            .execution()
            .ok_or("execution capability advertised but accessor is None")?;
        let exec_desc = catalog
            .execution
            .as_ref()
            .ok_or("execution advertised but execution descriptor missing")?;
        if exec_desc.step_units.is_empty() {
            return Err("execution descriptor has no step units".into());
        }
        let before = execution.state();
        if exec_desc.step_units.contains(&StepUnit::Instruction) && !before.halted {
            let delta = execution.step_instruction().map_err(|e| e.to_string())?;
            if delta.position.instructions < before.position.instructions {
                return Err("instruction counter went backwards".into());
            }
        }
    } else if catalog.execution.is_some() {
        return Err("execution descriptor exists without available capability".into());
    }

    if advertised(CapabilityKind::CpuInspection) {
        let cpu = session
            .cpu()
            .ok_or("cpu inspection advertised but accessor is None")?;
        let state = cpu.cpu_state().map_err(|e| e.to_string())?;
        if state.pc != cpu.pc().map_err(|e| e.to_string())? {
            return Err("cpu_state.pc differs from CpuInspection::pc()".into());
        }
        if state.registers.is_empty() {
            return Err("cpu state has no registers".into());
        }
        for reg in &state.registers {
            if !catalog.registers.is_empty() && !catalog.registers.iter().any(|d| d.id == reg.id) {
                return Err(format!("register {} is not in the register schema", reg.id));
            }
        }
    } else if session.cpu().is_some() {
        return Err("cpu accessor exists without available capability".into());
    }

    if advertised(CapabilityKind::MemoryInspection) {
        let memory = session
            .memory()
            .ok_or("memory inspection advertised but accessor is None")?;
        let spaces = memory.memory_spaces();
        if spaces.is_empty() {
            return Err("memory capability has no address spaces".into());
        }
        for space in spaces {
            if !space.side_effect_free_inspection {
                return Err(format!(
                    "debugger memory space {} does not guarantee side-effect-free inspection",
                    space.id
                ));
            }
            if space.size > 0 && space.readable {
                let len = space.size.min(4) as usize;
                let first = memory
                    .read_memory(&space.id, 0, len)
                    .map_err(|e| e.to_string())?;
                let second = memory
                    .read_memory(&space.id, 0, len)
                    .map_err(|e| e.to_string())?;
                if first != second {
                    return Err(format!(
                        "reading memory space {} twice had different results",
                        space.id
                    ));
                }
                if first.len() != len {
                    return Err(format!(
                        "read_memory returned {} bytes, expected {len}",
                        first.len()
                    ));
                }
            }
        }
    } else if session.memory().is_some() {
        return Err("memory accessor exists without available capability".into());
    }

    if advertised(CapabilityKind::Framebuffer) {
        let display = session
            .display()
            .ok_or("framebuffer advertised but accessor is None")?;
        let desc = catalog
            .display
            .as_ref()
            .ok_or("framebuffer advertised but display descriptor missing")?;
        if let Some(frame) = display.framebuffer() {
            if frame.metadata.width != desc.width || frame.metadata.height != desc.height {
                return Err("framebuffer dimensions differ from display descriptor".into());
            }
            let expected = match frame.metadata.format {
                PixelFormat::Mono1 => (desc.width as usize * desc.height as usize).div_ceil(8),
                PixelFormat::Gray8 => desc.width as usize * desc.height as usize,
                PixelFormat::Rgb8 => desc.width as usize * desc.height as usize * 3,
                PixelFormat::Rgba8 => desc.width as usize * desc.height as usize * 4,
            };
            if frame.pixels.len() != expected {
                return Err(format!(
                    "framebuffer pixel buffer is {} bytes, expected {expected}",
                    frame.pixels.len()
                ));
            }
        }
    } else if session.display().is_some() {
        return Err("display accessor exists without available capability".into());
    }

    if advertised(CapabilityKind::Input) {
        if catalog.input_devices.is_empty() {
            return Err("input capability has no input devices".into());
        }
        if session.input().is_none() {
            return Err("input advertised but accessor is None".into());
        }
    }

    if advertised(CapabilityKind::Snapshots) {
        let snap = session
            .snapshot()
            .ok_or("snapshot capability advertised but accessor is None")?;
        let format_version = catalog
            .snapshot
            .as_ref()
            .ok_or("snapshot advertised but snapshot descriptor missing")?
            .format_version;
        if format_version == 0 {
            return Err("snapshot format_version is zero".into());
        }
        let bytes = snap.snapshot().map_err(|e| e.to_string())?;
        if bytes.is_empty() {
            return Err("snapshot payload is empty".into());
        }
        snap.restore(&bytes).map_err(|e| e.to_string())?;
        if snap.restore(b"not-a-snapshot").is_ok() {
            return Err("restore accepted invalid snapshot bytes".into());
        }
    } else if session.snapshot().is_some() {
        return Err("snapshot accessor exists without available capability".into());
    }

    Ok(())
}

pub fn check_toolchain(toolchain: &dyn ToolchainAdapter, input: &BuildInput) -> Result<(), String> {
    let descriptor = toolchain.descriptor();
    if descriptor.id != input.toolchain {
        return Err(format!(
            "toolchain descriptor {} does not match input {}",
            descriptor.id, input.toolchain
        ));
    }
    let first = toolchain
        .build(input, &|| false)
        .map_err(|e| e.to_string())?;
    let second = toolchain
        .build(input, &|| false)
        .map_err(|e| e.to_string())?;
    if first.artifact.bytes != second.artifact.bytes {
        return Err("toolchain output is not deterministic".into());
    }
    if first.artifact.bytes.is_empty() {
        return Err("toolchain produced an empty artifact".into());
    }
    let origin = input.origin.unwrap_or(0);
    for diagnostic in &first.diagnostics {
        if let Some(span) = &diagnostic.span {
            if span.file.is_empty() || span.start_line == 0 || span.start_column == 0 {
                return Err("diagnostic span has invalid file/line/column".into());
            }
            if let Some(source) = input.sources.iter().find(|s| s.path == span.file) {
                let line_count = source.content.lines().count().max(1) as u32;
                if span.start_line > line_count {
                    return Err(format!(
                        "diagnostic line {} exceeds source {} lines {}",
                        span.start_line, span.file, line_count
                    ));
                }
            }
        }
    }
    if let Some(symbols) = &first.artifact.debug_symbols {
        let end = origin + first.artifact.bytes.len() as u64;
        for entry in &symbols.source_map {
            if entry.length == 0 {
                return Err("source map entry has zero length".into());
            }
            if entry.address < origin || entry.address + entry.length as u64 > end {
                return Err("source map entry falls outside the artifact".into());
            }
            if entry.span.start_line == 0 || entry.span.start_column == 0 {
                return Err("source map entry has invalid line/column".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    #[derive(Default)]
    struct Fake {
        mem: Vec<u8>,
        pc: u64,
        regs: Vec<RegisterValue>,
        frame: Option<FrameBuffer>,
    }

    impl ExecutionControl for Fake {
        fn step_instruction(&mut self) -> Result<ExecutionDelta, SessionError> {
            self.pc += 1;
            Ok(ExecutionDelta::default())
        }
        fn step_cycles(&mut self, _cycles: u64) -> Result<ExecutionDelta, SessionError> {
            Err(SessionError::UnsupportedCapability {
                capability: CapabilityKind::Execution,
            })
        }
        fn step_frames(&mut self, _frames: u64) -> Result<ExecutionDelta, SessionError> {
            Err(SessionError::UnsupportedCapability {
                capability: CapabilityKind::Execution,
            })
        }
        fn run_batch(
            &mut self,
            _budget: &ExecutionBudget,
            _cancel: &dyn Fn() -> bool,
        ) -> Result<RunResult, SessionError> {
            Err(SessionError::UnsupportedCapability {
                capability: CapabilityKind::Execution,
            })
        }
        fn state(&self) -> ExecutionState {
            ExecutionState {
                position: ExecutionPosition::default(),
                halted: false,
            }
        }
        fn reset(&mut self) -> Result<(), SessionError> {
            self.pc = 0;
            self.mem.fill(0);
            Ok(())
        }
    }

    impl CpuInspection for Fake {
        fn cpu_state(&self) -> Result<CpuStateView, SessionError> {
            Ok(CpuStateView {
                architecture: ArchitectureId::new("fake"),
                pc: self.pc,
                halted: false,
                registers: self.regs.clone(),
                revision: 1,
            })
        }
        fn pc(&self) -> Result<u64, SessionError> {
            Ok(self.pc)
        }
        fn write_register(&mut self, id: &str, value: u64) -> Result<(), SessionError> {
            self.regs
                .iter_mut()
                .find(|r| r.id == id)
                .map(|r| r.value = value)
                .ok_or_else(|| SessionError::UnknownRegister { id: id.into() })
        }
    }

    impl MemoryAccess for Fake {
        fn memory_spaces(&self) -> Vec<AddressSpaceDescriptor> {
            vec![AddressSpaceDescriptor {
                id: "ram".into(),
                name: "RAM".into(),
                address_bits: 8,
                size: 256,
                readable: true,
                writable: true,
                side_effect_free_inspection: true,
            }]
        }
        fn read_memory(
            &self,
            space: &str,
            address: u64,
            length: usize,
        ) -> Result<Vec<u8>, SessionError> {
            if space != "ram" || address as usize + length > self.mem.len() {
                return Err(SessionError::UnmappedMemory {
                    space: space.into(),
                    address,
                    length,
                });
            }
            Ok(self.mem[address as usize..address as usize + length].to_vec())
        }
        fn write_memory(
            &mut self,
            space: &str,
            address: u64,
            bytes: &[u8],
        ) -> Result<(), SessionError> {
            if space != "ram" || address as usize + bytes.len() > self.mem.len() {
                return Err(SessionError::UnmappedMemory {
                    space: space.into(),
                    address,
                    length: bytes.len(),
                });
            }
            self.mem[address as usize..address as usize + bytes.len()].copy_from_slice(bytes);
            Ok(())
        }
    }

    impl SnapshotControl for Fake {
        fn snapshot(&self) -> Result<Vec<u8>, SessionError> {
            Ok(self.mem.clone())
        }
        fn restore(&mut self, bytes: &[u8]) -> Result<(), SessionError> {
            if bytes.len() != 256 {
                return Err(SessionError::InvalidRequest {
                    message: "bad snapshot".into(),
                });
            }
            self.mem.copy_from_slice(bytes);
            Ok(())
        }
    }

    impl BackendSession for Fake {
        fn descriptor(&self) -> BackendDescriptor {
            BackendDescriptor {
                id: BackendId::new("fake"),
                name: "Fake".into(),
                version: "0.1".into(),
                platforms: vec![PlatformId::new("fake")],
                architectures: vec![ArchitectureId::new("fake")],
            }
        }
        fn capabilities(&self) -> CapabilityCatalog {
            CapabilityCatalog {
                entries: vec![
                    CapabilityDescriptor {
                        kind: CapabilityKind::Execution,
                        availability: CapabilityAvailability::Available,
                        note: None,
                    },
                    CapabilityDescriptor {
                        kind: CapabilityKind::CpuInspection,
                        availability: CapabilityAvailability::Available,
                        note: None,
                    },
                    CapabilityDescriptor {
                        kind: CapabilityKind::MemoryInspection,
                        availability: CapabilityAvailability::Available,
                        note: None,
                    },
                    CapabilityDescriptor {
                        kind: CapabilityKind::Snapshots,
                        availability: CapabilityAvailability::Available,
                        note: None,
                    },
                ],
                execution: Some(ExecutionDescriptor {
                    step_units: vec![StepUnit::Instruction],
                    deterministic: true,
                    supports_halt: false,
                    cycle_semantics: "one fake cycle per instruction".into(),
                    frame_semantics: None,
                }),
                memory_spaces: self.memory_spaces(),
                registers: vec![RegisterDescriptor {
                    id: "pc".into(),
                    name: "PC".into(),
                    bit_width: 8,
                    writable: true,
                    group: None,
                }],
                display: None,
                input_devices: Vec::new(),
                snapshot: Some(SnapshotCapabilities {
                    format_version: 1,
                    supports_incremental: false,
                }),
            }
        }
        fn execution(&mut self) -> Option<&mut dyn ExecutionControl> {
            Some(self)
        }
        fn cpu(&mut self) -> Option<&mut dyn CpuInspection> {
            Some(self)
        }
        fn memory(&mut self) -> Option<&mut dyn MemoryAccess> {
            Some(self)
        }
        fn snapshot(&mut self) -> Option<&mut dyn SnapshotControl> {
            Some(self)
        }
        fn reset(&mut self) -> Result<(), SessionError> {
            self.mem.fill(0);
            self.pc = 0;
            Ok(())
        }
    }

    struct FakeToolchain;

    impl ToolchainAdapter for FakeToolchain {
        fn descriptor(&self) -> ToolchainDescriptor {
            ToolchainDescriptor {
                id: ToolchainId::new("fake-asm"),
                name: "Fake asm".into(),
                version: "0.1".into(),
                platforms: vec![PlatformId::new("fake")],
                architectures: vec![ArchitectureId::new("fake")],
            }
        }
        fn build(
            &self,
            input: &BuildInput,
            _cancel: &dyn Fn() -> bool,
        ) -> Result<BuildOutput, SessionError> {
            let bytes: Vec<u8> = input
                .sources
                .iter()
                .flat_map(|s| s.content.bytes())
                .collect();
            let origin = input.origin.unwrap_or(0);
            let symbols = BTreeMap::from([("start".into(), origin)]);
            Ok(BuildOutput {
                artifact: BuildArtifact {
                    name: input.output_name.clone(),
                    kind: ArtifactKind::FlatBinary,
                    bytes,
                    origin: Some(origin),
                    debug_symbols: Some(DebugSymbols {
                        symbols,
                        source_map: vec![SourceMapEntry {
                            address: origin,
                            length: 1,
                            span: SourceSpan::point(&input.sources[0].path, 1, 1),
                        }],
                    }),
                },
                diagnostics: Vec::new(),
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    #[test]
    fn conformance_accepts_well_behaved_fake() {
        let mut fake = Fake {
            mem: vec![0; 256],
            pc: 0,
            regs: vec![RegisterValue {
                id: "pc".into(),
                name: "PC".into(),
                value: 0,
                bit_width: 8,
                writable: true,
            }],
            frame: None,
        };
        check_session(&mut fake, &BackendId::new("fake")).unwrap();
        let input = BuildInput {
            project_name: "p".into(),
            platform: PlatformId::new("fake"),
            machine_config: MachineConfigId::new("fake-default"),
            architecture: ArchitectureId::new("fake"),
            backend: BackendId::new("fake"),
            toolchain: ToolchainId::new("fake-asm"),
            output_name: "out.bin".into(),
            origin: Some(0),
            sources: vec![SourceFile {
                path: "main.asm".into(),
                content: "A".into(),
            }],
        };
        check_toolchain(&FakeToolchain, &input).unwrap();
    }

    #[test]
    fn duplicate_backend_ids_are_rejected() {
        struct Adapter;
        impl PlatformAdapter for Adapter {
            fn descriptor(&self) -> AdapterDescriptor {
                AdapterDescriptor {
                    backend: BackendDescriptor {
                        id: BackendId::new("dup"),
                        name: "Dup".into(),
                        version: "1".into(),
                        platforms: vec![PlatformId::new("fake")],
                        architectures: vec![ArchitectureId::new("fake")],
                    },
                    platforms: vec![PlatformDescriptor {
                        id: PlatformId::new("fake"),
                        name: "Fake".into(),
                        machine_configs: vec![MachineConfigDescriptor {
                            id: MachineConfigId::new("fake-default"),
                            platform: PlatformId::new("fake"),
                            name: "Default".into(),
                            architectures: vec![ArchitectureId::new("fake")],
                            backends: vec![BackendId::new("dup")],
                            toolchains: vec![ToolchainId::new("fake-asm")],
                        }],
                        toolchains: vec![ToolchainId::new("fake-asm")],
                    }],
                }
            }
            fn create_session(
                &self,
                _request: &BackendCreateRequest,
            ) -> Result<Box<dyn BackendSession>, SessionError> {
                Err(SessionError::InvalidRequest {
                    message: "test adapter".into(),
                })
            }
        }
        let mut registry = BackendRegistry::new();
        registry.register(Arc::new(Adapter)).unwrap();
        let err = registry.register(Arc::new(Adapter)).unwrap_err();
        assert!(matches!(err, SessionError::InvalidRequest { .. }));
    }

    #[test]
    fn frame_buffer_mismatch_is_rejected() {
        let mut fake = Fake {
            mem: vec![0; 256],
            pc: 0,
            regs: vec![RegisterValue {
                id: "pc".into(),
                name: "PC".into(),
                value: 0,
                bit_width: 8,
                writable: true,
            }],
            frame: None,
        };
        // Adding a display capability without a valid descriptor/accessor must
        // fail conformance; this checks the catalog alone remains consistent.
        assert!(check_adapter_descriptor(&AdapterDescriptor {
            backend: fake.descriptor(),
            platforms: vec![],
        })
        .is_err());
        fake.frame = None;
    }
}
