use crate::app::{spinner_frame, App, Service};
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

/// A toast in the top-right corner for the result of the last action. It is
/// drawn on top of everything and goes away on its own.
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

    let width = 60.min(area.width.saturating_sub(2));
    // Two border columns and one column of padding on each side.
    let mut lines = wrap_text(&status.text, width.saturating_sub(4) as usize);
    lines.truncate(10);
    let height = (lines.len() as u16 + 2).min(area.height);

    let toast = Rect::new(
        area.x + area.width.saturating_sub(width + 1),
        area.y + 1.min(area.height.saturating_sub(height)),
        width,
        height,
    );

    f.render_widget(Clear, toast);
    f.render_widget(
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(Style::default().fg(Color::White))
            .block(
                Block::default()
                    .title(title)
                    .title_style(Style::default().fg(color).bold())
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(color))
                    .padding(Padding::horizontal(1)),
            ),
        toast,
    );
}

/// A small box in the bottom-right corner with a spinner, while a list is
/// loading or an action is waiting for AWS.
pub fn render_loader(app: &App, f: &mut Frame) {
    let mut lines: Vec<String> = app
        .loading
        .iter()
        .map(|load| {
            let what = match load.service {
                Service::ParameterStore => "Loading parameters",
                Service::SecretsManager => "Loading secrets",
            };
            format!("{} {what}…", spinner_frame(load.started))
        })
        .collect();
    if let Some(busy) = &app.busy {
        lines.push(format!("⠿ {busy}…"));
    }
    if lines.is_empty() {
        return;
    }

    let area = f.area();
    let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as u16;
    let width = (longest + 4).min(area.width);
    let height = (lines.len() as u16 + 2).min(area.height);
    let loader = Rect::new(
        area.x + area.width.saturating_sub(width + 1),
        area.y + area.height.saturating_sub(height),
        width,
        height,
    );

    f.render_widget(Clear, loader);
    f.render_widget(
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(Style::default().fg(Color::Yellow).bold())
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Yellow))
                    .padding(Padding::horizontal(1)),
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
    fn wrap_text_keeps_line_breaks() {
        assert_eq!(wrap_text("one\ntwo", 10), vec!["one", "two"]);
    }
}
