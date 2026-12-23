use super::status::{reloading_title, render_list_loading};
use crate::app::{App, SelectedTab, Service};
use ratatui::{
    prelude::*,
    style::Style,
    widgets::{Block, BorderType, Borders, List},
};

pub fn render_ps_list(app: &mut App, f: &mut Frame, layout: Rect) {
    let border_style = match app.selected_tab {
        SelectedTab::List => Style::default().fg(Color::LightRed),
        _ => Style::default().fg(Color::Gray),
    };

    let list = List::new(app.parameter_stores.display_items.clone())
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
                // .title_alignment(Alignment::Center)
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
}
