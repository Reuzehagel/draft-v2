// Every `unsafe` block here states the invariant it relies on, and every
// `unsafe fn` the contract its caller owes (#105). Clippy holds the line for
// the blocks and for public fns; a private `unsafe fn` is on the reviewer.
#![warn(clippy::undocumented_unsafe_blocks, clippy::missing_safety_doc)]

pub mod adapter;
/// Times one animated frame. Test-only and `#[ignore]`d — see the module
/// header for how to run it.
#[cfg(test)]
mod bench;
pub mod buttons;
pub mod core;
pub mod fullscreen;
pub mod geom;
pub mod hook;
pub mod host;
pub mod icons;
pub mod label;
pub mod ladder;
pub mod monitor;
/// Renders the pill to PNGs for eyeballing. Test-only, and `#[ignore]`d — see
/// the module header for how to run it.
#[cfg(test)]
mod preview;
pub mod render;
pub mod scope;
pub mod shape;
pub mod surface;
pub mod text;
pub mod window;

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

/// The gap between the pill *window* and the bottom of its home monitor's
/// **work area**, in logical pixels. Retuned from 80 when the anchor moved from
/// the full monitor rect to `rcWork` (#43): the old number was measured through
/// a taskbar, so the same visual gap is roughly a taskbar's height smaller now.
///
/// Retuned again — 24 to 20 — when the envelope grew to hold the button bar
/// (#44). Every mode is drawn centred in the envelope, so a taller window would
/// otherwise have pushed the nub and the session pill 4px further up the screen
/// than they were settled at. The window moved; what the user sees did not.
///
/// **Not retuned by #46**, which grew the envelope again — 124x36 to 260x80 for
/// the label. That growth is all upwards: the pill is drawn in a band anchored
/// to the bottom of the surface ([`geom::pill_centre_y`]) rather than centred in
/// it, so the gap this states is still the gap under the pill. Which is the
/// point of anchoring the band rather than centring the Geoms — a label is not
/// a reason to move the pill.
pub const PILL_BOTTOM_MARGIN: u32 = 20;

/// Something built for one key at one size, built once and handed back shared
/// after that — the glyphs (`icons`) and the label's text (`text`), both of
/// which the renderer asks for every frame and which only change size on a DPI
/// change. Per thread, because the renderer only ever runs on the event loop's.
///
/// Keyed by the size's bit pattern, the only exact key a float has. `None` is
/// cached too: what failed to build will fail again, and retrying it per frame
/// would redo the work — and the logging — per frame.
pub(crate) struct SizeCache<K, T>(RefCell<HashMap<(K, u32), Built<T>>>);

/// What one build produced, shared — or that it produced nothing.
type Built<T> = Option<Arc<T>>;

impl<K: Copy + Eq + Hash, T> SizeCache<K, T> {
    pub(crate) fn new() -> Self {
        Self(Default::default())
    }

    /// `key` at `size`, from `build` the first time it is asked for.
    pub(crate) fn get(&self, key: K, size: f32, build: impl FnOnce() -> Option<T>) -> Built<T> {
        self.0
            .borrow_mut()
            .entry((key, size.to_bits()))
            .or_insert_with(|| build().map(Arc::new))
            .clone()
    }
}

/// What every test and preview that draws the pill needs to name a body: the
/// two expanded modes, the two recording ones, and the style to hand the
/// renderer beside one.
///
/// Shared rather than repeated per module because the fallback below is a
/// *test* convenience and must not be mistaken for the adapter's answer. The
/// real adapter latches the style from the last `Expanded` it was handed, and
/// has to: a bar collapsing to the nub is `Idle` with buttons still drawn, so a
/// mode is not always something a style can be read from. Here every drawing
/// is settled, so it is.
#[cfg(test)]
pub mod bodies {
    use crate::pill::buttons::BodyStyle;
    use crate::pill::core::PillMode;
    use crate::session::Origin;

    /// A session started by the hotkey, and the same one started by a click.
    pub const REC: PillMode = PillMode::Recording {
        origin: Origin::Hotkey,
    };
    pub const CLICK_REC: PillMode = PillMode::Recording {
        origin: Origin::Click,
    };

    pub const ISLANDS: PillMode = PillMode::Expanded {
        style: BodyStyle::Islands,
    };
    pub const UNIFIED: PillMode = PillMode::Expanded {
        style: BodyStyle::Unified,
    };

    /// The style `mode` is drawn in, for a mode that has settled.
    pub fn style_of(mode: PillMode) -> BodyStyle {
        match mode {
            PillMode::Expanded { style } => style,
            _ => BodyStyle::Islands,
        }
    }
}
