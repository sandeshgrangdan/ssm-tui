//! Key handling for the version history view.

use crossterm::event::{KeyCode, KeyEvent};

use super::edit_input;
use crate::app::App;

/// The keys of the field that filters the versions. Every letter is text
/// there, so no letter is a shortcut while it is open.
fn filter_keys(app: &mut App, key_event: KeyEvent) {
    let Some(history) = app.history.as_mut() else {
        return;
    };
    match key_event.code {
        // The filter stays on. Esc in the view takes it off.
        KeyCode::Enter => history.filter_open = false,
        KeyCode::Esc => {
            history.clear_filter();
        }
        KeyCode::Down => history.next(),
        KeyCode::Up => history.previous(),
        _ => {
            if edit_input(&mut history.filter, key_event) {
                history.apply_filter();
            }
        }
    }
}

/// The keys of the history view. Ctrl-c never gets here: `super::update`
/// quits on it first, for every view.
pub fn keys(app: &mut App, key_event: KeyEvent) {
    let Some(history) = app.history.as_mut() else {
        return;
    };
    if history.filter_open {
        return filter_keys(app, key_event);
    }

    match key_event.code {
        // With a filter on, Esc takes the filter off first.
        KeyCode::Esc if history.clear_filter() => {}
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('H') => app.history = None,
        KeyCode::Char('/') => history.open_filter(),
        // The help opens on top. Closing it comes back to this view.
        KeyCode::Char('?') => app.show_help = true,

        KeyCode::Down | KeyCode::Char('j') if history.focus_content => history.scroll_by(1),
        KeyCode::Up | KeyCode::Char('k') if history.focus_content => history.scroll_by(-1),
        KeyCode::Down | KeyCode::Char('j') => history.next(),
        KeyCode::Up | KeyCode::Char('k') => history.previous(),
        KeyCode::PageDown | KeyCode::Char(' ') => history.scroll_by(10),
        KeyCode::PageUp => history.scroll_by(-10),

        KeyCode::Right | KeyCode::Char('l') => history.focus_content = true,
        KeyCode::Left | KeyCode::Char('h') => history.focus_content = false,
        KeyCode::Tab => history.focus_content = !history.focus_content,

        KeyCode::Char('d') | KeyCode::Char('D') => history.cycle_view(),
        KeyCode::Char('g') | KeyCode::Char('G') => history.show_chart = !history.show_chart,
        KeyCode::Char('i') | KeyCode::Char('I') => history.show_details = !history.show_details,
        KeyCode::Char('y') | KeyCode::Char('Y') => app.copy_history_value(),
        KeyCode::Char('c') | KeyCode::Char('C') => app.copy_history_report(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        clipboard::COPIED,
        history::{History, HistoryEntry, HistoryView},
        Args, Service,
    };
    use crossterm::event::KeyModifiers;

    fn app() -> App {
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
        let mut app = App::new(Args::default());
        app.history = Some(History::new(
            Service::ParameterStore,
            "/app",
            vec![
                entry("v3", "A=1\nB=3\nC=3\nD=3", true),
                entry("v2", "A=1\nB=2", false),
                entry("v1", "A=1", false),
            ],
        ));
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        keys(app, KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn j_and_k_move_between_versions() {
        let mut app = app();
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.history.as_ref().unwrap().title, "v1 → v2");
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.history.as_ref().unwrap().title, "v2 → v3");
    }

    #[test]
    fn l_moves_to_the_content_where_j_scrolls() {
        let mut app = app();
        press(&mut app, KeyCode::Char('l'));
        press(&mut app, KeyCode::Char('j'));
        let history = app.history.as_ref().unwrap();
        assert_eq!((history.scroll, history.state.selected()), (1, Some(0)));

        press(&mut app, KeyCode::Char('h'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.history.as_ref().unwrap().state.selected(), Some(1));
    }

    #[test]
    fn d_changes_the_view_and_page_keys_scroll() {
        let mut app = app();
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.history.as_ref().unwrap().scroll, 4);
        press(&mut app, KeyCode::Char('d'));
        let history = app.history.as_ref().unwrap();
        assert_eq!(
            (history.view, history.scroll),
            (HistoryView::DiffCurrent, 0)
        );
    }

    #[test]
    fn g_shows_or_hides_the_chart() {
        let mut app = app();
        press(&mut app, KeyCode::Char('g'));
        assert!(!app.history.as_ref().unwrap().show_chart);
        press(&mut app, KeyCode::Char('g'));
        assert!(app.history.as_ref().unwrap().show_chart);
    }

    #[test]
    fn i_shows_or_hides_the_details() {
        let mut app = app();
        assert!(app.history.as_ref().unwrap().show_details);
        press(&mut app, KeyCode::Char('i'));
        assert!(!app.history.as_ref().unwrap().show_details);
    }

    #[test]
    fn esc_closes_the_view() {
        let mut app = app();
        press(&mut app, KeyCode::Esc);
        assert!(app.history.is_none());
    }

    #[test]
    fn c_copies_the_report_in_lower_and_upper_case() {
        for key in ['c', 'C'] {
            let mut app = app();
            COPIED.with(|copied| copied.borrow_mut().clear());
            press(&mut app, KeyCode::Char(key));

            let report = app.history.as_ref().unwrap().report();
            assert!(report.contains("Changes in this version: v2 → v3"));
            COPIED.with(|copied| assert_eq!(*copied.borrow(), [report]));
            assert_eq!(
                app.status.as_ref().unwrap().text,
                "Copied the details and changes of v3 to the clipboard."
            );
        }
    }

    #[test]
    fn the_other_letters_work_in_upper_case_too() {
        let mut app = app();
        press(&mut app, KeyCode::Char('D'));
        press(&mut app, KeyCode::Char('G'));
        press(&mut app, KeyCode::Char('I'));
        let history = app.history.as_ref().unwrap();
        assert_eq!(history.view, HistoryView::DiffCurrent);
        assert!(!history.show_chart);
        assert!(!history.show_details);

        COPIED.with(|copied| copied.borrow_mut().clear());
        press(&mut app, KeyCode::Char('Y'));
        COPIED.with(|copied| assert_eq!(*copied.borrow(), ["A=1\nB=3\nC=3\nD=3"]));
    }

    #[test]
    fn a_question_mark_opens_the_help_and_leaves_the_view_open() {
        let mut app = app();
        press(&mut app, KeyCode::Char('?'));
        assert!(app.show_help);
        assert!(app.history.is_some());
    }

    mod restore {
        use crate::app::{
            compare::fake::{two_accounts, FakeAccount},
            history::{History, HistoryEntry},
            App, Args, Service,
        };
        use crate::tui::Tui;
        use crate::update::update;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        fn app() -> (App, FakeAccount) {
            let entry = |label: &str, value: &str, is_current: bool| HistoryEntry {
                id: label.trim_start_matches('v').to_string(),
                label: label.to_string(),
                date: String::new(),
                user: None,
                tags: vec![],
                is_current,
                details: vec![],
                value: Ok(value.to_string()),
            };
            let here = FakeAccount::new("123456789012").with("/app", "A=2");
            here.takes_writes_for("/app");
            let mut app = App::new(Args::default());
            two_accounts(&mut app, &here, &FakeAccount::new("210987654321"));
            app.history = Some(History::new(
                Service::ParameterStore,
                "/app",
                vec![entry("v2", "A=2", true), entry("v1", "A=1", false)],
            ));
            (app, here)
        }

        async fn send(app: &mut App, codes: &[KeyCode]) {
            let mut tui = Tui::headless();
            for code in codes {
                update(app, KeyEvent::new(*code, KeyModifiers::NONE), &mut tui).await;
            }
        }

        fn message(app: &App) -> Option<&str> {
            app.status.as_ref().map(|status| status.text.as_str())
        }

        #[tokio::test]
        async fn capital_r_restores_the_selected_version_after_a_review() {
            let (mut app, here) = app();
            // A small r is not the key.
            send(&mut app, &[KeyCode::Char('j'), KeyCode::Char('r')]).await;
            assert!(app.review.is_none() && message(&app).is_none());

            send(&mut app, &[KeyCode::Char('R')]).await;
            let review = app.review.as_ref().unwrap();
            assert_eq!(review.input.label, "Restore version 1");
            assert_eq!(here.writer().writes(), 0);
            // The history view stays open under the box, and the keys go
            // to the box.
            send(&mut app, &[KeyCode::Char('j'), KeyCode::Char('d')]).await;
            assert_eq!(app.history.as_ref().unwrap().state.selected(), Some(1));

            send(&mut app, &[KeyCode::Enter]).await;
            assert!(app.review.is_none(), "{:?}", message(&app));
            assert_eq!(here.writer().item().unwrap().text, "A=1");
            assert!(app.history.is_some());
        }

        #[tokio::test]
        async fn capital_r_on_the_current_version_says_so() {
            let (mut app, here) = app();
            send(&mut app, &[KeyCode::Char('R')]).await;
            assert!(app.review.is_none());
            assert_eq!(message(&app), Some("This is the current version."));
            assert!(here.calls().is_empty());
        }

        #[tokio::test]
        async fn capital_r_is_refused_in_read_only_mode() {
            let (mut app, here) = app();
            app.session.read_only = true;
            send(&mut app, &[KeyCode::Char('j'), KeyCode::Char('R')]).await;
            assert!(app.review.is_none());
            assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
            assert!(here.calls().is_empty());
        }
    }
}
