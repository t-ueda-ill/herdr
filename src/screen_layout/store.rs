//! The layouts there are to choose from: the client's built-in one, the
//! user's files in the client's layout folder, and those the shown machine's
//! plugins give.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::SystemTime;

use super::model::{Client, Layout};
use super::parse::parse_layout;

pub const DEFAULT_NAME: &str = "default";

/// The start of every built-in layout's name but the default's. Why a
/// prefix of its own: no file or plugin layout can then take one of their
/// names, now or when a later herdr adds one.
pub const PRESET_PREFIX: &str = "herdr.";

/// Whether `name` is one the built-in layouts keep for themselves.
pub fn is_builtin_name(name: &str) -> bool {
    name == DEFAULT_NAME || name.starts_with(PRESET_PREFIX)
}

/// The most a plugin's layout file may hold.
pub const PLUGIN_LAYOUT_MAX_BYTES: u64 = 256 * 1024;

/// One file's state when it was last read.
#[derive(Clone, Debug)]
struct FileEntry {
    modified: Option<SystemTime>,
    layout: Result<Layout, String>,
}

#[derive(Clone, Debug)]
struct PluginEntry {
    title: String,
    text: String,
    layout: Result<Layout, String>,
}

/// A layout offered for choosing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    pub title: String,
    pub from_plugin: bool,
}

/// A built-in layout besides the default.
#[derive(Clone, Debug)]
struct PresetEntry {
    name: String,
    text: &'static str,
    layout: Result<Layout, String>,
}

#[derive(Clone, Debug)]
pub struct LayoutStore {
    builtin: Layout,
    builtin_text: &'static str,
    presets: Vec<PresetEntry>,
    client: Client,
    taken_keys: &'static [&'static str],
    files: BTreeMap<String, FileEntry>,
    plugins: BTreeMap<String, PluginEntry>,
}

/// A layout file as `client` draws it.
pub fn read_layout(text: &str, client: Client, taken_keys: &[&str]) -> Result<Layout, String> {
    let layout = parse_layout(text)?;
    layout.check_taken_keys(taken_keys)?;
    Ok(layout.for_client(client))
}

impl LayoutStore {
    /// A store for `client`, whose built-in layout is `builtin_text` and
    /// whose own keys are `taken_keys`.
    /// Why expect: the text ships inside the binary and a test parses it.
    #[allow(clippy::expect_used)]
    pub fn new(
        builtin_text: &'static str,
        client: Client,
        taken_keys: &'static [&'static str],
    ) -> Self {
        Self {
            builtin: read_layout(builtin_text, client, taken_keys)
                .expect("the built-in layout parses"),
            builtin_text,
            presets: Vec::new(),
            client,
            taken_keys,
            files: BTreeMap::new(),
            plugins: BTreeMap::new(),
        }
    }

    /// Adds the built-in layouts besides the default, each `(name, text)`;
    /// `name` gets [`PRESET_PREFIX`] before it.
    pub fn with_presets(mut self, presets: &[(&str, &'static str)]) -> Self {
        self.presets = presets
            .iter()
            .map(|(name, text)| PresetEntry {
                name: format!("{PRESET_PREFIX}{name}"),
                text,
                layout: read_layout(text, self.client, self.taken_keys),
            })
            .collect();
        self
    }

    /// Rereads what changed in `dir`, and returns the names whose layout
    /// changed, appeared or went.
    pub fn scan(&mut self, dir: &Path) -> Vec<String> {
        let listing = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| {
                        let path = entry.path();
                        let name = path
                            .extension()
                            .is_some_and(|ext| ext == "toml")
                            .then(|| path.file_stem()?.to_str().map(str::to_string))
                            .flatten()?;
                        let modified = entry.metadata().ok().and_then(|meta| meta.modified().ok());
                        Some((name, modified))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.apply_listing(listing, |name| {
            std::fs::read_to_string(dir.join(format!("{name}.toml"))).map_err(|err| err.to_string())
        })
    }

    /// The pure part of `scan`: `listing` is what the folder holds now.
    pub fn apply_listing(
        &mut self,
        listing: Vec<(String, Option<SystemTime>)>,
        read: impl Fn(&str) -> Result<String, String>,
    ) -> Vec<String> {
        let mut changed = Vec::new();
        let names: Vec<&String> = listing.iter().map(|(name, _)| name).collect();
        self.files.retain(|name, _| {
            let keep = names.contains(&name);
            if !keep {
                changed.push(name.clone());
            }
            keep
        });
        for (name, modified) in listing {
            // Why skip it: the name is a built-in layout's, which a file
            // must not hide.
            if is_builtin_name(&name) {
                continue;
            }
            if self
                .files
                .get(&name)
                .is_some_and(|entry| entry.modified.is_some() && entry.modified == modified)
            {
                continue;
            }
            let layout =
                read(&name).and_then(|text| read_layout(&text, self.client, self.taken_keys));
            self.files
                .insert(name.clone(), FileEntry { modified, layout });
            changed.push(name);
        }
        changed.sort();
        changed
    }

    /// Replaces the plugin layouts with those of the shown machine; each is
    /// `(name, title, text)`.
    pub fn set_plugin_layouts(&mut self, layouts: Vec<(String, String, String)>) -> Vec<String> {
        let mut changed: Vec<String> = self.plugins.keys().cloned().collect();
        // Why a plugin named `herdr` cannot add `herdr.<layout>`: that name
        // belongs to a built-in layout.
        self.plugins = layouts
            .into_iter()
            .filter(|(name, _, _)| !is_builtin_name(name))
            .map(|(name, title, text)| {
                (
                    name,
                    PluginEntry {
                        title,
                        layout: read_layout(&text, self.client, self.taken_keys),
                        text,
                    },
                )
            })
            .collect();
        changed.extend(self.plugins.keys().cloned());
        changed.sort();
        changed.dedup();
        changed
    }

    pub fn get(&self, name: &str) -> Option<&Result<Layout, String>> {
        if name == DEFAULT_NAME {
            return None;
        }
        if let Some(preset) = self.presets.iter().find(|preset| preset.name == name) {
            return Some(&preset.layout);
        }
        self.files
            .get(name)
            .map(|entry| &entry.layout)
            .or_else(|| self.plugins.get(name).map(|entry| &entry.layout))
    }

    /// Whether `name` is a file in the layouts folder: the user's to edit.
    /// Makes the next `scan` read `name` again whatever its time says. Why:
    /// a file written twice within the file system's clock step keeps its
    /// time, and an editor knows when it wrote.
    pub fn reread(&mut self, name: &str) {
        if let Some(entry) = self.files.get_mut(name) {
            entry.modified = None;
        }
    }

    pub fn is_file(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    /// The text to start a copy from: the built-in file, or a plugin's.
    /// Why not the user's own: those are files to edit already.
    pub fn source(&self, name: &str) -> Option<&str> {
        if name == DEFAULT_NAME {
            return Some(self.builtin_text);
        }
        if let Some(preset) = self.presets.iter().find(|preset| preset.name == name) {
            return Some(preset.text);
        }
        // Why none when a file of that name exists: the file is what `get`
        // draws, and it is the user's to edit already.
        if self.files.contains_key(name) {
            return None;
        }
        self.plugins.get(name).map(|entry| entry.text.as_str())
    }

    /// A file name for a copy of `name` that no layout uses yet.
    pub fn free_copy_name(&self, name: &str) -> String {
        // Why every other character becomes `-`: the name comes from a
        // plugin, and a `/`, `\` or `..` in it would write the copy
        // outside the layouts folder.
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let base = format!("{safe}-copy");
        let taken = |candidate: &str| {
            is_builtin_name(candidate)
                || self.files.contains_key(candidate)
                || self.plugins.contains_key(candidate)
        };
        if !taken(&base) {
            return base;
        }
        (2..)
            .map(|n| format!("{base}-{n}"))
            .find(|candidate| !taken(candidate))
            .unwrap_or(base)
    }

    pub fn builtin(&self) -> &Layout {
        &self.builtin
    }

    /// The built-in layouts first, then the user's, then the plugins'.
    pub fn choices(&self) -> Vec<Choice> {
        let title = |name: &str, layout: &Result<Layout, String>| match layout {
            Ok(Layout {
                title: Some(title), ..
            }) => title.clone(),
            _ => name.to_string(),
        };
        let mut choices = vec![Choice {
            name: DEFAULT_NAME.to_string(),
            title: self
                .builtin
                .title
                .clone()
                .unwrap_or_else(|| DEFAULT_NAME.to_string()),
            from_plugin: false,
        }];
        choices.extend(self.presets.iter().map(|preset| Choice {
            name: preset.name.clone(),
            title: title(&preset.name, &preset.layout),
            from_plugin: false,
        }));
        choices.extend(self.files.iter().map(|(name, entry)| Choice {
            name: name.clone(),
            title: title(name, &entry.layout),
            from_plugin: false,
        }));
        // Why a plugin's layout named like a file is left out: the file is
        // what that name opens.
        choices.extend(
            self.plugins
                .iter()
                .filter(|(name, _)| !self.files.contains_key(*name))
                .map(|(name, entry)| Choice {
                    name: name.clone(),
                    title: entry.title.clone(),
                    from_plugin: true,
                }),
        );
        choices
    }

    /// The name after `current`, wrapping around.
    pub fn next_after(&self, current: &str) -> String {
        let choices = self.choices();
        let at = choices
            .iter()
            .position(|choice| choice.name == current)
            .map_or(0, |at| (at + 1) % choices.len());
        choices[at].name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const BUILTIN: &str = "title = \"Herdr\"\n[root]\nview = \"builtin:main\"\n";
    const GOOD: &str = "title = \"Wide\"\n[root]\nview = \"builtin:main\"\n";

    fn at(secs: u64) -> Option<SystemTime> {
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
    }

    const FOCUS: &str = "title = \"Focus\"\n[root]\nview = \"builtin:main\"\n";

    #[test]
    fn built_in_layouts_follow_the_default_and_no_file_or_plugin_takes_their_names() {
        let mut store =
            LayoutStore::new(BUILTIN, Client::Window, &[]).with_presets(&[("focus", FOCUS)]);
        store.apply_listing(
            vec![("herdr.focus".into(), at(1)), ("wide".into(), at(1))],
            |_| Ok(GOOD.into()),
        );
        store.set_plugin_layouts(vec![
            ("herdr.focus".into(), "Plugin".into(), GOOD.into()),
            ("ex.side".into(), "Side".into(), GOOD.into()),
        ]);
        let names: Vec<(String, String)> = store
            .choices()
            .into_iter()
            .map(|choice| (choice.name, choice.title))
            .collect();
        assert_eq!(
            names,
            [
                ("default", "Herdr"),
                ("herdr.focus", "Focus"),
                ("wide", "Wide"),
                ("ex.side", "Side"),
            ]
            .map(|(name, title)| (name.to_string(), title.to_string()))
        );
        assert_eq!(
            store
                .get("herdr.focus")
                .and_then(|layout| layout.as_ref().ok())
                .and_then(|layout| layout.title.clone())
                .as_deref(),
            Some("Focus")
        );
        assert_eq!(
            store.source("herdr.focus"),
            Some(FOCUS),
            "a copy starts from it"
        );
        assert_eq!(store.free_copy_name("herdr.focus"), "herdr-focus-copy");
        assert_eq!(store.next_after("default"), "herdr.focus");
    }

    #[test]
    fn a_new_file_is_read_and_an_unchanged_one_is_not_read_again() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        let reads = std::cell::Cell::new(0);
        let read = |_: &str| {
            reads.set(reads.get() + 1);
            Ok(GOOD.to_string())
        };
        assert_eq!(
            store.apply_listing(vec![("wide".into(), at(1))], read),
            vec!["wide"]
        );
        assert!(store
            .apply_listing(vec![("wide".into(), at(1))], read)
            .is_empty());
        assert_eq!(reads.get(), 1);
        assert_eq!(
            store.apply_listing(vec![("wide".into(), at(2))], read),
            vec!["wide"]
        );
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn a_removed_file_counts_as_changed_and_goes() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        store.apply_listing(vec![("wide".into(), at(1))], |_| Ok(GOOD.into()));
        assert_eq!(
            store.apply_listing(Vec::new(), |_| Ok(GOOD.into())),
            vec!["wide"]
        );
        assert!(store.get("wide").is_none());
    }

    #[test]
    fn a_broken_file_keeps_its_error_for_the_caller() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        store.apply_listing(vec![("bad".into(), at(1))], |_| Ok("[root]\n".into()));
        assert!(matches!(store.get("bad"), Some(Err(_))));
    }

    #[test]
    fn a_file_named_default_does_not_hide_the_built_in_layout() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        store.apply_listing(vec![(DEFAULT_NAME.into(), at(1))], |_| Ok(GOOD.into()));
        assert!(store.get(DEFAULT_NAME).is_none());
        assert_eq!(store.choices().len(), 1);
    }

    #[test]
    fn a_plugin_layout_named_like_a_file_is_not_offered() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        store.apply_listing(vec![("p.side".into(), at(1))], |_| Ok(GOOD.into()));
        store.set_plugin_layouts(vec![("p.side".into(), "Side".into(), GOOD.into())]);
        let names: Vec<_> = store.choices().into_iter().map(|c| c.name).collect();
        assert_eq!(names, vec!["default".to_string(), "p.side".to_string()]);
        assert_eq!(store.next_after("p.side"), "default");
        assert_eq!(
            store.source("p.side"),
            None,
            "the file is drawn, not the plugin's"
        );
    }

    #[test]
    fn choices_list_the_built_in_then_files_then_plugins_and_cycle() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        store.apply_listing(vec![("wide".into(), at(1))], |_| Ok(GOOD.into()));
        store.set_plugin_layouts(vec![(
            "example.prs.review".into(),
            "Review".into(),
            GOOD.into(),
        )]);
        let names: Vec<_> = store
            .choices()
            .into_iter()
            .map(|c| (c.name, c.title, c.from_plugin))
            .collect();
        assert_eq!(
            names,
            vec![
                ("default".into(), "Herdr".into(), false),
                ("wide".into(), "Wide".into(), false),
                ("example.prs.review".into(), "Review".into(), true),
            ]
        );
        assert_eq!(store.next_after("default"), "wide");
        assert_eq!(store.next_after("example.prs.review"), "default");
        assert_eq!(store.next_after("gone"), "default");
    }

    #[test]
    fn a_copy_takes_a_free_name_and_starts_from_the_source_text() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        assert_eq!(store.free_copy_name(DEFAULT_NAME), "default-copy");
        store.apply_listing(vec![("default-copy".into(), at(1))], |_| Ok(GOOD.into()));
        assert_eq!(store.free_copy_name(DEFAULT_NAME), "default-copy-2");
        store.set_plugin_layouts(vec![(
            "example.prs.review".into(),
            "Review".into(),
            GOOD.into(),
        )]);
        assert_eq!(
            store.free_copy_name("example.prs.review"),
            "example-prs-review-copy"
        );
        assert_eq!(store.source("example.prs.review"), Some(GOOD));
        for hostile in ["../../etc/x", "/tmp/x", "a\\b", "c:x"] {
            let name = store.free_copy_name(hostile);
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "{hostile} gave {name}"
            );
        }
        assert!(store
            .source(DEFAULT_NAME)
            .is_some_and(|text| text.contains("builtin:main")));
        assert_eq!(store.source("default-copy"), None);
    }

    #[test]
    fn plugin_layouts_are_replaced_whole() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        store.set_plugin_layouts(vec![("a.one".into(), "One".into(), GOOD.into())]);
        let changed = store.set_plugin_layouts(vec![("b.two".into(), "Two".into(), GOOD.into())]);
        assert_eq!(changed, vec!["a.one", "b.two"]);
        assert!(store.get("a.one").is_none());
        assert!(matches!(store.get("b.two"), Some(Ok(_))));
    }

    #[test]
    fn a_file_written_again_within_its_time_is_read_again_once_asked() {
        let mut store = LayoutStore::new(BUILTIN, Client::Window, &[]);
        store.apply_listing(vec![("wide".into(), at(1))], |_| Ok(GOOD.into()));
        let other = "title = \"Other\"\n[root]\nview = \"builtin:main\"\n";
        let unchanged =
            store.apply_listing(vec![("wide".into(), at(1))], |_| Ok(other.to_string()));
        assert!(unchanged.is_empty());
        store.reread("wide");
        let changed = store.apply_listing(vec![("wide".into(), at(1))], |_| Ok(other.to_string()));
        assert_eq!(changed, vec!["wide"]);
        assert!(
            matches!(store.get("wide"), Some(Ok(layout)) if layout.title.as_deref() == Some("Other"))
        );
    }
}
