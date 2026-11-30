// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! What ddtest does with the framebuffer it reads: the black-pixel share and
//! the BMP snapshot. The framebuffer is 32bpp BGRX, top-down, rows of width*4
//! bytes (the layout winvnc expects).

use std::io::{self, Write};

/// One pixel in `SAMPLE_STEP` is looked at.
pub const SAMPLE_STEP: usize = 7;

/// Share of pure black pixels (B, G and R all 0; the fourth byte is ignored),
/// in percent, from a sample of every `SAMPLE_STEP`-th pixel.
pub fn black_percent(px: &[u8]) -> f64 {
    let total = px.len() / 4;
    if total == 0 {
        return 0.0;
    }
    let black = (0..total)
        .step_by(SAMPLE_STEP)
        .filter(|i| px[i * 4..i * 4 + 3] == [0, 0, 0])
        .count();
    100.0 * (black * SAMPLE_STEP) as f64 / total as f64
}

const FILE_HEADER: u32 = 14; // BITMAPFILEHEADER, packed
const INFO_HEADER: u32 = 40; // BITMAPINFOHEADER

/// The two headers of a 32bpp top-down BMP of `w` x `h` pixels.
pub fn bmp_header(w: i32, h: i32) -> [u8; 54] {
    let image = (w as u32) * (h as u32) * 4;
    let off_bits = FILE_HEADER + INFO_HEADER;
    let mut b = [0u8; 54];
    b[0..2].copy_from_slice(b"BM");
    b[2..6].copy_from_slice(&(off_bits + image).to_le_bytes()); // bfSize
    b[10..14].copy_from_slice(&off_bits.to_le_bytes()); // bfOffBits
    b[14..18].copy_from_slice(&INFO_HEADER.to_le_bytes()); // biSize
    b[18..22].copy_from_slice(&w.to_le_bytes()); // biWidth
    b[22..26].copy_from_slice(&(-h).to_le_bytes()); // biHeight < 0: top-down
    b[26..28].copy_from_slice(&1u16.to_le_bytes()); // biPlanes
    b[28..30].copy_from_slice(&32u16.to_le_bytes()); // biBitCount
    // biCompression = BI_RGB (0) and the remaining fields stay 0
    b
}

/// Writes `px` (w*h*4 bytes) as a BMP.
pub fn write_bmp(out: &mut impl Write, px: &[u8], w: i32, h: i32) -> io::Result<()> {
    out.write_all(&bmp_header(w, h))?;
    out.write_all(px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_percent_of_all_black_and_all_white() {
        assert!((black_percent(&[0u8; 700 * 4]) - 100.0).abs() < 1e-9);
        assert_eq!(black_percent(&[255u8; 700 * 4]), 0.0);
        assert_eq!(black_percent(&[]), 0.0);
    }

    #[test]
    fn black_percent_ignores_the_fourth_byte_and_samples_every_seventh_pixel() {
        // only pixels 0, 7, 14, ... are looked at
        let mut px = vec![255u8; 70 * 4];
        px[0..4].copy_from_slice(&[0, 0, 0, 0xFF]); // pixel 0: black, alpha set
        px[4..8].copy_from_slice(&[0, 0, 0, 0]); // pixel 1: black but not sampled
        assert!((black_percent(&px) - 10.0).abs() < 1e-9); // 1 of 10 samples
    }

    #[test]
    fn bmp_header_fields() {
        let h = bmp_header(1920, 1080);
        assert_eq!(&h[0..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(h[2..6].try_into().unwrap()),
            54 + 1920 * 1080 * 4
        );
        assert_eq!(u32::from_le_bytes(h[10..14].try_into().unwrap()), 54);
        assert_eq!(u32::from_le_bytes(h[14..18].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(h[18..22].try_into().unwrap()), 1920);
        assert_eq!(i32::from_le_bytes(h[22..26].try_into().unwrap()), -1080);
        assert_eq!(u16::from_le_bytes(h[28..30].try_into().unwrap()), 32);
        assert_eq!(u32::from_le_bytes(h[30..34].try_into().unwrap()), 0); // BI_RGB
    }

    #[test]
    fn write_bmp_is_header_plus_pixels() {
        let px = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut out = Vec::new();
        write_bmp(&mut out, &px, 2, 1).unwrap();
        assert_eq!(out.len(), 54 + 8);
        assert_eq!(&out[54..], &px);
    }
}
