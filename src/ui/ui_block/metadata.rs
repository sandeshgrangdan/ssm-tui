use aws_sdk_ssm::types::{
    ParameterTier::{Advanced, IntelligentTiering, Standard},
    ParameterType::{SecureString, String as PsString, StringList},
};
use chrono::{DateTime, Utc};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph, Wrap},
};

use crate::app::{aws::parameter_store::SelectedPsMetadata, App};

pub fn render_metadata(app: &mut App, f: &mut Frame, layout: Rect) {
    let mut ps_type = "None";
    let mut ps_tier = "None";
    let mut ps_data_type = "None";
    let mut ps_desc = "None";
    let mut modified_user = "None";
    let mut formatted_date = String::from("None");
    // An empty list that is still loading is not "no data".
    let mut ps_name: &str = if app.is_loading(crate::app::Service::ParameterStore) {
        "Loading…"
    } else {
        "No data found"
    };

    match app.get_selected_ps_data() {
        SelectedPsMetadata::Data(ps_metadata, _, name) => {
            ps_name = name;

            ps_type = match &ps_metadata.r#type {
                Some(my_ps_type) => match my_ps_type {
                    SecureString => "SecureString",
                    PsString => "String",
                    StringList => "StringList",
                    _ => "",
                },
                None => "",
            };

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

            modified_user = match &ps_metadata.last_modified_user {
                Some(name) => name,
                None => "",
            };

            // A missing or odd date is shown as "None" instead of stopping
            // the whole TUI.
            let datetime: Option<DateTime<Utc>> = ps_metadata
                .last_modified_date
                .as_ref()
                .and_then(|date| DateTime::from_timestamp(date.secs(), date.subsec_nanos()));

            if let Some(datetime) = datetime {
                formatted_date = datetime.format("%a, %d %b %Y %H:%M:%S GMT").to_string();
            }
        }
        SelectedPsMetadata::None => {}
    }

    let first_text_color = Style::default().fg(Color::LightRed);

    let text = vec![
        Line::from(vec![
            Span::styled("Name:        ", first_text_color),
            ps_name.gray().bold(),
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
            Span::styled("User:        ", first_text_color),
            modified_user.gray().bold(),
        ]),
        Line::from(vec![
            Span::styled("Date:        ", first_text_color),
            formatted_date.gray().bold(),
        ]),
    ];

    f.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    // .title("Metadata")
                    // .title_alignment(Alignment::Center)
                    .borders(Borders::LEFT)
                    .border_type(BorderType::QuadrantInside)
                    .padding(Padding::new(2, 1, 1, 1)),
            )
            .style(Style::default().fg(Color::White)),
        // .alignment(Alignment::Center),
        layout,
    );
}
