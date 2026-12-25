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

pub fn render_ps_list(app: &mut App, f: &mut Frame, layout: Rect) {
    let border_style = match app.selected_tab {
        SelectedTab::List => Style::default().fg(Color::LightRed),
        _ => Style::default().fg(Color::Gray),
    };

    // A parameter whose value could not be read is dimmed, so that it can
    // be found in a long list.
    let filter = app.filter_text();
    let room = row_room(layout, app.parameter_stores.state.selected().is_some());
    let items: Vec<ListItem> = app
        .parameter_stores
        .display_items
        .iter()
        .map(|name| {
            let mut spans = vec![row_mark(app.is_production(name))];
            spans.extend(name_spans(name, filter, Style::default()));
            let item = ListItem::new(cut_line(Line::from(spans), room));
            if app.parameter_stores.unread.contains_key(name) {
                item.style(Style::default().fg(Color::DarkGray))
            } else {
                item
            }
        })
        .collect();
    let [footer_left, footer_right] = list_footer(
        app,
        Service::ParameterStore,
        app.parameter_stores.items.is_empty(),
        layout.width,
    );

    let list = List::new(items)
        .block(
            Block::default()
                .title(format!(
                    " PS ({}) - [{}] {}",
                    app.parameter_stores.list_title,
                    app.parameter_stores.display_items.len(),
                    reloading_title(
                        app,
                        Service::ParameterStore,
                        app.parameter_stores.display_items.is_empty()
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

    f.render_stateful_widget(list, layout, &mut app.parameter_stores.state);

    if app.parameter_stores.display_items.is_empty() {
        render_list_loading(app, f, layout, Service::ParameterStore);
    }
    if app.parameter_stores.items.is_empty() {
        render_list_problem(app, f, layout, Service::ParameterStore);
    }
}
