use std::collections::HashMap;

use aws_sdk_secretsmanager::primitives::DateTime;
use ratatui::widgets::ListState;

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
    /// Set while the secret is scheduled for deletion.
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

    /// Replaces the whole list, keeping it sorted by name. Cached values of
    /// secrets that no longer exist are dropped.
    pub fn set_entries(&mut self, mut entries: Vec<SecretEntry>) {
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        self.values
            .retain(|name, _| entries.iter().any(|entry| &entry.name == name));
        self.entries = entries;
        self.loaded = true;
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

    /// Rebuilds `display_items` from the search text. A secret matches on its
    /// name, description, tags, or on a value that was already retrieved.
    pub fn apply_filter(&mut self, query: &str) {
        let query = query.trim().to_lowercase();

        if query.is_empty() {
            self.list_title = String::from("All");
            self.display_items = self.entries.iter().map(|e| e.name.clone()).collect();
        } else {
            self.list_title = query.clone();
            self.display_items = self
                .entries
                .iter()
                .filter(|entry| {
                    let has = |text: &str| text.to_lowercase().contains(&query);
                    has(&entry.name)
                        || entry.description.as_deref().is_some_and(has)
                        || entry.tags.iter().any(|(k, v)| has(k) || has(v))
                        || self.values.get(&entry.name).is_some_and(|v| has(&v.text))
                })
                .map(|entry| entry.name.clone())
                .collect();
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
