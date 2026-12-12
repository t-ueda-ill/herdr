#[derive(Clone, Copy)]
pub(crate) enum ConfigEdit<'a> {
    Theme(&'a str),
    StatusIndicators(super::StatusIndicatorStyle),
    Sound(bool),
    ToastDelivery(super::ToastDelivery),
    AgentsLayout(super::AgentsSidebarLayout),
    AgentUsageStyle(crate::protocol::UsageStyle),
}

impl ConfigEdit<'_> {
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Theme(_) => "theme",
            Self::StatusIndicators(_) => "status indicators",
            Self::Sound(_) => "sound setting",
            Self::ToastDelivery(_) => "toast setting",
            Self::AgentsLayout(_) => "agents layout",
            Self::AgentUsageStyle(_) => "agent usage style",
        }
    }

    /// Whether the server reads this setting, so saving it must reload the
    /// server's config too. The agents layout and the usage style are
    /// drawn by the client only.
    pub(crate) fn reloads_server(self) -> bool {
        !matches!(self, Self::AgentsLayout(_) | Self::AgentUsageStyle(_))
    }

    pub(crate) fn apply(self, content: &str) -> String {
        match self {
            Self::Theme(name) => {
                let content =
                    super::upsert_section_value(content, "theme", "name", &format!("\"{name}\""));
                super::upsert_section_bool(&content, "theme", "auto_switch", false)
            }
            Self::StatusIndicators(style) => super::upsert_section_value(
                content,
                "ui",
                "status_indicators",
                &format!("\"{}\"", style.as_str()),
            ),
            Self::Sound(enabled) => {
                super::upsert_section_bool(content, "ui.sound", "enabled", enabled)
            }
            Self::ToastDelivery(delivery) => {
                let value = match delivery {
                    super::ToastDelivery::Off => "\"off\"",
                    super::ToastDelivery::Herdr => "\"herdr\"",
                    super::ToastDelivery::Terminal => "\"terminal\"",
                    super::ToastDelivery::System => "\"system\"",
                };
                let content = super::upsert_section_value(content, "ui.toast", "delivery", value);
                super::remove_section_key(&content, "ui.toast", "enabled")
            }
            Self::AgentsLayout(layout) => {
                let value = match layout {
                    super::AgentsSidebarLayout::Nested => "\"nested\"",
                    super::AgentsSidebarLayout::Panel => "\"panel\"",
                };
                super::upsert_section_value(content, "ui.sidebar.agents", "layout", value)
            }
            Self::AgentUsageStyle(style) => super::upsert_section_value(
                content,
                "ui",
                "agent_usage_style",
                &format!("\"{}\"", style.as_str()),
            ),
        }
    }
}

pub(crate) fn update_file_at(
    path: &std::path::Path,
    description: &str,
    update: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    try_update_file_at(path, description, update)
}

/// Reads `path` once and writes what `update` makes of that same content,
/// or nothing when `update` refuses it.
fn try_update_file_at(
    path: &std::path::Path,
    description: &str,
    update: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create config directory: {error}"))?;
    }
    let content = match super::io::read_optional_config(path) {
        Ok(Some(content)) => content,
        Ok(None) => String::new(),
        Err(error) => {
            return Err(format!(
                "failed to read config before saving {description}: {error}"
            ));
        }
    };
    let updated = update(&content)?;
    std::fs::write(path, updated).map_err(|error| format!("failed to save {description}: {error}"))
}

pub(crate) fn write_edit(edit: ConfigEdit<'_>) -> Result<(), String> {
    write_edit_at(&super::config_path(), edit)
}

/// Why the check sits inside the one read: checking a separate read would
/// let a file replaced in between be written unchecked.
fn write_edit_at(path: &std::path::Path, edit: ConfigEdit<'_>) -> Result<(), String> {
    try_update_file_at(path, edit.description(), |content| {
        checked_edit(edit, content)
    })
}

/// `edit` applied to `content`, refused when it would turn valid TOML into
/// invalid TOML. Why: the edits work line by line, and overwriting a config
/// the server could read with one it cannot is worse than not saving.
fn checked_edit(edit: ConfigEdit<'_>, content: &str) -> Result<String, String> {
    let edited = edit.apply(content);
    let was_valid = toml::from_str::<toml::Value>(content).is_ok();
    if was_valid && toml::from_str::<toml::Value>(&edited).is_err() {
        return Err(format!(
            "could not save {}: editing config.toml would make it invalid; set it by hand",
            edit.description()
        ));
    }
    Ok(edited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agents_layout_edit_keeps_the_other_agent_settings() {
        let content = "[ui.sidebar.agents]\nrow_gap = 0\n\n[ui]\nsound.enabled = true\n";
        let edited =
            ConfigEdit::AgentsLayout(crate::config::AgentsSidebarLayout::Panel).apply(content);
        let config: crate::config::Config = toml::from_str(&edited).unwrap();
        assert_eq!(
            config.ui.sidebar.agents.layout,
            crate::config::AgentsSidebarLayout::Panel
        );
        assert_eq!(config.ui.sidebar.agents.row_gap, 0);

        let back =
            ConfigEdit::AgentsLayout(crate::config::AgentsSidebarLayout::Nested).apply(&edited);
        let config: crate::config::Config = toml::from_str(&back).unwrap();
        assert_eq!(
            config.ui.sidebar.agents.layout,
            crate::config::AgentsSidebarLayout::Nested
        );
    }

    #[test]
    fn a_refused_edit_leaves_the_file_as_it_was() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-config-refused-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let content = "[ui.sidebar]\nagents = { row_gap = 0 }\n";
        std::fs::write(&path, content).unwrap();

        let refused = write_edit_at(
            &path,
            ConfigEdit::AgentsLayout(crate::config::AgentsSidebarLayout::Panel),
        );
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(dir);

        assert!(refused.is_err());
        assert_eq!(written, content);
    }

    #[test]
    fn the_usage_style_edit_writes_the_ui_key() {
        let content = "[ui]\nsound.enabled = true\n";
        let edited = ConfigEdit::AgentUsageStyle(crate::protocol::UsageStyle::Pace).apply(content);
        let config: crate::config::Config = toml::from_str(&edited).unwrap();
        assert_eq!(
            config.ui.agent_usage_style,
            crate::protocol::UsageStyle::Pace
        );
        assert!(config.ui.sound.enabled);
    }

    #[test]
    fn only_settings_the_server_reads_reload_it() {
        assert!(ConfigEdit::Sound(true).reloads_server());
        assert!(!ConfigEdit::AgentUsageStyle(crate::protocol::UsageStyle::Bar).reloads_server());
        assert!(
            !ConfigEdit::AgentsLayout(crate::config::AgentsSidebarLayout::Panel).reloads_server()
        );
    }

    #[test]
    fn an_edit_that_would_break_a_valid_config_is_refused() {
        // A key inside an inline table is out of the line editor's reach, so
        // adding the section again would define the table twice.
        let content = "[ui.sidebar]\nagents = { row_gap = 0 }\n";
        let error = checked_edit(
            ConfigEdit::AgentsLayout(crate::config::AgentsSidebarLayout::Panel),
            content,
        )
        .unwrap_err();
        assert!(error.contains("agents layout"), "{error}");
        assert!(checked_edit(ConfigEdit::Sound(false), "").is_ok());
    }

    #[test]
    fn the_agents_layout_edit_adds_its_section_to_an_empty_config() {
        let edited = ConfigEdit::AgentsLayout(crate::config::AgentsSidebarLayout::Panel).apply("");
        let config: crate::config::Config = toml::from_str(&edited).unwrap();
        assert_eq!(
            config.ui.sidebar.agents.layout,
            crate::config::AgentsSidebarLayout::Panel
        );
    }

    #[test]
    fn update_file_at_does_not_move_a_leading_bom_into_the_file() {
        let dir = std::env::temp_dir().join(format!("herdr-config-bom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            b"\xEF\xBB\xBF[terminal]\ndefault_shell = \"pwsh.exe\"\n",
        )
        .unwrap();

        update_file_at(&path, "onboarding setting", |content| {
            Ok(crate::config::upsert_top_level_bool(
                content,
                "onboarding",
                false,
            ))
        })
        .unwrap();

        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(dir);

        assert!(
            !written.contains('\u{feff}'),
            "unexpected BOM in {written:?}"
        );
        assert!(
            toml::from_str::<toml::Value>(&written).is_ok(),
            "written config is not valid TOML: {written:?}"
        );
    }
}
