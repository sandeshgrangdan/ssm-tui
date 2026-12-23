//! The copy view: the content alone on the whole screen, without panels or
//! borders next to it, so that selecting several lines with the mouse picks
//! up nothing else.

use crate::app::{history::comparable, App, Service};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Clear, Paragraph, Wrap},
};

use super::history::content_lines;

/// What the copy view shows: a title and the lines. In the history view it
/// is the changes panel, otherwise the value of the selected item.
pub fn content(app: &App) -> (String, Vec<Line<'static>>) {
    if let Some(history) = &app.history {
        return (
            format!(
                "{} · {}: {}",
                history.name,
                history.view.label(),
                history.title
            ),
            content_lines(&history.content),
        );
    }

    let name = app.selected_name().unwrap_or_default();
    let lines = match app.selected_value_text() {
        // A secret stored as one line of JSON is easier to read spread out.
        Ok(text) if app.service == Service::SecretsManager => comparable(&text)
            .lines()
            .map(|line| Line::from(line.to_string()))
            .collect(),
        Ok(text) => text
            .lines()
            .map(|line| Line::from(line.to_string()))
            .collect(),
        Err(reason) => vec![Line::from(Span::styled(
            reason,
            Style::default().fg(Color::LightRed),
        ))],
    };
    (name, lines)
}

pub fn render(app: &mut App, f: &mut Frame) {
    let (title, lines) = content(app);
    app.copy_lines = lines.len();
    app.copy_scroll = app.copy_scroll.min(lines.len().saturating_sub(1));

    let area = f.area();
    f.render_widget(Clear, area);
    let [title_area, text_area, hint_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);

    let bar = Style::default().fg(Color::Black).bg(Color::Gray);
    f.render_widget(
        Paragraph::new(format!(" Copy view · {title} · {} lines", lines.len())).style(bar),
        title_area,
    );
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((app.copy_scroll as u16, 0)),
        text_area,
    );
    f.render_widget(
        Paragraph::new(
            " Drag to select, then copy as in any terminal · j/k or wheel: scroll · y: copy the whole value · Esc or z: back",
        )
        .style(bar),
        hint_area,
    );
}
