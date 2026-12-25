//! Pasted text.
//!
//! The terminal hands a paste over in one piece (bracketed paste), so it
//! arrives here as text. It is never run as key presses: in a list a pasted
//! `a` must not open the add form, and a pasted line break must not confirm
//! anything.

use crate::app::{
    input::user_input::{InputMode, UserInput},
    secrets::form::Focus,
    App, Service,
};

/// What has the focus when text is pasted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// The filter box of the service on screen.
    Filter,
    /// The name in the add form of Parameter Store.
    AddName,
    /// The description in the add form of Parameter Store.
    AddDescription,
    /// The box that deletes a parameter.
    DeleteParameter,
    /// The box that deletes a secret.
    DeleteSecret,
    /// The name in the duplicate box.
    Duplicate,
    /// The name in the compare box.
    Compare,
    /// The field that filters the versions in the history view.
    HistoryFilter,
    /// The name or the description in the secret form.
    SecretField,
    /// A key, a value or the plaintext in the secret form.
    SecretValue,
    /// The plaintext in the secret form while it has several lines. Only
    /// the editor can change it.
    SecretLines,
    /// A list of parameters or secrets. It has no text field, but `/` and
    /// `a` open one.
    List,
    /// The list of data types, over the add form.
    DataTypes,
    /// The help page, the copy view or the history view.
    View,
    /// The name that confirms a save to production, in the review box.
    ReviewName,
    /// The review box without a name to type, the conflict box, or the
    /// question "Discard your change?".
    Review,
}

impl Target {
    /// Why nothing can be pasted here and what to do instead. `None` for a
    /// text field.
    fn refusal(self) -> Option<&'static str> {
        match self {
            Target::List => Some(
                "The pasted text was ignored. Press / to filter or a to add, then paste again.",
            ),
            Target::View => Some(
                "The pasted text was ignored. Back in the list, press / to filter or a to add, then paste again.",
            ),
            Target::Review => Some(
                "The pasted text was ignored. To change the value, press Ctrl-e and paste there.",
            ),
            Target::DataTypes => {
                Some("The pasted text was ignored. Choose a data type first, then paste again.")
            }
            Target::SecretLines => Some(
                "This value has several lines. Nothing was pasted. Press Ctrl-e to edit it in the editor.",
            ),
            _ => None,
        }
    }
}

/// Finds what has the focus, in the order in which `super::update` hands out
/// the keys: what is drawn on top comes first.
fn target(app: &App) -> Target {
    if app.show_help || app.copy_view {
        return Target::View;
    }
    if let Some(review) = &app.review {
        let name_field = review.needs_name() && review.conflict.is_none() && !review.discard_asked;
        return if name_field {
            Target::ReviewName
        } else {
            Target::Review
        };
    }
    if app.duplicate.is_some() {
        return Target::Duplicate;
    }
    if app.compare.is_some() {
        return Target::Compare;
    }
    if app.comparison.is_some() {
        return Target::View;
    }
    if let Some(history) = &app.history {
        return if history.filter_open {
            Target::HistoryFilter
        } else {
            Target::View
        };
    }
    // The copy menu takes letters as jumps, not as text.
    if app.copy_menu.is_some() {
        return Target::View;
    }

    match app.service {
        Service::SecretsManager => {
            if app.secrets.form.is_some() && app.discard_form_asked {
                // The question takes the next key; a paste is not an answer.
                Target::Review
            } else if let Some(form) = &app.secrets.form {
                match form.focus {
                    Focus::Name | Focus::Description => Target::SecretField,
                    Focus::Plaintext if form.plaintext_is_multiline() => Target::SecretLines,
                    Focus::Key(_) | Focus::Value(_) | Focus::Plaintext => Target::SecretValue,
                }
            } else if app.secrets.delete.open {
                Target::DeleteSecret
            } else if app.search.0 {
                Target::Filter
            } else {
                Target::List
            }
        }
        Service::ParameterStore => {
            let add_form = app.add_ps.0 || app.add_ps_desc.0;
            match app.input_mode {
                InputMode::Normal => Target::List,
                InputMode::Editing if app.search.0 => Target::Filter,
                InputMode::Editing if add_form && app.data_type_picker.is_some() => {
                    Target::DataTypes
                }
                InputMode::Editing if app.add_ps.0 => Target::AddName,
                InputMode::Editing if app.add_ps_desc.0 => Target::AddDescription,
                InputMode::Editing if app.delete_ps.0 => Target::DeleteParameter,
                InputMode::Editing => Target::View,
            }
        }
    }
}

/// The text field of a target, when it is one.
fn input_of(app: &mut App, target: Target) -> Option<&mut UserInput> {
    match target {
        Target::Filter => Some(&mut app.search.1),
        Target::AddName => Some(&mut app.add_ps.1),
        Target::AddDescription => Some(&mut app.add_ps_desc.1),
        Target::DeleteParameter => Some(&mut app.delete_ps.1),
        Target::DeleteSecret => Some(&mut app.secrets.delete.input),
        Target::Duplicate => app.duplicate.as_mut().map(|duplicate| &mut duplicate.input),
        Target::Compare => app.compare.as_mut().map(|compare| &mut compare.input),
        Target::HistoryFilter => app.history.as_mut().map(|history| &mut history.filter),
        Target::ReviewName => app.review.as_mut().map(|review| &mut review.typed),
        Target::SecretField | Target::SecretValue => app
            .secrets
            .form
            .as_mut()
            .and_then(|form| form.active_input()),
        Target::SecretLines | Target::List | Target::DataTypes | Target::View | Target::Review => {
            None
        }
    }
}

/// Why a pasted text can't go into a field of one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    SeveralLines,
    /// It has a tab or another character that a text field can't show.
    Hidden,
}

fn is_line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The pasted text as a field of one line takes it: without the line breaks
/// around it, which come along when a whole line is copied.
///
/// Text with a line break in the middle is refused, and so is a character
/// that would sit in the field without being seen. Nothing else is left out
/// or changed: a secret value must be exactly what was pasted.
fn one_line(text: &str) -> Result<&str, Problem> {
    let text = text.trim_matches(is_line_break);
    if text.contains(is_line_break) {
        Err(Problem::SeveralLines)
    } else if text.contains(char::is_control) {
        Err(Problem::Hidden)
    } else {
        Ok(text)
    }
}

/// Takes pasted text: into the text field that has the focus, at its
/// cursor. Where there is no text field the paste is ignored, and a message
/// says so and how to use the text.
pub fn update(app: &mut App, text: &str) {
    // An empty clipboard: nothing to do and nothing to say.
    if text.is_empty() {
        return;
    }

    let target = target(app);
    if let Some(refusal) = target.refusal() {
        app.set_error(refusal);
        return;
    }

    let text = match one_line(text) {
        Ok(text) => text,
        Err(Problem::SeveralLines) if target == Target::SecretValue => {
            app.set_error(
                "The pasted text has several lines. Nothing was pasted. Press Ctrl-e to open the editor for a value with several lines.",
            );
            return;
        }
        Err(Problem::SeveralLines) => {
            app.set_error(
                "The pasted text has several lines, and this field takes one line. Nothing was pasted.",
            );
            return;
        }
        Err(Problem::Hidden) => {
            app.set_error(
                "The pasted text has a tab or another character that this field can't show. Nothing was pasted.",
            );
            return;
        }
    };
    if text.is_empty() {
        return;
    }

    let Some(input) = input_of(app, target) else {
        return;
    };
    // The name in the add form starts as "/". A pasted name that brings its
    // own "/" takes its place, so that the result is not "//qa/my-app".
    if target == Target::AddName && input.input == "/" && text.starts_with('/') {
        input.submit_message();
    }
    input.insert_text(text);

    if target == Target::Filter {
        super::filter_changed(app);
    }
    if let (Target::HistoryFilter, Some(history)) = (target, app.history.as_mut()) {
        history.apply_filter();
    }
    // The pause before another account is asked starts again.
    if let (Target::Compare, Some(compare)) = (target, app.compare.as_mut()) {
        compare.touched();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        clipboard::COPIED,
        history::History,
        secrets::{form::SecretForm, SecretEntry},
        Args,
    };

    const IGNORED_IN_LIST: &str =
        "The pasted text was ignored. Press / to filter or a to add, then paste again.";
    const IGNORED_IN_VIEW: &str = "The pasted text was ignored. Back in the list, press / to filter or a to add, then paste again.";
    const SEVERAL_LINES: &str =
        "The pasted text has several lines, and this field takes one line. Nothing was pasted.";

    fn parameters() -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = ["/dev/app/env", "/qa/app/env", "/qa/web/env"]
            .map(String::from)
            .to_vec();
        app.set_ps_list();
        app.list_select(1);
        app
    }

    fn secrets() -> App {
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.secrets.set_entries(
            ["dev/app/db", "qa/app/db", "qa/web/token"]
                .map(|name| SecretEntry {
                    name: name.to_string(),
                    ..SecretEntry::default()
                })
                .to_vec(),
        );
        app.secrets.apply_filter("");
        app.list_select(1);
        app
    }

    fn secret_form(focus: Focus) -> App {
        let mut app = secrets();
        let mut form = SecretForm::new_create();
        form.focus = focus;
        app.secrets.form = Some(form);
        app.input_mode = InputMode::Editing;
        app
    }

    /// The message on screen, if there is one.
    fn message(app: &App) -> Option<&str> {
        app.status.as_ref().map(|status| status.text.as_str())
    }

    /// Every letter here is a command in a list, and the line break is Enter.
    const COMMANDS: &str = "aADCeHrvpyzm?/\tjl\n";

    #[test]
    fn a_paste_in_the_parameter_list_runs_no_command() {
        let mut app = parameters();
        update(&mut app, COMMANDS);

        assert_eq!(message(&app), Some(IGNORED_IN_LIST));
        assert!(app.status.as_ref().unwrap().is_error);
        // Nothing opened, nothing moved and nothing was started.
        assert!(!app.popup_open());
        assert!(!app.search.0);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert_eq!(app.selected_ps_name().unwrap(), "/qa/app/env");
        assert!(matches!(app.selected_tab, crate::app::SelectedTab::List));
        assert_eq!(app.service, Service::ParameterStore);
        assert!(app.mouse_enabled);
        assert!(app.loading.is_empty());
        assert!(!app.should_quit);
    }

    #[test]
    fn a_paste_in_the_secret_list_runs_no_command() {
        let mut app = secrets();
        update(&mut app, COMMANDS);

        assert_eq!(message(&app), Some(IGNORED_IN_LIST));
        assert!(!app.popup_open());
        assert!(!app.search.0);
        assert!(app.secrets.form.is_none());
        assert_eq!(app.secrets.selected_name().unwrap(), "qa/app/db");
        assert!(!app.secrets.plaintext_view);
        assert_eq!(app.service, Service::SecretsManager);
    }

    #[test]
    fn a_paste_in_a_view_without_a_text_field_is_ignored() {
        // The help page.
        let mut app = parameters();
        app.show_help = true;
        update(&mut app, "q");
        assert!(app.show_help);
        assert_eq!(message(&app), Some(IGNORED_IN_VIEW));

        // The copy view.
        let mut app = parameters();
        app.open_copy_view();
        update(&mut app, "zy\n");
        assert!(app.copy_view);
        assert_eq!(message(&app), Some(IGNORED_IN_VIEW));

        // The history view.
        let mut app = parameters();
        app.history = Some(History::new(Service::ParameterStore, "/qa/app/env", vec![]));
        COPIED.with(|copied| copied.borrow_mut().clear());
        update(&mut app, "qdgc");
        let history = app.history.as_ref().unwrap();
        assert!(history.show_chart);
        assert_eq!(message(&app), Some(IGNORED_IN_VIEW));
        // The pasted `c` did not copy the report.
        COPIED.with(|copied| assert!(copied.borrow().is_empty()));
    }

    #[test]
    fn a_paste_goes_into_the_parameter_filter_at_the_cursor() {
        let mut app = parameters();
        app.toggle_search();
        app.search.1 = UserInput::with_text("qa/env");
        app.search.1.character_index = 3;

        // The line break that came along with the copied line is left out.
        update(&mut app, "web/\n");
        assert_eq!(app.search.1.input, "qa/web/env");
        assert_eq!(app.search.1.character_index, 7);
        assert!(app.status.is_none());
        // The list is filtered again and starts from its first item.
        assert_eq!(app.parameter_stores.display_items, ["/qa/web/env"]);
        assert_eq!(app.selected_ps_name().unwrap(), "/qa/web/env");
        // The box stays open: the line break did not confirm it.
        assert!(app.search.0);
    }

    #[test]
    fn a_paste_goes_into_the_secret_filter() {
        let mut app = secrets();
        app.toggle_search();
        update(&mut app, "web\r\n");
        assert_eq!(app.search.1.input, "web");
        assert_eq!(app.secrets.display_items, ["qa/web/token"]);
        assert_eq!(app.secrets.selected_name().unwrap(), "qa/web/token");
        assert!(app.search.0);
    }

    #[test]
    fn a_paste_goes_into_the_field_of_the_add_form_that_has_the_focus() {
        let mut app = parameters();
        app.add_ps = (true, UserInput::with_text("/"));
        app.input_mode = InputMode::Editing;
        update(&mut app, "qa/new");
        assert_eq!(app.add_ps.1.input, "/qa/new");
        assert_eq!(app.add_ps_desc.1.input, "");

        app.add_ps.0 = false;
        app.add_ps_desc.0 = true;
        update(&mut app, "Settings of the new app");
        assert_eq!(app.add_ps_desc.1.input, "Settings of the new app");
        assert_eq!(app.add_ps.1.input, "/qa/new");
        // Still open, and nothing was added.
        assert!(app.add_ps_desc.0);
        assert!(app.status.is_none());
    }

    #[test]
    fn a_pasted_name_with_its_own_slash_replaces_the_starting_slash() {
        let mut app = parameters();
        app.add_ps = (true, UserInput::with_text("/"));
        app.input_mode = InputMode::Editing;
        update(&mut app, "/qa/new\n");
        assert_eq!(app.add_ps.1.input, "/qa/new");
        assert_eq!(app.add_ps.1.character_index, 7);

        // Once something is typed, a paste is only inserted.
        update(&mut app, "/more");
        assert_eq!(app.add_ps.1.input, "/qa/new/more");
    }

    #[test]
    fn a_paste_in_the_list_of_data_types_is_ignored() {
        let mut app = parameters();
        app.add_ps = (true, UserInput::with_text("/"));
        app.input_mode = InputMode::Editing;
        app.open_data_type_picker();
        update(&mut app, "integer\n");

        assert_eq!(
            message(&app),
            Some("The pasted text was ignored. Choose a data type first, then paste again.")
        );
        assert_eq!(app.data_type_picker, Some(0));
        assert_eq!(app.new_data_type(), "text");
        assert_eq!(app.add_ps.1.input, "/");
    }

    #[test]
    fn a_paste_goes_into_the_box_that_deletes_a_parameter() {
        let mut app = parameters();
        app.open_delete_parameter_box();
        update(&mut app, "/qa/app/env\n");
        assert_eq!(app.delete_ps.1.input, "/qa/app/env");
        // The pasted line break is not Enter: nothing was confirmed.
        assert!(app.delete_ps.0);
        assert!(app.status.is_none());
        assert_eq!(app.parameter_stores.items.len(), 3);
    }

    #[test]
    fn a_paste_goes_into_the_box_that_deletes_a_secret() {
        let mut app = secrets();
        app.secrets.delete.open = true;
        app.input_mode = InputMode::Editing;
        update(&mut app, "qa/app/db\n");
        assert_eq!(app.secrets.delete.input.input, "qa/app/db");
        assert!(app.secrets.delete.open);
        assert_eq!(app.secrets.entries.len(), 3);
    }

    #[test]
    fn a_paste_goes_into_the_duplicate_box() {
        let mut app = parameters();
        app.open_duplicate();
        let duplicate = app.duplicate.as_mut().unwrap();
        assert_eq!(duplicate.input.input, "/uat/app/env");
        duplicate.input = UserInput::with_text("");

        update(&mut app, "/prod/app/env\r");
        let duplicate = app.duplicate.as_ref().unwrap();
        assert_eq!(duplicate.input.input, "/prod/app/env");
        assert_eq!(duplicate.source, "/qa/app/env");
        assert!(app.status.is_none());
    }

    #[test]
    fn a_paste_goes_into_the_field_of_the_secret_form_that_has_the_focus() {
        let mut app = secret_form(Focus::Name);
        update(&mut app, "qa/app/new");
        app.secrets.form.as_mut().unwrap().focus = Focus::Description;
        update(&mut app, "Login of the new app");
        app.secrets.form.as_mut().unwrap().focus = Focus::Key(0);
        update(&mut app, "password");
        app.secrets.form.as_mut().unwrap().focus = Focus::Value(0);
        update(&mut app, "s3cr3t a?/D\n");

        let form = app.secrets.form.as_ref().unwrap();
        assert_eq!(form.name.input, "qa/app/new");
        assert_eq!(form.description.input, "Login of the new app");
        assert_eq!(form.value().unwrap(), r#"{"password":"s3cr3t a?/D"}"#);
        // The pasted line break did not move to the next field.
        assert_eq!(form.focus, Focus::Value(0));
        assert!(app.status.is_none());

        let mut app = secret_form(Focus::Plaintext);
        app.secrets.form.as_mut().unwrap().kv_mode = false;
        update(&mut app, "token-123");
        assert_eq!(
            app.secrets.form.as_ref().unwrap().value().unwrap(),
            "token-123"
        );
    }

    #[test]
    fn text_with_several_lines_is_not_put_into_a_field_of_one_line() {
        let mut app = parameters();
        app.toggle_search();
        app.search.1 = UserInput::with_text("qa");
        update(&mut app, "HOST=a\nPORT=1\n");
        assert_eq!(app.search.1.input, "qa");
        assert_eq!(message(&app), Some(SEVERAL_LINES));
        assert!(app.status.as_ref().unwrap().is_error);

        // The same in a name: the first line is not taken on its own.
        let mut app = secret_form(Focus::Name);
        update(&mut app, "qa/app/new\r\nqa/app/other");
        assert_eq!(app.secrets.form.as_ref().unwrap().name.input, "");
        assert_eq!(message(&app), Some(SEVERAL_LINES));

        let mut app = parameters();
        app.open_delete_parameter_box();
        update(&mut app, "/qa/app/env\r/qa/web/env");
        assert_eq!(app.delete_ps.1.input, "");
        assert_eq!(message(&app), Some(SEVERAL_LINES));
    }

    #[test]
    fn several_lines_for_a_secret_value_point_to_the_editor() {
        for focus in [Focus::Key(0), Focus::Value(0), Focus::Plaintext] {
            let mut app = secret_form(focus);
            app.secrets.form.as_mut().unwrap().kv_mode = focus != Focus::Plaintext;
            update(&mut app, "-----BEGIN KEY-----\nabc\n-----END KEY-----\n");

            let form = app.secrets.form.as_ref().unwrap();
            assert!(form.rows[0].is_blank());
            assert_eq!(form.plaintext.input, "");
            assert_eq!(
                message(&app),
                Some("The pasted text has several lines. Nothing was pasted. Press Ctrl-e to open the editor for a value with several lines.")
            );
        }
    }

    #[test]
    fn a_value_that_already_has_several_lines_takes_no_paste() {
        let mut app = secrets();
        let mut form = SecretForm::new_edit("qa/app/db", "", "line one\nline two");
        form.focus = Focus::Plaintext;
        app.secrets.form = Some(form);

        update(&mut app, "more");
        assert_eq!(
            app.secrets.form.as_ref().unwrap().plaintext.input,
            "line one\nline two"
        );
        assert_eq!(
            message(&app),
            Some("This value has several lines. Nothing was pasted. Press Ctrl-e to edit it in the editor.")
        );
    }

    #[test]
    fn a_tab_or_another_hidden_character_is_not_put_into_a_field() {
        for pasted in ["user\tname", "\tindented", "bell\u{7}", "esc\u{1b}[31m"] {
            let mut app = secret_form(Focus::Value(0));
            update(&mut app, pasted);
            assert!(app.secrets.form.as_ref().unwrap().rows[0].is_blank());
            assert_eq!(
                message(&app),
                Some("The pasted text has a tab or another character that this field can't show. Nothing was pasted.")
            );
        }
    }

    #[test]
    fn an_empty_paste_does_nothing_and_says_nothing() {
        let mut app = parameters();
        update(&mut app, "");
        assert!(app.status.is_none());

        // Only line breaks: nothing to put into the field.
        app.toggle_search();
        app.search.1 = UserInput::with_text("web");
        app.set_ps_list();
        app.list_select(0);
        update(&mut app, "\r\n\n");
        assert_eq!(app.search.1.input, "web");
        assert!(app.status.is_none());
    }

    #[test]
    fn line_breaks_around_the_text_are_left_out_and_the_rest_is_kept_as_it_is() {
        assert_eq!(one_line("name\n"), Ok("name"));
        assert_eq!(one_line("name\r\n"), Ok("name"));
        assert_eq!(one_line("\nname\r"), Ok("name"));
        assert_eq!(one_line("name\u{2028}"), Ok("name"));
        // Spaces are part of the text, also at its ends.
        assert_eq!(one_line("  two words \n"), Ok("  two words "));
        assert_eq!(one_line("é → ñ"), Ok("é → ñ"));
        assert_eq!(one_line("\n\n"), Ok(""));

        assert_eq!(one_line("a\nb"), Err(Problem::SeveralLines));
        assert_eq!(one_line("a\rb\n"), Err(Problem::SeveralLines));
        assert_eq!(one_line("a\u{2029}b"), Err(Problem::SeveralLines));
        assert_eq!(one_line("a\tb"), Err(Problem::Hidden));
    }

    #[test]
    fn what_is_on_top_takes_the_paste_as_it_takes_the_keys() {
        // The help page over the history view, over a list.
        let mut app = parameters();
        assert_eq!(target(&app), Target::List);
        app.history = Some(History::new(Service::ParameterStore, "/qa/app/env", vec![]));
        assert_eq!(target(&app), Target::View);
        app.show_help = true;
        assert_eq!(target(&app), Target::View);

        // The duplicate box, also with a filter set under it.
        let mut app = parameters();
        app.toggle_search();
        assert_eq!(target(&app), Target::Filter);
        app.toggle_search();
        app.open_duplicate();
        assert_eq!(target(&app), Target::Duplicate);

        // The compare box takes text; the compare view does not.
        let mut app = parameters();
        app.open_compare(vec![]);
        assert_eq!(target(&app), Target::Compare);
        update(&mut app, "/prod/app/env\n");
        let compare = app.compare.as_ref().unwrap();
        assert_eq!(compare.name(), "/uat/app/env/prod/app/env");
        assert!(app.status.is_none());
        app.compare = None;
        app.comparison = Some(crate::app::compare::fake::comparison(
            Service::ParameterStore,
            "A=1",
            "A=2",
        ));
        assert_eq!(target(&app), Target::View);
        update(&mut app, "sry");
        assert_eq!(message(&app), Some(IGNORED_IN_VIEW));
        assert!(!app.comparison.as_ref().unwrap().show_same);

        // The boxes of Parameter Store.
        let mut app = parameters();
        app.open_delete_parameter_box();
        assert_eq!(target(&app), Target::DeleteParameter);
        app.close_delete_parameter_box();
        app.add_ps_desc.0 = true;
        app.input_mode = InputMode::Editing;
        assert_eq!(target(&app), Target::AddDescription);

        // The secret form comes before the box that deletes a secret.
        let mut app = secret_form(Focus::Description);
        app.secrets.delete.open = true;
        assert_eq!(target(&app), Target::SecretField);
        app.secrets.form = None;
        assert_eq!(target(&app), Target::DeleteSecret);
    }

    use crate::app::save::{
        fake::{edit, FakeAws},
        Review,
    };

    const IGNORED_IN_REVIEW: &str =
        "The pasted text was ignored. To change the value, press Ctrl-e and paste there.";

    fn reviewing(production: bool) -> (App, FakeAws) {
        let mut app = parameters();
        let fake = FakeAws::holding("A=1", 3);
        let mut input = edit(&fake, "/qa/app/env", "A=1", 3, "A=2");
        input.production = production;
        app.review = Some(Review::new(input));
        (app, fake)
    }

    #[test]
    fn a_paste_into_the_review_box_goes_only_into_the_name_that_confirms() {
        // No name to type: the paste is ignored, with a message.
        let (mut app, fake) = reviewing(false);
        update(&mut app, "y\n");
        assert_eq!(message(&app), Some(IGNORED_IN_REVIEW));
        assert!(app.review.is_some());
        assert!(fake.calls().is_empty());

        // On production the name can be pasted. Its line break saves nothing.
        let (mut app, fake) = reviewing(true);
        update(&mut app, "/qa/app/env\n");
        assert_eq!(app.review.as_ref().unwrap().typed.input, "/qa/app/env");
        assert!(app.status.is_none());
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn a_paste_is_no_answer_to_a_question_and_no_key_of_the_conflict_box() {
        // "y" pasted over "Discard your change?" discards nothing.
        let (mut app, _) = reviewing(true);
        app.review.as_mut().unwrap().discard_asked = true;
        update(&mut app, "y");
        assert_eq!(message(&app), Some(IGNORED_IN_REVIEW));
        assert!(app.review.is_some());
        assert_eq!(app.review.as_ref().unwrap().typed.input, "");

        // "o" pasted into the conflict box overwrites nothing.
        let (mut app, fake) = reviewing(true);
        fake.colleague_saves("A=5", "maya.rivera");
        let mut tui = crate::tui::Tui::headless();
        let enter = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        );
        app.review.as_mut().unwrap().typed = UserInput::with_text("/qa/app/env");
        crate::update::update(&mut app, enter, &mut tui).await;
        assert!(app.review.as_ref().unwrap().conflict.is_some());
        update(&mut app, "o");
        assert_eq!(message(&app), Some(IGNORED_IN_REVIEW));
        assert!(app.review.as_ref().unwrap().conflict.is_some());

        // The same over the question of the secret form.
        let mut app = secrets();
        app.secrets.form = Some(SecretForm::new_edit("qa/app/db", "", "old"));
        app.discard_form_asked = true;
        update(&mut app, "y");
        assert_eq!(message(&app), Some(IGNORED_IN_REVIEW));
        assert!(app.secrets.form.is_some());
        assert_eq!(app.secrets.form.as_ref().unwrap().plaintext.input, "old");
    }

    #[test]
    fn a_paste_goes_into_the_filter_of_the_history_view() {
        use crate::app::history::HistoryEntry;

        let entry = |label: &str, value: &str| HistoryEntry {
            id: String::new(),
            label: label.to_string(),
            date: String::new(),
            user: None,
            tags: vec![],
            is_current: label == "v2",
            details: vec![],
            value: Ok(value.to_string()),
        };
        let mut app = parameters();
        app.history = Some(History::new(
            Service::ParameterStore,
            "/qa/app/env",
            vec![entry("v2", "A=1\nDB_HOST=x"), entry("v1", "A=1")],
        ));

        // While the field is closed the view ignores a paste.
        update(&mut app, "DB_HOST");
        assert_eq!(message(&app), Some(IGNORED_IN_VIEW));
        assert_eq!(app.history.as_ref().unwrap().filter.input, "");
        app.status = None;

        app.history.as_mut().unwrap().open_filter();
        update(&mut app, "DB_HOST\n");
        let history = app.history.as_ref().unwrap();
        assert_eq!(history.filter.input, "DB_HOST");
        // The list is filtered at once.
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.entries[0].label, "v2");
        assert!(app.status.is_none());

        // Several lines are not a text for this field.
        update(&mut app, "A\nB");
        assert_eq!(app.history.as_ref().unwrap().filter.input, "DB_HOST");
        assert!(app.status.as_ref().unwrap().is_error);
    }

    #[test]
    fn a_paste_into_the_copy_menu_is_ignored_and_copies_nothing() {
        let mut app = parameters();
        app.list_select(1);
        app.open_copy_menu();
        COPIED.with(|copied| copied.borrow_mut().clear());
        update(&mut app, "jj\n");
        assert_eq!(message(&app), Some(IGNORED_IN_VIEW));
        let menu = app.copy_menu.as_ref().unwrap();
        assert_eq!(menu.state.selected(), Some(0));
        assert_eq!(menu.typed, "");
        COPIED.with(|copied| assert!(copied.borrow().is_empty()));
    }
}
