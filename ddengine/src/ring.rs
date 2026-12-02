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
//! Rules proved by Verus (docs/testing.md §1.1): the first two above, the
//! folding rule, and which record goes to which index, for any counter value
//! and any number of records (`publish`). Verus trusts the four functions
//! that touch the shared memory through raw pointers (`write_at`, `slot`,
//! `store_counter`, `counter_atomic`); Kani proves those, as sequential
//! steps (§1.2, the `proofs` module).

use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering, fence};

use vstd::prelude::*;

use crate::abi::{AbiPoint, AbiRect, ChangesBuf, ChangesRecord, MAX_CHANGES_BUF, RecordType};
use crate::geometry::{Dirty, Fb, Rect};
#[cfg(verus_keep_ghost)]
use crate::geometry::{FbGeometry, Inside, join_all};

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
    pub unsafe fn new(mem: Arc<M>) -> Self {
        Self { mem, unread: 0 }
    }

    /// The counter in the shared memory, as an atomic. Trusted by Verus (it
    /// does not read raw borrows); Kani proves that this is the buffer's
    /// counter, aligned and apart from every record.
    #[verus_verify(external_body)]
    fn counter_atomic(&self) -> &AtomicU32 {
        let p = self.mem.buf().as_ptr();
        // SAFETY: the counter is an aligned u32 inside memory kept alive by
        // self.mem; the consumer only reads it.
        unsafe { AtomicU32::from_ptr(ptr::addr_of_mut!((*p).counter)) }
    }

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
    /// Verus proves (docs/testing.md §1.1), for a ring in any state and any
    /// pending rects, exactly what one call does. With `start` the counter it
    /// found and `writes` / `stores` the calls of `write_record` /
    /// `store_counter` it made (ghost values, erased from the DLL):
    /// - the rects written are `rects_to_write`: the pending rects, or their
    ///   union past MAX_PENDING_BEFORE_UNION, or the whole framebuffer past
    ///   MAX_UNREAD unread records; `written` is their number;
    /// - record k goes to the k+1-th index after `start` by the contract's
    ///   rule, 1 ..= MAX_CHANGES_BUF-1, no two to the same index;
    /// - the counter is stored once, after the records, naming the last one
    ///   (nothing is stored when nothing is written);
    /// - the unread count becomes (0 if `consumer_idle`, else what it was)
    ///   plus `written`, saturating at u32::MAX.
    #[verus_spec(written =>
        with -> out: Ghost<(u32, Seq<(u32, ChangesRecord)>, Seq<u32>)>
        ensures
            final(pending)@.len() == 0,
            final(pending).g() == old(pending).g(),
            ({
                let (start, writes, stores) = out@;
                let unread0 = if consumer_idle { 0u32 } else { old(self).unread_spec() };
                let rects = rects_to_write(old(pending)@, old(pending).g(), unread0);
                &&& written == rects.len()
                &&& written <= Self::MAX_PENDING_BEFORE_UNION
                &&& writes.len() == written
                &&& forall|k: int| 0 <= k < written ==> #[trigger] writes[k]
                        == (idx_after(start, (k + 1) as nat), blit_spec(rects[k]))
                &&& forall|k: int| 0 <= k < written ==> 1 <= (#[trigger] writes[k]).0 < MAX_CHANGES_BUF
                &&& forall|i: int, j: int| 0 <= i < j < written ==> #[trigger] writes[i].0 != #[trigger] writes[j].0
                &&& stores == if written == 0 { Seq::<u32>::empty() } else { seq![idx_after(start, written as nat)] }
                &&& final(self).unread_spec() as int
                        == if unread0 + written > u32::MAX { u32::MAX as int } else { unread0 + written }
            }),
    )]
    pub fn publish(&mut self, pending: &mut Dirty, consumer_idle: bool) -> usize {
        proof_decl! {
            let ghost before: Seq<Inside> = pending@;
            let ghost geom = pending.g();
            // what `out` reports (see the specification)
            let ghost mut start: u32 = 0;
            let ghost mut writes: Seq<(u32, ChangesRecord)> = Seq::empty();
            let ghost mut stores: Seq<u32> = Seq::empty();
        }
        if consumer_idle {
            self.unread = 0;
        }
        let written = if pending.is_empty() {
            0
        } else {
            // unread + pending > MAX_UNREAD, without a sum that could overflow
            if pending.len() > Self::MAX_UNREAD.saturating_sub(self.unread) as usize {
                pending.fold_to_whole();
            } else if pending.len() > Self::MAX_PENDING_BEFORE_UNION {
                pending.fold_to_union();
            }
            proof! {
                let rects = rects_to_write(before, geom, self.unread);
                assert(pending@.len() == rects.len());
                assert forall|k: int| 0 <= k < pending@.len() implies #[trigger] pending@[k].r() == rects[k] by {}
            }

            // winvnc could have written any value into the counter
            let mut c = self.load_counter();
            proof_decl! {
                // the indices written so far, in order
                let ghost mut written_at: Seq<u32> = Seq::empty();
            }
            proof! { start = c; }
            let mut k = 0;
            #[cfg_attr(verus_only, verus_spec(
                invariant
                    k <= pending@.len() <= Self::MAX_PENDING_BEFORE_UNION,
                    written_at.len() == k,
                    c == idx_after(start, k as nat),
                    forall|i: int| 0 <= i < k ==> #[trigger] written_at[i] == idx_after(start, (i + 1) as nat),
                    forall|i: int, j: int| 0 <= i < j < k ==> #[trigger] written_at[i] != #[trigger] written_at[j],
                    writes.len() == k,
                    forall|i: int| 0 <= i < k ==> #[trigger] writes[i] == (written_at[i], blit_spec(pending@[i].r())),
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
                proof_with!(Ghost(writes) => Ghost(writes_after));
                let () = self.write_record(next, pending.get(k).rect());
                proof! { writes = writes_after; }
                c = next;
                k += 1;
            }
            proof! { lemma_in_range(start, k as nat); } // k > 0: pending is not empty
            proof_with!(Ghost(stores) => Ghost(stores_after));
            let () = self.store_counter(c);
            proof! { stores = stores_after; }
            pending.len()
        };
        self.unread = self.unread.saturating_add(written as u32);
        pending.clear();
        proof_with!(|= Ghost((start, writes, stores)));
        written
    }

    /// The counter as winvnc last saw it (any value).
    fn load_counter(&self) -> u32 {
        self.counter_atomic().load(Ordering::Relaxed)
    }

    /// Writes record `index`: the blit of `r` (`blit_record`) at `slot(index)`.
    /// The `requires` is what makes the write sound; Verus checks it at every
    /// call. `log_out` is `log_in` with this write appended: a ghost record
    /// of the writes, which is how `publish` states what it wrote.
    // The `()` at the end carries the ghost output under Verus.
    #[allow(clippy::unused_unit)]
    #[verus_spec(
        with Ghost(log_in): Ghost<Seq<(u32, ChangesRecord)>> -> log_out: Ghost<Seq<(u32, ChangesRecord)>>
        requires 1 <= index < MAX_CHANGES_BUF
        ensures log_out@ == log_in.push((index, blit_spec(r)))
    )]
    fn write_record(&self, index: u32, r: Rect<Fb>) {
        let rec = blit_record(r);
        let p = self.slot(index);
        proof_decl! { let ghost mut log = log_in; }
        // SAFETY: `p` is a valid, aligned place for one record inside memory
        // kept alive by self.mem (`slot`); single producer (see `new`).
        unsafe {
            proof_with!(Ghost(log_in) => Ghost(log_after));
            let () = write_at(p, rec);
            proof! { log = log_after; }
        }
        proof_with!(|= Ghost(log));
        ()
    }

    /// Where record `index` lives in the shared memory. Kani proves that for
    /// 1 <= index < MAX_CHANGES_BUF this is a record-sized, aligned place
    /// inside the buffer, clear of the counter, of slot 0 and of every other slot.
    /// (Trusted by Verus, which does not read raw borrows: what it is told is
    /// that the result is the slot of `index`.)
    #[verus_verify(external_body)]
    #[verus_spec(p => ensures 1 <= index < MAX_CHANGES_BUF ==> is_slot(p) && slot_index(p) == index)]
    fn slot(&self, index: u32) -> *mut ChangesRecord {
        let base = self.mem.buf().as_ptr();
        // SAFETY: only an address is computed, not dereferenced; `base` points
        // to a valid ChangesBuf (`RingMemory`), and the array index is
        // bounds-checked.
        unsafe { ptr::addr_of_mut!((*base).pointrect[index as usize]) }
    }

    /// Publishes the counter, after the records it announces.
    /// `log_out` is `log_in` with this store appended (as for `write_record`).
    #[allow(clippy::unused_unit)]
    #[verus_verify(external_body)]
    #[verus_spec(
        with Ghost(log_in): Ghost<Seq<u32>> -> log_out: Ghost<Seq<u32>>
        requires 1 <= c < MAX_CHANGES_BUF
        ensures log_out@ == log_in.push(c)
    )]
    fn store_counter(&self, c: u32) {
        // The records must be visible before the counter that announces them.
        fence(Ordering::SeqCst);
        self.counter_atomic().store(c, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        proof_with!(|= Ghost::assume_new());
        ()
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

/// Writes one record at `p`. The one raw write of this module: trusted by
/// Verus, proved by Kani (that record, and no other, changes).
///
/// # Safety
/// `p` must be valid and aligned for a write of one `ChangesRecord`, with no
/// other access to it during the call.
#[allow(clippy::unused_unit)]
#[verus_verify(external_body)]
#[verus_spec(
    with Ghost(log_in): Ghost<Seq<(u32, ChangesRecord)>> -> log_out: Ghost<Seq<(u32, ChangesRecord)>>
    requires is_slot(p)
    ensures log_out@ == log_in.push((slot_index(p), rec))
)]
unsafe fn write_at(p: *mut ChangesRecord, rec: ChangesRecord) {
    // SAFETY: the caller's contract
    unsafe { ptr::write(p, rec) };
    proof_with!(|= Ghost::assume_new());
    ()
}

/// The record that announces `r` (a plain blit).
#[verus_spec(rec => ensures rec == blit_spec(r))]
fn blit_record(r: Rect<Fb>) -> ChangesRecord {
    ChangesRecord {
        kind: RecordType::Blit as u32,
        rect: AbiRect {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        },
        point: AbiPoint { x: 0, y: 0 },
    }
}

// Specifications and lemmas: erased from a normal build.
verus! {

impl<M: RingMemory> ChangeRing<M> {
    pub closed spec fn unread_spec(&self) -> u32 {
        self.unread
    }
}

/// The rects one call of `publish` writes, given the pending rects of
/// framebuffer `g` and the unread count after `consumer_idle` is applied.
pub open spec fn rects_to_write(p: Seq<Inside>, g: FbGeometry, unread: u32) -> Seq<Rect<Fb>> {
    let room: int = if unread >= 1000 { 0 } else { 1000 - unread };
    if p.len() == 0 {
        Seq::empty()
    } else if p.len() > room {
        seq![g.bounds_spec()]
    } else if p.len() > 200 {
        seq![join_all(p)]
    } else {
        p.map_values(|i: Inside| i.r())
    }
}

/// `p` is the place of a record 1 ..= MAX_CHANGES_BUF-1 of a ring's buffer,
/// and which one. Not defined to Verus: `slot` says so of its result (proved
/// by Kani), and `write_at` requires it.
pub uninterp spec fn is_slot(p: *mut ChangesRecord) -> bool;
pub uninterp spec fn slot_index(p: *mut ChangesRecord) -> u32;

/// What `blit_record` returns.
pub open spec fn blit_spec(r: Rect<Fb>) -> ChangesRecord {
    ChangesRecord {
        kind: RecordType::Blit as u32,
        rect: AbiRect { left: r.left, top: r.top, right: r.right, bottom: r.bottom },
        point: AbiPoint { x: 0, y: 0 },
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

    use crate::geometry::{Fb, FbGeometry, Rect};

    fn geom() -> FbGeometry {
        FbGeometry::of_area(Rect::new(0, 0, 1920, 1080)).unwrap()
    }
    fn fixture() -> (Arc<HeapRing>, ChangeRing<HeapRing>) {
        let mem = HeapRing::new();
        // SAFETY: test-only; one ring per HeapRing
        let ring = unsafe { ChangeRing::new(Arc::clone(&mem)) };
        (mem, ring)
    }
    fn dirty(rects: impl IntoIterator<Item = Rect<Fb>>) -> Dirty {
        let g = geom();
        let mut d = Dirty::new(g);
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
        assert_eq!(ring.publish(&mut Dirty::new(geom()), true), 0);
        assert_eq!(ring.unread(), 0); // consumer_idle is applied before the empty check
    }

    #[test]
    fn ring_08_the_unread_count_saturates_instead_of_wrapping() {
        // Before, the count overflowed at u32::MAX (a panic with overflow
        // checks, a wrap to 0 without).
        let (mem, mut ring) = fixture();
        ring.unread = u32::MAX - 1;
        assert_eq!(ring.publish(&mut one(), false), 1);
        assert_eq!(ring.unread(), u32::MAX);
        let r = mem.rec(ring.counter()).rect;
        assert_eq!((r.right, r.bottom), (1920, 1080)); // folded: too many unread
        ring.publish(&mut one(), false);
        assert_eq!(ring.unread(), u32::MAX);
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

/// Kani proofs (docs/testing.md §1.2) of what Verus trusts in this module:
/// the bodies of `write_at`, `slot`, `store_counter` and `counter_atomic`.
/// Each assumes exactly the `requires` Verus proves at the call.
#[cfg(kani)]
mod proofs {
    use super::*;
    use std::cell::UnsafeCell;

    const ZERO: ChangesRecord = ChangesRecord {
        kind: 0,
        rect: AbiRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        point: AbiPoint { x: 0, y: 0 },
    };

    /// The ChangesBuf the proofs write into. A static, not a heap
    /// allocation: the model checker then sees one fixed object.
    struct SyncBuf(UnsafeCell<ChangesBuf>);
    // SAFETY: proof-only; used by one thread.
    unsafe impl Sync for SyncBuf {}
    static BUF: SyncBuf = SyncBuf(UnsafeCell::new(ChangesBuf {
        counter: 1,
        pointrect: [ZERO; MAX_CHANGES_BUF as usize],
    }));

    struct StaticRing;
    // SAFETY: a static is valid and aligned for the whole run.
    unsafe impl RingMemory for StaticRing {
        fn buf(&self) -> NonNull<ChangesBuf> {
            NonNull::new(BUF.0.get()).unwrap()
        }
    }

    fn ring() -> ChangeRing<StaticRing> {
        // SAFETY: the only ring for this memory
        unsafe { ChangeRing::new(Arc::new(StaticRing)) }
    }
    /// An index as `write_record` requires it.
    fn any_valid_index() -> u32 {
        let index: u32 = kani::any();
        kani::assume(1 <= index && index < MAX_CHANGES_BUF);
        index
    }

    /// For any valid index, `slot` is record-sized and aligned, inside the
    /// buffer, after the counter and slot 0, and apart from every other slot.
    /// With `ptr::write` writing exactly one record there, a write to record
    /// `index` changes nothing else in the buffer.
    #[kani::proof]
    fn a_slot_is_its_own_record_inside_the_buffer() {
        let ring = ring();
        let index = any_valid_index();
        let other: u32 = kani::any();
        kani::assume(other < MAX_CHANGES_BUF && other != index);

        let base = BUF.0.get() as usize;
        let size = size_of::<ChangesRecord>();
        let first = base + std::mem::offset_of!(ChangesBuf, pointrect);
        let at = ring.slot(index) as usize;
        assert!(at == first + index as usize * size);
        assert!(at % align_of::<ChangesRecord>() == 0);
        assert!(first + size <= at); // past the counter and slot 0
        assert!(at + size <= base + size_of::<ChangesBuf>());
        let o = ring.slot(other) as usize;
        assert!(at + size <= o || o + size <= at);
    }

    /// `counter_atomic` is the buffer's counter: at the start of the buffer,
    /// aligned for an atomic, and ending before the first record.
    #[kani::proof]
    fn the_atomic_is_the_counter_of_the_buffer() {
        let ring = ring();
        let base = BUF.0.get() as usize;
        let at = ring.counter_atomic() as *const AtomicU32 as usize;
        assert!(at == base + std::mem::offset_of!(ChangesBuf, counter));
        assert!(at % align_of::<AtomicU32>() == 0);
        assert!(at + size_of::<AtomicU32>() <= base + std::mem::offset_of!(ChangesBuf, pointrect));
    }

    fn any_record() -> ChangesRecord {
        ChangesRecord {
            kind: kani::any(),
            rect: AbiRect {
                left: kani::any(),
                top: kani::any(),
                right: kani::any(),
                bottom: kani::any(),
            },
            point: AbiPoint {
                x: kani::any(),
                y: kani::any(),
            },
        }
    }

    /// `write_at`, the one raw write: at a valid place for a record, it puts
    /// exactly the record it is given there and changes no neighbour. Any
    /// record, any contents before, any of three adjacent places.
    #[kani::proof]
    fn write_at_writes_that_record_and_no_other() {
        let mut recs = [any_record(), any_record(), any_record()];
        let before = recs;
        let (k, other): (usize, usize) = (kani::any(), kani::any());
        kani::assume(k < 3 && other < 3 && other != k);
        let rec = any_record();
        // SAFETY: a place inside `recs`, which nothing else uses
        unsafe { write_at(ptr::addr_of_mut!(recs[k]), rec) };
        assert!(recs[k] == rec);
        assert!(recs[other] == before[other]);
    }

    /// `write_record` on the real buffer, under its `requires`: the write is
    /// valid (in bounds, aligned, to live memory).
    #[kani::proof]
    fn write_record_is_a_valid_write() {
        let ring = ring();
        let r = Rect::<Fb>::new(kani::any(), kani::any(), kani::any(), kani::any());
        ring.write_record(any_valid_index(), r);
    }

    /// `store_counter` and `load_counter`, under `store_counter`'s `requires`:
    /// valid accesses, and the counter reads back as stored (one thread).
    #[kani::proof]
    fn the_counter_reads_back_as_stored() {
        let ring = ring();
        let c = any_valid_index();
        ring.store_counter(c);
        assert!(ring.load_counter() == c);
    }
}
