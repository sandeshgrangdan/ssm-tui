use crate::app::{
    aws::parameter_store::{data_type_hint, needs_advanced, tier_note, type_note, DATA_TYPES},
    input::user_input::InputMode,
    App,
};

use aws_sdk_ssm::types::{ParameterTier, ParameterType};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, List, ListItem, ListState, Padding, Paragraph, Wrap},
};

use super::{
    help::popup_area,
    status::{clear_with_air, cut_line, fit_hint, SELECTED_BAND},
};

/// The keys of the add form, from the full line to the shortest.
const FOOTERS: [&str; 3] = [
    " Ctrl-s: type   Ctrl-t: tier   Ctrl-d: data type   Enter: add   Esc: cancel ",
    " Ctrl-s: type  Ctrl-t: tier  Ctrl-d: data type  Enter: add  Esc: cancel ",
    " Ctrl-s/t/d: settings  Enter: add  Esc: cancel ",
];

/// The narrowest the form gets when the screen has the room: its line of
/// keys fits in it.
const MIN_WIDTH: u16 = 76;

/// Where the form goes: 70% of the width and 30% of the height, in the
/// middle. On a small screen it takes more, so that the line of keys is not
/// cut and the description keeps a row to type in.
fn form_area(screen: Rect, settings_rows: u16) -> Rect {
    let area = popup_area(screen, 70, 30);
    let width = area.width.max(MIN_WIDTH).min(screen.width);
    // The name box, the settings, and the description box with one row.
    let height = area.height.max(3 + settings_rows + 3).min(screen.height);
    Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    )
}

/// The rows of settings between the name and the description.
fn settings_lines(app: &App, width: usize) -> Vec<Line<'static>> {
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

    // What the settings say about each other: a tier that costs money or
    // that the data type can't use, a type that the data type does not allow.
    let data_type = app.new_data_type();
    let problem = Style::default().fg(Color::LightRed).bold();
    let mut settings = vec![Line::from(vec![
        Span::styled(
            format!("  Type: {get_ps_type}"),
            Style::default().fg(Color::LightMagenta).bold(),
        ),
        Span::styled(
            format!("   Data type: {data_type}"),
            Style::default().fg(Color::LightGreen).bold(),
        ),
    ])];

    // The tier has a line to itself. This is where the form says that a
    // data type needs the Advanced tier, and that AWS charges for it.
    let tier = Span::styled(
        format!("  Tier: {get_ps_tier}"),
        Style::default().fg(Color::LightBlue).bold(),
    );
    match tier_note(data_type, &app.ps_tier) {
        Some((note, stops)) => {
            let style = if stops {
                problem
            } else {
                Style::default().fg(Color::Yellow)
            };
            let one_row = Line::from(vec![
                tier.clone(),
                Span::styled(format!("   {note}"), style),
            ]);
            if one_row.width() <= width {
                settings.push(one_row);
            } else {
                // On a narrow form the note goes under the tier. Cut at the
                // end of the row, it would lose the part about the cost.
                settings.push(Line::from(tier));
                settings.push(Line::from(Span::styled(format!("  {note}"), style)));
            }
        }
        None => settings.push(Line::from(tier)),
    }

    // A type that is not allowed gets a row of its own, only while it is
    // there.
    if let Some(note) = type_note(data_type, &app.ps_type) {
        settings.push(Line::from(Span::styled(format!("  {note}"), problem)));
    }

    settings
        .into_iter()
        .map(|line| cut_line(line, width))
        .collect()
}

pub fn render(app: &mut App, f: &mut Frame) {
    let screen = f.area();
    // The rows of settings depend on the width, and the height on the rows.
    let width = form_area(screen, 0).width as usize;
    let settings = settings_lines(app, width);
    let area = form_area(screen, settings.len() as u16);

    clear_with_air(f, area);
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
        Constraint::Length(settings.len() as u16),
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

    // The field without the focus says which key goes to it: the line of
    // keys at the foot has no room for the arrows on a screen of 80.
    let (name_title, desc_title) = if app.add_ps_desc.0 {
        (" + Name - press ↑ ", " + Description ")
    } else {
        (" + Name ", " + Description - press ↓ ")
    };

    // The keys, in the longest text that fits between the corners.
    let footer = fit_hint(&FOOTERS, area.width.saturating_sub(2) as usize);
    // An empty row under the description, when the box has more than the
    // row to type in.
    let desc_padding = if desc_area.height > 3 { 1 } else { 0 };

    f.render_widget(
        Paragraph::new(name)
            // .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .title(name_title)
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
                    .title(Line::from(desc_title).left_aligned().fg(get_desc_color))
                    .title_bottom(Line::from(footer).right_aligned().fg(Color::LightCyan))
                    .title_alignment(Alignment::Left)
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(get_desc_color))
                    .padding(Padding::new(1, 1, 0, desc_padding)),
            )
            .alignment(Alignment::Left),
        desc_area,
    );

    f.render_widget(Paragraph::new(settings), settings_area);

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
            let mut line = vec![Span::styled(
                format!("{data_type:<16}"),
                Style::default().fg(Color::LightGreen).bold(),
            )];
            if needs_advanced(data_type) {
                // Said before the choice is made: AWS charges for the
                // Advanced tier.
                line.push(Span::styled(
                    format!("{:<20}", data_type_hint(data_type)),
                    Style::default().fg(Color::Gray),
                ));
                line.push(Span::styled(
                    "needs the Advanced tier",
                    Style::default().fg(Color::Yellow),
                ));
            } else {
                line.push(Span::styled(
                    data_type_hint(data_type),
                    Style::default().fg(Color::Gray),
                ));
            }
            ListItem::new(Line::from(line))
        })
        .collect();

    let screen = f.area();
    let width = 64.min(screen.width);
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
        // One band, on which the name, the text and the note keep their
        // colours.
        .highlight_style(Style::default().bg(SELECTED_BAND).bold())
        .highlight_symbol(">");

    let mut state = ListState::default();
    state.select(Some(highlighted));
    f.render_stateful_widget(list, area, &mut state);
}
