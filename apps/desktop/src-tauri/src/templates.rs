//! Starter programs for the project wizard. The desktop host owns these so the
//! shared UI can list whatever the registered platforms support without
//! hard-coding machine behaviour.

use retro_project::{
    write_project, BuildSection, ProjectManifest, ProjectSection, MANIFEST_VERSION,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct TemplateInfo {
    pub id: String,
    pub label: String,
    pub description: String,
}

#[derive(Clone, Debug)]
pub struct Starter {
    pub source: String,
    pub origin: u64,
    pub extension: &'static str,
}

pub fn templates_for(platform: &str, toolchain: &str) -> Vec<TemplateInfo> {
    let known = matches!(
        (platform, toolchain),
        ("chip8", "chip8-asm")
            | ("cpm", "i8080-asm")
            | ("cpm", "z80-asm")
            | ("zx-spectrum", "z80-asm")
    );
    if !known {
        return vec![TemplateInfo {
            id: "empty".into(),
            label: "Empty source".into(),
            description: "A blank source file. You will need to supply a program this toolchain can assemble.".into(),
        }];
    }
    vec![
        TemplateInfo {
            id: "hello".into(),
            label: "Hello".into(),
            description: hello_description(platform).into(),
        },
        TemplateInfo {
            id: "empty".into(),
            label: "Empty source".into(),
            description: "A minimal program that assembles, so you can start from a valid file."
                .into(),
        },
    ]
}

fn hello_description(platform: &str) -> &'static str {
    match platform {
        "chip8" => "Draws a small sprite and stays on screen.",
        "cpm" => "Prints a greeting through the CP/M console, then halts.",
        "zx-spectrum" => "Sets a white border and draws one bright cell.",
        _ => "A small program that builds and runs.",
    }
}

pub fn starter(
    platform: &str,
    toolchain: &str,
    template: &str,
    project_name: &str,
) -> Result<Starter, String> {
    let safe_name = project_name.replace(['\'', '"', '$'], "");
    match (platform, toolchain, template) {
        ("chip8", "chip8-asm", "hello") => Ok(Starter {
            source: format!(
                "; {safe_name}\n.org 0x200\n\nstart:\n    CLS\n    LD V0, 0x10\n    LD V1, 0x08\n    LD I, mark\n    DRW V0, V1, 4\nloop:\n    JP loop\n\n    .sprite mark, 0xC0, 0xC0, 0x3C, 0x3C\n"
            ),
            origin: 0x200,
            extension: "ch8",
        }),
        ("chip8", "chip8-asm", "empty") => Ok(Starter {
            source: format!("; {safe_name}\n.org 0x200\n\nstart:\n    CLS\n    JP start\n"),
            origin: 0x200,
            extension: "ch8",
        }),
        ("cpm", "i8080-asm", "hello") => Ok(Starter {
            source: format!(
                "; {safe_name}\nBDOS    EQU 5\n        ORG 0100H\nSTART:  MVI C,9\n        LXI D,MSG\n        CALL BDOS\n        HLT\nMSG:    DB '{safe_name}',13,10,'$'\n        END\n"
            ),
            origin: 0x100,
            extension: "com",
        }),
        ("cpm", "i8080-asm", "empty") => Ok(Starter {
            source: format!("; {safe_name}\n        ORG 0100H\nSTART:  HLT\n        END\n"),
            origin: 0x100,
            extension: "com",
        }),
        ("cpm", "z80-asm", "hello") => Ok(Starter {
            source: format!(
                "; {safe_name}\nBDOS    EQU 5\n        ORG 0x100\nSTART:  LD DE,MSG\n        LD C,9\n        CALL BDOS\n        HALT\nMSG:    DB '{safe_name}',13,10,'$'\n        END\n"
            ),
            origin: 0x100,
            extension: "com",
        }),
        ("cpm", "z80-asm", "empty") => Ok(Starter {
            source: format!("; {safe_name}\n        ORG 0x100\nSTART:  HALT\n        END\n"),
            origin: 0x100,
            extension: "com",
        }),
        ("zx-spectrum", "z80-asm", "hello") => Ok(Starter {
            source: format!(
                "; {safe_name}\n        ORG 0x8000\nSTART:  LD A,7\n        OUT (0xFE),A\n        LD HL,0x4000\n        LD (HL),0xFF\n        LD A,0x47\n        LD HL,0x5800\n        LD (HL),A\nLOOP:   JR LOOP\n        END\n"
            ),
            origin: 0x8000,
            extension: "bin",
        }),
        ("zx-spectrum", "z80-asm", "empty") => Ok(Starter {
            source: format!("; {safe_name}\n        ORG 0x8000\nSTART:  HALT\n        END\n"),
            origin: 0x8000,
            extension: "bin",
        }),
        (_, _, "empty") => Ok(Starter {
            source: format!("; {safe_name}\n"),
            origin: 0,
            extension: "bin",
        }),
        _ => Err(format!(
            "No starter named '{template}' is available for {platform} with {toolchain}."
        )),
    }
}

pub fn manifest_for(
    name: &str,
    folder: &str,
    platform: &str,
    machine: &str,
    architecture: &str,
    backend: &str,
    toolchain: &str,
    starter: &Starter,
) -> ProjectManifest {
    ProjectManifest {
        manifest_version: MANIFEST_VERSION,
        project: ProjectSection {
            name: name.to_string(),
            platform: platform.to_string(),
            machine: machine.to_string(),
            architecture: architecture.to_string(),
            backend: backend.to_string(),
            toolchain: toolchain.to_string(),
        },
        build: BuildSection {
            sources: vec!["src/main.asm".into()],
            output: format!("build/{folder}.{}", starter.extension),
            origin: Some(starter.origin),
        },
    }
}

pub fn write_starter_project(
    root: &Path,
    manifest: &ProjectManifest,
    source: &str,
) -> Result<(), String> {
    let mut files = BTreeMap::new();
    files.insert("src/main.asm".into(), source.as_bytes().to_vec());
    write_project(root, manifest, &files).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use retro_api::DiagnosticSeverity;
    use retro_backends::engine;
    use retro_project::Project;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "openretroide-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn chip8_hello_builds_and_a_syntax_error_names_the_line() {
        let root = temp_dir("chip8-template");
        let starter = starter("chip8", "chip8-asm", "hello", "sprite").unwrap();
        let manifest = manifest_for(
            "sprite",
            "sprite",
            "chip8",
            "chip8-standard",
            "chip8",
            "openchip8",
            "chip8-asm",
            &starter,
        );
        write_starter_project(&root, &manifest, &starter.source).unwrap();
        let engine = engine().expect("engine");
        let project = Project::open(&root).unwrap();
        let built = engine.build_project(&project, &|| false).expect("build");
        assert!(
            !built
                .diagnostics
                .iter()
                .any(|d| d.severity == DiagnosticSeverity::Error),
            "{:?}",
            built.diagnostics
        );
        assert!(!built.artifact.bytes.is_empty());
        assert!(root.join("build/sprite.ch8").is_file());

        project
            .write_file("src/main.asm", b".org 0x200\n    NOTAREALOPCODE\n")
            .unwrap();
        let failed = engine
            .build_project(&project, &|| false)
            .expect("failed build still returns diagnostics");
        let error = failed
            .diagnostics
            .iter()
            .find(|d| d.severity == DiagnosticSeverity::Error)
            .expect("syntax error diagnostic");
        let span = error.span.as_ref().expect("diagnostic location");
        assert_eq!(span.file, "src/main.asm");
        assert!(span.start_line >= 1);
        assert!(!error.message.is_empty());
        engine.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn every_registered_starter_builds() {
        let cases = [
            ("cpm", "cpm-2.2", "i8080", "qwen8080", "i8080-asm", "hello"),
            ("cpm", "cpm-2.2", "z80", "qwen8080", "z80-asm", "hello"),
            (
                "zx-spectrum",
                "zx-spectrum-48k",
                "z80",
                "qwen8080",
                "z80-asm",
                "hello",
            ),
            (
                "chip8",
                "chip8-standard",
                "chip8",
                "openchip8",
                "chip8-asm",
                "empty",
            ),
            ("cpm", "cpm-2.2", "i8080", "qwen8080", "i8080-asm", "empty"),
            (
                "zx-spectrum",
                "zx-spectrum-48k",
                "z80",
                "qwen8080",
                "z80-asm",
                "empty",
            ),
        ];
        let engine = engine().expect("engine");
        for (platform, machine, architecture, backend, toolchain, template) in cases {
            let root = temp_dir(template);
            let starter = starter(platform, toolchain, template, "demo").unwrap();
            let manifest = manifest_for(
                "demo",
                "demo",
                platform,
                machine,
                architecture,
                backend,
                toolchain,
                &starter,
            );
            write_starter_project(&root, &manifest, &starter.source).unwrap();
            let project = Project::open(&root).unwrap();
            let built = engine
                .build_project(&project, &|| false)
                .unwrap_or_else(|e| panic!("{platform}/{toolchain}/{template}: {e}"));
            assert!(
                !built
                    .diagnostics
                    .iter()
                    .any(|d| d.severity == DiagnosticSeverity::Error),
                "{platform}/{toolchain}/{template}: {:?}",
                built.diagnostics
            );
            let _ = std::fs::remove_dir_all(root);
        }
        engine.shutdown();
    }

    #[test]
    fn unknown_template_is_rejected() {
        let err = starter("chip8", "chip8-asm", "missing", "demo").unwrap_err();
        assert!(err.contains("No starter"));
    }
}
