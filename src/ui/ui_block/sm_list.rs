use super::status::{reloading_title, render_list_loading};
use crate::app::{App, SelectedTab, Service};
use ratatui::{
    prelude::*,
    style::Style,
    widgets::{Block, BorderType, Borders, List, ListItem},
};

pub fn render_sm_list(app: &mut App, f: &mut Frame, layout: Rect) {
    let border_style = match app.selected_tab {
        SelectedTab::List => Style::default().fg(Color::LightRed),
        _ => Style::default().fg(Color::Gray),
    };

    let items: Vec<ListItem> = app
        .secrets
        .display_items
        .iter()
        .map(|name| {
            let pending_deletion = app
                .secrets
                .entry(name)
                .is_some_and(|entry| entry.deleted_date.is_some());

            if pending_deletion {
                // Scheduled for deletion: shown struck out until it is gone.
                ListItem::new(name.clone()).style(
                    Style::default()
                        .fg(Color::DarkGray)
                        .add_modifier(Modifier::CROSSED_OUT),
                )
            } else {
                ListItem::new(name.clone())
            }
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title(format!(
                    " Secrets ({}) - [{}] {}",
                    app.secrets.list_title,
                    app.secrets.display_items.len(),
                    reloading_title(
                        app,
                        Service::SecretsManager,
                        app.secrets.display_items.is_empty()
                    )
                ))
                .borders(Borders::ALL)
                .border_style(border_style)
                .border_type(BorderType::Rounded),
        )
        .highlight_style(
            Style::default()
                .add_modifier(Modifier::BOLD)
                .add_modifier(Modifier::REVERSED),
        )
        .highlight_symbol(">")
        .repeat_highlight_symbol(true);

    f.render_stateful_widget(list, layout, &mut app.secrets.state);

    if app.secrets.display_items.is_empty() {
        render_list_loading(app, f, layout, Service::SecretsManager);
    }
}
