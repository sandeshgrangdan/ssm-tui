use crate::app::{find::Sort, spinner_frame, App, NameCheck, Service};
use ratatui::{
    prelude::*,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

/// Breaks `text` into lines of at most `width` characters, at spaces where
/// possible.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = vec![];

    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let mut word: Vec<char> = word.chars().collect();
            // A word longer than a whole line is cut into pieces.
            while word.len() > width {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                lines.push(word.drain(..width).collect());
            }
            let word: String = word.into_iter().collect();
            let length = line.chars().count() + word.chars().count();
            if !line.is_empty() && length + 1 > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        lines.push(line);
    }
    lines
}

/// Makes `line` fit in `width` columns. A line that is too long is cut and
/// ends with "…".
///
/// For a panel with one fact per row: a long line that wraps takes the row
/// of the next one, and the last row is pushed out of the panel.
pub fn cut_line(line: Line<'_>, width: usize) -> Line<'static> {
    // A line break or a tab inside a value would not be drawn as one column.
    let shown = |c: char| if c.is_control() { ' ' } else { c };
    let columns = |c: char| Span::raw(c.encode_utf8(&mut [0; 4]).to_string()).width();

    let needed: usize = line
        .spans
        .iter()
        .flat_map(|span| span.content.chars())
        .map(|c| columns(shown(c)))
        .sum();
    // One column is kept for the "…".
    let room = if needed > width {
        width.saturating_sub(1)
    } else {
        width
    };

    let mut spans = vec![];
    let mut used = 0;
    'line: for span in &line.spans {
        let mut kept = String::new();
        for c in span.content.chars().map(shown) {
            if used + columns(c) > room {
                if width > 0 {
                    kept.push('…');
                }
                spans.push(Span::styled(kept, span.style));
                break 'line;
            }
            used += columns(c);
            kept.push(c);
        }
        spans.push(Span::styled(kept, span.style));
    }

    Line {
        spans,
        style: line.style,
        alignment: line.alignment,
    }
}

/// The tag that marks production: a parameter, a secret or the whole
/// session. Filled with red, so that it is seen before anything is typed.
pub fn prod_tag() -> Span<'static> {
    Span::styled(
        " PROD ",
        Style::default().fg(Color::White).bg(Color::Red).bold(),
    )
}

/// The tag of read-only mode, for the header.
pub fn read_only_tag() -> Span<'static> {
    Span::styled(
        " READ-ONLY ",
        Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
    )
}

/// The columns for a row of a list in `area`: inside the border, and beside
/// the mark of the selected row when a row is selected. A longer name is
/// cut there and ends with "…".
pub fn row_room(area: Rect, has_selection: bool) -> usize {
    area.width.saturating_sub(2 + u16::from(has_selection)) as usize
}

/// The mark in front of a list row: red for production. Every row gets the
/// column, so that the names stay in line, and a name that is too long for
/// a narrow list loses its end, never the mark.
pub fn row_mark(production: bool) -> Span<'static> {
    if production {
        Span::styled("●", Style::default().fg(Color::Red).bold())
    } else {
        Span::raw(" ")
    }
}

/// For the bottom border of a list that is still on screen after a reload
/// failed: says so, as long as the last load error stands.
///
/// An empty list (`is_empty`) says it inside the panel instead.
pub fn reload_failed_title(
    app: &App,
    service: Service,
    is_empty: bool,
    width: u16,
) -> Line<'static> {
    if is_empty || app.load_error(service).is_none() || app.is_loading(service) {
        return Line::default();
    }
    let text = fit_hint(
        &[
            " ✗ The reload failed. Press r to try again. ",
            " ✗ reload failed, press r ",
            " ✗ reload failed ",
        ],
        width.saturating_sub(2) as usize,
    );
    Line::from(text).left_aligned().fg(Color::LightRed).bold()
}

/// For the bottom border of a list: on the left the key that takes the
/// filter off, while one is on, and on the right the order of the list with
/// the key that changes it. What does not fit in `width` is shortened.
///
/// A reload that failed is said on the left instead: it matters more.
pub fn list_footer(app: &App, service: Service, is_empty: bool, width: u16) -> [Line<'static>; 2] {
    let room = width.saturating_sub(2) as usize;
    let sort = match service {
        Service::ParameterStore => app.parameter_stores.sort,
        Service::SecretsManager => app.secrets.sort,
    };
    let orders: [&str; 3] = match sort {
        Sort::Name => [" s: sort · by name ", " s: by name ", " by name "],
        Sort::Newest => [" s: sort · newest first ", " s: newest first ", " newest "],
    };
    // The order that is not the usual one stands out.
    let order_style = match sort {
        Sort::Name => Style::default().fg(Color::LightCyan),
        Sort::Newest => Style::default().fg(Color::LightYellow).bold(),
    };
    let fits =
        |left: &str, right: &str| Line::from(left).width() + Line::from(right).width() <= room;

    let failed = reload_failed_title(app, service, is_empty, width);
    if failed.width() > 0 {
        let left = failed.to_string();
        let order = orders
            .iter()
            .find(|order| fits(&left, order))
            .unwrap_or(&"");
        return [
            failed,
            Line::from(Span::styled(*order, order_style)).right_aligned(),
        ];
    }

    // While the filter box is open, Esc closes the box and the filter stays.
    let filters: [&str; 2] = if app.filter_text().is_empty() || app.search.0 {
        ["", ""]
    } else {
        [" Esc: clear the filter ", " Esc: clear "]
    };
    let choice = [(0, 0), (0, 1), (1, 1), (1, 2)]
        .into_iter()
        .map(|(filter, order)| (filters[filter], orders[order]))
        .find(|(filter, order)| fits(filter, order))
        .unwrap_or((filters[1], ""));
    [
        Line::from(Span::styled(
            choice.0,
            Style::default().fg(Color::LightCyan),
        ))
        .left_aligned(),
        Line::from(Span::styled(choice.1, order_style)).right_aligned(),
    ]
}

/// Fills an empty list panel with the reason why the list could not be
/// loaded and the key that tries again. It stays until a load goes well: an
/// empty panel must not look like an account with nothing in it.
pub fn render_list_problem(app: &App, f: &mut Frame, list_area: Rect, service: Service) {
    let Some(reason) = app.load_error(service) else {
        return;
    };
    if app.is_loading(service) {
        return;
    }
    let what = match service {
        Service::ParameterStore => "parameters",
        Service::SecretsManager => "secrets",
    };

    // Inside the border of the list, with one column of air on each side.
    let inner = Rect::new(
        list_area.x + 2,
        list_area.y + 1,
        list_area.width.saturating_sub(4),
        list_area.height.saturating_sub(2),
    );
    let red = Style::default().fg(Color::LightRed).bold();
    let mut lines: Vec<Line> = wrap_text(
        &format!("✗ Could not load the {what}."),
        inner.width as usize,
    )
    .into_iter()
    .map(|row| Line::from(Span::styled(row, red)))
    .collect();
    lines.push(Line::from(""));

    // The way out is always on screen: a long reason gives up its last
    // rows for it.
    let retry = wrap_text("Press r to try again.", inner.width as usize);
    let room = (inner.height as usize).saturating_sub(lines.len() + retry.len() + 1);
    let mut reason = wrap_text(reason, inner.width as usize);
    if reason.len() > room {
        reason.truncate(room);
        if let Some(last) = reason.last_mut() {
            let kept: String = last
                .chars()
                .take((inner.width as usize).saturating_sub(1))
                .collect();
            *last = format!("{kept}…");
        }
    }
    lines.extend(
        reason
            .into_iter()
            .map(|row| Line::from(Span::styled(row, Style::default().fg(Color::Gray)))),
    );
    lines.push(Line::from(""));
    lines.extend(
        retry
            .into_iter()
            .map(|row| Line::from(Span::styled(row, Style::default().fg(Color::Yellow).bold()))),
    );

    f.render_widget(Paragraph::new(lines), inner);
}

/// In place of the name in the top panel while the list is empty: why.
pub fn empty_list_text(app: &App, service: Service) -> &'static str {
    if app.is_loading(service) {
        "Loading…"
    } else if app.load_error(service).is_some() {
        "Not loaded. Press r."
    } else {
        "No data found"
    }
}

/// The band behind the selected row of a list whose rows have several
/// colours: the versions of the history view, the keys of the compare
/// view. It is dark, so that every colour stays readable on it. A reversed
/// row would turn each colour into a band of its own.
pub const SELECTED_BAND: Color = Color::Indexed(238);

/// Clears the place of a box that is nearly as wide as the screen, with a
/// column of air on each side where the screen has one. Without it, the
/// one or two columns of the page beside the box show the mark of the list
/// and pieces of its border.
pub fn clear_with_air(f: &mut Frame, area: Rect) {
    let screen = f.area();
    let left = area.x.saturating_sub(1).max(screen.x);
    let right = (area.right() + 1).min(screen.right());
    f.render_widget(
        Clear,
        Rect::new(left, area.y, right.saturating_sub(left), area.height),
    );
}

/// The widest a message box gets.
const TOAST_WIDTH: u16 = 66;

/// The widest the box of a list that loads gets: its longest line, "Loading
/// parameters…" with a time, and the words on its bottom border.
const LOADER_WIDTH: u16 = 44;

/// On the bottom border of a message box: the key that closes it.
const TOAST_CLOSE: &str = " Esc: close ";

/// The first of `variants` that fits in `width` columns, or the last one
/// when none does. For a line of keys: the variants go from the full text to
/// the shortest, which keeps the keys that nobody can do without.
pub fn fit_hint<'a>(variants: &[&'a str], width: usize) -> &'a str {
    variants
        .iter()
        .find(|text| Line::from(**text).width() <= width)
        .or(variants.last())
        .copied()
        .unwrap_or_default()
}

/// The corner of the screen that messages and the loading box go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Corner {
    /// Over the page and the views that fill the screen: inside the value
    /// panel, above its bottom border. The header with the account and the
    /// keys, the list and the line of keys of a view stay in sight.
    BottomRight,
    /// While a box or a form is open: its keys are on its bottom border,
    /// so the message goes to the top.
    TopRight,
}

/// Where a message goes now.
fn corner(app: &App) -> Corner {
    let box_open = app.add_ps.0
        || app.add_ps_desc.0
        || app.delete_ps.0
        || app.secrets.form.is_some()
        || app.secrets.delete.open
        || app.duplicate.is_some()
        || app.compare.is_some()
        || app.copy_menu.is_some()
        || app.review.is_some();
    if box_open {
        Corner::TopRight
    } else {
        Corner::BottomRight
    }
}

/// The widest a box in `corner` gets on a screen of `area`.
fn corner_width(corner: Corner, area: Rect) -> u16 {
    let room = match corner {
        Corner::TopRight => area.width,
        // The list takes three columns of ten; the rest is the value panel.
        Corner::BottomRight => area.width - area.width * 3 / 10,
    };
    TOAST_WIDTH.min(room.saturating_sub(2))
}

/// A box of this size in `corner`. `taken` rows next to the corner are
/// left to another box.
fn corner_place(corner: Corner, area: Rect, width: u16, height: u16, taken: u16) -> Rect {
    let x = area.x + area.width.saturating_sub(width + 1);
    let free = area.height.saturating_sub(height);
    let y = match corner {
        Corner::TopRight => (1 + taken).min(free),
        // One row from the bottom: the border under it has a line of keys.
        Corner::BottomRight => free.saturating_sub(1 + taken),
    };
    Rect::new(x, area.y + y, width, height)
}

/// Where the message box goes and its text broken into lines.
fn toast_place(text: &str, area: Rect, corner: Corner) -> (Rect, Vec<String>) {
    let width = corner_width(corner, area);
    // Two border columns and two columns of padding on each side.
    let mut lines = wrap_text(text, width.saturating_sub(6) as usize);
    lines.truncate(12);
    // The text with an empty row above and below it, inside the border.
    let height = (lines.len() as u16 + 4).min(area.height);
    (corner_place(corner, area, width, height, 0), lines)
}

/// A message box for the result of the last action, in a corner where it
/// hides little (see `Corner`). It is drawn on top of everything and goes
/// away on its own, or at once with Esc; the bar at the bottom shows how
/// much time is left.
pub fn render_toast(app: &App, f: &mut Frame) {
    let Some(status) = &app.status else {
        return;
    };
    let area = f.area();

    let (title, color) = if status.is_error {
        (" ✗ Error ", Color::LightRed)
    } else {
        (" ✓ Done ", Color::LightGreen)
    };

    let (toast, lines) = toast_place(&status.text, area, corner(app));
    let width = toast.width;

    // The time left, as a bar that gets shorter and a number of seconds.
    let seconds = format!(" {}s ", status.remaining().as_secs() + 1);
    // The box can cover what is under it, so the key that closes it is
    // written on it. A very narrow box keeps only the time.
    let close = if width >= 30 { TOAST_CLOSE } else { "" };
    let room =
        width.saturating_sub(4 + (seconds.chars().count() + close.chars().count()) as u16) as usize;
    let left = status.remaining().as_secs_f32() / status.lifetime().as_secs_f32();
    let filled = ((room as f32 * left).ceil() as usize).min(room);

    f.render_widget(Clear, toast);
    f.render_widget(
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(Style::default().fg(Color::White))
            .block(
                Block::default()
                    // A filled label is easier to notice than coloured
                    // text. The style is on this title alone: on the
                    // block it would also fill the bottom border, and the
                    // seconds there could not be read.
                    .title(Span::styled(
                        title,
                        Style::default().fg(Color::Black).bg(color).bold(),
                    ))
                    .title_bottom(Line::from(close).left_aligned().fg(Color::LightCyan))
                    .title_bottom(
                        Line::from(vec![
                            Span::styled("━".repeat(filled), Style::default().fg(color)),
                            Span::styled(
                                "─".repeat(room - filled),
                                Style::default().fg(Color::DarkGray),
                            ),
                            Span::styled(seconds, Style::default().fg(color).bold()),
                        ])
                        .right_aligned(),
                    )
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(color))
                    .padding(Padding::new(2, 2, 1, 1)),
            ),
        toast,
    );
}

/// The colour for a name being typed: green when it is free, red when it
/// can't be used, white while nothing is typed.
pub fn name_color(check: &NameCheck) -> Color {
    match check {
        NameCheck::Empty => Color::White,
        NameCheck::Taken(_) => Color::LightRed,
        NameCheck::Free => Color::LightGreen,
    }
}

/// Writes the result of a name check on the bottom border of the box the
/// name is typed in.
pub fn render_name_check(check: &NameCheck, f: &mut Frame, name_box: Rect) {
    let text = match check {
        NameCheck::Empty => return,
        NameCheck::Taken(reason) => format!(" ✗ {reason} "),
        NameCheck::Free => String::from(" ✓ This name is free. "),
    };
    if name_box.height == 0 || name_box.width < 6 {
        return;
    }
    let width = (text.chars().count() as u16).min(name_box.width - 4);
    f.render_widget(
        Paragraph::new(text).style(Style::default().fg(name_color(check)).bold()),
        Rect::new(name_box.x + 2, name_box.y + name_box.height - 1, width, 1),
    );
}

/// When the list of `service` is loading, the spinner frame and the seconds
/// it has taken so far.
pub fn loading_state(app: &App, service: Service) -> Option<(&'static str, u64)> {
    app.loading
        .iter()
        .find(|load| load.service == service)
        .map(|load| {
            (
                spinner_frame(load.started),
                load.started.elapsed().as_secs(),
            )
        })
}

/// What to add to the title of a list while it is loading: "loading" for
/// the first time (`is_empty`), "reloading" when it already has items.
pub fn reloading_title(app: &App, service: Service, is_empty: bool) -> String {
    match loading_state(app, service) {
        Some((spinner, _)) if is_empty => format!("{spinner} loading… "),
        Some((spinner, _)) => format!("{spinner} reloading… "),
        None => String::new(),
    }
}

/// Fills an empty list panel with a notice that the list is loading, so that
/// an empty panel is never mistaken for "nothing found".
pub fn render_list_loading(app: &App, f: &mut Frame, list_area: Rect, service: Service) {
    let Some((spinner, seconds)) = loading_state(app, service) else {
        return;
    };
    let what = match service {
        Service::ParameterStore => "parameters",
        Service::SecretsManager => "secrets",
    };

    let yellow = Style::default().fg(Color::Yellow).bold();
    let gray = Style::default().fg(Color::Gray);
    let mut lines = vec![
        Line::from(Span::styled(format!("{spinner}  Loading {what}…"), yellow)),
        Line::from(""),
        Line::from(Span::styled("Reading the list from AWS.", gray)),
    ];
    if seconds >= 2 {
        lines.push(Line::from(Span::styled(
            format!("{seconds} seconds so far."),
            gray,
        )));
        lines.push(Line::from(Span::styled("A long list takes a while.", gray)));
    }

    // Inside the border of the list, a third of the way down.
    let inner = Rect::new(
        list_area.x + 1,
        list_area.y + 1,
        list_area.width.saturating_sub(2),
        list_area.height.saturating_sub(2),
    );
    let height = (lines.len() as u16).min(inner.height);
    let notice = Rect::new(
        inner.x,
        inner.y + (inner.height - height) / 3,
        inner.width,
        height,
    );
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), notice);
}

/// How long something has been going on, once it is worth saying.
fn elapsed_text(seconds: u64) -> String {
    if seconds < 2 {
        String::new()
    } else {
        format!("   {seconds}s")
    }
}

/// Shows what is in progress.
///
/// A list that loads in the background gets a box in the corner where the
/// messages also appear, with a spinner and the time it has taken; the keys
/// keep working. It makes room when a message is showing.
/// An action that waits for AWS gets a box in the middle of the screen,
/// because nothing else can be done until it is over.
pub fn render_loader(app: &App, f: &mut Frame) {
    let area = f.area();
    let yellow = Style::default().fg(Color::Yellow);

    if let Some(busy) = &app.busy {
        let text = format!("⠿  {busy}…");
        let width = (text.chars().count() as u16 + 12).max(40).min(area.width);
        let height = 5.min(area.height);
        let waiting = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        f.render_widget(Clear, waiting);
        f.render_widget(
            Paragraph::new(text)
                .alignment(Alignment::Center)
                .style(yellow.bold())
                .block(
                    Block::default()
                        .title(Span::styled(
                            " Please wait ",
                            Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
                        ))
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(yellow)
                        .padding(Padding::vertical(1)),
                ),
            waiting,
        );
    }

    let lines: Vec<String> = app
        .loading
        .iter()
        .map(|load| {
            let what = match load.service {
                Service::ParameterStore => "Loading parameters",
                Service::SecretsManager => "Loading secrets",
            };
            format!(
                "{}  {what}…{}",
                spinner_frame(load.started),
                elapsed_text(load.started.elapsed().as_secs())
            )
        })
        .collect();
    if lines.is_empty() {
        return;
    }

    // In the corner of the messages, so the eye finds it, and small: the
    // list and the header say the same, and what is under the box (the
    // end of a value, the last lines of the quick start) is covered for
    // as long as the load takes.
    let corner = corner(app);
    let width = LOADER_WIDTH.min(corner_width(corner, area));
    let height = (lines.len() as u16 + 2).min(area.height);
    let message_rows = app
        .status
        .as_ref()
        .map(|status| toast_place(&status.text, area, corner).0.height)
        .unwrap_or(0);
    let loader = corner_place(corner, area, width, height, message_rows);

    f.render_widget(Clear, loader);
    f.render_widget(
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(yellow.bold())
            .block(
                Block::default()
                    .title(Span::styled(
                        " ⟳ Working ",
                        Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
                    ))
                    .title_bottom(
                        Line::from(" you can keep using the keys ")
                            .right_aligned()
                            .fg(Color::DarkGray),
                    )
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(yellow)
                    .padding(Padding::horizontal(2)),
            ),
        loader,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_text_breaks_at_spaces() {
        assert_eq!(
            wrap_text("could not save the secret value", 12),
            vec!["could not", "save the", "secret value"]
        );
        assert_eq!(wrap_text("short", 20), vec!["short"]);
    }

    #[test]
    fn wrap_text_cuts_words_that_are_too_long() {
        assert_eq!(
            wrap_text("arn:aws:iam::123456789012:user/me denied", 10),
            vec!["arn:aws:ia", "m::1234567", "89012:user", "/me denied"]
        );
    }

    /// The text of a line, without its colours.
    fn text_of(line: &Line) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn a_line_that_fits_is_left_as_it_is() {
        let line = Line::from(vec![Span::raw("Name: "), "/qa/app".red().bold()]);
        let cut = cut_line(line.clone(), 13);
        assert_eq!(text_of(&cut), "Name: /qa/app");
        // The colours stay too.
        assert_eq!(cut.spans[1].style, line.spans[1].style);
    }

    #[test]
    fn a_line_that_is_too_long_ends_with_an_ellipsis() {
        let line = Line::from(vec![Span::raw("Name: "), "/qa/app/env".red()]);
        let cut = cut_line(line.clone(), 12);
        assert_eq!(text_of(&cut), "Name: /qa/a…");
        assert_eq!(cut.width(), 12);
        // The "…" has the colour of the text that it stands for.
        assert_eq!(cut.spans[1].style, line.spans[1].style);

        // Cut inside the first part: the second part is gone.
        let cut = cut_line(line.clone(), 4);
        assert_eq!(text_of(&cut), "Nam…");
        assert_eq!(cut.spans.len(), 1);

        assert_eq!(text_of(&cut_line(line.clone(), 1)), "…");
        assert_eq!(text_of(&cut_line(line, 0)), "");
    }

    #[test]
    fn a_cut_line_never_takes_more_than_its_width() {
        // Each of these letters is two columns wide.
        let cut = cut_line(Line::from("ab日本語"), 6);
        assert_eq!(text_of(&cut), "ab日…");
        assert!(cut.width() <= 6);

        assert_eq!(text_of(&cut_line(Line::from("ab日本"), 6)), "ab日本");
    }

    #[test]
    fn a_line_break_inside_a_value_is_shown_as_a_space() {
        let description = Span::raw("first\nsecond\tthird");
        let cut = cut_line(Line::from(vec![description]), 40);
        assert_eq!(text_of(&cut), "first second third");
    }

    #[test]
    fn elapsed_time_is_shown_once_it_is_worth_saying() {
        assert_eq!(elapsed_text(0), "");
        assert_eq!(elapsed_text(1), "");
        assert_eq!(elapsed_text(7), "   7s");
    }

    #[test]
    fn the_longest_line_of_keys_that_fits_is_chosen() {
        let variants = [
            "j/k: scroll  y: copy  Esc: back",
            "y: copy  Esc: back",
            "Esc",
        ];
        assert_eq!(fit_hint(&variants, 80), variants[0]);
        assert_eq!(fit_hint(&variants, 31), variants[0]);
        assert_eq!(fit_hint(&variants, 30), variants[1]);
        // Nothing fits: the shortest one, never an empty line.
        assert_eq!(fit_hint(&variants, 2), "Esc");
        assert_eq!(fit_hint(&[], 10), "");
    }

    #[test]
    fn wrap_text_keeps_line_breaks() {
        assert_eq!(wrap_text("one\ntwo", 10), vec!["one", "two"]);
    }
}
