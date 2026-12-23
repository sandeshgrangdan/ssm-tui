use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use aws::parameter_store::{PsData, SsmClient};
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
pub mod duplicate;
pub mod editor;
pub mod history;
pub mod input;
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

/// A list reload that is still running. The key loop keeps going while it
/// runs, so the screen can show a spinner instead of freezing.
#[derive(Debug, Clone)]
pub struct Loading {
    pub service: Service,
    pub started: Instant,
    /// Say "Reloaded ..." when done (a reload the user asked for).
    pub announce: bool,
    slot: Arc<Mutex<Option<Loaded>>>,
}

#[cfg(test)]
impl Loading {
    /// A reload that never finishes, to draw the screen while one is running.
    pub fn pending(service: Service) -> Self {
        Self {
            service,
            started: Instant::now(),
            announce: false,
            slot: Arc::new(Mutex::new(None)),
        }
    }
}

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The spinner frame for something that started at `started`.
pub fn spinner_frame(started: Instant) -> &'static str {
    SPINNER[(started.elapsed().as_millis() / 80) as usize % SPINNER.len()]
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
/// AWS Systems Manager - Parameter Store TUI Client
#[derive(Parser, Debug, Default, Clone)]
#[command(version, about, long_about = None)]
pub struct Args {
    /// Name of your AWS profile.
    #[arg(short, long, default_value_t = String::from("None"))]
    pub profile: String,

    /// AWS Region.
    #[arg(short, long, default_value_t = String::from("None"))]
    pub region: String,

    /// Service to open first: `ps` (Parameter Store) or `sm` (Secrets Manager).
    #[arg(short, long, value_enum, default_value_t = Service::ParameterStore)]
    pub service: Service,

    /// Start with the mouse off, so that dragging selects text as in any
    /// terminal. Press `m` inside the TUI to turn the mouse on or off.
    #[arg(long)]
    pub no_mouse: bool,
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

    /// Scrolls the details panel back to the top.
    pub fn reset_details_scroll(&mut self) {
        self.clear_scrol();
        self.vertical_scroll = 0;
        self.vertical_scroll_state = self.vertical_scroll_state.position(0);
    }

    /// Scrolls the details panel by `delta` lines, stopping at both ends.
    pub fn scroll_details(&mut self, delta: isize) {
        let last_line = self.details_lines.saturating_sub(1);
        self.vertical_scroll = self
            .vertical_scroll
            .saturating_add_signed(delta)
            .min(last_line);
        self.scroll = self.vertical_scroll as u16;
        self.vertical_scroll_state = self.vertical_scroll_state.position(self.vertical_scroll);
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
                Ok(self
                    .parameter_stores
                    .ps_values
                    .iter()
                    .find(|param| param.name.as_deref() == Some(name))
                    .and_then(|param| param.value.clone())
                    .unwrap_or_default())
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
        let lines = text.lines().count();
        let size = if lines == 1 {
            String::from("1 line")
        } else {
            format!("{lines} lines")
        };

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

    /// Opens the version history of the selected parameter or secret. On a
    /// problem nothing opens and a message says why.
    pub async fn open_history(&mut self) {
        let Some(name) = self.selected_name() else {
            self.set_error("Select an item first.");
            return;
        };

        let entries = match self.service {
            Service::ParameterStore => match self.ssm_client() {
                Some(client) => aws::parameter_store::get_parameter_history(&client, &name).await,
                None => Err(String::from("The AWS client is not ready.")),
            },
            Service::SecretsManager => match self.sm_client.clone() {
                Some(client) => aws::secrets_manager::get_secret_history(&client, &name).await,
                None => Err(String::from("The AWS client is not ready.")),
            },
        };

        match entries {
            Ok(entries) => {
                self.history = Some(history::History::new(self.service, &name, entries));
            }
            Err(err) => self.set_error(format!("Could not read the history of `{name}`. {err}")),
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
    fn copy_named(&mut self, text: &str, what: &str) {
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

    /// Opens the duplicate box for the selected parameter or secret.
    pub fn open_duplicate(&mut self) {
        match self.selected_name() {
            Some(name) => self.duplicate = Some(duplicate::Duplicate::new(&name)),
            None => self.set_error("Select an item to duplicate first."),
        }
    }

    /// Is there already a parameter or a secret with this name in the list
    /// of the service on screen?
    pub fn name_exists(&self, name: &str) -> bool {
        match self.service {
            Service::ParameterStore => self.parameter_stores.items.iter().any(|item| item == name),
            Service::SecretsManager => self.secrets.entry(name).is_some(),
        }
    }

    /// Checks a name typed for something new against the list on screen.
    pub fn check_new_name(&self, name: &str) -> NameCheck {
        let name = name.trim();
        if name.is_empty() || name == "/" {
            NameCheck::Empty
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
            || self.duplicate.is_some()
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
            slot,
        });
    }

    /// Called on every pass of the main loop: takes in finished reloads and
    /// removes a toast that was shown long enough.
    pub fn tick(&mut self) {
        if self.status.as_ref().is_some_and(Status::expired) {
            self.status = None;
        }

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
                    self.apply_loaded(loaded, load.announce);
                }
                None => index += 1,
            }
        }
    }

    /// Puts a finished reload on screen, or says why it failed.
    pub fn apply_loaded(&mut self, loaded: Loaded, announce: bool) {
        match loaded {
            Loaded::Parameters(Ok((ps_metadata, ps_values, items))) => {
                let selected = self.selected_ps_name().cloned();
                let count = items.len();

                self.parameter_stores.ps_values = ps_values;
                self.parameter_stores.ps_metadata = ps_metadata;
                self.parameter_stores.items = items;
                self.ps_loaded = true;
                self.set_ps_list();

                // Stay on the same parameter when it is still there.
                if let Some(name) = selected {
                    let stores = &mut self.parameter_stores;
                    if let Some(index) = stores.display_items.iter().position(|i| *i == name) {
                        stores.state.select(Some(index));
                    }
                }
                if announce {
                    self.set_info(format!("Reloaded {count} parameters."));
                }
            }
            Loaded::Secrets(Ok(entries)) => {
                let selected = self.secrets.selected_name().cloned();
                let count = entries.len();

                self.secrets.set_entries(entries);
                self.secrets.apply_filter(&self.search.1.input);
                if let Some(name) = selected {
                    self.secrets.select_by_name(&name);
                }
                if announce {
                    self.set_info(format!("Reloaded {count} secrets."));
                }
            }
            Loaded::Parameters(Err(err)) => {
                self.set_error(format!("Could not list parameters. {err}"))
            }
            Loaded::Secrets(Err(err)) => self.set_error(format!("Could not list secrets. {err}")),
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
    fn toggle_search() {
        let mut app = App::new(Args::parse());
        app.toggle_search();
        assert!(app.search.0);
    }

    #[test]
    fn increment_scrol() {
        let mut app = App::new(Args::parse());
        app.increment_scrol();
        assert_eq!(app.scroll, 1);
    }

    #[test]
    fn decrement_scrol() {
        let mut app = App::new(Args::parse());
        app.decrement_scrol();
        assert_eq!(app.scroll, 0);
    }
    #[test]
    fn clear_scrol() {
        let mut app = App::new(Args::parse());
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
    fn a_finished_reload_fills_the_parameter_list() {
        let mut app = App::new(Args::default());
        let items = vec!["/a".to_string(), "/b".to_string()];
        app.apply_loaded(Loaded::Parameters(Ok((vec![], vec![], items))), true);
        assert!(app.ps_loaded);
        assert_eq!(app.parameter_stores.display_items, vec!["/a", "/b"]);
        assert_eq!(app.status.unwrap().text, "Reloaded 2 parameters.");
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
        let mut app = App::new(Args::parse());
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
