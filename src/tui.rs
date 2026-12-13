// ANCHOR: all

// ANCHOR: tui_imports
use std::{io, panic};

use color_eyre::Result;
use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture},
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};

use ratatui::DefaultTerminal;

pub type CrosstermTerminal = ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stderr>>;

use crate::{app::App, ui};
// ANCHOR_END: tui_imports

// ANCHOR: tui
/// Representation of a terminal user interface.
///
/// It is responsible for setting up the terminal,
/// initializing the interface and handling the draw events.
pub struct Tui {
    /// Interface to the Terminal.
    terminal: DefaultTerminal,
}
// ANCHOR_END: tui

// ANCHOR: tui_enter
impl Tui {
    /// Constructs a new instance of [`Tui`].
    pub fn new(terminal: DefaultTerminal) -> Self {
        Self { terminal }
    }

    /// Initializes the terminal interface.
    ///
    /// It enables the raw mode and sets terminal properties.
    pub fn enter(&mut self) -> Result<()> {
        terminal::enable_raw_mode()?;
        crossterm::execute!(io::stderr(), EnterAlternateScreen, EnableMouseCapture)?;

        // Define a custom panic hook to reset the terminal properties.
        // This way, you won't have your terminal messed up if an unexpected error happens.
        let panic_hook = panic::take_hook();
        panic::set_hook(Box::new(move |panic| {
            Self::reset().expect("failed to reset the terminal");
            panic_hook(panic);
        }));

        self.terminal.hide_cursor()?;
        self.terminal.clear()?;
        Ok(())
    }

    // ANCHOR_END: tui_enter

    // ANCHOR: tui_draw
    /// [`Draw`] the terminal interface by [`rendering`] the widgets.
    ///
    /// [`Draw`]: tui::Terminal::draw
    /// [`rendering`]: crate::ui:render
    pub fn draw(&mut self, app: &mut App) -> Result<()> {
        self.terminal.draw(|frame| ui::render(app, frame))?;
        Ok(())
    }
    // ANCHOR_END: tui_draw

    /// Draws one frame that says what is being done ("Saving..."), right
    /// before a call to AWS that the key loop waits for.
    pub fn draw_busy(&mut self, app: &mut App, label: &str) {
        app.busy = Some(label.to_string());
        let _ = self.draw(app);
        app.busy = None;
    }

    // ANCHOR: tui_exit
    /// Resets the terminal interface.
    ///
    /// This function is also used for the panic hook to revert
    /// the terminal properties if unexpected errors occur.
    fn reset() -> Result<()> {
        terminal::disable_raw_mode()?;
        crossterm::execute!(io::stderr(), LeaveAlternateScreen, DisableMouseCapture)?;
        Ok(())
    }

    /// Exits the terminal interface.
    ///
    /// It disables the raw mode and reverts back the terminal properties.
    pub fn exit(&mut self) -> Result<()> {
        Self::reset()?;
        self.terminal.show_cursor()?;
        Ok(())
    }

    pub fn init_vim(&mut self) -> Result<()> {
        // The editor gets the mouse while it is open.
        let _ = crossterm::execute!(io::stdout(), DisableMouseCapture);
        ratatui::restore();

        Ok(())
    }

    pub fn exit_vim(&mut self) -> Result<()> {
        self.terminal = ratatui::init();
        let _ = crossterm::execute!(io::stdout(), EnableMouseCapture);

        Ok(())
    }
    // ANCHOR_END: tui_exit
}

// ANCHOR_END: all
