use std::future::Future;

use aws_sdk_secretsmanager::{
    operation::create_secret::builders::CreateSecretInputBuilder, types::Tag, Client,
};

use crate::app::{
    aws::error_text,
    history::{format_full, format_secs, HistoryEntry},
    input::user_input::InputMode,
    save::{thousands, AwsClient, Current, SaveInput, Writer, SECRET_LIMIT},
    secrets::{
        form::{same_value, FormMode, SecretForm},
        SecretEntry, SecretValue,
    },
    App, Service,
};

fn tags_to_pairs(tags: Option<Vec<Tag>>) -> Vec<(String, String)> {
    tags.unwrap_or_default()
        .into_iter()
        .map(|tag| (tag.key.unwrap_or_default(), tag.value.unwrap_or_default()))
        .collect()
}

/// Lists every secret, including the ones scheduled for deletion. Only
/// metadata is read here; no secret value is retrieved.
pub async fn list_secrets(client: &Client) -> Result<Vec<SecretEntry>, String> {
    let mut entries = vec![];
    let mut next_token: Option<String> = None;

    loop {
        let page = client
            .list_secrets()
            .include_planned_deletion(true)
            .max_results(100)
            .set_next_token(next_token)
            .send()
            .await
            .map_err(|err| error_text(&err))?;

        for secret in page.secret_list.unwrap_or_default() {
            let Some(name) = secret.name else { continue };
            entries.push(SecretEntry {
                name,
                arn: secret.arn,
                description: secret.description,
                kms_key_id: secret.kms_key_id,
                rotation_enabled: secret.rotation_enabled.unwrap_or(false),
                created_date: secret.created_date,
                last_changed_date: secret.last_changed_date,
                last_accessed_date: secret.last_accessed_date,
                deleted_date: secret.deleted_date,
                tags: tags_to_pairs(secret.tags),
            });
        }

        next_token = page.next_token;
        if next_token.is_none() {
            break;
        }
    }

    Ok(entries)
}

pub async fn describe_secret(client: &Client, secret_id: &str) -> Result<SecretEntry, String> {
    let secret = client
        .describe_secret()
        .secret_id(secret_id)
        .send()
        .await
        .map_err(|err| error_text(&err))?;

    Ok(SecretEntry {
        name: secret.name.unwrap_or_else(|| secret_id.to_string()),
        arn: secret.arn,
        description: secret.description,
        kms_key_id: secret.kms_key_id,
        rotation_enabled: secret.rotation_enabled.unwrap_or(false),
        created_date: secret.created_date,
        last_changed_date: secret.last_changed_date,
        last_accessed_date: secret.last_accessed_date,
        deleted_date: secret.deleted_date,
        tags: tags_to_pairs(secret.tags),
    })
}

pub async fn get_secret_value(client: &Client, secret_id: &str) -> Result<SecretValue, String> {
    let output = client
        .get_secret_value()
        .secret_id(secret_id)
        .send()
        .await
        .map_err(|err| error_text(&err))?;

    let (text, is_binary) = match (output.secret_string, output.secret_binary) {
        (Some(text), _) => (text, false),
        (None, Some(blob)) => (
            format!("<binary secret, {} bytes>", blob.as_ref().len()),
            true,
        ),
        (None, None) => (String::new(), false),
    };

    Ok(SecretValue {
        text,
        is_binary,
        version_id: output.version_id,
        stages: output.version_stages.unwrap_or_default(),
    })
}

pub async fn create_secret(
    client: &Client,
    name: &str,
    description: &str,
    value: &str,
) -> Result<(), String> {
    let mut request = client.create_secret().name(name).secret_string(value);
    if !description.is_empty() {
        request = request.description(description);
    }
    request.send().await.map_err(|err| error_text(&err))?;
    Ok(())
}

/// A write with no review box and no version check. Only the tests of the
/// read-only lock use it: the app itself writes through `save::Writer`.
#[cfg(test)]
pub async fn put_secret_value(client: &Client, secret_id: &str, value: &str) -> Result<(), String> {
    client
        .put_secret_value()
        .secret_id(secret_id)
        .secret_string(value)
        .send()
        .await
        .map_err(|err| error_text(&err))?;
    Ok(())
}

/// As `put_secret_value`: for the tests of the read-only lock only.
#[cfg(test)]
pub async fn update_description(
    client: &Client,
    secret_id: &str,
    description: &str,
) -> Result<(), String> {
    client
        .update_secret()
        .secret_id(secret_id)
        .description(description)
        .send()
        .await
        .map_err(|err| error_text(&err))?;
    Ok(())
}

pub async fn delete_secret(
    client: &Client,
    secret_id: &str,
    force: bool,
    recovery_days: i64,
) -> Result<(), String> {
    let request = client.delete_secret().secret_id(secret_id);
    let request = if force {
        request.force_delete_without_recovery(true)
    } else {
        request.recovery_window_in_days(recovery_days)
    };
    request.send().await.map_err(|err| error_text(&err))?;
    Ok(())
}

/// The most versions of one secret whose values are read for the history.
const MAX_SECRET_VERSIONS: usize = 20;

/// The stored versions of a secret with their values, newest first.
///
/// Secrets Manager keeps the versions that carry a staging label (current,
/// previous, pending) and, for a while, some older ones without a label.
pub async fn get_secret_history(
    client: &Client,
    secret_id: &str,
) -> Result<Vec<HistoryEntry>, String> {
    let mut versions = vec![];
    let mut next_token: Option<String> = None;

    loop {
        let page = client
            .list_secret_version_ids()
            .secret_id(secret_id)
            .include_deprecated(true)
            .max_results(100)
            .set_next_token(next_token)
            .send()
            .await
            .map_err(|err| error_text(&err))?;

        versions.extend(page.versions.unwrap_or_default());

        next_token = page.next_token;
        if next_token.is_none() {
            break;
        }
    }

    versions.sort_by_key(|version| {
        std::cmp::Reverse(version.created_date.map(|date| date.secs()).unwrap_or(0))
    });
    versions.truncate(MAX_SECRET_VERSIONS);

    // Read all the values at the same time.
    let mut reads = vec![];
    for version in &versions {
        let client = client.clone();
        let secret_id = secret_id.to_string();
        let version_id = version.version_id.clone().unwrap_or_default();
        reads.push(tokio::spawn(async move {
            client
                .get_secret_value()
                .secret_id(secret_id)
                .version_id(version_id)
                .send()
                .await
                .map_err(|err| error_text(&err))
                .map(
                    |output| match (output.secret_string, output.secret_binary) {
                        (Some(text), _) => text,
                        (None, Some(blob)) => {
                            format!("<binary secret, {} bytes>", blob.as_ref().len())
                        }
                        (None, None) => String::new(),
                    },
                )
        }));
    }

    let now = chrono::Utc::now().timestamp();
    let mut entries = vec![];
    for (version, read) in versions.into_iter().zip(reads) {
        let value = match read.await {
            Ok(value) => value,
            Err(err) => Err(err.to_string()),
        };
        let stages = version.version_stages.unwrap_or_default();
        let id = version.version_id.unwrap_or_default();

        let mut details = vec![(String::from("Version id"), id.clone())];
        if let Some(date) = version.created_date {
            details.push((String::from("Created on"), format_full(date.secs(), now)));
        }
        details.push((
            String::from("Labels"),
            if stages.is_empty() {
                String::from("None (an old version that AWS may remove)")
            } else {
                stages.join(", ")
            },
        ));
        if let Some(date) = version.last_accessed_date {
            details.push((
                String::from("Last read"),
                format!("{} (AWS records the day only)", format_secs(date.secs())),
            ));
        }
        details.push((
            String::from("Changed by"),
            String::from("Not kept by Secrets Manager. Look for PutSecretValue in CloudTrail."),
        ));

        entries.push(HistoryEntry {
            details,
            id: id.clone(),
            label: id.chars().take(8).collect(),
            date: version
                .created_date
                .map(|date| format_secs(date.secs()))
                .unwrap_or_default(),
            user: None,
            is_current: stages.iter().any(|stage| stage == "AWSCURRENT"),
            tags: if stages.is_empty() {
                vec![String::from("no label")]
            } else {
                stages
            },
            value,
        });
    }
    Ok(entries)
}

pub async fn restore_secret(client: &Client, secret_id: &str) -> Result<(), String> {
    client
        .restore_secret()
        .secret_id(secret_id)
        .send()
        .await
        .map_err(|err| error_text(&err))?;
    Ok(())
}

fn scheduled_for_deletion(name: &str) -> String {
    format!("`{name}` is scheduled for deletion. Restore it first with Ctrl-r.")
}

/// Where one secret is read from: AWS, or a table in a test.
trait SecretSource {
    /// The details of one secret (`DescribeSecret`).
    fn details(&self, name: &str) -> impl Future<Output = Result<SecretEntry, String>> + Send;

    /// The value that one secret has now (`GetSecretValue`).
    fn value(&self, name: &str) -> impl Future<Output = Result<SecretValue, String>> + Send;
}

impl SecretSource for Client {
    async fn details(&self, name: &str) -> Result<SecretEntry, String> {
        describe_secret(self, name).await
    }

    async fn value(&self, name: &str) -> Result<SecretValue, String> {
        get_secret_value(self, name).await
    }
}

/// Reads the secret `name` as it is in AWS now, to copy it: its value, and
/// the details that a copy takes over (description, KMS key and tags).
///
/// Nothing is taken from memory. A copy made with the KMS key that the list
/// showed an hour ago, or with no key because the list did not have the
/// secret, would be encrypted with the wrong key.
async fn read_to_copy<S: SecretSource>(
    source: &S,
    name: &str,
) -> Result<(SecretEntry, SecretValue), String> {
    let not_read = |err: String| format!("Could not read `{name}`. {err}");

    let value = source.value(name).await.map_err(not_read)?;
    if value.is_binary {
        return Err(String::from("Binary secrets can't be duplicated here."));
    }
    let entry = source.details(name).await.map_err(not_read)?;
    Ok((entry, value))
}

/// The request that stores `value` as a new secret called `name`, with the
/// description, the KMS key and the tags of `entry`.
fn copy_input(entry: &SecretEntry, value: &str, name: &str) -> CreateSecretInputBuilder {
    let mut input = CreateSecretInputBuilder::default()
        .name(name)
        .secret_string(value)
        .set_kms_key_id(entry.kms_key_id.clone());
    if let Some(description) = entry.description.as_deref().filter(|text| !text.is_empty()) {
        input = input.description(description);
    }
    // Tags that start with "aws:" are set by AWS and can't be copied.
    for (key, tag_value) in entry
        .tags
        .iter()
        .filter(|(key, _)| !key.starts_with("aws:"))
    {
        input = input.tags(Tag::builder().key(key).value(tag_value).build());
    }
    input
}

impl App {
    fn secrets_client(&mut self) -> Option<Client> {
        if self.sm_client.is_none() {
            self.set_error("The AWS client is not ready.");
        }
        self.sm_client.clone()
    }

    /// Reads one secret's metadata again after it changed.
    async fn refresh_secret(&mut self, client: &Client, name: &str) {
        match describe_secret(client, name).await {
            Ok(entry) => self.secrets.upsert_entry(entry),
            Err(err) => self.set_error(format!("Could not refresh `{name}`. {err}")),
        }
    }

    /// Retrieves the selected secret's value, or hides it when it is shown.
    pub async fn toggle_secret_value(&mut self) {
        let Some(name) = self.secrets.selected_name().cloned() else {
            return;
        };
        if self.secrets.values.remove(&name).is_some() {
            self.reset_details_scroll();
            return;
        }
        self.retrieve_secret_value(&name).await;
    }

    /// Reads the value of `name` from AWS and keeps it in memory, in place
    /// of a value that was read earlier. Returns false on failure.
    pub async fn retrieve_secret_value(&mut self, name: &str) -> bool {
        let Some(client) = self.secrets_client() else {
            return false;
        };
        match get_secret_value(&client, name).await {
            Ok(value) => {
                self.secrets.values.insert(name.to_string(), value);
                self.reset_details_scroll();
                true
            }
            Err(err) => {
                // A value read earlier is not kept: it would stay on screen
                // as if it were what AWS has now.
                if self.secrets.values.remove(name).is_some() {
                    self.reset_details_scroll();
                }
                self.set_error(format!("Could not retrieve `{name}`. {err}"));
                false
            }
        }
    }

    pub fn open_create_secret_form(&mut self) {
        if self.refuse_write() {
            return;
        }
        self.secrets.form = Some(SecretForm::new_create());
        self.input_mode = InputMode::Editing;
    }

    /// Opens the edit form for the selected secret. When the secret cannot be
    /// edited, the status line says why.
    ///
    /// The secret is read from AWS every time, also when its value is on
    /// screen already. That value may be an old one by now, and saving the
    /// form would put it back over what a colleague saved in the meantime.
    pub async fn open_edit_secret_form(&mut self) {
        if self.refuse_write() {
            return;
        }
        let Some(entry) = self.secrets.selected_entry().cloned() else {
            return;
        };
        if entry.deleted_date.is_some() {
            self.set_error(scheduled_for_deletion(&entry.name));
            return;
        }
        let Some(client) = self.secrets_client() else {
            return;
        };
        self.edit_secret_from(&client, entry).await;
    }

    /// Reads the secret of `entry` from `source` and opens the edit form on
    /// what was read.
    async fn edit_secret_from<S: SecretSource>(&mut self, source: &S, mut entry: SecretEntry) {
        // The description is edited in the same form, so the details are
        // read again as well. When that fails the form still opens, with
        // the description that the list has.
        //
        // The details are read before the value, not at the same time. What
        // is kept of the secret is then never newer than the value that is
        // kept, and a reload hides every value whose secret changed after
        // its details were read. A change that lands between the two
        // requests is so noticed at the next reload, and not missed.
        if let Ok(fresh) = source.details(&entry.name).await {
            self.secrets.upsert_entry(fresh.clone());
            entry = fresh;
        }

        let read = if entry.deleted_date.is_some() {
            // A colleague scheduled the deletion after the list was loaded.
            Err(scheduled_for_deletion(&entry.name))
        } else {
            source
                .value(&entry.name)
                .await
                .map_err(|err| format!("Could not retrieve `{}`. {err}", entry.name))
        };
        let value = match read {
            Ok(value) => value,
            Err(problem) => {
                // Not read, or not to be edited: a value that was read
                // earlier must not stay on screen as if it were what AWS
                // has now.
                if self.secrets.values.remove(&entry.name).is_some() {
                    self.reset_details_scroll();
                }
                self.set_error(problem);
                return;
            }
        };

        // What is on screen behind the form is the value that the form
        // starts from.
        self.secrets
            .values
            .insert(entry.name.clone(), value.clone());
        self.reset_details_scroll();
        self.edit_secret(&entry, &value);
    }

    /// Opens the edit form on a value that was just read from AWS, and
    /// remembers which version of the secret it is.
    fn edit_secret(&mut self, entry: &SecretEntry, value: &SecretValue) {
        if value.is_binary {
            self.set_error("Binary secrets can't be edited here.");
            return;
        }

        let mut form = SecretForm::new_edit(
            &entry.name,
            entry.description.as_deref().unwrap_or_default(),
            &value.text,
        );
        form.version_id = value.version_id.clone();
        self.secrets.form = Some(form);
        self.input_mode = InputMode::Editing;
    }

    /// Ctrl-s in the open form. A new secret is stored at once. A changed
    /// secret is not written here: the review box opens on the change, and
    /// the form stays open under it with the text. Returns true when the
    /// form is done and closed; on a problem the form stays open and a
    /// message says why.
    pub async fn save_secret_form(&mut self) -> bool {
        if self.refuse_write() {
            return false;
        }
        let Some(form) = self.secrets.form.clone() else {
            return true;
        };
        let name = form.name.input.trim().to_string();
        // The name of a new secret comes first: an empty name or one that
        // already exists is refused before anything else, and before AWS is
        // asked.
        if form.mode == FormMode::Create {
            if let Some(problem) = self.check_new_name(&name).problem("secret") {
                self.set_error(problem);
                return false;
            }
        }
        let value = match form.value() {
            Ok(value) => value,
            Err(err) => {
                self.set_error(err);
                return false;
            }
        };
        let description = form.description.input.trim().to_string();

        // A new secret that is too large is refused here: AWS would refuse
        // it too, with words that are harder to read.
        if form.mode == FormMode::Create {
            if let Some(over) = value.len().checked_sub(SECRET_LIMIT).filter(|o| *o > 0) {
                self.set_error(format!(
                    "The value is {} bytes: {} too large for a secret, which holds {} bytes. Nothing was stored. Make it smaller, then press Ctrl-s again.",
                    thousands(value.len()),
                    thousands(over),
                    thousands(SECRET_LIMIT),
                ));
                return false;
            }
        }

        let Some(client) = self.secrets_client() else {
            return false;
        };

        match form.mode {
            FormMode::Create => {
                let created = create_secret(&client, &name, &description, &value).await;
                self.wrote(Service::SecretsManager);
                if let Err(err) = created {
                    self.set_error(format!("Could not store the secret. {err}"));
                    return false;
                }
                self.set_info(format!("Stored new secret `{name}`."));
                self.secrets.form = None;
                self.show_saved_secret(Some(&client), &name, &value, true)
                    .await;
                true
            }
            FormMode::Edit => {
                // A secret that was deleted meanwhile is created again:
                // there is nothing to compare its value with.
                let value_changed = form.gone || !same_value(&form.original_value, &value);
                let description_changed = form.description_changed();

                if !value_changed && !description_changed {
                    self.secrets.form = None;
                    self.set_info("Nothing changed.");
                    return true;
                }
                self.open_review(SaveInput {
                    production: self.is_production(&name),
                    name,
                    current: Current::Secret {
                        text: form.original_value.clone(),
                        version_id: form.version_id.clone(),
                        description: form.original_description.clone(),
                        exists: !form.gone,
                    },
                    // The form writes key/value pairs as JSON on one line.
                    // When only the description changed, the value is not
                    // written again in another layout.
                    new_text: if value_changed {
                        value
                    } else {
                        form.original_value.clone()
                    },
                    new_description: Some(description),
                    label: String::from("Edit"),
                    writer: Writer::of_session(AwsClient::Secrets(client)),
                    on_screen: true,
                });
                // What the form says about a colleague's change goes with
                // the text into the review.
                if let Some(review) = self.review.as_mut() {
                    review.note = form.note.clone();
                    review.recreates = form.gone;
                }
                false
            }
        }
    }

    /// Puts a secret that was just saved on screen: its details from AWS,
    /// and the value with its new version details. Without a client (a
    /// test) the text that was sent is shown.
    pub(crate) async fn show_saved_secret(
        &mut self,
        client: Option<&Client>,
        name: &str,
        sent: &str,
        created: bool,
    ) {
        let mut saved = SecretValue {
            text: sent.to_string(),
            ..SecretValue::default()
        };
        if let Some(client) = client {
            self.refresh_secret(client, name).await;
            if let Ok(read) = get_secret_value(client, name).await {
                saved = read;
            }
        }
        self.secrets.values.insert(name.to_string(), saved);

        if created {
            // Clear the search so the new secret is visible, then select it.
            self.search.1.submit_message();
        }
        self.secrets.apply_filter(&self.search.1.input);
        self.secrets.select_by_name(name);
        self.reset_details_scroll();
    }

    /// Copies the secret `source` to the new name `name`: its value,
    /// description, KMS key and tags. The original is not touched and an
    /// existing name is never replaced. False when it did not work; a
    /// message says why.
    pub async fn duplicate_secret(&mut self, source: &str, name: &str) -> bool {
        if self.refuse_write() {
            return false;
        }
        let Some(client) = self.secrets_client() else {
            return false;
        };

        let (entry, value) = match read_to_copy(&client, source).await {
            Ok(read) => read,
            Err(problem) => {
                self.set_error(problem);
                return false;
            }
        };

        let sent = copy_input(&entry, &value.text, name)
            .send_with(&client)
            .await;
        self.wrote(Service::SecretsManager);
        if let Err(err) = sent {
            self.set_error(format!(
                "Could not duplicate to `{name}`. {}",
                error_text(&err)
            ));
            return false;
        }

        self.refresh_secret(&client, name).await;
        self.secrets.keep_copy_value(source, name, value.text);

        // Clear the search so the copy is visible, then select it.
        self.search.1.submit_message();
        self.secrets.apply_filter(&self.search.1.input);
        self.secrets.select_by_name(name);
        self.reset_details_scroll();
        self.set_info(format!("Duplicated `{source}` to `{name}`."));
        true
    }

    /// Deletes the selected secret the way the delete popup is set up.
    pub async fn delete_selected_secret(&mut self) {
        if self.refuse_write() {
            return;
        }
        let Some(name) = self.secrets.selected_name().cloned() else {
            return;
        };
        let Some(client) = self.secrets_client() else {
            return;
        };
        let force = self.secrets.delete.force;
        let days = self.secrets.delete.recovery_days;

        let deleted = delete_secret(&client, &name, force, days).await;
        self.wrote(Service::SecretsManager);
        if let Err(err) = deleted {
            self.set_error(format!("Could not delete `{name}`. {err}"));
            return;
        }

        if force {
            self.secrets.remove_entry(&name);
            self.set_info(format!("Deleted `{name}`."));
        } else {
            self.secrets.values.remove(&name);
            self.set_info(format!(
                "`{name}` will be deleted in {days} days. Press Ctrl-r to restore it."
            ));
            self.refresh_secret(&client, &name).await;
        }
        self.secrets.apply_filter(&self.search.1.input);
    }

    /// Cancels the scheduled deletion of the selected secret.
    pub async fn restore_selected_secret(&mut self) {
        if self.refuse_write() {
            return;
        }
        let Some(entry) = self.secrets.selected_entry().cloned() else {
            return;
        };
        if entry.deleted_date.is_none() {
            self.set_error(format!("`{}` is not scheduled for deletion.", entry.name));
            return;
        }
        let Some(client) = self.secrets_client() else {
            return;
        };
        let restored = restore_secret(&client, &entry.name).await;
        self.wrote(Service::SecretsManager);
        match restored {
            Ok(()) => {
                self.set_info(format!("Restored `{}`.", entry.name));
                self.refresh_secret(&client, &entry.name).await;
            }
            Err(err) => self.set_error(format!("Could not restore `{}`. {err}", entry.name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Args, Service};

    /// Secrets Manager with one secret selected. There is no AWS client.
    fn app() -> App {
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.secrets.set_entries(vec![SecretEntry {
            name: "qa/app/db".into(),
            description: Some("Database login".into()),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.list_select(0);
        app
    }

    fn message(app: &App) -> Option<&str> {
        app.status.as_ref().map(|status| status.text.as_str())
    }

    #[tokio::test]
    async fn the_edit_form_never_opens_on_a_value_from_memory() {
        let mut app = app();
        app.secrets.values.insert(
            "qa/app/db".into(),
            SecretValue {
                text: r#"{"user":"old"}"#.into(),
                ..SecretValue::default()
            },
        );

        // The value is on screen, but the form needs the one in AWS: with
        // no way to read it, no form opens.
        app.open_edit_secret_form().await;
        assert!(app.secrets.form.is_none());
        assert_eq!(message(&app), Some("The AWS client is not ready."));
    }

    #[tokio::test]
    async fn showing_a_value_reads_it_from_aws_every_time() {
        let mut app = app();
        app.secrets
            .values
            .insert("qa/app/db".into(), SecretValue::default());

        // A value in memory is no reason to skip the read.
        assert!(!app.retrieve_secret_value("qa/app/db").await);
        assert_eq!(message(&app), Some("The AWS client is not ready."));
    }

    #[test]
    fn the_edit_form_remembers_which_version_it_started_from() {
        let mut app = app();
        let entry = app.secrets.selected_entry().cloned().unwrap();
        let value = SecretValue {
            text: r#"{"user":"admin"}"#.into(),
            version_id: Some("11111111-2222-3333-4444-555555555555".into()),
            ..SecretValue::default()
        };

        app.edit_secret(&entry, &value);
        let form = app.secrets.form.as_ref().unwrap();
        assert_eq!(form.mode, FormMode::Edit);
        assert_eq!(form.original_value, r#"{"user":"admin"}"#);
        assert_eq!(form.description.input, "Database login");
        assert_eq!(
            form.version_id.as_deref(),
            Some("11111111-2222-3333-4444-555555555555")
        );
        assert!(matches!(app.input_mode, InputMode::Editing));
    }

    #[test]
    fn a_binary_secret_is_not_opened_in_the_form() {
        let mut app = app();
        let entry = app.secrets.selected_entry().cloned().unwrap();
        let value = SecretValue {
            text: "<binary secret, 12 bytes>".into(),
            is_binary: true,
            ..SecretValue::default()
        };

        app.edit_secret(&entry, &value);
        assert!(app.secrets.form.is_none());
        assert_eq!(message(&app), Some("Binary secrets can't be edited here."));
    }

    #[tokio::test]
    async fn a_secret_that_is_being_deleted_is_not_edited() {
        let mut app = app();
        app.secrets.entries[0].deleted_date = Some(DateTime::from_secs(1_700_000_000));

        app.open_edit_secret_form().await;
        assert!(app.secrets.form.is_none());
        assert_eq!(
            message(&app),
            Some("`qa/app/db` is scheduled for deletion. Restore it first with Ctrl-r.")
        );
    }

    use aws_sdk_secretsmanager::primitives::DateTime;
    use std::sync::Mutex;

    /// Stands in for AWS when one secret is read, and notes what is asked.
    /// A request without an answer here is refused.
    #[derive(Default)]
    struct FakeSecrets {
        details: Option<SecretEntry>,
        value: Option<SecretValue>,
        asked: Mutex<Vec<String>>,
    }

    impl FakeSecrets {
        fn answer<T: Clone>(
            &self,
            what: &str,
            name: &str,
            answer: &Option<T>,
        ) -> Result<T, String> {
            self.asked.lock().unwrap().push(format!("{what} {name}"));
            answer
                .clone()
                .ok_or_else(|| format!("AccessDeniedException: no access to the {what}"))
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl SecretSource for FakeSecrets {
        async fn details(&self, name: &str) -> Result<SecretEntry, String> {
            self.answer("details", name, &self.details)
        }

        async fn value(&self, name: &str) -> Result<SecretValue, String> {
            self.answer("value", name, &self.value)
        }
    }

    /// The secret as a colleague left it after the list was loaded.
    fn changed_by_a_colleague() -> FakeSecrets {
        FakeSecrets {
            details: Some(SecretEntry {
                name: "qa/app/db".into(),
                description: Some("Database login, new host".into()),
                kms_key_id: Some("alias/shop-key".into()),
                last_changed_date: Some(DateTime::from_secs(1_700_000_500)),
                tags: vec![
                    ("team".into(), "shop".into()),
                    ("aws:cloudformation:stack-name".into(), "shop-qa".into()),
                ],
                ..SecretEntry::default()
            }),
            value: Some(SecretValue {
                text: r#"{"user":"new"}"#.into(),
                version_id: Some("99999999-2222-3333-4444-555555555555".into()),
                stages: vec!["AWSCURRENT".into()],
                ..SecretValue::default()
            }),
            ..FakeSecrets::default()
        }
    }

    /// The selected secret, with a value in memory that was read earlier.
    fn app_showing_an_old_value() -> (App, SecretEntry) {
        let mut app = app();
        app.secrets.values.insert(
            "qa/app/db".into(),
            SecretValue {
                text: r#"{"user":"old"}"#.into(),
                ..SecretValue::default()
            },
        );
        let entry = app.secrets.selected_entry().cloned().unwrap();
        (app, entry)
    }

    #[tokio::test]
    async fn the_edit_form_starts_from_what_aws_has_now() {
        let (mut app, entry) = app_showing_an_old_value();
        let aws = changed_by_a_colleague();

        app.edit_secret_from(&aws, entry).await;
        let form = app.secrets.form.as_ref().unwrap();
        assert_eq!(form.original_value, r#"{"user":"new"}"#);
        assert_eq!(form.description.input, "Database login, new host");
        assert_eq!(
            form.version_id.as_deref(),
            Some("99999999-2222-3333-4444-555555555555")
        );

        // The panels behind the form show the same.
        assert_eq!(app.secrets.values["qa/app/db"].text, r#"{"user":"new"}"#);
        let kept = app.secrets.entry("qa/app/db").unwrap();
        assert_eq!(
            kept.last_changed_date,
            Some(DateTime::from_secs(1_700_000_500))
        );
        assert_eq!(app.secrets.entries.len(), 1);
    }

    #[tokio::test]
    async fn the_details_of_a_secret_are_read_before_its_value() {
        let (mut app, entry) = app_showing_an_old_value();
        let aws = changed_by_a_colleague();

        // In this order the details that are kept are never newer than the
        // value that is kept, which is what a reload relies on.
        app.edit_secret_from(&aws, entry).await;
        assert_eq!(aws.asked(), ["details qa/app/db", "value qa/app/db"]);
    }

    #[tokio::test]
    async fn a_secret_that_a_colleague_scheduled_for_deletion_is_not_edited() {
        let (mut app, entry) = app_showing_an_old_value();
        let mut aws = changed_by_a_colleague();
        if let Some(details) = aws.details.as_mut() {
            details.deleted_date = Some(DateTime::from_secs(1_700_000_600));
        }

        app.edit_secret_from(&aws, entry).await;
        assert!(app.secrets.form.is_none());
        assert_eq!(
            message(&app),
            Some("`qa/app/db` is scheduled for deletion. Restore it first with Ctrl-r.")
        );
        // The old value is hidden again, and the value is not asked for.
        assert!(app.secrets.values.is_empty());
        assert_eq!(aws.asked(), ["details qa/app/db"]);
        assert!(app
            .secrets
            .entry("qa/app/db")
            .unwrap()
            .deleted_date
            .is_some());
    }

    #[tokio::test]
    async fn a_value_that_cannot_be_read_opens_no_form_and_is_hidden_again() {
        let (mut app, entry) = app_showing_an_old_value();
        let aws = FakeSecrets {
            value: None,
            ..changed_by_a_colleague()
        };

        app.edit_secret_from(&aws, entry).await;
        assert!(app.secrets.form.is_none());
        assert_eq!(
            message(&app),
            Some("Could not retrieve `qa/app/db`. AccessDeniedException: no access to the value")
        );
        assert!(app.secrets.values.is_empty());
    }

    #[tokio::test]
    async fn details_that_cannot_be_read_do_not_stop_the_edit() {
        let (mut app, entry) = app_showing_an_old_value();
        let aws = FakeSecrets {
            details: None,
            ..changed_by_a_colleague()
        };

        app.edit_secret_from(&aws, entry).await;
        let form = app.secrets.form.as_ref().unwrap();
        assert_eq!(form.original_value, r#"{"user":"new"}"#);
        // The description that the list has.
        assert_eq!(form.description.input, "Database login");
    }

    #[tokio::test]
    async fn a_copy_takes_the_key_the_description_and_the_tags_that_aws_has_now() {
        let aws = changed_by_a_colleague();

        let (entry, value) = read_to_copy(&aws, "qa/app/db").await.unwrap();
        let sent = copy_input(&entry, &value.text, "uat/app/db");
        assert_eq!(sent.get_name().as_deref(), Some("uat/app/db"));
        assert_eq!(
            sent.get_secret_string().as_deref(),
            Some(r#"{"user":"new"}"#)
        );
        // Without the key AWS would encrypt the copy with its default key.
        assert_eq!(sent.get_kms_key_id().as_deref(), Some("alias/shop-key"));
        assert_eq!(
            sent.get_description().as_deref(),
            Some("Database login, new host")
        );
        // The tag that AWS set itself is left out.
        let tags: Vec<(&str, &str)> = sent
            .get_tags()
            .iter()
            .flatten()
            .map(|tag| {
                (
                    tag.key().unwrap_or_default(),
                    tag.value().unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(tags, [("team", "shop")]);
    }

    #[test]
    fn a_copy_of_a_secret_without_key_description_and_tags_sends_none() {
        let entry = SecretEntry {
            name: "qa/app/db".into(),
            description: Some(String::new()),
            ..SecretEntry::default()
        };

        let sent = copy_input(&entry, "value", "uat/app/db");
        assert_eq!(sent.get_kms_key_id(), &None);
        assert_eq!(sent.get_description(), &None);
        assert_eq!(sent.get_tags(), &None);
    }

    #[tokio::test]
    async fn a_secret_is_not_copied_when_its_details_cannot_be_read() {
        let aws = FakeSecrets {
            details: None,
            ..changed_by_a_colleague()
        };
        // Not copied with what the list has: its key may be another by now.
        assert_eq!(
            read_to_copy(&aws, "qa/app/db").await.unwrap_err(),
            "Could not read `qa/app/db`. AccessDeniedException: no access to the details"
        );

        let aws = FakeSecrets {
            value: None,
            ..changed_by_a_colleague()
        };
        assert_eq!(
            read_to_copy(&aws, "qa/app/db").await.unwrap_err(),
            "Could not read `qa/app/db`. AccessDeniedException: no access to the value"
        );
    }

    #[tokio::test]
    async fn a_binary_secret_is_not_copied() {
        let mut aws = changed_by_a_colleague();
        if let Some(value) = aws.value.as_mut() {
            value.is_binary = true;
        }
        assert_eq!(
            read_to_copy(&aws, "qa/app/db").await.unwrap_err(),
            "Binary secrets can't be duplicated here."
        );
        assert_eq!(aws.asked(), ["value qa/app/db"]);
    }
}
