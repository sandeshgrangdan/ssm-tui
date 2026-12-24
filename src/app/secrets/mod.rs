use std::collections::HashMap;

use aws_sdk_secretsmanager::primitives::DateTime;
use ratatui::widgets::ListState;

use crate::app::find::{lower, sort_names, Inputs, Sort};
use crate::app::input::user_input::UserInput;

pub mod form;

use form::SecretForm;

/// What `ListSecrets` / `DescribeSecret` tell us about one secret.
#[derive(Debug, Clone, Default)]
pub struct SecretEntry {
    pub name: String,
    pub arn: Option<String>,
    pub description: Option<String>,
    pub kms_key_id: Option<String>,
    pub rotation_enabled: bool,
    pub created_date: Option<DateTime>,
    pub last_changed_date: Option<DateTime>,
    pub last_accessed_date: Option<DateTime>,
    /// Set while the secret is scheduled for deletion: the moment the
    /// deletion was asked for. It is not the day the secret goes, which is
    /// 7 to 30 days later.
    pub deleted_date: Option<DateTime>,
    pub tags: Vec<(String, String)>,
}

/// A secret value that the user chose to retrieve.
#[derive(Debug, Clone, Default)]
pub struct SecretValue {
    pub text: String,
    pub is_binary: bool,
    pub version_id: Option<String>,
    pub stages: Vec<String>,
}

pub const MIN_RECOVERY_DAYS: i64 = 7;
pub const MAX_RECOVERY_DAYS: i64 = 30;

/// State of the "delete secret" popup.
#[derive(Debug, Clone)]
pub struct DeletePrompt {
    pub open: bool,
    pub input: UserInput,
    /// Delete immediately, with no recovery window.
    pub force: bool,
    pub recovery_days: i64,
}

impl Default for DeletePrompt {
    fn default() -> Self {
        Self {
            open: false,
            input: UserInput::new(),
            force: false,
            recovery_days: MAX_RECOVERY_DAYS,
        }
    }
}

impl DeletePrompt {
    pub fn longer_window(&mut self) {
        self.recovery_days = (self.recovery_days + 1).min(MAX_RECOVERY_DAYS);
    }

    pub fn shorter_window(&mut self) {
        self.recovery_days = (self.recovery_days - 1).max(MIN_RECOVERY_DAYS);
    }
}

/// Everything the Secrets Manager view keeps in memory.
#[derive(Debug, Clone)]
pub struct SecretsState {
    /// Has the secret list been fetched at least once?
    pub loaded: bool,
    pub entries: Vec<SecretEntry>,
    /// Names shown in the list, after the search filter.
    pub display_items: Vec<String>,
    pub state: ListState,
    pub list_title: String,
    /// The order of `display_items`.
    pub sort: Sort,
    /// What `display_items` was last built from: see `apply_filter`.
    pub built: Option<(u64, usize)>,
    /// Values retrieved so far, by secret name. A secret that is not in this
    /// map is shown as hidden.
    pub values: HashMap<String, SecretValue>,
    /// Show the raw text even when the value is a JSON object.
    pub plaintext_view: bool,
    pub form: Option<SecretForm>,
    pub delete: DeletePrompt,
}

impl Default for SecretsState {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretsState {
    pub fn new() -> Self {
        Self {
            loaded: false,
            entries: vec![],
            display_items: vec![],
            state: ListState::default(),
            list_title: String::from("All"),
            sort: Sort::default(),
            built: None,
            values: HashMap::new(),
            plaintext_view: false,
            form: None,
            delete: DeletePrompt::default(),
        }
    }

    pub fn next(&mut self) {
        if self.display_items.is_empty() {
            return;
        }
        let i = match self.state.selected() {
            Some(i) if i + 1 < self.display_items.len() => i + 1,
            _ => 0,
        };
        self.state.select(Some(i));
    }

    pub fn previous(&mut self) {
        if self.display_items.is_empty() {
            return;
        }
        let i = match self.state.selected() {
            Some(0) => self.display_items.len() - 1,
            Some(i) => i - 1,
            None => 0,
        };
        self.state.select(Some(i));
    }

    pub fn selected_name(&self) -> Option<&String> {
        self.state
            .selected()
            .and_then(|i| self.display_items.get(i))
    }

    pub fn entry(&self, name: &str) -> Option<&SecretEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    pub fn selected_entry(&self) -> Option<&SecretEntry> {
        self.selected_name().and_then(|name| self.entry(name))
    }

    pub fn selected_value(&self) -> Option<&SecretValue> {
        self.selected_name().and_then(|name| self.values.get(name))
    }

    /// Replaces the whole list, keeping it sorted by name.
    ///
    /// A value in memory is dropped, so that it shows as hidden again, when
    /// its secret is gone or changed since the list was read last: its last
    /// changed date moved, or it is now scheduled for deletion. The value in
    /// memory may then not be the value in AWS any more.
    ///
    /// Returns the names of the changed secrets whose value was dropped.
    pub fn set_entries(&mut self, mut entries: Vec<SecretEntry>) -> Vec<String> {
        entries.sort_by(|a, b| a.name.cmp(&b.name));

        let before = &self.entries;
        let mut changed = vec![];
        self.values.retain(|name, _| {
            let Some(now) = entries.iter().find(|entry| &entry.name == name) else {
                return false;
            };
            let same = now.deleted_date.is_none()
                && before
                    .iter()
                    .find(|entry| &entry.name == name)
                    .is_some_and(|was| was.last_changed_date == now.last_changed_date);
            if !same {
                changed.push(name.clone());
            }
            same
        });
        changed.sort();

        self.entries = entries;
        self.loaded = true;
        changed
    }

    /// Adds a secret, or replaces the one with the same name.
    pub fn upsert_entry(&mut self, entry: SecretEntry) {
        match self.entries.iter_mut().find(|e| e.name == entry.name) {
            Some(existing) => *existing = entry,
            None => {
                self.entries.push(entry);
                self.entries.sort_by(|a, b| a.name.cmp(&b.name));
            }
        }
    }

    pub fn remove_entry(&mut self, name: &str) {
        self.entries.retain(|entry| entry.name != name);
        self.values.remove(name);
    }

    /// What `display_items` depends on, as one mark: the filter, the order
    /// and the data that the two look at.
    fn inputs(&self, query: &str) -> (u64, usize) {
        let newest = self.sort == Sort::Newest;
        let mut inputs = Inputs::default();
        inputs.add(query).add(newest).add(self.entries.len());
        for entry in &self.entries {
            inputs.add(&entry.name);
            if newest {
                inputs.add(entry.last_changed_date.map(|date| date.secs()));
            }
            if !query.is_empty() {
                inputs.add(&entry.description).add(&entry.tags);
                inputs.add(self.values.get(&entry.name).map(|value| &value.text));
            }
        }
        inputs.mark(self.display_items.len())
    }

    /// Brings `display_items` up to date with the search text and the
    /// order. A secret matches on its name, description, tags, or on a
    /// value that was already retrieved.
    ///
    /// The secret that is selected stays selected, also when the order
    /// moves it to another row: a key must never act on a secret that slid
    /// under the cursor. When nothing that the list is built from changed,
    /// the list is left as it is, so the main loop can call this on every
    /// pass.
    pub fn apply_filter(&mut self, query: &str) {
        let query = lower(query.trim());
        if self.built != Some(self.inputs(&query)) {
            let selected = self.selected_name().cloned();
            self.build(&query);
            if let Some(name) = selected {
                self.select_by_name(&name);
            }
            self.built = Some(self.inputs(&query));
        }

        // Keep the selection inside the (possibly shorter) list.
        match self.state.selected() {
            Some(_) if self.display_items.is_empty() => self.state.select(None),
            Some(i) if i >= self.display_items.len() => {
                self.state.select(Some(self.display_items.len() - 1))
            }
            _ => {}
        }
    }

    /// Builds `display_items` from `query`, which is in lower case.
    fn build(&mut self, query: &str) {
        if query.is_empty() {
            self.list_title = String::from("All");
            self.display_items = self.entries.iter().map(|e| e.name.clone()).collect();
        } else {
            self.list_title = query.to_string();
            self.display_items = self
                .entries
                .iter()
                .filter(|entry| {
                    let has = |text: &str| lower(text).contains(query);
                    has(&entry.name)
                        || entry.description.as_deref().is_some_and(has)
                        || entry.tags.iter().any(|(k, v)| has(k) || has(v))
                        || self.values.get(&entry.name).is_some_and(|v| has(&v.text))
                })
                .map(|entry| entry.name.clone())
                .collect();
        }

        // The entries are kept in the order of their names.
        if self.sort == Sort::Newest {
            let changed: HashMap<&str, i64> = self
                .entries
                .iter()
                .filter_map(|entry| Some((entry.name.as_str(), entry.last_changed_date?.secs())))
                .collect();
            sort_names(&mut self.display_items, self.sort, |name| {
                changed.get(name).copied()
            });
        }
    }

    /// After `source` was duplicated to `name`: the value of the copy is
    /// kept, and so shown, only when the original was on screen. A value
    /// that was dots stays dots under its new name.
    pub fn keep_copy_value(&mut self, source: &str, name: &str, text: String) {
        if self.values.contains_key(source) {
            self.values.insert(
                name.to_string(),
                SecretValue {
                    text,
                    ..SecretValue::default()
                },
            );
        }
    }

    pub fn select_by_name(&mut self, name: &str) {
        if let Some(index) = self.display_items.iter().position(|item| item == name) {
            self.state.select(Some(index));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, description: Option<&str>) -> SecretEntry {
        SecretEntry {
            name: name.to_string(),
            description: description.map(str::to_string),
            ..SecretEntry::default()
        }
    }

    fn state() -> SecretsState {
        let mut state = SecretsState::new();
        state.set_entries(vec![
            entry("prod/db", Some("Main database")),
            entry("dev/api", None),
            entry("prod/api", Some("Payment gateway token")),
        ]);
        state
    }

    #[test]
    fn the_copy_of_a_secret_is_shown_only_when_the_original_was() {
        // Never shown: the copy stays hidden too.
        let mut state = state();
        state.keep_copy_value("dev/api", "qa/api", String::from("token-1"));
        assert!(!state.values.contains_key("qa/api"));

        // On screen: the copy is the same text, so it is shown as well.
        state.values.insert(
            String::from("dev/api"),
            SecretValue {
                text: String::from("token-1"),
                ..SecretValue::default()
            },
        );
        state.keep_copy_value("dev/api", "qa/api", String::from("token-1"));
        assert_eq!(state.values["qa/api"].text, "token-1");
    }

    #[test]
    fn entries_are_sorted_by_name() {
        let mut state = state();
        state.apply_filter("");
        assert_eq!(state.display_items, vec!["dev/api", "prod/api", "prod/db"]);
        assert_eq!(state.list_title, "All");
    }

    #[test]
    fn filter_matches_name_and_description() {
        let mut state = state();
        state.apply_filter("PROD");
        assert_eq!(state.display_items, vec!["prod/api", "prod/db"]);
        state.apply_filter("database");
        assert_eq!(state.display_items, vec!["prod/db"]);
    }

    #[test]
    fn filter_matches_tags_and_retrieved_values_only() {
        let mut state = state();
        state.entries[0].tags = vec![("team".into(), "billing".into())];
        state.apply_filter("billing");
        assert_eq!(state.display_items, vec!["dev/api"]);

        state.apply_filter("hunter2");
        assert!(state.display_items.is_empty());
        state.values.insert(
            "prod/db".into(),
            SecretValue {
                text: r#"{"password":"hunter2"}"#.into(),
                ..SecretValue::default()
            },
        );
        state.apply_filter("hunter2");
        assert_eq!(state.display_items, vec!["prod/db"]);
    }

    #[test]
    fn filter_keeps_selection_in_range() {
        let mut state = state();
        state.apply_filter("");
        state.state.select(Some(2));
        state.apply_filter("dev");
        assert_eq!(state.state.selected(), Some(0));
        state.apply_filter("no-such-secret");
        assert_eq!(state.state.selected(), None);
    }

    #[test]
    fn next_and_previous_wrap_around() {
        let mut state = state();
        state.apply_filter("");
        state.next();
        assert_eq!(state.selected_name().unwrap(), "dev/api");
        state.previous();
        assert_eq!(state.selected_name().unwrap(), "prod/db");
        state.next();
        assert_eq!(state.selected_name().unwrap(), "dev/api");
    }

    #[test]
    fn upsert_replaces_or_inserts_sorted() {
        let mut state = state();
        state.upsert_entry(entry("dev/api", Some("updated")));
        assert_eq!(state.entries.len(), 3);
        assert_eq!(
            state.entry("dev/api").unwrap().description.as_deref(),
            Some("updated")
        );
        state.upsert_entry(entry("a/first", None));
        assert_eq!(state.entries[0].name, "a/first");
    }

    #[test]
    fn remove_entry_drops_cached_value() {
        let mut state = state();
        state
            .values
            .insert("dev/api".into(), SecretValue::default());
        state.remove_entry("dev/api");
        assert!(state.entry("dev/api").is_none());
        assert!(state.values.is_empty());
    }

    /// A secret that was changed last at `changed`, with its value in
    /// memory or not.
    fn dated(name: &str, changed: i64) -> SecretEntry {
        SecretEntry {
            last_changed_date: Some(DateTime::from_secs(changed)),
            ..entry(name, None)
        }
    }

    fn with_values(entries: Vec<SecretEntry>) -> SecretsState {
        let mut state = SecretsState::new();
        for entry in &entries {
            state
                .values
                .insert(entry.name.clone(), SecretValue::default());
        }
        state.entries = entries;
        state
    }

    #[test]
    fn a_reload_keeps_the_value_of_a_secret_that_did_not_change() {
        let mut state = with_values(vec![dated("dev/api", 100), dated("prod/db", 100)]);
        let dropped = state.set_entries(vec![dated("prod/db", 100), dated("dev/api", 100)]);
        assert!(dropped.is_empty());
        assert_eq!(state.values.len(), 2);
    }

    #[test]
    fn a_reload_drops_the_value_of_a_secret_whose_last_change_moved() {
        let mut state = with_values(vec![
            dated("dev/api", 100),
            dated("prod/api", 100),
            dated("prod/db", 100),
        ]);
        let dropped = state.set_entries(vec![
            dated("dev/api", 100),
            dated("prod/api", 101),
            dated("prod/db", 300),
        ]);
        // The names come back in order, for the message.
        assert_eq!(dropped, ["prod/api", "prod/db"]);
        assert_eq!(state.values.keys().collect::<Vec<_>>(), ["dev/api"]);
        // Hidden again, as before `v` was pressed.
        state.apply_filter("");
        state.select_by_name("prod/db");
        assert!(state.selected_value().is_none());
    }

    #[test]
    fn a_reload_drops_the_value_of_a_secret_that_is_gone_or_being_deleted() {
        let mut state = with_values(vec![dated("dev/api", 100), dated("prod/db", 100)]);
        let mut deleted = dated("prod/db", 100);
        deleted.deleted_date = Some(DateTime::from_secs(200));

        let dropped = state.set_entries(vec![deleted]);
        // `dev/api` is gone: there is nothing left to say about it.
        assert_eq!(dropped, ["prod/db"]);
        assert!(state.values.is_empty());
    }

    #[test]
    fn a_value_is_dropped_when_it_is_not_known_what_it_was_read_from() {
        // The list had no entry for it, so nothing says that it is current.
        let mut state = SecretsState::new();
        state
            .values
            .insert("dev/api".into(), SecretValue::default());
        assert_eq!(state.set_entries(vec![dated("dev/api", 100)]), ["dev/api"]);
        assert!(state.values.is_empty());
    }

    #[test]
    fn recovery_window_stays_between_7_and_30_days() {
        let mut prompt = DeletePrompt::default();
        assert_eq!(prompt.recovery_days, 30);
        prompt.longer_window();
        assert_eq!(prompt.recovery_days, 30);
        for _ in 0..40 {
            prompt.shorter_window();
        }
        assert_eq!(prompt.recovery_days, 7);
    }
}
