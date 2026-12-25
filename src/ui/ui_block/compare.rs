//! The compare box, which asks what to compare the selected item with, and
//! the compare view, which shows the two items side by side.

use layout::Flex;
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

use super::{
    help::HELP_HINT,
    save::{diff_rows, title_name},
    status::{clear_with_air, cut_line, fit_hint, prod_tag, wrap_text, SELECTED_BAND},
    wrap::wrap_ranges,
};
use crate::app::{
    aws::session,
    compare::{Body, Comparison, Direction, Place, Verdict},
    history::diff_stats,
    pairs::{Row, Status},
    secrets::form::visible_window,
    App, Service,
};

/// The columns kept free in front of every row of the compare view, for
/// the tick of a row that is chosen to be written to the other side.
pub const TICK_COLUMNS: usize = 2;

/// The columns of the status word and the space after it.
const STATUS_COLUMNS: usize = 11;

/// What stands in place of a value of a secret until `v` is pressed.
const DOTS: &str = "••••••••";

/// The label column of the compare box.
const LABEL: usize = 7;

/// `text` in exactly `width` columns: cut with "…" when it is longer,
/// filled with spaces when it is shorter.
fn cell(text: &str, width: usize) -> String {
    let line = cut_line(Line::from(text.to_string()), width);
    let used = line.width();
    let mut cut: String = line.spans.into_iter().map(|span| span.content).collect();
    cut.push_str(&" ".repeat(width.saturating_sub(used)));
    cut
}

/// A text in rows of at most `width` columns. A row ends at a space or
/// after a sign such as / or =, and inside a word only when the word is
/// longer than a row.
fn hard_wrap(text: &str, width: usize) -> Vec<String> {
    text.split('\n')
        .flat_map(|line| {
            let line: String = line
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            wrap_ranges(&line, width)
                .into_iter()
                .map(|range| line[range].to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What the box says under the name, and its colour.
fn verdict_text(verdict: &Verdict, read_only: bool) -> (Color, String) {
    match verdict {
        Verdict::Exists => (
            Color::LightGreen,
            String::from("✓ It exists there. Enter compares the two."),
        ),
        Verdict::Missing if read_only => (
            Color::LightRed,
            String::from("✗ It does not exist there. Read-only mode: it can't be created."),
        ),
        Verdict::Missing => (
            Color::LightRed,
            String::from("✗ It does not exist there. Enter: create it there as a copy."),
        ),
        Verdict::Asking => (
            Color::LightYellow,
            String::from("… Asking AWS whether it exists there."),
        ),
        Verdict::Refused(reason) | Verdict::Problem(reason) => {
            (Color::LightRed, format!("✗ {reason}"))
        }
    }
}

/// What a copy takes over, for the box that offers one.
fn copy_text(service: Service, other_account: bool) -> &'static str {
    match (service, other_account) {
        (Service::ParameterStore, false) => {
            "The copy gets the value, type, tier, data type, description and KMS key."
        }
        (Service::ParameterStore, true) => {
            "The copy gets the value, type, tier, data type and description. A SecureString gets the default KMS key of that account."
        }
        (Service::SecretsManager, _) => {
            "The copy gets the value and the description, and the default KMS key."
        }
    }
}

/// The box that asks what to compare the selected item with.
pub fn render_box(app: &mut App, f: &mut Frame) {
    let Some(verdict) = app.compare_verdict() else {
        return;
    };
    let Some(compare) = &app.compare else {
        return;
    };
    let (color, verdict_line) = verdict_text(&verdict, app.session.read_only);

    let screen = f.area();
    let width = 84.min(screen.width);
    // Inside the border and the padding.
    let inner_width = (width as usize).saturating_sub(6);
    let text_width = inner_width.saturating_sub(LABEL);

    let name = compare.name();
    let profile = compare.profile();
    // A profile that leads to this same account is this account: its
    // rules hold, and a copy gets what a copy inside one account gets.
    let same_account = app.compare_same_account().is_some();
    let production = match profile.filter(|_| !same_account) {
        Some(profile) => session::is_production(&name, Some(profile), false),
        None => app.is_production(&name),
    };

    let label = Style::default().fg(Color::LightYellow);
    let gray = Style::default().fg(Color::Gray);
    let (visible, cursor) = visible_window(
        &compare.input.input,
        compare.input.character_index,
        text_width,
    );

    let mut account = vec![Span::styled("In:    ", label)];
    match profile {
        None => account.push(Span::styled("this account", Style::default().bold())),
        Some(profile) => {
            account.push(Span::styled(
                format!("profile {profile}"),
                Style::default().bold(),
            ));
            let id = match app.account_id_of(profile) {
                Some(id) => format!(" · account {id}"),
                None if verdict == Verdict::Asking => String::from(" · account: checking…"),
                None => String::from(" · account unknown"),
            };
            account.push(Span::styled(id, gray));
            // The region that a read or a copy there works in. It can be
            // another one than this session's.
            if let Some(region) = app.region_of(profile) {
                account.push(Span::styled(format!(" · {region}"), gray));
            }
        }
    }
    if production {
        account.extend([Span::raw(" "), prod_tag()]);
    }

    let mut lines = vec![
        Line::from(vec![
            Span::styled("Name:  ", label),
            Span::styled(visible, Style::default().fg(color).bold()),
        ]),
        cut_line(Line::from(account), inner_width),
    ];
    // The refusal of the same name says it already.
    let said = verdict_line.contains("is this same account");
    if let Some(profile) = profile.filter(|_| same_account && !said) {
        lines.push(cut_line(
            Line::from(Span::styled(
                format!(
                    "{}The profile {profile} is this same account.",
                    " ".repeat(LABEL)
                ),
                Style::default().fg(Color::LightYellow).bold(),
            )),
            inner_width,
        ));
    }
    let mut verdict_rows = wrap_text(&verdict_line, text_width);
    verdict_rows.truncate(5);
    lines.extend(verdict_rows.into_iter().map(|row| {
        Line::from(Span::styled(
            format!("{}{row}", " ".repeat(LABEL)),
            Style::default().fg(color),
        ))
    }));
    lines.push(Line::from(""));

    if verdict == Verdict::Missing && !app.session.read_only {
        let text = copy_text(compare.service, profile.is_some() && !same_account);
        lines.extend(
            wrap_text(text, inner_width)
                .into_iter()
                .map(|row| Line::from(Span::styled(row, gray))),
        );
    }
    lines.push(cut_line(
        Line::from(Span::styled(
            "Tab changes the environment in the name: dev → qa → uat → prod → dev.",
            Style::default().fg(Color::LightMagenta),
        )),
        inner_width,
    ));
    let others = compare.profiles.len();
    let accounts = match others {
        0 => String::from("Ctrl-p changes the account. No other AWS profile was found."),
        1 => String::from("Ctrl-p changes the account: 1 other AWS profile."),
        _ => format!("Ctrl-p changes the account: {others} other AWS profiles."),
    };
    lines.push(cut_line(
        Line::from(Span::styled(
            accounts,
            Style::default().fg(Color::LightMagenta),
        )),
        inner_width,
    ));

    // The text, the two borders and one empty row above the text.
    let height = (lines.len() as u16 + 3).min(screen.height);
    let [area] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(screen);
    let [area] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    f.render_widget(Clear, area);

    let (source, _) = title_name(
        &compare.source,
        (width as usize).saturating_sub(" Compare  with: ".len() + 4),
    );
    let enter = if verdict == Verdict::Missing && !app.session.read_only {
        "create a copy"
    } else {
        "compare"
    };
    let footer_width = (width as usize).saturating_sub(2);
    let full = format!(" Tab: environment · Ctrl-p: account · Enter: {enter} · Esc: cancel ");
    let short = format!(" Enter: {enter} · Esc: cancel ");
    let footer = fit_hint(&[&full, &short], footer_width).to_string();

    f.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .title(format!(" Compare {source} with: "))
                .title_style(Style::default().bold().fg(color))
                .title_bottom(Line::from(footer).right_aligned().fg(Color::LightCyan))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(color))
                .padding(Padding::new(2, 2, 1, 0)),
        ),
        area,
    );

    // The cursor, in the name being typed: after the border, the padding
    // and the label.
    #[allow(clippy::cast_possible_truncation)]
    f.set_cursor_position(Position::new(
        area.x + 3 + (LABEL + cursor) as u16,
        area.y + 2,
    ));
}

/// One side of the comparison as a line of the head: its name, the PROD
/// tag and where it lives. A name that is too long keeps its end.
fn side_line(label: &str, place: &Place, with_account: bool, width: usize) -> Line<'static> {
    let account = place.account_text(with_account);
    let fixed = label.len()
        + if place.production { 7 } else { 0 }
        + if account.is_empty() {
            0
        } else {
            account.chars().count() + 3
        };
    // Where it lives is never cut: on a narrow screen the name gives way,
    // and keeps its end.
    let (name, _) = title_name(&place.name, width.saturating_sub(fixed).max(6));

    let mut spans = vec![
        Span::styled(label.to_string(), Style::default().fg(Color::LightYellow)),
        Span::styled(name, Style::default().fg(Color::White).bold()),
    ];
    if place.production {
        spans.extend([Span::raw(" "), prod_tag()]);
    }
    if !account.is_empty() {
        spans.push(Span::styled(
            format!(" · {account}"),
            Style::default().fg(Color::Gray),
        ));
    }
    cut_line(Line::from(spans), width)
}

fn status_word(status: Status) -> (&'static str, Color) {
    match status {
        Status::Different => ("different", Color::LightYellow),
        Status::OnlyLeft => ("only here", Color::LightCyan),
        Status::OnlyRight => ("only there", Color::LightMagenta),
        Status::Same => ("same", Color::DarkGray),
    }
}

/// A value as a cell shows it: dots for a secret that is hidden, a dash
/// for a side that does not have the key.
fn shown_value(value: Option<&str>, hidden: bool) -> String {
    match value {
        None => String::from("—"),
        Some(_) if hidden => DOTS.to_string(),
        Some("") => String::from("(empty)"),
        Some(value) => value.to_string(),
    }
}

/// The widths of the key column and of each value column.
fn column_widths(rows: &[Row], width: usize) -> (usize, usize) {
    let longest = rows
        .iter()
        .map(|row| row.key.chars().count())
        .max()
        .unwrap_or(0);
    // One more column, so that the longest key does not touch the value.
    let key = longest.clamp(3, (width * 3 / 10).max(12)) + 1;
    let rest = width.saturating_sub(TICK_COLUMNS + STATUS_COLUMNS + key);
    (key, rest / 2)
}

/// The tick column of a row: a tick, a dot where one can be set, or
/// nothing for a row that has nothing to promote.
fn tick_span(promotable: bool, ticked: bool, can_tick: bool) -> Span<'static> {
    if !can_tick {
        Span::raw(" ".repeat(TICK_COLUMNS))
    } else if ticked {
        Span::styled(
            cell("✓", TICK_COLUMNS),
            Style::default().fg(Color::LightGreen).bold(),
        )
    } else if promotable {
        Span::styled(cell("·", TICK_COLUMNS), Style::default().fg(Color::Gray))
    } else {
        Span::raw(" ".repeat(TICK_COLUMNS))
    }
}

fn row_line(
    row: &Row,
    // Can this row be promoted in the direction of the view?
    promotable: bool,
    // `None` when nothing can be ticked at all: in read-only mode.
    ticked: Option<bool>,
    selected: bool,
    hidden: bool,
    key_width: usize,
    value_width: usize,
) -> Line<'static> {
    let (word, color) = status_word(row.status);
    // Dark grey text would be lost on the band of the selected row.
    let color = if selected && color == Color::DarkGray {
        Color::Gray
    } else {
        color
    };
    let value_style = if row.status == Status::Same && !selected {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default().fg(Color::Gray)
    };
    let left = shown_value(row.left.as_deref(), hidden);
    let right = shown_value(row.right.as_deref(), hidden);

    let line = Line::from(vec![
        tick_span(promotable, ticked == Some(true), ticked.is_some()),
        Span::styled(cell(word, STATUS_COLUMNS), Style::default().fg(color)),
        Span::styled(
            cell(&row.key, key_width.saturating_sub(1)),
            Style::default().fg(color).bold(),
        ),
        Span::raw(" "),
        Span::styled(cell(&left, value_width.saturating_sub(1)), value_style),
        Span::raw(" "),
        Span::styled(cell(&right, value_width), value_style),
    ]);
    // One dark band behind the whole row: the colours of the status, the
    // key and the tick stay as they are on it.
    if selected {
        line.style(Style::default().bg(SELECTED_BAND))
    } else {
        line
    }
}

/// The rows of a comparison by key, with the selected row on screen.
fn render_rows(comparison: &Comparison, read_only: bool, f: &mut Frame, area: Rect) {
    let rows = comparison.visible_rows();
    let width = area.width as usize;
    let dim = Style::default().fg(Color::DarkGray);

    if rows.is_empty() {
        let text = match comparison.counts.same {
            0 => String::from("Both values have no keys."),
            1 => String::from(
                "Nothing differs: the one key is the same on both sides. Press s to show it.",
            ),
            same => format!(
                "Nothing differs: all {same} keys are the same on both sides. Press s to show them."
            ),
        };
        let lines: Vec<Line> = wrap_text(&text, width)
            .into_iter()
            .map(|row| Line::from(Span::styled(row, Style::default().fg(Color::LightGreen))))
            .collect();
        f.render_widget(Paragraph::new(lines), area);
        return;
    }

    let (key_width, value_width) = column_widths(rows, width);
    // The arrow says which way p and P copy.
    let (here, there) = match (read_only, comparison.direction) {
        (true, _) => ("HERE", "THERE"),
        (false, Direction::ToThere) => ("HERE →", "THERE"),
        (false, Direction::ToHere) => ("HERE", "← THERE"),
    };
    let mut lines = vec![Line::from(vec![
        Span::raw(" ".repeat(TICK_COLUMNS)),
        Span::styled(cell("", STATUS_COLUMNS), dim),
        Span::styled(cell("KEY", key_width), dim),
        Span::styled(cell(here, value_width.saturating_sub(1)), dim),
        Span::raw(" "),
        Span::styled(cell(there, value_width), dim),
    ])];

    // The selected row is always on screen.
    let fit = (area.height as usize).saturating_sub(1).max(1);
    let first = (comparison.selected + 1).saturating_sub(fit);
    lines.extend(
        rows.iter()
            .enumerate()
            .skip(first)
            .take(fit)
            .map(|(index, row)| {
                row_line(
                    row,
                    comparison.can_promote(row.status),
                    (!read_only).then(|| comparison.ticked.contains(&row.key)),
                    index == comparison.selected,
                    comparison.hidden(),
                    key_width,
                    value_width,
                )
            }),
    );
    f.render_widget(Paragraph::new(lines), area);
}

/// The two texts line by line, for values that have no keys.
fn render_lines(comparison: &mut Comparison, f: &mut Frame, area: Rect) {
    let Body::Lines { diff, .. } = &comparison.body else {
        return;
    };
    let width = area.width as usize;
    let (added, removed) = diff_stats(diff);
    let mut lines = vec![cut_line(
        Line::from(vec![
            Span::styled(
                format!("- {removed} only here"),
                Style::default().fg(Color::LightRed),
            ),
            Span::raw("   "),
            Span::styled(
                format!("+ {added} only there"),
                Style::default().fg(Color::LightGreen),
            ),
        ]),
        width,
    )];

    if comparison.hidden() {
        lines.push(Line::from(Span::styled(
            "The values are hidden. Press v to show the lines.",
            Style::default().fg(Color::Gray),
        )));
        comparison.max_scroll = 0;
    } else {
        let rows = diff_rows(diff, width);
        let shown = (area.height as usize).saturating_sub(1);
        comparison.max_scroll = rows.len().saturating_sub(shown);
        comparison.scroll = comparison.scroll.min(comparison.max_scroll);
        if added + removed == 0 {
            lines.push(Line::from(Span::styled(
                "The two texts are the same.",
                Style::default().fg(Color::LightGreen),
            )));
        }
        lines.extend(rows.into_iter().skip(comparison.scroll).take(shown));
    }
    f.render_widget(
        Paragraph::new(lines).style(Style::default().fg(Color::Gray)),
        area,
    );
}

/// Both values of the selected key in full, over the rows.
fn render_detail(comparison: &mut Comparison, f: &mut Frame, screen: Rect) {
    let (Some(scroll), Some(row)) = (comparison.detail, comparison.selected_row().cloned()) else {
        return;
    };
    let width = screen.width.saturating_sub(6).min(110);
    let text_width = (width as usize).saturating_sub(4);
    let hidden = comparison.hidden();
    let label = Style::default().fg(Color::LightYellow);

    let mut lines = vec![];
    for (side, place, value) in [
        ("Here", &comparison.here, &row.left),
        ("There", &comparison.there, &row.right),
    ] {
        if !lines.is_empty() {
            lines.push(Line::from(""));
        }
        lines.push(cut_line(
            Line::from(Span::styled(format!("{side} · {}", place.name), label)),
            text_width,
        ));
        let (text, style) = match value {
            None => (
                String::from("This side does not have the key."),
                Style::default().fg(Color::DarkGray),
            ),
            Some(_) if hidden => (DOTS.to_string(), Style::default().fg(Color::Gray)),
            Some(value) if value.is_empty() => (
                String::from("(empty)"),
                Style::default().fg(Color::DarkGray),
            ),
            Some(value) => (value.clone(), Style::default().fg(Color::White)),
        };
        lines.extend(
            hard_wrap(&text, text_width)
                .into_iter()
                .map(|row| Line::from(Span::styled(row, style))),
        );
    }

    let height = (lines.len() as u16 + 2)
        .min(screen.height.saturating_sub(4))
        .max(3);
    let [area] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(screen);
    let [area] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    clear_with_air(f, area);

    let shown = (height as usize).saturating_sub(2);
    comparison.detail_max_scroll = lines.len().saturating_sub(shown);
    let scroll = scroll.min(comparison.detail_max_scroll);
    comparison.detail = Some(scroll);

    let (word, color) = status_word(row.status);
    let color = if row.status == Status::Same {
        Color::Gray
    } else {
        color
    };
    let (key, _) = title_name(&row.key, (width as usize).saturating_sub(word.len() + 9));
    let show = if comparison.service == Service::SecretsManager {
        "v: show or hide · "
    } else {
        ""
    };
    let full = format!(" j/k: scroll · {show}y: copy · Enter or Esc: back ");
    let footer = fit_hint(&[&full, " Esc: back "], (width as usize).saturating_sub(2)).to_string();
    f.render_widget(
        Paragraph::new(lines).scroll((scroll as u16, 0)).block(
            Block::default()
                .title(format!(" {key} · {word} "))
                .title_style(Style::default().bold().fg(color))
                .title_bottom(Line::from(footer).right_aligned().fg(Color::LightCyan))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(color))
                .padding(Padding::horizontal(1)),
        ),
        area,
    );
}

/// The keys on the bottom border, from the full line to the shortest that
/// the width takes. The keys that promote are named first: a short line
/// keeps them. In read-only mode they are left out.
fn view_footer(comparison: &Comparison, read_only: bool, width: usize) -> String {
    let show = if comparison.service == Service::SecretsManager {
        "v: show or hide · "
    } else {
        ""
    };
    let variants: Vec<String> = match (&comparison.body, read_only) {
        (Body::Keys(_), false) => vec![
            format!(" Space: tick · a/n: all, none · p: promote ticked · P: whole value · x: turn around · Enter: in full · s: same · {show}y: copy · r: read again · Esc: close "),
            format!(" Space: tick · a/n: all, none · p: promote · P: whole value · x: turn · Enter: in full · s: same · {show}Esc: close "),
            format!(" Space: tick · a: all · p: promote · P: whole value · x: turn · Enter: in full · s: same · {show}Esc: close "),
            format!(" Space: tick · a: all · p: promote · P: whole value · x: turn · s: same · {show}Esc: close "),
            format!(" Space: tick · a: all · p: promote · P: whole value · x: turn · {show}Esc: close "),
            String::from(" Space: tick · a: all · p: promote · P: whole value · x: turn · Esc: close "),
            String::from(" Space: tick · p: promote · Esc: close "),
        ],
        (Body::Keys(_), true) => vec![
            format!(" j/k: move · Enter: both values in full · s: same rows · {show}y: copy · r: read again · Esc: close "),
            format!(" Enter: in full · s: same rows · {show}y: copy · r: read again · Esc: close "),
            format!(" Enter: in full · s: same · {show}Esc: close "),
        ],
        (Body::Lines { .. }, false) => vec![
            format!(" j/k: scroll · P: promote the whole value · x: turn around · {show}y: copy · r: read again · Esc: close "),
            format!(" P: promote the whole value · x: turn around · {show}Esc: close "),
            String::from(" P: promote · Esc: close "),
        ],
        (Body::Lines { .. }, true) => vec![format!(
            " j/k: scroll · {show}y: copy · r: read again · Esc: close "
        )],
    };
    let mut variants: Vec<&str> = variants.iter().map(String::as_str).collect();
    variants.push(" Esc: close ");
    fit_hint(&variants, width).to_string()
}

/// The line of the head about promoting: what is ticked and where it goes,
/// or how to tick. Nothing in read-only mode.
fn promote_line(comparison: &Comparison, read_only: bool, width: usize) -> Option<Line<'static>> {
    if read_only {
        return None;
    }
    let into = &comparison.target().0.name;
    // Said only when the direction was turned around: the usual one reads
    // as before.
    let (side, from, here) = match comparison.direction {
        Direction::ToThere => ("this side", "", ""),
        Direction::ToHere => ("the other side", " from there", ", here"),
    };
    let ticked = comparison.ticked.len();
    let (text, style) = match &comparison.body {
        Body::Lines { .. } => (
            format!("P promotes the whole value of {side} into {into}{here}."),
            Style::default().fg(Color::Gray),
        ),
        Body::Keys(_) if ticked > 0 => (
            format!(
                "✓ {ticked} ticked of {}. p promotes {}{from} into {into}{here}.",
                comparison.promotable_count(),
                if ticked == 1 { "it" } else { "them" },
            ),
            Style::default().fg(Color::LightGreen).bold(),
        ),
        // Nothing to promote this way, but the other side has keys of
        // its own: the other direction has work.
        Body::Keys(_) if comparison.promotable_count() == 0 => {
            let other_way = match comparison.direction {
                Direction::ToThere => comparison.counts.only_right,
                Direction::ToHere => comparison.counts.only_left,
            };
            if other_way == 0 {
                return None;
            }
            (
                format!(
                    "No key differs or is only {}. Press x to promote the other way.",
                    comparison.source_word()
                ),
                Style::default().fg(Color::Gray),
            )
        }
        Body::Keys(_) => (
            format!(
                "Space ticks a key, a ticks all. Then p promotes them{from} into {into}{here}."
            ),
            Style::default().fg(Color::Gray),
        ),
    };
    Some(cut_line(Line::from(Span::styled(text, style)), width))
}

/// The compare view, over the whole screen.
pub fn render_view(app: &mut App, f: &mut Frame) {
    let read_only = app.session.read_only;
    let Some(comparison) = app.comparison.as_mut() else {
        return;
    };
    let screen = f.area();
    f.render_widget(Clear, screen);

    let secret = comparison.service == Service::SecretsManager;
    let footer_width = (screen.width as usize).saturating_sub(2);
    let footer = view_footer(comparison, read_only, footer_width);

    // Where the selection is, on the bottom border.
    let position = match &comparison.body {
        Body::Keys(_) if !comparison.visible_rows().is_empty() => format!(
            " row {} of {} ",
            comparison.selected + 1,
            comparison.visible_rows().len()
        ),
        _ => String::new(),
    };
    let position = if position.len() + footer.chars().count() + 2 <= footer_width {
        position
    } else {
        String::new()
    };

    let what = if secret { "secrets" } else { "parameters" };
    let block = Block::default()
        .title(format!(" Compare two {what} "))
        .title(Line::from(HELP_HINT).right_aligned())
        .title_style(Style::default().bold().fg(Color::LightYellow))
        .title_bottom(Line::from(position).left_aligned().fg(Color::Gray))
        .title_bottom(Line::from(footer).right_aligned().fg(Color::LightCyan))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::LightYellow))
        .padding(Padding::horizontal(1));
    let inner = block.inner(screen);
    f.render_widget(block, screen);
    let width = inner.width as usize;

    let with_account = comparison.accounts_differ();
    let mut head = vec![
        side_line("Here:  ", &comparison.here, with_account, width),
        side_line("There: ", &comparison.there, with_account, width),
    ];
    match &comparison.body {
        Body::Keys(_) => {
            let mut summary = comparison.summary();
            if comparison.counts.same > 0 {
                summary.push_str(if comparison.show_same {
                    " (s hides them)"
                } else {
                    " (hidden, s shows them)"
                });
            }
            head.push(cut_line(
                Line::from(Span::styled(summary, Style::default().fg(Color::White))),
                width,
            ));
        }
        Body::Lines { why, .. } => {
            let mut rows = wrap_text(why, width);
            rows.truncate(2);
            head.extend(
                rows.into_iter()
                    .map(|row| Line::from(Span::styled(row, Style::default().fg(Color::Yellow)))),
            );
        }
    }
    if secret && comparison.hidden() {
        head.push(cut_line(
            Line::from(Span::styled(
                "The values are hidden. They are compared all the same. Press v to show them.",
                Style::default().fg(Color::Gray),
            )),
            width,
        ));
    }
    head.extend(promote_line(comparison, read_only, width));
    head.push(Line::from(""));

    let [head_area, body_area] =
        Layout::vertical([Constraint::Length(head.len() as u16), Constraint::Min(0)]).areas(inner);
    f.render_widget(Paragraph::new(head), head_area);

    match &comparison.body {
        Body::Keys(_) => render_rows(comparison, read_only, f, body_area),
        Body::Lines { .. } => render_lines(comparison, f, body_area),
    }
    render_detail(comparison, f, screen);
}

#[cfg(test)]
mod tests {
    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

    use super::*;
    use crate::app::{
        compare::{
            fake::{comparison, two_accounts, FakeAccount},
            Answer, PAUSE,
        },
        input::user_input::UserInput,
        Args,
    };

    const SIZES: [(u16, u16); 3] = [(80, 24), (100, 30), (130, 34)];

    const DEV: &str = "APP_ENV=dev\nDB_HOST=db.dev.example.com\nNEW_CHECKOUT_ENABLED=true\nREGION=us-east-1\nLONG=https://search.dev.example.com/a/very/long/path/that/does/not/fit/in/any/column/of/the/view/at/all";
    const PROD: &str = "APP_ENV=prod\nDB_HOST=db.prod.example.com\nREGION=us-east-1\nREPLICA=db2.example.com\nLONG=https://search.prod.example.com/a/very/long/path/that/does/not/fit/in/any/column/of/the/view/at/all";

    fn buffer(app: &mut App, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| crate::ui::render(app, f)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn rows(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        rows(&buffer(app, width, height)).join("\n")
    }

    /// Is there a red PROD tag in the row that holds `text`?
    fn prod_in_row(app: &mut App, text: &str, width: u16, height: u16) -> bool {
        let buffer = buffer(app, width, height);
        let rows = rows(&buffer);
        let Some(y) = rows.iter().position(|row| row.contains(text)) else {
            return false;
        };
        let Some(byte) = rows[y].find(" PROD ") else {
            return false;
        };
        let x = rows[y][..byte].chars().count() as u16 + 1;
        buffer[(x, y as u16)].symbol() == "P" && buffer[(x, y as u16)].bg == Color::Red
    }

    /// The colour of the name typed in the box.
    fn name_color(app: &mut App, width: u16, height: u16) -> Option<Color> {
        let buffer = buffer(app, width, height);
        rows(&buffer).iter().enumerate().find_map(|(y, row)| {
            let byte = row.find("│  Name:  ")?;
            let x = row[..byte].chars().count() as u16 + 10;
            Some(buffer[(x, y as u16)].fg)
        })
    }

    /// Parameter Store with `/dev/shop/env` selected, its production twin
    /// in the list, and the compare box open.
    fn box_app() -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = ["/dev/shop/env", "/prod/shop/env"]
            .map(String::from)
            .to_vec();
        app.set_ps_list();
        app.list_select(0);
        let here = FakeAccount::new("123456789012");
        two_accounts(&mut app, &here, &FakeAccount::new("210987654321"));
        app.open_compare(vec![String::from("demo-prod")]);
        app
    }

    fn set_name(app: &mut App, name: &str) {
        app.compare.as_mut().unwrap().input = UserInput::with_text(name);
    }

    #[test]
    fn the_box_names_the_item_the_account_and_says_whether_the_twin_exists() {
        for (width, height) in SIZES {
            let mut app = box_app();
            set_name(&mut app, "/prod/shop/env");
            let text = screen(&mut app, width, height);
            assert!(text.contains(" Compare /dev/shop/env with: "), "{text}");
            assert!(text.contains("Name:  /prod/shop/env"), "{text}");
            assert!(text.contains("In:    this account"), "{text}");
            assert!(text.contains("✓ It exists there. Enter compares the two."));
            assert!(text.contains("Tab changes the environment in the name"));
            assert!(text.contains("Ctrl-p changes the account: 1 other AWS profile."));
            assert!(text.contains("Enter: compare · Esc: cancel"), "{text}");
            assert_eq!(name_color(&mut app, width, height), Some(Color::LightGreen));
            // The name says production, so the tag is there before Enter.
            assert!(prod_in_row(&mut app, "In:    this account", width, height));
        }
    }

    #[test]
    fn the_cursor_is_in_the_name() {
        let mut app = box_app();
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| crate::ui::render(&mut app, f)).unwrap();
        let cursor = terminal.get_cursor_position().unwrap();
        let rows = rows(terminal.backend().buffer());
        let row = &rows[cursor.y as usize];
        let before: String = row.chars().take(cursor.x as usize).collect();
        assert!(before.ends_with("Name:  /qa/shop/env"), "{before}");
    }

    #[test]
    fn a_twin_that_is_missing_is_red_and_the_box_offers_a_copy() {
        for (width, height) in SIZES {
            let mut app = box_app();
            let text = screen(&mut app, width, height);
            assert!(text.contains("Name:  /qa/shop/env"), "{text}");
            assert!(
                text.contains("✗ It does not exist there. Enter: create it there as a copy."),
                "{text}"
            );
            assert!(text.contains("The copy gets the value, type, tier, data type, description"));
            assert!(
                text.contains("Enter: create a copy · Esc: cancel"),
                "{text}"
            );
            assert_eq!(name_color(&mut app, width, height), Some(Color::LightRed));
            assert!(!text.contains(" PROD "));

            // Read-only: the copy is not offered.
            app.session.read_only = true;
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("Read-only mode: it can't be created."),
                "{text}"
            );
            assert!(!text.contains("The copy gets"));
            assert!(text.contains("Enter: compare · Esc: cancel"), "{text}");
        }
    }

    #[test]
    fn a_name_that_is_refused_says_why() {
        let mut app = box_app();
        set_name(&mut app, "/dev/shop/env");
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("✗ That is the same item. Change the name, or the account with"));
    }

    #[test]
    fn another_profile_shows_its_account_and_its_own_production_tag() {
        for (width, height) in SIZES {
            let mut app = box_app();
            let compare = app.compare.as_mut().unwrap();
            compare.next_account();
            compare.input = UserInput::with_text("/ledger/env");
            // Not asked yet.
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("In:    profile demo-prod · account: checking…"),
                "{text}"
            );
            assert!(
                text.contains("… Asking AWS whether it exists there."),
                "{text}"
            );
            assert_eq!(
                name_color(&mut app, width, height),
                Some(Color::LightYellow)
            );
            assert!(prod_in_row(&mut app, "profile demo-prod", width, height));

            // The answer: the account id, and that the item is not there.
            app.accounts.others.get_mut("demo-prod").unwrap().id =
                Some(String::from("210987654321"));
            app.compare.as_mut().unwrap().answer = Some(Answer {
                profile: String::from("demo-prod"),
                name: String::from("/ledger/env"),
                exists: Ok(false),
            });
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("In:    profile demo-prod · account 210987654321  PROD "),
                "{text}"
            );
            assert!(
                text.contains("the default KMS key of that account."),
                "{text}"
            );

            // AWS could not say: the reason, with the profile to sign in with.
            app.compare.as_mut().unwrap().answer = Some(Answer {
                profile: String::from("demo-prod"),
                name: String::from("/ledger/env"),
                exists: Err(String::from(
                    "Your AWS login has expired. Sign in again (with SSO: aws sso login --profile demo-prod), then press r. ExpiredTokenException: expired",
                )),
            });
            let text = screen(&mut app, width, height);
            assert!(text.contains("✗ Your AWS login has expired."), "{text}");
            assert!(text.contains("--profile"), "{text}");
            assert!(text.contains("Esc: cancel"));
        }
    }

    #[test]
    fn the_box_of_a_secret_says_what_its_copy_gets() {
        assert_eq!(
            copy_text(Service::SecretsManager, true),
            "The copy gets the value and the description, and the default KMS key."
        );
        assert!(copy_text(Service::ParameterStore, false).ends_with("description and KMS key."));
        // The pause is short enough not to be felt, and long enough to type.
        assert!(PAUSE.as_millis() >= 250 && PAUSE.as_millis() <= 600);
    }

    fn view_app(service: Service) -> App {
        let mut app = App::new(Args::default());
        app.service = service;
        app.comparison = Some(comparison(service, DEV, PROD));
        app
    }

    #[test]
    fn the_selected_row_has_one_band_and_keeps_its_colours() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            // All keys on screen, and the last one, which is the same on
            // both sides and dim, selected.
            let view = app.comparison.as_mut().unwrap();
            view.show_same = true;
            view.selected = view.visible_rows().len() - 1;
            let key = view.visible_rows()[view.selected].key.clone();
            assert_eq!(view.visible_rows()[view.selected].status, Status::Same);

            let buffer = buffer(&mut app, width, height);
            let rows = rows(&buffer);
            let y = rows
                .iter()
                .position(|row| row.contains(&format!(" same       {key} ")))
                .unwrap_or_else(|| panic!("{}", rows.join("\n"))) as u16;
            // From border to border, inside the padding: one background,
            // nothing reversed, and no dark grey text on the dark band.
            for x in 2..width - 2 {
                let cell = &buffer[(x, y)];
                assert_eq!(cell.bg, SELECTED_BAND, "column {x}");
                assert!(!cell.modifier.contains(Modifier::REVERSED));
                assert_ne!(cell.fg, Color::DarkGray, "column {x}");
            }
            // The row above keeps its own colours and has no band.
            assert_eq!(buffer[(4, y - 1)].bg, Color::Reset);
        }
    }

    #[test]
    fn the_view_shows_both_sides_the_counts_and_one_row_per_key() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            let text = screen(&mut app, width, height);
            assert!(text.contains("╭ Compare two parameters "), "{text}");
            assert!(text.contains(" ?: help "), "{text}");
            assert!(text.contains("│ Here:  /dev/shop/env"), "{text}");
            assert!(text.contains("│ There: /prod/shop/env  PROD "), "{text}");
            assert!(prod_in_row(
                &mut app,
                "There: /prod/shop/env",
                width,
                height
            ));
            assert!(!text.contains("account"), "{text}");
            assert!(
                text.contains(
                    "3 different · 1 only here · 1 only there · 1 same (hidden, s shows them)"
                ),
                "{text}"
            );
            assert!(text.contains("KEY"), "{text}");
            assert!(text.contains("HERE") && text.contains("THERE"), "{text}");

            // The groups in their order, and the rows that are the same
            // are not there.
            let place = |needle: &str| {
                text.find(needle)
                    .unwrap_or_else(|| panic!("{needle}\n{text}"))
            };
            assert!(place("different  APP_ENV") < place("different  DB_HOST"));
            assert!(place("different  LONG") < place("only here  NEW_CHECKOUT_ENABLED"));
            assert!(place("only here  NEW_CHECKOUT_ENABLED") < place("only there REPLICA"));
            assert!(!text.contains("REGION"), "{text}");
            assert!(text.contains("db.dev.example.com") && text.contains("db.prod.example.com"));
            // A side without the key has a dash.
            let replica = text.lines().find(|row| row.contains("REPLICA")).unwrap();
            assert!(
                replica.contains("—") && replica.contains("db2.example.com"),
                "{replica}"
            );
            // A long value is cut, on both sides.
            let long = text
                .lines()
                .find(|row| row.contains("different  LONG"))
                .unwrap();
            assert_eq!(long.matches('…').count(), 2, "{long}");
            assert!(long.ends_with(" │") || long.ends_with("…│") || long.ends_with('│'));

            // The tick column: a dot where a tick can be set, nothing
            // for a key that only the other side has.
            assert!(text.contains("│ · different  APP_ENV"), "{text}");
            assert!(text.contains("│   only there REPLICA"), "{text}");
            assert!(text.contains("row 1 of 5") || width < 130, "{text}");
            assert!(text.contains("Esc: close"), "{text}");
            // At 80 columns the bottom line keeps the keys that promote;
            // the line of the counts still names s.
            assert!(text.contains("s: same") || width < 100, "{text}");
            assert!(text.contains("s shows them"), "{text}");
            // Nothing of the panels under it shows through.
            assert!(!text.contains("Service:"), "{text}");
        }
    }

    #[test]
    fn s_shows_the_same_rows_last_and_the_selected_row_stays_on_screen() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            app.comparison.as_mut().unwrap().toggle_same();
            let text = screen(&mut app, width, height);
            assert!(text.contains("1 same (s hides them)"), "{text}");
            assert!(
                text.find("only there REPLICA").unwrap() < text.find("same       REGION").unwrap()
            );
        }

        // More rows than the screen has: the selection is followed.
        let many = |value: &str| {
            (0..60)
                .map(|n| format!("KEY_{n:02}={value}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let mut app = App::new(Args::default());
        app.comparison = Some(comparison(Service::ParameterStore, &many("a"), &many("b")));
        let text = screen(&mut app, 80, 24);
        assert!(
            text.contains("KEY_00") && !text.contains("KEY_40"),
            "{text}"
        );
        app.comparison.as_mut().unwrap().to_end();
        let text = screen(&mut app, 80, 24);
        assert!(
            text.contains("KEY_59") && !text.contains("KEY_00"),
            "{text}"
        );
        assert!(text.contains("60 different"));
    }

    #[test]
    fn enter_shows_both_values_of_a_key_in_full() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            let comparison = app.comparison.as_mut().unwrap();
            comparison.to_start();
            comparison.move_by(2);
            comparison.toggle_detail();
            let text = screen(&mut app, width, height);
            assert!(text.contains(" LONG · different "), "{text}");
            assert!(text.contains("Here · /dev/shop/env"), "{text}");
            assert!(text.contains("There · /prod/shop/env"), "{text}");
            // The end of the value, which the row cuts off.
            let joined: String = text
                .lines()
                .filter(|row| row.contains("│ "))
                .map(|row| row.trim_matches(|c| c == '│' || c == ' ').to_string())
                .collect();
            assert!(joined.contains("of/the/view/at/all"), "{text}");
            assert!(text.contains("Esc: back"), "{text}");

            // A key that one side does not have.
            let comparison = app.comparison.as_mut().unwrap();
            comparison.detail = None;
            comparison.to_end();
            comparison.toggle_detail();
            let text = screen(&mut app, width, height);
            assert!(text.contains(" REPLICA · only there "), "{text}");
            assert!(text.contains("This side does not have the key."), "{text}");
        }
    }

    #[test]
    fn the_values_of_a_secret_are_dots_until_v_is_pressed() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::SecretsManager);
            let text = screen(&mut app, width, height);
            assert!(text.contains("╭ Compare two secrets "), "{text}");
            assert!(
                text.contains("The values are hidden. They are compared all the same."),
                "{text}"
            );
            assert!(text.contains("3 different · 1 only here"), "{text}");
            assert!(text.contains(DOTS), "{text}");
            assert!(!text.contains("example.com"), "{text}");
            assert!(text.contains("v: show or hide") || width == 80, "{text}");
            // A side without the key is still a dash, not dots.
            let replica = text.lines().find(|row| row.contains("REPLICA")).unwrap();
            assert!(replica.contains("—") && replica.contains(DOTS), "{replica}");

            // In the box of one key too.
            app.comparison.as_mut().unwrap().toggle_detail();
            let text = screen(&mut app, width, height);
            assert!(text.contains(" APP_ENV · different "), "{text}");
            assert!(!text.contains("db.") && !text.contains("true"), "{text}");
            app.comparison.as_mut().unwrap().detail = None;

            app.comparison.as_mut().unwrap().revealed = true;
            let text = screen(&mut app, width, height);
            assert!(text.contains("db.dev.example.com"), "{text}");
            assert!(!text.contains("The values are hidden"), "{text}");
        }
    }

    #[test]
    fn two_accounts_are_named_on_each_side() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            let comparison = app.comparison.as_mut().unwrap();
            comparison.here.name = String::from("/ledger/env");
            comparison.here.production = false;
            comparison.there = Place {
                name: String::from("/ledger/env"),
                profile: Some(String::from("demo-prod")),
                account: Some(String::from("210987654321")),
                region: None,
                production: true,
                access: comparison.there.access.clone(),
            };
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("│ Here:  /ledger/env · account 123456789012"),
                "{text}"
            );
            assert!(
                text.contains(
                    "│ There: /ledger/env  PROD  · account 210987654321 · profile demo-prod"
                ),
                "{text}"
            );
            assert!(prod_in_row(&mut app, "There: /ledger/env", width, height));
            assert!(!prod_in_row(&mut app, "Here:  /ledger/env", width, height));

            // An account that AWS did not name is not guessed.
            app.comparison.as_mut().unwrap().there.account = None;
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("· account unknown · profile demo-prod"),
                "{text}"
            );
        }
    }

    #[test]
    fn values_without_keys_are_shown_line_by_line_with_the_reason() {
        for (width, height) in SIZES {
            let mut app = App::new(Args::default());
            app.comparison = Some(comparison(
                Service::ParameterStore,
                "a.example.com\nb.example.com",
                "a.example.com\nc.example.com",
            ));
            let text = screen(&mut app, width, height);
            assert!(
                text.contains(
                    "Neither value reads as keys and values (a JSON object or KEY=VALUE lines),"
                ),
                "{text}"
            );
            assert!(text.contains("compared."), "{text}");
            assert!(text.contains("- 1 only here   + 1 only there"), "{text}");
            assert!(text.contains("  a.example.com"), "{text}");
            assert!(text.contains("- b.example.com"), "{text}");
            assert!(text.contains("+ c.example.com"), "{text}");
            assert!(text.contains("Esc: close"), "{text}");
            assert!(!text.contains("s: same"), "{text}");
        }

        // The lines of a secret stay hidden until v.
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.comparison = Some(comparison(
            Service::SecretsManager,
            "token-one",
            "token-two",
        ));
        let text = screen(&mut app, 100, 30);
        assert!(
            text.contains("The values are hidden. Press v to show the lines."),
            "{text}"
        );
        assert!(!text.contains("token-one"), "{text}");
        app.comparison.as_mut().unwrap().revealed = true;
        assert!(screen(&mut app, 100, 30).contains("- token-one"));
    }

    #[test]
    fn a_long_line_view_scrolls_to_its_end() {
        let lines = |mark: &str| {
            (0..80)
                .map(|n| format!("line {n:02} {mark}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let mut app = App::new(Args::default());
        app.comparison = Some(comparison(
            Service::ParameterStore,
            &lines("x"),
            &lines("y"),
        ));
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("- line 00 x"), "{text}");
        let comparison = app.comparison.as_mut().unwrap();
        assert!(comparison.max_scroll > 100);
        comparison.to_end();
        let text = screen(&mut app, 80, 24);
        assert!(
            text.contains("+ line 79 y") && !text.contains("line 00"),
            "{text}"
        );
    }

    #[test]
    fn two_values_with_the_same_keys_say_that_nothing_differs() {
        let mut app = App::new(Args::default());
        app.comparison = Some(comparison(Service::ParameterStore, "A=1\nB=2", "B=2\nA=1"));
        let text = screen(&mut app, 80, 24);
        assert!(
            text.contains("0 different · 0 only here · 0 only there · 2 same"),
            "{text}"
        );
        assert!(
            text.contains(
                "Nothing differs: all 2 keys are the same on both sides. Press s to show"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_cell_is_cut_or_filled_to_its_width() {
        assert_eq!(cell("abc", 5), "abc  ");
        assert_eq!(cell("abcdef", 5), "abcd…");
        assert_eq!(cell("a\tb", 5), "a b  ");
        assert_eq!(hard_wrap("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(hard_wrap("ab\ncd", 4), ["ab", "cd"]);
        assert_eq!(shown_value(None, true), "—");
        assert_eq!(shown_value(Some(""), false), "(empty)");
        assert_eq!(shown_value(Some("x"), true), DOTS);
    }

    #[test]
    fn the_ticks_and_the_keys_that_promote_are_on_screen_at_every_size() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            let text = screen(&mut app, width, height);
            assert!(
                text.contains(
                    "│ Space ticks a key, a ticks all. Then p promotes them into /prod/shop/env."
                ),
                "{text}"
            );
            let footer = text.lines().last().unwrap();
            for key in ["Space: tick", "p: promote", "P: whole value", "Esc: close"] {
                assert!(footer.contains(key), "{key}\n{text}");
            }

            let comparison = app.comparison.as_mut().unwrap();
            comparison.move_by(1);
            comparison.toggle_tick().unwrap();
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("│ ✓ 1 ticked of 4. p promotes it into /prod/shop/env."),
                "{text}"
            );
            assert!(text.contains("│ ✓ different  DB_HOST"), "{text}");
            assert!(text.contains("│ · different  APP_ENV"), "{text}");

            app.comparison.as_mut().unwrap().tick_all();
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("│ ✓ 4 ticked of 4. p promotes them into /prod/shop/env."),
                "{text}"
            );
            assert!(
                text.contains("│ ✓ only here  NEW_CHECKOUT_ENABLED"),
                "{text}"
            );
            assert!(text.contains("│   only there REPLICA"), "{text}");
        }
    }

    #[test]
    fn the_tick_is_green_and_stays_visible_on_the_selected_row() {
        let mut app = view_app(Service::ParameterStore);
        app.comparison.as_mut().unwrap().toggle_tick().unwrap();
        let buffer = buffer(&mut app, 100, 30);
        let rows = rows(&buffer);
        let y = rows
            .iter()
            .position(|row| row.contains("✓ different"))
            .unwrap();
        assert_eq!(buffer[(2, y as u16)].symbol(), "✓");
        assert_eq!(buffer[(2, y as u16)].fg, Color::LightGreen);
    }

    #[test]
    fn read_only_mode_shows_no_key_that_promotes() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            app.session.read_only = true;
            let text = screen(&mut app, width, height);
            assert!(!text.contains("promote"), "{text}");
            assert!(!text.contains("Space"), "{text}");
            // No place for a tick either.
            assert!(text.contains("│   different  APP_ENV"), "{text}");
            assert!(text.contains("in full"), "{text}");
            assert!(text.contains("Esc: close"), "{text}");
        }
    }

    #[test]
    fn values_without_keys_offer_only_the_whole_value() {
        for (width, height) in SIZES {
            let mut app = App::new(Args::default());
            app.comparison = Some(comparison(
                Service::ParameterStore,
                "a.example.com,b.example.com",
                "a.example.com",
            ));
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("│ P promotes the whole value of this side into /prod/shop/env."),
                "{text}"
            );
            let footer = text.lines().last().unwrap();
            assert!(footer.contains("P: promote"), "{text}");
            assert!(!footer.contains("Space"), "{text}");
        }
    }

    #[test]
    fn the_view_of_two_secrets_keeps_the_keys_that_promote_on_its_bottom_line() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::SecretsManager);
            let text = screen(&mut app, width, height);
            let footer = text.lines().last().unwrap();
            for key in ["Space: tick", "p: promote", "Esc: close"] {
                assert!(footer.contains(key), "{key}\n{text}");
            }
            // Never wider than the screen.
            assert!(footer.starts_with('╰') && footer.ends_with('╯'), "{text}");
        }
    }

    #[tokio::test]
    async fn the_review_of_a_promotion_lies_over_the_view_with_its_label_and_the_name_to_type() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            app.comparison.as_mut().unwrap().tick_all();
            app.promote_keys().await;
            let text = screen(&mut app, width, height);
            assert!(text.contains("Save /prod/shop/env?  PROD "), "{text}");
            assert!(
                text.contains(" Promote 4 keys from /dev/shop/env "),
                "{text}"
            );
            assert!(text.contains("+ APP_ENV=dev"), "{text}");
            assert!(text.contains("- APP_ENV=prod"), "{text}");
            assert!(text.contains("of 4,096 bytes (Standard tier)"), "{text}");
            assert!(text.contains("Type the name to save: "), "{text}");
            assert!(
                text.contains("Enter: save · Ctrl-e: edit again · Esc: discard"),
                "{text}"
            );
        }
    }

    #[tokio::test]
    async fn the_review_of_a_promotion_into_another_account_says_where_it_writes() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            let comparison = app.comparison.as_mut().unwrap();
            comparison.there.name = String::from("/dev/shop/env");
            comparison.there.production = true;
            comparison.there.profile = Some(String::from("demo-prod"));
            comparison.there.account = Some(String::from("210987654321"));
            comparison.tick_all();
            app.promote_keys().await;
            let text = screen(&mut app, width, height);
            // At 80 columns the label leaves little room for the name. It
            // is then written out in the box, because it has to be typed.
            assert!(text.contains("env?  PROD "), "{text}");
            assert!(text.contains("/dev/shop/env"), "{text}");
            assert!(
                text.contains(" Promote 4 keys from /dev/shop/env "),
                "{text}"
            );
            assert!(
                text.contains("This writes into the profile demo-prod (account 210987654321)."),
                "{text}"
            );
            assert!(text.contains("Type the name to save: "), "{text}");
        }
    }

    const DB_DEV: &str = "{\"host\":\"db.dev.example.com\",\"password\":\"demo-only-password-2\"}";
    const DB_QA: &str = "{\"host\":\"db.qa.example.com\",\"password\":\"demo-only-password-3\",\"sslmode\":\"require\"}";

    /// The view of two secrets with its values hidden, and a pretend AWS
    /// that takes the writes for the other side.
    fn secret_view() -> (App, crate::app::save::fake::FakeAws) {
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        let view = comparison(Service::SecretsManager, DB_DEV, DB_QA);
        let crate::app::compare::Access::Fake(account) = &view.there.access else {
            panic!("a pretend account");
        };
        account.takes_writes_for("/prod/shop/env");
        let fake = account.writer();
        app.comparison = Some(view);
        (app, fake)
    }

    #[tokio::test]
    async fn the_review_of_a_hidden_secret_shows_dots_until_v_at_every_size() {
        for whole in [false, true] {
            for (width, height) in SIZES {
                let (mut app, _) = secret_view();
                app.comparison.as_mut().unwrap().tick_all();
                if whole {
                    app.promote_whole().await;
                } else {
                    app.promote_keys().await;
                }
                let text = screen(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                // No value of either side is on screen, in the box or in
                // the view under it.
                for value in ["demo-only", "example.com", "require"] {
                    assert!(!text.contains(value), "{value} {at}");
                }
                // The keys, the kind of change and the counts are.
                assert!(text.contains("-   \"password\": ••••••••"), "{at}");
                assert!(text.contains("+   \"password\": ••••••••"), "{at}");
                assert!(text.contains("+2 -"), "{at}");
                assert!(text.contains("Changes · the values are hidden"), "{at}");
                // The name is typed here, so v is a letter: Ctrl-v shows.
                assert!(text.contains("Ctrl-v: show values"), "{at}");
                // Ctrl-e is refused for this save, so it is not offered.
                assert!(!text.contains("Ctrl-e"), "{at}");

                app.review.as_mut().unwrap().toggle_values();
                let text = screen(&mut app, width, height);
                assert!(text.contains("demo-only-password-2"), "{text}");
                assert!(text.contains("Ctrl-v: hide values"), "{text}");
                assert!(!text.contains("the values are hidden"), "{text}");
            }
        }
    }

    #[tokio::test]
    async fn a_warning_does_not_quote_a_line_of_a_hidden_secret() {
        const TOKEN: &str = "demo-only-webhook-token-2";
        for (width, height) in SIZES {
            // A plain token is promoted over a secret that is a .env text:
            // the warning about its line must not say the token.
            let mut app = App::new(Args::default());
            app.service = Service::SecretsManager;
            let view = comparison(
                Service::SecretsManager,
                TOKEN,
                "DB_HOST=db.qa.example.com\nDB_PASSWORD=demo-only-password-3",
            );
            let crate::app::compare::Access::Fake(account) = &view.there.access else {
                panic!("a pretend account");
            };
            account.takes_writes_for("/prod/shop/env");
            let fake = account.writer();
            app.comparison = Some(view);
            app.promote_whole().await;

            let text = screen(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(text.contains("the values are hidden"), "{at}");
            assert!(text.contains("! Line 1 is not KEY=VALUE."), "{at}");
            for value in ["demo-only", "example.com"] {
                assert!(!text.contains(value), "{value} {at}");
            }

            // Once the values are shown, the warning quotes the line.
            app.review.as_mut().unwrap().toggle_values();
            let text = screen(&mut app, width, height);
            assert!(
                text.contains(&format!("! Line 1 is not KEY=VALUE: {TOKEN}")),
                "{text}"
            );
            app.review.as_mut().unwrap().toggle_values();

            // The review that follows a conflict box hides it too.
            app.review.as_mut().unwrap().typed = UserInput::with_text("/prod/shop/env");
            fake.colleague_saves("DB_HOST=db.other.example.com", "leo");
            app.confirm_review().await;
            assert!(app.review.as_ref().unwrap().conflict.is_some());
            let text = screen(&mut app, width, height);
            assert!(!text.contains("demo-only"), "{text}");
            app.review.as_mut().unwrap().overwrite();
            let text = screen(&mut app, width, height);
            assert!(app.review.as_ref().unwrap().conflict.is_none());
            assert!(text.contains("! Line 1 is not KEY=VALUE."), "{text}");
            assert!(!text.contains("demo-only"), "{text}");
        }
    }

    #[tokio::test]
    async fn the_conflict_box_of_a_hidden_secret_shows_dots_and_names_no_refused_key() {
        for (width, height) in SIZES {
            let (mut app, fake) = secret_view();
            app.comparison.as_mut().unwrap().tick_all();
            app.promote_whole().await;
            app.review.as_mut().unwrap().typed = UserInput::with_text("/prod/shop/env");
            fake.colleague_saves(
                "{\"host\":\"db.other.example.com\",\"password\":\"demo-only-password-9\"}",
                "leo",
            );
            app.confirm_review().await;
            assert!(app.review.as_ref().unwrap().conflict.is_some());

            for _ in 0..3 {
                let text = screen(&mut app, width, height);
                let at = format!("at {width}x{height}\n{text}");
                for value in ["demo-only", "example.com", "require"] {
                    assert!(!text.contains(value), "{value} {at}");
                }
                assert!(text.contains("\"password\": ••••••••"), "{at}");
                assert!(text.contains("the values are hidden"), "{at}");
                assert!(text.contains("v: show values"), "{at}");
                // Ctrl-e is refused here: neither the key line nor the
                // advice names it.
                assert!(!text.contains("Ctrl-e"), "{at}");
                assert!(text.contains("No merge here."), "{at}");
                assert!(text.contains("press Esc and y, then promote again"), "{at}");
                assert!(text.contains("o: overwrite"), "{at}");
                app.review.as_mut().unwrap().next_view();
            }
        }
    }

    #[tokio::test]
    async fn the_two_promotions_have_titles_that_can_not_be_confused() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            app.comparison.as_mut().unwrap().toggle_tick().unwrap();
            app.promote_keys().await;
            let text = screen(&mut app, width, height);
            assert!(
                text.contains(" Promote 1 key from /dev/shop/env "),
                "{text}"
            );
            assert!(!text.contains("This removes"), "{text}");

            app.review = None;
            app.promote_whole().await;
            let text = screen(&mut app, width, height);
            let at = format!("at {width}x{height}\n{text}");
            assert!(
                text.contains(" Replace the whole value with /dev/shop/env "),
                "{at}"
            );
            assert!(text.contains("This removes 1 key that only"), "{at}");
            assert!(text.contains("(REPLICA)"), "{at}");
            let note = app.review.as_ref().unwrap().note.clone().unwrap();
            assert!(note.ends_with("The ticks are not used."), "{note}");
            assert!(text.contains("used."), "{at}");
            assert!(text.contains("Type the name to save: "), "{at}");
            assert!(text.contains("Enter: save"), "{at}");
        }
    }

    #[test]
    fn the_box_says_when_a_profile_is_this_same_account_and_shows_the_region() {
        for (width, height) in SIZES {
            let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
            let there = FakeAccount::new("210987654321").with("/ledger/env", PROD);
            let mut app = App::new(Args::default());
            app.parameter_stores.items = vec![String::from("/ledger/env")];
            app.set_ps_list();
            app.list_select(0);
            two_accounts(&mut app, &here, &there);
            app.open_compare(vec![String::from("demo-prod")]);
            app.compare.as_mut().unwrap().next_account();
            {
                let account = app.accounts.others.get_mut("demo-prod").unwrap();
                account.id = Some(String::from("210987654321"));
                account.region = Some(String::from("eu-west-1"));
            }
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("In:    profile demo-prod · account 210987654321 · eu-west-1  PROD "),
                "{text}"
            );
            assert!(!text.contains("this same account"), "{text}");

            // STS answers the account of this session for the profile, but
            // the profile works in another region: that is another place,
            // with its own items. It is asked, and nothing is refused.
            app.accounts.others.get_mut("demo-prod").unwrap().id =
                Some(String::from("123456789012"));
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("In:    profile demo-prod · account 123456789012 · eu-west-1"),
                "{text}"
            );
            assert!(!text.contains("this same account"), "{text}");
            assert!(!text.contains("That is the same item"), "{text}");

            // The same account and the same region: this account.
            app.accounts.others.get_mut("demo-prod").unwrap().region = None;
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("✗ That is the same item: the profile demo-prod is this same"),
                "{text}"
            );
            // Its name does not make this account production.
            assert!(!text.contains("PROD "), "{text}");

            app.compare.as_mut().unwrap().input = UserInput::with_text("/ledger/new");
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("       The profile demo-prod is this same account."),
                "{text}"
            );
            assert!(text.contains("✗ It does not exist there."), "{text}");
            // The copy stays in this account and keeps the KMS key.
            assert!(text.contains("description and KMS key."), "{text}");
        }
    }

    #[test]
    fn a_name_that_can_not_be_created_is_refused_in_the_box_without_the_copy_offer() {
        for (width, height) in SIZES {
            let here = FakeAccount::new("123456789012").with("/dev/shop/env", DEV);
            let mut app = App::new(Args::default());
            app.parameter_stores.items = vec![String::from("/dev/shop/env")];
            app.set_ps_list();
            app.list_select(0);
            two_accounts(&mut app, &here, &FakeAccount::new("210987654321"));
            app.open_compare(vec![]);
            app.compare.as_mut().unwrap().input = UserInput::with_text("/dev/shop/");
            let text = screen(&mut app, width, height);
            assert!(text.contains("it can't be created."), "{text}");
            assert!(text.contains("can't end with /."), "{text}");
            assert!(!text.contains("create it there as a copy"), "{text}");
            assert!(!text.contains("create a copy"), "{text}");
        }
    }

    #[test]
    fn the_other_side_shows_its_region_when_it_is_another_one() {
        for (width, height) in SIZES {
            let mut app = view_app(Service::ParameterStore);
            let comparison = app.comparison.as_mut().unwrap();
            comparison.there.profile = Some(String::from("demo-prod"));
            comparison.there.account = Some(String::from("210987654321"));
            comparison.there.region = Some(String::from("eu-west-1"));
            let text = screen(&mut app, width, height);
            assert!(
                text.contains("· account 210987654321 · eu-west-1 · profile demo-prod "),
                "{text}"
            );
        }
    }
}
