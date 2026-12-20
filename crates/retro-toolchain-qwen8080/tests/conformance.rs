use retro_api::*;
use retro_platform::*;
use retro_toolchain_qwen8080::Qwen8080Toolchain;

fn input(source: &str) -> BuildInput {
    BuildInput {
        project_name: "hello".into(),
        platform: PlatformId::new("cpm"),
        machine_config: MachineConfigId::new("cpm-2.2"),
        architecture: ArchitectureId::new("i8080"),
        backend: BackendId::new("qwen8080"),
        toolchain: ToolchainId::new("i8080-asm"),
        output_name: "build/hello.com".into(),
        origin: Some(0x100),
        sources: vec![SourceFile {
            path: "src/main.asm".into(),
            content: source.into(),
        }],
    }
}

#[test]
fn passes_conformance_with_symbols_and_source_map() {
    let tc = Qwen8080Toolchain;
    let ok = input(
        "BDOS EQU 5\nORG 0100H\nSTART: MVI C,9\nLXI D,MSG\nCALL BDOS\nHLT\nMSG: DB 'HI$'\nEND\n",
    );
    retro_conformance::check_toolchain(&tc, &ok).unwrap();
    let out = tc.build(&ok, &|| false).unwrap();
    assert_eq!(out.artifact.bytes[0..2], [0x0E, 0x09]);
    assert_eq!(out.artifact.bytes[2..5], [0x11, 0x09, 0x01]);
    assert_eq!(out.artifact.bytes[5..8], [0xCD, 0x05, 0x00]);
    assert_eq!(out.artifact.bytes[8], 0x76);
    let symbols = out.artifact.debug_symbols.unwrap();
    assert_eq!(symbols.symbols.get("START"), Some(&0x100));
    assert_eq!(symbols.symbols.get("MSG"), Some(&0x109));
    assert!(symbols.source_map.iter().any(|e| e.span.start_line == 3));
    assert!(symbols
        .source_map
        .iter()
        .any(|e| e.address == 0x100 && e.length == 2));
}

#[test]
fn diagnostics_have_line_and_column() {
    let tc = Qwen8080Toolchain;
    let out = tc
        .build(&input("ORG 0100H\n\tMVI B, 12G\n"), &|| false)
        .unwrap();
    assert!(out.artifact.bytes.is_empty());
    assert_eq!(out.diagnostics.len(), 1);
    let span = out.diagnostics[0].span.as_ref().unwrap();
    assert_eq!(span.file, "src/main.asm");
    assert_eq!(span.start_line, 2);
    assert!(span.start_column >= 1);
    assert!(out.diagnostics[0]
        .message
        .to_ascii_lowercase()
        .contains("number"));
}

#[test]
fn cancellation_is_reported() {
    let tc = Qwen8080Toolchain;
    let err = tc.build(&input("HLT\n"), &|| true).unwrap_err();
    assert!(matches!(err, SessionError::InvalidRequest { .. }));
}
