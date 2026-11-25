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
// out is what ships. A session's dot field is stepped the way the adapter
// steps it, hearing Hex's demo voice in place of a microphone.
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

use crate::pill::adapter::stage_of;
use crate::pill::bodies::{style_of, CLICK_REC, ISLANDS, REC, UNIFIED};
use crate::pill::buttons::{BodyStyle, BUTTONS, BUTTON_COUNT};
use crate::pill::core::PillMode;
use crate::pill::geom::{
    breathe, transition, Geom, Motion, Slot, Slots, BREATH_HZ, ENVELOPE_H, ENVELOPE_W,
};
use crate::pill::label::{Fade, Label};
use crate::pill::render::{field_room, Frame};
use crate::pill::scope::{demo_loudness, Field, Scope, Stage};
use crate::pill::surface::Surface;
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

/// The frame rate a previewed dot field is stepped at.
const FPS: f32 = 60.0;
/// How much of the demo voice a previewed session has heard, s.
const SPOKEN: f32 = 1.5;
/// How long a previewed Processing or Done has been held, s: long enough for
/// Done's field to have cleared.
const HELD: f32 = 0.6;

/// A light desktop and a black one — the two backgrounds the body and the
/// hairline have to survive. A dark body is invisible on the right at any fill
/// alpha; the hairline is what separates it (#18 round 2).
const LIGHT_DESKTOP: (u8, u8, u8) = (238, 238, 240);
const DARK_DESKTOP: (u8, u8, u8) = (8, 8, 10);
/// The filmstrips' backdrop: neutral mid-dark, so both a bright hairline and a
/// green flash read against it.
const STRIP_BG: (u8, u8, u8) = (24, 24, 28);

fn out_dir() -> PathBuf {
    // Under `target/` so it is git-ignored and `cargo clean` takes it.
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("pill-preview");
    std::fs::create_dir_all(&dir).expect("create preview dir");
    dir
}

/// Button `i` hovered and every button live.
fn hovering(i: usize) -> Slots {
    std::array::from_fn(|s| Slot {
        hover: if s == i { 1.0 } else { 0.0 },
        ..Slot::default()
    })
}

/// How far into `dur` a filmstrip's frame `s` is.
fn along(dur: Duration, s: u32) -> Duration {
    dur.mul_f32(s as f32 / (STEPS - 1) as f32)
}

/// One frame at device resolution, drawn by the [`Surface`] `PillWindow` draws
/// with — its supersample-and-halve chain included, so the anti-aliasing here
/// is the anti-aliasing on screen, not tiny-skia's raw output at 1x.
fn render(frame: &Frame) -> Pixmap {
    let mut surface = Surface::new(ENVELOPE_W, ENVELOPE_H).expect("preview surface");
    surface.draw(1.0, frame);
    surface.pixels().clone()
}

/// `geom` with `field` in it, and nothing hovered or said.
fn frame(geom: &Geom, field: Option<Field>, style: BodyStyle) -> Pixmap {
    render(&Frame {
        field,
        ..Frame::of(*geom, style)
    })
}

/// `geom` with per-button hover state and the label saying `label` — for the
/// expanded bar, where neither is part of the Geom.
fn labelled(geom: &Geom, slots: &Slots, label: &Fade, style: BodyStyle) -> Pixmap {
    render(&Frame {
        slots: *slots,
        label: *label,
        ..Frame::of(*geom, style)
    })
}

/// One frame of a session's dot field, stepped as the adapter steps it: only
/// while `geom` shows it, in the stage `mode` names, hearing the demo voice
/// `spoken` seconds in.
fn field(scope: &mut Scope, mode: PillMode, dt: f32, spoken: f32, geom: &Geom) -> Option<Field> {
    (geom.bars > 0.0).then(|| {
        let room = field_room(geom);
        scope.drive(dt, stage_of(mode), || demo_loudness(spoken), room);
        scope.field()
    })
}

/// The scope as a session that has reached `mode` holds it: [`SPOKEN`] seconds
/// of speech, then [`HELD`] in `mode` if that is past Recording. Outside a
/// session, a fresh one.
fn scope_in(mode: PillMode) -> Box<Scope> {
    let mut scope = Box::new(Scope::new());
    let Some(stage) = stage_of(mode) else {
        return scope;
    };
    let geom = Geom::of(mode);
    let held = if stage == Stage::Recording { 0.0 } else { HELD };
    for (mode, seconds) in [(REC, SPOKEN), (mode, held)] {
        for f in 0..(seconds * FPS) as usize {
            field(&mut scope, mode, 1.0 / FPS, f as f32 / FPS, &geom);
        }
    }
    scope
}

/// A filmstrip across `dur`: the Geom `geom_at` gives for each moment, with
/// `scope`'s field stepped through `mode` under it.
fn strip(
    dur: Duration,
    mode: PillMode,
    mut scope: Box<Scope>,
    style: BodyStyle,
    geom_at: impl Fn(Duration) -> Geom,
) -> Vec<Pixmap> {
    let mut last = Duration::ZERO;
    (0..STEPS)
        .map(|s| {
            let elapsed = along(dur, s);
            let geom = geom_at(elapsed);
            let dt = (elapsed - last).as_secs_f32();
            last = elapsed;
            let spoken = SPOKEN + elapsed.as_secs_f32();
            let field = field(&mut scope, mode, dt, spoken, &geom);
            frame(&geom, field, style)
        })
        .collect()
}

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

/// Composite `pill` over `bg` and zoom it `zoom` times into `dst` at
/// (`ox`, `oy`).
///
/// `pill` is premultiplied, so the source-over is `src + dst * (1 - a)` with no
/// un-premultiply step — the same arithmetic `UpdateLayeredWindow` does with
/// AC_SRC_ALPHA, which is why this preview matches the screen.
fn blit(dst: &mut Pixmap, pill: &Pixmap, ox: u32, oy: u32, zoom: u32, bg: (u8, u8, u8)) {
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
            for zy in 0..zoom {
                for zx in 0..zoom {
                    let (dx, dy) = (ox + x * zoom + zx, oy + y * zoom + zy);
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
            blit(&mut out, pill, x, y, ZOOM, bg);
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
        blit(&mut out, pill, PAD, y, ZOOM, LIGHT_DESKTOP);
        blit(&mut out, pill, cell.0 + PAD, y, ZOOM, DARK_DESKTOP);
    }
    save(&out, name);
}

fn save(sheet: &Pixmap, name: &str) {
    let path = out_dir().join(name);
    sheet.save_png(&path).expect("write preview png");
    println!("wrote {}", path.display());
}

/// Every frame of a transition, evenly spaced across its duration — including
/// both endpoints, so the first and last cells are the modes themselves. The
/// tween is the one the pill would run, from [`transition`], and the field is
/// the one `from` leaves behind.
fn filmstrip(from: PillMode, to: PillMode) -> Vec<Pixmap> {
    // Either end may be the bar; whatever the other one is, it is drawn the
    // same under both bodies.
    let style = match (style_of(from), style_of(to)) {
        (BodyStyle::Islands, other) => other,
        (named, _) => named,
    };
    let tween = transition(from, to);
    let t0 = Instant::now();
    let motion = Motion::start(Geom::of(from), to, tween, t0);
    strip(tween.dur, to, scope_in(from), style, |elapsed| {
        motion.at(t0 + elapsed)
    })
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
    let modes = [
        PillMode::Idle,
        REC,
        CLICK_REC,
        PillMode::Processing { since: now },
        PillMode::Done {
            ok: true,
            since: now,
        },
        PillMode::Done {
            ok: false,
            since: now,
        },
    ];
    let pills: Vec<Pixmap> = modes
        .iter()
        .map(|&mode| {
            let geom = Geom::of(mode);
            let field = field(&mut scope_in(mode), mode, 0.0, SPOKEN, &geom);
            frame(&geom, field, style_of(mode))
        })
        .collect();
    desktops("pill-modes.png", &pills);
}

/// The README's pill strip, `docs/images/pill.png`: a session from start to
/// paste (Recording, Processing, Done caught mid-clear), then one started with
/// the mouse, each captioned by the pill's own label, on a black desktop.
/// Labels share one row and pills another, centred in their columns. Drawn at
/// 4x through the real [`Surface`] rather than zoomed, so it stays sharp on a
/// high-DPI screen.
#[test]
#[ignore = "writes docs/images/pill.png; run with --ignored"]
fn preview_readme() {
    const SCALE: u32 = 4;
    const GAP: u32 = 24 * SCALE;
    const ROW_GAP: u32 = 8 * SCALE;
    /// How far into Done the strip catches it: enough for the green to have
    /// come in, before the field has cleared.
    const INTO_DONE: f32 = 0.15;
    let now = Instant::now();
    let done = PillMode::Done {
        ok: true,
        since: now,
    };
    let shots: [(PillMode, &'static str); 4] = [
        (REC, "Listening"),
        (PillMode::Processing { since: now }, "Transcribing"),
        (done, "Pasted"),
        (CLICK_REC, "Started with a click"),
    ];
    let draw = |mode: PillMode, label: Option<&'static str>| {
        let geom = Geom::of(mode);
        let field = if mode == done {
            let mut scope = scope_in(PillMode::Processing { since: now });
            let steps = (INTO_DONE * FPS) as usize;
            (0..steps)
                .map(|_| field(&mut scope, mode, 1.0 / FPS, SPOKEN, &geom))
                .last()
                .flatten()
        } else {
            field(&mut scope_in(mode), mode, 0.0, SPOKEN, &geom)
        };
        let mut surface = Surface::new(ENVELOPE_W * SCALE, ENVELOPE_H * SCALE).expect("4x surface");
        surface.draw(
            SCALE as f32,
            &Frame {
                field,
                label: Fade {
                    from: None,
                    to: label,
                    t: 1.0,
                },
                ..Frame::of(geom, style_of(mode))
            },
        );
        surface.pixels().clone()
    };
    // The bounds of what `pm` drew in rows `ys`, as (x0, y0, x1, y1).
    let bounds = |pm: &Pixmap, ys: std::ops::Range<u32>| {
        let lit: Vec<(u32, u32)> = ys
            .flat_map(|y| (0..pm.width()).map(move |x| (x, y)))
            .filter(|&(x, y)| pm.pixel(x, y).unwrap().alpha() > 0)
            .collect();
        (
            lit.iter().map(|p| p.0).min().unwrap(),
            lit.iter().map(|p| p.1).min().unwrap(),
            lit.iter().map(|p| p.0).max().unwrap(),
            lit.iter().map(|p| p.1).max().unwrap(),
        )
    };
    let crop = |pm: &Pixmap, (x0, y0, x1, y1): (u32, u32, u32, u32)| {
        let rect = tiny_skia::IntRect::from_xywh(x0 as i32, y0 as i32, x1 - x0 + 1, y1 - y0 + 1);
        pm.clone_rect(rect.unwrap()).unwrap()
    };
    // Each shot drawn twice, bare and labelled: the bare one says where the
    // pill is, and the labelled one's rows above that are the label.
    let cols: Vec<(Pixmap, Pixmap)> = shots
        .iter()
        .map(|&(mode, caption)| {
            let bare = draw(mode, None);
            let pill = bounds(&bare, 0..bare.height());
            let labelled = draw(mode, Some(caption));
            let label = bounds(&labelled, 0..pill.1);
            (crop(&labelled, label), crop(&bare, pill))
        })
        .collect();
    let label_h = cols.iter().map(|c| c.0.height()).max().unwrap();
    let pill_h = cols.iter().map(|c| c.1.height()).max().unwrap();
    let widths: Vec<u32> = cols.iter().map(|c| c.0.width().max(c.1.width())).collect();
    let w = widths.iter().sum::<u32>() + GAP * (cols.len() as u32 + 1);
    let h = label_h + ROW_GAP + pill_h + GAP * 2;
    let mut out = canvas(1, 1, (w, h), DARK_DESKTOP);
    let mut x = GAP;
    for ((label, pill), cw) in cols.iter().zip(&widths) {
        let (lx, px) = (x + (cw - label.width()) / 2, x + (cw - pill.width()) / 2);
        blit(
            &mut out,
            label,
            lx,
            GAP + label_h - label.height(),
            1,
            DARK_DESKTOP,
        );
        let py = GAP + label_h + ROW_GAP + (pill_h - pill.height()) / 2;
        blit(&mut out, pill, px, py, 1, DARK_DESKTOP);
        x += cw + GAP;
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/images/pill.png");
    out.save_png(&path).expect("write README pill strip");
    println!("wrote {}", path.display());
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
            filmstrip(PillMode::Hidden, PillMode::Idle),
            filmstrip(PillMode::Idle, REC),
            filmstrip(done, PillMode::Idle),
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
            filmstrip(PillMode::Idle, PillMode::Hidden),
            filmstrip(done, PillMode::Hidden),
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
    let rows: Vec<Slots> = vec![
        Slots::default(),
        hovering(0),
        hovering(1),
        hovering(2),
        // Nothing recorded yet: Copy is faint, and its slab is inert.
        std::array::from_fn(|s| Slot {
            enabled: s != 0,
            ..Slot::default()
        }),
    ];
    let pills: Vec<Pixmap> = rows
        .iter()
        .map(|&slots| {
            render(&Frame {
                slots,
                ..Frame::of(Geom::of(mode), style_of(mode))
            })
        })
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
    let settled = |set: &dyn Fn(&mut Label)| -> Fade {
        let mut l = Label::new(now);
        set(&mut l);
        l.at(now + Duration::from_millis(200))
    };
    let rows: Vec<(Fade, Slots)> = (0..BUTTON_COUNT)
        .map(|i| {
            let fade = settled(&|l: &mut Label| {
                l.set_hover(Some(BUTTONS[i].name), now);
            });
            (fade, hovering(i))
        })
        .chain(std::iter::once((
            settled(&|l: &mut Label| {
                l.set_hover(Some(BUTTONS[0].name), now);
                l.flash_copied(now);
            }),
            Slots::default(),
        )))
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
                let at = t0 + along(crate::pill::label::LABEL_FADE.dur, s);
                labelled(&expanded, &Slots::default(), &l.at(at), BodyStyle::Islands)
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
            let at = t0 + along(collapse.dur, s);
            labelled(
                &motion.at(at),
                &Slots::default(),
                &label.at(at),
                BodyStyle::Islands,
            )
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
            filmstrip(PillMode::Idle, ISLANDS),
            filmstrip(ISLANDS, PillMode::Idle),
            filmstrip(PillMode::Idle, UNIFIED),
            filmstrip(UNIFIED, PillMode::Idle),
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
            filmstrip(ISLANDS, CLICK_REC),
            filmstrip(
                CLICK_REC,
                PillMode::Processing {
                    since: Instant::now(),
                },
            ),
            filmstrip(CLICK_REC, PillMode::Idle),
            filmstrip(UNIFIED, CLICK_REC),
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
    let handoff = Motion::start(Geom::of(REC), processing, transition(REC, processing), t0);
    let style = BodyStyle::Islands;
    write(
        "pill-breath.png",
        STRIP_BG,
        vec![
            strip(cycle, processing, scope_in(processing), style, |at| {
                breathe(settled, at)
            }),
            strip(cycle, processing, scope_in(REC), style, |at| {
                breathe(handoff.at(t0 + at), at)
            }),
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
    // (mode, when it starts, seconds held), in order.
    let t0 = Instant::now();
    let at = |s: f32| t0 + Duration::from_secs_f32(s);
    let script: [(PillMode, f32, f32); 5] = [
        (PillMode::Idle, 0.0, 0.4),
        (REC, 0.4, 3.2),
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
    let spoke_at = script[1].1;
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
        let frame = Frame {
            field: field(&mut scope, mode, 1.0 / FPS, s - spoke_at, &geom),
            ..Frame::of(geom, BodyStyle::Islands)
        };
        big.draw(2.0, &frame);
        let mut out = canvas(
            1,
            1,
            (big.pixels().width(), big.pixels().height()),
            STRIP_BG,
        );
        blit(&mut out, big.pixels(), 0, 0, 1, STRIP_BG);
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
