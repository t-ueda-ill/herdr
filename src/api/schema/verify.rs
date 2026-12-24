//! Additive methods that run a repository's own checks where its agent works.
use serde::{Deserialize, Serialize};

use super::Location;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerifyState {
    /// The user has not allowed these commands yet.
    Waiting,
    Running,
    /// Every check exited with 0 and no file changed meanwhile.
    Passed,
    /// A check exited with another status or ran out of time.
    Failed,
    /// Every check exited with 0, but files changed while they ran.
    Changed,
    /// Cancelled, cut off, or not started.
    Stopped,
    /// A state a newer server adds.
    #[serde(other)]
    Unknown,
}

impl VerifyState {
    /// No later change can happen.
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            Self::Passed | Self::Failed | Self::Changed | Self::Stopped
        )
    }
}

/// One command of `.herdr/verify.toml` and what came of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifyCheck {
    pub name: String,
    pub run: String,
    /// The command is not among those the user allowed last in this repository.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub changed: bool,
    /// Absent until the command ends, and when it never ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub timed_out: bool,
    /// The end of what the command wrote; `verify.list` leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// `output` is not all of it.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub output_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifyInfo {
    /// `v_<n>`; numbers continue across server restarts.
    pub verify_id: String,
    pub state: VerifyState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// The pane it was asked for, while that pane is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    pub location: Location,
    /// The work tree's top directory on `location`.
    pub top: String,
    /// Names the exact commands; `verify.allow` takes it back.
    pub definition: String,
    /// The work tree the checks saw, as `now` of `changes.list` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// Other tasks that ran in the same work tree at the same time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_with: Vec<String>,
    /// In order; the checks after a failed one do not run.
    pub checks: Vec<VerifyCheck>,
    /// Why it stopped, or which files changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
}

/// Name either a task or a pane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifyRunParams {
    /// Run where this task ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// Run in the work tree this pane is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifyTarget {
    pub verify_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifyAllowParams {
    pub verify_id: String,
    /// `definition` of the commands the user was shown.
    pub definition: String,
}
