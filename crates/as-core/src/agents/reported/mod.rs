//! Status that a CLI tells us itself (Claude Code has its own path: the session registry).
//!
//! * [`codex`]: Codex, from its terminal title in the PTY output, the question from its screen.
//! * [`opencode`]: OpenCode, from a small plugin that writes a JSON file per agent.

pub mod codex;
pub mod opencode;
pub(crate) mod osc;

use crate::overview::{OverviewStatus, UsageLimit, WaitingReason};

/// What a CLI says it is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedStatus {
    /// `NeedsYou`, `Working` or `Idle`.
    pub status: OverviewStatus,
    pub waiting_reason: Option<WaitingReason>,
    pub waiting_text: Option<String>,
}

impl ReportedStatus {
    pub fn plain(status: OverviewStatus) -> Self {
        Self {
            status,
            waiting_reason: None,
            waiting_text: None,
        }
    }
}

/// Everything known about a running agent beyond its output activity.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveReport {
    /// `None`: the CLI did not tell (the caller falls back to output activity).
    pub status: Option<ReportedStatus>,
    pub usage_limit: Option<UsageLimit>,
}
