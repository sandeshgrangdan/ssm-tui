// ANCHOR: all

// ANCHOR: tui_imports
use std::{
    io::{self, Write},
    panic,
};

use color_eyre::Result;
use crossterm::{
    event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture},
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};

use ratatui::DefaultTerminal;

pub type CrosstermTerminal = ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stderr>>;

use crate::{app::App, ui};
// ANCHOR_END: tui_imports

/// Asks the terminal to hand over pasted text in one piece, or to stop.
///
/// With this on (bracketed paste) a paste arrives as one event that holds
/// the text. Without it the terminal sends the text as key presses, and each
/// letter would run as a command.
fn write_paste_mode(out: &mut impl Write, on: bool) -> io::Result<()> {
    // The terminal library reports pasted text on Unix only. On Windows a
    // paste arrives as key presses with or without this mode, so the
    // terminal is left as it is there.
    if cfg!(windows) {
        return Ok(());
    }
    if on {
        crossterm::execute!(out, EnableBracketedPaste)
    } else {
        crossterm::execute!(out, DisableBracketedPaste)
    }
}

/// Gives the mouse and pasted text back to the terminal.
fn write_release(out: &mut impl Write) {
    // One at a time: a terminal that refuses one still gets the other.
    let _ = crossterm::execute!(out, DisableMouseCapture);
    let _ = write_paste_mode(out, false);
}

/// Gives the mouse and pasted text back to the terminal: before the editor
/// starts, at exit and on a crash.
pub fn release_input() {
    write_release(&mut io::stdout());
}

// ANCHOR: tui
/// Representation of a terminal user interface.
///
/// It is responsible for setting up the terminal,
/// initializing the interface and handling the draw events.
pub struct Tui {
    /// Interface to the Terminal. Only tests have none: see `headless`.
    terminal: Option<DefaultTerminal>,
    /// Is the TUI listening to the mouse?
    mouse: bool,
}
// ANCHOR_END: tui

// ANCHOR: tui_enter
impl Tui {
    /// Constructs a new instance of [`Tui`].
    pub fn new(terminal: DefaultTerminal) -> Self {
        Self {
            terminal: Some(terminal),
            mouse: false,
        }
    }

    /// A `Tui` without a terminal, to test the key handling: nothing is
    /// drawn and nothing is sent to a terminal.
    ///
    /// The editor is still a real program. A test must not send a key that
    /// starts it: Ctrl-e in the secret form, or Enter in the add form with a
    /// data type that asks for a value.
    #[cfg(test)]
    pub fn headless() -> Self {
        Self {
            terminal: None,
            mouse: false,
        }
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

        if let Some(terminal) = self.terminal.as_mut() {
            terminal.hide_cursor()?;
            terminal.clear()?;
        }
        Ok(())
    }

    // ANCHOR_END: tui_enter

    // ANCHOR: tui_draw
    /// [`Draw`] the terminal interface by [`rendering`] the widgets.
    ///
    /// [`Draw`]: tui::Terminal::draw
    /// [`rendering`]: crate::ui:render
    pub fn draw(&mut self, app: &mut App) -> Result<()> {
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.draw(|frame| ui::render(app, frame))?;
        }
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

    /// Throws away what was typed while the key loop waited for AWS: the
    /// keys, the clicks and pasted text that the terminal kept meanwhile.
    /// Returns true when Ctrl-c was among them, so that it still counts.
    pub fn forget_waiting_keys(&mut self) -> bool {
        use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

        // Without a terminal (a test) there is nothing to read.
        if self.terminal.is_none() {
            return false;
        }
        let mut ctrl_c = false;
        while event::poll(std::time::Duration::ZERO).unwrap_or(false) {
            match event::read() {
                Ok(Event::Key(key)) => {
                    ctrl_c |= key.kind == KeyEventKind::Press
                        && key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'));
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        ctrl_c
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
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.show_cursor()?;
        }
        Ok(())
    }

    /// Turns mouse listening on or off.
    ///
    /// On: the TUI gets the wheel and clicks. Off: the terminal keeps the
    /// mouse, so dragging selects text to copy. The wheel then still scrolls
    /// in most terminals, because they send it as arrow keys ("alternate
    /// scroll", asked for here).
    pub fn set_mouse(&mut self, on: bool) {
        self.mouse = on;
        if self.terminal.is_none() {
            return;
        }

        let mut stdout = io::stdout();
        if on {
            let _ = crossterm::execute!(stdout, EnableMouseCapture);
        } else {
            let _ = crossterm::execute!(stdout, DisableMouseCapture);
            let _ = stdout.write_all(b"\x1b[?1007h");
            let _ = stdout.flush();
        }
    }

    /// Asks the terminal to hand over pasted text in one piece: at the
    /// start, and again after the editor, which may have changed it.
    pub fn listen_for_paste(&self) {
        if self.terminal.is_some() {
            let _ = write_paste_mode(&mut io::stdout(), true);
        }
    }

    pub fn init_vim(&mut self) -> Result<()> {
        if self.terminal.is_none() {
            return Ok(());
        }

        // The editor gets the mouse and pasted text itself while it is open.
        release_input();
        ratatui::restore();

        Ok(())
    }

    pub fn exit_vim(&mut self) -> Result<()> {
        if self.terminal.is_none() {
            return Ok(());
        }

        self.terminal = Some(ratatui::init());
        self.listen_for_paste();
        self.set_mouse(self.mouse);

        Ok(())
    }
    // ANCHOR_END: tui_exit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Args;

    // The terminal library writes these codes on Unix. On Windows it calls
    // the console instead, and pasted text is not asked for at all.
    #[cfg(unix)]
    #[test]
    fn pasted_text_is_asked_for_in_one_piece_and_given_back() {
        let mut sent = vec![];
        write_paste_mode(&mut sent, true).unwrap();
        assert_eq!(sent, b"\x1b[?2004h");

        let mut sent = vec![];
        write_paste_mode(&mut sent, false).unwrap();
        assert_eq!(sent, b"\x1b[?2004l");
    }

    #[cfg(unix)]
    #[test]
    fn releasing_gives_back_the_mouse_and_pasted_text() {
        let mut sent = vec![];
        write_release(&mut sent);
        let sent = String::from_utf8(sent).unwrap();
        assert!(sent.contains("\x1b[?1000l"));
        assert!(sent.ends_with("\x1b[?2004l"));
    }

    #[test]
    fn a_tui_without_a_terminal_draws_and_sends_nothing() {
        let mut app = App::new(Args::default());
        let mut tui = Tui::headless();

        tui.draw(&mut app).unwrap();
        tui.draw_busy(&mut app, "Saving");
        assert!(app.busy.is_none());

        tui.set_mouse(true);
        assert!(tui.mouse);

        // Around the editor nothing is sent either, and no terminal is made.
        tui.init_vim().unwrap();
        tui.exit_vim().unwrap();
        assert!(tui.terminal.is_none());
    }
}

// ANCHOR_END: all
