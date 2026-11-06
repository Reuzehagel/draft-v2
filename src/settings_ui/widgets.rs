// Reusable widgets for the settings window. Pure functions over egui — no
// app state in here; anything stateful stays out (in mod.rs, state.rs, or
// download.rs).
//
// Layout invariants that keep this UI from regressing:
// - A settings row is one line, ROW_H tall: the label centred on its
//   control, the caption a tooltip over the label (`row`, `toggle_row`).
//   A pane is an even ladder of rows; text that must stay visible — a
//   section's explanation — is a paragraph between groups, not a caption.
// - Measure, then allocate. Text that wraps next to other content is laid
//   out as a galley against the width that is actually free for it; never a
//   fixed-height row with full-width wrapping text.
// - A `right_to_left` layout expands to fill whatever rect it is given.
//   Only open one inside something already bounded (a `horizontal`, or an
//   `allocate_ui_with_layout` with a pinned size) or it balloons the parent.
// - Every control is CONTROL_W wide and right-aligned, so a pane reads as
//   two clean columns.
// - A galley from `layout_no_wrap` is free to be wider than the rect it is
//   painted into, so text whose length isn't ours to control (device names)
//   is laid out with `elided_galley` against the width actually free for it.
//   The dropdown popup keeps the button's CONTROL_W at every window size;
//   it is never widened to fit content. Option rows cut the *middle* out
//   (`middle_elided_galley`) — device names differ at the end, so a trailing
//   cut is what makes two rows look alike.
// - A field's validation message hangs beneath its row, in the control
//   column (`field_error`), not inside the row: the row keeps its height, so
//   the field stays level with its label whether or not there is an error.
// - A focus ring is paint, never layout (`focus_ring`): it is drawn outside
//   the control's rect, within egui's clip margin, so a focused control takes
//   exactly the room an unfocused one does and nothing beside it moves.
// - A control that's off is a `Sense::hover` stand-in, painted muted and
//   announced disabled (`primary_button`, `disabled_combo`). egui 0.29 lets
//   Tab land on a widget in a disabled `Ui` and then drops focus, so the
//   pre-commit hook rejects `add_enabled_ui` here; `inert_if` is for the
//   window behind a dialog only, where the focus trap keeps Tab away.
// - Every control has a screen reader name. The custom widgets here announce
//   themselves, and a control inside a `row` is named after the row's label.
//   A field outside a row (`multiline_field`, `search_field`, `secret_field`)
//   takes its name as an argument. A button whose text only makes sense
//   beside what it acts on ("Copy", "Remove") is named at the call site with
//   `name_control`.

use super::focus_trap;
use super::theme::*;
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, Frame, Margin, RichText, Rounding, Stroke, Vec2};

/// Lay text out on one line, elided with a trailing `…` when it doesn't fit
/// `max_width`. The galley never measures wider than `max_width`, so a caller
/// painting it into a rect of that width paints nothing outside it — which a
/// `layout_no_wrap` galley is free to do. `galley.elided` says whether a tail
/// was lost; callers use it to decide whether the full text is worth a tooltip.
fn elided_galley(
    ctx: &egui::Context,
    text: &str,
    font: egui::FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap = TextWrapping::truncate_at_width(max_width.max(0.0));
    ctx.fonts(|f| f.layout_job(job))
}

/// How the kept characters are split when the middle is cut: the head rounds
/// up, so an odd budget gives the extra character to the start.
fn head_len(kept: usize) -> usize {
    kept.div_ceil(2)
}

/// Lay text out on one line, taking the *middle* out with a `…` when it doesn't
/// fit `max_width`. Returns the galley and whether anything was cut — callers
/// use the flag to decide whether the full text is worth a tooltip.
///
/// The cut is in the middle rather than at the tail because device names differ
/// at the end: "Microphone Array (Realtek(R) Audio)" and the same name with a
/// trailing "2" are one row apart in the list, and a trailing cut lands before
/// the digit and draws them identically. The head alone is rarely the
/// distinguishing part.
///
/// The galley never measures wider than `max_width`. That is stronger than what
/// `elided_galley` alone gives: `truncate_at_width` bounds where text is cut,
/// not how wide the result measures, and it lays the `…` out even in a 0px row.
/// A row with no room for the ellipsis draws nothing rather than overflowing.
fn middle_elided_galley(
    ctx: &egui::Context,
    text: &str,
    font: egui::FontId,
    color: Color32,
    max_width: f32,
) -> (std::sync::Arc<egui::Galley>, bool) {
    let whole = elided_galley(ctx, text, font.clone(), color, max_width);
    if !whole.elided {
        return (whole, false);
    }

    let chars: Vec<char> = text.chars().collect();
    let joined = |kept: usize| -> String {
        let head = head_len(kept);
        let tail = kept - head;
        chars[..head]
            .iter()
            .chain(std::iter::once(&'…'))
            .chain(chars[chars.len() - tail..].iter())
            .collect()
    };

    // Largest number of kept characters that still fits. A candidate fits only
    // if it survives layout whole *and* measures inside the row — neither test
    // alone is enough. `elided` misses a bare `…` in a row too narrow for it
    // (nothing was cut, so the flag reads false while the galley overflows),
    // and the measurement misses a candidate egui re-truncated, which fits
    // precisely because it just lost the tail this function exists to keep.
    let (mut lo, mut hi) = (0_usize, chars.len().saturating_sub(1));
    let mut best: Option<std::sync::Arc<egui::Galley>> = None;
    while lo <= hi {
        let kept = (lo + hi) / 2;
        let g = elided_galley(ctx, &joined(kept), font.clone(), color, max_width);
        if !g.elided && g.size().x <= max_width {
            best = Some(g);
            lo = kept + 1;
        } else {
            match kept.checked_sub(1) {
                Some(next) => hi = next,
                None => break,
            }
        }
    }

    if let Some(g) = best {
        return (g, true);
    }
    // Not even a bare `…` fits. `truncate_at_width` still lays the ellipsis out
    // — it bounds where text is *cut*, not how wide the result measures — so
    // falling back to it would paint outside the row, which is the whole bug
    // this function exists to prevent. Draw nothing instead. No row a popup
    // actually allocates comes near this; it is here so the bound holds at
    // every width rather than only at plausible ones.
    let empty = elided_galley(ctx, "", font, color, max_width);
    (empty, true)
}

/// A flush group of rows constrained to a readable column width.
pub(super) fn group<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let max_w = 560.0_f32.min(ui.available_width());
    ui.allocate_ui_with_layout(
        Vec2::new(max_w, 0.0),
        egui::Layout::top_down(egui::Align::LEFT),
        |ui| {
            ui.set_max_width(max_w);
            body(ui)
        },
    )
    .inner
}

/// Ring `rect` when `resp` has keyboard focus. Only Tab gives these controls
/// focus — a click doesn't — so the ring marks keyboard navigation and never
/// lingers after a mouse click. `rounding` is the control's own corner radius;
/// the ring's follows it out, so the two stay concentric.
fn focus_ring(ui: &egui::Ui, resp: &egui::Response, rect: egui::Rect, rounding: f32) {
    if !resp.has_focus() {
        return;
    }
    let offset = FOCUS_RING_GAP + FOCUS_RING_W / 2.0;
    ui.painter().rect_stroke(
        rect.expand(offset),
        Rounding::same(rounding + offset),
        Stroke::new(FOCUS_RING_W, FOCUS_RING),
    );
}

// ---- screen readers ----------------------------------------------------

/// Tell a screen reader what `resp`'s control is. `info` is what egui already
/// knows how to say; `refine` then edits the node egui built from it, for what
/// `WidgetInfo` has no field for — a switch's role, a selection, a value.
/// Both are no-ops unless a screen reader has switched AccessKit on.
fn announce(
    resp: &egui::Response,
    info: impl Fn() -> egui::WidgetInfo,
    refine: impl FnOnce(&mut egui::accesskit::NodeBuilder),
) {
    resp.widget_info(info);
    resp.ctx.accesskit_node_builder(resp.id, refine);
}

/// What the `row` a control sits in says about it, for the control to be
/// announced by. A row's label is painted beside the control, not by it, so
/// nothing would otherwise tie the two together for a screen reader.
#[derive(Clone)]
struct RowLabel {
    label: String,
    caption: String,
}

fn row_label_id() -> egui::Id {
    egui::Id::new("settings_row_label")
}

/// Name `id`'s node after the row it sits in, then let `refine` add to it.
/// The row is read before the node is opened: both take the context lock, and
/// it isn't re-entrant.
fn name_by_row(
    ui: &egui::Ui,
    id: egui::Id,
    refine: impl FnOnce(&mut egui::accesskit::NodeBuilder),
) {
    let row = ui.data(|d| d.get_temp::<RowLabel>(row_label_id()));
    ui.ctx().accesskit_node_builder(id, |node| {
        if let Some(row) = row {
            node.set_name(row.label);
            node.set_description(row.caption);
        }
        refine(node);
    });
}

/// A switch: announced as one, on or off.
fn announce_switch(resp: &egui::Response, on: bool, label: &str, caption: Option<&str>) {
    announce(
        resp,
        || egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, label),
        |node| {
            node.set_role(egui::accesskit::Role::Switch);
            if let Some(caption) = caption {
                node.set_description(caption);
            }
        },
    );
}

/// A button whose name is its text.
fn announce_button(resp: &egui::Response, enabled: bool, text: &str) {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text));
}

/// One of several choices, announced with `role` and whether it is the one
/// chosen.
fn announce_choice(resp: &egui::Response, role: egui::accesskit::Role, selected: bool, text: &str) {
    announce(
        resp,
        || egui::WidgetInfo::labeled(egui::WidgetType::SelectableLabel, true, text),
        |node| {
            node.set_role(role);
            node.set_selected(selected);
        },
    );
}

/// Give a control a screen reader name other than the one it would announce
/// itself by — a field outside a `row`, which has no row label to be named
/// by, or a button whose text only makes sense beside what it acts on
/// ("Copy", "Remove").
pub(super) fn name_control(resp: &egui::Response, name: &str) {
    resp.ctx
        .accesskit_node_builder(resp.id, |node| node.set_name(name));
}

/// Announce a progress bar: what is in progress, how far along, and the
/// status line painted beside it.
fn announce_progress(resp: &egui::Response, name: &str, fraction: f32, status: &str) {
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        node.set_name(name);
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.set_numeric_value((fraction * 100.0).round() as f64);
        node.set_value(status);
    });
}

// ---- rail nav ----------------------------------------------------------

/// One left-rail nav item. Selected gets a neutral filled pill; hover gets a
/// faint wash. No accent colour. Returns true on click.
pub(super) fn nav_item(ui: &mut egui::Ui, label: &str, selected: bool) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    // Announced with AccessKit's Tab role rather than as a toggled button: a
    // rail item picks one pane of several, and that role is how a screen
    // reader says which one is selected. A click selects it this frame, though
    // the caller only switches pane after.
    announce_choice(
        &resp,
        egui::accesskit::Role::Tab,
        selected || resp.clicked(),
        label,
    );
    let id = ui.make_persistent_id(("nav", label));

    let hover_t = ui
        .ctx()
        .animate_bool_with_time(id.with("h"), resp.hovered() && !selected, 0.12);

    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, Rounding::same(RADIUS_SM), SELECTED_BG);
    } else if hover_t > 0.0 {
        painter.rect_filled(
            rect,
            Rounding::same(RADIUS_SM),
            Color32::from_white_alpha((hover_t * 8.0) as u8),
        );
    }

    let color = if selected || resp.hovered() {
        FG
    } else {
        MUTED_FG
    };
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), egui::FontId::proportional(13.5), color);
    let pos = egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, Color32::PLACEHOLDER);
    focus_ring(ui, &resp, rect, RADIUS_SM);

    resp.clicked()
}

// ---- dropdown ----------------------------------------------------------

/// shadcn-style select. The button shares the input metrics; the popup lists
/// options with a hover highlight and a trailing check on the current value.
/// The button shows the current value's option label, so each label is
/// written once, in `options`.
pub(super) fn combo<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: &str,
    current: &mut T,
    options: &[(T, &str)],
) {
    combo_or(ui, id, current, options, "");
}

/// `combo`, for a value that may match no option: the button then shows
/// `unlisted` — a pinned display that isn't connected, a microphone that
/// isn't plugged in.
pub(super) fn combo_or<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: &str,
    current: &mut T,
    options: &[(T, &str)],
    unlisted: &str,
) {
    let label_of = |value: &T| {
        options
            .iter()
            .find(|(val, _)| val == value)
            .map_or(unlisted, |(_, label)| label)
    };
    let r = egui::ComboBox::from_id_salt(id)
        .width(CONTROL_W)
        .selected_text(label_of(current))
        .show_ui(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (val, label) in options {
                if combo_item(ui, label, *current == *val) {
                    *current = val.clone();
                    ui.close_menu();
                }
            }
        });
    // The option chosen this frame, not the one the button was drawn with.
    let value = label_of(current);
    name_by_row(ui, r.response.id, |node| node.set_value(value));
    r.response.on_hover_cursor(egui::CursorIcon::PointingHand);
}

/// A dropdown that can't be opened: the `combo` button's metrics, its text
/// and chevron muted, and nothing to focus or click — as the Save button is
/// when off. Not an `egui::ComboBox` in a disabled `Ui`: egui 0.29 still lets
/// Tab land on a disabled widget, which then drops focus on the floor.
pub(super) fn disabled_combo(ui: &mut egui::Ui, text: &str) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(CONTROL_W, CONTROL_H), egui::Sense::hover());
    // Named by its row and valued by its text, as a live dropdown is.
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, false, text));
    name_by_row(ui, resp.id, |node| {
        node.set_value(text);
        node.set_disabled();
    });
    ui.painter()
        .rect_filled(rect, Rounding::same(RADIUS), CONTROL_FILL);
    ui.painter()
        .rect_stroke(rect, Rounding::same(RADIUS), input_border());
    let chevron_w = 36.0;
    let galley = elided_galley(
        ui.ctx(),
        text,
        egui::FontId::proportional(13.0),
        MUTED_FG,
        rect.width() - 12.0 - chevron_w,
    );
    ui.painter().galley(
        egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        Color32::PLACEHOLDER,
    );
    // The live dropdown's filled triangle, where it draws it.
    let c = egui::pos2(rect.right() - 15.0, rect.center().y);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(c.x - 6.0, c.y - 3.5),
            egui::pos2(c.x + 6.0, c.y - 3.5),
            egui::pos2(c.x, c.y + 3.5),
        ],
        MUTED_FG,
        Stroke::NONE,
    ));
}

/// Left inset of an option row's label.
const COMBO_ITEM_INSET: f32 = 10.0;
/// Where the checkmark is centred, measured in from the row's right edge.
const COMBO_ITEM_CHECK_INSET: f32 = 16.0;
/// How far left of its centre the checkmark reaches.
const COMBO_ITEM_CHECK_REACH: f32 = 4.0;
/// Trailing space an option row keeps clear for the checkmark: out to the
/// check's leading edge plus a gap. Reserved on every row, selected or not, so
/// a label sits at the same width wherever the selection is and can never run
/// under the check.
const COMBO_ITEM_CHECK_W: f32 = COMBO_ITEM_CHECK_INSET + COMBO_ITEM_CHECK_REACH + 8.0;

/// The width a `row_w`-wide option row leaves for its label.
fn combo_item_text_w(row_w: f32) -> f32 {
    row_w - COMBO_ITEM_INSET - COMBO_ITEM_CHECK_W
}

/// One option row in a dropdown: hover fill + a trailing checkmark when it's
/// the current value.
///
/// Layout invariant: the popup is CONTROL_W wide whatever the labels are, so a
/// label that doesn't fit has its middle cut — device names arrive from Windows
/// at any length and used to draw straight past the popup edge, and they differ
/// at the end, so the tail is the half worth keeping. A cut row carries the full
/// label as a hover tooltip; a row that fits carries none, so the tooltip itself
/// is the signal that there is more text.
fn combo_item(ui: &mut egui::Ui, text: &str, selected: bool) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    // The full text, not the elided galley: the cut is for the eye only.
    announce_choice(&resp, egui::accesskit::Role::ListBoxOption, selected, text);
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, Rounding::same(6.0), SELECTED_BG);
    }
    // The ring goes *inside* a focused row: rows sit 2px apart, so one drawn
    // outside would run over its neighbours. Not the hover fill either — the
    // mouse may be over a different row than the one Space would pick.
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.shrink(FOCUS_RING_W / 2.0),
            Rounding::same(6.0),
            Stroke::new(FOCUS_RING_W, FOCUS_RING),
        );
    }
    let text_w = combo_item_text_w(rect.width());
    let (galley, elided) =
        middle_elided_galley(ui.ctx(), text, egui::FontId::proportional(13.0), FG, text_w);
    let pos = egui::pos2(
        rect.left() + COMBO_ITEM_INSET,
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(pos, galley, Color32::PLACEHOLDER);
    let resp = if elided {
        resp.on_hover_text(text)
    } else {
        resp
    };

    if selected {
        // Hand-drawn check so it doesn't depend on glyph coverage.
        let cy = rect.center().y;
        let cx = rect.right() - COMBO_ITEM_CHECK_INSET;
        ui.painter().add(egui::Shape::line(
            vec![
                egui::pos2(cx - COMBO_ITEM_CHECK_REACH, cy + 0.5),
                egui::pos2(cx - 1.0, cy + 3.5),
                egui::pos2(cx + 5.0, cy - 4.0),
            ],
            Stroke::new(1.6_f32, FG),
        ));
    }
    resp.clicked()
}

/// API-key opener. A full-width control (same metrics as the dropdowns, so it
/// shares their left/right edges) showing whether a key is set, with a
/// trailing "Set / Change" affordance. Returns true on click.
pub(super) fn key_opener(ui: &mut egui::Ui, configured: bool) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(CONTROL_W, CONTROL_H), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if resp.hovered() {
        CONTROL_HOVER
    } else {
        CONTROL_FILL
    };
    ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
    ui.painter()
        .rect_stroke(rect, Rounding::same(RADIUS), input_border());

    let mut x = rect.left() + 12.0;
    if configured {
        ui.painter()
            .circle_filled(egui::pos2(x + 1.0, rect.center().y), 3.0, SUCCESS);
        x += 12.0;
    }
    let (status, scolor) = if configured {
        ("Configured", FG)
    } else {
        ("Not set", MUTED_FG)
    };
    // Named "API key" out of a row too; the row's label wins inside one.
    announce_button(&resp, true, "API key");
    name_by_row(ui, resp.id, |node| node.set_value(status));
    let g =
        ui.painter()
            .layout_no_wrap(status.to_string(), egui::FontId::proportional(13.0), scolor);
    let gy = rect.center().y - g.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(x, gy), g, Color32::PLACEHOLDER);

    let action = if configured { "Change" } else { "Set" };
    let ga = ui.painter().layout_no_wrap(
        action.to_string(),
        egui::FontId::proportional(12.5),
        MUTED_FG,
    );
    let ax = rect.right() - 12.0 - ga.size().x;
    ui.painter().galley(
        egui::pos2(ax, rect.center().y - ga.size().y / 2.0),
        ga,
        Color32::PLACEHOLDER,
    );
    focus_ring(ui, &resp, rect, RADIUS);

    resp.clicked()
}

// ---- rows --------------------------------------------------------------

/// Single-line text input forced to a fixed width and height so every input
/// in the window lines up. A field with an `error` keeps its metrics and swaps
/// its border — idle, hovered and focused alike — for the destructive colour;
/// the message itself is painted beneath the row, in `field_error`.
///
/// A screen reader hears the error as the field's description, in place of
/// the row's caption: AccessKit's own invalid flag is set too, but its Windows
/// adapter doesn't pass it on to Narrator.
pub(super) fn text_input(
    ui: &mut egui::Ui,
    text: &mut String,
    placeholder: &str,
    width: f32,
    error: Option<&str>,
) -> egui::Response {
    ui.scope(|ui| {
        if error.is_some() {
            let v = ui.visuals_mut();
            v.widgets.inactive.bg_stroke.color = DESTRUCTIVE;
            v.widgets.hovered.bg_stroke.color = DESTRUCTIVE;
            v.widgets.active.bg_stroke.color = DESTRUCTIVE;
            v.selection.stroke.color = DESTRUCTIVE;
        }
        let resp = ui.add_sized(
            [width, CONTROL_H],
            egui::TextEdit::singleline(text)
                .hint_text(hint(placeholder))
                .vertical_align(egui::Align::Center),
        );
        name_by_row(ui, resp.id, |node| {
            node.set_placeholder(placeholder);
            if let Some(msg) = error {
                node.set_invalid(egui::accesskit::Invalid::True);
                node.set_description(msg);
            }
        });
        resp
    })
    .inner
}

/// A validation message hung beneath a row, in the control column: laid out
/// against CONTROL_W and painted from the control's left edge, so it sits
/// directly under the field it's about and wraps within that column rather
/// than across the label. Measured, then allocated at the measured height.
pub(super) fn field_error(ui: &mut egui::Ui, msg: &str) {
    let gap = 2.0;
    let galley = field_error_galley(ui.ctx(), msg);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), gap + galley.size().y),
        egui::Sense::hover(),
    );
    ui.painter().galley(
        egui::pos2(rect.right() - CONTROL_W, rect.top() + gap),
        galley,
        Color32::PLACEHOLDER,
    );
}

/// The message wrapped to the control column. The message quotes what was
/// typed, which can be one unbroken run longer than the column, so the wrap
/// may break inside a word rather than let it overflow.
fn field_error_galley(ctx: &egui::Context, msg: &str) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(
        msg.to_owned(),
        TextFormat {
            font_id: egui::FontId::proportional(11.5),
            color: DESTRUCTIVE,
            ..Default::default()
        },
    );
    job.wrap = TextWrapping::wrap_at_width(CONTROL_W);
    ctx.fonts(|f| f.layout_job(job))
}

/// A multi-line text box the width of its group, outside any row, so it
/// carries its own screen reader `name`.
pub(super) fn multiline_field(
    ui: &mut egui::Ui,
    text: &mut String,
    rows: usize,
    placeholder: &str,
    name: &str,
) -> egui::Response {
    let resp = ui.add(
        egui::TextEdit::multiline(text)
            .desired_rows(rows)
            .desired_width(f32::INFINITY)
            .hint_text(hint(placeholder)),
    );
    name_control(&resp, name);
    resp
}

/// A filter box the full width of its group, at the controls' height, so it
/// lines up with the list it filters. Outside any row, so it carries its own
/// screen reader `name`.
pub(super) fn search_field(
    ui: &mut egui::Ui,
    text: &mut String,
    placeholder: &str,
    name: &str,
) -> egui::Response {
    let resp = ui.add_sized(
        [ui.available_width(), CONTROL_H],
        egui::TextEdit::singleline(text)
            .hint_text(hint(placeholder))
            .vertical_align(egui::Align::Center),
    );
    name_control(&resp, name);
    resp
}

/// A password field `width` wide, its text masked unless `reveal`. Outside
/// any row, so it carries its own screen reader `name`.
pub(super) fn secret_field(
    ui: &mut egui::Ui,
    text: &mut String,
    width: f32,
    reveal: bool,
    placeholder: &str,
    name: &str,
) -> egui::Response {
    let resp = ui.add_sized(
        [width, CONTROL_H],
        egui::TextEdit::singleline(text)
            .password(!reveal)
            .hint_text(hint(placeholder))
            .vertical_align(egui::Align::Center),
    );
    name_control(&resp, name);
    resp
}

/// A thin CONTROL_W progress bar with its `status` line, for a row's
/// control. The caller is in the row's right_to_left layout, so the bar is
/// added first and lands on the right.
pub(super) fn progress_bar(ui: &mut egui::Ui, name: &str, fraction: f32, status: &str) {
    let bar = ui.add(
        egui::ProgressBar::new(fraction)
            .desired_width(CONTROL_W)
            .desired_height(6.0)
            .rounding(Rounding::same(3.0))
            .fill(PRIMARY),
    );
    announce_progress(&bar, name, fraction, status);
    ui.add_space(5.0);
    ui.label(RichText::new(status).size(11.5).color(MUTED_FG).monospace());
}

/// One label/control row, ROW_H tall: the label on one line, centred on the
/// control, and the caption in a tooltip over the label. The control gets a
/// bounded rect on the right, so its `right_to_left` can't balloon the row.
pub(super) fn row(
    ui: &mut egui::Ui,
    label: &str,
    caption: &str,
    control: impl FnOnce(&mut egui::Ui),
) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), egui::Sense::hover());
    let label_w = (rect.width() - CONTROL_W - 24.0).max(0.0);
    let galley = elided_galley(
        ui.ctx(),
        label,
        egui::FontId::proportional(LABEL_SIZE),
        FG,
        label_w,
    );
    let label_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
        galley.size(),
    );
    ui.painter()
        .galley(label_rect.min, galley, Color32::PLACEHOLDER);
    ui.interact(
        label_rect,
        ui.make_persistent_id(("row_label", label)),
        egui::Sense::hover(),
    )
    .on_hover_text(caption);

    // A child that allocates nothing in `ui`: the row above already took its
    // ROW_H, and `allocate_new_ui` would move the cursor back up to the
    // control's own bottom edge, shortening the row by the control's margin.
    let control_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + label_w + 24.0, rect.top()),
        rect.max,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(control_rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    // Held only while the control is laid out, so a control after the row
    // can't pick up its label.
    let row = RowLabel {
        label: label.to_owned(),
        caption: caption.to_owned(),
    };
    child.data_mut(|d| d.insert_temp(row_label_id(), row));
    control(&mut child);
    child.data_mut(|d| d.remove::<RowLabel>(row_label_id()));
}

/// One editable find/replace rule: an enable switch, the from/to fields, the
/// two match flags, and a remove button. Returns true when removal is asked.
///
/// The switch and fields take explicit ids under `ui.id()`, so the caller
/// scopes them to the rule with `push_id`. They must be explicit: egui derives
/// an auto id from a running per-frame counter, which shifts when an earlier
/// row goes away.
///
/// `number` is the rule's 1-based place in the list. Every rule's controls
/// look alike, so a screen reader hears it on each ("Rule 2 hears", "Remove
/// rule 2") to know which rule it is in.
pub(super) fn replacement_editor(
    ui: &mut egui::Ui,
    rule: &mut crate::config::Replacement,
    number: usize,
) -> bool {
    let mut remove = false;
    let field_w = 120.0;
    ui.horizontal(|ui| {
        // Drive gaps with explicit spacing so the row width is predictable
        // and doesn't wrap in the narrow window.
        ui.spacing_mut().item_spacing.x = 0.0;
        let id = ui.make_persistent_id("repl_enabled");
        if mini_switch(ui, rule.enabled, &format!("Rule {number}"), id) {
            rule.enabled = !rule.enabled;
        }
        ui.add_space(10.0);
        let from = ui.add_sized(
            [field_w, CONTROL_H],
            egui::TextEdit::singleline(&mut rule.from)
                .id_salt("repl_from")
                .hint_text(hint("hears…"))
                .vertical_align(egui::Align::Center),
        );
        name_control(&from, &format!("Rule {number} hears"));
        ui.add_space(8.0);
        ui.label(RichText::new("→").size(15.0).color(MUTED_FG));
        ui.add_space(8.0);
        let to = ui.add_sized(
            [field_w, CONTROL_H],
            egui::TextEdit::singleline(&mut rule.to)
                .id_salt("repl_to")
                .hint_text(hint("writes…"))
                .vertical_align(egui::Align::Center),
        );
        name_control(&to, &format!("Rule {number} writes"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let resp = ui.add(ghost_button("Remove", 72.0, CONTROL_H));
            name_control(&resp, &format!("Remove rule {number}"));
            if resp.clicked() {
                remove = true;
            }
        });
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        // Indent the flags so they sit under the fields, clear of the switch.
        ui.add_space(46.0);
        let whole = ui.checkbox(&mut rule.whole_word, "Whole word");
        name_control(&whole, &format!("Rule {number} whole word"));
        ui.add_space(14.0);
        let case = ui.checkbox(&mut rule.case_sensitive, "Match case");
        name_control(&case, &format!("Rule {number} match case"));
    });
    remove
}

/// Compact label-less toggle switch for inline use in list rows. Returns true
/// on click; the caller flips the bound value. `label` is never painted — it
/// is what a screen reader calls the switch.
fn mini_switch(ui: &mut egui::Ui, on: bool, label: &str, id: egui::Id) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 18.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    // A click flips it this frame, though the caller only flips the value after.
    announce_switch(&resp, on != resp.clicked(), label, None);
    paint_toggle(ui, rect, on, id, resp.hovered());
    focus_ring(ui, &resp, rect, rect.height() / 2.0);
    resp.clicked()
}

/// Full-row clickable toggle, ROW_H tall like `row`: the label on one line,
/// the caption in a tooltip. The whole row is the hit area; hover gives a
/// faint highlight so the affordance reads.
///
/// The label is elided against the width left after the toggle and a gutter,
/// so it can never slide under the switch.
pub(super) fn toggle_row(ui: &mut egui::Ui, value: &mut bool, label: &str, caption: &str) {
    let toggle_size = Vec2::new(32.0, 18.0);
    // Space between the text column and the toggle.
    let gutter = 24.0;

    let id = ui.make_persistent_id(("toggle_row", label));
    let total_w = ui.available_width();
    let text_w = total_w - toggle_size.x - gutter;
    let label_galley = elided_galley(
        ui.ctx(),
        label,
        egui::FontId::proportional(LABEL_SIZE),
        FG,
        text_w,
    );

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, ROW_H), egui::Sense::click());
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(caption);
    if resp.clicked() {
        *value = !*value;
    }
    announce_switch(&resp, *value, label, Some(caption));
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(id.with("hover"), resp.hovered(), 0.12);
    if hover_t > 0.0 {
        ui.painter().rect_filled(
            rect.expand2(Vec2::new(8.0, 0.0)),
            Rounding::same(RADIUS_SM),
            Color32::from_white_alpha((hover_t * 7.0) as u8),
        );
    }

    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - label_galley.size().y / 2.0),
        label_galley,
        Color32::PLACEHOLDER,
    );

    let toggle_rect = egui::Rect::from_min_size(
        egui::pos2(
            rect.right() - toggle_size.x - 2.0,
            rect.center().y - toggle_size.y / 2.0,
        ),
        toggle_size,
    );
    paint_toggle(ui, toggle_rect, *value, id, resp.hovered());
    // The whole row is the hit area, but the ring goes on the switch: that is
    // the part that reads as the control, and the row runs edge to edge.
    focus_ring(ui, &resp, toggle_rect, toggle_size.y / 2.0);
}

fn paint_toggle(ui: &mut egui::Ui, rect: egui::Rect, on: bool, id: egui::Id, hovered: bool) {
    let how_on = ui.ctx().animate_bool_with_time(id, on, 0.15);
    let bg = lerp_color(TOGGLE_OFF, TOGGLE_ON, how_on);
    let bg = if hovered { lighten(bg, 0.05) } else { bg };
    let painter = ui.painter();
    painter.rect_filled(rect, Rounding::same(rect.height() / 2.0), bg);

    let pad = 2.5;
    let knob_r = rect.height() / 2.0 - pad;
    let knob_x = egui::lerp(
        (rect.left() + pad + knob_r)..=(rect.right() - pad - knob_r),
        how_on,
    );
    let knob_pos = egui::pos2(knob_x, rect.center().y);
    painter.circle_filled(
        knob_pos + Vec2::new(0.0, 0.6),
        knob_r,
        Color32::from_black_alpha(60),
    );
    painter.circle_filled(knob_pos, knob_r, lerp_color(KNOB_OFF, KNOB_ON, how_on));
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let lerp = |x: u8, y: u8| ((x as f32) * (1.0 - t) + (y as f32) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

fn lighten(c: Color32, t: f32) -> Color32 {
    lerp_color(c, Color32::WHITE, t)
}

pub(super) fn installed_badge(ui: &mut egui::Ui, text: &str) {
    // Caller is in a right_to_left layout: text first (lands right), then the
    // dot to its left → [●] [Installed · 670 MB] flush right.
    ui.label(RichText::new(text).color(FG).size(13.0));
    ui.add_space(7.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, SUCCESS);
}

/// Primary (Save) button. Disabled when there's nothing to save; otherwise
/// the PRIMARY fill, which brightens on hover and darkens + scales down on
/// press.
pub(super) fn primary_button(text: &str, enabled: bool) -> impl egui::Widget + '_ {
    move |ui: &mut egui::Ui| {
        let size = Vec2::new(84.0, BUTTON_H);
        let sense = if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let (rect, resp) = ui.allocate_exact_size(size, sense);
        announce_button(&resp, enabled, text);
        let id = ui.make_persistent_id(("primary_btn", text));
        let pressed = enabled && resp.is_pointer_button_down_on();
        let press_t = ui.ctx().animate_bool_with_time(id, pressed, 0.07);
        let draw_rect = rect.shrink(press_t * 1.2);

        let fill = if !enabled {
            CONTROL_FILL
        } else if pressed {
            PRIMARY_PRESSED
        } else if resp.hovered() {
            PRIMARY_HOVER
        } else {
            PRIMARY
        };
        ui.painter()
            .rect_filled(draw_rect, Rounding::same(RADIUS), fill);
        let ink = if enabled { PRIMARY_FG } else { MUTED_FG };
        let galley =
            ui.painter()
                .layout_no_wrap(text.to_string(), egui::FontId::proportional(13.5), ink);
        let pos = draw_rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, Color32::PLACEHOLDER);
        focus_ring(ui, &resp, rect, RADIUS);
        if enabled {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            resp
        }
    }
}

/// Destructive action button (confirming a history wipe). Red fill that
/// brightens on hover and darkens + scales down on press — same metrics as the
/// primary button so the two line up in a dialog footer.
pub(super) fn destructive_button(text: &str) -> impl egui::Widget + '_ {
    move |ui: &mut egui::Ui| {
        let size = Vec2::new(84.0, BUTTON_H);
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        announce_button(&resp, true, text);
        let id = ui.make_persistent_id(("destructive_btn", text));
        let pressed = resp.is_pointer_button_down_on();
        let press_t = ui.ctx().animate_bool_with_time(id, pressed, 0.07);
        let draw_rect = rect.shrink(press_t * 1.2);

        let fill = if pressed {
            DESTRUCTIVE_PRESSED
        } else if resp.hovered() {
            DESTRUCTIVE_HOVER
        } else {
            DESTRUCTIVE
        };
        ui.painter()
            .rect_filled(draw_rect, Rounding::same(RADIUS), fill);
        let galley = ui.painter().layout_no_wrap(
            text.to_string(),
            egui::FontId::proportional(13.5),
            DESTRUCTIVE_FG,
        );
        let pos = draw_rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, Color32::PLACEHOLDER);
        focus_ring(ui, &resp, rect, RADIUS);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

/// Outline button: bordered, transparent fill, fills with the neutral accent
/// on hover. The secondary action wherever there is one.
pub(super) fn ghost_button(text: &str, width: f32, height: f32) -> impl egui::Widget + '_ {
    move |ui: &mut egui::Ui| {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click());
        announce_button(&resp, true, text);
        let fill = if resp.is_pointer_button_down_on() {
            CONTROL_HOVER
        } else if resp.hovered() {
            SELECTED_BG
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
        ui.painter()
            .rect_stroke(rect, Rounding::same(RADIUS), input_border());
        let color = if resp.hovered() { FG } else { MUTED_FG };
        let galley =
            ui.painter()
                .layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), color);
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, Color32::PLACEHOLDER);
        focus_ring(ui, &resp, rect, RADIUS);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

pub(super) fn divider(ui: &mut egui::Ui) {
    let avail = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail, 1.0), egui::Sense::hover());
    ui.painter()
        .hline(rect.left()..=rect.right(), rect.center().y, border());
}

/// Lay `add` out in a child `Ui` that, while `inert`, takes no input — no
/// focus, no clicks, no keys — yet paints exactly as it otherwise would. A
/// widget that had focus surrenders it, so Space/Enter can't reach it either.
///
/// The child is disabled through `UiBuilder::disabled`, not `Ui::disable` (or
/// `add_enabled_ui`, which calls it): in egui 0.29 only the latter fades what
/// it paints. The child is there whether or not `inert` is set, so the ids of
/// everything inside don't change when a dialog opens.
pub(super) fn inert_if<R>(
    ui: &mut egui::Ui,
    inert: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let builder = if inert {
        egui::UiBuilder::new().disabled()
    } else {
        egui::UiBuilder::new()
    };
    ui.scope_builder(builder, add).inner
}

/// Dimmed-scrim modal: paints a click-to-dismiss scrim above the panels and
/// one centred 360px card above that, in the house dialog frame. Returns
/// true when the scrim was clicked. Every dialog shares this, through
/// `dialog`, so the chrome can't drift apart.
fn modal_card(ctx: &egui::Context, id: &str, body: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut scrim_clicked = false;
    let screen = ctx.screen_rect();
    // Neither the scrim nor its Area is a Tab stop — both default to a
    // focusable sense, and Space on a focused scrim cancels the dialog.
    egui::Area::new(egui::Id::new((id, "scrim")))
        .sense(egui::Sense::hover())
        .order(egui::Order::Middle)
        .fixed_pos(screen.left_top())
        .show(ctx, |ui| {
            let sense = egui::Sense {
                focusable: false,
                ..egui::Sense::click()
            };
            let r = ui.allocate_rect(screen, sense);
            ui.painter()
                .rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha(160));
            if r.clicked() {
                scrim_clicked = true;
            }
        });

    // An Area in a Frame rather than a Window: a Window's Area senses clicks,
    // which makes the card itself a Tab stop with no ring. A hover-only Area
    // still keeps clicks on the card from reaching the scrim beneath.
    egui::Area::new(egui::Id::new((id, "card")))
        .sense(egui::Sense::hover())
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            Frame::default()
                .fill(SIDEBAR_BG)
                .stroke(border())
                .rounding(Rounding::same(RADIUS))
                .inner_margin(Margin::same(20.0))
                .shadow(egui::epaint::Shadow {
                    offset: [0.0, 12.0].into(),
                    blur: 48.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(160),
                })
                .show(ui, |ui| {
                    ui.set_width(360.0);
                    let [start, end] = focus_trap::ends(id);
                    focus_trap::stop(ui, start);
                    body(ui);
                    focus_trap::stop(ui, end);
                });
        });
    scrim_clicked
}

/// A dialog on a `modal_card`: its title, a message under it, then `body` —
/// the dialog's own controls and its buttons — which returns what was chosen
/// this frame. A click on the scrim with nothing chosen is `cancel`.
pub(super) fn dialog<A>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    message: &str,
    cancel: A,
    body: impl FnOnce(&mut egui::Ui) -> Option<A>,
) -> Option<A> {
    let mut chosen = None;
    let scrim_clicked = modal_card(ctx, id, |ui| {
        ui.label(RichText::new(title).size(15.0).strong().color(FG));
        ui.add_space(4.0);
        ui.label(RichText::new(message).size(12.0).color(MUTED_FG));
        chosen = body(ui);
    });
    match chosen {
        None if scrim_clicked => Some(cancel),
        chosen => chosen,
    }
}

/// A dialog's button row, under its message: right-aligned, the first button
/// added rightmost. Its height is pinned: an unconstrained right_to_left
/// layout fills the window's whole available rect and balloons the card.
pub(super) fn dialog_buttons(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(18.0);
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), BUTTON_H),
        egui::Layout::right_to_left(egui::Align::Center),
        add,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row widths an option row is actually allocated. `combo_item` measures
    /// against `ui.available_width()` *inside* the popup, which is CONTROL_W
    /// less the popup frame's margins — so the tests span from CONTROL_W down
    /// to a comfortably narrower row rather than assuming the ideal one.
    const ROW_WIDTHS: [f32; 3] = [CONTROL_W, CONTROL_W - 8.0, CONTROL_W - 24.0];

    /// A context with fonts loaded. `RawInput::default()` leaves
    /// `max_texture_side` unset, and a zero-sized atlas lays every glyph out at
    /// zero width — every measurement then "fits" and the test proves nothing.
    fn font_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        let _ = ctx.run(
            egui::RawInput {
                max_texture_side: Some(2048),
                ..Default::default()
            },
            |_| {},
        );
        ctx
    }

    /// A label that fits its row is untouched: no ellipsis, and it reports no
    /// cut, so the caller shows no tooltip.
    #[test]
    fn a_short_option_label_is_left_alone() {
        let ctx = font_ctx();
        for row_w in ROW_WIDTHS {
            for label in ["Hold", "Toggle", "System default"] {
                let (g, cut) = middle_elided_galley(
                    &ctx,
                    label,
                    egui::FontId::proportional(13.0),
                    FG,
                    combo_item_text_w(row_w),
                );
                assert!(!cut, "{label:?} fits a {row_w}px row and stays whole");
                assert_eq!(visible(&g), label);
            }
        }
    }

    /// A label long enough to reach the check is cut short of it — the row
    /// reserves the check column whether or not it is the selected row, so
    /// nothing shifts as the selection moves.
    #[test]
    fn a_label_stops_short_of_the_check_column() {
        let ctx = font_ctx();
        for row_w in ROW_WIDTHS {
            let (g, _) = middle_elided_galley(
                &ctx,
                "Microfoonmatrix (Intel® Smart Sound Technologie)",
                egui::FontId::proportional(13.0),
                FG,
                combo_item_text_w(row_w),
            );
            // The label starts at COMBO_ITEM_INSET from the row's left edge;
            // the check's leading edge sits COMBO_ITEM_CHECK_INSET +
            // COMBO_ITEM_CHECK_REACH in from its right — the same arithmetic
            // `combo_item` paints with.
            let label_right = COMBO_ITEM_INSET + g.size().x;
            let check_left = row_w - COMBO_ITEM_CHECK_INSET - COMBO_ITEM_CHECK_REACH;
            assert!(
                label_right <= check_left,
                "in a {row_w}px row the label ends at {label_right}, check starts at {check_left}"
            );
        }
    }

    /// What a user actually reads: the glyphs laid out, not the source text.
    /// A truncated galley keeps the whole string in `text()`, so asserting on
    /// that would pass no matter where the cut landed.
    fn visible(g: &egui::Galley) -> String {
        g.rows[0].glyphs.iter().map(|gl| gl.chr).collect()
    }

    const LONG: &str = "Microfoonmatrix (Intel® Smart Sound Technologie voor digitale microfoons)";

    /// A name too long for its row keeps both ends — the opening says what kind
    /// of device it is, the closing is what tells it from its neighbour.
    #[test]
    fn a_cut_label_keeps_both_ends() {
        let ctx = font_ctx();
        for row_w in ROW_WIDTHS {
            let max = combo_item_text_w(row_w);
            let (g, cut) =
                middle_elided_galley(&ctx, LONG, egui::FontId::proportional(13.0), FG, max);
            let seen = visible(&g);
            assert!(cut, "a 72-char device name must not fit {max}px");
            assert!(g.size().x <= max, "{seen:?} is wider than its {max}px row");
            assert!(
                seen.starts_with("Micro"),
                "{seen:?} should open with the real name"
            );
            assert!(
                seen.ends_with("microfoons)"),
                "{seen:?} should close with the real name's tail"
            );
            let cuts = seen.chars().filter(|c| *c == '…').count();
            assert_eq!(
                cuts, 1,
                "{seen:?} should lose exactly one run, in the middle"
            );
        }
    }

    /// The reason the cut is in the middle at all. Two Realtek entries differing
    /// only in a trailing "2" are one row apart in the popup; a trailing cut
    /// lands before the digit and draws them identically.
    #[test]
    fn two_names_differing_only_at_the_end_stay_apart() {
        let ctx = font_ctx();
        let font = egui::FontId::proportional(13.0);
        for row_w in ROW_WIDTHS {
            let max = combo_item_text_w(row_w);
            let one = "Microphone Array (Realtek(R) Audio)";
            let two = "Microphone Array (Realtek(R) Audio 2)";
            let (g1, _) = middle_elided_galley(&ctx, one, font.clone(), FG, max);
            let (g2, _) = middle_elided_galley(&ctx, two, font.clone(), FG, max);
            assert_ne!(
                visible(&g1),
                visible(&g2),
                "two devices a digit apart must not draw the same in a {row_w}px row"
            );
        }
    }

    /// A row too narrow for even a bare `…` degrades to the trailing cut rather
    /// than painting outside itself — the property the popup depends on.
    #[test]
    fn a_hopeless_row_still_stays_inside_itself() {
        let ctx = font_ctx();
        for max in [0.0, 1.0, 4.0, 9.0] {
            let (g, cut) =
                middle_elided_galley(&ctx, LONG, egui::FontId::proportional(13.0), FG, max);
            assert!(cut, "nothing of a 72-char name fits {max}px whole");
            assert!(
                g.size().x <= max,
                "galley {} escaped its {max}px row",
                g.size().x
            );
        }
    }

    /// A hotkey error quotes what was typed, and what was typed can be one
    /// long run with nowhere to wrap. The message still stays in the control
    /// column instead of running off the pane's right edge.
    #[test]
    fn a_field_error_stays_inside_the_control_column() {
        let ctx = font_ctx();
        let typed = "Ctrl+Bakslashbakslashbakslashbakslashbakslashbakslash";
        let msg = crate::hotkey::parse(typed).unwrap_err().to_string();
        let g = field_error_galley(&ctx, &msg);
        assert!(g.rows.len() > 1, "{msg:?} is too long for one line");
        assert!(
            g.size().x <= CONTROL_W,
            "error galley {} wider than the {CONTROL_W}px column",
            g.size().x
        );
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Every focusable custom control, top to bottom.
    const CONTROLS: [&str; 7] = [
        "nav",
        "toggle row",
        "mini switch",
        "key opener",
        "primary",
        "destructive",
        "ghost",
    ];

    /// One frame of `controls`.
    fn controls_frame(ctx: &egui::Context, events: Vec<egui::Event>) -> [bool; CONTROLS.len()] {
        let mut hit = [false; CONTROLS.len()];
        let input = egui::RawInput {
            events,
            max_texture_side: Some(2048),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| hit = controls(ui));
        });
        hit
    }

    /// `CONTROLS`, with a disabled Save among them. Returns which ones were
    /// activated, in order.
    fn controls(ui: &mut egui::Ui) -> [bool; CONTROLS.len()] {
        let mut hit = [false; CONTROLS.len()];
        hit[0] = nav_item(ui, "Recording", false);
        let mut on = false;
        toggle_row(ui, &mut on, "Launch at login", "Start Draft with Windows.");
        hit[1] = on;
        hit[2] = mini_switch(ui, false, "Rule enabled", egui::Id::new("mini"));
        hit[3] = key_opener(ui, true);
        // Disabled: nothing to do, so nothing to land on.
        ui.add(primary_button("Save", false));
        hit[4] = ui.add(primary_button("Apply", true)).clicked();
        hit[5] = ui.add(destructive_button("Clear")).clicked();
        hit[6] = ui.add(ghost_button("Close", 76.0, BUTTON_H)).clicked();
        hit
    }

    /// Tab walks the custom controls top to bottom — skipping a disabled
    /// button — and Space or Enter on the focused one activates it, and only it.
    #[test]
    fn tab_reaches_every_custom_control_and_space_or_enter_activates_it() {
        let ctx = font_ctx();
        controls_frame(&ctx, vec![]);
        for (i, name) in CONTROLS.iter().enumerate() {
            controls_frame(&ctx, vec![key(egui::Key::Tab)]);
            let press = if i % 2 == 0 {
                egui::Key::Space
            } else {
                egui::Key::Enter
            };
            let hit = controls_frame(&ctx, vec![key(press)]);
            let mut want = [false; CONTROLS.len()];
            want[i] = true;
            assert_eq!(hit, want, "tab #{} should land on the {name}", i + 1);
        }
    }

    /// The scrim is a click target, not a control: Tab passes it by for the
    /// dialog's own buttons, so Space can't land on it and cancel the dialog.
    #[test]
    fn tab_passes_over_a_modal_scrim_to_the_dialog() {
        let ctx = font_ctx();
        let mut trap = focus_trap::FocusTrap::default();
        // One frame as the app runs it: the trap feeds in a replayed press
        // before, and checks where Tab left focus after.
        let mut frame = |events| {
            let (mut dismissed, mut ok) = (false, false);
            let mut input = egui::RawInput {
                events,
                max_texture_side: Some(2048),
                ..Default::default()
            };
            trap.before_frame(&mut input);
            let _ = ctx.run(input, |ctx| {
                dismissed = modal_card(ctx, "dialog", |ui| {
                    ok = ui.add(ghost_button("OK", 76.0, BUTTON_H)).clicked();
                });
                trap.after_frame(ctx, Some("dialog"));
            });
            (dismissed, ok)
        };
        // Two frames to settle: an Area's first is an invisible sizing pass.
        frame(vec![]);
        frame(vec![]);
        frame(vec![key(egui::Key::Tab)]);
        frame(vec![]);
        assert_eq!(
            frame(vec![key(egui::Key::Space)]),
            (false, true),
            "the first Tab reaches OK, and Space presses it"
        );
    }

    /// A click on the card stays with the dialog; only one on the scrim
    /// around it dismisses.
    #[test]
    fn only_a_click_outside_the_card_dismisses_it() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(760.0, 560.0));
        let click_at = |pos: egui::Pos2| {
            let ctx = font_ctx();
            let mut dismissed = false;
            let clicks = [
                vec![egui::Event::PointerMoved(pos)],
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ];
            for events in [vec![], vec![]].into_iter().chain(clicks) {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    max_texture_side: Some(2048),
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    dismissed |= modal_card(ctx, "dialog", |ui| {
                        ui.label("Clear history?");
                    });
                });
            }
            dismissed
        };
        assert!(!click_at(screen.center()), "a click on the card");
        assert!(click_at(egui::pos2(20.0, 20.0)), "a click on the scrim");
    }

    /// Rects of every stroked rect shape painted with the focus-ring colour.
    fn rings(out: &egui::FullOutput) -> Vec<egui::Rect> {
        out.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.stroke.width > 0.0 && r.stroke.color == FOCUS_RING => {
                    Some(r.rect.expand(r.stroke.width / 2.0))
                }
                _ => None,
            })
            .collect()
    }

    /// A focused control draws one ring; an unfocused one draws none. The ring
    /// is paint, not layout — the control keeps its rect — and stays within
    /// egui's clip margin of it, so a control flush with a scroll area's edge
    /// isn't left with half a ring.
    #[test]
    fn a_focused_control_is_ringed_without_moving_anything() {
        let ctx = font_ctx();
        // Where the layout cursor sits after each control: a ring that took
        // room would move every one after it.
        let run = |events| {
            let mut after = Vec::new();
            let out = ctx.run(
                egui::RawInput {
                    events,
                    max_texture_side: Some(2048),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        nav_item(ui, "Recording", false);
                        after.push(ui.cursor().min);
                        toggle_row(ui, &mut false, "Launch at login", "Start with Windows.");
                        after.push(ui.cursor().min);
                        mini_switch(ui, false, "Rule enabled", egui::Id::new("mini"));
                        after.push(ui.cursor().min);
                        key_opener(ui, false);
                        after.push(ui.cursor().min);
                        ui.add(primary_button("Apply", true));
                        after.push(ui.cursor().min);
                        ui.add(destructive_button("Clear"));
                        after.push(ui.cursor().min);
                        ui.add(ghost_button("Close", 76.0, BUTTON_H));
                        after.push(ui.cursor().min);
                    });
                },
            );
            (out, after)
        };
        let (unfocused, layout) = run(vec![]);
        assert!(rings(&unfocused).is_empty(), "no focus, no ring");
        let margin = ctx.style().visuals.clip_rect_margin;

        for name in CONTROLS {
            let (out, after) = run(vec![key(egui::Key::Tab)]);
            let id = ctx.memory(|m| m.focused()).expect("tab focuses something");
            let rect = ctx.read_response(id).expect("focused widget").rect;
            let rings = rings(&out);
            assert_eq!(rings.len(), 1, "the focused {name} draws one ring");
            assert!(
                rect.expand(margin).contains_rect(rings[0]),
                "the {name}'s ring {:?} reaches past {rect:?} + {margin}px",
                rings[0]
            );
            assert_eq!(after, layout, "focusing the {name} moved the layout");
        }
    }

    use egui::accesskit::{Action, Node, Role, Toggled};

    /// The AccessKit nodes one frame of `build` hands a screen reader.
    fn a11y_nodes(mut build: impl FnMut(&mut egui::Ui)) -> Vec<Node> {
        let ctx = font_ctx();
        ctx.enable_accesskit();
        let out = ctx.run(
            egui::RawInput {
                max_texture_side: Some(2048),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, &mut build);
            },
        );
        let update = out.platform_output.accesskit_update.expect("accesskit on");
        update.nodes.into_iter().map(|(_, n)| n).collect()
    }

    /// The one node of `role` a screen reader would announce as `name`.
    fn named<'a>(nodes: &'a [Node], role: Role, name: &str) -> &'a Node {
        let found: Vec<_> = nodes
            .iter()
            .filter(|n| n.role() == role && n.name() == Some(name))
            .collect();
        assert_eq!(found.len(), 1, "one {role:?} named {name:?}");
        found[0]
    }

    /// A switch is announced as one, named by its row, and says on or off.
    #[test]
    fn a_switch_reports_its_label_and_whether_it_is_on() {
        let nodes = a11y_nodes(|ui| {
            toggle_row(ui, &mut true, "Launch at login", "Start with Windows.");
            mini_switch(ui, false, "Rule enabled", egui::Id::new("mini"));
        });
        let row = named(&nodes, Role::Switch, "Launch at login");
        assert_eq!(row.toggled(), Some(Toggled::True));
        assert_eq!(row.description(), Some("Start with Windows."));
        let mini = named(&nodes, Role::Switch, "Rule enabled");
        assert_eq!(mini.toggled(), Some(Toggled::False));
    }

    /// A rail item is announced with the Tab role, and the current pane's is
    /// the selected one.
    #[test]
    fn a_rail_item_reports_whether_it_is_selected() {
        let nodes = a11y_nodes(|ui| {
            nav_item(ui, "Recording", true);
            nav_item(ui, "Pill", false);
        });
        assert_eq!(
            named(&nodes, Role::Tab, "Recording").is_selected(),
            Some(true)
        );
        assert_eq!(named(&nodes, Role::Tab, "Pill").is_selected(), Some(false));
    }

    /// A dropdown in a row is named by the row, described by its caption, and
    /// reports the option it currently shows.
    #[test]
    fn a_dropdown_reports_its_row_label_and_current_option() {
        let nodes = a11y_nodes(|ui| {
            row(ui, "Activation", "Hold the key, or tap to toggle.", |ui| {
                let mut v = 1;
                combo(ui, "activation", &mut v, &[(0, "Hold"), (1, "Toggle")]);
            });
        });
        let combo = named(&nodes, Role::ComboBox, "Activation");
        assert_eq!(combo.value(), Some("Toggle"));
        assert_eq!(combo.description(), Some("Hold the key, or tap to toggle."));
    }

    /// An option row says whether it is the current value.
    #[test]
    fn an_option_row_reports_whether_it_is_selected() {
        let nodes = a11y_nodes(|ui| {
            combo_item(ui, "Hold", false);
            combo_item(ui, "Toggle", true);
        });
        let hold = named(&nodes, Role::ListBoxOption, "Hold");
        assert_eq!(hold.is_selected(), Some(false));
        let toggle = named(&nodes, Role::ListBoxOption, "Toggle");
        assert_eq!(toggle.is_selected(), Some(true));
    }

    /// A text field and the key opener in rows are named by the row; the
    /// opener says whether a key is set.
    #[test]
    fn row_controls_are_named_by_their_row() {
        let nodes = a11y_nodes(|ui| {
            row(ui, "Hotkey", "Push-to-talk key combination.", |ui| {
                text_input(
                    ui,
                    &mut "Ctrl+Backslash".into(),
                    "Ctrl+Backslash",
                    CONTROL_W,
                    None,
                );
            });
            row(
                ui,
                "API key",
                "Stored in Windows Credential Manager.",
                |ui| {
                    key_opener(ui, true);
                },
            );
        });
        named(&nodes, Role::TextInput, "Hotkey");
        let opener = named(&nodes, Role::Button, "API key");
        assert_eq!(opener.value(), Some("Configured"));
    }

    /// A dropdown that can't be opened is still named by its row, says what
    /// it holds, and says it is off.
    #[test]
    fn a_disabled_dropdown_is_named_by_its_row_and_announced_off() {
        let nodes = a11y_nodes(|ui| {
            row(ui, "Model", "The model that answers.", |ui| {
                disabled_combo(ui, "qwen");
            });
        });
        let combo = named(&nodes, Role::ComboBox, "Model");
        assert_eq!(combo.value(), Some("qwen"));
        assert!(combo.is_disabled());
    }

    /// A rejected field says why, in place of the row's caption.
    #[test]
    fn an_invalid_field_reports_its_error() {
        let nodes = a11y_nodes(|ui| {
            row(ui, "Hotkey", "Push-to-talk key combination.", |ui| {
                text_input(ui, &mut "Ctrl+".into(), "", CONTROL_W, Some("No key"));
            });
        });
        let field = named(&nodes, Role::TextInput, "Hotkey");
        assert_eq!(field.description(), Some("No key"));
        assert_eq!(field.invalid(), Some(egui::accesskit::Invalid::True));
    }

    /// Every rule's controls look alike, so each says which rule it is in.
    #[test]
    fn a_rule_s_controls_say_which_rule_they_belong_to() {
        let nodes = a11y_nodes(|ui| {
            let mut rule = crate::config::Replacement::default();
            ui.push_id(1, |ui| replacement_editor(ui, &mut rule, 2));
        });
        named(&nodes, Role::Switch, "Rule 2");
        named(&nodes, Role::TextInput, "Rule 2 hears");
        named(&nodes, Role::TextInput, "Rule 2 writes");
        named(&nodes, Role::CheckBox, "Rule 2 whole word");
        named(&nodes, Role::CheckBox, "Rule 2 match case");
        named(&nodes, Role::Button, "Remove rule 2");
    }

    /// A progress bar says what is in progress and how far along it is.
    #[test]
    fn a_progress_bar_reports_how_far_along_it_is() {
        let nodes = a11y_nodes(|ui| {
            progress_bar(ui, "Downloading local model", 0.42, "280 of 670 MB");
        });
        let bar = named(&nodes, Role::ProgressIndicator, "Downloading local model");
        assert_eq!(bar.numeric_value(), Some(42.0));
        assert_eq!(bar.value(), Some("280 of 670 MB"));
    }

    /// Buttons say what they do, and a Save with nothing to save says it is
    /// unavailable.
    #[test]
    fn a_button_reports_its_text_and_whether_it_is_enabled() {
        let nodes = a11y_nodes(|ui| {
            ui.add(primary_button("Save", false));
            ui.add(destructive_button("Clear"));
            ui.add(ghost_button("Close", 76.0, BUTTON_H));
        });
        assert!(named(&nodes, Role::Button, "Save").is_disabled());
        assert!(!named(&nodes, Role::Button, "Clear").is_disabled());
        named(&nodes, Role::Button, "Close");
    }

    /// Nothing Tab can reach is announced without a name.
    #[test]
    fn every_focusable_control_has_a_name() {
        let nodes = a11y_nodes(|ui| {
            controls(ui);
        });
        let focusable: Vec<_> = nodes
            .iter()
            .filter(|n| n.supports_action(Action::Focus))
            .collect();
        assert!(focusable.len() >= CONTROLS.len());
        for n in focusable {
            assert!(
                n.name().is_some_and(|s| !s.is_empty()),
                "a focusable {:?} has no name",
                n.role()
            );
        }
    }
}
