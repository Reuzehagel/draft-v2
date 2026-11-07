// The pill's pixels, from a Geom to the device-resolution premultiplied RGBA
// that goes into the layered window — the supersample chain `PillWindow` used
// to run inline, with a window-free seam so it can be tested and timed (#106).
//
// Rendered at `SUPERSAMPLE`x device resolution, then halved `HALVINGS` times
// (4x → 2x → 1x). Each halving is an exact 2x reduction, where bilinear sampling becomes a
// clean 2x2 box average — this avoids both bilinear's undersampling (when
// downscaling >2x in one shot) and bicubic's ringing halos at the high-contrast
// border edge. The factor is derived from the number of halvings, so the chain
// lands exactly on device resolution whatever that number is.
//
// **Only what a frame could have changed is touched.** The envelope is 260x80
// and a recording pill is 62x28 of it, so clearing, drawing and halving the
// whole surface every frame was mostly spent on transparent pixels — at 150%
// that is a 1560x480 buffer, ~30 times a second, for as long as anyone talks.
// Instead the renderer reports where it drew (`render::draw`'s bounds), and a
// frame's **damage** is that and whatever the frame before it drew: the one
// has to appear, the other has to go. Outside the damage every buffer is
// already transparent — that is the invariant, and it is why the first frame
// damages everything. The pixels inside it are the same bytes the whole-surface
// chain produced: the halving is the same shader over the same source, only
// asked about fewer destination pixels.

use crate::pill::render::{self, Frame};
use tiny_skia::{
    FilterQuality, IntRect, Paint, Pattern, Pixmap, PremultipliedColorU8, SpreadMode, Transform,
};

/// How many exact 2x reductions take the render down to device resolution.
const HALVINGS: u32 = 2;

/// Render at this multiple of device resolution — see the module header.
pub const SUPERSAMPLE: u32 = 1 << HALVINGS;

pub struct Surface {
    /// The halving chain, device resolution first: `chain[k]` is `2^k` times
    /// the size, so the last is the [`SUPERSAMPLE`]d render and the first is
    /// what reaches the screen.
    chain: Vec<Pixmap>,
    /// Where the last frame drew, in device pixels: the only part of any buffer
    /// that may hold anything but transparency.
    drawn: Option<IntRect>,
    /// No frame drawn yet. The first one damages the whole surface, because
    /// whatever it is presented into has never been written.
    fresh: bool,
}

impl Surface {
    /// A transparent surface of `w`x`h` device pixels, or `None` if the
    /// buffers can't be had.
    pub fn new(w: u32, h: u32) -> Option<Self> {
        let chain = (0..=HALVINGS)
            .map(|k| Pixmap::new(w << k, h << k))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            chain,
            drawn: None,
            fresh: true,
        })
    }

    pub fn width(&self) -> u32 {
        self.pixels().width()
    }

    pub fn height(&self) -> u32 {
        self.pixels().height()
    }

    /// The last frame, at device resolution.
    pub fn pixels(&self) -> &Pixmap {
        &self.chain[0]
    }

    /// Draw one frame at `scale` (the home monitor's, not the supersample's),
    /// and say which device pixels of [`Self::pixels`] it changed — `None` if
    /// none could have: nothing drawn now, and nothing the frame before drew
    /// left to clear.
    pub fn draw(&mut self, scale: f32, frame: &Frame) -> Option<IntRect> {
        let hires = &mut self.chain[HALVINGS as usize];
        // Everything the last frame drew goes, which leaves the whole hi-res
        // buffer transparent — what `render::draw` asks of it.
        if let Some(r) = self.drawn {
            clear(hires, scaled(r, SUPERSAMPLE));
        }
        let bounds = render::draw(hires, scale * SUPERSAMPLE as f32, frame);
        let now = bounds.and_then(|b| {
            let ss = SUPERSAMPLE as f32;
            IntRect::from_ltrb(
                ((b.left() / ss).floor() as i32).max(0),
                ((b.top() / ss).floor() as i32).max(0),
                ((b.right() / ss).ceil() as i32).min(self.width() as i32),
                ((b.bottom() / ss).ceil() as i32).min(self.height() as i32),
            )
        });
        let damage = if std::mem::take(&mut self.fresh) {
            IntRect::from_xywh(0, 0, self.width(), self.height())
        } else {
            union(self.drawn, now)
        };
        self.drawn = now;
        let damage = damage?;
        for k in (0..HALVINGS as usize).rev() {
            let (lower, upper) = self.chain.split_at_mut(k + 1);
            halve(&upper[0], &mut lower[k], scaled(damage, 1 << k));
        }
        Some(damage)
    }
}

/// `r`, in a buffer `k` times the size.
fn scaled(r: IntRect, k: u32) -> IntRect {
    let k32 = k as i32;
    IntRect::from_xywh(r.x() * k32, r.y() * k32, r.width() * k, r.height() * k)
        .expect("a non-empty rect scaled up is non-empty")
}

fn union(a: Option<IntRect>, b: Option<IntRect>) -> Option<IntRect> {
    match (a, b) {
        (Some(a), Some(b)) => IntRect::from_ltrb(
            a.left().min(b.left()),
            a.top().min(b.top()),
            a.right().max(b.right()),
            a.bottom().max(b.bottom()),
        ),
        (a, b) => a.or(b),
    }
}

/// Make `r` transparent. A plain store rather than a paint: there is nothing
/// to blend, and it is most of what a frame does to memory.
fn clear(pm: &mut Pixmap, r: IntRect) {
    let w = pm.width() as usize;
    let (x0, x1) = (r.left() as usize, r.right() as usize);
    let px = pm.pixels_mut();
    for y in r.top() as usize..r.bottom() as usize {
        px[y * w + x0..y * w + x1].fill(PremultipliedColorU8::TRANSPARENT);
    }
}

/// Fill `dst`'s `r` with `src` at half size — a 2x2 box average, since every
/// destination pixel samples exactly between four source ones.
///
/// This is `Pixmap::draw_pixmap(0, 0, src, bilinear, scale(0.5))` asked about
/// `r` alone: that call is this same pattern shader filling the source's whole
/// rect, so the pixels inside `r` are the bytes it would have written.
fn halve(src: &Pixmap, dst: &mut Pixmap, r: IntRect) {
    clear(dst, r);
    let paint = Paint {
        shader: Pattern::new(
            src.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Bilinear,
            1.0,
            Transform::identity(),
        ),
        ..Default::default()
    };
    dst.fill_rect(
        scaled(r, 2).to_rect(),
        &paint,
        Transform::from_scale(0.5, 0.5),
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pill::bodies::{ISLANDS, UNIFIED};
    use crate::pill::buttons::{BodyStyle, BUTTONS, BUTTON_COUNT};
    use crate::pill::core::PillMode;
    use crate::pill::geom::{envelope_px, Geom, ENVELOPE_H, ENVELOPE_W};
    use crate::pill::label::Fade;
    use crate::session::Origin;

    const REC: PillMode = PillMode::Recording {
        origin: Origin::Hotkey,
    };
    const CLICK_REC: PillMode = PillMode::Recording {
        origin: Origin::Click,
    };

    /// One frame through the whole-surface chain, as `PillWindow` ran it
    /// before #106 — the reference every damaged frame has to match byte for
    /// byte.
    fn whole(w: u32, h: u32, scale: f32, f: &Frame) -> Pixmap {
        let mut pm = Pixmap::new(w * SUPERSAMPLE, h * SUPERSAMPLE).unwrap();
        render::draw(&mut pm, scale * SUPERSAMPLE as f32, f);
        let paint = tiny_skia::PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        let half = Transform::from_scale(0.5, 0.5);
        for _ in 0..HALVINGS {
            let mut next = Pixmap::new(pm.width() / 2, pm.height() / 2).unwrap();
            next.draw_pixmap(0, 0, pm.as_ref(), &paint, half, None);
            pm = next;
        }
        pm
    }

    /// Every leg a frame sequence can take — growing, shrinking, sliding
    /// sideways, fading out to nothing and coming back — so each frame's
    /// damage has to cover both what appeared and what went.
    fn sequence() -> Vec<Frame> {
        let legs = [
            (PillMode::Hidden, PillMode::Idle, BodyStyle::Islands),
            (PillMode::Idle, REC, BodyStyle::Islands),
            (REC, PillMode::Idle, BodyStyle::Islands),
            (PillMode::Idle, ISLANDS, BodyStyle::Islands),
            (ISLANDS, CLICK_REC, BodyStyle::Islands),
            (CLICK_REC, PillMode::Idle, BodyStyle::Islands),
            (PillMode::Idle, UNIFIED, BodyStyle::Unified),
            (UNIFIED, PillMode::Hidden, BodyStyle::Unified),
        ];
        let mut frames = Vec::new();
        for (from, to, style) in legs {
            for step in 0..=6 {
                let t = step as f32 / 6.0;
                let mut f = Frame::of(Geom::of(from).lerp(Geom::of(to), t), style);
                f.bars = std::array::from_fn(|b| ((b + step) % 5) as f32 / 4.0);
                if matches!(to, PillMode::Expanded { .. }) {
                    f.slots[step % BUTTON_COUNT].hover = t;
                    f.label = Fade {
                        from: Some(BUTTONS[0].name),
                        to: Some(BUTTONS[2].name),
                        t,
                    };
                }
                frames.push(f);
            }
        }
        // A frame with nothing on it, twice: the first clears what the last
        // leg left, the second has nothing to do.
        let blank = Frame::of(Geom::of(PillMode::Hidden), BodyStyle::Islands);
        frames.push(blank);
        frames.push(blank);
        frames
    }

    /// **The damaged chain is the whole chain.** Frame after frame, at every
    /// scale the pill ships at, the pixels match the whole-surface render
    /// exactly — not near enough, the same bytes — so the saving is free.
    #[test]
    fn every_frame_matches_the_whole_surface_chain_exactly() {
        for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0] {
            let (w, h) = envelope_px(scale);
            let mut surface = Surface::new(w, h).unwrap();
            for (i, f) in sequence().iter().enumerate() {
                surface.draw(scale, f);
                let want = whole(w, h, scale, f);
                assert!(
                    surface.pixels().data() == want.data(),
                    "frame {i} at {scale}x differs from the whole-surface chain"
                );
            }
        }
    }

    /// Damage is what a presenter copies, so it has to cover every pixel that
    /// changed since the frame before — checked against the pixels themselves.
    #[test]
    fn the_damage_covers_every_changed_pixel() {
        let scale = 1.5;
        let (w, h) = envelope_px(scale);
        let mut surface = Surface::new(w, h).unwrap();
        let mut before = Pixmap::new(w, h).unwrap();
        for (i, f) in sequence().iter().enumerate() {
            let damage = surface.draw(scale, f);
            let now = surface.pixels();
            for y in 0..h {
                for x in 0..w {
                    if now.pixel(x, y) == before.pixel(x, y) {
                        continue;
                    }
                    let (x, y) = (x as i32, y as i32);
                    assert!(
                        damage.is_some_and(|d| x >= d.left()
                            && x < d.right()
                            && y >= d.top()
                            && y < d.bottom()),
                        "frame {i}: ({x}, {y}) changed outside {damage:?}"
                    );
                }
            }
            before = now.clone();
        }
    }

    /// The first frame damages the whole surface — whatever it is presented
    /// into has never been written, so a smaller rect would leave the rest of
    /// it as it came.
    #[test]
    fn the_first_frame_damages_everything() {
        let mut surface = Surface::new(ENVELOPE_W, ENVELOPE_H).unwrap();
        let f = Frame::of(Geom::of(REC), BodyStyle::Islands);
        assert_eq!(
            surface.draw(1.0, &f),
            IntRect::from_xywh(0, 0, ENVELOPE_W, ENVELOPE_H),
            "the first frame's damage"
        );
    }

    /// And after that, a recording frame damages the pill and not the
    /// envelope — which is the whole saving.
    #[test]
    fn a_recording_frame_damages_the_pill_not_the_envelope() {
        let mut surface = Surface::new(ENVELOPE_W, ENVELOPE_H).unwrap();
        let f = Frame::of(Geom::of(REC), BodyStyle::Islands);
        surface.draw(1.0, &f);
        let d = surface.draw(1.0, &f).unwrap();
        assert!(d.width() as f32 <= f.geom.w + 4.0, "{d:?}");
        assert!(d.height() as f32 <= f.geom.h + 4.0, "{d:?}");
    }

    /// A surface with nothing on it and nothing to clear changes nothing.
    #[test]
    fn a_blank_frame_after_a_blank_frame_damages_nothing() {
        let mut surface = Surface::new(ENVELOPE_W, ENVELOPE_H).unwrap();
        let f = Frame::of(Geom::of(PillMode::Hidden), BodyStyle::Islands);
        surface.draw(1.0, &f);
        assert_eq!(surface.draw(1.0, &f), None);
    }
}
