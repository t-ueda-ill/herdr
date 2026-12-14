//! Plugin views and layouts of the shown machine: read every poll for the
//! views a layout shows, and drawn in their slots.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use herdr::api::schema::{
    EmptyParams, PluginLayoutInfo, PluginLayoutReadParams, PluginViewContent, PluginViewReadParams,
    PluginViewSnapshot, PluginViewState,
};

use super::*;

/// How often the machine's plugin layouts are listed again. Why slower than
/// the views: a layout changes when a plugin is linked or updated.
const LAYOUT_LIST_INTERVAL: Duration = Duration::from_secs(30);

/// How long a view the server refused waits before it is asked again. Why:
/// a slot naming a view that is not installed would otherwise make the
/// server reread its plugin registry every poll. A failed command is not a
/// refusal; it comes back as the snapshot's error.
const REFUSED_RETRY: Duration = Duration::from_secs(30);

/// What the shown machine's plugins gave, dropped on a machine switch.
#[derive(Default)]
pub(super) struct PluginCache {
    views: HashMap<String, PluginViewSnapshot>,
    /// Views with a read on the way; the next waits for it.
    asking: HashSet<String>,
    /// Views the server refused, and when.
    refused: HashMap<String, Instant>,
    /// The plugin layouts read, by `<plugin.id>.<layout.id>`: title, text.
    layouts: BTreeMap<String, (String, String)>,
    layouts_listed_at: Option<Instant>,
}

impl PluginCache {
    /// Takes a read; a snapshot without content keeps the content held.
    pub fn take_view(&mut self, mut read: PluginViewSnapshot) {
        self.asking.remove(&read.view);
        self.refused.remove(&read.view);
        if read.content.is_none() {
            if let Some(held) = self.views.get(&read.view) {
                if held.revision == read.revision {
                    read.content = held.content.clone();
                }
            }
        }
        self.views.insert(read.view.clone(), read);
    }

    /// Lets the next poll ask for a view whose read went unanswered.
    pub fn release(&mut self, view: &str) {
        self.asking.remove(view);
    }

    pub fn forget_views(&mut self) {
        self.views.clear();
        self.asking.clear();
        self.refused.clear();
    }

    pub fn view_failed(&mut self, view: &str, error: String, now: Instant) {
        self.asking.remove(view);
        self.refused.insert(view.to_string(), now);
        let held = self
            .views
            .entry(view.to_string())
            .or_insert_with(|| PluginViewSnapshot {
                view: view.to_string(),
                title: view.to_string(),
                kind: Default::default(),
                revision: 0,
                state: PluginViewState::Failed,
                content: None,
                error: None,
                refreshed_unix_ms: None,
                selectable: false,
                menu: Vec::new(),
                movable: false,
            });
        held.error = Some(error);
    }

    /// The reads to ask for: each shown view without one on the way, with
    /// the revision held so an unchanged view comes back without content.
    pub fn reads_due(&mut self, shown: &[String], now: Instant) -> Vec<PluginViewReadParams> {
        shown
            .iter()
            .filter(|view| {
                self.refused
                    .get(*view)
                    .is_none_or(|at| now.saturating_duration_since(*at) >= REFUSED_RETRY)
            })
            .filter(|view| self.asking.insert((*view).clone()))
            .map(|view| PluginViewReadParams {
                view: view.clone(),
                since_revision: self.views.get(view).map(|held| held.revision),
            })
            .collect()
    }

    pub fn layouts_due(&mut self, now: Instant) -> bool {
        let due = self
            .layouts_listed_at
            .is_none_or(|at| now.saturating_duration_since(at) >= LAYOUT_LIST_INTERVAL);
        if due {
            self.layouts_listed_at = Some(now);
        }
        due
    }

    /// Takes the listing; returns whether a layout went, and the layouts to
    /// read. Why read all of them again: the list does not tell whether a
    /// file changed, and they are small.
    pub fn take_layout_list(&mut self, listed: &[PluginLayoutInfo]) -> (bool, Vec<String>) {
        let names: HashSet<&str> = listed.iter().map(|info| info.layout.as_str()).collect();
        let before = self.layouts.len();
        self.layouts.retain(|name, _| names.contains(name.as_str()));
        let removed = self.layouts.len() != before;
        (
            removed,
            listed.iter().map(|info| info.layout.clone()).collect(),
        )
    }

    /// Takes a layout's text; returns whether it changed.
    pub fn take_layout(&mut self, info: PluginLayoutInfo, text: String) -> bool {
        let entry = (info.title, text);
        if self.layouts.get(&info.layout) == Some(&entry) {
            return false;
        }
        self.layouts.insert(info.layout, entry);
        true
    }

    pub fn layout_list(&self) -> Vec<(String, String, String)> {
        self.layouts
            .iter()
            .map(|(name, (title, text))| (name.clone(), title.clone(), text.clone()))
            .collect()
    }
}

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
        if let Some(held) = self.plugins.views.get(&name) {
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = format!("{plugin_id}.{view_id}");
        let held = self.plugins.views.get(&name);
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
            .views
            .get(&name)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(revision: u64, content: Option<PluginViewContent>) -> PluginViewSnapshot {
        PluginViewSnapshot {
            view: "p.v".into(),
            title: "V".into(),
            kind: Default::default(),
            revision,
            state: PluginViewState::Ready,
            content,
            error: None,
            refreshed_unix_ms: None,
            selectable: false,
            menu: Vec::new(),
            movable: false,
        }
    }

    fn markdown(text: &str) -> Option<PluginViewContent> {
        Some(PluginViewContent::Markdown { text: text.into() })
    }

    #[test]
    fn a_read_without_content_keeps_the_content_of_its_revision() {
        let mut cache = PluginCache::default();
        cache.take_view(snapshot(1, markdown("a")));
        cache.take_view(snapshot(1, None));
        assert_eq!(cache.views["p.v"].content, markdown("a"));
        cache.take_view(snapshot(2, markdown("b")));
        assert_eq!(cache.views["p.v"].content, markdown("b"));
    }

    #[test]
    fn a_view_is_asked_once_until_its_answer_comes() {
        let mut cache = PluginCache::default();
        let now = Instant::now();
        let shown = vec!["p.v".to_string()];
        assert_eq!(cache.reads_due(&shown, now).len(), 1);
        assert!(cache.reads_due(&shown, now).is_empty(), "one on the way");
        cache.take_view(snapshot(3, markdown("a")));
        let again = cache.reads_due(&shown, now);
        assert_eq!(again[0].since_revision, Some(3));
        cache.release("p.v");
        assert_eq!(
            cache.reads_due(&shown, now).len(),
            1,
            "a lost read frees the view"
        );
        cache.forget_views();
        assert_eq!(
            cache.reads_due(&shown, now)[0].since_revision,
            None,
            "a new connection starts without revisions"
        );
    }

    #[test]
    fn a_refused_view_waits_before_it_is_asked_again() {
        let mut cache = PluginCache::default();
        let now = Instant::now();
        let shown = vec!["p.v".to_string()];
        cache.reads_due(&shown, now);
        cache.view_failed("p.v", "plugin_view_not_found".into(), now);
        assert!(cache
            .reads_due(&shown, now + Duration::from_secs(29))
            .is_empty());
        assert_eq!(cache.reads_due(&shown, now + REFUSED_RETRY).len(), 1);
    }

    #[test]
    fn layouts_are_listed_at_first_and_then_every_interval() {
        let mut cache = PluginCache::default();
        let now = Instant::now();
        assert!(cache.layouts_due(now));
        assert!(!cache.layouts_due(now + Duration::from_secs(29)));
        assert!(cache.layouts_due(now + LAYOUT_LIST_INTERVAL));
    }

    #[test]
    fn a_layout_gone_from_the_list_goes_and_an_unchanged_one_is_no_change() {
        let mut cache = PluginCache::default();
        let info = |name: &str| PluginLayoutInfo {
            layout: name.into(),
            plugin_id: "p".into(),
            title: "T".into(),
        };
        assert!(cache.take_layout(info("p.a"), "x".into()));
        assert!(!cache.take_layout(info("p.a"), "x".into()));
        assert!(cache.take_layout(info("p.b"), "y".into()));
        let (removed, to_read) = cache.take_layout_list(&[info("p.b")]);
        assert!(removed);
        assert_eq!(to_read, vec!["p.b".to_string()]);
        assert_eq!(cache.layout_list().len(), 1);
    }
}
