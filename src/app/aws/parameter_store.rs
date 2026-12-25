use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use aws_config::{
    meta::region::RegionProviderChain,
    profile::{ProfileFileCredentialsProvider, ProfileFileRegionProvider},
    provider_config::ProviderConfig,
    timeout::TimeoutConfig,
    SdkConfig, {BehaviorVersion, Region},
};
use aws_sdk_ssm::{
    error::{ProvideErrorMetadata, SdkError},
    operation::put_parameter::{builders::PutParameterInputBuilder, PutParameterInput},
    primitives::DateTime,
    types::{Parameter, ParameterMetadata, ParameterStringFilter, ParameterTier, ParameterType},
    Client,
};
use ratatui::{
    style::{Color, Style, Stylize},
    text::{Line, Span},
};
use tokio::sync::Semaphore;

use crate::app::history::{describe_user, format_full, format_secs, with_was, HistoryEntry};
use crate::app::{
    aws::{self, error_text, error_text_for, session},
    editor,
    find::{lower, sort_names, Inputs, Sort},
    input::user_input::InputMode,
    save::{AwsClient, Current, SaveInput, Writer},
};
use crate::app::{App, Service};
use aws_sdk_ssm::types::ParameterHistory;

// ANCHOR: application
#[derive(Debug, Clone)]
pub enum SsmClient {
    Client(Client),
    None,
}

#[derive(Debug)]
pub enum PsMetadata {
    Data(Box<ParameterMetadata>),
    None,
}

// ANCHOR_END: application
#[derive(Debug, Default)]
pub enum SelectedPsMetadata<'a, 'b> {
    Data(&'a ParameterMetadata, Vec<Line<'b>>, &'b String),
    #[default]
    None,
}

pub struct PsType {}

#[derive(Debug, Clone)]
pub struct ParameterStoreMetadata {
    pub name: Option<String>,
    pub arn: Option<String>,
    pub value: Option<String>,
    pub last_modified_date: Option<DateTime>,
    pub version: i64,
    pub store_type: Option<ParameterType>,
}

impl From<Parameter> for ParameterStoreMetadata {
    fn from(parameter: Parameter) -> Self {
        Self {
            name: parameter.name,
            arn: parameter.arn,
            value: parameter.value,
            store_type: parameter.r#type,
            version: parameter.version,
            last_modified_date: parameter.last_modified_date,
        }
    }
}

pub async fn get_aws_client(profile: String, region: String) -> Client {
    Client::new(&load_sdk_config(profile, region).await)
}

/// How long AWS gets to answer. Without a limit a call that gets no answer
/// (a VPN that dropped, a firewall) would keep the screen waiting for good.
/// The SDK tries a failed read again, as it does by default; the limit for
/// the whole operation covers all the attempts together. A write is sent
/// once only (see `session::WriteOnce`), so it gets the time of one attempt.
pub fn time_limits() -> TimeoutConfig {
    TimeoutConfig::builder()
        .connect_timeout(Duration::from_secs(5))
        .operation_attempt_timeout(Duration::from_secs(10))
        .operation_timeout(Duration::from_secs(30))
        .build()
}

/// Loads the AWS settings (credentials, region and time limits) shared by
/// every service client.
pub async fn load_sdk_config(profile: String, region: String) -> SdkConfig {
    let default_region = "us-east-1";
    if profile == *"None" {
        aws_config::defaults(BehaviorVersion::latest())
            .timeout_config(time_limits())
            .region(if region != *"None" {
                RegionProviderChain::first_try(Region::new(region))
                    .or_default_provider()
                    .or_else(Region::new(default_region))
            } else {
                RegionProviderChain::default_provider().or_else(Region::new(default_region))
            })
            .load()
            .await
    } else {
        aws_config::defaults(BehaviorVersion::latest())
            .timeout_config(time_limits())
            .region(if region == *"None" {
                RegionProviderChain::first_try(
                    ProfileFileRegionProvider::builder()
                        .profile_name(profile.clone())
                        .build(),
                )
                .or_default_provider()
                .or_else(Region::new(default_region))
            } else {
                RegionProviderChain::first_try(Region::new(region))
                    .or_default_provider()
                    .or_else(Region::new(default_region))
            })
            .profile_name(profile)
            .load()
            .await
    }
}

/// Loads the AWS settings of another profile, for the other side of a
/// comparison: its credentials and its region. A profile that names no
/// region works in `fallback_region`, the region of this session.
///
/// The credentials come from that profile and from nowhere else. The usual
/// chain of the SDK asks the environment first: with `AWS_ACCESS_KEY_ID`
/// set, every profile would then work with the keys of this session, in
/// this session's account, under the name of the other one.
pub async fn load_profile_config(profile: &str, fallback_region: Option<&str>) -> SdkConfig {
    let fallback = Region::new(fallback_region.unwrap_or("us-east-1").to_string());
    let region = RegionProviderChain::first_try(
        ProfileFileRegionProvider::builder()
            .profile_name(profile)
            .build(),
    )
    .or_else(fallback)
    .region()
    .await;
    // A profile that takes a role or signs in with SSO asks AWS for its
    // keys, and does that in its own region.
    let credentials = ProfileFileCredentialsProvider::builder()
        .configure(&ProviderConfig::without_region().with_region(region.clone()))
        .profile_name(profile)
        .build();
    let mut loader = aws_config::defaults(BehaviorVersion::latest())
        .timeout_config(time_limits())
        .credentials_provider(credentials)
        .profile_name(profile);
    if let Some(region) = region {
        loader = loader.region(region);
    }
    loader.load().await
}

/// Everything a full reload of the parameter list brings back.
#[derive(Debug, Default)]
pub struct PsData {
    /// What `DescribeParameters` says about each parameter.
    pub metadata: Vec<ParameterMetadata>,
    /// The values that could be read.
    pub values: Vec<ParameterStoreMetadata>,
    /// The name of every parameter, in the order of the list.
    pub names: Vec<String>,
    /// The parameters whose value could not be read, each with the reason.
    pub unread: Vec<(String, String)>,
}

/// `GetParameters` takes at most this many names in one request.
const NAMES_PER_REQUEST: usize = 10;

/// The most requests for values that run at the same time. With a long list
/// asked for all at once, AWS answers "Rate exceeded" to some of them.
const REQUESTS_AT_ONCE: usize = 5;

/// Why a value could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unread {
    pub(crate) reason: String,
    /// False when AWS did not answer at all (no network, no sign-in...).
    /// Asking for the next name would then end the same way.
    answered: bool,
}

impl Unread {
    fn from_error<E, R>(err: &SdkError<E, R>) -> Self
    where
        E: ProvideErrorMetadata + std::error::Error + 'static,
        R: std::fmt::Debug,
    {
        Self {
            reason: error_text(err),
            answered: err.as_service_error().is_some(),
        }
    }
}

/// Where parameters are read from: AWS, or a table in a test.
pub(crate) trait ParameterSource: Clone + Send + Sync + 'static {
    /// The values of up to ten parameters in one request (`GetParameters`).
    /// A name that AWS does not return is left out of the answer.
    fn get_many(
        &self,
        names: Vec<String>,
    ) -> impl Future<Output = Result<Vec<ParameterStoreMetadata>, Unread>> + Send;

    /// One parameter with its value, as `GetParameter` answers.
    fn get_one(&self, name: String) -> impl Future<Output = Result<Parameter, Unread>> + Send;

    /// The settings of one parameter (`DescribeParameters`). `None` when
    /// AWS lists no parameter with that name.
    fn describe(
        &self,
        name: String,
    ) -> impl Future<Output = Result<Option<ParameterMetadata>, String>> + Send;
}

/// The parameters of another AWS profile. What it reads is the same; an
/// error names that profile in its advice, not the one of this session.
#[derive(Debug, Clone)]
pub(crate) struct OtherProfile {
    pub(crate) client: Client,
    pub(crate) profile: String,
}

impl ParameterSource for OtherProfile {
    async fn get_many(&self, names: Vec<String>) -> Result<Vec<ParameterStoreMetadata>, Unread> {
        self.client.get_many(names).await
    }

    async fn get_one(&self, name: String) -> Result<Parameter, Unread> {
        let answer = self
            .client
            .get_parameter()
            .name(name)
            .with_decryption(true)
            .send()
            .await
            .map_err(|err| Unread {
                reason: error_text_for(&err, Some(&self.profile)),
                answered: err.as_service_error().is_some(),
            })?;

        answer
            .parameter
            .filter(|parameter| parameter.value.is_some())
            .ok_or_else(|| Unread {
                reason: String::from("AWS returned no value."),
                answered: true,
            })
    }

    async fn describe(&self, name: String) -> Result<Option<ParameterMetadata>, String> {
        describe_parameter_of(&self.client, &name, Some(&self.profile)).await
    }
}

impl ParameterSource for Client {
    async fn get_many(&self, names: Vec<String>) -> Result<Vec<ParameterStoreMetadata>, Unread> {
        let answer = self
            .get_parameters()
            .set_names(Some(names))
            .with_decryption(true)
            .send()
            .await
            .map_err(|err| Unread::from_error(&err))?;

        Ok(answer
            .parameters
            .unwrap_or_default()
            .into_iter()
            .filter(|parameter| parameter.value.is_some())
            .map(ParameterStoreMetadata::from)
            .collect())
    }

    async fn get_one(&self, name: String) -> Result<Parameter, Unread> {
        let answer = self
            .get_parameter()
            .name(name)
            .with_decryption(true)
            .send()
            .await
            .map_err(|err| Unread::from_error(&err))?;

        answer
            .parameter
            .filter(|parameter| parameter.value.is_some())
            .ok_or_else(|| Unread {
                reason: String::from("AWS returned no value."),
                answered: true,
            })
    }

    async fn describe(&self, name: String) -> Result<Option<ParameterMetadata>, String> {
        describe_parameter(self, &name).await
    }
}

/// The values that were read and, for every other name, why its value could
/// not be read.
type ReadValues = (Vec<ParameterStoreMetadata>, Vec<(String, String)>);

/// Reads the values of one request's worth of names.
///
/// `no_answer` is shared by all requests of one reload. It holds the reason
/// once AWS did not answer at all: the names that are still waiting then get
/// that reason at once, and the reload does not sit through one failed call
/// after the other.
async fn read_chunk<S: ParameterSource>(
    source: &S,
    names: Vec<String>,
    no_answer: &Mutex<Option<String>>,
) -> ReadValues {
    let gave_up = || no_answer.lock().ok().and_then(|reason| reason.clone());
    let give_up = |failure: &Unread| {
        if let Ok(mut reason) = no_answer.lock() {
            reason.get_or_insert_with(|| failure.reason.clone());
        }
    };

    let mut values = vec![];
    if gave_up().is_none() {
        match source.get_many(names.clone()).await {
            Ok(found) => values = found,
            Err(failure) if !failure.answered => give_up(&failure),
            // AWS refused the request as a whole. Which name it was about,
            // if any, shows when each name is asked for alone below.
            Err(_) => {}
        }
    }

    // One name that may not be read makes AWS refuse the whole request, and
    // a request can fail for a moment. So every name that is still without a
    // value is asked for alone: one name never hides the nine others, and
    // each name gets its own reason.
    let mut unread = vec![];
    for name in names {
        if values
            .iter()
            .any(|value| value.name.as_deref() == Some(&name))
        {
            continue;
        }
        if let Some(reason) = gave_up() {
            unread.push((name, reason));
            continue;
        }
        match source.get_one(name.clone()).await {
            Ok(parameter) => values.push(parameter.into()),
            Err(failure) => {
                if !failure.answered {
                    give_up(&failure);
                }
                unread.push((name, failure.reason));
            }
        }
    }
    (values, unread)
}

/// Reads the values of `names`: ten names to a request, and at most five
/// requests at a time.
async fn read_values<S: ParameterSource>(source: &S, names: &[String]) -> ReadValues {
    let limit = Arc::new(Semaphore::new(REQUESTS_AT_ONCE));
    let no_answer: Arc<Mutex<Option<String>>> = Arc::default();

    let mut requests = vec![];
    for chunk in names.chunks(NAMES_PER_REQUEST) {
        let (source, limit, no_answer) = (source.clone(), limit.clone(), no_answer.clone());
        let chunk = chunk.to_vec();
        let asked = chunk.clone();
        let request = tokio::spawn(async move {
            // Waits here for its turn. The permit is given back when this
            // request and its second tries are over.
            let _permit = limit.acquire().await;
            read_chunk(&source, chunk, &no_answer).await
        });
        requests.push((asked, request));
    }

    let mut values = vec![];
    let mut unread = vec![];
    for (asked, request) in requests {
        match request.await {
            Ok((read, failed)) => {
                values.extend(read);
                unread.extend(failed);
            }
            // The request itself broke. Its names are reported like any
            // other value that was not read, never shown as empty values.
            Err(err) => unread.extend(
                asked
                    .into_iter()
                    .map(|name| (name, format!("The request stopped early. {err}"))),
            ),
        }
    }
    (values, unread)
}

pub async fn fetch_ps(client: &Client) -> Result<PsData, String> {
    let mut metadata: Vec<ParameterMetadata> = vec![];

    let mut next_token: Option<String> = None;

    loop {
        let request = client
            .describe_parameters()
            .max_results(50)
            .set_next_token(next_token)
            .send()
            .await
            .map_err(|err| error_text(&err))?;

        metadata.extend(request.parameters.unwrap_or_default());

        next_token = request.next_token;
        if next_token.is_none() {
            break;
        }
    }

    let names: Vec<String> = metadata
        .iter()
        .filter_map(|parameter| parameter.name.clone())
        .collect();
    let (values, unread) = read_values(client, &names).await;

    Ok(PsData {
        metadata,
        values,
        names,
        unread,
    })
}

/// A parameter as AWS has it at one moment: its value and every setting that
/// a save has to send again, so that saving changes the value and nothing
/// else.
#[derive(Debug, Clone, PartialEq)]
pub struct CurrentParameter {
    pub name: String,
    pub value: String,
    pub ps_type: ParameterType,
    /// The version that `value` is. A save can compare it with the version
    /// in AWS, to see whether somebody else saved in the meantime.
    pub version: i64,
    /// `None` when AWS did not say. A save then sends no tier, and AWS
    /// leaves the tier as it is.
    pub tier: Option<ParameterTier>,
    pub data_type: String,
    /// The KMS key of a SecureString. `None` for the other types.
    pub key_id: Option<String>,
    pub description: Option<String>,
    /// The pattern that AWS checks the value against, if there is one.
    pub allowed_pattern: Option<String>,
}

impl CurrentParameter {
    /// Puts together what the two calls say about one parameter:
    /// `GetParameter` gives the value, the type and the version,
    /// `DescribeParameters` the tier, the data type, the KMS key and the
    /// description.
    ///
    /// Nothing is guessed. A setting that would have to be guessed is a
    /// reason to stop: a save would write the guess over what AWS has.
    pub(crate) fn from_answers(
        parameter: Parameter,
        details: ParameterMetadata,
    ) -> Result<Self, String> {
        let not_empty = |text: &String| !text.is_empty();

        let name = parameter
            .name
            .or(details.name)
            .ok_or_else(|| String::from("AWS returned no name."))?;
        let value = parameter
            .value
            .ok_or_else(|| String::from("AWS returned no value."))?;
        let ps_type = parameter.r#type.or(details.r#type).ok_or_else(|| {
            String::from(
                "AWS did not say which type it has. Nothing was written, so that the type is not changed by mistake.",
            )
        })?;

        // A SecureString that is saved without its key is encrypted again
        // with the default key of the account.
        let key_id = if ps_type == ParameterType::SecureString {
            Some(details.key_id.filter(not_empty).ok_or_else(|| {
                String::from(
                    "AWS did not say which KMS key encrypts it. Nothing was written, so that the key is not changed by mistake.",
                )
            })?)
        } else {
            None
        };

        Ok(Self {
            name,
            value,
            ps_type,
            version: parameter.version,
            tier: details.tier,
            // `text` is the default and is never sent: when neither answer
            // names a data type, a save leaves the data type as it is.
            data_type: details
                .data_type
                .or(parameter.data_type)
                .filter(not_empty)
                .unwrap_or_else(|| String::from("text")),
            key_id,
            description: details.description.filter(not_empty),
            allowed_pattern: details.allowed_pattern.filter(not_empty),
        })
    }

    /// The request that stores `value` under `name` with the settings that
    /// were read: the same type, tier, data type, description and, for a
    /// SecureString, the same KMS key.
    pub(crate) fn put_input(
        &self,
        name: &str,
        value: &str,
        overwrite: bool,
    ) -> PutParameterInputBuilder {
        // Only a SecureString has a key. AWS refuses a key with another type.
        let key_id = self
            .key_id
            .clone()
            .filter(|_| self.ps_type == ParameterType::SecureString);

        PutParameterInput::builder()
            .name(name)
            .value(value)
            .overwrite(overwrite)
            .r#type(self.ps_type.clone())
            .set_tier(self.tier.clone())
            .set_data_type(data_type_to_send(Some(&self.data_type)).map(str::to_string))
            .set_description(self.description.clone())
            .set_allowed_pattern(self.allowed_pattern.clone())
            .set_key_id(key_id)
    }

    /// Opens the value in `$EDITOR`. Returns the text to save, or `None`
    /// when the value was left as it is. The temporary file is `.json` or
    /// `.env`, depending on the value.
    pub fn edit(&self) -> Result<Option<String>, String> {
        let edited = editor::edit_text(&self.value, self.extension_for(&self.value))
            .map_err(|err| format!("Could not open the editor. {err}"))?;
        edited_value(&self.value, &edited)
    }
}

impl CurrentParameter {
    /// The file extension to edit `text` with as a value of this parameter.
    pub fn extension_for(&self, text: &str) -> &'static str {
        match self.data_type.as_str() {
            "json" | "jsonc" => "json",
            _ => editor_extension(text),
        }
    }
}

/// What to save when the editor has closed: the edited text without the
/// white space around it, or `None` when the value was not changed.
pub fn edited_value(value: &str, edited: &str) -> Result<Option<String>, String> {
    let edited = edited.trim();
    if edited == value.trim() {
        Ok(None)
    } else if edited.is_empty() {
        Err(String::from("The value is empty. Nothing was saved."))
    } else {
        Ok(Some(edited.to_string()))
    }
}

/// How often a parameter is read before giving up, when its value and its
/// settings are not of the same version.
const READ_TRIES: u32 = 6;

/// The wait before the second read. Each later wait is this much longer, so
/// that all the waits together stay under four seconds.
pub(crate) const READ_PAUSE: Duration = Duration::from_millis(250);

/// Reads one parameter as it is in AWS now: the value with `GetParameter`
/// and the settings with `DescribeParameters`, both of the same version. An
/// edit and a copy both start from this, never from what was in memory.
///
/// AWS can take a moment to list a parameter that was just written, and
/// somebody can save between the two calls. The settings would then belong
/// to another version than the value, and a save would send them as if they
/// were current. So both are read again, with a wait of `pause` that grows,
/// until they agree.
pub(crate) async fn read_current<S: ParameterSource>(
    source: &S,
    name: &str,
    pause: Duration,
) -> Result<(Parameter, ParameterMetadata), String> {
    let mut saved_meanwhile = false;
    for attempt in 1..=READ_TRIES {
        let parameter = source
            .get_one(name.to_string())
            .await
            .map_err(|failure| failure.reason)?;

        match source.describe(name.to_string()).await? {
            Some(details) if details.version == parameter.version => {
                return Ok((parameter, details));
            }
            // Newer settings than the value: somebody saved between the two
            // calls. Older ones, or none: AWS does not list the newest
            // version yet.
            Some(details) => saved_meanwhile = details.version > parameter.version,
            None => saved_meanwhile = false,
        }
        if attempt < READ_TRIES {
            tokio::time::sleep(pause * attempt).await;
        }
    }
    Err(String::from(if saved_meanwhile {
        "It changed while it was being read. Try again in a moment."
    } else {
        "AWS does not show its settings yet (tier, KMS key, description). Try again in a moment."
    }))
}

/// The data types a new parameter can have. AWS checks the value against
/// the data type when the parameter is saved. `text` is the default and
/// means no check.
pub const DATA_TYPES: &[&str] = &[
    "text",
    "json",
    "jsonc",
    "boolean",
    "integer",
    "float",
    "url",
    "email",
    "hostname",
    "ipv4-address",
    "ipv6-address",
    "binary",
    "aws:ec2:image",
    "aws:region",
    "aws:account:id",
];

/// What a data type accepts, in a few words.
pub fn data_type_hint(data_type: &str) -> &'static str {
    match data_type {
        "text" => "any text, not checked (default)",
        "json" => "valid JSON",
        "jsonc" => "JSON with comments",
        "boolean" => "true or false",
        "integer" => "a whole number",
        "float" => "a number with decimals",
        "url" => "a web address",
        "email" => "an email address",
        "hostname" => "a host name",
        "ipv4-address" => "such as 10.0.0.1",
        "ipv6-address" => "such as 2001:db8::1",
        "binary" => "only the digits 0 and 1",
        "aws:ec2:image" => "an AMI id, such as ami-0abc...",
        "aws:region" => "a region, such as us-east-1",
        "aws:account:id" => "a 12-digit AWS account id",
        _ => "",
    }
}

/// Does this data type need the Advanced tier? AWS refuses these three on a
/// Standard parameter.
pub fn needs_advanced(data_type: &str) -> bool {
    matches!(data_type, "json" | "jsonc" | "url")
}

const ANY_TYPE: &[ParameterType] = &[
    ParameterType::String,
    ParameterType::StringList,
    ParameterType::SecureString,
];
const ONE_VALUE: &[ParameterType] = &[ParameterType::String, ParameterType::SecureString];
const STRING_ONLY: &[ParameterType] = &[ParameterType::String];

/// The parameter types that AWS allows together with a data type.
pub fn allowed_types(data_type: &str) -> &'static [ParameterType] {
    match data_type {
        "text" | "aws:account:id" | "email" | "ipv4-address" | "ipv6-address" => ANY_TYPE,
        "aws:ec2:image" => STRING_ONLY,
        // aws:region, boolean, integer, float, binary, hostname, url, json
        // and jsonc hold one value: a list of them is refused.
        _ => ONE_VALUE,
    }
}

/// Why AWS would refuse a new parameter with these settings, and which key
/// puts it right. `None` when the three go together.
pub fn settings_problem(
    data_type: &str,
    ps_type: &ParameterType,
    tier: &ParameterTier,
) -> Option<String> {
    let allowed = allowed_types(data_type);
    if !allowed.contains(ps_type) {
        let names: Vec<&str> = allowed.iter().map(ParameterType::as_str).collect();
        return Some(format!(
            "The data type {data_type} does not allow the type {}. Press Ctrl-s to choose {}.",
            ps_type.as_str(),
            names.join(" or ")
        ));
    }
    if needs_advanced(data_type) && *tier == ParameterTier::Standard {
        return Some(format!(
            "The data type {data_type} needs the Advanced tier. Press Ctrl-t to change the tier."
        ));
    }
    None
}

/// What the add form says when the data type does not allow the parameter
/// type. The form does not add the parameter then.
pub fn type_note(data_type: &str, ps_type: &ParameterType) -> Option<String> {
    (!allowed_types(data_type).contains(ps_type)).then(|| {
        format!(
            "{data_type} does not allow {}. Press Ctrl-s.",
            ps_type.as_str()
        )
    })
}

/// What the add form says next to the tier, and whether it is a problem that
/// stops the form from adding the parameter.
pub fn tier_note(data_type: &str, tier: &ParameterTier) -> Option<(String, bool)> {
    match (needs_advanced(data_type), tier) {
        (true, ParameterTier::Standard) => {
            Some((format!("{data_type} needs Advanced. Press Ctrl-t."), true))
        }
        (true, ParameterTier::Advanced) => Some((
            format!("needed for {data_type}. AWS charges for this tier."),
            false,
        )),
        // AWS chooses the tier itself, and for these data types it can only
        // choose Advanced.
        (true, ParameterTier::IntelligentTiering) => Some((
            format!("uses Advanced for {data_type}. AWS charges for it."),
            false,
        )),
        (false, ParameterTier::Advanced) => {
            Some((String::from("AWS charges for this tier."), false))
        }
        _ => None,
    }
}

/// Can a parameter of this data type start as `{}`, to be filled in later?
/// Any other data type needs a real first value, or AWS refuses it.
pub fn starts_empty(data_type: &str) -> bool {
    matches!(data_type, "text" | "json" | "jsonc")
}

/// The data type to send to AWS: nothing for the default.
pub fn data_type_to_send(data_type: Option<&str>) -> Option<&str> {
    data_type.filter(|data_type| !data_type.is_empty() && *data_type != "text")
}

/// A write with no review box and no version check. Only the tests of the
/// read-only lock use it: the app itself writes through `save::Writer`.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub async fn put_parameter(
    parameter_name: &str,
    edited_value: String,
    ps_type: ParameterType,
    ps_tier: ParameterTier,
    description: Option<&str>,
    data_type: Option<&str>,
    overwrite: bool,
    client: &Client,
) -> Result<(), String> {
    client
        .put_parameter()
        .name(parameter_name)
        .value(edited_value)
        .overwrite(overwrite)
        .r#type(ps_type)
        .tier(ps_tier)
        .set_description(description.map(str::to_string))
        .set_data_type(data_type_to_send(data_type).map(str::to_string))
        .send()
        .await
        .map_err(|err| error_text(&err))?;

    Ok(())
}

/// Reads the settings of one parameter with `DescribeParameters`: its tier,
/// data type, KMS key, description and who changed it last. `Ok(None)` when
/// AWS lists no parameter with that name.
///
/// `DescribeParameters` can return an empty page together with a next token,
/// so every page is checked.
pub async fn describe_parameter(
    client: &Client,
    parameter_name: &str,
) -> Result<Option<ParameterMetadata>, String> {
    describe_parameter_of(client, parameter_name, None).await
}

/// The same through a client that can belong to another profile, so that
/// an error names the profile to sign in with.
pub(crate) async fn describe_parameter_of(
    client: &Client,
    parameter_name: &str,
    other_profile: Option<&str>,
) -> Result<Option<ParameterMetadata>, String> {
    let filter = ParameterStringFilter::builder()
        .key("Name")
        .values(parameter_name)
        .build()
        .map_err(|err| err.to_string())?;

    let mut next_token: Option<String> = None;

    loop {
        let response = client
            .describe_parameters()
            .parameter_filters(filter.clone())
            .max_results(50)
            .set_next_token(next_token)
            .send()
            .await
            .map_err(|err| error_text_for(&err, other_profile))?;

        let found = response
            .parameters
            .unwrap_or_default()
            .into_iter()
            .find(|data| data.name.as_deref() == Some(parameter_name));
        if found.is_some() {
            return Ok(found);
        }

        next_token = response.next_token;
        if next_token.is_none() {
            return Ok(None);
        }
    }
}

/// Looks up one parameter's metadata, to show it. A failure counts as "no
/// data": what is on screen then stays as it is.
pub async fn get_ps_metadata(parameter_name: &str, client: &Client) -> PsMetadata {
    match describe_parameter(client, parameter_name).await {
        Ok(Some(data)) => PsMetadata::Data(Box::new(data)),
        _ => PsMetadata::None,
    }
}

/// The settings to show for a parameter right after a save made `version`.
///
/// `listed` is what AWS lists at that moment. AWS can take a while to list
/// a new version, and until then it lists the one before, with the name of
/// whoever saved that one. That must not pass for the new state: the panel
/// then shows the settings from `before` with the new version and the time
/// of the save, and no name.
pub(crate) fn settings_after_save(
    before: ParameterMetadata,
    listed: Option<ParameterMetadata>,
    version: i64,
    now: DateTime,
) -> ParameterMetadata {
    match listed {
        Some(listed) if listed.version >= version => listed,
        _ => {
            let mut settings = before;
            settings.version = version;
            settings.last_modified_date = Some(now);
            settings.last_modified_user = None;
            settings
        }
    }
}

/// What is known about one version of a parameter: who changed it, when,
/// and its settings. A setting that differs from the version before (`older`)
/// says what it was.
fn parameter_version_details(
    version: &ParameterHistory,
    older: Option<&ParameterHistory>,
    now: i64,
) -> Vec<(String, String)> {
    let mut details: Vec<(String, String)> = vec![];
    let mut add = |name: &str, text: String| details.push((name.to_string(), text));

    match version.last_modified_user.as_deref() {
        Some(arn) => {
            add("Changed by", describe_user(arn));
            add("Identity", arn.to_string());
        }
        None => add("Changed by", String::from("Not recorded")),
    }
    if let Some(date) = version.last_modified_date {
        add("Changed on", format_full(date.secs(), now));
    }

    let labels = version.labels.clone().unwrap_or_default();
    add(
        "Version",
        if labels.is_empty() {
            version.version.to_string()
        } else {
            format!("{}   Labels: {}", version.version, labels.join(", "))
        },
    );

    let kind = |v: &ParameterHistory| v.r#type.as_ref().map(|t| t.as_str().to_string());
    let tier = |v: &ParameterHistory| v.tier.as_ref().map(|t| t.as_str().to_string());
    add(
        "Type",
        format!(
            "{}   Tier: {}   Data type: {}",
            with_was(
                &kind(version).unwrap_or_default(),
                older.and_then(kind).as_deref()
            ),
            with_was(
                &tier(version).unwrap_or_default(),
                older.and_then(tier).as_deref()
            ),
            version.data_type.as_deref().unwrap_or("text"),
        ),
    );

    let description = |v: &ParameterHistory| v.description.clone().unwrap_or_default();
    let text = description(version);
    let before = older.map(description);
    if !text.is_empty() || before.as_deref().is_some_and(|before| !before.is_empty()) {
        add(
            "Description",
            with_was(
                if text.is_empty() { "empty" } else { &text },
                before.as_deref(),
            ),
        );
    }

    if let Some(key) = version.key_id.as_deref() {
        add(
            "KMS key",
            with_was(key, older.and_then(|older| older.key_id.as_deref())),
        );
    }
    details
}

/// Every stored version of a parameter, newest first. Parameter Store keeps
/// the last 100 versions.
pub async fn get_parameter_history(
    client: &Client,
    name: &str,
) -> Result<Vec<HistoryEntry>, String> {
    let mut versions = vec![];
    let mut next_token: Option<String> = None;

    loop {
        let page = client
            .get_parameter_history()
            .name(name)
            .with_decryption(true)
            .max_results(50)
            .set_next_token(next_token)
            .send()
            .await
            .map_err(|err| error_text(&err))?;

        versions.extend(page.parameters.unwrap_or_default());

        next_token = page.next_token;
        if next_token.is_none() {
            break;
        }
    }

    versions.sort_by_key(|version| std::cmp::Reverse(version.version));
    let newest = versions.first().map(|version| version.version);

    let now = chrono::Utc::now().timestamp();
    let details: Vec<Vec<(String, String)>> = versions
        .iter()
        .enumerate()
        .map(|(index, version)| parameter_version_details(version, versions.get(index + 1), now))
        .collect();

    Ok(versions
        .into_iter()
        .zip(details)
        .map(|(version, details)| HistoryEntry {
            details,
            id: version.version.to_string(),
            label: format!("v{}", version.version),
            date: version
                .last_modified_date
                .map(|date| format_secs(date.secs()))
                .unwrap_or_default(),
            // The user comes as an ARN; its last part is the name.
            user: version
                .last_modified_user
                .map(|user| user.rsplit('/').next().unwrap_or_default().to_string()),
            tags: version.labels.unwrap_or_default(),
            is_current: Some(version.version) == newest,
            value: Ok(version.value.unwrap_or_default()),
        })
        .collect())
}

/// The file extension to edit a parameter value with, so that the editor
/// picks the right syntax: JSON when the value is wrapped in `{` `}`,
/// otherwise `.env`.
pub fn editor_extension(value: &str) -> &'static str {
    let value = value.trim();
    if value.starts_with('{') && value.ends_with('}') {
        "json"
    } else {
        "env"
    }
}

/// What the value panel shows for a value that could not be read: that it
/// could not be read, why, and how to try again.
pub fn unread_lines(reason: &str) -> Vec<Line<'static>> {
    let key = Style::default().fg(Color::Yellow).bold();
    vec![
        Line::from(""),
        Line::from(Span::styled(
            "The value could not be read.",
            Style::default().fg(Color::LightRed).bold(),
        )),
        Line::from(""),
        Line::from(reason.to_string()),
        Line::from(""),
        Line::from(vec![
            Span::raw("Press "),
            Span::styled("r", key),
            Span::raw(" to try again."),
        ]),
    ]
}

impl App {
    /// Loads the AWS settings and builds the clients of this session. Also
    /// notes where the session works: the profile and the region that the
    /// SDK really uses.
    pub async fn set_ssm_client(&mut self) {
        let config = aws::parameter_store::load_sdk_config(
            self.args.profile.clone(),
            self.args.region.clone(),
        )
        .await;

        self.session.profile =
            session::profile_in_use(&self.args.profile, std::env::var("AWS_PROFILE").ok());
        self.session.region = config.region().map(|region| region.to_string());
        aws::name_profile_in_errors(self.session.profile.clone());

        let clients = session::Clients::new(&config, self.session.read_only);
        self.ssm_client = SsmClient::Client(clients.ssm);
        self.sm_client = Some(clients.secrets);
        self.sts_client = Some(clients.sts);
    }

    pub(crate) fn ssm_client(&self) -> Option<Client> {
        match &self.ssm_client {
            SsmClient::Client(client) => Some(client.clone()),
            SsmClient::None => None,
        }
    }

    /// The name of the parameter under the cursor.
    pub fn selected_ps_name(&self) -> Option<&String> {
        self.parameter_stores
            .state
            .selected()
            .and_then(|index| self.parameter_stores.display_items.get(index))
    }

    pub fn get_selected_ps_data(&mut self) -> SelectedPsMetadata<'_, '_> {
        // With nothing selected there is nothing to show. The first
        // parameter must not stand in: no key would act on it.
        let Some(selected_ps_index) = self.parameter_stores.state.selected() else {
            return SelectedPsMetadata::None;
        };

        if let Some(ps_name) = self.parameter_stores.display_items.get(selected_ps_index) {
            let metadata = self
                .parameter_stores
                .ps_metadata
                .iter()
                .find(|param| param.name.as_deref() == Some(ps_name));

            // A parameter without metadata is shown as "no data" instead of
            // stopping the whole TUI.
            let Some(metadata) = metadata else {
                return SelectedPsMetadata::None;
            };

            let value = self
                .parameter_stores
                .ps_values
                .iter()
                .find(|param| param.name.as_deref() == Some(ps_name))
                .and_then(|param| param.value.as_deref());

            let lines: Vec<Line> = match (value, self.parameter_stores.unread.get(ps_name)) {
                // A tab is not one column on screen: drawn as it is, it
                // would push the border of the panel out of place.
                (Some(value), _) => value
                    .lines()
                    .map(|line| Line::from(line.replace('\t', "    ")))
                    .collect(),
                // An empty panel would look like an empty value.
                (None, Some(reason)) => unread_lines(reason),
                (None, None) => vec![],
            };

            self.details_lines = lines.len();
            self.vertical_scroll_state = self.vertical_scroll_state.content_length(lines.len());

            return SelectedPsMetadata::Data(metadata, lines, ps_name);
        }

        SelectedPsMetadata::None
    }

    pub fn get_selected_value(&mut self) -> String {
        let default_value = "".to_string();
        let selected_ps_index = self.parameter_stores.state.selected().unwrap_or_default();

        if !self.parameter_stores.display_items.is_empty() {
            let ps_name = &self.parameter_stores.display_items[selected_ps_index];

            let value = self
                .parameter_stores
                .ps_values
                .iter()
                .find(|param| param.name.as_deref() == Some(ps_name));

            match value {
                Some(data) => match &data.value {
                    Some(actual_value) => actual_value.to_string(),
                    None => "".to_string(),
                },
                None => default_value.clone(),
            };
        }
        default_value
    }

    /// Reads the selected parameter from AWS, to edit it: its value and its
    /// settings as they are now, not as they were when the list loaded.
    /// `Ok(None)` when no parameter is selected.
    pub async fn read_selected_parameter(&mut self) -> Result<Option<CurrentParameter>, String> {
        let Some(name) = self.selected_ps_name().cloned() else {
            return Ok(None);
        };
        let client = self
            .ssm_client()
            .ok_or_else(|| String::from("The AWS client is not ready."))?;

        self.read_now(&client, &name, READ_PAUSE)
            .await
            .map(Some)
            .map_err(|err| format!("Could not read `{name}`. {err}"))
    }

    /// Reads `name` as it is in AWS now, and keeps what was read in memory
    /// too. The panels then show what the editor or the copy starts from,
    /// also when nothing is saved afterwards.
    async fn read_now<S: ParameterSource>(
        &mut self,
        source: &S,
        name: &str,
        pause: Duration,
    ) -> Result<CurrentParameter, String> {
        let (parameter, details) = read_current(source, name, pause).await?;

        self.keep_value(ParameterStoreMetadata {
            name: Some(name.to_string()),
            ..ParameterStoreMetadata::from(parameter.clone())
        });
        self.keep_metadata(details.clone());

        CurrentParameter::from_answers(parameter, details)
    }

    /// The editor closed with `value` as the new text of the parameter that
    /// `current` was read from: opens the review box. Nothing is written
    /// before Enter is pressed there. The save sends the type, the tier, the
    /// data type, the description and the KMS key again as they were read,
    /// so it changes the value and nothing else.
    pub fn review_parameter_edit(&mut self, current: CurrentParameter, value: String) {
        if self.refuse_write() {
            return;
        }
        let Some(client) = self.ssm_client() else {
            self.set_error("The AWS client is not ready.");
            return;
        };
        self.open_review(SaveInput {
            name: current.name.clone(),
            production: self.is_production(&current.name),
            current: Current::Parameter {
                current,
                exists: true,
            },
            new_text: value,
            new_description: None,
            label: String::from("Edit"),
            writer: Writer::of_session(AwsClient::Parameters(client)),
            on_screen: true,
        });
    }

    /// Keeps a value that was just read or written, in place of what was in
    /// memory under that name.
    pub(crate) fn keep_value(&mut self, mut value: ParameterStoreMetadata) {
        let stores = &mut self.parameter_stores;
        if let Some(name) = &value.name {
            stores.unread.remove(name);
        }
        match stores
            .ps_values
            .iter_mut()
            .find(|param| param.name == value.name)
        {
            Some(existing) => {
                value.arn = value.arn.or(existing.arn.take());
                *existing = value;
            }
            None => stores.ps_values.push(value),
        }
    }

    /// Keeps the settings of a parameter that were just read, in place of
    /// what was in memory under that name.
    fn keep_metadata(&mut self, settings: ParameterMetadata) {
        let known = &mut self.parameter_stores.ps_metadata;
        match known.iter_mut().find(|param| param.name == settings.name) {
            Some(existing) => *existing = settings,
            None => known.push(settings),
        }
    }

    /// Builds the list from the filter and the order.
    fn build_ps_list(&mut self) {
        if self.search.1.input.is_empty() {
            self.parameter_stores.list_title = "All".to_string();
            self.parameter_stores.display_items = self.parameter_stores.items.to_vec();
        } else {
            self.parameter_stores.list_title = self.search.1.input.to_string();
            let filter = lower(self.search.1.input.trim());

            let filter_from_content: Vec<String> = self
                .parameter_stores
                .ps_values
                .iter()
                .filter(|value| lower(value.value.as_deref().unwrap_or_default()).contains(&filter))
                .map(|p| p.name.clone().unwrap_or(String::new()))
                .collect();

            let filter_list: Vec<String> = self
                .parameter_stores
                .items
                .iter()
                .filter(|name| lower(name.trim()).contains(&filter))
                .cloned()
                .collect();

            let merged: Vec<String> = filter_from_content
                .into_iter()
                .chain(filter_list) // Merge iterators
                .collect::<BTreeSet<_>>() // Remove duplicates & sort
                .into_iter()
                .collect();

            self.parameter_stores.display_items = merged;
        }

        // A parameter that was added since the list was read stands at the
        // end of `items`: the order is made here, for both orders.
        let stores = &mut self.parameter_stores;
        let mut changed: HashMap<&str, i64> = HashMap::new();
        if stores.sort == Sort::Newest {
            // `DescribeParameters` knows the date of every parameter, also
            // of one whose value could not be read.
            // Right after a save one of the two can still be the older one.
            let values = stores
                .ps_values
                .iter()
                .map(|value| (&value.name, &value.last_modified_date));
            let listed = stores
                .ps_metadata
                .iter()
                .map(|metadata| (&metadata.name, &metadata.last_modified_date));
            for (name, date) in values.chain(listed) {
                if let (Some(name), Some(date)) = (name, date) {
                    let newest = changed.entry(name).or_insert(i64::MIN);
                    *newest = (*newest).max(date.secs());
                }
            }
        }
        sort_names(&mut stores.display_items, stores.sort, |name| {
            changed.get(name).copied()
        });
    }

    /// What the list depends on, as one mark: the filter, the order and
    /// the data that the two look at.
    fn ps_list_inputs(&self) -> (u64, usize) {
        let stores = &self.parameter_stores;
        let filter = &self.search.1.input;
        let newest = stores.sort == Sort::Newest;
        let mut inputs = Inputs::default();
        inputs.add(filter).add(newest).add(&stores.items);
        if newest || !filter.is_empty() {
            inputs.add(stores.ps_values.len());
            for value in &stores.ps_values {
                inputs.add(&value.name);
                if newest {
                    inputs.add(value.last_modified_date.map(|date| date.secs()));
                }
                if !filter.is_empty() {
                    inputs.add(&value.value);
                }
            }
        }
        if newest {
            for metadata in &stores.ps_metadata {
                inputs.add(&metadata.name);
                inputs.add(metadata.last_modified_date.map(|date| date.secs()));
            }
        }
        inputs.mark(stores.display_items.len())
    }

    /// Brings the list up to date with the filter and the order.
    ///
    /// The parameter that is selected stays selected, also when the order
    /// moves it to another row: a key must never act on a parameter that
    /// slid under the cursor. When nothing that the list is built from
    /// changed, the list is left as it is, so the main loop can call this
    /// on every pass.
    pub fn set_ps_list(&mut self) {
        if self.parameter_stores.built != Some(self.ps_list_inputs()) {
            let selected = self.selected_ps_name().cloned();
            self.build_ps_list();
            let items = &self.parameter_stores.display_items;
            let index = selected.and_then(|name| items.iter().position(|item| *item == name));
            if index.is_some() {
                self.parameter_stores.state.select(index);
            }
            self.parameter_stores.built = Some(self.ps_list_inputs());
        }

        // Keep the selection inside the (possibly shorter) list.
        let len = self.parameter_stores.display_items.len();
        match self.parameter_stores.state.selected() {
            Some(_) if len == 0 => self.parameter_stores.state.select(None),
            Some(index) if index >= len => self.parameter_stores.state.select(Some(len - 1)),
            _ => {}
        }
    }

    /// Puts a parameter that was just created into the list, clears the
    /// filter so the whole list is shown, and selects it.
    ///
    /// The parameter is read back from AWS. If AWS is slow to show it, what
    /// was just sent is used, so the list is still complete.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn adopt_new_parameter(
        &mut self,
        client: Option<&Client>,
        name: &str,
        sent_value: String,
        ps_type: ParameterType,
        ps_tier: Option<ParameterTier>,
        data_type: &str,
        description: Option<String>,
    ) {
        let name = name.to_string();
        let created = match client {
            Some(client) => client
                .get_parameter()
                .name(&name)
                .with_decryption(true)
                .send()
                .await
                .ok()
                .and_then(|output| output.parameter),
            None => None,
        };

        let value = match created {
            Some(param) => ParameterStoreMetadata {
                name: Some(name.clone()),
                ..ParameterStoreMetadata::from(param)
            },
            None => ParameterStoreMetadata {
                name: Some(name.clone()),
                arn: None,
                value: Some(sent_value),
                store_type: Some(ps_type.clone()),
                version: 1,
                last_modified_date: None,
            },
        };

        let listed = match client {
            Some(client) => aws::parameter_store::get_ps_metadata(&name, client).await,
            None => PsMetadata::None,
        };
        let metadata = match listed {
            PsMetadata::Data(data) => *data,
            PsMetadata::None => ParameterMetadata::builder()
                .name(&name)
                .r#type(ps_type)
                .set_tier(ps_tier)
                .data_type(data_type)
                .version(1)
                .set_description(description)
                .last_modified_date(DateTime::from(SystemTime::now()))
                .build(),
        };

        self.keep_value(value);
        let stores = &mut self.parameter_stores;
        match stores
            .ps_metadata
            .iter_mut()
            .find(|param| param.name.as_deref() == Some(&name))
        {
            Some(existing) => *existing = metadata,
            None => stores.ps_metadata.push(metadata),
        }
        if !stores.items.contains(&name) {
            stores.items.push(name.clone());
        }

        self.search.1.submit_message();
        self.set_ps_list();
        let index = self
            .parameter_stores
            .display_items
            .iter()
            .position(|item| item == &name);
        self.parameter_stores.state.select(index);
        self.selected_tab = crate::app::SelectedTab::List;
        self.reset_details_scroll();
    }

    /// Copies the parameter `source` to the new name `name`: its value, type,
    /// tier, data type, description and, for a SecureString, its KMS key.
    /// The original is not touched and an existing name is never replaced.
    /// False when it did not work; a message says why.
    pub async fn duplicate_parameter(&mut self, source: &str, name: &str) -> bool {
        if self.refuse_write() {
            return false;
        }
        let Some(client) = self.ssm_client() else {
            self.set_error("The AWS client is not ready.");
            return false;
        };

        // The value and the settings as they are in AWS now, not as they
        // were when the list loaded. Nothing is taken from memory: a type
        // or a key that is guessed would make a wrong copy.
        let current = match self.read_now(&client, source, READ_PAUSE).await {
            Ok(current) => current,
            Err(err) => {
                self.set_error(format!("Could not read `{source}`. {err}"));
                return false;
            }
        };

        // `overwrite` is off: a copy must never replace an existing parameter.
        let sent = current
            .put_input(name, &current.value, false)
            .send_with(&client)
            .await;
        self.wrote(Service::ParameterStore);
        if let Err(err) = sent {
            self.set_error(format!(
                "Could not duplicate to `{name}`. {}",
                error_text(&err)
            ));
            return false;
        }

        self.adopt_new_parameter(
            Some(&client),
            name,
            current.value,
            current.ps_type,
            current.tier,
            &current.data_type,
            current.description,
        )
        .await;
        self.set_info(format!("Duplicated `{source}` to `{name}`."));
        true
    }

    /// The data type chosen in the add form.
    pub fn new_data_type(&self) -> &'static str {
        DATA_TYPES[self.ps_data_type % DATA_TYPES.len()]
    }

    /// Opens the list of data types, on the one chosen now.
    pub fn open_data_type_picker(&mut self) {
        self.data_type_picker = Some(self.ps_data_type % DATA_TYPES.len());
    }

    /// Moves in the list of data types, going round at both ends.
    pub fn move_data_type_picker(&mut self, delta: isize) {
        if let Some(index) = self.data_type_picker {
            let count = DATA_TYPES.len() as isize;
            self.data_type_picker = Some((index as isize + delta).rem_euclid(count) as usize);
        }
    }

    /// Jumps to the next data type that starts with `letter`, so that typing
    /// `i` goes to integer, then ipv4-address, then ipv6-address.
    pub fn jump_data_type_picker(&mut self, letter: char) {
        let Some(index) = self.data_type_picker else {
            return;
        };
        let letter = letter.to_ascii_lowercase();
        let count = DATA_TYPES.len();
        if let Some(found) = (1..=count)
            .map(|step| (index + step) % count)
            .find(|candidate| DATA_TYPES[*candidate].starts_with(letter))
        {
            self.data_type_picker = Some(found);
        }
    }

    /// Takes the highlighted data type and closes the list.
    ///
    /// A data type that needs the Advanced tier moves the tier there from
    /// Standard, and a message says so: AWS charges for advanced parameters.
    pub fn choose_data_type(&mut self) {
        let Some(index) = self.data_type_picker.take() else {
            return;
        };
        self.ps_data_type = index;
        let data_type = self.new_data_type();

        if needs_advanced(data_type) {
            if self.ps_tier == ParameterTier::Standard {
                self.ps_tier = ParameterTier::Advanced;
                self.tier_switched = true;
                self.set_info(format!(
                    "The tier is now Advanced, because the data type {data_type} needs it. AWS charges for advanced parameters."
                ));
            }
        } else {
            self.undo_tier_switch();
        }
    }

    /// Puts the tier back on Standard when the form moved it to Advanced
    /// itself and the data type no longer needs that. Nobody should pay for
    /// an advanced parameter that they did not choose.
    fn undo_tier_switch(&mut self) {
        if std::mem::take(&mut self.tier_switched) && self.ps_tier == ParameterTier::Advanced {
            self.ps_tier = ParameterTier::Standard;
            self.set_info(format!(
                "The tier is back on Standard: the data type {} does not need Advanced.",
                self.new_data_type()
            ));
        }
    }

    /// Ctrl-t in the add form: the next tier.
    pub fn next_tier(&mut self) {
        self.ps_tier = match &self.ps_tier {
            ParameterTier::Standard => ParameterTier::Advanced,
            ParameterTier::Advanced => ParameterTier::IntelligentTiering,
            _ => ParameterTier::Standard,
        };
        // From here on the tier is the user's own choice.
        self.tier_switched = false;
    }

    /// Why AWS would refuse the settings of the add form, if it would.
    pub fn add_settings_problem(&self) -> Option<String> {
        settings_problem(self.new_data_type(), &self.ps_type, &self.ps_tier)
    }

    /// Enter in the add form, with `first_value` as the value of the new
    /// parameter: opens the review box in its "Create" form. Nothing is
    /// written before Enter is pressed there. On a problem the form stays
    /// open and a message says why.
    pub async fn add(&mut self, first_value: String) {
        if self.refuse_write() {
            return;
        }
        let name = self.add_ps.1.input.trim().to_string();
        if name.is_empty() || name == "/" {
            self.set_error("Enter a parameter name.");
            return;
        }
        // Settings that AWS is known to refuse never get as far as AWS.
        if let Some(problem) = self.add_settings_problem() {
            self.set_error(problem);
            return;
        }
        let Some(client) = self.ssm_client() else {
            self.set_error("The AWS client is not ready.");
            return;
        };
        self.review_new_parameter(
            first_value,
            Writer::of_session(AwsClient::Parameters(client)),
        );
    }

    /// Opens the review box for the parameter of the add form.
    pub(crate) fn review_new_parameter(&mut self, first_value: String, writer: Writer) {
        let name = self.add_ps.1.input.trim().to_string();
        let description = self.add_ps_desc.1.input.trim().to_string();

        // The save is sent with overwrite off: adding must never replace an
        // existing parameter.
        self.open_review(SaveInput {
            production: self.is_production(&name),
            current: Current::new_parameter(CurrentParameter {
                name: name.clone(),
                value: String::new(),
                ps_type: self.ps_type.clone(),
                version: 0,
                tier: Some(self.ps_tier.clone()),
                data_type: self.new_data_type().to_string(),
                key_id: None,
                description: (!description.is_empty()).then_some(description),
                allowed_pattern: None,
            }),
            name,
            new_text: first_value,
            new_description: None,
            label: String::from("New parameter"),
            writer,
            on_screen: true,
        });
    }

    /// The new parameter was created: the add form closes and is made ready
    /// for the next one.
    pub(crate) fn close_add_form_after_save(&mut self) {
        if !(self.add_ps.0 || self.add_ps_desc.0) {
            return;
        }
        self.add_ps.0 = false;
        self.add_ps_desc.0 = false;
        self.add_value = None;
        self.add_ps.1.submit_message();
        self.add_ps_desc.1.submit_message();
        self.input_mode = InputMode::Normal;
        // The next parameter starts with the default data type and the
        // Standard tier again: AWS charges for Advanced, and a parameter
        // can't go back from it. The type stays as chosen. Going back to
        // String by itself would store the next secret without encryption.
        self.ps_data_type = 0;
        self.tier_switched = false;
        self.ps_tier = ParameterTier::Standard;
    }

    /// Deletes the parameter typed in the delete popup. Returns false when
    /// AWS refused, with a message saying why.
    pub async fn delete_ps(&mut self) -> bool {
        if self.refuse_write() {
            return false;
        }
        let name = self.delete_ps.1.input.clone();
        let Some(client) = self.ssm_client() else {
            self.set_error("The AWS client is not ready.");
            return false;
        };

        let deleted = client.delete_parameter().name(&name).send().await;
        self.wrote(Service::ParameterStore);
        if let Err(err) = deleted {
            self.set_error(format!("Could not delete `{name}`. {}", error_text(&err)));
            return false;
        }

        let stores = &mut self.parameter_stores;
        stores.items.retain(|item| item != &name);
        stores.display_items.retain(|item| item != &name);
        stores
            .ps_values
            .retain(|param| param.name.as_deref() != Some(&name));
        stores
            .ps_metadata
            .retain(|param| param.name.as_deref() != Some(&name));
        stores.unread.remove(&name);

        // Move the cursor to the parameter above the deleted one.
        let len = stores.display_items.len();
        let selected = match stores.state.selected() {
            _ if len == 0 => None,
            Some(index) => Some(index.saturating_sub(1).min(len - 1)),
            None => None,
        };
        stores.state.select(selected);

        self.reset_details_scroll();
        self.set_info(format!("Deleted `{name}`."));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_the_default_data_type_and_is_not_sent() {
        assert_eq!(DATA_TYPES[0], "text");
        assert_eq!(data_type_to_send(Some("text")), None);
        assert_eq!(data_type_to_send(None), None);
        assert_eq!(data_type_to_send(Some("")), None);
        assert_eq!(data_type_to_send(Some("json")), Some("json"));
        assert_eq!(
            data_type_to_send(Some("aws:ec2:image")),
            Some("aws:ec2:image")
        );
    }

    #[test]
    fn only_text_and_json_can_start_as_an_empty_object() {
        assert!(starts_empty("text"));
        assert!(starts_empty("json"));
        assert!(starts_empty("jsonc"));
        assert!(!starts_empty("integer"));
        assert!(!starts_empty("aws:ec2:image"));
    }

    #[test]
    fn every_data_type_has_a_hint() {
        for data_type in DATA_TYPES {
            assert!(!data_type_hint(data_type).is_empty(), "{data_type}");
        }
    }

    #[test]
    fn a_data_type_is_picked_from_the_list() {
        let mut app = App::new(crate::app::Args::default());
        assert_eq!(app.new_data_type(), "text");

        app.open_data_type_picker();
        assert_eq!(app.data_type_picker, Some(0));
        app.move_data_type_picker(1);
        app.move_data_type_picker(1);
        // Nothing changes until it is chosen.
        assert_eq!(app.new_data_type(), "text");
        app.choose_data_type();
        assert_eq!(app.new_data_type(), "jsonc");
        assert_eq!(app.data_type_picker, None);

        // The list opens on the chosen one and goes round at the ends.
        app.open_data_type_picker();
        assert_eq!(app.data_type_picker, Some(2));
        app.move_data_type_picker(-3);
        assert_eq!(app.data_type_picker, Some(DATA_TYPES.len() - 1));
        app.move_data_type_picker(1);
        assert_eq!(app.data_type_picker, Some(0));
    }

    #[test]
    fn typing_a_letter_jumps_to_the_data_types_that_start_with_it() {
        let mut app = App::new(crate::app::Args::default());
        app.open_data_type_picker();
        let mut seen = vec![];
        for _ in 0..4 {
            app.jump_data_type_picker('I');
            seen.push(DATA_TYPES[app.data_type_picker.unwrap()]);
        }
        assert_eq!(seen, ["integer", "ipv4-address", "ipv6-address", "integer"]);

        // A letter that starts nothing leaves the list where it is.
        app.jump_data_type_picker('z');
        assert_eq!(DATA_TYPES[app.data_type_picker.unwrap()], "integer");
    }

    use crate::app::Args;

    #[test]
    fn json_values_are_edited_as_json_and_the_rest_as_env() {
        assert_eq!(editor_extension(r#"{"a": 1}"#), "json");
        assert_eq!(editor_extension("  {\n  \"a\": 1\n}\n"), "json");
        assert_eq!(editor_extension("{}"), "json");
        assert_eq!(editor_extension("DB_HOST=localhost\nDB_PORT=5432"), "env");
        assert_eq!(editor_extension("plain"), "env");
        assert_eq!(editor_extension("{unfinished"), "env");
        assert_eq!(editor_extension(""), "env");
    }

    fn app_with(items: &[&str]) -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = items.iter().map(|s| s.to_string()).collect();
        app.set_ps_list();
        app
    }

    #[test]
    fn filter_keeps_the_selection_inside_the_list() {
        let mut app = app_with(&["/qa/my-app", "/qa/other", "/prod/my-app"]);
        app.parameter_stores.state.select(Some(2));

        app.search.1.input = String::from("qa/my-app");
        app.set_ps_list();
        assert_eq!(app.parameter_stores.display_items, vec!["/qa/my-app"]);
        assert_eq!(app.parameter_stores.state.selected(), Some(0));

        app.search.1.input = String::from("nothing-matches");
        app.set_ps_list();
        assert_eq!(app.parameter_stores.state.selected(), None);
    }

    #[test]
    fn a_parameter_without_metadata_does_not_panic() {
        let mut app = app_with(&["/qa/new"]);
        app.parameter_stores.state.select(Some(0));
        assert!(matches!(
            app.get_selected_ps_data(),
            SelectedPsMetadata::None
        ));
    }

    #[test]
    fn selected_ps_name_is_none_when_out_of_range() {
        let mut app = app_with(&["/a"]);
        assert_eq!(app.selected_ps_name(), None);
        app.parameter_stores.state.select(Some(0));
        assert_eq!(app.selected_ps_name().unwrap(), "/a");
    }

    #[test]
    fn the_hint_of_binary_says_which_digits_aws_accepts() {
        assert_eq!(data_type_hint("binary"), "only the digits 0 and 1");
    }

    #[test]
    fn json_jsonc_and_url_need_the_advanced_tier() {
        let needing: Vec<&str> = DATA_TYPES
            .iter()
            .copied()
            .filter(|data_type| needs_advanced(data_type))
            .collect();
        assert_eq!(needing, ["json", "jsonc", "url"]);
    }

    #[test]
    fn each_data_type_allows_the_types_that_aws_allows() {
        use ParameterType::{SecureString, String as Plain, StringList};

        let all: &[ParameterType] = &[Plain, StringList, SecureString];
        let one_value: &[ParameterType] = &[Plain, SecureString];
        let expected: &[(&str, &[ParameterType])] = &[
            ("text", all),
            ("json", one_value),
            ("jsonc", one_value),
            ("boolean", one_value),
            ("integer", one_value),
            ("float", one_value),
            ("url", one_value),
            ("email", all),
            ("hostname", one_value),
            ("ipv4-address", all),
            ("ipv6-address", all),
            ("binary", one_value),
            ("aws:ec2:image", &[Plain]),
            ("aws:region", one_value),
            ("aws:account:id", all),
        ];
        // Every data type of the list is in the table above.
        let listed: Vec<&str> = expected.iter().map(|(data_type, _)| *data_type).collect();
        assert_eq!(listed, DATA_TYPES);
        for (data_type, types) in expected {
            assert_eq!(allowed_types(data_type), *types, "{data_type}");
        }
    }

    #[test]
    fn a_data_type_that_needs_advanced_is_refused_on_the_standard_tier() {
        let plain = ParameterType::String;
        for data_type in ["json", "jsonc", "url"] {
            assert_eq!(
                settings_problem(data_type, &plain, &ParameterTier::Standard),
                Some(format!(
                    "The data type {data_type} needs the Advanced tier. Press Ctrl-t to change the tier."
                ))
            );
            assert_eq!(
                settings_problem(data_type, &plain, &ParameterTier::Advanced),
                None
            );
            // AWS then chooses Advanced itself.
            assert_eq!(
                settings_problem(data_type, &plain, &ParameterTier::IntelligentTiering),
                None
            );
        }
        // The other data types work on every tier.
        for data_type in ["text", "integer", "binary", "aws:ec2:image"] {
            assert_eq!(
                settings_problem(data_type, &plain, &ParameterTier::Standard),
                None,
                "{data_type}"
            );
        }
    }

    #[test]
    fn a_type_that_the_data_type_does_not_allow_is_refused_with_the_allowed_ones() {
        let advanced = ParameterTier::Advanced;
        assert_eq!(
            settings_problem("json", &ParameterType::StringList, &advanced).as_deref(),
            Some(
                "The data type json does not allow the type StringList. Press Ctrl-s to choose String or SecureString."
            )
        );
        assert_eq!(
            settings_problem("aws:ec2:image", &ParameterType::SecureString, &advanced).as_deref(),
            Some(
                "The data type aws:ec2:image does not allow the type SecureString. Press Ctrl-s to choose String."
            )
        );
        // The type is said first: with it wrong, the tier does not matter yet.
        let problem =
            settings_problem("json", &ParameterType::StringList, &ParameterTier::Standard).unwrap();
        assert!(problem.contains("does not allow the type StringList"));

        assert_eq!(
            settings_problem("email", &ParameterType::StringList, &advanced),
            None
        );
        assert_eq!(
            settings_problem("text", &ParameterType::SecureString, &advanced),
            None
        );
    }

    #[test]
    fn the_tier_line_says_what_the_data_type_needs_and_what_costs_money() {
        let note = |data_type, tier| tier_note(data_type, &tier);

        assert_eq!(
            note("json", ParameterTier::Advanced),
            Some((
                String::from("needed for json. AWS charges for this tier."),
                false
            ))
        );
        // A problem: the form does not add the parameter like this.
        assert_eq!(
            note("url", ParameterTier::Standard),
            Some((String::from("url needs Advanced. Press Ctrl-t."), true))
        );
        assert_eq!(
            note("jsonc", ParameterTier::IntelligentTiering),
            Some((
                String::from("uses Advanced for jsonc. AWS charges for it."),
                false
            ))
        );
        assert_eq!(
            note("text", ParameterTier::Advanced),
            Some((String::from("AWS charges for this tier."), false))
        );
        assert_eq!(note("text", ParameterTier::Standard), None);
        assert_eq!(note("integer", ParameterTier::IntelligentTiering), None);
    }

    #[test]
    fn the_form_says_when_the_data_type_does_not_allow_the_type() {
        assert_eq!(
            type_note("json", &ParameterType::StringList).as_deref(),
            Some("json does not allow StringList. Press Ctrl-s.")
        );
        assert_eq!(type_note("json", &ParameterType::SecureString), None);
        assert_eq!(type_note("text", &ParameterType::StringList), None);
    }

    /// The message on screen, if there is one.
    fn message(app: &App) -> Option<&str> {
        app.status.as_ref().map(|status| status.text.as_str())
    }

    /// Chooses a data type in the list of the add form, as Ctrl-d and Enter
    /// do.
    fn choose(app: &mut App, data_type: &str) {
        let index = DATA_TYPES
            .iter()
            .position(|listed| *listed == data_type)
            .unwrap();
        app.open_data_type_picker();
        app.data_type_picker = Some(index);
        app.choose_data_type();
    }

    #[test]
    fn choosing_json_on_the_standard_tier_moves_the_tier_to_advanced_and_says_so() {
        let mut app = App::new(Args::default());
        assert_eq!(app.ps_tier, ParameterTier::Standard);

        choose(&mut app, "json");
        assert_eq!(app.ps_tier, ParameterTier::Advanced);
        assert_eq!(
            message(&app),
            Some(
                "The tier is now Advanced, because the data type json needs it. AWS charges for advanced parameters."
            )
        );
        assert_eq!(app.add_settings_problem(), None);

        // The switch is undone when the data type is given up again: nobody
        // pays for a tier that they did not choose.
        choose(&mut app, "integer");
        assert_eq!(app.ps_tier, ParameterTier::Standard);
        assert_eq!(
            message(&app),
            Some("The tier is back on Standard: the data type integer does not need Advanced.")
        );
    }

    #[test]
    fn a_tier_that_the_user_chose_is_left_alone() {
        // Advanced by the user's own choice stays, whatever the data type.
        let mut app = App::new(Args::default());
        app.next_tier();
        assert_eq!(app.ps_tier, ParameterTier::Advanced);
        choose(&mut app, "url");
        assert_eq!(message(&app), None);
        choose(&mut app, "text");
        assert_eq!(app.ps_tier, ParameterTier::Advanced);
        assert_eq!(message(&app), None);

        // Intelligent-Tiering is accepted for json and is not changed.
        app.next_tier();
        assert_eq!(app.ps_tier, ParameterTier::IntelligentTiering);
        choose(&mut app, "json");
        assert_eq!(app.ps_tier, ParameterTier::IntelligentTiering);
        assert_eq!(app.add_settings_problem(), None);
        assert_eq!(message(&app), None);
    }

    #[test]
    fn putting_the_tier_back_to_standard_is_a_problem_that_the_form_reports() {
        let mut app = App::new(Args::default());
        choose(&mut app, "json");

        // Ctrl-t twice: Advanced, Intelligent-Tiering, Standard.
        app.next_tier();
        app.next_tier();
        assert_eq!(app.ps_tier, ParameterTier::Standard);
        assert_eq!(
            app.add_settings_problem().as_deref(),
            Some("The data type json needs the Advanced tier. Press Ctrl-t to change the tier.")
        );

        // It was the user who chose Standard, so another data type does not
        // touch the tier.
        choose(&mut app, "text");
        assert_eq!(app.ps_tier, ParameterTier::Standard);
        assert_eq!(app.add_settings_problem(), None);
    }

    #[test]
    fn after_an_add_the_next_parameter_starts_with_the_standard_tier() {
        let mut app = App::new(Args::default());
        app.add_ps.0 = true;
        app.add_ps.1 = crate::app::UserInput::with_text("/dev/t1/one");
        // The user chose Advanced and SecureString for this one.
        app.next_tier();
        app.ps_type = ParameterType::SecureString;
        assert_eq!(app.ps_tier, ParameterTier::Advanced);

        app.close_add_form_after_save();
        assert!(!app.add_ps.0);
        // AWS charges for Advanced: the next one does not get it unasked.
        assert_eq!(app.ps_tier, ParameterTier::Standard);
        assert_eq!(app.ps_data_type, 0);
        // The type stays: going back to String by itself would store the
        // next secret without encryption.
        assert_eq!(app.ps_type, ParameterType::SecureString);
    }

    #[tokio::test]
    async fn settings_that_aws_refuses_never_get_as_far_as_aws() {
        let mut app = App::new(Args::default());
        app.add_ps.1.input = String::from("/qa/app/flags");
        choose(&mut app, "json");
        app.ps_type = ParameterType::StringList;

        app.add(String::from("{}")).await;
        // Not "The AWS client is not ready.": it stopped before that.
        assert_eq!(
            message(&app),
            Some(
                "The data type json does not allow the type StringList. Press Ctrl-s to choose String or SecureString."
            )
        );

        // With settings that go together it goes on to AWS.
        app.ps_type = ParameterType::String;
        app.add(String::from("{}")).await;
        assert_eq!(message(&app), Some("The AWS client is not ready."));
    }

    /// What `GetParameter` and `DescribeParameters` say about one parameter.
    fn answers(
        ps_type: Option<ParameterType>,
        key: Option<&str>,
    ) -> (Parameter, ParameterMetadata) {
        let parameter = Parameter::builder()
            .name("/qa/app/token")
            .value("old value")
            .set_type(ps_type.clone())
            .version(7)
            .build();
        let details = ParameterMetadata::builder()
            .name("/qa/app/token")
            .set_type(ps_type)
            .set_key_id(key.map(str::to_string))
            .tier(ParameterTier::Advanced)
            .data_type("text")
            .description("The API token")
            .version(7)
            .build();
        (parameter, details)
    }

    #[test]
    fn a_parameter_is_read_with_every_setting_that_a_save_sends_again() {
        let (parameter, details) =
            answers(Some(ParameterType::SecureString), Some("alias/shop-key"));
        let current = CurrentParameter::from_answers(parameter, details).unwrap();
        assert_eq!(
            current,
            CurrentParameter {
                name: String::from("/qa/app/token"),
                value: String::from("old value"),
                ps_type: ParameterType::SecureString,
                version: 7,
                tier: Some(ParameterTier::Advanced),
                data_type: String::from("text"),
                key_id: Some(String::from("alias/shop-key")),
                description: Some(String::from("The API token")),
                allowed_pattern: None,
            }
        );
    }

    #[test]
    fn a_save_sends_the_same_type_key_tier_data_type_and_description() {
        let (parameter, mut details) =
            answers(Some(ParameterType::SecureString), Some("alias/shop-key"));
        details.data_type = Some(String::from("json"));
        details.allowed_pattern = Some(String::from("^\\{.*\\}$"));
        let current = CurrentParameter::from_answers(parameter, details).unwrap();

        let sent = current.put_input("/qa/app/token", "{\"a\": 1}", true);
        assert_eq!(sent.get_name().as_deref(), Some("/qa/app/token"));
        assert_eq!(sent.get_value().as_deref(), Some("{\"a\": 1}"));
        assert_eq!(sent.get_overwrite(), &Some(true));
        assert_eq!(sent.get_type(), &Some(ParameterType::SecureString));
        // Without the key AWS would encrypt it again with the default key.
        assert_eq!(sent.get_key_id().as_deref(), Some("alias/shop-key"));
        assert_eq!(sent.get_tier(), &Some(ParameterTier::Advanced));
        assert_eq!(sent.get_data_type().as_deref(), Some("json"));
        assert_eq!(sent.get_description().as_deref(), Some("The API token"));
        assert_eq!(sent.get_allowed_pattern().as_deref(), Some("^\\{.*\\}$"));
    }

    #[test]
    fn a_copy_gets_the_same_settings_and_never_replaces_a_parameter() {
        let (parameter, details) =
            answers(Some(ParameterType::SecureString), Some("alias/shop-key"));
        let current = CurrentParameter::from_answers(parameter, details).unwrap();

        let sent = current.put_input("/qa/app/token-copy", &current.value, false);
        assert_eq!(sent.get_name().as_deref(), Some("/qa/app/token-copy"));
        assert_eq!(sent.get_value().as_deref(), Some("old value"));
        assert_eq!(sent.get_overwrite(), &Some(false));
        assert_eq!(sent.get_type(), &Some(ParameterType::SecureString));
        assert_eq!(sent.get_key_id().as_deref(), Some("alias/shop-key"));
        assert_eq!(sent.get_tier(), &Some(ParameterTier::Advanced));
        // "text" is the default and is not sent.
        assert_eq!(sent.get_data_type(), &None);
        assert_eq!(sent.get_description().as_deref(), Some("The API token"));
    }

    #[test]
    fn without_its_type_a_parameter_is_not_written() {
        let (parameter, details) = answers(None, None);
        let problem = CurrentParameter::from_answers(parameter, details).unwrap_err();
        assert_eq!(
            problem,
            "AWS did not say which type it has. Nothing was written, so that the type is not changed by mistake."
        );

        // The type that `DescribeParameters` gives is as good.
        let (parameter, mut details) = answers(None, None);
        details.r#type = Some(ParameterType::StringList);
        let current = CurrentParameter::from_answers(parameter, details).unwrap();
        assert_eq!(current.ps_type, ParameterType::StringList);
    }

    #[test]
    fn a_secure_string_is_not_written_without_its_key() {
        for key in [None, Some("")] {
            let (parameter, details) = answers(Some(ParameterType::SecureString), key);
            let problem = CurrentParameter::from_answers(parameter, details).unwrap_err();
            assert_eq!(
                problem,
                "AWS did not say which KMS key encrypts it. Nothing was written, so that the key is not changed by mistake."
            );
        }
    }

    #[test]
    fn a_key_is_sent_for_a_secure_string_only() {
        // AWS refuses a key together with another type.
        let (parameter, details) = answers(Some(ParameterType::String), Some("alias/shop-key"));
        let current = CurrentParameter::from_answers(parameter, details).unwrap();
        assert_eq!(current.key_id, None);
        assert_eq!(current.put_input("/qa/x", "v", true).get_key_id(), &None);
    }

    #[test]
    fn what_aws_did_not_say_is_not_sent() {
        let (parameter, mut details) = answers(Some(ParameterType::String), None);
        details.tier = None;
        details.data_type = None;
        details.description = Some(String::new());
        let current = CurrentParameter::from_answers(parameter, details).unwrap();
        assert_eq!(current.data_type, "text");

        // AWS then leaves the tier and the data type as they are.
        let sent = current.put_input("/qa/app/token", "new", true);
        assert_eq!(sent.get_tier(), &None);
        assert_eq!(sent.get_data_type(), &None);
        assert_eq!(sent.get_description(), &None);
        assert_eq!(sent.get_allowed_pattern(), &None);
    }

    #[test]
    fn a_value_is_saved_only_when_the_editor_changed_it() {
        assert_eq!(edited_value("A=1", "A=1"), Ok(None));
        // An editor that adds a line break at the end changed nothing.
        assert_eq!(edited_value("A=1", "A=1\n"), Ok(None));
        assert_eq!(edited_value("A=1\n", "A=1"), Ok(None));
        assert_eq!(edited_value("A=1", "A=2\n"), Ok(Some(String::from("A=2"))));
        assert_eq!(
            edited_value("A=1", "  \n"),
            Err(String::from("The value is empty. Nothing was saved."))
        );
    }

    #[tokio::test]
    async fn editing_needs_a_selected_parameter_and_the_aws_client() {
        let mut app = app_with(&["/qa/app/env"]);
        assert_eq!(app.read_selected_parameter().await, Ok(None));

        app.parameter_stores.state.select(Some(0));
        assert_eq!(
            app.read_selected_parameter().await,
            Err(String::from("The AWS client is not ready."))
        );
    }

    fn value_of(name: &str, value: &str, version: i64) -> ParameterStoreMetadata {
        ParameterStoreMetadata {
            name: Some(name.to_string()),
            arn: None,
            value: Some(value.to_string()),
            last_modified_date: None,
            version,
            store_type: Some(ParameterType::String),
        }
    }

    #[test]
    fn a_value_that_was_just_read_replaces_the_one_in_memory() {
        let mut app = app_with(&["/qa/app/env", "/qa/app/token"]);
        let mut old = value_of("/qa/app/env", "A=1", 3);
        old.arn = Some(String::from("arn:aws:ssm:us-east-1:1:parameter/qa/app/env"));
        app.parameter_stores.ps_values = vec![old];
        app.parameter_stores
            .unread
            .insert(String::from("/qa/app/token"), String::from("Denied"));

        app.keep_value(value_of("/qa/app/env", "A=2", 4));
        let kept = &app.parameter_stores.ps_values[0];
        assert_eq!(kept.value.as_deref(), Some("A=2"));
        assert_eq!(kept.version, 4);
        // The ARN stays when the new answer does not carry one.
        assert!(kept.arn.is_some());
        assert_eq!(app.parameter_stores.ps_values.len(), 1);

        // A value that could not be read before is no longer unread.
        app.keep_value(value_of("/qa/app/token", "t", 1));
        assert_eq!(app.parameter_stores.ps_values.len(), 2);
        assert!(app.parameter_stores.unread.is_empty());
    }

    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Stands in for AWS when parameters are read, and counts what is asked.
    #[derive(Clone, Default)]
    struct FakeSource {
        /// Names that the caller may not read.
        denied: Vec<String>,
        /// Names that AWS lists but has no value for any more.
        gone: Vec<String>,
        /// Every request for several names is refused ("Rate exceeded").
        throttled: bool,
        /// Nothing gets an answer, as without a network.
        offline: bool,
        /// The version that each request for one name answers with, in
        /// order. The last one is repeated. Empty: always version 1.
        value_versions: Vec<i64>,
        /// The version that each request for the settings lists, in order,
        /// and `None` when AWS does not list the parameter. The last one is
        /// repeated. Empty: always version 1.
        listed_versions: Vec<Option<i64>>,
        calls: Arc<Mutex<Vec<String>>>,
        running: Arc<AtomicUsize>,
        most_running: Arc<AtomicUsize>,
    }

    /// The answer to the request number `asked` (counted from one), from a
    /// list of answers of which the last one is repeated.
    fn answer_at<T: Clone>(answers: &[T], asked: usize, otherwise: T) -> T {
        answers
            .get(asked - 1)
            .or(answers.last())
            .cloned()
            .unwrap_or(otherwise)
    }

    impl FakeSource {
        /// One request: it is counted, and it takes a moment, so that the
        /// other requests get their turn while it is on its way.
        async fn request(&self, what: String) {
            self.calls.lock().unwrap().push(what);
            let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_running.fetch_max(running, Ordering::SeqCst);
            for _ in 0..3 {
                tokio::task::yield_now().await;
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
        }

        fn calls(&self, kind: &str) -> Vec<String> {
            let calls = self.calls.lock().unwrap();
            calls
                .iter()
                .filter(|call| call.starts_with(kind))
                .cloned()
                .collect()
        }

        fn refusal(&self, name: &str) -> Option<Unread> {
            let refused = |reason: String| Unread {
                reason,
                answered: true,
            };
            if self.denied.iter().any(|denied| denied == name) {
                Some(refused(format!(
                    "AccessDeniedException: no access to {name}"
                )))
            } else if self.gone.iter().any(|gone| gone == name) {
                Some(refused(format!("ParameterNotFound: {name}")))
            } else {
                None
            }
        }
    }

    impl ParameterSource for FakeSource {
        async fn get_many(
            &self,
            names: Vec<String>,
        ) -> Result<Vec<ParameterStoreMetadata>, Unread> {
            self.request(format!("many {}", names.join(" "))).await;
            if self.offline {
                return Err(Unread {
                    reason: String::from("dispatch failure"),
                    answered: false,
                });
            }
            if self.throttled {
                return Err(Unread {
                    reason: String::from("ThrottlingException: Rate exceeded"),
                    answered: true,
                });
            }
            // One name that may not be read fails the whole request.
            if let Some(denied) = names.iter().find(|name| self.denied.contains(name)) {
                return Err(self.refusal(denied).unwrap());
            }
            // A name that is gone is left out of the answer.
            Ok(names
                .iter()
                .filter(|name| !self.gone.contains(name))
                .map(|name| value_of(name, &format!("value of {name}"), 1))
                .collect())
        }

        async fn get_one(&self, name: String) -> Result<Parameter, Unread> {
            self.request(format!("one {name}")).await;
            if self.offline {
                return Err(Unread {
                    reason: String::from("dispatch failure"),
                    answered: false,
                });
            }
            if let Some(refusal) = self.refusal(&name) {
                return Err(refusal);
            }
            let asked = self.calls("one").len();
            let version = answer_at(&self.value_versions, asked, 1);
            Ok(Parameter::builder()
                .name(&name)
                .value(format!("value of {name}"))
                .r#type(ParameterType::String)
                .version(version)
                .build())
        }

        async fn describe(&self, name: String) -> Result<Option<ParameterMetadata>, String> {
            self.request(format!("describe {name}")).await;
            if self.offline {
                return Err(String::from("dispatch failure"));
            }
            let asked = self.calls("describe").len();
            Ok(
                answer_at(&self.listed_versions, asked, Some(1)).map(|version| {
                    ParameterMetadata::builder()
                        .name(&name)
                        .r#type(ParameterType::String)
                        .tier(ParameterTier::Standard)
                        .description(format!("Settings of version {version}"))
                        .version(version)
                        .build()
                }),
            )
        }
    }

    fn names(count: usize) -> Vec<String> {
        (0..count)
            .map(|index| format!("/qa/app/p{index:03}"))
            .collect()
    }

    fn names_of(values: &[ParameterStoreMetadata]) -> Vec<String> {
        values
            .iter()
            .filter_map(|value| value.name.clone())
            .collect()
    }

    #[tokio::test]
    async fn at_most_five_requests_for_values_run_at_the_same_time() {
        let source = FakeSource::default();
        let names = names(120);

        let (values, unread) = read_values(&source, &names).await;
        assert_eq!(names_of(&values), names);
        assert!(unread.is_empty());

        // Ten names to a request, and no request for one name alone.
        assert_eq!(source.calls("many").len(), 12);
        assert!(source.calls("one").is_empty());
        assert_eq!(source.most_running.load(Ordering::SeqCst), REQUESTS_AT_ONCE);
    }

    #[tokio::test]
    async fn the_limit_also_holds_while_names_are_read_one_by_one() {
        let source = FakeSource {
            throttled: true,
            ..FakeSource::default()
        };
        let names = names(120);

        let (values, unread) = read_values(&source, &names).await;
        assert_eq!(values.len(), 120);
        assert!(unread.is_empty());
        assert_eq!(source.calls("one").len(), 120);
        assert_eq!(source.most_running.load(Ordering::SeqCst), REQUESTS_AT_ONCE);
    }

    #[tokio::test]
    async fn one_name_that_may_not_be_read_does_not_hide_the_nine_others() {
        let names = names(12);
        let source = FakeSource {
            denied: vec![names[3].clone()],
            ..FakeSource::default()
        };

        let (values, unread) = read_values(&source, &names).await;
        assert_eq!(values.len(), 11);
        assert!(!names_of(&values).contains(&names[3]));
        assert_eq!(
            unread,
            [(
                names[3].clone(),
                String::from("AccessDeniedException: no access to /qa/app/p003")
            )]
        );

        // Only the request that failed is read again name by name.
        assert_eq!(source.calls("many").len(), 2);
        let alone = source.calls("one");
        assert_eq!(alone.len(), 10);
        assert!(alone.iter().all(|call| call.as_str() < "one /qa/app/p010"));
    }

    #[tokio::test]
    async fn a_request_that_aws_keeps_refusing_is_read_name_by_name() {
        let source = FakeSource {
            throttled: true,
            ..FakeSource::default()
        };
        let names = names(25);

        let (values, unread) = read_values(&source, &names).await;
        assert_eq!(names_of(&values), names);
        assert!(unread.is_empty());
        assert_eq!(source.calls("many").len(), 3);
        assert_eq!(source.calls("one").len(), 25);
    }

    #[tokio::test]
    async fn a_name_that_aws_leaves_out_of_its_answer_gets_a_reason() {
        let names = names(10);
        let source = FakeSource {
            gone: vec![names[1].clone()],
            ..FakeSource::default()
        };

        let (values, unread) = read_values(&source, &names).await;
        assert_eq!(values.len(), 9);
        assert_eq!(
            unread,
            [(
                names[1].clone(),
                String::from("ParameterNotFound: /qa/app/p001")
            )]
        );
        // The nine values of the answer are not asked for again.
        assert_eq!(source.calls("one"), ["one /qa/app/p001"]);
    }

    #[tokio::test]
    async fn when_aws_does_not_answer_the_names_that_wait_are_not_asked_for() {
        let source = FakeSource {
            offline: true,
            ..FakeSource::default()
        };
        let names = names(120);

        let (values, unread) = read_values(&source, &names).await;
        assert!(values.is_empty());
        // Every name is reported, each with the reason.
        let unread_names: Vec<String> = unread.iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(unread_names, names);
        assert!(unread
            .iter()
            .all(|(_, reason)| reason == "dispatch failure"));

        // The requests that were on their way failed. No other was made.
        assert!(source.calls("many").len() <= REQUESTS_AT_ONCE);
        assert!(source.calls("one").is_empty());
    }

    #[test]
    fn a_refusal_by_aws_is_told_apart_from_no_answer_at_all() {
        use aws_sdk_ssm::{error::ErrorMetadata, operation::get_parameter::GetParameterError};

        let throttled = GetParameterError::generic(
            ErrorMetadata::builder()
                .code("ThrottlingException")
                .message("Rate exceeded")
                .build(),
        );
        let refused: SdkError<GetParameterError, ()> = SdkError::service_error(throttled, ());
        assert_eq!(
            Unread::from_error(&refused),
            Unread {
                reason: String::from(
                    "AWS is busy (too many requests). Wait a moment, then try again. ThrottlingException: Rate exceeded"
                ),
                answered: true,
            }
        );

        let silent: SdkError<GetParameterError, ()> = SdkError::timeout_error("timed out");
        let unread = Unread::from_error(&silent);
        assert!(!unread.answered);
        assert!(!unread.reason.is_empty());
    }

    #[test]
    fn a_value_that_could_not_be_read_says_so_in_the_value_panel() {
        let mut app = app_with(&["/qa/app/env", "/qa/app/token"]);
        app.parameter_stores.ps_metadata = ["/qa/app/env", "/qa/app/token"]
            .map(|name| ParameterMetadata::builder().name(name).build())
            .to_vec();
        app.parameter_stores.ps_values = vec![value_of("/qa/app/env", "A=1\nB=2", 1)];
        app.parameter_stores.unread.insert(
            String::from("/qa/app/token"),
            String::from("AccessDeniedException: not allowed"),
        );

        let text_of = |lines: &[Line]| -> Vec<String> {
            lines
                .iter()
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect()
                })
                .collect()
        };

        app.parameter_stores.state.select(Some(1));
        let SelectedPsMetadata::Data(_, lines, name) = app.get_selected_ps_data() else {
            panic!("no data for the parameter");
        };
        assert_eq!(name, "/qa/app/token");
        assert_eq!(
            text_of(&lines),
            [
                "",
                "The value could not be read.",
                "",
                "AccessDeniedException: not allowed",
                "",
                "Press r to try again.",
            ]
        );
        assert_eq!(app.details_lines, 6);

        // A value that was read is shown as before.
        app.parameter_stores.state.select(Some(0));
        let SelectedPsMetadata::Data(_, lines, _) = app.get_selected_ps_data() else {
            panic!("no data for the parameter");
        };
        assert_eq!(text_of(&lines), ["A=1", "B=2"]);
    }

    const NAME: &str = "/qa/app/env";

    /// The versions of the value and of the settings that one read ended on.
    async fn versions_read(source: &FakeSource) -> Result<(i64, i64), String> {
        read_current(source, NAME, Duration::ZERO)
            .await
            .map(|(parameter, details)| (parameter.version, details.version))
    }

    #[tokio::test]
    async fn a_parameter_is_read_with_one_request_for_its_value_and_one_for_its_settings() {
        let source = FakeSource::default();
        assert_eq!(versions_read(&source).await, Ok((1, 1)));
        assert_eq!(source.calls("one"), ["one /qa/app/env"]);
        assert_eq!(source.calls("describe"), ["describe /qa/app/env"]);
        assert!(source.calls("many").is_empty());
    }

    #[tokio::test]
    async fn settings_of_an_older_version_are_not_taken_for_the_ones_of_the_value() {
        // Somebody just saved version 4, and AWS still lists version 3: its
        // description and its key could be the ones from before that save.
        let source = FakeSource {
            value_versions: vec![4],
            listed_versions: vec![Some(3), Some(3), Some(4)],
            ..FakeSource::default()
        };
        assert_eq!(versions_read(&source).await, Ok((4, 4)));
        assert_eq!(source.calls("describe").len(), 3);
    }

    #[tokio::test]
    async fn a_parameter_that_aws_does_not_list_yet_is_asked_for_again() {
        let source = FakeSource {
            listed_versions: vec![None, Some(1)],
            ..FakeSource::default()
        };
        assert_eq!(versions_read(&source).await, Ok((1, 1)));
        assert_eq!(source.calls("describe").len(), 2);
    }

    #[tokio::test]
    async fn a_save_between_the_two_requests_makes_both_start_again() {
        let source = FakeSource {
            value_versions: vec![4, 5],
            listed_versions: vec![Some(5)],
            ..FakeSource::default()
        };
        assert_eq!(versions_read(&source).await, Ok((5, 5)));
        assert_eq!(source.calls("one").len(), 2);
    }

    #[tokio::test]
    async fn reading_gives_up_when_the_value_and_the_settings_never_agree() {
        for listed in [Some(3), None] {
            let source = FakeSource {
                value_versions: vec![4],
                listed_versions: vec![listed],
                ..FakeSource::default()
            };
            assert_eq!(
                versions_read(&source).await,
                Err(String::from(
                    "AWS does not show its settings yet (tier, KMS key, description). Try again in a moment."
                ))
            );
            assert_eq!(source.calls("one").len(), READ_TRIES as usize);
            assert_eq!(source.calls("describe").len(), READ_TRIES as usize);
        }

        // The settings are always one version ahead: it is being saved again
        // and again.
        let source = FakeSource {
            value_versions: (1..=10).collect(),
            listed_versions: (2..=11).map(Some).collect(),
            ..FakeSource::default()
        };
        assert_eq!(
            versions_read(&source).await,
            Err(String::from(
                "It changed while it was being read. Try again in a moment."
            ))
        );
    }

    #[test]
    fn the_waits_between_two_reads_stay_under_four_seconds() {
        let waits: Duration = (1..READ_TRIES).map(|attempt| READ_PAUSE * attempt).sum();
        assert!(waits < Duration::from_secs(4), "{waits:?}");
        // Long enough for AWS to list a version that was just saved.
        assert!(waits >= Duration::from_secs(2), "{waits:?}");
    }

    #[tokio::test]
    async fn a_value_that_may_not_be_read_stops_the_read_with_the_reason() {
        let source = FakeSource {
            denied: vec![String::from(NAME)],
            ..FakeSource::default()
        };
        assert_eq!(
            versions_read(&source).await,
            Err(String::from(
                "AccessDeniedException: no access to /qa/app/env"
            ))
        );
        // Not asked again, and its settings are not asked for.
        assert_eq!(source.calls("one").len(), 1);
        assert!(source.calls("describe").is_empty());

        let offline = FakeSource {
            offline: true,
            ..FakeSource::default()
        };
        assert_eq!(
            versions_read(&offline).await,
            Err(String::from("dispatch failure"))
        );
        assert_eq!(offline.calls("one").len(), 1);
    }

    #[tokio::test]
    async fn what_was_read_to_edit_or_copy_is_also_what_the_panels_show() {
        let mut app = app_with(&[NAME]);
        app.parameter_stores.ps_values = vec![value_of(NAME, "A=old", 3)];
        app.parameter_stores.ps_metadata = vec![ParameterMetadata::builder()
            .name(NAME)
            .r#type(ParameterType::String)
            .description("Settings of version 3")
            .version(3)
            .build()];
        app.parameter_stores
            .unread
            .insert(String::from(NAME), String::from("Rate exceeded"));

        // A colleague saved version 4 since the list was loaded.
        let source = FakeSource {
            value_versions: vec![4],
            listed_versions: vec![Some(4)],
            ..FakeSource::default()
        };
        let current = app.read_now(&source, NAME, Duration::ZERO).await.unwrap();
        assert_eq!(current.version, 4);
        assert_eq!(current.value, "value of /qa/app/env");
        assert_eq!(current.ps_type, ParameterType::String);
        assert_eq!(current.tier, Some(ParameterTier::Standard));
        assert_eq!(
            current.description.as_deref(),
            Some("Settings of version 4")
        );

        // Without this the panel would go on showing version 3 when the
        // editor is closed without a change.
        let stores = &app.parameter_stores;
        assert_eq!(stores.ps_values.len(), 1);
        assert_eq!(
            stores.ps_values[0].value.as_deref(),
            Some("value of /qa/app/env")
        );
        assert_eq!(stores.ps_values[0].version, 4);
        assert_eq!(stores.ps_metadata.len(), 1);
        assert_eq!(stores.ps_metadata[0].version, 4);
        assert_eq!(
            stores.ps_metadata[0].description.as_deref(),
            Some("Settings of version 4")
        );
        assert!(stores.unread.is_empty());
    }

    #[tokio::test]
    async fn a_read_that_fails_leaves_what_is_in_memory_as_it_is() {
        let mut app = app_with(&[NAME]);
        app.parameter_stores.ps_values = vec![value_of(NAME, "A=old", 3)];

        let source = FakeSource {
            denied: vec![String::from(NAME)],
            ..FakeSource::default()
        };
        assert!(app.read_now(&source, NAME, Duration::ZERO).await.is_err());
        assert_eq!(
            app.parameter_stores.ps_values[0].value.as_deref(),
            Some("A=old")
        );
        assert_eq!(app.parameter_stores.ps_values[0].version, 3);
    }

    fn settings(version: i64, user: &str, seconds: i64) -> ParameterMetadata {
        ParameterMetadata::builder()
            .name(NAME)
            .r#type(ParameterType::SecureString)
            .key_id("alias/shop-key")
            .tier(ParameterTier::Advanced)
            .description("The environment of the app")
            .version(version)
            .last_modified_user(user)
            .last_modified_date(DateTime::from_secs(seconds))
            .build()
    }

    #[test]
    fn after_a_save_the_panel_shows_what_aws_lists_for_the_new_version() {
        let before = settings(3, "arn:aws:iam::1:user/maya", 1_000);
        let listed = settings(4, "arn:aws:iam::1:user/me", 5_000);
        let now = DateTime::from_secs(5_001);

        assert_eq!(
            settings_after_save(before, Some(listed.clone()), 4, now),
            listed
        );
    }

    #[test]
    fn after_a_save_the_person_who_saved_before_is_not_shown_as_the_last_one() {
        let before = settings(3, "arn:aws:iam::1:user/maya", 1_000);
        let now = DateTime::from_secs(5_001);

        // AWS still lists version 3, or the settings could not be read.
        for listed in [Some(before.clone()), None] {
            let shown = settings_after_save(before.clone(), listed, 4, now);
            assert_eq!(shown.version, 4);
            assert_eq!(shown.last_modified_date, Some(now));
            assert_eq!(shown.last_modified_user, None);
            // The settings are the ones that the save sent again.
            assert_eq!(shown.r#type, Some(ParameterType::SecureString));
            assert_eq!(shown.key_id.as_deref(), Some("alias/shop-key"));
            assert_eq!(shown.tier, Some(ParameterTier::Advanced));
            assert_eq!(
                shown.description.as_deref(),
                Some("The environment of the app")
            );
        }
    }
}
