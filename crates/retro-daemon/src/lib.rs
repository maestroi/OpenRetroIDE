//! Local OpenRetroIDE daemon: a Unix-socket server that owns sessions and
//! serves the same serializable session contracts to any frontend process.

pub mod client;
pub mod protocol;
pub mod server;

pub use client::{DaemonClient, DaemonSubscription, RemoteSession};
pub use protocol::{
    DaemonAdminAction, DaemonAuth, DaemonEvent, DaemonRequest, DaemonResponse,
    DaemonSessionSummary, DaemonSubscriptionHeader,
};
pub use server::{DaemonControl, DaemonServer, DaemonState};
