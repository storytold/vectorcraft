use kurbo::Rect;
use vectorcraft_doc::ColorMode;
use vectorcraft_doc::cmyk::reserved;
use vectorcraft_doc::separated::{InkPlate, Separated, mixes_inks};

use super::ops::Source;
use super::{Affine, Color, ColorCounts, Counted, HashMap, ImageBlob, Obj, Paint, PsError, Rc, Res, Space, Table, Tones, ps_err};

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
    /// The transfer functions its colors go through.
    pub(super) tones: Option<Tones>,
}

impl Spec {
    /// Bytes a row of `n` components takes.
    pub(super) fn row_bytes(&self, n: usize) -> usize {
        (self.w * n * usize::from(self.bpc)).div_ceil(8)
    }
}

/// The samples of an image, read from its sources. Its pixels aren't made yet.
pub(super) struct Samples {
    /// The image, without its sources.
    pub(super) image: Spec,
    /// The data of each source.
    pub(super) planes: Vec<Vec<u8>>,
    /// The bytes counted for the planes.
    pub(super) bytes: usize,
    /// Do the planes have only the rows that an image read at a lower resolution takes?
    pub(super) rows_kept: bool,
    /// The bytes a row takes in a plane.
    pub(super) row: usize,
    /// The samples of a pixel.
    pub(super) n: usize,
    /// The bits of a sample.
    pub(super) bpc: usize,
    /// The space the samples are in: a JPEG's own when its channels aren't the components of the image's.
    pub(super) space: Space,
    /// Are they in the image's own space, which its Decode array is for?
    pub(super) as_declared: bool,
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

/// How the samples of an image become the colors of its pixels.
pub(super) struct ImageColors {
    /// The space the colors are in: for an image in indexed colors, the base of its space.
    pub(super) space: Rc<Space>,
    /// The table of an image in indexed colors, and its last index.
    pub(super) table: Option<(Rc<Counted<Table>>, usize)>,
    /// What a sample of 0 and one of `max` stand for, for each sample of a pixel.
    decode: Vec<f64>,
    /// The greatest value a sample can have.
    max: f64,
    /// Are the samples 8-bit amounts of gray or RGB, which show with no color conversion: as they are, or as
    /// the transfer functions change them ([`Self::as_sample`])?
    pub(super) as_stored: bool,
    /// Are the colors tints of one ink? Its pixels are gray then: white without ink, black in all of it.
    pub(super) one_ink: bool,
    /// The transfer functions the colors go through.
    pub(super) tones: Option<Tones>,
    /// The components of the color read last ([`Self::read`]), in `space`.
    pub(super) comps: Vec<f64>,
    /// [`Pixels::inks`] of the pixels read so far.
    pub(super) inks: Option<Vec<u8>>,
    /// [`Pixels::plates`] of the pixels read so far.
    pub(super) plates: Option<Plates>,
    /// What the samples of the pixels read so far show.
    pub(super) shown: HashMap<Vec<u32>, [u8; 3]>,
}

impl ImageColors {
    /// For samples of `bits` bits each in `space`. `decode` is the image's Decode array, unless it has the
    /// default one.
    pub(super) fn new(space: Space, bits: usize, decode: Option<&[f64]>, tones: Option<Tones>) -> Self {
        let max = f64::from((1u32 << bits.min(16)) - 1);
        let samples = space.n();
        let decode = match decode.filter(|d| d.len() >= 2 * samples) {
            Some(decode) => decode.to_vec(),
            None if matches!(space, Space::Indexed { .. }) => vec![0.0, max],
            None => [0.0, 1.0].repeat(samples),
        };
        let whole = decode.iter().zip([0.0, 1.0].iter().cycle()).all(|(value, all)| value == all);
        let as_stored = matches!(space, Space::Gray | Space::Rgb) && bits == 8 && whole;
        let (space, table) = match space {
            Space::Indexed { base, table, hival } => (base, Some((table, hival))),
            space => (Rc::new(space), None),
        };
        let one_ink = matches!(&*space, Space::Inks { names, .. } if names.len() == 1);
        let comps = vec![0.0; space.n()];
        Self { space, table, decode, max, as_stored, one_ink, tones, comps, inks: None, plates: None, shown: HashMap::new() }
    }

    /// Read the color that a pixel's samples `raw` stand for into [`Self::comps`].
    pub(super) fn read(&mut self, raw: &[u32]) -> Res {
        let value = |c: usize| {
            let (d0, d1) = (self.decode.get(2 * c).copied().unwrap_or(0.0), self.decode.get(2 * c + 1).copied().unwrap_or(1.0));
            d0 + f64::from(raw.get(c).copied().unwrap_or(0)) * (d1 - d0) / self.max
        };
        match &self.table {
            Some((table, hival)) => table.read(value(0), *hival, &mut self.comps).ok_or(PsError::Ps("rangecheck", "image".into())),
            None => {
                self.comps.iter_mut().enumerate().for_each(|(c, slot)| *slot = value(c));
                Ok(())
            }
        }
    }

    /// The color read last as 8-bit gray or RGB samples have it, in the same numbers of the space.
    pub(super) fn as_sample(&self) -> [u8; 3] {
        match *self.comps.as_slice() {
            [r, g, b] => [r, g, b].map(ink_amount),
            _ => [ink_amount(self.comps.first().copied().unwrap_or(0.0)); 3],
        }
    }

    /// Are the ink amounts of each pixel kept?
    pub(super) fn keeps_amounts(&self) -> bool {
        self.inks.is_some() || self.plates.is_some()
    }

    /// Add the ink amounts of the color read last to those kept.
    pub(super) fn add_amounts(&mut self) {
        if let Some(kept) = self.inks.as_mut().or(self.plates.as_mut().map(|p| &mut p.amounts)) {
            kept.extend(self.comps.iter().copied().map(ink_amount));
        }
    }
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
    /// The paint of all of the ink of an image in one ink, whose pixels are gray
    /// ([`ImageColors::one_ink`]).
    pub(super) ink: Option<Paint>,
    /// The color mode the image's colors are in ([`Space::mode`]).
    pub(super) mode: Option<ColorMode>,
    /// An image mask's paint: a solid one colorizes its gray pixels, a gradient or a pattern shows
    /// through them.
    pub(super) paint: Option<Paint>,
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

    /// Does any pixel show? One of an image mask does where the mask paints.
    pub(super) fn shows(&self) -> bool {
        match (&self.paint, &self.fine_mask) {
            (Some(_), _) => self.rgba.iter().any(|v| *v != 255),
            (None, Some((alpha, ..))) => alpha.iter().any(|v| *v > 0),
            (None, None) => self.rgba.iter().skip(3).step_by(4).any(|v| *v > 0),
        }
    }

    /// The bounds of the pixels that show, in pixels of the image. They have no area when none does.
    pub(super) fn shown(&self) -> Rect {
        match (&self.paint, &self.fine_mask) {
            (Some(_), _) => bounds_of(&self.rgba, self.w, 1, |v| v != 255),
            (None, Some((alpha, w, h))) => {
                let grid = Affine::scale_non_uniform(f64::from(self.w) / f64::from(*w), f64::from(self.h) / f64::from(*h));
                grid.transform_rect_bbox(bounds_of(alpha, *w, 1, |v| v > 0))
            }
            (None, None) => bounds_of(&self.rgba, self.w, 4, |v| v > 0),
        }
    }

    /// What it counts for in the color mode of the document: its ink, or the mode its colors are in. An
    /// image mask has colors in neither mode, and an image that doesn't show counts for nothing.
    pub(super) fn colors(&self) -> ColorCounts {
        match &self.ink {
            _ if !self.shows() => ColorCounts::default(),
            Some(ink) => ColorCounts::of_paint(ink),
            None => ColorCounts::of_image(self.mode),
        }
    }
}

/// The bounds of the pixels whose last byte `shows`, in `data` with `w` pixels a row and `bytes` bytes a pixel.
/// They have no area when there are none.
fn bounds_of(data: &[u8], w: u32, bytes: usize, shows: impl Fn(u8) -> bool) -> Rect {
    let rows = data.chunks_exact((w as usize * bytes).max(1)).enumerate();
    let shown = rows.filter_map(|(y, row)| {
        let mut pixels = row.chunks_exact(bytes).map(|pixel| pixel.last().is_some_and(|v| shows(*v)));
        let first = pixels.position(|shows| shows)?;
        let last = pixels.rposition(|shows| shows).map_or(first, |more| first + 1 + more);
        Some(Rect::new(first as f64, y as f64, last as f64 + 1.0, y as f64 + 1.0))
    });
    shown.reduce(|all, row| all.union(row)).unwrap_or_default()
}

/// The 8-bit amount stored for a decoded tint, or for another component of a color.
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
