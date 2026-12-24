use super::{
    matches::{
        find_places, mark_places, match_title, render_scroll_bar, settle, value_footer, value_title,
    },
    wrap::wrap_lines,
};
use crate::app::{aws::parameter_store::SelectedPsMetadata, App, SelectedTab};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};

/// A line that borrows nothing, so that it can be kept while the app is
/// changed.
fn owned(line: Line<'_>) -> Line<'static> {
    Line {
        spans: line
            .spans
            .into_iter()
            .map(|span| Span::styled(span.content.into_owned(), span.style))
            .collect(),
        style: line.style,
        alignment: line.alignment,
    }
}

pub fn render_details(app: &mut App, f: &mut Frame, layout: Rect) {
    let mut lines: Vec<Line<'static>> = vec![];
    let mut ps_name = String::from("No data found");

    let border_style = match app.selected_tab {
        SelectedTab::Details => Style::default().fg(Color::LightRed),
        _ => Style::default().fg(Color::Gray),
    };

    let mut version: i64 = 1;

    let session = app.session.clone();
    let mut production = false;
    let filter = app.filter_text().to_string();
    // The text of a value that could not be read is the reason, not the
    // value: nothing is looked for in it.
    let has_value = app.selected_value_text().is_ok();

    match app.get_selected_ps_data() {
        SelectedPsMetadata::Data(metadata, value, name) => {
            production = session.names_production(name);
            lines = value.into_iter().map(owned).collect();
            ps_name = name.clone();
            version = metadata.version;
        }
        SelectedPsMetadata::None => {}
    }

    let places = if has_value {
        find_places(&lines, 0, &filter)
    } else {
        vec![]
    };
    // Inside the border and one column of air on each side.
    let width = layout.width.saturating_sub(4);
    settle(app, &lines, &places, width);
    // Broken into rows here and not by the widget, which would cut a URL
    // in the middle of a word.
    let lines = wrap_lines(
        &mark_places(lines, &places, Some(app.value_match)),
        width as usize,
    );

    let matches = match_title(app);
    let title = value_title(
        &format!("v{version}"),
        &ps_name,
        production,
        layout.width,
        &matches.iter().collect::<Vec<_>>(),
    );
    let (footer_left, footer_right) = value_footer(app, layout.width);

    let mut block = Block::default()
        .title(title.fg(Color::Yellow))
        .title_bottom(footer_left)
        .title_bottom(footer_right)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .padding(Padding::new(1, 1, 0, 1));
    if let Some(matches) = matches {
        block = block.title(matches);
    }

    f.render_widget(
        Paragraph::new(lines)
            .scroll((app.vertical_scroll as u16, 0))
            .block(block)
            .style(Style::default().fg(Color::LightCyan)),
        layout,
    );

    render_scroll_bar(app, f, layout);
}
