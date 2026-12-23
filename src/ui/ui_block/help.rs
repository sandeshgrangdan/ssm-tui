use crate::app::{App, Service};

use layout::Flex;
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};

pub fn popup_area(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let vertical = Layout::vertical([Constraint::Percentage(percent_y)]).flex(layout::Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Percentage(percent_x)]).flex(Flex::Center);
    let [area] = vertical.areas(area);
    let [area] = horizontal.areas(area);
    area
}

/// A titled group of `(keys, what they do)` lines.
type Section = (&'static str, &'static [(&'static str, &'static str)]);

const GENERAL: Section = (
    "[ General ]",
    &[
        ("Tab", "switch between the two services"),
        ("j k ↓ ↑", "move in the list, or scroll the content"),
        ("h l ← →", "select the left or right panel"),
        ("r", "reload the list in the background"),
        ("H", "version history and changes (Shift-h)"),
        ("D", "duplicate under a new name (Shift-d)"),
        ("y", "copy the whole value to the clipboard"),
        ("z", "copy view: the content alone, to select it"),
        ("m", "turn the mouse on or off"),
        ("?", "show or hide this help"),
        ("Ctrl-c", "quit"),
    ],
);

const MOUSE: Section = (
    "[ Mouse ]",
    &[
        ("Wheel", "scroll what is under the pointer"),
        ("Click", "select a list item or a panel"),
        ("Shift-drag", "select text while the mouse is on"),
        ("Option-drag", "the same in iTerm2 (Fn-drag in Terminal)"),
        ("Drag", "select text after m turned the mouse off"),
    ],
);

const HISTORY: Section = (
    "[ History view ]",
    &[
        ("j k ↓ ↑", "older or newer version"),
        ("h l ← →", "version list or changes panel"),
        ("d", "changes, compared with current, full value"),
        ("g", "show or hide the chart of changes"),
        ("i", "show or hide who changed it and when"),
        ("Click", "on a bar or a version selects it"),
        ("y", "copy the value of that version"),
        ("c", "copy the details and the changes shown"),
        ("z", "copy view of the changes shown"),
        ("m", "mouse off, to select text by dragging"),
        ("Esc q", "close"),
    ],
);

const DUPLICATE: Section = (
    "[ Duplicate ]",
    &[
        ("D", "open the box, with a suggested name"),
        ("Tab", "next of dev, qa, uat, prod in the name"),
        ("← →", "move in the name to edit it"),
        ("Enter", "make the copy and select it"),
        ("Esc", "cancel"),
        ("", "never overwrites an existing name"),
    ],
);

const FILTER: Section = (
    "[ Filter ]",
    &[
        ("/", "open the filter box and type"),
        ("↓ ↑", "move in the list while filtering"),
        ("Enter Esc", "close the box, the filter stays on"),
    ],
);

const GOOD_TO_KNOW: Section = (
    "[ Good to know ]",
    &[
        ("Loading", "a box top-right, the keys keep working"),
        ("Messages", "top-right, gone after a few seconds"),
        ("Errors", "shown as a message, the TUI stays open"),
        ("Editor", "from $EDITOR, vim when it is not set"),
    ],
);

const PARAMETER_STORE: &[Section] = &[
    (
        "[ Parameter Store ]",
        &[
            ("e Enter", "edit the selected parameter in $EDITOR"),
            ("", "opens as .json when the value is in { }"),
            ("", "and as .env for anything else"),
            ("/", "filter by name or by content"),
        ],
    ),
    (
        "[ Add Parameter ]",
        &[
            ("a", "open the add form"),
            ("↓ ↑", "switch between name and description"),
            ("Ctrl-s", "change the type (String, SecureString...)"),
            ("Ctrl-t", "change the tier (Standard, Advanced...)"),
            ("Ctrl-d", "pick the data type from a list"),
            ("", "other than text or json: asks the value"),
            ("Enter", "add, then select the new parameter"),
            ("Esc", "cancel"),
            ("", "an existing name is never overwritten"),
        ],
    ),
    (
        "[ Delete Parameter ]",
        &[
            ("Ctrl-d", "open the delete box"),
            ("Enter", "delete, after typing the parameter name"),
            ("Esc", "cancel"),
        ],
    ),
];

const SECRETS_MANAGER: &[Section] = &[
    (
        "[ Secrets Manager ]",
        &[
            ("v", "show the secret value, or hide it"),
            ("p", "key/value view or plaintext view"),
            ("a", "store a new secret"),
            ("e Enter", "edit the selected secret"),
            ("/", "filter by name, description or tags"),
        ],
    ),
    (
        "[ Secret form (new and edit) ]",
        &[
            ("Ctrl-s", "save"),
            ("Tab ↓ Enter", "next field"),
            ("Shift-Tab ↑", "previous field"),
            ("Ctrl-n", "add a key/value row"),
            ("Ctrl-x", "remove the current row"),
            ("Ctrl-p", "key/value pairs or plaintext"),
            ("Ctrl-e", "open the value in $EDITOR"),
            ("Esc", "cancel"),
        ],
    ),
    (
        "[ Delete Secret ]",
        &[
            ("Ctrl-d", "open the delete box"),
            ("↓ ↑", "change the waiting period (7-30 days)"),
            ("Ctrl-f", "delete now, without a waiting period"),
            ("Enter", "delete, after typing the secret name"),
            ("Ctrl-r", "restore a secret scheduled for deletion"),
        ],
    ),
];

/// Draws sections as lines, with the keys right-aligned in one column.
fn section_lines(sections: &[Section]) -> Vec<Line<'static>> {
    let title_style = Style::default().bold().fg(Color::Yellow);
    let key_style = Style::default().fg(Color::LightCyan);
    let desc_style = Style::default().fg(Color::Gray);

    let key_width = sections
        .iter()
        .flat_map(|(_, keys)| keys.iter())
        .map(|(key, _)| key.chars().count())
        .max()
        .unwrap_or(0);

    let mut text = vec![];
    for (index, (title, keys)) in sections.iter().enumerate() {
        if index > 0 {
            text.push(Line::from(""));
        }
        text.push(Line::from(Span::styled(*title, title_style)));
        for (key, description) in keys.iter() {
            // A line without a key continues the one above it.
            let separator = if key.is_empty() { "  " } else { ": " };
            text.push(Line::from(vec![
                Span::styled(format!("{key:>key_width$}{separator}"), key_style),
                Span::styled(*description, desc_style),
            ]));
        }
    }
    text
}

/// The help in two columns: what works everywhere on the left, the service
/// on screen on the right.
pub fn help_columns(service: Service) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
    let service_sections = match service {
        Service::ParameterStore => PARAMETER_STORE,
        Service::SecretsManager => SECRETS_MANAGER,
    };
    (
        section_lines(&[GENERAL, MOUSE, FILTER, DUPLICATE, GOOD_TO_KNOW]),
        section_lines(&[service_sections, &[HISTORY]].concat()),
    )
}

/// The whole help as one column, for narrow terminals.
pub fn help_lines(service: Service) -> Vec<Line<'static>> {
    let (mut left, right) = help_columns(service);
    left.push(Line::from(""));
    left.extend(right);
    left
}

/// A box of the given size in the middle of `area`, never larger than it.
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [area] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(Flex::Center)
        .areas(area);
    let [area] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(Flex::Center)
        .areas(area);
    area
}

fn widest(lines: &[Line]) -> u16 {
    lines.iter().map(Line::width).max().unwrap_or(0) as u16
}

pub fn render(app: &mut App, f: &mut Frame) {
    // Borders plus padding around the text.
    const FRAME_WIDTH: u16 = 6;
    const FRAME_HEIGHT: u16 = 3;
    const GAP: u16 = 4;

    let screen = f.area();
    let (left, right) = help_columns(app.service);
    let (left_width, right_width) = (widest(&left), widest(&right));

    // Two columns when the screen is wide enough, one long column otherwise.
    // The box is only as large as the text needs.
    let two_columns = screen.width >= left_width + GAP + right_width + FRAME_WIDTH;
    let (left, right) = if two_columns {
        (left, right)
    } else {
        (help_lines(app.service), vec![])
    };
    let text_width = if two_columns {
        left_width + GAP + right_width
    } else {
        left_width.max(right_width)
    };
    let text_height = left.len().max(right.len()) as u16;
    let area = centered(
        screen,
        text_width + FRAME_WIDTH,
        (text_height + FRAME_HEIGHT).min(screen.height.saturating_sub(2)),
    );

    f.render_widget(ratatui::widgets::Clear, area); //this clears out the background

    let block = Block::default()
        .title(format!(" + Help - {} ", app.service.label()))
        .title_style(Style::default().bold().fg(Color::Gray))
        .title_alignment(Alignment::Left)
        .title_bottom(
            Line::from(" j/k or wheel: scroll   Esc, q or ?: close ")
                .right_aligned()
                .fg(Color::LightCyan),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Gray))
        .padding(Padding::new(2, 2, 1, 0));
    let inner = block.inner(area);
    f.render_widget(block, area);

    // Stop scrolling when the last line is on screen.
    app.help_max_scroll = text_height.saturating_sub(inner.height);
    app.help_scroll = app.help_scroll.min(app.help_max_scroll);
    let scroll = (app.help_scroll, 0);

    if two_columns {
        let [left_area, _, right_area] = Layout::horizontal([
            Constraint::Length(left_width),
            Constraint::Length(GAP),
            Constraint::Min(0),
        ])
        .areas(inner);
        f.render_widget(Paragraph::new(left).scroll(scroll), left_area);
        f.render_widget(Paragraph::new(right).scroll(scroll), right_area);
    } else {
        f.render_widget(Paragraph::new(left).scroll(scroll), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn help_is_specific_to_the_service() {
        let ps = text(&help_lines(Service::ParameterStore));
        assert!(ps.contains("[ Add Parameter ]"));
        assert!(!ps.contains("[ Delete Secret ]"));

        let sm = text(&help_lines(Service::SecretsManager));
        assert!(sm.contains("[ Delete Secret ]"));
        assert!(!sm.contains("[ Add Parameter ]"));
    }

    #[test]
    fn both_services_explain_switching_mouse_and_messages() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            assert!(help.contains("Tab: switch between"));
            assert!(help.contains("Wheel: scroll what is under the pointer"));
            assert!(help.contains("Errors: shown as a message, the TUI stays open"));
        }
    }

    #[test]
    fn parameter_store_help_explains_the_editor_file_type() {
        let help = text(&help_lines(Service::ParameterStore));
        assert!(help.contains("opens as .json when the value is in { }"));
        assert!(help.contains("an existing name is never overwritten"));
    }

    #[test]
    fn general_keys_are_in_the_left_column_and_the_service_in_the_right() {
        let (left, right) = help_columns(Service::SecretsManager);
        assert!(text(&left).contains("[ General ]"));
        assert!(!text(&left).contains("[ Secrets Manager ]"));
        assert!(text(&right).contains("[ Secrets Manager ]"));
    }

    #[test]
    fn two_columns_fit_a_120_column_terminal() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let (left, right) = help_columns(service);
            assert!(widest(&left) + 4 + widest(&right) + 6 <= 120);
        }
    }

    #[test]
    fn help_explains_the_history_view() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            assert!(help.contains("H: version history and changes (Shift-h)"));
            assert!(help.contains("[ History view ]"));
            assert!(help.contains("d: changes, compared with current, full value"));
        }
    }

    #[test]
    fn help_explains_how_to_copy_text() {
        let help = text(&help_lines(Service::ParameterStore));
        assert!(help.contains("y: copy the whole value to the clipboard"));
        assert!(help.contains("m: turn the mouse on or off"));
        assert!(help.contains("Drag: select text after m turned the mouse off"));
    }

    #[test]
    fn keys_are_right_aligned_in_each_column() {
        let lines = section_lines(&[GENERAL]);
        let colons: Vec<usize> = lines[1..]
            .iter()
            .map(|line| line.spans[0].content.chars().count())
            .collect();
        assert!(colons.windows(2).all(|pair| pair[0] == pair[1]));
    }
}
