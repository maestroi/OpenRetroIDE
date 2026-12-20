use retro_api::*;
use retro_platform::*;
use retro_platform_qwen8080::{Qwen8080Adapter, Qwen8080Architecture};

fn program(bytes: &[u8]) -> ProgramImage {
    ProgramImage {
        name: "test.com".into(),
        bytes: bytes.to_vec(),
        entry: Some(0x100),
        sha256: Some("abcdef".into()),
    }
}

#[test]
fn adapter_and_session_pass_conformance() {
    let adapter = Qwen8080Adapter;
    retro_conformance::check_adapter_descriptor(&adapter.descriptor()).unwrap();
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("cpm"),
            machine_config: MachineConfigId::new("cpm-2.2"),
            architecture: ArchitectureId::new("i8080"),
            backend: BackendId::new("qwen8080"),
            program: program(&[0x0E, 0x02, 0x1E, 0x41, 0xCD, 0x05, 0x00, 0x76]),
        })
        .unwrap();
    retro_conformance::check_session(session.as_mut(), &BackendId::new("qwen8080")).unwrap();
}

#[test]
fn com_prints_characters_and_halts() {
    let adapter = Qwen8080Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("cpm"),
            machine_config: MachineConfigId::new("cpm-2.2"),
            architecture: ArchitectureId::new("i8080"),
            backend: BackendId::new("qwen8080"),
            program: program(&[0x0E, 0x02, 0x1E, 0x41, 0xCD, 0x05, 0x00, 0x76]),
        })
        .unwrap();
    let mut steps = 0;
    while !session.execution().unwrap().state().halted && steps < 5000 {
        session.execution().unwrap().step_instruction().unwrap();
        steps += 1;
    }
    assert!(session.execution().unwrap().state().halted, "steps={steps}");
    let output = session.terminal().unwrap().take_terminal_output();
    assert_eq!(output, b"A");
    assert_eq!(
        session
            .memory()
            .unwrap()
            .read_memory("ram", 0x100, 2)
            .unwrap(),
        vec![0x0E, 0x02]
    );
    let cpu = session.cpu().unwrap().cpu_state().unwrap();
    assert_eq!(cpu.pc, 0x108);
    assert_eq!(
        cpu.registers.iter().find(|r| r.id == "pc").unwrap().value,
        0x108
    );
    let delta = session.execution().unwrap().step_instruction().unwrap();
    assert!(delta.halted);
    assert_eq!(delta.instructions, 0);
}

#[test]
fn memory_inspection_is_side_effect_free_and_checks_bounds() {
    let adapter = Qwen8080Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("cpm"),
            machine_config: MachineConfigId::new("cpm-2.2"),
            architecture: ArchitectureId::new("i8080"),
            backend: BackendId::new("qwen8080"),
            program: program(&[0x76]),
        })
        .unwrap();
    let before = session.memory().unwrap().read_memory("ram", 0, 4).unwrap();
    let again = session.memory().unwrap().read_memory("ram", 0, 4).unwrap();
    assert_eq!(before, again);
    session
        .memory()
        .unwrap()
        .write_memory("ram", 0x200, &[0xAA, 0xBB])
        .unwrap();
    assert_eq!(
        session
            .memory()
            .unwrap()
            .read_memory("ram", 0x200, 2)
            .unwrap(),
        vec![0xAA, 0xBB]
    );
    assert!(matches!(
        session.memory().unwrap().read_memory("ram", 0xFFFF, 2),
        Err(SessionError::UnmappedMemory { .. })
    ));
    assert!(matches!(
        session
            .memory()
            .unwrap()
            .write_memory("ram", 0xFFFF, &[1, 2]),
        Err(SessionError::UnmappedMemory { .. })
    ));
}

#[test]
fn registers_can_be_inspected_and_written() {
    let adapter = Qwen8080Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("cpm"),
            machine_config: MachineConfigId::new("cpm-2.2"),
            architecture: ArchitectureId::new("i8080"),
            backend: BackendId::new("qwen8080"),
            program: program(&[0x76]),
        })
        .unwrap();
    session.cpu().unwrap().write_register("a", 0x42).unwrap();
    session.cpu().unwrap().write_register("pc", 0x1234).unwrap();
    let cpu = session.cpu().unwrap().cpu_state().unwrap();
    assert_eq!(
        cpu.registers.iter().find(|r| r.id == "a").unwrap().value,
        0x42
    );
    assert_eq!(cpu.pc, 0x1234);
    assert!(matches!(
        session.cpu().unwrap().write_register("a", 0x100),
        Err(SessionError::InvalidRequest { .. })
    ));
}

#[test]
fn architecture_disassembles_common_8080_instructions() {
    let arch = Qwen8080Architecture;
    let ins = arch
        .disassemble(
            &[0x0E, 0x09, 0x11, 0x09, 0x01, 0xCD, 0x05, 0x00, 0x76],
            0x100,
        )
        .unwrap();
    assert_eq!(ins[0].text, "MVI C, 0x09");
    assert_eq!(ins[1].text, "LXI D, 0x0109");
    assert_eq!(ins[2].text, "CALL 0x0005");
    assert_eq!(ins[2].target, Some(5));
    assert_eq!(ins[3].text, "HLT");
    assert_eq!(ins[0].address, 0x100);
    assert_eq!(ins[2].bytes, vec![0xCD, 0x05, 0x00]);
}
