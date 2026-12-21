use super::{
    spectrum_catalog, spectrum_memory_space, BACKEND_ID, SPECTRUM_PLATFORM_ID, Z80_ARCHITECTURE_ID,
};
use i8080_cli::spectrum::{render_frame, SpectrumMachine, FRAME_H, FRAME_W, SP48_ROM};
use i8080_core::{Bus, SP_FRAME_TSTATES};
use retro_api::*;
use retro_platform::*;
use std::sync::Arc;

/// ZX Spectrum 48K keyboard matrix position (half-row, bit) matching
/// Qwen8080's SpectrumBus key map.
fn key_pos(name: &str) -> Option<(u8, u8)> {
    let n = name.to_ascii_lowercase();
    let (row, bit) = match n.as_str() {
        "caps" | "caps shift" | "shift" => (0, 0),
        "z" => (0, 1),
        "x" => (0, 2),
        "c" => (0, 3),
        "v" => (0, 4),
        "a" => (1, 0),
        "s" => (1, 1),
        "d" => (1, 2),
        "f" => (1, 3),
        "g" => (1, 4),
        "q" => (2, 0),
        "w" => (2, 1),
        "e" => (2, 2),
        "r" => (2, 3),
        "t" => (2, 4),
        "1" => (3, 0),
        "2" => (3, 1),
        "3" => (3, 2),
        "4" => (3, 3),
        "5" => (3, 4),
        "0" => (4, 0),
        "9" => (4, 1),
        "8" => (4, 2),
        "7" => (4, 3),
        "6" => (4, 4),
        "p" => (5, 0),
        "o" => (5, 1),
        "i" => (5, 2),
        "u" => (5, 3),
        "y" => (5, 4),
        "enter" => (6, 0),
        "l" => (6, 1),
        "k" => (6, 2),
        "j" => (6, 3),
        "h" => (6, 4),
        "space" | " " => (7, 0),
        "symbol" | "symbol shift" | "sym shift" => (7, 1),
        "m" => (7, 2),
        "n" => (7, 3),
        "b" => (7, 4),
        _ => return None,
    };
    Some((row, bit))
}

pub struct SpectrumSession {
    machine: SpectrumMachine,
    initial_program: Vec<u8>,
    origin: u16,
    instructions: u64,
    cycles: u64,
    frame_count: u64,
    last_frame: Vec<u8>,
    last_rendered_frame: u64,
    frame_revision: u64,
}

fn build_spectrum(program: &[u8], origin: u16) -> Result<SpectrumMachine, SessionError> {
    if origin < 0x4000 || origin as usize + program.len() > 0x10000 || program.is_empty() {
        return Err(SessionError::InvalidRequest {
            message: format!(
                "ZX Spectrum program at 0x{origin:04x} ({} bytes) must fit in RAM 0x4000-0xFFFF",
                program.len()
            ),
        });
    }
    let mut machine = SpectrumMachine::new(SP48_ROM);
    for (i, &b) in program.iter().enumerate() {
        machine.bus.write(origin + i as u16, b);
    }
    machine.cpu.set_pc(origin);
    machine.cpu.set_sp(0xFFFF);
    Ok(machine)
}

impl SpectrumSession {
    pub fn new(program: &ProgramImage) -> Result<Self, SessionError> {
        let origin_u64 = program.entry.unwrap_or(0x8000);
        if origin_u64 > 0xFFFF {
            return Err(SessionError::InvalidRequest {
                message: "program entry must fit in 16 bits".into(),
            });
        }
        let origin = origin_u64 as u16;
        let machine = build_spectrum(&program.bytes, origin)?;
        let last_frame = render_frame(&machine.bus, 0);
        Ok(Self {
            machine,
            initial_program: program.bytes.clone(),
            origin,
            instructions: 0,
            cycles: 0,
            frame_count: 0,
            last_frame,
            last_rendered_frame: 0,
            frame_revision: 0,
        })
    }

    fn position(&self) -> ExecutionPosition {
        ExecutionPosition {
            instructions: self.instructions,
            virtual_cycles: self.cycles,
            frames: self.frame_count,
        }
    }

    fn is_halted(&self) -> bool {
        self.machine.cpu.halted()
    }

    fn current_delta(&self, instructions: u64, cycles: u64, frames: u64) -> ExecutionDelta {
        ExecutionDelta {
            position: self.position(),
            instructions,
            cycles,
            frames,
            halted: self.is_halted(),
        }
    }

    fn sync_counters(&mut self) {
        self.instructions = self.machine.cpu.instructions();
        self.cycles = self.machine.cpu.cycles();
        // Instruction steps never called `frame`, so the session frame count
        // stayed at 0 and the background clock never hit its frame budget.
        self.frame_count = self.cycles / SP_FRAME_TSTATES;
    }

    fn make_frame(&self, pixels: Vec<u8>, revision: u64) -> FrameBuffer {
        FrameBuffer {
            metadata: FrameMetadata {
                width: FRAME_W,
                height: FRAME_H,
                format: PixelFormat::Rgb8,
                revision,
                seq: revision,
            },
            pixels: Arc::from(pixels),
        }
    }
}

impl ExecutionControl for SpectrumSession {
    fn step_instruction(&mut self) -> Result<ExecutionDelta, SessionError> {
        if self.is_halted() {
            return Ok(self.current_delta(0, 0, 0));
        }
        let before_i = self.instructions;
        let before_c = self.cycles;
        let before_f = self.frame_count;
        self.machine.cpu.step(&mut self.machine.bus);
        self.machine.bus.note_cycles(self.machine.cpu.cycles());
        self.sync_counters();
        let di = self.instructions.saturating_sub(before_i);
        let dc = self.cycles.saturating_sub(before_c);
        let df = self.frame_count.saturating_sub(before_f);
        Ok(self.current_delta(di, dc, df))
    }

    fn step_cycles(&mut self, cycles: u64) -> Result<ExecutionDelta, SessionError> {
        let start = self.position();
        // HALT waits for the frame interrupt. Burning the requested T-states
        // through the same path as `frame` lets that interrupt land; returning
        // a zero delta left the CPU halted forever.
        if self.is_halted() && cycles > 0 {
            self.machine.run_budget(cycles);
            self.sync_counters();
            let advanced = self.cycles.saturating_sub(start.virtual_cycles);
            let frames = self.frame_count.saturating_sub(start.frames);
            let now = self.position();
            return Ok(ExecutionDelta {
                position: now,
                instructions: self.instructions.saturating_sub(start.instructions),
                cycles: advanced,
                frames,
                halted: self.is_halted(),
            });
        }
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
        let now = self.position();
        Ok(ExecutionDelta {
            position: now.clone(),
            instructions: now.instructions - start.instructions,
            cycles: now.virtual_cycles - start.virtual_cycles,
            frames: now.frames.saturating_sub(start.frames),
            halted: self.is_halted(),
        })
    }

    fn step_frames(&mut self, frames: u64) -> Result<ExecutionDelta, SessionError> {
        let start = self.position();
        let mut done = 0u64;
        for _ in 0..frames {
            // A halted Z80 still has to reach the frame interrupt. `frame`
            // services that interrupt; skipping it froze the machine on HALT.
            self.machine.frame();
            done += 1;
        }
        self.sync_counters();
        let now = self.position();
        Ok(ExecutionDelta {
            position: now.clone(),
            instructions: now.instructions - start.instructions,
            cycles: now.virtual_cycles - start.virtual_cycles,
            frames: done,
            halted: self.is_halted(),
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
        let machine = build_spectrum(&self.initial_program, self.origin)?;
        let last_frame = render_frame(&machine.bus, 0);
        self.machine = machine;
        self.instructions = 0;
        self.cycles = 0;
        self.frame_count = 0;
        self.last_frame = last_frame;
        self.last_rendered_frame = 0;
        self.frame_revision = 0;
        Ok(())
    }
}

impl CpuInspection for SpectrumSession {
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
            ("i", "I", u64::from(self.machine.cpu.i())),
            ("r", "R", u64::from(self.machine.cpu.r())),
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
            ("ix", "IX", u64::from(st.ix)),
            ("iy", "IY", u64::from(st.iy)),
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
            architecture: ArchitectureId::new(Z80_ARCHITECTURE_ID),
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
        let key = id.to_ascii_lowercase();
        let mut i_val = None;
        let mut r_val = None;
        match key.as_str() {
            "a" | "b" | "c" | "d" | "e" | "h" | "l" | "f" => {
                if value > 0xFF {
                    return Err(SessionError::InvalidRequest {
                        message: format!("register {id} value out of 8-bit range"),
                    });
                }
                let v = value as u8;
                match key.as_str() {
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
            "i" | "r" => {
                if value > 0xFF {
                    return Err(SessionError::InvalidRequest {
                        message: format!("register {id} value out of 8-bit range"),
                    });
                }
                if key == "i" {
                    i_val = Some(value as u8);
                } else {
                    r_val = Some(value as u8);
                }
            }
            "pc" | "sp" | "ix" | "iy" => {
                if value > 0xFFFF {
                    return Err(SessionError::InvalidRequest {
                        message: format!("register {id} value out of 16-bit range"),
                    });
                }
                let v = value as u16;
                match key.as_str() {
                    "pc" => st.pc = v,
                    "sp" => st.sp = v,
                    "ix" => st.ix = v,
                    _ => st.iy = v,
                }
            }
            _ => return Err(SessionError::UnknownRegister { id: id.into() }),
        }
        self.machine.cpu.set_state(&st);
        if let Some(v) = i_val {
            self.machine.cpu.set_i(v);
        }
        if let Some(v) = r_val {
            self.machine.cpu.set_r_reg(v);
        }
        Ok(())
    }
}

impl MemoryAccess for SpectrumSession {
    fn memory_spaces(&self) -> Vec<AddressSpaceDescriptor> {
        vec![spectrum_memory_space()]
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
        let mut out = Vec::with_capacity(length);
        for i in 0..length {
            out.push(
                self.machine
                    .bus
                    .peek((address as u16).wrapping_add(i as u16)),
            );
        }
        Ok(out)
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
        if !bytes.is_empty() && address < 0x4000 {
            return Err(SessionError::ReadOnlyMemory {
                space: space.into(),
                address,
                length: bytes.len(),
            });
        }
        for (i, &b) in bytes.iter().enumerate() {
            self.machine
                .bus
                .write((address as u16).wrapping_add(i as u16), b);
        }
        Ok(())
    }
}

impl DisplayControl for SpectrumSession {
    fn framebuffer(&self) -> Option<FrameBuffer> {
        let pixels = render_frame(&self.machine.bus, self.frame_count);
        Some(self.make_frame(pixels, self.frame_revision))
    }

    fn take_framebuffer_update(&mut self) -> Option<FrameBuffer> {
        // Observation asks after every instruction. Rendering the 352×288
        // picture that often pinned the session thread and froze Run.
        if self.frame_count == self.last_rendered_frame {
            return None;
        }
        let pixels = render_frame(&self.machine.bus, self.frame_count);
        self.last_rendered_frame = self.frame_count;
        if pixels == self.last_frame {
            return None;
        }
        self.last_frame = pixels.clone();
        self.frame_revision += 1;
        Some(self.make_frame(pixels, self.frame_revision))
    }
}

impl InputControl for SpectrumSession {
    fn input_event(&mut self, event: &InputEvent) -> Result<(), SessionError> {
        if event.device_id != "keyboard" {
            return Err(SessionError::InvalidRequest {
                message: format!("ZX Spectrum has no input device '{}'", event.device_id),
            });
        }
        let control = event
            .control_id
            .strip_prefix("key-")
            .unwrap_or(&event.control_id);
        let (row, bit) = key_pos(control).ok_or_else(|| SessionError::InvalidRequest {
            message: format!("unknown ZX Spectrum key '{}'", event.control_id),
        })?;
        self.machine.bus.set_key(row, bit, event.value);
        Ok(())
    }
}

impl BackendSession for SpectrumSession {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            id: BackendId::new(BACKEND_ID),
            name: "Qwen8080".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            platforms: vec![PlatformId::new(SPECTRUM_PLATFORM_ID)],
            architectures: vec![ArchitectureId::new(Z80_ARCHITECTURE_ID)],
        }
    }

    fn capabilities(&self) -> CapabilityCatalog {
        spectrum_catalog()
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
}
