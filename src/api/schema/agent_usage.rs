//! Additive methods for the agents' rate-limit usage: what the server knows
//! per account, and a pane's agent reporting its own.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentUsageWindowInfo {
    /// 300 for the 5h window, 10080 for the 1w window.
    pub window_minutes: u32,
    /// 0 to 100.
    pub used_percent: u8,
    /// Unix epoch seconds.
    pub resets_at: i64,
}

/// One account of one agent kind. Only accounts with a running agent are
/// listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentUsageInfo {
    /// `claude` or `codex`.
    pub agent: String,
    /// The configured name, else the start of the account's email or id.
    pub account_label: String,
    /// The key for `[agent_usage] account_labels`. Absent until herdr has
    /// read the account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Where this account's agents run, as `agent list --location` takes.
    pub locations: Vec<String>,
    pub windows: Vec<AgentUsageWindowInfo>,
}

/// Usage the agent in `pane_id` read itself, such as Claude's statusline
/// input. The account is the one herdr found where that pane runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentReportUsageParams {
    pub pane_id: String,
    /// `claude` or `codex`.
    pub agent: String,
    pub windows: Vec<AgentUsageWindowInfo>,
}
