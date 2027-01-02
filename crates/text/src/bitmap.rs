//! Colour bitmap glyphs (`sbix`, as in Apple Color Emoji, and `CBDT`/`CBLC`, as in Noto Color
//! Emoji): the PNG of a glyph's largest strike, placed in font units. An `sbix` record can name the
//! glyph whose picture it draws instead of holding one (`dupe`), or draw it mirrored (`flip`).
//! It is followed once, to a PNG in the same strike, and only for a glyph without a PNG of its own.
//! Other graphic types (`sbix` `jpg `, `tiff`; `CBDT` BGRA and mask data) and `EBDT` (hinting
//! bitmaps of outline fonts) draw nothing.

use kurbo::{Affine, Rect};
use skrifa::bitmap::{BitmapData, BitmapFormat, BitmapGlyph, BitmapStrikes, Origin};
use skrifa::instance::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::raw::tables::sbix::Sbix;
use skrifa::{GlyphId, MetadataProvider};
use vectorcraft_doc::ImageBlob;

/// The most pixels along either side of a glyph image read from a font, as its PNG header gives
/// them. Emoji strikes are at most a few hundred pixels (Apple Color Emoji's largest is 160): a
/// font is untrusted input, and each glyph image is decoded and kept apart (at most 4 MB of pixels).
pub(crate) const MAX_SIDE: u32 = 1024;

/// The most bytes of a glyph image's PNG: twice its largest pixels' raw size, which a PNG
/// (compressed, or stored uncompressed) stays well within.
pub(crate) const MAX_PNG_BYTES: usize = 2 * 4 * (MAX_SIDE as usize) * (MAX_SIDE as usize);

/// A colour bitmap glyph: a PNG drawn in place of an outline. Fill and stroke don't paint it.
#[derive(Debug)]
pub struct GlyphImage {
    /// The PNG, as image objects hold their pixels.
    pub blob: ImageBlob,
    pub width: u32,
    pub height: u32,
    /// Pixel space (0..width, 0..height, y down) → font units (y down, as outlines are).
    pub xf: Affine,
    /// The font's record for the glyph names another glyph's picture (`sbix` `dupe` and `flip`),
    /// which a writer that draws the font's own glyphs may not follow.
    pub from_other_glyph: bool,
}

impl GlyphImage {
    /// The image's pixel rectangle (0..width, 0..height).
    pub fn rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width as f64, self.height as f64)
    }
}

/// Does `font` have colour bitmap strikes?
pub(crate) fn has_colour_bitmaps(font: &skrifa::FontRef<'_>) -> bool {
    strikes(font).is_some()
}

/// Does `font` hold a PNG of glyph `gid`'s own, whether or not [`glyph_image`] takes it? Looked up
/// as writers that draw a font's own glyphs do: in the font's first bitmap table alone.
pub(crate) fn has_png(font: &skrifa::FontRef<'_>, gid: u32) -> bool {
    let glyph = font.bitmap_strikes().glyph_for_size(Size::unscaled(), GlyphId::new(gid));
    glyph.is_some_and(|g| matches!(g.data, BitmapData::Png(_)))
}

fn strikes<'a>(font: &skrifa::FontRef<'a>) -> Option<BitmapStrikes<'a>> {
    [BitmapFormat::Sbix, BitmapFormat::Cbdt]
        .into_iter()
        .filter_map(|format| BitmapStrikes::with_format(font, format))
        .find(|strikes| !strikes.is_empty())
}

/// How an `sbix` record that holds no picture draws the glyph it names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    /// `dupe`: as it is.
    Same,
    /// `flip`: mirrored left to right.
    Mirrored,
}

/// The picture that glyph `gid` takes from the glyph its record names, in the largest of `strikes`
/// (`font`'s `sbix` table) where it does, and how it draws it.
fn named_picture<'a>(font: &skrifa::FontRef<'a>, strikes: &BitmapStrikes<'a>, gid: GlyphId) -> Option<(BitmapGlyph<'a>, Named)> {
    let sbix = font.sbix().ok()?;
    let mut best: Option<(BitmapGlyph<'a>, Named)> = None;
    for index in 0..strikes.len() {
        let Some(strike) = strikes.get(index) else { continue };
        if best.as_ref().is_some_and(|(g, _)| strike.ppem() <= g.ppem_y) {
            continue;
        }
        // `get` gives PNG records alone, so a record that names a glyph is followed once.
        let found = named_glyph(&sbix, index, gid).and_then(|(target, named)| Some((strike.get(target)?, named)));
        best = found.or(best);
    }
    let (mut g, named) = best?;
    // The picture keeps its own offset from the bearings of the glyph it is drawn for.
    // Bearings default to zero when their metrics are unreadable, as with missing outline bounds.
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    g.bearing_x = metrics.left_side_bearing(gid).unwrap_or_default();
    g.bearing_y = metrics.bounds(gid).unwrap_or_default().y_min;
    Some((g, named))
}

/// The glyph that `gid`'s record in strike `index` of `sbix` names, and how it draws it.
fn named_glyph(sbix: &Sbix<'_>, index: usize, gid: GlyphId) -> Option<(GlyphId, Named)> {
    let record = sbix.strikes().get(index).ok()?.glyph_data(gid).ok()??;
    let named = match &record.graphic_type().to_be_bytes() {
        b"dupe" => Named::Same,
        b"flip" => Named::Mirrored,
        _ => return None,
    };
    let target = record.data().first_chunk::<2>()?;
    Some((GlyphId::from(u16::from_be_bytes(*target)), named))
}

/// The PNG a glyph is drawn with, checked against the limits above.
struct StrikePng<'a> {
    glyph: BitmapGlyph<'a>,
    /// How the glyph draws the picture its `sbix` record names; `None` for its own.
    named: Option<Named>,
    png: &'a [u8],
    width: u32,
    height: u32,
    /// From an `sbix` table, not `CBDT`.
    sbix: bool,
}

/// Glyph `gid`'s PNG in its largest strike that holds one for it, else the one its `sbix` record
/// names, neither copied nor decoded.
fn strike_png<'a>(font: &skrifa::FontRef<'a>, gid: u32) -> Option<StrikePng<'a>> {
    let strikes = strikes(font)?;
    let sbix = strikes.format() == Some(BitmapFormat::Sbix);
    let gid = GlyphId::new(gid);
    // The glyph's own PNG comes first, even in a smaller strike: writers that draw a font's own
    // glyphs draw that one too.
    let (glyph, named) = match strikes.glyph_for_size(Size::unscaled(), gid) {
        Some(g) => (g, None),
        None if sbix => named_picture(font, &strikes, gid).map(|(g, named)| (g, Some(named)))?,
        None => return None,
    };
    let BitmapData::Png(png) = glyph.data else { return None };
    // The size the PNG decodes to is its header's (`CBDT`'s own metrics may say otherwise).
    let (width, height) = png_size(png)?;
    let sized = |ppem: f32| ppem >= 1.0 && ppem.is_finite();
    let fits = png.len() <= MAX_PNG_BYTES && width <= MAX_SIDE && height <= MAX_SIDE && sized(glyph.ppem_x) && sized(glyph.ppem_y);
    fits.then_some(StrikePng { glyph, named, png, width, height, sbix })
}

/// Does glyph `gid` have an image of its own or by its `sbix` record? It looks at the image's header
/// only, so [`glyph_image`] can still give none, for one with compressed metadata.
pub(crate) fn has_image(font: &skrifa::FontRef<'_>, gid: u32) -> bool {
    strike_png(font, gid).is_some()
}

/// Glyph `gid`'s image in its largest strike that holds a PNG for it, else the one its `sbix`
/// record names.
pub(crate) fn glyph_image(font: &skrifa::FontRef<'_>, upem: f64, gid: u32) -> Option<GlyphImage> {
    let StrikePng { glyph: g, named, png, width: w, height: h, sbix } = strike_png(font, gid)?;
    if has_compressed_metadata(png) {
        return None;
    }
    let (sx, sy) = (upem / f64::from(g.ppem_x), upem / f64::from(g.ppem_y));
    // The image's top left in font units (y up): the outer bearings in font units, the inner ones
    // in pixels, from the bottom left corner for `sbix`.
    let left = f64::from(g.bearing_x) + f64::from(g.inner_bearing_x) * sx;
    let mut top = f64::from(g.bearing_y) + f64::from(g.inner_bearing_y) * sy;
    if g.placement_origin == Origin::BottomLeft {
        top += h as f64 * sy;
    }
    // Apple Color Emoji sits lower than its `sbix` table says (CoreText's look, which the PDF
    // writer's Type 3 glyphs imitate too).
    if sbix {
        top -= 0.128 * upem;
    }
    if !(left.is_finite() && top.is_finite()) {
        return None;
    }
    // A mirrored picture turns over inside its own box.
    let xf = match named {
        Some(Named::Mirrored) => Affine::new([-sx, 0.0, 0.0, sy, left + f64::from(w) * sx, -top]),
        Some(Named::Same) | None => Affine::new([sx, 0.0, 0.0, sy, left, -top]),
    };
    Some(GlyphImage { blob: ImageBlob::png(png.to_vec()), width: w, height: h, xf, from_other_glyph: named.is_some() })
}

/// Whether PNG `bytes` has a chunk of compressed metadata (a colour profile, compressed text): a
/// decoder unpacks it before it reads the image, whatever size the image says.
fn has_compressed_metadata(bytes: &[u8]) -> bool {
    let mut at: usize = 8;
    while let Some(head) = at.checked_add(8).and_then(|end| bytes.get(at..end)) {
        if matches!(&head[4..], b"iCCP" | b"zTXt") {
            return true;
        }
        let len32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        if &head[4..] == b"iTXt" && !itxt_uncompressed(bytes, at, len32) {
            return true;
        }
        // The chunk's data and its checksum follow its length and type.
        at = at.saturating_add(len32 as usize).saturating_add(12);
    }
    false
}

/// Whether an `iTXt` chunk's `data` is stored uncompressed: the compression flag (0 = plain text)
/// follows the keyword's nul. Anything that does not parse as that layout may still be compressed, so
/// the caller treats it as such. The scan stays inside the chunk's declared data: beyond it lie other
/// chunks, and a byte there could pose as the keyword's terminator.
fn itxt_uncompressed(bytes: &[u8], head_at: usize, len: u32) -> bool {
    let from = head_at + 8;
    let data = bytes.get(from..from.saturating_add(len as usize)).unwrap_or(&[]);
    data.iter().position(|&b| b == 0).and_then(|kw| data.get(kw + 1)).is_some_and(|&flag| flag == 0)
}

/// The width and height in PNG `bytes`' header (its signature, then the IHDR chunk); `None` when
/// it doesn't read or a side is 0.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..8)? != b"\x89PNG\r\n\x1a\n" || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let be = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let (w, h) = (be(16)?, be(20)?);
    (w > 0 && h > 0).then_some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG signature and the chunks `types` (each with 2 bytes of data and a checksum).
    fn png(types: &[&[u8; 4]]) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        for t in types {
            b.extend([0, 0, 0, 2]);
            b.extend(*t);
            b.extend([0; 6]);
        }
        b
    }

    #[test]
    fn compressed_metadata_chunks_are_found_wherever_they_are() {
        assert!(!has_compressed_metadata(&png(&[b"IHDR", b"IDAT", b"IEND"])));
        assert!(has_compressed_metadata(&png(&[b"IHDR", b"iCCP", b"IDAT", b"IEND"])));
        assert!(has_compressed_metadata(&png(&[b"IHDR", b"IDAT", b"zTXt"])));
        // A length past the end ends the walk.
        let mut cut = png(&[b"IHDR"]);
        cut.extend([255, 255, 255, 255, b'I', b'D', b'A', b'T']);
        assert!(!has_compressed_metadata(&cut));
    }

    /// A PNG signature and one chunk `t` carrying `data` (the stand-in CRC is never read: the
    /// scan walks lengths and types only).
    fn png_chunk(t: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        b.extend(u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
        b.extend(t);
        b.extend(data);
        b.extend([0; 4]);
        b
    }

    #[test]
    fn an_uncompressed_itxt_needs_no_decompression() {
        assert!(!has_compressed_metadata(&png_chunk(b"iTXt", b"hi\0\0\0\0")), "compression flag 0 stores plain text");
        assert!(has_compressed_metadata(&png_chunk(b"iTXt", b"hi\0\x01\0\0\0")), "compression flag 1 is unpacked by the decoder");
        assert!(has_compressed_metadata(&png_chunk(b"iTXt", b"hi")), "no keyword nul: conservative stays safe");
    }
}
