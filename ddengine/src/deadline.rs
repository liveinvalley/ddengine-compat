// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Points in time on the GetTickCount() clock.
//!
//! Rules held by types:
//! - `Tick` wraps the 32-bit millisecond counter (wraps every 49.7 days). The
//!   only arithmetic it offers is wrapping, so the intended wrap-around cannot
//!   be mixed up with an accidental one (a plain `u32` subtraction panics in
//!   debug builds when it underflows).
//! - "not yet" / "never" is `Option<Tick>` or a `Deadline` variant, never a
//!   sentinel value: a real tick of 0 is not special.
//! - There is no "unarmed" deadline: whether a retry is pending is a state of
//!   the owner (`engine::Duplications`), and a `Deadline` exists only inside
//!   the state that needs one.
//!
//! No unsafe code; `Tick::now()` (GetTickCount) lives in `win::util`.

#![forbid(unsafe_code)]

/// A reading of the 32-bit millisecond tick counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick(pub u32);

impl Tick {
    /// Milliseconds from `earlier` to `self` (wrap-safe for spans < 49.7 days).
    pub fn since(self, earlier: Tick) -> u32 {
        self.0.wrapping_sub(earlier.0)
    }
    pub fn plus(self, ms: u32) -> Tick {
        Tick(self.0.wrapping_add(ms))
    }
    /// true when `self` is at or after `other` (signed difference, wrap-safe).
    pub fn reached(self, other: Tick) -> bool {
        (self.0.wrapping_sub(other.0) as i32) >= 0
    }
    /// true when at least `ms` have passed since `earlier`, or there is no earlier.
    pub fn elapsed(self, earlier: Option<Tick>, ms: u32) -> bool {
        earlier.is_none_or(|e| self.since(e) >= ms)
    }
}

/// A point in time to act at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deadline {
    Now,
    At(Tick),
}

impl Deadline {
    pub fn after(now: Tick, delay_ms: u32) -> Deadline {
        Deadline::At(now.plus(delay_ms))
    }
    pub fn due(&self, now: Tick) -> bool {
        match *self {
            Deadline::Now => true,
            Deadline::At(at) => now.reached(at),
        }
    }
}

/// Next retry interval of an exponential backoff: doubled, capped at max_ms.
/// The engine waits 1, 2, 4, 8, 16, 30, 30, ... s (docs/testing.md, the backoff item).
pub fn next_backoff(cur_ms: u32, max_ms: u32) -> u32 {
    cur_ms.saturating_mul(2).min(max_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dl_01_now_is_due_at_any_time_including_tick_0() {
        assert!(Deadline::Now.due(Tick(0)));
        assert!(Deadline::Now.due(Tick(0xFFFF_FFFF)));
    }

    #[test]
    fn dl_03_due_at_now_plus_delay_not_before() {
        let d = Deadline::after(Tick(1000), 100);
        assert!(!d.due(Tick(1099)));
        assert!(d.due(Tick(1100)));
        assert!(d.due(Tick(5000)));
    }

    #[test]
    fn dl_04_wrap_around_of_get_tick_count() {
        let d = Deadline::after(Tick(0xFFFF_FF00), 0x200); // at = 0x100 after wrap
        assert!(!d.due(Tick(0xFFFF_FFF0)));
        assert!(d.due(Tick(0x100)));
        assert!(d.due(Tick(0x150)));
    }

    #[test]
    fn dl_05_landing_exactly_on_tick_0_needs_no_sentinel_adjustment() {
        // "Immediately" is its own variant, so 0 is an ordinary tick and a
        // deadline landing on it is due exactly at 0.
        let d = Deadline::after(Tick(0xFFFF_FF00), 0x100);
        assert_eq!(d, Deadline::At(Tick(0)));
        assert!(!d.due(Tick(0xFFFF_FFFF)));
        assert!(d.due(Tick(0)));
        assert!(d.due(Tick(1)));
    }

    #[test]
    fn bo_01_backoff_doubles_from_1s_and_saturates_at_30s() {
        let mut ms = 1000;
        let mut seen = Vec::new();
        for _ in 0..7 {
            seen.push(ms);
            ms = next_backoff(ms, 30000);
        }
        assert_eq!(seen, [1000, 2000, 4000, 8000, 16000, 30000, 30000]);
        assert_eq!(next_backoff(30000, 30000), 30000);
        assert_eq!(next_backoff(15000, 30000), 30000); // exactly the cap
    }

    #[test]
    fn tk_01_elapsed_handles_never_and_wrap() {
        assert!(Tick(5).elapsed(None, 1000)); // never: due at once
        assert!(!Tick(0x10).elapsed(Some(Tick(0xFFFF_FFF0)), 0x40)); // 0x20 ms across the wrap
        assert!(Tick(0x30).elapsed(Some(Tick(0xFFFF_FFF0)), 0x40));
    }
}

/// Proofs for `cargo kani` (docs/testing.md): each holds for every input, not
/// only for the values the unit tests picked.
#[cfg(kani)]
mod proofs {
    use super::*;

    /// A deadline is due exactly from its delay on, across the wrap of the
    /// tick counter, as long as it is checked within half the counter's range
    /// (2^31 ms, 24.8 days) of the deadline.
    #[kani::proof]
    fn a_deadline_is_due_exactly_from_its_delay_on() {
        let now = Tick(kani::any());
        let (delay, waited): (u32, u32) = (kani::any(), kani::any());
        kani::assume(waited.abs_diff(delay) < 1 << 31);
        let d = Deadline::after(now, delay);
        assert_eq!(d.due(now.plus(waited)), waited >= delay);
    }

    #[kani::proof]
    fn since_gives_back_what_plus_added() {
        let now = Tick(kani::any());
        let ms: u32 = kani::any();
        assert_eq!(now.plus(ms).since(now), ms);
        assert_eq!(now.plus(ms).elapsed(Some(now), ms), true);
    }

    /// The backoff never exceeds the cap and never shrinks below it.
    #[kani::proof]
    fn backoff_stays_at_or_below_the_cap_and_does_not_shrink() {
        let (cur, max): (u32, u32) = (kani::any(), kani::any());
        let next = next_backoff(cur, max);
        assert!(next <= max);
        assert!(next >= cur.min(max));
    }
}
