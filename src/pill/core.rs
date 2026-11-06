// Pill core — the pill's whole life as a pure state machine, peer to `Session`.
//
// `Session` used to author the pill: it emitted `SetPill`/`DismissPill` and held
// the terminal flash in its own phase. That only works while the pill's life *is*
// the session's life, which the resident pill breaks. So the pill gets its own
// core and `Session` becomes one of its drivers — the residency toggle, the
// fullscreen watcher and the hover poller are the others (see ADR-0003).
//
// State is two axes, never one flat enum:
//
//   Presence — what the pill does with no session running
//   Activity — what a session is asking it to show
//
// **Activity outranks presence.** That single rule buys two decisions without
// transition bookkeeping: a session stays visible even behind a fullscreen app,
// and hover cannot expand a recording pill. It also means the state a session
// returns to is *derived* from presence, never remembered — a remembered
// return-state is already wrong if presence changed while the session ran.
//
// Pure, like `Session`: events plus `now: Instant` in, `Command`s out. No winit,
// no Win32, no `Instant::now()`. The races this exists to make assertable —
// fullscreen hide against a chord press, hover during a session, residency
// toggled mid-flash — are unreachable by tests if they live in the adapter.
//
// State only. What the buttons are and where they sit — every length, centre
// and hit slab — is `pill::buttons`', which the hit-testing below asks rather
// than repeats; the core says which set is up and whether each one is live.

use crate::pill::buttons::{check_slab_at, BUTTONS, BUTTON_COUNT, CHECK_BUTTONS};
/// The two button types the core's own API speaks: [`Pill::action_at`]
/// answers in an [`Action`], and [`PillMode::Expanded`] carries a
/// [`BodyStyle`].
pub use crate::pill::buttons::{Action, BodyStyle};
use std::time::{Duration, Instant};

/// How long the pill lingers on a successful delivery, showing the green
/// border before it fades and disappears.
const SUCCESS_LINGER: Duration = Duration::from_millis(500);

/// Failures linger longer than successes — a red flash the user might miss in
/// 500 ms deserves an extra beat to register as "that one didn't land".
const ERROR_LINGER: Duration = Duration::from_millis(1200);

/// How long the core waits before trying a failed [`Command::Create`] again.
///
/// A second, so that a create which failed for a passing reason — a display
/// topology change caught mid-call, a moment of resource pressure — costs the
/// user one beat rather than the rest of the session. Short enough that a pill
/// switched on and not appearing looks slow, not broken.
pub const RETRY_FIRST: Duration = Duration::from_secs(1);

/// The ceiling the retry interval doubles up to.
///
/// A create can also fail for a reason that is not going away — no monitor,
/// exhausted GDI handles — and there is no attempt count that tells the two
/// apart. So the retry never gives up and instead decays: 1 s, 2 s, 4 s … 30 s,
/// and 30 s from then on. Half a minute is cheap enough to run for the life of
/// the process, and still fast enough that the pill returns on its own once
/// whatever was in the way clears.
///
/// Giving up after N attempts was the alternative, and it loses the case the
/// retry exists for: the state that wanted a window is still there, so a pill
/// that stopped asking is a pill dead until the user next touches something.
const RETRY_MAX: Duration = Duration::from_secs(30);

/// How long the terminal flash holds before the pill leaves — what `tick`
/// retires it by.
fn linger(ok: bool) -> Duration {
    if ok {
        SUCCESS_LINGER
    } else {
        ERROR_LINGER
    }
}

/// What the pill does when no session is running.
///
/// `expanded` is a flag inside `Resident` rather than a third axis, because
/// expansion is meaningless when the pill is off or suppressed.
///
/// The residency toggle sets `Off` and `Resident`, the hover poll sets
/// `expanded` on the latter (#44), and the fullscreen watcher sets `Suppressed`
/// (#45). All three are composed into one value by the adapter, which is what
/// keeps the three drivers from overwriting each other.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Presence {
    /// Residency toggled off — the pill exists only for the length of a session.
    Off,
    /// A fullscreen app has focus. Suppresses the *resident* pill only, never
    /// session feedback.
    Suppressed,
    /// On screen with nothing happening; `expanded` is set by hover.
    Resident { expanded: bool },
}

/// How a session began. Decides presentation only, never control: a hotkey
/// release finishes a click-started session exactly as its check would.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    Hotkey,
    /// The pill's own Dictate button. A mouse-started session has no "release
    /// the key" gesture, so it carries its own cancel and confirm (#47).
    Click,
}

/// What a session is currently asking the pill to show. Outranks [`Presence`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Activity {
    /// No session — the pill is whatever presence says it is.
    None,
    Recording {
        origin: Origin,
    },
    Processing {
        since: Instant,
    },
    /// The terminal flash, retired by [`Pill::tick`] once its linger elapses.
    Done {
        ok: bool,
        since: Instant,
    },
}

/// The pill's logical mode: what the core derives from presence × activity and
/// hands the adapter. One mode per transition; the adapter derives every frame's
/// bars, breathing pulse and fade from it. `since` is the core's `now` at the
/// transition, so the adapter's animation clock and the core's linger clock
/// share one origin.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PillMode {
    /// Off screen. The window may still exist (residency keeps it alive).
    Hidden,
    /// Resident and idle: the nub.
    Idle,
    /// Resident and hovered. `style` rides on the mode exactly as
    /// [`Origin`] does on `Recording`, and for the same reason: it decides
    /// presentation and nothing else, so every frame's geometry falls out of
    /// the mode alone and no signature grows a second parameter to carry it.
    Expanded { style: BodyStyle },
    /// Live capture: the adapter animates bars from the ring buffer.
    Recording { origin: Origin },
    /// Worker running: the bars fall flat over the handoff, then hold there
    /// under a breathing border.
    Processing { since: Instant },
    /// Terminal green/red flash.
    Done { ok: bool, since: Instant },
}

impl PillMode {
    /// Whether this mode puts anything clickable on screen — which is also the
    /// whole of the click-through rule: `WS_EX_TRANSPARENT` is off exactly
    /// while this is true.
    ///
    /// Two modes qualify, and they are the two the origin distinction exists
    /// for: the hovered bar, and a session the user started with the mouse. A
    /// **hotkey** session shows nothing to press, so a click passes straight
    /// through it to the app being dictated into — the bare recording pill is
    /// not a stop target and is not clickable at all.
    pub fn shows_buttons(self) -> bool {
        self.shows_bar() || self.shows_check()
    }

    /// Whether this mode puts the three-island [`BUTTONS`] bar on screen.
    /// Narrower than [`Self::shows_buttons`]: the click-started pill is
    /// clickable without being the bar, and everything derived from the bar's
    /// list — slabs, hover, the label's names — has to follow this one.
    pub fn shows_bar(self) -> bool {
        matches!(self, PillMode::Expanded { .. })
    }

    /// Whether this mode carries cancel and confirm. **Recording only**: they
    /// do not survive into Processing, and Processing and Done render
    /// identically whatever started the session.
    pub fn shows_check(self) -> bool {
        matches!(
            self,
            PillMode::Recording {
                origin: Origin::Click
            }
        )
    }
}

/// What a session tells the Pill core it is doing. Deliberately smaller than
/// [`Activity`]: a session knows nothing about residency, and it does not stamp
/// the flash's clock — the core does, because the flash outlives the session.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SessionActivity {
    /// No session is asking for anything (never started, dropped, or nothing
    /// usable was said).
    None,
    Recording {
        origin: Origin,
    },
    Processing {
        since: Instant,
    },
    /// The last thing a session says. What follows the flash is the core's call.
    Finished {
        ok: bool,
    },
}

/// An effect for the pill adapter to perform. The core returns these; it never
/// performs them, so a test can assert on the list instead of on private state.
///
/// The window is created once and shown/hidden, and destroyed only when the pill
/// has no reason to exist at all — create-on-demand would churn a layered window
/// on every chord press and every hover, and hover polling wants a stable rect.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    /// Create the pill window, hidden and unpainted. **The only command that
    /// can fail**, so it is the only one the adapter reports back — see
    /// [`Pill::window_created`] — and the core emits it on its own, with the
    /// mode and the show it was going to be followed by held until the answer
    /// comes.
    Create,
    /// Hand over a new logical mode. Always precedes the `Show` that reveals it,
    /// so the first visible frame is already the right one.
    SetMode(PillMode),
    Show,
    Hide,
    /// Tear the window down.
    Destroy,
}

/// A `Create` that failed and the schedule for asking again: when the next one
/// may be emitted, and the interval that produced it.
///
/// Its presence is also the flag for "the core is between creates" — while it
/// is set, [`Pill::settle`] emits no `Create` of its own, so **presence** that
/// moves during the backoff cannot jump the queue. A fullscreen watcher
/// flipping presence once a second would otherwise be a create once a second,
/// which is the thing the cadence exists to prevent, and the core cannot tell
/// that flip from the residency toggle: all three drivers arrive as one
/// composed value.
///
/// A session can, and does — see [`Pill::on_session`]. Nothing else the core
/// hears is a user asking for a pill *now*.
#[derive(Clone, Copy, Debug)]
struct Retry {
    /// The earliest `now` at which the next `Create` goes out.
    at: Instant,
    /// The wait that produced `at`. Doubles, capped at [`RETRY_MAX`].
    interval: Duration,
}

/// The pill's owner: presence × activity in, commands out.
pub struct Pill {
    presence: Presence,
    activity: Activity,
    /// Whether the adapter holds a window. Set by the adapter's report on a
    /// `Create` rather than by emitting one — [`Pill::window_created`].
    window: bool,
    /// Whether that window is on screen (mirrors Show/Hide).
    shown: bool,
    /// The schedule for a `Create` that failed, or `None` while none has.
    retry: Option<Retry>,
    /// The last mode handed over, so unchanged modes emit nothing.
    mode: Option<PillMode>,
    /// Whether there is a transcript to copy. Fed by the adapter at the same
    /// events that refresh the tray's "Copy last transcription" item, because
    /// it is the same fact: with nothing recorded, Copy is disabled rather than
    /// silently no-op'ing.
    has_history: bool,
    /// Which body the expanded pill wears. Fed by the adapter from config, at
    /// launch and on every reload, exactly as presence is: it is a setting, not
    /// something the core could work out.
    body_style: BodyStyle,
}

impl Pill {
    pub fn new() -> Self {
        Self {
            // Session-scoped until the adapter has read the config and can act
            // on the answer — which it cannot before there is an event loop to
            // create a window on. A pill that is `Off` for those first moments
            // costs nothing; one that assumed residency would have to be taken
            // back off screen for the user who turned it off.
            presence: Presence::Off,
            activity: Activity::None,
            window: false,
            shown: false,
            retry: None,
            mode: None,
            has_history: false,
            body_style: BodyStyle::default(),
        }
    }

    /// Tell the core which body the expanded pill wears. Emits commands,
    /// unlike [`Self::set_has_history`]: the style is part of `Expanded`, so
    /// changing it while the bar is up is a new mode to hand over.
    pub fn set_body_style(&mut self, style: BodyStyle) -> Vec<Command> {
        self.body_style = style;
        self.settle()
    }

    /// Tell the core whether anything has ever been transcribed, and get back
    /// which bar buttons are live now — the drawing input the adapter dims a
    /// glyph by.
    ///
    /// The answer comes back from the one call that can change it, so a
    /// caller cannot move the fact and forget to hand over what it means.
    /// Emits no commands: it changes what a button *does*, never what mode
    /// the pill is in.
    #[must_use = "the adapter draws which buttons are live; hand it this"]
    pub fn set_has_history(&mut self, has_history: bool) -> [bool; BUTTON_COUNT] {
        self.has_history = has_history;
        std::array::from_fn(|i| self.enabled(i))
    }

    /// Whether the pill is showing its button bar — see
    /// [`PillMode::shows_bar`], which is the predicate.
    ///
    /// The *bar*, deliberately, not everything clickable. The adapter asks
    /// this to size the region that keeps the pill expanded, and that question
    /// is only ever about the bar: a click-started session is a mouse target
    /// without being one, and asking for the bar's reach around it would hold
    /// a claim open that the session is about to hand back.
    pub fn showing_bar(&self) -> bool {
        self.derive_mode().shows_bar()
    }

    /// Whether button `i` is live. Only Copy is ever disabled, and only with an
    /// empty history.
    fn enabled(&self, i: usize) -> bool {
        match BUTTONS[i].action {
            Action::Copy => self.has_history,
            _ => true,
        }
    }

    /// Which *bar* button the cursor is over, `(x, y)` being its offset from
    /// the pill's centre in logical pixels.
    ///
    /// `None` for the end padding, for the label's band above the bar, for a
    /// disabled button — whose slab is inert, not merely unclickable — and for
    /// a pill that is not showing the bar at all, which is what keeps a stray
    /// `CursorMoved` from lighting anything mid-dictation.
    ///
    /// Deliberately the *bar's* index and nothing else: it is what the hover
    /// indicator and the label are indexed by, and a click-started session's
    /// two buttons are a different list. What can be *pressed* is
    /// [`Self::action_at`], which is the wider question.
    pub fn button_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.showing_bar() {
            return None;
        }
        self.body_style.slab_at(x, y).filter(|&i| self.enabled(i))
    }

    /// What clicking at `(x, y)` does — the one question the adapter asks, so
    /// that "which set of buttons is up" is decided here rather than there.
    ///
    /// Over the bar it is exactly [`Self::button_at`]'s answer read as an
    /// action, so nothing can light up under the cursor and then do nothing
    /// when pressed. Over a click-started session it is cancel or confirm, and
    /// **only while it is recording**: a click that arrives after the handoff
    /// has begun finds no button, which is what makes a late cancel a no-op
    /// rather than a race.
    pub fn action_at(&self, x: f32, y: f32) -> Option<Action> {
        let mode = self.derive_mode();
        if mode.shows_check() {
            return check_slab_at(x, y).map(|i| CHECK_BUTTONS[i].action);
        }
        self.button_at(x, y).map(|i| BUTTONS[i].action)
    }

    /// Apply a session's report. `Finished` is stamped here, not by the session:
    /// the session ends the moment its outcome is known, and the flash outlives it.
    ///
    /// A session running is the one thing that retires a [`Retry`] unserved: a
    /// chord press is a user asking for a pill *now*, and making them wait out
    /// a backoff they cannot see is worse than the create it costs. The
    /// schedule starts over from the failure that follows, so a session cannot
    /// escalate anything either — it is at most one attempt per phase, which is
    /// as often as a hand can press a key.
    pub fn on_session(&mut self, activity: SessionActivity, now: Instant) -> Vec<Command> {
        if activity != SessionActivity::None {
            self.retry = None;
        }
        self.activity = match activity {
            SessionActivity::None => Activity::None,
            SessionActivity::Recording { origin } => Activity::Recording { origin },
            SessionActivity::Processing { since } => Activity::Processing { since },
            SessionActivity::Finished { ok } => Activity::Done { ok, since: now },
        };
        self.settle()
    }

    /// The adapter's report on a [`Command::Create`], and the answer to the
    /// only pill command that can fail.
    ///
    /// `true` gives the core its window back, and returns the mode and the
    /// show the `Create` was standing in front of. `false` leaves it owning
    /// nothing: there is no state to take back, because the core does not
    /// count the window as its until this call says so — which is what keeps
    /// every later `SetMode`, `Show`, `Hide` and `Destroy` off a window that
    /// was never built.
    ///
    /// A failure arms the retry schedule (#54), which from then on is the only
    /// thing that emits a `Create` — see [`Retry`]. The schedule is *not*
    /// restarted here: the create being reported on is one the schedule
    /// already made, and a failure that reset its own backoff would never back
    /// off at all.
    pub fn window_created(&mut self, created: bool, now: Instant) -> Vec<Command> {
        // The answer to a `Create` the core is still waiting on — it emits one
        // and stops, and only ever when it holds neither a window nor a mode.
        // Asserted rather than re-established, so the failure arm has nothing
        // to take back and a report nobody asked for is caught rather than
        // believed. `Session::capture_started` states the same precondition by
        // matching on its phase; this core has no phase to match.
        debug_assert!(!self.window && self.mode.is_none());
        if !created {
            self.retry.get_or_insert(Retry {
                at: now + RETRY_FIRST,
                interval: RETRY_FIRST,
            });
            return Vec::new();
        }
        self.window = true;
        self.retry = None;
        self.settle()
    }

    /// Set the presence axis. Called with the one value the adapter composes
    /// from the residency toggle, the fullscreen watcher and the hover poll —
    /// at launch, on every config reload, and on every loop that moves one of
    /// the three.
    pub fn set_presence(&mut self, presence: Presence) -> Vec<Command> {
        self.presence = presence;
        self.settle()
    }

    /// Whether a later [`Self::tick`] will change something with nothing having
    /// happened. True exactly while the terminal flash is lingering, which is
    /// the pill's one self-expiring state.
    ///
    /// The proximity ladder asks (#49). A flash is a still image once the
    /// handoff has fallen, so nothing else would keep the loop waking — and a
    /// flash retired whenever the user next moved the mouse would be a flash of
    /// no fixed length.
    pub fn lingering(&self) -> bool {
        matches!(self.activity, Activity::Done { .. })
    }

    /// Whether a failed `Create` is still waiting to be tried again — the
    /// ladder's other reason to keep asking (#54).
    ///
    /// Separate from [`Self::lingering`] rather than folded into it, because
    /// the two want different cadences: a flash has half a second to retire on
    /// time, and a retry measures its wait in seconds.
    pub fn retrying(&self) -> bool {
        self.retry.is_some()
    }

    /// Retire the terminal flash once its linger has elapsed, and re-ask for a
    /// window whose create failed. Both emit exactly on their crossing, then
    /// nothing — the animation is otherwise self-driven in the adapter.
    ///
    /// The flash first: retiring it can be the thing that leaves the pill with
    /// no reason to exist, and a retry outliving the state that wanted a
    /// window is the one failure mode the schedule must not have.
    pub fn tick(&mut self, now: Instant) -> Vec<Command> {
        let mut cmds = Vec::new();
        if let Activity::Done { ok, since } = self.activity {
            if now.saturating_duration_since(since) >= linger(ok) {
                self.activity = Activity::None;
                cmds = self.settle();
            }
        }
        cmds.extend(self.retry_due(now));
        cmds
    }

    /// The scheduled `Create`, if its wait has elapsed. The next wait is
    /// doubled and stamped here rather than when the answer comes back, so a
    /// report that never arrives cannot leave the schedule standing still.
    fn retry_due(&mut self, now: Instant) -> Vec<Command> {
        let Some(retry) = self.retry.as_mut() else {
            return Vec::new();
        };
        if now < retry.at {
            return Vec::new();
        }
        retry.interval = (retry.interval * 2).min(RETRY_MAX);
        retry.at = now + retry.interval;
        vec![Command::Create]
    }

    /// The pill mode for the current axes. Activity outranks presence: whenever
    /// a session is saying anything at all, presence has no say.
    fn derive_mode(&self) -> PillMode {
        match self.activity {
            Activity::Recording { origin } => PillMode::Recording { origin },
            Activity::Processing { since } => PillMode::Processing { since },
            Activity::Done { ok, since } => PillMode::Done { ok, since },
            Activity::None => match self.presence {
                Presence::Off | Presence::Suppressed => PillMode::Hidden,
                Presence::Resident { expanded: false } => PillMode::Idle,
                Presence::Resident { expanded: true } => PillMode::Expanded {
                    style: self.body_style,
                },
            },
        }
    }

    /// Reconcile the window against the axes and emit only what changed.
    fn settle(&mut self) -> Vec<Command> {
        let mode = self.derive_mode();
        // A window is worth holding while the pill is resident (even suppressed,
        // where it is only hidden) or while a session is using it.
        let want_window = self.presence != Presence::Off || self.activity != Activity::None;
        let want_shown = want_window && mode != PillMode::Hidden;

        // A retry only ever stands for a window something still wants. The
        // moment nothing does, the schedule goes with it — before the early
        // return below, so that the pill leaving mid-backoff is the end of it.
        if !want_window {
            self.retry = None;
        }

        let mut cmds = Vec::new();
        if want_window && !self.window && self.retry.is_some() {
            // Between scheduled creates: the pill wants a window and is going
            // to ask for one, on the cadence, from `tick`. Nothing else here
            // can run — every command below is addressed to a window — so an
            // axis moving during the backoff is silent rather than a create.
            return Vec::new();
        }
        if want_window && !self.window {
            // On its own, and the core stops believing anything further until
            // it is answered: a layered window can fail to build, and every
            // command after this one is addressed to the window it would have
            // been. `Session::capture_started` is the same seam — the adapter
            // performs the effect, reports the result in, and runs whatever
            // comes back (#53).
            return vec![Command::Create];
        }
        if self.window && self.mode != Some(mode) {
            cmds.push(Command::SetMode(mode));
            self.mode = Some(mode);
        }
        if want_shown != self.shown {
            cmds.push(if want_shown {
                Command::Show
            } else {
                Command::Hide
            });
            self.shown = want_shown;
        }
        if !want_window && self.window {
            cmds.push(Command::Destroy);
            self.window = false;
            self.mode = None;
        }
        cmds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::pill::bodies::{ISLANDS, UNIFIED};
    use crate::pill::buttons::{
        check_centre, check_slab, BAR_H, BUTTON_COUNT, CENTRE, CLICK_H, CLICK_W, ISLAND_GAP,
    };
    use crate::pill::geom::HANDOFF;

    /// A [`Pill`] behind an adapter whose windows always build — the shape
    /// `pill::host` runs, with the `Create` report folded straight back in.
    ///
    /// It exists so that a test about presence, activity or the flash asserts
    /// on one flat command list instead of on the two-step handshake `Create`
    /// costs. The handshake itself has its own test, which drives the core bare
    /// — see `a_window_that_fails_to_build_leaves_the_core_owning_nothing`.
    struct Driven(Pill);

    impl Driven {
        fn new() -> Self {
            Driven(Pill::new())
        }

        /// Perform the commands the way the adapter does, reporting every
        /// `Create` as a success and appending what that returns.
        ///
        /// The report's `now` never matters here: a create that succeeds
        /// schedules nothing.
        fn run(&mut self, cmds: Vec<Command>) -> Vec<Command> {
            let mut out = Vec::new();
            let mut queue: std::collections::VecDeque<Command> = cmds.into();
            while let Some(cmd) = queue.pop_front() {
                out.push(cmd);
                if cmd == Command::Create {
                    queue.extend(self.0.window_created(true, t(0)));
                }
            }
            out
        }

        fn set_presence(&mut self, presence: Presence) -> Vec<Command> {
            let cmds = self.0.set_presence(presence);
            self.run(cmds)
        }

        fn on_session(&mut self, activity: SessionActivity, now: Instant) -> Vec<Command> {
            let cmds = self.0.on_session(activity, now);
            self.run(cmds)
        }

        fn set_body_style(&mut self, style: BodyStyle) -> Vec<Command> {
            let cmds = self.0.set_body_style(style);
            self.run(cmds)
        }

        fn tick(&mut self, now: Instant) -> Vec<Command> {
            let cmds = self.0.tick(now);
            self.run(cmds)
        }

        /// The one mutator that returns no commands, so there is nothing to
        /// drive.
        fn set_has_history(&mut self, has_history: bool) -> [bool; BUTTON_COUNT] {
            self.0.set_has_history(has_history)
        }
    }

    /// Everything that only asks questions — `showing_bar`, `button_at`,
    /// `action_at`, `enabled`, `lingering` — reaches the core unchanged.
    ///
    /// `Deref` and not `DerefMut`, deliberately: a command-returning method
    /// takes `&mut self`, so a new one added to `Pill` and not wrapped above
    /// fails to compile here rather than quietly reaching past the harness and
    /// leaving its `Create` unanswered.
    impl std::ops::Deref for Driven {
        type Target = Pill;
        fn deref(&self) -> &Pill {
            &self.0
        }
    }

    fn t(ms: u64) -> Instant {
        static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let base = *BASE.get_or_init(Instant::now);
        base + Duration::from_millis(ms)
    }

    /// The last mode the core handed over while reaching `presence` × `activity`
    /// from scratch, read off the command lists — never off private state.
    /// `None` means it never handed over a mode at all.
    fn mode_for(presence: Presence, activity: SessionActivity) -> Option<PillMode> {
        let mut p = Driven::new();
        let mut cmds = p.set_presence(presence);
        cmds.extend(p.on_session(activity, t(0)));
        cmds.iter().rev().find_map(|c| match c {
            Command::SetMode(m) => Some(*m),
            _ => None,
        })
    }

    /// Every presence × activity pair, as one table. The rows where they
    /// disagree are the point: activity wins in all of them.
    #[test]
    fn mode_is_derived_from_presence_and_activity() {
        let rec = SessionActivity::Recording {
            origin: Origin::Hotkey,
        };
        let proc = SessionActivity::Processing { since: t(0) };
        let fin = SessionActivity::Finished { ok: true };
        let cases = [
            // Presence alone, with no session running. `Off` × `None` derives
            // `Hidden` like `Suppressed` does, but from a standing start there
            // is no window to hand it to, so nothing is emitted at all —
            // reaching that same cell *with* a window is asserted in
            // `a_session_that_never_shows_anything_leaves_no_window_behind`.
            (Presence::Off, SessionActivity::None, None),
            (
                Presence::Suppressed,
                SessionActivity::None,
                Some(PillMode::Hidden),
            ),
            (
                Presence::Resident { expanded: false },
                SessionActivity::None,
                Some(PillMode::Idle),
            ),
            (
                Presence::Resident { expanded: true },
                SessionActivity::None,
                Some(ISLANDS),
            ),
            // Recording, from each presence.
            (
                Presence::Off,
                rec,
                Some(PillMode::Recording {
                    origin: Origin::Hotkey,
                }),
            ),
            (
                Presence::Suppressed,
                rec,
                Some(PillMode::Recording {
                    origin: Origin::Hotkey,
                }),
            ),
            (
                Presence::Resident { expanded: false },
                rec,
                Some(PillMode::Recording {
                    origin: Origin::Hotkey,
                }),
            ),
            (
                Presence::Resident { expanded: true },
                rec,
                Some(PillMode::Recording {
                    origin: Origin::Hotkey,
                }),
            ),
            // Processing, from each presence.
            (
                Presence::Off,
                proc,
                Some(PillMode::Processing { since: t(0) }),
            ),
            (
                Presence::Suppressed,
                proc,
                Some(PillMode::Processing { since: t(0) }),
            ),
            (
                Presence::Resident { expanded: false },
                proc,
                Some(PillMode::Processing { since: t(0) }),
            ),
            (
                Presence::Resident { expanded: true },
                proc,
                Some(PillMode::Processing { since: t(0) }),
            ),
            // The terminal flash, from each presence.
            (
                Presence::Off,
                fin,
                Some(PillMode::Done {
                    ok: true,
                    since: t(0),
                }),
            ),
            (
                Presence::Suppressed,
                fin,
                Some(PillMode::Done {
                    ok: true,
                    since: t(0),
                }),
            ),
            (
                Presence::Resident { expanded: false },
                fin,
                Some(PillMode::Done {
                    ok: true,
                    since: t(0),
                }),
            ),
            (
                Presence::Resident { expanded: true },
                fin,
                Some(PillMode::Done {
                    ok: true,
                    since: t(0),
                }),
            ),
        ];
        for (presence, activity, expected) in cases {
            assert_eq!(
                mode_for(presence, activity),
                expected,
                "presence {presence:?} x activity {activity:?}"
            );
        }
    }

    // The handoff is longer than the flash's own fade is quick, and long enough
    // at the ~30 Hz redraw to be an animation rather than a couple of frames.
    #[test]
    fn the_handoff_is_long_enough_to_read_as_motion() {
        assert!(HANDOFF.dur >= Duration::from_millis(250));
        assert!(HANDOFF.dur < SUCCESS_LINGER);
    }

    #[test]
    fn a_session_is_visible_even_when_a_fullscreen_app_suppresses_the_pill() {
        let mut p = Driven::new();
        // Resident, then a fullscreen app takes focus: hidden, window kept.
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![
                Command::Create,
                Command::SetMode(PillMode::Idle),
                Command::Show
            ]
        );
        assert_eq!(
            p.set_presence(Presence::Suppressed),
            vec![Command::SetMode(PillMode::Hidden), Command::Hide]
        );
        // A chord press is an explicit request — suppression never wins over it.
        assert_eq!(
            p.on_session(
                SessionActivity::Recording {
                    origin: Origin::Hotkey
                },
                t(0)
            ),
            vec![
                Command::SetMode(PillMode::Recording {
                    origin: Origin::Hotkey
                }),
                Command::Show
            ]
        );
        // The whole session shows through: bars, the breathing border, and the
        // flash the user is actually waiting on.
        assert_eq!(
            p.on_session(SessionActivity::Processing { since: t(500) }, t(500)),
            vec![Command::SetMode(PillMode::Processing { since: t(500) })]
        );
        assert_eq!(
            p.on_session(SessionActivity::Finished { ok: true }, t(900)),
            vec![Command::SetMode(PillMode::Done {
                ok: true,
                since: t(900)
            })]
        );
        // And when the flash retires the pill goes back where suppression left
        // it — off the game, window kept, because the state after a session is
        // derived from presence rather than remembered.
        assert_eq!(
            p.tick(t(900) + SUCCESS_LINGER),
            vec![Command::SetMode(PillMode::Hidden), Command::Hide]
        );
    }

    #[test]
    fn hover_cannot_expand_a_recording_pill() {
        let mut p = Driven::new();
        p.set_presence(Presence::Resident { expanded: false });
        p.on_session(
            SessionActivity::Recording {
                origin: Origin::Hotkey,
            },
            t(0),
        );
        // The cursor drifts over the pill mid-capture: no mode change at all.
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: true }),
            vec![]
        );
    }

    #[test]
    fn tick_past_linger_retires_the_flash_exactly_once() {
        let mut p = Driven::new();
        p.on_session(SessionActivity::Processing { since: t(0) }, t(0));
        assert_eq!(
            p.on_session(SessionActivity::Finished { ok: true }, t(2000)),
            vec![Command::SetMode(PillMode::Done {
                ok: true,
                since: t(2000)
            })]
        );
        // Before the linger elapses: nothing.
        let early = t(2000) + SUCCESS_LINGER - Duration::from_millis(1);
        assert!(p.tick(early).is_empty());
        // Once past it, the pill goes — presence is Off, so it has nowhere to
        // return to...
        let late = t(2000) + SUCCESS_LINGER;
        assert_eq!(
            p.tick(late),
            vec![
                Command::SetMode(PillMode::Hidden),
                Command::Hide,
                Command::Destroy
            ]
        );
        // ...and never again.
        assert!(p.tick(late + Duration::from_secs(1)).is_empty());
    }

    /// What the proximity ladder asks before deciding whether the loop may
    /// sleep with no timer: a flash is the one thing that expires on its own,
    /// and nothing else would be waking anyone to retire it.
    #[test]
    fn only_a_flash_says_it_is_lingering() {
        let mut p = Driven::new();
        assert!(!p.lingering());
        p.on_session(
            SessionActivity::Recording {
                origin: Origin::Hotkey,
            },
            t(0),
        );
        assert!(!p.lingering());
        p.on_session(SessionActivity::Processing { since: t(100) }, t(100));
        assert!(!p.lingering());
        p.on_session(SessionActivity::Finished { ok: true }, t(200));
        assert!(p.lingering());
        // And it stops the moment the tick that retires it lands.
        assert!(!p.tick(t(200) + SUCCESS_LINGER).is_empty());
        assert!(!p.lingering());
    }

    #[test]
    fn a_failed_flash_holds_for_the_longer_linger() {
        let mut p = Driven::new();
        p.on_session(SessionActivity::Finished { ok: false }, t(0));
        // A success would already be gone by here.
        assert!(p.tick(t(0) + SUCCESS_LINGER).is_empty());
        assert_eq!(p.tick(t(0) + ERROR_LINGER).len(), 3);
    }

    #[test]
    fn the_state_after_a_session_is_derived_from_presence_not_remembered() {
        let mut p = Driven::new();
        // The session starts with the pill off...
        p.on_session(
            SessionActivity::Recording {
                origin: Origin::Hotkey,
            },
            t(0),
        );
        // ...and residency is switched on while it runs. Activity outranks
        // presence, so nothing changes on screen yet.
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![]
        );
        p.on_session(SessionActivity::Finished { ok: true }, t(1000));
        // The flash retires to the *current* presence, not to where it started.
        assert_eq!(
            p.tick(t(1000) + SUCCESS_LINGER),
            vec![Command::SetMode(PillMode::Idle)]
        );
    }

    #[test]
    fn residency_switched_off_mid_flash_takes_the_window_with_it() {
        let mut p = Driven::new();
        p.set_presence(Presence::Resident { expanded: false });
        p.on_session(SessionActivity::Finished { ok: true }, t(0));
        // Toggled off during the flash: the flash still owns the pill.
        assert_eq!(p.set_presence(Presence::Off), vec![]);
        // And when it retires there is nothing left to return to.
        assert_eq!(
            p.tick(t(0) + SUCCESS_LINGER),
            vec![
                Command::SetMode(PillMode::Hidden),
                Command::Hide,
                Command::Destroy
            ]
        );
    }

    #[test]
    fn a_resident_window_is_created_once_and_survives_a_whole_session() {
        let mut p = Driven::new();
        let mut cmds = p.set_presence(Presence::Resident { expanded: false });
        cmds.extend(p.on_session(
            SessionActivity::Recording {
                origin: Origin::Hotkey,
            },
            t(0),
        ));
        cmds.extend(p.on_session(SessionActivity::Processing { since: t(500) }, t(500)));
        cmds.extend(p.on_session(SessionActivity::Finished { ok: true }, t(900)));
        cmds.extend(p.tick(t(900) + SUCCESS_LINGER));
        assert_eq!(
            cmds.iter().filter(|c| **c == Command::Create).count(),
            1,
            "{cmds:?}"
        );
        assert!(!cmds.contains(&Command::Destroy), "{cmds:?}");
    }

    #[test]
    fn a_session_that_never_shows_anything_leaves_no_window_behind() {
        let mut p = Driven::new();
        // Too short a capture, or nothing usable said: straight back to None.
        assert!(p.on_session(SessionActivity::None, t(0)).is_empty());
        assert!(p
            .on_session(
                SessionActivity::Recording {
                    origin: Origin::Hotkey
                },
                t(0)
            )
            .contains(&Command::Create));
        assert_eq!(
            p.on_session(SessionActivity::None, t(100)),
            vec![
                Command::SetMode(PillMode::Hidden),
                Command::Hide,
                Command::Destroy
            ]
        );
    }

    /// Residency turned on: the nub arrives, once, and stays. This is the whole
    /// of what the toggle does from a standing start.
    #[test]
    fn switching_residency_on_puts_the_nub_up_and_leaves_it_there() {
        let mut p = Driven::new();
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![
                Command::Create,
                Command::SetMode(PillMode::Idle),
                Command::Show
            ]
        );
        // Idempotent: a config reload that didn't change residency is not a
        // reason to touch the window.
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![]
        );
        // And nothing retires a nub — `tick` is the flash's clock alone.
        assert!(p.tick(t(60_000)).is_empty());
    }

    /// The idle → hidden transition: residency turned off with nothing running.
    /// The pill goes, and the window goes with it, because there is nothing
    /// left for it to do.
    #[test]
    fn switching_residency_off_while_idle_takes_the_pill_and_its_window() {
        let mut p = Driven::new();
        p.set_presence(Presence::Resident { expanded: false });
        assert_eq!(
            p.set_presence(Presence::Off),
            vec![
                Command::SetMode(PillMode::Hidden),
                Command::Hide,
                Command::Destroy
            ]
        );
        assert_eq!(p.set_presence(Presence::Off), vec![]);
    }

    /// Toggled OFF mid-session: the pill is not snatched away. It rides out
    /// Recording and Processing, holds the flash, and only then goes.
    #[test]
    fn residency_switched_off_mid_session_rides_the_session_out() {
        let mut p = Driven::new();
        p.set_presence(Presence::Resident { expanded: false });
        p.on_session(
            SessionActivity::Recording {
                origin: Origin::Hotkey,
            },
            t(0),
        );
        // The user saves settings with residency off while still speaking.
        assert_eq!(p.set_presence(Presence::Off), vec![]);
        // Recording and Processing are unaffected — activity outranks presence.
        assert_eq!(
            p.on_session(SessionActivity::Processing { since: t(500) }, t(500)),
            vec![Command::SetMode(PillMode::Processing { since: t(500) })]
        );
        assert_eq!(
            p.on_session(SessionActivity::Finished { ok: true }, t(800)),
            vec![Command::SetMode(PillMode::Done {
                ok: true,
                since: t(800)
            })]
        );
        // The flash holds its full linger...
        assert!(p
            .tick(t(800) + SUCCESS_LINGER - Duration::from_millis(1))
            .is_empty());
        // ...and only when it retires does the pill leave.
        assert_eq!(
            p.tick(t(800) + SUCCESS_LINGER),
            vec![
                Command::SetMode(PillMode::Hidden),
                Command::Hide,
                Command::Destroy
            ]
        );
    }

    /// Toggled ON mid-session: nothing appears mid-dictation, and the flash
    /// retires to the nub rather than to nothing. The other direction of the
    /// same rule — the return state is derived, never remembered.
    #[test]
    fn residency_switched_on_mid_session_shows_the_nub_once_the_flash_retires() {
        let mut p = Driven::new();
        p.on_session(
            SessionActivity::Recording {
                origin: Origin::Hotkey,
            },
            t(0),
        );
        // Turned on while recording: nothing on screen changes.
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![]
        );
        p.on_session(SessionActivity::Processing { since: t(500) }, t(500));
        p.on_session(SessionActivity::Finished { ok: false }, t(900));
        // The longer linger, since this one failed.
        assert!(p.tick(t(900) + SUCCESS_LINGER).is_empty());
        // The flash resolves to the nub, and the window is kept — no Hide, no
        // Destroy, because the pill has somewhere to be.
        assert_eq!(
            p.tick(t(900) + ERROR_LINGER),
            vec![Command::SetMode(PillMode::Idle)]
        );
    }

    /// A session started with residency off, toggled on and off again before it
    /// ends, resolves to whatever presence says at the moment the flash retires
    /// — not to any state it passed through on the way.
    #[test]
    fn only_the_presence_at_retirement_decides_where_the_flash_goes() {
        let mut p = Driven::new();
        p.on_session(SessionActivity::Finished { ok: true }, t(0));
        p.set_presence(Presence::Resident { expanded: false });
        p.set_presence(Presence::Off);
        p.set_presence(Presence::Resident { expanded: false });
        assert_eq!(
            p.tick(t(0) + SUCCESS_LINGER),
            vec![Command::SetMode(PillMode::Idle)]
        );
    }

    /// The bar under each body: same buttons, same actions, and the same rule
    /// about what is between them. Only the numbers differ, because only the
    /// body does.
    #[test]
    fn switching_the_body_changes_nothing_about_what_the_bar_can_do() {
        for style in [BodyStyle::Islands, BodyStyle::Unified] {
            let mut p = expanded();
            p.set_body_style(style);
            assert!(p.showing_bar(), "{style:?}");
            // Every button is reachable, at its own centre, in the list's own
            // order — which is the whole of "same buttons, same actions".
            let actions: Vec<Option<Action>> = (0..BUTTON_COUNT)
                .map(|i| p.action_at(style.settled_centre(i), 0.0))
                .collect();
            assert_eq!(
                actions,
                vec![
                    Some(Action::Copy),
                    Some(Action::Dictate),
                    Some(Action::Settings)
                ],
                "{style:?}"
            );
            // Nothing between two buttons is a dead zone...
            for i in 1..BUTTON_COUNT {
                let seam = style.slab(i).0;
                assert!(
                    p.action_at(seam - 0.5, 0.0).is_some(),
                    "{style:?} at {seam}"
                );
                assert!(
                    p.action_at(seam + 0.5, 0.0).is_some(),
                    "{style:?} at {seam}"
                );
            }
            // ...the end padding is inert, whether it is bare desktop or the
            // body's own last few pixels.
            //
            // The one place the two bodies genuinely differ, and it is here
            // rather than hidden: no button is hit either way, but under
            // islands the click lands on the desktop and reaches the app
            // below, where a unified body swallows it. That is what one body
            // *is* — the click-started pill's own pad has done the same since
            // #47 — and it is not something the bar can do or stop doing.
            for x in [style.slab(0).0 - 0.5, style.slab(BUTTON_COUNT - 1).1] {
                assert_eq!(p.action_at(x, 0.0), None, "{style:?} at {x}");
            }
            // ...the label's band above is not a button...
            assert_eq!(p.action_at(0.0, -BAR_H), None, "{style:?}");
            // ...and a disabled Copy is inert rather than merely unclickable.
            p.set_has_history(false);
            assert_eq!(p.action_at(style.settled_centre(0), 0.0), None, "{style:?}");
            assert_eq!(
                p.action_at(style.settled_centre(CENTRE), 0.0),
                Some(Action::Dictate),
                "{style:?}"
            );
        }
    }

    /// The style reaches the adapter on the mode, the way an origin does — so
    /// a save while the bar is up hands over a new `Expanded` rather than
    /// leaving the wrong body on screen until the cursor moves.
    #[test]
    fn the_body_style_rides_on_the_expanded_mode() {
        let mut p = Driven::new();
        p.set_presence(Presence::Resident { expanded: true });
        assert_eq!(
            p.set_body_style(BodyStyle::Unified),
            vec![Command::SetMode(UNIFIED)]
        );
        // Idempotent, like every other setter here: a reload that changed
        // nothing is not a reason to redraw.
        assert_eq!(p.set_body_style(BodyStyle::Unified), vec![]);
        assert_eq!(
            p.set_body_style(BodyStyle::Islands),
            vec![Command::SetMode(ISLANDS)]
        );
        // And with no bar on screen it is a setting nobody is looking at: the
        // nub is the nub under either body.
        p.set_presence(Presence::Resident { expanded: false });
        assert_eq!(p.set_body_style(BodyStyle::Unified), vec![]);
    }

    /// The one command that can fail, driven both ways. Everything else in this
    /// module is asserted through [`Driven`], which always builds the window —
    /// this is the test that does not.
    #[test]
    fn a_window_that_fails_to_build_leaves_the_core_owning_nothing() {
        let mut p = Pill::new();
        // `Create` comes on its own: everything after it is addressed to a
        // window that does not exist yet.
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![Command::Create]
        );
        // It fails. Nothing follows — no mode to hand over, nothing to show.
        assert!(p.window_created(false, t(0)).is_empty());
        // A whole session runs against the pill that isn't there. Not one of
        // those events is addressed to a window: no `SetMode`, `Show`, `Hide`
        // or `Destroy` reaches an adapter holding nothing — the only thing any
        // of them can be is another ask.
        let mut asked = 0;
        for cmds in [
            p.on_session(SessionActivity::Finished { ok: true }, t(0)),
            p.window_created(false, t(0)),
            p.tick(t(0) + SUCCESS_LINGER),
            p.set_presence(Presence::Resident { expanded: true }),
        ] {
            for cmd in cmds {
                assert_eq!(cmd, Command::Create, "addressed to no window");
                asked += 1;
            }
        }
        // And only the session is: the backoff owns the schedule from here,
        // and presence moving during it does not jump the queue (#54).
        assert_eq!(asked, 1);
        // The scheduled one builds, and starts from a clean slate — the mode
        // the core never got to hand over is handed over now, rather than
        // skipped as unchanged. And it is the mode the axes derive *at the
        // retry*: the create that failed was standing in front of `Idle`, and
        // the hover that arrived while the pill was dead still counts.
        assert_eq!(p.tick(t(0) + RETRY_FIRST), vec![Command::Create]);
        assert_eq!(
            p.window_created(true, t(0) + RETRY_FIRST),
            vec![Command::SetMode(ISLANDS), Command::Show]
        );
        assert!(!p.retrying());
        // And the pill it now owns is a working one.
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![Command::SetMode(PillMode::Idle)]
        );
    }

    /// The cadence, driven at the rate the loop actually settles the core:
    /// `Rung::Animating`'s 33 ms. Two minutes of frames, and seven creates —
    /// which is the whole of "does not emit a `Create` on every frame".
    ///
    /// Every attempt fails, so this is also the assertion that a failure does
    /// not restart its own schedule: the gaps double regardless.
    #[test]
    fn a_failed_create_backs_off_instead_of_asking_every_frame() {
        let mut p = Pill::new();
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![Command::Create]
        );
        assert!(p.window_created(false, t(0)).is_empty());

        let mut asked = Vec::new();
        let mut ms = 0;
        let mut frames = 0;
        while ms <= 120_000 {
            for cmd in p.tick(t(ms)) {
                assert_eq!(cmd, Command::Create, "addressed to no window");
                asked.push(ms);
                assert!(p.window_created(false, t(ms)).is_empty());
            }
            frames += 1;
            ms += 33;
        }
        assert!(frames > 3000, "{frames} frames");

        // 1 s, doubling to the 30 s ceiling, and 30 s from then on. Each lands
        // on the first frame at or after its deadline, so a gap is allowed to
        // run one frame long and no further.
        let want = [1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000];
        assert_eq!(asked.len(), want.len(), "{asked:?}");
        let mut prev = 0;
        for (i, want) in want.iter().enumerate() {
            let gap = asked[i] - prev;
            assert!(
                (*want..want + 33).contains(&gap),
                "attempt {i} came {gap} ms after the last, wanted {want}"
            );
            prev = asked[i];
        }
        // And it never gives up: there is no attempt count that tells a
        // passing failure from a permanent one, so the schedule decays rather
        // than stopping.
        assert!(p.retrying());
    }

    /// The case the ticket names as already working, and the reason the gate
    /// is on presence rather than on everything that moves: with residency on,
    /// a chord press deep into the backoff is a user asking for a pill, and it
    /// asks there and then rather than waiting out half a minute it cannot see.
    #[test]
    fn a_session_starting_mid_backoff_asks_again_there_and_then() {
        let mut p = Pill::new();
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![Command::Create]
        );
        assert!(p.window_created(false, t(0)).is_empty());
        // Four failed attempts in, the next one is fifteen seconds out.
        for ms in [1_000, 3_000, 7_000, 15_000] {
            assert_eq!(p.tick(t(ms)), vec![Command::Create], "at {ms} ms");
            assert!(p.window_created(false, t(ms)).is_empty());
        }
        assert!(p.tick(t(20_000)).is_empty());
        assert_eq!(
            p.on_session(
                SessionActivity::Recording {
                    origin: Origin::Hotkey
                },
                t(20_000)
            ),
            vec![Command::Create]
        );
        // This one builds, and the session gets the pill it pressed for.
        assert_eq!(
            p.window_created(true, t(20_000)),
            vec![
                Command::SetMode(PillMode::Recording {
                    origin: Origin::Hotkey
                }),
                Command::Show
            ]
        );
    }

    /// The retry stands for a window something still wants. The moment nothing
    /// does, it goes — a schedule outliving its reason would build a pill onto
    /// a desktop that asked for none.
    #[test]
    fn a_retry_never_outlives_the_state_that_wanted_a_window() {
        let mut p = Pill::new();
        assert_eq!(
            p.set_presence(Presence::Resident { expanded: false }),
            vec![Command::Create]
        );
        assert!(p.window_created(false, t(0)).is_empty());
        assert!(p.retrying());
        // Residency switched off mid-backoff.
        assert!(p.set_presence(Presence::Off).is_empty());
        assert!(!p.retrying());
        assert!(p.tick(t(60_000)).is_empty());
        // And the next thing that wants a pill asks immediately — nothing is
        // left holding the queue open.
        assert_eq!(
            p.on_session(
                SessionActivity::Recording {
                    origin: Origin::Hotkey
                },
                t(60_000)
            ),
            vec![Command::Create]
        );
    }

    /// The same rule from the other end, and the ordering that makes it bite:
    /// a session-only pill whose window failed has a flash that runs out
    /// *before* the first retry is due, so the schedule must be cleared by the
    /// tick that retires it rather than by anything later.
    #[test]
    fn a_flash_that_retires_to_nothing_takes_the_retry_with_it() {
        assert!(SUCCESS_LINGER < RETRY_FIRST);
        let mut p = Pill::new();
        assert_eq!(
            p.on_session(SessionActivity::Finished { ok: true }, t(0)),
            vec![Command::Create]
        );
        assert!(p.window_created(false, t(0)).is_empty());
        assert!(p.retrying());
        assert!(p.tick(t(0) + SUCCESS_LINGER).is_empty());
        assert!(!p.retrying());
        assert!(p.tick(t(0) + RETRY_FIRST).is_empty());
    }

    /// The two questions the ladder asks are separate because the two waits
    /// are: a flash has half a second to retire on time, a retry measures its
    /// in seconds.
    #[test]
    fn a_pending_retry_is_not_a_lingering_flash() {
        let mut p = Pill::new();
        p.set_presence(Presence::Resident { expanded: false });
        p.window_created(false, t(0));
        assert!(p.retrying() && !p.lingering());
    }

    /// A pill with buttons up, and something to copy.
    fn expanded() -> Driven {
        let mut p = Driven::new();
        p.set_has_history(true);
        p.set_presence(Presence::Resident { expanded: true });
        p
    }

    // Where the hit tests aim, asked of `pill::buttons` rather than retyped:
    // these are tests of what the core does with a position, and a layout
    // retune is not a reason for them to fail.

    /// The islands bar's centre for the button that does `action`.
    fn centre(action: Action) -> f32 {
        let i = BUTTONS.iter().position(|b| b.action == action).unwrap();
        BodyStyle::Islands.settled_centre(i)
    }

    /// Where the check button that does `action` sits, and its index.
    fn check(action: Action) -> (f32, usize) {
        let i = CHECK_BUTTONS
            .iter()
            .position(|b| b.action == action)
            .unwrap();
        (check_centre(CLICK_W, i), i)
    }

    /// Every bar button's centre.
    fn bar_centres() -> Vec<f32> {
        BUTTONS.iter().map(|b| centre(b.action)).collect()
    }

    /// The gaps are not dead zones. Sliding from Dictate to Settings crosses
    /// 3px of bare desktop, and the hover must not flicker off in it.
    #[test]
    fn a_click_in_the_gap_lands_on_the_adjacent_button() {
        let p = expanded();
        // Each gap's near quarter belongs to the island beside it.
        for (left, right) in BUTTONS.iter().zip(&BUTTONS[1..]) {
            let gap = centre(left.action) + left.w / 2.0;
            assert_eq!(p.action_at(gap + ISLAND_GAP * 0.25, 0.0), Some(left.action));
            assert_eq!(
                p.action_at(gap + ISLAND_GAP * 0.75, 0.0),
                Some(right.action)
            );
        }
        // And the islands themselves, at their centres.
        for b in &BUTTONS {
            assert_eq!(p.action_at(centre(b.action), 0.0), Some(b.action));
        }
    }

    /// Past the last island is end padding: it holds the pill expanded with
    /// nothing lit.
    #[test]
    fn a_click_in_the_end_padding_hits_nothing() {
        let p = expanded();
        let end = BodyStyle::Islands.bar_width() / 2.0;
        for x in [
            -end - 3.0,
            -end - 1.0,
            -end - 0.5,
            end,
            end + 1.0,
            end + 3.0,
        ] {
            assert_eq!(p.button_at(x, 0.0), None, "at {x}");
            assert_eq!(p.action_at(x, 0.0), None, "at {x}");
        }
    }

    /// A slab is full bar height and no more. Above the bar is the label's
    /// band, which is part of the window and part of no button — the cursor is
    /// over the pill up there without being over anything to press.
    #[test]
    fn the_label_band_above_the_bar_hits_nothing() {
        let p = expanded();
        let edge = BAR_H / 2.0;
        // Inside the bar, top to bottom, over each island.
        for x in bar_centres() {
            for y in [-edge + 0.1, 0.0, edge - 0.1] {
                assert!(p.button_at(x, y).is_some(), "at ({x}, {y})");
            }
        }
        // And just outside it, where the label lives.
        for y in [-edge - 0.1, -BAR_H, -2.0 * BAR_H, edge + 0.1] {
            assert_eq!(p.button_at(0.0, y), None, "at y {y}");
            assert_eq!(p.action_at(0.0, y), None, "at y {y}");
        }
    }

    /// With nothing recorded, Copy is disabled rather than silently no-op'ing —
    /// and its slab is inert, so it does not light up either. Its neighbours
    /// are unaffected.
    #[test]
    fn copy_is_inert_with_an_empty_history() {
        let mut p = Driven::new();
        p.set_presence(Presence::Resident { expanded: true });
        let copy = centre(Action::Copy);
        assert!(!p.enabled(0));
        assert_eq!(p.button_at(copy, 0.0), None);
        assert_eq!(p.action_at(copy, 0.0), None);
        assert_eq!(
            p.action_at(centre(Action::Dictate), 0.0),
            Some(Action::Dictate)
        );
        // The first transcript of the session brings it to life.
        assert!(p.set_has_history(true)[0]);
        assert_eq!(p.action_at(copy, 0.0), Some(Action::Copy));
    }

    /// Hover cannot expand a recording pill — and with no bar on screen there
    /// is nothing to hit either, whatever the cursor is doing over it.
    #[test]
    fn the_buttons_are_inert_while_a_session_runs() {
        let mut p = expanded();
        assert!(p.showing_bar());
        p.on_session(
            SessionActivity::Recording {
                origin: Origin::Hotkey,
            },
            t(0),
        );
        assert!(!p.showing_bar());
        for x in bar_centres() {
            assert_eq!(p.button_at(x, 0.0), None, "at {x}");
            assert_eq!(p.action_at(x, 0.0), None, "at {x}");
        }
        // And they come back when the flash retires to the hovered nub.
        p.on_session(SessionActivity::Finished { ok: true }, t(100));
        p.tick(t(100) + SUCCESS_LINGER);
        assert_eq!(
            p.action_at(centre(Action::Dictate), 0.0),
            Some(Action::Dictate)
        );
    }

    #[test]
    fn a_click_started_session_reaches_the_adapter_as_one() {
        let mut p = Driven::new();
        assert!(p
            .on_session(
                SessionActivity::Recording {
                    origin: Origin::Click
                },
                t(0)
            )
            .contains(&Command::SetMode(PillMode::Recording {
                origin: Origin::Click
            })));
    }

    /// A pill recording something the user started with the mouse.
    fn click_recording() -> Driven {
        let mut p = expanded();
        p.on_session(
            SessionActivity::Recording {
                origin: Origin::Click,
            },
            t(0),
        );
        p
    }

    /// Origin decides presentation: the same session, started the other way,
    /// shows the two buttons and is a mouse target.
    #[test]
    fn origin_decides_whether_a_recording_pill_is_clickable() {
        let hotkey = PillMode::Recording {
            origin: Origin::Hotkey,
        };
        let click = PillMode::Recording {
            origin: Origin::Click,
        };
        // A hotkey session is bare: no buttons at all, so `WS_EX_TRANSPARENT`
        // stays on and clicks pass through to the app being dictated into.
        assert!(!hotkey.shows_buttons());
        assert!(!hotkey.shows_bar() && !hotkey.shows_check());
        // A click-started one shows its check — and is still not the bar, which
        // is what keeps hover, the label and the slabs off it.
        assert!(click.shows_buttons());
        assert!(click.shows_check() && !click.shows_bar());
        // And the bar is the bar: clickable, but never a check.
        for bar in [ISLANDS, UNIFIED] {
            assert!(bar.shows_bar() && !bar.shows_check(), "{bar:?}");
        }
    }

    /// Cancel and confirm, at their centres and across the gap that separates
    /// them from the waveform — which belongs to the button, as the bar's gaps
    /// do. The pad past each button is inert.
    #[test]
    fn the_check_is_hit_across_its_button_and_its_inner_gap() {
        let p = click_recording();
        let (cancel, c) = check(Action::Cancel);
        let (confirm, k) = check(Action::Confirm);
        assert_eq!(p.action_at(cancel, 0.0), Some(Action::Cancel));
        assert_eq!(p.action_at(confirm, 0.0), Some(Action::Confirm));
        // Inward, to the middle of the gap.
        assert_eq!(
            p.action_at(check_slab(c).1 - 0.5, 0.0),
            Some(Action::Cancel)
        );
        assert_eq!(
            p.action_at(check_slab(k).0 + 0.5, 0.0),
            Some(Action::Confirm)
        );
        // The waveform between them is not a button.
        for x in [check_slab(c).1, 0.0, check_slab(k).0 - 0.5] {
            assert_eq!(p.action_at(x, 0.0), None, "at {x}");
        }
        // Nor is the pad outside them, nor above or below the body.
        let over = CLICK_H / 2.0 + 1.0;
        for (x, y) in [
            (check_slab(c).0 - 0.5, 0.0),
            (check_slab(k).1, 0.0),
            (cancel, -over),
            (confirm, over),
        ] {
            assert_eq!(p.action_at(x, y), None, "at ({x}, {y})");
        }
    }

    /// The bar's own machinery must not follow the pill into a session: hover
    /// and the label are indexed by the bar's list, and a click-started pill is
    /// not the bar however clickable it is.
    #[test]
    fn a_click_started_session_lights_no_bar_button() {
        let p = click_recording();
        let (confirm, _) = check(Action::Confirm);
        assert!(p.action_at(confirm, 0.0).is_some(), "it is a mouse target");
        let (cancel, _) = check(Action::Cancel);
        for x in bar_centres().into_iter().chain([cancel, confirm]) {
            assert_eq!(p.button_at(x, 0.0), None, "at {x}");
        }
    }

    /// Cancel is Recording-only. A click that arrives after the handoff has
    /// begun — the button was under the cursor a frame ago — finds nothing,
    /// rather than discarding a capture that is already at the worker.
    #[test]
    fn the_check_does_not_survive_the_handoff() {
        let mut p = click_recording();
        let (cancel, _) = check(Action::Cancel);
        let (confirm, _) = check(Action::Confirm);
        assert_eq!(p.action_at(cancel, 0.0), Some(Action::Cancel));
        p.on_session(SessionActivity::Processing { since: t(100) }, t(100));
        for x in [cancel, 0.0, confirm] {
            assert_eq!(p.action_at(x, 0.0), None, "at {x}");
        }
        // Nor does the flash that follows it.
        p.on_session(SessionActivity::Finished { ok: true }, t(200));
        assert_eq!(p.action_at(confirm, 0.0), None);
    }

    /// And once it is over, the bar the session came out of is back — with its
    /// own buttons, at their own places.
    #[test]
    fn a_cancelled_session_hands_the_bar_back() {
        let mut p = click_recording();
        // Cancel reports no session at all: no flash to sit through.
        p.on_session(SessionActivity::None, t(500));
        for b in &BUTTONS {
            assert_eq!(p.action_at(centre(b.action), 0.0), Some(b.action));
        }
    }
}
