// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Rectangles and pixel-row helpers.
//!
//! Rules held by types:
//! - Three coordinate systems are in play (desktop, framebuffer, local to one
//!   output). The system is part of the type: `Rect<Desktop>`, `Rect<Fb>`,
//!   `Rect<Local>`. Passing one where another is expected is a compile error,
//!   and the conversions exist only as named functions.
//! - `Inside` is a non-empty framebuffer rect that is known to lie inside the
//!   framebuffer. Only `FbGeometry::clip` / `whole` can make one, so the pixel
//!   helpers take `&Inside` and need no range checks of their own.
//! - `Dirty` is the list of rects to publish for one framebuffer; it only
//!   accepts `Inside`, so an empty or out-of-range rect can never reach the
//!   change ring.
//! - `FbGeometry` is only constructible for an area within the coordinate
//!   range whose framebuffer fits in memory (`of_area` checks both).
//! - Framebuffer-sized buffers take the geometry (inside `Inside`) instead of
//!   a stride, so the stride can never disagree with the layout.
//!
//! Rules proved by Verus (docs/testing.md §1.1): the three type invariants
//! (`FbGeometry`, `Inside`, `Dirty`), that every row of an `Inside` lies inside
//! a framebuffer-sized buffer, and that the functions the Windows modules call
//! accept any input: none of them has a `requires`.
//!
//! Buffers are 32bpp, top-down. This module has no unsafe code.

#![forbid(unsafe_code)]

use std::fmt;
use std::marker::PhantomData;

use vstd::prelude::*;

mod sealed {
    use vstd::prelude::*;
    #[verus_verify]
    pub trait Sealed {}
}

/// A coordinate system. Sealed: only the three markers below implement it.
#[verus_verify]
pub trait Space: sealed::Sealed + Copy + Eq + fmt::Debug {}

/// Desktop (virtual screen) coordinates, as returned by Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {}
/// Framebuffer coordinates: relative to the top-left corner of the captured area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fb {}
/// Coordinates local to one output (monitor), as DXGI reports dirty / move rects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Local {}

impl sealed::Sealed for Desktop {}
impl sealed::Sealed for Fb {}
impl sealed::Sealed for Local {}
impl Space for Desktop {}
impl Space for Fb {}
impl Space for Local {}

/// A rectangle in the coordinate system `S` (right / bottom exclusive).
#[verus_verify]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Rect<S: Space> {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    /// Public only so that Verus can see every field (a struct with a private
    /// field is opaque to it outside this module). `Rect::new` is public and
    /// generic anyway, so this grants nothing new.
    pub _space: PhantomData<S>,
}

impl<S: Space> fmt::Debug for Rect<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "({},{})-({},{})",
            self.left, self.top, self.right, self.bottom
        )
    }
}

#[verus_verify]
impl<S: Space> Rect<S> {
    #[verus_spec(r =>
        ensures r.left == left && r.top == top && r.right == right && r.bottom == bottom
    )]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
            _space: PhantomData,
        }
    }
    #[verus_spec(r => ensures r == self.empty())]
    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
    /// right - left; wraps when that does not fit in i32 (only for a rect
    /// from outside, e.g. one Windows reported; never for an `Inside`).
    #[verus_spec(r =>
        ensures fits_i32(self.right - self.left) ==> r == self.right - self.left
    )]
    pub fn width(&self) -> i32 {
        self.right.wrapping_sub(self.left)
    }
    /// bottom - top; wraps like `width`.
    #[verus_spec(r =>
        ensures fits_i32(self.bottom - self.top) ==> r == self.bottom - self.top
    )]
    pub fn height(&self) -> i32 {
        self.bottom.wrapping_sub(self.top)
    }
    /// Intersection; `None` when empty (touching rects do not intersect).
    #[verus_spec(o =>
        ensures
            o == if self.meet(*other).empty() { None } else { Some(self.meet(*other)) }
    )]
    pub fn intersect(&self, other: &Rect<S>) -> Option<Rect<S>> {
        let r = Rect::new(
            self.left.max(other.left),
            self.top.max(other.top),
            self.right.min(other.right),
            self.bottom.min(other.bottom),
        );
        if r.is_empty() { None } else { Some(r) }
    }
    /// Smallest rect containing both.
    #[verus_spec(r => ensures r == self.join(*other))]
    pub fn union(&self, other: &Rect<S>) -> Rect<S> {
        Rect::new(
            self.left.min(other.left),
            self.top.min(other.top),
            self.right.max(other.right),
            self.bottom.max(other.bottom),
        )
    }
}

/// Coordinate `a` moved by offset `b`, saturated to i32. The result is exact
/// unless it leaves i32; saturating then keeps it outside every framebuffer
/// (0 ..= 65535), so a later `clip` gives the same result as exact arithmetic
/// would.
#[verus_spec(r =>
    requires
        i32::MIN <= a <= i32::MAX, -0x1_0000_0000 <= b <= 0x1_0000_0000,
    ensures r == clamp_i32(a + b)
)]
fn add_sat(a: i64, b: i64) -> i32 {
    let v = a + b;
    if v < i32::MIN as i64 {
        i32::MIN
    } else if v > i32::MAX as i64 {
        i32::MAX
    } else {
        v as i32
    }
}

/// Whether a desktop coordinate lies within the range Windows keeps the
/// virtual screen in.
#[verus_spec(r => ensures r == in_coord(v))]
// Comparisons, not `RangeInclusive::contains`: Verus reads these directly.
#[allow(clippy::manual_range_contains)]
fn is_coord(v: i32) -> bool {
    -32768 <= v && v <= 32767
}

/// The framebuffer that covers the desktop rect `area`: 32bpp, top-down, rows
/// of width*4 bytes without padding (winvnc's layout). Width and height are
/// positive, the corners within -32768 ..= 32767, and the size in bytes fits
/// in `usize` (see `of_area`).
#[verus_verify]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FbGeometry {
    area: Rect<Desktop>,
}

#[verus_verify]
impl FbGeometry {
    /// `None` when nothing can be captured: the area is empty, a corner lies
    /// outside -32768 ..= 32767 (Windows keeps the virtual screen within that
    /// range), or the framebuffer's size does not fit in `usize` (possible
    /// only in the 32-bit DLL).
    #[verus_spec(g =>
        ensures
            g == if area.empty() || !area_ok(area) { None } else { Some(FbGeometry::of(area)) }
    )]
    pub fn of_area(area: Rect<Desktop>) -> Option<Self> {
        if area.is_empty()
            || !is_coord(area.left)
            || !is_coord(area.top)
            || !is_coord(area.right)
            || !is_coord(area.bottom)
        {
            return None;
        }
        let w = (area.right - area.left) as usize;
        let h = (area.bottom - area.top) as usize;
        let fits = match w.checked_mul(4) {
            Some(stride) => stride.checked_mul(h).is_some(),
            None => false,
        };
        if fits { Some(Self { area }) } else { None }
    }
    #[verus_spec(r => ensures r == self.area_spec())]
    pub fn area(&self) -> Rect<Desktop> {
        self.area
    }
    #[verus_spec(r => ensures r == self.w(), 1 <= r <= 65535)]
    pub fn width(&self) -> i32 {
        proof! { use_type_invariant(self); }
        self.area.width()
    }
    #[verus_spec(r => ensures r == self.h(), 1 <= r <= 65535)]
    pub fn height(&self) -> i32 {
        proof! { use_type_invariant(self); }
        self.area.height()
    }
    #[verus_spec(r => ensures r == self.w() * 4)]
    pub fn stride(&self) -> usize {
        self.width() as usize * 4
    }
    /// Size of a framebuffer-sized buffer.
    #[verus_spec(r => ensures r == self.w() * 4 * self.h())]
    pub fn bytes(&self) -> usize {
        proof! { use_type_invariant(self); }
        self.stride() * self.height() as usize
    }
    /// The whole framebuffer.
    #[verus_spec(r => ensures r.left == 0 && r.top == 0 && r.right == self.w() && r.bottom == self.h())]
    pub fn bounds(&self) -> Rect<Fb> {
        Rect::new(0, 0, self.width(), self.height())
    }
    /// The whole framebuffer, as a proven-inside rect (never empty).
    #[verus_spec(i => ensures i.g() == *self, i.r() == self.bounds_spec())]
    pub fn whole(&self) -> Inside {
        proof! { use_type_invariant(self); }
        Inside {
            rect: self.bounds(),
            geom: *self,
        }
    }
    /// The part of `r` inside the framebuffer; `None` when nothing is.
    #[verus_spec(o =>
        ensures match o {
            Some(i) => i.g() == *self && i.r() == r.meet(self.bounds_spec()),
            None => r.meet(self.bounds_spec()).empty(),
        }
    )]
    pub fn clip(&self, r: Rect<Fb>) -> Option<Inside> {
        proof! { use_type_invariant(self); }
        // `match`, not `Option::map`: Verus would need a specification on the closure.
        #[allow(clippy::manual_map)]
        match r.intersect(&self.bounds()) {
            Some(rect) => Some(Inside { rect, geom: *self }),
            None => None,
        }
    }
    /// Desktop -> framebuffer coordinates (not clipped). Exact while the
    /// result fits in i32; saturated beyond (see `add_sat`).
    #[verus_spec(f =>
        ensures
            f.left == clamp_i32(r.left - self.area_spec().left),
            f.top == clamp_i32(r.top - self.area_spec().top),
            f.right == clamp_i32(r.right - self.area_spec().left),
            f.bottom == clamp_i32(r.bottom - self.area_spec().top),
    )]
    pub fn to_fb(&self, r: Rect<Desktop>) -> Rect<Fb> {
        proof! { use_type_invariant(self); }
        let (dx, dy) = (-(self.area.left as i64), -(self.area.top as i64));
        Rect::new(
            add_sat(r.left as i64, dx),
            add_sat(r.top as i64, dy),
            add_sat(r.right as i64, dx),
            add_sat(r.bottom as i64, dy),
        )
    }
    /// Framebuffer -> desktop coordinates (for GDI, which reads the screen).
    /// Exact while the result fits in i32 (always, for a rect of this
    /// framebuffer); saturated beyond.
    #[verus_spec(d =>
        ensures
            d.left == clamp_i32(r.left + self.area_spec().left),
            d.top == clamp_i32(r.top + self.area_spec().top),
            d.right == clamp_i32(r.right + self.area_spec().left),
            d.bottom == clamp_i32(r.bottom + self.area_spec().top),
    )]
    pub fn to_desktop(&self, r: Rect<Fb>) -> Rect<Desktop> {
        proof! { use_type_invariant(self); }
        let (dx, dy) = (self.area.left as i64, self.area.top as i64);
        Rect::new(
            add_sat(r.left as i64, dx),
            add_sat(r.top as i64, dy),
            add_sat(r.right as i64, dx),
            add_sat(r.bottom as i64, dy),
        )
    }
    /// Where the output whose desktop rect is `output` sits in this
    /// framebuffer. Exact for any output (the offset is an i64).
    #[verus_spec(p =>
        ensures
            p.dx() == output.left - self.area_spec().left,
            p.dy() == output.top - self.area_spec().top,
    )]
    pub fn placement_of(&self, output: Rect<Desktop>) -> Placement {
        proof! { use_type_invariant(self); }
        Placement {
            off_x: output.left as i64 - self.area.left as i64,
            off_y: output.top as i64 - self.area.top as i64,
        }
    }
}

/// A non-empty framebuffer rect that lies inside its framebuffer. Only
/// `FbGeometry::clip` / `whole` and the operations here can make one.
/// (Verus checks this as a type invariant, `Inside::inv`, wherever a
/// verified function makes one.)
#[verus_verify]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Inside {
    rect: Rect<Fb>,
    geom: FbGeometry,
}

impl fmt::Debug for Inside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.rect.fmt(f)
    }
}

#[verus_verify]
impl Inside {
    #[verus_spec(r => ensures r == self.r())]
    pub fn rect(&self) -> Rect<Fb> {
        self.rect
    }
    #[verus_spec(r => ensures *r == self.g())]
    pub fn geometry(&self) -> &FbGeometry {
        &self.geom
    }
    /// Union of two rects inside the same framebuffer is inside it too.
    /// (Private: `Dirty`, which holds rects of one framebuffer only, is the
    /// one caller.)
    #[verus_spec(u =>
        requires self.g() == other.g()
        ensures u.g() == self.g(), u.r() == self.r().join(other.r())
    )]
    fn union(&self, other: &Inside) -> Inside {
        proof! { use_type_invariant(self); use_type_invariant(other); }
        Inside {
            rect: self.rect.union(&other.rect),
            geom: self.geom,
        }
    }
    /// The intersection, when any.
    #[verus_spec(o =>
        ensures match o {
            Some(i) => i.g() == self.g() && i.r() == self.r().meet(*other),
            None => self.r().meet(*other).empty(),
        }
    )]
    pub fn intersect(&self, other: &Rect<Fb>) -> Option<Inside> {
        proof! { use_type_invariant(self); }
        // `match`, not `Option::map`: Verus would need a specification on the closure.
        #[allow(clippy::manual_map)]
        match self.rect.intersect(other) {
            Some(rect) => Some(Inside {
                rect,
                geom: self.geom,
            }),
            None => None,
        }
    }
    /// Byte range of row `y` (absolute) of this rect in a framebuffer-sized
    /// buffer; `None` when `y` is not one of its rows.
    /// (Stride first, as in `FbGeometry::bytes`.)
    #[verus_spec(o =>
        ensures match o {
            Some(rg) => self.r().top <= y < self.r().bottom
                && rg.start == row_start(*self, y as int)
                && rg.end == rg.start + row_len(*self)
                && rg.start < rg.end
                && self.g().w() * 4 * y <= rg.start
                && rg.end <= self.g().w() * 4 * (y + 1)
                && rg.end <= self.g().w() * 4 * self.g().h(),
            None => !(self.r().top <= y < self.r().bottom),
        }
    )]
    pub fn row_range(&self, y: i32) -> Option<std::ops::Range<usize>> {
        if y < self.rect.top || y >= self.rect.bottom {
            return None;
        }
        proof! {
            use_type_invariant(self);
            use_type_invariant(&self.geom);
            lemma_row_in_buffer(self.geom.w() * 4, y as int, self.geom.h());
        }
        let start = self.geom.stride() * y as usize + self.rect.left as usize * 4;
        Some(start..start + self.rect.width() as usize * 4)
    }
    #[verus_spec(r => ensures r.start == self.r().top, r.end == self.r().bottom)]
    pub fn rows(&self) -> std::ops::Range<i32> {
        self.rect.top..self.rect.bottom
    }
}

/// Rects to publish to the change ring, all of one framebuffer: only
/// proven-inside, non-empty rects.
#[verus_verify]
#[derive(Debug)]
pub struct Dirty {
    geom: FbGeometry,
    rects: Vec<Inside>,
}

#[verus_verify]
impl Dirty {
    #[verus_spec(d => ensures d@.len() == 0, d.g() == geom)]
    pub fn new(geom: FbGeometry) -> Self {
        Self {
            geom,
            rects: Vec::new(),
        }
    }
    #[verus_spec(r => ensures *r == self.g())]
    pub fn geometry(&self) -> &FbGeometry {
        &self.geom
    }
    /// Adds `r`. A rect of another framebuffer (none exists while the
    /// engine runs one geometry) is not dropped silently: everything is
    /// replaced by the whole framebuffer, which over-reports but never loses
    /// a change.
    #[verus_spec(
        ensures
            final(self).g() == old(self).g(),
            r.g() == old(self).g() ==> final(self)@ == old(self)@.push(r),
            r.g() != old(self).g() ==> final(self)@.len() == 1
                && final(self)@[0].r() == old(self).g().bounds_spec(),
    )]
    pub fn mark(&mut self, r: Inside) {
        if r.geom.same_as(&self.geom) {
            let mut rects = self.take_rects();
            rects.push(r);
            self.put_rects(rects);
        } else {
            self.fold_to_whole();
        }
    }
    #[verus_spec(b => ensures b == (self@.len() == 0))]
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }
    #[verus_spec(n => ensures n == self@.len())]
    pub fn len(&self) -> usize {
        self.rects.len()
    }
    #[verus_spec(r => requires k < self@.len() ensures r == self@[k as int])]
    pub fn get(&self, k: usize) -> Inside {
        self.rects[k]
    }
    pub fn iter(&self) -> impl Iterator<Item = &Inside> {
        self.rects.iter()
    }
    /// Replaces everything with the whole framebuffer.
    #[verus_spec(
        ensures
            final(self).g() == old(self).g(),
            final(self)@.len() == 1,
            final(self)@[0].r() == old(self).g().bounds_spec(),
    )]
    pub fn fold_to_whole(&mut self) {
        let whole = self.geom.whole();
        let mut rects = self.take_rects();
        rects.clear();
        rects.push(whole);
        self.put_rects(rects);
    }
    /// Replaces everything with its union (nothing to do when empty).
    #[verus_spec(
        ensures
            final(self).g() == old(self).g(),
            final(self)@.len() == if old(self)@.len() == 0 { 0nat } else { 1nat },
            old(self)@.len() > 0 ==> final(self)@[0].r() == join_all(old(self)@),
    )]
    pub fn fold_to_union(&mut self) {
        if let Some(u) = self.union() {
            let mut rects = self.take_rects();
            rects.clear();
            rects.push(u);
            self.put_rects(rects);
        }
    }
    /// The union of all rects (None when empty).
    #[verus_spec(u =>
        ensures
            match u {
                Some(u) => self@.len() > 0 && u.g() == self.g() && u.r() == join_all(self@),
                None => self@.len() == 0,
            }
    )]
    pub fn union(&self) -> Option<Inside> {
        proof! { use_type_invariant(self); }
        if self.rects.is_empty() {
            return None;
        }
        let mut u = self.rects[0];
        proof! { assert(u.g() == self.g()); assert(self@.take(1).drop_last() =~= Seq::<Inside>::empty()); }
        let mut k = 1;
        #[cfg_attr(verus_only, verus_spec(
            invariant
                1 <= k <= self@.len(),
                u.g() == self.g(),
                u.r() == join_all(self@.take(k as int)),
                forall|k: int| 0 <= k < self@.len() ==> (#[trigger] self@[k]).g() == self.g(),
            decreases self@.len() - k
        ))]
        while k < self.rects.len() {
            u = u.union(&self.rects[k]);
            proof! { assert(self@.take(k + 1).drop_last() =~= self@.take(k as int)); }
            k += 1;
        }
        proof! { assert(self@.take(k as int) =~= self@); }
        Some(u)
    }
    #[verus_spec(ensures final(self).g() == old(self).g(), final(self)@.len() == 0)]
    pub fn clear(&mut self) {
        let mut rects = self.take_rects();
        rects.clear();
        self.put_rects(rects);
    }
    // The vector is moved out and back in through `*self`, not changed in
    // place: Verus does not let a call that may unwind (`Vec::push`) hold a
    // `&mut` to a field of a type with an invariant. (Moving costs no
    // allocation.)
    #[verus_spec(v =>
        ensures final(self).g() == old(self).g(), final(self)@.len() == 0, v@ == old(self)@,
            forall|k: int| 0 <= k < v@.len() ==> (#[trigger] v@[k]).g() == old(self).g(),
    )]
    fn take_rects(&mut self) -> Vec<Inside> {
        proof! { use_type_invariant(&*self); }
        let empty = Dirty::new(self.geom);
        let Dirty { geom: _, rects } = std::mem::replace(self, empty);
        rects
    }
    #[verus_spec(
        requires forall|k: int| 0 <= k < rects@.len() ==> (#[trigger] rects@[k]).g() == old(self).g(),
        ensures final(self).g() == old(self).g(), final(self)@ == rects@,
    )]
    fn put_rects(&mut self, rects: Vec<Inside>) {
        *self = Dirty {
            geom: self.geom,
            rects,
        };
    }
}

#[verus_verify]
impl FbGeometry {
    /// `==`, in a form Verus reads.
    #[verus_spec(b => ensures b == (*self == *other))]
    fn same_as(&self, other: &FbGeometry) -> bool {
        let (a, b) = (self.area, other.area);
        a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
    }
}

/// Offset from an output's local coordinates to framebuffer coordinates.
/// An i64: the difference of two i32 coordinates, held exactly. Only
/// `FbGeometry::placement_of` makes one.
#[verus_verify]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    off_x: i64,
    off_y: i64,
}

/// One output-local rect mapped into the framebuffer and clipped to it.
/// Only `clip_to_framebuffer` makes one, so the source origin always matches `fb`.
#[verus_verify]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClippedRect {
    fb: Inside,
    /// matching origin in output-local coordinates
    src_x: i32,
    src_y: i32,
}

#[verus_verify]
impl ClippedRect {
    #[verus_spec(r => ensures r == self.fb_spec())]
    pub fn fb(&self) -> Inside {
        self.fb
    }
}

/// Maps output-local rects into the framebuffer `fb` and clips them to it.
/// Empty inputs and rects fully outside are dropped. Any rects are accepted
/// (they come from Windows), with any placement.
#[verus_spec(out =>
    ensures
        out@.len() <= rects@.len(),
        forall|o: int| 0 <= o < out@.len() ==> (#[trigger] out@[o]).fb_spec().g() == *fb
            && exists|k: int| 0 <= k < rects@.len() && #[trigger] reads_inside(rects@[k], out@[o]),
)]
pub fn clip_to_framebuffer(
    rects: &[Rect<Local>],
    at: Placement,
    fb: &FbGeometry,
) -> Vec<ClippedRect> {
    let mut out: Vec<ClippedRect> = Vec::new();
    proof! { use_type_invariant(&at); }
    let (ox, oy) = (at.off_x, at.off_y);
    let mut k = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            k <= rects@.len(),
            out@.len() <= k,
            ox == at.off_x, oy == at.off_y,
            -0x1_0000_0000 <= ox <= 0x1_0000_0000, -0x1_0000_0000 <= oy <= 0x1_0000_0000,
            forall|o: int| 0 <= o < out@.len() ==> (#[trigger] out@[o]).fb_spec().g() == *fb
                && exists|k: int| 0 <= k < rects@.len() && #[trigger] reads_inside(rects@[k], out@[o]),
        decreases rects@.len() - k
    ))]
    while k < rects.len() {
        let r = &rects[k];
        if !r.is_empty() {
            let d = Rect::<Fb>::new(
                add_sat(r.left as i64, ox),
                add_sat(r.top as i64, oy),
                add_sat(r.right as i64, ox),
                add_sat(r.bottom as i64, oy),
            );
            if let Some(c) = fb.clip(d) {
                proof! { use_type_invariant(&c); use_type_invariant(fb); }
                let cr = ClippedRect {
                    fb: c,
                    src_x: (c.rect.left as i64 - ox) as i32,
                    src_y: (c.rect.top as i64 - oy) as i32,
                };
                out.push(cr);
                proof! { assert(reads_inside(rects@[k as int], out@[out@.len() - 1])); }
            }
        }
        k += 1;
    }
    out
}

// Specifications, type invariants and lemmas: erased from a normal build.
verus! {

// The three markers are empty enums, which Verus does not model; it sees them
// as opaque types.
#[verifier::external_type_specification]
#[verifier::external_body]
pub struct ExDesktop(Desktop);
#[verifier::external_type_specification]
#[verifier::external_body]
pub struct ExFb(Fb);
#[verifier::external_type_specification]
#[verifier::external_body]
pub struct ExLocal(Local);

/// Desktop coordinates of a framebuffer's area lie within this range.
pub open spec fn in_coord(v: i32) -> bool {
    -32768 <= v <= 32767
}

pub open spec fn fits_i32(v: int) -> bool {
    i32::MIN <= v <= i32::MAX
}

/// `v` saturated to i32.
pub open spec fn clamp_i32(v: int) -> int {
    if v < i32::MIN { i32::MIN as int } else if v > i32::MAX { i32::MAX as int } else { v }
}

/// What `of_area` checks besides emptiness: the corners lie in the
/// coordinate range and the framebuffer's size fits in usize.
pub open spec fn area_ok(a: Rect<Desktop>) -> bool {
    in_coord(a.left) && in_coord(a.top) && in_coord(a.right) && in_coord(a.bottom)
        && (a.right - a.left) * 4 * (a.bottom - a.top) <= usize::MAX
}

impl<S: Space> Rect<S> {
    pub open spec fn empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
    /// The intersection, possibly empty.
    pub open spec fn meet(&self, o: Rect<S>) -> Rect<S> {
        Rect {
            left: if self.left >= o.left { self.left } else { o.left },
            top: if self.top >= o.top { self.top } else { o.top },
            right: if self.right <= o.right { self.right } else { o.right },
            bottom: if self.bottom <= o.bottom { self.bottom } else { o.bottom },
            _space: PhantomData,
        }
    }
    pub open spec fn join(&self, o: Rect<S>) -> Rect<S> {
        Rect {
            left: if self.left <= o.left { self.left } else { o.left },
            top: if self.top <= o.top { self.top } else { o.top },
            right: if self.right >= o.right { self.right } else { o.right },
            bottom: if self.bottom >= o.bottom { self.bottom } else { o.bottom },
            _space: PhantomData,
        }
    }
}

impl FbGeometry {
    #[verifier::type_invariant]
    closed spec fn inv(&self) -> bool {
        !self.area.empty() && area_ok(self.area)
    }
    pub closed spec fn of(area: Rect<Desktop>) -> FbGeometry {
        FbGeometry { area }
    }
    pub closed spec fn area_spec(&self) -> Rect<Desktop> {
        self.area
    }
    pub closed spec fn w(&self) -> int {
        self.area.right - self.area.left
    }
    pub closed spec fn h(&self) -> int {
        self.area.bottom - self.area.top
    }
    pub open spec fn bounds_spec(&self) -> Rect<Fb> {
        Rect { left: 0, top: 0, right: self.w() as i32, bottom: self.h() as i32, _space: PhantomData }
    }
}

impl Inside {
    #[verifier::type_invariant]
    closed spec fn inv(&self) -> bool {
        !self.rect.empty() && 0 <= self.rect.left && self.rect.right <= self.geom.w()
            && 0 <= self.rect.top && self.rect.bottom <= self.geom.h()
    }
    pub closed spec fn r(&self) -> Rect<Fb> {
        self.rect
    }
    pub closed spec fn g(&self) -> FbGeometry {
        self.geom
    }
}

impl Dirty {
    /// Every rect belongs to the list's framebuffer.
    #[verifier::type_invariant]
    closed spec fn inv(&self) -> bool {
        forall|k: int| 0 <= k < self.rects@.len() ==> (#[trigger] self.rects@[k]).g() == self.geom
    }
    pub closed spec fn view(&self) -> Seq<Inside> {
        self.rects@
    }
    pub closed spec fn g(&self) -> FbGeometry {
        self.geom
    }
}

impl Placement {
    /// The difference of two i32 coordinates.
    #[verifier::type_invariant]
    closed spec fn inv(&self) -> bool {
        -0x1_0000_0000 <= self.off_x <= 0x1_0000_0000 && -0x1_0000_0000 <= self.off_y <= 0x1_0000_0000
    }
    pub closed spec fn dx(&self) -> int {
        self.off_x as int
    }
    pub closed spec fn dy(&self) -> int {
        self.off_y as int
    }
}

impl ClippedRect {
    pub closed spec fn fb_spec(&self) -> Inside {
        self.fb
    }
}

/// The smallest rect containing every rect of `s` (for a non-empty `s`).
pub open spec fn join_all(s: Seq<Inside>) -> Rect<Fb>
    decreases s.len(),
{
    if s.len() <= 1 {
        s[0].r()
    } else {
        join_all(s.drop_last()).join(s.last().r())
    }
}

/// The source rows `copy_clipped` reads for `c` lie inside `l`.
pub closed spec fn reads_inside(l: Rect<Local>, c: ClippedRect) -> bool {
    let f = c.fb.r();
    l.left <= c.src_x && c.src_x + (f.right - f.left) <= l.right
        && l.top <= c.src_y && c.src_y + (f.bottom - f.top) <= l.bottom
}

impl FbGeometry {
    pub open spec fn bytes_spec(&self) -> int {
        self.w() * 4 * self.h()
    }
}

/// Where row `y` of `r` starts in a framebuffer-sized buffer, and its length.
pub open spec fn row_start(r: Inside, y: int) -> int {
    r.g().w() * 4 * y + r.r().left * 4
}
pub open spec fn row_len(r: Inside) -> int {
    (r.r().right - r.r().left) * 4
}

/// Byte `i` lies in one of the rows of `r` above row `upto`.
pub open spec fn in_rows(r: Inside, i: int, upto: int) -> bool {
    exists|y: int| r.r().top <= y < upto && #[trigger] row_start(r, y) <= i < row_start(r, y) + row_len(r)
}

/// Some byte of the rows of `t` above row `upto` differs between `a` and `b`.
pub open spec fn differs_in_rows(a: Seq<u8>, b: Seq<u8>, t: Inside, upto: int) -> bool {
    exists|i: int| 0 <= i < a.len() && 0 <= i < b.len() && #[trigger] in_rows(t, i, upto) && a[i] != b[i]
}

/// Byte `i` exists in both buffers and differs.
pub open spec fn differs_at(a: Seq<u8>, b: Seq<u8>, i: int) -> bool {
    0 <= i < a.len() && i < b.len() && a[i] != b[i]
}

/// What `rows_differ` returns for tile `t`: a byte of its rows differs, or a
/// buffer is shorter than the framebuffer.
pub open spec fn tile_differs(a: Seq<u8>, b: Seq<u8>, t: Inside) -> bool {
    a.len() < t.g().bytes_spec() || b.len() < t.g().bytes_spec()
        || differs_in_rows(a, b, t, t.r().bottom as int)
}

/// Byte `i` lies in the rows of one of the tiles `out`.
pub open spec fn covered(out: Seq<Inside>, i: int) -> bool {
    exists|k: int| 0 <= k < out.len() && #[trigger] in_rows(out[k], i, out[k].r().bottom as int)
}

/// Where row `y` of a framebuffer-sized buffer starts.
pub open spec fn buffer_row(g: FbGeometry, y: int) -> int {
    g.w() * 4 * y
}

/// Byte `i` lies in the pixels x0 .. x1 of one of the rows y0 .. y1.
pub open spec fn in_cell(g: FbGeometry, i: int, x0: int, x1: int, y0: int, y1: int) -> bool {
    exists|y: int| y0 <= y < y1 && #[trigger] buffer_row(g, y) + x0 * 4 <= i < buffer_row(g, y) + x1 * 4
}

/// The rows of a rect are the cell of its four edges.
proof fn lemma_rows_are_a_cell(t: Inside, i: int)
    ensures
        in_rows(t, i, t.r().bottom as int)
            == in_cell(t.g(), i, t.r().left as int, t.r().right as int, t.r().top as int, t.r().bottom as int),
{
    let (g, rc) = (t.g(), t.r());
    if in_rows(t, i, rc.bottom as int) {
        let y = choose|y: int| rc.top <= y < rc.bottom && #[trigger] row_start(t, y) <= i < row_start(t, y) + row_len(t);
        assert(buffer_row(g, y) + rc.left * 4 <= i < buffer_row(g, y) + rc.right * 4);
    }
    if in_cell(g, i, rc.left as int, rc.right as int, rc.top as int, rc.bottom as int) {
        let y = choose|y: int| rc.top <= y < rc.bottom
            && #[trigger] buffer_row(g, y) + rc.left * 4 <= i < buffer_row(g, y) + rc.right * 4;
        assert(row_start(t, y) <= i < row_start(t, y) + row_len(t));
    }
}

/// A cell cut at x1: a byte of it lies left or right of the cut.
proof fn lemma_cell_split_x(g: FbGeometry, i: int, x0: int, x1: int, x2: int, y0: int, y1: int)
    ensures
        in_cell(g, i, x0, x2, y0, y1) ==> in_cell(g, i, x0, x1, y0, y1) || in_cell(g, i, x1, x2, y0, y1),
{
    if in_cell(g, i, x0, x2, y0, y1) {
        let y = choose|y: int| y0 <= y < y1 && #[trigger] buffer_row(g, y) + x0 * 4 <= i < buffer_row(g, y) + x2 * 4;
        if i < buffer_row(g, y) + x1 * 4 {
            assert(in_cell(g, i, x0, x1, y0, y1));
        } else {
            assert(in_cell(g, i, x1, x2, y0, y1));
        }
    }
}

/// A cell cut at y1: a byte of it lies above or below the cut.
proof fn lemma_cell_split_y(g: FbGeometry, i: int, x0: int, x1: int, y0: int, y1: int, y2: int)
    ensures
        in_cell(g, i, x0, x1, y0, y2) ==> in_cell(g, i, x0, x1, y0, y1) || in_cell(g, i, x0, x1, y1, y2),
{
    if in_cell(g, i, x0, x1, y0, y2) {
        let y = choose|y: int| y0 <= y < y2 && #[trigger] buffer_row(g, y) + x0 * 4 <= i < buffer_row(g, y) + x1 * 4;
        if y < y1 {
            assert(in_cell(g, i, x0, x1, y0, y1));
        } else {
            assert(in_cell(g, i, x0, x1, y1, y2));
        }
    }
}

/// Adding a tile keeps what was covered, and covers the tile's own rows.
proof fn lemma_covered_push(out: Seq<Inside>, t: Inside, i: int)
    ensures
        covered(out, i) ==> covered(out.push(t), i),
        in_rows(t, i, t.r().bottom as int) ==> covered(out.push(t), i),
{
    if covered(out, i) {
        let k = choose|k: int| 0 <= k < out.len() && #[trigger] in_rows(out[k], i, out[k].r().bottom as int);
        assert(out.push(t)[k] == out[k]);
    }
    if in_rows(t, i, t.r().bottom as int) {
        assert(out.push(t)[out.len() as int] == t);
    }
}

/// Row y of `r` lies inside the buffer, after every earlier row.
proof fn lemma_row_bounds(r: Inside, y: int)
    requires
        r.r().top <= y < r.r().bottom,
        0 <= r.r().left < r.r().right <= r.g().w(),
        0 <= r.r().top, r.r().bottom <= r.g().h(),
    ensures
        0 <= row_start(r, y),
        row_start(r, y) + row_len(r) <= r.g().bytes_spec(),
        forall|z: int| r.r().top <= z < y ==> #[trigger] row_start(r, z) + row_len(r) <= row_start(r, y),
{
    let s = r.g().w() * 4;
    lemma_row_in_buffer(s, y, r.g().h());
    assert forall|z: int| r.r().top <= z < y implies #[trigger] row_start(r, z) + row_len(r) <= row_start(r, y) by {
        assert(s * z + s <= s * y) by (nonlinear_arith) requires 0 <= s, z < y;
    }
}

/// Adding row y: byte i is in the first y+1 rows exactly when it is in the
/// first y rows or in row y.
proof fn lemma_in_rows_step(r: Inside, i: int, y: int)
    requires r.r().top <= y,
    ensures
        in_rows(r, i, y + 1) == (in_rows(r, i, y) || (row_start(r, y) <= i < row_start(r, y) + row_len(r))),
{
    if in_rows(r, i, y + 1) {
        let z = choose|z: int| r.r().top <= z < y + 1 && #[trigger] row_start(r, z) <= i < row_start(r, z) + row_len(r);
        if z < y {
            assert(in_rows(r, i, y));
        }
    }
    if row_start(r, y) <= i < row_start(r, y) + row_len(r) {
        assert(in_rows(r, i, y + 1));
    }
}

/// Where the source row for framebuffer row `y` of `cr` starts in `src`.
pub closed spec fn src_start(cr: ClippedRect, pitch: int, y: int) -> int {
    (cr.src_y + (y - cr.fb_spec().r().top)) * pitch + cr.src_x * 4
}

/// What `copy_clipped` checks: the origin is not negative, every source row
/// lies inside a source of `src_len` bytes, and `dst` holds the framebuffer.
pub closed spec fn clipped_fits(cr: ClippedRect, pitch: int, src_len: int, dst_len: int) -> bool {
    let f = cr.fb_spec();
    &&& cr.src_x >= 0 && cr.src_y >= 0
    &&& dst_len >= f.g().bytes_spec()
    &&& src_start(cr, pitch, f.r().bottom - 1) + row_len(f) <= src_len
}

/// Every source row lies inside the source when the last one does.
proof fn lemma_src_row_bounds(cr: ClippedRect, pitch: int, src_len: int, y: int)
    requires
        cr.fb_spec().r().top <= y < cr.fb_spec().r().bottom,
        cr.src_x >= 0, cr.src_y >= 0, pitch >= 0,
        src_start(cr, pitch, cr.fb_spec().r().bottom - 1) + row_len(cr.fb_spec()) <= src_len,
    ensures
        0 <= (cr.src_y + (y - cr.fb_spec().r().top)) * pitch,
        src_start(cr, pitch, y) + row_len(cr.fb_spec()) <= src_len,
{
    let (a, b) = (cr.src_y + (y - cr.fb_spec().r().top), cr.src_y + (cr.fb_spec().r().bottom - 1 - cr.fb_spec().r().top));
    assert(a * pitch <= b * pitch) by (nonlinear_arith) requires 0 <= a <= b, pitch >= 0;
    assert(0 <= a * pitch) by (nonlinear_arith) requires 0 <= a, pitch >= 0;
}

/// Row y of a buffer of h rows of s bytes ends inside the buffer.
proof fn lemma_row_in_buffer(s: int, y: int, h: int)
    requires 0 <= s, 0 <= y < h,
    ensures 0 <= s * y, s * y + s == s * (y + 1), s * (y + 1) <= s * h,
{
    assert(0 <= s * y) by (nonlinear_arith) requires 0 <= s, 0 <= y;
    assert(s * y + s == s * (y + 1)) by (nonlinear_arith);
    assert(s * (y + 1) <= s * h) by (nonlinear_arith) requires 0 <= s, y + 1 <= h;
}

} // verus!

/// Copies the rows of `r` between two framebuffer-sized buffers. Returns
/// false, and copies nothing, when either buffer is shorter than the
/// framebuffer.
#[must_use]
#[verus_spec(ok =>
    ensures
        ok == (old(dst)@.len() >= r.g().bytes_spec() && src@.len() >= r.g().bytes_spec()),
        final(dst)@.len() == old(dst)@.len(),
        !ok ==> final(dst)@ == old(dst)@,
        ok ==> forall|i: int| 0 <= i < final(dst)@.len() ==> #[trigger] final(dst)@[i]
            == if in_rows(*r, i, r.r().bottom as int) { src@[i] } else { old(dst)@[i] },
)]
pub fn copy_rows(dst: &mut [u8], src: &[u8], r: &Inside) -> bool {
    let n = r.geom.bytes();
    if dst.len() < n || src.len() < n {
        return false;
    }
    proof! {
        use_type_invariant(r);
        use_type_invariant(&r.geom);
    }
    let mut y = r.rect.top;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            r.r().top <= y <= r.r().bottom,
            dst@.len() == old(dst)@.len(),
            dst@.len() >= r.g().bytes_spec(), src@.len() >= r.g().bytes_spec(),
            0 <= r.r().left < r.r().right <= r.g().w(),
            0 <= r.r().top < r.r().bottom <= r.g().h(),
            forall|i: int| 0 <= i < dst@.len() ==> #[trigger] dst@[i]
                == if in_rows(*r, i, y as int) { src@[i] } else { old(dst)@[i] },
        decreases r.r().bottom - y
    ))]
    while y < r.rect.bottom {
        let Some(range) = r.row_range(y) else {
            return true;
        };
        let (a, b) = (range.start, range.end);
        proof! {
            lemma_row_bounds(*r, y as int);
            assert(a == row_start(*r, y as int) && b == row_start(*r, y as int) + row_len(*r));
        }
        dst[a..b].copy_from_slice(&src[a..b]);
        proof! {
            assert forall|i: int| 0 <= i < dst@.len() implies #[trigger] dst@[i]
                == if in_rows(*r, i, y + 1) { src@[i] } else { old(dst)@[i] } by {
                lemma_in_rows_step(*r, i, y as int);
            }
        }
        y += 1;
    }
    true
}

/// Copies one clipped rect from a source image with its own row pitch (e.g. a
/// mapped D3D11 staging texture, RowPitch >= width*4) into a framebuffer-sized
/// buffer. Source origin is (cr.src_x, cr.src_y). Returns false, and copies
/// nothing, when the source rows do not lie inside `src` (the origin, the
/// pitch and the image come from Windows) or `dst` is shorter than the
/// framebuffer.
#[must_use]
#[verus_spec(ok =>
    ensures
        ok == clipped_fits(*cr, src_pitch as int, src@.len() as int, old(dst)@.len() as int),
        final(dst)@.len() == old(dst)@.len(),
        !ok ==> final(dst)@ == old(dst)@,
        ok ==> forall|y: int, j: int| cr.fb_spec().r().top <= y < cr.fb_spec().r().bottom && 0 <= j < row_len(cr.fb_spec())
            ==> #[trigger] final(dst)@[row_start(cr.fb_spec(), y) + j] == src@[src_start(*cr, src_pitch as int, y) + j],
        ok ==> forall|i: int| 0 <= i < final(dst)@.len() && !in_rows(cr.fb_spec(), i, cr.fb_spec().r().bottom as int)
            ==> #[trigger] final(dst)@[i] == old(dst)@[i],
)]
pub fn copy_clipped(dst: &mut [u8], src: &[u8], src_pitch: usize, cr: &ClippedRect) -> bool {
    proof! {
        use_type_invariant(&cr.fb);
        use_type_invariant(&cr.fb.geom);
    }
    let fb = &cr.fb;
    if cr.src_x < 0 || cr.src_y < 0 || dst.len() < fb.geom.bytes() {
        return false;
    }
    let row_bytes = fb.rect.width() as usize * 4;
    let rows = fb.rect.height() as usize;
    let src_len = src.len();
    // offset of the end of the last source row, if it fits in usize
    let end = match (cr.src_y as usize + rows - 1).checked_mul(src_pitch) {
        Some(v) => match (cr.src_x as usize).checked_mul(4) {
            Some(x) => match v.checked_add(x) {
                Some(v) => v.checked_add(row_bytes),
                None => None,
            },
            None => None,
        },
        None => None,
    };
    match end {
        Some(end) if end <= src_len => {}
        _ => return false,
    }
    let top = fb.rect.top;
    let mut y = top;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            fb == cr.fb_spec(),
            top == fb.r().top <= y <= fb.r().bottom,
            row_bytes == row_len(*fb),
            dst@.len() == old(dst)@.len(),
            dst@.len() >= fb.g().bytes_spec(),
            0 <= fb.r().left < fb.r().right <= fb.g().w(),
            0 <= fb.r().top < fb.r().bottom <= fb.g().h(),
            clipped_fits(*cr, src_pitch as int, src@.len() as int, old(dst)@.len() as int),
            cr.src_x >= 0, cr.src_y >= 0,
            src_len == src@.len(),
            forall|z: int, j: int| fb.r().top <= z < y && 0 <= j < row_len(*fb)
                ==> #[trigger] dst@[row_start(*fb, z) + j] == src@[src_start(*cr, src_pitch as int, z) + j],
            forall|i: int| 0 <= i < dst@.len() && !in_rows(*fb, i, y as int)
                ==> #[trigger] dst@[i] == old(dst)@[i],
        decreases fb.r().bottom - y
    ))]
    while y < fb.rect.bottom {
        let Some(range) = fb.row_range(y) else {
            return true;
        };
        proof! {
            lemma_row_bounds(*fb, y as int);
            lemma_src_row_bounds(*cr, src_pitch as int, src@.len() as int, y as int);
        }
        let row = cr.src_y as usize + (y - top) as usize;
        proof! {
            assert(row as int == cr.src_y + (y - top));
            assert((row as int) * (src_pitch as int) + cr.src_x * 4 + row_len(*fb) <= src@.len());
        }
        let s = row * src_pitch + cr.src_x as usize * 4;
        proof! { assert(s == src_start(*cr, src_pitch as int, y as int)); }
        let (a, b) = (range.start, range.end);
        dst[a..b].copy_from_slice(&src[s..s + row_bytes]);
        proof! {
            assert forall|z: int, j: int| fb.r().top <= z < y + 1 && 0 <= j < row_len(*fb)
                implies #[trigger] dst@[row_start(*fb, z) + j] == src@[src_start(*cr, src_pitch as int, z) + j] by {
                if z < y {
                    assert(row_start(*fb, z) + j < a);
                }
            }
            assert forall|i: int| 0 <= i < dst@.len() && !in_rows(*fb, i, y + 1)
                implies #[trigger] dst@[i] == old(dst)@[i] by {
                lemma_in_rows_step(*fb, i, y as int);
            }
        }
        y += 1;
    }
    true
}

/// Compares `r` between two framebuffer-sized buffers in tiles of `tile` px
/// and returns the differing tiles (clipped to r). Pure comparison; the
/// caller copies. A `tile` below 1 compares `r` as one tile.
///
/// Verus proves that the tiles returned are the differing ones, no more
/// and no fewer: every tile returned differs (`tile_differs`), and every
/// byte of `r` that differs lies in a tile returned (`covered`).
#[verus_spec(out =>
    ensures
        forall|k: int| 0 <= k < out@.len() ==> (#[trigger] out@[k]).g() == r.g()
            && r.r().left <= out@[k].r().left && out@[k].r().right <= r.r().right
            && r.r().top <= out@[k].r().top && out@[k].r().bottom <= r.r().bottom,
        forall|k: int| 0 <= k < out@.len() ==> tile_differs(a@, b@, #[trigger] out@[k]),
        forall|i: int| differs_at(a@, b@, i) && #[trigger] in_rows(*r, i, r.r().bottom as int)
            ==> covered(out@, i),
)]
pub fn diff_tiles(a: &[u8], b: &[u8], r: &Inside, tile: i32) -> Vec<Inside> {
    proof! { use_type_invariant(r); use_type_invariant(&r.geom); }
    let tile = if tile < 1 { i32::MAX } else { tile };
    let (rc, geom) = (r.rect, r.geom);
    let mut changed: Vec<Inside> = Vec::new();
    let mut ty = rc.top;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            rc == r.r(), geom == r.g(), tile >= 1,
            0 <= rc.left < rc.right <= geom.w() <= 65535,
            0 <= rc.top < rc.bottom <= geom.h() <= 65535,
            rc.top <= ty <= rc.bottom,
            forall|k: int| 0 <= k < changed@.len() ==> (#[trigger] changed@[k]).g() == r.g()
                && rc.left <= changed@[k].r().left && changed@[k].r().right <= rc.right
                && rc.top <= changed@[k].r().top && changed@[k].r().bottom <= rc.bottom,
            forall|k: int| 0 <= k < changed@.len() ==> tile_differs(a@, b@, #[trigger] changed@[k]),
            // every differing byte in the rows of tiles done so far is covered
            forall|i: int| differs_at(a@, b@, i)
                && #[trigger] in_cell(geom, i, rc.left as int, rc.right as int, rc.top as int, ty as int)
                ==> covered(changed@, i),
        decreases rc.bottom - ty
    ))]
    while ty < rc.bottom {
        // the next row of tiles starts at ty + tile, unless that is past r
        let bottom = if tile >= rc.bottom - ty {
            rc.bottom
        } else {
            ty + tile
        };
        let mut tx = rc.left;
        #[cfg_attr(verus_only, verus_spec(
            invariant
                rc == r.r(), geom == r.g(), tile >= 1,
                0 <= rc.left < rc.right <= geom.w() <= 65535,
                0 <= rc.top < rc.bottom <= geom.h() <= 65535,
                rc.top <= ty < bottom <= rc.bottom,
                rc.left <= tx <= rc.right,
                forall|k: int| 0 <= k < changed@.len() ==> (#[trigger] changed@[k]).g() == r.g()
                    && rc.left <= changed@[k].r().left && changed@[k].r().right <= rc.right
                    && rc.top <= changed@[k].r().top && changed@[k].r().bottom <= rc.bottom,
                forall|k: int| 0 <= k < changed@.len() ==> tile_differs(a@, b@, #[trigger] changed@[k]),
                forall|i: int| differs_at(a@, b@, i)
                    && #[trigger] in_cell(geom, i, rc.left as int, rc.right as int, rc.top as int, ty as int)
                    ==> covered(changed@, i),
                // and in this row of tiles, left of tx
                forall|i: int| differs_at(a@, b@, i)
                    && #[trigger] in_cell(geom, i, rc.left as int, tx as int, ty as int, bottom as int)
                    ==> covered(changed@, i),
            decreases rc.right - tx
        ))]
        while tx < rc.right {
            let right = if tile >= rc.right - tx {
                rc.right
            } else {
                tx + tile
            };
            let t = Inside {
                rect: Rect::new(tx, ty, right, bottom),
                geom,
            };
            proof_decl! { let ghost before = changed@; }
            let differs = rows_differ(a, b, &t);
            if differs {
                changed.push(t);
            }
            proof! {
                assert forall|i: int| differs_at(a@, b@, i)
                    && #[trigger] in_cell(geom, i, rc.left as int, rc.right as int, rc.top as int, ty as int)
                    implies covered(changed@, i) by {
                    lemma_covered_push(before, t, i);
                }
                assert forall|i: int| differs_at(a@, b@, i)
                    && #[trigger] in_cell(geom, i, rc.left as int, right as int, ty as int, bottom as int)
                    implies covered(changed@, i) by {
                    lemma_cell_split_x(geom, i, rc.left as int, tx as int, right as int, ty as int, bottom as int);
                    lemma_rows_are_a_cell(t, i);
                    lemma_covered_push(before, t, i);
                }
            }
            tx = right;
        }
        proof! {
            assert forall|i: int| differs_at(a@, b@, i)
                && #[trigger] in_cell(geom, i, rc.left as int, rc.right as int, rc.top as int, bottom as int)
                implies covered(changed@, i) by {
                lemma_cell_split_y(geom, i, rc.left as int, rc.right as int, rc.top as int, ty as int, bottom as int);
            }
        }
        ty = bottom;
    }
    proof! {
        assert forall|i: int| differs_at(a@, b@, i) && #[trigger] in_rows(*r, i, r.r().bottom as int)
            implies covered(changed@, i) by {
            lemma_rows_are_a_cell(*r, i);
        }
    }
    changed
}

/// Whether any byte of the rows of `t` differs between `a` and `b`. A buffer
/// shorter than the framebuffer counts as different (the caller's copy then
/// refuses it).
#[verus_spec(d =>
    ensures
        d == (a@.len() < t.g().bytes_spec() || b@.len() < t.g().bytes_spec()
            || differs_in_rows(a@, b@, *t, t.r().bottom as int)),
)]
fn rows_differ(a: &[u8], b: &[u8], t: &Inside) -> bool {
    let n = t.geom.bytes();
    if a.len() < n || b.len() < n {
        return true;
    }
    proof! {
        use_type_invariant(t);
        use_type_invariant(&t.geom);
    }
    let mut y = t.rect.top;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            t.r().top <= y <= t.r().bottom,
            a@.len() >= t.g().bytes_spec(), b@.len() >= t.g().bytes_spec(),
            0 <= t.r().left < t.r().right <= t.g().w(),
            0 <= t.r().top < t.r().bottom <= t.g().h(),
            !differs_in_rows(a@, b@, *t, y as int),
        decreases t.r().bottom - y
    ))]
    while y < t.rect.bottom {
        let Some(range) = t.row_range(y) else {
            return false;
        };
        let (s, e) = (range.start, range.end);
        proof! { lemma_row_bounds(*t, y as int); }
        if a[s..e] != b[s..e] {
            proof! {
                let j = choose|j: int| 0 <= j < e - s && a@.subrange(s as int, e as int)[j] != b@.subrange(s as int, e as int)[j];
                assert(a@[s + j] != b@[s + j]);
                assert(in_rows(*t, s + j, t.r().bottom as int));
            }
            return true;
        }
        proof! {
            assert forall|i: int| in_rows(*t, i, y + 1) && 0 <= i < a@.len() && 0 <= i < b@.len()
                implies a@[i] == b@[i] by {
                lemma_in_rows_step(*t, i, y as int);
                if s <= i < e {
                    assert(a@.subrange(s as int, e as int)[i - s] == b@.subrange(s as int, e as int)[i - s]);
                }
            }
        }
        y += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn fb(w: i32, h: i32) -> FbGeometry {
        FbGeometry::of_area(Rect::new(0, 0, w, h)).unwrap()
    }
    fn rects(d: &[Inside]) -> Vec<Rect<Fb>> {
        d.iter().map(Inside::rect).collect()
    }

    #[test]
    fn geo_01_intersect_overlapping_touching_disjoint() {
        let a = Rect::<Fb>::new(0, 0, 10, 10);
        let out = a.intersect(&Rect::new(5, 5, 20, 20)).unwrap();
        assert_eq!((out.left, out.right), (5, 10));
        assert!(a.intersect(&Rect::new(10, 0, 20, 10)).is_none()); // touching = empty
        assert!(a.intersect(&Rect::new(11, 0, 20, 10)).is_none());
    }

    #[test]
    fn geo_02_clip_negative_offset_and_overflow() {
        // output origin at desk (-100, 0), area origin at (0,0) -> offX = -100
        let g = fb(1920, 1080);
        let at = g.placement_of(Rect::new(-100, 0, 1820, 1080));
        assert_eq!(
            at,
            Placement {
                off_x: -100,
                off_y: 0
            }
        );
        let res = clip_to_framebuffer(&[Rect::new(50, 0, 150, 10)], at, &g);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].fb().rect(), Rect::new(0, 0, 50, 10));
        assert_eq!((res[0].src_x, res[0].src_y), (100, 0));
        // fully outside and empty are dropped
        assert!(
            clip_to_framebuffer(&[Rect::new(0, 0, 10, 10), Rect::new(5, 5, 5, 9)], at, &g)
                .is_empty()
        );
    }

    #[test]
    fn geo_03_diff_tiles_edge_tiles_and_only_changed() {
        let (w, h) = (130, 70); // 130 = 64+64+2, 70 = 64+6
        let g = fb(w, h);
        let a = vec![0u8; g.bytes()];
        let mut b = vec![0u8; g.bytes()];
        b[((69 * w + 129) * 4) as usize] = 1; // last pixel differs
        let d = diff_tiles(&a, &b, &g.whole(), 64);
        assert_eq!(rects(&d), vec![Rect::new(128, 64, 130, 70)]);
        assert!(diff_tiles(&a, &a, &g.whole(), 64).is_empty());
    }

    #[test]
    fn geo_04_copy_rows_copies_exactly_the_rect() {
        let w = 8;
        let g = fb(w, 4);
        let src = vec![7u8; g.bytes()];
        let mut dst = vec![0u8; g.bytes()];
        assert!(copy_rows(
            &mut dst,
            &src,
            &g.clip(Rect::new(2, 1, 5, 3)).unwrap()
        ));
        let px = |x: i32, y: i32, c: i32| dst[((y * w + x) * 4 + c) as usize];
        assert_eq!(px(2, 1, 0), 7);
        assert_eq!(px(1, 1, 3), 0);
        assert_eq!(px(4, 2, 3), 7);
        assert_eq!(px(2, 3, 0), 0);
    }

    #[test]
    fn geo_05_copy_clipped_with_wider_source_pitch() {
        // source: 8 px wide image in rows of 48 bytes, pixel = (x, y, 0, 0xAA)
        let pitch = 48usize;
        let mut src = vec![0xEEu8; pitch * 6];
        for y in 0..6usize {
            for x in 0..8usize {
                let p = y * pitch + x * 4;
                src[p..p + 4].copy_from_slice(&[x as u8, y as u8, 0, 0xAA]);
            }
        }
        // framebuffer 10x10; source (2,1)-(5,4) lands at fb (6,3)-(9,6)
        let g = fb(10, 10);
        let mut dst = vec![0u8; g.bytes()];
        let cr = ClippedRect {
            fb: g.clip(Rect::new(6, 3, 9, 6)).unwrap(),
            src_x: 2,
            src_y: 1,
        };
        assert!(copy_clipped(&mut dst, &src, pitch, &cr));
        for y in 0..10 {
            for x in 0..10 {
                let p = &dst[((y * 10 + x) * 4) as usize..][..4];
                if (6..9).contains(&x) && (3..6).contains(&y) {
                    assert_eq!(p[0] as i32, x - 6 + 2);
                    assert_eq!(p[1] as i32, y - 3 + 1);
                    assert_eq!(p[3], 0xAA);
                } else {
                    assert_eq!(p[3], 0); // untouched
                }
            }
        }
    }

    #[test]
    fn geo_06_fb_geometry_with_negative_origin() {
        // two 1920x1080 monitors, the secondary on the left
        let g = FbGeometry::of_area(Rect::new(-1920, 0, 1920, 1080)).unwrap();
        assert_eq!((g.width(), g.height()), (3840, 1080));
        assert_eq!(g.stride(), 3840 * 4);
        assert_eq!(g.bytes(), 3840 * 4 * 1080);
        assert_eq!(g.bounds(), Rect::new(0, 0, 3840, 1080));
        assert_eq!(g.area().left, -1920);
        // conversions are inverse to each other
        let d = Rect::<Desktop>::new(-1900, 10, -1800, 20);
        assert_eq!(g.to_fb(d), Rect::new(20, 10, 120, 20));
        assert_eq!(g.to_desktop(g.to_fb(d)), d);
    }

    #[test]
    fn geo_07_an_empty_area_has_no_geometry() {
        assert!(FbGeometry::of_area(Rect::new(0, 0, 0, 1080)).is_none());
        assert!(FbGeometry::of_area(Rect::new(5, 5, 5, 5)).is_none());
        assert!(FbGeometry::of_area(Rect::new(10, 0, 0, 10)).is_none());
    }

    #[test]
    fn geo_08_clip_never_yields_an_empty_or_outside_rect() {
        let g = fb(4, 4);
        assert!(
            g.clip(Rect::new(2, 2, 6, 4))
                .is_some_and(|i| i.rect() == Rect::new(2, 2, 4, 4))
        );
        assert!(g.clip(Rect::new(4, 0, 8, 4)).is_none()); // outside
        assert!(g.clip(Rect::new(1, 1, 1, 3)).is_none()); // empty
        assert_eq!(g.whole().rect(), g.bounds());
    }

    #[test]
    fn geo_10_an_area_outside_the_coordinate_range_has_no_geometry() {
        assert!(FbGeometry::of_area(Rect::new(-32769, 0, 100, 100)).is_none());
        assert!(FbGeometry::of_area(Rect::new(0, 0, 32768, 100)).is_none());
        assert!(FbGeometry::of_area(Rect::new(i32::MIN, 0, i32::MAX, 100)).is_none());
        // the largest area: 65535 x 65535, 16 GiB, fits a 64-bit usize only
        let largest = FbGeometry::of_area(Rect::new(-32768, -32768, 32767, 32767));
        assert_eq!(largest.is_some(), usize::BITS == 64);
    }

    #[test]
    fn geo_11_coordinates_from_windows_saturate_and_clip_as_if_exact() {
        let g = FbGeometry::of_area(Rect::new(-100, -100, 100, 100)).unwrap();
        // to_fb: i32::MAX - (-100) does not fit; saturates, still clips right
        let far = g.to_fb(Rect::new(i32::MIN, 50, i32::MAX, 60));
        assert_eq!((far.left, far.right), (i32::MIN + 100, i32::MAX));
        assert_eq!(g.clip(far).unwrap().rect(), Rect::new(0, 150, 200, 160));
        // an offset beyond i32 is kept exact, so a local rect at the other
        // end of i32 lands where exact arithmetic puts it
        let at = g.placement_of(Rect::new(i32::MAX, i32::MIN, i32::MAX, i32::MIN));
        assert_eq!(
            at,
            Placement {
                off_x: i32::MAX as i64 + 100,
                off_y: i32::MIN as i64 + 100
            }
        );
        let local = [Rect::<Local>::new(
            i32::MIN,
            i32::MAX - 10,
            i32::MIN + 10,
            i32::MAX,
        )];
        let res = clip_to_framebuffer(&local, at, &g);
        assert_eq!(res.len(), 1);
        let c = res[0];
        assert_eq!(c.fb().rect(), Rect::new(99, 89, 109, 99));
        assert_eq!((c.src_x, c.src_y), (i32::MIN, i32::MAX - 10));
        // far outside on both axes: dropped
        let local = [Rect::<Local>::new(
            i32::MAX - 10,
            i32::MIN,
            i32::MAX,
            i32::MIN + 10,
        )];
        assert!(clip_to_framebuffer(&local, at, &g).is_empty());
    }

    #[test]
    fn geo_12_a_rect_of_another_framebuffer_makes_dirty_whole() {
        let (g, other) = (fb(100, 100), fb(50, 50));
        let mut d = Dirty::new(g);
        d.mark(g.clip(Rect::new(1, 1, 2, 2)).unwrap());
        d.mark(other.clip(Rect::new(1, 1, 2, 2)).unwrap());
        assert_eq!(d.len(), 1);
        assert_eq!(d.get(0).rect(), g.bounds());
    }

    #[test]
    fn geo_13_diff_tiles_accepts_any_tile_size() {
        let g = fb(130, 70);
        let a = vec![0u8; g.bytes()];
        let mut b = vec![0u8; g.bytes()];
        b[((69 * 130 + 129) * 4) as usize] = 1; // last pixel differs
        let r = g.clip(Rect::new(10, 10, 130, 70)).unwrap();
        // below 1, and too large to add: the rect is one tile
        for tile in [0, -5, i32::MIN, i32::MAX] {
            assert_eq!(
                rects(&diff_tiles(&a, &b, &r, tile)),
                vec![r.rect()],
                "tile {tile}"
            );
        }
        assert_eq!(
            rects(&diff_tiles(&a, &b, &r, 1)),
            vec![Rect::new(129, 69, 130, 70)]
        );
    }

    #[test]
    fn geo_14_copies_refuse_buffers_that_do_not_fit_and_copy_nothing() {
        let g = fb(8, 4);
        let r = g.clip(Rect::new(2, 1, 5, 3)).unwrap();
        let src = vec![7u8; g.bytes()];
        let mut dst = vec![0u8; g.bytes()];
        assert!(!copy_rows(&mut dst, &src[..g.bytes() - 1], &r));
        assert!(!copy_rows(&mut dst[..g.bytes() - 1], &src, &r));
        assert!(dst.iter().all(|&b| b == 0));

        // copy_clipped: 3x2 px at source origin (1, 1), pitch 16 (4 px)
        let cr = |x, y| ClippedRect {
            fb: r,
            src_x: x,
            src_y: y,
        };
        let pitch = 16;
        let need = (1 + 2 - 1) * pitch + 4 + 3 * 4; // end of the last source row
        let img = vec![9u8; need];
        assert!(!copy_clipped(&mut dst, &img[..need - 1], pitch, &cr(1, 1)));
        assert!(!copy_clipped(&mut dst, &img, pitch, &cr(-1, 1)));
        assert!(!copy_clipped(&mut dst, &img, pitch, &cr(1, -1)));
        assert!(!copy_clipped(&mut dst, &img, usize::MAX, &cr(1, 1))); // overflows
        assert!(dst.iter().all(|&b| b == 0));
        assert!(copy_clipped(&mut dst, &img, pitch, &cr(1, 1)));
        assert_eq!(dst.iter().filter(|&&b| b == 9).count(), 3 * 2 * 4);
    }

    #[test]
    fn geo_09_dirty_union_and_collapse() {
        let g = fb(100, 100);
        let mut d = Dirty::new(g);
        assert!(d.union().is_none());
        d.mark(g.clip(Rect::new(0, 0, 10, 10)).unwrap());
        d.mark(g.clip(Rect::new(50, 60, 70, 90)).unwrap());
        assert_eq!(d.union().unwrap().rect(), Rect::new(0, 0, 70, 90));
        d.fold_to_whole();
        assert_eq!(d.len(), 1);
    }
}

/// Kani proofs (docs/testing.md §1.2) of what Verus is told to assume in
/// this module.
#[cfg(kani)]
mod proofs {
    use super::*;

    /// The specification given for `std::mem::replace` in `std_specs.rs`
    /// (`*dest` becomes `src`, the old `*dest` is returned), on the type and
    /// in the way `Dirty::take_rects` uses it: a `Dirty` of up to two rects is
    /// replaced by an empty one.
    #[kani::proof]
    #[kani::unwind(4)]
    fn replace_hands_back_the_old_dirty_and_leaves_the_new_one() {
        let g = FbGeometry::of_area(Rect::new(0, 0, 4, 4)).unwrap();
        let mut d = Dirty::new(g);
        let n: usize = kani::any();
        kani::assume(n <= 2);
        let mut marked = [g.whole(); 2];
        let mut k = 0;
        while k < n {
            let r = Rect::new(kani::any(), kani::any(), kani::any(), kani::any());
            let Some(i) = g.clip(r) else { return };
            marked[k] = i;
            d.mark(i);
            k += 1;
        }

        let old = std::mem::replace(&mut d, Dirty::new(g));
        // res == *old(dest)
        assert!(old.geom == g && old.rects.len() == n);
        let mut k = 0;
        while k < n {
            assert!(old.rects[k] == marked[k]);
            k += 1;
        }
        // *final(dest) == src
        assert!(d.geom == g && d.rects.is_empty());
        kani::cover!(n == 2); // the two-rect case is reached
    }

    /// The same specification on a plain value.
    #[kani::proof]
    fn replace_hands_back_the_old_value_and_leaves_the_new_one() {
        let (a, b): (u64, u64) = (kani::any(), kani::any());
        let mut dest = a;
        let res = std::mem::replace(&mut dest, b);
        assert!(dest == b && res == a);
    }
}
