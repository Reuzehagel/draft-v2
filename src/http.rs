// The blocking HTTP plumbing every service Draft calls shares: the cloud
// **Providers**, the **Chat backend** and the Parakeet download. What a
// service is asked lives with that service; how its answer is judged lives
// here, so a non-2xx or an unparsable body reads the same whoever sent it.

use anyhow::{anyhow, Context, Result};
use serde::de::DeserializeOwned;
use std::time::Duration;

/// How much of a non-2xx body an error carries: enough for the vendor's own
/// message, not a whole HTML error page.
pub const ERROR_BODY_CHARS: usize = 500;

/// How much of a 2xx body that failed to parse an error carries.
pub const PARSE_BODY_CHARS: usize = 200;

/// A blocking client whose whole request may take at most `timeout`.
pub fn client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
        .context("build reqwest client")
}

/// The first `max_chars` of a response body, for an error or a log line.
pub fn clip(body: &str, max_chars: usize) -> String {
    body.chars().take(max_chars).collect()
}

/// Judge `service`'s answer: a non-2xx is an error naming the service, the
/// status and the start of the body; a 2xx is parsed as `T`, and a body that
/// doesn't parse is an error carrying the start of it.
pub fn read<T: DeserializeOwned>(
    service: &str,
    status: reqwest::StatusCode,
    body: &str,
) -> Result<T> {
    if !status.is_success() {
        return Err(anyhow!(
            "{service} returned {status}: {}",
            clip(body, ERROR_BODY_CHARS)
        ));
    }
    serde_json::from_str(body)
        .with_context(|| format!("parse {service} response: {}", clip(body, PARSE_BODY_CHARS)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::StatusCode;

    #[derive(Debug, serde::Deserialize)]
    struct Text {
        text: String,
    }

    #[test]
    fn a_failure_names_the_service_and_status_and_clips_the_body() {
        let body = "x".repeat(ERROR_BODY_CHARS + 50);
        let err = read::<Text>("Mistral", StatusCode::UNAUTHORIZED, &body).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.starts_with("Mistral returned 401"), "{msg}");
        assert_eq!(msg.matches('x').count(), ERROR_BODY_CHARS);
    }

    #[test]
    fn an_unparsable_answer_carries_the_start_of_its_body() {
        let body = format!("<html>{}", "y".repeat(PARSE_BODY_CHARS));
        let err = read::<Text>("Reson8", StatusCode::OK, &body).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.starts_with("parse Reson8 response: <html>"), "{msg}");
        assert_eq!(msg.matches('y').count(), PARSE_BODY_CHARS - "<html>".len());
    }

    #[test]
    fn a_success_parses() {
        let t: Text = read("Groq", StatusCode::OK, r#"{"text":"hi"}"#).unwrap();
        assert_eq!(t.text, "hi");
    }
}
