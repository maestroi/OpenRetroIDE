//! Thin public facade used by the desktop host, CLI and MCP server. Concrete
//! adapters are injected by composition roots; no frontend or emulator type is
//! referenced here.

use retro_build::BuildService;
use retro_platform::{
    ArchitectureAdapter, ArchitectureDescriptor, ArchitectureRegistry, BackendDescriptor,
    BackendRegistry, PlatformAdapter, PlatformDescriptor, ToolchainAdapter, ToolchainDescriptor,
    ToolchainRegistry,
};
use retro_session::{CreatedSession, SessionManager};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

pub use retro_api::*;
pub use retro_project::{Project, ProjectError, ProjectManifest};
pub use retro_session::{
    CancelToken, CreatedSession as CreatedSessionHandle, EventFilter, SessionAdmin,
    SessionObserver, SessionOwner, Subscription, SubscriptionWaitError,
};

#[derive(Default)]
pub struct EngineBuilder {
    backends: BackendRegistry,
    architectures: ArchitectureRegistry,
    toolchains: ToolchainRegistry,
}

impl EngineBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_platform(
        &mut self,
        adapter: Arc<dyn PlatformAdapter>,
    ) -> Result<&mut Self, SessionError> {
        self.backends.register(adapter)?;
        Ok(self)
    }

    pub fn register_architecture(
        &mut self,
        adapter: Arc<dyn ArchitectureAdapter>,
    ) -> Result<&mut Self, SessionError> {
        self.architectures.register(adapter)?;
        Ok(self)
    }

    pub fn register_toolchain(
        &mut self,
        adapter: Arc<dyn ToolchainAdapter>,
    ) -> Result<&mut Self, SessionError> {
        self.toolchains.register(adapter)?;
        Ok(self)
    }

    pub fn build(self) -> Engine {
        let backends = Arc::new(self.backends);
        let architectures = Arc::new(self.architectures);
        let toolchains = Arc::new(self.toolchains);
        let sessions = SessionManager::new(backends.clone(), architectures.clone());
        let builds = BuildService::new(toolchains.clone());
        Engine {
            backends,
            architectures,
            toolchains,
            sessions,
            builds,
        }
    }
}

#[derive(Clone)]
pub struct Engine {
    backends: Arc<BackendRegistry>,
    architectures: Arc<ArchitectureRegistry>,
    toolchains: Arc<ToolchainRegistry>,
    sessions: SessionManager,
    builds: BuildService,
}

impl Engine {
    pub fn builder() -> EngineBuilder {
        EngineBuilder::new()
    }

    pub fn platform_descriptors(&self) -> Vec<PlatformDescriptor> {
        self.backends.platform_descriptors()
    }

    pub fn backend_descriptors(&self) -> Vec<BackendDescriptor> {
        self.backends.backend_descriptors()
    }

    pub fn architecture_descriptors(&self) -> Vec<ArchitectureDescriptor> {
        self.architectures.descriptors()
    }

    pub fn toolchain_descriptors(&self) -> Vec<ToolchainDescriptor> {
        self.toolchains.descriptors()
    }

    pub fn open_project(&self, root: impl AsRef<Path>) -> Result<Project, ProjectError> {
        Project::open(root)
    }

    pub fn create_project(
        &self,
        root: impl AsRef<Path>,
        manifest: &ProjectManifest,
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Project, ProjectError> {
        retro_project::write_project(root.as_ref(), manifest, files)?;
        Project::open(root)
    }

    pub fn build_project(
        &self,
        project: &Project,
        cancel: &dyn Fn() -> bool,
    ) -> Result<BuildOutput, SessionError> {
        self.builds.build_project(project, cancel)
    }

    pub fn create_session(
        &self,
        request: CreateSessionRequest,
    ) -> Result<CreatedSession, SessionError> {
        self.sessions.create_session(request)
    }

    pub fn session_ids(&self) -> Vec<SessionId> {
        self.sessions.session_ids()
    }

    pub fn worker_count(&self) -> usize {
        self.sessions.worker_count()
    }

    pub fn shutdown(&self) {
        self.sessions.shutdown();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Shutdown is explicit for frontends; the session manager also joins
        // workers when its last manager handle is dropped.
        let _ = &self.sessions;
    }
}

// Re-export the small session handle surface so frontends only need one crate.
