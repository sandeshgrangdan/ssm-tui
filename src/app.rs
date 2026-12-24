use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use aws::parameter_store::{PsData, SsmClient};
use aws::session::{Identity, Session};
use aws_sdk_ssm::types::{ParameterTier, ParameterType};
use clap::Parser;

use crate::ui::widgets::state_fullist::StatefulList;
use input::user_input::{
    InputMode::{self, Editing, Normal},
    UserInput,
};
use ratatui::{layout::Rect, widgets::ScrollbarState};

use secrets::{SecretEntry, SecretsState};

// Public mod
pub mod aws;
pub mod clipboard;
pub mod compare;
pub mod copy_menu;
pub mod duplicate;
pub mod editor;
pub mod find;
pub mod history;
pub mod input;
pub mod pairs;
pub mod save;
pub mod secrets;

/// The AWS service the TUI is showing.
#[derive(clap::ValueEnum, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// Systems Manager Parameter Store
    #[default]
    #[value(name = "ps", alias = "parameter-store")]
    ParameterStore,
    /// Secrets Manager
    #[value(name = "sm", alias = "secrets-manager")]
    SecretsManager,
}

impl Service {
    pub fn label(&self) -> &'static str {
        match self {
            Service::ParameterStore => "Parameter Store",
            Service::SecretsManager => "Secrets Manager",
        }
    }

    pub fn other(&self) -> Service {
        match self {
            Service::ParameterStore => Service::SecretsManager,
            Service::SecretsManager => Service::ParameterStore,
        }
    }
}

/// A short message shown as a toast in the top-right corner. It goes away
/// on its own after a few seconds.
#[derive(Debug, Clone)]
pub struct Status {
    pub text: String,
    pub is_error: bool,
    pub created: Instant,
}

impl Status {
    /// How long the message stays. Errors stay longer than confirmations,
    /// and long texts longer still, so there is time to read them.
    pub fn lifetime(&self) -> Duration {
        let base = if self.is_error { 8 } else { 4 };
        let reading = (self.text.chars().count() / 60) as u64;
        Duration::from_secs((base + reading).min(20))
    }

    /// The time left before the message goes away.
    pub fn remaining(&self) -> Duration {
        self.lifetime().saturating_sub(self.created.elapsed())
    }

    pub fn expired(&self) -> bool {
        self.remaining().is_zero()
    }
}

/// The result of a list reload that ran in the background.
#[derive(Debug)]
pub enum Loaded {
    Parameters(Result<PsData, String>),
    Secrets(Result<Vec<SecretEntry>, String>),
}

/// Where the answer of a question to AWS that runs in the background is put.
type Slot<T> = Arc<Mutex<Option<T>>>;

/// A list reload that is still running. The key loop keeps going while it
/// runs, so the screen can show a spinner instead of freezing.
#[derive(Debug, Clone)]
pub struct Loading {
    pub service: Service,
    pub started: Instant,
    /// Say "Reloaded ..." when done (a reload the user asked for).
    pub announce: bool,
    /// Something was written while this reload ran. Its answer may hold the
    /// data from before the write, so it is thrown away and asked again.
    pub stale: bool,
    slot: Slot<Loaded>,
}

#[cfg(test)]
impl Loading {
    /// A reload that never finishes, to draw the screen while one is running.
    pub fn pending(service: Service) -> Self {
        Self {
            service,
            started: Instant::now(),
            announce: false,
            stale: false,
            slot: Arc::new(Mutex::new(None)),
        }
    }

    /// A reload whose answer is `loaded`, to be taken in by the next tick.
    pub fn finished(service: Service, loaded: Loaded) -> Self {
        Self {
            slot: Arc::new(Mutex::new(Some(loaded))),
            ..Self::pending(service)
        }
    }
}

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The spinner frame for something that started at `started`.
pub fn spinner_frame(started: Instant) -> &'static str {
    SPINNER[(started.elapsed().as_millis() / 80) as usize % SPINNER.len()]
}

/// A number of lines in words: "1 line", "3 lines".
pub fn lines_text(lines: usize) -> String {
    if lines == 1 {
        String::from("1 line")
    } else {
        format!("{lines} lines")
    }
}

/// The longest reason that a message shows whole.
const REASON_LENGTH: usize = 60;

/// A reason from AWS, short enough for a message box of a few rows. A long
/// one is cut down to its error code, or to its start, and says where the
/// rest is: in the value panel of the parameter `name`.
///
/// The box is drawn over the panels and popups, and an access error with
/// two ARNs in it would cover ten rows of them.
pub fn short_reason(reason: &str, name: &str) -> String {
    if reason.chars().count() <= REASON_LENGTH {
        return reason.to_string();
    }
    // "AccessDeniedException: User: arn:... is not authorized to ...": the
    // code says the most in the fewest letters.
    let start = match reason.split_once(": ") {
        Some((code, _)) if !code.is_empty() && !code.contains(char::is_whitespace) => {
            format!("{code}.")
        }
        _ => {
            let start: String = reason.chars().take(REASON_LENGTH).collect();
            format!("{}…", start.trim_end())
        }
    };
    format!("{start} Select `{name}` to see the whole reason.")
}

/// Why AWS refuses `name` for a new parameter or a new secret, whatever
/// names exist: a character that it does not take, or a start that it
/// keeps for itself.
pub fn name_rule_problem(service: Service, name: &str) -> Option<String> {
    if let Some(problem) = name_character_problem(service, name) {
        return Some(problem);
    }
    if service == Service::ParameterStore {
        let start = name.trim_start_matches('/').to_ascii_lowercase();
        if start.starts_with("aws") || start.starts_with("ssm") {
            return Some(String::from("A name can't start with aws or ssm."));
        }
    }
    None
}

/// Why no parameter or secret can have the name `name`: it has a character
/// that AWS takes in no name.
pub fn name_character_problem(service: Service, name: &str) -> Option<String> {
    let (extra, listed) = match service {
        Service::ParameterStore => ("._-/", ". - _ /"),
        Service::SecretsManager => ("/_+=.@-", "/ _ + = . @ -"),
    };
    if let Some(bad) = name
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || extra.contains(*c)))
    {
        let bad = if bad == ' ' {
            String::from("a space")
        } else {
            format!("`{bad}`")
        };
        return Some(format!(
            "A name can't have {bad}. Use letters, digits and {listed}"
        ));
    }
    None
}

/// Whether a name typed for a new parameter or secret can be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameCheck {
    /// Nothing typed yet.
    Empty,
    /// It can't be used; the text says why.
    Taken(String),
    Free,
}

impl NameCheck {
    /// The reason the name can't be used, if it can't.
    pub fn problem(&self, what: &str) -> Option<String> {
        match self {
            NameCheck::Empty => Some(format!("Enter a {what} name.")),
            NameCheck::Taken(reason) => Some(reason.clone()),
            NameCheck::Free => None,
        }
    }
}

/// Where the two main panels were drawn last, for mouse events.
#[derive(Debug, Clone, Copy, Default)]
pub struct PanelAreas {
    pub list: Rect,
    pub details: Rect,
}

#[derive(Parser, Debug, Clone)]
pub enum SelectedTab {
    List,
    Details,
}

// ANCHOR_END: action
/// The start options. The text at the top of `-h` is the description in
/// Cargo.toml.
#[derive(Parser, Debug, Default, Clone)]
#[command(version, about, long_about = None)]
pub struct Args {
    /// Name of your AWS profile.
    #[arg(short, long, default_value_t = String::from("None"), hide_default_value = true)]
    pub profile: String,

    /// AWS Region.
    #[arg(short, long, default_value_t = String::from("None"), hide_default_value = true)]
    pub region: String,

    /// Service to open first: `ps` (Parameter Store) or `sm` (Secrets Manager).
    #[arg(short, long, value_enum, default_value_t = Service::ParameterStore)]
    pub service: Service,

    /// Start with the mouse off, so that dragging selects text as in any
    /// terminal. Press `m` inside the TUI to turn the mouse on or off.
    #[arg(long)]
    pub no_mouse: bool,

    /// Mark everything in this session as production, for an account whose names do not say so.
    #[arg(long)]
    pub prod: bool,

    /// Change nothing: every key that adds, edits or deletes is refused.
    #[arg(long)]
    pub read_only: bool,
}

/// Application.
#[derive(Debug, Clone)]
pub struct App {
    pub selected_tab: SelectedTab,
    pub vertical_scroll: usize,
    pub vertical_scroll_state: ScrollbarState,
    /// should the application exit?
    pub should_quit: bool,
    /// counter
    pub parameter_stores: StatefulList,
    pub scroll: u16,
    pub filter_ps_list: bool,
    pub search: (bool, UserInput),
    pub add_ps: (bool, UserInput),
    pub add_ps_desc: (bool, UserInput),
    pub delete_ps: (bool, UserInput),
    pub ps_tier: ParameterTier,
    pub ps_type: ParameterType,
    /// The data type chosen in the add form, as a place in `DATA_TYPES`.
    pub ps_data_type: usize,
    /// The list of data types, while it is open: the highlighted one.
    pub data_type_picker: Option<usize>,
    /// The add form moved the tier to Advanced itself, for a data type that
    /// needs it. It moves back when that data type is given up again.
    pub tier_switched: bool,
    ssm_client: SsmClient,
    pub args: Args,
    pub show_help: bool,
    /// Does the TUI listen to the mouse (wheel and click)? When off, the
    /// terminal handles the mouse itself and dragging selects text.
    pub mouse_enabled: bool,
    /// The copy view: the content alone on the whole screen, to select
    /// several lines with the mouse without the panels beside it.
    pub copy_view: bool,
    pub copy_scroll: usize,
    /// Number of lines in the copy view, to stop scrolling at the end.
    pub copy_lines: usize,
    /// How far the help page is scrolled, and how far it can go.
    pub help_scroll: u16,
    pub help_max_scroll: u16,
    pub input_mode: InputMode,
    /// Which service is on screen.
    pub service: Service,
    pub secrets: SecretsState,
    pub(crate) sm_client: Option<aws_sdk_secretsmanager::Client>,
    /// Has the parameter list been fetched at least once?
    pub ps_loaded: bool,
    pub status: Option<Status>,
    /// List reloads running in the background.
    pub loading: Vec<Loading>,
    /// A short action in progress ("Saving..."), shown next to the spinner.
    pub busy: Option<String>,
    pub areas: PanelAreas,
    /// Number of lines in the details panel, to stop scrolling at the end.
    pub details_lines: usize,
    /// The box that asks for the name of a copy, while it is open.
    pub duplicate: Option<duplicate::Duplicate>,
    /// The version history view, while it is open.
    pub history: Option<history::History>,
    /// Where this session works and what it may do, for the header.
    pub session: Session,
    pub(crate) sts_client: Option<aws_sdk_sts::Client>,
    /// The question "who is signed in?" while it is on its way.
    identity_check: Option<Slot<Result<(String, String), String>>>,
    /// The reason why AWS did not say who is signed in was shown. It is
    /// said once, not after every reload.
    identity_problem_said: bool,
    /// Why the last load of the parameter list failed. A good load clears
    /// it; until then the list panel says so.
    pub ps_load_error: Option<String>,
    /// The same for the list of secrets.
    pub sm_load_error: Option<String>,
    /// A save that waits for a look: the review box, and the conflict box
    /// when somebody else saved in the meantime.
    pub review: Option<save::Review>,
    /// The secret form asked "Discard your change?" after Esc.
    pub discard_form_asked: bool,
    /// The first value of a new parameter whose name AWS had already: kept
    /// while the name is changed in the add form, so that it is not typed
    /// twice.
    pub add_value: Option<String>,
    /// The box that asks what to compare the selected item with, while it
    /// is open.
    pub compare: Option<compare::Compare>,
    /// The compare view, while it is open.
    pub comparison: Option<compare::Comparison>,
    /// The other AWS accounts that a comparison reached in this session.
    pub accounts: compare::Accounts,
    /// The places where the filter text is found in the value on screen:
    /// which one `n` and `N` are at, counted from 0.
    pub value_match: usize,
    /// How many such places the value panel found when it was drawn last.
    pub value_matches: usize,
    /// The value panel scrolls to the match at its next draw. Only the
    /// draw knows how the lines are broken into rows.
    pub value_match_jump: bool,
    /// The copy menu, while it is open.
    pub copy_menu: Option<copy_menu::CopyMenu>,
}

// ANCHOR: application_impl
impl App {
    /// Constructs a new instance of [`App`].
    pub fn new(args: Args) -> Self {
        Self {
            selected_tab: SelectedTab::List,
            vertical_scroll: 0,
            vertical_scroll_state: ScrollbarState::default(),
            parameter_stores: StatefulList::new(),
            should_quit: false,
            scroll: 0,
            filter_ps_list: false,
            search: (false, UserInput::new()),
            add_ps: (false, UserInput::new()),
            add_ps_desc: (false, UserInput::new()),
            delete_ps: (false, UserInput::new()),
            ps_tier: ParameterTier::Standard,
            ps_type: ParameterType::String,
            ps_data_type: 0,
            data_type_picker: None,
            tier_switched: false,
            input_mode: InputMode::Normal,
            ssm_client: SsmClient::None,
            service: args.service,
            secrets: SecretsState::new(),
            sm_client: None,
            ps_loaded: false,
            status: None,
            loading: vec![],
            busy: None,
            areas: PanelAreas::default(),
            details_lines: 0,
            history: None,
            duplicate: None,
            session: Session {
                prod: args.prod,
                read_only: args.read_only,
                ..Session::default()
            },
            sts_client: None,
            identity_check: None,
            identity_problem_said: false,
            ps_load_error: None,
            sm_load_error: None,
            review: None,
            discard_form_asked: false,
            add_value: None,
            compare: None,
            comparison: None,
            accounts: compare::Accounts::default(),
            value_match: 0,
            value_matches: 0,
            value_match_jump: true,
            copy_menu: None,
            mouse_enabled: !args.no_mouse,
            args,
            help_scroll: 0,
            help_max_scroll: 0,
            copy_view: false,
            copy_scroll: 0,
            copy_lines: 0,
            show_help: false, // ssm_client: aws::parameter_store::get_aws_client(args.profile, args.region).await
        }
    }

    /// Set should_quit to true to quit the application.
    pub fn quit(&mut self) {
        self.should_quit = true;
    }

    pub fn increment_scrol(&mut self) {
        self.scroll += 1;
    }

    pub fn decrement_scrol(&mut self) {
        if self.scroll == 0 {
            self.scroll = 0;
        } else {
            self.scroll -= 1;
        }
    }

    pub fn clear_scrol(&mut self) {
        self.scroll = 0;
    }

    pub fn toggle_search(&mut self) {
        if self.search.0 {
            self.input_mode = Normal;
        } else {
            self.input_mode = Editing;
        }
        self.search.0 = !self.search.0
    }

    pub fn set_info(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            is_error: false,
            created: Instant::now(),
        });
    }

    pub fn set_error(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            is_error: true,
            created: Instant::now(),
        });
    }

    /// In read-only mode: says that nothing can be changed, and returns
    /// true. Every action that writes asks this first.
    pub fn refuse_write(&mut self) -> bool {
        if self.session.read_only {
            self.set_error(aws::READ_ONLY);
        }
        self.session.read_only
    }

    /// Does the parameter or secret `name` count as production here?
    pub fn is_production(&self, name: &str) -> bool {
        self.session.names_production(name)
    }

    /// Why the last load of this service's list failed, while that stands.
    pub fn load_error(&self, service: Service) -> Option<&str> {
        match service {
            Service::ParameterStore => self.ps_load_error.as_deref(),
            Service::SecretsManager => self.sm_load_error.as_deref(),
        }
    }

    /// Asks AWS in the background who is signed in, for the header. Does
    /// nothing while the question is already on its way.
    pub fn start_identity_check(&mut self) {
        if self.identity_check.is_some() {
            return;
        }
        let Some(client) = self.sts_client.clone() else {
            return;
        };
        let slot = Arc::new(Mutex::new(None));
        let result = slot.clone();
        tokio::spawn(async move {
            let answer = aws::session::caller_identity(&client).await;
            if let Ok(mut slot) = result.lock() {
                *slot = Some(answer);
            }
        });
        self.session.identity = Identity::Checking;
        self.identity_check = Some(slot);
    }

    /// Is the question "who is signed in?" still on its way?
    pub fn identity_pending(&self) -> bool {
        self.identity_check.is_some()
    }

    /// Puts the answer to "who is signed in?" in the header. Without an
    /// answer the header says "unknown": nothing is guessed.
    pub fn apply_identity(&mut self, answer: Result<(String, String), String>) {
        match answer {
            Ok((account, arn)) => {
                self.session.identity = Identity::Known { account, arn };
                self.identity_problem_said = false;
            }
            Err(reason) => {
                self.session.identity = Identity::Unknown;
                // A list that could not be loaded already says what is
                // wrong, and stays on screen. The same trouble is not
                // reported a second time on top of it.
                let said_by_list = self.ps_load_error.is_some() || self.sm_load_error.is_some();
                if !self.identity_problem_said && !said_by_list {
                    self.set_error(format!("Could not check who is signed in. {reason}"));
                }
                self.identity_problem_said = true;
            }
        }
    }

    /// Scrolls the details panel back to the top. Called when another
    /// value comes on screen, so the first place where the filter text is
    /// found in it is the one to show.
    pub fn reset_details_scroll(&mut self) {
        self.clear_scrol();
        self.vertical_scroll = 0;
        self.vertical_scroll_state = self.vertical_scroll_state.position(0);
        self.value_match = 0;
        self.value_match_jump = true;
    }

    /// The rows of text that the details panel shows at once.
    pub fn details_page(&self) -> usize {
        // Without the border and the empty row at the foot.
        (self.areas.details.height.saturating_sub(3) as usize).max(1)
    }

    /// Puts the details panel at row `row`, or at its last screen of rows
    /// when `row` is further down.
    pub fn scroll_details_to(&mut self, row: usize) {
        let last_screen = self.details_lines.saturating_sub(self.details_page());
        self.vertical_scroll = row.min(last_screen);
        self.scroll = self.vertical_scroll as u16;
        self.vertical_scroll_state = self.vertical_scroll_state.position(self.vertical_scroll);
    }

    /// Scrolls the details panel by `pages` screens of rows, no further
    /// than its last screen of rows.
    pub fn page_details(&mut self, pages: isize) {
        let rows = pages.saturating_mul(self.details_page() as isize);
        self.scroll_details_to(self.vertical_scroll.saturating_add_signed(rows));
    }

    /// The text of the filter that is on, or an empty text.
    pub fn filter_text(&self) -> &str {
        self.search.1.input.trim()
    }

    /// `n` and `N`: goes to the next or the previous place where the filter
    /// text is found in the value on screen, around the ends.
    pub fn next_match(&mut self, forward: bool) {
        if self.filter_text().is_empty() {
            self.set_error("n and N jump between the places where the filter text is found in the value. Press / and type a filter first.");
            return;
        }
        if self.value_matches == 0 {
            let hidden = self.service == Service::SecretsManager
                && self.secrets.selected_name().is_some()
                && self.secrets.selected_value().is_none();
            let filter = self.filter_text().to_string();
            self.set_error(if hidden {
                format!("The secret value is hidden, so nothing is looked for in it. Press v to show it, then n to find `{filter}`.")
            } else {
                format!("`{filter}` is not in this value.")
            });
            return;
        }
        let count = self.value_matches;
        let at = self.value_match.min(count - 1);
        self.value_match = if forward {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        };
        self.value_match_jump = true;
    }

    /// How many items the list of the service on screen shows.
    pub fn list_len(&self) -> usize {
        match self.service {
            Service::ParameterStore => self.parameter_stores.display_items.len(),
            Service::SecretsManager => self.secrets.display_items.len(),
        }
    }

    /// The place of the list cursor of the service on screen.
    pub fn list_selected(&self) -> Option<usize> {
        match self.service {
            Service::ParameterStore => self.parameter_stores.state.selected(),
            Service::SecretsManager => self.secrets.state.selected(),
        }
    }

    /// Puts the list cursor on the first item.
    pub fn list_first(&mut self) {
        self.list_select(0);
    }

    /// Puts the list cursor on the last item.
    pub fn list_last(&mut self) {
        self.list_select(self.list_len().saturating_sub(1));
    }

    /// Moves the list cursor by `pages` screens of rows. It stops at the
    /// first and at the last item.
    pub fn list_page(&mut self, pages: isize) {
        let len = self.list_len();
        if len == 0 {
            return;
        }
        // The rows inside the border.
        let page = (self.areas.list.height.saturating_sub(2) as usize).max(1);
        let target = match self.list_selected() {
            Some(index) => index.saturating_add_signed(pages.saturating_mul(page as isize)),
            None => 0,
        };
        self.list_select(target.min(len - 1));
    }

    /// Builds the list of the service on screen again from the filter text
    /// and the order, and keeps the cursor on the same item when it is
    /// still listed.
    pub fn rebuild_list(&mut self) {
        let selected = self.selected_name();
        match self.service {
            Service::ParameterStore => self.set_ps_list(),
            Service::SecretsManager => {
                let filter = self.search.1.input.clone();
                self.secrets.apply_filter(&filter);
            }
        }
        let index = selected.as_ref().and_then(|name| match self.service {
            Service::ParameterStore => {
                let items = &self.parameter_stores.display_items;
                items.iter().position(|item| item == name)
            }
            Service::SecretsManager => {
                let items = &self.secrets.display_items;
                items.iter().position(|item| item == name)
            }
        });
        match index {
            // The same item: the value panel stays where it is.
            Some(index) => match self.service {
                Service::ParameterStore => self.parameter_stores.state.select(Some(index)),
                Service::SecretsManager => self.secrets.state.select(Some(index)),
            },
            None => self.reset_details_scroll(),
        }
    }

    /// One pass of the main loop: brings both lists up to date with their
    /// data, the filter and the order. Each list is built and sorted again
    /// only when one of these changed, and keeps its selected item.
    pub fn refresh_lists(&mut self) {
        self.set_ps_list();
        let filter = std::mem::take(&mut self.search.1.input);
        self.secrets.apply_filter(&filter);
        self.search.1.input = filter;
    }

    /// `s`: changes the order of the list of the service on screen. The
    /// bottom border of the list says which order is on.
    pub fn toggle_sort(&mut self) {
        match self.service {
            Service::ParameterStore => {
                self.parameter_stores.sort = self.parameter_stores.sort.next();
            }
            Service::SecretsManager => self.secrets.sort = self.secrets.sort.next(),
        }
        self.rebuild_list();
    }

    /// Esc in a list: takes the filter off. Returns false when no filter
    /// was on.
    pub fn clear_filter(&mut self) -> bool {
        if self.search.1.input.is_empty() {
            return false;
        }
        self.search.1 = UserInput::new();
        self.rebuild_list();
        // The marks of the matches are gone with the filter.
        self.value_match = 0;
        true
    }

    /// Scrolls the details panel by `delta` rows, stopping at both ends.
    /// The lower end is the last screen of rows, as for a page down: a
    /// value that fits on screen does not move at all.
    pub fn scroll_details(&mut self, delta: isize) {
        self.scroll_details_to(self.vertical_scroll.saturating_add_signed(delta));
    }

    /// Moves the list cursor of the service on screen down one item.
    pub fn list_next(&mut self) {
        self.reset_details_scroll();
        match self.service {
            Service::ParameterStore => self.parameter_stores.next(),
            Service::SecretsManager => self.secrets.next(),
        }
    }

    /// Moves the list cursor of the service on screen up one item.
    pub fn list_previous(&mut self) {
        self.reset_details_scroll();
        match self.service {
            Service::ParameterStore => self.parameter_stores.previous(),
            Service::SecretsManager => self.secrets.previous(),
        }
    }

    /// Puts the list cursor on item `index` of the service on screen.
    pub fn list_select(&mut self, index: usize) {
        let len = match self.service {
            Service::ParameterStore => self.parameter_stores.display_items.len(),
            Service::SecretsManager => self.secrets.display_items.len(),
        };
        if index >= len {
            return;
        }
        self.reset_details_scroll();
        match self.service {
            Service::ParameterStore => self.parameter_stores.state.select(Some(index)),
            Service::SecretsManager => self.secrets.state.select(Some(index)),
        }
    }

    /// The whole value of the selected parameter or secret, as stored.
    /// For a secret, the reason it can't be copied when it is still hidden.
    pub fn selected_value_text(&self) -> Result<String, String> {
        match self.service {
            Service::ParameterStore => {
                let name = self
                    .selected_ps_name()
                    .ok_or_else(|| String::from("Select a parameter first."))?;
                let value = self
                    .parameter_stores
                    .ps_values
                    .iter()
                    .find(|param| param.name.as_deref() == Some(name))
                    .and_then(|param| param.value.clone());
                match (value, self.parameter_stores.unread.get(name)) {
                    (Some(value), _) => Ok(value),
                    // Not an empty value: there is nothing to copy. `r`
                    // does nothing inside the copy view, so from there the
                    // way goes through the list.
                    (None, Some(reason)) if self.copy_view => Err(format!(
                        "The value could not be read. Press Esc, then r to try again. {reason}"
                    )),
                    (None, Some(reason)) => Err(format!(
                        "The value could not be read. Press r to try again. {reason}"
                    )),
                    (None, None) => Ok(String::new()),
                }
            }
            Service::SecretsManager => {
                if self.secrets.selected_name().is_none() {
                    return Err(String::from("Select a secret first."));
                }
                match self.secrets.selected_value() {
                    Some(value) if value.is_binary => {
                        Err(String::from("Binary secrets can't be copied here."))
                    }
                    Some(value) => Ok(value.text.clone()),
                    // `v` does nothing inside the copy view, so from there
                    // the way goes through the list.
                    None if self.copy_view => Err(String::from(
                        "The secret value is hidden. Press Esc, then v to show it and z to open this view again.",
                    )),
                    None => Err(String::from(
                        "The secret value is hidden. Press v to show it, then y to copy it.",
                    )),
                }
            }
        }
    }

    /// Copies the selected value to the clipboard and says how it went.
    pub fn copy_selected_value(&mut self) {
        let text = match self.selected_value_text() {
            Ok(text) => text,
            Err(reason) => {
                self.set_error(reason);
                return;
            }
        };
        let size = lines_text(text.lines().count());

        match clipboard::copy(&text) {
            Ok(clipboard::Method::Program(_)) => {
                self.set_info(format!("Copied {size} to the clipboard."))
            }
            Ok(clipboard::Method::Terminal) => self.set_info(format!(
                "Sent {size} to the terminal clipboard. If paste is empty, install wl-clipboard or xclip."
            )),
            Err(err) => self.set_error(format!("Could not copy. {err}")),
        }
    }

    /// The name of the selected parameter or secret.
    pub fn selected_name(&self) -> Option<String> {
        match self.service {
            Service::ParameterStore => self.selected_ps_name().cloned(),
            Service::SecretsManager => self.secrets.selected_name().cloned(),
        }
    }

    /// Copies the value of the version selected in the history view.
    pub fn copy_history_value(&mut self) {
        let Some(entry) = self.history.as_ref().and_then(|history| history.selected()) else {
            return;
        };
        let label = entry.label.clone();
        match entry.value.clone() {
            Err(reason) => self.set_error(format!("{label} can't be read. {reason}")),
            Ok(text) => self.copy_named(&text, &format!("the value of {label}")),
        }
    }

    /// Copies the details of the version selected in the history view and
    /// the changes shown next to it, as text.
    pub fn copy_history_report(&mut self) {
        let Some(history) = self.history.as_ref() else {
            return;
        };
        let Some(label) = history.selected().map(|entry| entry.label.clone()) else {
            return;
        };
        let report = history.report();
        self.copy_named(&report, &format!("the details and changes of {label}"));
    }

    /// Copies `text` and says in a message that `what` was copied.
    pub(crate) fn copy_named(&mut self, text: &str, what: &str) {
        match clipboard::copy(text) {
            Ok(clipboard::Method::Program(_)) => {
                self.set_info(format!("Copied {what} to the clipboard."))
            }
            Ok(clipboard::Method::Terminal) => self.set_info(format!(
                "Sent {what} to the terminal clipboard. If paste is empty, install wl-clipboard or xclip."
            )),
            Err(err) => self.set_error(format!("Could not copy. {err}")),
        }
    }

    /// Opens the box that deletes the selected parameter.
    ///
    /// It opens empty every time. A name left in it from the last time
    /// would let a single Enter confirm the next deletion.
    pub fn open_delete_parameter_box(&mut self) {
        if self.refuse_write() {
            return;
        }
        if self.selected_ps_name().is_none() {
            self.set_error("Select a parameter first.");
            return;
        }
        self.delete_ps = (true, UserInput::new());
        self.input_mode = Editing;
    }

    /// Closes the box that deletes a parameter and forgets what was typed.
    pub fn close_delete_parameter_box(&mut self) {
        self.delete_ps = (false, UserInput::new());
        self.input_mode = Normal;
    }

    /// Opens the duplicate box for the selected parameter or secret.
    pub fn open_duplicate(&mut self) {
        self.open_duplicate_with(vec![]);
    }

    /// Opens the duplicate box. `profiles` are the AWS profiles found on
    /// this computer: the copy can go to one of them with Ctrl-p. The one
    /// of this session is left out, because it is "this account".
    pub fn open_duplicate_with(&mut self, profiles: Vec<String>) {
        if self.refuse_write() {
            return;
        }
        if let Some(problem) = self.selected_secret_problem("duplicated") {
            self.set_error(problem);
            return;
        }
        match self.selected_name() {
            Some(name) => {
                let own = self.session.profile.clone();
                let mut duplicate = duplicate::Duplicate::new(&name);
                duplicate.profiles = profiles
                    .into_iter()
                    .filter(|profile| Some(profile) != own.as_ref())
                    .collect();
                self.duplicate = Some(duplicate);
            }
            None => self.set_error("Select an item to duplicate first."),
        }
    }

    /// Why the selected secret can't be `done` ("duplicated", "compared"),
    /// as far as the list already knows: it is scheduled for deletion, or
    /// its value was read and is binary. The box then does not open, in
    /// place of a refusal after Enter.
    pub fn selected_secret_problem(&self, done: &str) -> Option<String> {
        if self.service != Service::SecretsManager {
            return None;
        }
        let name = self.secrets.selected_name()?;
        if self
            .secrets
            .entry(name)
            .is_some_and(|entry| entry.deleted_date.is_some())
        {
            return Some(format!(
                "`{name}` is scheduled for deletion, so it can't be {done}. Press Ctrl-r to restore it first."
            ));
        }
        self.secrets
            .values
            .get(name)
            .is_some_and(|value| value.is_binary)
            .then(|| format!("`{name}` is a binary secret. It can't be {done} here."))
    }

    /// Is there already a parameter or a secret with this name in the list
    /// of the service on screen?
    pub fn name_exists(&self, name: &str) -> bool {
        match self.service {
            Service::ParameterStore => self.parameter_stores.items.iter().any(|item| item == name),
            Service::SecretsManager => self.secrets.entry(name).is_some(),
        }
    }

    /// Checks a name typed for something new against the list on screen
    /// and against the rules that AWS has for a name. So "This name is
    /// free" is not said of a name that AWS then refuses.
    pub fn check_new_name(&self, name: &str) -> NameCheck {
        let name = name.trim();
        if name.is_empty() || name == "/" {
            NameCheck::Empty
        } else if let Some(problem) = name_rule_problem(self.service, name) {
            NameCheck::Taken(problem)
        } else if self.name_exists(name) {
            NameCheck::Taken(format!("`{name}` already exists. Choose another name."))
        } else {
            NameCheck::Free
        }
    }

    /// Why the name typed in the duplicate box can't be used, or `None`
    /// when it is free. Checked while typing, to colour the name.
    pub fn duplicate_problem(&self) -> Option<String> {
        let duplicate = self.duplicate.as_ref()?;
        if let Some(problem) = duplicate.problem() {
            return Some(problem.to_string());
        }
        let name = duplicate.new_name();
        // What another account has, only that account can say: it is asked
        // when Enter is pressed. A character that AWS never takes is
        // refused at once.
        if duplicate.profile().is_some() {
            return name_character_problem(self.service, &name);
        }
        self.name_exists(&name)
            .then(|| format!("`{name}` already exists. Choose another name."))
    }

    /// Makes the copy that the duplicate box asks for. The box stays open
    /// when the name can't be used or AWS refuses it.
    pub async fn duplicate_selected(&mut self) {
        let Some(duplicate) = self.duplicate.clone() else {
            return;
        };
        if let Some(problem) = self.duplicate_problem() {
            self.set_error(problem);
            return;
        }
        if duplicate.profile().is_some() {
            self.duplicate_to_profile().await;
            return;
        }
        let name = duplicate.new_name();
        let done = match self.service {
            Service::ParameterStore => self.duplicate_parameter(&duplicate.source, &name).await,
            Service::SecretsManager => self.duplicate_secret(&duplicate.source, &name).await,
        };
        if done {
            self.duplicate = None;
        }
    }

    pub fn open_copy_view(&mut self) {
        self.copy_view = true;
        self.copy_scroll = 0;
    }

    pub fn scroll_copy_view(&mut self, delta: isize) {
        self.copy_scroll = self
            .copy_scroll
            .saturating_add_signed(delta)
            .min(self.copy_lines.saturating_sub(1));
    }

    /// Scrolls the help page by `delta` lines, stopping at both ends.
    pub fn scroll_help(&mut self, delta: i16) {
        self.help_scroll = self
            .help_scroll
            .saturating_add_signed(delta)
            .min(self.help_max_scroll);
    }

    pub fn close_help(&mut self) {
        self.show_help = false;
        self.help_scroll = 0;
    }

    /// Is a form, popup or the help open on top of the panels?
    pub fn popup_open(&self) -> bool {
        self.show_help
            || self.copy_view
            || self.copy_menu.is_some()
            || self.review.is_some()
            || self.duplicate.is_some()
            || self.compare.is_some()
            || self.comparison.is_some()
            || self.history.is_some()
            || self.add_ps.0
            || self.add_ps_desc.0
            || self.delete_ps.0
            || self.secrets.form.is_some()
            || self.secrets.delete.open
    }

    pub fn is_loading(&self, service: Service) -> bool {
        self.loading.iter().any(|load| load.service == service)
    }

    /// Reloads a service's list in the background. Does nothing when that
    /// list is already being reloaded.
    pub fn start_load(&mut self, service: Service, announce: bool) {
        if self.is_loading(service) {
            return;
        }

        let slot = Arc::new(Mutex::new(None));
        let result = slot.clone();

        match service {
            Service::ParameterStore => {
                let Some(client) = self.ssm_client() else {
                    self.set_error("The AWS client is not ready.");
                    return;
                };
                tokio::spawn(async move {
                    let loaded = aws::parameter_store::fetch_ps(&client).await;
                    if let Ok(mut slot) = result.lock() {
                        *slot = Some(Loaded::Parameters(loaded));
                    }
                });
            }
            Service::SecretsManager => {
                let Some(client) = self.sm_client.clone() else {
                    self.set_error("The AWS client is not ready.");
                    return;
                };
                tokio::spawn(async move {
                    let loaded = aws::secrets_manager::list_secrets(&client).await;
                    if let Ok(mut slot) = result.lock() {
                        *slot = Some(Loaded::Secrets(loaded));
                    }
                });
            }
        }

        self.loading.push(Loading {
            service,
            started: Instant::now(),
            announce,
            stale: false,
            slot,
        });
    }

    /// Something of `service` was just written, or may have been. A reload
    /// of its list that was running at that time can bring back the data
    /// from before the write, so its answer will not be used.
    pub fn wrote(&mut self, service: Service) {
        for load in &mut self.loading {
            if load.service == service {
                load.stale = true;
            }
        }
    }

    /// Called on every pass of the main loop: takes in finished reloads and
    /// removes a toast that was shown long enough.
    pub fn tick(&mut self) {
        if self.status.as_ref().is_some_and(Status::expired) {
            self.status = None;
        }

        let identity = self
            .identity_check
            .as_ref()
            .and_then(|slot| slot.lock().ok()?.take());
        if let Some(answer) = identity {
            self.identity_check = None;
            self.apply_identity(answer);
        }

        self.compare_tick();

        let mut index = 0;
        while index < self.loading.len() {
            let loaded = self.loading[index]
                .slot
                .lock()
                .ok()
                .and_then(|mut slot| slot.take());
            match loaded {
                Some(loaded) => {
                    let load = self.loading.remove(index);
                    if load.stale {
                        // It overlapped a write: older data must not come
                        // back on screen. The list is asked for again.
                        self.start_load(load.service, load.announce);
                    } else {
                        self.apply_loaded(loaded, load.announce);
                    }
                }
                None => index += 1,
            }
        }
    }

    /// Puts a finished reload on screen, or says why it failed.
    pub fn apply_loaded(&mut self, loaded: Loaded, announce: bool) {
        match loaded {
            Loaded::Parameters(Ok(data)) => {
                let selected = self.selected_ps_name().cloned();
                let count = data.names.len();
                let unread = data.unread.len();
                let first_unread = data.unread.first().cloned();

                self.parameter_stores.ps_values = data.values;
                self.parameter_stores.ps_metadata = data.metadata;
                self.parameter_stores.items = data.names;
                self.parameter_stores.unread = data.unread.into_iter().collect();
                self.ps_loaded = true;
                self.ps_load_error = None;
                self.ask_identity_again();
                self.set_ps_list();

                // Stay on the same parameter when it is still there.
                if let Some(name) = selected {
                    let stores = &mut self.parameter_stores;
                    if let Some(index) = stores.display_items.iter().position(|i| *i == name) {
                        stores.state.select(Some(index));
                    }
                }
                match first_unread {
                    // A value that is missing must not pass for an empty
                    // value, so this is said after every load.
                    // The reason from AWS can be ten rows long. The message
                    // gets its start; the value panel has all of it.
                    Some((name, reason)) => self.set_error(format!(
                        "Could not read {unread} of {count} values. {}",
                        short_reason(&reason, &name)
                    )),
                    None if announce => self.set_info(format!("Reloaded {count} parameters.")),
                    None => {}
                }
            }
            Loaded::Secrets(Ok(entries)) => {
                let selected = self.secrets.selected_name().cloned();
                let count = entries.len();

                let changed = self.secrets.set_entries(entries);
                self.sm_load_error = None;
                self.ask_identity_again();
                self.secrets.apply_filter(&self.search.1.input);
                if let Some(name) = selected {
                    self.secrets.select_by_name(&name);
                }
                // A value that was on screen and is hidden again must not
                // just disappear: the message says why.
                match changed.as_slice() {
                    [] if announce => self.set_info(format!("Reloaded {count} secrets.")),
                    [] => {}
                    [name] => self.set_info(format!(
                        "Reloaded {count} secrets. `{name}` changed in AWS, so its value is hidden again. Press v to read it."
                    )),
                    names => self.set_info(format!(
                        "Reloaded {count} secrets. {} secrets changed in AWS, so their values are hidden again. Press v to read one.",
                        names.len()
                    )),
                }
            }
            // The reason is kept: the list panel shows it until a load
            // goes well, long after the message is gone.
            Loaded::Parameters(Err(err)) => {
                self.set_error(format!("Could not list parameters. {err}"));
                self.ps_load_error = Some(err);
            }
            Loaded::Secrets(Err(err)) => {
                self.set_error(format!("Could not list secrets. {err}"));
                self.sm_load_error = Some(err);
            }
        }
    }

    /// After a load that went well: when AWS did not say before who is
    /// signed in, it is asked again. The login may be good by now.
    fn ask_identity_again(&mut self) {
        if self.session.identity == Identity::Unknown {
            self.start_identity_check();
        }
    }

    /// Fetches the list of the service on screen, if it was not fetched yet.
    pub fn load_current_service(&mut self) {
        let loaded = match self.service {
            Service::ParameterStore => self.ps_loaded,
            Service::SecretsManager => self.secrets.loaded,
        };
        if !loaded {
            self.start_load(self.service, false);
        }
    }

    /// Switches between Parameter Store and Secrets Manager.
    pub fn switch_service(&mut self) {
        self.service = self.service.other();
        self.selected_tab = SelectedTab::List;
        // A filter typed for one service should not hide the other's list.
        self.search.1.submit_message();
        self.reset_details_scroll();
        self.load_current_service();
    }
}
// ANCHOR_END: application_impl

// ANCHOR: application_test
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_name_is_checked_against_the_rules_of_aws_too() {
        let app = App::new(Args::default());
        assert_eq!(app.check_new_name("/qa/shop/new-one_2.x"), NameCheck::Free);
        assert_eq!(
            app.check_new_name("/qa/shop/my new"),
            NameCheck::Taken("A name can't have a space. Use letters, digits and . - _ /".into())
        );
        assert_eq!(
            app.check_new_name("/qa/shop/é"),
            NameCheck::Taken("A name can't have `é`. Use letters, digits and . - _ /".into())
        );
        for name in ["/aws/x", "aws-thing", "/SSM/x", "ssmthing"] {
            assert_eq!(
                app.check_new_name(name),
                NameCheck::Taken("A name can't start with aws or ssm.".into()),
                "{name}"
            );
        }
        // Not the start: fine.
        assert_eq!(app.check_new_name("/qa/aws/x"), NameCheck::Free);
        // Spaces around the name are not part of it.
        assert_eq!(app.check_new_name("  /qa/x  "), NameCheck::Free);

        // A secret takes other characters, and may start with aws.
        let app = App::new(Args {
            service: Service::SecretsManager,
            ..Args::default()
        });
        assert_eq!(app.check_new_name("qa/shop+db=1@x.y_z-"), NameCheck::Free);
        assert_eq!(app.check_new_name("aws/shop"), NameCheck::Free);
        assert_eq!(
            app.check_new_name("qa/shop db"),
            NameCheck::Taken(
                "A name can't have a space. Use letters, digits and / _ + = . @ -".into()
            )
        );
        assert_eq!(
            app.check_new_name("qa/shop:db"),
            NameCheck::Taken("A name can't have `:`. Use letters, digits and / _ + = . @ -".into())
        );
    }
    /// Parameter Store with the parameters /p/00 to /p/49. The higher the
    /// number, the later the last change; /p/07 has no date.
    fn fifty_parameters() -> App {
        use aws::parameter_store::ParameterStoreMetadata;
        use aws_sdk_ssm::{primitives::DateTime, types::ParameterMetadata};

        let mut app = App::new(Args::default());
        let names: Vec<String> = (0..50).map(|i| format!("/p/{i:02}")).collect();
        app.parameter_stores.ps_metadata = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                ParameterMetadata::builder()
                    .name(name)
                    .set_last_modified_date((i != 7).then(|| DateTime::from_secs(i as i64 * 60)))
                    .build()
            })
            .collect();
        app.parameter_stores.ps_values = names
            .iter()
            .enumerate()
            .map(|(i, name)| ParameterStoreMetadata {
                name: Some(name.clone()),
                arn: None,
                value: Some(format!("NUMBER={i}\nSHARED=yes")),
                last_modified_date: None,
                version: 1,
                store_type: None,
            })
            .collect();
        app.parameter_stores.items = names;
        app.set_ps_list();
        // A list panel with ten rows inside its border.
        app.areas.list = Rect::new(0, 9, 30, 12);
        app.areas.details = Rect::new(30, 9, 70, 12);
        app
    }

    fn selected(app: &App) -> String {
        app.selected_name().unwrap_or_default()
    }

    #[test]
    fn the_list_jumps_to_its_ends_and_moves_by_one_screen_of_rows() {
        let mut app = fifty_parameters();
        // With nothing selected a page down starts at the first item.
        app.list_page(1);
        assert_eq!(selected(&app), "/p/00");
        app.list_page(1);
        assert_eq!(selected(&app), "/p/10");
        app.list_page(2);
        assert_eq!(selected(&app), "/p/30");
        app.list_page(-1);
        assert_eq!(selected(&app), "/p/20");
        // It stops at the ends and does not go around.
        app.list_page(9);
        assert_eq!(selected(&app), "/p/49");
        app.list_page(1);
        assert_eq!(selected(&app), "/p/49");
        app.list_page(-9);
        assert_eq!(selected(&app), "/p/00");

        app.list_last();
        assert_eq!(selected(&app), "/p/49");
        app.list_first();
        assert_eq!(selected(&app), "/p/00");

        // Another item: the value panel starts at its top again.
        app.vertical_scroll = 5;
        app.list_last();
        assert_eq!(app.vertical_scroll, 0);

        // An empty list has nowhere to go.
        let mut empty = App::new(Args::default());
        empty.list_first();
        empty.list_last();
        empty.list_page(1);
        assert_eq!(empty.list_selected(), None);
    }

    #[test]
    fn the_value_panel_jumps_to_its_ends_and_moves_by_one_screen_of_rows() {
        let mut app = fifty_parameters();
        app.details_lines = 100;
        // Twelve rows high: nine rows of text at once.
        assert_eq!(app.details_page(), 9);
        app.page_details(1);
        assert_eq!(app.vertical_scroll, 9);
        app.page_details(-2);
        assert_eq!(app.vertical_scroll, 0);
        // A page down stops at the last screen of rows.
        app.page_details(50);
        assert_eq!(app.vertical_scroll, 91);
        app.page_details(-50);
        assert_eq!(app.vertical_scroll, 0);
        // The end is the last screen of rows, not the last row alone.
        app.scroll_details_to(usize::MAX);
        assert_eq!(app.vertical_scroll, 91);
        assert_eq!(app.scroll, 91);
        app.scroll_details_to(0);
        assert_eq!(app.vertical_scroll, 0);
        // A value that fits has nothing to scroll.
        app.details_lines = 4;
        app.scroll_details_to(usize::MAX);
        assert_eq!(app.vertical_scroll, 0);
    }

    #[test]
    fn s_sorts_by_last_change_and_back_and_stays_on_the_same_parameter() {
        let mut app = fifty_parameters();
        app.list_select(3);
        app.toggle_sort();
        assert_eq!(app.parameter_stores.sort, find::Sort::Newest);
        assert_eq!(selected(&app), "/p/03");
        let shown = &app.parameter_stores.display_items;
        assert_eq!(shown[..3], ["/p/49", "/p/48", "/p/47"]);
        // The parameter without a date is last.
        assert_eq!(shown[49], "/p/07");
        assert!(app.status.is_none());

        // The order is kept through a filter...
        app.search.1 = UserInput::with_text("/p/1");
        app.rebuild_list();
        assert_eq!(
            app.parameter_stores.display_items[..3],
            ["/p/19", "/p/18", "/p/17"]
        );
        assert_eq!(app.parameter_stores.display_items.len(), 10);
        // ...and through a reload.
        app.list_select(1);
        let data = PsData {
            names: app.parameter_stores.items.clone(),
            metadata: app.parameter_stores.ps_metadata.clone(),
            values: app.parameter_stores.ps_values.clone(),
            unread: vec![],
        };
        app.apply_loaded(Loaded::Parameters(Ok(data)), false);
        assert_eq!(
            app.parameter_stores.display_items[..3],
            ["/p/19", "/p/18", "/p/17"]
        );
        assert_eq!(selected(&app), "/p/18");

        app.toggle_sort();
        assert_eq!(app.parameter_stores.sort, find::Sort::Name);
        assert_eq!(
            app.parameter_stores.display_items[..3],
            ["/p/10", "/p/11", "/p/12"]
        );
        assert_eq!(selected(&app), "/p/18");
    }

    #[test]
    fn a_newer_date_of_the_value_counts_right_after_a_save() {
        use aws_sdk_ssm::primitives::DateTime;

        let mut app = fifty_parameters();
        // The value is of now; the listing still has the old date.
        app.parameter_stores.ps_values[30].last_modified_date = Some(DateTime::from_secs(99_999));
        app.toggle_sort();
        assert_eq!(app.parameter_stores.display_items[0], "/p/30");
    }

    #[test]
    fn a_parameter_that_moves_in_the_order_stays_selected() {
        use crate::app::aws::parameter_store::ParameterStoreMetadata;
        use aws_sdk_ssm::primitives::DateTime;

        let mut app = fifty_parameters();
        app.toggle_sort();
        app.list_select(10);
        let name = selected(&app);
        assert_ne!(app.parameter_stores.display_items[0], name);

        // A save keeps the new value, with the date of now: the parameter
        // goes to the top, and the cursor goes with it.
        let mut saved: ParameterStoreMetadata = app
            .parameter_stores
            .ps_values
            .iter()
            .find(|value| value.name.as_deref() == Some(&name))
            .unwrap()
            .clone();
        saved.last_modified_date = Some(DateTime::from_secs(99_999));
        app.keep_value(saved.clone());
        app.refresh_lists();
        assert_eq!(app.parameter_stores.display_items[0], name);
        assert_eq!(app.list_selected(), Some(0));
        assert_eq!(selected(&app), name);

        // The value of a colleague is shown without a date: the parameter
        // goes to the end, and the cursor goes with it.
        saved.last_modified_date = None;
        app.keep_value(saved);
        for metadata in &mut app.parameter_stores.ps_metadata {
            if metadata.name.as_deref() == Some(&name) {
                metadata.last_modified_date = None;
            }
        }
        app.refresh_lists();
        assert_eq!(app.parameter_stores.display_items.last(), Some(&name));
        assert_eq!(selected(&app), name);

        // With a filter on as well.
        app.search.1 = UserInput::with_text("/p/1");
        app.refresh_lists();
        app.list_select(4);
        let name = selected(&app);
        let place = app
            .parameter_stores
            .ps_values
            .iter()
            .position(|value| value.name.as_deref() == Some(&name))
            .unwrap();
        app.parameter_stores.ps_values[place].last_modified_date =
            Some(DateTime::from_secs(199_999));
        app.set_ps_list();
        assert_eq!(app.parameter_stores.display_items[0], name);
        assert_eq!(selected(&app), name);
    }

    #[test]
    fn a_secret_that_moves_in_the_order_stays_selected() {
        use aws_sdk_secretsmanager::primitives::DateTime;

        let mut app = three_secrets();
        app.toggle_sort();
        assert_eq!(
            app.secrets.display_items,
            ["dev/b", "qa/d", "dev/a", "dev/c"]
        );
        app.list_select(2);
        assert_eq!(selected(&app), "dev/a");

        // A colleague saved it, and `e` read it again.
        app.secrets.upsert_entry(SecretEntry {
            name: "dev/a".into(),
            last_changed_date: Some(DateTime::from_secs(900)),
            ..SecretEntry::default()
        });
        app.refresh_lists();
        assert_eq!(
            app.secrets.display_items,
            ["dev/a", "dev/b", "qa/d", "dev/c"]
        );
        assert_eq!(selected(&app), "dev/a");

        // Another secret that moves above it does not take the cursor.
        app.secrets.upsert_entry(SecretEntry {
            name: "dev/c".into(),
            last_changed_date: Some(DateTime::from_secs(950)),
            ..SecretEntry::default()
        });
        app.refresh_lists();
        assert_eq!(app.secrets.display_items[..2], ["dev/c", "dev/a"]);
        assert_eq!(selected(&app), "dev/a");
    }

    #[test]
    fn a_pass_of_the_main_loop_sorts_only_when_something_changed() {
        use aws_sdk_ssm::primitives::DateTime;
        use secrets::SecretValue;

        let mut app = fifty_parameters();
        app.toggle_sort();
        app.refresh_lists();
        let built = app.parameter_stores.built;
        assert!(built.is_some());
        // A list that is left alone shows it: this order is not the one a
        // sort would give.
        app.parameter_stores.display_items.swap(0, 1);
        let swapped = app.parameter_stores.display_items.clone();
        app.refresh_lists();
        app.refresh_lists();
        assert_eq!(app.parameter_stores.display_items, swapped);
        assert_eq!(app.parameter_stores.built, built);

        // Each thing the list is built from builds it again: a date...
        app.parameter_stores.ps_values[30].last_modified_date = Some(DateTime::from_secs(99_999));
        app.refresh_lists();
        assert_eq!(app.parameter_stores.display_items[0], "/p/30");
        // ...the filter...
        app.search.1 = UserInput::with_text("/p/4");
        app.refresh_lists();
        assert_eq!(app.parameter_stores.display_items.len(), 10);
        // ...a value that the filter looks at...
        app.parameter_stores.ps_values[30].value = Some("x=/p/4".into());
        app.refresh_lists();
        assert_eq!(app.parameter_stores.display_items.len(), 11);
        // ...the order...
        app.parameter_stores.sort = find::Sort::Name;
        app.refresh_lists();
        assert_eq!(app.parameter_stores.display_items[..2], ["/p/30", "/p/40"]);
        // ...and the names.
        app.parameter_stores.items.retain(|name| name != "/p/40");
        app.refresh_lists();
        assert_eq!(app.parameter_stores.display_items[..2], ["/p/30", "/p/41"]);

        let mut app = three_secrets();
        app.toggle_sort();
        app.refresh_lists();
        app.secrets.display_items.swap(0, 1);
        let swapped = app.secrets.display_items.clone();
        app.refresh_lists();
        assert_eq!(app.secrets.display_items, swapped);
        app.secrets.values.insert(
            "dev/c".into(),
            SecretValue {
                text: "token".into(),
                ..SecretValue::default()
            },
        );
        // Without a filter a value changes nothing in the list.
        app.refresh_lists();
        assert_eq!(app.secrets.display_items, swapped);
        app.search.1 = UserInput::with_text("TOKEN");
        app.refresh_lists();
        assert_eq!(app.secrets.display_items, ["dev/c"]);
        app.secrets.values.get_mut("dev/c").unwrap().text = "other".into();
        app.refresh_lists();
        assert!(app.secrets.display_items.is_empty());
        app.search.1 = UserInput::with_text("");
        app.secrets.sort = find::Sort::Name;
        app.refresh_lists();
        assert_eq!(
            app.secrets.display_items,
            ["dev/a", "dev/b", "dev/c", "qa/d"]
        );
    }

    /// Secrets Manager with three secrets; `b` changed last, `c` has no date.
    fn three_secrets() -> App {
        use aws_sdk_secretsmanager::primitives::DateTime;

        let mut app = App::new(Args {
            service: Service::SecretsManager,
            ..Args::default()
        });
        let entry = |name: &str, changed: Option<i64>| SecretEntry {
            name: name.to_string(),
            last_changed_date: changed.map(DateTime::from_secs),
            ..SecretEntry::default()
        };
        app.secrets.set_entries(vec![
            entry("dev/a", Some(100)),
            entry("dev/b", Some(300)),
            entry("dev/c", None),
            entry("qa/d", Some(200)),
        ]);
        app.secrets.apply_filter("");
        app.list_select(0);
        app
    }

    #[test]
    fn s_sorts_the_secrets_too_and_the_order_is_kept() {
        let mut app = three_secrets();
        app.toggle_sort();
        assert_eq!(
            app.secrets.display_items,
            ["dev/b", "qa/d", "dev/a", "dev/c"]
        );
        assert_eq!(selected(&app), "dev/a");
        // The other list keeps its own order.
        assert_eq!(app.parameter_stores.sort, find::Sort::Name);

        // Through a filter and a reload.
        app.search.1 = UserInput::with_text("dev");
        app.rebuild_list();
        assert_eq!(app.secrets.display_items, ["dev/b", "dev/a", "dev/c"]);
        let entries = app.secrets.entries.clone();
        app.apply_loaded(Loaded::Secrets(Ok(entries)), false);
        assert_eq!(app.secrets.display_items, ["dev/b", "dev/a", "dev/c"]);
        assert_eq!(selected(&app), "dev/a");

        app.toggle_sort();
        assert_eq!(app.secrets.display_items, ["dev/a", "dev/b", "dev/c"]);
    }

    #[test]
    fn esc_takes_the_filter_off_and_stays_on_the_same_item() {
        let mut app = fifty_parameters();
        assert!(!app.clear_filter());

        app.search.1 = UserInput::with_text("/p/4");
        app.rebuild_list();
        app.list_select(5);
        assert_eq!(selected(&app), "/p/45");
        app.vertical_scroll = 1;
        assert!(app.clear_filter());
        assert_eq!(app.search.1.input, "");
        assert_eq!(app.parameter_stores.display_items.len(), 50);
        assert_eq!(app.parameter_stores.list_title, "All");
        assert_eq!(selected(&app), "/p/45");
        // The same value is on screen: it is not scrolled away.
        assert_eq!(app.vertical_scroll, 1);
        assert!(!app.clear_filter());

        let mut app = three_secrets();
        app.search.1 = UserInput::with_text("qa");
        app.rebuild_list();
        app.list_select(0);
        assert!(app.clear_filter());
        assert_eq!(app.secrets.display_items.len(), 4);
        assert_eq!(selected(&app), "qa/d");
    }

    #[test]
    fn a_filter_that_drops_the_selected_item_starts_the_value_panel_again() {
        let mut app = fifty_parameters();
        app.list_select(49);
        app.vertical_scroll = 3;
        app.value_match = 2;
        app.search.1 = UserInput::with_text("/p/0");
        app.rebuild_list();
        // The cursor is kept inside the shorter list, on another item.
        assert_eq!(selected(&app), "/p/09");
        assert_eq!((app.vertical_scroll, app.value_match), (0, 0));
        assert!(app.value_match_jump);
    }

    #[test]
    fn n_and_capital_n_go_around_the_matches_and_say_when_there_is_none() {
        let mut app = fifty_parameters();
        app.list_select(0);

        // Without a filter there is nothing to jump between.
        app.next_match(true);
        assert_eq!(
            app.status.take().unwrap().text,
            "n and N jump between the places where the filter text is found in the value. Press / and type a filter first."
        );

        app.search.1 = UserInput::with_text("  shared ");
        assert_eq!(app.filter_text(), "shared");
        app.value_matches = 0;
        app.next_match(true);
        assert_eq!(
            app.status.take().unwrap().text,
            "`shared` is not in this value."
        );

        app.value_matches = 3;
        app.value_match_jump = false;
        app.next_match(true);
        assert_eq!((app.value_match, app.value_match_jump), (1, true));
        app.next_match(true);
        app.next_match(true);
        assert_eq!(app.value_match, 0);
        app.next_match(false);
        assert_eq!(app.value_match, 2);
        app.next_match(false);
        assert_eq!(app.value_match, 1);
        assert!(app.status.is_none());
    }

    #[test]
    fn n_on_a_hidden_secret_says_to_show_it_first() {
        let mut app = three_secrets();
        app.search.1 = UserInput::with_text("dev");
        app.next_match(true);
        assert_eq!(
            app.status.take().unwrap().text,
            "The secret value is hidden, so nothing is looked for in it. Press v to show it, then n to find `dev`."
        );
    }

    #[test]
    fn toggle_search() {
        let mut app = App::new(Args::default());
        app.toggle_search();
        assert!(app.search.0);
    }

    #[test]
    fn increment_scrol() {
        let mut app = App::new(Args::default());
        app.increment_scrol();
        assert_eq!(app.scroll, 1);
    }

    #[test]
    fn decrement_scrol() {
        let mut app = App::new(Args::default());
        app.decrement_scrol();
        assert_eq!(app.scroll, 0);
    }
    #[test]
    fn clear_scrol() {
        let mut app = App::new(Args::default());
        app.clear_scrol();
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn starts_on_parameter_store() {
        let app = App::new(Args::default());
        assert_eq!(app.service, Service::ParameterStore);
        assert_eq!(app.service.other(), Service::SecretsManager);
        assert_eq!(app.service.other().other(), Service::ParameterStore);
    }

    #[test]
    fn service_flag_picks_the_first_screen() {
        let args = Args::parse_from(["ssm-tui", "--service", "sm"]);
        assert_eq!(App::new(args).service, Service::SecretsManager);
        let args = Args::parse_from(["ssm-tui", "-s", "secrets-manager"]);
        assert_eq!(args.service, Service::SecretsManager);
        let args = Args::parse_from(["ssm-tui"]);
        assert_eq!(args.service, Service::ParameterStore);
    }

    #[test]
    fn status_messages() {
        let mut app = App::new(Args::default());
        app.set_error("boom");
        let status = app.status.clone().unwrap();
        assert_eq!((status.text.as_str(), status.is_error), ("boom", true));
        app.set_info("ok");
        assert!(!app.status.unwrap().is_error);
    }

    #[test]
    fn toasts_expire_and_errors_stay_longer() {
        let mut app = App::new(Args::default());
        app.set_info("saved");
        app.tick();
        assert!(app.status.is_some());

        let five_seconds_ago = Instant::now() - Duration::from_secs(5);
        app.status.as_mut().unwrap().created = five_seconds_ago;
        app.tick();
        assert!(app.status.is_none());

        app.set_error("failed");
        app.status.as_mut().unwrap().created = five_seconds_ago;
        app.tick();
        assert!(app.status.is_some());
    }

    #[test]
    fn details_scroll_stops_at_both_ends() {
        let mut app = App::new(Args::default());
        app.details_lines = 10;
        app.scroll_details(-3);
        assert_eq!(app.vertical_scroll, 0);
        app.scroll_details(3);
        assert_eq!(app.vertical_scroll, 3);
        app.scroll_details(100);
        assert_eq!(app.vertical_scroll, 9);
    }

    #[test]
    fn a_value_that_fits_in_its_panel_does_not_scroll() {
        let mut app = App::new(Args::default());
        // Twenty-six rows high: twenty-three rows of text at once.
        app.areas.details = ratatui::layout::Rect::new(30, 9, 70, 26);
        app.details_lines = 18;
        app.scroll_details(1);
        app.scroll_details(3);
        assert_eq!(app.vertical_scroll, 0);
        assert_eq!(app.scroll, 0);

        // A longer one stops when its last row is on screen.
        app.details_lines = 30;
        app.scroll_details(3);
        assert_eq!(app.vertical_scroll, 3);
        app.scroll_details(100);
        assert_eq!(app.vertical_scroll, 7);
        app.scroll_details(-100);
        assert_eq!(app.vertical_scroll, 0);
    }

    #[test]
    fn a_finished_reload_keeps_the_cursor_on_the_same_secret() {
        let mut app = App::new(Args::default());
        let entry = |name: &str| SecretEntry {
            name: name.to_string(),
            ..SecretEntry::default()
        };
        app.apply_loaded(Loaded::Secrets(Ok(vec![entry("b"), entry("c")])), false);
        app.secrets.select_by_name("c");
        assert!(app.status.is_none());

        app.apply_loaded(
            Loaded::Secrets(Ok(vec![entry("a"), entry("b"), entry("c")])),
            true,
        );
        assert_eq!(app.secrets.selected_name().unwrap(), "c");
        assert_eq!(app.status.unwrap().text, "Reloaded 3 secrets.");
    }

    #[test]
    fn a_failed_reload_becomes_an_error_toast_and_keeps_the_list() {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/a".into()];
        app.apply_loaded(Loaded::Parameters(Err("AccessDenied".into())), true);
        let status = app.status.clone().unwrap();
        assert!(status.is_error);
        assert_eq!(status.text, "Could not list parameters. AccessDenied");
        assert_eq!(app.parameter_stores.items, vec!["/a"]);
        assert!(!app.ps_loaded);
    }

    #[test]
    fn a_load_error_stands_until_a_load_goes_well() {
        let mut app = App::new(Args::default());
        assert_eq!(app.load_error(Service::ParameterStore), None);

        app.apply_loaded(Loaded::Parameters(Err("no network".into())), false);
        app.apply_loaded(Loaded::Secrets(Err("no login".into())), false);
        assert_eq!(app.load_error(Service::ParameterStore), Some("no network"));
        assert_eq!(app.load_error(Service::SecretsManager), Some("no login"));

        // It does not go away with the message.
        app.status = None;
        app.tick();
        assert_eq!(app.load_error(Service::ParameterStore), Some("no network"));

        // A good load of one service clears that service only.
        app.apply_loaded(Loaded::Parameters(Ok(PsData::default())), false);
        assert_eq!(app.load_error(Service::ParameterStore), None);
        assert_eq!(app.load_error(Service::SecretsManager), Some("no login"));
        app.apply_loaded(Loaded::Secrets(Ok(vec![])), false);
        assert_eq!(app.load_error(Service::SecretsManager), None);
    }

    #[test]
    fn the_options_prod_and_read_only_set_up_the_session() {
        let app = App::new(Args::parse_from(["ssm-tui"]));
        assert!(!app.session.prod && !app.session.read_only);
        assert!(!app.session.is_production());
        assert_eq!(app.session.identity, Identity::Checking);

        let app = App::new(Args::parse_from(["ssm-tui", "--prod", "--read-only"]));
        assert!(app.session.prod && app.session.read_only);
        assert!(app.session.is_production());
        assert!(app.is_production("/dev/shop/env"));

        // Without the option, the name or the profile decides.
        let mut app = App::new(Args::default());
        assert!(app.is_production("/prod/shop/env"));
        assert!(!app.is_production("/dev/shop/env"));
        app.session.profile = Some("shop-prod".into());
        assert!(app.is_production("/dev/shop/env"));
    }

    #[test]
    fn who_is_signed_in_is_what_aws_said_and_never_a_guess() {
        let arn = "arn:aws:sts::123456789012:assumed-role/DemoAdmin/demo.user";
        let mut app = App::new(Args::default());
        app.session.profile = Some("shop-prod".into());

        app.apply_identity(Err("no answer".into()));
        assert_eq!(app.session.identity, Identity::Unknown);
        let status = app.status.clone().unwrap();
        assert!(status.is_error);
        assert_eq!(status.text, "Could not check who is signed in. no answer");

        // The reason is said once, not each time the question fails.
        app.status = None;
        app.apply_identity(Err("no answer".into()));
        assert_eq!(app.session.identity, Identity::Unknown);
        assert!(app.status.is_none());

        app.apply_identity(Ok(("123456789012".into(), arn.into())));
        assert_eq!(
            app.session.identity,
            Identity::Known {
                account: "123456789012".into(),
                arn: arn.into()
            }
        );
        assert!(app.status.is_none());

        // After a good answer a new failure is news again.
        app.apply_identity(Err("expired".into()));
        assert!(app.status.is_some());
    }

    #[test]
    fn a_list_that_could_not_be_loaded_already_says_what_is_wrong() {
        let mut app = App::new(Args::default());
        app.apply_loaded(Loaded::Parameters(Err("expired".into())), false);
        app.status = None;

        app.apply_identity(Err("expired".into()));
        assert_eq!(app.session.identity, Identity::Unknown);
        assert!(app.status.is_none());
    }

    #[test]
    fn without_a_client_nobody_is_asked_who_is_signed_in() {
        // Also the way of every test: no question goes out.
        let mut app = App::new(Args::default());
        app.start_identity_check();
        assert!(!app.identity_pending());

        // A good load asks again only when the answer is missing.
        app.session.identity = Identity::Unknown;
        app.apply_loaded(Loaded::Parameters(Ok(PsData::default())), false);
        assert_eq!(app.session.identity, Identity::Unknown);
    }

    #[tokio::test]
    async fn after_a_good_load_aws_is_asked_again_who_is_signed_in() {
        use aws_config::{BehaviorVersion, Region, SdkConfig};

        // An address on which nothing listens, and no credentials: the
        // question fails at once, without the network.
        let config = SdkConfig::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .endpoint_url("http://127.0.0.1:9")
            .build();
        let mut app = App::new(Args::default());
        app.sts_client = Some(aws::session::Clients::new(&config, false).sts);

        // While the answer is known, a reload does not ask.
        app.session.identity = Identity::Known {
            account: "1".into(),
            arn: "a".into(),
        };
        app.apply_loaded(Loaded::Parameters(Ok(PsData::default())), false);
        assert!(!app.identity_pending());

        app.session.identity = Identity::Unknown;
        app.apply_loaded(Loaded::Secrets(Ok(vec![])), false);
        assert!(app.identity_pending());
        assert_eq!(app.session.identity, Identity::Checking);

        // The answer is taken in by the main loop.
        for _ in 0..200 {
            app.tick();
            if !app.identity_pending() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(app.session.identity, Identity::Unknown);
        assert!(app
            .status
            .unwrap()
            .text
            .starts_with("Could not check who is signed in. "));
    }

    /// An app in read-only mode with one parameter and one secret, both
    /// selected. The secret is scheduled for deletion, so that it could be
    /// restored.
    fn read_only_app(service: Service) -> App {
        let mut app = App::new(Args {
            read_only: true,
            service,
            ..Args::default()
        });
        app.parameter_stores.items = vec!["/qa/app/env".into()];
        app.set_ps_list();
        app.parameter_stores.state.select(Some(0));
        app.secrets.set_entries(vec![SecretEntry {
            name: "qa/app/db".into(),
            deleted_date: Some(aws_sdk_secretsmanager::primitives::DateTime::from_secs(1)),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.secrets.state.select(Some(0));
        app
    }

    /// The message on screen is the one of read-only mode; it is taken
    /// away for the next check.
    fn refused(app: &mut App) -> bool {
        app.status
            .take()
            .is_some_and(|status| status.text == aws::READ_ONLY)
    }

    #[tokio::test]
    async fn in_read_only_mode_every_function_that_writes_a_parameter_refuses() {
        use aws::parameter_store::CurrentParameter;

        let mut app = read_only_app(Service::ParameterStore);
        assert!(app.refuse_write());
        assert!(refused(&mut app));

        let current = CurrentParameter {
            name: "/qa/app/env".into(),
            value: "A=1".into(),
            ps_type: ParameterType::String,
            version: 1,
            tier: None,
            data_type: "text".into(),
            key_id: None,
            description: None,
            allowed_pattern: None,
        };
        app.review_parameter_edit(current.clone(), "A=2".into());
        assert!(refused(&mut app));
        assert!(app.review.is_none());

        // A review that is open all the same writes nothing.
        let fake = save::fake::FakeAws::holding("A=1", 1);
        app.review = Some(save::Review::new(save::fake::edit(
            &fake,
            "/qa/app/env",
            "A=1",
            1,
            "A=2",
        )));
        app.confirm_review().await;
        assert!(refused(&mut app));
        assert!(fake.calls().is_empty());
        app.review = None;

        app.add_ps.1 = UserInput::with_text("/qa/app/new");
        app.add("{}".into()).await;
        assert!(refused(&mut app));

        assert!(!app.duplicate_parameter("/qa/app/env", "/uat/app/env").await);
        assert!(refused(&mut app));

        app.delete_ps.1 = UserInput::with_text("/qa/app/env");
        assert!(!app.delete_ps().await);
        assert!(refused(&mut app));
        assert_eq!(app.parameter_stores.items, vec!["/qa/app/env"]);

        // The boxes do not open either.
        app.open_delete_parameter_box();
        assert!(refused(&mut app));
        app.open_duplicate();
        assert!(refused(&mut app));
        app.duplicate = Some(duplicate::Duplicate::new("/qa/app/env"));
        app.duplicate_selected().await;
        assert!(app.duplicate.is_some());
        app.duplicate = None;
        assert!(!app.popup_open());
    }

    #[tokio::test]
    async fn in_read_only_mode_every_function_that_writes_a_secret_refuses() {
        use secrets::form::SecretForm;

        let mut app = read_only_app(Service::SecretsManager);

        app.open_create_secret_form();
        assert!(refused(&mut app));
        app.open_edit_secret_form().await;
        assert!(refused(&mut app));
        assert!(app.secrets.form.is_none());

        // A form that is open all the same is not saved.
        app.secrets.form = Some(SecretForm::new_edit("qa/app/db", "", "old"));
        assert!(!app.save_secret_form().await);
        assert!(refused(&mut app));
        assert!(app.secrets.form.is_some());
        app.secrets.form = None;

        assert!(!app.duplicate_secret("qa/app/db", "uat/app/db").await);
        assert!(refused(&mut app));

        app.delete_selected_secret().await;
        assert!(refused(&mut app));
        assert!(app.secrets.entry("qa/app/db").is_some());

        app.restore_selected_secret().await;
        assert!(refused(&mut app));
        assert!(app
            .secrets
            .entry("qa/app/db")
            .unwrap()
            .deleted_date
            .is_some());
    }

    #[test]
    fn without_read_only_nothing_is_refused() {
        let mut app = App::new(Args::default());
        assert!(!app.refuse_write());
        assert!(app.status.is_none());
    }

    #[test]
    fn a_finished_reload_fills_the_parameter_list() {
        let mut app = App::new(Args::default());
        let items = vec!["/a".to_string(), "/b".to_string()];
        let data = aws::parameter_store::PsData {
            names: items,
            ..Default::default()
        };
        app.apply_loaded(Loaded::Parameters(Ok(data)), true);
        assert!(app.ps_loaded);
        assert_eq!(app.parameter_stores.display_items, vec!["/a", "/b"]);
        assert_eq!(app.status.unwrap().text, "Reloaded 2 parameters.");
    }

    #[test]
    fn a_reload_says_how_many_values_could_not_be_read_and_why() {
        use aws::parameter_store::ParameterStoreMetadata;

        let data = |unread: &[(&str, &str)]| PsData {
            names: vec!["/a".into(), "/b".into(), "/c".into()],
            values: vec![ParameterStoreMetadata {
                name: Some("/a".into()),
                arn: None,
                value: Some("A=1".into()),
                last_modified_date: None,
                version: 1,
                store_type: None,
            }],
            unread: unread
                .iter()
                .map(|(name, reason)| (name.to_string(), reason.to_string()))
                .collect(),
            ..Default::default()
        };

        // Also at the first load, where a load that went well says nothing.
        let mut app = App::new(Args::default());
        let denied = "AccessDeniedException: not allowed to read /b";
        let throttled = "ThrottlingException: Rate exceeded";
        app.apply_loaded(
            Loaded::Parameters(Ok(data(&[("/b", denied), ("/c", throttled)]))),
            false,
        );
        let status = app.status.clone().unwrap();
        assert!(status.is_error);
        assert_eq!(
            status.text,
            format!("Could not read 2 of 3 values. {denied}")
        );
        // A long reason is cut in the message, so that the box stays small.
        // The whole of it is kept for the value panel.
        let long = format!(
            "AccessDeniedException: {}",
            "no policy allows it ".repeat(20)
        );
        app.apply_loaded(Loaded::Parameters(Ok(data(&[("/b", &long)]))), false);
        assert_eq!(
            app.status.clone().unwrap().text,
            "Could not read 1 of 3 values. AccessDeniedException. Select `/b` to see the whole reason."
        );
        assert_eq!(app.parameter_stores.unread["/b"], long);

        app.apply_loaded(
            Loaded::Parameters(Ok(data(&[("/b", denied), ("/c", throttled)]))),
            false,
        );
        // Each name keeps its own reason, and the list is complete.
        assert_eq!(app.parameter_stores.unread["/b"], denied);
        assert_eq!(app.parameter_stores.unread["/c"], throttled);
        assert_eq!(app.parameter_stores.display_items, ["/a", "/b", "/c"]);

        // A reload that reads every value forgets the reasons.
        app.apply_loaded(Loaded::Parameters(Ok(data(&[]))), true);
        assert!(app.parameter_stores.unread.is_empty());
        assert_eq!(app.status.unwrap().text, "Reloaded 3 parameters.");
    }

    #[test]
    fn a_short_reason_is_left_whole_and_a_long_one_is_cut() {
        assert_eq!(short_reason("Rate exceeded", "/qa/a"), "Rate exceeded");
        let exact = "x".repeat(REASON_LENGTH);
        assert_eq!(short_reason(&exact, "/qa/a"), exact);
        // An error from AWS: its code is kept.
        let denied = format!("AccessDeniedException: User: {exact} is not authorized");
        assert_eq!(
            short_reason(&denied, "/qa/a"),
            "AccessDeniedException. Select `/qa/a` to see the whole reason."
        );
        // Anything else: its start. Cut by letters, not by bytes.
        let long = "é ".repeat(REASON_LENGTH);
        assert_eq!(
            short_reason(&long, "/qa/a"),
            format!(
                "{}… Select `/qa/a` to see the whole reason.",
                "é ".repeat(REASON_LENGTH / 2).trim_end()
            )
        );
    }

    #[test]
    fn a_value_that_could_not_be_read_is_not_copied_as_an_empty_value() {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/a".into()];
        app.parameter_stores
            .unread
            .insert("/a".into(), "AccessDeniedException: not allowed".into());
        app.set_ps_list();
        app.list_select(0);

        assert_eq!(
            app.selected_value_text().unwrap_err(),
            "The value could not be read. Press r to try again. AccessDeniedException: not allowed"
        );

        clipboard::COPIED.with(|copied| copied.borrow_mut().clear());
        app.copy_selected_value();
        assert!(app.status.as_ref().unwrap().is_error);
        clipboard::COPIED.with(|copied| assert!(copied.borrow().is_empty()));

        // `r` does nothing inside the copy view, so the way goes back first.
        app.open_copy_view();
        assert_eq!(
            app.selected_value_text().unwrap_err(),
            "The value could not be read. Press Esc, then r to try again. AccessDeniedException: not allowed"
        );
    }

    #[test]
    fn a_reload_hides_the_value_of_a_secret_that_changed_in_aws() {
        use aws_sdk_secretsmanager::primitives::DateTime;
        use secrets::SecretValue;

        let entry = |name: &str, changed: i64| SecretEntry {
            name: name.to_string(),
            last_changed_date: Some(DateTime::from_secs(changed)),
            ..SecretEntry::default()
        };
        let read = |app: &mut App, names: &[&str]| {
            for name in names {
                let value = SecretValue {
                    text: String::from("as it was"),
                    ..SecretValue::default()
                };
                app.secrets.values.insert(name.to_string(), value);
            }
        };
        let in_memory = |app: &App| {
            let mut names: Vec<String> = app.secrets.values.keys().cloned().collect();
            names.sort();
            names
        };

        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        let all = ["a", "b", "c", "d"];
        app.apply_loaded(
            Loaded::Secrets(Ok(all.map(|name| entry(name, 100)).to_vec())),
            false,
        );
        read(&mut app, &all);

        // Nothing changed: every value stays on screen.
        app.apply_loaded(
            Loaded::Secrets(Ok(all.map(|name| entry(name, 100)).to_vec())),
            true,
        );
        assert_eq!(in_memory(&app), all);
        assert_eq!(app.status.clone().unwrap().text, "Reloaded 4 secrets.");

        // A colleague saved `b` and deleted `d` in the meantime.
        app.apply_loaded(
            Loaded::Secrets(Ok(vec![entry("a", 100), entry("b", 250), entry("c", 100)])),
            true,
        );
        assert_eq!(in_memory(&app), ["a", "c"]);
        assert_eq!(
            app.status.clone().unwrap().text,
            "Reloaded 3 secrets. `b` changed in AWS, so its value is hidden again. Press v to read it."
        );

        // Two at once, and a reload that says nothing when all is well: a
        // value that goes away is always explained.
        app.apply_loaded(
            Loaded::Secrets(Ok(vec![entry("a", 300), entry("b", 250), entry("c", 300)])),
            false,
        );
        assert!(in_memory(&app).is_empty());
        assert_eq!(
            app.status.unwrap().text,
            "Reloaded 3 secrets. 2 secrets changed in AWS, so their values are hidden again. Press v to read one."
        );
    }

    #[test]
    fn list_cursor_follows_the_service_on_screen() {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/a".into(), "/b".into()];
        app.set_ps_list();
        app.list_next();
        app.list_next();
        assert_eq!(app.selected_ps_name().unwrap(), "/b");
        app.list_select(0);
        assert_eq!(app.selected_ps_name().unwrap(), "/a");
        app.list_select(7);
        assert_eq!(app.selected_ps_name().unwrap(), "/a");
        assert!(app.secrets.selected_name().is_none());
    }

    #[test]
    fn help_scroll_stops_at_both_ends_and_resets_on_close() {
        let mut app = App::new(Args::default());
        app.show_help = true;
        app.help_max_scroll = 5;
        app.scroll_help(-1);
        assert_eq!(app.help_scroll, 0);
        app.scroll_help(3);
        app.scroll_help(10);
        assert_eq!(app.help_scroll, 5);
        app.close_help();
        assert_eq!((app.show_help, app.help_scroll), (false, 0));
    }

    #[test]
    fn mouse_is_on_unless_the_flag_turns_it_off() {
        assert!(App::new(Args::parse_from(["ssm-tui"])).mouse_enabled);
        assert!(!App::new(Args::parse_from(["ssm-tui", "--no-mouse"])).mouse_enabled);
    }

    #[test]
    fn the_copied_parameter_value_is_the_whole_stored_text() {
        use aws::parameter_store::ParameterStoreMetadata;

        let mut app = App::new(Args::default());
        assert_eq!(
            app.selected_value_text().unwrap_err(),
            "Select a parameter first."
        );

        app.parameter_stores.items = vec!["/a".into()];
        app.parameter_stores.ps_values = vec![ParameterStoreMetadata {
            name: Some("/a".into()),
            arn: None,
            value: Some("A=1\nB=2".into()),
            last_modified_date: None,
            version: 1,
            store_type: None,
        }];
        app.set_ps_list();
        app.list_select(0);
        assert_eq!(app.selected_value_text().unwrap(), "A=1\nB=2");
    }

    #[test]
    fn a_hidden_or_binary_secret_is_not_copied() {
        use secrets::SecretValue;

        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        assert_eq!(
            app.selected_value_text().unwrap_err(),
            "Select a secret first."
        );

        app.secrets.set_entries(vec![SecretEntry {
            name: "s".into(),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.list_select(0);
        assert!(app.selected_value_text().unwrap_err().contains("hidden"));

        let shown = SecretValue {
            text: r#"{"k":"v"}"#.into(),
            ..SecretValue::default()
        };
        app.secrets.values.insert("s".into(), shown.clone());
        assert_eq!(app.selected_value_text().unwrap(), r#"{"k":"v"}"#);

        app.secrets.values.insert(
            "s".into(),
            SecretValue {
                is_binary: true,
                ..shown
            },
        );
        assert!(app.selected_value_text().unwrap_err().contains("Binary"));
    }

    #[test]
    fn a_hidden_secret_says_how_to_show_it_from_where_the_user_is() {
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.secrets.set_entries(vec![SecretEntry {
            name: "s".into(),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.list_select(0);

        // In the list `v` works right away.
        assert_eq!(
            app.selected_value_text().unwrap_err(),
            "The secret value is hidden. Press v to show it, then y to copy it."
        );

        // In the copy view it does not, so the way goes back to the list.
        let from_copy_view = "The secret value is hidden. Press Esc, then v to show it and z to open this view again.";
        app.open_copy_view();
        assert_eq!(app.selected_value_text().unwrap_err(), from_copy_view);

        // `y` in the copy view says the same and copies nothing.
        clipboard::COPIED.with(|copied| copied.borrow_mut().clear());
        app.copy_selected_value();
        let status = app.status.clone().unwrap();
        assert_eq!(
            (status.text.as_str(), status.is_error),
            (from_copy_view, true)
        );
        clipboard::COPIED.with(|copied| assert!(copied.borrow().is_empty()));
    }

    #[test]
    fn lines_are_counted_in_the_singular_and_the_plural() {
        assert_eq!(lines_text(0), "0 lines");
        assert_eq!(lines_text(1), "1 line");
        assert_eq!(lines_text(2), "2 lines");
        assert_eq!(lines_text(1200), "1200 lines");
    }

    #[test]
    fn the_message_after_copying_counts_the_lines() {
        use aws::parameter_store::ParameterStoreMetadata;

        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/a".into()];
        app.parameter_stores.ps_values = vec![ParameterStoreMetadata {
            name: Some("/a".into()),
            arn: None,
            value: Some("A=1".into()),
            last_modified_date: None,
            version: 1,
            store_type: None,
        }];
        app.set_ps_list();
        app.list_select(0);

        clipboard::COPIED.with(|copied| copied.borrow_mut().clear());
        app.copy_selected_value();
        assert_eq!(
            app.status.as_ref().unwrap().text,
            "Copied 1 line to the clipboard."
        );

        app.parameter_stores.ps_values[0].value = Some("A=1\nB=2".into());
        app.copy_selected_value();
        assert_eq!(
            app.status.as_ref().unwrap().text,
            "Copied 2 lines to the clipboard."
        );
        clipboard::COPIED.with(|copied| assert_eq!(*copied.borrow(), ["A=1", "A=1\nB=2"]));
    }

    #[test]
    fn the_box_that_deletes_a_parameter_opens_empty_every_time() {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/a".into()];
        app.set_ps_list();
        app.list_select(0);

        app.open_delete_parameter_box();
        assert!(app.delete_ps.0);
        assert!(app.popup_open());
        assert!(matches!(app.input_mode, Editing));
        assert!(app.status.is_none());

        // Closing forgets what was typed.
        app.delete_ps.1 = UserInput::with_text("/a");
        app.close_delete_parameter_box();
        assert!(!app.delete_ps.0);
        assert!(!app.popup_open());
        assert!(matches!(app.input_mode, Normal));
        assert_eq!(app.delete_ps.1.input, "");
        assert_eq!(app.delete_ps.1.character_index, 0);

        // A name left in the box would let Enter alone confirm the next
        // deletion, so opening empties it too.
        app.delete_ps.1 = UserInput::with_text("/a");
        app.open_delete_parameter_box();
        assert!(app.delete_ps.0);
        assert_eq!(app.delete_ps.1.input, "");
        assert_eq!(app.delete_ps.1.character_index, 0);
    }

    #[test]
    fn the_box_that_deletes_a_parameter_needs_a_selected_parameter() {
        // An empty list, then a list in which nothing is selected yet.
        let empty = App::new(Args::default());
        let mut unselected = App::new(Args::default());
        unselected.parameter_stores.items = vec!["/a".into()];
        unselected.set_ps_list();

        for mut app in [empty, unselected] {
            assert!(app.selected_ps_name().is_none());
            app.open_delete_parameter_box();

            assert!(!app.delete_ps.0);
            assert!(!app.popup_open());
            assert!(matches!(app.input_mode, Normal));
            let status = app.status.clone().unwrap();
            assert_eq!(
                (status.text.as_str(), status.is_error),
                ("Select a parameter first.", true)
            );
        }
    }

    #[test]
    fn the_help_of_the_options_names_no_profile_or_region_called_none() {
        use clap::CommandFactory;
        let help = Args::command().render_long_help().to_string();
        assert!(help.contains("--profile"), "{help}");
        assert!(help.contains("--region"), "{help}");
        assert!(!help.contains("default: None"), "{help}");
        // Without the options the two are still "not given".
        let args = Args::parse_from(["ssm-tui"]);
        assert_eq!(
            (args.profile.as_str(), args.region.as_str()),
            ("None", "None")
        );
    }

    #[tokio::test]
    async fn d_and_c_are_refused_at_once_on_a_secret_that_can_not_be_read() {
        let secret = |name: &str, deleted: bool| SecretEntry {
            name: name.to_string(),
            deleted_date: deleted
                .then(|| aws_sdk_secretsmanager::primitives::DateTime::from_secs(1)),
            ..SecretEntry::default()
        };
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.secrets.set_entries(vec![
            secret("a/binary", false),
            secret("b/scheduled", true),
            secret("c/plain", false),
        ]);
        app.secrets.apply_filter("");
        app.secrets.values.insert(
            String::from("a/binary"),
            secrets::SecretValue {
                is_binary: true,
                ..secrets::SecretValue::default()
            },
        );
        let message = |app: &mut App| app.status.take().map(|status| status.text);

        app.secrets.select_by_name("a/binary");
        app.open_duplicate();
        assert!(app.duplicate.is_none());
        assert_eq!(
            message(&mut app).as_deref(),
            Some("`a/binary` is a binary secret. It can't be duplicated here.")
        );
        app.open_compare(vec![]);
        assert!(app.compare.is_none());
        assert_eq!(
            message(&mut app).as_deref(),
            Some("`a/binary` is a binary secret. It can't be compared here.")
        );

        app.secrets.select_by_name("b/scheduled");
        app.open_duplicate();
        assert!(app.duplicate.is_none());
        assert_eq!(
            message(&mut app).as_deref(),
            Some("`b/scheduled` is scheduled for deletion, so it can't be duplicated. Press Ctrl-r to restore it first.")
        );
        app.open_compare(vec![]);
        assert!(app.compare.is_none());
        assert_eq!(
            message(&mut app).as_deref(),
            Some("`b/scheduled` is scheduled for deletion, so it can't be compared. Press Ctrl-r to restore it first.")
        );

        // Any other secret opens both boxes.
        app.secrets.select_by_name("c/plain");
        app.open_duplicate();
        assert!(app.duplicate.take().is_some());
        app.open_compare(vec![]);
        assert!(app.compare.is_some());
    }

    #[test]
    fn a_parameter_added_since_the_list_was_read_stands_at_its_place_by_name() {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/dev/shop/env".into(), "/uat/shop/env".into()];
        app.set_ps_list();
        // An add, a duplicate and a copy all put the new name at the end.
        app.parameter_stores.items.push("/dev/t1/plain".into());
        app.set_ps_list();
        assert_eq!(app.parameter_stores.sort, find::Sort::Name);
        assert_eq!(
            app.parameter_stores.display_items,
            ["/dev/shop/env", "/dev/t1/plain", "/uat/shop/env"]
        );
    }

    #[test]
    fn copy_view_scrolls_within_its_lines() {
        let mut app = App::new(Args::default());
        app.open_copy_view();
        assert!(app.popup_open());
        app.copy_lines = 5;
        app.scroll_copy_view(-1);
        assert_eq!(app.copy_scroll, 0);
        app.scroll_copy_view(100);
        assert_eq!(app.copy_scroll, 4);
        app.open_copy_view();
        assert_eq!(app.copy_scroll, 0);
    }

    #[test]
    fn messages_stay_longer_when_they_are_errors_or_long() {
        let status = |text: &str, is_error: bool| Status {
            text: text.to_string(),
            is_error,
            created: Instant::now(),
        };
        assert_eq!(status("Saved.", false).lifetime(), Duration::from_secs(4));
        assert_eq!(status("Denied.", true).lifetime(), Duration::from_secs(8));
        assert_eq!(
            status(&"x".repeat(180), true).lifetime(),
            Duration::from_secs(11)
        );
        assert_eq!(
            status(&"x".repeat(5000), true).lifetime(),
            Duration::from_secs(20)
        );

        let fresh = status("Saved.", false);
        assert!(!fresh.expired());
        assert!(fresh.remaining() > Duration::from_secs(3));
    }

    #[test]
    fn duplicate_opens_for_the_selected_item_only() {
        let mut app = App::new(Args::default());
        app.open_duplicate();
        assert!(app.duplicate.is_none());
        assert!(app.status.as_ref().unwrap().is_error);

        app.parameter_stores.items = vec!["/dev/product/env".into()];
        app.set_ps_list();
        app.list_select(0);
        app.open_duplicate();
        let duplicate = app.duplicate.as_ref().unwrap();
        assert_eq!(duplicate.source, "/dev/product/env");
        assert_eq!(duplicate.new_name(), "/qa/product/env");
        assert!(app.popup_open());
        // The suggested name is free.
        assert_eq!(app.duplicate_problem(), None);

        // Once it exists, it is refused while typing, before AWS is asked.
        app.parameter_stores.items.push("/qa/product/env".into());
        assert_eq!(
            app.duplicate_problem().as_deref(),
            Some("`/qa/product/env` already exists. Choose another name.")
        );
        assert!(app.name_exists("/dev/product/env"));
        assert!(!app.name_exists("/uat/product/env"));

        // The original name is refused with its own reason.
        app.duplicate.as_mut().unwrap().input =
            input::user_input::UserInput::with_text("/dev/product/env");
        assert!(app
            .duplicate_problem()
            .unwrap()
            .contains("same as the original"));
    }

    #[test]
    fn a_new_name_is_checked_against_the_list() {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec!["/qa/my-app".into()];

        assert_eq!(app.check_new_name("/"), NameCheck::Empty);
        assert_eq!(app.check_new_name("  "), NameCheck::Empty);
        assert_eq!(app.check_new_name("/qa/new"), NameCheck::Free);
        assert_eq!(
            app.check_new_name(" /qa/my-app "),
            NameCheck::Taken("`/qa/my-app` already exists. Choose another name.".into())
        );

        assert_eq!(
            NameCheck::Empty.problem("parameter").as_deref(),
            Some("Enter a parameter name.")
        );
        assert_eq!(NameCheck::Free.problem("parameter"), None);

        // Each service has its own names.
        app.service = Service::SecretsManager;
        assert_eq!(app.check_new_name("/qa/my-app"), NameCheck::Free);
    }

    #[test]
    fn popups_are_detected() {
        let mut app = App::new(Args::default());
        assert!(!app.popup_open());
        app.show_help = true;
        assert!(app.popup_open());

        let mut app = App::new(Args::default());
        app.history = Some(history::History::new(Service::ParameterStore, "/a", vec![]));
        assert!(app.popup_open());
    }

    #[test]
    fn reset_details_scroll() {
        let mut app = App::new(Args::default());
        app.scroll = 4;
        app.vertical_scroll = 4;
        app.reset_details_scroll();
        assert_eq!((app.scroll, app.vertical_scroll), (0, 0));
    }

    #[test]
    fn get_selected_value() {
        let mut app = App::new(Args::default());
        let value = app.get_selected_value();
        assert_eq!(value, "".to_string());
    }

    // #[test]
    // fn get_selected_ps_data() {
    //     let mut app = App::new(Args::parse());
    //     let ps_data = app.get_selected_ps_data();

    //     let none_ps_data = SelectedPsMetadata::None;

    //     assert_eq!(ps_data, none_ps_data);
    // }
}
// ANCHOR_END: application_test
