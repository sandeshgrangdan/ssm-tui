//! Where this session works and what it may do: the account, the region,
//! the profile, who is signed in, whether it is production and whether it
//! is read-only.

use aws_config::SdkConfig;
use aws_sdk_ssm::{
    config::{
        interceptors::BeforeSerializationInterceptorContextRef, retry::RetryConfig, ConfigBag,
        Intercept,
    },
    error::BoxError,
};

use super::{error_text, READ_ONLY};

/// Who is signed in, as STS says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Identity {
    /// The question is on its way to AWS.
    #[default]
    Checking,
    Known {
        account: String,
        arn: String,
    },
    /// AWS did not say. Nothing is guessed in its place.
    Unknown,
}

/// The facts about this session that the header shows.
#[derive(Debug, Clone, Default)]
pub struct Session {
    /// The profile really in use: `--profile`, else the `AWS_PROFILE`
    /// variable, else none.
    pub profile: Option<String>,
    /// The region that the SDK really uses.
    pub region: Option<String>,
    pub identity: Identity,
    /// Started with `--prod`: everything here is production.
    pub prod: bool,
    /// Started with `--read-only`: nothing can be changed.
    pub read_only: bool,
}

impl Session {
    /// Is the whole session production, whatever the names say?
    pub fn is_production(&self) -> bool {
        is_production("", self.profile.as_deref(), self.prod)
    }

    /// Does the item `name` count as production in this session?
    pub fn names_production(&self, name: &str) -> bool {
        is_production(name, self.profile.as_deref(), self.prod)
    }
}

/// The profile in use: the one given with `--profile` (`None` as a word
/// stands for "not given"), else the `AWS_PROFILE` variable.
pub fn profile_in_use(option: &str, variable: Option<String>) -> Option<String> {
    let given = |name: &String| !name.trim().is_empty();
    Some(option.to_string())
        .filter(|name| name != "None")
        .filter(given)
        .or(variable.filter(given))
}

/// Does `text` have a part that says production? The parts are what stands
/// between `/`, `-`, `_` and `.`, so `/products/x` and `/dev/reproduce` do
/// not count.
///
/// A part that follows `non`, `not` or `pre` in the same level of the path
/// says the opposite: `non-prod` and `shop-pre-prod` are not production.
/// Marking them would teach a team to look past the mark. A `/` ends that:
/// in `/non/prod/x` the level `prod` stands alone, so it is production. In
/// doubt an item is marked, since a mark too many costs one typed name and
/// a mark too few costs the question before a change of production.
fn has_production_part(text: &str) -> bool {
    let is = |part: &str, words: &[&str]| words.iter().any(|word| part.eq_ignore_ascii_case(word));
    text.split('/').any(|level| {
        let mut negated = false;
        for part in level.split(['-', '_', '.']) {
            if is(part, &["prod", "production", "prd"]) && !negated {
                return true;
            }
            negated = is(part, &["non", "not", "pre"]);
        }
        false
    })
}

/// Does an item count as production? It does when its name has a part that
/// says so (`/prod/shop/env`, `shop-prd-db`), when the profile it is reached
/// through has such a part (`shop-prod`), or when `whole_session` is set
/// (`--prod`, for an account in which nothing carries the word).
///
/// For an item in another account, give the profile of that account.
pub fn is_production(name: &str, profile: Option<&str>, whole_session: bool) -> bool {
    whole_session || has_production_part(name) || profile.is_some_and(has_production_part)
}

/// Asks STS who is signed in: the account id and the ARN.
pub async fn caller_identity(client: &aws_sdk_sts::Client) -> Result<(String, String), String> {
    let answer = client
        .get_caller_identity()
        .send()
        .await
        .map_err(|err| error_text(&err))?;
    match (answer.account, answer.arn) {
        (Some(account), Some(arn)) => Ok((account, arn)),
        _ => Err(String::from("AWS did not say who is signed in.")),
    }
}

/// The second lock of read-only mode. It sits inside every AWS client and
/// stops a request that is not a plain read before it is sent, so that a
/// way to write that nobody thought of cannot write either.
#[derive(Debug)]
struct ReadOnlyLock;

/// Does this request only read? It does when its input is the input of
/// one of the reading operations below. The answer comes from the type of
/// the input alone, so nothing that a request holds (a name, a value, a
/// description, a tag) can change it. An operation that is not in the list
/// counts as writing: it is sent once, and read-only mode refuses it.
fn only_reads(context: &BeforeSerializationInterceptorContextRef<'_>) -> bool {
    use aws_sdk_secretsmanager::operation as secrets;
    use aws_sdk_ssm::operation as ssm;
    use aws_sdk_sts::operation as sts;

    let input = context.input();
    macro_rules! is_one_of {
        ($($kind:ty),+ $(,)?) => {
            $(input.downcast_ref::<$kind>().is_some())||+
        };
    }
    is_one_of!(
        ssm::get_parameter::GetParameterInput,
        ssm::get_parameters::GetParametersInput,
        ssm::get_parameters_by_path::GetParametersByPathInput,
        ssm::get_parameter_history::GetParameterHistoryInput,
        ssm::describe_parameters::DescribeParametersInput,
        ssm::list_tags_for_resource::ListTagsForResourceInput,
        secrets::list_secrets::ListSecretsInput,
        secrets::describe_secret::DescribeSecretInput,
        secrets::get_secret_value::GetSecretValueInput,
        secrets::batch_get_secret_value::BatchGetSecretValueInput,
        secrets::list_secret_version_ids::ListSecretVersionIdsInput,
        sts::get_caller_identity::GetCallerIdentityInput,
    )
}

impl Intercept for ReadOnlyLock {
    fn name(&self) -> &'static str {
        "ReadOnlyLock"
    }

    fn read_before_execution(
        &self,
        context: &BeforeSerializationInterceptorContextRef<'_>,
        _cfg: &mut ConfigBag,
    ) -> Result<(), BoxError> {
        if only_reads(context) {
            Ok(())
        } else {
            Err(READ_ONLY.into())
        }
    }
}

/// Sends every request that is not a plain read once only.
///
/// The SDK sends a request again by itself when no answer came in time. For
/// a read that is right. A write may have been done all the same, and the
/// second one would then be a second version, or a refusal ("already
/// exists") of what the first one created. So a write is sent once, and
/// whoever sent it reads again to see what AWS has.
#[derive(Debug)]
struct WriteOnce;

impl Intercept for WriteOnce {
    fn name(&self) -> &'static str {
        "WriteOnce"
    }

    fn read_before_execution(
        &self,
        context: &BeforeSerializationInterceptorContextRef<'_>,
        cfg: &mut ConfigBag,
    ) -> Result<(), BoxError> {
        if !only_reads(context) {
            // The retry strategy asks for this setting before each try, and
            // finds the one of this request before the one of the client.
            cfg.interceptor_state()
                .store_put(RetryConfig::standard().with_max_attempts(1));
        }
        Ok(())
    }
}

/// The AWS clients of one session, all built from the same settings.
#[derive(Debug, Clone)]
pub struct Clients {
    pub ssm: aws_sdk_ssm::Client,
    pub secrets: aws_sdk_secretsmanager::Client,
    pub sts: aws_sdk_sts::Client,
}

impl Clients {
    /// Builds the three clients. Each of them sends a write once only. In
    /// read-only mode each of them refuses every request that is not a
    /// plain read.
    pub fn new(config: &SdkConfig, read_only: bool) -> Self {
        let mut ssm = aws_sdk_ssm::config::Builder::from(config).interceptor(WriteOnce);
        let mut secrets =
            aws_sdk_secretsmanager::config::Builder::from(config).interceptor(WriteOnce);
        let mut sts = aws_sdk_sts::config::Builder::from(config).interceptor(WriteOnce);
        if read_only {
            ssm = ssm.interceptor(ReadOnlyLock);
            secrets = secrets.interceptor(ReadOnlyLock);
            sts = sts.interceptor(ReadOnlyLock);
        }
        Self {
            ssm: aws_sdk_ssm::Client::from_conf(ssm.build()),
            secrets: aws_sdk_secretsmanager::Client::from_conf(secrets.build()),
            sts: aws_sdk_sts::Client::from_conf(sts.build()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::aws::{parameter_store, secrets_manager};
    use aws_config::{BehaviorVersion, Region};
    use aws_sdk_ssm::types::{ParameterTier, ParameterType};

    #[test]
    fn a_name_is_production_when_one_of_its_parts_says_so() {
        for name in [
            "/prod/shop/env",
            "shop-prod-db",
            "PROD/x",
            "/shop/Production/env",
            "shop_prd_token",
            "billing.prod.key",
        ] {
            assert!(is_production(name, None, false), "{name}");
        }
        for name in [
            "/products/x",
            "/dev/reproduce",
            "/dev/shop/env",
            "prodigy",
            "",
        ] {
            assert!(!is_production(name, None, false), "{name}");
        }
    }

    #[test]
    fn a_part_that_follows_non_not_or_pre_does_not_say_production() {
        for name in [
            "non-prod",
            "shop-non-prod",
            "pre-prod",
            "shop_pre_production",
            "NON-PROD",
            "/shop/not-prd/env",
            "nonprod",
            "preprod",
        ] {
            assert!(!is_production(name, None, false), "{name}");
            assert!(!is_production("/dev/x", Some(name), false), "{name}");
        }
        // Only the part right after the word is taken back, and another
        // part can still say production.
        for name in [
            "/non-prod/shop/prod/env",
            "/prod/non-prod-copy",
            "pre-shop-prod",
            "/prod/pre",
        ] {
            assert!(is_production(name, None, false), "{name}");
        }
    }

    #[test]
    fn the_word_before_only_counts_in_the_same_level_of_the_path() {
        // A level `prod` of its own is production, whatever the level
        // above it is called.
        for name in [
            "/non/prod/x",
            "/app/pre/production/q",
            "/not/prd/x",
            "shop/pre/prod",
            "/app/non-/prod/x",
        ] {
            assert!(is_production(name, None, false), "{name}");
        }
        for name in [
            "/non-prod/app/x",
            "/app/non_prod/x",
            "/app/non.prod/x",
            "/app/non-production/x",
            "/NOT-PROD/y",
            "/pre-prod/app/x",
        ] {
            assert!(!is_production(name, None, false), "{name}");
        }
    }

    #[test]
    fn the_profile_or_the_option_makes_every_name_production() {
        assert!(is_production("/dev/shop/env", Some("shop-prod"), false));
        assert!(is_production("/dev/shop/env", Some("PRD"), false));
        assert!(!is_production("/dev/shop/env", Some("shop-dev"), false));
        assert!(!is_production("/dev/shop/env", Some("products"), false));
        assert!(is_production("/dev/shop/env", None, true));

        let session = Session {
            profile: Some("shop-prod".into()),
            ..Session::default()
        };
        assert!(session.is_production());
        assert!(session.names_production("/dev/x"));
        let session = Session::default();
        assert!(!session.is_production());
        assert!(session.names_production("/prod/x"));
        assert!(!session.names_production("/dev/x"));
    }

    #[test]
    fn the_profile_option_wins_over_the_variable() {
        let variable = || Some(String::from("from-variable"));
        assert_eq!(profile_in_use("shop", variable()).as_deref(), Some("shop"));
        assert_eq!(
            profile_in_use("None", variable()).as_deref(),
            Some("from-variable")
        );
        assert_eq!(profile_in_use("None", None), None);
        assert_eq!(profile_in_use("None", Some(String::new())), None);
    }

    /// Clients that cannot reach anything: no credentials, and an address
    /// on which nothing listens.
    fn clients(read_only: bool) -> Clients {
        let config = SdkConfig::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .endpoint_url("http://127.0.0.1:9")
            .build();
        Clients::new(&config, read_only)
    }

    #[tokio::test]
    async fn in_read_only_mode_no_function_that_writes_gets_as_far_as_aws() {
        let Clients { ssm, secrets, .. } = clients(true);

        let mut refusals = vec![
            parameter_store::put_parameter(
                "/a",
                "1".into(),
                ParameterType::String,
                ParameterTier::Standard,
                None,
                None,
                true,
                &ssm,
            )
            .await,
            secrets_manager::create_secret(&secrets, "a", "", "1").await,
            secrets_manager::put_secret_value(&secrets, "a", "1").await,
            secrets_manager::update_description(&secrets, "a", "text").await,
            secrets_manager::delete_secret(&secrets, "a", false, 7).await,
            secrets_manager::delete_secret(&secrets, "a", true, 7).await,
            secrets_manager::restore_secret(&secrets, "a").await,
        ];
        // The requests that are sent without a function of their own.
        refusals.push(
            ssm.delete_parameter()
                .name("/a")
                .send()
                .await
                .map(|_| ())
                .map_err(|err| error_text(&err)),
        );
        refusals.push(
            ssm.put_parameter()
                .name("/a")
                .value("1")
                .send()
                .await
                .map(|_| ())
                .map_err(|err| error_text(&err)),
        );
        refusals.push(
            secrets
                .create_secret()
                .name("a")
                .send()
                .await
                .map(|_| ())
                .map_err(|err| error_text(&err)),
        );

        for refusal in refusals {
            assert_eq!(refusal, Err(READ_ONLY.to_string()));
        }
    }

    #[tokio::test]
    async fn the_lock_lets_reads_through_and_is_off_without_read_only() {
        // A read is not stopped by the lock: it fails later, for want of
        // credentials.
        let Clients { ssm, secrets, sts } = clients(true);
        let read = parameter_store::describe_parameter(&ssm, "/a").await;
        assert!(!read.unwrap_err().contains("Read-only"));
        let read = secrets_manager::list_secrets(&secrets).await;
        assert!(!read.unwrap_err().contains("Read-only"));
        let read = caller_identity(&sts).await;
        assert!(!read.unwrap_err().contains("Read-only"));

        // Without read-only mode a write is not stopped by the lock either.
        let Clients { secrets, .. } = clients(false);
        let write = secrets_manager::restore_secret(&secrets, "a").await;
        assert!(!write.unwrap_err().contains("Read-only"));
    }

    use crate::app::aws::canned::{Answer, Server};

    #[tokio::test]
    async fn a_write_that_gets_no_answer_is_sent_once_in_both_services() {
        let server = Server::start(|_, _| Answer::Silent).await;
        let Clients { ssm, secrets, .. } = server.clients(false);

        let failed = parameter_store::put_parameter(
            "/a",
            "1".into(),
            ParameterType::String,
            ParameterTier::Standard,
            None,
            None,
            true,
            &ssm,
        )
        .await;
        assert!(failed.is_err());
        assert!(secrets_manager::put_secret_value(&secrets, "a", "1")
            .await
            .is_err());
        assert!(secrets_manager::create_secret(&secrets, "b", "", "1")
            .await
            .is_err());
        assert!(secrets_manager::update_description(&secrets, "a", "text")
            .await
            .is_err());
        assert!(secrets_manager::delete_secret(&secrets, "a", true, 7)
            .await
            .is_err());
        assert!(secrets_manager::restore_secret(&secrets, "a")
            .await
            .is_err());
        assert!(ssm.delete_parameter().name("/a").send().await.is_err());

        for operation in [
            "PutParameter",
            "PutSecretValue",
            "CreateSecret",
            "UpdateSecret",
            "DeleteSecret",
            "RestoreSecret",
            "DeleteParameter",
        ] {
            assert_eq!(server.count(operation), 1, "{operation}");
        }
    }

    /// Texts that look like the name of a reading operation behind the
    /// mark that the SDK prints before the input of a request.
    const LOOKS_LIKE_A_READ: [&str; 3] = [
        "[ops]:List of hosts",
        "TypeErasedBox[!Clone]:GetParameterInput { name: None }",
        "]:DescribeParameters",
    ];

    #[tokio::test]
    async fn no_text_in_a_write_makes_it_count_as_a_read() {
        let server = Server::start(|_, _| Answer::Silent).await;
        let Clients { ssm, secrets, .. } = server.clients(false);

        for (sent, text) in LOOKS_LIKE_A_READ.iter().enumerate() {
            let failed = parameter_store::put_parameter(
                text,
                text.to_string(),
                ParameterType::String,
                ParameterTier::Standard,
                Some(text),
                Some(text),
                true,
                &ssm,
            )
            .await;
            assert!(failed.is_err());
            assert!(secrets_manager::create_secret(&secrets, text, text, text)
                .await
                .is_err());
            assert!(secrets_manager::update_description(&secrets, text, text)
                .await
                .is_err());
            assert!(secrets
                .tag_resource()
                .secret_id(*text)
                .tags(
                    aws_sdk_secretsmanager::types::Tag::builder()
                        .key(*text)
                        .value(*text)
                        .build()
                )
                .send()
                .await
                .is_err());

            for operation in [
                "PutParameter",
                "CreateSecret",
                "UpdateSecret",
                "TagResource",
            ] {
                assert_eq!(server.count(operation), sent + 1, "{operation} {text}");
            }
        }
    }

    #[tokio::test]
    async fn no_text_in_a_write_gets_it_past_the_read_only_lock() {
        let server = Server::start(|_, _| Answer::Silent).await;
        let Clients { ssm, secrets, .. } = server.clients(true);

        for text in LOOKS_LIKE_A_READ {
            let refused = parameter_store::put_parameter(
                text,
                text.to_string(),
                ParameterType::String,
                ParameterTier::Standard,
                Some(text),
                Some(text),
                true,
                &ssm,
            )
            .await;
            assert_eq!(refused, Err(READ_ONLY.to_string()));
            let refused = secrets_manager::create_secret(&secrets, text, text, text).await;
            assert_eq!(refused, Err(READ_ONLY.to_string()));
            let refused = secrets_manager::update_description(&secrets, text, text).await;
            assert_eq!(refused, Err(READ_ONLY.to_string()));
        }
        assert!(server.calls().is_empty());
    }

    #[tokio::test]
    async fn every_read_that_is_used_counts_as_a_read() {
        // A read is tried three times, and the lock lets it through.
        let server = Server::start(|_, _| Answer::Silent).await;
        let Clients { ssm, secrets, sts } = server.clients(true);

        assert!(ssm.get_parameters().names("/a").send().await.is_err());
        assert!(ssm.get_parameter_history().name("/a").send().await.is_err());
        assert!(ssm.describe_parameters().send().await.is_err());
        assert!(secrets.list_secrets().send().await.is_err());
        assert!(secrets
            .get_secret_value()
            .secret_id("a")
            .send()
            .await
            .is_err());
        assert!(secrets
            .list_secret_version_ids()
            .secret_id("a")
            .send()
            .await
            .is_err());
        assert!(sts.get_caller_identity().send().await.is_err());

        for operation in [
            "GetParameters",
            "GetParameterHistory",
            "DescribeParameters",
            "ListSecrets",
            "GetSecretValue",
            "ListSecretVersionIds",
            "GetCallerIdentity",
        ] {
            assert_eq!(server.count(operation), 3, "{operation}");
        }
    }

    #[tokio::test]
    async fn a_read_that_gets_no_answer_is_still_tried_again() {
        let server = Server::start(|_, _| Answer::Silent).await;
        let Clients { ssm, secrets, .. } = server.clients(false);

        assert!(ssm.get_parameter().name("/a").send().await.is_err());
        assert_eq!(server.count("GetParameter"), 3);
        assert!(secrets
            .describe_secret()
            .secret_id("a")
            .send()
            .await
            .is_err());
        assert_eq!(server.count("DescribeSecret"), 3);
    }

    #[tokio::test]
    async fn a_write_that_aws_calls_busy_is_not_sent_twice_either() {
        // A refusal that the SDK would try again by itself.
        let server =
            Server::start(|_, _| Answer::Refused("ThrottlingException", "Rate exceeded")).await;
        let Clients { ssm, .. } = server.clients(false);
        assert!(ssm
            .put_parameter()
            .name("/a")
            .value("1")
            .send()
            .await
            .is_err());
        assert_eq!(server.count("PutParameter"), 1);
        assert!(ssm.get_parameter().name("/a").send().await.is_err());
        assert_eq!(server.count("GetParameter"), 3);
    }
}
