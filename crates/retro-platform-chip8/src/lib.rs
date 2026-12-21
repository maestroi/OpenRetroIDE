//! OpenChip-8 platform and CHIP-8 architecture adapters. All emulator state
//! stays private to this crate; only the SPI capability types cross the boundary.

use chip8_core::Cpu;
use retro_api::*;
use retro_platform::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const PLATFORM_ID: &str = "chip8";
pub const MACHINE_CONFIG_ID: &str = "chip8-standard";
pub const ARCHITECTURE_ID: &str = "chip8";
pub const BACKEND_ID: &str = "openchip8";
pub const INSTRUCTIONS_PER_FRAME: u64 = 500;

fn register_descriptors() -> Vec<RegisterDescriptor> {
    let mut regs = Vec::new();
    for i in 0..16 {
        regs.push(RegisterDescriptor {
            id: format!("v{i:x}"),
            name: format!("V{i:X}"),
            bit_width: 8,
            writable: true,
            group: Some("general".into()),
        });
    }
    for (id, name, bits, group) in [
        ("i", "I", 16, "index"),
        ("pc", "PC", 16, "control"),
        ("sp", "SP", 8, "control"),
        ("dt", "DT", 8, "timer"),
        ("st", "ST", 8, "timer"),
    ] {
        regs.push(RegisterDescriptor {
            id: id.into(),
            name: name.into(),
            bit_width: bits,
            writable: true,
            group: Some(group.into()),
        });
    }
    regs
}

fn memory_space() -> AddressSpaceDescriptor {
    AddressSpaceDescriptor {
        id: "ram".into(),
        name: "CHIP-8 RAM".into(),
        address_bits: 12,
        size: 4096,
        readable: true,
        writable: true,
        side_effect_free_inspection: true,
    }
}

fn input_devices() -> Vec<InputDeviceDescriptor> {
    vec![InputDeviceDescriptor {
        id: "keypad".into(),
        name: "CHIP-8 16-key keypad".into(),
        controls: (0..16)
            .map(|k| InputControlDescriptor {
                id: format!("key-{k:x}"),
                name: format!("{k:X}"),
                kind: "key".into(),
            })
            .collect(),
    }]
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
            note: None,
        },
        CapabilityDescriptor {
            kind: CapabilityKind::Breakpoints,
            availability: CapabilityAvailability::Available,
            note: Some("instruction-boundary PC breakpoints".into()),
        },
        CapabilityDescriptor {
            kind: CapabilityKind::Watchpoints,
            availability: CapabilityAvailability::Available,
            note: Some("side-effect-free memory range watchpoints".into()),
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
            kind: CapabilityKind::Framebuffer,
            availability: CapabilityAvailability::Available,
            note: Some("64x32 monochrome, row-major, bit 7 = leftmost pixel".into()),
        },
        CapabilityDescriptor {
            kind: CapabilityKind::Input,
            availability: CapabilityAvailability::Available,
            note: None,
        },
        CapabilityDescriptor {
            kind: CapabilityKind::Snapshots,
            availability: CapabilityAvailability::Available,
            note: Some("JSON snapshot format version 1".into()),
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
            step_units: vec![StepUnit::Instruction, StepUnit::VirtualCycles, StepUnit::Frames],
            deterministic: true,
            supports_halt: true,
            cycle_semantics: "1 virtual cycle per instruction; timers tick after 500 instruction slots".into(),
            frame_semantics: Some("500 instruction slots, then one 60 Hz timer tick; halted slots still advance timers".into()),
        }),
        memory_spaces: vec![memory_space()],
        registers: register_descriptors(),
        display: Some(DisplayDescriptor {
            width: 64,
            height: 32,
            format: PixelFormat::Mono1,
            supports_dirty_regions: false,
        }),
        input_devices: input_devices(),
        snapshot: Some(SnapshotCapabilities {
            format_version: 1,
            supports_incremental: false,
        }),
    }
}

pub struct Chip8Architecture;

impl ArchitectureAdapter for Chip8Architecture {
    fn descriptor(&self) -> ArchitectureDescriptor {
        ArchitectureDescriptor {
            id: ArchitectureId::new(ARCHITECTURE_ID),
            name: "CHIP-8".into(),
            address_bits: 12,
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
        while offset + 2 <= bytes.len() {
            let op = u16::from(bytes[offset]) << 8 | u16::from(bytes[offset + 1]);
            let (text, target) = decode(op);
            out.push(DisassembledInstruction {
                address: address + offset as u64,
                bytes: bytes[offset..offset + 2].to_vec(),
                text,
                target,
                source: None,
            });
            offset += 2;
        }
        if offset < bytes.len() {
            out.push(DisassembledInstruction {
                address: address + offset as u64,
                bytes: vec![bytes[offset]],
                text: format!(".db 0x{:02x}", bytes[offset]),
                target: None,
                source: None,
            });
        }
        Ok(out)
    }

    fn instruction_length(&self, bytes: &[u8]) -> Option<usize> {
        (bytes.len() >= 2).then_some(2)
    }
}

fn decode(op: u16) -> (String, Option<u64>) {
    let x = (op >> 8) & 0xF;
    let y = (op >> 4) & 0xF;
    let n = op & 0xF;
    let nn = op & 0xFF;
    let nnn = op & 0xFFF;
    let (text, target) = match op & 0xF000 {
        0x0000 => match op {
            0x00E0 => ("CLS".into(), None),
            0x00EE => ("RET".into(), None),
            _ => (format!("SYS 0x{nnn:03x}"), None),
        },
        0x1000 => (format!("JP 0x{nnn:03x}"), Some(nnn as u64)),
        0x2000 => (format!("CALL 0x{nnn:03x}"), Some(nnn as u64)),
        0x3000 => (format!("SE V{x:X}, 0x{nn:02x}"), None),
        0x4000 => (format!("SNE V{x:X}, 0x{nn:02x}"), None),
        0x5000 => (format!("SE V{x:X}, V{y:X}"), None),
        0x6000 => (format!("LD V{x:X}, 0x{nn:02x}"), None),
        0x7000 => (format!("ADD V{x:X}, 0x{nn:02x}"), None),
        0x8000 => {
            let name = match n {
                0x0 => "LD",
                0x1 => "OR",
                0x2 => "AND",
                0x3 => "XOR",
                0x4 => "ADD",
                0x5 => "SUB",
                0x6 => "SHR",
                0x7 => "SUBN",
                0xE => "SHL",
                _ => "__invalid",
            };
            if name == "__invalid" {
                (format!("DW 0x{op:04x}"), None)
            } else {
                (format!("{name} V{x:X}, V{y:X}"), None)
            }
        }
        0x9000 => (format!("SNE V{x:X}, V{y:X}"), None),
        0xA000 => (format!("LD I, 0x{nnn:03x}"), None),
        0xB000 => (format!("JP V0, 0x{nnn:03x}"), Some(nnn as u64)),
        0xC000 => (format!("RND V{x:X}, 0x{nn:02x}"), None),
        0xD000 => (format!("DRW V{x:X}, V{y:X}, {n}"), None),
        0xE000 => match nn {
            0x9E => (format!("SKP V{x:X}"), None),
            0xA1 => (format!("SKNP V{x:X}"), None),
            _ => (format!("DW 0x{op:04x}"), None),
        },
        0xF000 => match nn {
            0x07 => (format!("LD V{x:X}, DT"), None),
            0x0A => (format!("LD V{x:X}, K"), None),
            0x15 => (format!("LD DT, V{x:X}"), None),
            0x18 => (format!("LD ST, V{x:X}"), None),
            0x1E => (format!("ADD I, V{x:X}"), None),
            0x29 => (format!("LD F, V{x:X}"), None),
            0x33 => (format!("LD B, V{x:X}"), None),
            0x55 => (format!("LD [I], V{x:X}"), None),
            0x65 => (format!("LD V{x:X}, [I]"), None),
            _ => (format!("DW 0x{op:04x}"), None),
        },
        _ => (format!("DW 0x{op:04x}"), None),
    };
    (text, target)
}

pub struct Chip8Adapter;

impl PlatformAdapter for Chip8Adapter {
    fn descriptor(&self) -> AdapterDescriptor {
        let backend_id = BackendId::new(BACKEND_ID);
        AdapterDescriptor {
            backend: BackendDescriptor {
                id: backend_id.clone(),
                name: "OpenChip-8".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                platforms: vec![PlatformId::new(PLATFORM_ID)],
                architectures: vec![ArchitectureId::new(ARCHITECTURE_ID)],
            },
            platforms: vec![PlatformDescriptor {
                id: PlatformId::new(PLATFORM_ID),
                name: "CHIP-8".into(),
                machine_configs: vec![MachineConfigDescriptor {
                    id: MachineConfigId::new(MACHINE_CONFIG_ID),
                    platform: PlatformId::new(PLATFORM_ID),
                    name: "Standard CHIP-8".into(),
                    architectures: vec![ArchitectureId::new(ARCHITECTURE_ID)],
                    backends: vec![backend_id],
                    toolchains: vec![ToolchainId::new("chip8-asm")],
                }],
                toolchains: vec![ToolchainId::new("chip8-asm")],
            }],
        }
    }

    fn create_session(
        &self,
        request: &BackendCreateRequest,
    ) -> Result<Box<dyn BackendSession>, SessionError> {
        validate_request(request)?;
        Ok(Box::new(Chip8Session::new(&request.program)?))
    }
}

fn validate_request(request: &BackendCreateRequest) -> Result<(), SessionError> {
    if request.platform.as_str() != PLATFORM_ID
        || request.machine_config.as_str() != MACHINE_CONFIG_ID
        || request.architecture.as_str() != ARCHITECTURE_ID
        || request.backend.as_str() != BACKEND_ID
    {
        return Err(SessionError::InvalidRequest {
            message: format!(
                "OpenChip-8 does not support {}/{}/{}/{}",
                request.platform, request.machine_config, request.architecture, request.backend
            ),
        });
    }
    Ok(())
}

pub struct Chip8Session {
    cpu: Cpu,
    initial_program: Vec<u8>,
    entry: u16,
    instructions_per_frame: u64,
    instructions_in_frame: u64,
    instruction_count: u64,
    cycle_count: u64,
    frame_count: u64,
    frame_revision: u64,
    last_screen: [bool; 64 * 32],
}

impl Chip8Session {
    pub fn new(program: &ProgramImage) -> Result<Self, SessionError> {
        if program.bytes.len() > 4096 - 0x200 {
            return Err(SessionError::InvalidRequest {
                message: format!(
                    "CHIP-8 program is {} bytes, max {}",
                    program.bytes.len(),
                    4096 - 0x200
                ),
            });
        }
        let entry = program.entry.unwrap_or(0x200) as u16;
        if !(0x200..=0xFFF).contains(&entry) {
            return Err(SessionError::InvalidRequest {
                message: "CHIP-8 entry must be within 0x200..=0xFFF".into(),
            });
        }
        let mut session = Self {
            cpu: Cpu::new(),
            initial_program: program.bytes.clone(),
            entry,
            instructions_per_frame: INSTRUCTIONS_PER_FRAME,
            instructions_in_frame: 0,
            instruction_count: 0,
            cycle_count: 0,
            frame_count: 0,
            frame_revision: 0,
            last_screen: [false; 64 * 32],
        };
        session.reset_machine();
        Ok(session)
    }

    fn reset_machine(&mut self) {
        self.cpu = Cpu::new();
        self.cpu.load_rom(&self.initial_program);
        self.cpu.pc = self.entry;
        self.instructions_in_frame = 0;
        self.instruction_count = 0;
        self.cycle_count = 0;
        self.frame_count = 0;
        self.frame_revision += 1;
        self.last_screen = [false; 64 * 32];
    }

    fn position(&self) -> ExecutionPosition {
        ExecutionPosition {
            instructions: self.instruction_count,
            virtual_cycles: self.cycle_count,
            frames: self.frame_count,
        }
    }

    fn delta(&self, instructions: u64, cycles: u64, frames: u64) -> ExecutionDelta {
        ExecutionDelta {
            position: self.position(),
            instructions,
            cycles,
            frames,
            halted: self.cpu.halted,
        }
    }

    fn frame_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![0u8; 64 * 32 / 8];
        for (idx, &lit) in self.cpu.screen.iter().enumerate() {
            if lit {
                bytes[idx / 8] |= 0x80 >> (idx % 8);
            }
        }
        bytes
    }

    fn make_frame(&self) -> FrameBuffer {
        FrameBuffer {
            metadata: FrameMetadata {
                width: 64,
                height: 32,
                format: PixelFormat::Mono1,
                revision: self.frame_revision,
                seq: self.frame_revision,
            },
            pixels: Arc::from(self.frame_bytes()),
        }
    }

    fn step_one_internal(&mut self) -> (u64, u64, u64) {
        if self.cpu.halted {
            return (0, 0, 0);
        }
        let old_frame = self.frame_count;
        self.cpu.step();
        self.instruction_count += 1;
        self.cycle_count += 1;
        self.instructions_in_frame += 1;
        if self.instructions_in_frame >= self.instructions_per_frame {
            self.cpu.tick_timers();
            self.instructions_in_frame = 0;
            self.frame_count += 1;
        }
        (1, 1, self.frame_count - old_frame)
    }

    fn advance_halted_cycles(&mut self, mut cycles: u64) -> u64 {
        let start_frames = self.frame_count;
        while cycles > 0 {
            let slots_into_frame = self.instructions_in_frame.max(1);
            let room = self
                .instructions_per_frame
                .saturating_sub(slots_into_frame)
                .saturating_add(1);
            let take = cycles.min(room.max(1));
            self.cycle_count += take;
            self.instructions_in_frame += take;
            cycles -= take;
            if self.instructions_in_frame >= self.instructions_per_frame {
                self.cpu.tick_timers();
                self.instructions_in_frame = 0;
                self.frame_count += 1;
            }
        }
        self.frame_count - start_frames
    }
}

impl ExecutionControl for Chip8Session {
    fn step_instruction(&mut self) -> Result<ExecutionDelta, SessionError> {
        let (i, c, f) = self.step_one_internal();
        Ok(self.delta(i, c, f))
    }

    fn step_cycles(&mut self, cycles: u64) -> Result<ExecutionDelta, SessionError> {
        let start_inst = self.instruction_count;
        let start_cycles = self.cycle_count;
        let start_frames = self.frame_count;
        let mut remaining = cycles;
        while remaining > 0 {
            if self.cpu.halted {
                let f = self.advance_halted_cycles(remaining);
                let _ = f;
                break;
            }
            let (i, c, _f) = self.step_one_internal();
            if i == 0 && c == 0 {
                break;
            }
            remaining = remaining.saturating_sub(c.max(1));
        }
        Ok(self.delta(
            self.instruction_count - start_inst,
            self.cycle_count - start_cycles,
            self.frame_count - start_frames,
        ))
    }

    fn step_frames(&mut self, frames: u64) -> Result<ExecutionDelta, SessionError> {
        let start_inst = self.instruction_count;
        let start_cycles = self.cycle_count;
        let start_frames = self.frame_count;
        for _ in 0..frames {
            for _ in 0..self.instructions_per_frame {
                if self.cpu.halted {
                    self.cycle_count += 1;
                    self.instructions_in_frame += 1;
                } else {
                    self.cpu.step();
                    self.instruction_count += 1;
                    self.cycle_count += 1;
                    self.instructions_in_frame += 1;
                }
            }
            self.cpu.tick_timers();
            self.instructions_in_frame = 0;
            self.frame_count += 1;
        }
        Ok(self.delta(
            self.instruction_count - start_inst,
            self.cycle_count - start_cycles,
            self.frame_count - start_frames,
        ))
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
            let delta = self.position();
            let exhausted = budget
                .max_instructions
                .map(|m| delta.instructions - start.instructions >= m)
                .unwrap_or(false)
                || budget
                    .max_cycles
                    .map(|m| delta.virtual_cycles - start.virtual_cycles >= m)
                    .unwrap_or(false)
                || budget
                    .max_frames
                    .map(|m| delta.frames - start.frames >= m)
                    .unwrap_or(false);
            if exhausted {
                break StopReason::BudgetExhausted;
            }
            if self.cpu.halted {
                break StopReason::Halted;
            }
            self.step_one_internal();
        };
        let now = self.position();
        Ok(RunResult {
            reason,
            delta: ExecutionDelta {
                position: now.clone(),
                instructions: now.instructions - start.instructions,
                cycles: now.virtual_cycles - start.virtual_cycles,
                frames: now.frames - start.frames,
                halted: self.cpu.halted,
            },
            pc: self.cpu.pc as u64,
        })
    }

    fn state(&self) -> ExecutionState {
        ExecutionState {
            position: self.position(),
            halted: self.cpu.halted,
        }
    }

    fn reset(&mut self) -> Result<(), SessionError> {
        self.reset_machine();
        Ok(())
    }
}

impl CpuInspection for Chip8Session {
    fn cpu_state(&self) -> Result<CpuStateView, SessionError> {
        let mut registers = Vec::with_capacity(21);
        for (i, value) in self.cpu.v.iter().enumerate() {
            registers.push(RegisterValue {
                id: format!("v{i:x}"),
                name: format!("V{i:X}"),
                value: u64::from(*value),
                bit_width: 8,
                writable: true,
            });
        }
        for (id, name, value, bits) in [
            ("i", "I", u64::from(self.cpu.i), 16),
            ("pc", "PC", u64::from(self.cpu.pc), 16),
            ("sp", "SP", self.cpu.sp as u64, 8),
            ("dt", "DT", u64::from(self.cpu.delay), 8),
            ("st", "ST", u64::from(self.cpu.sound), 8),
        ] {
            registers.push(RegisterValue {
                id: id.into(),
                name: name.into(),
                value,
                bit_width: bits,
                writable: true,
            });
        }
        Ok(CpuStateView {
            architecture: ArchitectureId::new(ARCHITECTURE_ID),
            pc: u64::from(self.cpu.pc),
            halted: self.cpu.halted,
            registers,
            revision: self.frame_revision,
        })
    }

    fn pc(&self) -> Result<u64, SessionError> {
        Ok(u64::from(self.cpu.pc))
    }

    fn write_register(&mut self, id: &str, value: u64) -> Result<(), SessionError> {
        let key = id.to_ascii_lowercase();
        if let Some(hex) = key.strip_prefix('v') {
            if hex.len() == 1 {
                if let Ok(idx) = usize::from_str_radix(hex, 16) {
                    if idx < 16 {
                        if value > 0xFF {
                            return Err(SessionError::InvalidRequest {
                                message: format!("register {id} value out of 8-bit range"),
                            });
                        }
                        self.cpu.v[idx] = value as u8;
                        return Ok(());
                    }
                }
            }
            return Err(SessionError::UnknownRegister { id: id.into() });
        }
        match key.as_str() {
            "i" if value <= 0xFFF => self.cpu.i = value as u16,
            "pc" if value <= 0xFFF => self.cpu.pc = value as u16,
            "sp" if value < 16 => self.cpu.sp = value as usize,
            "dt" if value <= 0xFF => self.cpu.delay = value as u8,
            "st" if value <= 0xFF => self.cpu.sound = value as u8,
            "i" | "pc" | "sp" | "dt" | "st" => {
                return Err(SessionError::InvalidRequest {
                    message: format!("register {id} value {value} out of range"),
                })
            }
            _ => return Err(SessionError::UnknownRegister { id: id.into() }),
        }
        Ok(())
    }
}

impl MemoryAccess for Chip8Session {
    fn memory_spaces(&self) -> Vec<AddressSpaceDescriptor> {
        vec![memory_space()]
    }

    fn read_memory(
        &self,
        space: &str,
        address: u64,
        length: usize,
    ) -> Result<Vec<u8>, SessionError> {
        if space != "ram" {
            return Err(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length,
            });
        }
        let start = address as usize;
        let end = start
            .checked_add(length)
            .ok_or(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length,
            })?;
        if end > 4096 {
            return Err(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length,
            });
        }
        Ok(self.cpu.memory[start..end].to_vec())
    }

    fn write_memory(
        &mut self,
        space: &str,
        address: u64,
        bytes: &[u8],
    ) -> Result<(), SessionError> {
        if space != "ram" {
            return Err(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length: bytes.len(),
            });
        }
        let start = address as usize;
        let end = start
            .checked_add(bytes.len())
            .ok_or(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length: bytes.len(),
            })?;
        if end > 4096 {
            return Err(SessionError::UnmappedMemory {
                space: space.into(),
                address,
                length: bytes.len(),
            });
        }
        self.cpu.memory[start..end].copy_from_slice(bytes);
        Ok(())
    }
}

impl DisplayControl for Chip8Session {
    fn framebuffer(&self) -> Option<FrameBuffer> {
        Some(self.make_frame())
    }

    fn take_framebuffer_update(&mut self) -> Option<FrameBuffer> {
        if self.cpu.screen == self.last_screen {
            return None;
        }
        self.last_screen = self.cpu.screen;
        self.frame_revision += 1;
        Some(self.make_frame())
    }
}

impl InputControl for Chip8Session {
    fn input_event(&mut self, event: &InputEvent) -> Result<(), SessionError> {
        if event.device_id != "keypad" {
            return Err(SessionError::InvalidRequest {
                message: format!("CHIP-8 has no input device '{}'", event.device_id),
            });
        }
        let control = event
            .control_id
            .strip_prefix("key-")
            .unwrap_or(&event.control_id);
        if control.len() != 1 {
            return Err(SessionError::InvalidRequest {
                message: format!("unknown CHIP-8 key '{}'", event.control_id),
            });
        }
        let idx = control.chars().next().and_then(|c| c.to_digit(16)).ok_or(
            SessionError::InvalidRequest {
                message: format!("unknown CHIP-8 key '{}'", event.control_id),
            },
        )? as usize;
        self.cpu.keys[idx] = event.value;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct QuirksData {
    shift_reset_vf: bool,
    shift_v_x_only: bool,
    vf_reset_on_logic: bool,
    load_store_increment: bool,
    jump_with_offset: bool,
    wrap_clip: bool,
}

#[derive(Serialize, Deserialize)]
struct SnapshotData {
    version: u32,
    memory: Vec<u8>,
    v: Vec<u8>,
    i: u16,
    pc: u16,
    stack: Vec<u16>,
    sp: usize,
    delay: u8,
    sound: u8,
    screen: Vec<bool>,
    keys: Vec<bool>,
    quirks: QuirksData,
    halted: bool,
    initial_program: Vec<u8>,
    entry: u16,
    instructions_per_frame: u64,
    instructions_in_frame: u64,
    instruction_count: u64,
    cycle_count: u64,
    frame_count: u64,
    frame_revision: u64,
    last_screen: Vec<bool>,
}

impl SnapshotControl for Chip8Session {
    fn snapshot(&self) -> Result<Vec<u8>, SessionError> {
        let data = SnapshotData {
            version: 1,
            memory: self.cpu.memory.to_vec(),
            v: self.cpu.v.to_vec(),
            i: self.cpu.i,
            pc: self.cpu.pc,
            stack: self.cpu.stack.to_vec(),
            sp: self.cpu.sp,
            delay: self.cpu.delay,
            sound: self.cpu.sound,
            screen: self.cpu.screen.to_vec(),
            keys: self.cpu.keys.to_vec(),
            quirks: QuirksData {
                shift_reset_vf: self.cpu.quirks.shift_reset_vf,
                shift_v_x_only: self.cpu.quirks.shift_v_x_only,
                vf_reset_on_logic: self.cpu.quirks.vf_reset_on_logic,
                load_store_increment: self.cpu.quirks.load_store_increment,
                jump_with_offset: self.cpu.quirks.jump_with_offset,
                wrap_clip: self.cpu.quirks.wrap_clip,
            },
            halted: self.cpu.halted,
            initial_program: self.initial_program.clone(),
            entry: self.entry,
            instructions_per_frame: self.instructions_per_frame,
            instructions_in_frame: self.instructions_in_frame,
            instruction_count: self.instruction_count,
            cycle_count: self.cycle_count,
            frame_count: self.frame_count,
            frame_revision: self.frame_revision,
            last_screen: self.last_screen.to_vec(),
        };
        serde_json::to_vec(&data).map_err(|e| SessionError::Backend {
            message: e.to_string(),
        })
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), SessionError> {
        let data: SnapshotData =
            serde_json::from_slice(bytes).map_err(|_| SessionError::InvalidRequest {
                message: "invalid CHIP-8 snapshot".into(),
            })?;
        if data.version != 1
            || data.memory.len() != 4096
            || data.v.len() != 16
            || data.stack.len() != 16
            || data.sp >= 16
            || data.screen.len() != 64 * 32
            || data.keys.len() != 16
            || data.last_screen.len() != 64 * 32
            || data.instructions_per_frame == 0
            || data.initial_program.len() > 4096 - 0x200
            || data.entry > 0xFFF
        {
            return Err(SessionError::InvalidRequest {
                message: "invalid CHIP-8 snapshot".into(),
            });
        }
        // Build all state first so a parse/validation failure cannot mutate
        // the live session.
        let mut cpu = Cpu::new();
        cpu.memory.copy_from_slice(&data.memory);
        cpu.v.copy_from_slice(&data.v);
        cpu.i = data.i;
        cpu.pc = data.pc;
        cpu.stack.copy_from_slice(&data.stack);
        cpu.sp = data.sp;
        cpu.delay = data.delay;
        cpu.sound = data.sound;
        cpu.screen.copy_from_slice(&data.screen);
        cpu.keys.copy_from_slice(&data.keys);
        cpu.quirks.shift_reset_vf = data.quirks.shift_reset_vf;
        cpu.quirks.shift_v_x_only = data.quirks.shift_v_x_only;
        cpu.quirks.vf_reset_on_logic = data.quirks.vf_reset_on_logic;
        cpu.quirks.load_store_increment = data.quirks.load_store_increment;
        cpu.quirks.jump_with_offset = data.quirks.jump_with_offset;
        cpu.quirks.wrap_clip = data.quirks.wrap_clip;
        cpu.halted = data.halted;

        self.cpu = cpu;
        self.initial_program = data.initial_program;
        self.entry = data.entry;
        self.instructions_per_frame = data.instructions_per_frame;
        self.instructions_in_frame = data.instructions_in_frame;
        self.instruction_count = data.instruction_count;
        self.cycle_count = data.cycle_count;
        self.frame_count = data.frame_count;
        self.frame_revision = data.frame_revision;
        self.last_screen.copy_from_slice(&data.last_screen);
        Ok(())
    }
}

impl BackendSession for Chip8Session {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            id: BackendId::new(BACKEND_ID),
            name: "OpenChip-8".into(),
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
    fn display(&mut self) -> Option<&mut dyn DisplayControl> {
        Some(self)
    }
    fn input(&mut self) -> Option<&mut dyn InputControl> {
        Some(self)
    }
    fn snapshot(&mut self) -> Option<&mut dyn SnapshotControl> {
        Some(self)
    }
}
