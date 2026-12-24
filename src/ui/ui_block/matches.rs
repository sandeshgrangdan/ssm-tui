//! Shows where the filter text is found: in the names of a list, and in the
//! value panel, which also scrolls to the place that `n` and `N` are at.

use std::ops::Range;

use crate::app::{find::find_matches, App};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Scrollbar, ScrollbarOrientation, ScrollbarState},
};

use super::{
    status::{cut_line, prod_tag},
    wrap::{text_of, wrap_ranges},
};

/// A place where the filter text is found in the value.
pub fn match_style() -> Style {
    Style::default().fg(Color::Black).bg(Color::Yellow)
}

/// The place that `n` and `N` are at.
pub fn current_match_style() -> Style {
    Style::default()
        .fg(Color::Black)
        .bg(Color::LightGreen)
        .bold()
}

/// The part of a name in a list that the filter text matched.
fn name_match_style() -> Style {
    Style::default().fg(Color::Yellow).bold().underlined()
}

/// The rows of text kept above a match that the panel scrolls to, so that
/// one sees what comes before it.
const ROWS_ABOVE: usize = 2;

/// A name of a list as spans, with the parts that `filter` matched in
/// another colour. The rest keeps the style `base`.
pub fn name_spans(name: &str, filter: &str, base: Style) -> Vec<Span<'static>> {
    let mut spans = vec![];
    let mut at = 0;
    for found in find_matches(name, filter) {
        if found.start > at {
            spans.push(Span::styled(name[at..found.start].to_string(), base));
        }
        spans.push(Span::styled(
            name[found.clone()].to_string(),
            base.patch(name_match_style()),
        ));
        at = found.end;
    }
    if at < name.len() || spans.is_empty() {
        spans.push(Span::styled(name[at..].to_string(), base));
    }
    spans
}

/// One place where the filter text is found in the lines of a panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The line, counted from 0.
    pub line: usize,
    /// The bytes of the text of that line.
    pub range: Range<usize>,
}

/// Finds `filter` in the lines from line `from` on. The lines before it
/// are not part of the value: the head of a table.
pub fn find_places(lines: &[Line], from: usize, filter: &str) -> Vec<Place> {
    if filter.is_empty() {
        return vec![];
    }
    lines
        .iter()
        .enumerate()
        .skip(from)
        .flat_map(|(line, content)| {
            find_matches(&text_of(content), filter)
                .into_iter()
                .map(move |range| Place { line, range })
        })
        .collect()
}

/// Gives the places in `lines` their colours. `current` is the place that
/// `n` and `N` are at, as an index into `places`.
pub fn mark_places(
    lines: Vec<Line<'static>>,
    places: &[Place],
    current: Option<usize>,
) -> Vec<Line<'static>> {
    if places.is_empty() {
        return lines;
    }
    lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            // The places of this line with their number among all places.
            let here: Vec<(usize, &Place)> = places
                .iter()
                .enumerate()
                .filter(|(_, place)| place.line == index)
                .collect();
            if here.is_empty() {
                return line;
            }

            let mut spans = vec![];
            let mut start = 0;
            for span in &line.spans {
                let end = start + span.content.len();
                let mut at = start;
                for (number, place) in &here {
                    let from = place.range.start.max(start);
                    let to = place.range.end.min(end);
                    if from >= to {
                        continue;
                    }
                    if from > at {
                        let text = span.content[at - start..from - start].to_string();
                        spans.push(Span::styled(text, span.style));
                    }
                    let style = if current == Some(*number) {
                        current_match_style()
                    } else {
                        match_style()
                    };
                    spans.push(Span::styled(
                        span.content[from - start..to - start].to_string(),
                        span.style.patch(style),
                    ));
                    at = to;
                }
                if at < end {
                    spans.push(Span::styled(
                        span.content[at - start..].to_string(),
                        span.style,
                    ));
                }
                start = end;
            }
            Line {
                spans,
                style: line.style,
                alignment: line.alignment,
            }
        })
        .collect()
}

/// How many rows a line takes in a panel of `width` columns, broken as the
/// value panels break it.
pub fn rows_of(line: &Line, width: u16) -> usize {
    wrap_ranges(&text_of(line), width as usize).len()
}

/// After the lines of the value panel are known and before they are drawn:
/// counts the rows for the scroll bar and the jumps, keeps the number of
/// the current place inside the places found, and scrolls to that place
/// when a jump was asked for.
///
/// `width` is the room for text inside the panel.
pub fn settle(app: &mut App, lines: &[Line], places: &[Place], width: u16) {
    let rows: Vec<usize> = lines.iter().map(|line| rows_of(line, width)).collect();
    let total: usize = rows.iter().sum();
    app.details_lines = total;
    app.vertical_scroll_state = app.vertical_scroll_state.content_length(total);

    app.value_matches = places.len();
    app.value_match = app.value_match.min(places.len().saturating_sub(1));

    if !std::mem::take(&mut app.value_match_jump) {
        return;
    }
    let Some(place) = places.get(app.value_match) else {
        return;
    };
    let above: usize = rows[..place.line].iter().sum();
    // The row inside a long line that is broken into several rows.
    let within = wrap_ranges(&text_of(&lines[place.line]), width as usize)
        .iter()
        .position(|row| row.end > place.range.start)
        .unwrap_or(0);
    app.scroll_details_to((above + within).saturating_sub(ROWS_ABOVE));
}

/// The scroll bar on the right border of the value panel `panel`.
///
/// It stands between the two corners of the panel, which stay corners. A
/// value that is on screen whole has no bar. The bar reaches the bottom
/// when the last screen of rows is shown.
pub fn render_scroll_bar(app: &App, f: &mut Frame, panel: Rect) {
    // Without the border and the empty row at the foot.
    let page = panel.height.saturating_sub(3) as usize;
    if app.details_lines <= page && app.vertical_scroll == 0 {
        return;
    }
    // As many places as there are rows to start a screen at.
    let places = app.details_lines.saturating_sub(page) + 1;
    let mut state = ScrollbarState::new(places)
        .viewport_content_length(page)
        .position(app.vertical_scroll.min(places - 1));
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(Some("↑"))
            .end_symbol(Some("↓")),
        panel.inner(Margin::new(0, 1)),
        &mut state,
    );
}

/// For the top border of the value panel: "match 2 of 5", when the filter
/// text is found in the value.
pub fn match_title(app: &App) -> Option<Line<'static>> {
    (app.value_matches > 0).then(|| {
        Line::from(Span::styled(
            format!(" match {} of {} ", app.value_match + 1, app.value_matches),
            match_style().bold(),
        ))
        .right_aligned()
    })
}

/// The title on the left of the top border, cut so that the titles on the
/// right keep their room: they hold the number of the match.
pub fn title_beside(title: Line<'static>, panel_width: u16, right: &[&Line]) -> Line<'static> {
    let taken: usize = right.iter().map(|line| line.width() + 1).sum();
    let room = (panel_width.saturating_sub(2) as usize).saturating_sub(taken);
    cut_line(title, room).left_aligned()
}

/// The title on the left of the top border of a value panel: ` v3 - [name] `
/// and, for a production item, the PROD tag. When the panel is too narrow
/// for all of it beside the titles on the `right`, the name is shortened
/// and the tag stays: the tag is what must not be missed. `head` is what
/// stands before the name (`v3`, `AWSCURRENT`); it goes when even a short
/// name has no room beside it.
pub fn value_title(
    head: &str,
    name: &str,
    production: bool,
    panel_width: u16,
    right: &[&Line],
) -> Line<'static> {
    // The fewest columns of a shortened name that still say something.
    const SHORTEST: usize = 4;

    let taken: usize = right.iter().map(|line| line.width() + 1).sum();
    let room = (panel_width.saturating_sub(2) as usize).saturating_sub(taken);
    let tag: Vec<Span<'static>> = if production {
        vec![prod_tag(), Span::raw(" ")]
    } else {
        vec![]
    };
    let tag_width: usize = tag.iter().map(Span::width).sum();
    let name_width = Line::from(name).width();

    for start in [format!(" {head} - ["), String::from(" [")] {
        // The start, the name, "] " and the tag.
        let fixed = Line::from(start.as_str()).width() + 2 + tag_width;
        let name_room = room.saturating_sub(fixed);
        if name_width <= name_room || name_room >= SHORTEST.min(name_width) {
            let name = cut_line(Line::from(name.to_string()), name_room);
            let mut spans = vec![Span::raw(start)];
            spans.extend(name.spans);
            spans.push(Span::raw("] "));
            spans.extend(tag);
            return Line::from(spans).left_aligned();
        }
    }
    // No room for a name: the tag alone, or what fits of it.
    cut_line(Line::from(tag), room).left_aligned()
}

/// The keys on the bottom border of the value panel: on the left how to go
/// from match to match, when there are matches, and on the right the copy
/// keys. What does not fit in `panel_width` is shortened or left out.
pub fn value_footer(app: &App, panel_width: u16) -> (Line<'static>, Line<'static>) {
    let room = panel_width.saturating_sub(2) as usize;
    let jumps: &[&str] = if app.value_matches > 0 {
        &[" n: next match · N: previous ", " n/N: next match "]
    } else {
        &[""]
    };
    let copies = [" y: copy · c: copy menu ", " c: copy menu ", ""];

    let width = |text: &str| Line::from(text).width();
    let mut choice = (*jumps.last().unwrap_or(&""), "");
    'search: for copy in copies {
        for jump in jumps {
            if width(jump) + width(copy) <= room {
                choice = (jump, copy);
                break 'search;
            }
        }
    }
    let keys = Style::default().fg(Color::LightCyan);
    (
        Line::from(Span::styled(choice.0, keys)).left_aligned(),
        Line::from(Span::styled(choice.1, keys)).right_aligned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Args;

    fn text(spans: &[Span]) -> Vec<String> {
        spans.iter().map(|span| span.content.to_string()).collect()
    }

    #[test]
    fn the_matched_part_of_a_name_gets_another_colour() {
        let spans = name_spans("/dev/Shop/env", "shop", Style::default());
        assert_eq!(text(&spans), ["/dev/", "Shop", "/env"]);
        assert_eq!(spans[0].style, Style::default());
        assert_eq!(spans[1].style, name_match_style());

        // Without a filter, or without a match, the name is one piece.
        assert_eq!(text(&name_spans("/a", "", Style::default())), ["/a"]);
        assert_eq!(text(&name_spans("/a", "zz", Style::default())), ["/a"]);
        // A match at the start and at the end leaves no empty piece.
        assert_eq!(
            text(&name_spans("abab", "ab", Style::default())),
            ["ab", "ab"]
        );

        // The style of the row stays under the mark.
        let gray = Style::default().fg(Color::DarkGray).crossed_out();
        let spans = name_spans("dev/db", "db", gray);
        assert_eq!(spans[0].style, gray);
        assert!(spans[1].style.add_modifier.contains(Modifier::CROSSED_OUT));
        assert_eq!(spans[1].style.fg, Some(Color::Yellow));
    }

    #[test]
    fn places_are_found_line_by_line_and_not_in_the_head_of_a_table() {
        let lines = vec![
            Line::from("Secret key │ Secret value"),
            Line::from("───────────┼─────────────"),
            Line::from(vec![
                Span::raw("key        "),
                Span::raw(" │ "),
                Span::raw("my secret key"),
            ]),
        ];
        assert_eq!(find_places(&lines, 0, "key").len(), 3);
        let places = find_places(&lines, 2, "KEY");
        assert_eq!(
            places.iter().map(|place| place.line).collect::<Vec<_>>(),
            [2, 2]
        );
        assert!(find_places(&lines, 0, "").is_empty());
    }

    #[test]
    fn the_current_place_has_its_own_colour_and_the_text_stays_the_same() {
        let green = Style::default().fg(Color::LightGreen);
        let lines = vec![
            Line::from("DB_HOST=db.example.com"),
            Line::from(vec![Span::styled("user", green), Span::raw(" │ db-admin")]),
        ];
        let places = find_places(&lines, 0, "db");
        assert_eq!(places.len(), 3);

        let marked = mark_places(lines.clone(), &places, Some(1));
        assert_eq!(text_of(&marked[0]), text_of(&lines[0]));
        assert_eq!(text_of(&marked[1]), text_of(&lines[1]));
        assert_eq!(
            text(&marked[0].spans),
            ["DB", "_HOST=", "db", ".example.com"]
        );
        assert_eq!(marked[0].spans[0].style, match_style());
        assert_eq!(marked[0].spans[2].style, current_match_style());
        assert_eq!(marked[0].spans[1].style, Style::default());
        // The span before the match keeps its own colour.
        assert_eq!(text(&marked[1].spans), ["user", " │ ", "db", "-admin"]);
        assert_eq!(marked[1].spans[0].style, green);
        assert_eq!(marked[1].spans[2].style, match_style());
    }

    #[test]
    fn a_match_over_two_spans_is_marked_in_both() {
        let lines = vec![Line::from(vec![Span::raw("ab"), Span::raw("cd")])];
        let places = find_places(&lines, 0, "bc");
        let marked = mark_places(lines, &places, None);
        assert_eq!(text(&marked[0].spans), ["a", "b", "c", "d"]);
        assert_eq!(marked[0].spans[1].style, match_style());
        assert_eq!(marked[0].spans[2].style, match_style());
    }

    #[test]
    fn rows_are_counted_as_the_panel_breaks_the_lines() {
        assert_eq!(rows_of(&Line::from(""), 10), 1);
        assert_eq!(rows_of(&Line::from("0123456789"), 10), 1);
        // No space to break at: every row is full.
        assert_eq!(rows_of(&Line::from("0123456789ab"), 10), 2);
        assert_eq!(rows_of(&Line::from("x".repeat(95)), 10), 10);
        // Broken between words: "aaaaaa", "bbbbbb", "cccccc".
        assert_eq!(rows_of(&Line::from("aaaaaa bbbbbb cccccc"), 10), 3);
    }

    fn app_with_panel(height: u16) -> App {
        let mut app = App::new(Args::default());
        app.areas.details = Rect::new(0, 0, 40, height);
        app
    }

    #[test]
    fn the_panel_scrolls_to_the_current_place_once() {
        let lines: Vec<Line> = (0..40).map(|i| Line::from(format!("KEY_{i}=v"))).collect();
        let places = find_places(&lines, 0, "key_3");
        // KEY_3 and KEY_30 to KEY_39.
        assert_eq!(places.len(), 11);

        // Ten rows of text at once.
        let mut app = app_with_panel(13);
        app.value_match = 1;
        settle(&mut app, &lines, &places, 30);
        assert_eq!(app.details_lines, 40);
        assert_eq!(app.value_matches, 11);
        // Line 30 with two rows above it, and no further than the last
        // screen of rows.
        assert_eq!(app.vertical_scroll, 28);
        assert!(!app.value_match_jump);

        // Without a new jump the place of the panel is left alone.
        app.scroll_details(-20);
        settle(&mut app, &lines, &places, 30);
        assert_eq!(app.vertical_scroll, 8);

        // The first place is near the top already: nothing to scroll.
        app.reset_details_scroll();
        settle(&mut app, &lines, &places, 30);
        assert_eq!(app.vertical_scroll, 1);

        // The last place: the last screen of rows.
        app.value_match = 99;
        app.value_match_jump = true;
        settle(&mut app, &lines, &places, 30);
        assert_eq!(app.value_match, 10);
        assert_eq!(app.vertical_scroll, 30);
    }

    #[test]
    fn a_place_far_into_a_long_line_is_scrolled_to_by_its_row() {
        // One line of 400 characters in a panel of 20 columns: 20 rows.
        let mut long = "x".repeat(300);
        long.push_str("needle");
        long.push_str(&"y".repeat(94));
        let lines = vec![Line::from(long)];
        let places = find_places(&lines, 0, "needle");

        let mut app = app_with_panel(8);
        settle(&mut app, &lines, &places, 20);
        assert_eq!(app.details_lines, 20);
        // The match ends in row 15 (counted from 0), two rows above it.
        assert_eq!(app.vertical_scroll, 13);
    }

    #[test]
    fn without_places_nothing_is_counted_and_the_number_goes_back_to_the_first() {
        let lines = vec![Line::from("A=1")];
        let mut app = app_with_panel(13);
        app.value_match = 4;
        app.value_matches = 7;
        app.vertical_scroll = 0;
        settle(&mut app, &lines, &[], 30);
        assert_eq!((app.value_match, app.value_matches), (0, 0));
        assert!(match_title(&app).is_none());

        app.value_matches = 5;
        app.value_match = 1;
        let title = match_title(&app).unwrap();
        assert_eq!(text_of(&title), " match 2 of 5 ");
    }

    #[test]
    fn the_left_title_gives_room_to_the_number_of_the_match() {
        let right = Line::from(" match 2 of 5 ");
        let title = value_title("v3", "/dev/shop/a-very-long-name/env", false, 30, &[&right]);
        // 28 columns between the corners, 15 for the right title.
        assert_eq!(title.width(), 13);
        assert_eq!(text_of(&title), " v3 - [/de…] ");

        let title = value_title("v3", "/a", false, 60, &[&right]);
        assert_eq!(text_of(&title), " v3 - [/a] ");
        let title = value_title("v3", "/a", true, 60, &[]);
        assert_eq!(text_of(&title), " v3 - [/a]  PROD  ");
    }

    #[test]
    fn a_title_without_a_name_is_cut_at_its_end() {
        let right = Line::from(" match 2 of 5 ");
        let title = title_beside(Line::from(" Changes of version 12 "), 30, &[&right]);
        assert_eq!(title.width(), 13);
        assert!(text_of(&title).ends_with('…'));
        let title = title_beside(Line::from(" v3 "), 60, &[&right]);
        assert_eq!(text_of(&title), " v3 ");
    }

    #[test]
    fn a_narrow_title_shortens_the_name_and_keeps_the_prod_tag() {
        let view = Line::from(" Key/value ");
        let matches = Line::from(" match 1 of 1 ");
        let right = [&view, &matches];
        // The value panel of an 80 column screen.
        for width in (20..=56).rev() {
            let title = value_title("AWSCURRENT", "prod/billing/api", true, width, &right);
            let text = text_of(&title);
            let room = (width as usize - 2).saturating_sub(27);
            assert!(title.width() <= room, "{width}: {text}");
            if room >= 7 {
                assert!(text.ends_with(" PROD  "), "{width}: {text}");
            }
        }
        let title = value_title("AWSCURRENT", "prod/billing/api", true, 56, &right);
        assert_eq!(text_of(&title), " [prod/billing/api]  PROD  ");
        let title = value_title("AWSCURRENT", "prod/billing/api", true, 50, &right);
        assert_eq!(text_of(&title), " [prod/bill…]  PROD  ");
        let title = value_title("AWSCURRENT", "prod/billing/api", true, 66, &right);
        assert_eq!(text_of(&title), " AWSCURRENT - [prod/billing…]  PROD  ");
        // The tag has the red of the tag, not the colour of the title.
        let tag = title.spans.iter().find(|span| span.content == " PROD ");
        assert_eq!(tag.unwrap().style.bg, Some(Color::Red));
        // No room for any of the name: the tag alone.
        let title = value_title("v12", "/prod/shop/env", true, 38, &right);
        assert_eq!(text_of(&title), " PROD  ");
    }

    #[test]
    fn the_footer_of_the_value_panel_keeps_what_fits() {
        let footer = |matches: usize, width: u16| {
            let mut app = App::new(Args::default());
            app.value_matches = matches;
            let (left, right) = value_footer(&app, width);
            (text_of(&left), text_of(&right))
        };
        assert_eq!(
            footer(0, 56),
            (String::new(), " y: copy · c: copy menu ".to_string())
        );
        assert_eq!(
            footer(3, 56),
            (
                " n: next match · N: previous ".to_string(),
                " y: copy · c: copy menu ".to_string()
            )
        );
        assert_eq!(
            footer(3, 40),
            (
                " n/N: next match ".to_string(),
                " c: copy menu ".to_string()
            )
        );
        assert_eq!(
            footer(3, 22),
            (" n/N: next match ".to_string(), String::new())
        );
    }
}
