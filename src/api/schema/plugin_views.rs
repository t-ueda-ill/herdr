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
    /// A list whose items nest under others and fold.
    Tree,
    /// A row of buttons.
    Buttons,
    /// One picture, or frames shown in turn.
    Image,
    /// Columns of cards.
    Board,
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
    Tree {
        #[serde(default)]
        items: Vec<PluginViewItem>,
    },
    Buttons {
        #[serde(default)]
        items: Vec<PluginViewItem>,
    },
    Image {
        #[serde(default)]
        frames: Vec<PluginViewFrame>,
        /// Milliseconds each frame shows; frames do not turn without it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame_ms: Option<u32>,
        #[serde(default)]
        fit: PluginViewFit,
        /// Parts of the picture a click chooses, like items of a list.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hotspots: Vec<PluginViewHotspot>,
    },
    /// Columns side by side, each a list of cards.
    Board {
        #[serde(default)]
        columns: Vec<PluginViewColumn>,
    },
    /// A kind a newer plugin printed; a client says it cannot draw it.
    #[serde(other)]
    Unknown,
}

/// One column of a board.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewColumn {
    /// Names the column a card is dropped in, as `move_to.parent_id`;
    /// unique among the columns.
    pub id: String,
    pub title: String,
    /// Drawn after the title; the number of cards when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginViewTone>,
    /// Drawn when the column holds no card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty: Option<String>,
    #[serde(default)]
    pub items: Vec<PluginViewItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewItem {
    /// Names the item to `plugin.view.select`; unique in the view, children
    /// included.
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginViewTone>,
    /// More badges after `badge`, each with its own tone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<PluginViewBadge>,
    /// A heading drawn above the item when it differs from the one before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// A short glyph drawn before the label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// `#rrggbb` for the item's mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Items under this one in a tree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<PluginViewItem>,
    /// Whether a tree shows the children folded until the user opens them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collapsed: Option<bool>,
    /// The action a choice runs instead of `on_select`; it must be
    /// `on_select` or one of the view's `menu` actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// A command the client runs itself instead of asking the server, such
    /// as `layout:<name>` or `overlay:<id>`; the server never reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// How far along the item is, from 0 to 1, drawn as a bar under a
    /// board card's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    /// A muted last line of a board card, such as the command running now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
}

// Why by hand: `progress` is a float, and the parser refuses NaN, so the
// equality stays total.
impl Eq for PluginViewItem {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewBadge {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginViewTone>,
}

/// One picture: SVG text, or PNG bytes in base64, and the same picture as
/// lines of text for a terminal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewFrame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub png: Option<String>,
    /// The picture drawn in characters, lines split by `\n`; the terminal
    /// client shows it in place of the picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginViewFit {
    /// The whole picture shows, with bands where the shapes differ.
    #[default]
    Contain,
    /// The picture fills the view and its edges are cut.
    Cover,
    /// The picture is stretched to the view, so hotspots land where they
    /// were drawn.
    Fill,
    #[serde(other)]
    Unknown,
}

/// A part of the view a click chooses, in fractions of the view's width and
/// height from its top left, so it holds at any size. With `fit = "fill"`
/// these are the picture's own fractions too.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewHotspot {
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Eq for PluginViewHotspot {}

/// One item a choice can name, borrowed: a list or tree item, or a hotspot.
enum Choice<'a> {
    Item(&'a PluginViewItem),
    Hotspot(&'a PluginViewHotspot),
}

impl<'a> Choice<'a> {
    fn id(&self) -> &'a str {
        match self {
            Choice::Item(item) => &item.id,
            Choice::Hotspot(spot) => &spot.id,
        }
    }

    /// The item as an action receives it. Why without its children: the
    /// action acts on the one item chosen.
    fn to_item(&self) -> PluginViewItem {
        match self {
            Choice::Item(item) => PluginViewItem {
                children: Vec::new(),
                ..(*item).clone()
            },
            Choice::Hotspot(spot) => PluginViewItem {
                id: spot.id.clone(),
                label: spot.label.clone(),
                ..PluginViewItem::default()
            },
        }
    }
}

impl PluginViewContent {
    /// Walks every item a choice can name, children and hotspots included,
    /// in drawing order, without copying them.
    fn each_choice<'a>(&'a self, mut each: impl FnMut(Choice<'a>)) {
        fn walk<'a>(items: &'a [PluginViewItem], each: &mut impl FnMut(Choice<'a>)) {
            for item in items {
                each(Choice::Item(item));
                walk(&item.children, each);
            }
        }
        match self {
            PluginViewContent::List { items }
            | PluginViewContent::Tree { items }
            | PluginViewContent::Buttons { items } => walk(items, &mut each),
            PluginViewContent::Image { hotspots, .. } => {
                hotspots.iter().for_each(|spot| each(Choice::Hotspot(spot)));
            }
            PluginViewContent::Board { columns } => {
                columns
                    .iter()
                    .for_each(|column| walk(&column.items, &mut each));
            }
            PluginViewContent::Markdown { .. } | PluginViewContent::Unknown => {}
        }
    }

    /// The id of the board column that holds the card `id`.
    pub fn column_of(&self, id: &str) -> Option<&str> {
        let PluginViewContent::Board { columns } = self else {
            return None;
        };
        columns
            .iter()
            .find(|column| column.items.iter().any(|item| item.id == id))
            .map(|column| column.id.as_str())
    }

    /// Every item a choice can name, each without its children.
    pub fn choices(&self) -> Vec<PluginViewItem> {
        let mut out = Vec::new();
        self.each_choice(|choice| out.push(choice.to_item()));
        out
    }

    /// The item a choice names, without its children.
    pub fn choice(&self, id: &str) -> Option<PluginViewItem> {
        let mut found = None;
        self.each_choice(|choice| {
            if found.is_none() && choice.id() == id {
                found = Some(choice.to_item());
            }
        });
        found
    }

    /// The first id named twice, if any.
    fn repeated_id(&self) -> Option<String> {
        let mut seen = std::collections::HashSet::new();
        let mut repeated = None;
        self.each_choice(|choice| {
            if repeated.is_none() && !seen.insert(choice.id()) {
                repeated = Some(choice.id().to_string());
            }
        });
        repeated
    }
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
    /// Actions a right click offers on an item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu: Vec<PluginViewMenuEntry>,
    /// Whether an item can be dragged onto another; the drop runs `on_move`.
    #[serde(default)]
    pub movable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewMenuEntry {
    pub action: String,
    pub title: String,
}

/// Where a dragged item was dropped: before `before_id`, or last under
/// `parent_id`, or last at the top.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewMoveTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginViewSelectParams {
    pub view: String,
    pub item_id: String,
    /// The revision the user chose from; a newer one refuses the choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// A `menu` action to run instead of the item's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Set when the item was dragged; runs `on_move`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_to: Option<PluginViewMoveTarget>,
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
    if let Some(id) = content.repeated_id() {
        return Err(format!("item id `{id}` is used twice"));
    }
    if let PluginViewContent::Board { columns } = &content {
        let mut seen = std::collections::HashSet::new();
        if let Some(column) = columns.iter().find(|column| !seen.insert(&column.id)) {
            return Err(format!("column id `{}` is used twice", column.id));
        }
    }
    let mut bad_progress = None;
    content.each_choice(|choice| {
        if let Choice::Item(item) = choice {
            let out = item
                .progress
                .is_some_and(|progress| !(0.0..=1.0).contains(&progress));
            if out && bad_progress.is_none() {
                bad_progress = Some(item.id.clone());
            }
        }
    });
    if let Some(id) = bad_progress {
        return Err(format!("item `{id}`: progress must be from 0 to 1"));
    }
    if let PluginViewContent::Image {
        frames, hotspots, ..
    } = &content
    {
        if let Some(index) = frames
            .iter()
            .position(|frame| frame.svg.is_some() == frame.png.is_some())
        {
            return Err(format!("frame {index} needs one of svg or png"));
        }
        if let Some(spot) = hotspots.iter().find(|spot| {
            let inside = |at: f32, len: f32| {
                at.is_finite() && len.is_finite() && at >= 0. && len > 0. && at + len <= 1.0001
            };
            !(inside(spot.x, spot.w) && inside(spot.y, spot.h))
        }) {
            return Err(format!(
                "hotspot `{}` must lie inside the picture (fractions 0 to 1)",
                spot.id
            ));
        }
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_reads_its_columns_and_finds_a_card_in_any_column() {
        let content = parse_plugin_view_output(
            r##"{"schema":1,"kind":"board","columns":[
              {"id":"needs","title":"Needs you","tone":"bad","items":[{"id":"a","label":"A","progress":0.5,"footer":"claude · 3m"}]},
              {"id":"done","title":"Done","count":"12","empty":"nothing yet","items":[]}
            ]}"##,
        )
        .expect("a board reads");
        let PluginViewContent::Board { columns } = &content else {
            panic!("a board: {content:?}");
        };
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0].tone, Some(PluginViewTone::Bad));
        assert_eq!(columns[1].count.as_deref(), Some("12"));
        assert_eq!(columns[1].empty.as_deref(), Some("nothing yet"));
        let card = content.choice("a").expect("the card is a choice");
        assert_eq!(card.progress, Some(0.5));
        assert_eq!(card.footer.as_deref(), Some("claude · 3m"));
        assert_eq!(content.choices().len(), 1);
        assert_eq!(content.column_of("a"), Some("needs"));
        assert_eq!(content.column_of("zz"), None);
    }

    #[test]
    fn a_board_refuses_a_card_or_column_id_used_twice_and_a_progress_outside_0_to_1() {
        let twice_card = parse_plugin_view_output(
            r#"{"schema":1,"kind":"board","columns":[
              {"id":"x","title":"X","items":[{"id":"a","label":"A"}]},
              {"id":"y","title":"Y","items":[{"id":"a","label":"A"}]}]}"#,
        );
        assert_eq!(twice_card, Err("item id `a` is used twice".to_string()));
        let twice_column = parse_plugin_view_output(
            r#"{"schema":1,"kind":"board","columns":[
              {"id":"x","title":"X","items":[]},{"id":"x","title":"Y","items":[]}]}"#,
        );
        assert_eq!(twice_column, Err("column id `x` is used twice".to_string()));
        let progress = parse_plugin_view_output(
            r#"{"schema":1,"kind":"list","items":[{"id":"a","label":"A","progress":1.5}]}"#,
        );
        assert_eq!(
            progress,
            Err("item `a`: progress must be from 0 to 1".to_string())
        );
    }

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
                    badge: Some("CI".into()),
                    tone: Some(PluginViewTone::Ok),
                    ..PluginViewItem::default()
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

    #[test]
    fn a_tree_nests_items_and_an_id_repeated_in_a_child_is_refused() {
        let content = parse_plugin_view_output(
            r#"{"schema":1,"kind":"tree","items":[{"id":"w","label":"web","section":"Needs you","badges":[{"text":"3","tone":"warn"}],"children":[{"id":"a","label":"claude","collapsed":true}]}]}"#,
        )
        .expect("tree reads");
        let ids: Vec<String> = content.choices().into_iter().map(|item| item.id).collect();
        assert_eq!(ids, vec!["w", "a"]);
        let err = parse_plugin_view_output(
            r#"{"schema":1,"kind":"tree","items":[{"id":"a","label":"x","children":[{"id":"a","label":"y"}]}]}"#,
        )
        .expect_err("repeated id");
        assert!(err.contains("used twice"), "{err}");
    }

    #[test]
    fn a_chosen_group_comes_without_its_children() {
        let content = parse_plugin_view_output(
            r#"{"schema":1,"kind":"tree","items":[{"id":"w","label":"web","children":[{"id":"a","label":"claude"}]}]}"#,
        )
        .expect("tree reads");
        let group = content.choice("w").expect("group is a choice");
        assert!(group.children.is_empty());
        assert_eq!(
            content.choice("a").map(|item| item.label),
            Some("claude".into())
        );
        assert!(content.choice("nope").is_none());
    }

    #[test]
    fn buttons_read_with_a_client_command_or_an_action() {
        let content = parse_plugin_view_output(
            r#"{"schema":1,"kind":"buttons","items":[{"id":"glass","label":"Glass","icon":"◐","client":"layout:example.glass"},{"id":"sync","label":"Sync","action":"sync"}]}"#,
        )
        .expect("buttons read");
        let choices = content.choices();
        assert_eq!(choices[0].client.as_deref(), Some("layout:example.glass"));
        assert_eq!(choices[1].action.as_deref(), Some("sync"));
    }

    #[test]
    fn an_image_needs_one_picture_per_frame_and_hotspots_inside_it() {
        let content = parse_plugin_view_output(
            r#"{"schema":1,"kind":"image","frame_ms":250,"fit":"cover","frames":[{"svg":"<svg/>"},{"png":"iVBORw0KGgo="}],"hotspots":[{"id":"fish-1","label":"claude","x":0.1,"y":0.2,"w":0.3,"h":0.3}]}"#,
        )
        .expect("image reads");
        assert_eq!(content.choices()[0].id, "fish-1");
        let err = parse_plugin_view_output(
            r#"{"schema":1,"kind":"image","frames":[{"svg":"<svg/>","png":"AA=="}]}"#,
        )
        .expect_err("two pictures in a frame");
        assert!(err.contains("one of svg or png"), "{err}");
        let err = parse_plugin_view_output(
            r#"{"schema":1,"kind":"image","frames":[{"svg":"<svg/>"}],"hotspots":[{"id":"h","x":0.8,"y":0,"w":0.5,"h":1}]}"#,
        )
        .expect_err("hotspot outside");
        assert!(err.contains("inside the picture"), "{err}");
    }
}
