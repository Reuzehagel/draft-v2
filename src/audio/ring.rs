// Shared sample buffer between the cpal callback (producer) and the
// session-end takeover (consumer). The plan calls it a "ring buffer" but
// the access pattern is really "grow during recording, drain on stop" with
// a hard cap that drops the oldest samples — closer to a bounded FIFO. With
// **Pre-roll** on, the buffer outlives Sessions and, while none is recording,
// is capped at the pre-roll instead: then it really is a ring.
// A parking_lot::Mutex<Vec<f32>> is fine because the callback never blocks
// for long (one short critical section per cpal callback chunk).

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone)]
pub struct Buffer {
    inner: Arc<Mutex<Vec<f32>>>,
    cap: usize,
    /// The cap while no Session is recording into the buffer: the **Pre-roll**.
    /// Equal to `cap` for a buffer opened for one Session, which is always armed.
    idle_cap: usize,
    armed: Arc<AtomicBool>,
    /// Set the first time the cap drops audio, so that is logged once.
    overflowed: Arc<AtomicBool>,
}

impl Buffer {
    pub fn new(initial_capacity: usize, hard_cap: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Vec::with_capacity(initial_capacity))),
            cap: hard_cap,
            idle_cap: hard_cap,
            armed: Arc::new(AtomicBool::new(true)),
            overflowed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A buffer that keeps only its newest `pre_roll` samples until a Session
    /// [`arm`](Self::arm)s it, so the Session starts with them.
    pub fn with_pre_roll(pre_roll: usize, hard_cap: usize) -> Self {
        let mut b = Self::new(pre_roll, hard_cap);
        b.idle_cap = pre_roll;
        b.armed.store(false, Ordering::Relaxed);
        b
    }

    /// A Session starts: keep at most the pre-roll already held, then grow to
    /// the hard cap. Trimming here is what makes it one pre-roll per Session,
    /// whatever an earlier Session left behind. Returns how many samples of
    /// pre-roll the Session starts with.
    pub fn arm(&self) -> usize {
        let mut buf = self.inner.lock();
        let excess = buf.len().saturating_sub(self.idle_cap);
        buf.drain(..excess);
        self.overflowed.store(false, Ordering::Relaxed);
        self.armed.store(true, Ordering::Relaxed);
        buf.len()
    }

    /// The Session is over: back to keeping only the pre-roll.
    pub fn disarm(&self) {
        let _buf = self.inner.lock();
        self.armed.store(false, Ordering::Relaxed);
    }

    pub fn extend(&self, samples: &[f32]) {
        let mut buf = self.inner.lock();
        let armed = self.armed.load(Ordering::Relaxed);
        let cap = if armed { self.cap } else { self.idle_cap };
        let new_len = buf.len() + samples.len();
        if armed && new_len > cap && !self.overflowed.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                cap_samples = cap,
                "recording is past the duration cap; its oldest audio is being dropped"
            );
        }
        // A single chunk at least as large as the cap can't coexist with any
        // existing samples: keep only its trailing `cap` samples. (Guards
        // against copy_within below panicking when overflow > buf.len().)
        if samples.len() >= cap {
            buf.clear();
            buf.extend_from_slice(&samples[samples.len() - cap..]);
            return;
        }
        if new_len > cap {
            // < buf.len() given the guard above.
            let overflow = new_len - cap;
            // Faster than drain(..n) for big shifts: copy tail to front, truncate.
            buf.copy_within(overflow.., 0);
            let kept = buf.len() - overflow;
            buf.truncate(kept);
        }
        buf.extend_from_slice(samples);
    }

    pub fn take(&self) -> Vec<f32> {
        let mut buf = self.inner.lock();
        std::mem::take(&mut *buf)
    }

    /// Hand `f` the last `n` samples (or fewer if less is available), under
    /// the lock — which the capture callback is waiting on, so `f` should copy
    /// what it needs and return. Borrowed rather than copied out, because the
    /// pill reads this every frame and a copy is an allocation a frame.
    pub fn with_tail<R>(&self, n: usize, f: impl FnOnce(&[f32]) -> R) -> R {
        let buf = self.inner.lock();
        let start = buf.len().saturating_sub(n);
        f(&buf[start..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(from: usize, to: usize) -> Vec<f32> {
        (from..to).map(|i| i as f32).collect()
    }

    /// Past the cap the *oldest* audio goes and what's kept stays in order —
    /// the end of a long dictation is what the user just said.
    #[test]
    fn past_the_cap_the_oldest_samples_are_dropped() {
        let b = Buffer::new(4, 10);
        b.extend(&ramp(0, 6));
        b.extend(&ramp(6, 13));
        assert_eq!(b.take(), ramp(3, 13));
    }

    /// One chunk at least as large as the cap replaces everything with its own
    /// tail, rather than panicking in the shift.
    #[test]
    fn a_chunk_larger_than_the_cap_keeps_its_own_tail() {
        let b = Buffer::new(4, 10);
        b.extend(&ramp(0, 5));
        b.extend(&ramp(100, 125));
        assert_eq!(b.take(), ramp(115, 125));
    }

    /// The pill asks for more than a short capture holds; it gets what there
    /// is, newest last. `take` drains, so the next session starts empty.
    #[test]
    fn the_tail_is_what_there_is_and_take_drains() {
        let b = Buffer::new(4, 10);
        b.extend(&ramp(0, 3));
        assert_eq!(b.with_tail(1024, <[f32]>::to_vec), ramp(0, 3));
        assert_eq!(b.with_tail(2, <[f32]>::to_vec), ramp(1, 3));
        assert_eq!(b.take(), ramp(0, 3));
        assert!(b.take().is_empty());
    }

    /// Idle, a pre-roll buffer holds only its newest samples, in order.
    #[test]
    fn idle_the_pre_roll_stays_bounded() {
        let b = Buffer::with_pre_roll(4, 100);
        for i in 0..50 {
            b.extend(&ramp(i * 3, i * 3 + 3));
        }
        assert_eq!(b.with_tail(1024, <[f32]>::to_vec), ramp(146, 150));
    }

    /// An armed buffer grows past the pre-roll, and the Session's samples start
    /// with the pre-roll, oldest first.
    #[test]
    fn a_session_starts_with_the_pre_roll() {
        let b = Buffer::with_pre_roll(4, 100);
        b.extend(&ramp(0, 10));
        assert_eq!(b.arm(), 4);
        b.extend(&ramp(10, 30));
        assert_eq!(b.take(), ramp(6, 30));
    }

    /// A Session dropped without draining (a cancel) leaves its audio behind;
    /// the next Session still gets one pre-roll, not the old Session.
    #[test]
    fn each_session_gets_one_pre_roll() {
        let b = Buffer::with_pre_roll(4, 100);
        b.arm();
        b.extend(&ramp(0, 40));
        b.disarm();
        b.extend(&ramp(40, 42));
        b.arm();
        b.extend(&ramp(42, 45));
        assert_eq!(b.take(), ramp(38, 45));
        b.disarm();
        b.extend(&ramp(45, 47));
        b.arm();
        assert_eq!(b.take(), ramp(45, 47));
    }
}
