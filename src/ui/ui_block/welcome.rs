//! The first screen: a quick start in the right panel while no row is
//! selected. It is written for the screen and fits a terminal of 80 x 24
//! without scrolling.

use crate::app::{App, SelectedTab, Service};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};

pub const BANNER: &str = r"                              __        _
   ______________ ___        / /___  __(_)
  / ___/ ___/ __ `__ \______/ __/ / / / /
 (__  |__  ) / / / / /_____/ /_/ /_/ / /
/____/____/_/ /_/ /_/      \__/\__,_/_/";

/// Where a problem is reported: the issues page of the repository.
const ISSUES: &str = "github.com/sandeshgrangdan/ssm-tui/issues";

/// The keys that a new user needs first, for the list on screen. In
/// read-only mode the keys that change something are left out.
fn first_keys(service: Service, read_only: bool) -> Vec<(&'static str, &'static str)> {
    let mut keys = vec![
        ("j k ↓ ↑", "move in the list, the value shows here"),
        ("/", "filter the list by a text"),
    ];
    match (service, read_only) {
        (Service::ParameterStore, false) => keys.extend([
            ("e Enter", "edit the selected parameter"),
            ("a", "add a parameter"),
        ]),
        (Service::SecretsManager, false) => keys.extend([
            ("v", "show the secret value, or hide it"),
            ("e Enter", "edit the selected secret"),
            ("a", "store a new secret"),
        ]),
        (Service::ParameterStore, true) => {}
        (Service::SecretsManager, true) => keys.push(("v", "show the secret value, or hide it")),
    }
    keys.extend([
        ("H", "history: who changed what, and when"),
        ("?", "help: every key"),
    ]);
    keys
}

/// The quick start as lines. `airy` adds empty lines between its parts and
/// gives the address its own line; `banner` puts the name on top.
pub fn lines(service: Service, read_only: bool, airy: bool, banner: bool) -> Vec<Line<'static>> {
    let text = Style::default().fg(Color::Gray);
    let name = Style::default().fg(Color::White).bold();
    let key = Style::default().fg(Color::LightCyan);
    let mut lines: Vec<Line<'static>> = vec![];

    if banner {
        lines.extend(
            BANNER
                .lines()
                .map(|row| Line::from(Span::styled(row, Style::default().fg(Color::LightCyan)))),
        );
        lines.push(Line::default());
    }

    lines.push(Line::from(vec![
        Span::styled("Two lists: ", text),
        Span::styled("Parameter Store", name),
        Span::styled(" and ", text),
        Span::styled("Secrets Manager", name),
        Span::styled(".", text),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Tab", key),
        Span::styled(" switches between them. This is ", text),
        Span::styled(service.label(), name),
        Span::styled(".", text),
    ]));
    if airy {
        lines.push(Line::default());
    }

    let keys = first_keys(service, read_only);
    let key_width = keys
        .iter()
        .map(|(keys, _)| keys.chars().count())
        .max()
        .unwrap_or(0);
    for (keys, what) in keys {
        lines.push(Line::from(vec![
            Span::styled(format!("{keys:>key_width$}: "), key),
            Span::styled(what, text),
        ]));
    }
    if read_only {
        lines.push(Line::from(Span::styled(
            "Read-only mode: nothing can be changed.",
            Style::default().fg(Color::Yellow),
        )));
    }
    if airy {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            "Found a problem? Please report it here:",
            text,
        )));
        lines.push(Line::from(Span::styled(format!("https://{ISSUES}"), key)));
    } else {
        lines.push(Line::from(vec![
            Span::styled("Problems: ", text),
            Span::styled(ISSUES, key),
        ]));
    }
    lines
}

pub fn render_details(app: &mut App, f: &mut Frame, layout: Rect) {
    let border_style = match app.selected_tab {
        SelectedTab::Details => Style::default().fg(Color::LightRed),
        _ => Style::default().fg(Color::Gray),
    };
    let block = Block::default()
        .title(Span::styled(
            " Quick start ",
            Style::default().fg(Color::Yellow),
        ))
        .borders(Borders::ALL)
        .border_style(border_style)
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1));
    let inner = block.inner(layout);
    f.render_widget(block, layout);

    // The fullest text that fits: with the name on top on a tall screen,
    // without empty lines on a small one.
    let (service, read_only) = (app.service, app.session.read_only);
    let rows = inner.height as usize;
    let text = [(true, true), (true, false), (false, false)]
        .into_iter()
        .map(|(airy, banner)| lines(service, read_only, airy, banner))
        .find(|lines| lines.len() <= rows)
        .unwrap_or_else(|| lines(service, read_only, false, false));
    f.render_widget(Paragraph::new(text), inner);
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
    fn the_quick_start_names_the_lists_the_first_keys_and_the_issues_page() {
        let text = text(&lines(Service::ParameterStore, false, true, false));
        assert!(text.contains("Two lists: Parameter Store and Secrets Manager."));
        assert!(text.contains("Tab switches between them. This is Parameter Store."));
        for key in [
            "j k ↓ ↑: move",
            "/: filter",
            "e Enter: edit",
            "a: add",
            "H: history",
            "?: help: every key",
        ] {
            assert!(text.contains(key), "{key}");
        }
        assert!(text.contains("https://github.com/sandeshgrangdan/ssm-tui/issues"));
    }

    #[test]
    fn the_quick_start_follows_the_list_on_screen() {
        let text = text(&lines(Service::SecretsManager, false, true, false));
        assert!(text.contains("This is Secrets Manager."));
        assert!(text.contains("v: show the secret value, or hide it"));
        assert!(text.contains("a: store a new secret"));
    }

    #[test]
    fn in_read_only_mode_the_quick_start_leaves_the_write_keys_out() {
        for service in [Service::ParameterStore, Service::SecretsManager] {
            let text = text(&lines(service, true, true, false));
            assert!(!text.contains("edit") && !text.contains(" a: "), "{text}");
            assert!(text.contains("Read-only mode: nothing can be changed."));
            assert!(text.contains("H: history"));
        }
    }

    #[test]
    fn every_form_of_the_quick_start_fits_the_panel_of_a_screen_of_80_columns() {
        // The right panel of a screen of 80 x 24: 54 columns and 13 rows
        // inside the border, and a column of air on each side.
        for service in [Service::ParameterStore, Service::SecretsManager] {
            for read_only in [false, true] {
                for (airy, banner) in [(true, true), (true, false), (false, false)] {
                    for line in lines(service, read_only, airy, banner) {
                        assert!(line.width() <= 52, "{line}");
                    }
                }
                assert!(lines(service, read_only, true, false).len() <= 13);
                // With the filter box open the panel has three rows less.
                assert!(lines(service, read_only, false, false).len() <= 10);
            }
        }
    }
}
