//! The copy menu: `c` on a parameter or a secret offers what can be copied
//! from it: its name, its ARN, its whole value, or the value of one key.

use ratatui::widgets::ListState;

use crate::app::{lines_text, pairs, App, Service};

/// One thing the menu can copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Name,
    /// `None` when AWS did not say the ARN.
    Arn(Option<String>),
    /// The whole value, as it was when the menu opened. The menu copies
    /// this text and not what the list has selected at that moment: a
    /// reload can end while the menu is open, and move the cursor.
    Value(String),
    /// The value of one key, when the value reads as keys and values.
    Key(pairs::Pair),
}

/// The open copy menu.
#[derive(Debug, Clone)]
pub struct CopyMenu {
    pub service: Service,
    /// The parameter or secret that the menu is about.
    pub name: String,
    pub choices: Vec<Choice>,
    pub state: ListState,
    /// The first letters of a key, typed to jump to it.
    pub typed: String,
    /// Why the value and its keys are not offered, and what to do about it.
    pub note: Option<String>,
    /// The typed letters with which no key starts, to say so.
    pub miss: Option<String>,
}

impl CopyMenu {
    /// A menu for the item `name`. `value` is its value as it is in memory,
    /// or the reason why it can't be copied.
    pub fn new(
        service: Service,
        name: &str,
        arn: Option<String>,
        value: Result<String, String>,
    ) -> Self {
        let mut choices = vec![Choice::Name, Choice::Arn(arn)];
        let note = match value {
            Ok(text) => {
                choices.push(Choice::Value(text.clone()));
                if let Some((_, found)) = pairs::read_pairs(&text) {
                    choices.extend(found.into_iter().map(Choice::Key));
                }
                None
            }
            Err(reason) => Some(reason),
        };
        Self {
            service,
            name: name.to_string(),
            choices,
            state: ListState::default().with_selected(Some(0)),
            typed: String::new(),
            note,
            miss: None,
        }
    }

    pub fn selected(&self) -> Option<&Choice> {
        self.state.selected().and_then(|i| self.choices.get(i))
    }

    /// How many keys the menu offers.
    pub fn keys(&self) -> usize {
        self.choices
            .iter()
            .filter(|choice| matches!(choice, Choice::Key(_)))
            .count()
    }

    /// Moves the cursor by `delta` rows and stops at both ends. The typed
    /// letters are forgotten: the next ones start a new jump.
    pub fn move_by(&mut self, delta: isize) {
        let last = self.choices.len().saturating_sub(1);
        let at = self.state.selected().unwrap_or(0);
        self.state
            .select(Some(at.saturating_add_signed(delta).min(last)));
        self.typed.clear();
        self.miss = None;
    }

    /// The place of the first key that starts with `letters`, without
    /// regard to upper and lower case.
    fn key_starting_with(&self, letters: &str) -> Option<usize> {
        let letters = letters.to_lowercase();
        self.choices.iter().position(|choice| match choice {
            Choice::Key(pair) => pair.key.to_lowercase().starts_with(&letters),
            _ => false,
        })
    }

    /// Would `letter`, after the letters typed so far, lead to a key? Asked
    /// for j and k, which move the cursor when they do not.
    pub fn leads_to_key(&self, letter: char) -> bool {
        if self.typed.is_empty() {
            return false;
        }
        let mut letters = self.typed.clone();
        letters.push(letter);
        self.key_starting_with(&letters).is_some()
    }

    /// A letter was typed: the cursor jumps to the first key that starts
    /// with all the letters typed so far. A letter that leads to no key is
    /// not taken, and the menu says so.
    pub fn type_letter(&mut self, letter: char) {
        let mut letters = self.typed.clone();
        letters.push(letter);
        match self.key_starting_with(&letters) {
            Some(index) => {
                self.state.select(Some(index));
                self.typed = letters;
                self.miss = None;
            }
            None => self.miss = Some(letters),
        }
    }

    /// Backspace: takes the last typed letter back.
    pub fn untype(&mut self) {
        self.miss = None;
        if self.typed.pop().is_some() && !self.typed.is_empty() {
            if let Some(index) = self.key_starting_with(&self.typed) {
                self.state.select(Some(index));
            }
        }
    }
}

impl App {
    /// The ARN of the selected parameter or secret, when AWS said it.
    fn selected_arn(&self) -> Option<String> {
        let name = self.selected_name()?;
        match self.service {
            Service::ParameterStore => {
                let stores = &self.parameter_stores;
                stores
                    .ps_values
                    .iter()
                    .find(|value| value.name.as_deref() == Some(name.as_str()))
                    .and_then(|value| value.arn.clone())
                    // A parameter whose value could not be read still has
                    // its ARN in the list.
                    .or_else(|| {
                        stores
                            .ps_metadata
                            .iter()
                            .find(|metadata| metadata.name.as_deref() == Some(name.as_str()))
                            .and_then(|metadata| metadata.arn.clone())
                    })
            }
            Service::SecretsManager => self.secrets.entry(&name).and_then(|e| e.arn.clone()),
        }
    }

    /// `c`: opens the copy menu for the selected parameter or secret. It
    /// works on the value in memory, as `y` does: nothing is asked of AWS.
    pub fn open_copy_menu(&mut self) {
        let Some(name) = self.selected_name() else {
            self.set_error("Select an item first.");
            return;
        };
        let value = match self.service {
            Service::ParameterStore => self.selected_value_text().map_err(|_| {
                String::from("The value could not be read. Press Esc, then r to try again.")
            }),
            Service::SecretsManager => match self.secrets.selected_value() {
                Some(value) if value.is_binary => Err(String::from(
                    "The value is binary. It can't be copied here.",
                )),
                Some(value) => Ok(value.text.clone()),
                None => Err(String::from(
                    "The value is hidden. To copy it or one of its keys, press Esc, then v, then c.",
                )),
            },
        };
        self.copy_menu = Some(CopyMenu::new(
            self.service,
            &name,
            self.selected_arn(),
            value,
        ));
    }

    /// Enter in the copy menu: copies what the cursor is on, says what was
    /// copied and closes the menu. The message never holds the value.
    pub fn copy_from_menu(&mut self) {
        let Some(menu) = self.copy_menu.as_ref() else {
            return;
        };
        let Some(choice) = menu.selected().cloned() else {
            return;
        };
        let name = menu.name.clone();
        match choice {
            Choice::Name => self.copy_named(&name, &format!("the name `{name}`")),
            Choice::Arn(Some(arn)) => self.copy_named(&arn, &format!("the ARN of `{name}`")),
            // The menu stays open: another row can still be copied.
            Choice::Arn(None) => {
                self.set_error(format!(
                    "AWS did not say the ARN of `{name}`. Press Esc, then r to read the list again."
                ));
                return;
            }
            Choice::Value(text) => {
                let size = lines_text(text.lines().count());
                self.copy_named(&text, &format!("the whole value of `{name}` ({size})"));
            }
            Choice::Key(pair) => self.copy_named(
                &pair.value,
                &format!("the value of the key {} of `{name}`", short_key(&pair.key)),
            ),
        }
        self.copy_menu = None;
    }
}

/// A key as a message shows it: a very long one is cut.
pub fn short_key(key: &str) -> String {
    const LONGEST: usize = 40;
    if key.chars().count() <= LONGEST {
        key.to_string()
    } else {
        let start: String = key.chars().take(LONGEST).collect();
        format!("{start}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        aws::parameter_store::ParameterStoreMetadata,
        clipboard::COPIED,
        secrets::{SecretEntry, SecretValue},
        Args,
    };

    const ENV: &str = "# shop\nDB_HOST=db.example.com\nDB_PORT=5432\nkafka=k1\n";
    const ARN: &str = "arn:aws:ssm:us-east-1:123456789012:parameter/dev/shop/env";

    fn parameter(value: &str) -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/dev/shop/env".into()];
        app.parameter_stores.ps_values = vec![ParameterStoreMetadata {
            name: Some("/dev/shop/env".into()),
            arn: Some(ARN.into()),
            value: Some(value.into()),
            last_modified_date: None,
            version: 3,
            store_type: None,
        }];
        app.set_ps_list();
        app.list_select(0);
        app
    }

    fn secret(value: Option<SecretValue>) -> App {
        let mut app = App::new(Args {
            service: Service::SecretsManager,
            ..Args::default()
        });
        app.secrets.set_entries(vec![SecretEntry {
            name: "dev/shop/db".into(),
            arn: Some("arn:aws:secretsmanager:us-east-1:1:secret:dev/shop/db-AbCdEf".into()),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.list_select(0);
        if let Some(value) = value {
            app.secrets.values.insert("dev/shop/db".into(), value);
        }
        app
    }

    fn copied() -> Vec<String> {
        COPIED.with(|copied| copied.borrow().clone())
    }

    fn message(app: &App) -> &str {
        app.status
            .as_ref()
            .map_or("", |status| status.text.as_str())
    }

    #[test]
    fn the_menu_offers_the_name_the_arn_the_value_and_each_key() {
        let mut app = parameter(ENV);
        app.open_copy_menu();
        let menu = app.copy_menu.as_ref().unwrap();
        assert_eq!(menu.name, "/dev/shop/env");
        assert_eq!(menu.choices.len(), 6);
        assert_eq!(menu.choices[0], Choice::Name);
        assert_eq!(menu.choices[1], Choice::Arn(Some(ARN.into())));
        assert_eq!(menu.choices[2], Choice::Value(ENV.into()));
        assert_eq!(menu.keys(), 3);
        assert_eq!(menu.note, None);
        assert_eq!(menu.selected(), Some(&Choice::Name));
    }

    #[test]
    fn a_value_without_keys_offers_no_key() {
        let mut app = parameter("just a text\nwith two lines");
        app.open_copy_menu();
        let menu = app.copy_menu.as_ref().unwrap();
        assert_eq!(menu.choices.len(), 3);
        assert_eq!(menu.keys(), 0);
    }

    #[test]
    fn each_choice_copies_its_text_and_says_what_it_was() {
        COPIED.with(|copied| copied.borrow_mut().clear());
        let mut app = parameter(ENV);

        app.open_copy_menu();
        app.copy_from_menu();
        assert!(app.copy_menu.is_none());
        assert_eq!(
            message(&app),
            "Copied the name `/dev/shop/env` to the clipboard."
        );

        app.open_copy_menu();
        app.copy_menu.as_mut().unwrap().move_by(1);
        app.copy_from_menu();
        assert_eq!(
            message(&app),
            "Copied the ARN of `/dev/shop/env` to the clipboard."
        );

        app.open_copy_menu();
        app.copy_menu.as_mut().unwrap().move_by(2);
        app.copy_from_menu();
        assert_eq!(
            message(&app),
            "Copied the whole value of `/dev/shop/env` (4 lines) to the clipboard."
        );

        app.open_copy_menu();
        app.copy_menu.as_mut().unwrap().move_by(4);
        app.copy_from_menu();
        assert_eq!(
            message(&app),
            "Copied the value of the key DB_PORT of `/dev/shop/env` to the clipboard."
        );
        assert_eq!(copied(), ["/dev/shop/env", ARN, ENV, "5432"]);
    }

    #[test]
    fn the_menu_copies_from_the_item_it_was_opened_for() {
        COPIED.with(|copied| copied.borrow_mut().clear());
        let mut app = parameter(ENV);
        app.open_copy_menu();

        // A reload ends while the menu is open: a colleague deleted the
        // parameter, and the cursor is now on another one.
        app.parameter_stores.items = vec!["/dev/shop/other".into()];
        app.parameter_stores.ps_values[0].name = Some("/dev/shop/other".into());
        app.parameter_stores.ps_values[0].value = Some("OTHER=1".into());
        app.set_ps_list();
        assert_eq!(app.selected_name().as_deref(), Some("/dev/shop/other"));

        app.copy_menu.as_mut().unwrap().move_by(2);
        app.copy_from_menu();
        assert_eq!(copied(), [ENV]);
        assert_eq!(
            message(&app),
            "Copied the whole value of `/dev/shop/env` (4 lines) to the clipboard."
        );

        // The same for a secret whose value changed in memory.
        COPIED.with(|copied| copied.borrow_mut().clear());
        let mut app = secret(Some(SecretValue {
            text: r#"{"user":"admin"}"#.into(),
            ..SecretValue::default()
        }));
        app.open_copy_menu();
        app.secrets.values.get_mut("dev/shop/db").unwrap().text = "new".into();
        app.copy_menu.as_mut().unwrap().move_by(2);
        app.copy_from_menu();
        assert_eq!(copied(), [r#"{"user":"admin"}"#]);
    }

    #[test]
    fn the_message_never_holds_the_copied_value() {
        COPIED.with(|copied| copied.borrow_mut().clear());
        let mut app = secret(Some(SecretValue {
            text: r#"{"password":"hunter2","user":"admin"}"#.into(),
            ..SecretValue::default()
        }));
        app.open_copy_menu();
        app.copy_menu.as_mut().unwrap().type_letter('p');
        app.copy_from_menu();
        assert_eq!(copied(), ["hunter2"]);
        assert_eq!(
            message(&app),
            "Copied the value of the key password of `dev/shop/db` to the clipboard."
        );
        assert!(!message(&app).contains("hunter2"));
    }

    #[test]
    fn a_hidden_secret_offers_the_name_and_the_arn_and_says_to_press_v() {
        let mut app = secret(None);
        app.open_copy_menu();
        let menu = app.copy_menu.as_ref().unwrap();
        assert_eq!(menu.choices.len(), 2);
        assert!(matches!(menu.choices[1], Choice::Arn(Some(_))));
        assert_eq!(
            menu.note.as_deref(),
            Some("The value is hidden. To copy it or one of its keys, press Esc, then v, then c.")
        );
    }

    #[test]
    fn a_binary_secret_and_an_unread_parameter_say_why_there_is_no_value() {
        let mut app = secret(Some(SecretValue {
            is_binary: true,
            ..SecretValue::default()
        }));
        app.open_copy_menu();
        let menu = app.copy_menu.as_ref().unwrap();
        assert_eq!(menu.choices.len(), 2);
        assert_eq!(
            menu.note.as_deref(),
            Some("The value is binary. It can't be copied here.")
        );

        let mut app = parameter("x");
        app.parameter_stores.ps_values.clear();
        app.parameter_stores
            .unread
            .insert("/dev/shop/env".into(), "AccessDenied".into());
        app.open_copy_menu();
        let menu = app.copy_menu.as_ref().unwrap();
        assert_eq!(menu.choices, [Choice::Name, Choice::Arn(None)]);
        assert_eq!(
            menu.note.as_deref(),
            Some("The value could not be read. Press Esc, then r to try again.")
        );

        // Without an ARN the menu stays open and says what to do.
        app.copy_menu.as_mut().unwrap().move_by(1);
        app.copy_from_menu();
        assert!(app.copy_menu.is_some());
        assert_eq!(
            message(&app),
            "AWS did not say the ARN of `/dev/shop/env`. Press Esc, then r to read the list again."
        );
    }

    #[test]
    fn without_a_selected_item_no_menu_opens() {
        let mut app = App::new(Args::default());
        app.open_copy_menu();
        assert!(app.copy_menu.is_none());
        assert_eq!(message(&app), "Select an item first.");
    }

    #[test]
    fn typed_letters_jump_to_the_first_key_that_starts_with_them() {
        let mut app = parameter(ENV);
        app.open_copy_menu();
        let menu = app.copy_menu.as_mut().unwrap();
        let key = |menu: &CopyMenu| match menu.selected() {
            Some(Choice::Key(pair)) => pair.key.clone(),
            other => format!("{other:?}"),
        };

        // Upper and lower case are the same.
        menu.type_letter('d');
        assert_eq!(key(menu), "DB_HOST");
        for letter in "b_p".chars() {
            menu.type_letter(letter);
        }
        assert_eq!(
            (key(menu).as_str(), menu.typed.as_str()),
            ("DB_PORT", "db_p")
        );

        // A letter that leads nowhere is not taken.
        menu.type_letter('x');
        assert_eq!(
            (key(menu).as_str(), menu.typed.as_str()),
            ("DB_PORT", "db_p")
        );
        assert_eq!(menu.miss.as_deref(), Some("db_px"));

        // Backspace goes back to the first key with the letters left.
        menu.untype();
        assert_eq!(
            (key(menu).as_str(), menu.typed.as_str()),
            ("DB_HOST", "db_")
        );
        assert_eq!(menu.miss, None);

        // Moving forgets the letters, so the next ones start again.
        menu.move_by(1);
        assert_eq!(menu.typed, "");
        menu.type_letter('K');
        assert_eq!(key(menu), "kafka");

        // The cursor stops at both ends.
        menu.move_by(10);
        assert_eq!(key(menu), "kafka");
        menu.move_by(-10);
        assert_eq!(menu.selected(), Some(&Choice::Name));
    }

    #[test]
    fn a_very_long_key_is_cut_in_the_message() {
        assert_eq!(short_key("DB_HOST"), "DB_HOST");
        let long = "K".repeat(60);
        assert_eq!(short_key(&long).chars().count(), 41);
    }
}
