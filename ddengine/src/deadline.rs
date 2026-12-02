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

use vstd::prelude::*;

/// A reading of the 32-bit millisecond tick counter.
#[verus_verify]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick(pub u32);

#[verus_verify]
impl Tick {
    /// Milliseconds from `earlier` to `self` (wrap-safe for spans < 49.7 days).
    #[verus_spec(r => ensures r == self.0.wrapping_sub(earlier.0))]
    pub fn since(self, earlier: Tick) -> u32 {
        self.0.wrapping_sub(earlier.0)
    }
    #[verus_spec(r => ensures r.0 == self.0.wrapping_add(ms))]
    pub fn plus(self, ms: u32) -> Tick {
        Tick(self.0.wrapping_add(ms))
    }
    /// true when `self` is at or after `other`: the wrapping difference is
    /// less than half the counter's range (the sign bit is clear).
    #[verus_spec(r => ensures r == (self.0.wrapping_sub(other.0) < 0x8000_0000))]
    pub fn reached(self, other: Tick) -> bool {
        self.0.wrapping_sub(other.0) < 0x8000_0000
    }
    /// true when at least `ms` have passed since `earlier`, or there is no earlier.
    /// (`match`, not `Option::is_none_or` with a closure: Verus reads this.)
    #[verus_spec(r => ensures r == has_elapsed(self, earlier, ms))]
    pub fn elapsed(self, earlier: Option<Tick>, ms: u32) -> bool {
        match earlier {
            None => true,
            Some(e) => self.since(e) >= ms,
        }
    }
}

/// A point in time to act at.
#[verus_verify]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deadline {
    Now,
    At(Tick),
}

#[verus_verify]
impl Deadline {
    #[verus_spec(d => ensures d == Deadline::At(Tick(now.0.wrapping_add(delay_ms))))]
    pub fn after(now: Tick, delay_ms: u32) -> Deadline {
        Deadline::At(now.plus(delay_ms))
    }
    #[verus_spec(r => ensures r == is_due(*self, now))]
    pub fn due(&self, now: Tick) -> bool {
        match *self {
            Deadline::Now => true,
            Deadline::At(at) => now.reached(at),
        }
    }
}

/// Next retry interval of an exponential backoff: doubled, capped at max_ms.
/// The engine waits 1, 2, 4, 8, 16, 30, 30, ... s (docs/testing.md, the backoff item).
#[verus_spec(r =>
    ensures
        r <= max_ms,
        r >= if cur_ms <= max_ms { cur_ms } else { max_ms },
)]
pub fn next_backoff(cur_ms: u32, max_ms: u32) -> u32 {
    cur_ms.saturating_mul(2).min(max_ms)
}

// Specifications and proofs only: erased from a normal build.
verus! {

/// What `Deadline::due` returns.
pub open spec fn is_due(d: Deadline, now: Tick) -> bool {
    match d {
        Deadline::Now => true,
        Deadline::At(at) => now.0.wrapping_sub(at.0) < 0x8000_0000,
    }
}

/// A deadline is due exactly from its delay on, across the wrap of the tick
/// counter, as long as it is checked within half the counter's range
/// (2^31 ms, 24.8 days) of the deadline.
proof fn a_deadline_is_due_exactly_from_its_delay_on(now: Tick, delay: u32, waited: u32)
    requires
        (if waited >= delay { waited - delay } else { delay - waited }) < 0x8000_0000,
    ensures
        is_due(Deadline::At(Tick(now.0.wrapping_add(delay))), Tick(now.0.wrapping_add(waited)))
            == (waited >= delay),
{
}

/// What `Tick::elapsed` returns.
pub open spec fn has_elapsed(now: Tick, earlier: Option<Tick>, ms: u32) -> bool {
    match earlier {
        None => true,
        Some(e) => now.0.wrapping_sub(e.0) >= ms,
    }
}

/// `elapsed` is exact for any wait shorter than the counter's whole range
/// (2^32 ms, 49.7 days), across its wrap: from `now`, `waited` ms later,
/// `ms` have elapsed exactly when `waited >= ms`.
proof fn elapsed_is_exact_across_the_wrap(now: Tick, waited: u32, ms: u32)
    ensures
        has_elapsed(Tick(now.0.wrapping_add(waited)), Some(now), ms) == (waited >= ms),
{
}

/// `since` gives back what `plus` added.
proof fn since_gives_back_what_plus_added(now: Tick, ms: u32)
    ensures
        now.0.wrapping_add(ms).wrapping_sub(now.0) == ms,
{
}

} // verus!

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
