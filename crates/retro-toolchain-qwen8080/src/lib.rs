//! Adapter for Qwen8080's upstream two-pass i8080-asm crate.

use retro_api::*;
use retro_platform::*;
use std::collections::BTreeMap;

pub const PLATFORM_ID: &str = "cpm";
pub const ARCHITECTURE_ID: &str = "i8080";
pub const TOOLCHAIN_ID: &str = "i8080-asm";

pub struct Qwen8080Toolchain;

impl ToolchainAdapter for Qwen8080Toolchain {
    fn descriptor(&self) -> ToolchainDescriptor {
        ToolchainDescriptor {
            id: ToolchainId::new(TOOLCHAIN_ID),
            name: "i8080-asm".into(),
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
                    "i8080-asm does not support {}/{}/{}",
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
        let origin = input.origin.unwrap_or(0x100);
        if origin > 0xFFFF {
            return Err(SessionError::InvalidRequest {
                message: "origin must fit in 16 bits".into(),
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
        let assembly = match i8080_asm::assemble_detailed(&combined, origin as u16) {
            Ok(a) => a,
            Err(err) => {
                let (file, line) = line_map
                    .get(err.line.saturating_sub(1))
                    .cloned()
                    .unwrap_or_else(|| (input.sources[0].path.clone(), err.line));
                let diagnostic = Diagnostic {
                    severity: DiagnosticSeverity::Error,
                    code: Some("asm".into()),
                    message: err.msg.clone(),
                    span: Some(SourceSpan::point(
                        file,
                        line as u32,
                        err.column.max(1) as u32,
                    )),
                };
                return Ok(BuildOutput {
                    artifact: BuildArtifact {
                        name: input.output_name.clone(),
                        kind: ArtifactKind::FlatBinary,
                        bytes: Vec::new(),
                        origin: Some(origin),
                        debug_symbols: None,
                    },
                    diagnostics: vec![diagnostic],
                    stdout: String::new(),
                    stderr: format!(
                        "{}:{}:{}: {}\n",
                        input.sources[0].path, err.line, err.column, err.msg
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
                .get(entry.line.saturating_sub(1) as usize)
                .cloned()
                .unwrap_or_else(|| (input.sources[0].path.clone(), entry.line as usize));
            source_map.push(SourceMapEntry {
                address: u64::from(entry.address),
                length: u32::from(entry.length),
                span: SourceSpan {
                    file,
                    start_line: line as u32,
                    start_column: entry.column.max(1),
                    end_line: line as u32,
                    end_column: entry.column.max(1) + entry.length as u32,
                },
            });
        }
        let byte_count = assembly.bytes.len();
        Ok(BuildOutput {
            artifact: BuildArtifact {
                name: input.output_name.clone(),
                kind: ArtifactKind::FlatBinary,
                bytes: assembly.bytes,
                origin: Some(origin),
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
