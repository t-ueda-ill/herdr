//! The window's own preferences, kept apart from the server's
//! configuration: they belong to this desktop, not to the machines.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    #[default]
    TopRight,
    BottomRight,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    /// Where notifications show.
    pub toast_corner: Corner,
    /// Whether a bell tints the terminal.
    pub bell_tint: bool,
    /// Whether a bell or notification asks for attention when the window
    /// is behind others.
    pub attention: bool,
    /// Whether a notification also goes to the desktop's own list while
    /// the window is behind others.
    pub desktop_notifications: bool,
    /// Whether the first-run card has been closed.
    pub onboarded: bool,
    /// Release versions whose notes were closed, so they open by themselves
    /// only after the next update.
    pub seen_release_notes: Vec<String>,
    /// Whether documents edit with vim's keys.
    pub vim_mode: bool,
    /// Whether the window looks for a newer herdr-gpui.
    pub update_check: bool,
    /// The version the user put off, not offered again.
    pub skipped_update: Option<String>,
    /// The notes of the update just installed, shown once it runs.
    pub update_notes: Option<UpdateNotes>,
    /// Families tried in order for the terminal, before the platform's own.
    pub font_families: Vec<String>,
    pub font_size: Option<f32>,
    /// Fonts tried first for characters the terminal's font lacks.
    pub fallback_fonts: Vec<String>,
    /// How files open, as rules read by `open_with::rules`. Kept as written
    /// so one bad rule does not throw away the others or the rest of the
    /// preferences.
    #[serde(deserialize_with = "any_list", skip_serializing_if = "Vec::is_empty")]
    pub open_with: Vec<serde_json::Value>,
    /// How agent usage shows; a click on its heading steps through them.
    #[serde(deserialize_with = "or_default")]
    pub usage_style: herdr::protocol::UsageStyle,
    /// The layout drawn; none is the built-in one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// Sizes dragged in each layout, by node id.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub layout_sizes: std::collections::BTreeMap<String, std::collections::BTreeMap<String, f32>>,
    /// Content searches saved under a name, and the recent ones.
    #[serde(
        deserialize_with = "or_default",
        skip_serializing_if = "herdr::api::search::SearchMemory::is_empty"
    )]
    pub search_memory: herdr::api::search::SearchMemory,
}

/// The value, or its default when it does not read, such as a style a
/// newer window saved.
fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// A list, or nothing when the value is not one.
fn any_list<'de, D>(deserializer: D) -> Result<Vec<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items,
        _ => Vec::new(),
    })
}

/// Release notes kept across the restart that installs them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateNotes {
    pub version: String,
    pub body: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            toast_corner: Corner::TopRight,
            bell_tint: true,
            attention: true,
            desktop_notifications: true,
            onboarded: false,
            seen_release_notes: Vec::new(),
            vim_mode: true,
            update_check: true,
            skipped_update: None,
            update_notes: None,
            font_families: Vec::new(),
            font_size: None,
            fallback_fonts: Vec::new(),
            open_with: Vec::new(),
            usage_style: herdr::protocol::UsageStyle::Clock,
            layout: None,
            layout_sizes: std::collections::BTreeMap::new(),
            search_memory: herdr::api::search::SearchMemory::default(),
        }
    }
}

impl Settings {
    /// Whether a notification also goes to the desktop's own list.
    pub fn sends_to_desktop(&self, window_active: bool) -> bool {
        self.desktop_notifications && !window_active
    }
}

/// Where the preferences live: the platform's per-user configuration
/// folder. Why not herdr's own: these are the window's, and a Windows
/// window has no herdr configuration of its own.
pub fn path() -> Option<std::path::PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(std::path::PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".config"))
            })
    }?;
    Some(base.join("herdr-gpui").join("settings.json"))
}

/// The saved preferences, or the defaults when there are none or they do
/// not read.
pub fn load_from(path: &std::path::Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_to(path: &std::path::Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
    std::fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_and_missing_ones_take_defaults() {
        let dir = std::env::temp_dir().join(format!("herdr-gpui-settings-{}", std::process::id()));
        let file = dir.join("settings.json");
        assert_eq!(load_from(&file), Settings::default());
        let changed = Settings {
            theme: Theme::Light,
            toast_corner: Corner::BottomRight,
            bell_tint: false,
            attention: false,
            desktop_notifications: false,
            onboarded: true,
            seen_release_notes: vec!["1.0".into()],
            vim_mode: false,
            update_check: false,
            skipped_update: Some("0.9.518".into()),
            update_notes: Some(UpdateNotes {
                version: "0.9.518".into(),
                body: "notes".into(),
            }),
            font_families: vec!["HackGen Console".into(), "Consolas".into()],
            font_size: Some(15.5),
            fallback_fonts: vec!["BIZ UDGothic".into()],
            open_with: vec![serde_json::json!({"pattern": "*.pdf", "open": "app"})],
            usage_style: herdr::protocol::UsageStyle::Pace,
            layout: Some("wide".into()),
            layout_sizes: [("wide".to_string(), [("rail".to_string(), 312.5)].into())].into(),
            search_memory: {
                let mut memory = herdr::api::search::SearchMemory::default();
                let todo = herdr::api::search::SearchConditions {
                    query: "TODO".into(),
                    regex: true,
                    ..Default::default()
                };
                memory.save("todos", &todo);
                memory.remember(&todo);
                memory
            },
        };
        save_to(&file, &changed).unwrap();
        assert_eq!(load_from(&file), changed);
        std::fs::write(&file, r#"{"theme":"light"}"#).unwrap();
        let partial = load_from(&file);
        assert_eq!(partial.theme, Theme::Light);
        assert!(partial.bell_tint, "a missing field takes its default");
        assert!(partial.vim_mode, "the editor starts in vim mode");
        assert!(partial.update_check, "updates are looked for by default");
        std::fs::write(&file, r#"{"theme":"light","open_with":{"x":1}}"#).unwrap();
        let odd = load_from(&file);
        assert_eq!(
            odd.theme,
            Theme::Light,
            "a malformed open_with keeps the rest"
        );
        assert!(odd.open_with.is_empty());
        std::fs::write(&file, r#"{"theme":"light","search_memory":"x"}"#).unwrap();
        let odd = load_from(&file);
        assert_eq!(
            odd.theme,
            Theme::Light,
            "a malformed search_memory keeps the rest"
        );
        assert!(odd.search_memory.is_empty());
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(load_from(&file), Settings::default());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_notification_reaches_the_desktop_only_while_the_window_is_behind() {
        let on = Settings::default();
        assert!(on.sends_to_desktop(false));
        assert!(!on.sends_to_desktop(true));
        let off = Settings {
            desktop_notifications: false,
            ..Settings::default()
        };
        assert!(!off.sends_to_desktop(false));
    }

    #[test]
    fn an_unknown_usage_style_keeps_the_other_preferences() {
        let settings: Settings =
            serde_json::from_str(r#"{"vim_mode": false, "usage_style": "sparkline"}"#).unwrap();

        assert!(!settings.vim_mode);
        assert_eq!(settings.usage_style, herdr::protocol::UsageStyle::Clock);
    }
}
