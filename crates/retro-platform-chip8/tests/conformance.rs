use chip8_core::{FONT, FONT_BASE};
use retro_api::*;
use retro_platform::*;
use retro_platform_chip8::{Chip8Adapter, Chip8Architecture};

fn program(bytes: &[u8]) -> ProgramImage {
    ProgramImage {
        name: "test.ch8".into(),
        bytes: bytes.to_vec(),
        entry: None,
        sha256: Some("0123456789abcdef".into()),
    }
}

const FONT_DEMO: [u8; 14] = [
    0x60, 0x05, // LD V0, 5
    0xA3, 0x00, // LD I, 0x300
    0x61, 0x10, // LD V1, 0x10
    0x62, 0x08, // LD V2, 0x08
    0xF0, 0x29, // LD F, V0
    0xD1, 0x25, // DRW V1, V2, 5
    0x12, 0x0C, // JP 0x20C
];

fn font_session() -> Box<dyn BackendSession> {
    Chip8Adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("chip8"),
            machine_config: MachineConfigId::new("chip8-standard"),
            architecture: ArchitectureId::new("chip8"),
            backend: BackendId::new("openchip8"),
            program: program(&FONT_DEMO),
        })
        .unwrap()
}

fn register(session: &mut dyn BackendSession, id: &str) -> u64 {
    session
        .cpu()
        .unwrap()
        .cpu_state()
        .unwrap()
        .registers
        .iter()
        .find(|r| r.id == id)
        .unwrap()
        .value
}

fn pixel(frame: &FrameBuffer, x: usize, y: usize) -> bool {
    let idx = y * 64 + x;
    frame.pixels[idx / 8] & (0x80 >> (idx % 8)) != 0
}

fn assert_digit_five_frame(session: &mut dyn BackendSession) {
    let frame = session.display().unwrap().framebuffer().unwrap();
    let glyph = [0xF0u8, 0x80, 0xF0, 0x10, 0xF0];
    for y in 0..32 {
        for x in 0..64 {
            let expected = if (8..13).contains(&y) && (16..24).contains(&x) {
                glyph[y - 8] & (0x80 >> (x - 16)) != 0
            } else {
                false
            };
            assert_eq!(pixel(&frame, x, y), expected, "pixel ({x}, {y})");
        }
    }
}

#[test]
fn adapter_and_session_pass_conformance() {
    let adapter = Chip8Adapter;
    let desc = adapter.descriptor();
    retro_conformance::check_adapter_descriptor(&desc).unwrap();
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("chip8"),
            machine_config: MachineConfigId::new("chip8-standard"),
            architecture: ArchitectureId::new("chip8"),
            backend: BackendId::new("openchip8"),
            program: program(&[0x60, 0x05, 0x12, 0x02]),
        })
        .unwrap();
    retro_conformance::check_session(session.as_mut(), &BackendId::new("openchip8")).unwrap();
}

#[test]
fn instruction_cycles_frames_and_timers_are_deterministic() {
    let adapter = Chip8Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("chip8"),
            machine_config: MachineConfigId::new("chip8-standard"),
            architecture: ArchitectureId::new("chip8"),
            backend: BackendId::new("openchip8"),
            program: program(&[
                0x60, 0x02, // LD V0, 2
                0xF0, 0x15, // LD DT, V0
                0x61, 0x03, // LD V1, 3
                0xF1, 0x18, // LD ST, V1
                0x12, 0x08, // JP 0x208 (self)
            ]),
        })
        .unwrap();
    let delta = session.execution().unwrap().step_cycles(4).unwrap();
    assert_eq!(delta.position.instructions, 4);
    assert_eq!(delta.position.virtual_cycles, 4);
    assert_eq!(delta.position.frames, 0);
    let cpu = session.cpu().unwrap();
    assert_eq!(
        cpu.cpu_state()
            .unwrap()
            .registers
            .iter()
            .find(|r| r.id == "dt")
            .unwrap()
            .value,
        2
    );
    assert_eq!(
        cpu.cpu_state()
            .unwrap()
            .registers
            .iter()
            .find(|r| r.id == "st")
            .unwrap()
            .value,
        3
    );
    let delta = session.execution().unwrap().step_frames(1).unwrap();
    assert_eq!(delta.frames, 1);
    let cpu = session.cpu().unwrap();
    assert_eq!(
        cpu.cpu_state()
            .unwrap()
            .registers
            .iter()
            .find(|r| r.id == "dt")
            .unwrap()
            .value,
        1
    );
    assert_eq!(
        cpu.cpu_state()
            .unwrap()
            .registers
            .iter()
            .find(|r| r.id == "st")
            .unwrap()
            .value,
        2
    );
    session.execution().unwrap().step_frames(1).unwrap();
    let cpu = session.cpu().unwrap();
    assert_eq!(
        cpu.cpu_state()
            .unwrap()
            .registers
            .iter()
            .find(|r| r.id == "dt")
            .unwrap()
            .value,
        0
    );
    assert_eq!(
        cpu.cpu_state()
            .unwrap()
            .registers
            .iter()
            .find(|r| r.id == "st")
            .unwrap()
            .value,
        1
    );
}

#[test]
fn halted_cpu_still_advances_timers() {
    let adapter = Chip8Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("chip8"),
            machine_config: MachineConfigId::new("chip8-standard"),
            architecture: ArchitectureId::new("chip8"),
            backend: BackendId::new("openchip8"),
            program: program(&[0x60, 0x02, 0xF0, 0x15, 0x00, 0x00]), // delay 2 then halt
        })
        .unwrap();
    session.execution().unwrap().step_instruction().unwrap();
    session.execution().unwrap().step_instruction().unwrap();
    session.execution().unwrap().step_instruction().unwrap();
    let state = session.execution().unwrap().state();
    assert!(state.halted);
    let delta = session.execution().unwrap().step_cycles(500).unwrap();
    assert!(delta.halted);
    assert_eq!(delta.frames, 1);
    let cpu = session.cpu().unwrap();
    let dt = cpu
        .cpu_state()
        .unwrap()
        .registers
        .iter()
        .find(|r| r.id == "dt")
        .unwrap()
        .value;
    assert_eq!(dt, 1);
    session.execution().unwrap().step_frames(1).unwrap();
    let cpu = session.cpu().unwrap();
    let dt = cpu
        .cpu_state()
        .unwrap()
        .registers
        .iter()
        .find(|r| r.id == "dt")
        .unwrap()
        .value;
    assert_eq!(dt, 0);
}

#[test]
fn memory_is_side_effect_free_and_snapshot_restore_is_atomic() {
    let adapter = Chip8Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("chip8"),
            machine_config: MachineConfigId::new("chip8-standard"),
            architecture: ArchitectureId::new("chip8"),
            backend: BackendId::new("openchip8"),
            program: program(&[0x60, 0x05, 0x12, 0x02]),
        })
        .unwrap();
    let a = session
        .memory()
        .unwrap()
        .read_memory("ram", 0x200, 4)
        .unwrap();
    let b = session
        .memory()
        .unwrap()
        .read_memory("ram", 0x200, 4)
        .unwrap();
    assert_eq!(a, b);
    assert_eq!(a, vec![0x60, 0x05, 0x12, 0x02]);
    session
        .memory()
        .unwrap()
        .write_memory("ram", 0x300, &[1, 2, 3])
        .unwrap();
    assert_eq!(
        session
            .memory()
            .unwrap()
            .read_memory("ram", 0x300, 3)
            .unwrap(),
        vec![1, 2, 3]
    );
    assert!(matches!(
        session.memory().unwrap().read_memory("ram", 0x1000, 1),
        Err(SessionError::UnmappedMemory { .. })
    ));
    let snap = session.snapshot().unwrap().snapshot().unwrap();
    session
        .memory()
        .unwrap()
        .write_memory("ram", 0x300, &[9, 9, 9])
        .unwrap();
    assert!(session.snapshot().unwrap().restore(b"not json").is_err());
    assert_eq!(
        session
            .memory()
            .unwrap()
            .read_memory("ram", 0x300, 3)
            .unwrap(),
        vec![9, 9, 9]
    );
    session.snapshot().unwrap().restore(&snap).unwrap();
    assert_eq!(
        session
            .memory()
            .unwrap()
            .read_memory("ram", 0x300, 3)
            .unwrap(),
        vec![1, 2, 3]
    );
}

#[test]
fn framebuffer_and_input_are_available() {
    let adapter = Chip8Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("chip8"),
            machine_config: MachineConfigId::new("chip8-standard"),
            architecture: ArchitectureId::new("chip8"),
            backend: BackendId::new("openchip8"),
            program: program(&[
                0xA2, 0x0C, // LD I, 0x20C
                0x60, 0x00, // LD V0, 0
                0x61, 0x00, // LD V1, 0
                0xD0, 0x11, // DRW V0,V1,1
                0x12, 0x08, // JP 0x208
                0x00, 0x00, 0x80, // sprite byte at 0x20C
            ]),
        })
        .unwrap();
    session.execution().unwrap().step_instruction().unwrap();
    session.execution().unwrap().step_instruction().unwrap();
    session.execution().unwrap().step_instruction().unwrap();
    session.execution().unwrap().step_instruction().unwrap();
    let frame = session
        .display()
        .unwrap()
        .take_framebuffer_update()
        .unwrap();
    assert_eq!(frame.metadata.width, 64);
    assert_eq!(frame.metadata.height, 32);
    assert_eq!(frame.pixels.len(), 256);
    assert_eq!(frame.pixels[0], 0x80);
    let input = session.input().unwrap();
    input
        .input_event(&InputEvent {
            device_id: "keypad".into(),
            control_id: "key-4".into(),
            value: true,
        })
        .unwrap();
    assert_eq!(
        session.cpu().unwrap().cpu_state().unwrap().registers.len(),
        21
    );
}

#[test]
fn fx29_updates_i_register_and_framebuffer_through_debugger() {
    let mut session = font_session();
    for _ in 0..6 {
        session.execution().unwrap().step_instruction().unwrap();
    }
    let expected_i = u64::from(FONT_BASE + 5 * 5);
    assert_eq!(register(session.as_mut(), "i"), expected_i);
    let memory = session
        .memory()
        .unwrap()
        .read_memory("ram", expected_i, 5)
        .unwrap();
    assert_eq!(memory, FONT[25..30].to_vec());
    assert_digit_five_frame(session.as_mut());
    assert!(session
        .display()
        .unwrap()
        .take_framebuffer_update()
        .is_some());

    let snapshot = session.snapshot().unwrap().snapshot().unwrap();
    session.cpu().unwrap().write_register("i", 0x300).unwrap();
    assert_eq!(register(session.as_mut(), "i"), 0x300);
    session.snapshot().unwrap().restore(&snapshot).unwrap();
    assert_eq!(register(session.as_mut(), "i"), expected_i);
    assert_digit_five_frame(session.as_mut());
}

#[test]
fn fx29_points_i_at_every_font_digit_via_debugger() {
    let mut session = Chip8Adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("chip8"),
            machine_config: MachineConfigId::new("chip8-standard"),
            architecture: ArchitectureId::new("chip8"),
            backend: BackendId::new("openchip8"),
            program: program(&[0xF0, 0x29, 0x12, 0x00]),
        })
        .unwrap();
    for digit in 0..16u8 {
        session
            .cpu()
            .unwrap()
            .write_register("v0", u64::from(digit))
            .unwrap();
        session.cpu().unwrap().write_register("pc", 0x200).unwrap();
        session.execution().unwrap().step_instruction().unwrap();
        let idx = u64::from(FONT_BASE) + u64::from(digit) * 5;
        assert_eq!(register(session.as_mut(), "i"), idx, "digit {digit:x}");
        let memory = session
            .memory()
            .unwrap()
            .read_memory("ram", idx, 5)
            .unwrap();
        let start = usize::from(digit) * 5;
        assert_eq!(memory, FONT[start..start + 5].to_vec(), "digit {digit:x}");
    }
}

#[test]
fn fx29_survives_reset_and_matches_batched_execution() {
    let mut stepped = font_session();
    for _ in 0..6 {
        stepped.execution().unwrap().step_instruction().unwrap();
    }
    let expected_i = u64::from(FONT_BASE + 5 * 5);
    assert_eq!(register(stepped.as_mut(), "i"), expected_i);
    assert_digit_five_frame(stepped.as_mut());

    stepped.execution().unwrap().reset().unwrap();
    assert_eq!(register(stepped.as_mut(), "i"), 0);
    assert_eq!(register(stepped.as_mut(), "pc"), 0x200);
    let font_memory = stepped
        .memory()
        .unwrap()
        .read_memory("ram", u64::from(FONT_BASE), FONT.len())
        .unwrap();
    assert_eq!(font_memory, FONT.to_vec());
    let blank = stepped.display().unwrap().framebuffer().unwrap();
    assert!(blank.pixels.iter().all(|&b| b == 0));
    for _ in 0..6 {
        stepped.execution().unwrap().step_instruction().unwrap();
    }
    assert_eq!(register(stepped.as_mut(), "i"), expected_i);
    assert_digit_five_frame(stepped.as_mut());

    let mut batched = font_session();
    let result = batched
        .execution()
        .unwrap()
        .run_batch(
            &ExecutionBudget {
                max_instructions: Some(6),
                max_cycles: None,
                max_frames: None,
            },
            &|| false,
        )
        .unwrap();
    assert_eq!(result.reason, StopReason::BudgetExhausted);
    assert_eq!(register(batched.as_mut(), "i"), expected_i);
    assert_digit_five_frame(batched.as_mut());

    let mut frames = font_session();
    frames.execution().unwrap().step_frames(1).unwrap();
    assert_eq!(register(frames.as_mut(), "i"), expected_i);
    assert_digit_five_frame(frames.as_mut());
}

#[test]
fn v_register_write_rejects_values_above_8_bits() {
    let mut session = font_session();
    let err = session
        .cpu()
        .unwrap()
        .write_register("v0", 256)
        .unwrap_err();
    assert!(
        matches!(err, SessionError::InvalidRequest { .. }),
        "{err:?}"
    );
    let value = session
        .cpu()
        .unwrap()
        .cpu_state()
        .unwrap()
        .registers
        .iter()
        .find(|r| r.id == "v0")
        .unwrap()
        .value;
    assert_eq!(value, 0);
}

#[test]
fn architecture_disassembles_standard_instructions() {
    let arch = Chip8Architecture;
    let instructions = arch
        .disassemble(&[0x00, 0xE0, 0x12, 0x34, 0xD0, 0x15, 0xF0, 0x29], 0x200)
        .unwrap();
    assert_eq!(instructions[0].text, "CLS");
    assert_eq!(instructions[1].text, "JP 0x234");
    assert_eq!(instructions[1].target, Some(0x234));
    assert_eq!(instructions[2].text, "DRW V0, V1, 5");
    assert_eq!(instructions[3].text, "LD F, V0");
}
