//! What the shown machine's plugins gave a client: the views a layout
//! shows, read again each poll, and the plugin layouts, listed now and then.
//! Pure: the client sends the reads it is told to and hands back answers.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::api::schema::{
    PluginLayoutInfo, PluginViewReadParams, PluginViewSnapshot, PluginViewState,
};

/// How often the machine's plugin layouts are listed again. Why slower than
/// the views: a layout changes when a plugin is linked or updated.
const LAYOUT_LIST_INTERVAL: Duration = Duration::from_secs(30);

/// How long a view the server refused waits before it is asked again. Why:
/// a slot naming a view that is not installed would otherwise make the
/// server reread its plugin registry every poll. A failed command is not a
/// refusal; it comes back as the snapshot's error.
const REFUSED_RETRY: Duration = Duration::from_secs(30);

/// What the shown machine's plugins gave, dropped on a machine switch.
#[derive(Debug, Default)]
pub struct PluginCache {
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
    /// The last read of `view`, by `<plugin.id>.<view.id>`.
    pub fn view(&self, view: &str) -> Option<&PluginViewSnapshot> {
        self.views.get(view)
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::PluginViewContent;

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
