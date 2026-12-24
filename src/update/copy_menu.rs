//! Key handling for the copy menu.

use crossterm::event::{KeyCode, KeyEvent};

use super::types_text;
use crate::app::App;

/// The keys of the copy menu. Ctrl-c never gets here: `super::update` quits
/// on it first, for every view.
pub fn keys(app: &mut App, key_event: KeyEvent) {
    let Some(menu) = app.copy_menu.as_mut() else {
        return;
    };
    let typing = |c: char| types_text(c, key_event.modifiers, cfg!(windows));
    match key_event.code {
        KeyCode::Esc => app.copy_menu = None,
        KeyCode::Enter => app.copy_from_menu(),
        KeyCode::Down => menu.move_by(1),
        KeyCode::Up => menu.move_by(-1),
        KeyCode::PageDown => menu.move_by(10),
        KeyCode::PageUp => menu.move_by(-10),
        KeyCode::Home => menu.move_by(isize::MIN),
        KeyCode::End => menu.move_by(isize::MAX),
        KeyCode::Backspace => menu.untype(),
        // The help opens on top. Closing it comes back to the menu.
        KeyCode::Char('?') if typing('?') => app.show_help = true,
        // j and k move, as in every list. They are letters of a key only
        // when they lead to one after the letters typed so far. A key that
        // starts with j or k is reached with a capital J or K.
        KeyCode::Char('j') if typing('j') && !menu.leads_to_key('j') => menu.move_by(1),
        KeyCode::Char('k') if typing('k') && !menu.leads_to_key('k') => menu.move_by(-1),
        KeyCode::Char(letter) if typing(letter) && menu.keys() > 0 => menu.type_letter(letter),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        clipboard::COPIED,
        copy_menu::{Choice, CopyMenu},
        Args, Service,
    };
    use crossterm::event::KeyModifiers;

    fn app(value: &str) -> App {
        let mut app = App::new(Args::default());
        app.copy_menu = Some(CopyMenu::new(
            Service::ParameterStore,
            "/dev/shop/env",
            Some("arn:demo".into()),
            Ok(value.to_string()),
        ));
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        keys(app, KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn type_text(app: &mut App, text: &str) {
        for letter in text.chars() {
            press(app, KeyCode::Char(letter));
        }
    }

    fn selected(app: &App) -> String {
        match app.copy_menu.as_ref().and_then(CopyMenu::selected) {
            Some(Choice::Key(pair)) => pair.key.clone(),
            Some(Choice::Value(_)) => String::from("Some(Value)"),
            other => format!("{other:?}"),
        }
    }

    const ENV: &str = "DB_HOST=a\nDB_PORT=1\nJWT=x\nkafka=k\nDJANGO=1";

    #[test]
    fn j_and_k_and_the_arrows_move_and_esc_closes() {
        let mut app = app(ENV);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(selected(&app), "Some(Arn(Some(\"arn:demo\")))");
        press(&mut app, KeyCode::Down);
        assert_eq!(selected(&app), "Some(Value)");
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Up);
        assert_eq!(selected(&app), "Some(Name)");
        press(&mut app, KeyCode::End);
        assert_eq!(selected(&app), "DJANGO");
        press(&mut app, KeyCode::Home);
        assert_eq!(selected(&app), "Some(Name)");
        press(&mut app, KeyCode::PageDown);
        assert_eq!(selected(&app), "DJANGO");
        press(&mut app, KeyCode::PageUp);
        assert_eq!(selected(&app), "Some(Name)");

        press(&mut app, KeyCode::Esc);
        assert!(app.copy_menu.is_none());
        assert!(app.status.is_none());
    }

    #[test]
    fn letters_jump_to_a_key_and_enter_copies_its_value() {
        COPIED.with(|copied| copied.borrow_mut().clear());
        let mut app = app(ENV);
        type_text(&mut app, "db_p");
        assert_eq!(selected(&app), "DB_PORT");
        press(&mut app, KeyCode::Enter);
        assert!(app.copy_menu.is_none());
        COPIED.with(|copied| assert_eq!(*copied.borrow(), ["1"]));
        assert_eq!(
            app.status.as_ref().unwrap().text,
            "Copied the value of the key DB_PORT of `/dev/shop/env` to the clipboard."
        );
    }

    #[test]
    fn j_and_k_are_letters_only_where_they_lead_to_a_key() {
        // After d, a j moves down: no key starts with dj... but one does
        // here, DJANGO, so the j is a letter.
        let mut app = app(ENV);
        type_text(&mut app, "dj");
        assert_eq!(selected(&app), "DJANGO");

        // Without such a key the j moves on from the key that d found.
        let mut app = self::app("DB_HOST=a\nDB_PORT=1\nJWT=x");
        type_text(&mut app, "dj");
        assert_eq!(selected(&app), "DB_PORT");
        assert_eq!(app.copy_menu.as_ref().unwrap().typed, "");
        type_text(&mut app, "k");
        assert_eq!(selected(&app), "DB_HOST");

        // A first j or k always moves. The capital letter is the way to a
        // key that starts with it.
        let mut app = self::app(ENV);
        type_text(&mut app, "j");
        assert_eq!(selected(&app), "Some(Arn(Some(\"arn:demo\")))");
        type_text(&mut app, "J");
        assert_eq!(selected(&app), "JWT");
        press(&mut app, KeyCode::Backspace);
        type_text(&mut app, "K");
        assert_eq!(selected(&app), "kafka");
    }

    #[test]
    fn a_shortcut_is_not_a_letter_and_a_value_without_keys_takes_none() {
        let mut app = app(ENV);
        keys(
            &mut app,
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        );
        let menu = app.copy_menu.as_ref().unwrap();
        assert_eq!((menu.typed.as_str(), menu.miss.as_deref()), ("", None));

        let mut app = self::app("no keys here");
        type_text(&mut app, "d");
        let menu = app.copy_menu.as_ref().unwrap();
        assert_eq!((menu.typed.as_str(), menu.miss.as_deref()), ("", None));
    }

    #[test]
    fn a_question_mark_opens_the_help_and_leaves_the_menu_open() {
        let mut app = app(ENV);
        press(&mut app, KeyCode::Char('?'));
        assert!(app.show_help);
        assert!(app.copy_menu.is_some());
    }
}
