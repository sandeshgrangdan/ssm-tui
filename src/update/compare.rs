//! Keys of the compare box and of the compare view.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::edit_input;
use crate::app::{
    compare::{profile_names, Body, Direction, Verdict},
    App, Service,
};
use crate::tui::Tui;

/// `C` in a list: opens the compare box for the selected item.
pub async fn open(app: &mut App) {
    if app.selected_name().is_none() {
        app.set_error("Select an item to compare first.");
        return;
    }
    let profiles = profile_names().await;
    app.open_compare(profiles);
}

/// A key pressed while the screen stood still was aimed at what was on
/// screen then, not at what the answer of AWS has put there since. Ctrl-c
/// among them still counts.
fn forget_keys(app: &mut App, tui: &mut Tui) {
    if tui.forget_waiting_keys() {
        super::quit_or_ask(app);
    }
}

/// The keys of the compare box. The letters belong to the name.
pub async fn box_keys(app: &mut App, key_event: KeyEvent, tui: &mut Tui) {
    let ctrl = key_event.modifiers.contains(KeyModifiers::CONTROL);
    let Some(compare) = app.compare.as_mut() else {
        return;
    };
    match key_event.code {
        KeyCode::Esc => app.compare = None,
        KeyCode::Enter => {
            // The busy frame is drawn only when AWS will be asked.
            let asks = !matches!(app.compare_verdict(), Some(Verdict::Refused(_)));
            if asks {
                tui.draw_busy(app, "Reading both values");
            }
            app.confirm_compare().await;
            if asks {
                forget_keys(app, tui);
            }
        }
        KeyCode::Tab => {
            if !compare.cycle_environment() {
                app.set_error(
                    "This name has no dev, qa, uat or prod part to change. Type the name.",
                );
            }
        }
        KeyCode::Char('p') | KeyCode::Char('P') if ctrl => {
            if !compare.next_account() {
                app.set_error(
                    "No other AWS profile was found in the AWS config and credentials files.",
                );
            }
        }
        _ => {
            if edit_input(&mut compare.input, key_event) {
                compare.touched();
            }
        }
    }
}

/// The keys of the compare view. It takes every key, so that nothing under
/// it can act.
pub async fn view_keys(app: &mut App, key_event: KeyEvent, tui: &mut Tui) {
    let Some(comparison) = app.comparison.as_mut() else {
        return;
    };
    // A letter with Ctrl held is not one of the keys of this view.
    if key_event.modifiers.contains(KeyModifiers::CONTROL) {
        return;
    }
    match key_event.code {
        KeyCode::Esc if comparison.detail.is_some() => comparison.detail = None,
        KeyCode::Esc => app.comparison = None,
        // The help opens on top. Closing it comes back to this view.
        KeyCode::Char('?') => app.show_help = true,
        KeyCode::Down | KeyCode::Char('j') => comparison.move_by(1),
        KeyCode::Up | KeyCode::Char('k') => comparison.move_by(-1),
        KeyCode::PageDown => comparison.page(true),
        KeyCode::PageUp => comparison.page(false),
        KeyCode::Home | KeyCode::Char('g') => comparison.to_start(),
        KeyCode::End | KeyCode::Char('G') => comparison.to_end(),
        KeyCode::Enter => comparison.toggle_detail(),
        KeyCode::Char('s') | KeyCode::Char('S') if comparison.detail.is_none() => {
            comparison.toggle_same()
        }
        KeyCode::Char('v') | KeyCode::Char('V')
            if comparison.service == Service::SecretsManager =>
        {
            comparison.revealed = !comparison.revealed;
        }
        KeyCode::Char('y') | KeyCode::Char('Y') => app.copy_compared_value(),
        // The keys that choose and promote act on the rows, not on the box
        // of one key that lies over them.
        _ if comparison.detail.is_some() => {}
        // In read-only mode there is nothing to tick for: the message is
        // all that happens.
        KeyCode::Char(' ' | 'a' | 'A' | 'p' | 'P' | 'x' | 'X') if app.session.read_only => {
            app.refuse_write();
        }
        KeyCode::Char(' ') => {
            if let Err(reason) = comparison.toggle_tick() {
                app.set_error(reason);
            }
        }
        KeyCode::Char('a') | KeyCode::Char('A') => match comparison.body {
            Body::Lines { .. } => app.set_error(
                "These values have no keys to tick. Press P to promote the whole value.",
            ),
            Body::Keys(_) => {
                if comparison.tick_all() == 0 {
                    app.set_error("There is nothing to tick: no key differs or is only here.");
                }
            }
        },
        KeyCode::Char('n') | KeyCode::Char('N') => comparison.tick_none(),
        // Turns the direction around: the selected item need not be the
        // source.
        KeyCode::Char('x') | KeyCode::Char('X') => {
            let ticks = comparison.turn();
            let (into, _) = comparison.target();
            // The two names can be the same, in two accounts: the sides
            // are named, and the item that is written.
            let mut message = match comparison.direction {
                Direction::ToHere => format!(
                    "Turned around: p and P now promote from there into here (`{}`).",
                    into.name
                ),
                Direction::ToThere => format!(
                    "Turned around: p and P now promote from here into there (`{}`{}).",
                    into.name,
                    into.in_profile()
                ),
            };
            match ticks {
                0 => {}
                1 => message.push_str(" The 1 tick was taken away."),
                ticks => message.push_str(&format!(" The {ticks} ticks were taken away.")),
            }
            app.set_info(message);
        }
        KeyCode::Char(key @ ('p' | 'P')) => {
            let whole = key == 'P';
            if let Some(problem) = app.promotion_problem(whole) {
                app.set_error(problem);
                return;
            }
            // This side is read again first: it may have changed since
            // the view was opened.
            tui.draw_busy(app, "Reading this side again");
            if whole {
                app.promote_whole().await;
            } else {
                app.promote_keys().await;
            }
            forget_keys(app, tui);
        }
        KeyCode::Char('r') | KeyCode::Char('R') if comparison.detail.is_none() => {
            tui.draw_busy(app, "Reading both values");
            app.reread_comparison().await;
            forget_keys(app, tui);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{
        compare::{
            fake::{comparison, two_accounts, FakeAccount},
            Verdict,
        },
        save::Current,
        secrets::SecretEntry,
        App, Args, Service,
    };
    use crate::tui::Tui;
    use crate::update::update;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn letter(c: char) -> KeyEvent {
        press(KeyCode::Char(c))
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    async fn send(app: &mut App, keys: &[KeyEvent]) {
        let mut tui = Tui::headless();
        for key_event in keys {
            update(app, *key_event, &mut tui).await;
        }
    }

    fn message(app: &App) -> Option<&str> {
        app.status.as_ref().map(|status| status.text.as_str())
    }

    const DEV: &str = "A=1\nB=2\nC=3\nONLY_DEV=x";
    const PROD: &str = "A=1\nB=20\nC=30\nONLY_PROD=y";

    /// Parameter Store with `/dev/shop/env` selected and its twin in
    /// production, in one pretend account.
    fn parameters() -> (App, FakeAccount) {
        let here = FakeAccount::new("123456789012")
            .with("/dev/shop/env", DEV)
            .with("/prod/shop/env", PROD);
        let mut app = App::new(Args::default());
        app.parameter_stores.items = ["/dev/shop/env", "/prod/shop/env"]
            .map(String::from)
            .to_vec();
        app.set_ps_list();
        app.list_select(0);
        two_accounts(&mut app, &here, &FakeAccount::new("210987654321"));
        (app, here)
    }

    fn secrets() -> App {
        let here = FakeAccount::new("123456789012")
            .with_secret("dev/shop/db", "{\"user\":\"a\",\"password\":\"one\"}")
            .with_secret("qa/shop/db", "{\"user\":\"a\",\"password\":\"two\"}");
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.secrets.set_entries(
            ["dev/shop/db", "qa/shop/db"]
                .map(|name| SecretEntry {
                    name: name.to_string(),
                    ..SecretEntry::default()
                })
                .to_vec(),
        );
        app.secrets.apply_filter("");
        app.list_select(0);
        two_accounts(&mut app, &here, &FakeAccount::new("210987654321"));
        app
    }

    #[tokio::test]
    async fn shift_c_opens_the_box_in_both_lists_and_esc_closes_it() {
        let (mut app, _) = parameters();
        send(&mut app, &[letter('C')]).await;
        let compare = app.compare.as_ref().unwrap();
        assert_eq!(
            (compare.source.as_str(), compare.name().as_str()),
            ("/dev/shop/env", "/qa/shop/env")
        );
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(app.compare.is_none());

        let mut app = secrets();
        send(&mut app, &[letter('C')]).await;
        assert_eq!(app.compare.as_ref().unwrap().name(), "qa/shop/db");
        assert_eq!(
            app.compare.as_ref().unwrap().service,
            Service::SecretsManager
        );

        // A small c is not the key, and nothing opens without a selection.
        let (mut app, _) = parameters();
        send(&mut app, &[letter('c')]).await;
        assert!(app.compare.is_none());
        let mut app = App::new(Args::default());
        send(&mut app, &[letter('C')]).await;
        assert!(app.compare.is_none());
        assert_eq!(message(&app), Some("Select an item to compare first."));
    }

    #[tokio::test]
    async fn the_box_also_opens_in_read_only_mode() {
        let (mut app, _) = parameters();
        app.session.read_only = true;
        send(&mut app, &[letter('C')]).await;
        assert!(app.compare.is_some());
        assert_eq!(message(&app), None);
    }

    #[tokio::test]
    async fn every_letter_goes_into_the_name_and_runs_no_command() {
        let (mut app, _) = parameters();
        send(&mut app, &[letter('C')]).await;
        for _ in 0.."/qa/shop/env".len() {
            send(&mut app, &[press(KeyCode::Backspace)]).await;
        }
        for c in "/x?qCaDjsvyr".chars() {
            send(&mut app, &[letter(c)]).await;
        }
        assert_eq!(app.compare.as_ref().unwrap().name(), "/x?qCaDjsvyr");
        assert!(!app.show_help && app.duplicate.is_none() && !app.add_ps.0);
        assert!(app.comparison.is_none());

        // A letter with Ctrl held is not typed.
        send(&mut app, &[ctrl('a'), ctrl('p')]).await;
        assert_eq!(app.compare.as_ref().unwrap().name(), "/x?qCaDjsvyr");
    }

    #[tokio::test]
    async fn tab_changes_the_environment_and_ctrl_p_the_account() {
        let (mut app, _) = parameters();
        send(&mut app, &[letter('C'), press(KeyCode::Tab)]).await;
        assert_eq!(app.compare.as_ref().unwrap().name(), "/uat/shop/env");

        // No other profile is known: Ctrl-p says so.
        send(&mut app, &[ctrl('p')]).await;
        assert_eq!(
            message(&app),
            Some("No other AWS profile was found in the AWS config and credentials files.")
        );
        app.status = None;

        app.compare.as_mut().unwrap().profiles = vec![String::from("demo-prod")];
        send(&mut app, &[ctrl('p')]).await;
        assert_eq!(app.compare.as_ref().unwrap().profile(), Some("demo-prod"));
        assert_eq!(app.compare_verdict(), Some(Verdict::Asking));
        send(&mut app, &[ctrl('P')]).await;
        assert_eq!(app.compare.as_ref().unwrap().profile(), None);

        // A name without an environment part: Tab says what to do.
        app.compare.as_mut().unwrap().input =
            crate::app::input::user_input::UserInput::with_text("/my-app/config");
        send(&mut app, &[press(KeyCode::Tab)]).await;
        assert_eq!(
            message(&app),
            Some("This name has no dev, qa, uat or prod part to change. Type the name.")
        );
    }

    #[tokio::test]
    async fn enter_on_a_name_that_is_refused_asks_nothing_and_says_why() {
        let (mut app, here) = parameters();
        send(&mut app, &[letter('C')]).await;
        while app.compare.as_ref().unwrap().name() != "/dev/shop/env" {
            send(&mut app, &[press(KeyCode::Tab)]).await;
        }
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(
            message(&app),
            Some("That is the same item. Change the name, or the account with Ctrl-p.")
        );
        assert!(here.calls().is_empty());
        assert!(app.compare.is_some() && app.comparison.is_none());
    }

    async fn open_view() -> (App, FakeAccount) {
        let (mut app, here) = parameters();
        send(
            &mut app,
            &[
                letter('C'),
                press(KeyCode::Tab),
                press(KeyCode::Tab),
                press(KeyCode::Enter),
            ],
        )
        .await;
        assert!(app.compare.is_none());
        assert!(app.comparison.is_some(), "{:?}", message(&app));
        (app, here)
    }

    fn selected(app: &App) -> String {
        let comparison = app.comparison.as_ref().unwrap();
        comparison.selected_row().unwrap().key.clone()
    }

    #[tokio::test]
    async fn the_keys_of_the_view_move_through_the_rows() {
        let (mut app, _) = open_view().await;
        assert_eq!(selected(&app), "B");
        send(&mut app, &[letter('j')]).await;
        assert_eq!(selected(&app), "C");
        send(&mut app, &[press(KeyCode::Down)]).await;
        assert_eq!(selected(&app), "ONLY_DEV");
        send(&mut app, &[letter('k'), press(KeyCode::Up)]).await;
        assert_eq!(selected(&app), "B");
        send(&mut app, &[letter('G')]).await;
        assert_eq!(selected(&app), "ONLY_PROD");
        send(&mut app, &[letter('g')]).await;
        assert_eq!(selected(&app), "B");
        send(&mut app, &[press(KeyCode::PageDown)]).await;
        assert_eq!(selected(&app), "ONLY_PROD");
        send(&mut app, &[press(KeyCode::PageUp)]).await;
        assert_eq!(selected(&app), "B");

        // s shows the rows that are the same, after the others.
        send(&mut app, &[letter('s'), letter('G')]).await;
        assert_eq!(selected(&app), "A");
        send(&mut app, &[letter('s')]).await;
        assert_eq!(selected(&app), "ONLY_PROD");
    }

    #[tokio::test]
    async fn enter_shows_both_values_in_full_and_esc_goes_back_one_step() {
        let (mut app, _) = open_view().await;
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(app.comparison.as_ref().unwrap().detail, Some(0));
        // The rows under it stay as they are.
        send(&mut app, &[letter('s'), letter('r')]).await;
        assert!(!app.comparison.as_ref().unwrap().show_same);
        assert_eq!(message(&app), None);

        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(app.comparison.as_ref().unwrap().detail.is_none());
        send(&mut app, &[press(KeyCode::Enter), press(KeyCode::Enter)]).await;
        assert!(app.comparison.as_ref().unwrap().detail.is_none());
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(app.comparison.is_none());
    }

    #[tokio::test]
    async fn the_view_takes_every_key_and_the_help_opens_over_it() {
        let (mut app, _) = open_view().await;
        // None of these is a key of the view, and nothing under it acts.
        for c in "eDHCzm/lhq".chars() {
            send(&mut app, &[letter(c)]).await;
        }
        send(
            &mut app,
            &[press(KeyCode::Tab), ctrl('d'), ctrl('s'), ctrl('r')],
        )
        .await;
        assert!(app.comparison.is_some());
        assert!(app.compare.is_none() && app.duplicate.is_none() && app.history.is_none());
        assert!(!app.add_ps.0 && !app.delete_ps.0 && !app.search.0 && !app.copy_view);
        assert_eq!(app.service, Service::ParameterStore);
        assert_eq!(message(&app), None);

        send(&mut app, &[letter('?')]).await;
        assert!(app.show_help);
        send(&mut app, &[press(KeyCode::Esc)]).await;
        assert!(!app.show_help && app.comparison.is_some());

        send(&mut app, &[ctrl('c')]).await;
        assert!(app.should_quit);
    }

    #[tokio::test]
    async fn y_copies_and_r_reads_both_again() {
        use crate::app::clipboard::COPIED;

        let (mut app, here) = open_view().await;
        send(&mut app, &[letter('y')]).await;
        COPIED.with(|copied| assert_eq!(*copied.borrow(), ["2"]));

        let reads = here.calls().len();
        send(&mut app, &[letter('r')]).await;
        assert_eq!(here.calls().len(), reads + 2);
        assert!(message(&app)
            .unwrap()
            .starts_with("Read both again: 2 different"));
    }

    #[tokio::test]
    async fn v_shows_the_values_of_a_secret_and_does_nothing_for_a_parameter() {
        let mut app = secrets();
        send(&mut app, &[letter('C'), press(KeyCode::Enter)]).await;
        let hidden = |app: &App| app.comparison.as_ref().unwrap().hidden();
        assert!(hidden(&app));
        send(&mut app, &[letter('v')]).await;
        assert!(!hidden(&app));
        send(&mut app, &[letter('V')]).await;
        assert!(hidden(&app));
        // Inside the box of one key too.
        send(&mut app, &[press(KeyCode::Enter), letter('v')]).await;
        assert!(!hidden(&app));

        let (mut app, _) = open_view().await;
        send(&mut app, &[letter('v')]).await;
        assert!(!app.comparison.as_ref().unwrap().revealed);
    }

    #[tokio::test]
    async fn enter_on_a_missing_item_opens_the_create_box_and_read_only_refuses_it() {
        let (mut app, here) = parameters();
        send(&mut app, &[letter('C'), press(KeyCode::Enter)]).await;
        let review = app.review.as_ref().unwrap();
        assert!(review.creates());
        assert!(matches!(review.input.current, Current::Parameter { .. }));
        assert_eq!(review.input.name, "/qa/shop/env");
        assert_eq!(here.writer().writes(), 0);
        // Enter in that box creates it.
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(app.review.is_none());
        assert_eq!(here.writer().item().unwrap().text, DEV);

        let (mut app, here) = parameters();
        app.session.read_only = true;
        send(&mut app, &[letter('C'), press(KeyCode::Enter)]).await;
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
        assert_eq!(here.writer().writes(), 0);
    }

    #[tokio::test]
    async fn a_secret_copy_for_another_account_does_not_go_back_to_the_form_of_this_one() {
        let mut app = secrets();
        app.review = None;
        send(&mut app, &[letter('C')]).await;
        let compare = app.compare.as_mut().unwrap();
        compare.profiles = vec![String::from("demo-prod")];
        compare.next_account();
        // The first Enter finds that it is missing, the second offers it.
        send(&mut app, &[press(KeyCode::Enter), press(KeyCode::Enter)]).await;
        assert!(app.review.is_some(), "{:?}", message(&app));

        send(&mut app, &[ctrl('e')]).await;
        assert!(app.secrets.form.is_none());
        assert!(app.review.is_some());
        assert_eq!(
            message(&app),
            Some("A copy for another account can't be edited here. Create it, then edit it there.")
        );
    }

    #[test]
    fn the_wheel_moves_through_the_rows_of_the_view() {
        use crossterm::event::{MouseEvent, MouseEventKind};

        let mut app = App::new(Args::default());
        app.comparison = Some(comparison(
            Service::ParameterStore,
            "A=1\nB=2\nC=3\nD=4\nE=5",
            "A=0\nB=0\nC=0\nD=0\nE=0",
        ));
        let wheel = |kind| MouseEvent {
            kind,
            column: 10,
            row: 10,
            modifiers: KeyModifiers::NONE,
        };
        crate::update::mouse::update(&mut app, wheel(MouseEventKind::ScrollDown));
        assert_eq!(app.comparison.as_ref().unwrap().selected, 3);
        crate::update::mouse::update(&mut app, wheel(MouseEventKind::ScrollUp));
        assert_eq!(app.comparison.as_ref().unwrap().selected, 0);
    }

    fn ticked(app: &App) -> Vec<String> {
        app.comparison.as_ref().unwrap().ticked_keys()
    }

    #[tokio::test]
    async fn space_a_and_n_tick_and_p_sends_the_ticked_keys_to_the_review() {
        let (mut app, here) = open_view().await;
        here.takes_writes_for("/prod/shop/env");

        send(&mut app, &[letter(' ')]).await;
        assert_eq!(ticked(&app), ["B"]);
        send(&mut app, &[letter('j'), letter(' ')]).await;
        assert_eq!(ticked(&app), ["B", "C"]);
        send(&mut app, &[letter('n')]).await;
        assert!(ticked(&app).is_empty());
        send(&mut app, &[letter('a')]).await;
        assert_eq!(ticked(&app), ["B", "C", "ONLY_DEV"]);
        send(&mut app, &[letter(' ')]).await;
        assert_eq!(ticked(&app), ["B", "ONLY_DEV"]);
        assert_eq!(message(&app), None);

        // A key that only the other side has can't be ticked.
        send(&mut app, &[letter('G'), letter(' ')]).await;
        assert!(message(&app)
            .unwrap()
            .starts_with("Only the other side has ONLY_PROD."));
        assert_eq!(ticked(&app), ["B", "ONLY_DEV"]);
        app.status = None;

        send(&mut app, &[letter('p')]).await;
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.input.label, "Promote 2 keys from /dev/shop/env");
        assert_eq!(
            review.input.new_text,
            "A=1\nB=2\nC=30\nONLY_PROD=y\nONLY_DEV=x"
        );
        assert!(review.needs_name());
        assert_eq!(here.writer().writes(), 0);

        // Production: Enter alone does not save, the typed name does.
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert_eq!(here.writer().writes(), 0);
        app.status = None;
        for c in "/prod/shop/env".chars() {
            send(&mut app, &[letter(c)]).await;
        }
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        assert_eq!(
            here.writer().item().unwrap().text,
            "A=1\nB=2\nC=30\nONLY_PROD=y\nONLY_DEV=x"
        );
        // The view is still open, shows the new state and has no tick.
        assert!(ticked(&app).is_empty());
        assert_eq!(selected(&app), "ONLY_PROD");
        assert_eq!(app.comparison.as_ref().unwrap().counts.same, 3);
    }

    #[tokio::test]
    async fn capital_p_sends_the_whole_value_and_esc_discards_after_the_question() {
        let (mut app, here) = open_view().await;
        here.takes_writes_for("/prod/shop/env");
        send(&mut app, &[letter('P')]).await;
        assert_eq!(app.review.as_ref().unwrap().input.new_text, DEV);

        send(&mut app, &[press(KeyCode::Esc), letter('y')]).await;
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some("Discarded. Nothing was saved."));
        assert_eq!(here.writer().writes(), 0);
        // The view under it is as it was.
        assert!(app.comparison.is_some());
    }

    #[tokio::test]
    async fn x_turns_the_promotion_around_and_says_where_it_goes_now() {
        let (mut app, here) = open_view().await;
        here.takes_writes_for("/dev/shop/env");
        send(&mut app, &[letter(' '), letter('x')]).await;
        assert_eq!(
            message(&app),
            Some("Turned around: p and P now promote from there into here (`/dev/shop/env`). The 1 tick was taken away.")
        );
        assert!(ticked(&app).is_empty());

        // P now writes the value of the other item into the selected one.
        send(&mut app, &[letter('P')]).await;
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.input.name, "/dev/shop/env");
        assert_eq!(review.input.new_text, PROD);
        send(&mut app, &[press(KeyCode::Esc), letter('y')]).await;

        // A second x is the first direction again.
        send(&mut app, &[letter('X')]).await;
        assert_eq!(
            message(&app),
            Some("Turned around: p and P now promote from here into there (`/prod/shop/env`).")
        );

        // Nothing to turn in read-only mode: nothing can be promoted.
        app.session.read_only = true;
        send(&mut app, &[letter('x')]).await;
        assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
        assert_eq!(here.writer().writes(), 0);
    }

    #[tokio::test]
    async fn read_only_mode_refuses_both_promotions_before_a_box_opens() {
        let (mut app, here) = open_view().await;
        app.session.read_only = true;
        for key in ['p', 'P'] {
            app.status = None;
            send(&mut app, &[letter(key)]).await;
            assert!(app.review.is_none());
            assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
        }
        // Nothing is ticked either.
        for key in [' ', 'a'] {
            app.status = None;
            send(&mut app, &[letter(key)]).await;
            assert!(ticked(&app).is_empty());
            assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
        }
        assert!(here.writer().calls().is_empty());
    }

    #[tokio::test]
    async fn the_box_of_one_key_takes_no_tick_and_starts_no_promotion() {
        let (mut app, _) = open_view().await;
        send(
            &mut app,
            &[
                press(KeyCode::Enter),
                letter(' '),
                letter('a'),
                letter('p'),
                letter('P'),
            ],
        )
        .await;
        assert!(app.comparison.as_ref().unwrap().detail.is_some());
        assert!(ticked(&app).is_empty());
        assert!(app.review.is_none());
        assert_eq!(message(&app), None);
    }

    #[tokio::test]
    async fn a_promoted_secret_is_not_sent_to_the_form_under_the_view() {
        let mut app = secrets();
        send(&mut app, &[letter('C'), press(KeyCode::Enter)]).await;
        send(&mut app, &[letter('a'), letter('p')]).await;
        assert!(app.review.is_some(), "{:?}", message(&app));
        send(&mut app, &[ctrl('e')]).await;
        assert!(app.secrets.form.is_none());
        assert!(app.review.is_some());
        assert_eq!(
            message(&app),
            Some("This text can't be edited from here. Save it, or press Esc, close the view and press e on the secret.")
        );
    }

    #[tokio::test]
    async fn a_paste_into_the_view_ticks_nothing_and_promotes_nothing() {
        let (mut app, _) = open_view().await;
        crate::update::paste::update(&mut app, "a p P");
        assert!(ticked(&app).is_empty());
        assert!(app.review.is_none());
        assert!(message(&app)
            .unwrap()
            .starts_with("The pasted text was ignored."));
    }

    #[tokio::test]
    async fn v_shows_the_hidden_values_in_the_review_and_ctrl_v_where_a_name_is_typed() {
        // qa is not production: letters are not text, and v is the key.
        let mut app = secrets();
        send(&mut app, &[letter('C'), press(KeyCode::Enter)]).await;
        assert!(app.comparison.as_ref().unwrap().hidden());
        send(&mut app, &[letter('a'), letter('p')]).await;
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.input.label, "Promote 1 key from dev/shop/db");
        assert_eq!(review.values_hidden, Some(true));
        send(&mut app, &[letter('v')]).await;
        assert_eq!(app.review.as_ref().unwrap().values_hidden, Some(false));
        send(&mut app, &[letter('V')]).await;
        assert_eq!(app.review.as_ref().unwrap().values_hidden, Some(true));
        // The view under the box did not take the key.
        assert!(app.comparison.as_ref().unwrap().hidden());

        // With a name to type, v belongs to the name and Ctrl-v shows.
        app.review.as_mut().unwrap().input.production = true;
        send(&mut app, &[letter('v')]).await;
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.typed.input, "v");
        assert_eq!(review.values_hidden, Some(true));
        send(&mut app, &[ctrl('v')]).await;
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.typed.input, "v");
        assert_eq!(review.values_hidden, Some(false));

        // A review with nothing to hide: v is not a key there.
        let (mut app, _) = parameters();
        send(
            &mut app,
            &[letter('C'), press(KeyCode::Tab), press(KeyCode::Tab)],
        )
        .await;
        send(&mut app, &[press(KeyCode::Enter), letter('a'), letter('p')]).await;
        send(&mut app, &[letter('v'), ctrl('v')]).await;
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.values_hidden, None);
        assert_eq!(review.typed.input, "v");
    }

    #[tokio::test]
    async fn p_reads_this_side_again_and_stops_when_a_colleague_changed_it() {
        let (mut app, here) = parameters();
        send(
            &mut app,
            &[letter('C'), press(KeyCode::Tab), press(KeyCode::Tab)],
        )
        .await;
        send(&mut app, &[press(KeyCode::Enter), letter('a')]).await;
        assert_eq!(app.comparison.as_ref().unwrap().ticked.len(), 3);

        here.put(
            "/dev/shop/env",
            crate::app::compare::Read::Found(Current::Parameter {
                current: crate::app::save::fake::parameter(
                    "/dev/shop/env",
                    "A=1\nB=2\nC=4\nONLY_DEV=x",
                    2,
                ),
                exists: true,
            }),
        );
        for key in ['p', 'P'] {
            send(&mut app, &[letter(key)]).await;
            assert!(app.review.is_none(), "{key}");
            if key == 'p' {
                let said = message(&app).unwrap();
                assert!(
                    said.starts_with(
                        "`/dev/shop/env` changed since this view read it (version 1 to 2)."
                    ),
                    "{said}"
                );
                // The view is new, and the tick of the changed key is gone.
                let view = app.comparison.as_ref().unwrap();
                assert!(view.left.text().contains("C=4"));
                assert_eq!(view.ticked.len(), 2);
                // Another change before the next key.
                here.put(
                    "/dev/shop/env",
                    crate::app::compare::Read::Found(Current::Parameter {
                        current: crate::app::save::fake::parameter(
                            "/dev/shop/env",
                            "A=1\nB=2\nC=5\nONLY_DEV=x",
                            3,
                        ),
                        exists: true,
                    }),
                );
            }
        }
        assert!(message(&app).unwrap().contains("(version 2 to 3)"));

        // Now the view is what AWS has: both keys open their review.
        send(&mut app, &[letter('P')]).await;
        assert_eq!(
            app.review.as_ref().unwrap().input.label,
            "Replace the whole value with /dev/shop/env"
        );
    }

    #[tokio::test]
    async fn y_after_esc_in_a_conflict_reads_the_view_again() {
        let (mut app, here) = parameters();
        here.takes_writes_for("/prod/shop/env");
        send(
            &mut app,
            &[letter('C'), press(KeyCode::Tab), press(KeyCode::Tab)],
        )
        .await;
        send(&mut app, &[press(KeyCode::Enter), letter('a'), letter('p')]).await;
        here.writer().colleague_saves("A=1\nB=99\nC=30", "leo");
        for c in "/prod/shop/env".chars() {
            send(&mut app, &[letter(c)]).await;
        }
        send(&mut app, &[press(KeyCode::Enter)]).await;
        assert!(app.review.as_ref().unwrap().conflict.is_some());
        send(&mut app, &[press(KeyCode::Esc), letter('y')]).await;
        assert!(app.review.is_none());
        assert!(app
            .comparison
            .as_ref()
            .unwrap()
            .right
            .text()
            .contains("B=99"));
        let said = message(&app).unwrap();
        assert!(
            said.starts_with("Discarded. Nothing was saved. The view was read again:"),
            "{said}"
        );
    }
}
