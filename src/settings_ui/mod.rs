// egui-based settings window. Runs as a subprocess (`draft.exe --settings`)
// so it lives in its own event loop and can't deadlock the main pill /
// hotkey loop. On Save: writes config.toml, writes the API keys edited in
// this window to the OS keyring, toggles autostart in the registry. The main
// process waits for the subprocess to exit, then reloads config and
// re-registers the hotkeys.
//
// Layout is a two-pane "app settings" shell: a left rail navigates between
// panes (`Tab::ALL` is the rail order) and the right pane shows that pane's
// rows as flush groups separated by hairline rules.
//
// The module splits along what-changes-together lines:
// - `theme`    — every colour, metric, and the egui style install.
// - `widgets`  — reusable stateless widgets (rows, toggles, buttons, modal).
// - `state`    — what the window edits, the dirty check and Save; no egui.
// - `format`   — worked-out text: relative times, download progress.
// - `download` — the model download's shared state and worker.
// - `focus_trap` — keeps Tab inside an open dialog.
// - `preview`  — `--settings-preview`: every pane, saved as a PNG.
// - here       — the app: panes, dialogs, and the frame that draws them.
// Read the header comments of `theme` and `widgets` before adding UI; they
// document the layout invariants (measure-then-allocate, bounded
// right_to_left, shared control metrics) this window depends on.

mod download;
mod focus_trap;
mod format;
pub mod preview;
mod state;
mod theme;
mod widgets;

use crate::config::{
    Activation, ChatBackend, Config, MonitorPolicy, PasteMode, PillBodyStyle, Provider,
};
use crate::llm;
use crate::secrets::KeySlot;
use crate::transcribe::{parakeet_download, vocabulary};
use download::DownloadState;
use egui::{Frame, Margin, RichText, Vec2};
use focus_trap::FocusTrap;
use format::{progress_fraction, progress_label, relative_time};
use state::{chat_key_slots, Form, ModelPick, SystemStore};
use std::sync::{Arc, Mutex};
use theme::*;
use widgets::*;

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
    let app = SettingsApp::open(cfg);
    eframe::run_native(
        "Draft Settings",
        native_options(),
        Box::new(|cc| {
            install_style(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe: {e}"))?;
    Ok(())
}

/// The window's title, and the caption of the box that says why it didn't
/// open.
const WINDOW_TITLE: &str = "Draft — Settings";

/// The window `run` and `preview::run` both open — one size, one title, so a
/// preview shows what the user sees.
fn native_options() -> eframe::NativeOptions {
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size(WINDOW_SIZE)
        .with_min_inner_size(WINDOW_MIN_SIZE)
        .with_title(WINDOW_TITLE)
        // Without one eframe shows egui's logo in the title bar and taskbar.
        .with_icon(egui::IconData {
            rgba: crate::mark::app_rgba(64),
            width: 64,
            height: 64,
        });
    eframe::NativeOptions {
        viewport,
        ..Default::default()
    }
}

/// Tell the user why Settings didn't open. A plain message box rather than an
/// egui window: there is nothing to lay out, and it blocks until dismissed, so
/// the subprocess exits (and the main process reloads) only once it's been read.
fn refuse_to_open(e: &anyhow::Error) {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
    };

    // `{e:#}` prints the whole chain, which names the file.
    let text = format!(
        "Draft couldn't read its settings file, so Settings won't open \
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
                if m.primary {
                    "Primary display".to_string()
                } else {
                    "Unnamed display".to_string()
                }
            });
            Some((path, label))
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Recording,
    Pill,
    Transcription,
    Replacements,
    Output,
    Commands,
    History,
    System,
}

impl Tab {
    /// Rail order, which is the order the panes are read in: what Draft
    /// listens with, what it shows you while it does, then where the words go
    /// — and then the second thing words can be, an instruction.
    const ALL: &'static [Tab] = &[
        Tab::Recording,
        Tab::Pill,
        Tab::Transcription,
        Tab::Replacements,
        Tab::Output,
        Tab::Commands,
        Tab::History,
        Tab::System,
    ];

    fn label(self) -> &'static str {
        match self {
            Tab::Recording => "Recording",
            Tab::Pill => "Pill",
            Tab::Transcription => "Transcription",
            Tab::Replacements => "Replacements",
            Tab::Output => "Output",
            Tab::Commands => "Commands",
            Tab::History => "History",
            Tab::System => "System",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Tab::Recording => "How you start and stop dictating.",
            Tab::Pill => "The indicator at the bottom of your screen.",
            Tab::Transcription => "The service that turns your speech into text.",
            Tab::Replacements => "Corrections made to every transcript before it's pasted.",
            Tab::Output => "How transcripts reach the app you're typing in.",
            Tab::Commands => "Spoken instructions, and the AI that answers them.",
            Tab::History => "Recent transcripts, so you can recover one that didn't paste.",
            Tab::System => "How Draft starts.",
        }
    }
}

/// What one Esc closes: the topmost surface only — a **popup**, else the
/// open dialog, else the window.
#[derive(Debug, PartialEq, Eq)]
enum EscCloses {
    Popup,
    Dialog,
    Window,
}

/// egui 0.29's popup closes itself on Esc but reads the key without consuming
/// it, so the popup has to be asked about here or the same press closes the
/// window too (#94).
fn esc_closes(popup_open: bool, dialog_open: bool) -> EscCloses {
    if popup_open {
        EscCloses::Popup
    } else if dialog_open {
        EscCloses::Dialog
    } else {
        EscCloses::Window
    }
}

/// The one gate every way out of the window passes: the title bar's close
/// button raises a close request, and so do Esc and the footer's Close, which
/// send `ViewportCommand::Close` rather than exiting. A request made with
/// unsaved changes is cancelled, and `true` says to ask about them first —
/// unless `close_confirmed`, which is the prompt already answered.
fn hold_close(ctx: &egui::Context, dirty: bool, close_confirmed: bool) -> bool {
    let requested = ctx.input(|i| i.viewport().close_requested());
    let hold = requested && dirty && !close_confirmed;
    if hold {
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
    }
    hold
}

/// The dialog over the window. One at a time: opening one replaces whatever
/// was up.
enum Dialog {
    Key(KeyDialog),
    /// "Clear history?", asked before the wipe.
    ConfirmClear,
    /// "Save changes?": a close was asked for with edits that would be lost,
    /// and is held until the user picks.
    UnsavedPrompt,
}

impl Dialog {
    /// Its `modal_card`'s id, and its focus trap's.
    fn id(&self) -> &'static str {
        match self {
            Dialog::Key(_) => "key_dialog",
            Dialog::ConfirmClear => "confirm_clear",
            Dialog::UnsavedPrompt => "unsaved_prompt",
        }
    }
}

/// Open API-key editor. Follows the write-only pattern: we never prefill or
/// redisplay the stored secret — the buffer starts empty and only overwrites
/// the saved key if the user actually types one.
struct KeyDialog {
    slot: KeySlot,
    buffer: String,
    reveal: bool,
}

impl KeyDialog {
    fn new(slot: KeySlot) -> Self {
        KeyDialog {
            slot,
            buffer: String::new(),
            reveal: false,
        }
    }
}

struct SettingsApp {
    tab: Tab,
    form: Form,
    dialog: Option<Dialog>,
    save_status: Option<(bool, String)>,
    download_state: Arc<Mutex<DownloadState>>,
    /// Snapshot of the transcript history as of when this window opened. The
    /// main process appends to it live; "Refresh" re-reads from disk.
    history: Vec<crate::history::Entry>,
    /// Case-insensitive substring filter for the history list. Empty = show all.
    history_filter: String,
    /// Set once the unsaved-changes prompt is answered with Save or Discard,
    /// so the close it sends is let through rather than held again.
    close_confirmed: bool,
    /// Input device names enumerated at window open, for the microphone picker.
    input_devices: Vec<String>,
    /// Connected displays as (device path, label), enumerated at window open,
    /// for the pinned-display picker. The path is what gets stored; the label
    /// is only ever shown.
    displays: Vec<(String, String)>,
    rule_keys: RuleKeys,
    focus_trap: FocusTrap,
    /// The pane's scroll bar, which Tab passes over: egui makes it a focus
    /// stop, and it is not a control of the pane.
    scroll_bar: Option<egui::Id>,
}

/// A stable key for each replacement rule's row, parallel to
/// `cfg.replacements`. The row's widgets take their ids from its key, not its
/// index, so removing a rule doesn't hand the rules below it their
/// predecessors' switch animations and text-edit state (#96). A key is never
/// reused, so a new rule can't inherit a removed one's state either.
#[derive(Debug, Default)]
struct RuleKeys {
    keys: Vec<u64>,
    next: u64,
}

impl RuleKeys {
    /// Match `len` rules: rules appended since the last call get fresh keys.
    fn fit(&mut self, len: usize) {
        while self.keys.len() < len {
            self.keys.push(self.next);
            self.next += 1;
        }
        self.keys.truncate(len);
    }

    fn key(&self, i: usize) -> u64 {
        self.keys[i]
    }

    fn remove(&mut self, rules: &mut Vec<crate::config::Replacement>, i: usize) {
        rules.remove(i);
        self.keys.remove(i);
    }

    /// Forget every rule's key, for a form loaded afresh. Keys still come
    /// from `next`, so none is reused.
    fn clear(&mut self) {
        self.keys.clear();
    }
}

/// The editable list of replacement rules, each row under its rule's key.
fn replacement_rows(
    ui: &mut egui::Ui,
    rules: &mut Vec<crate::config::Replacement>,
    keys: &mut RuleKeys,
) {
    keys.fit(rules.len());
    let mut remove: Option<usize> = None;
    for (i, rule) in rules.iter_mut().enumerate() {
        if i > 0 {
            divider(ui);
        }
        let key = keys.key(i);
        if ui
            .push_id(("repl_rule", key), |ui| replacement_editor(ui, rule, i + 1))
            .inner
        {
            remove = Some(i);
        }
    }
    if let Some(i) = remove {
        keys.remove(rules, i);
    }
}

impl SettingsApp {
    fn open(cfg: Config) -> Self {
        SettingsApp::new(
            Form::load(cfg),
            crate::history::load(),
            crate::audio::capture::input_device_names(),
            pinnable_displays(),
            parakeet_download::is_present(),
        )
    }

    fn new(
        form: Form,
        history: Vec<crate::history::Entry>,
        input_devices: Vec<String>,
        displays: Vec<(String, String)>,
        model_present: bool,
    ) -> Self {
        SettingsApp {
            tab: Tab::Recording,
            form,
            dialog: None,
            save_status: None,
            download_state: Arc::new(Mutex::new(DownloadState::new(model_present))),
            history,
            history_filter: String::new(),
            close_confirmed: false,
            input_devices,
            displays,
            rule_keys: RuleKeys::default(),
            focus_trap: FocusTrap::default(),
            scroll_bar: None,
        }
    }

    fn replace_form(&mut self, form: Form) {
        self.form = form;
        self.rule_keys.clear();
    }

    fn save(&mut self) {
        self.save_status = Some(match self.form.save(&mut SystemStore) {
            Ok(()) => (
                true,
                "Saved. Changes apply when you close this window.".into(),
            ),
            Err(msg) => (false, msg),
        });
    }
}

impl eframe::App for SettingsApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui(ctx);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.focus_trap.before_frame(raw_input);
    }
}

impl SettingsApp {
    fn open_dialog(&self) -> Option<&'static str> {
        self.dialog.as_ref().map(Dialog::id)
    }

    /// One frame of the whole window.
    fn ui(&mut self, ctx: &egui::Context) {
        let (save_shortcut, close_shortcut) = ctx.input(|i| {
            (
                i.modifiers.ctrl && i.key_pressed(egui::Key::S),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if save_shortcut && self.open_dialog().is_none() && self.form.can_save() {
            self.save();
        }
        if close_shortcut {
            let popup_open = ctx.memory(|m| m.any_popup_open());
            match esc_closes(popup_open, self.dialog.is_some()) {
                EscCloses::Popup => ctx.memory_mut(|m| m.close_popup()),
                EscCloses::Dialog => self.dialog = None,
                EscCloses::Window => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
        if hold_close(ctx, self.form.is_dirty(), self.close_confirmed) {
            // The prompt replaces whatever dialog was up: the window is on
            // its way out, and one question at a time.
            self.dialog = Some(Dialog::UnsavedPrompt);
        }

        // Behind an open dialog the window is inert — nothing there keeps
        // focus or hears Space/Enter — and `focus_trap` keeps Tab going round
        // the dialog's own controls.
        let inert = self.open_dialog().is_some();
        egui::SidePanel::left("rail")
            .resizable(false)
            .exact_width(RAIL_W)
            .frame(Frame::default().fill(SIDEBAR_BG).inner_margin(Margin {
                left: 12.0,
                right: 12.0,
                top: 14.0,
                bottom: 14.0,
            }))
            .show(ctx, |ui| inert_if(ui, inert, |ui| self.rail(ui)));

        // The footer is a strip of the central panel, laid out *after* the
        // pane, rather than a bottom panel of its own. egui's Tab order is the
        // order widgets are added, and a bottom panel has to be added before
        // the central one — which put Save and Close ahead of every control in
        // the pane (#99).
        egui::CentralPanel::default()
            .frame(Frame::default().fill(BG))
            .show(ctx, |ui| {
                inert_if(ui, inert, |ui| {
                    let full = ui.max_rect();
                    let (pane, footer) = full.split_top_bottom_at_y(full.bottom() - FOOTER_H);
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(pane), |ui| {
                        Frame::default()
                            .inner_margin(PANE_MARGIN)
                            .show(ui, |ui| self.pane(ui, ctx));
                    });
                    // The footer ends where the pane's content column does —
                    // its right margin plus the scroll gutter.
                    let gutter = scroll_gutter(ui);
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(footer), |ui| {
                        Frame::default()
                            .inner_margin(Margin {
                                left: PANE_MARGIN.left,
                                right: PANE_MARGIN.right + gutter,
                                top: 0.0,
                                bottom: 0.0,
                            })
                            .show(ui, |ui| self.footer(ui, ctx));
                    });
                })
            });

        // Out of `self` while its view runs, and back unless the view says
        // it was answered: every answer closes the dialog.
        if let Some(mut open) = self.dialog.take() {
            let id = open.id();
            let answered = match &mut open {
                Dialog::Key(dlg) => self.key_dialog_view(ctx, id, dlg),
                Dialog::ConfirmClear => self.confirm_clear_view(ctx, id),
                Dialog::UnsavedPrompt => self.unsaved_prompt_view(ctx, id),
            };
            if !answered {
                self.dialog = Some(open);
            }
        }
        self.focus_trap
            .after_frame(ctx, self.open_dialog(), self.scroll_bar.as_slice());
    }

    fn pane(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        pane_header(ui, self.tab);
        ui.add_space(14.0);
        // The scroll bar's room is kept whether or not the pane scrolls, so
        // the control column ends at the same x on every pane — a short pane
        // would otherwise run its controls into the space a long one gives the
        // bar.
        let content_w = ui.available_width() - scroll_gutter(ui);
        let scrolled = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            // A desktop window scrolls by wheel and bar. Dragging the pane
            // itself is for touch, and would put the whole pane in the Tab
            // order as one more unnamed stop.
            .drag_to_scroll(false)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                ui.set_max_width(content_w);
                match self.tab {
                    Tab::Recording => self.tab_recording(ui),
                    Tab::Pill => self.tab_pill(ui),
                    Tab::Transcription => self.tab_transcription(ui, ctx),
                    Tab::Replacements => self.tab_replacements(ui),
                    Tab::Output => self.tab_output(ui),
                    Tab::Commands => self.tab_commands(ui),
                    Tab::History => self.tab_history(ui),
                    Tab::System => self.tab_system(ui),
                }
            });
        // egui's own id for the vertical bar: the area's, with the axis.
        self.scroll_bar = Some(scrolled.id.with(1usize));
    }

    fn rail(&mut self, ui: &mut egui::Ui) {
        for &tab in Tab::ALL {
            if nav_item(ui, tab.label(), tab == self.tab) {
                self.tab = tab;
            }
            ui.add_space(2.0);
        }

        let rem = ui.available_height();
        if rem > 28.0 {
            ui.add_space(rem - 20.0);
        }
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(
                RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                    .size(11.0)
                    .color(MUTED_FG),
            );
        });
    }

    fn tab_recording(&mut self, ui: &mut egui::Ui) {
        let errs = self.form.hotkey_errors();
        group(ui, |ui| {
            hotkey_row(
                ui,
                "Hotkey",
                "The key combination that starts dictation.",
                &mut self.form.cfg.hotkey,
                &Config::default().hotkey,
                errs.dictate.as_deref(),
            );
            divider(ui);
            row(
                ui,
                "Microphone",
                "The input device Draft records from.",
                |ui| {
                    // A device that isn't plugged in now still shows by name.
                    let unlisted = self.form.cfg.input_device.clone().unwrap_or_default();
                    let mut options: Vec<(Option<String>, &str)> = vec![(None, "System default")];
                    options.extend(
                        self.input_devices
                            .iter()
                            .map(|n| (Some(n.clone()), n.as_str())),
                    );
                    combo_or(
                        ui,
                        "input_device",
                        &mut self.form.cfg.input_device,
                        &options,
                        &unlisted,
                    );
                },
            );
            divider(ui);
            toggle_row(
                ui,
                &mut self.form.cfg.pre_roll,
                "Keep the mic open",
                "Records the moment before you press the hotkey, so your first word \
                 isn't clipped. The microphone stays on while Draft is idle, and \
                 Windows shows it as in use the whole time.",
            );
            divider(ui);
            row(ui, "Activation", "Hold: record while the hotkey is held down.\nToggle: press once to start, and again to stop.", |ui| {
                let options: Vec<(Activation, &str)> =
                    Activation::ALL.iter().map(|&a| (a, a.label())).collect();
                combo(ui, "activation", &mut self.form.cfg.activation, &options);
            });
            // The double-press lock only applies in Hold mode — reveal it
            // progressively rather than showing a dead control in Toggle.
            if matches!(self.form.cfg.activation, Activation::Hold) {
                divider(ui);
                toggle_row(
                    ui,
                    &mut self.form.cfg.double_press_lock,
                    "Double-press to lock",
                    "Press the hotkey twice quickly to keep recording without holding it down.",
                );
            }
            divider(ui);
            toggle_row(
                ui,
                &mut self.form.cfg.repaste,
                "Repaste",
                "A hotkey that pastes your last transcript again, for when it \
                 landed in the wrong window.",
            );
            if self.form.cfg.repaste {
                divider(ui);
                hotkey_row(
                    ui,
                    "Repaste hotkey",
                    "The key combination that pastes it again.",
                    &mut self.form.cfg.repaste_hotkey,
                    &Config::default().repaste_hotkey,
                    errs.repaste.as_deref(),
                );
            }
        });
    }

    /// The Commands pane: push-to-command, and the **Chat backend** that
    /// answers it.
    ///
    /// The backend's rows show with push-to-command off too: they are a
    /// choice to make before turning it on, not a setting it switches on.
    /// The key rows are the chosen backend's, then any Chat key with no
    /// Provider to live under (`chat_key_slots`) — Groq's is the Groq
    /// Provider's key, the same one as under Transcription. They sit above
    /// the model, which is greyed out until there is a key to ask it with.
    fn tab_commands(&mut self, ui: &mut egui::Ui) {
        let errs = self.form.hotkey_errors();
        group(ui, |ui| {
            toggle_row(
                ui,
                &mut self.form.cfg.push_to_command,
                "Push-to-command",
                "A second hotkey for instructions instead of dictation: say \
                 what you want, and the AI's answer is pasted at your cursor.",
            );
            if self.form.cfg.push_to_command {
                divider(ui);
                hotkey_row(
                    ui,
                    "Command hotkey",
                    "The key combination for spoken instructions.",
                    &mut self.form.cfg.command_hotkey,
                    &Config::default().command_hotkey,
                    errs.command.as_deref(),
                );
            }
        });

        ui.add_space(14.0);

        let chat = self.form.chat();
        let missing = self.form.missing_chat_key();
        group(ui, |ui| {
            row(
                ui,
                "Chat backend",
                "The service your instructions are sent to. Its answer is \
                 what gets pasted.",
                |ui| {
                    let mut backend = chat.backend;
                    let options: Vec<(ChatBackend, &str)> =
                        ChatBackend::ALL.iter().map(|&b| (b, b.label())).collect();
                    combo(ui, "chat_backend", &mut backend, &options);
                    if backend != chat.backend {
                        self.form.choose_backend(backend);
                    }
                },
            );
            for slot in chat_key_slots(chat.backend) {
                divider(ui);
                self.key_row(
                    ui,
                    slot,
                    &slot.key_name(),
                    "Your key for this backend, kept in Windows Credential Manager.",
                );
            }
            divider(ui);
            // Greyed out rather than hidden: the row says there is a model to
            // choose, and the note under the group says what it is waiting on.
            self.model_rows(ui, chat.backend, missing.is_none());
        });

        let note = |ui: &mut egui::Ui, text: &str| {
            ui.add_space(10.0);
            group(ui, |ui| {
                ui.label(RichText::new(text).size(12.0).color(MUTED_FG));
            });
        };
        if let Some(slot) = missing {
            note(
                ui,
                &format!(
                    "Choosing a model needs a {} API key. Set one above.",
                    slot.label()
                ),
            );
        }
        if self.form.model_is_unlisted() {
            note(
                ui,
                "A model Draft doesn't list is sent exactly as typed, without \
                 the settings that keep its reasoning out of the answer.",
            );
        }
    }

    /// One API key's row: whether `slot` holds a key, and the opener for its
    /// dialog. The secret itself is never shown back here.
    fn key_row(&mut self, ui: &mut egui::Ui, slot: KeySlot, label: &str, caption: &str) {
        let configured = self.form.keys.has(slot);
        row(ui, label, caption, |ui| {
            if key_opener(ui, configured) {
                self.dialog = Some(Dialog::Key(KeyDialog::new(slot)));
            }
        });
    }

    /// The Model dropdown, and the id field when it says "Other…". Without
    /// a key to ask with, the dropdown is greyed out and the field not shown.
    fn model_rows(&mut self, ui: &mut egui::Ui, backend: ChatBackend, enabled: bool) {
        row(
            ui,
            "Model",
            "The model that answers. Draft lists the ones it knows how to \
             run; Other… sends any model id.",
            |ui| {
                let pick = self.form.model_pick();
                let mut options: Vec<(ModelPick, &str)> = llm::models(backend)
                    .map(|m| (ModelPick::Listed(m.id), m.id))
                    .collect();
                options.push((ModelPick::Other, "Other…"));
                if !enabled {
                    let shown = options.iter().find(|(p, _)| *p == pick);
                    disabled_combo(ui, shown.map_or("", |(_, label)| label));
                    return;
                }
                let mut chosen = pick;
                combo(ui, "chat_model", &mut chosen, &options);
                if chosen != pick {
                    self.form.choose_model(chosen);
                }
            },
        );
        if !enabled {
            return;
        }
        let error = self.form.model_error();
        self.form.edit_other_model(|id| {
            divider(ui);
            row(
                ui,
                "Model id",
                "The id exactly as the backend names it.",
                |ui| {
                    text_input(ui, id, "vendor/model-name", error);
                },
            );
            if let Some(msg) = error {
                field_error(ui, msg);
            }
        });
    }

    /// The pill pane.
    ///
    /// Fullscreen suppression (#45) deliberately has no row: getting out of the
    /// way of a game is not a preference, and a pill kept over one would be
    /// paying compositor watts for a setting nobody wants.
    fn tab_pill(&mut self, ui: &mut egui::Ui) {
        group(ui, |ui| {
            toggle_row(
                ui,
                &mut self.form.cfg.pill.resident,
                "Keep the pill on screen",
                "Show a small marker at the bottom of your screen whenever \
                 Draft is running. When this is off, the pill appears only \
                 while you dictate.",
            );
            // Gated on residency, where the monitor row below is deliberately
            // not: the button bar only ever appears on hover, and there is
            // nothing to hover with the pill off. Same test, opposite answer,
            // because the question is whether the setting is still in force.
            if self.form.cfg.pill.resident {
                divider(ui);
                self.body_style_row(ui);
            }
            // Deliberately *not* gated on residency: the same policy places the
            // session-only pill, so hiding this row when the pill is off would
            // hide a setting that is still in force.
            divider(ui);
            row(
                ui,
                "Display",
                "Which display the pill appears on: the one with your focused \
                 window, the one with your mouse, your primary display, or one \
                 you choose.",
                |ui| {
                    let options: Vec<(MonitorPolicy, &str)> =
                        MonitorPolicy::ALL.iter().map(|&p| (p, p.label())).collect();
                    combo(
                        ui,
                        "pill_monitor",
                        &mut self.form.cfg.pill.monitor,
                        &options,
                    );
                },
            );
            // Progressive reveal, as with the double-press lock: the picker
            // means nothing under the other three policies.
            if self.form.cfg.pill.monitor == MonitorPolicy::Pinned {
                divider(ui);
                self.pinned_display_row(ui);
            }
        });
    }

    /// The body-style toggle: three shapes, or one bar.
    ///
    /// A toggle over a `PillBodyStyle`, via a local `bool` — `toggle_row` binds
    /// a flag and this is a two-state choice, so the round trip is the whole of
    /// the adaptation. The config keeps the named states because a file that
    /// says `body_style = "unified"` reads better than one that says a flag is
    /// true.
    ///
    /// Off is islands, and off is the default: the toggle adds the reduced
    /// option rather than choosing between two peers.
    fn body_style_row(&mut self, ui: &mut egui::Ui) {
        let mut unified = self.form.cfg.pill.body_style == PillBodyStyle::Unified;
        toggle_row(
            ui,
            &mut unified,
            "Join the buttons into one bar",
            "Hovering over the pill shows its buttons as three separate \
             shapes. Turn this on to join them into a single bar.",
        );
        self.form.cfg.pill.body_style = if unified {
            PillBodyStyle::Unified
        } else {
            PillBodyStyle::Islands
        };
    }

    /// The display picker, shown only when the policy is "a specific display".
    ///
    /// Values are EDID-derived device paths, never `\\.\DISPLAY1` — a GDI
    /// adapter slot is reassigned on replug, so a pin stored that way rots
    /// silently. The trade is that the label goes stale visibly instead: a
    /// pinned display that isn't connected right now says so, and the pill
    /// falls back to the primary until it comes back.
    fn pinned_display_row(&mut self, ui: &mut egui::Ui) {
        // Not an option, so said only while no connected display is pinned.
        let unlisted = if self.form.cfg.pill.monitor_pinned_path.is_some() {
            "Not connected"
        } else {
            "Choose a display…"
        };
        row(ui, "Pinned display", "The display the pill stays on. It's remembered by the monitor itself, so rearranging your displays won't move the pill.", |ui| {
            let options: Vec<(Option<String>, &str)> = self
                .displays
                .iter()
                .map(|(path, label)| (Some(path.clone()), label.as_str()))
                .collect();
            combo_or(
                ui,
                "pill_monitor_pinned",
                &mut self.form.cfg.pill.monitor_pinned_path,
                &options,
                unlisted,
            );
        });
    }

    fn tab_transcription(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        group(ui, |ui| {
            row(ui, "Provider", "The service that transcribes your speech. Local runs on this PC; the others send your audio to the cloud.", |ui| {
                let options: Vec<(Provider, &str)> =
                    Provider::ALL.iter().map(|&p| (p, p.label())).collect();
                combo(ui, "provider", &mut self.form.cfg.provider, &options);
            });

            if let Some(slot) = KeySlot::of(self.form.cfg.provider) {
                divider(ui);
                self.key_row(
                    ui,
                    slot,
                    "API key",
                    "Your key for this Provider, kept in Windows Credential Manager.",
                );
            }

            if matches!(self.form.cfg.provider, Provider::LocalParakeet) {
                divider(ui);
                self.parakeet_row(ui, ctx);
            } else {
                divider(ui);
                toggle_row(
                    ui,
                    &mut self.form.cfg.fallback_to_local,
                    "Fall back to the local model",
                    "If the Provider fails, transcribe on this PC instead, so \
                     the dictation isn't lost. Needs the local model, which \
                     you can download by choosing Local as the Provider.",
                );
            }

            if matches!(self.form.cfg.provider, Provider::Reson8) {
                divider(ui);
                toggle_row(
                    ui,
                    &mut self.form.cfg.remove_fillers,
                    "Remove filler words",
                    "Leave out \"um\", \"uh\" and similar. Off keeps every \
                     word you said.",
                );
            }
        });
    }

    fn parakeet_row(&self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut state = download::lock(&self.download_state);
        row(
            ui,
            "Local model",
            &format!(
                "{}. Runs entirely on this PC.",
                parakeet_download::MODEL_NAME
            ),
            |ui| {
                if state.model_present && !state.running {
                    installed_badge(
                        ui,
                        &format!("Installed · {}", parakeet_download::MODEL_APPROX_SIZE),
                    );
                } else if state.running {
                    let (label, pct) = state
                        .progress
                        .as_ref()
                        .map(|p| (progress_label(p), progress_fraction(p)))
                        .unwrap_or_else(|| ("Starting download…".into(), 0.0));
                    // No repaint asked for here: `download::spawn` wakes the
                    // window on every progress report and once at the end.
                    progress_bar(ui, "Downloading local model", pct, &label);
                } else {
                    if ui
                        .add(ghost_button(
                            &format!("Download · {}", parakeet_download::MODEL_APPROX_SIZE),
                            CONTROL_W,
                            CONTROL_H,
                        ))
                        .clicked()
                    {
                        state.start();
                        let repaint_ctx = ctx.clone();
                        download::spawn(self.download_state.clone(), move || {
                            repaint_ctx.request_repaint()
                        });
                    }
                }
            },
        );
        if let Some(Err(msg)) = &state.finished {
            field_error(ui, msg);
        }
    }

    fn tab_replacements(&mut self, ui: &mut egui::Ui) {
        group(ui, |ui| {
            ui.label(
                RichText::new(
                    "Rules run in order on every transcript, each on the \
                     previous rule's result. Use them to fix words that come \
                     out wrong, or to expand shorthand.",
                )
                .size(12.0)
                .color(MUTED_FG),
            );
            ui.add_space(16.0);

            if self.form.cfg.replacements.is_empty() {
                ui.label(
                    RichText::new("No rules yet.")
                        .size(12.5)
                        .color(MUTED_FG)
                        .italics(),
                );
                ui.add_space(12.0);
            }

            replacement_rows(ui, &mut self.form.cfg.replacements, &mut self.rule_keys);

            if !self.form.cfg.replacements.is_empty() {
                ui.add_space(16.0);
            }
            if ui.add(ghost_button("Add rule", 96.0, CONTROL_H)).clicked() {
                self.form.cfg.replacements.push(Default::default());
            }
        });

        ui.add_space(14.0);

        group(ui, |ui| {
            ui.label(RichText::new("Custom vocabulary").size(13.5).color(FG));
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "Names, jargon and other terms your Provider gets wrong, \
                     one per line. Only the first {} are used, so put the \
                     important ones first. The local model ignores this list; \
                     use a rule above instead.",
                    vocabulary::MAX_TERMS
                ))
                .size(11.5)
                .color(MUTED_FG),
            );
            ui.add_space(10.0);
            self.form.edit_vocabulary(|text| {
                multiline_field(
                    ui,
                    text,
                    5,
                    "e.g.  Janssen\n      kubectl\n      Reson8",
                    "Custom vocabulary",
                )
            });
            if let Some(caption) = self.form.vocabulary_count().caption() {
                ui.add_space(6.0);
                ui.label(RichText::new(caption).size(11.5).color(MUTED_FG));
            }
        });
    }

    fn tab_output(&mut self, ui: &mut egui::Ui) {
        group(ui, |ui| {
            row(
                ui,
                "Paste mode",
                "Clipboard pastes with Ctrl+V. Type enters the text as \
                 keystrokes, for apps that ignore Ctrl+V.",
                |ui| {
                    let options: Vec<(PasteMode, &str)> =
                        PasteMode::ALL.iter().map(|&m| (m, m.label())).collect();
                    combo(ui, "paste_mode", &mut self.form.cfg.paste_mode, &options);
                },
            );
            divider(ui);
            toggle_row(
                ui,
                &mut self.form.cfg.append_trailing_space,
                "Add a space after each transcript",
                "So the next thing you dictate or type doesn't run into it.",
            );
            divider(ui);
            toggle_row(
                ui,
                &mut self.form.cfg.restore_clipboard,
                "Restore clipboard",
                "Put back whatever was on your clipboard before the paste.",
            );
            divider(ui);
            toggle_row(
                ui,
                &mut self.form.cfg.voice_commands,
                "Voice commands",
                "Say \"new line\", \"new paragraph\", \"scratch that\" or \
                 \"all caps\" to format the transcript instead of typing the \
                 words.",
            );
        });
    }

    fn tab_history(&mut self, ui: &mut egui::Ui) {
        // Actions are deferred past the immutable borrow of `self.history` the
        // list rendering holds, then applied once the closure returns.
        let mut copy: Option<String> = None;
        let mut refresh = false;
        let mut clear = false;

        group(ui, |ui| {
            ui.horizontal(|ui| {
                let count = self.history.len();
                let summary = match count {
                    0 => "No transcripts yet.".to_string(),
                    1 => "1 transcript".to_string(),
                    n => format!("{n} transcripts, newest first"),
                };
                ui.label(RichText::new(summary).size(12.0).color(MUTED_FG));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(ghost_button("Refresh", 84.0, CONTROL_H)).clicked() {
                        refresh = true;
                    }
                    if count > 0 {
                        ui.add_space(8.0);
                        if ui.add(ghost_button("Clear", 72.0, CONTROL_H)).clicked() {
                            clear = true;
                        }
                    }
                });
            });
            ui.add_space(8.0);

            if self.history.is_empty() {
                ui.label(
                    RichText::new(
                        "Every transcript is saved here as soon as it's ready, \
                         even if the paste goes to the wrong place. Use Copy to \
                         get one back.",
                    )
                    .size(12.0)
                    .color(MUTED_FG)
                    .italics(),
                );
                return;
            }

            search_field(
                ui,
                &mut self.history_filter,
                "Search transcripts…",
                "Search transcripts",
            );
            ui.add_space(10.0);

            let needle = self.history_filter.trim().to_lowercase();
            let matches = |e: &crate::history::Entry| {
                needle.is_empty()
                    || e.text.to_lowercase().contains(&needle)
                    || e.provider.to_lowercase().contains(&needle)
            };

            // Newest first. The store keeps oldest-first, so walk it in reverse.
            let now = crate::history::now_unix();
            let mut shown = 0usize;
            for entry in self.history.iter().rev().filter(|e| matches(e)) {
                if shown > 0 {
                    divider(ui);
                }
                shown += 1;
                ui.horizontal(|ui| {
                    let copy_w = 64.0;
                    let text_w = (ui.available_width() - copy_w - 12.0).max(160.0);
                    ui.vertical(|ui| {
                        ui.set_width(text_w);
                        ui.add(
                            egui::Label::new(RichText::new(&entry.text).size(13.0).color(FG))
                                .wrap(),
                        );
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(format!(
                                "{} · {}",
                                relative_time(now, entry.ts),
                                entry.provider
                            ))
                            .size(11.0)
                            .color(MUTED_FG),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let resp = ui.add(ghost_button("Copy", copy_w, 28.0));
                        // Every entry's button reads "Copy"; say whose it is.
                        name_control(
                            &resp,
                            &format!("Copy transcript, {}", relative_time(now, entry.ts)),
                        );
                        if resp.clicked() {
                            copy = Some(entry.text.clone());
                        }
                    });
                });
            }

            if shown == 0 {
                ui.label(
                    RichText::new("No transcripts match your search.")
                        .size(12.0)
                        .color(MUTED_FG)
                        .italics(),
                );
            }
        });

        if let Some(text) = copy {
            ui.output_mut(|o| o.copied_text = text);
            self.save_status = Some((true, "Copied to clipboard.".into()));
        }
        if clear {
            self.dialog = Some(Dialog::ConfirmClear);
        }
        if refresh {
            self.history = crate::history::load();
        }
    }

    fn tab_system(&mut self, ui: &mut egui::Ui) {
        group(ui, |ui| {
            toggle_row(
                ui,
                &mut self.form.autostart_enabled,
                "Start with Windows",
                "Start Draft when you sign in to Windows.",
            );
        });
    }

    fn footer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.painter()
            .hline(ui.max_rect().x_range(), ui.max_rect().top(), border());
        let dirty = self.form.is_dirty();
        let can_save = self.form.can_save();
        let blocker = self.form.save_blocker();
        let size = Vec2::new(ui.available_width(), ui.available_height());
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let save = ui.add(primary_button("Save", can_save));
                if save.clicked() && can_save {
                    self.save();
                }
                ui.add_space(8.0);
                if ui
                    .add(ghost_button("Close", SECONDARY_BUTTON_W, BUTTON_H))
                    .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }

                ui.add_space(14.0);
                match (&self.save_status, dirty, blocker) {
                    // Dirty but unsaveable: the field at fault may be on a
                    // pane the user has since left, so say why Save is off.
                    // Ahead of a failure, which stays until the next status
                    // and may be older than the edit that blocks Save.
                    (_, true, Some(blocker)) => {
                        ui.label(RichText::new(blocker).size(12.0).color(DESTRUCTIVE));
                    }
                    (Some((false, msg)), _, _) => {
                        ui.label(RichText::new(msg).size(12.0).color(DESTRUCTIVE));
                    }
                    (Some((true, msg)), false, _) => {
                        ui.label(RichText::new(msg).size(12.0).color(MUTED_FG));
                    }
                    (_, true, None) => {
                        let (dot, _) =
                            ui.allocate_exact_size(Vec2::new(7.0, 7.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.5, MUTED_FG);
                        ui.add_space(6.0);
                        ui.label(RichText::new("Unsaved changes").size(12.0).color(MUTED_FG));
                    }
                    _ => {}
                }
            },
        );
    }

    /// Modal API-key editor. This view and the two below return whether the
    /// dialog was answered this frame.
    fn key_dialog_view(&mut self, ctx: &egui::Context, id: &str, dlg: &mut KeyDialog) -> bool {
        enum Act {
            Commit(String),
            Remove,
            Cancel,
        }
        let slot = dlg.slot;
        let configured = self.form.keys.has(slot);
        let message = if configured {
            "A key is already saved. Enter a new one to replace it."
        } else {
            "Paste your API key. It's kept in Windows Credential Manager."
        };
        let act = dialog(ctx, id, &slot.key_name(), message, Act::Cancel, |ui| {
            let mut act = None;
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                let show_w = 56.0;
                let field_w = ui.available_width() - show_w - 8.0;
                secret_field(
                    ui,
                    &mut dlg.buffer,
                    field_w,
                    dlg.reveal,
                    "Paste key",
                    &slot.key_name(),
                );
                ui.add_space(8.0);
                let eye = if dlg.reveal { "Hide" } else { "Show" };
                if ui.add(ghost_button(eye, show_w, CONTROL_H)).clicked() {
                    dlg.reveal = !dlg.reveal;
                }
            });

            // Not `dialog_buttons`: Remove sits at the left, apart from
            // the right-aligned pair.
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                if configured
                    && ui
                        .add(ghost_button("Remove", SECONDARY_BUTTON_W, BUTTON_H))
                        .clicked()
                {
                    act = Some(Act::Remove);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_save = !dlg.buffer.trim().is_empty();
                    if ui.add(primary_button("Save", can_save)).clicked() && can_save {
                        act = Some(Act::Commit(dlg.buffer.clone()));
                    }
                    ui.add_space(8.0);
                    if ui
                        .add(ghost_button("Cancel", SECONDARY_BUTTON_W, BUTTON_H))
                        .clicked()
                    {
                        act = Some(Act::Cancel);
                    }
                });
            });
            act
        });

        let answered = act.is_some();
        match act {
            Some(Act::Commit(key)) => self.form.keys.set(slot, key),
            Some(Act::Remove) => self.form.keys.set(slot, String::new()),
            Some(Act::Cancel) | None => {}
        }
        answered
    }

    /// "Clear history?" confirmation with a destructive confirm. The wipe only
    /// runs on explicit confirm; the scrim, Cancel, and Esc all back out
    /// without touching the file.
    fn confirm_clear_view(&mut self, ctx: &egui::Context, id: &str) -> bool {
        enum Act {
            Confirm,
            Cancel,
        }
        let message = match self.history.len() {
            1 => "This deletes the saved transcript. It can't be undone.".to_string(),
            n => format!("This deletes all {n} saved transcripts. It can't be undone."),
        };
        let act = dialog(ctx, id, "Clear history?", &message, Act::Cancel, |ui| {
            let mut act = None;
            dialog_buttons(ui, |ui| {
                if ui.add(destructive_button("Clear")).clicked() {
                    act = Some(Act::Confirm);
                }
                ui.add_space(8.0);
                if ui
                    .add(ghost_button("Cancel", SECONDARY_BUTTON_W, BUTTON_H))
                    .clicked()
                {
                    act = Some(Act::Cancel);
                }
            });
            act
        });

        if let Some(Act::Confirm) = act {
            if let Err(e) = crate::history::clear() {
                self.save_status = Some((false, format!("Couldn't clear history: {e}")));
            } else {
                self.history.clear();
                self.save_status = Some((true, "History cleared.".into()));
            }
        }
        act.is_some()
    }

    /// "Save changes?" on the way out: save and close, discard and close, or
    /// stay. The scrim, Cancel, and Esc all stay. Save is off for the same
    /// reason the footer's is, and the message says so.
    fn unsaved_prompt_view(&mut self, ctx: &egui::Context, id: &str) -> bool {
        enum Act {
            Save,
            Discard,
            Cancel,
        }
        let can_save = self.form.can_save();
        let message = match self.form.save_blocker() {
            Some(blocker) => format!("{blocker} Discard closes without saving."),
            None => "If you don't save, your changes will be lost.".to_string(),
        };
        let act = dialog(
            ctx,
            id,
            "Save changes before closing?",
            &message,
            Act::Cancel,
            |ui| {
                let mut act = None;
                dialog_buttons(ui, |ui| {
                    if ui.add(primary_button("Save", can_save)).clicked() && can_save {
                        act = Some(Act::Save);
                    }
                    ui.add_space(8.0);
                    if ui
                        .add(ghost_button("Discard", SECONDARY_BUTTON_W, BUTTON_H))
                        .clicked()
                    {
                        act = Some(Act::Discard);
                    }
                    ui.add_space(8.0);
                    if ui
                        .add(ghost_button("Cancel", SECONDARY_BUTTON_W, BUTTON_H))
                        .clicked()
                    {
                        act = Some(Act::Cancel);
                    }
                });
                act
            },
        );

        match act {
            Some(Act::Save) => {
                self.save();
                // A failed save stays open with the footer saying why, rather
                // than closing on edits that never reached disk.
                if !self.form.is_dirty() {
                    self.close_confirmed = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Some(Act::Discard) => {
                self.close_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(Act::Cancel) | None => {}
        }
        act.is_some()
    }
}

// ---- pane chrome -------------------------------------------------------

/// A hotkey row, flagged against the parser the main process registers with:
/// the field turns red and the message hangs beneath the row. `error` is as
/// of the start of this frame, so an edit asks for one more — the flag then
/// catches up with what was just typed.
fn hotkey_row(
    ui: &mut egui::Ui,
    label: &str,
    caption: &str,
    spec: &mut String,
    placeholder: &str,
    error: Option<&str>,
) {
    row(ui, label, caption, |ui| {
        if text_input(ui, spec, placeholder, error).changed() {
            ui.ctx().request_repaint();
        }
    });
    if let Some(msg) = error {
        field_error(ui, msg);
    }
}

/// The width a pane's scroll bar takes, with its gap to the content.
fn scroll_gutter(ui: &egui::Ui) -> f32 {
    let s = &ui.spacing().scroll;
    s.bar_width + s.bar_inner_margin
}

fn pane_header(ui: &mut egui::Ui, tab: Tab) {
    ui.label(RichText::new(tab.label()).size(18.0).strong().color(FG));
    ui.add_space(2.0);
    ui.label(RichText::new(tab.subtitle()).size(12.5).color(MUTED_FG));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of each dialog. The match fails to compile on a new variant until
    /// it is added here too, so no dialog misses the tests that use this.
    fn every_dialog() -> Vec<Dialog> {
        let every = vec![
            Dialog::Key(KeyDialog::new(KeySlot::Groq)),
            Dialog::ConfirmClear,
            Dialog::UnsavedPrompt,
        ];
        for dialog in &every {
            match dialog {
                Dialog::Key(_) | Dialog::ConfirmClear | Dialog::UnsavedPrompt => {}
            }
        }
        every
    }

    /// A pane left out of `Tab::ALL` has no rail item and can't be reached.
    /// The match fails to compile on a new variant until it is added here
    /// too.
    #[test]
    fn every_pane_is_on_the_rail() {
        let every = [
            Tab::Recording,
            Tab::Pill,
            Tab::Transcription,
            Tab::Replacements,
            Tab::Output,
            Tab::Commands,
            Tab::History,
            Tab::System,
        ];
        for tab in every {
            match tab {
                Tab::Recording
                | Tab::Pill
                | Tab::Transcription
                | Tab::Replacements
                | Tab::Output
                | Tab::Commands
                | Tab::History
                | Tab::System => {}
            }
            assert!(Tab::ALL.contains(&tab), "{} is in the rail", tab.label());
        }
    }

    /// Esc on any dialog — the unsaved-changes prompt among them — closes the
    /// dialog and leaves the window open.
    #[test]
    fn esc_closes_each_dialog_and_not_the_window() {
        for dialog in every_dialog() {
            let id = dialog.id();
            let ctx = styled_ctx();
            let mut app = blank_app(Tab::System);
            app.dialog = Some(dialog);
            frame(&ctx, &mut app, vec![]);
            let out = frame(&ctx, &mut app, press(egui::Key::Escape));
            assert!(app.dialog.is_none(), "{id} closed");
            let closing = out
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .is_some_and(|v| v.commands.contains(&egui::ViewportCommand::Close));
            assert!(!closing, "{id}: the window stays");
        }
    }

    /// A frame whose input carries a close request for the window — what both
    /// the title bar's close button and our own `ViewportCommand::Close` produce.
    fn close_request() -> egui::RawInput {
        let mut input = egui::RawInput::default();
        input.viewports.insert(
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                events: vec![egui::ViewportEvent::Close],
                ..Default::default()
            },
        );
        input
    }

    /// Runs one frame of `hold_close` and reports whether it held, and whether
    /// the window was told to stay open.
    fn run_hold_close(input: egui::RawInput, dirty: bool, close_confirmed: bool) -> (bool, bool) {
        let ctx = egui::Context::default();
        let mut held = false;
        let out = ctx.run(input, |ctx| held = hold_close(ctx, dirty, close_confirmed));
        let cancelled = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| v.commands.contains(&egui::ViewportCommand::CancelClose));
        (held, cancelled)
    }

    #[test]
    fn closing_with_no_unsaved_changes_closes_immediately() {
        assert_eq!(
            run_hold_close(close_request(), false, false),
            (false, false)
        );
    }

    #[test]
    fn closing_with_unsaved_changes_is_held_for_the_prompt() {
        assert_eq!(run_hold_close(close_request(), true, false), (true, true));
    }

    /// Save-and-close and Discard both answer the prompt by closing again; that
    /// second request must go through even though the edits are still there
    /// (Discard) or a save failed to clear them.
    #[test]
    fn closing_after_the_prompt_is_answered_is_not_held_again() {
        assert_eq!(run_hold_close(close_request(), true, true), (false, false));
    }

    #[test]
    fn no_close_request_holds_nothing() {
        assert_eq!(
            run_hold_close(egui::RawInput::default(), true, false),
            (false, false)
        );
    }

    /// The bug behind #94: egui 0.29's popup reads Esc without consuming it,
    /// so the popup opened on an earlier frame must still read as open at the
    /// top of the frame that carries the Esc — which is where `ui` asks.
    /// This pins an egui assumption; revisit it on an egui bump.
    #[test]
    fn a_popup_opened_last_frame_is_still_open_when_esc_arrives() {
        let ctx = egui::Context::default();
        let popup = egui::Id::new("popup");
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.memory_mut(|m| m.open_popup(popup));
        });
        let esc = egui::RawInput {
            events: press(egui::Key::Escape),
            ..Default::default()
        };
        let mut seen = None;
        let _ = ctx.run(esc, |ctx| {
            let popup_open = ctx.memory(|m| m.any_popup_open());
            seen = Some(esc_closes(popup_open, false));
        });
        assert_eq!(seen, Some(EscCloses::Popup));
    }

    fn rule(from: &str, enabled: bool) -> crate::config::Replacement {
        crate::config::Replacement {
            from: from.into(),
            enabled,
            ..Default::default()
        }
    }

    /// Runs one frame of the rule list with `events` as its input, and says
    /// whether anything on it is still animating — which is what a switch
    /// inheriting another rule's on/off state looks like.
    fn rules_frame_animates(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        rules: &mut Vec<crate::config::Replacement>,
        keys: &mut RuleKeys,
    ) -> bool {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| replacement_rows(ui, rules, keys));
        });
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay == std::time::Duration::ZERO
    }

    /// #96: the rules below a removed one used to take over its row's ids,
    /// so an off rule's switch slid on when an on rule moved into its place.
    #[test]
    fn removing_a_rule_leaves_the_switches_below_it_still() {
        let ctx = egui::Context::default();
        let mut rules = vec![rule("a", false), rule("b", true), rule("c", false)];
        let mut keys = RuleKeys::default();
        rules_frame_animates(&ctx, vec![], &mut rules, &mut keys);
        assert!(
            !rules_frame_animates(&ctx, vec![], &mut rules, &mut keys),
            "settled"
        );

        keys.remove(&mut rules, 0);
        assert!(!rules_frame_animates(&ctx, vec![], &mut rules, &mut keys));
    }

    /// A rule added after a removal starts as itself: an off rule taking the
    /// place of a removed on one doesn't slide its switch from on.
    #[test]
    fn a_new_rule_does_not_inherit_a_removed_rules_switch() {
        let ctx = egui::Context::default();
        let mut rules = vec![rule("a", true), rule("b", true)];
        let mut keys = RuleKeys::default();
        rules_frame_animates(&ctx, vec![], &mut rules, &mut keys);
        rules_frame_animates(&ctx, vec![], &mut rules, &mut keys);

        keys.remove(&mut rules, 1);
        rules.push(rule("c", false));
        assert!(!rules_frame_animates(&ctx, vec![], &mut rules, &mut keys));
    }

    /// Focus and cursor live in egui memory under the field's id, so typing
    /// lands in the right rule only if that id stays with its rule.
    #[test]
    fn a_focused_field_stays_with_its_rule_when_an_earlier_rule_is_removed() {
        let ctx = egui::Context::default();
        let mut rules = vec![rule("a", true), rule("b", true)];
        let mut keys = RuleKeys::default();
        rules_frame_animates(&ctx, vec![], &mut rules, &mut keys);

        // Tab to the third text field: a's "hears", a's "writes", b's "hears".
        let is_field = |id: egui::Id| egui::TextEdit::load_state(&ctx, id).is_some();
        let (mut fields, mut last) = (0, None);
        for _ in 0..32 {
            rules_frame_animates(&ctx, press(egui::Key::Tab), &mut rules, &mut keys);
            let now = ctx.memory(|m| m.focused());
            if now != last && now.is_some_and(is_field) {
                fields += 1;
                if fields == 3 {
                    break;
                }
            }
            last = now;
        }
        assert_eq!(fields, 3, "tabbing reached b's field");

        let typed = |s: &str| vec![egui::Event::Text(s.into())];
        rules_frame_animates(&ctx, typed("1"), &mut rules, &mut keys);
        assert_eq!(rules[1].from, "b1");

        keys.remove(&mut rules, 0);
        rules_frame_animates(&ctx, vec![], &mut rules, &mut keys);
        rules_frame_animates(&ctx, typed("2"), &mut rules, &mut keys);
        assert_eq!(rules[0].from, "b12");
    }

    /// A window with nothing loaded from the machine: default config, no
    /// keys, no history, no devices.
    fn blank_app(tab: Tab) -> SettingsApp {
        let form = Form::new(Config::default(), [], false);
        let mut app = SettingsApp::new(form, Vec::new(), Vec::new(), Vec::new(), false);
        app.tab = tab;
        app
    }

    const SCREEN: egui::Rect = egui::Rect {
        min: egui::Pos2::ZERO,
        max: egui::pos2(WINDOW_SIZE.x, WINDOW_SIZE.y),
    };

    /// One frame of the whole window at its default size.
    fn frame(
        ctx: &egui::Context,
        app: &mut SettingsApp,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut input = egui::RawInput {
            screen_rect: Some(SCREEN),
            max_texture_side: Some(2048),
            events,
            ..Default::default()
        };
        eframe::App::raw_input_hook(app, ctx, &mut input);
        ctx.run(input, |ctx| app.ui(ctx))
    }

    /// Tab (Shift+Tab with `back`), then the frames the app asks for straight
    /// after — a deferred focus move, a replayed press — as eframe would run
    /// them. Returns the last frame's output.
    fn tab(ctx: &egui::Context, app: &mut SettingsApp, back: bool) -> egui::FullOutput {
        let modifiers = if back {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        };
        let press = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        frame(ctx, app, vec![press]);
        for _ in 0..2 {
            frame(ctx, app, vec![]);
        }
        frame(ctx, app, vec![])
    }

    fn press(key: egui::Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    fn styled_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        install_style(&ctx);
        ctx
    }

    fn focused_rect(ctx: &egui::Context) -> Option<egui::Rect> {
        let id = ctx.memory(|m| m.focused())?;
        Some(ctx.read_response(id).expect("focused widget").rect)
    }

    /// What a screen reader calls the control with focus, as of `out`'s
    /// frame. Needs AccessKit switched on.
    fn focused_name(out: &egui::FullOutput) -> Option<String> {
        let update = out.platform_output.accesskit_update.as_ref()?;
        let (_, node) = update.nodes.iter().find(|(id, _)| *id == update.focus)?;
        node.name().map(String::from)
    }

    /// #99: Tab reads the window the way a person does — down the rail, then
    /// the pane, then the footer — not rail, footer, pane, which is the order
    /// the panels have to be *laid out* in.
    #[test]
    fn tab_reads_the_window_rail_then_pane_then_footer() {
        let ctx = styled_ctx();
        let mut app = blank_app(Tab::System);
        frame(&ctx, &mut app, vec![]);

        let mut regions = Vec::new();
        while regions.last() != Some(&"footer") {
            assert!(regions.len() < 64, "Tab never reached the footer");
            tab(&ctx, &mut app, false);
            let r = focused_rect(&ctx).expect("tab focuses something");
            regions.push(if r.right() <= RAIL_W {
                "rail"
            } else if r.top() >= SCREEN.bottom() - FOOTER_H {
                "footer"
            } else {
                "pane"
            });
        }
        let rail = Tab::ALL.len();
        assert_eq!(regions[..rail], vec!["rail"; rail][..], "{regions:?}");
        let pane = &regions[rail..regions.len() - 1];
        assert!(
            !pane.is_empty() && pane.iter().all(|&r| r == "pane"),
            "{regions:?}"
        );
    }

    /// While a dialog is up, Tab goes round its own buttons and nothing else:
    /// the rail, pane and footer behind the scrim are out of reach, and every
    /// press lands on a control — none is lost on the way round.
    #[test]
    fn tab_stays_inside_an_open_dialog() {
        for back in [false, true] {
            let ctx = styled_ctx();
            let mut app = blank_app(Tab::System);
            app.dialog = Some(Dialog::ConfirmClear);
            frame(&ctx, &mut app, vec![]);
            frame(&ctx, &mut app, vec![]);
            let card = ctx
                .memory(|m| m.area_rect(card_id(Dialog::ConfirmClear.id())))
                .expect("the dialog's card is up");

            let mut stops = Vec::new();
            for press in 1..=6 {
                tab(&ctx, &mut app, back);
                let r = focused_rect(&ctx)
                    .unwrap_or_else(|| panic!("press {press} (back: {back}) focused nothing"));
                assert!(
                    card.contains_rect(r) && r.area() > 0.0,
                    "press {press} (back: {back}) left the dialog's controls for {r:?}"
                );
                stops.push(r);
            }
            // Clear and Cancel, turn about, whichever way round.
            assert_ne!(stops[0], stops[1], "back: {back}");
            for i in 2..stops.len() {
                assert_eq!(stops[i], stops[i - 2], "back: {back}, press {}", i + 1);
            }
        }
    }

    /// The API-key dialog's text field is in the round too, and typing lands
    /// in it — the brackets either side of the card never keep focus.
    #[test]
    fn tab_goes_round_the_key_dialog_field_included() {
        let ctx = styled_ctx();
        let mut app = blank_app(Tab::Transcription);
        app.dialog = Some(Dialog::Key(KeyDialog::new(KeySlot::Groq)));
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);

        // The field, Show, Cancel — Save is off with the field empty, and
        // there's no Remove with no key saved.
        let mut stops = Vec::new();
        for _ in 0..6 {
            tab(&ctx, &mut app, false);
            stops.push(focused_rect(&ctx).expect("every Tab lands on something"));
        }
        assert!(stops[..3].iter().all(|r| r.area() > 0.0));
        assert_ne!(stops[0], stops[1]);
        assert_ne!(stops[1], stops[2]);
        assert_eq!(stops[..3], stops[3..]);

        // Round to the field again, and type.
        tab(&ctx, &mut app, false);
        frame(&ctx, &mut app, vec![egui::Event::Text("gsk_".into())]);
        let Some(Dialog::Key(dlg)) = &app.dialog else {
            panic!("the key dialog closed");
        };
        assert_eq!(dlg.buffer, "gsk_");
    }

    /// A control that had focus when the dialog opened loses it: Space then
    /// does nothing behind the scrim.
    #[test]
    fn space_does_nothing_behind_an_open_dialog() {
        let ctx = styled_ctx();
        let mut app = blank_app(Tab::System);
        frame(&ctx, &mut app, vec![]);
        // The rail, then System's first row: Start with Windows.
        for _ in 0..=Tab::ALL.len() {
            tab(&ctx, &mut app, false);
        }
        let r = focused_rect(&ctx).expect("the toggle has focus");
        assert!(r.left() > RAIL_W && r.bottom() < SCREEN.bottom() - FOOTER_H);

        app.dialog = Some(Dialog::ConfirmClear);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, press(egui::Key::Space));
        assert!(
            !app.form.autostart_enabled,
            "the toggle behind the dialog flipped"
        );
        assert!(
            matches!(app.dialog, Some(Dialog::ConfirmClear)),
            "the dialog is still up"
        );
    }

    /// What a screen reader calls each control Tab stops on in the pane, from
    /// the first rail item round to the footer.
    fn pane_stops(app: &mut SettingsApp) -> Vec<String> {
        let ctx = styled_ctx();
        ctx.enable_accesskit();
        frame(&ctx, app, vec![]);
        let mut stops = Vec::new();
        for _ in 0..64 {
            let out = tab(&ctx, app, false);
            let r = focused_rect(&ctx).expect("tab focuses something");
            if r.top() >= SCREEN.bottom() - FOOTER_H {
                break;
            }
            if r.right() > RAIL_W {
                stops.push(focused_name(&out).expect("every stop has a name"));
            }
        }
        stops
    }

    /// With no key for the chosen backend, the Model dropdown is greyed out
    /// and Tab passes it by, while the key row is in the round. A key brings
    /// the model in.
    #[test]
    fn the_model_is_out_of_reach_until_its_backend_has_a_key() {
        let mut app = blank_app(Tab::Commands);
        let slot = app.form.missing_chat_key().expect("no key yet");
        let stops = pane_stops(&mut app);
        assert!(stops.contains(&slot.key_name()), "{stops:?}");
        assert!(!stops.iter().any(|s| s == "Model"), "{stops:?}");

        app.form.keys.set(slot, "key".into());
        let stops = pane_stops(&mut app);
        assert!(stops.iter().any(|s| s == "Model"), "{stops:?}");
    }

    /// Push-to-command's rows moved to the Commands pane: Recording no longer
    /// reaches them, and Commands shows the hotkey once it is on.
    #[test]
    fn push_to_command_lives_on_the_commands_pane() {
        let has = |tab, name: &str| {
            let mut app = blank_app(tab);
            app.form.cfg.push_to_command = true;
            pane_stops(&mut app).iter().any(|s| s == name)
        };
        for name in ["Push-to-command", "Command hotkey"] {
            assert!(!has(Tab::Recording, name), "{name} on Recording");
            assert!(has(Tab::Commands, name), "{name} on Commands");
        }
    }

    /// "Other…" shows the id field, and an empty id is what Save waits on.
    #[test]
    fn other_shows_the_model_id_field() {
        let mut app = blank_app(Tab::Commands);
        app.form.keys.set(KeySlot::Cerebras, "csk".into());
        assert!(!pane_stops(&mut app).iter().any(|s| s == "Model id"));

        app.form.choose_model(ModelPick::Other);
        assert!(pane_stops(&mut app).iter().any(|s| s == "Model id"));
        assert!(!app.form.can_save());
    }

    /// Every text the window shows a screen reader, as of `out`'s frame.
    fn names(out: &egui::FullOutput) -> Vec<String> {
        out.platform_output
            .accesskit_update
            .iter()
            .flat_map(|u| u.nodes.iter())
            .filter_map(|(_, node)| node.name().map(String::from))
            .collect()
    }

    /// A failure from before an edit doesn't hide why Save is off now.
    #[test]
    fn the_footer_says_what_blocks_save_over_an_older_failure() {
        let ctx = styled_ctx();
        ctx.enable_accesskit();
        let mut app = blank_app(Tab::System);
        app.save_status = Some((false, "Couldn't clear history: locked".into()));
        app.form.cfg.hotkey = "Ctrl+Bakslash".into();
        let blocker = app.form.save_blocker().expect("the hotkey blocks Save");
        frame(&ctx, &mut app, vec![]);
        let shown = names(&frame(&ctx, &mut app, vec![]));
        assert!(shown.iter().any(|n| n == blocker), "{shown:?}");
        assert!(
            !shown.iter().any(|n| n.starts_with("Couldn't")),
            "{shown:?}"
        );
    }

    /// Making the window inert doesn't grey it out: behind the scrim it paints
    /// exactly what it painted before the dialog opened. (`Ui::disable` and
    /// `add_enabled_ui` would fade it.)
    #[test]
    fn a_dialog_leaves_the_window_behind_it_as_it_was() {
        let ctx = styled_ctx();
        let mut app = blank_app(Tab::Recording);
        frame(&ctx, &mut app, vec![]);
        let before = frame(&ctx, &mut app, vec![]).shapes;

        app.dialog = Some(Dialog::ConfirmClear);
        frame(&ctx, &mut app, vec![]);
        let during = frame(&ctx, &mut app, vec![]).shapes;
        // The window's own layer paints first; the scrim and card follow.
        assert!(during.len() > before.len(), "the dialog paints something");
        assert!(
            during[..before.len()] == before[..],
            "the window behind the dialog painted differently"
        );
    }
}
