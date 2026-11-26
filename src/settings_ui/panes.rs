// What the window shows: the rail, the pane beside it, and the dialog
// over both. One method per pane, each a column of cards built from
// `controls`; what a pane edits goes straight into the `Form`, which says
// whether Save is on.

use super::controls::{
    badge, callout, card, handler, icon, row, section_heading, stacked_row, Button, ButtonKind,
    Choice,
};
use super::format::{progress_fraction, progress_label, relative_time};
use super::icons::Icon;
use super::state::{chat_key_slots, ModelPick};
use super::theme::*;
use super::{download, Dialog, HotkeyTarget, Pane, Settings, COPIED_FOR};
use crate::config::{Activation, ChatBackend, MonitorPolicy, PasteMode, PillBodyStyle, Provider};
use crate::llm;
use crate::secrets::KeySlot;
use crate::transcribe::{parakeet_download, vocabulary};
use gpui::{
    div, img, prelude::*, px, AnyElement, Context, Div, FontWeight, MouseButton, SharedString,
    Window,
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

impl Settings {
    pub(super) fn rail(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let mut nav = div().flex().flex_col().gap(px(2.0));
        for pane in Pane::ALL {
            if let Some(section) = pane.section() {
                nav = nav.child(
                    div()
                        .pt(px(if pane == Pane::ALL[0] { 4.0 } else { 18.0 }))
                        .pb(px(6.0))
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
                .h(px(34.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .rounded(RADIUS)
                .text_size(px(13.0))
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
            .pt(px(18.0))
            .pb(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(8.0))
                    .pb(px(16.0))
                    .child(img(self.mark.clone()).size(px(30.0)).flex_none())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Draft"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.faint)
                                    .child("Settings"),
                            ),
                    ),
            )
            .child(nav)
            .child(div().flex_1())
            .child(
                div()
                    .px(px(8.0))
                    .text_size(px(11.0))
                    .text_color(t.faint)
                    .child(concat!("Version ", env!("CARGO_PKG_VERSION"))),
            )
    }

    pub(super) fn main(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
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
        let header = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pb(px(24.0))
            .child(
                div()
                    .text_size(px(24.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(pane.label()),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(t.muted)
                    .child(pane.subtitle()),
            );
        let column = div()
            .w_full()
            .max_w(CONTENT_MAX_W)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(header)
            .child(body.gap(px(22.0)))
            // Room under the last card, so the save bar never covers it.
            .child(div().h(px(if bar.is_some() { 96.0 } else { 32.0 })));

        let pane = div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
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
                    .px(px(40.0))
                    .pt(px(36.0))
                    .child(column),
            )
            .child(self.scroll_thumb());
        div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .relative()
            .child(pane)
            .children(bar.map(|bar| {
                div()
                    .absolute()
                    .bottom(px(18.0))
                    .left(px(40.0))
                    .right(px(40.0))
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
        let max = self.scroll.max_offset().height;
        let view = bounds.size.height;
        let thumb = (max > px(1.0) && view > px(0.0)).then(|| {
            let total = view + max;
            let h = (view * (view / total)).max(px(32.0));
            let travel = view - h;
            let at = (-self.scroll.offset().y / max).clamp(0.0, 1.0);
            (travel * at, h)
        });
        // Laid out in flow, as a spacer and the thumb under it, beside the
        // pane rather than over it.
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
            "Hold it, or press it, to start dictating.",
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
        let caption = match activation {
            Activation::Hold => "Records while the hotkey is held down.",
            Activation::Toggle => "Press once to start, and again to stop.",
        };
        keys.push(row(
            &t,
            "Activation",
            caption,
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
                "Press the hotkey twice quickly to keep recording without holding it.",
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
                        cx.notify();
                    }),
                )
            })
            .collect();
        let mic = vec![
            row(
                &t,
                "Microphone",
                "The input device Draft records from.",
                None,
                self.select("mic", shown, px(240.0), Some(choices), window, cx),
            ),
            row(
                &t,
                "Keep the mic open",
                "Catches the moment before you press the hotkey, so your first word isn't \
                 clipped. Windows shows the microphone as in use the whole time Draft runs.",
                None,
                switch_for!(self, window, cx, "pre-roll", cfg.pre_roll),
            ),
        ];

        let mut repaste = vec![row(
            &t,
            "Repaste",
            "A hotkey that pastes your last transcript again, for when it landed in the \
             wrong window.",
            None,
            switch_for!(self, window, cx, "repaste", cfg.repaste),
        )];
        if self.form.cfg.repaste {
            repaste.push(row(
                &t,
                "Repaste hotkey",
                "The shortcut that pastes it again.",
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
            .child(card(&t, Some("Repaste"), repaste))
    }

    fn pane_transcription(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let provider = self.form.cfg.provider;

        // Three to a row, each a third of the pane's width.
        let mut tiles = Vec::new();
        for p in Provider::ALL {
            let selected = p == provider;
            let local = p == Provider::LocalParakeet;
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
                .h(px(68.0))
                .px(px(14.0))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(4.0))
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
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .child(p.label()),
                        )
                        .when(selected, |d| d.child(icon(Icon::Check, px(16.0), t.accent))),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(t.muted)
                        .child(if local {
                            "Runs on this PC"
                        } else {
                            "Sends audio to the cloud"
                        }),
                );
            tiles.push(tile);
        }

        let mut grid = Vec::new();
        let mut tiles = tiles.into_iter().peekable();
        while tiles.peek().is_some() {
            grid.push(div().flex().gap(px(10.0)).children(tiles.by_ref().take(3)));
        }

        let mut rows = Vec::new();
        if let Some(slot) = KeySlot::of(provider) {
            rows.push(row(
                &t,
                format!("{} API key", slot.label()),
                "Your key for this Provider, kept in Windows Credential Manager.",
                None,
                self.key_control(slot, window, cx),
            ));
        }
        if provider == Provider::LocalParakeet {
            rows.push(self.parakeet_row(window, cx));
        } else {
            rows.push(row(
                &t,
                "Fall back to the local model",
                "If the Provider fails, transcribe on this PC instead, so the dictation isn't \
                 lost. Needs the local model, which you can download by choosing Local.",
                None,
                switch_for!(self, window, cx, "fallback", cfg.fallback_to_local),
            ));
        }
        if provider == Provider::Reson8 {
            rows.push(row(
                &t,
                "Remove filler words",
                "Leave out \"um\", \"uh\" and similar. Off keeps every word you said.",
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
            .child(card(&t, Some(provider.label()), rows))
    }

    fn parakeet_row(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let (present, running, progress, failed) = {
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
                    ButtonKind::Primary,
                )
                .icon(Icon::Download),
                window,
                cx,
                handler(|this, _, cx| this.start_download(cx)),
            )
        };
        row(
            &t,
            "Local model",
            format!(
                "{}. Runs entirely on this PC.",
                parakeet_download::MODEL_NAME
            ),
            failed,
            control,
        )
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
                .px(px(18.0))
                .py(px(22.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(t.muted)
                        .child("No rules yet. Add one to fix a word that keeps coming out wrong."),
                )
                .child(add)
                .into_any_element()
        } else {
            rules.push(
                div()
                    .flex()
                    .px(px(18.0))
                    .py(px(12.0))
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
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .child(
                                "Rules run in order on every transcript, each on the previous \
                                 rule's result.",
                            ),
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
            .text_size(px(11.5))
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
            .px(px(18.0))
            .py(px(14.0))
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
                    .child(icon(Icon::Swap, px(16.0), t.faint))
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
        for (i, term) in terms.iter().enumerate() {
            // Past the limit a term still shows, dimmed: it's kept, not used.
            let used = i < vocabulary::MAX_TERMS;
            let remove = self
                .pressable(
                    format!("term-{i}-remove"),
                    window,
                    cx,
                    handler(move |this, _, cx| {
                        this.remove_vocabulary(i);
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
                .text_size(px(12.5))
                // Drag a term onto another to move it there.
                .on_drag(DraggedTerm(i, term.clone(), t), |drag, _, _, cx| {
                    cx.new(|_| drag.clone())
                })
                .drag_over::<DraggedTerm>(move |s, _, _, _| s.border_color(t.accent))
                .on_drop(cx.listener(move |this, drag: &DraggedTerm, _, cx| {
                    this.move_vocabulary(drag.0, i);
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
                this.add_vocabulary([term]);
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
                "Words your Provider should know",
                format!(
                    "Names, jargon and other terms it gets wrong. Only the first {} are used, so \
                     drag the important ones to the front. The local model ignores this list; \
                     use a rule instead.",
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
                    .child(div().text_size(px(11.5)).text_color(t.faint).child(status)),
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
            PasteMode::Clipboard => {
                "Pastes with Ctrl+V through the clipboard. Fast, and works almost everywhere."
            }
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
                "Put back whatever was on your clipboard before the paste.",
                None,
                switch_for!(self, window, cx, "restore-clipboard", cfg.restore_clipboard),
            ),
        ];
        let text = vec![
            row(
                &t,
                "Add a space after each transcript",
                "So the next thing you dictate or type doesn't run into it.",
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
                "Say \"new line\", \"new paragraph\", \"scratch that\" or \"all caps\" to \
                 format the transcript instead of typing the words.",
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
    /// The key rows are the chosen backend's, then any Chat key with no
    /// Provider to live under (`chat_key_slots`). They sit above the model,
    /// which is greyed out until there is a key to ask it with.
    fn pane_commands(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let errs = self.form.hotkey_errors();
        let mut top = vec![row(
            &t,
            "Push-to-command",
            "A second hotkey for instructions instead of dictation: say what you want, and \
             the AI's answer is pasted at your cursor.",
            None,
            switch_for!(self, window, cx, "push-to-command", cfg.push_to_command),
        )];
        if self.form.cfg.push_to_command {
            let spec = self.form.cfg.command_hotkey.clone();
            top.push(row(
                &t,
                "Command hotkey",
                "The shortcut for spoken instructions.",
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
            "The service your instructions are sent to. Its answer is what gets pasted.",
            None,
            self.segmented("chat-backend", choices, window, cx),
        )];
        for slot in chat_key_slots(chat.backend) {
            backend.push(row(
                &t,
                slot.key_name(),
                "Your key for this backend, kept in Windows Credential Manager.",
                None,
                self.key_control(slot, window, cx),
            ));
        }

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
            "The model that answers. Draft lists the ones it knows how to run; Other… sends \
             any model id.",
            None,
            self.select("chat-model", shown, px(260.0), choices, window, cx),
        ));
        if enabled && pick == ModelPick::Other {
            let error = self.form.model_error().map(SharedString::from);
            backend.push(row(
                &t,
                "Model id",
                "The id exactly as the backend names it.",
                error,
                div().w(px(260.0)).child(self.model_id.clone()),
            ));
        }

        let mut pane = div()
            .flex()
            .flex_col()
            .child(card(&t, Some("Push-to-command"), top))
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
                "A model Draft doesn't list is sent exactly as typed, without the settings \
                 that keep its reasoning out of the answer.",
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
            "Show a small marker at the bottom of your screen whenever Draft is running. \
             Off, the pill appears only while you dictate.",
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
            look.push(row(
                &t,
                "Join the buttons into one bar",
                "Hovering over the pill shows its buttons as three separate shapes. Turn this \
                 on to join them into a single bar.",
                None,
                s,
            ));
        }

        // Not gated on residency: the same policy places the session-only
        // pill, so hiding it would hide a setting still in force.
        let policy = self.form.cfg.pill.monitor;
        let choices = MonitorPolicy::ALL
            .iter()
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
        let mut place = vec![row(
            &t,
            "Display",
            "Which display the pill appears on: the one with your focused window, the one \
             with your mouse, your primary display, or one you choose.",
            None,
            self.select(
                "pill-monitor",
                policy.label(),
                px(220.0),
                Some(choices),
                window,
                cx,
            ),
        )];
        // Shown only under "a specific display": it means nothing under the
        // other three. Values are EDID-derived device paths, never
        // `\\.\DISPLAY1` — a GDI slot is reassigned on replug, so a pin
        // stored that way rots silently. A pinned display that isn't
        // connected says so, and the pill falls back to the primary.
        if policy == MonitorPolicy::Pinned {
            let pinned = self.form.cfg.pill.monitor_pinned_path.clone();
            let shown = match (
                &pinned,
                self.displays
                    .iter()
                    .find(|(p, _)| Some(p) == pinned.as_ref()),
            ) {
                (_, Some((_, label))) => label.clone(),
                (Some(_), None) => "Not connected".to_string(),
                (None, None) => "Choose a display…".to_string(),
            };
            let choices = self
                .displays
                .iter()
                .map(|(path, label)| {
                    let path = path.clone();
                    let selected = pinned.as_ref() == Some(&path);
                    Choice::new(
                        label.clone(),
                        selected,
                        handler(move |this, _, cx| {
                            this.form.cfg.pill.monitor_pinned_path = Some(path.clone());
                            cx.notify();
                        }),
                    )
                })
                .collect();
            place.push(row(
                &t,
                "Pinned display",
                "The display the pill stays on. It's remembered by the monitor itself, so \
                 rearranging your displays won't move the pill.",
                None,
                self.select("pill-pinned", shown, px(220.0), Some(choices), window, cx),
            ));
        }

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
                Button::new("history-clear", "Clear all", ButtonKind::Ghost).icon(Icon::Trash),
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
                    .text_size(px(12.5))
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
                            .text_size(px(12.5))
                            .text_color(t.muted)
                            .child(
                                "Every transcript is saved here as soon as it's ready, even if \
                                 the paste goes to the wrong place. Copy one to get it back.",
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
                    || e.provider.to_lowercase().contains(&needle)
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
                    .px(px(18.0))
                    .py(px(14.0))
                    .flex()
                    .items_start()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .line_height(px(19.0))
                                    .child(entry.text.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.0))
                                    .text_size(px(11.5))
                                    .text_color(t.faint)
                                    .child(relative_time(now, entry.ts))
                                    .child("·")
                                    .child(entry.provider.clone()),
                            ),
                    )
                    .child(copy)
                    .into_any_element(),
            );
        }
        let list = if list.is_empty() {
            div()
                .px(px(18.0))
                .py(px(22.0))
                .text_size(px(12.5))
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
            "Start Draft when you sign in to Windows.",
            None,
            switch_for!(self, window, cx, "autostart", autostart_enabled),
        )];
        let about = vec![row(
            &t,
            "Draft",
            "Push-to-talk speech to text for Windows. Settings apply when you close this window.",
            None,
            badge(t.muted, t.control, concat!("v", env!("CARGO_PKG_VERSION"))),
        )];
        div()
            .flex()
            .flex_col()
            .child(card(&t, Some("Startup"), start))
            .child(card(&t, Some("About"), about))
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
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.into()),
            )
            .child(
                div()
                    .text_size(px(12.5))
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
            "Paste your API key. It's kept in Windows Credential Manager, never in Draft's \
             settings file."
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
            handler(move |this, window, cx| {
                this.form.keys.set(slot, typed.clone());
                this.close_dialog(window, cx);
            }),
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

    /// The wipe runs only on an explicit Clear; the scrim, Cancel and Esc
    /// all back out without touching the file.
    fn confirm_clear_dialog(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let message = match self.history.len() {
            1 => "This deletes the saved transcript. It can't be undone.".to_string(),
            n => format!("This deletes all {n} saved transcripts. It can't be undone."),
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
            None => "If you don't save, your changes will be lost.".to_string(),
        };
        let cancel = self.button(
            Button::new("unsaved-cancel", "Cancel", ButtonKind::Ghost),
            window,
            cx,
            handler(|this, window, cx| this.close_dialog(window, cx)),
        );
        let discard = self.button(
            Button::new("unsaved-discard", "Don't save", ButtonKind::Secondary),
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
            .text_size(px(12.5))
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
