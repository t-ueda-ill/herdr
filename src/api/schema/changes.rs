use serde::{Deserialize, Serialize};

use super::Location;

/// `changes.list`: what changed in a work tree since an agent was asked, or
/// since its branch left the default branch. Names one of `task_id` and
/// `pane_id`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChangesListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    /// Read a repository that belongs to another user.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub trust_repository: bool,
}

/// `changes.diff`: one file between the two points a `changes.list` returned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChangesDiffParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    /// `base` of the `changes.list` answer.
    pub base: String,
    /// `now` of the `changes.list` answer.
    pub now: String,
    /// `path` of the file, below the work tree's top directory.
    pub path: String,
    /// `old_path` of a renamed file; without it the file is shown as added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub trust_repository: bool,
}

/// Which moment `base` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangesSince {
    /// The work tree as it was when the task was sent.
    TaskStart,
    /// The commit where the branch left the default branch.
    BranchStart,
    /// The last commit.
    Head,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangedFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    /// For example a file that became a symlink.
    TypeChanged,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChangedFile {
    /// Below `top`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: ChangedFileStatus,
    /// Lines; absent for a binary file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<u64>,
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChangeSet {
    pub location: Location,
    /// The work tree's top directory on `location`.
    pub top: String,
    pub base: String,
    pub now: String,
    pub since: ChangesSince,
    /// Why a task's own start could not be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_reason: Option<String>,
    /// Tasks that ran in the same work tree at the same time, so their edits
    /// are in this list too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_with: Vec<String>,
    pub files: Vec<ChangedFile>,
    /// Untracked files that are too large or cannot be read, names that are
    /// not UTF-8, and files Git stopped listing but that still exist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_compared: Vec<String>,
    /// `files` or `not_compared` was cut at its limit.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub truncated: bool,
}
