use retro_api::*;
use retro_platform::*;
use retro_platform_qwen8080::{Qwen8080Adapter, Qwen8080Architecture, Z80Architecture};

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

#[test]
fn cpm_z80_runs_z80_only_program_and_exposes_z80_registers() {
    let adapter = Qwen8080Adapter;
    let bytes = [
        0xDD, 0x21, 0x0D, 0x01, // LD IX,0x010D
        0xDD, 0x5E, 0x00, // LD E,(IX+0)
        0x0E, 0x02, // LD C,2
        0xCD, 0x05, 0x00, // CALL 5 (BDOS)
        0x76, // HALT
        0x5A, // 'Z'
    ];
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("cpm"),
            machine_config: MachineConfigId::new("cpm-2.2"),
            architecture: ArchitectureId::new("z80"),
            backend: BackendId::new("qwen8080"),
            program: program(&bytes),
        })
        .unwrap();
    retro_conformance::check_session(session.as_mut(), &BackendId::new("qwen8080")).unwrap();
    let mut steps = 0;
    while !session.execution().unwrap().state().halted && steps < 100 {
        session.execution().unwrap().step_instruction().unwrap();
        steps += 1;
    }
    assert!(session.execution().unwrap().state().halted, "steps={steps}");
    assert_eq!(session.terminal().unwrap().take_terminal_output(), b"Z");
    let cpu = session.cpu().unwrap().cpu_state().unwrap();
    assert_eq!(cpu.architecture.as_str(), "z80");
    assert!(cpu.registers.iter().any(|r| r.id == "ix"));
    assert_eq!(
        cpu.registers.iter().find(|r| r.id == "ix").unwrap().value,
        0x010D
    );
}

#[test]
fn spectrum_48k_renders_rgb_framebuffer_and_memory() {
    let adapter = Qwen8080Adapter;
    let program = [
        0x3E, 0x07, 0xD3, 0xFE, // LD A,7; OUT (0xFE),A
        0x21, 0x00, 0x40, // LD HL,0x4000
        0x36, 0xFF, // LD (HL),0xFF
        0x3E, 0x47, // LD A,0x47
        0x21, 0x00, 0x58, // LD HL,0x5800
        0x77, 0x18, 0xFE, // LD (HL),A; JR $
    ];
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("zx-spectrum"),
            machine_config: MachineConfigId::new("zx-spectrum-48k"),
            architecture: ArchitectureId::new("z80"),
            backend: BackendId::new("qwen8080"),
            program: ProgramImage {
                name: "border.bin".into(),
                bytes: program.to_vec(),
                entry: Some(0x8000),
                sha256: None,
            },
        })
        .unwrap();
    retro_conformance::check_session(session.as_mut(), &BackendId::new("qwen8080")).unwrap();
    for _ in 0..10 {
        session.execution().unwrap().step_instruction().unwrap();
    }
    let frame = session.display().unwrap().framebuffer().unwrap();
    assert_eq!((frame.metadata.width, frame.metadata.height), (352, 288));
    assert_eq!(frame.metadata.format, PixelFormat::Rgb8);
    assert_eq!(&frame.pixels[0..3], &[215, 215, 215]);
    let first_px = (48 * 352 + 48) * 3;
    assert_eq!(&frame.pixels[first_px..first_px + 3], &[255, 255, 255]);
    assert_eq!(
        session
            .memory()
            .unwrap()
            .read_memory("ram", 0x4000, 1)
            .unwrap(),
        vec![0xFF]
    );
    assert!(matches!(
        session.memory().unwrap().write_memory("ram", 0x3FFF, &[1]),
        Err(SessionError::ReadOnlyMemory { .. })
    ));
}

#[test]
fn spectrum_halt_still_reaches_the_frame_interrupt() {
    let adapter = Qwen8080Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("zx-spectrum"),
            machine_config: MachineConfigId::new("zx-spectrum-48k"),
            architecture: ArchitectureId::new("z80"),
            backend: BackendId::new("qwen8080"),
            program: ProgramImage {
                name: "halt.bin".into(),
                bytes: vec![0xFB, 0x76], // EI; HALT
                entry: Some(0x8000),
                sha256: None,
            },
        })
        .unwrap();
    let mut steps = 0;
    while !session.execution().unwrap().state().halted && steps < 8 {
        session.execution().unwrap().step_instruction().unwrap();
        steps += 1;
    }
    assert!(session.execution().unwrap().state().halted, "steps={steps}");
    let before = session.execution().unwrap().state().position.clone();
    let delta = session.execution().unwrap().step_frames(1).unwrap();
    assert!(delta.frames >= 1, "frame did not advance: {delta:?}");
    assert!(
        delta.cycles > before.virtual_cycles
            || delta.position.virtual_cycles > before.virtual_cycles
    );
    assert!(
        !session.execution().unwrap().state().halted,
        "frame interrupt did not wake the halted CPU"
    );
}

#[test]
fn spectrum_instruction_steps_advance_frames_and_skip_unchanged_redraws() {
    let adapter = Qwen8080Adapter;
    let mut session = adapter
        .create_session(&BackendCreateRequest {
            platform: PlatformId::new("zx-spectrum"),
            machine_config: MachineConfigId::new("zx-spectrum-48k"),
            architecture: ArchitectureId::new("z80"),
            backend: BackendId::new("qwen8080"),
            program: ProgramImage {
                name: "border.bin".into(),
                bytes: vec![0x18, 0xFE], // JR $
                entry: Some(0x8000),
                sha256: None,
            },
        })
        .unwrap();
    let mut steps = 0u32;
    while session.execution().unwrap().state().position.virtual_cycles < 69_888 && steps < 20_000 {
        session.execution().unwrap().step_instruction().unwrap();
        steps += 1;
    }
    let position = session.execution().unwrap().state().position.clone();
    assert!(
        position.frames >= 1,
        "instruction stepping never counted a frame: {position:?} after {steps} steps"
    );

    let display = session.display().unwrap();
    let _ = display.take_framebuffer_update();
    let revision = display.framebuffer().unwrap().metadata.revision;
    let started = std::time::Instant::now();
    for _ in 0..2_000 {
        assert!(
            display.take_framebuffer_update().is_none(),
            "an unchanged Spectrum frame was redrawn"
        );
    }
    assert!(
        started.elapsed() < std::time::Duration::from_millis(250),
        "unchanged Spectrum redraws took {:?}",
        started.elapsed()
    );
    assert_eq!(display.framebuffer().unwrap().metadata.revision, revision);
}

#[test]
fn z80_architecture_disassembles_indexed_instructions() {
    let arch = Z80Architecture;
    let ins = arch
        .disassemble(&[0xDD, 0x21, 0x0D, 0x01, 0xDD, 0x5E, 0x00, 0x76], 0x100)
        .unwrap();
    assert_eq!(ins[0].text, "LD IX, 0x010d");
    assert_eq!(ins[1].text, "LD E, (IX+0)");
    assert_eq!(ins[2].text, "HALT");
    assert_eq!(ins[0].address, 0x100);
    assert_eq!(ins[1].address, 0x104);
    assert_eq!(arch.instruction_length(&[0xDD, 0x5E, 0x00]), Some(3));
    assert_eq!(arch.instruction_length(&[0xDD, 0xCB, 0x02, 0x8E]), Some(4));
}
