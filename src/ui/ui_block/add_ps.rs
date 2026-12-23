use crate::app::{
    aws::parameter_store::{data_type_hint, DATA_TYPES},
    input::user_input::InputMode,
    App,
};

use aws_sdk_ssm::types::{ParameterTier, ParameterType};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, List, ListItem, ListState, Padding, Paragraph, Wrap},
};

use super::help::popup_area;

pub fn render(app: &mut App, f: &mut Frame) {
    let area = f.area();

    let area = popup_area(area, 70, 30);

    f.render_widget(ratatui::widgets::Clear, area);
    let first_text_color = Style::default().fg(Color::White);

    // The name is checked on every key: green when it is free, red when a
    // parameter with that name already exists.
    let name_check = app.check_new_name(&app.add_ps.1.input);
    let name = vec![Line::from(vec![
        Span::styled("> ", first_text_color),
        Span::styled(
            app.add_ps.1.input.clone(),
            Style::default().fg(super::status::name_color(&name_check)),
        ),
    ])];

    let desc = vec![Line::from(vec![
        Span::styled("> ", first_text_color),
        app.add_ps_desc.1.input.clone().into(),
    ])];

    // The name, the settings on their own rows so that long ones are never
    // cut off, then the description.
    let vertical = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(2),
        Constraint::Min(1),
    ]);

    let [name_area, settings_area, desc_area] = vertical.areas(area);

    let selected_color = Color::LightRed;
    let normal_color = Color::Gray;

    let get_name_color = if app.add_ps.0 {
        selected_color
    } else {
        normal_color
    };

    let get_desc_color = if app.add_ps_desc.0 {
        selected_color
    } else {
        normal_color
    };

    let get_ps_type = match app.ps_type {
        ParameterType::SecureString => "SecureString",
        ParameterType::String => "String",
        ParameterType::StringList => "StringList",
        _ => "",
    };

    let get_ps_tier = match app.ps_tier {
        ParameterTier::Advanced => "Advanced",
        ParameterTier::IntelligentTiering => "IntelligentTiering",
        ParameterTier::Standard => "Standard",
        _ => "",
    };

    f.render_widget(
        Paragraph::new(name)
            // .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .title(" + Name ")
                    .title_style(Style::default().bold().fg(get_name_color))
                    .title_alignment(Alignment::Left)
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(get_name_color))
                    .border_style(Style::default().fg(get_name_color))
                    .padding(Padding::new(1, 0, 0, 0)),
            )
            .alignment(Alignment::Left),
        name_area,
    );
    super::status::render_name_check(&name_check, f, name_area);

    f.render_widget(
        Paragraph::new(desc)
            .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .title(
                        Line::from(" + Description ")
                            .left_aligned()
                            .fg(get_desc_color),
                    )
                    .title_bottom(
                        Line::from(
                            " Ctrl-s: type   Ctrl-t: tier   Ctrl-d: data type   Enter: add   Esc: cancel ",
                        )
                        .right_aligned()
                        .fg(Color::LightCyan),
                    )
                    .title_alignment(Alignment::Left)
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(get_desc_color))
                    .padding(Padding::new(1, 1, 0, 1)),
            )
            .alignment(Alignment::Left),
        desc_area,
    );

    f.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    format!("  Type: **{get_ps_type}"),
                    Style::default().fg(Color::LightMagenta).bold(),
                ),
                Span::styled(
                    format!("   Tier: **{get_ps_tier}"),
                    Style::default().fg(Color::LightBlue).bold(),
                ),
            ]),
            Line::from(Span::styled(
                format!("  Data type: **{}", app.new_data_type()),
                Style::default().fg(Color::LightGreen).bold(),
            )),
        ]),
        settings_area,
    );

    match app.input_mode {
        InputMode::Normal =>
            // Hide the cursor. `Frame` does this by default, so we don't need to do anything here
            {}

        InputMode::Editing if app.add_ps.0 => {
            // Make the cursor visible and ask ratatui to put it at the specified coordinates after
            // rendering
            #[allow(clippy::cast_possible_truncation)]
            f.set_cursor_position(Position::new(
                name_area.x + app.add_ps.1.character_index as u16 + 4,
                name_area.y + 1,
            ));
        }

        InputMode::Editing if app.add_ps_desc.0 => {
            // Make the cursor visible and ask ratatui to put it at the specified coordinates after
            // rendering
            #[allow(clippy::cast_possible_truncation)]
            f.set_cursor_position(Position::new(
                desc_area.x + app.add_ps_desc.1.character_index as u16 + 4,
                desc_area.y + 1,
            ));
        }

        InputMode::Editing => {}
    }

    if let Some(highlighted) = app.data_type_picker {
        render_data_type_picker(highlighted, f);
    }
}

/// The list of data types to pick from, over the add form.
fn render_data_type_picker(highlighted: usize, f: &mut Frame) {
    let items: Vec<ListItem> = DATA_TYPES
        .iter()
        .map(|data_type| {
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{data_type:<16}"),
                    Style::default().fg(Color::LightGreen).bold(),
                ),
                Span::styled(data_type_hint(data_type), Style::default().fg(Color::Gray)),
            ]))
        })
        .collect();

    let screen = f.area();
    let width = 54.min(screen.width);
    let height = (DATA_TYPES.len() as u16 + 2).min(screen.height);
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ratatui::widgets::Clear, area);

    let list = List::new(items)
        .block(
            Block::default()
                .title(" Data type ")
                .title_style(Style::default().bold().fg(Color::LightGreen))
                .title_bottom(
                    Line::from(" ↑ ↓ or a letter: move   Enter: choose   Esc: back ")
                        .right_aligned()
                        .fg(Color::LightCyan),
                )
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::LightRed)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol(">");

    let mut state = ListState::default();
    state.select(Some(highlighted));
    f.render_stateful_widget(list, area, &mut state);
}
