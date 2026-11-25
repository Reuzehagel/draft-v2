// tiny-skia renderer for the pill. Produces a premultiplied BGRA byte buffer
// suitable for UpdateLayeredWindow with AC_SRC_ALPHA.
//
// There is exactly one entry point, [`draw`], and it draws whatever [`Geom`] it
// is handed. Per-mode renderers are gone: the mode's *appearance* is its Geom
// (see `pill::geom`), and a frame mid-transition is a Geom that belongs to no
// mode at all — which a `draw_recording`/`draw_success` split has no way to
// express.
//
// The Geom is drawn centred in the *pill's band* — the bottom `PILL_BAND_H` of
// the surface — rather than filling the pixmap. The window sits at a fixed
// envelope, so a 36x10 nub, a 62x28 recording pill and a 118x32 button bar are
// the same window with different pixels in it — nothing is resized, moved, or
// reallocated to run an animation.
//
// Above that band is the label (#46), which is why the band is not the whole
// surface: `geom::pill_centre_y` is where every length below is measured from,
// and `pm.height() / 2.0` is a bug here.
//
// Two things the Geom does not carry. Which button the cursor is on is
// per-button state a single whole-pill Geom cannot express (#29), so it arrives
// beside it as a `Slot` per button. What the label says is a second surface
// with its own clock — a flash outlives the hover under it — so it arrives as a
// `Fade`.

use crate::pill::buttons::{
    check_centre, Action, BodyStyle, Button, BAR_H, BUTTONS, BUTTON_COUNT, CENTRE, CHECK_BUTTON,
    CHECK_BUTTONS, CHECK_CLAIM, CHECK_GLYPH_BOX, GLYPH_BOX, UNIFIED_SLOT_W,
};
use crate::pill::geom::{
    label_centre_y, pill_centre_y, Geom, Rgb, Slot, Slots, BODY, HAIRLINE, HAIRLINE_A,
    INDICATOR_INSET, LABEL_H, LABEL_PAD_X, LABEL_PX, LABEL_TEXT, LABEL_TEXT_A, PILL_FILL_A,
    WAVE_BAR_W, WAVE_CLEAR, WAVE_CLEAR_MAX, WAVE_GAP, WAVE_MAX_H, WAVE_MIN_H,
};
use crate::pill::icons;
use crate::pill::label::Fade;
use crate::pill::scope::Field;
use crate::pill::shape::rounded_rect;
use crate::pill::text;
use crate::pill::BAR_COUNT;
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Shader, Stroke, Transform,
};

/// Every length the bar row is drawn from: the row's own metric at this frame's
/// `scale`, held inside the body the Geom describes.
///
/// The body is an input twice over and a *dimension* neither time — it says how
/// tall a bar may be before it fouls the hairline, and (through
/// [`Bars::fitted`]) how wide the row may be before it leaves the body. What a
/// bar actually measures is the same at every size.
struct Bars {
    bar_w: f32,
    bar_gap: f32,
    bar_min_h: f32,
    bar_max_h: f32,
}

impl Bars {
    fn new(scale: f32, body_h: f32) -> Self {
        // On a body short enough that the authored height no longer clears its
        // own inset, the body wins: bars never poke through the hairline.
        let clear = (WAVE_CLEAR * scale).min(body_h * WAVE_CLEAR_MAX);
        let bar_max_h = (WAVE_MAX_H * scale).min((body_h - 2.0 * clear).max(0.0));
        Self {
            bar_w: WAVE_BAR_W * scale,
            bar_gap: WAVE_GAP * scale,
            bar_min_h: (WAVE_MIN_H * scale).min(bar_max_h),
            bar_max_h,
        }
    }

    /// Total width of a row of `count` bars, gaps included.
    fn span(&self, count: usize) -> f32 {
        count as f32 * self.bar_w + count.saturating_sub(1) as f32 * self.bar_gap
    }

    /// The same row squeezed into `span`, if it does not already fit.
    ///
    /// A **clamp for pathological sizes**, not the thing that sets the look.
    /// Seven bars at the authored metric span ~23, which is inside every span
    /// the pill ever leaves the row — the click-started pill's 34 between the
    /// discs is the narrowest of them. It binds only on a body far smaller than
    /// any mode, which the morph does not pass through but which a future one
    /// could. Scaled uniformly rather than clipped or re-gapped: what makes the
    /// row read as a waveform at any size at all is that its bars and gaps keep
    /// their ratio to each other.
    fn fitted(self, span: f32, count: usize) -> Self {
        let have = self.span(count);
        if have <= span || have <= 0.0 {
            return self;
        }
        let k = (span / have).max(0.0);
        Self {
            bar_w: self.bar_w * k,
            bar_gap: self.bar_gap * k,
            ..self
        }
    }
}

/// The pill's centre in `pm`, in device pixels — horizontally the surface's
/// middle, vertically the [`pill_centre_y`] band anchor.
///
/// The one place either is worked out. `pm.height() / 2.0` was that answer
/// until #46 put the label above the pill, and it is now wrong everywhere; a
/// single derivation is what stops it coming back in one caller.
fn centre(pm: &Canvas, scale: f32) -> (f32, f32) {
    (
        pm.width() as f32 / 2.0,
        pill_centre_y(pm.height() as f32, scale),
    )
}

/// The pixmap a frame is drawn into, and the part of it the frame touched.
///
/// Every mark [`draw`] makes goes through here, so the bounds are the union of
/// what was actually painted rather than a second derivation of the layout —
/// a hand-kept list of "where the pill can be" would drift from the renderer
/// the first time a mark moved. They are what lets `pill::surface` clear,
/// resolve and present only the pixels a frame could have changed (#106).
struct Canvas<'a> {
    pm: &'a mut Pixmap,
    drawn: Option<Rect>,
}

impl Canvas<'_> {
    fn width(&self) -> u32 {
        self.pm.width()
    }

    fn height(&self) -> u32 {
        self.pm.height()
    }

    fn fill_path(&mut self, path: &Path, paint: &Paint, rule: FillRule, ts: Transform) {
        if invisible(paint) {
            return;
        }
        self.mark(path.bounds(), ts, 0.0);
        self.pm.fill_path(path, paint, rule, ts, None);
    }

    fn stroke_path(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, ts: Transform) {
        if invisible(paint) {
            return;
        }
        // A whole width past the centreline, not half: a miter reaches further
        // than the stroke's half-width at a corner.
        self.mark(path.bounds(), ts, stroke.width);
        self.pm.stroke_path(path, paint, stroke, ts, None);
    }

    fn fill_rect(&mut self, rect: Rect, paint: &Paint, ts: Transform) {
        if invisible(paint) {
            return;
        }
        self.mark(rect, ts, 0.0);
        self.pm.fill_rect(rect, paint, ts, None);
    }

    /// Grow the drawn bounds by `r` under `ts`, `outset` further for a stroke,
    /// and a pixel more for the anti-aliased edge fading out past the geometry.
    fn mark(&mut self, r: Rect, ts: Transform, outset: f32) {
        // The stroke's outset is in the path's own units, so it is added
        // before the transform — a scaled stroke is scaled wider. The
        // anti-aliased pixel is in device pixels, so it is added after.
        let Some(r) = Rect::from_ltrb(
            r.left() - outset,
            r.top() - outset,
            r.right() + outset,
            r.bottom() + outset,
        )
        .and_then(|r| r.transform(ts)) else {
            return;
        };
        let (l, t, rr, b) = (
            r.left() - 1.0,
            r.top() - 1.0,
            r.right() + 1.0,
            r.bottom() + 1.0,
        );
        let joined = match self.drawn {
            Some(d) => Rect::from_ltrb(
                l.min(d.left()),
                t.min(d.top()),
                rr.max(d.right()),
                b.max(d.bottom()),
            ),
            None => Rect::from_ltrb(l, t, rr, b),
        };
        if joined.is_some() {
            self.drawn = joined;
        }
    }
}

/// A solid paint at alpha 0, which draws nothing. Skipped rather than painted,
/// so a mark faded all the way out — `Hidden`'s body, a label gone blank —
/// does not count as drawn and keep its pixels in every frame's damage.
fn invisible(paint: &Paint) -> bool {
    matches!(paint.shader, Shader::SolidColor(c) if c.alpha() <= 0.0)
}

/// The body a Geom draws at a scale, in device pixels.
struct Body {
    /// The hairline's width.
    border_w: f32,
    /// How far the stroke's centreline sits inside the Geom's rect.
    ///
    /// Half the border width PLUS a ~1px transparent margin. The margin is
    /// what stops the outer edge looking pixelated: a centred stroke ending
    /// exactly at the body's boundary has its anti-aliased falloff clipped
    /// (nowhere to fade into), so the curve stair-steps. The margin gives that
    /// falloff room inside the pixmap — and every flanker island gets the same
    /// one, for the same reason.
    inset: f32,
    w: f32,
    h: f32,
    radius: f32,
}

/// The body `geom` draws at `scale`.
fn body_of(geom: &Geom, scale: f32) -> Body {
    let border_w = (geom.border_w * scale).max(1.0);
    let inset = border_w * 0.5 + scale;
    let w = (geom.w * scale - 2.0 * inset).max(0.0);
    let h = (geom.h * scale - 2.0 * inset).max(0.0);
    Body {
        border_w,
        inset,
        w,
        h,
        radius: (geom.radius * scale).min(h / 2.0).min(w / 2.0),
    }
}

/// One frame's whole input: everything [`draw`] reads, and nothing else.
///
/// The [`Geom`] is the pill's appearance, and the rest is what it does not
/// carry. Which button the cursor is on is per-button state a single
/// whole-pill Geom cannot express (#29), so it arrives beside it as a `Slot`
/// per button. What the label says is a second surface with its own clock — a
/// flash outlives the hover under it — so it arrives as a `Fade`.
///
/// `style` is the only one the user chooses. It cannot be a Geom field — a body
/// style is not interpolable, and a frame mid-morph belongs to no mode to read
/// it off — so it rides beside the Geom too.
///
/// `Copy`, so a window can keep the last one to push again unchanged: a re-push
/// must reproduce the pixels already on screen, not derive a fresh frame from a
/// newer clock.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Frame {
    pub geom: Geom,
    /// The waveform's bar heights, as 0..1 amplitudes — drawn at the Geom's
    /// bar opacity, and not at all while that is 0. An array rather than a
    /// slice: the row is a fixed length, and every frame of a recording hands
    /// one over, which is no place to allocate (#106).
    pub bars: [f32; BAR_COUNT],
    /// The dot field, drawn in place of the bars when there is one.
    pub field: Option<Field>,
    pub slots: Slots,
    pub label: Fade,
    pub style: BodyStyle,
}

#[cfg(test)]
impl Frame {
    /// `geom` in `style` with nothing else going on: a flat row, every button
    /// live and unlit, and no label.
    pub fn of(geom: Geom, style: BodyStyle) -> Self {
        Self {
            geom,
            bars: [0.0; BAR_COUNT],
            field: None,
            slots: [Slot::default(); BUTTON_COUNT],
            label: Fade {
                from: None,
                to: None,
                t: 1.0,
            },
            style,
        }
    }
}

/// Draw one frame: the Geom's body centred in `pm`, with the bars drawn
/// across it at the Geom's bar opacity.
///
/// `scale` is the DPI/supersample factor. It governs the hairline's width and
/// the transparent margin around the body, both of which are device-pixel
/// quantities rather than proportional ones; every other length comes off the
/// Geom, which is already in logical pixels and is multiplied up here.
///
/// The body style buys **one** branch: whether the flankers are shapes of their own, and
/// therefore where each button sits. Everything past that — the indicator, the
/// glyphs, their emphasis — is the same code drawing the same marks. Unified
/// gets no extra pass, which is the whole of "it costs a layout branch, not a
/// renderer": no resting disc, no brighter glyph, no wider slab.
///
/// `pm` is drawn *onto*, not cleared: it must be transparent wherever this
/// frame might paint. Clearing is the caller's, because only the caller knows
/// how little of it needs clearing — `pill::surface` wipes just what the last
/// frame drew. What comes back is where this one drew, in `pm`'s pixels, or
/// `None` if it drew nothing at all.
pub fn draw(pm: &mut Pixmap, scale: f32, frame: &Frame) -> Option<Rect> {
    let mut canvas = Canvas { pm, drawn: None };
    draw_frame(&mut canvas, scale, frame);
    canvas.drawn
}

fn draw_frame(pm: &mut Canvas, scale: f32, frame: &Frame) {
    let Frame {
        geom,
        bars,
        field,
        slots,
        label,
        style,
    } = frame;
    let style = *style;
    // Before the pill's own early-out: the label is a separate surface in the
    // same window, and a degenerate Geom is no reason for it not to be drawn.
    draw_label(pm, scale, geom.h, label);

    let body = body_of(geom, scale);
    if body.w <= 0.0 || body.h <= 0.0 {
        return;
    }
    // Centred in the pill's band: the pill grows and shrinks about its own
    // middle, which is what keeps it bottom-centred on screen at every size.
    let (cx, cy) = centre(pm, scale);
    let x = cx - body.w / 2.0;
    let y = cy - body.h / 2.0;

    let islands = islands(pm, geom, &body, scale, style);
    // Behind the body, because that is what "slide out from behind Dictate"
    // means: at the start of the fold-out the flankers are underneath it.
    //
    // Islands only. A unified bar has nothing to draw here — its slots are
    // regions of the body about to be drawn below, and the body is opaque, so
    // there is no gap to hold open against the hit test either.
    if geom.buttons > 0.0 && style == BodyStyle::Islands {
        draw_hit_strip(pm, scale, geom.buttons);
        for (i, island) in islands.iter().enumerate() {
            if i != CENTRE {
                fill_island(pm, geom, island, body.border_w, geom.buttons);
            }
        }
    }

    let mut pb = PathBuilder::new();
    rounded_rect(&mut pb, x, y, body.w, body.h, body.radius);
    let Some(path) = pb.finish() else {
        return;
    };

    let mut fill = Paint::default();
    fill.set_color_rgba8(geom.fill.0, geom.fill.1, geom.fill.2, alpha_u8(geom.fill_a));
    fill.anti_alias = true;
    pm.fill_path(&path, &fill, FillRule::Winding, Transform::identity());

    let mut edge = Paint::default();
    edge.set_color_rgba8(
        geom.border.0,
        geom.border.1,
        geom.border.2,
        alpha_u8(geom.border_a),
    );
    edge.anti_alias = true;
    pm.stroke_path(
        &path,
        &edge,
        &Stroke {
            width: body.border_w,
            ..Default::default()
        },
        Transform::identity(),
    );

    if geom.bars > 0.0 {
        if let Some(field) = field {
            draw_field(pm, geom, scale, (cx, cy), field, geom.bars);
        } else {
            let row = bars_of(geom, scale);
            draw_bars(pm, cy, &row, bars, geom.bars);
        }
    }

    // On top of the body and beside the row — a click-started session's two
    // buttons, which are not the bar and share none of its machinery.
    draw_check(pm, geom, scale, cy);

    // On top of every island, its own and the body's alike — the indicator sits
    // inside the shape and the glyph on top of that.
    if geom.buttons > 0.0 {
        for (i, island) in islands.iter().enumerate() {
            draw_indicator(pm, island, scale, slots[i].hover * geom.buttons);
            draw_glyph(pm, &BUTTONS[i], island, scale, geom.buttons, slots[i]);
        }
    }
}

/// Confirm's disc: white at 94%.
///
/// **This is the one piece of chrome that changes meaning rather than looks.**
/// A filled disc with the glyph knocked out of it is a default action, which
/// is exactly what a click-started session needs and what the hover bar
/// deliberately lacks — there, three equal islands say "pick one".
const CONFIRM_DISC_A: f32 = 0.94 * 255.0;

/// Cancel's disc: 10% white. Present enough to read as a target on the pill's
/// near-black body, and nowhere near enough to compete with the default.
const CANCEL_DISC_A: f32 = 0.10 * 255.0;

/// Where a check button is *this frame*, as a device-pixel offset from the
/// pill's centre.
///
/// [`check_centre`] against the body the morph currently has, rather than the
/// settled one: measured inward from whatever edge the body has, the pair sit
/// under the bar's centre island at the start of the fold, which is what lets
/// the glyphs crossfade in place rather than fly out from it.
fn check_x(geom: &Geom, i: usize, scale: f32) -> f32 {
    check_centre(geom.w, i) * scale
}

/// The waveform's span this frame, in device pixels: the body, less what the
/// check has claimed at either end.
///
/// A pure function of the Geom, `check` and all — so the row widens back out
/// over the handoff as the buttons leave, rather than jumping at the mode
/// change. With no check it is the whole body, which never binds: the row's
/// own proportions are already well inside it.
fn row_span(geom: &Geom, scale: f32) -> f32 {
    let claimed = CHECK_CLAIM * geom.check.clamp(0.0, 1.0);
    ((geom.w - 2.0 * claimed) * scale).max(0.0)
}

/// The row `geom` draws at `scale`: the authored metric, held inside the body
/// this frame has and the span the check leaves it.
///
/// **The one place the row is worked out.** The two limits are different
/// questions — [`row_span`] is what the check has left, `body_w` is the *drawn*
/// body, inset from the Geom's width by the border and its margin — and the
/// narrower of them binds. Derived here rather than at each call site so the
/// tests ask exactly the question `draw` does; a hand-copy of the pair would
/// drift, which is the same reason [`body_of`] exists.
fn bars_of(geom: &Geom, scale: f32) -> Bars {
    let body = body_of(geom, scale);
    Bars::new(scale, body.h).fitted(row_span(geom, scale).min(body.w), BAR_COUNT)
}

/// How wide the dot field is in `geom`, logical px: the span the check
/// leaves, inside the body.
pub fn field_room(geom: &Geom) -> f32 {
    row_span(geom, 1.0).min(geom.w)
}

/// Brightness steps the dots are batched into: one path per step and tint
/// instead of a fill per dot. Square-law, so the faint unlit grid keeps fine
/// steps.
const DOT_LEVELS: usize = 20;
const DOT_TINTS: usize = 4;

/// The dot field across the body, at `opacity` — Hex's shader (`rune_hud.wgsl`,
/// `dot_scope_fragment`) on the CPU.
fn draw_field(
    pm: &mut Canvas,
    geom: &Geom,
    scale: f32,
    (cx, cy): (f32, f32),
    f: &Field,
    opacity: f32,
) {
    use crate::pill::scope::{COLUMNS, PITCH, ROWS};
    let opacity = opacity.clamp(0.0, 1.0);
    let (hx, hy) = (field_room(geom) / 2.0, geom.h / 2.0);
    let radius = geom.radius.min(hx).min(hy);
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
    let rgba = |c: [f32; 3], a: f32| {
        tiny_skia::Color::from_rgba(c[0], c[1], c[2], (a * opacity).clamp(0.0, 1.0))
            .unwrap_or(tiny_skia::Color::TRANSPARENT)
    };

    // The glow behind the voice.
    if f.glow > 0.01 {
        let reach = (34.0 + 20.0 * f.glow) * scale;
        let strength = 0.3 * 0.55 * f.glow.min(1.0);
        let centre = tiny_skia::Point::from_xy(cx, cy);
        let shader = tiny_skia::RadialGradient::new(
            centre,
            centre,
            reach,
            vec![
                tiny_skia::GradientStop::new(0.0, rgba(mix(f.base, f.core, 0.5), strength)),
                tiny_skia::GradientStop::new(1.0, rgba(f.base, 0.0)),
            ],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        );
        let mut pb = PathBuilder::new();
        rounded_rect(
            &mut pb,
            cx - hx * scale,
            cy - hy * scale,
            2.0 * hx * scale,
            2.0 * hy * scale,
            radius * scale,
        );
        if let (Some(shader), Some(path)) = (shader, pb.finish()) {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            };
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity());
        }
    }

    let mut halos: [Option<PathBuilder>; DOT_LEVELS * DOT_TINTS] = std::array::from_fn(|_| None);
    let mut dots: [Option<PathBuilder>; DOT_LEVELS * DOT_TINTS] = std::array::from_fn(|_| None);
    let put =
        |buckets: &mut [Option<PathBuilder>], alpha: f32, tint: f32, x: f32, y: f32, r: f32| {
            let level = (alpha.clamp(0.0, 1.0).sqrt() * DOT_LEVELS as f32).round() as usize;
            if level == 0 {
                return;
            }
            let tint = ((tint / 0.9) * (DOT_TINTS - 1) as f32).round() as usize;
            let i = (level.min(DOT_LEVELS) - 1) * DOT_TINTS + tint.min(DOT_TINTS - 1);
            buckets[i]
                .get_or_insert_with(PathBuilder::new)
                .push_circle(x, y, r);
        };
    let (mid_x, mid_y) = ((COLUMNS as f32 - 1.0) / 2.0, (ROWS as f32 - 1.0) / 2.0);
    for j in 0..ROWS {
        for i in 0..COLUMNS {
            let (x, y) = ((i as f32 - mid_x) * PITCH, (j as f32 - mid_y) * PITCH);
            // How far inside the field the dot sits: the outer ones fade out.
            let qx = x.abs() - hx + radius;
            let qy = y.abs() - hy + radius;
            let inside = -((qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - radius);
            let t = ((inside - 1.4) / 3.2).clamp(0.0, 1.0);
            let mask = t * t * (3.0 - 2.0 * t);
            if mask <= 0.0 {
                continue;
            }
            let [power, fresh] = f.dots[j * COLUMNS + i];
            let power = power.max(1e-5);
            let row = y.abs() / hy;
            let r = ((row - 0.35) / 0.6).clamp(0.0, 1.0);
            let floor_a = 0.07 * (1.0 - 0.7 * r * r * (3.0 - 2.0 * r)) * f.presence * f.grid;
            let alpha = floor_a + (0.96 - floor_a) * power.powf(0.9 * (1.4 - 0.4 * fresh));
            let p = ((power - 0.03) / 0.17).clamp(0.0, 1.0);
            let shrink = 1.0 + (0.82 + 0.18 * fresh - 1.0) * p * p * (3.0 - 2.0 * p);
            let dot_r = (0.25 + 0.17 * power.powf(0.6)) * shrink * PITCH;
            let tint = (power * power * 1.1).clamp(0.0, 0.9) * (0.3 + 0.7 * fresh);
            let (px, py) = (cx + x * scale, cy + y * scale);
            if power > 0.05 {
                put(
                    &mut halos,
                    0.132 * power * power * mask,
                    tint,
                    px,
                    py,
                    dot_r * 2.0 * scale,
                );
            }
            put(&mut dots, alpha * mask, tint, px, py, dot_r * scale);
        }
    }
    for buckets in [halos, dots] {
        for (i, pb) in buckets.into_iter().enumerate() {
            let Some(path) = pb.and_then(PathBuilder::finish) else {
                continue;
            };
            let level = (i / DOT_TINTS + 1) as f32 / DOT_LEVELS as f32;
            let tint = (i % DOT_TINTS) as f32 / (DOT_TINTS - 1) as f32 * 0.9;
            let mut paint = Paint::default();
            paint.set_color(rgba(mix(f.base, f.core, tint), level * level));
            paint.anti_alias = true;
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity());
        }
    }
}

/// Cancel and confirm, inside the body they belong to.
///
/// Not hover-gated and not hover-lit: they are up for the **whole** session,
/// because a cursor drift must not hide the only way to stop it — and a pair
/// that is always there does not need a hover state to say it is there. Which
/// is also why neither is drawn at the bar's dimmed idle emphasis.
fn draw_check(pm: &mut Canvas, geom: &Geom, scale: f32, cy: f32) {
    let opacity = geom.check.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    let (cx, _) = centre(pm, scale);
    let r = CHECK_BUTTON / 2.0 * scale;
    for (i, button) in CHECK_BUTTONS.iter().enumerate() {
        let x = cx + check_x(geom, i, scale);
        let default = button.action == Action::Confirm;
        let mut pb = PathBuilder::new();
        rounded_rect(&mut pb, x - r, cy - r, 2.0 * r, 2.0 * r, r);
        let Some(disc) = pb.finish() else { continue };
        let mut fill = Paint::default();
        let disc_a = if default {
            CONFIRM_DISC_A
        } else {
            CANCEL_DISC_A
        };
        fill.set_color_rgba8(255, 255, 255, alpha_u8(disc_a * opacity));
        fill.anti_alias = true;
        pm.fill_path(&disc, &fill, FillRule::Winding, Transform::identity());

        let box_px = CHECK_GLYPH_BOX * scale;
        let Some(path) = icons::glyph(button.icon, box_px) else {
            continue;
        };
        // The default's glyph is knocked out of its disc in the body's own
        // colour; cancel's is drawn on the body in white, as every other glyph
        // in the pill is. Two readings of one rule — the mark is whatever the
        // surface behind it is not.
        let ink = if default {
            geom.fill
        } else {
            Rgb(255, 255, 255)
        };
        let mut paint = Paint::default();
        paint.set_color_rgba8(ink.0, ink.1, ink.2, alpha_u8(GLYPH_A * opacity));
        paint.anti_alias = true;
        pm.stroke_path(
            &path,
            &paint,
            &glyph_stroke(box_px),
            Transform::from_translate(x, cy),
        );
    }
}

/// The label: one chip above the pill, with the text crossfading inside it.
///
/// **One chip, not two.** A crossfade between two texts of different widths
/// could be two chips dissolving through each other; instead the chip's width
/// lerps between the two while the texts cross inside it, which is the pill's
/// own doctrine applied one surface up — one shape morphing rather than two
/// animations side by side. Arriving from nothing and leaving for it are the
/// same lerp with one side missing, so the chip fades in and out at its settled
/// width rather than growing out of zero.
///
/// The measuring is here rather than in `pill::label` on purpose: a width needs
/// a face, and the label's state machine is asserted without one.
fn draw_label(pm: &mut Canvas, scale: f32, body_h: f32, fade: &Fade) {
    if fade.is_blank() {
        return;
    }
    let (a_from, a_to) = fade.opacities();
    let opacity = (a_from + a_to).clamp(0.0, 1.0);
    let px = LABEL_PX * scale;
    let from = fade.from.and_then(|t| text::label(t, px));
    let to = fade.to.and_then(|t| text::label(t, px));
    // No face installed, or nothing that draws: no chip either. A chip with
    // nothing in it would be a blank slab above the pill saying less than
    // nothing.
    let text_w = match (from.as_deref(), to.as_deref()) {
        (Some(a), Some(b)) => a.width + (b.width - a.width) * fade.t.clamp(0.0, 1.0),
        (Some(a), None) => a.width,
        (None, Some(b)) => b.width,
        (None, None) => return,
    };

    let (cx, _) = centre(pm, scale);
    let cy = label_centre_y(pm.height() as f32, scale, body_h);
    let h = LABEL_H * scale;
    let w = text_w + 2.0 * LABEL_PAD_X * scale;
    let border_w = scale.max(1.0);
    let mut pb = PathBuilder::new();
    rounded_rect(&mut pb, cx - w / 2.0, cy - h / 2.0, w, h, h / 2.0);
    let Some(chip) = pb.finish() else {
        return;
    };

    let mut fill = Paint::default();
    fill.set_color_rgba8(BODY.0, BODY.1, BODY.2, alpha_u8(PILL_FILL_A * opacity));
    fill.anti_alias = true;
    pm.fill_path(&chip, &fill, FillRule::Winding, Transform::identity());

    let mut edge = Paint::default();
    edge.set_color_rgba8(
        HAIRLINE.0,
        HAIRLINE.1,
        HAIRLINE.2,
        alpha_u8(HAIRLINE_A * opacity),
    );
    edge.anti_alias = true;
    pm.stroke_path(
        &chip,
        &edge,
        &Stroke {
            width: border_w,
            ..Default::default()
        },
        Transform::identity(),
    );

    for (t, a) in [(from, a_from), (to, a_to)] {
        let Some(t) = t else { continue };
        if a <= 0.0 {
            continue;
        }
        let mut paint = Paint::default();
        paint.set_color_rgba8(
            LABEL_TEXT.0,
            LABEL_TEXT.1,
            LABEL_TEXT.2,
            alpha_u8(LABEL_TEXT_A * a),
        );
        paint.anti_alias = true;
        pm.fill_path(
            &t.path,
            &paint,
            FillRule::Winding,
            Transform::from_translate(cx, cy),
        );
    }
}

/// The bar's hit strip: the slabs, painted at the faintest alpha that is not a
/// hole.
///
/// **This is a hit region, not a visual.** A layered window is hit-tested by
/// per-pixel alpha, so the bare desktop between two islands is not merely
/// undecorated — it is a hole, and mouse input in it goes to whatever is
/// behind the pill. Which makes the 3px gaps exactly the dead zones the slabs
/// exist to abolish: sliding from Dictate to Settings would leave the window
/// (winit reports `CursorLeft`, the indicator goes out and comes back), and a
/// click landing in a gap would go to another app.
///
/// [`HIT_A`] is opaque enough for Windows to hit-test and far too little to
/// see: over any desktop it is about one percent of a shade.
///
/// It spans the slabs and no further, so the end padding stays a hole — inert
/// in the strongest sense, since it is not even the pill's to receive. And it
/// only appears once the fold-out is mostly done: a bar that swallowed clicks
/// across its full width before it had drawn itself would be catching them for
/// buttons that are not there yet.
///
/// **Islands only**, and structurally so: the strip exists to fill the gaps
/// between three shapes, and a unified bar has none — its body is opaque across
/// every slab already.
fn draw_hit_strip(pm: &mut Canvas, scale: f32, progress: f32) {
    if progress < HIT_FROM {
        return;
    }
    let (lo, hi) = (
        BodyStyle::Islands.slab(0).0 * scale,
        BodyStyle::Islands.slab(BUTTON_COUNT - 1).1 * scale,
    );
    let h = BAR_H * scale;
    let (cx, cy) = centre(pm, scale);
    let Some(rect) = Rect::from_ltrb(cx + lo, cy - h / 2.0, cx + hi, cy + h / 2.0) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, HIT_A);
    pm.fill_rect(rect, &paint, Transform::identity());
}

/// The hit strip's alpha. Not 1: the surface is rendered at
/// [`SUPERSAMPLE`](crate::pill::surface::SUPERSAMPLE)x and halved down to the
/// screen, and an alpha that rounds to nothing somewhere in that chain is a
/// hole again.
const HIT_A: u8 = 3;

/// How far through the fold-out the hit strip appears — "mostly done", see
/// [`draw_hit_strip`].
const HIT_FROM: f32 = 0.5;

/// One button's drawn shape this frame, in device pixels.
///
/// Under [`BodyStyle::Islands`] that is the island itself. Under
/// [`BodyStyle::Unified`] it is the button's slot — a region of the one body,
/// never filled or stroked, but the same rect the indicator insets from and the
/// same centre the glyph is drawn on. One type, because past the layout branch
/// the two styles draw a button identically.
struct Island {
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    r: f32,
}

/// Where every button is right now.
///
/// Under islands the centre one is the pill's own body — whatever size the
/// morph has it at — and the flankers are at [`BodyStyle::centre`] for the
/// growth progress, which is `geom.buttons`. **Offset is a pure function of
/// that one number**: no per-button clock, so a frame mid-fold-out is still
/// derived from the Geom alone.
///
/// Under unified every button is a slot inside the body, measured off the width
/// the body has this frame — so the same fold-out falls out of the same call,
/// with the body's own growth doing what the progress does for the flankers.
fn islands(
    pm: &Canvas,
    geom: &Geom,
    body: &Body,
    scale: f32,
    style: BodyStyle,
) -> [Island; BUTTON_COUNT] {
    let (cx, cy) = centre(pm, scale);
    let inset = body.inset;
    let progress = geom.buttons.clamp(0.0, 1.0);
    std::array::from_fn(|i| {
        let x = cx + style.centre(geom.w, progress, i) * scale;
        match style {
            // The body *is* the centre island, so it is not derived a second
            // time — the morph already has its size.
            BodyStyle::Islands if i == CENTRE => Island {
                cx,
                cy,
                w: body.w,
                h: body.h,
                r: body.radius,
            },
            BodyStyle::Islands => {
                let b = &BUTTONS[i];
                let w = (b.w * scale - 2.0 * inset).max(0.0);
                let h = (b.height() * scale - 2.0 * inset).max(0.0);
                Island {
                    cx: x,
                    cy,
                    w,
                    h,
                    r: (b.radius() * scale).min(h / 2.0).min(w / 2.0),
                }
            }
            // A slot is as tall as the body it is cut from, so the indicator
            // insets from the body's own edges exactly as an island's does.
            // Uniform in every slot, Dictate's included: there is no wider slab.
            BodyStyle::Unified => {
                let w = UNIFIED_SLOT_W * scale;
                Island {
                    cx: x,
                    cy,
                    w,
                    h: body.h,
                    r: (w / 2.0).min(body.h / 2.0),
                }
            }
        }
    })
}

fn island_path(island: &Island) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    rounded_rect(
        &mut pb,
        island.cx - island.w / 2.0,
        island.cy - island.h / 2.0,
        island.w,
        island.h,
        island.r,
    );
    pb.finish()
}

/// A flanker, in the body's own colours at `opacity` — it fades in as it slides
/// out, so the pair reads as one gesture.
fn fill_island(pm: &mut Canvas, geom: &Geom, island: &Island, border_w: f32, opacity: f32) {
    if island.w <= 0.0 || island.h <= 0.0 {
        return;
    }
    let Some(path) = island_path(island) else {
        return;
    };
    let o = opacity.clamp(0.0, 1.0);
    let mut fill = Paint::default();
    fill.set_color_rgba8(
        geom.fill.0,
        geom.fill.1,
        geom.fill.2,
        alpha_u8(geom.fill_a * o),
    );
    fill.anti_alias = true;
    pm.fill_path(&path, &fill, FillRule::Winding, Transform::identity());

    let mut edge = Paint::default();
    edge.set_color_rgba8(
        geom.border.0,
        geom.border.1,
        geom.border.2,
        alpha_u8(geom.border_a * o),
    );
    edge.anti_alias = true;
    pm.stroke_path(
        &path,
        &edge,
        &Stroke {
            width: border_w,
            ..Default::default()
        },
        Transform::identity(),
    );
}

/// The hover indicator's fill alpha at full strength.
const INDICATOR_A: f32 = 28.0;

/// The hovered button's fill: a rounded rect inset from the island's edges,
/// radius half its height — a shape inside a shape at any slot width, so the
/// circle and the stadium need no separate treatment.
fn draw_indicator(pm: &mut Canvas, island: &Island, scale: f32, strength: f32) {
    let strength = strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return;
    }
    let inset = INDICATOR_INSET * scale;
    let (w, h) = (island.w - 2.0 * inset, island.h - 2.0 * inset);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let mut pb = PathBuilder::new();
    rounded_rect(
        &mut pb,
        island.cx - w / 2.0,
        island.cy - h / 2.0,
        w,
        h,
        h / 2.0,
    );
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, alpha_u8(INDICATOR_A * strength));
    paint.anti_alias = true;
    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity());
}

/// The glyph's alpha at full attention: the hovered button's glyph is at full
/// opacity, and the two shares below are read against that.
const GLYPH_A: f32 = 255.0;

/// An unhovered glyph's share of that — present, but not competing with the one
/// under the cursor.
const GLYPH_IDLE: f32 = 0.7;

/// A disabled glyph's share. Faint enough to read as "not now" rather than as a
/// button that simply didn't respond.
const GLYPH_DISABLED: f32 = 0.35;

/// One button's icon, at the emphasis its slot is at.
fn draw_glyph(
    pm: &mut Canvas,
    button: &Button,
    island: &Island,
    scale: f32,
    opacity: f32,
    slot: Slot,
) {
    let box_px = GLYPH_BOX * scale;
    let Some(path) = icons::glyph(button.icon, box_px) else {
        return;
    };
    let emphasis = if slot.enabled {
        GLYPH_IDLE + (1.0 - GLYPH_IDLE) * slot.hover.clamp(0.0, 1.0)
    } else {
        GLYPH_DISABLED
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        255,
        255,
        255,
        alpha_u8(GLYPH_A * emphasis * opacity.clamp(0.0, 1.0)),
    );
    paint.anti_alias = true;
    pm.stroke_path(
        &path,
        &paint,
        &glyph_stroke(box_px),
        Transform::from_translate(island.cx, island.cy),
    );
}

/// How every glyph is stroked in a `box_px` box: Lucide's own stroke, with its
/// round caps and joins.
fn glyph_stroke(box_px: f32) -> Stroke {
    Stroke {
        width: icons::stroke_width(box_px),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }
}

/// 0..255 with the clamp that stops an out-of-range alpha turning into a
/// blanked frame — `as u8` maps a negative float to 0, which would blink the
/// whole pill off for one frame.
fn alpha_u8(a: f32) -> u8 {
    a.clamp(0.0, 255.0) as u8
}

/// The waveform's alpha at full row opacity: a shade under the glyphs', so the
/// row reads as the pill's content rather than as one more control.
const WAVE_A: f32 = 235.0;

fn draw_bars(pm: &mut Canvas, cy: f32, g: &Bars, bar_heights: &[f32], opacity: f32) {
    if bar_heights.is_empty() || g.bar_w <= 0.0 {
        return;
    }
    let total_w = g.span(bar_heights.len());
    let start_x = (pm.width() as f32 - total_w) / 2.0;
    let r = g.bar_w / 2.0;

    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, alpha_u8(WAVE_A * opacity.clamp(0.0, 1.0)));
    paint.anti_alias = true;

    let mut pb = PathBuilder::new();
    for (i, &amp_norm) in bar_heights.iter().enumerate() {
        let amp = amp_norm.clamp(0.0, 1.0);
        let bh = (g.bar_min_h + amp * (g.bar_max_h - g.bar_min_h)).max(g.bar_min_h);
        let x = start_x + i as f32 * (g.bar_w + g.bar_gap);
        let y = cy - bh / 2.0;
        rounded_rect(&mut pb, x, y, g.bar_w, bh, r);
    }
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pill::buttons::CLICK_W;
    use crate::pill::core::PillMode;
    use crate::pill::geom::{ENVELOPE_H, ENVELOPE_W};
    use crate::pill::geom::{NUB_H, NUB_W, SESSION_W};
    use crate::pill::BAR_COUNT;
    use crate::session::Origin;
    use tiny_skia::PremultipliedColorU8;

    /// A flat row — what every state but recording actually draws.
    const FLAT: [f32; BAR_COUNT] = [0.0; BAR_COUNT];

    /// Every button live and none of them lit: the bar at rest, and what the
    /// modes that draw no bar at all are handed.
    const NO_SLOTS: [Slot; BUTTON_COUNT] = [Slot {
        hover: 0.0,
        enabled: true,
    }; BUTTON_COUNT];

    const REC: PillMode = PillMode::Recording {
        origin: Origin::Hotkey,
    };

    /// No hover and no acknowledgement — what the label is almost all the time,
    /// and what every test that is not about the label passes.
    const NO_LABEL: Fade = Fade {
        from: None,
        to: None,
        t: 1.0,
    };

    use crate::pill::bodies::{style_of, ISLANDS, UNIFIED};

    fn envelope() -> Pixmap {
        Pixmap::new(ENVELOPE_W, ENVELOPE_H).unwrap()
    }

    /// The row through the pill's centre, which is **not** the pixmap's middle:
    /// the pill sits in a band at the bottom of the surface with the label's
    /// band above it. Everything below measures against this.
    fn cy(pm: &Pixmap, scale: f32) -> u32 {
        pill_centre_y(pm.height() as f32, scale).round() as u32
    }

    /// Draw a mode into a fresh envelope-sized pixmap at 1x.
    fn frame(mode: PillMode, bars: &[f32; BAR_COUNT]) -> Pixmap {
        let mut pm = envelope();
        draw(
            &mut pm,
            1.0,
            &Frame {
                geom: Geom::of(mode),
                bars: *bars,
                field: None,
                slots: NO_SLOTS,
                label: NO_LABEL,
                style: style_of(mode),
            },
        );
        pm
    }

    fn brightest(p: PremultipliedColorU8) -> u8 {
        p.red().max(p.green()).max(p.blue())
    }

    /// The most saturated pixel across the body's left edge on the row through
    /// `y`, and one clear of both that edge and the bar row.
    fn edge_and_body(pm: &Pixmap, left: u32, y: u32) -> (u8, u8) {
        let edge = (left..left + 4)
            .map(|x| pm.pixel(x, y).unwrap())
            .max_by_key(|p| brightest(*p))
            .unwrap();
        (brightest(edge), brightest(pm.pixel(left + 8, y).unwrap()))
    }

    /// The nub is a marker, so what matters is that it is *there*: a body of
    /// the settled size, with a light edge, and no bars inside it.
    #[test]
    fn the_nub_draws_a_small_bare_body_with_a_light_edge() {
        let pm = frame(PillMode::Idle, &FLAT);
        let cy = cy(&pm, 1.0);
        let left = (ENVELOPE_W - NUB_W as u32) / 2;
        // Outside the nub is untouched — the envelope is not the pill.
        assert_eq!(
            pm.pixel(1, cy).unwrap().alpha(),
            0,
            "the envelope is padding"
        );
        assert_eq!(pm.pixel(1, 1).unwrap().alpha(), 0);
        let (edge, body) = edge_and_body(&pm, left, cy);
        assert!(edge > 60, "nub edge too dark to separate ({edge})");
        assert!(
            edge > body * 3,
            "nub edge ({edge}) barely differs from its body ({body})"
        );
        // No bars: the centre column is body, not the white of a bar.
        let centre = pm.pixel(ENVELOPE_W / 2, cy).unwrap();
        assert!(brightest(centre) < 40, "the nub drew a bar row: {centre:?}");
    }

    /// The nub is 36x10 and no larger. It is measured off the drawn pixels
    /// rather than off the Geom, so a renderer that quietly filled the envelope
    /// would fail here even with the Geom untouched.
    #[test]
    fn the_nub_occupies_the_settled_rect() {
        let pm = frame(PillMode::Idle, &FLAT);
        let opaque = |x: u32, y: u32| pm.pixel(x, y).unwrap().alpha() > 8;
        let cy = cy(&pm, 1.0);
        let cx = ENVELOPE_W / 2;
        let width = (0..ENVELOPE_W).filter(|&x| opaque(x, cy)).count();
        let height = (0..ENVELOPE_H).filter(|&y| opaque(cx, y)).count();
        // Within a pixel of the settled size, either side of the ~1px
        // transparent margin the anti-aliased edge fades into.
        let (w, h) = (NUB_W as usize, NUB_H as usize);
        assert!((w - 2..=w).contains(&width), "nub width {width}");
        assert!((h - 2..=h).contains(&height), "nub height {height}");
    }

    /// `Hidden` is the nub's shape at alpha 0 — so it draws nothing at all,
    /// and there is never a frame where the shape is ambiguous.
    #[test]
    fn hidden_draws_nothing() {
        let pm = frame(PillMode::Hidden, &FLAT);
        assert!(
            pm.pixels().iter().all(|p| p.alpha() == 0),
            "Hidden put pixels on screen"
        );
    }

    /// The near-black body is invisible on a black desktop, and fill alpha is
    /// not the dial that fixes it — a light edge is. Every mode has to carry
    /// one, including those that stroke an accent of their own.
    #[test]
    fn every_mode_draws_a_light_edge_around_a_dark_body() {
        let modes: [(&str, PillMode); 5] = [
            ("idle", PillMode::Idle),
            ("recording", REC),
            ("processing", PillMode::Processing { since: now() }),
            (
                "success",
                PillMode::Done {
                    ok: true,
                    since: now(),
                },
            ),
            (
                "error",
                PillMode::Done {
                    ok: false,
                    since: now(),
                },
            ),
        ];
        for (name, mode) in modes {
            let g = Geom::of(mode);
            let pm = frame(mode, &FLAT);
            let left = ((ENVELOPE_W as f32 - g.w) / 2.0).round() as u32;
            let (edge, body) = edge_and_body(&pm, left, cy(&pm, 1.0));
            assert!(edge > 60, "{name}: edge too dark to separate ({edge})");
            assert!(
                edge > body * 3,
                "{name}: edge ({edge}) barely differs from the body ({body})"
            );
        }
    }

    fn now() -> std::time::Instant {
        std::time::Instant::now()
    }

    /// A frame mid-morph is a Geom belonging to no mode, and it has to draw
    /// like one — a body between the two sizes, still with its edge.
    #[test]
    fn a_frame_mid_morph_draws_a_body_between_the_two_modes() {
        let half = Geom::of(PillMode::Idle).lerp(Geom::of(REC), 0.5);
        let mut pm = envelope();
        draw(
            &mut pm,
            1.0,
            &Frame {
                geom: half,
                bars: FLAT,
                field: None,
                slots: NO_SLOTS,
                label: NO_LABEL,
                style: BodyStyle::Islands,
            },
        );
        let cy = cy(&pm, 1.0);
        let width = (0..ENVELOPE_W)
            .filter(|&x| pm.pixel(x, cy).unwrap().alpha() > 8)
            .count();
        let (nub, session) = (NUB_W as usize, SESSION_W as usize);
        assert!((nub..=session).contains(&width), "mid-morph width {width}");
        assert!(
            width > nub + 4 && width < session - 4,
            "mid-morph is at an endpoint: {width}"
        );
    }

    /// The bar row has to stay a *visibly* variable row at the shipped size: if
    /// the resting floor eats most of the budget, quiet and loud speech stop
    /// being tellable apart and the pill reads as decoration.
    #[test]
    fn quiet_and_loud_stay_distinguishable_at_the_shipped_size() {
        // Off the same body derivation `draw` uses, not a hand-copy of its
        // inset arithmetic — the two would drift.
        let bars = Bars::new(1.0, body_of(&Geom::of(REC), 1.0).h);
        let at = |amp: f32| bars.bar_min_h + amp * (bars.bar_max_h - bars.bar_min_h);
        assert!(bars.bar_min_h < bars.bar_max_h * 0.25);
        assert!(at(0.3) - at(0.0) > 1.0);
        assert!(at(1.0) - at(0.3) > 1.0);
        // And a resting bar is a short pill rather than a dot: the row reads as
        // bars before a single sound has been made.
        assert!(bars.bar_min_h > 2.0 * bars.bar_w);
        // The shipped row is the authored metric, un-clamped by the body it
        // sits in — the clamp is for shapes the morph passes through.
        assert_eq!((bars.bar_w, bars.bar_gap), (WAVE_BAR_W, WAVE_GAP));
        assert_eq!((bars.bar_min_h, bars.bar_max_h), (WAVE_MIN_H, WAVE_MAX_H));
    }

    /// The bar row's drawn extent on the pill's centre line: first and last
    /// bright column, over a window wide enough to hold the row and narrow
    /// enough to miss the check's discs.
    fn lit_span(pm: &Pixmap) -> (u32, u32) {
        let cy = cy(pm, 1.0);
        let cx = ENVELOPE_W / 2;
        let lit: Vec<u32> = (cx - 20..cx + 20)
            .filter(|&x| brightest(pm.pixel(x, cy).unwrap()) > 150)
            .collect();
        (lit[0], *lit.last().unwrap())
    }

    /// **The waveform is the waveform.** A recording frame at a given amplitude
    /// carries the same bar width, gap and heights whether the session was
    /// started by the hotkey or by a click on Dictate — origin decides
    /// presentation, and the row is not presentation (#75).
    #[test]
    fn both_recording_pills_carry_the_same_row() {
        let row = |mode: PillMode| {
            let bars = bars_of(&Geom::of(mode), 1.0);
            let at = |amp: f32| bars.bar_min_h + amp * (bars.bar_max_h - bars.bar_min_h);
            (
                bars.bar_w,
                bars.bar_gap,
                [at(0.0), at(0.3), at(0.7), at(1.0)],
            )
        };
        assert_eq!(row(REC), row(CLICK_REC));
        // Measured off the drawn pixels too: the two rows are the same run of
        // bright columns, centred, however wide the body around them is.
        let drawn = |mode: PillMode| lit_span(&frame(mode, &[1.0; BAR_COUNT]));
        assert_eq!(drawn(REC), drawn(CLICK_REC));
    }

    /// Bars must sit inside the body at every size the morph passes through,
    /// not just the one the metric was authored for — including the frames
    /// between the button bar and the click-started pill, where the body
    /// belongs to no mode at all.
    #[test]
    fn bars_stay_inside_the_body_at_any_size() {
        for (w, h) in [
            (86.0, 42.0),
            (62.0, 28.0),
            (43.0, 21.0),
            (36.0, 10.0),
            (24.0, 24.0),
            (120.0, 30.0),
            (30.0, 8.0),
            // Narrower than the row's own span: the clamp, doing the one job it
            // is still here for.
            (16.0, 12.0),
        ] {
            let g = Bars::new(1.0, h).fitted(w, BAR_COUNT);
            let side = (w - g.span(BAR_COUNT)) / 2.0;
            assert!(side >= 0.0, "{w}x{h}: bars overflow the body horizontally");
            assert!(
                g.bar_max_h <= h,
                "{w}x{h}: bars overflow the body vertically"
            );
            assert!(
                g.bar_w > 0.0 && g.bar_min_h <= g.bar_max_h,
                "{w}x{h}: bar heights invert"
            );
        }
    }

    /// Every frame of every morph that draws a row, checked the way the eye
    /// checks it: nothing pokes through the hairline, and nothing leaves the
    /// body sideways.
    #[test]
    fn no_bar_escapes_its_body_through_a_whole_morph() {
        let proc = PillMode::Processing {
            since: std::time::Instant::now(),
        };
        let legs = [
            (PillMode::Idle, REC),
            (PillMode::Idle, CLICK_REC),
            (ISLANDS, CLICK_REC),
            (UNIFIED, CLICK_REC),
            (CLICK_REC, PillMode::Idle),
            (REC, PillMode::Idle),
            // The handoff, both ways in: the click-started leg is the one the
            // ticket names, 112 down to 62 with the check leaving under it.
            (REC, proc),
            (CLICK_REC, proc),
        ];
        for (from, to) in legs {
            for step in 0..=100 {
                let g = Geom::of(from).lerp(Geom::of(to), step as f32 / 100.0);
                if g.bars <= 0.0 {
                    continue;
                }
                for scale in [1.0, 1.5, 2.0] {
                    let Body {
                        w: body_w,
                        h: body_h,
                        ..
                    } = body_of(&g, scale);
                    if body_w <= 0.0 || body_h <= 0.0 {
                        continue;
                    }
                    let bars = bars_of(&g, scale);
                    let what = format!("{from:?}->{to:?} at {step}% {scale}x");
                    assert!(
                        bars.bar_max_h <= body_h,
                        "{what}: a bar poked through the hairline"
                    );
                    assert!(
                        bars.span(BAR_COUNT) <= body_w + 1e-3,
                        "{what}: the row left the body"
                    );
                    assert!(bars.bar_min_h <= bars.bar_max_h, "{what}: heights invert");
                }
            }
        }
    }

    /// The pixmap is in physical pixels, so a 2x scale is the same pill at
    /// twice the size.
    #[test]
    fn the_body_scales_with_the_dpi_factor() {
        let g = Geom::of(PillMode::Idle);
        let mut one = Pixmap::new(ENVELOPE_W, ENVELOPE_H).unwrap();
        let mut two = Pixmap::new(ENVELOPE_W * 2, ENVELOPE_H * 2).unwrap();
        draw(
            &mut one,
            1.0,
            &Frame {
                geom: g,
                bars: FLAT,
                field: None,
                slots: NO_SLOTS,
                label: NO_LABEL,
                style: BodyStyle::Islands,
            },
        );
        draw(
            &mut two,
            2.0,
            &Frame {
                geom: g,
                bars: FLAT,
                field: None,
                slots: NO_SLOTS,
                label: NO_LABEL,
                style: BodyStyle::Islands,
            },
        );
        let count = |pm: &Pixmap, y: u32| {
            (0..pm.width())
                .filter(|&x| pm.pixel(x, y).unwrap().alpha() > 8)
                .count()
        };
        let (a, b) = (count(&one, cy(&one, 1.0)), count(&two, cy(&two, 2.0)));
        assert!(
            (b as i32 - 2 * a as i32).abs() <= 3,
            "1x drew {a} px, 2x drew {b}"
        );
    }

    /// Draw the islands bar at 1x, with `slots`.
    fn bar(slots: &[Slot; BUTTON_COUNT]) -> Pixmap {
        bar_of(ISLANDS, slots)
    }

    /// The same, in whichever body `mode` names.
    fn bar_of(mode: PillMode, slots: &[Slot; BUTTON_COUNT]) -> Pixmap {
        let mut pm = envelope();
        draw(
            &mut pm,
            1.0,
            &Frame {
                geom: Geom::of(mode),
                bars: FLAT,
                field: None,
                slots: *slots,
                label: NO_LABEL,
                style: style_of(mode),
            },
        );
        pm
    }

    /// Runs of drawn pixels across the row through the pill's centre.
    fn runs(pm: &Pixmap, y: u32) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for x in 0..pm.width() {
            if pm.pixel(x, y).unwrap().alpha() > 8 {
                match out.last_mut() {
                    Some(run) if run.1 + 1 >= x => run.1 = x,
                    _ => out.push((x, x)),
                }
            }
        }
        out
    }

    /// Three islands with bare desktop between them — not one wide body. The
    /// gaps are measured off the drawn pixels, so a renderer that filled
    /// between them would fail here whatever the button list said.
    #[test]
    fn the_expanded_bar_draws_three_islands_over_bare_desktop() {
        let pm = bar(&NO_SLOTS);
        let runs = runs(&pm, cy(&pm, 1.0));
        assert_eq!(runs.len(), 3, "{runs:?}");
        let widths: Vec<u32> = runs.iter().map(|(a, b)| b - a + 1).collect();
        // Each the width its button says, to within the ~1px margin each edge
        // fades into.
        for (got, b) in widths.iter().zip(&BUTTONS) {
            assert!(
                got.abs_diff(b.w as u32) <= 2,
                "island widths {widths:?} against {}",
                b.w
            );
        }
        // And the whole bar spans its derived width, centred.
        let span = runs[2].1 - runs[0].0 + 1;
        assert!(
            span.abs_diff(BodyStyle::Islands.bar_width() as u32) <= 2,
            "bar span {span}"
        );
    }

    /// The reduced option, the other way round: **one** body, the bar wide, with
    /// nothing between the buttons because there is nothing to be between.
    /// Measured off the drawn pixels, so a renderer that kept the islands would
    /// fail here whatever the style said.
    #[test]
    fn the_unified_bar_draws_one_body_across_its_whole_width() {
        let pm = bar_of(UNIFIED, &NO_SLOTS);
        let runs = runs(&pm, cy(&pm, 1.0));
        assert_eq!(runs.len(), 1, "{runs:?}");
        let width = runs[0].1 - runs[0].0 + 1;
        assert!(
            width.abs_diff(BodyStyle::Unified.bar_width() as u32) <= 2,
            "body width {width}"
        );
        // Centred on the pill, like everything else it draws.
        let centre = (runs[0].0 + runs[0].1) as f32 / 2.0;
        assert!((centre - ENVELOPE_W as f32 / 2.0).abs() <= 1.0, "{centre}");
    }

    /// The brightest pixel in each button's box, and how much of that box is
    /// bright — a glyph is thin strokes, a filled disc is most of a circle.
    fn glyph_box(pm: &Pixmap, cx: f32, cy: u32, half: i32) -> (u8, usize) {
        let px: Vec<u8> = (-half..=half)
            .flat_map(|x| (-half..=half).map(move |y| (x, y)))
            .map(|(x, y)| {
                brightest(
                    pm.pixel((cx as i32 + x) as u32, (cy as i32 + y) as u32)
                        .unwrap(),
                )
            })
            .collect();
        (
            px.iter().copied().max().unwrap(),
            px.iter().filter(|&&p| p > 200).count(),
        )
    }

    /// **Unified marks nothing.** Three uniform slots, three glyphs at one
    /// emphasis, and no resting disc under any of them.
    ///
    /// The disc is the claim worth measuring, because the pill *does* draw one:
    /// a click-started session's confirm, which is a default action said in
    /// paint. Read the same way here, every slot comes back a glyph on bare
    /// body — under a fifth of confirm's lit area, and no slot brighter than
    /// its neighbours.
    #[test]
    fn the_unified_body_draws_no_primary_mark() {
        let pm = bar_of(UNIFIED, &NO_SLOTS);
        let row = cy(&pm, 1.0);
        let cx = ENVELOPE_W as f32 / 2.0;
        let boxes: Vec<(u8, usize)> = (0..BUTTON_COUNT)
            .map(|i| glyph_box(&pm, cx + BodyStyle::Unified.settled_centre(i), row, 10))
            .collect();
        // No brighter glyph: every slot peaks at the same idle emphasis.
        let peaks: Vec<u8> = boxes.iter().map(|b| b.0).collect();
        assert!(
            peaks.iter().max().unwrap() - peaks.iter().min().unwrap() <= 2,
            "one glyph is brighter than the others: {peaks:?}"
        );
        // And no disc under any of them. Confirm's own is the yardstick.
        let confirm = frame(CLICK_REC, &FLAT);
        let (_, disc) = glyph_box(
            &confirm,
            cx + check_centre(CLICK_W, 1),
            cy(&confirm, 1.0),
            7,
        );
        for (i, (_, lit)) in boxes.iter().enumerate() {
            assert!(
                *lit * 5 < disc,
                "slot {i} is lit like a disc ({lit} against confirm's {disc})"
            );
        }
    }

    /// Every slot is the same width, at rest and lit — so the indicator that
    /// says "this one" is the same shape wherever it lands. Under islands the
    /// centre's is half again wider, because the island under it is.
    #[test]
    fn the_unified_indicator_is_the_same_shape_in_every_slot() {
        let lit = |style: PillMode, i: usize| {
            let mut slots = NO_SLOTS;
            slots[i].hover = 1.0;
            let pm = bar_of(style, &slots);
            let dark = bar_of(style, &NO_SLOTS);
            let cy = cy(&pm, 1.0);
            // How many pixels along the centre row the indicator brightened.
            (0..ENVELOPE_W)
                .filter(|&x| {
                    brightest(pm.pixel(x, cy).unwrap()) > brightest(dark.pixel(x, cy).unwrap())
                })
                .count()
        };
        let unified: Vec<usize> = (0..BUTTON_COUNT).map(|i| lit(UNIFIED, i)).collect();
        assert!(unified.iter().all(|&w| w > 0), "nothing lit: {unified:?}");
        assert!(
            unified.iter().max().unwrap() - unified.iter().min().unwrap() <= 2,
            "the slots are not uniform: {unified:?}"
        );
        // The islands bar, by contrast, lights a visibly wider centre.
        let islands: Vec<usize> = (0..BUTTON_COUNT).map(|i| lit(ISLANDS, i)).collect();
        assert!(
            islands[CENTRE] > islands[0] + 8,
            "the stadium stopped reading as one: {islands:?}"
        );
    }

    /// Mid-fold-out the flankers are *behind* the centre, and they arrive at
    /// their slots by the end. The offset is the growth progress and nothing
    /// else, so this is the whole of the animation.
    #[test]
    fn the_flankers_slide_out_from_behind_the_centre() {
        let expanded = Geom::of(ISLANDS);
        let at = |t: f32| {
            let mut pm = envelope();
            draw(
                &mut pm,
                1.0,
                &Frame {
                    geom: Geom::of(PillMode::Idle).lerp(expanded, t),
                    bars: FLAT,
                    field: None,
                    slots: NO_SLOTS,
                    label: NO_LABEL,
                    style: BodyStyle::Islands,
                },
            );
            runs(&pm, cy(&pm, 1.0))
        };
        // A quarter of the way in they have barely left, and are dim enough to
        // still be one silhouette with the body.
        let early = at(0.25);
        assert_eq!(
            early.len(),
            1,
            "the flankers left the body early: {early:?}"
        );
        // At the end, three islands at full separation.
        assert_eq!(at(1.0).len(), 3);
    }

    /// The indicator lights the hovered button and nothing else.
    #[test]
    fn the_hover_indicator_lights_only_the_hovered_button() {
        let mut slots = NO_SLOTS;
        let dark = bar(&slots);
        slots[0].hover = 1.0;
        let lit = bar(&slots);
        let cy = cy(&lit, 1.0);
        // Inside the Copy island, clear of its glyph: the indicator's fill.
        let x = (ENVELOPE_W as f32 / 2.0 + crate::pill::buttons::island_centre(0)) as u32;
        let inside =
            |pm: &Pixmap, dx: i32| brightest(pm.pixel((x as i32 + dx) as u32, cy).unwrap());
        assert!(
            inside(&lit, -12) > inside(&dark, -12),
            "the hovered button did not light"
        );
        // The other two are untouched.
        for i in [1usize, 2] {
            let ox = (ENVELOPE_W as f32 / 2.0 + crate::pill::buttons::island_centre(i)) as u32;
            let (a, b) = (
                brightest(lit.pixel(ox - 12, cy).unwrap()),
                brightest(dark.pixel(ox - 12, cy).unwrap()),
            );
            assert_eq!(a, b, "button {i} lit with the cursor on another");
        }
    }

    /// A disabled Copy is drawn faint — visibly "not now" rather than a button
    /// that simply didn't respond.
    #[test]
    fn a_disabled_button_draws_a_faint_glyph() {
        let live = bar(&NO_SLOTS);
        let mut slots = NO_SLOTS;
        slots[0].enabled = false;
        let dead = bar(&slots);
        let cx = (ENVELOPE_W as f32 / 2.0 + crate::pill::buttons::island_centre(0)) as u32;
        let cy = cy(&live, 1.0);
        // The brightest pixel anywhere in the glyph box, which is the glyph.
        let glyph = |pm: &Pixmap| {
            (cx - 11..cx + 11)
                .flat_map(|x| (cy - 11..cy + 11).map(move |y| (x, y)))
                .map(|(x, y)| brightest(pm.pixel(x, y).unwrap()))
                .max()
                .unwrap()
        };
        assert!(
            (glyph(&dead) as f32) < glyph(&live) as f32 * 0.6,
            "disabled {} against live {}",
            glyph(&dead),
            glyph(&live)
        );
        assert!(glyph(&dead) > 20, "the disabled glyph vanished");
        // And only that button dims: Settings is untouched.
        let sx = (ENVELOPE_W as f32 / 2.0 + crate::pill::buttons::island_centre(2)) as u32;
        let settings = |pm: &Pixmap| {
            (sx - 11..sx + 11)
                .flat_map(|x| (cy - 11..cy + 11).map(move |y| (x, y)))
                .map(|(x, y)| brightest(pm.pixel(x, y).unwrap()))
                .max()
                .unwrap()
        };
        assert_eq!(settings(&dead), settings(&live));
    }

    /// The gaps between islands are drawn, faintly, and survive the trip to the
    /// screen.
    ///
    /// A layered window is hit-tested by per-pixel alpha, so an alpha of zero
    /// in the gap is a hole the mouse falls through — which would make the gaps
    /// the dead zones the slabs exist to abolish. The surface is supersampled and
    /// halved on the way out, so the alpha has to survive that too: this draws
    /// through the same `Surface` `PillWindow` uses.
    #[test]
    fn the_gaps_between_islands_are_not_holes() {
        let mut surface = crate::pill::surface::Surface::new(ENVELOPE_W, ENVELOPE_H).unwrap();
        surface.draw(
            1.0,
            &Frame {
                geom: Geom::of(ISLANDS),
                bars: FLAT,
                field: None,
                slots: NO_SLOTS,
                label: NO_LABEL,
                style: BodyStyle::Islands,
            },
        );
        let out = surface.pixels();

        let cy = cy(out, 1.0);
        // The middle of each gap: between Copy and Dictate, and between
        // Dictate and Settings.
        for (i, b) in BUTTONS.iter().enumerate().take(BUTTONS.len() - 1) {
            let mid_x = (crate::pill::buttons::island_centre(i)
                + b.w / 2.0
                + crate::pill::buttons::ISLAND_GAP / 2.0)
                + ENVELOPE_W as f32 / 2.0;
            let p = out.pixel(mid_x.round() as u32, cy).unwrap();
            assert!(p.alpha() > 0, "gap {i} is a hole: {p:?}");
            // And invisible: it must not read as a bridge between two islands.
            assert!(p.alpha() < 16, "gap {i} is visible: {p:?}");
        }
        // Past the last island, the end padding stays a hole.
        let outside = (ENVELOPE_W as f32 / 2.0 + BodyStyle::Islands.bar_width() / 2.0 + 1.0) as u32;
        assert_eq!(out.pixel(outside, cy).unwrap().alpha(), 0);
    }

    /// Draw the expanded bar with the label saying `fade`.
    fn with_label(fade: &Fade) -> Pixmap {
        let mut pm = envelope();
        draw(
            &mut pm,
            1.0,
            &Frame {
                geom: Geom::of(ISLANDS),
                bars: FLAT,
                field: None,
                slots: NO_SLOTS,
                label: *fade,
                style: BodyStyle::Islands,
            },
        );
        pm
    }

    /// One settled text, fully faded in.
    fn showing(text: &'static str) -> Fade {
        Fade {
            from: None,
            to: Some(text),
            t: 1.0,
        }
    }

    /// The drawn extent of row `y`, left to right.
    fn rows_x(pm: &Pixmap, y: u32) -> (u32, u32) {
        let r = runs(pm, y);
        (r[0].0, r.last().unwrap().1)
    }

    /// The rows the label's chip occupies, measured off the drawn pixels:
    /// every drawn row above the button bar's top edge, which is the only thing
    /// up there that is not the pill.
    fn label_rows(pm: &Pixmap) -> Vec<u32> {
        let bar_top = pill_centre_y(pm.height() as f32, 1.0) - BAR_H / 2.0;
        (0..bar_top as u32)
            .filter(|&y| (0..pm.width()).any(|x| pm.pixel(x, y).unwrap().alpha() > 8))
            .collect()
    }

    /// With nothing hovered the label is not merely faint — there are no pixels
    /// above the pill at all. "Nothing is shown when no button is hovered" is a
    /// claim about the surface, not about an alpha.
    #[test]
    fn no_hover_draws_no_label() {
        let pm = bar(&NO_SLOTS);
        assert!(label_rows(&pm).is_empty(), "{:?}", label_rows(&pm));
    }

    /// A hovered button's name is a chip above the bar, clear of it — text on a
    /// surface of its own, because a bare light face over a light desktop is
    /// not text at all.
    #[test]
    fn a_hovered_button_draws_a_chip_above_the_bar() {
        let pm = with_label(&showing("Settings"));
        let rows = label_rows(&pm);
        assert!(!rows.is_empty(), "the label drew nothing");
        // It sits where the layout says, and does not touch the bar.
        let want = label_centre_y(ENVELOPE_H as f32, 1.0, Geom::of(ISLANDS).h);
        let (top, bottom) = (rows[0] as f32, *rows.last().unwrap() as f32);
        assert!(
            (top - (want - LABEL_H / 2.0)).abs() <= 2.0
                && (bottom - (want + LABEL_H / 2.0)).abs() <= 2.0,
            "chip spans {top}..{bottom}, wanted {want} +- {}",
            LABEL_H / 2.0
        );
        let bar_top = pill_centre_y(ENVELOPE_H as f32, 1.0) - BAR_H / 2.0;
        assert!(bottom < bar_top, "the chip touches the bar");
        // Dark body, light text: the two things that make it readable on any
        // desktop, checked as the pill's own body is.
        let cy = want.round() as u32;
        let ink = (cy - 4..cy + 4)
            .flat_map(|y| (0..ENVELOPE_W).map(move |x| (x, y)))
            .map(|(x, y)| brightest(pm.pixel(x, y).unwrap()))
            .max()
            .unwrap();
        assert!(ink > 120, "no light text in the chip ({ink})");
        // Just inside the chip's left edge, clear of the text: dark body.
        let body = brightest(pm.pixel(rows_x(&pm, cy).0 + 3, cy).unwrap());
        assert!(body < 60, "the chip's body is not dark ({body})");
    }

    /// The chip is sized to the text it holds — a fixed-width slab would leave
    /// "Settings" swimming in it and clip "Copy last transcript".
    #[test]
    fn the_chip_is_sized_to_its_text() {
        let width = |text: &'static str| {
            let pm = with_label(&showing(text));
            let y = label_centre_y(ENVELOPE_H as f32, 1.0, Geom::of(ISLANDS).h).round() as u32;
            runs(&pm, y)
                .iter()
                .map(|(a, b)| (*a, *b))
                .fold((u32::MAX, 0), |(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
        };
        let (s0, s1) = width("Settings");
        let (c0, c1) = width("Copy last transcript");
        assert!(c1 - c0 > s1 - s0, "the chip ignored its text");
        // Both centred on the pill, and inside the envelope.
        for (lo, hi) in [(s0, s1), (c0, c1)] {
            let centre = (lo + hi) as f32 / 2.0;
            assert!(
                (centre - ENVELOPE_W as f32 / 2.0).abs() <= 2.0,
                "off centre"
            );
            assert!(hi < ENVELOPE_W, "the chip overflows the envelope");
        }
    }

    /// Mid-crossfade there is **one** chip, not two dissolving through each
    /// other — measured off the drawn pixels, so a renderer that drew a chip
    /// per text would fail here whatever the widths said.
    #[test]
    fn the_crossfade_draws_one_chip() {
        let fade = Fade {
            from: Some("Settings"),
            to: Some("Copy last transcript"),
            t: 0.5,
        };
        let pm = with_label(&fade);
        let y = label_centre_y(ENVELOPE_H as f32, 1.0, Geom::of(ISLANDS).h).round() as u32;
        // The chip's own row, above the text's ink: one continuous run.
        let edge = (y as f32 - LABEL_H / 2.0 + 2.0) as u32;
        assert_eq!(runs(&pm, edge).len(), 1, "{:?}", runs(&pm, edge));
        // And its width is between the two texts' own.
        let span = |f: &Fade| {
            let pm = with_label(f);
            let r = runs(&pm, edge);
            r.last().unwrap().1 - r[0].0
        };
        let narrow = span(&showing("Settings"));
        let wide = span(&showing("Copy last transcript"));
        let mid = span(&fade);
        assert!(narrow < mid && mid < wide, "{narrow} {mid} {wide}");
    }

    const CLICK_REC: PillMode = PillMode::Recording {
        origin: Origin::Click,
    };

    /// The click-started pill is **one body**, at its own width — not the bar's
    /// three islands, and not the hotkey pill's. Measured off the drawn
    /// pixels, so a renderer that kept the islands would fail here.
    #[test]
    fn the_click_started_pill_draws_one_body_at_its_settled_width() {
        let pm = frame(CLICK_REC, &FLAT);
        let body = runs(&pm, cy(&pm, 1.0));
        assert_eq!(body.len(), 1, "{body:?}");
        let width = body[0].1 - body[0].0 + 1;
        assert!(width.abs_diff(CLICK_W as u32) <= 2, "body width {width}");
        // And the hotkey pill is untouched beside it.
        let bare = runs(&frame(REC, &FLAT), cy(&pm, 1.0));
        assert_eq!(bare.len(), 1);
        assert!((bare[0].1 - bare[0].0 + 1).abs_diff(SESSION_W as u32) <= 2);
    }

    /// Confirm is a filled disc and cancel is not — the one piece of chrome
    /// that changes meaning rather than looks. Read off the pixels either side
    /// of the body's centre, clear of both glyphs' strokes.
    #[test]
    fn confirm_is_a_filled_disc_and_cancel_is_barely_one() {
        let pm = frame(CLICK_REC, &FLAT);
        let cy = cy(&pm, 1.0);
        let cx = ENVELOPE_W as f32 / 2.0;
        // The brightest and darkest pixel inside each disc, over a box that
        // holds the whole 20px circle and nothing outside it.
        let box_at = |i: usize| -> (u8, u8) {
            let dx = cx + check_centre(CLICK_W, i);
            let px: Vec<u8> = (-7i32..=7)
                .flat_map(|x| (-7i32..=7).map(move |y| (x, y)))
                .map(|(x, y)| {
                    brightest(
                        pm.pixel((dx as i32 + x) as u32, (cy as i32 + y) as u32)
                            .unwrap(),
                    )
                })
                .collect();
            (*px.iter().min().unwrap(), *px.iter().max().unwrap())
        };
        let (cancel_lo, cancel_hi) = box_at(0);
        let (confirm_lo, confirm_hi) = box_at(1);
        // Confirm is filled: even its darkest pixel is only dark because the
        // glyph is knocked out of it.
        assert!(
            confirm_hi > 200,
            "confirm is not a filled disc ({confirm_hi})"
        );
        assert!(
            confirm_lo < confirm_hi / 3,
            "the check is not knocked out ({confirm_lo} in {confirm_hi})"
        );
        // Cancel is a 10% wash with a white mark on it — nowhere near a
        // default, and still visibly a target.
        assert!(cancel_hi > 150, "cancel has no glyph on it ({cancel_hi})");
        assert!(
            cancel_lo < 60 && cancel_lo < confirm_hi / 3,
            "cancel's disc reads as filled ({cancel_lo})"
        );
    }

    /// The buttons are *inside* the body, with the waveform between them —
    /// the layout the ticket states, measured off where they were drawn.
    #[test]
    fn the_check_sits_inside_the_body_with_the_row_between() {
        let pm = frame(CLICK_REC, &[1.0; BAR_COUNT]);
        let cy = cy(&pm, 1.0);
        let cx = ENVELOPE_W as f32 / 2.0;
        // Just inside the gap between a disc and the row is body, not a bar
        // and not a disc.
        let inner = check_centre(CLICK_W, 1) - CHECK_BUTTON / 2.0 - 2.0;
        for dx in [-inner, inner] {
            let p = brightest(pm.pixel((cx + dx) as u32, cy).unwrap());
            assert!(p < 60, "the row or a disc reached {dx} ({p})");
        }
    }

    /// The waveform is **centred in the gap the check leaves it**, rather than
    /// running under the buttons or filling the gap for the sake of it.
    ///
    /// Since #75 the row is its own size and the 34 is only the room it has:
    /// seven bars span ~23, which fits, so the fit has nothing to do here and
    /// the row sits centred with clear body either side of it.
    ///
    /// The claim is against the *settled* shape. Mid-morph the pair pass
    /// through each other as the buttons separate out of the centre, which is
    /// the bar's own fold-out read from the other side: what makes it one
    /// gesture is that both are derived from the same lerp, not that they
    /// never overlap.
    #[test]
    fn the_row_sits_centred_between_the_two_buttons() {
        let settled = Geom::of(CLICK_REC);
        let Body {
            w: body_w,
            h: body_h,
            ..
        } = body_of(&settled, 1.0);
        let free = row_span(&settled, 1.0).min(body_w);
        let natural = Bars::new(1.0, body_h).span(BAR_COUNT);
        assert!(natural < free, "the row no longer fits its gap ({natural})");
        assert_eq!(
            bars_of(&settled, 1.0).span(BAR_COUNT),
            natural,
            "the fit squeezed a row that fits"
        );
        let inner = check_x(&settled, 1, 1.0) - CHECK_BUTTON / 2.0;
        assert!(natural / 2.0 < inner, "the row reached the check");
        // And that is what is drawn, centred on the pill's own middle.
        let cx = ENVELOPE_W / 2;
        let (first, last) = lit_span(&frame(CLICK_REC, &[1.0; BAR_COUNT]));
        let drawn = last - first + 1;
        assert!(
            (natural as u32).abs_diff(drawn) <= 2,
            "the row spans {drawn}, not {natural}"
        );
        assert!(
            (first + last).abs_diff(2 * cx) <= 1,
            "the row is off centre: {first}..{last} about {cx}"
        );
    }
}
