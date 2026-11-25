// The pill's motion model: every mode is one interpolable [`Geom`], and every
// transition is a lerp between two of them off a start time and an [`Ease`].
//
// This is the whole animation system. There is no per-mode bespoke tween, no
// "fade the flash out over the last 30% of its linger", no resize-then-fade —
// one shape morphs into another, and the adapter derives each frame by asking a
// running [`Motion`] what the geometry is *now*. Settled in #18, where a
// prototype swept four motion profiles over real `UpdateLayeredWindow` frames
// and SNAPPY won.
//
// Two consequences worth stating, because they are what makes the resident pill
// possible at all:
//
// - **`Hidden` is the nub's shape at alpha 0.** Revealing is therefore one
//   motion — the alphas come up — rather than a fade plus a resize. Every mode
//   the pill can be in is the same silhouette at a different size, so there is
//   never a frame where the shape is ambiguous.
// - **The pill only ever animates its pixels.** The window sits at a fixed
//   [`ENVELOPE_W`]x[`ENVELOPE_H`], and a Geom is drawn centred in the
//   [`PILL_BAND_H`] band at the bottom of it — since #46 the surface is taller
//   than the pill, because the label lives above it. Nothing is resized, moved,
//   or reallocated to run an animation.
//
// The buttons' own layout — islands, slots, discs and their hit slabs — is
// `pill::buttons`', since it changes with the button lists; this is the shape
// every mode morphs through, and every length of the pill that is not a button.
//
// Pure: no winit, no Win32, no `Instant::now()`. `Motion::at` takes the `now`
// it is asked about, exactly like the cores do.

use crate::pill::buttons::{BodyStyle, BAR_H, BUTTONS, BUTTON_COUNT, CENTRE, CLICK_H, CLICK_W};
use crate::pill::core::PillMode;
use crate::session::Origin;
use std::time::{Duration, Instant};

/// The pill's resting silhouette — what `Idle` renders and what `Hidden` keeps
/// at alpha 0. Settled in #17/#27.
pub const NUB_W: f32 = 36.0;
pub const NUB_H: f32 = 10.0;
/// Fully rounded at this height, and stated rather than derived: the nub is the
/// one size whose radius was judged by eye rather than off the shape ratio.
const NUB_RADIUS: f32 = 5.0;

/// How far outside the nub — or the bar, once open — a cursor counts as having
/// reached it, in logical pixels. The nub is 36x10 and deliberately small;
/// asking the cursor to land on it exactly would make the bar hard to open, and
/// asking only that the cursor be on the *window* would open it from across
/// the envelope. The check's slabs stop short of the nub's reach — see
/// `buttons::CHECK_SLAB_INNER`.
pub const HOVER_REACH: f32 = 8.0;

/// The window's fixed size, in logical pixels: everything the pill can put on
/// screen at once. Every mode animates within this rect, so no window move or
/// buffer reallocation is ever part of a transition.
///
/// **The envelope is no longer the largest mode.** Until #46 it was the button
/// bar plus a margin, and every Geom was drawn centred in it. The label sits
/// *above* the pill in the same layered window — a second `WS_EX_NOACTIVATE`
/// window would double the surface-hazard footprint and let the style-clobbering
/// bug bite twice — so the surface is now two bands: [`PILL_BAND_H`] at the
/// bottom, which is the old envelope and is where every Geom is centred, and
/// the label's band above it.
///
/// Growing it does not move the pill. The pill's band is anchored to the
/// *bottom* of the surface and [`crate::pill::PILL_BOTTOM_MARGIN`] is measured
/// from the same edge, so the nub and the session pill sit exactly where they
/// did and the window grew upwards into empty screen.
pub const ENVELOPE_W: u32 = 260;
pub const ENVELOPE_H: u32 = 80;

/// The envelope in device pixels at `scale`: the window's size, and its
/// surface's. Never empty, so a degenerate scale still makes a window.
pub fn envelope_px(scale: f32) -> (u32, u32) {
    let px = |logical: u32| ((logical as f32 * scale).round() as u32).max(1);
    (px(ENVELOPE_W), px(ENVELOPE_H))
}

/// The band at the bottom of the envelope the pill itself lives in — the old
/// envelope, unchanged: the button bar is 118x32, and this holds it with a
/// margin all round for the inert end padding and the outermost island's
/// anti-aliased edge.
///
/// Every [`Geom`] is drawn centred in *this*, not in the surface. Which is the
/// one thing that has to stay true for the pill not to have moved.
pub const PILL_BAND_H: f32 = 36.0;

/// The label's text size, in logical pixels. Small: it is a name for what is
/// under the cursor, not a message.
pub const LABEL_PX: f32 = 11.5;

/// The label's chip: its height, and the clear space either side of the text
/// inside it.
///
/// The text floats over bare desktop, and the pill's own argument applies to it
/// twice over — a light face is invisible on a light desktop, and there is no
/// near-black body under a label as there is under a glyph. So the label wears
/// the pill's own surface, in the pill's own colours: a fourth island, above
/// the three.
pub const LABEL_H: f32 = 20.0;
pub const LABEL_PAD_X: f32 = 9.0;

/// Clear space between the chip's bottom edge and the button bar's top one.
const LABEL_GAP: f32 = 8.0;

/// The label's text colour and alpha — the hairline's near-white, so the chip
/// and the pill read as the same family rather than as a tooltip borrowed from
/// somewhere else.
pub const LABEL_TEXT: Rgb = HAIRLINE;
pub const LABEL_TEXT_A: f32 = 245.0;

/// The pill's centre line inside a surface `surface_h` device pixels tall.
///
/// Bottom-anchored, which is the whole of "the pill sits at the bottom of a
/// taller surface": every length the renderer derives comes off this rather
/// than off the pixmap's middle.
pub fn pill_centre_y(surface_h: f32, scale: f32) -> f32 {
    surface_h - PILL_BAND_H * scale / 2.0
}

/// The label's centre line: a fixed gap above the top edge of a pill `body_h`
/// logical pixels tall.
///
/// Measured from the pill rather than from the top of the surface, because what
/// the gap has to look right against is the thing the label is naming — and
/// from the pill **as it is this frame**, not from the bar it was. A chip
/// anchored to the bar's height would hold its place while the bar collapsed
/// out from under it, leaving "Copied" pointing at 20px of bare desktop with a
/// nub below. Off `Geom::h` it rides the collapse down as part of the same
/// lerp, with no second clock — the islands' offsets are derived the same way.
pub fn label_centre_y(surface_h: f32, scale: f32, body_h: f32) -> f32 {
    pill_centre_y(surface_h, scale) - (body_h / 2.0 + LABEL_GAP + LABEL_H / 2.0) * scale
}

/// The session pill's own size, settled in #41 — the mid-size silhouette read
/// better as the *recording* state than anything did as idle, so recording took
/// it and the nub went smaller. It was the envelope until the button bar grew
/// past it.
pub const SESSION_W: f32 = 62.0;
const SESSION_H: f32 = 28.0;

// --- The waveform ------------------------------------------------------
//
// The waveform has a metric of its own (#75), in logical pixels, scaled by DPI
// like every other length.
//
// It used to be fractions of whatever body the Geom carried, which meant every
// body width got its own bar width: the hotkey pill's 62 drew ~1.8px bars and
// the click-started pill's 112 drew ~2.6px ones, and the two recording pills
// read as different features. Nothing about how a session was *started* is
// supposed to change how loud the room looks. The body now decides only how
// much room the row gets, never how thick a bar is.
//
// The numbers are the hotkey pill's, which is the shape #18 and #41 were tuned
// against and the one most sessions wear.

/// A bar's width and the gap between two of them.
pub const WAVE_BAR_W: f32 = 1.75;
pub const WAVE_GAP: f32 = 1.75;
/// A silent bar's height, and a bar's height at full amplitude.
///
/// Resting height > bar width: idle bars read as short pills instead of dots,
/// so the resting silhouette is clearly a row of bars. And well below the
/// tallest, or quiet and loud speech stop being tellable apart.
pub const WAVE_MIN_H: f32 = 4.5;
pub const WAVE_MAX_H: f32 = 19.0;
/// Clear space between the tallest bar and the body's inner edge, which is what
/// stops a bar poking through the hairline on a body shorter than the row was
/// authored for — every mid-morph frame between the nub and a session, and
/// between the button bar and a click-started pill.
pub const WAVE_CLEAR: f32 = 2.5;

/// ...and the most of a body it may ever take, which is what keeps it from
/// eating one. On a nub-tall body an absolute 2.5 either side leaves 2 of 7 and
/// the row all but vanishes for the first frames of a reveal; a share of the
/// body degrades instead, and never binds at any size a mode actually rests at.
pub const WAVE_CLEAR_MAX: f32 = 0.2;

/// How far the hover indicator sits inside its island, in logical pixels.
pub const INDICATOR_INSET: f32 = 3.0;

/// The pill's near-black body. Dark enough to read as an overlay rather than a
/// widget on every desktop; the light hairline is what makes it findable on a
/// black one (fill alpha is not that dial — see #18 round 2).
pub const BODY: Rgb = Rgb(13, 13, 13);

/// The edge the pill is *found* by, drawn on every mode. Modes with something
/// to say stroke their accent over it rather than instead of it.
pub const HAIRLINE: Rgb = Rgb(220, 224, 232);

/// The nub's hairline alpha. Present enough to separate from a black desktop,
/// faint enough not to compete with what the user is doing.
const NUB_BORDER_A: f32 = 120.0;
/// The nub's fill alpha — considerably below the session pill's 245, because
/// the nub is a marker rather than a surface.
const NUB_FILL_A: f32 = 140.0;

/// The session pill's fill alpha, held over from #41. Also the label chip's —
/// the chip is the pill's own surface at another size, not a second material.
pub const PILL_FILL_A: f32 = 245.0;

/// The hairline's alpha, and the floor no mode's border ever drops below. The
/// body is near-black, so on a black desktop nothing but a light edge separates
/// it — and fill alpha is not the dial that fixes that. Whatever a mode's accent
/// is doing, the pill stays findable.
pub const HAIRLINE_A: f32 = 120.0;

/// A calm, muted success green — distinct from the settings lime, not loud.
pub const SUCCESS: Rgb = Rgb(74, 188, 120);
/// A muted red for the failure flash: "that one didn't land", not an alarm.
pub const ERROR: Rgb = Rgb(214, 96, 96);
/// Neutral cool-grey for the "working" breath while the worker runs.
const PROCESSING: Rgb = Rgb(190, 192, 200);

/// The terminal flash's accent alpha — loud, because it is the one thing the
/// user reads peripherally while looking at where the text landed.
const FLASH_BORDER_A: f32 = 235.0;

/// The content's opacity while Draft works and flashes. Full: the dot field
/// says "working" by cooling and flowing (`pill::scope`), not by dimming.
const PROCESSING_BARS_A: f32 = 1.0;

/// The "working" border at the top of its breath. The bottom is
/// [`HAIRLINE_A`], which [`breathe`] floors it at.
const PROCESSING_BORDER_A: f32 = 220.0;

/// An 8-bit RGB triple. Interpolated channelwise, which is not perceptually
/// correct — but every pair the pill lerps between is either the same colour or
/// a swap under a simultaneous alpha change, where the difference is invisible.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    fn lerp(self, to: Rgb, t: f32) -> Rgb {
        let c = |a: u8, b: u8| {
            (a as f32 + (b as f32 - a as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Rgb(c(self.0, to.0), c(self.1, to.1), c(self.2, to.2))
    }
}

/// Everything about how the pill looks, as numbers that can be interpolated.
///
/// One struct for every mode: if a state cannot be expressed here, the morph
/// model is wrong (#18 said so explicitly, and nothing has needed an escape
/// hatch since). Sizes are logical pixels; alphas are 0..255 for the colours
/// the renderer writes directly and 0..1 for the two opacity multipliers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Geom {
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub fill: Rgb,
    pub fill_a: f32,
    pub border: Rgb,
    pub border_a: f32,
    pub border_w: f32,
    /// The bar row's opacity. 0 means no row at all — the nub has none.
    pub bars: f32,
    /// The button bar's opacity — and, since #44, its *growth progress* too:
    /// the flankers' offset from the centre island is this number times their
    /// settled offset. One field for both because the fold-out has to be one
    /// lerp with everything else rather than a second animation bolted beside
    /// it, and a stagger would need a clock the Geom cannot carry.
    pub buttons: f32,
    /// The click-started session's cancel and confirm discs, 0..1 (#47).
    ///
    /// A second field rather than a reuse of `buttons`, because the two are
    /// *opposite* through the one transition they both appear in: the bar's
    /// three glyphs are on their way out over exactly the 170 ms these two are
    /// coming in, which is what "crossfading in place" is. One number could
    /// not say both.
    ///
    /// It is also how wide the waveform is: the row's span is the body less
    /// what this has claimed at either end, so the bars widen back out as the
    /// buttons leave on the handoff rather than jumping at the mode change.
    pub check: f32,
}

impl Geom {
    /// The geometry `mode` rests at. Every transition is a lerp between two of
    /// these, so this table is the entire visual specification of the pill.
    pub fn of(mode: PillMode) -> Self {
        match mode {
            // The nub at alpha 0 — same shape, nothing drawn. That equality is
            // what makes a reveal one motion instead of two.
            PillMode::Hidden => Geom {
                fill_a: 0.0,
                border_a: 0.0,
                ..Geom::of(PillMode::Idle)
            },
            PillMode::Idle => Geom {
                w: NUB_W,
                h: NUB_H,
                radius: NUB_RADIUS,
                fill: BODY,
                fill_a: NUB_FILL_A,
                border: HAIRLINE,
                border_a: NUB_BORDER_A,
                border_w: 1.0,
                bars: 0.0,
                buttons: 0.0,
                check: 0.0,
            },
            // Under islands the expanded pill is the *centre* island — the
            // bar's other two are drawn beside it by the renderer, sliding out
            // from behind it as `buttons` comes up. So the Geom that morphs is
            // Dictate's, and the nub grows into the button under the cursor
            // rather than into a body that is about to be three shapes.
            PillMode::Expanded {
                style: BodyStyle::Islands,
            } => {
                let dictate = &BUTTONS[CENTRE];
                Geom {
                    w: dictate.w,
                    h: dictate.height(),
                    radius: dictate.radius(),
                    fill_a: PILL_FILL_A,
                    border_a: HAIRLINE_A,
                    buttons: 1.0,
                    ..Geom::of(PillMode::Idle)
                }
            }
            // Under unified there is nothing beside it: the Geom is the whole
            // body, and the slots are regions the renderer measures inside it.
            //
            // 104x32, on the click-started pill's own radius rule rather than a
            // full round — which is what makes the handover to it a MORPH
            // between two uniform-slot bodies of nearly equal width, and not a
            // second treatment. The stadium is unavailable here by
            // construction: one body cannot mark one of three slots by shape.
            PillMode::Expanded {
                style: style @ BodyStyle::Unified,
            } => {
                let w = style.bar_width();
                Geom {
                    w,
                    h: BAR_H,
                    radius: shape_radius(w, BAR_H),
                    fill_a: PILL_FILL_A,
                    border_a: HAIRLINE_A,
                    buttons: 1.0,
                    ..Geom::of(PillMode::Idle)
                }
            }
            // The bars are what say "live", so recording wears the bare
            // hairline and no accent.
            //
            // Origin decides presentation and nothing else: a click-started
            // session is a wider body carrying the two buttons the "release
            // the key" gesture stood for, and is otherwise the same mode.
            PillMode::Recording {
                origin: Origin::Hotkey,
            } => Geom::session(),
            PillMode::Recording {
                origin: Origin::Click,
            } => Geom {
                w: CLICK_W,
                h: CLICK_H,
                radius: shape_radius(CLICK_W, CLICK_H),
                check: 1.0,
                ..Geom::session()
            },
            // The handoff's whole visual content: the neutral border arrives
            // and the row dims, over the 320 ms the bars are also falling flat.
            // The breath is layered on top of this by the adapter — it is a
            // sustained oscillation, not a transition between two states.
            PillMode::Processing { .. } => Geom {
                border: PROCESSING,
                border_a: PROCESSING_BORDER_A,
                bars: PROCESSING_BARS_A,
                ..Geom::session()
            },
            PillMode::Done { ok, .. } => Geom {
                border: if ok { SUCCESS } else { ERROR },
                border_a: FLASH_BORDER_A,
                bars: PROCESSING_BARS_A,
                ..Geom::session()
            },
        }
    }

    /// The shape every in-session mode shares: the full-size pill with a bar
    /// row, wearing the bare hairline. Recording is exactly this; Processing
    /// and Done are this with an accent and a dimmed row.
    ///
    /// A named constructor rather than `Geom::of(Recording { .. })`, which
    /// would need an [`Origin`](crate::session::Origin) invented purely to
    /// reach a base shape that has nothing to do with how the session started.
    fn session() -> Self {
        Geom {
            w: SESSION_W,
            h: SESSION_H,
            radius: shape_radius(SESSION_W, SESSION_H),
            fill: BODY,
            fill_a: PILL_FILL_A,
            border: HAIRLINE,
            border_a: HAIRLINE_A,
            border_w: 1.0,
            bars: 1.0,
            buttons: 0.0,
            check: 0.0,
        }
    }

    /// This shape with the lights off: same silhouette, *nothing* drawn.
    ///
    /// What a conceal aims at. Every opacity goes, not just the body's — the
    /// bar row is drawn at its own opacity and would otherwise outlive the pill
    /// it sits in, leaving a row of white marks on the desktop after the body
    /// has faded out from under them.
    ///
    /// Note `Geom::of(Hidden).blanked()` is itself — the nub is already blank —
    /// so concealing a resident pill is unchanged.
    fn blanked(self) -> Self {
        Geom {
            fill_a: 0.0,
            border_a: 0.0,
            bars: 0.0,
            buttons: 0.0,
            check: 0.0,
            ..self
        }
    }

    /// `self` at `t`, on the way to `to`. `t` is already eased.
    pub fn lerp(self, to: Geom, t: f32) -> Geom {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Geom {
            w: f(self.w, to.w),
            h: f(self.h, to.h),
            radius: f(self.radius, to.radius),
            fill: self.fill.lerp(to.fill, t),
            fill_a: f(self.fill_a, to.fill_a),
            border: self.border.lerp(to.border, t),
            border_a: f(self.border_a, to.border_a),
            border_w: f(self.border_w, to.border_w),
            bars: f(self.bars, to.bars),
            buttons: f(self.buttons, to.buttons),
            check: f(self.check, to.check),
        }
    }
}

/// The session pill's corner radius, as the shape ratio #25 settled derives it:
/// a fixed fraction of the shorter side, clamped to a full round.
fn shape_radius(w: f32, h: f32) -> f32 {
    const RADIUS_RATIO: f32 = 18.0 / 42.0;
    (w.min(h) * RADIUS_RATIO).min(h / 2.0)
}

/// How a transition's progress is shaped over its duration.
///
/// There is deliberately no overshoot here. #18 swept SPRINGY and SNAPBACK
/// against SNAPPY over live frames; overshoot on a 36x10 nub reads as a wobble
/// rather than as energy, and on the reveal it puts the pill briefly *larger*
/// than the mode it is arriving at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ease {
    Linear,
    OutCubic,
}

impl Ease {
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::OutCubic => 1.0 - (1.0 - t).powi(3),
        }
    }
}

/// One transition: how long it runs and how it is shaped. A zero duration is a
/// snap, which is a real answer for some pairs rather than a missing entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Tween {
    pub dur: Duration,
    pub ease: Ease,
}

impl Tween {
    const SNAP: Tween = Tween {
        dur: Duration::ZERO,
        ease: Ease::Linear,
    };

    const fn out_cubic(ms: u64) -> Tween {
        Tween {
            dur: Duration::from_millis(ms),
            ease: Ease::OutCubic,
        }
    }

    /// How far through the tween `elapsed` is, 0..1 and not yet eased. A snap
    /// is 1 at once.
    pub fn progress(self, elapsed: Duration) -> f32 {
        if self.dur.is_zero() {
            return 1.0;
        }
        (elapsed.as_secs_f32() / self.dur.as_secs_f32()).clamp(0.0, 1.0)
    }

    /// [`Self::progress`], eased.
    pub fn eased(self, elapsed: Duration) -> f32 {
        self.ease.apply(self.progress(elapsed))
    }
}

/// The reveal: nothing on screen to the nub.
pub const REVEAL: Tween = Tween::out_cubic(140);
/// The conceal: back to nothing. Quicker than the reveal — arriving wants to be
/// noticed, leaving does not.
pub const CONCEAL: Tween = Tween::out_cubic(120);
/// Into live capture. The fastest transition the pill makes: it is answering a
/// key the user is holding down right now.
pub const TO_RECORDING: Tween = Tween::out_cubic(90);
/// The handoff: Recording → Processing. The border's arrival and the bars'
/// fall are one gesture, so they share this clock and this easing — see
/// [`handoff_damping`], which drains the waveform over it.
///
/// Long, because the bars ease to flat over it instead of freezing: flat is a
/// state — "stopped listening" — where a frozen height is an accident of when
/// the key happened to be released.
///
/// Linear, not eased: energy draining at a steady rate reads as the pill losing
/// interest, where an ease-out reads as the bars being dragged down by hand.
pub const HANDOFF: Tween = Tween {
    dur: Duration::from_millis(320),
    ease: Ease::Linear,
};

/// The live waveform's remaining share, `elapsed` into the [`HANDOFF`] — 1 at
/// the mode change, 0 once it is over.
// The bar row's drain; only the bar row's preview draws it since the dot field.
#[cfg(test)]
pub fn handoff_damping(elapsed: Duration) -> f32 {
    1.0 - HANDOFF.eased(elapsed)
}
/// The bar becoming a click-started session's pill: three islands into one
/// body, with the bar's glyphs going out over exactly the time cancel and
/// confirm come in.
///
/// Slower than [`TO_RECORDING`], which is the pill answering a key the user is
/// holding down *right now*. This one is answering a click that has already
/// landed, and it is a morph between two shapes the user is looking at rather
/// than an appearance — it can afford to be read.
pub const MORPH: Tween = Tween::out_cubic(170);
/// A cancelled session collapsing back to the nub.
///
/// The bar's own opening gesture, at its own length: cancelling takes the pill
/// back to where it was opened from, so it covers that distance in the time
/// opening it took. There is deliberately no reverse edge to `Expanded` — a
/// cancelled session returns to the nub, which makes the handover
/// forward-only by construction.
pub const CANCELLED: Tween = Tween::out_cubic(110);
/// Back to the nub after the flash retires.
pub const TO_IDLE: Tween = Tween::out_cubic(160);
/// Hover in and out: the nub growing into the bar, and collapsing back.
pub const HOVER_IN: Tween = Tween::out_cubic(110);
pub const HOVER_OUT: Tween = Tween::out_cubic(90);

/// The hover indicator moving between buttons: [`HOVER_OUT`] — the same
/// gesture at a smaller scale.
const HOVER_FADE: Tween = HOVER_OUT;

/// How lit each button is this frame, and whether it can be lit at all.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Slot {
    /// The indicator's opacity behind this button, 0..1.
    pub hover: f32,
    /// A disabled button's glyph is drawn faint and its slab is inert — see
    /// [`crate::pill::core::Pill::set_has_history`].
    pub enabled: bool,
}

/// One [`Slot`] per button, in the button list's own order — the renderer's
/// second input beside the [`Geom`]. An array rather than a slice, so a
/// mismatched length is a compile error rather than a button quietly drawn at
/// its defaults.
pub type Slots = [Slot; BUTTON_COUNT];

/// Live, unlit — what a button is when nobody has said otherwise. Deliberately
/// not `derive`d: a defaulted `enabled: false` would draw every glyph faint.
impl Default for Slot {
    fn default() -> Self {
        Self {
            hover: 0.0,
            enabled: true,
        }
    }
}

/// One value fading into the next: what it is heading for, what it is coming
/// from, and when it started changing between them.
///
/// The machine both of the pill's per-button surfaces run — the hover
/// indicator over the bar, and the label over that — so a fix to how one of
/// them fades reaches the other. Either side may be `None`: that is fading in
/// from nothing and out to it, the same crossfade with one layer missing.
#[derive(Clone, Copy, Debug)]
pub struct Crossfade<T> {
    current: Option<T>,
    /// What the fade is coming *from*, so a change from one value to the next
    /// dims the old one over exactly the time the new one comes up.
    previous: Option<T>,
    started: Instant,
    tween: Tween,
}

impl<T: Copy + PartialEq> Crossfade<T> {
    /// Nothing shown, and nothing fading.
    pub fn new(tween: Tween, now: Instant) -> Self {
        Self {
            current: None,
            previous: None,
            started: now,
            tween,
        }
    }

    /// Head for `to`, and say whether that moved anything.
    ///
    /// A no-op when it hasn't — restarting the fade on every `CursorMoved`
    /// would leave it permanently mid-fade while the cursor wanders inside one
    /// slab. The caller reads the answer to decide whether a frame is owed,
    /// rather than testing the same thing again.
    pub fn set(&mut self, to: Option<T>, now: Instant) -> bool {
        if to == self.current {
            return false;
        }
        self.previous = self.current;
        self.current = to;
        self.started = now;
        true
    }

    /// What the fade is heading for.
    pub fn current(&self) -> Option<T> {
        self.current
    }

    /// What it is coming from.
    pub fn previous(&self) -> Option<T> {
        self.previous
    }

    /// How far along the fade is at `now`, 0..1 and already eased.
    pub fn progress(&self, now: Instant) -> f32 {
        self.tween
            .eased(now.saturating_duration_since(self.started))
    }

    /// The leaving and arriving sides' opacities at `now`. A missing side is
    /// 0 rather than a value at 0.
    pub fn opacities(&self, now: Instant) -> (f32, f32) {
        let t = self.progress(now);
        (
            if self.previous.is_some() {
                1.0 - t
            } else {
                0.0
            },
            if self.current.is_some() { t } else { 0.0 },
        )
    }

    /// Whether the fade still has frames to draw.
    pub fn is_running(&self, now: Instant) -> bool {
        self.current != self.previous && self.progress(now) < 1.0
    }
}

/// Which button the cursor is on, and the fade between it and the last one.
///
/// **Deliberately outside [`Geom`].** #18's finding is that every frame derives
/// from two whole-pill Geoms, a start time and an easing; per-button hover is
/// per-button state that one Geom cannot carry. Contorting `Geom` into holding
/// it would break the very model that makes the morph one lerp — so this is a
/// second, smaller tween beside it rather than a hole in the first.
pub type Hover = Crossfade<usize>;

impl Hover {
    /// No button lit.
    pub fn unlit(now: Instant) -> Self {
        Self::new(HOVER_FADE, now)
    }

    /// This frame's per-button state: the arriving button coming up, the
    /// leaving one going down, everything else dark.
    pub fn slots(&self, now: Instant, enabled: &[bool; BUTTON_COUNT]) -> Slots {
        let (leaving, arriving) = self.opacities(now);
        std::array::from_fn(|i| Slot {
            hover: if self.current == Some(i) {
                arriving
            } else if self.previous == Some(i) {
                leaving
            } else {
                0.0
            },
            enabled: enabled[i],
        })
    }
}

/// The transition from `from` to `to`.
///
/// Read as a table, not as a cascade of special cases: what varies is which
/// *kind* of change is happening, and the pill makes only a handful of kinds.
pub fn transition(from: PillMode, to: PillMode) -> Tween {
    use PillMode::*;
    match (from, to) {
        // The bar handing itself over to a session the user started from it.
        // Ahead of the `Hidden` rows below because there is no way to reach it
        // from nothing: the button that starts it only exists on the bar.
        //
        // One row for both body styles, deliberately. Under islands it is
        // three islands becoming one body; under unified it is one body
        // widening by eight pixels while its slots become discs. Same tween,
        // same crossfade, no second handover treatment.
        (
            Expanded { .. },
            Recording {
                origin: Origin::Click,
            },
        ) => MORPH,
        // ...and back, when that session is cancelled. Not to `Expanded`:
        // there is no reverse edge, so this is the only way out of a
        // click-started session that did not finish.
        (
            Recording {
                origin: Origin::Click,
            },
            Idle,
        ) => CANCELLED,
        // Arriving from nothing. A chord press is exempt: with residency off
        // that is the pill's entire existence beginning, and it appears at once
        // — the same instant appearance the session pill has always had.
        (Hidden, Recording { .. }) => Tween::SNAP,
        (Hidden, _) => REVEAL,
        // Leaving for nothing. The flash's exit is this, rather than a fade
        // baked into `Done` — one shape, one motion, one place it lives.
        (_, Hidden) => CONCEAL,
        (_, Recording { .. }) => TO_RECORDING,
        (Recording { .. }, Processing { .. }) => HANDOFF,
        // The outcome is news. Delaying it behind a tween would be showing the
        // user a state the app is no longer in.
        (Processing { .. }, Done { .. }) => Tween::SNAP,
        // Hover before the general return-to-idle: collapsing the button bar
        // is the same gesture as opening it, not the flash's slower resolve.
        (Idle, Expanded { .. }) => HOVER_IN,
        (Expanded { .. }, Idle) => HOVER_OUT,
        (_, Idle) => TO_IDLE,
        // Everything else is a mode the pill was not in a moment ago arriving
        // without a settled treatment — a worker resolving before Recording's
        // own tween finished, say. Snap rather than invent a motion.
        _ => Tween::SNAP,
    }
}

/// How fast the "working" border breathes, in Hz. Slow enough to read as
/// breathing rather than blinking.
pub(super) const BREATH_HZ: f32 = 0.8;

/// The Processing breath, applied to an already-tweened Geom.
///
/// Not a transition — it is a sustained oscillation with no end state, so it
/// cannot be a lerp between two Geoms and does not live in the table. It rides
/// on top of whatever the morph produced, which is what lets the breath be
/// running *while* the handoff is still crossfading the border in.
///
/// It never takes the border below [`HAIRLINE_A`]: the breath is what a mode
/// says, the hairline is how the pill is found at all, and an edge that has
/// breathed down must not take the pill's silhouette with it.
pub fn breathe(geom: Geom, elapsed: Duration) -> Geom {
    let phase = elapsed.as_secs_f32() * std::f32::consts::TAU * BREATH_HZ;
    let pulse = 0.5 - 0.5 * phase.cos();
    Geom {
        border_a: (geom.border_a * (0.5 + 0.5 * pulse)).max(HAIRLINE_A),
        ..geom
    }
}

/// A transition in flight: where it started, where it is going, and when it
/// began. The adapter holds one of these and asks it for each frame's geometry.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    from: Geom,
    to: Geom,
    tween: Tween,
    started: Instant,
}

impl Motion {
    /// Start a transition from wherever the pill currently *looks*, not from
    /// the mode it was resting at. Interrupting a reveal halfway and going
    /// somewhere else has to continue from the half-revealed shape, or the
    /// pill jumps on the frame the second transition begins.
    pub fn start(from: Geom, to: PillMode, tween: Tween, now: Instant) -> Self {
        // A conceal fades what is on screen; it does not also reshape it.
        //
        // `Geom::of(Hidden)` is the *nub* at alpha 0, because that is what a
        // reveal has to grow from — but read as a conceal's target it says
        // something quite different: a session-only pill leaving would shrink
        // 62x28 down to nub size on its way out, a morph into a shape that
        // user has never seen and residency is switched off precisely to avoid.
        // For a resident pill the two readings coincide, since what is leaving
        // is already the nub.
        let to = match to {
            PillMode::Hidden => from.blanked(),
            visible => Geom::of(visible),
        };
        Self {
            from,
            to,
            tween,
            started: now,
        }
    }

    /// A pill resting at `mode`, with nothing running.
    pub fn settled(mode: PillMode, now: Instant) -> Self {
        Self {
            from: Geom::of(mode),
            to: Geom::of(mode),
            tween: Tween::SNAP,
            started: now,
        }
    }

    /// How far through the transition `now` is, 0..1. A snap is 1 immediately.
    fn progress(&self, now: Instant) -> f32 {
        self.tween
            .progress(now.saturating_duration_since(self.started))
    }

    /// This frame's geometry.
    pub fn at(&self, now: Instant) -> Geom {
        self.from
            .lerp(self.to, self.tween.ease.apply(self.progress(now)))
    }

    /// Whether the transition still has frames left to draw. Once this is
    /// false the pill is a still image, and the adapter stops pushing pixels.
    pub fn is_running(&self, now: Instant) -> bool {
        self.progress(now) < 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REC: PillMode = PillMode::Recording {
        origin: Origin::Hotkey,
    };

    const CLICK_REC: PillMode = PillMode::Recording {
        origin: Origin::Click,
    };

    use crate::pill::bodies::{ISLANDS, UNIFIED};

    fn t(ms: u64) -> Instant {
        static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *BASE.get_or_init(Instant::now) + Duration::from_millis(ms)
    }

    fn proc() -> PillMode {
        PillMode::Processing { since: t(0) }
    }

    fn done(ok: bool) -> PillMode {
        PillMode::Done { ok, since: t(0) }
    }

    /// Whether a geometry puts anything at all on screen — *anything*,
    /// including the bar row, which is drawn at its own opacity and so can
    /// outlive the body it sits in.
    fn is_blank(g: &Geom) -> bool {
        g.fill_a < 0.5 && g.border_a < 0.5 && g.bars <= 0.0 && g.buttons <= 0.0 && g.check <= 0.0
    }

    /// The nub's numbers, as settled. Pinned here rather than only on screen,
    /// so a change to one shows up as a failing number.
    #[test]
    fn the_nub_is_the_settled_shape() {
        let g = Geom::of(PillMode::Idle);
        assert_eq!((g.w, g.h), (36.0, 10.0));
        assert_eq!(g.radius, 5.0);
        assert_eq!((g.fill, g.fill_a), (Rgb(13, 13, 13), 140.0));
        assert_eq!((g.border, g.border_a), (Rgb(220, 224, 232), 120.0));
        // No bars. The nub says one thing — Draft is on — and a bar row would
        // make it look like it was listening.
        assert_eq!(g.bars, 0.0);
        assert_eq!(g.buttons, 0.0);
    }

    /// The single fact the whole reveal rests on: `Hidden` is not "no pill", it
    /// is the nub with the lights off. Revealing is therefore one motion.
    #[test]
    fn hidden_is_the_nub_at_zero_alpha() {
        let hidden = Geom::of(PillMode::Hidden);
        let idle = Geom::of(PillMode::Idle);
        assert_eq!(
            (hidden.w, hidden.h, hidden.radius),
            (idle.w, idle.h, idle.radius)
        );
        assert_eq!(hidden.fill_a, 0.0);
        assert_eq!(hidden.border_a, 0.0);
        assert!(is_blank(&hidden));
        assert!(!is_blank(&idle));
    }

    /// Every mode has to fit the *pill's band*, because the window is never
    /// resized to run an animation and the band is all of it the pill gets —
    /// the rest belongs to the label.
    #[test]
    fn no_mode_exceeds_the_pill_band() {
        for mode in [
            PillMode::Hidden,
            PillMode::Idle,
            ISLANDS,
            UNIFIED,
            REC,
            CLICK_REC,
            proc(),
            done(true),
        ] {
            let g = Geom::of(mode);
            assert!(
                g.w <= ENVELOPE_W as f32,
                "{mode:?} is wider than the window"
            );
            assert!(g.h <= PILL_BAND_H, "{mode:?} is taller than its band");
        }
    }

    /// The bar is the largest thing the pill draws, so its band has to hold it
    /// — with room over for the inert end padding and the outermost island's
    /// anti-aliased edge.
    #[test]
    fn the_pill_band_holds_the_whole_button_bar() {
        for style in [BodyStyle::Islands, BodyStyle::Unified] {
            assert!(style.bar_width() < ENVELOPE_W as f32, "{style:?}");
        }
        const { assert!(BAR_H < PILL_BAND_H) };
        // And the session pill, which stopped being the envelope when the bar
        // grew past it.
        assert!(SESSION_W < ENVELOPE_W as f32 && SESSION_H < PILL_BAND_H);
    }

    /// The pill's band is at the *bottom* of the surface, and the label's above
    /// it, with room for the chip between the bar's top edge and the surface's.
    #[test]
    fn the_label_band_holds_the_chip_clear_of_the_bar() {
        let (h, scale) = (ENVELOPE_H as f32, 1.0);
        let pill = pill_centre_y(h, scale);
        // The tallest thing the pill is ever drawn as, which is the one that
        // pushes the chip closest to the top of the surface.
        let label = label_centre_y(h, scale, BAR_H);
        assert!(label < pill, "the label is not above the pill");
        let bar_top = pill - BAR_H / 2.0;
        assert!(label + LABEL_H / 2.0 < bar_top, "the chip touches the bar");
        assert!(
            label - LABEL_H / 2.0 > 0.0,
            "the chip is clipped at the top"
        );
        // And over the nub it comes down to the same gap, rather than holding
        // the bar's place with bare desktop under it.
        let over_nub = label_centre_y(h, scale, NUB_H);
        assert!(over_nub > label, "the chip did not follow the pill down");
        assert_eq!(
            (pill - NUB_H / 2.0) - (over_nub + LABEL_H / 2.0),
            bar_top - (label + LABEL_H / 2.0),
            "the gap changed with the pill's size"
        );
    }

    /// The whole point of growing the envelope upwards rather than about its
    /// centre: **the pill is exactly where it was**.
    ///
    /// One number, and it must not drift — the pill's centre sits 38 logical
    /// pixels above the work area's bottom edge, which is where it sat when the
    /// surface was 124x36 and the gap under it was this same 20. Written as
    /// that literal rather than derived from `pill_centre_y`, which would be
    /// its own definition rearranged and true of any envelope at all.
    #[test]
    fn the_pill_sits_exactly_where_it_did_before_the_label() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let h = ENVELOPE_H as f32 * scale;
            // The window's bottom edge is `PILL_BOTTOM_MARGIN` above the work
            // area's, so this is the pill's centre measured off the screen.
            let above_work_area =
                (h - pill_centre_y(h, scale)) / scale + crate::pill::PILL_BOTTOM_MARGIN as f32;
            assert!(
                (above_work_area - 38.0).abs() < 1e-3,
                "at {scale}x the pill moved to {above_work_area} above the work area"
            );
        }
    }

    /// The nub grows into the button under the cursor, not into a body that is
    /// about to be three shapes: `Expanded`'s Geom is the centre island's.
    #[test]
    fn the_expanded_geom_is_the_centre_island() {
        let g = Geom::of(ISLANDS);
        let dictate = &BUTTONS[BUTTONS.len() / 2];
        assert_eq!((g.w, g.h, g.radius), (48.0, 32.0, 16.0));
        assert_eq!((g.w, g.h), (dictate.w, dictate.height()));
        assert_eq!(g.buttons, 1.0);
        // And it carries the session pill's surface, not the nub's marker
        // alphas — it is a thing to click, not a thing to notice.
        assert!(g.fill_a > Geom::of(PillMode::Idle).fill_a);
    }

    /// Under unified there is nothing beside the body, so the Geom is the whole
    /// bar: 104x32, at the click-started pill's radius rather than a full round.
    ///
    /// That radius is the point. A stadium marks Dictate, and one body cannot
    /// mark one of three slots by shape — so the shared rule applies, and the
    /// handover lands on a body it is already nearly the shape of.
    #[test]
    fn the_unified_geom_is_the_whole_bar_as_one_body() {
        let g = Geom::of(UNIFIED);
        assert_eq!((g.w, g.h), (104.0, 32.0));
        assert_eq!(g.radius, shape_radius(CLICK_W, CLICK_H));
        assert_eq!(g.buttons, 1.0);
        // The surface is the bar's, unchanged — the style is the body, not a
        // second material.
        let islands = Geom::of(ISLANDS);
        assert_eq!(
            (g.fill, g.fill_a, g.border, g.border_a, g.bars, g.check),
            (
                islands.fill,
                islands.fill_a,
                islands.border,
                islands.border_a,
                islands.bars,
                islands.check
            )
        );
    }

    /// **Unified marks nothing.** The islands bar makes Dictate primary by
    /// shape — a 48 stadium among two 32 circles — and the unified body has no
    /// way to say that and does not try: a flat row of three equals.
    ///
    /// Stated here as the *absence* of the mark, because that is what has to
    /// keep being true. There is no brighter glyph and no wider slab because
    /// there is no per-button dial in the Geom to set one with, and no resting
    /// disc because the only disc the pill draws is the click-started session's
    /// confirm — which lives on `check`, and `check` is 0 here.
    #[test]
    fn the_unified_body_marks_no_button_as_primary() {
        let unified = BodyStyle::Unified;
        let widths: Vec<f32> = (0..BUTTON_COUNT).map(|i| unified.button_w(i)).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{widths:?}");
        assert_eq!(Geom::of(UNIFIED).check, 0.0, "a disc at rest");
        // ...where the islands bar's centre is exactly the wider slab.
        let islands = BodyStyle::Islands;
        assert!(islands.button_w(CENTRE) > islands.button_w(0));
    }

    /// The handover under unified: **the same MORPH**, between two uniform-slot
    /// bodies eight pixels apart. No second treatment and no second tween — the
    /// only thing the style changed is where the body started.
    #[test]
    fn the_unified_handover_is_the_same_morph_between_two_near_equal_bodies() {
        assert_eq!(transition(UNIFIED, CLICK_REC), MORPH);
        assert_eq!(transition(ISLANDS, CLICK_REC), MORPH);
        // And the edge between the two bodies is a snap, which is what a
        // settings save should be: they are two states, not a gesture.
        assert_eq!(transition(ISLANDS, UNIFIED), Tween::SNAP);
        assert_eq!(transition(UNIFIED, ISLANDS), Tween::SNAP);
        let (from, to) = (Geom::of(UNIFIED), Geom::of(CLICK_REC));
        assert_eq!((from.w, from.h), (104.0, 32.0));
        assert_eq!((to.w, to.h), (112.0, 32.0));
        // The body barely moves: it is the glyphs becoming discs that the eye
        // follows, which is the whole reason this is worth having.
        assert!(to.w - from.w == 8.0 && to.h == from.h);
        assert_eq!(from.radius, to.radius, "the corner does not move either");
        // And it is still one crossfade, exactly as it is under islands.
        let m = Motion::start(from, CLICK_REC, MORPH, t(0));
        assert_eq!((m.at(t(0)).buttons, m.at(t(0)).check), (1.0, 0.0));
        assert_eq!((m.at(t(170)).buttons, m.at(t(170)).check), (0.0, 1.0));
    }

    /// The click-started pill's numbers, and the one thing that makes it *not*
    /// the bar: it is a single body, so nothing about the three islands is on.
    #[test]
    fn the_click_started_geom_is_one_body_carrying_a_check() {
        let g = Geom::of(CLICK_REC);
        assert_eq!((g.w, g.h), (112.0, 32.0));
        assert_eq!(g.check, 1.0);
        assert_eq!(g.buttons, 0.0, "it is one body, not three islands");
        // Otherwise it is the recording pill: bare hairline, no accent, live
        // bars. Origin decides presentation, and presentation is size.
        let session = Geom::of(REC);
        assert_eq!(
            (g.fill, g.fill_a, g.border, g.border_a, g.bars),
            (
                session.fill,
                session.fill_a,
                session.border,
                session.border_a,
                session.bars
            )
        );
    }

    /// The morph, as one crossfade: the bar's glyphs on their way out over
    /// exactly the time the check comes in, with the body growing under both.
    /// Two fields rather than one, because they move in opposite directions.
    #[test]
    fn the_bar_hands_over_to_the_check_in_one_lerp() {
        let m = Motion::start(Geom::of(ISLANDS), CLICK_REC, MORPH, t(0));
        assert_eq!((m.at(t(0)).buttons, m.at(t(0)).check), (1.0, 0.0));
        assert_eq!((m.at(t(170)).buttons, m.at(t(170)).check), (0.0, 1.0));
        assert!(!m.is_running(t(170)));
        let mut prev = m.at(t(0));
        for ms in 1..=170 {
            let g = m.at(t(ms));
            // One going out, the other coming in, monotonically — and the body
            // growing under them the whole way.
            assert!(g.buttons <= prev.buttons, "the bar came back at {ms}ms");
            assert!(g.check >= prev.check, "the check receded at {ms}ms");
            assert!(g.w >= prev.w, "the body shrank at {ms}ms");
            prev = g;
        }
    }

    /// The handoff takes the check with it: by the time the worker is running,
    /// Processing looks the same whichever way the session was started.
    #[test]
    fn the_handoff_leaves_the_check_behind() {
        let m = Motion::start(Geom::of(CLICK_REC), proc(), HANDOFF, t(0));
        assert_eq!(m.at(t(0)).check, 1.0);
        assert_eq!(m.at(t(320)), Geom::of(proc()));
        assert_eq!(Geom::of(proc()).check, 0.0);
        // And Done, which follows it, is a still image of the same shape.
        assert_eq!(Geom::of(done(true)).check, 0.0);
    }

    /// The click-started pill has exactly two exits, and the third the table
    /// could have had is the one that must not exist.
    ///
    /// `Idle` on a cancel and `Processing` on a confirm. Not `Expanded`: there
    /// is no reverse edge, so a cancelled session cannot hand itself back to
    /// the bar it came from. Nothing in the table says so — what says so is
    /// that the hover poll sizes its reach off the *bar*, so a cursor on a
    /// button 39px out has not been keeping one open (see `PillHost::poll_hover`).
    /// This pins the consequence: reaching `Expanded` from here would be a
    /// snap, which is what an unintended edge looks like.
    #[test]
    fn a_click_started_session_has_no_way_back_to_the_bar() {
        assert_eq!(transition(CLICK_REC, ISLANDS), Tween::SNAP);
        // The one exit that is neither: residency switched off, or a
        // fullscreen app taking the screen, mid-session. There is no nub to
        // return to, so it leaves the way every mode leaves — a conceal, in
        // place, at the size it was.
        assert_eq!(transition(CLICK_REC, PillMode::Hidden), CONCEAL);
    }

    /// A cancelled session goes straight back to the nub — 112x32 down to
    /// 36x10 with everything drawn inside it going out on the way, and no stop
    /// at the bar it came from.
    #[test]
    fn a_cancelled_session_collapses_to_the_nub() {
        let m = Motion::start(Geom::of(CLICK_REC), PillMode::Idle, CANCELLED, t(0));
        for ms in 0..=110 {
            let g = m.at(t(ms));
            assert!(g.buttons <= 0.0, "the bar reappeared at {ms}ms");
        }
        let end = m.at(t(110));
        assert_eq!(end, Geom::of(PillMode::Idle));
        assert_eq!((end.check, end.bars), (0.0, 0.0));
    }

    /// The flankers' offset is a pure function of the growth progress, and
    /// `buttons` is that progress — which is what keeps the fold-out inside the
    /// derived-frame model instead of being a second animation beside it.
    #[test]
    fn the_fold_out_rides_the_same_lerp_as_the_growth() {
        let m = Motion::start(Geom::of(PillMode::Idle), ISLANDS, HOVER_IN, t(0));
        assert_eq!(m.at(t(0)).buttons, 0.0);
        assert_eq!(m.at(t(110)).buttons, 1.0);
        // Monotone all the way, so nothing slides back on the way out.
        let mut prev = 0.0;
        for ms in 0..=110 {
            let b = m.at(t(ms)).buttons;
            assert!(b >= prev, "buttons went backwards at {ms}ms");
            prev = b;
        }
    }

    /// The hover fade's length, in the milliseconds [`t`] takes.
    fn fade() -> u64 {
        HOVER_FADE.dur.as_millis() as u64
    }

    /// Sliding from one button to the next is one crossfade: the arriving
    /// button comes up over exactly the time the leaving one goes down.
    #[test]
    fn the_hover_indicator_crossfades_between_buttons() {
        let all_live = &[true; BUTTON_COUNT];
        let f = fade();
        let mut h = Hover::unlit(t(0));
        assert!(h.slots(t(0), all_live).iter().all(|s| s.hover == 0.0));

        h.set(Some(1), t(0));
        assert!(h.is_running(t(0)));
        assert_eq!(h.slots(t(0), all_live)[1].hover, 0.0);
        assert_eq!(h.slots(t(f), all_live)[1].hover, 1.0);
        assert!(!h.is_running(t(f)));

        // On to the next button: the two move together.
        h.set(Some(2), t(f));
        let mid = h.slots(t(f + f / 2), all_live);
        assert!((mid[1].hover + mid[2].hover - 1.0).abs() < 1e-5, "{mid:?}");
        assert!(mid[1].hover > 0.0 && mid[2].hover > 0.0);
        let done = h.slots(t(2 * f), all_live);
        assert_eq!((done[1].hover, done[2].hover), (0.0, 1.0));

        // And off the bar entirely: everything goes dark.
        h.set(None, t(2 * f));
        assert!(h.slots(t(3 * f), all_live).iter().all(|s| s.hover == 0.0));
    }

    /// A cursor wandering inside one slab is not a change. Restarting the fade
    /// on every `CursorMoved` would leave the indicator permanently mid-fade.
    #[test]
    fn re_hovering_the_same_button_does_not_restart_the_fade() {
        let f = fade();
        let mut h = Hover::unlit(t(0));
        h.set(Some(0), t(0));
        h.set(Some(0), t(f / 2));
        assert_eq!(h.slots(t(f), &[true; BUTTON_COUNT])[0].hover, 1.0);
        assert!(!h.is_running(t(f)));
    }

    /// Which tween each change of mode takes, as the ticket states it. A table
    /// test rather than a dozen assertions, because the point is the whole
    /// table.
    #[test]
    fn the_transition_table_is_the_settled_one() {
        let cases = [
            (PillMode::Hidden, PillMode::Idle, REVEAL),
            (PillMode::Idle, PillMode::Hidden, CONCEAL),
            (done(true), PillMode::Hidden, CONCEAL),
            (PillMode::Idle, REC, TO_RECORDING),
            (ISLANDS, REC, TO_RECORDING),
            (REC, proc(), HANDOFF),
            (proc(), done(true), Tween::SNAP),
            (done(true), PillMode::Idle, TO_IDLE),
            (PillMode::Idle, ISLANDS, HOVER_IN),
            (ISLANDS, PillMode::Idle, HOVER_OUT),
            // The click-started session's two edges, and no third: it is
            // reached from the bar and left for the nub or the handoff.
            (ISLANDS, CLICK_REC, MORPH),
            (UNIFIED, CLICK_REC, MORPH),
            (PillMode::Idle, UNIFIED, HOVER_IN),
            (UNIFIED, PillMode::Idle, HOVER_OUT),
            (CLICK_REC, PillMode::Idle, CANCELLED),
            (CLICK_REC, proc(), HANDOFF),
        ];
        for (from, to, expected) in cases {
            assert_eq!(transition(from, to), expected, "{from:?} -> {to:?}");
        }
    }

    /// With residency off, a chord press is the pill's whole existence
    /// beginning — it appears at once, exactly as the session pill always has.
    #[test]
    fn a_chord_press_from_nothing_does_not_animate_in() {
        assert_eq!(transition(PillMode::Hidden, REC), Tween::SNAP);
    }

    /// The one motion rule with no exceptions: nothing ever goes past where it
    /// is heading. An overshoot on a 36x10 nub reads as a wobble.
    #[test]
    fn no_easing_overshoots() {
        for ease in [Ease::Linear, Ease::OutCubic] {
            for step in 0..=100 {
                let e = ease.apply(step as f32 / 100.0);
                assert!((0.0..=1.0).contains(&e), "{ease:?} at {step}%: {e}");
            }
            // And it is monotone: no easing doubles back either.
            let mut prev = 0.0;
            for step in 0..=100 {
                let e = ease.apply(step as f32 / 100.0);
                assert!(e >= prev, "{ease:?} went backwards at {step}%");
                prev = e;
            }
            assert_eq!(ease.apply(0.0), 0.0);
            assert_eq!(ease.apply(1.0), 1.0);
            // Past the end, and before the start, both clamp.
            assert_eq!(ease.apply(2.0), 1.0);
            assert_eq!(ease.apply(-1.0), 0.0);
        }
    }

    /// Out-cubic, not linear: most of the distance is covered early, so a
    /// 140 ms reveal reads as arriving rather than as sliding.
    #[test]
    fn out_cubic_front_loads_the_motion() {
        assert!(Ease::OutCubic.apply(0.5) > 0.8);
        assert!(Ease::OutCubic.apply(0.25) > Ease::Linear.apply(0.25));
    }

    /// A geometry that never overshoots also never leaves the two Geoms it is
    /// between — the pill cannot be narrower than the nub or wider than the
    /// mode it is growing into at any point in a transition.
    #[test]
    fn a_transition_stays_between_its_endpoints() {
        let m = Motion::start(Geom::of(PillMode::Idle), REC, REVEAL, t(0));
        let (from, to) = (Geom::of(PillMode::Idle), Geom::of(REC));
        for ms in 0..=200 {
            let g = m.at(t(ms));
            assert!(g.w >= from.w && g.w <= to.w, "at {ms}ms: w {}", g.w);
            assert!(g.h >= from.h && g.h <= to.h, "at {ms}ms: h {}", g.h);
            assert!(g.bars >= 0.0 && g.bars <= 1.0, "at {ms}ms: bars {}", g.bars);
        }
    }

    #[test]
    fn a_motion_runs_for_its_duration_and_then_holds() {
        let m = Motion::start(Geom::of(PillMode::Hidden), PillMode::Idle, REVEAL, t(0));
        assert_eq!(m.at(t(0)), Geom::of(PillMode::Hidden));
        assert!(m.is_running(t(0)));
        assert!(m.is_running(t(139)));
        assert!(!m.is_running(t(140)));
        assert_eq!(m.at(t(140)), Geom::of(PillMode::Idle));
        // And it stays there rather than continuing past the target.
        assert_eq!(m.at(t(5000)), Geom::of(PillMode::Idle));
    }

    /// A snap has no frames to draw at all — not even the first one.
    #[test]
    fn a_snap_is_already_over_when_it_starts() {
        let m = Motion::start(Geom::of(proc()), done(true), Tween::SNAP, t(0));
        assert!(!m.is_running(t(0)));
        assert_eq!(m.at(t(0)), Geom::of(done(true)));
    }

    /// A pill that is not transitioning is a still image, so the adapter can
    /// stop pushing pixels entirely — the whole idle-cost argument.
    #[test]
    fn a_settled_pill_has_nothing_left_to_draw() {
        let m = Motion::settled(PillMode::Idle, t(0));
        assert!(!m.is_running(t(0)));
        assert_eq!(m.at(t(10_000)), Geom::of(PillMode::Idle));
    }

    /// Interrupting a transition continues from what is on screen, not from
    /// the mode it set out from — otherwise the pill jumps on the frame the
    /// second transition begins.
    #[test]
    fn an_interrupted_transition_continues_from_where_it_looks() {
        let reveal = Motion::start(Geom::of(PillMode::Hidden), PillMode::Idle, REVEAL, t(0));
        let mid = reveal.at(t(70));
        assert!(mid.fill_a > 0.0 && mid.fill_a < NUB_FILL_A, "{mid:?}");
        let interrupted = Motion::start(mid, REC, TO_RECORDING, t(70));
        assert_eq!(interrupted.at(t(70)), mid);
        assert_eq!(interrupted.at(t(160)), Geom::of(REC));
    }

    /// The flash resolves *to* something rather than fading in place: with
    /// residency on that is the nub, and both endpoints are real geometry.
    #[test]
    fn the_flash_returns_to_the_nub_rather_than_to_nothing() {
        let m = Motion::start(Geom::of(done(true)), PillMode::Idle, TO_IDLE, t(0));
        let end = m.at(t(160));
        assert_eq!(end, Geom::of(PillMode::Idle));
        assert!(
            !is_blank(&end),
            "the pill is still on screen after a session"
        );
        // Halfway, it is genuinely between the two — a morph, not a cut.
        let mid = m.at(t(80));
        assert!(mid.w > Geom::of(PillMode::Idle).w && mid.w < Geom::of(done(true)).w);
    }

    /// And with residency off it resolves to nothing, over the conceal — the
    /// exit is the same one motion, aimed at a blank Geom.
    #[test]
    fn the_flash_conceals_to_blank_when_there_is_no_nub_to_return_to() {
        let m = Motion::start(Geom::of(done(false)), PillMode::Hidden, CONCEAL, t(0));
        assert!(!is_blank(&m.at(t(0))));
        assert!(is_blank(&m.at(t(120))));
    }

    /// A conceal fades in place. With residency off the pill leaving has never
    /// been a nub, and shrinking it into one on the way out would be a morph
    /// into a shape that user has never seen — the exit residency is switched
    /// off to keep unchanged.
    #[test]
    fn a_conceal_fades_without_reshaping_what_is_leaving() {
        let full = Geom::of(done(true));
        let m = Motion::start(full, PillMode::Hidden, CONCEAL, t(0));
        for ms in 0..=120 {
            let g = m.at(t(ms));
            assert_eq!((g.w, g.h), (full.w, full.h), "the pill resized at {ms}ms");
        }
    }

    /// The bar row fades *with* the pill, not after it. It is drawn at its own
    /// opacity, so a conceal that only took the body's alphas down left a row
    /// of white marks sitting on the desktop with nothing around them.
    #[test]
    fn a_conceal_takes_the_bar_row_with_it() {
        let m = Motion::start(Geom::of(done(false)), PillMode::Hidden, CONCEAL, t(0));
        // The row is on the way out the whole time, and gone at the end.
        let start = m.at(t(0)).bars;
        assert!(start > 0.0, "the flash draws a bar row to begin with");
        for ms in 0..=120 {
            let g = m.at(t(ms));
            assert!(
                g.bars <= start,
                "at {ms}ms the row was brighter than the flash's own: {}",
                g.bars
            );
            // It never outlives the body it sits in.
            assert!(
                g.bars <= 0.0 || g.fill_a > 0.0 || g.border_a > 0.0,
                "at {ms}ms the bars outlived the pill"
            );
        }
        assert_eq!(m.at(t(120)).bars, 0.0);
    }

    /// The same rule read the other way: a resident pill's conceal *is* the nub
    /// fading, because that is what was on screen. Both cases are one rule.
    #[test]
    fn concealing_a_resident_pill_is_still_the_nub() {
        let m = Motion::start(Geom::of(PillMode::Idle), PillMode::Hidden, CONCEAL, t(0));
        assert_eq!(m.at(t(120)), Geom::of(PillMode::Hidden));
    }

    /// Green and red have to be unmistakable at a glance — they are read
    /// peripherally, while the user is looking at where the text landed.
    #[test]
    fn the_two_flashes_stay_far_apart() {
        let ok = Geom::of(done(true)).border;
        let bad = Geom::of(done(false)).border;
        assert!(ok.1 > ok.0 + 40, "success reads green: {ok:?}");
        assert!(bad.0 > bad.1 + 40, "error reads red: {bad:?}");
    }

    /// The handoff is 320 ms of animation, not a swap with animation either
    /// side of it: at the mode change, Processing has to *be* Recording.
    #[test]
    fn the_handoff_starts_looking_exactly_like_recording() {
        let m = Motion::start(Geom::of(REC), proc(), HANDOFF, t(0));
        assert_eq!(m.at(t(0)), Geom::of(REC));
        assert_eq!(m.at(t(320)), Geom::of(proc()));
    }

    /// The breath is what a mode says; the hairline is how the pill is found.
    /// At the dimmest point of the breath the edge is still the hairline —
    /// including mid-handoff, where the tweened border is at its faintest.
    #[test]
    fn the_breath_never_dims_the_pill_below_its_hairline() {
        let handoff = Motion::start(Geom::of(REC), proc(), HANDOFF, t(0));
        for ms in 0..=1200 {
            let base = if ms <= 320 {
                handoff.at(t(ms))
            } else {
                Geom::of(proc())
            };
            let g = breathe(base, Duration::from_millis(ms));
            assert!(
                g.border_a >= HAIRLINE_A,
                "at {ms}ms the edge breathed down to {}",
                g.border_a
            );
        }
    }

    /// And it actually breathes: a full cycle reaches both ends rather than
    /// hovering near one of them.
    #[test]
    fn the_breath_swings_over_its_cycle() {
        let settled = Geom::of(proc());
        let alphas: Vec<f32> = (0..=1250)
            .map(|ms| breathe(settled, Duration::from_millis(ms)).border_a)
            .collect();
        let lo = alphas.iter().cloned().fold(f32::INFINITY, f32::min);
        let hi = alphas.iter().cloned().fold(0.0_f32, f32::max);
        assert_eq!(lo, HAIRLINE_A);
        assert!(hi > 200.0, "the breath never reaches full: {hi}");
    }

    /// The breath is the one thing the Geom table does not own, so it must not
    /// touch anything else — a modulation of the edge, not of the shape.
    #[test]
    fn the_breath_changes_nothing_but_the_edge() {
        let g = Geom::of(proc());
        let b = breathe(g, Duration::from_millis(400));
        assert_eq!(
            Geom {
                border_a: g.border_a,
                ..b
            },
            g
        );
    }
    // Flat is a state — "stopped listening". A frozen height is an accident of
    // when the key happened to be released, so the handoff has to actually
    // reach zero, and reach it from a full-strength waveform.
    #[test]
    fn the_handoff_drains_the_waveform_to_flat() {
        assert_eq!(handoff_damping(Duration::ZERO), 1.0);
        assert_eq!(handoff_damping(HANDOFF.dur), 0.0);
        assert_eq!(handoff_damping(HANDOFF.dur * 3), 0.0);
    }

    // Linear, not eased: an ease-out lingers near full and then drops, which
    // reads as the bars being dragged down rather than losing energy.
    #[test]
    fn the_handoff_drains_at_a_steady_rate() {
        for step in 0..=4 {
            let t = step as f32 / 4.0;
            let d = handoff_damping(HANDOFF.dur.mul_f32(t));
            assert!((d - (1.0 - t)).abs() < 1e-5, "at {t}: {d}");
        }
    }
}
