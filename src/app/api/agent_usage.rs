use crate::agent_usage::{UsageAgent, UsageWindow};
use crate::api::schema::{
    AgentReportUsageParams, AgentUsageInfo, AgentUsageWindowInfo, ResponseResult,
};
use crate::app::App;

use super::responses::{encode_error, encode_success};

impl App {
    pub(super) fn handle_agent_usage(&mut self, id: String) -> String {
        let accounts = self
            .agent_usage_rows()
            .into_iter()
            .map(|row| AgentUsageInfo {
                agent: row.agent.label().to_owned(),
                account_label: row.label,
                account_id: row.account_id,
                locations: row.places.iter().map(|place| place.location_id()).collect(),
                windows: row
                    .windows
                    .into_iter()
                    .map(|window| AgentUsageWindowInfo {
                        window_minutes: window.minutes,
                        used_percent: window.used_percent,
                        resets_at: window.resets_at,
                    })
                    .collect(),
            })
            .collect();
        encode_success(id, ResponseResult::AgentUsage { accounts })
    }

    pub(super) fn handle_agent_report_usage(
        &mut self,
        id: String,
        params: AgentReportUsageParams,
    ) -> String {
        let Some(agent) = UsageAgent::parse(&params.agent) else {
            return encode_error(
                id,
                "invalid_agent",
                format!("agent {} has no usage herdr can show", params.agent),
            );
        };
        let Some((ws_idx, pane_id)) = self.parse_pane_id(&params.pane_id) else {
            return encode_error(
                id,
                "pane_not_found",
                format!("pane {} not found", params.pane_id),
            );
        };
        let Some(place) = self.pane_usage_place(ws_idx, pane_id) else {
            return encode_error(
                id,
                "pane_not_found",
                format!("pane {} not found", params.pane_id),
            );
        };
        let windows = params
            .windows
            .into_iter()
            .map(|window| UsageWindow {
                minutes: window.window_minutes,
                used_percent: window.used_percent.min(100),
                resets_at: window.resets_at,
            })
            .collect();
        self.apply_reported_usage(place, agent, windows);
        encode_success(id, ResponseResult::Ok {})
    }
}

#[cfg(test)]
mod tests;
