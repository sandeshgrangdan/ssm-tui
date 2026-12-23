use aws_sdk_secretsmanager::{types::Tag, Client};

use crate::app::{
    aws::error_text,
    history::{format_full, format_secs, HistoryEntry},
    input::user_input::InputMode,
    secrets::{
        form::{same_value, FormMode, SecretForm},
        SecretEntry, SecretValue,
    },
    App,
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

    /// Makes sure the value of `name` is in memory. Returns false on failure.
    pub async fn retrieve_secret_value(&mut self, name: &str) -> bool {
        if self.secrets.values.contains_key(name) {
            return true;
        }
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
                self.set_error(format!("Could not retrieve `{name}`. {err}"));
                false
            }
        }
    }

    pub fn open_create_secret_form(&mut self) {
        self.secrets.form = Some(SecretForm::new_create());
        self.input_mode = InputMode::Editing;
    }

    /// Opens the edit form for the selected secret. When the secret cannot be
    /// edited, the status line says why.
    pub async fn open_edit_secret_form(&mut self) {
        let Some(entry) = self.secrets.selected_entry().cloned() else {
            return;
        };
        if entry.deleted_date.is_some() {
            self.set_error(format!(
                "`{}` is scheduled for deletion. Restore it first with Ctrl-r.",
                entry.name
            ));
            return;
        }
        if !self.retrieve_secret_value(&entry.name).await {
            return;
        }
        let Some(value) = self.secrets.values.get(&entry.name) else {
            return;
        };
        if value.is_binary {
            self.set_error("Binary secrets can't be edited here.");
            return;
        }

        self.secrets.form = Some(SecretForm::new_edit(
            &entry.name,
            entry.description.as_deref().unwrap_or_default(),
            &value.text,
        ));
        self.input_mode = InputMode::Editing;
    }

    /// Saves the open form. Returns true when the form is done and can close;
    /// on a problem the form stays open and the status line says why.
    pub async fn save_secret_form(&mut self) -> bool {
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

        let Some(client) = self.secrets_client() else {
            return false;
        };

        match form.mode {
            FormMode::Create => {
                if let Err(err) = create_secret(&client, &name, &description, &value).await {
                    self.set_error(format!("Could not store the secret. {err}"));
                    return false;
                }
                self.set_info(format!("Stored new secret `{name}`."));
            }
            FormMode::Edit => {
                let value_changed = !same_value(&form.original_value, &value);
                let description_changed = form.description_changed();

                if !value_changed && !description_changed {
                    self.secrets.form = None;
                    self.set_info("Nothing changed.");
                    return true;
                }
                if value_changed {
                    if let Err(err) = put_secret_value(&client, &name, &value).await {
                        self.set_error(format!("Could not save the secret value. {err}"));
                        return false;
                    }
                }
                if description_changed {
                    if let Err(err) = update_description(&client, &name, &description).await {
                        self.set_error(format!("Could not save the description. {err}"));
                        return false;
                    }
                }
                self.set_info(format!("Saved `{name}`."));
            }
        }

        self.secrets.form = None;
        self.refresh_secret(&client, &name).await;

        // Show the value that was just saved, with its new version details.
        let saved = match get_secret_value(&client, &name).await {
            Ok(saved) => saved,
            Err(_) => SecretValue {
                text: value,
                ..SecretValue::default()
            },
        };
        self.secrets.values.insert(name.clone(), saved);

        if form.mode == FormMode::Create {
            // Clear the search so the new secret is visible, then select it.
            self.search.1.submit_message();
        }
        self.secrets.apply_filter(&self.search.1.input);
        self.secrets.select_by_name(&name);
        self.reset_details_scroll();
        true
    }

    /// Copies the secret `source` to the new name `name`: its value,
    /// description, KMS key and tags. The original is not touched and an
    /// existing name is never replaced. False when it did not work; a
    /// message says why.
    pub async fn duplicate_secret(&mut self, source: &str, name: &str) -> bool {
        let Some(client) = self.secrets_client() else {
            return false;
        };

        let value = match get_secret_value(&client, source).await {
            Ok(value) if value.is_binary => {
                self.set_error("Binary secrets can't be duplicated here.");
                return false;
            }
            Ok(value) => value,
            Err(err) => {
                self.set_error(format!("Could not read `{source}`. {err}"));
                return false;
            }
        };

        let entry = self.secrets.entry(source).cloned().unwrap_or_default();
        let mut request = client
            .create_secret()
            .name(name)
            .secret_string(&value.text)
            .set_kms_key_id(entry.kms_key_id.clone());
        if let Some(description) = entry.description.as_deref().filter(|text| !text.is_empty()) {
            request = request.description(description);
        }
        // Tags that start with "aws:" are set by AWS and can't be copied.
        for (key, tag_value) in entry
            .tags
            .iter()
            .filter(|(key, _)| !key.starts_with("aws:"))
        {
            request = request.tags(Tag::builder().key(key).value(tag_value).build());
        }
        if let Err(err) = request.send().await {
            self.set_error(format!(
                "Could not duplicate to `{name}`. {}",
                error_text(&err)
            ));
            return false;
        }

        self.refresh_secret(&client, name).await;
        self.secrets.values.insert(
            name.to_string(),
            SecretValue {
                text: value.text,
                ..SecretValue::default()
            },
        );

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
        let Some(name) = self.secrets.selected_name().cloned() else {
            return;
        };
        let Some(client) = self.secrets_client() else {
            return;
        };
        let force = self.secrets.delete.force;
        let days = self.secrets.delete.recovery_days;

        if let Err(err) = delete_secret(&client, &name, force, days).await {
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
        match restore_secret(&client, &entry.name).await {
            Ok(()) => {
                self.set_info(format!("Restored `{}`.", entry.name));
                self.refresh_secret(&client, &entry.name).await;
            }
            Err(err) => self.set_error(format!("Could not restore `{}`. {err}", entry.name)),
        }
    }
}
