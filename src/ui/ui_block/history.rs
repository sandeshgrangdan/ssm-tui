use crate::app::{
    history::{diff_stats, ChartPlace, DiffLine, History, HistoryEntry, HistoryView},
    App,
};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Padding, Paragraph, Wrap},
};

use super::{
    help::HELP_HINT,
    matches::{find_places, mark_places, title_beside},
    status::{cut_line, fit_hint, wrap_text, SELECTED_BAND},
    wrap::{part_of, text_of, wrap_line, wrap_lines, wrap_ranges},
};

/// Two rows per version, drawn as a timeline: a dot with the name, labels
/// and how much the version changed, then when and by whom.
fn version_item(
    entry: &HistoryEntry,
    stats: Option<(usize, usize)>,
    is_oldest: bool,
    selected: bool,
    width: usize,
) -> ListItem<'static> {
    // Dark grey text would be lost on the band of the selected row.
    let dim = Style::default().fg(if selected {
        Color::Gray
    } else {
        Color::DarkGray
    });
    let mut first = vec![
        if entry.is_current {
            Span::styled("● ", Style::default().fg(Color::LightGreen))
        } else {
            Span::styled("○ ", dim)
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
                Style::default().fg(Color::LightGreen),
            ));
            first.push(Span::styled(
                format!(" -{removed}"),
                Style::default().fg(Color::LightRed),
            ));
        }
        None if is_oldest => {
            first.push(Span::styled("  first", dim));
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

    // A row that is too long ends with "…", so that one sees that it goes
    // on: the whole name is in the details panel.
    ListItem::new(vec![
        cut_line(Line::from(first), width),
        cut_line(
            Line::from(vec![
                // The line that joins a version to the one before it.
                Span::styled(if is_oldest { "  " } else { "│ " }, dim),
                Span::styled(second, dim),
            ]),
            width,
        ),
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

/// The title of the version list. With a filter on it says what the
/// versions in the list changed and how many of all they are; a long
/// filter text is cut so that the numbers stay.
pub fn versions_title(history: &History, room: usize) -> String {
    let Some(full) = history.filter_title() else {
        return format!(" Versions [{}] ", history.entries.len());
    };
    let full = format!(" {full} ");
    let width = |text: &str| Line::from(text).width();
    if width(&full) <= room {
        return full;
    }
    let text = history.filter_text();
    let rest = width(&full) - width(text);
    let kept = cut_line(
        Line::from(text.to_string()),
        room.saturating_sub(rest).max(2),
    );
    format!(" {} ", history.filter_title_with(&kept.to_string()))
}

/// The field for the filter text, above the version list while it is open.
fn render_filter(history: &History, f: &mut Frame, area: Rect) {
    let room = area.width.saturating_sub(6) as usize;
    // The end of a long text stays in sight: the cursor is there.
    let typed = &history.filter.input;
    let skip = typed.chars().count().saturating_sub(room);
    let shown: String = typed.chars().skip(skip).collect();
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::Green)),
            Span::raw(shown),
        ]))
        .block(
            Block::default()
                .title(" Versions that changed the text ")
                .title_style(Style::default().fg(Color::Yellow))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(border(true))
                .padding(Padding::horizontal(1)),
        ),
        area,
    );
    let cursor = history.filter.character_index.saturating_sub(skip) as u16;
    f.set_cursor_position(Position::new(area.x + 4 + cursor, area.y + 1));
}

fn render_versions(history: &mut History, f: &mut Frame, area: Rect) {
    let selected = history.state.selected();
    // Inside the border, and beside the mark of the selected row.
    let width = area.width.saturating_sub(3) as usize;
    let items: Vec<ListItem> = history
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            version_item(
                entry,
                history.stats[index],
                history.is_oldest(index),
                selected == Some(index),
                width,
            )
        })
        .collect();

    let title = versions_title(history, area.width.saturating_sub(2) as usize);
    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(border(!history.focus_content && !history.filter_open)),
        )
        .highlight_style(Style::default().bg(SELECTED_BAND).bold())
        .highlight_symbol(">");

    f.render_stateful_widget(list, area, &mut history.state);
}

fn render_chart(history: &mut History, f: &mut Frame, area: Rect) {
    let total = history.entries.len();
    let title = Line::from(" Changes per version ")
        .left_aligned()
        .fg(Color::Yellow);
    let legend = Line::from(vec![
        Span::styled(" ██ added", Style::default().fg(Color::Green)),
        Span::styled("  ██ removed ", Style::default().fg(Color::Red)),
    ])
    .right_aligned();
    // A narrow panel has no room for both. The legend goes: the chart
    // says the same with its colours and its + and - on the left.
    let legend_fits = title.width() + legend.width() + 3 <= area.width as usize;
    let mut block = Block::default().title(title);
    if legend_fits {
        block = block.title(legend);
    }
    let block = block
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

/// The lines of the changes panel as rows of `width` columns. Every line
/// starts with two columns for its sign, `+` or `-`; the rows that a long
/// line goes on in stay clear of those two columns, so that the signs can
/// be read from top to bottom.
pub fn content_rows(lines: &[Line<'static>], width: usize) -> Vec<Line<'static>> {
    const SIGN: usize = 2;
    if width <= SIGN * 2 {
        return wrap_lines(lines, width);
    }
    let mut rows = vec![];
    for line in lines {
        let text = text_of(line);
        // The sign and its space are one column each.
        let sign = text
            .char_indices()
            .nth(SIGN)
            .map_or(text.len(), |(at, _)| at);
        let rest = part_of(line, &(sign..text.len()));
        for (index, row) in wrap_line(&rest, width - SIGN).into_iter().enumerate() {
            let mut spans = if index == 0 {
                part_of(line, &(0..sign)).spans
            } else {
                vec![Span::raw(" ".repeat(SIGN))]
            };
            spans.extend(row.spans);
            rows.push(Line::from(spans));
        }
    }
    rows
}

fn render_content(history: &History, f: &mut Frame, area: Rect) {
    let (added, removed) = diff_stats(&history.content);
    let counts = (history.view != HistoryView::Value && (added, removed) != (0, 0)).then(|| {
        Line::from(vec![
            Span::styled(format!(" +{added}"), Style::default().fg(Color::LightGreen)),
            Span::styled(
                format!(" -{removed} "),
                Style::default().fg(Color::LightRed),
            ),
        ])
        .right_aligned()
    });
    // A long title is cut, so that the counts beside it stay whole.
    let beside: Vec<&Line> = counts.iter().collect();
    let room = area.width.saturating_sub(1);
    // On a narrow panel the first word of the label says enough:
    // "Changes: v2 → v3". The versions are what one reads there.
    let label = history.view.label();
    let full = Line::from(format!(" {label}: {}", history.title));
    let taken: usize = beside.iter().map(|line| line.width() + 1).sum();
    let fits = full.width() + taken + 2 <= room as usize;
    let short = label.split(' ').next().unwrap_or(label);
    let mut title = if fits {
        full.left_aligned()
    } else {
        title_beside(
            Line::from(format!(" {short}: {}", history.title)),
            room,
            &beside,
        )
    };
    title.push_span(" ");
    let mut block = Block::default()
        .title(title.fg(Color::Yellow))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border(history.focus_content))
        .padding(Padding::horizontal(1));
    if let Some(counts) = counts {
        block = block.title(counts);
    }

    let inner = block.inner(area);
    f.render_widget(block, area);

    // A note stays at the top while the text below it scrolls. It gets the
    // rows that it needs and an empty one under it, at least two as it
    // always had, and never the whole panel.
    let note_height = history.note.as_ref().map_or(0, |note| {
        let rows = wrap_text(note, inner.width as usize).len() as u16;
        (rows + 1).clamp(2, (inner.height / 2).max(2))
    });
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

    // With a filter on, the text that it looks for stands out in the lines.
    let lines = content_lines(&history.content);
    let places = find_places(&lines, 0, history.filter_text());
    let rows = content_rows(&mark_places(lines, &places, None), text_area.width as usize);
    f.render_widget(
        Paragraph::new(rows)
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
        if text.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("{name}:"),
                Style::default().fg(Color::LightYellow),
            )));
            continue;
        }
        for (index, part) in wrap_ranges(text, room).into_iter().enumerate() {
            let start = if index == 0 {
                format!("{:<name_width$}", format!("{name}:"))
            } else {
                " ".repeat(name_width)
            };
            lines.push(Line::from(vec![
                Span::styled(start, Style::default().fg(Color::LightYellow)),
                Span::styled(text[part].trim_end().to_string(), style),
            ]));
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

/// The keys on the bottom border, from the full line to the shortest. What a
/// short one leaves out is on the help page, and `?` is in the top corner.
const KEYS: [&str; 8] = [
    " j/k h/l: move  /: find  d: view  g: chart  i: details  y/c: copy  z: copy view  R: restore  m: mouse  Esc: close ",
    " j/k h/l: move  /: find  d: view  g: chart  i: details  y/c: copy  z: copy view  R: restore  Esc: close ",
    " j/k h/l: move  /: find  d: view  g: chart  i: details  y/c: copy  R: restore  Esc: close ",
    " j/k h/l: move  /: find  d: view  g: chart  y/c: copy  R: restore  Esc: close ",
    " j/k: move  /: find  d: view  y/c: copy  R: restore  Esc: close ",
    " j/k: move  /: find  d: view  R: restore  Esc: close ",
    " j/k: move  d: view  R: restore  Esc: close ",
    " j/k: move  d: view  Esc: close ",
];

/// The same in read-only mode, where nothing can be restored.
const READ_ONLY_KEYS: [&str; 5] = [
    " j/k h/l: move  /: find  d: view  g: chart  i: details  y/c: copy  z: copy view  m: mouse  Esc: close ",
    " j/k h/l: move  /: find  d: view  g: chart  i: details  y/c: copy  z: copy view  Esc: close ",
    " j/k h/l: move  /: find  d: view  g: chart  y/c: copy  Esc: close ",
    " j/k: move  /: find  d: view  Esc: close ",
    " j/k: move  d: view  Esc: close ",
];

/// While the field for the filter text is open: every letter is text.
const FILTER_KEYS: [&str; 3] = [
    " Type a text, for example a key · ↓/↑: move · Enter: keep the filter · Esc: all versions ",
    " Type a text · ↓/↑: move · Enter: keep · Esc: all versions ",
    " Enter: keep · Esc: all versions ",
];

/// The line of keys for the state the view is in. With a filter on, Esc
/// takes the filter off before it closes the view, and the line says so.
pub fn footer(history: &History, read_only: bool, room: usize) -> String {
    if history.filter_open {
        return fit_hint(&FILTER_KEYS, room).to_string();
    }
    let keys: &[&str] = if read_only { &READ_ONLY_KEYS } else { &KEYS };
    if history.filter_text().is_empty() {
        return fit_hint(keys, room).to_string();
    }
    let filtered: Vec<String> = keys
        .iter()
        .map(|line| line.replace("Esc: close", "Esc: all versions"))
        .collect();
    let filtered: Vec<&str> = filtered.iter().map(String::as_str).collect();
    fit_hint(&filtered, room).to_string()
}

pub fn render(app: &mut App, f: &mut Frame) {
    let read_only = app.session.read_only;
    let Some(history) = app.history.as_mut() else {
        return;
    };

    // The whole screen: a piece of the page beside the view would only be
    // in the way.
    let area = f.area();
    f.render_widget(Clear, area);

    let title = format!(
        " + History - {} - {} ",
        history.service.label(),
        history.name
    );
    // The top border between its corners. A long name comes first: the hint
    // is left out when both do not fit.
    let room = area.width.saturating_sub(2) as usize;
    let hint_fits = Line::from(title.as_str()).width() + HELP_HINT.len() <= room;

    let mut frame = Block::default()
        .title(title)
        .title_style(Style::default().bold().fg(Color::Gray))
        .title_bottom(
            Line::from(footer(history, read_only, room))
                .right_aligned()
                .fg(Color::LightCyan),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Gray));
    // In the corner and not with the keys below: that line is full, and a
    // longer one would be cut on a screen of 110 columns.
    if hint_fits {
        frame = frame.title_top(Line::from(HELP_HINT).right_aligned().fg(Color::LightCyan));
    }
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

    // The field for the filter text takes the top of the version column.
    let filter_height = if history.filter_open { 3 } else { 0 };
    let [filter_area, list_area] =
        Layout::vertical([Constraint::Length(filter_height), Constraint::Min(0)]).areas(list_area);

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
    // Last, so that the cursor is the one of the field.
    if history.filter_open {
        render_filter(history, f, filter_area);
    }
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
            id: String::new(),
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
            let item = version_item(
                &history.entries[index],
                history.stats[index],
                oldest,
                false,
                34,
            );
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

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        use ratatui::{backend::TestBackend, Terminal};

        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| crate::ui::render(app, f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_key_that_restores_is_on_the_bottom_line_at_every_size() {
        for (width, height) in [(80, 24), (100, 30), (130, 34)] {
            let mut app = App::new(crate::app::Args::default());
            app.history = Some(history());
            let text = screen(&mut app, width, height);
            assert!(text.contains("R: restore  "), "{text}");
            assert!(text.contains("Esc: close ╯"), "{text}");

            // Not in read-only mode, where nothing can be restored.
            app.session.read_only = true;
            let text = screen(&mut app, width, height);
            assert!(!text.contains("restore"), "{text}");
            assert!(text.contains("Esc: close ╯"), "{text}");
        }
    }

    #[test]
    fn the_review_of_a_restore_lies_over_the_history_view() {
        use crate::app::save::{fake, Review};

        for (width, height) in [(80, 24), (100, 30), (130, 34)] {
            let mut app = App::new(crate::app::Args::default());
            app.history = Some(history());
            let mut input = fake::edit(
                &fake::FakeAws::holding("A=1\nB=3", 3),
                "/dev/shop/env",
                "A=1\nB=3",
                3,
                "A=1\nB=2",
            );
            input.label = String::from("Restore version 2");
            app.review = Some(Review::new(input));
            let text = screen(&mut app, width, height);
            assert!(text.contains("Save /dev/shop/env? "), "{text}");
            assert!(text.contains(" Restore version 2 "), "{text}");
            assert!(text.contains("- B=3") && text.contains("+ B=2"), "{text}");
            assert!(
                text.contains("Enter: save · Ctrl-e: edit again · Esc: discard"),
                "{text}"
            );
        }
    }
}
