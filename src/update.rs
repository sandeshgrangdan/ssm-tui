use aws_sdk_ssm::types::{ParameterTier, ParameterType};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::input::user_input::{InputMode, UserInput};
use crate::app::Service;
use crate::app::{App, SelectedTab};
use crate::tui::Tui;

mod history;
pub mod mouse;
mod secrets;

async fn open_editor(app: &mut App, tui: &mut Tui) {
    let _ = tui.init_vim();

    let result = app.launch_vim().await;

    let _ = tui.exit_vim();

    if let Err(err) = result {
        app.set_error(err);
    }
}

/// Enter in the add form. A parameter with the data type text or json starts
/// as `{}`, to be filled in with `e`. Any other data type is checked by AWS,
/// so its first value is asked for in the editor before anything is added.
async fn add_parameter(app: &mut App, tui: &mut Tui) {
    // A name that is empty or already exists is refused here, before the
    // editor opens and before AWS is asked.
    let name_check = app.check_new_name(&app.add_ps.1.input);
    if let Some(problem) = name_check.problem("parameter") {
        app.set_error(problem);
        return;
    }
    let data_type = app.new_data_type();

    let first_value = if crate::app::aws::parameter_store::starts_empty(data_type) {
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

    tui.draw_busy(app, "Adding parameter");
    app.add(first_value).await;
}

fn help_keys(app: &mut App, key_event: KeyEvent) {
    match key_event.code {
        KeyCode::Char('c') | KeyCode::Char('C') if key_event.modifiers == KeyModifiers::CONTROL => {
            app.quit()
        }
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
    let ctrl = key_event.modifiers == KeyModifiers::CONTROL;
    let Some(duplicate) = app.duplicate.as_mut() else {
        return;
    };
    match key_event.code {
        KeyCode::Char('c') | KeyCode::Char('C') if ctrl => app.quit(),
        KeyCode::Esc => app.duplicate = None,
        KeyCode::Enter => {
            if app.duplicate_problem().is_none() {
                tui.draw_busy(app, "Duplicating");
            }
            app.duplicate_selected().await;
        }
        // The name moves on to the next environment, when it has one.
        KeyCode::Tab if !duplicate.cycle_environment() => app.set_error(
            "No dev, qa, uat or prod part in this name to change. Edit the name by hand.",
        ),
        KeyCode::Tab => {}
        KeyCode::Char(to_insert) if !ctrl => duplicate.input.enter_char(to_insert),
        KeyCode::Backspace => duplicate.input.delete_char(),
        KeyCode::Left => duplicate.input.move_cursor_left(),
        KeyCode::Right => duplicate.input.move_cursor_right(),
        KeyCode::Home => duplicate.input.move_cursor_home(),
        KeyCode::End => duplicate.input.move_cursor_end(),
        _ => {}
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
        KeyCode::Char('c') | KeyCode::Char('C') if key_event.modifiers == KeyModifiers::CONTROL => {
            app.quit()
        }
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('z') | KeyCode::Char('Z') => {
            app.copy_view = false;
            // Back to how the mouse was.
            tui.set_mouse(app.mouse_enabled);
        }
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

pub async fn update(app: &mut App, key_event: KeyEvent, tui: &mut Tui) {
    // The help page takes every key while it is open, so that reading it
    // can't trigger an action underneath.
    if app.show_help {
        if key_event.kind == KeyEventKind::Press {
            help_keys(app, key_event);
        }
        return;
    }

    // So does the copy view.
    if app.copy_view {
        if key_event.kind == KeyEventKind::Press {
            copy_view_keys(app, key_event, tui);
        }
        return;
    }

    // And the duplicate box.
    if app.duplicate.is_some() {
        if key_event.kind == KeyEventKind::Press {
            duplicate_keys(app, key_event, tui).await;
        }
        return;
    }

    // And the history view.
    if app.history.is_some() {
        if key_event.kind == KeyEventKind::Press {
            // The mouse can be turned off here too, to select text by dragging.
            if matches!(key_event.code, KeyCode::Char('m') | KeyCode::Char('M')) {
                toggle_mouse(app, tui);
            } else if matches!(key_event.code, KeyCode::Char('z') | KeyCode::Char('Z')) {
                open_copy_view(app, tui);
            } else {
                history::keys(app, key_event);
            }
        }
        return;
    }

    if app.service == Service::SecretsManager {
        return secrets::update(app, key_event, tui).await;
    }

    match app.input_mode {
        InputMode::Normal => match key_event.code {
            KeyCode::Tab => app.switch_service(),
            KeyCode::Char('d') | KeyCode::Char('D')
                if key_event.modifiers == KeyModifiers::CONTROL =>
            {
                app.delete_ps.0 = !app.delete_ps.0;
                app.input_mode = InputMode::Editing;
            }
            KeyCode::Char('c') | KeyCode::Char('C')
                if key_event.modifiers == KeyModifiers::CONTROL =>
            {
                app.quit();
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                app.start_load(Service::ParameterStore, true);
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                app.add_ps.0 = !app.add_ps.0;
                app.add_ps_desc.0 = false;
                if app.add_ps.1.input.is_empty() {
                    app.add_ps.1.input = String::from("/");
                }
                app.add_ps.1.character_index = app.add_ps.1.input.len();
                app.input_mode = InputMode::Editing
            }
            KeyCode::Down | KeyCode::Char('j') => match app.selected_tab {
                SelectedTab::Details => app.scroll_details(1),
                SelectedTab::List => {
                    app.clear_scrol();
                    app.vertical_scroll = 0;
                    app.vertical_scroll_state = app.vertical_scroll_state.position(0);
                    app.parameter_stores.next()
                }
            },
            KeyCode::Up | KeyCode::Char('k') => match app.selected_tab {
                SelectedTab::Details => app.scroll_details(-1),
                SelectedTab::List => {
                    app.clear_scrol();
                    app.vertical_scroll = 0;
                    app.vertical_scroll_state = app.vertical_scroll_state.position(0);
                    app.parameter_stores.previous()
                }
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
            KeyCode::Char('D') => app.open_duplicate(),
            KeyCode::Char('H') => {
                tui.draw_busy(app, "Reading history");
                app.open_history().await;
            }
            KeyCode::Char('e') | KeyCode::Enter => open_editor(app, tui).await,
            _ => {}
        },
        InputMode::Editing if key_event.kind == KeyEventKind::Press && app.search.0 => {
            match key_event.code {
                KeyCode::Enter => app.toggle_search(),
                KeyCode::Char(to_insert) => {
                    app.parameter_stores.state.select(Some(0));
                    app.search.1.enter_char(to_insert);
                }
                KeyCode::Backspace => {
                    app.parameter_stores.state.select(Some(0));
                    app.search.1.delete_char();
                }
                KeyCode::Left => {
                    app.parameter_stores.state.select(Some(0));
                    app.search.1.move_cursor_left();
                }
                KeyCode::Right => {
                    app.parameter_stores.state.select(Some(0));
                    app.search.1.move_cursor_right();
                }
                KeyCode::Down => {
                    app.clear_scrol();
                    app.parameter_stores.next()
                }
                KeyCode::Up => {
                    app.clear_scrol();
                    app.parameter_stores.previous()
                }
                KeyCode::Esc => {
                    app.toggle_search();
                }
                _ => {}
            }
        }
        InputMode::Editing
            if key_event.kind == KeyEventKind::Press && (app.add_ps.0 || app.add_ps_desc.0) =>
        {
            // The list of data types takes the keys while it is open.
            if app.data_type_picker.is_some() {
                match key_event.code {
                    KeyCode::Char('c') | KeyCode::Char('C')
                        if key_event.modifiers == KeyModifiers::CONTROL =>
                    {
                        app.quit()
                    }
                    KeyCode::Enter => app.choose_data_type(),
                    KeyCode::Esc => app.data_type_picker = None,
                    KeyCode::Down | KeyCode::Tab => app.move_data_type_picker(1),
                    KeyCode::Up | KeyCode::BackTab => app.move_data_type_picker(-1),
                    // Ctrl-d again also moves on, as it did before.
                    KeyCode::Char('d') | KeyCode::Char('D')
                        if key_event.modifiers == KeyModifiers::CONTROL =>
                    {
                        app.move_data_type_picker(1)
                    }
                    KeyCode::Char(letter) => app.jump_data_type_picker(letter),
                    _ => {}
                }
                return;
            }

            match key_event.code {
                KeyCode::Char('s') | KeyCode::Char('S')
                    if key_event.modifiers == KeyModifiers::CONTROL =>
                {
                    app.ps_type = match &app.ps_type {
                        ParameterType::String => ParameterType::SecureString,
                        ParameterType::SecureString => ParameterType::StringList,
                        ParameterType::StringList => ParameterType::String,
                        _ => ParameterType::String,
                    };
                }
                KeyCode::Char('t') | KeyCode::Char('T')
                    if key_event.modifiers == KeyModifiers::CONTROL =>
                {
                    app.ps_tier = match &app.ps_tier {
                        ParameterTier::Standard => ParameterTier::Advanced,
                        ParameterTier::Advanced => ParameterTier::IntelligentTiering,
                        ParameterTier::IntelligentTiering => ParameterTier::Standard,
                        _ => ParameterTier::Standard,
                    };
                }
                KeyCode::Char('d') | KeyCode::Char('D')
                    if key_event.modifiers == KeyModifiers::CONTROL =>
                {
                    app.open_data_type_picker();
                }
                KeyCode::Enter => add_parameter(app, tui).await,
                KeyCode::Char(to_insert) if app.add_ps.0 => {
                    app.add_ps.1.enter_char(to_insert);
                }
                KeyCode::Char(to_insert) if app.add_ps_desc.0 => {
                    app.add_ps_desc.1.enter_char(to_insert);
                }
                KeyCode::Backspace if app.add_ps.0 => {
                    if app.add_ps.1.input != "/" {
                        app.add_ps.1.delete_char();
                    }
                }
                KeyCode::Backspace if app.add_ps_desc.0 => {
                    app.add_ps_desc.1.delete_char();
                }
                KeyCode::Left if app.add_ps.0 => {
                    app.add_ps.1.move_cursor_left();
                }
                KeyCode::Left if app.add_ps_desc.0 => {
                    app.add_ps_desc.1.move_cursor_left();
                }
                KeyCode::Right if app.add_ps.0 => {
                    app.add_ps.1.move_cursor_right();
                }
                KeyCode::Right if app.add_ps_desc.0 => {
                    app.add_ps_desc.1.move_cursor_right();
                }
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
                    app.input_mode = InputMode::Normal;
                }
                _ => {}
            }
        }
        InputMode::Editing if key_event.kind == KeyEventKind::Press && app.delete_ps.0 => {
            match key_event.code {
                KeyCode::Enter => {
                    let confirmed = app
                        .selected_ps_name()
                        .is_some_and(|name| *name == app.delete_ps.1.input);

                    if confirmed {
                        tui.draw_busy(app, "Deleting parameter");
                        app.delete_ps().await;
                        app.delete_ps.0 = false;
                        app.delete_ps.1 = UserInput::default();
                        app.input_mode = InputMode::Normal;
                    }
                }
                KeyCode::Char(to_insert) => {
                    app.delete_ps.1.enter_char(to_insert);
                }
                KeyCode::Backspace => {
                    app.delete_ps.1.delete_char();
                }
                KeyCode::Left => {
                    app.delete_ps.1.move_cursor_left();
                }
                KeyCode::Right => {
                    app.delete_ps.1.move_cursor_right();
                }
                KeyCode::Esc => {
                    app.delete_ps.0 = false;
                    app.input_mode = InputMode::Normal;
                }
                _ => {}
            }
        }
        InputMode::Editing => {}
    }
}
