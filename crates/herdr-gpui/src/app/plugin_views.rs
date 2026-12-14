//! Plugin views and layouts of the shown machine: read every poll for the
//! views a layout shows, and drawn in their slots.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use herdr::api::schema::{
    EmptyParams, PluginLayoutInfo, PluginLayoutReadParams, PluginViewContent, PluginViewItem,
    PluginViewReadParams, PluginViewSelectParams, PluginViewSnapshot, PluginViewState,
    PluginViewTone,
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
        self.layouts
            .shown
            .shown_plugin_views(&|node| self.stack_choice(node))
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

    pub(super) fn on_plugin_view(&mut self, view: PluginViewSnapshot, cx: &mut Context<Self>) {
        self.plugins.take_view(view);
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

    fn select_plugin_item(&mut self, view: String, item_id: String) {
        let revision = self.plugins.views.get(&view).map(|held| held.revision);
        self.request(
            Method::PluginViewSelect(PluginViewSelectParams {
                view,
                item_id,
                revision,
            }),
            Pending::Ignore,
        );
    }

    pub(super) fn render_plugin_view(
        &self,
        plugin_id: &str,
        view_id: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = format!("{plugin_id}.{view_id}");
        let held = self.plugins.views.get(&name);
        let body = match held.and_then(|view| view.content.as_ref()) {
            Some(PluginViewContent::List { items }) => {
                let selectable = held.is_some_and(|view| view.selectable);
                self.render_plugin_list(&name, items, selectable, cx)
            }
            Some(PluginViewContent::Markdown { text }) => div()
                .px_2()
                .child(gpui_component::text::TextView::markdown(
                    SharedString::from(format!("plugin-view-text-{name}")),
                    SharedString::from(text.clone()),
                ))
                .into_any_element(),
            Some(PluginViewContent::Unknown) => muted_line("this view needs a newer herdr"),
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

    fn render_plugin_list(
        &self,
        view: &str,
        items: &[PluginViewItem],
        selectable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .children(items.iter().enumerate().map(|(index, item)| {
                let tone = item.tone.map(tone_color);
                let dim = item.tone == Some(PluginViewTone::Dim);
                div()
                    .id(SharedString::from(format!("plugin-item-{view}-{index}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_color(rgb(if dim {
                                        color::muted()
                                    } else {
                                        color::text()
                                    }))
                                    .child(item.label.clone()),
                            )
                            .children(item.detail.clone().map(|detail| {
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(color::muted()))
                                    .child(detail)
                            })),
                    )
                    .children(item.badge.clone().map(|badge| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(tone.unwrap_or_else(color::muted)))
                            .child(badge)
                    }))
                    .when(selectable, |this| {
                        let view = view.to_string();
                        let item_id = item.id.clone();
                        this.cursor_pointer()
                            .hover(|style| style.bg(rgb(color::hover())))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_plugin_item(view.clone(), item_id.clone());
                                cx.notify();
                            }))
                    })
            }))
            .into_any_element()
    }
}

fn tone_color(tone: PluginViewTone) -> u32 {
    match tone {
        PluginViewTone::Ok => color::done(),
        PluginViewTone::Warn => color::working(),
        PluginViewTone::Bad => color::blocked(),
        PluginViewTone::Dim | PluginViewTone::Unknown => color::muted(),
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
