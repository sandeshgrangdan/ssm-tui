use crate::app::{
    history::{diff_stats, ChartPlace, DiffLine, History, HistoryEntry, HistoryView},
    App,
};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Padding, Paragraph, Wrap},
};

use super::help::popup_area;

/// Two rows per version, drawn as a timeline: a dot with the name, labels
/// and how much the version changed, then when and by whom.
fn version_item(
    entry: &HistoryEntry,
    stats: Option<(usize, usize)>,
    is_oldest: bool,
) -> ListItem<'static> {
    let mut first = vec![
        if entry.is_current {
            Span::styled("● ", Style::default().fg(Color::LightGreen))
        } else {
            Span::styled("○ ", Style::default().fg(Color::DarkGray))
        },
        Span::styled(
            entry.label.clone(),
            Style::default().fg(Color::LightCyan).bold(),
        ),
    ];
    if entry.is_current {
        first.push(Span::styled(
            "  current",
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
    match stats {
        Some((added, removed)) => {
            first.push(Span::styled(
                format!("  +{added}"),
                Style::default().fg(Color::Green),
            ));
            first.push(Span::styled(
                format!(" -{removed}"),
                Style::default().fg(Color::Red),
            ));
        }
        None if is_oldest => {
            first.push(Span::styled(
                "  first",
                Style::default().fg(Color::DarkGray),
            ));
        }
        None => {}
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
        Line::from(vec![
            // The line that joins a version to the one before it.
            Span::styled(
                if is_oldest { "  " } else { "│ " },
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(second, Style::default().fg(Color::DarkGray)),
        ]),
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

/// The largest numbers of added and removed lines in any version.
fn chart_scale(history: &History) -> (usize, usize) {
    let stats = history.stats.iter().flatten();
    (
        stats.clone().map(|(added, _)| *added).max().unwrap_or(0),
        stats.map(|(_, removed)| *removed).max().unwrap_or(0),
    )
}

/// Decides how the chart fits in `width` columns: the width of the scale and
/// of one version, and which versions are shown. When they don't all fit,
/// the selected version is kept near the middle.
pub fn chart_place(history: &History, area: Rect, width: u16) -> ChartPlace {
    let (max_added, max_removed) = chart_scale(history);
    let scale_text = format!("+{max_added}")
        .len()
        .max(format!("-{max_removed}").len());
    // The scale text, a space and the axis.
    let gutter = scale_text as u16 + 2;

    let longest = history
        .entries
        .iter()
        .map(|entry| entry.label.chars().count())
        .max()
        .unwrap_or(0);
    // Room for the name in brackets, or a short date, and a space.
    let slot = (longest as u16 + 3).max(7);

    let total = history.entries.len();
    let count = ((width.saturating_sub(gutter) / slot) as usize).clamp(1, total.max(1));
    // The chart runs from the oldest version to the newest.
    let selected = total.saturating_sub(history.state.selected().unwrap_or(0) + 1);
    let first = selected
        .saturating_sub(count / 2)
        .min(total.saturating_sub(count));

    ChartPlace {
        area,
        gutter,
        slot,
        first,
        count,
    }
}

/// How many rows a bar is tall, for `value` on a scale that gives `max`
/// the full `rows`. A change is never drawn as nothing.
fn bar_rows(value: usize, max: usize, rows: usize) -> usize {
    if value == 0 || max == 0 || rows == 0 {
        return 0;
    }
    ((value * rows + max / 2) / max).clamp(1, rows)
}

fn centered(text: &str, width: usize) -> String {
    let length = text.chars().count().min(width);
    let left = (width - length) / 2;
    format!(
        "{}{}{}",
        " ".repeat(left),
        text.chars().take(width).collect::<String>(),
        " ".repeat(width - length - left)
    )
}

/// The chart of changes: one pair of bars per version, oldest on the left.
/// Lines added go up in green, lines removed go down in red. Below the bars
/// are the version names and the dates.
pub fn chart_lines(history: &History, place: &ChartPlace, height: u16) -> Vec<Line<'static>> {
    let (max_added, max_removed) = chart_scale(history);
    let total = history.entries.len();
    let slot = place.slot as usize;
    let scale_width = place.gutter.saturating_sub(2) as usize;

    // Rows for the bars, without the names and the dates.
    let rows = (height as usize).saturating_sub(2);
    if rows < 3 || total == 0 {
        return vec![];
    }
    // One row is the zero line. The rest is shared by how large the added
    // and the removed sides are.
    let free = rows - 1;
    let down = if max_removed == 0 {
        0
    } else if max_added == 0 {
        free
    } else {
        ((free * max_removed + (max_added + max_removed) / 2) / (max_added + max_removed))
            .clamp(1, free - 1)
    };
    let up = free - down;

    // The versions shown, as indexes into `entries`, oldest first.
    let shown: Vec<usize> = (place.first..place.first + place.count)
        .filter_map(|position| total.checked_sub(position + 1))
        .collect();
    let selected = history.state.selected();
    let axis = Style::default().fg(Color::DarkGray);

    let mut lines = vec![];
    for row in 0..rows {
        let (scale, mark) = if row == up {
            (String::from("0"), "┼")
        } else if row == 0 {
            (format!("+{max_added}"), "┤")
        } else if row == rows - 1 && down > 0 {
            (format!("-{max_removed}"), "┤")
        } else {
            (String::new(), "│")
        };
        let mut spans = vec![Span::styled(format!("{scale:>scale_width$} {mark}"), axis)];

        for &index in &shown {
            let (added, removed) = history.stats[index].unwrap_or((0, 0));
            let is_selected = selected == Some(index);

            let (text, style) = if row == up {
                ("─".repeat(slot), axis)
            } else if row < up && bar_rows(added, max_added, up) >= up - row {
                (
                    centered("██", slot),
                    Style::default().fg(if is_selected {
                        Color::LightGreen
                    } else {
                        Color::Green
                    }),
                )
            } else if row > up && bar_rows(removed, max_removed, down) >= row - up {
                (
                    centered("██", slot),
                    Style::default().fg(if is_selected {
                        Color::LightRed
                    } else {
                        Color::Red
                    }),
                )
            } else {
                (" ".repeat(slot), Style::default())
            };
            spans.push(Span::styled(text, style));
        }
        lines.push(Line::from(spans));
    }

    let gutter = " ".repeat(place.gutter as usize);
    let mut names = vec![Span::raw(gutter.clone())];
    let mut dates = vec![Span::raw(gutter)];
    for &index in &shown {
        let entry = &history.entries[index];
        if selected == Some(index) {
            names.push(Span::styled(
                centered(&format!("[{}]", entry.label), slot),
                Style::default().fg(Color::LightYellow).bold(),
            ));
        } else {
            names.push(Span::styled(
                centered(&entry.label, slot),
                Style::default().fg(if entry.is_current {
                    Color::LightGreen
                } else {
                    Color::LightCyan
                }),
            ));
        }
        // "22 Dec" out of "22 Dec 2026 13:41".
        let date: String = entry.date.chars().take(6).collect();
        dates.push(Span::styled(centered(&date, slot), axis));
    }
    lines.push(Line::from(names));
    lines.push(Line::from(dates));
    lines
}

fn border(focused: bool) -> Style {
    Style::default().fg(if focused {
        Color::LightRed
    } else {
        Color::Gray
    })
}

fn render_versions(history: &mut History, f: &mut Frame, area: Rect) {
    let last = history.entries.len().saturating_sub(1);
    let items: Vec<ListItem> = history
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| version_item(entry, history.stats[index], index == last))
        .collect();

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

fn render_chart(history: &mut History, f: &mut Frame, area: Rect) {
    let total = history.entries.len();
    let block = Block::default()
        .title(
            Line::from(" Changes per version ")
                .left_aligned()
                .fg(Color::Yellow),
        )
        .title(
            Line::from(vec![
                Span::styled(" ██ added", Style::default().fg(Color::Green)),
                Span::styled("  ██ removed ", Style::default().fg(Color::Red)),
            ])
            .right_aligned(),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Gray))
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);

    let place = chart_place(history, inner, inner.width);
    let block = if place.count < total {
        block.title_bottom(
            Line::from(format!(
                " versions {}-{} of {total} ",
                place.first + 1,
                place.first + place.count
            ))
            .right_aligned()
            .fg(Color::DarkGray),
        )
    } else {
        block
    };
    f.render_widget(block, area);

    f.render_widget(
        Paragraph::new(chart_lines(history, &place, inner.height)),
        inner,
    );
    history.chart = place;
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

/// The details of the selected version as lines: the name of each fact in
/// colour, then its text. A text too long for `width` columns, such as a
/// long identity, goes on under itself so that nothing is cut off.
pub fn details_lines(entry: &HistoryEntry, width: usize) -> Vec<Line<'static>> {
    let name_width = entry
        .details
        .iter()
        .map(|(name, _)| name.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let room = width.saturating_sub(name_width).max(10);

    let mut lines = vec![];
    for (name, text) in &entry.details {
        // Who did it is what one looks for first.
        let style = if name == "Changed by" {
            Style::default().fg(Color::LightMagenta).bold()
        } else {
            Style::default().fg(Color::Gray)
        };
        let characters: Vec<char> = text.chars().collect();
        for (index, part) in characters.chunks(room).enumerate() {
            let start = if index == 0 {
                format!("{:<name_width$}", format!("{name}:"))
            } else {
                " ".repeat(name_width)
            };
            lines.push(Line::from(vec![
                Span::styled(start, Style::default().fg(Color::LightYellow)),
                Span::styled(part.iter().collect::<String>(), style),
            ]));
        }
        if characters.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("{name}:"),
                Style::default().fg(Color::LightYellow),
            )));
        }
    }
    lines
}

fn render_details(history: &History, f: &mut Frame, area: Rect) {
    let Some(entry) = history.selected() else {
        return;
    };
    let block = Block::default()
        .title(
            Line::from(format!(" Details of {} ", entry.label))
                .left_aligned()
                .fg(Color::Yellow),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Gray))
        .padding(Padding::horizontal(1));
    let width = block.inner(area).width as usize;
    f.render_widget(
        Paragraph::new(details_lines(entry, width)).block(block),
        area,
    );
}

/// How tall the chart and the details panel are on a panel of this height.
/// Zero for one that is hidden, has nothing to show, or does not fit.
///
/// The changes always keep some rows. When both do not fit, the details stay
/// and the chart goes; `i` hides the details to get the chart back.
pub fn panel_heights(history: &History, available: u16, width: u16) -> (u16, u16) {
    // Inside the border and its padding.
    let inner = width.saturating_sub(4) as usize;
    let rows = history
        .selected()
        .map(|entry| details_lines(entry, inner).len() as u16)
        .unwrap_or(0);
    let details = if history.show_details && rows > 0 && available >= rows + 2 + 6 {
        rows + 2
    } else {
        0
    };

    let chart = if !history.show_chart || history.entries.len() < 2 {
        0
    } else {
        match available - details {
            0..=15 => 0,
            16..=25 => 9,
            _ => 12,
        }
    };
    (chart, details)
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
                " j/k h/l: move  d: view  g: chart  i: details  y/c: copy  z: copy view  m: mouse  Esc: close ",
            )
            .right_aligned()
            .fg(Color::LightCyan),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Gray));
    let inner = frame.inner(area);
    f.render_widget(frame, area);

    let [list_area, right_area] =
        Layout::horizontal([Constraint::Length(38), Constraint::Min(20)]).areas(inner);
    let (chart_height, details_height) =
        panel_heights(history, right_area.height, right_area.width);
    let [chart_area, details_area, content_area] = Layout::vertical([
        Constraint::Length(chart_height),
        Constraint::Length(details_height),
        Constraint::Min(0),
    ])
    .areas(right_area);

    // Remembered for the mouse.
    history.list_area = list_area;
    history.content_area = content_area;
    history.chart = ChartPlace::default();

    render_versions(history, f, list_area);
    if chart_area.height > 0 {
        render_chart(history, f, chart_area);
    }
    if details_area.height > 0 {
        render_details(history, f, details_area);
    }
    render_content(history, f, content_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Service;

    fn text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    fn entry(label: &str, value: &str, is_current: bool) -> HistoryEntry {
        HistoryEntry {
            label: label.to_string(),
            date: format!("0{} Dec 2026 10:00", &label[1..]),
            user: None,
            tags: vec![],
            is_current,
            details: vec![],
            value: Ok(value.to_string()),
        }
    }

    /// v2 added four lines, v3 changed two of them, v4 removed one.
    fn history() -> History {
        History::new(
            Service::ParameterStore,
            "/app",
            vec![
                entry("v4", "a\nB\nC\nd", true),
                entry("v3", "a\nB\nC\nd\ne", false),
                entry("v2", "a\nb\nc\nd\ne", false),
                entry("v1", "a", false),
            ],
        )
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

    #[test]
    fn bars_are_scaled_and_a_small_change_is_still_drawn() {
        assert_eq!(bar_rows(12, 12, 4), 4);
        assert_eq!(bar_rows(6, 12, 4), 2);
        assert_eq!(bar_rows(1, 100, 4), 1);
        assert_eq!(bar_rows(0, 12, 4), 0);
        assert_eq!(bar_rows(5, 0, 4), 0);
    }

    #[test]
    fn the_chart_draws_added_up_and_removed_down() {
        let history = history();
        assert_eq!(
            history.stats,
            vec![Some((0, 1)), Some((2, 2)), Some((4, 0)), None]
        );
        let place = chart_place(&history, Rect::new(0, 0, 60, 9), 60);
        assert_eq!(
            (place.gutter, place.slot, place.first, place.count),
            (4, 7, 0, 4)
        );

        let lines: Vec<String> = chart_lines(&history, &place, 9).iter().map(text).collect();
        assert_eq!(
            lines,
            vec![
                "+4 ┤         ██                 ",
                "   │         ██                 ",
                "   │         ██     ██          ",
                "   │         ██     ██          ",
                " 0 ┼────────────────────────────",
                "   │                ██     ██   ",
                "-2 ┤                ██          ",
                "      v1     v2     v3    [v4]  ",
                "    01 Dec 02 Dec 03 Dec 04 Dec ",
            ]
        );
    }

    #[test]
    fn the_selected_version_is_brighter_and_in_brackets() {
        let mut history = history();
        history.select(1); // v3
        let place = chart_place(&history, Rect::new(0, 0, 60, 9), 60);
        let lines = chart_lines(&history, &place, 9);
        assert!(text(&lines[7]).contains("[v3]"));
        // Row 2: the scale, then v1, v2, v3, v4.
        assert_eq!(lines[2].spans[2].style.fg, Some(Color::Green));
        assert_eq!(lines[2].spans[3].style.fg, Some(Color::LightGreen));
        assert_eq!(lines[5].spans[3].style.fg, Some(Color::LightRed));
    }

    #[test]
    fn a_narrow_chart_shows_the_versions_around_the_selected_one() {
        let mut history = history();
        // Room for two versions: 4 for the scale and 7 for each.
        let place = chart_place(&history, Rect::new(0, 0, 20, 9), 20);
        assert_eq!((place.first, place.count), (2, 2)); // v3 and v4

        history.select(3); // v1, the oldest
        let place = chart_place(&history, Rect::new(0, 0, 20, 9), 20);
        assert_eq!((place.first, place.count), (0, 2));
        let lines = chart_lines(&history, &place, 9);
        assert_eq!(text(&lines[7]), "     [v1]    v2   ");
    }

    #[test]
    fn a_history_with_only_added_lines_has_no_lower_half() {
        let history = History::new(
            Service::ParameterStore,
            "/app",
            vec![entry("v2", "a\nb", true), entry("v1", "a", false)],
        );
        let place = chart_place(&history, Rect::new(0, 0, 40, 6), 40);
        let lines: Vec<String> = chart_lines(&history, &place, 6).iter().map(text).collect();
        assert_eq!(lines[3], " 0 ┼──────────────");
        assert!(!lines.iter().any(|line| line.contains("-0")));
    }

    #[test]
    fn the_chart_is_left_out_when_hidden_or_when_there_is_no_room() {
        let mut history = history();
        assert_eq!(panel_heights(&history, 28, 90), (12, 0));
        assert_eq!(panel_heights(&history, 19, 90), (9, 0));
        assert_eq!(panel_heights(&history, 12, 90), (0, 0));
        history.show_chart = false;
        assert_eq!(panel_heights(&history, 28, 90), (0, 0));

        let single = History::new(Service::ParameterStore, "/a", vec![entry("v1", "a", true)]);
        assert_eq!(panel_heights(&single, 28, 90), (0, 0));
    }

    fn with_details(mut history: History) -> History {
        for entry in &mut history.entries {
            entry.details = vec![
                ("Changed by".into(), "alice (IAM user)".into()),
                ("Identity".into(), "arn:aws:iam::1:user/alice".into()),
                ("Changed on".into(), "Fri, 04 Dec 2026 10:00:00 UTC".into()),
                ("Version".into(), "4".into()),
            ];
        }
        history
    }

    #[test]
    fn details_are_listed_with_aligned_names() {
        let history = with_details(history());
        let lines: Vec<String> = details_lines(&history.entries[0], 80)
            .iter()
            .map(text)
            .collect();
        assert_eq!(
            lines,
            vec![
                "Changed by: alice (IAM user)",
                "Identity:   arn:aws:iam::1:user/alice",
                "Changed on: Fri, 04 Dec 2026 10:00:00 UTC",
                "Version:    4",
            ]
        );
    }

    #[test]
    fn a_long_identity_continues_on_the_next_line() {
        let history = with_details(history());
        // 12 columns for the name, 13 for the text.
        let lines: Vec<String> = details_lines(&history.entries[0], 25)
            .iter()
            .map(text)
            .collect();
        let at = lines
            .iter()
            .position(|line| line.starts_with("Identity:"))
            .unwrap();
        assert_eq!(
            &lines[at..at + 2],
            ["Identity:   arn:aws:iam::", "            1:user/alice"]
        );
        // The panel grows with it.
        assert!(panel_heights(&history, 40, 29).1 > panel_heights(&history, 40, 90).1);
    }

    #[test]
    fn details_keep_their_place_before_the_chart_on_a_small_screen() {
        let mut history = with_details(history());
        // Four facts and the border.
        assert_eq!(panel_heights(&history, 34, 90), (12, 6));
        assert_eq!(panel_heights(&history, 24, 90), (9, 6));
        // Not both: the details stay.
        assert_eq!(panel_heights(&history, 18, 90), (0, 6));
        // Too small for either.
        assert_eq!(panel_heights(&history, 10, 90), (0, 0));

        history.show_details = false;
        assert_eq!(panel_heights(&history, 18, 90), (9, 0));
    }

    #[test]
    fn the_version_list_is_a_timeline_with_change_counts() {
        let history = history();
        let lines = |index: usize, oldest: bool| {
            let item = version_item(&history.entries[index], history.stats[index], oldest);
            let mut buffer = Buffer::empty(Rect::new(0, 0, 34, 2));
            Widget::render(List::new(vec![item]), buffer.area, &mut buffer);
            (0..2)
                .map(|y| {
                    (0..34)
                        .map(|x| buffer[(x, y)].symbol().to_string())
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            lines(0, false),
            vec!["● v4  current  +0 -1", "│ 04 Dec 2026 10:00"]
        );
        assert_eq!(lines(1, false), vec!["○ v3  +2 -2", "│ 03 Dec 2026 10:00"]);
        assert_eq!(lines(3, true), vec!["○ v1  first", "  01 Dec 2026 10:00"]);
    }
}
