//! Key handling for the Secrets Manager view.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::input::user_input::{InputMode, UserInput};
use crate::app::secrets::DeletePrompt;
use crate::app::{editor, App, SelectedTab, Service};
use crate::tui::Tui;

pub async fn update(app: &mut App, key_event: KeyEvent, tui: &mut Tui) {
    if key_event.kind != KeyEventKind::Press {
        return;
    }

    let ctrl = key_event.modifiers.contains(KeyModifiers::CONTROL);

    if ctrl && matches!(key_event.code, KeyCode::Char('c') | KeyCode::Char('C')) {
        app.quit();
    } else if app.secrets.form.is_some() {
        form_keys(app, key_event, ctrl, tui).await;
    } else if app.secrets.delete.open {
        delete_keys(app, key_event, ctrl, tui).await;
    } else if app.search.0 {
        search_keys(app, key_event);
    } else {
        normal_keys(app, key_event, ctrl, tui).await;
    }
}

/// Applies a text-editing key to an input. Returns false for any other key.
fn edit_input(input: &mut UserInput, key_event: KeyEvent) -> bool {
    let plain = !key_event
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);

    match key_event.code {
        KeyCode::Char(c) if plain => input.enter_char(c),
        KeyCode::Backspace => input.delete_char(),
        KeyCode::Left => input.move_cursor_left(),
        KeyCode::Right => input.move_cursor_right(),
        KeyCode::Home => input.move_cursor_home(),
        KeyCode::End => input.move_cursor_end(),
        _ => return false,
    }
    true
}

async fn normal_keys(app: &mut App, key_event: KeyEvent, ctrl: bool, tui: &mut Tui) {
    match key_event.code {
        KeyCode::Tab => app.switch_service(),
        KeyCode::Char('?') => app.show_help = !app.show_help,
        KeyCode::Char('/') => app.toggle_search(),
        KeyCode::Char('y') | KeyCode::Char('Y') => app.copy_selected_value(),
        KeyCode::Char('m') | KeyCode::Char('M') => super::toggle_mouse(app, tui),
        KeyCode::Char('z') | KeyCode::Char('Z') => super::open_copy_view(app, tui),
        KeyCode::Char('D') if !key_event.modifiers.contains(KeyModifiers::CONTROL) => {
            app.open_duplicate()
        }
        KeyCode::Char('H') => {
            tui.draw_busy(app, "Reading history");
            app.open_history().await;
        }

        KeyCode::Char('d') | KeyCode::Char('D')
            if ctrl && app.secrets.selected_name().is_some() =>
        {
            app.secrets.delete = DeletePrompt {
                open: true,
                ..DeletePrompt::default()
            };
            app.input_mode = InputMode::Editing;
        }
        // Ctrl-d with nothing selected does nothing.
        KeyCode::Char('d') | KeyCode::Char('D') if ctrl => {}
        KeyCode::Char('r') | KeyCode::Char('R') if ctrl => {
            tui.draw_busy(app, "Restoring secret");
            app.restore_selected_secret().await;
        }
        KeyCode::Char('r') | KeyCode::Char('R') => app.start_load(Service::SecretsManager, true),

        KeyCode::Char('a') | KeyCode::Char('A') => app.open_create_secret_form(),
        KeyCode::Char('e') | KeyCode::Enter => {
            tui.draw_busy(app, "Retrieving secret value");
            app.open_edit_secret_form().await;
        }
        KeyCode::Char('v') | KeyCode::Char('V') => {
            if app.secrets.selected_value().is_none() {
                tui.draw_busy(app, "Retrieving secret value");
            }
            app.toggle_secret_value().await;
        }
        KeyCode::Char('p') | KeyCode::Char('P') => {
            app.secrets.plaintext_view = !app.secrets.plaintext_view;
            app.reset_details_scroll();
        }

        KeyCode::Down | KeyCode::Char('j') => match app.selected_tab {
            SelectedTab::Details => app.scroll_details(1),
            SelectedTab::List => {
                app.reset_details_scroll();
                app.secrets.next();
            }
        },
        KeyCode::Up | KeyCode::Char('k') => match app.selected_tab {
            SelectedTab::Details => app.scroll_details(-1),
            SelectedTab::List => {
                app.reset_details_scroll();
                app.secrets.previous();
            }
        },
        KeyCode::Right | KeyCode::Char('l') => app.selected_tab = SelectedTab::Details,
        KeyCode::Left | KeyCode::Char('h') => app.selected_tab = SelectedTab::List,
        _ => {}
    }
}

fn search_keys(app: &mut App, key_event: KeyEvent) {
    match key_event.code {
        KeyCode::Enter | KeyCode::Esc => app.toggle_search(),
        KeyCode::Down => {
            app.reset_details_scroll();
            app.secrets.next();
        }
        KeyCode::Up => {
            app.reset_details_scroll();
            app.secrets.previous();
        }
        _ => {
            if edit_input(&mut app.search.1, key_event) {
                app.reset_details_scroll();
                app.secrets.apply_filter(&app.search.1.input);
                if !app.secrets.display_items.is_empty() {
                    app.secrets.state.select(Some(0));
                }
            }
        }
    }
}

async fn form_keys(app: &mut App, key_event: KeyEvent, ctrl: bool, tui: &mut Tui) {
    let Some(form) = app.secrets.form.as_mut() else {
        return;
    };

    match key_event.code {
        KeyCode::Esc => {
            app.secrets.form = None;
            app.input_mode = InputMode::Normal;
        }
        KeyCode::Char('s') | KeyCode::Char('S') if ctrl => {
            tui.draw_busy(app, "Saving secret");
            if app.save_secret_form().await {
                app.input_mode = InputMode::Normal;
            }
        }
        KeyCode::Char('n') | KeyCode::Char('N') if ctrl => form.add_row(),
        KeyCode::Char('x') | KeyCode::Char('X') if ctrl => form.remove_row(),
        KeyCode::Char('p') | KeyCode::Char('P') if ctrl => {
            if let Err(err) = form.toggle_mode() {
                app.set_error(err);
            }
        }
        KeyCode::Char('e') | KeyCode::Char('E') if ctrl => edit_form_in_editor(app, tui),
        KeyCode::Tab | KeyCode::Down | KeyCode::Enter => form.focus_next(),
        KeyCode::BackTab | KeyCode::Up => form.focus_previous(),
        _ => {
            if let Some(input) = form.active_input() {
                edit_input(input, key_event);
            }
        }
    }
}

/// Opens the form's secret value in `$EDITOR`.
fn edit_form_in_editor(app: &mut App, tui: &mut Tui) {
    let Some(form) = app.secrets.form.as_mut() else {
        return;
    };
    let text = match form.editor_text() {
        Ok(text) => text,
        Err(err) => {
            app.set_error(err);
            return;
        }
    };
    let extension = if form.kv_mode { "json" } else { "txt" };

    let _ = tui.init_vim();
    let edited = editor::edit_text(&text, extension);
    let _ = tui.exit_vim();

    match edited {
        Ok(edited) => form.apply_editor_text(&edited),
        Err(err) => app.set_error(format!("Could not open the editor. {err}")),
    }
}

async fn delete_keys(app: &mut App, key_event: KeyEvent, ctrl: bool, tui: &mut Tui) {
    match key_event.code {
        KeyCode::Esc => {
            app.secrets.delete.open = false;
            app.input_mode = InputMode::Normal;
        }
        KeyCode::Char('f') | KeyCode::Char('F') if ctrl => {
            app.secrets.delete.force = !app.secrets.delete.force;
        }
        KeyCode::Up => app.secrets.delete.longer_window(),
        KeyCode::Down => app.secrets.delete.shorter_window(),
        KeyCode::Enter => {
            let confirmed = app
                .secrets
                .selected_name()
                .is_some_and(|name| *name == app.secrets.delete.input.input);
            if confirmed {
                tui.draw_busy(app, "Deleting secret");
                app.delete_selected_secret().await;
                app.secrets.delete.open = false;
                app.input_mode = InputMode::Normal;
            } else {
                app.set_error("The name does not match. Nothing was deleted.");
            }
        }
        _ => {
            edit_input(&mut app.secrets.delete.input, key_event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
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
}
