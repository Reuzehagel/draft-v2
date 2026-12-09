// The window's building blocks. Panes are made of cards; a card is made of
// rows; a row is a title, a line or two saying what it does, and a control.
// Every control that can be pressed is built on `pressable`.

use super::format::elide_middle;
use super::icons::Icon;
use super::theme::*;
use super::{Activate, HotkeyTarget, Popup, PopupDown, PopupUp, Settings, Tone};
use gpui::{
    anchored, deferred, div, prelude::*, px, svg, AnyElement, ClickEvent, Context, Div, FontWeight,
    Hsla, Pixels, SharedString, Stateful, Window,
};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What pressing a control does.
pub(super) type Handler = Rc<dyn Fn(&mut Settings, &mut Window, &mut Context<Settings>)>;

pub(super) fn handler(
    f: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
) -> Handler {
    Rc::new(f)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// A button's look and words, built up: `Button::new(id, "Save",
/// ButtonKind::Primary).enabled(can_save)`.
pub(super) struct Button {
    id: SharedString,
    label: SharedString,
    kind: ButtonKind,
    lead: Option<Icon>,
    enabled: bool,
}

impl Button {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        kind: ButtonKind,
    ) -> Self {
        Button {
            id: id.into(),
            label: label.into(),
            kind,
            lead: None,
            enabled: true,
        }
    }

    /// An icon ahead of the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.lead = Some(icon);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// A menu row: what it says, whether it's the current choice, and what
/// choosing it does.
pub(super) struct Choice {
    pub label: SharedString,
    pub selected: bool,
    pub pick: Handler,
}

impl Choice {
    pub fn new(label: impl Into<SharedString>, selected: bool, pick: Handler) -> Self {
        Choice {
            label: label.into(),
            selected,
            pick,
        }
    }
}

/// The widest a menu grows to fit its labels; longer ones lose their middle.
const POPUP_MAX_W: Pixels = px(420.0);

/// About how many characters of 13px text fit in `width`: enough to decide
/// where a label is cut, which needs no more than an estimate.
fn chars_in(width: Pixels) -> usize {
    (f32::from(width) / 7.0).max(4.0) as usize
}

/// A press that lands on a menu's own button just after the menu closed is
/// the one that closed it.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

pub(super) fn icon(i: Icon, size: Pixels, color: Hsla) -> impl IntoElement {
    svg()
        .path(i.path())
        .size(size)
        .flex_none()
        .text_color(color)
}

/// A pane section: an optional heading over a card of rows, each row parted
/// from the one above by a hairline.
pub(super) fn card(
    t: &Theme,
    heading: Option<&'static str>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let mut body = div()
        .flex()
        .flex_col()
        .rounded(CARD_RADIUS)
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
        .overflow_hidden();
    for (i, row) in rows.into_iter().enumerate() {
        body = body.child(
            div()
                .when(i > 0, |d| d.border_t_1().border_color(t.border))
                .child(row),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .when_some(heading, |d, h| d.child(section_heading(t, h)))
        .child(body)
}

pub(super) fn section_heading(t: &Theme, text: &'static str) -> impl IntoElement {
    div()
        .px(px(4.0))
        .text_size(TEXT_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.faint)
        .child(text.to_uppercase())
}

/// A setting: its name, and a caption if it has one, on the left; its control
/// on the right. `error` hangs under them in the danger colour.
pub(super) fn row(
    t: &Theme,
    title: impl Into<SharedString>,
    caption: impl Into<SharedString>,
    error: Option<SharedString>,
    control: impl IntoElement,
) -> AnyElement {
    let caption = caption.into();
    div()
        .flex()
        .items_center()
        .gap(px(16.0))
        .px(px(14.0))
        .py(px(9.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(TEXT_BODY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .child(title.into()),
                )
                .when(!caption.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(TEXT_CAPTION)
                            .line_height(px(17.0))
                            .text_color(t.muted)
                            .child(caption),
                    )
                })
                .when_some(error, |d, e| d.child(error_line(t, e))),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// A row whose control needs the full width: it goes under the text.
pub(super) fn stacked_row(
    t: &Theme,
    title: impl Into<SharedString>,
    caption: impl Into<SharedString>,
    body: impl IntoElement,
) -> AnyElement {
    let caption = caption.into();
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .px(px(14.0))
        .py(px(11.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(TEXT_BODY)
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.into()),
                )
                .when(!caption.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(TEXT_CAPTION)
                            .line_height(px(17.0))
                            .text_color(t.muted)
                            .child(caption),
                    )
                }),
        )
        .child(body)
        .into_any_element()
}

pub(super) fn error_line(t: &Theme, text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .pt(px(4.0))
        .text_size(TEXT_CAPTION)
        .text_color(t.danger)
        .child(icon(Icon::Alert, px(14.0), t.danger))
        .child(text.into())
}

/// A note in a card of its own: something the pane wants said that isn't a
/// setting.
pub(super) fn callout(t: &Theme, i: Icon, text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(9.0))
        .rounded(CARD_RADIUS)
        .bg(t.accent_soft)
        .text_size(TEXT_CAPTION)
        .line_height(px(17.0))
        .text_color(t.text)
        .child(icon(i, px(16.0), t.accent))
        // Without a zero min width the text never wraps and runs off the card.
        .child(div().flex_1().min_w(px(0.0)).child(text.into()))
}

/// A small rounded label: "Installed", a key's state, the version.
pub(super) fn badge(fg: Hsla, bg: Hsla, text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(999.0))
        .bg(bg)
        .text_size(TEXT_SMALL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(text.into())
}

/// A live level, 0 to 1: the microphone test's meter.
pub(super) fn meter(t: &Theme, level: f32) -> impl IntoElement {
    div()
        .w(px(120.0))
        .h(px(6.0))
        .rounded(px(3.0))
        .bg(t.control)
        .child(
            div()
                .h_full()
                .w(gpui::relative(level.clamp(0.0, 1.0)))
                .rounded(px(3.0))
                .bg(t.accent),
        )
}

pub(super) fn progress(
    t: &Theme,
    fraction: f32,
    label: impl Into<SharedString>,
) -> impl IntoElement {
    let fraction = fraction.clamp(0.0, 1.0);
    div()
        .w(px(240.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .h(px(6.0))
                .w_full()
                .rounded(px(3.0))
                .bg(t.control)
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(fraction))
                        .rounded(px(3.0))
                        .bg(t.accent),
                ),
        )
        .child(
            div()
                .text_size(TEXT_SMALL)
                .font_family(MONO)
                .text_color(t.muted)
                .child(label.into()),
        )
}

/// A hotkey drawn as the keys you press.
pub(super) fn keycaps(t: &Theme, caps: Vec<String>) -> impl IntoElement {
    let mut row = div().flex().items_center().gap(px(4.0));
    for (i, cap) in caps.into_iter().enumerate() {
        if i > 0 {
            row = row.child(div().text_size(TEXT_SMALL).text_color(t.faint).child("+"));
        }
        row = row.child(
            div()
                .min_w(px(24.0))
                .h(px(22.0))
                .px(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .bg(t.raised)
                .border_1()
                .border_color(t.border_strong)
                .border_b_2()
                .text_size(TEXT_SMALL)
                .font_family(MONO)
                .text_color(t.text)
                .child(cap),
        );
    }
    row
}

impl Settings {
    /// A control that can be pressed: focusable, keyboard-operable, ringed
    /// when the keyboard brought focus to it, inert behind a dialog.
    pub(super) fn pressable(
        &mut self,
        id: impl Into<SharedString>,
        window: &Window,
        cx: &mut Context<Self>,
        on_press: Handler,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let fh = self.fh(&id, cx);
        let inert = self.inert();
        let ring = self.keyboard_nav && !inert && fh.is_focused(window);
        let on_key = on_press.clone();
        let t = self.theme;
        div()
            .id(id)
            .key_context("Control")
            .when(!inert, |d| {
                d.track_focus(&fh)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| on_press(this, w, cx)))
                    .on_action(cx.listener(move |this, _: &Activate, w, cx| on_key(this, w, cx)))
            })
            .border_1()
            .border_color(gpui::transparent_black())
            .when(ring, |d| {
                // A ring outside the control rather than its border, so it
                // shows on controls filled with the accent too.
                d.shadow(vec![gpui::BoxShadow {
                    color: t.accent.opacity(0.55),
                    offset: gpui::point(px(0.0), px(0.0)),
                    blur_radius: px(1.0),
                    spread_radius: px(2.0),
                    inset: false,
                }])
            })
    }

    pub(super) fn button(
        &mut self,
        b: Button,
        window: &Window,
        cx: &mut Context<Self>,
        on_press: Handler,
    ) -> AnyElement {
        let t = self.theme;
        let Button {
            id,
            label,
            kind,
            lead,
            enabled,
        } = b;
        let (bg, hover, fg, border) = match kind {
            ButtonKind::Primary => (t.accent, t.accent_hover, t.on_accent, None),
            ButtonKind::Secondary => (t.control, t.control_hover, t.text, Some(t.border_strong)),
            ButtonKind::Ghost => (gpui::transparent_black(), t.control_hover, t.muted, None),
            ButtonKind::Danger => (t.danger, t.danger, t.on_accent, None),
        };
        let base = if enabled {
            self.pressable(id, window, cx, on_press)
        } else {
            div()
                .id(id)
                .border_1()
                .border_color(gpui::transparent_black())
        };
        base.h(CONTROL_H)
            .px(px(12.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .rounded(RADIUS)
            .bg(bg)
            .when_some(border, |d, b| d.border_color(b))
            .text_size(TEXT_BODY)
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .when(enabled, |d| d.hover(move |s| s.bg(hover)))
            .when(!enabled, |d| d.opacity(0.45))
            .when_some(lead, |d, i| d.child(icon(i, px(15.0), fg)))
            .child(label)
            .into_any_element()
    }

    /// An icon-only button, square.
    pub(super) fn icon_button(
        &mut self,
        id: impl Into<SharedString>,
        glyph: Icon,
        window: &Window,
        cx: &mut Context<Self>,
        on_press: Handler,
    ) -> AnyElement {
        let t = self.theme;
        self.pressable(id, window, cx, on_press)
            .size(CONTROL_H)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(RADIUS)
            .hover(move |s| s.bg(t.control_hover))
            .child(icon(glyph, px(16.0), t.muted))
            .into_any_element()
    }

    pub(super) fn switch(
        &mut self,
        id: impl Into<SharedString>,
        on: bool,
        window: &Window,
        cx: &mut Context<Self>,
        on_toggle: Handler,
    ) -> AnyElement {
        let t = self.theme;
        let track = if on { t.accent } else { t.border_strong };
        let knob = if on { t.on_accent } else { t.raised };
        let knob = if t.dark && !on {
            t.text.opacity(0.85)
        } else {
            knob
        };
        self.pressable(id, window, cx, on_toggle)
            .w(px(32.0))
            .h(px(18.0))
            .flex_none()
            .rounded(px(999.0))
            .bg(track)
            // 1px, plus `pressable`'s 1px border, fits the 14px knob in 18.
            .p(px(1.0))
            .flex()
            .items_center()
            .when(on, |d| d.justify_end())
            .child(div().size(px(14.0)).rounded(px(999.0)).bg(knob).shadow_sm())
            .into_any_element()
    }

    /// A row of mutually exclusive choices, the chosen one raised.
    pub(super) fn segmented(
        &mut self,
        id: &str,
        options: Vec<Choice>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let mut track = div()
            .flex()
            .flex_none()
            .h(CONTROL_H)
            .p(px(3.0))
            .gap(px(2.0))
            .rounded(RADIUS)
            .bg(t.control);
        for (i, choice) in options.into_iter().enumerate() {
            let selected = choice.selected;
            let seg = self
                .pressable(format!("{id}-{i}"), window, cx, choice.pick)
                .h_full()
                .px(px(12.0))
                .flex()
                .items_center()
                // Concentric with the track: RADIUS less its 3px inset.
                .rounded(px(5.0))
                .text_size(TEXT_BODY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(if selected { t.text } else { t.muted })
                .when(selected, |d| d.bg(t.raised).shadow_sm())
                .when(!selected, |d| d.hover(move |s| s.text_color(t.text)))
                .child(choice.label);
            track = track.child(seg);
        }
        track.into_any_element()
    }

    /// A dropdown: a button showing the current choice, and the list it opens.
    /// `None` choices draws it greyed and shut.
    pub(super) fn select(
        &mut self,
        id: &str,
        shown: impl Into<SharedString>,
        width: Pixels,
        choices: Option<Vec<Choice>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown: SharedString = shown.into();
        let t = self.theme;
        let id: SharedString = id.to_string().into();
        let enabled = choices.is_some();
        let open = self.menu.as_ref().is_some_and(|m| m.id == id) && enabled;
        let toggle_id = id.clone();
        let toggle = handler(move |this, window, cx| this.toggle_menu(&toggle_id, window, cx));
        let trigger = if enabled {
            self.pressable(id.clone(), window, cx, toggle)
        } else {
            div().id(id.clone()).border_1()
        };
        let trigger = trigger
            .w(width)
            .h(CONTROL_H)
            .px(px(11.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .rounded(RADIUS)
            .bg(t.control)
            .when(!self.keyboard_nav || !open, |d| {
                d.border_color(if open { t.accent } else { t.border_strong })
            })
            .when(enabled, |d| d.hover(move |s| s.bg(t.control_hover)))
            .when(!enabled, |d| d.opacity(0.5))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(TEXT_BODY)
                    .child(elide_middle(&shown, chars_in(width - px(44.0)))),
            )
            .child(icon(Icon::Chevron, px(14.0), t.muted));

        let mut wrapper = div().relative().child(trigger);
        if let (true, Some(choices)) = (open, choices) {
            // Anchored at a point just under the button: the list floats
            // over the pane instead of pushing it down.
            wrapper = wrapper.child(
                div()
                    .absolute()
                    .top(CONTROL_H)
                    .left_0()
                    .child(self.menu_panel(&id, width, choices, window, cx)),
            );
        }
        wrapper.into_any_element()
    }

    fn toggle_menu(&mut self, id: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.as_ref().is_some_and(|m| &m.id == id) {
            self.menu = None;
        } else if self
            .menu_closed
            .as_ref()
            .is_some_and(|(closed, at)| closed == id && at.elapsed() < REOPEN_GUARD)
        {
            // This press is the one that just closed it.
        } else {
            self.menu = Some(Popup {
                id: id.clone(),
                highlighted: usize::MAX,
                picks: Vec::new(),
            });
            window.focus(&self.fh(&menu_focus_id(id), cx), cx);
        }
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            self.menu_closed = Some((menu.id.clone(), Instant::now()));
            if let Some(fh) = self.focus.get(&menu.id) {
                window.focus(fh, cx);
            }
        }
        cx.notify();
    }

    fn menu_panel(
        &mut self,
        id: &SharedString,
        width: Pixels,
        choices: Vec<Choice>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let fh = self.fh(&menu_focus_id(id), cx);
        let current = choices.iter().position(|c| c.selected).unwrap_or(0);
        let menu = self.menu.as_mut().expect("menu_panel draws the open menu");
        if menu.highlighted >= choices.len() {
            menu.highlighted = current;
        }
        menu.picks = choices.iter().map(|c| c.pick.clone()).collect();
        let highlighted = menu.highlighted;

        let mut list = div()
            .id(SharedString::from(format!("{id}-menu")))
            .key_context("Popup")
            .track_focus(&fh)
            .on_action(cx.listener(|this, _: &PopupUp, _, cx| this.move_highlight(-1, cx)))
            .on_action(cx.listener(|this, _: &PopupDown, _, cx| this.move_highlight(1, cx)))
            .on_action(
                cx.listener(|this, _: &Activate, window, cx| this.choose_highlighted(window, cx)),
            )
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_menu(window, cx)))
            .occlude()
            .min_w(width)
            .max_w(POPUP_MAX_W)
            .max_h(px(280.0))
            .overflow_y_scroll()
            .mt(px(4.0))
            .p(px(4.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .rounded(RADIUS)
            .bg(if t.dark { t.control } else { t.surface })
            .border_1()
            .border_color(t.border_strong)
            .shadow_lg();
        for (i, choice) in choices.into_iter().enumerate() {
            let pick = choice.pick.clone();
            let lit = i == highlighted;
            list = list.child(
                div()
                    .id(SharedString::from(format!("{id}-choice-{i}")))
                    .h(px(30.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    // Concentric with the popup: RADIUS less its 4px padding and border.
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .when(lit, |d| d.bg(t.control_hover))
                    .hover(move |s| s.bg(t.control_hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        pick(this, window, cx);
                        this.close_menu(window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(TEXT_BODY)
                            .child(elide_middle(
                                &choice.label,
                                chars_in(POPUP_MAX_W - px(48.0)),
                            )),
                    )
                    .when(choice.selected, |d| {
                        d.child(icon(Icon::Check, px(14.0), t.accent))
                    }),
            );
        }
        let _ = window;
        deferred(anchored().snap_to_window_with_margin(px(8.0)).child(list)).with_priority(1)
    }

    fn move_highlight(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.as_mut() {
            let n = menu.picks.len() as isize;
            if n > 0 {
                menu.highlighted = (menu.highlighted as isize + by).rem_euclid(n) as usize;
            }
        }
        cx.notify();
    }

    fn choose_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self
            .menu
            .as_ref()
            .and_then(|m| m.picks.get(m.highlighted).cloned());
        if let Some(pick) = pick {
            pick(self, window, cx);
        }
        self.close_menu(window, cx);
    }

    /// A hotkey field: the chord as keycaps, and a press to set a new one by
    /// pressing it.
    pub(super) fn hotkey_field(
        &mut self,
        target: HotkeyTarget,
        spec: &str,
        invalid: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let listening = self.listening == Some(target);
        let id = format!("hotkey-{target:?}");
        let press = handler(move |this, _, cx| {
            this.listening = if this.listening == Some(target) {
                None
            } else {
                Some(target)
            };
            this.unusable_key = false;
            cx.notify();
        });
        let border = if listening {
            t.accent
        } else if invalid {
            t.danger
        } else {
            t.border_strong
        };
        let content: AnyElement = if listening {
            let hint = if self.unusable_key {
                "That key can’t be a hotkey"
            } else {
                "Press the new shortcut…"
            };
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().size(px(7.0)).rounded(px(999.0)).bg(t.accent))
                .child(
                    div()
                        .text_size(TEXT_BODY)
                        .text_color(if self.unusable_key {
                            t.danger
                        } else {
                            t.accent
                        })
                        .child(hint),
                )
                .into_any_element()
        } else if spec.trim().is_empty() {
            div()
                .text_size(TEXT_BODY)
                .text_color(t.faint)
                .child("Not set")
                .into_any_element()
        } else {
            keycaps(&t, super::hotkey_capture::caps(spec)).into_any_element()
        };
        self.pressable(id, window, cx, press)
            .min_w(px(200.0))
            .h(px(36.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .rounded(RADIUS)
            .bg(t.control)
            .border_color(border)
            .when(listening, |d| d.bg(t.accent_soft))
            .hover(move |s| s.bg(t.control_hover))
            .child(content)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(TEXT_SMALL)
                    .text_color(t.muted)
                    .child(icon(Icon::Keyboard, px(14.0), t.muted))
                    .child(if listening { "Esc to cancel" } else { "Change" }),
            )
            .into_any_element()
    }

    /// Where an API key stands, and the press that opens its dialog. The
    /// secret itself is never shown back here.
    pub(super) fn key_control(
        &mut self,
        slot: crate::secrets::KeySlot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let set = self.form.keys.has(slot);
        let state = if set {
            badge(t.success, t.success.opacity(0.14), "Saved")
        } else {
            badge(t.muted, t.control, "Not set")
        };
        let open = handler(move |this, window, cx| this.open_key_dialog(slot, window, cx));
        let button = self.button(
            Button::new(
                format!("key-{slot:?}"),
                if set { "Replace key" } else { "Add key" },
                if set {
                    ButtonKind::Secondary
                } else {
                    ButtonKind::Primary
                },
            )
            .icon(Icon::Key),
            window,
            cx,
            open,
        );
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(state)
            .child(button)
            .into_any_element()
    }

    /// The bar along the bottom of the pane that says what's unsaved and
    /// offers to save it. Shown only when it has something to say.
    pub(super) fn save_bar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let dirty = self.form.is_dirty();
        let line = super::bar_line(self.status.as_ref(), dirty, self.form.save_blocker())?;
        let (tone, text) = line;
        let (dot, fg) = match tone {
            Tone::Neutral => (t.accent, t.text),
            Tone::Success => (t.success, t.text),
            Tone::Error => (t.danger, t.danger),
        };
        let mut bar = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .pl(px(16.0))
            .pr(px(5.0))
            .py(px(4.0))
            .min_h(px(40.0))
            // The buttons sit 6px in from the edge: their RADIUS plus that.
            .rounded(px(14.0))
            .bg(if t.dark { t.control } else { t.surface })
            .border_1()
            .border_color(t.border_strong)
            .shadow_lg()
            .child(div().size(px(8.0)).flex_none().rounded(px(999.0)).bg(dot))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(TEXT_BODY)
                    .text_color(fg)
                    .child(text),
            );
        if dirty {
            let can_save = self.form.can_save();
            let discard = self.button(
                Button::new("bar-discard", "Discard", ButtonKind::Ghost),
                window,
                cx,
                handler(|this, _, cx| this.discard(cx)),
            );
            let save = self.button(
                Button::new("bar-save", "Save", ButtonKind::Primary).enabled(can_save),
                window,
                cx,
                handler(|this, _, cx| this.save(cx)),
            );
            bar = bar.child(discard).child(save);
        } else {
            bar = bar.child(div().w(px(10.0)));
        }
        Some(bar.into_any_element())
    }
}

/// The focus handle id of the list a menu opens.
fn menu_focus_id(id: &SharedString) -> SharedString {
    format!("{id}-list").into()
}
