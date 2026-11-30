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
//! Buffers are 32bpp, top-down. This module has no unsafe code.

#![forbid(unsafe_code)]

use std::fmt;
use std::marker::PhantomData;

mod sealed {
    pub trait Sealed {}
}

/// A coordinate system. Sealed: only the three markers below implement it.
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
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Rect<S: Space> {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    _space: PhantomData<S>,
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

impl<S: Space> Rect<S> {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
            _space: PhantomData,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    /// Intersection; `None` when empty (touching rects do not intersect).
    pub fn intersect(&self, other: &Rect<S>) -> Option<Rect<S>> {
        let r = Rect::new(
            self.left.max(other.left),
            self.top.max(other.top),
            self.right.min(other.right),
            self.bottom.min(other.bottom),
        );
        (!r.is_empty()).then_some(r)
    }
    /// Smallest rect containing both.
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FbGeometry {
    area: Rect<Desktop>,
}

impl FbGeometry {
    /// `None` when the area is empty (nothing could be captured).
    pub fn of_area(area: Rect<Desktop>) -> Option<Self> {
        (!area.is_empty()).then_some(Self { area })
    }
    pub fn area(&self) -> Rect<Desktop> {
        self.area
    }
    pub fn width(&self) -> i32 {
        self.area.width()
    }
    pub fn height(&self) -> i32 {
        self.area.height()
    }
    pub fn stride(&self) -> usize {
        self.width() as usize * 4
    }
    pub fn bytes(&self) -> usize {
        self.stride() * self.height() as usize
    }
    /// The whole framebuffer.
    pub fn bounds(&self) -> Rect<Fb> {
        Rect::new(0, 0, self.width(), self.height())
    }
    /// The whole framebuffer, as a proven-inside rect (never empty).
    pub fn whole(&self) -> Inside {
        Inside {
            rect: self.bounds(),
            geom: *self,
        }
    }
    /// The part of `r` inside the framebuffer; `None` when nothing is.
    pub fn clip(&self, r: Rect<Fb>) -> Option<Inside> {
        r.intersect(&self.bounds())
            .map(|rect| Inside { rect, geom: *self })
    }
    /// Desktop -> framebuffer coordinates (not clipped).
    pub fn to_fb(&self, r: Rect<Desktop>) -> Rect<Fb> {
        let (dx, dy) = (self.area.left, self.area.top);
        Rect::new(r.left - dx, r.top - dy, r.right - dx, r.bottom - dy)
    }
    /// Framebuffer -> desktop coordinates (for GDI, which reads the screen).
    pub fn to_desktop(&self, r: Rect<Fb>) -> Rect<Desktop> {
        let (dx, dy) = (self.area.left, self.area.top);
        Rect::new(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy)
    }
    /// Where the output whose desktop rect is `output` sits in this framebuffer.
    pub fn placement_of(&self, output: Rect<Desktop>) -> Placement {
        Placement {
            off_x: output.left - self.area.left,
            off_y: output.top - self.area.top,
        }
    }
}

/// A non-empty framebuffer rect that lies inside its framebuffer. Only
/// `FbGeometry::clip` / `whole` and the operations here can make one.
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

impl Inside {
    pub fn rect(&self) -> Rect<Fb> {
        self.rect
    }
    pub fn geometry(&self) -> &FbGeometry {
        &self.geom
    }
    /// Union of two rects inside the same framebuffer is inside it too.
    pub fn union(&self, other: &Inside) -> Inside {
        Inside {
            rect: self.rect.union(&other.rect),
            geom: self.geom,
        }
    }
    /// The intersection, when any.
    pub fn intersect(&self, other: &Rect<Fb>) -> Option<Inside> {
        self.rect.intersect(other).map(|rect| Inside {
            rect,
            geom: self.geom,
        })
    }
    /// Byte range of row `y` (absolute) of this rect in a framebuffer-sized buffer.
    pub fn row_range(&self, y: i32) -> std::ops::Range<usize> {
        let start = y as usize * self.geom.stride() + self.rect.left as usize * 4;
        start..start + self.rect.width() as usize * 4
    }
    pub fn rows(&self) -> std::ops::Range<i32> {
        self.rect.top..self.rect.bottom
    }
}

/// Rects to publish to the change ring: only proven-inside, non-empty rects.
#[derive(Default, Debug)]
pub struct Dirty(Vec<Inside>);

impl Dirty {
    pub fn new() -> Self {
        Self(Vec::new())
    }
    pub fn mark(&mut self, r: Inside) {
        self.0.push(r);
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Inside> {
        self.0.iter()
    }
    /// Replaces everything with one rect.
    pub fn collapse_to(&mut self, r: Inside) {
        self.0.clear();
        self.0.push(r);
    }
    /// The union of all rects (None when empty).
    pub fn union(&self) -> Option<Inside> {
        self.0.iter().copied().reduce(|u, r| u.union(&r))
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// Offset from an output's local coordinates to framebuffer coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub off_x: i32,
    pub off_y: i32,
}

/// One output-local rect mapped into the framebuffer and clipped to it.
/// Only `clip_to_framebuffer` makes one, so the source origin always matches `fb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClippedRect {
    fb: Inside,
    /// matching origin in output-local coordinates
    src_x: i32,
    src_y: i32,
}

impl ClippedRect {
    pub fn fb(&self) -> Inside {
        self.fb
    }
}

/// Maps output-local rects into the framebuffer `fb` and clips them to it.
/// Empty inputs and rects fully outside are dropped.
pub fn clip_to_framebuffer(
    rects: &[Rect<Local>],
    at: Placement,
    fb: &FbGeometry,
) -> Vec<ClippedRect> {
    rects
        .iter()
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let d = Rect::<Fb>::new(
                r.left + at.off_x,
                r.top + at.off_y,
                r.right + at.off_x,
                r.bottom + at.off_y,
            );
            fb.clip(d).map(|c| ClippedRect {
                fb: c,
                src_x: c.rect.left - at.off_x,
                src_y: c.rect.top - at.off_y,
            })
        })
        .collect()
}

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
