// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Producer side of winvnc's change ring.
//!   - records are written at (counter+1 .. ), wrapping MAX_CHANGES_BUF-1 -> 1
//!   - index 0 is never written
//!   - counter is published after the records, with a full fence
//!   - never laps the consumer: past MAX_UNREAD unread records one full-screen
//!     rect is published instead (ADR-0008)
//!
//! Rules held by types:
//! - The ring keeps the memory it writes to alive (`Arc<M>`), so the view
//!   cannot be unmapped while a ring exists.
//! - The counter is written through `AtomicU32::from_ptr`.
//! - Pending rects come as `geometry::Dirty`, which only holds non-empty rects
//!   proven to lie inside the framebuffer.
//! - There is one producer per mapping: `new` is `unsafe` with that contract,
//!   and the ring is not `Clone`.
//!
//! Rules proved by Verus (docs/testing.md §1.1): the first two above, for any
//! counter value and any number of records; the raw write and the atomic
//! store are trusted (`write_record`, `store_counter`).

use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering, fence};

use vstd::prelude::*;

use crate::abi::{AbiPoint, AbiRect, ChangesBuf, ChangesRecord, MAX_CHANGES_BUF, RecordType};
use crate::geometry::{Dirty, Fb, FbGeometry, Rect};

/// Memory that holds the `ChangesBuf` shared with winvnc.
///
/// # Safety
/// `buf()` must return a pointer to a valid, 4-byte aligned `ChangesBuf` that
/// stays valid for as long as the implementor is alive.
#[verus_verify]
pub unsafe trait RingMemory: Send + Sync {
    #[verus_verify(external_body)]
    fn buf(&self) -> NonNull<ChangesBuf>;
}

#[verus_verify]
pub struct ChangeRing<M: RingMemory> {
    mem: Arc<M>,
    geom: FbGeometry,
    unread: u32, // records published since the consumer last reset the event
}

// SAFETY: the ring only touches memory owned by `mem` (Send + Sync), and as the
// single producer it is used by one thread at a time (`&mut self`).
unsafe impl<M: RingMemory> Send for ChangeRing<M> {}

#[verus_verify]
impl<M: RingMemory> ChangeRing<M> {
    pub const MAX_UNREAD: u32 = 1000; // more unread records -> one full rect
    pub const MAX_PENDING_BEFORE_UNION: usize = 200; // more pending rects -> their union

    /// # Safety
    /// At most one `ChangeRing` may exist for the memory at a time (single
    /// producer: the records are written without synchronisation).
    #[verus_spec(r => ensures r.unread_spec() == 0)]
    pub unsafe fn new(mem: Arc<M>, geom: FbGeometry) -> Self {
        Self {
            mem,
            geom,
            unread: 0,
        }
    }

    #[verus_verify(external)]
    fn counter_atomic(&self) -> &AtomicU32 {
        let p = self.mem.buf().as_ptr();
        // SAFETY: the counter is an aligned u32 inside memory kept alive by
        // self.mem; the consumer only reads it.
        unsafe { AtomicU32::from_ptr(ptr::addr_of_mut!((*p).counter)) }
    }

    #[verus_verify(external)]
    pub fn counter(&self) -> u32 {
        self.counter_atomic().load(Ordering::SeqCst)
    }

    #[verus_spec(r => ensures r == self.unread_spec())]
    pub fn unread(&self) -> u32 {
        self.unread
    }

    /// Publishes `pending` and clears it.
    /// `consumer_idle`: the consumer has reset the screen event, i.e.
    /// everything published so far has been read.
    /// Returns the number of records written (0 when pending was empty).
    ///
    /// Verus proves (docs/testing.md §1.1) that every record goes to an index
    /// 1 ..= MAX_CHANGES_BUF-1 (the `requires` of `write_record`), the records
    /// to distinct indices in the order of the contract's rule, and that the
    /// published counter is a valid index (`store_counter`). The `requires`
    /// below are not checked: KI-13, and one framebuffer for all rects.
    #[verus_spec(written =>
        requires
            old(self).unread_spec() as int + Self::MAX_PENDING_BEFORE_UNION <= u32::MAX,
            old(self).unread_spec() as int + old(pending)@.len() <= usize::MAX,
            forall|k: int| 0 <= k < old(pending)@.len()
                ==> (#[trigger] old(pending)@[k]).g() == old(pending)@[0].g(),
        ensures
            final(pending)@.len() == 0,
            written <= Self::MAX_PENDING_BEFORE_UNION,
            written == 0 ==> final(self).unread_spec() == if consumer_idle { 0 } else { old(self).unread_spec() },
    )]
    pub fn publish(&mut self, pending: &mut Dirty, consumer_idle: bool) -> usize {
        if consumer_idle {
            self.unread = 0;
        }
        if pending.is_empty() {
            return 0;
        }
        if self.unread as usize + pending.len() > Self::MAX_UNREAD as usize {
            pending.collapse_to(self.geom.whole());
        } else if pending.len() > Self::MAX_PENDING_BEFORE_UNION {
            let u = match pending.union() {
                Some(u) => u,
                None => unreached(),
            };
            pending.collapse_to(u);
        }

        // winvnc could have written any value into the counter
        let mut c = self.load_counter();
        proof_decl! {
            let ghost start = c;
            // the indices written so far, in order
            let ghost mut written_at: Seq<u32> = Seq::empty();
        }
        let mut k = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant
                k <= pending@.len() <= Self::MAX_PENDING_BEFORE_UNION,
                written_at.len() == k,
                c == idx_after(start, k as nat),
                forall|i: int| 0 <= i < k ==> #[trigger] written_at[i] == idx_after(start, (i + 1) as nat),
                forall|i: int, j: int| 0 <= i < j < k ==> #[trigger] written_at[i] != #[trigger] written_at[j],
            decreases pending@.len() - k
        ))]
        while k < pending.len() {
            let next = next_index(c);
            proof! {
                lemma_in_range(start, (k + 1) as nat);
                assert forall|i: int| 0 <= i < k implies
                    #[trigger] idx_after(start, (i + 1) as nat) != idx_after(start, (k + 1) as nat) by {
                    lemma_distinct(start, (i + 1) as nat, (k + 1) as nat);
                }
                written_at = written_at.push(next);
            }
            self.write_record(next, pending.get(k).rect());
            c = next;
            k += 1;
        }
        proof! { lemma_in_range(start, k as nat); } // k > 0: pending is not empty
        self.store_counter(c);

        let written = pending.len();
        self.unread += written as u32;
        pending.clear();
        written
    }

    /// The counter as winvnc last saw it (any value).
    #[verus_verify(external_body)]
    fn load_counter(&self) -> u32 {
        self.counter_atomic().load(Ordering::Relaxed)
    }

    /// Writes record `index`. The `requires` is what makes the write sound;
    /// Verus checks it at every call.
    #[verus_verify(external_body)]
    #[verus_spec(requires 1 <= index < MAX_CHANGES_BUF)]
    fn write_record(&self, index: u32, r: Rect<Fb>) {
        let rec = ChangesRecord {
            kind: RecordType::Blit as u32,
            rect: AbiRect {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            },
            point: AbiPoint { x: 0, y: 0 },
        };
        let base = self.mem.buf().as_ptr();
        // SAFETY: 1 <= index < MAX_CHANGES_BUF (the `requires`, proved at every
        // call by Verus), inside memory kept alive by self.mem; single
        // producer (see `new`).
        unsafe { ptr::write(ptr::addr_of_mut!((*base).pointrect[index as usize]), rec) };
    }

    /// Publishes the counter, after the records it announces.
    #[verus_verify(external_body)]
    #[verus_spec(requires 1 <= c < MAX_CHANGES_BUF)]
    fn store_counter(&self, c: u32) {
        // The records must be visible before the counter that announces them.
        fence(Ordering::SeqCst);
        self.counter_atomic().store(c, Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }
}

/// The index that follows `counter`: 1 ..= MAX_CHANGES_BUF-1, whatever the
/// counter holds (winvnc could have written any value into it).
#[verus_spec(r => ensures r == spec_next(counter), 1 <= r < MAX_CHANGES_BUF)]
fn next_index(counter: u32) -> u32 {
    // wrapping: u32::MAX + 1 is 0, which is not a valid index either
    let next = counter.wrapping_add(1);
    if (1..MAX_CHANGES_BUF).contains(&next) {
        next
    } else {
        1
    }
}

#[verus_verify(external_body)]
#[verus_spec(requires false)]
fn unreached() -> ! {
    unreachable!("pending is not empty")
}

// Specifications and lemmas: erased from a normal build.
verus! {

impl<M: RingMemory> ChangeRing<M> {
    pub closed spec fn unread_spec(&self) -> u32 {
        self.unread
    }
}

/// The index that follows `c`, for any value of the counter.
pub open spec fn spec_next(c: u32) -> u32 {
    if 1 <= c as int + 1 < MAX_CHANGES_BUF { (c + 1) as u32 } else { 1 }
}

/// The index after `k` steps from `start`.
pub open spec fn idx_after(start: u32, k: nat) -> u32
    decreases k,
{
    if k == 0 { start } else { spec_next(idx_after(start, (k - 1) as nat)) }
}

/// From a valid counter, k steps is ((start-1+k) mod 1999) + 1.
proof fn lemma_closed_form(start: u32, k: nat)
    requires 1 <= start < MAX_CHANGES_BUF,
    ensures idx_after(start, k) as int == (start - 1 + k) % 1999 + 1,
    decreases k,
{
    if k > 0 {
        lemma_closed_form(start, (k - 1) as nat);
    }
}

/// From any start, k >= 1 steps land on 1 ..= 1999, never 0.
proof fn lemma_in_range(start: u32, k: nat)
    requires k >= 1,
    ensures 1 <= idx_after(start, k) < MAX_CHANGES_BUF,
{
}

proof fn lemma_shift(start: u32, k: nat)
    requires k >= 1,
    ensures idx_after(start, k) == idx_after(idx_after(start, 1), (k - 1) as nat),
    decreases k,
{
    if k > 1 {
        lemma_shift(start, (k - 1) as nat);
    }
}

/// Up to 1999 steps from any start visit distinct indices.
proof fn lemma_distinct(start: u32, i: nat, j: nat)
    requires 1 <= i < j <= 1999,
    ensures idx_after(start, i) != idx_after(start, j),
{
    lemma_shift(start, i);
    lemma_shift(start, j);
    lemma_in_range(start, 1);
    lemma_closed_form(idx_after(start, 1), (i - 1) as nat);
    lemma_closed_form(idx_after(start, 1), (j - 1) as nat);
}

} // verus!

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::UnsafeCell;

    /// A ChangesBuf on the heap, standing in for the file mapping.
    pub(crate) struct HeapRing(Box<UnsafeCell<ChangesBuf>>);
    // SAFETY: test-only; accessed by one thread.
    unsafe impl Sync for HeapRing {}
    // SAFETY: the box is valid and aligned for its whole life.
    unsafe impl RingMemory for HeapRing {
        fn buf(&self) -> NonNull<ChangesBuf> {
            NonNull::new(self.0.get()).unwrap()
        }
    }
    impl HeapRing {
        pub(crate) fn new() -> Arc<Self> {
            // SAFETY: all-zero is a valid ChangesBuf.
            let b = unsafe { Box::<UnsafeCell<ChangesBuf>>::new_zeroed().assume_init() };
            let r = Arc::new(HeapRing(b));
            // SAFETY: valid, exclusively owned buffer
            unsafe { (*r.buf().as_ptr()).counter = 1 }; // SharedSession sets 1
            r
        }
        fn rec(&self, i: u32) -> ChangesRecord {
            // SAFETY: i < MAX_CHANGES_BUF in every test; valid buffer
            unsafe { ptr::read(ptr::addr_of!((*self.buf().as_ptr()).pointrect[i as usize])) }
        }
        fn set_counter(&self, c: u32) {
            // SAFETY: valid buffer, single-threaded test
            unsafe { (*self.buf().as_ptr()).counter = c }
        }
    }

    use crate::geometry::{Fb, Rect};

    fn geom() -> FbGeometry {
        FbGeometry::of_area(Rect::new(0, 0, 1920, 1080)).unwrap()
    }
    fn fixture() -> (Arc<HeapRing>, ChangeRing<HeapRing>) {
        let mem = HeapRing::new();
        // SAFETY: test-only; one ring per HeapRing
        let ring = unsafe { ChangeRing::new(Arc::clone(&mem), geom()) };
        (mem, ring)
    }
    fn dirty(rects: impl IntoIterator<Item = Rect<Fb>>) -> Dirty {
        let g = geom();
        let mut d = Dirty::new();
        for r in rects {
            d.mark(g.clip(r).unwrap());
        }
        d
    }
    fn one() -> Dirty {
        dirty([Rect::new(10, 10, 11, 11)])
    }

    #[test]
    fn ring_01_counter_wraps_1999_to_1_and_never_uses_index_0() {
        let (mem, mut ring) = fixture();
        mem.set_counter(1998);
        let mut p = dirty([Rect::new(1, 1, 2, 2), Rect::new(3, 3, 4, 4)]);
        assert_eq!(ring.publish(&mut p, true), 2);
        assert_eq!(ring.counter(), 1);
        assert_eq!(mem.rec(1999).rect.left, 1);
        assert_eq!(mem.rec(1).rect.left, 3);
        assert_eq!(mem.rec(0).kind, 0);
    }

    #[test]
    fn ring_02_index_0_untouched_after_3000_records() {
        let (mem, mut ring) = fixture();
        for _ in 0..3000 {
            ring.publish(&mut one(), true);
        }
        assert_eq!(mem.rec(0), ChangesRecord::default());
        assert!((1..=1999).contains(&ring.counter()));
    }

    #[test]
    fn ring_03_unread_boundary_999_1000_1001_consumer_busy() {
        let (mem, mut ring) = fixture();
        for _ in 0..999 {
            ring.publish(&mut one(), false);
        }
        assert_eq!(ring.unread(), 999);
        ring.publish(&mut one(), false); // 1000: still a 1x1 record
        assert_eq!(mem.rec(ring.counter()).rect.right, 11);
        ring.publish(&mut one(), false); // 1001: collapsed to full screen
        let r = mem.rec(ring.counter()).rect;
        assert_eq!((r.right, r.bottom), (1920, 1080));
    }

    #[test]
    fn ring_03b_consumer_idle_resets_unread() {
        let (_mem, mut ring) = fixture();
        for _ in 0..500 {
            ring.publish(&mut one(), false);
        }
        ring.publish(&mut one(), true);
        assert_eq!(ring.unread(), 1);
    }

    #[test]
    fn ring_04_pending_200_201_union_only_above_200() {
        let (mem, mut ring) = fixture();
        let mut p = dirty((0..200).map(|i| Rect::new(i, 0, i + 1, 1)));
        assert_eq!(ring.publish(&mut p, true), 200);
        let mut q = dirty((0..201).map(|i| Rect::new(i, 5, i + 1, 6)));
        assert_eq!(ring.publish(&mut q, true), 1);
        let r = mem.rec(ring.counter()).rect;
        assert_eq!((r.left, r.right, r.top, r.bottom), (0, 201, 5, 6));
    }

    #[test]
    fn ring_05_record_type_is_blit_with_zero_point() {
        let (mem, mut ring) = fixture();
        ring.publish(&mut one(), true);
        let rec = mem.rec(ring.counter());
        assert_eq!(rec.kind, RecordType::Blit as u32);
        assert_eq!(rec.kind, 12);
        assert_eq!(rec.point, AbiPoint { x: 0, y: 0 });
    }

    #[test]
    fn ring_06_empty_pending_publishes_nothing_and_applies_idle() {
        let (_mem, mut ring) = fixture();
        for _ in 0..3 {
            ring.publish(&mut one(), false);
        }
        assert_eq!(ring.publish(&mut Dirty::new(), true), 0);
        assert_eq!(ring.unread(), 0); // consumer_idle is applied before the empty check
    }

    #[test]
    fn ring_07_any_counter_value_continues_inside_1_to_1999() {
        // The counter lives in shared memory; whatever it holds, the next
        // record goes to a valid index and index 0 stays untouched.
        for (start, expected) in [
            (0, 1),
            (1999, 1),
            (2000, 1),
            (5000, 1),
            (u32::MAX - 1, 1),
            (u32::MAX, 1), // + 1 wraps to 0
        ] {
            let (mem, mut ring) = fixture();
            mem.set_counter(start);
            assert_eq!(ring.publish(&mut one(), true), 1);
            assert_eq!(ring.counter(), expected, "from {start}");
            assert_eq!(mem.rec(expected).rect.left, 10, "from {start}");
            assert_eq!(mem.rec(0), ChangesRecord::default(), "from {start}");
        }
    }
}
