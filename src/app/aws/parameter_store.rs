use std::{collections::BTreeSet, time::SystemTime};

use aws_config::{
    meta::region::RegionProviderChain,
    profile::ProfileFileRegionProvider,
    SdkConfig, {BehaviorVersion, Region},
};
use aws_sdk_ssm::{
    primitives::DateTime,
    types::{ParameterMetadata, ParameterStringFilter, ParameterTier, ParameterType},
    Client,
};
use ratatui::text::Line;

use crate::app::history::{describe_user, format_full, format_secs, with_was, HistoryEntry};
use crate::app::App;
use crate::app::{
    aws::{self, error_text},
    editor,
    input::user_input::InputMode,
};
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

pub async fn get_aws_client(profile: String, region: String) -> Client {
    Client::new(&load_sdk_config(profile, region).await)
}

/// Loads the AWS settings (credentials and region) shared by every service
/// client.
pub async fn load_sdk_config(profile: String, region: String) -> SdkConfig {
    let default_region = "us-east-1";
    if profile == *"None" {
        aws_config::defaults(BehaviorVersion::latest())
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

/// Everything a full reload of the parameter list brings back: metadata,
/// values and names.
pub type PsData = (
    Vec<ParameterMetadata>,
    Vec<ParameterStoreMetadata>,
    Vec<String>,
);

pub async fn fetch_ps(client: &Client) -> Result<PsData, String> {
    let mut parameters_data: Vec<ParameterMetadata> = vec![];

    let mut next_token: Option<String> = None;

    loop {
        let request = client
            .describe_parameters()
            .max_results(50)
            .set_next_token(next_token)
            .send()
            .await
            .map_err(|err| error_text(&err))?;

        if let Some(metadata) = request.parameters {
            parameters_data.extend(metadata);
        }

        next_token = request.next_token;
        if next_token.is_none() {
            break;
        }
    }

    let mut items: Vec<String> = vec![];

    let mut fn_output: Vec<ParameterStoreMetadata> = vec![];

    let mut handles: Vec<tokio::task::JoinHandle<Vec<ParameterStoreMetadata>>> = Vec::new();
    for chunk in parameters_data.chunks(10) {
        let client = client.clone();
        let chunk = chunk.to_vec();

        let mut names: Vec<String> = Vec::new();

        for item in chunk {
            if let Some(name) = &item.name {
                names.push(name.clone().to_string());
                items.push(name.clone().to_string());
            }
        }

        let handle = tokio::spawn(async move {
            let request = client
                .get_parameters()
                .set_names(Some(names))
                .with_decryption(true);

            match request.send().await {
                Ok(response) => {
                    if let Some(parameters) = response.parameters {
                        parameters
                            .into_iter()
                            .map(|param| ParameterStoreMetadata {
                                name: param.name,
                                arn: param.arn,
                                value: param.value,
                                store_type: param.r#type,
                                version: param.version,
                                last_modified_date: param.last_modified_date,
                            })
                            .collect::<Vec<_>>()
                    } else {
                        vec![]
                    }
                }
                Err(_) => vec![],
            }
        });

        handles.push(handle);
    }

    for handle in handles {
        match handle.await {
            Ok(result) => fn_output.extend(result),
            Err(_) => eprintln!("A thread failed to execute"),
        }
    }

    Ok((parameters_data, fn_output, items))
}

pub async fn get_ps_value(name: &str, client: &Client) -> Result<String, String> {
    let output = client
        .get_parameter()
        .name(name)
        .with_decryption(true)
        .send()
        .await
        .map_err(|err| error_text(&err))?;

    Ok(output
        .parameter
        .and_then(|parameter| parameter.value)
        .unwrap_or_default())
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
        "binary" => "binary data",
        "aws:ec2:image" => "an AMI id, such as ami-0abc...",
        "aws:region" => "a region, such as us-east-1",
        "aws:account:id" => "a 12-digit AWS account id",
        _ => "",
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

/// Looks up one parameter's metadata. `DescribeParameters` can return an
/// empty page together with a next token, so every page is checked.
pub async fn get_ps_metadata(parameter_name: &str, client: &Client) -> PsMetadata {
    let Ok(filter) = ParameterStringFilter::builder()
        .key("Name")
        .values(parameter_name)
        .build()
    else {
        return PsMetadata::None;
    };

    let mut next_token: Option<String> = None;

    loop {
        let Ok(response) = client
            .describe_parameters()
            .parameter_filters(filter.clone())
            .set_next_token(next_token)
            .send()
            .await
        else {
            return PsMetadata::None;
        };

        let found = response
            .parameters
            .unwrap_or_default()
            .into_iter()
            .find(|data| data.name.as_deref() == Some(parameter_name));
        if let Some(data) = found {
            return PsMetadata::Data(Box::new(data));
        }

        next_token = response.next_token;
        if next_token.is_none() {
            return PsMetadata::None;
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

impl App {
    pub async fn set_ssm_client(&mut self) {
        let config = aws::parameter_store::load_sdk_config(
            self.args.profile.clone(),
            self.args.region.clone(),
        )
        .await;

        self.ssm_client = SsmClient::Client(Client::new(&config));
        self.sm_client = Some(aws_sdk_secretsmanager::Client::new(&config));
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

    pub fn get_selected_ps_data(&mut self) -> SelectedPsMetadata {
        let selected_ps_index = self.parameter_stores.state.selected().unwrap_or_default();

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
                .find(|param| param.name.as_deref() == Some(ps_name));

            let value = match value {
                Some(data) => match &data.value {
                    Some(actual_value) => actual_value,
                    None => "",
                },
                None => "",
            };

            let lines: Vec<Line> = value.lines().map(Line::from).collect();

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

    /// Opens the selected parameter in `$EDITOR` and saves it when it changed.
    /// The temporary file is `.json` or `.env`, depending on the value.
    pub async fn launch_vim(&mut self) -> Result<(), String> {
        let Some(ps_name) = self.selected_ps_name().cloned() else {
            return Ok(());
        };
        let client = self
            .ssm_client()
            .ok_or_else(|| String::from("The AWS client is not ready."))?;

        let ps_value = aws::parameter_store::get_ps_value(&ps_name, &client)
            .await
            .map_err(|err| format!("Could not read `{ps_name}`. {err}"))?;

        // The data type stays as it is: it is sent again with the new value,
        // so that AWS keeps checking the value against it.
        let data_type = self
            .parameter_stores
            .ps_metadata
            .iter()
            .find(|param| param.name.as_deref() == Some(&ps_name))
            .and_then(|param| param.data_type.clone());
        let extension = match data_type.as_deref() {
            Some("json") | Some("jsonc") => "json",
            _ => editor_extension(&ps_value),
        };

        let edited_value = editor::edit_text(&ps_value, extension)
            .map_err(|err| format!("Could not open the editor. {err}"))?;
        let edited_value = edited_value.trim().to_string();

        if edited_value == ps_value.trim() {
            return Ok(());
        }
        if edited_value.is_empty() {
            return Err(String::from("The value is empty. Nothing was saved."));
        }

        let ps_type = self
            .parameter_stores
            .ps_values
            .iter()
            .find(|param| param.name.as_deref() == Some(&ps_name))
            .and_then(|param| param.store_type.clone())
            .unwrap_or(ParameterType::String);

        let metadata_index = self
            .parameter_stores
            .ps_metadata
            .iter()
            .position(|param| param.name.as_deref() == Some(&ps_name));
        let ps_tier = metadata_index
            .and_then(|index| self.parameter_stores.ps_metadata[index].tier.clone())
            .unwrap_or(ParameterTier::Standard);

        aws::parameter_store::put_parameter(
            &ps_name,
            edited_value.clone(),
            ps_type,
            ps_tier,
            None,
            data_type.as_deref(),
            true,
            &client,
        )
        .await
        .map_err(|err| format!("Could not save `{ps_name}`. {err}"))?;

        if let Some(param) = self
            .parameter_stores
            .ps_values
            .iter_mut()
            .find(|param| param.name.as_deref() == Some(&ps_name))
        {
            param.value = Some(edited_value);
        }

        if let (Some(index), PsMetadata::Data(data)) = (
            metadata_index,
            aws::parameter_store::get_ps_metadata(&ps_name, &client).await,
        ) {
            self.parameter_stores.ps_metadata[index] = *data;
        }

        self.set_info(format!("Saved `{ps_name}`."));
        Ok(())
    }

    pub fn set_ps_list(&mut self) {
        if self.search.1.input.is_empty() {
            self.parameter_stores.list_title = "All".to_string();
            self.parameter_stores.display_items = self.parameter_stores.items.to_vec();
        } else {
            self.parameter_stores.list_title = self.search.1.input.to_string();

            let filter_from_content: Vec<String> = self
                .parameter_stores
                .ps_values
                .iter()
                .filter(|value| {
                    value
                        .value
                        .clone()
                        .unwrap_or(String::new())
                        .to_lowercase()
                        .contains(&self.search.1.input.trim().to_lowercase())
                })
                .map(|p| p.name.clone().unwrap_or(String::new()))
                .collect();

            let filter_list: Vec<String> = self
                .parameter_stores
                .items
                .iter()
                .filter(|name| {
                    name.trim()
                        .to_lowercase()
                        .contains(&self.search.1.input.trim().to_lowercase())
                })
                .cloned()
                .collect();

            let merged: Vec<String> = filter_from_content
                .into_iter()
                .chain(filter_list.into_iter()) // Merge iterators
                .collect::<BTreeSet<_>>() // Remove duplicates & sort
                .into_iter()
                .collect();

            self.parameter_stores.display_items = merged;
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
    async fn adopt_new_parameter(
        &mut self,
        client: &Client,
        name: &str,
        sent_value: String,
        ps_type: ParameterType,
        ps_tier: ParameterTier,
        data_type: &str,
        description: Option<String>,
    ) {
        let name = name.to_string();
        let created = client
            .get_parameter()
            .name(&name)
            .with_decryption(true)
            .send()
            .await
            .ok()
            .and_then(|output| output.parameter);

        let value = match created {
            Some(param) => ParameterStoreMetadata {
                name: Some(name.clone()),
                arn: param.arn,
                value: param.value,
                store_type: param.r#type,
                version: param.version,
                last_modified_date: param.last_modified_date,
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

        let metadata = match aws::parameter_store::get_ps_metadata(&name, client).await {
            PsMetadata::Data(data) => *data,
            PsMetadata::None => ParameterMetadata::builder()
                .name(&name)
                .r#type(ps_type)
                .tier(ps_tier)
                .data_type(data_type)
                .version(1)
                .set_description(description)
                .last_modified_date(DateTime::from(SystemTime::now()))
                .build(),
        };

        let stores = &mut self.parameter_stores;
        match stores
            .ps_values
            .iter_mut()
            .find(|param| param.name.as_deref() == Some(&name))
        {
            Some(existing) => *existing = value,
            None => stores.ps_values.push(value),
        }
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
        let Some(client) = self.ssm_client() else {
            self.set_error("The AWS client is not ready.");
            return false;
        };

        // The value as it is in AWS now, not as it was when the list loaded.
        let value = match aws::parameter_store::get_ps_value(source, &client).await {
            Ok(value) => value,
            Err(err) => {
                self.set_error(format!("Could not read `{source}`. {err}"));
                return false;
            }
        };

        let ps_type = self
            .parameter_stores
            .ps_values
            .iter()
            .find(|param| param.name.as_deref() == Some(source))
            .and_then(|param| param.store_type.clone())
            .unwrap_or(ParameterType::String);
        let metadata = self
            .parameter_stores
            .ps_metadata
            .iter()
            .find(|param| param.name.as_deref() == Some(source))
            .cloned();
        let ps_tier = metadata
            .as_ref()
            .and_then(|metadata| metadata.tier.clone())
            .unwrap_or(ParameterTier::Standard);
        let data_type = metadata
            .as_ref()
            .and_then(|metadata| metadata.data_type.clone())
            .unwrap_or_else(|| String::from("text"));
        let description = metadata
            .as_ref()
            .and_then(|metadata| metadata.description.clone())
            .filter(|description| !description.is_empty());
        // Only a SecureString has a key.
        let key_id = metadata
            .as_ref()
            .and_then(|metadata| metadata.key_id.clone())
            .filter(|_| ps_type == ParameterType::SecureString);

        let sent = client
            .put_parameter()
            .name(name)
            .value(value.clone())
            .overwrite(false)
            .r#type(ps_type.clone())
            .tier(ps_tier.clone())
            .set_description(description.clone())
            .set_data_type(data_type_to_send(Some(&data_type)).map(str::to_string))
            .set_key_id(key_id)
            .send()
            .await;
        if let Err(err) = sent {
            self.set_error(format!(
                "Could not duplicate to `{name}`. {}",
                error_text(&err)
            ));
            return false;
        }

        self.adopt_new_parameter(
            &client,
            name,
            value,
            ps_type,
            ps_tier,
            &data_type,
            description,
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
    pub fn choose_data_type(&mut self) {
        if let Some(index) = self.data_type_picker.take() {
            self.ps_data_type = index;
        }
    }

    /// Stores the parameter typed in the add form, with `first_value` as its
    /// value, then shows the whole list with the new parameter selected. On
    /// a problem the form stays open and a message says why.
    pub async fn add(&mut self, first_value: String) {
        let name = self.add_ps.1.input.trim().to_string();
        if name.is_empty() || name == "/" {
            self.set_error("Enter a parameter name.");
            return;
        }
        let Some(client) = self.ssm_client() else {
            self.set_error("The AWS client is not ready.");
            return;
        };
        let description = self.add_ps_desc.1.input.trim().to_string();
        let description = (!description.is_empty()).then_some(description);

        // `overwrite` is off: adding must never replace an existing parameter.
        let data_type = self.new_data_type();
        if let Err(err) = aws::parameter_store::put_parameter(
            &name,
            first_value.clone(),
            self.ps_type.clone(),
            self.ps_tier.clone(),
            description.as_deref(),
            Some(data_type),
            false,
            &client,
        )
        .await
        {
            self.set_error(format!("Could not add `{name}`. {err}"));
            return;
        }

        self.adopt_new_parameter(
            &client,
            &name,
            first_value,
            self.ps_type.clone(),
            self.ps_tier.clone(),
            data_type,
            description,
        )
        .await;

        self.add_ps.0 = false;
        self.add_ps_desc.0 = false;
        self.add_ps.1.submit_message();
        self.add_ps_desc.1.submit_message();
        self.input_mode = InputMode::Normal;
        // The next parameter starts with the default data type again.
        self.ps_data_type = 0;
        self.set_info(if data_type == "text" {
            format!("Added `{name}`.")
        } else {
            format!("Added `{name}` with the data type {data_type}.")
        });
    }

    /// Deletes the parameter typed in the delete popup. Returns false when
    /// AWS refused, with a message saying why.
    pub async fn delete_ps(&mut self) -> bool {
        let name = self.delete_ps.1.input.clone();
        let Some(client) = self.ssm_client() else {
            self.set_error("The AWS client is not ready.");
            return false;
        };

        if let Err(err) = client.delete_parameter().name(&name).send().await {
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
}
