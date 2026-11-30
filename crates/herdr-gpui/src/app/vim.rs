//! Vim's keys in the shown document: turns window keys into the state
//! machine's keys and its effects into editor changes.

use super::*;
use crate::vim::{Effect, Key, Mode, Outcome};

impl HerdrApp {
    /// The shown document's editor while vim's keys apply to it.
    fn vim_editor(&self, window: &Window, cx: &App) -> Option<(String, Entity<EditorState>)> {
        if !self.settings.vim_mode {
            return None;
        }
        let MainTab::Document(path) = self.model.main_tab() else {
            return None;
        };
        let editor = self.editors.get(&path)?.clone();
        editor
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
            .then_some((path, editor))
    }

    /// Runs before key bindings, so vim's normal mode sees keys the editor
    /// would otherwise take: escape, enter, backspace and the arrows.
    pub(super) fn vim_keystroke(
        &mut self,
        event: &gpui::KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.is_modifier_key() {
            return;
        }
        let Some((path, editor)) = self.vim_editor(window, cx) else {
            return;
        };
        if self.vim_path.as_deref() != Some(path.as_str()) {
            self.vim.reset();
            self.vim_path = Some(path.clone());
            self.sync_vim_readonly(cx);
        }
        let (text, cursor) = {
            let state = editor.read(cx);
            (state.value().to_string(), state.cursor())
        };
        let key = Key {
            name: &keystroke.key,
            typed: keystroke.key_char.as_deref(),
            ctrl: keystroke.modifiers.control,
            alt: keystroke.modifiers.alt,
            platform: keystroke.modifiers.platform,
        };
        let before = self.vim.mode();
        let Outcome::Handled(effects) = self.vim.key(&text, cursor, key) else {
            return;
        };
        cx.stop_propagation();
        let mut edited = false;
        // Why `:wq` waits: the save is a request, and closing a document
        // before its answer would discard the text if the save failed.
        let write_quit = effects.contains(&Effect::Save) && effects.contains(&Effect::Close);
        if write_quit {
            self.model.close_after_save(&path);
        }
        for effect in effects {
            match effect {
                Effect::Edit { range, text } => {
                    editor.update(cx, |state, cx| {
                        state.set_selected_range(range, cx);
                        state.replace(text, window, cx);
                    });
                    edited = true;
                }
                Effect::Cursor(at) => {
                    editor.update(cx, |state, cx| state.set_selected_range(at..at, cx));
                }
                Effect::Select {
                    range, reversed, ..
                } => editor.update(cx, |state, cx| {
                    state.set_selected_range_with_direction(range, reversed, cx)
                }),
                Effect::Undo => window.dispatch_action(Box::new(gpui_component::input::Undo), cx),
                Effect::Redo => window.dispatch_action(Box::new(gpui_component::input::Redo), cx),
                Effect::Save => self.save(&SaveFile, window, cx),
                Effect::Close if write_quit => {}
                Effect::Close => self.close_tab(&CloseTab, window, cx),
                Effect::Status(status) => self.model.status = status,
            }
        }
        if edited {
            let value = editor.read(cx).value().to_string();
            if let Some(document) = self.model.document_mut(&path) {
                document.text = value;
            }
        }
        if before != self.vim.mode() {
            self.sync_vim_readonly(cx);
        }
        cx.notify();
    }

    /// Keeps typing out of the text outside insert mode. Why read-only as
    /// well as taking the keys: an input method commits its text without a
    /// key the window could take.
    pub(super) fn sync_vim_readonly(&self, cx: &mut Context<Self>) {
        let shown = match self.model.main_tab() {
            MainTab::Document(path) => Some(path),
            _ => None,
        };
        for (path, editor) in &self.editors {
            let readonly = self.settings.vim_mode
                && (shown.as_deref() != Some(path.as_str()) || self.vim.mode() != Mode::Insert);
            editor.update(cx, |state, cx| state.set_readonly(readonly, cx));
        }
    }

    pub(super) fn set_vim_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.vim_mode = on;
        self.save_settings();
        self.vim.reset();
        self.sync_vim_readonly(cx);
        cx.notify();
    }

    /// The mode for the status bar while a document takes vim's keys.
    pub(super) fn vim_status(&self) -> Option<String> {
        (self.settings.vim_mode && matches!(self.model.main_tab(), MainTab::Document(_)))
            .then(|| self.vim.status())
    }
}
