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
//! - `Dirty` is the list of rects to publish; it only accepts `Inside`, so an
//!   empty or out-of-range rect can never reach the change ring.
//! - `FbGeometry` is only constructible with a positive width and height.
//! - Framebuffer-sized buffers take the geometry (inside `Inside`) instead of
//!   a stride, so the stride can never disagree with the layout.
//!
//! Rules proved by Verus (docs/testing.md §1.1): `Inside` is a type invariant,
//! and every row of an `Inside` lies inside a framebuffer-sized buffer.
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
    #[verus_spec(r =>
        requires i32::MIN <= self.right - self.left <= i32::MAX
        ensures r == self.right - self.left
    )]
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    #[verus_spec(r =>
        requires i32::MIN <= self.bottom - self.top <= i32::MAX
        ensures r == self.bottom - self.top
    )]
    pub fn height(&self) -> i32 {
        self.bottom - self.top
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

/// The framebuffer that covers the desktop rect `area`: 32bpp, top-down, rows
/// of width*4 bytes without padding (winvnc's layout). Width and height are
/// positive (see `of_area`).
#[verus_verify]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FbGeometry {
    area: Rect<Desktop>,
}

#[verus_verify]
impl FbGeometry {
    /// `None` when the area is empty (nothing could be captured).
    /// The coordinates are assumed to lie within -32768..=32767 (unchecked
    /// here; Windows keeps the virtual screen within that range).
    #[verus_spec(g =>
        requires
            in_coord(area.left), in_coord(area.top), in_coord(area.right), in_coord(area.bottom),
        ensures
            g == if area.empty() { None } else { Some(FbGeometry::of(area)) }
    )]
    pub fn of_area(area: Rect<Desktop>) -> Option<Self> {
        if area.is_empty() {
            None
        } else {
            Some(Self { area })
        }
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
    /// (Size of a framebuffer-sized buffer. In the 32-bit DLL it can exceed
    /// usize: docs/known-issues.md, KI-14.)
    #[verus_spec(r =>
        requires self.fits()
        ensures r == self.w() * 4 * self.h()
    )]
    pub fn bytes(&self) -> usize {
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
    /// Desktop -> framebuffer coordinates (not clipped).
    #[verus_spec(
        requires
            in_coord(r.left), in_coord(r.top), in_coord(r.right), in_coord(r.bottom)
    )]
    pub fn to_fb(&self, r: Rect<Desktop>) -> Rect<Fb> {
        proof! { use_type_invariant(self); }
        let (dx, dy) = (self.area.left, self.area.top);
        Rect::new(r.left - dx, r.top - dy, r.right - dx, r.bottom - dy)
    }
    /// Framebuffer -> desktop coordinates (for GDI, which reads the screen).
    #[verus_spec(
        requires
            -65535 <= r.left <= 65535, -65535 <= r.top <= 65535,
            -65535 <= r.right <= 65535, -65535 <= r.bottom <= 65535
    )]
    pub fn to_desktop(&self, r: Rect<Fb>) -> Rect<Desktop> {
        proof! { use_type_invariant(self); }
        let (dx, dy) = (self.area.left, self.area.top);
        Rect::new(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy)
    }
    /// Where the output whose desktop rect is `output` sits in this framebuffer.
    #[verus_spec(p =>
        requires
            in_coord(output.left), in_coord(output.top)
        ensures
            p.off_x == output.left - self.area_spec().left,
            p.off_y == output.top - self.area_spec().top,
            -65535 <= p.off_x <= 65535, -65535 <= p.off_y <= 65535
    )]
    pub fn placement_of(&self, output: Rect<Desktop>) -> Placement {
        proof! { use_type_invariant(self); }
        Placement {
            off_x: output.left - self.area.left,
            off_y: output.top - self.area.top,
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
    #[verus_spec(u =>
        requires self.g() == other.g()
        ensures u.g() == self.g(), u.r() == self.r().join(other.r())
    )]
    pub fn union(&self, other: &Inside) -> Inside {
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
    /// Byte range of row `y` (absolute) of this rect in a framebuffer-sized buffer.
    /// (Stride first, as in `FbGeometry::bytes`.)
    #[verus_spec(rg =>
        requires
            self.r().top <= y < self.r().bottom,
            self.g().fits(),
        ensures
            rg.start < rg.end,
            self.g().w() * 4 * y <= rg.start,
            rg.end <= self.g().w() * 4 * (y + 1),
            rg.end <= self.g().w() * 4 * self.g().h(),
    )]
    pub fn row_range(&self, y: i32) -> std::ops::Range<usize> {
        proof! {
            use_type_invariant(self);
            lemma_row_in_buffer(self.geom.w() * 4, y as int, self.geom.h());
        }
        let start = self.geom.stride() * y as usize + self.rect.left as usize * 4;
        start..start + self.rect.width() as usize * 4
    }
    #[verus_spec(r => ensures r.start == self.r().top, r.end == self.r().bottom)]
    pub fn rows(&self) -> std::ops::Range<i32> {
        self.rect.top..self.rect.bottom
    }
}

/// Rects to publish to the change ring: only proven-inside, non-empty rects.
#[verus_verify]
#[derive(Default, Debug)]
pub struct Dirty(Vec<Inside>);

#[verus_verify]
impl Dirty {
    #[verus_spec(d => ensures d@.len() == 0)]
    pub fn new() -> Self {
        Self(Vec::new())
    }
    #[verus_spec(ensures final(self)@ == old(self)@.push(r))]
    pub fn mark(&mut self, r: Inside) {
        self.0.push(r);
    }
    #[verus_spec(b => ensures b == (self@.len() == 0))]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    #[verus_spec(n => ensures n == self@.len())]
    pub fn len(&self) -> usize {
        self.0.len()
    }
    #[verus_spec(r => requires k < self@.len() ensures r == self@[k as int])]
    pub fn get(&self, k: usize) -> Inside {
        self.0[k]
    }
    #[verus_verify(external)]
    pub fn iter(&self) -> impl Iterator<Item = &Inside> {
        self.0.iter()
    }
    /// Replaces everything with one rect.
    #[verus_spec(ensures final(self)@ == seq![r])]
    pub fn collapse_to(&mut self, r: Inside) {
        self.0.clear();
        self.0.push(r);
    }
    /// The union of all rects (None when empty).
    /// (All rects are assumed to belong to one framebuffer; `Inside::union`
    /// relies on it.)
    #[verus_spec(u =>
        requires
            forall|k: int| 0 <= k < self@.len() ==> (#[trigger] self@[k]).g() == self@[0].g(),
        ensures
            match u {
                Some(u) => self@.len() > 0 && u.g() == self@[0].g(),
                None => self@.len() == 0,
            }
    )]
    pub fn union(&self) -> Option<Inside> {
        if self.0.is_empty() {
            return None;
        }
        let mut u = self.0[0];
        let mut k = 1;
        #[cfg_attr(verus_only, verus_spec(
            invariant
                1 <= k <= self@.len(),
                u.g() == self@[0].g(),
                forall|k: int| 0 <= k < self@.len() ==> (#[trigger] self@[k]).g() == self@[0].g(),
            decreases self@.len() - k
        ))]
        while k < self.0.len() {
            u = u.union(&self.0[k]);
            k += 1;
        }
        Some(u)
    }
    #[verus_spec(ensures final(self)@.len() == 0)]
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// Offset from an output's local coordinates to framebuffer coordinates.
#[verus_verify]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub off_x: i32,
    pub off_y: i32,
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
/// Empty inputs and rects fully outside are dropped.
#[verus_spec(out =>
    requires
        forall|k: int| 0 <= k < rects@.len() ==> #[trigger] local_in_coord(rects@[k]),
        -65535 <= at.off_x <= 65535, -65535 <= at.off_y <= 65535,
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
    let mut k = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            k <= rects@.len(),
            out@.len() <= k,
            forall|k: int| 0 <= k < rects@.len() ==> #[trigger] local_in_coord(rects@[k]),
            -65535 <= at.off_x <= 65535, -65535 <= at.off_y <= 65535,
            forall|o: int| 0 <= o < out@.len() ==> (#[trigger] out@[o]).fb_spec().g() == *fb
                && exists|k: int| 0 <= k < rects@.len() && #[trigger] reads_inside(rects@[k], out@[o]),
        decreases rects@.len() - k
    ))]
    while k < rects.len() {
        let r = &rects[k];
        if !r.is_empty() {
            proof! { assert(local_in_coord(rects@[k as int])); }
            let d = Rect::<Fb>::new(
                r.left + at.off_x,
                r.top + at.off_y,
                r.right + at.off_x,
                r.bottom + at.off_y,
            );
            if let Some(c) = fb.clip(d) {
                proof! { use_type_invariant(&c); }
                let cr = ClippedRect {
                    fb: c,
                    src_x: c.rect.left - at.off_x,
                    src_y: c.rect.top - at.off_y,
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

/// Desktop coordinates are assumed to lie within this range.
pub open spec fn in_coord(v: i32) -> bool {
    -32768 <= v <= 32767
}

pub open spec fn local_in_coord(r: Rect<Local>) -> bool {
    in_coord(r.left) && in_coord(r.top) && in_coord(r.right) && in_coord(r.bottom)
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
        !self.area.empty() && in_coord(self.area.left) && in_coord(self.area.top)
            && in_coord(self.area.right) && in_coord(self.area.bottom)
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
    /// A framebuffer-sized buffer's size fits in usize. Always true on 64
    /// bits (`lemma_fits_on_64_bits`); not on 32 bits (KI-14).
    pub open spec fn fits(&self) -> bool {
        self.w() * 4 * self.h() <= usize::MAX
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
    pub closed spec fn view(&self) -> Seq<Inside> {
        self.0@
    }
}

impl ClippedRect {
    pub closed spec fn fb_spec(&self) -> Inside {
        self.fb
    }
}

/// The source rows `copy_clipped` reads for `c` lie inside `l`.
pub closed spec fn reads_inside(l: Rect<Local>, c: ClippedRect) -> bool {
    let f = c.fb.r();
    l.left <= c.src_x && c.src_x + (f.right - f.left) <= l.right
        && l.top <= c.src_y && c.src_y + (f.bottom - f.top) <= l.bottom
}

/// On 64 bits every framebuffer's size fits in usize (on 32 bits it need not:
/// KI-14).
pub proof fn lemma_fits_on_64_bits(tracked g: &FbGeometry)
    requires
        usize::MAX == u64::MAX,
    ensures
        g.fits(),
{
    use_type_invariant(g);
    let (w, h) = (g.w(), g.h());
    assert(w * 4 * h <= 65535 * 4 * 65535) by (nonlinear_arith)
        requires
            1 <= w <= 65535,
            1 <= h <= 65535,
    ;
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

/// Copies the rows of `r` between two framebuffer-sized buffers.
pub fn copy_rows(dst: &mut [u8], src: &[u8], r: &Inside) {
    for y in r.rows() {
        let range = r.row_range(y);
        dst[range.clone()].copy_from_slice(&src[range]);
    }
}

/// Copies one clipped rect from a source image with its own row pitch (e.g. a
/// mapped D3D11 staging texture, RowPitch >= width*4) into a framebuffer-sized
/// buffer. Source origin is (cr.src_x, cr.src_y).
pub fn copy_clipped(dst: &mut [u8], src: &[u8], src_pitch: usize, cr: &ClippedRect) {
    let row_bytes = cr.fb.rect.width() as usize * 4;
    for (i, y) in cr.fb.rows().enumerate() {
        let s = (cr.src_y as usize + i) * src_pitch + cr.src_x as usize * 4;
        dst[cr.fb.row_range(y)].copy_from_slice(&src[s..s + row_bytes]);
    }
}

/// Compares `r` between two framebuffer-sized buffers in tiles of `tile` px
/// and returns the differing tiles (clipped to r). Pure comparison; the caller copies.
pub fn diff_tiles(a: &[u8], b: &[u8], r: &Inside, tile: i32) -> Vec<Inside> {
    let mut changed = Vec::new();
    let (rc, geom) = (r.rect, r.geom);
    let mut ty = rc.top;
    while ty < rc.bottom {
        let mut tx = rc.left;
        while tx < rc.right {
            let t = Inside {
                rect: Rect::new(
                    tx,
                    ty,
                    (tx + tile).min(rc.right),
                    (ty + tile).min(rc.bottom),
                ),
                geom,
            };
            let differs = t.rows().any(|y| {
                let range = t.row_range(y);
                a[range.clone()] != b[range]
            });
            if differs {
                changed.push(t);
            }
            tx += tile;
        }
        ty += tile;
    }
    changed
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
        copy_rows(&mut dst, &src, &g.clip(Rect::new(2, 1, 5, 3)).unwrap());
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
        copy_clipped(&mut dst, &src, pitch, &cr);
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
    fn geo_09_dirty_union_and_collapse() {
        let g = fb(100, 100);
        let mut d = Dirty::new();
        assert!(d.union().is_none());
        d.mark(g.clip(Rect::new(0, 0, 10, 10)).unwrap());
        d.mark(g.clip(Rect::new(50, 60, 70, 90)).unwrap());
        assert_eq!(d.union().unwrap().rect(), Rect::new(0, 0, 70, 90));
        d.collapse_to(g.whole());
        assert_eq!(d.len(), 1);
    }
}
