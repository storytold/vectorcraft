//! Targa export: uncompressed true colour at 16 bits per pixel (5-5-5 and a one-bit alpha), 24 or
//! 32 (8-bit alpha), or uncompressed grayscale at 8 bits or 16 (8-bit alpha), rows bottom-up, with
//! the version 2 footer.

use super::on_white;
use super::quantize::luma;

/// Bits per pixel a true-colour Targa export can have.
pub const DEPTHS: [u8; 3] = [16, 24, 32];

/// Bits per pixel a grayscale Targa export can have.
pub const GRAY_DEPTHS: [u8; 2] = [8, 16];

/// The Targa options of a raster export.
#[derive(Clone, Debug, PartialEq)]
pub struct TgaOptions {
    /// Bits per pixel ([`DEPTHS`], or [`GRAY_DEPTHS`] when `gray`).
    pub depth: u8,
    /// Grayscale (image type 3) instead of true colour (image type 2).
    pub gray: bool,
}

impl Default for TgaOptions {
    fn default() -> Self {
        Self { depth: Self::default_depth(false), gray: false }
    }
}

impl TgaOptions {
    /// The depth a colour model starts with: 24 bits for true colour, 8 for grayscale.
    pub fn default_depth(gray: bool) -> u8 {
        if gray { 8 } else { 24 }
    }

    /// The depths the colour model can be written at.
    pub fn depths(gray: bool) -> &'static [u8] {
        if gray { &GRAY_DEPTHS } else { &DEPTHS }
    }

    /// Why these options can't be written, if they can't.
    pub fn check(&self) -> Result<(), String> {
        match (self.gray, Self::depths(self.gray).contains(&self.depth)) {
            (_, true) => Ok(()),
            (false, false) => Err(format!("Targa depth {}: 16, 24 or 32 bits per pixel", self.depth)),
            (true, false) => Err(format!("grayscale Targa depth {}: 8 or 16 bits per pixel", self.depth)),
        }
    }
}

/// Straight-alpha RGBA pixels as a Targa file. 24 bits and 8-bit grayscale blend partly
/// transparent pixels over white; at 16 bits true colour a pixel is opaque from half opacity up,
/// else transparent.
pub fn encode(rgba: &[u8], width: u32, height: u32, o: &TgaOptions) -> Result<Vec<u8>, String> {
    o.check()?;
    let (Ok(w16), Ok(h16)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(format!("{width} × {height} pixels is too large for Targa (at most 65535 pixels a side): lower the resolution"));
    };
    let (w, h) = (usize::from(w16), usize::from(h16));
    // Checked: on 32-bit targets 65535 × 65535 wraps.
    if w == 0 || h == 0 || w.checked_mul(h).and_then(|n| n.checked_mul(4)) != Some(rgba.len()) {
        return Err("Targa encoding failed: the pixel buffer doesn't match the image size".into());
    }
    let px = rgba.as_chunks::<4>().0;
    let mut out = Vec::with_capacity((w * h).saturating_mul(usize::from(o.depth / 8)).saturating_add(18 + 26));
    // No image id or colour map, uncompressed true colour (2) or grayscale (3), origin (0, 0).
    out.extend([0, 0, if o.gray { 3 } else { 2 }, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend(w16.to_le_bytes());
    out.extend(h16.to_le_bytes());
    // Bits per pixel, then the alpha bits (rows bottom-up, left to right).
    let alpha_bits = match (o.gray, o.depth) {
        (false, 16) => 1,
        (true, 16) | (false, 32) => 8,
        _ => 0,
    };
    out.extend([o.depth, alpha_bits]);
    for row in px.chunks(w).rev() {
        for p in row {
            match (o.gray, o.depth) {
                (true, 8) => out.push(luma(on_white(p))),
                (true, _) => out.extend([luma([p[0], p[1], p[2]]), p[3]]),
                (false, 16) => {
                    let v = if p[3] >= 128 {
                        let [r, g, b] = [p[0], p[1], p[2]].map(|c| u16::from(c >> 3));
                        0x8000 | r << 10 | g << 5 | b
                    } else {
                        0
                    };
                    out.extend(v.to_le_bytes());
                }
                (false, 24) => {
                    let [r, g, b] = on_white(p);
                    out.extend([b, g, r]);
                }
                _ => out.extend([p[2], p[1], p[0], p[3]]),
            }
        }
    }
    // No extension area or developer directory.
    out.extend([0; 8]);
    out.extend(b"TRUEVISION-XFILE.\0");
    Ok(out)
}
