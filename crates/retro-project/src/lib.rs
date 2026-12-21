//! Versioned, portable project manifests and file operations. Personal IDE
//! settings live in the user config directory, never in a project, and are
//! never consulted by project loading or builds.

use retro_api::{
    ArchitectureId, BackendId, BuildInput, MachineConfigId, PlatformId, SourceFile, ToolchainId,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};

pub const MANIFEST_VERSION: u32 = 1;
pub const MANIFEST_FILE: &str = "retroide.toml";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectManifest {
    pub manifest_version: u32,
    pub project: ProjectSection,
    pub build: BuildSection,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSection {
    pub name: String,
    pub platform: String,
    pub machine: String,
    pub architecture: String,
    pub backend: String,
    pub toolchain: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildSection {
    pub sources: Vec<String>,
    pub output: String,
    #[serde(default)]
    pub origin: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectError {
    Io { path: PathBuf, message: String },
    Parse { message: String },
    UnsupportedVersion { found: u32, supported: u32 },
    Invalid { message: String },
    OutsideProject { path: String },
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "{}: {message}", path.display()),
            Self::Parse { message } => write!(f, "manifest parse error: {message}"),
            Self::UnsupportedVersion { found, supported } => write!(
                f,
                "manifest version {found} is not supported by this build (supported: {supported})"
            ),
            Self::Invalid { message } => write!(f, "invalid manifest: {message}"),
            Self::OutsideProject { path } => {
                write!(f, "path escapes project root: {path}")
            }
        }
    }
}

impl std::error::Error for ProjectError {}

#[derive(Clone, Debug)]
pub struct Project {
    root: PathBuf,
    manifest: ProjectManifest,
}

impl Project {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, ProjectError> {
        let root = root.as_ref();
        let manifest_path = root.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&manifest_path).map_err(|e| ProjectError::Io {
            path: manifest_path.clone(),
            message: e.to_string(),
        })?;
        let manifest: ProjectManifest = toml::from_str(&text).map_err(|e| ProjectError::Parse {
            message: e.to_string(),
        })?;
        Self::from_manifest(root.to_path_buf(), manifest)
    }

    pub fn from_manifest(root: PathBuf, manifest: ProjectManifest) -> Result<Self, ProjectError> {
        if manifest.manifest_version != MANIFEST_VERSION {
            return Err(ProjectError::UnsupportedVersion {
                found: manifest.manifest_version,
                supported: MANIFEST_VERSION,
            });
        }
        let project = &manifest.project;
        if project.name.trim().is_empty()
            || project.platform.trim().is_empty()
            || project.machine.trim().is_empty()
            || project.architecture.trim().is_empty()
            || project.backend.trim().is_empty()
            || project.toolchain.trim().is_empty()
        {
            return Err(ProjectError::Invalid {
                message:
                    "project name/platform/machine/architecture/backend/toolchain must be non-empty"
                        .into(),
            });
        }
        if manifest.build.sources.is_empty() {
            return Err(ProjectError::Invalid {
                message: "build.sources must contain at least one source file".into(),
            });
        }
        if manifest.build.output.trim().is_empty() {
            return Err(ProjectError::Invalid {
                message: "build.output must be non-empty".into(),
            });
        }
        for path in manifest
            .build
            .sources
            .iter()
            .chain(std::iter::once(&manifest.build.output))
        {
            validate_relative_path(path)?;
        }
        Ok(Self {
            root: root.to_path_buf(),
            manifest,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &ProjectManifest {
        &self.manifest
    }

    pub fn resolve(&self, relative: &str) -> Result<PathBuf, ProjectError> {
        validate_relative_path(relative)?;
        Ok(self.root.join(relative))
    }

    pub fn read_file(&self, relative: &str) -> Result<Vec<u8>, ProjectError> {
        let path = self.resolve(relative)?;
        std::fs::read(&path).map_err(|e| ProjectError::Io {
            path,
            message: e.to_string(),
        })
    }

    /// List files inside the project root for the IDE explorer. Generated
    /// output, VCS data and dependency directories are skipped.
    pub fn list_files(&self) -> Result<Vec<String>, ProjectError> {
        let mut out = Vec::new();
        self.walk_files(&self.root, &self.root, &mut out)?;
        out.sort();
        Ok(out)
    }

    fn walk_files(
        &self,
        dir: &Path,
        root: &Path,
        out: &mut Vec<String>,
    ) -> Result<(), ProjectError> {
        let entries = std::fs::read_dir(dir).map_err(|e| ProjectError::Io {
            path: dir.to_path_buf(),
            message: e.to_string(),
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| ProjectError::Io {
                path: dir.to_path_buf(),
                message: e.to_string(),
            })?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                if matches!(
                    name.as_str(),
                    ".git" | "target" | "node_modules" | "build" | "dist"
                ) {
                    continue;
                }
                self.walk_files(&path, root, out)?;
            } else if path.is_file() {
                if let Ok(relative) = path.strip_prefix(root) {
                    let text = relative.to_string_lossy().replace('\\', "/");
                    out.push(text);
                }
            }
        }
        Ok(())
    }

    pub fn write_file(&self, relative: &str, bytes: &[u8]) -> Result<(), ProjectError> {
        let path = self.resolve(relative)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ProjectError::Io {
                path: parent.to_path_buf(),
                message: e.to_string(),
            })?;
        }
        std::fs::write(&path, bytes).map_err(|e| ProjectError::Io {
            path,
            message: e.to_string(),
        })
    }

    pub fn save_manifest(&self) -> Result<(), ProjectError> {
        let text = manifest_to_toml(&self.manifest)?;
        let path = self.root.join(MANIFEST_FILE);
        std::fs::write(&path, text).map_err(|e| ProjectError::Io {
            path,
            message: e.to_string(),
        })
    }

    /// Create a new file. Existing files are left untouched.
    pub fn create_file(
        &mut self,
        relative: &str,
        bytes: &[u8],
        include_in_build: bool,
    ) -> Result<(), ProjectError> {
        let path = self.resolve(relative)?;
        if path.exists() {
            return Err(ProjectError::Invalid {
                message: format!("{relative} already exists"),
            });
        }
        self.write_file(relative, bytes)?;
        if include_in_build
            && !self
                .manifest
                .build
                .sources
                .iter()
                .any(|source| source == relative)
        {
            self.manifest.build.sources.push(relative.to_string());
            self.save_manifest()?;
        }
        Ok(())
    }

    pub fn delete_file(&mut self, relative: &str) -> Result<(), ProjectError> {
        if relative == MANIFEST_FILE {
            return Err(ProjectError::Invalid {
                message: "retroide.toml stays with the project and cannot be deleted here".into(),
            });
        }
        let path = self.resolve(relative)?;
        if !path.exists() {
            return Err(ProjectError::Io {
                path,
                message: "file not found".into(),
            });
        }
        if path.is_dir() {
            return Err(ProjectError::Invalid {
                message: "folders cannot be deleted from the project explorer".into(),
            });
        }
        let is_source = self
            .manifest
            .build
            .sources
            .iter()
            .any(|source| source == relative);
        if is_source && self.manifest.build.sources.len() == 1 {
            return Err(ProjectError::Invalid {
                message: "a project must keep at least one source file".into(),
            });
        }
        std::fs::remove_file(&path).map_err(|e| ProjectError::Io {
            path,
            message: e.to_string(),
        })?;
        if is_source {
            self.manifest
                .build
                .sources
                .retain(|source| source != relative);
            self.save_manifest()?;
        }
        Ok(())
    }

    pub fn rename_file(&mut self, from: &str, to: &str) -> Result<(), ProjectError> {
        if from == MANIFEST_FILE || to == MANIFEST_FILE {
            return Err(ProjectError::Invalid {
                message: "retroide.toml cannot be renamed".into(),
            });
        }
        if from == to {
            return Ok(());
        }
        let source = self.resolve(from)?;
        let destination = self.resolve(to)?;
        if !source.exists() {
            return Err(ProjectError::Io {
                path: source,
                message: "file not found".into(),
            });
        }
        if destination.exists() {
            return Err(ProjectError::Invalid {
                message: format!("{to} already exists"),
            });
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ProjectError::Io {
                path: parent.to_path_buf(),
                message: e.to_string(),
            })?;
        }
        std::fs::rename(&source, &destination).map_err(|e| ProjectError::Io {
            path: source,
            message: e.to_string(),
        })?;
        let mut changed = false;
        for entry in &mut self.manifest.build.sources {
            if entry == from {
                *entry = to.to_string();
                changed = true;
            }
        }
        if self.manifest.build.output == from {
            self.manifest.build.output = to.to_string();
            changed = true;
        }
        if changed {
            self.save_manifest()?;
        }
        Ok(())
    }

    /// Generated programs under the manifest output path. The explorer lists
    /// these separately from source files; `list_files` still skips `build/`.
    pub fn list_artifacts(&self) -> Result<Vec<(String, u64)>, ProjectError> {
        let mut found = BTreeMap::new();
        let output = &self.manifest.build.output;
        let output_path = self.resolve(output)?;
        if output_path.is_file() {
            let len = std::fs::metadata(&output_path)
                .map(|meta| meta.len())
                .unwrap_or(0);
            found.insert(output.clone(), len);
        }
        if let Some(parent) = Path::new(output).parent() {
            if !parent.as_os_str().is_empty() {
                let dir = self.root.join(parent);
                if dir.is_dir() {
                    let entries = std::fs::read_dir(&dir).map_err(|e| ProjectError::Io {
                        path: dir.clone(),
                        message: e.to_string(),
                    })?;
                    for entry in entries {
                        let entry = entry.map_err(|e| ProjectError::Io {
                            path: dir.clone(),
                            message: e.to_string(),
                        })?;
                        if !entry.path().is_file() {
                            continue;
                        }
                        let relative = parent
                            .join(entry.file_name())
                            .to_string_lossy()
                            .replace('\\', "/");
                        if validate_relative_path(&relative).is_err() {
                            continue;
                        }
                        let len = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                        found.insert(relative, len);
                    }
                }
            }
        }
        Ok(found.into_iter().collect())
    }

    pub fn read_source_files(&self) -> Result<Vec<SourceFile>, ProjectError> {
        let mut sources = Vec::new();
        for path in &self.manifest.build.sources {
            let bytes = self.read_file(path)?;
            let content = String::from_utf8(bytes).map_err(|_| ProjectError::Invalid {
                message: format!("source file {path} is not valid UTF-8"),
            })?;
            sources.push(SourceFile {
                path: path.clone(),
                content,
            });
        }
        Ok(sources)
    }

    pub fn build_input(&self) -> Result<BuildInput, ProjectError> {
        let p = &self.manifest.project;
        Ok(BuildInput {
            project_name: p.name.clone(),
            platform: PlatformId::new(p.platform.clone()),
            machine_config: MachineConfigId::new(p.machine.clone()),
            architecture: ArchitectureId::new(p.architecture.clone()),
            backend: BackendId::new(p.backend.clone()),
            toolchain: ToolchainId::new(p.toolchain.clone()),
            output_name: self.manifest.build.output.clone(),
            origin: self.manifest.build.origin,
            sources: self.read_source_files()?,
        })
    }
}

pub fn validate_relative_path(path: &str) -> Result<(), ProjectError> {
    if path.trim().is_empty() {
        return Err(ProjectError::Invalid {
            message: "path must be non-empty".into(),
        });
    }
    let p = Path::new(path);
    if p.is_absolute() {
        return Err(ProjectError::OutsideProject {
            path: path.to_string(),
        });
    }
    for component in p.components() {
        match component {
            Component::Normal(_) => {}
            Component::CurDir => {}
            _ => {
                return Err(ProjectError::OutsideProject {
                    path: path.to_string(),
                })
            }
        }
    }
    Ok(())
}

pub fn manifest_to_toml(manifest: &ProjectManifest) -> Result<String, ProjectError> {
    toml::to_string_pretty(manifest).map_err(|e| ProjectError::Parse {
        message: e.to_string(),
    })
}

pub fn write_project(
    root: impl AsRef<Path>,
    manifest: &ProjectManifest,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), ProjectError> {
    let root = root.as_ref();
    std::fs::create_dir_all(root).map_err(|e| ProjectError::Io {
        path: root.to_path_buf(),
        message: e.to_string(),
    })?;
    let text = manifest_to_toml(manifest)?;
    let manifest_path = root.join(MANIFEST_FILE);
    std::fs::write(&manifest_path, text).map_err(|e| ProjectError::Io {
        path: manifest_path,
        message: e.to_string(),
    })?;
    for (relative, bytes) in files {
        validate_relative_path(relative)?;
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ProjectError::Io {
                path: parent.to_path_buf(),
                message: e.to_string(),
            })?;
        }
        std::fs::write(&path, bytes).map_err(|e| ProjectError::Io {
            path,
            message: e.to_string(),
        })?;
    }
    Ok(())
}

/// Personal IDE settings are deliberately outside the project manifest schema
/// and project directory. None of the build/project operations read this file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    pub theme: String,
    pub recent_projects: Vec<String>,
    pub default_clock_mode: Option<String>,
    pub layout: BTreeMap<String, String>,
}

pub fn user_config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("OPENRETROIDE_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join("openretroide");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join("openretroide");
    }
    PathBuf::from(".openretroide-user")
}

pub fn load_user_settings() -> Result<UserSettings, ProjectError> {
    let path = user_config_dir().join("settings.json");
    if !path.exists() {
        return Ok(UserSettings::default());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| ProjectError::Io {
        path: path.clone(),
        message: e.to_string(),
    })?;
    serde_json::from_str(&text).map_err(|e| ProjectError::Parse {
        message: e.to_string(),
    })
}

pub fn save_user_settings(settings: &UserSettings) -> Result<(), ProjectError> {
    let dir = user_config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| ProjectError::Io {
        path: dir.clone(),
        message: e.to_string(),
    })?;
    let path = dir.join("settings.json");
    let text = serde_json::to_string_pretty(settings).map_err(|e| ProjectError::Parse {
        message: e.to_string(),
    })?;
    std::fs::write(&path, text).map_err(|e| ProjectError::Io {
        path,
        message: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> ProjectManifest {
        ProjectManifest {
            manifest_version: MANIFEST_VERSION,
            project: ProjectSection {
                name: "hello".into(),
                platform: "chip8".into(),
                machine: "chip8-standard".into(),
                architecture: "chip8".into(),
                backend: "openchip8".into(),
                toolchain: "chip8-asm".into(),
            },
            build: BuildSection {
                sources: vec!["src/main.asm".into()],
                output: "build/hello.ch8".into(),
                origin: Some(0x200),
            },
        }
    }

    #[test]
    fn manifest_round_trips_and_loads() {
        let dir = std::env::temp_dir().join(format!("retro-project-test-{}", uuid::Uuid::new_v4()));
        let mut files = BTreeMap::new();
        files.insert("src/main.asm".into(), b"CLS\n".to_vec());
        write_project(&dir, &sample_manifest(), &files).unwrap();
        let project = Project::open(&dir).unwrap();
        assert_eq!(project.manifest(), &sample_manifest());
        assert_eq!(project.read_file("src/main.asm").unwrap(), b"CLS\n");
        let input = project.build_input().unwrap();
        assert_eq!(input.platform.as_str(), "chip8");
        assert_eq!(input.sources.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_project_files_and_skips_build_output() {
        let dir =
            std::env::temp_dir().join(format!("retro-project-list-test-{}", uuid::Uuid::new_v4()));
        write_project(
            &dir,
            &sample_manifest(),
            &BTreeMap::from([("src/main.asm".into(), b"CLS\n".to_vec())]),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::write(dir.join("build/ignored.bin"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"notes").unwrap();
        let project = Project::open(&dir).unwrap();
        let files = project.list_files().unwrap();
        assert!(files.contains(&"retroide.toml".to_string()));
        assert!(files.contains(&"src/main.asm".to_string()));
        assert!(files.contains(&"notes.txt".to_string()));
        assert!(!files.iter().any(|f| f.starts_with("build/")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_unknown_manifest_version() {
        let mut manifest = sample_manifest();
        manifest.manifest_version = 99;
        let err = Project::from_manifest(PathBuf::from("."), manifest).unwrap_err();
        assert!(matches!(
            err,
            ProjectError::UnsupportedVersion { found: 99, .. }
        ));
    }

    #[test]
    fn rejects_path_traversal() {
        let mut manifest = sample_manifest();
        manifest.build.sources = vec!["../secret.asm".into()];
        let err = Project::from_manifest(PathBuf::from("."), manifest).unwrap_err();
        assert!(matches!(err, ProjectError::OutsideProject { .. }));
        assert!(validate_relative_path("/etc/passwd").is_err());
        assert!(validate_relative_path("src/../evil").is_err());
        assert!(validate_relative_path("src/main.asm").is_ok());
    }

    #[test]
    fn personal_settings_are_outside_project() {
        let dir = std::env::temp_dir().join(format!(
            "retro-project-settings-test-{}",
            uuid::Uuid::new_v4()
        ));
        write_project(
            &dir,
            &sample_manifest(),
            &BTreeMap::from([("src/main.asm".into(), b"CLS\n".to_vec())]),
        )
        .unwrap();
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, r#"{"theme":"dark"}"#).unwrap();
        // Project/build loading must work with an unrelated file present and
        // must not require or mutate it.
        let project = Project::open(&dir).unwrap();
        assert_eq!(project.manifest().project.name, "hello");
        assert_eq!(
            std::fs::read_to_string(&settings_path).unwrap(),
            r#"{"theme":"dark"}"#
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn create_rename_and_delete_update_sources() {
        let dir =
            std::env::temp_dir().join(format!("retro-project-files-test-{}", uuid::Uuid::new_v4()));
        write_project(
            &dir,
            &sample_manifest(),
            &BTreeMap::from([("src/main.asm".into(), b"CLS\n".to_vec())]),
        )
        .unwrap();
        let mut project = Project::open(&dir).unwrap();
        project
            .create_file("src/extra.asm", b"RET\n", true)
            .unwrap();
        assert!(project
            .manifest()
            .build
            .sources
            .iter()
            .any(|source| source == "src/extra.asm"));
        project
            .rename_file("src/extra.asm", "src/helper.asm")
            .unwrap();
        assert!(project
            .manifest()
            .build
            .sources
            .iter()
            .any(|source| source == "src/helper.asm"));
        assert!(!dir.join("src/extra.asm").exists());
        project.delete_file("src/helper.asm").unwrap();
        assert!(!project
            .manifest()
            .build
            .sources
            .iter()
            .any(|source| source == "src/helper.asm"));
        let err = project.delete_file("src/main.asm").unwrap_err();
        assert!(matches!(err, ProjectError::Invalid { .. }));
        assert!(dir.join("src/main.asm").exists());
        let err = project.delete_file(MANIFEST_FILE).unwrap_err();
        assert!(matches!(err, ProjectError::Invalid { .. }));
        let err = project
            .rename_file("src/main.asm", "../escape.asm")
            .unwrap_err();
        assert!(matches!(err, ProjectError::OutsideProject { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_generated_artifacts_without_exposing_them_as_sources() {
        let dir = std::env::temp_dir().join(format!(
            "retro-project-artifact-test-{}",
            uuid::Uuid::new_v4()
        ));
        write_project(
            &dir,
            &sample_manifest(),
            &BTreeMap::from([("src/main.asm".into(), b"CLS\n".to_vec())]),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::write(dir.join("build/hello.ch8"), [1, 2, 3]).unwrap();
        let project = Project::open(&dir).unwrap();
        let artifacts = project.list_artifacts().unwrap();
        assert_eq!(artifacts, vec![("build/hello.ch8".into(), 3)]);
        assert!(!project
            .list_files()
            .unwrap()
            .iter()
            .any(|path| path.starts_with("build/")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
