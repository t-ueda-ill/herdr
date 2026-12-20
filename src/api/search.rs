//! The conditions of a content search, shared by every client so a search
//! runs, and its matches are replaced, the same way everywhere.

use super::replace::ReplaceQuery;
use super::schema::FilesSearchParams;
use serde::{Deserialize, Serialize};

/// What a content search looks for and where.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConditions {
    pub query: String,
    /// Comma separated globs a path must match.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub include: String,
    /// Comma separated globs that leave a path out.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub exclude: String,
    #[serde(skip_serializing_if = "is_false")]
    pub regex: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub case_sensitive: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub whole_word: bool,
    /// Also search the files `.gitignore` leaves out.
    #[serde(skip_serializing_if = "is_false")]
    pub include_ignored: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl SearchConditions {
    /// The `files.search` request for these conditions below `root`.
    pub fn params(&self, root: &str, search_id: String, generation: u64) -> FilesSearchParams {
        FilesSearchParams {
            root: root.to_owned(),
            query: self.query.clone(),
            include: self.include.clone(),
            exclude: self.exclude.clone(),
            regex: self.regex,
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            include_ignored: self.include_ignored,
            search_id,
            generation,
        }
    }

    /// How matches found under these conditions are replaced by `replacement`.
    pub fn replace_query<'a>(&'a self, replacement: &'a str) -> ReplaceQuery<'a> {
        ReplaceQuery {
            query: &self.query,
            regex: self.regex,
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            replacement,
        }
    }
}

/// The most recent searches kept.
pub const RECENT_LIMIT: usize = 20;

/// Conditions kept under a name to run again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub name: String,
    #[serde(flatten)]
    pub conditions: SearchConditions,
}

/// The searches a client keeps between runs: the named ones in the order
/// they were saved, and the recent ones newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchMemory {
    #[serde(
        deserialize_with = "each_readable",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub saved: Vec<SavedSearch>,
    #[serde(
        deserialize_with = "each_readable",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub recent: Vec<SearchConditions>,
}

/// The entries that read. Why one by one: a client keeps these in a file
/// that another version may have written, and one entry it cannot read
/// must not lose the rest.
fn each_readable<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let values = Option::<Vec<serde_json::Value>>::deserialize(deserializer)
        .ok()
        .flatten()
        .unwrap_or_default();
    Ok(values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

impl SearchMemory {
    pub fn is_empty(&self) -> bool {
        self.saved.is_empty() && self.recent.is_empty()
    }

    /// Puts `conditions` first among the recent searches. A blank query is
    /// not a search, and the same conditions are kept once.
    pub fn remember(&mut self, conditions: &SearchConditions) {
        if conditions.query.trim().is_empty() {
            return;
        }
        self.recent.retain(|recent| recent != conditions);
        self.recent.insert(0, conditions.clone());
        self.recent.truncate(RECENT_LIMIT);
    }

    /// Keeps `conditions` as `name`, in place of a search saved under the
    /// same name. `false` when the name is blank.
    pub fn save(&mut self, name: &str, conditions: &SearchConditions) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let saved = SavedSearch {
            name: name.to_owned(),
            conditions: conditions.clone(),
        };
        match self.saved.iter_mut().find(|kept| kept.name == name) {
            Some(kept) => *kept = saved,
            None => self.saved.push(saved),
        }
        true
    }

    pub fn forget(&mut self, name: &str) {
        self.saved.retain(|kept| kept.name != name);
    }

    pub fn named(&self, name: &str) -> Option<&SearchConditions> {
        self.saved
            .iter()
            .find(|kept| kept.name == name)
            .map(|kept| &kept.conditions)
    }

    /// The recent search one step older (`older`) or newer than `at`, where
    /// `None` is what is being typed. `None` again past the newest. `at`
    /// counts only while `shown` is still that search: once it was edited,
    /// by typing, pasting or an input method, stepping starts over.
    pub fn step_recent(
        &self,
        at: Option<usize>,
        shown: &SearchConditions,
        older: bool,
    ) -> Option<usize> {
        let last = self.recent.len().checked_sub(1)?;
        let at = at.filter(|&index| self.recent.get(index) == Some(shown));
        match (at, older) {
            (None, true) => Some(0),
            (Some(index), true) => Some((index + 1).min(last)),
            (None, false) | (Some(0), false) => None,
            (Some(index), false) => Some((index - 1).min(last)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(text: &str) -> SearchConditions {
        SearchConditions {
            query: text.into(),
            ..SearchConditions::default()
        }
    }

    #[test]
    fn recent_searches_are_newest_first_once_each_and_capped() {
        let mut memory = SearchMemory::default();
        memory.remember(&query("a"));
        memory.remember(&query("b"));
        memory.remember(&query("a"));
        memory.remember(&query("  "));
        assert_eq!(memory.recent, [query("a"), query("b")]);
        for index in 0..RECENT_LIMIT + 5 {
            memory.remember(&query(&index.to_string()));
        }
        assert_eq!(memory.recent.len(), RECENT_LIMIT);
        assert_eq!(memory.recent[0], query(&(RECENT_LIMIT + 4).to_string()));
    }

    #[test]
    fn the_same_text_with_other_switches_is_another_search() {
        let mut memory = SearchMemory::default();
        memory.remember(&query("a"));
        memory.remember(&SearchConditions {
            regex: true,
            ..query("a")
        });
        assert_eq!(memory.recent.len(), 2);
    }

    #[test]
    fn a_saved_search_is_replaced_by_name_and_a_blank_name_is_refused() {
        let mut memory = SearchMemory::default();
        assert!(memory.save(" todo ", &query("TODO")));
        assert!(memory.save("fixme", &query("FIXME")));
        assert!(memory.save("todo", &query("TODO|XXX")));
        assert!(!memory.save("  ", &query("x")));
        let names: Vec<_> = memory.saved.iter().map(|kept| kept.name.as_str()).collect();
        assert_eq!(names, ["todo", "fixme"]);
        assert_eq!(memory.named("todo"), Some(&query("TODO|XXX")));
        memory.forget("todo");
        assert_eq!(memory.named("todo"), None);
    }

    #[test]
    fn stepping_through_recent_searches_stops_at_both_ends() {
        let mut memory = SearchMemory::default();
        let typed = query("typed");
        assert_eq!(memory.step_recent(None, &typed, true), None);
        memory.remember(&query("old"));
        memory.remember(&query("new"));
        assert_eq!(memory.step_recent(None, &typed, true), Some(0));
        assert_eq!(memory.step_recent(Some(0), &query("new"), true), Some(1));
        assert_eq!(memory.step_recent(Some(1), &query("old"), true), Some(1));
        assert_eq!(memory.step_recent(Some(1), &query("old"), false), Some(0));
        assert_eq!(memory.step_recent(Some(0), &query("new"), false), None);
        assert_eq!(memory.step_recent(None, &typed, false), None);
    }

    #[test]
    fn stepping_after_editing_a_recalled_search_starts_from_the_newest() {
        let mut memory = SearchMemory::default();
        memory.remember(&query("old"));
        memory.remember(&query("new"));
        assert_eq!(memory.step_recent(Some(1), &query("old!"), true), Some(0));
        assert_eq!(memory.step_recent(Some(1), &query("old!"), false), None);
    }

    #[test]
    fn an_unreadable_entry_is_dropped_and_the_rest_kept() {
        let memory: SearchMemory = serde_json::from_str(
            r#"{"saved":[{"name":"a","query":"x"},{"name":3},"junk"],"recent":[{"query":"y"},7]}"#,
        )
        .unwrap();
        assert_eq!(memory.saved.len(), 1);
        assert_eq!(memory.saved[0].name, "a");
        assert_eq!(memory.recent, [query("y")]);
        let broken: SearchMemory = serde_json::from_str(r#"{"saved":"x"}"#).unwrap();
        assert!(broken.is_empty());
        let mut kept = SearchMemory::default();
        kept.save("a", &query("x"));
        kept.remember(&query("y"));
        let text = serde_json::to_string(&kept).unwrap();
        assert_eq!(serde_json::from_str::<SearchMemory>(&text).unwrap(), kept);
    }

    fn conditions() -> SearchConditions {
        SearchConditions {
            query: "fo+".into(),
            include: "*.rs".into(),
            exclude: "target".into(),
            regex: true,
            case_sensitive: true,
            whole_word: true,
            include_ignored: true,
        }
    }

    #[test]
    fn a_search_request_carries_every_condition() {
        let params = conditions().params("/r", "id".into(), 3);
        assert_eq!(params.root, "/r");
        assert_eq!(params.query, "fo+");
        assert_eq!(
            (params.include.as_str(), params.exclude.as_str()),
            ("*.rs", "target")
        );
        assert!(
            params.regex && params.case_sensitive && params.whole_word && params.include_ignored
        );
        assert_eq!((params.search_id.as_str(), params.generation), ("id", 3));
    }

    #[test]
    fn a_replacement_follows_the_conditions_it_was_found_under() {
        let conditions = conditions();
        let query = conditions.replace_query("x");
        assert_eq!(query.query, "fo+");
        assert!(query.regex && query.case_sensitive && query.whole_word);
        assert_eq!(query.replacement, "x");
    }

    #[test]
    fn conditions_read_back_as_written_and_a_missing_field_is_its_default() {
        let text = serde_json::to_string(&conditions()).unwrap();
        assert_eq!(
            serde_json::from_str::<SearchConditions>(&text).unwrap(),
            conditions()
        );
        assert_eq!(
            serde_json::from_str::<SearchConditions>(r#"{"query":"a"}"#).unwrap(),
            SearchConditions {
                query: "a".into(),
                ..SearchConditions::default()
            }
        );
    }
}
