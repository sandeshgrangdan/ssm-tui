use layout::Flex;
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

use super::status::{fit_hint, prod_tag, wrap_text};
use crate::app::{secrets::form::visible_window, App};

/// The keys on the bottom border while the deletion waits, from the full
/// line to the shortest.
const KEYS_WAIT: [&str; 3] = [
    " ↑/↓: waiting period   Ctrl-f: delete now   Enter: delete   Esc: cancel ",
    " ↑/↓: days  Ctrl-f: now  Enter: delete  Esc: cancel ",
    " Enter: delete  Esc: cancel ",
];

/// The same while the deletion is set to happen now.
const KEYS_NOW: [&str; 3] = [
    " Ctrl-f: wait instead   Enter: delete now   Esc: cancel ",
    " Ctrl-f: wait  Enter: delete now  Esc: cancel ",
    " Enter: delete  Esc: cancel ",
];

/// The box that deletes the selected secret once its name is typed.
pub fn render(app: &mut App, f: &mut Frame) {
    let prompt = &app.secrets.delete;
    let name = app.secrets.selected_name().cloned().unwrap_or_default();

    let [area] = Layout::horizontal([Constraint::Percentage(70)])
        .flex(Flex::Center)
        .areas(f.area());
    // Two border columns and one column of padding.
    let width = area.width.saturating_sub(3) as usize;

    // A long text goes on over the next rows, as in the box that deletes a
    // parameter. The whole name must be on screen: it has to be typed.
    let (how, how_style) = if prompt.force {
        (
            String::from("Delete now, with no waiting period. This can't be undone."),
            Style::default().fg(Color::LightRed).bold(),
        )
    } else {
        (
            format!(
                "Schedule deletion in {} days (7 to 30). Until then the secret can be restored.",
                prompt.recovery_days
            ),
            Style::default().fg(Color::Yellow),
        )
    };
    let how = wrap_text(&how, width);
    let ask = wrap_text(
        &format!("To confirm, type `{name}` and press Enter."),
        width,
    );
    // What happens, the question and the typed name, with an empty row
    // between them, inside the border.
    let height = (how.len() + ask.len()) as u16 + 5;
    let [area] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    f.render_widget(Clear, area);

    // Production is said on the box itself, where the name is typed.
    let mut title = vec![Span::raw(" - Delete secret ")];
    if app.is_production(&name) {
        title.extend([prod_tag(), Span::raw(" ")]);
    }

    let confirmed = prompt.input.input == name;
    let color = if confirmed {
        Color::LightGreen
    } else {
        Color::LightRed
    };

    // The "> " prompt takes two more columns.
    let (visible, column) = visible_window(
        &prompt.input.input,
        prompt.input.character_index,
        width.saturating_sub(2),
    );

    let mut text: Vec<Line> = how
        .into_iter()
        .map(|row| Line::from(Span::styled(row, how_style)))
        .collect();
    text.push(Line::from(""));
    text.extend(ask.into_iter().map(Line::from));
    text.push(Line::from(""));
    text.push(Line::from(vec![
        Span::styled("> ", Style::default().fg(Color::White)),
        visible.into(),
    ]));

    let keys = if prompt.force { &KEYS_NOW } else { &KEYS_WAIT };

    f.render_widget(
        Paragraph::new(text)
            .style(Style::default().fg(Color::Gray))
            .block(
                Block::default()
                    .title(Line::from(title))
                    .title_style(Style::default().bold().fg(color))
                    .title_bottom(
                        Line::from(fit_hint(keys, area.width.saturating_sub(2) as usize))
                            .right_aligned()
                            .fg(Color::LightCyan),
                    )
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(color))
                    .padding(Padding::new(1, 0, 0, 0)),
            ),
        area,
    );

    // On the row of the typed name, the last one inside the border.
    f.set_cursor_position(Position::new(
        area.x + 4 + column as u16,
        area.bottom().saturating_sub(2),
    ));
}
