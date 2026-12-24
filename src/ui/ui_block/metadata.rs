use aws_sdk_ssm::types::{
    ParameterMetadata,
    ParameterTier::{Advanced, IntelligentTiering, Standard},
    ParameterType::{SecureString, String as PsString, StringList},
};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};

use super::status::{cut_line, empty_list_text, prod_tag};
use crate::app::{
    aws::parameter_store::SelectedPsMetadata,
    history::{ago, describe_user, format_full},
    App,
};

/// Who changed it last and how long ago, as one text: what a team looks at
/// first.
fn changed_text(date: Option<i64>, user: Option<&str>, now: i64) -> String {
    let when = date.map(|secs| ago(now - secs));
    let who = user.filter(|arn| !arn.is_empty()).map(describe_user);
    match (when, who) {
        (Some(when), Some(who)) => format!("{when} by {who}"),
        (Some(when), None) => when,
        (None, Some(who)) => format!("by {who}"),
        (None, None) => String::from("None"),
    }
}

/// The type and, for a SecureString, the KMS key that encrypts it.
fn type_text(metadata: &ParameterMetadata) -> String {
    let ps_type = match &metadata.r#type {
        Some(SecureString) => "SecureString",
        Some(PsString) => "String",
        Some(StringList) => "StringList",
        _ => "",
    };
    match metadata.key_id.as_deref().filter(|key| !key.is_empty()) {
        Some(key) if metadata.r#type == Some(SecureString) => {
            format!("{ps_type} (KMS key {key})")
        }
        _ => ps_type.to_string(),
    }
}

/// In place of the name while the list has items and none is selected.
pub const NOTHING_SELECTED: &str = "Nothing selected. Press j or ↓.";

pub fn render_metadata(app: &mut App, f: &mut Frame, layout: Rect) {
    let mut ps_type = String::from("None");
    let mut ps_tier = "None";
    let mut ps_data_type = "None";
    let mut ps_desc = "None";
    let mut changed = String::from("None");
    let mut formatted_date = String::from("None");
    // An empty list that is still loading is not "no data".
    // Nor is a list in which nothing is selected yet.
    let nothing_selected = app.parameter_stores.state.selected().is_none()
        && !app.parameter_stores.display_items.is_empty();
    let mut ps_name: &str = if nothing_selected {
        NOTHING_SELECTED
    } else {
        empty_list_text(app, crate::app::Service::ParameterStore)
    };
    let mut production = false;

    let now = chrono::Utc::now().timestamp();
    let session = app.session.clone();

    match app.get_selected_ps_data() {
        SelectedPsMetadata::Data(ps_metadata, _, name) => {
            ps_name = name;
            production = session.names_production(name);

            ps_type = type_text(ps_metadata);

            ps_tier = match &ps_metadata.tier {
                Some(my_ps_tier) => match my_ps_tier {
                    Advanced => "Advanced",
                    IntelligentTiering => "IntelligentTiering",
                    Standard => "Standard",
                    _ => "",
                },
                None => "",
            };

            ps_data_type = match &ps_metadata.data_type {
                Some(my_ps_data_type) => my_ps_data_type,
                None => "",
            };

            ps_desc = match &ps_metadata.description {
                Some(my_ps_description) => my_ps_description,
                None => "No description for this parameter store.",
            };

            let date = ps_metadata.last_modified_date.as_ref().map(|d| d.secs());
            changed = changed_text(date, ps_metadata.last_modified_user.as_deref(), now);

            // A missing or odd date is shown as "None" instead of stopping
            // the whole TUI.
            if let Some(date) = date.map(|secs| format_full(secs, now)) {
                if !date.is_empty() {
                    formatted_date = date;
                }
            }
        }
        SelectedPsMetadata::None => {}
    }

    let first_text_color = Style::default().fg(Color::LightRed);

    // Who and when come right under the name: on a small screen the rows at
    // the bottom are the first to go.
    let text = vec![
        // The tag stands before the name: a long name is cut at its end.
        Line::from(if production {
            vec![
                Span::styled("Name:        ", first_text_color),
                prod_tag(),
                Span::raw(" "),
                ps_name.gray().bold(),
            ]
        } else {
            vec![
                Span::styled("Name:        ", first_text_color),
                ps_name.gray().bold(),
            ]
        }),
        Line::from(vec![
            Span::styled("Changed:     ", first_text_color),
            changed.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Type:        ", first_text_color),
            ps_type.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Tier:        ", first_text_color),
            ps_tier.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Data type:   ", first_text_color),
            ps_data_type.to_uppercase().gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Description: ", first_text_color),
            ps_desc.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Date:        ", first_text_color),
            formatted_date.gray().bold(),
        ]),
    ];

    let block = Block::default()
        // .title("Metadata")
        // .title_alignment(Alignment::Center)
        .borders(Borders::LEFT)
        .border_type(BorderType::QuadrantInside)
        .padding(Padding::new(2, 1, 1, 1));

    // One row for each line, never more: a long line is cut. If it wrapped,
    // it would push the last lines out of the panel.
    let width = block.inner(layout).width as usize;
    let text: Vec<Line> = text.into_iter().map(|line| cut_line(line, width)).collect();

    f.render_widget(
        Paragraph::new(text)
            .block(block)
            .style(Style::default().fg(Color::White)),
        // .alignment(Alignment::Center),
        layout,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn who_and_when_are_said_in_one_line() {
        let sso = "arn:aws:sts::123456789012:assumed-role/Admin/maya.rivera@example.com";
        assert_eq!(
            changed_text(Some(NOW - 3 * 3_600), Some(sso), NOW),
            "3 hours ago by maya.rivera@example.com, using the role Admin"
        );
        assert_eq!(
            changed_text(
                Some(NOW - 30),
                Some("arn:aws:iam::123456789012:user/deploy"),
                NOW
            ),
            "just now by deploy (IAM user)"
        );
    }

    #[test]
    fn a_missing_user_or_date_is_left_out() {
        assert_eq!(changed_text(Some(NOW - 120), None, NOW), "2 minutes ago");
        assert_eq!(
            changed_text(Some(NOW - 120), Some(""), NOW),
            "2 minutes ago"
        );
        assert_eq!(
            changed_text(None, Some("arn:aws:iam::123456789012:root"), NOW),
            "by the account root user"
        );
        assert_eq!(changed_text(None, None, NOW), "None");
    }

    #[test]
    fn the_key_is_shown_for_a_secure_string_only() {
        let parameter = |ps_type, key: Option<&str>| {
            ParameterMetadata::builder()
                .r#type(ps_type)
                .set_key_id(key.map(str::to_string))
                .build()
        };
        assert_eq!(
            type_text(&parameter(SecureString, Some("alias/shop-key"))),
            "SecureString (KMS key alias/shop-key)"
        );
        assert_eq!(type_text(&parameter(SecureString, None)), "SecureString");
        assert_eq!(
            type_text(&parameter(SecureString, Some(""))),
            "SecureString"
        );
        assert_eq!(type_text(&parameter(PsString, Some("alias/x"))), "String");
        assert_eq!(type_text(&parameter(StringList, None)), "StringList");
        assert_eq!(type_text(&ParameterMetadata::builder().build()), "");
    }
}
