// ElevenLabs Scribe transcription.
//
// POST multipart/form-data to https://api.elevenlabs.io/v1/speech-to-text
// with fields: model_id=<id>, file=<wav bytes>, tag_audio_events=false, and
// one `keyterms` field per vocabulary term when there are any. Auth is the
// `xi-api-key` header, not a bearer token. Response JSON has a top-level
// "text" field with the transcript.
//
// Scribe rejects audio shorter than 100 ms; that surfaces as the non-2xx
// error every adapter reports, and the fallback (when there is one) serves
// the clip instead.

use super::upload::{Auth, Body, Request};
use crate::config::Provider;

const ENDPOINT: &str = "https://api.elevenlabs.io/v1/speech-to-text";
const MODEL: &str = "scribe_v2";

/// Scribe refuses a keyterm of this many characters or more.
const KEYTERM_MAX_CHARS: usize = 50;
/// Scribe refuses a keyterm of more words than this.
const KEYTERM_MAX_WORDS: usize = 5;
/// Past this many keyterms Scribe bills every request as at least 20 s.
const MAX_KEYTERMS: usize = 100;

/// What Scribe is sent for the vocabulary hint `terms`
/// (`vocabulary::hint_terms`), less any term it would refuse.
///
/// Asked for what was **said**: `tag_audio_events` defaults to true and would
/// put "(laughter)" at someone's cursor, so it is pinned off. No `no_verbatim`
/// — filler removal is cleanup, and cleanup belongs to Replacements. No
/// `language_code`: omitted means auto-detect per clip, which is what a
/// bilingual user needs. `keyterms` carry a surcharge, so they go only when
/// the user has a vocabulary.
pub(super) fn request(terms: &[String]) -> Request {
    let keyterms = super::vocabulary::carried(Provider::Elevenlabs, terms, |term| {
        if term.chars().count() >= KEYTERM_MAX_CHARS {
            Some("50 characters or more")
        } else if term.split_whitespace().count() > KEYTERM_MAX_WORDS {
            Some("more than 5 words")
        } else {
            None
        }
    });
    let mut before_audio = vec![
        ("model_id", MODEL.to_string()),
        ("tag_audio_events", "false".to_string()),
    ];
    before_audio.extend(
        keyterms
            .into_iter()
            .take(MAX_KEYTERMS)
            .map(|t| ("keyterms", t)),
    );
    Request {
        endpoint: ENDPOINT,
        auth: Auth::Header("xi-api-key"),
        query: Vec::new(),
        body: Body::Form {
            before_audio,
            after_audio: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcribe::upload::{fields, terms};

    fn keyterms(vocab: &[&str]) -> Vec<String> {
        let Body::Form { before_audio, .. } = request(&terms(vocab)).body else {
            panic!("Scribe is sent a form");
        };
        before_audio
            .into_iter()
            .filter(|(name, _)| *name == "keyterms")
            .map(|(_, term)| term)
            .collect()
    }

    #[test]
    fn sends_every_field_then_the_audio_with_the_key_in_its_own_header() {
        assert_eq!(
            request(&terms(&["Draft", "Parakeet"])),
            Request {
                endpoint: ENDPOINT,
                auth: Auth::Header("xi-api-key"),
                query: Vec::new(),
                body: Body::Form {
                    before_audio: fields(&[
                        ("model_id", MODEL),
                        ("tag_audio_events", "false"),
                        ("keyterms", "Draft"),
                        ("keyterms", "Parakeet"),
                    ]),
                    after_audio: Vec::new(),
                },
            }
        );
    }

    #[test]
    fn no_vocabulary_sends_no_keyterms() {
        assert!(keyterms(&[]).is_empty());
    }

    #[test]
    fn skips_a_keyterm_scribe_would_refuse() {
        let long = "x".repeat(KEYTERM_MAX_CHARS);
        let fits = "x".repeat(KEYTERM_MAX_CHARS - 1);
        let six_words = "one two three four five six";
        let five_words = "one two three four five";
        assert_eq!(
            keyterms(&[&long, &fits, six_words, five_words]),
            [fits.as_str(), five_words]
        );
    }

    #[test]
    fn never_sends_more_keyterms_than_scribe_bills_flat() {
        let many: Vec<String> = (0..MAX_KEYTERMS + 1).map(|i| format!("term{i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(keyterms(&refs).len(), MAX_KEYTERMS);
    }
}
