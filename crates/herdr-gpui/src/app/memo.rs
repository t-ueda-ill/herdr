//! The clipboard memo: one temporary text to paste into, edit and copy back.
//! It lives in this window only, never on a server or on disk.

use super::*;

impl HerdrApp {
    /// The memo's editor. Why soft wrap, unlike a document: the memo has no
    /// line numbers to keep, and pasted text is read whole.
    pub(super) fn new_memo_editor(window: &mut Window, cx: &mut App) -> Entity<EditorState> {
        cx.new(|cx| EditorState::new(window, cx).soft_wrap(true))
    }

    pub(super) fn open_memo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model.open_memo();
        self.memo_editor
            .update(cx, |editor, cx| editor.focus(window, cx));
        cx.notify();
    }

    pub(super) fn copy_memo(&mut self, cx: &mut Context<Self>) {
        let text = self.memo_editor.read(cx).value().to_string();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.model.status = "memo copied".into();
        cx.notify();
    }

    fn paste_into_memo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        // Why replace, not insert: a selection gives way, as Ctrl+V does.
        self.memo_editor.update(cx, |editor, cx| {
            editor.replace(text, window, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    fn clear_memo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Why replace_all, not set_value: a clear by mistake can be undone.
        self.memo_editor.update(cx, |editor, cx| {
            editor.replace_all("", window, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn render_memo(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .cursor_pointer()
                .text_color(rgb(color::accent()))
                .child(label)
        };
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(rgb(color::muted()))
            .border_b_1()
            .border_color(rgb(color::border()))
            .child(div().flex_1().child("memo"))
            .child(
                button("memo-paste", "paste")
                    .on_click(cx.listener(|this, _, window, cx| this.paste_into_memo(window, cx))),
            )
            .child(button("memo-copy", "copy · Ctrl+S").on_click(cx.listener(
                |this, _, window, cx| {
                    this.copy_memo(cx);
                    // Why: the click took the focus from the editor.
                    this.memo_editor
                        .update(cx, |editor, cx| editor.focus(window, cx));
                },
            )))
            .child(
                button("memo-clear", "clear")
                    .on_click(cx.listener(|this, _, window, cx| this.clear_memo(window, cx))),
            );
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(color::panel()))
            .child(header)
            .child(
                div()
                    .flex_1()
                    .key_context("Memo")
                    .on_action(cx.listener(|this, _: &CopyMemo, _, cx| this.copy_memo(cx)))
                    .child(Editor::new(&self.memo_editor).h_full().bordered(false)),
            )
            .into_any_element()
    }
}
