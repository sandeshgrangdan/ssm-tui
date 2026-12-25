//! Comparing a parameter or a secret with its twin in another environment,
//! key by key: `/dev/shop/env` with `/prod/shop/env` in the same account, or
//! `/ledger/env` with the item of the same name in the account of another
//! AWS profile.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use aws_sdk_ssm::{
    error::{ProvideErrorMetadata, SdkError},
    types::ParameterType,
};

use crate::app::{
    aws::{
        error_text_for,
        parameter_store::{
            describe_parameter_of, load_profile_config, read_current, CurrentParameter,
            OtherProfile, READ_PAUSE,
        },
        session::{self, Clients, Identity},
    },
    duplicate::next_environment,
    history::{diff_lines, DiffLine},
    input::user_input::UserInput,
    name_character_problem, name_rule_problem,
    pairs::{self, Counts, Row, Status},
    save::{AwsClient, Current, SaveInput, Writer},
    App, Service,
};

/// How long the name must stay as it is before another account is asked
/// whether it has the item. Typing a name asks AWS once, not for every key.
pub const PAUSE: Duration = Duration::from_millis(400);

/// Lines that PageUp and PageDown move.
const PAGE: isize = 10;

/// What reading one item gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    Found(Current),
    /// AWS has no item of that name.
    Missing,
    /// It is there, but its value can't be compared. The text says why.
    Unreadable(String),
}

/// How the items of one AWS account are reached.
#[derive(Debug, Clone)]
pub enum Access {
    Aws(Clients),
    /// A table in a test.
    #[cfg(test)]
    Fake(fake::FakeAccount),
}

impl Access {
    /// Reads the item `name` as it is in AWS now. `profile` is the profile
    /// of this access when it is not the one of the session, so that an
    /// error names the right profile.
    pub async fn read(
        &self,
        service: Service,
        name: &str,
        profile: Option<&str>,
    ) -> Result<Read, String> {
        match (self, service) {
            (Access::Aws(clients), Service::ParameterStore) => {
                read_parameter(clients, name, profile)
                    .await
                    .map_err(without_reload_key)
            }
            (Access::Aws(clients), Service::SecretsManager) => {
                read_secret(clients, name, profile).await
            }
            #[cfg(test)]
            (Access::Fake(fake), _) => fake.read(name),
        }
    }

    /// Is there an item of that name? Asked without reading the value, so
    /// that it also answers for a value that this login may not decrypt.
    pub async fn exists(
        &self,
        service: Service,
        name: &str,
        profile: Option<&str>,
    ) -> Result<bool, String> {
        match (self, service) {
            (Access::Aws(clients), Service::ParameterStore) => {
                match clients.ssm.get_parameter().name(name).send().await {
                    Ok(_) => Ok(true),
                    Err(err)
                        if err
                            .as_service_error()
                            .is_some_and(|err| err.is_parameter_not_found()) =>
                    {
                        Ok(false)
                    }
                    Err(err) => Err(aws_error(&err, profile)),
                }
            }
            (Access::Aws(clients), Service::SecretsManager) => {
                match clients
                    .secrets
                    .describe_secret()
                    .secret_id(name)
                    .send()
                    .await
                {
                    Ok(_) => Ok(true),
                    Err(err)
                        if err
                            .as_service_error()
                            .is_some_and(|err| err.is_resource_not_found_exception()) =>
                    {
                        Ok(false)
                    }
                    Err(err) => Err(aws_error(&err, profile)),
                }
            }
            #[cfg(test)]
            (Access::Fake(fake), _) => fake.read(name).map(|read| read != Read::Missing),
        }
    }

    /// Reads one stored version of a secret by its version id. `None` when
    /// AWS no longer has that version.
    pub async fn secret_version(
        &self,
        name: &str,
        version_id: &str,
        profile: Option<&str>,
    ) -> Result<Option<String>, String> {
        match self {
            Access::Aws(clients) => {
                let answer = clients
                    .secrets
                    .get_secret_value()
                    .secret_id(name)
                    .version_id(version_id)
                    .send()
                    .await;
                match answer {
                    Ok(value) => match (value.secret_string, value.secret_binary) {
                        (Some(text), _) => Ok(Some(text)),
                        (None, Some(_)) => Err(String::from(
                            "That version is binary. It can't be restored here.",
                        )),
                        (None, None) => Ok(Some(String::new())),
                    },
                    Err(err)
                        if err
                            .as_service_error()
                            .is_some_and(|err| err.is_resource_not_found_exception()) =>
                    {
                        Ok(None)
                    }
                    Err(err) => Err(aws_error(&err, profile)),
                }
            }
            #[cfg(test)]
            Access::Fake(fake) => fake.version(name, version_id),
        }
    }

    /// Asks STS which account this is.
    async fn account_id(&self, profile: Option<&str>) -> Result<String, String> {
        match self {
            Access::Aws(clients) => {
                let answer = clients
                    .sts
                    .get_caller_identity()
                    .send()
                    .await
                    .map_err(|err| aws_error(&err, profile))?;
                answer
                    .account
                    .ok_or_else(|| String::from("AWS did not say which account this is."))
            }
            #[cfg(test)]
            Access::Fake(fake) => fake.account_id(),
        }
    }

    /// The client that a save into this account writes with.
    fn client(&self, service: Service) -> AwsClient {
        match (self, service) {
            (Access::Aws(clients), Service::ParameterStore) => {
                AwsClient::Parameters(clients.ssm.clone())
            }
            (Access::Aws(clients), Service::SecretsManager) => {
                AwsClient::Secrets(clients.secrets.clone())
            }
            #[cfg(test)]
            (Access::Fake(fake), _) => AwsClient::Fake(fake.writer()),
        }
    }
}

/// Why a call for a comparison failed. `r` reloads the list, and is not the
/// key that tries a comparison again, so the advice does not name it.
fn aws_error<E, R>(err: &SdkError<E, R>, profile: Option<&str>) -> String
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    without_reload_key(error_text_for(err, profile))
}

fn without_reload_key(reason: String) -> String {
    reason.replace(", then press r.", ", then try again.")
}

/// Why STS did not say which account a profile reaches. A reason that
/// already names the profile stands alone.
fn unknown_account(profile: &str, reason: &str) -> String {
    let said = if reason.contains(&format!("profile {profile}")) {
        reason.to_string()
    } else {
        format!("AWS did not say which account the profile {profile} is. {reason}")
    };
    // What the SDK says often ends without a full stop, and a sentence
    // follows.
    if said.ends_with(['.', '!', '?']) {
        said
    } else {
        format!("{said}.")
    }
}

/// Why AWS would refuse to create an item of this name, if it would.
fn new_name_problem(service: Service, name: &str) -> Option<String> {
    if service == Service::ParameterStore && name.ends_with('/') {
        return Some(String::from("A parameter name can't end with /."));
    }
    name_rule_problem(service, name)
}

async fn read_parameter(
    clients: &Clients,
    name: &str,
    profile: Option<&str>,
) -> Result<Read, String> {
    // Asked here, not through `read_current`: only this answer says
    // plainly that there is no parameter of that name.
    let answer = clients
        .ssm
        .get_parameter()
        .name(name)
        .with_decryption(true)
        .send()
        .await;
    let parameter = match answer {
        Ok(answer) => answer
            .parameter
            .filter(|parameter| parameter.value.is_some()),
        Err(err)
            if err
                .as_service_error()
                .is_some_and(|err| err.is_parameter_not_found()) =>
        {
            return Ok(Read::Missing);
        }
        Err(err) => return Err(aws_error(&err, profile)),
    };

    // The settings must be of the same version as the value. Most of the
    // time the first answer is; when it is not (somebody just saved, or AWS
    // does not list the new version yet), both are read again with waits.
    let listed = describe_parameter_of(&clients.ssm, name, profile).await?;
    let (parameter, details) = match (parameter, listed) {
        (Some(parameter), Some(details)) if details.version == parameter.version => {
            (parameter, details)
        }
        _ => match profile {
            Some(profile) => {
                let source = OtherProfile {
                    client: clients.ssm.clone(),
                    profile: profile.to_string(),
                };
                read_current(&source, name, READ_PAUSE).await?
            }
            None => read_current(&clients.ssm, name, READ_PAUSE).await?,
        },
    };
    let current = CurrentParameter::from_answers(parameter, details)?;
    Ok(Read::Found(Current::Parameter {
        current,
        exists: true,
    }))
}

async fn read_secret(clients: &Clients, name: &str, profile: Option<&str>) -> Result<Read, String> {
    let client = &clients.secrets;
    // The details first: they say whether the value may be read at all.
    let details = match client.describe_secret().secret_id(name).send().await {
        Ok(details) => details,
        Err(err)
            if err
                .as_service_error()
                .is_some_and(|err| err.is_resource_not_found_exception()) =>
        {
            return Ok(Read::Missing);
        }
        Err(err) => return Err(aws_error(&err, profile)),
    };
    if details.deleted_date.is_some() {
        return Ok(Read::Unreadable(format!(
            "`{name}` is scheduled for deletion, so its value can't be read. Restore it first."
        )));
    }

    let value = client
        .get_secret_value()
        .secret_id(name)
        .send()
        .await
        .map_err(|err| aws_error(&err, profile))?;
    let text = match (value.secret_string, value.secret_binary) {
        (Some(text), _) => text,
        (None, Some(_)) => {
            return Ok(Read::Unreadable(format!(
                "`{name}` is a binary secret. It can't be compared here."
            )));
        }
        (None, None) => String::new(),
    };
    Ok(Read::Found(Current::Secret {
        text,
        version_id: value.version_id,
        description: details.description.unwrap_or_default(),
        exists: true,
    }))
}

/// Reads an item of this session's account that has to be there. When it
/// can't be read, the sentence says why.
pub(crate) async fn read_found(here: &Place, service: Service) -> Result<Current, String> {
    let name = &here.name;
    match here.read(service).await {
        Ok(Read::Found(current)) => Ok(current),
        Ok(Read::Unreadable(reason)) => Err(reason),
        Ok(Read::Missing) => Err(format!(
            "`{name}` is not in AWS any more. Press Esc, then r to reload the list."
        )),
        Err(reason) => Err(format!("Could not read `{name}`. {reason}")),
    }
}

/// The AWS account of another profile, as far as it is known.
#[derive(Debug, Clone)]
pub struct Account {
    pub access: Access,
    /// The account id, once STS said it.
    pub id: Option<String>,
    /// The region that its clients work in.
    pub region: Option<String>,
}

impl Account {
    /// Builds the clients of `profile`: the same time limits and the same
    /// read-only lock as the clients of this session.
    async fn open(profile: &str, fallback_region: Option<&str>, read_only: bool) -> Self {
        let config = load_profile_config(profile, fallback_region).await;
        Self {
            access: Access::Aws(Clients::new(&config, read_only)),
            id: None,
            region: config.region().map(ToString::to_string),
        }
    }

    /// Asks which account it is, unless that is known. A failure is given
    /// back and asked again the next time.
    async fn learn_id(&mut self, profile: &str) -> Result<(), String> {
        if self.id.is_none() {
            self.id = Some(self.access.account_id(Some(profile)).await?);
        }
        Ok(())
    }
}

/// The accounts that a comparison reached, kept for the session: one set of
/// clients for each profile.
#[derive(Debug, Clone, Default)]
pub struct Accounts {
    pub others: HashMap<String, Account>,
    /// In a test: what stands in for the account of this session.
    #[cfg(test)]
    pub here: Option<Access>,
}

/// The names of the AWS profiles in the shared config and credentials files,
/// in the order of the alphabet. The files are the ones the SDK itself
/// reads, so `AWS_CONFIG_FILE` and `AWS_SHARED_CREDENTIALS_FILE` count.
pub async fn profile_names() -> Vec<String> {
    // A test must not depend on the files of the person who runs it.
    if cfg!(test) {
        return vec![];
    }
    let loaded = aws_config::profile::load(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        None,
    )
    .await;
    let mut names: Vec<String> = match loaded {
        Ok(profiles) => profiles.profiles().map(str::to_string).collect(),
        Err(_) => vec![],
    };
    names.sort();
    names
}

/// One side of a comparison: an item and the account it lives in.
#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    /// The profile that reaches it, when it is not the one of the session.
    pub profile: Option<String>,
    /// The account id, when AWS said it.
    pub account: Option<String>,
    /// The region, when it is not the one of this session: another profile
    /// can name its own.
    pub region: Option<String>,
    pub production: bool,
    pub access: Access,
}

impl Place {
    pub async fn read(&self, service: Service) -> Result<Read, String> {
        self.access
            .read(service, &self.name, self.profile.as_deref())
            .await
    }

    /// The writer for a save into this place. Errors name its profile.
    pub fn writer(&self, service: Service) -> Writer {
        Writer {
            client: self.access.client(service),
            other_profile: self.profile.clone(),
        }
    }

    /// Are both in the same AWS account and the same region, as far as
    /// AWS said? The same account in another region is another place: it
    /// has its own items and its own KMS keys.
    pub fn same_account_as(&self, other: &Place) -> bool {
        match (&self.profile, &other.profile) {
            (None, None) => true,
            _ => {
                self.account.is_some()
                    && self.account == other.account
                    && self.region == other.region
            }
        }
    }

    /// " in the profile demo-prod" for another profile, else nothing.
    pub fn in_profile(&self) -> String {
        self.profile.as_ref().map_or(String::new(), |profile| {
            format!(" in the profile {profile}")
        })
    }

    /// "account 210987654321", with the region when it is another one
    /// than this session's: where a save into this place goes.
    pub fn account_and_region(&self) -> String {
        let account = match &self.account {
            Some(id) => format!("account {id}"),
            None => String::from("account unknown"),
        };
        match &self.region {
            Some(region) => format!("{account}, region {region}"),
            None => account,
        }
    }

    /// Where it lives, for a title: the account id, the region when it is
    /// another one than this session's, and the profile. `with_account` is
    /// off when both sides are in the same account.
    pub fn account_text(&self, with_account: bool) -> String {
        let account = match &self.account {
            Some(id) if with_account => Some(format!("account {id}")),
            None if with_account => Some(String::from("account unknown")),
            _ => None,
        };
        let region = self.region.clone();
        let profile = self
            .profile
            .as_ref()
            .map(|profile| format!("profile {profile}"));
        [account, region, profile]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// What the compare box says about the name typed in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The name can't be used. The text says why.
    Refused(String),
    /// Another account is being asked, or will be after a short pause.
    Asking,
    Exists,
    /// There is no such item: Enter offers to create it as a copy.
    Missing,
    /// AWS could not say. The text says why.
    Problem(String),
}

/// What another account answered about one name.
#[derive(Debug, Clone)]
pub struct Answer {
    pub profile: String,
    pub name: String,
    pub exists: Result<bool, String>,
}

/// The answer of a question to another account that ran in the background.
#[derive(Debug, Clone)]
struct Probed {
    profile: String,
    name: String,
    account: Account,
    exists: Result<bool, String>,
}

/// A question to another account that is on its way.
#[derive(Debug, Clone)]
struct Asking {
    slot: Arc<Mutex<Option<Probed>>>,
}

/// The open compare box: which item to compare the selected one with.
#[derive(Debug, Clone)]
pub struct Compare {
    pub service: Service,
    /// The parameter or the secret that was selected.
    pub source: String,
    /// The name of the other item, being typed.
    pub input: UserInput,
    /// The other AWS profiles that can be chosen.
    pub profiles: Vec<String>,
    /// The chosen profile, as a place in `profiles`. `None` is this account.
    pub choice: Option<usize>,
    /// The last answer of another account.
    pub answer: Option<Answer>,
    /// When the name or the account last changed.
    pub changed_at: Instant,
    asking: Option<Asking>,
}

impl Compare {
    /// Starts from the name of the next environment when the name has one,
    /// otherwise from the same name, for the same name in another account.
    pub fn new(service: Service, source: &str, profiles: Vec<String>) -> Self {
        let suggestion = next_environment(source).unwrap_or_else(|| source.to_string());
        Self {
            service,
            source: source.to_string(),
            input: UserInput::with_text(&suggestion),
            profiles,
            choice: None,
            answer: None,
            changed_at: Instant::now(),
            asking: None,
        }
    }

    pub fn name(&self) -> String {
        self.input.input.trim().to_string()
    }

    /// The chosen profile. `None` is the account of this session.
    pub fn profile(&self) -> Option<&str> {
        self.choice
            .and_then(|index| self.profiles.get(index))
            .map(String::as_str)
    }

    /// The name or the account changed: the pause before AWS is asked
    /// starts again. An answer that was a failure is forgotten, so that
    /// the account is asked again: the login may be good by now.
    pub fn touched(&mut self) {
        self.changed_at = Instant::now();
        if self
            .answer
            .as_ref()
            .is_some_and(|answer| answer.exists.is_err())
        {
            self.answer = None;
        }
    }

    /// `Tab`: moves the typed name on to the next environment.
    pub fn cycle_environment(&mut self) -> bool {
        match next_environment(&self.input.input) {
            Some(name) => {
                self.input = UserInput::with_text(&name);
                self.touched();
                true
            }
            None => false,
        }
    }

    /// `Ctrl-p`: this account, then each other profile, then this account
    /// again. False when there is no other profile.
    pub fn next_account(&mut self) -> bool {
        if self.profiles.is_empty() {
            return false;
        }
        self.choice = match self.choice {
            None => Some(0),
            Some(index) if index + 1 < self.profiles.len() => Some(index + 1),
            Some(_) => None,
        };
        self.touched();
        true
    }

    /// Why the typed name can't be compared with, if it can't.
    pub fn problem(&self) -> Option<&'static str> {
        let name = self.name();
        if name.is_empty() || name == "/" {
            Some("Enter the name of the item to compare with.")
        } else if name == self.source && self.choice.is_none() {
            Some("That is the same item. Change the name, or the account with Ctrl-p.")
        } else {
            None
        }
    }

    /// The answer of the chosen account about the typed name, when the
    /// last answer is about exactly that.
    fn answered(&self) -> Option<&Result<bool, String>> {
        let profile = self.profile()?;
        self.answer
            .as_ref()
            .filter(|answer| answer.profile == profile && answer.name == self.name())
            .map(|answer| &answer.exists)
    }

    /// Is a question to another account on its way, or about to be asked?
    pub fn waiting(&self) -> bool {
        self.choice.is_some() && self.problem().is_none() && self.answered().is_none()
    }
}

/// How the two values are shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// Both read as keys and values: one row per key, in the order
    /// different, only here, only there, same.
    Keys(Vec<Row>),
    /// A side does not read as keys and values: the lines of the two texts.
    Lines {
        diff: Vec<DiffLine>,
        /// Why there are no keys.
        why: String,
    },
}

/// Which way `p` and `P` copy. `x` in the compare view turns it around,
/// so that the item that was selected need not be the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    /// From the selected item into its twin.
    #[default]
    ToThere,
    /// From the twin into the selected item.
    ToHere,
}

/// How many keys a note names before it says "…".
const KEYS_NAMED: usize = 3;

/// What reading the view again changed, for the message.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reread {
    /// "Read both again: 2 different · …."
    summary: String,
    /// The ticks that were taken away because their row changed.
    dropped: usize,
}

impl Reread {
    fn dropped_text(&self) -> Option<String> {
        match self.dropped {
            0 => None,
            1 => Some(String::from("1 tick was taken away: that key changed.")),
            dropped => Some(format!(
                "{dropped} ticks were taken away: those keys changed."
            )),
        }
    }
}

/// "1 key", "3 keys".
fn keys_text(count: usize) -> String {
    if count == 1 {
        String::from("1 key")
    } else {
        format!("{count} keys")
    }
}

/// The place of a row in the view: what needs a look comes first.
fn group(status: Status) -> usize {
    match status {
        Status::Different => 0,
        Status::OnlyLeft => 1,
        Status::OnlyRight => 2,
        Status::Same => 3,
    }
}

/// Why a comparison has no keys. `None` when both sides read as keys and
/// values.
fn no_keys_reason(left: &Place, left_text: &str, right_text: &str) -> String {
    const WHAT: &str = "as keys and values (a JSON object or KEY=VALUE lines)";
    let left_reads = pairs::read_pairs(left_text).is_some();
    let right_reads = pairs::read_pairs(right_text).is_some();
    match (left_reads, right_reads) {
        (false, false) => format!("Neither value reads {WHAT}, so the lines are compared."),
        (false, true) => format!(
            "The value of `{}` here does not read {WHAT}, so the lines are compared.",
            left.name
        ),
        _ => format!("The value there does not read {WHAT}, so the lines are compared."),
    }
}

/// The open compare view: two items side by side.
///
/// `here` is the item that was selected in the list and `there` its twin.
/// `left` and `right` are their values and settings as AWS had them when
/// the view was opened or last read again; a save into either side starts
/// from them (`Place::writer` gives the client of that side).
#[derive(Debug, Clone)]
pub struct Comparison {
    pub service: Service,
    pub here: Place,
    pub there: Place,
    pub left: Current,
    pub right: Current,
    pub body: Body,
    pub counts: Counts,
    /// Are the rows that are the same on both sides shown?
    pub show_same: bool,
    /// For a secret: are the values shown, not dots?
    pub revealed: bool,
    /// The selected row, as a place in `visible_rows`.
    pub selected: usize,
    /// How far the line view is scrolled, and how far it can go.
    pub scroll: usize,
    pub max_scroll: usize,
    /// Both values of the selected key in full, while that is open: how
    /// far it is scrolled.
    pub detail: Option<usize>,
    pub detail_max_scroll: usize,
    /// The keys ticked to be promoted to the other side. By key, not by
    /// row: reading again and `s` both move the rows.
    pub ticked: BTreeSet<String>,
    /// Which way a promotion copies.
    pub direction: Direction,
}

impl Comparison {
    pub fn new(service: Service, here: Place, there: Place, left: Current, right: Current) -> Self {
        let body = match pairs::compare(left.text(), right.text()) {
            Some(mut rows) => {
                // A stable sort: inside a group the keys keep the order
                // of the texts.
                rows.sort_by_key(|row| group(row.status));
                Body::Keys(rows)
            }
            None => Body::Lines {
                diff: diff_lines(left.text(), right.text()),
                why: no_keys_reason(&here, left.text(), right.text()),
            },
        };
        let counts = match &body {
            Body::Keys(rows) => pairs::count_rows(rows),
            Body::Lines { .. } => Counts::default(),
        };
        Self {
            service,
            here,
            there,
            left,
            right,
            body,
            counts,
            show_same: false,
            revealed: false,
            selected: 0,
            scroll: 0,
            max_scroll: 0,
            detail: None,
            detail_max_scroll: 0,
            ticked: BTreeSet::new(),
            direction: Direction::default(),
        }
    }

    /// The side that a promotion copies from: its place and what the view
    /// read there.
    pub fn source(&self) -> (&Place, &Current) {
        match self.direction {
            Direction::ToThere => (&self.here, &self.left),
            Direction::ToHere => (&self.there, &self.right),
        }
    }

    /// The side that a promotion writes into.
    pub fn target(&self) -> (&Place, &Current) {
        match self.direction {
            Direction::ToThere => (&self.there, &self.right),
            Direction::ToHere => (&self.here, &self.left),
        }
    }

    /// "here" or "there": the side that a promotion copies from.
    pub fn source_word(&self) -> &'static str {
        match self.direction {
            Direction::ToThere => "here",
            Direction::ToHere => "there",
        }
    }

    /// The status of a key that only the source side has.
    fn only_source(&self) -> Status {
        match self.direction {
            Direction::ToThere => Status::OnlyLeft,
            Direction::ToHere => Status::OnlyRight,
        }
    }

    /// Can a row with this status be promoted? Only a key that the source
    /// side has and that is not the same on the other side.
    pub fn can_promote(&self, status: Status) -> bool {
        status == Status::Different || status == self.only_source()
    }

    /// `x`: turns the direction of a promotion around. The ticks go: they
    /// were set for the other direction. Says how many were taken away.
    pub fn turn(&mut self) -> usize {
        self.direction = match self.direction {
            Direction::ToThere => Direction::ToHere,
            Direction::ToHere => Direction::ToThere,
        };
        let ticks = self.ticked.len();
        self.ticked.clear();
        ticks
    }

    /// Are the values shown as dots? Only a secret hides them.
    pub fn hidden(&self) -> bool {
        self.service == Service::SecretsManager && !self.revealed
    }

    /// Do the two sides live in different accounts, or is that not known?
    pub fn accounts_differ(&self) -> bool {
        !self.here.same_account_as(&self.there)
    }

    /// The rows on screen: without the rows that are the same, unless they
    /// are asked for. Those are the last group.
    pub fn visible_rows(&self) -> &[Row] {
        match &self.body {
            Body::Keys(rows) if self.show_same => rows,
            Body::Keys(rows) => &rows[..rows.len() - self.counts.same],
            Body::Lines { .. } => &[],
        }
    }

    pub fn selected_row(&self) -> Option<&Row> {
        self.visible_rows().get(self.selected)
    }

    /// Moves the selection, or scrolls the lines, and stops at both ends.
    pub fn move_by(&mut self, delta: isize) {
        if let Some(scroll) = self.detail.as_mut() {
            *scroll = scroll
                .saturating_add_signed(delta)
                .min(self.detail_max_scroll);
            return;
        }
        match &self.body {
            Body::Keys(_) => {
                let last = self.visible_rows().len().saturating_sub(1);
                self.selected = self.selected.saturating_add_signed(delta).min(last);
            }
            Body::Lines { .. } => {
                self.scroll = self
                    .scroll
                    .saturating_add_signed(delta)
                    .min(self.max_scroll);
            }
        }
    }

    pub fn page(&mut self, down: bool) {
        self.move_by(if down { PAGE } else { -PAGE });
    }

    pub fn to_start(&mut self) {
        self.move_by(isize::MIN);
    }

    pub fn to_end(&mut self) {
        self.move_by(isize::MAX);
    }

    /// `s`: shows or hides the rows that are the same. The selection stays
    /// on its key when that is still on screen.
    pub fn toggle_same(&mut self) {
        self.show_same = !self.show_same;
        let last = self.visible_rows().len().saturating_sub(1);
        self.selected = self.selected.min(last);
    }

    /// `Enter`: both values of the selected key in full, or back.
    pub fn toggle_detail(&mut self) {
        self.detail = match self.detail {
            Some(_) => None,
            None if self.selected_row().is_some() => Some(0),
            None => None,
        };
    }

    /// The rows that can be promoted: different, or only on this side.
    fn promotable(&self) -> impl Iterator<Item = &Row> {
        let rows: &[Row] = match &self.body {
            Body::Keys(rows) => rows,
            Body::Lines { .. } => &[],
        };
        rows.iter().filter(|row| self.can_promote(row.status))
    }

    pub fn promotable_count(&self) -> usize {
        self.promotable().count()
    }

    /// `Space`: ticks the selected row, or takes its tick away. A row that
    /// has nothing to promote is not ticked, and the reason comes back.
    pub fn toggle_tick(&mut self) -> Result<(), String> {
        let Some(row) = self.selected_row() else {
            return Err(match self.body {
                Body::Keys(_) => String::from("There is no key to tick."),
                Body::Lines { .. } => String::from(
                    "These values have no keys to tick. Press P to promote the whole value.",
                ),
            });
        };
        let key = row.key.clone();
        match row.status {
            Status::Same => Err(format!(
                "{key} is the same on both sides. There is nothing to promote."
            )),
            status if self.can_promote(status) => {
                if !self.ticked.remove(&key) {
                    self.ticked.insert(key);
                }
                Ok(())
            }
            _ => Err(match self.direction {
                Direction::ToThere => format!(
                    "Only the other side has {key}. Promoting copies from here to there, and a key is never removed there. Press x to promote from there to here."
                ),
                Direction::ToHere => format!(
                    "Only this side has {key}. Promoting copies from there to here now, and a key is never removed here. Press x to promote from here to there."
                ),
            }),
        }
    }

    /// `a`: ticks every row that can be promoted. Says how many those are.
    pub fn tick_all(&mut self) -> usize {
        self.ticked = self.promotable().map(|row| row.key.clone()).collect();
        self.ticked.len()
    }

    /// `n`: takes every tick away.
    pub fn tick_none(&mut self) {
        self.ticked.clear();
    }

    /// The ticked keys in the order of the rows.
    pub fn ticked_keys(&self) -> Vec<String> {
        self.promotable()
            .filter(|row| self.ticked.contains(&row.key))
            .map(|row| row.key.clone())
            .collect()
    }

    /// Puts the selection on `key`, when it is on screen.
    fn select_key(&mut self, key: &str) {
        if let Some(index) = self.visible_rows().iter().position(|row| row.key == key) {
            self.selected = index;
        }
    }

    /// The summary of a comparison by key: the four counts.
    pub fn summary(&self) -> String {
        let counts = &self.counts;
        format!(
            "{} different · {} only here · {} only there · {} same",
            counts.different, counts.only_left, counts.only_right, counts.same
        )
    }
}

impl App {
    /// The account of this session, as a side of a comparison.
    pub(crate) fn place_here(&self, name: &str) -> Option<Place> {
        let account = match &self.session.identity {
            Identity::Known { account, .. } => Some(account.clone()),
            _ => None,
        };
        Some(Place {
            name: name.to_string(),
            profile: None,
            account,
            region: None,
            production: self.is_production(name),
            access: self.own_access()?,
        })
    }

    fn own_access(&self) -> Option<Access> {
        #[cfg(test)]
        if let Some(access) = &self.accounts.here {
            return Some(access.clone());
        }
        Some(Access::Aws(Clients {
            ssm: self.ssm_client()?,
            secrets: self.sm_client.clone()?,
            sts: self.sts_client.clone()?,
        }))
    }

    /// `C`: opens the compare box for the selected parameter or secret.
    /// `profiles` are the AWS profiles found on this computer; the one of
    /// this session is left out, because it is "this account".
    pub fn open_compare(&mut self, profiles: Vec<String>) {
        let Some(name) = self.selected_name() else {
            self.set_error("Select an item to compare first.");
            return;
        };
        if let Some(problem) = self.selected_secret_problem("compared") {
            self.set_error(problem);
            return;
        }
        let own = self.session.profile.clone();
        let profiles = profiles
            .into_iter()
            .filter(|profile| Some(profile) != own.as_ref())
            .collect();
        self.compare = Some(Compare::new(self.service, &name, profiles));
    }

    /// What the compare box says about the typed name: whether the item
    /// exists on the other side. For this account the list on screen says
    /// it; another account is asked.
    pub fn compare_verdict(&self) -> Option<Verdict> {
        let compare = self.compare.as_ref()?;
        if let Some(problem) = compare.problem() {
            return Some(Verdict::Refused(problem.to_string()));
        }
        let name = compare.name();
        // No item has a name with a character that AWS does not take, so
        // there is nothing to compare with and nothing to ask.
        if let Some(problem) = name_character_problem(compare.service, &name) {
            return Some(Verdict::Refused(problem));
        }
        // What this account has, the list on screen says. Another profile
        // that leads to this same account and region is this account.
        let same_account = self.compare_same_account();
        if let (Some(profile), true) = (same_account, name == compare.source) {
            return Some(Verdict::Refused(format!(
                "That is the same item: the profile {profile} is this same account."
            )));
        }
        let missing = || match new_name_problem(compare.service, &name) {
            // AWS would refuse to create it, so no copy is offered. The
            // add form checks the same.
            Some(problem) => Verdict::Refused(format!(
                "It does not exist there, and it can't be created. {problem}"
            )),
            None => Verdict::Missing,
        };
        if compare.profile().is_none() || same_account.is_some() {
            return Some(if self.name_exists(&name) {
                Verdict::Exists
            } else {
                missing()
            });
        }

        Some(match compare.answered() {
            None => Verdict::Asking,
            Some(Ok(true)) => Verdict::Exists,
            Some(Ok(false)) => missing(),
            Some(Err(reason)) => Verdict::Problem(reason.clone()),
        })
    }

    /// The profile chosen in the compare box, when AWS said that it leads
    /// to the very account of this session, in the same region. It is then
    /// treated as this account: the same clients, the same list, the same
    /// rules.
    pub fn compare_same_account(&self) -> Option<&str> {
        let profile = self.compare.as_ref()?.profile()?;
        self.is_this_account(self.accounts.others.get(profile)?)
            .then_some(profile)
    }

    /// Is `other` the account that this session is signed in to, in the
    /// region of this session? Never when AWS did not say one of the two
    /// ids. The same account in another region is another place: it has
    /// its own items, so it keeps its own clients.
    fn is_this_account(&self, other: &Account) -> bool {
        match (&self.session.identity, &other.id) {
            (Identity::Known { account, .. }, Some(id)) => {
                account == id && other.region == self.session.region
            }
            _ => false,
        }
    }

    /// The region of a profile, once its clients were built.
    pub fn region_of(&self, profile: &str) -> Option<&str> {
        self.accounts.others.get(profile)?.region.as_deref()
    }

    /// The account id of a profile, once AWS said it.
    pub fn account_id_of(&self, profile: &str) -> Option<&str> {
        self.accounts.others.get(profile)?.id.as_deref()
    }

    /// Is the compare box waiting for another account? The main loop then
    /// comes back sooner, to ask after the pause and to take in the answer.
    pub fn compare_waiting(&self) -> bool {
        self.compare_verdict() == Some(Verdict::Asking)
    }

    /// Called on every pass of the main loop: takes in the answer of
    /// another account, and asks it about the typed name once the name
    /// stayed the same for a short while.
    pub fn compare_tick(&mut self) {
        let Some(compare) = self.compare.as_mut() else {
            return;
        };

        let probed = compare
            .asking
            .as_ref()
            .and_then(|asking| asking.slot.lock().ok()?.take());
        if let Some(probed) = probed {
            compare.asking = None;
            compare.answer = Some(Answer {
                profile: probed.profile.clone(),
                name: probed.name,
                exists: probed.exists,
            });
            // The clients are kept for the session, once AWS said which
            // account they reach. Clients that could not sign in are built
            // again the next time: the login may be good by then, and only
            // new clients read the profile files again.
            if probed.account.id.is_some() {
                self.accounts.others.insert(probed.profile, probed.account);
            }
        }

        // Asked only when the box waits for the answer: not for a name
        // that is refused, and not for a profile that is this same account.
        if self.compare_verdict() != Some(Verdict::Asking) {
            return;
        }
        let Some(compare) = self.compare.as_mut() else {
            return;
        };
        if compare.asking.is_some() || compare.changed_at.elapsed() < PAUSE {
            return;
        }
        let Some(profile) = compare.profile().map(str::to_string) else {
            return;
        };
        let name = compare.name();
        let service = compare.service;
        let known = self.accounts.others.get(&profile).cloned();
        let region = self.session.region.clone();
        let read_only = self.session.read_only;

        let slot = Arc::new(Mutex::new(None));
        let result = slot.clone();
        tokio::spawn(async move {
            let mut account = match known {
                Some(account) => account,
                None => Account::open(&profile, region.as_deref(), read_only).await,
            };
            // Who that is comes first. Without it nobody can tell whether
            // these clients reach the other account or this one, so the
            // box says that reason and nothing about the item.
            let exists = match account.learn_id(&profile).await {
                Ok(()) => account.access.exists(service, &name, Some(&profile)).await,
                Err(reason) => Err(unknown_account(&profile, &reason)),
            };
            if let Ok(mut slot) = result.lock() {
                *slot = Some(Probed {
                    profile,
                    name,
                    account,
                    exists,
                });
            }
        });
        compare.asking = Some(Asking { slot });
    }

    /// The account of `profile` with its id: from the ones kept, or built
    /// and asked now. When STS does not say which account it is, the reason
    /// comes back and nothing is kept: a view or a save that names another
    /// account must know that it reaches that account.
    async fn account_of(&mut self, profile: &str) -> Result<Account, String> {
        let mut account = match self.accounts.others.get(profile) {
            Some(account) => account.clone(),
            None => {
                Account::open(
                    profile,
                    self.session.region.as_deref(),
                    self.session.read_only,
                )
                .await
            }
        };
        account
            .learn_id(profile)
            .await
            .map_err(|reason| unknown_account(profile, &reason))?;
        self.accounts
            .others
            .insert(profile.to_string(), account.clone());
        Ok(account)
    }

    /// Enter in the compare box. Reads both items fresh from AWS and opens
    /// the compare view. When the box already said that the other item
    /// does not exist, a copy of this one is offered for review instead.
    pub async fn confirm_compare(&mut self) {
        let Some(compare) = self.compare.clone() else {
            return;
        };
        let shown = self.compare_verdict();
        if let Some(Verdict::Refused(reason)) = &shown {
            self.set_error(reason.clone());
            return;
        }
        let service = compare.service;
        let Some(here) = self.place_here(&compare.source) else {
            self.set_error("The AWS client is not ready.");
            return;
        };
        let name = compare.name();
        let own = Place {
            production: self.is_production(&name),
            name: name.clone(),
            ..here.clone()
        };
        // Said after the view opened, for an Enter that came before the
        // box could say it.
        let mut same_account = None;
        let there = match compare.profile() {
            None => own,
            Some(profile) => {
                let account = match self.account_of(profile).await {
                    Ok(account) => account,
                    Err(reason) => {
                        self.set_error(format!("{reason} Nothing was read."));
                        return;
                    }
                };
                if self.is_this_account(&account) {
                    // The clients, the list and the production rules of
                    // this session hold for it: it is this account and
                    // this region.
                    if name == here.name {
                        self.set_error(format!(
                            "That is the same item: the profile {profile} is this same account."
                        ));
                        return;
                    }
                    same_account = Some(format!("The profile {profile} is this same account."));
                    own
                } else {
                    Place {
                        // Its own profile decides, not the options of this
                        // session.
                        production: session::is_production(&name, Some(profile), false),
                        name,
                        profile: Some(profile.to_string()),
                        account: account.id,
                        region: account
                            .region
                            .filter(|region| Some(region) != self.session.region.as_ref()),
                        access: account.access,
                    }
                }
            }
        };

        let right = match there.read(service).await {
            Ok(Read::Found(right)) => right,
            Ok(Read::Unreadable(reason)) => {
                self.set_error(reason);
                return;
            }
            Ok(Read::Missing) => {
                self.other_side_missing(shown, here, there).await;
                return;
            }
            Err(reason) => {
                self.set_error(format!(
                    "Could not read `{}`{}. {reason}",
                    there.name,
                    there.in_profile()
                ));
                return;
            }
        };
        let Some(left) = self.read_here(&here, service).await else {
            return;
        };

        self.compare = None;
        self.comparison = Some(Comparison::new(service, here, there, left, right));
        if let Some(message) = same_account {
            self.set_info(message);
        }
    }

    /// Reads the selected item for a comparison. On a problem a message
    /// says why and nothing comes back.
    async fn read_here(&mut self, here: &Place, service: Service) -> Option<Current> {
        match read_found(here, service).await {
            Ok(left) => Some(left),
            Err(reason) => {
                self.set_error(reason);
                None
            }
        }
    }

    /// AWS has no item of the name typed in the compare box. When the box
    /// already said so, this Enter was the answer to its offer: a copy goes
    /// to the review box. Otherwise the box says so first.
    async fn other_side_missing(&mut self, shown: Option<Verdict>, here: Place, there: Place) {
        if shown == Some(Verdict::Missing) {
            let Some(service) = self.compare.as_ref().map(|compare| compare.service) else {
                return;
            };
            self.review_copy(here, there, service).await;
            return;
        }
        let listed = self.name_exists(&there.name);
        match (&there.profile, self.compare.as_mut()) {
            (Some(profile), Some(compare)) => {
                compare.answer = Some(Answer {
                    profile: profile.clone(),
                    name: there.name.clone(),
                    exists: Ok(false),
                });
            }
            // The list on screen has it, AWS does not.
            _ if listed => self.set_error(format!(
                "`{}` is not in AWS any more. Press Esc, then r to reload the list.",
                there.name
            )),
            // A profile that turned out to be this same account: the box
            // says now that the item is missing, and offers the copy.
            _ => {}
        }
    }

    /// Opens the review box for a new item `there` with the value and the
    /// settings of the item `here`. Nothing is written before Enter is
    /// pressed in that box.
    async fn review_copy(&mut self, here: Place, there: Place, service: Service) {
        if self.refuse_write() {
            return;
        }
        let Some(left) = self.read_here(&here, service).await else {
            return;
        };
        let same_account = there.same_account_as(&here);
        let mut notes = vec![];
        if let Some(profile) = &there.profile {
            notes.push(format!(
                "This creates it in the profile {profile} ({}).",
                there.account_and_region()
            ));
        }

        let new_text = left.text().to_string();
        let current = match left {
            Current::Parameter { current, .. } => {
                // A KMS key belongs to its account: the name of a key of
                // this account would be refused in another one, or worse,
                // name another key there.
                let key_id = current.key_id.clone().filter(|_| same_account);
                if let (Some(key), false) = (&current.key_id, same_account) {
                    notes.push(format!(
                        "It gets the default KMS key of that account, not {key}."
                    ));
                }
                Current::new_parameter(CurrentParameter {
                    name: there.name.clone(),
                    key_id,
                    ..current
                })
            }
            Current::Secret { description, .. } => {
                notes.push(String::from(
                    "It gets the default KMS key. Tags are not copied.",
                ));
                Current::Secret {
                    text: String::new(),
                    version_id: None,
                    description,
                    exists: false,
                }
            }
        };

        self.compare = None;
        self.duplicate = None;
        self.open_review(SaveInput {
            name: there.name.clone(),
            current,
            new_text,
            new_description: None,
            label: format!("Copy of {}", here.name),
            writer: there.writer(service),
            production: there.production,
            // An item of this account joins the list on screen.
            on_screen: there.profile.is_none(),
        });
        if let Some(review) = self.review.as_mut() {
            review.note = (!notes.is_empty()).then(|| notes.join(" "));
            review.copies = true;
            // The value of a secret was not on screen before this box, so
            // the box does not put it there either.
            review.values_hidden = (service == Service::SecretsManager).then_some(true);
        }
    }

    /// Enter in the duplicate box with another profile chosen: the copy
    /// goes into the account of that profile, after the review box. The
    /// account is asked first whether it has the name already: an item
    /// there is never overwritten.
    pub async fn duplicate_to_profile(&mut self) {
        let Some(duplicate) = self.duplicate.clone() else {
            return;
        };
        let Some(profile) = duplicate.profile().map(str::to_string) else {
            return;
        };
        if let Some(problem) = self.duplicate_problem() {
            self.set_error(problem);
            return;
        }
        let service = self.service;
        let name = duplicate.new_name();
        let Some(here) = self.place_here(&duplicate.source) else {
            self.set_error("The AWS client is not ready.");
            return;
        };
        let account = match self.account_of(&profile).await {
            Ok(account) => account,
            Err(reason) => {
                self.set_error(format!("{reason} Nothing was copied."));
                return;
            }
        };
        if self.is_this_account(&account) {
            // It is this account and this region: the box goes on as if no
            // profile was chosen, with the checks of this account.
            if let Some(duplicate) = self.duplicate.as_mut() {
                duplicate.choice = None;
            }
            self.set_error(format!(
                "The profile {profile} is this same account, so the copy would stay here. Press Enter again to make it here, or Ctrl-p for another profile."
            ));
            return;
        }
        if let Some(problem) = new_name_problem(service, &name) {
            self.set_error(format!("It can't be created there. {problem}"));
            return;
        }
        match account.access.exists(service, &name, Some(&profile)).await {
            Ok(false) => {}
            Ok(true) => {
                self.set_error(format!(
                    "`{name}` already exists in the profile {profile}. Nothing was copied. Choose another name, or press Esc and C to compare the two."
                ));
                return;
            }
            Err(reason) => {
                self.set_error(format!(
                    "Could not check `{name}` in the profile {profile}. {reason} Nothing was copied."
                ));
                return;
            }
        }
        let there = Place {
            // Its own profile decides, not the options of this session.
            production: session::is_production(&name, Some(&profile), false),
            name,
            profile: Some(profile),
            account: account.id,
            region: account
                .region
                .filter(|region| Some(region) != self.session.region.as_ref()),
            access: account.access,
        };
        self.review_copy(here, there, service).await;
    }

    /// `r` in the compare view: reads both items again. The view stays as
    /// it is when a side can't be read.
    pub async fn reread_comparison(&mut self) {
        match self.read_comparison_again().await {
            Ok(message) => self.set_info(message),
            Err(reason) => self.set_error(reason),
        }
    }

    /// Reads both sides of the open compare view again and builds the view
    /// from them. Gives back what to say, or why a side could not be read;
    /// the view then stays as it was.
    pub(crate) async fn read_comparison_again(&mut self) -> Result<String, String> {
        let Some(reread) = self.reread_view().await? else {
            return Ok(String::new());
        };
        Ok(match reread.dropped_text() {
            Some(dropped) => format!("{} {dropped}", reread.summary),
            None => reread.summary,
        })
    }

    /// Reads both sides again. The place in the view and the `s` and `v`
    /// settings are kept.
    ///
    /// A tick is kept only on a row that is exactly as it was: the same
    /// status and the same two values. A tick on a row that changed would
    /// promote something that the user did not look at.
    async fn reread_view(&mut self) -> Result<Option<Reread>, String> {
        let Some(old) = self.comparison.clone() else {
            return Ok(None);
        };
        let right = match old.there.read(old.service).await {
            Ok(Read::Found(right)) => right,
            Ok(Read::Unreadable(reason)) => return Err(reason),
            Ok(Read::Missing) => {
                return Err(format!(
                    "`{}` is gone{}. Press Esc, then C to compare again or to create it.",
                    old.there.name,
                    old.there.in_profile()
                ));
            }
            Err(reason) => {
                return Err(format!(
                    "Could not read `{}`{}. {reason}",
                    old.there.name,
                    old.there.in_profile()
                ));
            }
        };
        let left = read_found(&old.here, old.service).await?;

        let selected = old.selected_row().map(|row| row.key.clone());
        let mut new = Comparison::new(
            old.service,
            old.here.clone(),
            old.there.clone(),
            left,
            right,
        );
        new.show_same = old.show_same;
        new.revealed = old.revealed;
        new.scroll = old.scroll;
        new.direction = old.direction;
        let was: Vec<&Row> = old.promotable().collect();
        new.ticked = new
            .promotable()
            .filter(|row| old.ticked.contains(&row.key) && was.contains(row))
            .map(|row| row.key.clone())
            .collect();
        // A key that is the same on both sides now was promoted, or needs
        // no promotion any more: its tick is not missed.
        let settled = |key: &String| match &new.body {
            Body::Keys(rows) => rows
                .iter()
                .any(|row| &row.key == key && row.status == Status::Same),
            Body::Lines { .. } => false,
        };
        let dropped = old
            .ticked
            .iter()
            .filter(|key| !new.ticked.contains(*key) && !settled(key))
            .count();
        if let Some(key) = selected {
            new.select_key(&key);
        }
        new.selected = new.selected.min(new.visible_rows().len().saturating_sub(1));
        let summary = match &new.body {
            Body::Keys(_) => format!("Read both again: {}.", new.summary()),
            Body::Lines { .. } => String::from("Read both again."),
        };
        self.comparison = Some(new);
        Ok(Some(Reread { summary, dropped }))
    }

    /// Why `p` (or `P`, the whole value) can't start, if it can't. Nothing
    /// is asked of AWS for this.
    pub fn promotion_problem(&self, whole: bool) -> Option<String> {
        let comparison = self.comparison.as_ref()?;
        if whole {
            return (comparison.left.text() == comparison.right.text()).then(|| {
                String::from("Both values are the same already. There is nothing to promote.")
            });
        }
        if let Body::Lines { .. } = comparison.body {
            return Some(String::from(
                "These values have no keys to promote one by one. Press P to promote the whole value.",
            ));
        }
        if !comparison.ticked_keys().is_empty() {
            return None;
        }
        Some(if comparison.promotable_count() == 0 {
            format!(
                "There is nothing to promote: no key differs or is only {}.",
                comparison.source_word()
            )
        } else {
            String::from(
                "No key is ticked. Tick the keys to promote with Space (a ticks all), then press p.",
            )
        })
    }

    /// Reads the source side again before a promotion. The view shows it as
    /// it was when the view was opened, and a colleague can have saved since.
    ///
    /// False when it changed, or could not be read: the view is then read
    /// again, a message says so, and nothing goes to the review. The ticks
    /// may no longer mean what the user saw.
    async fn source_is_as_shown(&mut self) -> bool {
        let Some(comparison) = self.comparison.as_ref() else {
            return false;
        };
        let service = comparison.service;
        let (here, shown) = comparison.source();
        let (here, shown) = (here.clone(), shown.clone());
        let fresh = match read_found(&here, service).await {
            Ok(fresh) => fresh,
            Err(reason) => {
                self.set_error(format!("{reason} Nothing was promoted."));
                return false;
            }
        };
        if fresh.text() == shown.text() && fresh.version_label() == shown.version_label() {
            return true;
        }

        let versions = format!(
            "version {} to {}",
            shown.version_label(),
            fresh.version_label()
        );
        let changed = format!(
            "`{}` changed since this view read it ({versions}). Nothing was promoted.",
            here.name
        );
        match self.reread_view().await {
            Ok(reread) => {
                let dropped = reread
                    .and_then(|reread| reread.dropped_text())
                    .map_or(String::new(), |dropped| format!(" {dropped}"));
                self.set_error(format!(
                    "{changed} The view shows the new values now.{dropped} Look again, then promote."
                ));
            }
            Err(reason) => self.set_error(format!(
                "{changed} The view could not be read again, so it shows the old values: press r. {reason}"
            )),
        }
        false
    }

    /// `p` in the compare view: the ticked keys of this side go into the
    /// text of the other side, and that change goes to the review box.
    /// Every other byte of the other text stays as it is.
    pub async fn promote_keys(&mut self) {
        if self.refuse_write() {
            return;
        }
        if let Some(problem) = self.promotion_problem(false) {
            self.set_error(problem);
            return;
        }
        if !self.source_is_as_shown().await {
            return;
        }
        let Some(comparison) = self.comparison.as_ref() else {
            return;
        };
        let keys = comparison.ticked_keys();
        let ((from, source), (into, target)) = (comparison.source(), comparison.target());
        let new_text = match pairs::apply_keys(target.text(), source.text(), &keys) {
            Ok(text) => text,
            Err(reason) => {
                self.set_error(format!("{reason} Nothing was promoted."));
                return;
            }
        };
        let count = keys_text(keys.len());
        let label = format!("Promote {count} from {}", from.name);
        let done = format!("Promoted {count} into `{}`.", into.name);
        self.review_promotion(new_text, label, done, vec![]);
    }

    /// `P` in the compare view: the other side gets the whole value of this
    /// side as it is, after the review box.
    pub async fn promote_whole(&mut self) {
        if self.refuse_write() {
            return;
        }
        if let Some(problem) = self.promotion_problem(true) {
            self.set_error(problem);
            return;
        }
        if !self.source_is_as_shown().await {
            return;
        }
        let Some(comparison) = self.comparison.as_ref() else {
            return;
        };
        let ((from, source), (into, _)) = (comparison.source(), comparison.target());
        let new_text = source.text().to_string();

        // What `p` never does: a key that only the target has goes.
        let only_target = match comparison.direction {
            Direction::ToThere => Status::OnlyRight,
            Direction::ToHere => Status::OnlyLeft,
        };
        let mut notes = vec![];
        let only_there: Vec<&str> = match &comparison.body {
            Body::Keys(rows) => rows
                .iter()
                .filter(|row| row.status == only_target)
                .map(|row| row.key.as_str())
                .collect(),
            Body::Lines { .. } => vec![],
        };
        if !only_there.is_empty() {
            let which = keys_text(only_there.len());
            let has = if only_there.len() == 1 { "it" } else { "them" };
            let mut names = only_there
                .iter()
                .take(KEYS_NAMED)
                .copied()
                .collect::<Vec<_>>()
                .join(", ");
            if only_there.len() > KEYS_NAMED {
                names.push_str(", …");
            }
            notes.push(format!(
                "This removes {which} that only `{}` has ({names}): {} side does not have {has}.",
                into.name,
                match comparison.direction {
                    Direction::ToThere => "this",
                    Direction::ToHere => "the other",
                }
            ));
        }
        if !comparison.ticked.is_empty() {
            notes.push(String::from("The ticks are not used."));
        }

        let label = format!("Replace the whole value with {}", from.name);
        let done = format!("Promoted the whole value into `{}`.", into.name);
        self.review_promotion(new_text, label, done, notes);
    }

    /// Opens the review box for a new text of the other side. The save
    /// starts from what the view read there, so the version check finds a
    /// change that a colleague made since, and the settings of the other
    /// item stay its own.
    fn review_promotion(
        &mut self,
        new_text: String,
        label: String,
        done: String,
        mut notes: Vec<String>,
    ) {
        let Some(comparison) = self.comparison.as_ref() else {
            return;
        };
        let service = comparison.service;
        // `there` is where it writes: the twin, or the selected item when
        // the direction was turned around.
        let ((from_place, from), (there, current)) = (comparison.source(), comparison.target());
        let (there, current) = (there.clone(), current.clone());
        let hidden = comparison.hidden();

        // Where it writes comes first: a note that is too long loses its
        // end, not its start.
        if let Some(profile) = &there.profile {
            notes.insert(
                0,
                format!(
                    "This writes into the profile {profile} ({}).",
                    there.account_and_region()
                ),
            );
        } else if let Some(profile) = &from_place.profile {
            // Turned around: the two names can be the same, so the box
            // says which of the two it writes.
            notes.insert(
                0,
                format!(
                    "This writes into this account. The value comes from the profile {profile} ({}).",
                    from_place.account_and_region()
                ),
            );
        }
        // A value that is encrypted here must not end up readable there
        // without a word.
        if let (
            Current::Parameter { current: from, .. },
            Current::Parameter { current: into, .. },
        ) = (from, &current)
        {
            if from.ps_type == ParameterType::SecureString
                && into.ps_type != ParameterType::SecureString
            {
                notes.push(format!(
                    "`{}` is a SecureString, but `{}` is not: there the value is stored without encryption.",
                    from_place.name, there.name
                ));
            }
        }

        self.open_review(SaveInput {
            name: there.name.clone(),
            current,
            new_text,
            new_description: None,
            label,
            writer: there.writer(service),
            production: there.production,
            // An item of this account is in the list on screen.
            on_screen: there.profile.is_none(),
        });
        if let Some(review) = self.review.as_mut() {
            review.note = (!notes.is_empty()).then(|| notes.join(" "));
            review.saved = Some(done);
            // What the view showed as dots stays dots in the box.
            review.values_hidden = hidden.then_some(true);
        }
    }

    /// `y` in the compare view: copies the value that this side has for
    /// the selected key, or the whole value when there are no keys.
    pub fn copy_compared_value(&mut self) {
        let Some(comparison) = self.comparison.as_ref() else {
            return;
        };
        if comparison.hidden() {
            self.set_error("The values are hidden. Press v to show them, then y to copy.");
            return;
        }
        let name = comparison.here.name.clone();
        if let Body::Lines { .. } = comparison.body {
            let text = comparison.left.text().to_string();
            self.copy_named(&text, &format!("the value of `{name}`"));
            return;
        }
        let Some(row) = comparison.selected_row().cloned() else {
            return;
        };
        match row.left {
            Some(value) => self.copy_named(&value, &format!("{} of `{name}`", row.key)),
            None => self.set_error(format!(
                "`{name}` has no key {}. Nothing was copied.",
                row.key
            )),
        }
    }
}

/// A pretend AWS account, for tests.
#[cfg(test)]
pub mod fake {
    use super::*;
    use crate::app::{history::HistoryEntry, save::fake::FakeAws};

    #[derive(Debug, Default)]
    pub struct State {
        /// The account id that the pretend STS answers.
        pub id: String,
        pub items: HashMap<String, Read>,
        /// What every call answers in place of the truth.
        pub failure: Option<String>,
        /// Every call, in order: "read NAME", "who".
        pub calls: Vec<String>,
        /// Where a save into this account is written.
        pub writer: FakeAws,
        /// The item that `writer` holds: reading it gives what was written.
        pub written: Option<String>,
        /// Stored versions of secrets, by name and version id.
        pub versions: HashMap<(String, String), String>,
        /// What the history of an item answers, newest first.
        pub histories: HashMap<String, Vec<HistoryEntry>>,
    }

    #[derive(Debug, Clone, Default)]
    pub struct FakeAccount(pub Arc<Mutex<State>>);

    impl FakeAccount {
        pub fn new(id: &str) -> Self {
            let fake = Self::default();
            fake.0.lock().unwrap().id = id.to_string();
            fake
        }

        /// Puts a parameter with this value in the account.
        pub fn with(self, name: &str, value: &str) -> Self {
            self.put(
                name,
                Read::Found(Current::Parameter {
                    current: crate::app::save::fake::parameter(name, value, 1),
                    exists: true,
                }),
            );
            self
        }

        /// Puts a secret with this value in the account.
        pub fn with_secret(self, name: &str, value: &str) -> Self {
            self.put(
                name,
                Read::Found(Current::Secret {
                    text: value.to_string(),
                    version_id: Some(String::from("1")),
                    description: String::from("made for a test"),
                    exists: true,
                }),
            );
            self
        }

        pub fn put(&self, name: &str, read: Read) {
            self.0.lock().unwrap().items.insert(name.to_string(), read);
        }

        pub fn fail(&self, reason: Option<&str>) {
            self.0.lock().unwrap().failure = reason.map(str::to_string);
        }

        pub fn calls(&self) -> Vec<String> {
            self.0.lock().unwrap().calls.clone()
        }

        pub fn writer(&self) -> FakeAws {
            self.0.lock().unwrap().writer.clone()
        }

        /// From here on the pretend AWS that takes the writes holds the
        /// item `name`, and reading `name` gives what it holds. So a save
        /// can be checked, written and read back.
        pub fn takes_writes_for(&self, name: &str) {
            let mut state = self.0.lock().unwrap();
            let (text, version) = match state.items.get(name) {
                Some(Read::Found(current)) => (
                    current.text().to_string(),
                    match current {
                        Current::Parameter { current, .. } => current.version,
                        Current::Secret { version_id, .. } => version_id
                            .as_deref()
                            .and_then(|id| id.parse().ok())
                            .unwrap_or(1),
                    },
                ),
                _ => panic!("the pretend account has no readable item {name}"),
            };
            state.writer = FakeAws::holding(&text, version);
            state.written = Some(name.to_string());
        }

        /// Puts an older version of a secret in the account.
        pub fn with_version(self, name: &str, version_id: &str, text: &str) -> Self {
            self.0
                .lock()
                .unwrap()
                .versions
                .insert((name.to_string(), version_id.to_string()), text.to_string());
            self
        }

        /// Gives the item `name` these stored versions, newest first.
        pub fn with_history(self, name: &str, entries: Vec<HistoryEntry>) -> Self {
            self.0
                .lock()
                .unwrap()
                .histories
                .insert(name.to_string(), entries);
            self
        }

        /// The stored versions of `name`. A version that was written since
        /// `takes_writes_for` is on top, as the current one.
        pub fn history(&self, name: &str) -> Result<Vec<HistoryEntry>, String> {
            let mut state = self.0.lock().unwrap();
            state.calls.push(format!("history {name}"));
            if let Some(reason) = &state.failure {
                return Err(reason.clone());
            }
            let mut entries = state.histories.get(name).cloned().unwrap_or_default();
            let written = state
                .writer
                .item()
                .filter(|_| state.written.as_deref() == Some(name) && state.writer.writes() > 0);
            if let Some(item) = written {
                for entry in &mut entries {
                    entry.is_current = false;
                }
                entries.insert(
                    0,
                    HistoryEntry {
                        label: format!("v{}", item.version),
                        id: item.version.to_string(),
                        date: String::new(),
                        user: None,
                        tags: vec![],
                        is_current: true,
                        details: vec![],
                        value: Ok(item.text),
                    },
                );
            }
            Ok(entries)
        }

        pub fn version(&self, name: &str, version_id: &str) -> Result<Option<String>, String> {
            let mut state = self.0.lock().unwrap();
            state.calls.push(format!("version {version_id} of {name}"));
            if let Some(reason) = &state.failure {
                return Err(reason.clone());
            }
            Ok(state
                .versions
                .get(&(name.to_string(), version_id.to_string()))
                .cloned())
        }

        pub fn read(&self, name: &str) -> Result<Read, String> {
            let mut state = self.0.lock().unwrap();
            state.calls.push(format!("read {name}"));
            if let Some(reason) = &state.failure {
                return Err(reason.clone());
            }
            let read = state.items.get(name).cloned().unwrap_or(Read::Missing);
            if state.written.as_deref() != Some(name) {
                return Ok(read);
            }
            // What the writes made of it.
            let Some(item) = state.writer.item() else {
                return Ok(Read::Missing);
            };
            Ok(match read {
                Read::Found(Current::Parameter { current, .. }) => {
                    Read::Found(Current::Parameter {
                        current: CurrentParameter {
                            value: item.text,
                            version: item.version,
                            ..current
                        },
                        exists: true,
                    })
                }
                Read::Found(Current::Secret { description, .. }) => Read::Found(Current::Secret {
                    text: item.text,
                    version_id: Some(item.version.to_string()),
                    description,
                    exists: true,
                }),
                other => other,
            })
        }

        pub fn account_id(&self) -> Result<String, String> {
            let mut state = self.0.lock().unwrap();
            state.calls.push(String::from("who"));
            match &state.failure {
                Some(reason) => Err(reason.clone()),
                None => Ok(state.id.clone()),
            }
        }
    }

    /// A compare view of two items of one pretend account, `/dev/shop/env`
    /// and `/prod/shop/env`, with these values.
    pub fn comparison(service: Service, left: &str, right: &str) -> Comparison {
        let account = FakeAccount::new("123456789012");
        let current = |name: &str, text: &str| match service {
            Service::ParameterStore => Current::Parameter {
                current: crate::app::save::fake::parameter(name, text, 1),
                exists: true,
            },
            Service::SecretsManager => Current::Secret {
                text: text.to_string(),
                version_id: Some(String::from("1")),
                description: String::new(),
                exists: true,
            },
        };
        let place = |name: &str| Place {
            name: name.to_string(),
            profile: None,
            account: Some(String::from("123456789012")),
            region: None,
            production: session::is_production(name, None, false),
            access: Access::Fake(account.clone()),
        };
        let (here, there) = ("/dev/shop/env", "/prod/shop/env");
        account.put(here, Read::Found(current(here, left)));
        account.put(there, Read::Found(current(there, right)));
        Comparison::new(
            service,
            place(here),
            place(there),
            current(here, left),
            current(there, right),
        )
    }

    /// Gives `app` a pretend account of its own and one behind the profile
    /// `demo-prod`, and says who is signed in.
    pub fn two_accounts(app: &mut App, here: &FakeAccount, there: &FakeAccount) {
        app.accounts.here = Some(Access::Fake(here.clone()));
        app.accounts.others.insert(
            String::from("demo-prod"),
            Account {
                access: Access::Fake(there.clone()),
                id: None,
                region: None,
            },
        );
        app.session.identity = Identity::Known {
            account: here.0.lock().unwrap().id.clone(),
            arn: String::from("arn:aws:sts::123456789012:assumed-role/DemoAdmin/demo.user"),
        };
    }
}

#[cfg(test)]
mod tests {
    use aws_sdk_ssm::types::ParameterType;

    use super::fake::{two_accounts, FakeAccount};
    use super::*;
    use crate::app::{aws::READ_ONLY, clipboard::COPIED, secrets::SecretEntry, Args};

    const DEV: &str = "APP_ENV=dev\nDB_HOST=db.dev.example.com\nNEW_FLAG=true\nREGION=us-east-1";
    const PROD: &str =
        "APP_ENV=prod\nDB_HOST=db.prod.example.com\nREGION=us-east-1\nREPLICA=db2.example.com";

    /// Parameter Store with these names on screen, the first one selected,
    /// and the two pretend accounts behind it.
    fn app_with(names: &[&str], here: &FakeAccount, there: &FakeAccount) -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = names.iter().map(|name| name.to_string()).collect();
        app.set_ps_list();
        app.list_select(0);
        two_accounts(&mut app, here, there);
        app
    }

    /// One account with `/dev/shop/env` and `/prod/shop/env`, and the box
    /// open on the first of them.
    fn one_account() -> (App, FakeAccount) {
        let here = FakeAccount::new("123456789012")
            .with("/dev/shop/env", DEV)
            .with("/prod/shop/env", PROD);
        let there = FakeAccount::new("210987654321");
        let mut app = app_with(&["/dev/shop/env", "/prod/shop/env"], &here, &there);
        app.open_compare(vec![]);
        (app, here)
    }

    /// The product whose environments are accounts: `/ledger/env` here and
    /// behind the profile `demo-prod`, and the box open with that profile.
    fn two_account_box() -> (App, FakeAccount, FakeAccount) {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        let there = FakeAccount::new("210987654321").with("/ledger/env", PROD);
        let mut app = app_with(&["/ledger/env"], &here, &there);
        app.open_compare(vec![String::from("demo-prod")]);
        assert!(app.compare.as_mut().unwrap().next_account());
        (app, here, there)
    }

    fn message(app: &App) -> Option<&str> {
        app.status.as_ref().map(|status| status.text.as_str())
    }

    fn set_name(app: &mut App, name: &str) {
        app.compare.as_mut().unwrap().input = UserInput::with_text(name);
    }

    /// Lets the question that a tick started finish, and takes it in.
    async fn answer_arrives(app: &mut App) {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        app.tick();
    }

    fn keys_of(comparison: &Comparison) -> Vec<(&str, Status)> {
        comparison
            .visible_rows()
            .iter()
            .map(|row| (row.key.as_str(), row.status))
            .collect()
    }

    #[test]
    fn the_box_starts_with_the_twin_in_the_next_environment_of_this_account() {
        let (app, _) = one_account();
        let compare = app.compare.as_ref().unwrap();
        assert_eq!(compare.source, "/dev/shop/env");
        assert_eq!(compare.name(), "/qa/shop/env");
        assert_eq!(compare.profile(), None);
        assert_eq!(compare.input.character_index, "/qa/shop/env".len());
    }

    #[test]
    fn nothing_opens_without_a_selected_item() {
        let mut app = App::new(Args::default());
        app.open_compare(vec![]);
        assert!(app.compare.is_none());
        assert_eq!(message(&app), Some("Select an item to compare first."));
    }

    #[test]
    fn tab_moves_the_name_on_through_the_environments() {
        let (mut app, _) = one_account();
        let compare = app.compare.as_mut().unwrap();
        assert!(compare.cycle_environment());
        assert_eq!(compare.name(), "/uat/shop/env");
        assert!(compare.cycle_environment());
        assert_eq!(compare.name(), "/prod/shop/env");
        // Back at the item itself: that is refused.
        assert!(compare.cycle_environment());
        assert!(compare.problem().unwrap().contains("the same item"));

        compare.input = UserInput::with_text("/my-app/config");
        assert!(!compare.cycle_environment());
    }

    #[test]
    fn a_name_without_an_environment_starts_as_the_same_name() {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        let there = FakeAccount::new("210987654321");
        let mut app = app_with(&["/ledger/env"], &here, &there);
        app.open_compare(vec![String::from("demo-prod")]);
        assert_eq!(app.compare.as_ref().unwrap().name(), "/ledger/env");
        // The same name in the same account is refused...
        assert_eq!(
            app.compare_verdict(),
            Some(Verdict::Refused(String::from(
                "That is the same item. Change the name, or the account with Ctrl-p."
            )))
        );
        // ...and it is what is wanted in another account.
        app.compare.as_mut().unwrap().next_account();
        assert_eq!(app.compare_verdict(), Some(Verdict::Asking));
    }

    #[test]
    fn an_empty_name_is_refused() {
        let (mut app, _) = one_account();
        for name in ["", "  ", "/"] {
            set_name(&mut app, name);
            assert_eq!(
                app.compare_verdict(),
                Some(Verdict::Refused(String::from(
                    "Enter the name of the item to compare with."
                )))
            );
        }
    }

    #[test]
    fn ctrl_p_goes_through_the_other_profiles_and_back_to_this_account() {
        let (mut app, _) = one_account();
        // Without another profile there is nothing to move to.
        assert!(!app.compare.as_mut().unwrap().next_account());

        app.session.profile = Some(String::from("demo"));
        app.open_compare(["default", "demo", "demo-prod"].map(String::from).to_vec());
        let compare = app.compare.as_mut().unwrap();
        // The profile of this session is "this account".
        assert_eq!(compare.profiles, ["default", "demo-prod"]);
        assert_eq!(compare.profile(), None);
        assert!(compare.next_account());
        assert_eq!(compare.profile(), Some("default"));
        compare.next_account();
        assert_eq!(compare.profile(), Some("demo-prod"));
        compare.next_account();
        assert_eq!(compare.profile(), None);
    }

    #[test]
    fn in_this_account_the_list_on_screen_says_whether_the_item_exists() {
        let (mut app, here) = one_account();
        set_name(&mut app, "/prod/shop/env");
        assert_eq!(app.compare_verdict(), Some(Verdict::Exists));
        set_name(&mut app, "/uat/shop/env");
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));
        // Nobody was asked for that.
        app.tick();
        assert!(here.calls().is_empty());
        assert!(!app.compare_waiting());
    }

    #[tokio::test]
    async fn another_account_is_asked_after_a_pause_and_once_for_a_name() {
        let (mut app, here, there) = two_account_box();
        assert_eq!(app.compare_verdict(), Some(Verdict::Asking));
        assert!(app.compare_waiting());

        // The name has just changed: AWS is not asked yet.
        app.tick();
        answer_arrives(&mut app).await;
        assert!(there.calls().is_empty());

        app.compare.as_mut().unwrap().changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        assert_eq!(app.compare_verdict(), Some(Verdict::Exists));
        assert_eq!(there.calls(), ["who", "read /ledger/env"]);
        assert_eq!(app.account_id_of("demo-prod"), Some("210987654321"));
        assert!(!app.compare_waiting());

        // An answer that stands is not asked for again.
        for _ in 0..3 {
            app.tick();
            answer_arrives(&mut app).await;
        }
        assert_eq!(there.calls().len(), 2);
        // The account of this session was never asked.
        assert!(here.calls().is_empty());
    }

    #[tokio::test]
    async fn each_key_starts_the_pause_again_and_the_account_is_asked_who_it_is_once() {
        let (mut app, _, there) = two_account_box();
        app.compare.as_mut().unwrap().changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;

        // Three keys in a row: no question in between.
        for name in ["/ledger/e", "/ledger/", "/ledger/flags"] {
            set_name(&mut app, name);
            app.compare.as_mut().unwrap().touched();
            app.tick();
            answer_arrives(&mut app).await;
            assert_eq!(app.compare_verdict(), Some(Verdict::Asking));
        }
        assert_eq!(there.calls().len(), 2);

        app.compare.as_mut().unwrap().changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));
        // The clients and the account id of the profile were kept.
        assert_eq!(
            there.calls(),
            ["who", "read /ledger/env", "read /ledger/flags"]
        );
    }

    #[tokio::test]
    async fn what_the_other_account_answers_in_place_of_yes_or_no_is_shown() {
        let (mut app, _, there) = two_account_box();
        there.fail(Some(
            "Your AWS login has expired. Sign in again (with SSO: aws sso login --profile demo-prod), then press r. ExpiredTokenException: expired",
        ));
        app.compare.as_mut().unwrap().changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        let Some(Verdict::Problem(reason)) = app.compare_verdict() else {
            panic!("{:?}", app.compare_verdict());
        };
        assert!(reason.contains("aws sso login --profile demo-prod"));
        assert_eq!(app.account_id_of("demo-prod"), None);

        // The next key forgets the failure, and the account is asked again.
        there.fail(None);
        app.compare.as_mut().unwrap().touched();
        assert_eq!(app.compare_verdict(), Some(Verdict::Asking));
        app.compare.as_mut().unwrap().changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        assert_eq!(app.compare_verdict(), Some(Verdict::Exists));
        assert_eq!(app.account_id_of("demo-prod"), Some("210987654321"));

        // Enter says the same and opens nothing.
        there.fail(Some(
            "Your AWS login has expired. Sign in again (with SSO: aws sso login --profile demo-prod), then try again. ExpiredTokenException: expired",
        ));
        app.confirm_compare().await;
        assert!(app.comparison.is_none() && app.compare.is_some());
        let text = message(&app).unwrap();
        assert!(text.starts_with("Could not read `/ledger/env` in the profile demo-prod. "));
        assert!(text.contains("--profile demo-prod"));
    }

    #[test]
    fn an_error_of_another_profile_names_that_profile() {
        use aws_sdk_ssm::{
            error::{ErrorMetadata, SdkError},
            operation::get_parameter::GetParameterError,
        };
        let expired: SdkError<GetParameterError, ()> = SdkError::service_error(
            GetParameterError::generic(
                ErrorMetadata::builder()
                    .code("ExpiredTokenException")
                    .message("The security token included in the request is expired")
                    .build(),
            ),
            (),
        );
        let text = aws_error(&expired, Some("demo-prod"));
        assert!(
            text.contains("aws sso login --profile demo-prod), then try again."),
            "{text}"
        );
        // Without another profile it is the text of this session.
        let text = error_text_for(&expired, None);
        assert!(text.starts_with("Your AWS login has expired."));
        assert!(!text.contains("demo-prod"));
    }

    #[tokio::test]
    async fn enter_reads_both_fresh_and_groups_the_keys() {
        let (mut app, here) = one_account();
        set_name(&mut app, "/prod/shop/env");
        // What the list had in memory does not count: AWS is read.
        here.put(
            "/dev/shop/env",
            Read::Found(Current::Parameter {
                current: crate::app::save::fake::parameter("/dev/shop/env", DEV, 7),
                exists: true,
            }),
        );
        app.confirm_compare().await;

        assert!(app.compare.is_none());
        let comparison = app.comparison.as_ref().unwrap();
        assert_eq!(here.calls(), ["read /prod/shop/env", "read /dev/shop/env"]);
        assert_eq!(
            keys_of(comparison),
            [
                ("APP_ENV", Status::Different),
                ("DB_HOST", Status::Different),
                ("NEW_FLAG", Status::OnlyLeft),
                ("REPLICA", Status::OnlyRight),
            ]
        );
        assert_eq!(
            comparison.summary(),
            "2 different · 1 only here · 1 only there · 1 same"
        );
        assert_eq!(comparison.left.version_label(), "7");
        assert_eq!(comparison.here.name, "/dev/shop/env");
        assert_eq!(comparison.there.name, "/prod/shop/env");
        // One account: no account is named, and only the name says PROD.
        assert!(!comparison.accounts_differ());
        assert!(!comparison.here.production && comparison.there.production);
        assert!(comparison.there.profile.is_none());
    }

    #[tokio::test]
    async fn the_same_rows_come_last_and_only_when_asked_for() {
        let (mut app, _) = one_account();
        set_name(&mut app, "/prod/shop/env");
        app.confirm_compare().await;
        let comparison = app.comparison.as_mut().unwrap();
        assert_eq!(comparison.visible_rows().len(), 4);

        comparison.toggle_same();
        assert_eq!(keys_of(comparison).last(), Some(&("REGION", Status::Same)));
        comparison.to_end();
        assert_eq!(comparison.selected, 4);
        assert_eq!(comparison.selected_row().unwrap().key, "REGION");

        // Hidden again: the selection goes back onto a row on screen.
        comparison.toggle_same();
        assert_eq!(comparison.selected, 3);
        comparison.to_start();
        assert_eq!(comparison.selected, 0);
        comparison.move_by(-1);
        assert_eq!(comparison.selected, 0);
        comparison.page(true);
        assert_eq!(comparison.selected, 3);
        comparison.page(false);
        assert_eq!(comparison.selected, 0);
    }

    #[tokio::test]
    async fn across_two_accounts_each_side_has_its_account_and_its_own_production() {
        let (mut app, here, there) = two_account_box();
        // Enter before the pause is over: the account is asked now.
        app.confirm_compare().await;

        let comparison = app.comparison.as_ref().unwrap();
        assert_eq!(comparison.here.account.as_deref(), Some("123456789012"));
        assert_eq!(comparison.there.account.as_deref(), Some("210987654321"));
        assert_eq!(comparison.there.profile.as_deref(), Some("demo-prod"));
        assert!(comparison.accounts_differ());
        // The profile of the other side makes it production, whatever its
        // name says.
        assert!(!comparison.here.production && comparison.there.production);
        assert_eq!(comparison.here.account_text(true), "account 123456789012");
        assert_eq!(
            comparison.there.account_text(true),
            "account 210987654321 · profile demo-prod"
        );
        assert_eq!(here.calls(), ["read /ledger/env"]);
        assert_eq!(there.calls(), ["who", "read /ledger/env"]);

        // The clients of the profile are kept: the next comparison does
        // not ask again who that is.
        app.comparison = None;
        app.open_compare(vec![String::from("demo-prod")]);
        app.compare.as_mut().unwrap().next_account();
        app.confirm_compare().await;
        assert!(app.comparison.is_some());
        assert_eq!(
            there.calls(),
            ["who", "read /ledger/env", "read /ledger/env"]
        );
    }

    #[tokio::test]
    async fn the_option_prod_of_this_session_does_not_mark_the_other_account() {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        let there = FakeAccount::new("210987654321").with("/ledger/env", PROD);
        let mut app = app_with(&["/ledger/env"], &here, &there);
        app.session.prod = true;
        app.accounts.others.insert(
            String::from("demo-dev"),
            Account {
                access: Access::Fake(there.clone()),
                id: None,
                region: None,
            },
        );
        app.open_compare(vec![String::from("demo-dev")]);
        app.compare.as_mut().unwrap().next_account();
        app.confirm_compare().await;
        let comparison = app.comparison.as_ref().unwrap();
        assert!(comparison.here.production);
        assert!(!comparison.there.production);
    }

    #[tokio::test]
    async fn a_profile_that_leads_to_this_same_account_is_refused_for_the_same_name() {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        // The other profile is the same account.
        let mut app = app_with(&["/ledger/env"], &here, &here.clone());
        app.open_compare(vec![String::from("demo-prod")]);
        app.compare.as_mut().unwrap().next_account();
        app.confirm_compare().await;
        assert!(app.comparison.is_none());
        assert_eq!(
            message(&app),
            Some("That is the same item: the profile demo-prod is this same account.")
        );
        // From now on the box says so while typing.
        assert_eq!(
            app.compare_verdict(),
            Some(Verdict::Refused(String::from(
                "That is the same item: the profile demo-prod is this same account."
            )))
        );
        // Another name is looked for in the list on screen, as for this
        // account: nothing more is asked of the profile.
        set_name(&mut app, "/ledger/other");
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));
        assert_eq!(app.compare_same_account(), Some("demo-prod"));
        assert!(!app.compare_waiting());
    }

    #[tokio::test]
    async fn a_profile_that_is_this_same_account_is_treated_as_this_account() {
        let here = FakeAccount::new("123456789012")
            .with("/dev/shop/env", DEV)
            .with("/qa/shop/env", PROD);
        here.takes_writes_for("/qa/shop/env");
        // The profile `demo-prod` reaches the very same account.
        let mut app = app_with(&["/dev/shop/env", "/qa/shop/env"], &here, &here.clone());
        // Everything is production in this session; the name of the
        // profile must not decide in its place.
        app.session.prod = true;
        app.open_compare(vec![String::from("demo-prod")]);
        app.compare.as_mut().unwrap().next_account();
        app.confirm_compare().await;

        assert_eq!(
            message(&app),
            Some("The profile demo-prod is this same account.")
        );
        let comparison = app.comparison.as_ref().unwrap();
        assert_eq!(comparison.there.profile, None);
        assert!(!comparison.accounts_differ());
        assert!(comparison.there.production && comparison.here.production);

        view(&mut app).tick_all();
        app.promote_keys().await;
        let review = app.review.as_ref().unwrap();
        // A save into this account: the list on screen takes it in, the
        // name must be typed, and no other profile is named.
        assert!(review.input.on_screen && review.needs_name());
        assert_eq!(review.input.writer.other_profile, None);
        assert_eq!(review.note, None);
    }

    /// A profile of the same account id as this session, but in the region
    /// eu-west-1 while the session works in us-east-1. Both have an item
    /// of the same name; the box is open with that profile.
    fn same_account_other_region() -> (App, FakeAccount, FakeAccount) {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        let there = FakeAccount::new("123456789012").with("/ledger/env", PROD);
        let mut app = app_with(&["/ledger/env"], &here, &there);
        app.session.region = Some(String::from("us-east-1"));
        app.accounts.others.get_mut("demo-prod").unwrap().region = Some(String::from("eu-west-1"));
        app.open_compare(vec![String::from("demo-prod")]);
        assert!(app.compare.as_mut().unwrap().next_account());
        (app, here, there)
    }

    #[tokio::test]
    async fn a_profile_of_this_account_in_another_region_is_another_place() {
        let (mut app, here, there) = same_account_other_region();
        there.takes_writes_for("/ledger/env");
        app.confirm_compare().await;

        // The same name there is another item: it is compared, not refused.
        assert_eq!(message(&app), None);
        assert_eq!(app.compare_same_account(), None);
        let comparison = app.comparison.as_ref().unwrap();
        assert_eq!(comparison.there.profile.as_deref(), Some("demo-prod"));
        assert_eq!(comparison.there.region.as_deref(), Some("eu-west-1"));
        assert!(comparison.accounts_differ());
        // It was read through the clients of the profile.
        assert!(!there.calls().is_empty());

        view(&mut app).tick_all();
        app.promote_keys().await;
        let review = app.review.as_ref().unwrap();
        // The save goes through the profile, says where it writes, and
        // does not touch the list on screen.
        assert_eq!(
            review.input.writer.other_profile.as_deref(),
            Some("demo-prod")
        );
        assert!(!review.input.on_screen);
        assert_eq!(
            review.note.as_deref(),
            Some(
                "This writes into the profile demo-prod (account 123456789012, region eu-west-1)."
            )
        );
        // The profile is called production, so the name is typed.
        assert!(review.needs_name());
        app.review.as_mut().unwrap().typed = UserInput::with_text("/ledger/env");
        app.confirm_review().await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        // Nothing was written with the clients of this session.
        assert_eq!(here.writer().writes(), 0);
        assert_eq!(there.writer().writes(), 1);
        assert!(there
            .writer()
            .item()
            .unwrap()
            .text
            .contains("NEW_FLAG=true"));
    }

    #[tokio::test]
    async fn a_copy_for_this_account_in_another_region_is_created_there() {
        let (mut app, here, there) = same_account_other_region();
        // Once AWS said which account the profile is, the box asks it
        // about a name; the list on screen does not answer for it.
        app.confirm_compare().await;
        app.comparison = None;
        app.open_compare(vec![String::from("demo-prod")]);
        assert!(app.compare.as_mut().unwrap().next_account());
        set_name(&mut app, "/ledger/new");
        assert_eq!(app.compare_verdict(), Some(Verdict::Asking));
        app.compare.as_mut().unwrap().changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));

        app.confirm_compare().await;
        let review = app.review.as_ref().unwrap();
        assert_eq!(
            review.input.writer.other_profile.as_deref(),
            Some("demo-prod")
        );
        assert!(!review.input.on_screen);
        assert_eq!(
            review.note.as_deref(),
            Some("This creates it in the profile demo-prod (account 123456789012, region eu-west-1).")
        );
        let _ = (here, there);
    }

    #[tokio::test]
    async fn without_an_answer_of_sts_nothing_of_the_other_profile_is_opened() {
        let (mut app, _here, there) = two_account_box();
        there.fail(Some("no route to host"));
        app.confirm_compare().await;
        assert!(app.comparison.is_none() && app.review.is_none());
        assert_eq!(
            message(&app),
            Some("AWS did not say which account the profile demo-prod is. no route to host. Nothing was read.")
        );
        // Only the question to STS was asked: the item was not read.
        assert_eq!(there.calls(), ["who"]);

        // The box says the same reason, not whether the item exists.
        set_name(&mut app, "/ledger/other");
        app.compare.as_mut().unwrap().changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        assert_eq!(
            app.compare_verdict(),
            Some(Verdict::Problem(String::from(
                "AWS did not say which account the profile demo-prod is. no route to host."
            )))
        );
        assert_eq!(there.calls(), ["who", "who"]);
    }

    #[test]
    fn a_reason_that_names_the_profile_stands_alone() {
        assert_eq!(
            unknown_account("shop-prod", "The profile shop-prod is not signed in. Run: aws sso login --profile shop-prod, then try again."),
            "The profile shop-prod is not signed in. Run: aws sso login --profile shop-prod, then try again."
        );
        assert_eq!(
            unknown_account("shop-prod", "timed out"),
            "AWS did not say which account the profile shop-prod is. timed out."
        );
    }

    #[tokio::test]
    async fn a_name_that_aws_refuses_is_not_offered_as_a_copy() {
        let (mut app, here) = one_account();
        // A character that no name has: there is nothing to compare with.
        set_name(&mut app, "/dev/shop/env?x");
        assert_eq!(
            app.compare_verdict(),
            Some(Verdict::Refused(String::from(
                "A name can't have `?`. Use letters, digits and . - _ /"
            )))
        );
        // Names that can't be created: no copy is offered.
        for (name, why) in [
            ("/dev/shop/", "A parameter name can't end with /."),
            ("/aws/mine", "A name can't start with aws or ssm."),
        ] {
            set_name(&mut app, name);
            assert_eq!(
                app.compare_verdict(),
                Some(Verdict::Refused(format!(
                    "It does not exist there, and it can't be created. {why}"
                ))),
                "{name}"
            );
            app.confirm_compare().await;
            assert!(app.review.is_none() && app.comparison.is_none(), "{name}");
        }
        // Nothing was asked of AWS for any of them.
        assert!(here.calls().is_empty(), "{:?}", here.calls());

        // Another profile is not asked about a name that no item has.
        let (mut app, _, there) = two_account_box();
        set_name(&mut app, "/ledger/env x");
        assert!(matches!(app.compare_verdict(), Some(Verdict::Refused(_))));
        assert!(!app.compare_waiting());
        app.compare.as_mut().unwrap().changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        assert!(there.calls().is_empty());
    }

    #[tokio::test]
    async fn the_region_of_another_profile_is_kept_and_said_where_it_differs() {
        let (mut app, _, there) = two_account_box();
        app.session.region = Some(String::from("us-east-1"));
        there.takes_writes_for("/ledger/env");
        app.accounts.others.get_mut("demo-prod").unwrap().region = Some(String::from("eu-west-1"));
        assert_eq!(app.region_of("demo-prod"), Some("eu-west-1"));
        app.confirm_compare().await;
        let comparison = app.comparison.as_ref().unwrap();
        assert_eq!(comparison.there.region.as_deref(), Some("eu-west-1"));
        assert_eq!(
            comparison.there.account_text(true),
            "account 210987654321 · eu-west-1 · profile demo-prod"
        );
        assert_eq!(comparison.here.account_text(true), "account 123456789012");

        view(&mut app).tick_all();
        app.promote_keys().await;
        assert_eq!(
            app.review.as_ref().unwrap().note.as_deref(),
            Some(
                "This writes into the profile demo-prod (account 210987654321, region eu-west-1)."
            )
        );

        // The same region as this session is not repeated.
        let (mut app, _, _) = two_account_box();
        app.session.region = Some(String::from("eu-west-1"));
        app.accounts.others.get_mut("demo-prod").unwrap().region = Some(String::from("eu-west-1"));
        app.confirm_compare().await;
        assert_eq!(app.comparison.as_ref().unwrap().there.region, None);
    }

    #[tokio::test]
    async fn values_without_keys_are_compared_by_line_and_the_view_says_why() {
        let here = FakeAccount::new("123456789012")
            .with("/dev/shop/origins", "a.example.com\nb.example.com")
            .with("/qa/shop/origins", "a.example.com\nc.example.com")
            .with("/qa/shop/env", PROD);
        let there = FakeAccount::new("210987654321");
        let names = ["/dev/shop/origins", "/qa/shop/origins", "/qa/shop/env"];
        let mut app = app_with(&names, &here, &there);
        app.open_compare(vec![]);
        assert_eq!(app.compare.as_ref().unwrap().name(), "/qa/shop/origins");
        app.confirm_compare().await;

        let comparison = app.comparison.as_mut().unwrap();
        let Body::Lines { diff, why } = &comparison.body else {
            panic!("{:?}", comparison.body);
        };
        assert_eq!(
            why,
            "Neither value reads as keys and values (a JSON object or KEY=VALUE lines), so the lines are compared."
        );
        assert_eq!(
            diff,
            &[
                DiffLine::Same(String::from("a.example.com")),
                DiffLine::Removed(String::from("b.example.com")),
                DiffLine::Added(String::from("c.example.com")),
            ]
        );
        assert!(comparison.visible_rows().is_empty());
        // The keys of the view scroll the lines, and stop at the end.
        comparison.max_scroll = 2;
        comparison.move_by(5);
        assert_eq!(comparison.scroll, 2);
        // There is no row to show in full.
        comparison.toggle_detail();
        assert_eq!(comparison.detail, None);

        // One side has keys, the other does not: the view names the side.
        app.comparison = None;
        app.open_compare(vec![]);
        set_name(&mut app, "/qa/shop/env");
        app.confirm_compare().await;
        let Body::Lines { why, .. } = &app.comparison.as_ref().unwrap().body else {
            panic!();
        };
        assert!(why.starts_with("The value of `/dev/shop/origins` here does not read as keys"));
    }

    fn secrets_app(here: &FakeAccount, there: &FakeAccount, names: &[&str]) -> App {
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.secrets.set_entries(
            names
                .iter()
                .map(|name| SecretEntry {
                    name: name.to_string(),
                    ..SecretEntry::default()
                })
                .collect(),
        );
        app.secrets.apply_filter("");
        app.list_select(0);
        two_accounts(&mut app, here, there);
        app
    }

    #[tokio::test]
    async fn a_secret_that_may_not_be_read_is_not_compared_and_the_message_says_why() {
        let here = FakeAccount::new("123456789012").with_secret("dev/shop/db", "{\"user\":\"a\"}");
        let there = FakeAccount::new("210987654321");
        let mut app = secrets_app(&here, &there, &["dev/shop/db", "qa/shop/db"]);

        for reason in [
            "`qa/shop/db` is scheduled for deletion, so its value can't be read. Restore it first.",
            "`qa/shop/db` is a binary secret. It can't be compared here.",
        ] {
            here.put("qa/shop/db", Read::Unreadable(reason.to_string()));
            app.open_compare(vec![]);
            app.confirm_compare().await;
            assert_eq!(message(&app), Some(reason));
            assert!(app.comparison.is_none());
            // The box stays, to choose another item.
            assert!(app.compare.is_some());
        }
    }

    #[tokio::test]
    async fn a_secret_is_compared_while_its_values_stay_hidden() {
        let here = FakeAccount::new("123456789012")
            .with_secret("dev/shop/db", "{\"user\":\"shop\",\"password\":\"one\"}")
            .with_secret("qa/shop/db", "{\"user\":\"shop\",\"password\":\"two\"}");
        let there = FakeAccount::new("210987654321");
        let mut app = secrets_app(&here, &there, &["dev/shop/db", "qa/shop/db"]);
        app.open_compare(vec![]);
        app.confirm_compare().await;

        let comparison = app.comparison.as_mut().unwrap();
        assert!(comparison.hidden());
        assert_eq!(keys_of(comparison), [("password", Status::Different)]);

        // A hidden value is not copied.
        app.copy_compared_value();
        assert_eq!(
            message(&app),
            Some("The values are hidden. Press v to show them, then y to copy.")
        );
        COPIED.with(|copied| assert!(copied.borrow().is_empty()));

        app.comparison.as_mut().unwrap().revealed = true;
        app.copy_compared_value();
        COPIED.with(|copied| assert_eq!(*copied.borrow(), ["one"]));
    }

    #[tokio::test]
    async fn y_copies_the_value_that_this_side_has_for_the_selected_key() {
        let (mut app, _) = one_account();
        set_name(&mut app, "/prod/shop/env");
        app.confirm_compare().await;

        app.comparison.as_mut().unwrap().move_by(1);
        app.copy_compared_value();
        assert_eq!(
            message(&app),
            Some("Copied DB_HOST of `/dev/shop/env` to the clipboard.")
        );
        COPIED.with(|copied| assert_eq!(*copied.borrow(), ["db.dev.example.com"]));

        // A key that only the other side has: there is nothing to copy.
        app.comparison.as_mut().unwrap().to_end();
        app.copy_compared_value();
        assert_eq!(
            message(&app),
            Some("`/dev/shop/env` has no key REPLICA. Nothing was copied.")
        );
        COPIED.with(|copied| assert_eq!(copied.borrow().len(), 1));
    }

    #[tokio::test]
    async fn without_keys_y_copies_the_whole_value_of_this_side() {
        let here = FakeAccount::new("123456789012")
            .with("/dev/x", "plain text")
            .with("/qa/x", "other text");
        let mut app = app_with(&["/dev/x", "/qa/x"], &here, &FakeAccount::default());
        app.open_compare(vec![]);
        app.confirm_compare().await;
        app.copy_compared_value();
        COPIED.with(|copied| assert_eq!(*copied.borrow(), ["plain text"]));
    }

    #[tokio::test]
    async fn r_reads_both_again_and_keeps_the_place() {
        let (mut app, here) = one_account();
        set_name(&mut app, "/prod/shop/env");
        app.confirm_compare().await;
        let comparison = app.comparison.as_mut().unwrap();
        comparison.toggle_same();
        comparison.move_by(2);
        assert_eq!(comparison.selected_row().unwrap().key, "NEW_FLAG");

        // A colleague brings production in line for one key.
        here.clone().with(
            "/prod/shop/env",
            "APP_ENV=prod\nDB_HOST=db.dev.example.com\nREGION=us-east-1\nREPLICA=db2.example.com",
        );
        app.reread_comparison().await;
        let comparison = app.comparison.as_ref().unwrap();
        assert_eq!(
            comparison.summary(),
            "1 different · 1 only here · 1 only there · 2 same"
        );
        assert!(comparison.show_same);
        assert_eq!(comparison.selected_row().unwrap().key, "NEW_FLAG");
        assert_eq!(
            message(&app),
            Some("Read both again: 1 different · 1 only here · 1 only there · 2 same.")
        );
    }

    #[tokio::test]
    async fn a_reread_that_fails_keeps_the_view_as_it_was() {
        let (mut app, here) = one_account();
        set_name(&mut app, "/prod/shop/env");
        app.confirm_compare().await;

        here.fail(Some("AWS did not answer in time."));
        app.reread_comparison().await;
        assert_eq!(
            message(&app),
            Some("Could not read `/prod/shop/env`. AWS did not answer in time.")
        );
        assert_eq!(app.comparison.as_ref().unwrap().counts.different, 2);

        here.fail(None);
        here.put("/prod/shop/env", Read::Missing);
        app.reread_comparison().await;
        assert_eq!(
            message(&app),
            Some("`/prod/shop/env` is gone. Press Esc, then C to compare again or to create it.")
        );
        assert!(app.comparison.is_some());
    }

    #[tokio::test]
    async fn an_item_that_is_missing_is_offered_as_a_copy_and_goes_through_the_review() {
        let (mut app, here) = one_account();
        set_name(&mut app, "/uat/shop/env");
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));
        app.confirm_compare().await;

        // Nothing is written yet: the Create box shows the copy.
        assert!(app.compare.is_none() && app.comparison.is_none());
        let review = app.review.as_ref().unwrap();
        assert!(review.creates());
        assert_eq!(review.input.name, "/uat/shop/env");
        assert_eq!(review.input.new_text, DEV);
        assert_eq!(review.input.label, "Copy of /dev/shop/env");
        assert!(review.input.on_screen);
        assert!(!review.input.production);
        assert_eq!(review.note, None);
        assert_eq!(here.writer().writes(), 0);

        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(here.writer().item().unwrap().text, DEV);
        // It joined the list on screen.
        assert!(app.name_exists("/uat/shop/env"));
    }

    #[tokio::test]
    async fn a_copy_takes_the_settings_and_keeps_the_kms_key_only_inside_one_account() {
        let secure = |name: &str| {
            Read::Found(Current::Parameter {
                current: CurrentParameter {
                    ps_type: ParameterType::SecureString,
                    key_id: Some(String::from("alias/ledger-key")),
                    description: Some(String::from("The token of the ledger API")),
                    data_type: String::from("text"),
                    ..crate::app::save::fake::parameter(name, "token-1", 3)
                },
                exists: true,
            })
        };
        let settings = |app: &App| match &app.review.as_ref().unwrap().input.current {
            Current::Parameter { current, exists } => (current.clone(), *exists),
            other => panic!("{other:?}"),
        };

        // The same account: the key goes along.
        let here = FakeAccount::new("123456789012");
        here.put("/dev/ledger/api-token", secure("/dev/ledger/api-token"));
        let there = FakeAccount::new("210987654321");
        let mut app = app_with(&["/dev/ledger/api-token"], &here, &there);
        app.open_compare(vec![String::from("demo-prod")]);
        app.confirm_compare().await;
        let (current, exists) = settings(&app);
        assert!(!exists);
        assert_eq!(current.name, "/qa/ledger/api-token");
        assert_eq!(current.ps_type, ParameterType::SecureString);
        assert_eq!(current.key_id.as_deref(), Some("alias/ledger-key"));
        assert_eq!(
            current.description.as_deref(),
            Some("The token of the ledger API")
        );
        assert_eq!(app.review.as_ref().unwrap().note, None);

        // Another account: its default key, and the box says so.
        app.review = None;
        app.open_compare(vec![String::from("demo-prod")]);
        let compare = app.compare.as_mut().unwrap();
        compare.next_account();
        compare.input = UserInput::with_text("/dev/ledger/api-token");
        compare.changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));
        app.confirm_compare().await;

        let (current, exists) = settings(&app);
        assert!(!exists);
        assert_eq!(current.key_id, None);
        assert_eq!(current.ps_type, ParameterType::SecureString);
        let review = app.review.as_ref().unwrap();
        assert_eq!(
            review.note.as_deref(),
            Some("This creates it in the profile demo-prod (account 210987654321). It gets the default KMS key of that account, not alias/ledger-key.")
        );
        // The profile makes it production; the item is not on screen.
        assert!(review.input.production);
        assert!(!review.input.on_screen);
        assert_eq!(
            review.input.writer.other_profile.as_deref(),
            Some("demo-prod")
        );

        // The name was not typed for sure, so the review asks for it.
        // Enter then writes with the client of the other account only.
        assert!(review.needs_name());
        app.review.as_mut().unwrap().typed = UserInput::with_text("/dev/ledger/api-token");
        app.confirm_review().await;
        assert_eq!(
            message(&app),
            Some("Added `/dev/ledger/api-token`. It is in the profile demo-prod.")
        );
        assert_eq!(there.writer().item().unwrap().text, "token-1");
        assert_eq!(here.writer().writes(), 0);
        assert!(!app.name_exists("/qa/ledger/api-token"));
        assert_eq!(app.parameter_stores.items, ["/dev/ledger/api-token"]);
    }

    #[tokio::test]
    async fn enter_never_creates_what_the_box_did_not_offer_first() {
        // Enter comes before the other account has answered.
        let (mut app, _, there) = two_account_box();
        set_name(&mut app, "/ledger/new");
        assert_eq!(app.compare_verdict(), Some(Verdict::Asking));
        app.confirm_compare().await;
        assert!(app.review.is_none() && app.comparison.is_none());
        // Now the box says that it is missing, and offers the copy.
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));
        assert_eq!(there.writer().writes(), 0);

        // The list on screen has an item that AWS no longer has.
        let (mut app, here) = one_account();
        set_name(&mut app, "/prod/shop/env");
        here.put("/prod/shop/env", Read::Missing);
        app.confirm_compare().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("`/prod/shop/env` is not in AWS any more. Press Esc, then r to reload the list.")
        );
    }

    #[tokio::test]
    async fn a_missing_secret_is_copied_with_its_description() {
        let here = FakeAccount::new("123456789012").with_secret("ledger/db", "{\"user\":\"a\"}");
        let there = FakeAccount::new("210987654321");
        let mut app = secrets_app(&here, &there, &["ledger/db"]);
        app.open_compare(vec![String::from("demo-prod")]);
        let compare = app.compare.as_mut().unwrap();
        compare.next_account();
        compare.changed_at = Instant::now() - PAUSE;
        app.tick();
        answer_arrives(&mut app).await;
        app.confirm_compare().await;

        let review = app.review.as_ref().unwrap();
        assert_eq!(
            review.input.current,
            Current::Secret {
                text: String::new(),
                version_id: None,
                description: String::from("made for a test"),
                exists: false,
            }
        );
        assert_eq!(review.input.new_text, "{\"user\":\"a\"}");
        assert_eq!(
            review.note.as_deref(),
            Some("This creates it in the profile demo-prod (account 210987654321). It gets the default KMS key. Tags are not copied.")
        );
        app.review.as_mut().unwrap().typed = UserInput::with_text("ledger/db");
        app.confirm_review().await;
        assert_eq!(there.writer().item().unwrap().text, "{\"user\":\"a\"}");
        // The list of this account did not get a secret that it does not have.
        assert_eq!(app.secrets.entries.len(), 1);
    }

    #[tokio::test]
    async fn a_copy_with_a_production_name_asks_for_the_name() {
        // Tab alone can turn the name into the production one, so it was
        // not typed for sure: the review asks for it.
        let (mut app, here) = one_account();
        set_name(&mut app, "/prod/shop/new");
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));
        app.confirm_compare().await;
        let review = app.review.as_ref().unwrap();
        assert!(review.creates() && review.copies);
        assert!(review.input.production && review.needs_name());
        app.confirm_review().await;
        assert_eq!(
            message(&app),
            Some("The name does not match. Nothing was saved.")
        );
        assert_eq!(here.writer().writes(), 0);
        app.review.as_mut().unwrap().typed = UserInput::with_text("/prod/shop/new");
        app.confirm_review().await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        assert_eq!(here.writer().writes(), 1);

        // A copy with a name that is not production asks for nothing.
        let (mut app, _) = one_account();
        set_name(&mut app, "/uat/shop/env");
        app.confirm_compare().await;
        let review = app.review.as_ref().unwrap();
        assert!(review.copies && !review.needs_name());
    }

    #[tokio::test]
    async fn the_copy_of_a_secret_can_not_go_back_to_a_form() {
        // The form would take it for an edit of a secret that exists, and
        // would show the value that was dots until now.
        let here = FakeAccount::new("123456789012").with_secret("dev/shop/token", "token-1");
        let there = FakeAccount::new("210987654321");
        let mut app = secrets_app(&here, &there, &["dev/shop/token"]);
        app.open_compare(vec![]);
        set_name(&mut app, "qa/shop/token");
        assert_eq!(app.compare_verdict(), Some(Verdict::Missing));
        app.confirm_compare().await;
        let review = app.review.as_ref().unwrap();
        assert!(review.creates() && review.input.on_screen);
        assert_eq!(review.values_hidden, Some(true));
        assert_eq!(
            app.edit_again_problem(),
            Some("A copy can't be edited here. Create it, then press e on it.")
        );
        // A copy of a parameter opens in the editor as before.
        let (mut app, _) = one_account();
        set_name(&mut app, "/uat/shop/env");
        app.confirm_compare().await;
        assert!(app.review.as_ref().unwrap().copies);
        assert_eq!(app.edit_again_problem(), None);
    }

    #[tokio::test]
    async fn read_only_mode_compares_and_refuses_the_copy() {
        let (mut app, here) = one_account();
        app.session.read_only = true;
        set_name(&mut app, "/uat/shop/env");
        app.confirm_compare().await;
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some(READ_ONLY));
        assert_eq!(here.writer().writes(), 0);

        app.status = None;
        set_name(&mut app, "/prod/shop/env");
        app.confirm_compare().await;
        assert!(app.comparison.is_some());
        assert_eq!(message(&app), None);
    }

    #[tokio::test]
    async fn the_selected_item_that_cannot_be_read_stops_the_comparison() {
        let (mut app, here) = one_account();
        set_name(&mut app, "/prod/shop/env");
        here.put("/dev/shop/env", Read::Missing);
        app.confirm_compare().await;
        assert!(app.comparison.is_none());
        assert_eq!(
            message(&app),
            Some("`/dev/shop/env` is not in AWS any more. Press Esc, then r to reload the list.")
        );
    }

    #[test]
    fn the_profile_names_do_not_come_from_the_files_of_the_person_who_runs_the_tests() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert!(runtime.block_on(profile_names()).is_empty());
    }

    /// The compare view of `/dev/shop/env` and `/qa/shop/env` in one
    /// account. What is saved into the second can be read back.
    async fn promoting() -> (App, FakeAccount) {
        let here = FakeAccount::new("123456789012")
            .with("/dev/shop/env", DEV)
            .with("/qa/shop/env", PROD);
        here.takes_writes_for("/qa/shop/env");
        let there = FakeAccount::new("210987654321");
        let mut app = app_with(&["/dev/shop/env", "/qa/shop/env"], &here, &there);
        app.open_compare(vec![]);
        app.confirm_compare().await;
        assert!(app.comparison.is_some(), "{:?}", message(&app));
        (app, here)
    }

    /// As `promoting`, but the selected item takes the writes: for a
    /// promotion that was turned around.
    async fn promoting_back() -> (App, FakeAccount) {
        let here = FakeAccount::new("123456789012")
            .with("/dev/shop/env", DEV)
            .with("/qa/shop/env", PROD);
        here.takes_writes_for("/dev/shop/env");
        let there = FakeAccount::new("210987654321");
        let mut app = app_with(&["/dev/shop/env", "/qa/shop/env"], &here, &there);
        app.open_compare(vec![]);
        app.confirm_compare().await;
        assert!(app.comparison.is_some(), "{:?}", message(&app));
        (app, here)
    }

    #[tokio::test]
    async fn x_turns_the_direction_and_p_then_promotes_from_there_into_here() {
        let (mut app, here) = promoting_back().await;
        // A tick of the first direction does not survive the turn.
        view(&mut app).move_by(2);
        view(&mut app).toggle_tick().unwrap();
        assert_eq!(view(&mut app).turn(), 1);
        assert_eq!(view(&mut app).direction, Direction::ToHere);
        assert!(view(&mut app).ticked.is_empty());

        // NEW_FLAG is only here: nothing to bring from there. REPLICA is
        // only there: it can be ticked now.
        let refused = view(&mut app).toggle_tick().unwrap_err();
        assert!(
            refused.starts_with("Only this side has NEW_FLAG."),
            "{refused}"
        );
        assert!(refused.contains("Press x"), "{refused}");
        view(&mut app).move_by(1);
        view(&mut app).toggle_tick().unwrap();
        view(&mut app).move_by(-2);
        view(&mut app).toggle_tick().unwrap();
        assert_eq!(view(&mut app).ticked_keys(), ["DB_HOST", "REPLICA"]);
        assert_eq!(view(&mut app).promotable_count(), 3);
        app.promote_keys().await;

        // Only the two keys change in the text of the selected item.
        let expected = pairs::apply_keys(DEV, PROD, &keys(&["DB_HOST", "REPLICA"])).unwrap();
        assert!(
            expected.contains("DB_HOST=db.prod.example.com"),
            "{expected}"
        );
        assert!(expected.contains("REPLICA=db2.example.com"), "{expected}");
        assert!(expected.contains("APP_ENV=dev") && expected.contains("NEW_FLAG=true"));
        let left = app.comparison.as_ref().unwrap().left.clone();
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.input.name, "/dev/shop/env");
        assert_eq!(review.input.label, "Promote 2 keys from /qa/shop/env");
        assert_eq!(review.input.new_text, expected);
        // The save starts from what the view read here.
        assert_eq!(review.input.current, left);
        assert!(review.input.on_screen);
        assert_eq!(here.writer().writes(), 0);

        app.confirm_review().await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        assert_eq!(here.writer().item().unwrap().text, expected);
        assert_eq!(
            message(&app),
            Some("Promoted 2 keys into `/dev/shop/env`. It is version 2 now.")
        );
        // The view was read again and keeps its direction.
        let view = app.comparison.as_ref().unwrap();
        assert_eq!(view.direction, Direction::ToHere);
        assert_eq!(view.left.text(), expected);
        assert!(view.ticked.is_empty());
    }

    #[tokio::test]
    async fn turned_around_capital_p_replaces_the_value_here_and_names_what_goes() {
        let (mut app, here) = promoting_back().await;
        view(&mut app).turn();
        app.promote_whole().await;

        let review = app.review.as_ref().unwrap();
        assert_eq!(review.input.name, "/dev/shop/env");
        assert_eq!(
            review.input.label,
            "Replace the whole value with /qa/shop/env"
        );
        assert_eq!(review.input.new_text, PROD);
        assert_eq!(
            review.note.as_deref(),
            Some("This removes 1 key that only `/dev/shop/env` has (NEW_FLAG): the other side does not have it.")
        );
        app.confirm_review().await;
        assert_eq!(here.writer().item().unwrap().text, PROD);
        assert_eq!(
            message(&app),
            Some("Promoted the whole value into `/dev/shop/env`. It is version 2 now.")
        );
    }

    #[tokio::test]
    async fn turned_around_the_other_side_is_the_one_read_again_before_a_promotion() {
        let (mut app, here) = promoting_back().await;
        view(&mut app).turn();
        view(&mut app).tick_all();
        // A colleague saves the other item, which is the source now.
        here.put(
            "/qa/shop/env",
            Read::Found(Current::Parameter {
                current: crate::app::save::fake::parameter("/qa/shop/env", "APP_ENV=qa", 2),
                exists: true,
            }),
        );
        app.promote_keys().await;
        assert!(app.review.is_none());
        let said = message(&app).unwrap();
        assert!(
            said.starts_with("`/qa/shop/env` changed since this view read it (version 1 to 2). Nothing was promoted."),
            "{said}"
        );
        assert_eq!(app.comparison.as_ref().unwrap().right.text(), "APP_ENV=qa");
    }

    /// The duplicate box open on `/ledger/env`, with the profile
    /// `demo-prod` chosen.
    fn duplicating(here: &FakeAccount, there: &FakeAccount) -> App {
        let mut app = app_with(&["/ledger/env"], here, there);
        app.open_duplicate_with(["demo", "demo-prod"].map(String::from).to_vec());
        let duplicate = app.duplicate.as_mut().unwrap();
        // The same name is the suggestion: it has no environment part.
        assert_eq!(duplicate.new_name(), "/ledger/env");
        assert!(duplicate.problem().is_some());
        assert!(duplicate.next_account());
        assert!(duplicate.next_account());
        assert_eq!(duplicate.profile(), Some("demo-prod"));
        assert_eq!(duplicate.problem(), None);
        app
    }

    #[tokio::test]
    async fn a_duplicate_can_go_into_another_account_after_a_review() {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        let there = FakeAccount::new("210987654321");
        let mut app = duplicating(&here, &there);
        assert_eq!(app.duplicate_problem(), None);
        app.duplicate_selected().await;

        // The box is gone and the review says where the copy goes.
        assert!(app.duplicate.is_none(), "{:?}", message(&app));
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.input.name, "/ledger/env");
        assert_eq!(review.input.label, "Copy of /ledger/env");
        assert_eq!(review.input.new_text, DEV);
        assert!(review.creates());
        assert!(!review.input.on_screen);
        assert_eq!(
            review.input.writer.other_profile.as_deref(),
            Some("demo-prod")
        );
        assert_eq!(
            review.note.as_deref(),
            Some("This creates it in the profile demo-prod (account 210987654321).")
        );
        // Nothing is written before the review is confirmed, and nothing
        // ever in this account.
        assert_eq!(there.writer().writes(), 0);
        assert_eq!(here.writer().writes(), 0);
    }

    #[tokio::test]
    async fn a_duplicate_never_overwrites_an_item_of_the_other_account() {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        let there = FakeAccount::new("210987654321").with("/ledger/env", PROD);
        let mut app = duplicating(&here, &there);
        app.duplicate_selected().await;
        assert!(app.review.is_none());
        assert!(app.duplicate.is_some());
        assert_eq!(
            message(&app),
            Some("`/ledger/env` already exists in the profile demo-prod. Nothing was copied. Choose another name, or press Esc and C to compare the two.")
        );
        assert_eq!(there.writer().writes(), 0);
    }

    #[tokio::test]
    async fn a_duplicate_into_a_profile_of_this_same_account_stays_here() {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        // The profile leads to the account of this session.
        let there = FakeAccount::new("123456789012");
        let mut app = duplicating(&here, &there);
        app.duplicate_selected().await;
        assert!(app.review.is_none());
        let duplicate = app.duplicate.as_ref().unwrap();
        assert_eq!(duplicate.profile(), None);
        assert!(message(&app)
            .unwrap()
            .starts_with("The profile demo-prod is this same account"));
        // With this account chosen the same name is refused again.
        assert!(app.duplicate_problem().is_some());
    }

    #[tokio::test]
    async fn the_other_account_is_not_asked_for_a_name_that_aws_never_takes() {
        let here = FakeAccount::new("123456789012").with("/ledger/env", DEV);
        let there = FakeAccount::new("210987654321");
        let mut app = duplicating(&here, &there);
        app.duplicate.as_mut().unwrap().input = UserInput::with_text("/ledger/e nv!");
        assert!(app.duplicate_problem().is_some());
        app.duplicate_selected().await;
        assert!(app.review.is_none() && app.duplicate.is_some());
        assert!(there.calls().is_empty(), "{:?}", there.calls());
    }

    fn view(app: &mut App) -> &mut Comparison {
        app.comparison.as_mut().unwrap()
    }

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[tokio::test]
    async fn space_ticks_only_a_row_that_has_something_to_promote() {
        let (mut app, _) = promoting().await;
        let view = view(&mut app);
        view.toggle_same();
        assert_eq!(
            keys_of(view),
            [
                ("APP_ENV", Status::Different),
                ("DB_HOST", Status::Different),
                ("NEW_FLAG", Status::OnlyLeft),
                ("REPLICA", Status::OnlyRight),
                ("REGION", Status::Same),
            ]
        );
        assert_eq!(view.promotable_count(), 3);

        assert_eq!(view.toggle_tick(), Ok(()));
        view.move_by(2);
        assert_eq!(view.toggle_tick(), Ok(()));
        assert_eq!(view.ticked_keys(), ["APP_ENV", "NEW_FLAG"]);

        // A key that only the other side has, and one that is the same.
        view.move_by(1);
        let refused = view.toggle_tick().unwrap_err();
        assert!(
            refused.starts_with("Only the other side has REPLICA."),
            "{refused}"
        );
        view.move_by(1);
        assert_eq!(
            view.toggle_tick().unwrap_err(),
            "REGION is the same on both sides. There is nothing to promote."
        );
        assert_eq!(view.ticked_keys(), ["APP_ENV", "NEW_FLAG"]);

        // Space on a ticked row takes the tick away.
        view.to_start();
        assert_eq!(view.toggle_tick(), Ok(()));
        assert_eq!(view.ticked_keys(), ["NEW_FLAG"]);

        // All, in the order of the rows, and none.
        assert_eq!(view.tick_all(), 3);
        assert_eq!(view.ticked_keys(), ["APP_ENV", "DB_HOST", "NEW_FLAG"]);
        view.tick_none();
        assert!(view.ticked_keys().is_empty());
    }

    #[tokio::test]
    async fn p_puts_the_ticked_keys_into_the_other_text_through_the_review() {
        let (mut app, here) = promoting().await;
        view(&mut app).move_by(1);
        view(&mut app).toggle_tick().unwrap();
        view(&mut app).move_by(1);
        view(&mut app).toggle_tick().unwrap();
        app.promote_keys().await;

        // Only the two keys change. Every other byte of the other text is
        // as it was: its own APP_ENV, and the key that only it has.
        let expected = "APP_ENV=prod\nDB_HOST=db.dev.example.com\nREGION=us-east-1\nREPLICA=db2.example.com\nNEW_FLAG=true";
        assert_eq!(
            pairs::apply_keys(PROD, DEV, &keys(&["DB_HOST", "NEW_FLAG"])).unwrap(),
            expected
        );
        let right = app.comparison.as_ref().unwrap().right.clone();
        let review = app.review.as_ref().unwrap();
        assert_eq!(review.input.name, "/qa/shop/env");
        assert_eq!(review.input.label, "Promote 2 keys from /dev/shop/env");
        assert_eq!(review.input.new_text, expected);
        // What AWS has for the other item, with its own settings.
        assert_eq!(review.input.current, right);
        assert_eq!(review.input.current.text(), PROD);
        assert!(!review.creates() && !review.needs_name());
        assert!(review.input.on_screen);
        assert_eq!(review.input.writer.other_profile, None);
        assert_eq!(review.note, None);
        // Nothing is written before Enter.
        assert_eq!(here.writer().writes(), 0);

        app.confirm_review().await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        assert_eq!(
            here.writer().calls(),
            ["check", format!("write {expected}").as_str()]
        );
        assert_eq!(here.writer().item().unwrap().text, expected);
        assert_eq!(
            message(&app),
            Some("Promoted 2 keys into `/qa/shop/env`. It is version 2 now.")
        );

        // The view read both sides again: the promoted keys are the same
        // now, and no tick is left.
        let view = app.comparison.as_ref().unwrap();
        assert_eq!(view.right.text(), expected);
        assert_eq!(
            keys_of(view),
            [
                ("APP_ENV", Status::Different),
                ("REPLICA", Status::OnlyRight)
            ]
        );
        assert_eq!(view.counts.same, 3);
        assert!(view.ticked.is_empty());
    }

    #[tokio::test]
    async fn into_another_account_the_review_names_it_and_production_asks_for_the_name() {
        let (mut app, here, there) = two_account_box();
        there.takes_writes_for("/ledger/env");
        app.confirm_compare().await;
        assert_eq!(view(&mut app).tick_all(), 3);
        app.promote_keys().await;

        let review = app.review.as_ref().unwrap();
        assert_eq!(review.input.label, "Promote 3 keys from /ledger/env");
        assert_eq!(
            review.note.as_deref(),
            Some("This writes into the profile demo-prod (account 210987654321).")
        );
        // The profile of the other side makes it production.
        assert!(review.input.production && review.needs_name());
        assert!(!review.input.on_screen);
        assert_eq!(
            review.input.writer.other_profile.as_deref(),
            Some("demo-prod")
        );

        // Without the name nothing is written.
        app.confirm_review().await;
        assert_eq!(
            message(&app),
            Some("The name does not match. Nothing was saved.")
        );
        assert_eq!(there.writer().writes(), 0);

        app.review.as_mut().unwrap().typed = UserInput::with_text("/ledger/env");
        app.confirm_review().await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        let expected =
            pairs::apply_keys(PROD, DEV, &keys(&["APP_ENV", "DB_HOST", "NEW_FLAG"])).unwrap();
        assert_eq!(there.writer().item().unwrap().text, expected);
        // The write went to the other account only.
        assert_eq!(here.writer().writes(), 0);
        assert_eq!(
            message(&app),
            Some("Promoted 3 keys into `/ledger/env`. It is version 2 now. It is in the profile demo-prod.")
        );
        let view = app.comparison.as_ref().unwrap();
        assert_eq!(view.right.text(), expected);
        assert_eq!(view.counts.different, 0);
    }

    #[tokio::test]
    async fn capital_p_gives_the_other_item_the_whole_value() {
        let (mut app, here) = promoting().await;
        app.promote_whole().await;
        let review = app.review.as_ref().unwrap();
        assert_eq!(
            review.input.label,
            "Replace the whole value with /dev/shop/env"
        );
        // What p never does is said: the key that only the target has goes.
        assert_eq!(
            review.note.as_deref(),
            Some("This removes 1 key that only `/qa/shop/env` has (REPLICA): this side does not have it.")
        );
        assert_eq!(review.input.new_text, DEV);
        assert_eq!(review.input.current.text(), PROD);
        assert_eq!(here.writer().writes(), 0);

        app.confirm_review().await;
        assert_eq!(here.writer().item().unwrap().text, DEV);
        assert_eq!(
            message(&app),
            Some("Promoted the whole value into `/qa/shop/env`. It is version 2 now.")
        );
        // Both are the same now: nothing is left to promote.
        app.status = None;
        app.promote_whole().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("Both values are the same already. There is nothing to promote.")
        );
    }

    #[tokio::test]
    async fn values_without_keys_are_promoted_whole_only() {
        let here = FakeAccount::new("123456789012")
            .with("/dev/shop/origins", "a.example.com,b.example.com")
            .with("/qa/shop/origins", "a.example.com");
        here.takes_writes_for("/qa/shop/origins");
        let there = FakeAccount::new("210987654321");
        let mut app = app_with(&["/dev/shop/origins", "/qa/shop/origins"], &here, &there);
        app.open_compare(vec![]);
        app.confirm_compare().await;
        assert!(matches!(view(&mut app).body, Body::Lines { .. }));

        assert!(view(&mut app).toggle_tick().is_err());
        app.promote_keys().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("These values have no keys to promote one by one. Press P to promote the whole value.")
        );

        app.promote_whole().await;
        assert_eq!(
            app.review.as_ref().unwrap().input.new_text,
            "a.example.com,b.example.com"
        );
        app.confirm_review().await;
        assert_eq!(
            here.writer().item().unwrap().text,
            "a.example.com,b.example.com"
        );
    }

    #[tokio::test]
    async fn nothing_is_promoted_without_a_tick_or_in_read_only_mode() {
        let (mut app, here) = promoting().await;
        app.promote_keys().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("No key is ticked. Tick the keys to promote with Space (a ticks all), then press p.")
        );

        app.session.read_only = true;
        view(&mut app).tick_all();
        app.status = None;
        app.promote_keys().await;
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some(READ_ONLY));
        app.status = None;
        app.promote_whole().await;
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some(READ_ONLY));
        assert!(here.writer().calls().is_empty());
    }

    #[tokio::test]
    async fn what_apply_keys_refuses_is_said_and_nothing_opens() {
        let here = FakeAccount::new("123456789012")
            .with("/dev/shop/env", "{\"A\":\"1\",\"B\":\"2\"}")
            .with("/qa/shop/env", "A=1\nB=3");
        here.takes_writes_for("/qa/shop/env");
        let there = FakeAccount::new("210987654321");
        let mut app = app_with(&["/dev/shop/env", "/qa/shop/env"], &here, &there);
        app.open_compare(vec![]);
        app.confirm_compare().await;
        // The two formats are compared by key, but keys can't be copied
        // between them.
        assert_eq!(view(&mut app).tick_all(), 1);
        app.promote_keys().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("One value is JSON and the other is a .env text. Keys can only be copied between two values of the same format. Nothing was promoted.")
        );
        assert!(here.writer().calls().is_empty());
    }

    #[tokio::test]
    async fn a_change_of_a_colleague_on_the_other_side_stops_the_promotion() {
        let (mut app, here) = promoting().await;
        view(&mut app).tick_all();
        app.promote_keys().await;

        let theirs =
            "APP_ENV=prod\nDB_HOST=db.prod.example.com\nREGION=eu-west-1\nREPLICA=db2.example.com";
        here.writer().colleague_saves(theirs, "leo");
        app.confirm_review().await;
        let review = app.review.as_mut().unwrap();
        assert!(review.conflict.is_some());
        assert_eq!(here.writer().writes(), 0);

        // The colleague changed another key, so the promoted keys can go
        // into their text.
        review.merge().unwrap();
        let merged =
            pairs::apply_keys(theirs, DEV, &keys(&["APP_ENV", "DB_HOST", "NEW_FLAG"])).unwrap();
        assert_eq!(review.input.new_text, merged);
        assert!(merged.contains("REGION=eu-west-1"));
        app.confirm_review().await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        assert_eq!(here.writer().item().unwrap().text, merged);
        assert_eq!(app.comparison.as_ref().unwrap().right.text(), merged);
    }

    #[tokio::test]
    async fn a_secret_is_promoted_key_by_key_and_the_selection_stays() {
        let here = FakeAccount::new("123456789012")
            .with_secret("dev/shop/db", "{\"user\":\"a\",\"password\":\"one\"}")
            .with_secret("qa/shop/db", "{\"user\":\"b\", \"password\":\"two\"}");
        here.takes_writes_for("qa/shop/db");
        let there = FakeAccount::new("210987654321");
        let mut app = secrets_app(&here, &there, &["dev/shop/db", "qa/shop/db"]);
        app.open_compare(vec![]);
        app.confirm_compare().await;

        view(&mut app).move_by(1);
        assert_eq!(view(&mut app).selected_row().unwrap().key, "password");
        view(&mut app).toggle_tick().unwrap();
        app.promote_keys().await;
        let review = app.review.as_ref().unwrap();
        assert!(matches!(review.input.current, Current::Secret { .. }));
        // The layout of the other text stays, with its space.
        let expected = "{\"user\":\"b\", \"password\":\"one\"}";
        assert_eq!(review.input.new_text, expected);
        assert_eq!(review.input.new_description, None);

        app.confirm_review().await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        assert_eq!(here.writer().item().unwrap().text, expected);
        assert_eq!(message(&app), Some("Promoted 1 key into `qa/shop/db`."));
        // The list under the view still has the item of this side selected.
        assert_eq!(app.selected_name().as_deref(), Some("dev/shop/db"));
        assert_eq!(app.comparison.as_ref().unwrap().counts.different, 1);
    }

    #[tokio::test]
    async fn the_settings_of_the_other_parameter_stay_and_lost_encryption_is_said() {
        let secure = |name: &str, value: &str| {
            Read::Found(Current::Parameter {
                current: CurrentParameter {
                    ps_type: ParameterType::SecureString,
                    key_id: Some(String::from("alias/dev-key")),
                    description: Some(String::from("the dev token")),
                    ..crate::app::save::fake::parameter(name, value, 4)
                },
                exists: true,
            })
        };
        let here = FakeAccount::new("123456789012").with("/qa/shop/token", "TOKEN=old");
        here.put("/dev/shop/token", secure("/dev/shop/token", "TOKEN=new"));
        here.takes_writes_for("/qa/shop/token");
        let there = FakeAccount::new("210987654321");
        let mut app = app_with(&["/dev/shop/token", "/qa/shop/token"], &here, &there);
        app.open_compare(vec![]);
        app.confirm_compare().await;
        view(&mut app).tick_all();
        app.promote_keys().await;

        let review = app.review.as_ref().unwrap();
        let Current::Parameter { current, .. } = &review.input.current else {
            panic!("a parameter");
        };
        // Type, key and description are the ones of the other parameter.
        assert_eq!(current.ps_type, ParameterType::String);
        assert_eq!(current.key_id, None);
        assert_eq!(current.description, None);
        assert_eq!(
            review.note.as_deref(),
            Some("`/dev/shop/token` is a SecureString, but `/qa/shop/token` is not: there the value is stored without encryption.")
        );
    }

    #[tokio::test]
    async fn reading_again_keeps_a_tick_only_where_something_is_left_to_promote() {
        let (mut app, here) = promoting().await;
        view(&mut app).tick_all();
        // Somebody brought DB_HOST in line in the meantime.
        here.put(
            "/dev/shop/env",
            Read::Found(Current::Parameter {
                current: crate::app::save::fake::parameter(
                    "/dev/shop/env",
                    "APP_ENV=dev\nDB_HOST=db.prod.example.com\nNEW_FLAG=true\nREGION=us-east-1",
                    2,
                ),
                exists: true,
            }),
        );
        app.reread_comparison().await;
        assert_eq!(view(&mut app).ticked_keys(), ["APP_ENV", "NEW_FLAG"]);
    }

    /// What a colleague saves on this side while the view is open.
    fn colleague_saves(account: &FakeAccount, name: &str, value: &str, version: i64) {
        account.put(
            name,
            Read::Found(Current::Parameter {
                current: crate::app::save::fake::parameter(name, value, version),
                exists: true,
            }),
        );
    }

    #[tokio::test]
    async fn a_source_that_changed_since_the_view_was_read_stops_p_and_capital_p() {
        for whole in [false, true] {
            let (mut app, here) = promoting().await;
            view(&mut app).tick_all();
            assert_eq!(
                view(&mut app).ticked_keys(),
                ["APP_ENV", "DB_HOST", "NEW_FLAG"]
            );
            // A colleague corrects DB_HOST on this side.
            let fixed = DEV.replace("db.dev.example.com", "db-fixed.dev.example.com");
            colleague_saves(&here, "/dev/shop/env", &fixed, 2);

            if whole {
                app.promote_whole().await;
            } else {
                app.promote_keys().await;
            }
            // No review: the ticks may no longer mean what was on screen.
            assert!(app.review.is_none());
            assert_eq!(
                message(&app),
                Some("`/dev/shop/env` changed since this view read it (version 1 to 2). Nothing was promoted. The view shows the new values now. 1 tick was taken away: that key changed. Look again, then promote.")
            );
            assert!(app.status.as_ref().unwrap().is_error);
            // The view shows the new value, and the tick of the row that
            // changed is gone. The other ticks stay.
            let view = app.comparison.as_ref().unwrap();
            assert_eq!(view.left.text(), fixed);
            assert_eq!(view.ticked_keys(), ["APP_ENV", "NEW_FLAG"]);
            assert_eq!(here.writer().writes(), 0);

            // The next p starts from the new value.
            app.promote_keys().await;
            let review = app.review.as_ref().unwrap();
            assert!(!review.input.new_text.contains("db-fixed"));
            assert!(review.input.new_text.contains("APP_ENV=dev"));
        }
    }

    #[tokio::test]
    async fn a_source_that_can_not_be_read_again_promotes_nothing() {
        let (mut app, here) = promoting().await;
        view(&mut app).tick_all();
        here.fail(Some("AWS did not answer in time."));
        app.promote_keys().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some(
                "Could not read `/dev/shop/env`. AWS did not answer in time. Nothing was promoted."
            )
        );
    }

    #[tokio::test]
    async fn reading_again_drops_the_tick_of_a_row_that_changed_and_says_so() {
        let (mut app, here) = promoting().await;
        view(&mut app).tick_all();
        // The other side gets another DB_HOST, and NEW_FLAG with the very
        // value of this side: one row changed, one is the same now.
        colleague_saves(
            &here,
            "/qa/shop/env",
            "APP_ENV=prod\nDB_HOST=db9.example.com\nNEW_FLAG=true\nREGION=us-east-1",
            1,
        );
        here.0.lock().unwrap().written = None;
        app.reread_comparison().await;
        // APP_ENV is exactly as it was and keeps its tick. DB_HOST is
        // still different, but not as the user saw it. NEW_FLAG needs no
        // promotion any more, and is not counted as taken away.
        assert_eq!(view(&mut app).ticked_keys(), ["APP_ENV"]);
        assert_eq!(
            message(&app),
            Some("Read both again: 2 different · 0 only here · 0 only there · 2 same. 1 tick was taken away: that key changed.")
        );

        // Nothing changed: every tick stays, and nothing is said of ticks.
        app.reread_comparison().await;
        assert_eq!(view(&mut app).ticked_keys(), ["APP_ENV"]);
        assert_eq!(
            message(&app),
            Some("Read both again: 2 different · 0 only here · 0 only there · 2 same.")
        );
    }

    #[tokio::test]
    async fn capital_p_with_ticks_says_that_they_are_not_used() {
        let (mut app, _) = promoting().await;
        view(&mut app).toggle_tick().unwrap();
        app.promote_whole().await;
        let note = app.review.as_ref().unwrap().note.clone().unwrap();
        assert!(note.ends_with("The ticks are not used."), "{note}");
        assert_eq!(
            app.promotion_problem(false),
            None,
            "p is still possible for the ticked key"
        );
    }

    #[tokio::test]
    async fn a_promotion_from_a_view_with_hidden_values_opens_a_review_that_hides_them() {
        let here = FakeAccount::new("123456789012")
            .with_secret("dev/shop/db", "{\"user\":\"a\",\"password\":\"one\"}")
            .with_secret("qa/shop/db", "{\"user\":\"b\",\"password\":\"two\"}");
        here.takes_writes_for("qa/shop/db");
        let there = FakeAccount::new("210987654321");
        for whole in [false, true] {
            let mut app = secrets_app(&here, &there, &["dev/shop/db", "qa/shop/db"]);
            app.open_compare(vec![]);
            app.confirm_compare().await;
            assert!(view(&mut app).hidden());
            view(&mut app).tick_all();
            if whole {
                app.promote_whole().await;
            } else {
                app.promote_keys().await;
            }
            let review = app.review.as_ref().unwrap();
            assert_eq!(review.values_hidden, Some(true));
            let shown = format!("{:?}", review.diff_on_screen());
            assert!(
                shown.contains("password") && !shown.contains("one"),
                "{shown}"
            );
            assert!(!shown.contains("two"), "{shown}");
        }

        // After v in the view, the values were on screen already.
        let mut app = secrets_app(&here, &there, &["dev/shop/db", "qa/shop/db"]);
        app.open_compare(vec![]);
        app.confirm_compare().await;
        view(&mut app).revealed = true;
        view(&mut app).tick_all();
        app.promote_keys().await;
        assert_eq!(app.review.as_ref().unwrap().values_hidden, None);

        // A parameter has nothing to hide.
        let (mut app, _) = promoting().await;
        view(&mut app).tick_all();
        app.promote_keys().await;
        assert_eq!(app.review.as_ref().unwrap().values_hidden, None);
    }

    #[tokio::test]
    async fn a_saved_secret_whose_value_was_hidden_stays_hidden_in_the_list() {
        let here = FakeAccount::new("123456789012")
            .with_secret("dev/shop/db", "{\"user\":\"a\",\"password\":\"one\"}")
            .with_secret("qa/shop/db", "{\"user\":\"b\",\"password\":\"two\"}");
        here.takes_writes_for("qa/shop/db");
        let there = FakeAccount::new("210987654321");
        let mut app = secrets_app(&here, &there, &["dev/shop/db", "qa/shop/db"]);
        app.open_compare(vec![]);
        app.confirm_compare().await;
        view(&mut app).tick_all();
        app.promote_keys().await;
        app.confirm_review().await;
        assert!(app.review.is_none(), "{:?}", message(&app));
        assert!(!app.secrets.values.contains_key("qa/shop/db"));

        // The copy of a missing twin starts hidden too.
        let here =
            FakeAccount::new("123456789012").with_secret("dev/shop/db", "{\"password\":\"one\"}");
        let mut app = secrets_app(&here, &there, &["dev/shop/db"]);
        app.open_compare(vec![]);
        app.confirm_compare().await;
        let review = app.review.as_ref().unwrap();
        assert!(review.creates());
        assert_eq!(review.values_hidden, Some(true));
        assert!(!format!("{:?}", review.diff_on_screen()).contains("one"));
    }

    // ---- The real clients of another profile ------------------------------

    use crate::app::aws::canned::{Answer, Server};
    use serde_json::json;

    /// Set for the test below when it runs as a child of the test after
    /// it. The value says what to do.
    const AS_CHILD: &str = "SSM_TUI_TEST_OTHER_PROFILE";

    /// Runs only in a process of its own, started by the next test with the
    /// environment that it describes: environment variables belong to the
    /// whole process, and other tests run in this one.
    #[tokio::test]
    async fn child_the_clients_of_another_profile() {
        let Ok(mode) = std::env::var(AS_CHILD) else {
            return;
        };
        let read_only = mode == "read-only";
        let mut account = Account::open("demo-prod", Some("us-east-1"), read_only).await;
        account.learn_id("demo-prod").await.unwrap();
        assert_eq!(account.id.as_deref(), Some("210987654321"));
        // The region of the profile, not the one of the session.
        assert_eq!(account.region.as_deref(), Some("eu-west-1"));

        let place = Place {
            name: String::from("/ledger/env"),
            profile: Some(String::from("demo-prod")),
            account: account.id.clone(),
            region: account.region.clone(),
            production: true,
            access: account.access.clone(),
        };
        let Ok(Read::Found(current)) = place.read(Service::ParameterStore).await else {
            panic!("the parameter is there");
        };
        assert_eq!(current.text(), "A=prod");
        assert_eq!(
            account
                .access
                .exists(Service::ParameterStore, "/ledger/env", Some("demo-prod"))
                .await,
            Ok(true)
        );

        let written = place
            .writer(Service::ParameterStore)
            .write("/ledger/env", &current, "A=dev", None)
            .await;
        if read_only {
            assert_eq!(written.unwrap_err().reason, READ_ONLY);
        } else {
            assert!(written.is_ok(), "{written:?}");
        }
    }

    #[tokio::test]
    async fn the_clients_of_another_profile_use_its_keys_also_with_keys_in_the_environment() {
        let server = Server::start(|operation, _| match operation {
            "GetCallerIdentity" => Answer::Xml(String::from(
                "<GetCallerIdentityResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><GetCallerIdentityResult><Arn>arn:aws:iam::210987654321:user/demo</Arn><UserId>AIDADEMO</UserId><Account>210987654321</Account></GetCallerIdentityResult><ResponseMetadata><RequestId>1</RequestId></ResponseMetadata></GetCallerIdentityResponse>",
            )),
            "GetParameter" => Answer::Ok(json!({"Parameter": {
                "Name": "/ledger/env", "Type": "String", "Value": "A=prod", "Version": 3,
                "LastModifiedDate": 1_700_000_000.0, "DataType": "text",
            }})),
            "DescribeParameters" => Answer::Ok(json!({"Parameters": [{
                "Name": "/ledger/env", "Type": "String", "Version": 3, "Tier": "Standard",
                "DataType": "text", "LastModifiedDate": 1_700_000_000.0,
            }]})),
            "PutParameter" => Answer::Ok(json!({"Version": 4, "Tier": "Standard"})),
            _ => Answer::Refused("ValidationException", "not expected"),
        })
        .await;

        let folder = std::env::temp_dir().join(format!("ssm-tui-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let config = folder.join("config");
        std::fs::write(
            &config,
            "[profile demo-prod]\naws_access_key_id = second-testing\naws_secret_access_key = testing\nregion = eu-west-1\n",
        )
        .unwrap();

        // With the keys of this session in the environment, as aws-vault
        // and CI set them; without them; and in read-only mode.
        let mut requests = 0;
        for (mode, keys_in_environment) in [("write", true), ("write", false), ("read-only", true)]
        {
            let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "app::compare::tests::child_the_clients_of_another_profile",
                    "--nocapture",
                ])
                .env_clear()
                .env(AS_CHILD, mode)
                .env("AWS_ENDPOINT_URL", server.address())
                .env("AWS_CONFIG_FILE", &config)
                .env("AWS_SHARED_CREDENTIALS_FILE", folder.join("no-credentials"))
                .env("AWS_EC2_METADATA_DISABLED", "true")
                .env("HOME", &folder);
            if keys_in_environment {
                child
                    .env("AWS_ACCESS_KEY_ID", "testing")
                    .env("AWS_SECRET_ACCESS_KEY", "testing")
                    .env("AWS_REGION", "us-east-1");
            }
            let output = child.output().await.unwrap();
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.status.success(),
                "{mode} {keys_in_environment}: {said}"
            );
            assert!(said.contains("1 passed"), "{said}");

            // Every request was signed with the key of the profile: none
            // went to the account of the keys in the environment.
            let signers = server.signers();
            assert!(signers.len() > requests, "{mode}: no request arrived");
            assert!(
                signers[requests..]
                    .iter()
                    .all(|key| key == "second-testing"),
                "{mode} {keys_in_environment}: {signers:?}"
            );
            requests = signers.len();
        }
        // Two promotions arrived. The read-only lock let none through.
        assert_eq!(server.count("PutParameter"), 2);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[tokio::test]
    async fn after_a_conflict_that_was_discarded_the_view_shows_what_aws_has_now() {
        let (mut app, here) = promoting().await;
        view(&mut app).tick_all();
        app.promote_keys().await;
        // A colleague saves the other side while the review is open.
        let theirs = "APP_ENV=prod\nDB_HOST=db9.example.com\nREGION=us-east-1";
        here.writer().colleague_saves(theirs, "leo");
        app.confirm_review().await;
        assert!(app.review.as_ref().unwrap().conflict.is_some());
        assert_eq!(message(&app), None);

        app.discard_and_refresh().await;
        assert!(app.review.is_none());
        let view = app.comparison.as_ref().unwrap();
        assert_eq!(view.right.text(), theirs);
        // REPLICA is gone there, so it is no row any more; DB_HOST is not
        // what was ticked, so its tick is gone.
        assert_eq!(view.counts.only_right, 0);
        assert_eq!(view.ticked_keys(), ["APP_ENV", "NEW_FLAG"]);
        assert_eq!(
            message(&app),
            Some("Discarded. Nothing was saved. The view was read again: 2 different · 1 only here · 0 only there · 1 same. 1 tick was taken away: that key changed.")
        );

        // A review that was discarded without a conflict reads nothing.
        let calls = here.calls().len();
        app.promote_keys().await;
        let before = here.calls().len();
        assert_eq!(before, calls + 1, "p reads this side again");
        app.discard_and_refresh().await;
        assert_eq!(here.calls().len(), before);
        assert_eq!(message(&app), Some("Discarded. Nothing was saved."));
    }
}
