use super::*;
use crate::api::schema::{
    Method, PluginLayoutInfo, PluginViewColumn, PluginViewContent, PluginViewItem,
    PluginViewMenuEntry, PluginViewMoveTarget, PluginViewSelectParams, PluginViewSnapshot,
    PluginViewState, ResponseResult,
};
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};

const DESK: &str = r#"title = "Desk"

[root]
type = "row"
children = [
  { view = "builtin:spaces", size = { cells = 20 } },
  { type = "column", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
  { type = "stack", id = "side", tabs = true, collapsible = true, size = { cells = 16 }, children = [
    { id = "queue", title = "Queue", view = "ex.queue" },
  ] },
]

[prefix_keys]
"y" = "collapse:side"
"#;

pub(super) fn state_choosing(name: &str) -> ClientShellState {
    let mut config = Config::default();
    config.ui.layout = Some(name.to_string());
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state
}

pub(super) fn give_plugin_layout(state: &mut ClientShellState, name: &str, text: &str) {
    state.receive_plugin_layout(Ok(ResponseResult::PluginLayout {
        layout: PluginLayoutInfo {
            layout: name.into(),
            plugin_id: "ex".into(),
            title: "Desk".into(),
        },
        text: text.into(),
    }));
}

fn queue_view() -> PluginViewSnapshot {
    PluginViewSnapshot {
        view: "ex.queue".into(),
        title: "Queue".into(),
        kind: Default::default(),
        revision: 4,
        state: PluginViewState::Ready,
        content: Some(PluginViewContent::List {
            items: vec![PluginViewItem {
                id: "pane_1".into(),
                label: "claude".into(),
                ..PluginViewItem::default()
            }],
        }),
        error: None,
        refreshed_unix_ms: None,
        selectable: true,
        menu: Vec::new(),
        movable: false,
    }
}

fn mouse(state: &mut ClientShellState, steps: &[(MouseEventKind, u16, u16)]) -> ClientShellInput {
    let mut outcome = ClientShellInput::default();
    for (kind, column, row) in steps {
        state.handle_mouse(
            MouseEvent {
                kind: *kind,
                column: *column,
                row: *row,
                modifiers: KeyModifiers::NONE,
            },
            &mut outcome,
        );
    }
    outcome
}

fn click(state: &mut ClientShellState, column: u16, row: u16) -> ClientShellInput {
    mouse(
        state,
        &[
            (MouseEventKind::Down(MouseButton::Left), column, row),
            (MouseEventKind::Up(MouseButton::Left), column, row),
        ],
    )
}

/// The selects the outcome sends, in order.
fn selects(outcome: &ClientShellInput) -> Vec<PluginViewSelectParams> {
    outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => match &request.method {
                Method::PluginViewSelect(params) => Some(params.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// A desk whose queue view holds `view`, drawn once at 100×30.
fn desk_showing(view: PluginViewSnapshot) -> ClientShellState {
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", DESK);
    let active = state.active_endpoint_id.clone();
    state.set_endpoint_methods_for(
        &active,
        Some(vec!["plugin.view.read".into(), "plugin.view.select".into()]),
    );
    state.receive_plugin_view("ex.queue", Ok(ResponseResult::PluginView { view }));
    state.compose(100, 30).expect("compose");
    state
}

/// Where the queue view drew the item `id`.
fn item_at(state: &ClientShellState, id: &str) -> Rect {
    state
        .layout_view_hits
        .iter()
        .find(|hit| {
            matches!(&hit.target, super::super::layout_views::ViewTarget::Item { id: hit_id, .. } if hit_id == id)
        })
        .unwrap_or_else(|| panic!("{id} is drawn"))
        .rect
}

#[test]
fn a_plugin_layout_named_in_config_places_the_shell_parts() {
    let mut state = state_choosing("ex.desk");
    assert!(
        state.screen_layout.is_none(),
        "drawn before the plugin answers"
    );
    give_plugin_layout(&mut state, "ex.desk", DESK);
    let regions = state.layout(100, 30);
    assert_eq!(regions.sidebar, Rect::new(0, 0, 20, 30));
    assert_eq!(regions.pane_surface.x, 20);
    assert_eq!(regions.pane_surface.right(), 84);
}

#[test]
fn a_broken_layout_keeps_the_shell_arrangement_and_says_why() {
    let mut state = state_choosing("ex.desk");
    let before = state.layout(100, 30);
    give_plugin_layout(&mut state, "ex.desk", "[root]\ntype = \"row\"\n");
    assert!(state.screen_layout.is_none());
    assert_eq!(state.layout(100, 30), before);
    let notice = state.visible_endpoint_notice.as_ref().expect("notice");
    assert_eq!(notice.title, "Layout not drawn");
    assert!(notice.body.starts_with("ex.desk: "), "{}", notice.body);
}

#[test]
fn a_prefix_key_of_the_layout_folds_its_stack_and_widens_the_terminals() {
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", DESK);
    state.compose(100, 30).expect("compose");
    let open = state.layout(100, 30).pane_surface;
    let key = crate::input::TerminalKey::new(KeyCode::Char('y'), KeyModifiers::NONE);
    let command = state.layout_prefixed_key(&key).expect("layout prefix key");
    let mut outcome = ClientShellInput::default();
    state.run_layout_command(&command, &mut outcome);
    let folded = state.layout(100, 30).pane_surface;
    assert!(outcome.resize, "the terminals change size");
    assert!(folded.width > open.width, "{open:?} -> {folded:?}");
}

#[test]
fn choosing_a_plugin_item_asks_the_server_to_select_it() {
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", DESK);
    let active = state.active_endpoint_id.clone();
    state.set_endpoint_methods_for(
        &active,
        Some(vec!["plugin.view.read".into(), "plugin.view.select".into()]),
    );
    state.receive_plugin_view(
        "ex.queue",
        Ok(ResponseResult::PluginView { view: queue_view() }),
    );
    state.compose(100, 30).expect("compose");
    let hit = state
        .layout_view_hits
        .iter()
        .find(|hit| hit.view == "ex.queue")
        .expect("the item is drawn")
        .rect;
    let outcome = click(&mut state, hit.x, hit.y);
    let selected = outcome.actions.iter().any(|action| {
        matches!(
            action,
            ClientShellAction::Endpoint { request, .. }
                if matches!(
                    &request.method,
                    Method::PluginViewSelect(params)
                        if params.view == "ex.queue"
                            && params.item_id == "pane_1"
                            && params.revision == Some(4)
                )
        )
    });
    assert!(selected, "{:?}", outcome.actions.len());
}

#[test]
fn the_layout_list_marks_the_shown_layout_and_enter_draws_the_highlighted_one() {
    let mut state = state_choosing(crate::screen_layout::store::DEFAULT_NAME);
    give_plugin_layout(&mut state, "ex.desk", DESK);
    state.open_layout_list((1, 1));
    let labels: Vec<String> = state
        .layout_menu
        .as_ref()
        .expect("list")
        .items()
        .iter()
        .map(|item| item.label.to_string())
        .collect();
    assert_eq!(
        labels,
        vec![
            "● Herdr",
            "  Agent board",
            "  Focus",
            "  Sidebar on the right",
            "  Spaces over files",
            "  Desk",
            "  copy to edit",
            "  edit on screen"
        ]
    );
    let mut outcome = ClientShellInput::default();
    for code in [
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Enter,
    ] {
        let key = crate::input::TerminalKey::new(code, KeyModifiers::NONE);
        assert!(state.handle_layout_key(&key, &mut outcome));
    }
    assert!(state.layout_menu.is_none());
    assert_eq!(
        state
            .screen_layout
            .as_ref()
            .map(|shown| shown.name.as_str()),
        Some("ex.desk")
    );
}

/// Compose time with and without a layout, at one and 16 panes, the desk
/// with a 40-item view. Run with
/// `cargo test --release --lib screen_layout_render_scale_profile -- --ignored --nocapture`.
#[test]
#[ignore = "manual compose profile"]
fn screen_layout_render_scale_profile() {
    const COLS: u16 = 200;
    const ROWS: u16 = 60;
    for panes in [1u16, 16] {
        for (label, layout) in [
            ("none", None),
            (
                "default text",
                Some(super::super::shell_layout::DEFAULT_TOP),
            ),
            ("desk", Some(DESK)),
        ] {
            let mut state = state_choosing(if layout.is_some() {
                "ex.desk"
            } else {
                "default"
            });
            if let Some(text) = layout {
                give_plugin_layout(&mut state, "ex.desk", text);
                let active = state.active_endpoint_id.clone();
                state.set_endpoint_methods_for(&active, Some(vec!["plugin.view.read".into()]));
                let mut view = queue_view();
                view.content = Some(PluginViewContent::List {
                    items: (0..40)
                        .map(|n| PluginViewItem {
                            id: format!("i{n}"),
                            label: format!("item {n}"),
                            badge: Some("CI ok".into()),
                            ..PluginViewItem::default()
                        })
                        .collect(),
                });
                state.receive_plugin_view("ex.queue", Ok(ResponseResult::PluginView { view }));
            }
            let mut surface = surface();
            let width = COLS / panes.min(4);
            let height = ROWS / panes.div_ceil(4);
            let template = surface.panes[0].clone();
            surface.panes = (0..panes)
                .map(|index| {
                    let rect = SurfaceRect {
                        x: (index % 4) * width,
                        y: (index / 4) * height,
                        width,
                        height,
                    };
                    PaneSurfacePane {
                        pane_id: format!("pane_{index}"),
                        rect,
                        inner_rect: rect,
                        ..template.clone()
                    }
                })
                .collect();
            state.set_pane_surface(surface);
            let mut samples = Vec::new();
            for round in 0..600 {
                let started = std::time::Instant::now();
                std::hint::black_box(state.compose(COLS, ROWS).expect("compose"));
                if round >= 100 {
                    samples.push(started.elapsed());
                }
            }
            samples.sort_unstable();
            println!(
                "compose {COLS}x{ROWS} {panes} panes, layout {label}: median {}us p95 {}us",
                samples[samples.len() / 2].as_micros(),
                samples[samples.len() * 95 / 100].as_micros()
            );
        }
    }
}

#[test]
fn slot_options_number_the_spaces_and_stand_the_tabs_in_a_column() {
    const OPTIONS: &str = r##"[root]
type = "row"
children = [
  { view = "builtin:spaces", size = { cells = 20 }, options = { numbers = true, colors = ["#ff0000"] } },
  { view = "builtin:tabs", size = { cells = 12 }, options = { vertical = true, numbers = true } },
  { view = "builtin:main" },
]
"##;
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", OPTIONS);
    let frame = state.compose(80, 12).expect("compose").frame;
    let rows = frame_rows(&frame);
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    let space = state.hits.workspaces.first().expect("a space row").rect;
    let mark = &buffer[(space.x, space.y)];
    assert_eq!(mark.symbol(), "1", "{rows:#?}");
    assert_eq!(mark.fg, ratatui::style::Color::Rgb(255, 0, 0));
    let tabs: Vec<Rect> = state.hits.tabs.iter().map(|(rect, _)| *rect).collect();
    assert!(!tabs.is_empty());
    assert!(
        tabs.iter().all(|rect| rect.x == 20 && rect.width == 12),
        "{tabs:?}"
    );
    assert_eq!(
        tabs.iter().map(|rect| rect.y).collect::<Vec<_>>(),
        (0..tabs.len() as u16).collect::<Vec<_>>(),
        "one tab a row"
    );
}

#[test]
fn a_right_click_opens_the_items_menu_and_enter_runs_its_action() {
    let mut view = queue_view();
    view.menu = vec![PluginViewMenuEntry {
        action: "close".into(),
        title: "Close".into(),
    }];
    let mut state = desk_showing(view);
    let item = item_at(&state, "pane_1");
    mouse(
        &mut state,
        &[(MouseEventKind::Down(MouseButton::Right), item.x, item.y)],
    );
    state.compose(100, 30).expect("compose with the menu");
    let mut outcome = ClientShellInput::default();
    for code in [KeyCode::Down, KeyCode::Enter] {
        let key = crate::input::TerminalKey::new(code, KeyModifiers::NONE);
        assert!(state.handle_layout_key(&key, &mut outcome));
    }
    let sent = selects(&outcome);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].item_id, "pane_1");
    assert_eq!(sent[0].action.as_deref(), Some("close"));
    assert!(state.layout_menu.is_none());
}

#[test]
fn a_dragged_item_drops_into_a_tree_group_or_before_an_item() {
    let leaf = |id: &str| PluginViewItem {
        id: id.into(),
        label: id.into(),
        ..PluginViewItem::default()
    };
    let mut view = queue_view();
    view.selectable = false;
    view.movable = true;
    view.content = Some(PluginViewContent::Tree {
        items: vec![
            PluginViewItem {
                children: vec![leaf("c")],
                ..leaf("g")
            },
            leaf("b"),
            leaf("d"),
        ],
    });
    let mut state = desk_showing(view);
    let drag = |state: &mut ClientShellState, from: &str, to: &str| {
        let (from, to) = (item_at(state, from), item_at(state, to));
        selects(&mouse(
            state,
            &[
                (MouseEventKind::Down(MouseButton::Left), from.x + 2, from.y),
                (MouseEventKind::Drag(MouseButton::Left), to.x + 2, to.y),
                (MouseEventKind::Up(MouseButton::Left), to.x + 2, to.y),
            ],
        ))
    };
    let into = drag(&mut state, "b", "g");
    assert_eq!(
        into[0].move_to,
        Some(PluginViewMoveTarget {
            parent_id: Some("g".into()),
            before_id: None,
        })
    );
    let before = drag(&mut state, "d", "b");
    assert_eq!(
        before[0].move_to,
        Some(PluginViewMoveTarget {
            parent_id: None,
            before_id: Some("b".into()),
        })
    );
}

#[test]
fn a_card_dragged_to_another_column_drops_before_a_card_or_last_in_the_column() {
    const BOARD: &str = r#"[root]
type = "row"
children = [
  { type = "column", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
  { view = "ex.queue", size = { cells = 54 } },
]
"#;
    let card = |id: &str| PluginViewItem {
        id: id.into(),
        label: id.into(),
        ..PluginViewItem::default()
    };
    let column = |id: &str, items: Vec<PluginViewItem>| PluginViewColumn {
        id: id.into(),
        title: id.into(),
        items,
        ..PluginViewColumn::default()
    };
    let mut view = queue_view();
    view.movable = true;
    view.content = Some(PluginViewContent::Board {
        columns: vec![
            column("todo", vec![card("a1"), card("a2")]),
            column("doing", Vec::new()),
            column("done", vec![card("c1")]),
        ],
    });
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", BOARD);
    let active = state.active_endpoint_id.clone();
    state.set_endpoint_methods_for(
        &active,
        Some(vec!["plugin.view.read".into(), "plugin.view.select".into()]),
    );
    state.receive_plugin_view("ex.queue", Ok(ResponseResult::PluginView { view }));
    state.compose(100, 30).expect("compose");
    let drag = |state: &mut ClientShellState, from: Rect, to: (u16, u16)| {
        selects(&mouse(
            state,
            &[
                (
                    MouseEventKind::Down(MouseButton::Left),
                    from.x + 2,
                    from.y + 1,
                ),
                (MouseEventKind::Drag(MouseButton::Left), to.0, to.1),
                (MouseEventKind::Up(MouseButton::Left), to.0, to.1),
            ],
        ))
    };
    let (a1, c1) = (item_at(&state, "a1"), item_at(&state, "c1"));
    let before = drag(&mut state, a1, (c1.x + 2, c1.y + 1));
    assert_eq!(before[0].item_id, "a1");
    assert_eq!(
        before[0].move_to,
        Some(PluginViewMoveTarget {
            parent_id: Some("done".into()),
            before_id: Some("c1".into()),
        })
    );
    let doing = state
        .layout_view_hits
        .iter()
        .find(|hit| hit.target == super::super::layout_views::ViewTarget::Column("doing".into()))
        .expect("the empty column is a drop place")
        .rect;
    let a2 = item_at(&state, "a2");
    let last = drag(&mut state, a2, (doing.x + 2, doing.y + 5));
    assert_eq!(
        last[0].move_to,
        Some(PluginViewMoveTarget {
            parent_id: Some("doing".into()),
            before_id: None,
        })
    );
}

#[test]
fn a_card_held_over_the_next_mark_of_a_narrow_board_reaches_the_next_column() {
    const NARROW: &str = r#"[root]
type = "row"
children = [
  { type = "column", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
  { view = "ex.queue", size = { cells = 24 }, options = { vertical = false } },
]
"#;
    let card = |id: &str| PluginViewItem {
        id: id.into(),
        label: id.into(),
        ..PluginViewItem::default()
    };
    let mut view = queue_view();
    view.movable = true;
    view.content = Some(PluginViewContent::Board {
        columns: vec![
            PluginViewColumn {
                id: "todo".into(),
                title: "todo".into(),
                items: vec![card("a1")],
                ..PluginViewColumn::default()
            },
            PluginViewColumn {
                id: "doing".into(),
                title: "doing".into(),
                ..PluginViewColumn::default()
            },
        ],
    });
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", NARROW);
    let active = state.active_endpoint_id.clone();
    state.set_endpoint_methods_for(
        &active,
        Some(vec!["plugin.view.read".into(), "plugin.view.select".into()]),
    );
    state.receive_plugin_view("ex.queue", Ok(ResponseResult::PluginView { view }));
    state.compose(100, 30).expect("compose");
    let hit = |state: &ClientShellState, target: super::super::layout_views::ViewTarget| {
        state
            .layout_view_hits
            .iter()
            .find(|hit| hit.target == target)
            .map(|hit| hit.rect)
    };
    let next = hit(
        &state,
        super::super::layout_views::ViewTarget::FirstColumn(1),
    )
    .expect("the › mark");
    let a1 = item_at(&state, "a1");
    mouse(
        &mut state,
        &[
            (MouseEventKind::Down(MouseButton::Left), a1.x + 2, a1.y + 1),
            (MouseEventKind::Drag(MouseButton::Left), next.x, next.y),
        ],
    );
    state.compose(100, 30).expect("compose after paging");
    let doing = hit(
        &state,
        super::super::layout_views::ViewTarget::Column("doing".into()),
    )
    .expect("the next column shows while the card is held");
    let sent = selects(&mouse(
        &mut state,
        &[(
            MouseEventKind::Up(MouseButton::Left),
            doing.x + 2,
            doing.y + 3,
        )],
    ));
    assert_eq!(
        sent[0].move_to,
        Some(PluginViewMoveTarget {
            parent_id: Some("doing".into()),
            before_id: None,
        })
    );
}

#[test]
fn a_board_in_a_side_slot_stacks_scrolls_as_one_and_takes_drops_in_any_column() {
    const SIDE: &str = r#"[root]
type = "row"
children = [
  { type = "column", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
  { view = "ex.queue", size = { cells = 24 } },
]
"#;
    let column = |id: &str, cards: std::ops::Range<usize>| PluginViewColumn {
        id: id.into(),
        title: id.into(),
        items: cards
            .map(|n| PluginViewItem {
                id: format!("{id}{n}"),
                label: format!("{id}{n}"),
                ..PluginViewItem::default()
            })
            .collect(),
        ..PluginViewColumn::default()
    };
    let mut view = queue_view();
    view.movable = true;
    view.content = Some(PluginViewContent::Board {
        columns: vec![column("todo", 0..12), column("doing", 0..0)],
    });
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", SIDE);
    let active = state.active_endpoint_id.clone();
    state.set_endpoint_methods_for(
        &active,
        Some(vec!["plugin.view.read".into(), "plugin.view.select".into()]),
    );
    state.receive_plugin_view("ex.queue", Ok(ResponseResult::PluginView { view }));
    state.compose(100, 30).expect("compose");
    use super::super::layout_views::ViewTarget;
    let find = |state: &ClientShellState, wanted: &dyn Fn(&ViewTarget) -> bool| {
        state
            .layout_view_hits
            .iter()
            .find(|hit| wanted(&hit.target))
            .map(|hit| hit.rect)
    };
    let first = item_at(&state, "todo0");
    mouse(
        &mut state,
        &[(MouseEventKind::ScrollDown, first.x + 2, first.y + 1)],
    );
    state.compose(100, 30).expect("compose scrolled");
    assert_eq!(item_at(&state, "todo1").y, first.y, "one card a step");
    let top = |state: &ClientShellState| {
        state
            .layout_view_hits
            .iter()
            .find_map(|hit| match &hit.target {
                ViewTarget::Item { id, .. } => Some(id.clone()),
                _ => None,
            })
            .expect("a card")
    };
    let at = (first.x + 2, first.y + 1);
    mouse(&mut state, &[(MouseEventKind::ScrollDown, at.0, at.1); 30]);
    state.compose(100, 30).expect("compose at the end");
    let end = top(&state);
    mouse(&mut state, &[(MouseEventKind::ScrollUp, at.0, at.1)]);
    state.compose(100, 30).expect("compose one step up");
    assert_ne!(top(&state), end, "one step up moves from the end");
    mouse(&mut state, &[(MouseEventKind::ScrollUp, at.0, at.1); 30]);
    mouse(&mut state, &[(MouseEventKind::ScrollDown, at.0, at.1)]);
    state.compose(100, 30).expect("compose near the top");

    // Held over the ↓ mark, the board pages until the last column shows.
    let held = item_at(&state, "todo1");
    mouse(
        &mut state,
        &[(
            MouseEventKind::Down(MouseButton::Left),
            held.x + 2,
            held.y + 1,
        )],
    );
    let doing = (0..5)
        .find_map(|_| {
            let doing = find(
                &state,
                &|target| matches!(target, ViewTarget::StackedColumn { id, .. } if id == "doing"),
            );
            if doing.is_none() {
                let down = find(
                    &state,
                    &|target| matches!(target, ViewTarget::StackScroll(to) if *to > 1),
                )
                .expect("the ↓ mark");
                mouse(
                    &mut state,
                    &[(MouseEventKind::Drag(MouseButton::Left), down.x, down.y)],
                );
                state.compose(100, 30).expect("compose paged");
            }
            doing
        })
        .expect("the last column shows while the card is held");
    let sent = selects(&mouse(
        &mut state,
        &[(
            MouseEventKind::Up(MouseButton::Left),
            doing.x + 2,
            doing.y + 1,
        )],
    ));
    assert_eq!(sent[0].item_id, "todo1");
    assert_eq!(
        sent[0].move_to,
        Some(PluginViewMoveTarget {
            parent_id: Some("doing".into()),
            before_id: None,
        })
    );
}

#[test]
fn dragging_a_layout_boundary_resizes_its_child_and_the_terminals() {
    const RESIZABLE: &str = r#"[root]
type = "row"
resizable = true
children = [
  { id = "list", view = "builtin:spaces", size = { cells = 20 }, min = { cells = 10 }, max = { cells = 40 } },
  { type = "column", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
]
"#;
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", RESIZABLE);
    state.compose(100, 30).expect("compose");
    let divider = state
        .layout_hits
        .as_ref()
        .and_then(|cut| cut.dividers.first().cloned())
        .expect("a boundary");
    let outcome = mouse(
        &mut state,
        &[
            (
                MouseEventKind::Down(MouseButton::Left),
                divider.rect.x,
                divider.rect.y,
            ),
            (MouseEventKind::Drag(MouseButton::Left), 29, divider.rect.y),
            (MouseEventKind::Up(MouseButton::Left), 29, divider.rect.y),
        ],
    );
    assert!(outcome.resize);
    assert_eq!(
        state.layout(100, 30).sidebar.width,
        29,
        "the line takes the last of its 30 columns"
    );
    assert!(state.chrome_drag.is_none());
}

#[test]
fn dragging_a_boundary_away_from_the_terminals_repaints_without_a_resize() {
    const BESIDE: &str = r#"[root]
type = "column"
children = [
  { type = "row", resizable = true, size = { cells = 10 }, children = [
    { id = "board", view = "ex.queue" },
    { id = "usage", view = "builtin:usage", size = { cells = 30 } },
  ] },
  { view = "builtin:main" },
]
"#;
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", BESIDE);
    state.compose(100, 30).expect("compose");
    let divider = state
        .layout_hits
        .as_ref()
        .and_then(|cut| cut.dividers.first().cloned())
        .expect("a boundary");
    let outcome = mouse(
        &mut state,
        &[
            (
                MouseEventKind::Down(MouseButton::Left),
                divider.rect.x,
                divider.rect.y,
            ),
            (
                MouseEventKind::Drag(MouseButton::Left),
                divider.rect.x - 5,
                divider.rect.y,
            ),
        ],
    );
    assert!(outcome.repaint);
    assert!(!outcome.resize);
}

#[test]
fn an_open_overlay_keeps_every_key_from_the_terminals() {
    const PAGED: &str = r#"[root]
view = "builtin:main"

[[overlays]]
id = "page"
root = { view = "ex.queue" }
"#;
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", PAGED);
    let mut outcome = ClientShellInput::default();
    state.run_layout_command(
        &crate::screen_layout::model::Command::Overlay("page".into()),
        &mut outcome,
    );
    state.compose(100, 30).expect("compose");
    for code in [KeyCode::Char('x'), KeyCode::Char('q'), KeyCode::Tab] {
        let key = crate::input::TerminalKey::new(code, KeyModifiers::NONE);
        let mut outcome = ClientShellInput::default();
        assert!(state.handle_layout_key(&key, &mut outcome), "{code:?}");
        assert!(outcome.actions.is_empty(), "{code:?} reached a pane");
    }
    let mut outcome = ClientShellInput::default();
    let esc = crate::input::TerminalKey::new(KeyCode::Esc, KeyModifiers::NONE);
    state.handle_layout_key(&esc, &mut outcome);
    assert!(state.layout_overlay.is_none());
}

#[test]
fn the_layout_list_takes_a_click_while_the_built_in_layout_is_shown() {
    let mut state = state_choosing(crate::screen_layout::store::DEFAULT_NAME);
    give_plugin_layout(&mut state, "ex.desk", DESK);
    state.open_layout_list((1, 1));
    state.compose(100, 30).expect("compose with the list");
    let at = state
        .layout_store
        .choices()
        .iter()
        .position(|choice| choice.name == "ex.desk")
        .expect("listed after the built-in layouts");
    let (row, _) = *state
        .layout_menu
        .as_ref()
        .expect("list")
        .rows
        .iter()
        .find(|(_, index)| *index == at)
        .expect("its row");
    click(&mut state, row.x + 1, row.y);
    assert_eq!(
        state
            .screen_layout
            .as_ref()
            .map(|shown| shown.name.as_str()),
        Some("ex.desk")
    );
}

#[test]
fn a_plugin_answer_for_a_server_no_longer_shown_is_dropped() {
    let mut state = state_choosing("ex.desk");
    let active = state.active_endpoint_id.clone();
    state.set_endpoint_methods_for(&active, Some(vec!["plugin.layout.list".into()]));
    let mut outcome = ClientShellInput::default();
    state.tick_layouts(std::time::Instant::now(), &mut outcome);
    let request_id = outcome
        .actions
        .iter()
        .find_map(|action| match action {
            ClientShellAction::EndpointQuery { request, .. } => Some(request.id.clone()),
            _ => None,
        })
        .expect("the layouts are asked for");
    let boot = state.endpoint_boot_id(&active).expect("boot").to_string();
    // The cache moved to a restarted server before the answer came.
    state.layout_plugins.owner = Some((active.clone(), "boot-9".into()));
    let changed = state.handle_endpoint_query_result(
        &active,
        &boot,
        &request_id,
        Ok(ResponseResult::PluginLayoutList {
            layouts: vec![PluginLayoutInfo {
                layout: "ex.desk".into(),
                plugin_id: "ex".into(),
                title: "Desk".into(),
            }],
        }),
    );
    assert!(!changed);
    assert!(state.layout_plugins.to_read.is_empty());
}

#[test]
fn a_missing_layout_is_reported_by_a_server_without_plugin_layouts() {
    let mut state = state_choosing("nope");
    let active = state.active_endpoint_id.clone();
    state.set_endpoint_methods_for(&active, Some(vec!["pane.read".into()]));
    let mut outcome = ClientShellInput::default();
    state.tick_layouts(std::time::Instant::now(), &mut outcome);
    let notice = state.visible_endpoint_notice.as_ref().expect("notice");
    assert_eq!(notice.title, "Layout not drawn");
    assert!(notice.body.starts_with("nope: "), "{}", notice.body);
}

#[test]
fn a_right_click_on_a_built_in_part_is_left_to_the_shell() {
    let mut state = desk_showing(queue_view());
    let main = state
        .layout_hits
        .as_ref()
        .and_then(|cut| cut.builtin(crate::screen_layout::model::BuiltinView::Main))
        .expect("main");
    let mut outcome = ClientShellInput::default();
    let taken = state.handle_layout_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: main.x + 2,
            row: main.y + 2,
            modifiers: KeyModifiers::NONE,
        },
        &mut outcome,
    );
    assert!(!taken);
}

#[test]
fn the_wheel_scrolls_a_view_past_its_highlighted_item() {
    let mut view = queue_view();
    view.content = Some(PluginViewContent::List {
        items: (0..60)
            .map(|n| PluginViewItem {
                id: format!("i{n}"),
                label: format!("item {n}"),
                ..PluginViewItem::default()
            })
            .collect(),
    });
    let mut state = desk_showing(view);
    let first = item_at(&state, "i0");
    // A click highlights the first item; the wheel then moves away from it.
    state
        .layout_view_uis
        .entry("ex.queue".into())
        .or_default()
        .highlighted = Some(0);
    mouse(
        &mut state,
        &[(MouseEventKind::ScrollDown, first.x, first.y); 4],
    );
    state.compose(100, 30).expect("compose");
    assert_eq!(state.layout_view_uis["ex.queue"].scroll, 12);
    assert!(
        !state
            .layout_view_hits
            .iter()
            .any(|hit| matches!(&hit.target, super::super::layout_views::ViewTarget::Item { id, .. } if id == "i0"))
    );
}

#[test]
fn a_drop_after_the_view_changed_sends_nothing() {
    let mut view = queue_view();
    view.selectable = false;
    view.movable = true;
    view.content = Some(PluginViewContent::List {
        items: ["a", "b"]
            .into_iter()
            .map(|id| PluginViewItem {
                id: id.into(),
                label: id.into(),
                ..PluginViewItem::default()
            })
            .collect(),
    });
    let mut state = desk_showing(view.clone());
    let (a, b) = (item_at(&state, "a"), item_at(&state, "b"));
    let mut outcome = mouse(
        &mut state,
        &[(MouseEventKind::Down(MouseButton::Left), a.x + 2, a.y)],
    );
    view.revision += 1;
    state.receive_plugin_view("ex.queue", Ok(ResponseResult::PluginView { view }));
    let up = mouse(
        &mut state,
        &[(MouseEventKind::Up(MouseButton::Left), b.x + 2, b.y)],
    );
    outcome.actions.extend(up.actions);
    assert!(selects(&outcome).is_empty());
    assert!(state.chrome_drag.is_none());
}

#[test]
fn a_column_of_more_tabs_than_rows_keeps_the_focused_tab_and_the_new_tab_row() {
    const COLUMN: &str = r#"[root]
type = "row"
children = [
  { view = "builtin:tabs", size = { cells = 12 }, options = { vertical = true } },
  { view = "builtin:main" },
]
"#;
    let mut many = snapshot();
    let workspace = many.focused_workspace_id.clone().expect("a space");
    let template = many.tabs[0].clone();
    many.tabs = (0..10)
        .map(|n| {
            let mut tab = template.clone();
            tab.tab_id = format!("t{n}");
            tab.label = format!("tab {n}");
            tab.workspace_id = workspace.clone();
            tab.focused = n == 8;
            tab
        })
        .collect();
    let mut config = Config::default();
    config.ui.layout = Some("ex.desk".into());
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(many));
    state.set_pane_surface(surface());
    give_plugin_layout(&mut state, "ex.desk", COLUMN);
    // Why 120 wide: a narrower window keeps the compact arrangement.
    state.compose(120, 5).expect("compose");
    let shown: Vec<&str> = state.hits.tabs.iter().map(|(_, id)| id.as_str()).collect();
    assert_eq!(shown, vec!["t5", "t6", "t7", "t8"]);
    assert_eq!(state.hits.new_tab.y, 4);
}

#[test]
fn copy_to_edit_never_writes_over_a_file_that_appeared_after_the_scan() {
    let layouts = std::env::temp_dir().join(format!(
        "herdr-layout-copy-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&layouts).expect("layouts");
    let mut state = state_choosing(crate::screen_layout::store::DEFAULT_NAME);
    // Someone wrote this name after the client last looked.
    std::fs::write(layouts.join("default-copy.toml"), "# theirs\n").expect("theirs");
    let mut outcome = ClientShellInput::default();
    state.copy_layout_into(&layouts, &mut outcome);
    assert_eq!(
        std::fs::read_to_string(layouts.join("default-copy.toml")).expect("theirs"),
        "# theirs\n"
    );
    let copied = layouts.join("default-copy-2.toml").exists();
    let _ = std::fs::remove_dir_all(&layouts);
    assert!(copied);
}

#[test]
fn a_files_part_below_the_space_list_stands_beside_it_not_over_it() {
    let state = state_choosing(crate::screen_layout::store::DEFAULT_NAME);
    let mut layout = state.layout(100, 30);
    layout.sidebar = Rect::new(0, 0, 20, 15);
    layout.files_region = Some(Rect::new(0, 15, 20, 15));
    assert!(!state.files_in_sidebar(&layout));
    layout.files_region = Some(Rect::new(0, 2, 20, 13));
    assert!(state.files_in_sidebar(&layout));
}

#[test]
fn a_frame_waiting_for_the_terminals_keeps_the_tabs_in_their_column() {
    const COLUMN: &str = r#"[root]
type = "row"
children = [
  { view = "builtin:tabs", size = { cells = 12 }, options = { vertical = true } },
  { view = "builtin:main" },
]
"#;
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", COLUMN);
    state.compose(120, 30).expect("compose");
    state.invalidate_pane_surface();
    assert!(state.stale_pane_frame.is_some());
    state.compose(120, 30).expect("waiting frame");
    let tabs: Vec<Rect> = state.hits.tabs.iter().map(|(rect, _)| *rect).collect();
    assert!(!tabs.is_empty());
    assert!(
        tabs.iter().all(|rect| rect.x == 0 && rect.width == 12),
        "{tabs:?}"
    );
}

#[test]
fn a_slow_server_still_gives_every_shown_view_a_read() {
    const THREE: &str = r#"[root]
type = "row"
children = [
  { view = "ex.a", size = { cells = 20 } },
  { view = "ex.b", size = { cells = 20 } },
  { view = "ex.c", size = { cells = 20 } },
  { view = "builtin:main" },
]
"#;
    let mut state = state_choosing("ex.three");
    let active = state.active_endpoint_id.clone();
    state.set_endpoint_methods_for(&active, Some(vec!["plugin.view.read".into()]));
    let start = std::time::Instant::now();
    // The first tick takes the server; the layout comes after it.
    state.tick_layouts(start, &mut ClientShellInput::default());
    give_plugin_layout(&mut state, "ex.three", THREE);
    state.compose(120, 30).expect("compose");
    let boot = state.endpoint_boot_id(&active).expect("boot").to_string();
    let mut asked = Vec::new();
    // Each read comes back only after the refresh interval has passed.
    for turn in 1..=3u64 {
        let mut outcome = ClientShellInput::default();
        let now = start + std::time::Duration::from_secs(3600 * turn);
        state.tick_layouts(now, &mut outcome);
        let (request_id, view) = outcome
            .actions
            .iter()
            .find_map(|action| match action {
                ClientShellAction::EndpointQuery { request, .. } => match &request.method {
                    Method::PluginViewRead(params) => {
                        Some((request.id.clone(), params.view.clone()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("a read each turn");
        let mut view_snapshot = queue_view();
        view_snapshot.view = view.clone();
        state.handle_endpoint_query_result(
            &active,
            &boot,
            &request_id,
            Ok(ResponseResult::PluginView {
                view: view_snapshot,
            }),
        );
        asked.push(view);
    }
    asked.sort();
    assert_eq!(asked, vec!["ex.a", "ex.b", "ex.c"]);
}

#[test]
fn a_restarted_server_forgets_the_plugin_items_and_their_menu_before_the_next_poll() {
    let mut view = queue_view();
    view.menu = vec![PluginViewMenuEntry {
        action: "close".into(),
        title: "Close".into(),
    }];
    let mut state = desk_showing(view);
    // The answers belong to the server shown, as a poll records.
    let active = state.active_endpoint_id.clone();
    let boot = state.endpoint_boot_id(&active).expect("boot").to_string();
    state.layout_plugins.owner = Some((active, boot));
    let item = item_at(&state, "pane_1");
    mouse(
        &mut state,
        &[(MouseEventKind::Down(MouseButton::Right), item.x, item.y)],
    );
    assert!(state.layout_menu.is_some());
    let mut restarted = snapshot();
    restarted.boot_id = "boot-2".into();
    state.set_snapshot(Box::new(restarted));
    assert!(state.layout_plugins.cache.view("ex.queue").is_none());
    assert!(state.layout_menu.is_none());
}

#[test]
fn a_view_that_recovers_after_a_timeout_is_drawn_again() {
    let mut state = desk_showing(queue_view());
    state.receive_plugin_view(
        "ex.queue",
        Err(ClientShellEndpointError {
            code: Some("timeout".into()),
            message: "timed out".into(),
        }),
    );
    assert!(state
        .layout_plugins
        .cache
        .view("ex.queue")
        .is_some_and(|held| held.error.is_some()));
    assert!(state.receive_plugin_view(
        "ex.queue",
        Ok(ResponseResult::PluginView { view: queue_view() })
    ));
}

#[test]
fn a_new_theme_goes_under_the_layouts_colours_and_stays_after_it() {
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(
        &mut state,
        "ex.desk",
        &format!("{DESK}\n[colors]\npanel = \"#112233\"\n"),
    );
    let panel = ratatui::style::Color::Rgb(0x11, 0x22, 0x33);
    assert_eq!(state.config.palette.panel_bg, panel);
    let mut theme = state.layout_base_palette.clone().expect("a base");
    theme.accent = ratatui::style::Color::Rgb(1, 2, 3);
    state.set_theme_palette(theme.clone());
    assert_eq!(state.config.palette.panel_bg, panel);
    assert_eq!(state.config.palette.accent, theme.accent);
    state.run_layout_command(
        &crate::screen_layout::model::Command::Layout(
            crate::screen_layout::store::DEFAULT_NAME.into(),
        ),
        &mut ClientShellInput::default(),
    );
    assert_eq!(state.config.palette, theme);
}

#[test]
fn the_compact_arrangement_closes_a_layout_overlay_and_rests_its_keys() {
    const PAGED: &str = r#"[root]
view = "builtin:main"

[[overlays]]
id = "page"
root = { view = "ex.queue" }

[keys]
"alt-shift-p" = "overlay:page"
"#;
    let mut state = state_choosing("ex.desk");
    give_plugin_layout(&mut state, "ex.desk", PAGED);
    let mut outcome = ClientShellInput::default();
    state.run_layout_command(
        &crate::screen_layout::model::Command::Overlay("page".into()),
        &mut outcome,
    );
    let narrow = state.config.mobile_width_threshold;
    state.compose(narrow, 30).expect("compose");
    assert!(state.layout_overlay.is_none());
    assert!(state.layout_overlay_hits.is_none());
    let key =
        crate::input::TerminalKey::new(KeyCode::Char('P'), KeyModifiers::ALT | KeyModifiers::SHIFT);
    assert!(state.layout_direct_key(&key).is_none());
}

#[test]
fn a_sidebar_right_of_the_terminals_keeps_its_edge_and_divider_on_its_left() {
    let mut state = state_choosing("herdr.right");
    let frame = state.compose(100, 30).expect("compose").frame;
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    let sidebar = state.layout(100, 30).sidebar;
    assert_eq!(sidebar.right(), 100, "the preset puts it on the right");
    assert_eq!(
        buffer[(sidebar.x, 5)].symbol(),
        "│",
        "its edge faces the terminals"
    );
    assert_ne!(
        buffer[(99, 5)].symbol(),
        "│",
        "no edge at the window's border"
    );
    let divider = state.hits.sidebar_divider;
    assert_eq!((divider.x, divider.width), (sidebar.x, 1));
    let before = sidebar.width;
    mouse(
        &mut state,
        &[
            (MouseEventKind::Down(MouseButton::Left), divider.x, 5),
            (MouseEventKind::Drag(MouseButton::Left), divider.x - 4, 5),
            (MouseEventKind::Up(MouseButton::Left), divider.x - 4, 5),
        ],
    );
    assert_eq!(
        state.layout(100, 30).sidebar.width,
        before + 4,
        "dragged left, it widens"
    );
    let mut outcome = ClientShellInput::default();
    state.step_sidebar_width(false, &mut outcome);
    assert_eq!(
        state.layout(100, 30).sidebar.width,
        before + 2,
        "a step narrows it by 2"
    );
}

#[test]
fn a_sidebar_right_of_the_terminals_draws_at_any_size_folded_or_with_two_machines() {
    for remote in [false, true] {
        for collapsed in [false, true] {
            let mut state = state_choosing("herdr.right");
            if remote {
                let profile = super::endpoints::remote_profile();
                let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
                state.set_endpoint_catalog(&[profile]);
                state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);
                state.set_endpoint_snapshot(&endpoint_id, Box::new(snapshot()));
            }
            state.sidebar_collapsed = collapsed;
            for cols in [1u16, 2, 5, 19, 40, 80, 200] {
                for rows in [0u16, 1, 2, 3, 24, 60] {
                    let case = format!("remote={remote} collapsed={collapsed} {cols}x{rows}");
                    state.compose(cols, rows).expect(&case);
                    let sidebar = state.layout(cols, rows).sidebar;
                    let divider = state.hits.sidebar_divider;
                    if !divider.is_empty() {
                        assert!(
                            divider.x == sidebar.x || divider.x + 1 == sidebar.right(),
                            "{case}: {divider:?} on {sidebar:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn every_built_in_layout_leaves_a_way_back_to_the_layout_list() {
    for name in ["herdr.board", "herdr.focus", "herdr.right", "herdr.split"] {
        let mut state = state_choosing(name);
        state.compose(100, 30).expect("compose");
        let shown = state.screen_layout.as_ref().expect("drawn");
        let keyed = shown.keys.taken.is_empty() && !shown.layout.prefix_keys.is_empty();
        assert!(!state.hits.global_launcher.is_empty() || keyed, "{name}");
    }
}

/// The symbol drawn at a cell of the composed frame.
fn symbol_at(state: &mut ClientShellState, x: u16, y: u16) -> String {
    let frame = state.compose(100, 40).expect("compose").frame;
    frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)]
        .symbol
        .clone()
}

#[test]
fn a_layouts_boundaries_show_a_line_that_lights_up_under_the_pointer_and_drags() {
    for (name, expected) in [
        ("herdr.board", ["rail", "top", "usage"].as_slice()),
        ("herdr.split", ["rail", "spaces"].as_slice()),
    ] {
        let mut state = state_choosing(name);
        state.compose(100, 40).expect("compose");
        let dividers = state.layout_hits.as_ref().expect("a cut").dividers.clone();
        let children: Vec<&str> = dividers.iter().map(|d| d.child.as_str()).collect();
        for child in expected {
            assert!(children.contains(child), "{name}: {child} in {children:?}");
        }
        for divider in dividers {
            let (x, y) = (divider.rect.x, divider.rect.y);
            let (light, heavy) = if divider.rect.width == 1 {
                ("│", "┃")
            } else {
                ("─", "━")
            };
            assert_eq!(symbol_at(&mut state, x, y), light, "{name} {divider:?}");
            mouse(&mut state, &[(MouseEventKind::Moved, x, y)]);
            assert_eq!(symbol_at(&mut state, x, y), heavy, "{name} {divider:?}");
            let (to_x, to_y) = if divider.rect.width == 1 {
                (x - 2, y)
            } else {
                (x, y - 2)
            };
            mouse(
                &mut state,
                &[
                    (MouseEventKind::Down(MouseButton::Left), x, y),
                    (MouseEventKind::Drag(MouseButton::Left), to_x, to_y),
                ],
            );
            assert_eq!(
                symbol_at(&mut state, to_x, to_y),
                heavy,
                "{name}: the line follows the pointer {divider:?}"
            );
            assert!(
                state.pane_surface.is_none(),
                "{name}: drawn while the resized terminals are awaited"
            );
            mouse(
                &mut state,
                &[
                    (MouseEventKind::Drag(MouseButton::Left), x, y),
                    (MouseEventKind::Up(MouseButton::Left), x, y),
                    (MouseEventKind::Moved, 99, 39),
                ],
            );
        }
    }
}

fn preferences_file(test: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "herdr-layout-choice-{test}-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    path
}

fn attach(path: &std::path::Path, config_layout: Option<&str>) -> ClientShellState {
    let mut config = Config::default();
    config.ui.layout = config_layout.map(str::to_string);
    let mut state = ClientShellState::new(
        ClientShellConfig::from_config(&config).with_preferences_path(path.to_path_buf()),
    );
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state
}

fn run(state: &mut ClientShellState, command: crate::screen_layout::model::Command) {
    state.run_layout_command(&command, &mut ClientShellInput::default());
}

#[test]
fn a_picked_layout_is_drawn_again_after_a_detach() {
    let path = preferences_file("picked");
    let mut first = attach(&path, None);
    run(
        &mut first,
        crate::screen_layout::model::Command::Layout("herdr.focus".into()),
    );
    drop(first);

    let again = attach(&path, None);

    assert_eq!(again.chosen_layout_name(), "herdr.focus");
    assert!(again.screen_layout.is_some());
    let _ = std::fs::remove_file(path);
}

#[test]
fn the_next_layout_key_is_remembered_too() {
    let path = preferences_file("next");
    let mut first = attach(&path, None);
    run(&mut first, crate::screen_layout::model::Command::NextLayout);
    let picked = first.chosen_layout_name().to_string();
    drop(first);

    assert_ne!(picked, "default");
    assert_eq!(attach(&path, None).chosen_layout_name(), picked);
    let _ = std::fs::remove_file(path);
}

#[test]
fn going_back_to_the_shell_arrangement_is_remembered_over_the_config_layout() {
    let path = preferences_file("back");
    let mut first = attach(&path, Some("herdr.right"));
    run(
        &mut first,
        crate::screen_layout::model::Command::Layout("default".into()),
    );
    drop(first);

    let again = attach(&path, Some("herdr.right"));

    assert_eq!(again.chosen_layout_name(), "default");
    assert!(again.screen_layout.is_none());
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_config_layout_written_while_detached_wins_over_the_remembered_pick() {
    let path = preferences_file("config");
    let mut first = attach(&path, None);
    run(
        &mut first,
        crate::screen_layout::model::Command::Layout("herdr.focus".into()),
    );
    drop(first);

    let again = attach(&path, Some("herdr.right"));

    assert_eq!(again.chosen_layout_name(), "herdr.right");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_remembered_layout_that_is_gone_draws_the_shell_arrangement_and_stays_remembered() {
    let path = preferences_file("gone");
    let mut first = attach(&path, None);
    run(
        &mut first,
        crate::screen_layout::model::Command::Layout("gone".into()),
    );
    drop(first);

    let mut again = attach(&path, None);
    again.persist_chrome_preferences(&mut ClientShellInput::default());

    assert_eq!(again.chosen_layout_name(), "gone");
    assert!(again.screen_layout.is_none());
    assert_eq!(attach(&path, None).chosen_layout_name(), "gone");
    let _ = std::fs::remove_file(path);
}

#[test]
fn writing_the_config_layout_while_attached_forgets_the_pick() {
    let path = preferences_file("reload");
    let mut state = attach(&path, None);
    run(
        &mut state,
        crate::screen_layout::model::Command::Layout("herdr.focus".into()),
    );

    state.config.layout = Some("herdr.right".into());
    state.config_layout_written(None, &mut ClientShellInput::default());
    drop(state);

    assert_eq!(attach(&path, None).chosen_layout_name(), "default");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_pick_dropped_at_attach_stays_dropped_when_the_config_layout_goes_back() {
    let path = preferences_file("dropped");
    let mut first = attach(&path, None);
    run(
        &mut first,
        crate::screen_layout::model::Command::Layout("herdr.focus".into()),
    );
    drop(first);
    let mut second = attach(&path, Some("herdr.right"));

    second.config.layout = None;
    second.config_layout_written(Some("herdr.right"), &mut ClientShellInput::default());
    drop(second);

    assert_eq!(attach(&path, None).chosen_layout_name(), "default");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_pick_dropped_at_attach_stays_dropped_without_any_other_write() {
    let path = preferences_file("quiet");
    let mut first = attach(&path, None);
    run(
        &mut first,
        crate::screen_layout::model::Command::Layout("herdr.focus".into()),
    );
    drop(first);
    drop(attach(&path, Some("herdr.right")));

    assert_eq!(attach(&path, None).chosen_layout_name(), "default");
    let _ = std::fs::remove_file(path);
}

#[test]
fn another_clients_unrelated_write_keeps_the_layout_picked_here() {
    let path = preferences_file("two");
    let mut here = attach(&path, None);
    let mut there = attach(&path, None);
    run(
        &mut here,
        crate::screen_layout::model::Command::Layout("herdr.focus".into()),
    );

    there.persist_chrome_preferences(&mut ClientShellInput::default());

    assert_eq!(attach(&path, None).chosen_layout_name(), "herdr.focus");
    let _ = std::fs::remove_file(path);
}

const RESIZABLE_DESK: &str = r#"[root]
type = "row"
resizable = true
children = [
  { id = "list", view = "builtin:spaces", size = { cells = 20 }, min = { cells = 10 }, max = { cells = 40 } },
  { type = "column", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
]
"#;

fn attach_desk(path: &std::path::Path) -> ClientShellState {
    let mut state = attach(path, Some("ex.desk"));
    give_plugin_layout(&mut state, "ex.desk", RESIZABLE_DESK);
    state.compose(100, 30).expect("compose");
    state
}

fn drag_first_boundary_to(state: &mut ClientShellState, column: u16) {
    let divider = state
        .layout_hits
        .as_ref()
        .and_then(|cut| cut.dividers.first().cloned())
        .expect("a boundary");
    mouse(
        state,
        &[
            (
                MouseEventKind::Down(MouseButton::Left),
                divider.rect.x,
                divider.rect.y,
            ),
            (
                MouseEventKind::Drag(MouseButton::Left),
                column,
                divider.rect.y,
            ),
            (
                MouseEventKind::Up(MouseButton::Left),
                column,
                divider.rect.y,
            ),
        ],
    );
}

#[test]
fn a_dragged_layout_size_is_drawn_again_after_a_detach() {
    let path = preferences_file("sizes");
    let mut first = attach_desk(&path);
    drag_first_boundary_to(&mut first, 29);
    drop(first);

    let again = attach_desk(&path);

    assert_eq!(again.layout(100, 30).sidebar.width, 29);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_dragged_size_stays_with_its_layout() {
    let path = preferences_file("sizes-other");
    let mut first = attach_desk(&path);
    drag_first_boundary_to(&mut first, 29);
    drop(first);

    let mut other = attach(&path, Some("ex.other"));
    give_plugin_layout(&mut other, "ex.other", RESIZABLE_DESK);
    other.compose(100, 30).expect("compose");

    let fresh_path = preferences_file("sizes-fresh");
    let fresh = attach_desk(&fresh_path).layout(100, 30).sidebar.width;
    assert_eq!(other.layout(100, 30).sidebar.width, fresh);
    assert_ne!(fresh, 29);
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(fresh_path);
}

#[test]
fn another_clients_unrelated_write_keeps_the_sizes_dragged_here() {
    let path = preferences_file("sizes-two");
    let mut here = attach_desk(&path);
    let mut there = attach_desk(&path);
    drag_first_boundary_to(&mut here, 29);

    there.persist_chrome_preferences(&mut ClientShellInput::default());

    assert_eq!(attach_desk(&path).layout(100, 30).sidebar.width, 29);
    let _ = std::fs::remove_file(path);
}

#[test]
fn sizes_dragged_in_two_clients_both_stay() {
    const TWO_BOUNDARIES: &str = r#"[root]
type = "row"
resizable = true
children = [
  { id = "list", view = "builtin:spaces", size = { cells = 20 }, min = { cells = 10 }, max = { cells = 40 } },
  { type = "column", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
  { id = "side", view = "builtin:usage", size = { cells = 20 }, min = { cells = 10 }, max = { cells = 40 } },
]
"#;
    let open = |path: &std::path::Path| {
        let mut state = attach(path, Some("ex.desk"));
        give_plugin_layout(&mut state, "ex.desk", TWO_BOUNDARIES);
        state.compose(100, 30).expect("compose");
        state
    };
    let boundary = |state: &ClientShellState, child: &str| {
        state
            .layout_hits
            .as_ref()
            .and_then(|cut| cut.dividers.iter().find(|d| d.child == child).cloned())
            .expect("a boundary")
    };
    let drag = |state: &mut ClientShellState, child: &str, by: i32| {
        let divider = boundary(state, child);
        let to = u16::try_from(i32::from(divider.rect.x) + by).expect("on screen");
        mouse(
            state,
            &[
                (
                    MouseEventKind::Down(MouseButton::Left),
                    divider.rect.x,
                    divider.rect.y,
                ),
                (MouseEventKind::Drag(MouseButton::Left), to, divider.rect.y),
                (MouseEventKind::Up(MouseButton::Left), to, divider.rect.y),
            ],
        );
    };
    let path = preferences_file("sizes-both");
    let mut here = open(&path);
    let mut there = open(&path);

    drag(&mut here, "list", 5);
    drag(&mut there, "side", -5);

    let saved = preferences::load(&path).expect("saved").layout_sizes;
    let desk = saved.get("ex.desk").expect("desk sizes");
    assert!(desk.contains_key("list"), "{desk:?}");
    assert!(desk.contains_key("side"), "{desk:?}");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_wider_terminal_after_a_detach_still_widens_the_growing_part() {
    const NAMED_GROWER: &str = r#"[root]
type = "row"
resizable = true
children = [
  { id = "list", view = "builtin:spaces" },
  { id = "side", view = "builtin:usage" },
  { type = "column", id = "work", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
]
"#;
    let open = |path: &std::path::Path| {
        let mut state = attach(path, Some("ex.desk"));
        give_plugin_layout(&mut state, "ex.desk", NAMED_GROWER);
        state.compose(100, 30).expect("compose");
        state
    };
    let path = preferences_file("sizes-wider");
    let mut first = open(&path);
    let dividers = first
        .layout_hits
        .as_ref()
        .map(|cut| cut.dividers.clone())
        .unwrap_or_default();
    for divider in dividers {
        mouse(
            &mut first,
            &[
                (
                    MouseEventKind::Down(MouseButton::Left),
                    divider.rect.x,
                    divider.rect.y,
                ),
                (
                    MouseEventKind::Drag(MouseButton::Left),
                    divider.rect.x + 2,
                    divider.rect.y,
                ),
                (
                    MouseEventKind::Up(MouseButton::Left),
                    divider.rect.x + 2,
                    divider.rect.y,
                ),
            ],
        );
    }
    let narrow = first.layout(100, 30).pane_surface.width;
    drop(first);

    let mut again = open(&path);
    again.compose(160, 40).expect("compose");

    assert_eq!(again.layout(160, 40).pane_surface.width, narrow + 60);
    let _ = std::fs::remove_file(path);
}

#[test]
fn reading_a_new_config_layout_keeps_a_pick_another_client_made_under_it() {
    let path = preferences_file("reload-two");
    let mut here = attach(&path, None);
    let mut there = attach(&path, None);
    here.config.layout = Some("herdr.right".into());
    here.config_layout_written(None, &mut ClientShellInput::default());
    run(
        &mut here,
        crate::screen_layout::model::Command::Layout("herdr.focus".into()),
    );

    there.config.layout = Some("herdr.right".into());
    there.config_layout_written(None, &mut ClientShellInput::default());

    assert_eq!(
        attach(&path, Some("herdr.right")).chosen_layout_name(),
        "herdr.focus"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_held_size_never_replaces_one_another_client_dragged() {
    const GROWERS: &str = r#"[root]
type = "row"
resizable = true
children = [
  { id = "list", view = "builtin:spaces" },
  { id = "side", view = "builtin:usage" },
  { type = "column", id = "work", children = [ { view = "builtin:tabs" }, { view = "builtin:main" } ] },
]
"#;
    let open = |path: &std::path::Path| {
        let mut state = attach(path, Some("ex.desk"));
        give_plugin_layout(&mut state, "ex.desk", GROWERS);
        state.compose(100, 30).expect("compose");
        state
    };
    let drag = |state: &mut ClientShellState, child: &str, by: i32| {
        let divider = state
            .layout_hits
            .as_ref()
            .and_then(|cut| cut.dividers.iter().find(|d| d.child == child).cloned())
            .unwrap_or_else(|| panic!("a boundary sizing {child}"));
        let to = u16::try_from(i32::from(divider.rect.x) + by).expect("on screen");
        mouse(
            state,
            &[
                (
                    MouseEventKind::Down(MouseButton::Left),
                    divider.rect.x,
                    divider.rect.y,
                ),
                (MouseEventKind::Drag(MouseButton::Left), to, divider.rect.y),
                (MouseEventKind::Up(MouseButton::Left), to, divider.rect.y),
            ],
        );
        divider
    };
    let path = preferences_file("held");
    let mut here = open(&path);
    let mut there = open(&path);
    drag(&mut here, "list", 4);
    let dragged_here = preferences::load(&path).expect("saved").layout_sizes["ex.desk"]["list"];

    let side = drag(&mut there, "side", 4);

    assert!(
        side.held.iter().any(|(child, _)| child == "list"),
        "{:?}",
        side.held
    );
    let saved = preferences::load(&path).expect("saved").layout_sizes;
    assert_eq!(saved["ex.desk"]["list"], dragged_here);
    assert!(saved["ex.desk"].contains_key("side"));
    let _ = std::fs::remove_file(path);
}
