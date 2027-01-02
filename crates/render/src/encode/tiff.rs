//! TIFF export (baseline TIFF 6.0): little-endian (`II`) or big-endian (`MM`), strips of about
//! 8 KiB stored as they are, LZW-compressed (weezl, with TIFF's early code-size switch) or
//! PackBits; black and white, grey, RGB or CMYK (separated, ink amounts) samples with an optional
//! unassociated alpha channel, the resolution and an embedded colour profile. [`write`] writes a
//! picture held in memory: raster exports ([`encode`]) and EPS previews both use it. A grey export
//! too large to draw in one piece is drawn in tiles and written as they come ([`export_gray`]).

use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_color::cms;
use vectorcraft_doc::{Document, cancel};

use super::jpeg::{self, ColorModel};
use super::{RasterExportOptions, RasterFormat, on_white};
use crate::options::straight;
use crate::renderer::PixelRect;
use crate::{RenderOptions, Rendered, Renderer};

/// The order of the bytes in the file's numbers (the samples are bytes either way).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ByteOrder {
    /// Least significant byte first (`II`).
    #[default]
    Little,
    /// Most significant byte first (`MM`).
    Big,
}

impl ByteOrder {
    pub const ALL: [ByteOrder; 2] = [ByteOrder::Little, ByteOrder::Big];

    pub fn id(self) -> &'static str {
        match self {
            ByteOrder::Little => "little",
            ByteOrder::Big => "big",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ByteOrder::Little => "Little-endian (II)",
            ByteOrder::Big => "Big-endian (MM)",
        }
    }

    /// By id or label, ignoring case; also by the file's marker (`ii`, `mm`) and the platforms the
    /// orders are known by (`ibm`, `mac`).
    pub fn from_id(s: &str) -> Option<Self> {
        let s = s.to_ascii_lowercase();
        match s.as_str() {
            "ii" | "ibm" | "pc" | "intel" => Some(ByteOrder::Little),
            "mm" | "mac" | "motorola" => Some(ByteOrder::Big),
            _ => Self::ALL.into_iter().find(|o| o.id() == s || o.label().eq_ignore_ascii_case(&s)),
        }
    }

    fn u16(self, v: u16) -> [u8; 2] {
        match self {
            ByteOrder::Little => v.to_le_bytes(),
            ByteOrder::Big => v.to_be_bytes(),
        }
    }

    fn u32(self, v: u32) -> [u8; 4] {
        match self {
            ByteOrder::Little => v.to_le_bytes(),
            ByteOrder::Big => v.to_be_bytes(),
        }
    }
}

/// How the strips are compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    None,
    Lzw,
    /// Run lengths, each row on its own.
    PackBits,
}

impl Compression {
    fn code(self) -> u16 {
        match self {
            Compression::None => 1,
            Compression::Lzw => 5,
            Compression::PackBits => 32773,
        }
    }
}

/// What the samples mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Photometric {
    /// Grey or bilevel, 0 is white (a set bit is black).
    WhiteIsZero,
    /// Grey, 0 is black.
    BlackIsZero,
    Rgb,
    /// Ink amounts, 0 is no ink (CMYK).
    Separated,
}

impl Photometric {
    fn code(self) -> u16 {
        match self {
            Photometric::WhiteIsZero => 0,
            Photometric::BlackIsZero => 1,
            Photometric::Rgb => 2,
            Photometric::Separated => 5,
        }
    }
}

/// The pixels [`write`] stores.
pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    /// Rows of samples, `bits` per sample, each row starting on a byte.
    pub data: &'a [u8],
    pub photometric: Photometric,
    /// Samples per pixel, the alpha one included.
    pub samples: u16,
    /// Bits per sample: 1 or 8.
    pub bits: u16,
    /// The last sample is unassociated alpha.
    pub alpha: bool,
}

/// How [`write`] stores the pixels and what else goes in the file.
pub struct Layout<'a> {
    pub byte_order: ByteOrder,
    pub compression: Compression,
    /// Pixels per inch.
    pub ppi: f64,
    /// A colour profile to embed.
    pub icc: Option<&'a [u8]>,
    /// An XMP packet to store (tag 700).
    pub xmp: Option<&'a str>,
}

/// Uncompressed bytes per strip (the size the TIFF specification recommends).
const STRIP_BYTES: usize = 8 << 10;

/// A field's values.
enum Values {
    Byte(Vec<u8>),
    Ascii(Vec<u8>),
    Short(Vec<u16>),
    Long(Vec<u32>),
    Rational(u32, u32),
    Undefined(Vec<u8>),
}

impl Values {
    /// Field type and count.
    fn kind(&self) -> (u16, usize) {
        match self {
            Values::Byte(v) => (1, v.len()),
            Values::Ascii(v) => (2, v.len()),
            Values::Short(v) => (3, v.len()),
            Values::Long(v) => (4, v.len()),
            Values::Rational(..) => (5, 1),
            Values::Undefined(v) => (7, v.len()),
        }
    }

    /// Size in bytes.
    fn len(&self) -> usize {
        match self {
            Values::Byte(v) | Values::Ascii(v) | Values::Undefined(v) => v.len(),
            Values::Short(v) => v.len() * 2,
            Values::Long(v) => v.len() * 4,
            Values::Rational(..) => 8,
        }
    }

    fn bytes(&self, o: ByteOrder) -> Vec<u8> {
        match self {
            Values::Byte(v) | Values::Ascii(v) | Values::Undefined(v) => v.clone(),
            Values::Short(v) => v.iter().flat_map(|x| o.u16(*x)).collect(),
            Values::Long(v) => v.iter().flat_map(|x| o.u32(*x)).collect(),
            Values::Rational(n, d) => [o.u32(*n), o.u32(*d)].concat(),
        }
    }
}

/// Write `img` as a TIFF file: header, the image file directory, the values too long for it, then
/// the strips.
pub fn write(img: &Image, l: &Layout) -> Result<Vec<u8>, String> {
    let (w, h) = (img.width as usize, img.height as usize);
    let row = (w * usize::from(img.samples) * usize::from(img.bits)).div_ceil(8);
    if w == 0 || h == 0 || !matches!(img.bits, 1 | 8) || img.samples == 0 || row.checked_mul(h) != Some(img.data.len()) {
        return Err("TIFF encoding failed: the pixel buffer doesn't match the image size".into());
    }
    let rows_per_strip = (STRIP_BYTES / row).clamp(1, h);
    let mut strips: Vec<u8> = Vec::with_capacity(img.data.len() / 2);
    let mut starts = vec![];
    for strip in img.data.chunks(rows_per_strip * row) {
        starts.push(strips.len());
        add_strip(strip, row, l.compression, &mut strips)?;
    }
    let size = |n: usize| u32::try_from(n).map_err(|_| too_large());
    let ends = starts.iter().copied().skip(1).chain([strips.len()]);
    let counts: Vec<u32> = starts.iter().zip(ends).map(|(a, b)| size(b - a)).collect::<Result<_, _>>()?;
    // The offsets are filled in once the directory's size is known.
    let mut fields = fields(img, l, rows_per_strip, vec![0; starts.len()], counts);
    let strip_at = 8 + directory_len(&fields);
    let end = strip_at.checked_add(strips.len()).ok_or_else(too_large)?;
    size(end)?;
    if let Some((_, Values::Long(v))) = fields.iter_mut().find(|(tag, _)| *tag == STRIP_OFFSETS) {
        *v = starts.iter().map(|at| size(strip_at + at)).collect::<Result<_, _>>()?;
    }
    let mut out = Vec::with_capacity(end);
    out.extend(header(l.byte_order, 8));
    out.extend(directory(&fields, 8, l.byte_order)?);
    out.extend(strips);
    Ok(out)
}

/// The error of an image whose file would pass the 4 GiB its offsets address.
fn too_large() -> String {
    "the image is too large for TIFF (at most 4 GB): lower the resolution".into()
}

/// The tag of the offsets of the strips.
const STRIP_OFFSETS: u16 = 273;

/// Append `strip` (rows of `row` bytes) to `out`, compressed, padded so that the next one starts on
/// a word boundary. An error when there isn't enough memory for it.
fn add_strip(strip: &[u8], row: usize, compression: Compression, out: &mut Vec<u8>) -> Result<(), String> {
    let packed = match compression {
        Compression::None => Cow::Borrowed(strip),
        Compression::Lzw => Cow::Owned(craft_stream_codecs::lzw::encode(strip, true)),
        Compression::PackBits => {
            let mut packed = vec![];
            strip.chunks(row).for_each(|r| packbits(r, &mut packed));
            Cow::Owned(packed)
        }
    };
    out.try_reserve(packed.len() + 1).map_err(no_memory)?;
    out.extend_from_slice(&packed);
    if out.len() % 2 == 1 {
        out.push(0);
    }
    Ok(())
}

fn no_memory(e: std::collections::TryReserveError) -> String {
    format!("not enough memory for the TIFF file: {e}")
}

/// The file's first 8 bytes: the byte order, 42 and where the directory is.
fn header(o: ByteOrder, directory_at: u32) -> Vec<u8> {
    let mut out = if o == ByteOrder::Little { b"II".to_vec() } else { b"MM".to_vec() };
    out.extend(o.u16(42));
    out.extend(o.u32(directory_at));
    out
}

/// The directory's fields, in the order of their tags: `img`'s (all but its pixels), `l`'s, and the
/// strips'.
fn fields(img: &Image, l: &Layout, rows_per_strip: usize, offsets: Vec<u32>, counts: Vec<u32>) -> Vec<(u16, Values)> {
    let mut fields: Vec<(u16, Values)> = vec![
        (256, Values::Long(vec![img.width])),
        (257, Values::Long(vec![img.height])),
        (258, Values::Short(vec![img.bits; usize::from(img.samples)])),
        (259, Values::Short(vec![l.compression.code()])),
        (262, Values::Short(vec![img.photometric.code()])),
        (STRIP_OFFSETS, Values::Long(offsets)),
        (277, Values::Short(vec![img.samples])),
        (278, Values::Long(vec![rows_per_strip as u32])),
        (279, Values::Long(counts)),
        (282, resolution(l.ppi)),
        (283, resolution(l.ppi)),
        // Chunky: the samples of a pixel together.
        (284, Values::Short(vec![1])),
        // Inches.
        (296, Values::Short(vec![2])),
        (305, Values::Ascii(b"VectorCraft\0".to_vec())),
    ];
    if img.photometric == Photometric::Separated {
        // InkSet: CMYK.
        fields.push((332, Values::Short(vec![1])));
    }
    if img.alpha {
        // Unassociated alpha.
        fields.push((338, Values::Short(vec![2])));
    }
    if let Some(xmp) = l.xmp {
        fields.push((700, Values::Byte(xmp.as_bytes().to_vec())));
    }
    if let Some(icc) = l.icc {
        fields.push((34675, Values::Undefined(icc.to_vec())));
    }
    fields
}

/// The bytes of the entries of `fields`: their count, 12 bytes each, and the next directory.
fn entries_len(fields: &[(u16, Values)]) -> usize {
    2 + fields.len() * 12 + 4
}

/// The bytes [`directory`] writes for `fields`.
fn directory_len(fields: &[(u16, Values)]) -> usize {
    entries_len(fields) + fields.iter().map(|(_, v)| v.len()).filter(|n| *n > 4).map(|n| n.next_multiple_of(2)).sum::<usize>()
}

/// The image file directory of `fields` for offset `at` of the file, then the values too long for
/// its entries.
fn directory(fields: &[(u16, Values)], at: usize, o: ByteOrder) -> Result<Vec<u8>, String> {
    let extra_at = at + entries_len(fields);
    let mut out = Vec::with_capacity(directory_len(fields));
    out.extend(o.u16(fields.len() as u16));
    let mut extra = vec![];
    for (tag, v) in fields {
        let (ty, count) = v.kind();
        let mut bytes = v.bytes(o);
        out.extend(o.u16(*tag));
        out.extend(o.u16(ty));
        out.extend(o.u32(u32::try_from(count).map_err(|_| too_large())?));
        if bytes.len() <= 4 {
            // Left-justified in the value field.
            bytes.resize(4, 0);
            out.extend(bytes);
        } else {
            out.extend(o.u32(u32::try_from(extra_at + extra.len()).map_err(|_| too_large())?));
            extra.extend(&bytes);
            if bytes.len() % 2 == 1 {
                extra.push(0);
            }
        }
    }
    out.extend(o.u32(0));
    out.extend(extra);
    Ok(out)
}

/// An 8-bit grey TIFF file written a few rows at a time, so that its pixels are never held together:
/// the header, the strips as they come, then the directory.
pub(crate) struct GrayWriter<'a> {
    width: u32,
    height: u32,
    layout: Layout<'a>,
    rows_per_strip: usize,
    /// Rows still to come.
    rows_left: usize,
    offsets: Vec<u32>,
    counts: Vec<u32>,
    out: Vec<u8>,
}

impl<'a> GrayWriter<'a> {
    /// A file of `width` × `height` pixels. An error when a side is 0, or when the pixels stored as
    /// they are ([`Compression::None`]) don't fit in the file or in the memory.
    pub(crate) fn new(width: u32, height: u32, layout: Layout<'a>) -> Result<Self, String> {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 {
            return Err("TIFF encoding failed: the image has no pixels".into());
        }
        let rows_per_strip = (STRIP_BYTES / w).clamp(1, h);
        let mut out = vec![];
        if layout.compression == Compression::None {
            out.try_reserve_exact(Self::stored_size(width, height, layout.icc)? as usize).map_err(no_memory)?;
        }
        // The directory's offset is written by [`Self::finish`].
        out.extend(header(layout.byte_order, 0));
        Ok(Self { width, height, layout, rows_per_strip, rows_left: h, offsets: vec![], counts: vec![], out })
    }

    /// The most bytes a file of `width` × `height` pixels stored as they are takes, with the profile
    /// `icc`. An error when that is past what TIFF holds.
    fn stored_size(width: u32, height: u32, icc: Option<&[u8]>) -> Result<u32, String> {
        let rows_per_strip = (STRIP_BYTES / width.max(1) as usize).max(1) as u64;
        // The pixels, and for each strip its padding, offset and byte count.
        let strips = u64::from(height).div_ceil(rows_per_strip);
        let end = u64::from(width) * u64::from(height) + strips * 9 + icc.map_or(0, <[u8]>::len) as u64 + 1024;
        u32::try_from(end).map_err(|_| too_large())
    }

    /// Rows to a strip: every [`Self::add`] but the last takes a multiple of it.
    pub(crate) fn rows_per_strip(&self) -> usize {
        self.rows_per_strip
    }

    /// Add the next `rows`, one byte a pixel: whole strips, or the rows that are left. An error for
    /// any other number of rows, or when the file grows past what TIFF or the memory holds.
    pub(crate) fn add(&mut self, rows: &[u8]) -> Result<(), String> {
        let w = self.width as usize;
        let n = rows.len() / w;
        if !rows.len().is_multiple_of(w) || n > self.rows_left || (n < self.rows_left && !n.is_multiple_of(self.rows_per_strip)) {
            return Err("TIFF encoding failed: the rows don't fill whole strips".into());
        }
        for strip in rows.chunks(self.rows_per_strip * w) {
            let at = u32::try_from(self.out.len()).map_err(|_| too_large())?;
            add_strip(strip, w, self.layout.compression, &mut self.out)?;
            let end = u32::try_from(self.out.len()).map_err(|_| too_large())?;
            self.offsets.push(at);
            self.counts.push(end - at);
        }
        self.rows_left -= n;
        Ok(())
    }

    /// The finished file. An error when rows are missing.
    pub(crate) fn finish(self) -> Result<Vec<u8>, String> {
        let Self { width, height, layout, rows_per_strip, rows_left, offsets, counts, mut out } = self;
        if rows_left > 0 {
            return Err(format!("TIFF encoding failed: {rows_left} rows are missing"));
        }
        let image = Image { width, height, data: &[], photometric: Photometric::BlackIsZero, samples: 1, bits: 8, alpha: false };
        let at = u32::try_from(out.len()).map_err(|_| too_large())?;
        let directory = directory(&fields(&image, &layout, rows_per_strip, offsets, counts), out.len(), layout.byte_order)?;
        u32::try_from(out.len() + directory.len()).map_err(|_| too_large())?;
        out.try_reserve_exact(directory.len()).map_err(no_memory)?;
        out.extend(directory);
        for (byte, v) in out.iter_mut().zip(header(layout.byte_order, at)) {
            *byte = v;
        }
        Ok(out)
    }
}

/// An error when a grey file of `width` × `height` pixels is sure to pass what TIFF holds: its pixels
/// are stored as they are. A compressed file's size is known once it is written.
pub(crate) fn check_gray_size(width: u32, height: u32, o: &TiffOptions) -> Result<(), String> {
    if !o.lzw {
        GrayWriter::stored_size(width, height, profile(o)?.as_deref())?;
    }
    Ok(())
}

/// Side of the tiles a large grey TIFF is drawn in. A tile and what blurs and filters read around
/// it mostly stay within the pixels an effect draws at full resolution.
const TILE_SIDE: u32 = 2048;

/// Most bytes of the rows held while the tiles across the image are drawn, where that leaves at
/// least one strip.
const ROWS_BYTES: usize = 128 << 20;

/// `region` of `doc` as a grey TIFF, drawn tile by tile and written as the tiles come: the memory it
/// takes is the file's and a few tiles', whatever the image's size. The tiles lie on the image's
/// pixels, so that they meet as if drawn together. An error when the work is canceled.
pub(crate) fn export_gray(r: &mut Renderer, doc: &Document, region: Rect, opts: &RasterExportOptions) -> Result<Vec<u8>, String> {
    export_gray_tiles(r, doc, region, opts, TILE_SIDE)
}

/// [`export_gray`] in tiles of `side` pixels, at least a strip high.
pub(crate) fn export_gray_tiles(r: &mut Renderer, doc: &Document, region: Rect, opts: &RasterExportOptions, side: u32) -> Result<Vec<u8>, String> {
    let (width, height) = crate::region_pixels(region, opts.scale());
    let icc = profile(&opts.tiff)?;
    let mut file = GrayWriter::new(width, height, opts.tiff.layout(opts.ppi, icc.as_deref(), opts.xmp.as_deref()))?;
    // Images this large are past what is supersampled ([`crate::supersample_factor`]).
    let ro = RenderOptions { supersample: false, ..opts.render_options(RasterFormat::Tiff) };
    let w = width as usize;
    let side = side.clamp(1, crate::MAX_RASTER_SIDE);
    let rows = (side as usize).min(ROWS_BYTES / w).max(1).next_multiple_of(file.rows_per_strip());
    let longer = side.max(rows as u32);
    let mut band = vec![];
    let mut gray = gray_of_premultiplied();
    let mut y = 0;
    while y < height {
        let h = (height - y).min(rows as u32);
        band.resize(w * h as usize, 0);
        let mut x = 0;
        while x < width {
            let tile = PixelRect { x, y, width: (width - x).min(side), height: h };
            let img = r.render_region_part(doc, region, opts.scale(), &ro, tile, longer);
            // A canceled render leaves art out.
            cancel::check().map_err(|e| e.to_string())?;
            let lines = img.pixels.chunks_exact(img.width as usize * 4);
            for (to, from) in band.chunks_exact_mut(w).zip(lines) {
                for (v, p) in to.iter_mut().skip(x as usize).zip(from.as_chunks::<4>().0) {
                    *v = gray(*p);
                }
            }
            x += tile.width;
        }
        file.add(&band)?;
        y += h;
    }
    file.finish()
}

/// The grey of a premultiplied pixel on white, as [`encode`] writes it. A pixel like the one before
/// it takes the same grey without working it out again.
fn gray_of_premultiplied() -> impl FnMut([u8; 4]) -> u8 {
    let gray = jpeg::to_gray();
    let mut last = ([0; 4], 255);
    move |p| {
        if p != last.0 {
            last = (p, gray(on_white(&straight(p))));
        }
        last.1
    }
}

/// A resolution as a rational, to a hundredth of a pixel per inch.
fn resolution(ppi: f64) -> Values {
    let ppi = if ppi.is_finite() && ppi > 0.0 { ppi } else { 72.0 };
    if ppi.fract() == 0.0 && ppi <= u32::MAX as f64 {
        return Values::Rational(ppi as u32, 1);
    }
    Values::Rational((ppi * 100.0).round().clamp(1.0, u32::MAX as f64) as u32, 100)
}

/// `data` run-length encoded (PackBits: what TIFF's compression 32773 and PostScript's
/// `RunLengthDecode` read), without an end marker.
pub fn packbits(data: &[u8], out: &mut Vec<u8>) {
    craft_stream_codecs::runlength::encode_packbits_into(data, out);
}

/// The TIFF options of a raster export.
#[derive(Clone, Debug, PartialEq)]
pub struct TiffOptions {
    pub color_model: ColorModel,
    pub lzw: bool,
    pub byte_order: ByteOrder,
    /// Embed the colour profile of the colour model.
    pub embed_icc: bool,
}

impl Default for TiffOptions {
    fn default() -> Self {
        Self { color_model: ColorModel::Rgb, lzw: true, byte_order: ByteOrder::Little, embed_icc: true }
    }
}

impl TiffOptions {
    /// The file's layout, with the profile `icc` ([`profile`]) and the XMP packet `xmp`.
    fn layout<'a>(&self, ppi: f64, icc: Option<&'a [u8]>, xmp: Option<&'a str>) -> Layout<'a> {
        let compression = if self.lzw { Compression::Lzw } else { Compression::None };
        Layout { byte_order: self.byte_order, compression, ppi, icc, xmp }
    }
}

/// The colour profile to embed: the colour model's, or `None` without [`TiffOptions::embed_icc`].
fn profile(o: &TiffOptions) -> Result<Option<Arc<[u8]>>, String> {
    o.embed_icc.then(|| cms::icc_bytes(&o.color_model.profile()).map_err(|e| format!("TIFF colour profile: {e}"))).transpose()
}

/// `img` as a TIFF in `o.color_model`: RGB, with an alpha channel when some pixel isn't opaque,
/// grey on white (few readers take grey with alpha), or CMYK (its colours separated on white;
/// [`crate::Renderer::export_region`] draws inks), holding the XMP packet `xmp`, if any.
pub fn encode(img: &Rendered, ppi: f64, xmp: Option<&str>, o: &TiffOptions) -> Result<Vec<u8>, String> {
    let px = match o.color_model {
        ColorModel::Cmyk => jpeg::separated(img),
        ColorModel::Rgb | ColorModel::Gray => img.to_straight(),
    };
    encode_samples(&px, img.width, img.height, ppi, xmp, o)
}

/// Pixels as a TIFF in `o.color_model` (see [`encode`]): straight RGBA for RGB and grey, ink
/// amounts for CMYK.
pub(crate) fn encode_samples(px: &[u8], width: u32, height: u32, ppi: f64, xmp: Option<&str>, o: &TiffOptions) -> Result<Vec<u8>, String> {
    let model = o.color_model;
    let (data, photometric, alpha) = match model {
        ColorModel::Cmyk => (Cow::Borrowed(px), Photometric::Separated, false),
        ColorModel::Rgb => {
            let rgba = px.as_chunks::<4>().0;
            let alpha = rgba.iter().any(|p| p[3] < 255);
            let data = if alpha { Cow::Borrowed(px) } else { rgba.iter().flat_map(|p| [p[0], p[1], p[2]]).collect() };
            (data, Photometric::Rgb, alpha)
        }
        ColorModel::Gray => {
            let gray = jpeg::to_gray();
            (px.as_chunks::<4>().0.iter().map(|p| gray(on_white(p))).collect(), Photometric::BlackIsZero, false)
        }
    };
    let icc = profile(o)?;
    let samples = (model.channels() + usize::from(alpha)) as u16;
    let image = Image { width, height, data: &data, photometric, samples, bits: 8, alpha };
    write(&image, &o.layout(ppi, icc.as_deref(), xmp))
}
