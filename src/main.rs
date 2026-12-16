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
use crossterm::event::{self as my_event, DisableMouseCapture, EnableMouseCapture};
use std::time::Duration;
use tui::Tui;
use update::update;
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

    // Mouse wheel and clicks. On a crash, give the mouse back to the terminal
    // before the usual cleanup runs.
    let _ = crossterm::execute!(std::io::stdout(), EnableMouseCapture);
    let panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture);
        panic_hook(info);
    }));

    // The first list loads in the background, with a spinner on screen.
    app.load_current_service();

    // let events = EventHandler::new(10);
    let mut tui = Tui::new(terminal);

    // Start the main loop.
    while !&app.should_quit {
        app.tick();
        app.set_ps_list();
        app.secrets.apply_filter(&app.search.1.input);
        // Render the user interface.
        tui.draw(&mut app)?;

        // Handle events.

        // Wait only a short time for input, so that the spinner keeps
        // turning and toasts go away without a key press.
        let animating = !app.loading.is_empty() || app.status.is_some();
        let timeout = Duration::from_millis(if animating { 80 } else { 250 });

        if my_event::poll(timeout).unwrap_or(false) {
            match my_event::read() {
                Ok(my_event::Event::Key(key_event)) => update(&mut app, key_event, &mut tui).await,
                Ok(my_event::Event::Mouse(mouse_event)) => {
                    update::mouse::update(&mut app, mouse_event)
                }
                _ => {}
            }
        }
    }

    // Exit the user interface.
    let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    // tui.exit()?;
    Ok(())
}
// ANCHOR_END: main
