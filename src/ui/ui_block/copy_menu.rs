//! The copy menu: what can be copied from the selected parameter or secret.

use crate::app::{
    copy_menu::{Choice, CopyMenu},
    lines_text, App, Service,
};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, List, ListItem, Padding, Paragraph},
};

use super::{
    help::HELP_HINT,
    status::{clear_with_air, cut_line, fit_hint, wrap_text, SELECTED_BAND},
};

/// The widest the menu gets.
const WIDTH: u16 = 76;

/// The width of the first column, which says what a row copies.
const LABEL_WIDTH: usize = 13;

/// The keys on the bottom border, from the full line to the shortest.
const KEYS: [&str; 4] = [
    " j/k: move · letters: jump to a key · Enter: copy · Esc: close ",
    " j/k: move · letters: find a key · Enter: copy · Esc: close ",
    " j/k: move · Enter: copy · Esc: close ",
    " Enter: copy · Esc: close ",
];

/// The same for a menu without keys to jump to.
const KEYS_WITHOUT_LETTERS: [&str; 2] = [
    " j/k: move · Enter: copy · Esc: close ",
    " Enter: copy · Esc: close ",
];

/// One row of the menu: what it copies, and a few words about it. The
/// value itself is never shown here: it may be a secret.
fn row(menu: &CopyMenu, choice: &Choice, selected: bool, width: usize) -> Line<'static> {
    let label = Style::default().fg(Color::LightYellow);
    let gray = Style::default().fg(Color::Gray);
    let (what, about, style) = match choice {
        Choice::Name => ("Name", menu.name.clone(), gray),
        Choice::Arn(Some(arn)) => ("ARN", arn.clone(), gray),
        // Dark grey text would be lost on the band of the selected row.
        Choice::Arn(None) if selected => ("ARN", String::from("not known"), gray),
        Choice::Arn(None) => (
            "ARN",
            String::from("not known"),
            Style::default().fg(Color::DarkGray),
        ),
        // How long the value is that this row copies.
        Choice::Value(text) => ("Whole value", lines_text(text.lines().count()), gray),
        Choice::Key(pair) => (
            "Value of key",
            pair.key.clone(),
            Style::default().fg(Color::LightGreen),
        ),
    };
    cut_line(
        Line::from(vec![
            Span::styled(format!("{what:<LABEL_WIDTH$}"), label),
            Span::styled(about, style),
        ]),
        width,
    )
}

/// The line under the rows: the letters typed so far, or how to use them.
fn typed_line(menu: &CopyMenu) -> Line<'static> {
    let gray = Style::default().fg(Color::DarkGray);
    if let Some(miss) = &menu.miss {
        Line::from(Span::styled(
            format!("No key starts with `{miss}`."),
            Style::default().fg(Color::LightRed),
        ))
    } else if !menu.typed.is_empty() {
        Line::from(vec![
            Span::styled("Keys that start with: ", gray),
            Span::styled(
                menu.typed.clone(),
                Style::default().fg(Color::LightGreen).bold(),
            ),
        ])
    } else if menu.keys() > 0 {
        Line::from(Span::styled(
            "Type the first letters of a key to jump to it.",
            gray,
        ))
    } else {
        Line::default()
    }
}

pub fn render(app: &mut App, f: &mut Frame) {
    let Some(menu) = app.copy_menu.as_mut() else {
        return;
    };
    let what = match menu.service {
        Service::ParameterStore => "parameter",
        Service::SecretsManager => "secret",
    };

    let screen = f.area();
    let width = WIDTH.min(screen.width.saturating_sub(2));
    // Inside the border and two columns of air on each side.
    let inner_width = width.saturating_sub(6) as usize;

    let note: Vec<Line> = menu
        .note
        .as_ref()
        .map(|note| wrap_text(note, inner_width))
        .unwrap_or_default()
        .into_iter()
        .map(|row| Line::from(Span::styled(row, Style::default().fg(Color::LightMagenta))))
        .collect();
    // The note and an empty row under it.
    let note_height = if note.is_empty() {
        0
    } else {
        note.len() as u16 + 1
    };

    // The border, an empty row above, the rows, an empty row, the line
    // about the letters. A long list of keys scrolls.
    let fixed = 2 + 1 + note_height + 2;
    let room = screen.height.saturating_sub(fixed + 2).max(1);
    let list_height = (menu.choices.len() as u16).min(room);
    let height = (fixed + list_height).min(screen.height);
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    clear_with_air(f, area);

    let title = format!(" Copy from the {what} {} ", menu.name);
    let border_room = width.saturating_sub(2) as usize;
    let hint_fits = Line::from(title.as_str()).width() + HELP_HINT.len() <= border_room;
    let keys: &[&str] = if menu.keys() > 0 {
        &KEYS
    } else {
        &KEYS_WITHOUT_LETTERS
    };
    let more = menu.choices.len() > list_height as usize;
    let mut block = Block::default()
        .title(cut_line(Line::from(title), border_room))
        .title_style(Style::default().bold().fg(Color::LightCyan))
        .title_bottom(
            Line::from(fit_hint(keys, border_room))
                .right_aligned()
                .fg(Color::LightCyan),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::LightCyan))
        .padding(Padding::new(2, 2, 1, 0));
    if hint_fits {
        block = block.title_top(Line::from(HELP_HINT).right_aligned().fg(Color::LightCyan));
    }
    let inner = block.inner(area);
    f.render_widget(block, area);

    let [note_area, list_area, _, typed_area] = Layout::vertical([
        Constraint::Length(note_height),
        Constraint::Length(list_height),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    f.render_widget(Paragraph::new(note), note_area);

    // Two columns go to the mark of the cursor.
    let row_width = inner_width.saturating_sub(2);
    let selected = menu.state.selected();
    let items: Vec<ListItem> = menu
        .choices
        .iter()
        .enumerate()
        .map(|(index, choice)| ListItem::new(row(menu, choice, selected == Some(index), row_width)))
        .collect();
    f.render_stateful_widget(
        List::new(items)
            // One band, on which the label and the key keep their colours.
            .highlight_style(Style::default().bg(SELECTED_BAND).bold())
            .highlight_symbol("> "),
        list_area,
        &mut menu.state,
    );

    let mut typed = typed_line(menu);
    if more && menu.miss.is_none() && menu.typed.is_empty() {
        // The rows that are out of sight are not forgotten.
        let at = menu.state.selected().map_or(0, |index| index + 1);
        typed = Line::from(Span::styled(
            format!(
                "Row {at} of {}. Type the first letters of a key to jump to it.",
                menu.choices.len()
            ),
            Style::default().fg(Color::DarkGray),
        ));
    }
    f.render_widget(Paragraph::new(cut_line(typed, inner_width)), typed_area);
}
