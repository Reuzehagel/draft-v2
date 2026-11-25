// Renders the pill to PNGs, for looking at.
//
// The pill is judged by eye — #17, #18 and #27 were all settled by staring at
// real frames, and #41's appearance was reviewed the same way. That normally
// means building, launching, and holding a hotkey, which is slow, needs the
// user's own Draft closed, and cannot show a transition at all: the interesting
// 140 ms is over before you can look at it.
//
// These write the frames straight to disk instead. Every mode over a light and
// a dark desktop, and every transition as a filmstrip — the same `Geom`s and
// `Motion`s the real adapter derives, through the same renderer, so what comes
// out is what ships.
//
// They are `#[ignore]`d: they assert nothing, and a `cargo test` run should not
// be writing files. Run them deliberately:
//
//     cargo test --  --ignored pill::preview
//
// and look in `target/pill-preview/`. What they do NOT show is timing — how
// 140 ms *feels*, and whether the breath reads as breathing rather than
// blinking, are still questions for the running app.

#![cfg(test)]

use crate::pill::bodies::{style_of, ISLANDS, UNIFIED};
use crate::pill::buttons::{BodyStyle, BUTTONS, BUTTON_COUNT};
use crate::pill::core::PillMode;
use crate::pill::geom::{
    breathe, handoff_damping, transition, Geom, Motion, Slot, Slots, BREATH_HZ, ENVELOPE_H,
    ENVELOPE_W,
};
use crate::pill::label::{Fade, Label};
use crate::pill::render::Frame;
use crate::pill::surface::Surface;
use crate::pill::BAR_COUNT;
use crate::session::Origin;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tiny_skia::{Pixmap, PremultipliedColorU8};

/// Nearest-neighbour zoom. Nearest rather than smooth on purpose: this is for
/// judging a hairline and an anti-aliased corner, and a resample would show a
/// blur the pill does not have.
///
/// Held at 6 through #46's envelope growth: the sheets are several megapixels
/// each now, and they are disposable files under `target/` — trading the
/// fidelity this tool exists for against their size would be the wrong way
/// round.
const ZOOM: u32 = 6;
/// Space around each pill, in pre-zoom pixels.
const PAD: u32 = 10;
/// Frames per filmstrip, evenly spaced across the transition's duration.
const STEPS: u32 = 7;

/// A believable mid-speech waveform, fixed rather than random so two runs are
/// comparable.
const LIVE: [f32; BAR_COUNT] = [0.35, 0.8, 0.55, 1.0, 0.45, 0.7, 0.25];
/// The flat row every state but recording draws.
const FLAT: [f32; BAR_COUNT] = [0.0; BAR_COUNT];

/// A light desktop and a black one — the two backgrounds the body and the
/// hairline have to survive. A dark body is invisible on the right at any fill
/// alpha; the hairline is what separates it (#18 round 2).
const LIGHT_DESKTOP: (u8, u8, u8) = (238, 238, 240);
const DARK_DESKTOP: (u8, u8, u8) = (8, 8, 10);
/// The filmstrips' backdrop: neutral mid-dark, so both a bright hairline and a
/// green flash read against it.
const STRIP_BG: (u8, u8, u8) = (24, 24, 28);

/// Every button live and none of them lit — the bar at rest, and what the modes
/// that draw no bar at all are handed.
const NO_SLOTS: Slots = [Slot {
    hover: 0.0,
    enabled: true,
}; BUTTON_COUNT];

fn out_dir() -> PathBuf {
    // Under `target/` so it is git-ignored and `cargo clean` takes it.
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("pill-preview");
    std::fs::create_dir_all(&dir).expect("create preview dir");
    dir
}

fn recording() -> PillMode {
    PillMode::Recording {
        origin: Origin::Hotkey,
    }
}

/// The same session, started with the mouse: one body carrying cancel and
/// confirm, because a click has no "release the key" to finish it with.
fn click_recording() -> PillMode {
    PillMode::Recording {
        origin: Origin::Click,
    }
}

/// One frame at device resolution, drawn by the [`Surface`] `PillWindow` draws
/// with — its supersample-and-halve chain included, so the anti-aliasing here
/// is the anti-aliasing on screen, not tiny-skia's raw output at 1x.
fn render(frame: &Frame) -> Pixmap {
    let mut surface = Surface::new(ENVELOPE_W, ENVELOPE_H).expect("preview surface");
    surface.draw(1.0, frame);
    surface.pixels().clone()
}

/// `geom` with a row of `bars`, and nothing hovered or said.
fn frame(geom: &Geom, bars: &[f32; BAR_COUNT], style: BodyStyle) -> Pixmap {
    frame_with(geom, bars, &NO_SLOTS, style)
}

/// The same, with per-button hover state — for the expanded bar, where which
/// button is lit is not part of the Geom.
fn frame_with(geom: &Geom, bars: &[f32; BAR_COUNT], slots: &Slots, style: BodyStyle) -> Pixmap {
    render(&Frame {
        bars: *bars,
        slots: *slots,
        ..Frame::of(*geom, style)
    })
}

/// The same again, with the label saying something — the one sheet where it is
/// the subject rather than the absence.
fn labelled(geom: &Geom, slots: &Slots, label: &Fade, style: BodyStyle) -> Pixmap {
    render(&Frame {
        slots: *slots,
        label: *label,
        ..Frame::of(*geom, style)
    })
}

/// A canvas of `cols` x `rows` cells, flooded with `bg`.
fn canvas(cols: u32, rows: u32, cell: (u32, u32), bg: (u8, u8, u8)) -> Pixmap {
    let mut pm = Pixmap::new(cols * cell.0, rows * cell.1).unwrap();
    let c = opaque(bg);
    for p in pm.pixels_mut() {
        *p = c;
    }
    pm
}

fn opaque((r, g, b): (u8, u8, u8)) -> PremultipliedColorU8 {
    PremultipliedColorU8::from_rgba(r, g, b, 255).unwrap()
}

/// Composite `pill` over `bg` and zoom it into `dst` at (`ox`, `oy`).
///
/// `pill` is premultiplied, so the source-over is `src + dst * (1 - a)` with no
/// un-premultiply step — the same arithmetic `UpdateLayeredWindow` does with
/// AC_SRC_ALPHA, which is why this preview matches the screen.
fn blit(dst: &mut Pixmap, pill: &Pixmap, ox: u32, oy: u32, bg: (u8, u8, u8)) {
    let (dw, dh) = (dst.width(), dst.height());
    for y in 0..pill.height() {
        for x in 0..pill.width() {
            let p = pill.pixel(x, y).unwrap();
            let inv = 255 - p.alpha() as u32;
            let over = |s: u8, b: u8| ((s as u32) + (b as u32) * inv / 255).min(255) as u8;
            let c = opaque((
                over(p.red(), bg.0),
                over(p.green(), bg.1),
                over(p.blue(), bg.2),
            ));
            for zy in 0..ZOOM {
                for zx in 0..ZOOM {
                    let (dx, dy) = (ox + x * ZOOM + zx, oy + y * ZOOM + zy);
                    if dx < dw && dy < dh {
                        dst.pixels_mut()[(dy * dw + dx) as usize] = c;
                    }
                }
            }
        }
    }
}

fn cell() -> (u32, u32) {
    (ENVELOPE_W * ZOOM + PAD * 2, ENVELOPE_H * ZOOM + PAD * 2)
}

/// Lay `frames` out as one row per strip, and write the PNG.
fn write(name: &str, bg: (u8, u8, u8), rows: Vec<Vec<Pixmap>>) {
    let cell = cell();
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0) as u32;
    let mut out = canvas(cols, rows.len() as u32, cell, bg);
    for (r, row) in rows.iter().enumerate() {
        for (c, pill) in row.iter().enumerate() {
            let (x, y) = (c as u32 * cell.0 + PAD, r as u32 * cell.1 + PAD);
            blit(&mut out, pill, x, y, bg);
        }
    }
    save(&out, name);
}

/// One pill per row, over a light desktop on the left and a black one on the
/// right, written as `name`.
fn desktops(name: &str, pills: &[Pixmap]) {
    let cell = cell();
    let mut out = canvas(2, pills.len() as u32, cell, LIGHT_DESKTOP);
    let (w, dark) = (out.width(), opaque(DARK_DESKTOP));
    for y in 0..out.height() {
        for x in cell.0..w {
            out.pixels_mut()[(y * w + x) as usize] = dark;
        }
    }
    for (r, pill) in pills.iter().enumerate() {
        let y = r as u32 * cell.1 + PAD;
        blit(&mut out, pill, PAD, y, LIGHT_DESKTOP);
        blit(&mut out, pill, cell.0 + PAD, y, DARK_DESKTOP);
    }
    save(&out, name);
}

fn save(sheet: &Pixmap, name: &str) {
    let path = out_dir().join(name);
    sheet.save_png(&path).expect("write preview png");
    println!("wrote {}", path.display());
}

/// `bars` as they stand `elapsed` into a handoff — drained the way the adapter
/// drains them.
fn damped(bars: &[f32; BAR_COUNT], elapsed: Duration) -> [f32; BAR_COUNT] {
    bars.map(|v| v * handoff_damping(elapsed))
}

/// Every frame of a transition, evenly spaced across its duration — including
/// both endpoints, so the first and last cells are the modes themselves. The
/// tween is the one the pill would run, from [`transition`].
fn filmstrip(from: PillMode, to: PillMode, bars: &[f32; BAR_COUNT]) -> Vec<Pixmap> {
    // Either end may be the bar; whatever the other one is, it is drawn the
    // same under both bodies.
    let style = match (style_of(from), style_of(to)) {
        (BodyStyle::Islands, other) => other,
        (named, _) => named,
    };
    let tween = transition(from, to);
    let handoff = matches!(to, PillMode::Processing { .. });
    let t0 = Instant::now();
    let motion = Motion::start(Geom::of(from), to, tween, t0);
    (0..STEPS)
        .map(|s| {
            let elapsed = tween.dur.mul_f32(s as f32 / (STEPS - 1) as f32);
            let bars = if handoff {
                damped(bars, elapsed)
            } else {
                *bars
            };
            frame(&motion.at(t0 + elapsed), &bars, style)
        })
        .collect()
}

/// Every mode, over a light desktop and a black one.
///
/// Rows, top to bottom: Idle (the nub), Recording, Recording started with the
/// mouse, Processing, Done delivered, Done failed. Columns: light desktop,
/// black desktop.
///
/// Rows two and three are the pair to look at together: the same session,
/// presented two ways, and the confirm disc is the one piece of chrome in the
/// pill that changes *meaning* rather than looks.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_modes() {
    let now = Instant::now();
    let modes: [(PillMode, &[f32; BAR_COUNT]); 6] = [
        (PillMode::Idle, &FLAT),
        (recording(), &LIVE),
        (click_recording(), &LIVE),
        (PillMode::Processing { since: now }, &FLAT),
        (
            PillMode::Done {
                ok: true,
                since: now,
            },
            &FLAT,
        ),
        (
            PillMode::Done {
                ok: false,
                since: now,
            },
            &FLAT,
        ),
    ];
    let pills: Vec<Pixmap> = modes
        .iter()
        .map(|(mode, bars)| frame(&Geom::of(*mode), bars, style_of(*mode)))
        .collect();
    desktops("pill-modes.png", &pills);
}

/// The transitions residency introduces, as filmstrips.
///
/// Rows, top to bottom: the reveal (nothing → nub), Idle → Recording, and the
/// flash resolving home (Done → Idle). Left to right is time, evenly spaced
/// across each transition's own duration — so the rows are *not* on a shared
/// clock, and a wider row is not a slower one.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_morphs() {
    let done = PillMode::Done {
        ok: true,
        since: Instant::now(),
    };
    write(
        "pill-morphs.png",
        STRIP_BG,
        vec![
            filmstrip(PillMode::Hidden, PillMode::Idle, &FLAT),
            filmstrip(PillMode::Idle, recording(), &LIVE),
            filmstrip(done, PillMode::Idle, &FLAT),
        ],
    );
}

/// The exits: a resident pill concealing, and a session-only one.
///
/// The point of the pair is that the bottom row does *not* shrink. A conceal
/// fades what is on screen; aiming it at `Geom::of(Hidden)` — the nub at alpha
/// 0 — would morph a 62x28 flash into a nub on its way out, a shape that user
/// has never seen.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_conceals() {
    let done = PillMode::Done {
        ok: false,
        since: Instant::now(),
    };
    write(
        "pill-conceals.png",
        STRIP_BG,
        vec![
            filmstrip(PillMode::Idle, PillMode::Hidden, &FLAT),
            filmstrip(done, PillMode::Hidden, &FLAT),
        ],
    );
}

/// The button bar in each body, as two sheets to hold side by side.
///
/// `pill-buttons.png` is the design: three islands, over a light desktop and a
/// black one, because the bare desktop *between* them is part of it — there is
/// no enclosing body, so what shows between them is whatever is behind the
/// pill. `pill-buttons-unified.png` is the reduced option, and what to look for
/// there is an **absence**: no stadium, no brighter glyph, no wider slab.
/// Nothing in it says which button matters, because it has no way to.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_buttons() {
    buttons_sheet(ISLANDS, "pill-buttons.png");
    buttons_sheet(UNIFIED, "pill-buttons-unified.png");
}

/// One body's five settled states: nothing hovered, each button hovered in
/// turn, and Copy disabled.
fn buttons_sheet(mode: PillMode, name: &str) {
    let live = Slot {
        hover: 0.0,
        enabled: true,
    };
    let hovering = |i: usize| -> Slots {
        std::array::from_fn(|s| Slot {
            hover: if s == i { 1.0 } else { 0.0 },
            ..live
        })
    };
    let rows: Vec<Slots> = vec![
        NO_SLOTS,
        hovering(0),
        hovering(1),
        hovering(2),
        // Nothing recorded yet: Copy is faint, and its slab is inert.
        std::array::from_fn(|s| Slot {
            enabled: s != 0,
            ..live
        }),
    ];
    let expanded = Geom::of(mode);
    let pills: Vec<Pixmap> = rows
        .iter()
        .map(|slots| frame_with(&expanded, &FLAT, slots, style_of(mode)))
        .collect();
    desktops(name, &pills);
}

/// The label, over a light desktop and a black one.
///
/// Rows: each button's name in turn, and "Copied". The pair of backgrounds is
/// the point — the label floats over bare desktop with no pill under it, so its
/// chip is carrying the whole of its legibility, exactly as the pill's body
/// does for the glyphs.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_labels() {
    let now = Instant::now();
    // Through the real state machine, settled: what a hover that has finished
    // fading actually produces, rather than a `Fade` written out by hand.
    let settled = |set: &dyn Fn(&mut Label)| -> (Fade, Slots) {
        let mut l = Label::new(now);
        set(&mut l);
        (l.at(now + Duration::from_millis(200)), NO_SLOTS)
    };
    let lit = |i: usize| -> Slots {
        std::array::from_fn(|s| Slot {
            hover: if s == i { 1.0 } else { 0.0 },
            enabled: true,
        })
    };
    let rows: Vec<(Fade, Slots)> = (0..BUTTON_COUNT)
        .map(|i| {
            let (fade, _) = settled(&|l: &mut Label| {
                l.set_hover(Some(BUTTONS[i].name), now);
            });
            (fade, lit(i))
        })
        .chain(std::iter::once(settled(&|l: &mut Label| {
            l.set_hover(Some(BUTTONS[0].name), now);
            l.flash_copied(now);
        })))
        .collect();

    let expanded = Geom::of(ISLANDS);
    let pills: Vec<Pixmap> = rows
        .iter()
        .map(|(fade, slots)| labelled(&expanded, slots, fade, BodyStyle::Islands))
        .collect();
    desktops("pill-labels.png", &pills);
}

/// One text changing into another, as a filmstrip: the chip's width lerps
/// between the two while the words cross inside it. The point of the row is
/// that it is *one* chip throughout — never two dissolving through each other.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_label_crossfade() {
    let t0 = Instant::now();
    let strip = |set: &dyn Fn(&mut Label)| -> Vec<Pixmap> {
        let mut l = Label::new(t0);
        set(&mut l);
        let expanded = Geom::of(ISLANDS);
        (0..STEPS)
            .map(|s| {
                let at = t0
                    + crate::pill::label::LABEL_FADE
                        .dur
                        .mul_f32(s as f32 / (STEPS - 1) as f32);
                labelled(&expanded, &NO_SLOTS, &l.at(at), BodyStyle::Islands)
            })
            .collect()
    };
    write(
        "pill-label-crossfade.png",
        STRIP_BG,
        vec![
            // Arriving from nothing: one layer, fading in at its settled width.
            strip(&|l: &mut Label| {
                l.set_hover(Some(BUTTONS[2].name), t0);
            }),
            // Settings → Copy last transcript, the widest change the bar makes.
            strip(&|l: &mut Label| {
                l.set_hover(Some(BUTTONS[2].name), t0 - Duration::from_millis(500));
                l.set_hover(Some(BUTTONS[0].name), t0);
            }),
        ],
    );
}

/// A held "Copied" while the bar collapses out from under it.
///
/// The commonest thing a user does after clicking Copy is move the cursor away,
/// so this is what the acknowledgement mostly gets seen against. The chip's gap
/// above the pill comes off the `Geom`'s own height, so it rides the collapse
/// down as part of the same lerp rather than holding the bar's place over a
/// nub with bare desktop between them.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_label_over_a_collapsing_pill() {
    let t0 = Instant::now();
    let mut label = Label::new(t0);
    label.flash_copied(t0);
    let collapse = transition(ISLANDS, PillMode::Idle);
    let motion = Motion::start(Geom::of(ISLANDS), PillMode::Idle, collapse, t0);
    let strip: Vec<Pixmap> = (0..STEPS)
        .map(|s| {
            let at = t0 + collapse.dur.mul_f32(s as f32 / (STEPS - 1) as f32);
            labelled(&motion.at(at), &NO_SLOTS, &label.at(at), BodyStyle::Islands)
        })
        .collect();
    write("pill-label-collapse.png", STRIP_BG, vec![strip]);
}

/// The fold-out and the collapse, in each body.
///
/// Rows one and two are the islands: the flankers sliding out from behind
/// Dictate and back, neither staggering, because every button's offset is the
/// same progress value. Rows three and four are the unified body doing the same
/// thing with nothing to slide — the slots are measured inward from an edge
/// that is itself growing, so they part as the body opens and there is still
/// only one number moving.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_expansion() {
    write(
        "pill-expansion.png",
        STRIP_BG,
        vec![
            filmstrip(PillMode::Idle, ISLANDS, &FLAT),
            filmstrip(ISLANDS, PillMode::Idle, &FLAT),
            filmstrip(PillMode::Idle, UNIFIED, &FLAT),
            filmstrip(UNIFIED, PillMode::Idle, &FLAT),
        ],
    );
}

/// The click-started session's two edges — and the fact that it has only two.
///
/// Row one: the bar handing over, with the three glyphs going out over exactly
/// the 170 ms cancel and confirm come in. Row two: the handoff, which takes
/// the check with it, so Processing looks the same however the session began.
/// Row three: a cancel, which goes **straight back to the nub** — there is no
/// reverse edge to the bar, so the handover is forward-only by construction.
///
/// Row four is row one under the unified body, and the pair is the ticket's
/// claim on screen: the same MORPH, between two uniform-slot bodies eight
/// pixels apart. Only the glyphs becoming discs move much, and nothing about
/// the transition was written twice to get that.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_click_session() {
    write(
        "pill-click-session.png",
        STRIP_BG,
        vec![
            filmstrip(ISLANDS, click_recording(), &LIVE),
            filmstrip(
                click_recording(),
                PillMode::Processing {
                    since: Instant::now(),
                },
                &LIVE,
            ),
            filmstrip(click_recording(), PillMode::Idle, &LIVE),
            filmstrip(UNIFIED, click_recording(), &LIVE),
        ],
    );
}

/// One full cycle of the Processing breath, and the same cycle mid-handoff.
///
/// The bottom row is where the floor earns its keep: the border is still
/// crossfading from the hairline, and the breath must not take it *below* the
/// hairline on the way — the pill has to stay findable at every frame.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_breath() {
    let cycle = Duration::from_secs_f32(1.0 / BREATH_HZ);
    let t0 = Instant::now();
    let processing = PillMode::Processing { since: t0 };
    let settled = Geom::of(processing);
    let handoff = Motion::start(
        Geom::of(recording()),
        processing,
        transition(recording(), processing),
        t0,
    );
    let at = |s: u32| cycle.mul_f32(s as f32 / (STEPS - 1) as f32);
    write(
        "pill-breath.png",
        STRIP_BG,
        vec![
            (0..STEPS)
                .map(|s| frame(&breathe(settled, at(s)), &FLAT, BodyStyle::Islands))
                .collect(),
            (0..STEPS)
                .map(|s| {
                    frame(
                        &breathe(handoff.at(t0 + at(s)), at(s)),
                        &damped(&LIVE, at(s)),
                        BodyStyle::Islands,
                    )
                })
                .collect(),
        ],
    );
}

/// One whole hotkey session with the dot field, driven by Hex's demo voice the
/// way the adapter drives it: every 60 fps frame at 2x to `scope/NNNN.png` over
/// a dark desktop (stitch with ffmpeg to watch it), and a sheet of moments to
/// `pill-scope.png`. The only preview that shows the field moving.
#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn preview_scope_session() {
    use crate::pill::scope::{demo_loudness, loudness, Scope, Stage};
    const FPS: f32 = 60.0;
    // (mode, seconds held), in order.
    let t0 = Instant::now();
    let at = |s: f32| t0 + Duration::from_secs_f32(s);
    let script: [(PillMode, f32, f32); 5] = [
        (PillMode::Idle, 0.0, 0.4),
        (recording(), 0.4, 3.2),
        (PillMode::Processing { since: at(3.6) }, 3.6, 1.3),
        (
            PillMode::Done {
                ok: true,
                since: at(4.9),
            },
            4.9,
            0.5,
        ),
        (PillMode::Idle, 5.4, 0.5),
    ];
    let dir = out_dir().join("scope");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scope dir");
    let mut scope = Box::new(Scope::new());
    let mut big = Surface::new(ENVELOPE_W * 2, ENVELOPE_H * 2).expect("2x surface");
    let mut sheet = Vec::new();
    let mut motion = Motion::settled(PillMode::Idle, t0);
    let mut mode = PillMode::Idle;
    let end = script[4].1 + script[4].2;
    let frames = (end * FPS) as usize;
    for f in 0..frames {
        let s = f as f32 / FPS;
        let now = at(s);
        if let Some(&(next, ..)) = script.iter().rev().find(|(_, from, _)| s >= *from) {
            if next != mode {
                if matches!(next, PillMode::Recording { .. }) {
                    scope.restart();
                }
                motion = Motion::start(motion.at(now), next, transition(mode, next), now);
                mode = next;
            }
        }
        let mut geom = motion.at(now);
        if let PillMode::Processing { since } = mode {
            geom = breathe(geom, now.saturating_duration_since(since));
        }
        let field = (geom.bars > 0.0).then(|| {
            let stage = match mode {
                PillMode::Recording { .. } => Stage::Recording,
                PillMode::Processing { .. } => Stage::Processing,
                PillMode::Done { ok: true, .. } => Stage::Done,
                PillMode::Done { ok: false, .. } => Stage::Failed,
                _ => scope.stage(),
            };
            let db = if stage == Stage::Recording {
                demo_loudness(s - 0.4)
            } else {
                loudness(0.0)
            };
            scope.advance(1.0 / FPS, stage, db, crate::pill::render::field_room(&geom));
            scope.field()
        });
        let frame = Frame {
            field,
            ..Frame::of(geom, BodyStyle::Islands)
        };
        big.draw(2.0, &frame);
        let mut out = canvas(
            1,
            1,
            (big.pixels().width(), big.pixels().height()),
            STRIP_BG,
        );
        over(&mut out, big.pixels(), STRIP_BG);
        out.save_png(dir.join(format!("{f:04}.png")))
            .expect("write frame");
        // A moment from each phase for the sheet.
        if [0.45, 0.6, 1.5, 2.8, 3.7, 4.4, 4.95, 5.1, 5.5]
            .iter()
            .any(|m| (s - m).abs() < 0.5 / FPS)
        {
            sheet.push(render(&frame));
        }
    }
    write("pill-scope.png", STRIP_BG, vec![sheet]);
    println!("wrote {frames} frames to {}", dir.display());
}

/// `pill` composited over `bg` into `dst`, 1:1.
fn over(dst: &mut Pixmap, pill: &Pixmap, bg: (u8, u8, u8)) {
    let w = dst.width();
    for y in 0..pill.height() {
        for x in 0..pill.width() {
            let p = pill.pixel(x, y).unwrap();
            let inv = 255 - p.alpha() as u32;
            let o = |s: u8, b: u8| ((s as u32) + (b as u32) * inv / 255).min(255) as u8;
            dst.pixels_mut()[(y * w + x) as usize] =
                opaque((o(p.red(), bg.0), o(p.green(), bg.1), o(p.blue(), bg.2)));
        }
    }
}
