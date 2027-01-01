//! Additive methods for the agent sessions kept where Herdr has panes: this
//! host, ssh hosts and containers.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentSessionState {
    Working,
    /// It waits for an answer or a permission.
    Waiting,
    /// It ended with an error.
    Failed,
    /// The user stopped its last turn.
    Interrupted,
    /// Its process went away during a turn.
    Lost,
    /// Nothing is left open, as far as its record tells.
    Ended,
    #[serde(other)]
    Unknown,
}

impl AgentSessionState {
    /// Whether it stopped half way.
    pub fn is_stopped(self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Failed | Self::Interrupted | Self::Lost
        )
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AgentSessionAvailability {
    #[default]
    Available,
    /// Herdr has no pane there now, or could not read it. The row is what it
    /// read last.
    Disconnected,
    /// The agent deleted the record of a favorite.
    Gone,
    #[serde(other)]
    Unknown,
}

fn is_available(availability: &AgentSessionAvailability) -> bool {
    *availability == AgentSessionAvailability::Available
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentSessionRow {
    /// `claude` or `codex`.
    pub agent: String,
    pub session_id: String,
    /// Where it is kept, as `agent list --location` takes.
    pub location: String,
    pub title: String,
    /// When something was last said in it, in milliseconds since the epoch.
    pub last_active_at: u64,
    pub state: AgentSessionState,
    /// The user does not want to see that it stopped, until it goes on.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub dismissed: bool,
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "is_available")]
    pub availability: AgentSessionAvailability,
    /// The pane that shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    /// The start of the last prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_prompt: Option<String>,
    /// Its page at claude.ai, for a session that was connected there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
}

/// A place whose sessions could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentSessionFailure {
    pub location: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentSessionListParams {
    /// Answers at once with what was read so far, and reads again in the
    /// background when that is old. Waits for every place when false.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub at_once: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentSessionMarkParams {
    pub agent: String,
    pub session_id: String,
    pub location: String,
    /// Leaves it as it is when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    /// Hides that it stopped, until it goes on. Leaves it as it is when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentSessionOpenParams {
    pub agent: String,
    pub session_id: String,
    pub location: String,
    #[serde(default)]
    pub focus: bool,
}
