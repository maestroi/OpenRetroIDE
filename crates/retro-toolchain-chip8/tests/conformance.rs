use retro_api::*;
use retro_platform::*;
use retro_toolchain_chip8::Chip8Toolchain;

fn input(source: &str) -> BuildInput {
    BuildInput {
        project_name: "chip8-example".into(),
        platform: PlatformId::new("chip8"),
        machine_config: MachineConfigId::new("chip8-standard"),
        architecture: ArchitectureId::new("chip8"),
        backend: BackendId::new("cavechip8"),
        toolchain: ToolchainId::new("chip8-asm"),
        output_name: "build/out.ch8".into(),
        origin: Some(0x200),
        sources: vec![SourceFile {
            path: "src/main.asm".into(),
            content: source.into(),
        }],
    }
}

#[test]
fn passes_conformance_and_emits_source_map_and_diagnostics() {
    let tc = Chip8Toolchain;
    let ok_input = input(
        ".org 0x200\nstart:\n    LD V0, 5\n    JP start\nsprite:\n    .sprite ball, 0xF0, 0x90\n",
    );
    retro_conformance::check_toolchain(&tc, &ok_input).unwrap();
    let out = tc.build(&ok_input, &|| false).unwrap();
    assert_eq!(out.artifact.bytes, vec![0x60, 0x05, 0x12, 0x00, 0xF0, 0x90]);
    let symbols = out.artifact.debug_symbols.unwrap();
    assert_eq!(symbols.symbols.get("START"), Some(&0x200));
    assert_eq!(symbols.symbols.get("SPRITE"), Some(&0x204));
    assert!(symbols
        .source_map
        .iter()
        .any(|e| e.address == 0x200 && e.length == 2 && e.span.start_line == 3));
    assert!(symbols
        .source_map
        .iter()
        .any(|e| e.address == 0x204 && e.length == 2 && e.span.start_line == 6));
}

#[test]
fn assembler_errors_are_structured_diagnostics_with_line_and_column() {
    let tc = Chip8Toolchain;
    let bad = input(".org 0x200\nLD V0, 999\n");
    let out = tc.build(&bad, &|| false).unwrap();
    assert!(out.artifact.bytes.is_empty());
    assert_eq!(out.diagnostics.len(), 1);
    let d = &out.diagnostics[0];
    assert_eq!(d.severity, DiagnosticSeverity::Error);
    let span = d.span.as_ref().unwrap();
    assert_eq!(span.file, "src/main.asm");
    assert_eq!(span.start_line, 2);
    assert_eq!(span.start_column, 8);
}

#[test]
fn cancellation_is_reported() {
    let tc = Chip8Toolchain;
    let err = tc.build(&input("CLS\n"), &|| true).unwrap_err();
    assert!(matches!(err, SessionError::InvalidRequest { .. }));
}
