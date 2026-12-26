//! Additive methods that run a repository's own checks where its agent works.
use serde::{Deserialize, Serialize};

use super::{ChangesSince, Location};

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
    /// Files and folders that decide what passing means.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<String>,
    /// `guards` is not what the user allowed last in this repository.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub guards_changed: bool,
    /// The checks start by themselves when an agent stops.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub auto: bool,
    /// `auto` is not what the user allowed last in this repository.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub auto_changed: bool,
    /// Why it stopped, which files changed, or what to know of a passed run.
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

/// Name either a task or a pane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifyStatusParams {
    /// Look where this task ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// Look at the work tree this pane is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
}

/// Whether the last result still holds for the files as they are now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerifyStanding {
    /// No run finished in this work tree.
    None,
    /// The files are as the last run saw them.
    Current,
    /// Files changed since the last run.
    Outdated,
    /// A standing a newer server adds.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifyStatus {
    pub standing: VerifyStanding,
    /// The last run in this work tree that saw its files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<VerifyInfo>,
    /// Files that changed since that run. Empty when it is current, and when
    /// Herdr no longer keeps what the run saw.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_since: Vec<String>,
    /// Too many files changed to tell whether `changed_since` is all of them.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub changed_since_truncated: bool,
    /// Files that decide what passing means and changed since `guards_since`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards_changed: Vec<String>,
    /// Too many files changed to tell whether `guards_changed` is all of them.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub guards_truncated: bool,
    pub guards_since: ChangesSince,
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

/// How the work of the agent in one pane stands against the checks. Every
/// agent of a work tree has the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PaneStanding {
    pub pane_id: String,
    /// The run under way in the work tree, else the last that saw its files.
    pub verify_id: String,
    pub state: VerifyState,
    /// Whether the result holds, as far as Herdr knows: it compares the files
    /// when an agent stops and when `verify.status` asks.
    pub standing: VerifyStanding,
    /// It passed, but files that decide what passing means changed.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub guards_changed: bool,
    /// It passed, but whether such files changed could not be told.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub guards_unknown: bool,
    /// What went wrong, such as `test exited with 1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// The task that hands the failure back to an agent, until it finishes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_back: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifySendBackParams {
    pub verify_id: String,
    /// The pane of the agent that gets the failure.
    pub pane_id: String,
    /// The user's own words to go with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The user allows Herdr to write to an agent it cannot check, over ssh or
    /// in a container.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub allow_off_host: bool,
}
