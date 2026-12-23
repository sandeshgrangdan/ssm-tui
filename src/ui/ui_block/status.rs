use crate::app::{spinner_frame, App, NameCheck, Service};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

/// Breaks `text` into lines of at most `width` characters, at spaces where
/// possible.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = vec![];

    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let mut word: Vec<char> = word.chars().collect();
            // A word longer than a whole line is cut into pieces.
            while word.len() > width {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                lines.push(word.drain(..width).collect());
            }
            let word: String = word.into_iter().collect();
            let length = line.chars().count() + word.chars().count();
            if !line.is_empty() && length + 1 > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        lines.push(line);
    }
    lines
}

/// The widest a message box gets.
const TOAST_WIDTH: u16 = 66;

/// Where the message box goes and its text broken into lines.
fn toast_place(text: &str, area: Rect) -> (Rect, Vec<String>) {
    let width = TOAST_WIDTH.min(area.width.saturating_sub(2));
    // Two border columns and two columns of padding on each side.
    let mut lines = wrap_text(text, width.saturating_sub(6) as usize);
    lines.truncate(12);
    // The text with an empty row above and below it, inside the border.
    let height = (lines.len() as u16 + 4).min(area.height);

    let toast = Rect::new(
        area.x + area.width.saturating_sub(width + 1),
        area.y + 1.min(area.height.saturating_sub(height)),
        width,
        height,
    );
    (toast, lines)
}

/// A message box in the top-right corner for the result of the last action.
/// It is drawn on top of everything and goes away on its own; the bar at the
/// bottom shows how much time is left.
pub fn render_toast(app: &App, f: &mut Frame) {
    let Some(status) = &app.status else {
        return;
    };
    let area = f.area();

    let (title, color) = if status.is_error {
        (" ✗ Error ", Color::LightRed)
    } else {
        (" ✓ Done ", Color::LightGreen)
    };

    let (toast, lines) = toast_place(&status.text, area);
    let width = toast.width;

    // The time left, as a bar that gets shorter and a number of seconds.
    let seconds = format!(" {}s ", status.remaining().as_secs() + 1);
    let room = width.saturating_sub(4 + seconds.chars().count() as u16) as usize;
    let left = status.remaining().as_secs_f32() / status.lifetime().as_secs_f32();
    let filled = ((room as f32 * left).ceil() as usize).min(room);

    f.render_widget(Clear, toast);
    f.render_widget(
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(Style::default().fg(Color::White))
            .block(
                Block::default()
                    .title(title)
                    // A filled label is easier to notice than coloured text.
                    .title_style(Style::default().fg(Color::Black).bg(color).bold())
                    .title_bottom(
                        Line::from(vec![
                            Span::styled("━".repeat(filled), Style::default().fg(color)),
                            Span::styled(
                                "─".repeat(room - filled),
                                Style::default().fg(Color::DarkGray),
                            ),
                            Span::styled(seconds, Style::default().fg(color)),
                        ])
                        .right_aligned(),
                    )
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(color))
                    .padding(Padding::new(2, 2, 1, 1)),
            ),
        toast,
    );
}

/// The colour for a name being typed: green when it is free, red when it
/// can't be used, white while nothing is typed.
pub fn name_color(check: &NameCheck) -> Color {
    match check {
        NameCheck::Empty => Color::White,
        NameCheck::Taken(_) => Color::LightRed,
        NameCheck::Free => Color::LightGreen,
    }
}

/// Writes the result of a name check on the bottom border of the box the
/// name is typed in.
pub fn render_name_check(check: &NameCheck, f: &mut Frame, name_box: Rect) {
    let text = match check {
        NameCheck::Empty => return,
        NameCheck::Taken(reason) => format!(" ✗ {reason} "),
        NameCheck::Free => String::from(" ✓ This name is free. "),
    };
    if name_box.height == 0 || name_box.width < 6 {
        return;
    }
    let width = (text.chars().count() as u16).min(name_box.width - 4);
    f.render_widget(
        Paragraph::new(text).style(Style::default().fg(name_color(check)).bold()),
        Rect::new(name_box.x + 2, name_box.y + name_box.height - 1, width, 1),
    );
}

/// When the list of `service` is loading, the spinner frame and the seconds
/// it has taken so far.
pub fn loading_state(app: &App, service: Service) -> Option<(&'static str, u64)> {
    app.loading
        .iter()
        .find(|load| load.service == service)
        .map(|load| {
            (
                spinner_frame(load.started),
                load.started.elapsed().as_secs(),
            )
        })
}

/// What to add to the title of a list while it is loading: "loading" for
/// the first time (`is_empty`), "reloading" when it already has items.
pub fn reloading_title(app: &App, service: Service, is_empty: bool) -> String {
    match loading_state(app, service) {
        Some((spinner, _)) if is_empty => format!("{spinner} loading… "),
        Some((spinner, _)) => format!("{spinner} reloading… "),
        None => String::new(),
    }
}

/// Fills an empty list panel with a notice that the list is loading, so that
/// an empty panel is never mistaken for "nothing found".
pub fn render_list_loading(app: &App, f: &mut Frame, list_area: Rect, service: Service) {
    let Some((spinner, seconds)) = loading_state(app, service) else {
        return;
    };
    let what = match service {
        Service::ParameterStore => "parameters",
        Service::SecretsManager => "secrets",
    };

    let yellow = Style::default().fg(Color::Yellow).bold();
    let gray = Style::default().fg(Color::Gray);
    let mut lines = vec![
        Line::from(Span::styled(format!("{spinner}  Loading {what}…"), yellow)),
        Line::from(""),
        Line::from(Span::styled("Reading the list from AWS.", gray)),
    ];
    if seconds >= 2 {
        lines.push(Line::from(Span::styled(
            format!("{seconds} seconds so far."),
            gray,
        )));
        lines.push(Line::from(Span::styled("A long list takes a while.", gray)));
    }

    // Inside the border of the list, a third of the way down.
    let inner = Rect::new(
        list_area.x + 1,
        list_area.y + 1,
        list_area.width.saturating_sub(2),
        list_area.height.saturating_sub(2),
    );
    let height = (lines.len() as u16).min(inner.height);
    let notice = Rect::new(
        inner.x,
        inner.y + (inner.height - height) / 3,
        inner.width,
        height,
    );
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), notice);
}

/// How long something has been going on, once it is worth saying.
fn elapsed_text(seconds: u64) -> String {
    if seconds < 2 {
        String::new()
    } else {
        format!("   {seconds}s")
    }
}

/// Shows what is in progress.
///
/// A list that loads in the background gets a box in the top-right corner,
/// where the messages also appear, with a spinner and the time it has
/// taken; the keys keep working. It moves down when a message is showing.
/// An action that waits for AWS gets a box in the middle of the screen,
/// because nothing else can be done until it is over.
pub fn render_loader(app: &App, f: &mut Frame) {
    let area = f.area();
    let yellow = Style::default().fg(Color::Yellow);

    if let Some(busy) = &app.busy {
        let text = format!("⠿  {busy}…");
        let width = (text.chars().count() as u16 + 12).max(40).min(area.width);
        let height = 5.min(area.height);
        let waiting = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        f.render_widget(Clear, waiting);
        f.render_widget(
            Paragraph::new(text)
                .alignment(Alignment::Center)
                .style(yellow.bold())
                .block(
                    Block::default()
                        .title(" Please wait ")
                        .title_style(Style::default().fg(Color::Black).bg(Color::Yellow).bold())
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(yellow)
                        .padding(Padding::vertical(1)),
                ),
            waiting,
        );
    }

    let lines: Vec<String> = app
        .loading
        .iter()
        .map(|load| {
            let what = match load.service {
                Service::ParameterStore => "Loading parameters",
                Service::SecretsManager => "Loading secrets",
            };
            format!(
                "{}  {what}…{}",
                spinner_frame(load.started),
                elapsed_text(load.started.elapsed().as_secs())
            )
        })
        .collect();
    if lines.is_empty() {
        return;
    }

    // The same size and place as a message, so the eye finds it.
    let width = TOAST_WIDTH.min(area.width.saturating_sub(2));
    let height = (lines.len() as u16 + 4).min(area.height);
    let below_message = app
        .status
        .as_ref()
        .map(|status| {
            let (toast, _) = toast_place(&status.text, area);
            toast.y + toast.height
        })
        .unwrap_or(area.y + 1);
    let loader = Rect::new(
        area.x + area.width.saturating_sub(width + 1),
        below_message.min(area.y + area.height.saturating_sub(height)),
        width,
        height,
    );

    f.render_widget(Clear, loader);
    f.render_widget(
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(yellow.bold())
            .block(
                Block::default()
                    .title(" ⟳ Working ")
                    .title_style(Style::default().fg(Color::Black).bg(Color::Yellow).bold())
                    .title_bottom(
                        Line::from(" you can keep using the keys ")
                            .right_aligned()
                            .fg(Color::DarkGray),
                    )
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(yellow)
                    .padding(Padding::new(2, 2, 1, 1)),
            ),
        loader,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_text_breaks_at_spaces() {
        assert_eq!(
            wrap_text("could not save the secret value", 12),
            vec!["could not", "save the", "secret value"]
        );
        assert_eq!(wrap_text("short", 20), vec!["short"]);
    }

    #[test]
    fn wrap_text_cuts_words_that_are_too_long() {
        assert_eq!(
            wrap_text("arn:aws:iam::123456789012:user/me denied", 10),
            vec!["arn:aws:ia", "m::1234567", "89012:user", "/me denied"]
        );
    }

    #[test]
    fn elapsed_time_is_shown_once_it_is_worth_saying() {
        assert_eq!(elapsed_text(0), "");
        assert_eq!(elapsed_text(1), "");
        assert_eq!(elapsed_text(7), "   7s");
    }

    #[test]
    fn wrap_text_keeps_line_breaks() {
        assert_eq!(wrap_text("one\ntwo", 10), vec!["one", "two"]);
    }
}
