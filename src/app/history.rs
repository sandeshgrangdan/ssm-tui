//! Version history of a parameter or a secret, and the differences between
//! versions.

use chrono::{DateTime, Utc};
use ratatui::{layout::Rect, widgets::ListState};

use crate::app::Service;

/// One line of a comparison between two texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLine {
    Same(String),
    Added(String),
    Removed(String),
}

/// Above this many line pairs the comparison is not computed line by line,
/// to keep the screen responsive.
const MAX_DIFF_CELLS: usize = 4_000_000;

/// Compares two texts line by line. Lines only in `old` come back as
/// `Removed`, lines only in `new` as `Added`.
pub fn diff_lines(old: &str, new: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();

    // Lines that both texts start or end with are the same by definition.
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a_mid, b_mid) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);

    let mut out: Vec<DiffLine> = a[..prefix]
        .iter()
        .map(|line| DiffLine::Same(line.to_string()))
        .collect();

    let (n, m) = (a_mid.len(), b_mid.len());
    if n * m > MAX_DIFF_CELLS {
        out.extend(a_mid.iter().map(|line| DiffLine::Removed(line.to_string())));
        out.extend(b_mid.iter().map(|line| DiffLine::Added(line.to_string())));
    } else {
        // lcs[i][j]: length of the longest common run of lines of
        // a_mid[i..] and b_mid[j..].
        let mut lcs = vec![vec![0u32; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i][j] = if a_mid[i] == b_mid[j] {
                    lcs[i + 1][j + 1] + 1
                } else {
                    lcs[i + 1][j].max(lcs[i][j + 1])
                };
            }
        }

        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if a_mid[i] == b_mid[j] {
                out.push(DiffLine::Same(a_mid[i].to_string()));
                i += 1;
                j += 1;
            } else if lcs[i + 1][j] >= lcs[i][j + 1] {
                out.push(DiffLine::Removed(a_mid[i].to_string()));
                i += 1;
            } else {
                out.push(DiffLine::Added(b_mid[j].to_string()));
                j += 1;
            }
        }
        out.extend(
            a_mid[i..]
                .iter()
                .map(|line| DiffLine::Removed(line.to_string())),
        );
        out.extend(
            b_mid[j..]
                .iter()
                .map(|line| DiffLine::Added(line.to_string())),
        );
    }

    out.extend(
        a[a.len() - suffix..]
            .iter()
            .map(|line| DiffLine::Same(line.to_string())),
    );
    out
}

/// How many lines a comparison added and removed.
pub fn diff_stats(lines: &[DiffLine]) -> (usize, usize) {
    let added = lines
        .iter()
        .filter(|line| matches!(line, DiffLine::Added(_)))
        .count();
    let removed = lines
        .iter()
        .filter(|line| matches!(line, DiffLine::Removed(_)))
        .count();
    (added, removed)
}

/// Makes a value comparable line by line: JSON written on one line (the way
/// Secrets Manager stores key/value pairs) is spread over several lines, so
/// that a change to one key shows up as one changed line.
pub fn comparable(text: &str) -> String {
    let trimmed = text.trim();
    if !trimmed.contains('\n') && (trimmed.starts_with('{') || trimmed.starts_with('[')) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Ok(pretty) = serde_json::to_string_pretty(&value) {
                return pretty;
            }
        }
    }
    text.to_string()
}

/// A date as shown in the version list.
pub fn format_secs(secs: i64) -> String {
    DateTime::<Utc>::from_timestamp(secs, 0)
        .map(|date| date.format("%d %b %Y %H:%M").to_string())
        .unwrap_or_default()
}

/// One stored version of a parameter or a secret.
#[derive(Debug, Clone)]
pub struct HistoryEntry {
    /// Short name of the version: `v12` for a parameter, the start of the
    /// version id for a secret.
    pub label: String,
    /// When the version was stored, already formatted. Empty when unknown.
    pub date: String,
    /// Who stored it (parameters only).
    pub user: Option<String>,
    /// Parameter labels, or the secret's staging labels (`AWSCURRENT`...).
    pub tags: Vec<String>,
    pub is_current: bool,
    /// The value, or why it could not be read.
    pub value: Result<String, String>,
}

/// What the right side of the history view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryView {
    /// What this version changed compared with the one before it.
    DiffPrevious,
    /// What changed between this version and the current one.
    DiffCurrent,
    /// The whole value of this version.
    Value,
}

impl HistoryView {
    pub fn next(self) -> Self {
        match self {
            HistoryView::DiffPrevious => HistoryView::DiffCurrent,
            HistoryView::DiffCurrent => HistoryView::Value,
            HistoryView::Value => HistoryView::DiffPrevious,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HistoryView::DiffPrevious => "Changes in this version",
            HistoryView::DiffCurrent => "Compared with current",
            HistoryView::Value => "Full value",
        }
    }
}

/// How many lines each version added and removed compared with the version
/// before it. `None` for the oldest version and where a value can't be read.
pub fn version_stats(entries: &[HistoryEntry]) -> Vec<Option<(usize, usize)>> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let older = entries.get(index + 1)?;
            match (&older.value, &entry.value) {
                (Ok(old), Ok(new)) => {
                    Some(diff_stats(&diff_lines(&comparable(old), &comparable(new))))
                }
                _ => None,
            }
        })
        .collect()
}

/// Where the chart was drawn last, so that a click finds its version.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChartPlace {
    pub area: Rect,
    /// Width of the scale on the left.
    pub gutter: u16,
    /// Width of one version.
    pub slot: u16,
    /// The first version shown, counted from the oldest.
    pub first: usize,
    /// How many versions are shown.
    pub count: usize,
}

/// The open history view.
#[derive(Debug, Clone)]
pub struct History {
    pub service: Service,
    pub name: String,
    /// Newest first.
    pub entries: Vec<HistoryEntry>,
    pub state: ListState,
    pub view: HistoryView,
    /// The cursor is in the content panel (true) or the version list.
    pub focus_content: bool,
    pub scroll: usize,
    /// What the content panel shows, rebuilt when the version or view changes.
    pub title: String,
    pub content: Vec<DiffLine>,
    /// A note above the content, such as "oldest version kept".
    pub note: Option<String>,
    /// Where the two panels were drawn last, for the mouse.
    pub list_area: Rect,
    pub content_area: Rect,
    /// Lines added and removed by each version, in the order of `entries`.
    pub stats: Vec<Option<(usize, usize)>>,
    /// Is the chart of changes wanted? It is still left out on a small screen.
    pub show_chart: bool,
    pub chart: ChartPlace,
}

impl History {
    pub fn new(service: Service, name: &str, entries: Vec<HistoryEntry>) -> Self {
        let mut history = Self {
            service,
            name: name.to_string(),
            stats: version_stats(&entries),
            show_chart: true,
            chart: ChartPlace::default(),
            entries,
            state: ListState::default(),
            view: HistoryView::DiffPrevious,
            focus_content: false,
            scroll: 0,
            title: String::new(),
            content: vec![],
            note: None,
            list_area: Rect::default(),
            content_area: Rect::default(),
        };
        if !history.entries.is_empty() {
            history.state.select(Some(0));
        }
        history.refresh();
        history
    }

    /// The version drawn at this screen column of the chart, as an index
    /// into `entries`.
    pub fn version_at_chart_column(&self, column: u16) -> Option<usize> {
        let chart = self.chart;
        let start = chart.area.x + chart.gutter;
        if chart.slot == 0 || column < start {
            return None;
        }
        let shown = ((column - start) / chart.slot) as usize;
        if shown >= chart.count {
            return None;
        }
        // The chart runs from the oldest version to the newest.
        self.entries.len().checked_sub(chart.first + shown + 1)
    }

    pub fn selected(&self) -> Option<&HistoryEntry> {
        self.state.selected().and_then(|i| self.entries.get(i))
    }

    fn current(&self) -> Option<&HistoryEntry> {
        self.entries
            .iter()
            .find(|entry| entry.is_current)
            .or(self.entries.first())
    }

    pub fn select(&mut self, index: usize) {
        if index < self.entries.len() {
            self.state.select(Some(index));
            self.scroll = 0;
            self.refresh();
        }
    }

    /// Towards older versions.
    pub fn next(&mut self) {
        if let Some(index) = self.state.selected() {
            self.select((index + 1).min(self.entries.len().saturating_sub(1)));
        }
    }

    /// Towards newer versions.
    pub fn previous(&mut self) {
        if let Some(index) = self.state.selected() {
            self.select(index.saturating_sub(1));
        }
    }

    pub fn cycle_view(&mut self) {
        self.view = self.view.next();
        self.scroll = 0;
        self.refresh();
    }

    pub fn scroll_by(&mut self, delta: isize) {
        let last = self.content.len().saturating_sub(1);
        self.scroll = self.scroll.saturating_add_signed(delta).min(last);
    }

    fn show_value(&mut self, value: &str) {
        self.content = comparable(value)
            .lines()
            .map(|line| DiffLine::Same(line.to_string()))
            .collect();
    }

    fn show_diff(&mut self, old: &str, new: &str) {
        self.content = diff_lines(&comparable(old), &comparable(new));
        if diff_stats(&self.content) == (0, 0) {
            self.note = Some(String::from("No differences."));
        }
    }

    /// Rebuilds the content panel for the selected version and view.
    pub fn refresh(&mut self) {
        self.note = None;
        self.content = vec![];
        self.title = String::new();

        let Some(index) = self.state.selected() else {
            self.note = Some(String::from("No versions found."));
            return;
        };
        let entry = self.entries[index].clone();

        let value = match &entry.value {
            Ok(value) => value.clone(),
            Err(reason) => {
                self.title = entry.label.clone();
                self.note = Some(format!("This version can't be read. {reason}"));
                return;
            }
        };

        match self.view {
            HistoryView::Value => {
                self.title = entry.label.clone();
                self.show_value(&value);
            }
            HistoryView::DiffPrevious => match self.entries.get(index + 1).cloned() {
                None => {
                    self.title = entry.label.clone();
                    self.note = Some(String::from(
                        "This is the oldest version kept, so there is nothing to compare it with.",
                    ));
                    self.show_value(&value);
                }
                Some(older) => {
                    self.title = format!("{} → {}", older.label, entry.label);
                    match &older.value {
                        Ok(old) => self.show_diff(old, &value),
                        Err(reason) => {
                            self.note = Some(format!("{} can't be read. {reason}", older.label));
                            self.show_value(&value);
                        }
                    }
                }
            },
            HistoryView::DiffCurrent => {
                let Some(current) = self.current().cloned() else {
                    return;
                };
                if current.label == entry.label {
                    self.title = entry.label.clone();
                    self.note = Some(String::from("This is the current version."));
                    self.show_value(&value);
                    return;
                }
                self.title = format!("{} → {} (current)", entry.label, current.label);
                match &current.value {
                    Ok(new) => self.show_diff(&value, new),
                    Err(reason) => {
                        self.note = Some(format!("The current version can't be read. {reason}"));
                        self.show_value(&value);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use DiffLine::{Added, Removed, Same};

    fn same(text: &str) -> DiffLine {
        Same(text.to_string())
    }
    fn added(text: &str) -> DiffLine {
        Added(text.to_string())
    }
    fn removed(text: &str) -> DiffLine {
        Removed(text.to_string())
    }

    #[test]
    fn identical_texts_have_no_changes() {
        let lines = diff_lines("a\nb", "a\nb");
        assert_eq!(lines, vec![same("a"), same("b")]);
        assert_eq!(diff_stats(&lines), (0, 0));
    }

    #[test]
    fn a_changed_line_is_removed_then_added() {
        assert_eq!(
            diff_lines("HOST=a\nPORT=1\nTLS=on", "HOST=a\nPORT=2\nTLS=on"),
            vec![
                same("HOST=a"),
                removed("PORT=1"),
                added("PORT=2"),
                same("TLS=on")
            ]
        );
    }

    #[test]
    fn added_and_removed_lines_are_found_in_the_middle() {
        assert_eq!(
            diff_lines("a\nb\nc\nd", "a\nc\nx\nd"),
            vec![same("a"), removed("b"), same("c"), added("x"), same("d")]
        );
    }

    #[test]
    fn empty_sides() {
        assert_eq!(diff_lines("", "a\nb"), vec![added("a"), added("b")]);
        assert_eq!(diff_lines("a", ""), vec![removed("a")]);
        assert!(diff_lines("", "").is_empty());
    }

    #[test]
    fn repeated_lines_are_matched_in_order() {
        let lines = diff_lines("x\nx\ny", "x\ny\ny");
        assert_eq!(diff_stats(&lines), (1, 1));
        let rebuilt: Vec<&str> = lines
            .iter()
            .filter_map(|line| match line {
                Same(text) | Added(text) => Some(text.as_str()),
                Removed(_) => None,
            })
            .collect();
        assert_eq!(rebuilt, vec!["x", "y", "y"]);
    }

    #[test]
    fn one_line_json_is_spread_out_so_one_key_is_one_line() {
        assert_eq!(
            comparable(r#"{"user":"a","port":1}"#),
            "{\n  \"user\": \"a\",\n  \"port\": 1\n}"
        );
        assert_eq!(comparable("A=1\nB=2"), "A=1\nB=2");
        assert_eq!(comparable("{not json"), "{not json");
        assert_eq!(comparable("{\n \"a\": 1\n}"), "{\n \"a\": 1\n}");
    }

    #[test]
    fn dates_are_formatted() {
        assert_eq!(format_secs(1_700_000_000), "14 Nov 2023 22:13");
    }

    fn entry(label: &str, value: &str, is_current: bool) -> HistoryEntry {
        HistoryEntry {
            label: label.to_string(),
            date: String::new(),
            user: None,
            tags: vec![],
            is_current,
            value: Ok(value.to_string()),
        }
    }

    fn history() -> History {
        History::new(
            Service::ParameterStore,
            "/app",
            vec![
                entry("v3", "A=1\nB=3\nC=1", true),
                entry("v2", "A=1\nB=2", false),
                entry("v1", "A=1", false),
            ],
        )
    }

    #[test]
    fn opens_on_the_newest_version_with_its_changes() {
        let history = history();
        assert_eq!(history.state.selected(), Some(0));
        assert_eq!(history.title, "v2 → v3");
        assert_eq!(
            history.content,
            vec![same("A=1"), removed("B=2"), added("B=3"), added("C=1")]
        );
        assert_eq!(history.note, None);
    }

    #[test]
    fn the_oldest_version_shows_its_value_with_a_note() {
        let mut history = history();
        history.next();
        history.next();
        history.next(); // already at the end
        assert_eq!(history.state.selected(), Some(2));
        assert_eq!(history.title, "v1");
        assert_eq!(history.content, vec![same("A=1")]);
        assert!(history.note.as_ref().unwrap().contains("oldest version"));
    }

    #[test]
    fn compared_with_current_shows_what_changed_since() {
        let mut history = history();
        history.select(2);
        history.cycle_view();
        assert_eq!(history.view, HistoryView::DiffCurrent);
        assert_eq!(history.title, "v1 → v3 (current)");
        assert_eq!(
            history.content,
            vec![same("A=1"), added("B=3"), added("C=1")]
        );

        history.select(0);
        assert_eq!(
            history.note.as_deref(),
            Some("This is the current version.")
        );
    }

    #[test]
    fn full_value_view_and_view_cycle() {
        let mut history = history();
        history.cycle_view();
        history.cycle_view();
        assert_eq!(history.view, HistoryView::Value);
        assert_eq!(history.content.len(), 3);
        history.cycle_view();
        assert_eq!(history.view, HistoryView::DiffPrevious);
    }

    #[test]
    fn versions_with_the_same_value_say_no_differences() {
        let history = History::new(
            Service::SecretsManager,
            "s",
            vec![entry("b", "x", true), entry("a", "x", false)],
        );
        assert_eq!(history.note.as_deref(), Some("No differences."));
    }

    #[test]
    fn secret_json_is_compared_key_by_key() {
        let history = History::new(
            Service::SecretsManager,
            "s",
            vec![
                entry("new", r#"{"user":"a","pw":"2"}"#, true),
                entry("old", r#"{"user":"a","pw":"1"}"#, false),
            ],
        );
        assert_eq!(diff_stats(&history.content), (1, 1));
        assert!(history.content.contains(&removed("  \"pw\": \"1\"")));
        assert!(history.content.contains(&added("  \"pw\": \"2\"")));
    }

    #[test]
    fn an_unreadable_version_is_explained() {
        let mut broken = entry("v2", "", true);
        broken.value = Err(String::from("AccessDenied"));
        let mut history = History::new(
            Service::ParameterStore,
            "/app",
            vec![broken, entry("v1", "A=1", false)],
        );
        assert!(history.note.as_ref().unwrap().contains("AccessDenied"));
        assert!(history.content.is_empty());

        history.select(1);
        history.cycle_view(); // compared with the unreadable current one
        assert!(history
            .note
            .as_ref()
            .unwrap()
            .contains("current version can't be read"));
    }

    #[test]
    fn scrolling_stops_at_both_ends() {
        let mut history = history();
        history.scroll_by(-2);
        assert_eq!(history.scroll, 0);
        history.scroll_by(100);
        assert_eq!(history.scroll, 3);
        history.next();
        assert_eq!(history.scroll, 0);
    }

    #[test]
    fn each_version_knows_how_much_it_changed() {
        let history = history();
        // v3 changed B and added C, v2 added B, v1 has nothing before it.
        assert_eq!(history.stats, vec![Some((2, 1)), Some((1, 0)), None]);
        assert!(history.show_chart);
    }

    #[test]
    fn an_unreadable_version_has_no_change_count() {
        let mut broken = entry("v2", "", false);
        broken.value = Err(String::from("AccessDenied"));
        let stats = version_stats(&[entry("v3", "A", true), broken, entry("v1", "A", false)]);
        assert_eq!(stats, vec![None, None, None]);
    }

    #[test]
    fn a_chart_column_leads_to_its_version() {
        let mut history = history();
        history.chart = ChartPlace {
            area: Rect::new(40, 3, 60, 9),
            gutter: 5,
            slot: 7,
            first: 0,
            count: 3,
        };
        assert_eq!(history.version_at_chart_column(44), None); // the scale
        assert_eq!(history.version_at_chart_column(45), Some(2)); // v1, oldest
        assert_eq!(history.version_at_chart_column(52), Some(1));
        assert_eq!(history.version_at_chart_column(65), Some(0)); // v3
        assert_eq!(history.version_at_chart_column(66), None); // past the last

        history.chart.first = 1;
        history.chart.count = 2;
        assert_eq!(history.version_at_chart_column(45), Some(1));
    }

    #[test]
    fn empty_history() {
        let history = History::new(Service::ParameterStore, "/app", vec![]);
        assert_eq!(history.note.as_deref(), Some("No versions found."));
        assert!(history.selected().is_none());
    }
}
