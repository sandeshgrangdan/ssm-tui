use super::status::prod_tag;
use crate::app::{aws::session, App, Service};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
};

/// The box that asks for the name of the copy.
pub fn render(app: &mut App, f: &mut Frame) {
    // Checked on every key: red when the name can't be used, green when it
    // is free.
    let problem = app.duplicate_problem();
    let Some(duplicate) = &app.duplicate else {
        return;
    };
    let profile = duplicate.profile();
    let (name_color, verdict) = match (&problem, profile) {
        (Some(problem), _) => (Color::LightRed, format!("✗ {problem}")),
        (None, None) => (Color::LightGreen, String::from("✓ This name is free.")),
        // Only that account can say whether it has the name.
        (None, Some(_)) => (
            Color::LightYellow,
            String::from("Enter asks that account, then shows a review."),
        ),
    };
    let what = match app.service {
        Service::ParameterStore => "parameter",
        Service::SecretsManager => "secret",
    };
    // A KMS key belongs to its account, so it does not go along.
    let copied = match (app.service, profile) {
        (Service::ParameterStore, None) => {
            "Copies the value, type, tier, data type, description and KMS key."
        }
        (Service::ParameterStore, Some(_)) => {
            "Copies the value, type, tier, data type and description. KMS key: its default."
        }
        (Service::SecretsManager, None) => "Copies the value, description, KMS key and tags.",
        (Service::SecretsManager, Some(_)) => {
            "Copies the value and description. KMS key: its default. No tags."
        }
    };
    let account = match profile {
        None => String::from("this account"),
        Some(profile) => format!("the profile {profile}"),
    };
    let account_hint = if duplicate.profiles.is_empty() {
        "  (no other AWS profile was found)"
    } else {
        "  (Ctrl-p changes it)"
    };

    // The copy is production when its new name says so: Tab can turn a
    // dev name into a prod one. In another account its own profile decides.
    let name = duplicate.new_name();
    let production = match profile {
        None => app.is_production(&name),
        Some(profile) => session::is_production(&name, Some(profile), false),
    };
    let mut title = vec![Span::raw(format!(" + Duplicate {what} "))];
    if production {
        title.extend([prod_tag(), Span::raw(" ")]);
    }

    let screen = f.area();
    let width = 84.min(screen.width);
    let height = 13.min(screen.height);
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, area);

    let label = Style::default().fg(Color::LightYellow);
    let lines = vec![
        Line::from(vec![
            Span::styled("From:      ", label),
            Span::styled(duplicate.source.clone(), Style::default().fg(Color::Gray)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("New name:  ", label),
            Span::styled(
                duplicate.input.input.clone(),
                Style::default().fg(name_color).bold(),
            ),
        ]),
        Line::from(Span::styled(
            format!("           {verdict}"),
            Style::default().fg(name_color),
        )),
        Line::from(vec![
            Span::styled("Into:      ", label),
            Span::styled(account, Style::default().fg(Color::White).bold()),
            Span::styled(account_hint, Style::default().fg(Color::Gray)),
        ]),
        Line::from(""),
        Line::from(Span::styled(copied, Style::default().fg(Color::Gray))),
        Line::from(Span::styled(
            "The original is not changed, and an existing name is never overwritten.",
            Style::default().fg(Color::Gray),
        )),
        Line::from(Span::styled(
            "Tab changes the environment in the name: dev → qa → uat → prod → dev.",
            Style::default().fg(Color::LightMagenta),
        )),
    ];

    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::default()
                .title(Line::from(title))
                .title_style(Style::default().bold().fg(name_color))
                .title_bottom(
                    Line::from(
                        " Tab: environment   Ctrl-p: account   Enter: duplicate   Esc: cancel ",
                    )
                    .right_aligned()
                    .fg(Color::LightCyan),
                )
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(name_color))
                .padding(Padding::new(2, 2, 1, 0)),
        ),
        area,
    );

    // The cursor, in the name being typed: after the border, the padding
    // and the label.
    #[allow(clippy::cast_possible_truncation)]
    f.set_cursor_position(Position::new(
        area.x + 3 + 11 + duplicate.input.character_index as u16,
        area.y + 4,
    ));
}
