//! Reading a layout file: TOML text into a checked [`Layout`].

use std::collections::BTreeMap;

use serde::Deserialize;

use super::model::{
    describe, Axis, Border, Edges, FocusGroup, Layout, Look, Node, NodeKind, Paint, Size, Token,
    ViewRef,
};

/// The layout drawn when no other is chosen or the chosen one cannot be read.
pub const DEFAULT_TOML: &str = include_str!("../../layouts/default.toml");

pub fn default_layout() -> Layout {
    // Why expect: the file ships inside the binary and a test parses it.
    #[allow(clippy::expect_used)]
    parse_layout(DEFAULT_TOML).expect("the built-in default layout parses")
}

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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNode {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    title: Option<String>,
    size: Option<RawSize>,
    min: Option<Num>,
    max: Option<Num>,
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSize {
    px: Option<Num>,
    weight: Option<Num>,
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
    let root = node(raw.root, &mut Vec::new())?;
    let layout = Layout {
        title: raw.title,
        colors,
        root,
    };
    layout.validate()?;
    Ok(layout)
}

fn node(raw: RawNode, path: &mut Vec<usize>) -> Result<Node, String> {
    let at = describe(path);
    let positive = |value: Option<Num>, name: &str| -> Result<Option<f32>, String> {
        match value.map(Num::get) {
            Some(v) if v.is_nan() || v < 0. => Err(format!("{at}: {name} must not be negative")),
            other => Ok(other),
        }
    };
    let size = match raw.size {
        None => None,
        Some(RawSize {
            px: Some(px),
            weight: None,
        }) if px.get() > 0. => Some(Size::Px(px.get())),
        Some(RawSize {
            px: None,
            weight: Some(weight),
        }) if weight.get() > 0. => Some(Size::Weight(weight.get())),
        Some(_) => {
            return Err(format!(
                "{at}: size is {{ px = <more than 0> }} or {{ weight = <more than 0> }}"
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
        children.push(node(child, path)?);
        path.pop();
    }
    let gap = positive(raw.gap, "gap")?.unwrap_or(0.);
    let kind = match (raw.kind.as_deref(), raw.view) {
        (None | Some("slot"), Some(view)) => {
            if !children.is_empty() {
                return Err(format!("{at}: a view has no children"));
            }
            NodeKind::Slot(ViewRef::parse(&view).map_err(|err| format!("{at}: {err}"))?)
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
        },
        (None, None) => return Err(format!("{at}: give `type` (row, column, stack) or `view`")),
        (Some(kind), None) => return Err(format!("{at}: unknown type `{kind}`")),
        (Some(kind), Some(_)) => return Err(format!("{at}: a `{kind}` has no view")),
    };
    Ok(Node {
        id: raw.id,
        title: raw.title,
        size,
        min: positive(raw.min, "min")?,
        max: positive(raw.max, "max")?,
        hidden: raw.hidden,
        look,
        focus_group,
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
    use crate::layouts::model::{BuiltinView, Flex};

    fn layout(body: &str) -> Result<Layout, String> {
        parse_layout(body)
    }

    const MINIMAL: &str = r#"
[root]
type = "column"
children = [{ view = "builtin:main" }]
"#;

    #[test]
    fn the_built_in_default_layout_places_every_part_of_todays_window() {
        let layout = default_layout();
        assert_eq!(layout.title.as_deref(), Some("Herdr"));
        for view in BuiltinView::ALL {
            assert!(layout.root.holds(&ViewRef::Builtin(view)), "{view:?}");
        }
        let rail = layout.find("rail").expect("rail");
        assert_eq!(rail.size, Some(Size::Px(280.)));
        assert_eq!((rail.min, rail.max), (Some(200.), Some(520.)));
        assert_eq!(rail.look.background, Some(Paint::Token(Token::Rail)));
        assert_eq!(
            rail.look.border.map(|border| border.edges),
            Some(Edges {
                right: true,
                ..Edges::default()
            })
        );
        assert!(matches!(
            layout.find("window").map(|node| &node.kind),
            Some(NodeKind::Split {
                resizable: true,
                ..
            })
        ));
    }

    #[test]
    fn a_view_is_a_slot_and_a_type_makes_a_container() {
        let layout = layout(MINIMAL).expect("parses");
        assert!(matches!(
            &layout.root.kind,
            NodeKind::Split { axis: Axis::Column, children, resizable: false, .. }
                if matches!(children[0].kind, NodeKind::Slot(ViewRef::Builtin(BuiltinView::Main)))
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
    fn bars_take_their_own_size_and_other_views_share_the_rest() {
        let layout = default_layout();
        let work = layout.find("work").expect("work");
        assert_eq!(work.children()[0].flex(), Flex::Auto);
        assert_eq!(work.children()[1].flex(), Flex::Grow(1.));
        assert_eq!(layout.find("rail").map(Node::flex), Some(Flex::Fixed(280.)));
    }

    #[test]
    fn the_rail_is_the_marked_node_or_else_the_nearest_holding_spaces_and_files() {
        let marked = default_layout();
        let path = marked.rail_path().expect("path");
        assert_eq!(path, vec![1, 0]);
        let unmarked = layout(
            r#"
[root]
type = "row"
children = [
  { view = "builtin:main" },
  { type = "column", children = [{ view = "builtin:spaces" }, { view = "builtin:files" }] },
]
"#,
        )
        .expect("parses");
        assert_eq!(unmarked.rail_path(), Some(vec![1]));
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
        let none = |_: &Node| None;
        assert_eq!(
            layout.shown_plugin_views(&none),
            vec![("a".to_string(), "two".to_string())]
        );
        let y = |_: &Node| Some("y".to_string());
        assert_eq!(
            layout.shown_plugin_views(&y),
            vec![("b".to_string(), "three".to_string())]
        );
    }

    #[test]
    fn the_layout_examples_in_the_plugin_docs_read() {
        let docs = [
            (
                include_str!("../../../../docs/next/website/src/content/docs/plugins.mdx"),
                "### Layout files",
            ),
            (
                include_str!("../../../../docs/next/website/src/content/docs/ja/plugins.mdx"),
                "### レイアウトファイル",
            ),
        ];
        for (doc, heading) in docs {
            let section = &doc[doc.find(heading).expect("layout section")..];
            let start = section.find("```toml\n").expect("toml block") + "```toml\n".len();
            let end = start + section[start..].find("```").expect("block end");
            let layout = parse_layout(&section[start..end]).expect("the example reads");
            assert_eq!(
                layout.shown_plugin_views(&|_| None),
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
            "../../../../examples/plugins/board-views/layouts/review.toml"
        ))
        .expect("the sample layout reads");
        assert_eq!(
            layout.shown_plugin_views(&|_| None),
            vec![("example.board".to_string(), "prs".to_string())]
        );
        let desk = parse_layout(include_str!(
            "../../../../examples/plugins/agent-desk/layouts/desk.toml"
        ))
        .expect("the agent desk layout reads");
        assert_eq!(
            desk.shown_plugin_views(&|_| None),
            vec![
                ("example.agent-desk".to_string(), "agents".to_string()),
                ("example.agent-desk".to_string(), "commits".to_string()),
            ]
        );
    }
}
