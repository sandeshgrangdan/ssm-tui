use crate::app::{
    history::{diff_stats, DiffLine, History, HistoryEntry, HistoryView},
    App,
};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Padding, Paragraph, Wrap},
};

use super::help::popup_area;

/// Two rows per version: its name and labels, then when and by whom.
fn version_item(entry: &HistoryEntry) -> ListItem<'static> {
    let mut first = vec![Span::styled(
        entry.label.clone(),
        Style::default().fg(Color::LightCyan).bold(),
    )];
    if entry.is_current {
        first.push(Span::styled(
            "  ● current",
            Style::default().fg(Color::LightGreen).bold(),
        ));
    }
    // "AWSCURRENT" says the same as the "current" mark.
    let tags: Vec<&str> = entry
        .tags
        .iter()
        .map(String::as_str)
        .filter(|tag| *tag != "AWSCURRENT")
        .collect();
    if !tags.is_empty() {
        first.push(Span::styled(
            format!("  {}", tags.join(", ")),
            Style::default().fg(Color::Yellow),
        ));
    }

    let mut second = entry.date.clone();
    if let Some(user) = entry.user.as_ref().filter(|user| !user.is_empty()) {
        if !second.is_empty() {
            second.push_str(" · ");
        }
        second.push_str(user);
    }

    ListItem::new(vec![
        Line::from(first),
        Line::from(Span::styled(second, Style::default().fg(Color::DarkGray))),
    ])
}

/// The comparison as coloured lines: `+` added, `-` removed.
pub fn content_lines(content: &[DiffLine]) -> Vec<Line<'static>> {
    content
        .iter()
        .map(|line| match line {
            DiffLine::Same(text) => Line::from(format!("  {text}")),
            DiffLine::Added(text) => Line::from(Span::styled(
                format!("+ {text}"),
                Style::default().fg(Color::LightGreen),
            )),
            DiffLine::Removed(text) => Line::from(Span::styled(
                format!("- {text}"),
                Style::default().fg(Color::LightRed),
            )),
        })
        .collect()
}

fn border(focused: bool) -> Style {
    Style::default().fg(if focused {
        Color::LightRed
    } else {
        Color::Gray
    })
}

fn render_versions(history: &mut History, f: &mut Frame, area: Rect) {
    let items: Vec<ListItem> = history.entries.iter().map(version_item).collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title(format!(" Versions [{}] ", history.entries.len()))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(border(!history.focus_content)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol(">");

    f.render_stateful_widget(list, area, &mut history.state);
}

fn render_content(history: &History, f: &mut Frame, area: Rect) {
    let mut block = Block::default()
        .title(
            Line::from(format!(" {}: {} ", history.view.label(), history.title))
                .left_aligned()
                .fg(Color::Yellow),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border(history.focus_content))
        .padding(Padding::horizontal(1));

    let (added, removed) = diff_stats(&history.content);
    if history.view != HistoryView::Value && (added, removed) != (0, 0) {
        block = block.title(
            Line::from(vec![
                Span::styled(format!(" +{added}"), Style::default().fg(Color::LightGreen)),
                Span::styled(
                    format!(" -{removed} "),
                    Style::default().fg(Color::LightRed),
                ),
            ])
            .right_aligned(),
        );
    }

    let inner = block.inner(area);
    f.render_widget(block, area);

    // A note stays at the top while the text below it scrolls.
    let note_height = if history.note.is_some() { 2 } else { 0 };
    let [note_area, text_area] =
        Layout::vertical([Constraint::Length(note_height), Constraint::Min(0)]).areas(inner);

    if let Some(note) = &history.note {
        f.render_widget(
            Paragraph::new(note.clone())
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(Color::LightMagenta).italic()),
            note_area,
        );
    }

    f.render_widget(
        Paragraph::new(content_lines(&history.content))
            .wrap(Wrap { trim: false })
            .scroll((history.scroll as u16, 0))
            .style(Style::default().fg(Color::Gray)),
        text_area,
    );
}

pub fn render(app: &mut App, f: &mut Frame) {
    let Some(history) = app.history.as_mut() else {
        return;
    };

    let area = popup_area(f.area(), 94, 90);
    f.render_widget(Clear, area);

    let frame = Block::default()
        .title(format!(
            " + History - {} - {} ",
            history.service.label(),
            history.name
        ))
        .title_style(Style::default().bold().fg(Color::Gray))
        .title_bottom(
            Line::from(
                " j/k: version   h/l: panel   d: change view   y: copy   wheel: scroll   Esc: close ",
            )
            .right_aligned()
            .fg(Color::LightCyan),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Gray));
    let inner = frame.inner(area);
    f.render_widget(frame, area);

    let [list_area, content_area] =
        Layout::horizontal([Constraint::Length(38), Constraint::Min(20)]).areas(inner);

    // Remembered for the mouse.
    history.list_area = list_area;
    history.content_area = content_area;

    render_versions(history, f, list_area);
    render_content(history, f, content_area);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn changes_are_marked_with_plus_and_minus() {
        let lines = content_lines(&[
            DiffLine::Same("A=1".into()),
            DiffLine::Removed("B=2".into()),
            DiffLine::Added("B=3".into()),
        ]);
        let shown: Vec<String> = lines.iter().map(text).collect();
        assert_eq!(shown, vec!["  A=1", "- B=2", "+ B=3"]);
        assert_eq!(lines[1].spans[0].style.fg, Some(Color::LightRed));
        assert_eq!(lines[2].spans[0].style.fg, Some(Color::LightGreen));
    }
}
