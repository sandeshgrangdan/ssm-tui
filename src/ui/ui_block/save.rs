//! The review box, the conflict box and the question before a text is
//! thrown away.

use layout::Flex;
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

use super::{
    status::{clear_with_air, cut_line, fit_hint, prod_tag, wrap_text},
    wrap::wrap_ranges,
};
use crate::app::{
    history::DiffLine,
    save::{Conflict, ConflictView, Review, WARNINGS_SHOWN},
    secrets::form::visible_window,
    App,
};

/// The rows that the changes get at least, however much stands above them.
const DIFF_ROWS: usize = 3;

/// A comparison as rows of at most `width` columns, in the look of the
/// history view: `+` added, `-` removed. A long line goes on in the next
/// row, so that the number of rows is known and the end can be reached.
pub fn diff_rows(diff: &[DiffLine], width: usize) -> Vec<Line<'static>> {
    let room = width.saturating_sub(2).max(1);
    let mut rows = vec![];
    for line in diff {
        let (mark, text, style) = match line {
            DiffLine::Same(text) => ("  ", text, Style::default()),
            DiffLine::Added(text) => ("+ ", text, Style::default().fg(Color::LightGreen)),
            DiffLine::Removed(text) => ("- ", text, Style::default().fg(Color::LightRed)),
        };

        // A tab or another control character would not be one column.
        let text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        // Broken at a space or after a sign such as / or =, and inside a
        // word only when the word is longer than a row.
        let pieces: Vec<&str> = wrap_ranges(&text, room)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        for (index, piece) in pieces.into_iter().enumerate() {
            let mark = if index == 0 { mark } else { "  " };
            rows.push(Line::from(Span::styled(format!("{mark}{piece}"), style)));
        }
    }
    rows
}

/// The box of a save in the middle of the screen: as wide as the screen
/// allows up to 110 columns, and as high as its text needs.
fn box_area(screen: Rect, rows: usize) -> Rect {
    let width = screen.width.saturating_sub(4).min(110);
    let height = (rows as u16 + 2).min(screen.height.saturating_sub(2));
    let [area] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(screen);
    let [area] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    area
}

/// The line between the top of a box and the changes. It says which part
/// of the changes is on screen when not all of them fit.
fn changes_rule(
    heading: &str,
    first: usize,
    shown: usize,
    total: usize,
    width: usize,
) -> Line<'static> {
    let text = if total > shown {
        let last = (first + shown).min(total);
        let more = if last < total { " · ↓ more" } else { "" };
        format!("── {heading} · rows {}-{last} of {total}{more} ", first + 1)
    } else {
        format!("── {heading} ")
    };
    let fill = width.saturating_sub(Line::from(text.as_str()).width());
    cut_line(
        Line::from(Span::styled(
            format!("{text}{}", "─".repeat(fill)),
            Style::default().fg(Color::DarkGray),
        )),
        width,
    )
}

/// Draws the rule and the changes under it, and returns how far they can
/// be scrolled.
fn render_changes(
    f: &mut Frame,
    area: Rect,
    heading: &str,
    diff: &[DiffLine],
    scroll: usize,
) -> usize {
    let width = area.width as usize;
    let rows = diff_rows(diff, width);
    let total = rows.len();
    let shown = (area.height as usize).saturating_sub(1);
    let max_scroll = total.saturating_sub(shown);
    let first = scroll.min(max_scroll);

    let mut text = vec![changes_rule(heading, first, shown, total, width)];
    if rows.is_empty() {
        text.push(Line::from(Span::styled(
            "  The two texts are the same.",
            Style::default().fg(Color::DarkGray),
        )));
    }
    text.extend(rows.into_iter().skip(first).take(shown));
    f.render_widget(
        Paragraph::new(text).style(Style::default().fg(Color::Gray)),
        area,
    );
    max_scroll
}

/// A text as coloured rows of at most `width` columns, at most `most` rows.
fn wrapped(text: &str, width: usize, most: usize, style: Style) -> Vec<Line<'static>> {
    let mut rows = wrap_text(text, width);
    if rows.len() > most {
        rows.truncate(most);
        if let Some(last) = rows.last_mut() {
            let kept: String = last.chars().take(width.saturating_sub(1)).collect();
            *last = format!("{kept}…");
        }
    }
    rows.into_iter()
        .map(|row| Line::from(Span::styled(row, style)))
        .collect()
}

/// The name for a title of `room` columns. A name that is too long keeps
/// its end, which says the most.
pub fn title_name(name: &str, room: usize) -> (String, bool) {
    let length = name.chars().count();
    if length <= room {
        return (name.to_string(), false);
    }
    let kept: String = name
        .chars()
        .skip(length - room.saturating_sub(1).min(length))
        .collect();
    (format!("…{kept}"), true)
}

/// How much room each part above the changes gets, in rows.
#[derive(Clone, Copy)]
struct HeadRoom {
    failure: usize,
    note: usize,
    name: usize,
    warnings: usize,
}

/// From all the room to the least. On a small screen the parts shrink in
/// this order, so that none of them pushes another out of the box: the
/// failure, the note, the summary and the first warning are always there.
const HEAD_ROOM: [HeadRoom; 5] = [
    HeadRoom {
        failure: 4,
        note: 3,
        name: 8,
        warnings: WARNINGS_SHOWN,
    },
    HeadRoom {
        failure: 4,
        note: 3,
        name: 8,
        warnings: 2,
    },
    HeadRoom {
        failure: 3,
        note: 2,
        name: 4,
        warnings: 1,
    },
    HeadRoom {
        failure: 2,
        note: 1,
        name: 3,
        warnings: 1,
    },
    HeadRoom {
        failure: 2,
        note: 1,
        name: 1,
        warnings: 1,
    },
];

/// What stands above the changes in the review box, in at most `rows` rows
/// where that can be done.
fn review_head(review: &Review, name_cut: bool, width: usize, rows: usize) -> Vec<Line<'static>> {
    let mut head = vec![];
    for room in HEAD_ROOM {
        head = review_head_in(review, name_cut, width, room);
        if head.len() <= rows {
            break;
        }
    }
    head
}

fn review_head_in(
    review: &Review,
    name_cut: bool,
    width: usize,
    room: HeadRoom,
) -> Vec<Line<'static>> {
    let mut head = vec![];
    let red = Style::default().fg(Color::LightRed).bold();
    let yellow = Style::default().fg(Color::Yellow);

    if let Some(failure) = &review.failure {
        head.extend(wrapped(failure, width, room.failure, red));
    }
    if let Some(note) = &review.note {
        head.extend(wrapped(
            note,
            width,
            room.note,
            Style::default().fg(Color::LightMagenta).bold(),
        ));
    }
    // The whole name is on screen when it has to be typed.
    if name_cut {
        head.push(Line::from(Span::styled(
            "The whole name:",
            Style::default().fg(Color::LightYellow),
        )));
        head.extend(wrapped(
            &review.input.name,
            width,
            room.name,
            Style::default().fg(Color::White),
        ));
    }

    let (added, removed) = review.line_counts();
    let size_style = if review.over_limit() {
        red
    } else {
        Style::default().fg(Color::Gray)
    };
    head.push(cut_line(
        Line::from(vec![
            Span::styled(format!("+{added}"), Style::default().fg(Color::LightGreen)),
            Span::styled(format!(" -{removed}"), Style::default().fg(Color::LightRed)),
            Span::raw(" lines · "),
            Span::styled(review.size_text(), size_style),
            Span::styled(
                if review.over_limit() {
                    " · too large"
                } else {
                    ""
                },
                red,
            ),
        ]),
        width,
    ));
    if review.as_written {
        head.push(cut_line(
            Line::from(Span::styled(
                "Only the layout or how a number is written changes: shown as saved.",
                yellow,
            )),
            width,
        ));
    }

    let warnings = review.shown_warnings();
    for warning in warnings.iter().take(room.warnings) {
        head.push(cut_line(
            Line::from(Span::styled(format!("! {warning}"), yellow)),
            width,
        ));
    }
    if warnings.len() > room.warnings {
        head.push(Line::from(Span::styled(
            format!("  and {} more", warnings.len() - room.warnings),
            yellow,
        )));
    }

    if let Some((old, new)) = review.description_change() {
        let shown = |text: &str| {
            if text.is_empty() {
                String::from("(none)")
            } else {
                format!("\"{text}\"")
            }
        };
        head.push(cut_line(
            Line::from(vec![
                Span::styled("Description: ", Style::default().fg(Color::LightYellow)),
                Span::styled(shown(old), Style::default().fg(Color::LightRed)),
                Span::raw(" → "),
                Span::styled(shown(new), Style::default().fg(Color::LightGreen)),
            ]),
            width,
        ));
    }
    head
}

const NAME_PROMPT: &str = "Type the name to save: ";

/// What the box knows about the keys that work in it.
#[derive(Clone, Copy)]
struct Keys {
    /// Is Ctrl-e taken? A key that is refused is not offered.
    edit: bool,
    /// What to do where the advice would name Ctrl-e.
    instead: &'static str,
}

/// The heading of the changes, with a word about hidden values.
fn changes_heading(heading: &str, hidden: bool) -> String {
    if hidden {
        format!("{heading} · the values are hidden")
    } else {
        heading.to_string()
    }
}

/// The part of a key line about `v`. Where a name is typed, v is a letter
/// of the name and Ctrl-v shows the values.
fn values_hint(review: &Review) -> &'static str {
    match (
        review.values_hidden,
        review.conflict.is_none() && review.needs_name(),
    ) {
        (None, _) => "",
        (Some(true), false) => "v: show values · ",
        (Some(false), false) => "v: hide values · ",
        (Some(true), true) => "Ctrl-v: show values · ",
        (Some(false), true) => "Ctrl-v: hide values · ",
    }
}

fn render_review(review: &mut Review, keys: Keys, f: &mut Frame) {
    let screen = f.area();
    let width = box_area(screen, 0).width.saturating_sub(4) as usize;

    // The title: the question, the PROD tag and, on the right, what kind of
    // save this is.
    let production = review.input.production;
    let label = format!(" {} ", review.input.label);
    let fixed = " Save ? ".len() + 2 + if production { 7 } else { 0 } + label.chars().count() + 2;
    let (name, name_cut) = title_name(&review.input.name, (width + 2).saturating_sub(fixed));
    let verb = if review.creates() { "Create" } else { "Save" };
    let mut title = vec![Span::raw(format!(" {verb} {name}? "))];
    if production {
        title.extend([prod_tag(), Span::raw(" ")]);
    }

    let needs_name = review.needs_name();
    let name_rows = if needs_name { 2 } else { 0 };
    // The rows that the box can have at most, less its border, the rule
    // above the changes, the rows kept for the changes and the name field.
    let room_for_head =
        (screen.height.saturating_sub(4) as usize).saturating_sub(DIFF_ROWS + 1 + name_rows);
    let head = review_head(review, name_cut && needs_name, width, room_for_head);
    // A short change still gets the rows that are kept for the changes, or
    // the lines above it would lose theirs.
    let diff = review.diff_on_screen();
    let diff_total = diff_rows(&diff, width).len().max(DIFF_ROWS);

    let area = box_area(screen, head.len() + 1 + diff_total + name_rows);
    clear_with_air(f, area);

    let color = if production || review.failure.is_some() {
        Color::LightRed
    } else {
        Color::LightYellow
    };
    let save = if review.creates() { "create" } else { "save" };
    let values = values_hint(review);
    let edit = if keys.edit {
        "Ctrl-e: edit again · "
    } else {
        ""
    };
    let full = format!(" Enter: {save} · {values}{edit}Esc: discard ");
    let short = format!(" Enter: {save} · {values}Esc: discard ");
    let footer = fit_hint(&[&full, &short], area.width.saturating_sub(2) as usize).to_string();
    let block = Block::default()
        .title(Line::from(title))
        .title(Line::from(label).right_aligned())
        .title_style(Style::default().bold().fg(color))
        .title_bottom(Line::from(footer).right_aligned().fg(Color::LightCyan))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(color))
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);

    // The changes keep a few rows, whatever stands above them.
    let head_rows = head.len().min(room_for_head) as u16;
    let [head_area, diff_area, name_area] = Layout::vertical([
        Constraint::Length(head_rows),
        Constraint::Min(0),
        Constraint::Length(name_rows as u16),
    ])
    .areas(inner);

    f.render_widget(Paragraph::new(head), head_area);
    let heading = if review.creates() {
        "The value"
    } else {
        "Changes"
    };
    let heading = changes_heading(heading, review.hides_values());
    review.max_scroll = render_changes(f, diff_area, &heading, &diff, review.scroll);
    review.scroll = review.scroll.min(review.max_scroll);

    if needs_name {
        // Green means that Enter saves.
        let typed_color = if review.name_matches() {
            Color::LightGreen
        } else {
            Color::White
        };
        let room = (name_area.width as usize).saturating_sub(NAME_PROMPT.len() + 2);
        let (visible, column) =
            visible_window(&review.typed.input, review.typed.character_index, room);
        f.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(vec![
                    Span::styled(NAME_PROMPT, Style::default().fg(Color::LightRed).bold()),
                    Span::styled("> ", Style::default().fg(Color::White)),
                    Span::styled(visible, Style::default().fg(typed_color)),
                ]),
            ]),
            name_area,
        );
        if !review.discard_asked {
            f.set_cursor_position(Position::new(
                name_area.x + (NAME_PROMPT.len() + 2 + column) as u16,
                name_area.y + 1,
            ));
        }
    }
}

/// What the box needs of the review around a conflict.
struct Around<'a> {
    name: &'a str,
    production: bool,
    /// The diff of the view on screen, with dots where values are hidden.
    diff: Vec<DiffLine>,
    hidden: bool,
    values: &'static str,
    keys: Keys,
}

fn render_conflict(conflict: &mut Conflict, around: Around, f: &mut Frame) {
    let Around {
        name,
        production,
        diff,
        hidden,
        values,
        keys,
    } = around;
    let screen = f.area();
    let width = box_area(screen, 0).width.saturating_sub(4) as usize;
    let deleted = conflict.deleted();

    let what = if deleted {
        "was deleted while you were editing"
    } else {
        "was changed while you were editing"
    };
    let tag = if production { 7 } else { 0 };
    let (name, _) = title_name(name, (width + 2).saturating_sub(what.len() + 5 + tag));
    let mut title = vec![Span::raw(format!(" {name} {what} "))];
    if production {
        title.extend([prod_tag(), Span::raw(" ")]);
    }

    let mut head = wrapped(
        &conflict.who_when,
        width,
        2,
        Style::default().fg(Color::White).bold(),
    );
    let mut tabs = vec![];
    for view in ConflictView::ALL {
        let style = if view == conflict.view {
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightYellow)
                .bold()
        } else {
            Style::default().fg(Color::Gray)
        };
        tabs.push(Span::styled(format!(" {} ", view.label()), style));
        tabs.push(Span::raw(" "));
    }
    head.push(cut_line(Line::from(tabs), width));
    // The diff shows the text only. A change of the settings gets a line.
    if let Some(settings) = &conflict.settings {
        head.extend(wrapped(
            settings,
            width,
            2,
            Style::default().fg(Color::LightMagenta),
        ));
    }

    // Whether a merge is offered, and why not.
    let merge = match &conflict.merge {
        Ok(merge) => {
            let text = match merge.keys.len() {
                0 => String::from(
                    "m: merge is safe. Their value stays, and your description is saved.",
                ),
                1 => format!(
                    "m: merge is safe. Their text stays, with your key {}.",
                    merge.keys[0]
                ),
                _ => format!(
                    "m: merge is safe. Their text stays, with your keys {}.",
                    merge.keys.join(", ")
                ),
            };
            wrapped(&text, width, 2, Style::default().fg(Color::LightGreen))
        }
        Err(reason) => {
            // Advice never names a key that is refused in this box.
            let reason = if keys.edit {
                reason.clone()
            } else {
                let mut sentence = keys.instead.to_string();
                if let Some(first) = sentence.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                reason
                    .replace("merge by hand with Ctrl-e", keys.instead)
                    .replace("Merge by hand with Ctrl-e", &sentence)
            };
            wrapped(
                &format!("No merge here. {reason}"),
                width,
                2,
                Style::default().fg(Color::Yellow),
            )
        }
    };

    let diff_total = diff_rows(&diff, width).len().max(1);
    let area = box_area(screen, head.len() + 1 + diff_total + merge.len());
    clear_with_air(f, area);

    let merge_key = if conflict.merge.is_ok() {
        "m: merge · "
    } else {
        ""
    };
    let variants: Vec<String> = [
        if keys.edit {
            "Ctrl-e: edit again · "
        } else {
            ""
        },
        if keys.edit { "Ctrl-e: edit · " } else { "" },
    ]
    .iter()
    .flat_map(|edit| {
        [
            format!(" Tab: view · {values}{edit}o: overwrite · {merge_key}Esc: discard "),
            format!(" Tab: view · {edit}o: overwrite · {merge_key}{values}Esc "),
        ]
    })
    .collect();
    let mut variants: Vec<&str> = variants.iter().map(String::as_str).collect();
    variants.sort_by_key(|variant| std::cmp::Reverse(variant.chars().count()));
    let footer = fit_hint(&variants, area.width.saturating_sub(2) as usize);
    let block = Block::default()
        .title(Line::from(title))
        .title_style(Style::default().bold().fg(Color::LightRed))
        .title_bottom(Line::from(footer).right_aligned().fg(Color::LightCyan))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::LightRed))
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let [head_area, diff_area, merge_area] = Layout::vertical([
        Constraint::Length(head.len() as u16),
        Constraint::Min(0),
        Constraint::Length(merge.len() as u16),
    ])
    .areas(inner);

    f.render_widget(Paragraph::new(head), head_area);
    let heading = match conflict.view {
        ConflictView::Theirs => "What you started from, against theirs",
        ConflictView::Yours => "What you started from, against yours",
        ConflictView::Overwrite => "Theirs, against yours",
    };
    let heading = changes_heading(heading, hidden);
    conflict.max_scroll = render_changes(f, diff_area, &heading, &diff, conflict.scroll);
    conflict.scroll = conflict.scroll.min(conflict.max_scroll);
    f.render_widget(Paragraph::new(merge), merge_area);
}

/// "Discard your change?", over the box that Esc was pressed in.
pub fn render_question(f: &mut Frame) {
    const TEXT: &str = "y: discard · Ctrl-c: quit · any other key: keep";
    let screen = f.area();
    let width = (TEXT.chars().count() as u16 + 4).min(screen.width);
    let [area] = Layout::vertical([Constraint::Length(3.min(screen.height))])
        .flex(Flex::Center)
        .areas(screen);
    let [area] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(Line::from(TEXT).fg(Color::White)).block(
            Block::default()
                .title(" Discard your change? ")
                .title_style(Style::default().bold().fg(Color::LightRed))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::LightRed))
                .padding(Padding::horizontal(1)),
        ),
        area,
    );
}

/// Draws the save that waits for a look: the conflict box when AWS has a
/// newer version, the review box otherwise.
pub fn render(app: &mut App, f: &mut Frame) {
    let keys = Keys {
        edit: app.edit_again_problem().is_none(),
        instead: app.instead_of_edit(),
    };
    let Some(review) = app.review.as_mut() else {
        return;
    };
    let name = review.input.name.clone();
    let around = Around {
        name: &name,
        production: review.input.production,
        diff: review.diff_on_screen(),
        hidden: review.hides_values(),
        values: values_hint(review),
        keys,
    };
    match review.conflict.as_mut() {
        Some(conflict) => render_conflict(conflict, around, f),
        None => render_review(review, keys, f),
    }
    if review.discard_asked {
        render_question(f);
    }
}
