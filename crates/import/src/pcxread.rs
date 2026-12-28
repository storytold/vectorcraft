//! Reading PCX files (`.pcx`) for File › Open and File › Place, from the ZSoft PCX Technical
//! Reference Manual (release 5). [`is_pcx`] recognizes a file by the first fields of its 128-byte
//! header, and [`decode`] reads its run-length encoded scan lines into RGBA pixels: 1-bit with two
//! colors; 1-bit in two to four planes and 4-bit with up to 16 colors; 2-bit CGA pictures in the
//! four colors their CGA palette settings pick; 8-bit with the
//! 256-color palette after the image data (gray levels without one); and 24-bit color in three
//! 8-bit planes. A file on disk is read in order, a part at a time. The file is untrusted: every
//! read is checked.

use vectorcraft_doc::source::{Source, SourceError};

use super::Result;
use super::load::err;
use super::window::Window;

/// The size of the header, after which the image data starts.
const HEADER: usize = 128;

/// The message for a file whose header or image data ends early.
pub(super) const TRUNCATED: &str = "the PCX file is cut short";

/// The message for a header whose window or line length can't hold its image.
const DAMAGED: &str = "the PCX file's header is damaged";

/// The bytes of the 256-color palette at the end of a file, after its marker.
const PALETTE: usize = 768;

/// The 16 colors of the EGA palette, which files of versions 0 and 3 use instead of the header's.
const EGA: [[u8; 3]; 16] = [
    [0x00, 0x00, 0x00],
    [0x00, 0x00, 0xaa],
    [0x00, 0xaa, 0x00],
    [0x00, 0xaa, 0xaa],
    [0xaa, 0x00, 0x00],
    [0xaa, 0x00, 0xaa],
    [0xaa, 0x55, 0x00],
    [0xaa, 0xaa, 0xaa],
    [0x55, 0x55, 0x55],
    [0x55, 0x55, 0xff],
    [0x55, 0xff, 0x55],
    [0x55, 0xff, 0xff],
    [0xff, 0x55, 0x55],
    [0xff, 0x55, 0xff],
    [0xff, 0xff, 0x55],
    [0xff, 0xff, 0xff],
];

/// Does `bytes` start with a PCX header? The manufacturer byte is `0x0A`, the version 0, 2, 3, 4
/// or 5, the encoding 1 (run-length) and the bits per pixel of each plane 1, 2, 4 or 8.
pub(super) fn is_pcx(bytes: &[u8]) -> bool {
    matches!(bytes, [0x0a, 0 | 2 | 3 | 4 | 5, 1, 1 | 2 | 4 | 8, ..])
}

/// The resolution in the header's HDpi and VDpi fields; `None` when either is 0 or the header is
/// cut short.
pub(super) fn resolution(bytes: &[u8]) -> Option<(f64, f64)> {
    let le = |at: usize| Some(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]));
    let (x, y) = (le(12)?, le(14)?);
    (x > 0 && y > 0).then(|| (f64::from(x), f64::from(y)))
}

/// Is every color of PCX file `file`, which [`decode`] reads, a gray? The format has no gray type:
/// a gray image has a palette of grays, or gray levels without a palette. They are read as RGB.
/// Decodes no pixels.
pub fn is_gray(file: Source<'_>) -> Result<bool, SourceError> {
    let Some(head) = file.head().get(..HEADER) else { return Ok(false) };
    let le = |at: usize| u64::from(u16::from_le_bytes([head[at], head[at + 1]]));
    let gray = |[r, g, b]: &[u8; 3]| r == g && g == b;
    let (bits, planes) = (head[3], head[65]);
    match (bits, planes) {
        (8, 1) => {
            let mut bytes = Window::new(file);
            let Some(at) = palette_marker(&mut bytes)? else { return Ok(true) };
            let colors = bytes.get(at + 1, PALETTE)?.unwrap_or_default();
            if colors.as_chunks::<3>().0.iter().all(gray) {
                return Ok(true);
            }
            // The marker is image data when the image data runs to the end of the file.
            let len = le(66) * (le(10).saturating_sub(le(6)) + 1);
            Ok(packed_end(&mut bytes, len)? == Some(file.len()))
        }
        (8, _) => Ok(false),
        _ => {
            let used = 1usize.checked_shl(u32::from(bits) * u32::from(planes)).unwrap_or(usize::MAX);
            Ok(header_palette(head).iter().take(used).all(gray))
        }
    }
}

/// The colors of an image of fewer than 8 bits per pixel with header `head`.
fn header_palette(head: &[u8]) -> Vec<[u8; 3]> {
    let without = matches!(head[1], 0 | 3);
    match (head[3], head[65]) {
        // A 1-bit image takes the header palette's first two colors; versions without a palette,
        // and headers whose two colors are the same (left unset), give black and white.
        (1, 1) if without || head[16..19] == head[19..22] => vec![[0; 3], [255; 3]],
        // A 2-bit image is a CGA picture, whose header holds CGA palette settings instead of colors.
        (2, 1) => cga(head[16], head[19]),
        _ if without => EGA.to_vec(),
        _ => head[16..64].as_chunks::<3>().0.to_vec(),
    }
}

/// Where the marker of a 256-color palette of an 8-bit one-plane PCX file is; `None` for a file of
/// gray levels. The palette is the file's last 769 bytes, `0x0C` and then the colors, and the image
/// data ends before it. A `0x0C` there is image data instead when the image data runs to the end of
/// the file, which the caller checks.
fn palette_marker(bytes: &mut Window<'_>) -> Result<Option<u64>, SourceError> {
    let Some(at) = bytes.len().checked_sub(1 + PALETTE as u64).filter(|at| *at >= HEADER as u64) else { return Ok(None) };
    Ok((bytes.byte(at)? == Some(0x0c)).then_some(at))
}

/// How the scan lines of a file hold its pixels.
struct Layout {
    /// The bits of a pixel in each plane.
    bits: u8,
    planes: u8,
    /// The image's size in pixels.
    w: usize,
    h: usize,
    /// The bytes of one plane's line.
    line: usize,
}

impl Layout {
    /// That of a file with header `head`; an error when it is damaged or of a kind that isn't read.
    fn of(head: &[u8]) -> Result<Self> {
        let le = |at: usize| usize::from(u16::from_le_bytes([head[at], head[at + 1]]));
        let (bits, planes) = (head[3], head[65]);
        let (x_min, y_min, x_max, y_max) = (le(4), le(6), le(8), le(10));
        let line = le(66);
        if !matches!((bits, planes), (1, 1..=4) | (2 | 4, 1) | (8, 1 | 3)) {
            return Err(err(format!("PCX files with {bits}-bit pixels in {planes} planes can't be read")));
        }
        if x_max < x_min || y_max < y_min {
            return Err(err(DAMAGED));
        }
        let (w, h) = (x_max - x_min + 1, y_max - y_min + 1);
        // Each plane's line holds the row's pixels, padded to an even number of bytes.
        if line * 8 < w * usize::from(bits) {
            return Err(err(DAMAGED));
        }
        Ok(Self { bits, planes, w, h, line })
    }

    /// Are the pixels indices into the palette at the end of the file, or gray levels?
    fn ends_with_palette(&self) -> bool {
        (self.bits, self.planes) == (8, 1)
    }

    /// The bytes of one scan line, all its planes.
    fn scan(&self) -> usize {
        self.line * usize::from(self.planes)
    }

    /// The color of pixel `x` of scan line `row`. An index into the palette at the end of the file,
    /// which is read last, is given as a gray level.
    fn color(&self, row: &[u8], x: usize, palette: &[[u8; 3]]) -> [u8; 3] {
        let plane = |p: usize| row.get(p * self.line..(p + 1) * self.line).unwrap_or_default();
        let sample = |p: usize| plane(p).get(x).copied().unwrap_or(0);
        if self.ends_with_palette() {
            return [sample(0); 3];
        }
        if self.bits == 8 {
            return [0, 1, 2].map(sample);
        }
        let bits = usize::from(self.bits);
        // Plane p gives bits p × bits and up of the color index.
        let index = (0..usize::from(self.planes)).fold(0, |index, p| {
            let at = x * bits;
            let byte = plane(p).get(at / 8).copied().unwrap_or(0);
            let value = (byte >> (8 - bits - at % 8)) & (0xff >> (8 - bits));
            index | usize::from(value) << (p * bits)
        });
        palette.get(index).copied().unwrap_or([0; 3])
    }
}

/// The pixels of PCX file `file`, which [`is_pcx`] accepts, refused when they or the decoded
/// scan lines take more than `max_alloc` bytes (the pixels counted as RGBA) before anything is
/// decoded.
pub(super) fn decode(file: Source<'_>, max_alloc: u64) -> Result<image::RgbaImage> {
    let head = file.head().get(..HEADER).ok_or_else(|| err(TRUNCATED))?;
    let layout = Layout::of(head)?;
    let (w, h, scan) = (layout.w, layout.h, layout.scan());
    let rgba = w as u64 * h as u64 * 4;
    if rgba > max_alloc || scan as u64 * h as u64 > max_alloc {
        return Err(err(format!("an image of {w} × {h} pixels is too large to draw")));
    }
    // Two bytes stand for at most 63, so a file too short for its scan lines is refused before memory
    // is reserved for its pixels.
    if scan as u64 * h as u64 > (file.len() - HEADER as u64).saturating_mul(32) {
        return Err(err(TRUNCATED));
    }
    let palette = header_palette(head);
    let mut img = image::RgbaImage::new(w as u32, h as u32);
    let mut packed = Packed { bytes: Window::new(file), at: HEADER as u64, run: 0, value: 0 };
    let mut row = vec![0; scan];
    for pixels in img.chunks_exact_mut(w * 4) {
        packed.unpack(&mut row)?;
        for (x, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let [r, g, b] = layout.color(&row, x, &palette);
            *pixel = [r, g, b, 255];
        }
    }
    if layout.ends_with_palette() {
        let Packed { mut bytes, at, .. } = packed;
        color_levels(&mut img, &mut bytes, at)?;
    }
    Ok(img)
}

/// Gives the gray levels of `img`, whose image data ends at `end`, the colors of the palette at the
/// end of the file. They stay as they are in a file without one.
fn color_levels(img: &mut image::RgbaImage, bytes: &mut Window<'_>, end: u64) -> Result<()> {
    let len = bytes.len();
    // The image data of a file without a palette may run to its end, whatever it holds.
    let Some(at) = palette_marker(bytes)?.filter(|_| end != len) else {
        // A palette marker right after the image data with fewer than 768 bytes after it is a palette
        // cut short.
        let cut = len - end <= PALETTE as u64 && bytes.byte(end)? == Some(0x0c);
        return if cut { Err(err(TRUNCATED)) } else { Ok(()) };
    };
    if end > at {
        return Err(err(TRUNCATED));
    }
    let colors = bytes.get(at + 1, PALETTE)?.ok_or_else(|| err(TRUNCATED))?.as_chunks::<3>().0;
    for pixel in img.pixels_mut() {
        if let Some([r, g, b]) = colors.get(usize::from(pixel.0[0])) {
            pixel.0 = [*r, *g, *b, 255];
        }
    }
    Ok(())
}

/// The four colors of a CGA picture from header bytes 16 and 19. The top four bits of `background`
/// are the EGA color of index 0. The top three bits of `settings` are the color burst, palette and
/// intensity bits (C, P, I), which pick the other three: with color burst on (C = 0), P = 0 gives
/// green, red and brown and P = 1 gives cyan, magenta and light gray; with it off (C = 1) they are
/// cyan, red and light gray. I = 1 gives the bright version of each (brown becomes yellow).
fn cga(background: u8, settings: u8) -> Vec<[u8; 3]> {
    let foreground: [usize; 3] = match settings >> 6 {
        0 => [2, 4, 6],
        1 => [3, 5, 7],
        _ => [3, 4, 7],
    };
    let bright = if settings & 0x20 != 0 { 8 } else { 0 };
    let ega = |i: usize| EGA.get(i).copied().unwrap_or([0; 3]);
    let mut colors = vec![ega(usize::from(background >> 4))];
    colors.extend(foreground.map(|i| ega(i + bright)));
    colors
}

/// Where the image data of the file `bytes`, `len` bytes once [`Packed`] unpacks it, ends; `None`
/// when the file ends before it.
fn packed_end(bytes: &mut Window<'_>, len: u64) -> Result<Option<u64>, SourceError> {
    let (mut at, mut unpacked) = (HEADER as u64, 0);
    while unpacked < len {
        let Some(b) = bytes.byte(at)? else { return Ok(None) };
        let (read, pixels) = if b & 0xc0 == 0xc0 { (2, u64::from(b & 0x3f)) } else { (1, 1) };
        at += read;
        unpacked += pixels;
    }
    Ok((at <= bytes.len()).then_some(at))
}

/// Run-length encoded image data: a byte with its top two bits set repeats the next byte as many
/// times as its other six bits count, and any other byte stands for itself. Runs may cross the end of
/// a scan line.
struct Packed<'a> {
    bytes: Window<'a>,
    /// Where the next byte is.
    at: u64,
    /// How many times `value` is still repeated.
    run: usize,
    value: u8,
}

impl Packed<'_> {
    /// Fills `out` with the next bytes of the image data.
    fn unpack(&mut self, out: &mut [u8]) -> Result<()> {
        let mut filled = 0;
        while let Some(rest) = out.get_mut(filled..).filter(|rest| !rest.is_empty()) {
            if self.run == 0 {
                let b = self.byte()?;
                (self.run, self.value) = if b & 0xc0 == 0xc0 { (usize::from(b & 0x3f), self.byte()?) } else { (1, b) };
            }
            let n = self.run.min(rest.len());
            rest.iter_mut().take(n).for_each(|byte| *byte = self.value);
            (self.run, filled) = (self.run - n, filled + n);
        }
        Ok(())
    }

    /// The next byte of the file.
    fn byte(&mut self) -> Result<u8> {
        let b = self.bytes.byte(self.at)?.ok_or_else(|| err(TRUNCATED))?;
        self.at += 1;
        Ok(b)
    }
}
