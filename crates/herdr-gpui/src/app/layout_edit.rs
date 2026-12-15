//! Editing the shown layout in the window: each part gets a header to drag
//! it by and a × to take it out, every part takes a drop on its four edges
//! and its middle, and a bar adds views, undoes and ends the edit. The tree
//! edit and the file it writes are herdr's, shared with the terminal.

use gpui::{relative, rgba};
use herdr::screen_layout::edit::{self, Edit, EditFile, Side};
use herdr::screen_layout::model::{Client, ViewRef};

use super::*;

/// The layout under edit, by its name, and its file.
pub(super) struct LayoutEditing {
    pub name: String,
    pub file: EditFile,
    /// Whether the bar shows the views to add.
    pub adding: bool,
}

/// A part of the layout held by its header.
#[derive(Clone)]
pub(super) struct DraggedPart {
    path: Vec<usize>,
    label: String,
}

/// A view held from the bar's list, to add where it drops.
#[derive(Clone)]
pub(super) struct DraggedView {
    view: String,
}

fn chip(label: String) -> gpui::Div {
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .bg(rgb(color::selected()))
        .text_color(rgb(color::text()))
        .child(label)
}

impl Render for DraggedPart {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        chip(format!("⠿ {}", self.label))
    }
}

impl Render for DraggedView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        chip(format!("+ {}", self.view))
    }
}

/// The name a part's header shows.
fn label(view: &ViewRef) -> String {
    match view {
        ViewRef::Builtin(view) => view.name().replace('_', " "),
        ViewRef::Plugin { .. } => view.name(),
    }
}

impl HerdrApp {
    /// Starts editing the shown layout. A built-in or plugin layout is
    /// copied to the layouts folder first: only the user's files change.
    pub(super) fn begin_layout_edit(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = crate::layouts::store::dir() else {
            self.model.status = "no folder for layouts on this desktop".into();
            return;
        };
        if !self.layouts.store.is_file(&self.layouts.shown_name) {
            self.copy_layout(cx);
        }
        let name = self.layouts.shown_name.clone();
        if !self.layouts.store.is_file(&name) {
            return;
        }
        match EditFile::open(dir.join(format!("{name}.toml"))) {
            Ok(file) => {
                self.layouts.overlays_open.clear();
                self.layouts.store.reread(&name);
                self.layouts.editing = Some(LayoutEditing {
                    name,
                    file,
                    adding: false,
                });
                // Why read the file again: the edit's paths are its places,
                // so the layout drawn must be the one just read.
                self.scan_layouts(cx);
            }
            Err(error) => self.model.status = format!("layout not edited: {error}"),
        }
        cx.notify();
    }

    fn end_layout_edit(&mut self, cx: &mut Context<Self>) {
        self.layouts.editing = None;
        cx.notify();
    }

    /// Makes `change` to the file and draws the result, or says why not.
    fn change_layout(&mut self, change: &Edit, cx: &mut Context<Self>) {
        self.edit_layout_file(cx, |file| file.change(change));
    }

    fn undo_layout_change(&mut self, cx: &mut Context<Self>) {
        self.edit_layout_file(cx, EditFile::undo);
    }

    fn edit_layout_file(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut EditFile) -> Result<(), String>,
    ) {
        let Some(editing) = self.layouts.editing.as_mut() else {
            return;
        };
        let name = editing.name.clone();
        let done = run(&mut editing.file);
        self.layouts.store.reread(&name);
        match done {
            Ok(()) => self.scan_layouts(cx),
            Err(error) => {
                self.model.status = format!("layout not changed: {error}");
                // Why read again: a refusal can mean the file changed, and
                // the next drop must be made on the layout it holds now.
                self.scan_layouts(cx);
            }
        }
        cx.notify();
    }

    /// Ends the edit when the shown layout is no longer the edited one.
    pub(super) fn keep_layout_edit_on_shown(&mut self) {
        if self
            .layouts
            .editing
            .as_ref()
            .is_some_and(|editing| editing.name != self.layouts.shown_name)
        {
            self.layouts.editing = None;
        }
    }

    /// The part at `path` with its header and its drop zones over it.
    pub(super) fn render_edited_slot(
        &self,
        view_el: AnyElement,
        view: &ViewRef,
        path: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let droppable = |side: Side, el: gpui::Div| {
            let (moved_to, added_to) = (path.to_vec(), path.to_vec());
            el.drag_over::<DraggedPart>(|style, _, _, _| {
                style.bg(rgba(color::accent() << 8 | 0x55))
            })
            .drag_over::<DraggedView>(|style, _, _, _| style.bg(rgba(color::accent() << 8 | 0x55)))
            .on_drop(cx.listener(move |this, held: &DraggedPart, _, cx| {
                if held.path != moved_to {
                    let change = Edit::Move {
                        from: held.path.clone(),
                        to: moved_to.clone(),
                        side,
                    };
                    this.change_layout(&change, cx);
                }
            }))
            .on_drop(cx.listener(move |this, held: &DraggedView, _, cx| {
                let change = Edit::Add {
                    view: held.view.clone(),
                    to: added_to.clone(),
                    side,
                };
                this.change_layout(&change, cx);
            }))
        };
        let zone = |side: Side, place: fn(gpui::Div) -> gpui::Div| {
            droppable(side, place(div().absolute()))
        };
        let name = label(view);
        let dragged = DraggedPart {
            path: path.to_vec(),
            label: name.clone(),
        };
        let removed = path.to_vec();
        // Why the header takes drops, as the top edge: it lies over the zones,
        // and in a thin part such as the title bar it is most of the part.
        let header = droppable(Side::Top, div())
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(22.))
            .flex()
            .items_center()
            .px_2()
            .gap_2()
            .text_sm()
            .bg(rgb(color::accent()))
            .text_color(rgb(color::bg()))
            .child(
                div()
                    .id(SharedString::from(format!("layout-edit-grip-{path:?}")))
                    .flex_1()
                    .cursor_grab()
                    .child(format!("⠿ {name}"))
                    .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone())),
            )
            .child(
                div()
                    .id(SharedString::from(format!("layout-edit-close-{path:?}")))
                    .cursor_pointer()
                    .child("×")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_layout(
                            &Edit::Remove {
                                at: removed.clone(),
                            },
                            cx,
                        );
                    })),
            );
        // Why the edges take a quarter and the middle the rest: each must be
        // easy to hit, as in the terminal.
        div()
            .relative()
            .size_full()
            .child(view_el)
            .child(zone(Side::Left, |el| {
                el.top_0().bottom_0().left_0().w(relative(0.25))
            }))
            .child(zone(Side::Right, |el| {
                el.top_0().bottom_0().right_0().w(relative(0.25))
            }))
            .child(zone(Side::Top, |el| {
                el.top_0()
                    .left(relative(0.25))
                    .right(relative(0.25))
                    .h(relative(0.3))
            }))
            .child(zone(Side::Bottom, |el| {
                el.bottom_0()
                    .left(relative(0.25))
                    .right(relative(0.25))
                    .h(relative(0.3))
            }))
            .child(zone(Side::Center, |el| {
                el.top(relative(0.3))
                    .bottom(relative(0.3))
                    .left(relative(0.25))
                    .right(relative(0.25))
            }))
            .child(header)
            .into_any_element()
    }

    /// The bar over the edited layout: its name, the views to add, undo
    /// and done.
    pub(super) fn render_layout_edit_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editing = self.layouts.editing.as_ref()?;
        let button = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(color::hover())))
                .child(text)
        };
        let mut bar = div()
            .flex()
            .flex_col()
            .w_full()
            .bg(rgb(color::panel()))
            .border_b_1()
            .border_color(rgb(color::border()))
            .text_sm()
            .text_color(rgb(color::text()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .child(div().flex_1().child(format!("✎ {}", editing.name)))
                    .child(button("layout-edit-add", "+ add").on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(editing) = this.layouts.editing.as_mut() {
                                editing.adding = !editing.adding;
                            }
                            cx.notify();
                        },
                    )))
                    .child(
                        button("layout-edit-undo", "↶ undo")
                            .when(!editing.file.can_undo(), |el| el.opacity(0.4))
                            .on_click(cx.listener(|this, _, _, cx| this.undo_layout_change(cx))),
                    )
                    .child(
                        button("layout-edit-done", "✓ done")
                            .bg(rgb(color::accent()))
                            .text_color(rgb(color::bg()))
                            .on_click(cx.listener(|this, _, _, cx| this.end_layout_edit(cx))),
                    ),
            );
        if editing.adding {
            let views = edit::addable_views(&self.layouts.store, Client::Window);
            bar = bar.child(div().flex().flex_wrap().gap_1().px_2().pb_1().children(
                views.into_iter().map(|view| {
                    chip(view.clone())
                        .id(SharedString::from(format!("layout-edit-new-{view}")))
                        .cursor_grab()
                        .on_drag(DraggedView { view }, |dragged, _, _, cx| {
                            cx.new(|_| dragged.clone())
                        })
                }),
            ));
        }
        Some(bar.into_any_element())
    }
}
