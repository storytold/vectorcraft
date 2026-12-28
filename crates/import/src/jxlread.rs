//! Reading JPEG XL images (`.jxl`, ISO/IEC 18181) for File › Open and File › Place, with the
//! jxl-oxide decoder: the bare codestream and the ISOBMFF container. The first frame of an
//! animation is read, with the orientation its header gives applied.
//!
//! Colors come back as sRGB whenever the decoder converts them without a color management
//! system: XYB-encoded images, every color space a JPEG XL header names, and embedded ICC
//! profiles that describe one of them. Any other image with an embedded RGB ICC profile comes
//! back with its samples as stored, as PNG and JPEG files with an embedded profile are drawn, and
//! with the profile. Gray images, and images whose profile is not an RGB one, are refused when the
//! decoder cannot convert their ICC profile. 16-bit and floating-point samples become 8 bits, alpha comes back straight,
//! and CMYK images are refused. The file is untrusted: the decoder is given only a container's
//! image boxes, the image's size is checked from its header before any pixels are decoded, and the
//! decoder's image buffers are capped.

use std::io::Read as _;
use std::ops::Range;

use jxl_color::ColorTransform;
use jxl_oxide::color::{ColourEncoding, TransferFunction};
use jxl_oxide::{AllocTracker, ColorEncodingWithProfile, EnumColourEncoding, HdrType, InitializeResult, JxlImage, NullCms, RenderingIntent};
use vectorcraft_doc::source::{Source, SourceError};

use super::load::err;

/// A bare JPEG XL codestream starts with these bytes.
const CODESTREAM: [u8; 2] = [0xff, 0x0a];
/// The signature box an ISOBMFF JPEG XL container starts with.
pub(super) const CONTAINER: [u8; 12] = [0, 0, 0, 0x0c, b'J', b'X', b'L', b' ', 0x0d, 0x0a, 0x87, 0x0a];
/// How many bytes the decoder is given first to read the header. Each later try gives it twice as
/// many bytes, and each try decodes the embedded ICC profile from its start again.
const HEAD: usize = 4096;
/// The most bytes read into memory at a time for the decoder.
const PIECE: usize = 1 << 20;
/// The most separate parts read from a JPEG XL container.
const MAX_PARTS: usize = 1 << 16;
/// The least the decoder's buffers may take while it reads the header. They may take the `max_alloc` of
/// [`decode`] when that is more, because an embedded ICC profile is decoded then.
const HEADER_BUFFERS: usize = 16 << 20;
/// The most the decoder's buffers may take for the pixels: this many times the image's size as
/// RGBA, plus [`PROFILE_BUFFERS`] and [`HEADER_BUFFERS`], and never more than the `max_alloc` of
/// [`decode`], the limit the `image` crate's decoders get in `raster_image`. The decoder keeps each
/// channel as 32-bit samples: a lossless 16-bit RGBA image of 1024 × 768 pixels took 12 times its size
/// as RGBA.
const DECODER_BUFFERS: u64 = 16;
/// The buffers of an embedded ICC profile, in times its size: as stored, decoded and reordered, and the
/// copy the pixels are rendered with.
const PROFILE_BUFFERS: u64 = 4;

/// The error for a file that ends before its first frame does.
pub(super) const TRUNCATED: &str = "the JPEG XL file is cut short";

/// Is `bytes` a JPEG XL image (a bare codestream or a container)?
pub fn is_jxl(bytes: &[u8]) -> bool {
    bytes.starts_with(&CODESTREAM) || bytes.starts_with(&CONTAINER)
}

/// Resolution after the decoder applies the image header's orientation.
pub(crate) fn oriented_resolution(ppi: Option<(f64, f64)>, orientation: u32) -> Option<(f64, f64)> {
    ppi.map(|(x, y)| if (5..=8).contains(&orientation) { (y, x) } else { (x, y) })
}

/// The first frame of a JPEG XL image as straight RGBA, with the embedded ICC profile its colors
/// are in when they are not converted to sRGB ([`output_profile`]), and the header orientation.
/// Fails, without decoding the
/// pixels, when the image would take more than `max_alloc` bytes as RGBA. The image is also too
/// large to draw when the decoder's buffers for its pixels need more than they are allowed. A
/// container whose selected boxes exceed `max_alloc` or [`HEADER_BUFFERS`], whichever is greater,
/// is refused with "the JPEG XL container is too large to read", as is a container with more than
/// [`MAX_PARTS`] separate parts.
pub fn decode(bytes: &[u8], max_alloc: u64) -> Result<Decoded, String> {
    decode_source(Source::Borrowed(bytes), max_alloc).map_err(|e| e.to_string())
}

/// The first frame of an image: its pixels, the ICC profile they are in and the header orientation.
type Decoded = (image::RgbaImage, Option<Vec<u8>>, u32);

/// [`decode`] of the file `source`, read up to the end of its first frame.
pub(super) fn decode_source(source: Source<'_>, max_alloc: u64) -> super::Result<Decoded> {
    let most = max_alloc.max(HEADER_BUFFERS as u64);
    let parts = pixel_parts(source, most)?;
    // The decoder reads the header and the ICC profile first, and no pixels.
    let (head, _) = header(source, &parts, usize::try_from(most).unwrap_or(usize::MAX), None)?;
    let (w, h) = (head.width(), head.height());
    let rgba = u64::from(w) * u64::from(h) * 4;
    if rgba > max_alloc {
        return Err(err(too_large(w, h)));
    }
    if head.pixel_format().has_black() {
        return Err(err("CMYK JPEG XL images can't be read"));
    }
    // Then it reads the file again until the first frame is loaded, with buffers for the pixels.
    let profile = head.original_icc().map_or(0, |icc| icc.len() as u64).saturating_mul(PROFILE_BUFFERS);
    drop(head);
    let budget = rgba.saturating_mul(DECODER_BUFFERS).saturating_add(profile).saturating_add(HEADER_BUFFERS as u64).min(max_alloc);
    let budget = usize::try_from(budget).unwrap_or(usize::MAX);
    let size = Some((w, h));
    let (mut image, mut input) = header(source, &parts, budget, size)?;
    while image.num_loaded_keyframes() == 0 {
        if input.ended() {
            return Err(err(TRUNCATED));
        }
        input.feed(PIECE, |bytes| image.feed_bytes(bytes).map_err(|e| failed(e, size)))?;
    }
    first_frame(image, size).map_err(err)
}

/// The first frame of `image`, which is loaded, as [`decode`] gives it. `size` is for the error when
/// the buffers need more ([`failed`]).
fn first_frame(mut image: JxlImage, size: Option<(u32, u32)>) -> Result<Decoded, String> {
    let metadata = &image.image_header().metadata;
    let associated = metadata.alpha().and_then(|i| metadata.ec_info.get(i)).and_then(|ec| ec.alpha_associated()) == Some(true);
    let intent = RenderingIntent::Relative;
    let srgb = if metadata.grayscale() { EnumColourEncoding::gray_srgb(intent) } else { EnumColourEncoding::srgb(intent) };
    let profile = output_profile(metadata.xyb_encoded, metadata.grayscale(), image.original_icc())?;
    let orientation = metadata.orientation;
    // Premultiplied colors are divided by alpha in the encoding they are stored in, and converted
    // to sRGB after that. XYB-encoded images come from the decoder in linear sRGB (tone mapped when
    // they are HDR), which the sRGB transfer curve alone turns into sRGB.
    let (request, convert) = match (to_srgb_without_cms(metadata.xyb_encoded, image.original_icc()), associated) {
        (false, _) => (None, None),
        (true, false) => (Some(srgb), None),
        (true, true) if metadata.xyb_encoded => (Some(EnumColourEncoding { tf: TransferFunction::Linear, ..srgb }), Some(ToSrgb::Curve)),
        (true, true) => {
            let stored = match (&metadata.colour_encoding, image.original_icc()) {
                (ColourEncoding::Enum(e), _) => ColorEncodingWithProfile::new(e.clone()),
                (_, Some(icc)) => ColorEncodingWithProfile::with_icc(icc).map_err(unreadable)?,
                (_, None) => return Err(unreadable("no color encoding")),
            };
            let mut builder = ColorTransform::builder();
            builder.from_pq(image.hdr_type() == Some(HdrType::Pq));
            let to = ColorEncodingWithProfile::new(srgb);
            let t = builder.build(&stored, &to, &metadata.opsin_inverse_matrix, &metadata.tone_mapping, &NullCms).map_err(unreadable)?;
            (None, Some(ToSrgb::Transform(t)))
        }
    };
    if let Some(encoding) = request {
        image.request_color_encoding(encoding);
    }
    let render = image.render_frame(0).map_err(|e| failed(e, size))?;
    let mut stream = render.stream();
    let channels = stream.channels() as usize;
    if !(1..=4).contains(&channels) {
        return Err(unreadable(format!("{channels} channels")));
    }
    let mut out = image::RgbaImage::new(stream.width(), stream.height());
    let width = out.width() as usize;
    let mut row = vec![0f32; width * channels];
    let mut colors = [vec![0f32; width], vec![0f32; width], vec![0f32; width]];
    for line in out.chunks_exact_mut((width * 4).max(4)) {
        if stream.write_to_buffer(&mut row) != row.len() {
            return Err(TRUNCATED.into());
        }
        to_rgba(&row, channels, associated, convert.as_ref(), &mut colors, line)?;
    }
    Ok((out, profile, orientation))
}

/// How colors whose alpha was divided out become sRGB.
pub(crate) enum ToSrgb {
    /// A conversion from the encoding the colors are stored in.
    Transform(ColorTransform),
    /// The sRGB transfer curve, for colors in linear sRGB.
    Curve,
}

/// One row of samples, `channels` to a pixel (gray or RGB, then alpha when there are 2 or 4), as
/// straight RGBA bytes in `out`: colors divided by alpha when it is `associated`, then converted
/// with `convert`. `colors` holds a row of red, green and blue; a gray sample goes into all three,
/// as jxl-render's `clone_gray` does before its own conversions.
pub(crate) fn to_rgba(
    row: &[f32],
    channels: usize,
    associated: bool,
    convert: Option<&ToSrgb>,
    colors: &mut [Vec<f32>; 3],
    out: &mut [u8],
) -> Result<(), String> {
    let alpha = |s: &[f32]| if matches!(channels, 2 | 4) { s.last().map_or(1.0, |a| a.clamp(0.0, 1.0)) } else { 1.0 };
    let gray = channels < 3;
    for (x, s) in row.chunks_exact(channels).enumerate() {
        let a = alpha(s);
        for (i, plane) in colors.iter_mut().enumerate() {
            let v = s.get(if gray { 0 } else { i }).copied().unwrap_or(0.0);
            if let Some(c) = plane.get_mut(x) {
                *c = if associated && a > 0.0 { v / a } else { v };
            }
        }
    }
    // The conversion leaves gray in the first row when it gives one channel.
    let gray = match convert {
        Some(ToSrgb::Transform(t)) => {
            let mut planes: Vec<&mut [f32]> = colors.iter_mut().map(Vec::as_mut_slice).collect();
            t.run(&mut planes).map_err(unreadable)? < 3
        }
        Some(ToSrgb::Curve) => {
            colors.iter_mut().flatten().for_each(|v| *v = if *v <= 0.003_130_8 { *v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 });
            gray
        }
        None => gray,
    };
    for (x, (px, s)) in out.as_chunks_mut::<4>().0.iter_mut().zip(row.chunks_exact(channels)).enumerate() {
        let c = |i: usize| colors.get(if gray { 0 } else { i }).and_then(|p| p.get(x)).copied().unwrap_or(0.0);
        *px = [byte(c(0)), byte(c(1)), byte(c(2)), byte(alpha(s))];
    }
    Ok(())
}

/// A part of a file that the decoder is given.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Part {
    /// The box header it gets before `bytes`, in place of the one in the file. Empty when `bytes` has it.
    pub(super) header: Vec<u8>,
    /// Where the bytes are in the file.
    pub(super) bytes: Range<u64>,
}

impl Part {
    fn is_empty(&self) -> bool {
        self.header.is_empty() && self.bytes.is_empty()
    }
}

/// The header the decoder gets for a box of `kind` with a 64-bit `size`, its 16-byte header included: a
/// 32-bit size, or 0 (up to the end of the file) for a box that is `cut` short and too large for one.
/// A whole box that is too large for one keeps its size.
///
/// jxl-oxide stops with an error when a piece ends in the last 8 bytes of a 16-byte header, so [`Feed`]
/// gives it the header in one piece. On a 32-bit target it also reads a size over 4 GiB as a smaller one.
pub(super) fn wide_header(kind: [u8; 4], size: u64, cut: bool) -> Vec<u8> {
    let short = u32::try_from(size.saturating_sub(8)).ok().or(cut.then_some(0));
    let mut header = [short.unwrap_or(1).to_be_bytes(), kind].concat();
    if short.is_none() {
        header.extend(size.to_be_bytes());
    }
    header
}

/// A container's signature and the boxes the decoder reads pixels from (`jxlc` and `jxlp`). Every
/// other box is left out: the file type and level, Exif, XMP, JPEG reconstruction data and
/// Brotli-compressed `brob` boxes, which the decoder would otherwise store and unpack without a size
/// limit. A box cut short ends the file. Selected boxes exceeding `max` bytes are refused with "the
/// JPEG XL container is too large to read". All of a bare codestream.
pub(super) fn pixel_parts(source: Source<'_>, max: u64) -> super::Result<Vec<Part>> {
    let len = source.len();
    let container = source.head().starts_with(&CONTAINER);
    let signature = CONTAINER.len() as u64;
    let mut parts = vec![Part { header: vec![], bytes: 0..if container { signature } else { len } }];
    if !container {
        return Ok(parts);
    }
    let mut total = signature;
    super::boxparts::each_box(source, signature, |b| {
        if !matches!(&b.kind, b"jxlc" | b"jxlp") {
            return true;
        }
        let end = b.end.min(len);
        total = total.saturating_add(end - b.start);
        match parts.last_mut() {
            _ if b.data - b.start == 16 => parts.push(Part { header: wide_header(b.kind, b.end - b.start, b.end > len), bytes: b.data..end }),
            Some(last) if last.bytes.end == b.start => last.bytes.end = end,
            _ => parts.push(Part { header: vec![], bytes: b.start..end }),
        }
        total <= max && parts.len() <= MAX_PARTS
    })?;
    if total > max || parts.len() > MAX_PARTS {
        return Err(err("the JPEG XL container is too large to read"));
    }
    Ok(parts)
}

/// Gives the decoder some parts of a file, one piece after another, so that the file is read no further
/// than the decoder needs.
pub(super) struct Feed<'a> {
    source: Source<'a>,
    /// What is not read yet.
    parts: Vec<Part>,
    /// Read, and not taken by the decoder yet.
    pending: Vec<u8>,
    /// How many bytes were read.
    read: usize,
}

impl<'a> Feed<'a> {
    /// Takes the parts in file order without reading any bytes yet.
    pub(super) fn new(source: Source<'a>, parts: &[Part]) -> Self {
        Self { source, parts: parts.iter().rev().cloned().collect(), pending: vec![], read: 0 }
    }

    /// Whether every byte was read.
    fn ended(&self) -> bool {
        self.parts.iter().all(Part::is_empty)
    }

    /// Reads as many bytes as were read before, at least [`HEAD`] and at most `most`, and gives
    /// `decoder` those that it did not take yet, at most [`PIECE`] new ones at a time. The header of a
    /// [`Part`] is not counted, and comes whole. `decoder` answers how many it takes.
    pub(super) fn feed(&mut self, most: usize, mut decoder: impl FnMut(&[u8]) -> Result<usize, String>) -> super::Result<()> {
        let mut want = self.read.max(HEAD).min(most);
        while want > 0
            && let Some(part) = self.parts.last_mut()
        {
            let range = &mut part.bytes;
            let n = usize::try_from(range.end - range.start).unwrap_or(usize::MAX).min(want).min(PIECE);
            self.pending.try_reserve(part.header.len() + n).map_err(|_| SourceError::Memory)?;
            self.pending.append(&mut part.header);
            let at = self.pending.len();
            self.pending.resize(at + n, 0);
            self.source.reader(range.start).read_exact(&mut self.pending[at..]).map_err(SourceError::from)?;
            range.start += n as u64;
            self.read += n;
            want -= n;
            if range.is_empty() {
                self.parts.pop();
            }
            let taken = decoder(&self.pending).map_err(err)?;
            self.pending.drain(..taken.min(self.pending.len()));
        }
        Ok(())
    }
}

/// A decoder whose buffers may take `buffers` bytes, given as few of the bytes in `parts` of `source`
/// as it needs to read the header → (the decoder, the rest of the bytes). `size` is the image's size
/// when it is known, for the error when the buffers need more ([`failed`]).
fn header<'a>(source: Source<'a>, parts: &[Part], buffers: usize, size: Option<(u32, u32)>) -> super::Result<(JxlImage, Feed<'a>)> {
    let mut uninit = JxlImage::builder().alloc_tracker(AllocTracker::with_limit(buffers)).build_uninit();
    let mut input = Feed::new(source, parts);
    loop {
        input.feed(usize::MAX, |bytes| uninit.feed_bytes(bytes).map_err(|e| failed(e, size)))?;
        match uninit.try_init().map_err(|e| err(failed(e, size)))? {
            InitializeResult::Initialized(image) => return Ok((image, input)),
            InitializeResult::NeedMoreData(_) if input.ended() => return Err(err(TRUNCATED)),
            InitializeResult::NeedMoreData(more) => uninit = more,
        }
    }
}

/// Does the decoder convert to sRGB without a color management system? It does for XYB-encoded
/// images and the color spaces a header names; for an embedded ICC profile, only when the profile
/// describes one of those.
fn to_srgb_without_cms(xyb: bool, icc: Option<&[u8]>) -> bool {
    xyb || icc.is_none_or(|icc| ColorEncodingWithProfile::with_icc(icc).is_ok_and(|p| p.icc_profile().is_empty()))
}

/// The embedded RGB profile when the decoder leaves colors in it. Gray colors without a
/// conversion to sRGB cannot be stored as RGB without changing their profile, and neither can
/// colors left in a profile that is not an RGB one.
pub(crate) fn output_profile(xyb: bool, grayscale: bool, icc: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> {
    let converts = to_srgb_without_cms(xyb, icc);
    if grayscale && !converts {
        return Err(unreadable("unsupported grayscale ICC profile"));
    }
    if !converts && icc.and_then(|icc| icc.get(16..20)) != Some(b"RGB ") {
        return Err(unreadable("unsupported ICC profile color space"));
    }
    Ok(icc.filter(|_| !converts).map(<[u8]>::to_vec))
}

/// The decoder's error `e` as a message. When the decoder's buffers needed more than they were
/// allowed and the image's `size` is known, the image is too large to draw. Otherwise the file
/// can't be read.
fn failed(e: Box<dyn std::error::Error + Send + Sync>, size: Option<(u32, u32)>) -> String {
    let first: &(dyn std::error::Error + 'static) = &*e;
    let out_of_memory = std::iter::successors(Some(first), |c| c.source()).any(|c| c.is::<jxl_grid::OutOfMemory>());
    match size {
        Some((w, h)) if out_of_memory => too_large(w, h),
        _ => unreadable(e),
    }
}

fn too_large(w: u32, h: u32) -> String {
    format!("an image of {w} × {h} pixels is too large to draw")
}

fn unreadable(e: impl std::fmt::Display) -> String {
    format!("the JPEG XL file can't be read: {e}")
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}
