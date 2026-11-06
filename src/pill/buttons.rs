// The pill's buttons: what each one is, and where it sits.
//
// Two lists — the button bar the pill expands into on hover, and the check a
// click-started session carries — and everything about laying them out under
// either body: the islands, the unified body's slots, the check's discs, their
// centres, and the hit slabs the Pill core asks about a click.
//
// One module for both halves, because they change together: a fourth button is
// an entry in [`BUTTONS`] *and* a re-derivation of every width and slab off it,
// and splitting the list from its layout put each type in one file and its
// behaviour in another. The Pill core says *which* buttons are up and whether
// each is live; this says what they are and where.
//
// Pure, and the bottom of the pill's stack: it depends on nothing else in it.

/// What clicking a button does. The adapter performs it; the core only ever
/// says which one, so the whole of "what is under the cursor and is it live"
/// stays assertable without a mouse.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// Put the last transcript back on the clipboard — the recovery path for a
    /// paste that landed in the wrong window, not "get the text".
    Copy,
    /// Start a click-started session, routed through the same `Session`
    /// lifecycle a chord takes — same capture, same transcription, same paste.
    Dictate,
    /// Launch the settings subprocess, exactly as the tray item does.
    Settings,
    /// Throw the click-started session's audio away: no transcription, no
    /// paste, no history entry and no flash. A flash reports an outcome, and
    /// cancelling isn't one.
    Cancel,
    /// Finish the click-started session. Identical to releasing the hotkey.
    Confirm,
}

/// Which glyph a button wears. Lucide, resolved to a path by
/// [`crate::pill::icons`] — the list names the icon and knows nothing about
/// how it is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Icon {
    Copy,
    Mic,
    Sliders,
    X,
    Check,
}

/// One button of the bar: what it does, what it wears, what it is called, and
/// how wide it is.
///
/// Width is a field rather than a constant because the three are not the same
/// size — and **the glyph box is not the button**: [`GLYPH_BOX`] is 22 in all
/// three regardless of the island they sit in, which is what makes the centre
/// button read as a wider target rather than a bigger icon.
pub struct Button {
    pub action: Action,
    pub icon: Icon,
    /// What the label says while the cursor is on it (#46). Held here rather
    /// than in a table beside the list, for the same reason everything else
    /// about the bar is: a fourth button is one edit, in one place.
    pub name: &'static str,
    /// The island's width in logical pixels. Its height is derived — see
    /// [`Button::height`].
    pub w: f32,
}

/// The button set, in the order it is laid out. **This list is the button bar**:
/// the bar's width, the islands, the hit slabs, the glyph lookup and the click
/// action are all derived from it, so adding a fourth button is an edit here
/// and nowhere else.
///
/// The count must stay odd — see
/// [`the_button_count_stays_odd`](tests::the_button_count_stays_odd), which is
/// the one place that invariant is stated rather than baked into the layout.
pub const BUTTON_COUNT: usize = 3;

/// The centre button's index — the one the pill's body *is* while expanded, and
/// the one the flankers fold out from behind. Derived rather than written down:
/// the odd count is what makes it exist at all.
pub const CENTRE: usize = BUTTON_COUNT / 2;

pub const BUTTONS: [Button; BUTTON_COUNT] = [
    Button {
        action: Action::Copy,
        icon: Icon::Copy,
        // The tray's wording is "Copy last transcription"; this is the same
        // recovery path said shorter, because the label is one line over a
        // 36px nub rather than a menu item with a menu's width.
        name: "Copy last transcript",
        w: 32.0,
    },
    Button {
        action: Action::Dictate,
        icon: Icon::Mic,
        name: "Dictate",
        w: 48.0,
    },
    Button {
        action: Action::Settings,
        icon: Icon::Sliders,
        name: "Settings",
        w: 32.0,
    },
];

// --- The button bar's layout -------------------------------------------

/// The bar's height, and the cap every island's height is taken against.
pub const BAR_H: f32 = 32.0;

/// Bare desktop between islands. There is no enclosing body to gap *within*:
/// the expanded pill is three separate shapes with the desktop showing between
/// them.
pub const ISLAND_GAP: f32 = 3.0;

/// The 24-unit grid every glyph is drawn in, as a box in logical pixels. The
/// same in all three buttons — see [`Button`].
pub const GLYPH_BOX: f32 = 22.0;

impl Button {
    /// An island is as tall as it is wide, capped at the bar's height. One
    /// expression, and both shapes fall out of it: a 32 button is a circle, a
    /// 48 button is a stadium.
    pub fn height(&self) -> f32 {
        self.w.min(BAR_H)
    }

    /// Fully rounded at its own height, at every width.
    pub fn radius(&self) -> f32 {
        self.height() / 2.0
    }
}

/// Button `i`'s centre on the islands bar, as an offset from the pill's centre.
/// Negative is left.
///
/// The bar is centred on the pill, which — with an odd count — is what puts
/// Dictate exactly under the cursor that opened it.
pub fn island_centre(i: usize) -> f32 {
    let mut x = -BodyStyle::Islands.bar_width() / 2.0;
    for b in &BUTTONS[..i] {
        x += b.w + ISLAND_GAP;
    }
    x + BUTTONS[i].w / 2.0
}

// --- The expanded pill's body style --------------------------------------

/// How the expanded pill puts [`BUTTONS`] on screen: three islands over bare
/// desktop, or one body with three uniform slots.
///
/// **[`Islands`](Self::Islands) is the design; [`Unified`](Self::Unified) is
/// the reduced option.** A toggle is defensible here where a picker for the
/// button *set* was not: the set has invariants a user can break — the count
/// must be odd, the centre must be Dictate — and a body style has none. Both
/// states are complete and neither can be misconfigured.
///
/// The two are not peers. Unified expresses strictly less: one body means no
/// stadium, so it cannot mark Dictate as primary by shape — and it does not do
/// it by paint either, so a flat row of three equals is the whole of what it
/// says. It also grows worse: adding a button under Islands is adding an
/// island, where under Unified it re-derives one shared body's arithmetic.
/// Future design effort owes it nothing.
///
/// It is kept because it is nearly free. The click-started pill is one body
/// under *both* styles, so the unified drawing path survives regardless — the
/// toggle costs a config key and the branches below, not a renderer.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BodyStyle {
    /// Three separate shapes with the desktop showing between them.
    #[default]
    Islands,
    /// One body, divided into uniform slots.
    Unified,
}

/// A unified slot's width: the uniform region one button gets inside the one
/// body. Every button gets the same one, which *is* the style — there is no
/// wider slab for Dictate to be found by.
///
/// Not [`Slot`](crate::pill::geom::Slot), which is a button's hover state
/// riding beside the Geom. This is a length.
pub const UNIFIED_SLOT_W: f32 = 32.0;

/// Clear space between the outermost slot and the unified body's edge. The
/// bar's inert end padding, with a body drawn under it.
const UNIFIED_PAD: f32 = 4.0;

impl BodyStyle {
    /// The expanded pill's total width. Both arms are derived from [`BUTTONS`],
    /// so a fourth button widens either style without a second edit.
    pub fn bar_width(self) -> f32 {
        match self {
            BodyStyle::Islands => {
                BUTTONS.iter().map(|b| b.w).sum::<f32>() + ISLAND_GAP * (BUTTONS.len() - 1) as f32
            }
            BodyStyle::Unified => BUTTON_COUNT as f32 * UNIFIED_SLOT_W + 2.0 * UNIFIED_PAD,
        }
    }

    /// How wide button `i` is drawn. Its own island under Islands; the uniform
    /// [`UNIFIED_SLOT_W`] under Unified, whatever the island would have been.
    pub(super) fn button_w(self, i: usize) -> f32 {
        match self {
            BodyStyle::Islands => BUTTONS[i].w,
            BodyStyle::Unified => UNIFIED_SLOT_W,
        }
    }

    /// Button `i`'s centre inside a body `body_w` wide, `progress` through its
    /// fold-out — the one derivation both the renderer and the hit regions ask,
    /// so the two cannot drift.
    pub fn centre(self, body_w: f32, progress: f32, i: usize) -> f32 {
        match self {
            // The flankers slide out from *behind* Dictate, so their offset is
            // the growth progress times their settled one. The body they sit
            // beside is not theirs to measure from — it is one island of three.
            BodyStyle::Islands => island_centre(i) * progress.clamp(0.0, 1.0),
            // One body, so the slots are measured inward from whatever edge it
            // has this frame — the derivation [`check_centre`] makes, with the
            // same consequence: on a body too narrow to hold them they stack at
            // the centre and separate as it widens. Progress does not enter,
            // because the body's own width already carries it.
            BodyStyle::Unified => {
                // A bar with one button has no spacing to derive and would
                // divide by zero here. Stated as a compile-time assertion
                // rather than a runtime guard: [`BUTTON_COUNT`] is a constant,
                // so a branch for it would be a dead one — and the bar needs a
                // centre and two flanks under either body anyway.
                const { assert!(BUTTON_COUNT > 1) };
                let outer = (body_w / 2.0 - UNIFIED_PAD - UNIFIED_SLOT_W / 2.0).max(0.0);
                let step = 2.0 * outer / (BUTTON_COUNT - 1) as f32;
                -outer + step * i as f32
            }
        }
    }

    /// Button `i`'s centre on the settled bar.
    pub fn settled_centre(self, i: usize) -> f32 {
        self.centre(self.bar_width(), 1.0, i)
    }

    /// Button `i`'s hit region: **a slab, not a circle**. Full bar height, and
    /// end to end across the bar, so nothing between two buttons is a dead zone
    /// the hover flickers off in.
    ///
    /// Under Islands that means the island plus half the desktop either side.
    /// Under Unified the slots already abut, so each is exactly its own region.
    /// Either way the outer ends stop at the last button: past it is the end
    /// padding, which is inert — it holds the pill expanded with nothing lit.
    /// The one difference the style makes is what a click there does *not* do:
    /// bare desktop passes it through, a body swallows it.
    pub fn slab(self, i: usize) -> (f32, f32) {
        let c = self.settled_centre(i);
        let half = self.button_w(i) / 2.0;
        match self {
            BodyStyle::Islands => {
                let lo = if i == 0 { 0.0 } else { ISLAND_GAP / 2.0 };
                let hi = if i + 1 == BUTTON_COUNT {
                    0.0
                } else {
                    ISLAND_GAP / 2.0
                };
                (c - half - lo, c + half + hi)
            }
            BodyStyle::Unified => (c - half, c + half),
        }
    }

    /// Which button `(x, y)` — an offset from the pill's centre, in logical
    /// pixels — is over, disregarding whether it is live.
    ///
    /// The vertical half is what "full bar height" actually means, and it is
    /// checked rather than assumed: until #46 the window *was* the bar's height
    /// and there was nowhere else to be, but the envelope now holds a label
    /// above the pill, and a cursor up there is over the window without being
    /// over a button.
    pub(super) fn slab_at(self, x: f32, y: f32) -> Option<usize> {
        if y.abs() > BAR_H / 2.0 {
            return None;
        }
        (0..BUTTON_COUNT).find(|&i| {
            let (lo, hi) = self.slab(i);
            x >= lo && x < hi
        })
    }
}

// --- The click-started pill ---------------------------------------------
//
// A mouse-started session has no "release the key" gesture, so it carries the
// two buttons that gesture stood for. They are **not the button bar**: the bar
// is three islands over bare desktop, and this is one body with two discs
// inside it — the pill a session is running in, not a menu.
//
// Everything below is a number the ticket states, and the layout is asserted
// against the sum it was stated as:
//
//     7 + 20 + 12 + 34 bars + 12 + 20 + 7 = 112

/// The click-started pill's body: **always one**, never the bar's three
/// islands.
pub const CLICK_W: f32 = 112.0;
pub const CLICK_H: f32 = 32.0;

/// Clear space between the body's edge and the outer edge of a button.
const CHECK_PAD: f32 = 7.0;

/// Cancel and confirm are 20px circles — **smaller than any hover-bar button**,
/// because these sit *inside* a body rather than being one.
pub const CHECK_BUTTON: f32 = 20.0;

/// Clear space between a button and the bar row it flanks.
pub const CHECK_GAP: f32 = 12.0;

/// What one button claims of the body's half-width: itself, its padding, and
/// the clear space between it and the waveform.
///
/// The one number the renderer needs to place both the discs and the row, so
/// it is derived here rather than reconstructed there — the layout changes in
/// one file or it drifts between two.
pub const CHECK_CLAIM: f32 = CHECK_PAD + CHECK_BUTTON + CHECK_GAP;

/// The glyph box cancel and confirm draw in — the button itself, unlike the
/// bar's, whose [`GLYPH_BOX`] is smaller than every island it sits in.
///
/// These are 20px discs inside a 32px body rather than islands *being* the
/// body, so there is no island padding to hold a mark clear of: the disc's own
/// edge is what does that, and a box smaller than the disc would leave a 20px
/// circle with a 14px mark rattling around in it.
pub const CHECK_GLYPH_BOX: f32 = CHECK_BUTTON;

/// The two buttons, in the order they are laid out. Cancel on the left,
/// confirm on the right — the destructive one furthest from the confirm the
/// user is reaching for.
///
/// A second list rather than a mode on the first: these are a different size,
/// a different shape and a different job, and folding them into [`BUTTONS`]
/// would put "which of the two lists am I in" inside every derivation the bar
/// makes off it. Exactly two, and the type says so: [`check_centre`] and
/// [`check_slab`] lay out a left and a right, not a row.
pub const CHECK_BUTTONS: [Button; 2] = [
    Button {
        action: Action::Cancel,
        icon: Icon::X,
        name: "Cancel",
        w: CHECK_BUTTON,
    },
    Button {
        action: Action::Confirm,
        icon: Icon::Check,
        name: "Confirm",
        w: CHECK_BUTTON,
    },
];

/// Button `i`'s centre inside a body `body_w` wide, as an offset from the
/// pill's centre. Negative is left, which is cancel.
///
/// Takes the width rather than assuming [`CLICK_W`] because the renderer asks
/// it about a body mid-morph: measured inward from whatever edge the body has
/// this frame, the pair sit under the bar's centre island at the start of the
/// fold and at their settled places by the end. One derivation, two callers.
pub fn check_centre(body_w: f32, i: usize) -> f32 {
    let x = (body_w / 2.0 - CHECK_PAD - CHECK_BUTTON / 2.0).max(0.0);
    if i == 0 {
        -x
    } else {
        x
    }
}

/// Button `i`'s hit region, on the bar's own doctrine: full body height,
/// spanning the button plus half the gap on its *inner* side, so the desktop
/// between a button and the waveform belongs to the button rather than being a
/// dead zone. The outer ends stop at the button — past it is [`CHECK_PAD`],
/// which is inert.
///
/// Always at the settled width: a hit region is only ever asked about a pill
/// that has arrived, since the check is not clickable mid-morph.
pub(super) fn check_slab(i: usize) -> (f32, f32) {
    let c = check_centre(CLICK_W, i);
    let half = CHECK_BUTTON / 2.0;
    if i == 0 {
        (c - half, c + half + CHECK_GAP / 2.0)
    } else {
        (c - half - CHECK_GAP / 2.0, c + half)
    }
}

/// Which of the two `(x, y)` — an offset from the pill's centre, in logical
/// pixels — is over.
pub(super) fn check_slab_at(x: f32, y: f32) -> Option<usize> {
    if y.abs() > CLICK_H / 2.0 {
        return None;
    }
    (0..CHECK_BUTTONS.len()).find(|&i| {
        let (lo, hi) = check_slab(i);
        x >= lo && x < hi
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pill::geom::NUB_W;

    /// The one place the odd count is stated. Symmetric growth puts the middle
    /// button under the cursor that opened the bar — which needs a middle.
    #[test]
    fn the_button_count_stays_odd() {
        assert_eq!(BUTTONS.len() % 2, 1, "the bar needs a centre button");
        assert_eq!(BUTTONS[BUTTONS.len() / 2].action, Action::Dictate);
    }

    /// Every number about the expanded bar, derived from the list rather than
    /// written down twice.
    #[test]
    fn the_bar_derives_the_settled_islands_from_its_button_list() {
        assert_eq!(BodyStyle::Islands.bar_width(), 118.0);
        let islands: Vec<(f32, f32)> = (0..BUTTONS.len())
            .map(|i| {
                let c = island_centre(i);
                (c - BUTTONS[i].w / 2.0, c + BUTTONS[i].w / 2.0)
            })
            .collect();
        assert_eq!(islands, vec![(-59.0, -27.0), (-24.0, 24.0), (27.0, 59.0)]);
        // A circle and a stadium out of one expression, both fully rounded.
        let heights: Vec<f32> = BUTTONS.iter().map(|b| b.height()).collect();
        assert_eq!(heights, vec![32.0, 32.0, 32.0]);
        assert_eq!(BUTTONS[1].radius(), 16.0);
        // The glyph box is not the button: same box in a 32 and a 48 island.
        assert_eq!(GLYPH_BOX, 22.0);
    }

    /// Slabs, not circles: each spans its island plus half the desktop either
    /// side, and the ends stop at the island.
    #[test]
    fn the_slabs_cover_the_bar_end_to_end() {
        let islands = BodyStyle::Islands;
        assert_eq!(islands.slab(0), (-59.0, -25.5));
        assert_eq!(islands.slab(1), (-25.5, 25.5));
        assert_eq!(islands.slab(2), (25.5, 59.0));
        // No overlaps and no seams: every point between the ends belongs to
        // exactly one button.
        for i in 1..BUTTONS.len() {
            assert_eq!(islands.slab(i - 1).1, islands.slab(i).0);
        }
    }

    /// The unified body, as the ticket states it: **104x32, three uniform 32
    /// slots**, and a glyph box that is the bar's own 22.
    ///
    /// The sum is what has to keep adding up, so it is written as one:
    /// `4 + 32 + 32 + 32 + 4 = 104`.
    #[test]
    fn the_unified_body_is_three_uniform_slots_in_one_body() {
        let unified = BodyStyle::Unified;
        assert_eq!(
            UNIFIED_PAD + BUTTON_COUNT as f32 * UNIFIED_SLOT_W + UNIFIED_PAD,
            unified.bar_width()
        );
        assert_eq!(unified.bar_width(), 104.0);
        assert_eq!(UNIFIED_SLOT_W, 32.0);
        // The glyph box is the bar's, unchanged: the style is about the body,
        // not about the marks in it.
        assert_eq!(GLYPH_BOX, 22.0);
        // Three equals. Not one number written three times — the widths are
        // asked per button, and Dictate is asked with the rest.
        let widths: Vec<f32> = (0..BUTTON_COUNT).map(|i| unified.button_w(i)).collect();
        assert_eq!(widths, vec![32.0; BUTTON_COUNT]);
        assert_eq!(unified.button_w(CENTRE), unified.button_w(0));
        // ...where the islands bar marks its centre by being half again wider.
        assert!(BodyStyle::Islands.button_w(CENTRE) > BodyStyle::Islands.button_w(0));
        // Evenly spaced, centred, and Dictate under the cursor that opened it.
        let centres: Vec<f32> = (0..BUTTON_COUNT)
            .map(|i| unified.settled_centre(i))
            .collect();
        assert_eq!(centres, vec![-32.0, 0.0, 32.0]);
    }

    /// The slots abut, so the whole body between the outer pair belongs to a
    /// button — and the pad past them is inert, exactly as the bar's end
    /// padding is.
    #[test]
    fn the_unified_slabs_abut_across_the_body() {
        let unified = BodyStyle::Unified;
        assert_eq!(unified.slab(0), (-48.0, -16.0));
        assert_eq!(unified.slab(1), (-16.0, 16.0));
        assert_eq!(unified.slab(2), (16.0, 48.0));
        for i in 1..BUTTON_COUNT {
            assert_eq!(unified.slab(i - 1).1, unified.slab(i).0);
        }
        // The outermost slabs stop at their slots, short of the body's edge.
        let half = unified.bar_width() / 2.0;
        assert!(unified.slab(0).0 > -half && unified.slab(BUTTON_COUNT - 1).1 < half);
    }

    /// Mid-fold-out the slots are measured inward from the body's own edge, so
    /// they stack at the centre on a nub-sized body and separate as it widens —
    /// the unified reading of "the flankers slide out from behind Dictate".
    #[test]
    fn the_unified_slots_separate_as_the_body_widens() {
        let unified = BodyStyle::Unified;
        // On the nub there is not even room for one slot: everything is at the
        // centre, and nothing is drawn off the end of a 36px body.
        for i in 0..BUTTON_COUNT {
            assert_eq!(unified.centre(NUB_W, 1.0, i), 0.0);
        }
        // And it is monotone the whole way out, at every button.
        let mut prev = vec![0.0_f32; BUTTON_COUNT];
        for step in 0..=100 {
            let w = NUB_W + (unified.bar_width() - NUB_W) * step as f32 / 100.0;
            for (i, was) in prev.iter_mut().enumerate() {
                let c = unified.centre(w, 1.0, i);
                assert!(c.abs() >= was.abs(), "slot {i} came back in at width {w}");
                assert!(c.abs() <= unified.settled_centre(i).abs() + 1e-3);
                *was = c;
            }
        }
        assert_eq!(prev, vec![-32.0, 0.0, 32.0]);
    }

    /// The layout, as the ticket writes it: `7 + 20 + 12 + 34 + 12 + 20 + 7`.
    /// Stated as that sum rather than as the numbers it produces, because the
    /// sum is the thing that has to keep adding up.
    #[test]
    fn the_click_started_pill_adds_up_to_its_body() {
        // The waveform gets whatever the two buttons have not claimed.
        let row = CLICK_W - 2.0 * CHECK_CLAIM;
        assert_eq!(row, 34.0);
        assert_eq!(
            CHECK_PAD + CHECK_BUTTON + CHECK_GAP + row + CHECK_GAP + CHECK_BUTTON + CHECK_PAD,
            CLICK_W
        );
        assert_eq!((CLICK_W, CLICK_H), (112.0, 32.0));
        // Circles, and smaller than any button the hover bar carries.
        for b in &CHECK_BUTTONS {
            assert_eq!((b.w, b.height(), b.radius()), (20.0, 20.0, 10.0));
            assert!(BUTTONS.iter().all(|bar| bar.w > b.w), "{:?}", b.action);
        }
        assert_eq!(
            (check_centre(CLICK_W, 0), check_centre(CLICK_W, 1)),
            (-39.0, 39.0)
        );
        // The claim each button makes is the pad, the button and the gap — the
        // one number the renderer places both the discs and the row from.
        assert_eq!(CHECK_CLAIM, 39.0);
    }
}
