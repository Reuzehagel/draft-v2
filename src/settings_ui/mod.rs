// The Settings window, drawn with GPUI. Runs as a subprocess
// (`draft.exe --settings`, ADR 0002) so it lives in its own event loop and
// can't deadlock the main pill / hotkey loop. On Save: writes config.toml,
// writes the API keys edited in this window to the OS keyring, toggles
// autostart in the registry. The main process reloads config and
// re-registers the hotkeys after each Save (`saved_signal`) and again once
// the window exits.
//
// The module splits along what-changes-together lines:
// - `state`      — what the window edits, the dirty check and Save; no GPUI.
// - `format`     — worked-out text: relative times, download progress.
// - `download`   — the model download's shared state and worker.
// - `hotkey_capture` — a pressed chord, as the spec `config.toml` stores.
// - `theme`      — every colour and size, light and dark.
// - `icons`      — the glyphs, as SVG compiled in.
// - `text_input` — the one-line text field GPUI doesn't ship.
// - `controls`   — switches, segments, menus, buttons, cards and rows.
// - `panes`      — one function per pane, built from `controls`.
// - `preview`    — `--settings-preview`: every pane, saved as a PNG.
// - here         — the window: its state, its keys, dialogs, and the close.
//
// What GPUI does on Windows (keystrokes, IME, focus) is read from its source,
// `~/.cargo/registry/src/*/gpui_platform_windows-0.3.0/src/`, never guessed
// from its names: Ctrl+Shift+\ arrives as "|" with Shift cleared.

mod controls;
mod download;
mod format;
mod hotkey_capture;
mod icons;
mod panes;
pub mod preview;
mod state;
mod text_input;
mod theme;

use crate::audio::capture::PreRoll;
use crate::config::Config;
use crate::secrets::KeySlot;
use crate::transcribe::parakeet_download;
use download::DownloadState;
use gpui::{
    actions, div, prelude::*, px, size, App, Bounds, Context, Entity, FocusHandle, Focusable,
    KeyBinding, KeystrokeEvent, Pixels, ScrollHandle, SharedString, Subscription, Task,
    TitlebarOptions, Window, WindowAppearance, WindowBounds, WindowHandle, WindowOptions,
};
use hotkey_capture::Capture;
use state::{Form, SystemStore};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use text_input::{InputEvent, TextInput};
use theme::*;

actions!(
    settings,
    [
        Save,
        /// Esc: the topmost thing goes — a menu, else a dialog, else the
        /// window.
        Dismiss,
        FocusNext,
        FocusPrev,
        /// Space or Enter on a focused control.
        Activate,
        PopupUp,
        PopupDown,
    ]
);

pub fn run() -> anyhow::Result<()> {
    // An unreadable config refuses to open rather than offering defaults to
    // Save — see ADR 0002 (#93).
    let cfg = match Config::load() {
        Ok(cfg) => cfg,
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "config unreadable; settings not opened");
            refuse_to_open(&e);
            return Ok(());
        }
    };
    let opened = Opened::now(cfg);
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            let window = open_window(cx, opened);
            cx.spawn(async move |cx| {
                if let Err(e) = window.await {
                    tracing::error!(error = %format!("{e:#}"), "settings window failed to open");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    Ok(())
}

/// The window's title, and the caption of the box that says why it didn't
/// open.
const WINDOW_TITLE: &str = "Draft — Settings";

/// What the window opens over, read from the machine before it opens.
struct Opened {
    form: Form,
    history: Vec<crate::history::Entry>,
    input_devices: Vec<String>,
    displays: Vec<(String, String)>,
    model_present: bool,
}

impl Opened {
    fn now(cfg: Config) -> Self {
        Opened {
            form: Form::load(cfg),
            history: crate::history::load(),
            input_devices: crate::audio::capture::input_device_names(),
            displays: pinnable_displays(),
            model_present: parakeet_download::is_present(),
        }
    }
}

/// Opens the window `run` and `preview::run` both show — one size, one
/// title, so a preview shows what the user sees — and quits the app when it
/// closes.
fn open_window(cx: &mut App, opened: Opened) -> Task<anyhow::Result<WindowHandle<Settings>>> {
    cx.bind_keys(bindings());
    cx.bind_keys(text_input::bindings());
    let bounds = Bounds::centered(None, size(px(WINDOW_W), px(WINDOW_H)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(WINDOW_TITLE.into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(WINDOW_MIN_W), px(WINDOW_MIN_H))),
        app_id: Some("Draft.Settings".into()),
        ..Default::default()
    };
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    let window = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let settings = Settings::new(opened, window, cx);
            settings.focus_root(window, cx);
            settings
        })
    });
    cx.spawn(async move |cx| {
        let handle = window.await?;
        cx.update(|cx| cx.activate(true));
        Ok(handle)
    })
}

fn bindings() -> Vec<KeyBinding> {
    let control = Some("Control");
    let menu = Some("Popup");
    vec![
        KeyBinding::new("ctrl-s", Save, None),
        KeyBinding::new("escape", Dismiss, None),
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrev, None),
        KeyBinding::new("space", Activate, control),
        KeyBinding::new("enter", Activate, control),
        KeyBinding::new("up", PopupUp, menu),
        KeyBinding::new("down", PopupDown, menu),
        KeyBinding::new("enter", Activate, menu),
        KeyBinding::new("space", Activate, menu),
    ]
}

/// Tell the user why Settings didn't open. A plain message box rather than a
/// window of our own: there is nothing to lay out, and it blocks until
/// dismissed, so the subprocess exits (and the main process reloads) only
/// once it's been read.
fn refuse_to_open(e: &anyhow::Error) {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
    };

    // `{e:#}` prints the whole chain, which names the file.
    let text = format!(
        "Draft couldn’t read its settings file, so Settings won’t open \
         — saving from it would replace your settings with the defaults.\n\n\
         {e:#}"
    );
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from(WINDOW_TITLE),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// The displays the pill can be pinned to, as (device path, label).
///
/// A monitor whose EDID device path could not be read is left out rather than
/// listed unpinnable: there is nothing to store for it. It is still a perfectly
/// good home monitor under the other three policies.
fn pinnable_displays() -> Vec<(String, String)> {
    crate::pill::monitor::enumerate()
        .all()
        .iter()
        .filter_map(|m| {
            let path = m.device_path.clone()?;
            let label = m.friendly_name.clone().unwrap_or_else(|| {
                // Not "Primary display": that names the policy beside it.
                if m.primary {
                    "Unnamed display (primary)".to_string()
                } else {
                    "Unnamed display".to_string()
                }
            });
            Some((path, label))
        })
        .collect()
}

/// The window's panes, in the order the rail lists them, which is the order
/// they are read in: what Draft listens with, what it shows you while it
/// does, then where the words go — and then the second thing words can be,
/// an instruction. Then Draft's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pane {
    Recording,
    Pill,
    Transcription,
    Replacements,
    Output,
    Commands,
    History,
    System,
}

impl Pane {
    pub const ALL: [Pane; 8] = [
        Pane::Recording,
        Pane::Pill,
        Pane::Transcription,
        Pane::Replacements,
        Pane::Output,
        Pane::Commands,
        Pane::History,
        Pane::System,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Pane::Recording => "Recording",
            Pane::Transcription => "Transcription",
            Pane::Replacements => "Replacements",
            Pane::Output => "Output",
            Pane::Commands => "Commands",
            Pane::Pill => "Pill",
            Pane::History => "History",
            Pane::System => "System",
        }
    }

    pub fn icon(self) -> icons::Icon {
        use icons::Icon;
        match self {
            Pane::Recording => Icon::Mic,
            Pane::Transcription => Icon::Wave,
            Pane::Replacements => Icon::Swap,
            Pane::Output => Icon::Cursor,
            Pane::Commands => Icon::Sparkle,
            Pane::Pill => Icon::Pill,
            Pane::History => Icon::Clock,
            Pane::System => Icon::Power,
        }
    }

    /// The heading the rail lists it under, for the first pane under each.
    pub fn section(self) -> Option<&'static str> {
        match self {
            Pane::Recording => Some("Dictation"),
            Pane::Commands => Some("Assistant"),
            Pane::History => Some("Draft"),
            _ => None,
        }
    }
}

/// Which hotkey field is listening for a chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HotkeyTarget {
    Dictate,
    Command,
    Repaste,
}

impl HotkeyTarget {
    fn spec_mut(self, cfg: &mut Config) -> &mut String {
        match self {
            HotkeyTarget::Dictate => &mut cfg.hotkey,
            HotkeyTarget::Command => &mut cfg.command_hotkey,
            HotkeyTarget::Repaste => &mut cfg.repaste_hotkey,
        }
    }
}

/// The dialog over the window. One at a time: opening one replaces whatever
/// was up.
enum Dialog {
    /// The API-key editor. Write-only: the stored secret is never prefilled
    /// or shown back — the field starts empty and only replaces the saved key
    /// if the user actually enters one.
    Key {
        slot: KeySlot,
        field: Entity<TextInput>,
        reveal: bool,
    },
    /// "Clear history?", asked before the wipe.
    ConfirmClear,
    /// "Save changes?": a close was asked for with edits that would be lost,
    /// and is held until the user picks.
    UnsavedPrompt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Neutral,
    Success,
    Error,
}

/// The line the save bar shows, given the last status, whether there are
/// edits, and what blocks saving them. A blocker comes first: the field at
/// fault may be on a pane the user has since left. Then a failure, which
/// stays until the next status and may be older than the edit that blocks
/// Save. A success only shows once there's nothing newer to save.
fn bar_line(
    status: Option<&(Tone, String)>,
    dirty: bool,
    blocker: Option<&'static str>,
) -> Option<(Tone, String)> {
    match (status, dirty, blocker) {
        (_, true, Some(blocker)) => Some((Tone::Error, blocker.to_string())),
        (Some((Tone::Error, msg)), _, _) => Some((Tone::Error, msg.clone())),
        (Some((tone, msg)), false, _) => Some((*tone, msg.clone())),
        (_, true, None) => Some((Tone::Neutral, "Unsaved changes".to_string())),
        _ => None,
    }
}

/// One replacement rule's two fields, under a key of its own: removing a
/// rule takes its fields with it, so the fields below keep their text,
/// caret and focus. A key is never reused.
struct RuleFields {
    key: u64,
    from: Entity<TextInput>,
    to: Entity<TextInput>,
}

struct Popup {
    id: SharedString,
    highlighted: usize,
    /// What each row does, as of the last frame: keyboard choice reads it.
    picks: Vec<controls::Handler>,
}

struct Settings {
    pane: Pane,
    form: Form,
    dialog: Option<Dialog>,
    status: Option<(Tone, String)>,
    download: Arc<Mutex<DownloadState>>,
    download_poll: Option<Task<()>>,
    /// The microphone test: a stream on the chosen device, and the task that
    /// redraws its meter. Dropping it closes the mic.
    mic_test: Option<(PreRoll, Task<()>)>,
    mic_error: Option<String>,
    /// The transcript history as of when this window opened. The main
    /// process appends to it live; Refresh re-reads it from disk.
    history: Vec<crate::history::Entry>,
    /// The entry whose Copy was last pressed, by timestamp, and when.
    copied: Option<(i64, Instant)>,
    /// Set once the unsaved-changes prompt is answered with Don't save, or
    /// with Save and close once the save has landed, so the close it asks
    /// for is let through rather than held again.
    close_confirmed: bool,
    /// Input device names, enumerated at open, for the microphone menu.
    input_devices: Vec<String>,
    /// Connected displays as (device path, label), enumerated at open. The
    /// path is what gets stored; the label is only ever shown.
    displays: Vec<(String, String)>,
    menu: Option<Popup>,
    /// The menu that last closed, and when: the press that closes a menu by
    /// landing on its own button must not open it again.
    menu_closed: Option<(SharedString, Instant)>,
    listening: Option<HotkeyTarget>,
    /// The last key pressed while listening was one a hotkey can't use.
    unusable_key: bool,
    focus: HashMap<SharedString, FocusHandle>,
    root_focus: FocusHandle,
    /// Focus rings show only once the keyboard is being used to move about,
    /// not on every click.
    keyboard_nav: bool,
    /// Set while the dialog itself is being built, so its own controls take
    /// focus while everything behind it is inert.
    building_dialog: bool,
    scroll: ScrollHandle,
    /// The pane's scroll extent and offset the thumb was last drawn for.
    thumb_drawn_for: (Pixels, Pixels, Pixels),
    model_id: Entity<TextInput>,
    history_search: Entity<TextInput>,
    vocab_add: Entity<TextInput>,
    accent_color: Entity<TextInput>,
    rules: Vec<RuleFields>,
    next_rule_key: u64,
    theme: Theme,
    /// Draw in this appearance rather than Windows': the preview's light and
    /// dark passes.
    appearance: Option<WindowAppearance>,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    fn new(opened: Opened, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme = Theme::new(window.appearance(), &opened.form.cfg);
        let field = |cx: &mut Context<Self>, text: &str, placeholder: &str| {
            cx.new(|cx| TextInput::new(cx, text, placeholder, theme))
        };
        let model_id = field(cx, "", "vendor/model-name");
        model_id.update(cx, |i, _| i.monospace = true);
        let history_search = field(cx, "", "Search transcripts…");
        let vocab_add = field(cx, "", "Add a term, or paste a list");
        vocab_add.update(cx, |i, _| i.split_pasted_lines = true);
        let accent_color = field(cx, "", "#rrggbb");
        accent_color.update(cx, |i, _| i.monospace = true);

        let mut subs = vec![
            cx.subscribe(&model_id, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Changed(text) = ev {
                    this.form.edit_other_model(|id| *id = text.clone());
                    cx.notify();
                }
            }),
            cx.subscribe(&accent_color, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Changed(text) = ev {
                    this.form.cfg.accent_color = text.to_string();
                    cx.notify();
                }
            }),
            cx.subscribe(&history_search, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Changed(_)) {
                    cx.notify();
                }
            }),
            cx.subscribe(&vocab_add, |this, input, ev: &InputEvent, cx| match ev {
                InputEvent::Submitted => {
                    let term = input.read(cx).text().trim().to_string();
                    this.form.add_terms([term]);
                    input.update(cx, |i, cx| i.set_text("", cx));
                    cx.notify();
                }
                InputEvent::PastedLines(lines) => {
                    this.form.add_terms(lines.clone());
                    cx.notify();
                }
                InputEvent::Changed(_) => {}
            }),
            // `render` rebuilds the theme.
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        ];
        let weak = cx.entity().downgrade();
        subs.push(cx.intercept_keystrokes(move |event, window, cx| {
            weak.update(cx, |this, cx| this.intercept(event, window, cx))
                .ok();
        }));

        // The close button in the title bar comes here; Esc and the dialogs
        // go through `request_close`, which asks the same question.
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| {
                let hold = this.holds_close();
                if hold {
                    this.open_dialog(Dialog::UnsavedPrompt, cx);
                }
                !hold
            })
            .unwrap_or(true)
        });

        let mut settings = Settings {
            pane: Pane::Recording,
            form: opened.form,
            dialog: None,
            status: None,
            download: Arc::new(Mutex::new(DownloadState::new(opened.model_present))),
            download_poll: None,
            mic_test: None,
            mic_error: None,
            history: opened.history,
            copied: None,
            close_confirmed: false,
            input_devices: opened.input_devices,
            displays: opened.displays,
            menu: None,
            menu_closed: None,
            listening: None,
            unusable_key: false,
            focus: HashMap::new(),
            root_focus: cx.focus_handle(),
            keyboard_nav: false,
            building_dialog: false,
            scroll: ScrollHandle::new(),
            thumb_drawn_for: Default::default(),
            model_id,
            history_search,
            vocab_add,
            accent_color,
            rules: Vec::new(),
            next_rule_key: 0,
            theme,
            appearance: None,
            _subscriptions: subs,
        };
        settings.load_fields(cx);
        settings
    }

    fn focus_root(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.root_focus, cx);
    }

    /// Point every text field at the form's values, as after a load.
    fn load_fields(&mut self, cx: &mut Context<Self>) {
        let mut other = String::new();
        if self
            .form
            .edit_other_model(|id| other = id.clone())
            .is_some()
        {
            self.model_id.update(cx, |i, cx| i.set_text(&other, cx));
        }
        let accent = self.form.cfg.accent_color.clone();
        self.accent_color
            .update(cx, |i, cx| i.set_text(&accent, cx));
        self.rules.clear();
        for i in 0..self.form.cfg.replacements.len() {
            self.add_rule_fields(i, cx);
        }
    }

    /// Fields for the rule at `i`, which already exists in the form.
    fn add_rule_fields(&mut self, i: usize, cx: &mut Context<Self>) {
        let rule = &self.form.cfg.replacements[i];
        let theme = self.theme;
        let (from_text, to_text) = (rule.from.clone(), rule.to.clone());
        let from = cx.new(|cx| TextInput::new(cx, &from_text, "hears…", theme));
        let to = cx.new(|cx| TextInput::new(cx, &to_text, "writes…", theme));
        let key = self.next_rule_key;
        self.next_rule_key += 1;
        for (input, is_from) in [(&from, true), (&to, false)] {
            let sub = cx.subscribe(input, move |this, _, ev: &InputEvent, cx| {
                let InputEvent::Changed(text) = ev else {
                    return;
                };
                let Some(i) = this.rules.iter().position(|r| r.key == key) else {
                    return;
                };
                let rule = &mut this.form.cfg.replacements[i];
                if is_from {
                    rule.from = text.clone();
                } else {
                    rule.to = text.clone();
                }
                cx.notify();
            });
            self._subscriptions.push(sub);
        }
        self.rules.insert(i, RuleFields { key, from, to });
    }

    fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form.cfg.replacements.push(Default::default());
        let i = self.form.cfg.replacements.len() - 1;
        self.add_rule_fields(i, cx);
        let from = self.rules[i].from.read(cx).focus_handle(cx);
        window.focus(&from, cx);
        cx.notify();
    }

    fn remove_rule(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.rules.iter().position(|r| r.key == key) {
            self.rules.remove(i);
            self.form.cfg.replacements.remove(i);
            cx.notify();
        }
    }

    /// Swap the form for `form`, every field with it.
    fn replace_form(&mut self, form: Form, cx: &mut Context<Self>) {
        self.mic_test = None;
        self.form = form;
        self.listening = None;
        self.load_fields(cx);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.status = Some(match self.form.save(&mut SystemStore) {
            Ok(()) => {
                crate::saved_signal::ring();
                (Tone::Success, "Saved.".into())
            }
            Err(msg) => (Tone::Error, msg),
        });
        cx.notify();
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        let form = self.form.reverted();
        self.replace_form(form, cx);
        self.status = None;
    }

    /// A close asked for now would be held for the unsaved-changes prompt.
    fn holds_close(&self) -> bool {
        self.form.is_dirty() && !self.close_confirmed
    }

    /// Every way out of the window but its title bar's close button: Esc,
    /// and the prompt's own answers.
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.holds_close() {
            self.open_dialog(Dialog::UnsavedPrompt, cx);
        } else {
            window.remove_window();
        }
    }

    fn open_dialog(&mut self, dialog: Dialog, cx: &mut Context<Self>) {
        self.menu = None;
        self.listening = None;
        self.dialog = Some(dialog);
        cx.notify();
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.focus_root(window, cx);
        cx.notify();
    }

    fn open_key_dialog(&mut self, slot: KeySlot, window: &mut Window, cx: &mut Context<Self>) {
        let theme = self.theme;
        let field = cx.new(|cx| {
            let mut i = TextInput::new(cx, "", "Paste your key", theme);
            i.masked = true;
            i
        });
        let sub = cx.subscribe_in(
            &field,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Submitted => {
                    if let Some(Dialog::Key { slot, .. }) = this.dialog {
                        let key = input.read(cx).text().to_string();
                        this.set_key(slot, &key, window, cx);
                    }
                }
                _ => cx.notify(),
            },
        );
        self._subscriptions.push(sub);
        window.focus(&field.read(cx).focus_handle(cx), cx);
        self.open_dialog(
            Dialog::Key {
                slot,
                field,
                reveal: false,
            },
            cx,
        );
    }

    /// The key typed into the key dialog, less the edges: a key copied with
    /// its line ending pastes with a trailing space. An empty one does nothing.
    fn set_key(&mut self, slot: KeySlot, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = typed.trim();
        if !key.is_empty() {
            self.form.keys.set(slot, key.to_string());
            self.close_dialog(window, cx);
        }
    }

    fn start_download(&mut self, cx: &mut Context<Self>) {
        download::lock(&self.download).start();
        // The worker reports into the shared state; this window looks at it
        // a few times a second while it runs, rather than being woken from
        // another thread.
        download::spawn(self.download.clone(), || {});
        self.download_poll = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let running = this.update(cx, |this, cx| {
                cx.notify();
                download::lock(&this.download).running
            });
            if !matches!(running, Ok(true)) {
                break;
            }
        }));
        cx.notify();
    }

    fn copy_transcript(&mut self, entry: &crate::history::Entry, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(entry.text.clone()));
        self.copied = Some((entry.ts, Instant::now()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.status = Some(match crate::history::clear() {
            Ok(()) => {
                self.history.clear();
                // The tray's menu offers the newest transcript; it goes too.
                crate::saved_signal::ring();
                (Tone::Success, "History cleared.".into())
            }
            Err(e) => (Tone::Error, format!("Couldn’t clear history: {e}")),
        });
        cx.notify();
    }

    fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.history = crate::history::load();
        cx.notify();
    }

    fn go_to(&mut self, pane: Pane, cx: &mut Context<Self>) {
        if self.pane != pane {
            self.pane = pane;
            self.mic_test = None;
            self.menu = None;
            self.listening = None;
            self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
            cx.notify();
        }
    }

    // ---- microphone test ----------------------------------------------------

    fn start_mic_test(&mut self, cx: &mut Context<Self>) {
        self.mic_test = None;
        match PreRoll::open(self.form.cfg.input_device.as_deref()) {
            Ok(stream) => {
                let tick = cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(METER_FRAME).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                });
                self.mic_test = Some((stream, tick));
                self.mic_error = None;
            }
            Err(e) => self.mic_error = Some(format!("Couldn’t open the microphone: {e}")),
        }
        cx.notify();
    }

    /// The meter's reading, 0 to 1, while the test runs.
    fn mic_level(&self) -> Option<f32> {
        let (stream, _) = self.mic_test.as_ref()?;
        Some(meter_level(stream.rms(METER_WINDOW)))
    }

    // ---- keys ---------------------------------------------------------------

    /// Every key press passes here before anything else hears it. While a
    /// hotkey field is listening, the press is the new hotkey — even Ctrl+S
    /// or Esc with a modifier — and nothing else sees it.
    fn intercept(&mut self, event: &KeystrokeEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.listening else {
            return;
        };
        let ks = &event.keystroke;
        let held = hotkey_capture::Held::from(ks.modifiers);
        if ks.key == "tab" && held == hotkey_capture::Held::default() {
            // Tab alone moves on, as it does everywhere else.
            self.listening = None;
            cx.notify();
            return;
        }
        match hotkey_capture::capture(held, &ks.key) {
            Capture::Chord(spec) => {
                *target.spec_mut(&mut self.form.cfg) = spec;
                self.listening = None;
                self.unusable_key = false;
            }
            Capture::Cancel => {
                self.listening = None;
                self.unusable_key = false;
            }
            Capture::Unusable => self.unusable_key = true,
            Capture::Pending => {}
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_none() && self.form.can_save() {
            self.save(cx);
        }
    }

    fn on_dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            self.close_menu(window, cx);
        } else if self.dialog.is_some() {
            self.close_dialog(window, cx);
        } else {
            self.request_close(window, cx);
        }
    }

    fn on_focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        self.keyboard_nav = true;
        self.menu = None;
        window.focus_next(cx);
        cx.notify();
    }

    fn on_focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<Self>) {
        self.keyboard_nav = true;
        self.menu = None;
        window.focus_prev(cx);
        cx.notify();
    }

    /// The focus handle behind the control `id`, made the first time it's
    /// asked for and kept for the life of the window.
    fn fh(&mut self, id: &SharedString, cx: &mut Context<Self>) -> FocusHandle {
        self.focus
            .entry(id.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// Whether controls being built now sit behind an open dialog.
    fn inert(&self) -> bool {
        self.dialog.is_some() && !self.building_dialog
    }

    /// Tell every pane field this frame's theme and whether it's covered.
    fn sync_fields(&self, cx: &mut Context<Self>) {
        let theme = self.theme;
        let inert = self.dialog.is_some();
        let fields = [
            &self.model_id,
            &self.history_search,
            &self.vocab_add,
            &self.accent_color,
        ]
        .into_iter()
        .chain(self.rules.iter().flat_map(|r| [&r.from, &r.to]));
        for f in fields {
            f.update(cx, |i, _| {
                i.theme = theme;
                i.inert = inert;
            });
        }
        if let Some(Dialog::Key { field, reveal, .. }) = &self.dialog {
            let reveal = *reveal;
            field.update(cx, |i, _| {
                i.theme = theme;
                i.inert = false;
                i.masked = !reveal;
            });
        }
        let error = self.form.model_error().is_some();
        self.model_id.update(cx, |i, _| i.invalid = error);
        let error = self.form.accent_error().is_some();
        self.accent_color.update(cx, |i, _| i.invalid = error);
    }
}

/// How often the microphone meter redraws: about 30 times a second.
const METER_FRAME: Duration = Duration::from_millis(33);
/// The audio each reading averages: the last 50 ms.
const METER_WINDOW: usize = (crate::audio::TARGET_SR / 20) as usize;

/// An RMS level on the meter's scale: -60 dBFS (silence) to 0 (full scale).
fn meter_level(rms: f32) -> f32 {
    let dbfs = 20.0 * (rms + 1e-6).log10();
    ((dbfs + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// How long a Copy button says "Copied".
const COPIED_FOR: Duration = Duration::from_millis(1600);

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Rebuilt every frame, so an accent shows as it's chosen or typed.
        let appearance = self.appearance.unwrap_or(window.appearance());
        self.theme = Theme::new(appearance, &self.form.cfg);
        self.sync_fields(cx);
        // The thumb is drawn from the pane as last laid out. When that
        // differs from what it was drawn for, draw once more, so it settles
        // on a new pane's length within a frame.
        let metrics = (
            self.scroll.bounds().size.height,
            self.scroll.max_offset().y,
            self.scroll.offset().y,
        );
        if metrics != self.thumb_drawn_for {
            self.thumb_drawn_for = metrics;
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let t = self.theme;
        let body = div()
            .size_full()
            .flex()
            .child(self.rail(window, cx))
            .child(self.main(window, cx));
        div()
            .id("settings")
            .key_context("Settings")
            .track_focus(&self.root_focus)
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_dismiss))
            .on_action(cx.listener(Self::on_focus_next))
            .on_action(cx.listener(Self::on_focus_prev))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.keyboard_nav = false;
                // A click anywhere stops a hotkey field listening; a click on
                // that field starts it again.
                this.listening = None;
            }))
            .size_full()
            .relative()
            .bg(t.bg)
            .font_family(FONT)
            .text_color(t.text)
            .text_size(TEXT_BODY)
            .child(body)
            .children(self.dialog_layer(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meter_runs_from_silence_at_minus_60_dbfs_to_full_scale() {
        assert_eq!(meter_level(0.0), 0.0);
        assert!(meter_level(0.001) < 0.001, "-60 dBFS is the floor");
        assert!((meter_level(0.1) - 2.0 / 3.0).abs() < 1e-3, "-20 dBFS");
        assert_eq!(meter_level(1.0), 1.0);
        assert_eq!(meter_level(4.0), 1.0, "clipped input stays full");
    }

    #[test]
    fn every_pane_is_in_the_rail_once_under_a_section() {
        let mut seen = std::collections::HashSet::new();
        for pane in Pane::ALL {
            assert!(seen.insert(pane), "{pane:?} twice");
        }
        assert_eq!(Pane::ALL[0].section(), Some("Dictation"));
        let sections = Pane::ALL.iter().filter(|p| p.section().is_some()).count();
        assert_eq!(sections, 3);
    }

    #[test]
    fn a_blocker_is_said_over_an_older_failure() {
        let failed = (Tone::Error, "Couldn’t save settings: disk".to_string());
        let blocker = "Fix the hotkey before saving.";
        assert_eq!(
            bar_line(Some(&failed), true, Some(blocker)),
            Some((Tone::Error, blocker.to_string()))
        );
        assert_eq!(bar_line(Some(&failed), true, None), Some(failed.clone()));
    }

    #[test]
    fn a_success_gives_way_to_newer_edits() {
        let saved = (Tone::Success, "Saved.".to_string());
        assert_eq!(bar_line(Some(&saved), false, None), Some(saved.clone()));
        assert_eq!(
            bar_line(Some(&saved), true, None),
            Some((Tone::Neutral, "Unsaved changes".to_string()))
        );
        assert_eq!(bar_line(None, false, None), None);
    }
}
