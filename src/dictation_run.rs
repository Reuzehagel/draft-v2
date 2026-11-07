// The dictation run: what a `Dictate` session's transcript becomes. The
// Replacements and voice commands clean it up, and the result is delivered —
// recorded, then pasted — credited to the Provider that produced it. The
// `Command` session's counterpart is the answer run.

use anyhow::Result;

use crate::deliver::{Delivery, Desk};
use crate::postprocess::Pipeline;
use crate::session::Outcome;

/// Clean up `transcript` and deliver it under `provider`'s name. The pipeline
/// can legitimately empty the text (a lone "scratch that", a delete-everything
/// replacement), which is `Empty`: nothing recorded, nothing pasted.
pub fn run(
    transcript: &str,
    provider: &str,
    pipeline: &Pipeline,
    delivery: Delivery<impl Desk, impl FnOnce(&str, &str) -> Result<()>, impl FnOnce()>,
) -> Outcome {
    let out = pipeline.apply(transcript);
    tracing::info!(provider, chars = out.len(), "dictation cleaned up");
    delivery.deliver(&out, provider).unwrap_or_else(|e| {
        tracing::error!(error = %format!("{e:#}"), "dictation failed");
        Outcome::Failed
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Provider;
    use crate::config::{Config, Replacement};
    use crate::deliver::fake::{delivery, Effect, Log};

    fn pipeline(rules: &[(&str, &str)]) -> Pipeline {
        let cfg = Config {
            replacements: rules
                .iter()
                .map(|&(from, to)| Replacement {
                    from: from.into(),
                    to: to.into(),
                    ..Replacement::default()
                })
                .collect(),
            ..Config::default()
        };
        Pipeline::for_session(&cfg)
    }

    fn go(transcript: &str, pipeline: &Pipeline, fail: bool, log: &Log) -> Outcome {
        run(
            transcript,
            Provider::Mistral.id(),
            pipeline,
            delivery(log, fail, || {}),
        )
    }

    #[test]
    fn the_cleaned_transcript_is_credited_to_its_provider_and_pasted() {
        let log = Log::default();
        let outcome = go("teh cat", &pipeline(&[("teh", "the")]), false, &log);
        assert_eq!(outcome, Outcome::Delivered);
        assert_eq!(
            log.into_inner(),
            [
                Effect::Recorded("the cat".into(), Provider::Mistral.id().into()),
                Effect::Pasted("the cat ".into()),
            ]
        );
    }

    #[test]
    fn a_transcript_the_pipeline_empties_is_neither_recorded_nor_pasted() {
        let log = Log::default();
        let outcome = go("um", &pipeline(&[("um", "")]), false, &log);
        assert_eq!(outcome, Outcome::Empty);
        assert_eq!(log.into_inner(), []);
    }

    #[test]
    fn a_failed_paste_fails_but_keeps_the_history_entry() {
        let log = Log::default();
        let outcome = go("hello", &pipeline(&[]), true, &log);
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(
            log.into_inner(),
            [Effect::Recorded(
                "hello".into(),
                Provider::Mistral.id().into()
            )]
        );
    }
}
