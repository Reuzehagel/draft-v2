// Delivery: the last step every run shares. A dictation's cleaned-up
// transcript and a push-to-command answer both end the same way — record it
// in history, paste it at the cursor with the cosmetic trailing space, and
// report `Delivered` the moment the paste is sent. Written once, here, behind
// the **Desk** seam, so the runs above it are tested against a fake desk and
// a `record` closure without touching the focused app or the user's history.

use anyhow::Result;
use std::cell::Cell;

use crate::config::PasteMode;
use crate::paste;

/// How a run ended, reported back to the **Session** that started it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// Text was produced and the paste was sent.
    Delivered,
    /// Nothing usable came out: nothing was recorded or pasted.
    Empty,
    /// Transcription, the Chat backend or the paste failed. Text whose paste
    /// failed is still in History.
    Failed,
}

/// A run's view of the focused app. For now it only pastes.
pub trait Desk {
    /// Paste `text` at the cursor. `on_sent` fires once the paste has been
    /// handed to the OS, before any housekeeping — exactly once on `Ok`,
    /// never on `Err`.
    fn paste(&mut self, text: &str, on_sent: impl FnOnce()) -> Result<()>;
}

/// The real Desk: `paste`'s clipboard or unicode path, under its lock.
pub struct SystemDesk {
    pub mode: PasteMode,
    pub restore_clipboard: bool,
}

impl Desk for SystemDesk {
    fn paste(&mut self, text: &str, on_sent: impl FnOnce()) -> Result<()> {
        paste::deliver_text(text, self.mode, self.restore_clipboard, on_sent)
    }
}

/// Where a run's result goes: the desk it is pasted at, the history `record`
/// it is written to (text, label), whether the cosmetic trailing space
/// follows it, and `on_sent`, which fires the moment the paste is sent.
pub struct Delivery<D, R, S> {
    pub desk: D,
    pub record: R,
    pub append_space: bool,
    pub on_sent: S,
}

impl<D, R, S> Delivery<D, R, S>
where
    D: Desk,
    R: FnOnce(&str, &str) -> Result<()>,
    S: FnOnce(),
{
    /// Hand `text` to the user under `label`: `Empty` when it trims to
    /// nothing, which is neither recorded nor pasted; otherwise `Delivered`
    /// once the paste is sent.
    ///
    /// History is recorded *before* the paste: if the paste is swallowed or
    /// lands in the wrong window, that record is the only surviving copy. Do
    /// not reorder. The trailing space is cosmetic and never recorded. A
    /// failed history write is logged and the paste goes ahead; a failed paste
    /// is the error, and the history entry stays.
    pub fn deliver(mut self, text: &str, label: &str) -> Result<Outcome> {
        if text.trim().is_empty() {
            return Ok(Outcome::Empty);
        }
        if let Err(e) = (self.record)(text, label) {
            tracing::warn!(error = %e, label, "failed to record in history");
        }
        paste_with_space(&mut self.desk, text, self.append_space, self.on_sent)
            .map_err(|e| e.context("paste failed"))?;
        Ok(Outcome::Delivered)
    }
}

/// Paste `text` at `desk`, followed by the cosmetic trailing space when
/// `append_space` is on. `on_sent` is [`Desk::paste`]'s.
pub fn paste_with_space(
    desk: &mut impl Desk,
    text: &str,
    append_space: bool,
    on_sent: impl FnOnce(),
) -> Result<()> {
    if append_space {
        desk.paste(&format!("{text} "), on_sent)
    } else {
        desk.paste(text, on_sent)
    }
}

/// Run `run` and report its outcome through `report` exactly once.
///
/// `run` is handed the `on_sent` for its [`Delivery`], so `Delivered` is
/// reported the moment the paste is sent rather than after the desk's
/// clipboard housekeeping. A run that sent nothing is reported by what it
/// returns.
pub fn report_once(report: impl Fn(Outcome), run: impl FnOnce(&dyn Fn()) -> Outcome) {
    let sent = Cell::new(false);
    let on_sent = || {
        if !sent.replace(true) {
            report(Outcome::Delivered);
        }
    };
    let outcome = run(&on_sent);
    if !sent.get() {
        report(outcome);
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::{Delivery, Desk};
    use anyhow::{anyhow, Result};
    use std::cell::RefCell;

    /// What a run did to the outside world, in order.
    #[derive(Debug, PartialEq)]
    pub enum Effect {
        Recorded(String, String),
        Pasted(String),
    }

    pub type Log = RefCell<Vec<Effect>>;

    /// A desk that writes what was pasted to `log`, or refuses.
    pub struct FakeDesk<'a> {
        pub log: &'a Log,
        pub fail: bool,
    }

    impl Desk for FakeDesk<'_> {
        fn paste(&mut self, text: &str, on_sent: impl FnOnce()) -> Result<()> {
            if self.fail {
                return Err(anyhow!("the window went away"));
            }
            self.log.borrow_mut().push(Effect::Pasted(text.into()));
            on_sent();
            Ok(())
        }
    }

    /// A delivery that records and pastes into `log`, with the trailing
    /// space, and pastes nothing if `fail`.
    pub fn delivery<'a>(
        log: &'a Log,
        fail: bool,
        on_sent: impl FnOnce() + 'a,
    ) -> Delivery<FakeDesk<'a>, impl FnOnce(&str, &str) -> Result<()> + 'a, impl FnOnce() + 'a>
    {
        Delivery {
            desk: FakeDesk { log, fail },
            record: |text: &str, label: &str| {
                log.borrow_mut()
                    .push(Effect::Recorded(text.into(), label.into()));
                Ok(())
            },
            append_space: true,
            on_sent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{delivery, Effect, FakeDesk, Log};
    use super::*;
    use std::cell::RefCell;

    fn go(text: &str, fail: bool, log: &Log) -> (Outcome, bool) {
        let sent = Cell::new(false);
        let outcome = delivery(log, fail, || sent.set(true))
            .deliver(text, "label")
            .unwrap_or(Outcome::Failed);
        (outcome, sent.get())
    }

    #[test]
    fn text_is_recorded_before_it_is_pasted_and_the_space_is_not_recorded() {
        let log = Log::default();
        assert_eq!(go("Hi.", false, &log), (Outcome::Delivered, true));
        assert_eq!(
            log.into_inner(),
            [
                Effect::Recorded("Hi.".into(), "label".into()),
                Effect::Pasted("Hi. ".into()),
            ]
        );
    }

    #[test]
    fn text_that_trims_to_nothing_is_neither_recorded_nor_pasted() {
        let log = Log::default();
        assert_eq!(go(" \n ", false, &log), (Outcome::Empty, false));
        assert_eq!(log.into_inner(), []);
    }

    #[test]
    fn a_failed_paste_keeps_the_history_entry() {
        let log = Log::default();
        assert_eq!(go("Hi.", true, &log), (Outcome::Failed, false));
        assert_eq!(
            log.into_inner(),
            [Effect::Recorded("Hi.".into(), "label".into())]
        );
    }

    #[test]
    fn a_failed_history_write_still_pastes() {
        let log = Log::default();
        let outcome = Delivery {
            desk: FakeDesk {
                log: &log,
                fail: false,
            },
            record: |_: &str, _: &str| Err(anyhow::anyhow!("disk full")),
            append_space: false,
            on_sent: || {},
        }
        .deliver("Hi.", "label");
        assert_eq!(outcome.unwrap(), Outcome::Delivered);
        assert_eq!(log.into_inner(), [Effect::Pasted("Hi.".into())]);
    }

    fn reported(run: impl FnOnce(&dyn Fn()) -> Outcome) -> Vec<Outcome> {
        let got = RefCell::new(Vec::new());
        report_once(|o| got.borrow_mut().push(o), run);
        got.into_inner()
    }

    #[test]
    fn every_run_is_reported_exactly_once() {
        assert_eq!(
            reported(|on_sent| {
                on_sent();
                Outcome::Delivered
            }),
            [Outcome::Delivered]
        );
        assert_eq!(reported(|_| Outcome::Empty), [Outcome::Empty]);
        assert_eq!(reported(|_| Outcome::Failed), [Outcome::Failed]);
        // A run that says Delivered without having sent anything is still heard.
        assert_eq!(reported(|_| Outcome::Delivered), [Outcome::Delivered]);
    }
}
