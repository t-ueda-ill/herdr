use super::*;
use crate::config::{AgentSidebarToken, AgentsSidebarLayout};

fn agent(
    pane_id: &str,
    workspace_id: &str,
    name: &str,
    status: AgentStatus,
    seq: u64,
) -> ClientShellAgent {
    ClientShellAgent {
        pane_id: pane_id.into(),
        workspace_id: workspace_id.into(),
        tab_id: format!("tab_{workspace_id}"),
        name: Some(name.into()),
        display_agent: None,
        agent: Some("pi".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: status,
        state_change_seq: seq,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    }
}

/// Two spaces, `alpha` with two agents and `beta` with one.
fn two_space_snapshot() -> ClientShellSnapshot {
    let mut projected = snapshot();
    let mut beta = projected.workspaces[0].clone();
    projected.workspaces[0].workspace_id = "ws_a".into();
    projected.workspaces[0].label = "alpha".into();
    beta.workspace_id = "ws_b".into();
    beta.label = "beta".into();
    beta.number = 2;
    beta.focused = false;
    projected.workspaces.push(beta);
    projected.focused_workspace_id = Some("ws_a".into());
    projected.tabs = ["ws_a", "ws_b"]
        .into_iter()
        .map(|workspace_id| ClientShellTab {
            tab_id: format!("tab_{workspace_id}"),
            workspace_id: workspace_id.into(),
            number: 1,
            label: "1".into(),
            custom_label: false,
            zoomed: false,
            focused: workspace_id == "ws_a",
            agent_status: AgentStatus::Idle,
        })
        .collect();
    projected.panes = ["p1", "p2", "p3"]
        .into_iter()
        .map(|pane_id| {
            let mut pane = projected.panes[0].clone();
            pane.pane_id = pane_id.into();
            pane.workspace_id = if pane_id == "p3" { "ws_b" } else { "ws_a" }.into();
            pane.tab_id = format!("tab_{}", pane.workspace_id);
            pane.focused = pane_id == "p1";
            pane
        })
        .collect();
    projected.agents = vec![
        agent("p1", "ws_a", "first", AgentStatus::Idle, 1),
        agent("p2", "ws_a", "second", AgentStatus::Blocked, 2),
        agent("p3", "ws_b", "third", AgentStatus::Working, 3),
    ];
    projected
}

fn nested_state(config: Config, projected: ClientShellSnapshot) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state
}

fn hit_y(state: &ClientShellState, pane_id: &str) -> u16 {
    state
        .hits
        .agents
        .iter()
        .find(|(_, id)| id == pane_id)
        .unwrap_or_else(|| panic!("agent row for {pane_id}"))
        .0
        .y
}

fn workspace_y(state: &ClientShellState, workspace_id: &str) -> u16 {
    state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.workspace_id == workspace_id)
        .unwrap_or_else(|| panic!("workspace row for {workspace_id}"))
        .rect
        .y
}

#[test]
fn nested_is_the_default_agents_layout() {
    assert_eq!(
        Config::default().ui.sidebar.agents.layout,
        AgentsSidebarLayout::Nested
    );
}

#[test]
fn nested_layout_draws_each_agent_under_its_space_without_an_agents_panel() {
    let mut state = nested_state(Config::default(), two_space_snapshot());
    let frame = state.compose(106, 30).expect("nested sidebar frame");
    let text = frame_rows(&frame).join("\n");

    assert!(!text.contains(" agents"), "frame: {text}");
    assert_eq!(state.hits.sidebar_section_divider, Rect::default());
    let alpha = workspace_y(&state, "ws_a");
    let beta = workspace_y(&state, "ws_b");
    for pane_id in ["p1", "p2"] {
        let y = hit_y(&state, pane_id);
        assert!(
            alpha < y && y < beta,
            "{pane_id} at {y} should sit between alpha {alpha} and beta {beta}"
        );
    }
    assert!(hit_y(&state, "p3") > beta);
}

#[test]
fn nested_workspace_hit_covers_only_the_space_rows() {
    let mut state = nested_state(Config::default(), two_space_snapshot());
    state.compose(106, 30).expect("nested sidebar frame");
    let alpha = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.workspace_id == "ws_a")
        .expect("alpha hit")
        .rect;
    let first_agent = hit_y(&state, "p1");
    assert!(
        alpha.bottom() <= first_agent,
        "space hit {alpha:?} overlaps agent row at {first_agent}"
    );
}

#[test]
fn nested_agent_row_shows_agent_and_state_without_repeating_the_space() {
    let mut state = nested_state(Config::default(), two_space_snapshot());
    let frame = state.compose(106, 30).expect("nested sidebar frame");
    let rows = frame_rows(&frame);
    let line = &rows[hit_y(&state, "p3") as usize];
    assert!(line.contains("third"), "row: {line}");
    assert!(!line.contains("beta"), "row: {line}");
}

#[test]
fn clicking_a_nested_agent_row_focuses_its_pane() {
    let mut state = nested_state(Config::default(), two_space_snapshot());
    state.compose(106, 30).expect("nested sidebar frame");
    let rect = state
        .hits
        .agents
        .iter()
        .find(|(_, id)| id == "p3")
        .expect("p3 row")
        .0;
    let click = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + 2,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let [ClientShellAction::Endpoint { request, .. }] = &click.actions[..] else {
        panic!(
            "nested agent row should focus through the endpoint API: {:?}",
            click.actions
        );
    };
    assert!(matches!(
        &request.method,
        crate::api::schema::Method::PaneFocus(target) if target.pane_id == "p3"
    ));
}

#[test]
fn priority_sort_orders_agents_within_their_space() {
    let mut config = Config::default();
    config.ui.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    let mut state = nested_state(config, two_space_snapshot());
    state.compose(106, 30).expect("nested sidebar frame");
    assert!(
        hit_y(&state, "p2") < hit_y(&state, "p1"),
        "blocked agent should come first within alpha"
    );
    assert!(hit_y(&state, "p1") < workspace_y(&state, "ws_b"));
}

#[test]
fn nested_rows_setting_sets_the_child_row_tokens() {
    let mut config = Config::default();
    config.ui.sidebar.agents.nested_rows = vec![vec![AgentSidebarToken::StateText]];
    let mut state = nested_state(config, two_space_snapshot());
    let frame = state.compose(106, 30).expect("nested sidebar frame");
    let rows = frame_rows(&frame);
    let line = &rows[hit_y(&state, "p2") as usize];
    assert!(line.contains("blocked"), "row: {line}");
    assert!(!line.contains("second"), "row: {line}");
}

#[test]
fn an_active_agent_view_shows_the_flat_agents_panel_in_its_order() {
    let mut projected = two_space_snapshot();
    projected.agent_view_label = Some("review".into());
    projected.agent_order = vec!["p3".into(), "p1".into()];
    let mut state = nested_state(Config::default(), projected);
    let frame = state.compose(106, 30).expect("agent view frame");
    let text = frame_rows(&frame).join("\n");
    assert!(text.contains("review"), "frame: {text}");
    let order = state
        .hits
        .agents
        .iter()
        .map(|(_, id)| id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(order, vec!["p3", "p1"]);
    assert!(
        hit_y(&state, "p3") > workspace_y(&state, "ws_b"),
        "flat list sits below the spaces"
    );
}

#[test]
fn panel_layout_keeps_the_separate_agents_panel() {
    let mut config = Config::default();
    config.ui.sidebar.agents.layout = AgentsSidebarLayout::Panel;
    let mut state = nested_state(config, two_space_snapshot());
    let frame = state.compose(106, 30).expect("panel sidebar frame");
    let text = frame_rows(&frame).join("\n");
    assert!(text.contains(" agents"), "frame: {text}");
    assert!(hit_y(&state, "p1") > workspace_y(&state, "ws_b"));
}

#[test]
fn agents_of_a_collapsed_space_group_stay_hidden_with_their_space() {
    let mut projected = two_space_snapshot();
    for (workspace, linked) in projected.workspaces.iter_mut().zip([false, true]) {
        workspace.worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: linked,
        });
    }
    projected.focused_workspace_id = Some("ws_a".into());
    let mut state = nested_state(Config::default(), projected);
    state.collapsed_groups.insert("repo".into());
    state.compose(106, 30).expect("collapsed group frame");
    assert!(state.hits.agents.iter().all(|(_, id)| id != "p3"));
    assert!(state.hits.agents.iter().any(|(_, id)| id == "p1"));
}

#[test]
fn the_last_agent_of_a_space_taller_than_the_sidebar_can_be_scrolled_to() {
    let mut projected = two_space_snapshot();
    projected.agents = (0..30)
        .map(|index| {
            agent(
                &format!("p{index}"),
                "ws_a",
                &format!("agent{index}"),
                AgentStatus::Idle,
                index,
            )
        })
        .collect();
    let mut state = nested_state(Config::default(), projected);
    state.compose(106, 20).expect("nested sidebar frame");
    assert!(state.hits.agents.iter().all(|(_, id)| id != "p29"));
    state.workspace_scroll = usize::MAX;
    state.compose(106, 20).expect("scrolled sidebar frame");
    assert!(
        state.hits.agents.iter().any(|(_, id)| id == "p29"),
        "the trailing agent is drawn once scrolled to the end"
    );
}

#[test]
fn nested_agents_keep_the_configured_row_gap_between_them() {
    let distance = |row_gap: u16| {
        let mut config = Config::default();
        config.ui.sidebar.agents.row_gap = row_gap;
        let mut state = nested_state(config, two_space_snapshot());
        state.compose(106, 30).expect("nested sidebar frame");
        (
            hit_y(&state, "p2") - hit_y(&state, "p1"),
            workspace_y(&state, "ws_b") - hit_y(&state, "p2"),
        )
    };
    let (between, after) = distance(0);
    assert_eq!(
        distance(1),
        (between + 1, after),
        "no gap after the last agent"
    );
}

#[test]
fn an_agent_row_taller_than_the_sidebar_still_draws_clipped() {
    let mut config = Config::default();
    config.ui.sidebar.agents.nested_rows = vec![vec![AgentSidebarToken::StateText]; 16];
    let mut state = nested_state(config, two_space_snapshot());
    state.compose(106, 12).expect("short sidebar frame");
    // The first agent of the focused space, past its own rows.
    state.workspace_scroll = 1;
    state.compose(106, 12).expect("scrolled sidebar frame");
    assert!(
        !state.hits.agents.is_empty(),
        "an agent row is drawn even though its rows exceed the body"
    );
}

#[test]
fn the_sidebar_settings_section_starts_on_the_current_agents_layout() {
    for (layout, selected) in [
        (AgentsSidebarLayout::Nested, 0),
        (AgentsSidebarLayout::Panel, 1),
    ] {
        let mut config = Config::default();
        config.ui.sidebar.agents.layout = layout;
        let mut state = nested_state(config, two_space_snapshot());
        state.open_settings_overlay();
        let mut outcome = ClientShellInput::default();
        state.select_settings_section(ClientSettingsSection::Sidebar, &mut outcome);
        let frame = state.compose(106, 30).expect("settings frame");
        let text = frame_rows(&frame).join("\n");
        assert!(text.contains("under each space"), "frame: {text}");
        assert!(text.contains("separate panel"), "frame: {text}");
        assert!(matches!(
            state.overlay,
            Some(ClientShellOverlay::Settings(ClientSettingsOverlay { selected: s, .. })) if s == selected
        ));
        state.move_settings_selection(5);
        assert!(matches!(
            state.overlay,
            Some(ClientShellOverlay::Settings(ClientSettingsOverlay {
                selected: 1,
                ..
            }))
        ));
    }
}

#[test]
fn a_space_list_a_layout_places_on_its_own_lists_no_agents_in_either_agent_layout() {
    for agents in [AgentsSidebarLayout::Nested, AgentsSidebarLayout::Panel] {
        for (layout, listed) in [("default", true), ("herdr.split", false)] {
            let mut config = Config::default();
            config.ui.sidebar.agents.layout = agents;
            config.ui.layout = Some(layout.into());
            let mut state = nested_state(config, two_space_snapshot());
            state.compose(106, 30).expect("frame");
            assert_eq!(
                !state.hits.agents.is_empty(),
                listed,
                "{agents:?} in {layout}: {:?}",
                state.hits.agents
            );
        }
    }
}
