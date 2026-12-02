// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! A span of raw memory together with its length.
//!
//! The memory shared with winvnc comes from Windows as a bare address
//! (`MapViewOfFile`). `Region` pairs that address with the length that was
//! checked for it, so that everything done to the memory afterwards can be
//! checked against the length here, in portable code:
//! - `Region::new` is the one place that trusts the address and the length
//!   (its safety contract; in the DLL, `win::shared::MappedView::map`).
//! - Every other function is safe to call with any arguments: what does not
//!   fit is refused (`None` / `false`), nothing is written outside the region.
//!
//! No Rust reference to the memory is ever made (winvnc and GDI touch the
//! same bytes); all access is by raw copies.
//!
//! Verus does not read raw pointers, so this module is outside its proofs;
//! Kani proves it instead (docs/testing.md §1.2, the `proofs` module).

use std::ptr::{self, NonNull};

use crate::abi::ChangesBuf;

/// `len` bytes of memory from `base`.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    base: NonNull<u8>,
    len: usize,
}

impl Region {
    /// # Safety
    /// `base` must be valid for reads and writes of `len` bytes for as long
    /// as this value, a copy of it, or a pointer obtained from it is used.
    pub unsafe fn new(base: NonNull<u8>, len: usize) -> Self {
        Self { base, len }
    }

    pub fn base(&self) -> NonNull<u8> {
        self.base
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Fills the region with zeros.
    pub fn zero(&self) {
        // SAFETY: valid for writes of `len` bytes (`new`)
        unsafe { ptr::write_bytes(self.base.as_ptr(), 0, self.len) };
    }

    /// The region seen as a `ChangesBuf`; `None` when it is shorter than one
    /// or not aligned for one.
    pub fn as_changes_buf(&self) -> Option<NonNull<ChangesBuf>> {
        let aligned = (self.base.as_ptr() as usize).is_multiple_of(align_of::<ChangesBuf>());
        if self.len < size_of::<ChangesBuf>() || !aligned {
            return None;
        }
        Some(self.base.cast())
    }

    /// Makes the region the `ChangesBuf` winvnc expects to find: all zero,
    /// with the counter at 1 (the consumer starts there). `None`, with
    /// nothing written, when `as_changes_buf` is.
    pub fn init_changes_buf(&self) -> Option<NonNull<ChangesBuf>> {
        let buf = self.as_changes_buf()?;
        self.zero();
        // SAFETY: `buf` is valid and aligned for a ChangesBuf (`as_changes_buf`)
        unsafe { ptr::addr_of_mut!((*buf.as_ptr()).counter).write(1) };
        Some(buf)
    }

    /// Copies `src` to the bytes `at ..` of the region. Returns false, and
    /// copies nothing, when that does not lie inside the region.
    #[must_use]
    pub fn write(&self, at: usize, src: &[u8]) -> bool {
        match at.checked_add(src.len()) {
            Some(end) if end <= self.len => {
                // SAFETY: at + src.len() <= len, so the destination lies in
                // the region (`new`); `src` is a Rust slice, and no Rust
                // reference to the region exists, so the two do not overlap.
                unsafe {
                    ptr::copy_nonoverlapping(src.as_ptr(), self.base.as_ptr().add(at), src.len())
                };
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::UnsafeCell;

    #[test]
    fn rg_01_write_copies_inside_and_refuses_outside() {
        let mem = UnsafeCell::new([0u8; 8]);
        // SAFETY: 6 of the 8 bytes of `mem`, which outlives the region
        let r = unsafe { Region::new(NonNull::new(mem.get().cast()).unwrap(), 6) };
        assert!(r.write(2, &[1, 2, 3]));
        assert!(r.write(6, &[])); // nothing, at the end
        assert!(!r.write(4, &[9, 9, 9])); // one byte too far
        assert!(!r.write(usize::MAX, &[9]));
        // SAFETY: the test owns `mem`
        assert_eq!(unsafe { *mem.get() }, [0, 0, 1, 2, 3, 0, 0, 0]);
    }

    #[test]
    fn rg_02_a_changes_buf_needs_the_length_and_the_alignment() {
        let mem = Box::new(UnsafeCell::new(
            [0xFFFF_FFFFu32; size_of::<ChangesBuf>() / 4 + 1],
        ));
        let base = NonNull::new(mem.get().cast::<u8>()).unwrap();
        let n = size_of::<ChangesBuf>();
        // SAFETY: within `mem`, which outlives the regions
        unsafe {
            assert!(Region::new(base, n - 1).init_changes_buf().is_none());
            assert!(Region::new(base.add(1), n).init_changes_buf().is_none());
            let buf = Region::new(base, n).init_changes_buf().unwrap();
            assert_eq!((*buf.as_ptr()).counter, 1);
            assert_eq!((*buf.as_ptr()).pointrect[1999], Default::default());
        }
    }
}

/// Kani proofs (docs/testing.md §1.2): this module is unsafe code that Verus
/// does not read. Each holds for every value of the inputs named.
#[cfg(kani)]
mod proofs {
    use super::*;
    use std::cell::UnsafeCell;

    struct Mem<T>(UnsafeCell<T>);
    // SAFETY: proof-only; used by one thread.
    unsafe impl<T> Sync for Mem<T> {}

    /// A little more than one ChangesBuf, aligned for it.
    const WORDS: usize = size_of::<ChangesBuf>() / 4 + 1;
    static BIG: Mem<[u32; WORDS]> = Mem(UnsafeCell::new([0xFFFF_FFFF; WORDS]));
    fn big() -> NonNull<u8> {
        NonNull::new(BIG.0.get().cast()).unwrap()
    }

    /// `as_changes_buf` is `Some` exactly when the region is long enough and
    /// aligned, for any start within a word and any length; the buffer then
    /// starts at the region's base and ends inside the region.
    #[kani::proof]
    fn a_changes_buf_is_given_only_when_it_fits_and_is_aligned() {
        let off: usize = kani::any();
        let len: usize = kani::any();
        kani::assume(off < 4 && len <= WORDS * 4 - off);
        // SAFETY: `len` bytes from `off`, inside BIG
        let r = unsafe { Region::new(big().add(off), len) };
        let buf = r.as_changes_buf();
        assert!(buf.is_some() == (len >= size_of::<ChangesBuf>() && off == 0));
        if let Some(buf) = buf {
            let at = buf.as_ptr() as usize;
            assert!(at == r.base().as_ptr() as usize);
            assert!(at % align_of::<ChangesBuf>() == 0);
            assert!(at + size_of::<ChangesBuf>() <= at + r.len());
        }
    }

    /// `init_changes_buf` on a region of one ChangesBuf or a few bytes more:
    /// every write is valid, the counter is 1, and the first and the last
    /// record are zero. (About a minute: the solver follows the zero fill of
    /// 56 KB. With the length fixed instead, CBMC 6.11 crashes on it.)
    #[kani::proof]
    fn init_makes_the_buffer_winvnc_expects() {
        let len: usize = kani::any();
        kani::assume(size_of::<ChangesBuf>() <= len && len <= WORDS * 4);
        // SAFETY: `len` bytes of BIG
        let r = unsafe { Region::new(big(), len) };
        let buf = r.init_changes_buf().unwrap();
        // SAFETY: valid for a ChangesBuf, and nothing else uses BIG
        let (counter, first, last) = unsafe {
            let p = buf.as_ptr();
            ((*p).counter, (*p).pointrect[0], (*p).pointrect[1999])
        };
        assert!(counter == 1);
        assert!(first == Default::default() && last == Default::default());
    }

    /// `zero` and `write` on a small region inside a larger array, for any
    /// length, offset and source: `write` returns true exactly when the
    /// bytes fit; then exactly those bytes hold the source; nothing outside
    /// the region changes in either case, and `zero` zeroes all of it.
    #[kani::proof]
    fn zero_and_write_stay_inside_the_region() {
        const N: usize = 16;
        let mem = UnsafeCell::new([0xEEu8; N + 4]);
        let len: usize = kani::any();
        kani::assume(len <= N);
        // SAFETY: the first `len` bytes of `mem`, which outlives the region
        let r = unsafe { Region::new(NonNull::new(mem.get().cast()).unwrap(), len) };
        let i: usize = kani::any();
        kani::assume(i < N + 4);
        // SAFETY: the proof owns `mem` and reads it between the calls
        let read = || unsafe { (*mem.get())[i] };

        r.zero();
        assert!(read() == if i < len { 0 } else { 0xEE });

        let src: [u8; 4] = kani::any();
        let (n, at): (usize, usize) = (kani::any(), kani::any());
        kani::assume(n <= 4);
        let fits = at <= len && n <= len - at;
        assert!(r.write(at, &src[..n]) == fits);
        let expected = if fits && at <= i && i < at + n {
            src[i - at]
        } else if i < len {
            0
        } else {
            0xEE
        };
        assert!(read() == expected);
    }
}
