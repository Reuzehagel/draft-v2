// The pill's side of the event loop: everything the app loop used to hold
// about the pill besides the session. It owns the **Pill core** and the pill
// adapter, and the drivers of **presence** — the residency toggle, the
// **fullscreen watcher** and the hover poll — plus the **home monitor**, the
// display snapshot, the **pill hook**'s events and the **proximity ladder**'s
// signals. The app loop hands it the session's activity, the config, the
// history fact and the window's events, and asks it how long to sleep.

use std::collections::VecDeque;
use std::time::Instant;

use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::window::WindowId;

use crate::config::PillConfig;
use crate::pill::adapter::PillAdapter;
use crate::pill::core::{self, Action, BodyStyle, Pill, Presence};
use crate::pill::hook::HookEvent;
use crate::pill::monitor::{self, Displays, Home};
use crate::pill::{fullscreen, ladder};
use crate::session::SessionActivity;

pub struct PillHost {
    /// The pure owner of the pill's life. `Session` is one of its drivers; the
    /// residency toggle, the hover poll and the fullscreen watcher are the rest.
    core: Pill,
    adapter: PillAdapter,
    /// `[pill] resident`, as of the last config.
    resident: bool,
    /// `[pill] body_style`, as the Pill core names it.
    body_style: BodyStyle,
    /// Whether a fullscreen app is on the pill's home monitor. Pure: it is fed
    /// a probe and says when the answer moved.
    fullscreen: fullscreen::Watcher,
    /// The `EVENT_SYSTEM_FOREGROUND` hook, alive exactly while the pill is
    /// resident — with residency off there is no hook, no probe, and no idle
    /// work at all. `None` also when installing it failed, which costs reaction
    /// speed and nothing else. Installed once the loop runs: the hook has to
    /// be registered on the thread with the message loop.
    foreground_hook: Option<fullscreen::ForegroundHook>,
    /// Whether the cursor is on the pill, as [`Self::poll_hover`] last saw it.
    /// Held here rather than pushed straight at the core because presence is
    /// decided by three facts at once — see [`Self::presence`].
    hovered: bool,
    /// Whether the cursor is within [`ladder::NEAR_BAND`] of the pill, as
    /// [`Self::poll_hover`] last saw it. The ladder's own signal, beside the
    /// `hovered` the same cursor read produces.
    near: bool,
    /// Which monitor the pill lives on, and the policy deriving it. Pure: it is
    /// fed the display snapshot below plus the cheap per-poll signals, and says
    /// when the answer moved.
    home: Home,
    /// The connected monitors as of the last enumeration. Refreshed only when
    /// the display topology, the DPI or the config changes, and before every
    /// `Create` — enumerating per poll would be `EnumDisplayMonitors` plus
    /// `QueryDisplayConfig` on every pass of the proximity ladder, which is
    /// exactly the idle cost residency exists to avoid.
    displays: Displays,
    /// The messages winit doesn't surface, posted by the pill window's wndproc
    /// subclass. Owned here rather than by the window, so the pill can be
    /// created and destroyed under a receiver that outlives every one of them.
    hook_rx: crossbeam_channel::Receiver<HookEvent>,
    /// Whether anyone is looking at the screen, as the pill hook last said.
    attention: Attention,
}

fn body_style(cfg: &PillConfig) -> BodyStyle {
    match cfg.body_style {
        crate::config::PillBodyStyle::Islands => BodyStyle::Islands,
        crate::config::PillBodyStyle::Unified => BodyStyle::Unified,
    }
}

impl PillHost {
    /// The pill as `cfg` describes it, with no window yet: nothing can be
    /// placed before there is an event loop. See [`Self::start`].
    pub fn new(cfg: &PillConfig) -> Self {
        let (hook_tx, hook_rx) = crossbeam_channel::unbounded();
        let mut core = Pill::new();
        let mut adapter = PillAdapter::new(hook_tx);
        // The core starts with no history; the adapter draws from its answer,
        // so it starts from it too rather than waiting on a caller to say so.
        adapter.set_enabled(core.set_has_history(false));
        Self {
            core,
            adapter,
            resident: cfg.resident,
            body_style: body_style(cfg),
            fullscreen: fullscreen::Watcher::new(),
            foreground_hook: None,
            hovered: false,
            near: false,
            // One policy governs the resident and the session-only pill alike:
            // two would mean a mode-dependent surprise about where it turns up.
            home: Home::new(cfg.monitor, cfg.monitor_pinned_path.clone()),
            // Enumerated for real in `start`, on the same path a display
            // change takes.
            displays: Displays::default(),
            hook_rx,
            attention: Attention::default(),
        }
    }

    /// First point at which a window can be created, so this is where
    /// residency takes effect: the nub is on screen from launch, not from the
    /// first dictation.
    pub fn start(&mut self, el: &ActiveEventLoop) {
        // Before the presence, not after: `apply_presence` is what creates the
        // window, and a window has to be created *somewhere*.
        self.rederive_home();
        // Before the presence too: the first mode handed over may be the bar.
        self.apply_body_style(el);
        // This is also the first moment the foreground hook can be registered:
        // the docs require the registering thread to have a message loop.
        self.apply_residency(el);
    }

    /// Take a reloaded config's `[pill]` table.
    pub fn configure(&mut self, cfg: &PillConfig, el: &ActiveEventLoop) {
        self.resident = cfg.resident;
        self.body_style = body_style(cfg);
        // A new monitor policy takes effect on the next ordinary poll, latch
        // and all: settings closing is not one of the events that may move the
        // pill mid-sentence. In practice that is immediate, because the pill is
        // idle while the user is in the settings window — and with no window at
        // all the `Create` path derives instead.
        self.home
            .configure(cfg.monitor, cfg.monitor_pinned_path.clone());
        self.displays = monitor::enumerate();
        self.poll_home(Instant::now());
        // A new body style is a new `Expanded`, so this goes in ahead of the
        // presence that may hand one over. Changed while the bar is up, it is
        // a snap: the two bodies are not a transition, and a settings save is
        // not a gesture to animate.
        self.apply_body_style(el);
        // Toggled off mid-session residency changes nothing on screen until
        // the flash retires, because activity outranks presence — the pill is
        // never snatched away mid-dictation.
        self.apply_residency(el);
    }

    /// What the session is doing, for the Pill core to interpret.
    pub fn on_session(&mut self, activity: SessionActivity, el: &ActiveEventLoop) {
        let cmds = self.core.on_session(activity, Instant::now());
        self.run(cmds, el);
    }

    /// The live capture's ring buffer, which the pill animates its bars from
    /// through a read-only clone; the session keeps the handle it drains.
    pub fn set_ring(&mut self, ring: crate::audio::ring::Buffer) {
        self.adapter.set_ring(ring);
    }

    /// Whether there is a transcript to copy, which is what makes the bar's
    /// Copy button live.
    pub fn set_has_history(&mut self, has_history: bool) {
        let enabled = self.core.set_has_history(has_history);
        self.adapter.set_enabled(enabled);
    }

    /// Acknowledge a copy that landed — the label is what makes the Copy
    /// button visibly do anything, since a copy that worked looks exactly like
    /// a click that didn't.
    pub fn flash_copied(&mut self) {
        self.adapter.flash_copied(Instant::now());
    }

    /// The pill window's own events. While the bar is up `WS_EX_TRANSPARENT`
    /// is off and the pill is a real mouse target, so per-button hover is
    /// `CursorMoved` rather than another poll (#20). Answers the button a click
    /// pressed — the core decided which, including whether it was live at all.
    pub fn window_event(&mut self, id: WindowId, event: WindowEvent) -> Option<Action> {
        if self.adapter.window_id() != Some(id) {
            return None;
        }
        let now = Instant::now();
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let at = self
                    .adapter
                    .offset_in_window((position.x as f32, position.y as f32));
                let hovered = at.and_then(|(x, y)| self.core.button_at(x, y));
                self.adapter.set_cursor(at, hovered, now);
                None
            }
            // The collapse itself is the hover poll's call — this only puts the
            // indicator out, so a cursor leaving by the corner (which stays
            // click-through) doesn't leave a button lit.
            WindowEvent::CursorLeft { .. } => {
                self.adapter.set_cursor(None, None, now);
                None
            }
            WindowEvent::MouseInput {
                state: winit::event::ElementState::Pressed,
                button: winit::event::MouseButton::Left,
                ..
            } => self
                .adapter
                .cursor()
                .and_then(|(x, y)| self.core.action_at(x, y)),
            _ => None,
        }
    }

    /// Everything the pill does once a loop, then how long the loop may sleep.
    pub fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        // The messages winit doesn't surface, arriving from the pill window's
        // wndproc subclass. What they all mean here is the same thing: the
        // layered surface the system has been maintaining for us may not have
        // survived, so push it again.
        //
        // This is the *only* thing that re-pushes an idle nub. Notably absent:
        // WM_DWMCOMPOSITIONCHANGED, which fires often and means nothing for a
        // per-pixel-alpha layered window — following it would put the pill back
        // in a repaint loop by another name.
        //
        // Draining is not optional either way; an unread channel would grow for
        // the life of the process. The home monitor (#43) hangs further
        // behaviour off these, and the proximity ladder (#49) hangs the two
        // that mean "nobody is looking" — which is why they are the *ladder's*
        // signals rather than a hook of their own.
        //
        // These arrive on the UI thread, inside `DispatchMessage`, so the loop
        // is by definition awake: a window message is exactly what an
        // indefinite `MsgWaitForMultipleObjectsEx` wakes for. No waker needed.
        while let Ok(ev) = self.hook_rx.try_recv() {
            let repush = match ev {
                // The one event that overrides the home monitor's idle-only
                // derivation, latch and all: unplug, resolution change, lid
                // close and RDP reconnect all arrive here, and the alternative
                // is a pill positioned into a coordinate space that no longer
                // exists. Re-placing re-renders, so nothing more to re-push.
                HookEvent::DisplayChanged => {
                    tracing::info!("display topology changed");
                    self.rederive_home();
                    true
                }
                // The home monitor's scale is what the pill renders at, so a
                // DPI change re-places it: the work area moved with it, and the
                // surface is now the wrong resolution. A *refresh*, not a
                // re-derivation — the latch break belongs to WM_DISPLAYCHANGE
                // alone, and a scaling slider is not a reason to change which
                // monitor the pill lives on.
                HookEvent::DpiChanged { dpi } => {
                    tracing::info!(dpi, "pill monitor dpi changed");
                    self.refresh_home();
                    true
                }
                // Defensive: the compositor is torn down and rebuilt around a
                // lock, an RDP reconnect and a display wake, and a layered
                // surface does not reliably survive that. Coming back is cheap;
                // coming back to an invisible pill is not recoverable without
                // a dictation.
                //
                // Both of these are also the ladder's off switch, which is why
                // they are latched rather than merely acted on: the loop has to
                // keep answering "nobody is looking" for as long as that is
                // true, not only on the message that said so.
                HookEvent::DisplayPower { on } => {
                    tracing::info!(on, "session display power");
                    self.attention.display_on = on;
                    on
                }
                HookEvent::SessionLock { locked } => {
                    tracing::info!(locked, "session lock");
                    self.attention.locked = locked;
                    !locked
                }
                HookEvent::SessionReconnected => {
                    tracing::info!("session reattached to a terminal");
                    true
                }
            };
            if repush {
                self.adapter.repush();
            }
        }

        // Retire the pill once its terminal flash has run its course.
        let now = Instant::now();
        let cmds = self.core.tick(now);
        self.run(cmds, el);

        // Is a fullscreen app in the way? Before the hover poll, which skips
        // its cursor read entirely while the answer is yes.
        self.poll_fullscreen(el, now);

        // Is the cursor over the pill? Before the home poll, which latches
        // while the pill is expanded — so the answer this produces is the one
        // that latch reads.
        self.poll_hover(el);

        // Where the pill should be living, on whatever cadence the ladder last
        // chose. Latched unless the pill is idle, and free for the policies
        // with no per-poll signal to read.
        self.poll_home(now);

        // Has the label's flash run out? The only thing about the pill that
        // moves with nothing behind it, so it is asked rather than told — and
        // asked before the frame check, which is what draws the answer.
        self.adapter.tick_label(now);

        // Frames are pushed only when there is one to push. A settled nub wants
        // none at all — that is what makes residency free: one
        // `UpdateLayeredWindow` when it arrives, and then the system owns the
        // surface until something actually happens.
        let animating = self.adapter.wants_frame(now);
        if animating {
            self.adapter.redraw(now);
        }

        // And the one decision that arms a timer at all. Everything else here
        // is drained because something woke us; this is the only reason to ask
        // to be woken again.
        let rung = ladder::rung(ladder::Signals {
            awake: self.attention.looking(),
            // The flashes ride on the frame cadence rather than deadlines of
            // their own, because they *have* no frames: a Done is a still image
            // once the handoff has fallen, and so is a held "Copied", and the
            // loop still has to be awake for the tick that retires each on
            // time.
            animating: animating || self.core.lingering() || self.adapter.label_holding(now),
            reachable: self.adapter.is_active(),
            near: self.near,
            suppressed: self.backdrop() == Presence::Suppressed,
            // A window that failed to build: the loop has to come back for the
            // core to ask again, and nothing else here would bring it back.
            retrying: self.core.retrying(),
        });
        el.set_control_flow(match rung.period() {
            Some(period) => ControlFlow::WaitUntil(now + period),
            None => ControlFlow::Wait,
        });
    }

    /// Perform the Pill core's commands. Nothing here decides anything: the
    /// core says create/show/hide/destroy and which mode, the adapter obeys.
    ///
    /// `Create` is the one that can fail, so it is the one that reports back —
    /// exactly as `StartCapture` does in `Session`'s command loop. The core
    /// answers with the mode and the show it was holding, or with nothing.
    fn run(&mut self, cmds: Vec<core::Command>, el: &ActiveEventLoop) {
        let now = Instant::now();
        let mut queue: VecDeque<core::Command> = cmds.into_iter().collect();
        while let Some(cmd) = queue.pop_front() {
            match cmd {
                // Derived immediately before the window exists, so the pill
                // lands where the policy says even when nothing has been
                // polling — which is every session-only pill, since the poll
                // is skipped while there is no window to move.
                //
                // Off a fresh enumeration, not the cached desk: the display
                // snapshot is kept current by the pill window's own hook, and
                // between sessions there is no window and therefore no hook. A
                // monitor plugged in since the last dictation would otherwise
                // be invisible. A `Create` arrives once per session, beside
                // opening a microphone — this is not the expensive part.
                //
                // Since #54 a create that fails also arrives on the retry's
                // own cadence, and the enumeration comes with it deliberately:
                // "no monitor to put a pill on" is one of the reasons a create
                // fails, and a retry off the cached desk would be a retry that
                // cannot see the reason clear. Once a second at its fastest,
                // decaying to once every thirty.
                core::Command::Create => {
                    self.rederive_home();
                    // A window that does not exist yet has no hook, so the two
                    // latched facts about who is looking belong to a window
                    // that is gone — and their other edge was delivered to it.
                    // Reset before the create, so the hook's own opening
                    // statement about display power lands on a clean slate.
                    if !self.adapter.has_window() {
                        self.attention.at_a_new_window();
                    }
                    let created = self.adapter.create(el);
                    queue.extend(self.core.window_created(created, now));
                }
                core::Command::SetMode(mode) => self.adapter.set_mode(mode, now),
                core::Command::Show => self.adapter.show(now),
                core::Command::Hide => self.adapter.hide(now),
                core::Command::Destroy => self.adapter.destroy(now),
            }
        }
    }

    /// The pill's presence, from the three facts that decide it. **One
    /// function, one writer**: three drivers each pushing their own fact would
    /// be three chances to overwrite the other two — the hover poll runs every
    /// loop, and saying `Resident` there would take the pill straight back out
    /// over the fullscreen app the watcher just hid it from.
    ///
    /// The order is the priority. Residency off means the pill does not exist
    /// to suppress; suppression outranks hover, which is why the hover poll can
    /// skip its cursor read entirely while a game is up.
    fn presence(&self) -> Presence {
        match self.backdrop() {
            Presence::Resident { .. } => Presence::Resident {
                expanded: self.hovered,
            },
            other => other,
        }
    }

    /// The presence the residency toggle and the fullscreen watcher decide,
    /// before hover has its say — which is what the hover poll, the ladder and
    /// [`Self::presence`] all read, so the priority is written once.
    fn backdrop(&self) -> Presence {
        if !self.resident {
            Presence::Off
        } else if self.fullscreen.suppressed() {
            Presence::Suppressed
        } else {
            Presence::Resident { expanded: false }
        }
    }

    /// Hand the configured body style to the Pill core, which carries it
    /// inside `Expanded` — which is how the adapter, which draws it, hears.
    ///
    /// Called before residency at launch and on reload, so the first mode the
    /// core hands over is already wearing the right body.
    fn apply_body_style(&mut self, el: &ActiveEventLoop) {
        let style = self.body_style;
        let cmds = self.core.set_body_style(style);
        self.run(cmds, el);
    }

    /// Hand the current presence to the Pill core and perform whatever it
    /// decides that means. Note what this does *not* do: create or destroy a
    /// window. Presence is a fact about what the user asked for; whether a
    /// window exists is the core's conclusion from presence *and* activity, and
    /// mid-session those disagree — which is exactly the case that must not
    /// snatch the pill away.
    fn apply_presence(&mut self, el: &ActiveEventLoop) {
        let cmds = self.core.set_presence(self.presence());
        self.run(cmds, el);
    }

    /// Put the pill where residency now says it should be: match the watcher to
    /// the toggle, look once, and apply the presence that falls out.
    ///
    /// The order is the whole of it, which is why it is one function rather
    /// than three calls at each of the two sites that need them — launch and a
    /// config reload. Probing *before* the presence is what stops a Draft that
    /// starts (or has residency switched back on) while a game is up from
    /// putting a nub over it for a loop.
    fn apply_residency(&mut self, el: &ActiveEventLoop) {
        self.apply_watcher();
        self.poll_fullscreen(el, Instant::now());
        self.apply_presence(el);
    }

    /// Install or drop the foreground hook to match residency, and make the
    /// watcher look again either way.
    ///
    /// With residency off the watcher does **no work at all**: no hook, so no
    /// callbacks; and [`Self::poll_fullscreen`] returns before it can probe. So
    /// whatever it last decided is stale by the time residency comes back —
    /// hence the rearm on both edges.
    fn apply_watcher(&mut self) {
        if self.resident == self.foreground_hook.is_some() {
            return;
        }
        self.foreground_hook = self
            .resident
            .then(fullscreen::ForegroundHook::install)
            .flatten();
        self.fullscreen.rearm();
    }

    /// Is a fullscreen app on the pill's monitor? The watcher decides whether
    /// this loop is one that should look at all; all this does is hand it the
    /// home monitor and the means to take a probe.
    ///
    /// Skipped outright with residency off — see [`Self::apply_watcher`].
    /// Deliberately *not* skipped during a session: the pill is visible either
    /// way, because activity outranks presence, and the fullscreen state has to
    /// be current for the moment the flash retires.
    fn poll_fullscreen(&mut self, el: &ActiveEventLoop, now: Instant) {
        if !self.resident {
            return;
        }
        let home = self.home.current().map(|h| h.id);
        let changed = fullscreen::foreground_changed();
        if let Some(suppressed) = self.fullscreen.poll(now, changed, home, fullscreen::probe) {
            tracing::debug!(suppressed, "fullscreen app on the pill's monitor");
            self.apply_presence(el);
        }
    }

    /// Hand the home-monitor core this moment's signals and move the pill if it
    /// says the answer changed. The one path every derivation takes; what
    /// differs between them is only the trigger.
    fn derive_home(&mut self, trigger: monitor::Trigger, now: Instant) {
        let signals = monitor::sample(self.home.policy());
        if let Some(home) = self.home.update(trigger, &self.displays, signals, now) {
            tracing::debug!(monitor = home.id, dpi = home.dpi, "pill home monitor");
            self.adapter.set_home(home);
        }
    }

    /// Re-derive unconditionally, breaking the latch, off a freshly enumerated
    /// desk. Startup, `WM_DISPLAYCHANGE` and every `Create` come through here —
    /// one path, so a pill that comes back from an unplug cannot behave
    /// differently from one that just launched. A DPI change only refreshes
    /// ([`Self::refresh_home`]), and a policy change is an ordinary poll,
    /// latch and all ([`Self::configure`]).
    ///
    /// The enumeration is what makes this the expensive one, and why the
    /// per-loop poll doesn't do it.
    fn rederive_home(&mut self) {
        self.displays = monitor::enumerate();
        self.derive_home(monitor::Trigger::Rederive, Instant::now());
    }

    /// Re-read the home monitor's own metrics after a DPI change, leaving the
    /// policy — and therefore which monitor the pill is on — alone.
    fn refresh_home(&mut self) {
        self.displays = monitor::enumerate();
        if let Some(home) = self.home.refresh(&self.displays) {
            tracing::debug!(
                monitor = home.id,
                dpi = home.dpi,
                "pill home monitor rescaled"
            );
            self.adapter.set_home(home);
        }
    }

    /// Expand the pill when the cursor arrives over it, and collapse it when it
    /// leaves.
    ///
    /// **Polling, not a mouse target.** The pill is click-through whenever it
    /// is not showing buttons, so it receives no mouse messages to enter *by* —
    /// one `GetCursorPos` against the window's own rect is the whole mechanism.
    /// It keeps polling once expanded: winit's `CursorLeft` is what puts the
    /// indicator out, but the cursor can leave without one (a teleport, another
    /// window taking the pointer), and a pill left expanded under no cursor
    /// would be a pill that swallows clicks forever.
    ///
    /// Skipped with no window, which is what keeps residency-off free of idle
    /// work. Hover cannot expand a recording pill — the Pill core enforces
    /// that, so this hands over the cursor's answer unconditionally and lets it
    /// decide.
    ///
    /// The stay-open region follows the **bar**, not everything clickable. That
    /// distinction is what makes a click-started session forward-only: while
    /// one runs the reach is the nub's, and cancel's hit slab stops short of
    /// that reach (`buttons::CHECK_SLAB_INNER`), so this has already answered
    /// `false` by the time cancel is pressed. The pill therefore returns to the nub rather than
    /// springing back open into the bar it came from — and it does so because
    /// the cursor is genuinely nowhere near the nub, not because anything
    /// forced the flag.
    fn poll_hover(&mut self, el: &ActiveEventLoop) {
        // Expansion only rides along on presence — it is meaningless when the
        // pill is off or suppressed, and there is nothing on screen to be over
        // in either case. So the cursor is not even read: this is the one loop
        // whose cost residency-off and a fullscreen game both have to escape.
        if !self.adapter.has_window() || !matches!(self.backdrop(), Presence::Resident { .. }) {
            self.hovered = false;
            // Nothing to be near either. Left true, the ladder would keep the
            // loop at 50 ms over a fullscreen game for as long as the cursor
            // happened to have stopped near where the pill used to be.
            self.near = false;
            return;
        }
        let Some(cursor) = monitor::cursor_pos() else {
            return;
        };
        // Off the same cursor read, because it is the same question asked at
        // two distances: is the cursor *on* the pill, and is it close enough
        // that it might be next poll.
        self.near = self.adapter.cursor_near(cursor);
        self.hovered = self.adapter.cursor_over(cursor, self.core.showing_bar());
        self.apply_presence(el);
    }

    /// The ordinary per-loop sample. The core decides whether the latch applies
    /// and whether the cursor has dwelt long enough; all this does is hand it
    /// what only the adapter can know.
    ///
    /// Skipped entirely with no window on screen. With residency off and no
    /// session running there is nothing to move, and residency off means *no
    /// idle work at all* — which since #49 is literal: with nothing on screen
    /// the ladder arms no timer, so this is not reached at all. The pill that
    /// a session then creates is still placed by the policy: [`Self::run`]
    /// derives ahead of every `Create`.
    fn poll_home(&mut self, now: Instant) {
        if !self.adapter.has_window() {
            return;
        }
        let trigger = monitor::Trigger::Poll {
            idle: self.adapter.is_idle(now),
        };
        self.derive_home(trigger, now);
    }
}

/// Whether anyone is looking at the screen: the two facts that take the
/// proximity ladder to `Wait` however busy the pill is.
///
/// Both arrive only as **hook events**, and the hook lives and dies with the
/// pill window — so these are latched, and a window built without them would
/// inherit whatever the last one heard. That is what [`Self::at_a_new_window`]
/// is for: display power re-announces itself the moment the hook registers, and
/// a session can only start in front of someone, so the honest assumption at a
/// new window is that somebody is there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Attention {
    display_on: bool,
    locked: bool,
}

impl Default for Attention {
    /// Someone is looking, until Windows says otherwise: a display going off
    /// and a session locking are both *changes* it reports, and nothing
    /// announces the ordinary case at launch.
    fn default() -> Self {
        Self {
            display_on: true,
            locked: false,
        }
    }
}

impl Attention {
    fn looking(self) -> bool {
        self.display_on && !self.locked
    }

    /// Forget what the last window's hook heard.
    ///
    /// Without this a lock (or a display-off) that outlives its window latches
    /// forever: the unlock is delivered to an HWND that no longer exists, and
    /// the ladder waits for a message nobody will ever send. `display_on` is
    /// then corrected within a message or two — registering for a power setting
    /// delivers its current value straight away — and the lock is not, which is
    /// why the reset is to *looking* rather than to a guess.
    fn at_a_new_window(&mut self) {
        *self = Self::default();
    }
}
