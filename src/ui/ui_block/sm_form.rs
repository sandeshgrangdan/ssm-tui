use crate::app::{
    input::user_input::UserInput,
    secrets::form::{visible_window, Focus, FormMode, SecretForm},
    App,
};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
};

use super::help::popup_area;
use super::status::wrap_text;

const FOCUSED: Color = Color::LightRed;
const NORMAL: Color = Color::Gray;

fn border_color(focused: bool) -> Color {
    if focused {
        FOCUSED
    } else {
        NORMAL
    }
}

/// A one-line bordered text field. Returns where the cursor goes.
fn text_field(
    f: &mut Frame,
    area: Rect,
    title: &str,
    input: &UserInput,
    color: Color,
    text_color: Color,
) -> Position {
    // Two border columns, one column of padding and the "> " prompt.
    let width = area.width.saturating_sub(5) as usize;
    let (visible, cursor) = visible_window(&input.input, input.character_index, width);

    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::White)),
            Span::styled(visible, Style::default().fg(text_color)),
        ]))
        .block(
            Block::default()
                .title(title.to_string())
                .title_style(Style::default().bold().fg(color))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(color))
                .padding(Padding::new(1, 0, 0, 0)),
        ),
        area,
    );

    Position::new(area.x + 4 + cursor as u16, area.y + 1)
}

/// One cell of the key/value table, padded to `width`. Returns the cursor
/// column inside the cell.
fn cell(input: &UserInput, focused: bool, width: usize, color: Color) -> (Span<'static>, usize) {
    let cursor = if focused { input.character_index } else { 0 };
    let (visible, column) = visible_window(&input.input, cursor, width);

    let style = if focused {
        Style::default().fg(Color::White).bold().underlined()
    } else {
        Style::default().fg(color)
    };
    (Span::styled(format!("{visible:<width$}"), style), column)
}

/// The key/value rows. Returns where the cursor goes, if it is in a row.
fn key_value_rows(f: &mut Frame, inner: Rect, form: &SecretForm) -> Option<Position> {
    let separator = " │ ";
    let key_width = ((inner.width as usize) * 35 / 100).max(8);
    let value_width = (inner.width as usize).saturating_sub(2 + key_width + separator.len());
    let dim = Style::default().fg(Color::DarkGray);
    let header = Style::default().fg(Color::Yellow).bold();

    let mut lines = vec![Line::from(vec![
        Span::raw("  "),
        Span::styled(format!("{:<key_width$}", "Key"), header),
        Span::styled(separator, dim),
        Span::styled("Value", header),
    ])];

    let focused_row = match form.focus {
        Focus::Key(index) | Focus::Value(index) => Some(index),
        _ => None,
    };

    // Scroll so that the focused row stays on screen.
    let visible_rows = inner.height.saturating_sub(1) as usize;
    let offset = focused_row.map_or(0, |index| (index + 1).saturating_sub(visible_rows));
    let mut cursor = None;

    for (index, row) in form.rows.iter().enumerate().skip(offset).take(visible_rows) {
        let key_focused = form.focus == Focus::Key(index);
        let value_focused = form.focus == Focus::Value(index);
        let (key, key_column) = cell(&row.key, key_focused, key_width, Color::LightGreen);
        let (value, value_column) = cell(&row.value, value_focused, value_width, Color::LightCyan);

        let y = inner.y + 1 + (index - offset) as u16;
        if key_focused {
            cursor = Some(Position::new(inner.x + 2 + key_column as u16, y));
        } else if value_focused {
            let x = inner.x + (2 + key_width + 3 + value_column) as u16;
            cursor = Some(Position::new(x, y));
        }

        let marker = if focused_row == Some(index) {
            "> "
        } else {
            "  "
        };
        lines.push(Line::from(vec![
            Span::styled(marker, Style::default().fg(Color::White)),
            key,
            Span::styled(separator, dim),
            value,
        ]));
    }

    f.render_widget(Paragraph::new(lines), inner);
    cursor
}

/// The plaintext value. Returns where the cursor goes, if it can be typed in.
fn plaintext_value(f: &mut Frame, inner: Rect, form: &SecretForm) -> Option<Position> {
    let dim = Style::default().fg(Color::DarkGray);

    if form.plaintext_is_multiline() {
        let mut lines = vec![
            Line::from(Span::styled(
                "This value has several lines. Press Ctrl-e to edit it in $EDITOR.",
                dim,
            )),
            Line::from(""),
        ];
        lines.extend(
            form.plaintext
                .input
                .lines()
                .map(|line| Line::from(line.to_string())),
        );
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(Color::LightCyan)),
            inner,
        );
        return None;
    }

    let width = inner.width.saturating_sub(2) as usize;
    let (visible, column) =
        visible_window(&form.plaintext.input, form.plaintext.character_index, width);

    f.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled("> ", Style::default().fg(Color::White)),
                Span::styled(visible, Style::default().fg(Color::LightCyan)),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "Type the value here, or press Ctrl-e to write several lines in $EDITOR.",
                dim,
            )),
        ]),
        inner,
    );

    (form.focus == Focus::Plaintext).then(|| Position::new(inner.x + 2 + column as u16, inner.y))
}

/// The keys of the form, as rows of at most `width` columns. A key with
/// what it does is never broken over two rows, and none is cut at the edge.
fn hint_rows(pairs: &[(&'static str, &'static str)], width: usize) -> Vec<Line<'static>> {
    const GAP: usize = 3;
    let key = Style::default().fg(Color::LightCyan);
    let mut rows: Vec<Vec<Span>> = vec![vec![]];
    let mut used = 0;
    for (keys, action) in pairs {
        let length = Line::from(format!("{keys} {action}")).width();
        if used > 0 && used + GAP + length > width {
            rows.push(vec![]);
            used = 0;
        }
        let row = rows.last_mut().expect("there is always a row");
        if used > 0 {
            row.push(Span::raw(" ".repeat(GAP)));
            used += GAP;
        }
        row.push(Span::styled(*keys, key));
        row.push(Span::raw(format!(" {action}")));
        used += length;
    }
    rows.into_iter().map(Line::from).collect()
}

pub fn render(app: &mut App, f: &mut Frame) {
    let Some(form) = app.secrets.form.as_ref() else {
        return;
    };

    let area = popup_area(f.area(), 80, 80);
    f.render_widget(Clear, area);

    let hints = hint_rows(
        &[
            // A changed secret is shown in the review box first.
            (
                "Ctrl-s",
                if form.mode == FormMode::Edit {
                    "review"
                } else {
                    "save"
                },
            ),
            ("Tab/↓/Enter", "next field"),
            ("Shift-Tab/↑", "previous field"),
            ("Esc", "cancel"),
            ("Ctrl-n", "add row"),
            ("Ctrl-x", "remove row"),
            ("Ctrl-p", "key/value ⇄ plaintext"),
            ("Ctrl-e", "open in $EDITOR"),
        ],
        area.width.saturating_sub(4) as usize,
    );
    // After a conflict: what this form holds of the two changes.
    let note: Vec<Line> = form.note.as_deref().map_or(vec![], |note| {
        let mut rows = wrap_text(note, area.width.saturating_sub(2) as usize);
        rows.truncate(2);
        rows.into_iter()
            .map(|row| {
                Line::from(Span::styled(
                    format!(" {row}"),
                    Style::default().fg(Color::LightMagenta).bold(),
                ))
            })
            .collect()
    });

    let [name_area, description_area, note_area, value_area, hint_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(note.len() as u16),
        Constraint::Min(5),
        Constraint::Length(hints.len() as u16 + 2),
    ])
    .areas(area);
    f.render_widget(Paragraph::new(note), note_area);

    let mut cursor = None;

    // Secret name
    let (name_title, name_color) = match form.mode {
        FormMode::Create => (
            " + Store a new secret - Secret name ",
            border_color(form.focus == Focus::Name),
        ),
        FormMode::Edit => (
            " Edit secret - Secret name (can't be changed) ",
            Color::DarkGray,
        ),
    };
    // The name of a new secret is checked on every key: green when it is
    // free, red when a secret with that name already exists.
    let name_check = (form.mode == FormMode::Create).then(|| app.check_new_name(&form.name.input));
    let name_text = name_check
        .as_ref()
        .map(super::status::name_color)
        .unwrap_or(Color::Gray);
    let position = text_field(f, name_area, name_title, &form.name, name_color, name_text);
    if let Some(check) = &name_check {
        super::status::render_name_check(check, f, name_area);
    }
    if form.focus == Focus::Name {
        cursor = Some(position);
    }

    // Description
    let description_focused = form.focus == Focus::Description;
    let position = text_field(
        f,
        description_area,
        " Description (optional) ",
        &form.description,
        border_color(description_focused),
        Color::Reset,
    );
    if description_focused {
        cursor = Some(position);
    }

    // Secret value, with the console's Key/value and Plaintext tabs.
    let value_focused = matches!(
        form.focus,
        Focus::Key(_) | Focus::Value(_) | Focus::Plaintext
    );
    let value_color = border_color(value_focused);
    let tab = |label: &'static str, active: bool| {
        if active {
            Span::styled(
                label,
                Style::default().fg(Color::LightMagenta).bold().reversed(),
            )
        } else {
            Span::styled(label, Style::default().fg(Color::DarkGray))
        }
    };

    let block = Block::default()
        .title(
            Line::from(" Secret value ")
                .left_aligned()
                .fg(value_color)
                .bold(),
        )
        .title(
            Line::from(vec![
                tab(" Key/value ", form.kv_mode),
                Span::raw(" "),
                tab(" Plaintext ", !form.kv_mode),
                Span::raw(" "),
            ])
            .right_aligned(),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(value_color))
        .padding(Padding::horizontal(1));
    let inner = block.inner(value_area);
    f.render_widget(block, value_area);

    let position = if form.kv_mode {
        key_value_rows(f, inner, form)
    } else {
        plaintext_value(f, inner, form)
    };
    if value_focused {
        cursor = position;
    }

    // Keys
    f.render_widget(
        Paragraph::new(hints)
            .style(Style::default().fg(Color::Gray))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Gray))
                    .padding(Padding::horizontal(1)),
            ),
        hint_area,
    );

    if let Some(position) = cursor {
        f.set_cursor_position(position);
    }
}
