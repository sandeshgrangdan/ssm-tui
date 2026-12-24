use super::{
    matches::{
        find_places, mark_places, match_title, render_scroll_bar, settle, value_footer, value_title,
    },
    wrap::wrap_lines,
};
use crate::app::{
    secrets::{form::parse_kv, SecretValue},
    App, SelectedTab,
};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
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

/// The rows at the top of the key/value table that are not the value.
const TABLE_HEAD: usize = 2;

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
    // A tab is not one column on screen: drawn as it is, it would push
    // the border of the panel out of place.
    let lines = value
        .text
        .lines()
        .map(|line| Line::from(line.replace('\t', "    ")))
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

    let filter = app.filter_text().to_string();
    // A value that is hidden stays hidden: the filter text is looked for
    // only in a value that is on screen.
    let (lines, view, stage, places) = match app.secrets.selected_value() {
        Some(value) => {
            let (lines, view) = value_lines(value, app.secrets.plaintext_view);
            let stage = value
                .stages
                .first()
                .cloned()
                .unwrap_or_else(|| String::from("AWSCURRENT"));
            let places = if value.is_binary {
                vec![]
            } else {
                let head = if view == "Key/value" { TABLE_HEAD } else { 0 };
                find_places(&lines, head, &filter)
            };
            (lines, view, stage, places)
        }
        None => (
            hidden_lines(),
            "Hidden",
            String::from("Secret value"),
            vec![],
        ),
    };

    // Inside the border and one column of air on each side.
    let width = layout.width.saturating_sub(4);
    settle(app, &lines, &places, width);
    // Broken into rows here and not by the widget, which would cut a URL
    // in the middle of a word.
    let lines = wrap_lines(
        &mark_places(lines, &places, Some(app.value_match)),
        width as usize,
    );

    let production = app.secrets.selected_name().is_some() && app.is_production(&name);
    let view = Line::from(format!(" {view} "))
        .right_aligned()
        .fg(Color::LightMagenta);
    let matches = match_title(app);
    let mut right = vec![&view];
    right.extend(matches.iter());
    let title = value_title(&stage, &name, production, layout.width, &right);
    let (footer_left, footer_right) = value_footer(app, layout.width);

    let mut block = Block::default()
        .title(title.fg(Color::Yellow))
        .title(view)
        .title_bottom(footer_left)
        .title_bottom(footer_right)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .padding(Padding::new(1, 1, 0, 1));
    if let Some(matches) = matches {
        block = block.title(matches);
    }

    f.render_widget(
        Paragraph::new(lines)
            .scroll((app.vertical_scroll as u16, 0))
            .block(block)
            .style(Style::default().fg(Color::LightCyan)),
        layout,
    );

    render_scroll_bar(app, f, layout);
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
