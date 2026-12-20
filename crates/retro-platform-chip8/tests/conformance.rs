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
            backend: BackendId::new("cavechip8"),
            program: program(&[0x60, 0x05, 0x12, 0x02]),
        })
        .unwrap();
    retro_conformance::check_session(session.as_mut(), &BackendId::new("cavechip8")).unwrap();
}

#[test]
fn instruction_cycles_frames_and_timers_are_deterministic() {
    let adapter = Chip8Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("chip8"),
            machine_config: MachineConfigId::new("chip8-standard"),
            architecture: ArchitectureId::new("chip8"),
            backend: BackendId::new("cavechip8"),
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
            backend: BackendId::new("cavechip8"),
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
            backend: BackendId::new("cavechip8"),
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
            backend: BackendId::new("cavechip8"),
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
