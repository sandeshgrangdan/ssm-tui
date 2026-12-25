use std::sync::OnceLock;

use aws_sdk_ssm::error::{ProvideErrorMetadata, SdkError};

#[cfg(test)]
pub mod canned;
pub mod parameter_store;
pub mod secrets_manager;
pub mod session;

/// The message of read-only mode, for every place that refuses to write.
pub const READ_ONLY: &str =
    "Read-only mode: nothing can be changed. Start without --read-only to edit.";

/// The profile that the sign-in advice names. It is set once at the start,
/// and it stays empty in tests.
static LOGIN_PROFILE: OnceLock<Option<String>> = OnceLock::new();

/// Remembers the profile of this session, so that the advice to sign in
/// again can name it.
pub fn name_profile_in_errors(profile: Option<String>) {
    let _ = LOGIN_PROFILE.set(profile);
}

/// A readable message for a failed AWS call of this session: one plain
/// sentence for the common failures, then what AWS or the SDK said.
///
/// For a client of another profile, use [`raw_error_text`] and
/// [`plain_error`] with that profile.
pub fn error_text<E, R>(err: &SdkError<E, R>) -> String
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    let profile = LOGIN_PROFILE.get().and_then(|profile| profile.as_deref());
    plain_error(&raw_error_text(err), profile)
}

/// The same for a client that can belong to another profile: with a
/// profile the advice names that one, without one it names this session's.
pub fn error_text_for<E, R>(err: &SdkError<E, R>, other_profile: Option<&str>) -> String
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    match other_profile {
        Some(profile) => other_profile_error(&raw_error_text(err), profile),
        None => error_text(err),
    }
}

/// The words of the SDK for "the request was not sent", which stand in
/// front of every problem with credentials and say nothing to a person.
const NOT_SENT: [&str; 4] = [
    "dispatch failure: ",
    "other: ",
    "an error occurred while loading credentials: ",
    "the credential provider was not enabled: ",
];

/// A problem with the login of another profile, as one sentence that names
/// the profile and the next step. `None` when the text is about something
/// else.
fn login_problem(aws_text: &str, profile: &str) -> Option<String> {
    let lower = aws_text.to_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| lower.contains(phrase));
    // AWS answered: that is no problem of the profile on this computer.
    if service_code(aws_text).is_some() {
        return None;
    }
    let sign_in = format!("Run: aws sso login --profile {profile}, then try again.");

    // An SSO profile that was never signed in on this computer has no
    // file with a token.
    if says(&["sso/cache", "sso\\cache", "cached sso token"]) {
        return Some(format!("The profile {profile} is not signed in. {sign_in}"));
    }
    if recognise(aws_text) == Some(Trouble::LoginExpired) {
        return Some(format!(
            "The login of the profile {profile} has expired. {sign_in}"
        ));
    }
    // A profile that is written in a way that does not work. What the SDK
    // says names the line to correct.
    let badly_written = says(&[
        "was not defined",
        "could not be built",
        "invalid",
        "not supported",
        "infinite loop",
        "was not found",
    ]);
    if !badly_written
        && (says(&["did not contain credential information"])
            || recognise(aws_text) == Some(Trouble::NoCredentials))
    {
        return Some(format!(
            "The profile {profile} has no credentials. Add keys or a login to it in the AWS config file, then try again."
        ));
    }
    if badly_written || says(&["credential", "profile", "sso"]) {
        let mut detail = aws_text;
        while let Some(rest) = NOT_SENT.iter().find_map(|start| detail.strip_prefix(start)) {
            detail = rest;
        }
        return Some(format!(
            "The profile {profile} can't sign in. Check it in the AWS config file. {detail}"
        ));
    }
    None
}

/// A readable message for a failed call with the clients of another
/// profile. A problem with its login gets one sentence that names the
/// profile; the chain of what the SDK tried is left out, because it names
/// nothing that a person can act on.
pub fn other_profile_error(aws_text: &str, profile: &str) -> String {
    if aws_text.contains(READ_ONLY) {
        return READ_ONLY.to_string();
    }
    if let Some(sentence) = login_problem(aws_text, profile) {
        return sentence;
    }
    match recognise(aws_text) {
        Some(Trouble::LoginExpired) => format!(
            "The login of the profile {profile} has expired. Sign in again (with SSO: aws sso login --profile {profile}), then press r. {aws_text}"
        ),
        Some(Trouble::NotAllowed) => format!(
            "AWS refused this: the profile {profile} is not allowed to do it. {aws_text}"
        ),
        Some(trouble) => format!("{} {aws_text}", trouble.sentence(Some(profile))),
        None => aws_text.to_string(),
    }
}

/// What AWS answered as `Code: message`, or the chain of low-level causes
/// when there was no answer.
pub fn raw_error_text<E, R>(err: &SdkError<E, R>) -> String
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    match (err.code(), err.message()) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (Some(code), None) => code.to_string(),
        // No answer from AWS at all (no network, no credentials...).
        _ => error_chain(err),
    }
}

/// A failure that happens often enough to get a sentence of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The login was good once and is not any more.
    LoginExpired,
    /// The SDK found no credentials anywhere.
    NoCredentials,
    /// AWS answered that this login may not do it.
    NotAllowed,
    /// AWS answered that it gets too many requests.
    Busy,
    /// No answer within the time limit.
    NoAnswer,
    /// No connection to AWS at all.
    Unreachable,
}

/// The error code at the start of `Code: message`, when AWS answered.
fn service_code(text: &str) -> Option<&str> {
    let code = text.split_once(": ").map_or(text, |(code, _)| code);
    let is_code = code.starts_with(|c: char| c.is_ascii_uppercase())
        && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
    is_code.then_some(code)
}

/// Recognises a common failure in the text of an AWS error, as
/// [`raw_error_text`] gives it.
pub fn recognise(text: &str) -> Option<Trouble> {
    let lower = text.to_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| lower.contains(phrase));

    if let Some(code) = service_code(text) {
        // AWS answered. Only the code and the wording of AWS count: a name
        // in the message, such as /dev/app/timeout, must not be taken for
        // a network problem.
        return match code {
            "ExpiredToken" | "ExpiredTokenException" | "RequestExpired" => {
                Some(Trouble::LoginExpired)
            }
            "AccessDenied" | "AccessDeniedException" => Some(Trouble::NotAllowed),
            "ThrottlingException" | "Throttling" | "TooManyRequestsException" => {
                Some(Trouble::Busy)
            }
            _ if says(&["is not authorized to perform"]) => Some(Trouble::NotAllowed),
            _ if says(&["rate exceeded"]) => Some(Trouble::Busy),
            _ => None,
        };
    }

    // No answer from AWS: the texts of the SDK. A sign-in that ran out shows
    // up here when the SDK cannot get new credentials from it (SSO, `aws
    // login`).
    if says(&[
        "expiredtoken",
        "token has expired",
        "token is expired",
        "session has expired",
        "cannot be refreshed",
        "request is expired",
    ]) {
        Some(Trouble::LoginExpired)
    } else if says(&[
        "no credentials found in chain",
        "no providers in chain provided credentials",
        "the credential provider was not enabled",
    ]) {
        Some(Trouble::NoCredentials)
    } else if says(&["is not authorized to perform", "accessdenied"]) {
        Some(Trouble::NotAllowed)
    } else if says(&["throttling", "toomanyrequests", "rate exceeded"]) {
        Some(Trouble::Busy)
    } else if says(&["timed out", "timeout"]) {
        Some(Trouble::NoAnswer)
    } else if says(&["credential"]) {
        // Another problem with the credentials (a profile that does not
        // exist, a broken SSO cache...). It is not the network, although the
        // SDK reports it as a request that could not be sent.
        None
    } else if says(&[
        "dispatch failure",
        "connection refused",
        "connect error",
        "dns error",
        "failed to lookup address",
        "network is unreachable",
    ]) {
        Some(Trouble::Unreachable)
    } else {
        None
    }
}

impl Trouble {
    /// What happened and what to do next, in one plain sentence or two.
    /// `profile` is the AWS profile in use, to name it in the advice.
    pub fn sentence(self, profile: Option<&str>) -> String {
        match self {
            Trouble::LoginExpired => {
                let option = profile.map_or(String::new(), |name| format!(" --profile {name}"));
                format!(
                    "Your AWS login has expired. Sign in again (with SSO: aws sso login{option}), then press r."
                )
            }
            Trouble::NoCredentials => String::from(
                "No AWS credentials were found. Start with --profile NAME, or sign in first.",
            ),
            Trouble::NotAllowed => {
                String::from("AWS refused this: your login is not allowed to do it.")
            }
            Trouble::Busy => {
                String::from("AWS is busy (too many requests). Wait a moment, then try again.")
            }
            Trouble::NoAnswer => String::from(
                "AWS did not answer in time. Check the network or the VPN, then try again.",
            ),
            Trouble::Unreachable => {
                String::from("Could not reach AWS. Check the network or the VPN.")
            }
        }
    }
}

/// Puts one plain sentence in front of the text of an AWS error when it is
/// a common failure. The text of AWS stays after it, so nothing is hidden.
/// Any other error comes back as it is.
pub fn plain_error(aws_text: &str, profile: Option<&str>) -> String {
    // The second lock of read-only mode stopped the request. The SDK wraps
    // that in the words of a request that could not be built.
    if aws_text.contains(READ_ONLY) {
        return READ_ONLY.to_string();
    }
    match recognise(aws_text) {
        Some(trouble) => format!("{} {aws_text}", trouble.sentence(profile)),
        None => aws_text.to_string(),
    }
}

/// An error and its causes as one readable line, without repeating a cause
/// that the message above it already quotes.
pub fn error_chain(err: &dyn std::error::Error) -> String {
    let mut parts: Vec<String> = vec![];
    let mut current = Some(err);
    while let Some(error) = current {
        let text = error.to_string();
        if !text.is_empty() && !parts.iter().any(|part| part.contains(&text)) {
            parts.push(text);
        }
        current = error.source();
    }
    parts.join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{error::Error, fmt};

    #[derive(Debug)]
    struct Layer(&'static str, Option<Box<Layer>>);

    impl fmt::Display for Layer {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "{}", self.0)
        }
    }

    impl Error for Layer {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            self.1
                .as_deref()
                .map(|layer| layer as &(dyn Error + 'static))
        }
    }

    const USER: &str = "arn:aws:sts::123456789012:assumed-role/DemoAdmin/demo.user";

    #[test]
    fn an_expired_login_is_recognised_in_what_aws_and_the_sdk_say() {
        for text in [
            // AWS, as the two JSON services and STS answer.
            "ExpiredTokenException: The security token included in the request is expired",
            "ExpiredToken: The security token included in the request is expired",
            "RequestExpired: Request has expired.",
            "ExpiredTokenException",
            // The SDK, when it cannot get credentials from a sign-in that
            // ran out (aws-config 1.14.0: sso/token.rs, login/token.rs,
            // login.rs).
            "dispatch failure: other: an error occurred while loading credentials: the SSO token has expired and cannot be refreshed",
            "dispatch failure: other: unexpected credentials error: cached Login token is expired",
            "dispatch failure: other: Your session has expired. Please reauthenticate.",
            // STS, when the SDK assumes a role with a login that ran out.
            "dispatch failure: other: an error occurred while loading credentials: ExpiredToken: The security token included in the request is expired",
        ] {
            assert_eq!(recognise(text), Some(Trouble::LoginExpired), "{text}");
        }
    }

    #[test]
    fn the_advice_to_sign_in_names_the_profile_only_when_one_is_in_use() {
        let aws = "ExpiredTokenException: The security token included in the request is expired";
        assert_eq!(
            plain_error(aws, Some("shop-prod")),
            format!("Your AWS login has expired. Sign in again (with SSO: aws sso login --profile shop-prod), then press r. {aws}")
        );
        assert_eq!(
            plain_error(aws, None),
            format!("Your AWS login has expired. Sign in again (with SSO: aws sso login), then press r. {aws}")
        );
    }

    #[test]
    fn each_common_failure_gets_its_sentence_and_keeps_the_text_of_aws() {
        let denied = format!("AccessDeniedException: User: {USER} is not authorized to perform: ssm:PutParameter on resource: arn:aws:ssm:us-east-1:123456789012:parameter/prod/shop/env because no identity-based policy allows the ssm:PutParameter action");
        let cases = [
            (
                "dispatch failure: other: the credential provider was not enabled: no providers in chain provided credentials",
                "No AWS credentials were found. Start with --profile NAME, or sign in first.",
            ),
            (
                // As aws-config 1.14.0 says it, seen in the real binary.
                "dispatch failure: other: the credential provider was not enabled: no credentials found in chain. Attempted:\nEnvironment: the credential provider was not enabled: environment variable not set\nProfile: the credential provider was not enabled",
                "No AWS credentials were found. Start with --profile NAME, or sign in first.",
            ),
            (
                denied.as_str(),
                "AWS refused this: your login is not allowed to do it.",
            ),
            (
                "AccessDenied: Access denied",
                "AWS refused this: your login is not allowed to do it.",
            ),
            (
                "ValidationException: User: x is not authorized to perform: kms:Decrypt",
                "AWS refused this: your login is not allowed to do it.",
            ),
            (
                "ThrottlingException: Rate exceeded",
                "AWS is busy (too many requests). Wait a moment, then try again.",
            ),
            (
                "Throttling: Rate exceeded",
                "AWS is busy (too many requests). Wait a moment, then try again.",
            ),
            (
                "TooManyRequestsException",
                "AWS is busy (too many requests). Wait a moment, then try again.",
            ),
            (
                "InternalFailure: Rate exceeded",
                "AWS is busy (too many requests). Wait a moment, then try again.",
            ),
            (
                "request has timed out: operation timeout (all attempts including retries) occurred after 30s",
                "AWS did not answer in time. Check the network or the VPN, then try again.",
            ),
            (
                "dispatch failure: timeout: error trying to connect: HTTP connect timeout occurred after 5s",
                "AWS did not answer in time. Check the network or the VPN, then try again.",
            ),
            (
                "dispatch failure: io error: client error (Connect): tcp connect error: Connection refused (os error 111)",
                "Could not reach AWS. Check the network or the VPN.",
            ),
            (
                "dispatch failure: io error: client error (Connect): dns error: failed to lookup address information: Name or service not known",
                "Could not reach AWS. Check the network or the VPN.",
            ),
            (
                "dispatch failure",
                "Could not reach AWS. Check the network or the VPN.",
            ),
        ];
        for (aws, sentence) in cases {
            assert_eq!(plain_error(aws, None), format!("{sentence} {aws}"), "{aws}");
        }
    }

    #[test]
    fn any_other_error_is_left_as_it_is() {
        for text in [
            "ParameterNotFound: The parameter /a was not found.",
            "ValidationException: The parameter /dev/app/timeout is not valid json.",
            "ParameterAlreadyExists: /dev/connection-refused/dns already exists.",
            "ResourceNotFoundException: Secrets Manager can't find the secret dev/expired-token.",
            // A problem with the credentials that is not the network.
            "dispatch failure: other: the credentials provider was not properly configured: ProfileFile provider could not be built: profile `nope` was not defined",
            "The request stopped early.",
            "",
        ] {
            assert_eq!(recognise(text), None, "{text}");
            assert_eq!(plain_error(text, Some("shop")), text);
        }
    }

    #[test]
    fn a_request_that_the_read_only_lock_stopped_gives_the_plain_message() {
        let text = format!("failed to construct request: interceptor error: {READ_ONLY}");
        assert_eq!(plain_error(&text, None), READ_ONLY);
    }

    #[test]
    fn a_failed_call_of_the_sdk_gets_its_sentence() {
        use aws_sdk_ssm::{error::ErrorMetadata, operation::get_parameter::GetParameterError};

        let answer = |code: &str, message: &str| -> SdkError<GetParameterError, ()> {
            SdkError::service_error(
                GetParameterError::generic(
                    ErrorMetadata::builder().code(code).message(message).build(),
                ),
                (),
            )
        };
        let expired = answer(
            "ExpiredTokenException",
            "The security token included in the request is expired",
        );
        assert_eq!(
            raw_error_text(&expired),
            "ExpiredTokenException: The security token included in the request is expired"
        );
        assert!(error_text(&expired).starts_with("Your AWS login has expired. Sign in again"));
        assert!(error_text(&expired).ends_with(&raw_error_text(&expired)));

        let silent: SdkError<GetParameterError, ()> = SdkError::timeout_error("timed out");
        assert_eq!(
            error_text(&silent),
            "AWS did not answer in time. Check the network or the VPN, then try again. request has timed out"
        );
    }

    #[test]
    fn error_chain_joins_the_causes_once() {
        let refused = Layer("Connection refused (os error 111)", None);
        let connect = Layer(
            "tcp connect error: Connection refused (os error 111)",
            Some(Box::new(refused)),
        );
        let top = Layer("dispatch failure", Some(Box::new(connect)));
        assert_eq!(
            error_chain(&top),
            "dispatch failure: tcp connect error: Connection refused (os error 111)"
        );
    }

    #[test]
    fn a_login_problem_of_another_profile_names_that_profile_and_the_next_step() {
        let cases = [
            (
                // A profile with a region and nothing else (aws-config 1.14.0).
                "dispatch failure: other: the credential provider was not enabled: profile `nokeys` did not contain credential information",
                "The profile shop-prod has no credentials. Add keys or a login to it in the AWS config file, then try again.",
            ),
            (
                "dispatch failure: other: the credential provider was not enabled: no credentials found in chain. Attempted:\nEnvironment: the credential provider was not enabled: environment variable not set",
                "The profile shop-prod has no credentials. Add keys or a login to it in the AWS config file, then try again.",
            ),
            (
                // An SSO profile that was never signed in on this computer.
                "dispatch failure: other: an error occurred while loading credentials: failed to read `/home/me/.aws/sso/cache/86ea.json`: No such file or directory (os error 2)",
                "The profile shop-prod is not signed in. Run: aws sso login --profile shop-prod, then try again.",
            ),
            (
                "dispatch failure: other: an error occurred while loading credentials: the SSO token has expired and cannot be refreshed",
                "The login of the profile shop-prod has expired. Run: aws sso login --profile shop-prod, then try again.",
            ),
            (
                // A role profile whose source profile does not exist: what
                // the SDK says names the line to correct, without the words
                // in front of it.
                "dispatch failure: other: the credential provider was not enabled: profile `base` was not defined: could not find source profile base referenced from shop-prod",
                "The profile shop-prod can't sign in. Check it in the AWS config file. profile `base` was not defined: could not find source profile base referenced from shop-prod",
            ),
            (
                "dispatch failure: other: profile file credentials provider initialization error already taken",
                "The profile shop-prod can't sign in. Check it in the AWS config file. profile file credentials provider initialization error already taken",
            ),
        ];
        for (aws, expected) in cases {
            assert_eq!(other_profile_error(aws, "shop-prod"), expected, "{aws}");
        }
    }

    #[test]
    fn what_aws_answers_to_another_profile_keeps_its_text_and_names_the_profile() {
        let expired =
            "ExpiredTokenException: The security token included in the request is expired";
        assert_eq!(
            other_profile_error(expired, "shop-prod"),
            format!("The login of the profile shop-prod has expired. Sign in again (with SSO: aws sso login --profile shop-prod), then press r. {expired}")
        );
        // A name with "profile" or "credential" in it is no login problem.
        let denied = "AccessDeniedException: User: x is not authorized to perform: ssm:GetParameter on resource: parameter/shop/profile/credentials";
        assert_eq!(
            other_profile_error(denied, "shop-prod"),
            format!("AWS refused this: the profile shop-prod is not allowed to do it. {denied}")
        );
        let missing = "ParameterNotFound: no such parameter";
        assert_eq!(other_profile_error(missing, "shop-prod"), missing);
        let no_network = "dispatch failure: io error: connection refused";
        assert_eq!(
            other_profile_error(no_network, "shop-prod"),
            format!("Could not reach AWS. Check the network or the VPN. {no_network}")
        );
        assert_eq!(
            other_profile_error(&format!("failed to construct request: {READ_ONLY}"), "x"),
            READ_ONLY
        );
    }
}
