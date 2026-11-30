//! Vim's keys for the document editor, as a state machine over the text and
//! the caret. Kept free of GPUI types: the window turns each key into a
//! [`Key`], and applies the returned [`Effect`]s to the editor.
//!
//! Offsets are byte offsets into the text, always on character boundaries.

use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Insert => "INSERT",
            Self::Visual => "VISUAL",
            Self::VisualLine => "VISUAL LINE",
        }
    }
}

/// One key as the window reports it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Key<'a> {
    /// The key's name: `a`, `escape`, `enter`, `left`, `backspace`.
    pub name: &'a str,
    /// The text the key types with its modifiers, if any.
    pub typed: Option<&'a str>,
    pub ctrl: bool,
    pub alt: bool,
    pub platform: bool,
}

/// What a key asks of the editor, applied in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Replace `range` of the text with `text`.
    Edit {
        range: Range<usize>,
        text: String,
    },
    /// Put the caret here, nothing selected.
    Cursor(usize),
    /// Select `range`, the caret at `head`, at the range's start when
    /// `reversed`.
    Select {
        range: Range<usize>,
        head: usize,
        reversed: bool,
    },
    Undo,
    Redo,
    Save,
    Close,
    /// Words for the status bar.
    Status(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The key is the editor's own: typing in insert mode, or a chord the
    /// window binds.
    Pass,
    /// The key was vim's.
    Handled(Vec<Effect>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Find {
    /// `f`: onto the character.
    To,
    /// `F`
    BackTo,
    /// `t`: before the character.
    Till,
    /// `T`
    BackTill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    /// The character for `f`, `F`, `t` or `T`.
    Find(Find),
    /// The character for `r`.
    Replace,
    /// The object after `i` (`true`) or `a` in an operator or selection.
    Object(bool),
    /// The key after `g`.
    G,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Span {
    /// Up to the target, without it.
    Exclusive,
    /// Up to and with the target character.
    Inclusive,
    /// Whole lines.
    Linewise,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Register {
    text: String,
    linewise: bool,
}

/// The line typed after `:`, `/` or `?`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLine {
    pub prompt: char,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Vim {
    mode: Mode,
    count: Option<usize>,
    operator: Option<(Operator, usize)>,
    wait: Option<Wait>,
    register: Register,
    last_find: Option<(Find, char)>,
    last_search: Option<(String, bool)>,
    /// The column `j` and `k` keep to, in characters.
    want_column: Option<usize>,
    anchor: usize,
    head: usize,
    command: Option<CommandLine>,
}

impl Vim {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// What the status bar shows: the mode, or the line being typed.
    pub fn status(&self) -> String {
        match &self.command {
            Some(line) => format!("{}{}", line.prompt, line.text),
            None => format!("-- {} --", self.mode.label()),
        }
    }

    /// Back to normal mode, as after reading a new document.
    pub fn reset(&mut self) {
        *self = Self {
            register: std::mem::take(&mut self.register),
            last_search: self.last_search.take(),
            ..Self::default()
        };
    }

    pub fn key(&mut self, text: &str, cursor: usize, key: Key<'_>) -> Outcome {
        let cursor = cursor.min(text.len());
        if self.command.is_some() {
            return Outcome::Handled(self.command_key(text, cursor, key));
        }
        let escape = key.name == "escape" || (key.ctrl && key.name == "[");
        if self.mode == Mode::Insert {
            if !escape {
                return Outcome::Pass;
            }
            self.mode = Mode::Normal;
            let start = line_start(text, cursor);
            let back = if cursor > start {
                prev_char(text, cursor)
            } else {
                cursor
            };
            return Outcome::Handled(vec![Effect::Cursor(back)]);
        }
        if escape {
            let pending = self.count.is_some() || self.operator.is_some() || self.wait.is_some();
            self.count = None;
            self.operator = None;
            self.wait = None;
            if matches!(self.mode, Mode::Visual | Mode::VisualLine) {
                self.mode = Mode::Normal;
                let head = normal_clamp(text, self.head);
                return Outcome::Handled(vec![Effect::Cursor(head)]);
            }
            let _ = pending;
            return Outcome::Handled(vec![Effect::Cursor(normal_clamp(text, cursor))]);
        }
        if (key.ctrl || key.alt || key.platform) && !self.takes_chord(key) {
            return Outcome::Pass;
        }
        if matches!(self.mode, Mode::Normal) {
            // Why from the editor in normal mode: a click moves the caret.
            self.head = cursor;
        } else {
            // Why kept inside the text: the disk can replace it under a
            // selection, leaving offsets past its end or inside a character.
            self.head = floor_char(text, self.head);
            self.anchor = floor_char(text, self.anchor);
        }
        let character = typed_char(key);
        let effects = match self.wait.take() {
            Some(wait) => match character {
                Some(character) => self.waited(text, wait, character),
                None => Vec::new(),
            },
            None => self.command_key_or_motion(text, key, character),
        };
        Outcome::Handled(effects)
    }

    fn takes_chord(&self, key: Key<'_>) -> bool {
        key.ctrl && !key.alt && !key.platform && matches!(key.name, "r" | "d" | "u" | "v")
    }

    fn take_count(&mut self) -> usize {
        self.count.take().unwrap_or(1)
    }

    fn command_key_or_motion(
        &mut self,
        text: &str,
        key: Key<'_>,
        character: Option<char>,
    ) -> Vec<Effect> {
        if key.ctrl {
            let count = self.take_count();
            return match key.name {
                "r" => vec![Effect::Redo; count],
                "d" | "u" => {
                    let lines = 15 * count;
                    let down = key.name == "d";
                    let target = vertical(text, self.head, lines, down, self.column(text));
                    self.move_to(text, target, Span::Linewise, true)
                }
                "v" => self.enter_visual(text, Mode::Visual),
                _ => Vec::new(),
            };
        }
        let name = match character {
            Some(character) => character,
            None => match key.name {
                "left" => 'h',
                "right" => 'l',
                "up" => 'k',
                "down" => 'j',
                "home" => '0',
                "end" => '$',
                "backspace" => 'h',
                "enter" => '+',
                "delete" => 'x',
                _ => return Vec::new(),
            },
        };
        if let Some(digit) = name.to_digit(10) {
            if digit != 0 || self.count.is_some() {
                self.count = Some(self.count.unwrap_or(0) * 10 + digit as usize);
                return Vec::new();
            }
        }
        let visual = matches!(self.mode, Mode::Visual | Mode::VisualLine);
        if self.operator.is_some() || visual {
            if let Some(effects) = self.object_start(name) {
                return effects;
            }
        }
        if let Some(motion) = self.motion_for(text, name) {
            return motion;
        }
        if visual {
            return self.visual_command(text, name);
        }
        self.normal_command(text, name)
    }

    fn object_start(&mut self, name: char) -> Option<Vec<Effect>> {
        let inner = match name {
            'i' => true,
            'a' => false,
            _ => return None,
        };
        self.wait = Some(Wait::Object(inner));
        Some(Vec::new())
    }

    /// The motion `name` names, moved or applied to the pending operator.
    fn motion_for(&mut self, text: &str, name: char) -> Option<Vec<Effect>> {
        let head = self.head;
        let before = self.operator.map_or(1, |(_, count)| count);
        let explicit = self.count.map(|count| count * before);
        let count = explicit.unwrap_or(before);
        let column = self.column(text);
        let (target, span, keep_column) = match name {
            'h' => (
                repeat(count, head, |at| left(text, at)),
                Span::Exclusive,
                false,
            ),
            'l' => (
                repeat(count, head, |at| right(text, at, self.operator.is_some())),
                Span::Exclusive,
                false,
            ),
            'j' | 'k' => {
                self.want_column = Some(column);
                (
                    vertical(text, head, count, name == 'j', column),
                    Span::Linewise,
                    true,
                )
            }
            '+' => {
                let line = vertical(text, head, count, true, 0);
                (first_non_blank(text, line), Span::Linewise, false)
            }
            '-' => {
                let line = vertical(text, head, count, false, 0);
                (first_non_blank(text, line), Span::Linewise, false)
            }
            'w' | 'W' => {
                let big = name == 'W';
                let mut at = head;
                for _ in 0..count {
                    at = word_forward(text, at, big);
                }
                // Why to the line's end under an operator: `dw` on the last
                // word of a line keeps the line break, as vim does.
                if self.operator.is_some() {
                    let end = line_end(text, head);
                    if at > end && line_start(text, head) != end {
                        at = end;
                    }
                    if matches!(self.operator, Some((Operator::Change, _)))
                        && !char_at(text, head).is_some_and(char::is_whitespace)
                    {
                        let mut end_at = head;
                        for _ in 0..count {
                            end_at = word_end(text, end_at, big);
                        }
                        return Some(self.move_to(text, end_at, Span::Inclusive, false));
                    }
                }
                (at, Span::Exclusive, false)
            }
            'e' | 'E' => (
                repeat(count, head, |at| word_end(text, at, name == 'E')),
                Span::Inclusive,
                false,
            ),
            'b' | 'B' => (
                repeat(count, head, |at| word_back(text, at, name == 'B')),
                Span::Exclusive,
                false,
            ),
            '0' => (line_start(text, head), Span::Exclusive, false),
            '^' => (first_non_blank(text, head), Span::Exclusive, false),
            '$' => {
                let line = vertical(text, head, count - 1, true, 0);
                let end = line_end(text, line);
                let target = if self.operator.is_some() || line_start(text, end) == end {
                    end
                } else {
                    prev_char(text, end)
                };
                self.want_column = Some(usize::MAX);
                self.count = None;
                // Why exclusive under an operator: the target is the line
                // break itself, which `d$` keeps.
                let span = if self.operator.is_some() {
                    Span::Exclusive
                } else {
                    Span::Inclusive
                };
                return Some(self.move_to(text, target, span, true));
            }
            'G' => {
                let line = explicit.map_or(line_count(text), |line| line.max(1)) - 1;
                (
                    first_non_blank(text, line_offset(text, line)),
                    Span::Linewise,
                    false,
                )
            }
            '}' => (
                repeat(count, head, |at| paragraph(text, at, true)),
                Span::Exclusive,
                false,
            ),
            '{' => (
                repeat(count, head, |at| paragraph(text, at, false)),
                Span::Exclusive,
                false,
            ),
            '%' => match matching_bracket(text, head) {
                Some(target) => (target, Span::Inclusive, false),
                None => return Some(self.cancel()),
            },
            'f' | 'F' | 't' | 'T' => {
                let find = match name {
                    'f' => Find::To,
                    'F' => Find::BackTo,
                    't' => Find::Till,
                    _ => Find::BackTill,
                };
                self.wait = Some(Wait::Find(find));
                return Some(Vec::new());
            }
            ';' | ',' => {
                let Some((find, character)) = self.last_find else {
                    return Some(self.cancel());
                };
                let find = if name == ',' { reverse(find) } else { find };
                return Some(self.find(text, find, character, true));
            }
            'n' | 'N' => {
                let Some((needle, forward)) = self.last_search.clone() else {
                    return Some(self.cancel());
                };
                let forward = forward == (name == 'n');
                return Some(match search(text, head, &needle, forward) {
                    Some(target) => {
                        self.count = None;
                        self.move_to(text, target, Span::Exclusive, false)
                    }
                    None => {
                        self.cancel();
                        vec![Effect::Status(format!("pattern not found: {needle}"))]
                    }
                });
            }
            'g' => {
                self.wait = Some(Wait::G);
                return Some(Vec::new());
            }
            _ => return None,
        };
        self.count = None;
        Some(self.move_to(text, target, span, keep_column))
    }

    fn cancel(&mut self) -> Vec<Effect> {
        self.count = None;
        self.operator = None;
        Vec::new()
    }

    /// Moves to `target`, or applies the pending operator over the span.
    fn move_to(&mut self, text: &str, target: usize, span: Span, keep_column: bool) -> Vec<Effect> {
        if !keep_column {
            self.want_column = None;
        }
        if let Some((operator, _)) = self.operator.take() {
            let range = span_range(text, self.head, target, span);
            return self.operate(text, operator, range, span == Span::Linewise);
        }
        self.head = target;
        match self.mode {
            Mode::Visual | Mode::VisualLine => self.selection(text),
            _ => vec![Effect::Cursor(normal_clamp(text, target))],
        }
    }

    fn column(&self, text: &str) -> usize {
        self.want_column
            .unwrap_or_else(|| text[line_start(text, self.head)..self.head].chars().count())
    }

    fn waited(&mut self, text: &str, wait: Wait, character: char) -> Vec<Effect> {
        match wait {
            Wait::Find(find) => {
                self.last_find = Some((find, character));
                self.find(text, find, character, false)
            }
            Wait::Replace => {
                let count = self.take_count();
                let start = self.head;
                let mut end = start;
                for _ in 0..count {
                    if end >= line_end(text, start) {
                        return Vec::new();
                    }
                    end = next_char(text, end);
                }
                let replaced = character.to_string().repeat(count);
                let last = start + replaced.len() - character.len_utf8();
                vec![
                    Effect::Edit {
                        range: start..end,
                        text: replaced,
                    },
                    Effect::Cursor(last),
                ]
            }
            Wait::Object(inner) => {
                let Some(range) = text_object(text, self.head, character, inner) else {
                    return self.cancel();
                };
                self.count = None;
                if let Some((operator, _)) = self.operator.take() {
                    return self.operate(text, operator, range, false);
                }
                if range.is_empty() {
                    return Vec::new();
                }
                self.mode = Mode::Visual;
                self.anchor = range.start;
                self.head = prev_char(text, range.end);
                self.selection(text)
            }
            Wait::G => match character {
                'g' => {
                    let line = self.count.take().map_or(1, |line| line.max(1)) - 1;
                    let target = first_non_blank(text, line_offset(text, line));
                    self.move_to(text, target, Span::Linewise, false)
                }
                'e' | 'E' => {
                    let count = self.take_count();
                    let target = repeat(count, self.head, |at| {
                        word_end_back(text, at, character == 'E')
                    });
                    self.move_to(text, target, Span::Inclusive, false)
                }
                'J' => {
                    let count = self.take_count().max(2) - 1;
                    self.join(text, count, false)
                }
                _ => self.cancel(),
            },
        }
    }

    fn find(&mut self, text: &str, find: Find, character: char, repeated: bool) -> Vec<Effect> {
        let before = self.operator.map_or(1, |(_, count)| count);
        let count = self.count.take().unwrap_or(1) * before;
        let start = line_start(text, self.head);
        let end = line_end(text, self.head);
        let line = &text[start..end];
        let at = self.head - start;
        let forward = matches!(find, Find::To | Find::Till);
        let mut found = None;
        let mut from = at;
        for round in 0..count {
            // Why one past a till's stop when repeating: `;` after `t,` would
            // find the same comma right ahead and never move.
            let skip = repeated && round == 0 && matches!(find, Find::Till | Find::BackTill);
            let hit = if forward {
                let mut begin = next_char(line, from);
                if skip {
                    begin = next_char(line, begin);
                }
                line.get(begin..)
                    .and_then(|rest| rest.find(character).map(|p| begin + p))
            } else {
                let mut finish = from;
                if skip {
                    finish = prev_char(line, finish);
                }
                line[..finish].rfind(character)
            };
            match hit {
                Some(hit) => {
                    from = hit;
                    found = Some(hit);
                }
                None => {
                    found = None;
                    break;
                }
            }
        }
        let Some(hit) = found else {
            return self.cancel();
        };
        let target = start
            + match find {
                Find::To | Find::BackTo => hit,
                Find::Till => prev_char(line, hit),
                Find::BackTill => next_char(line, hit),
            };
        let span = if forward {
            Span::Inclusive
        } else {
            Span::Exclusive
        };
        self.move_to(text, target, span, false)
    }

    fn enter_visual(&mut self, text: &str, mode: Mode) -> Vec<Effect> {
        self.count = None;
        self.mode = mode;
        self.anchor = self.head;
        self.selection(text)
    }

    /// The selection of visual mode, from the anchor to the head.
    fn selection(&self, text: &str) -> Vec<Effect> {
        let range = self.visual_range(text);
        vec![Effect::Select {
            range,
            head: self.head,
            reversed: self.head < self.anchor,
        }]
    }

    fn visual_range(&self, text: &str) -> Range<usize> {
        let (low, high) = if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        };
        if text.is_empty() {
            return low..low;
        }
        match self.mode {
            Mode::VisualLine => line_start(text, low)..line_end(text, high),
            _ => low..next_char(text, high).min(text.len()),
        }
    }

    fn visual_command(&mut self, text: &str, name: char) -> Vec<Effect> {
        let range = self.visual_range(text);
        let linewise = self.mode == Mode::VisualLine;
        let operator = match name {
            'd' | 'x' | 'X' | 'D' => Some(Operator::Delete),
            'c' | 's' | 'S' | 'C' => Some(Operator::Change),
            'y' | 'Y' => Some(Operator::Yank),
            '>' => Some(Operator::Indent),
            '<' => Some(Operator::Outdent),
            _ => None,
        };
        if let Some(operator) = operator {
            let linewise = linewise || matches!(name, 'X' | 'D' | 'S' | 'C' | 'Y');
            let range = if linewise {
                line_start(text, range.start)
                    ..line_end(text, prev_char(text, range.end).max(range.start))
            } else {
                range
            };
            let range = if linewise {
                with_line_break(text, range)
            } else {
                range
            };
            self.mode = Mode::Normal;
            return self.operate(text, operator, range, linewise);
        }
        match name {
            'v' | 'V' => {
                let mode = if name == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                if self.mode == mode {
                    self.mode = Mode::Normal;
                    return vec![Effect::Cursor(normal_clamp(text, self.head))];
                }
                self.mode = mode;
                self.selection(text)
            }
            'o' => {
                std::mem::swap(&mut self.anchor, &mut self.head);
                self.selection(text)
            }
            '~' | 'u' | 'U' => {
                let changed: String = text[range.clone()]
                    .chars()
                    .map(|character| match name {
                        'u' => character.to_lowercase().collect::<String>(),
                        'U' => character.to_uppercase().collect(),
                        _ => toggle_case(character),
                    })
                    .collect();
                self.mode = Mode::Normal;
                vec![
                    Effect::Edit {
                        range: range.clone(),
                        text: changed,
                    },
                    Effect::Cursor(range.start),
                ]
            }
            'p' | 'P' => {
                let register = self.register.clone();
                let replaced = text[range.clone()].to_owned();
                self.register = Register {
                    text: replaced,
                    linewise,
                };
                self.mode = Mode::Normal;
                let mut pasted = register.text;
                if register.linewise && !linewise {
                    pasted = format!("\n{pasted}");
                }
                vec![
                    Effect::Edit {
                        range: range.clone(),
                        text: pasted,
                    },
                    Effect::Cursor(range.start),
                ]
            }
            'J' => {
                let lines = text[range.clone()].matches('\n').count().max(1);
                self.mode = Mode::Normal;
                self.head = range.start;
                self.join(text, lines, true)
            }
            ':' => {
                self.command = Some(CommandLine {
                    prompt: ':',
                    text: String::new(),
                });
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn normal_command(&mut self, text: &str, name: char) -> Vec<Effect> {
        let head = self.head;
        let operator = match name {
            'd' => Some(Operator::Delete),
            'c' => Some(Operator::Change),
            'y' => Some(Operator::Yank),
            '>' => Some(Operator::Indent),
            '<' => Some(Operator::Outdent),
            _ => None,
        };
        if let Some(operator) = operator {
            let count = self.count.take().unwrap_or(1);
            match self.operator.take() {
                // `dd`, `cc`, `yy`, `>>`, `<<`: whole lines.
                Some((pending, before)) if pending == operator => {
                    let lines = before * count;
                    let last = vertical(text, head, lines - 1, true, 0);
                    let range = line_start(text, head)..line_end(text, last);
                    let range = if operator == Operator::Change {
                        range
                    } else {
                        with_line_break(text, range)
                    };
                    return self.operate(text, operator, range, true);
                }
                Some(_) => return self.cancel(),
                None => {
                    // Why kept apart: `2d3w` deletes six words, not 23.
                    self.operator = Some((operator, count));
                    return Vec::new();
                }
            }
        }
        if self.operator.is_some() {
            return self.cancel();
        }
        let count = self.take_count();
        match name {
            'i' => self.insert_at(head),
            'a' => {
                let at = if head < line_end(text, head) {
                    next_char(text, head)
                } else {
                    head
                };
                self.insert_at(at)
            }
            'I' => self.insert_at(first_non_blank(text, head)),
            'A' => self.insert_at(line_end(text, head)),
            'o' => {
                let end = line_end(text, head);
                let indent = indentation(text, head);
                self.mode = Mode::Insert;
                vec![
                    Effect::Edit {
                        range: end..end,
                        text: format!("\n{indent}"),
                    },
                    Effect::Cursor(end + 1 + indent.len()),
                ]
            }
            'O' => {
                let start = line_start(text, head);
                let indent = indentation(text, head);
                self.mode = Mode::Insert;
                vec![
                    Effect::Edit {
                        range: start..start,
                        text: format!("{indent}\n"),
                    },
                    Effect::Cursor(start + indent.len()),
                ]
            }
            'v' => self.enter_visual(text, Mode::Visual),
            'V' => self.enter_visual(text, Mode::VisualLine),
            'x' | 'X' => {
                let end = line_end(text, head);
                let start = line_start(text, head);
                let range = if name == 'x' {
                    if head >= end {
                        return Vec::new();
                    }
                    head..repeat(count, head, |at| next_char(text, at).min(end))
                } else {
                    if head <= start {
                        return Vec::new();
                    }
                    repeat(count, head, |at| prev_char(text, at).max(start))..head
                };
                self.operate(text, Operator::Delete, range, false)
            }
            's' => {
                let end = line_end(text, head);
                let stop = repeat(count, head, |at| next_char(text, at).min(end));
                self.operate(text, Operator::Change, head..stop, false)
            }
            'S' => {
                let last = vertical(text, head, count - 1, true, 0);
                let range = line_start(text, head)..line_end(text, last);
                self.operate(text, Operator::Change, range, true)
            }
            'D' | 'C' => {
                let last = vertical(text, head, count - 1, true, 0);
                let range = head..line_end(text, last);
                let operator = if name == 'D' {
                    Operator::Delete
                } else {
                    Operator::Change
                };
                self.operate(text, operator, range, false)
            }
            'Y' => {
                let last = vertical(text, head, count - 1, true, 0);
                let range = with_line_break(text, line_start(text, head)..line_end(text, last));
                self.operate(text, Operator::Yank, range, true)
            }
            'p' | 'P' => self.paste(text, name == 'p', count),
            'r' => {
                self.count = Some(count);
                self.wait = Some(Wait::Replace);
                Vec::new()
            }
            '~' => {
                let end = line_end(text, head);
                let stop = repeat(count, head, |at| next_char(text, at).min(end));
                if head >= stop {
                    return Vec::new();
                }
                let changed: String = text[head..stop].chars().map(toggle_case).collect();
                // Why from the edited text: a case change can change a
                // character's length (`İ` lowers to two characters).
                let mut after = text.to_owned();
                after.replace_range(head..stop, &changed);
                let caret = normal_clamp(&after, head + changed.len()).max(head);
                vec![
                    Effect::Edit {
                        range: head..stop,
                        text: changed,
                    },
                    Effect::Cursor(caret),
                ]
            }
            'J' => self.join(text, count, true),
            'u' => vec![Effect::Undo; count],
            ':' | '/' | '?' => {
                self.command = Some(CommandLine {
                    prompt: name,
                    text: String::new(),
                });
                Vec::new()
            }
            '*' | '#' => {
                let Some(word) = text_object(text, head, 'w', true)
                    .map(|range| text[range].to_owned())
                    .filter(|word| word.chars().any(|c| class(c) == 1))
                else {
                    return Vec::new();
                };
                let forward = name == '*';
                self.last_search = Some((word.clone(), forward));
                match search(text, head, &word, forward) {
                    Some(target) => self.move_to(text, target, Span::Exclusive, false),
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn insert_at(&mut self, at: usize) -> Vec<Effect> {
        self.mode = Mode::Insert;
        vec![Effect::Cursor(at)]
    }

    fn paste(&mut self, text: &str, after: bool, count: usize) -> Vec<Effect> {
        let register = self.register.clone();
        if register.text.is_empty() {
            return Vec::new();
        }
        let head = self.head;
        let pasted = register.text.repeat(count);
        if register.linewise {
            let pasted = if pasted.ends_with('\n') {
                pasted
            } else {
                format!("{pasted}\n")
            };
            let (at, inserted) = if after {
                let end = line_end(text, head);
                if end == text.len() {
                    (end, format!("\n{}", pasted.trim_end_matches('\n')))
                } else {
                    (end + 1, pasted)
                }
            } else {
                (line_start(text, head), pasted)
            };
            let line = if inserted.starts_with('\n') {
                at + 1
            } else {
                at
            };
            let indent_end = line
                + inserted
                    .trim_start_matches('\n')
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .map(char::len_utf8)
                    .sum::<usize>();
            return vec![
                Effect::Edit {
                    range: at..at,
                    text: inserted,
                },
                Effect::Cursor(indent_end),
            ];
        }
        let at = if after && head < line_end(text, head) {
            next_char(text, head)
        } else {
            head
        };
        let last = at + pasted.len() - pasted.chars().last().map_or(0, char::len_utf8);
        vec![
            Effect::Edit {
                range: at..at,
                text: pasted,
            },
            Effect::Cursor(last),
        ]
    }

    fn join(&mut self, text: &str, count: usize, spaced: bool) -> Vec<Effect> {
        let mut result = Vec::new();
        let mut working = text.to_owned();
        let mut at = self.head;
        for _ in 0..count.max(1) {
            let end = line_end(&working, at);
            if end >= working.len() {
                break;
            }
            let next_start = end + 1;
            let next_text_start = next_start
                + working[next_start..]
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .map(char::len_utf8)
                    .sum::<usize>();
            let trimmed_end = working[..end].trim_end_matches([' ', '\t']).len();
            let joins_empty = line_end(&working, next_start) == next_start;
            let glue = if !spaced
                || joins_empty
                || trimmed_end == line_start(&working, end)
                || working[next_text_start..].starts_with(')')
            {
                ""
            } else {
                " "
            };
            let range = if spaced {
                trimmed_end..next_text_start
            } else {
                end..next_start
            };
            result.push(Effect::Edit {
                range: range.clone(),
                text: glue.to_owned(),
            });
            working.replace_range(range.clone(), glue);
            at = range.start;
        }
        if result.is_empty() {
            return Vec::new();
        }
        result.push(Effect::Cursor(at));
        result
    }

    fn operate(
        &mut self,
        text: &str,
        operator: Operator,
        range: Range<usize>,
        linewise: bool,
    ) -> Vec<Effect> {
        self.count = None;
        let mut taken = text[range.clone()].to_owned();
        // Why normalised: the last line is taken with the break before it,
        // and a put wants whole lines ending in their break.
        if linewise {
            if let Some(rest) = taken.strip_prefix('\n').filter(|_| range.end == text.len()) {
                taken = format!("{rest}\n");
            } else if !taken.ends_with('\n') {
                taken.push('\n');
            }
        }
        match operator {
            Operator::Yank => {
                self.register = Register {
                    text: taken,
                    linewise,
                };
                let start = if linewise && text[range.clone()].starts_with('\n') {
                    range.start + 1
                } else {
                    range.start
                };
                // Why the caret stays for whole lines: `yy` copies without
                // moving, as in vim.
                let at = if linewise && self.head >= start {
                    self.head
                } else {
                    start
                };
                self.mode = Mode::Normal;
                vec![Effect::Cursor(at)]
            }
            Operator::Delete => {
                self.register = Register {
                    text: taken,
                    linewise,
                };
                self.mode = Mode::Normal;
                let mut after = text.to_owned();
                after.replace_range(range.clone(), "");
                let at = if linewise {
                    let at = range.start.min(after.len());
                    let at = if at == after.len() && at > 0 && !after.is_empty() {
                        line_start(&after, prev_char(&after, at))
                    } else {
                        at
                    };
                    first_non_blank(&after, at)
                } else {
                    normal_clamp(&after, range.start)
                };
                vec![
                    Effect::Edit {
                        range,
                        text: String::new(),
                    },
                    Effect::Cursor(at),
                ]
            }
            Operator::Change => {
                self.register = Register {
                    text: taken,
                    linewise,
                };
                self.mode = Mode::Insert;
                let (range, keep) = if linewise {
                    let indent = indentation(text, range.start);
                    (range, indent)
                } else {
                    (range, String::new())
                };
                let at = range.start + keep.len();
                vec![Effect::Edit { range, text: keep }, Effect::Cursor(at)]
            }
            Operator::Indent | Operator::Outdent => {
                self.mode = Mode::Normal;
                // Why past a leading break: the last line is taken with the
                // break before it, which belongs to the line above.
                let first = if linewise && text[range.clone()].starts_with('\n') {
                    range.start + 1
                } else {
                    range.start
                };
                let start = line_start(text, first);
                let end = line_end(text, prev_char(text, range.end).max(range.start));
                let block = &text[start..end];
                let changed = block
                    .split('\n')
                    .map(|line| {
                        if operator == Operator::Indent {
                            if line.is_empty() {
                                String::new()
                            } else {
                                format!("    {line}")
                            }
                        } else {
                            let strip = line.chars().take(4).take_while(|c| *c == ' ').count();
                            let strip = if strip == 0 && line.starts_with('\t') {
                                1
                            } else {
                                strip
                            };
                            line[strip..].to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut after = text.to_owned();
                after.replace_range(start..end, &changed);
                vec![
                    Effect::Edit {
                        range: start..end,
                        text: changed,
                    },
                    Effect::Cursor(first_non_blank(&after, start)),
                ]
            }
        }
    }

    fn command_key(&mut self, text: &str, cursor: usize, key: Key<'_>) -> Vec<Effect> {
        let Some(line) = self.command.as_mut() else {
            return Vec::new();
        };
        match key.name {
            "escape" => {
                self.command = None;
                Vec::new()
            }
            "backspace" => {
                if line.text.pop().is_none() {
                    self.command = None;
                }
                Vec::new()
            }
            "enter" => {
                let Some(line) = self.command.take() else {
                    return Vec::new();
                };
                self.run_line(text, cursor, line)
            }
            _ => {
                if let Some(typed) = key.typed.filter(|_| !key.ctrl && !key.alt) {
                    line.text.push_str(typed);
                }
                Vec::new()
            }
        }
    }

    fn run_line(&mut self, text: &str, cursor: usize, line: CommandLine) -> Vec<Effect> {
        let visual = matches!(self.mode, Mode::Visual | Mode::VisualLine);
        if visual {
            self.mode = Mode::Normal;
        }
        match line.prompt {
            '/' | '?' => {
                let forward = line.prompt == '/';
                let needle = if line.text.is_empty() {
                    match &self.last_search {
                        Some((needle, _)) => needle.clone(),
                        None => return Vec::new(),
                    }
                } else {
                    line.text
                };
                self.last_search = Some((needle.clone(), forward));
                self.head = cursor;
                match search(text, cursor, &needle, forward) {
                    Some(target) => self.move_to(text, target, Span::Exclusive, false),
                    None => vec![Effect::Status(format!("pattern not found: {needle}"))],
                }
            }
            _ => {
                let command = line.text.trim();
                if let Ok(number) = command.parse::<usize>() {
                    let target = first_non_blank(text, line_offset(text, number.max(1) - 1));
                    self.head = target;
                    return vec![Effect::Cursor(target)];
                }
                match command {
                    "w" | "write" => vec![Effect::Save],
                    "q" | "quit" | "q!" | "quit!" => vec![Effect::Close],
                    "wq" | "x" | "xit" | "wq!" => vec![Effect::Save, Effect::Close],
                    "" => Vec::new(),
                    other => vec![Effect::Status(format!("not an editor command: {other}"))],
                }
            }
        }
    }
}

fn typed_char(key: Key<'_>) -> Option<char> {
    if key.name == "space" {
        return Some(' ');
    }
    let typed = key.typed?;
    let mut chars = typed.chars();
    let character = chars.next()?;
    (chars.next().is_none() && !character.is_control()).then_some(character)
}

fn repeat(count: usize, from: usize, step: impl Fn(usize) -> usize) -> usize {
    (0..count).fold(from, |at, _| step(at))
}

fn reverse(find: Find) -> Find {
    match find {
        Find::To => Find::BackTo,
        Find::BackTo => Find::To,
        Find::Till => Find::BackTill,
        Find::BackTill => Find::Till,
    }
}

fn toggle_case(character: char) -> String {
    if character.is_lowercase() {
        character.to_uppercase().collect()
    } else {
        character.to_lowercase().collect()
    }
}

pub fn prev_char(text: &str, at: usize) -> usize {
    text[..at.min(text.len())]
        .char_indices()
        .next_back()
        .map_or(0, |(index, _)| index)
}

pub fn next_char(text: &str, at: usize) -> usize {
    text.get(at..)
        .and_then(|rest| rest.chars().next())
        .map_or(text.len(), |character| at + character.len_utf8())
}

fn char_at(text: &str, at: usize) -> Option<char> {
    text.get(at..).and_then(|rest| rest.chars().next())
}

/// `at` moved back onto a character boundary. Why: an offset can come from
/// an older text, such as the caret kept across a reload from disk.
pub fn floor_char(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

pub fn line_start(text: &str, at: usize) -> usize {
    text[..floor_char(text, at)]
        .rfind('\n')
        .map_or(0, |index| index + 1)
}

pub fn line_end(text: &str, at: usize) -> usize {
    let at = floor_char(text, at);
    text[at..].find('\n').map_or(text.len(), |index| at + index)
}

/// Normal mode keeps the caret on a character, never past a line's last.
pub fn normal_clamp(text: &str, at: usize) -> usize {
    let at = floor_char(text, at);
    let start = line_start(text, at);
    let end = line_end(text, at);
    if at >= end && end > start {
        prev_char(text, end)
    } else {
        at
    }
}

fn line_count(text: &str) -> usize {
    text.matches('\n').count() + 1
}

/// Where line `line` (from 0) starts, or the last line's start.
fn line_offset(text: &str, line: usize) -> usize {
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(index) => start += index + 1,
            None => break,
        }
    }
    start
}

fn first_non_blank(text: &str, at: usize) -> usize {
    let start = line_start(text, at);
    let end = line_end(text, at);
    let blank = text[start..end]
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(char::len_utf8)
        .sum::<usize>();
    normal_clamp(text, start + blank)
}

fn indentation(text: &str, at: usize) -> String {
    let start = line_start(text, at);
    text[start..line_end(text, at)]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn left(text: &str, at: usize) -> usize {
    if at > line_start(text, at) {
        prev_char(text, at)
    } else {
        at
    }
}

fn right(text: &str, at: usize, past_end: bool) -> usize {
    let end = line_end(text, at);
    let next = next_char(text, at).min(end);
    if past_end || next < end {
        next
    } else {
        at
    }
}

/// `lines` down (or up) at character column `column`.
fn vertical(text: &str, at: usize, lines: usize, down: bool, column: usize) -> usize {
    let mut start = line_start(text, at);
    for _ in 0..lines {
        if down {
            let end = line_end(text, start);
            if end >= text.len() {
                break;
            }
            start = end + 1;
        } else {
            if start == 0 {
                break;
            }
            start = line_start(text, start - 1);
        }
    }
    let end = line_end(text, start);
    let offset = text[start..end]
        .char_indices()
        .nth(column)
        .map_or(end, |(index, _)| start + index);
    normal_clamp(text, offset)
}

/// 0 for blanks, 1 for word characters, 2 for punctuation.
fn class(character: char) -> u8 {
    if character.is_whitespace() {
        0
    } else if character.is_alphanumeric() || character == '_' {
        1
    } else {
        2
    }
}

fn class_of(character: char, big: bool) -> u8 {
    let class = class(character);
    if big && class != 0 {
        1
    } else {
        class
    }
}

fn word_forward(text: &str, at: usize, big: bool) -> usize {
    let Some(first) = char_at(text, at) else {
        return at;
    };
    let mut position = at;
    let start_class = class_of(first, big);
    if start_class != 0 {
        while let Some(character) = char_at(text, position) {
            if class_of(character, big) != start_class {
                break;
            }
            position = next_char(text, position);
        }
    }
    while let Some(character) = char_at(text, position) {
        if !character.is_whitespace() {
            break;
        }
        // Why an empty line stops: vim counts it as a word.
        if character == '\n' && char_at(text, position + 1) == Some('\n') && position + 1 > at {
            return position + 1;
        }
        position = next_char(text, position);
    }
    position.min(text.len())
}

fn word_end(text: &str, at: usize, big: bool) -> usize {
    let mut position = next_char(text, at);
    while char_at(text, position).is_some_and(char::is_whitespace) {
        position = next_char(text, position);
    }
    let Some(character) = char_at(text, position) else {
        return normal_clamp(text, at);
    };
    let word = class_of(character, big);
    loop {
        let next = next_char(text, position);
        match char_at(text, next) {
            Some(following) if class_of(following, big) == word => position = next,
            _ => return position,
        }
    }
}

fn word_back(text: &str, at: usize, big: bool) -> usize {
    if at == 0 {
        return 0;
    }
    let mut position = prev_char(text, at);
    while position > 0 && char_at(text, position).is_some_and(char::is_whitespace) {
        if char_at(text, position) == Some('\n')
            && char_at(text, prev_char(text, position)) == Some('\n')
        {
            return position;
        }
        position = prev_char(text, position);
    }
    let Some(character) = char_at(text, position) else {
        return 0;
    };
    let word = class_of(character, big);
    while position > 0 {
        let previous = prev_char(text, position);
        match char_at(text, previous) {
            Some(before) if class_of(before, big) == word => position = previous,
            _ => break,
        }
    }
    position
}

fn word_end_back(text: &str, at: usize, big: bool) -> usize {
    let Some(character) = char_at(text, at) else {
        return at;
    };
    let mut position = at;
    let here = class_of(character, big);
    while position > 0
        && char_at(text, position).is_some_and(|c| class_of(c, big) == here && here != 0)
    {
        position = prev_char(text, position);
    }
    while position > 0 && char_at(text, position).is_some_and(char::is_whitespace) {
        position = prev_char(text, position);
    }
    position
}

fn paragraph(text: &str, at: usize, forward: bool) -> usize {
    let blank = |line_start: usize| line_end(text, line_start) == line_start;
    let mut start = line_start(text, at);
    if forward {
        let mut seen_text = !blank(start);
        loop {
            let end = line_end(text, start);
            if end >= text.len() {
                return normal_clamp(text, text.len());
            }
            start = end + 1;
            if blank(start) && seen_text {
                return start;
            }
            seen_text |= !blank(start);
        }
    } else {
        let mut seen_text = !blank(start) && start < at;
        loop {
            if start == 0 {
                return 0;
            }
            start = line_start(text, start - 1);
            if blank(start) && seen_text {
                return start;
            }
            seen_text |= !blank(start);
        }
    }
}

fn matching_bracket(text: &str, at: usize) -> Option<usize> {
    let end = line_end(text, at);
    let (offset, open) = text[at..end]
        .char_indices()
        .find(|(_, c)| "()[]{}".contains(*c))?;
    let at = at + offset;
    let (open_char, close_char, forward) = match open {
        '(' => ('(', ')', true),
        '[' => ('[', ']', true),
        '{' => ('{', '}', true),
        ')' => ('(', ')', false),
        ']' => ('[', ']', false),
        _ => ('{', '}', false),
    };
    let mut depth = 0i32;
    if forward {
        for (index, character) in text[at..].char_indices() {
            if character == open_char {
                depth += 1;
            } else if character == close_char {
                depth -= 1;
                if depth == 0 {
                    return Some(at + index);
                }
            }
        }
    } else {
        for (index, character) in text[..=at].char_indices().rev() {
            if character == close_char {
                depth += 1;
            } else if character == open_char {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
        }
    }
    None
}

fn search(text: &str, at: usize, needle: &str, forward: bool) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    if forward {
        let from = next_char(text, at);
        text.get(from..)
            .and_then(|rest| rest.find(needle).map(|index| from + index))
            .or_else(|| text.find(needle))
    } else {
        text[..at].rfind(needle).or_else(|| text.rfind(needle))
    }
}

/// The span `[low, high]` of a motion from `head` to `target`.
fn span_range(text: &str, head: usize, target: usize, span: Span) -> Range<usize> {
    let (low, high) = if head <= target {
        (head, target)
    } else {
        (target, head)
    };
    match span {
        Span::Exclusive => low..high,
        Span::Inclusive => low..next_char(text, high).min(text.len()),
        Span::Linewise => with_line_break(text, line_start(text, low)..line_end(text, high)),
    }
}

/// Whole lines with the break that ends them, or the one before the last.
fn with_line_break(text: &str, range: Range<usize>) -> Range<usize> {
    if range.end < text.len() {
        range.start..range.end + 1
    } else if range.start > 0 {
        range.start - 1..range.end
    } else {
        range
    }
}

fn text_object(text: &str, at: usize, kind: char, inner: bool) -> Option<Range<usize>> {
    match kind {
        'w' | 'W' => {
            let big = kind == 'W';
            let start = line_start(text, at);
            let end = line_end(text, at);
            let here = class_of(char_at(text, at)?, big);
            let mut low = at;
            while low > start {
                let previous = prev_char(text, low);
                if char_at(text, previous).is_some_and(|c| class_of(c, big) == here) {
                    low = previous;
                } else {
                    break;
                }
            }
            let mut high = at;
            while high < end && char_at(text, high).is_some_and(|c| class_of(c, big) == here) {
                high = next_char(text, high);
            }
            if !inner {
                let blank_end = text[high..end]
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .map(char::len_utf8)
                    .sum::<usize>();
                if blank_end > 0 {
                    high += blank_end;
                } else {
                    while low > start
                        && char_at(text, prev_char(text, low))
                            .is_some_and(|c| c == ' ' || c == '\t')
                    {
                        low = prev_char(text, low);
                    }
                }
            }
            Some(low..high)
        }
        '"' | '\'' | '`' => {
            let start = line_start(text, at);
            let end = line_end(text, at);
            let line = &text[start..end];
            let quotes = line
                .char_indices()
                .filter(|(_, c)| *c == kind)
                .map(|(index, _)| start + index)
                .collect::<Vec<_>>();
            let pair = quotes
                .chunks(2)
                .filter(|pair| pair.len() == 2)
                .find(|pair| pair[0] <= at && at <= pair[1])
                .or_else(|| {
                    quotes
                        .chunks(2)
                        .filter(|pair| pair.len() == 2)
                        .find(|pair| pair[0] > at)
                })?;
            if inner {
                Some(pair[0] + 1..pair[1])
            } else {
                Some(pair[0]..pair[1] + 1)
            }
        }
        '(' | ')' | 'b' | '[' | ']' | '{' | '}' | 'B' | '<' | '>' => {
            let (open, close) = match kind {
                '(' | ')' | 'b' => ('(', ')'),
                '[' | ']' => ('[', ']'),
                '<' | '>' => ('<', '>'),
                _ => ('{', '}'),
            };
            let mut depth = 0i32;
            let mut low = None;
            let upto = next_char(text, at).min(text.len());
            for (index, character) in text[..upto].char_indices().rev() {
                if character == close && index != at {
                    depth += 1;
                } else if character == open {
                    if depth == 0 {
                        low = Some(index);
                        break;
                    }
                    depth -= 1;
                }
            }
            let low = low?;
            let mut depth = 0i32;
            let mut high = None;
            for (index, character) in text[low..].char_indices() {
                if character == open {
                    depth += 1;
                } else if character == close {
                    depth -= 1;
                    if depth == 0 {
                        high = Some(low + index);
                        break;
                    }
                }
            }
            let high = high?;
            if inner {
                Some(low + 1..high)
            } else {
                Some(low..high + 1)
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `keys` from `cursor` (the `|` in `text`) and returns the text
    /// with `|` at the caret, and the mode. Keys: one character each, or
    /// `<esc>`, `<cr>`, `<bs>`, `<c-r>`, `<c-v>`, `<c-d>`.
    fn run(text: &str, keys: &str) -> (String, Mode) {
        let mut vim = Vim::default();
        run_with(&mut vim, text, keys)
    }

    fn run_with(vim: &mut Vim, text: &str, keys: &str) -> (String, Mode) {
        let mut cursor = text.find('|').expect("a caret");
        let mut buffer = text.replacen('|', "", 1);
        let mut history: Vec<(String, usize)> = Vec::new();
        let mut future: Vec<(String, usize)> = Vec::new();
        let mut rest = keys;
        while !rest.is_empty() {
            let (name, typed, ctrl, len): (String, Option<String>, bool, usize) =
                if let Some(end) = rest.strip_prefix('<').and_then(|tail| tail.find('>')) {
                    let token = &rest[1..end + 1];
                    let len = end + 2;
                    match token {
                        "esc" => ("escape".into(), None, false, len),
                        "cr" => ("enter".into(), None, false, len),
                        "bs" => ("backspace".into(), None, false, len),
                        other => match other.strip_prefix("c-") {
                            Some(letter) => (letter.into(), None, true, len),
                            None => panic!("unknown key {other}"),
                        },
                    }
                } else {
                    let character = rest.chars().next().unwrap();
                    (
                        character.to_lowercase().to_string(),
                        Some(character.to_string()),
                        false,
                        character.len_utf8(),
                    )
                };
            rest = &rest[len..];
            let key = Key {
                name: &name,
                typed: typed.as_deref(),
                ctrl,
                ..Key::default()
            };
            match vim.key(&buffer, cursor, key) {
                Outcome::Pass => {
                    // Insert mode: the editor types the key.
                    let typed = typed.expect("typed text");
                    history.push((buffer.clone(), cursor));
                    buffer.insert_str(cursor, &typed);
                    cursor += typed.len();
                }
                Outcome::Handled(effects) => {
                    for effect in effects {
                        match effect {
                            Effect::Edit { range, text } => {
                                history.push((buffer.clone(), cursor));
                                future.clear();
                                buffer.replace_range(range.clone(), &text);
                                cursor = range.start + text.len();
                            }
                            Effect::Cursor(at) => cursor = at,
                            Effect::Select { head, .. } => cursor = head,
                            Effect::Undo => {
                                if let Some((text, at)) = history.pop() {
                                    future.push((buffer.clone(), cursor));
                                    buffer = text;
                                    cursor = at;
                                }
                            }
                            Effect::Redo => {
                                if let Some((text, at)) = future.pop() {
                                    history.push((buffer.clone(), cursor));
                                    buffer = text;
                                    cursor = at;
                                }
                            }
                            Effect::Save | Effect::Close | Effect::Status(_) => {}
                        }
                    }
                }
            }
        }
        let mut shown = buffer;
        shown.insert(cursor, '|');
        (shown, vim.mode())
    }

    fn check(text: &str, keys: &str, expected: &str) {
        assert_eq!(run(text, keys).0, expected, "{keys:?} on {text:?}");
    }

    #[test]
    fn motions_move_by_characters_words_lines_and_finds() {
        check("|hello world", "w", "hello |world");
        check("|hello world", "e", "hell|o world");
        check("hello |world", "b", "|hello world");
        check("|foo.bar baz", "W", "foo.bar |baz");
        check("|foo.bar baz", "w", "foo|.bar baz");
        check("ab|c", "$", "ab|c");
        check("  |ab", "0", "|  ab");
        check("|  ab", "^", "  |ab");
        check("|abc\ndef", "jl", "abc\nd|ef");
        check("abc|d\nx\nefgh", "jj", "abcd\nx\nefg|h");
        check("|a\nb\nc", "G", "a\nb\n|c");
        check("a\nb\n|c", "gg", "|a\nb\nc");
        check("|a\nb\nc", "2G", "a\n|b\nc");
        check("|a(b)c", "fb", "a(|b)c");
        check("|a(b)c", "t)", "a(|b)c");
        check("|a,b,c", "f,;", "a,b|,c");
        check("|a,b,c", "t,;", "a,|b,c");
        check("|f(x)", "%", "f(x|)");
        check("|one\n\ntwo", "}", "one\n|\ntwo");
        check("|ab ab ab", "/ab<cr>", "ab |ab ab");
        check("|ab ab ab", "/ab<cr>n", "ab ab |ab");
        check("|ab ab ab", "*", "ab |ab ab");
        check("|abcdef", "3l", "abc|def");
        check("|ab", "10l", "a|b");
    }

    #[test]
    fn wide_characters_move_one_character_at_a_time() {
        check("|日本語です", "l", "日|本語です");
        check("日本|語です", "x", "日本|です");
        check("|日本語 テスト", "w", "日本語 |テスト");
        check("あい|う\nかきくけ", "j", "あいう\nかき|くけ");
        check("|あいう", "$", "あい|う");
    }

    #[test]
    fn operators_take_motions_counts_and_whole_lines() {
        check("|one two three", "dw", "|two three");
        check("|one two three", "2dw", "|three");
        check("|one two three", "d2w", "|three");
        check("one |two\nthree", "dw", "one| \nthree");
        check("|one two", "de", "| two");
        check("one |two", "d$", "one| ");
        check("one |two", "D", "one| ");
        check("a\n|b\nc", "dd", "a\n|c");
        check("a\nb\n|c", "dd", "a\n|b");
        check("|a\nb\nc", "2dd", "|c");
        check("|a\nb\nc", "dj", "|c");
        check("a(|b c)d", "di(", "a(|)d");
        check("a(|b c)d", "da(", "a|d");
        check("say \"|hi there\"", "di\"", "say \"|\"");
        check("|one two", "diw", "| two");
        check("|one two", "daw", "|two");
        check("|abc", "x", "|bc");
        check("|abc", "2x", "|c");
        check("ab|c", "X", "a|c");
        check("|abc", "~", "A|bc");
        check("|abc", "rx", "|xbc");
    }

    #[test]
    fn change_enters_insert_mode_and_escape_leaves_it() {
        assert_eq!(
            run("|one two", "cwuno<esc>"),
            ("un|o two".into(), Mode::Normal)
        );
        assert_eq!(run("|one two", "ciwx"), ("x| two".into(), Mode::Insert));
        assert_eq!(
            run("  |one\ntwo", "ccx"),
            ("  x|\ntwo".into(), Mode::Insert)
        );
        assert_eq!(run("one |two", "Cx<esc>"), ("one |x".into(), Mode::Normal));
        assert_eq!(run("|ab", "ix<esc>"), ("|xab".into(), Mode::Normal));
        assert_eq!(run("|ab", "ax<esc>"), ("a|xb".into(), Mode::Normal));
        assert_eq!(run("|ab", "Ax<esc>"), ("ab|x".into(), Mode::Normal));
        assert_eq!(run("  a|b", "Ix<esc>"), ("  |xab".into(), Mode::Normal));
        assert_eq!(run("  |a\nb", "ox"), ("  a\n  x|\nb".into(), Mode::Insert));
        assert_eq!(run("a\n|b", "Ox"), ("a\nx|\nb".into(), Mode::Insert));
        assert_eq!(run("|ab", "sx"), ("x|b".into(), Mode::Insert));
    }

    #[test]
    fn yank_and_put_keep_characters_or_whole_lines() {
        check("|one two", "ywP", "one| one two");
        check("|one two", "yeP", "on|eone two");
        check("|ab", "yyp", "ab\n|ab");
        check("|ab\ncd", "yyjp", "ab\ncd\n|ab");
        check("ab\n|cd", "yyP", "ab\n|cd\ncd");
        check("|abc", "xp", "b|ac");
        check("a\n|b\nc", "ddp", "a\nc\n|b");
    }

    #[test]
    fn visual_mode_selects_and_operates() {
        check("|abcdef", "vlld", "|def");
        check("|abcdef", "vllyP", "ab|cabcdef");
        check("a\n|b\nc\nd", "Vjd", "a\n|d");
        check("|ab cd", "viwd", "| cd");
        check("|ab cd", "vlU<esc>", "|AB cd");
        check("|abc", "v<esc>", "|abc");
        check("|ab cd", "vlcx", "x| cd");
        assert_eq!(run("|ab", "vl").1, Mode::Visual);
        assert_eq!(run("|ab", "V").1, Mode::VisualLine);
    }

    #[test]
    fn undo_redo_join_and_indent() {
        check("|abc", "xu", "|abc");
        check("|abc", "xu<c-r>", "|bc");
        check("|a\n  b", "J", "a| b");
        check("|a\nb\nc", "3J", "a b| c");
        check("|a\nb", ">>", "    |a\nb");
        check("    |a", "<<", "|a");
    }

    #[test]
    fn the_command_line_saves_closes_and_jumps() {
        let mut vim = Vim::default();
        let key = |name: &'static str, typed: Option<&'static str>| Key {
            name,
            typed,
            ..Key::default()
        };
        assert_eq!(
            vim.key("a", 0, key(";", Some(":"))),
            Outcome::Handled(vec![])
        );
        assert_eq!(vim.status(), ":");
        vim.key("a", 0, key("w", Some("w")));
        vim.key("a", 0, key("q", Some("q")));
        assert_eq!(vim.status(), ":wq");
        assert_eq!(
            vim.key("a", 0, key("enter", None)),
            Outcome::Handled(vec![Effect::Save, Effect::Close])
        );
        assert_eq!(vim.status(), "-- NORMAL --");
        check("|a\nb\nc", ":3<cr>", "a\nb\n|c");
        check("|a", ":nope<cr>", "|a");
    }

    #[test]
    fn review_cases_keep_offsets_on_characters_and_counts_multiplied() {
        check("|日", "Vd", "|");
        check("|日", ">>", "    |日");
        check("a\n|b", ">>", "a\n    |b");
        check("|one\ntwo", "d$", "|\ntwo");
        assert_eq!(run("|one\ntwo", "c$x"), ("x|\ntwo".into(), Mode::Insert));
        check("|a b c d e f g h", "2d3w", "|g h");
        check("|a\nb\nc\nd\ne\nf\ng", "2d3d", "|g");
        check("|İx", "~", "i\u{307}|x");
        assert_eq!(
            normal_clamp("日本", 1),
            0,
            "a stale offset falls back to its character"
        );
    }

    #[test]
    fn counts_before_an_operator_reach_finds_and_a_stale_selection_survives_a_reload() {
        check("|a,b,c", "2df,", "|c");
        check("|a,b,c", "d2f,", "|c");
        let mut vim = Vim::default();
        run_with(&mut vim, "|abcdef", "vlllll");
        assert_eq!(vim.mode(), Mode::Visual);
        // The disk replaced the text under the selection.
        let (shown, _) = run_with(&mut vim, "|a", "h");
        assert_eq!(shown, "|a");
    }

    #[test]
    fn chords_the_window_binds_and_insert_typing_pass_to_the_editor() {
        let mut vim = Vim::default();
        let save = Key {
            name: "s",
            ctrl: true,
            ..Key::default()
        };
        assert_eq!(vim.key("a", 0, save), Outcome::Pass);
        let shift_palette = Key {
            name: "p",
            ctrl: true,
            ..Key::default()
        };
        assert_eq!(vim.key("a", 0, shift_palette), Outcome::Pass);
        let unbound = Key {
            name: "q",
            typed: Some("Q"),
            ..Key::default()
        };
        assert_eq!(
            vim.key("a", 0, unbound),
            Outcome::Handled(vec![]),
            "an unbound letter in normal mode types nothing"
        );
    }
}
