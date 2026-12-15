//! Drawing a plugin view's items: lists, trees, buttons and pictures, with
//! the folds, menus, drags and decoded frames the window keeps for them.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use gpui::{ImageFormat, ObjectFit, RenderImage};
use herdr::api::schema::{
    PluginViewFit, PluginViewFrame, PluginViewHotspot, PluginViewItem, PluginViewMoveTarget,
    PluginViewSnapshot, PluginViewTone,
};

use super::*;
use crate::layouts::model::Command;
use crate::model::PaletteCommand;

/// The shortest time a frame shows. Why a floor: each turn redraws the
/// window, and a plugin asking for 1 ms would spin it.
const MIN_FRAME: Duration = Duration::from_millis(100);

/// What the window keeps for drawing plugin views between reads.
pub(super) struct PluginUi {
    /// Tree items the user opened or folded, by view and then item id.
    opened: HashMap<String, HashMap<String, bool>>,
    /// Decoded frames by view, with the revision they came from.
    pictures: HashMap<String, (u64, Vec<Arc<RenderImage>>)>,
    /// The revision each view's frames are being decoded from.
    decoding: HashMap<String, u64>,
    /// Views with a redraw already waiting for their next frame. Why a
    /// cell: drawing finds the wait and books the redraw, and drawing
    /// reads the window without changing what it shows.
    ticking: RefCell<HashSet<String>>,
    /// When frames started turning; every view counts from it.
    started: Instant,
}

impl Default for PluginUi {
    fn default() -> Self {
        PluginUi {
            opened: HashMap::new(),
            pictures: HashMap::new(),
            decoding: HashMap::new(),
            ticking: RefCell::new(HashSet::new()),
            started: Instant::now(),
        }
    }
}

/// One drawn row of a list or tree.
#[derive(Debug, PartialEq)]
pub(super) struct Row<'a> {
    pub item: &'a PluginViewItem,
    pub depth: usize,
    /// Whether its children show; `None` for an item without children.
    pub open: Option<bool>,
    /// The heading to draw above it, when it starts a section.
    pub heading: Option<&'a str>,
}

impl PluginUi {
    /// Whether a tree item's children show: the user's choice, else the
    /// plugin's.
    pub fn is_open(&self, view: &str, item: &PluginViewItem) -> bool {
        self.opened
            .get(view)
            .and_then(|items| items.get(&item.id))
            .copied()
            .unwrap_or(!item.collapsed.unwrap_or(false))
    }

    pub fn toggle(&mut self, view: &str, item: &PluginViewItem) {
        let open = self.is_open(view, item);
        self.opened
            .entry(view.to_string())
            .or_default()
            .insert(item.id.clone(), !open);
    }

    /// The rows drawn: each item, then its children while it is open.
    pub fn rows<'a>(&self, view: &str, items: &'a [PluginViewItem], tree: bool) -> Vec<Row<'a>> {
        fn walk<'a>(
            ui: &PluginUi,
            view: &str,
            items: &'a [PluginViewItem],
            depth: usize,
            tree: bool,
            last: &mut Option<&'a str>,
            out: &mut Vec<Row<'a>>,
        ) {
            for item in items {
                let section = item.section.as_deref();
                let heading = section.filter(|_| section != *last);
                if section.is_some() {
                    *last = section;
                }
                let open = (tree && !item.children.is_empty()).then(|| ui.is_open(view, item));
                out.push(Row {
                    item,
                    depth,
                    open,
                    heading,
                });
                if open == Some(true) {
                    walk(ui, view, &item.children, depth + 1, tree, last, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self, view, items, 0, tree, &mut None, &mut out);
        out
    }

    /// Whether a view's frames need decoding for this revision; marks
    /// them as being decoded so one revision decodes once.
    pub fn wants_frames(&mut self, view: &str, revision: u64) -> bool {
        let held = self
            .pictures
            .get(view)
            .is_some_and(|(held, _)| *held == revision);
        if held || self.decoding.get(view) == Some(&revision) {
            return false;
        }
        self.decoding.insert(view.to_string(), revision);
        true
    }

    /// Keeps a view's decoded frames, unless a newer revision is already
    /// being decoded, and gives back the frames no longer drawn so their
    /// textures can be let go.
    pub fn store_frames(
        &mut self,
        view: &str,
        revision: u64,
        decoded: Vec<Arc<RenderImage>>,
    ) -> Vec<Arc<RenderImage>> {
        if self.decoding.get(view) != Some(&revision) {
            return decoded;
        }
        self.decoding.remove(view);
        self.pictures
            .insert(view.to_string(), (revision, decoded))
            .map(|(_, old)| old)
            .unwrap_or_default()
    }

    /// The revision a view's decoded frames came from.
    pub fn frames_revision(&self, view: &str) -> Option<u64> {
        self.pictures.get(view).map(|(revision, _)| *revision)
    }

    /// The decoded frames of a view's picture.
    pub fn frames(&self, view: &str) -> &[Arc<RenderImage>] {
        self.pictures
            .get(view)
            .map_or(&[][..], |(_, decoded)| decoded.as_slice())
    }

    /// Lets go of every picture, giving back their frames.
    pub fn forget(&mut self) -> Vec<Arc<RenderImage>> {
        self.decoding.clear();
        self.pictures
            .drain()
            .flat_map(|(_, (_, frames))| frames)
            .collect()
    }

    /// The frame to show now and how long until the next one.
    pub fn frame_now(&self, count: usize, frame_ms: Option<u32>) -> (usize, Option<Duration>) {
        frame_at(count, frame_ms, self.started.elapsed())
    }
}

/// The most frames a picture keeps.
const MAX_FRAMES: usize = 24;
/// The most pixels a picture's frames hold together, about 96 MiB of RGBA.
const MAX_PIXELS: u64 = 24 * 1024 * 1024;

/// The pixels a picture's frames may still take.
#[derive(Debug, Default)]
pub(super) struct PixelBudget {
    used: u64,
}

impl PixelBudget {
    /// Counts a frame of `width` by `height` against the budget; false,
    /// counting nothing, when it does not fit.
    pub fn take(&mut self, width: u32, height: u32) -> bool {
        let pixels = u64::from(width) * u64::from(height);
        if self.used + pixels > MAX_PIXELS {
            return false;
        }
        self.used += pixels;
        true
    }
}

/// A PNG's width and height from its header, before any pixel is made.
pub(super) fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.get(..8)? != SIGNATURE || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

/// Turns frames into pixels, stopping at the frame or pixel budget. Why a
/// budget: the server bounds the text a plugin prints, not the pixels it
/// asks for, and a few large frames would take the window's memory. A PNG
/// is measured from its header before decoding; GPUI caps an SVG at 8192
/// pixels a side, so one is measured once drawn.
pub(super) fn decode_frames(
    frames: &[PluginViewFrame],
    svg: &gpui::SvgRenderer,
) -> Vec<Arc<RenderImage>> {
    let mut budget = PixelBudget::default();
    let mut out = Vec::new();
    for frame in frames.iter().take(MAX_FRAMES) {
        let image = match (&frame.svg, &frame.png) {
            (Some(text), None) => {
                svg.render_single_frame(text.as_bytes(), 2.)
                    .ok()
                    .filter(|image| {
                        let size = image.size(0);
                        budget.take(size.width.0.unsigned_abs(), size.height.0.unsigned_abs())
                    })
            }
            (None, Some(png)) => {
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(png.trim()) else {
                    continue;
                };
                let Some((width, height)) = png_size(&bytes) else {
                    continue;
                };
                if !budget.take(width, height) {
                    None
                } else {
                    gpui::Image::from_bytes(ImageFormat::Png, bytes)
                        .to_image_data(svg.clone())
                        .ok()
                }
            }
            _ => continue,
        };
        let Some(image) = image else {
            log::warn!("a plugin picture passed {MAX_PIXELS} pixels; later frames are left out");
            break;
        };
        out.push(image);
    }
    out
}

/// Which of `count` frames shows after `elapsed`, and the wait for the
/// next; one frame, or no time per frame, never turns.
pub(super) fn frame_at(
    count: usize,
    frame_ms: Option<u32>,
    elapsed: Duration,
) -> (usize, Option<Duration>) {
    let Some(each) = frame_ms
        .filter(|_| count > 1)
        .map(|ms| Duration::from_millis(u64::from(ms)).max(MIN_FRAME))
    else {
        return (0, None);
    };
    let each_ms = each.as_millis().max(1);
    let index = (elapsed.as_millis() / each_ms) as usize % count;
    let into = elapsed.as_millis() % each_ms;
    let wait = Duration::from_millis((each_ms - into) as u64);
    (index, Some(wait))
}

/// Where a dragged item lands when dropped on `target`: into it when it is
/// a group of a tree, else just before it. Why `collapsed` makes a group:
/// an empty group has no children to tell it from an item.
pub(super) fn drop_target(target: &PluginViewItem, tree: bool) -> PluginViewMoveTarget {
    if tree && (!target.children.is_empty() || target.collapsed.is_some()) {
        PluginViewMoveTarget {
            parent_id: Some(target.id.clone()),
            before_id: None,
        }
    } else {
        PluginViewMoveTarget {
            parent_id: None,
            before_id: Some(target.id.clone()),
        }
    }
}

/// The item being dragged, carried by GPUI to the row it is dropped on.
#[derive(Clone)]
pub(super) struct DraggedItem {
    view: String,
    pub(super) item_id: String,
    /// The view's revision when the drag began.
    revision: u64,
    label: String,
}

impl DraggedItem {
    pub(super) fn new(view: &str, item_id: &str, revision: u64, label: &str) -> Self {
        DraggedItem {
            view: view.to_string(),
            item_id: item_id.to_string(),
            revision,
            label: label.to_string(),
        }
    }

    /// Whether a drop on `target` (an item, or `None` for the space past
    /// them) of `view`, drawn from `revision`, moves this item.
    /// Why other views' items are refused: the move action knows only its
    /// own view's ids. Why a drag across a refresh is dropped: the items
    /// may no longer be the ones it began on.
    pub(super) fn drops_on(&self, view: &str, target: Option<&str>, revision: u64) -> bool {
        self.view == view && target != Some(self.item_id.as_str()) && self.revision == revision
    }
}

impl Render for DraggedItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .bg(rgb(color::selected()))
            .text_color(rgb(color::text()))
            .child(self.label.clone())
    }
}

pub(super) fn tone_color(tone: PluginViewTone) -> u32 {
    match tone {
        PluginViewTone::Ok => color::done(),
        PluginViewTone::Warn => color::working(),
        PluginViewTone::Bad => color::blocked(),
        PluginViewTone::Dim | PluginViewTone::Unknown => color::muted(),
    }
}

pub(super) fn parse_hex(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

impl HerdrApp {
    /// Asks the server to run a view's action on an item: its own, a menu
    /// action, or the move action with where it was dropped.
    /// `revision` is the one the item was drawn from, so the server refuses
    /// the choice when the view changed since.
    pub(super) fn choose_plugin_item(
        &mut self,
        view: String,
        item_id: String,
        revision: Option<u64>,
        action: Option<String>,
        move_to: Option<PluginViewMoveTarget>,
    ) {
        self.request(
            Method::PluginViewSelect(herdr::api::schema::PluginViewSelectParams {
                view,
                item_id,
                revision,
                action,
                move_to,
            }),
            Pending::Ignore,
        );
    }

    /// A click on an item: its client command when it has one, else the
    /// server's action.
    pub(super) fn click_plugin_item(
        &mut self,
        view: String,
        item: &PluginViewItem,
        revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = &item.client {
            match Command::parse(text) {
                Ok(command) => self.run_layout_command(&command, window, cx),
                Err(error) => {
                    self.model.status = format!("{view}: {error}");
                    cx.notify();
                }
            }
            return;
        }
        self.choose_plugin_item(view, item.id.clone(), Some(revision), None, None);
    }

    pub(super) fn render_plugin_items(
        &self,
        view: &str,
        held: &PluginViewSnapshot,
        items: &[PluginViewItem],
        tree: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.plugin_ui.rows(view, items, tree);
        let menu = &held.menu;
        let revision = held.revision;
        div()
            .flex()
            .flex_col()
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                let item = row.item;
                let clickable = held.selectable || item.client.is_some() || item.action.is_some();
                let dim = item.tone == Some(PluginViewTone::Dim);
                let tone = item.tone.map(tone_color);
                let heading = row.heading.map(|text| {
                    div()
                        .px_2()
                        .pt_2()
                        .pb_0p5()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(color::muted()))
                        .child(text.to_string())
                });
                let fold = row.open.map(|open| {
                    let view = view.to_string();
                    let folded_item = item.clone();
                    div()
                        .id(SharedString::from(format!("plugin-fold-{view}-{index}")))
                        .w(px(12.))
                        .flex_none()
                        .text_color(rgb(color::muted()))
                        .child(if open { "▾" } else { "▸" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.plugin_ui.toggle(&view, &folded_item);
                            cx.notify();
                        }))
                });
                let mark = item
                    .color
                    .as_deref()
                    .and_then(parse_hex)
                    .map(|value| div().flex_none().size(px(8.)).rounded_full().bg(rgb(value)));
                let badges = item
                    .badge
                    .iter()
                    .map(|text| (text.clone(), tone))
                    .chain(
                        item.badges
                            .iter()
                            .map(|badge| (badge.text.clone(), badge.tone.map(tone_color))),
                    )
                    .map(|(text, tone)| {
                        div()
                            .flex_none()
                            .px_1()
                            .rounded_sm()
                            .text_xs()
                            .text_color(rgb(tone.unwrap_or_else(color::muted)))
                            .child(text)
                    })
                    .collect::<Vec<_>>();
                let body = div()
                    .id(SharedString::from(format!("plugin-item-{view}-{index}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl(px(8. + 14. * row.depth as f32))
                    .pr_2()
                    .py_1()
                    .rounded_sm()
                    .text_sm()
                    .children(fold)
                    .children(mark)
                    .children(item.icon.clone().map(|icon| div().flex_none().child(icon)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_color(rgb(if dim {
                                        color::muted()
                                    } else {
                                        color::text()
                                    }))
                                    .child(item.label.clone()),
                            )
                            .children(item.detail.clone().map(|detail| {
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(color::muted()))
                                    .child(detail)
                            })),
                    )
                    .children(badges)
                    .when(clickable, |this| {
                        let view = view.to_string();
                        let clicked = item.clone();
                        this.cursor_pointer()
                            .hover(|style| style.bg(rgb(color::hover())))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.click_plugin_item(
                                    view.clone(),
                                    &clicked,
                                    revision,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            }))
                    })
                    .when(!menu.is_empty(), |this| {
                        let entries: Vec<(String, PaletteCommand)> = menu
                            .iter()
                            .map(|entry| {
                                (
                                    entry.title.clone(),
                                    PaletteCommand::PluginViewAction {
                                        view: view.to_string(),
                                        item_id: item.id.clone(),
                                        revision,
                                        action: entry.action.clone(),
                                    },
                                )
                            })
                            .collect();
                        this.on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                this.open_menu(event.position, entries.clone(), cx);
                            }),
                        )
                    })
                    .when(held.movable, |this| {
                        let dragged = DraggedItem::new(view, &item.id, revision, &item.label);
                        let target = drop_target(item, tree);
                        let own_view = view.to_string();
                        let target_id = item.id.clone();
                        this.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                            .drag_over::<DraggedItem>(|style, _, _, _| {
                                style.bg(rgb(color::selected()))
                            })
                            .on_drop(cx.listener(move |this, dragged: &DraggedItem, _, cx| {
                                if !dragged.drops_on(&own_view, Some(&target_id), revision) {
                                    return;
                                }
                                this.choose_plugin_item(
                                    own_view.clone(),
                                    dragged.item_id.clone(),
                                    Some(revision),
                                    None,
                                    Some(target.clone()),
                                );
                                cx.notify();
                            }))
                    });
                div().flex().flex_col().children(heading).child(body)
            }))
            .into_any_element()
    }

    pub(super) fn render_plugin_buttons(
        &self,
        view: &str,
        held: &PluginViewSnapshot,
        items: &[PluginViewItem],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let revision = held.revision;
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_1()
            .children(items.iter().enumerate().map(|(index, item)| {
                let clickable = held.selectable || item.client.is_some() || item.action.is_some();
                let view = view.to_string();
                let clicked = item.clone();
                div()
                    .id(SharedString::from(format!("plugin-button-{view}-{index}")))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(color::border()))
                    .text_sm()
                    .text_color(rgb(item.tone.map(tone_color).unwrap_or_else(color::text)))
                    .children(item.icon.clone().map(|icon| div().child(icon)))
                    .child(item.label.clone())
                    .when_some(item.detail.clone(), |this, detail| {
                        this.tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                        })
                    })
                    .when(clickable, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.bg(rgb(color::hover())))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.click_plugin_item(
                                    view.clone(),
                                    &clicked,
                                    revision,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            }))
                    })
            }))
            .into_any_element()
    }

    /// A picture with its clickable parts over it; turns its frames while
    /// shown.
    pub(super) fn render_plugin_image(
        &self,
        view: &str,
        revision: u64,
        frame_ms: Option<u32>,
        fit: PluginViewFit,
        hotspots: &[PluginViewHotspot],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let decoded = self.plugin_ui.frames(view);
        let (index, wait) = self.plugin_ui.frame_now(decoded.len(), frame_ms);
        if let Some(wait) = wait {
            if self.plugin_ui.ticking.borrow_mut().insert(view.to_string()) {
                let view = view.to_string();
                cx.spawn(async move |this, cx| {
                    smol::Timer::after(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        this.plugin_ui.ticking.borrow_mut().remove(&view);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        let picture = decoded.get(index).cloned().map(|image| {
            let fit = match fit {
                PluginViewFit::Cover => ObjectFit::Cover,
                PluginViewFit::Fill => ObjectFit::Fill,
                PluginViewFit::Contain | PluginViewFit::Unknown => ObjectFit::Contain,
            };
            // Why painted by hand: GPUI's image element sizes itself to the
            // picture's shape and runs past a slot of another shape.
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let inside = fit.get_bounds(bounds, image.size(0));
                    let _ = window.paint_image(
                        bounds,
                        inside,
                        gpui::Corners::default(),
                        image.clone(),
                        0,
                        false,
                    );
                },
            )
            .absolute()
            .inset_0()
        });
        // Why no hotspots until the frames match: the old picture would stay
        // under the new spots, and a click would pick what it does not show.
        let hotspots = if self.plugin_ui.frames_revision(view) == Some(revision) {
            hotspots
        } else {
            &[]
        };
        div()
            .relative()
            .size_full()
            .children(picture)
            .children(hotspots.iter().enumerate().map(|(spot_index, spot)| {
                let view = view.to_string();
                let item = PluginViewItem {
                    id: spot.id.clone(),
                    label: spot.label.clone(),
                    ..PluginViewItem::default()
                };
                let label = spot.label.clone();
                div()
                    .id(SharedString::from(format!(
                        "plugin-spot-{view}-{spot_index}"
                    )))
                    .absolute()
                    .left(gpui::relative(spot.x))
                    .top(gpui::relative(spot.y))
                    .w(gpui::relative(spot.w))
                    .h(gpui::relative(spot.h))
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(gpui::rgba(0xffff_ff22)))
                    .when(!label.is_empty(), |this| {
                        this.tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                        })
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.click_plugin_item(view.clone(), &item, revision, window, cx);
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str) -> PluginViewItem {
        PluginViewItem {
            id: id.into(),
            label: id.into(),
            ..PluginViewItem::default()
        }
    }

    fn ids(rows: &[Row]) -> Vec<(String, usize)> {
        rows.iter()
            .map(|row| (row.item.id.clone(), row.depth))
            .collect()
    }

    #[test]
    fn a_tree_shows_children_until_folded_and_keeps_the_fold_across_reads() {
        let mut ui = PluginUi::default();
        let mut group = item("g");
        group.children = vec![item("a"), item("b")];
        let items = vec![group.clone(), item("c")];
        assert_eq!(
            ids(&ui.rows("v", &items, true)),
            vec![
                ("g".into(), 0),
                ("a".into(), 1),
                ("b".into(), 1),
                ("c".into(), 0)
            ]
        );
        ui.toggle("v", &group);
        assert_eq!(
            ids(&ui.rows("v", &items, true)),
            vec![("g".into(), 0), ("c".into(), 0)]
        );
        let reread = vec![group.clone(), item("c")];
        assert_eq!(
            ui.rows("v", &reread, true).len(),
            2,
            "the fold is the user's"
        );
        assert_eq!(
            ui.rows("v", &items, false).len(),
            2,
            "a list never opens children"
        );
    }

    #[test]
    fn a_plugin_folded_item_starts_folded_and_a_section_heads_its_first_row() {
        let ui = PluginUi::default();
        let mut group = item("g");
        group.collapsed = Some(true);
        group.children = vec![item("a")];
        let mut first = item("x");
        first.section = Some("Needs you".into());
        let mut second = item("y");
        second.section = Some("Needs you".into());
        let items = vec![first, second, group];
        let rows = ui.rows("v", &items, true);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].heading, Some("Needs you"));
        assert_eq!(rows[1].heading, None);
        assert_eq!(rows[2].open, Some(false));
    }

    #[test]
    fn frames_turn_at_their_pace_with_a_floor_and_one_frame_stays() {
        assert_eq!(frame_at(1, Some(200), Duration::from_secs(5)), (0, None));
        assert_eq!(frame_at(3, None, Duration::from_secs(5)), (0, None));
        assert_eq!(
            frame_at(3, Some(200), Duration::from_millis(450)),
            (2, Some(Duration::from_millis(150)))
        );
        assert_eq!(
            frame_at(2, Some(1), Duration::from_millis(150)),
            (1, Some(Duration::from_millis(50))),
            "a frame shows 100 ms at least"
        );
    }

    #[test]
    fn a_drop_lands_in_a_group_of_a_tree_and_before_anything_else() {
        let mut group = item("g");
        group.children = vec![item("a")];
        assert_eq!(drop_target(&group, true).parent_id.as_deref(), Some("g"));
        assert_eq!(drop_target(&group, false).before_id.as_deref(), Some("g"));
        assert_eq!(
            drop_target(&item("b"), true).before_id.as_deref(),
            Some("b")
        );
        let mut empty = item("e");
        empty.collapsed = Some(false);
        assert_eq!(
            drop_target(&empty, true).parent_id.as_deref(),
            Some("e"),
            "an empty group still takes drops"
        );
    }

    #[test]
    fn the_pixel_budget_stops_at_the_frame_that_passes_it() {
        let mut budget = PixelBudget::default();
        assert!(budget.take(4096, 4096));
        assert!(
            !budget.take(4096, 4096 * 2),
            "a frame past the budget is refused"
        );
        assert!(budget.take(4096, 1024), "a refused frame counts nothing");
    }

    #[test]
    fn a_png_tells_its_size_from_its_header() {
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        header.extend_from_slice(&20000u32.to_be_bytes());
        header.extend_from_slice(&300u32.to_be_bytes());
        assert_eq!(png_size(&header), Some((20000, 300)));
        assert_eq!(png_size(b"GIF89a"), None);
    }

    #[test]
    fn a_revision_decodes_once_and_a_late_one_is_dropped() {
        let pixel = || {
            Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(1, 1),
            )]))
        };
        let mut ui = PluginUi::default();
        assert!(ui.wants_frames("v", 1));
        assert!(!ui.wants_frames("v", 1), "already being decoded");
        let first = pixel();
        assert!(ui.store_frames("v", 1, vec![first.clone()]).is_empty());
        assert!(!ui.wants_frames("v", 1), "already held");
        assert!(Arc::ptr_eq(&first, &ui.frames("v")[0]));

        assert!(ui.wants_frames("v", 2));
        assert!(ui.wants_frames("v", 3));
        let late = pixel();
        let back = ui.store_frames("v", 2, vec![late.clone()]);
        assert!(
            Arc::ptr_eq(&late, &back[0]),
            "a revision overtaken is let go"
        );
        assert!(Arc::ptr_eq(&first, &ui.frames("v")[0]));
        let replaced = ui.store_frames("v", 3, vec![pixel()]);
        assert!(
            Arc::ptr_eq(&first, &replaced[0]),
            "the old frames come back"
        );
    }
}
