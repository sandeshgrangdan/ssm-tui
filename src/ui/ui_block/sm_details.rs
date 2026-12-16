use crate::app::{
    secrets::{form::parse_kv, SecretValue},
    App, SelectedTab,
};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{
        Block, BorderType, Borders, Padding, Paragraph, Scrollbar, ScrollbarOrientation, Wrap,
    },
};

/// The key/value table shown for a secret whose value is a JSON object.
pub fn key_value_lines(pairs: &[(String, String)]) -> Vec<Line<'static>> {
    let key_width = pairs
        .iter()
        .map(|(key, _)| key.chars().count())
        .max()
        .unwrap_or(0)
        .clamp("Secret key".len(), 40);

    let header = Style::default().fg(Color::Yellow).bold();
    let mut lines = vec![
        Line::from(vec![
            Span::styled(format!("{:<key_width$}", "Secret key"), header),
            Span::styled(" │ ", Style::default().fg(Color::DarkGray)),
            Span::styled("Secret value", header),
        ]),
        Line::from(Span::styled(
            format!("{}─┼─{}", "─".repeat(key_width), "─".repeat(12)),
            Style::default().fg(Color::DarkGray),
        )),
    ];

    for (key, value) in pairs {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{key:<key_width$}"),
                Style::default().fg(Color::LightGreen),
            ),
            Span::styled(" │ ", Style::default().fg(Color::DarkGray)),
            Span::raw(value.clone()),
        ]));
    }
    lines
}

fn hidden_lines() -> Vec<Line<'static>> {
    let key = Style::default().fg(Color::Yellow).bold();
    vec![
        Line::from(""),
        Line::from("The secret value is hidden."),
        Line::from(""),
        Line::from(vec![
            Span::raw("Press "),
            Span::styled("v", key),
            Span::raw(" to retrieve the secret value."),
        ]),
        Line::from(vec![
            Span::raw("Press "),
            Span::styled("e", key),
            Span::raw(" to edit it, or "),
            Span::styled("a", key),
            Span::raw(" to store a new secret."),
        ]),
    ]
}

/// The lines to show for a retrieved value, and the name of the view used.
fn value_lines(value: &SecretValue, plaintext_view: bool) -> (Vec<Line<'static>>, &'static str) {
    if !plaintext_view && !value.is_binary {
        if let Some(rows) = parse_kv(&value.text) {
            let pairs: Vec<(String, String)> = rows
                .into_iter()
                .map(|row| (row.key.input, row.value.input))
                .collect();
            return (key_value_lines(&pairs), "Key/value");
        }
    }
    let lines = value
        .text
        .lines()
        .map(|line| Line::from(line.to_string()))
        .collect();
    (lines, "Plaintext")
}

pub fn render_details(app: &mut App, f: &mut Frame, layout: Rect) {
    let border_style = match app.selected_tab {
        SelectedTab::Details => Style::default().fg(Color::LightRed),
        _ => Style::default().fg(Color::Gray),
    };

    let name = app
        .secrets
        .selected_name()
        .cloned()
        .unwrap_or_else(|| String::from("No data found"));

    let (lines, view, stage) = match app.secrets.selected_value() {
        Some(value) => {
            let (lines, view) = value_lines(value, app.secrets.plaintext_view);
            let stage = value
                .stages
                .first()
                .cloned()
                .unwrap_or_else(|| String::from("AWSCURRENT"));
            (lines, view, stage)
        }
        None => (hidden_lines(), "Hidden", String::from("Secret value")),
    };

    app.details_lines = lines.len();
    app.vertical_scroll_state = app.vertical_scroll_state.content_length(lines.len());

    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((app.vertical_scroll as u16, 0))
            .block(
                Block::default()
                    .title(
                        Line::from(format!(" {stage} - [{name}] "))
                            .left_aligned()
                            .fg(Color::Yellow),
                    )
                    .title(
                        Line::from(format!(" {view} "))
                            .right_aligned()
                            .fg(Color::LightMagenta),
                    )
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(border_style)
                    .padding(Padding::new(1, 1, 0, 1)),
            )
            .style(Style::default().fg(Color::LightCyan)),
        layout,
    );

    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(Some("↑"))
            .end_symbol(Some("↓")),
        layout,
        &mut app.vertical_scroll_state,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    fn value(text: &str) -> SecretValue {
        SecretValue {
            text: text.to_string(),
            ..SecretValue::default()
        }
    }

    #[test]
    fn json_object_is_shown_as_a_table() {
        let (lines, view) = value_lines(&value(r#"{"username":"admin","pw":"x"}"#), false);
        assert_eq!(view, "Key/value");
        assert_eq!(text(&lines[0]), "Secret key │ Secret value");
        assert_eq!(text(&lines[2]), "username   │ admin");
        assert_eq!(text(&lines[3]), "pw         │ x");
    }

    #[test]
    fn plaintext_view_shows_the_raw_text() {
        let (lines, view) = value_lines(&value(r#"{"a":"1"}"#), true);
        assert_eq!(view, "Plaintext");
        assert_eq!(text(&lines[0]), r#"{"a":"1"}"#);
    }

    #[test]
    fn non_json_value_is_always_plaintext() {
        let (lines, view) = value_lines(&value("line one\nline two"), false);
        assert_eq!(view, "Plaintext");
        assert_eq!(lines.len(), 2);
    }
}
