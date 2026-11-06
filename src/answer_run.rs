// The answer run: once Draft knows what to ask a chat model, ask the Chat
// backend and deliver the answer — recorded, then pasted. Today only a
// `Command` session reaches it (after transcription); the Selection and Quick
// fix are added here next, which is why it sits behind two seams — the Desk
// and the Chat transport — and is tested against fakes of both.

use anyhow::{anyhow, Result};

use crate::config::ChatBackend;
use crate::deliver::{self, Desk};
use crate::llm::{self, Chat, ChatKeys, ChatTransport};
use crate::secrets::KeySlot;
use crate::session::Outcome;

/// The label an answer is recorded under in history.
const HISTORY_LABEL: &str = "command";

/// What to ask, who to ask it of, and how the answer is pasted.
pub struct Ask<'a> {
    /// The Chat backend and model the config names; `None` leaves it to
    /// Draft — see [`Chat::resolve`].
    pub backend: Option<ChatBackend>,
    pub model: Option<&'a str>,
    /// Every Chat backend's key, as stored: the default backend follows them.
    pub keys: &'a ChatKeys,
    pub instruction: &'a str,
    /// The cosmetic trailing space after the paste — never recorded.
    pub append_space: bool,
}

/// Run `ask` to its [`Outcome`]. `record` writes history (text, label);
/// `on_sent` fires the moment the paste is sent, so `Delivered` can be
/// reported before the Desk finishes its clipboard housekeeping — the return
/// value is the same verdict, once that housekeeping is done.
pub fn run(
    ask: &Ask,
    desk: &mut impl Desk,
    transport: &impl ChatTransport,
    record: impl FnOnce(&str, &str) -> Result<()>,
    on_sent: impl FnOnce(),
) -> Outcome {
    answer(ask, desk, transport, record, on_sent).unwrap_or_else(|e| {
        tracing::error!(error = %format!("{e:#}"), "command failed");
        Outcome::Failed
    })
}

fn answer(
    ask: &Ask,
    desk: &mut impl Desk,
    transport: &impl ChatTransport,
    record: impl FnOnce(&str, &str) -> Result<()>,
    on_sent: impl FnOnce(),
) -> Result<Outcome> {
    let chat = Chat::resolve(ask.backend, ask.model, |b| ask.keys.get(b).is_some());
    // The chosen backend is asked or nothing is: a key stored for the other
    // one is no reason to swap.
    let key = ask.keys.get(chat.backend).ok_or_else(|| {
        anyhow!(
            "push-to-command needs a {} — add one under Settings > Commands",
            KeySlot::from(chat.backend).key_name()
        )
    })?;
    tracing::info!(backend = chat.backend.label(), model = %chat.model, "asking");
    let answer = llm::run_command(transport, &chat, key, ask.instruction)?;
    tracing::info!(chars = answer.len(), "command answered");
    // A refusing or silent model is not a failure — there is just nothing to
    // paste, and an empty entry is not worth recording.
    deliver::deliver(
        &answer,
        HISTORY_LABEL,
        ask.append_space,
        desk,
        record,
        on_sent,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliver::fake::{recorder, Effect, FakeDesk, Log};
    use reqwest::StatusCode;
    use std::cell::RefCell;

    /// The requests the run sent, in order.
    type Asked = RefCell<Vec<(String, String, serde_json::Value)>>;

    struct FakeTransport<'a> {
        log: &'a Asked,
        status: StatusCode,
        body: String,
    }

    impl ChatTransport for FakeTransport<'_> {
        fn post(
            &self,
            endpoint: &str,
            key: &str,
            body: &serde_json::Value,
        ) -> Result<(StatusCode, String)> {
            self.log
                .borrow_mut()
                .push((endpoint.into(), key.into(), body.clone()));
            Ok((self.status, self.body.clone()))
        }
    }

    fn answering<'a>(log: &'a Asked, content: &str) -> FakeTransport<'a> {
        let body = serde_json::json!({
            "choices": [{ "message": { "role": "assistant", "content": content } }]
        });
        FakeTransport {
            log,
            status: StatusCode::OK,
            body: body.to_string(),
        }
    }

    static GROQ_ONLY: ChatKeys = ChatKeys {
        groq: Some(String::new()),
        cerebras: None,
    };

    static NO_KEYS: ChatKeys = ChatKeys {
        groq: None,
        cerebras: None,
    };

    /// Asks Groq: with only a Groq key stored, that is Draft's default.
    fn ask(append_space: bool) -> Ask<'static> {
        Ask {
            backend: None,
            model: None,
            keys: &GROQ_ONLY,
            instruction: "say hi",
            append_space,
        }
    }

    fn both_keys() -> ChatKeys {
        ChatKeys {
            groq: Some("gsk_test".into()),
            cerebras: Some("csk_test".into()),
        }
    }

    /// The one request `ask` sent: endpoint, key, body.
    fn asked(ask: &Ask) -> (String, String, serde_json::Value) {
        let asked = Asked::default();
        go(ask, &Log::default(), &answering(&asked, "Hi."), false);
        let first = asked.into_inner().into_iter().next();
        first.expect("the chat backend was asked")
    }

    /// Runs `ask` with history and pastes recorded into `log`; returns the
    /// outcome and whether `on_sent` fired.
    fn go(ask: &Ask, log: &Log, transport: &FakeTransport, fail_paste: bool) -> (Outcome, bool) {
        let mut desk = FakeDesk {
            log,
            fail: fail_paste,
        };
        let sent = RefCell::new(false);
        let outcome = run(ask, &mut desk, transport, recorder(log), || {
            *sent.borrow_mut() = true
        });
        (outcome, sent.into_inner())
    }

    #[test]
    fn the_answer_is_delivered_under_the_command_label() {
        let log = Log::default();
        let asked = Asked::default();
        let (outcome, sent) = go(&ask(true), &log, &answering(&asked, " Hi there.\n"), false);
        assert_eq!(outcome, Outcome::Delivered);
        assert!(sent);
        assert_eq!(
            log.into_inner(),
            [
                Effect::Recorded("Hi there.".into(), HISTORY_LABEL.into()),
                Effect::Pasted("Hi there. ".into()),
            ]
        );
    }

    #[test]
    fn the_instruction_is_what_is_asked() {
        let (_, _, body) = asked(&ask(false));
        assert_eq!(body["messages"][1]["content"], "say hi");
    }

    #[test]
    fn each_backend_is_asked_at_its_endpoint_with_its_own_key() {
        let keys = both_keys();
        for (backend, endpoint, key) in [
            (ChatBackend::Groq, llm::GROQ_ENDPOINT, "gsk_test"),
            (ChatBackend::Cerebras, llm::CEREBRAS_ENDPOINT, "csk_test"),
        ] {
            let chosen = Ask {
                backend: Some(backend),
                keys: &keys,
                ..ask(false)
            };
            let (e, k, body) = asked(&chosen);
            assert_eq!((e.as_str(), k.as_str()), (endpoint, key), "{backend:?}");
            assert_eq!(body["model"], llm::default_model(backend), "{backend:?}");
        }
    }

    #[test]
    fn with_nothing_chosen_cerebras_is_asked_unless_only_groq_has_a_key() {
        let keys = both_keys();
        let (endpoint, key, body) = asked(&Ask {
            keys: &keys,
            ..ask(false)
        });
        assert_eq!(endpoint, llm::CEREBRAS_ENDPOINT);
        assert_eq!(key, "csk_test");
        assert_eq!(body["model"], llm::QWEN_3_8_27B);

        let (endpoint, _, body) = asked(&ask(false));
        assert_eq!(endpoint, llm::GROQ_ENDPOINT);
        assert_eq!(body["model"], llm::GROQ_GPT_OSS_120B);
    }

    /// Each listed model carries the fields that keep its reasoning out of the
    /// answer, and none of the others' fields.
    #[test]
    fn each_listed_model_carries_its_reasoning_fields() {
        let keys = both_keys();
        let fields = ["reasoning_effort", "reasoning_format", "include_reasoning"];
        for (backend, model, want) in [
            (
                ChatBackend::Cerebras,
                llm::QWEN_3_8_27B,
                serde_json::json!({ "reasoning_effort": "none" }),
            ),
            (
                ChatBackend::Cerebras,
                llm::CEREBRAS_GPT_OSS_120B,
                serde_json::json!({ "reasoning_effort": "low", "reasoning_format": "hidden" }),
            ),
            (
                ChatBackend::Groq,
                llm::GROQ_GPT_OSS_120B,
                serde_json::json!({ "reasoning_effort": "low", "include_reasoning": false }),
            ),
        ] {
            let chosen = Ask {
                backend: Some(backend),
                model: Some(model),
                keys: &keys,
                ..ask(false)
            };
            let (_, _, body) = asked(&chosen);
            assert_eq!(body["model"], model);
            let got: serde_json::Map<_, _> = fields
                .iter()
                .filter_map(|&f| body.get(f).map(|v| (f.to_string(), v.clone())))
                .collect();
            assert_eq!(serde_json::Value::Object(got), want, "{model}");
        }
    }

    #[test]
    fn a_model_draft_does_not_list_is_sent_as_is_with_no_extra_fields() {
        let keys = both_keys();
        for backend in [ChatBackend::Groq, ChatBackend::Cerebras] {
            let chosen = Ask {
                backend: Some(backend),
                model: Some("vendor/next-model"),
                keys: &keys,
                ..ask(false)
            };
            let (_, _, body) = asked(&chosen);
            for field in ["reasoning_effort", "reasoning_format", "include_reasoning"] {
                assert!(body.get(field).is_none(), "{backend:?} sent {field}");
            }
            assert_eq!(body["model"], "vendor/next-model");
        }
    }

    #[test]
    fn an_answer_that_trims_to_empty_is_neither_recorded_nor_pasted() {
        let log = Log::default();
        let asked = Asked::default();
        let (outcome, sent) = go(&ask(true), &log, &answering(&asked, "  \n "), false);
        assert_eq!(outcome, Outcome::Empty);
        assert!(!sent);
        assert_eq!(log.into_inner(), []);
    }

    #[test]
    fn a_non_2xx_response_fails_without_recording_or_pasting() {
        let log = Log::default();
        let asked = Asked::default();
        let transport = FakeTransport {
            log: &asked,
            status: StatusCode::NOT_FOUND,
            body: r#"{"error":{"message":"The model does not exist.","code":"model_not_found"}}"#
                .into(),
        };
        let (outcome, sent) = go(&ask(false), &log, &transport, false);
        assert_eq!(outcome, Outcome::Failed);
        assert!(!sent);
        assert_eq!(log.into_inner(), []);
    }

    #[test]
    fn without_a_key_nothing_is_asked() {
        let log = Log::default();
        let asked = Asked::default();
        let no_key = Ask {
            keys: &NO_KEYS,
            ..ask(false)
        };
        let (outcome, _) = go(&no_key, &log, &answering(&asked, "Hi."), false);
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(asked.into_inner(), []);
        assert_eq!(log.into_inner(), []);
    }

    /// A chosen backend is asked or nothing is: a key on the other one is no
    /// reason to swap.
    #[test]
    fn a_chosen_backend_without_a_key_fails_naming_its_key() {
        let log = Log::default();
        let asked = Asked::default();
        let cerebras = Ask {
            backend: Some(ChatBackend::Cerebras),
            ..ask(false)
        };
        let mut desk = FakeDesk {
            log: &log,
            fail: false,
        };
        let transport = answering(&asked, "Hi.");
        let err = answer(&cerebras, &mut desk, &transport, |_, _| Ok(()), || {}).unwrap_err();
        assert!(
            format!("{err}").contains(&KeySlot::Cerebras.key_name()),
            "{err}"
        );
        assert_eq!(asked.into_inner(), []);
    }
}
