use retro_api::*;
use retro_platform::*;
use retro_toolchain_z80::Z80Toolchain;

fn input(platform: &str, source: &str) -> BuildInput {
    BuildInput {
        project_name: "hello-z80".into(),
        platform: PlatformId::new(platform),
        machine_config: MachineConfigId::new(if platform == "cpm" {
            "cpm-2.2"
        } else {
            "zx-spectrum-48k"
        }),
        architecture: ArchitectureId::new("z80"),
        backend: BackendId::new("qwen8080"),
        toolchain: ToolchainId::new("z80-asm"),
        output_name: "build/hello.bin".into(),
        origin: Some(0x100),
        sources: vec![SourceFile {
            path: "src/main.asm".into(),
            content: source.into(),
        }],
    }
}

#[test]
fn z80_toolchain_passes_conformance_for_cpm_and_spectrum() {
    let tc = Z80Toolchain;
    for platform in ["cpm", "zx-spectrum"] {
        let inp = input(
            platform,
            "BDOS EQU 5\nORG 0x100\nSTART: LD IX,MSG\nLD E,(IX+0)\nLD C,2\nCALL BDOS\nHALT\nMSG: DB 'Z'\nEND\n",
        );
        retro_conformance::check_toolchain(&tc, &inp).unwrap();
        let out = tc.build(&inp, &|| false).unwrap();
        assert_eq!(
            out.artifact.bytes,
            [
                0xDD, 0x21, 0x0D, 0x01, 0xDD, 0x5E, 0x00, 0x0E, 0x02, 0xCD, 0x05, 0x00, 0x76,
                0x5A
            ]
        );
        let syms = out.artifact.debug_symbols.unwrap();
        assert_eq!(syms.symbols.get("START"), Some(&0x100));
        assert_eq!(syms.symbols.get("MSG"), Some(&0x10D));
        assert!(syms.source_map.iter().any(|e| e.span.start_line == 3));
    }
}

#[test]
fn z80_toolchain_reports_line_and_column() {
    let out = Z80Toolchain
        .build(&input("cpm", "ORG 0x100\nLD A,(IX+999)\n"), &|| false)
        .unwrap();
    assert!(out.artifact.bytes.is_empty());
    let span = out.diagnostics[0].span.as_ref().unwrap();
    assert_eq!(span.start_line, 2);
    assert!(span.start_column >= 1);
}
