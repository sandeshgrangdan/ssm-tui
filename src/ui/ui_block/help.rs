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

/// Shown in the top-right corner of a view that takes every key for itself,
/// so that the way to this page is on screen there too.
pub const HELP_HINT: &str = " ?: help ";

/// A titled group of `(keys, what they do)` lines.
type Section = (&'static str, &'static [(&'static str, &'static str)]);

const GENERAL: Section = (
    "[ General ]",
    &[
        ("Tab", "switch between the two services"),
        ("j k ↓ ↑", "move in the list, or scroll the content"),
        ("h l ← →", "select the left or right panel"),
        ("g G", "first or last row (also Home and End)"),
        ("PgUp PgDn", "move one screen of rows"),
        ("", "both in the panel that j and k move in"),
        ("s", "sort by name, or by last change"),
        ("", "the bottom of the list says which is on"),
        ("r", "reload the list in the background"),
        ("H", "version history and changes (Shift-h)"),
        ("D", "duplicate under a new name (Shift-d)"),
        ("C", "compare with another environment (Shift-c)"),
        ("y", "copy the whole value to the clipboard"),
        ("c", "copy menu: name, ARN, value or one key"),
        ("z", "copy view: the content alone, to select it"),
        ("m", "turn the mouse on or off"),
        ("?", "show or hide this help"),
        ("Ctrl-c", "quit, from anywhere"),
        ("", "in an edit or a review: asks, twice quits"),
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
        ("h l ← →", "version list or changes panel (also Tab)"),
        ("", "in the changes panel, j and k scroll it"),
        ("PgUp PgDn", "scroll the changes (Space: as PgDn)"),
        ("d", "changes, compared with current, full value"),
        ("g", "show or hide the chart of changes"),
        ("i", "show or hide the details of the version"),
        ("", "a parameter: who changed it, and when"),
        ("/", "only versions that changed a typed text"),
        ("", "a key such as DB_HOST: who changed it"),
        ("", "Enter keeps the filter, Esc takes it off"),
        ("Click", "on a bar or a version selects it"),
        ("y", "copy the value of that version"),
        ("c", "copy the details and the changes shown"),
        ("z", "copy view of the changes shown"),
        ("R", "restore that version, after a review"),
        ("", "it is saved again as a new version"),
        ("m", "mouse off, to select text by dragging"),
        ("Esc q H", "close"),
    ],
);

const SAVE: Section = (
    "[ Before a save ]",
    &[
        ("", "a box shows the change, nothing is saved"),
        ("", "yet; warnings there do not stop the save"),
        ("Enter", "check for a newer version, then save"),
        ("", "production: type the name first"),
        ("Ctrl-e", "edit again, your text is kept"),
        ("Esc", "discard, after a question (y)"),
        ("↓ ↑ PgDn", "scroll the changes (also j k, the wheel)"),
        ("", "AWS refused: the box stays, Enter retries"),
        ("", "no answer: sent once, then read again;"),
        ("", "wait, then Enter: it checks before saving"),
        ("", "name taken: Esc, y goes back to the name"),
    ],
);

const CONFLICT: Section = (
    "[ Changed by someone else ]",
    &[
        ("", "shown when AWS has a newer version"),
        ("Tab", "their change, yours, or the result"),
        ("o", "overwrite theirs, after one more review"),
        ("m", "merge your keys into their text, if safe"),
        ("", "not offered if you changed a comment too"),
        ("Ctrl-e", "edit again, compared with theirs"),
        ("", "a secret: the form takes their value in"),
        ("", "when that is safe, and says so if not"),
        ("Esc", "discard, after a question (y)"),
        ("", "deleted meanwhile: saving creates it again"),
    ],
);

const DUPLICATE: Section = (
    "[ Duplicate ]",
    &[
        ("D", "open the box, with a suggested name"),
        ("Tab", "next of dev, qa, uat, prod in the name"),
        ("", "after prod comes dev again"),
        ("Ctrl-p", "copy into another AWS profile's account"),
        ("", "that one shows a review before it saves"),
        ("← →", "move in the name to edit it"),
        ("Enter", "make the copy and select it"),
        ("Esc", "cancel"),
        ("", "never overwrites an existing name"),
    ],
);

const COMPARE: Section = (
    "[ Compare ]",
    &[
        ("C", "choose what to compare the item with"),
        ("Tab", "next environment: dev, qa, uat, prod"),
        ("Ctrl-p", "another account: the next AWS profile"),
        ("Enter", "read both from AWS and compare them"),
        ("", "not there yet: Enter offers a copy"),
        ("j k ↓ ↑", "move through the keys"),
        ("PgUp PgDn", "move ten keys; g and G: first and last"),
        ("Enter", "both values of the key in full"),
        ("s", "show or hide the keys that are the same"),
        ("v", "show or hide the values of a secret"),
        ("y", "copy this side's value of the key"),
        ("r", "read both from AWS again"),
        ("", "a tick on a key that changed is dropped"),
        ("Esc", "close"),
        ("No keys", "values without keys are compared by line"),
        ("", "a profile is asked with its own login,"),
        ("", "never with the keys of this session"),
    ],
);

const PROMOTE: Section = (
    "[ Promote, from the compare view ]",
    &[
        ("Space", "tick a key: different, or only here"),
        ("a n", "tick all such keys, or none"),
        ("p", "put the ticked keys into the other item"),
        ("", "the rest of its text is not touched;"),
        ("", "p never removes a key on the other side"),
        ("P", "replace its whole value with this side's"),
        ("x", "turn around: promote from there to here"),
        ("", "the arrow at HERE or THERE shows the way"),
        ("", "the review says which of its keys go"),
        ("", "both read this side again first; if it"),
        ("", "changed, the view is new and nothing opens"),
        ("", "both show the change first, in a review"),
        ("v", "in the review: show a secret's values"),
        ("", "(Ctrl-v while you type a name there)"),
        ("", "its type, tier and KMS key are kept"),
    ],
);

const FILTER: Section = (
    "[ Filter ]",
    &[
        ("/", "open the filter box and type"),
        ("↓ ↑", "move in the list while filtering"),
        ("Enter Esc", "close the box, the filter stays on"),
        ("Esc", "in the list: take the filter off"),
        ("", "the matched part of a name is coloured"),
        ("", "so are the matches in the value on screen"),
        ("n N", "next or previous match in the value"),
        ("", "a hidden secret value is not looked into"),
    ],
);

const COPY_MENU: Section = (
    "[ Copy menu ]",
    &[
        ("c", "open it for the selected item"),
        ("j k ↓ ↑", "move; Enter copies the row"),
        ("Letters", "jump to the key that starts with them"),
        ("", "j and k move unless they lead to a key;"),
        ("", "a capital J or K starts a key name"),
        ("Backspace", "take the last letter back"),
        ("PgUp PgDn", "move ten rows; Home, End: first, last"),
        ("Esc", "close"),
        ("", "keys: for a value in JSON or .env form"),
        ("", "a hidden secret: press v first for these"),
        ("", "the message never shows what was copied"),
    ],
);

const COPY_VIEW: Section = (
    "[ Copy view ]",
    &[
        ("z", "open it: the content alone, no borders"),
        ("", "a drag selects text there, as in a shell"),
        ("j k ↓ ↑", "scroll; PgUp, PgDn or Space: one page"),
        ("g G", "top or end (also Home and End)"),
        ("y", "copy the whole value, not the screen"),
        ("", "from the history: that version's value"),
        ("Esc q z", "go back"),
    ],
);

const GOOD_TO_KNOW: Section = (
    "[ Good to know ]",
    &[
        ("Loading", "a box in a corner, the keys keep working"),
        ("Please wait", "an action waits for AWS; so do the keys"),
        ("Messages", "bottom-right, or top-right over a box;"),
        ("", "gone after a few seconds, or with Esc"),
        ("Errors", "shown as a message, the TUI stays open"),
        ("Editor", "from $EDITOR, vim when it is not set"),
        ("Paste", "into a text field only, a list ignores it"),
        ("New name", "green: free; red: taken or not allowed"),
    ],
);

const SESSION: Section = (
    "[ Where you are ]",
    &[
        ("Header", "account, region, who is signed in, profile"),
        ("PROD", "a name or profile with prod, or --prod"),
        ("", "a part prod, prd or production counts,"),
        ("", "not joined to non, not or pre: non-prod"),
        ("--prod", "start option: all of it is production"),
        ("--read-only", "start option: nothing can be changed"),
        ("", "it guards against slips; for real"),
        ("", "protection, use IAM permissions"),
    ],
);

const PARAMETER_STORE: &[Section] = &[
    (
        "[ Parameter Store ]",
        &[
            ("e Enter", "edit the selected parameter in $EDITOR"),
            ("", "opens as .json for { } or a json data type"),
            ("", "and as .env for anything else"),
            ("", "a change is shown before it is saved"),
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
            ("", "in the list: ↓ ↑ or a letter, then Enter"),
            ("", "text or json: starts as {}, edit it after"),
            ("", "other than text or json: asks the value"),
            ("", "json, jsonc and url need the Advanced tier"),
            ("Enter", "show the new parameter before it is added"),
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
            ("", "a deleted parameter can't be restored"),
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
            ("", "and by the values that are shown"),
            ("H", "history reads the values of 20 versions"),
            ("Ctrl-r", "restore a secret scheduled for deletion"),
        ],
    ),
    (
        "[ Secret form (new and edit) ]",
        &[
            ("Ctrl-s", "save; a change is shown first"),
            ("Tab ↓ Enter", "next field"),
            ("Shift-Tab ↑", "previous field"),
            ("Ctrl-n", "add a key/value row"),
            ("Ctrl-x", "remove the current row"),
            ("Ctrl-p", "key/value pairs or plaintext"),
            ("Ctrl-e", "open the value in $EDITOR"),
            ("Esc", "cancel, after a question if you typed"),
        ],
    ),
    (
        "[ Delete Secret ]",
        &[
            ("Ctrl-d", "open the delete box"),
            ("↓ ↑", "change the waiting period (7-30 days)"),
            ("Ctrl-f", "delete now or wait: switches between them"),
            ("Enter", "delete, after typing the secret name"),
            ("Esc", "cancel"),
            ("", "after a wait, Ctrl-r in the list restores"),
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
        section_lines(&[
            GENERAL,
            MOUSE,
            FILTER,
            COPY_MENU,
            COPY_VIEW,
            DUPLICATE,
            GOOD_TO_KNOW,
            SESSION,
        ]),
        section_lines(
            &[
                service_sections,
                &[HISTORY, COMPARE, PROMOTE, SAVE, CONFLICT],
            ]
            .concat(),
        ),
    )
}

/// The whole help as one column, for narrow terminals.
pub fn help_lines(service: Service) -> Vec<Line<'static>> {
    let (mut left, right) = help_columns(service);
    left.push(Line::from(""));
    left.extend(right);
    left
}

/// A column of the given width in the middle of `area`, never wider than
/// it.
fn centered(area: Rect, width: u16) -> Rect {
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
    const GAP: u16 = 4;

    let screen = f.area();
    let (left, right) = help_columns(app.service);
    let (left_width, right_width) = (widest(&left), widest(&right));

    // Two columns when the screen is wide enough, one long column otherwise.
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

    // The page takes the whole screen: pieces of what is under it, left
    // and right of a box, would read as a part of the help.
    let area = screen;
    f.render_widget(ratatui::widgets::Clear, area);

    let block = Block::default()
        .title(format!(" + Help - {} ", app.service.label()))
        .title_style(Style::default().bold().fg(Color::Gray))
        .title_alignment(Alignment::Left)
        .title_bottom(
            Line::from(" j/k ↓/↑ PgDn/PgUp wheel: scroll   Esc, q or ?: close ")
                .right_aligned()
                .fg(Color::LightCyan),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Gray))
        .padding(Padding::new(2, 2, 1, 0));
    // The text stays together in the middle of a wide screen.
    let inner = centered(block.inner(area), text_width);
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
    fn the_help_explains_the_header_production_and_read_only_mode() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            assert!(help.contains("[ Where you are ]"));
            assert!(help.contains("Header: account, region, who is signed in, profile"));
            assert!(help.contains("PROD: a name or profile with prod, or --prod"));
            assert!(help.contains("--prod: start option: all of it is production"));
            assert!(help.contains("--read-only: start option: nothing can be changed"));
            // Read-only mode is no security boundary, and the help says so.
            assert!(help.contains("it guards against slips; for real"));
            assert!(help.contains("protection, use IAM permissions"));
        }
        for (key, description) in SESSION.1 {
            assert!(key.chars().count() <= 11, "{key}");
            assert!(description.chars().count() <= 42, "{description}");
        }
    }

    #[test]
    fn the_help_explains_the_review_of_a_save_and_a_change_by_someone_else() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            assert!(help.contains("[ Before a save ]"));
            assert!(help.contains("Enter: check for a newer version, then save"));
            assert!(help.contains("production: type the name first"));
            assert!(help.contains("Ctrl-e: edit again, your text is kept"));
            assert!(help.contains("Esc: discard, after a question (y)"));
            assert!(help.contains("AWS refused: the box stays, Enter retries"));
            assert!(help.contains("[ Changed by someone else ]"));
            assert!(help.contains("Tab: their change, yours, or the result"));
            assert!(help.contains("o: overwrite theirs, after one more review"));
            assert!(help.contains("m: merge your keys into their text, if safe"));
        }
        let ps = text(&help_lines(Service::ParameterStore));
        assert!(ps.contains("Enter: show the new parameter before it is added"));
        let sm = text(&help_lines(Service::SecretsManager));
        assert!(sm.contains("Ctrl-s: save; a change is shown first"));
        assert!(sm.contains("Esc: cancel, after a question if you typed"));
    }

    #[test]
    fn the_help_says_the_rules_that_guard_a_save() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            // What counts as production, and what does not.
            assert!(help.contains("a part prod, prd or production counts,"));
            assert!(help.contains("not joined to non, not or pre: non-prod"));
            // Ctrl-c does not throw an edited text away at once.
            assert!(help.contains("Ctrl-c: quit, from anywhere"));
            assert!(help.contains("in an edit or a review: asks, twice quits"));
            // A write is sent once.
            assert!(help.contains("no answer: sent once, then read again;"));
            assert!(help.contains("wait, then Enter: it checks before saving"));
            assert!(help.contains("name taken: Esc, y goes back to the name"));
            // The merge and the form after a conflict.
            assert!(help.contains("not offered if you changed a comment too"));
            assert!(help.contains("a secret: the form takes their value in"));
            assert!(help.contains("when that is safe, and says so if not"));
            assert!(help.contains("deleted meanwhile: saving creates it again"));
        }
        for section in [GENERAL, SAVE, CONFLICT, SESSION] {
            for (key, description) in section.1 {
                assert!(key.chars().count() <= 11, "{key}");
                assert!(description.chars().count() <= 42, "{description}");
            }
        }
    }

    #[test]
    fn the_help_explains_comparing() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            assert!(help.contains("C: compare with another environment (Shift-c)"));
            assert!(help.contains("[ Compare ]"));
            assert!(help.contains("Tab: next environment: dev, qa, uat, prod"));
            assert!(help.contains("Ctrl-p: another account: the next AWS profile"));
            assert!(help.contains("Enter: read both from AWS and compare them"));
            assert!(help.contains("not there yet: Enter offers a copy"));
            assert!(help.contains("s: show or hide the keys that are the same"));
            assert!(help.contains("v: show or hide the values of a secret"));
            assert!(help.contains("y: copy this side's value of the key"));
            assert!(help.contains("r: read both from AWS again"));
        }
        for (key, description) in GENERAL.1 {
            assert!(key.chars().count() <= 11, "{key}");
            assert!(description.chars().count() <= 42, "{description}");
        }
    }

    #[test]
    fn the_help_explains_moving_sorting_finding_and_the_copy_menu() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            assert!(help.contains("g G: first or last row (also Home and End)"));
            assert!(help.contains("PgUp PgDn: move one screen of rows"));
            assert!(help.contains("s: sort by name, or by last change"));
            assert!(help.contains("c: copy menu: name, ARN, value or one key"));
            assert!(help.contains("Esc: in the list: take the filter off"));
            assert!(help.contains("n N: next or previous match in the value"));
            assert!(help.contains("a hidden secret value is not looked into"));
            assert!(help.contains("[ Copy menu ]"));
            assert!(help.contains("Letters: jump to the key that starts with them"));
            assert!(help.contains("a hidden secret: press v first for these"));
            assert!(help.contains("/: only versions that changed a typed text"));
            assert!(help.contains("Enter keeps the filter, Esc takes it off"));
        }
    }

    #[test]
    fn every_help_line_keeps_to_the_width_of_its_column() {
        let sections = [
            PARAMETER_STORE,
            SECRETS_MANAGER,
            &[
                GENERAL,
                MOUSE,
                FILTER,
                COPY_MENU,
                COPY_VIEW,
                DUPLICATE,
                GOOD_TO_KNOW,
                SESSION,
                SAVE,
                CONFLICT,
                COMPARE,
                PROMOTE,
                HISTORY,
            ],
        ]
        .concat();
        for (_, keys) in sections {
            for (key, description) in keys {
                assert!(key.chars().count() <= 11, "{key}");
                assert!(description.chars().count() <= 42, "{description}");
            }
        }
    }

    #[test]
    fn the_help_names_the_keys_that_were_documented_nowhere() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            // The copy view has a section of its own.
            assert!(help.contains("[ Copy view ]"));
            assert!(help.contains("j k ↓ ↑: scroll; PgUp, PgDn or Space: one page"));
            assert!(help.contains("y: copy the whole value, not the screen"));
            assert!(help.contains("Esc q z: go back"));
            // The history view: Tab, the page keys, and H closes it too.
            assert!(help.contains("h l ← →: version list or changes panel (also Tab)"));
            assert!(help.contains("PgUp PgDn: scroll the changes (Space: as PgDn)"));
            assert!(help.contains("Esc q H: close"));
            // A secret has no "who" in its details.
            assert!(help.contains("i: show or hide the details of the version"));
            assert!(help.contains("PgUp PgDn: move ten rows; Home, End: first, last"));
            assert!(help.contains("after prod comes dev again"));
            assert!(help.contains("Please wait: an action waits for AWS; so do the keys"));
            assert!(help.contains("New name: green: free; red: taken or not allowed"));
        }

        let ps = text(&help_lines(Service::ParameterStore));
        assert!(ps.contains("in the list: ↓ ↑ or a letter, then Enter"));
        assert!(ps.contains("text or json: starts as {}, edit it after"));

        let sm = text(&help_lines(Service::SecretsManager));
        assert!(sm.contains("and by the values that are shown"));
        assert!(sm.contains("H: history reads the values of 20 versions"));
        // Ctrl-f does not delete: it switches, and Enter still deletes.
        assert!(sm.contains("Ctrl-f: delete now or wait: switches between them"));
        // Ctrl-r is a key of the list, not of the delete box.
        let list = sm.find("[ Secrets Manager ]").unwrap();
        let form = sm.find("[ Secret form (new and edit) ]").unwrap();
        let restore = sm.find("Ctrl-r: restore a secret").unwrap();
        assert!(list < restore && restore < form);
        let delete = sm.find("[ Delete Secret ]").unwrap();
        assert!(sm[delete..].contains("Esc: cancel"));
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
    fn parameter_store_help_says_which_data_types_need_the_advanced_tier() {
        let help = text(&help_lines(Service::ParameterStore));
        assert!(help.contains("json, jsonc and url need the Advanced tier"));
    }

    #[test]
    fn parameter_store_help_explains_the_editor_file_type() {
        let help = text(&help_lines(Service::ParameterStore));
        assert!(help.contains("opens as .json for { } or a json data type"));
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
    fn help_explains_quitting_pasting_and_that_a_deletion_is_final() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            assert!(help.contains("Ctrl-c: quit, from anywhere"));
            assert!(help.contains("Paste: into a text field only, a list ignores it"));
            assert!(help.contains("?: show or hide this help"));
            assert!(help.contains("Messages: bottom-right, or top-right over a box;"));
        }

        let help = text(&help_lines(Service::ParameterStore));
        assert!(help.contains("Enter: delete, after typing the parameter name"));
        assert!(help.contains("a deleted parameter can't be restored"));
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

    #[test]
    fn the_help_explains_promoting_and_restoring() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let help = text(&help_lines(service));
            assert!(help.contains("[ Promote, from the compare view ]"));
            assert!(help.contains("Space: tick a key: different, or only here"));
            assert!(help.contains("a n: tick all such keys, or none"));
            assert!(help.contains("p: put the ticked keys into the other item"));
            assert!(help.contains("P: replace its whole value with this side's"));
            // What P does and p never does, and what both check first.
            assert!(help.contains("p never removes a key on the other side"));
            assert!(help.contains("the review says which of its keys go"));
            assert!(help.contains("both read this side again first; if it"));
            assert!(help.contains("v: in the review: show a secret's values"));
            assert!(help.contains("a tick on a key that changed is dropped"));
            assert!(help.contains("never with the keys of this session"));
            assert!(help.contains("R: restore that version, after a review"));
        }
    }
}
