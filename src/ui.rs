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
        .constraints(if app.search.0 {
            vec![Constraint::Length(3), Constraint::Min(20)]
        } else {
            vec![Constraint::Min(20)]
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

    if app.add_ps.0 || app.add_ps_desc.0 {
        ui_block::add_ps::render(app, f);
    }

    if app.delete_ps.0 {
        ui_block::delete_ps::render(app, f);
    }

    if app.secrets.form.is_some() {
        ui_block::sm_form::render(app, f);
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

    if app.show_help {
        ui_block::help::render(app, f);
    }

    // The copy view takes the whole screen.
    if app.copy_view {
        ui_block::copy_view::render(app, f);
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
            no_mouse: false,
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
            no_mouse: false,
        });
        let text = screen(&mut app);
        assert!(text.contains(" PS (All) - [0] "));
        assert!(text.contains("<Tab> Switch to Secrets Manager"));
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
        assert!(screen(&mut app).contains("<y> Copy  <z> Copy view  <m> Mouse: on"));
        app.mouse_enabled = false;
        assert!(screen(&mut app).contains("<y> Copy  <z> Copy view  <m> Mouse: off"));
    }

    #[test]
    fn history_view_lists_versions_and_shows_the_changes() {
        use crate::app::history::{History, HistoryEntry};

        let entry = |label: &str, value: &str, is_current: bool| HistoryEntry {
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
        assert!(screen(&mut app).contains("<H> History  <D> Duplicate"));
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
                    label: "v2".into(),
                    date: String::new(),
                    user: None,
                    tags: vec![],
                    is_current: true,
                    details: vec![],
                    value: Ok("HOST=a\nPORT=2".into()),
                },
                HistoryEntry {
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
        assert!(text.contains("Press v to show it"));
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
        assert!(text.contains("Data type: **text"));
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
        assert!(text.contains("Data type: **json"));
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
    fn background_loading_shows_top_right_and_below_a_message() {
        let mut app = secrets_app();
        app.loading
            .push(crate::app::Loading::pending(Service::ParameterStore));
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        let row = rows
            .iter()
            .position(|row| row.contains("Loading parameters…"))
            .unwrap();
        // In the top rows, on the right half.
        assert_eq!(row, 3);
        assert!(rows[1].contains("Working"));
        assert!(rows[row].find("Loading").unwrap() > 60);
        assert!(rows[5].contains("you can keep using the keys"));

        // With a message showing, the loading box sits under it.
        app.set_info("Saved.");
        let text = screen(&mut app);
        let rows: Vec<&str> = text.lines().collect();
        assert!(rows[1].contains("✓ Done"));
        assert!(rows[3].contains("Saved."));
        assert!(rows[6].contains("Working"));
        assert!(rows[8].contains("Loading parameters…"));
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
        assert!(text.contains("dev → qa → uat → prod"));
        assert!(text.contains("Enter: duplicate"));
        assert!(text.contains("<D> Duplicate"));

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
        assert!(text.contains("restore a secret scheduled for deletion"));
    }

    #[test]
    fn help_popup_follows_the_service() {
        let mut app = secrets_app();
        app.show_help = true;
        let text = screen(&mut app);
        assert!(text.contains("+ Help - Secrets Manager"));
        assert!(text.contains("j/k or wheel: scroll"));
        // Wide screen: general keys and service keys side by side.
        let row = text.lines().find(|l| l.contains("[ General ]")).unwrap();
        assert!(row.contains("[ Secrets Manager ]"));

        // Scrolling moves the page and stops at its end.
        app.help_scroll = 500;
        let text = screen(&mut app);
        assert_eq!(app.help_scroll, app.help_max_scroll);
        assert!(text.contains("restore a secret scheduled for deletion"));
    }
}
