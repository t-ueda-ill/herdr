//! Plugin views and layouts of the shown machine: read every poll for the
//! views a layout shows, and drawn in their slots.

use std::time::Instant;

use herdr::api::schema::{
    EmptyParams, PluginLayoutInfo, PluginLayoutReadParams, PluginViewContent, PluginViewSnapshot,
};
pub(super) use herdr::screen_layout::plugin_cache::PluginCache;

use super::*;

impl HerdrApp {
    /// The views the shown layout draws now, by `<plugin.id>.<view.id>`.
    fn shown_plugin_view_names(&self) -> Vec<String> {
        let folded = |node: &crate::layouts::model::Node| {
            node.id
                .as_ref()
                .is_some_and(|id| self.layouts.folded.contains(id))
        };
        self.layouts
            .shown
            .shown_plugin_views(&crate::layouts::model::Showing {
                stack: &|node| self.stack_choice(node),
                folded: &folded,
                overlays: &self.layouts.overlays_open,
            })
            .into_iter()
            .map(|(plugin, view)| format!("{plugin}.{view}"))
            .collect()
    }

    /// Asks for the shown views and, now and then, the plugin layouts.
    pub(super) fn poll_plugins(&mut self) {
        if self.link().advertises("plugin.view.read") {
            let shown = self.shown_plugin_view_names();
            for params in self.plugins.reads_due(&shown, Instant::now()) {
                let view = params.view.clone();
                self.request(Method::PluginViewRead(params), Pending::PluginView(view));
            }
        }
        if self.link().advertises("plugin.layout.list") && self.plugins.layouts_due(Instant::now())
        {
            self.request(
                Method::PluginLayoutList(EmptyParams::default()),
                Pending::PluginLayoutList,
            );
        }
    }

    /// Forgets the last machine's plugins; the next poll asks this one.
    pub(super) fn reset_plugins(&mut self, cx: &mut Context<Self>) {
        self.plugins = PluginCache::default();
        self.forget_plugin_pictures(cx);
        self.layouts.store.set_plugin_layouts(Vec::new());
        self.apply_layout(cx);
    }

    pub(super) fn on_plugin_layout_list(
        &mut self,
        listed: Vec<PluginLayoutInfo>,
        cx: &mut Context<Self>,
    ) {
        let (removed, to_read) = self.plugins.take_layout_list(&listed);
        if removed {
            self.layouts
                .store
                .set_plugin_layouts(self.plugins.layout_list());
            self.apply_layout(cx);
        }
        for layout in to_read {
            self.request(
                Method::PluginLayoutRead(PluginLayoutReadParams {
                    layout: layout.clone(),
                }),
                Pending::PluginLayout,
            );
        }
    }

    pub(super) fn on_plugin_layout(
        &mut self,
        info: PluginLayoutInfo,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.take_layout(info, text) {
            self.layouts
                .store
                .set_plugin_layouts(self.plugins.layout_list());
            self.apply_layout(cx);
        }
    }

    /// Lets go of every decoded picture. Why with the views: a restarted
    /// server counts revisions from zero again, and a picture kept by its
    /// revision would stay when the view changed.
    pub(super) fn forget_plugin_pictures(&mut self, cx: &mut Context<Self>) {
        for frame in self.plugin_ui.forget() {
            cx.drop_image(frame, None);
        }
    }

    pub(super) fn on_plugin_view(&mut self, view: PluginViewSnapshot, cx: &mut Context<Self>) {
        let name = view.view.clone();
        self.plugins.take_view(view);
        if let Some(held) = self.plugins.view(&name) {
            if let Some(PluginViewContent::Image { frames, .. }) = &held.content {
                let revision = held.revision;
                if self.plugin_ui.wants_frames(&name, revision) {
                    let frames = frames.clone();
                    let svg = cx.svg_renderer();
                    // Why off the window's thread: a large picture takes long
                    // to rasterize, and the window would stop answering.
                    let decoding = cx.background_spawn(async move {
                        super::plugin_items::decode_frames(&frames, &svg)
                    });
                    cx.spawn(async move |this, cx| {
                        let decoded = decoding.await;
                        let _ = this.update(cx, |this, cx| {
                            // Why let go: each revision paints new textures,
                            // and a tank redrawn on every status change would
                            // fill the atlas.
                            for frame in this.plugin_ui.store_frames(&name, revision, decoded) {
                                cx.drop_image(frame, None);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
        }
        cx.notify();
    }

    pub(super) fn on_plugin_view_failed(
        &mut self,
        view: &str,
        error: String,
        cx: &mut Context<Self>,
    ) {
        self.plugins.view_failed(view, error, Instant::now());
        cx.notify();
    }

    pub(super) fn render_plugin_view(
        &self,
        plugin_id: &str,
        view_id: &str,
        options: &crate::layouts::model::SlotOptions,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = format!("{plugin_id}.{view_id}");
        let held = self.plugins.view(&name);
        let body = match held.and_then(|view| view.content.as_ref().map(|content| (view, content)))
        {
            Some((view, PluginViewContent::List { items })) => {
                self.render_plugin_items(&name, view, items, false, cx)
            }
            Some((view, PluginViewContent::Tree { items })) => {
                self.render_plugin_items(&name, view, items, true, cx)
            }
            Some((view, PluginViewContent::Buttons { items })) => {
                self.render_plugin_buttons(&name, view, items, cx)
            }
            Some((view, PluginViewContent::Board { columns })) => {
                // Why without the padding and scroll of the others: the
                // columns scroll on their own. The failed run still shows,
                // since a board that stops updating must say so.
                let error = held.and_then(|view| view.error.clone());
                let board = self.render_plugin_board(&name, view, columns, options, cx);
                return div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .children(error.map(|error| {
                        div()
                            .px_3()
                            .py_1()
                            .text_xs()
                            .text_color(rgb(color::blocked()))
                            .child(error)
                    }))
                    .child(div().flex_1().min_h_0().child(board))
                    .into_any_element();
            }
            Some((
                _,
                PluginViewContent::Image {
                    frame_ms,
                    fit,
                    hotspots,
                    ..
                },
            )) => {
                // Why without the padding and scroll of the others: a
                // picture fills its slot.
                return self.render_plugin_image(
                    &name,
                    held.map_or(0, |view| view.revision),
                    *frame_ms,
                    *fit,
                    hotspots,
                    cx,
                );
            }
            Some((_, PluginViewContent::Markdown { text })) => div()
                .px_2()
                .child(gpui_component::text::TextView::markdown(
                    SharedString::from(format!("plugin-view-text-{name}")),
                    SharedString::from(text.clone()),
                ))
                .into_any_element(),
            Some((_, PluginViewContent::Unknown)) => muted_line("this view needs a newer herdr"),
            None if !self.link().advertises("plugin.view.read") => {
                muted_line("this machine's herdr has no plugin views")
            }
            None if held.is_some_and(|view| view.error.is_some()) => div().into_any_element(),
            None => muted_line("…"),
        };
        // Why no heading: a stack's tabs or the layout around the slot name
        // it, and a second name says nothing new.
        div()
            .id(SharedString::from(format!("plugin-view-{name}")))
            .size_full()
            .flex()
            .flex_col()
            .pt_1()
            .overflow_y_scroll()
            .children(held.and_then(|view| view.error.clone()).map(|error| {
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(color::blocked()))
                    .child(error)
            }))
            .child(div().px_1().child(body))
            .into_any_element()
    }
}

impl HerdrApp {
    /// A plugin view drawn behind the window: its picture, or nothing.
    pub(super) fn render_plugin_backdrop(
        &self,
        plugin_id: &str,
        view_id: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = format!("{plugin_id}.{view_id}");
        match self
            .plugins
            .view(&name)
            .and_then(|view| view.content.as_ref())
        {
            Some(PluginViewContent::Image { frame_ms, fit, .. }) => {
                self.render_plugin_image(&name, 0, *frame_ms, *fit, &[], cx)
            }
            _ => div().into_any_element(),
        }
    }
}

fn muted_line(text: &'static str) -> AnyElement {
    div()
        .px_2()
        .text_xs()
        .text_color(rgb(color::muted()))
        .child(text)
        .into_any_element()
}
