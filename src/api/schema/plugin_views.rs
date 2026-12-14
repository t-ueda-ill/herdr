//! Plugin views and layouts: what a plugin gives a client to draw. A view's
//! command prints a [`PluginViewContent`] as JSON; the server keeps the last
//! one and clients read it with `plugin.view.read`.

use serde::{Deserialize, Serialize};

/// The version of the JSON a view command prints.
pub const PLUGIN_VIEW_SCHEMA: u32 = 1;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginViewKind {
    #[default]
    List,
    Markdown,
    /// A kind a newer server knows; an older client shows it cannot draw it.
    #[serde(other)]
    Unknown,
}

/// What a view shows, as its command printed it with `"schema": 1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginViewContent {
    List {
        #[serde(default)]
        items: Vec<PluginViewItem>,
    },
    Markdown {
        #[serde(default)]
        text: String,
    },
    /// A kind a newer plugin printed; a client says it cannot draw it.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewItem {
    /// Names the item to `plugin.view.select`; unique in the view.
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginViewTone>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginViewTone {
    Ok,
    Warn,
    Bad,
    Dim,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginViewState {
    /// Nobody read it lately; its command does not run.
    Idle,
    Running,
    Ready,
    /// The last run failed; the content before it stays.
    Failed,
    #[serde(other)]
    Unknown,
}

/// `view` is `<plugin.id>.<view.id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewReadParams {
    pub view: String,
    /// The revision the client has; the content is left out while it is
    /// still the latest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewSnapshot {
    pub view: String,
    pub title: String,
    pub kind: PluginViewKind,
    /// Goes up each time the content or the error changes.
    pub revision: u64,
    pub state: PluginViewState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<PluginViewContent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refreshed_unix_ms: Option<u64>,
    /// Whether choosing an item runs an action.
    #[serde(default)]
    pub selectable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewSelectParams {
    pub view: String,
    pub item_id: String,
    /// The revision the user chose from; a newer one refuses the choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

/// `layout` is `<plugin.id>.<layout.id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginLayoutReadParams {
    pub layout: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginLayoutInfo {
    pub layout: String,
    pub plugin_id: String,
    pub title: String,
}

/// Reads what a view command printed. Why a separate schema check: a newer
/// plugin's output must say it is newer instead of drawing half of it.
pub fn parse_plugin_view_output(stdout: &str) -> Result<PluginViewContent, String> {
    let value: serde_json::Value =
        serde_json::from_str(stdout.trim()).map_err(|err| format!("output is not JSON: {err}"))?;
    match value.get("schema").and_then(serde_json::Value::as_u64) {
        Some(schema) if schema == u64::from(PLUGIN_VIEW_SCHEMA) => {}
        Some(schema) => {
            return Err(format!(
                "output schema {schema} is not {PLUGIN_VIEW_SCHEMA}; update herdr"
            ))
        }
        None => return Err(format!("output needs \"schema\": {PLUGIN_VIEW_SCHEMA}")),
    }
    let content: PluginViewContent =
        serde_json::from_value(value).map_err(|err| format!("output does not read: {err}"))?;
    // Why refused: a choice names its item by id, and a repeated one would
    // hand the action another item.
    if let PluginViewContent::List { items } = &content {
        let mut seen = std::collections::HashSet::new();
        if let Some(item) = items.iter().find(|item| !seen.insert(item.id.as_str())) {
            return Err(format!("item id `{}` is used twice", item.id));
        }
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_reads_with_its_items() {
        let content = parse_plugin_view_output(
            r##"{"schema":1,"kind":"list","items":[{"id":"158","label":"#158","badge":"CI","tone":"ok"}]}"##,
        );
        assert_eq!(
            content,
            Ok(PluginViewContent::List {
                items: vec![PluginViewItem {
                    id: "158".into(),
                    label: "#158".into(),
                    detail: None,
                    badge: Some("CI".into()),
                    tone: Some(PluginViewTone::Ok),
                }]
            })
        );
    }

    #[test]
    fn markdown_reads_as_text() {
        assert_eq!(
            parse_plugin_view_output("{\"schema\":1,\"kind\":\"markdown\",\"text\":\"# Hi\"}\n"),
            Ok(PluginViewContent::Markdown {
                text: "# Hi".into()
            })
        );
    }

    #[test]
    fn a_newer_kind_or_tone_reads_as_unknown() {
        assert_eq!(
            parse_plugin_view_output("{\"schema\":1,\"kind\":\"chart\",\"points\":[]}"),
            Ok(PluginViewContent::Unknown)
        );
        let item: PluginViewItem =
            serde_json::from_str(r#"{"id":"a","label":"a","tone":"sparkle"}"#).expect("item");
        assert_eq!(item.tone, Some(PluginViewTone::Unknown));
    }

    #[test]
    fn output_without_the_schema_or_with_a_newer_one_is_refused() {
        assert!(parse_plugin_view_output("{\"kind\":\"list\"}")
            .is_err_and(|err| err.contains("\"schema\": 1")));
        assert!(parse_plugin_view_output("{\"schema\":2,\"kind\":\"list\"}")
            .is_err_and(|err| err.contains("schema 2")));
        assert!(parse_plugin_view_output("not json").is_err());
        assert!(parse_plugin_view_output(
            r#"{"schema":1,"kind":"list","items":[{"id":"a","label":"1"},{"id":"a","label":"2"}]}"#
        )
        .is_err_and(|err| err.contains("used twice")));
    }
}
