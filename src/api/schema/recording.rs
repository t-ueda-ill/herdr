use serde::{Deserialize, Serialize};

/// What `recording.start` and `recording.stop` act on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordingTarget {
    /// The space and every pane in it, including panes opened in it later.
    Workspace { workspace_id: String },
    /// One pane.
    Pane { pane_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RecordingStartParams {
    pub target: RecordingTarget,
    /// Folder on the server's machine; recordings go into a folder named
    /// after the session below it. A leading `~` is the server user's home.
    pub dir: String,
    /// Also record what is typed or sent to the panes.
    #[serde(default)]
    pub input: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RecordingStopParams {
    pub target: RecordingTarget,
}
