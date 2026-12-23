// What the window shows: the rail, the pane beside it, and the dialog
// over both. One method per pane, each a column of cards built from
// `controls`; what a pane edits goes straight into the `Form`, which says
// whether Save is on.

use super::controls::{
    badge, callout, card, handler, icon, meter, row, section_heading, stacked_row, Button,
    ButtonKind, Choice,
};
use super::format::{credit, progress_fraction, progress_label, relative_time};
use super::icons::Icon;
use super::state::ModelPick;
use super::theme::*;
use super::{download, Dialog, HotkeyTarget, Pane, Settings, COPIED_FOR};
use crate::config::{
    parse_hex_color, Accent, Activation, ChatBackend, MonitorPolicy, PasteMode, PillBodyStyle,
    Provider,
};
use crate::llm;
use crate::secrets::KeySlot;
use crate::transcribe::{parakeet_download, vocabulary};
use gpui::{
    div, prelude::*, px, AnyElement, Context, Div, FontWeight, MouseButton, SharedString, Window,
};

/// A switch bound to a flag of the form.
macro_rules! switch_for {
    ($self:ident, $window:ident, $cx:ident, $id:literal, $($field:tt)+) => {{
        let on = $self.form.$($field)+;
        $self.switch(
            $id,
            on,
            $window,
            $cx,
            handler(|this, _, cx| {
                this.form.$($field)+ = !this.form.$($field)+;
                cx.notify();
            }),
        )
    }};
}

/// The local model as a row shows it.
struct LocalModel {
    present: bool,
    control: AnyElement,
    /// Why the last download failed.
    error: Option<SharedString>,
}

impl Settings {
    pub(super) fn rail(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let mut nav = div().flex().flex_col().gap(px(2.0));
        for pane in Pane::ALL {
            if let Some(section) = pane.section() {
                nav = nav.child(
                    div()
                        .pt(px(if pane == Pane::ALL[0] { 4.0 } else { 12.0 }))
                        .pb(px(4.0))
                        .px(px(8.0))
                        .child(section_heading(&t, section)),
                );
            }
            let current = pane == self.pane;
            let item = self
                .pressable(
                    format!("nav-{pane:?}"),
                    window,
                    cx,
                    handler(move |this, _, cx| this.go_to(pane, cx)),
                )
                .h(px(30.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .rounded(RADIUS)
                .text_size(TEXT_BODY)
                .when(current, |d| {
                    d.bg(t.accent_soft)
                        .text_color(t.text)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!current, |d| {
                    d.text_color(t.muted)
                        .hover(move |s| s.bg(t.control).text_color(t.text))
                })
                .child(icon(
                    pane.icon(),
                    px(16.0),
                    if current { t.accent } else { t.faint },
                ))
                .child(pane.label());
            nav = nav.child(item);
        }

        div()
            .w(RAIL_W)
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(t.rail)
            .border_r_1()
            .border_color(t.border)
            .px(px(12.0))
            .pt(px(14.0))
            .pb(px(14.0))
            .child(nav)
            .child(div().flex_1())
            .child(
                div()
                    .px(px(8.0))
                    .text_size(TEXT_SMALL)
                    .text_color(t.faint)
                    .child(concat!("Version ", env!("CARGO_PKG_VERSION"))),
            )
    }

    pub(super) fn main(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = self.pane;
        let body = match pane {
            Pane::Recording => self.pane_recording(window, cx),
            Pane::Transcription => self.pane_transcription(window, cx),
            Pane::Replacements => self.pane_replacements(window, cx),
            Pane::Output => self.pane_output(window, cx),
            Pane::Commands => self.pane_commands(window, cx),
            Pane::Pill => self.pane_pill(window, cx),
            Pane::History => self.pane_history(window, cx),
            Pane::System => self.pane_system(window, cx),
        };
        let bar = self.save_bar(window, cx);
        let header = div().flex().flex_col().pb(px(16.0)).child(
            div()
                .text_size(TEXT_TITLE)
                .font_weight(FontWeight::SEMIBOLD)
                .child(pane.label()),
        );
        let column = div()
            .w_full()
            .max_w(CONTENT_MAX_W)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(header)
            .child(body.gap(px(14.0)))
            .child(div().h(px(if bar.is_some() { 12.0 } else { 24.0 })));

        let pane = div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .child(
                div()
                    .id("pane")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    // A column, so the pane is as tall as what's on it and
                    // the overflow is what scrolls.
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(32.0))
                    .pt(px(24.0))
                    .child(column),
            )
            .child(self.scroll_thumb());
        // The save bar sits under the scroll area, not over it, so it never
        // hides a row: the pane gets shorter while the bar is showing.
        div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .child(pane)
            .children(bar.map(|bar| {
                div()
                    .flex_none()
                    // The right inset counts the scroll thumb's 9px, so the
                    // bar lines up with the column above it.
                    .pl(px(32.0))
                    .pr(px(41.0))
                    .pb(px(14.0))
                    .flex()
                    .justify_center()
                    .child(div().w_full().max_w(CONTENT_MAX_W).child(bar))
            }))
    }

    /// A thin bar at the pane's right edge showing where in it you are. GPUI
    /// scrolls a pane without drawing one.
    fn scroll_thumb(&self) -> impl IntoElement {
        let t = self.theme;
        let bounds = self.scroll.bounds();
        let max = self.scroll.max_offset().y;
        let view = bounds.size.height;
        let thumb = (max > px(1.0) && view > px(0.0)).then(|| {
            let total = view + max;
            let h = (view * (view / total)).max(px(32.0));
            let travel = view - h;
            let at = (-self.scroll.offset().y / max).clamp(0.0, 1.0);
            (travel * at, h)
        });
        // In flow beside the pane, not laid over it.
        let (top, h) = thumb.unwrap_or_default();
        div()
            .w(px(9.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .pr(px(3.0))
            .child(div().h(top).flex_none())
            .when(thumb.is_some(), |d| {
                d.child(
                    div()
                        .h(h)
                        .w_full()
                        .flex_none()
                        .rounded(px(3.0))
                        .bg(t.border_strong),
                )
            })
    }

    fn pane_recording(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let errs = self.form.hotkey_errors();
        let cfg = &self.form.cfg;
        let (hotkey, repaste_spec) = (cfg.hotkey.clone(), cfg.repaste_hotkey.clone());
        let activation = cfg.activation;

        let mut keys = vec![row(
            &t,
            "Dictation hotkey",
            "",
            errs.dictate.clone().map(Into::into),
            self.hotkey_field(
                HotkeyTarget::Dictate,
                &hotkey,
                errs.dictate.is_some(),
                window,
                cx,
            ),
        )];
        let choices = Activation::ALL
            .iter()
            .map(|&a| {
                Choice::new(
                    a.label(),
                    a == activation,
                    handler(move |this, _, cx| {
                        this.form.cfg.activation = a;
                        cx.notify();
                    }),
                )
            })
            .collect();
        keys.push(row(
            &t,
            "Activation",
            "",
            None,
            self.segmented("activation", choices, window, cx),
        ));
        // The double-press lock only applies in Hold mode: shown there,
        // rather than as a dead switch under Toggle.
        if activation == Activation::Hold {
            let s = switch_for!(self, window, cx, "double-press", cfg.double_press_lock);
            keys.push(row(
                &t,
                "Double-press to lock",
                "Keeps recording without holding the hotkey.",
                None,
                s,
            ));
        }

        // A device that isn't plugged in now still shows, by name.
        let chosen = self.form.cfg.input_device.clone();
        let shown = chosen.clone().unwrap_or_else(|| "System default".into());
        let mut devices: Vec<Option<String>> = vec![None];
        devices.extend(self.input_devices.iter().cloned().map(Some));
        let choices = devices
            .into_iter()
            .map(|d| {
                let label = d.clone().unwrap_or_else(|| "System default".into());
                let selected = d == chosen;
                Choice::new(
                    label,
                    selected,
                    handler(move |this, _, cx| {
                        this.form.cfg.input_device = d.clone();
                        // A running test follows the choice.
                        if this.mic_test.is_some() {
                            this.start_mic_test(cx);
                        }
                        cx.notify();
                    }),
                )
            })
            .collect();
        let mic = vec![
            row(
                &t,
                "Microphone",
                "",
                None,
                self.select("mic", shown, px(240.0), Some(choices), window, cx),
            ),
            self.mic_test_row(window, cx),
            row(
                &t,
                "Keep the mic open",
                "Catches your first word. Windows shows the mic as in use.",
                None,
                switch_for!(self, window, cx, "pre-roll", cfg.pre_roll),
            ),
        ];

        let mut repaste = vec![row(
            &t,
            "Repaste",
            "Pastes your last transcript again.",
            None,
            switch_for!(self, window, cx, "repaste", cfg.repaste),
        )];
        if self.form.cfg.repaste {
            repaste.push(row(
                &t,
                "Repaste hotkey",
                "",
                errs.repaste.clone().map(Into::into),
                self.hotkey_field(
                    HotkeyTarget::Repaste,
                    &repaste_spec,
                    errs.repaste.is_some(),
                    window,
                    cx,
                ),
            ));
        }

        div()
            .flex()
            .flex_col()
            .child(card(&t, Some("Hotkey"), keys))
            .child(card(&t, Some("Microphone"), mic))
            .child(card(&t, None, repaste))
    }

    /// Speak and watch the meter: the chosen device, heard before dictating.
    fn mic_test_row(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let level = self.mic_level();
        let toggle = self.button(
            Button::new(
                "mic-test",
                if level.is_some() { "Stop" } else { "Test" },
                ButtonKind::Secondary,
            ),
            window,
            cx,
            handler(|this, _, cx| {
                if this.mic_test.take().is_none() {
                    this.start_mic_test(cx);
                }
                cx.notify();
            }),
        );
        let control = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .when_some(level, |d, l| d.child(meter(&t, l)))
            .child(toggle);
        row(
            &t,
            "Test the microphone",
            if level.is_some() {
                "Speak to see the level."
            } else {
                ""
            },
            self.mic_error.clone().map(Into::into),
            control,
        )
    }

    fn pane_transcription(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let provider = self.form.cfg.provider;

        // Three to a row, each a third of the pane's width.
        let mut tiles = Vec::new();
        for p in Provider::ALL {
            let selected = p == provider;
            // Key status, not where the audio goes: the name already says
            // that.
            let status = match KeySlot::of(p) {
                None => "Runs on this PC",
                Some(slot) if self.form.keys.has(slot) => "Key saved",
                Some(_) => "No key",
            };
            let tile = self
                .pressable(
                    format!("provider-{p:?}"),
                    window,
                    cx,
                    handler(move |this, _, cx| {
                        this.form.cfg.provider = p;
                        cx.notify();
                    }),
                )
                .flex_1()
                .min_w(px(0.0))
                // A minimum, not a height, so a wrapped name or caption grows
                // the tile instead of being cut off.
                .min_h(px(54.0))
                .px(px(14.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(2.0))
                .rounded(px(10.0))
                .bg(t.surface)
                .when(!self.keyboard_nav, |d| {
                    d.border_color(if selected { t.accent } else { t.border })
                })
                .when(selected, |d| d.bg(t.accent_soft))
                .hover(move |s| s.border_color(t.border_strong))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(TEXT_BODY)
                                .font_weight(FontWeight::MEDIUM)
                                .child(p.label()),
                        )
                        .when(selected, |d| d.child(icon(Icon::Check, px(16.0), t.accent))),
                )
                .child(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(t.muted)
                        .child(status),
                );
            tiles.push(tile);
        }

        let mut grid = Vec::new();
        let mut tiles = tiles.into_iter().peekable();
        while tiles.peek().is_some() {
            grid.push(div().flex().gap(px(8.0)).children(tiles.by_ref().take(3)));
        }

        let mut rows = Vec::new();
        if let Some(slot) = KeySlot::of(provider) {
            rows.push(row(
                &t,
                slot.key_name(),
                "",
                None,
                self.key_control(slot, window, cx),
            ));
        }
        if provider == Provider::LocalParakeet {
            rows.push(self.parakeet_row(window, cx));
        } else {
            rows.push(self.fallback_row(window, cx));
        }
        if provider == Provider::Reson8 {
            rows.push(row(
                &t,
                "Remove filler words",
                "“Um”, “uh” and similar.",
                None,
                switch_for!(self, window, cx, "fillers", cfg.remove_fillers),
            ));
        }

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(section_heading(&t, "Provider"))
                    .children(grid),
            )
            .child(card(&t, None, rows))
    }

    fn parakeet_row(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let model = self.local_model(ButtonKind::Primary, window, cx);
        row(
            &self.theme,
            "Local model",
            format!(
                "{}. Runs entirely on this PC.",
                parakeet_download::MODEL_NAME
            ),
            model.error,
            model.control,
        )
    }

    /// The fallback's switch, beside the state of the model it needs: on
    /// without the model, it does nothing.
    fn fallback_row(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let model = self.local_model(ButtonKind::Secondary, window, cx);
        let switch = switch_for!(self, window, cx, "fallback", cfg.fallback_to_local);
        row(
            &self.theme,
            "Fall back to the local model",
            if model.present {
                ""
            } else {
                "Needs the local model downloaded."
            },
            model.error,
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(model.control)
                .child(switch),
        )
    }

    /// The local model's state: installed, downloading, or a button of `kind`
    /// to download it.
    fn local_model(
        &mut self,
        kind: ButtonKind,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> LocalModel {
        let t = self.theme;
        let (present, running, progress, error) = {
            let s = download::lock(&self.download);
            let failed = match &s.finished {
                Some(Err(msg)) => Some(SharedString::from(msg.clone())),
                _ => None,
            };
            (s.model_present, s.running, s.progress.clone(), failed)
        };
        let control: AnyElement = if present && !running {
            badge(
                t.success,
                t.success.opacity(0.14),
                format!("Installed · {}", parakeet_download::MODEL_APPROX_SIZE),
            )
            .into_any_element()
        } else if running {
            let (label, fraction) = progress
                .as_ref()
                .map(|p| (progress_label(p), progress_fraction(p)))
                .unwrap_or_else(|| ("Starting download…".into(), 0.0));
            super::controls::progress(&t, fraction, label).into_any_element()
        } else {
            self.button(
                Button::new(
                    "download",
                    format!("Download · {}", parakeet_download::MODEL_APPROX_SIZE),
                    kind,
                )
                .icon(Icon::Download),
                window,
                cx,
                handler(|this, _, cx| this.start_download(cx)),
            )
        };
        LocalModel {
            present,
            control,
            error,
        }
    }

    fn pane_replacements(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let mut rules: Vec<AnyElement> = Vec::new();
        for i in 0..self.rules.len() {
            rules.push(self.rule_row(i, window, cx));
        }
        let add = self.button(
            Button::new("add-rule", "Add rule", ButtonKind::Secondary).icon(Icon::Plus),
            window,
            cx,
            handler(|this, window, cx| this.add_rule(window, cx)),
        );
        let rules_body = if rules.is_empty() {
            div()
                .px(px(14.0))
                .py(px(14.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(TEXT_CAPTION)
                        .text_color(t.muted)
                        .child("No rules yet. Add one to fix a word that keeps coming out wrong."),
                )
                .child(add)
                .into_any_element()
        } else {
            rules.push(
                div()
                    .flex()
                    .px(px(14.0))
                    .py(px(9.0))
                    .child(add)
                    .into_any_element(),
            );
            div()
                .children(rules_card_rows(&t, rules))
                .into_any_element()
        };

        let vocab = self.vocabulary_card(window, cx);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(section_heading(&t, "Rules"))
                    .child(
                        div()
                            .px(px(4.0))
                            .text_size(TEXT_CAPTION)
                            .text_color(t.muted)
                            .child("Rules run in order, each on the previous one’s result."),
                    )
                    .child(
                        div()
                            .rounded(CARD_RADIUS)
                            .bg(t.surface)
                            .border_1()
                            .border_color(t.border)
                            .overflow_hidden()
                            .child(rules_body),
                    ),
            )
            .child(vocab)
    }

    fn rule_row(&mut self, i: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let key = self.rules[i].key;
        let (from, to) = (self.rules[i].from.clone(), self.rules[i].to.clone());
        let rule = self.form.cfg.replacements[i].clone();
        let enabled = self.switch(
            format!("rule-{key}-on"),
            rule.enabled,
            window,
            cx,
            handler(move |this, _, cx| {
                if let Some(i) = this.rules.iter().position(|r| r.key == key) {
                    let r = &mut this.form.cfg.replacements[i];
                    r.enabled = !r.enabled;
                    cx.notify();
                }
            }),
        );
        let remove = self.icon_button(
            format!("rule-{key}-remove"),
            Icon::Trash,
            window,
            cx,
            handler(move |this, _, cx| this.remove_rule(key, cx)),
        );
        let flag = |this: &mut Settings,
                    name: &'static str,
                    on: bool,
                    set: fn(&mut crate::config::Replacement),
                    window: &Window,
                    cx: &mut Context<Settings>| {
            let t = this.theme;
            this.pressable(
                format!("rule-{key}-{name}"),
                window,
                cx,
                handler(move |this, _, cx| {
                    if let Some(i) = this.rules.iter().position(|r| r.key == key) {
                        set(&mut this.form.cfg.replacements[i]);
                        cx.notify();
                    }
                }),
            )
            .h(px(24.0))
            .px(px(9.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .rounded(px(999.0))
            .text_size(TEXT_SMALL)
            .when(on, |d| d.bg(t.accent_soft).text_color(t.accent))
            .when(!on, |d| {
                d.bg(t.control)
                    .text_color(t.muted)
                    .hover(move |s| s.text_color(t.text))
            })
            .when(on, |d| d.child(icon(Icon::Check, px(12.0), t.accent)))
            .child(name)
        };
        let whole = flag(
            self,
            "Whole word",
            rule.whole_word,
            |r| r.whole_word = !r.whole_word,
            window,
            cx,
        );
        let case = flag(
            self,
            "Match case",
            rule.case_sensitive,
            |r| r.case_sensitive = !r.case_sensitive,
            window,
            cx,
        );
        div()
            .px(px(14.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .when(!rule.enabled, |d| d.opacity(0.6))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(enabled)
                    .child(div().flex_1().min_w(px(0.0)).child(from))
                    .child(icon(Icon::Arrow, px(16.0), t.faint))
                    .child(div().flex_1().min_w(px(0.0)).child(to))
                    .child(remove),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .pl(px(50.0))
                    .child(whole)
                    .child(case),
            )
            .into_any_element()
    }

    fn vocabulary_card(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let terms = self.form.cfg.vocabulary.clone();
        let count = self.form.vocabulary_count();
        let mut chips = div().flex().flex_wrap().gap(px(6.0));
        // The terms sent, picked as `vocabulary::unique_terms` picks them.
        let mut sent: Vec<&str> = Vec::new();
        for (i, term) in terms.iter().enumerate() {
            // Past the limit, or a repeat, a term still shows, dimmed: it's
            // kept, not used.
            let trimmed = term.trim();
            let used = !trimmed.is_empty()
                && !sent.contains(&trimmed)
                && sent.len() < vocabulary::MAX_TERMS;
            if used {
                sent.push(trimmed);
            }
            let remove = self
                .pressable(
                    format!("term-{i}-remove"),
                    window,
                    cx,
                    handler(move |this, _, cx| {
                        this.form.remove_term(i);
                        cx.notify();
                    }),
                )
                .size(px(18.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(999.0))
                .hover(move |s| s.bg(t.control_hover))
                .child(icon(Icon::Close, px(11.0), t.muted));
            let chip = div()
                .id(SharedString::from(format!("term-{i}")))
                .h(px(28.0))
                .pl(px(10.0))
                .pr(px(4.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(999.0))
                .bg(t.control)
                .border_1()
                .border_color(t.border)
                .when(!used, |d| d.opacity(0.45))
                .text_size(TEXT_CAPTION)
                .on_drag(DraggedTerm(i, term.clone(), t), |drag, _, _, cx| {
                    cx.new(|_| drag.clone())
                })
                .drag_over::<DraggedTerm>(move |s, _, _, _| s.border_color(t.accent))
                .on_drop(cx.listener(move |this, drag: &DraggedTerm, _, cx| {
                    this.form.move_term(drag.0, i);
                    cx.notify();
                }))
                .cursor_grab()
                .child(term.clone())
                .child(remove);
            chips = chips.child(chip);
        }
        let add_term = {
            let input = self.vocab_add.clone();
            handler(move |this, _, cx| {
                let term = input.read(cx).text().to_string();
                this.form.add_terms([term]);
                input.update(cx, |i, cx| i.set_text("", cx));
                cx.notify();
            })
        };
        let add = self.button(
            Button::new("add-term", "Add", ButtonKind::Secondary).icon(Icon::Plus),
            window,
            cx,
            add_term,
        );
        let status = match count.caption() {
            Some(caption) => div().text_color(t.danger).child(caption),
            None => div().child(format!("{} of {} used", count.used, vocabulary::MAX_TERMS)),
        };
        card(
            &t,
            Some("Custom vocabulary"),
            [stacked_row(
                &t,
                "Words your provider should know",
                format!(
                    "Only the first {} are used; drag the important ones to the front. The \
                     local model ignores this list.",
                    vocabulary::MAX_TERMS
                ),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .when(!terms.is_empty(), |d| d.child(chips))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().child(self.vocab_add.clone()))
                            .child(add),
                    )
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(t.faint)
                            .child(status),
                    ),
            )],
        )
    }

    fn pane_output(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let mode = self.form.cfg.paste_mode;
        let choices = PasteMode::ALL
            .iter()
            .map(|&m| {
                let label = match m {
                    PasteMode::Clipboard => "Paste",
                    PasteMode::Unicode => "Type",
                };
                Choice::new(
                    label,
                    m == mode,
                    handler(move |this, _, cx| {
                        this.form.cfg.paste_mode = m;
                        cx.notify();
                    }),
                )
            })
            .collect();
        let caption = match mode {
            PasteMode::Clipboard => "Pastes with Ctrl+V.",
            PasteMode::Unicode => "Enters the text as keystrokes, for apps that ignore Ctrl+V.",
        };
        let delivery = vec![
            row(
                &t,
                "Paste mode",
                caption,
                None,
                self.segmented("paste-mode", choices, window, cx),
            ),
            row(
                &t,
                "Restore clipboard",
                "",
                None,
                switch_for!(self, window, cx, "restore-clipboard", cfg.restore_clipboard),
            ),
        ];
        let text = vec![
            row(
                &t,
                "Add a space after each transcript",
                "",
                None,
                switch_for!(
                    self,
                    window,
                    cx,
                    "trailing-space",
                    cfg.append_trailing_space
                ),
            ),
            row(
                &t,
                "Voice commands",
                "Say “new line”, “scratch that” or “all caps” to format the text.",
                None,
                switch_for!(self, window, cx, "voice-commands", cfg.voice_commands),
            ),
        ];
        div()
            .flex()
            .flex_col()
            .child(card(&t, Some("Delivery"), delivery))
            .child(card(&t, Some("Text"), text))
    }

    /// Push-to-command, and the **Chat backend** that answers it.
    ///
    /// The backend's rows show with push-to-command off too: they are a
    /// choice to make before turning it on, not a setting it switches on.
    /// The key row is the chosen backend's. It sits above the model, which
    /// is greyed out until there is a key to ask it with.
    fn pane_commands(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let errs = self.form.hotkey_errors();
        let mut top = vec![row(
            &t,
            "Push-to-command",
            "Speak an instruction; the AI’s answer is pasted.",
            None,
            switch_for!(self, window, cx, "push-to-command", cfg.push_to_command),
        )];
        if self.form.cfg.push_to_command {
            let spec = self.form.cfg.command_hotkey.clone();
            top.push(row(
                &t,
                "Command hotkey",
                "",
                errs.command.clone().map(Into::into),
                self.hotkey_field(
                    HotkeyTarget::Command,
                    &spec,
                    errs.command.is_some(),
                    window,
                    cx,
                ),
            ));
        }

        let chat = self.form.chat();
        let missing = self.form.missing_chat_key();
        let choices = ChatBackend::ALL
            .iter()
            .map(|&b| {
                Choice::new(
                    b.label(),
                    b == chat.backend,
                    handler(move |this, _, cx| {
                        this.form.choose_backend(b);
                        this.sync_model_field(cx);
                        cx.notify();
                    }),
                )
            })
            .collect();
        let mut backend = vec![row(
            &t,
            "Chat backend",
            "",
            None,
            self.segmented("chat-backend", choices, window, cx),
        )];
        let slot = KeySlot::from(chat.backend);
        backend.push(row(
            &t,
            slot.key_name(),
            "",
            None,
            self.key_control(slot, window, cx),
        ));

        let pick = self.form.model_pick();
        let enabled = missing.is_none();
        let mut models: Vec<(ModelPick, String)> = llm::models(chat.backend)
            .map(|m| (ModelPick::Listed(m.id), m.id.to_string()))
            .collect();
        models.push((ModelPick::Other, "Other…".into()));
        let shown = models
            .iter()
            .find(|(p, _)| *p == pick)
            .map_or(String::new(), |(_, l)| l.clone());
        let choices = enabled.then(|| {
            models
                .into_iter()
                .map(|(p, label)| {
                    Choice::new(
                        label,
                        p == pick,
                        handler(move |this, _, cx| {
                            this.form.choose_model(p);
                            this.sync_model_field(cx);
                            cx.notify();
                        }),
                    )
                })
                .collect()
        });
        backend.push(row(
            &t,
            "Model",
            "",
            None,
            self.select("chat-model", shown, px(260.0), choices, window, cx),
        ));
        if enabled && pick == ModelPick::Other {
            let error = self.form.model_error().map(SharedString::from);
            backend.push(row(
                &t,
                "Model id",
                "",
                error,
                div().w(px(260.0)).child(self.model_id.clone()),
            ));
        }

        let mut pane = div()
            .flex()
            .flex_col()
            .child(card(&t, None, top))
            .child(card(&t, Some("Answered by"), backend));
        if let Some(slot) = missing {
            pane = pane.child(callout(
                &t,
                Icon::Key,
                format!(
                    "Choosing a model needs a {} API key. Add one above.",
                    slot.label()
                ),
            ));
        }
        if self.form.model_is_unlisted() {
            pane = pane.child(callout(
                &t,
                Icon::Alert,
                "An unlisted model is sent as typed, without the settings that keep its \
                 reasoning out of the answer.",
            ));
        }
        pane
    }

    /// The model id field shows the id typed for "Other…", which choosing a
    /// model can reset.
    fn sync_model_field(&mut self, cx: &mut Context<Self>) {
        let mut id = String::new();
        self.form.edit_other_model(|m| id = m.clone());
        self.model_id.update(cx, |i, cx| i.set_text(&id, cx));
    }

    /// Fullscreen suppression (#45) deliberately has no row: getting out of
    /// the way of a game is not a preference.
    fn pane_pill(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let mut look = vec![row(
            &t,
            "Keep the pill on screen",
            "Off, it shows only while you dictate.",
            None,
            switch_for!(self, window, cx, "resident", cfg.pill.resident),
        )];
        // Gated on residency, where the display rows are deliberately not:
        // the button bar only ever appears on hover, and there is nothing to
        // hover with the pill off.
        if self.form.cfg.pill.resident {
            let unified = self.form.cfg.pill.body_style == PillBodyStyle::Unified;
            let s = self.switch(
                "unified",
                unified,
                window,
                cx,
                handler(|this, _, cx| {
                    let style = &mut this.form.cfg.pill.body_style;
                    *style = match style {
                        PillBodyStyle::Unified => PillBodyStyle::Islands,
                        PillBodyStyle::Islands => PillBodyStyle::Unified,
                    };
                    cx.notify();
                }),
            );
            look.push(row(&t, "Join the buttons into one bar", "", None, s));
        }

        // Not gated on residency: the same policy places the session-only
        // pill, so hiding it would hide a setting still in force.
        // A pin is stored as the EDID-derived device path, never a GDI slot
        // like DISPLAY1, which is reassigned on replug. A pinned display that
        // isn't connected says so, and the pill falls back to the primary.
        let policy = self.form.cfg.pill.monitor;
        let pinned = self.form.cfg.pill.monitor_pinned_path.clone();
        let mut choices: Vec<Choice> = MonitorPolicy::ALL
            .iter()
            .filter(|&&p| p != MonitorPolicy::Pinned)
            .map(|&p| {
                Choice::new(
                    p.label(),
                    p == policy,
                    handler(move |this, _, cx| {
                        this.form.cfg.pill.monitor = p;
                        cx.notify();
                    }),
                )
            })
            .collect();
        choices.extend(self.displays.iter().map(|(path, label)| {
            let path = path.clone();
            let selected = policy == MonitorPolicy::Pinned && pinned.as_ref() == Some(&path);
            Choice::new(
                label.clone(),
                selected,
                handler(move |this, _, cx| {
                    this.form.cfg.pill.monitor = MonitorPolicy::Pinned;
                    this.form.cfg.pill.monitor_pinned_path = Some(path.clone());
                    cx.notify();
                }),
            )
        }));
        let shown = if policy != MonitorPolicy::Pinned {
            policy.label().to_string()
        } else {
            match self
                .displays
                .iter()
                .find(|(p, _)| Some(p) == pinned.as_ref())
            {
                Some((_, label)) => label.clone(),
                None if pinned.is_some() => "Display not connected".to_string(),
                None => "Choose a display…".to_string(),
            }
        };
        let place = vec![row(
            &t,
            "Display",
            "",
            None,
            self.select("pill-monitor", shown, px(220.0), Some(choices), window, cx),
        )];

        div()
            .flex()
            .flex_col()
            .child(card(&t, Some("Appearance"), look))
            .child(card(&t, Some("Placement"), place))
    }

    fn pane_history(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let count = self.history.len();
        let summary = match count {
            0 => "No transcripts yet".to_string(),
            1 => "1 transcript".to_string(),
            n => format!("{n} transcripts, newest first"),
        };
        let refresh = self.button(
            Button::new("history-refresh", "Refresh", ButtonKind::Ghost).icon(Icon::Refresh),
            window,
            cx,
            handler(|this, _, cx| this.refresh_history(cx)),
        );
        let clear = (count > 0).then(|| {
            self.button(
                Button::new("history-clear", "Clear history", ButtonKind::Ghost).icon(Icon::Trash),
                window,
                cx,
                handler(|this, _, cx| this.open_dialog(Dialog::ConfirmClear, cx)),
            )
        });
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .text_size(TEXT_CAPTION)
                    .text_color(t.muted)
                    .child(summary),
            )
            .children(clear)
            .child(refresh);

        if count == 0 {
            return div().flex().flex_col().child(toolbar).child(
                div()
                    .px(px(24.0))
                    .py(px(40.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .rounded(CARD_RADIUS)
                    .border_1()
                    .border_dashed()
                    .border_color(t.border_strong)
                    .child(icon(Icon::Clock, px(28.0), t.faint))
                    .child(
                        div()
                            .max_w(px(380.0))
                            .text_center()
                            .text_size(TEXT_CAPTION)
                            .text_color(t.muted)
                            .child(
                                "Every transcript is saved here, even if its paste goes astray. \
                                 Copy one to get it back.",
                            ),
                    ),
            );
        }

        let search = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(icon(Icon::Search, px(16.0), t.faint))
            .child(div().flex_1().child(self.history_search.clone()));

        let needle = self.history_search.read(cx).text().trim().to_lowercase();
        let now = crate::history::now_unix();
        let entries: Vec<_> = self
            .history
            .iter()
            .rev()
            .filter(|e| {
                needle.is_empty()
                    || e.text.to_lowercase().contains(&needle)
                    || credit(&e.provider).to_lowercase().contains(&needle)
            })
            .cloned()
            .collect();
        let mut list: Vec<AnyElement> = Vec::new();
        for (n, entry) in entries.iter().enumerate() {
            let copied = self
                .copied
                .is_some_and(|(ts, at)| ts == entry.ts && at.elapsed() < COPIED_FOR);
            let e = entry.clone();
            let copy = self.button(
                Button::new(
                    format!("copy-{n}-{}", entry.ts),
                    if copied { "Copied" } else { "Copy" },
                    ButtonKind::Ghost,
                )
                .icon(if copied { Icon::Check } else { Icon::Copy }),
                window,
                cx,
                handler(move |this, _, cx| this.copy_transcript(&e, cx)),
            );
            list.push(
                div()
                    .px(px(14.0))
                    .py(px(9.0))
                    .flex()
                    .items_start()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(TEXT_BODY)
                                    .line_height(px(19.0))
                                    .child(entry.text.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.0))
                                    .text_size(TEXT_SMALL)
                                    .text_color(t.faint)
                                    .child(relative_time(now, entry.ts))
                                    .child("·")
                                    .child(credit(&entry.provider).to_string()),
                            ),
                    )
                    .child(copy)
                    .into_any_element(),
            );
        }
        let list = if list.is_empty() {
            div()
                .px(px(14.0))
                .py(px(14.0))
                .text_size(TEXT_CAPTION)
                .text_color(t.muted)
                .child("No transcripts match your search.")
        } else {
            div().children(rules_card_rows(&t, list))
        };
        div().flex().flex_col().child(toolbar).child(search).child(
            div()
                .rounded(CARD_RADIUS)
                .bg(t.surface)
                .border_1()
                .border_color(t.border)
                .overflow_hidden()
                .child(list),
        )
    }

    fn pane_system(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let start = vec![row(
            &t,
            "Start with Windows",
            "",
            None,
            switch_for!(self, window, cx, "autostart", autostart_enabled),
        )];
        let current = self.form.cfg.accent;
        let choices = Accent::ALL
            .iter()
            .map(|&a| {
                Choice::new(
                    a.label(),
                    a == current,
                    handler(move |this, _, cx| {
                        this.form.cfg.accent = a;
                        cx.notify();
                    }),
                )
            })
            .collect();
        let mut appearance = vec![row(
            &t,
            "Accent",
            "",
            None,
            self.segmented("accent", choices, window, cx),
        )];
        if current == Accent::Custom {
            let error = self.form.accent_error().map(SharedString::from);
            appearance.push(row(
                &t,
                "Colour",
                "",
                error,
                self.accent_control(window, cx),
            ));
        }
        div()
            .flex()
            .flex_col()
            .child(card(&t, Some("Startup"), start))
            .child(card(&t, Some("Appearance"), appearance))
    }

    /// The presets, then the colour itself: a swatch of it and its hex.
    fn accent_control(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let current = parse_hex_color(&self.form.cfg.accent_color);
        let mut presets = div().flex().gap(px(4.0));
        for color in ACCENT_PRESETS {
            let preset = self
                .pressable(
                    format!("accent-{color:06x}"),
                    window,
                    cx,
                    handler(move |this, _, cx| {
                        let hex = format!("#{color:06x}");
                        this.accent_color.update(cx, |i, cx| i.set_text(&hex, cx));
                        this.form.cfg.accent_color = hex;
                        cx.notify();
                    }),
                )
                .size(px(22.0))
                .p(px(2.0))
                .rounded(px(11.0))
                .map(|d| {
                    if current == Some(color) {
                        d.border_color(t.text)
                    } else {
                        d.hover(move |s| s.border_color(t.border_strong))
                    }
                })
                .child(div().size_full().rounded(px(8.0)).bg(swatch(color)));
            presets = presets.child(preset);
        }
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(presets)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .size(CONTROL_H)
                            .rounded(RADIUS)
                            .border_1()
                            .border_color(t.border_strong)
                            // Empty while the text isn't a colour.
                            .when_some(current, |d, c| d.bg(swatch(c))),
                    )
                    .child(div().w(px(96.0)).child(self.accent_color.clone())),
            )
            .into_any_element()
    }

    // ---- dialogs ------------------------------------------------------------

    pub(super) fn dialog_layer(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.dialog.as_ref()?;
        self.building_dialog = true;
        let content = match self.dialog.as_ref()? {
            Dialog::Key { .. } => self.key_dialog(window, cx),
            Dialog::ConfirmClear => self.confirm_clear_dialog(window, cx),
            Dialog::UnsavedPrompt => self.unsaved_dialog(window, cx),
        };
        self.building_dialog = false;
        let t = self.theme;
        Some(
            div()
                .id("scrim")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(t.scrim)
                .occlude()
                // A press on the scrim backs out, as Cancel and Esc do.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                )
                .child(
                    div()
                        .id("dialog")
                        .w(px(440.0))
                        .p(px(24.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .rounded(px(14.0))
                        .bg(if t.dark { t.control } else { t.surface })
                        .border_1()
                        .border_color(t.border_strong)
                        .shadow_2xl()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(content),
                )
                .into_any_element(),
        )
    }

    fn dialog_text(&self, title: impl Into<SharedString>, message: impl Into<SharedString>) -> Div {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(TEXT_HEADING)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.into()),
            )
            .child(
                div()
                    .text_size(TEXT_CAPTION)
                    .line_height(px(18.0))
                    .text_color(t.muted)
                    .child(message.into()),
            )
    }

    fn key_dialog(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dialog::Key {
            slot,
            field,
            reveal,
        }) = &self.dialog
        else {
            return div().into_any_element();
        };
        let (slot, field, reveal) = (*slot, field.clone(), *reveal);
        let configured = self.form.keys.has(slot);
        let message = if configured {
            "A key is already saved. Enter a new one to replace it."
        } else {
            "Paste your API key. It’s stored in Windows Credential Manager."
        };
        let typed = field.read(cx).text().to_string();
        let show = self.button(
            Button::new(
                "key-reveal",
                if reveal { "Hide" } else { "Show" },
                ButtonKind::Secondary,
            ),
            window,
            cx,
            handler(|this, _, cx| {
                if let Some(Dialog::Key { reveal, .. }) = &mut this.dialog {
                    *reveal = !*reveal;
                }
                cx.notify();
            }),
        );
        let remove = configured.then(|| {
            self.button(
                Button::new("key-remove", "Remove key", ButtonKind::Ghost).icon(Icon::Trash),
                window,
                cx,
                handler(move |this, window, cx| {
                    this.form.keys.set(slot, String::new());
                    this.close_dialog(window, cx);
                }),
            )
        });
        let cancel = self.button(
            Button::new("key-cancel", "Cancel", ButtonKind::Secondary),
            window,
            cx,
            handler(|this, window, cx| this.close_dialog(window, cx)),
        );
        let save = self.button(
            Button::new("key-save", "Save key", ButtonKind::Primary)
                .enabled(!typed.trim().is_empty()),
            window,
            cx,
            handler(move |this, window, cx| this.set_key(slot, &typed, window, cx)),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(self.dialog_text(slot.key_name(), message))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(div().flex_1().child(field))
                    .child(show),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(remove)
                    .child(div().flex_1())
                    .child(cancel)
                    .child(save),
            )
            .into_any_element()
    }

    /// The wipe runs only on an explicit Clear.
    fn confirm_clear_dialog(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let message = match self.history.len() {
            1 => "This deletes the saved transcript. It can’t be undone.".to_string(),
            n => format!("This deletes all {n} saved transcripts. It can’t be undone."),
        };
        let cancel = self.button(
            Button::new("clear-cancel", "Cancel", ButtonKind::Secondary),
            window,
            cx,
            handler(|this, window, cx| this.close_dialog(window, cx)),
        );
        let clear = self.button(
            Button::new("clear-confirm", "Clear history", ButtonKind::Danger).icon(Icon::Trash),
            window,
            cx,
            handler(|this, window, cx| {
                this.clear_history(cx);
                this.close_dialog(window, cx);
            }),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(22.0))
            .child(self.dialog_text("Clear history?", message))
            .child(dialog_buttons([cancel, clear]))
            .into_any_element()
    }

    /// On the way out: save and close, discard and close, or stay. The
    /// scrim, Cancel and Esc all stay. Save is off for the reason the save
    /// bar's is, and the message says so.
    fn unsaved_dialog(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let can_save = self.form.can_save();
        let message = match self.form.save_blocker() {
            Some(blocker) => format!("{blocker} Discard closes without saving."),
            None => "If you don’t save, your changes will be lost.".to_string(),
        };
        let cancel = self.button(
            Button::new("unsaved-cancel", "Cancel", ButtonKind::Ghost),
            window,
            cx,
            handler(|this, window, cx| this.close_dialog(window, cx)),
        );
        let discard = self.button(
            Button::new("unsaved-discard", "Don’t save", ButtonKind::Secondary),
            window,
            cx,
            handler(|this, window, cx| {
                this.close_confirmed = true;
                this.dialog = None;
                this.request_close(window, cx);
            }),
        );
        let save = self.button(
            Button::new("unsaved-save", "Save and close", ButtonKind::Primary).enabled(can_save),
            window,
            cx,
            handler(|this, window, cx| {
                this.save(cx);
                // A failed save stays open with the save bar saying why,
                // rather than closing on edits that never reached disk.
                if !this.form.is_dirty() {
                    this.close_confirmed = true;
                    this.dialog = None;
                    this.request_close(window, cx);
                } else {
                    this.close_dialog(window, cx);
                }
            }),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(22.0))
            .child(self.dialog_text("Save changes before closing?", message))
            .child(dialog_buttons([cancel, discard, save]))
            .into_any_element()
    }
}

/// A term being dragged to a new place in the vocabulary, drawn under the
/// pointer as a chip.
#[derive(Clone)]
struct DraggedTerm(usize, String, Theme);

impl Render for DraggedTerm {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.2;
        div()
            .h(px(28.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .rounded(px(999.0))
            .bg(t.raised)
            .border_1()
            .border_color(t.accent)
            .shadow_lg()
            .font_family(FONT)
            .text_size(TEXT_CAPTION)
            .text_color(t.text)
            .child(self.1.clone())
    }
}

fn dialog_buttons<const N: usize>(buttons: [AnyElement; N]) -> impl IntoElement {
    div().flex().justify_end().gap(px(8.0)).children(buttons)
}

/// Rows stacked in a card, each parted from the one above by a hairline.
fn rules_card_rows(t: &Theme, rows: Vec<AnyElement>) -> Vec<AnyElement> {
    rows.into_iter()
        .enumerate()
        .map(|(i, r)| {
            div()
                .when(i > 0, |d| d.border_t_1().border_color(t.border))
                .child(r)
                .into_any_element()
        })
        .collect()
}
