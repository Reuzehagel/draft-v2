// Mistral Voxtral transcription.
//
// POST multipart/form-data to https://api.mistral.ai/v1/audio/transcriptions
// with fields: file=<wav bytes>, model=<id>, and one `context_bias` field per
// vocabulary term when there are any. Bearer auth. Response JSON has a
// top-level "text" field with the transcript.

use super::upload::{Auth, Body, Request};

const ENDPOINT: &str = "https://api.mistral.ai/v1/audio/transcriptions";
// Pinned: Small has no `-latest` alias, so a new Voxtral is a deliberate bump.
const MODEL: &str = "voxtral-small-transcribe-3-0";

/// The most `context_bias` terms Mistral accepts in one request.
const MAX_CONTEXT_BIAS: usize = 100;

/// What Mistral is sent for the vocabulary hint `terms`
/// (`vocabulary::hint_terms`).
///
/// No `language` field on purpose: omitted means auto-detect per clip, which
/// is what a bilingual user needs.
pub(super) fn request(terms: &[String]) -> Request {
    Request {
        endpoint: ENDPOINT,
        auth: Auth::Bearer,
        query: Vec::new(),
        body: Body::Form {
            before_audio: vec![("model", MODEL.to_string())],
            after_audio: terms
                .iter()
                .take(MAX_CONTEXT_BIAS)
                .map(|t| ("context_bias", t.clone()))
                .collect(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcribe::upload::{fields, terms};

    #[test]
    fn sends_the_model_then_the_audio_then_the_vocabulary_as_context_bias() {
        assert_eq!(
            request(&terms(&["Draft", "Parakeet"])),
            Request {
                endpoint: ENDPOINT,
                auth: Auth::Bearer,
                query: Vec::new(),
                body: Body::Form {
                    before_audio: fields(&[("model", MODEL)]),
                    after_audio: fields(&[("context_bias", "Draft"), ("context_bias", "Parakeet")]),
                },
            }
        );
    }

    #[test]
    fn no_vocabulary_sends_only_the_model() {
        let Body::Form { after_audio, .. } = request(&[]).body else {
            panic!("Mistral sends a form");
        };
        assert!(after_audio.is_empty());
    }

    #[test]
    fn never_sends_more_terms_than_mistral_accepts() {
        let many: Vec<String> = (0..MAX_CONTEXT_BIAS + 1).map(|i| format!("t{i}")).collect();
        let Body::Form { after_audio, .. } = request(&many).body else {
            panic!("Mistral sends a form");
        };
        assert_eq!(after_audio.len(), MAX_CONTEXT_BIAS);
    }
}
