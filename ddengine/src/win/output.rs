// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! One monitor ("output") that intersects the capture area: its DXGI Desktop
//! Duplication when it could be created, and the copy of each acquired frame
//! into the clean buffer (ADR-0002, ADR-0005).
//!
//! Rules held by types:
//! - `Capture::Dxgi(DxgiDup) | Capture::Gdi`: `acquire_into`, `width` and
//!   `height` exist only on `DxgiDup`, so they cannot be called for an output
//!   on GDI. A half-built duplication cannot exist: `DxgiDup::create` returns
//!   a complete value or an error.
//! - `DupError` says *what* failed (rotation, device, duplication, format,
//!   staging) with the values involved; its `Display` is the log text and
//!   `retryable()` tells a transient failure from a permanent one.
//! - `FrameState`: the count of skipped black frames exists only while the
//!   first frame is awaited.
//! - The acquired frame and the mapped staging texture are guard values
//!   (`AcquiredFrame`, `Mapped`). Every return path releases them, in the
//!   right order: `Mapped` borrows the frame, so the frame cannot be released
//!   while the staging texture is still mapped (releasing it earlier can give
//!   stale or corrupt pixels). That Map waits for the GPU copies is a D3D
//!   rule, not a type.

use std::marker::PhantomData;

use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER, HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_MOVE_RECT, DXGI_OUTPUT_DESC,
    IDXGIAdapter1, IDXGIOutput, IDXGIOutput1, IDXGIOutput5, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::Interface;

use super::util::{hr, rect_in};
use crate::geometry::{self, Desktop, Dirty, FbGeometry, Inside, Local, Rect};
use std::fmt;

pub const MAX_BLACK_SKIPS: u32 = 20; // all-black first frames ignored before accepting (ADR-0005)
pub const MAX_DIRTY_RECTS: usize = 128; // more move/dirty rects than this -> copy the whole frame
pub const BLACK_SAMPLE_GRID: u32 = 32; // black check samples a 32x32 grid

/// Why a duplication could not be created; the caller falls back to GDI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DupError {
    Rotated { ai: u32, oi: u32, rotation: i32 },
    DeviceFailed { ai: u32, hr: u32 },
    DuplicateFailed { ai: u32, oi: u32, hr: u32 },
    NotBgra { ai: u32, oi: u32, format: i32 },
    StagingFailed { hr: u32 },
}

impl DupError {
    /// false: rotated / not BGRA, this output stays on GDI; true: may be
    /// transient, the owner schedules a recreate.
    pub fn retryable(&self) -> bool {
        !matches!(self, Self::Rotated { .. } | Self::NotBgra { .. })
    }
}

impl fmt::Display for DupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Rotated { ai, oi, rotation } => {
                write!(f, "output {ai}/{oi} rotated ({rotation})")
            }
            Self::DeviceFailed { ai, hr } => {
                write!(f, "D3D11CreateDevice(adapter {ai}) failed 0x{hr:08x}")
            }
            Self::DuplicateFailed { ai, oi, hr } => {
                write!(f, "DuplicateOutput {ai}/{oi} failed 0x{hr:08x}")
            }
            Self::NotBgra { ai, oi, format } => {
                write!(f, "output {ai}/{oi} format {format} not BGRA")
            }
            Self::StagingFailed { hr } => write!(f, "CreateTexture2D(staging) failed 0x{hr:08x}"),
        }
    }
}

/// Whether the next frame must be copied completely.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameState {
    /// Right after (re)creation: copy the whole frame; an all-black one is
    /// skipped up to MAX_BLACK_SKIPS times (ADR-0005).
    AwaitingFirst { black_skips: u32 },
    /// Only the reported move / dirty rects.
    Streaming,
}

/// D3D11 device of one adapter, shared by its outputs (created on first use).
#[derive(Default)]
pub struct AdapterDevice {
    dev: Option<(ID3D11Device, ID3D11DeviceContext)>,
}

pub enum Capture {
    Dxgi(DxgiDup),
    Gdi, // rotated / non-BGRA / duplication failed (the owner drives retries)
}

pub struct CaptureOutput {
    /// desktop coordinates of the monitor
    pub desk: Rect<Desktop>,
    /// the part inside the capture area
    pub fb: Inside,
    pub capture: Capture,
}

impl CaptureOutput {
    pub fn is_dxgi(&self) -> bool {
        matches!(self.capture, Capture::Dxgi(_))
    }
}

pub struct DxgiDup {
    _dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dup: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    w: u32,
    h: u32,
    state: FrameState,
    meta: Vec<u8>, // GetFrameMoveRects / GetFrameDirtyRects buffer
}

/// Result of one `acquire_into`. `pointer_moved` is reported also when the
/// call fails or returns early.
pub struct Acquired {
    pub pointer_moved: bool,
    pub status: windows::core::Result<()>,
}

impl DxgiDup {
    /// Device (shared per adapter, created on first use) -> duplication
    /// (DuplicateOutput1 with BGRA, else DuplicateOutput) -> format check ->
    /// staging texture.
    pub fn create(
        adapter: &IDXGIAdapter1,
        device: &mut AdapterDevice,
        out: &IDXGIOutput,
        od: &DXGI_OUTPUT_DESC,
        (ai, oi): (u32, u32),
    ) -> Result<DxgiDup, DupError> {
        if od.Rotation != DXGI_MODE_ROTATION_IDENTITY
            && od.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED
        {
            return Err(DupError::Rotated {
                ai,
                oi,
                rotation: od.Rotation.0,
            });
        }
        let (dev, ctx) = match &device.dev {
            Some(d) => d.clone(),
            None => {
                let d = create_device(adapter)
                    .map_err(|e| DupError::DeviceFailed { ai, hr: hr(&e) })?;
                device.dev.insert(d).clone()
            }
        };

        // Prefer DuplicateOutput1 with an explicit BGRA format (HDR safe).
        // SAFETY: COM calls on valid interfaces
        let dup = unsafe {
            out.cast::<IDXGIOutput5>()
                .and_then(|o5| o5.DuplicateOutput1(&dev, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM]))
                .or_else(|_| {
                    out.cast::<IDXGIOutput1>()
                        .and_then(|o1| o1.DuplicateOutput(&dev))
                })
        }
        .map_err(|e| {
            // E_ACCESSDENIED: secure desktop not accessible right now,
            // DXGI_ERROR_NOT_CURRENTLY_AVAILABLE: too many duplications,
            // DXGI_ERROR_UNSUPPORTED: e.g. some RDP / hybrid GPU setups.
            DupError::DuplicateFailed { ai, oi, hr: hr(&e) }
        })?;

        // SAFETY: valid interface
        let dd = unsafe { dup.GetDesc() };
        if dd.ModeDesc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return Err(DupError::NotBgra {
                ai,
                oi,
                format: dd.ModeDesc.Format.0,
            });
        }
        let (w, h) = (dd.ModeDesc.Width, dd.ModeDesc.Height);

        let td = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        // SAFETY: valid descriptor and out-parameter
        unsafe { dev.CreateTexture2D(&td, None, Some(&mut staging)) }
            .and_then(|()| staging.ok_or_else(|| E_POINTER.into()))
            .map(|staging| DxgiDup {
                _dev: dev,
                ctx,
                dup,
                staging,
                w,
                h,
                state: FrameState::AwaitingFirst { black_skips: 0 },
                meta: Vec::new(),
            })
            .map_err(|e| DupError::StagingFailed { hr: hr(&e) })
    }

    pub fn width(&self) -> u32 {
        self.w
    }
    pub fn height(&self) -> u32 {
        self.h
    }

    /// Waits up to `timeout_ms` for the next frame and copies its changed
    /// region (or the whole frame after (re)creation) into `clean`, laid out
    /// as `fb`. `desk` is this output's desktop rect. Appends the written
    /// rects to `fb_rects`. Ok with nothing written on timeout, pointer-only
    /// frames and skipped all-black first frames; an error (e.g.
    /// DXGI_ERROR_ACCESS_LOST) means the duplication must be recreated.
    pub fn acquire_into(
        &mut self,
        timeout_ms: u32,
        fb: &FbGeometry,
        desk: Rect<Desktop>,
        clean: &mut [u8],
        fb_rects: &mut Dirty,
    ) -> Acquired {
        let mut fi = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        // SAFETY: valid out-parameters
        match unsafe { self.dup.AcquireNextFrame(timeout_ms, &mut fi, &mut res) } {
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                return Acquired {
                    pointer_moved: false,
                    status: Ok(()),
                };
            }
            Err(e) => {
                return Acquired {
                    pointer_moved: false,
                    status: Err(e),
                };
            }
            Ok(()) => {}
        }
        let frame = AcquiredFrame { dup: &self.dup }; // ReleaseFrame on every path below
        let pointer_moved = fi.LastMouseUpdateTime != 0;
        let done = |status| Acquired {
            pointer_moved,
            status,
        };

        // LastPresentTime == 0: only the pointer changed, the image may not be
        // valid yet (this is the classic "black first frame" trap).
        if fi.LastPresentTime == 0 {
            return done(Ok(()));
        }
        let tex = match res
            .ok_or_else(|| windows::core::Error::from(E_POINTER))
            .and_then(|r| r.cast::<ID3D11Texture2D>())
        {
            Ok(t) => t,
            Err(e) => return done(Err(e)),
        };

        let mut rects: Vec<Rect<Local>> = Vec::new(); // output-local
        let awaiting_first = matches!(self.state, FrameState::AwaitingFirst { .. });
        let full = awaiting_first || collect_frame_rects(&frame, &fi, &mut self.meta, &mut rects);
        copy_frame_to_staging(
            &self.ctx,
            &self.staging,
            &tex,
            full,
            (self.w, self.h),
            &mut rects,
        );

        // Map first (waits for the GPU copies); the frame is released after.
        let mapped = match Mapped::map(&frame, &self.ctx, &self.staging, (self.w, self.h)) {
            Ok(m) => m,
            Err(e) => return done(Err(e)),
        };
        drop(tex);

        // Some drivers hand out an all-black first frame right after a desktop
        // switch. Keep the GDI fill instead of overwriting it (bounded retries,
        // so a genuinely black screen is still accepted).
        if let FrameState::AwaitingFirst { black_skips } = &mut self.state {
            if *black_skips < MAX_BLACK_SKIPS && mapped.looks_black() {
                *black_skips += 1;
                return done(Ok(()));
            }
        }

        let at = fb.placement_of(desk);
        for cr in geometry::clip_to_framebuffer(&rects, at, fb) {
            if geometry::copy_clipped(clean, mapped.bytes(), mapped.pitch, &cr) {
                fb_rects.mark(cr.fb());
            } else {
                dlog!(
                    "a changed rect lies outside the mapped frame, skipped: {:?}",
                    cr.fb()
                );
            }
        }
        drop(mapped); // Unmap
        drop(frame); // ReleaseFrame
        self.state = FrameState::Streaming;
        done(Ok(()))
    }
}

fn create_device(
    adapter: &IDXGIAdapter1,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    const LEVELS: [D3D_FEATURE_LEVEL; 4] = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let try_levels = |levels: &[D3D_FEATURE_LEVEL]| -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
        let (mut dev, mut ctx, mut fl) = (None, None, D3D_FEATURE_LEVEL::default());
        // SAFETY: valid arguments and out-parameters
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(levels),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                Some(&mut fl),
                Some(&mut ctx),
            )
        }?;
        match (dev, ctx) {
            (Some(d), Some(c)) => Ok((d, c)),
            _ => Err(windows::core::Error::from(E_POINTER)),
        }
    };
    match try_levels(&LEVELS) {
        Err(e) if e.code() == E_INVALIDARG => try_levels(&LEVELS[1..]), // 11_1 unknown on old runtimes
        r => r,
    }
}

/// An acquired frame; `ReleaseFrame` on drop.
struct AcquiredFrame<'d> {
    dup: &'d IDXGIOutputDuplication,
}

impl Drop for AcquiredFrame<'_> {
    fn drop(&mut self) {
        // SAFETY: a frame is held (AcquireNextFrame succeeded)
        let _ = unsafe { self.dup.ReleaseFrame() };
    }
}

/// The staging texture mapped for reading; `Unmap` on drop. Borrows the
/// frame it was copied from, so the frame outlives the mapping.
struct Mapped<'f> {
    ctx: &'f ID3D11DeviceContext,
    staging: &'f ID3D11Texture2D,
    data: *const u8,
    pitch: usize,
    w: u32,
    h: u32,
    _frame: PhantomData<&'f AcquiredFrame<'f>>,
}

impl<'f> Mapped<'f> {
    fn map(
        _frame: &'f AcquiredFrame<'_>,
        ctx: &'f ID3D11DeviceContext,
        staging: &'f ID3D11Texture2D,
        (w, h): (u32, u32),
    ) -> windows::core::Result<Mapped<'f>> {
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: valid resource and out-parameter
        unsafe { ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m)) }?;
        Ok(Mapped {
            ctx,
            staging,
            data: m.pData.cast(),
            pitch: m.RowPitch as usize,
            w,
            h,
            _frame: PhantomData,
        })
    }

    /// The mapped image: `h` rows of `pitch` bytes (the last row only `w*4`).
    fn bytes(&self) -> &[u8] {
        let len = if self.h == 0 {
            0
        } else {
            (self.h as usize - 1) * self.pitch + self.w as usize * 4
        };
        // SAFETY: Map returned at least that many readable bytes; valid until Unmap (drop).
        unsafe { std::slice::from_raw_parts(self.data, len) }
    }

    /// true when a sparse sample of the frame is pure black
    fn looks_black(&self) -> bool {
        let (w, h, g) = (self.w as usize, self.h as usize, BLACK_SAMPLE_GRID as usize);
        if w == 0 || h == 0 {
            return true;
        }
        let b = self.bytes();
        (0..g).all(|sy| {
            let y = (h - 1) * sy / (g - 1);
            (0..g).all(|sx| {
                let x = (w - 1) * sx / (g - 1);
                let p = y * self.pitch + x * 4;
                b[p..p + 3] == [0, 0, 0]
            })
        })
    }
}

impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        // SAFETY: mapped in `map`
        unsafe { self.ctx.Unmap(self.staging, 0) };
    }
}

/// Move + dirty rects of the acquired frame (output-local). Returns true when
/// the whole frame must be copied instead (no metadata, too many rects, failure).
fn collect_frame_rects(
    frame: &AcquiredFrame<'_>,
    fi: &DXGI_OUTDUPL_FRAME_INFO,
    meta: &mut Vec<u8>,
    rects: &mut Vec<Rect<Local>>,
) -> bool {
    let size = fi.TotalMetadataBufferSize as usize;
    if size == 0 {
        return true;
    }
    if meta.len() < size {
        meta.resize(size, 0);
    }
    let mut used = 0u32;
    // SAFETY: the buffer is meta.len() bytes; the API writes at most that
    let moved = unsafe {
        frame
            .dup
            .GetFrameMoveRects(meta.len() as u32, meta.as_mut_ptr().cast(), &mut used)
    };
    if moved.is_err() {
        return true;
    }
    let n = used as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>();
    for i in 0..n {
        // SAFETY: i < n records were written; read unaligned (Vec<u8> buffer)
        let mv = unsafe {
            std::ptr::read_unaligned(meta.as_ptr().cast::<DXGI_OUTDUPL_MOVE_RECT>().add(i))
        };
        rects.push(rect_in(mv.DestinationRect)); // reported as plain blits
    }
    let mut dirty = 0u32;
    // SAFETY: as above
    let got = unsafe {
        frame
            .dup
            .GetFrameDirtyRects(meta.len() as u32, meta.as_mut_ptr().cast(), &mut dirty)
    };
    if got.is_err() {
        return true;
    }
    for i in 0..dirty as usize / size_of::<RECT>() {
        // SAFETY: as above
        let r = unsafe { std::ptr::read_unaligned(meta.as_ptr().cast::<RECT>().add(i)) };
        rects.push(rect_in(r));
    }
    rects.len() > MAX_DIRTY_RECTS
}

/// GPU copy of the frame (whole, or the given rects clipped to the output) into
/// the staging texture. On `full` the rects become the whole output.
fn copy_frame_to_staging(
    ctx: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    tex: &ID3D11Texture2D,
    full: bool,
    (w, h): (u32, u32),
    rects: &mut Vec<Rect<Local>>,
) {
    let whole = Rect::<Local>::new(0, 0, w as i32, h as i32);
    if full {
        *rects = vec![whole];
        // SAFETY: same-size textures of the same format
        unsafe { ctx.CopyResource(staging, tex) };
        return;
    }
    for r in rects.iter_mut() {
        let Some(c) = r.intersect(&whole) else {
            *r = Rect::new(0, 0, 0, 0); // dropped by clip_to_framebuffer
            continue;
        };
        *r = c;
        let bx = D3D11_BOX {
            left: c.left as u32,
            top: c.top as u32,
            front: 0,
            right: c.right as u32,
            bottom: c.bottom as u32,
            back: 1,
        };
        // SAFETY: the box lies inside both textures
        unsafe {
            ctx.CopySubresourceRegion(
                staging,
                0,
                c.left as u32,
                c.top as u32,
                0,
                tex,
                0,
                Some(&bx),
            )
        };
    }
}
