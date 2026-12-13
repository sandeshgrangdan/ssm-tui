use layout::Flex;
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

use crate::app::{secrets::form::visible_window, App};

pub fn render(app: &mut App, f: &mut Frame) {
    let prompt = &app.secrets.delete;
    let name = app.secrets.selected_name().cloned().unwrap_or_default();

    let [area] = Layout::horizontal([Constraint::Percentage(70)])
        .flex(Flex::Center)
        .areas(f.area());
    let [area] = Layout::vertical([Constraint::Length(8)])
        .flex(Flex::Center)
        .areas(area);
    f.render_widget(Clear, area);

    let confirmed = prompt.input.input == name;
    let color = if confirmed {
        Color::LightGreen
    } else {
        Color::LightRed
    };
    let key = Style::default().fg(Color::LightCyan);

    let how = if prompt.force {
        Line::from(Span::styled(
            "Delete now, with no waiting period. This can't be undone.",
            Style::default().fg(Color::LightRed).bold(),
        ))
    } else {
        Line::from(vec![
            Span::raw("Schedule deletion in "),
            Span::styled(
                format!("{} days", prompt.recovery_days),
                Style::default().fg(Color::Yellow).bold(),
            ),
            Span::raw(". Until then the secret can be restored."),
        ])
    };

    // Two border columns, one column of padding and the "> " prompt.
    let width = area.width.saturating_sub(5) as usize;
    let (visible, column) =
        visible_window(&prompt.input.input, prompt.input.character_index, width);

    let text = vec![
        how,
        Line::from(vec![
            Span::styled("↑/↓", key),
            Span::raw(" waiting period (7-30 days)   "),
            Span::styled("Ctrl-f", key),
            Span::raw(" delete now instead   "),
            Span::styled("Esc", key),
            Span::raw(" cancel"),
        ]),
        Line::from(""),
        Line::from(format!("To confirm, type `{name}` and press Enter.")),
        Line::from(""),
        Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::White)),
            visible.into(),
        ]),
    ];

    f.render_widget(
        Paragraph::new(text)
            .style(Style::default().fg(Color::Gray))
            .block(
                Block::default()
                    .title(" - Delete secret ")
                    .title_style(Style::default().bold().fg(color))
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(color))
                    .padding(Padding::new(1, 0, 0, 0)),
            ),
        area,
    );

    f.set_cursor_position(Position::new(area.x + 4 + column as u16, area.y + 6));
}
