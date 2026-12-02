// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Verus specifications of std functions that `vstd` does not specify
//! (docs/testing.md §1.1). They are trusted: Verus takes them as given. Kani
//! checks them on the types they are used with (§1.2).
//! Erased from a normal build.

use vstd::prelude::*;

verus! {

/// What `std::mem::replace` does (used by `geometry::Dirty`).
pub assume_specification<T>[ core::mem::replace::<T> ](dest: &mut T, src: T) -> (res: T)
    ensures
        *final(dest) == src,
        res == *old(dest),
;

} // verus!
