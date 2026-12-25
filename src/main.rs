// ANCHOR: imports_main
// ANCHOR: declare_mods
/// Application.
pub mod app;
/// Terminal events handler.
pub mod event;
/// Terminal user interface.
pub mod tui;
/// Widget renderer.
pub mod ui;
pub mod update;

/// Application updater.
// ANCHOR_END: declare_mods
use app::App;
use clap::Parser;
use color_eyre::Result;
// use event::{Event, EventHandler};
use crossterm::event as my_event;
use std::time::Duration;
use tui::Tui;
// use tokio::task;
// use tokio::sync::mpsc;
// ANCHOR_END: imports_main

// ANCHOR: main
#[tokio::main]
async fn main() -> Result<()> {
    // Create an application.
    let mut app = App::new(app::Args::parse());
    app.set_ssm_client().await;

    // Initialize the terminal user interface.
    let terminal = ratatui::init();

    // On a crash, give the mouse and pasted text back to the terminal before
    // the usual cleanup runs.
    let panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tui::release_input();
        panic_hook(info);
    }));

    // The first list loads in the background, with a spinner on screen.
    app.load_current_service();
    // So does the question who is signed in, for the header.
    app.start_identity_check();

    // let events = EventHandler::new(10);
    let mut tui = Tui::new(terminal);

    // Mouse wheel and clicks, unless started with --no-mouse.
    tui.set_mouse(app.mouse_enabled);

    // Pasted text comes in one piece, as text. Without this the terminal
    // sends it as key presses, and each letter would run as a command.
    tui.listen_for_paste();

    // Start the main loop.
    while !&app.should_quit {
        app.tick();
        // Cheap when nothing changed: see `App::refresh_lists`.
        app.refresh_lists();
        // Render the user interface.
        tui.draw(&mut app)?;

        // Handle events.

        // Wait only a short time for input, so that the spinner keeps
        // turning and toasts go away without a key press.
        let animating = !app.loading.is_empty()
            || app.status.is_some()
            || app.identity_pending()
            || app.compare_waiting();
        let timeout = Duration::from_millis(if animating { 80 } else { 250 });

        if my_event::poll(timeout).unwrap_or(false) {
            // Keys, the mouse and pasted text each go their own way.
            if let Ok(event) = my_event::read() {
                update::handle_event(&mut app, event, &mut tui).await;
            }
        }
    }

    // Exit the user interface.
    tui::release_input();
    ratatui::restore();
    // tui.exit()?;
    Ok(())
}
// ANCHOR_END: main
