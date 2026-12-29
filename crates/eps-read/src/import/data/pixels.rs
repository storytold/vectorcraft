use vectorcraft_doc::cmyk::reserved;
use vectorcraft_doc::separated::{InkPlate, Separated, mixes_inks};

use super::ops::Source;
use super::{Affine, Color, ImageBlob, Obj, Rc, Res, Space, ps_err};

/// An image to decode.
pub(super) struct Spec {
    pub(super) w: usize,
    pub(super) h: usize,
    pub(super) bpc: u8,
    pub(super) space: Space,
    pub(super) decode: Vec<f64>,
    /// User space → image space.
    pub(super) matrix: Affine,
    /// One source, or one per component.
    pub(super) sources: Vec<Source>,
    /// `MaskColor` (ImageType 4): samples that are transparent.
    pub(super) mask_color: Option<Vec<u32>>,
    /// An image mask: whether its 1 bits paint.
    pub(super) stencil: Option<bool>,
    /// `Interpolate`, when the image has it: whether it is smoothed where it is enlarged.
    pub(super) interpolate: Option<bool>,
}

impl Spec {
    /// Bytes a row of `n` components takes.
    pub(super) fn row_bytes(&self, n: usize) -> usize {
        (self.w * n * usize::from(self.bpc)).div_ceil(8)
    }
}

/// Data of an ImageType 3 interleaved by row, split into the mask's and the image's: the one
/// with fewer rows gives one row before each run of the other's (`(row bytes, rows)` each).
pub(super) fn by_rows(raw: &[u8], (mrow, mh): (usize, usize), (drow, dh): (usize, usize)) -> (Vec<u8>, Vec<u8>) {
    let room = |row: usize, rows: usize| row.saturating_mul(rows).min(raw.len());
    let (mut mask, mut data) = (Vec::with_capacity(room(mrow, mh)), Vec::with_capacity(room(drow, dh)));
    let mut at = 0;
    let mut take = |into: &mut Vec<u8>, n: usize| {
        into.extend_from_slice(raw.get(at..at + n).unwrap_or_default());
        at += n;
    };
    let (blocks, masks, rows) = if mh >= dh { (dh, mh / dh.max(1), 1) } else { (mh, 1, dh / mh.max(1)) };
    for _ in 0..blocks {
        for _ in 0..masks {
            take(&mut mask, mrow);
        }
        for _ in 0..rows {
            take(&mut data, drow);
        }
    }
    (mask, data)
}

/// Data of an ImageType 3 interleaved by sample (the mask's value first, then `n` colour
/// components, `bpc` bits each, rows from whole bytes), split into the mask's and the image's.
pub(super) fn by_samples(raw: &[u8], w: usize, h: usize, n: usize, bpc: u8) -> (Vec<u8>, Vec<u8>) {
    let bpc = usize::from(bpc);
    let bit = |at: usize| raw.get(at / 8).is_some_and(|b| b & (0x80 >> (at % 8)) != 0);
    let (mrow, drow, row) = ((w * bpc).div_ceil(8), (w * n * bpc).div_ceil(8), (w * (n + 1) * bpc).div_ceil(8));
    let (mut mask, mut data) = (vec![0u8; mrow * h], vec![0u8; drow * h]);
    let put = |into: &mut [u8], at: usize| {
        if let Some(b) = into.get_mut(at / 8) {
            *b |= 0x80 >> (at % 8);
        }
    };
    for y in 0..h {
        for x in 0..w {
            let from = y * row * 8 + x * (n + 1) * bpc;
            for k in 0..bpc {
                if bit(from + k) {
                    put(&mut mask, y * mrow * 8 + x * bpc + k);
                }
            }
            for k in 0..n * bpc {
                if bit(from + bpc + k) {
                    put(&mut data, y * drow * 8 + x * n * bpc + k);
                }
            }
        }
    }
    (mask, data)
}

/// Decoded pixels.
pub(super) struct Pixels {
    pub(super) w: u32,
    pub(super) h: u32,
    /// Straight RGBA, or for an image mask a gray byte a pixel: 0 where it paints, 255 elsewhere.
    pub(super) rgba: Vec<u8>,
    /// A CMYK image's ink amounts: C, M, Y and K bytes a pixel, 0 is no ink.
    pub(super) inks: Option<Vec<u8>>,
    /// The ink amounts of an image in a DeviceN space.
    pub(super) plates: Option<Plates>,
    /// An image mask's paint: a solid one colorizes its gray pixels, a gradient or a pattern shows
    /// through them.
    pub(super) paint: Option<vectorcraft_color::Paint>,
    /// User space → these pixels.
    pub(super) matrix: Affine,
    /// The image's own samples → these pixels: a reduction when it was read at a lower resolution.
    pub(super) reduced: Affine,
    /// The same for the samples of what makes pixels transparent: an ImageType 3 mask has its own.
    pub(super) mask_reduced: Affine,
    /// The mask of an ImageType 3 that is finer than its image, over the same area: an alpha byte a
    /// pixel, and its width and height. The image's pixels are all opaque then.
    pub(super) fine_mask: Option<(Vec<u8>, u32, u32)>,
    /// `Interpolate` of the image ([`Spec::interpolate`]).
    pub(super) interpolate: Option<bool>,
    /// `Interpolate` of what makes pixels transparent: the mask of an ImageType 3, else the image.
    pub(super) mask_interpolate: Option<bool>,
}

impl Pixels {
    /// The bytes counted for its pixels.
    pub(super) fn bytes(&self) -> usize {
        self.rgba.len() + self.inks.as_ref().map_or(0, Vec::len) + self.plates.as_ref().map_or(0, Plates::bytes)
    }
}

/// The 8-bit amount stored for a decoded tint.
pub(super) fn ink_amount(tint: f64) -> u8 {
    (tint.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// What an image in a DeviceN space over CMYK lays of each ink.
pub(super) struct Plates {
    /// Its inks, in the order of the space.
    pub(super) names: Vec<Rc<str>>,
    /// The CMYK color each ink stands for at 100 %.
    pub(super) equivalents: Vec<[f32; 4]>,
    /// A byte per ink a pixel, 0 is no ink.
    pub(super) amounts: Vec<u8>,
    /// How many pixels the image has.
    pub(super) pixels: usize,
}

impl Plates {
    /// The bytes counted for the ink amounts, those not read yet included.
    pub(super) fn bytes(&self) -> usize {
        self.pixels * self.names.len()
    }

    /// Does the transform's color at the original tints agree with the stored 8-bit amounts?
    pub(super) fn mixed_in(&self, color: Color, comps: &[f64]) -> bool {
        let amounts: Vec<f32> = comps.iter().map(|&v| f32::from(ink_amount(v)) / 255.0).collect();
        matches!(color, Color::Cmyk { c, m, y, k } if mixes_inks(&amounts, &self.equivalents, [c, m, y, k]))
    }

    /// The `w` × `h` pixel image of these plates: a separated one, or a CMYK one when the space has
    /// process inks only. `None` when it can't be made. The caller counts a second set of ink
    /// bytes while the interleaved amounts are split into planes.
    pub(super) fn into_image(self, w: u32, h: u32) -> Option<ImageBlob> {
        let n = self.names.len();
        let mut plates = Vec::with_capacity(n);
        for (i, (name, cmyk)) in self.names.iter().zip(self.equivalents).enumerate() {
            let mut data: Vec<u8> = reserved(self.pixels).ok()?;
            data.extend(self.amounts.iter().skip(i).step_by(n));
            plates.push(InkPlate { name: name.to_string(), cmyk, data });
        }
        drop(self.amounts);
        let image = Separated::new(w, h, plates)?;
        if image.spots().next().is_none() {
            return image.composite().into_cmyk_tiff(None, None);
        }
        ImageBlob::separated_tiff(&image, None, &[])
    }
}

/// The data source `o` is. A string is copied: the caller counts its bytes first.
pub(super) fn source(o: &Obj) -> Res<Source> {
    Ok(match o {
        Obj::File { stream: f, .. } => Source::File(f.clone()),
        Obj::Str(s) => Source::Str(s.to_vec()),
        Obj::Array { items, .. } => Source::Proc(Obj::Array { items: items.clone(), exec: true }),
        _ => return ps_err("typecheck", "DataSource"),
    })
}

/// Do samples `raw` match `MaskColor` `m` (one value per component, or a range)?
pub(super) fn masked(m: &[u32], raw: &[u32]) -> bool {
    if m.len() == raw.len() {
        return m.iter().zip(raw).all(|(a, b)| a == b);
    }
    m.len() == raw.len() * 2
        && raw.iter().enumerate().all(|(i, v)| (m.get(2 * i).copied().unwrap_or(0)..=m.get(2 * i + 1).copied().unwrap_or(0)).contains(v))
}
