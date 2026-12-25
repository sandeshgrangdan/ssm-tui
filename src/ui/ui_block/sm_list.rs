use super::matches::name_spans;
use super::status::{
    cut_line, list_footer, reloading_title, render_list_loading, render_list_problem, row_mark,
    row_room,
};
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

    let filter = app.filter_text();
    let [footer_left, footer_right] = list_footer(
        app,
        Service::SecretsManager,
        app.secrets.entries.is_empty(),
        layout.width,
    );
    let selected = app.secrets.selected_name();
    let room = row_room(layout, app.secrets.state.selected().is_some());
    let items: Vec<ListItem> = app
        .secrets
        .display_items
        .iter()
        .map(|name| {
            let pending_deletion = app
                .secrets
                .entry(name)
                .is_some_and(|entry| entry.deleted_date.is_some());

            // Scheduled for deletion: the name is struck out until the
            // secret is gone. The selected row keeps the one colour of its
            // highlight: a grey name would be a grey piece in it.
            let style = match (pending_deletion, selected == Some(name)) {
                (false, _) => Style::default(),
                (true, true) => Style::default().add_modifier(Modifier::CROSSED_OUT),
                (true, false) => Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::CROSSED_OUT),
            };
            let mut spans = vec![row_mark(app.is_production(name))];
            spans.extend(name_spans(name, filter, style));
            ListItem::new(cut_line(Line::from(spans), room))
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
                .title_bottom(footer_left)
                .title_bottom(footer_right)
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
    if app.secrets.entries.is_empty() {
        render_list_problem(app, f, layout, Service::SecretsManager);
    }
}
