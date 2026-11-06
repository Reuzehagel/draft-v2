// OpenAI-compatible transcription, serving both OpenAI and Groq — Groq's
// speech endpoint is a drop-in clone of OpenAI's, so one request shape covers
// both.
//
// POST multipart/form-data to <endpoint> with fields: file=<wav bytes>,
// model=<id>, and the vocabulary hint when there is one. Bearer auth.
// Response JSON has a top-level "text" field with the transcript.
//
// The two render the vocabulary hint differently. OpenAI's `gpt-transcribe`
// takes a term list: one `keywords[]` field per term, skipping a term with
// `<`, `>` or a line break in it. Groq's Whisper takes only a free-text
// `prompt` (~224 tokens), which `prompt` fills from the top of the list down
// to a character budget.
//
// No `language` (nor OpenAI's newer `languages[]`) on purpose: omitted means
// auto-detect per clip, which is what a bilingual user needs. No
// `response_format` either — both services answer JSON by default, and JSON
// is the only output OpenAI documents for `gpt-transcribe`.

use std::cell::Cell;

use super::upload::{Auth, Body, Request, TextField};
use crate::config::Provider;

const OPENAI_ENDPOINT: &str = "https://api.openai.com/v1/audio/transcriptions";
const OPENAI_MODEL: &str = "gpt-transcribe";
const GROQ_ENDPOINT: &str = "https://api.groq.com/openai/v1/audio/transcriptions";
const GROQ_MODEL: &str = "whisper-large-v3-turbo";

/// Groq's Whisper prompt budget, in characters: well under its ~224-token
/// window.
const PROMPT_MAX_CHARS: usize = 600;
const PROMPT_SEPARATOR: &str = ", ";

/// What OpenAI is sent for the vocabulary hint `terms`
/// (`vocabulary::hint_terms`).
pub(super) fn openai(terms: &[String]) -> Request {
    let keywords = super::vocabulary::carried(Provider::Openai, terms, |term| {
        term.contains(['<', '>', '\r', '\n'])
            .then_some("contains <, > or a line break")
    });
    request(
        OPENAI_ENDPOINT,
        OPENAI_MODEL,
        keywords.into_iter().map(|k| ("keywords[]", k)).collect(),
    )
}

/// What Groq is sent for the vocabulary hint `terms`
/// (`vocabulary::hint_terms`).
pub(super) fn groq(terms: &[String]) -> Request {
    request(
        GROQ_ENDPOINT,
        GROQ_MODEL,
        prompt(terms).map(|p| ("prompt", p)).into_iter().collect(),
    )
}

fn request(endpoint: &'static str, model: &str, vocabulary: Vec<TextField>) -> Request {
    Request {
        endpoint,
        auth: Auth::Bearer,
        query: Vec::new(),
        body: Body::Form {
            before_audio: vec![("model", model.to_string())],
            after_audio: vocabulary,
        },
    }
}

/// The terms comma-joined in list order, as Whisper's free-text prompt. Terms
/// nearer the top claim the character budget first; one that no longer fits
/// is skipped and logged, never truncated mid-term, and a shorter one after it
/// may still fit.
fn prompt(terms: &[String]) -> Option<String> {
    let used = Cell::new(0);
    let fitting = super::vocabulary::carried(Provider::Groq, terms, |term| {
        let sep = if used.get() == 0 {
            0
        } else {
            PROMPT_SEPARATOR.len()
        };
        let next = used.get() + sep + term.len();
        if next > PROMPT_MAX_CHARS {
            return Some("past the prompt's character budget");
        }
        used.set(next);
        None
    });
    (!fitting.is_empty()).then(|| fitting.join(PROMPT_SEPARATOR))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcribe::upload::{fields, terms};

    fn after_audio(request: Request) -> Vec<TextField> {
        let Body::Form { after_audio, .. } = request.body else {
            panic!("an OpenAI-compatible service is sent a form");
        };
        after_audio
    }

    #[test]
    fn openai_is_sent_the_model_then_the_audio_then_one_keyword_per_term() {
        assert_eq!(
            openai(&terms(&["Draft", "Parakeet"])),
            Request {
                endpoint: OPENAI_ENDPOINT,
                auth: Auth::Bearer,
                query: Vec::new(),
                body: Body::Form {
                    before_audio: fields(&[("model", OPENAI_MODEL)]),
                    after_audio: fields(&[("keywords[]", "Draft"), ("keywords[]", "Parakeet")]),
                },
            }
        );
    }

    #[test]
    fn openai_skips_a_keyword_it_cannot_carry() {
        assert_eq!(
            after_audio(openai(&terms(&[
                "<b>",
                "a>b",
                "two\nlines",
                "cr\r",
                "Draft"
            ]))),
            fields(&[("keywords[]", "Draft")])
        );
    }

    #[test]
    fn groq_is_sent_the_model_then_the_audio_then_one_prompt() {
        assert_eq!(
            groq(&terms(&["Draft", "Parakeet"])),
            Request {
                endpoint: GROQ_ENDPOINT,
                auth: Auth::Bearer,
                query: Vec::new(),
                body: Body::Form {
                    before_audio: fields(&[("model", GROQ_MODEL)]),
                    after_audio: fields(&[("prompt", "Draft, Parakeet")]),
                },
            }
        );
    }

    #[test]
    fn no_vocabulary_sends_no_vocabulary_field() {
        assert!(after_audio(openai(&[])).is_empty());
        assert!(after_audio(groq(&[])).is_empty());
    }

    #[test]
    fn the_prompt_stays_under_budget_and_keeps_the_first_terms_whole() {
        let many: Vec<String> = (0..200).map(|i| format!("term{i:03}xxxxxxxxxx")).collect();
        let p = prompt(&many).unwrap();
        assert!(p.len() <= PROMPT_MAX_CHARS);
        assert!(p.starts_with("term000xxxxxxxxxx, term001xxxxxxxxxx"));
        assert!(!p.ends_with(','));
    }

    #[test]
    fn a_term_past_the_budget_leaves_room_for_a_shorter_one() {
        let long = "x".repeat(PROMPT_MAX_CHARS);
        assert_eq!(
            prompt(&terms(&["Draft", &long, "egui"])).as_deref(),
            Some("Draft, egui")
        );
    }
}
