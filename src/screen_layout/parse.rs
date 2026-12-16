//! Reading a layout file: TOML text into a checked [`Layout`].

use std::collections::BTreeMap;

use serde::Deserialize;

use super::model::{
    describe_from, Axis, Backdrop, Border, Command, Edges, FocusGroup, Fonts, KeyBinding, Layout,
    Length, Look, Node, NodeKind, Overlay, Paint, Side, Size, SlotOptions, TabStyle, Token,
    ViewRef, WindowLook,
};

/// Why not `f32` directly: TOML keeps `280` and `280.0` apart, and both
/// should mean the same size.
#[derive(Deserialize, Clone, Copy)]
#[serde(untagged)]
enum Num {
    Int(i64),
    Float(f64),
}

impl Num {
    fn get(self) -> f32 {
        match self {
            Num::Int(value) => value as f32,
            Num::Float(value) => value as f32,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLayout {
    title: Option<String>,
    #[serde(default)]
    colors: BTreeMap<String, String>,
    root: RawNode,
    #[serde(default)]
    overlays: Vec<RawOverlay>,
    #[serde(default)]
    keys: BTreeMap<String, String>,
    #[serde(default)]
    prefix_keys: BTreeMap<String, String>,
    fonts: Option<RawFonts>,
    window: Option<RawWindow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOverlay {
    id: String,
    title: Option<String>,
    width: Option<Num>,
    height: Option<Num>,
    root: RawNode,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFonts {
    ui: Option<String>,
    size: Option<Num>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWindow {
    background: Option<String>,
    opacity: Option<Num>,
    backdrop: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOptions {
    #[serde(default)]
    numbers: bool,
    #[serde(default)]
    vertical: Option<bool>,
    #[serde(default)]
    colors: Vec<String>,
    #[serde(default)]
    compact: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNode {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    title: Option<String>,
    size: Option<RawSize>,
    min: Option<RawLength>,
    max: Option<RawLength>,
    #[serde(default)]
    hidden: bool,
    view: Option<String>,
    #[serde(default)]
    children: Vec<RawNode>,
    active: Option<String>,
    #[serde(default)]
    tabs: bool,
    gap: Option<Num>,
    resizable: Option<bool>,
    background: Option<String>,
    border: Option<RawBorder>,
    radius: Option<Num>,
    padding: Option<RawPadding>,
    focus_group: Option<String>,
    icon: Option<String>,
    tab_style: Option<String>,
    tab_side: Option<String>,
    #[serde(default)]
    collapsible: bool,
    options: Option<RawOptions>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSize {
    px: Option<Num>,
    cells: Option<u16>,
    weight: Option<Num>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawLength {
    Px(Num),
    Cells { cells: u16 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBorder {
    width: Option<Num>,
    color: Option<String>,
    edges: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawPadding {
    All(Num),
    Pair([Num; 2]),
}

pub fn parse_layout(text: &str) -> Result<Layout, String> {
    let raw: RawLayout = toml::from_str(text).map_err(|err| err.message().to_string())?;
    let mut colors = Vec::new();
    for (name, value) in &raw.colors {
        let token =
            Token::from_name(name).ok_or_else(|| format!("colors: unknown colour `{name}`"))?;
        let rgb =
            parse_rgb(value).ok_or_else(|| format!("colors.{name}: `{value}` is not #rrggbb"))?;
        colors.push((token, rgb));
    }
    let root = node(raw.root, "root", &mut Vec::new())?;
    let mut overlays = Vec::with_capacity(raw.overlays.len());
    for (index, overlay) in raw.overlays.into_iter().enumerate() {
        let at = format!("overlays[{index}]");
        let percent = |value: Option<Num>, name: &str| -> Result<f32, String> {
            match value.map(Num::get) {
                None => Ok(80.),
                Some(v) if (1. ..=100.).contains(&v) => Ok(v),
                Some(_) => Err(format!("{at}: {name} is a percent of the window, 1 to 100")),
            }
        };
        overlays.push(Overlay {
            width: percent(overlay.width, "width")?,
            height: percent(overlay.height, "height")?,
            root: node(overlay.root, &format!("{at}.root"), &mut Vec::new())?,
            id: overlay.id,
            title: overlay.title,
        });
    }
    let bindings = |raw: BTreeMap<String, String>, table: &str| {
        raw.into_iter()
            .map(|(combo, command)| {
                Ok(KeyBinding {
                    command: Command::parse(&command)
                        .map_err(|err| format!("{table}.\"{combo}\": {err}"))?,
                    keys: combo,
                })
            })
            .collect::<Result<Vec<_>, String>>()
    };
    let keys = bindings(raw.keys, "keys")?;
    let prefix_keys = bindings(raw.prefix_keys, "prefix_keys")?;
    let fonts = match raw.fonts {
        None => Fonts::default(),
        Some(fonts) => Fonts {
            ui: fonts.ui.filter(|name| !name.trim().is_empty()),
            size: match fonts.size.map(Num::get) {
                None => None,
                Some(size) if (8. ..=32.).contains(&size) => Some(size),
                Some(_) => return Err("fonts.size must be 8 to 32".to_string()),
            },
        },
    };
    let window = match raw.window {
        None => WindowLook::default(),
        Some(window) => WindowLook {
            background: match window.background.as_deref() {
                None | Some("opaque") => Backdrop::Opaque,
                Some("transparent") => Backdrop::Transparent,
                Some("blurred") => Backdrop::Blurred,
                Some(other) => {
                    return Err(format!(
                        "window.background `{other}` is opaque, transparent or blurred"
                    ))
                }
            },
            opacity: match window.opacity.map(Num::get) {
                None => 1.,
                Some(value) if (0.2..=1.).contains(&value) => value,
                Some(_) => return Err("window.opacity must be 0.2 to 1".to_string()),
            },
            backdrop: window
                .backdrop
                .as_deref()
                .map(|text| ViewRef::parse(text).map_err(|err| format!("window.backdrop: {err}")))
                .transpose()?,
        },
    };
    let layout = Layout {
        title: raw.title,
        colors,
        root,
        overlays,
        keys,
        prefix_keys,
        fonts,
        window,
    };
    layout.validate()?;
    Ok(layout)
}

fn node(raw: RawNode, base: &str, path: &mut Vec<usize>) -> Result<Node, String> {
    let at = describe_from(base, path);
    let positive = |value: Option<Num>, name: &str| -> Result<Option<f32>, String> {
        match value.map(Num::get) {
            Some(v) if v.is_nan() || v < 0. => Err(format!("{at}: {name} must not be negative")),
            other => Ok(other),
        }
    };
    let length = |value: Option<RawLength>, name: &str| -> Result<Option<Length>, String> {
        Ok(match value {
            None => None,
            Some(RawLength::Cells { cells }) => Some(Length::Cells(cells)),
            Some(RawLength::Px(px)) => positive(Some(px), name)?.map(Length::Px),
        })
    };
    let size = match raw.size {
        None => None,
        Some(RawSize {
            px: Some(px),
            cells: None,
            weight: None,
        }) if px.get() > 0. => Some(Size::Px(px.get())),
        Some(RawSize {
            px: None,
            cells: Some(cells),
            weight: None,
        }) if cells > 0 => Some(Size::Cells(cells)),
        Some(RawSize {
            px: None,
            cells: None,
            weight: Some(weight),
        }) if weight.get() > 0. => Some(Size::Weight(weight.get())),
        Some(_) => {
            return Err(format!(
                "{at}: size is {{ px = <more than 0> }}, {{ cells = <more than 0> }} or {{ weight = <more than 0> }}"
            ))
        }
    };
    let look = Look {
        background: raw
            .background
            .as_deref()
            .map(|text| {
                paint(text).ok_or_else(|| format!("{at}: background `{text}` is not a colour"))
            })
            .transpose()?,
        border: raw
            .border
            .map(|border| self::border(border, &at))
            .transpose()?,
        radius: positive(raw.radius, "radius")?.unwrap_or(0.),
        padding: match raw.padding {
            None => (0., 0.),
            Some(RawPadding::All(all)) => (all.get(), all.get()),
            Some(RawPadding::Pair([vertical, horizontal])) => (vertical.get(), horizontal.get()),
        },
    };
    let focus_group = match raw.focus_group.as_deref() {
        None => None,
        Some("rail") => Some(FocusGroup::Rail),
        Some(other) => return Err(format!("{at}: unknown focus_group `{other}`")),
    };
    let mut children = Vec::with_capacity(raw.children.len());
    for (index, child) in raw.children.into_iter().enumerate() {
        path.push(index);
        children.push(node(child, base, path)?);
        path.pop();
    }
    let gap = positive(raw.gap, "gap")?.unwrap_or(0.);
    let is_stack = raw.kind.as_deref() == Some("stack");
    if !is_stack && (raw.tab_style.is_some() || raw.tab_side.is_some() || raw.collapsible) {
        return Err(format!(
            "{at}: tab_style, tab_side and collapsible suit a stack"
        ));
    }
    let tab_style = match raw.tab_style.as_deref() {
        None | Some("titles") => TabStyle::Titles,
        Some("icons") => TabStyle::Icons,
        Some(other) => return Err(format!("{at}: tab_style `{other}` is titles or icons")),
    };
    let tab_side = match raw.tab_side.as_deref() {
        None | Some("top") => Side::Top,
        Some("left") => Side::Left,
        Some("right") => Side::Right,
        Some("bottom") => Side::Bottom,
        Some(other) => {
            return Err(format!(
                "{at}: tab_side `{other}` is top, left, right or bottom"
            ))
        }
    };
    let options = match raw.options {
        None => SlotOptions::default(),
        Some(options) => {
            if raw.view.is_none() {
                return Err(format!("{at}: options suit a view"));
            }
            let mut colors = Vec::with_capacity(options.colors.len());
            for text in &options.colors {
                colors.push(
                    parse_rgb(text)
                        .ok_or_else(|| format!("{at}: options colour `{text}` is not #rrggbb"))?,
                );
            }
            SlotOptions {
                numbers: options.numbers,
                vertical: options.vertical,
                colors,
                compact: options.compact,
            }
        }
    };
    let kind = match (raw.kind.as_deref(), raw.view) {
        (None | Some("slot"), Some(view)) => {
            if !children.is_empty() {
                return Err(format!("{at}: a view has no children"));
            }
            NodeKind::Slot(
                ViewRef::parse(&view).map_err(|err| format!("{at}: {err}"))?,
                options,
            )
        }
        (Some(kind @ ("row" | "column")), None) => NodeKind::Split {
            axis: if kind == "row" {
                Axis::Row
            } else {
                Axis::Column
            },
            children,
            gap,
            resizable: raw.resizable.unwrap_or(false),
        },
        (Some("stack"), None) => NodeKind::Stack {
            active: match raw.active {
                Some(active) => active,
                None => children
                    .first()
                    .and_then(|child| child.id.clone())
                    .ok_or_else(|| format!("{at}: a stack needs children with ids"))?,
            },
            children,
            tabs: raw.tabs,
            tab_style,
            tab_side,
            collapsible: raw.collapsible,
        },
        (None, None) => return Err(format!("{at}: give `type` (row, column, stack) or `view`")),
        (Some(kind), None) => return Err(format!("{at}: unknown type `{kind}`")),
        (Some(kind), Some(_)) => return Err(format!("{at}: a `{kind}` has no view")),
    };
    Ok(Node {
        id: raw.id,
        title: raw.title,
        size,
        min: length(raw.min, "min")?,
        max: length(raw.max, "max")?,
        hidden: raw.hidden,
        look,
        focus_group,
        icon: raw.icon.filter(|icon| !icon.trim().is_empty()),
        kind,
    })
}

fn border(raw: RawBorder, at: &str) -> Result<Border, String> {
    let color = match raw.color.as_deref() {
        None => Paint::Token(Token::Border),
        Some(text) => {
            paint(text).ok_or_else(|| format!("{at}: border color `{text}` is not a colour"))?
        }
    };
    let edges = match raw.edges {
        None => Edges::ALL,
        Some(names) => {
            let mut edges = Edges::default();
            for name in names {
                match name.as_str() {
                    "top" => edges.top = true,
                    "right" => edges.right = true,
                    "bottom" => edges.bottom = true,
                    "left" => edges.left = true,
                    other => return Err(format!("{at}: unknown border edge `{other}`")),
                }
            }
            edges
        }
    };
    Ok(Border {
        width: raw.width.map(Num::get).unwrap_or(1.).max(0.),
        color,
        edges,
    })
}

fn paint(text: &str) -> Option<Paint> {
    Token::from_name(text)
        .map(Paint::Token)
        .or_else(|| parse_rgb(text).map(Paint::Rgb))
}

fn parse_rgb(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen_layout::model::{
        BuiltinView, Client, Command, Flex, NodeKind, Showing, ViewRef,
    };

    fn layout(body: &str) -> Result<Layout, String> {
        parse_layout(body)
    }

    const MINIMAL: &str = r#"
[root]
type = "column"
children = [{ view = "builtin:main" }]
"#;

    #[test]
    fn sizes_and_limits_read_in_cells_or_px_and_convert_by_axis() {
        use crate::screen_layout::model::{Axis, Length};
        let layout = layout(
            "[root]\ntype = \"row\"\nresizable = true\nchildren = [\n  { view = \"builtin:spaces\", size = { cells = 26 }, min = { cells = 18 }, max = 288 },\n  { view = \"builtin:main\" },\n]\n",
        )
        .expect("parses");
        let side = &layout.root.children()[0];
        assert_eq!(side.size, Some(Size::Cells(26)));
        assert_eq!(side.min, Some(Length::Cells(18)));
        assert_eq!(side.max, Some(Length::Px(288.)));
        assert_eq!(Length::Cells(2).px(Axis::Row), 16.);
        assert_eq!(Length::Cells(2).px(Axis::Column), 32.);
        assert_eq!(Length::Px(100.).cells(Axis::Row), 13);
        assert_eq!(Length::Px(100.).cells(Axis::Column), 6);
        assert_eq!(side.flex(Axis::Row), Flex::Fixed(208.));
    }

    #[test]
    fn the_agents_view_and_prefix_keys_read_for_the_terminal() {
        let layout = layout(
            "[root]\ntype = \"column\"\nchildren = [\n  { view = \"builtin:agents\" },\n  { view = \"builtin:main\" },\n]\n[prefix_keys]\ng = \"layout:next\"\n\"shift-q\" = \"layout:next\"\n",
        )
        .expect("parses");
        assert!(layout.root.holds(&ViewRef::Builtin(BuiltinView::Agents)));
        let keys: Vec<_> = layout.prefix_keys.iter().map(|k| k.keys.as_str()).collect();
        assert_eq!(keys, vec!["g", "shift-q"]);
        let err = parse_layout(
            "[root]\nview = \"builtin:main\"\n[prefix_keys]\n\"cmd-g\" = \"layout:next\"\n",
        )
        .expect_err("cmd after the prefix");
        assert!(err.contains("prefix_keys.\"cmd-g\""), "{err}");
        let err =
            parse_layout("[root]\nview = \"builtin:main\"\n[prefix_keys]\ng = \"overlay:none\"\n")
                .expect_err("names what does not exist");
        assert!(err.contains("prefix_keys.\"g\""), "{err}");
    }

    #[test]
    fn a_view_is_a_slot_and_a_type_makes_a_container() {
        let layout = layout(MINIMAL).expect("parses");
        assert!(matches!(
            &layout.root.kind,
            NodeKind::Split { axis: Axis::Column, children, resizable: false, .. }
                if matches!(children[0].kind, NodeKind::Slot(ViewRef::Builtin(BuiltinView::Main), _))
        ));
    }

    #[test]
    fn integer_and_decimal_sizes_mean_the_same() {
        let a = layout(&MINIMAL.replace("{ view", "{ size = { px = 280 }, view")).expect("int");
        let b = layout(&MINIMAL.replace("{ view", "{ size = { px = 280.0 }, view")).expect("float");
        assert_eq!(a, b);
    }

    #[test]
    fn a_layout_without_the_main_view_is_refused() {
        let err = layout("[root]\ntype = \"column\"\nchildren = [{ view = \"builtin:tabs\" }]\n")
            .expect_err("no main");
        assert!(err.contains("builtin:main"), "{err}");
    }

    #[test]
    fn a_built_in_view_placed_twice_is_refused() {
        let err = layout(
            "[root]\ntype = \"row\"\nchildren = [{ view = \"builtin:main\" }, { view = \"builtin:main\" }]\n",
        )
        .expect_err("twice");
        assert!(err.contains("2 times"), "{err}");
    }

    #[test]
    fn an_unknown_key_names_itself_in_the_error() {
        let err = layout(&MINIMAL.replace("type = \"column\"", "type = \"column\"\ncolour = 1"))
            .expect_err("typo");
        assert!(err.contains("colour"), "{err}");
    }

    #[test]
    fn errors_say_which_node_is_wrong() {
        let err = layout(
            "[root]\ntype = \"column\"\nchildren = [{ view = \"builtin:main\" }, { type = \"grid\" }]\n",
        )
        .expect_err("grid");
        assert_eq!(err, "root.children[1]: unknown type `grid`");
    }

    #[test]
    fn a_stack_must_show_one_of_its_children() {
        let err = layout(
            r#"
[root]
type = "stack"
active = "nope"
children = [{ id = "a", view = "builtin:main" }]
"#,
        )
        .expect_err("active");
        assert!(err.contains("active `nope`"), "{err}");
    }

    #[test]
    fn a_plugin_view_splits_at_the_last_dot() {
        assert_eq!(
            ViewRef::parse("example.prs.list"),
            Ok(ViewRef::Plugin {
                plugin_id: "example.prs".into(),
                view_id: "list".into()
            })
        );
        assert!(ViewRef::parse("builtin:nope").is_err());
        assert!(ViewRef::parse("nodot").is_err());
    }

    #[test]
    fn colours_name_a_theme_colour_or_give_rgb() {
        let layout = layout(&format!(
            "[colors]\naccent = \"#3b82f6\"\n{}",
            MINIMAL.replace("{ view", "{ background = \"panel\", view")
        ))
        .expect("parses");
        assert_eq!(layout.colors, vec![(Token::Accent, 0x3b82f6)]);
        assert_eq!(
            layout.root.children()[0].look.background,
            Some(Paint::Token(Token::Panel))
        );
        assert!(
            parse_layout("[colors]\naccent = \"blue\"\n[root]\nview = \"builtin:main\"\n").is_err()
        );
    }

    #[test]
    fn only_plugin_views_in_shown_stack_children_count_as_shown() {
        let layout = layout(
            r#"
[root]
type = "row"
children = [
  { view = "builtin:main" },
  { view = "a.one", hidden = true },
  { type = "stack", id = "s", active = "x", children = [
      { id = "x", view = "a.two" },
      { id = "y", view = "b.three" },
  ] },
]
"#,
        )
        .expect("parses");
        assert_eq!(
            layout.shown_plugin_views(&Showing::PLAIN),
            vec![("a".to_string(), "two".to_string())]
        );
        let y = |_: &Node| Some("y".to_string());
        assert_eq!(
            layout.shown_plugin_views(&Showing {
                stack: &y,
                ..Showing::PLAIN
            }),
            vec![("b".to_string(), "three".to_string())]
        );
    }

    #[test]
    fn the_layout_examples_in_the_plugin_docs_read() {
        let docs = [
            (
                include_str!("../../docs/next/website/src/content/docs/plugins.mdx"),
                "### Layout files",
            ),
            (
                include_str!("../../docs/next/website/src/content/docs/ja/plugins.mdx"),
                "### レイアウトファイル",
            ),
        ];
        for (doc, heading) in docs {
            let section = &doc[doc.find(heading).expect("layout section")..];
            let start = section.find("```toml\n").expect("toml block") + "```toml\n".len();
            let end = start + section[start..].find("```").expect("block end");
            let layout = parse_layout(&section[start..end]).expect("the example reads");
            assert_eq!(
                layout.shown_plugin_views(&Showing::PLAIN),
                vec![("example.board".to_string(), "prs".to_string())]
            );
        }
    }

    #[test]
    fn a_stack_needs_an_id_and_a_resizable_split_takes_no_weight() {
        let err = layout(
            "[root]\ntype = \"stack\"\nchildren = [{ id = \"a\", view = \"builtin:main\" }]\n",
        )
        .expect_err("stack without id");
        assert!(err.contains("a stack needs an id"), "{err}");
        let err = layout(
            "[root]\ntype = \"row\"\nresizable = true\nchildren = [{ view = \"builtin:main\", size = { weight = 2 } }]\n",
        )
        .expect_err("weight");
        assert!(err.contains("not weight"), "{err}");
        layout(
            "[root]\ntype = \"row\"\nresizable = true\ngap = 8\nchildren = [{ view = \"p.one\", size = { px = 300 } }, { view = \"builtin:main\" }]\n",
        )
        .expect("a resizable split keeps its gap");
    }

    #[test]
    fn a_stack_passes_over_hidden_children() {
        let layout = layout(
            "[root]\ntype = \"stack\"\nid = \"s\"\nactive = \"a\"\nchildren = [\n  { id = \"a\", hidden = true, view = \"p.one\" },\n  { id = \"b\", view = \"builtin:main\" },\n]\n",
        )
        .expect("reads");
        assert_eq!(
            layout
                .root
                .stack_child(Some("a"))
                .and_then(|n| n.id.as_deref()),
            Some("b")
        );
    }

    #[test]
    fn a_rail_that_would_hold_the_terminal_is_refused() {
        let err = layout(
            "[root]\ntype = \"row\"\nchildren = [\n  { view = \"builtin:spaces\" },\n  { view = \"builtin:main\" },\n  { view = \"builtin:files\" },\n]\n",
        )
        .expect_err("rail around main");
        assert!(err.contains("the rail holds `builtin:main`"), "{err}");
    }

    #[test]
    fn the_sample_plugin_layout_reads() {
        let layout = parse_layout(include_str!(
            "../../examples/plugins/board-views/layouts/review.toml"
        ))
        .expect("the sample layout reads");
        assert_eq!(
            layout.shown_plugin_views(&Showing::PLAIN),
            vec![("example.board".to_string(), "prs".to_string())]
        );
        let desk = parse_layout(include_str!(
            "../../examples/plugins/agent-desk/layouts/desk.toml"
        ))
        .expect("the agent desk layout reads");
        assert_eq!(
            desk.shown_plugin_views(&Showing::PLAIN),
            vec![
                ("example.agent-desk".to_string(), "agents".to_string()),
                ("example.agent-desk".to_string(), "commits".to_string()),
            ]
        );
        let board = parse_layout(include_str!(
            "../../examples/plugins/agent-desk/layouts/board.toml"
        ))
        .expect("the agent board layout reads");
        assert_eq!(
            board.shown_plugin_views(&Showing::PLAIN),
            vec![("example.agent-desk".to_string(), "board".to_string())]
        );
        // The board is the agents' list there, so the sidebar's list must
        // not show them twice; and the window draws the whole layout.
        for view in BuiltinView::ALL
            .into_iter()
            .filter(|view| !view.drawn_by(Client::Window))
        {
            assert!(!board.root.holds(&ViewRef::Builtin(view)), "{view:?}");
        }
    }

    /// The gallery sample's layouts, by file name.
    const GALLERY_SAMPLES: [(&str, &str); 5] = [
        (
            "card-table",
            include_str!("../../examples/plugins/gallery/layouts/card-table.toml"),
        ),
        (
            "triage",
            include_str!("../../examples/plugins/gallery/layouts/triage.toml"),
        ),
        (
            "pr-desk",
            include_str!("../../examples/plugins/gallery/layouts/pr-desk.toml"),
        ),
        (
            "fish-tank",
            include_str!("../../examples/plugins/gallery/layouts/fish-tank.toml"),
        ),
        (
            "smoked-glass",
            include_str!("../../examples/plugins/gallery/layouts/smoked-glass.toml"),
        ),
    ];

    #[test]
    fn the_gallery_sample_layouts_read_and_name_only_views_their_plugin_has() {
        let manifest: toml::Value = toml::from_str(include_str!(
            "../../examples/plugins/gallery/herdr-plugin.toml"
        ))
        .expect("the manifest reads");
        let views: Vec<&str> = manifest["views"]
            .as_array()
            .expect("views")
            .iter()
            .filter_map(|view| view["id"].as_str())
            .collect();
        let toolbar: serde_json::Value = serde_json::from_str(include_str!(
            "../../examples/plugins/gallery/outputs/toolbar.json"
        ))
        .expect("the toolbar reads");
        let commands: Vec<Command> = toolbar["items"]
            .as_array()
            .expect("items")
            .iter()
            .filter_map(|item| item["client"].as_str())
            .map(|text| Command::parse(text).expect("a toolbar command reads"))
            .collect();
        for (name, text) in GALLERY_SAMPLES {
            let layout = parse_layout(text).unwrap_or_else(|err| panic!("{name}: {err}"));
            let mut named = Vec::new();
            for node in layout.every_node() {
                if let NodeKind::Slot(ViewRef::Plugin { plugin_id, view_id }, _) = &node.kind {
                    named.push((plugin_id.clone(), view_id.clone()));
                }
            }
            if let Some(ViewRef::Plugin { plugin_id, view_id }) = &layout.window.backdrop {
                named.push((plugin_id.clone(), view_id.clone()));
            }
            assert!(!named.is_empty(), "{name} shows a view of the plugin");
            for (plugin_id, view_id) in &named {
                assert_eq!(plugin_id, "example.gallery", "{name}");
                assert!(views.contains(&view_id.as_str()), "{name}: {view_id}");
            }
            // Why every toolbar command must work where the toolbar shows:
            // a button that only reports an error is a broken sample.
            if named.iter().any(|(_, view)| view == "toolbar") {
                for command in &commands {
                    layout
                        .check_command(command)
                        .unwrap_or_else(|err| panic!("{name}: {err}"));
                }
            }
            assert!(
                text.contains("https://herdr.dev/layouts/"),
                "{name} names the gallery entry it follows"
            );
        }
    }

    const GALLERY: &str = r##"
title = "Gallery"

[fonts]
ui = "IBM Plex Mono"
size = 11

[window]
background = "blurred"
opacity = 0.8
backdrop = "ex.tank"

[keys]
"alt-shift-g" = "overlay:prs"
"alt-shift-n" = "stack:side/notes"
"alt-shift-b" = "collapse:side"
"cmd-n" = "layout:next"

[root]
type = "row"
children = [
  { view = "builtin:spaces", options = { numbers = true, colors = ["#ff8800", "#0088ff"] } },
  { type = "column", children = [{ view = "builtin:tabs", options = { vertical = true } }, { view = "builtin:main" }] },
  { type = "stack", id = "side", tabs = true, tab_style = "icons", tab_side = "right", collapsible = true, size = { px = 300 }, children = [
      { id = "prs-list", icon = "◆", title = "PRs", view = "ex.prs" },
      { id = "notes", icon = "✎", title = "Notes", view = "ex.notes" },
  ] },
]

[[overlays]]
id = "prs"
title = "Pull requests"
width = 96
height = 94
root = { view = "ex.page" }
"##;

    #[test]
    fn a_gallery_layout_reads_its_overlays_keys_fonts_window_and_tab_styles() {
        use crate::screen_layout::model::{Backdrop, Command, Side, TabStyle};
        let layout = layout(GALLERY).expect("parses");
        assert_eq!(layout.fonts.ui.as_deref(), Some("IBM Plex Mono"));
        assert_eq!(layout.fonts.size, Some(11.));
        assert_eq!(layout.window.background, Backdrop::Blurred);
        assert_eq!(layout.window.opacity, 0.8);
        assert_eq!(layout.overlays[0].width, 96.);
        let commands: Vec<(&str, &Command)> = layout
            .keys
            .iter()
            .map(|binding| (binding.keys.as_str(), &binding.command))
            .collect();
        assert!(commands.contains(&("alt-shift-g", &Command::Overlay("prs".into()))));
        assert!(commands.contains(&("cmd-n", &Command::NextLayout)));
        assert!(matches!(
            layout.find("side").map(|node| &node.kind),
            Some(NodeKind::Stack {
                tab_style: TabStyle::Icons,
                tab_side: Side::Right,
                collapsible: true,
                ..
            })
        ));
        assert_eq!(
            layout.find("notes").and_then(|node| node.icon.as_deref()),
            Some("✎")
        );
    }

    #[test]
    fn shown_views_take_in_the_backdrop_and_open_overlays_and_skip_folded_stacks() {
        let layout = layout(GALLERY).expect("parses");
        let pairs = |list: Vec<(String, String)>| -> Vec<String> {
            list.into_iter().map(|(_, view)| view).collect()
        };
        assert_eq!(
            pairs(layout.shown_plugin_views(&Showing::PLAIN)),
            vec!["tank", "prs"]
        );
        let open = ["prs".to_string()];
        let folded = |node: &Node| node.id.as_deref() == Some("side");
        assert_eq!(
            pairs(layout.shown_plugin_views(&Showing {
                folded: &folded,
                overlays: &open,
                ..Showing::PLAIN
            })),
            vec!["tank", "page"]
        );
    }

    #[test]
    fn layout_keys_must_not_be_typed_text_or_taken_and_must_name_what_exists() {
        for (combo, command, want) in [
            ("ctrl-g", "overlay:prs", "needs cmd"),
            ("g", "overlay:prs", "needs cmd"),
            ("alt-b", "overlay:prs", "needs cmd"),
            ("ctrl-alt-q", "overlay:prs", "needs cmd"),
            ("alt-shift-q", "overlay:nope", "no overlay `nope`"),
            ("alt-shift-q", "stack:side/nope", "has no child `nope`"),
            ("alt-shift-q", "collapse:prs-list", "no collapsible stack"),
            ("hyper-q", "overlay:prs", "unknown modifier"),
        ] {
            let text = GALLERY.replace(
                "\"alt-shift-g\" = \"overlay:prs\"",
                &format!("\"alt-shift-g\" = \"overlay:prs\"\n\"{combo}\" = \"{command}\""),
            );
            let err = layout(&text).expect_err(combo);
            assert!(err.contains(want), "{combo} {command}: {err}");
        }
        let err = layout(&GALLERY.replace("overlay:prs\"", "open:prs\"")).expect_err("verb");
        assert!(err.contains("unknown verb"), "{err}");
    }

    #[test]
    fn each_client_refuses_its_own_keys_and_hides_the_parts_it_lacks() {
        use crate::screen_layout::model::{Client, WINDOW_TAKEN_KEYS};
        use crate::screen_layout::store::read_layout;
        let text = GALLERY.replace(
            "\"alt-shift-g\" = \"overlay:prs\"",
            "\"alt-shift-g\" = \"overlay:prs\"\n\"ctrl-shift-p\" = \"overlay:prs\"",
        );
        let err = read_layout(&text, Client::Window, WINDOW_TAKEN_KEYS).expect_err("taken");
        assert!(err.contains("already uses"), "{err}");
        assert!(read_layout(&text, Client::Terminal, &[]).is_ok());

        let both = "[root]\ntype = \"column\"\nchildren = [\n  { view = \"builtin:title_bar\" },\n  { view = \"builtin:agents\" },\n  { view = \"builtin:main\" },\n]\n";
        let window = read_layout(both, Client::Window, &[]).expect("window");
        let terminal = read_layout(both, Client::Terminal, &[]).expect("terminal");
        let hidden = |layout: &Layout| -> Vec<bool> {
            layout
                .root
                .children()
                .iter()
                .map(|child| child.hidden)
                .collect()
        };
        assert_eq!(hidden(&window), vec![false, true, false]);
        assert_eq!(hidden(&terminal), vec![true, false, false]);
        assert_eq!(window.left_out(Client::Window), vec!["builtin:agents"]);
        assert_eq!(
            terminal.left_out(Client::Terminal),
            vec!["builtin:title_bar"]
        );
        let keyed = format!("{both}[prefix_keys]\n\"y\" = \"layout:next\"\n");
        let window = read_layout(&keyed, Client::Window, &[]).expect("window");
        assert_eq!(window.left_out(Client::Window), vec!["builtin:agents"]);
    }

    #[test]
    fn an_overlay_holds_plugin_views_only_and_options_suit_their_view() {
        let err = layout(&GALLERY.replace(
            "root = { view = \"ex.page\" }",
            "root = { view = \"builtin:files\" }",
        ))
        .expect_err("builtin in overlay");
        assert!(err.contains("plugin views only"), "{err}");
        let err = layout(&GALLERY.replace(
            "options = { vertical = true }",
            "options = { numbers = true, vertical = false, colors = [\"#000000\"] }",
        ))
        .expect_err("colors on tabs");
        assert!(err.contains("colors suits builtin:spaces"), "{err}");
        let err = layout(&GALLERY.replace(
            "options = { vertical = true }",
            "options = { compact = true }",
        ))
        .expect_err("compact on tabs");
        assert!(err.contains("compact suits plugin views"), "{err}");
        let err = layout(&GALLERY.replace("width = 96", "width = 120")).expect_err("width");
        assert!(err.contains("1 to 100"), "{err}");
        let err = layout(&GALLERY.replace("opacity = 0.8", "opacity = 0.1")).expect_err("opacity");
        assert!(err.contains("0.2 to 1"), "{err}");
    }

    #[test]
    fn a_plugin_slot_reads_the_compact_option() {
        let layout = layout(
            r#"[root]
type = "column"
children = [
  { view = "ex.board", options = { compact = true } },
  { view = "builtin:main" },
]
"#,
        )
        .expect("compact board");
        assert!(matches!(
            &layout.root.children()[0].kind,
            NodeKind::Slot(ViewRef::Plugin { view_id, .. }, options)
                if view_id == "board" && options.compact
        ));
    }

    #[test]
    fn a_plugin_slot_reads_vertical_set_either_way_or_unset() {
        for (written, read) in [
            ("{ vertical = true }", Some(true)),
            ("{ vertical = false }", Some(false)),
            ("{ compact = true }", None),
        ] {
            let layout = layout(&format!(
                "[root]\ntype = \"row\"\nchildren = [\n  {{ view = \"ex.board\", options = {written} }},\n  {{ view = \"builtin:main\" }},\n]\n"
            ))
            .expect("board");
            let NodeKind::Slot(_, options) = &layout.root.children()[0].kind else {
                panic!("the board is a slot");
            };
            assert_eq!(options.vertical, read, "{written}");
        }
        let err = layout(
            "[root]\ntype = \"row\"\nchildren = [\n  { view = \"builtin:spaces\", options = { vertical = true } },\n  { view = \"builtin:main\" },\n]\n",
        )
        .expect_err("vertical on the spaces");
        assert!(err.contains("vertical suits"), "{err}");
    }

    #[test]
    fn an_unset_board_stacks_only_in_a_tall_slot_too_narrow_for_its_columns() {
        use crate::screen_layout::model::board_stacks;
        assert!(board_stacks(None, false, 240., 800.));
        assert!(!board_stacks(None, true, 240., 800.), "every column fits");
        assert!(!board_stacks(None, false, 240., 200.), "a low slot");
        assert!(board_stacks(Some(true), true, 800., 200.));
        assert!(!board_stacks(Some(false), false, 240., 800.));
    }

    #[test]
    fn a_collapsible_stack_needs_tabs_and_stays_out_of_resizable_groups() {
        let err =
            layout(&GALLERY.replace("tabs = true, tab_style", "tab_style")).expect_err("tabs");
        assert!(err.contains("needs tabs = true"), "{err}");
        let err = layout(&GALLERY.replace(
            "type = \"row\"\nchildren",
            "type = \"row\"\nresizable = true\nchildren",
        ))
        .expect_err("resizable");
        assert!(err.contains("collapsible stack cannot be a panel"), "{err}");
    }
}
