use aws_sdk_ssm::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};

pub mod parameter_store;
pub mod secrets_manager;

/// A short, readable message for a failed AWS call.
pub fn error_text<E, R>(err: &SdkError<E, R>) -> String
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    match (err.code(), err.message()) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (Some(code), None) => code.to_string(),
        _ => DisplayErrorContext(err).to_string(),
    }
}
