//! Qwen8080 CP/M platform adapter. Emulator state stays inside Qwen8080;
//! debugger memory access uses the upstream side-effect-free memory API.

use i8080_cli::boot::BootMachine;
use i8080_core::CpuKind;
use retro_api::*;
use retro_platform::*;

pub const PLATFORM_ID: &str = "cpm";
pub const MACHINE_CONFIG_ID: &str = "cpm-2.2";
pub const ARCHITECTURE_ID: &str = "i8080";
pub const BACKEND_ID: &str = "qwen8080";
pub const TOOLCHAIN_ID: &str = "i8080-asm";

fn register_descriptors() -> Vec<RegisterDescriptor> {
    let mut regs = Vec::new();
    for (id, name) in [
        ("a", "A"),
        ("b", "B"),
        ("c", "C"),
        ("d", "D"),
        ("e", "E"),
        ("h", "H"),
        ("l", "L"),
        ("f", "F"),
    ] {
        regs.push(RegisterDescriptor {
            id: id.into(),
            name: name.into(),
            bit_width: 8,
            writable: true,
            group: Some("general".into()),
        });
    }
    for (id, name) in [("pc", "PC"), ("sp", "SP")] {
        regs.push(RegisterDescriptor {
            id: id.into(),
            name: name.into(),
            bit_width: 16,
            writable: true,
            group: Some("control".into()),
        });
    }
    regs
}

fn memory_space() -> AddressSpaceDescriptor {
    AddressSpaceDescriptor {
        id: "ram".into(),
        name: "CP/M 64K RAM".into(),
        address_bits: 16,
        size: 65536,
        readable: true,
        writable: true,
        side_effect_free_inspection: true,
    }
}

fn catalog() -> CapabilityCatalog {
    let entries = vec![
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
            note: Some("direct 64K RAM peek/poke; never touches I/O ports".into()),
        },
        CapabilityDescriptor {
            kind: CapabilityKind::Breakpoints,
            availability: CapabilityAvailability::Available,
            note: Some("instruction-boundary PC breakpoints".into()),
        },
        CapabilityDescriptor {
            kind: CapabilityKind::Watchpoints,
            availability: CapabilityAvailability::Available,
            note: Some("side-effect-free RAM range watchpoints".into()),
        },
        CapabilityDescriptor {
            kind: CapabilityKind::Disassembly,
            availability: CapabilityAvailability::Available,
            note: None,
        },
        CapabilityDescriptor {
            kind: CapabilityKind::SourceDebugging,
            availability: CapabilityAvailability::Available,
            note: None,
        },
        CapabilityDescriptor {
            kind: CapabilityKind::TerminalIo,
            availability: CapabilityAvailability::Available,
            note: Some("CP/M BDOS console input/output".into()),
        },
        CapabilityDescriptor {
            kind: CapabilityKind::Metrics,
            availability: CapabilityAvailability::Available,
            note: None,
        },
    ];
    CapabilityCatalog {
        entries,
        execution: Some(ExecutionDescriptor {
            step_units: vec![StepUnit::Instruction, StepUnit::VirtualCycles],
            deterministic: true,
            supports_halt: true,
            cycle_semantics: "Intel 8080 T-states from Qwen8080 Cpu::cycles; one whole instruction per instruction step".into(),
            frame_semantics: None,
        }),
        memory_spaces: vec![memory_space()],
        registers: register_descriptors(),
        display: None,
        input_devices: Vec::new(),
        snapshot: None,
    }
}

pub struct Qwen8080Architecture;

fn reg8(op: u8) -> &'static str {
    ["B", "C", "D", "E", "H", "L", "M", "A"][(op & 7) as usize]
}

fn rp_name(op: u8) -> &'static str {
    ["B", "D", "H", "SP"][((op >> 4) & 3) as usize]
}

fn cc_name(op: u8) -> &'static str {
    ["NZ", "Z", "NC", "C", "PO", "PE", "P", "M"][((op >> 3) & 7) as usize]
}

fn opcode_len(op: u8) -> usize {
    match op {
        0x06 | 0x0E | 0x16 | 0x1E | 0x26 | 0x2E | 0x36 | 0x3E | 0xC6 | 0xCE | 0xD6 | 0xDE
        | 0xE6 | 0xEE | 0xF6 | 0xFE | 0xD3 | 0xDB => 2,
        0x01 | 0x11 | 0x21 | 0x31 | 0x22 | 0x2A | 0x32 | 0x3A | 0xC2 | 0xC3 | 0xC4 | 0xCA
        | 0xCC | 0xCD | 0xD2 | 0xD4 | 0xDA | 0xDC | 0xE2 | 0xE4 | 0xEA | 0xEC | 0xF2 | 0xF4
        | 0xFA | 0xFC => 3,
        _ => 1,
    }
}

fn decode(op: u8, bytes: &[u8], address: u64) -> DisassembledInstruction {
    let len = opcode_len(op).min(bytes.len().max(1));
    let b1 = bytes.get(1).copied().unwrap_or(0);
    let b2 = bytes.get(2).copied().unwrap_or(0);
    let nn = u16::from(b1) | (u16::from(b2) << 8);
    let (text, target) = match op {
        0x00 => ("NOP".into(), None),
        0x02 => (format!("STAX {}", reg8(op)), None),
        0x12 => (format!("STAX {}", reg8(op)), None),
        0x0A => (format!("LDAX {}", reg8(op)), None),
        0x1A => (format!("LDAX {}", reg8(op)), None),
        0x01 | 0x11 | 0x21 | 0x31 => (format!("LXI {}, 0x{nn:04x}", rp_name(op)), None),
        0x03 | 0x0B | 0x13 | 0x1B | 0x23 | 0x2B | 0x33 | 0x3B => {
            let name = if op & 0x08 == 0 { "INX" } else { "DCX" };
            (format!("{name} {}", rp_name(op)), None)
        }
        0x09 | 0x19 | 0x29 | 0x39 => (format!("DAD {}", rp_name(op)), None),
        0x04 | 0x0C | 0x14 | 0x1C | 0x24 | 0x2C | 0x34 | 0x3C => {
            (format!("INR {}", reg8(op >> 3)), None)
        }
        0x05 | 0x0D | 0x15 | 0x1D | 0x25 | 0x2D | 0x35 | 0x3D => {
            (format!("DCR {}", reg8(op >> 3)), None)
        }
        0x06 | 0x0E | 0x16 | 0x1E | 0x26 | 0x2E | 0x36 | 0x3E => {
            (format!("MVI {}, 0x{b1:02x}", reg8(op >> 3)), None)
        }
        0x07 => ("RLC".into(), None),
        0x0F => ("RRC".into(), None),
        0x17 => ("RAL".into(), None),
        0x1F => ("RAR".into(), None),
        0x27 => ("DAA".into(), None),
        0x2F => ("CMA".into(), None),
        0x37 => ("STC".into(), None),
        0x3F => ("CMC".into(), None),
        0x22 => (format!("SHLD 0x{nn:04x}"), None),
        0x2A => (format!("LHLD 0x{nn:04x}"), None),
        0x32 => (format!("STA 0x{nn:04x}"), None),
        0x3A => (format!("LDA 0x{nn:04x}"), None),
        0x40..=0x7F if op != 0x76 => (format!("MOV {}, {}", reg8(op >> 3), reg8(op)), None),
        0x76 => ("HLT".into(), None),
        0x80..=0xBF => {
            let opname =
                ["ADD", "ADC", "SUB", "SBB", "ANA", "XRA", "ORA", "CMP"][((op >> 3) & 7) as usize];
            (format!("{opname} {}", reg8(op)), None)
        }
        0xC0..=0xF8 if op & 0xC7 == 0xC0 => (format!("R{}", cc_name(op)), None),
        0xC2 | 0xCA | 0xD2 | 0xDA | 0xE2 | 0xEA | 0xF2 | 0xFA => {
            (format!("J{} 0x{nn:04x}", cc_name(op)), Some(u64::from(nn)))
        }
        0xC4 | 0xCC | 0xD4 | 0xDC | 0xE4 | 0xEC | 0xF4 | 0xFC => {
            (format!("C{} 0x{nn:04x}", cc_name(op)), Some(u64::from(nn)))
        }
        0xC3 => ("JMP 0xNNNN".into(), Some(u64::from(nn))),
        0xCD => ("CALL 0xNNNN".into(), Some(u64::from(nn))),
        0xC6 | 0xCE | 0xD6 | 0xDE | 0xE6 | 0xEE | 0xF6 | 0xFE => {
            let opname =
                ["ADI", "ACI", "SUI", "SBI", "ANI", "XRI", "ORI", "CPI"][((op >> 3) & 7) as usize];
            (format!("{opname} 0x{b1:02x}"), None)
        }
        0xC9 => ("RET".into(), None),
        0xD3 => (format!("OUT 0x{b1:02x}"), None),
        0xDB => (format!("IN 0x{b1:02x}"), None),
        0xE3 => ("XTHL".into(), None),
        0xE9 => ("PCHL".into(), None),
        0xEB => ("XCHG".into(), None),
        0xF3 => ("DI".into(), None),
        0xF9 => ("SPHL".into(), None),
        0xFB => ("EI".into(), None),
        0xC7 | 0xCF | 0xD7 | 0xDF | 0xE7 | 0xEF | 0xF7 | 0xFF => {
            (format!("RST {}", (op & 0x38) >> 3), None)
        }
        _ => (format!("DB 0x{op:02x}"), None),
    };
    let text = if text == "JMP 0xNNNN" {
        format!("JMP 0x{nn:04x}")
    } else if text == "CALL 0xNNNN" {
        format!("CALL 0x{nn:04x}")
    } else {
        text
    };
    DisassembledInstruction {
        address,
        bytes: bytes[..len].to_vec(),
        text,
        target,
        source: None,
    }
}

impl ArchitectureAdapter for Qwen8080Architecture {
    fn descriptor(&self) -> ArchitectureDescriptor {
        ArchitectureDescriptor {
            id: ArchitectureId::new(ARCHITECTURE_ID),
            name: "Intel 8080".into(),
            address_bits: 16,
            registers: register_descriptors(),
        }
    }

    fn disassemble(
        &self,
        bytes: &[u8],
        address: u64,
    ) -> Result<Vec<DisassembledInstruction>, SessionError> {
        let mut out = Vec::new();
        let mut offset = 0usize;
        while offset < bytes.len() {
            let op = bytes[offset];
            let len = opcode_len(op).min(bytes.len() - offset);
            out.push(decode(
                op,
                &bytes[offset..offset + len],
                address + offset as u64,
            ));
            offset += len;
        }
        Ok(out)
    }

    fn instruction_length(&self, bytes: &[u8]) -> Option<usize> {
        let op = *bytes.first()?;
        Some(opcode_len(op).min(bytes.len()))
    }
}

pub struct Qwen8080Adapter;

impl PlatformAdapter for Qwen8080Adapter {
    fn descriptor(&self) -> AdapterDescriptor {
        let backend = BackendDescriptor {
            id: BackendId::new(BACKEND_ID),
            name: "Qwen8080".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            platforms: vec![PlatformId::new(PLATFORM_ID)],
            architectures: vec![ArchitectureId::new(ARCHITECTURE_ID)],
        };
        AdapterDescriptor {
            backend,
            platforms: vec![PlatformDescriptor {
                id: PlatformId::new(PLATFORM_ID),
                name: "CP/M".into(),
                machine_configs: vec![MachineConfigDescriptor {
                    id: MachineConfigId::new(MACHINE_CONFIG_ID),
                    platform: PlatformId::new(PLATFORM_ID),
                    name: "CP/M 2.2 64K".into(),
                    architectures: vec![ArchitectureId::new(ARCHITECTURE_ID)],
                    backends: vec![BackendId::new(BACKEND_ID)],
                    toolchains: vec![ToolchainId::new(TOOLCHAIN_ID)],
                }],
                toolchains: vec![ToolchainId::new(TOOLCHAIN_ID)],
            }],
        }
    }

    fn create_session(
        &self,
        request: &BackendCreateRequest,
    ) -> Result<Box<dyn BackendSession>, SessionError> {
        if request.platform.as_str() != PLATFORM_ID
            || request.machine_config.as_str() != MACHINE_CONFIG_ID
            || request.architecture.as_str() != ARCHITECTURE_ID
            || request.backend.as_str() != BACKEND_ID
        {
            return Err(SessionError::InvalidRequest {
                message: format!(
                    "Qwen8080 does not support {}/{}/{}/{}",
                    request.platform, request.machine_config, request.architecture, request.backend
                ),
            });
        }
        Ok(Box::new(Qwen8080Session::new(&request.program.bytes)?))
    }
}

pub struct Qwen8080Session {
    machine: BootMachine,
    initial_program: Vec<u8>,
    instructions: u64,
    cycles: u64,
    cycle_base: u64,
    halted: bool,
}

impl Qwen8080Session {
    pub fn new(program: &[u8]) -> Result<Self, SessionError> {
        let machine = build_machine(program)?;
        let cycle_base = machine.cpu.cycles();
        Ok(Self {
            machine,
            initial_program: program.to_vec(),
            instructions: 0,
            cycles: 0,
            cycle_base,
            halted: false,
        })
    }

    fn position(&self) -> ExecutionPosition {
        ExecutionPosition {
            instructions: self.instructions,
            virtual_cycles: self.cycles,
            frames: 0,
        }
    }
    fn is_halted(&self) -> bool {
        self.halted || self.machine.cpu.halted()
    }
    fn current_delta(&self, instructions: u64, cycles: u64) -> ExecutionDelta {
        ExecutionDelta {
            position: self.position(),
            instructions,
            cycles,
            frames: 0,
            halted: self.is_halted(),
        }
    }
}

fn build_machine(program: &[u8]) -> Result<BootMachine, SessionError> {
    let mut machine =
        BootMachine::new_mem(CpuKind::I8080).map_err(|e| SessionError::Backend { message: e })?;
    machine.bus.set_bdos_vector();
    machine
        .init_bdos_disk()
        .map_err(|e| SessionError::Backend { message: e })?;
    machine
        .load_com(program)
        .map_err(|e| SessionError::InvalidRequest { message: e })?;
    machine.enter_program();
    Ok(machine)
}

impl ExecutionControl for Qwen8080Session {
    fn step_instruction(&mut self) -> Result<ExecutionDelta, SessionError> {
        if self.is_halted() {
            return Ok(self.current_delta(0, 0));
        }
        let before_cycles = self.cycles;
        self.machine
            .step()
            .map_err(|e| SessionError::Backend { message: e })?;
        self.instructions += 1;
        self.cycles = self.machine.cpu.cycles().saturating_sub(self.cycle_base);
        if self.machine.cpu.pc() == 0 {
            self.halted = true;
        }
        let delta_cycles = self.cycles.saturating_sub(before_cycles);
        Ok(self.current_delta(1, delta_cycles))
    }

    fn step_cycles(&mut self, cycles: u64) -> Result<ExecutionDelta, SessionError> {
        let start = self.position();
        let mut guard = 0u64;
        while self
            .position()
            .virtual_cycles
            .saturating_sub(start.virtual_cycles)
            < cycles
        {
            if self.is_halted() {
                break;
            }
            guard += 1;
            if guard > 1_000_000 {
                return Err(SessionError::TemporarilyUnavailable {
                    capability: CapabilityKind::Execution,
                    reason: "cycle step budget guard reached".into(),
                });
            }
            self.step_instruction()?;
        }
        Ok(ExecutionDelta {
            position: self.position(),
            instructions: self.instructions - start.instructions,
            cycles: self.cycles - start.virtual_cycles,
            frames: 0,
            halted: self.is_halted(),
        })
    }

    fn step_frames(&mut self, _frames: u64) -> Result<ExecutionDelta, SessionError> {
        Err(SessionError::UnsupportedCapability {
            capability: CapabilityKind::Execution,
        })
    }

    fn run_batch(
        &mut self,
        budget: &ExecutionBudget,
        cancel: &dyn Fn() -> bool,
    ) -> Result<RunResult, SessionError> {
        let start = self.position();
        let reason = loop {
            if cancel() {
                break StopReason::Cancelled;
            }
            let p = self.position();
            if budget
                .max_instructions
                .map(|m| p.instructions - start.instructions >= m)
                .unwrap_or(false)
                || budget
                    .max_cycles
                    .map(|m| p.virtual_cycles - start.virtual_cycles >= m)
                    .unwrap_or(false)
            {
                break StopReason::BudgetExhausted;
            }
            if self.is_halted() {
                break StopReason::Halted;
            }
            self.step_instruction()?;
        };
        let now = self.position();
        Ok(RunResult {
            reason,
            delta: ExecutionDelta {
                position: now.clone(),
                instructions: now.instructions - start.instructions,
                cycles: now.virtual_cycles - start.virtual_cycles,
                frames: 0,
                halted: self.is_halted(),
            },
            pc: u64::from(self.machine.cpu.pc()),
        })
    }

    fn state(&self) -> ExecutionState {
        ExecutionState {
            position: self.position(),
            halted: self.is_halted(),
        }
    }

    fn reset(&mut self) -> Result<(), SessionError> {
        let machine = build_machine(&self.initial_program)?;
        self.cycle_base = machine.cpu.cycles();
        self.machine = machine;
        self.instructions = 0;
        self.cycles = 0;
        self.halted = false;
        Ok(())
    }
}

impl CpuInspection for Qwen8080Session {
    fn cpu_state(&self) -> Result<CpuStateView, SessionError> {
        let st = self.machine.cpu.get_state();
        let mut registers = Vec::new();
        for (id, name, value) in [
            ("a", "A", u64::from(st.a)),
            ("b", "B", u64::from(st.b)),
            ("c", "C", u64::from(st.c)),
            ("d", "D", u64::from(st.d)),
            ("e", "E", u64::from(st.e)),
            ("h", "H", u64::from(st.h)),
            ("l", "L", u64::from(st.l)),
            ("f", "F", u64::from(st.f)),
        ] {
            registers.push(RegisterValue {
                id: id.into(),
                name: name.into(),
                value,
                bit_width: 8,
                writable: true,
            });
        }
        for (id, name, value) in [
            ("pc", "PC", u64::from(st.pc)),
            ("sp", "SP", u64::from(st.sp)),
        ] {
            registers.push(RegisterValue {
                id: id.into(),
                name: name.into(),
                value,
                bit_width: 16,
                writable: true,
            });
        }
        Ok(CpuStateView {
            architecture: ArchitectureId::new(ARCHITECTURE_ID),
            pc: u64::from(st.pc),
            halted: self.is_halted(),
            registers,
            revision: self.instructions,
        })
    }

    fn pc(&self) -> Result<u64, SessionError> {
        Ok(u64::from(self.machine.cpu.pc()))
    }

    fn write_register(&mut self, id: &str, value: u64) -> Result<(), SessionError> {
        let mut st = self.machine.cpu.get_state();
        match id.to_ascii_lowercase().as_str() {
            "a" | "b" | "c" | "d" | "e" | "h" | "l" | "f" => {
                if value > 0xFF {
                    return Err(SessionError::InvalidRequest {
                        message: format!("register {id} value out of 8-bit range"),
                    });
                }
                let v = value as u8;
                match id.to_ascii_lowercase().as_str() {
                    "a" => st.a = v,
                    "b" => st.b = v,
                    "c" => st.c = v,
                    "d" => st.d = v,
                    "e" => st.e = v,
                    "h" => st.h = v,
                    "l" => st.l = v,
                    "f" => st.f = v,
                    _ => unreachable!(),
                }
            }
            "pc" => {
                if value > 0xFFFF {
                    return Err(SessionError::InvalidRequest {
                        message: "register pc value out of 16-bit range".into(),
                    });
                }
                st.pc = value as u16;
            }
            "sp" => {
                if value > 0xFFFF {
                    return Err(SessionError::InvalidRequest {
                        message: "register sp value out of 16-bit range".into(),
                    });
                }
                st.sp = value as u16;
            }
            _ => return Err(SessionError::UnknownRegister { id: id.into() }),
        }
        self.machine.cpu.set_state(&st);
        Ok(())
    }
}

impl MemoryAccess for Qwen8080Session {
    fn memory_spaces(&self) -> Vec<AddressSpaceDescriptor> {
        vec![memory_space()]
    }

    fn read_memory(
        &self,
        space: &str,
        address: u64,
        length: usize,
    ) -> Result<Vec<u8>, SessionError> {
        if space != "ram" || address > 0xFFFF || length > 65536 || address as usize + length > 65536
        {
            return Err(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length,
            });
        }
        self.machine
            .bus
            .peek_memory(address as u16, length)
            .map_err(|_| SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length,
            })
    }

    fn write_memory(
        &mut self,
        space: &str,
        address: u64,
        bytes: &[u8],
    ) -> Result<(), SessionError> {
        if space != "ram"
            || address > 0xFFFF
            || bytes.len() > 65536
            || address as usize + bytes.len() > 65536
        {
            return Err(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length: bytes.len(),
            });
        }
        self.machine
            .bus
            .poke_memory(address as u16, bytes)
            .map_err(|_| SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length: bytes.len(),
            })
    }
}

impl TerminalIo for Qwen8080Session {
    fn terminal_write_input(&mut self, bytes: &[u8]) -> Result<(), SessionError> {
        self.machine.bus.push_input(bytes);
        Ok(())
    }

    fn take_terminal_output(&mut self) -> Vec<u8> {
        self.machine.bus.take_output()
    }
}

impl BackendSession for Qwen8080Session {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            id: BackendId::new(BACKEND_ID),
            name: "Qwen8080".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            platforms: vec![PlatformId::new(PLATFORM_ID)],
            architectures: vec![ArchitectureId::new(ARCHITECTURE_ID)],
        }
    }

    fn capabilities(&self) -> CapabilityCatalog {
        catalog()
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
    fn terminal(&mut self) -> Option<&mut dyn TerminalIo> {
        Some(self)
    }
}
