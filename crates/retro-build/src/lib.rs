//! Build orchestration. Toolchains are injected; this crate only resolves
//! projects, runs builds with cancellation, writes artifacts and preserves
//! diagnostics/debug symbols.

use retro_api::*;
use retro_platform::ToolchainRegistry;
use retro_project::{Project, ProjectError};
use std::sync::Arc;

#[derive(Clone)]
pub struct BuildService {
    toolchains: Arc<ToolchainRegistry>,
}

impl BuildService {
    pub fn new(toolchains: Arc<ToolchainRegistry>) -> Self {
        Self { toolchains }
    }

    pub fn build_project(
        &self,
        project: &Project,
        cancel: &dyn Fn() -> bool,
    ) -> Result<BuildOutput, SessionError> {
        let input = project.build_input().map_err(|e| match e {
            ProjectError::Io { message, .. } => SessionError::Io { message },
            other => SessionError::InvalidRequest {
                message: other.to_string(),
            },
        })?;
        if cancel() {
            return Err(SessionError::InvalidRequest {
                message: "build cancelled".into(),
            });
        }
        let toolchain = self.toolchains.get(&input.toolchain).ok_or_else(|| {
            SessionError::UnknownToolchain {
                toolchain: input.toolchain.clone(),
            }
        })?;
        let output = toolchain.build(&input, cancel)?;
        let has_errors = output
            .diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error);
        if !has_errors && !output.artifact.bytes.is_empty() {
            project
                .write_file(&input.output_name, &output.artifact.bytes)
                .map_err(|e| match e {
                    ProjectError::Io { message, .. } => SessionError::Io { message },
                    other => SessionError::InvalidRequest {
                        message: other.to_string(),
                    },
                })?;
        }
        Ok(output)
    }

    pub fn toolchain_descriptors(&self) -> Vec<retro_platform::ToolchainDescriptor> {
        self.toolchains.descriptors()
    }
}
