//! Logs and captured output with their ANSI colours. Without escapes the
//! text shows as it is.
use super::*;
use crate::ansi::{self, Color, Line};
use crate::cells::{indexed, Palette, Rgb};

pub(in crate::app) struct AnsiView {
    /// The text the lines were read from, so a change re-reads them.
    source: String,
    truncated: bool,
    lines: Vec<Line>,
}

impl HerdrApp {
    pub(in crate::app) fn sync_ansi(&mut self, path: &str) {
        let open = &self.model.previews;
        self.ansi_views.retain(|shown, _| open.contains(shown));
        let source = super::preview_source(&self.model, path);
        if self
            .ansi_views
            .get(path)
            .is_some_and(|view| view.source == source)
        {
            return;
        }
        let source = source.to_owned();
        let (shown, truncated) = crate::model::preview_text(&source);
        let lines = ansi::parse(shown);
        self.ansi_views.insert(
            path.to_owned(),
            AnsiView {
                source,
                truncated,
                lines,
            },
        );
    }

    pub(super) fn render_ansi_preview(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = self.ansi_views.get(path) else {
            return div().into_any_element();
        };
        let terminal = self.terminal.read(cx);
        let palette = terminal.palette();
        div()
            .id(SharedString::from(format!("ansi-preview-{path}")))
            .flex_1()
            .flex()
            .flex_col()
            .px_3()
            .py_2()
            .overflow_scroll()
            .bg(rgb(palette.background))
            .font(terminal.font())
            .text_sm()
            .children(draw_lines(&view.lines, palette))
            .when(view.truncated, |this| this.child(truncated_note()))
            .into_any_element()
    }
}

/// One row per line, each span in its colours and weight.
pub(super) fn draw_lines<'a>(
    lines: &'a [Line],
    palette: &'a Palette,
) -> impl Iterator<Item = gpui::Div> + 'a {
    lines.iter().map(move |line| {
        div()
            .flex()
            .flex_row()
            .whitespace_nowrap()
            .min_h(px(16.))
            .children(line.iter().map(|span| {
                let style = span.style;
                let mut foreground =
                    resolve(style.foreground, palette).unwrap_or(palette.foreground);
                let mut background = resolve(style.background, palette);
                if style.inverse {
                    let swapped = background.unwrap_or(palette.background);
                    background = Some(foreground);
                    foreground = swapped;
                }
                div()
                    .text_color(rgb(foreground))
                    .when_some(background, |this, background| this.bg(rgb(background)))
                    .when(style.bold, |this| this.font_weight(gpui::FontWeight::BOLD))
                    .when(style.italic, |this| this.italic())
                    .when(style.underline, |this| this.underline())
                    .when(style.dim, |this| this.opacity(0.6))
                    .child(span.text.replace('\t', "    "))
            }))
    })
}

fn resolve(color: Color, palette: &Palette) -> Option<Rgb> {
    match color {
        Color::Default => None,
        Color::Indexed(index) => Some(indexed(index, palette)),
        Color::Rgb(value) => Some(value),
    }
}
