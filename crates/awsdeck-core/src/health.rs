//! The HTTP check of the project's URL: status, expected text, TLS certificate and DNS.

use std::time::{Duration, Instant};

use jiff::Timestamp;
use reqwest::{Client, tls::TlsInfo};

use crate::model::Health;

const TIMEOUT: Duration = Duration::from_secs(10);
/// Enough for a health endpoint; a larger body is not read to the end.
const MAX_BODY: usize = 64 * 1024;

pub fn client() -> Client {
    Client::builder()
        .timeout(TIMEOUT)
        .tls_info(true)
        .user_agent(concat!("awsdeck/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("a client with these settings can always be built")
}

pub async fn check(client: &Client, url: &str, expect: Option<&str>) -> Health {
    let mut health = Health::default();
    if let Ok(parsed) = reqwest::Url::parse(url)
        && let (Some(host), Some(port)) = (parsed.host_str(), parsed.port_or_known_default())
        && let Ok(addresses) = tokio::net::lookup_host((host, port)).await
    {
        health.addresses = addresses.map(|address| address.ip()).collect();
        health.addresses.dedup();
    }

    let started = Instant::now();
    let response = match client.get(url).send().await {
        Ok(response) => response,
        Err(error) => {
            health.elapsed_ms = elapsed_ms(started);
            health.error = Some(describe(&error));
            return health;
        }
    };
    health.status = Some(response.status().as_u16());
    health.certificate_expires = response
        .extensions()
        .get::<TlsInfo>()
        .and_then(TlsInfo::peer_certificate)
        .and_then(certificate_expiry);

    let mut response = response;
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len() < MAX_BODY => body.extend_from_slice(&chunk),
            Ok(_) => break,
            Err(error) => {
                health.error = Some(describe(&error));
                break;
            }
        }
    }
    health.elapsed_ms = elapsed_ms(started);
    health.body_ok = expect.map(|text| String::from_utf8_lossy(&body).contains(text));
    health
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn certificate_expiry(der: &[u8]) -> Option<Timestamp> {
    let (_, certificate) = x509_parser::parse_x509_certificate(der).ok()?;
    Timestamp::from_second(certificate.validity().not_after.timestamp()).ok()
}

/// reqwest's messages are vague ("error sending request"); the cause is in the source chain.
fn describe(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        return format!("no answer within {} s", TIMEOUT.as_secs());
    }
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        message = cause.to_string();
        source = cause.source();
    }
    message
}
