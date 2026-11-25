// Draft — Windows push-to-talk speech-to-text.
//
// The dictation lifecycle lives in `session` as a pure command-returning core,
// and the pill's own life in `pill::core` as a second one beside it. This file
// is the adapter: it translates winit/hotkey/tray events into `Session` inputs,
// executes the `Command`s that core returns (open the mic, spawn a worker, and
// report what the session is doing to the pill), and feeds worker outcomes back
// by id. The pill's side of the loop — its core, its window, and the drivers of
// its presence — is `pill::host`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activation;
mod alloc_count;
mod answer_run;
mod autostart;
mod deliver;
mod dictation_run;
mod hotkey;
mod llm;
mod mark;
mod paste;
mod pill;
mod session;
mod settings_ui;
mod single_instance;
mod tray;
mod wake;

// The shared core lives in the library so `draft-cli` can reach it too. Bound
// into the crate root under their old names, so `crate::config` and friends
// still resolve from every adapter module — the extraction moved the code,
// not the vocabulary.
use draft::{audio, config, history, logging, postprocess, secrets, transcribe};

/// Test builds count their allocations, so the pill's frame path can be held to
/// allocating nothing (#106). Release and debug builds of the app are untouched.
#[cfg(test)]
#[global_allocator]
static ALLOC: alloc_count::Counting = alloc_count::Counting;

use anyhow::Result;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::pill::host::PillHost;
use crate::session::{Command, Session, SessionKind};
use crate::transcribe::Transcriber;
use crate::wake::{Wake, Waker};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

/// Release the on-device model from RAM after this much dictation inactivity.
const MODEL_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// How often the reaper thread asks whether the model has gone idle.
///
/// A minute rather than a loop iteration: this used to ride the 20 Hz idle
/// tick, and that tick is gone (#49). Asking 1200x less often costs at most a
/// minute of resident model past the timeout, which nobody can perceive.
const MODEL_REAP_INTERVAL: Duration = Duration::from_secs(60);

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--settings-preview") {
        // A developer's tool: every settings pane, saved as a PNG.
        let _log_guard = logging::init()?;
        let dir = args
            .get(i + 1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "target/settings-preview".into());
        return settings_ui::preview::run(dir);
    }
    if args.iter().any(|a| a == "--settings") {
        // Settings subprocess: own event loop, no single-instance gate,
        // no tray, no hotkey. Runs eframe and writes config when saved.
        let _log_guard = logging::init()?;
        return settings_ui::run();
    }

    let _log_guard = logging::init()?;

    let guard = match single_instance::acquire()? {
        Some(g) => g,
        None => {
            tracing::info!("another instance is already running; exiting");
            return Ok(());
        }
    };

    let (cfg, first_run) = config::Config::load_with_first_run()?;
    tracing::info!(?cfg, first_run, "config loaded");

    // The event loop is built before anything that talks to it, because every
    // one of those producers needs a [`Waker`] off its proxy. The loop rests at
    // `ControlFlow::Wait` with no timer armed (#49), so a channel send that
    // nobody posts a message for would sit unread until the next thing the user
    // happened to do.
    let event_loop = EventLoop::<Wake>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let waker = Waker::new(event_loop.create_proxy());

    let hotkey_rx = hotkey::listen(&waker);
    let hotkey_handle = hotkey::register(&hotkey::Bindings::of(&cfg))?;
    let bound = hotkey_handle.bindings();
    tracing::info!(
        hotkey = %bound.dictate,
        command = ?bound.command,
        repaste = ?bound.repaste,
        "hotkeys registered"
    );

    let tray = tray::build(&tray::Status::of(
        Some(&bound.dictate),
        &cfg,
        !history::is_empty(),
    ))?;
    let menu_rx = tray::menu_event_receiver(waker.clone());
    let desk_rx = tray::desk_changes();

    let model_tx = spawn_model_reaper();

    let (outcome_tx, outcome_rx) = crossbeam_channel::unbounded();
    let (settings_tx, settings_rx) = crossbeam_channel::unbounded();

    let mut app = App {
        tray,
        menu_rx,
        desk_rx,
        hotkey_handle: Some(hotkey_handle),
        hotkey_rx,
        session: Session::new(activation::Mode::of(&cfg)),
        pre_roll: None,
        pill: PillHost::new(&cfg.pill),
        model_tx,
        cfg,
        settings_running: false,
        settings_tx,
        settings_rx,
        outcome_tx,
        outcome_rx,
        waker,
    };
    app.install_transcriber();
    app.open_pre_roll();
    if first_run {
        tracing::info!("first run detected; opening settings");
        app.open_settings();
    }
    event_loop.run_app(&mut app)?;

    drop(guard);
    Ok(())
}

struct App {
    tray: tray::Tray,
    menu_rx: crossbeam_channel::Receiver<tray_icon::menu::MenuEvent>,
    /// A message per theme, scale or display change. See [`tray::desk_changes`].
    desk_rx: crossbeam_channel::Receiver<()>,
    /// `None` while no hotkey is registered: transiently during
    /// re-registration, and after a re-register and its restore both failed,
    /// until the next settings change tries again. See [`App::rebind`].
    hotkey_handle: Option<hotkey::HotkeyHandle>,
    hotkey_rx: crossbeam_channel::Receiver<hotkey::HotkeyEvent>,
    /// The pure dictation lifecycle. Owns both activation FSMs (dictate and
    /// push-to-command), the capture handle, session id, and session kind;
    /// hands back `Command`s to perform.
    session: Session<audio::capture::Capture, Arc<dyn Transcriber>>,
    /// The stream kept open while idle when **Pre-roll** is on; `None` when it
    /// is off or could not be opened, and each Session opens its own on press.
    pre_roll: Option<audio::capture::Capture>,
    /// Everything about the pill but the session that drives it.
    pill: PillHost,
    /// Hands the reaper thread the transcriber to watch. See
    /// [`spawn_model_reaper`] and [`App::install_transcriber`].
    model_tx: crossbeam_channel::Sender<Option<Arc<dyn Transcriber>>>,
    cfg: config::Config,
    /// Whether a settings subprocess is up. Set when one is spawned and cleared
    /// when its waiter thread reports it gone — there is no `try_wait` poll
    /// left to ask.
    settings_running: bool,
    /// Cloned into each settings waiter thread, which sends once the child has
    /// exited.
    settings_tx: crossbeam_channel::Sender<()>,
    settings_rx: crossbeam_channel::Receiver<()>,
    /// Workers report their outcome here; drained on the UI thread when one of
    /// them wakes the loop.
    outcome_tx: crossbeam_channel::Sender<(u64, session::Outcome)>,
    outcome_rx: crossbeam_channel::Receiver<(u64, session::Outcome)>,
    /// Handed to every producer that reports over a channel, so the loop can
    /// rest with no timer armed and still hear them.
    waker: Waker,
}

impl App {
    /// Execute the `Command`s the session core returned. `StartCapture` is the
    /// one effect that reports a result straight back into the core, whose
    /// follow-up commands (a Recording report, or nothing on failure) are
    /// executed in turn.
    fn run_commands(&mut self, cmds: Vec<Command<Arc<dyn Transcriber>>>, el: &ActiveEventLoop) {
        let mut queue: VecDeque<_> = cmds.into_iter().collect();
        while let Some(cmd) = queue.pop_front() {
            match cmd {
                Command::StartCapture => {
                    let started = match self.pre_roll_session() {
                        Some(cap) => Ok(cap),
                        None => {
                            audio::capture::Capture::start(self.cfg.input_device.as_deref(), false)
                        }
                    };
                    let more = match started {
                        Ok(cap) => {
                            tracing::info!("session: START");
                            // The pill animates live bars from a read-only clone
                            // of the ring buffer; the core keeps the handle it
                            // drains at stop.
                            self.pill.set_ring(cap.buffer.clone());
                            self.session.capture_started(Some(cap))
                        }
                        Err(e) => {
                            tracing::error!(error = %e, "failed to start capture");
                            self.session.capture_started(None)
                        }
                    };
                    queue.extend(more);
                }
                Command::ReportActivity(activity) => self.pill.on_session(activity, el),
                Command::SpawnTranscription {
                    samples,
                    session_id,
                    session_kind,
                    transcriber,
                } => self.spawn_worker(samples, session_id, session_kind, transcriber),
            }
        }
    }

    /// Build the transcriber the config asks for and hand it to everything
    /// that depends on it: the session, which only commits to Processing when
    /// a worker will be able to resolve it, and the reaper, which would
    /// otherwise keep watching — and never release — the one it replaces.
    fn install_transcriber(&mut self) {
        let transcriber: Option<Arc<dyn Transcriber>> = transcribe::build(&self.cfg)
            .inspect_err(|e| tracing::warn!(error = %e, "no transcriber available"))
            .ok();
        self.session.set_transcriber(transcriber.clone());
        if self.model_tx.send(transcriber).is_err() {
            tracing::warn!("model reaper is gone; the local model will not be released when idle");
        }
    }

    /// (Re)open the **Pre-roll** stream the config asks for, or close it. A
    /// Session recording from the old stream keeps it until it stops.
    fn open_pre_roll(&mut self) {
        self.pre_roll = None;
        if !self.cfg.pre_roll {
            return;
        }
        self.pre_roll = audio::capture::Capture::start(self.cfg.input_device.as_deref(), true)
            .inspect_err(
                |e| tracing::warn!(error = %e, "pre-roll unavailable; the mic opens on press"),
            )
            .ok();
    }

    /// A Session's handle on the pre-roll stream, reopening it once if it has
    /// failed or never opened. `None` means open a stream on press, as with
    /// pre-roll off.
    fn pre_roll_session(&mut self) -> Option<audio::capture::Capture> {
        if !self.cfg.pre_roll {
            return None;
        }
        if let Some(cap) = self.pre_roll.as_ref().and_then(|c| c.session()) {
            return Some(cap);
        }
        tracing::warn!("pre-roll stream is down; reopening it");
        self.open_pre_roll();
        self.pre_roll.as_ref().and_then(|c| c.session())
    }

    /// Off-thread pipeline for a committed capture: transcribe, then hand the
    /// transcript to the run its session kind names — the dictation run for
    /// `Dictate`, the answer run for `Command` — reporting one
    /// [`session::Outcome`] back by id.
    fn spawn_worker(
        &self,
        samples: Vec<f32>,
        session_id: u64,
        kind: SessionKind,
        transcriber: Arc<dyn Transcriber>,
    ) {
        let outcome_tx = self.outcome_tx.clone();
        let waker = self.waker.clone();
        let append_space = self.cfg.append_trailing_space;
        let desk = deliver::SystemDesk {
            mode: self.cfg.paste_mode,
            restore_clipboard: self.cfg.restore_clipboard,
        };
        // Everything a run needs is read here, on the UI thread: the config
        // belongs to it, and the keyring is process-global state no worker
        // need touch.
        enum Then {
            Paste(postprocess::Pipeline),
            Ask {
                backend: Option<config::ChatBackend>,
                model: Option<String>,
                keys: llm::ChatKeys,
            },
        }
        let then = match kind {
            SessionKind::Dictate => Then::Paste(postprocess::Pipeline::for_session(&self.cfg)),
            SessionKind::Command => Then::Ask {
                backend: self.cfg.chat_backend,
                model: self.cfg.chat_model.clone(),
                keys: llm::ChatKeys::load(),
            },
        };
        // The receiver outlives every worker (it's owned by App), so a failed
        // send only means the app is shutting down — nothing to recover.
        let report = move |o: session::Outcome| {
            let _ = outcome_tx.send((session_id, o));
            // The pill is sitting in Processing with a breath running, so the
            // loop is animating and would notice this within a frame. Woken
            // anyway: the *last* worker to report is what lets the pill settle,
            // and a `Failed` that arrives before any pill exists has nothing
            // animating to carry it at all.
            waker.wake();
        };
        std::thread::spawn(move || {
            deliver::report_once(report, |on_sent| {
                #[cfg(debug_assertions)]
                dump_wav(&samples);
                let started = Instant::now();
                // Attribution rides with the result so history credits
                // whichever provider actually served this call (the fallback
                // wrapper can route to local Parakeet mid-call).
                let (text, provider) = match transcriber.transcribe_attributed(&samples) {
                    Ok(t) => t,
                    Err(e) => {
                        tracing::error!(error = %e, "transcription failed");
                        return session::Outcome::Failed;
                    }
                };
                let elapsed_ms = started.elapsed().as_millis();
                let transcript = text.trim();
                if transcript.is_empty() {
                    tracing::info!(elapsed_ms, "transcription empty; nothing to paste");
                    return session::Outcome::Empty;
                }
                let provider = provider.id();
                tracing::info!(elapsed_ms, provider, "transcription complete");
                let delivery = deliver::Delivery {
                    desk,
                    record: history::append,
                    append_space,
                    on_sent,
                };
                let outcome = match &then {
                    // Replacements and voice commands are for spoken prose.
                    Then::Paste(pipeline) => {
                        dictation_run::run(transcript, provider, pipeline, delivery)
                    }
                    // An instruction skips them: the answer run asks the Chat
                    // backend and delivers its answer instead.
                    Then::Ask {
                        backend,
                        model,
                        keys,
                    } => answer_run::run(
                        &answer_run::Ask {
                            backend: *backend,
                            model: model.as_deref(),
                            keys,
                            instruction: transcript,
                        },
                        &llm::HttpTransport,
                        delivery,
                    ),
                };
                tracing::info!(
                    elapsed_ms = started.elapsed().as_millis(),
                    ?kind,
                    ?outcome,
                    "run finished"
                );
                outcome
            })
        });
    }

    /// Push the current state to both surfaces that report it: the tray's
    /// tooltip and menu, and the pill's Copy button.
    ///
    /// The two share a fact — whether there is a transcript to recover — so
    /// they are refreshed together and off one read of it. "Copy last
    /// transcription" and the bar's Copy button are the same recovery path;
    /// one of them live while the other is not would be a lie about the same
    /// history.
    fn refresh_status(&mut self) {
        let has_history = !history::is_empty();
        let hotkey = self
            .hotkey_handle
            .as_ref()
            .map(|h| h.bindings().dictate.as_str());
        self.tray
            .apply(&tray::Status::of(hotkey, &self.cfg, has_history));
        self.pill.set_has_history(has_history);
    }

    /// Perform a button press. The core decided *which* button — including
    /// whether it was live at all, and which of the two button sets is up —
    /// so there is nothing to check here.
    fn run_button(&mut self, action: pill::core::Action, el: &ActiveEventLoop) {
        match action {
            // The label is what makes this button visibly do anything. Draft
            // pastes via clipboard + Ctrl+V, so the transcript being copied is
            // usually already on the clipboard: without the acknowledgement, a
            // copy that worked perfectly looks exactly like a click that
            // didn't land. Only a copy that *did* land says so.
            pill::core::Action::Copy => {
                if self.copy_last_transcription() {
                    self.pill.flash_copied();
                }
            }
            // The settings window takes focus; the pill still does not. It is a
            // subprocess, so nothing about this window changes.
            pill::core::Action::Settings => self.open_settings(),
            // Through the same `Session` core a chord press goes through, so
            // there is one dictation lifecycle rather than two.
            pill::core::Action::Dictate => {
                let cmds = self.session.start_from_click();
                self.run_commands(cmds, el);
            }
            pill::core::Action::Confirm => {
                let cmds = self.session.confirm(Instant::now());
                self.run_commands(cmds, el);
            }
            // The pill lands on the nub rather than the bar it came from
            // without anything here arranging it: see `PillHost::poll_hover`.
            pill::core::Action::Cancel => {
                let cmds = self.session.cancel();
                self.run_commands(cmds, el);
            }
        }
    }

    /// Put the most recent transcript back on the clipboard, so a paste that
    /// landed nowhere can be recovered with a manual Ctrl+V. No-op (logged) if
    /// the history is empty or the clipboard can't be opened.
    ///
    /// Answers whether the text actually reached the clipboard, which is what
    /// the pill's label acknowledges — the tray item has a menu closing under
    /// it and says nothing either way.
    fn copy_last_transcription(&mut self) -> bool {
        match history::last() {
            Some(entry) => match paste::set_clipboard(&entry.text) {
                Ok(()) => {
                    tracing::info!("last transcript copied to clipboard");
                    true
                }
                Err(e) => {
                    tracing::error!(error = %e, "failed to copy last transcript");
                    false
                }
            },
            None => {
                tracing::info!("copy last transcript: history is empty");
                false
            }
        }
    }

    /// Repaste: paste the newest history entry at the cursor again. Not a
    /// Session and not a Delivery — nothing is recorded, since a second copy
    /// of the entry recovers nothing. Allowed mid-Session: the paste lock
    /// queues it behind any other paste. Off the loop, because a paste blocks
    /// for up to a second and a half.
    fn repaste(&self) {
        let desk = deliver::SystemDesk {
            mode: self.cfg.paste_mode,
            restore_clipboard: self.cfg.restore_clipboard,
        };
        let append_space = self.cfg.append_trailing_space;
        std::thread::spawn(move || repaste_last(desk, append_space));
    }
}

/// The body of a Repaste: history is read here, off the loop, as the file
/// read it is.
fn repaste_last(mut desk: impl deliver::Desk, append_space: bool) {
    let Some(entry) = history::last() else {
        tracing::info!("repaste: history is empty");
        return;
    };
    let mut text = entry.text;
    if append_space {
        text.push(' ');
    }
    match desk.paste(&text, || {}) {
        Ok(()) => tracing::info!("repaste: last history entry pasted"),
        Err(e) => tracing::error!(error = %e, "repaste failed"),
    }
}

/// Start the thread that frees the on-device model once dictation has been idle
/// long enough, and return the channel that keeps it pointed at the current
/// transcriber.
///
/// A thread rather than a check on the event loop, since #49: the loop rests
/// with no timer armed, and a five-minute deadline is not a reason to arm one
/// 20 times a second. It is also not a reason to arm one *at all* on the loop,
/// which is what the proximity ladder is for — so the deadline lives where it
/// can be waited on directly.
///
/// The channel does double duty: it delivers each newly installed transcriber,
/// and the timeout on waiting for one is the reaping cadence. So a
/// reload is heard immediately and the reap costs one wakeup a minute on an
/// ordinary parked thread, not on the loop's high-resolution timer.
fn spawn_model_reaper() -> crossbeam_channel::Sender<Option<Arc<dyn Transcriber>>> {
    let (tx, rx) = crossbeam_channel::unbounded::<Option<Arc<dyn Transcriber>>>();
    std::thread::spawn(move || {
        let mut current = None;
        loop {
            match rx.recv_timeout(MODEL_REAP_INTERVAL) {
                Ok(next) => current = next,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    if let Some(t) = current.as_ref() {
                        t.unload_if_idle(MODEL_IDLE_TIMEOUT);
                    }
                }
                // The app is gone; so is the model.
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
            }
        }
    });
    tx
}

/// A debug build's last capture, on disk as `%TEMP%\\draft-last.wav`. Release
/// builds leave the user's speech nowhere but the provider it was sent to.
#[cfg(debug_assertions)]
fn dump_wav(samples: &[f32]) {
    let path = std::env::temp_dir().join("draft-last.wav");
    let written = audio::wav::encode(samples).and_then(|bytes| Ok(std::fs::write(&path, bytes)?));
    match written {
        Ok(()) => tracing::info!(
            samples = samples.len(),
            path = %path.display(),
            "session: STOP (wav written)"
        ),
        Err(e) => tracing::error!(error = %e, "failed to write wav dump"),
    }
}

impl ApplicationHandler<Wake> for App {
    /// A producer said there is something to drain. Deliberately empty: winit
    /// runs `about_to_wait` before going back to sleep, and that is where every
    /// channel is read. The wake's whole job was getting us here.
    fn user_event(&mut self, _el: &ActiveEventLoop, _wake: Wake) {}

    /// First point at which a window can be created, so this is where residency
    /// takes effect: the nub is on screen from launch, not from the first
    /// dictation.
    fn resumed(&mut self, el: &ActiveEventLoop) {
        self.pill.start(el);
        // Whether there is anything to copy is read here rather than at build
        // time: the tray was built before the event loop, and the bar's Copy
        // button needs the same answer.
        self.refresh_status();
    }

    /// Deliberately empty of *painting*. The pill drives its own frames from
    /// `about_to_wait`, and *only* when it has one to draw — a
    /// `RedrawRequested → redraw()` path would put the resident nub in a
    /// `WM_PAINT` loop, re-pushing an unchanged surface forever. A layered
    /// window's pixels are maintained by the system; there is nothing to repaint.
    ///
    /// What does arrive here is the mouse: while the bar is up,
    /// `WS_EX_TRANSPARENT` is off and the pill is a real mouse target, so
    /// per-button hover is `CursorMoved` rather than another poll (#20).
    /// Everything else winit offers is ignored.
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(action) = self.pill.window_event(id, event) {
            self.run_button(action, el);
        }
    }

    /// Drain everything, then decide how long to sleep.
    ///
    /// winit runs this before every wait, so it is where every channel is
    /// read — and since #49 the loop only gets here because something *put*
    /// something in one of them (or the ladder's timer expired). Nothing below
    /// is a poll of a usually-empty channel 20 times a second any more; the
    /// `try_recv`s are draining what the wake was about.
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        // The settings subprocess exiting, reported by its waiter thread.
        while self.settings_rx.try_recv().is_ok() {
            tracing::info!("settings subprocess exited; reloading config");
            self.settings_running = false;
            self.reload_config(el);
        }

        // The desk changed: the tray icon may want another ink or size. One
        // re-probe however many broadcasts queued — a theme switch is several.
        if self.desk_rx.try_iter().count() > 0 {
            self.tray.refresh_icon();
        }

        while let Ok(ev) = self.menu_rx.try_recv() {
            match self.tray.action(&ev) {
                Some(tray::Action::Quit) => {
                    tracing::info!("quit requested from tray");
                    el.exit();
                }
                Some(tray::Action::Settings) => self.open_settings(),
                // No flash: the pill is a nub (or not there at all) with a menu
                // closing over it, and an acknowledgement for a press that
                // happened somewhere else is a status report — which the label
                // is deliberately not.
                Some(tray::Action::CopyLast) => {
                    self.copy_last_transcription();
                }
                None => {}
            }
        }

        while let Ok(ev) = self.hotkey_rx.try_recv() {
            match ev {
                hotkey::HotkeyEvent::Chord { kind, input } => {
                    let cmds = self.session.on_chord(kind, input);
                    self.run_commands(cmds, el);
                }
                hotkey::HotkeyEvent::Repaste => self.repaste(),
            }
        }

        // Workers report their outcome here; the session core ignores stale ids
        // and reports its last activity, which the Pill core turns into a
        // terminal flash (or into nothing, when there was nothing to say).
        while let Ok((id, outcome)) = self.outcome_rx.try_recv() {
            let cmds = self.session.on_outcome(id, outcome);
            self.run_commands(cmds, el);
            // A finished dictation may have been the first transcript ever
            // recorded, which is what enables "Copy last transcription".
            self.refresh_status();
        }

        self.pill.about_to_wait(el);
    }
}

impl App {
    /// Open the settings window, and arrange to hear about it closing.
    ///
    /// The child is *waited on*, by a thread of its own, rather than
    /// `try_wait`-ed once a loop: the loop no longer runs on a timer, so a poll
    /// would be a reason to arm one — for the one thing in the app that already
    /// has a blocking API. The thread costs nothing while the window is open
    /// and exits with it.
    fn open_settings(&mut self) {
        if self.settings_running {
            tracing::info!("settings window already open");
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                tracing::error!(error = %e, "current_exe failed");
                return;
            }
        };
        match std::process::Command::new(&exe).arg("--settings").spawn() {
            Ok(mut child) => {
                tracing::info!(pid = child.id(), "settings subprocess spawned");
                self.settings_running = true;
                let tx = self.settings_tx.clone();
                let waker = self.waker.clone();
                std::thread::spawn(move || {
                    if let Err(e) = child.wait() {
                        tracing::error!(error = %e, "settings child wait failed");
                    }
                    // Sent either way: a wait that failed still leaves the app
                    // owing a config reload and a settings window it must be
                    // willing to open again.
                    let _ = tx.send(());
                    waker.wake();
                });
            }
            Err(e) => tracing::error!(error = %e, "failed to spawn settings subprocess"),
        }
    }

    fn reload_config(&mut self, el: &ActiveEventLoop) {
        let new_cfg = match config::Config::load() {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(error = %e, "config reload failed");
                // The settings session may still have cleared the history even
                // though its config didn't load — don't leave the menu stale.
                self.refresh_status();
                return;
            }
        };

        self.rebind(hotkey::Bindings::of(&new_cfg));
        self.session
            .reset_activation(activation::Mode::of(&new_cfg));
        let reopen = (new_cfg.pre_roll, &new_cfg.input_device)
            != (self.cfg.pre_roll, &self.cfg.input_device);
        self.cfg = new_cfg;
        self.install_transcriber();
        if reopen {
            self.open_pre_roll();
        }
        self.pill.configure(&self.cfg.pill, el);
        // The tooltip names the hotkey and provider, and settings can clear
        // the history — so the tray follows a settings change without a restart.
        self.refresh_status();
    }
}

impl App {
    /// Register `bindings` in place of what is live, unless that is exactly
    /// what is live already — so a chord that could not be registered last
    /// time, or bindings lost to a failed restore, are tried again. On failure
    /// the previous bindings are restored.
    fn rebind(&mut self, bindings: hotkey::Bindings) {
        let live = self.hotkey_handle.as_ref().map(|h| h.bindings().clone());
        if live.as_ref() == Some(&bindings) {
            return;
        }
        // Release the old bindings first — when only the command chord
        // changed, re-registering the unchanged main hotkey would otherwise
        // collide with our own still-live registration.
        self.hotkey_handle = None;
        match hotkey::register(&bindings) {
            Ok(handle) => {
                let bound = handle.bindings();
                tracing::info!(
                    hotkey = %bound.dictate,
                    command = ?bound.command,
                    repaste = ?bound.repaste,
                    "hotkeys re-registered"
                );
                self.hotkey_handle = Some(handle);
            }
            Err(e) => {
                tracing::error!(error = %e, "hotkey re-register failed; restoring previous binding");
                let Some(live) = live else { return };
                match hotkey::register(&live) {
                    Ok(handle) => self.hotkey_handle = Some(handle),
                    Err(e) => tracing::error!(
                        error = %e,
                        "restore failed; hotkeys inactive until the next settings change"
                    ),
                }
            }
        }
    }
}
