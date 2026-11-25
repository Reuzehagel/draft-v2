//! The dot field: the pill's content while a session runs, a grid of dots lit
//! by a braided pair of oscilloscope traces that follow the voice.
//!
//! Ported from Hex's Dot scope (`src/rune_hud/dot_scope/scope.rs` in
//! anomalyco/hex), keeping its simulation and defaults and dropping what the
//! pill already owns: the plate's size, opacity and scale are the pill's
//! `Geom` and `Motion`, so this is only what lights the dots. Hex's processing
//! look is its default, Flow.
//!
//! The simulation steps at a fixed 240 Hz, so any frame rate draws the same
//! picture, and it holds fixed arrays: an animated frame allocates nothing.
//!
//! Hex is MIT licensed:
//!
//! > Copyright (c) 2026 Christopher Langton
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a
//! > copy of this software and associated documentation files (the
//! > "Software"), to deal in the Software without restriction, including
//! > without limitation the rights to use, copy, modify, merge, publish,
//! > distribute, sublicense, and/or sell copies of the Software, and to permit
//! > persons to whom the Software is furnished to do so, subject to the
//! > following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included
//! > in all copies or substantial portions of the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
//! > OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
//! > MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
//! > NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//! > DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
//! > OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
//! > USE OR OTHER DEALINGS IN THE SOFTWARE.

use std::f32::consts::{PI, TAU};

/// The lattice: enough columns to span the hotkey pill at Hex's pitch, and
/// Hex's rows. A narrower body masks the outer columns rather than resizing.
pub const COLUMNS: usize = 24;
pub const ROWS: usize = 9;
pub const DOTS: usize = COLUMNS * ROWS;
/// Dot pitch, logical px.
pub const PITCH: f32 = 2.6;

const STEP: f32 = 1.0 / 240.0;
const HISTORY: usize = 512;
const SUB: usize = 3;
const SAMPLES: usize = (COLUMNS - 1) * SUB + 1;
const SPEEDS: [f32; 4] = [0.8, 1.25, 1.85, 2.6];
const BASE: [f32; 4] = [0.55, 0.42, 0.3, 0.2];
const SPATIAL: [f32; 4] = [1.4, 2.4, 3.8, 5.6];
const ENTER: f32 = 0.42;
const WIPE: f32 = 0.3;
const PHOSPHOR_HEAD: f32 = 0.15;
const BREATH_PERIOD: f32 = 5.5;
const WORK_HELIX: f32 = 2.6;
const FLOW_SPACING: f32 = 0.7;
const CARRIER_REST: f32 = 0.14;
/// Where each trace's four components start in their cycles.
const PHASES: [[f32; 4]; 2] = [[0.1, 1.7, 3.3, 4.6], [2.4, 0.6, 5.1, 1.9]];

// Hex's `Tuning` defaults.
const HELIX_CYCLES: f32 = 1.6;
const RESPONSE: f32 = 6.5;
const RELEASE: f32 = 0.15;
const HISTORY_SPEED: f32 = 150.0;
const PHOSPHOR: f32 = 0.6;
const SHIMMER_PASS: f32 = 0.55;
const TRANSITION: f32 = 0.30;
const AUTO_RELEASE: f32 = 3.0;
const NOISE_FLOOR: f32 = -60.0;

/// How long Done takes to clear the field and let the grid go, s. Past it the
/// field is still and the flash asks for no frames.
const CLEARED: f32 = 0.45;

/// What the session is doing, as the field draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Recording,
    Processing,
    Done,
    Failed,
}

/// One frame of the field: each dot's (brightness, freshness), row by row, and
/// how to colour them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Field {
    pub dots: [[f32; 2]; DOTS],
    /// The dots' colour unlit and at their brightest, linear 0..1 sRGB.
    pub base: [f32; 3],
    pub core: [f32; 3],
    /// The glow behind the voice, 0..~1.15.
    pub glow: f32,
    /// How much of the unlit grid shows, 0..1.
    pub grid: f32,
    /// The unlit grid's strength, 0.5 resting to 1 live.
    pub presence: f32,
}

/// An RMS level as dBFS.
pub fn loudness(rms: f32) -> f32 {
    20.0 * (rms.max(0.0) + 1e-6).log10()
}

/// Follows the speaker's recent peak as full and the room as silent, so a
/// quiet microphone and a loud one move the field alike.
#[derive(Clone, Copy)]
struct AutoLevel {
    peak: f32,
    room: f32,
}

impl AutoLevel {
    /// A laptop microphone at talking distance.
    const START: Self = Self {
        peak: -30.0,
        room: -55.0,
    };

    fn step(&mut self, loudness: f32, h: f32) -> f32 {
        let db = loudness.max(-120.0);
        let follow = |value: &mut f32, target: f32, time: f32| {
            *value += (target - *value) * (1.0 - (-h / time).exp());
        };
        let room_time = if db < self.room { 0.3 } else { 6.0 };
        follow(&mut self.room, db, room_time);
        let lowest = self.room.max(NOISE_FLOOR) + 16.0;
        if db > self.peak {
            follow(&mut self.peak, db, 0.04);
        } else {
            follow(&mut self.peak, lowest, AUTO_RELEASE);
        }
        self.peak = self.peak.max(lowest);
        let low = (self.room.max(NOISE_FLOOR) + 5.0).max(self.peak - 24.0);
        ((db - low) / (self.peak - low).max(1.0)).clamp(0.0, 1.0)
    }
}

/// A critically damped spring toward `target`, exact for any step.
fn settle(x: &mut f32, v: &mut f32, target: f32, h: f32) {
    let w = TAU / TRANSITION;
    let (x0, v0) = (*x - target, *v);
    let e = (-w * h).exp();
    let c = v0 + w * x0;
    *x = target + (x0 + c * h) * e;
    *v = (v0 - w * c * h) * e;
}

#[derive(Clone, Copy, Default)]
struct Voice {
    level: f32,
    reservoir: f32,
    energy: f32,
    kick: f32,
    kick_velocity: f32,
    band: f32,
}

impl Voice {
    fn step(&mut self, raw: f32, h: f32) {
        let previous = self.level;
        let time = if raw > self.level { 0.035 } else { 0.095 };
        self.level += (raw - self.level) * (1.0 - (-h / time).exp());
        let rise = ((self.level - previous) / h).max(0.0);
        self.reservoir += (1.75 * self.level * self.level - self.reservoir / 1.8) * h;
        self.energy = 1.0 - (-self.reservoir * 1.45).exp();
        let (w, z) = (TAU * 1.3, 0.22);
        self.kick_velocity += (-w * w * self.kick - 2.0 * z * w * self.kick_velocity
            + 15.0 * rise
            + 2.2 * self.level)
            * h;
        self.kick += self.kick_velocity * h;
        let time = if raw > self.band { 0.025 } else { 0.14 };
        self.band += (raw - self.band) * (1.0 - (-h / time).exp());
    }
}

struct Trace {
    envelope: f32,
    amplitude: f32,
    amplitude_velocity: f32,
    glow_fast: f32,
    glow_spring: f32,
    glow_spring_velocity: f32,
    glow_slow: f32,
    glow: f32,
    phases: [f32; 4],
    /// Amplitude and its four components, `HISTORY` steps back.
    history: [f32; HISTORY * 5],
    head: usize,
}

impl Trace {
    fn new(phases: [f32; 4]) -> Self {
        Self {
            envelope: 0.0,
            amplitude: 0.0,
            amplitude_velocity: 0.0,
            glow_fast: 0.0,
            glow_spring: 0.0,
            glow_spring_velocity: 0.0,
            glow_slow: 0.0,
            glow: 0.0,
            phases,
            history: [0.0; HISTORY * 5],
            head: 0,
        }
    }

    fn tick(&mut self, voice: &Voice, live: f32, h: f32) {
        let follow = |value: &mut f32, target: f32, rise: f32, fall: f32| {
            let time = if target > *value { rise } else { fall };
            *value += (target - *value) * (1.0 - (-h / time).exp());
        };
        follow(&mut self.envelope, voice.level, 0.022, RELEASE);
        let (w, z) = (TAU * RESPONSE, 0.52);
        self.amplitude_velocity +=
            (-w * w * (self.amplitude - self.envelope) - 2.0 * z * w * self.amplitude_velocity) * h;
        self.amplitude += self.amplitude_velocity * h;
        follow(&mut self.glow_fast, voice.level, 0.045, 0.13);
        let (gw, gz) = (TAU * 3.6, 0.5);
        self.glow_spring_velocity += (-gw * gw * (self.glow_spring - self.glow_fast)
            - 2.0 * gz * gw * self.glow_spring_velocity)
            * h;
        self.glow_spring += self.glow_spring_velocity * h;
        follow(&mut self.glow_slow, voice.level, 0.15, 0.7);
        let swell = 0.8 * (self.glow_spring - 0.25).max(0.0) + 0.04 * voice.kick.max(-0.5);
        self.glow = (swell.max(0.0) + 0.42 * self.glow_slow + 0.2 * voice.energy).min(1.15) * live;
        let go = 0.6 + 1.1 * (self.envelope * 1.6).min(1.0);
        for (phase, speed_hz) in self.phases.iter_mut().zip(SPEEDS) {
            *phase = (*phase + h * TAU * speed_hz * go) % TAU;
        }
        let emphasis = 0.35 + 0.65 * (voice.band / (voice.band + 0.06)).min(2.0);
        let offset = self.head * 5;
        let amplitude = self.amplitude.max(0.0) * live;
        self.history[offset] = amplitude;
        for (c, base) in BASE.into_iter().enumerate() {
            self.history[offset + 1 + c] = amplitude * base * emphasis;
        }
        self.head = (self.head + 1) % HISTORY;
    }

    /// `channel` as it was `delay` seconds ago.
    fn past(&self, delay: f32, channel: usize) -> f32 {
        let d = (delay / STEP).min((HISTORY - 2) as f32);
        let i = d.floor() as usize;
        let k = d - i as f32;
        let a = (self.head + 2 * HISTORY - 1 - i) % HISTORY;
        let b = (a + HISTORY - 1) % HISTORY;
        self.history[a * 5 + channel] * (1.0 - k) + self.history[b * 5 + channel] * k
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    smooth(((x - a) / (b - a)).clamp(0.0, 1.0))
}

/// The smoothstep curve over `t` in 0..1.
pub fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// `a` to `b` by `t`, channel by channel.
pub fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn bump(d: f32, w: f32) -> f32 {
    (-(d / w) * (d / w)).exp()
}

/// How the stage shapes the traces across the field: amplitude, brightness
/// and swell at each x.
enum Envelope {
    Still,
    Enter { reach: f32, head: f32, unfold: f32 },
    Work { head: f32, swell: f32 },
    Clear { front: f32, head: f32, glow: f32 },
}

struct Scan {
    helix: f32,
    decay: f32,
    tail: f32,
    grid: f32,
    envelope: Envelope,
}

pub struct Scope {
    stage: Stage,
    elapsed: f32,
    speed_at_done: f32,
    flow_offset: f32,
    flow_turn: f32,
    auto: AutoLevel,
    voices: [Voice; 2],
    traces: [Trace; 2],
    live: f32,
    carrier: f32,
    time: f32,
    steps: u64,
    pending: f32,
    /// The field's width this step, logical px.
    room: f32,
    head: [[f32; DOTS]; 2],
    tail: [[f32; DOTS]; 2],
    dots: [[f32; 2]; DOTS],
    ys: [[f32; SAMPLES]; 2],
    brightness: [[f32; SAMPLES]; 2],
    grid: f32,
    cool: (f32, f32),
    ok: (f32, f32),
    fail: (f32, f32),
}

impl Default for Scope {
    fn default() -> Self {
        Self::new()
    }
}

impl Scope {
    pub fn new() -> Self {
        Self {
            stage: Stage::Recording,
            elapsed: 0.0,
            speed_at_done: 0.0,
            flow_offset: 0.0,
            flow_turn: 0.0,
            auto: AutoLevel::START,
            voices: [Voice::default(); 2],
            traces: PHASES.map(Trace::new),
            live: 0.0,
            carrier: 0.0,
            time: 0.0,
            steps: 0,
            pending: 0.0,
            room: 0.0,
            head: [[0.0; DOTS]; 2],
            tail: [[0.0; DOTS]; 2],
            dots: [[0.0; 2]; DOTS],
            ys: [[0.0; SAMPLES]; 2],
            brightness: [[0.0; SAMPLES]; 2],
            grid: 0.0,
            cool: (0.0, 0.0),
            ok: (0.0, 0.0),
            fail: (0.0, 0.0),
        }
    }

    /// A fresh session, keeping what the auto level has learnt of the
    /// speaker. In place, because a `Scope` is too big to build on the stack
    /// of every session start.
    pub fn restart(&mut self) {
        let auto = self.auto;
        self.stage = Stage::Recording;
        self.elapsed = 0.0;
        self.flow_turn = 0.0;
        self.voices = [Voice::default(); 2];
        for (trace, phases) in self.traces.iter_mut().zip(PHASES) {
            *trace = Trace::new(phases);
        }
        self.live = 0.0;
        self.carrier = 0.0;
        self.time = 0.0;
        self.steps = 0;
        self.pending = 0.0;
        self.head = [[0.0; DOTS]; 2];
        self.tail = [[0.0; DOTS]; 2];
        self.dots = [[0.0; 2]; DOTS];
        self.grid = 0.0;
        self.cool = (0.0, 0.0);
        self.ok = (0.0, 0.0);
        self.fail = (0.0, 0.0);
        self.auto = auto;
    }

    /// Whether the field has stopped changing: Done once it has cleared.
    pub fn is_still(&self) -> bool {
        self.stage == Stage::Done && self.elapsed >= CLEARED
    }

    /// [`Self::advance`], for a caller that knows the stage only while a
    /// session runs. `None` keeps the stage the field had, which is a pill
    /// collapsing to the nub. The voice is heard only while Recording: `voice`
    /// (dBFS) is not asked otherwise, and the field hears silence.
    pub fn drive(&mut self, dt: f32, stage: Option<Stage>, voice: impl FnOnce() -> f32, room: f32) {
        let stage = stage.unwrap_or(self.stage);
        let db = if stage == Stage::Recording {
            voice()
        } else {
            loudness(0.0)
        };
        self.advance(dt, stage, db, room);
    }

    /// Steps `dt` seconds at `stage`, hearing `loudness` dBFS, across a field
    /// `room` logical px wide.
    pub fn advance(&mut self, dt: f32, stage: Stage, loudness: f32, room: f32) {
        self.room = room.max(1.0);
        if stage != self.stage {
            if stage == Stage::Done {
                self.speed_at_done = 1.5 * self.pulse_speed();
            }
            if stage == Stage::Processing {
                self.flow_offset = -self.room / 2.0 - 4.0;
            }
            self.stage = stage;
            self.elapsed = 0.0;
        }
        self.pending += dt.clamp(0.0, 0.25);
        while self.pending >= STEP {
            self.pending -= STEP;
            self.step(loudness);
        }
    }

    /// This frame's field, in Hex's dark appearance.
    pub fn field(&self) -> Field {
        const YOU: [f32; 3] = [0.86, 0.83, 0.77];
        const YOU_CORE: [f32; 3] = [0.98, 0.96, 0.92];
        const AGENT: [f32; 3] = [0.70, 0.78, 0.90];
        const AGENT_CORE: [f32; 3] = [0.92, 0.95, 1.0];
        // The flash border's `geom::SUCCESS`, so a delivered field clears in
        // the outline's green rather than leaving the outline to say it alone.
        const GREEN: [f32; 3] = [0.29, 0.74, 0.47];
        const GREEN_CORE: [f32; 3] = [0.72, 0.95, 0.8];
        const CORAL: [f32; 3] = [1.0, 0.38, 0.31];
        const CORAL_CORE: [f32; 3] = [1.0, 0.66, 0.6];
        let cool = self.cool.0.clamp(0.0, 1.0);
        let (ok, fail) = (self.ok.0.clamp(0.0, 1.0), self.fail.0.clamp(0.0, 1.0));
        Field {
            dots: self.dots,
            base: mix(mix(mix(YOU, AGENT, cool), GREEN, ok), CORAL, fail),
            core: mix(
                mix(mix(YOU_CORE, AGENT_CORE, cool), GREEN_CORE, ok),
                CORAL_CORE,
                fail,
            ),
            glow: (self.traces[0].glow + self.traces[1].glow) / 2.0,
            grid: self.grid,
            presence: 0.5 + 0.5 * self.live.max(cool),
        }
    }

    fn step(&mut self, loudness: f32) {
        let h = STEP;
        let recording = self.stage == Stage::Recording;
        let level = if recording {
            self.auto.step(loudness, h)
        } else {
            0.0
        };
        self.voices[0].step(level, h);
        self.voices[1].step(level * 0.85, h);
        let live_target = if recording { 1.0 } else { 0.0 };
        self.live += (live_target - self.live) * (1.0 - (-h / 0.55).exp());
        for (trace, voice) in self.traces.iter_mut().zip(&self.voices) {
            trace.tick(voice, self.live, h);
        }
        let energy = self.voices[0].energy.max(self.voices[1].energy);
        let working = matches!(self.stage, Stage::Processing | Stage::Done);
        let flowing = if working { 1.0 } else { 0.0 };
        self.flow_turn += (flowing - self.flow_turn) * (1.0 - (-h / 0.25).exp());
        if working {
            self.flow_offset += self.flow_speed() * h;
        }
        let rest = CARRIER_REST + 0.22 * energy;
        let turn = rest + (self.flow_turn_hz() - rest) * self.flow_turn;
        self.carrier = (self.carrier + h * TAU * turn) % TAU;
        let (x, v) = &mut self.cool;
        settle(x, v, flowing, h);
        let delivered = if self.stage == Stage::Done { 1.0 } else { 0.0 };
        let (x, v) = &mut self.ok;
        settle(x, v, delivered, h);
        let failed = if self.stage == Stage::Failed {
            1.0
        } else {
            0.0
        };
        let (x, v) = &mut self.fail;
        settle(x, v, failed, h);
        self.elapsed += h;
        self.time += h;
        self.steps += 1;
        if self.steps.is_multiple_of(2) {
            self.beam(2.0 * h);
        }
    }

    fn work_period(&self) -> f32 {
        2.0 * SHIMMER_PASS
    }

    fn flow_spacing(&self) -> f32 {
        FLOW_SPACING * self.room
    }

    fn flow_speed(&self) -> f32 {
        self.flow_spacing() / self.work_period()
    }

    fn flow_turn_hz(&self) -> f32 {
        self.flow_speed() * HELIX_CYCLES / self.room
    }

    fn pulse_speed(&self) -> f32 {
        (self.room / 2.0 + 12.0) / (1.4 * self.work_period())
    }

    /// The light flowing through the braid while Draft works, at `x`.
    fn flow(&self, x: f32) -> f32 {
        let spacing = self.flow_spacing();
        let d = (x - self.flow_offset + spacing / 2.0).rem_euclid(spacing) - spacing / 2.0;
        bump(d, 7.0)
    }

    fn scan(&self) -> Scan {
        let e = self.elapsed;
        match self.stage {
            Stage::Failed => Scan {
                helix: 1.0,
                decay: 1.0,
                tail: 1.0,
                grid: 1.0,
                envelope: Envelope::Still,
            },
            Stage::Recording => Scan {
                helix: 1.0,
                decay: 1.0,
                tail: 1.0,
                grid: (e / 0.3).min(1.0),
                envelope: Envelope::Enter {
                    reach: (self.room / 2.0 + 12.0)
                        * (0.5 - 0.5 * (PI * (e / ENTER).clamp(0.0, 1.0)).cos()),
                    head: 2.8 * (1.0 - smoothstep(0.08, ENTER, e)),
                    unfold: smoothstep(0.0, 0.1, e),
                },
            },
            Stage::Processing => {
                let enter = smoothstep(0.0, 0.35, e);
                Scan {
                    helix: 1.0 + (WORK_HELIX - 1.0) * enter,
                    decay: 1.0,
                    tail: 1.0,
                    grid: 1.0,
                    envelope: Envelope::Work {
                        head: 2.5 * smoothstep(0.05, 0.3, e),
                        swell: 0.9 * enter,
                    },
                }
            }
            Stage::Done => {
                // A Hermite ease from the processing pulse's speed to just past
                // the field's ends: the field clears from the middle out.
                // Hex overruns by 8, which leaves its outer dots half lit
                // under the plate's edge mask; the pill's field reaches its
                // body's edge, so the wipe runs a whole fade past it.
                let target = self.room / 2.0 + 14.0;
                let t = (e / WIPE).clamp(0.0, 1.0);
                let (t2, t3) = (t * t, t * t * t);
                let front = (t3 - 2.0 * t2 + t) * WIPE * self.speed_at_done
                    + (3.0 * t2 - 2.0 * t3) * target;
                Scan {
                    helix: WORK_HELIX,
                    decay: 1.0 - 0.6 * smoothstep(0.0, 0.12, e),
                    tail: 1.0 - smoothstep(0.0, 0.15, e),
                    grid: 1.0 - smoothstep(0.2, 0.4, e),
                    envelope: Envelope::Clear {
                        front,
                        head: 2.8 * smoothstep(0.0, 0.04, e) * (1.0 - smoothstep(0.22, 0.32, e)),
                        glow: 2.5 * (1.0 - smoothstep(0.0, 0.18, e)),
                    },
                }
            }
        }
    }

    /// (amplitude, brightness, swell) at `x` under `envelope`.
    fn at(&self, envelope: &Envelope, x: f32) -> (f32, f32, f32) {
        match *envelope {
            Envelope::Still => (1.0, 1.0, 0.0),
            Envelope::Enter {
                reach,
                head,
                unfold,
            } => {
                let d = x.abs();
                let drawn =
                    unfold * (1.0 - smoothstep((reach - 14.0).max(0.0), reach.max(0.001), d));
                let amplitude = drawn
                    * (1.0 - smoothstep((reach - 22.0).max(0.0), (reach - 3.0).max(0.001), d));
                let beam = head * bump(d - reach, 6.0);
                let swell = 1.8 * unfold * (head / 2.8) * bump(d - (reach - 14.0).max(0.0), 14.0);
                (amplitude, amplitude + beam, swell)
            }
            Envelope::Work { head, swell } => {
                let light = self.flow(x);
                (1.0, 1.0 + head * light, swell * light)
            }
            Envelope::Clear { front, head, glow } => {
                let d = x.abs();
                let keep = smoothstep(front - 12.0, front - 2.0, d);
                let light = self.flow(x);
                (
                    keep,
                    keep * (1.0 + glow * light) + head * bump(d - front, 6.0),
                    keep * 0.9 * light,
                )
            }
        }
    }

    /// Traces the two beams across the field and lights the dots under them.
    fn beam(&mut self, hb: f32) {
        let scan = self.scan();
        self.grid = scan.grid;
        let width = self.room;
        let mid = (ROWS as f32 - 1.0) / 2.0;
        let half = mid - 0.55;
        let breath = 0.5 + 0.5 * (self.time * TAU / BREATH_PERIOD).sin();
        let rest = (0.55 + 0.35 * breath) * (0.4 + 0.6 * self.live) * scan.helix;
        let half_width = width / 2.0;
        for k in 0..2 {
            let sign = if k == 0 { 1.0 } else { -1.0 };
            for s in 0..SAMPLES {
                let x = (s as f32 / SUB as f32 - (COLUMNS as f32 - 1.0) / 2.0) * PITCH;
                if x.abs() > half_width {
                    self.ys[k][s] = mid;
                    self.brightness[k][s] = 0.0;
                    continue;
                }
                let (amplitude, bright, swell) = self.at(&scan.envelope, x);
                let trace = &self.traces[k];
                let own = x.abs();
                let xn = (x + half_width) / width;
                let ends = smoothstep(-half_width + 3.0, -half_width + 17.0, x).min(smoothstep(
                    -half_width + 3.0,
                    -half_width + 17.0,
                    -x,
                ));
                let reach = 1.0 - 0.8 * smoothstep(14.0, half_width, own);
                let delay = own / HISTORY_SPEED;
                let a = trace.past(delay, 0);
                let mut spread = 0.0;
                for (c, (spatial, phase)) in SPATIAL.iter().zip(trace.phases).enumerate() {
                    spread += trace.past(delay, 1 + c) * (TAU * spatial * xn - phase).sin();
                }
                let helix = (rest + swell + half * 0.55 * a * reach)
                    * (TAU * HELIX_CYCLES * xn - self.carrier).sin();
                let y =
                    half * ((helix + half * 0.7 * spread * reach) / half).tanh() * ends * amplitude;
                self.ys[k][s] = mid - sign * y;
                let spatial = (0.3 + 0.7 * (a * 1.8).min(1.0)) * (0.45 + 0.55 * ends);
                self.brightness[k][s] = spatial * amplitude + 0.36 * (bright - amplitude).max(0.0);
            }
            // A steep stretch of the beam is spread over more dots, so it
            // reads dimmer per dot.
            let ys = &self.ys[k];
            for s in 0..SAMPLES {
                let slope =
                    (ys[(s + 1).min(SAMPLES - 1)] - ys[s.saturating_sub(1)]) * SUB as f32 / 2.0;
                self.brightness[k][s] *= 0.45 + 0.55 / (1.0 + 0.22 * slope * slope).sqrt();
            }
        }
        let head_keep = (-hb / (PHOSPHOR_HEAD * scan.decay)).exp();
        let tail_keep = (-hb / (PHOSPHOR * scan.decay)).exp();
        let dx = 1.0 / SUB as f32;
        for i in 0..COLUMNS {
            let s0 = i.saturating_sub(3) * SUB;
            let s1 = ((i + 3) * SUB).min(SAMPLES - 1);
            for j in 0..ROWS {
                let n = j * COLUMNS + i;
                let (mut now, mut total) = (0.0, 0.0);
                let mut lit = [0.0; 2];
                for (k, lit) in lit.iter_mut().enumerate() {
                    let ys = &self.ys[k];
                    let mut best = f32::MAX;
                    let mut nearest = i * SUB;
                    for s in s0..s1 {
                        let ay = ys[s];
                        let dy = ys[s + 1] - ay;
                        let px = i as f32 - s as f32 * dx;
                        let py = j as f32 - ay;
                        let t = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                        let ex = px - t * dx;
                        let ey = py - t * dy;
                        let d2 = ex * ex + ey * ey;
                        if d2 < best {
                            best = d2;
                            nearest = s;
                        }
                    }
                    let brightness = self.brightness[k][nearest];
                    let on_beam = (-best / 0.25).exp();
                    let instant =
                        (on_beam + 0.5 * (-best.sqrt() / 0.8).exp()).min(1.2) * brightness;
                    let core = on_beam * brightness;
                    let head = &mut self.head[k][n];
                    *head = (*head * head_keep).max(core);
                    let tail = &mut self.tail[k][n];
                    *tail = (*tail * tail_keep).max(core);
                    let light = instant.max(*head).max(0.55 * scan.tail * *tail);
                    *lit = light;
                    now += instant;
                    total += light;
                }
                let power = 1.0 - (1.0 - lit[0].min(1.0)) * (1.0 - lit[1].min(1.0));
                self.dots[n] = [power.clamp(0.0, 1.0), (now / total.max(1e-4)).min(1.0)];
            }
        }
    }
}

/// Hex's demo voice: phrases of syllables, 1.7 s spoken in every 2.4 s.
#[cfg(test)]
pub fn demo_loudness(time: f32) -> f32 {
    const PHRASE: f32 = 2.4;
    const SPOKEN: f32 = 1.7;
    let phrase = (time / PHRASE).floor();
    let t = time - phrase * PHRASE;
    let level = if t > SPOKEN {
        0.04
    } else {
        let shape = (PI * t / SPOKEN).sin().powf(0.4);
        let rate = TAU * (4.3 + 0.6 * (phrase * 1.7).sin());
        let syllable = 0.5 + 0.5 * (rate * t + phrase).sin();
        let stress = 0.75 + 0.25 * (TAU * 1.1 * t + 2.0 * phrase).sin();
        (0.08 + 0.82 * shape * syllable.powf(1.6) * stress).clamp(0.0, 1.0)
    };
    -58.0 + 28.0 * level
}

/// `frames` consecutive 60 fps frames of a field hearing the demo voice,
/// across the hotkey pill.
#[cfg(test)]
pub fn demo_fields(frames: usize) -> Vec<Field> {
    let mut scope = Box::new(Scope::new());
    (0..frames)
        .map(|f| {
            let t = 0.5 + f as f32 / 60.0;
            let room = crate::pill::geom::SESSION_W;
            scope.advance(1.0 / 60.0, Stage::Recording, demo_loudness(t), room);
            scope.field()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: f32 = crate::pill::geom::SESSION_W;

    fn run(scope: &mut Scope, stage: Stage, from: f32, seconds: f32) {
        let frames = (seconds * 60.0) as usize;
        for f in 0..frames {
            let t = from + f as f32 / 60.0;
            scope.advance(1.0 / 60.0, stage, demo_loudness(t), ROOM);
        }
    }

    fn brightest(scope: &Scope) -> f32 {
        scope.dots.iter().map(|d| d[0]).fold(0.0, f32::max)
    }

    #[test]
    fn speech_lights_the_field_and_done_clears_it() {
        let mut scope = Box::new(Scope::new());
        run(&mut scope, Stage::Recording, 0.0, 1.5);
        assert!(brightest(&scope) > 0.5, "speech left the field dark");
        assert!(scope.dots.iter().flatten().all(|v| v.is_finite()));
        run(&mut scope, Stage::Processing, 0.0, 1.0);
        assert!(brightest(&scope) > 0.3, "processing went dark");
        assert!(!scope.is_still());
        run(&mut scope, Stage::Done, 0.0, 0.6);
        assert!(scope.is_still());
        assert!(brightest(&scope) < 0.05, "done left dots lit");
    }

    /// A delivered field clears in the flash's green; a failed one goes coral.
    #[test]
    fn done_turns_the_field_green_and_failed_turns_it_coral() {
        let after = |end: Stage| {
            let mut scope = Box::new(Scope::new());
            run(&mut scope, Stage::Recording, 0.0, 1.5);
            run(&mut scope, Stage::Processing, 0.0, 1.0);
            run(&mut scope, end, 0.0, 0.2);
            scope.field().base
        };
        let [r, g, b] = after(Stage::Done);
        assert!(
            g > r + 0.3 && g > b + 0.15,
            "done is not green: {r} {g} {b}"
        );
        let [r, g, b] = after(Stage::Failed);
        assert!(
            r > g + 0.3 && r > b + 0.3,
            "failed is not coral: {r} {g} {b}"
        );
    }

    /// The same speech at 60 and 144 frames a second draws the same field.
    #[test]
    fn the_frame_rate_does_not_change_the_picture() {
        let at = |hz: f32| {
            let mut scope = Box::new(Scope::new());
            let frames = (hz * 1.2) as usize;
            for f in 0..frames {
                let t = f as f32 / hz;
                scope.advance(1.0 / hz, Stage::Recording, demo_loudness(t), ROOM);
            }
            scope.dots
        };
        // Dot for dot. Not exactly equal: the two runs sample the voice at
        // different frame boundaries and end a few milliseconds apart, which
        // moves the brightest dots by about 0.04. A different picture is a
        // beam on other dots, which is a difference near 1.
        let (slow, fast) = (at(60.0), at(144.0));
        let worst = slow
            .iter()
            .zip(&fast)
            .map(|(a, b)| (a[0] - b[0]).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.1, "a dot differs by {worst}");
    }
}
