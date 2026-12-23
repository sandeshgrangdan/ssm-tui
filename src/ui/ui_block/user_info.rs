use crate::app::{App, Service};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};

pub fn render_user_info(app: &mut App, f: &mut Frame, layout: Rect) {
    let mut text: Vec<Line> = match app.service {
        Service::ParameterStore => vec![
            "<a> Add  <e> Edit  <Ctrl-d> Delete".into(),
            "<r> Reload  <?> Help  <Ctrl-c> Stop".into(),
            "<Tab> Switch to Secrets Manager".into(),
            Line::from(vec![Span::styled(
                "Use `e` or `Enter` to edit parameter store.",
                Style::default().fg(Color::Magenta),
            )]),
        ],
        Service::SecretsManager => vec![
            "<a> Add  <e> Edit  <Ctrl-d> Delete".into(),
            "<v> Show/hide value  <p> View mode".into(),
            "<r> Reload  <?> Help  <Ctrl-c> Stop".into(),
            "<Tab> Switch to Parameter Store".into(),
        ],
    };

    text.push(Line::from(format!(
        "<y> Copy value  <m> Mouse: {}",
        if app.mouse_enabled { "on" } else { "off" }
    )));
    text.push(Line::from(vec![
        Span::styled("Service: ", Style::default().fg(Color::LightYellow)),
        app.service.label().light_magenta().bold(),
    ]));
    text.push(Line::from(vec![
        Span::styled("Profile: ", Style::default().fg(Color::LightYellow)),
        app.args.profile.clone().light_green().bold(),
        Span::styled(" Region: ", Style::default().fg(Color::LightYellow)),
        app.args.region.clone().light_green().bold(),
    ]));

    f.render_widget(
        Paragraph::new(text)
            // .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    // .title("User Info")
                    .title_alignment(Alignment::Center)
                    .borders(Borders::RIGHT)
                    .border_type(BorderType::QuadrantInside)
                    .padding(Padding::new(1, 1, 1, 1)),
            )
            .style(Style::default().fg(Color::Green))
            .alignment(Alignment::Left),
        layout,
    );
}
