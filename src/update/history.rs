//! Key handling for the version history view.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;

pub fn keys(app: &mut App, key_event: KeyEvent) {
    let ctrl = key_event.modifiers.contains(KeyModifiers::CONTROL);
    let Some(history) = app.history.as_mut() else {
        return;
    };

    match key_event.code {
        KeyCode::Char('c') | KeyCode::Char('C') if ctrl => app.quit(),
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('H') => app.history = None,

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
        KeyCode::Char('c') => app.copy_history_report(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        history::{History, HistoryEntry, HistoryView},
        Args, Service,
    };

    fn app() -> App {
        let entry = |label: &str, value: &str, is_current: bool| HistoryEntry {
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
}
