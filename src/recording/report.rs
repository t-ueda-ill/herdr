//! `herdr log report`: turns pane recordings into a work log of the commands
//! run in them, with when each started, how long it took, and its exit status.
//!
//! Commands are found by the OSC 133 marks a shell prints around its prompt
//! and each command's output, so only shells with marks are reported. The text
//! of a command is read from the screen as the shell left it when the command
//! started, by replaying the recorded output through a terminal. Input events
//! are never read: with `--log-input` they can hold passwords typed at prompts
//! that do not echo.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use time::{OffsetDateTime, UtcOffset};

use super::clock::TimeFormat;

/// What `--time-format` defaults to: the table has one row per command, so
/// milliseconds and brackets would only widen it.
pub(crate) const DEFAULT_REPORT_TIME_FORMAT: &str = "yyyy/mm/dd hh:mi:ss";

/// How long after a prompt mark output still counts as the prompt being
/// drawn, for shells that mark no input start (OSC 133;B). Typed text echoes
/// far later than that.
const PROMPT_DRAW_SECONDS: f64 = 0.05;

/// The most characters one OSC 133 mark may hold before it is treated as
/// broken, so a stray `ESC ] 133;` does not hold back the rest of the file.
const MAX_MARK_LEN: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportFormat {
    Markdown,
    Json,
}

/// The screen a recording is replayed on. The real one is a terminal; tests
/// use a small stand-in.
pub(crate) trait ReplayScreen {
    fn write(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: u16, rows: u16);
    /// Text from the start of the prompt the cursor is in up to the cursor.
    fn prompt_text(&self) -> Option<String>;
    /// Text of the prompt the cursor is in, or that it just left: from its
    /// start through the row the command was typed on.
    fn command_rows_text(&self) -> Option<String>;
}

/// One OSC 133 mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Mark {
    /// `A`, or `P;k=i`: a new prompt starts.
    PromptStart,
    /// `B`: the prompt ends and input starts.
    InputStart,
    /// `C`: the typed command starts running.
    CommandStart,
    /// `D[;status]`: the command ended.
    CommandEnd(Option<i32>),
    /// Any other kind, such as `P;k=s` for a continuation prompt.
    Other,
}

impl Mark {
    fn parse(body: &str) -> Self {
        let mut params = body.split(';');
        let kind = params.next().unwrap_or_default();
        let rest: Vec<&str> = params.collect();
        match kind {
            "A" => Self::PromptStart,
            "P" if rest.contains(&"k=i") => Self::PromptStart,
            "B" => Self::InputStart,
            "C" => Self::CommandStart,
            "D" => Self::CommandEnd(
                rest.first()
                    .and_then(|status| status.trim().parse::<i32>().ok()),
            ),
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Piece {
    /// Output to show, marks included, so the screen sees them too.
    Text(String),
    Mark(Mark),
}

/// Finds OSC 133 marks in output that arrives in pieces, so a mark split
/// between two events is still found.
#[derive(Debug, Default)]
pub(crate) struct MarkScanner {
    pending: String,
}

const MARK_PREFIX: &str = "\u{1b}]133;";

impl MarkScanner {
    pub(crate) fn feed(&mut self, chunk: &str) -> Vec<Piece> {
        let mut text = std::mem::take(&mut self.pending);
        text.push_str(chunk);
        let mut pieces = Vec::new();
        let mut plain_start = 0;
        let mut search = 0;
        while let Some(found) = text[search..].find('\u{1b}') {
            let at = search + found;
            let rest = &text[at..];
            if rest.len() < MARK_PREFIX.len() {
                if MARK_PREFIX.starts_with(rest) {
                    push_text(&mut pieces, &text[plain_start..at]);
                    self.pending = rest.to_owned();
                    return pieces;
                }
                search = at + 1;
                continue;
            }
            if !rest.starts_with(MARK_PREFIX) {
                search = at + 1;
                continue;
            }
            let body = &rest[MARK_PREFIX.len()..];
            let terminator = body.find(['\u{7}', '\u{1b}']);
            let Some(end) = terminator else {
                if body.len() > MAX_MARK_LEN {
                    search = at + 1;
                    continue;
                }
                push_text(&mut pieces, &text[plain_start..at]);
                self.pending = rest.to_owned();
                return pieces;
            };
            let tail = &body[end..];
            let terminator_len = if tail.starts_with('\u{7}') {
                1
            } else if tail.starts_with("\u{1b}\\") {
                2
            } else if tail.len() == 1 {
                // `ESC` at the very end: the `\` may come with the next event.
                push_text(&mut pieces, &text[plain_start..at]);
                self.pending = rest.to_owned();
                return pieces;
            } else {
                search = at + 1;
                continue;
            };
            let mark_end = at + MARK_PREFIX.len() + end + terminator_len;
            push_text(&mut pieces, &text[plain_start..mark_end]);
            pieces.push(Piece::Mark(Mark::parse(&body[..end])));
            plain_start = mark_end;
            search = mark_end;
        }
        push_text(&mut pieces, &text[plain_start..]);
        pieces
    }

    /// What is held back at the end of the recording, given to the screen as
    /// it is.
    pub(crate) fn finish(&mut self) -> Option<String> {
        (!self.pending.is_empty()).then(|| std::mem::take(&mut self.pending))
    }
}

fn push_text(pieces: &mut Vec<Piece>, text: &str) {
    if !text.is_empty() {
        pieces.push(Piece::Text(text.to_owned()));
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CommandRecord {
    pub(crate) command: String,
    pub(crate) started: OffsetDateTime,
    pub(crate) ended: Option<OffsetDateTime>,
    pub(crate) exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RecordingReport {
    pub(crate) file: String,
    pub(crate) title: String,
    pub(crate) started: Option<OffsetDateTime>,
    pub(crate) ended: Option<OffsetDateTime>,
    /// Whether any OSC 133 mark was seen, so "no commands" can tell a shell
    /// without marks from one where nothing ran.
    pub(crate) marked: bool,
    pub(crate) commands: Vec<CommandRecord>,
}

/// Replays one recording on screens that `new_screen` makes for its size.
pub(crate) fn build_report<S: ReplayScreen>(
    file: &str,
    input: impl BufRead,
    mut new_screen: impl FnMut(u16, u16) -> S,
) -> io::Result<RecordingReport> {
    let mut report = RecordingReport {
        file: file.to_owned(),
        title: String::new(),
        started: None,
        ended: None,
        marked: false,
        commands: Vec::new(),
    };
    let mut origin: Option<i64> = None;
    let mut screen: Option<S> = None;
    let mut scanner = MarkScanner::default();
    let mut state = ReplayState::default();
    for line in input.lines() {
        let line = match line {
            Ok(line) => line,
            // A file still being written has no gzip trailer yet.
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err),
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if let Some(timestamp) = value.get("timestamp").and_then(serde_json::Value::as_i64) {
            origin = Some(timestamp);
            report.started = at(timestamp, 0.0);
            report.title = value
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let size = |key: &str, fallback: u16| {
                value
                    .get(key)
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .unwrap_or(fallback)
            };
            screen = Some(new_screen(size("width", 80), size("height", 24)));
            continue;
        }
        let (Some(origin), Some(screen)) = (origin, screen.as_mut()) else {
            continue;
        };
        let (Some(elapsed), Some(code), Some(data)) = (
            value.get(0).and_then(serde_json::Value::as_f64),
            value.get(1).and_then(serde_json::Value::as_str),
            value.get(2).and_then(serde_json::Value::as_str),
        ) else {
            continue;
        };
        let Some(time) = at(origin, elapsed) else {
            continue;
        };
        report.ended = Some(time);
        match code {
            "o" => {
                for piece in scanner.feed(data) {
                    match piece {
                        Piece::Text(text) => screen.write(text.as_bytes()),
                        Piece::Mark(mark) => {
                            report.marked = true;
                            state.on_mark(mark, elapsed, time, screen, &mut report.commands);
                        }
                    }
                }
                state.after_output(elapsed, screen);
            }
            "r" => {
                if let Some((cols, rows)) = data.split_once('x').and_then(|(cols, rows)| {
                    Some((cols.parse::<u16>().ok()?, rows.parse::<u16>().ok()?))
                }) {
                    if cols > 0 && rows > 0 {
                        screen.resize(cols, rows);
                    }
                }
            }
            // Why input is skipped: with `--log-input` it can hold passwords.
            _ => {}
        }
    }
    if let (Some(rest), Some(screen)) = (scanner.finish(), screen.as_mut()) {
        screen.write(rest.as_bytes());
    }
    Ok(report)
}

#[derive(Debug, Default)]
struct ReplayState {
    /// When the current prompt started, while its command has not.
    prompt_started: Option<f64>,
    /// The prompt as drawn, removed from the front of the command text.
    prompt_text: Option<String>,
    /// The prompt ended with an input mark, which beats the timing guess.
    input_marked: bool,
    /// Continuation prompts (PS2) drawn after the first input mark, removed
    /// from the front of the command's later lines.
    continuation_prompts: Vec<String>,
    /// The command running now, as an index into the commands.
    running: Option<usize>,
}

impl ReplayState {
    fn on_mark(
        &mut self,
        mark: Mark,
        elapsed: f64,
        time: OffsetDateTime,
        screen: &impl ReplayScreen,
        commands: &mut Vec<CommandRecord>,
    ) {
        match mark {
            Mark::PromptStart => {
                self.end_running(time, None, commands);
                self.prompt_started = Some(elapsed);
                self.prompt_text = None;
                self.input_marked = false;
                self.continuation_prompts.clear();
            }
            Mark::InputStart if self.input_marked => {
                // Why only the cursor's row: the text from the prompt's start
                // also holds the command lines typed before this one.
                if let Some(text) = screen.prompt_text() {
                    let row = text.rsplit('\n').next().unwrap_or_default();
                    self.continuation_prompts.push(row.to_owned());
                }
            }
            Mark::InputStart => {
                self.prompt_text = screen.prompt_text();
                self.input_marked = true;
            }
            Mark::CommandStart => {
                self.end_running(time, None, commands);
                let command = screen
                    .command_rows_text()
                    .map(|text| {
                        command_text(
                            &text,
                            self.prompt_text.as_deref(),
                            &self.continuation_prompts,
                        )
                    })
                    .unwrap_or_default();
                self.prompt_started = None;
                self.prompt_text = None;
                self.input_marked = false;
                self.continuation_prompts.clear();
                if command.is_empty() {
                    return;
                }
                commands.push(CommandRecord {
                    command,
                    started: time,
                    ended: None,
                    exit_code: None,
                });
                self.running = Some(commands.len() - 1);
            }
            Mark::CommandEnd(status) => self.end_running(time, status, commands),
            Mark::Other => {}
        }
    }

    fn end_running(
        &mut self,
        time: OffsetDateTime,
        status: Option<i32>,
        commands: &mut [CommandRecord],
    ) {
        if let Some(index) = self.running.take() {
            if let Some(command) = commands.get_mut(index) {
                command.ended = Some(time);
                command.exit_code = status;
            }
        }
    }

    fn after_output(&mut self, elapsed: f64, screen: &impl ReplayScreen) {
        if self.input_marked {
            return;
        }
        if let Some(started) = self.prompt_started {
            if elapsed - started <= PROMPT_DRAW_SECONDS {
                self.prompt_text = screen.prompt_text();
            }
        }
    }
}

/// `origin` whole seconds plus `elapsed`, as a UTC time.
fn at(origin: i64, elapsed: f64) -> Option<OffsetDateTime> {
    if !elapsed.is_finite() || elapsed < 0.0 {
        return None;
    }
    // Why add whole seconds apart: an f64 of epoch nanoseconds has only
    // about 256 ns resolution.
    let nanos = i128::from(origin) * 1_000_000_000 + (elapsed * 1_000_000_000.0).round() as i128;
    OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()
}

/// The command typed at a prompt: the prompt rows' text without the prompt
/// itself, on one line. When the prompt is not known, or the rows no longer
/// start with it, the rows are kept whole, prompt included. A later line that
/// starts with one of `continuations` loses it.
fn command_text(rows: &str, prompt: Option<&str>, continuations: &[String]) -> String {
    let rows = rows.trim_end();
    let typed = prompt
        .map(str::trim_end)
        .filter(|prompt| !prompt.is_empty())
        .and_then(|prompt| rows.strip_prefix(prompt))
        .unwrap_or(rows);
    typed
        .lines()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                return line;
            }
            continuations
                .iter()
                .map(|prompt| prompt.trim_end())
                .filter(|prompt| !prompt.is_empty())
                .find_map(|prompt| line.strip_prefix(prompt))
                .unwrap_or(line)
        })
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The time format a report uses without `--time-format`: `[log] time_format`
/// once the user changed it, else the report's own shorter default, since the
/// recording default (brackets and milliseconds) is made for event lines.
fn report_time_format(configured: &str) -> &str {
    if configured == super::DEFAULT_TIME_FORMAT || TimeFormat::parse(configured).is_err() {
        DEFAULT_REPORT_TIME_FORMAT
    } else {
        configured
    }
}

/// Writes the report of `files` to stdout. Files that cannot be read are
/// reported on stderr and left out; the result says whether any was.
pub(crate) fn report_files(
    files: &[PathBuf],
    format: ReportFormat,
    time_format: Option<&str>,
) -> io::Result<bool> {
    let configured;
    let spec = match time_format {
        Some(spec) => spec,
        None => {
            configured = crate::config::Config::load().config.log.time_format;
            report_time_format(&configured)
        }
    };
    let time_format =
        TimeFormat::parse(spec).map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    let mut reports = Vec::new();
    let mut all_read = true;
    for path in files {
        match read_report(path) {
            Ok(report) => reports.push(report),
            Err(err) => {
                eprintln!("herdr log report: {}: {err}", path.display());
                all_read = false;
            }
        }
    }
    sort_reports(&mut reports);
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let written = match format {
        ReportFormat::Markdown => write_markdown(
            &reports,
            &mut out,
            &time_format,
            super::show::platform_offset_at,
        ),
        ReportFormat::Json => write_json(&reports, &mut out, super::show::platform_offset_at),
    }
    .and_then(|()| out.flush());
    match written {
        // Why not an error: `herdr log report FILE | head` closes the pipe early.
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(all_read),
        Err(err) => Err(err),
        Ok(()) => Ok(all_read),
    }
}

fn read_report(path: &Path) -> io::Result<RecordingReport> {
    let input = super::show::open(path)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    build_report(&name, input, TerminalScreen::new)
}

/// The commands a work log finds in `output` of a pane `cols` wide, as if
/// the pane printed all of it at once: text typed ahead of a prompt then
/// echoes right after it.
#[cfg(all(test, unix))]
pub(crate) fn commands_in_output(output: &str, cols: u16) -> Vec<String> {
    let recording = format!(
        "{}\n{}\n",
        serde_json::json!({"version": 3, "width": cols, "height": 24, "timestamp": 0}),
        serde_json::json!([0.0, "o", output])
    );
    build_report("output", recording.as_bytes(), TerminalScreen::new)
        .map(|report| report.commands.into_iter().map(|c| c.command).collect())
        .unwrap_or_default()
}

/// Oldest recording first, so several panes' files read as one day.
fn sort_reports(reports: &mut [RecordingReport]) {
    reports.sort_by(|a, b| a.started.cmp(&b.started).then_with(|| a.file.cmp(&b.file)));
}

fn local(at: OffsetDateTime, offset_at: &mut impl FnMut(i64) -> Option<i32>) -> OffsetDateTime {
    let offset = offset_at(at.unix_timestamp())
        .and_then(|secs| UtcOffset::from_whole_seconds(secs).ok())
        .unwrap_or(UtcOffset::UTC);
    at.to_offset(offset)
}

fn duration_text(started: OffsetDateTime, ended: Option<OffsetDateTime>) -> String {
    let Some(ended) = ended else {
        return "-".to_owned();
    };
    let seconds = (ended - started).as_seconds_f64().max(0.0);
    if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else if seconds < 3600.0 {
        let whole = seconds.round() as u64;
        format!("{}m{:02}s", whole / 60, whole % 60)
    } else {
        let minutes = (seconds / 60.0).round() as u64;
        format!("{}h{:02}m", minutes / 60, minutes % 60)
    }
}

/// A table cell: `|` would end the cell and a backtick the code span.
fn markdown_code_cell(text: &str) -> String {
    let escaped = text.replace('|', "\\|");
    let longest_run = escaped.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest_run + 1);
    let pad = if escaped.starts_with('`') || escaped.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{escaped}{pad}{fence}")
}

fn markdown_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '#' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn write_markdown(
    reports: &[RecordingReport],
    out: &mut impl Write,
    format: &TimeFormat,
    mut offset_at: impl FnMut(i64) -> Option<i32>,
) -> io::Result<()> {
    writeln!(out, "# Work log")?;
    for report in reports {
        writeln!(out)?;
        let heading = if report.title.is_empty() {
            markdown_text(&report.file)
        } else {
            format!(
                "{} ({})",
                markdown_text(&report.title),
                markdown_text(&report.file)
            )
        };
        writeln!(out, "## {heading}")?;
        writeln!(out)?;
        if let (Some(started), Some(ended)) = (report.started, report.ended) {
            writeln!(
                out,
                "- Recorded: {} to {}",
                format.spell(local(started, &mut offset_at)),
                format.spell(local(ended, &mut offset_at))
            )?;
        }
        if !report.marked {
            writeln!(
                out,
                "- No command marks: the shell in this pane sent no OSC 133 marks. `herdr integration prompt-marks` prints shell code that adds them."
            )?;
            continue;
        }
        let failed = report
            .commands
            .iter()
            .filter(|command| command.exit_code.is_some_and(|code| code != 0))
            .count();
        if failed > 0 {
            writeln!(
                out,
                "- Commands: {} ({failed} failed)",
                report.commands.len()
            )?;
        } else {
            writeln!(out, "- Commands: {}", report.commands.len())?;
        }
        if report.commands.is_empty() {
            continue;
        }
        writeln!(out)?;
        writeln!(out, "| Started | Duration | Exit | Command |")?;
        writeln!(out, "| --- | --- | --- | --- |")?;
        for command in &report.commands {
            let exit = command
                .exit_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "-".to_owned());
            writeln!(
                out,
                "| {} | {} | {exit} | {} |",
                markdown_text(&format.spell(local(command.started, &mut offset_at))),
                duration_text(command.started, command.ended),
                markdown_code_cell(&command.command)
            )?;
        }
    }
    Ok(())
}

pub(crate) fn write_json(
    reports: &[RecordingReport],
    out: &mut impl Write,
    mut offset_at: impl FnMut(i64) -> Option<i32>,
) -> io::Result<()> {
    let mut rfc3339 = |at: OffsetDateTime| {
        local(at, &mut offset_at)
            .format(&time::format_description::well_known::Rfc3339)
            .ok()
    };
    let recordings: Vec<serde_json::Value> = reports
        .iter()
        .map(|report| {
            let commands: Vec<serde_json::Value> = report
                .commands
                .iter()
                .map(|command| {
                    serde_json::json!({
                        "command": command.command,
                        "started": rfc3339(command.started),
                        "ended": command.ended.and_then(&mut rfc3339),
                        "duration_seconds": command
                            .ended
                            .map(|ended| (ended - command.started).as_seconds_f64().max(0.0)),
                        "exit_code": command.exit_code,
                    })
                })
                .collect();
            serde_json::json!({
                "file": report.file,
                "title": report.title,
                "started": report.started.and_then(&mut rfc3339),
                "ended": report.ended.and_then(&mut rfc3339),
                "command_marks": report.marked,
                "commands": commands,
            })
        })
        .collect();
    serde_json::to_writer_pretty(&mut *out, &serde_json::json!({ "recordings": recordings }))
        .map_err(io::Error::other)?;
    writeln!(out)
}

/// Scrollback the replay keeps. Only the prompt being typed at is read, so a
/// little is enough.
const REPLAY_SCROLLBACK_BYTES: usize = 1024 * 1024;
/// How far above the cursor a prompt's start is looked for.
const MAX_PROMPT_ROWS: u32 = 64;

/// A real terminal, so the command text is what the screen showed after the
/// shell's line editing, not the keys that made it.
struct TerminalScreen {
    terminal: Option<crate::ghostty::Terminal>,
}

impl TerminalScreen {
    fn new(cols: u16, rows: u16) -> Self {
        let terminal = crate::ghostty::Terminal::new(cols, rows, REPLAY_SCROLLBACK_BYTES);
        if let Err(err) = &terminal {
            tracing::warn!(err = %err, "herdr log report could not start a terminal");
        }
        Self {
            terminal: terminal.ok(),
        }
    }

    /// The cursor's row counted from the top of the scrollback, and its column.
    fn cursor(terminal: &crate::ghostty::Terminal) -> Option<(u32, u16)> {
        let total = terminal.total_rows().ok()?;
        let viewport = usize::from(terminal.rows().ok()?);
        let row = total.saturating_sub(viewport) + usize::from(terminal.cursor_y().ok()?);
        Some((u32::try_from(row).ok()?, terminal.cursor_x().ok()?))
    }

    fn prompt_start(terminal: &crate::ghostty::Terminal, row: u32) -> Option<u32> {
        (row.saturating_sub(MAX_PROMPT_ROWS)..=row)
            .rev()
            .find(|candidate| {
                terminal.screen_row_prompt(*candidate).ok()
                    == Some(crate::ghostty::RowPrompt::Start)
            })
    }
}

impl ReplayScreen for TerminalScreen {
    fn write(&mut self, bytes: &[u8]) {
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.write(bytes);
        }
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        if let Some(terminal) = self.terminal.as_mut() {
            if let Err(err) = terminal.resize(cols, rows, 0, 0) {
                tracing::debug!(err = %err, "herdr log report could not resize its terminal");
            }
        }
    }

    fn prompt_text(&self) -> Option<String> {
        let terminal = self.terminal.as_ref()?;
        let (row, col) = Self::cursor(terminal)?;
        let start = Self::prompt_start(terminal, row)?;
        // Why the cursor's own cell after a print in the last column: the
        // cursor stays on that cell until the next character wraps.
        if terminal.cursor_pending_wrap().unwrap_or(false) {
            return terminal
                .read_text_screen((0, start), (col, row), false)
                .ok();
        }
        if col == 0 && row == start {
            return Some(String::new());
        }
        // The cell before the cursor ends the prompt.
        let (end_row, end_col) = if col == 0 {
            (row - 1, terminal.cols().ok()?.saturating_sub(1))
        } else {
            (row, col - 1)
        };
        terminal
            .read_text_screen((0, start), (end_col, end_row), false)
            .ok()
    }

    fn command_rows_text(&self) -> Option<String> {
        let terminal = self.terminal.as_ref()?;
        let (row, col) = Self::cursor(terminal)?;
        // Why the row above: the shell has already moved to a new line for
        // the command's output when it marks the command's start.
        let last = if col == 0 && row > 0 { row - 1 } else { row };
        let start = Self::prompt_start(terminal, last)?;
        let last_col = terminal.cols().ok()?.saturating_sub(1);
        terminal
            .read_text_screen((0, start), (last_col, last), false)
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen that knows lines, carriage returns and prompt marks, and
    /// skips every other escape sequence.
    #[derive(Default)]
    struct FakeScreen {
        lines: Vec<Vec<char>>,
        row: usize,
        col: usize,
        prompt_rows: Vec<usize>,
    }

    impl FakeScreen {
        fn new(_cols: u16, _rows: u16) -> Self {
            Self {
                lines: vec![Vec::new()],
                ..Self::default()
            }
        }

        fn put(&mut self, c: char) {
            while self.lines.len() <= self.row {
                self.lines.push(Vec::new());
            }
            let line = &mut self.lines[self.row];
            while line.len() < self.col {
                line.push(' ');
            }
            if self.col < line.len() {
                line[self.col] = c;
            } else {
                line.push(c);
            }
            self.col += 1;
        }

        fn line_text(&self, row: usize, upto: Option<usize>) -> String {
            let line = self.lines.get(row).cloned().unwrap_or_default();
            let end = upto.unwrap_or(line.len()).min(line.len());
            line[..end].iter().collect::<String>().trim_end().to_owned()
        }

        fn start_at_or_above(&self, row: usize) -> Option<usize> {
            self.prompt_rows
                .iter()
                .rev()
                .find(|start| **start <= row)
                .copied()
        }
    }

    impl ReplayScreen for FakeScreen {
        fn write(&mut self, bytes: &[u8]) {
            let text = String::from_utf8_lossy(bytes).into_owned();
            let mut chars = text.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '\u{1b}' => match chars.next() {
                        Some(']') => {
                            let mut body = String::new();
                            while let Some(c) = chars.next() {
                                if c == '\u{7}' {
                                    break;
                                }
                                if c == '\u{1b}' {
                                    chars.next();
                                    break;
                                }
                                body.push(c);
                            }
                            if body == "133;A" || body.starts_with("133;A;") || body == "133;P;k=i"
                            {
                                if self.col != 0 {
                                    self.row += 1;
                                    self.col = 0;
                                }
                                if self.prompt_rows.last() != Some(&self.row) {
                                    self.prompt_rows.push(self.row);
                                }
                            }
                        }
                        Some('[') => {
                            for c in chars.by_ref() {
                                if ('\u{40}'..='\u{7e}').contains(&c) {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    },
                    '\r' => self.col = 0,
                    '\n' => self.row += 1,
                    '\u{8}' => self.col = self.col.saturating_sub(1),
                    c if c.is_control() => {}
                    c => self.put(c),
                }
            }
        }

        fn resize(&mut self, _cols: u16, _rows: u16) {}

        fn prompt_text(&self) -> Option<String> {
            let start = self.start_at_or_above(self.row)?;
            let mut rows: Vec<String> = (start..self.row)
                .map(|row| self.line_text(row, None))
                .collect();
            rows.push(self.line_text(self.row, Some(self.col)));
            Some(rows.join("\n"))
        }

        fn command_rows_text(&self) -> Option<String> {
            let last = if self.col == 0 && self.row > 0 {
                self.row - 1
            } else {
                self.row
            };
            let start = self.start_at_or_above(last)?;
            Some(
                (start..=last)
                    .map(|row| self.line_text(row, None))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
    }

    const ORIGIN: i64 = 1_795_000_000;

    fn header() -> String {
        format!(
            "{}\n",
            serde_json::json!({
                "version": 2,
                "width": 80,
                "height": 24,
                "timestamp": ORIGIN,
                "title": "herdr default repo pane 3",
            })
        )
    }

    fn event(at: f64, code: &str, data: &str) -> String {
        format!(
            "[{at:.6}, \"{code}\", {}]\n",
            serde_json::Value::String(data.to_owned())
        )
    }

    fn report_of(recording: &str) -> RecordingReport {
        build_report("a.cast.gz", recording.as_bytes(), FakeScreen::new).unwrap()
    }

    #[test]
    fn a_command_pasted_right_after_a_prompt_with_an_input_mark_is_kept() {
        let recording = [
            header(),
            event(
                0.10,
                "o",
                "\u{1b}]133;A\u{7}user@host:~/repo$ \u{1b}]133;B\u{7}",
            ),
            event(0.12, "o", "cargo test --all"),
            event(3.00, "o", "\r\n\u{1b}]133;C\u{7}ok\r\n"),
        ]
        .concat();

        let report = build_report("a", recording.as_bytes(), TerminalScreen::new).unwrap();

        assert_eq!(report.commands[0].command, "cargo test --all");
    }

    #[test]
    fn a_prompt_that_ends_in_the_last_column_stays_out_of_the_command() {
        let recording = [
            serde_json::json!({"version": 3, "width": 20, "height": 24, "timestamp": ORIGIN})
                .to_string()
                + "\n",
            event(
                0.10,
                "o",
                "\u{1b}]133;A\u{7}12345678901234567890\u{1b}]133;B\u{7}",
            ),
            event(0.12, "o", "echo one"),
            event(3.00, "o", "\r\n\u{1b}]133;C\u{7}one\r\n"),
        ]
        .concat();

        let report = build_report("a", recording.as_bytes(), TerminalScreen::new).unwrap();

        assert_eq!(report.commands[0].command, "echo one");
    }

    fn time(elapsed: f64) -> OffsetDateTime {
        at(ORIGIN, elapsed).unwrap()
    }

    /// Herdr's own marks: a prompt mark before each prompt and a command
    /// mark before each command's output, nothing else.
    fn herdr_marked_session() -> String {
        [
            header(),
            event(0.10, "o", "\u{1b}]133;A\u{7}"),
            event(0.11, "o", "user@host:~/repo$ "),
            event(2.00, "o", "c"),
            event(2.10, "o", "argo test"),
            event(3.00, "o", "\r\n\u{1b}]133;C\u{7}"),
            event(3.50, "o", "running 3 tests\r\nok\r\n"),
            event(13.25, "o", "\u{1b}]133;A\u{7}"),
            event(13.26, "o", "user@host:~/repo$ "),
            event(20.00, "o", "git status"),
            event(21.00, "o", "\r\n\u{1b}]133;C\u{7}On branch main\r\n"),
        ]
        .concat()
    }

    #[test]
    fn report_follows_a_changed_log_time_format_and_keeps_its_own_default() {
        assert_eq!(
            report_time_format(super::super::DEFAULT_TIME_FORMAT),
            DEFAULT_REPORT_TIME_FORMAT
        );
        assert_eq!(report_time_format("hh:mi"), "hh:mi");
    }

    #[test]
    fn herdr_marks_give_each_command_with_its_start_and_duration() {
        let report = report_of(&herdr_marked_session());
        assert!(report.marked);
        assert_eq!(report.title, "herdr default repo pane 3");
        assert_eq!(report.started, Some(time(0.0)));
        assert_eq!(report.ended, Some(time(21.0)));
        assert_eq!(
            report.commands,
            vec![
                CommandRecord {
                    command: "cargo test".to_owned(),
                    started: time(3.0),
                    ended: Some(time(13.25)),
                    exit_code: None,
                },
                CommandRecord {
                    command: "git status".to_owned(),
                    started: time(21.0),
                    ended: None,
                    exit_code: None,
                },
            ]
        );
    }

    #[test]
    fn an_input_mark_ends_the_prompt_and_an_end_mark_gives_the_exit_status() {
        let recording = [
            header(),
            event(0.1, "o", "\u{1b}]133;A;cl=line\u{7}❯ \u{1b}]133;B\u{7}"),
            // Typed long after the prompt was drawn, which the input mark
            // makes irrelevant.
            event(5.0, "o", "make build"),
            event(6.0, "o", "\r\n\u{1b}]133;C\u{7}error\r\n"),
            event(8.0, "o", "\u{1b}]133;D;2\u{1b}\\"),
            event(8.1, "o", "\u{1b}]133;A\u{7}❯ \u{1b}]133;B\u{7}"),
        ]
        .concat();
        let report = report_of(&recording);
        assert_eq!(
            report.commands,
            vec![CommandRecord {
                command: "make build".to_owned(),
                started: time(6.0),
                ended: Some(time(8.0)),
                exit_code: Some(2),
            }]
        );
    }

    #[test]
    fn a_mark_split_between_two_events_is_still_found() {
        let recording = [
            header(),
            event(0.1, "o", "\u{1b}]13"),
            event(0.1, "o", "3;A\u{7}$ "),
            event(1.0, "o", "ls\r\n\u{1b}]133"),
            event(1.0, "o", ";C\u{1b}"),
            event(1.0, "o", "\\file\r\n"),
            event(2.0, "o", "\u{1b}]133;D;0\u{7}"),
        ]
        .concat();
        let report = report_of(&recording);
        assert_eq!(report.commands.len(), 1);
        assert_eq!(report.commands[0].command, "ls");
        assert_eq!(report.commands[0].exit_code, Some(0));
    }

    #[test]
    fn input_events_are_never_read() {
        let recording = [
            header(),
            event(0.1, "o", "\u{1b}]133;A\u{7}$ "),
            event(1.0, "o", "sudo true"),
            event(1.5, "o", "\r\n\u{1b}]133;C\u{7}[sudo] password: "),
            event(2.0, "i", "hunter2\r"),
            event(3.0, "o", "\r\n\u{1b}]133;D;0\u{7}"),
        ]
        .concat();
        let report = report_of(&recording);
        let mut markdown = Vec::new();
        write_markdown(
            std::slice::from_ref(&report),
            &mut markdown,
            &TimeFormat::parse(DEFAULT_REPORT_TIME_FORMAT).unwrap(),
            |_| None,
        )
        .unwrap();
        let mut json = Vec::new();
        write_json(&[report], &mut json, |_| None).unwrap();
        for text in [markdown, json] {
            let text = String::from_utf8(text).unwrap();
            assert!(text.contains("sudo true"), "{text}");
            assert!(!text.contains("hunter2"), "{text}");
        }
    }

    #[test]
    fn a_recording_without_marks_says_so() {
        let recording = [header(), event(0.1, "o", "$ ls\r\nfile\r\n")].concat();
        let report = report_of(&recording);
        assert!(!report.marked);
        let mut out = Vec::new();
        write_markdown(
            &[report],
            &mut out,
            &TimeFormat::parse("ss").unwrap(),
            |_| None,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("No command marks"), "{text}");
        assert!(!text.contains("| Started"), "{text}");
    }

    #[test]
    fn an_empty_command_line_is_left_out() {
        let recording = [
            header(),
            event(0.1, "o", "\u{1b}]133;A\u{7}$ "),
            event(1.0, "o", "\r\n\u{1b}]133;C\u{7}"),
            event(1.1, "o", "\u{1b}]133;A\u{7}$ "),
        ]
        .concat();
        let report = report_of(&recording);
        assert!(report.marked);
        assert!(report.commands.is_empty());
    }

    #[test]
    fn the_markdown_table_lists_times_durations_and_exit_codes() {
        let report = RecordingReport {
            file: "repo-20261212-100000-pane-3.cast.gz".to_owned(),
            title: "herdr default repo pane 3".to_owned(),
            started: Some(time(0.0)),
            ended: Some(time(4000.0)),
            marked: true,
            commands: vec![
                CommandRecord {
                    command: "cargo test".to_owned(),
                    started: time(3.0),
                    ended: Some(time(13.5)),
                    exit_code: Some(0),
                },
                CommandRecord {
                    command: "grep -c a|b `x`".to_owned(),
                    started: time(100.0),
                    ended: Some(time(225.0)),
                    exit_code: Some(1),
                },
                CommandRecord {
                    command: "sleep 3600".to_owned(),
                    started: time(300.0),
                    ended: Some(time(3990.0)),
                    exit_code: None,
                },
                CommandRecord {
                    command: "vim".to_owned(),
                    started: time(3995.0),
                    ended: None,
                    exit_code: None,
                },
            ],
        };
        let mut out = Vec::new();
        write_markdown(
            &[report],
            &mut out,
            &TimeFormat::parse(DEFAULT_REPORT_TIME_FORMAT).unwrap(),
            |_| Some(9 * 3600),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            concat!(
                "# Work log\n",
                "\n",
                "## herdr default repo pane 3 (repo-20261212-100000-pane-3.cast.gz)\n",
                "\n",
                "- Recorded: 2026/11/18 20:06:40 to 2026/11/18 21:13:20\n",
                "- Commands: 4 (1 failed)\n",
                "\n",
                "| Started | Duration | Exit | Command |\n",
                "| --- | --- | --- | --- |\n",
                "| 2026/11/18 20:06:43 | 10.5s | 0 | `cargo test` |\n",
                "| 2026/11/18 20:08:20 | 2m05s | 1 | `` grep -c a\\|b `x` `` |\n",
                "| 2026/11/18 20:11:40 | 1h02m | - | `sleep 3600` |\n",
                "| 2026/11/18 21:13:15 | - | - | `vim` |\n",
            )
        );
    }

    #[test]
    fn json_gives_local_times_and_seconds() {
        let report = report_of(&herdr_marked_session());
        let mut out = Vec::new();
        write_json(&[report], &mut out, |_| Some(9 * 3600)).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let recording = &value["recordings"][0];
        assert_eq!(recording["file"], "a.cast.gz");
        assert_eq!(recording["command_marks"], true);
        assert_eq!(recording["started"], "2026-11-18T20:06:40+09:00");
        let first = &recording["commands"][0];
        assert_eq!(first["command"], "cargo test");
        assert_eq!(first["started"], "2026-11-18T20:06:43+09:00");
        assert_eq!(first["duration_seconds"], 10.25);
        assert_eq!(first["exit_code"], serde_json::Value::Null);
        let last = &recording["commands"][1];
        assert_eq!(last["ended"], serde_json::Value::Null);
    }

    #[test]
    fn recordings_are_listed_oldest_first() {
        let make = |file: &str, started: f64| RecordingReport {
            file: file.to_owned(),
            title: String::new(),
            started: Some(time(started)),
            ended: None,
            marked: false,
            commands: Vec::new(),
        };
        let mut reports = vec![make("b", 10.0), make("c", 5.0), make("a", 10.0)];
        sort_reports(&mut reports);
        let order: Vec<&str> = reports.iter().map(|report| report.file.as_str()).collect();
        assert_eq!(order, vec!["c", "a", "b"]);
    }

    #[test]
    fn command_text_drops_the_prompt_only_when_the_rows_start_with_it() {
        assert_eq!(command_text("$ ls -la", Some("$ "), &[]), "ls -la");
        assert_eq!(command_text("info\n❯ make", Some("info\n❯"), &[]), "make");
        assert_eq!(command_text("λ echo a > b", None, &[]), "λ echo a > b");
        assert_eq!(command_text("% ls", Some("$"), &[]), "% ls");
        assert_eq!(
            command_text("$ for x in 1 2\n> do echo $x\n> done", Some("$"), &[]),
            "for x in 1 2 > do echo $x > done"
        );
    }

    #[test]
    fn command_text_drops_continuation_prompts_from_later_lines_only() {
        let continuations = ["> ".to_owned()];
        assert_eq!(
            command_text(
                "$ for x in 1 2\n> do echo $x > y\n> done",
                Some("$ "),
                &continuations
            ),
            "for x in 1 2 do echo $x > y done"
        );
        assert_eq!(
            command_text("$ > out\nnext", Some("$ "), &continuations),
            "> out next"
        );
    }

    #[test]
    fn marks_parse_their_kind_and_exit_status() {
        assert_eq!(Mark::parse("A"), Mark::PromptStart);
        assert_eq!(Mark::parse("A;cl=line;aid=12"), Mark::PromptStart);
        assert_eq!(Mark::parse("P;k=i"), Mark::PromptStart);
        assert_eq!(Mark::parse("P;k=s"), Mark::Other);
        assert_eq!(Mark::parse("B"), Mark::InputStart);
        assert_eq!(Mark::parse("C;"), Mark::CommandStart);
        assert_eq!(Mark::parse("D;127;aid=1"), Mark::CommandEnd(Some(127)));
        assert_eq!(Mark::parse("D"), Mark::CommandEnd(None));
        assert_eq!(Mark::parse("D;x"), Mark::CommandEnd(None));
    }

    #[test]
    fn the_scanner_passes_other_escapes_through_and_holds_back_an_unfinished_mark() {
        let mut scanner = MarkScanner::default();
        assert_eq!(
            scanner.feed("\u{1b}[0mhi\u{1b}]0;title\u{7}"),
            vec![Piece::Text("\u{1b}[0mhi\u{1b}]0;title\u{7}".to_owned())]
        );
        assert_eq!(
            scanner.feed("x\u{1b}]133;D;"),
            vec![Piece::Text("x".to_owned())]
        );
        assert_eq!(
            scanner.feed("1\u{7}y"),
            vec![
                Piece::Text("\u{1b}]133;D;1\u{7}".to_owned()),
                Piece::Mark(Mark::CommandEnd(Some(1))),
                Piece::Text("y".to_owned()),
            ]
        );
        assert_eq!(scanner.feed("\u{1b}]1"), Vec::new());
        assert_eq!(scanner.finish(), Some("\u{1b}]1".to_owned()));
        assert_eq!(scanner.finish(), None);
    }

    #[test]
    fn a_broken_mark_does_not_hold_back_the_rest() {
        let mut scanner = MarkScanner::default();
        let long = format!("\u{1b}]133;{}", "x".repeat(MAX_MARK_LEN + 1));
        assert_eq!(scanner.feed(&long), vec![Piece::Text(long.clone())]);
        assert_eq!(scanner.finish(), None);
    }
}

/// The same replay on the real terminal, which needs libghostty-vt.
#[cfg(test)]
mod terminal_tests {
    use std::io::Write as _;

    use super::*;

    fn recording(events: &[(f64, &str, &str)]) -> String {
        let mut text = format!(
            "{}\n",
            serde_json::json!({
                "version": 2, "width": 40, "height": 10,
                "timestamp": 1_795_000_000, "title": "t",
            })
        );
        for (at, code, data) in events {
            text.push_str(&format!(
                "[{at:.6}, \"{code}\", {}]\n",
                serde_json::Value::String((*data).to_owned())
            ));
        }
        text
    }

    fn commands(text: &str) -> Vec<(String, Option<i32>)> {
        build_report("a", text.as_bytes(), TerminalScreen::new)
            .unwrap()
            .commands
            .into_iter()
            .map(|command| (command.command, command.exit_code))
            .collect()
    }

    #[test]
    fn the_terminal_shows_the_command_after_line_editing_without_the_prompt() {
        let text = recording(&[
            (0.10, "o", "\u{1b}]133;A\u{7}"),
            (0.11, "o", "user@host:~$ "),
            // Typed `gti`, erased two characters, then typed `it status`.
            (2.0, "o", "gti"),
            (2.5, "o", "\u{8}\u{8}\u{1b}[K"),
            (3.0, "o", "it status"),
            (4.0, "o", "\r\n\u{1b}]133;C\u{7}On branch main\r\n"),
            (
                5.0,
                "o",
                "\u{1b}]133;D;0\u{7}\u{1b}]133;A\u{7}user@host:~$ ",
            ),
        ]);
        assert_eq!(commands(&text), vec![("git status".to_owned(), Some(0))]);
    }

    #[test]
    fn an_input_mark_on_a_two_line_prompt_leaves_only_the_command() {
        let text = recording(&[
            (
                0.1,
                "o",
                "\u{1b}]133;A\u{7}~/repo on main\r\n❯ \u{1b}]133;B\u{7}",
            ),
            (9.0, "o", "cargo build"),
            (9.5, "o", "\r\n\u{1b}]133;C\u{7}"),
            (12.0, "o", "\u{1b}]133;D;101\u{7}"),
        ]);
        assert_eq!(commands(&text), vec![("cargo build".to_owned(), Some(101))]);
    }

    #[test]
    fn a_command_continued_on_a_second_line_keeps_both_lines() {
        // The marks Ghostty's bash integration puts in PS1 and PS2.
        let text = recording(&[
            (
                0.1,
                "o",
                "\u{1b}]133;A\u{7}\u{1b}]133;P;k=i\u{7}$ \u{1b}]133;B\u{7}",
            ),
            (2.0, "o", "echo one \\"),
            (3.0, "o", "\r\n\u{1b}]133;P;k=s\u{7}> \u{1b}]133;B\u{7}"),
            (4.0, "o", "two"),
            (5.0, "o", "\r\n\u{1b}]133;C;\u{7}one two\r\n"),
            (6.0, "o", "\u{1b}]133;D;0\u{7}"),
        ]);
        assert_eq!(
            commands(&text),
            vec![("echo one \\ two".to_owned(), Some(0))]
        );
    }

    #[test]
    fn a_two_line_prompt_marked_like_ghostty_leaves_only_the_command() {
        let text = recording(&[
            (
                0.1,
                "o",
                "\u{1b}]133;A\u{7}\u{1b}]133;P;k=i\u{7}~/repo\r\n\u{1b}]133;P;k=s\u{7}$ \u{1b}]133;B\u{7}",
            ),
            (2.0, "o", "ls"),
            (3.0, "o", "\r\n\u{1b}]133;C;\u{7}"),
        ]);
        assert_eq!(commands(&text), vec![("ls".to_owned(), None)]);
    }

    #[test]
    fn a_command_longer_than_a_row_is_read_whole() {
        let long = format!("echo {}", "a".repeat(60));
        let text = recording(&[
            (0.1, "o", "\u{1b}]133;A\u{7}$ "),
            (1.0, "o", &long),
            (2.0, "o", "\r\n\u{1b}]133;C\u{7}"),
        ]);
        assert_eq!(commands(&text), vec![(long, None)]);
    }

    #[test]
    fn several_gzip_files_are_read_and_listed_oldest_first() {
        let dir = std::env::temp_dir().join(format!("herdr-log-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, timestamp: i64, command: &str| {
            let text = recording(&[
                (0.1, "o", "\u{1b}]133;A\u{7}$ "),
                (1.0, "o", command),
                (2.0, "o", "\r\n\u{1b}]133;C\u{7}"),
                (3.0, "o", "\u{1b}]133;D;0\u{7}"),
            ])
            .replace("1795000000", &timestamp.to_string());
            let path = dir.join(name);
            let mut encoder = flate2::write::GzEncoder::new(
                std::fs::File::create(&path).unwrap(),
                flate2::Compression::fast(),
            );
            encoder.write_all(text.as_bytes()).unwrap();
            encoder.finish().unwrap();
            path
        };
        let late = write("late.cast.gz", 1_795_000_600, "make test");
        let early = write("early.cast.gz", 1_795_000_000, "make build");
        let mut reports = vec![read_report(&late).unwrap(), read_report(&early).unwrap()];
        sort_reports(&mut reports);
        let listed: Vec<(&str, &str)> = reports
            .iter()
            .map(|report| (report.file.as_str(), report.commands[0].command.as_str()))
            .collect();
        assert_eq!(
            listed,
            vec![
                ("early.cast.gz", "make build"),
                ("late.cast.gz", "make test")
            ]
        );
        assert!(read_report(&dir.join("missing.cast.gz")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
