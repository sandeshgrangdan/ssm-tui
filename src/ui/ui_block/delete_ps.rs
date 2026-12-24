use layout::Flex;
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

use super::status::{prod_tag, wrap_text};
use crate::app::{secrets::form::visible_window, App};

/// The box that deletes the selected parameter once its name is typed.
pub fn render(app: &mut App, f: &mut Frame) {
    let input = &app.delete_ps.1;
    let selected = app.selected_ps_name();
    // The same check as Enter makes: green means that Enter deletes.
    let confirmed = selected.is_some_and(|name| *name == input.input);
    let name = selected.cloned().unwrap_or_default();

    let [area] = Layout::horizontal([Constraint::Percentage(70)])
        .flex(Flex::Center)
        .areas(f.area());
    // Two border columns and one column of padding.
    let width = area.width.saturating_sub(3) as usize;

    // A long text goes on over the next rows. The whole name must be on
    // screen: it has to be typed.
    let warning = wrap_text("A deleted parameter can't be restored.", width);
    let ask = wrap_text(
        &format!("To confirm, type `{name}` and press Enter."),
        width,
    );
    // The warning, the question and the typed name, with an empty row
    // between them, inside the border.
    let height = (warning.len() + ask.len()) as u16 + 5;
    let [area] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    f.render_widget(Clear, area);

    // Production is said on the box itself, where the name is typed.
    let mut title = vec![Span::raw(" - Delete parameter ")];
    if app.is_production(&name) {
        title.extend([prod_tag(), Span::raw(" ")]);
    }

    let color = if confirmed {
        Color::LightGreen
    } else {
        Color::LightRed
    };

    // The "> " prompt takes two more columns.
    let (visible, column) =
        visible_window(&input.input, input.character_index, width.saturating_sub(2));

    let mut text: Vec<Line> = warning
        .into_iter()
        .map(|row| {
            Line::from(Span::styled(
                row,
                Style::default().fg(Color::LightRed).bold(),
            ))
        })
        .collect();
    text.push(Line::from(""));
    text.extend(ask.into_iter().map(Line::from));
    text.push(Line::from(""));
    text.push(Line::from(vec![
        Span::styled("> ", Style::default().fg(Color::White)),
        visible.into(),
    ]));

    f.render_widget(
        Paragraph::new(text)
            .style(Style::default().fg(Color::Gray))
            .block(
                Block::default()
                    .title(Line::from(title))
                    .title_style(Style::default().bold().fg(color))
                    .title_bottom(
                        Line::from(" Enter: delete   Esc: cancel ")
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
