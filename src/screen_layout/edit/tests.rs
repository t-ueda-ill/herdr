use super::*;
use crate::screen_layout::parse::parse_layout;

const RAIL: &str = r#"# The rail beside the work.
title = "Mine"

[root]
type = "row"
children = [
  # the side
  { type = "column", id = "rail", size = { px = 240 }, background = "rail", children = [
    { view = "builtin:spaces" },
    { view = "builtin:files" },
  ] },
  { type = "column", children = [
    { view = "builtin:tabs" },
    { view = "builtin:main" },
  ] },
  { id = "notes", view = "ex.notes", size = { cells = 30 } },
]
"#;

fn views(text: &str) -> Vec<String> {
    let layout = parse_layout(text).unwrap_or_else(|err| panic!("{err}\n{text}"));
    let mut out: Vec<String> = layout
        .every_node()
        .into_iter()
        .filter_map(|node| match &node.kind {
            NodeKind::Slot(view, _) => Some(view.name()),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

#[test]
fn moving_a_part_along_its_row_keeps_every_other_line_and_comment() {
    let moved = apply(
        RAIL,
        &Edit::Move {
            from: vec![2],
            to: vec![0],
            side: Side::Left,
        },
    )
    .expect("moves");
    assert!(moved.starts_with("# The rail beside the work.\ntitle = \"Mine\"\n"));
    assert!(moved.contains("  # the side\n"), "{moved}");
    let notes = moved.find("ex.notes").expect("notes");
    let rail = moved.find("id = \"rail\"").expect("rail");
    assert!(notes < rail, "{moved}");
    assert!(
        moved.contains("size = { cells = 30 }"),
        "same row, same width"
    );
    assert_eq!(views(&moved), views(RAIL));
}

#[test]
fn a_part_dropped_below_the_terminals_shares_their_place_under_the_tabs_and_leaves_its_width() {
    let moved = apply(
        RAIL,
        &Edit::Move {
            from: vec![2],
            to: vec![1, 1],
            side: Side::Bottom,
        },
    )
    .expect("moves");
    let layout = parse_layout(&moved).expect("reads");
    let NodeKind::Split { children, .. } = &layout.root.kind else {
        panic!("a row");
    };
    assert_eq!(children.len(), 2, "{moved}");
    assert!(
        !moved.contains("cells = 30"),
        "a width is no height: {moved}"
    );
    let path = path_of(&layout, &ViewRef::parse("ex.notes").expect("view")).expect("placed");
    assert_eq!(
        path,
        vec![1, 1, 1],
        "under main, apart from the tabs: {moved}"
    );
}

#[test]
fn taking_out_a_part_gives_its_place_to_the_last_one_unless_the_container_is_named() {
    let without_files = apply(RAIL, &Edit::Remove { at: vec![0, 1] }).expect("removes");
    assert!(
        without_files.contains("id = \"rail\""),
        "the named rail stays: {without_files}"
    );
    let without_tabs = apply(RAIL, &Edit::Remove { at: vec![1, 0] }).expect("removes");
    let layout = parse_layout(&without_tabs).expect("reads");
    assert_eq!(
        path_of(&layout, &ViewRef::parse("builtin:main").expect("view")),
        Some(vec![1]),
        "the plain column gave way to main: {without_tabs}"
    );
}

#[test]
fn a_part_dropped_on_the_middle_of_another_becomes_its_tab() {
    let stacked = apply(
        RAIL,
        &Edit::Move {
            from: vec![2],
            to: vec![0, 1],
            side: Side::Center,
        },
    )
    .expect("stacks");
    let layout = parse_layout(&stacked).expect("a stack with ids reads");
    assert_eq!(
        path_of(&layout, &ViewRef::parse("ex.notes").expect("view")),
        Some(vec![0, 1, 1]),
        "{stacked}"
    );
    assert!(stacked.contains("id = \"files\""), "{stacked}");
    let again = apply(
        &stacked,
        &Edit::Add {
            view: "ex.todo".into(),
            to: vec![0, 1, 0],
            side: Side::Center,
        },
    )
    .expect("joins the stack");
    let layout = parse_layout(&again).expect("reads");
    assert_eq!(
        path_of(&layout, &ViewRef::parse("ex.todo").expect("view")),
        Some(vec![0, 1, 1]),
        "{again}"
    );
}

#[test]
fn an_added_view_takes_the_spacing_of_the_list_it_joins() {
    let added = apply(
        RAIL,
        &Edit::Add {
            view: "builtin:usage".into(),
            to: vec![0, 1],
            side: Side::Bottom,
        },
    )
    .expect("adds");
    assert!(
        added.contains("    { view = \"builtin:files\" },\n    { view = \"builtin:usage\" },\n"),
        "{added}"
    );
}

#[test]
fn edits_that_cannot_be_made_say_why_and_change_nothing() {
    let err = apply(
        RAIL,
        &Edit::Move {
            from: vec![0],
            to: vec![0, 1],
            side: Side::Left,
        },
    )
    .expect_err("into itself");
    assert!(err.contains("inside itself"), "{err}");
    let one = "[root]\nview = \"builtin:main\"\n";
    assert!(apply(one, &Edit::Remove { at: vec![] }).is_err());
}

#[test]
fn a_part_dropped_beside_the_root_wraps_the_whole_layout() {
    let one = "title = \"One\"\n\n[root]\nview = \"builtin:main\"\n";
    let added = apply(
        one,
        &Edit::Add {
            view: "builtin:spaces".into(),
            to: vec![],
            side: Side::Left,
        },
    )
    .expect("adds");
    let layout = parse_layout(&added).expect("reads");
    assert_eq!(
        path_of(&layout, &ViewRef::parse("builtin:spaces").expect("view")),
        Some(vec![0]),
        "{added}"
    );
    assert!(added.starts_with("title = \"One\"\n"), "{added}");
}

/// Every layout herdr ships, by name.
fn shipped() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "terminal board",
            include_str!("../../client/shell/layouts/board.toml"),
        ),
        (
            "window board",
            include_str!("../../../crates/herdr-gpui/layouts/board.toml"),
        ),
        (
            "terminal focus",
            include_str!("../../client/shell/layouts/focus.toml"),
        ),
        (
            "terminal right",
            include_str!("../../client/shell/layouts/right.toml"),
        ),
        (
            "terminal split",
            include_str!("../../client/shell/layouts/split.toml"),
        ),
        (
            "window default",
            include_str!("../../../crates/herdr-gpui/layouts/default.toml"),
        ),
        (
            "window focus",
            include_str!("../../../crates/herdr-gpui/layouts/focus.toml"),
        ),
        (
            "window right",
            include_str!("../../../crates/herdr-gpui/layouts/right.toml"),
        ),
        (
            "window split",
            include_str!("../../../crates/herdr-gpui/layouts/split.toml"),
        ),
        (
            "agent board",
            include_str!("../../../examples/plugins/agent-desk/layouts/board.toml"),
        ),
        (
            "agent desk",
            include_str!("../../../examples/plugins/agent-desk/layouts/desk.toml"),
        ),
    ]
}

fn slot_paths(layout: &Layout) -> Vec<Vec<usize>> {
    fn walk(node: &Node, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        match &node.kind {
            NodeKind::Slot(..) => out.push(path.clone()),
            NodeKind::Split { children, .. } | NodeKind::Stack { children, .. } => {
                for (index, child) in children.iter().enumerate() {
                    path.push(index);
                    walk(child, path, out);
                    path.pop();
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&layout.root, &mut Vec::new(), &mut out);
    out
}

#[test]
fn every_move_between_the_shipped_layouts_parts_keeps_the_views_and_reads() {
    for (name, text) in shipped() {
        let layout = parse_layout(text).expect("ships readable");
        let before = views(text);
        let paths = slot_paths(&layout);
        for from in &paths {
            for to in &paths {
                for side in [
                    Side::Top,
                    Side::Bottom,
                    Side::Left,
                    Side::Right,
                    Side::Center,
                ] {
                    let edit = Edit::Move {
                        from: from.clone(),
                        to: to.clone(),
                        side,
                    };
                    let moved = match apply(text, &edit) {
                        Ok(moved) => moved,
                        Err(err) => {
                            // Why only these: a part dropped on itself stays,
                            // and the terminals may not go into the rail. Any
                            // other refusal is a fault of the edit.
                            assert!(
                                from == to || err.contains("the rail holds `builtin:main`"),
                                "{name} {edit:?}: {err}"
                            );
                            continue;
                        }
                    };
                    assert_eq!(views(&moved), before, "{name} {edit:?}\n{moved}");
                }
            }
        }
    }
}

#[test]
fn parts_written_as_tables_are_rewritten_inline_when_edited() {
    let tables = "title = \"T\"\n\n[root]\ntype = \"row\"\n\n[[root.children]]\nview = \"builtin:spaces\"\n\n[[root.children]]\nview = \"builtin:main\"\n";
    let moved = apply(
        tables,
        &Edit::Move {
            from: vec![0],
            to: vec![1],
            side: Side::Right,
        },
    )
    .expect("moves");
    assert!(!moved.contains("[[root.children]]"), "{moved}");
    let layout = parse_layout(&moved).expect("reads");
    assert_eq!(
        path_of(&layout, &ViewRef::parse("builtin:spaces").expect("view")),
        Some(vec![1]),
        "{moved}"
    );
}

#[test]
fn a_part_wrapped_inside_a_stack_hands_its_id_to_the_wrapper() {
    let stack = "[root]\ntype = \"row\"\nchildren = [\n  { type = \"stack\", id = \"side\", active = \"a\", children = [\n    { id = \"a\", view = \"builtin:usage\" },\n    { id = \"b\", view = \"ex.notes\" },\n  ] },\n  { view = \"builtin:main\" },\n]\n";
    let added = apply(
        stack,
        &Edit::Add {
            view: "builtin:spaces".into(),
            to: vec![0, 0],
            side: Side::Left,
        },
    )
    .expect("wraps");
    let layout = parse_layout(&added).expect("every tab keeps an id");
    assert_eq!(
        path_of(&layout, &ViewRef::parse("builtin:spaces").expect("view")),
        Some(vec![0, 0, 0]),
        "{added}"
    );
    assert!(added.contains("active = \"a\""), "{added}");
}

#[test]
fn a_drop_beside_a_part_that_is_not_there_is_refused() {
    for side in [Side::Left, Side::Right] {
        let err = apply(
            RAIL,
            &Edit::Add {
                view: "builtin:usage".into(),
                to: vec![3],
                side,
            },
        )
        .expect_err("no part 3");
        assert!(err.contains("no part 3"), "{side:?}: {err}");
    }
}

#[test]
fn reordering_the_two_parts_of_a_row_keeps_the_row_and_their_sizes() {
    let two = "[root]\ntype = \"row\"\nresizable = true\ngap = 1\nchildren = [\n  { view = \"builtin:spaces\", size = { px = 200 } },\n  { view = \"builtin:main\", min = { cells = 20 } },\n]\n";
    let moved = apply(
        two,
        &Edit::Move {
            from: vec![0],
            to: vec![1],
            side: Side::Right,
        },
    )
    .expect("reorders");
    assert!(moved.contains("resizable = true"), "{moved}");
    assert!(moved.contains("gap = 1"), "{moved}");
    assert!(
        moved.contains("  { view = \"builtin:main\", min = { cells = 20 } },\n  { view = \"builtin:spaces\", size = { px = 200 } },\n"),
        "{moved}"
    );
}

#[test]
fn a_moved_part_named_like_the_new_stack_gives_the_stack_another_name() {
    let named = "[root]\ntype = \"row\"\nchildren = [\n  { id = \"tabs\", view = \"builtin:spaces\" },\n  { view = \"builtin:files\" },\n  { view = \"builtin:main\" },\n]\n";
    let stacked = apply(
        named,
        &Edit::Move {
            from: vec![0],
            to: vec![1],
            side: Side::Center,
        },
    )
    .expect("stacks");
    assert!(stacked.contains("id = \"tabs-2\""), "{stacked}");
    parse_layout(&stacked).expect("reads");
}

#[test]
fn a_comment_stays_once_and_goes_with_its_part() {
    let added = apply(
        RAIL,
        &Edit::Add {
            view: "builtin:usage".into(),
            to: vec![0],
            side: Side::Right,
        },
    )
    .expect("adds");
    assert_eq!(added.matches("# the side").count(), 1, "{added}");

    let moved = apply(
        RAIL,
        &Edit::Move {
            from: vec![0],
            to: vec![1, 0],
            side: Side::Top,
        },
    )
    .expect("moves");
    assert_eq!(moved.matches("# the side").count(), 1, "{moved}");
    let comment = moved.find("# the side").expect("kept");
    let rail = moved.find("id = \"rail\"").expect("rail");
    let tabs = moved.find("builtin:tabs").expect("tabs");
    assert!(comment < rail && rail < tabs, "{moved}");
    assert!(!moved[comment..rail].contains("builtin:"), "{moved}");
}

#[test]
fn a_stack_made_by_a_drop_on_the_middle_shows_its_tabs() {
    let stacked = apply(
        RAIL,
        &Edit::Move {
            from: vec![2],
            to: vec![1, 0],
            side: Side::Center,
        },
    )
    .expect("stacks");
    let layout = parse_layout(&stacked).expect("reads");
    let stack = layout.find_anywhere("tabs").expect("the new stack");
    assert!(
        matches!(stack.kind, NodeKind::Stack { tabs: true, .. }),
        "{stacked}"
    );
}

#[test]
fn a_drop_on_the_middle_of_a_part_in_a_stack_without_tabs_makes_a_stack_with_them() {
    let plain = r#"[root]
type = "row"
children = [
  { type = "stack", id = "side", children = [
    { id = "spaces", view = "builtin:spaces" },
    { id = "files", view = "builtin:files" },
  ] },
  { view = "builtin:main" },
  { view = "ex.notes" },
]
"#;
    let stacked = apply(
        plain,
        &Edit::Move {
            from: vec![2],
            to: vec![0, 0],
            side: Side::Center,
        },
    )
    .expect("stacks");
    let layout = parse_layout(&stacked).expect("reads");
    let NodeKind::Stack { children, .. } = &layout.find_anywhere("side").expect("side").kind else {
        panic!("side is a stack: {stacked}");
    };
    assert_eq!(children.len(), 2, "{stacked}");
    assert!(
        matches!(children[0].kind, NodeKind::Stack { tabs: true, .. }),
        "{stacked}"
    );
}

fn edit_file_with(text: &str) -> (std::path::PathBuf, EditFile) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "herdr-edit-file-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("mine.toml");
    std::fs::write(&file, text).expect("writes");
    let edit = EditFile::open(file).expect("opens");
    (dir, edit)
}

#[test]
fn an_edit_on_a_file_changed_outside_is_refused_and_the_next_one_goes_through() {
    let (dir, mut edit) = edit_file_with(RAIL);
    let theirs = RAIL.replace("ex.notes", "ex.other");
    std::fs::write(&edit.file, &theirs).expect("writes");
    let remove = Edit::Remove { at: vec![2] };
    assert!(edit.change(&remove).is_err());
    assert_eq!(std::fs::read_to_string(&edit.file).expect("reads"), theirs);
    assert!(!edit.can_undo());
    edit.change(&remove).expect("changes once read again");
    assert!(!std::fs::read_to_string(&edit.file)
        .expect("reads")
        .contains("ex.other"));
    let left: Vec<_> = std::fs::read_dir(&dir)
        .expect("lists")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, vec![std::ffi::OsString::from("mine.toml")]);
}

#[test]
fn an_undo_refused_after_an_outside_change_lets_the_next_edit_through() {
    let (_dir, mut edit) = edit_file_with(RAIL);
    edit.change(&Edit::Remove { at: vec![2] }).expect("changes");
    let theirs = RAIL.replace("ex.notes", "ex.other");
    std::fs::write(&edit.file, &theirs).expect("writes");
    assert!(edit.undo().is_err());
    assert_eq!(std::fs::read_to_string(&edit.file).expect("reads"), theirs);
    edit.change(&Edit::Remove { at: vec![2] })
        .expect("changes the file as drawn now");
}

#[cfg(unix)]
#[test]
fn a_changed_file_keeps_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, mut edit) = edit_file_with(RAIL);
    std::fs::set_permissions(&edit.file, std::fs::Permissions::from_mode(0o600)).expect("sets");
    edit.change(&Edit::Remove { at: vec![2] }).expect("changes");
    let mode = std::fs::metadata(&edit.file)
        .expect("meta")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_drop_on_the_middle_of_the_shown_part_of_a_stack_keeps_it_shown() {
    let plain = r#"[root]
type = "row"
children = [
  { type = "stack", id = "side", active = "spaces", children = [
    { id = "spaces", view = "builtin:spaces" },
    { id = "files", view = "builtin:files" },
  ] },
  { view = "builtin:main" },
  { view = "ex.notes" },
]
"#;
    let stacked = apply(
        plain,
        &Edit::Move {
            from: vec![2],
            to: vec![0, 0],
            side: Side::Center,
        },
    )
    .expect("stacks and still reads");
    let layout = parse_layout(&stacked).expect("reads");
    let NodeKind::Stack { children, .. } = &layout.find_anywhere("side").expect("side").kind else {
        panic!("side is a stack: {stacked}");
    };
    assert_eq!(children[0].id.as_deref(), Some("spaces"), "{stacked}");
    assert!(
        matches!(children[0].kind, NodeKind::Stack { tabs: true, .. }),
        "{stacked}"
    );
}

/// Whether the parts `a` and `b` share a row or column whose boundary drags,
/// each with an id to keep its size under.
fn share_a_draggable_boundary(text: &str, a: &str, b: &str) -> bool {
    let layout = parse_layout(text).unwrap_or_else(|err| panic!("{err}\n{text}"));
    let (a, b) = (
        ViewRef::parse(a).expect("view"),
        ViewRef::parse(b).expect("view"),
    );
    let found = layout.every_node().into_iter().any(|node| {
        let holds = |view: &ViewRef| {
            node.children().iter().any(|child| {
                child.id.is_some()
                    && matches!(&child.kind, NodeKind::Slot(shown, _) if shown == view)
            })
        };
        matches!(
            node.kind,
            NodeKind::Split {
                resizable: true,
                ..
            }
        ) && holds(&a)
            && holds(&b)
    });
    found
}

#[test]
fn a_part_dropped_beside_another_can_be_resized_by_their_boundary() {
    let add = |to: Vec<usize>, side| {
        apply(
            RAIL,
            &Edit::Add {
                view: "ex.todo".into(),
                to,
                side,
            },
        )
        .expect("adds")
    };
    for (to, side, beside) in [
        (vec![1, 1], Side::Left, "builtin:main"),
        (vec![1, 1], Side::Bottom, "builtin:main"),
        (vec![0, 1], Side::Bottom, "builtin:files"),
        (vec![2], Side::Right, "ex.notes"),
    ] {
        let added = add(to, side);
        assert!(
            share_a_draggable_boundary(&added, "ex.todo", beside),
            "{side:?} of {beside}: {added}"
        );
        assert!(
            has_a_boundary_between(&added, "ex.todo", beside),
            "{side:?} of {beside}: {added}"
        );
    }
    // The tab bar keeps its own height.
    let added = add(vec![1, 1], Side::Bottom);
    assert!(
        !share_a_draggable_boundary(&added, "builtin:tabs", "builtin:main"),
        "{added}"
    );
}

/// Whether the terminal offers a boundary between the parts `a` and `b`.
fn has_a_boundary_between(text: &str, a: &str, b: &str) -> bool {
    use crate::screen_layout::model::{Axis, BuiltinView};
    use crate::screen_layout::resolve::{resolve, Choices};
    struct Plain;
    impl Choices for Plain {
        fn natural(&self, view: BuiltinView, axis: Axis) -> Option<u16> {
            (axis == Axis::Column && view == BuiltinView::Tabs).then_some(2)
        }
        fn stack_child(&self, _: &str) -> Option<&str> {
            None
        }
        fn folded(&self, _: &str) -> bool {
            false
        }
        fn dragged(&self, _: &str) -> Option<u16> {
            None
        }
    }
    let layout = parse_layout(text).unwrap_or_else(|err| panic!("{err}\n{text}"));
    let cut = resolve(&layout, ratatui::layout::Rect::new(0, 0, 200, 60), &Plain);
    let rect = |name: &str| {
        cut.slot(&ViewRef::parse(name).expect("view"))
            .expect("placed")
            .rect
    };
    let (a, b) = (rect(a), rect(b));
    let found = cut.dividers.iter().any(|divider| {
        let line = divider.rect;
        match divider.axis {
            Axis::Row => line.x + 1 == a.x.max(b.x) && line.x == a.right().min(b.right()),
            Axis::Column => line.y + 1 == a.y.max(b.y) && line.y == a.bottom().min(b.bottom()),
        }
    });
    found
}

#[test]
fn a_part_dropped_into_a_row_that_already_resizes_gets_a_boundary() {
    let unnamed = r#"[root]
type = "row"
resizable = true
children = [
  { view = "ex.notes" },
  { view = "builtin:main" },
]
"#;
    for side in [Side::Left, Side::Right] {
        let added = apply(
            unnamed,
            &Edit::Add {
                view: "ex.todo".into(),
                to: vec![1],
                side,
            },
        )
        .expect("adds");
        assert!(
            has_a_boundary_between(&added, "ex.todo", "builtin:main"),
            "{side:?}: {added}"
        );
    }
}

#[test]
fn a_part_dropped_on_a_sized_one_leaves_its_id_and_size_to_the_wrapper() {
    let top = "[root]\ntype = \"column\"\nchildren = [\n  { type = \"row\", resizable = true, size = { cells = 10 }, children = [\n    { id = \"board\", view = \"ex.queue\" },\n    { id = \"usage\", view = \"builtin:usage\", size = { cells = 30 } },\n  ] },\n  { view = \"builtin:main\" },\n]\n";
    let added = apply(
        top,
        &Edit::Add {
            view: "builtin:spaces".into(),
            to: vec![0, 1],
            side: Side::Top,
        },
    )
    .expect("wraps");
    let layout = parse_layout(&added).expect("reads");
    let row = &layout.root.children()[0];
    let wrapper = &row.children()[1];
    assert_eq!(wrapper.id.as_deref(), Some("usage"), "{added}");
    assert!(wrapper.size.is_some(), "{added}");
    assert!(
        wrapper
            .children()
            .iter()
            .all(|child| child.id.as_deref() != Some("usage")),
        "{added}"
    );
}
