// Reson8 prerecorded transcription.
//
// POST raw audio bytes (application/octet-stream) to
// https://api.reson8.dev/v1/speech-to-text/prerecorded with an
// `Authorization: ApiKey <key>` header. We send a 16 kHz mono WAV; the server
// auto-detects the container. Response JSON has a top-level "text" field with
// the transcript. The vocabulary hint rides in the `phrases` query parameter,
// comma-separated, so a term with a comma in it is skipped, with
// `bias_strength` raised from Reson8's 0.45 (see `BIAS_STRENGTH`); no
// `custom_model_id` is used. `model` and `filler_mode` are always sent.
//
// Reson8 also supports exchanging the API key for a short-lived bearer token,
// but the prerecorded endpoint accepts the static ApiKey scheme directly, so
// we use that and keep this a one-request client like the other adapters.

use super::upload::{Auth, Body, Request};
use crate::config::Provider;

const ENDPOINT: &str = "https://api.reson8.dev/v1/speech-to-text/prerecorded";

/// Reson8's most accurate model. Not `rumble-2-flash`: it rejects `phrases`
/// and `filler_mode`, so the vocabulary hint and verbatim output would go.
const MODEL: &str = "rumble-2";

/// How hard the vocabulary hint pulls. On Rumble-2 the default 0.45 fixed
/// "tiny-skia" but not "Reuzehagel" in `tests/fixtures/speech.flac`; 1.0 fixed
/// both. 2.0 (tuned on Resonant-1, which drifted to "Parakeet" from 3.0 up)
/// gets an undocumented 400 "cannot transcribe this audio" from Rumble-2.
const BIAS_STRENGTH: &str = "1.0";

/// What Reson8 is sent for the vocabulary hint `terms`
/// (`vocabulary::hint_terms`).
///
/// No `language` on purpose: the API auto-detects per clip when it's omitted,
/// which is what a bilingual user needs. Pinning it to "en" (an early
/// copy-paste default) degraded every non-English clip.
///
/// `remove_fillers` picks `filler_mode=clean`; otherwise `verbatim`, never the
/// API's default `natural`, which lets the model decide.
pub(super) fn request(terms: &[String], remove_fillers: bool) -> Request {
    let phrases = super::vocabulary::carried(Provider::Reson8, terms, |term| {
        term.contains(',').then_some("contains a comma")
    });
    // Without `model` the API serves its default, Resonant-1 (ten languages).
    let mut query = vec![
        ("model", MODEL.to_string()),
        (
            "filler_mode",
            if remove_fillers { "clean" } else { "verbatim" }.to_string(),
        ),
    ];
    if !phrases.is_empty() {
        query.push(("phrases", phrases.join(",")));
        query.push(("bias_strength", BIAS_STRENGTH.to_string()));
    }
    Request {
        endpoint: ENDPOINT,
        auth: Auth::Scheme("ApiKey"),
        query,
        body: Body::Wav,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcribe::upload::{fields, terms};

    #[test]
    fn sends_the_wav_with_the_vocabulary_as_comma_joined_phrases_and_a_raised_bias() {
        assert_eq!(
            request(&terms(&["Draft", "Parakeet v3"]), false),
            Request {
                endpoint: ENDPOINT,
                auth: Auth::Scheme("ApiKey"),
                query: fields(&[
                    ("model", MODEL),
                    ("filler_mode", "verbatim"),
                    ("phrases", "Draft,Parakeet v3"),
                    ("bias_strength", BIAS_STRENGTH)
                ]),
                body: Body::Wav,
            }
        );
    }

    #[test]
    fn skips_a_phrase_with_a_comma() {
        assert_eq!(
            request(&terms(&["Smith, John", "Draft"]), false).query[2],
            ("phrases", "Draft".to_string())
        );
    }

    #[test]
    fn no_vocabulary_sends_only_the_model_and_filler_mode() {
        assert_eq!(
            request(&[], false).query,
            fields(&[("model", MODEL), ("filler_mode", "verbatim")])
        );
    }

    #[test]
    fn remove_fillers_asks_for_clean() {
        assert_eq!(
            request(&[], true).query[1],
            ("filler_mode", "clean".to_string())
        );
    }
}
