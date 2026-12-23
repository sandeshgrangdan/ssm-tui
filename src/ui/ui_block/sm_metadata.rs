use aws_sdk_secretsmanager::primitives::DateTime as AwsDateTime;
use chrono::{DateTime, Utc};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph, Wrap},
};

use crate::app::App;

pub fn format_date(date: Option<&AwsDateTime>, format: &str) -> Option<String> {
    let date = date?;
    let datetime: DateTime<Utc> = DateTime::from_timestamp(date.secs(), date.subsec_nanos())?;
    Some(datetime.format(format).to_string())
}

pub fn render_metadata(app: &mut App, f: &mut Frame, layout: Rect) {
    const DATE_TIME: &str = "%a, %d %b %Y %H:%M:%S GMT";
    const DATE: &str = "%d %b %Y";

    let none = || String::from("None");

    // An empty list that is still loading is not "no data".
    let mut name = String::from(if app.is_loading(crate::app::Service::SecretsManager) {
        "Loading…"
    } else {
        "No data found"
    });
    let mut description = none();
    let mut encryption_key = none();
    let mut rotation = none();
    let mut changed = none();
    let mut retrieved = none();
    let mut tags = none();
    let mut status = ("None".to_string(), Color::Gray);

    if let Some(entry) = app.secrets.selected_entry() {
        name = entry.name.clone();
        description = entry
            .description
            .clone()
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| String::from("No description for this secret."));
        encryption_key = entry
            .kms_key_id
            .clone()
            .unwrap_or_else(|| String::from("aws/secretsmanager"));
        rotation = String::from(if entry.rotation_enabled {
            "Enabled"
        } else {
            "Disabled"
        });
        changed = format_date(entry.last_changed_date.as_ref(), DATE_TIME).unwrap_or_else(none);
        retrieved = format_date(entry.last_accessed_date.as_ref(), DATE)
            .unwrap_or_else(|| String::from("Never"));
        if !entry.tags.is_empty() {
            tags = entry
                .tags
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join(", ");
        }
        status = match format_date(entry.deleted_date.as_ref(), DATE) {
            Some(date) => (
                format!("Scheduled for deletion on {date} (Ctrl-r restores it)"),
                Color::LightRed,
            ),
            None => (String::from("Active"), Color::LightGreen),
        };
    }

    let label = Style::default().fg(Color::LightRed);

    let text = vec![
        Line::from(vec![
            Span::styled("Secret name:    ", label),
            name.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Description:    ", label),
            description.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Encryption key: ", label),
            encryption_key.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Rotation:       ", label),
            rotation.gray().bold(),
            Span::styled("   Last retrieved: ", label),
            retrieved.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Last changed:   ", label),
            changed.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Tags:           ", label),
            tags.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Status:         ", label),
            Span::styled(status.0, Style::default().fg(status.1).bold()),
        ]),
    ];

    f.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .borders(Borders::LEFT)
                    .border_type(BorderType::QuadrantInside)
                    .padding(Padding::new(2, 1, 1, 1)),
            )
            .style(Style::default().fg(Color::White)),
        layout,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_date_handles_missing_and_real_dates() {
        assert_eq!(format_date(None, "%d %b %Y"), None);
        let date = AwsDateTime::from_secs(1_700_000_000);
        assert_eq!(
            format_date(Some(&date), "%d %b %Y").as_deref(),
            Some("14 Nov 2023")
        );
    }
}
