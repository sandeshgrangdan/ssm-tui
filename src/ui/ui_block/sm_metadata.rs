use aws_sdk_secretsmanager::primitives::DateTime as AwsDateTime;
use chrono::{DateTime, Utc};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};

use super::{
    metadata::NOTHING_SELECTED,
    status::{cut_line, empty_list_text, prod_tag},
};
use crate::app::{history::ago, App};

pub fn format_date(date: Option<&AwsDateTime>, format: &str) -> Option<String> {
    let date = date?;
    let datetime: DateTime<Utc> = DateTime::from_timestamp(date.secs(), date.subsec_nanos())?;
    Some(datetime.format(format).to_string())
}

/// When the secret was changed last: how long ago, then the exact date.
/// Secrets Manager does not keep who changed it.
fn changed_text(date: Option<&AwsDateTime>, now: i64) -> Option<String> {
    const DATE_TIME: &str = "%a, %d %b %Y %H:%M:%S UTC";

    let exact = format_date(date, DATE_TIME)?;
    Some(format!("{} ({exact})", ago(now - date?.secs())))
}

/// Whether the secret is in use or scheduled for deletion, and its colour.
///
/// For a secret that is scheduled for deletion, AWS gives the moment the
/// deletion was asked for. The day the secret goes is 7 to 30 days later,
/// and AWS says it only in its answer to the delete request. So this says
/// how long ago the deletion was scheduled, and never "will be deleted on"
/// that date.
fn status_text(deleted: Option<&AwsDateTime>, now: i64, read_only: bool) -> (String, Color) {
    match deleted {
        // In read-only mode Ctrl-r restores nothing, so it is not named.
        Some(date) if read_only => (
            format!("Deletion scheduled {}.", ago(now - date.secs())),
            Color::LightRed,
        ),
        // Short enough for one row of the panel: a line that is too long is
        // cut, and the key that restores the secret is at its end.
        Some(date) => (
            format!(
                "Deletion scheduled {}. Ctrl-r restores it.",
                ago(now - date.secs())
            ),
            Color::LightRed,
        ),
        None => (String::from("Active"), Color::LightGreen),
    }
}

pub fn render_metadata(app: &mut App, f: &mut Frame, layout: Rect) {
    const DATE: &str = "%d %b %Y";

    let none = || String::from("None");

    // An empty list that is still loading is not "no data".
    // Nor is a list in which nothing is selected yet.
    let nothing_selected =
        app.secrets.selected_name().is_none() && !app.secrets.display_items.is_empty();
    let mut name = String::from(if nothing_selected {
        NOTHING_SELECTED
    } else {
        empty_list_text(app, crate::app::Service::SecretsManager)
    });
    let mut production = false;
    let mut description = none();
    let mut encryption_key = none();
    let mut rotation = none();
    let mut changed = none();
    let mut retrieved = none();
    let mut tags = none();
    let mut status = ("None".to_string(), Color::Gray);

    if let Some(entry) = app.secrets.selected_entry() {
        name = entry.name.clone();
        production = app.is_production(&entry.name);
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
        let now = chrono::Utc::now().timestamp();
        changed = changed_text(entry.last_changed_date.as_ref(), now).unwrap_or_else(none);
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
        status = status_text(entry.deleted_date.as_ref(), now, app.session.read_only);
    }

    let label = Style::default().fg(Color::LightRed);

    // When it changed comes right under the name: on a small screen the
    // rows at the bottom are the first to go.
    let text = vec![
        // The tag stands before the name: a long name is cut at its end.
        Line::from(if production {
            vec![
                Span::styled("Secret name:    ", label),
                prod_tag(),
                Span::raw(" "),
                name.gray().bold(),
            ]
        } else {
            vec![Span::styled("Secret name:    ", label), name.gray().bold()]
        }),
        Line::from(vec![
            Span::styled("Changed:        ", label),
            changed.gray().bold(),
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
            Span::styled("Tags:           ", label),
            tags.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Status:         ", label),
            Span::styled(status.0, Style::default().fg(status.1).bold()),
        ]),
    ];

    let block = Block::default()
        .borders(Borders::LEFT)
        .border_type(BorderType::QuadrantInside)
        .padding(Padding::new(2, 1, 1, 1));

    // One row for each line, never more: a long line is cut. If it wrapped,
    // it would push the status out of the panel.
    let width = block.inner(layout).width as usize;
    let text: Vec<Line> = text.into_iter().map(|line| cut_line(line, width)).collect();

    f.render_widget(
        Paragraph::new(text)
            .block(block)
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

    #[test]
    fn the_last_change_says_how_long_ago_and_the_exact_date() {
        let date = AwsDateTime::from_secs(1_700_000_000);
        assert_eq!(
            changed_text(Some(&date), 1_700_000_000 + 3 * 3_600).as_deref(),
            Some("3 hours ago (Tue, 14 Nov 2023 22:13:20 UTC)")
        );
        assert_eq!(changed_text(None, 1_700_000_000), None);
    }

    #[test]
    fn the_status_says_how_long_ago_the_deletion_was_scheduled() {
        const DAY: i64 = 86_400;
        let asked = AwsDateTime::from_secs(1_700_000_000);

        // The date of AWS is the moment the deletion was asked for. It is
        // not shown as the day the secret goes.
        let (text, colour) = status_text(Some(&asked), 1_700_000_000 + 3 * DAY, false);
        assert_eq!(text, "Deletion scheduled 3 days ago. Ctrl-r restores it.");
        assert_eq!(colour, Color::LightRed);
        assert!(!text.contains("14 Nov 2023"));

        let (text, _) = status_text(Some(&asked), 1_700_000_000 + 20, false);
        assert_eq!(text, "Deletion scheduled just now. Ctrl-r restores it.");

        // In read-only mode the key would do nothing, so it is not named.
        let (text, _) = status_text(Some(&asked), 1_700_000_000 + 20, true);
        assert_eq!(text, "Deletion scheduled just now.");
        let (text, _) = status_text(Some(&asked), 1_700_000_000 + 20, false);
        assert_eq!(text, "Deletion scheduled just now. Ctrl-r restores it.");

        assert_eq!(
            status_text(None, 1_700_000_000, false),
            (String::from("Active"), Color::LightGreen)
        );
    }
}
