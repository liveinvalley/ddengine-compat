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

use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering, fence};

use crate::abi::{AbiPoint, AbiRect, ChangesBuf, ChangesRecord, MAX_CHANGES_BUF, RecordType};
use crate::geometry::{Dirty, FbGeometry};

/// Memory that holds the `ChangesBuf` shared with winvnc.
///
/// # Safety
/// `buf()` must return a pointer to a valid, 4-byte aligned `ChangesBuf` that
/// stays valid for as long as the implementor is alive.
pub unsafe trait RingMemory: Send + Sync {
    fn buf(&self) -> NonNull<ChangesBuf>;
}

pub struct ChangeRing<M: RingMemory> {
    mem: Arc<M>,
    geom: FbGeometry,
    unread: u32, // records published since the consumer last reset the event
}

// SAFETY: the ring only touches memory owned by `mem` (Send + Sync), and as the
// single producer it is used by one thread at a time (`&mut self`).
unsafe impl<M: RingMemory> Send for ChangeRing<M> {}

impl<M: RingMemory> ChangeRing<M> {
    pub const MAX_UNREAD: u32 = 1000; // more unread records -> one full rect
    pub const MAX_PENDING_BEFORE_UNION: usize = 200; // more pending rects -> their union

    /// # Safety
    /// At most one `ChangeRing` may exist for the memory at a time (single
    /// producer: the records are written without synchronisation).
    pub unsafe fn new(mem: Arc<M>, geom: FbGeometry) -> Self {
        Self {
            mem,
            geom,
            unread: 0,
        }
    }

    fn counter_atomic(&self) -> &AtomicU32 {
        let p = self.mem.buf().as_ptr();
        // SAFETY: the counter is an aligned u32 inside memory kept alive by
        // self.mem; the consumer only reads it.
        unsafe { AtomicU32::from_ptr(ptr::addr_of_mut!((*p).counter)) }
    }

    pub fn counter(&self) -> u32 {
        self.counter_atomic().load(Ordering::SeqCst)
    }

    pub fn unread(&self) -> u32 {
        self.unread
    }

    /// Publishes `pending` and clears it.
    /// `consumer_idle`: the consumer has reset the screen event, i.e.
    /// everything published so far has been read.
    /// Returns the number of records written (0 when pending was empty).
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
            let u = pending.union().expect("pending is not empty");
            pending.collapse_to(u);
        }

        let base = self.mem.buf().as_ptr();
        let mut c = self.counter_atomic().load(Ordering::Relaxed);
        for r in pending.iter().map(|i| i.rect()) {
            let next = next_index(c);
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
            // SAFETY: 1 <= next < MAX_CHANGES_BUF (`next_index`), inside memory
            // kept alive by self.mem; single producer (see `new`).
            unsafe { ptr::write(ptr::addr_of_mut!((*base).pointrect[next as usize]), rec) };
            c = next;
        }
        // The records must be visible before the counter that announces them.
        fence(Ordering::SeqCst);
        self.counter_atomic().store(c, Ordering::SeqCst);
        fence(Ordering::SeqCst);

        let written = pending.len();
        self.unread += written as u32;
        pending.clear();
        written
    }
}

/// The index that follows `counter`: 1 ..= MAX_CHANGES_BUF-1, whatever the
/// counter holds (winvnc could have written any value into it).
fn next_index(counter: u32) -> u32 {
    // wrapping: u32::MAX + 1 is 0, which is not a valid index either
    let next = counter.wrapping_add(1);
    if (1..MAX_CHANGES_BUF).contains(&next) {
        next
    } else {
        1
    }
}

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

/// Proofs for `cargo kani` (docs/testing.md): each holds for every input, not
/// only for the values the unit tests picked.
#[cfg(kani)]
mod proofs {
    use super::*;
    use crate::geometry::{Fb, Rect};
    use std::cell::UnsafeCell;

    pub(super) const ZERO: ChangesRecord = ChangesRecord {
        kind: 0,
        rect: AbiRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        point: AbiPoint { x: 0, y: 0 },
    };

    /// The ChangesBuf the proofs publish into. A static, not a heap
    /// allocation as in the unit tests: the model checker then sees an array
    /// of records instead of 56004 bytes (with a heap buffer the proof did not
    /// finish in five minutes). For the same reason the proofs copy a record
    /// out of the buffer before they compare it: comparing through a
    /// reference into the buffer reads it byte by byte (100 seconds and
    /// 2.5 GB instead of 13 seconds and 0.4 GB for the first proof below).
    pub(super) struct SyncBuf(pub(super) UnsafeCell<ChangesBuf>);
    // SAFETY: proof-only; used by one thread.
    unsafe impl Sync for SyncBuf {}
    pub(super) static BUF: SyncBuf = SyncBuf(UnsafeCell::new(ChangesBuf {
        counter: 1,
        pointrect: [ZERO; MAX_CHANGES_BUF as usize],
    }));

    pub(super) struct StaticRing;
    // SAFETY: a static is valid and aligned for the whole run.
    unsafe impl RingMemory for StaticRing {
        fn buf(&self) -> NonNull<ChangesBuf> {
            NonNull::new(BUF.0.get()).unwrap()
        }
    }

    /// The producer rule as the contract specification states it (§4.2), for
    /// a valid counter.
    pub(super) fn spec_next(counter: u32) -> u32 {
        if counter + 1 >= MAX_CHANGES_BUF {
            1
        } else {
            counter + 1
        }
    }
    pub(super) fn blit(r: Rect<Fb>) -> ChangesRecord {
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
    /// `publish` itself, writing two records into a real `ChangesBuf`, for any
    /// counter value found in the shared memory, on a new ring:
    /// - the index of every write is in range (the indexing cannot panic),
    /// - index 0 is not written,
    /// - the published counter is one winvnc accepts,
    /// - from a valid counter, the two records are where the specification's
    ///   rule puts them (1999 wraps to 1) and the counter names the last one.
    ///
    /// `wide_proofs` below says more; this one needs nothing but Kani
    /// (docs/testing.md).
    #[kani::proof]
    #[kani::unwind(3)]
    fn publish_puts_two_records_where_the_contract_says_for_any_counter() {
        let start: u32 = kani::any();
        // SAFETY: nothing else uses the buffer yet
        unsafe { (*BUF.0.get()).counter = start };
        let geom = FbGeometry::of_area(Rect::new(0, 0, 1920, 1080)).unwrap();
        // SAFETY: the only ring for this memory
        let mut ring = unsafe { ChangeRing::new(Arc::new(StaticRing), geom) };
        let first = geom.clip(Rect::new(1, 2, 3, 4)).unwrap();
        let last = geom.clip(Rect::new(5, 6, 7, 8)).unwrap();
        let mut pending = Dirty::new();
        pending.mark(first);
        pending.mark(last);

        assert_eq!(ring.publish(&mut pending, kani::any()), 2);
        assert_eq!(ring.unread(), 2);

        let end = ring.counter();
        assert!((1..MAX_CHANGES_BUF).contains(&end));
        // SAFETY: nothing else is using the buffer now
        let buf = unsafe { &*BUF.0.get() };
        // records are copied out before they are compared (see `BUF`)
        let at_zero = buf.pointrect[0];
        assert_eq!(at_zero, ZERO);
        let at_end = buf.pointrect[end as usize];
        assert_eq!(at_end, blit(last.rect()));
        if (1..MAX_CHANGES_BUF).contains(&start) {
            let mid = spec_next(start);
            assert_eq!(end, spec_next(mid));
            let at_mid = buf.pointrect[mid as usize];
            assert_eq!(at_mid, blit(first.rect()));
        }
    }

    /// What the `ptr::write` in `publish` relies on: for any counter value the
    /// next index is a valid one, never 0, and a valid counter advances by one
    /// (1999 wraps to 1).
    #[kani::proof]
    fn the_next_index_is_valid_for_any_counter() {
        let c: u32 = kani::any();
        let next = next_index(c);
        assert!((1..MAX_CHANGES_BUF).contains(&next));
        if (1..MAX_CHANGES_BUF - 1).contains(&c) {
            assert_eq!(next, c + 1);
        } else {
            assert_eq!(next, 1);
        }
    }
}

/// Proofs of `publish` on a ring in any state, for any pending rects. They
/// need CBMC's array theory (`--arrays-uf-always`): without it the 2000
/// records of the buffer are copied bit by bit at every step and the proofs
/// do not finish in five minutes. Hence the feature `proofs-extra` and a
/// command of their own (docs/testing.md).
#[cfg(all(kani, feature = "proofs-extra"))]
mod wide_proofs {
    use super::proofs::{BUF, StaticRing, ZERO, blit, spec_next};
    use super::*;
    use crate::geometry::{Desktop, Inside, Rect};

    /// Where the record after `counter` goes: the specification's rule for a
    /// valid counter; from any other value the ring starts again at 1.
    fn index_after(counter: u32) -> u32 {
        if (1..MAX_CHANGES_BUF).contains(&counter) {
            spec_next(counter)
        } else {
            1
        }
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
    /// Any framebuffer whose desktop coordinates lie within -32768 ..= 32767.
    fn any_geometry() -> FbGeometry {
        let (l, t, r, b): (i16, i16, i16, i16) = kani::any();
        let g = FbGeometry::of_area(Rect::<Desktop>::new(l as i32, t as i32, r as i32, b as i32));
        kani::assume(g.is_some());
        g.unwrap()
    }
    /// Any rect a `Dirty` can hold for this framebuffer.
    fn any_inside(g: &FbGeometry) -> Inside {
        let i = g.clip(Rect::new(
            kani::any(),
            kani::any(),
            kani::any(),
            kani::any(),
        ));
        kani::assume(i.is_some());
        i.unwrap()
    }

    /// One call of `publish` on a ring in any state, and what was there before.
    struct Call {
        ring: ChangeRing<StaticRing>,
        /// the counter found in the shared memory: any value
        start: u32,
        /// the unread count the call works with (0 when the consumer is idle)
        unread: u32,
        /// any slot of the buffer, and the record it held before the call
        slot: usize,
        held: ChangesRecord,
        written: usize,
    }

    /// Calls `publish` once on a ring in any state: any counter in the shared
    /// memory, any unread count below u32::MAX, the consumer idle or not, and
    /// any record in one slot (any slot) of the buffer.
    fn publish_from_any_state(geom: FbGeometry, pending: &mut Dirty) -> Call {
        let (start, unread, idle): (u32, u32, bool) = kani::any();
        let slot: usize = kani::any();
        kani::assume(slot < MAX_CHANGES_BUF as usize);
        let held = any_record();
        // SAFETY: nothing else uses the buffer yet
        unsafe {
            let b = BUF.0.get();
            (*b).counter = start;
            (*b).pointrect[slot] = held;
        }
        // SAFETY: the only ring for this memory
        let mut ring = unsafe { ChangeRing::new(Arc::new(StaticRing), geom) };
        ring.unread = unread;
        let unread = if idle { 0 } else { unread };
        // Without this bound `publish` overflows when it adds to the unread
        // count (docs/known-issues.md, KI-13).
        kani::assume(unread < u32::MAX);
        let written = ring.publish(pending, idle);
        assert!(pending.is_empty());
        Call {
            ring,
            start,
            unread,
            slot,
            held,
            written,
        }
    }

    impl Call {
        /// Would `n` more records take the unread count past MAX_UNREAD?
        fn overflows_with(&self, n: u64) -> bool {
            self.unread as u64 + n > 1000
        }

        /// Checks that the call wrote exactly `first` (when any) and `last`:
        /// - `publish` returned their number and added it to the unread count,
        /// - they are where the specification's rule puts them after the
        ///   counter (1999 wraps to 1; from an invalid counter, at 1),
        /// - the published counter names the last one and is 1 ..= 1999,
        /// - every other slot of the buffer holds what it held before, and
        ///   slot 0 is one of those.
        fn wrote(&self, first: Option<ChangesRecord>, last: ChangesRecord) {
            let after_start = index_after(self.start);
            let (first_at, last_at) = match first {
                Some(_) => (Some(after_start), index_after(after_start)),
                None => (None, after_start),
            };
            assert_eq!(self.written, if first.is_some() { 2 } else { 1 });
            assert_eq!(self.ring.unread(), self.unread + self.written as u32);

            let end = self.ring.counter();
            assert!((1..MAX_CHANGES_BUF).contains(&end));
            assert_eq!(end, last_at);

            // SAFETY: nothing else is using the buffer now
            let buf = unsafe { &*BUF.0.get() };
            // copied out before it is compared (see `BUF`)
            let now = buf.pointrect[self.slot];
            let expected = if self.slot == last_at as usize {
                last
            } else if first_at == Some(self.slot as u32) {
                first.unwrap()
            } else {
                self.held
            };
            assert_eq!(now, expected);
            let at_zero = buf.pointrect[0];
            assert_eq!(at_zero, if self.slot == 0 { self.held } else { ZERO });

            // the cases the checks above are about do occur
            kani::cover!(self.slot == last_at as usize);
            kani::cover!(first_at == Some(self.slot as u32));
            kani::cover!(self.slot == 0);
            kani::cover!(self.start == MAX_CHANGES_BUF - 1 && self.slot == 1);
            kani::cover!(self.start == u32::MAX);
        }
    }

    /// `publish` with one pending rect, on a ring in any state and for any
    /// rect of any framebuffer: up to 999 unread records it writes that rect,
    /// from 1000 on one record covering the whole framebuffer. What "writes"
    /// means is in `Call::wrote`.
    #[kani::proof]
    #[kani::unwind(2)]
    fn publish_of_one_rect_from_any_state() {
        let geom = any_geometry();
        let a = any_inside(&geom);
        let mut pending = Dirty::new();
        pending.mark(a);
        let call = publish_from_any_state(geom, &mut pending);
        if call.overflows_with(1) {
            call.wrote(None, blit(geom.bounds()));
        } else {
            call.wrote(None, blit(a.rect()));
        }
        kani::cover!(call.unread == 999);
        kani::cover!(call.unread == 1000);
    }

    /// `publish` with two pending rects, on a ring in any state and for any
    /// two rects of any framebuffer: up to 998 unread records it writes the
    /// two records in order, from 999 on one record covering the whole
    /// framebuffer.
    #[kani::proof]
    #[kani::unwind(3)]
    fn publish_of_two_rects_from_any_state() {
        let geom = any_geometry();
        let (a, b) = (any_inside(&geom), any_inside(&geom));
        let mut pending = Dirty::new();
        pending.mark(a);
        pending.mark(b);
        let call = publish_from_any_state(geom, &mut pending);
        if call.overflows_with(2) {
            call.wrote(None, blit(geom.bounds()));
        } else {
            call.wrote(Some(blit(a.rect())), blit(b.rect()));
        }
        kani::cover!(call.unread == 998);
        kani::cover!(call.unread == 999);
    }
}
