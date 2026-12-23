//! Additive methods that ask an agent what it decided without its user, and
//! send the user's answers back.
use serde::{Deserialize, Serialize};

/// Where one question to an agent stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssumptionsState {
    /// The agent was asked, or will be once it is idle.
    Asking,
    /// The agent waits for its user before it can answer.
    NeedsInput,
    /// The agent answered; the user has not.
    Ready,
    /// The user's answers went to the agent.
    Answered,
    /// The agent gave no answer.
    Failed,
    /// A state a newer server adds.
    #[serde(other)]
    Unknown,
}

/// The newest question of one agent, without what the agent wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AssumptionsInfo {
    /// The task that asked; `t_<n>`.
    pub task_id: String,
    pub pane_id: String,
    pub state: AssumptionsState,
    /// How many items the agent wrote.
    pub count: usize,
    /// Why the agent gave no answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One thing the agent decided, or left undecided, without its user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Assumption {
    pub decided: String,
    /// Where the user's messages say it, or that they do not.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub basis: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub if_wrong: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AssumptionsAnswer {
    #[serde(flatten)]
    pub info: AssumptionsInfo,
    /// The one that costs most if it is wrong comes first.
    pub items: Vec<Assumption>,
    /// What the agent wrote, when no item could be read from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AssumptionsAskParams {
    pub pane_id: String,
    /// Allow `agent.assumptions.*` to write to the agent detected in an ssh or
    /// container pane, as long as its connection lasts. Without it such a pane
    /// is refused with `agent_off_host_undeclared`. Nothing else may write to
    /// the agent; `pane.declare_agent` allows that.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub allow_off_host: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AssumptionsTarget {
    pub task_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssumptionVerdict {
    Right,
    Wrong,
}

/// The user's answer to one item. A verdict, a text, or both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AssumptionReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<AssumptionVerdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AssumptionsReplyParams {
    pub task_id: String,
    /// One for each item, in the order of the items.
    pub replies: Vec<AssumptionReply>,
    /// As in `agent.assumptions.ask`.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub allow_off_host: bool,
}
