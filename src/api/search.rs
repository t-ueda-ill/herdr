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

#[cfg(test)]
mod tests {
    use super::*;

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
