use super::*;

const COLS: u16 = 106;
const ROWS: u16 = 30;

fn shell() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&panel_config()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(COLS, ROWS).expect("composed");
    state
}

fn mouse(state: &mut ClientShellState, kind: MouseEventKind, column: u16, row: u16) -> bool {
    state
        .handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        })])
        .repaint
}

fn fg_at(frame: &FrameData, x: u16, y: u16) -> u32 {
    frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)].fg
}

fn accent(state: &ClientShellState) -> u32 {
    let mut cell = ratatui::buffer::Cell::default();
    cell.set_fg(state.config.palette.accent);
    crate::protocol::CellData::from_ratatui_cell(&cell).fg
}

fn frame(state: &mut ClientShellState) -> FrameData {
    state.compose(COLS, ROWS).expect("composed").frame
}

fn color_fg(color: ratatui::style::Color) -> u32 {
    let mut cell = ratatui::buffer::Cell::default();
    cell.set_fg(color);
    crate::protocol::CellData::from_ratatui_cell(&cell).fg
}

fn symbol_at(frame: &FrameData, x: u16, y: u16) -> &str {
    &frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)].symbol
}

#[test]
fn resting_dividers_use_the_divider_line_color() {
    let mut state = shell();
    let line = color_fg(state.config.palette.divider_line());
    let frame = frame(&mut state);
    let width = state.hits.sidebar_divider;
    let section = state.hits.sidebar_section_divider;
    assert_eq!(fg_at(&frame, width.x, width.y + 3), line);
    assert_eq!(fg_at(&frame, section.x + 1, section.y), line);
}

#[test]
fn a_hovered_divider_is_drawn_with_a_heavy_line() {
    let mut state = shell();
    let divider = state.hits.sidebar_divider;
    mouse(&mut state, MouseEventKind::Moved, divider.x, divider.y + 3);
    let frame = frame(&mut state);
    assert_eq!(symbol_at(&frame, divider.x, divider.y + 3), "┃");
}

#[test]
fn the_pointer_over_the_sidebar_divider_draws_it_in_the_accent_color() {
    let mut state = shell();
    let divider = state.hits.sidebar_divider;
    let (x, y) = (divider.x, divider.y + 3);
    assert_ne!(fg_at(&frame(&mut state), x, y), accent(&state));

    assert!(mouse(&mut state, MouseEventKind::Moved, x, y));
    assert_eq!(fg_at(&frame(&mut state), x, y + 5), accent(&state));
    assert!(
        !mouse(&mut state, MouseEventKind::Moved, x, y + 1),
        "a move along the same divider draws nothing new"
    );

    assert!(mouse(&mut state, MouseEventKind::Moved, x + 3, y));
    assert_ne!(fg_at(&frame(&mut state), x, y), accent(&state));
}

#[test]
fn the_sidebar_section_divider_stays_in_the_accent_color_while_dragged() {
    let mut state = shell();
    let divider = state.hits.sidebar_section_divider;
    let x = divider.x + 2;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        x,
        divider.y,
    );
    mouse(
        &mut state,
        MouseEventKind::Drag(MouseButton::Left),
        x + 1,
        divider.y + 2,
    );
    let frame = frame(&mut state);
    let moved = state.hits.sidebar_section_divider;
    assert_eq!(fg_at(&frame, moved.x + 1, moved.y), accent(&state));

    mouse(
        &mut state,
        MouseEventKind::Up(MouseButton::Left),
        x,
        moved.y,
    );
    mouse(&mut state, MouseEventKind::Moved, COLS - 2, ROWS - 3);
    let released = self::frame(&mut state);
    assert_ne!(fg_at(&released, moved.x + 1, moved.y), accent(&state));
}

#[test]
fn the_pointer_over_a_pane_split_draws_only_its_line_cells_in_the_accent_color() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let mut pane_surface = surface();
    let mut buffer = Buffer::empty(Rect::new(0, 0, 80, 19));
    for y in 0..19 {
        buffer[(40, y)].set_symbol("│");
    }
    buffer[(40, 0)].set_symbol("x");
    pane_surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
    pane_surface.splits.push(PaneSurfaceSplit {
        direction: PaneSurfaceSplitDirection::Horizontal,
        pos: 40,
        area: SurfaceRect {
            x: 0,
            y: 0,
            width: 80,
            height: 19,
        },
        hit_rect: SurfaceRect {
            x: 40,
            y: 0,
            width: 1,
            height: 19,
        },
        path: vec![false, true],
    });
    state.set_pane_surface(pane_surface);
    state.compose(COLS, 20).expect("split pane surface");
    let split = state.hits.pane_splits[0].clone();
    assert!(mouse(
        &mut state,
        MouseEventKind::Moved,
        split.hit_rect.x,
        split.hit_rect.y + 4
    ));
    let frame = state.compose(COLS, 20).expect("hovered").frame;
    let x = split.hit_rect.x;
    assert_eq!(fg_at(&frame, x, split.area.y + 2), accent(&state));
    assert_ne!(
        fg_at(&frame, x, split.area.y),
        accent(&state),
        "text on the line keeps its color"
    );
}

#[test]
fn an_open_overlay_turns_the_highlight_off() {
    let mut state = shell();
    let divider = state.hits.sidebar_divider;
    mouse(&mut state, MouseEventKind::Moved, divider.x, divider.y + 3);
    state.overlay = Some(ClientShellOverlay::Help(Default::default()));
    let frame = frame(&mut state);
    assert_ne!(fg_at(&frame, divider.x, divider.y + 3), accent(&state));
}

#[test]
fn a_still_pointer_loses_the_highlight_when_the_divider_moves_away() {
    let mut state = shell();
    let divider = state.hits.sidebar_divider;
    mouse(&mut state, MouseEventKind::Moved, divider.x, divider.y + 3);
    state.sidebar_width += 4;
    state.compose(COLS, ROWS).expect("relaid out");
    let moved = state.hits.sidebar_divider;
    let frame = frame(&mut state);
    assert_ne!(fg_at(&frame, moved.x, moved.y + 3), accent(&state));
}

#[test]
fn releasing_a_drag_beyond_a_clamped_divider_ends_its_highlight() {
    let mut state = shell();
    let divider = state.hits.sidebar_divider;
    let y = divider.y + 3;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        divider.x,
        y,
    );
    mouse(
        &mut state,
        MouseEventKind::Drag(MouseButton::Left),
        COLS - 5,
        y,
    );
    state.set_pane_surface(surface());
    state.compose(COLS, ROWS).expect("clamped");
    let clamped = state.hits.sidebar_divider;
    assert!(mouse(
        &mut state,
        MouseEventKind::Up(MouseButton::Left),
        COLS - 5,
        y
    ));
    let frame = frame(&mut state);
    assert_ne!(fg_at(&frame, clamped.x, y), accent(&state));
}

#[test]
fn a_terminal_popup_turns_the_highlight_off() {
    let mut state = shell();
    let divider = state.hits.sidebar_divider;
    state.popup_terminal_id = Some("popup_1".into());
    assert!(!mouse(
        &mut state,
        MouseEventKind::Moved,
        divider.x,
        divider.y + 3
    ));
    let frame = frame(&mut state);
    assert_ne!(fg_at(&frame, divider.x, divider.y + 3), accent(&state));
}

#[test]
fn moving_onto_a_divider_moved_by_the_keyboard_highlights_it() {
    let mut state = shell();
    let divider = state.hits.sidebar_divider;
    let y = divider.y + 3;
    mouse(&mut state, MouseEventKind::Moved, divider.x, y);
    let mut outcome = ClientShellInput::default();
    state.step_sidebar_width(true, &mut outcome);
    state.set_pane_surface(surface());
    state.compose(COLS, ROWS).expect("resized");
    let moved = state.hits.sidebar_divider;
    assert_ne!(moved.x, divider.x);
    assert!(mouse(&mut state, MouseEventKind::Moved, moved.x, y));
    let frame = frame(&mut state);
    assert_eq!(fg_at(&frame, moved.x, y), accent(&state));
}

#[test]
fn a_drag_that_does_not_hold_a_divider_ends_the_hover() {
    let mut state = shell();
    let divider = state.hits.sidebar_divider;
    let y = divider.y + 3;
    mouse(&mut state, MouseEventKind::Moved, divider.x, y);
    assert!(mouse(
        &mut state,
        MouseEventKind::Drag(MouseButton::Middle),
        divider.x,
        y + 1
    ));
    let frame = frame(&mut state);
    assert_ne!(fg_at(&frame, divider.x, y), accent(&state));
}

fn show_toast(state: &mut ClientShellState, position: crate::config::ToastHerdrPosition) {
    state.visible_notification = Some(ClientVisibleNotification {
        endpoint_id: ClientEndpointId::Local,
        event: SemanticNotification {
            kind: SemanticNotificationKind::Custom,
            title: "a notice wide enough to cross the sidebar edge".into(),
            body: Some("body".into()),
            sound: None,
            agent: None,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            position: Some(position),
        },
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(60),
    });
}

#[test]
fn a_notification_over_a_divider_is_neither_hovered_nor_highlighted() {
    let mut state = shell();
    show_toast(&mut state, crate::config::ToastHerdrPosition::TopLeft);
    let before = frame(&mut state);
    let toast = state.hits.notification_toast;
    let divider = state.hits.sidebar_divider;
    let y = toast.y + toast.height / 2;
    let x = divider.x;
    assert!(
        toast.x <= x && x < toast.right() && divider.y <= y && y < divider.bottom(),
        "the toast crosses the sidebar divider"
    );
    mouse(&mut state, MouseEventKind::Moved, x, y);
    assert_eq!(state.hovered_divider, None);
    mouse(&mut state, MouseEventKind::Moved, x, toast.bottom() + 2);
    assert_eq!(
        state.hovered_divider,
        Some(crate::client::shell::divider_highlight::ChromeDivider::SidebarWidth)
    );
    let after = frame(&mut state);
    for row in toast.y..toast.bottom() {
        for col in toast.x..toast.right() {
            assert_eq!(
                symbol_at(&after, col, row),
                symbol_at(&before, col, row),
                "toast cell {col},{row}"
            );
            assert_eq!(
                fg_at(&after, col, row),
                fg_at(&before, col, row),
                "toast cell {col},{row}"
            );
        }
    }
}
