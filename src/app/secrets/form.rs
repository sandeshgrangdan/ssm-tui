//! The "store a new secret" / "edit secret" form.
//!
//! Like the AWS console, a secret value can be edited either as key/value
//! pairs (stored as a JSON object) or as plaintext.

use serde_json::{Map, Value};

use crate::app::input::user_input::UserInput;

/// One key/value row.
#[derive(Debug, Clone, Default)]
pub struct KvRow {
    pub key: UserInput,
    pub value: UserInput,
    /// The stored value is not a JSON string (a number, boolean, list...).
    /// Its text is written back as JSON so that editing another row does not
    /// turn `5432` into `"5432"`.
    pub raw_json: bool,
}

impl KvRow {
    pub fn blank() -> Self {
        Self::default()
    }

    pub fn new(key: &str, value: &str, raw_json: bool) -> Self {
        Self {
            key: UserInput::with_text(key),
            value: UserInput::with_text(value),
            raw_json,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.key.input.is_empty() && self.value.input.is_empty()
    }
}

/// Reads a secret value as key/value rows. `None` when it is not a JSON object.
pub fn parse_kv(text: &str) -> Option<Vec<KvRow>> {
    let Value::Object(map) = serde_json::from_str::<Value>(text.trim()).ok()? else {
        return None;
    };

    Some(
        map.into_iter()
            .map(|(key, value)| match value {
                Value::String(text) => KvRow::new(&key, &text, false),
                other => KvRow::new(&key, &other.to_string(), true),
            })
            .collect(),
    )
}

fn rows_to_map(rows: &[KvRow]) -> Result<Map<String, Value>, String> {
    let mut map = Map::new();

    for row in rows.iter().filter(|row| !row.is_blank()) {
        let key = row.key.input.clone();
        if key.is_empty() {
            return Err(String::from("A row has a value but no key."));
        }
        if map.contains_key(&key) {
            return Err(format!("The key `{key}` is used more than once."));
        }

        let text = &row.value.input;
        let value = if row.raw_json {
            serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.clone()))
        } else {
            Value::String(text.clone())
        };
        map.insert(key, value);
    }

    Ok(map)
}

/// Writes key/value rows as a JSON object. Blank rows are skipped.
pub fn rows_to_json(rows: &[KvRow], pretty: bool) -> Result<String, String> {
    let value = Value::Object(rows_to_map(rows)?);
    let json = if pretty {
        serde_json::to_string_pretty(&value)
    } else {
        serde_json::to_string(&value)
    };
    json.map_err(|err| err.to_string())
}

/// Are two secret values the same? JSON values are compared by content, so a
/// change in spacing alone does not count as a change.
pub fn same_value(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (
        serde_json::from_str::<Value>(a),
        serde_json::from_str::<Value>(b),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The part of `text` that fits in `width` columns while keeping the cursor
/// visible, and the cursor's column inside that part.
pub fn visible_window(text: &str, cursor: usize, width: usize) -> (String, usize) {
    if width == 0 {
        return (String::new(), 0);
    }
    let start = (cursor + 1).saturating_sub(width);
    let visible = text
        .chars()
        .skip(start)
        .take(width)
        .map(|c| if c.is_control() { '␤' } else { c })
        .collect();
    (visible, cursor - start)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormMode {
    Create,
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Name,
    Description,
    Key(usize),
    Value(usize),
    Plaintext,
}

#[derive(Debug, Clone)]
pub struct SecretForm {
    pub mode: FormMode,
    pub name: UserInput,
    pub description: UserInput,
    pub rows: Vec<KvRow>,
    pub plaintext: UserInput,
    /// Edit the value as key/value pairs (true) or as plaintext (false).
    pub kv_mode: bool,
    pub focus: Focus,
    /// The value and description the form started with (edit mode).
    pub original_value: String,
    pub original_description: String,
    /// The version that `original_value` is, as AWS named it when the value
    /// was read (edit mode). A save can compare it with the version in AWS,
    /// to see whether somebody else saved in the meantime.
    pub version_id: Option<String>,
    /// After a conflict: what the form now holds of the colleague's change
    /// and of the edit, as one line. The form shows it, and the next review
    /// carries it.
    pub note: Option<String>,
    /// AWS no longer has the secret (edit mode): a save creates it again.
    pub gone: bool,
}

impl SecretForm {
    pub fn new_create() -> Self {
        Self {
            mode: FormMode::Create,
            name: UserInput::new(),
            description: UserInput::new(),
            rows: vec![KvRow::blank()],
            plaintext: UserInput::new(),
            kv_mode: true,
            focus: Focus::Name,
            original_value: String::new(),
            original_description: String::new(),
            version_id: None,
            note: None,
            gone: false,
        }
    }

    pub fn new_edit(name: &str, description: &str, value: &str) -> Self {
        let parsed = parse_kv(value);
        let kv_mode = parsed.is_some();
        let mut rows = parsed.unwrap_or_default();
        if rows.is_empty() {
            rows.push(KvRow::blank());
        }

        Self {
            mode: FormMode::Edit,
            name: UserInput::with_text(name),
            description: UserInput::with_text(description),
            rows,
            plaintext: UserInput::with_text(value),
            kv_mode,
            focus: if kv_mode {
                Focus::Value(0)
            } else {
                Focus::Plaintext
            },
            original_value: value.to_string(),
            original_description: description.to_string(),
            version_id: None,
            note: None,
            gone: false,
        }
    }

    /// The fields the cursor can visit, in order. A secret cannot be renamed,
    /// so the name is skipped in edit mode.
    fn focus_order(&self) -> Vec<Focus> {
        let mut order = vec![];
        if self.mode == FormMode::Create {
            order.push(Focus::Name);
        }
        order.push(Focus::Description);
        if self.kv_mode {
            for index in 0..self.rows.len() {
                order.push(Focus::Key(index));
                order.push(Focus::Value(index));
            }
        } else {
            order.push(Focus::Plaintext);
        }
        order
    }

    fn move_focus(&mut self, forward: bool) {
        let order = self.focus_order();
        let len = order.len();
        let current = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.focus = order[next];
    }

    pub fn focus_next(&mut self) {
        self.move_focus(true);
    }

    pub fn focus_previous(&mut self) {
        self.move_focus(false);
    }

    /// Multi-line plaintext cannot be typed into directly; it is edited in
    /// `$EDITOR`.
    pub fn plaintext_is_multiline(&self) -> bool {
        self.plaintext.input.contains('\n')
    }

    /// The text field under the cursor, if it can be typed into.
    pub fn active_input(&mut self) -> Option<&mut UserInput> {
        match self.focus {
            Focus::Name => Some(&mut self.name),
            Focus::Description => Some(&mut self.description),
            Focus::Key(index) => self.rows.get_mut(index).map(|row| &mut row.key),
            Focus::Value(index) => self.rows.get_mut(index).map(|row| &mut row.value),
            Focus::Plaintext if self.plaintext_is_multiline() => None,
            Focus::Plaintext => Some(&mut self.plaintext),
        }
    }

    fn focused_row(&self) -> Option<usize> {
        match self.focus {
            Focus::Key(index) | Focus::Value(index) => Some(index),
            _ => None,
        }
    }

    /// Adds a row below the current one and moves the cursor to its key.
    pub fn add_row(&mut self) {
        if !self.kv_mode {
            return;
        }
        let at = self
            .focused_row()
            .map_or(self.rows.len(), |index| index + 1)
            .min(self.rows.len());
        self.rows.insert(at, KvRow::blank());
        self.focus = Focus::Key(at);
    }

    /// Removes the row under the cursor. The last row is cleared, not removed.
    pub fn remove_row(&mut self) {
        let Some(index) = self.focused_row() else {
            return;
        };
        if index < self.rows.len() {
            self.rows.remove(index);
        }
        if self.rows.is_empty() {
            self.rows.push(KvRow::blank());
        }
        self.focus = Focus::Key(index.min(self.rows.len() - 1));
    }

    /// Switches between key/value and plaintext editing, carrying the value
    /// across.
    pub fn toggle_mode(&mut self) -> Result<(), String> {
        if self.kv_mode {
            // No pairs yet: start the plaintext empty, not as `{}`.
            self.plaintext = if self.rows.iter().all(KvRow::is_blank) {
                UserInput::new()
            } else {
                UserInput::with_text(&rows_to_json(&self.rows, false)?)
            };
            self.kv_mode = false;
            if self.focused_row().is_some() {
                self.focus = Focus::Plaintext;
            }
        } else {
            let rows = if self.plaintext.input.trim().is_empty() {
                vec![]
            } else {
                parse_kv(&self.plaintext.input).ok_or_else(|| {
                    String::from(
                        "The value is not a JSON object, so it can't be shown as key/value pairs.",
                    )
                })?
            };
            self.set_rows(rows);
            self.kv_mode = true;
            if self.focus == Focus::Plaintext {
                self.focus = Focus::Key(0);
            }
        }
        Ok(())
    }

    fn set_rows(&mut self, mut rows: Vec<KvRow>) {
        if rows.is_empty() {
            rows.push(KvRow::blank());
        }
        self.rows = rows;
    }

    /// The text to open in `$EDITOR`.
    pub fn editor_text(&self) -> Result<String, String> {
        if self.kv_mode {
            rows_to_json(&self.rows, true)
        } else {
            Ok(self.plaintext.input.clone())
        }
    }

    /// Takes back the text saved from `$EDITOR`. Stays in key/value mode when
    /// the text is still a JSON object, otherwise falls back to plaintext.
    pub fn apply_editor_text(&mut self, text: &str) {
        if self.kv_mode {
            if let Some(rows) = parse_kv(text) {
                self.set_rows(rows);
                if self.focused_row().is_some_and(|i| i >= self.rows.len()) {
                    self.focus = Focus::Key(0);
                }
                return;
            }
            self.kv_mode = false;
        }
        self.plaintext = UserInput::with_text(text);
        if self.focused_row().is_some() {
            self.focus = Focus::Plaintext;
        }
    }

    /// The secret value to store.
    pub fn value(&self) -> Result<String, String> {
        if self.kv_mode {
            if self.rows.iter().all(KvRow::is_blank) {
                return Err(String::from("Add at least one key/value pair."));
            }
            rows_to_json(&self.rows, false)
        } else if self.plaintext.input.is_empty() {
            Err(String::from("The secret value is empty."))
        } else {
            Ok(self.plaintext.input.clone())
        }
    }

    pub fn description_changed(&self) -> bool {
        self.description.input != self.original_description
    }

    /// Does the form hold something that closing it would throw away? For a
    /// new secret anything that was typed, for an edit a changed value or
    /// description.
    pub fn has_changes(&self) -> bool {
        match self.mode {
            FormMode::Create => {
                let value_typed = if self.kv_mode {
                    !self.rows.iter().all(KvRow::is_blank)
                } else {
                    !self.plaintext.input.is_empty()
                };
                value_typed
                    || !self.name.input.trim().is_empty()
                    || !self.description.input.is_empty()
            }
            FormMode::Edit => {
                // What stands in the form of a secret that AWS no longer
                // has is all there is of it.
                self.gone
                    || self.description_changed()
                    || !self
                        .value()
                        .is_ok_and(|value| same_value(&self.original_value, &value))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn pairs(rows: &[KvRow]) -> Vec<(String, String)> {
        rows.iter()
            .map(|row| (row.key.input.clone(), row.value.input.clone()))
            .collect()
    }

    #[test]
    fn parse_kv_reads_a_json_object_in_order() {
        let rows = parse_kv(r#"{"username":"admin","password":"s3cret"}"#).unwrap();
        assert_eq!(
            pairs(&rows),
            vec![
                ("username".to_string(), "admin".to_string()),
                ("password".to_string(), "s3cret".to_string()),
            ]
        );
    }

    #[test]
    fn parse_kv_rejects_anything_but_an_object() {
        assert!(parse_kv("just a token").is_none());
        assert!(parse_kv("[1, 2]").is_none());
        assert!(parse_kv("\"text\"").is_none());
        assert!(parse_kv("").is_none());
    }

    #[test]
    fn non_string_values_keep_their_type() {
        let original = r#"{"host":"db","port":5432,"tls":true,"tags":["a","b"]}"#;
        let rows = parse_kv(original).unwrap();
        assert_eq!(rows[1].value.input, "5432");
        assert!(rows[1].raw_json);
        assert!(!rows[0].raw_json);
        assert_eq!(rows_to_json(&rows, false).unwrap(), original);
    }

    #[test]
    fn rows_to_json_skips_blank_rows() {
        let rows = vec![
            KvRow::new("a", "1", false),
            KvRow::blank(),
            KvRow::new("b", "", false),
        ];
        assert_eq!(rows_to_json(&rows, false).unwrap(), r#"{"a":"1","b":""}"#);
    }

    #[test]
    fn rows_to_json_rejects_duplicate_and_missing_keys() {
        let duplicate = vec![KvRow::new("a", "1", false), KvRow::new("a", "2", false)];
        assert!(rows_to_json(&duplicate, false).unwrap_err().contains("`a`"));

        let missing = vec![KvRow::new("", "orphan", false)];
        assert!(rows_to_json(&missing, false).is_err());
    }

    #[test]
    fn same_value_ignores_json_spacing() {
        assert!(same_value("{\"a\":\"1\"}", "{\n  \"a\": \"1\"\n}"));
        assert!(!same_value("{\"a\":\"1\"}", "{\"a\":\"2\"}"));
        assert!(same_value("token", "token"));
        assert!(!same_value("token", "token "));
    }

    #[test]
    fn visible_window_keeps_cursor_in_view() {
        assert_eq!(visible_window("hello", 5, 10), ("hello".to_string(), 5));
        assert_eq!(
            visible_window("hello world", 11, 5),
            ("orld".to_string(), 4)
        );
        assert_eq!(
            visible_window("hello world", 0, 5),
            ("hello".to_string(), 0)
        );
        assert_eq!(visible_window("a\nb", 0, 5), ("a␤b".to_string(), 0));
        assert_eq!(visible_window("abc", 1, 0), (String::new(), 0));
    }

    #[test]
    fn create_form_visits_every_field() {
        let mut form = SecretForm::new_create();
        assert_eq!(form.focus, Focus::Name);
        form.focus_next();
        assert_eq!(form.focus, Focus::Description);
        form.focus_next();
        assert_eq!(form.focus, Focus::Key(0));
        form.focus_next();
        assert_eq!(form.focus, Focus::Value(0));
        form.focus_next();
        assert_eq!(form.focus, Focus::Name);
        form.focus_previous();
        assert_eq!(form.focus, Focus::Value(0));
    }

    #[test]
    fn edit_form_skips_the_name() {
        let mut form = SecretForm::new_edit("prod/db", "Main db", r#"{"user":"admin"}"#);
        assert!(form.kv_mode);
        assert_eq!(form.focus, Focus::Value(0));
        form.focus_next();
        assert_eq!(form.focus, Focus::Description);
        form.focus_previous();
        form.focus_previous();
        assert_eq!(form.focus, Focus::Key(0));
    }

    #[test]
    fn edit_form_opens_plain_text_as_plaintext() {
        let form = SecretForm::new_edit("token", "", "abc123");
        assert!(!form.kv_mode);
        assert_eq!(form.focus, Focus::Plaintext);
        assert_eq!(form.value().unwrap(), "abc123");
    }

    #[test]
    fn add_and_remove_rows() {
        let mut form = SecretForm::new_edit("s", "", r#"{"a":"1","b":"2"}"#);
        form.focus = Focus::Key(0);
        form.add_row();
        assert_eq!(form.focus, Focus::Key(1));
        assert_eq!(form.rows.len(), 3);
        assert!(form.rows[1].is_blank());

        form.remove_row();
        assert_eq!(form.rows.len(), 2);
        form.remove_row();
        form.remove_row();
        assert_eq!(form.rows.len(), 1);
        assert!(form.rows[0].is_blank());
        assert_eq!(form.focus, Focus::Key(0));
    }

    #[test]
    fn typing_goes_to_the_focused_field() {
        let mut form = SecretForm::new_create();
        form.active_input().unwrap().enter_char('n');
        form.focus = Focus::Key(0);
        form.active_input().unwrap().enter_char('k');
        form.focus = Focus::Value(0);
        form.active_input().unwrap().enter_char('v');
        assert_eq!(form.name.input, "n");
        assert_eq!(form.value().unwrap(), r#"{"k":"v"}"#);
    }

    #[test]
    fn toggle_mode_carries_the_value_both_ways() {
        let mut form = SecretForm::new_edit("s", "", r#"{"a":"1"}"#);
        form.toggle_mode().unwrap();
        assert!(!form.kv_mode);
        assert_eq!(form.focus, Focus::Plaintext);
        assert_eq!(form.plaintext.input, r#"{"a":"1"}"#);

        form.toggle_mode().unwrap();
        assert!(form.kv_mode);
        assert_eq!(form.focus, Focus::Key(0));
        assert_eq!(form.rows[0].value.input, "1");
    }

    #[test]
    fn toggle_mode_refuses_text_that_is_not_an_object() {
        let mut form = SecretForm::new_edit("s", "", "plain token");
        assert!(form.toggle_mode().is_err());
        assert!(!form.kv_mode);
    }

    #[test]
    fn toggle_mode_turns_empty_plaintext_into_one_blank_row() {
        let mut form = SecretForm::new_create();
        form.toggle_mode().unwrap();
        form.toggle_mode().unwrap();
        assert!(form.kv_mode);
        assert_eq!(form.rows.len(), 1);
    }

    #[test]
    fn editor_text_is_pretty_json_in_key_value_mode() {
        let form = SecretForm::new_edit("s", "", r#"{"a":"1"}"#);
        assert_eq!(form.editor_text().unwrap(), "{\n  \"a\": \"1\"\n}");
    }

    #[test]
    fn editor_result_stays_key_value_when_still_an_object() {
        let mut form = SecretForm::new_edit("s", "", r#"{"a":"1","b":"2"}"#);
        form.focus = Focus::Value(1);
        form.apply_editor_text("{\n  \"a\": \"9\"\n}");
        assert!(form.kv_mode);
        assert_eq!(form.focus, Focus::Key(0));
        assert_eq!(form.value().unwrap(), r#"{"a":"9"}"#);
    }

    #[test]
    fn editor_result_falls_back_to_plaintext() {
        let mut form = SecretForm::new_edit("s", "", r#"{"a":"1"}"#);
        form.apply_editor_text("line one\nline two");
        assert!(!form.kv_mode);
        assert_eq!(form.focus, Focus::Plaintext);
        assert!(form.active_input().is_none());
        assert_eq!(form.value().unwrap(), "line one\nline two");
    }

    #[test]
    fn empty_values_are_rejected() {
        assert!(SecretForm::new_create().value().is_err());
        let mut form = SecretForm::new_create();
        form.toggle_mode().unwrap();
        assert!(form.value().is_err());
    }

    #[test]
    fn a_form_has_no_version_until_a_value_is_read_for_it() {
        // A new secret has no version yet. For an edit, the version is set
        // by the code that reads the value from AWS.
        assert_eq!(SecretForm::new_create().version_id, None);
        assert_eq!(SecretForm::new_edit("s", "", "{}").version_id, None);
    }

    #[test]
    fn description_change_is_detected() {
        let mut form = SecretForm::new_edit("s", "old", "v");
        assert!(!form.description_changed());
        form.description.enter_char('!');
        assert!(form.description_changed());
    }
}
