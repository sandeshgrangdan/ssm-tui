//! For tests: a pretend AWS on this computer that speaks HTTP, so that a
//! test runs the real AWS clients with their real settings (retries, time
//! limits, the read-only lock) and sees every request that they send.
//!
//! It listens on 127.0.0.1 only, on a port that the system picks.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use aws_config::{BehaviorVersion, Region, SdkConfig};
use aws_sdk_ssm::config::{
    retry::RetryConfig, timeout::TimeoutConfig, Credentials, SharedCredentialsProvider,
};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::session::Clients;

/// What the pretend AWS does with one request.
#[derive(Debug, Clone)]
pub enum Answer {
    /// The answer of a request that worked, as JSON.
    Ok(Value),
    /// The answer of a request that worked, as XML: STS speaks it.
    Xml(String),
    /// A refusal: the error code and its message.
    Refused(&'static str, &'static str),
    /// No answer at all: the request arrived, and the line stays silent.
    Silent,
}

type Handler = dyn Fn(&str, &Value) -> Answer + Send + Sync;

/// A pretend AWS. `calls()` lists every request that reached it.
pub struct Server {
    address: String,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    /// The access key id that signed each request, in order.
    signers: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Starts it. `handler` gets the operation (`PutParameter`) and the
    /// request, and says what to answer.
    pub async fn start(handler: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(Mutex::new(vec![]));
        let handler: Arc<Handler> = Arc::new(handler);
        let signers = Arc::new(Mutex::new(vec![]));

        let log = calls.clone();
        let signed = signers.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, handler.clone(), log.clone(), signed.clone()));
            }
        });
        Self {
            address,
            calls,
            signers,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// The access key id that signed each request so far: it says which
    /// account a request really went to.
    pub fn signers(&self) -> Vec<String> {
        self.signers.lock().unwrap().clone()
    }

    /// The clients of a session that talks to this server. An attempt gets
    /// a fraction of a second, so that a test of a silent AWS is quick.
    pub fn clients(&self, read_only: bool) -> Clients {
        Clients::new(&self.config(), read_only)
    }

    pub fn config(&self) -> SdkConfig {
        SdkConfig::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .endpoint_url(&self.address)
            .credentials_provider(SharedCredentialsProvider::new(Credentials::new(
                "testing", "testing", None, None, "test",
            )))
            // As the app sets them, only shorter.
            .retry_config(RetryConfig::standard().with_initial_backoff(Duration::from_millis(10)))
            .timeout_config(
                TimeoutConfig::builder()
                    .connect_timeout(Duration::from_secs(2))
                    .operation_attempt_timeout(Duration::from_millis(250))
                    .operation_timeout(Duration::from_secs(5))
                    .build(),
            )
            .build()
    }

    /// Every request so far: the operation and what was sent.
    pub fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }

    /// The operations so far, in order.
    pub fn operations(&self) -> Vec<String> {
        self.calls().into_iter().map(|call| call.0).collect()
    }

    /// How often `operation` was asked for.
    pub fn count(&self, operation: &str) -> usize {
        self.operations()
            .iter()
            .filter(|name| *name == operation)
            .count()
    }

    /// The requests of one operation.
    pub fn sent(&self, operation: &str) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter(|call| call.0 == operation)
            .map(|call| call.1)
            .collect()
    }
}

/// Reads one request from `stream`: its operation and its JSON. `None`
/// when the client closed the line.
async fn read_request(
    stream: &mut TcpStream,
    kept: &mut Vec<u8>,
) -> Option<(String, Value, String)> {
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = kept.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&kept[..end]).to_string();
            let header = |name: &str| {
                head.lines().find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case(name)
                        .then(|| value.trim().to_string())
                })
            };
            let length: usize = header("content-length")
                .and_then(|length| length.parse().ok())
                .unwrap_or(0);
            let body_start = end + 4;
            while kept.len() < body_start + length {
                let read = stream.read(&mut chunk).await.ok().filter(|n| *n > 0)?;
                kept.extend_from_slice(&chunk[..read]);
            }
            let body = kept[body_start..body_start + length].to_vec();
            kept.drain(..body_start + length);

            // "AmazonSSM.PutParameter", "secretsmanager.PutSecretValue".
            let target = header("x-amz-target").unwrap_or_default();
            let operation = match target.rsplit_once('.') {
                Some((_, operation)) => operation.to_string(),
                // STS sends a form: Action=GetCallerIdentity&...
                None => String::from_utf8_lossy(&body)
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("Action="))
                    .unwrap_or_default()
                    .to_string(),
            };
            let json = serde_json::from_slice(&body).unwrap_or(Value::Null);
            // "AWS4-HMAC-SHA256 Credential=KEYID/20261224/us-east-1/ssm/…"
            let signer = header("authorization")
                .and_then(|value| {
                    let (_, rest) = value.split_once("Credential=")?;
                    Some(rest.split('/').next()?.to_string())
                })
                .unwrap_or_default();
            return Some((operation, json, signer));
        }
        let read = stream.read(&mut chunk).await.ok().filter(|n| *n > 0)?;
        kept.extend_from_slice(&chunk[..read]);
    }
}

async fn serve(
    mut stream: TcpStream,
    handler: Arc<Handler>,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    signers: Arc<Mutex<Vec<String>>>,
) {
    let mut kept = vec![];
    while let Some((operation, request, signer)) = read_request(&mut stream, &mut kept).await {
        signers.lock().unwrap().push(signer);
        calls
            .lock()
            .unwrap()
            .push((operation.clone(), request.clone()));
        let mut kind = "application/x-amz-json-1.1";
        let (status, body) = match handler(&operation, &request) {
            Answer::Ok(body) => ("200 OK", body.to_string()),
            Answer::Xml(body) => {
                kind = "text/xml";
                ("200 OK", body)
            }
            Answer::Refused(code, message) => (
                "400 Bad Request",
                serde_json::json!({"__type": code, "message": message}).to_string(),
            ),
            Answer::Silent => {
                // Keeps the line open and says nothing, until the client
                // gives up and closes it.
                let mut rest = [0u8; 64];
                while stream.read(&mut rest).await.is_ok_and(|n| n > 0) {}
                return;
            }
        };
        let answer = format!(
            "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        if stream.write_all(answer.as_bytes()).await.is_err() {
            return;
        }
    }
}
