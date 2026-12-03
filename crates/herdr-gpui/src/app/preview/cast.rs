//! A player for asciicast recordings: the output replays through a terminal
//! emulator and draws with the terminal's font. Play, pause, speed, jumps
//! and markers on the seek bar; input events are not shown.
use std::sync::Arc;
use std::time::Instant;

use ghostty_vt::{CellWide, RenderState, RowCells, RowIterator, Terminal};

use super::*;
use crate::cast::{self, Cast, Event};

const SPEEDS: [f64; 4] = [0.5, 1.0, 2.0, 4.0];

/// What a recording was read from, so a change reads it again.
#[derive(Clone, PartialEq)]
enum Source {
    Text(String),
    Bytes(Arc<Vec<u8>>),
}

pub(in crate::app) struct CastPlayer {
    source: Source,
    cast: Result<Cast, String>,
    screen: Option<Screen>,
    /// Seconds into the recording.
    position: f64,
    speed: usize,
    /// When playing: the instant and position play last started from.
    playing: Option<(Instant, f64)>,
}

/// The emulator the output is replayed through.
struct Screen {
    terminal: Terminal,
    render: RenderState,
    /// How many events it has been fed.
    fed: usize,
}

/// One run of cells sharing a style.
struct Run {
    text: String,
    foreground: Option<u32>,
    background: Option<u32>,
    bold: bool,
    italic: bool,
    underline: bool,
}

impl CastPlayer {
    fn new(source: Source) -> Self {
        let cast = match &source {
            Source::Text(text) => cast::parse(text),
            Source::Bytes(bytes) => cast::read(bytes),
        };
        Self {
            source,
            cast,
            screen: None,
            position: 0.0,
            speed: 1,
            playing: None,
        }
    }

    fn duration(&self) -> f64 {
        self.cast.as_ref().map_or(0.0, |cast| cast.duration)
    }

    fn play_pause(&mut self) {
        if self.playing.take().is_some() {
            return;
        }
        if self.position >= self.duration() {
            self.position = 0.0;
        }
        self.playing = Some((Instant::now(), self.position));
    }

    fn seek(&mut self, to: f64) {
        self.position = to.clamp(0.0, self.duration());
        if self.playing.is_some() {
            self.playing = Some((Instant::now(), self.position));
        }
    }

    fn cycle_speed(&mut self) {
        self.speed = (self.speed + 1) % SPEEDS.len();
        if self.playing.is_some() {
            self.playing = Some((Instant::now(), self.position));
        }
    }

    /// Moves the position on while playing and feeds the emulator up to it.
    fn advance(&mut self) {
        if let Some((started, from)) = self.playing {
            let at = from + started.elapsed().as_secs_f64() * SPEEDS[self.speed];
            self.position = at.min(self.duration());
            if at >= self.duration() {
                self.playing = None;
            }
        }
        let Ok(cast) = &self.cast else {
            return;
        };
        let until = cast::events_until(cast, self.position);
        if self
            .screen
            .as_ref()
            .is_some_and(|screen| screen.fed > until)
        {
            self.screen = None;
        }
        if self.screen.is_none() {
            match (
                Terminal::new(cast.width, cast.height, 0),
                RenderState::new(),
            ) {
                (Ok(terminal), Ok(render)) => {
                    self.screen = Some(Screen {
                        terminal,
                        render,
                        fed: 0,
                    })
                }
                (Err(error), _) | (_, Err(error)) => {
                    self.cast = Err(format!("cannot start the terminal: {error}"));
                    return;
                }
            }
        }
        let Some(screen) = self.screen.as_mut() else {
            return;
        };
        for (_, event) in &cast.events[screen.fed..until] {
            match event {
                Event::Output(data) => screen.terminal.write(data.as_bytes()),
                Event::Resize { width, height } => {
                    if let Err(error) = screen.terminal.resize(*width, *height, 8, 16) {
                        log::debug!("cast resize failed: {error}");
                    }
                }
            }
        }
        screen.fed = until;
    }

    /// The screen as rows of style runs, with the default colours.
    fn rows(&mut self) -> (Vec<Vec<Run>>, u32, u32) {
        let Some(screen) = self.screen.as_mut() else {
            return (Vec::new(), 0xd0d0d0, 0x101010);
        };
        let pack = |c: ghostty_vt::RgbColor| {
            (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
        };
        if screen.render.update(&screen.terminal).is_err() {
            return (Vec::new(), 0xd0d0d0, 0x101010);
        }
        let (foreground, background) = screen
            .render
            .colors()
            .map_or((0xd0d0d0, 0x101010), |colors| {
                (pack(colors.foreground), pack(colors.background))
            });
        let (Ok(mut row_iterator), Ok(mut cells)) = (RowIterator::new(), RowCells::new()) else {
            return (Vec::new(), foreground, background);
        };
        let Ok(mut rows) = screen.render.populate_row_iterator(&mut row_iterator) else {
            return (Vec::new(), foreground, background);
        };
        let mut out = Vec::new();
        while rows.next() {
            let mut runs: Vec<Run> = Vec::new();
            if let Ok(mut row) = rows.populate_cells(&mut cells) {
                while row.next() {
                    if row.wide().is_ok_and(|wide| wide == CellWide::SpacerTail) {
                        continue;
                    }
                    let text = row.grapheme_text().unwrap_or_default();
                    let text = if text.is_empty() {
                        " ".to_owned()
                    } else {
                        text
                    };
                    let style = row.style().unwrap_or_default();
                    let mut fg = row.fg_color().ok().flatten().map(pack);
                    let mut bg = row.bg_color().ok().flatten().map(pack);
                    if style.inverse {
                        let swapped = bg.unwrap_or(background);
                        bg = Some(fg.unwrap_or(foreground));
                        fg = Some(swapped);
                    }
                    let same = runs.last().is_some_and(|run| {
                        run.foreground == fg
                            && run.background == bg
                            && run.bold == style.bold
                            && run.italic == style.italic
                            && run.underline == style.underlined
                    });
                    match runs.last_mut() {
                        Some(run) if same => run.text.push_str(&text),
                        _ => runs.push(Run {
                            text,
                            foreground: fg,
                            background: bg,
                            bold: style.bold,
                            italic: style.italic,
                            underline: style.underlined,
                        }),
                    }
                }
            }
            out.push(runs);
        }
        (out, foreground, background)
    }
}

impl HerdrApp {
    /// Keeps the player of a recording preview in step with its source and
    /// moves it on while it plays.
    pub(in crate::app) fn sync_cast(&mut self, path: &str, compressed: bool, window: &mut Window) {
        let open = &self.model.previews;
        self.casts.retain(|shown, _| open.contains(shown));
        // Why compared borrowed: this runs on every frame while playing,
        // and a recording can be megabytes; it is copied only when it changed.
        let current = self.casts.get(path).map(|player| &player.source);
        let source = if compressed {
            let Some(bytes) = self.cast_bytes.get(path) else {
                return;
            };
            match current {
                Some(Source::Bytes(old)) if Arc::ptr_eq(old, bytes) || old == bytes => None,
                _ => Some(Source::Bytes(bytes.clone())),
            }
        } else {
            let text = super::preview_source(&self.model, path);
            match current {
                Some(Source::Text(old)) if old == text => None,
                _ => Some(Source::Text(text.to_owned())),
            }
        };
        if let Some(source) = source {
            self.casts.insert(path.to_owned(), CastPlayer::new(source));
        }
        if let Some(player) = self.casts.get_mut(path) {
            player.advance();
            if player.playing.is_some() {
                window.request_animation_frame();
            }
        }
    }

    pub(super) fn render_cast_preview(&mut self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let font = self.terminal.read(cx).font();
        if let Some(error) = self.image_errors.get(path) {
            return message(
                format!("the recording cannot be read: {error}"),
                color::blocked(),
            );
        }
        let Some(player) = self.casts.get_mut(path) else {
            return message("loading recording…".into(), color::muted());
        };
        if let Err(error) = &player.cast {
            return message(error.clone(), color::blocked());
        }
        let (rows, foreground, background) = player.rows();
        let duration = player.duration();
        let position = player.position;
        let playing = player.playing.is_some();
        let speed = SPEEDS[player.speed];
        let markers = player
            .cast
            .as_ref()
            .map(|cast| cast.markers.clone())
            .unwrap_or_default();
        let fraction = |at: f64| {
            if duration > 0.0 {
                (at / duration) as f32
            } else {
                0.0
            }
        };
        let button = |id: &'static str, label: String| {
            div()
                .id(id)
                .px_2()
                .cursor_pointer()
                .text_color(rgb(color::accent()))
                .child(label)
        };
        let control = |path: &str, change: fn(&mut CastPlayer)| {
            let path = path.to_owned();
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                if let Some(player) = this.casts.get_mut(&path) {
                    change(player);
                }
                cx.notify();
            })
        };
        let seek_by = |path: &str, by: f64| {
            let path = path.to_owned();
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                if let Some(player) = this.casts.get_mut(&path) {
                    player.seek(player.position + by);
                }
                cx.notify();
            })
        };
        let controls = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .text_xs()
            .border_b_1()
            .border_color(rgb(color::border()))
            .child(
                button("cast-play", if playing { "pause" } else { "play" }.into())
                    .on_click(control(path, CastPlayer::play_pause)),
            )
            .child(button("cast-back", "−5s".into()).on_click(seek_by(path, -5.0)))
            .child(button("cast-forward", "+5s".into()).on_click(seek_by(path, 5.0)))
            .child(button("cast-start", "start".into()).on_click(seek_by(path, f64::MIN)))
            .child(
                button("cast-speed", format!("{speed}×"))
                    .on_click(control(path, CastPlayer::cycle_speed)),
            )
            .child(div().text_color(rgb(color::muted())).child(format!(
                "{} / {}",
                clock(position),
                clock(duration)
            )));
        let bar = div()
            .relative()
            .mx_3()
            .my_1()
            .h(px(6.))
            .bg(rgb(color::border()))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(gpui::relative(fraction(position)))
                    .bg(rgb(color::accent())),
            )
            .children(markers.into_iter().enumerate().map(|(index, (at, label))| {
                let path = path.to_owned();
                div()
                    .id(SharedString::from(format!("cast-marker-{index}")))
                    .absolute()
                    .top(px(-3.))
                    .left(gpui::relative(fraction(at)))
                    .w(px(3.))
                    .h(px(12.))
                    .bg(rgb(color::working()))
                    .cursor_pointer()
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(player) = this.casts.get_mut(&path) {
                            player.seek(at);
                        }
                        cx.notify();
                    }))
            }));
        let screen = div()
            .id(SharedString::from(format!("cast-screen-{path}")))
            .flex_1()
            .overflow_scroll()
            .p_2()
            .bg(rgb(background))
            .font(font)
            .text_sm()
            .children(rows.into_iter().map(|runs| {
                div()
                    .flex()
                    .flex_row()
                    .whitespace_nowrap()
                    .children(runs.into_iter().map(|run| {
                        div()
                            .text_color(rgb(run.foreground.unwrap_or(foreground)))
                            .when_some(run.background, |this, bg| this.bg(rgb(bg)))
                            .when(run.bold, |this| this.font_weight(gpui::FontWeight::BOLD))
                            .when(run.italic, |this| this.italic())
                            .when(run.underline, |this| this.underline())
                            .child(run.text)
                    }))
            }));
        div()
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .child(controls)
            .child(bar)
            .child(screen)
            .into_any_element()
    }
}

fn message(text: String, tone: u32) -> AnyElement {
    div()
        .p_4()
        .text_color(rgb(tone))
        .child(text)
        .into_any_element()
}

/// `m:ss` of a position in seconds.
fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeks_stay_inside_the_recording_and_play_restarts_at_the_end() {
        let text =
            "{\"version\":2,\"width\":10,\"height\":2}\n[1.0,\"o\",\"a\"]\n[4.0,\"o\",\"b\"]\n";
        let mut player = CastPlayer::new(Source::Text(text.into()));
        assert_eq!(player.duration(), 4.0);
        player.seek(-3.0);
        assert_eq!(player.position, 0.0);
        player.seek(99.0);
        assert_eq!(player.position, 4.0);
        player.play_pause();
        assert_eq!(player.position, 0.0);
        assert!(player.playing.is_some());
        player.play_pause();
        assert!(player.playing.is_none());
        player.cycle_speed();
        assert_eq!(SPEEDS[player.speed], 2.0);
        assert_eq!(clock(75.9), "1:15");
    }

    #[test]
    fn replays_output_up_to_the_position_and_rewinds() {
        let text = "{\"version\":2,\"width\":10,\"height\":2}\n[1.0,\"o\",\"ab\"]\n[2.0,\"o\",\"\\u001b[1mcd\"]\n";
        let mut player = CastPlayer::new(Source::Text(text.into()));
        let first_row = |player: &mut CastPlayer| {
            player.advance();
            let (rows, ..) = player.rows();
            rows.first()
                .map(|runs| runs.iter().map(|run| run.text.as_str()).collect::<String>())
                .unwrap_or_default()
                .trim_end()
                .to_owned()
        };
        player.seek(1.5);
        assert_eq!(first_row(&mut player), "ab");
        player.seek(2.0);
        assert_eq!(first_row(&mut player), "abcd");
        player.seek(0.5);
        assert_eq!(first_row(&mut player), "");
    }
}
