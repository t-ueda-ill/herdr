//! The pane surface: the server's cells drawn as text runs, keys and IME
//! text sent to the focused pane, and the grid size reported back so the
//! server sizes its terminals to the window.

use std::ops::Range;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, fill, point, px, rgb, rgba, size, App, Bounds, ClipboardItem, Context,
    ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Render, ScrollDelta, ScrollEvent, SharedString, Size, Styled,
    UTF16Selection, Window,
};
use herdr::api::schema::PaneSelectionReadParams;
use herdr::protocol::{ClientMouseKind, ClientPaneInputEvent, PaneSurfaceFrame, PaneSurfaceSplit};

use crate::cells::{background_spans, row_runs, Palette, Rgb};
use crate::glyphs::{self, Corner, Piece};
use crate::input::{key_event, mouse_event, text_event, KeyPress, ALT, CONTROL, SHIFT, SUPER};
use crate::selection::{self, Selection};

/// What a press started, followed until the button is let go.
enum Gesture {
    /// Selecting text in a pane whose program does not take the mouse.
    Select,
    /// Moving the line between panes.
    Split { split: PaneSurfaceSplit, grab: i32 },
    /// Passing the press, drags and release to the pane's program.
    Forward,
}

/// The selection's tint over the cells, translucent so the text shows.
const SELECTION_TINT: u32 = 0x5b7bd6;
const LINK_UNDERLINE: u32 = 0x58a6ff;
const POPUP_BORDER: u32 = 0x5b7bd6;

/// One element per row of `frame`, its runs placed at their columns.
/// The font size that fits a glyph `measured` wide into `available`, or
/// `None` when it fits already. Why shrink rather than clip: a symbol the
/// terminal counts as one cell (`○`, `②`, `■`) often comes from a fallback
/// font that draws it two cells wide, and half a symbol reads as another.
fn fitted_size(font_size: Pixels, measured: Pixels, available: Pixels) -> Option<Pixels> {
    // Why a little slack: a glyph a hair wider than its cells looks right.
    let slack = px(0.5);
    (measured > available + slack && measured > px(0.))
        .then(|| font_size * (f32::from(available) / f32::from(measured)))
}

/// The width the window's fonts give `text`, fallbacks included.
type Measure<'a> = dyn Fn(&str, bool) -> Pixels + 'a;

/// Where the rows are drawn: their top left corner in the window, and the
/// window's device pixels for each of its pixels.
#[derive(Clone, Copy)]
struct Placement {
    origin: (f32, f32),
    scale: f32,
}

impl Placement {
    /// The device pixel nearest `at`, a position from the rows' corner on
    /// one axis. Why from the window's corner: GPUI draws there, so only
    /// an edge snapped there lands on a whole device pixel.
    fn device(&self, at: f32, axis_origin: f32) -> f32 {
        ((axis_origin + at) * self.scale).round()
    }

    fn logical(&self, device: f32, axis_origin: f32) -> f32 {
        device / self.scale - axis_origin
    }
}

/// The `start..end` of `count` cells of `size` from cell `first`. Why each
/// edge a product of its own index: `size * a + size * b` can round apart
/// from `size * (a + b)`, and the next cell's edge would then snap to
/// another device pixel, leaving a seam.
fn cell_edges(size: f32, first: u16, count: u16) -> (f32, f32) {
    (
        size * f32::from(first),
        size * f32::from(first.saturating_add(count)),
    )
}

/// The shapes that draw a box-drawing character or block element of
/// `color` in the cells `left..right` of a row `top..bottom`. Why built in
/// device pixels: a line then has one whole thickness in every cell, and
/// meets the lines of the next cells exactly.
fn glyph_shapes(
    ch: char,
    (left, right): (f32, f32),
    (top, bottom): (f32, f32),
    font_size: f32,
    color: Rgb,
    at: Placement,
) -> Option<Vec<gpui::Div>> {
    let (ox, oy) = at.origin;
    let (x0, x1) = (at.device(left, ox), at.device(right, ox));
    let (y0, y1) = (at.device(top, oy), at.device(bottom, oy));
    let metrics = glyphs::Metrics::for_font(x1 - x0, y1 - y0, font_size * at.scale);
    let pieces = glyphs::pieces(ch, metrics)?;
    // A piece's span in device pixels, in its cell, back in the row's own
    // pixels: across from the pane's left, down from the row's top.
    let down = |y: f32, h: f32| {
        let (from, length) = glyphs::fit(y0 + y, y0 + y + h, y0, y1);
        (at.logical(from, oy) - top, length / at.scale)
    };
    let across = |x: f32, w: f32| {
        let (from, length) = glyphs::fit(x0 + x, x0 + x + w, x0, x1);
        (at.logical(from, ox), length / at.scale)
    };
    Some(
        pieces
            .iter()
            .map(|piece| match *piece {
                Piece::Rect { x, y, w, h, alpha } => {
                    let (x, w) = across(x, w);
                    let (y, h) = down(y, h);
                    // Why the cast is safe: alpha is between 0 and 1.
                    let alpha = (alpha * 255.).round() as u32;
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .bg(rgba((color << 8) | alpha))
                }
                Piece::Arc {
                    x,
                    y,
                    w,
                    h,
                    thickness,
                    corner,
                } => {
                    let (x, w) = across(x, w);
                    let (y, h) = down(y, h);
                    let line = px(thickness / at.scale);
                    let radius = px(w.min(h));
                    let el = div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .border_color(rgb(color));
                    match corner {
                        Corner::TopLeft => el.border_t(line).border_l(line).rounded_tl(radius),
                        Corner::TopRight => el.border_t(line).border_r(line).rounded_tr(radius),
                        Corner::BottomRight => el.border_b(line).border_r(line).rounded_br(radius),
                        Corner::BottomLeft => el.border_b(line).border_l(line).rounded_bl(radius),
                    }
                }
            })
            .collect(),
    )
}

fn frame_rows(
    frame: &herdr::protocol::FrameData,
    palette: &Palette,
    cell: Size<Pixels>,
    font_size: Pixels,
    measure: &Measure<'_>,
    at: Placement,
) -> Vec<gpui::Div> {
    let mut rows = Vec::new();
    let width = f32::from(cell.width);
    let height = f32::from(cell.height);
    for row in 0..frame.height {
        let runs = row_runs(frame, row, palette);
        let mut line = div().relative().w_full().h(cell.height).flex_none();
        let (top, bottom) = cell_edges(height, row, 1);
        let (ox, oy) = at.origin;
        // Why the row's own edges snapped too: rows of one background then
        // meet without a seam at fractional scales.
        let back_top = at.logical(at.device(top, oy), oy) - top;
        let back_height = at.logical(at.device(bottom, oy), oy) - top - back_top;
        for span in background_spans(&runs) {
            let (from, to) = cell_edges(width, span.column, span.width);
            let from = at.logical(at.device(from, ox), ox);
            let to = at.logical(at.device(to, ox), ox);
            line = line.child(
                div()
                    .absolute()
                    .top(px(back_top))
                    .left(px(from))
                    .w(px(to - from))
                    .h(px(back_height))
                    .bg(rgb(span.color)),
            );
        }
        for run in runs {
            let left = cell.width * f32::from(run.column);
            let mut chars = run.text.chars();
            // Why decorated ones stay with the font: the font's underline
            // and strike line up with those of the text beside them.
            let decorated = run.underline || run.strikethrough;
            let drawn = match (chars.next(), chars.next()) {
                (Some(ch), None) if !decorated => glyph_shapes(
                    ch,
                    cell_edges(width, run.column, run.width),
                    (top, bottom),
                    f32::from(font_size),
                    run.foreground,
                    at,
                ),
                _ => None,
            };
            if let Some(shapes) = drawn {
                line = line.children(shapes);
                continue;
            }
            // Why each run placed at its own column and never wrapped: a
            // glyph a fraction wider than the measured cell would otherwise
            // push the run onto a hidden line.
            let mut text = div()
                .absolute()
                .top_0()
                .left(left)
                .h(cell.height)
                .whitespace_nowrap()
                .text_color(rgb(run.foreground))
                // Why a character outside ASCII is centred in its cells: its
                // glyph comes from a fallback font whose width need not be
                // two cells.
                .when(!run.text.is_ascii(), |this| {
                    let available = cell.width * f32::from(run.width);
                    let fitted = fitted_size(font_size, measure(&run.text, run.bold), available);
                    this.w(available)
                        .flex()
                        .justify_center()
                        .when_some(fitted, |this, size| this.text_size(size))
                })
                .child(SharedString::from(run.text));
            if run.bold {
                text = text.font_weight(FontWeight::BOLD);
            }
            if run.italic {
                text = text.italic();
            }
            if run.underline {
                text = text.underline();
            }
            if run.strikethrough {
                text = text.line_through();
            }
            line = line.child(text);
        }
        rows.push(line);
    }
    rows
}

/// What the pane surface asks the window to do.
#[derive(Debug)]
pub enum TerminalEvent {
    /// Input for the focused pane.
    Input(ClientPaneInputEvent),
    /// Input for the pane under the pointer, focusing it first.
    PointerInput {
        column: u16,
        row: u16,
        event: ClientPaneInputEvent,
    },
    /// A press on a cell: focus the pane there.
    Pressed { column: u16, row: u16 },
    /// A wheel step over a cell.
    Wheel { column: u16, row: u16, up: bool },
    /// The grid that fits the element changed; read it with `grid`.
    Resized,
    /// A split line dragged to this share of its area.
    SplitRatio { path: Vec<bool>, ratio: f32 },
    /// Copy the selected text, read from the pane.
    Copy(PaneSelectionReadParams),
    /// A double click: select the word around this point of the pane.
    WordAt { pane_id: String, point: (u32, u16) },
    /// A right click where the program does not take the mouse: the
    /// pane's menu, at this window position.
    Menu { position: gpui::Point<Pixels> },
    /// The pointer moved, ctrl held, onto this viewport cell of the pane:
    /// find the link there, for the content shown.
    LinkHover(LinkProbe),
    /// A ctrl-click: open the link at this viewport cell of the pane.
    LinkAt {
        pane_id: String,
        column: u16,
        row: u16,
    },
}

/// A viewport cell to find a link at, with the content it showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkProbe {
    pub pane_id: String,
    pub column: u16,
    pub row: u16,
    pub content_revision: u64,
    pub offset_from_bottom: Option<u64>,
}

/// A link found under the pointer, underlined until the content changes
/// or ctrl is let go.
struct LinkHover {
    pane_id: String,
    content_revision: u64,
    offset_from_bottom: Option<u64>,
    regions: Vec<herdr::api::schema::PaneLinkRegion>,
}

pub struct TerminalPane {
    focus: FocusHandle,
    surface: Option<Arc<PaneSurfaceFrame>>,
    palette: Palette,
    font: Font,
    font_size: Pixels,
    cell: Size<Pixels>,
    bounds: Option<Bounds<Pixels>>,
    grid: Option<(u16, u16)>,
    /// The cell size last reported with the grid, so a new font that keeps
    /// the grid still tells the server its cell pixels.
    measured: Option<Size<Pixels>>,
    /// IME text being composed, drawn at the cursor until committed.
    marked: Option<String>,
    /// The cell of the last press or drag, so a drag reports cells, not pixels.
    pressed: Option<(u16, u16)>,
    gesture: Option<Gesture>,
    /// Text selected with the mouse, kept until the next press.
    selection: Option<Selection>,
    /// Images programs placed over the cells.
    graphics: crate::graphics::GraphicsCache,
    /// The last cell a link was looked for at.
    probe: Option<LinkProbe>,
    link: Option<LinkHover>,
}

impl EventEmitter<TerminalEvent> for TerminalPane {}

impl Focusable for TerminalPane {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The gpui font and size `choice` names.
pub fn gpui_font(choice: &crate::fonts::FontChoice) -> (Font, Pixels) {
    let mut font = gpui::font(choice.family.clone());
    font.fallbacks = Some(gpui::FontFallbacks::from_fonts(choice.fallbacks.clone()));
    (font, px(choice.size))
}

impl TerminalPane {
    pub fn new(choice: &crate::fonts::FontChoice, cx: &mut Context<Self>) -> Self {
        let (font, font_size) = gpui_font(choice);
        Self {
            focus: cx.focus_handle(),
            surface: None,
            palette: Palette::default(),
            font,
            font_size,
            cell: size(px(8.), px(16.)),
            bounds: None,
            grid: None,
            measured: None,
            marked: None,
            pressed: None,
            gesture: None,
            selection: None,
            graphics: Default::default(),
            probe: None,
            link: None,
        }
    }

    pub fn set_surface(&mut self, surface: Arc<PaneSurfaceFrame>, cx: &mut Context<Self>) {
        // Why dropped when its pane changes size: the text rewraps, and
        // the selected rows and columns no longer hold the selected text.
        if let Some(selection) = &self.selection {
            let size = |frame: &PaneSurfaceFrame| {
                frame
                    .panes
                    .iter()
                    .find(|pane| pane.pane_id == selection.pane_id)
                    .map(|pane| (pane.inner_rect.width, pane.inner_rect.height))
            };
            let before = self.surface.as_deref().and_then(size);
            if before.is_some() && before != size(&surface) {
                self.selection = None;
            }
        }
        self.graphics.absorb(&surface.graphics);
        self.surface = Some(surface);
        cx.notify();
    }

    /// Shows `selection`, as a double click's word.
    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = Some(selection);
    }

    /// Underlines a found link, if the pointer still rests on the content
    /// it was found for.
    pub fn show_link(
        &mut self,
        probe: &LinkProbe,
        regions: Vec<herdr::api::schema::PaneLinkRegion>,
        cx: &mut Context<Self>,
    ) {
        let current = self.probe.as_ref().is_some_and(|now| {
            now.pane_id == probe.pane_id
                && now.content_revision == probe.content_revision
                && now.offset_from_bottom == probe.offset_from_bottom
        });
        if current && !regions.is_empty() {
            self.link = Some(LinkHover {
                pane_id: probe.pane_id.clone(),
                content_revision: probe.content_revision,
                offset_from_bottom: probe.offset_from_bottom,
                regions,
            });
            cx.notify();
        }
    }

    /// Looks for a link under the pointer while ctrl is held, and drops
    /// the underline otherwise.
    fn hover_link(&mut self, event: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        let probe = event
            .modifiers
            .control
            .then(|| self.cell_at(event.position))
            .flatten()
            .and_then(|(column, row)| {
                let surface = self.surface.as_ref()?;
                let pane = crate::requests::pane_at(&surface.panes, column, row)?;
                Some(LinkProbe {
                    pane_id: pane.pane_id.clone(),
                    column: column - pane.inner_rect.x,
                    row: row - pane.inner_rect.y,
                    content_revision: pane.content_revision,
                    offset_from_bottom: pane.scroll.map(|scroll| scroll.offset_from_bottom),
                })
            });
        let Some(probe) = probe else {
            self.probe = None;
            if self.link.take().is_some() {
                cx.notify();
            }
            return;
        };
        if self.probe.as_ref() == Some(&probe) {
            return;
        }
        self.probe = Some(probe.clone());
        let on_link = self.link.as_ref().is_some_and(|link| {
            link.pane_id == probe.pane_id
                && link.content_revision == probe.content_revision
                && link.offset_from_bottom == probe.offset_from_bottom
                && selection::link_contains(&link.regions, probe.column, probe.row)
        });
        if on_link {
            return;
        }
        if self.link.take().is_some() {
            cx.notify();
        }
        // Why not while odd: the pane is being written then, and the server
        // refuses to read content that is changing.
        if probe.content_revision.is_multiple_of(2) {
            cx.emit(TerminalEvent::LinkHover(probe));
        }
    }

    /// The surface cells under the found link.
    fn link_cells(&self) -> Vec<(u16, u16, u16)> {
        let Some(link) = self.link.as_ref() else {
            return Vec::new();
        };
        self.surface
            .as_ref()
            .and_then(|surface| {
                surface
                    .panes
                    .iter()
                    .find(|pane| pane.pane_id == link.pane_id)
            })
            .filter(|pane| {
                pane.content_revision == link.content_revision
                    && pane.scroll.map(|scroll| scroll.offset_from_bottom)
                        == link.offset_from_bottom
            })
            .map(|pane| selection::link_segments(&link.regions, pane.inner_rect))
            .unwrap_or_default()
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// What copying the current selection reads, if text is selected.
    pub fn selection_params(&self) -> Option<PaneSelectionReadParams> {
        self.selection
            .as_ref()
            .filter(|selection| !selection.is_empty())
            .map(Selection::read_params)
    }

    /// The colors terminal output draws with.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    pub fn font(&self) -> Font {
        self.font.clone()
    }

    /// Draws with `choice` from the next frame; the cells are measured
    /// again then, and a changed grid is reported as a resize.
    pub fn set_font(&mut self, choice: &crate::fonts::FontChoice, cx: &mut Context<Self>) {
        let (font, font_size) = gpui_font(choice);
        self.font = font;
        self.font_size = font_size;
        cx.notify();
    }

    pub fn grid(&self) -> Option<(u16, u16)> {
        self.grid
    }

    pub fn cell_px(&self) -> (u32, u32) {
        (
            f32::from(self.cell.width).round() as u32,
            f32::from(self.cell.height).round() as u32,
        )
    }

    fn measure(&mut self, window: &mut Window) {
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&self.font);
        let width = text_system
            .advance(font_id, self.font_size, 'M')
            .map(|advance| advance.width)
            .unwrap_or(px(f32::from(self.font_size) * 0.6));
        self.cell = size(width, px((f32::from(self.font_size) * 1.3).round()));
    }

    fn cell_at(&self, position: gpui::Point<Pixels>) -> Option<(u16, u16)> {
        let bounds = self.bounds?;
        let local = position - bounds.origin;
        if local.x < px(0.) || local.y < px(0.) {
            return None;
        }
        let column = (f32::from(local.x) / f32::from(self.cell.width)).floor() as u16;
        let row = (f32::from(local.y) / f32::from(self.cell.height)).floor() as u16;
        Some((column, row))
    }

    /// Records the element's bounds and reports a new grid size.
    fn layout(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let moved = self.bounds.map(|old| old.origin) != Some(bounds.origin);
        self.bounds = Some(bounds);
        // Why drawn again when only the corner moves: the rows snap their
        // edges from it, so the last frame's corner would leave them off
        // the device pixels until the next output.
        if moved {
            cx.notify();
        }
        let cols = (f32::from(bounds.size.width) / f32::from(self.cell.width))
            .floor()
            .max(1.0) as u16;
        let rows = (f32::from(bounds.size.height) / f32::from(self.cell.height))
            .floor()
            .max(1.0) as u16;
        if self.grid != Some((cols, rows)) || self.measured != Some(self.cell) {
            self.grid = Some((cols, rows));
            self.measured = Some(self.cell);
            cx.emit(TerminalEvent::Resized);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        // Why left alone: ctrl+shift chords are the window's own shortcuts.
        if modifiers.control && modifiers.shift {
            if keystroke.key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    cx.emit(TerminalEvent::Input(ClientPaneInputEvent::Paste(text)));
                    cx.stop_propagation();
                }
            } else if keystroke.key == "c" {
                if let Some(selection) = self.selection.as_ref().filter(|s| !s.is_empty()) {
                    cx.emit(TerminalEvent::Copy(selection.read_params()));
                }
                cx.stop_propagation();
            }
            return;
        }
        let types_text = keystroke
            .key_char
            .as_deref()
            .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control))
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.platform;
        // Why typed text is left to the input handler: the IME commits it
        // there, composed or not, and sending it here too would double it.
        if types_text && self.marked.is_none() {
            return;
        }
        if self.marked.is_some() {
            return;
        }
        let press = KeyPress {
            key: &keystroke.key,
            key_char: keystroke.key_char.as_deref(),
            control: modifiers.control,
            alt: modifiers.alt,
            shift: modifiers.shift,
            platform: modifiers.platform,
        };
        if let Some(input) = key_event(press) {
            cx.emit(TerminalEvent::Input(input));
            cx.stop_propagation();
            window.refresh();
        }
    }

    fn modifier_bits(modifiers: gpui::Modifiers) -> u8 {
        let mut bits = 0;
        if modifiers.shift {
            bits |= SHIFT;
        }
        if modifiers.control {
            bits |= CONTROL;
        }
        if modifiers.alt {
            bits |= ALT;
        }
        if modifiers.platform {
            bits |= SUPER;
        }
        bits
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((column, row)) = self.cell_at(event.position) else {
            return;
        };
        self.pressed = Some((column, row));
        if self.selection.take().is_some() {
            cx.notify();
        }
        // Why Shift opens the menu over a program that takes the mouse: the
        // usual terminal way past such a program.
        if event.button == MouseButton::Right {
            let takes_mouse = self.surface.as_ref().is_some_and(|surface| {
                crate::requests::pane_at(&surface.panes, column, row)
                    .is_some_and(|pane| pane.mouse_reporting)
            });
            if !takes_mouse || event.modifiers.shift {
                cx.emit(TerminalEvent::Pressed { column, row });
                cx.emit(TerminalEvent::Menu {
                    position: event.position,
                });
                return;
            }
        }
        if event.button == MouseButton::Left {
            if let Some(surface) = self.surface.clone() {
                if let Some(split) = selection::split_at(&surface.splits, column, row) {
                    self.gesture = Some(Gesture::Split {
                        grab: selection::split_grab(split, column, row),
                        split: split.clone(),
                    });
                    return;
                }
                if let Some(pane) = crate::requests::pane_at(&surface.panes, column, row)
                    .filter(|_| event.modifiers.control)
                {
                    cx.emit(TerminalEvent::LinkAt {
                        pane_id: pane.pane_id.clone(),
                        column: column - pane.inner_rect.x,
                        row: row - pane.inner_rect.y,
                    });
                    return;
                }
                // Why Shift selects even over a program that takes the
                // mouse: it is the usual terminal way to copy from one.
                if let Some(pane) = crate::requests::pane_at(&surface.panes, column, row)
                    .filter(|pane| !pane.mouse_reporting || event.modifiers.shift)
                {
                    if event.click_count == 2 {
                        cx.emit(TerminalEvent::WordAt {
                            pane_id: pane.pane_id.clone(),
                            point: selection::point_in(pane, column, row),
                        });
                        return;
                    }
                    self.selection = Some(Selection::new(
                        pane.pane_id.clone(),
                        selection::point_in(pane, column, row),
                    ));
                    self.gesture = Some(Gesture::Select);
                    cx.emit(TerminalEvent::Pressed { column, row });
                    return;
                }
            }
        }
        self.gesture = Some(Gesture::Forward);
        cx.emit(TerminalEvent::Pressed { column, row });
        let button = match event.button {
            MouseButton::Right => crate::input::button(2),
            MouseButton::Middle => crate::input::button(1),
            _ => crate::input::button(0),
        };
        cx.emit(TerminalEvent::PointerInput {
            column,
            row,
            event: mouse_event(
                ClientMouseKind::Down(button),
                column,
                row,
                Self::modifier_bits(event.modifiers),
            ),
        });
    }

    fn mouse_up(
        &mut self,
        event: &gpui::MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gesture = self.gesture.take();
        self.pressed = None;
        match gesture {
            Some(Gesture::Select) => {
                if self.selection.as_ref().is_some_and(Selection::is_empty) {
                    self.selection = None;
                }
                cx.notify();
                return;
            }
            Some(Gesture::Split { split, grab }) => {
                if let Some((column, row)) = self.cell_at(event.position) {
                    cx.emit(TerminalEvent::SplitRatio {
                        ratio: selection::split_ratio(&split, grab, column, row),
                        path: split.path,
                    });
                }
                return;
            }
            Some(Gesture::Forward) | None => {}
        }
        let Some((column, row)) = self.cell_at(event.position) else {
            return;
        };
        let button = match event.button {
            MouseButton::Right => crate::input::button(2),
            MouseButton::Middle => crate::input::button(1),
            _ => crate::input::button(0),
        };
        cx.emit(TerminalEvent::PointerInput {
            column,
            row,
            event: mouse_event(
                ClientMouseKind::Up(button),
                column,
                row,
                Self::modifier_bits(event.modifiers),
            ),
        });
    }

    /// A move with a button held is a drag, sent once per cell crossed.
    fn mouse_move(
        &mut self,
        event: &gpui::MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(button) = event.pressed_button else {
            // Why end it here: a release the element never saw, outside the
            // window or lost by the platform, must not leave the gesture
            // following the pointer.
            if self.gesture.take().is_some() {
                self.pressed = None;
                if self.selection.as_ref().is_some_and(Selection::is_empty) {
                    self.selection = None;
                }
                cx.notify();
            }
            self.hover_link(event, cx);
            return;
        };
        let Some(cell) = self.cell_at(event.position) else {
            return;
        };
        if self.pressed == Some(cell) {
            return;
        }
        self.pressed = Some(cell);
        match &self.gesture {
            Some(Gesture::Select) => {
                let pane = self.selection.as_ref().and_then(|selection| {
                    self.surface
                        .as_ref()?
                        .panes
                        .iter()
                        .find(|pane| pane.pane_id == selection.pane_id)
                });
                if let Some(point) = pane.map(|pane| selection::point_in(pane, cell.0, cell.1)) {
                    if let Some(selection) = self.selection.as_mut() {
                        selection.cursor = point;
                    }
                    cx.notify();
                }
                return;
            }
            Some(Gesture::Split { split, grab }) => {
                cx.emit(TerminalEvent::SplitRatio {
                    ratio: selection::split_ratio(split, *grab, cell.0, cell.1),
                    path: split.path.clone(),
                });
                return;
            }
            Some(Gesture::Forward) | None => {}
        }
        let button = match button {
            MouseButton::Right => crate::input::button(2),
            MouseButton::Middle => crate::input::button(1),
            _ => crate::input::button(0),
        };
        cx.emit(TerminalEvent::PointerInput {
            column: cell.0,
            row: cell.1,
            event: mouse_event(
                ClientMouseKind::Drag(button),
                cell.0,
                cell.1,
                Self::modifier_bits(event.modifiers),
            ),
        });
    }

    fn scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some((column, row)) = self.cell_at(event.position) else {
            return;
        };
        let dy = match event.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / f32::from(self.cell.height),
        };
        if dy.abs() < 0.01 {
            return;
        }
        cx.emit(TerminalEvent::Wheel {
            column,
            row,
            up: dy > 0.0,
        });
    }

    /// The cell `columns` past the cursor, where the IME's candidates go.
    fn cursor_bounds(&self, columns: u16) -> Option<Bounds<Pixels>> {
        let bounds = self.bounds?;
        let (x, y) = self.cursor_offset()?;
        Some(Bounds::new(
            point(
                bounds.origin.x + self.cell.width * f32::from(x.saturating_add(columns)),
                bounds.origin.y + self.cell.height * f32::from(y),
            ),
            self.cell,
        ))
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

impl EntityInputHandler for TerminalPane {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.marked.as_deref().unwrap_or("");
        let units = marked.encode_utf16().collect::<Vec<_>>();
        let start = range.start.min(units.len());
        let end = range.end.min(units.len()).max(start);
        *adjusted_range = Some(start..end);
        Some(String::from_utf16_lossy(&units[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.as_deref().map_or(0, utf16_len);
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked.as_deref().map(|marked| 0..utf16_len(marked))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            cx.emit(TerminalEvent::Input(ClientPaneInputEvent::Paste(text)));
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if let Some(input) = text_event(text) {
            cx.emit(TerminalEvent::Input(input));
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // The IME places its candidates under the part being converted.
        let columns =
            crate::input::preedit_columns(self.marked.as_deref().unwrap_or(""), range_utf16.start);
        self.cursor_bounds(columns)
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.measure(window);
        // Why last frame's corner: the rows are drawn where the pane was
        // laid out, which this frame learns only after drawing them.
        let placement = Placement {
            origin: self.bounds.map_or((0., 0.), |bounds| {
                (f32::from(bounds.origin.x), f32::from(bounds.origin.y))
            }),
            scale: window.scale_factor(),
        };
        let palette = self.palette;
        let cell = self.cell;
        let font = self.font.clone();
        let entity = cx.entity();
        let input_entity = entity.clone();
        let focus = self.focus.clone();
        let font_size = self.font_size;
        let text_system = window.text_system().clone();
        let measured_font = font.clone();
        let measure = move |text: &str, bold: bool| {
            let mut font = measured_font.clone();
            if bold {
                font.weight = FontWeight::BOLD;
            }
            let run = gpui::TextRun {
                len: text.len(),
                font,
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            text_system
                .shape_line(SharedString::from(text.to_owned()), font_size, &[run], None)
                .width
        };
        let mut rows = Vec::new();
        let mut cursor = None;
        let popup = self.popup_layout();
        if let Some(surface) = &self.surface {
            let frame = &surface.frame;
            rows = frame_rows(frame, &palette, cell, self.font_size, &measure, placement);
            cursor = frame.cursor.clone().filter(|cursor| cursor.visible);
        }
        // A server popup covers the panes and holds the cursor while open.
        let popup_element = popup.as_ref().map(|(popup, outer, inner)| {
            cursor = popup
                .frame
                .cursor
                .clone()
                .filter(|c| c.visible)
                .map(|mut c| {
                    c.x = c.x.saturating_add(inner.x);
                    c.y = c.y.saturating_add(inner.y);
                    c
                });
            let at = |x: u16, y: u16| (cell.width * f32::from(x), cell.height * f32::from(y));
            let (left, top) = at(outer.x, outer.y);
            let (inner_left, inner_top) = at(inner.x, inner.y);
            div()
                .absolute()
                .left_0()
                .top_0()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .left(left)
                        .top(top)
                        .w(cell.width * f32::from(outer.width))
                        .h(cell.height * f32::from(outer.height))
                        .bg(rgb(palette.background))
                        .border_1()
                        .border_color(rgb(POPUP_BORDER)),
                )
                .child(
                    div()
                        .absolute()
                        .left(left + cell.width * 2.)
                        .top(top)
                        .h(cell.height)
                        .px_1()
                        .bg(rgb(palette.background))
                        .text_color(rgb(POPUP_BORDER))
                        .whitespace_nowrap()
                        .child(SharedString::from(popup.title.clone())),
                )
                .child(
                    div()
                        .absolute()
                        .left(inner_left)
                        .top(inner_top)
                        .w(cell.width * f32::from(inner.width))
                        .h(cell.height * f32::from(inner.height))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .children(frame_rows(
                            &popup.frame,
                            &palette,
                            cell,
                            self.font_size,
                            &measure,
                            Placement {
                                origin: (
                                    placement.origin.0 + f32::from(inner_left),
                                    placement.origin.1 + f32::from(inner_top),
                                ),
                                ..placement
                            },
                        )),
                )
        });
        let focused = self.focus.is_focused(window);
        let marked = self.marked.clone();
        let highlight = self.selected_cells();
        let link_cells = self.link_cells();
        let link_color = rgb(LINK_UNDERLINE);
        let images = self.placed_images();
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(palette.background))
            .text_color(rgb(palette.foreground))
            .font(font)
            .text_size(self.font_size)
            .line_height(cell.height)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, _, cx| {
                    // Why here too: letting go of ctrl without moving the
                    // pointer should drop the underline at once.
                    if !event.modifiers.control {
                        this.probe = None;
                        if this.link.take().is_some() {
                            cx.notify();
                        }
                    }
                },
            ))
            .when(self.link.is_some(), |this| this.cursor_pointer())
            .on_scroll(cx.listener(Self::scroll))
            .children(rows)
            // Why before the canvas: the canvas paints the cursor, which a
            // popup moves into itself.
            .children(popup_element)
            .child(
                canvas(
                    move |bounds, _window, cx| {
                        entity.update(cx, |this, cx| this.layout(bounds, cx));
                        bounds
                    },
                    move |bounds, _, window, cx| {
                        for (cells, image, render) in &images {
                            let at = |rect: &[f32; 4]| {
                                Bounds::new(
                                    point(
                                        bounds.origin.x + px(rect[0]),
                                        bounds.origin.y + px(rect[1]),
                                    ),
                                    size(px(rect[2]), px(rect[3])),
                                )
                            };
                            let target = at(cells).intersect(&bounds);
                            let _ = window.paint_image(
                                target,
                                at(image),
                                gpui::Corners::default(),
                                render.clone(),
                                0,
                                false,
                            );
                        }
                        let mut tint = rgb(SELECTION_TINT);
                        tint.a = 0.45;
                        for (column, row, width) in &highlight {
                            let origin = point(
                                bounds.origin.x + cell.width * f32::from(*column),
                                bounds.origin.y + cell.height * f32::from(*row),
                            );
                            let extent = size(cell.width * f32::from(*width), cell.height);
                            window.paint_quad(fill(Bounds::new(origin, extent), tint));
                        }
                        for (column, row, width) in &link_cells {
                            let origin = point(
                                bounds.origin.x + cell.width * f32::from(*column),
                                bounds.origin.y + cell.height * f32::from(*row + 1) - px(1.5),
                            );
                            let extent = size(cell.width * f32::from(*width), px(1.5));
                            window.paint_quad(fill(Bounds::new(origin, extent), link_color));
                        }
                        if let Some(cursor) = cursor {
                            let origin = point(
                                bounds.origin.x + cell.width * f32::from(cursor.x),
                                bounds.origin.y + cell.height * f32::from(cursor.y),
                            );
                            let caret = if focused {
                                Bounds::new(origin, cell)
                            } else {
                                Bounds::new(origin, size(px(1.), cell.height))
                            };
                            let mut color = rgb(palette.foreground);
                            color.a = if marked.is_some() { 0.0 } else { 0.55 };
                            window.paint_quad(fill(caret, color));
                        }
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, input_entity),
                            cx,
                        );
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .children(
                self.marked
                    .clone()
                    .zip(self.cursor_offset())
                    .map(|(marked, (x, y))| {
                        let cells = crate::input::preedit_cells(&marked);
                        let end = cells.last().map_or(0, |(_, at, width)| at + width);
                        div()
                            .absolute()
                            .left(cell.width * f32::from(x))
                            .top(cell.height * f32::from(y))
                            .w(cell.width * f32::from(end) + px(1.))
                            .h(cell.height)
                            .bg(rgb(palette.background))
                            .text_color(rgb(palette.foreground))
                            .font(self.font.clone())
                            .text_size(self.font_size)
                            .line_height(cell.height)
                            .children(cells.into_iter().map(|(text, at, width)| {
                                div()
                                    .absolute()
                                    .left(cell.width * f32::from(at))
                                    .w(cell.width * f32::from(width))
                                    .h(cell.height)
                                    .flex()
                                    .justify_center()
                                    .underline()
                                    .child(SharedString::from(text))
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .left(cell.width * f32::from(end))
                                    .w(px(1.))
                                    .h(cell.height)
                                    .bg(rgb(palette.foreground)),
                            )
                    }),
            )
    }
}

impl TerminalPane {
    /// The placed images on screen, lowest first, with the cells each
    /// covers and the whole image's rectangle.
    fn placed_images(&self) -> Vec<([f32; 4], [f32; 4], Arc<gpui::RenderImage>)> {
        let Some(surface) = self.surface.as_ref() else {
            return Vec::new();
        };
        let cell = (f32::from(self.cell.width), f32::from(self.cell.height));
        let mut placements = surface.graphics.placements.iter().collect::<Vec<_>>();
        placements.sort_by_key(|placement| placement.z);
        placements
            .into_iter()
            .filter_map(|placement| {
                let image = self.graphics.get(&placement.asset)?;
                let size = (placement.asset.image_width, placement.asset.image_height);
                let (cells, whole) = crate::graphics::placement_rects(placement, size, cell)?;
                Some((cells, whole, image))
            })
            .collect()
    }

    /// The selected cells on screen, as (surface column, row, width) runs.
    fn selected_cells(&self) -> Vec<(u16, u16, u16)> {
        let Some(selection) = self.selection.as_ref().filter(|s| !s.is_empty()) else {
            return Vec::new();
        };
        let Some(pane) = self.surface.as_ref().and_then(|surface| {
            surface
                .panes
                .iter()
                .find(|pane| pane.pane_id == selection.pane_id)
        }) else {
            return Vec::new();
        };
        let inner = pane.inner_rect;
        (0..inner.height)
            .filter_map(|row| {
                let absolute = selection::absolute_row(pane.scroll.as_ref(), row);
                let (first, last) = selection.columns(absolute, inner.width)?;
                Some((inner.x + first, inner.y + row, last - first + 1))
            })
            .collect()
    }

    fn cursor_offset(&self) -> Option<(u16, u16)> {
        if let Some((popup, _, inner)) = self.popup_layout() {
            let cursor = popup.frame.cursor.as_ref()?;
            return Some((cursor.x + inner.x, cursor.y + inner.y));
        }
        let cursor = self.surface.as_ref()?.frame.cursor.as_ref()?;
        Some((cursor.x, cursor.y))
    }

    /// The server's popup over the panes, with its frame and terminal rects.
    fn popup_layout(
        &self,
    ) -> Option<(
        herdr::protocol::ClientShellPopupSurface,
        herdr::protocol::SurfaceRect,
        herdr::protocol::SurfaceRect,
    )> {
        let surface = self.surface.as_ref()?;
        let popup = surface.popup.as_deref()?;
        let (outer, inner) = herdr::popup_surface_geometry(
            popup.width,
            popup.height,
            surface.frame.width,
            surface.frame.height,
        )?;
        Some((popup.clone(), outer, inner))
    }

    /// The popup's terminal, while one is open.
    pub fn popup_terminal(&self) -> Option<String> {
        self.popup_layout().map(|(popup, ..)| popup.terminal_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glyph_wider_than_its_cells_shrinks_to_fit_and_others_keep_their_size() {
        assert_eq!(fitted_size(px(14.), px(8.), px(8.4)), None);
        assert_eq!(fitted_size(px(14.), px(8.6), px(8.4)), None, "a hair over");
        assert_eq!(fitted_size(px(14.), px(16.8), px(8.4)), Some(px(7.)));
    }

    #[test]
    fn neighbouring_cells_snap_their_shared_edge_to_one_device_pixel() {
        let at = Placement {
            origin: (0., 0.),
            scale: 1.25,
        };
        for size in [8.4, 8.4_f32.next_up(), 7.7, 17.] {
            for first in 0..300_u16 {
                for count in 1..=2 {
                    let (_, end) = cell_edges(size, first, count);
                    let (start, _) = cell_edges(size, first + count, 1);
                    assert_eq!(
                        at.device(end, 0.),
                        at.device(start, 0.),
                        "{size} {first}+{count}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_snapped_edge_lands_on_a_whole_device_pixel_wherever_the_pane_starts() {
        for (origin, scale) in [(424.5, 1.5), (300.3, 1.25), (0., 1.), (211.7, 2.)] {
            let at = Placement {
                origin: (origin, origin),
                scale,
            };
            for edge in [0., 8.4, 17., 33.6, 1000.1] {
                let logical = at.logical(at.device(edge, origin), origin);
                let window = (logical + origin) * scale;
                assert!(
                    (window - window.round()).abs() < 1e-3,
                    "{edge} from {origin} at {scale}"
                );
                assert!((logical - edge).abs() <= 0.5 / scale + 1e-3);
            }
        }
    }
}
