//! Breaks long lines into rows for a panel: at a space, or after one of the
//! signs that end a part of a path, a URL or a `KEY=value` line, and inside
//! a word only when the word alone is longer than a row.

use std::ops::Range;

use ratatui::prelude::*;

/// A row may end after one of these.
fn ends_a_part(c: char) -> bool {
    separates(c) || matches!(c, '/' | '=' | '?')
}

/// The signs between two things of a list, such as two addresses: the
/// best places for the end of a row.
fn separates(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | ';' | '&')
}

fn columns(c: char) -> usize {
    if c.is_ascii() {
        1
    } else {
        Span::raw(c.encode_utf8(&mut [0; 4]).to_string()).width()
    }
}

/// The rows of `text` in a panel of `width` columns, as byte ranges of the
/// text. Every byte is in exactly one row, and there is always one row.
///
/// Spaces that do not fit stay at the end of their row, where they are not
/// seen: the next row starts with the next word.
pub fn wrap_ranges(text: &str, width: usize) -> Vec<Range<usize>> {
    let width = width.max(1);
    let mut rows = vec![];
    let mut row_start = 0;
    let mut used = 0;
    // Where the next row can start, from the best place to the last
    // resort: after a sign between two things of a list, after another
    // sign that ends a part, after a colon. A colon comes last, so that a
    // time such as 05:53:47 stays whole where a space is near, and a name
    // such as an ARN still breaks between its parts.
    let mut last_separator: Option<usize> = None;
    let mut last_end: Option<usize> = None;
    let mut last_colon: Option<usize> = None;
    // The last character: nothing, a sign that separates, another sign.
    let (mut after_separator, mut after_sign, mut after_colon) = (false, false, false);

    for (at, c) in text.char_indices() {
        // A row can start here when the character before ends a part.
        // Signs that follow each other stay together: the two slashes of
        // `https://` are not torn apart.
        // A row of signs alone is no row: after a word that had to be
        // broken, the sign that follows it takes the next word along.
        let sign = ends_a_part(c);
        let has_text = |row: &str| row.chars().any(|c| !ends_a_part(c) && c != ':');
        if after_sign && (c.is_whitespace() || !sign) {
            if has_text(&text[row_start..at]) {
                if after_separator {
                    last_separator = Some(at);
                } else {
                    last_end = Some(at);
                }
            }
        } else if after_colon && !sign && c != ':' && has_text(&text[row_start..at]) {
            last_colon = Some(at);
        }
        after_sign = sign;
        after_separator = separates(c);
        after_colon = c == ':';

        let needs = columns(c);
        if used + needs > width && !c.is_whitespace() {
            // The end of a list item is the better place, also when a
            // slash comes after it, unless the row would be left half
            // empty.
            let long_enough = |end: &usize| {
                let columns: usize = text[row_start..*end].chars().map(columns).sum();
                columns * 2 >= width
            };
            let later = last_separator.max(last_end);
            let next = last_separator
                .filter(long_enough)
                .or(later)
                .or(last_colon)
                .filter(|end| *end > row_start)
                .unwrap_or(at);
            // A row holds at least one character, also one that is wider
            // than the panel.
            if next > row_start {
                rows.push(row_start..next);
                row_start = next;
                used = text[next..at].chars().map(columns).sum();
                last_separator = None;
                last_end = None;
                last_colon = None;
            }
        }
        used += needs;
    }
    rows.push(row_start..text.len());
    rows
}

/// The text of a line without its styles.
pub fn text_of(line: &Line) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

/// The bytes `range` of the text of a line, with the styles they have.
pub fn part_of(line: &Line, range: &Range<usize>) -> Line<'static> {
    let mut spans = vec![];
    let mut start = 0;
    for span in &line.spans {
        let end = start + span.content.len();
        let from = range.start.max(start);
        let to = range.end.min(end);
        if from < to {
            spans.push(Span::styled(
                span.content[from - start..to - start].to_string(),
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
}

/// A line as the rows that it takes in a panel of `width` columns, each
/// with the colours of the line.
pub fn wrap_line(line: &Line, width: usize) -> Vec<Line<'static>> {
    wrap_ranges(&text_of(line), width)
        .iter()
        .map(|range| part_of(line, range))
        .collect()
}

/// All `lines` as rows of at most `width` columns.
pub fn wrap_lines(lines: &[Line], width: usize) -> Vec<Line<'static>> {
    lines
        .iter()
        .flat_map(|line| wrap_line(line, width))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, width: usize) -> Vec<&str> {
        wrap_ranges(text, width)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn a_line_that_fits_is_one_row_and_an_empty_line_too() {
        assert_eq!(rows("DB_PORT=5432", 12), ["DB_PORT=5432"]);
        assert_eq!(rows("", 10), [""]);
    }

    #[test]
    fn a_long_line_breaks_at_spaces() {
        assert_eq!(
            rows("one two three four", 9),
            ["one two ", "three ", "four"]
        );
        // The space that does not fit stays out of sight on its row.
        assert_eq!(rows("aaaa bbbb", 4), ["aaaa ", "bbbb"]);
        // Spaces at the start of a line are kept: they are its indent.
        assert_eq!(rows("    \"a\": 1", 20), ["    \"a\": 1"]);
    }

    #[test]
    fn a_url_breaks_after_a_sign_and_not_inside_a_word() {
        assert_eq!(
            rows("PREVIEW_URL=https://preview.dev.example.com", 26),
            ["PREVIEW_URL=https://", "preview.dev.example.com"]
        );
        assert_eq!(
            rows("https://example.com/a?b=1&c=2,d;e", 22),
            ["https://example.com/a?", "b=1&c=2,d;e"]
        );
    }

    #[test]
    fn a_list_breaks_between_its_items_and_not_inside_the_next_one() {
        assert_eq!(
            rows(
                "https://shop.example.com,https://admin.example.com,https://www.example.com",
                60
            ),
            [
                "https://shop.example.com,https://admin.example.com,",
                "https://www.example.com"
            ]
        );
        // Not when that would leave the row half empty.
        assert_eq!(
            rows("a=1&next=https://example.com/one/two/three", 30),
            ["a=1&next=https://example.com/", "one/two/three"]
        );
    }

    #[test]
    fn signs_that_follow_each_other_stay_together() {
        assert_eq!(
            rows("a,https://b.example.com", 9),
            ["a,", "https://", "b.example", ".com"]
        );
        assert_eq!(
            rows("abc https://example.com", 10),
            ["abc ", "https://", "example.co", "m"]
        );
    }

    #[test]
    fn a_colon_ends_a_part_only_where_nothing_else_does() {
        // An ARN breaks between its parts and not inside the account id.
        assert_eq!(
            rows(
                "arn:aws:sts::123456789012:assumed-role/DemoAdmin/demo.user",
                23
            ),
            [
                "arn:aws:sts::",
                "123456789012:",
                "assumed-role/DemoAdmin/",
                "demo.user"
            ]
        );
        // A time stays whole: the space before it is the place to break.
        assert_eq!(
            rows("Thu, 24 Dec 2026 05:53:47 UTC", 21),
            ["Thu, 24 Dec 2026 ", "05:53:47 UTC"]
        );
        // No row of signs alone after a word that had to be broken.
        assert_eq!(
            rows("https://example.com", 7),
            ["https:/", "/exampl", "e.com"]
        );
        assert_eq!(
            rows("aaaaaaaaaa/bbbbbbbbbbbbbbb", 10),
            ["aaaaaaaaaa", "/bbbbbbbbb", "bbbbbb"]
        );
    }

    #[test]
    fn only_a_word_longer_than_a_row_is_broken_inside() {
        assert_eq!(rows("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(rows("key=abcdefghijkl", 6), ["key=", "abcdef", "ghijkl"]);
    }

    #[test]
    fn every_byte_is_in_one_row_and_no_row_is_too_wide() {
        let text = "ARN: arn:aws:sts::123456789012:assumed-role/AWSReservedSSO_PlatformAdmin_0123456789abcdef/priya.nair@example.com ünï©ödé 日本語のテキスト end";
        for width in 1..40 {
            let ranges = wrap_ranges(text, width);
            let mut at = 0;
            for range in &ranges {
                assert_eq!(range.start, at);
                assert!(range.end > range.start);
                at = range.end;
                let shown = text[range.clone()].trim_end();
                assert!(
                    Line::from(shown).width() <= width.max(2),
                    "{shown:?} at width {width}"
                );
            }
            assert_eq!(at, text.len());
        }
    }

    #[test]
    fn rows_keep_the_colours_of_the_line() {
        let line = Line::from(vec![
            Span::styled("KEY=", Style::default().fg(Color::Yellow)),
            Span::styled("https://a.example.com/x", Style::default().fg(Color::Green)),
        ]);
        let rows = wrap_line(&line, 14);
        assert_eq!(
            rows.iter().map(text_of).collect::<Vec<_>>(),
            ["KEY=https://", "a.example.com/", "x"]
        );
        assert_eq!(rows[0].spans[0].style.fg, Some(Color::Yellow));
        assert_eq!(rows[0].spans[1].style.fg, Some(Color::Green));
        assert_eq!(rows[1].spans[0].style.fg, Some(Color::Green));
    }
}
