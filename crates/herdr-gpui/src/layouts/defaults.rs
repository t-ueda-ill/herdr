//! The window's built-in layout.

/// The layout drawn when no other is chosen or the chosen one cannot be read.
pub const DEFAULT_TOML: &str = include_str!("../../layouts/default.toml");

/// The window's built-in layouts besides the default, by name after
/// `herdr.`; the terminal has its own of the same names.
pub const PRESETS: &[(&str, &str)] = &[
    ("board", include_str!("../../layouts/board.toml")),
    ("focus", include_str!("../../layouts/focus.toml")),
    ("right", include_str!("../../layouts/right.toml")),
    ("split", include_str!("../../layouts/split.toml")),
];

/// Why tests only: the store reads `DEFAULT_TOML` itself, with the
/// window's client rules.
#[cfg(test)]
pub fn default_layout() -> super::model::Layout {
    // Why expect: the file ships inside the binary and a test parses it.
    #[allow(clippy::expect_used)]
    super::parse::parse_layout(DEFAULT_TOML).expect("the built-in default layout parses")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layouts::model::Layout;
    use crate::layouts::model::{
        Axis, BuiltinView, Edges, Flex, Length, NodeKind, Paint, Size, Token, ViewRef,
    };
    use crate::layouts::parse::parse_layout;

    fn layout(body: &str) -> Result<Layout, String> {
        parse_layout(body)
    }

    #[test]
    fn every_other_built_in_layout_draws_all_its_parts_and_shares_the_terminals_names() {
        use herdr::screen_layout::model::Client;
        for (name, text) in PRESETS {
            let layout = parse_layout(text).unwrap_or_else(|err| panic!("{name}: {err}"));
            assert_eq!(
                layout.left_out(Client::Window),
                Vec::<String>::new(),
                "{name}"
            );
            assert!(
                layout.root.holds(&ViewRef::Builtin(BuiltinView::Main)),
                "{name}"
            );
            assert!(
                layout.root.holds(&ViewRef::Builtin(BuiltinView::TitleBar)),
                "{name}"
            );
            assert!(layout.title.is_some(), "{name}: the palette shows it");
        }
        let names: Vec<&str> = PRESETS.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            ["board", "focus", "right", "split"],
            "the terminal has the same"
        );
    }

    #[test]
    fn the_built_in_default_layout_places_every_part_of_todays_window() {
        let layout = default_layout();
        assert_eq!(layout.title.as_deref(), Some("Herdr"));
        // Why only the window's parts: agents and sidebar are the terminal's.
        for view in BuiltinView::ALL
            .into_iter()
            .filter(|view| view.drawn_by(herdr::screen_layout::model::Client::Window))
        {
            assert!(layout.root.holds(&ViewRef::Builtin(view)), "{view:?}");
        }
        let rail = layout.find("rail").expect("rail");
        assert_eq!(rail.size, Some(Size::Px(280.)));
        assert_eq!(
            (rail.min, rail.max),
            (Some(Length::Px(200.)), Some(Length::Px(520.)))
        );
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
    fn bars_take_their_own_size_and_other_views_share_the_rest() {
        let layout = default_layout();
        let work = layout.find("work").expect("work");
        assert_eq!(work.children()[0].flex(Axis::Column), Flex::Auto);
        assert_eq!(work.children()[1].flex(Axis::Column), Flex::Grow(1.));
        assert_eq!(
            layout.find("rail").map(|rail| rail.flex(Axis::Row)),
            Some(Flex::Fixed(280.))
        );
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
}
