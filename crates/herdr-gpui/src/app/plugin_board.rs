//! Drawing a board view: columns side by side that scroll sideways, each a
//! heading and cards that scroll on their own; or, in a tall slot, stacked
//! columns that scroll as one. A card is chosen, opens its
//! menu and moves between columns as a list item does.

use herdr::api::schema::{
    PluginViewColumn, PluginViewContent, PluginViewItem, PluginViewMoveTarget, PluginViewSnapshot,
    PluginViewTone,
};

use super::plugin_items::{parse_hex, tone_color, DraggedItem};
use super::*;
use crate::layouts::model::{board_stacks, SlotOptions};
use crate::model::PaletteCommand;

/// How wide a column draws, in pixels.
const COLUMN_WIDTH: f32 = 248.;
/// The room between columns, and at each side of them: `gap_2` and `p_1`.
const COLUMN_GAP: f32 = 8.;
const BOARD_PAD: f32 = 4.;

/// How wide `count` columns draw side by side.
fn columns_width(count: usize) -> f32 {
    count as f32 * (COLUMN_WIDTH + COLUMN_GAP) - COLUMN_GAP + 2. * BOARD_PAD
}

/// Where a card dropped on `target` in `column` lands: before it, in that
/// column.
pub(super) fn card_drop(column: &str, target: &str) -> PluginViewMoveTarget {
    PluginViewMoveTarget {
        parent_id: Some(column.to_string()),
        before_id: Some(target.to_string()),
    }
}

/// Where a card dropped on a column, past its cards, lands: last in it.
pub(super) fn column_drop(column: &str) -> PluginViewMoveTarget {
    PluginViewMoveTarget {
        parent_id: Some(column.to_string()),
        before_id: None,
    }
}

impl HerdrApp {
    pub(super) fn render_plugin_board(
        &self,
        view: &str,
        held: &PluginViewSnapshot,
        columns: &[PluginViewColumn],
        options: &SlotOptions,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let compact = options.compact;
        if let Some(stacked) = options.vertical {
            return self.render_board_columns(view, held, columns, compact, stacked, cx);
        }
        // Why built while the slot is placed: only then is its size known,
        // and a size kept from the last frame would draw a resized slot the
        // old way once.
        let app = cx.entity();
        let name = view.to_string();
        gpui::canvas(
            move |bounds, window, cx| {
                let mut board = app.update(cx, |this, cx| {
                    let held = this.plugins.view(&name)?;
                    let Some(PluginViewContent::Board { columns }) = held.content.as_ref() else {
                        return None;
                    };
                    let (width, height) =
                        (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let fit = columns_width(columns.len()) <= width;
                    let stacked = board_stacks(None, fit, width, height);
                    Some(this.render_board_columns(&name, held, columns, compact, stacked, cx))
                })?;
                board.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                Some(board)
            },
            |_, board, window, cx| {
                if let Some(mut board) = board {
                    board.paint(window, cx);
                }
            },
        )
        .size_full()
        .into_any_element()
    }

    fn render_board_columns(
        &self,
        view: &str,
        held: &PluginViewSnapshot,
        columns: &[PluginViewColumn],
        compact: bool,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Why an id for each: they scroll along different axes, and one
        // must not start where the other was left.
        let id = if stacked { "stack" } else { "board" };
        div()
            .id(SharedString::from(format!("plugin-{id}-{view}")))
            .size_full()
            .flex()
            .gap_2()
            .p_1()
            .map(|this| {
                if stacked {
                    this.flex_col().overflow_y_scroll()
                } else {
                    this.overflow_x_scroll()
                }
            })
            .children(columns.iter().enumerate().map(|(index, column)| {
                self.render_board_column(view, held, index, column, compact, stacked, cx)
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)] // Why: one call site, and a struct would only rename them.
    fn render_board_column(
        &self,
        view: &str,
        held: &PluginViewSnapshot,
        index: usize,
        column: &PluginViewColumn,
        compact: bool,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = column
            .count
            .clone()
            .unwrap_or_else(|| column.items.len().to_string());
        let heading = div()
            .flex()
            .items_baseline()
            .gap_1p5()
            .px_1()
            .pb_1()
            .text_sm()
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(color::text()))
                    .child(column.title.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(column.tone.map_or_else(color::muted, tone_color)))
                    .child(count),
            );
        let cards: Vec<AnyElement> = if column.items.is_empty() {
            vec![div()
                .px_1()
                .text_xs()
                .text_color(rgb(color::muted()))
                .child(column.empty.clone().unwrap_or_else(|| "—".to_string()))
                .into_any_element()]
        } else {
            column
                .items
                .iter()
                .enumerate()
                .map(|(place, item)| {
                    self.render_board_card(view, held, &column.id, place, item, compact, cx)
                })
                .collect()
        };
        div()
            .id(SharedString::from(format!(
                "plugin-board-{view}-column-{index}"
            )))
            .flex_none()
            .map(|this| {
                if stacked {
                    this.w_full()
                } else {
                    this.w(px(COLUMN_WIDTH)).h_full()
                }
            })
            .flex()
            .flex_col()
            .p_1p5()
            .rounded_lg()
            .bg(rgb(color::rail()))
            .child(heading)
            .child(
                div()
                    .id(SharedString::from(format!(
                        "plugin-board-{view}-cards-{index}"
                    )))
                    .flex()
                    .flex_col()
                    .when(!stacked, |this| this.flex_1().min_h_0().overflow_y_scroll())
                    .when(compact, |this| this.gap_0p5())
                    .when(!compact, |this| this.gap_1p5())
                    .children(cards),
            )
            .when(held.movable, |this| {
                let own_view = view.to_string();
                let target = column_drop(&column.id);
                let revision = held.revision;
                this.drag_over::<DraggedItem>(|style, _, _, _| style.bg(rgb(color::hover())))
                    .on_drop(cx.listener(move |this, dragged: &DraggedItem, _, cx| {
                        if !dragged.drops_on(&own_view, None, revision) {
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
            })
            .into_any_element()
    }

    fn render_board_card(
        &self,
        view: &str,
        held: &PluginViewSnapshot,
        column: &str,
        place: usize,
        item: &PluginViewItem,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let revision = held.revision;
        let clickable = held.selectable || item.client.is_some() || item.action.is_some();
        let dim = item.tone == Some(PluginViewTone::Dim);
        let badges = item
            .badge
            .iter()
            .map(|text| (text.clone(), item.tone.map(tone_color)))
            .chain(
                item.badges
                    .iter()
                    .map(|badge| (badge.text.clone(), badge.tone.map(tone_color))),
            )
            .map(|(text, tone)| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(tone.unwrap_or_else(color::muted)))
                    .child(text)
            })
            .collect::<Vec<_>>();
        let mark = item
            .color
            .as_deref()
            .and_then(parse_hex)
            .map(|value| div().flex_none().size(px(8.)).rounded_full().bg(rgb(value)));
        let progress = item.progress.map(|progress| {
            div()
                .mt_1p5()
                .h(px(4.))
                .w_full()
                .rounded_sm()
                .bg(rgb(color::border()))
                .child(
                    div()
                        .h_full()
                        .rounded_sm()
                        .w(gpui::relative(progress.clamp(0.0, 1.0)))
                        .bg(rgb(item.tone.map_or_else(color::accent, tone_color))),
                )
        });
        let muted_line = |text: String| {
            div()
                .mt_1()
                .truncate()
                .text_xs()
                .text_color(rgb(color::muted()))
                .child(text)
        };
        let id = SharedString::from(format!("plugin-board-{view}-{column}-{place}"));
        let card = if compact {
            // Why one row: a low slot shows a few cards otherwise; the tone
            // marks the state, and the first badge names the place.
            let tone = item.tone.map(tone_color);
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(rgb(color::border()))
                .bg(rgb(color::panel()))
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .w(px(3.))
                        .h(px(14.))
                        .rounded_sm()
                        .bg(rgb(tone.unwrap_or_else(color::border))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(if dim { color::muted() } else { color::text() }))
                        .child(item.label.clone()),
                )
                // Why capped at 40%: a long badge must not take the title's room.
                .children(
                    badges
                        .into_iter()
                        .next()
                        .map(|badge| badge.max_w(gpui::relative(0.4)).min_w_0().truncate()),
                )
        } else {
            div()
                .id(id)
                .flex_none()
                .flex()
                .flex_col()
                .px_2()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(rgb(color::border()))
                .bg(rgb(color::panel()))
                .text_sm()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_1p5()
                        .children(mark.map(|mark| mark.mt_1p5()))
                        .children(item.icon.clone().map(|icon| div().flex_none().child(icon)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .line_clamp(3)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(if dim { color::muted() } else { color::text() }))
                                .child(item.label.clone()),
                        ),
                )
                .when(!badges.is_empty(), |this| {
                    this.child(div().mt_1().flex().flex_wrap().gap_2().children(badges))
                })
                .children(item.detail.clone().map(muted_line))
                .children(progress)
                .children(item.footer.clone().map(muted_line))
        };
        card.when(clickable, |this| {
            let view = view.to_string();
            let clicked = item.clone();
            this.cursor_pointer()
                .hover(|style| style.border_color(rgb(color::accent())))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.click_plugin_item(view.clone(), &clicked, revision, window, cx);
                    cx.notify();
                }))
        })
        .when(!held.menu.is_empty(), |this| {
            let entries: Vec<(String, PaletteCommand)> = held
                .menu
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
            let target = card_drop(column, &item.id);
            let own_view = view.to_string();
            let target_id = item.id.clone();
            this.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                .drag_over::<DraggedItem>(|style, _, _, _| style.border_color(rgb(color::accent())))
                .on_drop(cx.listener(move |this, dragged: &DraggedItem, _, cx| {
                    // Why stop here: the column under the card would
                    // also take the drop, as a move to its end.
                    cx.stop_propagation();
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
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_dropped_on_a_card_lands_before_it_and_on_a_column_lands_last() {
        assert_eq!(
            card_drop("running", "t_4"),
            PluginViewMoveTarget {
                parent_id: Some("running".into()),
                before_id: Some("t_4".into()),
            }
        );
        assert_eq!(
            column_drop("stalled"),
            PluginViewMoveTarget {
                parent_id: Some("stalled".into()),
                before_id: None,
            }
        );
    }
}
