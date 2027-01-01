//! CMYK images keep their samples, as CMYK colours do: DeviceCMYK images and ICC-based ones with
//! four components. A JPEG whose Decode array inverts its samples (Adobe's CMYK JPEGs, the
//! convention JPEG readers and the PDF writer take a CMYK JPEG to follow) is kept as it is; any
//! other is decoded, its Decode array applied, and stored as a CMYK TIFF
//! ([`ImageBlob::cmyk_tiff`]). An ICC-based image keeps the CMYK profile its color space holds
//! ([`icc_profile`]): the TIFF carries it, and a kept JPEG carries it in place of its own
//! ([`jpeg_with_icc`]), or, when its segments can't hold it, is stored as a CMYK TIFF carrying it.
//! In a file with a PDF/X output intent of CMYK, a DeviceCMYK image keeps that intent's profile
//! the same way ([`output_intent_cmyk`]), since the intent describes DeviceCMYK there.
//! An ordinary mask (`/SMask`, `/Mask`) doesn't change that: the importer
//! carries it as the image's opacity mask ([`has_mask`]). A DeviceN image of process plates only
//! keeps them the same way, as a CMYK image ([`process_devicen`]). An image of one ink (a
//! Separation, or a DeviceN of one colorant) keeps it: its tints are read as a grayscale image
//! ([`tint_gray`]) that the ink colorizes. An image of several inks, spot inks among them, keeps
//! a plate for each when its space defines its spot inks and its alternate agrees with the plates
//! ([`ink_amounts`]), or its tint transform is an exact projection ([`mixed_ink_samples`]).
//! An Indexed image whose base is one of these spaces keeps its inks the same way, each pixel
//! taking its palette entry ([`indexed_cmyk`], [`tint_gray`]). Images with Matte soft masks use
//! decoded colors and alpha instead ([`has_matte`]). Named palettes are resolved in resource scope;
//! Indexed draws with transfer
//! functions, nested interpretations or conflicting scopes use the interpreter instead. A gray or
//! RGB JPEG is kept as it is ([`plain_jpeg`]), an ICC-based one carrying its color space's profile,
//! and its mask, if any, becomes its opacity mask. A decoded
//! DeviceGray image ([`device_gray`]) is read by the interpreter and kept as a grayscale image
//! while its levels stay neutral ([`neutral_levels`]). Every other image is read as RGB by the
//! interpreter.

use std::borrow::Cow;

use craft::pdf::interpret::color::InkSpace;
use craft::pdf::interpret::{InkImage, RasterImage};
use craft::pdf::syntax::object::stream::{ImageColorSpace, ImageDecodeParams};
use craft::pdf::syntax::object::{Array, Dict, Name, Number, Object, Stream};
use craft::pdf::syntax::{Filter, Pdf};
use vectorcraft_color::cms::{self, PROCESS_PLATES};
use vectorcraft_doc::ImageBlob;
use vectorcraft_doc::cmyk::{Inks, MAX_CMYK_PIXELS, jpeg_components, jpeg_with_icc, max_cmyk_pixels, reserved};
use vectorcraft_doc::separated::Separated;

use crate::images::{MAX_ICC, valid_icc};
use crate::import_color::{SHOWN_CANCEL_EVERY, ink_names};

/// A CMYK image read as RGB: why.
pub(crate) const UNREAD: &str = "CMYK images whose samples couldn't be read in CMYK were imported in RGB";

/// An incomplete Indexed color space may be discarded before the image callback is reached.
pub(crate) const INCOMPLETE_INDEXED: &str = "an Indexed image has an incomplete color space";

/// The import omits images, forms, masks and tiling patterns whose streams use external data (`/F`).
pub(crate) const EXTERNAL_DATA: &str = "an image, form, mask or tiling pattern whose data is in another file was left out";

/// The Decode array of a JPEG kept as it is.
const INVERTED: [(f32, f32); 4] = [(1.0, 0.0); 4];

/// The length of the stored data of `st`. Decrypts the data of an encrypted file.
fn stored_len(st: &Stream<'_>) -> usize {
    st.raw_data().len()
}

/// Do `bytes` bytes fit in [`vectorcraft_doc::allowance_for_len`] of the stored data's length? `len`
/// is asked only when they fit no usual allowance and one image may take that much here.
fn within_allowance(bytes: u64, len: impl FnOnce() -> usize) -> bool {
    bytes <= vectorcraft_doc::max_raster_alloc() && (bytes <= vectorcraft_doc::MAX_RASTER_ALLOC || bytes <= vectorcraft_doc::allowance_for_len(len()))
}

/// Check the allocation before decoding `n` pixels with `components` samples per pixel at `bpc`
/// bits per sample. If the pixel count and decoded samples fit the usual limits and the samples
/// fit the current allocation limit, accept without calling `len`. Otherwise, check the decoded
/// samples plus `made` bytes per pixel for data produced from them while the samples are still in
/// memory. [`within_allowance`] uses the stored length from `len` when needed.
fn samples_fit(n: u64, components: usize, bpc: u8, made: u64, len: impl FnOnce() -> usize) -> bool {
    let Some(per_pixel) = (components as u64).checked_mul(u64::from(bpc).div_ceil(8)) else { return false };
    let Some(samples) = n.checked_mul(per_pixel) else { return false };
    if n <= MAX_CMYK_PIXELS && samples <= vectorcraft_doc::MAX_RASTER_ALLOC && samples <= vectorcraft_doc::max_raster_alloc() {
        return true;
    }
    per_pixel.checked_add(made).and_then(|bytes| n.checked_mul(bytes)).is_some_and(|bytes| within_allowance(bytes, len))
}

/// Can a separated image hold `inks` plates of `width` × `height` pixels, stored in `len` bytes, and
/// does all that making it takes fit in the memory one image may take ([`within_allowance`]) at
/// once? That is up to 4 bytes an ink a pixel (the decoded samples, their ink amounts, the plates)
/// and 8 more a pixel (the composite and the file).
fn plates_fit(width: u32, height: u32, inks: usize, len: impl FnOnce() -> usize) -> bool {
    let bytes = (u64::from(width) * u64::from(height)).checked_mul(4 * inks as u64 + 8);
    Separated::fits(width, height, inks) && bytes.is_some_and(|bytes| within_allowance(bytes, len))
}

/// `key`, or its inline-image abbreviation `short` when `d` doesn't have it.
fn key<'k>(d: &Dict<'_>, key: &'k [u8], short: &'k [u8]) -> &'k [u8] {
    if d.contains_key(key) { key } else { short }
}

/// Are the image's colours CMYK (DeviceCMYK, CalCMYK, or ICC-based with four components)?
fn cmyk_space(d: &Dict<'_>) -> bool {
    d.get::<Object<'_>>(key(d, b"ColorSpace", b"CS")).is_some_and(|cs| cmyk_base(&cs).is_some())
}

/// A CMYK color space `cs` (DeviceCMYK, CalCMYK, or ICC-based with four components): whether it is
/// DeviceCMYK (or its inline abbreviation), and the profile stream of an ICC-based one. `None` for
/// any other space.
fn cmyk_base<'a>(cs: &Object<'a>) -> Option<(bool, Option<Stream<'a>>)> {
    match cs {
        Object::Name(n) => matches!(n.as_ref(), b"DeviceCMYK" | b"CMYK").then_some((true, None)),
        Object::Array(a) => {
            let mut it = a.flex_iter();
            match it.next::<Name<'_>>()?.as_ref() {
                b"CalCMYK" => Some((false, None)),
                b"ICCBased" => it.next::<Stream<'a>>().filter(|s| s.dict().get::<u8>(b"N") == Some(4)).map(|s| (false, Some(s))),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The parts of an image's `[/Indexed base hival lookup]` color space (`/I` inline), its lookup
/// table not yet read (ISO 32000-1 §8.6.6.3).
struct IndexedSpace<'a> {
    /// The base color space.
    base: Object<'a>,
    /// The highest index, as written; `None` when it is missing or not a number.
    hival: Option<f64>,
    /// The lookup table, a string or a stream; `None` when `hival` is.
    lookup: Option<Object<'a>>,
}

/// An image's resource color-space name, excluding built-in spaces as the interpreter does.
pub(crate) fn resource_name<'a>(st: &Stream<'a>) -> Option<Name<'a>> {
    st.dict()
        .get::<Name<'a>>(key(st.dict(), b"ColorSpace", b"CS"))
        .filter(|n| !matches!(n.as_ref(), b"DeviceCMYK" | b"CMYK" | b"DeviceRGB" | b"RGB" | b"DeviceGray" | b"G" | b"Pattern" | b"CalCMYK"))
}

/// Whether the resolved color space is Indexed, including its inline abbreviation.
pub(crate) fn is_indexed(cs: Option<&Object<'_>>) -> bool {
    matches!(cs, Some(Object::Array(a)) if a.flex_iter().next::<Name<'_>>().is_some_and(|n| matches!(n.as_ref(), b"Indexed" | b"I")))
}

/// The image's color space when it is Indexed. `None` for any other space, for an Indexed space
/// without a base or with numeric `hival` and no lookup table, and for an Indexed image that an
/// image codec decodes (JPEG, JPEG 2000, JBIG2, CCITT): the interpreter reads it.
fn indexed_space<'a>(st: &Stream<'_>, cs: Option<&Object<'a>>) -> Option<IndexedSpace<'a>> {
    let Object::Array(a) = cs? else { return None };
    let mut it = a.flex_iter();
    if !matches!(it.next::<Name<'_>>()?.as_ref(), b"Indexed" | b"I") {
        return None;
    }
    let codec = st.filters().iter().any(|f| matches!(f, Filter::DctDecode | Filter::JpxDecode | Filter::Jbig2Decode | Filter::CcittFaxDecode));
    if codec {
        return None;
    }
    let base = it.next::<Object<'a>>()?;
    let hival = it.next::<f64>();
    let lookup = match hival {
        Some(_) => Some(it.next::<Object<'a>>()?),
        None => None,
    };
    Some(IndexedSpace { base, hival, lookup })
}

/// The most bytes a lookup table stream is decoded to. The largest palette is 256 entries of 32
/// colorants (8 KiB); the rest leaves room for what a filter chain or a predictor adds on the way.
const MAX_LOOKUP: usize = 1 << 20;

impl IndexedSpace<'_> {
    /// The highest index and the palette, `comps` bytes for each of its `hival` + 1 entries (the
    /// first entries of a longer lookup table, as the interpreter reads it). `None` when `hival`
    /// isn't a number or isn't an integer from 0 to 255, or the lookup table can't be read or is
    /// shorter than that: the caller then leaves the image to the interpreter.
    fn palette(&self, comps: usize) -> Option<(u8, Vec<u8>)> {
        let written = self.hival?;
        let hival = u8::try_from(written as i64).ok().filter(|h| f64::from(*h) == written)?;
        let len = (usize::from(hival) + 1).checked_mul(comps)?;
        let table = match self.lookup.as_ref()? {
            Object::String(s) => s.as_bytes().get(..len)?.to_vec(),
            Object::Stream(s) => s.decoded_within(MAX_LOOKUP).ok()?.get(..len)?.to_vec(),
            _ => return None,
        };
        Some((hival, table))
    }
}

/// The palette index of each pixel of the Indexed image `st` (`width` × `height` pixels of 1, 2, 4
/// or 8 bits), row by row: its Decode array applied (`[0 2^bpc - 1]` by default), then clamped to
/// `hival` and rounded, as the interpreter draws it. `None` when its samples can't be read, or its
/// BitsPerComponent is present but not 1, 2, 4 or 8.
fn palette_indices(st: &Stream<'_>, width: u32, height: u32, hival: u8) -> Option<Vec<u8>> {
    let d = st.dict();
    let bpc_key = key(d, b"BitsPerComponent", b"BPC");
    let bpc = if d.contains_key(bpc_key) { d.get::<u8>(bpc_key)? } else { 8 };
    if !matches!(bpc, 1 | 2 | 4 | 8) {
        return None;
    }
    let n = u64::from(width) * u64::from(height);
    if n == 0 || n > max_cmyk_pixels() || !samples_fit(n, 1, bpc, 5, || stored_len(st)) {
        return None;
    }
    let bits = usize::from(bpc);
    // In f64, so that the span of two finite f32 endpoints stays finite.
    let max = f64::from((1u32 << bits) - 1);
    let (lo, hi) = match d.get::<Array<'_>>(key(d, b"Decode", b"D")).map(|a| a.iter::<f32>().map(f64::from).collect::<Vec<_>>()).as_deref() {
        Some(&[lo, hi]) if lo.is_finite() && hi.is_finite() => (lo, hi),
        _ => (0.0, max),
    };
    let params = ImageDecodeParams { is_indexed: true, bpc: Some(bpc), num_components: Some(1), target_dimension: None, width, height };
    let decoded = st.decoded_image(&params).ok()?;
    if decoded.image_data.is_some() {
        return None;
    }
    let row = (width as usize * bits).div_ceil(8);
    let data = decoded.data.get(..row * height as usize)?;
    let mut out = reserved(n as usize).ok()?;
    for line in data.chunks_exact(row) {
        for x in 0..width as usize {
            let v = lo + f64::from(sample(line, x, bits)) / max * (hi - lo);
            out.push((v.clamp(0.0, f64::from(hival)) + 0.5) as u8);
        }
    }
    Some(out)
}

/// Sample `x` of a row of samples of `bits` bits (1, 2, 4, 8 or 16), packed from the high bits of
/// each byte; 0 past the row's end.
fn sample(line: &[u8], x: usize, bits: usize) -> u32 {
    match bits {
        16 => line.get(x * 2..x * 2 + 2).map_or(0, |s| s.iter().fold(0u32, |v, b| (v << 8) | u32::from(*b))),
        8 => line.get(x).map_or(0, |b| u32::from(*b)),
        _ => line.get(x * bits / 8).map_or(0, |b| (u32::from(*b) >> (8 - bits - (x * bits) % 8)) & ((1 << bits) - 1)),
    }
}

/// An Indexed image whose base is CMYK ([`cmyk_base`]) or a DeviceN of process plates only
/// ([`process_plates`]), in CMYK: each pixel its palette entry's inks, as a CMYK TIFF. A CMYK base
/// keeps its profile, as a CMYK image does (a DeviceCMYK one takes `intent`). `Ok(None)` for any
/// other image, an image codec's included ([`indexed_space`]); `Err` (a warning) when its palette
/// or samples can't be read. Either way the interpreter then reads the image.
fn indexed_cmyk(st: &Stream<'_>, cs: Option<&Object<'_>>, width: u32, height: u32, intent: Option<&[u8]>) -> Result<Option<ImageBlob>, &'static str> {
    let Some(space) = indexed_space(st, cs) else { return Ok(None) };
    let cmyk = cmyk_base(&space.base);
    let plates = match (&cmyk, &space.base) {
        (None, Object::Array(a)) => match process_plates(a) {
            Some(p) => Some(p),
            None => return Ok(None),
        },
        (None, _) => return Ok(None),
        (Some(_), _) => None,
    };
    let comps = plates.as_ref().map_or(4, Vec::len);
    let (hival, palette) = space.palette(comps).ok_or(UNREAD)?;
    let indices = palette_indices(st, width, height, hival).ok_or(UNREAD)?;
    let mut inks = reserved(indices.len() * 4).map_err(|_| UNREAD)?;
    for i in indices {
        let entry = palette.get(usize::from(i) * comps..(usize::from(i) + 1) * comps).ok_or(UNREAD)?;
        match &plates {
            Some(plates) => inks.extend(plate_inks(entry.iter().map(|v| f32::from(*v) / 255.0), plates)),
            None => inks.extend_from_slice(entry),
        }
    }
    let icc = match cmyk {
        Some((device, profile)) => profile.as_ref().and_then(cmyk_profile).or_else(|| intent.filter(|_| device).map(<[u8]>::to_vec)),
        None => None,
    };
    Inks::new(width, height, inks).and_then(|i| i.into_cmyk_tiff(icc.as_deref(), None)).map(Some).ok_or(UNREAD)
}

/// The profile of the image's four-component `ICCBased` color space, when it is a CMYK profile an
/// image can be tagged with ([`valid_icc`], at most [`MAX_ICC`] bytes). `None` for other color
/// spaces and other profiles: the image then keeps its samples untagged.
fn icc_profile(d: &Dict<'_>) -> Option<Vec<u8>> {
    let a = d.get::<Array<'_>>(key(d, b"ColorSpace", b"CS"))?;
    let mut it = a.flex_iter();
    if it.next::<Name<'_>>()?.as_ref() != b"ICCBased" {
        return None;
    }
    cmyk_profile(&it.next::<Stream<'_>>()?)
}

/// The four-component CMYK profile stream `s` holds, when an image can be tagged with it.
pub(crate) fn cmyk_profile(s: &Stream<'_>) -> Option<Vec<u8>> {
    profile_of(s, 4, *b"CMYK")
}

/// The three-component RGB profile stream `s` holds, when an image can be tagged with it at the size
/// its header gives ([`cms::icc::sized`]): one with bytes past that size is the profile it pads.
pub(crate) fn rgb_profile(s: &Stream<'_>) -> Option<Vec<u8>> {
    let icc = profile_stream(s, 3)?;
    let icc = cms::icc::sized(&icc);
    valid_icc(&icc, *b"RGB ").then(|| icc.into_owned())
}

/// The profile of `n` components and color space `space` that stream `s` holds, when an image
/// can be tagged with it ([`valid_icc`], at most [`MAX_ICC`] bytes).
fn profile_of(s: &Stream<'_>, n: u8, space: [u8; 4]) -> Option<Vec<u8>> {
    let icc = profile_stream(s, n)?;
    valid_icc(&icc, space).then(|| icc.into_owned())
}

/// The data of stream `s`, when it is a profile of `n` components: one byte over [`MAX_ICC`] at most,
/// so a longer profile reads as too long rather than cut short.
fn profile_stream<'a>(s: &'a Stream<'_>, n: u8) -> Option<Cow<'a, [u8]>> {
    (s.dict().get::<u8>(b"N") == Some(n)).then(|| s.decoded_within(MAX_ICC + 1).ok())?
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_JPEG_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The JPEG image `st` holds, kept as it is, when its samples are the gray or RGB colors it
/// paints: one `DCTDecode` filter, no Decode array, no `ColorTransform` decode parameter, no soft
/// mask with `Matte`, and a color space of DeviceGray, DeviceRGB, or `ICCBased` with one or three
/// components and a gray or RGB profile an image can be tagged with, whose component count the
/// JPEG's frame has. An ICC-based image's JPEG carries the space's profile in place of its own.
/// DeviceGray and DeviceRGB images retain their embedded JPEG profile, with or without a mask.
/// Export applies `SourceProfiles` to both: Keep retains supported, valid profiles, Remove strips profile
/// segments, and Untag omits the profile from the PDF color space while preserving JPEG segments.
/// `None` for any other image, CalGray and CalRGB ones included, which the interpreter decodes
/// with their calibration. The caller adds its mask, if any ([`has_mask`]).
pub(crate) fn plain_jpeg(st: &Stream<'_>) -> Option<ImageBlob> {
    #[cfg(test)]
    TEST_JPEG_READS.update(|n| n + 1);
    let d = st.dict();
    if !matches!(st.filters().as_slice(), [Filter::DctDecode]) || d.contains_key(key(d, b"Decode", b"D")) {
        return None;
    }
    // A soft mask with Matte holds colors premultiplied by its matte color, which only the
    // decoded image undoes.
    if has_matte(st) {
        return None;
    }
    // A ColorTransform parameter says how the samples are coded, which a JPEG file on its own
    // doesn't say the same way, so only the decoder applies it.
    let parms = key(d, b"DecodeParms", b"DP");
    if d.get::<Array<'_>>(parms).is_some() || d.get::<Dict<'_>>(parms).is_some_and(|p| p.contains_key(b"ColorTransform")) {
        return None;
    }
    let cs = key(d, b"ColorSpace", b"CS");
    let (n, icc) = if let Some(name) = d.get::<Name<'_>>(cs) {
        match name.as_ref() {
            b"DeviceGray" | b"G" => (1, None),
            b"DeviceRGB" | b"RGB" => (3, None),
            _ => return None,
        }
    } else {
        let a = d.get::<Array<'_>>(cs)?;
        let mut it = a.flex_iter();
        match it.next::<Name<'_>>()?.as_ref() {
            b"ICCBased" => {
                let s = it.next::<Stream<'_>>()?;
                match s.dict().get::<u8>(b"N")? {
                    1 => (1, Some(profile_of(&s, 1, *b"GRAY")?)),
                    3 => (3, Some(profile_of(&s, 3, *b"RGB ")?)),
                    _ => return None,
                }
            }
            _ => return None,
        }
    };
    let raw = st.raw_data();
    if jpeg_components(&raw) != Some(n) {
        return None;
    }
    let bytes = match icc {
        Some(icc) => jpeg_with_icc(&raw, &icc)?,
        None => raw.into_owned(),
    };
    Some(ImageBlob::new("image/jpeg", bytes))
}

/// The CMYK profile of the catalog's PDF/X output intent (`/S /GTS_PDFX` with a four-component
/// `DestOutputProfile`), which DeviceCMYK colors are in. `None` without one.
pub(crate) fn output_intent_cmyk(pdf: &Pdf) -> Option<Vec<u8>> {
    let xref = pdf.xref();
    let intents = xref.get::<Dict<'_>>(xref.root_id())?.get::<Array<'_>>(b"OutputIntents")?;
    let pdfx = intents.iter::<Dict<'_>>().take(MAX_INTENTS).find(|i| i.get::<Name<'_>>(b"S").is_some_and(|s| s.as_ref() == b"GTS_PDFX"))?;
    cmyk_profile(&pdfx.get::<Stream<'_>>(b"DestOutputProfile")?)
}

/// The output intents read before giving up on finding the PDF/X one.
const MAX_INTENTS: usize = 16;

/// Is the image's color space DeviceCMYK (or its inline abbreviation)?
fn device_cmyk(d: &Dict<'_>) -> bool {
    d.get::<Name<'_>>(key(d, b"ColorSpace", b"CS")).is_some_and(|n| matches!(n.as_ref(), b"DeviceCMYK" | b"CMYK"))
}

/// Is the image's color space DeviceGray (or its inline abbreviation)?
pub(crate) fn device_gray(st: &Stream<'_>) -> bool {
    let d = st.dict();
    d.get::<Name<'_>>(key(d, b"ColorSpace", b"CS")).is_some_and(|n| matches!(n.as_ref(), b"DeviceGray" | b"G"))
}

/// The gray levels of RGB samples `rgb` when every pixel is a neutral gray (red, green and blue
/// equal); `None` at the first pixel that is not, and when `rgb` ends with an incomplete pixel.
pub(crate) fn neutral_levels(rgb: &[u8]) -> Option<Vec<u8>> {
    let (px, rest) = rgb.as_chunks::<3>();
    if !rest.is_empty() {
        return None;
    }
    px.iter().map(|&[r, g, b]| (r == g && g == b).then_some(r)).collect()
}

/// Each component's Decode range (`[0 1]` each when the array is missing or malformed).
fn decode_ranges(d: &Dict<'_>) -> [(f32, f32); 4] {
    let mut out = [(0.0, 1.0); 4];
    let Some(a) = d.get::<Array<'_>>(key(d, b"Decode", b"D")) else { return out };
    let v: Vec<f32> = a.iter::<f32>().collect();
    if v.len() == 8 && v.iter().all(|x| x.is_finite()) {
        for (o, p) in out.iter_mut().zip(v.as_chunks::<2>().0) {
            *o = (p[0], p[1]);
        }
    }
    out
}

/// The image `st` (`width` × `height` pixels) in CMYK: `Ok(None)` when it isn't a CMYK image,
/// `Err` (a warning) when it is one that is read as RGB. `intent` is the file's PDF/X output intent
/// profile of CMYK ([`output_intent_cmyk`]), which a DeviceCMYK image is tagged with. `cs` is
/// the resource-resolved color space used for Indexed palettes.
pub(crate) fn cmyk(
    st: &Stream<'_>,
    cs: Option<&Object<'_>>,
    width: u32,
    height: u32,
    intent: Option<&[u8]>,
) -> Result<Option<ImageBlob>, &'static str> {
    let d = st.dict();
    if !cmyk_space(d) {
        if let Some(blob) = indexed_cmyk(st, cs, width, height, intent)? {
            return Ok(Some(blob));
        }
        return process_devicen(st, width, height);
    }
    let ranges = decode_ranges(d);
    let icc = icc_profile(d).or_else(|| intent.filter(|_| device_cmyk(d)).map(<[u8]>::to_vec));
    let filters = st.filters();
    if ranges == INVERTED && matches!(filters.as_slice(), [Filter::DctDecode]) {
        let raw = st.raw_data();
        if jpeg_components(&raw) == Some(4) {
            let jpeg = ImageBlob::new("image/jpeg", raw.into_owned());
            // The color space's profile describes the samples, not one the JPEG carries: the JPEG
            // carries it in place of its own, or, when its segments can't hold it, its inks go in a
            // TIFF carrying it. A JPEG that neither can be done to stays as it is.
            if let Some(icc) = icc.as_deref().filter(|icc| jpeg.cmyk_icc_profile().as_deref() != Some(*icc)) {
                let tagged = jpeg_with_icc(&jpeg.bytes, icc)
                    .map(|bytes| ImageBlob::new("image/jpeg", bytes))
                    .filter(|b| b.cmyk_icc_profile().as_deref() == Some(icc))
                    .or_else(|| jpeg.cmyk().and_then(|i| i.into_cmyk_tiff(Some(icc), None)));
                if let Some(tagged) = tagged {
                    return Ok(Some(tagged));
                }
            }
            return Ok(Some(jpeg));
        }
    }
    let bpc = d.get::<u8>(key(d, b"BitsPerComponent", b"BPC")).unwrap_or(8);
    if !matches!(bpc, 8 | 16) {
        return Err(UNREAD);
    }
    let n = width as u64 * height as u64;
    if n == 0 || n > max_cmyk_pixels() || !samples_fit(n, 4, bpc, 4, || stored_len(st)) {
        return Err(UNREAD);
    }
    let size = usize::from(bpc / 8);
    let params = ImageDecodeParams { is_indexed: false, bpc: Some(bpc), num_components: Some(4), target_dimension: None, width, height };
    let Ok(decoded) = st.decoded_image(&params) else { return Err(UNREAD) };
    let Some(raw) = decoded.data.get(..n as usize * 4 * size) else { return Err(UNREAD) };
    let value = |s: &[u8]| match *s {
        [hi, lo] => u16::from_be_bytes([hi, lo]) as f32 / 65535.0,
        [v] => v as f32 / 255.0,
        _ => 0.0,
    };
    let mut inks = reserved(n as usize * 4).map_err(|_| UNREAD)?;
    inks.extend(
        raw.chunks_exact(size * 4).flat_map(|px| {
            px.chunks_exact(size).zip(ranges).map(|(s, (lo, hi))| ((lo + value(s) * (hi - lo)).clamp(0.0, 1.0) * 255.0).round() as u8)
        }),
    );
    drop(decoded);
    Inks::new(width, height, inks).and_then(|i| i.into_cmyk_tiff(icc.as_deref(), None)).map(Some).ok_or(UNREAD)
}

/// An image in a spot ink read as RGB: why.
pub(crate) const UNREAD_TINTS: &str = "images in a spot ink whose samples couldn't be read were imported in RGB";

/// The image's colour space when it lays one ink: a Separation (`[/Separation name alt tint]`), or
/// a DeviceN of one colorant (`[/DeviceN [name] alt tint …]`), or the base of an Indexed space
/// that is one of these ([`indexed_space`]). `None` for the ink `None`, which paints nothing
/// (ISO 32000-1 §8.6.6.4): the interpreter draws it.
pub(crate) fn one_ink_space<'a>(st: &Stream<'a>, cs: Option<&Object<'a>>) -> Option<Array<'a>> {
    let d = st.dict();
    let a = match indexed_space(st, cs) {
        Some(IndexedSpace { base: Object::Array(base), .. }) => base,
        Some(_) => return None,
        None => d.get::<Array<'a>>(key(d, b"ColorSpace", b"CS"))?,
    };
    let one_ink = matches!(ink_names(&mut a.flex_iter()).as_ref().map(|(_, names)| names.as_slice()), Some([name]) if name != "None");
    one_ink.then_some(a)
}

/// A declared DeviceN space with multiple colorants that aren't all process or None.
pub(crate) fn mixed_ink_space<'a>(space: Option<&Object<'a>>) -> Option<(Array<'a>, Vec<String>)> {
    let Object::Array(a) = space? else { return None };
    let mut it = a.flex_iter();
    if it.next::<Name<'_>>()?.as_ref() != b"DeviceN" {
        return None;
    }
    let names: Vec<_> = it.next::<Array<'_>>()?.iter::<Name<'_>>().take(33).map(|n| n.as_str().to_string()).collect();
    (names.len() >= 2 && names.iter().any(|n| n != "None" && !PROCESS_PLATES.contains(&n.as_str()))).then_some((a.clone(), names))
}

/// Whether the inline image `r` mixes a spot ink with other colorants in the color space that it names. The
/// interpreter looks up the name for an inline image only. `None`: the image has too many pixels to read them
/// for its space, or they can't be decoded.
pub(crate) fn inline_mixed_inks(r: &RasterImage<'_>) -> Option<bool> {
    const MAX_PIXELS: u64 = 1 << 22;
    if u64::from(r.width()) * u64::from(r.height()) > MAX_PIXELS {
        return None;
    }
    let mut mixed = None;
    r.with_inks(None, |image| {
        mixed = Some(matches!(&image.space, InkSpace::Inks(inks) if inks.len() > 1
            && inks.iter().any(|ink| ink.name() != "None" && !PROCESS_PLATES.contains(&ink.name()))));
    });
    mixed
}

/// Bound dimensions, channels, and the aggregate work buffers before examining the tint stream.
pub(crate) fn mixed_ink_pixels(r: &RasterImage<'_>, channels: usize) -> Option<usize> {
    let (w, h) = (r.width(), r.height());
    if channels < 2 || !Separated::fits(w, h, channels) || r.stream().dict().obj_id().is_none() || r.default_color_space().is_some() {
        return None;
    }
    let pixels = usize::try_from(u64::from(w) * u64::from(h)).ok()?;
    // Budget the raw/interleaved data, a plane per ink, composite, alpha, and TIFF/PNG buffers:
    // 32 bytes a pixel for two inks, 8 more for each further ink.
    (pixels.checked_mul(channels.checked_mul(8)?.checked_add(16)?)? <= 128 * 1024 * 1024).then_some(pixels)
}

/// Read ordinary 8-bit DeviceN samples and an optional same-size gray soft mask. The caller
/// has checked the pixel budget and that the document is unencrypted. The interpreter recovers
/// short/long image data, so check exact stream lengths before using it.
/// Only unfiltered or ASCIIHex-encoded samples are read.
pub(crate) fn mixed_ink_samples(r: &RasterImage<'_>, names: &[String], pixels: usize) -> Option<InkImage> {
    let st = r.stream();
    let (w, h) = (r.width(), r.height());
    let samples = pixels.checked_mul(names.len())?;
    if !plain_samples(st, (w, h), samples, true) {
        return None;
    }
    let mask = st.dict().get::<Stream<'_>>(b"SMask");
    if st.dict().contains_key(b"SMask") {
        let m = mask.as_ref()?;
        if m.dict().get::<Name<'_>>(b"ColorSpace")?.as_ref() != b"DeviceGray" || !plain_samples(m, (w, h), pixels, false) {
            return None;
        }
    }
    let mut decoded = None;
    r.with_inks(None, |img| decoded = Some(img));
    let img = decoded?;
    let InkSpace::Inks(inks) = &img.space else { return None };
    if img.width != w
        || img.height != h
        || img.color_space.components() != names.len()
        || img.samples.len() != samples
        || inks.len() != names.len()
        || !inks.iter().zip(names).all(|(ink, name)| ink.name() == name)
        || img.scale_factors != (1.0, 1.0)
    {
        return None;
    }
    match (&img.alpha, mask.is_some()) {
        (None, false) => Some(img),
        (Some(a), true) if (a.width, a.height) == (w, h) && a.data.len() == pixels && a.scale_factors == (1.0, 1.0) => Some(img),
        _ => None,
    }
}

/// Whether `st` is an image of `size` with 8-bit samples, written as whole numbers, whose
/// dictionary contains only supported entries and whose data decodes to exactly `expected` bytes.
fn plain_samples(st: &Stream<'_>, (w, h): (u32, u32), expected: usize, allow_soft_mask: bool) -> bool {
    let d = st.dict();
    if d.obj_id().is_none()
        || d.get::<Name<'_>>(b"Subtype").is_none_or(|n| n.as_ref() != b"Image")
        || whole(d, b"Width") != Some(w)
        || whole(d, b"Height") != Some(h)
        || whole(d, b"BitsPerComponent") != Some(8)
        || !d.keys().all(|n| match n.as_ref() {
            b"Type" | b"Subtype" | b"Width" | b"Height" | b"ColorSpace" | b"BitsPerComponent" | b"Filter" | b"Length" => true,
            b"SMask" => allow_soft_mask,
            _ => false,
        })
    {
        return false;
    }
    let max_encoded = if d.contains_key(b"Filter") {
        if !d.get::<Name<'_>>(b"Filter").is_some_and(|n| n.as_ref() == b"ASCIIHexDecode") {
            return false;
        }
        // Hex has two digits per byte. Leave bounded room for whitespace and the terminator.
        expected.saturating_mul(4).saturating_add(4096)
    } else {
        expected
    };
    d.get::<usize>(b"Length").is_some_and(|n| n <= max_encoded)
        && matches!(st.raw_data(), Cow::Borrowed(bytes) if bytes.len() <= max_encoded)
        && st.decoded_within(expected).is_ok_and(|bytes| bytes.len() == expected)
}

/// The entry `key` when it is a whole number that fits a `u32`; `None` for a fraction, which the
/// usual integer reads would truncate.
fn whole(d: &Dict<'_>, key: &[u8]) -> Option<u32> {
    let n = d.get::<Number>(key)?;
    if n.as_f64().fract() != 0.0 {
        return None;
    }
    u32::try_from(n.as_i64()).ok()
}

/// The CMYK channel of each colorant of DeviceN space `a` (`None` for the ink `None`) when it has
/// two or more colorants and all are process plates, or `None`. One colorant is an image of one
/// ink ([`one_ink_space`]).
fn process_plates(a: &Array<'_>) -> Option<Vec<Option<usize>>> {
    let (device_n, names) = ink_names(&mut a.flex_iter())?;
    // PDF's own limit is 32 colorants.
    if !device_n || names.len() < 2 || names.len() > 32 {
        return None;
    }
    let plates = names
        .iter()
        .map(|n| match n.as_str() {
            "None" => Some(None),
            n => ["Cyan", "Magenta", "Yellow", "Black"].iter().position(|p| *p == n).map(Some),
        })
        .collect::<Option<Vec<_>>>()?;
    plates.iter().any(Option::is_some).then_some(plates)
}

/// A DeviceN image of process plates only ([`process_plates`]) in CMYK: each colorant's tint in
/// its plate, its Decode array applied, as a CMYK TIFF. `Ok(None)` for any other image, `Err` (a
/// warning) when its samples can't be read.
fn process_devicen(st: &Stream<'_>, width: u32, height: u32) -> Result<Option<ImageBlob>, &'static str> {
    let d = st.dict();
    let Some(plates) = d.get::<Array<'_>>(key(d, b"ColorSpace", b"CS")).and_then(|a| process_plates(&a)) else { return Ok(None) };
    let samples = devicen_samples(st, plates.len(), width, height).ok_or(UNREAD)?;
    let mut inks = reserved(samples.pixels * 4).map_err(|_| UNREAD)?;
    for tints in samples.tints() {
        inks.extend(plate_inks(tints, &plates));
    }
    drop(samples);
    Inks::new(width, height, inks).and_then(|i| i.into_cmyk_tiff(None, None)).map(Some).ok_or(UNREAD)
}

/// The ink amounts of DeviceN image `st` of `comps` colorants (`width` × `height` pixels), a byte
/// per colorant, interleaved, with the decoded samples retained for checking the alternate.
/// Returns `None` on cancellation, if the samples can't be read or fit ([`plates_fit`]),
/// or if the soft mask declares a Matte color ([`has_matte`]).
pub(crate) fn ink_amounts<'a>(st: &Stream<'a>, comps: usize, width: u32, height: u32) -> Option<(DeviceNSamples<'a>, Vec<u8>)> {
    if has_matte(st) || !plates_fit(width, height, comps, || stored_len(st)) {
        return None;
    }
    let samples = devicen_samples(st, comps, width, height)?;
    let mut amounts = reserved(samples.pixels.checked_mul(comps)?).ok()?;
    for (visited, tints) in samples.tints().enumerate() {
        if visited.is_multiple_of(SHOWN_CANCEL_EVERY) && vectorcraft_doc::cancel::is_cancelled() {
            return None;
        }
        amounts.extend(tints.map(|t| (t.clamp(0.0, 1.0) * 255.0).round() as u8));
    }
    Some((samples, amounts))
}

/// The decoded samples of a DeviceN image ([`devicen_samples`]).
pub(crate) struct DeviceNSamples<'a> {
    data: Cow<'a, [u8]>,
    /// How many pixels it has, all of them in `data`.
    pixels: usize,
    /// The bytes of one sample: 1 or 2.
    size: usize,
    /// Each colorant's Decode range.
    ranges: Vec<(f32, f32)>,
}

impl DeviceNSamples<'_> {
    /// The tints of each pixel, one per colorant, the Decode array applied (not clamped).
    fn tints(&self) -> impl Iterator<Item = impl Iterator<Item = f32>> {
        self.pixels_with_tints().map(|(_, tints)| tints)
    }

    /// Each pixel's sample bytes and its tints with the Decode array applied.
    pub(crate) fn pixels_with_tints(&self) -> impl Iterator<Item = (&[u8], impl Iterator<Item = f32>)> {
        let value = |s: &[u8]| match *s {
            [hi, lo] => u16::from_be_bytes([hi, lo]) as f32 / 65535.0,
            [v] => v as f32 / 255.0,
            _ => 0.0,
        };
        self.data.chunks_exact(self.size * self.ranges.len()).take(self.pixels).map(move |px| {
            let tints = px.chunks_exact(self.size).zip(&self.ranges).map(move |(s, (lo, hi))| lo + value(s) * (hi - lo));
            (px, tints)
        })
    }
}

/// The samples of DeviceN image `st` of `comps` colorants, of 8 or 16 bits. `None` when they are
/// of another depth, are too many ([`max_cmyk_pixels`], [`samples_fit`]), can't be decoded or end
/// before the image does.
fn devicen_samples<'a>(st: &Stream<'a>, comps: usize, width: u32, height: u32) -> Option<DeviceNSamples<'a>> {
    let d = st.dict();
    let bpc = d.get::<u8>(key(d, b"BitsPerComponent", b"BPC")).unwrap_or(8);
    let n = u64::from(width) * u64::from(height);
    if !matches!(bpc, 8 | 16) || n == 0 || n > max_cmyk_pixels() || !samples_fit(n, comps, bpc, 4, || stored_len(st)) {
        return None;
    }
    let ranges: Vec<(f32, f32)> = match d.get::<Array<'_>>(key(d, b"Decode", b"D")).map(|a| a.iter::<f32>().collect::<Vec<_>>()) {
        Some(v) if v.len() == 2 * comps && v.iter().all(|x| x.is_finite()) => v.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])).collect(),
        _ => vec![(0.0, 1.0); comps],
    };
    let size = usize::from(bpc / 8);
    let params =
        ImageDecodeParams { is_indexed: false, bpc: Some(bpc), num_components: u8::try_from(comps).ok(), target_dimension: None, width, height };
    let decoded = st.decoded_image(&params).ok()?;
    // An image codec lays its samples out its own way.
    if decoded.image_data.is_some() {
        return None;
    }
    // Within `max_cmyk_pixels` and 32 colorants of 2 bytes this fits a 64-bit `usize`, not always a
    // 32-bit one (the web build): checked.
    let pixels = usize::try_from(n).ok()?;
    let len = pixels.checked_mul(comps)?.checked_mul(size)?;
    (decoded.data.len() >= len).then_some(DeviceNSamples { data: decoded.data, pixels, size, ranges })
}

/// One pixel of a DeviceN space of process plates ([`process_plates`]) in CMYK: each colorant's
/// tint (clamped to 0 to 1) in its plate, the largest where two colorants name the same plate.
fn plate_inks(tints: impl Iterator<Item = f32>, plates: &[Option<usize>]) -> [u8; 4] {
    let mut cmyk = [0.0f32; 4];
    for (tint, plate) in tints.zip(plates) {
        if let Some(c) = plate.and_then(|p| cmyk.get_mut(p)) {
            *c = c.max(tint.clamp(0.0, 1.0));
        }
    }
    cmyk.map(|v| (v * 255.0).round() as u8)
}

/// The tints of the one-component image `st` (`width` × `height` pixels, an image of one ink)
/// as a grayscale image: white where it lays no ink, black at 100 %, its Decode array applied.
/// An Indexed image's pixels take their palette entry's tint ([`palette_indices`]). `Err` (a
/// warning) when its palette or samples can't be read.
pub(crate) fn tint_gray(st: &Stream<'_>, cs: Option<&Object<'_>>, width: u32, height: u32) -> Result<Vec<u8>, &'static str> {
    if let Some(space) = indexed_space(st, cs) {
        let (hival, palette) = space.palette(1).ok_or(UNREAD_TINTS)?;
        let indices = palette_indices(st, width, height, hival).ok_or(UNREAD_TINTS)?;
        let mut out = reserved(indices.len()).map_err(|_| UNREAD_TINTS)?;
        for i in indices {
            out.push(255 - palette.get(usize::from(i)).ok_or(UNREAD_TINTS)?);
        }
        return Ok(out);
    }
    let d = st.dict();
    let bpc = d.get::<u8>(key(d, b"BitsPerComponent", b"BPC")).unwrap_or(8);
    if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
        return Err(UNREAD_TINTS);
    }
    // The same cap as CMYK images'.
    let n = u64::from(width) * u64::from(height);
    if n == 0 || n > max_cmyk_pixels() || !samples_fit(n, 1, bpc, 1, || stored_len(st)) {
        return Err(UNREAD_TINTS);
    }
    let (lo, hi) = match d.get::<Array<'_>>(key(d, b"Decode", b"D")).map(|a| a.iter::<f32>().collect::<Vec<_>>()).as_deref() {
        Some(&[lo, hi]) if lo.is_finite() && hi.is_finite() => (lo, hi),
        _ => (0.0, 1.0),
    };
    let params = ImageDecodeParams { is_indexed: false, bpc: Some(bpc), num_components: Some(1), target_dimension: None, width, height };
    let decoded = st.decoded_image(&params).map_err(|_| UNREAD_TINTS)?;
    // An image codec (JPEG, CCITT, JBIG2, JPEG 2000) says what it decoded to: one gray channel of
    // the image's size, at its own bit depth.
    let bpc = match &decoded.image_data {
        None => bpc,
        Some(i)
            if i.alpha.is_none()
                && matches!(i.color_space, Some(ImageColorSpace::Gray))
                && (i.width, i.height) == (width, height)
                && matches!(i.bits_per_component, 1 | 2 | 4 | 8 | 16) =>
        {
            i.bits_per_component
        }
        Some(_) => return Err(UNREAD_TINTS),
    };
    let bits = usize::from(bpc);
    let row = (width as usize * bits).div_ceil(8);
    let data = decoded.data.get(..row * height as usize).ok_or(UNREAD_TINTS)?;
    let max = ((1u32 << bits) - 1) as f32;
    let mut out = reserved(n as usize).map_err(|_| UNREAD_TINTS)?;
    for line in data.chunks_exact(row) {
        for x in 0..width as usize {
            let tint = (lo + sample(line, x, bits) as f32 / max * (hi - lo)).clamp(0.0, 1.0);
            out.push(((1.0 - tint) * 255.0).round() as u8);
        }
    }
    Ok(out)
}

/// Does the image's soft mask declare colors preblended against a matte color?
pub(crate) fn has_matte(st: &Stream<'_>) -> bool {
    st.dict().get::<Stream<'_>>(b"SMask").is_some_and(|m| m.dict().contains_key(b"Matte"))
}

/// Is the image whose dictionary is `d` an image mask, which the fill color paints? The abbreviated entry of an
/// inline image comes first, as the interpreter reads it.
pub(crate) fn is_image_mask(d: &Dict<'_>) -> bool {
    d.get::<bool>(b"IM").or_else(|| d.get::<bool>(b"ImageMask")).unwrap_or(false)
}

/// Does the image take its transparency from an opacity in its data (`SMaskInData`)? The entry has a meaning for
/// JPEG 2000 data only (ISO 32000-1, Table 89).
fn selects_opacity_in_data(st: &Stream<'_>) -> bool {
    matches!(st.dict().get::<u8>(b"SMaskInData"), Some(1 | 2)) && st.filters().iter().any(|f| matches!(f, Filter::JpxDecode))
}

/// Does the image carry its own transparency (a soft mask, a stencil mask or a colour key)?
pub(crate) fn has_mask(st: &Stream<'_>) -> bool {
    let d = st.dict();
    d.contains_key(b"SMask") || d.contains_key(b"Mask") || selects_opacity_in_data(st)
}

/// Is the transparency of the image ([`has_mask`]) an explicit mask or a color key? The interpreter reads a
/// soft mask in their place when there is one.
pub(crate) fn has_explicit_mask(st: &Stream<'_>) -> bool {
    let d = st.dict();
    d.contains_key(b"Mask") && d.get::<Stream<'_>>(b"SMask").is_none() && !selects_opacity_in_data(st)
}

/// Does the transparency of the image ([`has_mask`]), as `r` draws it, bound its shape? An explicit mask or a
/// color key does (ISO 32000-1, 11.6.4.2). A soft mask does when the graphics state sets `/AIS`, and is an
/// opacity otherwise (11.6.4.3).
pub(crate) fn mask_is_shape(r: &RasterImage<'_>) -> bool {
    r.alpha_is_shape() || has_explicit_mask(r.stream())
}

/// Does the image whose dictionary is `d` ask to be smoothed where it is enlarged (`Interpolate`, ISO 32000-1,
/// 8.9.5.3)? One that says nothing doesn't. The abbreviated entry of an inline image comes first, as the
/// interpreter reads it.
pub(crate) fn interpolates(d: &Dict<'_>) -> bool {
    d.get::<bool>(b"I").or_else(|| d.get::<bool>(b"Interpolate")).unwrap_or(false)
}

/// Whether the mask of the image `st` asks to be smoothed ([`interpolates`]), and its width and height in samples:
/// those of its soft mask, or else of its explicit mask. `None`: the image has no mask with samples of its own
/// (a color key and an opacity in its data have the image's).
pub(crate) fn mask_sampling(st: &Stream<'_>) -> Option<(bool, (u32, u32))> {
    if selects_opacity_in_data(st) {
        return None;
    }
    let d = st.dict();
    let mask = d.get::<Stream<'_>>(b"SMask").or_else(|| d.get::<Stream<'_>>(b"Mask"))?;
    let m = mask.dict();
    let side = |short: &[u8], long: &[u8]| m.get::<u32>(short).or_else(|| m.get::<u32>(long)).filter(|v| *v > 0);
    Some((interpolates(m), (side(b"W", b"Width")?, side(b"H", b"Height")?)))
}

#[cfg(test)]
mod tests {
    use super::{neutral_levels, plates_fit, samples_fit};
    use vectorcraft_doc::MAX_RASTER_ALLOC;
    use vectorcraft_doc::cmyk::MAX_CMYK_PIXELS;
    use vectorcraft_doc::separated::Separated;

    /// At the usual allocation limit, images whose decoded samples fit are accepted without
    /// reading the stored length. Images whose samples exceed the limit are rejected.
    #[test]
    fn samples_past_the_allocation_allowance_are_not_decoded() {
        // Reading the stored length can decrypt the image data.
        let unasked = || -> usize { panic!("the length isn't needed") };
        vectorcraft_doc::with_max_raster_alloc(MAX_RASTER_ALLOC, || {
            assert!(samples_fit(MAX_CMYK_PIXELS, 4, 8, 4, unasked));
            assert!(!samples_fit(MAX_CMYK_PIXELS, 4, 16, 4, unasked), "16-bit samples take twice as much");
            assert!(samples_fit(MAX_RASTER_ALLOC / 64, 32, 16, 4, unasked), "32 colorants of 2 bytes");
            assert!(!samples_fit(MAX_RASTER_ALLOC / 64 + 1, 32, 16, 4, unasked));
            assert!(!samples_fit(u64::MAX, 4, 8, 4, unasked), "an overflowing size");
        });
    }

    /// A raised limit allows larger images when their combined allocations fit and the stored data
    /// is long enough to qualify for the larger allowance.
    #[test]
    fn larger_images_are_read_when_one_image_may_take_more() {
        let rows = u32::try_from(MAX_RASTER_ALLOC / 64 / 4096).unwrap();
        let limit = 2 * MAX_RASTER_ALLOC;
        let pixels = limit / 12;
        vectorcraft_doc::with_max_raster_alloc(limit, || {
            assert!(samples_fit(pixels, 4, 16, 4, || 1 << 20));
            assert!(!samples_fit(pixels + 1, 4, 16, 4, || 1 << 20), "samples and inks exceed the raised limit");
            assert!(!samples_fit(pixels, 4, 16, 4, || 1 << 10), "stored data is too short for the larger allowance");
            assert!(!samples_fit(limit / 6 + 1, 1, 8, 5, || 1 << 20), "only the pixel count exceeds its usual limit");
            assert!(plates_fit(4096, rows + 1, 14, || 1 << 20));
            assert!(!plates_fit(4096, rows + 1, 14, || 1 << 10), "too short for its size");
        });
    }

    /// A page at 300 ppi keeps the plates of six inks. An image whose plates a separated image could
    /// hold doesn't keep them when making it would take more than the allocation allowance.
    #[test]
    fn plates_past_the_allocation_allowance_are_not_kept() {
        assert!(plates_fit(2550, 3300, 6, || 1));
        let rows = u32::try_from(MAX_RASTER_ALLOC / 64 / 4096).unwrap();
        assert!(plates_fit(4096, rows, 14, || 1), "64 bytes a pixel for 14 inks");
        assert!(Separated::fits(4096, rows + 1, 14) && !plates_fit(4096, rows + 1, 14, || 1 << 30));
        assert!(!plates_fit(0, 10, 2, || 1), "an empty image");
    }

    #[test]
    fn neutral_levels_take_gray_pixels_only() {
        assert_eq!(neutral_levels(&[0, 0, 0, 128, 128, 128]), Some(vec![0, 128]));
        assert_eq!(neutral_levels(&[0, 0, 0, 128, 127, 128]), None, "a tinted pixel");
        assert_eq!(neutral_levels(&[42, 42, 42, 255]), None, "an incomplete pixel");
        assert_eq!(neutral_levels(&[]), Some(vec![]));
    }
}
