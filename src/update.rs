use aws_sdk_ssm::types::ParameterType;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::input::user_input::{InputMode, UserInput};
use crate::app::Service;
use crate::app::{App, SelectedTab};
use crate::tui::Tui;

mod compare;
mod copy_menu;
mod history;
pub mod mouse;
pub mod paste;
mod save;
mod secrets;

/// Does this key type the character `c`? Not with Ctrl or Alt held: those
/// are shortcuts, and their letter must never end up in a text field.
fn types_text(c: char, modifiers: KeyModifiers, windows: bool) -> bool {
    let ctrl = modifiers.contains(KeyModifiers::CONTROL);
    let alt = modifiers.contains(KeyModifiers::ALT);
    match (ctrl, alt) {
        (false, false) => true,
        // Windows reports the AltGr key as Ctrl and Alt together. On many
        // keyboards AltGr is the only way to type @, { or \, so a character
        // that is not a plain letter or digit is still text there.
        (true, true) => windows && !c.is_ascii_alphanumeric(),
        _ => false,
    }
}

/// Applies a text-editing key to an input. Returns false for any other key.
pub(crate) fn edit_input(input: &mut UserInput, key_event: KeyEvent) -> bool {
    match key_event.code {
        KeyCode::Char(c) if types_text(c, key_event.modifiers, cfg!(windows)) => {
            input.enter_char(c)
        }
        KeyCode::Backspace => input.delete_char(),
        KeyCode::Left => input.move_cursor_left(),
        KeyCode::Right => input.move_cursor_right(),
        KeyCode::Home => input.move_cursor_home(),
        KeyCode::End => input.move_cursor_end(),
        _ => return false,
    }
    true
}

/// The filter text changed: the list of the service on screen is filtered
/// again and starts from its first item.
pub(crate) fn filter_changed(app: &mut App) {
    // Another item comes on screen, and the filter text is looked for in
    // its value from the first place on.
    app.reset_details_scroll();
    match app.service {
        Service::ParameterStore => {
            app.parameter_stores.state.select(Some(0));
            app.set_ps_list();
        }
        Service::SecretsManager => {
            app.secrets.apply_filter(&app.search.1.input);
            if !app.secrets.display_items.is_empty() {
                app.secrets.state.select(Some(0));
            }
        }
    }
}

/// The keys that the list of parameters and the list of secrets share:
/// jumps, the order, the filter and the copy menu. Returns false for any
/// other key.
///
/// The jumps go to the panel that has the focus, as j and k do: the list,
/// or the value after l or a click on it.
pub(crate) fn list_keys(app: &mut App, key_event: KeyEvent) -> bool {
    // A letter with Ctrl or Alt held is another shortcut, or none.
    let plain = !key_event
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    if !plain {
        return false;
    }
    let value = matches!(app.selected_tab, SelectedTab::Details);
    match key_event.code {
        // Esc takes the filter off before it does anything else here.
        KeyCode::Esc => return app.clear_filter(),
        KeyCode::Char('g') | KeyCode::Home if value => app.scroll_details_to(0),
        KeyCode::Char('G') | KeyCode::End if value => app.scroll_details_to(usize::MAX),
        KeyCode::PageDown if value => app.page_details(1),
        KeyCode::PageUp if value => app.page_details(-1),
        KeyCode::Char('g') | KeyCode::Home => app.list_first(),
        KeyCode::Char('G') | KeyCode::End => app.list_last(),
        KeyCode::PageDown => app.list_page(1),
        KeyCode::PageUp => app.list_page(-1),
        KeyCode::Char('s') | KeyCode::Char('S') => app.toggle_sort(),
        KeyCode::Char('n') => app.next_match(true),
        KeyCode::Char('N') => app.next_match(false),
        // A capital C compares.
        KeyCode::Char('c') => app.open_copy_menu(),
        _ => return false,
    }
    true
}

/// `e` on a parameter. It is read from AWS first, so the editor starts from
/// the value as it is now and the save sends the settings as they are now.
/// Then its value opens in `$EDITOR`. When it changed, the review box opens
/// on the change; nothing is written before Enter is pressed there.
async fn open_editor(app: &mut App, tui: &mut Tui) {
    if app.refuse_write() || app.selected_ps_name().is_none() {
        return;
    }

    tui.draw_busy(app, "Reading parameter");
    let current = match app.read_selected_parameter().await {
        Ok(Some(current)) => current,
        Ok(None) => return,
        // The editor does not open for a parameter that could not be read:
        // there would be nothing safe to save.
        Err(err) => {
            app.set_error(err);
            return;
        }
    };

    let _ = tui.init_vim();
    let edited = current.edit();
    let _ = tui.exit_vim();

    let value = match edited {
        Ok(Some(value)) => value,
        Ok(None) => return,
        Err(err) => {
            app.set_error(err);
            return;
        }
    };

    app.review_parameter_edit(current, value);
}

/// Why the add form can't add its parameter as it is now: the name is empty
/// or already exists, or AWS is known to refuse the settings (a data type
/// that needs another tier or another type).
fn add_parameter_problem(app: &App) -> Option<String> {
    app.check_new_name(&app.add_ps.1.input)
        .problem("parameter")
        .or_else(|| app.add_settings_problem())
}

/// Enter in the add form. A parameter with the data type text or json starts
/// as `{}`, to be filled in with Ctrl-e in the review box or with `e` later.
/// Any other data type is checked by AWS, so its first value is asked for in
/// the editor first. Then the review box opens; nothing is added before
/// Enter is pressed there.
async fn add_parameter(app: &mut App, tui: &mut Tui) {
    if app.refuse_write() {
        return;
    }
    // A form that can't be added is refused here, before the editor opens
    // and before AWS is asked.
    if let Some(problem) = add_parameter_problem(app) {
        app.set_error(problem);
        return;
    }
    let data_type = app.new_data_type();

    // The value of a try that AWS refused for its name is used again.
    let first_value = if let Some(kept) = app.add_value.take() {
        kept
    } else if crate::app::aws::parameter_store::starts_empty(data_type) {
        String::from("{}")
    } else {
        let _ = tui.init_vim();
        let typed = crate::app::editor::edit_text("", "txt");
        let _ = tui.exit_vim();

        match typed {
            Ok(text) if !text.trim().is_empty() => text.trim().to_string(),
            Ok(_) => {
                app.set_error(format!(
                    "The data type {data_type} needs a value. Nothing was added."
                ));
                return;
            }
            Err(err) => {
                app.set_error(format!("Could not open the editor. {err}"));
                return;
            }
        }
    };

    app.add(first_value).await;
}

fn help_keys(app: &mut App, key_event: KeyEvent) {
    match key_event.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') => app.close_help(),
        KeyCode::Down | KeyCode::Char('j') => app.scroll_help(1),
        KeyCode::Up | KeyCode::Char('k') => app.scroll_help(-1),
        KeyCode::PageDown | KeyCode::Char(' ') => app.scroll_help(10),
        KeyCode::PageUp => app.scroll_help(-10),
        _ => {}
    }
}

/// Keys of the duplicate box.
async fn duplicate_keys(app: &mut App, key_event: KeyEvent, tui: &mut Tui) {
    let Some(duplicate) = app.duplicate.as_mut() else {
        return;
    };
    match key_event.code {
        KeyCode::Esc => app.duplicate = None,
        KeyCode::Enter => {
            if app.duplicate_problem().is_none() {
                tui.draw_busy(app, "Duplicating");
            }
            app.duplicate_selected().await;
        }
        // The account that the copy goes to: this one, then each other
        // profile.
        KeyCode::Char('p') | KeyCode::Char('P')
            if key_event.modifiers.contains(KeyModifiers::CONTROL) =>
        {
            if !duplicate.next_account() {
                app.set_error(
                    "No other AWS profile was found in the AWS config and credentials files.",
                );
            }
        }
        // The name moves on to the next environment, when it has one.
        KeyCode::Tab if !duplicate.cycle_environment() => app.set_error(
            "No dev, qa, uat or prod part in this name to change. Edit the name by hand.",
        ),
        KeyCode::Tab => {}
        _ => {
            edit_input(&mut duplicate.input, key_event);
        }
    }
}

/// `z`: opens the copy view. The terminal gets the mouse while it is open,
/// so that dragging selects text.
pub(crate) fn open_copy_view(app: &mut App, tui: &mut Tui) {
    app.open_copy_view();
    tui.set_mouse(false);
}

fn copy_view_keys(app: &mut App, key_event: KeyEvent, tui: &mut Tui) {
    match key_event.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('z') | KeyCode::Char('Z') => {
            app.copy_view = false;
            // Back to how the mouse was.
            tui.set_mouse(app.mouse_enabled);
        }
        // The help opens on top. Closing it comes back to this view.
        KeyCode::Char('?') => app.show_help = true,
        // With the mouse off, most terminals send the wheel as these keys.
        KeyCode::Down | KeyCode::Char('j') => app.scroll_copy_view(1),
        KeyCode::Up | KeyCode::Char('k') => app.scroll_copy_view(-1),
        KeyCode::PageDown | KeyCode::Char(' ') => app.scroll_copy_view(10),
        KeyCode::PageUp => app.scroll_copy_view(-10),
        KeyCode::Home | KeyCode::Char('g') => app.copy_scroll = 0,
        KeyCode::End | KeyCode::Char('G') => app.scroll_copy_view(isize::MAX),
        KeyCode::Char('y') | KeyCode::Char('Y') => {
            if app.history.is_some() {
                app.copy_history_value()
            } else {
                app.copy_selected_value()
            }
        }
        _ => {}
    }
}

/// `m`: turns the mouse on or off and says what that means.
pub(crate) fn toggle_mouse(app: &mut App, tui: &mut Tui) {
    app.mouse_enabled = !app.mouse_enabled;
    tui.set_mouse(app.mouse_enabled);
    if app.mouse_enabled {
        app.set_info("Mouse on: the wheel scrolls and a click selects. Press m to select text.");
    } else {
        app.set_info("Mouse off: drag to select and copy text. Press m to turn it back on.");
    }
}

/// One event from the terminal, as the main loop gets it.
///
/// Pasted text has its own way in, as text. It is never turned into key
/// presses.
pub async fn handle_event(app: &mut App, event: Event, tui: &mut Tui) {
    match event {
        Event::Key(key_event) => update(app, key_event, tui).await,
        Event::Mouse(mouse_event) => mouse::update(app, mouse_event),
        Event::Paste(text) => paste::update(app, &text),
        // A new size is picked up by the next draw.
        _ => {}
    }
}

/// Ctrl-c. It quits, with one exception: a text that was edited and not
/// saved is not thrown away by one key. There the first Ctrl-c asks what
/// Esc asks, "Discard your change?", and the second one quits.
pub(crate) fn quit_or_ask(app: &mut App) {
    if let Some(review) = app.review.as_mut() {
        if !review.discard_asked {
            review.discard_asked = true;
            return;
        }
    } else if app.service == Service::SecretsManager
        && !app.discard_form_asked
        && app
            .secrets
            .form
            .as_ref()
            .is_some_and(|form| form.has_changes())
    {
        app.discard_form_asked = true;
        return;
    }
    app.quit();
}

pub async fn update(app: &mut App, key_event: KeyEvent, tui: &mut Tui) {
    // Windows reports a key twice: when it goes down and when it comes back
    // up. Only the press counts, here for every mode, or one key would act
    // twice.
    if key_event.kind != KeyEventKind::Press {
        return;
    }

    let ctrl = key_event.modifiers.contains(KeyModifiers::CONTROL);

    // Ctrl-c quits from everywhere. It is looked at here, before any text
    // field can take the `c`.
    if ctrl && matches!(key_event.code, KeyCode::Char('c') | KeyCode::Char('C')) {
        quit_or_ask(app);
        return;
    }

    // A message is drawn on top of everything, so Esc closes it first and
    // does nothing else: the popup under it stays as it is.
    if key_event.code == KeyCode::Esc && app.status.is_some() {
        app.status = None;
        return;
    }

    // The help page takes every key while it is open, so that reading it
    // can't trigger an action underneath.
    if app.show_help {
        help_keys(app, key_event);
        return;
    }

    // So does the copy view.
    if app.copy_view {
        copy_view_keys(app, key_event, tui);
        return;
    }

    // And a save that waits for a look: the review box and the conflict box.
    if app.review.is_some() {
        save::keys(app, key_event, tui).await;
        return;
    }

    // And the duplicate box.
    if app.duplicate.is_some() {
        duplicate_keys(app, key_event, tui).await;
        return;
    }

    // And the compare box, and the compare view that it opens.
    if app.compare.is_some() {
        compare::box_keys(app, key_event, tui).await;
        return;
    }
    if app.comparison.is_some() {
        compare::view_keys(app, key_event, tui).await;
        return;
    }

    // And the history view.
    if let Some(history) = app.history.as_ref() {
        // In the field that filters the versions every letter is text.
        if history.filter_open {
            history::keys(app, key_event);
        // The mouse can be turned off here too, to select text by dragging.
        } else if matches!(key_event.code, KeyCode::Char('m') | KeyCode::Char('M')) {
            toggle_mouse(app, tui);
        } else if matches!(key_event.code, KeyCode::Char('z') | KeyCode::Char('Z')) {
            open_copy_view(app, tui);
        } else if key_event.code == KeyCode::Char('R') {
            // In read-only mode the message is all that happens.
            if !app.refuse_write() {
                tui.draw_busy(app, "Reading the current version");
                app.restore_version().await;
            }
        } else {
            history::keys(app, key_event);
        }
        return;
    }

    // And the copy menu.
    if app.copy_menu.is_some() {
        copy_menu::keys(app, key_event);
        return;
    }

    if app.service == Service::SecretsManager {
        return secrets::update(app, key_event, tui).await;
    }

    if matches!(app.input_mode, InputMode::Normal) && list_keys(app, key_event) {
        return;
    }

    match app.input_mode {
        InputMode::Normal => match key_event.code {
            KeyCode::Tab => app.switch_service(),
            KeyCode::Char('d') | KeyCode::Char('D') if ctrl => app.open_delete_parameter_box(),
            KeyCode::Char('r') | KeyCode::Char('R') => {
                app.start_load(Service::ParameterStore, true);
            }
            // In read-only mode the message is all that happens.
            KeyCode::Char('a') | KeyCode::Char('A') if app.refuse_write() => {}
            KeyCode::Char('a') | KeyCode::Char('A') => {
                app.add_ps.0 = !app.add_ps.0;
                app.add_ps_desc.0 = false;
                app.add_value = None;
                if app.add_ps.1.input.is_empty() {
                    app.add_ps.1.input = String::from("/");
                }
                app.add_ps.1.character_index = app.add_ps.1.input.len();
                app.input_mode = InputMode::Editing
            }
            KeyCode::Down | KeyCode::Char('j') => match app.selected_tab {
                SelectedTab::Details => app.scroll_details(1),
                SelectedTab::List => app.list_next(),
            },
            KeyCode::Up | KeyCode::Char('k') => match app.selected_tab {
                SelectedTab::Details => app.scroll_details(-1),
                SelectedTab::List => app.list_previous(),
            },
            KeyCode::Right | KeyCode::Char('l') => {
                app.selected_tab = SelectedTab::Details;
            }
            KeyCode::Left | KeyCode::Char('h') => {
                app.selected_tab = SelectedTab::List;
            }
            KeyCode::Char('/') => {
                app.toggle_search();
            }
            KeyCode::Char('?') => {
                app.show_help = !app.show_help;
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => app.copy_selected_value(),
            KeyCode::Char('m') | KeyCode::Char('M') => toggle_mouse(app, tui),
            KeyCode::Char('z') | KeyCode::Char('Z') => open_copy_view(app, tui),
            KeyCode::Char('D') => {
                let profiles = crate::app::compare::profile_names().await;
                app.open_duplicate_with(profiles);
            }
            KeyCode::Char('C') => compare::open(app).await,
            KeyCode::Char('H') => {
                tui.draw_busy(app, "Reading history");
                app.open_history().await;
            }
            KeyCode::Char('e') | KeyCode::Enter => open_editor(app, tui).await,
            _ => {}
        },
        InputMode::Editing if app.search.0 => match key_event.code {
            KeyCode::Enter | KeyCode::Esc => app.toggle_search(),
            KeyCode::Down => app.list_next(),
            KeyCode::Up => app.list_previous(),
            _ => {
                if edit_input(&mut app.search.1, key_event) {
                    filter_changed(app);
                }
            }
        },
        InputMode::Editing if app.add_ps.0 || app.add_ps_desc.0 => {
            // The list of data types takes the keys while it is open.
            if app.data_type_picker.is_some() {
                match key_event.code {
                    KeyCode::Enter => app.choose_data_type(),
                    KeyCode::Esc => app.data_type_picker = None,
                    KeyCode::Down | KeyCode::Tab => app.move_data_type_picker(1),
                    KeyCode::Up | KeyCode::BackTab => app.move_data_type_picker(-1),
                    // Ctrl-d again also moves on, as it did before.
                    KeyCode::Char('d') | KeyCode::Char('D') if ctrl => app.move_data_type_picker(1),
                    // A letter typed with Ctrl or Alt is a shortcut of the
                    // form under the list, not a jump.
                    KeyCode::Char(letter)
                        if types_text(letter, key_event.modifiers, cfg!(windows)) =>
                    {
                        app.jump_data_type_picker(letter)
                    }
                    _ => {}
                }
                return;
            }

            match key_event.code {
                KeyCode::Char('s') | KeyCode::Char('S') if ctrl => {
                    app.ps_type = match &app.ps_type {
                        ParameterType::String => ParameterType::SecureString,
                        ParameterType::SecureString => ParameterType::StringList,
                        ParameterType::StringList => ParameterType::String,
                        _ => ParameterType::String,
                    };
                }
                KeyCode::Char('t') | KeyCode::Char('T') if ctrl => app.next_tier(),
                KeyCode::Char('d') | KeyCode::Char('D') if ctrl => {
                    app.open_data_type_picker();
                }
                KeyCode::Enter => add_parameter(app, tui).await,
                KeyCode::Down => {
                    app.add_ps.0 = false;
                    app.add_ps_desc.0 = true;
                }
                KeyCode::Up => {
                    app.add_ps.0 = true;
                    app.add_ps_desc.0 = false;
                }
                KeyCode::Esc => {
                    app.add_ps.0 = false;
                    app.add_ps_desc.0 = false;
                    app.add_value = None;
                    app.input_mode = InputMode::Normal;
                }
                // The name keeps the "/" it starts with.
                KeyCode::Backspace if app.add_ps.0 && app.add_ps.1.input == "/" => {}
                // Any other key is for the field that has the focus.
                _ => {
                    let input = if app.add_ps.0 {
                        &mut app.add_ps.1
                    } else {
                        &mut app.add_ps_desc.1
                    };
                    edit_input(input, key_event);
                }
            }
        }
        InputMode::Editing if app.delete_ps.0 => match key_event.code {
            KeyCode::Esc => app.close_delete_parameter_box(),
            KeyCode::Enter => {
                let confirmed = app
                    .selected_ps_name()
                    .is_some_and(|name| *name == app.delete_ps.1.input);

                if confirmed {
                    tui.draw_busy(app, "Deleting parameter");
                    app.delete_ps().await;
                    app.close_delete_parameter_box();
                } else {
                    app.set_error("The name does not match. Nothing was deleted.");
                }
            }
            _ => {
                edit_input(&mut app.delete_ps.1, key_event);
            }
        },
        InputMode::Editing => {}
    }
}

#[cfg(test)]
mod tests {
    use aws_sdk_ssm::types::ParameterTier;

    use super::*;
    use crate::app::{
        history::{History, HistoryEntry, HistoryView},
        secrets::{
            form::{Focus, SecretForm},
            SecretEntry,
        },
        Args,
    };

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn letter(c: char) -> KeyEvent {
        press(KeyCode::Char(c))
    }

    fn held(c: char, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), modifiers)
    }

    fn ctrl(c: char) -> KeyEvent {
        held(c, KeyModifiers::CONTROL)
    }

    /// The second event that Windows sends for one key: the key coming back
    /// up.
    fn release(key_event: KeyEvent) -> KeyEvent {
        KeyEvent::new_with_kind(key_event.code, key_event.modifiers, KeyEventKind::Release)
    }

    /// Sends keys the way the main loop does, without a terminal.
    async fn send(app: &mut App, keys: &[KeyEvent]) {
        let mut tui = Tui::headless();
        for key_event in keys {
            update(app, *key_event, &mut tui).await;
        }
    }

    async fn type_text(app: &mut App, text: &str) {
        let keys: Vec<KeyEvent> = text.chars().map(letter).collect();
        send(app, &keys).await;
    }

    /// The message on screen, if there is one.
    fn message(app: &App) -> Option<&str> {
        app.status.as_ref().map(|status| status.text.as_str())
    }

    /// Parameter Store with three parameters, none selected yet.
    fn parameters() -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = ["/dev/app/env", "/qa/app/env", "/qa/web/env"]
            .map(String::from)
            .to_vec();
        app.set_ps_list();
        app
    }

    /// Secrets Manager with three secrets, the second one selected.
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

    fn history() -> History {
        let entry = |label: &str, value: &str, is_current: bool| HistoryEntry {
            id: String::new(),
            label: label.to_string(),
            date: String::new(),
            user: None,
            tags: vec![],
            is_current,
            details: vec![],
            value: Ok(value.to_string()),
        };
        History::new(
            Service::ParameterStore,
            "/qa/app/env",
            vec![entry("v2", "A=1\nB=2", true), entry("v1", "A=1", false)],
        )
    }

    #[tokio::test]
    async fn in_read_only_mode_a_key_that_writes_only_gives_the_message() {
        let read_only = |mut app: App| {
            app.session.read_only = true;
            app
        };
        let mut selected = parameters();
        selected.list_select(1);

        for (service, app, keys) in [
            (
                "Parameter Store",
                read_only(selected),
                vec![
                    letter('a'),
                    letter('A'),
                    letter('e'),
                    press(KeyCode::Enter),
                    letter('D'),
                    ctrl('d'),
                ],
            ),
            (
                "Secrets Manager",
                read_only(secrets()),
                vec![
                    letter('a'),
                    letter('A'),
                    letter('e'),
                    press(KeyCode::Enter),
                    letter('D'),
                    ctrl('d'),
                    ctrl('r'),
                ],
            ),
        ] {
            for key_event in keys {
                let mut app = app.clone();
                send(&mut app, &[key_event]).await;
                assert_eq!(
                    message(&app),
                    Some(crate::app::aws::READ_ONLY),
                    "{service}, {key_event:?}"
                );
                assert!(!app.popup_open(), "{service}, {key_event:?}");
                assert!(
                    matches!(app.input_mode, InputMode::Normal),
                    "{service}, {key_event:?}"
                );
                assert_eq!(typed(&app), typed(&App::new(Args::default())));
            }
        }
    }

    #[tokio::test]
    async fn in_read_only_mode_the_keys_that_read_still_work() {
        let mut app = parameters();
        app.session.read_only = true;
        send(&mut app, &[letter('j'), letter('j'), letter('?')]).await;
        assert!(app.show_help);
        assert_eq!(message(&app), None);
        send(&mut app, &[press(KeyCode::Esc), letter('/'), letter('q')]).await;
        assert_eq!(app.search.1.input, "q");
        assert_eq!(message(&app), None);
    }

    #[tokio::test]
    async fn in_read_only_mode_a_form_that_is_open_is_not_saved() {
        // No key opens a form in read-only mode. If one is open all the
        // same, its save keys answer with the message too.
        let mut app = secrets();
        app.session.read_only = true;
        app.secrets.form = Some(SecretForm::new_create());
        app.input_mode = InputMode::Editing;
        send(&mut app, &[ctrl('s')]).await;
        assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
        assert!(app.secrets.form.is_some());

        let mut app = parameters();
        app.session.read_only = true;
        app.add_ps = (true, UserInput::with_text("/qa/new"));
        app.input_mode = InputMode::Editing;
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));

        let mut app = parameters();
        app.list_select(1);
        app.delete_ps = (true, UserInput::with_text("/qa/app/env"));
        app.input_mode = InputMode::Editing;
        app.session.read_only = true;
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
        assert_eq!(app.parameter_stores.items.len(), 3);
    }

    /// One app for every place the keys can go to: its name, the app, and
    /// whether the place is a text field.
    fn every_place() -> Vec<(&'static str, App, bool)> {
        let selected = || {
            let mut app = parameters();
            app.list_select(1);
            app
        };
        let mut places = vec![("the parameter list", selected(), false)];

        let mut app = selected();
        app.toggle_search();
        places.push(("the parameter filter", app, true));

        let mut app = selected();
        app.add_ps = (true, UserInput::with_text("/"));
        app.input_mode = InputMode::Editing;
        places.push(("the name in the add form", app.clone(), true));
        app.add_ps.0 = false;
        app.add_ps_desc.0 = true;
        places.push(("the description in the add form", app.clone(), true));
        app.open_data_type_picker();
        places.push(("the list of data types", app, false));

        let mut app = selected();
        app.open_delete_parameter_box();
        places.push(("the box that deletes a parameter", app, true));

        let mut app = selected();
        app.open_duplicate();
        places.push(("the duplicate box", app, true));

        let mut app = selected();
        app.open_compare(vec![String::from("other")]);
        places.push(("the compare box", app, true));

        let mut app = selected();
        app.comparison = Some(crate::app::compare::fake::comparison(
            Service::ParameterStore,
            "A=1\nB=2",
            "A=1\nB=3",
        ));
        places.push(("the compare view", app, false));

        let mut app = selected();
        app.history = Some(history());
        places.push(("the history view", app, false));

        let mut app = selected();
        app.history = Some(history());
        app.history.as_mut().unwrap().open_filter();
        places.push(("the filter of the history view", app, true));

        let mut app = selected();
        app.open_copy_menu();
        places.push(("the copy menu", app, false));

        let mut app = selected();
        app.open_copy_view();
        places.push(("the copy view", app, false));

        let mut app = selected();
        app.show_help = true;
        places.push(("the help page", app, false));

        places.push(("the secret list", secrets(), false));

        let mut app = secrets();
        app.toggle_search();
        places.push(("the secret filter", app, true));

        for (place, focus) in [
            ("the name in the secret form", Focus::Name),
            ("the description in the secret form", Focus::Description),
            ("a key in the secret form", Focus::Key(0)),
            ("a value in the secret form", Focus::Value(0)),
            ("the plaintext in the secret form", Focus::Plaintext),
        ] {
            let mut app = secrets();
            let mut form = SecretForm::new_create();
            form.kv_mode = focus != Focus::Plaintext;
            form.focus = focus;
            app.secrets.form = Some(form);
            app.input_mode = InputMode::Editing;
            places.push((place, app, true));
        }

        let mut app = secrets();
        app.secrets.delete.open = true;
        app.input_mode = InputMode::Editing;
        places.push(("the box that deletes a secret", app, true));

        places
    }

    /// What is typed in every text field, to see what a key did to them.
    fn typed(app: &App) -> Vec<String> {
        let mut texts = vec![
            app.search.1.input.clone(),
            app.add_ps.1.input.clone(),
            app.add_ps_desc.1.input.clone(),
            app.delete_ps.1.input.clone(),
            app.secrets.delete.input.input.clone(),
        ];
        if let Some(duplicate) = &app.duplicate {
            texts.push(duplicate.input.input.clone());
        }
        if let Some(compare) = &app.compare {
            texts.push(compare.input.input.clone());
        }
        if let Some(history) = &app.history {
            texts.push(history.filter.input.clone());
        }
        if let Some(menu) = &app.copy_menu {
            texts.push(menu.typed.clone());
        }
        if let Some(form) = &app.secrets.form {
            texts.push(form.name.input.clone());
            texts.push(form.description.input.clone());
            texts.push(form.plaintext.input.clone());
            for row in &form.rows {
                texts.push(row.key.input.clone());
                texts.push(row.value.input.clone());
            }
        }
        texts
    }

    /// The texts that are not the same in `before` and `after`, as pairs.
    fn changed(before: &[String], after: &[String]) -> Vec<(String, String)> {
        assert_eq!(before.len(), after.len());
        before
            .iter()
            .zip(after)
            .filter(|(old, new)| old != new)
            .map(|(old, new)| (old.clone(), new.clone()))
            .collect()
    }

    #[tokio::test]
    async fn a_key_release_does_not_act_a_second_time() {
        // One `j` on Windows is a press and then a release.
        let mut app = parameters();
        send(&mut app, &[letter('j'), release(letter('j'))]).await;
        assert_eq!(app.selected_ps_name().unwrap(), "/dev/app/env");
        send(&mut app, &[letter('j'), release(letter('j'))]).await;
        assert_eq!(app.selected_ps_name().unwrap(), "/qa/app/env");

        // `m` turns the mouse off once, not off and on again.
        send(&mut app, &[letter('m'), release(letter('m'))]).await;
        assert!(!app.mouse_enabled);

        // Tab from Secrets Manager stays on Parameter Store.
        let mut app = secrets();
        let tab = press(KeyCode::Tab);
        send(&mut app, &[tab, release(tab)]).await;
        assert_eq!(app.service, Service::ParameterStore);
    }

    #[tokio::test]
    async fn only_a_key_press_counts_in_every_place() {
        let repeat = |key_event: KeyEvent| {
            KeyEvent::new_with_kind(key_event.code, key_event.modifiers, KeyEventKind::Repeat)
        };
        // Keys that do something in one place or another.
        let keys = [
            letter('a'),
            letter('j'),
            letter('d'),
            letter('q'),
            letter('?'),
            letter('/'),
            press(KeyCode::Tab),
            press(KeyCode::Esc),
            ctrl('c'),
            ctrl('d'),
        ];

        for (place, mut app, _) in every_place() {
            let selected = (app.selected_name(), app.service);
            let before = typed(&app);
            let open = (
                app.show_help,
                app.copy_view,
                app.history.is_some(),
                app.duplicate.is_some(),
                app.search.0,
                app.add_ps.0,
                app.add_ps_desc.0,
                app.delete_ps.0,
                app.data_type_picker,
                app.secrets.form.is_some(),
                app.secrets.delete.open,
            );

            for key_event in keys {
                send(&mut app, &[release(key_event), repeat(key_event)]).await;
            }

            assert!(!app.should_quit, "{place}");
            assert_eq!(typed(&app), before, "{place}");
            assert_eq!((app.selected_name(), app.service), selected, "{place}");
            assert_eq!(
                (
                    app.show_help,
                    app.copy_view,
                    app.history.is_some(),
                    app.duplicate.is_some(),
                    app.search.0,
                    app.add_ps.0,
                    app.add_ps_desc.0,
                    app.delete_ps.0,
                    app.data_type_picker,
                    app.secrets.form.is_some(),
                    app.secrets.delete.open,
                ),
                open,
                "{place}"
            );
            assert!(app.status.is_none(), "{place}");
        }
    }

    #[tokio::test]
    async fn a_key_release_types_nothing_in_a_text_field() {
        let mut app = parameters();
        let keys: Vec<KeyEvent> = "/qa"
            .chars()
            .flat_map(|c| [letter(c), release(letter(c))])
            .collect();
        send(&mut app, &keys).await;
        assert!(app.search.0);
        assert_eq!(app.search.1.input, "qa");
    }

    #[tokio::test]
    async fn ctrl_c_quits_from_everywhere_and_types_nothing() {
        // The capital comes with Shift or Caps Lock held.
        let chords = [
            ctrl('c'),
            ctrl('C'),
            held('C', KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        ];
        for chord in chords {
            for (place, mut app, _) in every_place() {
                let before = typed(&app);
                send(&mut app, &[chord]).await;
                assert!(app.should_quit, "{place}");
                assert_eq!(typed(&app), before, "{place}");
            }
        }
    }

    #[tokio::test]
    async fn a_plain_c_does_not_quit() {
        for (place, mut app, _) in every_place() {
            send(
                &mut app,
                &[
                    letter('c'),
                    held('C', KeyModifiers::SHIFT),
                    held('c', KeyModifiers::ALT),
                ],
            )
            .await;
            assert!(!app.should_quit, "{place}");
        }
    }

    #[tokio::test]
    async fn a_letter_with_ctrl_or_alt_held_is_never_typed() {
        // `w` is no shortcut anywhere, so these do nothing at all.
        let chords = [
            ctrl('w'),
            held('w', KeyModifiers::ALT),
            held('W', KeyModifiers::ALT | KeyModifiers::SHIFT),
            held('W', KeyModifiers::CONTROL | KeyModifiers::SHIFT),
            held('w', KeyModifiers::CONTROL | KeyModifiers::ALT),
        ];
        for (place, mut app, _) in every_place() {
            let before = typed(&app);
            send(&mut app, &chords).await;
            assert_eq!(typed(&app), before, "{place}");
            assert!(!app.should_quit, "{place}");
        }
    }

    #[tokio::test]
    async fn a_plain_or_shifted_letter_is_typed_only_where_a_text_field_has_the_focus() {
        for (place, mut app, takes_text) in every_place() {
            let before = typed(&app);
            send(&mut app, &[letter('w'), held('W', KeyModifiers::SHIFT)]).await;
            let changed = changed(&before, &typed(&app));

            if takes_text {
                // One field got both letters, the others nothing.
                assert_eq!(changed.len(), 1, "{place}");
                assert_eq!(changed[0].1, format!("{}wW", changed[0].0), "{place}");
            } else {
                assert!(changed.is_empty(), "{place}");
            }
        }
    }

    #[test]
    fn altgr_on_windows_still_types_its_characters() {
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        // AltGr-q is @ on a German keyboard. Windows reports it with Ctrl
        // and Alt, and it is still text.
        assert!(types_text('@', altgr, true));
        assert!(types_text('{', altgr | KeyModifiers::SHIFT, true));
        assert!(types_text('ą', altgr, true));
        // A plain letter with Ctrl and Alt is a shortcut, not text.
        assert!(!types_text('q', altgr, true));
        assert!(!types_text('7', altgr, true));
        // Other systems send AltGr characters without Ctrl and Alt.
        assert!(!types_text('@', altgr, false));

        for windows in [true, false] {
            assert!(types_text('a', KeyModifiers::NONE, windows));
            assert!(types_text('A', KeyModifiers::SHIFT, windows));
            assert!(!types_text('a', KeyModifiers::CONTROL, windows));
            assert!(!types_text('a', KeyModifiers::ALT, windows));
            assert!(!types_text('@', KeyModifiers::ALT, windows));
        }
    }

    #[test]
    fn edit_input_types_and_moves() {
        let mut input = UserInput::new();
        for c in "abc".chars() {
            assert!(edit_input(&mut input, press(KeyCode::Char(c))));
        }
        edit_input(&mut input, press(KeyCode::Home));
        edit_input(&mut input, press(KeyCode::Char('>')));
        edit_input(&mut input, press(KeyCode::End));
        edit_input(&mut input, press(KeyCode::Backspace));
        assert_eq!(input.input, ">ab");
    }

    #[test]
    fn edit_input_ignores_control_chords_and_other_keys() {
        let mut input = UserInput::new();
        let chord = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert!(!edit_input(&mut input, chord));
        assert!(!edit_input(&mut input, press(KeyCode::Tab)));
        assert!(input.input.is_empty());
    }

    #[test]
    fn edit_input_accepts_shifted_characters() {
        let mut input = UserInput::new();
        let shifted = KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT);
        assert!(edit_input(&mut input, shifted));
        assert_eq!(input.input, "A");
    }

    #[tokio::test]
    async fn the_shortcuts_of_the_add_form_still_work_and_type_nothing() {
        let mut app = parameters();
        send(&mut app, &[letter('a')]).await;
        assert!(app.add_ps.0);

        send(&mut app, &[ctrl('s'), ctrl('t')]).await;
        assert_eq!(app.ps_type, ParameterType::SecureString);
        assert_eq!(app.ps_tier, ParameterTier::Advanced);

        // Ctrl-d opens the list of data types and moves on in it.
        send(&mut app, &[ctrl('d')]).await;
        assert_eq!(app.data_type_picker, Some(0));
        send(&mut app, &[ctrl('d'), press(KeyCode::Enter)]).await;
        assert_eq!(app.new_data_type(), "json");

        // The same from the description. Esc closes the list only.
        let down = press(KeyCode::Down);
        let esc = press(KeyCode::Esc);
        send(&mut app, &[down, ctrl('S'), ctrl('T'), ctrl('D'), esc]).await;
        assert_eq!(app.ps_type, ParameterType::StringList);
        assert_eq!(app.ps_tier, ParameterTier::IntelligentTiering);
        assert_eq!(app.data_type_picker, None);
        assert!(app.add_ps_desc.0);

        assert_eq!(app.add_ps.1.input, "/");
        assert_eq!(app.add_ps_desc.1.input, "");
    }

    #[tokio::test]
    async fn the_add_form_types_into_the_field_that_has_the_focus() {
        let mut app = parameters();
        send(&mut app, &[letter('a')]).await;

        // The name keeps the "/" it starts with.
        send(&mut app, &[press(KeyCode::Backspace)]).await;
        assert_eq!(app.add_ps.1.input, "/");

        // A letter left out is put in after moving back.
        type_text(&mut app, "qa/nw").await;
        send(&mut app, &[press(KeyCode::Left), letter('e')]).await;
        assert_eq!(app.add_ps.1.input, "/qa/new");
        send(&mut app, &[press(KeyCode::End), press(KeyCode::Backspace)]).await;
        assert_eq!(app.add_ps.1.input, "/qa/ne");

        send(&mut app, &[press(KeyCode::Down)]).await;
        type_text(&mut app, "Why? For a test").await;
        send(&mut app, &[press(KeyCode::Home), letter('>')]).await;
        assert_eq!(app.add_ps_desc.1.input, ">Why? For a test");
        assert_eq!(app.add_ps.1.input, "/qa/ne");

        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(!app.popup_open());
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[tokio::test]
    async fn the_parameter_filter_filters_while_typing_and_stays_on_when_closed() {
        let mut app = parameters();
        send(&mut app, &[letter('/')]).await;
        type_text(&mut app, "web").await;
        assert_eq!(app.parameter_stores.display_items, ["/qa/web/env"]);
        assert_eq!(app.selected_ps_name().unwrap(), "/qa/web/env");

        let home = press(KeyCode::Home);
        let end = press(KeyCode::End);
        send(
            &mut app,
            &[home, letter('/'), end, press(KeyCode::Backspace)],
        )
        .await;
        assert_eq!(app.search.1.input, "/we");

        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(!app.search.0);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert_eq!(app.search.1.input, "/we");
    }

    #[tokio::test]
    async fn the_secret_form_and_its_shortcuts_still_work() {
        let mut app = secrets();
        send(&mut app, &[letter('a')]).await;
        type_text(&mut app, "qa/new?").await;

        // To the first key, then a second row, then back to one row.
        let tab = press(KeyCode::Tab);
        send(&mut app, &[tab, tab, ctrl('n')]).await;
        let form = app.secrets.form.as_ref().unwrap();
        assert_eq!((form.rows.len(), form.focus), (2, Focus::Key(1)));
        send(&mut app, &[ctrl('x'), ctrl('p')]).await;

        let form = app.secrets.form.as_ref().unwrap();
        assert_eq!(form.rows.len(), 1);
        assert!(!form.kv_mode);
        assert_eq!(form.name.input, "qa/new?");
        assert_eq!(form.description.input, "");
        assert_eq!(form.plaintext.input, "");
        assert!(form.rows[0].is_blank());
    }

    #[tokio::test]
    async fn the_delete_box_opens_empty_every_time() {
        let mut app = parameters();
        app.list_select(1);

        send(&mut app, &[ctrl('d')]).await;
        assert!(app.delete_ps.0);
        type_text(&mut app, "/qa/app/env").await;
        assert_eq!(app.delete_ps.1.input, "/qa/app/env");

        // Esc forgets the name that was typed.
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(!app.delete_ps.0);
        assert_eq!(app.delete_ps.1.input, "");
        assert!(matches!(app.input_mode, InputMode::Normal));

        // So the next time, Enter alone deletes nothing.
        send(&mut app, &[ctrl('d')]).await;
        assert!(app.delete_ps.0);
        assert_eq!(app.delete_ps.1.input, "");
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(
            message(&app),
            Some("The name does not match. Nothing was deleted.")
        );
        assert!(app.delete_ps.0);
        assert_eq!(app.parameter_stores.items.len(), 3);
    }

    #[tokio::test]
    async fn a_name_that_does_not_match_deletes_nothing_and_keeps_the_box_open() {
        let mut app = parameters();
        app.list_select(1);
        send(&mut app, &[ctrl('d')]).await;
        type_text(&mut app, "/qa/app/en").await;
        send(&mut app, &[press(KeyCode::Enter)]).await;

        assert_eq!(
            message(&app),
            Some("The name does not match. Nothing was deleted.")
        );
        assert!(app.status.as_ref().unwrap().is_error);
        // The box stays open with what was typed, to correct it.
        assert!(app.delete_ps.0);
        assert_eq!(app.delete_ps.1.input, "/qa/app/en");
        assert_eq!(app.parameter_stores.items.len(), 3);

        // The name of another parameter does not match either.
        send(&mut app, &[press(KeyCode::Esc), ctrl('d')]).await;
        type_text(&mut app, "/qa/web/env").await;
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(app.delete_ps.0);
        assert_eq!(app.parameter_stores.items.len(), 3);
    }

    #[tokio::test]
    async fn the_right_name_and_enter_go_on_to_delete() {
        let mut app = parameters();
        app.list_select(1);
        // With Shift or Caps Lock too: Ctrl-D is not the `D` that duplicates.
        send(&mut app, &[ctrl('D')]).await;
        assert!(app.delete_ps.0);
        assert!(app.duplicate.is_none());
        type_text(&mut app, "/qa/app/env").await;
        send(&mut app, &[press(KeyCode::Enter)]).await;

        // A test has no AWS client. That it was asked for shows that the
        // deletion went ahead.
        assert_eq!(message(&app), Some("The AWS client is not ready."));
        assert!(!app.delete_ps.0);
        assert_eq!(app.delete_ps.1.input, "");
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[tokio::test]
    async fn choosing_json_in_the_add_form_moves_the_tier_and_enter_checks_it() {
        let mut app = parameters();
        send(&mut app, &[letter('a')]).await;
        type_text(&mut app, "qa/app/flags").await;

        // Ctrl-d, down to json, Enter: the tier follows and a message says so.
        let (down, enter) = (press(KeyCode::Down), press(KeyCode::Enter));
        send(&mut app, &[ctrl('d'), down, enter]).await;
        assert_eq!(app.new_data_type(), "json");
        assert_eq!(app.ps_tier, ParameterTier::Advanced);
        assert_eq!(
            message(&app),
            Some(
                "The tier is now Advanced, because the data type json needs it. AWS charges for advanced parameters."
            )
        );

        // Ctrl-t twice puts the tier back on Standard. Enter then stops
        // before AWS is asked, and the form stays open.
        send(&mut app, &[ctrl('t'), ctrl('t')]).await;
        assert_eq!(app.ps_tier, ParameterTier::Standard);
        send(&mut app, &[enter]).await;
        assert_eq!(
            message(&app),
            Some("The data type json needs the Advanced tier. Press Ctrl-t to change the tier.")
        );
        assert!(app.status.as_ref().unwrap().is_error);
        assert!(app.add_ps.0);
        assert_eq!(app.add_ps.1.input, "/qa/app/flags");

        // On Advanced it goes on. A test has no AWS client: that it was
        // asked for shows that the form went ahead.
        send(&mut app, &[ctrl('t'), enter]).await;
        assert_eq!(app.ps_tier, ParameterTier::Advanced);
        assert_eq!(message(&app), Some("The AWS client is not ready."));

        // Intelligent-Tiering is accepted as well.
        send(&mut app, &[ctrl('t'), enter]).await;
        assert_eq!(app.ps_tier, ParameterTier::IntelligentTiering);
        assert_eq!(message(&app), Some("The AWS client is not ready."));
    }

    #[tokio::test]
    async fn enter_in_the_add_form_names_the_types_that_the_data_type_allows() {
        let mut app = parameters();
        send(&mut app, &[letter('a')]).await;
        type_text(&mut app, "qa/app/flags").await;
        let (down, enter) = (press(KeyCode::Down), press(KeyCode::Enter));
        send(&mut app, &[ctrl('d'), down, enter]).await;

        // Ctrl-s twice: String, SecureString, StringList.
        send(&mut app, &[ctrl('s'), ctrl('s'), enter]).await;
        assert_eq!(app.ps_type, ParameterType::StringList);
        assert_eq!(
            message(&app),
            Some(
                "The data type json does not allow the type StringList. Press Ctrl-s to choose String or SecureString."
            )
        );
        assert!(app.add_ps.0);

        // Ctrl-s once more is String again, and the form goes on to AWS.
        send(&mut app, &[ctrl('s'), enter]).await;
        assert_eq!(message(&app), Some("The AWS client is not ready."));
    }

    #[test]
    fn a_form_that_aws_would_refuse_is_stopped_before_the_editor_opens() {
        // A data type that asks for its first value in the editor. The
        // check that `add_parameter` makes first, without sending Enter:
        // Enter would start the editor if the check ever let it through.
        let mut app = parameters();
        app.add_ps = (true, UserInput::with_text("/qa/app/switch"));
        app.ps_data_type = crate::app::aws::parameter_store::DATA_TYPES
            .iter()
            .position(|data_type| *data_type == "boolean")
            .unwrap();
        assert_eq!(add_parameter_problem(&app), None);

        app.ps_type = ParameterType::StringList;
        assert_eq!(
            add_parameter_problem(&app).as_deref(),
            Some(
                "The data type boolean does not allow the type StringList. Press Ctrl-s to choose String or SecureString."
            )
        );

        // The name is checked first, as before.
        app.add_ps.1 = UserInput::with_text("/qa/app/env");
        assert!(add_parameter_problem(&app)
            .unwrap()
            .contains("already exists"));
    }

    #[tokio::test]
    async fn e_reads_the_parameter_from_aws_before_the_editor_opens() {
        // Nothing selected: nothing happens.
        let mut app = parameters();
        send(&mut app, &[letter('e')]).await;
        assert_eq!(message(&app), None);

        // A test has no AWS client. With no way to read the parameter as it
        // is now, the editor does not open on what is in memory.
        app.list_select(1);
        send(&mut app, &[letter('e')]).await;
        assert_eq!(message(&app), Some("The AWS client is not ready."));
        assert!(app.status.as_ref().unwrap().is_error);
    }

    #[tokio::test]
    async fn the_delete_box_does_not_open_without_a_selected_parameter() {
        // Nothing selected yet, and an empty list.
        for mut app in [parameters(), App::new(Args::default())] {
            send(&mut app, &[ctrl('d')]).await;
            assert!(!app.delete_ps.0);
            assert!(!app.popup_open());
            assert!(matches!(app.input_mode, InputMode::Normal));
            assert_eq!(message(&app), Some("Select a parameter first."));

            // The keys still go to the list.
            send(&mut app, &[letter('?')]).await;
            assert!(app.show_help);
        }
    }

    #[tokio::test]
    async fn the_help_opens_from_the_history_view_and_closes_back_to_it() {
        let mut app = parameters();
        app.list_select(1);
        app.history = Some(history());

        send(&mut app, &[letter('?')]).await;
        assert!(app.show_help);
        assert!(app.history.is_some());

        // While the help is open, the keys of the history view do nothing.
        send(&mut app, &[letter('d'), letter('j')]).await;
        let history = app.history.as_ref().unwrap();
        assert_eq!(history.view, HistoryView::DiffPrevious);
        assert_eq!(history.state.selected(), Some(0));

        // Esc, q and ? close the help. The history view is still there.
        for close in [press(KeyCode::Esc), letter('q'), letter('?')] {
            app.show_help = true;
            send(&mut app, &[close]).await;
            assert!(!app.show_help);
            assert!(app.history.is_some());
        }
    }

    #[tokio::test]
    async fn the_help_opens_from_the_copy_view_and_closes_back_to_it() {
        let mut app = parameters();
        app.list_select(1);

        send(&mut app, &[letter('z'), letter('?')]).await;
        assert!(app.show_help);
        assert!(app.copy_view);

        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(!app.show_help);
        assert!(app.copy_view);

        // The same in the copy view that was opened from the history view.
        send(&mut app, &[press(KeyCode::Esc)]).await;
        app.history = Some(history());
        send(&mut app, &[letter('z'), letter('?'), letter('?')]).await;
        assert!(!app.show_help);
        assert!(app.copy_view);
        assert!(app.history.is_some());
    }

    #[tokio::test]
    async fn a_question_mark_in_a_text_field_is_typed() {
        for (place, mut app, takes_text) in every_place() {
            if !takes_text {
                continue;
            }
            let before = typed(&app);
            send(&mut app, &[letter('?')]).await;
            let changed = changed(&before, &typed(&app));

            assert!(!app.show_help, "{place}");
            assert_eq!(changed.len(), 1, "{place}");
            assert_eq!(changed[0].1, format!("{}?", changed[0].0), "{place}");
        }
    }

    #[tokio::test]
    async fn a_paste_event_arrives_as_text_and_never_as_key_presses() {
        let mut tui = Tui::headless();
        let mut app = parameters();
        app.list_select(1);

        // In a list a pasted `a` opens no form, and its line break is not
        // Enter.
        handle_event(&mut app, Event::Paste("a\n".into()), &mut tui).await;
        assert!(!app.popup_open());
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert_eq!(
            message(&app),
            Some("The pasted text was ignored. Press / to filter or a to add, then paste again.")
        );

        // The same letter as a key press opens the add form. A paste then
        // goes into its name.
        handle_event(&mut app, Event::Key(letter('a')), &mut tui).await;
        assert!(app.add_ps.0);
        handle_event(&mut app, Event::Paste("qa/new\n".into()), &mut tui).await;
        assert_eq!(app.add_ps.1.input, "/qa/new");
        assert!(app.add_ps.0);

        // Any other event leaves everything as it is.
        handle_event(&mut app, Event::Resize(80, 24), &mut tui).await;
        handle_event(&mut app, Event::FocusLost, &mut tui).await;
        assert_eq!(app.add_ps.1.input, "/qa/new");
        assert!(app.add_ps.0);
    }

    #[tokio::test]
    async fn a_mouse_event_still_goes_to_the_mouse_handling() {
        use crossterm::event::{MouseEvent, MouseEventKind};

        let mut tui = Tui::headless();
        let mut app = parameters();
        app.areas.list = ratatui::layout::Rect::new(0, 9, 36, 31);
        let wheel_down = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 12,
            modifiers: KeyModifiers::NONE,
        };

        handle_event(&mut app, Event::Mouse(wheel_down), &mut tui).await;
        handle_event(&mut app, Event::Mouse(wheel_down), &mut tui).await;
        assert_eq!(app.selected_ps_name().unwrap(), "/qa/app/env");
    }

    #[tokio::test]
    async fn a_shortcut_in_the_list_of_data_types_is_not_a_jump() {
        let mut app = parameters();
        send(&mut app, &[letter('a'), ctrl('d'), letter('i')]).await;
        let on_integer = app.data_type_picker;
        assert!(on_integer.is_some_and(|index| index > 0));

        // Ctrl-t and Ctrl-s belong to the form under the list. Here they do
        // nothing: the highlight stays, and so do the tier and the type.
        let alt = held('t', KeyModifiers::ALT);
        send(&mut app, &[ctrl('t'), ctrl('s'), ctrl('j'), alt]).await;
        assert_eq!(app.data_type_picker, on_integer);
        assert_eq!(app.ps_tier, ParameterTier::Standard);
        assert_eq!(app.ps_type, ParameterType::String);

        // A plain letter still jumps, and Ctrl-d still moves on.
        send(&mut app, &[letter('t')]).await;
        assert_eq!(app.data_type_picker, Some(0));
        send(&mut app, &[ctrl('d')]).await;
        assert_eq!(app.data_type_picker, Some(1));
    }

    #[tokio::test]
    async fn esc_closes_a_message_first_and_leaves_what_is_under_it() {
        let esc = press(KeyCode::Esc);

        // The box that deletes a parameter, with the message of a wrong name.
        let mut app = parameters();
        app.list_select(0);
        send(&mut app, &[ctrl('d'), letter('x'), press(KeyCode::Enter)]).await;
        assert_eq!(
            message(&app),
            Some("The name does not match. Nothing was deleted.")
        );
        send(&mut app, &[esc]).await;
        assert_eq!(message(&app), None);
        assert!(app.delete_ps.0);
        assert_eq!(app.delete_ps.1.input, "x");
        // The next Esc is for the box.
        send(&mut app, &[esc]).await;
        assert!(!app.delete_ps.0);

        // The list of data types, the help page and the copy view.
        let mut app = parameters();
        send(&mut app, &[letter('a'), ctrl('d')]).await;
        app.set_error("Could not read 1 of 3 values.");
        send(&mut app, &[esc]).await;
        assert_eq!(message(&app), None);
        assert!(app.data_type_picker.is_some());

        let mut app = parameters();
        send(&mut app, &[letter('z'), letter('?')]).await;
        app.set_info("Reloaded 3 parameters.");
        send(&mut app, &[esc]).await;
        assert_eq!(message(&app), None);
        assert!(app.show_help && app.copy_view);

        // Secrets Manager: the edit form keeps what was typed.
        let mut app = secrets();
        app.secrets.form = Some(SecretForm::new_create());
        app.input_mode = InputMode::Editing;
        type_text(&mut app, "qa/new").await;
        app.set_error("The pasted text has several lines.");
        send(&mut app, &[esc]).await;
        assert_eq!(message(&app), None);
        assert_eq!(app.secrets.form.as_ref().unwrap().name.input, "qa/new");

        // Any other key leaves the message where it is.
        let mut app = parameters();
        app.set_info("Reloaded 3 parameters.");
        send(&mut app, &[letter('j')]).await;
        assert_eq!(message(&app), Some("Reloaded 3 parameters."));
        // A key that comes back up does not close it either.
        send(&mut app, &[release(esc)]).await;
        assert_eq!(message(&app), Some("Reloaded 3 parameters."));
    }

    #[test]
    fn the_filter_of_both_services_starts_again_from_the_first_item() {
        let mut app = parameters();
        app.list_select(2);
        app.search.1 = UserInput::with_text("qa");
        filter_changed(&mut app);
        assert_eq!(
            app.parameter_stores.display_items,
            ["/qa/app/env", "/qa/web/env"]
        );
        assert_eq!(app.selected_ps_name().unwrap(), "/qa/app/env");

        // Nothing matches: nothing is selected.
        app.search.1 = UserInput::with_text("no-such-name");
        filter_changed(&mut app);
        assert!(app.selected_ps_name().is_none());

        let mut app = secrets();
        app.list_select(2);
        app.search.1 = UserInput::with_text("qa");
        filter_changed(&mut app);
        assert_eq!(app.secrets.display_items, ["qa/app/db", "qa/web/token"]);
        assert_eq!(app.secrets.selected_name().unwrap(), "qa/app/db");
    }

    use crate::app::save::{
        fake::{edit, give_clients, FakeAws},
        ConflictView, Review,
    };

    const OLD: &str = "A=1\nB=2\nC=3";

    /// Parameter Store with the review of an edit of `/qa/app/env` open.
    fn reviewing(new: &str) -> (App, FakeAws) {
        let mut app = parameters();
        app.list_select(1);
        let fake = FakeAws::holding(OLD, 3);
        app.open_review(edit(&fake, "/qa/app/env", OLD, 3, new));
        (app, fake)
    }

    fn review(app: &App) -> &Review {
        app.review.as_ref().expect("the review is open")
    }

    #[tokio::test]
    async fn enter_in_the_review_box_saves_and_closes_it() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(app.review.is_none());
        assert_eq!(fake.item().unwrap().text, "A=1\nB=2\nC=4");
        assert_eq!(message(&app), Some("Saved `/qa/app/env`."));
    }

    #[tokio::test]
    async fn the_review_box_takes_every_key_so_nothing_under_it_acts() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        // Keys of the list under the box: add, delete, reload, switch, help.
        send(
            &mut app,
            &[
                letter('a'),
                ctrl('d'),
                letter('r'),
                press(KeyCode::Tab),
                letter('D'),
                letter('?'),
                letter('o'),
                letter('m'),
            ],
        )
        .await;
        assert!(app.review.is_some());
        assert!(!app.add_ps.0 && !app.delete_ps.0 && !app.show_help);
        assert!(app.duplicate.is_none());
        assert_eq!(app.service, Service::ParameterStore);
        assert!(app.loading.is_empty());
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn esc_asks_before_the_text_is_thrown_away() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(review(&app).discard_asked);

        // Any other key keeps the text, and does nothing else: not Enter either.
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(!review(&app).discard_asked);
        assert_eq!(review(&app).input.new_text, "A=1\nB=2\nC=4");
        assert!(fake.calls().is_empty());

        send(&mut app, &[press(KeyCode::Esc), press(KeyCode::Esc)]).await;
        assert!(app.review.is_some());

        send(&mut app, &[press(KeyCode::Esc), letter('y')]).await;
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some("Discarded. Nothing was saved."));
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn the_changes_scroll_with_arrows_pages_and_j_k() {
        let (mut app, _) = reviewing("A=1\nB=2\nC=4");
        app.review.as_mut().unwrap().max_scroll = 30;
        app.review.as_mut().unwrap().scroll = 0;

        send(&mut app, &[press(KeyCode::Down), letter('j')]).await;
        assert_eq!(review(&app).scroll, 2);
        send(&mut app, &[press(KeyCode::PageDown)]).await;
        assert_eq!(review(&app).scroll, 12);
        send(&mut app, &[press(KeyCode::Up), letter('k')]).await;
        assert_eq!(review(&app).scroll, 10);
        send(&mut app, &[press(KeyCode::PageUp), press(KeyCode::PageUp)]).await;
        assert_eq!(review(&app).scroll, 0);
        send(&mut app, &[press(KeyCode::PageDown); 5]).await;
        assert_eq!(review(&app).scroll, 30);
    }

    #[tokio::test]
    async fn on_production_j_and_k_belong_to_the_name_and_the_arrows_still_scroll() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        let review_box = app.review.as_mut().unwrap();
        review_box.input.production = true;
        review_box.max_scroll = 30;
        review_box.scroll = 0;

        send(&mut app, &[letter('j'), letter('k'), press(KeyCode::Down)]).await;
        assert_eq!(review(&app).typed.input, "jk");
        assert_eq!(review(&app).scroll, 1);

        // A wrong name: nothing is saved, and the box stays.
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(
            message(&app),
            Some("The name does not match. Nothing was saved.")
        );
        assert!(fake.calls().is_empty());

        // The message goes with Esc; the box is not asked to close by it.
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(!review(&app).discard_asked);
        send(
            &mut app,
            &[press(KeyCode::Backspace), press(KeyCode::Backspace)],
        )
        .await;
        type_text(&mut app, "/qa/app/env").await;
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(app.review.is_none());
        assert_eq!(fake.writes(), 1);
    }

    #[tokio::test]
    async fn ctrl_c_asks_before_it_throws_an_edited_text_away_and_quits_the_second_time() {
        // In the review box.
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        send(&mut app, &[ctrl('c')]).await;
        assert!(!app.should_quit);
        assert!(review(&app).discard_asked);
        assert_eq!(review(&app).input.new_text, "A=1\nB=2\nC=4");
        // Any other key keeps the text, as after Esc.
        send(&mut app, &[letter('n')]).await;
        assert!(!review(&app).discard_asked);
        assert!(!app.should_quit);
        // y throws it away and does not quit.
        send(&mut app, &[ctrl('C'), letter('y')]).await;
        assert!(app.review.is_none());
        assert!(!app.should_quit);
        assert_eq!(fake.writes(), 0);
        // Nothing is left to lose: now Ctrl-c quits at once.
        send(&mut app, &[ctrl('c')]).await;
        assert!(app.should_quit);

        // Twice in a row quits.
        let (mut app, _) = reviewing("A=1\nB=2\nC=4");
        send(&mut app, &[ctrl('c'), ctrl('c')]).await;
        assert!(app.should_quit);
        // After Esc the question is on screen already: one Ctrl-c quits.
        let (mut app, _) = reviewing("A=1\nB=2\nC=4");
        send(&mut app, &[press(KeyCode::Esc), ctrl('c')]).await;
        assert!(app.should_quit);

        // With a name to type, the c is not typed into the field.
        let (mut app, _) = reviewing("A=1\nB=2\nC=4");
        app.review.as_mut().unwrap().input.production = true;
        send(&mut app, &[ctrl('c')]).await;
        assert!(!app.should_quit);
        assert_eq!(review(&app).typed.input, "");

        // In the conflict box.
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        send(&mut app, &[press(KeyCode::Enter), ctrl('c')]).await;
        assert!(!app.should_quit);
        assert!(review(&app).discard_asked);
        assert!(review(&app).conflict.is_some());
        send(&mut app, &[ctrl('c')]).await;
        assert!(app.should_quit);
    }

    #[tokio::test]
    async fn ctrl_c_in_a_changed_secret_form_asks_first() {
        let mut app = secrets();
        secret_form(&mut app, r#"{"user":"shop"}"#);
        // Nothing typed: nothing to lose.
        let mut unchanged = app.clone();
        send(&mut unchanged, &[ctrl('c')]).await;
        assert!(unchanged.should_quit);

        type_text(&mut app, "2").await;
        send(&mut app, &[ctrl('c')]).await;
        assert!(!app.should_quit);
        assert!(app.discard_form_asked);
        assert_eq!(
            app.secrets.form.as_ref().unwrap().rows[0].value.input,
            "shop2"
        );
        // Another key keeps the form.
        send(&mut app, &[letter('n')]).await;
        assert!(!app.discard_form_asked);
        assert!(app.secrets.form.is_some());
        // Twice quits.
        send(&mut app, &[ctrl('c'), ctrl('c')]).await;
        assert!(app.should_quit);

        // A new secret with something typed asks too.
        let mut app = secrets();
        send(&mut app, &[letter('a')]).await;
        type_text(&mut app, "qa/new").await;
        send(&mut app, &[ctrl('c')]).await;
        assert!(!app.should_quit);
        assert!(app.discard_form_asked);
    }

    #[tokio::test]
    async fn the_value_of_a_name_that_was_taken_is_used_for_the_next_try() {
        let mut app = parameters();
        send(&mut app, &[letter('a')]).await;
        type_text(&mut app, "qa/new").await;
        // What the refused try left behind.
        app.add_value = Some(String::from("{\"mine\": 1}"));
        give_clients(&mut app);
        send(&mut app, &[press(KeyCode::Enter)]).await;
        let review = review(&app);
        assert_eq!(review.question(), "Create /qa/new?");
        assert_eq!(review.input.new_text, "{\"mine\": 1}");
        assert_eq!(app.add_value, None);

        // Closing the form, or opening it anew, forgets the value.
        let mut app = parameters();
        send(&mut app, &[letter('a')]).await;
        app.add_value = Some(String::from("kept"));
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert_eq!(app.add_value, None);
        app.add_value = Some(String::from("kept"));
        send(&mut app, &[letter('a')]).await;
        assert_eq!(app.add_value, None);
    }

    #[tokio::test]
    async fn the_keys_of_the_conflict_box() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(review(&app).conflict.is_some());

        // Enter writes nothing here, whatever else is pressed.
        send(&mut app, &[press(KeyCode::Enter), letter('y'), letter('s')]).await;
        assert_eq!(fake.writes(), 0);
        assert!(review(&app).conflict.is_some());

        send(&mut app, &[press(KeyCode::Tab)]).await;
        assert_eq!(
            review(&app).conflict.as_ref().unwrap().view,
            ConflictView::Yours
        );

        // j and k scroll here also on production: no name is typed in this box.
        let review_box = app.review.as_mut().unwrap();
        review_box.input.production = true;
        review_box.conflict.as_mut().unwrap().max_scroll = 5;
        review_box.conflict.as_mut().unwrap().scroll = 0;
        send(&mut app, &[letter('j'), letter('j'), letter('k')]).await;
        assert_eq!(review(&app).conflict.as_ref().unwrap().scroll, 1);
        assert_eq!(review(&app).typed.input, "");

        // o: back to the review. One key did not overwrite anything.
        send(&mut app, &[letter('o')]).await;
        assert!(review(&app).conflict.is_none());
        assert_eq!(fake.writes(), 0);
        assert_eq!(
            review(&app).note.as_deref(),
            Some("This replaces the change of maya.rivera (version 4).")
        );
        // And on production Enter alone is still not enough.
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(fake.writes(), 0);
    }

    #[tokio::test]
    async fn m_merges_when_it_is_safe_and_says_why_when_it_is_not() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        send(&mut app, &[press(KeyCode::Enter), letter('m')]).await;
        assert!(review(&app).conflict.is_none());
        assert_eq!(review(&app).input.new_text, "A=1\nB=5\nC=4");
        assert_eq!(fake.writes(), 0);
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(fake.item().unwrap().text, "A=1\nB=5\nC=4");

        let (mut app, fake) = reviewing("A=1\nB=6\nC=3");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        send(&mut app, &[press(KeyCode::Enter), letter('m')]).await;
        assert!(review(&app).conflict.is_some());
        assert_eq!(
            message(&app),
            Some("Both changed B: merge by hand with Ctrl-e")
        );
    }

    #[tokio::test]
    async fn esc_in_the_conflict_box_asks_the_same_question() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        send(&mut app, &[press(KeyCode::Enter), press(KeyCode::Esc)]).await;
        assert!(review(&app).discard_asked);
        send(&mut app, &[letter('n')]).await;
        assert!(review(&app).conflict.is_some());
        send(&mut app, &[press(KeyCode::Esc), letter('Y')]).await;
        assert!(app.review.is_none());
        assert_eq!(fake.item().unwrap().text, "A=1\nB=5\nC=3");
    }

    #[tokio::test]
    async fn enter_in_the_add_form_opens_the_review_and_adds_nothing_yet() {
        let mut app = parameters();
        give_clients(&mut app);
        send(&mut app, &[letter('a')]).await;
        type_text(&mut app, "prod/app/flags").await;
        send(&mut app, &[press(KeyCode::Enter)]).await;

        let review = review(&app);
        assert_eq!(review.question(), "Create /prod/app/flags?");
        assert_eq!(review.input.new_text, "{}");
        assert!(!app
            .parameter_stores
            .items
            .contains(&"/prod/app/flags".to_string()));

        // Esc, y: back in the list, nothing added.
        send(&mut app, &[press(KeyCode::Esc), letter('y')]).await;
        assert!(app.review.is_none());
        assert!(!app.add_ps.0);
        assert_eq!(app.parameter_stores.items.len(), 3);
    }

    /// The edit form of the selected secret, started from version 3.
    fn secret_form(app: &mut App, value: &str) {
        let mut form = SecretForm::new_edit("qa/app/db", "", value);
        form.version_id = Some(String::from("3"));
        app.secrets.form = Some(form);
        app.input_mode = InputMode::Editing;
    }

    #[tokio::test]
    async fn ctrl_s_in_the_secret_form_opens_the_review_and_ctrl_e_goes_back_to_the_form() {
        let mut app = secrets();
        give_clients(&mut app);
        secret_form(&mut app, r#"{"user":"shop"}"#);
        type_text(&mut app, "2").await;
        send(&mut app, &[ctrl('s')]).await;

        let review = review(&app);
        assert_eq!(review.question(), "Save qa/app/db?");
        assert_eq!(review.input.new_text, r#"{"user":"shop2"}"#);
        assert!(app.secrets.form.is_some());

        // Typing now goes nowhere: the box is on top of the form.
        type_text(&mut app, "x").await;
        assert_eq!(
            app.secrets.form.as_ref().unwrap().rows[0].value.input,
            "shop2"
        );

        send(&mut app, &[ctrl('e')]).await;
        assert!(app.review.is_none());
        type_text(&mut app, "3").await;
        assert_eq!(
            app.secrets.form.as_ref().unwrap().rows[0].value.input,
            "shop23"
        );
    }

    #[tokio::test]
    async fn esc_in_a_secret_form_with_changes_asks_before_closing() {
        let mut app = secrets();
        secret_form(&mut app, r#"{"user":"shop"}"#);
        type_text(&mut app, "2").await;

        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(app.discard_form_asked);
        assert!(app.secrets.form.is_some());

        // Another key keeps the form, and is not typed into it.
        send(&mut app, &[letter('n')]).await;
        assert!(!app.discard_form_asked);
        assert_eq!(
            app.secrets.form.as_ref().unwrap().rows[0].value.input,
            "shop2"
        );

        send(&mut app, &[press(KeyCode::Esc), letter('y')]).await;
        assert!(app.secrets.form.is_none());
        assert_eq!(message(&app), Some("Discarded. Nothing was saved."));

        // Nothing typed: the form closes at once, as before.
        secret_form(&mut app, r#"{"user":"shop"}"#);
        app.status = None;
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(app.secrets.form.is_none());
        assert!(!app.discard_form_asked);

        // The same for a new secret.
        send(&mut app, &[letter('a')]).await;
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(app.secrets.form.is_none());
        send(&mut app, &[letter('a')]).await;
        type_text(&mut app, "dev/new").await;
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(app.discard_form_asked);
        assert!(app.secrets.form.is_some());
    }

    #[tokio::test]
    async fn in_read_only_mode_the_review_does_not_open_from_any_key() {
        let mut app = App::new(Args {
            read_only: true,
            ..Args::default()
        });
        app.parameter_stores.items = vec!["/qa/app/env".to_string()];
        app.set_ps_list();
        app.list_select(0);
        give_clients(&mut app);
        send(&mut app, &[letter('e'), letter('a'), press(KeyCode::Enter)]).await;
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
    }

    /// Parameter Store with the parameters /p/00 to /p/29, the fifth one
    /// selected, in panels that show ten rows at once.
    fn thirty_parameters() -> App {
        use ratatui::layout::Rect;

        let mut app = App::new(Args::default());
        app.parameter_stores.items = (0..30).map(|i| format!("/p/{i:02}")).collect();
        app.set_ps_list();
        app.list_select(4);
        app.areas.list = Rect::new(0, 9, 30, 12);
        app.areas.details = Rect::new(30, 9, 70, 13);
        app
    }

    /// The same list as secrets.
    fn thirty_secrets() -> App {
        let mut app = thirty_parameters();
        app.service = Service::SecretsManager;
        app.secrets.set_entries(
            (0..30)
                .map(|i| SecretEntry {
                    name: format!("/p/{i:02}"),
                    ..SecretEntry::default()
                })
                .collect(),
        );
        app.secrets.apply_filter("");
        app.list_select(4);
        app
    }

    fn name(app: &App) -> String {
        app.selected_name().unwrap_or_default()
    }

    #[tokio::test]
    async fn g_home_end_and_the_page_keys_move_in_both_lists() {
        for mut app in [thirty_parameters(), thirty_secrets()] {
            let service = app.service.label();
            send(&mut app, &[letter('G')]).await;
            assert_eq!(name(&app), "/p/29", "{service}");
            send(&mut app, &[letter('g')]).await;
            assert_eq!(name(&app), "/p/00", "{service}");
            send(&mut app, &[press(KeyCode::End)]).await;
            assert_eq!(name(&app), "/p/29", "{service}");
            send(&mut app, &[press(KeyCode::Home)]).await;
            assert_eq!(name(&app), "/p/00", "{service}");

            // One screen of rows: ten.
            send(&mut app, &[press(KeyCode::PageDown)]).await;
            assert_eq!(name(&app), "/p/10", "{service}");
            send(&mut app, &[press(KeyCode::PageDown); 5]).await;
            assert_eq!(name(&app), "/p/29", "{service}");
            send(&mut app, &[press(KeyCode::PageUp)]).await;
            assert_eq!(name(&app), "/p/19", "{service}");

            // j and k still go around the ends.
            send(&mut app, &[letter('G'), letter('j')]).await;
            assert_eq!(name(&app), "/p/00", "{service}");
            assert_eq!(message(&app), None, "{service}");
        }
    }

    #[tokio::test]
    async fn with_the_focus_on_the_value_the_same_keys_scroll_it() {
        for mut app in [thirty_parameters(), thirty_secrets()] {
            let service = app.service.label();
            app.details_lines = 100;
            send(&mut app, &[letter('l'), letter('G')]).await;
            // The last screen of ten rows, and the list stays where it is.
            assert_eq!(app.vertical_scroll, 90, "{service}");
            assert_eq!(name(&app), "/p/04", "{service}");
            send(&mut app, &[letter('g')]).await;
            assert_eq!(app.vertical_scroll, 0, "{service}");
            send(&mut app, &[press(KeyCode::End)]).await;
            assert_eq!(app.vertical_scroll, 90, "{service}");
            send(&mut app, &[press(KeyCode::Home)]).await;
            assert_eq!(app.vertical_scroll, 0, "{service}");
            send(&mut app, &[press(KeyCode::PageDown); 2]).await;
            assert_eq!(app.vertical_scroll, 20, "{service}");
            send(&mut app, &[press(KeyCode::PageUp)]).await;
            assert_eq!(app.vertical_scroll, 10, "{service}");
            assert_eq!(name(&app), "/p/04", "{service}");

            // Back in the list they move the cursor again.
            send(&mut app, &[letter('h'), letter('G')]).await;
            assert_eq!(name(&app), "/p/29", "{service}");
        }
    }

    #[tokio::test]
    async fn in_the_filter_box_home_and_end_still_move_the_cursor_and_letters_are_text() {
        for mut app in [thirty_parameters(), thirty_secrets()] {
            send(&mut app, &[letter('/')]).await;
            type_text(&mut app, "gGsnNc").await;
            assert_eq!(app.search.1.input, "gGsnNc");
            send(&mut app, &[press(KeyCode::Home)]).await;
            assert_eq!(app.search.1.character_index, 0);
            send(&mut app, &[press(KeyCode::End)]).await;
            assert_eq!(app.search.1.character_index, 6);
            assert!(app.copy_menu.is_none());
        }
    }

    #[tokio::test]
    async fn s_changes_the_order_of_the_list_on_screen() {
        use crate::app::find::Sort;

        let mut app = thirty_parameters();
        send(&mut app, &[letter('s')]).await;
        assert_eq!(app.parameter_stores.sort, Sort::Newest);
        assert_eq!(app.secrets.sort, Sort::Name);
        assert_eq!(name(&app), "/p/04");
        send(&mut app, &[letter('S')]).await;
        assert_eq!(app.parameter_stores.sort, Sort::Name);

        let mut app = thirty_secrets();
        send(&mut app, &[letter('s')]).await;
        assert_eq!(app.secrets.sort, Sort::Newest);
        assert_eq!(app.parameter_stores.sort, Sort::Name);

        // With Ctrl or Alt held it is not this key.
        for mut app in [thirty_parameters(), thirty_secrets()] {
            send(&mut app, &[ctrl('s'), held('s', KeyModifiers::ALT)]).await;
            assert_eq!(app.parameter_stores.sort, Sort::Name);
            assert_eq!(app.secrets.sort, Sort::Name);
        }
    }

    #[tokio::test]
    async fn esc_in_a_list_takes_the_filter_off_before_anything_else() {
        for mut app in [thirty_parameters(), thirty_secrets()] {
            let service = app.service.label();
            send(&mut app, &[letter('/')]).await;
            type_text(&mut app, "/p/1").await;
            // Esc in the box closes the box: the filter stays on.
            send(&mut app, &[press(KeyCode::Esc)]).await;
            assert!(!app.search.0, "{service}");
            assert_eq!(app.list_len(), 10, "{service}");
            send(&mut app, &[letter('j'), letter('j')]).await;
            assert_eq!(name(&app), "/p/12", "{service}");

            // A message is closed first, as everywhere.
            app.set_info("done");
            send(&mut app, &[press(KeyCode::Esc)]).await;
            assert_eq!(message(&app), None, "{service}");
            assert_eq!(app.list_len(), 10, "{service}");

            send(&mut app, &[press(KeyCode::Esc)]).await;
            assert_eq!(app.search.1.input, "", "{service}");
            assert_eq!(app.list_len(), 30, "{service}");
            assert_eq!(name(&app), "/p/12", "{service}");

            // Without a filter Esc does nothing in a list.
            send(&mut app, &[press(KeyCode::Esc)]).await;
            assert_eq!(name(&app), "/p/12", "{service}");
            assert!(!app.should_quit && !app.popup_open(), "{service}");
        }
    }

    #[tokio::test]
    async fn n_and_capital_n_jump_between_the_matches_of_the_value() {
        for mut app in [thirty_parameters(), thirty_secrets()] {
            app.search.1 = UserInput::with_text("x");
            app.value_matches = 3;
            send(&mut app, &[letter('n'), letter('n')]).await;
            assert_eq!(app.value_match, 2);
            send(&mut app, &[letter('N')]).await;
            assert_eq!(app.value_match, 1);
            assert!(app.value_match_jump);
            assert_eq!(message(&app), None);
        }
    }

    #[tokio::test]
    async fn c_opens_the_copy_menu_and_a_capital_c_still_compares() {
        for mut app in [thirty_parameters(), thirty_secrets()] {
            let service = app.service.label();
            send(&mut app, &[letter('c')]).await;
            assert!(app.copy_menu.is_some(), "{service}");
            assert!(app.popup_open(), "{service}");

            // The menu takes the keys: nothing under it reacts.
            send(&mut app, &[letter('a'), letter('/'), letter('s')]).await;
            assert!(!app.add_ps.0 && !app.search.0, "{service}");
            assert!(app.secrets.form.is_none(), "{service}");
            assert_eq!(name(&app), "/p/04", "{service}");

            send(&mut app, &[press(KeyCode::Esc)]).await;
            assert!(app.copy_menu.is_none(), "{service}");

            send(&mut app, &[held('C', KeyModifiers::SHIFT)]).await;
            assert!(app.copy_menu.is_none(), "{service}");
            assert!(app.compare.is_some(), "{service}");
        }
    }

    #[tokio::test]
    async fn the_copy_menu_copies_the_name_with_enter() {
        use crate::app::clipboard::COPIED;

        COPIED.with(|copied| copied.borrow_mut().clear());
        let mut app = thirty_parameters();
        send(&mut app, &[letter('c'), press(KeyCode::Enter)]).await;
        assert!(app.copy_menu.is_none());
        COPIED.with(|copied| assert_eq!(*copied.borrow(), ["/p/04"]));
        assert_eq!(
            message(&app),
            Some("Copied the name `/p/04` to the clipboard.")
        );
    }

    #[tokio::test]
    async fn the_new_keys_read_only_so_read_only_mode_lets_them_through() {
        for mut app in [thirty_parameters(), thirty_secrets()] {
            app.session.read_only = true;
            send(
                &mut app,
                &[letter('G'), letter('s'), letter('c'), press(KeyCode::Esc)],
            )
            .await;
            assert_eq!(message(&app), None);
            assert_eq!(name(&app), "/p/29");
        }
    }

    #[tokio::test]
    async fn in_the_filter_of_the_history_view_every_letter_is_text() {
        let mut app = parameters();
        app.list_select(1);
        app.history = Some(history());
        send(&mut app, &[letter('/')]).await;
        assert!(app.history.as_ref().unwrap().filter_open);

        // Letters that are keys of the view, and of what is under it.
        type_text(&mut app, "qmzRH?gdc").await;
        let history = app.history.as_ref().unwrap();
        assert_eq!(history.filter.input, "qmzRH?gdc");
        assert!(history.show_chart && !app.show_help && !app.copy_view);
        assert!(app.review.is_none() && message(&app).is_none());
        assert!(app.mouse_enabled);

        // Ctrl-c still quits from the field.
        let mut quitting = app.clone();
        send(&mut quitting, &[ctrl('c')]).await;
        assert!(quitting.should_quit);

        // Esc takes the filter off and closes the field; the view stays.
        send(&mut app, &[press(KeyCode::Esc)]).await;
        let history = app.history.as_ref().unwrap();
        assert!(!history.filter_open);
        assert_eq!(history.filter.input, "");
        // The next Esc closes the view.
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(app.history.is_none());
    }

    #[tokio::test]
    async fn a_filter_of_the_history_view_stays_after_enter_until_esc() {
        let mut app = parameters();
        app.list_select(1);
        app.history = Some(history());
        send(&mut app, &[letter('/')]).await;
        type_text(&mut app, "b=").await;
        send(&mut app, &[press(KeyCode::Enter)]).await;
        let history = app.history.as_ref().unwrap();
        assert!(!history.filter_open);
        // Only v2 added the line B=2.
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.entries[0].label, "v2");

        // The keys of the view work again.
        send(&mut app, &[letter('g')]).await;
        assert!(!app.history.as_ref().unwrap().show_chart);

        send(&mut app, &[press(KeyCode::Esc)]).await;
        let history = app.history.as_ref().unwrap();
        assert_eq!(history.entries.len(), 2);
        assert_eq!(history.filter.input, "");
        send(&mut app, &[letter('q')]).await;
        assert!(app.history.is_none());
    }
}
