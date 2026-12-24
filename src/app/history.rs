//! Version history of a parameter or a secret, and the differences between
//! versions.

use chrono::{DateTime, Utc};
use ratatui::{layout::Rect, widgets::ListState};

use crate::app::{
    aws::{parameter_store, secrets_manager},
    compare::read_found,
    find::lower,
    input::user_input::UserInput,
    save::SaveInput,
    App, Service,
};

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

/// How long ago something happened, in words.
pub fn ago(seconds: i64) -> String {
    let plural = |count: i64, unit: &str| {
        if count == 1 {
            format!("1 {unit} ago")
        } else {
            format!("{count} {unit}s ago")
        }
    };
    match seconds {
        i64::MIN..=59 => String::from("just now"),
        60..=3_599 => plural(seconds / 60, "minute"),
        3_600..=86_399 => plural(seconds / 3_600, "hour"),
        86_400..=2_591_999 => plural(seconds / 86_400, "day"),
        2_592_000..=31_535_999 => plural(seconds / 2_592_000, "month"),
        _ => plural(seconds / 31_536_000, "year"),
    }
}

/// A date with the day of the week, the seconds and how long ago it was.
pub fn format_full(secs: i64, now: i64) -> String {
    DateTime::<Utc>::from_timestamp(secs, 0)
        .map(|date| {
            format!(
                "{} ({})",
                date.format("%a, %d %b %Y %H:%M:%S UTC"),
                ago(now - secs)
            )
        })
        .unwrap_or_default()
}

/// A property of a version. When the version before had another value, that
/// is said too, because such a change is easy to miss.
pub fn with_was(current: &str, older: Option<&str>) -> String {
    match older {
        Some(older) if older != current => {
            let shown = if older.is_empty() { "empty" } else { older };
            format!("{current} (was {shown})")
        }
        _ => current.to_string(),
    }
}

/// Who an AWS user ARN stands for, in words. The last part of an assumed
/// role is the session name, which is the person when they sign in with SSO.
pub fn describe_user(arn: &str) -> String {
    let resource = arn.splitn(6, ':').nth(5).unwrap_or(arn);
    let parts: Vec<&str> = resource.split('/').collect();
    match parts.as_slice() {
        ["assumed-role", role, session] => format!("{session}, using the role {role}"),
        ["user", .., name] => format!("{name} (IAM user)"),
        ["root"] => String::from("the account root user"),
        _ => resource.rsplit('/').next().unwrap_or(resource).to_string(),
    }
}

/// One stored version of a parameter or a secret.
#[derive(Debug, Clone)]
pub struct HistoryEntry {
    /// Short name of the version: `v12` for a parameter, the start of the
    /// version id for a secret.
    pub label: String,
    /// The version in full, to ask AWS for it: the number of a parameter
    /// version, the version id of a secret.
    pub id: String,
    /// When the version was stored, already formatted. Empty when unknown.
    pub date: String,
    /// Who stored it (parameters only).
    pub user: Option<String>,
    /// Parameter labels, or the secret's staging labels (`AWSCURRENT`...).
    pub tags: Vec<String>,
    pub is_current: bool,
    /// Facts about the version for the details panel, as name and text:
    /// who changed it, when, its type...
    pub details: Vec<(String, String)>,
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

/// The lines that each version added, removed or changed compared with the
/// version before it, in lower case, in the order of `entries`. For the
/// oldest version they are the lines of its value: with it, all of them
/// came into being. `None` where a value can't be read.
pub fn changed_lines(entries: &[HistoryEntry]) -> Vec<Option<Vec<String>>> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let new = entry.value.as_ref().ok()?;
            let Some(older) = entries.get(index + 1) else {
                return Some(comparable(new).lines().map(lower).collect());
            };
            let old = older.value.as_ref().ok()?;
            Some(
                diff_lines(&comparable(old), &comparable(new))
                    .into_iter()
                    .filter_map(|line| match line {
                        DiffLine::Added(text) | DiffLine::Removed(text) => Some(lower(&text)),
                        DiffLine::Same(_) => None,
                    })
                    .collect(),
            )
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
    /// The versions in the list, newest first: all of them, or with a
    /// filter those that changed a line with its text.
    pub entries: Vec<HistoryEntry>,
    /// Every version that AWS keeps, newest first.
    pub all: Vec<HistoryEntry>,
    /// For each version in the list, its place in `all`.
    shown: Vec<usize>,
    /// Lines added and removed by each version, in the order of `all`.
    all_stats: Vec<Option<(usize, usize)>>,
    /// The lines that each version changed, in the order of `all`. Filled
    /// when the filter is used for the first time.
    changed: Option<Vec<Option<Vec<String>>>>,
    /// The text that a version must have changed to stay in the list.
    pub filter: UserInput,
    /// The field for that text is open and takes the keys.
    pub filter_open: bool,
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
    /// Is the panel with the details of the selected version wanted?
    pub show_details: bool,
    pub chart: ChartPlace,
}

impl History {
    pub fn new(service: Service, name: &str, entries: Vec<HistoryEntry>) -> Self {
        let stats = version_stats(&entries);
        let mut history = Self {
            service,
            name: name.to_string(),
            all: entries.clone(),
            shown: (0..entries.len()).collect(),
            all_stats: stats.clone(),
            changed: None,
            filter: UserInput::new(),
            filter_open: false,
            stats,
            show_chart: true,
            show_details: true,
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

    /// The details of the selected version and what the changes panel shows,
    /// as plain text to paste into a ticket or a chat.
    pub fn report(&self) -> String {
        let mut lines = vec![format!("{} - {}", self.service.label(), self.name)];
        if let Some(entry) = self.selected() {
            for (name, text) in &entry.details {
                lines.push(format!("{name}: {text}"));
            }
        }
        lines.push(String::new());
        lines.push(format!("{}: {}", self.view.label(), self.title));
        if let Some(note) = &self.note {
            lines.push(note.clone());
        }
        for line in &self.content {
            lines.push(match line {
                DiffLine::Same(text) => format!("  {text}"),
                DiffLine::Added(text) => format!("+ {text}"),
                DiffLine::Removed(text) => format!("- {text}"),
            });
        }
        lines.join("\n")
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
        self.all
            .iter()
            .find(|entry| entry.is_current)
            .or(self.all.first())
    }

    /// The text of the filter that is on, or an empty text.
    pub fn filter_text(&self) -> &str {
        self.filter.input.trim()
    }

    /// Is version `index` of the list the oldest one that AWS keeps?
    pub fn is_oldest(&self, index: usize) -> bool {
        self.shown
            .get(index)
            .is_some_and(|&place| place + 1 == self.all.len())
    }

    /// The versions whose values could not be read. With a filter on they
    /// are left out: nobody knows what they changed.
    pub fn unread(&self) -> usize {
        self.all.iter().filter(|entry| entry.value.is_err()).count()
    }

    /// Builds the list again after the filter text changed. Only the
    /// versions stay that added, removed or changed a line with that text,
    /// without regard to upper and lower case. The cursor stays on its
    /// version when that is still listed.
    pub fn apply_filter(&mut self) {
        let selected = self
            .state
            .selected()
            .and_then(|i| self.shown.get(i).copied());
        let text = lower(self.filter_text());

        self.shown = if text.is_empty() {
            (0..self.all.len()).collect()
        } else {
            let all = &self.all;
            let changed = self.changed.get_or_insert_with(|| changed_lines(all));
            (0..all.len())
                .filter(|&place| {
                    changed[place]
                        .as_ref()
                        .is_some_and(|lines| lines.iter().any(|line| line.contains(&text)))
                })
                .collect()
        };
        self.entries = self.shown.iter().map(|&i| self.all[i].clone()).collect();
        self.stats = self.shown.iter().map(|&i| self.all_stats[i]).collect();

        let index = selected
            .and_then(|place| self.shown.iter().position(|&shown| shown == place))
            .or((!self.shown.is_empty()).then_some(0));
        self.state = ListState::default().with_selected(index);
        self.scroll = 0;
        self.refresh();
    }

    /// `/`: opens the field for the filter text.
    pub fn open_filter(&mut self) {
        self.filter_open = true;
        self.focus_content = false;
        self.filter.move_cursor_end();
    }

    /// Takes the filter off and closes its field. Returns false when no
    /// filter was on and no field was open.
    pub fn clear_filter(&mut self) -> bool {
        let was_on = self.filter_open || !self.filter.input.is_empty();
        self.filter_open = false;
        self.filter = UserInput::new();
        if was_on {
            self.apply_filter();
        }
        was_on
    }

    /// What the title of the version list says while a filter is on:
    /// "changed DB_HOST: 3 of 12 versions".
    pub fn filter_title(&self) -> Option<String> {
        let text = self.filter_text();
        (!text.is_empty()).then(|| self.filter_title_with(text))
    }

    /// The same with `text` in the place of the filter text, for a title
    /// that has to cut a long one.
    pub fn filter_title_with(&self, text: &str) -> String {
        let total = self.all.len();
        let versions = if total == 1 { "version" } else { "versions" };
        format!(
            "changed {text}: {} of {total} {versions}",
            self.entries.len()
        )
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
            self.title = String::from("none");
            self.note = Some(if self.filter_text().is_empty() {
                String::from("No versions found.")
            } else {
                let mut note = format!(
                    "No version added, removed or changed a line with `{}`.",
                    self.filter_text()
                );
                match self.unread() {
                    0 => {}
                    1 => note.push_str(" 1 version could not be read and is left out."),
                    unread => note.push_str(&format!(
                        " {unread} versions could not be read and are left out."
                    )),
                }
                note
            });
            return;
        };
        let entry = self.entries[index].clone();
        // The version before it, also when a filter keeps that one out of
        // the list.
        let before = self.all.get(self.shown[index] + 1).cloned();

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
            HistoryView::DiffPrevious => match before {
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

impl App {
    /// Reads the stored versions of an item of this session's account.
    async fn read_history(
        &self,
        service: Service,
        name: &str,
    ) -> Result<Vec<HistoryEntry>, String> {
        #[cfg(test)]
        if let Some(crate::app::compare::Access::Fake(fake)) = &self.accounts.here {
            return fake.history(name);
        }
        match service {
            Service::ParameterStore => match self.ssm_client() {
                Some(client) => parameter_store::get_parameter_history(&client, name).await,
                None => Err(String::from("The AWS client is not ready.")),
            },
            Service::SecretsManager => match self.sm_client.clone() {
                Some(client) => secrets_manager::get_secret_history(&client, name).await,
                None => Err(String::from("The AWS client is not ready.")),
            },
        }
    }

    /// Opens the version history of the selected parameter or secret. On a
    /// problem nothing opens and a message says why.
    pub async fn open_history(&mut self) {
        let Some(name) = self.selected_name() else {
            self.set_error("Select an item first.");
            return;
        };
        match self.read_history(self.service, &name).await {
            Ok(entries) => self.history = Some(History::new(self.service, &name, entries)),
            Err(err) => self.set_error(format!("Could not read the history of `{name}`. {err}")),
        }
    }

    /// Reads the versions of the open history view again, after a restore:
    /// the new version is then on top and selected. The view and what it
    /// shows or hides stay as they were.
    pub(crate) async fn reload_history(&mut self) -> Result<(), String> {
        let Some(old) = self.history.as_ref() else {
            return Ok(());
        };
        let (service, name) = (old.service, old.name.clone());
        let entries = self.read_history(service, &name).await?;
        let mut new = History::new(service, &name, entries);
        if let Some(old) = self.history.as_ref() {
            new.view = old.view;
            new.show_chart = old.show_chart;
            new.show_details = old.show_details;
            new.filter = old.filter.clone();
            // The new version on top is selected when the filter lists it.
            new.apply_filter();
        }
        self.history = Some(new);
        Ok(())
    }

    /// `R` in the history view: writes the value of the selected version
    /// again, as a new version. It goes through the review box, which shows
    /// the current text against the restored one. Nothing is written before
    /// Enter is pressed there.
    pub async fn restore_version(&mut self) {
        if self.refuse_write() {
            return;
        }
        let Some(history) = self.history.as_ref() else {
            return;
        };
        let (service, name) = (history.service, history.name.clone());
        let Some(entry) = history.selected().cloned() else {
            self.set_error("There is no version to restore.");
            return;
        };
        if entry.is_current {
            self.set_error("This is the current version.");
            return;
        }
        let Some(place) = self.place_here(&name) else {
            self.set_error("The AWS client is not ready.");
            return;
        };

        let label = &entry.label;
        let text = match service {
            // The history read every version of a parameter with its value.
            Service::ParameterStore => match &entry.value {
                Ok(text) => text.clone(),
                Err(reason) => {
                    self.set_error(format!(
                        "{label} can't be read, so it can't be restored. {reason}"
                    ));
                    return;
                }
            },
            // AWS removes old versions of a secret that carry no label, so
            // this one is asked for again by its id.
            Service::SecretsManager => {
                match place.access.secret_version(&name, &entry.id, None).await {
                    Ok(Some(text)) => text,
                    Ok(None) => {
                        self.set_error(format!(
                            "AWS no longer has version {label} of `{name}`. It can't be restored."
                        ));
                        return;
                    }
                    Err(reason) => {
                        self.set_error(format!("Could not read version {label}. {reason}"));
                        return;
                    }
                }
            }
        };

        // What AWS has now: the restore is compared with it, replaces it
        // and, for a parameter, keeps its settings.
        let current = match read_found(&place, service).await {
            Ok(current) => current,
            Err(reason) => {
                self.set_error(reason);
                return;
            }
        };
        if current.text() == text {
            self.set_error(format!(
                "{label} has the same value as the current version. There is nothing to restore."
            ));
            return;
        }

        let (label, done) = match service {
            Service::ParameterStore => (
                format!("Restore version {}", entry.id),
                format!("Restored version {} of `{name}`.", entry.id),
            ),
            Service::SecretsManager => (
                if entry.date.is_empty() {
                    format!("Restore version {label}")
                } else {
                    format!("Restore version {label} ({})", entry.date)
                },
                format!("Restored version {label} of `{name}` as a new version."),
            ),
        };
        self.open_review(SaveInput {
            name,
            current,
            new_text: text,
            new_description: None,
            label,
            writer: place.writer(service),
            production: place.production,
            on_screen: true,
        });
        if let Some(review) = self.review.as_mut() {
            review.saved = Some(done);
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
    fn time_ago_is_said_in_words() {
        assert_eq!(ago(-5), "just now");
        assert_eq!(ago(59), "just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(7_200), "2 hours ago");
        assert_eq!(ago(86_400), "1 day ago");
        assert_eq!(ago(86_400 * 45), "1 month ago");
        assert_eq!(ago(86_400 * 800), "2 years ago");
    }

    #[test]
    fn the_full_date_has_the_weekday_seconds_and_age() {
        assert_eq!(
            format_full(1_700_000_000, 1_700_000_000 + 3 * 86_400),
            "Tue, 14 Nov 2023 22:13:20 UTC (3 days ago)"
        );
    }

    #[test]
    fn a_changed_property_says_what_it_was() {
        assert_eq!(
            with_was("SecureString", Some("String")),
            "SecureString (was String)"
        );
        assert_eq!(with_was("String", Some("String")), "String");
        assert_eq!(with_was("String", None), "String");
        assert_eq!(with_was("new text", Some("")), "new text (was empty)");
    }

    #[test]
    fn user_arns_are_explained() {
        assert_eq!(
            describe_user(
                "arn:aws:sts::123:assumed-role/AWSReservedSSO_Admin_ab12/alice@example.com"
            ),
            "alice@example.com, using the role AWSReservedSSO_Admin_ab12"
        );
        assert_eq!(
            describe_user("arn:aws:iam::123:user/team/bob"),
            "bob (IAM user)"
        );
        assert_eq!(
            describe_user("arn:aws:iam::123:root"),
            "the account root user"
        );
        assert_eq!(describe_user("something-else"), "something-else");
    }

    #[test]
    fn dates_are_formatted() {
        assert_eq!(format_secs(1_700_000_000), "14 Nov 2023 22:13");
    }

    fn entry(label: &str, value: &str, is_current: bool) -> HistoryEntry {
        HistoryEntry {
            id: String::new(),
            label: label.to_string(),
            date: String::new(),
            user: None,
            tags: vec![],
            is_current,
            details: vec![],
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

    /// Five versions of a .env text. DB_HOST is there from the start,
    /// changed in v3 and v5; v4 changed something else.
    fn hosts() -> History {
        History::new(
            Service::ParameterStore,
            "/app",
            vec![
                entry("v5", "DB_HOST=c\nPORT=2\nNEW=1", true),
                entry("v4", "DB_HOST=b\nPORT=2", false),
                entry("v3", "DB_HOST=b\nPORT=1", false),
                entry("v2", "DB_HOST=a\nPORT=1", false),
                entry("v1", "DB_HOST=a", false),
            ],
        )
    }

    fn labels(history: &History) -> Vec<&str> {
        history
            .entries
            .iter()
            .map(|entry| entry.label.as_str())
            .collect()
    }

    fn filter(history: &mut History, text: &str) {
        history.filter = UserInput::with_text(text);
        history.apply_filter();
    }

    #[test]
    fn the_filter_keeps_the_versions_that_changed_a_line_with_the_text() {
        let mut history = hosts();
        assert_eq!(history.filter_title(), None);

        // Upper and lower case are the same. v1 counts: its value has it.
        filter(&mut history, "db_host");
        assert_eq!(labels(&history), ["v5", "v3", "v1"]);
        assert_eq!(
            history.filter_title().as_deref(),
            Some("changed db_host: 3 of 5 versions")
        );
        // The numbers of the list and of the chart follow.
        assert_eq!(history.stats, [Some((2, 1)), Some((1, 1)), None]);
        assert!(history.is_oldest(2) && !history.is_oldest(1));
        // Every version is still there for the rest.
        assert_eq!(history.all.len(), 5);

        // A line that was only removed counts too.
        let mut history = History::new(
            Service::ParameterStore,
            "/app",
            vec![entry("v2", "A=1", true), entry("v1", "A=1\nOLD=x", false)],
        );
        filter(&mut history, "OLD");
        assert_eq!(labels(&history), ["v2", "v1"]);
        // A line that stayed the same does not.
        filter(&mut history, "A=");
        assert_eq!(labels(&history), ["v1"]);
        assert_eq!(
            history.filter_title().as_deref(),
            Some("changed A=: 1 of 2 versions")
        );
    }

    #[test]
    fn a_filtered_version_is_still_compared_with_the_version_before_it() {
        let mut history = hosts();
        filter(&mut history, "DB_HOST");
        // v5 against v4, which the filter keeps out of the list.
        assert_eq!(history.state.selected(), Some(0));
        assert_eq!(history.title, "v4 → v5");
        assert_eq!(
            history.content,
            vec![
                removed("DB_HOST=b"),
                added("DB_HOST=c"),
                same("PORT=2"),
                added("NEW=1")
            ]
        );
        history.next();
        assert_eq!(history.title, "v2 → v3");
        history.next();
        assert_eq!(history.title, "v1");

        // Compared with current: the current version, also when it is not
        // in the list.
        filter(&mut history, "PORT");
        assert_eq!(labels(&history), ["v4", "v2"]);
        history.view = HistoryView::DiffCurrent;
        history.refresh();
        assert!(
            history.title.ends_with("→ v5 (current)"),
            "{}",
            history.title
        );
    }

    #[test]
    fn the_cursor_stays_on_its_version_while_the_filter_changes() {
        let mut history = hosts();
        history.select(2);
        filter(&mut history, "DB_HOST");
        assert_eq!(history.selected().unwrap().label, "v3");
        // v3 did not change this: the first version of the list is taken.
        filter(&mut history, "PORT=2");
        assert_eq!(labels(&history), ["v4"]);
        assert_eq!(history.selected().unwrap().label, "v4");
        // Back to all versions, still on the same one.
        assert!(history.clear_filter());
        assert_eq!(labels(&history).len(), 5);
        assert_eq!(history.selected().unwrap().label, "v4");
        assert!(!history.clear_filter());
    }

    #[test]
    fn a_filter_that_no_version_matches_says_so() {
        let mut history = hosts();
        filter(&mut history, "nothing like this");
        assert!(history.entries.is_empty());
        assert_eq!(history.state.selected(), None);
        assert_eq!(history.selected().map(|entry| &entry.label), None);
        assert_eq!(
            history.note.as_deref(),
            Some("No version added, removed or changed a line with `nothing like this`.")
        );
        assert_eq!(
            history.filter_title().as_deref(),
            Some("changed nothing like this: 0 of 5 versions")
        );
        // Moving in an empty list does nothing.
        history.next();
        history.previous();
        assert_eq!(history.state.selected(), None);
    }

    #[test]
    fn a_version_that_can_not_be_read_is_left_out_and_counted_in_the_note() {
        let mut unread = entry("v2", "", false);
        unread.value = Err("AccessDenied".into());
        let mut history = History::new(
            Service::SecretsManager,
            "app/db",
            vec![entry("v3", "A=1", true), unread, entry("v1", "A=1", false)],
        );
        assert_eq!(history.unread(), 1);
        // v3 can't be compared with v2, and v2 itself can't be read.
        filter(&mut history, "A=1");
        assert_eq!(labels(&history), ["v1"]);
        filter(&mut history, "zzz");
        assert_eq!(
            history.note.as_deref(),
            Some("No version added, removed or changed a line with `zzz`. 1 version could not be read and is left out.")
        );
    }

    #[test]
    fn a_secret_on_one_line_is_looked_at_key_by_key() {
        let mut history = History::new(
            Service::SecretsManager,
            "app/db",
            vec![
                entry("b", r#"{"host":"db2","user":"app"}"#, true),
                entry("a", r#"{"host":"db1","user":"app"}"#, false),
            ],
        );
        filter(&mut history, "user");
        assert_eq!(labels(&history), ["a"]);
        filter(&mut history, "host");
        assert_eq!(labels(&history), ["b", "a"]);
    }

    #[test]
    fn opening_the_field_moves_the_keys_to_the_version_list() {
        let mut history = hosts();
        history.focus_content = true;
        history.filter = UserInput::with_text("port");
        history.filter.character_index = 0;
        history.open_filter();
        assert!(history.filter_open && !history.focus_content);
        assert_eq!(history.filter.character_index, 4);
        assert_eq!(history.filter_text(), "port");
    }

    #[tokio::test]
    async fn a_reload_of_the_view_keeps_the_filter() {
        use crate::app::compare::fake::{two_accounts, FakeAccount};

        let here = FakeAccount::new("123456789012").with_history("/app", hosts().all);
        let mut app = App::new(crate::app::Args::default());
        two_accounts(&mut app, &here, &FakeAccount::new("210987654321"));
        let mut history = hosts();
        filter(&mut history, "DB_HOST");
        history.show_chart = false;
        app.history = Some(history);

        app.reload_history().await.unwrap();
        let history = app.history.as_ref().unwrap();
        assert_eq!(history.filter_text(), "DB_HOST");
        assert_eq!(labels(history), ["v5", "v3", "v1"]);
        assert!(!history.show_chart);
        assert_eq!(history.selected().unwrap().label, "v5");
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
    fn the_report_has_the_details_and_the_changes_as_text() {
        let mut history = history();
        history.entries[0].details = vec![
            ("Changed by".into(), "alice (IAM user)".into()),
            ("Version".into(), "3".into()),
        ];
        assert_eq!(
            history.report(),
            "Parameter Store - /app\n\
             Changed by: alice (IAM user)\n\
             Version: 3\n\
             \n\
             Changes in this version: v2 → v3\n  A=1\n- B=2\n+ B=3\n+ C=1"
        );
    }

    #[test]
    fn empty_history() {
        let history = History::new(Service::ParameterStore, "/app", vec![]);
        assert_eq!(history.note.as_deref(), Some("No versions found."));
        assert!(history.selected().is_none());
    }

    mod restore {
        use super::super::*;
        use crate::app::{
            aws::READ_ONLY,
            compare::{
                fake::{two_accounts, FakeAccount},
                Read,
            },
            input::user_input::UserInput,
            save::{fake::parameter, Current},
            Args,
        };

        fn version(label: &str, id: &str, value: &str, is_current: bool) -> HistoryEntry {
            HistoryEntry {
                label: label.to_string(),
                id: id.to_string(),
                date: String::from("01 Dec 2026 10:00"),
                user: None,
                tags: vec![],
                is_current,
                details: vec![],
                value: Ok(value.to_string()),
            }
        }

        fn message(app: &App) -> Option<&str> {
            app.status.as_ref().map(|status| status.text.as_str())
        }

        /// The history view of the parameter `name` with three versions.
        /// What is saved into it can be read back.
        async fn parameter_history(name: &str) -> (App, FakeAccount) {
            let here = FakeAccount::new("123456789012").with_history(
                name,
                vec![
                    version("v3", "3", "A=1\nB=3", true),
                    version("v2", "2", "A=1\nB=2", false),
                    version("v1", "1", "A=1", false),
                ],
            );
            here.put(
                name,
                Read::Found(Current::Parameter {
                    current: CurrentParameter {
                        description: Some(String::from("kept")),
                        ..parameter(name, "A=1\nB=3", 3)
                    },
                    exists: true,
                }),
            );
            here.takes_writes_for(name);
            let mut app = App::new(Args::default());
            app.parameter_stores.items = vec![name.to_string()];
            app.set_ps_list();
            app.list_select(0);
            two_accounts(&mut app, &here, &FakeAccount::new("210987654321"));
            app.open_history().await;
            assert_eq!(app.history.as_ref().unwrap().entries.len(), 3);
            (app, here)
        }

        use crate::app::aws::parameter_store::CurrentParameter;

        #[tokio::test]
        async fn an_older_version_goes_through_the_review_and_becomes_a_new_version() {
            let (mut app, here) = parameter_history("/dev/shop/env").await;
            app.history.as_mut().unwrap().next();
            app.restore_version().await;

            let review = app.review.as_ref().unwrap();
            assert_eq!(review.input.name, "/dev/shop/env");
            assert_eq!(review.input.label, "Restore version 2");
            // The current text against the restored one.
            assert_eq!(review.input.current.text(), "A=1\nB=3");
            assert_eq!(review.input.new_text, "A=1\nB=2");
            // The settings are the current ones, read from AWS now.
            let Current::Parameter { current, exists } = &review.input.current else {
                panic!("a parameter");
            };
            assert!(*exists);
            assert_eq!(current.version, 3);
            assert_eq!(current.description.as_deref(), Some("kept"));
            assert!(review.input.on_screen && !review.needs_name());
            assert_eq!(here.writer().writes(), 0);

            app.confirm_review().await;
            assert!(app.review.is_none(), "{:?}", message(&app));
            assert_eq!(here.writer().calls(), ["check", "write A=1\nB=2"]);
            assert_eq!(
                message(&app),
                Some("Restored version 2 of `/dev/shop/env`. It is version 4 now.")
            );

            // The history was read again: the new version is on top,
            // current and selected.
            let history = app.history.as_ref().unwrap();
            let labels: Vec<&str> = history
                .entries
                .iter()
                .map(|entry| entry.label.as_str())
                .collect();
            assert_eq!(labels, ["v4", "v3", "v2", "v1"]);
            assert!(history.entries[0].is_current && !history.entries[1].is_current);
            assert_eq!(history.state.selected(), Some(0));
            assert_eq!(history.entries[0].value.as_deref(), Ok("A=1\nB=2"));
        }

        #[tokio::test]
        async fn the_view_and_its_panels_stay_as_they_were_after_a_restore() {
            let (mut app, _) = parameter_history("/dev/shop/env").await;
            let history = app.history.as_mut().unwrap();
            history.next();
            history.cycle_view();
            history.show_chart = false;
            app.restore_version().await;
            app.confirm_review().await;
            let history = app.history.as_ref().unwrap();
            assert_eq!(history.view, HistoryView::DiffCurrent);
            assert!(!history.show_chart && history.show_details);
        }

        #[tokio::test]
        async fn the_current_version_and_one_with_the_same_value_are_not_restored() {
            let (mut app, here) = parameter_history("/dev/shop/env").await;
            app.restore_version().await;
            assert!(app.review.is_none());
            assert_eq!(message(&app), Some("This is the current version."));
            // Nothing was read for it.
            assert_eq!(here.calls(), ["history /dev/shop/env"]);

            // A colleague saved the value of v2 since the view was opened.
            here.writer().colleague_saves("A=1\nB=2", "leo");
            app.history.as_mut().unwrap().next();
            app.status = None;
            app.restore_version().await;
            assert!(app.review.is_none());
            assert_eq!(
                message(&app),
                Some("v2 has the same value as the current version. There is nothing to restore.")
            );
            assert_eq!(here.writer().writes(), 0);
        }

        #[tokio::test]
        async fn read_only_mode_restores_nothing_and_reads_nothing() {
            let (mut app, here) = parameter_history("/dev/shop/env").await;
            app.session.read_only = true;
            app.history.as_mut().unwrap().next();
            app.restore_version().await;
            assert!(app.review.is_none());
            assert_eq!(message(&app), Some(READ_ONLY));
            assert_eq!(here.calls(), ["history /dev/shop/env"]);
        }

        #[tokio::test]
        async fn a_restore_in_production_asks_for_the_name() {
            let (mut app, here) = parameter_history("/prod/shop/env").await;
            app.history.as_mut().unwrap().next();
            app.restore_version().await;
            assert!(app.review.as_ref().unwrap().needs_name());
            app.confirm_review().await;
            assert_eq!(here.writer().writes(), 0);
            app.review.as_mut().unwrap().typed = UserInput::with_text("/prod/shop/env");
            app.confirm_review().await;
            assert_eq!(here.writer().item().unwrap().text, "A=1\nB=2");
        }

        #[tokio::test]
        async fn a_colleague_who_saved_since_is_shown_before_the_restore_writes() {
            let (mut app, here) = parameter_history("/dev/shop/env").await;
            app.history.as_mut().unwrap().next();
            app.restore_version().await;
            here.writer().colleague_saves("A=1\nB=3\nC=9", "leo");
            app.confirm_review().await;
            assert!(app.review.as_ref().unwrap().conflict.is_some());
            assert_eq!(here.writer().writes(), 0);
        }

        #[tokio::test]
        async fn a_version_that_could_not_be_read_is_not_restored() {
            let (mut app, _) = parameter_history("/dev/shop/env").await;
            let history = app.history.as_mut().unwrap();
            history.entries[1].value = Err(String::from("AccessDeniedException"));
            history.next();
            app.restore_version().await;
            assert!(app.review.is_none());
            assert_eq!(
                message(&app),
                Some("v2 can't be read, so it can't be restored. AccessDeniedException")
            );
        }

        /// The history view of a secret with a current and an older version.
        async fn secret_history(here: FakeAccount) -> (App, FakeAccount) {
            let name = "dev/shop/db";
            let here = here
                .with_secret(name, "{\"password\":\"new\"}")
                .with_history(
                    name,
                    vec![
                        version("1", "1", "{\"password\":\"new\"}", true),
                        version(
                            "0a1b2c3d",
                            "0a1b2c3d-1111-2222",
                            "{\"password\":\"old\"}",
                            false,
                        ),
                    ],
                );
            here.takes_writes_for(name);
            let mut app = App::new(Args::default());
            app.service = Service::SecretsManager;
            app.secrets
                .set_entries(vec![crate::app::secrets::SecretEntry {
                    name: name.to_string(),
                    ..Default::default()
                }]);
            app.secrets.apply_filter("");
            app.list_select(0);
            two_accounts(&mut app, &here, &FakeAccount::new("210987654321"));
            app.open_history().await;
            app.history.as_mut().unwrap().next();
            (app, here)
        }

        #[tokio::test]
        async fn an_older_version_of_a_secret_is_read_by_its_id_and_restored() {
            let here = FakeAccount::new("123456789012").with_version(
                "dev/shop/db",
                "0a1b2c3d-1111-2222",
                "{\"password\":\"old\"}",
            );
            let (mut app, here) = secret_history(here).await;
            app.restore_version().await;

            assert!(here
                .calls()
                .contains(&String::from("version 0a1b2c3d-1111-2222 of dev/shop/db")));
            let review = app.review.as_ref().unwrap();
            assert_eq!(
                review.input.label,
                "Restore version 0a1b2c3d (01 Dec 2026 10:00)"
            );
            assert_eq!(review.input.current.text(), "{\"password\":\"new\"}");
            assert_eq!(review.input.new_text, "{\"password\":\"old\"}");
            // The description is left alone.
            assert_eq!(review.input.new_description, None);

            app.confirm_review().await;
            assert!(app.review.is_none(), "{:?}", message(&app));
            assert_eq!(here.writer().item().unwrap().text, "{\"password\":\"old\"}");
            assert_eq!(
                message(&app),
                Some("Restored version 0a1b2c3d of `dev/shop/db` as a new version.")
            );
            assert!(app.history.as_ref().unwrap().entries[0].is_current);
            assert_eq!(app.history.as_ref().unwrap().entries.len(), 3);
        }

        #[tokio::test]
        async fn a_version_that_aws_no_longer_has_is_said_so() {
            // The history still lists it, but AWS removed it since.
            let (mut app, here) = secret_history(FakeAccount::new("123456789012")).await;
            app.restore_version().await;
            assert!(app.review.is_none());
            assert_eq!(
                message(&app),
                Some("AWS no longer has version 0a1b2c3d of `dev/shop/db`. It can't be restored.")
            );
            assert_eq!(here.writer().writes(), 0);
        }
    }
}
