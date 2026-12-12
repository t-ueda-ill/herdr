//! `[notify]`: tell an outside service when an agent needs you or finishes.

use serde::Deserialize;

/// Sends a POST to a webhook when an agent waits for input or finishes,
/// so the event reaches you away from the terminal. Read again on config
/// reload.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct NotifyConfig {
    /// Address that receives the POST, `https://` or `http://`. Empty sends
    /// nothing. Default: empty.
    pub webhook_url: String,
    /// Name of an environment variable of the server that holds the address,
    /// so the address can stay out of the config file. When the variable is
    /// set and not empty it wins over `webhook_url`. Default: empty.
    pub webhook_url_env: String,
    /// Body of the POST: `json` (herdr's own fields), `slack` (`{"text": ...}`,
    /// for Slack incoming webhooks and compatible services) or `ntfy` (plain
    /// text with a title, for ntfy topics). Default: "json".
    pub format: NotifyFormat,
    /// Agent states that send: `blocked` (waits for your input) and `done`
    /// (finished and not looked at yet). Default: ["blocked", "done"].
    pub on: Vec<NotifyStatus>,
    /// When to send: `away` (no client shows this server in a focused
    /// terminal), `detached` (no client attached) or `always`.
    /// Default: "away".
    pub when: NotifyWhen,
    /// Shortest time between two messages for the same pane and state, in
    /// seconds. Default: 60.
    pub min_interval_seconds: u64,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            webhook_url: String::new(),
            webhook_url_env: String::new(),
            format: NotifyFormat::default(),
            on: vec![NotifyStatus::Blocked, NotifyStatus::Done],
            when: NotifyWhen::default(),
            min_interval_seconds: DEFAULT_NOTIFY_MIN_INTERVAL_SECONDS,
        }
    }
}

const DEFAULT_NOTIFY_MIN_INTERVAL_SECONDS: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NotifyFormat {
    #[default]
    Json,
    Slack,
    Ntfy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifyStatus {
    Blocked,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NotifyWhen {
    #[default]
    Away,
    Detached,
    Always,
}

impl NotifyConfig {
    /// The address to send to, read from `webhook_url_env` first. `None`
    /// sends nothing: no address, or one that is not a plain http(s) URL.
    pub fn resolved_url(&self) -> Option<String> {
        self.resolved_url_with(|name| std::env::var(name).ok())
    }

    fn resolved_url_with(&self, env: impl Fn(&str) -> Option<String>) -> Option<String> {
        let from_env = (!self.webhook_url_env.trim().is_empty())
            .then(|| env(self.webhook_url_env.trim()))
            .flatten()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let url = from_env.unwrap_or_else(|| self.webhook_url.trim().to_owned());
        (!url.is_empty() && webhook_url_is_valid(&url)).then_some(url)
    }

    /// Problems worth showing; never repeats the address, which may hold a
    /// secret token.
    pub fn diagnostics(&self) -> Vec<String> {
        self.diagnostics_with(|name| std::env::var(name).ok())
    }

    fn diagnostics_with(&self, env: impl Fn(&str) -> Option<String>) -> Vec<String> {
        let mut diagnostics = Vec::new();
        let url = self.webhook_url.trim();
        if !url.is_empty() && !webhook_url_is_valid(url) {
            diagnostics.push(
                "notify.webhook_url must start with https:// or http:// and hold no spaces; sending no notifications"
                    .into(),
            );
        }
        let env_name = self.webhook_url_env.trim();
        if !env_name.is_empty() {
            if let Some(value) = env(env_name).filter(|value| !value.trim().is_empty()) {
                if !webhook_url_is_valid(value.trim()) {
                    diagnostics.push(format!(
                        "notify.webhook_url_env: {env_name} must hold an https:// or http:// address; sending no notifications"
                    ));
                }
            }
        }
        diagnostics
    }
}

fn webhook_url_is_valid(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty())
        && !url
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '"' || ch == '\\')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(url: &str, env_name: &str) -> NotifyConfig {
        NotifyConfig {
            webhook_url: url.into(),
            webhook_url_env: env_name.into(),
            ..NotifyConfig::default()
        }
    }

    #[test]
    fn defaults_send_nothing_until_an_address_is_set() {
        let default = NotifyConfig::default();
        assert_eq!(default.resolved_url_with(|_| None), None);
        assert_eq!(default.on, vec![NotifyStatus::Blocked, NotifyStatus::Done]);
        assert_eq!(default.when, NotifyWhen::Away);
        assert_eq!(default.format, NotifyFormat::Json);
        assert!(default.diagnostics_with(|_| None).is_empty());
    }

    #[test]
    fn environment_variable_wins_over_the_config_address() {
        let config = config("https://example.invalid/a", "HOOK");
        let env = |name: &str| (name == "HOOK").then(|| " https://example.invalid/b ".to_owned());
        assert_eq!(
            config.resolved_url_with(env).as_deref(),
            Some("https://example.invalid/b")
        );
        let empty_env = |_: &str| Some(String::new());
        assert_eq!(
            config.resolved_url_with(empty_env).as_deref(),
            Some("https://example.invalid/a")
        );
    }

    #[test]
    fn only_plain_http_addresses_are_used_and_diagnostics_hide_them() {
        for bad in [
            "file:///etc/passwd",
            "https://",
            "https://example.invalid/a b",
            "https://example.invalid/\"x",
            "ftp://example.invalid",
        ] {
            let config = config(bad, "");
            assert_eq!(config.resolved_url_with(|_| None), None, "{bad}");
            let diagnostics = config.diagnostics_with(|_| None);
            assert_eq!(diagnostics.len(), 1, "{bad}");
            if bad.len() > "https://".len() {
                assert!(!diagnostics[0].contains(bad), "{bad}");
            }
        }
        let env_config = config("", "HOOK");
        let diagnostics = env_config.diagnostics_with(|_| Some("token-in-plain-text".to_owned()));
        assert_eq!(diagnostics.len(), 1);
        assert!(!diagnostics[0].contains("token-in-plain-text"));
        assert!(config("HTTPS://example.invalid/x", "")
            .resolved_url_with(|_| None)
            .is_some());
    }

    #[test]
    fn config_check_and_startup_report_a_bad_address_once() {
        let config = crate::config::Config {
            notify: config("ftp://example.invalid", ""),
            ..crate::config::Config::default()
        };
        let notify_diagnostics: Vec<_> = config
            .collect_diagnostics()
            .into_iter()
            .filter(|diagnostic| diagnostic.starts_with("notify."))
            .collect();
        assert_eq!(notify_diagnostics.len(), 1, "{notify_diagnostics:?}");
    }
}
