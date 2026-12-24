use ratatui::{layout::Layout, prelude::*};

mod ui_block;
pub mod widgets;
use crate::app::{App, Service};

pub fn render(app: &mut App, f: &mut Frame) {
    let area = f.area();
    let main_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints(vec![Constraint::Length(9), Constraint::Min(0)])
        .split(area);

    let top_layout = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![Constraint::Percentage(60), Constraint::Min(40)])
        .split(main_layout[0]);

    let main_app_layout = Layout::default()
        .direction(Direction::Vertical)
        // The panels take what is left. A minimum for them here would take
        // the rows of the filter box on a screen of fewer than 32 rows,
        // and the typed text could not be seen.
        .constraints(if app.search.0 {
            vec![Constraint::Length(3), Constraint::Min(0)]
        } else {
            vec![Constraint::Min(0)]
        })
        .split(main_layout[1]);

    let layout: std::rc::Rc<[Rect]> = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![Constraint::Percentage(30), Constraint::Percentage(70)])
        .split(if app.search.0 {
            main_app_layout[1]
        } else {
            main_app_layout[0]
        });

    // Remembered for the mouse: which panel is under the pointer.
    app.areas.list = layout[0];
    app.areas.details = layout[1];

    ui_block::user_info::render_user_info(app, f, top_layout[1]);
    match app.service {
        Service::ParameterStore => {
            ui_block::metadata::render_metadata(app, f, top_layout[0]);
            ui_block::ps_list::render_ps_list(app, f, layout[0]);
            // ui_block::modified_user::render_modified_user(app, f, split_left_layout[1]);
            match app.parameter_stores.state.selected() {
                Some(_) => ui_block::details::render_details(app, f, layout[1]),
                None => ui_block::welcome::render_details(app, f, layout[1]),
            }
        }
        Service::SecretsManager => {
            ui_block::sm_metadata::render_metadata(app, f, top_layout[0]);
            ui_block::sm_list::render_sm_list(app, f, layout[0]);
            match app.secrets.selected_name() {
                Some(_) => ui_block::sm_details::render_details(app, f, layout[1]),
                None => ui_block::welcome::render_details(app, f, layout[1]),
            }
        }
    }
    // ui_block::welcome::render_details(app, f, layout[1]);
    // ui_block::details::render_details(app, f, layout[1]);
    if app.search.0 {
        ui_block::search::render_search(app, f, main_app_layout[0]);
    }

    // A form is not drawn under the review box: its cursor would show
    // through.
    let reviewing = app.review.is_some();

    if (app.add_ps.0 || app.add_ps_desc.0) && !reviewing {
        ui_block::add_ps::render(app, f);
    }

    if app.delete_ps.0 {
        ui_block::delete_ps::render(app, f);
    }

    if app.secrets.form.is_some() && !reviewing {
        ui_block::sm_form::render(app, f);
        if app.discard_form_asked {
            ui_block::save::render_question(f);
        }
    }

    if app.secrets.delete.open {
        ui_block::sm_delete::render(app, f);
    }

    if app.history.is_some() {
        ui_block::history::render(app, f);
    }

    if app.duplicate.is_some() {
        ui_block::duplicate::render(app, f);
    }

    if app.compare.is_some() {
        ui_block::compare::render_box(app, f);
    }

    // The compare view takes the whole screen.
    if app.comparison.is_some() {
        ui_block::compare::render_view(app, f);
    }

    if app.copy_menu.is_some() {
        ui_block::copy_menu::render(app, f);
    }

    // A save that waits for a look, over the view that it came from.
    if reviewing {
        ui_block::save::render(app, f);
    }

    // The copy view takes the whole screen.
    if app.copy_view {
        ui_block::copy_view::render(app, f);
    }

    // The help opens over any view, the copy view too.
    if app.show_help {
        ui_block::help::render(app, f);
    }

    // On top of everything else.
    ui_block::status::render_loader(app, f);
    ui_block::status::render_toast(app, f);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        secrets::{form::SecretForm, SecretEntry, SecretValue},
        Args,
    };
    use ratatui::{backend::TestBackend, Terminal};

    fn secrets_app() -> App {
        let mut app = App::new(Args {
            profile: "None".into(),
            region: "None".into(),
            service: Service::SecretsManager,
            ..Args::default()
        });
        app.secrets.set_entries(vec![
            SecretEntry {
                name: "prod/app/db".into(),
                description: Some("Main database login".into()),
                tags: vec![("team".into(), "platform".into())],
                ..SecretEntry::default()
            },
            SecretEntry {
                name: "prod/app/token".into(),
                ..SecretEntry::default()
            },
        ]);
        app.secrets.apply_filter("");
        app.secrets.state.select(Some(0));
        app
    }

    /// Draws the whole screen and returns it as text, one line per row.
    fn screen(app: &mut App) -> String {
        screen_of(app, 120, 40)
    }

    fn screen_of(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        if std::env::var("SSM_TUI_PRINT_SCREEN").is_ok() {
            println!("{text}");
        }
        text
    }

    #[test]
    fn parameter_store_screen_points_to_secrets_manager() {
        let mut app = App::new(Args {
            profile: "None".into(),
            region: "None".into(),
            service: Service::ParameterStore,
            ..Args::default()
        });
        let text = screen(&mut app);
        assert!(text.contains(" PS (All) - [0] "));
        assert!(text.contains("<r> Reload  <?> Help  <Tab> Secrets"));
        assert!(text.contains("Service: Parameter Store"));
    }

    #[test]
    fn secrets_screen_lists_secrets_and_hides_the_value() {
        let mut app = secrets_app();
        let text = screen(&mut app);
        assert!(text.contains(" Secrets (All) - [2] "));
        assert!(text.contains("prod/app/token"));
        assert!(text.contains("Main database login"));
        assert!(text.contains("team=platform"));
        assert!(text.contains("Service: Secrets Manager"));
        assert!(text.contains("The secret value is hidden."));
    }

    #[test]
    fn retrieved_json_secret_is_shown_as_key_value_table() {
        let mut app = secrets_app();
        app.secrets.values.insert(
            "prod/app/db".into(),
            SecretValue {
                text: r#"{"username":"admin","password":"hunter2"}"#.into(),
                stages: vec!["AWSCURRENT".into()],
                ..SecretValue::default()
            },
        );
        let text = screen(&mut app);
        assert!(text.contains("AWSCURRENT - [prod/app/db]"));
        assert!(text.contains("Secret key │ Secret value"));
        assert!(text.contains("password   │ hunter2"));

        app.secrets.plaintext_view = true;
        let text = screen(&mut app);
        assert!(text.contains(r#"{"username":"admin","password":"hunter2"}"#));
    }

    #[test]
    fn create_form_shows_fields_tabs_and_keys() {
        let mut app = secrets_app();
        app.secrets.form = Some(SecretForm::new_create());
        let text = screen(&mut app);
        assert!(text.contains("Store a new secret - Secret name"));
        assert!(text.contains("Description (optional)"));
        assert!(text.contains(" Key/value "));
        assert!(text.contains(" Plaintext "));
        assert!(text.contains("Ctrl-s save"));
    }

    #[test]
    fn edit_form_is_filled_with_the_current_value() {
        let mut app = secrets_app();
        app.secrets.form = Some(SecretForm::new_edit(
            "prod/app/db",
            "Main database login",
            r#"{"username":"admin","port":5432}"#,
        ));
        let text = screen(&mut app);
        assert!(text.contains("Secret name (can't be changed)"));
        assert!(text.contains("> prod/app/db"));
        assert!(text.contains("username"));
        assert!(text.contains("5432"));
    }

    #[test]
    fn delete_popup_and_status_line() {
        let mut app = secrets_app();
        app.secrets.delete.open = true;
        app.set_error("AccessDeniedException: not allowed");
        let text = screen(&mut app);
        assert!(text.contains("Schedule deletion in 30 days"));
        assert!(text.contains("To confirm, type `prod/app/db` and press Enter."));
        assert!(text.contains("✗ Error"));
        assert!(text.contains("AccessDeniedException: not allowed"));

        app.secrets.delete.force = true;
        assert!(screen(&mut app).contains("This can't be undone."));
    }

    #[test]
    fn key_hints_show_copy_and_the_mouse_state() {
        let mut app = secrets_app();
        assert!(screen(&mut app).contains("<v> Show/hide  <y> Copy  <?> Help"));
        assert!(screen(&mut app).contains("<r> Reload  <Tab> Parameter Store"));
        app.service = Service::ParameterStore;
        assert!(screen(&mut app).contains("<H> History  <m> Mouse: on"));
        app.mouse_enabled = false;
        assert!(screen(&mut app).contains("<H> History  <m> Mouse: off"));
    }

    #[test]
    fn history_view_lists_versions_and_shows_the_changes() {
        use crate::app::history::{History, HistoryEntry};

        let entry = |label: &str, value: &str, is_current: bool| HistoryEntry {
            id: String::new(),
            label: label.to_string(),
            date: "01 Dec 2026 10:00".to_string(),
            user: Some("alice".to_string()),
            tags: vec![],
            is_current,
            details: vec![],
            value: Ok(value.to_string()),
        };
        let mut app = secrets_app();
        app.history = Some(History::new(
            Service::ParameterStore,
            "/qa/my-app",
            vec![
                entry("v2", "HOST=a\nPORT=2", true),
                entry("v1", "HOST=a\nPORT=1", false),
            ],
        ));
        let text = screen(&mut app);
        assert!(text.contains("+ History - Parameter Store - /qa/my-app"));
        assert!(text.contains("Versions [2]"));
        assert!(text.contains("● v2  current  +1 -1"));
        assert!(text.contains("Changes per version"));
        assert!(text.contains("i: details"));
        assert!(text.contains("[v2]"));
        assert!(text.contains("01 Dec 2026 10:00 · alice"));
        assert!(text.contains("Changes in this version: v1 → v2"));
        assert!(text.contains("+1 -1"));
        assert!(text.contains("- PORT=1"));
        assert!(text.contains("+ PORT=2"));
        assert!(text.contains("d: view"));

        // The mouse knows where the two panels are.
        let history = app.history.as_ref().unwrap();
        assert!(history.list_area.width > 0 && history.content_area.width > 0);
    }

    #[test]
    fn key_hints_mention_history() {
        let mut app = secrets_app();
        assert!(screen(&mut app).contains("<H> History"));
        app.service = Service::ParameterStore;
        let text = screen(&mut app);
        assert!(text.contains("<D> Duplicate  <C> Compare  <y> Copy"));
        assert!(text.contains("<H> History"));
    }

    #[test]
    fn copy_view_shows_only_the_content_from_the_first_column() {
        use crate::app::history::{History, HistoryEntry};

        let mut app = secrets_app();
        app.history = Some(History::new(
            Service::ParameterStore,
            "/qa/my-app",
            vec![
                HistoryEntry {
                    id: String::new(),
                    label: "v2".into(),
                    date: String::new(),
                    user: None,
                    tags: vec![],
                    is_current: true,
                    details: vec![],
                    value: Ok("HOST=a\nPORT=2".into()),
                },
                HistoryEntry {
                    id: String::new(),
                    label: "v1".into(),
                    date: String::new(),
                    user: None,
                    tags: vec![],
                    is_current: false,
                    details: vec![],
                    value: Ok("HOST=a\nPORT=1".into()),
                },
            ],
        ));
        app.open_copy_view();
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();

        assert!(
            rows[0].contains("Copy view · /qa/my-app · Changes in this version: v1 → v2 · 3 lines")
        );
        // The lines start at the left edge, with nothing beside them.
        assert_eq!(rows[1].trim_end(), "  HOST=a");
        assert_eq!(rows[2].trim_end(), "- PORT=1");
        assert_eq!(rows[3].trim_end(), "+ PORT=2");
        assert_eq!(rows[4].trim_end(), "");
        // No list, no borders, no key hints box.
        assert!(!text.contains("Versions ["));
        assert!(!text.contains("│"));
        assert!(text.contains("Esc or z: back"));
    }

    #[test]
    fn copy_view_of_a_hidden_secret_says_how_to_show_it() {
        let mut app = secrets_app();
        app.open_copy_view();
        let text = screen(&mut app);
        assert!(text.contains("Copy view · prod/app/db"));
        // `v` does nothing inside the copy view, so the way goes through Esc.
        assert!(text.contains(
            "The secret value is hidden. Press Esc, then v to show it and z to open this view again."
        ));
        assert!(!text.contains("then y to copy it"));
    }

    #[test]
    fn copy_view_says_1_line_for_one_line_and_shows_its_keys() {
        let mut app = secrets_app();
        app.secrets.values.insert(
            "prod/app/db".into(),
            SecretValue {
                text: "token-123".into(),
                ..SecretValue::default()
            },
        );
        app.open_copy_view();
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();

        // The title on the left, the way to the help at the right end.
        assert!(rows[0].starts_with(" Copy view · prod/app/db · 1 line  "));
        assert!(rows[0].ends_with("  ?: help "));
        assert_eq!(rows[0].chars().count(), 120);
        assert_eq!(rows[1].trim_end(), "token-123");
        assert_eq!(
            rows[39].trim_end(),
            " Drag to select, then copy as in any terminal · j/k or wheel: scroll · y: copy the whole value · Esc or z: back"
        );

        // More than one line is still counted in the plural.
        app.secrets.values.get_mut("prod/app/db").unwrap().text = "one\ntwo".into();
        assert!(screen(&mut app).contains(" Copy view · prod/app/db · 2 lines  "));
    }

    #[test]
    fn copy_view_leaves_the_help_hint_out_when_the_title_needs_the_room() {
        let name = format!("prod/{}db", "a-long-service-name/".repeat(4));
        let mut app = secrets_app();
        app.secrets.set_entries(vec![SecretEntry {
            name: name.clone(),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.secrets.state.select(Some(0));
        app.open_copy_view();

        // With room for both, both are there.
        let text = screen(&mut app);
        let top = text.lines().next().unwrap();
        assert!(top.starts_with(&format!(" Copy view · {name} · 1 line ")));
        assert!(top.ends_with(" ?: help "));

        // With room for half the hint only, the whole title stays and no
        // cut hint comes after it.
        let text = screen_of(&mut app, 114, 40);
        let top = text.lines().next().unwrap();
        assert_eq!(top.trim_end(), format!(" Copy view · {name} · 1 line"));
        assert!(!text.contains("?:"));
    }

    #[test]
    fn the_help_opens_on_top_of_the_copy_view() {
        let mut app = secrets_app();
        app.open_copy_view();
        app.show_help = true;
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();

        assert!(text.contains("+ Help - Secrets Manager"));
        assert!(text.contains("[ General ]"));
        // The help takes the whole screen: nothing of the copy view shows
        // beside it.
        assert!(rows[0].starts_with("╭ + Help - Secrets Manager "));
        assert!(!text.contains("Copy view · prod/app/db"));

        app.close_help();
        let text = screen(&mut app);
        assert!(!text.contains("+ Help - Secrets Manager"));
        assert!(text.contains("The secret value is hidden."));
    }

    #[test]
    fn the_help_opens_on_top_of_the_history_view() {
        use crate::app::history::History;

        let mut app = secrets_app();
        app.history = Some(History::new(Service::SecretsManager, "prod/app/db", vec![]));

        app.show_help = true;
        let text = screen(&mut app);
        assert!(text.contains("+ Help - Secrets Manager"));
        assert!(text.contains("[ History view ]"));

        app.close_help();
        let text = screen(&mut app);
        assert!(!text.contains("+ Help - Secrets Manager"));
        assert!(text.contains("+ History - Secrets Manager - prod/app/db"));
    }

    #[test]
    fn the_history_view_shows_the_way_to_the_help_in_its_corner() {
        use crate::app::history::History;

        let mut app = secrets_app();
        app.history = Some(History::new(Service::SecretsManager, "prod/app/db", vec![]));

        // On the demo's 110 columns too. The line below leaves out the
        // mouse key and then the copy view, to keep the key that restores.
        for (width, keys) in [
            (130, "z: copy view  R: restore  m: mouse  "),
            (120, "z: copy view  R: restore  m: mouse  "),
            (110, "z: copy view  R: restore  "),
            (100, "R: restore  "),
        ] {
            let text = screen_of(&mut app, width, 40);
            let top = text
                .lines()
                .find(|row| row.contains("+ History - Secrets Manager - prod/app/db"))
                .unwrap();
            assert!(top.contains("─ ?: help ╮"), "{width}: {top}");
            assert!(
                text.contains(&format!("─ j/k h/l: move  /: find  d: view  g: chart  i: details  y/c: copy  {keys}Esc: close ╯")),
                "{width}"
            );
        }

        // A long name needs the room: it stays whole and the hint is left
        // out, not cut.
        let name = format!("prod/{}db-login", "a-long-service-name/".repeat(3));
        app.history = Some(History::new(Service::SecretsManager, &name, vec![]));
        let text = screen_of(&mut app, 110, 40);
        let top = text
            .lines()
            .find(|row| row.contains("+ History - Secrets Manager"))
            .unwrap();
        assert!(top.contains(&format!("╭ + History - Secrets Manager - {name} ─")));
        assert!(top.contains("─╮"));
        assert!(!top.contains("?:"));
    }

    /// The screen as text and where the cursor is on it.
    fn screen_and_cursor(app: &mut App) -> (String, Position) {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let cursor = terminal.get_cursor_position().unwrap();
        (screen(app), cursor)
    }

    /// The colour of the first cell of `needle`, where it is on screen.
    fn color_of(app: &mut App, needle: &str) -> Option<Color> {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height).find_map(|y| {
            let row: String = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            let at = row.find(needle)?;
            let column = row[..at].chars().count() as u16;
            Some(buffer[(column, y)].fg)
        })
    }

    fn parameters_app(names: &[&str]) -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = names.iter().map(|name| name.to_string()).collect();
        app.set_ps_list();
        app.list_select(0);
        app
    }

    #[test]
    fn the_box_that_deletes_a_parameter_warns_and_shows_its_keys() {
        let mut app = parameters_app(&["/qa/my-app", "/qa/other"]);
        app.open_delete_parameter_box();
        let (text, cursor) = screen_and_cursor(&mut app);
        let rows: Vec<&str> = text.lines().collect();

        assert!(text.contains(" - Delete parameter "));
        assert!(text.contains("A deleted parameter can't be restored."));
        assert!(text.contains("To confirm, type `/qa/my-app` and press Enter."));
        assert!(text.contains(" Enter: delete   Esc: cancel "));
        // The warning stands out in red.
        assert_eq!(
            color_of(&mut app, "A deleted parameter"),
            Some(Color::LightRed)
        );

        // It opens empty, with the cursor right after the prompt.
        let ask = rows
            .iter()
            .position(|row| row.contains("To confirm, type"))
            .unwrap();
        let prompt = rows[ask + 2].chars().collect::<Vec<char>>();
        let column = cursor.x as usize;
        assert_eq!(cursor.y as usize, ask + 2);
        assert_eq!(
            prompt[column - 4..column + 3],
            ['│', ' ', '>', ' ', ' ', ' ', ' ']
        );

        // Red until the typed name is the name of the parameter, then green.
        app.delete_ps.1 = crate::app::input::user_input::UserInput::with_text("/qa/my");
        let (text, cursor) = screen_and_cursor(&mut app);
        let typed: String = text.lines().nth(ask + 2).unwrap().chars().collect();
        assert!(typed.contains("│ > /qa/my "));
        assert_eq!(cursor.x as usize, column + 6);
        assert_eq!(
            color_of(&mut app, " - Delete parameter "),
            Some(Color::LightRed)
        );

        app.delete_ps.1 = crate::app::input::user_input::UserInput::with_text("/qa/my-app");
        assert_eq!(
            color_of(&mut app, " - Delete parameter "),
            Some(Color::LightGreen)
        );
    }

    #[test]
    fn a_long_name_is_shown_whole_in_the_box_that_deletes_a_parameter() {
        let name = format!("/prod/{}env", "a-long-service-name/".repeat(6));
        assert!(name.chars().count() > 120);
        let mut app = parameters_app(&[&name]);
        app.open_delete_parameter_box();
        app.delete_ps.1 = crate::app::input::user_input::UserInput::with_text(&name);
        let (text, cursor) = screen_and_cursor(&mut app);
        let rows: Vec<&str> = text.lines().collect();

        // The name goes on over the next row, between the borders of the box:
        // 81 columns from column 20.
        let first = rows
            .iter()
            .position(|row| row.contains("To confirm, type"))
            .unwrap();
        let inside = |row: &str| {
            let inner: String = row.chars().skip(20).take(81).collect();
            inner.trim_end().to_string()
        };
        let asked = format!(
            "{} {} {}",
            inside(rows[first]),
            inside(rows[first + 1]),
            inside(rows[first + 2])
        );
        let joined = asked.replace(' ', "");
        assert!(joined.contains(&format!("`{name}`")), "{asked}");
        assert!(asked.contains("and press Enter."));

        // The typed name scrolls with the cursor, which stays inside the box.
        assert_eq!(cursor.y as usize, first + 4);
        assert!(rows[first + 4].contains("-service-name/env"));
        assert!(cursor.x < 101);
    }

    #[test]
    fn the_box_that_deletes_a_parameter_is_green_only_when_enter_deletes() {
        let mut app = parameters_app(&["/qa/my-app"]);
        app.open_delete_parameter_box();

        // A reload can empty the list under the open box. Nothing typed is
        // then not the name of a parameter, and Enter deletes nothing.
        app.parameter_stores.items.clear();
        app.set_ps_list();
        assert!(app.selected_ps_name().is_none());
        assert_eq!(
            color_of(&mut app, " - Delete parameter "),
            Some(Color::LightRed)
        );
    }

    #[test]
    fn the_box_that_deletes_a_parameter_fits_a_small_screen() {
        let mut app = parameters_app(&["/qa/my-app"]);
        app.open_delete_parameter_box();
        app.delete_ps.1 = crate::app::input::user_input::UserInput::with_text("/qa/my-app");

        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("A deleted parameter can't be restored."));
        assert!(text.contains("To confirm, type `/qa/my-app` and press Enter."));
        assert!(text.contains("> /qa/my-app"));
        assert!(text.contains(" Enter: delete   Esc: cancel "));

        // Narrower: the texts go on over more rows.
        let text = screen_of(&mut app, 40, 16);
        assert!(text.contains("A deleted parameter can't"));
        assert!(text.contains("be restored."));
        assert!(text.contains("`/qa/my-app`"));

        // Too small for the box: nothing breaks.
        for (width, height) in [(20, 6), (8, 3), (1, 1)] {
            screen_of(&mut app, width, height);
        }
    }

    #[test]
    fn the_box_that_deletes_a_parameter_does_not_open_without_a_selection() {
        let mut app = App::new(Args::default());
        app.open_delete_parameter_box();
        let text = screen(&mut app);

        assert!(!text.contains(" - Delete parameter "));
        assert!(text.contains("✗ Error"));
        assert!(text.contains("Select a parameter first."));
    }

    #[test]
    fn a_message_says_that_a_paste_was_ignored_over_any_view() {
        use crate::app::history::History;
        use crate::update::paste;

        // In a list: no letter of the paste ran as a command.
        let mut app = parameters_app(&["/qa/my-app"]);
        paste::update(&mut app, "aD?\n");
        let text = screen(&mut app);
        assert!(text.contains("✗ Error"));
        assert!(text.contains("The pasted text was ignored. Press / to filter or a to add,"));
        assert!(text.contains("then paste again."));
        assert!(!app.popup_open());

        // Over the copy view, which takes the whole screen.
        let mut app = parameters_app(&["/qa/my-app"]);
        app.open_copy_view();
        paste::update(&mut app, "text");
        let text = screen(&mut app);
        assert!(text.contains(" Copy view · /qa/my-app"));
        assert!(text.contains("The pasted text was ignored. Back in the list, press / to"));
        assert!(text.contains("filter or a to add, then paste again."));

        // Over the help page.
        let mut app = parameters_app(&["/qa/my-app"]);
        app.show_help = true;
        paste::update(&mut app, "q");
        let text = screen(&mut app);
        assert!(text.contains("+ Help - Parameter Store"));
        assert!(text.contains("The pasted text was ignored. Back in the list, press / to"));

        // Over the history view.
        let mut app = parameters_app(&["/qa/my-app"]);
        app.history = Some(History::new(Service::ParameterStore, "/qa/my-app", vec![]));
        paste::update(&mut app, "c");
        let text = screen(&mut app);
        assert!(text.contains("+ History - Parameter Store - /qa/my-app"));
        assert!(text.contains("The pasted text was ignored. Back in the list, press / to"));
    }

    #[test]
    fn a_paste_into_the_filter_shows_in_the_box_and_filters_the_list() {
        let mut app = parameters_app(&["/qa/my-app", "/qa/other", "/dev/my-app"]);
        app.toggle_search();
        crate::update::paste::update(&mut app, "other\n");
        let text = screen(&mut app);

        assert!(text.contains("other"));
        assert!(text.contains("/qa/other"));
        assert!(!text.contains("/dev/my-app"));
        // No message: the text went where it was meant to go.
        assert!(!text.contains("✗ Error"));
    }

    #[test]
    fn a_paste_of_several_lines_into_a_secret_value_points_to_the_editor() {
        let mut app = secrets_app();
        let mut form = SecretForm::new_create();
        form.focus = crate::app::secrets::form::Focus::Value(0);
        app.secrets.form = Some(form);
        crate::update::paste::update(&mut app, "-----BEGIN KEY-----\nabc\n-----END KEY-----\n");
        let text = screen(&mut app);

        assert!(text.contains("✗ Error"));
        assert!(text.contains("The pasted text has several lines. Nothing was pasted. Press"));
        assert!(text.contains("Ctrl-e to open the editor for a value with several lines."));
        assert!(!text.contains("BEGIN KEY"));
    }

    #[test]
    fn the_help_page_explains_ctrl_c_paste_and_the_final_deletion() {
        let mut app = parameters_app(&["/qa/my-app"]);
        app.show_help = true;
        let text = screen(&mut app);
        assert!(text.contains("Ctrl-c: quit, from anywhere"));
        assert!(text.contains("a deleted parameter can't be restored"));

        // The last lines of the left column come into view by scrolling,
        // and the end of the longer right column after them.
        let mut seen = String::new();
        for _ in 0..200 {
            app.scroll_help(1);
            seen.push_str(&screen(&mut app));
        }
        assert!(seen.contains("Paste: into a text field only, a list ignores it"));
        app.scroll_help(i16::MAX);
        let text = screen(&mut app);
        assert!(text.contains("Esc: discard, after a question (y)"));
    }

    /// The screen as text, and the colour of the first cell that shows
    /// `symbol`.
    fn screen_and_color(app: &mut App, symbol: &str) -> (String, Option<Color>) {
        let mut terminal = Terminal::new(TestBackend::new(130, 40)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        let color = buffer
            .content()
            .iter()
            .find(|cell| cell.symbol() == symbol)
            .map(|cell| cell.fg);
        (text, color)
    }

    #[test]
    fn add_parameter_form_checks_the_name_while_typing() {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/qa/my-app".into()];
        app.add_ps.0 = true;

        // Nothing typed: no verdict yet.
        app.add_ps.1 = crate::app::input::user_input::UserInput::with_text("/");
        let (text, _) = screen_and_color(&mut app, "✓");
        assert!(!text.contains("This name is free."));
        assert!(!text.contains("already exists"));

        app.add_ps.1 = crate::app::input::user_input::UserInput::with_text("/qa/new");
        let (text, color) = screen_and_color(&mut app, "✓");
        assert!(text.contains("✓ This name is free."));
        assert_eq!(color, Some(Color::LightGreen));

        app.add_ps.1 = crate::app::input::user_input::UserInput::with_text("/qa/my-app");
        let (text, color) = screen_and_color(&mut app, "✗");
        assert!(text.contains("✗ `/qa/my-app` already exists. Choose another name."));
        assert_eq!(color, Some(Color::LightRed));
    }

    #[test]
    fn new_secret_form_checks_the_name_but_the_edit_form_does_not() {
        let mut app = secrets_app();
        let mut form = SecretForm::new_create();
        form.name = crate::app::input::user_input::UserInput::with_text("prod/app/db");
        app.secrets.form = Some(form);
        let (text, color) = screen_and_color(&mut app, "✗");
        assert!(text.contains("✗ `prod/app/db` already exists. Choose another name."));
        assert_eq!(color, Some(Color::LightRed));

        app.secrets.form.as_mut().unwrap().name =
            crate::app::input::user_input::UserInput::with_text("prod/app/new");
        let (text, color) = screen_and_color(&mut app, "✓");
        assert!(text.contains("✓ This name is free."));
        assert_eq!(color, Some(Color::LightGreen));

        // Editing an existing secret: its name is not a problem.
        app.secrets.form = Some(SecretForm::new_edit("prod/app/db", "", "{}"));
        let (text, _) = screen_and_color(&mut app, "✗");
        assert!(!text.contains("already exists"));
        assert!(!text.contains("This name is free."));
    }

    #[test]
    fn add_form_shows_the_data_type_and_its_key() {
        let mut app = secrets_app();
        app.service = Service::ParameterStore;
        app.add_ps.0 = true;
        let text = screen(&mut app);
        assert!(text.contains("Data type: text"));
        assert!(text.contains("Ctrl-d: data type"));

        // Ctrl-d opens the list, with a hint for each data type.
        app.open_data_type_picker();
        let text = screen(&mut app);
        assert!(text.contains(">text            any text, not checked (default)"));
        assert!(text.contains(" integer         a whole number"));
        assert!(text.contains(" aws:account:id  a 12-digit AWS account id"));
        assert!(text.contains("Enter: choose"));

        app.move_data_type_picker(1);
        app.choose_data_type();
        let text = screen(&mut app);
        assert!(text.contains("Data type: json"));
        assert!(!text.contains("Enter: choose"));
    }

    #[test]
    fn messages_have_room_around_the_text_and_show_the_time_left() {
        let mut app = secrets_app();
        app.set_info("Saved `prod/app/db`.");
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        let top = rows.iter().position(|row| row.contains("✓ Done")).unwrap();
        // An empty row, the text, an empty row, then the bar with the seconds.
        assert!(!rows[top + 1].contains("Saved"));
        assert!(rows[top + 2].contains("Saved `prod/app/db`."));
        assert!(rows[top + 4].contains("━━━━"));
        assert!(rows[top + 4].contains(" 4s "));

        app.set_error("AccessDeniedException: not allowed");
        assert!(screen(&mut app).contains(" 8s "));
    }

    #[test]
    fn background_loading_shows_bottom_right_and_above_a_message() {
        let mut app = secrets_app();
        app.loading
            .push(crate::app::Loading::pending(Service::ParameterStore));
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        let last = rows.len() - 1;
        let row = rows
            .iter()
            .position(|row| row.contains("Loading parameters…"))
            .unwrap();
        // A small box in the bottom rows, inside the value panel: three
        // rows, and the border of that panel with its keys stays free.
        assert_eq!(row, last - 2);
        assert!(rows[last - 3].contains("╭ ⟳ Working ─"));
        assert!(rows[row].find("Loading").unwrap() > 60);
        assert!(rows[last - 1].contains("you can keep using the keys ╯"));
        assert!(rows[last].contains("╰─"), "{text}");
        assert!(!rows[last - 4].contains('╭'), "{text}");

        // With a message showing, the loading box sits on top of it.
        app.set_info("Saved.");
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        assert!(rows[last - 5].contains("✓ Done"));
        assert!(rows[last - 3].contains("Saved."));
        assert!(rows[last - 8].contains("Working"));
        assert!(rows[last - 7].contains("Loading parameters…"));
    }

    #[test]
    fn the_loading_box_leaves_the_first_keys_of_the_quick_start_in_sight() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let mut app = App::new(Args {
                service,
                ..Args::default()
            });
            app.loading.push(crate::app::Loading::pending(service));
            let text = screen_of(&mut app, 80, 24);
            assert!(text.contains("⟳ Working"), "{text}");
            for line in [
                "Two lists: Parameter Store and Secrets Manager.",
                "j k ↓ ↑: move in the list",
                "/: filter the list",
                "H: history: who changed what, and when",
                "?: help: every key",
            ] {
                assert!(text.contains(line), "{line}\n{text}");
            }
        }
    }

    #[test]
    fn over_a_box_the_message_and_the_loading_box_go_to_the_top() {
        let mut app = secrets_app();
        app.secrets.delete.open = true;
        app.loading
            .push(crate::app::Loading::pending(Service::ParameterStore));
        app.set_info("Saved.");
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        // The keys of a box are on its bottom border, so that stays free.
        assert!(rows[1].contains("✓ Done"));
        assert!(rows[3].contains("Saved."));
        assert!(rows[6].contains("Working"));
        assert!(rows[7].contains("Loading parameters…"));
    }

    #[test]
    fn the_time_left_of_a_message_can_be_read_in_every_kind_of_message() {
        for is_error in [false, true] {
            let mut app = secrets_app();
            if is_error {
                app.set_error("AccessDeniedException: not allowed");
            } else {
                app.set_info("Saved.");
            }
            let seconds = if is_error { " 8s " } else { " 4s " };
            let color = if is_error {
                Color::LightRed
            } else {
                Color::LightGreen
            };
            for (width, height) in [(80, 24), (100, 30), (130, 34)] {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|f| render(&mut app, f)).unwrap();
                let buffer = terminal.backend().buffer().clone();
                let row = height - 2;
                let line: String = (0..width).map(|x| buffer[(x, row)].symbol()).collect();
                let at = line.find(seconds).unwrap_or_else(|| panic!("{line}"));
                let column = line[..at].chars().count() as u16 + 1;
                // The number in the colour of the message, on no band.
                let cell = &buffer[(column, row)];
                assert_eq!((cell.fg, cell.bg), (color, Color::Reset), "{line}");
                // The key that closes it, and the bar, are on no band
                // either.
                let close = line.find("Esc: close").unwrap();
                let cell = &buffer[(line[..close].chars().count() as u16, row)];
                assert_eq!((cell.fg, cell.bg), (Color::LightCyan, Color::Reset));
                // Only the label on the top border is filled.
                let top = (0..height)
                    .find(|y| {
                        (0..width)
                            .map(|x| buffer[(x, *y)].symbol())
                            .collect::<String>()
                            .contains(if is_error { "✗ Error" } else { "✓ Done" })
                    })
                    .unwrap();
                let filled = (0..width).filter(|x| buffer[(*x, top)].bg == color).count();
                assert_eq!(filled, if is_error { 9 } else { 8 });
            }
        }
    }

    #[test]
    fn a_message_on_the_page_hides_neither_the_header_nor_the_list() {
        let long = "Duplicated `/dev/shop/maintenance-mode` to `/uat/shop/maintenance-mode`.";
        for (width, height) in [(80, 24), (100, 30), (130, 34)] {
            let mut app = parameters_app(&["/dev/shop/env", "/qa/shop/env"]);
            let plain = screen_of(&mut app, width, height);
            app.set_info(long);
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("✓ Done"), "{at}");
            assert!(text.contains("`/uat/shop/maintenance-mode`."), "{at}");
            // The nine rows of the header and the last row are as they
            // are without a message.
            let (plain, rows): (Vec<&str>, Vec<&str>) =
                (plain.lines().collect(), text.lines().collect());
            assert_eq!(plain[..9], rows[..9], "{at}");
            assert_eq!(plain.last(), rows.last(), "{at}");
            // So is the list on the left: the box is inside the value
            // panel.
            let list_width = app.areas.list.width as usize;
            for (before, after) in plain.iter().zip(&rows) {
                let left = |row: &str| row.chars().take(list_width + 1).collect::<String>();
                assert_eq!(left(before), left(after), "{at}");
            }
        }
    }

    #[test]
    fn an_empty_list_that_is_loading_says_so_in_the_list_and_the_header() {
        let mut app = App::new(Args::default());
        app.loading
            .push(crate::app::Loading::pending(Service::ParameterStore));
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        let row = rows
            .iter()
            .position(|row| row.contains("Loading parameters…") && row.starts_with('│'))
            .unwrap();
        // In the list panel on the left, well inside it.
        assert!(rows[row].find("Loading").unwrap() < 36);
        assert!(rows[row + 2].contains("Reading the list from AWS."));
        assert!(text.contains("PS (All) - [0]"));
        assert!(text.contains(" loading…"));
        assert!(!text.contains("reloading…"));
        assert!(text.contains("Name:        Loading…"));
        assert!(!text.contains("No data found"));

        // Nothing loading and nothing there: it says so.
        app.loading.clear();
        let text = screen(&mut app);
        assert!(text.contains("No data found"));
        assert!(!text.contains("Reading the list from AWS."));
    }

    #[test]
    fn a_list_that_reloads_keeps_its_items_and_says_so_in_its_title() {
        let mut app = secrets_app();
        app.loading
            .push(crate::app::Loading::pending(Service::SecretsManager));
        let text = screen(&mut app);
        assert!(text.contains("Secrets (All) - [2]"));
        assert!(text.contains("reloading…"));
        assert!(text.contains("prod/app/token"));
        assert!(!text.contains("Reading the list from AWS."));
    }

    #[test]
    fn duplicate_box_names_the_account_that_the_copy_goes_to() {
        let mut app = secrets_app();
        app.secrets.set_entries(vec![SecretEntry {
            name: "dev/product/db".into(),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.list_select(0);

        // Without another profile there is nothing to choose.
        app.open_duplicate();
        let text = screen(&mut app);
        assert!(text.contains("Into:      this account  (no other AWS profile was found)"));

        app.open_duplicate_with(vec![String::from("demo-prod")]);
        let text = screen(&mut app);
        assert!(text.contains("Into:      this account  (Ctrl-p changes it)"));
        assert!(text.contains("Ctrl-p: account"));
        assert!(text.contains("Copies the value, description, KMS key and tags."));

        // Another account: its own key, no tags, and it is asked on Enter.
        assert!(app.duplicate.as_mut().unwrap().next_account());
        let text = screen(&mut app);
        assert!(text.contains("Into:      the profile demo-prod  (Ctrl-p changes it)"));
        assert!(text.contains("Enter asks that account, then shows a review."));
        assert!(text.contains("KMS key: its default. No tags."));
        assert!(!text.contains("This name is free"));
        // The profile name makes the copy production.
        assert!(text.contains("+ Duplicate secret  PROD "), "{text}");
    }

    #[test]
    fn duplicate_box_shows_the_original_and_the_suggested_name() {
        let mut app = secrets_app();
        app.secrets.set_entries(vec![SecretEntry {
            name: "dev/product/db".into(),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.list_select(0);
        app.open_duplicate();
        let text = screen(&mut app);
        assert!(text.contains("+ Duplicate secret"));
        assert!(text.contains("From:      dev/product/db"));
        assert!(text.contains("New name:  qa/product/db"));
        assert!(text.contains("✓ This name is free."));
        assert!(text.contains("dev → qa → uat → prod → dev."));
        assert!(text.contains("Enter: duplicate"));
        assert!(text.contains("<C> Compare  <H> History  <p> View"));

        // A name that exists is marked, in red.
        app.secrets.upsert_entry(SecretEntry {
            name: "qa/product/db".into(),
            ..SecretEntry::default()
        });
        let backend = TestBackend::new(130, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(&mut app, f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("✗ `qa/product/db` already exists. Choose another name."));
        let at = buffer
            .content()
            .iter()
            .position(|cell| cell.symbol() == "✗")
            .unwrap();
        assert_eq!(buffer.content()[at].fg, Color::LightRed);
    }

    #[test]
    fn a_waiting_action_is_announced_in_the_middle_of_the_screen() {
        let mut app = secrets_app();
        app.busy = Some("Saving secret".into());
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        let row = rows
            .iter()
            .position(|row| row.contains("Saving secret…"))
            .unwrap();
        assert!(rows[row - 2].contains("Please wait"));
        // Near the middle of a 40-row screen, not in a corner.
        assert!((15..25).contains(&row));
        let column = rows[row].chars().position(|c| c == '⠿').unwrap();
        assert!((40..70).contains(&column));
    }

    #[test]
    fn loader_shows_what_is_in_progress() {
        let mut app = secrets_app();
        app.busy = Some("Saving secret".into());
        assert!(screen(&mut app).contains("Saving secret…"));
        app.busy = None;
        assert!(!screen(&mut app).contains("Saving secret…"));
    }

    #[test]
    fn panel_areas_are_remembered_for_the_mouse() {
        let mut app = secrets_app();
        screen(&mut app);
        assert_eq!(app.areas.list, Rect::new(0, 9, 36, 31));
        assert_eq!(app.areas.details, Rect::new(36, 9, 84, 31));
    }

    #[test]
    fn help_on_a_small_screen_is_one_column_that_scrolls() {
        let mut app = secrets_app();
        app.show_help = true;
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("[ General ]"));
        assert!(!text.contains("[ Delete Secret ]"));
        assert!(app.help_max_scroll > 0);

        app.help_scroll = app.help_max_scroll;
        let text = screen_of(&mut app, 80, 24);
        assert!(!text.contains("[ General ]"));
        // The end of the page: the last section and its last line.
        assert!(text.contains("[ Changed by someone else ]"));
        assert!(text.contains("Esc: discard, after a question (y)"));
        assert!(text.contains("deleted meanwhile: saving creates it again"));
    }

    #[test]
    fn help_popup_follows_the_service() {
        let mut app = secrets_app();
        app.show_help = true;
        let text = screen(&mut app);
        assert!(text.contains("+ Help - Secrets Manager"));
        assert!(text.contains("j/k ↓/↑ PgDn/PgUp wheel: scroll"));
        // Wide screen: general keys and service keys side by side.
        let row = text.lines().find(|l| l.contains("[ General ]")).unwrap();
        assert!(row.contains("[ Secrets Manager ]"));

        // Scrolling moves the page and stops at its end.
        app.help_scroll = 500;
        let text = screen(&mut app);
        assert_eq!(app.help_scroll, app.help_max_scroll);
        assert!(text.contains("m: merge your keys into their text, if safe"));
    }

    /// The colour of the cell at `x`, `y` of a 120 by 40 screen.
    fn color_at(app: &mut App, x: u16, y: u16) -> Color {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        terminal.backend().buffer()[(x, y)].fg
    }

    /// The add form of Parameter Store, open, with nothing typed.
    fn add_form() -> App {
        let mut app = App::new(Args::default());
        app.add_ps.0 = true;
        app.add_ps.1 = crate::app::input::user_input::UserInput::with_text("/");
        app
    }

    /// Chooses a data type in the list of the add form.
    fn choose_data_type(app: &mut App, data_type: &str) {
        use crate::app::aws::parameter_store::DATA_TYPES;

        app.open_data_type_picker();
        app.data_type_picker = DATA_TYPES.iter().position(|listed| *listed == data_type);
        app.choose_data_type();
    }

    #[test]
    fn the_list_of_data_types_marks_the_ones_that_need_the_advanced_tier() {
        let mut app = add_form();
        app.open_data_type_picker();
        let text = screen(&mut app);
        assert!(text.contains(" json            valid JSON          needs the Advanced tier"));
        assert!(text.contains(" jsonc           JSON with comments  needs the Advanced tier"));
        assert!(text.contains(" url             a web address       needs the Advanced tier"));
        // Three of them, and no other.
        assert_eq!(text.matches("needs the Advanced tier").count(), 3);
        // What AWS accepts as binary: these two digits and nothing else.
        assert!(text.contains(" binary          only the digits 0 and 1"));

        // The mark stands out from the hints, and it fits on an 80 column
        // screen too.
        assert_eq!(
            color_of(&mut app, "needs the Advanced tier"),
            Some(Color::Yellow)
        );
        let text = screen_of(&mut app, 80, 24);
        assert_eq!(text.matches("needs the Advanced tier").count(), 3);
    }

    #[test]
    fn the_tier_line_of_the_add_form_says_that_advanced_is_needed_and_costs_money() {
        let mut app = add_form();
        let text = screen(&mut app);
        assert!(text.contains("Type: String   Data type: text"));
        assert!(text.contains("Tier: Standard  "));
        assert!(!text.contains("AWS charges"));

        // json on the Standard tier: the tier moves, and the line says why
        // and that it costs money. A message says it as well.
        choose_data_type(&mut app, "json");
        let text = screen(&mut app);
        assert!(text.contains("Type: String   Data type: json"));
        assert!(text.contains("Tier: Advanced   needed for json. AWS charges for this tier."));
        assert!(text.contains("The tier is now Advanced, because the data type json needs"));
        assert_eq!(color_of(&mut app, "needed for json"), Some(Color::Yellow));

        // Ctrl-t: Intelligent-Tiering works for json and costs the same.
        app.status = None;
        app.next_tier();
        let text = screen(&mut app);
        assert!(
            text.contains("Tier: IntelligentTiering   uses Advanced for json. AWS charges for it.")
        );

        // Ctrl-t again: back on Standard, which json can't use. In red,
        // with the key that puts it right.
        app.next_tier();
        let text = screen(&mut app);
        assert!(text.contains("Tier: Standard   json needs Advanced. Press Ctrl-t."));
        assert_eq!(
            color_of(&mut app, "json needs Advanced"),
            Some(Color::LightRed)
        );

        // Advanced without a data type that needs it still costs money.
        choose_data_type(&mut app, "text");
        app.next_tier();
        let text = screen(&mut app);
        assert!(text.contains("Tier: Advanced   AWS charges for this tier."));
    }

    #[test]
    fn the_add_form_says_when_the_data_type_does_not_allow_the_type() {
        use aws_sdk_ssm::types::ParameterType;

        let mut app = add_form();
        choose_data_type(&mut app, "json");
        app.status = None;
        let text = screen(&mut app);
        assert!(!text.contains("does not allow"));

        app.ps_type = ParameterType::StringList;
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        let row = rows
            .iter()
            .position(|row| row.contains("Type: StringList   Data type: json"))
            .unwrap();
        // Under the settings, and above the description that moved down.
        assert!(rows[row + 1].contains("Tier: Advanced"));
        assert!(rows[row + 2].contains("json does not allow StringList. Press Ctrl-s."));
        assert!(rows[row + 3].contains("+ Description"));
        assert_eq!(
            color_of(&mut app, "json does not allow"),
            Some(Color::LightRed)
        );
    }

    #[test]
    fn a_tier_note_that_does_not_fit_goes_on_its_own_row_of_the_add_form() {
        let mut app = add_form();
        app.next_tier();
        app.next_tier();
        choose_data_type(&mut app, "jsonc");
        app.status = None;

        // Wide enough: one row. On a screen of 80 or 100 columns the form
        // takes the width that this needs.
        for (width, height) in [(130, 34), (100, 30), (80, 24)] {
            let text = screen_of(&mut app, width, height);
            assert!(
                text.contains(
                    "Tier: IntelligentTiering   uses Advanced for jsonc. AWS charges for it."
                ),
                "{text}"
            );
        }

        // Too narrow for one row: the note goes under the tier, whole. The
        // part about the cost must not be the part that is cut.
        let text = screen_of(&mut app, 70, 24);
        let rows: Vec<&str> = text.lines().collect();
        let tier = rows
            .iter()
            .position(|row| row.contains("Tier: IntelligentTiering"))
            .unwrap();
        assert!(!rows[tier].contains("uses Advanced"), "{text}");
        assert!(
            rows[tier + 1].contains("  uses Advanced for jsonc. AWS charges for it."),
            "{text}"
        );

        // The same for the Advanced tier.
        app.ps_tier = aws_sdk_ssm::types::ParameterTier::Advanced;
        choose_data_type(&mut app, "json");
        app.status = None;
        let text = screen_of(&mut app, 56, 24);
        let rows: Vec<&str> = text.lines().collect();
        let tier = rows
            .iter()
            .position(|row| row.contains("Tier: Advanced"))
            .unwrap();
        assert!(
            rows[tier + 1].contains("  needed for json. AWS charges for this tier."),
            "{text}"
        );
    }

    #[test]
    fn a_settings_line_of_the_add_form_that_is_too_long_is_cut_inside_the_form() {
        use aws_sdk_ssm::types::ParameterType;

        let mut app = add_form();
        choose_data_type(&mut app, "aws:ec2:image");
        app.ps_type = ParameterType::SecureString;
        app.status = None;

        // The form takes the whole width of a screen this narrow.
        let text = screen_of(&mut app, 40, 24);
        let row = text
            .lines()
            .find(|row| row.contains("aws:ec2:image does not"))
            .unwrap();
        assert_eq!(cell(row, 39), '…');
        assert_eq!(row.chars().count(), 40);
    }

    #[test]
    fn the_add_form_keeps_its_keys_and_a_row_for_the_description_on_a_small_screen() {
        let mut app = add_form();
        app.add_ps.0 = false;
        app.add_ps_desc.0 = true;
        app.add_ps_desc.1 = crate::app::input::user_input::UserInput::with_text("my description");
        app.input_mode = crate::app::input::user_input::InputMode::Editing;

        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("> my description"), "{text}");
        // The whole line of keys, from the first one to the way out.
        assert!(
            text.contains(
                "─ Ctrl-s: type  Ctrl-t: tier  Ctrl-d: data type  Enter: add  Esc: cancel ╯"
            ),
            "{text}"
        );

        // With the rows of a problem and a note the description still has
        // its row.
        choose_data_type(&mut app, "json");
        app.ps_type = aws_sdk_ssm::types::ParameterType::StringList;
        app.status = None;
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("> my description"), "{text}");
        assert!(text.contains("needed for json. AWS charges for this tier."));

        // A wide screen keeps the roomy line.
        let text = screen_of(&mut app, 130, 34);
        assert!(text.contains(
            " Ctrl-s: type   Ctrl-t: tier   Ctrl-d: data type   Enter: add   Esc: cancel "
        ));

        // Narrower than any full line: the shortest one, with the way out.
        let text = screen_of(&mut app, 60, 24);
        assert!(text.contains(" Ctrl-s/t/d: settings  Enter: add  Esc: cancel "));
    }

    #[test]
    fn the_copy_view_shows_the_way_out_at_every_width() {
        let mut app = parameters_app(&["/qa/app/env"]);
        app.open_copy_view();

        let text = screen_of(&mut app, 120, 30);
        assert!(text.contains("Drag to select, then copy as in any terminal"));
        assert!(text.contains("y: copy the whole value · Esc or z: back"));

        let text = screen_of(&mut app, 100, 30);
        assert!(text.contains(
            " Drag to select · j/k or wheel: scroll · y: copy the whole value · Esc or z: back"
        ));

        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains(" j/k: scroll · y: copy all · Esc: back"));

        let text = screen_of(&mut app, 60, 24);
        assert!(text.contains(" j/k: scroll · y: copy all · Esc: back"));
    }

    #[test]
    fn the_history_view_keeps_whole_keys_on_a_narrow_screen() {
        use crate::app::history::History;

        let mut app = parameters_app(&["/qa/app/env"]);
        app.history = Some(History::new(Service::ParameterStore, "/qa/app/env", vec![]));

        let text = screen_of(&mut app, 100, 30);
        assert!(text.contains(
            "─ j/k h/l: move  /: find  d: view  g: chart  i: details  y/c: copy  R: restore  Esc: close ╯"
        ));

        // The view is as wide as the screen, so this line just fits.
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains(
            "╰ j/k h/l: move  /: find  d: view  g: chart  y/c: copy  R: restore  Esc: close ╯"
        ));

        let text = screen_of(&mut app, 70, 24);
        assert!(text.contains("─ j/k: move  /: find  d: view  y/c: copy  R: restore  Esc: close ╯"));

        let text = screen_of(&mut app, 50, 24);
        assert!(text.contains("─ j/k: move  d: view  R: restore  Esc: close ╯"));

        // In read-only mode nothing can be restored, and the key is not
        // offered.
        app.session.read_only = true;
        let text = screen_of(&mut app, 80, 24);
        assert!(
            text.contains("─ j/k h/l: move  /: find  d: view  g: chart  y/c: copy  Esc: close ╯")
        );
    }

    #[test]
    fn the_box_that_deletes_a_secret_wraps_and_keeps_its_keys_on_a_narrow_screen() {
        let mut app = secrets_app();
        app.secrets.delete.open = true;

        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("Schedule deletion in 30 days (7 to 30). Until then"));
        assert!(text.contains("secret can be restored."), "{text}");
        assert!(text.contains("To confirm, type `prod/app/db` and press Enter."));
        assert!(text.contains("─ ↑/↓: days  Ctrl-f: now  Enter: delete  Esc: cancel ╯"));

        app.secrets.delete.force = true;
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("Delete now, with no waiting period. This can't be"));
        assert!(text.contains("─ Ctrl-f: wait  Enter: delete now  Esc: cancel ╯"));

        // The cursor is on the row of the typed name, under the wrapped text.
        app.secrets.delete.input = crate::app::input::user_input::UserInput::with_text("prod");
        let (text, cursor) = screen_and_cursor(&mut app);
        let row = text.lines().nth(cursor.y as usize).unwrap();
        assert!(row.contains("> prod"), "{text}");
        assert!(text.contains(" Ctrl-f: wait instead   Enter: delete now   Esc: cancel "));
    }

    #[test]
    fn the_top_panel_shows_no_item_while_nothing_is_selected() {
        use aws_sdk_ssm::types::{ParameterMetadata, ParameterType};

        // Parameter Store: the first parameter must not stand in, because
        // no key acts on it.
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/dev/app/env".into(), "/qa/app/env".into()];
        app.parameter_stores.ps_metadata = vec![ParameterMetadata::builder()
            .name("/dev/app/env")
            .r#type(ParameterType::SecureString)
            .build()];
        app.set_ps_list();
        assert_eq!(app.selected_ps_name(), None);

        let text = screen(&mut app);
        assert!(text.contains("Name:        Nothing selected. Press j or ↓."));
        assert!(!text.contains("Name:        /dev/app/env"));
        assert!(!text.contains("SecureString"));

        app.list_select(0);
        let text = screen(&mut app);
        assert!(text.contains("Name:        /dev/app/env"));
        assert!(text.contains("Type:        SecureString"));

        // Secrets Manager: a list with secrets in it is not "no data".
        let mut app = secrets_app();
        app.secrets.state.select(None);
        let text = screen(&mut app);
        assert!(text.contains("Secret name:    Nothing selected. Press j or ↓."));
        assert!(!text.contains("No data found"));

        // An empty list still says so.
        let mut app = App::new(Args::default());
        assert!(screen(&mut app).contains("Name:        No data found"));
    }

    #[test]
    fn a_message_says_how_to_close_it_and_stays_small_after_a_load() {
        use crate::app::{aws::parameter_store::PsData, Loaded};

        let mut app = App::new(Args::default());
        let reason = "AccessDeniedException: User: arn:aws:sts::123456789012:assumed-role/DemoAdmin/demo.user is not authorized to perform: ssm:GetParameter on resource: arn:aws:ssm:us-east-1:123456789012:parameter/qa/denied because no identity-based policy allows the ssm:GetParameter action";
        app.apply_loaded(
            Loaded::Parameters(Ok(PsData {
                names: vec!["/qa/denied".into()],
                unread: vec![("/qa/denied".into(), reason.into())],
                ..Default::default()
            })),
            false,
        );

        let text = screen_of(&mut app, 100, 30);
        assert!(text.contains("Could not read 1 of 1 values. AccessDeniedException."));
        assert!(text.contains("╰ Esc: close "), "{text}");
        // The box with the whole reason was ten rows. Now it is six, and
        // sits just above the bottom border of the value panel.
        let rows: Vec<&str> = text.lines().collect();
        let first = rows.iter().position(|row| row.contains("✗ Error")).unwrap();
        let last = rows
            .iter()
            .position(|row| row.contains("╰ Esc: close "))
            .unwrap();
        assert_eq!((first, last), (23, 28), "{text}");
        assert!(!text.contains("identity-based policy"));
    }

    /// Parameter Store with two parameters. The value of the second one
    /// could not be read.
    fn app_with_an_unread_value() -> App {
        use crate::app::aws::parameter_store::ParameterStoreMetadata;
        use aws_sdk_ssm::types::{ParameterMetadata, ParameterType};

        let mut app = parameters_app(&["/qa/app/env", "/qa/app/token"]);
        app.parameter_stores.ps_metadata = vec![
            ParameterMetadata::builder()
                .name("/qa/app/env")
                .r#type(ParameterType::String)
                .version(3)
                .build(),
            ParameterMetadata::builder()
                .name("/qa/app/token")
                .r#type(ParameterType::SecureString)
                .key_id("alias/shop-key")
                .version(2)
                .build(),
        ];
        app.parameter_stores.ps_values = vec![ParameterStoreMetadata {
            name: Some("/qa/app/env".into()),
            arn: None,
            value: Some("A=1".into()),
            last_modified_date: None,
            version: 3,
            store_type: Some(ParameterType::String),
        }];
        app.parameter_stores.unread.insert(
            "/qa/app/token".into(),
            "AccessDeniedException: not allowed to read /qa/app/token".into(),
        );
        app
    }

    #[test]
    fn a_value_that_could_not_be_read_says_so_why_and_what_to_do() {
        let mut app = app_with_an_unread_value();
        app.list_select(1);
        let text = screen(&mut app);

        assert!(text.contains(" v2 - [/qa/app/token] "));
        assert!(text.contains("The value could not be read."));
        assert!(text.contains("AccessDeniedException: not allowed to read /qa/app/token"));
        assert!(text.contains("Press r to try again."));
        assert_eq!(
            color_of(&mut app, "The value could not be read."),
            Some(Color::LightRed)
        );
        // The type is the one that AWS lists, not a guess.
        assert!(text.contains("Type:        SecureString (KMS key alias/shop-key)"));

        // A value that was read is shown as before.
        app.list_select(0);
        let text = screen(&mut app);
        assert!(text.contains(" v3 - [/qa/app/env] "));
        assert!(text.contains("A=1"));
        assert!(!text.contains("could not be read"));
    }

    #[test]
    fn a_parameter_whose_value_could_not_be_read_is_dimmed_in_the_list() {
        let mut app = app_with_an_unread_value();
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        // The list starts under its border, with a column for the cursor.
        // Then the column of the production mark, empty for these names.
        assert!(rows[10].starts_with("│> /qa/app/env"));
        assert!(rows[11].starts_with("│  /qa/app/token"));

        assert_ne!(color_at(&mut app, 3, 10), Color::DarkGray);
        assert_eq!(color_at(&mut app, 3, 11), Color::DarkGray);
    }

    #[test]
    fn the_copy_view_says_that_the_value_could_not_be_read() {
        let mut app = app_with_an_unread_value();
        app.list_select(1);
        app.open_copy_view();
        let text = screen(&mut app);
        assert!(text.contains("The value could not be read. Press Esc, then r to try again."));
        assert!(text.contains("AccessDeniedException"));
    }

    /// The last column that the top-left panel writes in, on a screen that
    /// is `width` columns wide. The panel takes 60% of the width, and has a
    /// column of padding on its right.
    /// The cell where `needle` starts on a screen of the given size.
    fn cell_of(
        app: &mut App,
        needle: &str,
        width: u16,
        height: u16,
    ) -> Option<ratatui::buffer::Cell> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height).find_map(|y| {
            let row: String = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            let at = row.find(needle)?;
            let column = row[..at].chars().count() as u16;
            Some(buffer[(column, y)].clone())
        })
    }

    /// Is the PROD tag on screen after `before`, filled with red?
    fn has_prod_tag(app: &mut App, before: &str, width: u16, height: u16) -> bool {
        let needle = format!("{before} PROD ");
        let text = screen_of(app, width, height);
        let Some(row) = text.lines().find(|row| row.contains(&needle)) else {
            return false;
        };
        let column = row[..row.find(&needle).unwrap()].chars().count() + before.chars().count();
        let y = text.lines().position(|line| line == row).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let cell = &terminal.backend().buffer()[(column as u16 + 1, y as u16)];
        cell.symbol() == "P" && cell.bg == Color::Red
    }

    const SIZES: [(u16, u16); 3] = [(80, 24), (100, 30), (130, 34)];

    fn signed_in(app: &mut App) {
        app.session.region = Some("us-east-1".into());
        app.session.identity = crate::app::aws::session::Identity::Known {
            account: "123456789012".into(),
            arn: "arn:aws:sts::123456789012:assumed-role/DemoAdmin/demo.user".into(),
        };
    }

    #[test]
    fn the_add_form_says_which_arrow_goes_to_the_other_field() {
        for (width, height) in SIZES {
            let mut app = add_form();
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            // The name has the focus: the way to the description is on it.
            assert!(text.contains("╭ + Name ─"), "{at}");
            assert!(text.contains("╭ + Description - press ↓ ─"), "{at}");

            app.add_ps.0 = false;
            app.add_ps_desc.0 = true;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("╭ + Name - press ↑ ─"), "{at}");
            assert!(text.contains("╭ + Description ─"), "{at}");
        }
    }

    #[test]
    fn the_boxes_that_change_the_environment_say_that_dev_follows_prod() {
        const WHOLE: &str = "Tab changes the environment in the name: dev → qa → uat → prod → dev.";
        for (width, height) in SIZES {
            let mut app = parameters_app(&["/dev/shop/env"]);
            app.list_select(0);
            app.open_duplicate();
            let text = screen_of(&mut app, width, height);
            assert!(
                text.contains(WHOLE),
                "duplicate at {width}x{height}\n{text}"
            );

            let mut app = parameters_app(&["/dev/shop/env"]);
            app.list_select(0);
            app.open_compare(vec![]);
            let text = screen_of(&mut app, width, height);
            assert!(text.contains(WHOLE), "compare at {width}x{height}\n{text}");
        }
    }

    #[test]
    fn the_help_page_shows_its_scroll_keys_and_the_copy_view_at_every_size() {
        for (width, height) in SIZES {
            let mut app = parameters_app(&["/dev/shop/env"]);
            app.show_help = true;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains(" j/k ↓/↑ PgDn/PgUp wheel: scroll   Esc, q or ?: close ╯"),
                "{at}"
            );
            // The new section is reached by scrolling, with its lines whole.
            let mut found = false;
            for _ in 0..40 {
                let text = screen_of(&mut app, width, height);
                if text.contains("y: copy the whole value, not the screen  ")
                    || text.contains("y: copy the whole value, not the screen │")
                {
                    found = true;
                    break;
                }
                app.scroll_help(5);
            }
            assert!(found, "{at}");
        }
    }

    #[test]
    fn the_header_says_the_account_the_region_and_who_is_signed_in() {
        let mut app = parameters_app(&["/dev/shop/env"]);
        signed_in(&mut app);
        for (width, height) in SIZES {
            let text = screen_of(&mut app, width, height);
            assert!(text.contains("Account: 123456789012  us-east-1"), "{width}");
            assert!(
                text.contains("User: demo.user, using the role Dem"),
                "{width}"
            );
            assert!(text.contains("Service: Parameter Store"), "{width}");
            assert!(!text.contains("Profile:"), "{width}");
            assert!(!text.contains(" PROD "), "{width}");
            assert!(!text.contains("READ-ONLY"), "{width}");
            // Four rows of keys when no row is needed for tags.
            assert!(
                text.contains("<a> Add  <e> Edit  <Ctrl-d> Delete"),
                "{width}"
            );
            assert!(text.contains("<H> History  <m> Mouse: on"), "{width}");
        }
        // On a wide screen the whole user fits; on 80 columns it is cut
        // with an ellipsis, not wrapped over the service.
        assert!(screen_of(&mut app, 130, 34).contains("User: demo.user, using the role DemoAdmin"));
        let narrow = screen_of(&mut app, 80, 24);
        assert!(narrow.contains("User: demo.user, using the role Demo…"));
        assert!(narrow
            .lines()
            .nth(3)
            .unwrap()
            .contains("Service: Parameter Store"));
    }

    #[test]
    fn the_header_says_checking_and_then_unknown_but_never_guesses() {
        use crate::app::aws::session::Identity;

        let mut app = parameters_app(&["/dev/shop/env"]);
        app.session.profile = Some("shop-dev".into());
        app.session.region = Some("eu-central-1".into());
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("Account: checking…  eu-central-1"));
        assert!(text.contains("User: checking…"));

        app.session.identity = Identity::Unknown;
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("Account: unknown  eu-central-1"));
        assert!(text.contains("User: unknown"));
        // The profile is shown as what it is, a profile.
        assert!(text.contains("Profile: shop-dev"));
        assert!(!text.contains("Region: None"));
    }

    #[test]
    fn the_header_keeps_its_fourth_row_of_keys_when_the_profile_has_a_row() {
        for (width, height) in SIZES {
            let mut app = parameters_app(&["/dev/shop/env"]);
            signed_in(&mut app);
            app.session.profile = Some("shop-prod".into());
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains(" PROD  Profile: shop-prod"), "{at}");
            assert!(text.contains("Service: Parameter Store"), "{at}");
            assert!(text.contains("<a> Add  <e> Edit  <Ctrl-d> Delete"), "{at}");
            assert!(text.contains("<r> Reload  <?> Help  <Tab> Secrets"), "{at}");
            // The row that used to be dropped.
            assert!(text.contains("<H> History  <m> Mouse: on"), "{at}");
            // The list starts where it did.
            assert!(text.lines().nth(9).unwrap().contains("╭ PS (All)"), "{at}");

            let mut app = secrets_app();
            signed_in(&mut app);
            app.session.profile = Some("demo".into());
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("Profile: demo"), "{at}");
            assert!(text.contains("<C> Compare  <H> History  <p> View"), "{at}");
        }
    }

    #[test]
    fn a_production_session_has_a_red_tag_in_the_header() {
        // By the profile, and with a long profile name on a narrow screen.
        let mut app = parameters_app(&["/dev/shop/env"]);
        signed_in(&mut app);
        app.session.profile = Some("shop-prod-administrator-access".into());
        app.session.read_only = true;
        for (width, height) in SIZES {
            let text = screen_of(&mut app, width, height);
            // Both tags are whole; the profile name is what gets cut.
            assert!(
                text.contains(" PROD   READ-ONLY  Profile: shop-pro"),
                "{width}"
            );
            assert!(has_prod_tag(&mut app, "", width, height), "{width}");
            let tag = cell_of(&mut app, " READ-ONLY ", width, height).unwrap();
            assert_eq!(tag.bg, Color::Yellow);
            assert!(text.contains("Service: Parameter Store"), "{width}");
            assert!(
                text.contains("<r> Reload  <?> Help  <Tab> Secrets"),
                "{width}"
            );
        }
        assert!(screen_of(&mut app, 80, 24).contains("Profile: shop-pro…"));

        // By the option.
        let mut app = App::new(Args {
            prod: true,
            ..Args::default()
        });
        let row = screen_of(&mut app, 80, 24);
        let row = row.lines().nth(3).unwrap();
        assert!(row.contains(" PROD "), "{row}");

        // A production name alone does not make the session production.
        let mut app = parameters_app(&["/prod/shop/env"]);
        let text = screen_of(&mut app, 80, 24);
        assert!(!text.lines().nth(3).unwrap().contains(" PROD "));
    }

    #[test]
    fn in_read_only_mode_the_header_leaves_the_write_keys_out() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let mut app = App::new(Args {
                service,
                read_only: true,
                ..Args::default()
            });
            for (width, height) in SIZES {
                let text = screen_of(&mut app, width, height);
                assert!(text.contains(" READ-ONLY "), "{width}");
                for key in ["<a> Add", "<e> Edit", "<Ctrl-d> Delete", "<D> Duplicate"] {
                    assert!(!text.contains(key), "{width}: {key}");
                }
                assert!(text.contains("<?> Help"), "{width}");
                assert!(text.contains("<r> Reload"), "{width}");
            }
        }
    }

    #[test]
    fn production_rows_have_a_red_mark_that_a_narrow_list_keeps() {
        let names = [
            "/dev/shop/a-very-long-name-that-does-not-fit-in-a-narrow-list",
            "/prod/shop/a-very-long-name-that-does-not-fit-in-a-narrow-list",
            "/products/x",
        ];
        let mut app = parameters_app(&names);
        for (width, height) in SIZES {
            let text = screen_of(&mut app, width, height);
            let rows: Vec<&str> = text.lines().collect();
            // The cursor column, then the mark, then the name.
            assert!(rows[10].starts_with("│> /dev/shop/a-very"), "{}", rows[10]);
            assert!(rows[11].starts_with("│ ●/prod/shop/a-very"), "{}", rows[11]);
            assert!(rows[12].starts_with("│  /products/x"), "{}", rows[12]);
            let mark = cell_of(&mut app, "●", width, height).unwrap();
            assert_eq!(mark.fg, Color::Red, "{width}");
        }

        let mut app = secrets_app();
        app.secrets.upsert_entry(SecretEntry {
            name: "dev/app/db".into(),
            ..SecretEntry::default()
        });
        app.secrets.apply_filter("");
        app.secrets.state.select(Some(0));
        let text = screen_of(&mut app, 80, 24);
        let rows: Vec<&str> = text.lines().collect();
        assert!(rows[10].starts_with("│> dev/app/db"), "{}", rows[10]);
        assert!(rows[11].starts_with("│ ●prod/app/db"), "{}", rows[11]);
        assert!(rows[12].starts_with("│ ●prod/app/token"), "{}", rows[12]);

        // In a production session every row is production.
        app.session.prod = true;
        let text = screen_of(&mut app, 80, 24);
        assert!(text.lines().nth(10).unwrap().starts_with("│>●dev/app/db"));
    }

    fn with_metadata(mut app: App) -> App {
        use aws_sdk_ssm::types::ParameterMetadata;
        app.parameter_stores.ps_metadata = app
            .parameter_stores
            .items
            .iter()
            .map(|name| ParameterMetadata::builder().name(name).version(3).build())
            .collect();
        app
    }

    #[test]
    fn a_production_parameter_has_the_tag_by_its_name_and_on_its_value() {
        let mut app = with_metadata(parameters_app(&["/dev/shop/env", "/prod/shop/env"]));
        app.list_select(1);
        for (width, height) in SIZES {
            assert!(
                has_prod_tag(&mut app, "Name:        ", width, height),
                "{width}"
            );
            assert!(
                has_prod_tag(&mut app, " v3 - [/prod/shop/env] ", width, height),
                "{width}"
            );
        }
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("Name:         PROD  /prod/shop/env"));

        app.list_select(0);
        let text = screen(&mut app);
        assert!(text.contains("Name:        /dev/shop/env"));
        assert!(text.contains(" v3 - [/dev/shop/env] ─"));
        assert!(!text.contains(" PROD "));

        // The profile of the session makes it production too.
        app.session.profile = Some("shop-prod".into());
        assert!(has_prod_tag(&mut app, " v3 - [/dev/shop/env] ", 80, 24));
        assert!(has_prod_tag(&mut app, "Name:        ", 80, 24));
    }

    #[test]
    fn a_production_secret_has_the_tag_by_its_name_and_on_its_value() {
        let mut app = secrets_app();
        for (width, height) in SIZES {
            assert!(
                has_prod_tag(&mut app, "Secret name:    ", width, height),
                "{width}"
            );
            assert!(
                has_prod_tag(&mut app, " Secret value - [prod/app/db] ", width, height),
                "{width}"
            );
        }

        app.secrets.upsert_entry(SecretEntry {
            name: "dev/app/db".into(),
            ..SecretEntry::default()
        });
        app.secrets.apply_filter("");
        app.secrets.state.select(Some(0));
        let text = screen(&mut app);
        assert!(text.contains("Secret name:    dev/app/db"));
        assert!(text.contains(" Secret value - [dev/app/db] ─"));
    }

    #[test]
    fn the_delete_boxes_say_when_the_name_is_production() {
        let mut app = parameters_app(&["/dev/shop/env", "/prod/shop/env"]);
        app.list_select(1);
        app.open_delete_parameter_box();
        for (width, height) in SIZES {
            assert!(
                has_prod_tag(&mut app, " - Delete parameter ", width, height),
                "{width}"
            );
        }
        app.close_delete_parameter_box();
        app.list_select(0);
        app.open_delete_parameter_box();
        let text = screen(&mut app);
        assert!(text.contains(" - Delete parameter ─"));
        assert!(!text.contains("Delete parameter  PROD"));

        let mut app = secrets_app();
        app.secrets.delete.open = true;
        for (width, height) in SIZES {
            assert!(
                has_prod_tag(&mut app, " - Delete secret ", width, height),
                "{width}"
            );
        }
        app.secrets.upsert_entry(SecretEntry {
            name: "dev/app/db".into(),
            ..SecretEntry::default()
        });
        app.secrets.apply_filter("");
        app.secrets.state.select(Some(0));
        assert!(screen(&mut app).contains(" - Delete secret ─"));
    }

    #[test]
    fn the_duplicate_box_says_when_the_new_name_is_production() {
        // Neither the source nor the suggested copy is production.
        let mut app = parameters_app(&["/dev/shop/env"]);
        app.open_duplicate();
        assert_eq!(app.duplicate.as_ref().unwrap().new_name(), "/qa/shop/env");
        let text = screen(&mut app);
        assert!(text.contains(" + Duplicate parameter ─"), "{text}");

        // Tab moves the name on to prod: now the copy is production.
        while app.duplicate.as_ref().unwrap().new_name() != "/prod/shop/env" {
            assert!(app.duplicate.as_mut().unwrap().cycle_environment());
        }
        for (width, height) in SIZES {
            assert!(
                has_prod_tag(&mut app, " + Duplicate parameter ", width, height),
                "{width}"
            );
        }

        // A copy of a production item under a dev name is not production.
        let mut app = secrets_app();
        app.open_duplicate();
        app.duplicate.as_mut().unwrap().input =
            crate::app::input::user_input::UserInput::with_text("dev/app/db");
        assert!(screen(&mut app).contains(" + Duplicate secret ─"));
        app.duplicate.as_mut().unwrap().input =
            crate::app::input::user_input::UserInput::with_text("prd/app/db");
        assert!(has_prod_tag(&mut app, " + Duplicate secret ", 80, 24));
    }

    const EXPIRED: &str = "Your AWS login has expired. Sign in again (with SSO: aws sso login --profile shop-dev), then press r. ExpiredTokenException: The security token included in the request is expired";

    #[test]
    fn a_list_that_could_not_be_loaded_says_why_and_how_to_try_again() {
        use crate::app::Loaded;

        for service in [Service::ParameterStore, Service::SecretsManager] {
            let mut app = App::new(Args {
                service,
                ..Args::default()
            });
            let (failed, what) = match service {
                Service::ParameterStore => (Loaded::Parameters(Err(EXPIRED.into())), "parameters"),
                Service::SecretsManager => (Loaded::Secrets(Err(EXPIRED.into())), "secrets"),
            };
            app.apply_loaded(failed, false);
            // Long after the message is gone.
            app.status = None;

            for (width, height) in SIZES {
                let text = screen_of(&mut app, width, height);
                let list: String = text
                    .lines()
                    .skip(9)
                    .map(|row| {
                        let end = row.chars().skip(1).position(|c| c == '│').unwrap_or(0);
                        row.chars().skip(1).take(end).collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                let list = list.split_whitespace().collect::<Vec<_>>().join(" ");
                assert!(
                    list.contains(&format!("✗ Could not load the {what}.")),
                    "{width}: {list}"
                );
                assert!(
                    list.contains("Your AWS login has expired."),
                    "{width}: {list}"
                );
                // The way out is on screen at every size.
                assert!(list.contains("Press r to try again."), "{width}: {list}");
                assert!(!text.contains("No data found"), "{width}");
                assert!(text.contains("Not loaded. Press r."), "{width}");
                assert!(!text.contains("reload failed"), "{width}");
            }
            // On a large screen the whole reason is there, the text of AWS
            // too.
            let text = screen_of(&mut app, 130, 60);
            assert!(text.contains("ExpiredTokenException:"));

            // While it loads again, the panel says so instead.
            app.loading.push(crate::app::Loading::pending(service));
            let text = screen_of(&mut app, 100, 30);
            assert!(text.contains(&format!("Loading {what}…")));
            assert!(!text.contains("Could not load"));
            app.loading.clear();

            // A good load clears it.
            let loaded = match service {
                Service::ParameterStore => Loaded::Parameters(Ok(Default::default())),
                Service::SecretsManager => Loaded::Secrets(Ok(vec![])),
            };
            app.apply_loaded(loaded, false);
            let text = screen_of(&mut app, 100, 30);
            assert!(!text.contains("Could not load"));
            assert!(text.contains("No data found"));
        }
    }

    #[test]
    fn a_list_that_is_kept_after_a_failed_reload_says_so_in_its_border() {
        use crate::app::Loaded;

        let mut app = parameters_app(&["/dev/shop/env", "/qa/shop/env"]);
        app.apply_loaded(Loaded::Parameters(Err(EXPIRED.into())), true);
        app.status = None;

        let text = screen_of(&mut app, 80, 24);
        // The older list is still there.
        assert!(text.contains(" PS (All) - [2] "));
        assert!(text.contains("/dev/shop/env"));
        assert!(text
            .lines()
            .last()
            .unwrap()
            .starts_with("╰ ✗ reload failed ─"));
        assert!(!text.contains("Could not load"));
        let text = screen_of(&mut app, 100, 30);
        assert!(text.contains("╰ ✗ reload failed, press r ─"));
        let text = screen_of(&mut app, 160, 40);
        assert!(text.contains("╰ ✗ The reload failed. Press r to try again. ─"));
        let mark = cell_of(&mut app, "✗ reload failed", 80, 24).unwrap();
        assert_eq!(mark.fg, Color::LightRed);

        // A filter that hides every name does not turn it into "not
        // loaded".
        app.search.1 = crate::app::input::user_input::UserInput::with_text("nothing-like-this");
        app.set_ps_list();
        assert!(!screen_of(&mut app, 100, 30).contains("Could not load"));
        app.search.1 = crate::app::input::user_input::UserInput::new();
        app.set_ps_list();

        // A good reload takes the note away.
        let data = crate::app::aws::parameter_store::PsData {
            names: vec!["/dev/shop/env".into()],
            ..Default::default()
        };
        app.apply_loaded(Loaded::Parameters(Ok(data)), false);
        assert!(!screen_of(&mut app, 80, 24).contains("reload failed"));

        // The same for secrets.
        let mut app = secrets_app();
        app.apply_loaded(Loaded::Secrets(Err(EXPIRED.into())), true);
        let text = screen_of(&mut app, 100, 30);
        assert!(text.contains(" Secrets (All) - [2] "));
        assert!(text.contains("╰ ✗ reload failed, press r ─"));
    }

    fn last_panel_column(width: u16) -> usize {
        (width * 60 / 100 - 2) as usize
    }

    fn cell(row: &str, column: usize) -> char {
        row.chars().nth(column).unwrap()
    }

    #[test]
    fn the_parameter_panel_keeps_every_line_with_a_long_user_and_description() {
        use aws_sdk_ssm::{
            primitives::DateTime,
            types::{ParameterMetadata, ParameterTier, ParameterType},
        };

        let name = "/prod/shop/payments/gateway/config";
        let mut app = parameters_app(&[name]);
        let changed = chrono::Utc::now().timestamp() - 3 * 3_600 - 60;
        app.parameter_stores.ps_metadata = vec![ParameterMetadata::builder()
            .name(name)
            .r#type(ParameterType::SecureString)
            .key_id("arn:aws:kms:eu-central-1:123456789012:key/1234abcd-12ab-34cd-56ef-1234567890ab")
            .tier(ParameterTier::Advanced)
            .data_type("text")
            .description(
                "The settings of the payment gateway: its addresses, its time limits and the switches that the checkout reads when it starts.",
            )
            .last_modified_user(
                "arn:aws:sts::123456789012:assumed-role/AWSReservedSSO_AdministratorAccess_0123456789abcdef/maya.rivera@example.com",
            )
            .last_modified_date(DateTime::from_secs(changed))
            .version(12)
            .build()];

        for width in [100, 120] {
            let text = screen_of(&mut app, width, 40);
            let rows: Vec<&str> = text.lines().collect();
            let last = last_panel_column(width);

            // One row each, in this order, under the empty first row.
            let labels = [
                "Name:         PROD  /prod/shop/payments/gateway/config",
                "Changed:     3 hours ago by maya.rivera@example.com",
                "Type:        SecureString (KMS key arn:aws:kms:",
                "Tier:        Advanced",
                "Data type:   TEXT",
                "Description: The settings of the payment gateway",
                "Date:        ",
            ];
            for (index, label) in labels.iter().enumerate() {
                assert!(
                    rows[index + 1][..].contains(label),
                    "{width} columns, row {}: {}",
                    index + 1,
                    rows[index + 1]
                );
            }
            // The last line is still there, whole.
            assert!(rows[7].contains("UTC (3 hours ago)"), "{}", rows[7]);

            // The long lines are cut at the edge of the panel, not wrapped.
            for row in [2, 3, 6] {
                assert_eq!(cell(rows[row], last), '…', "{width} columns, row {row}");
                assert_eq!(cell(rows[row], last + 1), ' ');
            }
            // Under the seven lines: the empty last row of the panel, then
            // the list.
            assert!(!rows[8].contains("UTC"));
            assert!(rows[9].contains(" PS (All) - [1] "));
        }
    }

    #[test]
    fn the_secret_panel_keeps_the_status_with_a_long_key_and_description() {
        use aws_sdk_secretsmanager::primitives::DateTime;

        let now = chrono::Utc::now().timestamp();
        let mut app = secrets_app();
        let mut entry = SecretEntry {
            name: "prod/app/db".into(),
            description: Some(
                "The login of the main database of the shop, used by the checkout, the back office and the nightly reports.".into(),
            ),
            kms_key_id: Some(
                "arn:aws:kms:eu-central-1:123456789012:key/1234abcd-12ab-34cd-56ef-1234567890ab".into(),
            ),
            last_changed_date: Some(DateTime::from_secs(now - 3 * 3_600 - 60)),
            last_accessed_date: Some(DateTime::from_secs(now - 86_400)),
            tags: [
                ("team", "platform"),
                ("cost-center", "shop-4711"),
                ("environment", "production"),
                ("owner", "maya.rivera@example.com"),
            ]
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .to_vec(),
            ..SecretEntry::default()
        };
        app.secrets.upsert_entry(entry.clone());

        for width in [100, 120] {
            let text = screen_of(&mut app, width, 40);
            let rows: Vec<&str> = text.lines().collect();
            let last = last_panel_column(width);

            let labels = [
                "Secret name:     PROD  prod/app/db",
                "Changed:        3 hours ago (",
                "Description:    The login of the main database",
                "Encryption key: arn:aws:kms:eu-central-1:123456789012:k",
                "Rotation:       Disabled   Last retrieved: ",
                "Tags:           team=platform, cost-center=shop-4711",
                "Status:         Active",
            ];
            for (index, label) in labels.iter().enumerate() {
                assert!(
                    rows[index + 1].contains(label),
                    "{width} columns, row {}: {}",
                    index + 1,
                    rows[index + 1]
                );
            }
            // The long lines are cut at the edge of the panel, not wrapped.
            for row in [3, 4, 6] {
                assert_eq!(cell(rows[row], last), '…', "{width} columns, row {row}");
                assert_eq!(cell(rows[row], last + 1), ' ');
            }
            assert!(rows[9].contains(" Secrets (All) - [2] "));
        }

        // A secret that is scheduled for deletion says so on the same last
        // line. AWS gives the moment the deletion was asked for, so the line
        // says how long ago that was, not a day on which the secret goes.
        entry.deleted_date = Some(DateTime::from_secs(now - 3 * 86_400 - 60));
        app.secrets.upsert_entry(entry);
        let rows_of = |text: String| -> Vec<String> { text.lines().map(String::from).collect() };

        let rows = rows_of(screen_of(&mut app, 120, 40));
        assert!(
            rows[7].contains("Status:         Deletion scheduled 3 days ago. Ctrl-r restores it.")
        );
        // Narrower: cut, with the key that restores it still there.
        let rows = rows_of(screen_of(&mut app, 100, 40));
        assert!(rows[7].contains("Status:         Deletion scheduled 3 days ago. Ctrl-r"));
        assert_eq!(cell(&rows[7], last_panel_column(100)), '…');
    }

    use crate::app::save::{
        fake::{edit, secret_edit, FakeAws},
        Current, Review,
    };

    const ENV_OLD: &str = "APP_ENV=dev\nDEBUG=true\nDB_POOL_SIZE=10\nPORT=8080";
    const ENV_NEW: &str = "APP_ENV=dev\nDEBUG=true\nDB_POOL_SIZE=25\nPORT=8080\nFEATURE_X=on";

    /// Parameter Store with the review of an edit of `name` open.
    fn reviewing(name: &str, old: &str, new: &str) -> (App, FakeAws) {
        let mut app = parameters_app(&[name, "/qa/other"]);
        let fake = FakeAws::holding(old, 6);
        let mut input = edit(&fake, name, old, 6, new);
        input.production = app.is_production(name);
        app.open_review(input);
        (app, fake)
    }

    /// The same after a colleague saved `theirs` and Enter was pressed: the
    /// conflict box is open.
    async fn in_conflict(name: &str, old: &str, new: &str, theirs: &str) -> App {
        let (mut app, fake) = reviewing(name, old, new);
        fake.colleague_saves(theirs, "maya.rivera");
        app.confirm_review().await;
        assert!(app.review.as_ref().unwrap().conflict.is_some());
        app
    }

    /// The row of the screen that holds `needle`.
    fn row_with<'a>(text: &'a str, needle: &str) -> &'a str {
        text.lines()
            .find(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("no row with {needle:?} in\n{text}"))
    }

    #[test]
    fn the_review_box_shows_the_change_and_its_keys_at_every_size() {
        for (width, height) in SIZES {
            let (mut app, _) = reviewing("/dev/shop/env", ENV_OLD, ENV_NEW);
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");

            let title = row_with(&text, "Save /dev/shop/env?");
            assert!(title.contains("╭ Save /dev/shop/env? ─"), "{at}");
            assert!(title.contains(" Edit ╮"), "{at}");
            assert!(!text.contains("PROD"), "{at}");
            assert!(
                text.contains("+2 -1 lines · 61 of 4,096 bytes (Standard tier)"),
                "{at}"
            );
            assert!(text.contains("── Changes ─"), "{at}");
            assert!(text.contains("│   APP_ENV=dev"), "{at}");
            assert!(text.contains("│ - DB_POOL_SIZE=10"), "{at}");
            assert!(text.contains("│ + DB_POOL_SIZE=25"), "{at}");
            assert!(text.contains("│ + FEATURE_X=on"), "{at}");
            assert!(
                text.contains(" Enter: save · Ctrl-e: edit again · Esc: discard ╯"),
                "{at}"
            );
            // No name has to be typed here.
            assert!(!text.contains("Type the name to save:"), "{at}");
        }
    }

    #[test]
    fn added_and_removed_lines_have_the_colours_of_the_history_view() {
        let (mut app, _) = reviewing("/dev/shop/env", ENV_OLD, ENV_NEW);
        assert_eq!(
            color_of(&mut app, "+ FEATURE_X=on"),
            Some(Color::LightGreen)
        );
        assert_eq!(
            color_of(&mut app, "- DB_POOL_SIZE=10"),
            Some(Color::LightRed)
        );
        assert_eq!(color_of(&mut app, "61 of 4,096 bytes"), Some(Color::Gray));
    }

    #[test]
    fn a_production_item_has_the_tag_and_a_field_for_its_name_at_every_size() {
        for (width, height) in SIZES {
            let (mut app, _) = reviewing("/prod/shop/env", ENV_OLD, ENV_NEW);
            assert!(app.review.as_ref().unwrap().input.production);
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");

            assert!(
                row_with(&text, "Save /prod/shop/env?").contains("Save /prod/shop/env?  PROD "),
                "{at}"
            );
            assert!(text.contains("│ Type the name to save: > "), "{at}");
            assert!(
                text.contains(" Enter: save · Ctrl-e: edit again · Esc: discard ╯"),
                "{at}"
            );
            // The changes are still there above the field.
            assert!(text.contains("│ + FEATURE_X=on"), "{at}");
        }
    }

    #[test]
    fn the_name_field_holds_the_cursor_and_turns_green_when_enter_saves() {
        let (mut app, _) = reviewing("/prod/shop/env", ENV_OLD, ENV_NEW);
        app.review.as_mut().unwrap().typed =
            crate::app::input::user_input::UserInput::with_text("/prod/shop");
        let (text, cursor) = screen_and_cursor(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        let row = rows[cursor.y as usize];
        let before: String = row.chars().take(cursor.x as usize).collect();
        assert!(
            before.ends_with("Type the name to save: > /prod/shop"),
            "{row}"
        );
        // The colour of the first letter that was typed.
        let typed_color = |app: &mut App| {
            let prompt = "Type the name to save: > ";
            let text = screen(app);
            let (y, row) = text
                .lines()
                .enumerate()
                .find(|(_, row)| row.contains(prompt))
                .expect("the name field");
            let x = row[..row.find(prompt).unwrap()].chars().count() + prompt.chars().count();
            color_at(app, x as u16, y as u16)
        };
        assert_eq!(typed_color(&mut app), Color::White);

        app.review.as_mut().unwrap().typed =
            crate::app::input::user_input::UserInput::with_text("/prod/shop/env");
        assert_eq!(typed_color(&mut app), Color::LightGreen);
    }

    #[test]
    fn a_long_production_name_is_on_screen_whole_because_it_has_to_be_typed() {
        let name =
            "/prod/shop/payments/a-service-with-a-very-long-name/and/a/deep/path/database-settings";
        let (mut app, _) = reviewing(name, ENV_OLD, ENV_NEW);
        let text = screen_of(&mut app, 80, 24);
        // The title keeps the end of the name.
        assert!(row_with(&text, "Save …").contains("database-settings?  PROD "));
        // The whole name stands under it, over as many rows as it needs.
        let inside: String = text
            .lines()
            .skip_while(|row| !row.contains("│ The whole name:"))
            .skip(1)
            .take(2)
            .map(|row| row.split('│').nth(1).unwrap_or_default().trim())
            .collect::<Vec<_>>()
            .join("");
        assert_eq!(inside, name, "{text}");
        assert!(text.contains("Type the name to save: > "));
    }

    #[test]
    fn at_most_five_warnings_are_listed_and_the_rest_is_counted() {
        let new = "A=1\none\ntwo\nthree\nfour\nfive\nsix\nseven";
        for (width, height) in SIZES {
            let (mut app, _) = reviewing("/dev/shop/env", "A=1\nB=2", new);
            assert_eq!(app.review.as_ref().unwrap().warnings.len(), 7);
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("│ ! Line 2 is not KEY=VALUE: one"), "{at}");
            assert!(text.contains("│ ! Line 6 is not KEY=VALUE: five"), "{at}");
            assert!(!text.contains("Line 7 is not KEY=VALUE"), "{at}");
            assert!(text.contains("│   and 2 more"), "{at}");
            // The changes keep their rows under the warnings.
            assert!(text.contains("── Changes"), "{at}");
            assert!(text.contains("│   A=1"), "{at}");
            assert!(text.contains("Esc: discard ╯"), "{at}");
        }
        let (mut app, _) = reviewing("/dev/shop/env", "A=1\nB=2", new);
        assert_eq!(
            color_of(&mut app, "! Line 2 is not KEY=VALUE"),
            Some(Color::Yellow)
        );
    }

    #[test]
    fn broken_json_is_warned_about_with_line_and_column() {
        let (mut app, _) = reviewing(
            "/dev/shop/flags",
            "{\n  \"a\": true\n}",
            "{\n  \"a\": true,\n}",
        );
        let text = screen_of(&mut app, 100, 30);
        assert!(
            text.contains("│ ! Not valid JSON: line 3, column 1"),
            "{text}"
        );
    }

    #[test]
    fn a_value_over_the_limit_has_its_size_in_red() {
        let large = format!("A={}", "x".repeat(4_200));
        for (width, height) in SIZES {
            let (mut app, _) = reviewing("/dev/shop/env", "A=1", &large);
            let text = screen_of(&mut app, width, height);
            assert!(
                text.contains("4,202 of 4,096 bytes (Standard tier) · too large"),
                "at {width}x{height}\n{text}"
            );
            // A long line goes on in the next row and the end can be reached.
            assert!(text.contains("rows 1-"), "{text}");
        }
        let (mut app, _) = reviewing("/dev/shop/env", "A=1", &large);
        assert_eq!(
            color_of(&mut app, "4,202 of 4,096 bytes"),
            Some(Color::LightRed)
        );
    }

    #[test]
    fn a_refused_save_stands_in_red_at_the_top_of_the_box() {
        for (width, height) in SIZES {
            let (mut app, _) = reviewing("/dev/shop/env", ENV_OLD, ENV_NEW);
            app.review.as_mut().unwrap().failure = Some(String::from(
                "Not saved: AWS refused this: your login is not allowed to do it. AccessDeniedException: User: arn:aws:sts::123456789012:assumed-role/DemoAdmin/demo.user is not authorized to perform: ssm:PutParameter on resource: arn:aws:ssm:us-east-1:123456789012:parameter/dev/shop/env",
            ));
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains("│ Not saved: AWS refused this: your login is not allowed"),
                "{at}"
            );
            // The reason takes a few rows at most; the change stays visible.
            assert!(text.contains("+2 -1 lines"), "{at}");
            assert!(text.contains("│ + DB_POOL_SIZE=25"), "{at}");
            assert!(
                text.contains(" Enter: save · Ctrl-e: edit again · Esc: discard ╯"),
                "{at}"
            );
        }
        let (mut app, _) = reviewing("/dev/shop/env", ENV_OLD, ENV_NEW);
        app.review.as_mut().unwrap().failure = Some(String::from("Not saved: no"));
        assert_eq!(color_of(&mut app, "Not saved: no"), Some(Color::LightRed));
    }

    #[test]
    fn a_secret_shows_a_changed_description_as_its_own_line() {
        let fake = FakeAws::holding("{}", 3);
        let mut input = secret_edit(
            &fake,
            "dev/shop/db",
            r#"{"user":"shop","password":"one"}"#,
            3,
            r#"{"user":"shop","password":"two"}"#,
        );
        if let Current::Secret { description, .. } = &mut input.current {
            *description = String::from("Database login");
        }
        input.new_description = Some(String::from("Database login of the shop"));

        for (width, height) in SIZES {
            let mut app = secrets_app();
            app.review = Some(Review::new(input.clone()));
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("╭ Save dev/shop/db? ─"), "{at}");
            assert!(text.contains("+1 -1 lines · 32 of 65,536 bytes"), "{at}");
            assert!(
                text.contains("│ Description: \"Database login\" → \"Database login of the shop\""),
                "{at}"
            );
            // JSON on one line is compared key by key.
            assert!(text.contains("│ -   \"password\": \"one\""), "{at}");
            assert!(text.contains("│ +   \"password\": \"two\""), "{at}");
        }
    }

    #[test]
    fn a_new_parameter_is_shown_in_the_create_form_of_the_box() {
        for (width, height) in SIZES {
            let mut app = add_form();
            app.add_ps.1 = crate::app::input::user_input::UserInput::with_text("/prod/shop/flags");
            let fake = FakeAws::default();
            app.review_new_parameter(
                String::from("{\n  \"checkout\": true\n}"),
                crate::app::save::Writer::of_session(crate::app::save::AwsClient::Fake(fake)),
            );
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");

            let title = row_with(&text, "Create /prod/shop/flags?");
            assert!(title.contains("Create /prod/shop/flags?  PROD "), "{at}");
            assert!(title.contains(" New parameter ╮"), "{at}");
            assert!(
                text.contains("+3 -0 lines · 22 of 4,096 bytes (Standard tier)"),
                "{at}"
            );
            assert!(text.contains("── The value ─"), "{at}");
            assert!(text.contains("│ +   \"checkout\": true"), "{at}");
            assert!(
                text.contains(" Enter: create · Ctrl-e: edit again · Esc: discard ╯"),
                "{at}"
            );
            // Typed a moment ago: no name to type again.
            assert!(!text.contains("Type the name to save:"), "{at}");
            // The form is not drawn under the box.
            assert!(!text.contains("Ctrl-t"), "{at}");
        }
    }

    #[test]
    fn a_value_of_one_line_keeps_its_summary_line() {
        for (width, height) in SIZES {
            let mut app = add_form();
            app.add_ps.1 = crate::app::input::user_input::UserInput::with_text("/dev/shop/flags");
            app.review_new_parameter(
                String::from("{}"),
                crate::app::save::Writer::of_session(crate::app::save::AwsClient::Fake(
                    FakeAws::default(),
                )),
            );
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains("│ +1 -0 lines · 2 of 4,096 bytes (Standard tier)"),
                "{at}"
            );
            assert!(text.contains("│ + {}"), "{at}");
        }
    }

    #[test]
    fn a_long_change_says_which_rows_are_on_screen_and_scrolls_to_its_end() {
        let old: Vec<String> = (1..=60).map(|n| format!("KEY_{n}=1")).collect();
        let mut new = old.clone();
        new[39] = String::from("KEY_40=2");
        new.push(String::from("KEY_61=1"));
        let (mut app, _) = reviewing("/dev/shop/env", &old.join("\n"), &new.join("\n"));

        // It opens two rows above the first change, not at the top.
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("│ - KEY_40=1"), "{text}");
        assert!(text.contains("│ + KEY_40=2"), "{text}");
        assert!(!text.contains("KEY_1=1 "), "{text}");
        assert!(
            text.contains("── Changes · rows 38-55 of 62 · ↓ more "),
            "{text}"
        );

        let review = app.review.as_mut().unwrap();
        assert_eq!(review.max_scroll, 44);
        review.scroll_by(1000);
        let text = screen_of(&mut app, 80, 24);
        assert!(text.contains("│ + KEY_61=1"), "{text}");
        assert!(text.contains("── Changes · rows 45-62 of 62 ─"), "{text}");
    }

    #[tokio::test]
    async fn the_conflict_box_shows_who_changed_it_the_views_and_the_choices() {
        for (width, height) in SIZES {
            let mut app = in_conflict(
                "/dev/shop/env",
                ENV_OLD,
                ENV_NEW,
                "APP_ENV=dev\nDEBUG=false\nDB_POOL_SIZE=10\nPORT=8080",
            )
            .await;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");

            assert!(
                text.contains("╭ /dev/shop/env was changed while you were editing ─"),
                "{at}"
            );
            assert!(
                text.contains("│ Changed by maya.rivera 2 minutes ago (version 6 to 7)"),
                "{at}"
            );
            assert!(
                text.contains("│  Their change   Your change   If you overwrite "),
                "{at}"
            );
            assert!(
                text.contains("── What you started from, against theirs ─"),
                "{at}"
            );
            assert!(text.contains("│ - DEBUG=true"), "{at}");
            assert!(text.contains("│ + DEBUG=false"), "{at}");
            assert!(!text.contains("FEATURE_X=on"), "{at}");
            // On 80 columns the second key goes on in the next row.
            assert!(
                text.contains("│ m: merge is safe. Their text stays, with your keys DB_POOL_SIZE,"),
                "{at}"
            );
            assert!(text.contains("FEATURE_X."), "{at}");
            assert!(
                text.contains(
                    " Tab: view · Ctrl-e: edit again · o: overwrite · m: merge · Esc: discard ╯"
                ),
                "{at}"
            );

            // Tab: the other two views of the same three texts.
            app.review.as_mut().unwrap().next_view();
            let text = screen_of(&mut app, width, height);
            assert!(
                text.contains("── What you started from, against yours ─"),
                "{text}"
            );
            assert!(text.contains("│ + FEATURE_X=on"), "{text}");
            assert!(!text.contains("DEBUG=false"), "{text}");

            app.review.as_mut().unwrap().next_view();
            let text = screen_of(&mut app, width, height);
            assert!(text.contains("── Theirs, against yours ─"), "{text}");
            assert!(text.contains("│ - DEBUG=false"), "{text}");
            assert!(text.contains("│ + DEBUG=true"), "{text}");
            assert!(text.contains("│ + DB_POOL_SIZE=25"), "{text}");
        }
    }

    #[tokio::test]
    async fn the_conflict_box_says_why_a_merge_is_not_offered_and_leaves_its_key_out() {
        for (width, height) in SIZES {
            let mut app = in_conflict(
                "/dev/shop/env",
                ENV_OLD,
                ENV_NEW,
                "APP_ENV=dev\nDEBUG=true\nDB_POOL_SIZE=50\nPORT=8080",
            )
            .await;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains(
                    "│ No merge here. Both changed DB_POOL_SIZE: merge by hand with Ctrl-e"
                ),
                "{at}"
            );
            assert!(
                text.contains(" Tab: view · Ctrl-e: edit again · o: overwrite · Esc: discard ╯"),
                "{at}"
            );
            assert!(!text.contains("m: merge"), "{at}");
        }
    }

    #[tokio::test]
    async fn after_overwrite_the_review_says_whose_change_it_replaces() {
        for (width, height) in SIZES {
            let mut app = in_conflict(
                "/dev/shop/env",
                ENV_OLD,
                ENV_NEW,
                "APP_ENV=dev\nDEBUG=false\nDB_POOL_SIZE=10\nPORT=8080",
            )
            .await;
            app.review.as_mut().unwrap().overwrite();
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("╭ Save /dev/shop/env? ─"), "{at}");
            assert!(
                text.contains("│ This replaces the change of maya.rivera (version 7)."),
                "{at}"
            );
            // Theirs against yours.
            assert!(text.contains("│ - DEBUG=false"), "{at}");
            assert!(text.contains("│ + DEBUG=true"), "{at}");
            assert!(text.contains(" Enter: save · Ctrl-e: edit again"), "{at}");
        }
    }

    #[tokio::test]
    async fn an_item_that_was_deleted_meanwhile_says_so_in_the_conflict_box() {
        for (width, height) in SIZES {
            let (mut app, fake) = reviewing("/dev/shop/env", ENV_OLD, ENV_NEW);
            fake.0.lock().unwrap().item = None;
            app.confirm_review().await;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains("╭ /dev/shop/env was deleted while you were editing ─"),
                "{at}"
            );
            assert!(
                text.contains("│ AWS no longer has this parameter. Overwrite creates it again."),
                "{at}"
            );
            assert!(text.contains("│ - APP_ENV=dev"), "{at}");
            assert!(text.contains("o: overwrite · Esc: discard ╯"), "{at}");
        }
    }

    #[test]
    fn the_question_before_a_text_is_thrown_away_is_drawn_over_the_box() {
        for (width, height) in SIZES {
            let (mut app, _) = reviewing("/dev/shop/env", ENV_OLD, ENV_NEW);
            assert!(!screen_of(&mut app, width, height).contains("Discard your change?"));
            app.review.as_mut().unwrap().discard_asked = true;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("╭ Discard your change? ─"), "{at}");
            assert!(
                text.contains("│ y: discard · Ctrl-c: quit · any other key: keep │"),
                "{at}"
            );
            // The box under it is still there.
            assert!(text.contains("Save /dev/shop/env?"), "{at}");
        }
    }

    #[test]
    fn the_secret_form_asks_the_same_question_after_esc() {
        for (width, height) in SIZES {
            let mut app = secrets_app();
            app.secrets.form = Some(SecretForm::new_edit("prod/app/db", "", "old"));
            app.discard_form_asked = true;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("╭ Discard your change? ─"), "{at}");
            assert!(
                text.contains("│ y: discard · Ctrl-c: quit · any other key: keep │"),
                "{at}"
            );
            assert!(text.contains("Secret name (can't be changed)"), "{at}");
        }
    }

    #[test]
    fn the_edit_form_of_a_secret_says_that_ctrl_s_reviews() {
        let mut app = secrets_app();
        app.secrets.form = Some(SecretForm::new_edit("prod/app/db", "", "old"));
        let text = screen(&mut app);
        assert!(text.contains("Ctrl-s review"));
        assert!(!text.contains("Ctrl-s save"));
    }

    /// A production item at 80x24 with everything above the changes that
    /// can stand there at once.
    fn crowded_review() -> App {
        let name =
            "/prod/shop/payments/a-service-with-a-very-long-name/and/a/deep/path/database-settings";
        let new = "A=1\none\ntwo\nthree\nfour\nfive\nsix\nseven";
        let (mut app, _) = reviewing(name, "A=1\nB=2", new);
        let review = app.review.as_mut().unwrap();
        review.failure = Some(String::from(
            "AWS did not answer, so it is not known yet whether your change was saved. It still has version 6, but your change can arrive late. Wait a moment, then press Enter: the version is checked first. AWS did not answer in time. Check the network or the VPN, then try again. request has timed out: operation timeout (all attempts including retries) occurred after 10s",
        ));
        review.note = Some(String::from(
            "A colleague saved version 6 while you edited. In the review, lines marked - take their change back.",
        ));
        app
    }

    #[test]
    fn a_crowded_review_keeps_the_failure_the_summary_a_warning_and_the_keys_on_a_small_screen() {
        let mut app = crowded_review();
        let text = screen_of(&mut app, 80, 24);
        let at = format!("at 80x24\n{text}");

        // The failure from its first word, with what to do.
        assert!(
            text.contains("│ AWS did not answer, so it is not known yet whether your change was"),
            "{at}"
        );
        assert!(
            text.contains("then press Enter: the version is checked first."),
            "{at}"
        );
        // The note, the whole name, the summary and the first warning.
        assert!(
            text.contains("│ A colleague saved version 6 while you edited."),
            "{at}"
        );
        assert!(text.contains("│ The whole name:"), "{at}");
        assert!(text.contains("/deep/path/database-settings"), "{at}");
        assert!(text.contains("+7 -1 lines · "), "{at}");
        assert!(text.contains("│ ! Line 2 is not KEY=VALUE: one"), "{at}");
        // The warnings that have no room are counted, not dropped.
        assert!(text.contains("│   and 5 more"), "{at}");
        // The changes, the name field and the keys are all in the box.
        assert!(text.contains("── Changes"), "{at}");
        assert!(text.contains("│ Type the name to save: > "), "{at}");
        assert!(
            text.contains(" Enter: save · Ctrl-e: edit again · Esc: discard ╯"),
            "{at}"
        );
        // And the box stays on the screen.
        assert!(
            row_with(&text, "Save …").contains("database-settings?  PROD "),
            "{at}"
        );
    }

    #[test]
    fn a_crowded_review_has_room_for_more_on_a_larger_screen() {
        for (width, height) in [(100, 30), (130, 34)] {
            let mut app = crowded_review();
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains("│ AWS did not answer, so it is not known yet"),
                "{at}"
            );
            assert!(text.contains("│ ! Line 2 is not KEY=VALUE: one"), "{at}");
            assert!(text.contains("│ ! Line 3 is not KEY=VALUE: two"), "{at}");
            assert!(text.contains("+7 -1 lines · "), "{at}");
            assert!(text.contains("│ Type the name to save: > "), "{at}");
            assert!(text.contains("Esc: discard ╯"), "{at}");
        }
    }

    #[test]
    fn a_change_of_the_layout_alone_is_said_and_shown_at_every_size() {
        let old = r#"{"id":1234567890123456789012345,"s":"x"}"#;
        let new = r#"{"id":1234567890123456789012399,"s":"x"}"#;
        for (width, height) in SIZES {
            let (mut app, _) = reviewing("/uat/shop/feature-flags", old, new);
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("+1 -1 lines · 40 of 4,096 bytes"), "{at}");
            assert!(
                text.contains(
                    "│ Only the layout or how a number is written changes: shown as saved."
                ),
                "{at}"
            );
            assert!(text.contains(&format!("│ - {old}")), "{at}");
            assert!(text.contains(&format!("│ + {new}")), "{at}");
        }
    }

    #[tokio::test]
    async fn the_conflict_box_of_a_production_item_has_the_tag_at_every_size() {
        for (width, height) in SIZES {
            let (mut app, fake) = reviewing("/prod/shop/env", ENV_OLD, ENV_NEW);
            app.review.as_mut().unwrap().typed =
                crate::app::input::user_input::UserInput::with_text("/prod/shop/env");
            fake.colleague_saves(
                "APP_ENV=dev\nDEBUG=false\nDB_POOL_SIZE=10\nPORT=8080",
                "maya.rivera",
            );
            app.confirm_review().await;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains("╭ /prod/shop/env was changed while you were editing  PROD  ─"),
                "{at}"
            );
            assert_eq!(color_of(&mut app, " PROD "), Some(Color::White), "{at}");
        }
        // No tag for an item that is not production.
        let mut app = in_conflict("/dev/shop/env", ENV_OLD, ENV_NEW, "APP_ENV=qa").await;
        assert!(!screen(&mut app).contains("PROD"));
    }

    #[tokio::test]
    async fn the_conflict_box_says_why_no_merge_is_offered_for_a_changed_comment() {
        let old = "# mail\nSMTP_PORT=25\nLOG_LEVEL=info";
        let mine =
            "# keep in step with the deploy pipeline\n# mail\nSMTP_PORT=2525\nLOG_LEVEL=info";
        let theirs = "# mail\nSMTP_PORT=25\nLOG_LEVEL=debug";
        for (width, height) in SIZES {
            let mut app = in_conflict("/uat/shop/env", old, mine, theirs).await;
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains(
                    "│ No merge here. You also changed lines that are not keys (a comment"
                ),
                "{at}"
            );
            assert!(text.contains("Ctrl-e  "), "{at}");
            assert!(!text.contains("m: merge"), "{at}");
            assert!(text.contains("o: overwrite · Esc: discard ╯"), "{at}");
        }
    }

    #[tokio::test]
    async fn the_conflict_box_names_the_settings_that_they_changed_at_every_size() {
        for (width, height) in SIZES {
            let mut app = in_conflict("/dev/shop/env", ENV_OLD, ENV_NEW, ENV_OLD).await;
            app.review
                .as_mut()
                .unwrap()
                .conflict
                .as_mut()
                .unwrap()
                .settings = Some(String::from(
                "They changed the type (String to SecureString), the tier, the KMS key and the description. A save keeps that as they set it.",
            ));
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains(
                    "│ They changed the type (String to SecureString), the tier, the KMS key"
                ),
                "{at}"
            );
            assert!(text.contains("that as they set it."), "{at}");
            assert!(text.contains("Esc: discard ╯"), "{at}");
        }
    }

    #[test]
    fn the_secret_form_shows_what_it_holds_after_a_conflict_at_every_size() {
        for (width, height) in SIZES {
            let mut app = secrets_app();
            let mut form = SecretForm::new_edit("prod/app/db", "", r#"{"user":"shop"}"#);
            form.note = Some(String::from(
                "A colleague saved version 19443e47 while you edited. In the review, lines marked - take their change back.",
            ));
            app.secrets.form = Some(form);
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains("A colleague saved version 19443e47 while you edited."),
                "{at}"
            );
            // Its end is on screen too, on the row below.
            assert!(text.contains("back."), "{at}");
            // The value and the keys are still there.
            assert!(text.contains("user"), "{at}");
            assert!(text.contains("Ctrl-s review"), "{at}");
        }
        let mut app = secrets_app();
        let mut form = SecretForm::new_edit("prod/app/db", "", "old");
        form.note = Some(String::from("A colleague saved"));
        app.secrets.form = Some(form);
        assert_eq!(
            color_of(&mut app, "A colleague saved"),
            Some(Color::LightMagenta)
        );
    }

    #[test]
    fn every_key_of_the_secret_form_is_on_screen_whole_at_every_size() {
        for (width, height) in SIZES {
            for form in [
                SecretForm::new_edit("prod/app/db", "", r#"{"user":"shop"}"#),
                SecretForm::new_create(),
            ] {
                let mut app = secrets_app();
                app.secrets.form = Some(form);
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                for hint in [
                    "Tab/↓/Enter next field",
                    "Shift-Tab/↑ previous field",
                    "Esc cancel",
                    "Ctrl-n add row",
                    "Ctrl-x remove row",
                    "Ctrl-p key/value ⇄ plaintext",
                    "Ctrl-e open in $EDITOR",
                ] {
                    assert!(text.contains(hint), "{hint} {at}");
                }
                assert!(
                    text.contains("Ctrl-s review") || text.contains("Ctrl-s save"),
                    "{at}"
                );
            }
        }
    }

    #[test]
    fn a_tab_in_a_value_does_not_break_the_border_of_the_panel() {
        for (width, height) in SIZES {
            let mut app = with_metadata(parameters_app(&["/dev/shop/env"]));
            app.parameter_stores.ps_values =
                vec![crate::app::aws::parameter_store::ParameterStoreMetadata {
                    name: Some("/dev/shop/env".into()),
                    arn: None,
                    value: Some("A=1\n\tB=\t2\nC=3".into()),
                    store_type: None,
                    version: 3,
                    last_modified_date: None,
                }];
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            let row = row_with(&text, "B=");
            assert!(row.contains("    B=    2"), "{at}");
            // The border of the panel is where it is in every other row.
            let border = |row: &str| row.chars().rev().position(|c| c == '│');
            assert_eq!(border(row), border(row_with(&text, "A=1")), "{at}");
        }
    }

    #[test]
    fn a_name_that_aws_would_refuse_is_not_called_free() {
        let mut app = parameters_app(&["/dev/shop/env"]);
        app.add_ps = (
            true,
            crate::app::input::user_input::UserInput::with_text("/dev/shop/my new"),
        );
        app.input_mode = crate::app::input::user_input::InputMode::Editing;
        for (width, height) in SIZES {
            let text = screen_of(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(!text.contains("This name is free"), "{at}");
            assert!(text.contains("✗ A name can't have a space."), "{at}");
        }
    }

    /// The keys that make everyday work fast: the order of the lists, the
    /// filter and its matches, the copy menu, the filter of the history.
    mod everyday_speed {
        use super::*;
        use crate::app::{
            aws::parameter_store::ParameterStoreMetadata,
            history::{History, HistoryEntry},
            input::user_input::UserInput,
        };
        use aws_sdk_ssm::{primitives::DateTime, types::ParameterMetadata};
        use ratatui::buffer::Buffer;

        const ARN: &str = "arn:aws:ssm:us-east-1:123456789012:parameter";

        /// Parameter Store with four parameters. /dev/shop/env holds forty
        /// keys, KEY_0 to KEY_39, and is selected.
        pub(super) fn parameters() -> App {
            let long: String = (0..40).map(|i| format!("KEY_{i}=value-{i}\n")).collect();
            let items = [
                ("/dev/billing/env", "PORT=1", 400),
                ("/dev/shop/env", long.as_str(), 100),
                ("/prod/shop/env", "KEY_3=x", 300),
                ("/qa/shop/flags", "{\"beta\": true}", 200),
            ];
            let mut app = App::new(Args::default());
            for (name, value, changed) in items {
                app.parameter_stores.items.push(name.to_string());
                app.parameter_stores.ps_metadata.push(
                    ParameterMetadata::builder()
                        .name(name)
                        .version(3)
                        .last_modified_date(DateTime::from_secs(changed))
                        .build(),
                );
                app.parameter_stores.ps_values.push(ParameterStoreMetadata {
                    name: Some(name.to_string()),
                    arn: Some(format!("{ARN}{name}")),
                    value: Some(value.to_string()),
                    last_modified_date: None,
                    version: 3,
                    store_type: None,
                });
            }
            app.set_ps_list();
            app.list_select(1);
            app
        }

        fn filter(app: &mut App, text: &str) {
            app.search.1 = UserInput::with_text(text);
            app.rebuild_list();
            app.reset_details_scroll();
        }

        pub(super) fn buffer_of(app: &mut App, width: u16, height: u16) -> Buffer {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| render(app, f)).unwrap();
            terminal.backend().buffer().clone()
        }

        /// The colours of the first cell of `needle`: text and background.
        fn colors_of(buffer: &Buffer, needle: &str) -> Option<(Color, Color)> {
            (0..buffer.area.height).find_map(|y| {
                let row: String = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect();
                let at = row.find(needle)?;
                let column = row[..at].chars().count() as u16;
                Some((buffer[(column, y)].fg, buffer[(column, y)].bg))
            })
        }

        /// The row of the screen that holds `needle`.
        fn row_of<'a>(text: &'a str, needle: &str) -> &'a str {
            text.lines()
                .find(|row| row.contains(needle))
                .unwrap_or_else(|| panic!("no row with {needle:?} in\n{text}"))
        }

        #[test]
        fn the_bottom_of_the_list_says_the_order_at_every_size() {
            for (width, height) in SIZES {
                let mut app = parameters();
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains(" s: sort · by name ╯"), "{at}");
                // By name: /dev/billing/env is the first row.
                let rows: Vec<&str> = text.lines().collect();
                let top = rows.iter().position(|row| row.contains(" PS (All) - [4] "));
                assert!(rows[top.unwrap() + 1].contains("/dev/billing/env"), "{at}");

                app.toggle_sort();
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                let order = if width == 80 {
                    " s: newest first ╯"
                } else {
                    " s: sort · newest first ╯"
                };
                assert!(text.contains(order), "{at}");
                // The newest change first, and the cursor on the same item.
                let rows: Vec<&str> = text.lines().collect();
                let top = rows.iter().position(|row| row.contains(" PS (All) - [4] "));
                let list: Vec<&str> = rows[top.unwrap() + 1..][..4].to_vec();
                assert!(list[0].contains("/dev/billing/env"), "{at}");
                assert!(list[1].contains("/prod/shop/env"), "{at}");
                assert!(list[2].contains("/qa/shop/flags"), "{at}");
                assert!(
                    list[3].contains(">") && list[3].contains("/dev/shop/env"),
                    "{at}"
                );
            }
        }

        #[test]
        fn the_order_that_is_not_the_usual_one_stands_out() {
            let mut app = parameters();
            let buffer = buffer_of(&mut app, 130, 34);
            assert_eq!(
                colors_of(&buffer, "s: sort").map(|colors| colors.0),
                Some(Color::LightCyan)
            );
            app.toggle_sort();
            let buffer = buffer_of(&mut app, 130, 34);
            assert_eq!(
                colors_of(&buffer, "s: sort").map(|colors| colors.0),
                Some(Color::LightYellow)
            );
        }

        #[test]
        fn the_secret_list_says_its_order_too() {
            for (width, height) in SIZES {
                let mut app = secrets_app();
                let text = screen_of(&mut app, width, height);
                assert!(text.contains(" s: sort · by name ╯"), "{width}\n{text}");
                app.toggle_sort();
                let text = screen_of(&mut app, width, height);
                assert!(text.contains("newest first ╯"), "{width}\n{text}");
            }
        }

        #[test]
        fn a_list_with_a_filter_shows_the_way_out_of_it_at_every_size() {
            for (width, height) in SIZES {
                let mut app = parameters();
                filter(&mut app, "shop");
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains(" PS (shop) - [3] "), "{at}");
                let foot = row_of(&text, "╰ Esc: clear");
                assert!(foot.contains("by name ╯"), "{at}");
                if width == 130 {
                    assert!(
                        foot.starts_with("╰ Esc: clear the filter ── s: by name ╯"),
                        "{at}"
                    );
                }

                app.toggle_sort();
                let text = screen_of(&mut app, width, height);
                let foot = row_of(&text, "╰ Esc: clear");
                assert!(foot.contains("newest "), "at {width}x{height}\n{text}");

                // While the box is open, Esc closes the box and the filter
                // stays: the line does not promise anything else.
                app.toggle_search();
                let text = screen_of(&mut app, width, height);
                assert!(!text.contains("Esc: clear"), "at {width}x{height}\n{text}");
                app.toggle_search();

                assert!(app.clear_filter());
                let text = screen_of(&mut app, width, height);
                assert!(text.contains(" PS (All) - [4] "), "{at}");
                assert!(!text.contains("Esc: clear"), "{at}");
            }
        }

        #[test]
        fn a_failed_reload_keeps_its_place_on_the_bottom_of_the_list() {
            let mut app = parameters();
            app.ps_load_error = Some("no network".into());
            let text = screen_of(&mut app, 130, 34);
            assert!(text.contains("╰ ✗ reload failed, press r "), "{text}");
            assert!(text.contains(" by name ╯"), "{text}");
            let text = screen_of(&mut app, 80, 24);
            assert!(text.contains("╰ ✗ reload failed "), "{text}");
        }

        #[test]
        fn the_part_of_a_name_that_matched_the_filter_has_another_colour() {
            for (width, height) in SIZES {
                let mut app = parameters();
                filter(&mut app, "SHOP");
                // A row that is in the list only: the selected name is
                // also in the panels around it.
                app.list_select(0);
                let buffer = buffer_of(&mut app, width, height);
                assert_eq!(
                    colors_of(&buffer, "shop/flags").map(|colors| colors.0),
                    Some(Color::Yellow),
                    "{width}"
                );
                // The rest of the name keeps its colour.
                assert_ne!(
                    colors_of(&buffer, "/qa/shop").map(|colors| colors.0),
                    Some(Color::Yellow),
                    "{width}"
                );
                assert_ne!(
                    colors_of(&buffer, "/flags").map(|colors| colors.0),
                    Some(Color::Yellow),
                    "{width}"
                );
            }

            // The same in the list of secrets.
            let mut app = secrets_app();
            filter(&mut app, "APP/T");
            app.secrets.state.select(None);
            let buffer = buffer_of(&mut app, 100, 30);
            assert_eq!(
                colors_of(&buffer, "app/token").map(|colors| colors.0),
                Some(Color::Yellow)
            );
            assert_ne!(
                colors_of(&buffer, "prod/app/token").map(|colors| colors.0),
                Some(Color::Yellow)
            );
        }

        #[test]
        fn the_value_panel_marks_the_matches_and_scrolls_to_the_first_one() {
            for (width, height) in SIZES {
                let mut app = parameters();
                // KEY_3 and KEY_30 to KEY_39, each also in its value.
                filter(&mut app, "key_3");
                assert_eq!(app.selected_name().unwrap(), "/dev/shop/env");
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains("─ match 1 of 11 "), "{at}");
                assert!(text.contains("KEY_3=value-3"), "{at}");
                assert!(text.contains("╰ n: next match · N: previous ─"), "{at}");
                assert!(text.contains(" y: copy · c: copy menu "), "{at}");
                assert_eq!(app.value_matches, 11, "{at}");

                // The current match and the others have their own colours.
                let buffer = buffer_of(&mut app, width, height);
                assert_eq!(
                    colors_of(&buffer, "KEY_3=value-3"),
                    Some((Color::Black, Color::LightGreen)),
                    "{at}"
                );
                assert_eq!(
                    colors_of(&buffer, "match 1 of 11"),
                    Some((Color::Black, Color::Yellow)),
                    "{at}"
                );

                // n goes on to KEY_30, far down: the panel scrolls there.
                assert!(!text.contains("KEY_30=value-30"), "{at}");
                app.next_match(true);
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains("─ match 2 of 11 "), "{at}");
                assert!(text.contains("KEY_30=value-30"), "{at}");
                let buffer = buffer_of(&mut app, width, height);
                assert_eq!(
                    colors_of(&buffer, "KEY_30=value-30"),
                    Some((Color::Black, Color::LightGreen)),
                    "{at}"
                );
                assert_eq!(
                    colors_of(&buffer, "KEY_31=value-31"),
                    Some((Color::Black, Color::Yellow)),
                    "{at}"
                );

                // N from the first match goes around to the last one.
                app.next_match(false);
                app.next_match(false);
                let text = screen_of(&mut app, width, height);
                assert!(
                    text.contains("─ match 11 of 11 "),
                    "at {width}x{height}\n{text}"
                );
                assert!(
                    text.contains("KEY_39=value-39"),
                    "at {width}x{height}\n{text}"
                );
            }
        }

        #[test]
        fn the_number_of_the_match_keeps_its_place_beside_a_long_name() {
            let mut app = parameters();
            let long = format!("/dev/shop/{}/env", "a-long-part-of-the-name".repeat(3));
            app.parameter_stores.items[1] = long.clone();
            app.parameter_stores.ps_metadata[1].name = Some(long.clone());
            app.parameter_stores.ps_values[1].name = Some(long);
            app.set_ps_list();
            filter(&mut app, "key_3");
            app.list_select(0);
            for (width, height) in SIZES {
                let text = screen_of(&mut app, width, height);
                // The name is shortened inside its brackets.
                assert!(
                    text.contains("…] ─ match 1 of 11 "),
                    "at {width}x{height}\n{text}"
                );
            }
        }

        #[test]
        fn the_prod_tag_stays_in_the_title_beside_the_number_of_the_match() {
            // A parameter: the filter text is in its value.
            let mut app = parameters();
            let long = format!("/prod/shop/{}/env", "a-long-part-of-the-name".repeat(3));
            let stores = &mut app.parameter_stores;
            let place = stores
                .items
                .iter()
                .position(|name| name == "/prod/shop/env");
            let place = place.unwrap();
            stores.items[place] = long.clone();
            stores.ps_metadata[place].name = Some(long.clone());
            stores.ps_values[place].name = Some(long.clone());
            app.set_ps_list();
            filter(&mut app, "key_3");
            let place = app
                .parameter_stores
                .display_items
                .iter()
                .position(|name| *name == long);
            app.list_select(place.unwrap());
            for (width, height) in SIZES {
                let text = screen_of(&mut app, width, height);
                let title = text.lines().find(|line| line.contains(" match 1 of "));
                let title = title.unwrap_or_else(|| panic!("at {width}x{height}\n{text}"));
                assert!(title.contains("…]  PROD  ─"), "at {width}x{height}\n{text}");
            }

            // A secret, with the name of the view beside it as well.
            let mut app = App::new(Args {
                service: Service::SecretsManager,
                ..Args::default()
            });
            app.secrets.set_entries(vec![SecretEntry {
                name: "prod/billing/api".into(),
                ..SecretEntry::default()
            }]);
            app.secrets.values.insert(
                "prod/billing/api".into(),
                SecretValue {
                    text: r#"{"url":"https://billing.example.com"}"#.into(),
                    ..SecretValue::default()
                },
            );
            filter(&mut app, "billing");
            app.list_select(0);
            for (width, height) in SIZES {
                let text = screen_of(&mut app, width, height);
                let title = text.lines().find(|line| line.contains(" match 1 of 1 "));
                let title = title.unwrap_or_else(|| panic!("at {width}x{height}\n{text}"));
                assert!(
                    title.contains("]  PROD  ─") && title.contains(" Key/value "),
                    "at {width}x{height}\n{text}"
                );
            }
        }

        #[test]
        fn without_a_match_in_the_value_the_panel_is_as_always() {
            for (width, height) in SIZES {
                let mut app = parameters();
                // Found in the name only.
                filter(&mut app, "dev/shop");
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(!text.contains("match "), "{at}");
                assert!(!text.contains("n: next match"), "{at}");
                assert!(text.contains(" v3 - [/dev/shop/env] "), "{at}");
                assert!(text.contains("KEY_0=value-0"), "{at}");
                assert!(text.contains(" y: copy · c: copy menu "), "{at}");
                assert_eq!(app.value_matches, 0, "{at}");
            }
        }

        #[test]
        fn the_reason_of_a_value_that_could_not_be_read_is_not_searched() {
            let mut app = parameters();
            app.parameter_stores.ps_values.remove(1);
            app.parameter_stores
                .unread
                .insert("/dev/shop/env".into(), "AccessDenied for shop".into());
            filter(&mut app, "shop");
            app.list_select(0);
            let text = screen_of(&mut app, 130, 34);
            assert!(text.contains("AccessDenied for shop"), "{text}");
            assert!(!text.contains("match "), "{text}");
            assert_eq!(app.value_matches, 0);
        }

        fn shown_secret(text: &str) -> App {
            let mut app = secrets_app();
            app.secrets.values.insert(
                "prod/app/db".into(),
                SecretValue {
                    text: text.to_string(),
                    stages: vec!["AWSCURRENT".into()],
                    ..SecretValue::default()
                },
            );
            app
        }

        #[test]
        fn a_secret_that_is_shown_has_its_matches_marked_and_a_hidden_one_has_none() {
            for (width, height) in SIZES {
                // The filter finds the secret by its value, which is shown.
                let mut app = shown_secret(r#"{"username":"admin","secret_key":"s3"}"#);
                filter(&mut app, "secret");
                assert_eq!(app.secrets.display_items, ["prod/app/db"]);
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                // The head of the table says "Secret key" and "Secret
                // value": that is not the value, and is not counted.
                assert!(text.contains(" Key/value ─ match 1 of 1 "), "{at}");
                assert!(text.contains("n: next match"), "{at}");
                let buffer = buffer_of(&mut app, width, height);
                assert_eq!(
                    colors_of(&buffer, "secret_key"),
                    Some((Color::Black, Color::LightGreen)),
                    "{at}"
                );
                assert_ne!(
                    colors_of(&buffer, "Secret key").map(|colors| colors.1),
                    Some(Color::Yellow),
                    "{at}"
                );

                // The plaintext view counts the same place.
                app.secrets.plaintext_view = true;
                let text = screen_of(&mut app, width, height);
                assert!(
                    text.contains(" Plaintext ─ match 1 of 1 "),
                    "at {width}\n{text}"
                );

                // Hidden again: nothing is shown, counted or jumped to.
                app.secrets.values.clear();
                app.search.1 = UserInput::with_text("prod");
                app.rebuild_list();
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains("The secret value is hidden."), "{at}");
                assert!(!text.contains("match "), "{at}");
                assert_eq!(app.value_matches, 0, "{at}");
            }
        }

        #[test]
        fn the_copy_menu_lists_what_can_be_copied_at_every_size() {
            for (width, height) in SIZES {
                let mut app = parameters();
                app.list_select(0);
                app.parameter_stores.ps_values[0].value =
                    Some("PORT=8080\nDB_HOST=db.example.com\nDB_PASSWORD=hunter2".into());
                app.open_copy_menu();
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(
                    text.contains(" Copy from the parameter /dev/billing/env "),
                    "{at}"
                );
                assert!(text.contains("─ ?: help ╮"), "{at}");
                assert!(text.contains("> Name         /dev/billing/env"), "{at}");
                assert!(
                    text.contains("  ARN          arn:aws:ssm:us-east-1:123456789012"),
                    "{at}"
                );
                assert!(text.contains("  Whole value  3 lines"), "{at}");
                assert!(text.contains("  Value of key PORT"), "{at}");
                assert!(text.contains("  Value of key DB_PASSWORD"), "{at}");
                assert!(
                    text.contains("Type the first letters of a key to jump to it."),
                    "{at}"
                );
                assert!(
                    text.contains(
                        " j/k: move · letters: jump to a key · Enter: copy · Esc: close ╯"
                    ),
                    "{at}"
                );
                // The value of a key is never on screen in the menu.
                let menu: String = text
                    .lines()
                    .filter(|row| row.contains("Value of key"))
                    .collect();
                assert!(!menu.contains("hunter2") && !menu.contains("8080"), "{at}");

                // Typed letters jump, and the menu says what was typed.
                let menu = app.copy_menu.as_mut().unwrap();
                menu.type_letter('d');
                menu.type_letter('b');
                menu.type_letter('_');
                menu.type_letter('p');
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains("> Value of key DB_PASSWORD"), "{at}");
                assert!(text.contains("Keys that start with: db_p"), "{at}");

                app.copy_menu.as_mut().unwrap().type_letter('x');
                let text = screen_of(&mut app, width, height);
                assert!(
                    text.contains("No key starts with `db_px`."),
                    "at {width}x{height}\n{text}"
                );
            }
        }

        #[test]
        fn a_long_list_of_keys_scrolls_inside_the_copy_menu() {
            for (width, height) in SIZES {
                let mut app = parameters();
                app.open_copy_menu();
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                // Forty keys do not fit: the menu says where the cursor is.
                assert!(text.contains("Row 1 of 43. Type the first letters"), "{at}");
                assert!(text.contains(" Enter: copy · Esc: close ╯"), "{at}");
                assert!(!text.contains("Value of key KEY_39"), "{at}");

                app.copy_menu.as_mut().unwrap().move_by(isize::MAX);
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains("> Value of key KEY_39"), "{at}");
                assert!(text.contains("Row 43 of 43."), "{at}");
            }
        }

        #[test]
        fn the_copy_menu_of_a_hidden_secret_says_to_press_v_first() {
            for (width, height) in SIZES {
                let mut app = secrets_app();
                app.secrets.entries[0].arn =
                    Some("arn:aws:secretsmanager:us-east-1:1:secret:prod/app/db-AbCdEf".into());
                app.open_copy_menu();
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains(" Copy from the secret prod/app/db "), "{at}");
                assert!(
                    text.contains("The value is hidden. To copy it or one of its keys,"),
                    "{at}"
                );
                assert!(text.contains("press Esc, then v,"), "{at}");
                assert!(text.contains("> Name         prod/app/db"), "{at}");
                assert!(
                    text.contains("  ARN          arn:aws:secretsmanager"),
                    "{at}"
                );
                assert!(!text.contains("Whole value"), "{at}");
                assert!(!text.contains("Value of key"), "{at}");
                assert!(
                    text.contains(" j/k: move · Enter: copy · Esc: close ╯"),
                    "{at}"
                );
                assert!(!text.contains("letters"), "{at}");
            }
        }

        #[test]
        fn the_copy_menu_of_a_shown_secret_names_its_keys_and_not_their_values() {
            let mut app = shown_secret(r#"{"username":"admin","password":"hunter2"}"#);
            app.open_copy_menu();
            for (width, height) in SIZES {
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains("  Whole value  1 line"), "{at}");
                assert!(text.contains("  Value of key password"), "{at}");
                let menu: String = text
                    .lines()
                    .filter(|row| row.contains("Value of key") || row.contains("Whole value"))
                    .collect();
                assert!(!menu.contains("hunter2"), "{at}");
            }
        }

        #[test]
        fn the_help_opens_over_the_copy_menu() {
            let mut app = parameters();
            app.open_copy_menu();
            app.show_help = true;
            let text = screen_of(&mut app, 130, 34);
            assert!(text.contains("+ Help - Parameter Store"), "{text}");
            app.close_help();
            assert!(screen_of(&mut app, 130, 34).contains(" Copy from the parameter "));
        }

        fn version(label: &str, value: &str, date: &str, user: &str) -> HistoryEntry {
            HistoryEntry {
                id: label.trim_start_matches('v').to_string(),
                label: label.to_string(),
                date: date.to_string(),
                user: Some(user.to_string()),
                tags: vec![],
                is_current: label == "v4",
                details: vec![("Changed by".into(), user.to_string())],
                value: Ok(value.to_string()),
            }
        }

        /// DB_HOST came with v1 and was changed by maya in v3.
        pub(super) fn history_app() -> App {
            let mut app = parameters();
            app.history = Some(History::new(
                Service::ParameterStore,
                "/dev/shop/env",
                vec![
                    version(
                        "v4",
                        "DB_HOST=b\nPORT=2\nDEBUG=1",
                        "04 Dec 2026 10:00",
                        "leo",
                    ),
                    version("v3", "DB_HOST=b\nPORT=2", "03 Dec 2026 10:00", "maya"),
                    version("v2", "DB_HOST=a\nPORT=2", "02 Dec 2026 10:00", "leo"),
                    version("v1", "DB_HOST=a\nPORT=1", "01 Dec 2026 10:00", "deploy-bot"),
                ],
            ));
            app
        }

        #[test]
        fn the_history_view_has_a_field_that_filters_the_versions_at_every_size() {
            for (width, height) in SIZES {
                let mut app = history_app();
                let text = screen_of(&mut app, width, height);
                assert!(
                    text.contains(" Versions [4] "),
                    "at {width}x{height}\n{text}"
                );
                assert!(text.contains("/: find"), "at {width}x{height}\n{text}");

                let history = app.history.as_mut().unwrap();
                history.open_filter();
                history.filter = UserInput::with_text("DB_HOST");
                history.apply_filter();
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|f| render(&mut app, f)).unwrap();
                let cursor = terminal.get_cursor_position().unwrap();
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");

                assert!(text.contains("╭ Versions that changed the text ─"), "{at}");
                assert!(text.contains("│ > DB_HOST "), "{at}");
                assert!(
                    text.contains("╭ changed DB_HOST: 2 of 4 versions ─"),
                    "{at}"
                );
                // Who changed that key, and when.
                assert!(text.contains("03 Dec 2026 10:00 · maya"), "{at}");
                assert!(text.contains("01 Dec 2026 10:00 · deploy-bot"), "{at}");
                assert!(!text.contains("02 Dec 2026 10:00"), "{at}");
                assert!(!text.contains("04 Dec 2026 10:00"), "{at}");
                assert!(text.contains("Esc: all versions ╯"), "{at}");
                assert!(text.contains("Enter: keep"), "{at}");
                // The cursor is in the field, after the text.
                let row = text.lines().nth(cursor.y as usize).unwrap();
                let before: String = row.chars().take(cursor.x as usize).collect();
                assert!(before.ends_with("> DB_HOST"), "{at}");

                // The change of the selected version is compared with the
                // version before it, and the text stands out in it.
                // On the narrow screen the label is short.
                let label = if width == 80 {
                    "Changes: v2 → v3"
                } else {
                    "Changes in this version: v2 → v3"
                };
                assert!(text.contains(label), "{at}");
                let buffer = buffer_of(&mut app, width, height);
                assert_eq!(
                    colors_of(&buffer, "DB_HOST=b").map(|colors| colors.1),
                    Some(Color::Yellow),
                    "{at}"
                );

                // Enter: the field closes, the filter and its title stay.
                app.history.as_mut().unwrap().filter_open = false;
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(!text.contains("Versions that changed the text"), "{at}");
                assert!(
                    text.contains("╭ changed DB_HOST: 2 of 4 versions ─"),
                    "{at}"
                );
                assert!(text.contains("Esc: all versions ╯"), "{at}");
                assert!(text.contains("/: find"), "{at}");

                // Esc: all versions again.
                assert!(app.history.as_mut().unwrap().clear_filter());
                let text = screen_of(&mut app, width, height);
                assert!(
                    text.contains(" Versions [4] "),
                    "at {width}x{height}\n{text}"
                );
                assert!(text.contains("Esc: close ╯"), "at {width}x{height}\n{text}");
            }
        }

        #[test]
        fn the_chart_follows_the_filtered_list() {
            let mut app = history_app();
            let text = screen_of(&mut app, 130, 40);
            let names = row_of(&text, "[v4]");
            assert!(names.contains("v1") && names.contains("v2") && names.contains("v3"));

            let history = app.history.as_mut().unwrap();
            history.filter = UserInput::with_text("db_host");
            history.apply_filter();
            let text = screen_of(&mut app, 130, 40);
            assert!(text.contains("Changes per version"), "{text}");
            let names = row_of(&text, "[v3]");
            assert!(names.contains("v1"), "{text}");
            assert!(!names.contains("v2") && !names.contains("v4"), "{text}");
        }

        #[test]
        fn a_long_filter_text_is_cut_and_the_numbers_stay_in_the_title() {
            let mut app = history_app();
            let history = app.history.as_mut().unwrap();
            history.filter = UserInput::with_text("a text that is much too long for the title");
            history.apply_filter();
            for (width, height) in SIZES {
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                assert!(text.contains("…: 0 of 4 versions "), "{at}");
                assert!(text.contains("Changes in this version: none "), "{at}");
                assert!(text.contains("╭ changed a text t"), "{at}");
                assert!(text.contains("No version added, removed or"), "{at}");
                // The whole note is on screen, also where it is broken
                // into several rows.
                assert!(text.contains("title`."), "{at}");
            }
        }

        #[test]
        fn the_header_names_the_sort_key_where_a_row_has_room() {
            let mut app = parameters();
            for (width, height) in SIZES {
                let text = screen_of(&mut app, width, height);
                assert!(
                    text.contains("<s> Sort  <H> History  <m> Mouse: on"),
                    "at {width}x{height}\n{text}"
                );
            }
        }
    }

    /// The look of the screen: views that fill it, one highlight for a
    /// selected row, rows that break between words, the first screen.
    mod finished_look {
        use super::everyday_speed::{buffer_of, history_app, parameters};
        use super::*;
        use crate::app::input::user_input::UserInput;
        use crate::ui::ui_block::status::SELECTED_BAND;
        use ratatui::buffer::Buffer;

        fn rows_of(buffer: &Buffer) -> Vec<String> {
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect()
                })
                .collect()
        }

        /// Where `needle` starts: column and row.
        fn place_of(buffer: &Buffer, needle: &str) -> (u16, u16) {
            rows_of(buffer)
                .iter()
                .enumerate()
                .find_map(|(y, row)| {
                    row.find(needle)
                        .map(|at| (row[..at].chars().count() as u16, y as u16))
                })
                .unwrap_or_else(|| panic!("no {needle:?} in\n{}", rows_of(buffer).join("\n")))
        }

        /// The selected parameter gets `value`.
        fn with_value(value: &str) -> App {
            let mut app = parameters();
            app.parameter_stores.ps_values[1].value = Some(value.to_string());
            app.reset_details_scroll();
            app
        }

        #[test]
        fn the_views_that_fill_the_screen_leave_nothing_of_the_page_beside_them() {
            for (width, height) in SIZES {
                let mut history = history_app();
                let mut help = parameters();
                help.show_help = true;
                let mut copy = parameters();
                copy.open_copy_view();

                for (app, title) in [
                    (
                        &mut history,
                        "╭ + History - Parameter Store - /dev/shop/env ",
                    ),
                    (&mut help, "╭ + Help - Parameter Store "),
                ] {
                    let text = screen_of(app, width, height);
                    let at = format!("at {width}x{height}\n{text}");
                    let rows: Vec<&str> = text.lines().collect();
                    // A frame from corner to corner of the screen.
                    assert!(rows[0].starts_with(title), "{at}");
                    assert!(rows[0].ends_with('╮'), "{at}");
                    let last = rows[height as usize - 1];
                    assert!(last.starts_with('╰') && last.ends_with('╯'), "{at}");
                    for row in &rows[1..height as usize - 1] {
                        assert!(row.starts_with('│') && row.ends_with('│'), "{at}");
                    }
                    // Nothing of the header or of the list.
                    for piece in ["Name:", "Account", "PS (", "<a> Add", "▐", "▌"] {
                        assert!(!text.contains(piece), "{piece} {at}");
                    }
                }

                let text = screen_of(&mut copy, width, height);
                assert!(text.starts_with(" Copy view · /dev/shop/env"), "{text}");
                for piece in ["Name:", "Account", "PS (", "▐", "│"] {
                    assert!(!text.contains(piece), "{piece} at {width}x{height}\n{text}");
                }
            }
        }

        #[test]
        fn the_help_page_keeps_its_text_together_in_the_middle() {
            let mut app = parameters();
            app.show_help = true;
            // Two columns on a wide screen, one on a narrow one.
            let wide = screen_of(&mut app, 130, 34);
            let row = wide
                .lines()
                .find(|row| row.contains("[ General ]"))
                .unwrap();
            assert!(row.contains("[ Parameter Store ]"), "{wide}");
            let left = row.chars().take_while(|c| *c != '[').count();
            let right = row.chars().rev().take_while(|c| *c != ']').count();
            assert!(left > 5 && right > 5, "{wide}");

            let narrow = screen_of(&mut app, 80, 24);
            let row = narrow
                .lines()
                .find(|row| row.contains("[ General ]"))
                .unwrap();
            assert!(!row.contains("[ Parameter Store ]"), "{narrow}");
            // Every line of the page is whole between the borders.
            assert!(
                narrow.contains(": move in the list, or scroll the content  "),
                "{narrow}"
            );
            assert!(narrow.contains(" j/k ↓/↑ PgDn/PgUp wheel: scroll   Esc, q or ?: close ╯"));
        }

        #[test]
        fn the_selected_version_has_one_band_and_keeps_its_colours() {
            for (width, height) in SIZES {
                let mut app = history_app();
                let buffer = buffer_of(&mut app, width, height);
                let (x, y) = place_of(&buffer, ">● v4");
                // Both rows of the version, from border to border of the
                // list: one background, and nothing reversed.
                let (first, last) = (x, x + 35);
                assert_eq!(buffer[(first - 1, y)].symbol(), "│");
                assert_eq!(buffer[(last + 1, y)].symbol(), "│");
                for row in [y, y + 1] {
                    for column in first..=last {
                        let cell = &buffer[(column, row)];
                        assert_eq!(cell.bg, SELECTED_BAND, "{column} {row}");
                        assert!(!cell.modifier.contains(Modifier::REVERSED));
                    }
                }
                // The counts keep green and red, the name its cyan.
                let (added, _) = place_of(&buffer, "+1 -0");
                assert_eq!(buffer[(added, y)].fg, Color::LightGreen);
                assert_eq!(buffer[(added + 3, y)].fg, Color::LightRed);
                assert_eq!(buffer[(x + 3, y)].fg, Color::LightCyan);
                // The date under it is not dark grey on the dark band.
                assert_eq!(buffer[(x + 3, y + 1)].fg, Color::Gray);

                // A row that is not selected has no band and a dim date.
                let (x, y) = place_of(&buffer, " ○ v3");
                assert_eq!(buffer[(x + 3, y)].bg, Color::Reset);
                assert_eq!(buffer[(x + 3, y + 1)].fg, Color::DarkGray);
            }
        }

        #[test]
        fn a_long_row_of_the_version_list_ends_with_an_ellipsis() {
            let mut app = history_app();
            let history = app.history.as_mut().unwrap();
            history.all[0].user = Some("priya.nair@example.com, using the role Admin".into());
            history.apply_filter();
            let text = screen_of(&mut app, 100, 30);
            assert!(
                text.contains("│ 04 Dec 2026 10:00 · priya.nair@e…│"),
                "{text}"
            );
        }

        #[test]
        fn the_history_view_keeps_its_titles_whole_on_a_narrow_screen() {
            let mut app = history_app();
            app.history.as_mut().unwrap().select(1);
            let text = screen_of(&mut app, 80, 24);
            // No legend runs into the title of the chart.
            assert!(text.contains("╭ Changes per version ──"), "{text}");
            assert!(!text.contains("removed"), "{text}");
            // The counts stay whole beside the title of the changes.
            // The label is short there, and the versions are whole.
            assert!(text.contains("╭ Changes: v2 → v3 ─"), "{text}");
            assert!(text.contains("─ +1 -1 ╮"), "{text}");
            let text = screen_of(&mut app, 100, 30);
            assert!(
                text.contains("╭ Changes in this version: v2 → v3 ─"),
                "{text}"
            );
            // With room, the legend is there.
            let text = screen_of(&mut app, 130, 34);
            assert!(text.contains("██ added  ██ removed ╮"), "{text}");

            // A title that is too long is cut, and the counts stay.
            app.history.as_mut().unwrap().title = "v2 → v3 and a note that is too long".into();
            let text = screen_of(&mut app, 80, 24);
            assert!(
                text.contains("… ─ +1 -1 ╮") || text.contains("… +1 -1 ╮"),
                "{text}"
            );
        }

        #[test]
        fn a_long_line_of_the_changes_goes_on_clear_of_the_signs() {
            let mut app = parameters();
            app.history = Some(crate::app::history::History::new(
                Service::ParameterStore,
                "/dev/shop/env",
                vec![
                    crate::app::history::HistoryEntry {
                        id: "2".into(),
                        label: "v2".into(),
                        date: String::new(),
                        user: None,
                        tags: vec![],
                        is_current: true,
                        details: vec![],
                        value: Ok("PREVIEW_URL=https://preview.dev.example.com/shop".into()),
                    },
                    crate::app::history::HistoryEntry {
                        id: "1".into(),
                        label: "v1".into(),
                        date: String::new(),
                        user: None,
                        tags: vec![],
                        is_current: false,
                        details: vec![],
                        value: Ok("PREVIEW_URL=https://old.dev.example.com/shop".into()),
                    },
                ],
            ));
            let text = screen_of(&mut app, 80, 24);
            for row in [
                "│ - PREVIEW_URL=https://  ",
                "│   old.dev.example.com/shop  ",
                "│ + PREVIEW_URL=https://  ",
                "│   preview.dev.example.com/shop  ",
            ] {
                assert!(text.contains(row), "{row}\n{text}");
            }
        }

        #[test]
        fn a_secret_scheduled_for_deletion_has_only_its_name_struck_out() {
            use aws_sdk_secretsmanager::primitives::DateTime;

            let mut app = secrets_app();
            let mut entries = app.secrets.entries.clone();
            entries[1].deleted_date = Some(DateTime::from_secs(200));
            app.secrets.set_entries(entries);
            app.secrets.apply_filter("");
            app.secrets.state.select(Some(0));

            for (width, height) in SIZES {
                let buffer = buffer_of(&mut app, width, height);
                let (x, y) = place_of(&buffer, "prod/app/token");
                let end = x + "prod/app/token".len() as u16;
                let list_end = app.areas.list.right() - 1;
                for column in app.areas.list.x..=list_end {
                    let struck = buffer[(column, y)].modifier.contains(Modifier::CROSSED_OUT);
                    assert_eq!(struck, (x..end).contains(&column), "column {column}");
                }
                assert_eq!(buffer[(x, y)].fg, Color::DarkGray);
            }

            // Selected, the row is one highlight: the name has the colour
            // of the rest of the row and keeps its line.
            app.secrets.state.select(Some(1));
            let buffer = buffer_of(&mut app, 100, 30);
            let (x, y) = place_of(&buffer, ">●prod/app/token");
            let x = x + 2;
            let list_end = app.areas.list.right() - 1;
            let empty_part = buffer[(list_end - 1, y)].fg;
            for column in x..list_end {
                let cell = &buffer[(column, y)];
                assert_eq!(cell.fg, empty_part, "column {column}");
                assert!(cell.modifier.contains(Modifier::REVERSED));
            }
            assert!(buffer[(x, y)].modifier.contains(Modifier::CROSSED_OUT));
            assert!(!buffer[(x - 1, y)].modifier.contains(Modifier::CROSSED_OUT));
        }

        #[test]
        fn a_name_too_long_for_the_list_ends_with_an_ellipsis() {
            let mut app = parameters();
            app.parameter_stores
                .items
                .push("/dev/shop/a-very-long-name-of-a-parameter".into());
            app.set_ps_list();
            // By name, the new one is the second row: it is not selected.
            app.list_select(0);
            let text = screen_of(&mut app, 80, 24);
            assert!(text.contains("│  /dev/shop/a-very-lo…│"), "{text}");
            // Without a selection the row has one column more.
            app.parameter_stores.state.select(None);
            let text = screen_of(&mut app, 80, 24);
            assert!(text.contains("│ /dev/shop/a-very-lon…│"), "{text}");
            // A name that fits is whole.
            assert!(text.contains("│ /dev/billing/env     │"), "{text}");

            let mut app = secrets_app();
            let mut entries = app.secrets.entries.clone();
            entries[1].name = "prod/app/a-very-long-name-of-a-secret".into();
            app.secrets.set_entries(entries);
            app.secrets.apply_filter("");
            app.secrets.state.select(Some(0));
            let text = screen_of(&mut app, 80, 24);
            assert!(text.contains("│>●prod/app/a-very-lon…│"), "{text}");
        }

        #[test]
        fn the_value_panel_breaks_a_long_line_after_a_sign_and_not_inside_a_word() {
            let mut app = with_value(
                "SHORT=1\nPREVIEW_URL=https://preview.dev.example.com/shop/checkout?step=2&lang=en\nWORDS=one two three four five six seven eight nine ten eleven twelve",
            );
            let text = screen_of(&mut app, 80, 24);
            assert!(
                text.contains("│ PREVIEW_URL=https://preview.dev.example.com/shop/    │"),
                "{text}"
            );
            assert!(
                text.contains("│ checkout?step=2&lang=en                              │"),
                "{text}"
            );
            assert!(
                text.contains("│ WORDS=one two three four five six seven eight nine   │"),
                "{text}"
            );
            assert!(
                text.contains("│ ten eleven twelve                                    │"),
                "{text}"
            );
            // The rows are counted as they are drawn.
            assert_eq!(app.details_lines, 5);
        }

        #[test]
        fn a_match_in_a_long_line_is_marked_across_the_break() {
            let mut app = with_value(
                "PREVIEW_URL=https://preview.dev.example.com/shop/checkout?step=2&lang=en",
            );
            app.search.1 = UserInput::with_text("shop/checkout");
            app.reset_details_scroll();
            let buffer = buffer_of(&mut app, 80, 24);
            let (x, y) = place_of(&buffer, "shop/    ");
            assert_eq!(buffer[(x, y)].bg, Color::LightGreen);
            let (x, y) = place_of(&buffer, "checkout?step");
            assert_eq!(buffer[(x, y)].bg, Color::LightGreen);
            assert_eq!(buffer[(x + 8, y)].bg, Color::Reset);
        }

        #[test]
        fn the_value_panel_keeps_its_corners_beside_the_scroll_bar() {
            for (width, height) in SIZES {
                // Forty keys: more than a screen of rows.
                let mut app = parameters();
                let buffer = buffer_of(&mut app, width, height);
                let panel = app.areas.details;
                let (right, top, bottom) = (panel.right() - 1, panel.y, panel.bottom() - 1);
                assert_eq!(buffer[(right, top)].symbol(), "╮");
                assert_eq!(buffer[(right, bottom)].symbol(), "╯");
                assert_eq!(buffer[(right, top + 1)].symbol(), "↑");
                assert_eq!(buffer[(right, bottom - 1)].symbol(), "↓");

                // A value that is on screen whole has no bar: the border
                // stays.
                let mut app = with_value("PORT=1");
                let buffer = buffer_of(&mut app, width, height);
                for row in top + 1..bottom {
                    assert_eq!(buffer[(right, row)].symbol(), "│");
                }
            }
        }

        #[test]
        fn the_first_screen_is_a_quick_start_that_fits_every_size() {
            for service in [Service::ParameterStore, Service::SecretsManager] {
                for (width, height) in SIZES {
                    let mut app = parameters();
                    app.service = service;
                    app.parameter_stores.state.select(None);
                    let text = screen_of(&mut app, width, height);
                    let at = format!("at {width}x{height}\n{text}");
                    assert!(text.contains("╭ Quick start ─"), "{at}");
                    assert!(
                        text.contains("Two lists: Parameter Store and Secrets Manager."),
                        "{at}"
                    );
                    assert!(
                        text.contains(&format!("This is {}.", service.label())),
                        "{at}"
                    );
                    for key in [
                        "j k ↓ ↑: move in the list",
                        "/: filter the list",
                        "e Enter: edit the selected",
                        "H: history: who changed what, and when",
                        "?: help: every key",
                    ] {
                        assert!(text.contains(key), "{key} {at}");
                    }
                    // The last line of the text is on screen too.
                    assert!(
                        text.contains("https://github.com/sandeshgrangdan/ssm-tui/issues  "),
                        "{at}"
                    );
                    // Nothing of the README: no Markdown, no picture.
                    for sign in ["# ", "![", "](", "```", "</Welcome>"] {
                        assert!(!text.contains(sign), "{sign} {at}");
                    }
                    // The name in large letters only where it has room.
                    assert_eq!(text.contains("/____/____/"), height >= 30, "{at}");
                }
            }
        }

        #[test]
        fn the_scroll_bar_is_at_the_bottom_when_the_last_rows_are_on_screen() {
            let mut app = parameters();
            let _ = buffer_of(&mut app, 80, 24);
            // The last screen of rows.
            app.scroll_details_to(usize::MAX);
            let buffer = buffer_of(&mut app, 80, 24);
            let panel = app.areas.details;
            let (right, top, bottom) = (panel.right() - 1, panel.y, panel.bottom() - 1);
            assert_eq!(buffer[(right, bottom - 2)].symbol(), "█");
            assert_eq!(buffer[(right, top + 2)].symbol(), "║");
            assert!(rows_of(&buffer).join("\n").contains("KEY_39=value-39"));

            app.scroll_details_to(0);
            let buffer = buffer_of(&mut app, 80, 24);
            assert_eq!(buffer[(right, top + 2)].symbol(), "█");
            assert_eq!(buffer[(right, bottom - 2)].symbol(), "║");
        }

        #[test]
        fn the_selected_row_of_the_copy_menu_and_of_the_data_types_has_one_band() {
            // The copy menu: the label keeps its yellow on the band.
            let mut app = parameters();
            app.open_copy_menu();
            let buffer = buffer_of(&mut app, 100, 30);
            let (x, y) = place_of(&buffer, "> Name ");
            let end = x + 60;
            for column in x..end {
                let cell = &buffer[(column, y)];
                assert_eq!(cell.bg, SELECTED_BAND, "column {column}");
                assert!(!cell.modifier.contains(Modifier::REVERSED));
            }
            assert_eq!(buffer[(x + 2, y)].fg, Color::LightYellow);
            assert_eq!(buffer[(x + 2, y + 1)].bg, Color::Reset);

            // The list of data types: name, text and note on one band.
            let mut app = parameters();
            app.add_ps.0 = true;
            app.data_type_picker = Some(1);
            let buffer = buffer_of(&mut app, 100, 30);
            let (x, y) = place_of(&buffer, ">json ");
            let (note, _) = place_of(&buffer, "needs the Advanced tier");
            for column in x..note + 23 {
                let cell = &buffer[(column, y)];
                assert_eq!(cell.bg, SELECTED_BAND, "column {column}");
                assert!(!cell.modifier.contains(Modifier::REVERSED));
            }
            assert_eq!(buffer[(x + 1, y)].fg, Color::LightGreen);
            assert_eq!(buffer[(note, y)].fg, Color::Yellow);
        }

        #[test]
        fn a_box_as_wide_as_a_narrow_screen_has_air_and_not_pieces_of_the_list_beside_it() {
            // The add form, the copy menu and the review of a save are 76
            // columns on a screen of 80: two columns of the page are left
            // on each side.
            let mut form = parameters();
            form.add_ps.0 = true;
            let mut menu = parameters();
            menu.open_copy_menu();
            for (app, corner) in [(&mut form, "╭ + Name "), (&mut menu, "╭ Copy from ")] {
                let buffer = buffer_of(app, 80, 24);
                let (x, top) = place_of(&buffer, corner);
                assert_eq!(x, 2);
                let rows = rows_of(&buffer);
                let bottom = rows.iter().rposition(|row| row.contains('╯')).unwrap();
                let list_bottom = rows.len() - 1;
                for row in rows
                    .iter()
                    .take(bottom.min(list_bottom - 1) + 1)
                    .skip(top as usize)
                {
                    let cells: Vec<char> = row.chars().collect();
                    // The column beside the box is empty on both sides:
                    // no mark of the selected row, no piece of a border.
                    assert_eq!(cells[1], ' ', "{row}");
                    assert_eq!(cells[78], ' ', "{row}");
                }
            }
        }

        #[test]
        fn the_filter_box_shows_the_typed_text_at_every_size() {
            for (width, height) in SIZES {
                let mut app = parameters();
                app.search.0 = true;
                app.search.1 = UserInput::with_text("shop");
                app.rebuild_list();
                let text = screen_of(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                let rows: Vec<&str> = text.lines().collect();
                // Three rows under the header: a border, the text, a border.
                assert!(rows[9].starts_with('╭') && rows[9].ends_with('╮'), "{at}");
                assert!(rows[10].contains("> shop"), "{at}");
                assert!(rows[11].starts_with('╰') && rows[11].ends_with('╯'), "{at}");
                // The panels start under it and end on the last row.
                assert!(rows[12].starts_with("╭ PS (shop) - [3] "), "{at}");
                assert!(rows[height as usize - 1].starts_with('╰'), "{at}");
            }
        }

        #[test]
        fn the_quick_start_fits_with_the_filter_box_open_and_in_read_only_mode() {
            let mut app = parameters();
            app.service = Service::SecretsManager;
            app.search.0 = true;
            let text = screen_of(&mut app, 80, 24);
            assert!(text.contains("Two lists: Parameter Store"), "{text}");
            assert!(
                text.contains("Problems: github.com/sandeshgrangdan/ssm-tui/issues"),
                "{text}"
            );

            let mut app = parameters();
            app.parameter_stores.state.select(None);
            app.session.read_only = true;
            let text = screen_of(&mut app, 80, 24);
            assert!(
                text.contains("Read-only mode: nothing can be changed."),
                "{text}"
            );
            assert!(!text.contains("e Enter: edit"), "{text}");
        }
    }
}
