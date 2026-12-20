//! Adapter for the upstream standalone `chip8-asm` crate.

use retro_api::*;
use retro_platform::*;
use std::collections::BTreeMap;

pub const PLATFORM_ID: &str = "chip8";
pub const ARCHITECTURE_ID: &str = "chip8";
pub const TOOLCHAIN_ID: &str = "chip8-asm";

pub struct Chip8Toolchain;

impl ToolchainAdapter for Chip8Toolchain {
    fn descriptor(&self) -> ToolchainDescriptor {
        ToolchainDescriptor {
            id: ToolchainId::new(TOOLCHAIN_ID),
            name: "chip8-asm".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            platforms: vec![PlatformId::new(PLATFORM_ID)],
            architectures: vec![ArchitectureId::new(ARCHITECTURE_ID)],
        }
    }

    fn build(
        &self,
        input: &BuildInput,
        cancel: &dyn Fn() -> bool,
    ) -> Result<BuildOutput, SessionError> {
        if input.platform.as_str() != PLATFORM_ID
            || input.architecture.as_str() != ARCHITECTURE_ID
            || input.toolchain.as_str() != TOOLCHAIN_ID
        {
            return Err(SessionError::InvalidRequest {
                message: format!(
                    "chip8-asm does not support {}/{}/{}",
                    input.platform, input.architecture, input.toolchain
                ),
            });
        }
        if input.sources.is_empty() {
            return Err(SessionError::InvalidRequest {
                message: "no source files".into(),
            });
        }
        if cancel() {
            return Err(SessionError::InvalidRequest {
                message: "build cancelled".into(),
            });
        }
        let origin = input.origin.unwrap_or(0x200) as u16;
        if origin > 0xFFF {
            return Err(SessionError::InvalidRequest {
                message: "origin must fit in 12 bits".into(),
            });
        }
        let mut combined = String::new();
        let mut line_map: Vec<(String, usize)> = Vec::new();
        for source in &input.sources {
            let line_count = source.content.lines().count().max(1);
            for line in 1..=line_count {
                line_map.push((source.path.clone(), line));
            }
            combined.push_str(&source.content);
            if !source.content.ends_with('\n') {
                combined.push('\n');
            }
        }
        let assembly = match chip8_asm::assemble_with_origin(&combined, origin) {
            Ok(a) => a,
            Err(diag) => {
                let (file, line) = line_map
                    .get(diag.line.saturating_sub(1))
                    .cloned()
                    .unwrap_or_else(|| (input.sources[0].path.clone(), diag.line));
                let diagnostic = Diagnostic {
                    severity: DiagnosticSeverity::Error,
                    code: Some("asm".into()),
                    message: diag.message.clone(),
                    span: Some(SourceSpan::point(file, line as u32, diag.column as u32)),
                };
                return Ok(BuildOutput {
                    artifact: BuildArtifact {
                        name: input.output_name.clone(),
                        kind: ArtifactKind::Rom,
                        bytes: Vec::new(),
                        origin: Some(u64::from(origin)),
                        debug_symbols: None,
                    },
                    diagnostics: vec![diagnostic],
                    stdout: String::new(),
                    stderr: format!(
                        "{}:{}:{}: {}\n",
                        input.sources[0].path, diag.line, diag.column, diag.message
                    ),
                });
            }
        };
        if cancel() {
            return Err(SessionError::InvalidRequest {
                message: "build cancelled".into(),
            });
        }
        let symbols: BTreeMap<String, u64> = assembly
            .symbols
            .iter()
            .map(|(name, value)| (name.clone(), u64::from(*value)))
            .collect();
        let mut source_map = Vec::new();
        for entry in &assembly.source_map {
            if entry.length == 0 {
                continue;
            }
            let (file, line) = line_map
                .get(entry.line.saturating_sub(1))
                .cloned()
                .unwrap_or_else(|| (input.sources[0].path.clone(), entry.line));
            source_map.push(SourceMapEntry {
                address: u64::from(entry.address),
                length: u32::from(entry.length),
                span: SourceSpan {
                    file,
                    start_line: line as u32,
                    start_column: entry.column as u32,
                    end_line: line as u32,
                    end_column: entry.column as u32 + entry.text.len().max(1) as u32,
                },
            });
        }
        let byte_count = assembly.bytes.len();
        Ok(BuildOutput {
            artifact: BuildArtifact {
                name: input.output_name.clone(),
                kind: ArtifactKind::Rom,
                bytes: assembly.bytes,
                origin: Some(u64::from(assembly.origin)),
                debug_symbols: Some(DebugSymbols {
                    symbols,
                    source_map,
                }),
            },
            diagnostics: Vec::new(),
            stdout: format!("assembled {byte_count} bytes\n"),
            stderr: String::new(),
        })
    }
}
