//! Agents: providers, spawning, PTY management.

mod blocked;
mod draft;
pub mod env;
pub mod fake_pty;
pub mod manager;
pub mod model_catalog;
pub mod model_detect;
pub mod opencode_version;
pub mod output;
pub mod providers;
pub mod pty;
pub mod reported;
pub mod sandbox;
pub mod shell;
pub mod startup;
pub mod submit;
pub mod usage_limit;
mod worktree_setup;

pub use manager::{
    AgentActivity, AgentEvent, AgentManager, DiscoverySchedule, ManagerError, ManagerOptions,
    PermissionAnswerError, SessionLocator, SessionQuery,
};
pub use model_catalog::ProviderModelCatalog;
pub use startup::StartupOptions;
