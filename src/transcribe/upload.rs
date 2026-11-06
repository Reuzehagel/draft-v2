// The one cloud upload every keyed **Provider** makes: the clip as a WAV,
// POSTed with the user's key, answered with a top-level "text" field. A
// Provider differs only in what it asks — its endpoint, how the key is sent,
// and the fields around the audio — and says that as a `Request`, fixed at
// construction with the **Vocabulary hint** already rendered into it.

use anyhow::{Context, Result};
use reqwest::blocking::multipart::{Form, Part};
use serde::Deserialize;

use super::Transcriber;
use crate::config::Provider;

/// The multipart field the audio rides in, and how it is named and typed.
const AUDIO_FIELD: &str = "file";
const AUDIO_FILE_NAME: &str = "clip.wav";
const AUDIO_MIME: &str = "audio/wav";

/// Everything a Provider sends beside the audio itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Request {
    pub endpoint: &'static str,
    pub auth: Auth,
    pub query: Vec<(&'static str, String)>,
    pub body: Body,
}

/// How the key is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Auth {
    /// `Authorization: Bearer <key>`.
    Bearer,
    /// `Authorization: <scheme> <key>`.
    Scheme(&'static str),
    /// The bare key in a header of its own.
    Header(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Body {
    /// A multipart form: these text fields, the audio, then these, each in
    /// order.
    Form {
        before_audio: Vec<TextField>,
        after_audio: Vec<TextField>,
    },
    /// The WAV alone, as `application/octet-stream`.
    Wav,
}

/// A multipart text field: its name and value.
pub(super) type TextField = (&'static str, String);

/// A keyed cloud Provider: its `Request`, and the key and client to send it
/// with.
pub(super) struct Upload {
    provider: Provider,
    request: Request,
    api_key: String,
    client: reqwest::blocking::Client,
}

impl Upload {
    pub fn new(
        provider: Provider,
        request: Request,
        api_key: String,
        client: reqwest::blocking::Client,
    ) -> Self {
        Self {
            provider,
            request,
            api_key,
            client,
        }
    }
}

#[derive(Debug, Deserialize)]
struct TextResponse {
    text: String,
}

impl Transcriber for Upload {
    fn provider(&self) -> Provider {
        self.provider
    }

    fn transcribe(&self, samples: &[f32]) -> Result<String> {
        let service = self.provider.label();
        let wav = crate::audio::wav::encode(samples)
            .with_context(|| format!("encode WAV for {service} upload"))?;
        let Request {
            endpoint,
            auth,
            query,
            body,
        } = &self.request;

        let mut req = self.client.post(*endpoint).query(query);
        req = match *auth {
            Auth::Bearer => req.bearer_auth(&self.api_key),
            Auth::Scheme(scheme) => req.header(
                reqwest::header::AUTHORIZATION,
                format!("{scheme} {}", self.api_key),
            ),
            Auth::Header(name) => req.header(name, &self.api_key),
        };
        req = match body {
            Body::Wav => req
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .body(wav),
            Body::Form {
                before_audio,
                after_audio,
            } => {
                let audio = Part::bytes(wav)
                    .file_name(AUDIO_FILE_NAME)
                    .mime_str(AUDIO_MIME)
                    .context("set wav mime")?;
                let text = |form: Form, fields: &[TextField]| {
                    fields
                        .iter()
                        .fold(form, |form, (name, value)| form.text(*name, value.clone()))
                };
                let form = text(Form::new(), before_audio).part(AUDIO_FIELD, audio);
                req.multipart(text(form, after_audio))
            }
        };

        let resp = req.send().with_context(|| format!("POST to {service}"))?;
        let status = resp.status();
        let body = resp.text().context("read response body")?;
        let parsed: TextResponse = crate::http::read(service, status, &body)?;
        Ok(parsed.text)
    }
}

/// The text fields a test expects, from `(name, value)` pairs.
#[cfg(test)]
pub(super) fn fields(fields: &[(&'static str, &str)]) -> Vec<TextField> {
    fields.iter().map(|&(n, v)| (n, v.to_string())).collect()
}

#[cfg(test)]
pub(super) fn terms(terms: &[&str]) -> Vec<String> {
    terms.iter().map(|t| t.to_string()).collect()
}
