//! Keys of the review box and of the conflict box.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::edit_input;
use crate::app::{editor, save::Current, App, Service};
use crate::tui::Tui;

/// Lines that PageUp and PageDown move the changes.
const PAGE: isize = 10;

/// The keys while a save waits for a look. Both boxes take every key, so
/// that nothing under them can act.
pub async fn keys(app: &mut App, key_event: KeyEvent, tui: &mut Tui) {
    let ctrl = key_event.modifiers.contains(KeyModifiers::CONTROL);
    let Some(review) = app.review.as_mut() else {
        return;
    };

    // "Discard your change?": only y throws the text away.
    if review.discard_asked {
        review.discard_asked = false;
        if !ctrl && matches!(key_event.code, KeyCode::Char('y') | KeyCode::Char('Y')) {
            app.discard_and_refresh().await;
        }
        return;
    }

    if ctrl && matches!(key_event.code, KeyCode::Char('e') | KeyCode::Char('E')) {
        edit_again(app, tui);
        return;
    }

    let in_conflict = review.conflict.is_some();
    // With a name to type, the letters belong to the name.
    let letters_scroll = in_conflict || !review.needs_name();

    // v shows values that came hidden from the view. Where v is a letter
    // of the name, Ctrl-v does it.
    if matches!(key_event.code, KeyCode::Char('v') | KeyCode::Char('V'))
        && (ctrl || letters_scroll)
        && review.toggle_values()
    {
        return;
    }

    match key_event.code {
        KeyCode::Esc => review.discard_asked = true,
        KeyCode::Down => review.scroll_by(1),
        KeyCode::Up => review.scroll_by(-1),
        KeyCode::PageDown => review.scroll_by(PAGE),
        KeyCode::PageUp => review.scroll_by(-PAGE),
        KeyCode::Char('j') if letters_scroll && !ctrl => review.scroll_by(1),
        KeyCode::Char('k') if letters_scroll && !ctrl => review.scroll_by(-1),

        KeyCode::Tab if in_conflict => review.next_view(),
        KeyCode::Char('o') | KeyCode::Char('O') if in_conflict && !ctrl => review.overwrite(),
        KeyCode::Char('m') | KeyCode::Char('M') if in_conflict && !ctrl => {
            if let Err(reason) = review.merge() {
                app.set_error(reason);
            }
        }
        // Nothing else acts in the conflict box. Enter least of all: it
        // must never write over the other change.
        _ if in_conflict => {}

        KeyCode::Enter => {
            // The busy frame is drawn only for a save that will be tried.
            let ready = !app.session.read_only
                && review.too_large().is_none()
                && (!review.needs_name() || review.name_matches());
            if ready {
                tui.draw_busy(app, "Checking the version and saving");
            }
            app.confirm_review().await;
            // A key pressed while the screen stood still was aimed at what
            // was on screen then. An Enter among them must not run on the
            // box that the answer of AWS has just put there.
            if ready && tui.forget_waiting_keys() {
                super::quit_or_ask(app);
            }
        }
        _ if review.needs_name() => {
            edit_input(&mut review.typed, key_event);
        }
        _ => {}
    }
}

/// Ctrl-e: back to editing with the text as it is. A parameter opens in
/// the editor again, a secret goes back to its form.
fn edit_again(app: &mut App, tui: &mut Tui) {
    if let Some(problem) = app.edit_again_problem() {
        app.set_error(problem);
        return;
    }
    let Some(review) = app.review.as_mut() else {
        return;
    };
    if review.service() == Service::SecretsManager {
        app.review_to_form();
        return;
    }

    // After a conflict the edit is compared with their version from here on.
    review.edit_from_theirs();
    let text = review.input.new_text.clone();
    let extension = match &review.input.current {
        Current::Parameter { current, .. } => current.extension_for(&text),
        Current::Secret { .. } => "txt",
    };

    let _ = tui.init_vim();
    let edited = editor::edit_text(&text, extension);
    let _ = tui.exit_vim();

    app.review_edited(edited);
}
