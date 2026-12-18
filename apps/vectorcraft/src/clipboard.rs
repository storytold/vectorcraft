//! The system clipboard with every format Copy offers and Paste reads
//! (`Services::clipboard`).
//!
//! - Windows: text, SVG, PDF, an enhanced metafile (`CF_ENHMETAFILE`, the vector art office and
//!   drawing apps read), PNG and an opaque bitmap (for apps that don't read PNG) in one go; Paste
//!   reads each of them and EPS, the enhanced metafile that CAD and office apps copy as
//!   vector art (`CF_ENHMETAFILE`; the system makes one of a `CF_METAFILEPICT`), a bitmap as PNG,
//!   else as the device-independent bitmap that screenshots and most apps copy (`CF_DIBV5`,
//!   `CF_DIB`; the system makes them of a `CF_BITMAP`). A read while another app holds the
//!   clipboard open is `Busy`, and a Paste that reads it reports that instead of pasting the internal
//!   clipboard. A paste the user gives reads the clipboard on the thread that runs its work, so an
//!   app that renders its data only when asked for it (delayed rendering) keeps that thread waiting,
//!   not the window.
//! - macOS: text, SVG, PDF and PNG in one go: arboard writes the text, else the PNG as TIFF, and
//!   the other formats are added to the same pasteboard item ([`pasteboard_additions`]); Paste
//!   reads text and bitmaps, the pasteboard's SVG, PDF and EPS as vector art (#1499) and its PNG
//!   or TIFF as they are, as screenshots copy them.
//! - Linux: text, SVG (`image/svg+xml`), PDF (`application/pdf`) and PNG (`image/png`) in one go,
//!   through the compositor's data-control protocol where arboard uses it ([`data_control`]), else
//!   as the owner of the X11 CLIPBOARD selection ([`x11`]); a Copy of one format goes through arboard,
//!   which writes the text, else the PNG as a bitmap. Paste reads copied files, text and bitmaps
//!   through arboard, and the clipboard's SVG and PDF, which arboard does not read, through the same
//!   protocol. On Wayland, arboard's data-control
//!   backend reads the compositor's clipboard (X11 through XWayland only sees what X11 apps
//!   copied), falling back to X11 where the compositor lacks the protocol, and where there is no
//!   X11 either (a Flatpak on GNOME) to the compositor's core protocol on the window's connection:
//!   Copy offers SVG, PDF, PNG and text together, and Paste reads copied files
//!   (`text/uri-list`), SVG, PDF, text and PNG. A clipboard that can't be opened is tried again
//!   after a wait that grows to a minute, not each time Paste asks. On Linux and the BSDs a read waits 2 s at most for the app
//!   that copied to send its data (a bitmap 10 s), and until that app answers, later reads fail at
//!   once; a paste then waits for that read's answer off the UI thread.
//! - Everywhere: files copied in a file manager paste as the first one that is art (SVG, PDF, EPS,
//!   a metafile, a DXF or DWG drawing, an HP-GL plot file or a bitmap), before the clipboard's
//!   other formats (the files' paths as text). A
//!   file of more than 64 MiB is skipped before it is read.

use std::io::{Cursor, Read};
use std::path::PathBuf;

use craft::platform::clipboard::{ClipboardBackend, ClipboardError, ClipboardImage, Flavor};
use vectorcraft_engine::cmd::clipboard::{BITMAP, EMF, EPS, FILE_HEAD, Flavour, PDF, PNG, SVG, TEXT, file_flavour};
#[cfg(any(windows, test, target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
use vectorcraft_ui_egui::sysclip::ClipboardReadError;
#[cfg(any(windows, test))]
use vectorcraft_ui_egui::sysclip::DeferredClipboardRead;

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
const TEXT_VERIFICATION_FAILED: &str = "the clipboard's text could not be verified";

/// Does this platform's system clipboard carry enhanced metafiles, so Copy offers one
/// ([`Session::clipboard_metafile`](vectorcraft_engine::Session::clipboard_metafile))? Windows only.
pub const CARRIES_METAFILES: bool = cfg!(windows);

/// This platform's system clipboard. On Linux, `window`'s Wayland connection carries text, SVG, PDF
/// and PNG where arboard can't open (GNOME has no data-control protocol, a Flatpak there no X11).
pub fn system_clipboard(window: Option<std::sync::Arc<winit::window::Window>>) -> Box<dyn ClipboardBackend> {
    #[cfg(windows)]
    let cb = {
        let _ = window;
        Box::<win::Clipboard>::default()
    };
    #[cfg(not(windows))]
    let cb = Box::new(portable::Clipboard::new(window));
    cb
}

/// The macOS general pasteboard's change count (`Services::clipboard_changes`).
#[cfg(target_os = "macos")]
pub(crate) use mac::change_count;
#[cfg(windows)]
pub(crate) use win::{
    capture_native_offer, capture_offer, prepare_shortcut_paste, publish_editor_clipboard, publish_editor_clipboard_owner, shortcut_text,
};
#[cfg(windows)]
pub use win::{prepare_paste, written_sequence};

#[cfg(any(windows, test))]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ClipboardStamp {
    pub(crate) sequence: u32,
    pub(crate) owner: Option<usize>,
    pub(crate) formats: Option<Vec<u32>>,
}

/// Prepares a system clipboard operation only when the sequence does not identify our internal copy.
#[cfg(any(windows, test))]
fn prepare_external_offer<T>(sequence: u32, ours: Option<u32>, prepare: impl FnOnce() -> Option<T>) -> Option<T> {
    if sequence != 0 && Some(sequence) == ours {
        return None;
    }
    prepare()
}

/// Matches the captured owner, format list when available, and sequence. We also accept sequence
/// advances observed while we held the clipboard open for a read. An advance outside those reads
/// can mean either that another reader requested a delayed format or that the owner copied again.
/// In either case the user must retry the paste.
#[cfg(any(windows, test))]
pub(crate) fn same_offer(copied: &ClipboardStamp, current: &ClipboardStamp, rendered: Option<&(ClipboardStamp, u32)>) -> bool {
    copied.sequence != 0
        && current.sequence != 0
        && copied.owner == current.owner
        && copied.formats.as_ref().is_none_or(|formats| current.formats.as_ref() == Some(formats))
        && (copied.sequence == current.sequence
            || rendered.is_some_and(|(first, last)| {
                first.owner == current.owner
                    && first.formats == current.formats
                    && *last == current.sequence
                    && copied.sequence.wrapping_sub(first.sequence) <= last.wrapping_sub(first.sequence)
            }))
}

/// What a read of the clipboard gave: the flavour, or the work that makes it from the bytes already
/// copied off the clipboard (a bitmap decoded and encoded as PNG, an owner's data waited for), which
/// a paste runs off the UI thread ([`ClipboardBackend::read_later`]).
pub(crate) enum ClipboardRead {
    /// The flavour.
    Now(Flavour),
    /// The work that makes the flavour.
    Later(MakeFlavour),
}

/// Makes a flavour from bytes read off the clipboard, on any thread: `Ok(None)` when there is
/// nothing to paste, and why when what the clipboard holds can't be read (a bitmap that can't be
/// decoded, an app that never sends its data).
pub(crate) type MakeFlavour = Box<dyn FnOnce() -> Result<Option<Flavour>, String> + Send>;

/// The platform's form of [`MakeFlavour`] for [`ClipboardBackend::read_later`].
type LaterFlavor = Box<dyn FnOnce() -> Option<Flavor> + Send>;

/// The platform's form of [`MakeFlavour`] for [`ClipboardBackend::try_read_later`].
type TryLaterFlavor = craft::platform::clipboard::TryLaterRead;

impl ClipboardRead {
    /// The flavour, made at once when it is work.
    pub(crate) fn flavour(self) -> Result<Option<Flavour>, String> {
        match self {
            Self::Now(f) => Ok(Some(f)),
            Self::Later(make) => make(),
        }
    }
}

/// The engine's name for `mime`: the platform's are not `'static`. `None` for a type the engine has
/// no name for.
fn engine_mime(mime: &str) -> Option<&'static str> {
    [TEXT, SVG, PDF, EPS, EMF, PNG, BITMAP].into_iter().find(|known| *known == mime)
}

/// The engine's names for `mimes`; a type the engine has no name for is dropped.
fn engine_mimes(mimes: &[&str]) -> Vec<&'static str> {
    mimes.iter().filter_map(|m| engine_mime(m)).collect()
}

/// `flavour` as the platform's, unless it is more than `limit` bytes.
fn bounded(flavour: Flavour, limit: u64) -> Result<Flavor, ClipboardError> {
    if flavour.data.len() as u64 > limit {
        return Err(ClipboardError::TooLarge { limit });
    }
    // A bitmap comes back already encoded (PNG, or the TIFF the macOS pasteboard holds), which the
    // app and `Clipboard` take as it is.
    Ok(Flavor::new(flavour.mime, flavour.data))
}

/// The first of `mimes` as `read` reads it, at most `limit` bytes of it. `read` gives why the
/// clipboard can't be read (another app keeps it busy), and so does this.
fn read_flavor(
    mimes: &[&str],
    limit: u64,
    read: impl FnOnce(&[&'static str]) -> Result<Option<ClipboardRead>, String>,
) -> Result<Option<Flavor>, ClipboardError> {
    let Some(read) = read(&engine_mimes(mimes)).map_err(ClipboardError::Other)? else { return Ok(None) };
    read.flavour().map_err(ClipboardError::Other)?.map(|f| bounded(f, limit)).transpose()
}

/// [`read_flavor`] with the slow part of the read left in the work that comes back, which gives
/// the read's error.
fn try_read_later_flavor(
    mimes: &[&str],
    limit: u64,
    read: impl FnOnce(&[&'static str]) -> Result<Option<ClipboardRead>, String>,
) -> Result<Option<TryLaterFlavor>, ClipboardError> {
    let Some(read) = read(&engine_mimes(mimes)).map_err(ClipboardError::Other)? else { return Ok(None) };
    Ok(Some(Box::new(move || read.flavour().map_err(ClipboardError::Other)?.map(|f| bounded(f, limit)).transpose())))
}

/// [`try_read_later_flavor`] whose work gives `None` when the read fails.
fn read_later_flavor(
    mimes: &[&str],
    limit: u64,
    read: impl FnOnce(&[&'static str]) -> Result<Option<ClipboardRead>, String>,
) -> Result<Option<LaterFlavor>, ClipboardError> {
    Ok(try_read_later_flavor(mimes, limit, read)?.map(|work| -> LaterFlavor { Box::new(move || work().ok().flatten()) }))
}

/// Returns work that reads an available clipboard offer on the paste worker.
#[cfg(any(windows, test))]
fn read_on_any_thread_later(
    available: bool,
    mut read: impl FnMut(&[&'static str]) -> Result<Option<ClipboardRead>, ClipboardReadError> + Send + 'static,
    limit: impl Fn(&Flavour) -> u64 + Send + 'static,
) -> Option<DeferredClipboardRead> {
    if !available {
        return None;
    }
    Some(Box::new(move |mimes| {
        let read = read(&engine_mimes(mimes))?;
        read.map_or(Ok(None), ClipboardRead::flavour)
            .map_err(ClipboardReadError::from)?
            .map(|f| {
                let limit = limit(&f);
                bounded(f, limit).map_err(ClipboardReadError::from)
            })
            .transpose()
    }))
}

/// The clipboard's bitmap as RGBA8, at most `limit` bytes of it before it is decoded. Only a PNG is
/// decoded here: the app takes any other bitmap through [`read_flavor`].
fn read_image_flavor(
    limit: u64,
    read: impl FnOnce(&[&'static str]) -> Result<Option<ClipboardRead>, String>,
) -> Result<Option<ClipboardImage>, ClipboardError> {
    let Some(flavor) = read_flavor(&[BITMAP], limit, read)? else { return Ok(None) };
    let Some(img) = decode_png(&flavor.data) else { return Ok(None) };
    let (width, height) = (img.width(), img.height());
    Ok(Some(ClipboardImage { width, height, rgba: img.into_raw() }))
}

/// The registered Windows clipboard formats a flavour is written under (and read from, first held
/// first).
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_formats(mime: &str) -> &'static [&'static str] {
    match mime {
        SVG => &["image/svg+xml"],
        PDF => &["Portable Document Format", "application/pdf"],
        EPS => &["Encapsulated PostScript", "application/postscript"],
        PNG => &["PNG"],
        _ => &[],
    }
}

/// The macOS pasteboard types Paste reads for `mime` (`image/*`: any bitmap), best first, each with
/// the MIME type of its data. They are the system's uniform type identifiers (the values of
/// `NSPasteboardTypePDF`, `NSPasteboardTypePNG` and `NSPasteboardTypeTIFF` among them) and the
/// older name some apps still give PDF. Text is read through arboard.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn pasteboard_types(mime: &str) -> &'static [(&'static str, &'static str)] {
    match mime {
        SVG => &[("public.svg-image", SVG)],
        PDF => &[("com.adobe.pdf", PDF), ("Apple PDF pasteboard type", PDF)], // brand-ok: the system's type identifier
        EPS => &[("com.adobe.encapsulated-postscript", EPS)],                 // brand-ok: the system's type identifier
        BITMAP => &[("public.png", PNG), ("public.tiff", "image/tiff")],
        _ => &[],
    }
}

/// The pasteboard types and data Copy adds on macOS to the item arboard wrote (the text, else the
/// PNG as TIFF), in the order of `flavors` (best first): the SVG, PDF and EPS under the first of
/// their [`pasteboard_types`], and the PNG as `public.png`. Text, empty flavours and flavours the
/// pasteboard has no type for are left out.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn pasteboard_additions(flavors: &[Flavor]) -> Vec<(&'static str, &[u8])> {
    flavors
        .iter()
        .filter(|f| !f.data.is_empty())
        .filter_map(|f| {
            let t = match engine_mime(&f.mime)? {
                TEXT => return None,
                PNG => "public.png",
                mime => pasteboard_types(mime).first()?.0,
            };
            Some((t, &f.data[..]))
        })
        .collect()
}

/// Most pixels a side of a bitmap another app put on the clipboard (untrusted data).
const MAX_SIDE: u32 = 32_768;

fn decode_png(png: &[u8]) -> Option<image::RgbaImage> {
    Some(image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8())
}

/// `img` as a PNG flavour.
fn png_flavour(img: &image::RgbaImage) -> Option<Flavour> {
    let mut data = vec![];
    img.write_to(&mut Cursor::new(&mut data), image::ImageFormat::Png).ok()?;
    Some(Flavour { mime: PNG, data })
}

#[cfg(any(windows, test))]
fn editor_image_formats(image: &egui::ColorImage) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    const FILE_HEADER: usize = 14;
    const V4_HEADER: usize = 108;
    const V5_HEADER: usize = 124;
    const LCS_GM_IMAGES: u32 = 4;

    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid clipboard image dimensions or pixel count");
    let [width, height] = image.size;
    let width = i32::try_from(width).map_err(|_| invalid())?.unsigned_abs();
    let height = i32::try_from(height).map_err(|_| invalid())?.unsigned_abs();
    let pixel_count = width.checked_mul(height).filter(|&count| count > 0).ok_or_else(invalid)?;
    let byte_count = pixel_count.checked_mul(4).filter(|&bytes| bytes <= u32::MAX - (FILE_HEADER + V5_HEADER) as u32).ok_or_else(invalid)? as usize;
    if image.pixels.len() != pixel_count as usize {
        return Err(invalid());
    }
    let mut rgba = Vec::with_capacity(byte_count);
    for pixel in &image.pixels {
        rgba.extend_from_slice(&pixel.to_srgba_unmultiplied());
    }
    let rgba = image::RgbaImage::from_raw(width, height, rgba).ok_or_else(invalid)?;
    let png = png_flavour(&rgba).ok_or_else(|| std::io::Error::other("Could not encode clipboard PNG"))?;
    let mut bmp = Vec::new();
    image::codecs::bmp::BmpEncoder::new(&mut bmp)
        .encode(rgba.as_raw(), width, height, image::ExtendedColorType::Rgba8)
        .map_err(std::io::Error::other)?;
    let (header, pixels) = bmp.get(FILE_HEADER..).and_then(|dib| dib.split_at_checked(V4_HEADER)).ok_or_else(invalid)?;
    if header[..4] != (V4_HEADER as u32).to_le_bytes() || pixels.len() != byte_count {
        return Err(std::io::Error::other("Unexpected clipboard BMP layout"));
    }
    let mut dib = Vec::with_capacity(V5_HEADER + byte_count);
    dib.extend_from_slice(&(V5_HEADER as u32).to_le_bytes());
    dib.extend_from_slice(&header[4..]);
    dib.extend_from_slice(&LCS_GM_IMAGES.to_le_bytes());
    dib.resize(V5_HEADER, 0);
    dib.extend_from_slice(pixels);
    Ok((png.data, dib))
}

#[cfg(test)]
mod editor_image_tests {
    use super::*;

    #[test]
    fn editor_image_formats_preserve_alpha_and_row_order() {
        let colors = [egui::Color32::from_rgba_unmultiplied(255, 0, 0, 96), egui::Color32::from_rgba_unmultiplied(0, 0, 255, 192)];
        let image = egui::ColorImage::new([1, 2], colors.to_vec());
        let expected: Vec<u8> = colors.iter().flat_map(egui::Color32::to_srgba_unmultiplied).collect();
        let (png, dib) = editor_image_formats(&image).expect("the image must encode in both clipboard formats");
        assert_eq!(decode_png(&png).expect("the PNG must decode").as_raw().as_slice(), expected.as_slice());
        assert_eq!(dib_image(&dib).expect("the DIBV5 must decode").as_raw().as_slice(), expected.as_slice());
        assert_eq!(dib[..4], 124u32.to_le_bytes());
        assert_eq!(dib[108..112], 4u32.to_le_bytes());
    }

    #[test]
    fn editor_image_formats_reject_inconsistent_dimensions() {
        for size in [[0, 1], [2, 1], [i32::MAX as usize + 1, 1], [i32::MAX as usize, 2]] {
            let mut image = egui::ColorImage::filled([1, 1], egui::Color32::BLACK);
            image.size = size;
            assert_eq!(editor_image_formats(&image).expect_err("invalid image must not encode").kind(), std::io::ErrorKind::InvalidInput);
        }
    }
}

/// A Windows device-independent bitmap (`CF_DIB`, `CF_DIBV5`: a BITMAPINFO header, the colour
/// masks of a BITMAPINFOHEADER, the colour table, then the pixels) as a BMP file, whose header
/// says where the pixels start. `None` when the header is cut short or out of range.
#[cfg_attr(not(windows), allow(dead_code))]
fn dib_file(dib: &[u8]) -> Option<BmpFile<'_>> {
    const BI_BITFIELDS: u32 = 3;
    const BI_ALPHABITFIELDS: u32 = 6;
    let u16_at = |i: usize| Some(u16::from_le_bytes(dib.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(dib.get(i..i + 4)?.try_into().ok()?));
    let header = u32_at(0)?;
    // BITMAPCOREHEADER has 16-bit fields and 3-byte colours; the others 32-bit fields, 4-byte
    // colours and a count of them (0: all a palette of the depth has), the 40-byte one its masks
    // after it.
    let (bits, used, entry, masks) = match header {
        12 => (u16_at(10)?, 0, 3, 0),
        _ => {
            let masks = match (header, u32_at(16)?) {
                (40, BI_BITFIELDS) => 12,
                (40, BI_ALPHABITFIELDS) => 16,
                _ => 0,
            };
            (u16_at(14)?, u32_at(32)?, 4, masks)
        }
    };
    let colours = match used {
        0 if bits <= 8 => 1 << bits,
        n if n <= 256 => n,
        _ => return None,
    };
    let offset = [header, masks, colours * entry].into_iter().try_fold(14u32, u32::checked_add)?;
    let size = u32::try_from(dib.len()).ok()?.checked_add(14)?;
    if offset > size {
        return None;
    }
    let mut header = [0; 14];
    header[0..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&size.to_le_bytes());
    header[10..14].copy_from_slice(&offset.to_le_bytes());
    Some(BmpFile { header, dib, pos: 0 })
}

/// A BMP file read as its 14-byte file header and then the device-independent bitmap, which is
/// read where it is and not copied.
#[cfg_attr(not(windows), allow(dead_code))]
struct BmpFile<'a> {
    header: [u8; 14],
    dib: &'a [u8],
    pos: u64,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl BmpFile<'_> {
    /// The bytes from the read position to the end of the header, or of the bitmap past it.
    fn rest(&self) -> &[u8] {
        let pos = usize::try_from(self.pos).unwrap_or(usize::MAX);
        match pos.checked_sub(self.header.len()) {
            None => self.header.get(pos..).unwrap_or_default(),
            Some(at) => self.dib.get(at..).unwrap_or_default(),
        }
    }
}

impl Read for BmpFile<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let rest = self.rest();
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        std::io::BufRead::consume(self, n);
        Ok(n)
    }
}

impl std::io::BufRead for BmpFile<'_> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        Ok(self.rest())
    }

    fn consume(&mut self, n: usize) {
        self.pos = self.pos.saturating_add(n as u64);
    }
}

impl std::io::Seek for BmpFile<'_> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let len = (self.header.len() + self.dib.len()) as u64;
        let pos = match to {
            std::io::SeekFrom::Start(n) => Some(n),
            std::io::SeekFrom::End(d) => len.checked_add_signed(d),
            std::io::SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = pos.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before the start of the bitmap"))?;
        Ok(self.pos)
    }
}

/// A device-independent bitmap as an image, at most [`MAX_SIDE`] pixels a side. It is opaque when
/// its alpha is zero throughout: screenshots and most apps leave the fourth byte of a 32-bit pixel
/// at zero, even under an alpha mask.
#[cfg_attr(not(windows), allow(dead_code))]
fn dib_image(dib: &[u8]) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::with_format(dib_file(dib)?, image::ImageFormat::Bmp);
    reader.limits(dib_limits());
    let mut img = reader.decode().ok()?.into_rgba8();
    if img.pixels().all(|p| p.0[3] == 0) {
        img.pixels_mut().for_each(|p| p.0[3] = u8::MAX);
    }
    Some(img)
}

/// The limits the BMP decoder reads a device-independent bitmap under: at most [`MAX_SIDE`]
/// pixels a side, and the decoder's default allocation limit for the decoded pixels.
#[cfg_attr(not(windows), allow(dead_code))]
fn dib_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(MAX_SIDE), Some(MAX_SIDE));
    limits
}

/// The most bytes of uncompressed device-independent bitmaps a paste takes from another app
/// (untrusted data), VectorCraft's own limit: a 32-bit bitmap of 8192 × 8192 pixels with the
/// largest header, colour masks and colour table. It is more than [`MAX_BYTES`]: a picture copied
/// in a web browser can come as a bitmap only, 4 bytes a pixel. Each compressed bitmap has
/// [`MAX_BYTES`] to itself instead ([`copy_dibs`]).
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_DIB_BYTES: usize = 4 * 8192 * 8192 + 4096;

/// The first bytes of a device-independent bitmap that tell whether it is compressed: the size of
/// its header and, in a BITMAPINFOHEADER or later one, its compression ([`dib_compressed`]).
#[cfg_attr(not(windows), allow(dead_code))]
const DIB_HEAD: usize = 20;

/// Copy device-independent bitmaps in `ids` order. `size` gives the size the clipboard reports for
/// a format, and `get` copies at most the given number of its first bytes. A format whose size is
/// more than the remaining [`MAX_DIB_BYTES`] is not asked for. Otherwise the header read requests
/// the smaller of [`DIB_HEAD`] bytes and the reported size. A format that returns fewer bytes
/// than requested is skipped. The whole bitmap is copied only when its size fits the limit
/// indicated by the header: each compressed bitmap has [`MAX_BYTES`] to itself (and no more than
/// the remaining budget), and kept uncompressed bitmaps subtract from that shared budget. Failed header checks and oversized
/// compressed bitmaps are discarded before trying the next format. Compressed pixels are decoded
/// by the deferred work.
#[cfg_attr(not(windows), allow(dead_code))]
fn copy_dibs(
    ids: impl IntoIterator<Item = u32>,
    mut size: impl FnMut(u32) -> Option<usize>,
    mut get: impl FnMut(u32, usize) -> Option<Vec<u8>>,
) -> Vec<Vec<u8>> {
    let mut left = MAX_DIB_BYTES;
    ids.into_iter()
        .filter_map(|id| {
            let n = size(id).filter(|&n| n > 0 && n <= left)?;
            // The header read must return the requested byte count before the full copy.
            let head = get(id, n.min(DIB_HEAD)).filter(|head| head.len() == n.min(DIB_HEAD))?;
            let limit = if dib_compressed(&head) { MAX_BYTES.min(left) } else { left };
            // A bitmap no longer than the header bytes was copied whole with them.
            let dib = if n <= DIB_HEAD { Some(head) } else { copy_within(Some(n), limit, || get(id, n)) };
            let dib = dib.filter(|dib| dib_decodes(dib))?;
            if dib_compressed(&dib) {
                if dib.len() > MAX_BYTES {
                    return None;
                }
            } else {
                left -= dib.len();
            }
            Some(dib)
        })
        .collect()
}

/// Whether `dib` has a BITMAPINFOHEADER or later header whose compression is not BI_RGB,
/// BI_BITFIELDS or BI_ALPHABITFIELDS (for example BI_RLE8 or BI_RLE4).
#[cfg_attr(not(windows), allow(dead_code))]
fn dib_compressed(dib: &[u8]) -> bool {
    dib.get(..4) != Some(&12u32.to_le_bytes())
        && dib.get(16..20).is_some_and(|bytes| !matches!(u32::from_le_bytes(bytes.try_into().unwrap_or_default()), 0 | 3 | 6))
}

/// Whether `dib` passes the BMP decoder's header checks under [`dib_limits`] and its decoded
/// pixels fit in the allocation limit. An uncompressed bitmap must also have all rows in the block.
/// A compressed bitmap is checked from its header only; the deferred work decodes its pixels.
#[cfg_attr(not(windows), allow(dead_code))]
fn dib_decodes(dib: &[u8]) -> bool {
    use image::ImageDecoder as _;

    let Some(file) = dib_file(dib) else { return false };
    let offset = u32::from_le_bytes(file.header[10..14].try_into().unwrap_or_default());
    let mut reader = image::ImageReader::with_format(file, image::ImageFormat::Bmp);
    let mut limits = dib_limits();
    reader.limits(limits.clone());
    let Ok(decoder) = reader.into_decoder() else { return false };
    let (w, h) = decoder.dimensions();
    if limits.reserve(decoder.total_bytes()).is_err() {
        return false;
    }
    if dib_compressed(dib) {
        return true;
    }
    let core = dib.get(..4) == Some(&12u32.to_le_bytes());
    let bits_at = if core { 10 } else { 14 };
    let bits = u16::from_le_bytes(dib[bits_at..bits_at + 2].try_into().unwrap_or_default());
    w.checked_mul(u32::from(bits))
        .and_then(|bits| bits.checked_add(31))
        .and_then(|bits| (bits / 32).checked_mul(4))
        .and_then(|stride| stride.checked_mul(h))
        .and_then(|rows| offset.checked_sub(14)?.checked_add(rows))
        .and_then(|end| usize::try_from(end).ok())
        .is_some_and(|end| end <= dib.len())
}

/// The most bytes a paste takes from another app (untrusted data), VectorCraft's own limit: a copied
/// file of more is skipped, and on Wayland a read of more fails. Uncompressed device-independent
/// bitmaps on Windows share [`MAX_DIB_BYTES`] instead.
const MAX_BYTES: usize = 64 << 20;

/// The first of `paths` (files copied in a file manager) that pastes as one of `mimes`, read
/// whole, at most [`MAX_BYTES`]. Only its first bytes are read to tell, so other files cost little.
fn copied_file(paths: Vec<PathBuf>, mimes: &[&'static str]) -> Option<Flavour> {
    copied_file_within(paths, mimes, MAX_BYTES)
}

/// Whether a paste of one of `mimes` can take a copied file: one of them is not text.
fn takes_files(mimes: &[&'static str]) -> bool {
    mimes.iter().any(|&m| m != TEXT)
}

/// [`copied_file`] with a file of more than `limit` bytes skipped.
fn copied_file_within(paths: Vec<PathBuf>, mimes: &[&'static str], limit: usize) -> Option<Flavour> {
    // A list of more than MAX_URIS files (untrusted data) names none, before any file is looked at.
    if paths.len() > MAX_URIS {
        return None;
    }
    paths.into_iter().find_map(|path| {
        // text/uri-list lines end in CRLF (RFC 2483), but arboard splits them on LF only.
        let path = match path.to_str() {
            Some(p) if p.ends_with('\r') => PathBuf::from(p.trim_end_matches('\r')),
            _ => path,
        };
        // A paste sent by automation reads only what its roots allow.
        match path.to_str() {
            Some(p) => {
                if vectorcraft_engine::file_access::check_read(p).is_err() {
                    log::debug!("clipboard: reading a copied file failed: refused by the file access rules");
                    return None;
                }
            }
            // A lossy name would check another file than the one opened.
            None if vectorcraft_engine::file_access::current().is_none() => {}
            None => return None,
        }
        // A device or pipe may never end: only a regular file is read whole.
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return None,
            Err(e) => {
                log::debug!("clipboard: looking up a copied file failed: {:?}", e.kind());
                return None;
            }
        }
        let mut file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(e) => {
                log::debug!("clipboard: opening a copied file failed: {:?}", e.kind());
                return None;
            }
        };
        // The file opened may not be the one looked at: its size is checked before any read.
        let meta = match file.metadata() {
            Ok(meta) => meta,
            Err(e) => {
                log::debug!("clipboard: reading a copied file's size failed: {:?}", e.kind());
                return None;
            }
        };
        if !meta.is_file() || meta.len() > limit as u64 {
            return None;
        }
        let mut head = Vec::with_capacity(FILE_HEAD);
        if let Err(e) = (&mut file).take(FILE_HEAD as u64).read_to_end(&mut head) {
            log::debug!("clipboard: reading a copied file failed: {:?}", e.kind());
            return None;
        }
        let mime = file_flavour(&path.to_string_lossy(), &head, mimes)?;
        let data = read_rest(file, head, limit)?;
        (!data.is_empty()).then_some(Flavour { mime, data })
    })
}

/// `data` (the first bytes read of `file`) followed by the rest of `file`, or `None` when they come
/// to more than `limit` bytes, as when the file grew after its size was checked. At most one byte
/// past `limit` is read.
fn read_rest(file: impl Read, mut data: Vec<u8>, limit: usize) -> Option<Vec<u8>> {
    let more = (limit + 1).saturating_sub(data.len());
    if let Err(e) = file.take(more as u64).read_to_end(&mut data) {
        log::debug!("clipboard: reading a copied file failed: {:?}", e.kind());
        return None;
    }
    (data.len() <= limit).then_some(data)
}

/// The data `copy` takes off the clipboard, called only when `size` (what the clipboard reports
/// before the copy) is known and from 1 to `limit` bytes. `None` without a call otherwise, and
/// when the copy comes to more than `limit` bytes.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn copy_within(size: Option<usize>, limit: usize, copy: impl FnOnce() -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    size.filter(|&n| n > 0 && n <= limit)?;
    copy().filter(|data| data.len() <= limit)
}

/// Copy a listed Windows format within [`MAX_BYTES`]. An unreadable size or copy is an error.
#[cfg(any(windows, test))]
fn copy_listed_within(
    listed: bool,
    size: impl FnOnce() -> Option<usize>,
    copy: impl FnOnce() -> Option<Vec<u8>>,
    unreadable: &str,
) -> Result<Option<Vec<u8>>, String> {
    if !listed {
        return Ok(None);
    }
    let size = size().filter(|&n| n > 0).ok_or_else(|| unreadable.to_string())?;
    if size > MAX_BYTES {
        return Ok(None);
    }
    let data = copy().ok_or_else(|| unreadable.to_string())?;
    Ok((data.len() <= MAX_BYTES).then_some(data))
}

/// What `read` gives for the first of `formats` it reads, trying each in turn: a format whose read
/// fails does not stop the others, and its error comes back only when none of them reads.
/// `Ok(None)` when none is there.
#[cfg(any(windows, target_os = "linux", test))]
fn first_read<M, T, E>(formats: impl IntoIterator<Item = M>, mut read: impl FnMut(M) -> Result<Option<T>, E>) -> Result<Option<T>, E> {
    let mut first_error = None;
    for format in formats {
        match read(format) {
            Ok(Some(data)) => return Ok(Some(data)),
            Ok(None) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    first_error.map_or(Ok(None), Err)
}

/// Read copied files when requested, then try the clipboard formats. Report a failure to open
/// the clipboard as `Busy`. When nothing can be read, report the first read error.
#[cfg(any(windows, test))]
fn read_windows_paste(
    mimes: &[&'static str],
    file_list: impl FnOnce() -> Result<Vec<PathBuf>, ClipboardReadError>,
    read_formats: impl FnOnce() -> Result<Option<ClipboardRead>, ClipboardReadError>,
) -> Result<Option<ClipboardRead>, ClipboardReadError> {
    let mut file_error = None;
    if takes_files(mimes) {
        match file_list() {
            Ok(paths) => {
                if let Some(file) = copied_file(paths, mimes) {
                    return Ok(Some(ClipboardRead::Now(file)));
                }
            }
            Err(ClipboardReadError::Read(ClipboardError::Other(why))) => file_error = Some(why),
            Err(error) => return Err(error),
        }
    }
    match (read_formats(), file_error) {
        (Err(error), _) if error.is_terminal() => Err(error),
        (Ok(Some(ClipboardRead::Later(work))), Some(why)) => Ok(Some(ClipboardRead::Later(Box::new(move || match work() {
            Ok(Some(file)) => Ok(Some(file)),
            _ => Err(why),
        })))),
        (Ok(None) | Err(_), Some(why)) => Err(ClipboardError::Other(why).into()),
        (read, _) => read,
    }
}

#[cfg(any(windows, test))]
fn open_ui_clipboard<L, C>(
    snapshot: bool,
    mut lock: impl FnMut() -> Option<L>,
    mut open: impl FnMut() -> Option<C>,
    mut now: impl FnMut() -> std::time::Duration,
    mut pause: impl FnMut(std::time::Duration),
) -> Result<(L, C), ClipboardError> {
    let end = now() + std::time::Duration::from_millis(50);
    let mut retry = |attempt: &mut dyn FnMut() -> bool| {
        loop {
            if !snapshot && now() >= end {
                return Err(ClipboardError::Busy);
            }
            if attempt() {
                return Ok(());
            }
            let remaining = end.saturating_sub(now());
            if snapshot || remaining.is_zero() {
                return Err(ClipboardError::Busy);
            }
            pause(remaining.min(std::time::Duration::from_millis(5)));
        }
    };
    let mut guard = None;
    retry(&mut || {
        guard = lock();
        guard.is_some()
    })?;
    let mut clipboard = None;
    retry(&mut || {
        clipboard = open();
        clipboard.is_some()
    })?;
    guard.zip(clipboard).ok_or(ClipboardError::Busy)
}

/// The records of an enhanced metafile, which the Windows clipboard holds as a handle
/// (`CF_ENHMETAFILE`) whose records `GetEnhMetaFileBits` copies: `bits` called without a buffer
/// gives their size, and with a buffer copies them and gives how many bytes it copied (0 when it
/// failed). Nothing is copied when the size is 0 or more than `limit` bytes ([`copy_within`]).
#[cfg_attr(not(windows), allow(dead_code))]
fn enhmetafile_bits(mut bits: impl FnMut(Option<&mut [u8]>) -> u32, limit: usize) -> Option<Vec<u8>> {
    let size = usize::try_from(bits(None)).ok();
    copy_within(size, limit, || {
        let mut data = vec![0; size?];
        let copied = usize::try_from(bits(Some(&mut data))).ok()?;
        (copied > 0 && copied <= data.len()).then(|| {
            data.truncate(copied);
            data
        })
    })
}

/// The most bytes of UTF-8 that `utf16` bytes of UTF-16 text come to: a code unit (2 bytes) is at
/// most 3 bytes of UTF-8, and a surrogate pair (4 bytes) is 4.
#[cfg_attr(not(windows), allow(dead_code))]
fn utf8_most(utf16: usize) -> usize {
    utf16.div_ceil(2).saturating_mul(3)
}

/// Read listed Windows text whose UTF-8 would fit within [`MAX_BYTES`]. Empty text yields `None`.
#[cfg(any(windows, test))]
fn read_windows_text(listed: bool, size: impl FnOnce() -> Option<usize>, copy: impl FnOnce() -> Option<Vec<u8>>) -> Result<Option<Vec<u8>>, String> {
    copy_listed_within(listed, || size().map(utf8_most), copy, "the copied text can't be read").map(|text| text.filter(|data| !data.is_empty()))
}

/// Whether a Windows file list (`CF_HDROP`: a `DROPFILES` header, then file names each ended by a
/// NUL and the list by one more, in UTF-16 when the header's `fWide` is set) names at most `limit`
/// files. Counting stops at the first name past `limit`. Return `None` if the header is too short
/// or the offset to the names is outside the block.
#[cfg_attr(not(windows), allow(dead_code))]
fn drop_files_within(block: &[u8], limit: usize) -> Option<bool> {
    let field = |at: usize| Some(u32::from_le_bytes(block.get(at..at.checked_add(4)?)?.try_into().ok()?));
    let start = usize::try_from(field(0)?).ok()?;
    let wide = field(16)?;
    let names = block.get(start..)?;
    let (mut count, mut in_name) = (0usize, false);
    for unit in names.chunks_exact(if wide != 0 { 2 } else { 1 }) {
        if unit.iter().all(|&b| b == 0) {
            if !in_name {
                break;
            }
            in_name = false;
        } else if !in_name {
            in_name = true;
            count += 1;
            if count > limit {
                return Some(false);
            }
        }
    }
    Some(true)
}

/// Read the paths from a listed Windows file list within the byte and file count limits.
/// A failed copy, an invalid header, or a failed path read is an error.
#[cfg(any(windows, test))]
fn read_windows_file_list(
    listed: bool,
    size: impl FnOnce() -> Option<usize>,
    copy: impl FnOnce() -> Option<Vec<u8>>,
    paths: impl FnOnce() -> Option<Vec<PathBuf>>,
) -> Result<Vec<PathBuf>, String> {
    let unreadable = "the copied file list can't be read";
    let Some(block) = copy_listed_within(listed, size, copy, unreadable)? else { return Ok(vec![]) };
    match drop_files_within(&block, MAX_URIS) {
        Some(true) => paths().ok_or_else(|| unreadable.to_string()),
        Some(false) => Ok(vec![]),
        None => Err(unreadable.to_string()),
    }
}

/// The most URIs a copied file list may hold, VectorCraft's own limit: a longer list (untrusted
/// data) names no files.
const MAX_URIS: usize = 1024;

/// The type a file manager offers copied files under (RFC 2483), and what a read of copied files
/// asks the clipboard's offered types for.
const FILE_LIST: &str = "text/uri-list";

/// The local files a `text/uri-list` names, in order ([`file_uri_path`]). Each line holds one URI
/// and a line that starts with `#` is a comment (RFC 2483, section 5); lines end in CRLF or LF.
/// Lines that are not UTF-8 and URIs that don't name a local file are skipped. A list of more than
/// [`MAX_URIS`] URIs names none.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn uri_list_paths(list: &[u8]) -> Vec<PathBuf> {
    let uris: Vec<&[u8]> = list
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
        .take(MAX_URIS + 1)
        .collect();
    if uris.len() > MAX_URIS {
        return vec![];
    }
    uris.into_iter().filter_map(|uri| file_uri_path(std::str::from_utf8(uri).ok()?)).collect()
}

/// The local files GNOME Files' `x-special/gnome-copied-files` names: a first line of `copy` or
/// `cut`, then one URI a line, read as [`uri_list_paths`] reads them. A paste places the files'
/// art either way and leaves the files where they are. No files when the first line is neither.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn gnome_copied_paths(list: &[u8]) -> Vec<PathBuf> {
    let (action, uris) = match list.iter().position(|&b| b == b'\n') {
        Some(end) => (list.get(..end).unwrap_or_default(), list.get(end + 1..).unwrap_or_default()),
        None => (list, &[][..]),
    };
    match action.strip_suffix(b"\r").unwrap_or(action) {
        b"copy" | b"cut" => uri_list_paths(uris),
        _ => vec![],
    }
}

/// The absolute path a `file:` URI names on this machine: `file:/path`, `file:///path` or
/// `file://localhost/path` (RFC 8089, section 2; scheme and host in any letter case), its percent
/// escapes decoded once (RFC 3986, section 2.1) and a fragment (`#…`) left out. None for another
/// scheme, another host, a relative path, a query (`?…`), a bad escape, an escaped NUL or a path
/// that is not UTF-8 once decoded.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let uri = uri.trim_matches(|c: char| c.is_ascii_whitespace());
    let uri = uri.split_once('#').map_or(uri, |(before, _)| before);
    if uri.contains('?') {
        return None;
    }
    let scheme = uri.get(..5).filter(|s| s.eq_ignore_ascii_case("file:"))?;
    let rest = uri.get(scheme.len()..)?;
    let path = match rest.strip_prefix("//") {
        Some(authority_and_path) => {
            let slash = authority_and_path.find('/')?;
            let host = authority_and_path.get(..slash)?;
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                return None;
            }
            authority_and_path.get(slash..)?
        }
        None => rest.starts_with('/').then_some(rest)?,
    };
    let mut bytes = Vec::with_capacity(path.len());
    let mut it = path.bytes();
    while let Some(b) = it.next() {
        if b == b'%' {
            let hex = |d: Option<u8>| char::from(d?).to_digit(16);
            let (hi, lo) = (hex(it.next())?, hex(it.next())?);
            bytes.push(u8::try_from(hi * 16 + lo).ok()?);
        } else {
            bytes.push(b);
        }
    }
    if bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

#[cfg(windows)]
mod win {
    use std::io;
    use std::num::{NonZeroU32, NonZeroUsize};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

    use clipboard_win::{formats, options::NoClear, raw};
    use craft::platform::clipboard::ClipboardLimits;
    use eframe::{WindowsClipboardOutput, WindowsClipboardPublication};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use std::path::PathBuf;

    use windows::Win32::Foundation::{ERROR_INVALID_DATA, HANDLE};
    use windows::Win32::Graphics::Gdi::{DeleteEnhMetaFile, GetEnhMetaFileBits, HENHMETAFILE, SetEnhMetaFileBits};
    use windows::Win32::System::DataExchange::SetClipboardData;

    use super::{
        BITMAP, ClipboardBackend, ClipboardError, ClipboardImage, ClipboardRead, ClipboardReadError, ClipboardStamp, Cursor, DIB_HEAD,
        DeferredClipboardRead, EMF, Flavor, Flavour, LaterFlavor, MAX_BYTES, PNG, SVG, TEXT, TryLaterFlavor, copy_dibs, copy_within, decode_png,
        dib_image, engine_mimes, enhmetafile_bits, first_read, open_ui_clipboard, png_flavour, prepare_external_offer, read_flavor,
        read_image_flavor, read_later_flavor, read_on_any_thread_later, read_windows_file_list, read_windows_paste, read_windows_text, same_offer,
        try_read_later_flavor, windows_formats,
    };

    /// The device-independent bitmaps, the one that carries alpha first. Each is there whenever the
    /// other or a `CF_BITMAP` is: the system converts between them.
    const DIBS: [u32; 2] = [formats::CF_DIBV5, formats::CF_DIB];

    /// Serializes opens because a second thread's open and close end the first thread's open.
    static CLIPBOARD_LOCK: Mutex<Option<(ClipboardStamp, u32)>> = Mutex::new(None);
    static WRITTEN_SEQUENCE: AtomicU32 = AtomicU32::new(0);

    pub fn written_sequence() -> Option<u32> {
        NonZeroU32::new(WRITTEN_SEQUENCE.load(Ordering::Relaxed)).map(NonZeroU32::get)
    }

    fn stamp(formats: Option<Vec<u32>>) -> ClipboardStamp {
        ClipboardStamp { sequence: raw::seq_num().map_or(0, NonZeroU32::get), owner: raw::get_owner().map(|owner| owner.as_ptr().addr()), formats }
    }

    fn open_stamp() -> ClipboardStamp {
        let formats: Vec<_> = raw::EnumFormats::new().collect();
        stamp((raw::count_formats() == Some(formats.len())).then_some(formats))
    }

    pub(crate) fn capture_native_offer() -> ClipboardStamp {
        stamp(None)
    }

    pub(crate) fn publish_editor_clipboard(
        window: &winit::window::Window,
        output: WindowsClipboardOutput<'_>,
    ) -> io::Result<WindowsClipboardPublication> {
        let handle = window.window_handle().map_err(io::Error::other)?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err(io::Error::other("Missing Windows clipboard owner"));
        };
        publish_editor_clipboard_owner(handle.hwnd.get() as usize, output)
    }

    pub(crate) fn publish_editor_clipboard_owner(owner: usize, output: WindowsClipboardOutput<'_>) -> io::Result<WindowsClipboardPublication> {
        let owner = owner as *mut std::ffi::c_void;
        let write_error = |error: clipboard_win::ErrorCode| io::Error::from_raw_os_error(error.raw_code());
        let open_for_write = || {
            let open = OpenClipboard::with_owner(OpenMode::Try, owner).map_err(|error| io::Error::other(error.to_string()))?;
            raw::empty().map_err(write_error)?;
            Ok::<_, io::Error>(open)
        };
        let _open = match output {
            WindowsClipboardOutput::Text(text) => {
                if text.is_empty() {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "Clipboard text is empty"));
                }
                let open = open_for_write()?;
                raw::set_string_with(text, NoClear).map_err(write_error)?;
                open
            }
            WindowsClipboardOutput::Image(image) => {
                let (png, dib) = super::editor_image_formats(image)?;
                let png_format = formats_of(PNG).next().ok_or_else(|| io::Error::other("Could not register clipboard PNG format"))?;
                let open = open_for_write()?;
                raw::set_without_clear(png_format, &png).map_err(write_error)?;
                raw::set_without_clear(formats::CF_DIBV5, &dib).map_err(write_error)?;
                open
            }
        };
        let ClipboardStamp { sequence, owner, formats } = open_stamp();
        Ok(WindowsClipboardPublication {
            sequence: NonZeroU32::new(sequence).ok_or_else(|| io::Error::other("Missing clipboard publication sequence"))?,
            owner,
            formats: formats.ok_or_else(|| io::Error::other("Could not list clipboard publication formats"))?,
        })
    }

    /// Captures the offer using metadata and leaves all reads to the paste worker.
    pub fn prepare_paste(mimes: &[&str], ours: Option<u32>) -> Option<DeferredClipboardRead> {
        prepare_external_offer(raw::seq_num().map_or(0, NonZeroU32::get), ours, || {
            let (copied, available) = match OpenClipboard::new(OpenMode::Snapshot) {
                Ok(_open) => (open_stamp(), Clipboard.has(mimes)),
                Err(_) => (stamp(None), true),
            };
            prepare_shortcut_paste(Arc::new(copied), ours, available)
        })
    }

    /// Captures an offer without waiting for the clipboard or requesting data.
    pub(crate) fn capture_offer() -> ClipboardStamp {
        let copied = stamp(None);
        prepare_external_offer(copied.sequence, written_sequence(), || {
            let _open = OpenClipboard::new(OpenMode::Snapshot).ok()?;
            Some(open_stamp())
        })
        .unwrap_or(copied)
    }

    /// Checks a shortcut's captured offer and reads its formats on the paste worker.
    pub(crate) fn prepare_shortcut_paste(copied: Arc<ClipboardStamp>, ours: Option<u32>, available: bool) -> Option<DeferredClipboardRead> {
        prepare_external_offer(copied.sequence, ours, || {
            let limits = ClipboardLimits::default();
            read_on_any_thread_later(
                available,
                move |mimes| Clipboard.read_deferred(mimes, Some(&copied), OpenMode::Wait),
                move |f| if f.mime == SVG || f.mime.starts_with("text/") { limits.text_bytes } else { limits.image_bytes },
            )
        })
    }

    /// Reads only Unicode text for a keyboard paste into a text editor.
    pub(crate) fn shortcut_text(copied: Option<&ClipboardStamp>) -> Result<Option<String>, ClipboardError> {
        let text =
            with_unchanged(copied, OpenMode::Try, || read_one(TEXT)).map_err(ClipboardReadError::into_platform)?.map_err(ClipboardError::Other)?;
        Ok(text
            .map_or(Ok(None), ClipboardRead::flavour)
            .map_err(ClipboardError::Other)?
            .and_then(|text| String::from_utf8(text.data).ok())
            .map(|text| text.replace("\r\n", "\n"))
            .filter(|text| !text.is_empty()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn shortcut_without_an_offer_reports_busy() {
            let _held = CLIPBOARD_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            assert!(matches!(shortcut_text(None), Err(ClipboardError::Busy)));
        }
    }

    /// How an open takes [`CLIPBOARD_LOCK`].
    #[derive(Clone, Copy)]
    enum OpenMode {
        /// Waits for it: the work of a paste, off the UI thread.
        Wait,
        /// Gives up after about 50 ms, as a failed open does: the UI thread.
        Try,
        /// Tries once without waiting to capture metadata on the UI thread.
        Snapshot,
    }

    /// Keeps the lock held until the clipboard closes, with fields dropped in declaration order.
    struct OpenClipboard {
        _clipboard: clipboard_win::Clipboard,
        rendered: MutexGuard<'static, Option<(ClipboardStamp, u32)>>,
    }

    impl OpenClipboard {
        /// Waits for the lock with `Wait`. `Try` shares one deadline across both opens.
        /// Opens the clipboard with the lock held and releases both when the guard is dropped.
        fn new(mode: OpenMode) -> Result<Self, ClipboardError> {
            Self::with_owner(mode, std::ptr::null_mut())
        }

        fn with_owner(mode: OpenMode, owner: *mut std::ffi::c_void) -> Result<Self, ClipboardError> {
            if !matches!(mode, OpenMode::Wait) {
                let start = std::time::Instant::now();
                let (lock, clipboard) = open_ui_clipboard(
                    matches!(mode, OpenMode::Snapshot),
                    || match CLIPBOARD_LOCK.try_lock() {
                        Ok(guard) => Some(guard),
                        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
                        Err(TryLockError::WouldBlock) => None,
                    },
                    || clipboard_win::Clipboard::new_attempts_for(owner, 0).ok(),
                    || start.elapsed(),
                    std::thread::sleep,
                )?;
                return Ok(Self { _clipboard: clipboard, rendered: lock });
            }
            let lock = match CLIPBOARD_LOCK.lock() {
                Ok(lock) => lock,
                Err(poisoned) => poisoned.into_inner(),
            };
            let clipboard = clipboard_win::Clipboard::new_attempts_for(owner, 10).map_err(|_| ClipboardError::Busy)?;
            Ok(Self { _clipboard: clipboard, rendered: lock })
        }
    }

    fn formats_of(mime: &str) -> impl Iterator<Item = u32> {
        windows_formats(mime).iter().filter_map(|n| raw::register_format(n)).map(NonZeroU32::get)
    }

    fn format_listed(mime: &str) -> bool {
        match mime {
            TEXT => raw::is_format_avail(formats::CF_UNICODETEXT),
            BITMAP => DIBS.into_iter().chain(formats_of(PNG)).any(raw::is_format_avail),
            EMF => raw::is_format_avail(formats::CF_ENHMETAFILE),
            m => formats_of(m).any(raw::is_format_avail),
        }
    }

    fn err(e: impl std::fmt::Display) -> ClipboardError {
        ClipboardError::Other(e.to_string())
    }

    /// `png` over white, as a BMP file (what the bitmap format takes).
    fn opaque_bmp(png: &[u8]) -> Option<Vec<u8>> {
        let img = decode_png(png)?;
        let over = |c: u8, a: u8| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8;
        let mut rgb = Vec::with_capacity(img.as_raw().len() / 4 * 3);
        for p in img.pixels() {
            let [r, g, b, a] = p.0;
            rgb.extend([over(r, a), over(g, a), over(b, a)]);
        }
        let rgb = image::RgbImage::from_raw(img.width(), img.height(), rgb)?;
        let mut bmp = vec![];
        rgb.write_to(&mut Cursor::new(&mut bmp), image::ImageFormat::Bmp).ok()?;
        Some(bmp)
    }

    /// Windows' clipboard, opened afresh by each call.
    #[derive(Default)]
    pub struct Clipboard;

    impl Clipboard {
        /// A device-independent bitmap is copied off the clipboard here and decoded and encoded
        /// as PNG by the work that comes back. Returns an error for a busy clipboard, a replaced
        /// offer, or a failed read when no requested format can be read.
        fn read_deferred(
            &mut self,
            mimes: &[&'static str],
            copied: Option<&ClipboardStamp>,
            mode: OpenMode,
        ) -> Result<Option<ClipboardRead>, ClipboardReadError> {
            read_windows_paste(
                mimes,
                || with_unchanged(copied, mode, file_paths)?.map_err(ClipboardReadError::from),
                || with_unchanged(copied, mode, || first_read(mimes.iter().copied(), read_one))?.map_err(ClipboardReadError::from),
            )
        }
    }

    /// Checks the captured offer and reads it while the clipboard is open. Records any sequence
    /// advances during the read so the same paste can read more formats after delayed rendering.
    fn with_unchanged<T>(copied: Option<&ClipboardStamp>, mode: OpenMode, read: impl FnOnce() -> T) -> Result<T, ClipboardReadError> {
        let mut open = OpenClipboard::new(mode)?;
        let before = open_stamp();
        if copied.is_some_and(|copied| !same_offer(copied, &before, open.rendered.as_ref())) {
            return Err(ClipboardReadError::OfferChanged);
        }
        let value = read();
        let after = stamp(None);
        if before.sequence != 0 && after.sequence != 0 && before.owner == after.owner {
            let first = open
                .rendered
                .take()
                .filter(|(first, last)| first.owner == before.owner && first.formats == before.formats && *last == before.sequence)
                .map_or(before, |(first, _)| first);
            *open.rendered = Some((first, after.sequence));
        } else {
            *open.rendered = None;
            if copied.is_some() {
                return Err(ClipboardReadError::OfferChanged);
            }
        }
        Ok(value)
    }

    impl ClipboardBackend for Clipboard {
        /// Writes every flavour it can; the first failure is reported. The index answered is the
        /// first flavour that was written.
        fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
            let mut result = Ok(());
            let mut first = None;
            {
                let _open = OpenClipboard::new(OpenMode::Try)?;
                raw::empty().map_err(err)?;
                for (i, f) in flavors.iter().enumerate() {
                    let mut set = |r: clipboard_win::SysResult<()>| match r {
                        Ok(()) => {
                            first.get_or_insert(i);
                        }
                        Err(e) if result.is_ok() => result = Err(err(e)),
                        Err(_) => {}
                    };
                    if f.mime == TEXT {
                        set(raw::set_string_with(&String::from_utf8_lossy(&f.data), NoClear));
                        continue;
                    }
                    if f.mime == EMF {
                        set(set_enhmetafile(&f.data));
                        continue;
                    }
                    for id in formats_of(&f.mime) {
                        set(raw::set_without_clear(id, &f.data));
                    }
                    if f.mime == PNG
                        && let Some(bmp) = opaque_bmp(&f.data)
                    {
                        set(raw::set_bitmap_with(&bmp, NoClear));
                    }
                }
                if result.is_ok() {
                    WRITTEN_SEQUENCE.store(raw::seq_num().map_or(0, NonZeroU32::get), Ordering::Relaxed);
                }
            }
            result.map(|()| first.unwrap_or(0))
        }

        fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Flavor>, ClipboardError> {
            let read = self.read_deferred(&engine_mimes(mimes), None, OpenMode::Try).map_err(ClipboardReadError::into_platform)?;
            read_flavor(mimes, limit, |_| Ok(read))
        }

        fn read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<LaterFlavor>, ClipboardError> {
            let read = self.read_deferred(&engine_mimes(mimes), None, OpenMode::Try).map_err(ClipboardReadError::into_platform)?;
            read_later_flavor(mimes, limit, |_| Ok(read))
        }

        fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterFlavor>, ClipboardError> {
            let read = self.read_deferred(&engine_mimes(mimes), None, OpenMode::Try).map_err(ClipboardReadError::into_platform)?;
            try_read_later_flavor(mimes, limit, |_| Ok(read))
        }

        fn read_image(&mut self, limit: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
            let read = self.read_deferred(&[BITMAP], None, OpenMode::Try).map_err(ClipboardReadError::into_platform)?;
            read_image_flavor(limit, |_| Ok(read))
        }

        /// Read the paths copied in a file manager, reporting clipboard and file-list errors.
        fn read_files(&mut self, _limit: usize) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
            let files = with_unchanged(None, OpenMode::Try, file_paths).map_err(ClipboardReadError::into_platform)??;
            Ok(Some(files).filter(|files| !files.is_empty()))
        }

        fn has(&mut self, mimes: &[&str]) -> bool {
            raw::is_format_avail(formats::CF_HDROP) || mimes.iter().copied().any(format_listed)
        }
    }

    /// Read the file list while the clipboard is open. Return an error if it cannot be read.
    fn file_paths() -> Result<Vec<PathBuf>, ClipboardError> {
        let id = formats::CF_HDROP;
        read_windows_file_list(
            raw::is_format_avail(id),
            || size_of(id),
            || copy_bytes(id),
            || {
                let mut files = vec![];
                raw::get_file_list_path(&mut files).ok()?;
                Some(files)
            },
        )
        .map_err(ClipboardError::Other)
    }

    /// Why a bitmap the clipboard holds is not read when it is over `limit` bytes.
    fn too_large(limit: usize) -> String {
        format!("the copied bitmap is over {limit} bytes")
    }

    /// Why a bitmap the clipboard lists is not read when none of its formats can be copied.
    fn not_copied() -> String {
        "the copied bitmap can't be copied off the clipboard".to_string()
    }

    /// The size the clipboard reports for format `id`, while it is open.
    fn size_of(id: u32) -> Option<usize> {
        raw::size(id).map(NonZeroUsize::get)
    }

    /// The data of format `id`, while the clipboard is open, copied only when its size is at most
    /// `limit` bytes ([`copy_within`]).
    fn copy_registered(id: u32, limit: usize) -> Option<Vec<u8>> {
        copy_within(size_of(id), limit, || copy_bytes(id))
    }

    /// Copy the bytes of format `id` while the clipboard is open.
    fn copy_bytes(id: u32) -> Option<Vec<u8>> {
        let mut data = vec![];
        raw::get_vec(id, &mut data).ok()?;
        Some(data)
    }

    /// The first registered format of `mime` the clipboard holds that is not empty and at most
    /// [`MAX_BYTES`]; a larger one is skipped and the next tried.
    fn read_registered(mime: &str) -> Option<Vec<u8>> {
        formats_of(mime).filter(|id| raw::is_format_avail(*id)).find_map(|id| {
            let mut data = copy_registered(id, MAX_BYTES)?;
            // Memory blocks can be longer than the data. SVG text ends at its first NUL.
            if mime == SVG
                && let Some(end) = data.iter().position(|b| *b == 0)
            {
                data.truncate(end);
            }
            (!data.is_empty()).then_some(data)
        })
    }

    /// Puts the EMF file `emf` on the clipboard, while it is open, as its enhanced metafile
    /// (`CF_ENHMETAFILE`). The clipboard owns the metafile once it takes it; one it refuses is
    /// deleted.
    #[allow(unsafe_code)]
    fn set_enhmetafile(emf: &[u8]) -> clipboard_win::SysResult<()> {
        if u32::try_from(emf.len()).is_err() {
            return Err(clipboard_win::ErrorCode::new_system(ERROR_INVALID_DATA.0 as i32));
        }
        // SAFETY: the call reads `emf` (whose length fits a u32, checked above) and makes a new
        // metafile from a copy of it.
        let handle = unsafe { SetEnhMetaFileBits(emf) };
        if handle.is_invalid() {
            return Err(clipboard_win::ErrorCode::last_system());
        }
        // SAFETY: the clipboard is open, and `handle` is a metafile this function made.
        if unsafe { SetClipboardData(formats::CF_ENHMETAFILE, Some(HANDLE(handle.0))) }.is_ok() {
            return Ok(());
        }
        let e = clipboard_win::ErrorCode::last_system();
        // SAFETY: the clipboard did not take `handle`, so it is still this function's to delete.
        unsafe {
            let _ = DeleteEnhMetaFile(Some(handle));
        }
        Err(e)
    }

    /// The enhanced metafile the clipboard holds, while it is open, as the bytes of an EMF file; at
    /// most [`MAX_BYTES`] of them ([`enhmetafile_bits`]).
    #[allow(unsafe_code)]
    fn read_enhmetafile() -> Option<Vec<u8>> {
        if !raw::is_format_avail(formats::CF_ENHMETAFILE) {
            return None;
        }
        let emf = HENHMETAFILE(raw::get_clipboard_data(formats::CF_ENHMETAFILE).ok()?.as_ptr());
        // SAFETY: `emf` is the clipboard's metafile handle, which stays valid while the clipboard is
        // open; the call writes at most the length of the buffer it is given.
        enhmetafile_bits(|buffer| unsafe { GetEnhMetaFileBits(emf, buffer) }, MAX_BYTES)
    }

    /// Copy both bitmap formats while the clipboard is open, then decode them in preference order.
    /// Each copy must fit in the remaining shared [`MAX_DIB_BYTES`](super::MAX_DIB_BYTES) budget.
    /// Kept uncompressed bitmaps subtract from it; each compressed bitmap has a separate [`MAX_BYTES`]
    /// cap, checked on its header before the bitmap is copied ([`copy_dibs`]). `get` copies at most
    /// the given number of a format's first bytes. Compressed pixels are decoded after the
    /// clipboard is closed. If decoding fails, the next kept format is tried. Each copy is
    /// discarded after it is tried, before the image is encoded as PNG. An error when the clipboard
    /// holds a bitmap and none of its formats is kept: one is over the budget, or each fails to
    /// copy, to pass the decoder's header checks or to fit its cap. The work that comes back gives
    /// one when none decodes.
    pub(super) fn read_dibs(
        mut size: impl FnMut(u32) -> Option<usize>,
        get: impl FnMut(u32, usize) -> Option<Vec<u8>>,
    ) -> Result<Option<ClipboardRead>, String> {
        let sizes: Vec<_> = DIBS.into_iter().map(|id| (id, size(id))).collect();
        let sized = |id| sizes.iter().find(|&&(i, _)| i == id).and_then(|&(_, n)| n);
        let dibs = copy_dibs(DIBS, sized, get);
        if dibs.is_empty() {
            return match sizes.iter().filter_map(|&(_, n)| n).max() {
                None => Ok(None),
                Some(n) if n > super::MAX_DIB_BYTES => Err(too_large(super::MAX_DIB_BYTES)),
                Some(_) => Err("the copied bitmap can't be copied off the clipboard or read".to_string()),
            };
        }
        Ok(Some(ClipboardRead::Later(Box::new(move || {
            let decoded = dibs.into_iter().find_map(|dib| dib_image(&dib)).and_then(|img| png_flavour(&img));
            decoded.map(Some).ok_or_else(|| "the copied bitmap can't be decoded".to_string())
        }))))
    }

    /// One flavour, while the clipboard is open. A device-independent bitmap is copied here, and
    /// the work that comes back decodes each captured format in preference order ([`read_dibs`]).
    /// Return an error when a listed format can't be read or a listed picture is empty. Return
    /// `Ok(None)` for an absent format, empty text, or text whose UTF-8 could exceed [`MAX_BYTES`].
    fn read_one(mime: &'static str) -> Result<Option<ClipboardRead>, String> {
        let read = match mime {
            BITMAP => match read_registered(PNG) {
                Some(png) => Some((PNG, png)),
                None => {
                    let png_over = formats_of(PNG).filter(|id| raw::is_format_avail(*id)).any(|id| size_of(id).is_some_and(|n| n > MAX_BYTES));
                    // A format the clipboard lists can still give no size or data: its owner
                    // renders it only when asked, and can fail to.
                    let listed = formats_of(PNG).chain(DIBS).any(raw::is_format_avail);
                    let dibs = read_dibs(size_of, |id, n| {
                        if n <= DIB_HEAD {
                            let mut head = [0; DIB_HEAD];
                            let copied = raw::get(id, &mut head[..n]).ok()?;
                            return head.get(..copied).map(<[u8]>::to_vec);
                        }
                        // The block the clipboard holds keeps its size while it is open: the
                        // copy is of the `n` bytes that size was checked as, and a different
                        // size is refused.
                        let mut dib = Vec::with_capacity(n);
                        raw::get_vec(id, &mut dib).ok()?;
                        (dib.len() == n).then_some(dib)
                    })?;
                    return match dibs {
                        None if png_over => Err(too_large(MAX_BYTES)),
                        None if listed => Err(not_copied()),
                        dibs => Ok(dibs),
                    };
                }
            },
            TEXT => {
                return read_windows_text(
                    format_listed(TEXT),
                    || size_of(formats::CF_UNICODETEXT),
                    || {
                        let mut text = vec![];
                        raw::get_string(&mut text).ok()?;
                        Some(text)
                    },
                )
                .map(|text| text.map(|data| ClipboardRead::Now(Flavour { mime: TEXT, data })));
            }
            EMF => read_enhmetafile().map(|emf| (EMF, emf)),
            m => read_registered(m).map(|data| (m, data)),
        };
        match read {
            Some((mime, data)) => Ok((!data.is_empty()).then_some(ClipboardRead::Now(Flavour { mime, data }))),
            None if format_listed(mime) => Err(format!("the copied {mime} data can't be read")),
            None => Ok(None),
        }
    }
}

/// Reads made on a worker thread and waited for a bounded time: a clipboard owner that never sends
/// its data holds the worker, not the caller. On Linux and the BSDs arboard's reads go through one,
/// and on Linux the Wayland core protocol's reads through another. Built everywhere so it is
/// tested everywhere.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd")),
    allow(dead_code)
)]
mod loads {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
    use std::time::{Duration, Instant};

    /// The longest a read waits for the clipboard's owner to send its data.
    pub(super) const LOAD_WAIT: Duration = Duration::from_secs(2);
    /// The longest a paste's bitmap read of arboard's waits for the app that copied, off the UI
    /// thread: the bitmap's transfer and its PNG decoding happen within the read. A paste waits as
    /// long, from when it was sent, for a read that got no answer in its wait, the core protocol's
    /// text read included. Text, file lists and the UI thread's bitmap check wait [`LOAD_WAIT`].
    pub(super) const IMAGE_WAIT: Duration = Duration::from_secs(10);
    /// What a read says once its worker has stopped.
    pub(super) const GONE: &str = "the clipboard's reader stopped";

    /// `mutex` locked, even after a thread holding it panicked.
    pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A read kept for the next paste and the generation of reads that can be kept.
    pub(super) struct UnansweredSlot<T> {
        /// The last read kept after a timeout.
        pub(super) kept: Option<T>,
        /// Changes when a copy invalidates pending reads.
        generation: u64,
    }

    impl<T> Default for UnansweredSlot<T> {
        fn default() -> Self {
            Self { kept: None, generation: 0 }
        }
    }

    impl<T> UnansweredSlot<T> {
        /// Sends a read, drops the previously kept read, and returns the answer, send time, and generation.
        pub(super) fn ask<A>(&mut self, send: impl FnOnce() -> Result<A, String>) -> Result<(A, Instant, u64), String> {
            let sent = Instant::now();
            let answer = send()?;
            self.kept = None;
            Ok((answer, sent, self.generation))
        }

        /// Keeps a timed-out read if it is current and no newer read is already kept.
        pub(super) fn keep(&mut self, read: T, sent: Instant, generation: u64, sent_at: impl FnOnce(&T) -> Instant) {
            if self.generation == generation && self.kept.as_ref().is_none_or(|kept| sent_at(kept) <= sent) {
                self.kept = Some(read);
            }
        }

        /// Drops the kept read and invalidates any reads still waiting.
        pub(super) fn forget(&mut self) {
            self.kept = None;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// How long the reads of a [`Loads`] wait for the clipboard's owner.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct Waits {
        /// A text or file-list read, the UI thread's bitmap check, and dropping an idle `Loads`.
        pub(super) load: Duration,
        /// A paste's bitmap read off the UI thread, and a paste's wait for a read that got no
        /// answer in its wait.
        pub(super) image: Duration,
    }

    impl Waits {
        /// [`LOAD_WAIT`] and [`IMAGE_WAIT`].
        pub(super) const APP: Self = Self { load: LOAD_WAIT, image: IMAGE_WAIT };
        /// No limit: each wait ends when its answer comes or its worker stops.
        #[cfg(test)]
        pub(super) const UNTIL_ANSWERED: Self = Self { load: Duration::MAX, image: Duration::MAX };
    }

    /// What is left at `now` of `limit` from `sent`; [`Duration::MAX`] (no limit) when the end is
    /// past the clock's range.
    pub(super) fn left(sent: Instant, limit: Duration, now: Instant) -> Duration {
        sent.checked_add(limit).map_or(Duration::MAX, |end| end.saturating_duration_since(now))
    }

    /// What comes on `rx` within `wait`; a wait whose end is past the clock's range has no limit.
    fn recv_within<T>(rx: &mpsc::Receiver<T>, wait: Duration) -> Result<T, mpsc::RecvTimeoutError> {
        match Instant::now().checked_add(wait) {
            Some(_) => rx.recv_timeout(wait),
            None => rx.recv().map_err(mpsc::RecvTimeoutError::from),
        }
    }

    /// Requests of type `R` answered with `A` on a worker thread.
    pub(super) struct Loads<R, A> {
        /// The worker's requests; the worker stops once this is dropped.
        line: Arc<Line<R, A>>,
        /// Disconnected once the worker has let go of what its `load` holds.
        done: mpsc::Receiver<()>,
        /// How long after it was sent dropping `Loads` waits for an unanswered read to end.
        finish: Duration,
        /// How long its reads wait.
        waits: Waits,
    }

    /// Where requests go to a [`Loads`] worker.
    struct Line<R, A> {
        /// Each request goes with the channel its answer is sent on.
        requests: mpsc::Sender<(R, mpsc::Sender<A>)>,
        /// Requests sent and not answered yet, counted down by the worker: while one is open,
        /// reads don't queue behind it.
        open: Arc<AtomicUsize>,
        /// When the last request was sent, and whether the `Loads` has stopped taking requests:
        /// requests are sent with this locked.
        sent: Mutex<Sent>,
    }

    #[derive(Default)]
    struct Sent {
        at: Option<Instant>,
        closed: bool,
    }

    impl<R, A> Line<R, A> {
        /// A line whose worker has stopped.
        fn dead() -> Arc<Self> {
            Arc::new(Self { requests: mpsc::channel().0, open: Arc::default(), sent: Mutex::default() })
        }

        /// `request` sent to the worker ([`Loads::ask`]).
        fn ask(&self, request: R) -> Result<mpsc::Receiver<A>, String> {
            let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
            if sent.closed {
                return Err(GONE.into());
            }
            if self.open.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_err() {
                return Err("the clipboard's owner hasn't answered an earlier read".into());
            }
            let (reply, answer) = mpsc::channel();
            sent.at = Some(Instant::now());
            if self.requests.send((request, reply)).is_err() {
                self.open.fetch_sub(1, Ordering::SeqCst);
                return Err(GONE.into());
            }
            Ok(answer)
        }

        /// Stops taking requests → when the one still unanswered was sent.
        fn close(&self) -> Option<Instant> {
            let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
            sent.closed = true;
            sent.at.filter(|_| self.open.load(Ordering::SeqCst) > 0)
        }
    }

    /// Sends requests to a [`Loads`] worker from another thread while the `Loads` is open.
    pub(super) struct Asker<R, A>(Weak<Line<R, A>>);

    impl<R, A> Clone for Asker<R, A> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<R, A> Asker<R, A> {
        /// [`Loads::ask`]; Err also once the `Loads` has been dropped.
        pub(super) fn ask(&self, request: R) -> Result<mpsc::Receiver<A>, String> {
            self.0.upgrade().ok_or_else(|| GONE.to_string())?.ask(request)
        }
    }

    /// How long, from `now`, dropping `Loads` waits for its worker: until `finish` after the
    /// unanswered read `pending` was sent (not at all if that time has passed), and with no read
    /// unanswered `idle` at most (an idle worker ends at once).
    fn stop_wait(pending: Option<Instant>, now: Instant, finish: Duration, idle: Duration) -> Duration {
        pending.map_or(idle, |sent| left(sent, finish, now))
    }

    impl<R: Send + 'static, A: Send + 'static> Loads<R, A> {
        /// A worker thread named `name` that answers each request with `load`, whose reads wait as
        /// `waits` says; dropping the result waits up to `finish` after an unanswered read was sent
        /// for that read to end. None when the worker can't start.
        pub(super) fn spawn(name: &str, finish: Duration, waits: Waits, mut load: impl FnMut(R) -> A + Send + 'static) -> Option<Self> {
            let (requests, asked) = mpsc::channel::<(R, mpsc::Sender<A>)>();
            let (alive, done) = mpsc::channel::<()>();
            let open = Arc::new(AtomicUsize::new(0));
            let answered = open.clone();
            let work = move || {
                while let Ok((request, reply)) = asked.recv() {
                    let answer = load(request);
                    // Counted down before the answer goes, so its reader can ask again at once.
                    answered.fetch_sub(1, Ordering::SeqCst);
                    // A read that timed out no longer waits: its late answer is dropped.
                    let _ = reply.send(answer);
                }
                // `load` and the clipboard it holds go first: dropping `Loads` waits for `alive`.
                drop(load);
                drop(alive);
            };
            if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(work) {
                // `Backend::open` retries after a failure, and `Reopen` warns once per outage: debug here.
                log::debug!("clipboard: couldn't start the {name} worker: {e}");
                return None;
            }
            Some(Self { line: Arc::new(Line { requests, open, sent: Mutex::default() }), done, finish, waits })
        }

        /// How long its reads wait.
        pub(super) fn waits(&self) -> Waits {
            self.waits
        }

        /// `request` sent to the worker; its answer comes on the channel returned, for
        /// [`wait_for_answer`] here or on another thread. Err when an earlier request is still
        /// unanswered or the worker has stopped.
        pub(super) fn ask(&mut self, request: R) -> Result<mpsc::Receiver<A>, String> {
            self.line.ask(request)
        }

        /// Whether a request sent is still unanswered.
        pub(super) fn waiting(&self) -> bool {
            self.line.open.load(Ordering::SeqCst) > 0
        }

        /// A handle that sends requests from another thread until this is dropped.
        pub(super) fn asker(&self) -> Asker<R, A> {
            Asker(Arc::downgrade(&self.line))
        }

        /// The answer to `request`, or why there is none, after `wait` at most.
        #[cfg(test)]
        pub(super) fn get(&mut self, request: R, wait: Duration) -> Result<A, String> {
            wait_for_answer(&self.ask(request)?, wait)
        }
    }

    /// The answer that comes on `answer` ([`Loads::ask`]), or why there is none, after `wait` at most
    /// ([`Duration::MAX`]: no limit).
    pub(super) fn wait_for_answer<A>(answer: &mpsc::Receiver<A>, wait: Duration) -> Result<A, String> {
        match recv_within(answer, wait) {
            Ok(answer) => Ok(answer),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(format!("the clipboard's owner didn't send its data within {wait:?}")),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(GONE.into()),
        }
    }

    impl<R, A> Drop for Loads<R, A> {
        /// Stops the worker and waits until it has let go of what its `load` holds, as long as
        /// [`stop_wait`] says at most: on X11 the last arboard handle dropped hands what the app
        /// copied to the clipboard manager, and the app's own handle must be that one.
        fn drop(&mut self) {
            // No `Asker` sends after this, and one that holds the line lets go once it has sent.
            let pending = self.line.close();
            drop(std::mem::replace(&mut self.line, Line::dead()));
            let wait = stop_wait(pending, Instant::now(), self.finish, self.waits.load);
            // Nothing is sent on `done`: this ends when the worker drops `alive`, or after `wait`.
            let _ = recv_within(&self.done, wait);
        }
    }

    #[cfg(test)]
    mod tests {
        use std::sync::Arc;

        use super::*;

        /// No limit: a wait ends when its answer comes.
        const UNTIL_ANSWERED: Duration = Duration::MAX;

        #[test]
        fn a_read_that_answers_in_time_gives_the_text() {
            let mut loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, |()| "<svg/>".to_string()).unwrap();
            assert_eq!(loads.get((), UNTIL_ANSWERED), Ok("<svg/>".to_string()));
            assert_eq!(loads.get((), UNTIL_ANSWERED), Ok("<svg/>".to_string()));
        }

        #[test]
        fn a_wait_with_no_limit_ends_when_its_answer_comes() {
            let (reply, answer) = mpsc::channel();
            let late = std::thread::spawn(move || reply.send(7));
            assert_eq!(wait_for_answer(&answer, UNTIL_ANSWERED), Ok(7));
            assert_eq!(late.join().ok(), Some(Ok(())));
            // A worker that stops without answering ends the wait too.
            let (reply, answer) = mpsc::channel::<u8>();
            drop(reply);
            assert_eq!(wait_for_answer(&answer, UNTIL_ANSWERED), Err(GONE.to_string()));
            // Limits from a read's send: what is left, none once it is over, no limit past the clock.
            let now = Instant::now();
            assert_eq!(left(now, Duration::from_secs(10), now + Duration::from_secs(3)), Duration::from_secs(7));
            assert_eq!(left(now, Duration::from_secs(10), now + Duration::from_secs(20)), Duration::ZERO);
            assert_eq!(left(now, Duration::MAX, now), Duration::MAX);
        }

        #[test]
        fn an_owner_that_never_answers_holds_the_worker_not_the_caller() {
            let (release, gate) = mpsc::channel::<()>();
            let mut calls = 0;
            let mut loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |()| {
                calls += 1;
                if calls == 1 {
                    // The first owner sends nothing until released.
                    let _ = gate.recv();
                    return "stale".to_string();
                }
                "fresh".to_string()
            })
            .unwrap();
            assert!(loads.get((), Duration::ZERO).is_err(), "the first read times out");
            // While it is unanswered, a read doesn't queue behind it or wait at all.
            assert!(loads.get((), UNTIL_ANSWERED).is_err());
            release.send(()).unwrap();
            // Once the late answer is in, it is dropped and a new read is made.
            let text = loop {
                match loads.get((), UNTIL_ANSWERED) {
                    Ok(text) => break text,
                    Err(why) => {
                        // The late answer isn't in yet.
                        assert_ne!(why, GONE);
                        std::thread::yield_now();
                    }
                }
            };
            assert_eq!(text, "fresh");
        }

        #[test]
        fn a_read_after_the_worker_stops_says_so() {
            let mut loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, |()| String::new()).unwrap();
            // The worker ends when its requests stop: cut them off by hand.
            drop(std::mem::replace(&mut loads.line, Line::dead()));
            assert_eq!(loads.get((), UNTIL_ANSWERED), Err(GONE.to_string()));
        }

        #[test]
        fn another_threads_reads_stop_with_the_reads() {
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, |()| 1).unwrap();
            let asker = loads.asker();
            assert_eq!(asker.ask(()).and_then(|a| wait_for_answer(&a, UNTIL_ANSWERED)), Ok(1));
            drop(loads);
            assert_eq!(asker.ask(()).err(), Some(GONE.to_string()));
            // Closed while an asker still holds the line: nothing more is sent.
            let line = Line::<(), ()>::dead();
            assert_eq!(line.close(), None);
            assert_eq!(line.ask(()).err(), Some(GONE.to_string()));
        }

        #[test]
        fn an_answer_waited_for_on_another_thread_holds_back_the_next_read() {
            let (release, gate) = mpsc::channel::<()>();
            let mut loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |n: u32| {
                if n == 1 {
                    let _ = gate.recv();
                }
                n
            })
            .unwrap();
            let answer = loads.ask(1).unwrap();
            // The caller doesn't wait: the answer is waited for wherever the channel goes.
            let waiter = std::thread::spawn(move || wait_for_answer(&answer, UNTIL_ANSWERED));
            // Until it comes, a read fails at once instead of queuing behind it.
            assert!(loads.get(2, UNTIL_ANSWERED).is_err());
            release.send(()).unwrap();
            assert_eq!(waiter.join().ok(), Some(Ok(1)));
            assert_eq!(loads.get(3, UNTIL_ANSWERED), Ok(3));
        }

        #[test]
        fn dropping_the_reads_waits_until_the_worker_lets_go_of_its_clipboard() {
            let clipboard = Arc::new(());
            let held = clipboard.clone();
            // With no limit on the idle wait, the drop ends only once the worker has let go.
            let mut loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |()| Arc::strong_count(&held)).unwrap();
            assert_eq!(loads.get((), UNTIL_ANSWERED), Ok(2));
            drop(loads);
            assert_eq!(Arc::strong_count(&clipboard), 1, "the worker's handle is gone before the app's");
        }

        #[test]
        fn dropping_the_reads_waits_for_an_unanswered_read_up_to_its_limit() {
            let now = Instant::now();
            let limit = Duration::from_secs(25);
            // No read unanswered: the idle worker ends at once, LOAD_WAIT is only the bound.
            assert_eq!(stop_wait(None, now, limit, LOAD_WAIT), LOAD_WAIT);
            // A read sent 2 s ago that timed out: wait for it until 25 s after it was sent.
            assert_eq!(stop_wait(Some(now - Duration::from_secs(2)), now, limit, LOAD_WAIT), Duration::from_secs(23));
            // Its limit already over, or no limit (data-control, the core protocol): no wait.
            assert_eq!(stop_wait(Some(now - Duration::from_secs(30)), now, limit, LOAD_WAIT), Duration::ZERO);
            assert_eq!(stop_wait(Some(now), now, Duration::ZERO, LOAD_WAIT), Duration::ZERO);
        }
    }
}

/// arboard, or on a Wayland compositor without its data-control protocol the core protocol's text
/// clipboard: one format at a time. Built everywhere so it is checked everywhere.
#[cfg_attr(windows, allow(dead_code))]
mod portable {
    use std::borrow::Cow;
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    use std::ops::ControlFlow;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    use std::sync::{Mutex, mpsc};
    use std::time::{Duration, Instant};

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    use super::loads::{UnansweredSlot, Waits, lock};
    use super::{
        BITMAP, ClipboardBackend, ClipboardError, ClipboardImage, ClipboardRead, Flavor, Flavour, LaterFlavor, PNG, TEXT, TryLaterFlavor,
        copied_file, decode_png, engine_mimes, png_flavour, read_flavor, read_image_flavor, read_later_flavor, takes_files, try_read_later_flavor,
    };
    #[cfg(any(test, target_os = "linux"))]
    use super::{PDF, SVG};
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    use craft::platform::clipboard::{FlavorWithText, TryLaterReadWithText};

    /// What our last write put on the clipboard, for a read answered late ([`Unanswered::paste`]): a
    /// paste does not take what this app copied. Whether the clipboard still holds a copy is
    /// [`Clipboard::owns`](ClipboardBackend::owns). A bitmap is known by its size alone, so another
    /// app's bitmap of the same size counts as the Copy made here.
    #[derive(Clone)]
    enum Ours {
        Text(String),
        Image(usize, usize),
    }

    /// A read of arboard's clipboard.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Request {
        Text,
        Image,
        Files,
    }

    /// What a [`Request`] read.
    enum Answer {
        Text(Result<String, String>),
        Image(Result<arboard::ImageData<'static>, String>),
        Files(Result<Vec<PathBuf>, String>),
    }

    /// What a read says when it gets the answer to another request.
    const MIXED: &str = "the clipboard answered another read";

    impl Answer {
        /// The answer to `request` when it couldn't be read.
        #[cfg(any(test, target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        fn failed(request: Request, why: String) -> Self {
            match request {
                Request::Text => Self::Text(Err(why)),
                Request::Image => Self::Image(Err(why)),
                Request::Files => Self::Files(Err(why)),
            }
        }

        /// The request this answers.
        #[cfg_attr(
            not(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd")),
            allow(dead_code)
        )]
        fn request(&self) -> Request {
            match self {
                Self::Text(_) => Request::Text,
                Self::Image(_) => Request::Image,
                Self::Files(_) => Request::Files,
            }
        }

        fn text(self) -> Result<String, String> {
            match self {
                Self::Text(text) => text,
                _ => Err(MIXED.into()),
            }
        }

        fn image(self) -> Result<arboard::ImageData<'static>, String> {
            match self {
                Self::Image(image) => image,
                _ => Err(MIXED.into()),
            }
        }

        fn files(self) -> Result<Vec<PathBuf>, String> {
            match self {
                Self::Files(files) => files,
                _ => Err(MIXED.into()),
            }
        }
    }

    /// Read `request` through `cb` and check whether an unavailable file list was offered.
    fn answer(cb: &mut arboard::Clipboard, request: Request) -> Answer {
        match request {
            Request::Text => Answer::Text(cb.get_text().map_err(|e| e.to_string())),
            Request::Image => Answer::Image(cb.get_image().map_err(|e| e.to_string())),
            Request::Files => Answer::Files(file_list_result(cb.get().file_list(), offers)),
        }
    }

    /// Return an empty list for `ContentNotAvailable` if the clipboard offers no `text/uri-list`.
    /// X11 can also return this error when an offered `text/uri-list` times out.
    fn file_list_result(result: Result<Vec<PathBuf>, arboard::Error>, offers: impl FnOnce(&'static str) -> bool) -> Result<Vec<PathBuf>, String> {
        match result {
            Err(arboard::Error::ContentNotAvailable) if !offers(super::FILE_LIST) => Ok(vec![]),
            result => result.map_err(|why| why.to_string()),
        }
    }

    /// Whether a paste of one of `mimes` can take what `cb` holds: text that is not empty when one
    /// of `mimes` is text (`text` reads it), else files copied in a file manager when one of `mimes`
    /// is not text (`files` reads the list). The list is read only when the text doesn't do, and no
    /// copied file is opened: Paste checks the files themselves.
    fn arboard_has<B>(
        mimes: &[&'static str],
        cb: &mut B,
        text: impl FnOnce(&mut B) -> Result<String, String>,
        files: impl FnOnce(&mut B) -> Vec<PathBuf>,
    ) -> bool {
        (mimes.contains(&TEXT) && text(cb).is_ok_and(|t| !t.is_empty())) || (takes_files(mimes) && !files(cb).is_empty())
    }

    /// `request` read on `reads`' worker, waiting `wait` at most.
    #[cfg(test)]
    fn read_within(reads: &mut super::loads::Loads<Request, Answer>, request: Request, wait: Duration) -> Answer {
        reads.get(request, wait).unwrap_or_else(|why| Answer::failed(request, why))
    }

    /// How long a read of `request` waits for the app that copied: `waits.image` for a bitmap,
    /// `waits.load` otherwise.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn wait_for(waits: Waits, request: Request) -> Duration {
        match request {
            Request::Image => waits.image,
            Request::Text | Request::Files => waits.load,
        }
    }

    /// How long a paste's read of `request` after a late answer waits at `now`: as long as any read
    /// of `request`, or until `waits.image` after the unanswered read was `sent` when that is later.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn follow_up_wait(waits: Waits, request: Request, sent: Instant, now: Instant) -> Duration {
        wait_for(waits, request).max(super::loads::left(sent, waits.image, now))
    }

    /// The longest an X11 read of arboard's lasts while the owner sends nothing: a text read tries
    /// six formats and waits up to 4 s for each, and a second more covers the rest of the read.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    const X11_READ_LIMIT: Duration = Duration::from_secs(25);

    /// Whether arboard's handles use the compositor's data-control protocol rather than X11. arboard
    /// 3.7 makes the same check when it opens: data-control where `WAYLAND_DISPLAY` is set and
    /// wl-clipboard-rs finds the protocol, X11 otherwise.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn on_data_control() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some() && wl_clipboard_rs::utils::is_primary_selection_supported().is_ok()
    }

    /// How long after an unanswered read was sent dropping the reads waits for it to end: on X11
    /// the last handle dropped hands what the app copied to a clipboard manager, and on
    /// data-control, where a read may never end, nothing is handed over.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn finish(data_control: bool) -> Duration {
        if data_control { Duration::ZERO } else { X11_READ_LIMIT }
    }

    /// arboard's clipboard, with `C` for writes (arboard's handle; a stand-in in tests). On Linux
    /// and the BSDs its reads run on a worker with a handle of its own and wait
    /// [`LOAD_WAIT`](super::loads::LOAD_WAIT) at most, a paste's bitmap 10 s off the UI thread: arboard's Wayland
    /// data-control read waits for the app that copied to send its data with no limit, and its X11
    /// read waits up to 4 s for each format it tries.
    struct Arboard<C = arboard::Clipboard> {
        /// Dropped before `cb`, and waits for its worker's handle to go, on X11 up to
        /// [`X11_READ_LIMIT`] after an unanswered read was sent: there the last handle dropped
        /// hands what the app copied to the clipboard manager.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        reads: super::loads::Loads<Request, Answer>,
        /// The last read that got no answer in its wait, until a paste takes it or the next read
        /// is sent. A vector paste can keep it again.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        unanswered: Arc<Mutex<UnansweredSlot<Unanswered>>>,
        /// Writes, and elsewhere reads.
        cb: C,
    }

    /// A read on arboard's worker that got no answer in its wait.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    struct Unanswered {
        request: Request,
        answer: std::sync::mpsc::Receiver<Answer>,
        sent: Instant,
        /// Time earlier pastes spent reading offered SVG or PDF while this read was kept, which
        /// does not count toward its wait.
        excluded: Duration,
        /// The read generation at send time.
        generation: u64,
        /// The worker, for the paste's other reads.
        reads: super::loads::Asker<Request, Answer>,
        /// How long the worker's reads wait.
        waits: Waits,
        /// Whether the clipboard offers a type ([`offers`]).
        offers: fn(&'static str) -> bool,
        /// Where a pending read is kept for the next deferred paste after a vector read or a
        /// picture text check ([`Arboard::unanswered`]).
        kept_in: std::sync::Weak<Mutex<UnansweredSlot<Unanswered>>>,
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    impl Unanswered {
        /// This read's answer, waiting `wait` at most. A read with no answer in that time is kept
        /// in `unanswered` for the next paste if it is still current.
        fn wait(self, wait: Duration, unanswered: &Mutex<UnansweredSlot<Self>>) -> Result<Answer, String> {
            super::loads::wait_for_answer(&self.answer, wait).inspect_err(|why| {
                if why != super::loads::GONE {
                    let (sent, generation) = (self.sent, self.generation);
                    lock(unanswered).keep(self, sent, generation, |read| read.sent);
                }
            })
        }

        /// Whether a paste of one of `mimes` can take this read's answer: files paste as any of
        /// them.
        fn fits(&self, mimes: &[&'static str]) -> bool {
            match self.request {
                Request::Text => mimes.contains(&TEXT),
                Request::Image => mimes.contains(&BITMAP),
                Request::Files => true,
            }
        }

        /// What a paste of one of `mimes` takes, once this read's answer comes, waiting for it until
        /// `waits.image` ([`IMAGE_WAIT`](super::loads::IMAGE_WAIT)) after it was sent, as long as a
        /// paste's bitmap read waits. Once the answer comes, the paste reads the current clipboard.
        /// An error when that answer doesn't come: the app that copied never sent its data. `None`,
        /// so the paste takes the internal clipboard, when the
        /// clipboard, read as `ours` was written (its text or its bitmap), holds what `ours` put
        /// there; when that takes a read of its own, the paste reads any requested files first.
        /// It also reads any requested text before a bitmap check. Recovery from a late bitmap
        /// read caches a fresh bitmap first in case a later request stalls the reader. When text
        /// names a picture, the paste reads the bitmap after that text and verifies the text before
        /// either pasting the bitmap or using it to fall back to the internal clipboard; a text read
        /// for that check with no answer in its wait is kept for the next deferred paste.
        /// Otherwise
        /// the clipboard is read as
        /// [`Clipboard::read_now_or_later`] and the paste read it: copied files, else
        /// text, else the bitmap, and the bitmap when it is asked for and the text is blank or only
        /// names a picture (`adopt_system_clipboard_or_defer` in `vectorcraft-ui-egui`). Those reads
        /// wait as [`follow_up_wait`] says.
        #[cfg(any(test, not(target_os = "linux")))]
        fn paste(self, ours: Option<&Ours>, mimes: &[&'static str]) -> Result<Option<Flavour>, String> {
            self.paste_with(ours, mimes, || None)
        }

        /// With no local Copy, the paste reads offered formats as a fresh paste would when SVG or
        /// PDF is offered, and waits for the earlier answer if the first read finds nothing or
        /// fails to transfer data.
        /// If the first read finds no work, the paste retries the offered formats after the
        /// earlier answer arrives.
        /// On success or a verification error it returns the result and keeps the earlier read if
        /// its answer is still pending. The wait ends [`IMAGE_WAIT`](super::loads::IMAGE_WAIT) after
        /// the earlier read was sent. With a local Copy, it waits for the earlier answer and checks
        /// the Copy before trying the offered formats. Time spent reading the offered formats, in
        /// this paste and in earlier pastes that kept the read, does not count toward the earlier
        /// answer or follow-up read deadlines.
        fn paste_with(
            self,
            ours: Option<&Ours>,
            mimes: &[&'static str],
            read: impl Fn() -> Option<ClipboardRead>,
        ) -> Result<Option<Flavour>, String> {
            self.paste_timed(ours, mimes, read, Instant::now)
        }

        /// When the waits for this read's answer and a paste's follow-up reads start: the send time,
        /// moved later by `spent` (this paste's SVG and PDF reads) and by the time earlier pastes
        /// that kept the read spent on theirs.
        fn counted_from(&self, spent: Duration) -> Instant {
            self.sent.checked_add(self.excluded.saturating_add(spent)).unwrap_or(self.sent)
        }

        /// How long a paste that spent `spent` reading SVG or PDF waits at `now` for this read's
        /// answer: until `waits.image` after [`Self::counted_from`].
        fn answer_wait(&self, spent: Duration, now: Instant) -> Duration {
            super::loads::left(self.counted_from(spent), self.waits.image, now)
        }

        /// [`Self::paste_with`], with `now` reading the clock.
        fn paste_timed(
            mut self,
            ours: Option<&Ours>,
            mimes: &[&'static str],
            read: impl Fn() -> Option<ClipboardRead>,
            now: impl Fn() -> Instant,
        ) -> Result<Option<Flavour>, String> {
            let spent = std::cell::Cell::new(Duration::ZERO);
            let vector_error = if ours.is_none() {
                let start = now();
                let outcome = vector_outcome(read());
                spent.set(now().saturating_duration_since(start));
                match outcome {
                    ControlFlow::Break(result) => {
                        if matches!(self.answer.try_recv(), Err(mpsc::TryRecvError::Empty))
                            && let Some(slot) = self.kept_in.upgrade()
                        {
                            self.excluded = self.excluded.saturating_add(spent.get());
                            let (sent, generation) = (self.sent, self.generation);
                            lock(&slot).keep(self, sent, generation, |read| read.sent);
                        }
                        return result;
                    }
                    ControlFlow::Continue(why) => why,
                }
            } else {
                None
            };
            let sent = || self.counted_from(spent.get());
            super::loads::wait_for_answer(&self.answer, self.answer_wait(spent.get(), now()))?;
            let vector = || {
                if let Some(why) = vector_error {
                    return Some(ClipboardRead::Later(Box::new(move || Err(why))));
                }
                let start = now();
                let made = read().map(|read| {
                    let result = read.flavour();
                    ClipboardRead::Later(Box::new(move || result))
                });
                spent.set(spent.get().saturating_add(now().saturating_duration_since(start)));
                made
            };
            self.paste_answered(ours, mimes, vector, |request| follow_up_wait(self.waits, request, sent(), now()))
        }

        /// After the earlier answer arrives, the paste checks for a local Copy before trying the
        /// vector read. With no local Copy, it checks the vector result before sending fresh
        /// arboard requests. It returns a successful vector result or a verification error. After
        /// a vector transfer error, it uses arboard and reports the vector error if arboard finds
        /// nothing to paste or report.
        fn paste_answered(
            &self,
            ours: Option<&Ours>,
            mimes: &[&'static str],
            vector: impl FnOnce() -> Option<ClipboardRead>,
            wait: impl Fn(Request) -> Duration,
        ) -> Result<Option<Flavour>, String> {
            let fresh = |request: Request| {
                self.reads
                    .ask(request)
                    .and_then(|a| super::loads::wait_for_answer(&a, wait(request)))
                    .unwrap_or_else(|why| Answer::failed(request, why))
            };
            let take_files = takes_files(mimes);
            let mut vector = Some(vector);
            let mut vector_error = None;
            if ours.is_none() {
                match vector_outcome(vector.take().and_then(|read| read())) {
                    ControlFlow::Break(result) => return result,
                    ControlFlow::Continue(why) => vector_error = why,
                }
            }
            // The late answer may come from an app that lost the clipboard while it was awaited.
            // A file or text request can leave the only reader busy. Keep a fresh bitmap for
            // fallback, but only a transfer after the text can replace a picture address.
            let mut early_bitmap = (self.request == Request::Image && mimes.contains(&BITMAP)).then(|| fresh(Request::Image));
            let mut answer = (self.request == Request::Text || (self.request == Request::Files && take_files)).then(|| fresh(self.request));
            // The Copy made here is read as it was written, whatever the late read was: a Copy's
            // text read that answers late leaves a bitmap Copy with no text to compare.
            let written = match ours {
                Some(Ours::Text(_)) => Some(Request::Text),
                Some(Ours::Image(..)) => Some(Request::Image),
                None => None,
            };
            let mut check = None;
            let mut text_first = None;
            let mut picture_text = None;
            let mut files_read = false;
            let mut failed = None;
            let mut paste_files = |files: Answer| match files.files() {
                Ok(paths) => copied_file(paths, mimes),
                Err(why) => {
                    failed.get_or_insert(why);
                    None
                }
            };
            if let Some(written) = written.filter(|w| answer.as_ref().is_none_or(|a| a.request() != *w)) {
                if take_files {
                    // Copied files are read first: a Copy made here writes none, and a read of the
                    // Copy's format that gets no answer leaves the worker busy for the files' read.
                    let files = answer.take_if(|a| a.request() == Request::Files).unwrap_or_else(|| fresh(Request::Files));
                    if let Some(f) = paste_files(files) {
                        return Ok(Some(f));
                    }
                    files_read = true;
                }
                // The text is read before a bitmap check for the same reason: a bitmap read that
                // gets no answer leaves the worker busy for the text's read.
                if written == Request::Image && mimes.contains(&TEXT) && !answer.as_ref().is_some_and(|a| a.request() == Request::Text) {
                    text_first = Some(fresh(Request::Text));
                }
                picture_text = match text_first.as_ref().or(answer.as_ref()) {
                    Some(Answer::Text(Ok(t))) if picture_stand_in(t) => Some(t.as_str()),
                    _ => None,
                };
                check = Some(early_bitmap.take_if(|_| written == Request::Image && picture_text.is_none()).unwrap_or_else(|| fresh(written)));
            }
            let held = match (check.as_ref().or(answer.as_ref()), ours) {
                (Some(Answer::Text(Ok(now))), Some(Ours::Text(t))) => now == t,
                (Some(Answer::Image(Ok(now))), Some(Ours::Image(w, h))) => (now.width, now.height) == (*w, *h),
                _ => false,
            };
            if held {
                if let Some(text) = picture_text {
                    verify_late_picture_text(text, self.text_to_verify(wait(Request::Text)), self.offers)?;
                }
                return Ok(None);
            }
            if let Some(read) = vector.take() {
                match vector_outcome(read()) {
                    ControlFlow::Break(result) => return result,
                    ControlFlow::Continue(why) => vector_error = why,
                }
            }
            let mut read = |request: Request| match answer
                .take_if(|a| a.request() == request)
                .or_else(|| check.take_if(|a| a.request() == request))
                .or_else(|| text_first.take_if(|a| a.request() == request))
            {
                Some(answer) => answer,
                None => fresh(request),
            };
            if take_files
                && !files_read
                && let Some(f) = paste_files(read(Request::Files))
            {
                return Ok(Some(f));
            }
            let offers = self.offers;
            let text = if mimes.contains(&TEXT) {
                held_or_failed(read(Request::Text).text(), TEXT, offers, &mut failed).filter(|t| !t.is_empty())
            } else {
                None
            };
            let mut bitmap = |replaces_text: bool| {
                let answer = early_bitmap.take_if(|_| !replaces_text).unwrap_or_else(|| read(Request::Image));
                let flavour = image_flavour(held_or_failed(answer.image(), BITMAP, offers, &mut failed)?);
                if flavour.is_none() {
                    failed.get_or_insert_with(|| NOT_PNG.to_string());
                }
                flavour
            };
            let pasted = match text {
                Some(t) if mimes.contains(&BITMAP) && picture_stand_in(&t) => {
                    if let Some(picture) = bitmap(true) {
                        verify_late_picture_text(&t, self.text_to_verify(wait(Request::Text)), offers)?;
                        Some(picture)
                    } else {
                        Some(Flavour { mime: TEXT, data: t.into_bytes() })
                    }
                }
                Some(t) => Some(Flavour { mime: TEXT, data: t.into_bytes() }),
                None if mimes.contains(&BITMAP) => bitmap(false),
                None => None,
            };
            match (pasted, failed.or(vector_error)) {
                (Some(f), _) => Ok(Some(f)),
                (None, Some(why)) => Err(why),
                (None, None) => Ok(None),
            }
        }

        /// The current text, read on the worker to check a recovered picture and waiting `wait` at
        /// most. A read with no answer in that time is kept for the next deferred paste, as
        /// [`Arboard::observe_text`] keeps its read.
        fn text_to_verify(&self, wait: Duration) -> Result<String, String> {
            let request = Request::Text;
            let slot = self.kept_in.upgrade().ok_or_else(|| super::loads::GONE.to_string())?;
            // Kept only while no Copy has invalidated the read this paste waited for.
            let (answer, sent, _) = lock(&slot).ask(|| self.reads.ask(request))?;
            let read = Unanswered {
                request,
                answer,
                sent,
                excluded: Duration::ZERO,
                generation: self.generation,
                reads: self.reads.clone(),
                waits: self.waits,
                offers: self.offers,
                kept_in: self.kept_in.clone(),
            };
            read.wait(wait, &slot)?.text()
        }
    }

    /// What a late paste does with its vector read `read` ([`Unanswered::paste_with`]): it
    /// returns what the read gave, a changed offer or a text check that failed (`Break`). With no
    /// work or a transfer error the paste goes on to arboard (`Continue`), keeping that error to
    /// report when arboard finds nothing.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn vector_outcome(read: Option<ClipboardRead>) -> ControlFlow<Result<Option<Flavour>, String>, Option<String>> {
        match read.map(ClipboardRead::flavour) {
            Some(Err(why)) if why != super::ClipboardReadError::OfferChanged.to_string() && why != super::TEXT_VERIFICATION_FAILED => {
                ControlFlow::Continue(Some(why))
            }
            Some(result) => ControlFlow::Break(result),
            None => ControlFlow::Continue(None),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn picture_stand_in(text: &str) -> bool {
        !text.is_empty() && (text.trim().is_empty() || vectorcraft_engine::cmd::clipboard::names_a_picture(text))
    }

    /// Check the text after an image transfer made while recovering from an unanswered read.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn verify_late_picture_text(text: &str, now: Result<String, String>, offers: fn(&'static str) -> bool) -> Result<(), String> {
        match now {
            Ok(now) if now == text => Ok(()),
            Err(why) if !not_held(&why, TEXT, offers) => Err(why),
            _ => Err(super::ClipboardReadError::OfferChanged.to_string()),
        }
    }

    /// Text observed once a deferred bitmap transfer has completed.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    pub(super) type TextObservation = Box<dyn FnOnce() -> Result<Vec<u8>, super::ClipboardReadError> + Send>;

    /// A read that got no answer in its wait, for a paste to wait for off the UI thread.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    enum Late {
        Arboard(Unanswered),
        /// The core protocol's text read.
        #[cfg(target_os = "linux")]
        Wayland(super::wayland::Unanswered),
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    impl Late {
        /// On Linux with no local Copy, [`read_together`] reads offered formats as a fresh paste would
        /// when SVG or PDF is offered, and the paste waits for the earlier answer before reading
        /// through arboard only if that read finds nothing or fails to transfer data.
        /// With a local Copy, the paste waits for the answer and checks that Copy first.
        /// A verification error stops the paste ([`Unanswered::paste_with`]).
        /// The wait for the pending answer ends [`IMAGE_WAIT`](super::loads::IMAGE_WAIT) after
        /// the read was sent, excluding time spent reading the offered formats.
        /// A core Wayland paste reads the current clipboard when the answer arrives, unless the
        /// clipboard holds a local Copy ([`super::wayland::Unanswered::paste`]).
        fn paste(self, ours: Option<&Ours>, mimes: &[&'static str]) -> Result<Option<Flavour>, String> {
            match self {
                #[cfg(target_os = "linux")]
                Self::Arboard(unanswered) => unanswered.paste_with(ours, mimes, || read_together(mimes)),
                #[cfg(not(target_os = "linux"))]
                Self::Arboard(unanswered) => unanswered.paste(ours, mimes),
                #[cfg(target_os = "linux")]
                Self::Wayland(unanswered) => unanswered.paste(mimes),
            }
        }
    }

    /// arboard's bitmap as a PNG flavour.
    fn image_flavour(img: arboard::ImageData<'static>) -> Option<Flavour> {
        let (width, height) = (u32::try_from(img.width).ok()?, u32::try_from(img.height).ok()?);
        png_flavour(&image::RgbaImage::from_raw(width, height, img.bytes.into_owned())?)
    }

    /// Why a bitmap the clipboard gives is not pasted when [`image_flavour`] can't make it a PNG.
    const NOT_PNG: &str = "the copied bitmap can't be made a PNG";

    /// Whether an arboard read of `mime` (text, or the bitmap) failed with `why` because the
    /// clipboard holds nothing of that kind, rather than because what it holds couldn't be read.
    /// arboard's X11 read says the clipboard holds none of it when the app that copied doesn't
    /// answer as well: `offers` tells those apart, giving whether the clipboard offers `mime`.
    fn not_held(why: &str, mime: &'static str, offers: fn(&'static str) -> bool) -> bool {
        why == arboard::Error::ContentNotAvailable.to_string() && !offers(mime)
    }

    /// Check whether the Linux or BSD clipboard offers `mime` as text, PNG, or `text/uri-list`.
    /// Use the same type query as [`Offered::read`] and account for unanswered X11 queries
    /// ([`listed_or_unanswered`]). On the BSDs only the X11 clipboard is asked; a data-control
    /// clipboard there offers nothing. Return false on other systems.
    fn offers(mime: &'static str) -> bool {
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        {
            if on_data_control() {
                #[cfg(target_os = "linux")]
                return super::data_control::offered().is_some_and(|types| arboard_offers_type(mime, &types));
                #[cfg(not(target_os = "linux"))]
                return false;
            }
            let Some(x11) = super::x11::Reader::connect() else { return false };
            listed_or_unanswered(mime, x11.targets_answered(super::loads::LOAD_WAIT), || x11.owned())
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd")))]
        {
            let _ = mime;
            false
        }
    }

    /// Check for arboard's file-list type or the matching text or bitmap type. On the BSDs, where
    /// the Wayland reader is not built, a bitmap is `image/png` in any letter case, as
    /// `wayland::wire_type` matches it on Linux.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn arboard_offers_type(mime: &str, types: &[String]) -> bool {
        match mime {
            super::FILE_LIST => types.iter().any(|ty| ty == super::FILE_LIST),
            #[cfg(target_os = "linux")]
            _ => super::wayland::wire_type(mime, types).is_some(),
            #[cfg(not(target_os = "linux"))]
            BITMAP | PNG => types.iter().any(|ty| ty.eq_ignore_ascii_case(PNG)),
            #[cfg(not(target_os = "linux"))]
            _ => false,
        }
    }

    /// Whether an X11 clipboard offers `mime`, `types` being what its owner says it offers
    /// ([`Reader::targets_answered`](super::x11::Reader::targets_answered)): not when nobody owns
    /// it, the owner refuses to say or its list is too long. An owner that doesn't answer may
    /// offer it, so then this is `owned`, whether the clipboard has an owner at all.
    /// Text targets match the ones arboard requests on X11.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn listed_or_unanswered(mime: &'static str, types: Result<Option<Vec<String>>, super::x11::Unanswered>, owned: impl FnOnce() -> bool) -> bool {
        match types {
            Ok(types) if mime == TEXT => types.is_some_and(|types| {
                let targets = ["UTF8_STRING", "text/plain;charset=utf-8", "text/plain;charset=UTF-8", "STRING", "TEXT", "text/plain"];
                targets.into_iter().any(|wanted| types.iter().any(|ty| ty == wanted))
            }),
            Ok(types) => types.is_some_and(|types| arboard_offers_type(mime, &types)),
            Err(super::x11::Unanswered) => owned(),
        }
    }

    /// What an arboard read of `mime` gave; `None` when it failed, with why kept in `failed`
    /// when nothing was kept there before and the clipboard holds something of that kind
    /// ([`not_held`]).
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    fn held_or_failed<T>(read: Result<T, String>, mime: &'static str, offers: fn(&'static str) -> bool, failed: &mut Option<String>) -> Option<T> {
        read.map_err(|why| {
            if !not_held(&why, mime, offers) {
                failed.get_or_insert(why);
            }
        })
        .ok()
    }

    /// The work that makes a paste's flavour of arboard's bitmap read `read`: nothing when the
    /// clipboard holds no bitmap ([`not_held`], `offers` as it says), an error when the read
    /// fails otherwise (it gets no answer) or the bitmap can't be made a PNG.
    fn bitmap_work(read: ImageWork, offers: fn(&'static str) -> bool) -> super::MakeFlavour {
        Box::new(move || match read() {
            Ok(img) => image_flavour(img).map(Some).ok_or_else(|| NOT_PNG.to_string()),
            Err(why) if not_held(&why, BITMAP, offers) => Ok(None),
            Err(why) => Err(why),
        })
    }

    /// Return work that makes the bitmap flavour, or `Ok(None)` if the clipboard holds no bitmap.
    /// Return other errors to the caller, including when a busy worker cannot take the request.
    fn bitmap_read(later: Result<ImageWork, String>, offers: fn(&'static str) -> bool) -> Result<Option<ClipboardRead>, String> {
        match later {
            Ok(read) => Ok(Some(ClipboardRead::Later(bitmap_work(read, offers)))),
            Err(why) if not_held(&why, BITMAP, offers) => Ok(None),
            Err(why) => Err(why),
        }
    }

    /// Try copied files when `mimes` accepts them, then try the requested formats. Keep the first
    /// read error when no format can be read.
    fn read_arboard_paste<B>(
        cb: &mut B,
        mimes: &[&'static str],
        file_list: impl FnOnce(&mut B) -> Result<Vec<PathBuf>, String>,
        text: impl Fn(&mut B) -> Result<String, String>,
        image_later: impl Fn(&mut B) -> Result<ImageWork, String>,
    ) -> Result<Option<ClipboardRead>, String> {
        let mut failed = None;
        if takes_files(mimes) {
            match file_list(cb) {
                Ok(paths) => {
                    if let Some(f) = copied_file(paths, mimes) {
                        return Ok(Some(ClipboardRead::Now(f)));
                    }
                }
                Err(why) => failed = Some(why),
            }
        }
        let read = mimes.iter().find_map(|&mime| {
            #[cfg(target_os = "macos")]
            if let Some(f) = super::mac::read(mime) {
                return Some(ClipboardRead::Now(f));
            }
            let read = match mime {
                TEXT => match text(cb) {
                    Ok(t) => Ok((!t.is_empty()).then(|| ClipboardRead::Now(Flavour { mime: TEXT, data: t.into_bytes() }))),
                    Err(why) if not_held(&why, TEXT, offers) => Ok(None),
                    Err(why) => Err(why),
                },
                BITMAP => bitmap_read(image_later(cb), offers),
                _ => Ok(None),
            };
            match read {
                Ok(read) => read,
                Err(why) => {
                    failed.get_or_insert(why);
                    None
                }
            }
        });
        match (read, failed) {
            (Some(ClipboardRead::Later(work)), Some(why)) => Ok(Some(ClipboardRead::Later(Box::new(move || match work() {
                Ok(Some(f)) => Ok(Some(f)),
                _ => Err(why),
            })))),
            (None, Some(why)) => Err(why),
            (read, _) => Ok(read),
        }
    }

    /// When no format was read, give the unanswered request a chance before reporting the error.
    fn deferred_read(read: Result<Option<ClipboardRead>, String>, unanswered: impl FnOnce() -> Option<ClipboardRead>) -> Option<ClipboardRead> {
        match read {
            Ok(Some(f)) => Some(f),
            Ok(None) => unanswered(),
            Err(why) => unanswered().or_else(|| Some(ClipboardRead::Later(Box::new(move || Err(why))))),
        }
    }

    impl Arboard {
        fn open() -> Result<Self, String> {
            let cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
            #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
            {
                let mut reader = arboard::Clipboard::new().map_err(|e| e.to_string())?;
                let reads =
                    super::loads::Loads::spawn("clipboard-read", finish(on_data_control()), Waits::APP, move |request| answer(&mut reader, request))
                        .ok_or("the clipboard's reader didn't start")?;
                Ok(Self { reads, unanswered: Arc::default(), cb })
            }
            #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd")))]
            Ok(Self { cb })
        }

        #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd")))]
        fn read(&mut self, request: Request) -> Answer {
            answer(&mut self.cb, request)
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
    impl<C> Arboard<C> {
        /// Reads on the worker; the write handle `C` is not used.
        fn read(&mut self, request: Request) -> Answer {
            self.read_waiting(request, wait_for(self.reads.waits(), request))
        }

        /// A bitmap read on the worker that waits [`LOAD_WAIT`](super::loads::LOAD_WAIT) at most, for
        /// a check on the UI thread.
        fn image_now(&mut self) -> Result<arboard::ImageData<'static>, String> {
            self.read_waiting(Request::Image, self.reads.waits().load).image()
        }

        /// `request` read on the worker, waiting `wait` at most. A read that gets no answer in that
        /// time is kept ([`Self::unanswered`]) for a paste to wait for off the UI thread.
        fn read_waiting(&mut self, request: Request, wait: Duration) -> Answer {
            let (answer, sent, generation) = match self.ask(request) {
                Ok(answer) => answer,
                Err(why) => return Answer::failed(request, why),
            };
            let read = Unanswered {
                request,
                answer,
                sent,
                excluded: Duration::ZERO,
                generation,
                reads: self.reads.asker(),
                waits: self.reads.waits(),
                offers,
                kept_in: Arc::downgrade(&self.unanswered),
            };
            read.wait(wait, &self.unanswered).unwrap_or_else(|why| Answer::failed(request, why))
        }

        /// `request` sent to the worker. A read sent means the one kept unanswered has been
        /// answered, and its answer is dropped.
        fn ask(&mut self, request: Request) -> Result<(mpsc::Receiver<Answer>, Instant, u64), String> {
            lock(&self.unanswered).ask(|| self.reads.ask(request))
        }

        /// A bitmap read sent to the worker now; the work returned waits
        /// [`IMAGE_WAIT`](super::loads::IMAGE_WAIT) at most for it, so the caller can wait off the UI
        /// thread. Err when the read can't be sent.
        fn image_later(&mut self) -> Result<ImageWork, String> {
            let wait = self.reads.waits().image;
            let (answer, _, _) = self.ask(Request::Image)?;
            Ok(Box::new(move || super::loads::wait_for_answer(&answer, wait).and_then(Answer::image)))
        }

        /// Read the current text on the same worker after the pending bitmap transfer. A read
        /// with no answer in its wait is kept for the next paste ([`Self::unanswered`]).
        fn observe_text(&self) -> TextObservation {
            self.observe_text_with_wait(std::convert::identity)
        }

        /// Verifies text with a wait duration selected after sending the read.
        fn observe_text_with_wait(&self, wait: impl FnOnce(Duration) -> Duration + Send + 'static) -> TextObservation {
            let (reads, waits, unanswered) = (self.reads.asker(), self.reads.waits(), self.unanswered.clone());
            Box::new(move || {
                let request = Request::Text;
                let (answer, sent, generation) = lock(&unanswered).ask(|| reads.ask(request))?;
                let kept_in = Arc::downgrade(&unanswered);
                let read = Unanswered { request, answer, sent, excluded: Duration::ZERO, generation, reads, waits, offers, kept_in };
                match read.wait(wait(waits.load), &unanswered)?.text() {
                    Ok(text) => Ok(text.into_bytes()),
                    Err(why) if not_held(&why, TEXT, offers) => Err(super::ClipboardReadError::OfferChanged),
                    Err(why) => Err(why.into()),
                }
            })
        }

        /// The read that got no answer in its wait, while its answer has still not come and a paste
        /// of one of `mimes` can take it: what the clipboard holds is not known until it comes. Once
        /// it has come the answer may be old, and it is dropped: a new read is made.
        fn unanswered(&mut self, mimes: &[&'static str]) -> Option<Unanswered> {
            let unanswered = lock(&self.unanswered).kept.take_if(|u| u.fits(mimes))?;
            (self.reads.waiting() && matches!(unanswered.answer.try_recv(), Err(mpsc::TryRecvError::Empty))).then_some(unanswered)
        }

        /// Invalidates reads from before a successful copy.
        fn forget_unanswered(&mut self) {
            lock(&self.unanswered).forget();
        }
    }

    /// A bitmap read whose answer is waited for when it runs.
    type ImageWork = Box<dyn FnOnce() -> Result<arboard::ImageData<'static>, String> + Send>;

    /// An open clipboard connection.
    enum Backend {
        Arboard(Arboard),
        /// The compositor's core data-device protocol on the window's connection.
        #[cfg(target_os = "linux")]
        Wayland(super::wayland::DataClipboard),
    }

    /// What a bitmap read or write says on the core protocol, which carries pictures as PNG data
    /// only ([`Clipboard::write`], [`Clipboard::read_now_or_later`]).
    #[cfg(target_os = "linux")]
    const PNG_ONLY: &str = "this clipboard carries pictures as PNG data";

    impl Backend {
        /// arboard (Wayland data-control, else X11), else the core protocol on `window`'s
        /// Wayland connection. Err: why each failed.
        fn open(window: Option<&Arc<winit::window::Window>>) -> Result<Self, String> {
            first_open(
                || Arboard::open().map(Self::Arboard),
                || {
                    #[cfg(target_os = "linux")]
                    return window
                        .and_then(|w| super::wayland::DataClipboard::new(w.clone()))
                        .map(Self::Wayland)
                        .ok_or("not a Wayland window with a seat and a data-device manager");
                    #[cfg(not(target_os = "linux"))]
                    {
                        let _ = window;
                        Err("not on Linux")
                    }
                },
            )
        }

        fn name(&self) -> &'static str {
            match self {
                Self::Arboard(_) => "arboard",
                #[cfg(target_os = "linux")]
                Self::Wayland(_) => "the Wayland core protocol",
            }
        }

        fn get_text(&mut self) -> Result<String, String> {
            match self {
                Self::Arboard(cb) => cb.read(Request::Text).text(),
                #[cfg(target_os = "linux")]
                Self::Wayland(cb) => cb.text(),
            }
        }

        fn set_text(&mut self, text: &str) -> Result<(), String> {
            match self {
                Self::Arboard(cb) => cb.cb.set_text(text).map_err(|e| e.to_string()),
                #[cfg(target_os = "linux")]
                Self::Wayland(cb) => cb.copy(&[Flavour { mime: TEXT, data: text.as_bytes().to_vec() }]),
            }
        }

        /// The bitmap, for a check on the UI thread: on Linux and the BSDs it waits
        /// [`LOAD_WAIT`](super::loads::LOAD_WAIT) at most, as text does.
        fn image_now(&mut self) -> Result<arboard::ImageData<'static>, String> {
            match self {
                #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
                Self::Arboard(cb) => cb.image_now(),
                #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd")))]
                Self::Arboard(cb) => cb.read(Request::Image).image(),
                #[cfg(target_os = "linux")]
                Self::Wayland(_) => Err(PNG_ONLY.into()),
            }
        }

        /// The bitmap as work for another thread: on Linux and the BSDs the wait for the app
        /// that copied happens when the work runs, elsewhere the bitmap is read here.
        fn image_later(&mut self) -> Result<ImageWork, String> {
            match self {
                #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
                Self::Arboard(cb) => cb.image_later(),
                #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd")))]
                Self::Arboard(cb) => {
                    let image = cb.read(Request::Image).image()?;
                    Ok(Box::new(move || Ok(image)))
                }
                #[cfg(target_os = "linux")]
                Self::Wayland(_) => Err(PNG_ONLY.into()),
            }
        }

        fn set_image(&mut self, img: arboard::ImageData<'_>) -> Result<(), String> {
            match self {
                Self::Arboard(cb) => cb.cb.set_image(img).map_err(|e| e.to_string()),
                #[cfg(target_os = "linux")]
                Self::Wayland(_) => Err(PNG_ONLY.into()),
            }
        }

        fn clear(&mut self) -> Result<(), String> {
            match self {
                Self::Arboard(cb) => cb.cb.clear().map_err(|e| e.to_string()),
                #[cfg(target_os = "linux")]
                Self::Wayland(cb) => cb.copy(&[]),
            }
        }

        /// The read that got no answer in its wait, when a paste of one of `mimes` can take its
        /// answer ([`Arboard::unanswered`], [`Reads::unanswered`](super::wayland::Reads::unanswered)).
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        fn unanswered(&mut self, mimes: &[&'static str]) -> Option<Late> {
            match self {
                Self::Arboard(cb) => cb.unanswered(mimes).map(Late::Arboard),
                #[cfg(target_os = "linux")]
                Self::Wayland(cb) => cb.unanswered(mimes).map(Late::Wayland),
            }
        }

        /// Invalidates reads from before a successful copy.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        fn forget_unanswered(&mut self) {
            match self {
                Self::Arboard(cb) => cb.forget_unanswered(),
                #[cfg(target_os = "linux")]
                Self::Wayland(cb) => cb.forget_unanswered(),
            }
        }

        /// Files copied in a file manager, read through arboard. The Wayland core protocol reads
        /// its file list with the rest of a paste
        /// ([`DataClipboard::read`](super::wayland::DataClipboard::read)).
        fn file_list(&mut self) -> Result<Vec<PathBuf>, String> {
            match self {
                Self::Arboard(cb) => cb.read(Request::Files).files(),
                #[cfg(target_os = "linux")]
                Self::Wayland(_) => Ok(vec![]),
            }
        }
    }

    /// The first of `arboard` and `wayland` that opens, tried in that order. Err: why each failed.
    fn first_open<B>(arboard: impl FnOnce() -> Result<B, String>, wayland: impl FnOnce() -> Result<B, &'static str>) -> Result<B, String> {
        let arboard = match arboard() {
            Ok(cb) => return Ok(cb),
            Err(e) => e,
        };
        wayland().map_err(|wayland| format!("arboard: {arboard}; Wayland core protocol: {wayland}"))
    }

    /// Who asks for the clipboard: the background paste check waits out the whole wait after a
    /// failure, a Copy or Paste of the user's [`USER_RETRY`] at most.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(super) enum Asker {
        Probe,
        User,
    }

    /// The wait after the first failure to open the clipboard; it doubles with each failed retry.
    const FIRST_WAIT: Duration = Duration::from_secs(1);
    /// The longest wait between retries.
    const MAX_WAIT: Duration = Duration::from_secs(60);
    /// A Copy or Paste of the user's retries at most this often.
    const USER_RETRY: Duration = Duration::from_secs(1);

    /// Whether "unavailable" has been logged and not yet answered by "available again": the
    /// clipboard and its background check hold a handle each, and their failures are one outage.
    static UNAVAILABLE_LOGGED: AtomicBool = AtomicBool::new(false);

    /// A failure to open, and when to try again.
    struct Failed {
        at: Instant,
        wait: Duration,
    }

    /// A handle opened on first use and kept, or after a failure opened again only once its wait is
    /// over: where neither backend opens, asking a few times a second must not reconnect each time.
    pub(super) struct Reopen<B> {
        handle: Option<B>,
        failed: Option<Failed>,
        /// The outage flag shared with the other handles ([`UNAVAILABLE_LOGGED`]).
        logged: &'static AtomicBool,
    }

    impl<B> Reopen<B> {
        pub(super) fn new(logged: &'static AtomicBool) -> Self {
            Self { handle: None, failed: None, logged }
        }

        /// The open handle, opened with `open` when there is none and `asker` may try at `now`.
        /// `name` names an opened handle in the log.
        pub(super) fn get(
            &mut self,
            asker: Asker,
            now: Instant,
            open: impl FnOnce() -> Result<B, String>,
            name: impl Fn(&B) -> &'static str,
        ) -> Option<&mut B> {
            if self.handle.is_none() {
                if let Some(f) = &self.failed {
                    let wait = match asker {
                        Asker::Probe => f.wait,
                        Asker::User => f.wait.min(USER_RETRY),
                    };
                    if now.saturating_duration_since(f.at) < wait {
                        return None;
                    }
                }
                match open() {
                    Ok(handle) => {
                        if self.logged.swap(false, Ordering::Relaxed) {
                            log::info!("the system clipboard is available again, through {}", name(&handle));
                        } else {
                            log::debug!("system clipboard opened through {}", name(&handle));
                        }
                        self.failed = None;
                        self.handle = Some(handle);
                    }
                    Err(why) => {
                        let wait = match &self.failed {
                            Some(f) => (f.wait * 2).min(MAX_WAIT),
                            None => FIRST_WAIT,
                        };
                        if self.logged.swap(true, Ordering::Relaxed) {
                            log::debug!("the system clipboard is still unavailable ({why}); next try in {wait:?}");
                        } else {
                            log::warn!("the system clipboard is unavailable ({why}): Copy and Paste stay inside VectorCraft");
                        }
                        self.failed = Some(Failed { at: now, wait });
                    }
                }
            }
            self.handle.as_mut()
        }

        /// The handle if one is open, without trying to open one.
        pub(super) fn opened(&mut self) -> Option<&mut B> {
            self.handle.as_mut()
        }
    }

    pub struct Clipboard {
        /// Kept open: on Linux the copied data lives as long as the handle does.
        cb: Reopen<Backend>,
        /// The app window, for the Wayland core protocol (on its connection).
        window: Option<Arc<winit::window::Window>>,
        ours: Option<Ours>,
        /// The last Copy, when it was offered with all its formats at once ([`Self::write_together`]).
        #[cfg(target_os = "linux")]
        together: Option<Together>,
    }

    /// A Copy offered with all its formats at once, where arboard would write one of them.
    #[cfg(target_os = "linux")]
    enum Together {
        /// The CLIPBOARD selection, held on a thread of its own.
        X11(super::x11::Owner),
        /// One offer through the compositor's data-control protocol.
        DataControl(super::data_control::Copied),
    }

    #[cfg(target_os = "linux")]
    impl Together {
        /// Whether the clipboard still holds this Copy; `None` when that can't be told.
        fn holds(&self) -> Option<bool> {
            match self {
                Self::X11(owner) => Some(owner.holds()),
                Self::DataControl(copied) => copied.holds(),
            }
        }
    }

    /// Whether a Copy of `flavours` is offered with all its formats at once: it has data in more than
    /// one of the text, SVG, PDF and PNG. A Copy of one of them goes through arboard.
    #[cfg(any(test, target_os = "linux"))]
    fn offers_together(flavours: &[Flavour]) -> bool {
        flavours.iter().filter(|f| !f.data.is_empty() && matches!(f.mime, TEXT | SVG | PDF | PNG)).count() > 1
    }

    /// How a read answered late recognizes a Copy offered together ([`Unanswered::paste_answered`]): by its
    /// text, else by its PNG's size, as when arboard writes one of them.
    #[cfg(any(test, target_os = "linux"))]
    fn ours_of(flavours: &[Flavour]) -> Option<Ours> {
        if let Some(text) = flavours.iter().find(|f| f.mime == TEXT) {
            return Some(Ours::Text(String::from_utf8_lossy(&text.data).into_owned()));
        }
        let png = flavours.iter().find(|f| f.mime == PNG)?;
        let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(&png.data), image::ImageFormat::Png).into_dimensions().ok()?;
        Some(Ours::Image(width as usize, height as usize))
    }

    /// The types the clipboard offers, read through the data-control protocol or X11 as arboard
    /// reads it, and what reads their data.
    #[cfg(target_os = "linux")]
    struct Offered {
        types: Vec<String>,
        /// The X11 connection the types were read on; `None` on the data-control protocol.
        x11: Option<super::x11::Reader>,
    }

    /// How long the Paste menu check waits for an X11 owner's list of types, VectorCraft's own value.
    #[cfg(target_os = "linux")]
    const TYPES_PROBE_WAIT: Duration = Duration::from_millis(250);

    #[cfg(target_os = "linux")]
    impl Offered {
        /// The types offered, an X11 owner's list waited for `wait` at most. `None` when they can't be
        /// read.
        fn read(wait: Duration) -> Option<Self> {
            if on_data_control() {
                return Some(Self { types: super::data_control::offered()?, x11: None });
            }
            let x11 = super::x11::Reader::connect()?;
            let types = x11.targets(wait)?;
            Some(Self { types, x11: Some(x11) })
        }

        /// Whether one of `mimes` that arboard does not read (SVG, PDF), or with `bitmap` the PNG, is
        /// offered.
        fn has(&self, mimes: &[&'static str], bitmap: bool) -> bool {
            mimes.iter().any(|&m| (matches!(m, SVG | PDF) || (bitmap && m == BITMAP)) && super::wayland::wire_type(m, &self.types).is_some())
        }

        /// The data of type `wire`, at most [`MAX_BYTES`](super::MAX_BYTES), all of it by `end`.
        fn data(&self, wire: &str, end: Instant) -> Option<Vec<u8>> {
            match &self.x11 {
                Some(x11) => x11.read(wire, super::MAX_BYTES, end.saturating_duration_since(Instant::now())),
                None => super::data_control::read(wire, end),
            }
        }
    }

    /// What a paste of one of `mimes` reads when it asks for SVG or PDF and the clipboard offers one
    /// of them, which arboard does not read: work that reads the first of `mimes` offered as the
    /// core protocol's paste does ([`pick_pasted`](super::wayland::pick_pasted)), its reads ending
    /// [`IMAGE_WAIT`](super::loads::IMAGE_WAIT) after it starts at most; an X11 owner's text offered
    /// only as `STRING` is read at the text's place ([`pick_pasted_x11`](super::wayland::pick_pasted_x11)).
    /// The work gives an error when nothing is pasted and a read fails
    /// ([`picked_or_failed`](super::wayland::picked_or_failed)). `None` otherwise, and arboard
    /// reads the clipboard.
    #[cfg(target_os = "linux")]
    fn read_together(mimes: &[&'static str]) -> Option<ClipboardRead> {
        if !mimes.iter().any(|m| matches!(*m, SVG | PDF)) {
            return None;
        }
        let offered = Offered::read(super::loads::LOAD_WAIT).filter(|o| o.has(mimes, false))?;
        let mimes = mimes.to_vec();
        Some(ClipboardRead::Later(Box::new(move || {
            let end = Instant::now() + super::loads::IMAGE_WAIT;
            // Each type read is one the clipboard offers: no data is a transfer that failed.
            let read = |wire: &str| offered.data(wire, end).ok_or_else(|| format!("the clipboard's {wire} can't be read"));
            match offered.x11 {
                Some(_) => super::wayland::picked_or_failed(|read| super::wayland::pick_pasted_x11(&offered.types, &mimes, read), read, None),
                None => super::wayland::picked_or_failed(|read| super::wayland::pick_pasted(&offered.types, &mimes, read), read, None),
            }
        })))
    }

    impl Clipboard {
        pub fn new(window: Option<Arc<winit::window::Window>>) -> Self {
            Self {
                cb: Reopen::new(&UNAVAILABLE_LOGGED),
                window,
                ours: None,
                #[cfg(target_os = "linux")]
                together: None,
            }
        }

        /// Offers a Copy of `flavors` with all its formats at once, through the compositor's
        /// data-control protocol where arboard uses it, else as the X11 CLIPBOARD selection's owner,
        /// when it has more than one of them ([`offers_together`]). The index of the first flavour
        /// offered, or `None` when arboard is to write it.
        #[cfg(target_os = "linux")]
        fn write_together(&mut self, flavors: &[Flavor]) -> Option<usize> {
            let flavours: Vec<Flavour> =
                flavors.iter().filter_map(|f| Some(Flavour { mime: super::engine_mime(&f.mime)?, data: f.data.clone() })).collect();
            if !offers_together(&flavours) {
                return None;
            }
            let types = super::wayland::copy_types(&flavours);
            let made = if on_data_control() {
                super::data_control::copy(types).map(Together::DataControl)
            } else {
                super::x11::Owner::take(types).map(Together::X11)
            };
            let together = match made {
                Ok(together) => together,
                Err(why) => {
                    log::debug!("Copy's formats couldn't be offered together ({why}); the clipboard gets one of them");
                    return None;
                }
            };
            // What a read got late was on the clipboard before this write.
            if let Ok(cb) = self.cb(Asker::User) {
                cb.forget_unanswered();
            }
            self.ours = ours_of(&flavours);
            // The Copy before it no longer holds the clipboard, and stops at once.
            self.together = Some(together);
            Some(flavors.iter().position(|f| !f.data.is_empty() && matches!(&*f.mime, TEXT | SVG | PDF | PNG)).unwrap_or(0))
        }

        fn cb(&mut self, asker: Asker) -> Result<&mut Backend, String> {
            let window = self.window.as_ref();
            self.cb.get(asker, Instant::now(), || Backend::open(window), Backend::name).ok_or_else(|| "no system clipboard".to_string())
        }

        /// The work that pastes the answer to a read that got no answer in its wait
        /// ([`Late::paste`]), while that answer has not come.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        fn paste_unanswered(&mut self, mimes: &[&'static str]) -> Option<ClipboardRead> {
            let ours = self.ours.clone();
            let unanswered = self.cb(Asker::User).ok()?.unanswered(mimes)?;
            let mimes = mimes.to_vec();
            Some(ClipboardRead::Later(Box::new(move || unanswered.paste(ours.as_ref(), &mimes))))
        }

        /// Text and copied files are read here, and work that reads arboard's image comes back. On
        /// the Wayland core protocol the copied files, else the first of `mimes` the clipboard
        /// offers, is read: text here, file lists, SVG, PDF and PNG by the work that comes back,
        /// which waits [`IMAGE_WAIT`](super::loads::IMAGE_WAIT) at most. On Linux otherwise, a
        /// clipboard that offers SVG or PDF when `mimes` asks for it is read by work that comes back
        /// ([`read_together`]). If nothing reads, return the first read failure, if any.
        fn read_now_or_later(&mut self, mimes: &[&'static str]) -> Result<Option<ClipboardRead>, String> {
            let Ok(cb) = self.cb(Asker::User) else { return Ok(None) };
            #[cfg(target_os = "linux")]
            if let Backend::Wayland(cb) = cb {
                return cb.read(mimes);
            }
            #[cfg(target_os = "linux")]
            if let Some(read) = read_together(mimes) {
                return Ok(Some(read));
            }
            read_arboard_paste(cb, mimes, Backend::file_list, Backend::get_text, Backend::image_later)
        }
    }

    impl Clipboard {
        /// Read what can be pasted now and return work for any remaining read or decoding. On Linux
        /// and the BSDs, try a retained unanswered read before starting a new read and again when
        /// the new read returns no content. Without an unanswered read to try, the work reports
        /// any read failure.
        fn read_deferred(&mut self, mimes: &[&'static str]) -> Option<ClipboardRead> {
            #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
            if let Some(read) = self.paste_unanswered(mimes) {
                return Some(read);
            }
            let read = self.read_now_or_later(mimes);
            deferred_read(read, || {
                #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
                return self.paste_unanswered(mimes);
                #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd")))]
                None
            })
        }
    }

    impl ClipboardBackend for Clipboard {
        /// arboard takes the text, else the PNG as a bitmap. On Linux a Copy with more than one of the
        /// text, SVG, PDF and PNG offers them together ([`Clipboard::write_together`]), as the
        /// Wayland core protocol does ([`DataClipboard::copy`](super::wayland::DataClipboard::copy)).
        /// The index answered is the flavour that went out: the text, else the PNG, and when the
        /// formats go together the first flavour offered. On macOS the other flavours are then added
        /// to the pasteboard item arboard wrote ([`pasteboard_additions`](super::pasteboard_additions)).
        fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
            let cb = self.cb(Asker::User).map_err(ClipboardError::Other)?;
            #[cfg(target_os = "linux")]
            if let Backend::Wayland(wl) = cb {
                use super::engine_mime;
                let offered: Vec<Flavour> =
                    flavors.iter().filter_map(|f| Some(Flavour { mime: engine_mime(&f.mime)?, data: f.data.clone() })).collect();
                wl.copy(&offered).map_err(ClipboardError::Other)?;
                // What a read got late was on the clipboard before this write.
                wl.forget_unanswered();
                self.ours = None;
                return Ok(flavors.iter().position(|f| !f.data.is_empty() && matches!(&*f.mime, SVG | PDF | PNG | TEXT)).unwrap_or(0));
            }
            #[cfg(target_os = "linux")]
            let cb = {
                if let Some(written) = self.write_together(flavors) {
                    return Ok(written);
                }
                self.cb(Asker::User).map_err(ClipboardError::Other)?
            };
            let text = flavors.iter().enumerate().find(|(_, f)| f.mime == TEXT).map(|(i, f)| (i, String::from_utf8_lossy(&f.data).into_owned()));
            let image = match &text {
                Some(_) => None,
                None => flavors.iter().enumerate().find(|(_, f)| f.mime == PNG).and_then(|(i, f)| Some((i, decode_png(&f.data)?))),
            };
            let (ours, wrote) = match (text, image) {
                (Some((i, t)), _) => {
                    cb.set_text(t.as_str()).map_err(ClipboardError::Other)?;
                    (Some(Ours::Text(t)), i)
                }
                (None, Some((i, img))) => {
                    let (width, height) = (img.width() as usize, img.height() as usize);
                    cb.set_image(arboard::ImageData { width, height, bytes: Cow::Owned(img.into_raw()) }).map_err(ClipboardError::Other)?;
                    (Some(Ours::Image(width, height)), i)
                }
                (None, None) => {
                    cb.clear().map_err(ClipboardError::Other)?;
                    (None, 0)
                }
            };
            // What a read got late was on the clipboard before this write.
            #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
            cb.forget_unanswered();
            #[cfg(target_os = "macos")]
            super::mac::add(&super::pasteboard_additions(flavors));
            self.ours = ours;
            // arboard holds the clipboard now, so a Copy offered together stops at once.
            #[cfg(target_os = "linux")]
            {
                self.together = None;
            }
            Ok(wrote)
        }

        fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Flavor>, ClipboardError> {
            read_flavor(mimes, limit, |m| self.read_now_or_later(m))
        }

        fn read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<LaterFlavor>, ClipboardError> {
            read_later_flavor(mimes, limit, |m| Ok(self.read_deferred(m)))
        }

        fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterFlavor>, ClipboardError> {
            try_read_later_flavor(mimes, limit, |m| Ok(self.read_deferred(m)))
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        fn try_read_later_with_text(&mut self, mimes: &[&str], limit: u64, text_limit: u64) -> Result<Option<TryLaterReadWithText>, ClipboardError> {
            let Ok(cb) = self.cb(Asker::User) else { return Ok(None) };
            let observe = match cb {
                Backend::Arboard(cb) => cb.observe_text(),
                #[cfg(target_os = "linux")]
                Backend::Wayland(cb) => cb.observe_text(),
            };
            let Some(read) = self.try_read_later(mimes, limit)? else { return Ok(None) };
            Ok(Some(Box::new(move || {
                let Some(flavor) = read()? else { return Ok(None) };
                // A failed text observation leaves an unverified bitmap. Keep it separate from
                // a failed bitmap read so Paste can report the missing verification.
                let text = match observe() {
                    Ok(text) => Some(text).filter(|text| text.len() as u64 <= text_limit),
                    Err(error @ super::ClipboardReadError::OfferChanged) => return Err(error.into_platform()),
                    Err(super::ClipboardReadError::Read(why)) => {
                        log::debug!("couldn't verify the bitmap's accompanying clipboard text: {why}");
                        None
                    }
                };
                Ok(Some(FlavorWithText { flavor, text }))
            })))
        }

        fn read_image(&mut self, limit: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
            read_image_flavor(limit, |m| self.read_now_or_later(m))
        }

        /// The copied files of arboard's clipboard; the Wayland core protocol reads its file list
        /// with the rest of a paste, so it lists none here.
        fn read_files(&mut self, _limit: usize) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
            let cb = self.cb(Asker::User).map_err(ClipboardError::Other)?;
            Ok(Some(cb.file_list().map_err(ClipboardError::Other)?).filter(|files| !files.is_empty()))
        }

        /// Text or files copied in a file manager (their list read, no file opened:
        /// [`arboard_has`]), on macOS vector art or a bitmap (by the pasteboard's types), on the
        /// Wayland core protocol copied files, SVG, PDF, text or PNG, and on Linux otherwise SVG, PDF
        /// or PNG (by the types offered, nothing read; an X11 owner's list waited for
        /// [`TYPES_PROBE_WAIT`] at most). On the BSDs arboard has no cheap way to ask for a bitmap
        /// (reading one costs as much as pasting it): the paste keys take it, the menu item waits
        /// for text or copied files.
        fn has(&mut self, mimes: &[&str]) -> bool {
            /// On X11, whether the owner offers SVG, PDF or PNG, by its list of types.
            #[cfg(target_os = "linux")]
            fn offered(mimes: &[&'static str]) -> bool {
                mimes.iter().any(|m| matches!(*m, SVG | PDF | BITMAP)) && Offered::read(TYPES_PROBE_WAIT).is_some_and(|o| o.has(mimes, true))
            }
            #[cfg(not(target_os = "linux"))]
            fn offered(_: &[&'static str]) -> bool {
                false
            }
            let mimes = engine_mimes(mimes);
            #[cfg(target_os = "macos")]
            if super::mac::has(&mimes) {
                return true;
            }
            let Ok(cb) = self.cb(Asker::Probe) else { return false };
            #[cfg(target_os = "linux")]
            if let Backend::Wayland(wl) = cb {
                return wl.has(&mimes);
            }
            arboard_has(&mimes, cb, Backend::get_text, |cb| cb.file_list().unwrap_or_default()) || offered(&mimes)
        }

        /// Whether arboard's clipboard still holds the Copy made here, by its text or its bitmap's
        /// size read with [`Backend::image_now`]'s wait, so the check on the UI thread waits no
        /// longer than a text read. A Copy offered together is known by its X11 selection or its
        /// offer's marker ([`Together::holds`]), nothing read. `None` (the platform clipboard
        /// compares what it reads) before a handle is open and on the Wayland core protocol.
        fn owns(&mut self) -> Option<bool> {
            let cb = self.cb.opened()?;
            #[cfg(target_os = "linux")]
            if matches!(cb, Backend::Wayland(_)) {
                return None;
            }
            #[cfg(target_os = "linux")]
            if let Some(together) = &self.together {
                return together.holds();
            }
            Some(match self.ours.as_ref()? {
                Ours::Text(t) => cb.get_text().is_ok_and(|now| now == *t),
                Ours::Image(w, h) => cb.image_now().is_ok_and(|now| (now.width, now.height) == (*w, *h)),
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use std::cell::Cell;

        use super::super::loads::{Loads, Waits};
        use super::*;

        /// No limit: a wait ends when its answer comes.
        const UNTIL_ANSWERED: Duration = Duration::MAX;

        fn flavour(mime: &'static str, data: &[u8]) -> Flavour {
            Flavour { mime, data: data.to_vec() }
        }

        #[test]
        fn a_copy_of_more_than_one_format_goes_together() {
            // A copy with more than 1 MiB of placed images has no text: its SVG, PDF and PNG go together.
            assert!(offers_together(&[flavour(SVG, b"<svg/>"), flavour(PDF, b"%PDF"), flavour(PNG, b"png")]));
            assert!(offers_together(&[flavour(TEXT, b"<svg/>"), flavour(PNG, b"png")]));
            // One format, or one with data beside empty ones, goes through arboard.
            assert!(!offers_together(&[flavour(PNG, b"png")]));
            assert!(!offers_together(&[flavour(TEXT, b"type"), flavour(SVG, b""), flavour(PNG, b"")]));
            assert!(!offers_together(&[]));
        }

        #[test]
        fn a_copy_offered_together_is_known_by_its_text_else_its_pictures_size() {
            let mut png = vec![];
            image::RgbaImage::new(3, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap_or_else(|e| panic!("{e}"));
            let text_first = ours_of(&[flavour(TEXT, b"<svg/>"), flavour(PNG, &png)]);
            assert!(matches!(text_first, Some(Ours::Text(t)) if t == "<svg/>"));
            assert!(matches!(ours_of(&[flavour(SVG, b"<svg/>"), flavour(PNG, &png)]), Some(Ours::Image(3, 2))));
            // A PNG that can't be read and no text: nothing to know it by.
            assert!(ours_of(&[flavour(SVG, b"<svg/>"), flavour(PNG, b"not a png")]).is_none());
        }

        /// The X server lock of [`super::super::x11::display`], or `None` in a Wayland session, where
        /// arboard and the copy use the compositor's clipboard.
        #[cfg(target_os = "linux")]
        fn x11_session() -> Option<std::sync::MutexGuard<'static, ()>> {
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                eprintln!("skipped: a Wayland session");
                return None;
            }
            super::super::x11::display()
        }

        /// A Copy of art on X11 offers its SVG, PDF and PNG together, and a paste reads another app's
        /// PDF. It needs an X server in `DISPLAY` and no Wayland session, and returns early without
        /// one (the build host and CI have none; run it under `Xvfb`).
        #[cfg(target_os = "linux")]
        #[test]
        fn on_x11_a_copy_offers_every_format_and_a_paste_reads_another_apps_pdf() {
            use super::super::x11::{Owner, Reader};
            // Skipped without an X server or in a Wayland session (the build host and CI have no X server).
            let Some(_selection) = x11_session() else { return };
            const WAIT: Duration = Duration::from_secs(5);
            let mut png = vec![];
            image::RgbaImage::new(3, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap_or_else(|e| panic!("{e}"));
            let mut cb = Clipboard::new(None);
            let flavors = [Flavor::new(SVG, b"<svg/>".to_vec()), Flavor::new(PDF, b"%PDF ours".to_vec()), Flavor::new(PNG, png)];
            assert_eq!(cb.write(&flavors).ok(), Some(0));
            assert_eq!(cb.owns(), Some(true));
            let reader = Reader::connect().unwrap_or_else(|| panic!("no reader"));
            let targets = reader.targets(WAIT).unwrap_or_default();
            for t in [SVG, "application/pdf", PNG] {
                assert!(targets.iter().any(|o| o == t), "{t} not in {targets:?}");
            }
            assert_eq!(reader.read("application/pdf", 1 << 20, WAIT).as_deref(), Some(&b"%PDF ours"[..]));
            // Another app copies a PDF and text.
            let other = Owner::take(vec![("application/pdf", Arc::from(&b"%PDF theirs"[..])), ("UTF8_STRING", Arc::from(&b"theirs"[..]))])
                .unwrap_or_else(|e| panic!("the other copy did not start: {e}"));
            let Some(Together::X11(ours)) = &cb.together else { panic!("the copy was not offered together") };
            assert!(ours.wait_lost(WAIT), "the copy still holds the clipboard");
            assert_eq!(cb.owns(), Some(false));
            assert!(cb.has(&[PDF]));
            let pasted = cb.read(&[SVG, PDF, TEXT], 1 << 20).ok().flatten().map(|f| (f.mime.to_string(), f.data.to_vec()));
            assert_eq!(pasted, Some((PDF.to_string(), b"%PDF theirs".to_vec())));
            drop(other);
        }

        /// A clock that starts now and moves only when told.
        struct Clock(Cell<Instant>);

        impl Clock {
            fn new() -> Self {
                Self(Cell::new(Instant::now()))
            }
            fn now(&self) -> Instant {
                self.0.get()
            }
            fn advance(&self, by: Duration) {
                self.0.set(self.0.get() + by);
            }
        }

        fn fail() -> Result<u8, String> {
            Err("no compositor".into())
        }

        fn name(_: &u8) -> &'static str {
            "fake"
        }

        #[test]
        fn the_paste_check_retries_with_a_growing_wait() {
            static LOGGED: AtomicBool = AtomicBool::new(false);
            let (clock, attempts) = (Clock::new(), Cell::new(0));
            let mut cb = Reopen::new(&LOGGED);
            // Every 250 ms for a minute, as `clipboard_probe` asks.
            for _ in 0..240 {
                let open = || {
                    attempts.set(attempts.get() + 1);
                    fail()
                };
                assert!(cb.get(Asker::Probe, clock.now(), open, name).is_none());
                clock.advance(Duration::from_millis(250));
            }
            // 0, 1, 3, 7, 15 and 31 s: not one connection a check.
            assert_eq!(attempts.get(), 6);
            assert!(LOGGED.load(Ordering::Relaxed), "the outage is logged");
        }

        #[test]
        fn the_wait_stops_growing_at_a_minute() {
            static LOGGED: AtomicBool = AtomicBool::new(false);
            let (clock, attempts) = (Clock::new(), Cell::new(0));
            let mut cb = Reopen::new(&LOGGED);
            for _ in 0..(20 * 60) {
                let open = || {
                    attempts.set(attempts.get() + 1);
                    fail()
                };
                let _ = cb.get(Asker::Probe, clock.now(), open, name);
                clock.advance(Duration::from_secs(1));
            }
            // 0, 1, 3, 7, 15, 31, 63 s, then a minute apart until 20 minutes are up.
            assert_eq!(attempts.get(), 7 + (20 * 60 - 63 - 1) / 60);
        }

        #[test]
        fn a_copy_or_paste_retries_at_most_once_a_second() {
            static LOGGED: AtomicBool = AtomicBool::new(false);
            let (clock, attempts) = (Clock::new(), Cell::new(0));
            let mut cb = Reopen::new(&LOGGED);
            let mut ask = |asker| {
                let open = || {
                    attempts.set(attempts.get() + 1);
                    fail()
                };
                let _ = cb.get(asker, clock.now(), open, name);
            };
            // Long after the paste check gave up for a minute, a held Ctrl+V for 3 s at 30 a second.
            for _ in 0..8 {
                ask(Asker::Probe);
                clock.advance(Duration::from_secs(70));
            }
            let before = attempts.get();
            for _ in 0..90 {
                ask(Asker::User);
                clock.advance(Duration::from_millis(33));
            }
            assert_eq!(attempts.get() - before, 3);
        }

        #[test]
        fn a_success_is_kept_and_ends_the_outage() {
            static LOGGED: AtomicBool = AtomicBool::new(false);
            let clock = Clock::new();
            let mut cb = Reopen::new(&LOGGED);
            assert!(cb.get(Asker::Probe, clock.now(), fail, name).is_none());
            assert!(LOGGED.load(Ordering::Relaxed));
            clock.advance(FIRST_WAIT);
            assert_eq!(cb.get(Asker::Probe, clock.now(), || Ok(7), name).copied(), Some(7));
            assert!(!LOGGED.load(Ordering::Relaxed), "the recovery is logged");
            // Kept: not opened again, even where opening would now fail.
            assert_eq!(cb.get(Asker::Probe, clock.now(), fail, name).copied(), Some(7));
            assert_eq!(cb.opened().copied(), Some(7));
        }

        #[test]
        fn arboard_is_tried_before_the_wayland_core_protocol() {
            let wayland_tried = Cell::new(false);
            let wayland = |ok| {
                wayland_tried.set(true);
                if ok { Ok("wayland") } else { Err("not a Wayland window") }
            };
            // Where arboard opens (data-control, X11) the core protocol isn't tried.
            assert_eq!(first_open(|| Ok("arboard"), || wayland(true)), Ok("arboard"));
            assert!(!wayland_tried.get());
            // The Flatpak on GNOME: no data-control, no X11.
            assert_eq!(first_open(|| Err("no X11".into()), || wayland(true)), Ok("wayland"));
            assert!(wayland_tried.get());
            // Neither: every reason is kept for the log.
            assert_eq!(
                first_open(|| Err("no X11".into()), || wayland(false)),
                Err::<&str, _>("arboard: no X11; Wayland core protocol: not a Wayland window".into())
            );
        }

        #[test]
        fn reads_return_while_the_clipboard_owner_sends_nothing() {
            let (release, gate) = std::sync::mpsc::channel::<()>();
            // The app that copied never sends its data until released.
            let mut reads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |request| {
                let _ = gate.recv();
                Answer::failed(request, "late".into())
            })
            .unwrap();
            // Copy's look at the text, Paste's file list and its bitmap: none waits for the owner.
            assert!(read_within(&mut reads, Request::Text, Duration::ZERO).text().is_err());
            assert!(read_within(&mut reads, Request::Files, UNTIL_ANSWERED).files().is_err());
            assert!(read_within(&mut reads, Request::Image, UNTIL_ANSWERED).image().is_err());
            drop(release);
        }

        #[test]
        fn each_read_takes_its_own_answer() {
            let mut reads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, |request| match request {
                Request::Text => Answer::Text(Ok("<svg/>".into())),
                Request::Image => Answer::Image(Ok(arboard::ImageData { width: 2, height: 1, bytes: Cow::Owned(vec![0; 8]) })),
                Request::Files => Answer::Files(Ok(vec![PathBuf::from("art.svg")])),
            })
            .unwrap();
            let wait = UNTIL_ANSWERED;
            assert_eq!(read_within(&mut reads, Request::Text, wait).text(), Ok("<svg/>".to_string()));
            assert_eq!(read_within(&mut reads, Request::Image, wait).image().map(|i| (i.width, i.height)), Ok((2, 1)));
            assert_eq!(read_within(&mut reads, Request::Files, wait).files().unwrap(), [PathBuf::from("art.svg")]);
            // The answer to another read is not taken for this one.
            assert_eq!(Answer::Files(Ok(vec![])).text(), Err(MIXED.to_string()));
            assert!(Answer::Text(Ok(String::new())).image().is_err());
            assert_eq!(Answer::Text(Ok("art.svg".into())).files(), Err(MIXED.to_string()));
        }

        #[test]
        fn paste_is_available_for_files_copied_in_a_file_manager() {
            use vectorcraft_engine::cmd::clipboard::{PASTE_ORDER, SVG};
            /// What the clipboard holds, and which reads [`arboard_has`] made.
            struct Held {
                text: Option<String>,
                files: Vec<PathBuf>,
                reads: Vec<Request>,
            }
            fn has(mimes: &[&'static str], text: Option<&str>, files: &[&str]) -> (bool, Vec<Request>) {
                let mut held = Held { text: text.map(String::from), files: files.iter().map(PathBuf::from).collect(), reads: vec![] };
                let text = |h: &mut Held| {
                    h.reads.push(Request::Text);
                    h.text.clone().ok_or_else(|| "no text".to_string())
                };
                let files = |h: &mut Held| {
                    h.reads.push(Request::Files);
                    h.files.clone()
                };
                let has = arboard_has(mimes, &mut held, text, files);
                (has, held.reads)
            }
            // Files a file manager copied, with no text: the Paste menu item is available.
            assert_eq!(has(&PASTE_ORDER, None, &["/tmp/art.svg"]), (true, vec![Request::Text, Request::Files]));
            assert_eq!(has(&PASTE_ORDER, Some(""), &["/tmp/art.svg"]), (true, vec![Request::Text, Request::Files]));
            assert_eq!(has(&[SVG], None, &["/tmp/art.svg"]), (true, vec![Request::Files]));
            // Text does, and the list is not read.
            assert_eq!(has(&PASTE_ORDER, Some("hello"), &[]), (true, vec![Request::Text]));
            // An empty list and no text: nothing to paste.
            assert_eq!(has(&PASTE_ORDER, None, &[]), (false, vec![Request::Text, Request::Files]));
            // A paste of text alone can't take copied files, and their list is not read.
            assert_eq!(has(&[TEXT], None, &["/tmp/art.svg"]), (false, vec![Request::Text]));
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn arboards_reads_run_on_its_reader_and_wait_by_kind() {
            // The reads wait for their answer however long it takes, so the answer decides the result.
            let reads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, |request| match request {
                Request::Text => Answer::Text(Ok("read on the worker".into())),
                _ => Answer::failed(request, "not asked".into()),
            })
            .unwrap();
            // `()` for writes: a read made through the write handle wouldn't build.
            let mut cb = Arboard { reads, unanswered: Arc::default(), cb: () };
            assert_eq!(cb.read(Request::Text).text(), Ok("read on the worker".to_string()));
            let app = Waits::APP;
            assert_eq!(wait_for(app, Request::Text), super::super::loads::LOAD_WAIT);
            assert_eq!(wait_for(app, Request::Files), super::super::loads::LOAD_WAIT);
            assert_eq!(wait_for(app, Request::Image), Duration::from_secs(10));
            // A paste's reads after a late answer wait until 10 s after the unanswered read was
            // sent, and never less than any read of their kind.
            let sent = Instant::now();
            assert_eq!(follow_up_wait(app, Request::Text, sent, sent + Duration::from_secs(3)), Duration::from_secs(7));
            assert_eq!(follow_up_wait(app, Request::Files, sent, sent + Duration::from_secs(9)), super::super::loads::LOAD_WAIT);
            assert_eq!(follow_up_wait(app, Request::Image, sent, sent + Duration::from_secs(20)), super::super::loads::IMAGE_WAIT);
            // With no limit, the follow-up reads have none either.
            assert_eq!(follow_up_wait(Waits::UNTIL_ANSWERED, Request::Text, sent, sent + Duration::from_secs(20)), Duration::MAX);
            // X11 waits for an unanswered read when the clipboard closes; data-control doesn't.
            assert_eq!(finish(false), X11_READ_LIMIT);
            assert_eq!(finish(true), Duration::ZERO);
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn quitting_waits_for_the_paste_checks_handle_as_long_as_its_reads_last() {
            // The Paste check's handle is one of these: when the app quits, its unanswered X11 read
            // ends `X11_READ_LIMIT` after it was sent, and an idle worker stops within `LOAD_WAIT`.
            // Quitting waits for that handle until both are over.
            assert!(craft::platform::clipboard::PROBE_STOP_WAIT >= finish(false) + super::super::loads::LOAD_WAIT);
            assert!(craft::platform::clipboard::PROBE_STOP_WAIT >= finish(true) + super::super::loads::LOAD_WAIT);
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_bitmap_paste_waits_for_the_owner_off_the_ui_thread() {
            let (release, gate) = std::sync::mpsc::channel::<()>();
            // The app that copied sends its bitmap only when released.
            let reads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |request| match request {
                Request::Image => {
                    let _ = gate.recv();
                    Answer::Image(Ok(arboard::ImageData { width: 2, height: 1, bytes: Cow::Owned(vec![0; 8]) }))
                }
                _ => Answer::failed(request, "not asked".into()),
            })
            .unwrap();
            let mut cb = Arboard { reads, unanswered: Arc::default(), cb: () };
            // The read is sent and the UI thread goes on without its answer.
            let work = cb.image_later().unwrap();
            // A check on the UI thread meanwhile fails at once instead of waiting behind it.
            assert!(cb.read(Request::Text).text().is_err());
            let paste = std::thread::spawn(work);
            release.send(()).unwrap();
            assert_eq!(paste.join().ok().and_then(Result::ok).map(|i| (i.width, i.height)), Some((2, 1)));
        }

        /// An arboard clipboard whose owner answers each read with `answer` only once the sender
        /// returned is used or dropped. Its reads wait for their answers with no limit: the
        /// release decides when a paste gets its answer.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        fn slow_owner(answer: impl Fn(Request) -> Answer + Send + 'static) -> (Arboard<()>, std::sync::mpsc::Sender<()>) {
            let (release, gate) = std::sync::mpsc::channel::<()>();
            let reads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |request| {
                let _ = gate.recv();
                answer(request)
            })
            .unwrap();
            (Arboard { reads, unanswered: Arc::default(), cb: () }, release)
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_paste_after_unanswered_bitmap_verification_waits_for_the_text_read() {
            let (release, blocked) = std::sync::mpsc::channel::<()>();
            let mut first_text = true;
            let reads = Loads::spawn("test", Duration::ZERO, Waits { load: Duration::ZERO, image: Duration::MAX }, move |request| match request {
                Request::Image => Answer::Image(Ok(arboard::ImageData { width: 1, height: 1, bytes: Cow::Owned(vec![0; 4]) })),
                Request::Text if std::mem::take(&mut first_text) => {
                    let _ = blocked.recv();
                    Answer::Text(Ok("https://example.com/art.png".into()))
                }
                Request::Text => Answer::Text(Ok("current text".into())),
                Request::Files => Answer::Files(Ok(vec![])),
            })
            .unwrap();
            let mut cb = Arboard { reads, unanswered: Arc::default(), cb: () };
            let observe = cb.observe_text();
            cb.image_later().unwrap()().unwrap();
            let error = observe().unwrap_err();
            assert!(error.to_string().contains("the clipboard's owner didn't send its data"));

            let late = cb.unanswered(&[TEXT]).expect("the verification read is kept for the next paste");
            let paste = std::thread::spawn(move || late.paste(None, &[TEXT]));
            drop(release);
            let pasted = paste.join().unwrap().unwrap().expect("the current text is pasted");
            assert_eq!((pasted.mime, pasted.data.as_slice()), (TEXT, b"current text".as_slice()));
        }

        /// A late paste that recovers a picture and gets no answer to the text read that checks it
        /// keeps that read, so the next paste waits for it instead of finding the reader busy. A Copy
        /// made while the recovery waited is not followed by a kept read.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_paste_after_an_unanswered_late_verification_waits_for_the_text_read() {
            const ADDRESS: &str = "https://example.com/art.png";
            for (ours, copied) in [(None, false), (Some(Ours::Image(1, 1)), false), (None, true), (Some(Ours::Image(1, 1)), true)] {
                let (first, first_blocked) = mpsc::channel::<()>();
                let (check, check_blocked) = mpsc::channel::<()>();
                let mut texts = 0;
                let reads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |request| match request {
                    Request::Image => Answer::Image(Ok(arboard::ImageData { width: 1, height: 1, bytes: Cow::Owned(vec![0; 4]) })),
                    Request::Text => {
                        texts += 1;
                        match texts {
                            1 => {
                                let _ = first_blocked.recv();
                                Answer::Text(Ok(ADDRESS.into()))
                            }
                            2 => Answer::Text(Ok(ADDRESS.into())),
                            3 => {
                                let _ = check_blocked.recv();
                                Answer::Text(Ok("current text".into()))
                            }
                            _ => Answer::Text(Ok("current text".into())),
                        }
                    }
                    Request::Files => Answer::Files(Ok(vec![])),
                })
                .unwrap();
                let mut cb = Arboard { reads, unanswered: Arc::default(), cb: () };
                assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
                let mimes = &[TEXT, BITMAP];
                let mut late = cb.unanswered(mimes).expect("a retained text read");
                late.offers = |_| false;
                drop(first);
                super::super::loads::wait_for_answer(&late.answer, Duration::MAX).unwrap();
                if copied {
                    cb.forget_unanswered();
                }
                // The text read that checks the recovered picture is the paste's second text read.
                let text_reads = std::cell::Cell::new(0);
                let wait = |request| {
                    if request != Request::Text {
                        return Duration::MAX;
                    }
                    text_reads.set(text_reads.get() + 1);
                    if text_reads.get() == 2 { Duration::ZERO } else { Duration::MAX }
                };
                late.paste_answered(ours.as_ref(), mimes, || None, wait).expect_err("the picture's text is not checked");
                if copied {
                    assert!(cb.unanswered(&[TEXT]).is_none(), "a Copy invalidates the check's text read");
                    drop(check);
                    continue;
                }

                let retry = cb.unanswered(&[TEXT]).expect("the check's text read is kept for the next paste");
                let paste = std::thread::spawn(move || retry.paste(None, &[TEXT]));
                drop(check);
                let pasted = paste.join().unwrap().unwrap().expect("the current text is pasted");
                assert_eq!((pasted.mime, pasted.data.as_slice()), (TEXT, b"current text".as_slice()));
            }
        }

        /// A late paste uses the internal clipboard for the Copy made here. Otherwise, it tries the
        /// vector reader before falling back to arboard.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_paste_takes_the_vector_read_before_arboards() {
            for (vector, local_copy) in [(true, false), (false, false), (true, true)] {
                let (mut cb, release) = slow_owner(|request| match request {
                    Request::Text => Answer::Text(Ok("current text".into())),
                    Request::Image => Answer::Image(Err(arboard::Error::ContentNotAvailable.to_string())),
                    Request::Files => Answer::Files(Ok(vec![])),
                });
                assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
                let mimes = &[SVG, TEXT];
                let late = cb.unanswered(mimes).expect("a retained text read");
                drop(release);
                let ours = local_copy.then(|| Ours::Text("current text".into()));
                let vector_called = Cell::new(false);
                let svg = || {
                    vector_called.set(true);
                    vector.then(|| ClipboardRead::Now(Flavour { mime: SVG, data: b"<svg/>".to_vec() }))
                };
                let pasted = late.paste_with(ours.as_ref(), mimes, svg).unwrap();
                if local_copy {
                    assert!(pasted.is_none(), "the local copy uses the internal clipboard");
                    assert!(!vector_called.get());
                    continue;
                }
                let pasted = pasted.expect("something is pasted");
                if vector {
                    assert_eq!((pasted.mime, pasted.data.as_slice()), (SVG, b"<svg/>".as_slice()));
                } else {
                    assert_eq!((pasted.mime, pasted.data.as_slice()), (TEXT, b"current text".as_slice()));
                }
            }
        }

        /// A late paste whose vector read fails to transfer pastes arboard's text, and reports the
        /// vector error when arboard has nothing to paste. A vector read that fails verification
        /// stops the paste.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_paste_falls_back_to_arboard_after_a_vector_transfer_error() {
            let transfer_error = "the clipboard's image/svg+xml can't be read";
            let offer_changed = super::super::ClipboardReadError::OfferChanged.to_string();
            let verification_failed = super::super::TEXT_VERIFICATION_FAILED;
            let arboard_error = "arboard couldn't read the text";
            for (vector_error, text, expected) in [
                (transfer_error, Ok("current text"), Ok("current text")),
                (offer_changed.as_str(), Ok("current text"), Err(offer_changed.as_str())),
                (verification_failed, Ok("current text"), Err(verification_failed)),
                (transfer_error, Ok(""), Err(transfer_error)),
                (transfer_error, Err(arboard_error), Err(arboard_error)),
            ] {
                let (mut cb, release) = slow_owner(move |request| match request {
                    Request::Text => Answer::Text(text.map(str::to_owned).map_err(str::to_owned)),
                    Request::Image => Answer::Image(Err(arboard::Error::ContentNotAvailable.to_string())),
                    Request::Files => Answer::Files(Ok(vec![])),
                });
                assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
                let mimes = &[SVG, TEXT];
                let late = cb.unanswered(mimes).expect("a retained text read");
                drop(release);
                let vector_error = vector_error.to_owned();
                let pasted = late.paste_with(None, mimes, || {
                    let vector_error = vector_error.clone();
                    Some(ClipboardRead::Later(Box::new(move || Err(vector_error))))
                });
                match expected {
                    Ok(text) => {
                        let pasted = pasted.unwrap().expect("the arboard text is pasted");
                        assert_eq!((pasted.mime, pasted.data.as_slice()), (TEXT, text.as_bytes()));
                    }
                    Err(why) => assert_eq!(pasted.err().as_deref(), Some(why)),
                }
            }
        }

        /// If the vector transfer fails, the paste waits for the earlier read and pastes fresh
        /// text or a bitmap from arboard.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_paste_waits_for_the_pending_read_after_a_vector_transfer_error() {
            for (request, mimes) in [(Request::Text, &[SVG, TEXT][..]), (Request::Image, &[SVG, BITMAP][..])] {
                let (release, gate) = mpsc::channel();
                let mut gate = Some(gate);
                let reads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |request| {
                    if let Some(gate) = gate.take() {
                        gate.recv().unwrap();
                        return Answer::failed(request, "earlier read".into());
                    }
                    match request {
                        Request::Text => Answer::Text(Ok("current text".into())),
                        Request::Image => Answer::Image(Ok(arboard::ImageData { width: 1, height: 1, bytes: Cow::Owned(vec![0; 4]) })),
                        Request::Files => Answer::Files(Ok(vec![])),
                    }
                })
                .unwrap();
                let mut cb = Arboard { reads, unanswered: Arc::default(), cb: () };
                let _ = cb.read_waiting(request, Duration::ZERO);
                let late = cb.unanswered(mimes).expect("a retained read");
                release.send(()).unwrap();
                let vector = || Some(ClipboardRead::Later(Box::new(|| Err("the clipboard's image/svg+xml can't be read".to_string()))));
                let pasted = late.paste_with(None, mimes, vector).unwrap().expect("arboard's fallback is pasted");
                if request == Request::Text {
                    assert_eq!((pasted.mime, pasted.data.as_slice()), (TEXT, b"current text".as_slice()));
                } else {
                    assert_eq!(pasted.mime, PNG);
                    assert_eq!(decode_png(&pasted.data).map(|image| image.dimensions()), Some((1, 1)));
                }
            }
        }

        /// Repeated SVG pastes keep the same arboard read while its owner is still blocked. The
        /// pastes give no time to the earlier read's answer, so each one takes the SVG without
        /// waiting for that answer.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn repeated_svg_pastes_keep_the_pending_arboard_read() {
            for (request, mimes) in [(Request::Text, &[SVG, TEXT][..]), (Request::Image, &[SVG, BITMAP][..])] {
                let (release, gate) = mpsc::channel::<()>();
                let waits = Waits { load: Duration::MAX, image: Duration::ZERO };
                let reads = Loads::spawn("test", Duration::ZERO, waits, move |request| {
                    let _ = gate.recv();
                    Answer::failed(request, "earlier read".into())
                })
                .unwrap();
                let mut cb = Arboard { reads, unanswered: Arc::default(), cb: () };
                let _ = cb.read_waiting(request, Duration::ZERO);
                let vector = || Some(ClipboardRead::Now(Flavour { mime: SVG, data: b"<svg/>".to_vec() }));
                for _ in 0..2 {
                    let kept = cb.unanswered(mimes).expect("the earlier read is kept for the next paste");
                    let pasted = kept.paste_with(None, mimes, vector).unwrap().expect("the SVG is pasted");
                    assert_eq!((pasted.mime, pasted.data.as_slice()), (SVG, b"<svg/>".as_slice()));
                }
                let kept = cb.unanswered(mimes).expect("the earlier read is still kept");
                drop(release);
                assert_eq!(kept.answer.recv().unwrap().request(), request);
            }
        }

        /// A read kept by SVG pastes carries the time those pastes spent reading the SVG, so a later
        /// paste whose SVG transfer fails waits for the earlier answer until the end of the whole
        /// window: 10 s after the read was sent, plus every SVG read.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_kept_read_carries_the_svg_time_of_earlier_pastes() {
            let (mut cb, release) = slow_owner(|_| Answer::Text(Ok("current text".into())));
            let _ = cb.read_waiting(Request::Text, Duration::ZERO);
            let mimes = &[SVG, TEXT];
            let sent = Instant::now();
            let clock = Cell::new(sent);
            let now = || clock.get();
            let at = |secs: u64| sent + Duration::from_secs(secs);
            // The first paste starts when the read was sent and spends 8 s reading the SVG; the
            // second starts at 9 s and spends 1 s.
            for (start, took, excluded_before) in [(0, 8, 0), (9, 1, 8)] {
                let mut kept = cb.unanswered(mimes).expect("the earlier read is kept");
                if start == 0 {
                    kept.sent = sent;
                    kept.waits = Waits { load: Duration::MAX, image: Duration::from_secs(10) };
                }
                assert_eq!(kept.excluded, Duration::from_secs(excluded_before));
                clock.set(at(start));
                let svg = || {
                    clock.set(clock.get() + Duration::from_secs(took));
                    Some(ClipboardRead::Now(Flavour { mime: SVG, data: b"<svg/>".to_vec() }))
                };
                let pasted = kept.paste_timed(None, mimes, svg, now).unwrap().expect("the SVG is pasted");
                assert_eq!((pasted.mime, pasted.data.as_slice()), (SVG, b"<svg/>".as_slice()));
            }
            let kept = cb.unanswered(mimes).expect("the earlier read is still kept");
            assert_eq!(kept.excluded, Duration::from_secs(9));
            // A third paste at 11 s spends 1 s on an SVG transfer that fails. 2 s of the window
            // went by outside SVG reads, so at 12 s the paste waits 8 s more for the earlier
            // answer, and the answer comes while it waits.
            assert_eq!(kept.answer_wait(Duration::from_secs(1), at(12)), Duration::from_secs(8));
            clock.set(at(11));
            let release = Cell::new(Some(release));
            let failed = || {
                clock.set(clock.get() + Duration::from_secs(1));
                drop(release.take());
                Some(ClipboardRead::Later(Box::new(|| Err("the clipboard's image/svg+xml can't be read".to_string()))))
            };
            let pasted = kept.paste_timed(None, mimes, failed, now).unwrap().expect("arboard's fallback is pasted");
            assert_eq!((pasted.mime, pasted.data.as_slice()), (TEXT, b"current text".as_slice()));
        }

        /// A late paste retries the offered formats after the earlier arboard read answers.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_paste_retries_svg_when_the_first_read_finds_nothing() {
            let (mut cb, release) = slow_owner(|_| Answer::Text(Ok("current text".into())));
            let _ = cb.read_waiting(Request::Text, Duration::ZERO);
            let mimes = &[SVG, TEXT];
            let late = cb.unanswered(mimes).expect("a retained text read");
            drop(release);

            let calls = Cell::new(0);
            let vector = || {
                let call = calls.get() + 1;
                calls.set(call);
                (call == 2).then(|| ClipboardRead::Now(Flavour { mime: SVG, data: b"<svg/>".to_vec() }))
            };
            let pasted = late.paste_with(None, mimes, vector).unwrap().expect("the SVG is pasted");
            assert_eq!((pasted.mime, pasted.data.as_slice()), (SVG, b"<svg/>".as_slice()));
            assert_eq!(calls.get(), 2);
        }

        /// A verification that times out after a copy cannot be kept for the next paste.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn copy_invalidates_pending_bitmap_verification() {
            let (mut cb, release) = slow_owner(|_| Answer::Text(Ok("https://example.com/art.png".into())));
            let (sent, pending) = mpsc::channel();
            let (copied, resume) = mpsc::channel();
            let observe = cb.observe_text_with_wait(move |_| {
                sent.send(()).unwrap();
                resume.recv().unwrap();
                Duration::ZERO
            });
            let verify = std::thread::spawn(observe);
            pending.recv().unwrap();
            cb.forget_unanswered();
            copied.send(()).unwrap();
            let error = verify.join().unwrap().unwrap_err();
            assert!(error.to_string().contains("the clipboard's owner didn't send its data"));
            assert!(cb.unanswered(&[TEXT]).is_none());
            drop(release);
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_paste_after_an_unanswered_ownership_check_waits_for_its_answer() {
            let image = |width: usize| Answer::Image(Ok(arboard::ImageData { width, height: 1, bytes: Cow::Owned(vec![0; width * 4]) }));
            // A 2×1 bitmap was copied here; the clipboard's owner sends a `width`×1 one late.
            let paste_after_check = |width: usize| {
                let (mut cb, release) = slow_owner(move |_| image(width));
                // The check whether the clipboard still holds what was copied here gets no answer
                // in its wait (2 s on the UI thread, none here).
                assert!(cb.read_waiting(Request::Image, Duration::ZERO).image().is_err());
                // The paste's own reads fail at once while the owner hasn't answered.
                assert!(cb.read(Request::Files).files().is_err());
                assert!(cb.read(Request::Text).text().is_err());
                assert!(cb.image_later().is_err());
                // The paste waits for the check's answer off the UI thread instead.
                let unanswered = cb.unanswered(&vectorcraft_engine::cmd::clipboard::PASTE_ORDER).expect("the check's read is kept for the paste");
                let paste = std::thread::spawn(move || unanswered.paste(Some(&Ours::Image(2, 1)), &[BITMAP]));
                drop(release);
                paste.join().unwrap().unwrap()
            };
            // Another app's bitmap is pasted, not the art copied here.
            let pasted = paste_after_check(3).expect("the new bitmap is pasted");
            assert_eq!((pasted.mime, decode_png(&pasted.data).map(|i| i.dimensions())), (PNG, Some((3, 1))));
            // The bitmap copied here: the paste takes the internal clipboard.
            assert!(paste_after_check(2).is_none());
        }

        /// The app that copied never sends the data a paste waits for: the paste can't read it,
        /// which is an error, not nothing to paste (nothing would paste the internal clipboard).
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_paste_whose_late_answer_never_comes_is_an_error() {
            let (release, gate) = std::sync::mpsc::channel::<()>();
            let no_wait = Waits { load: Duration::ZERO, image: Duration::ZERO };
            let reads = Loads::spawn("test", Duration::ZERO, no_wait, move |request| {
                let _ = gate.recv();
                Answer::failed(request, "none".into())
            })
            .unwrap();
            let mut cb = Arboard { reads, unanswered: Arc::default(), cb: () };
            assert!(cb.read_waiting(Request::Image, Duration::ZERO).image().is_err());
            let unanswered = cb.unanswered(&[BITMAP]).expect("the read is kept for the paste");
            assert!(unanswered.paste(None, &[BITMAP]).is_err(), "the paste says the clipboard can't be read");
            drop(release);
        }

        /// The late answer comes, and the bitmap the paste then reads again gets no answer: the
        /// paste can't read it, which is an error, not nothing to paste. A clipboard that holds no
        /// bitmap pastes nothing.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_paste_whose_bitmap_read_fails_is_an_error() {
            let not_available = || Answer::Image(Err(arboard::Error::ContentNotAvailable.to_string()));
            // The clipboard offers what `offers` says it does.
            let paste_after_check = |image: fn() -> Answer, offers: fn(&'static str) -> bool| {
                let (mut cb, release) = slow_owner(move |request| match request {
                    Request::Image => image(),
                    Request::Text => Answer::Text(Err(arboard::Error::ContentNotAvailable.to_string())),
                    Request::Files => Answer::Files(Ok(vec![])),
                });
                assert!(cb.read_waiting(Request::Image, Duration::ZERO).image().is_err());
                let mut unanswered = cb.unanswered(&vectorcraft_engine::cmd::clipboard::PASTE_ORDER).expect("the check's read is kept for the paste");
                unanswered.offers = offers;
                let paste = std::thread::spawn(move || unanswered.paste(None, &vectorcraft_engine::cmd::clipboard::PASTE_ORDER));
                drop(release);
                paste.join().unwrap()
            };
            assert!(paste_after_check(|| Answer::Image(Err("no answer".into())), |_| false).is_err(), "the paste says the bitmap can't be read");
            assert!(matches!(paste_after_check(not_available, |_| false), Ok(None)), "no bitmap pastes nothing");
            // arboard's X11 read says it finds no bitmap when the app that copied doesn't answer.
            assert!(paste_after_check(not_available, |mime| mime == BITMAP).is_err(), "a bitmap offered and not sent can't be read");
        }

        /// A bitmap read that fails because the read gets no answer is an error; one that finds no
        /// bitmap is nothing to paste, unless the clipboard offers one: arboard's X11 read says it
        /// finds none when the app that copied doesn't answer as well.
        #[test]
        fn a_bitmap_read_that_fails_is_an_error_and_no_bitmap_is_nothing() {
            let not_available = || -> Result<arboard::ImageData<'static>, String> { Err(arboard::Error::ContentNotAvailable.to_string()) };
            assert!(bitmap_work(Box::new(|| Err("no answer".to_string())), |_| false)().is_err());
            assert!(matches!(bitmap_work(Box::new(not_available), |_| false)(), Ok(None)));
            assert!(bitmap_work(Box::new(not_available), |mime| mime == BITMAP)().is_err(), "a bitmap offered and not sent can't be read");
            let img = arboard::ImageData { width: 2, height: 1, bytes: Cow::Owned(vec![0; 8]) };
            assert_eq!(bitmap_work(Box::new(move || Ok(img)), |_| false)().map(|f| f.map(|f| f.mime)), Ok(Some(PNG)));
        }

        /// An X11 owner that doesn't answer when asked what it offers may hold a bitmap; one that
        /// refuses to say, or no owner, offers none. On the BSDs as on Linux.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn an_x11_owner_that_doesnt_answer_may_offer_a_bitmap() {
            use super::super::x11::Unanswered;

            assert!(listed_or_unanswered(BITMAP, Err(Unanswered), || true), "an owner that doesn't answer may offer it");
            assert!(!listed_or_unanswered(BITMAP, Err(Unanswered), || false), "no owner offers nothing");
            assert!(!listed_or_unanswered(BITMAP, Ok(None), || panic!("the owner answered")), "a refusal offers nothing");
            assert!(listed_or_unanswered(BITMAP, Ok(Some(vec![PNG.to_string()])), || panic!("the list answers")));
            assert!(listed_or_unanswered(BITMAP, Ok(Some(vec!["IMAGE/PNG".to_string()])), || panic!("the list answers")));
            assert!(!listed_or_unanswered(BITMAP, Ok(Some(vec!["UTF8_STRING".to_string()])), || panic!("the list answers")));
            assert!(listed_or_unanswered(super::super::FILE_LIST, Ok(Some(vec!["text/uri-list".to_string()])), || panic!("the list answers")));
        }

        /// The X11 probe accepts legacy text targets that the Wayland reader does not request.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn the_x11_probe_checks_legacy_text_targets() {
            for target in ["STRING", "TEXT", "text/plain;charset=UTF-8"] {
                assert!(listed_or_unanswered(TEXT, Ok(Some(vec![target.into()])), || panic!("the list answers")));
            }
            for target in ["string", "text"] {
                assert!(!listed_or_unanswered(TEXT, Ok(Some(vec![target.into()])), || panic!("the list answers")));
            }
            #[cfg(target_os = "linux")]
            assert_eq!(super::super::wayland::wire_type(TEXT, &["STRING".into()]), None);
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn an_unavailable_x11_file_list_is_an_error_when_uri_list_is_offered() {
            let read = |target: &str| {
                let files = |_: &mut ()| {
                    file_list_result(Err(arboard::Error::ContentNotAvailable), |mime| {
                        listed_or_unanswered(mime, Ok(Some(vec![target.to_string()])), || panic!("the list answers"))
                    })
                };
                read_arboard_paste(&mut (), &[SVG], files, |_| panic!("no text is asked for"), |_| panic!("no bitmap is asked for"))
            };
            assert_eq!(read("text/uri-list").err(), Some(arboard::Error::ContentNotAvailable.to_string()));
            assert!(matches!(read("x-special/gnome-copied-files"), Ok(None)));
            assert!(matches!(read("TEXT/URI-LIST"), Ok(None)));
            assert!(matches!(read("UTF8_STRING"), Ok(None)));
        }

        #[test]
        fn a_bitmap_read_keeps_a_read_failure() {
            let not_available = || Err(arboard::Error::ContentNotAvailable.to_string());
            assert!(bitmap_read(Err("the bitmap can't be decoded".into()), |_| false).is_err());
            assert!(matches!(bitmap_read(not_available(), |_| false), Ok(None)), "no bitmap is nothing to paste");
            assert!(bitmap_read(not_available(), |mime| mime == BITMAP).is_err(), "a bitmap offered and not sent can't be read");
        }

        #[test]
        fn a_text_only_paste_skips_the_file_list() {
            let mut asked_for_files = false;
            let files = |_: &mut ()| {
                asked_for_files = true;
                Err("the file list reader is busy".into())
            };
            let read = read_arboard_paste(&mut (), &[TEXT], files, |_| Ok("clipboard text".into()), |_| panic!("no bitmap is asked for"));
            assert!(!asked_for_files, "a text-only paste does not ask for copied files");
            assert!(matches!(read, Ok(Some(ClipboardRead::Now(f))) if f.mime == TEXT && f.data.as_slice() == b"clipboard text"));
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_second_bitmap_paste_reports_a_busy_reader_without_an_unanswered_read() {
            let (mut cb, release) = slow_owner(|request| Answer::failed(request, "no image data".into()));
            let first = cb.image_later().expect("the first request is sent");
            let text = |cb: &mut Arboard<()>| cb.read(Request::Text).text();
            for mime in [BITMAP, TEXT, SVG] {
                // Only the SVG case reads the file list, so each failure is exercised on its own.
                let files = |cb: &mut Arboard<()>| if mime == SVG { cb.read(Request::Files).files() } else { Ok(vec![]) };
                let read = read_arboard_paste(&mut cb, &[mime], files, text, Arboard::image_later);
                let mut tried_unanswered = false;
                let result = deferred_read(read, || {
                    tried_unanswered = true;
                    assert!(cb.unanswered(&[mime]).is_none());
                    None
                });
                assert!(tried_unanswered);
                let Some(ClipboardRead::Later(work)) = result else { panic!("the paste must report the busy reader") };
                assert_eq!(work().err().as_deref(), Some("the clipboard's owner hasn't answered an earlier read"));
            }
            drop(release);
            assert!(first().is_err());
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_paste_after_an_unanswered_text_read_finds_a_bitmap_copied_here() {
            // A Copy reads the clipboard's text first; when that read gets no answer in its wait, the
            // Copy's art goes out as a `width`×1 bitmap with no text (a placed photo too large for
            // the SVG markup to go out as text). The paste then waits for the text read's answer.
            let paste_after_copy = |width: usize, fill: u8| {
                let (mut cb, release) = slow_owner(move |request| match request {
                    Request::Image => Answer::Image(Ok(arboard::ImageData { width, height: 1, bytes: Cow::Owned(vec![fill; width * 4]) })),
                    _ => Answer::failed(request, "none".into()),
                });
                assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
                let unanswered = cb.unanswered(&vectorcraft_engine::cmd::clipboard::PASTE_ORDER).expect("the text read is kept for the paste");
                let paste = std::thread::spawn(move || unanswered.paste(Some(&Ours::Image(2, 1)), &vectorcraft_engine::cmd::clipboard::PASTE_ORDER));
                drop(release);
                paste.join().unwrap().unwrap()
            };
            // The bitmap copied here: the paste takes the internal clipboard, not a picture of it.
            assert!(paste_after_copy(2, 0).is_none());
            // A bitmap is known by its size: another app's bitmap of the same size counts as the Copy.
            assert!(paste_after_copy(2, 0xff).is_none());
            // Another app's bitmap of another size is pasted.
            let pasted = paste_after_copy(3, 0).expect("the other app's bitmap is pasted");
            assert_eq!((pasted.mime, decode_png(&pasted.data).map(|i| i.dimensions())), (PNG, Some((3, 1))));
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_paste_after_an_unanswered_text_read_takes_copied_files_before_reading_the_bitmap() {
            let d = tempfile::Builder::new().prefix("vectorcraft-late-files-").tempdir().unwrap();
            let art = d.path().join("art.png");
            let mut png = vec![];
            image::RgbaImage::new(2, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            std::fs::write(&art, &png).unwrap();
            let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen = asked.clone();
            // The owner offers files and no text; a bitmap read would get no answer in its wait.
            let (mut cb, release) = slow_owner(move |request| {
                seen.lock().unwrap().push(request);
                match request {
                    Request::Files => Answer::Files(Ok(vec![art.clone()])),
                    _ => Answer::failed(request, "none".into()),
                }
            });
            assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
            let unanswered = cb.unanswered(&vectorcraft_engine::cmd::clipboard::PASTE_ORDER).expect("the text read is kept for the paste");
            let paste = std::thread::spawn(move || unanswered.paste(Some(&Ours::Image(2, 1)), &vectorcraft_engine::cmd::clipboard::PASTE_ORDER));
            drop(release);
            assert_eq!(paste.join().unwrap().unwrap().map(|f| (f.mime, f.data)), Some((PNG, png)));
            // The files were read before any bitmap read that could leave the worker busy.
            assert_eq!(*asked.lock().unwrap(), [Request::Text, Request::Text, Request::Files]);
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_paste_after_an_unanswered_files_read_reads_the_text_before_the_bitmap() {
            let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen = asked.clone();
            // The owner offers text and no files; a bitmap read would get no answer in its wait.
            let (mut cb, release) = slow_owner(move |request| {
                seen.lock().unwrap().push(request);
                match request {
                    Request::Files => Answer::Files(Ok(vec![])),
                    Request::Text => Answer::Text(Ok("copied elsewhere".into())),
                    Request::Image => Answer::failed(request, "none".into()),
                }
            });
            assert!(cb.read_waiting(Request::Files, Duration::ZERO).files().is_err());
            let unanswered = cb.unanswered(&vectorcraft_engine::cmd::clipboard::PASTE_ORDER).expect("the files read is kept for the paste");
            let paste = std::thread::spawn(move || unanswered.paste(Some(&Ours::Image(2, 1)), &vectorcraft_engine::cmd::clipboard::PASTE_ORDER));
            drop(release);
            assert_eq!(paste.join().unwrap().unwrap().map(|f| (f.mime, f.data)), Some((TEXT, b"copied elsewhere".to_vec())));
            // The text was read before the bitmap read that could leave the worker busy.
            assert_eq!(*asked.lock().unwrap(), [Request::Files, Request::Files, Request::Text, Request::Image]);
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_bitmap_checks_the_text_after_the_transfer() {
            const ADDRESS: &str = "https://example.com/cat.png";
            let paste = |ours: Option<&Ours>, after: Result<&'static str, String>| {
                let transferred = std::cell::Cell::new(false);
                let (mut cb, release) = slow_owner(move |request| match request {
                    Request::Text if transferred.get() => Answer::Text(after.clone().map(str::to_string)),
                    Request::Text => Answer::Text(Ok(ADDRESS.into())),
                    Request::Image => {
                        transferred.set(true);
                        Answer::Image(Ok(arboard::ImageData { width: 3, height: 1, bytes: Cow::Owned(vec![0; 12]) }))
                    }
                    Request::Files => Answer::Files(Ok(vec![])),
                });
                assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
                let mimes = &[TEXT, BITMAP];
                let mut late = cb.unanswered(mimes).expect("a retained text read");
                late.offers = |_| false;
                drop(release);
                late.paste(ours, mimes)
            };

            let matching_size = Ours::Image(3, 1);
            assert_eq!(paste(None, Ok(ADDRESS)).unwrap().expect("matching picture").mime, PNG);
            assert!(paste(Some(&matching_size), Ok(ADDRESS)).unwrap().is_none(), "verified text allows the local-copy fallback");
            for ours in [Some(&matching_size), None] {
                for after in [Ok("https://example.com/dog.png"), Ok(""), Err(arboard::Error::ContentNotAvailable.to_string())] {
                    assert_eq!(paste(ours, after).unwrap_err(), super::super::ClipboardReadError::OfferChanged.to_string());
                }
                assert_eq!(paste(ours, Err("the text transfer failed".into())).unwrap_err(), "the text transfer failed");
            }
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_bitmap_answer_does_not_predate_its_address() {
            const ADDRESS: &str = "https://example.com/new.png";
            for (ours, replaces_address) in [(None, true), (Some(Ours::Image(2, 1)), true), (Some(Ours::Image(3, 1)), true), (None, false)] {
                let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let seen = asked.clone();
                let (mut cb, release) = slow_owner(move |request| {
                    let mut seen = seen.lock().unwrap();
                    let read_text = seen.contains(&Request::Text);
                    seen.push(request);
                    match request {
                        Request::Text => Answer::Text(Ok(ADDRESS.into())),
                        Request::Image if read_text && !replaces_address => Answer::Image(Err("couldn't read the replacement bitmap".into())),
                        Request::Image => {
                            let width = if read_text { 3 } else { 2 };
                            Answer::Image(Ok(arboard::ImageData { width, height: 1, bytes: Cow::Owned(vec![0; width * 4]) }))
                        }
                        Request::Files => Answer::Files(Ok(vec![])),
                    }
                });
                assert!(cb.read_waiting(Request::Image, Duration::ZERO).image().is_err());
                let mimes = &[TEXT, BITMAP];
                let late = cb.unanswered(mimes).expect("a retained image read");
                drop(release);

                let pasted = late.paste(ours.as_ref(), mimes).unwrap();
                let requests = asked.lock().unwrap();
                if !replaces_address {
                    let text = pasted.expect("the address survives a failed replacement");
                    assert_eq!((text.mime, text.data.as_slice()), (TEXT, ADDRESS.as_bytes()));
                    assert_eq!(*requests, [Request::Image, Request::Image, Request::Files, Request::Text, Request::Image]);
                } else if matches!(ours, Some(Ours::Image(3, 1))) {
                    assert!(pasted.is_none(), "the local copy uses the internal clipboard");
                    assert_eq!(*requests, [Request::Image, Request::Image, Request::Files, Request::Text, Request::Image, Request::Text]);
                } else {
                    let picture = pasted.expect("the picture matching the address");
                    assert_eq!(decode_png(&picture.data).map(|i| i.dimensions()), Some((3, 1)));
                    assert_eq!(*requests, [Request::Image, Request::Image, Request::Files, Request::Text, Request::Image, Request::Text]);
                }
            }
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_bitmap_recovery_survives_a_stalled_file_or_text_transfer() {
            for stalled in [Request::Files, Request::Text] {
                for ours in [None, Some(Ours::Image(3, 1)), Some(Ours::Image(2, 1))] {
                    let (unblock, blocked) = std::sync::mpsc::channel::<()>();
                    let width = std::cell::Cell::new(1);
                    let (mut cb, release) = slow_owner(move |request| {
                        if request == stalled {
                            let _ = blocked.recv();
                        }
                        match request {
                            Request::Files => Answer::Files(Ok(vec![])),
                            Request::Text => Answer::Text(Ok(String::new())),
                            Request::Image => {
                                let width = width.replace(3);
                                Answer::Image(Ok(arboard::ImageData { width, height: 1, bytes: Cow::Owned(vec![0; width * 4]) }))
                            }
                        }
                    });
                    assert!(cb.read_waiting(Request::Image, Duration::ZERO).image().is_err());
                    let mimes = &[TEXT, BITMAP];
                    let late = cb.unanswered(mimes).expect("a retained image read");
                    drop(release);
                    super::super::loads::wait_for_answer(&late.answer, Duration::MAX).unwrap();
                    let wait = |request| if request == stalled { Duration::ZERO } else { Duration::MAX };
                    let pasted = late.paste_answered(ours.as_ref(), mimes, || None, wait);
                    drop(unblock);
                    if matches!(ours, Some(Ours::Image(3, 1))) {
                        assert!(pasted.unwrap().is_none(), "the local copy uses the internal clipboard");
                    } else {
                        let picture = pasted.unwrap().expect("the fresh bitmap is available during the stalled read");
                        assert_eq!(decode_png(&picture.data).map(|i| i.dimensions()), Some((3, 1)));
                    }
                }
            }
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_text_only_late_paste_skips_the_file_list() {
            for ours in [None, Some(Ours::Image(2, 1))] {
                let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let seen = asked.clone();
                let (mut cb, release) = slow_owner(move |request| {
                    seen.lock().unwrap().push(request);
                    match request {
                        Request::Text => Answer::Text(Ok("copied elsewhere".into())),
                        Request::Files => Answer::Files(Err("the file list could not be read".into())),
                        Request::Image => Answer::failed(request, "no bitmap".into()),
                    }
                });
                assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
                let late = Late::Arboard(cb.unanswered(&[TEXT]).expect("the text read is kept for the paste"));
                drop(release);
                let pasted = late.paste(ours.as_ref(), &[TEXT]).unwrap().expect("the text is pasted");
                assert_eq!((pasted.mime, pasted.data), (TEXT, b"copied elsewhere".to_vec()));
                assert!(!asked.lock().unwrap().contains(&Request::Files), "a text-only late paste does not ask for copied files");
            }
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
        #[test]
        fn a_late_answer_to_an_ownership_check_is_pasted_only_while_it_is_awaited() {
            // Text was copied here; the clipboard's owner answers the check with `text` late, and
            // has a 3×1 bitmap.
            let paste_after_check = |text: &'static str| {
                let (mut cb, release) = slow_owner(move |request| match request {
                    Request::Text => Answer::Text(Ok(text.into())),
                    Request::Image => Answer::Image(Ok(arboard::ImageData { width: 3, height: 1, bytes: Cow::Owned(vec![0; 12]) })),
                    Request::Files => Answer::Files(Ok(vec![])),
                });
                assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
                // A paste of a bitmap alone can't take a text read's answer: the read stays kept.
                assert!(cb.unanswered(&[BITMAP]).is_none());
                let unanswered = cb.unanswered(&vectorcraft_engine::cmd::clipboard::PASTE_ORDER).expect("the check's read is kept for the paste");
                let ours = Ours::Text("copied here".into());
                let paste = std::thread::spawn(move || unanswered.paste(Some(&ours), &vectorcraft_engine::cmd::clipboard::PASTE_ORDER));
                drop(release);
                paste.join().unwrap().unwrap()
            };
            let pasted = paste_after_check("copied elsewhere").expect("the other app's text is pasted");
            assert_eq!((pasted.mime, pasted.data), (TEXT, b"copied elsewhere".to_vec()));
            // Text that only names a picture goes with it: the picture is pasted, as at once.
            let pasted = paste_after_check("<img src=\"art.png\">").expect("the picture is pasted");
            assert_eq!((pasted.mime, decode_png(&pasted.data).map(|i| i.dimensions())), (PNG, Some((3, 1))));
            // The text copied here: the paste takes the internal clipboard.
            assert!(paste_after_check("copied here").is_none());

            // A paste's own file-list read that gets no answer: once it comes, the text is read.
            let (mut cb, release) = slow_owner(|request| match request {
                Request::Text => Answer::Text(Ok("late text".into())),
                _ => Answer::failed(request, "none".into()),
            });
            assert!(cb.read_waiting(Request::Files, Duration::ZERO).files().is_err());
            let unanswered = cb.unanswered(&[TEXT]).expect("the file-list read is kept for the paste");
            let paste = std::thread::spawn(move || unanswered.paste(None, &[TEXT]));
            drop(release);
            assert_eq!(paste.join().unwrap().unwrap().map(|f| f.data), Some(b"late text".to_vec()));

            // A paste of text alone pastes text that names a picture, not the picture.
            let (mut cb, release) = slow_owner(|request| match request {
                Request::Text => Answer::Text(Ok("<img src=\"art.png\">".into())),
                Request::Image => Answer::Image(Ok(arboard::ImageData { width: 3, height: 1, bytes: Cow::Owned(vec![0; 12]) })),
                Request::Files => Answer::Files(Ok(vec![])),
            });
            assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
            let unanswered = cb.unanswered(&[TEXT]).expect("the text read is kept for the paste");
            let paste = std::thread::spawn(move || unanswered.paste(None, &[TEXT]));
            drop(release);
            let pasted = paste.join().unwrap().unwrap().expect("the text is pasted");
            assert_eq!((pasted.mime, pasted.data), (TEXT, b"<img src=\"art.png\">".to_vec()));

            // The app that answers late may have lost the clipboard meanwhile: the paste reads it
            // again and takes the new owner's text.
            let texts_read = std::sync::atomic::AtomicUsize::new(0);
            let (mut cb, release) = slow_owner(move |request| match request {
                Request::Text if texts_read.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 => Answer::Text(Ok("old owner".into())),
                Request::Text => Answer::Text(Ok("new owner".into())),
                _ => Answer::failed(request, "none".into()),
            });
            assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
            let unanswered = cb.unanswered(&[TEXT]).expect("the text read is kept for the paste");
            let paste = std::thread::spawn(move || unanswered.paste(None, &[TEXT]));
            drop(release);
            assert_eq!(paste.join().unwrap().unwrap().map(|f| f.data), Some(b"new owner".to_vec()));

            // An answer that came before the paste may be old: it is dropped, not pasted.
            let (mut cb, release) = slow_owner(|request| Answer::failed(request, "not asked".into()));
            assert!(cb.read_waiting(Request::Text, Duration::ZERO).text().is_err());
            drop(release);
            while cb.reads.waiting() {
                std::thread::yield_now();
            }
            assert!(cb.unanswered(&[TEXT]).is_none());
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_paste_after_an_unanswered_core_protocol_text_read_waits_for_its_answer() {
            use std::sync::{Arc, Mutex};

            use super::super::wayland::{Reads, Seen};
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;

            /// Core protocol reads of a clipboard offering `types`, whose owner answers each read
            /// of a text type with `text` and of `image/png` with `png`, only once the sender
            /// returned is used or dropped. The reads wait for their answers with no limit.
            fn slow_owner(types: &[&str], text: &'static str, png: &'static [u8]) -> (Reads, Arc<Mutex<Seen>>, std::sync::mpsc::Sender<()>) {
                let (release, gate) = std::sync::mpsc::channel::<()>();
                let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |wire: String| {
                    let _ = gate.recv();
                    Ok(if wire == PNG { png.to_vec() } else { text.as_bytes().to_vec() })
                })
                .unwrap();
                let seen = Arc::new(Mutex::new(Seen::offering(types)));
                (Reads::new(loads, seen.clone()), seen, release)
            }
            // The clipboard's owner answers the check with `text` late; `copied_here` when the
            // clipboard holds the Copy made here meanwhile.
            let paste_after_check = |text: &'static str, copied_here: bool| {
                let (mut reads, seen, release) = slow_owner(&["text/plain;charset=utf-8", PNG], text, b"\x89PNG");
                // The check whether the clipboard still holds what was copied here gets no answer
                // in its wait (2 s on the UI thread, none here).
                assert!(reads.text(Duration::ZERO).is_err());
                // The paste's own read fails at once while the owner hasn't answered.
                assert!(reads.text(UNTIL_ANSWERED).is_err());
                // A paste of a bitmap alone can't take text: the read stays kept.
                assert!(reads.unanswered(&[BITMAP]).is_none());
                let late = Late::Wayland(reads.unanswered(&PASTE_ORDER).expect("the check's read is kept for the paste"));
                if copied_here {
                    let mut seen = seen.lock().unwrap();
                    seen.copy(vec!["text/plain;charset=utf-8", PNG]);
                    seen.selection(vec!["text/plain;charset=utf-8".into(), PNG.into()]);
                }
                let paste = std::thread::spawn(move || late.paste(None, &PASTE_ORDER));
                drop(release);
                paste.join().unwrap().unwrap()
            };
            let pasted = paste_after_check("copied elsewhere", false).expect("the other app's text is pasted");
            assert_eq!((pasted.mime, pasted.data), (TEXT, b"copied elsewhere".to_vec()));
            // Text that only names a picture goes with it: the picture is pasted, as at once.
            let pasted = paste_after_check("https://example.com/art.png", false).expect("the picture is pasted");
            assert_eq!((pasted.mime, pasted.data), (PNG, b"\x89PNG".to_vec()));
            // The Copy made here, by its data source: the paste takes the internal clipboard.
            assert!(paste_after_check("copied elsewhere", true).is_none());
            // Empty text is not pasted: the picture beside it is.
            assert_eq!(paste_after_check("", false).map(|f| f.mime), Some(PNG));

            // An answer that came before the paste may be old: it is dropped, not pasted.
            let (mut reads, _, release) = slow_owner(&["text/plain"], "old", b"");
            assert!(reads.text(Duration::ZERO).is_err());
            drop(release);
            while reads.waiting() {
                std::thread::yield_now();
            }
            assert!(reads.unanswered(&[TEXT]).is_none());

            // The app that answers late may have lost the clipboard meanwhile: the paste reads it
            // again and takes the new owner's text.
            let (release, gate) = std::sync::mpsc::channel::<()>();
            let mut texts_read = 0;
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |_: String| {
                let _ = gate.recv();
                texts_read += 1;
                Ok(if texts_read == 1 { "old owner" } else { "new owner" }.as_bytes().to_vec())
            })
            .unwrap();
            let mut reads = Reads::new(loads, Arc::new(Mutex::new(Seen::offering(&["UTF8_STRING"]))));
            assert!(reads.text(Duration::ZERO).is_err());
            let late = Late::Wayland(reads.unanswered(&[TEXT]).expect("the read is kept for the paste"));
            let paste = std::thread::spawn(move || late.paste(None, &[TEXT]));
            drop(release);
            assert_eq!(paste.join().unwrap().unwrap().map(|f| f.data), Some(b"new owner".to_vec()));
        }

        #[test]
        fn one_outage_is_logged_once_across_handles() {
            static LOGGED: AtomicBool = AtomicBool::new(false);
            let clock = Clock::new();
            let (mut ui, mut probe) = (Reopen::new(&LOGGED), Reopen::new(&LOGGED));
            assert!(probe.get(Asker::Probe, clock.now(), fail, name).is_none());
            assert!(LOGGED.load(Ordering::Relaxed));
            // The other handle's failure is the same outage: `swap` reports it already logged.
            assert!(ui.get(Asker::User, clock.now(), fail, name).is_none());
            assert!(LOGGED.load(Ordering::Relaxed));
            assert!(probe.opened().is_none() && ui.opened().is_none());
        }
    }
}

#[cfg(target_os = "linux")]
mod data_control;
// On the BSDs only Paste's type query ([`x11::Reader`]) is used.
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd", target_os = "openbsd"))]
mod x11;

/// The compositor's clipboard through the core data-device protocol (`wl_data_device`), on the
/// window's own Wayland connection: what Copy and Paste use where the compositor lacks the
/// data-control protocol arboard needs (GNOME) and there is no X11 to fall back on (the Flatpak on
/// a Wayland session). A Copy offers its SVG as `image/svg+xml`, its PDF as `application/pdf`, its
/// PNG as `image/png` and its text under each of [`TEXT_TYPES`]; Paste reads the files a file manager
/// copied ([`FILE_LISTS`]), then the clipboard's SVG, PDF, text and PNG, and the paste check looks at
/// the types offered without reading any data. The protocol gives the clipboard to the window with the
/// keyboard focus only. A worker thread handles the protocol's events and starts a thread for each
/// paste of a Copy's data by another app ([`MAX_SENDS`] at once). Reads run on another worker and
/// take [`MAX_BYTES`] at most; text waits [`LOAD_WAIT`] at most, file lists, SVG, PDF and PNG as long as
/// a paste's bitmap from arboard. A read that gets no answer in its wait is kept for
/// a paste to wait for off the UI thread, as arboard's are. A read or send whose pipe moves no data
/// for [`IDLE_WAIT`] fails and closes the pipe, which frees its worker or thread.
#[cfg(target_os = "linux")]
mod wayland {
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::{AsFd, BorrowedFd};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, Instant};

    use super::ClipboardRead;
    use rustix::event::{PollFd, PollFlags, Timespec};
    use vectorcraft_engine::cmd::clipboard::names_a_picture;
    use wayland_client::backend::ObjectData;
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_callback::{self, WlCallback};
    use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
    use wayland_client::protocol::wl_data_device_manager::{self, WlDataDeviceManager};
    use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
    use wayland_client::protocol::wl_data_source::{self, WlDataSource};
    use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
    use wayland_client::protocol::wl_pointer::{self, WlPointer};
    use wayland_client::protocol::wl_registry::{self, WlRegistry};
    use wayland_client::protocol::wl_seat::{self, WlSeat};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

    use super::loads::{Asker, GONE, LOAD_WAIT, Loads, UnansweredSlot, Waits, left, lock, wait_for_answer};
    use super::{BITMAP, FILE_LIST, Flavour, MAX_BYTES, PDF, PNG, PathBuf, SVG, TEXT, copied_file, gnome_copied_paths, takes_files, uri_list_paths};

    /// The types text is offered under and read from, best first: `text/plain;charset=utf-8` (GTK
    /// and Qt apps), `UTF8_STRING` (X11 apps through XWayland) and `text/plain`.
    const TEXT_TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
    /// What reads the files a file list names.
    type PathsOf = fn(&[u8]) -> Vec<PathBuf>;
    /// The types files copied in a file manager are offered under, each with what reads its files,
    /// best first: `text/uri-list` (RFC 2483), and GNOME Files' own list, read only when the first
    /// names no file.
    const FILE_LISTS: [(&str, PathsOf); 2] = [(FILE_LIST, uri_list_paths), ("x-special/gnome-copied-files", gnome_copied_paths)];
    /// The most pastes of a Copy's data that are sent at once; a paste beyond them gets nothing.
    const MAX_SENDS: usize = 8;
    /// The most types of an offer that are kept (untrusted data).
    const MAX_TYPES: usize = 256;
    /// How long a read or send waits for the other app to move a byte through the pipe before it
    /// fails, VectorCraft's own limit; the wait starts again after each byte moved.
    const IDLE_WAIT: Duration = LOAD_WAIT;
    /// The most bytes a read takes from the pipe at a time.
    const CHUNK: usize = 64 << 10;

    /// What a read gives: the bytes, or why there are none.
    type Got = Result<Vec<u8>, String>;

    /// The types a Copy of `flavours` offers, each with its data: SVG as `image/svg+xml`, PDF as
    /// `application/pdf`, PNG as `image/png` and text under each of [`TEXT_TYPES`]. Flavours with no
    /// data and other flavours are not offered.
    pub(super) fn copy_types(flavours: &[Flavour]) -> Vec<(&'static str, Arc<[u8]>)> {
        let mut out: Vec<(&'static str, Arc<[u8]>)> = vec![];
        for f in flavours.iter().filter(|f| !f.data.is_empty()) {
            let types: &[&'static str] = match f.mime {
                SVG => &[SVG],
                PDF => &[PDF],
                PNG => &[PNG],
                TEXT => &TEXT_TYPES,
                _ => &[],
            };
            let data: Arc<[u8]> = f.data.as_slice().into();
            for &t in types {
                if !out.iter().any(|(o, _)| *o == t) {
                    out.push((t, data.clone()));
                }
            }
        }
        out
    }

    /// The type among `offered` that a read of `mime` asks for, in any letter case: SVG as
    /// `image/svg+xml`, PDF as `application/pdf`, text as the first of [`TEXT_TYPES`] offered, a
    /// bitmap as `image/png`, or a file list as the first of [`FILE_LISTS`] offered.
    pub(super) fn wire_type<'a>(mime: &str, offered: &'a [String]) -> Option<&'a str> {
        let wanted: &[&str] = match mime {
            SVG => &[SVG],
            PDF => &[PDF],
            TEXT => &TEXT_TYPES,
            BITMAP | PNG => &[PNG],
            FILE_LIST => return file_list_type(offered),
            _ => &[],
        };
        wanted.iter().find_map(|w| offered.iter().find(|o| o.eq_ignore_ascii_case(w))).map(String::as_str)
    }

    /// The flavour a read of `mime` makes of `data`: SVG as it is, a bitmap as PNG, text with its
    /// line ends as `\n`. None when `data` is empty.
    fn flavour(mime: &'static str, data: Vec<u8>) -> Option<Flavour> {
        if data.is_empty() {
            return None;
        }
        Some(match mime {
            TEXT => Flavour { mime: TEXT, data: String::from_utf8_lossy(&data).replace("\r\n", "\n").replace('\r', "\n").into_bytes() },
            BITMAP | PNG => Flavour { mime: PNG, data },
            _ => Flavour { mime, data },
        })
    }

    /// What a paste of one of `mimes` takes from a clipboard offering `offered`, `read` reading the
    /// offer's type for each one tried: the first of `mimes` offered with data, except that text
    /// that is blank or only names a picture gives way to the PNG when `mimes` has a bitmap
    /// (`adopt_system_clipboard_or_defer` in `vectorcraft-ui-egui`).
    fn pick(offered: &[String], mimes: &[&'static str], read: impl FnMut(&str) -> Option<Vec<u8>>) -> Result<Option<Flavour>, String> {
        pick_with(offered, mimes, read, false)
    }

    /// [`pick`] that, with `string`, reads text an X11 owner offers only as `STRING` at the
    /// text's place in `mimes` ([`string_text`]).
    fn pick_with(
        offered: &[String],
        mimes: &[&'static str],
        mut read: impl FnMut(&str) -> Option<Vec<u8>>,
        string: bool,
    ) -> Result<Option<Flavour>, String> {
        // None when the type is not offered or its transfer fails; Some(None) when the data is empty.
        let mut take = |mime: &'static str| match wire_type(mime, offered) {
            Some(wire) => read(wire).map(|data| flavour(mime, data)),
            None if string && mime == TEXT => string_text(offered, &mut read),
            None => None,
        };
        let Some(first) = mimes.iter().find_map(|&m| take(m).flatten()) else { return Ok(None) };
        if first.mime == TEXT && mimes.contains(&BITMAP) {
            let text = String::from_utf8_lossy(&first.data);
            if (text.trim().is_empty() || names_a_picture(&text))
                && let Some(picture) = take(BITMAP).flatten()
            {
                let now = take(TEXT).ok_or(super::TEXT_VERIFICATION_FAILED)?;
                if now.is_none_or(|now| now.data != first.data) {
                    return Err(super::ClipboardReadError::OfferChanged.to_string());
                }
                return Ok(Some(picture));
            }
        }
        Ok(Some(first))
    }

    /// The first type among `offered` that lists copied files ([`FILE_LISTS`]), in any letter case.
    fn file_list_type(offered: &[String]) -> Option<&str> {
        FILE_LISTS.iter().find_map(|(list, _)| offered.iter().find(|o| o.eq_ignore_ascii_case(list))).map(String::as_str)
    }

    /// The first file a file manager copied that pastes as one of `mimes` ([`copied_file`]), from
    /// the first of [`FILE_LISTS`] among `offered` that names a file, `read` reading each list.
    fn copied(offered: &[String], mimes: &[&'static str], mut read: impl FnMut(&str) -> Option<Vec<u8>>) -> Option<Flavour> {
        if !takes_files(mimes) {
            return None;
        }
        let paths = FILE_LISTS.iter().find_map(|(list, paths_of)| {
            let wire = offered.iter().find(|o| o.eq_ignore_ascii_case(list))?;
            Some(paths_of(&read(wire)?)).filter(|paths| !paths.is_empty())
        })?;
        copied_file(paths, mimes)
    }

    /// What a paste of one of `mimes` takes: the first copied file that is art ([`copied`]), else
    /// what [`pick`] takes.
    pub(super) fn pick_pasted(
        offered: &[String],
        mimes: &[&'static str],
        mut read: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Option<Flavour>, String> {
        match copied(offered, mimes, &mut read) {
            Some(file) => Ok(Some(file)),
            None => pick(offered, mimes, read),
        }
    }

    /// [`pick_pasted`] for an X11 owner: text it offers only as `STRING` is read at the text's
    /// place in `mimes` ([`string_text`]).
    pub(super) fn pick_pasted_x11(
        offered: &[String],
        mimes: &[&'static str],
        mut read: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Option<Flavour>, String> {
        match copied(offered, mimes, &mut read) {
            Some(file) => Ok(Some(file)),
            None => pick_with(offered, mimes, read, true),
        }
    }

    /// What `pick` takes, `read` reading each type it tries: an error, the first read that
    /// failed, when it takes nothing and a read failed, since the clipboard offered that type.
    /// An SVG, PDF or PNG that comes empty counts as a read that failed. Text or a file list that
    /// pastes nothing (empty, or naming no file that is art) leaves the others to be tried.
    /// When `seen` shows a local Copy, ordinary transfer failures allow an internal paste.
    /// Verification errors from `pick` always stop the paste.
    pub(super) fn picked_or_failed(
        pick: impl FnOnce(&mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Result<Option<Flavour>, String>,
        mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
        seen: Option<&Mutex<Seen>>,
    ) -> Result<Option<Flavour>, String> {
        let mut failed = None;
        let picked = pick(&mut |wire: &str| match read(wire) {
            Ok(data) if data.is_empty() && [SVG, PDF, PNG].iter().any(|t| wire.eq_ignore_ascii_case(t)) => {
                failed.get_or_insert_with(|| format!("the clipboard's {wire} is empty"));
                None
            }
            Ok(data) => Some(data),
            Err(why) => {
                failed.get_or_insert(why);
                None
            }
        })?;
        match (picked, failed) {
            (Some(f), _) => Ok(Some(f)),
            (None, Some(why)) if !seen.is_some_and(|seen| lock(seen).ours) => Err(why),
            (None, _) => Ok(None),
        }
    }

    /// The text of an X11 owner's `STRING` offer: its bytes read as ISO Latin-1, as arboard reads
    /// them, with line ends as `\n`. None when `offered` has no `STRING` or its read fails, and
    /// Some(None) when its data is empty.
    fn string_text(offered: &[String], read: &mut impl FnMut(&str) -> Option<Vec<u8>>) -> Option<Option<Flavour>> {
        let wire = offered.iter().find(|o| o.as_str() == "STRING")?;
        let text: String = read(wire)?.into_iter().map(char::from).collect();
        Some(flavour(TEXT, text.into_bytes()))
    }

    /// The time `idle` from now; None when that is past the clock's range (no limit).
    fn idle_until(idle: Duration) -> Option<Instant> {
        Instant::now().checked_add(idle)
    }

    /// Makes `fd` nonblocking, its other flags kept.
    fn nonblocking(fd: BorrowedFd<'_>) -> std::io::Result<()> {
        let flags = rustix::fs::fcntl_getfl(fd)?;
        rustix::fs::fcntl_setfl(fd, flags | rustix::fs::OFlags::NONBLOCK)?;
        Ok(())
    }

    /// Waits until `fd` is ready for `events`, closed or failed (true), or `until` passes (false);
    /// None waits without a limit. A wait a signal cuts short goes on until `until`.
    fn ready(fd: BorrowedFd<'_>, events: PollFlags, until: Option<Instant>) -> std::io::Result<bool> {
        loop {
            let left = until.map(|t| t.saturating_duration_since(Instant::now()));
            let timeout = left.and_then(|d| Timespec::try_from(d).ok());
            let mut fds = [PollFd::new(&fd, events)];
            match rustix::event::poll(&mut fds, timeout.as_ref()) {
                Ok(n) => return Ok(n > 0),
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// `from` read to its end, `cap` bytes at most: more is an error, as is a failed read and a
    /// pipe that is left open with no byte coming for `idle`. A read that fails gives none of the
    /// bytes it took, and closes `from`.
    pub(super) fn read_capped(from: impl Read + AsFd, cap: usize, idle: Duration) -> Got {
        read_capped_until(from, cap, idle, None)
    }

    /// [`read_capped`] that also fails when the data has not all come by `end`; `None` sets no
    /// such limit.
    pub(super) fn read_capped_until(mut from: impl Read + AsFd, cap: usize, idle: Duration, end: Option<Instant>) -> Got {
        let failed = |e: std::io::Error| format!("couldn't read the clipboard's data: {e}");
        nonblocking(from.as_fd()).map_err(failed)?;
        let (mut data, mut chunk) = (vec![], vec![0u8; CHUNK]);
        let next_until = || match (idle_until(idle), end) {
            (Some(idle), Some(end)) => Some(idle.min(end)),
            (idle, end) => idle.or(end),
        };
        let mut until = next_until();
        loop {
            match from.read(&mut chunk) {
                Ok(0) => return Ok(data),
                Ok(n) => {
                    let got = chunk.get(..n).ok_or_else(|| failed(ErrorKind::InvalidData.into()))?;
                    if data.len() + got.len() > cap {
                        return Err(format!("the clipboard's data is larger than {} MiB", cap >> 20));
                    }
                    data.extend_from_slice(got);
                    until = next_until();
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if !ready(from.as_fd(), PollFlags::IN, until).map_err(failed)? {
                        return Err("the app that copied stopped sending the clipboard's data".to_string());
                    }
                }
                Err(e) => return Err(failed(e)),
            }
        }
    }

    /// `data` written to `to`: an error when the app that pastes closes its end (the process
    /// ignores `SIGPIPE`) or takes no byte for `idle`.
    fn send(mut to: impl Write + AsFd, data: &[u8], idle: Duration) -> std::io::Result<()> {
        nonblocking(to.as_fd())?;
        let (mut sent, mut until) = (0, idle_until(idle));
        while let Some(rest) = data.get(sent..).filter(|rest| !rest.is_empty()) {
            match to.write(rest) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => {
                    sent += n;
                    until = idle_until(idle);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if !ready(to.as_fd(), PollFlags::OUT, until)? {
                        return Err(ErrorKind::TimedOut.into());
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// The threads that send a Copy's data to the apps that paste it, counted.
    #[derive(Clone)]
    struct Sends {
        running: Arc<AtomicUsize>,
        /// How long a send waits for the app that pastes to take a byte.
        idle: Duration,
    }

    impl Default for Sends {
        fn default() -> Self {
            Self { running: Arc::default(), idle: IDLE_WAIT }
        }
    }

    impl Sends {
        /// `data` written to `to` on a thread of its own ([`send`]), which then closes `to`; an app
        /// that closes its end early or takes no byte for the send's idle wait ends the write.
        /// While [`MAX_SENDS`] are being written `to` is closed at once with nothing written → false.
        fn start(&self, to: impl Write + AsFd + Send + 'static, data: Arc<[u8]>) -> bool {
            if self.running.fetch_add(1, Ordering::SeqCst) >= MAX_SENDS {
                self.running.fetch_sub(1, Ordering::SeqCst);
                return false;
            }
            let (count, idle) = (self.running.clone(), self.idle);
            let work = move || {
                if let Err(e) = send(to, &data, idle) {
                    log::debug!("clipboard: sending data to a paste target failed: {:?}", e.kind());
                }
                count.fetch_sub(1, Ordering::SeqCst);
            };
            if let Err(e) = std::thread::Builder::new().name("wayland-clipboard-send".into()).spawn(work) {
                log::warn!("clipboard: couldn't start the wayland-clipboard-send worker: {e}");
                self.running.fetch_sub(1, Ordering::SeqCst);
                return false;
            }
            true
        }

        /// How many are being written.
        #[cfg(test)]
        fn running(&self) -> usize {
            self.running.load(Ordering::SeqCst)
        }
    }

    /// What the protocol worker has seen of the clipboard.
    #[derive(Default)]
    pub(super) struct Seen {
        /// The types of the clipboard's offer, none when it is empty.
        offered: Vec<String>,
        /// The types of this connection's last Copy, until its data source is canceled.
        copied: Option<Vec<&'static str>>,
        /// Whether the clipboard holds that Copy.
        ours: bool,
    }

    impl Seen {
        /// A clipboard offering `types`, copied elsewhere.
        #[cfg(test)]
        pub(super) fn offering(types: &[&str]) -> Self {
            Self { offered: types.iter().map(|t| t.to_string()).collect(), ..Self::default() }
        }

        /// A Copy of `types` (none: the clipboard emptied) was given the clipboard.
        pub(super) fn copy(&mut self, types: Vec<&'static str>) {
            self.ours = !types.is_empty();
            self.copied = Some(types).filter(|t| !t.is_empty());
        }

        /// The clipboard's offer has `offered` now. It holds the last Copy while that Copy's data
        /// source is not canceled and the offer has the Copy's types, no more and no fewer, as the
        /// compositor offers a source's types. An offer made before the Copy and handled after it
        /// makes the Copy not ours until the Copy's own offer comes.
        pub(super) fn selection(&mut self, offered: Vec<String>) {
            self.ours = self.copied.as_ref().is_some_and(|c| c.len() == offered.len() && c.iter().all(|t| offered.iter().any(|o| o == t)));
            self.offered = offered;
        }

        /// The last Copy's data source was canceled: another app holds the clipboard.
        pub(super) fn cancelled(&mut self) {
            self.copied = None;
            self.ours = false;
        }
    }

    /// Reads of the clipboard's offer on a worker, and the last one that got no answer in its wait.
    pub(super) struct Reads {
        /// Each request is the offer's type to read.
        loads: Loads<String, Got>,
        seen: Arc<Mutex<Seen>>,
        /// The last text read that got no answer in its wait, until a paste takes it or the next
        /// read is sent.
        unanswered: Arc<Mutex<UnansweredSlot<Unanswered>>>,
    }

    /// A text read that got no answer in its wait.
    pub(super) struct Unanswered {
        answer: mpsc::Receiver<Got>,
        sent: Instant,
        /// The read generation at send time.
        generation: u64,
        /// The worker, for the reads made once the answer comes.
        reads: Asker<String, Got>,
        seen: Arc<Mutex<Seen>>,
        /// How long the worker's reads wait.
        waits: Waits,
        /// Where a text read made once the answer comes is kept for the next paste when it gets no
        /// answer in its wait ([`Reads::unanswered`]).
        kept_in: std::sync::Weak<Mutex<UnansweredSlot<Unanswered>>>,
    }

    impl Unanswered {
        /// This read's answer, waiting `wait` at most. A read with no answer in that time is kept
        /// in `unanswered` for the next paste if it is still current.
        fn wait(self, wait: Duration, unanswered: &Mutex<UnansweredSlot<Self>>) -> Got {
            wait_for_answer(&self.answer, wait).inspect_err(|why| {
                if why != GONE {
                    let (sent, generation) = (self.sent, self.generation);
                    lock(unanswered).keep(self, sent, generation, |read| read.sent);
                }
            })?
        }

        /// What a paste of one of `mimes` takes once this read's answer comes, waiting for it until
        /// `waits.image` after the read was sent: the clipboard read again as [`pick_pasted`] reads
        /// it, each read waiting as long, `waits.load` ([`LOAD_WAIT`]) at least, since the app that
        /// answers late may have lost the clipboard meanwhile. An error when the answer doesn't
        /// come: the app that copied never sent its data; and when nothing is pasted and one of
        /// those reads fails ([`picked_or_failed`]). A local Copy can take the place of
        /// an ordinary transfer failure. An offer that fails verification still stops the paste.
        /// A text read with no answer in its wait is kept for the next paste.
        pub(super) fn paste(self, mimes: &[&'static str]) -> Result<Option<Flavour>, String> {
            let left = |now: Instant| left(self.sent, self.waits.image, now);
            let _late = wait_for_answer(&self.answer, left(Instant::now()))?;
            self.paste_answered(mimes, |_| self.waits.load.max(left(Instant::now())))
        }

        /// [`Self::paste`] once the answer has come, each read of a type waiting as `wait` says.
        fn paste_answered(&self, mimes: &[&'static str], wait: impl Fn(&str) -> Duration) -> Result<Option<Flavour>, String> {
            let offered = {
                let seen = lock(&self.seen);
                if seen.ours {
                    return Ok(None);
                }
                seen.offered.clone()
            };
            let text = wire_type(TEXT, &offered);
            picked_or_failed(|read| pick_pasted(&offered, mimes, read), |wire| self.read(wire, text == Some(wire), wait(wire)), Some(&self.seen))
        }

        /// The offer's `wire` read on the worker, waiting `wait` at most. A read of the offer's
        /// text with no answer in that time is kept for the next paste, as
        /// [`Reads::observe_text`] keeps its read.
        fn read(&self, wire: &str, is_text: bool, wait: Duration) -> Got {
            let Some(slot) = self.kept_in.upgrade().filter(|_| is_text) else {
                return wait_for_answer(&self.reads.ask(wire.to_string())?, wait)?;
            };
            // Kept only while no Copy has invalidated the read this paste waited for.
            let (answer, sent, _) = lock(&slot).ask(|| self.reads.ask(wire.to_string()))?;
            let read = Unanswered {
                answer,
                sent,
                generation: self.generation,
                reads: self.reads.clone(),
                seen: self.seen.clone(),
                waits: self.waits,
                kept_in: self.kept_in.clone(),
            };
            read.wait(wait, &slot)
        }
    }

    impl Reads {
        pub(super) fn new(loads: Loads<String, Got>, seen: Arc<Mutex<Seen>>) -> Self {
            Self { loads, seen, unanswered: Arc::default() }
        }

        /// The offer's type for `mime`, when it has one.
        fn wire(&self, mime: &str) -> Option<String> {
            wire_type(mime, &lock(&self.seen).offered).map(str::to_string)
        }

        /// A read of `wire` sent to the worker. A read sent means the one kept unanswered has
        /// been answered, and its answer is dropped.
        fn ask(&mut self, wire: String) -> Result<(mpsc::Receiver<Got>, Instant, u64), String> {
            lock(&self.unanswered).ask(|| self.loads.ask(wire))
        }

        /// The text, waiting `wait` at most; empty when the clipboard has none. A read that gets no
        /// answer in that time is kept ([`Self::unanswered`]) for a paste to wait for off the UI
        /// thread; a read sent means the one kept has been answered, and its answer is dropped.
        pub(super) fn text(&mut self, wait: Duration) -> Result<String, String> {
            let Some(wire) = self.wire(TEXT) else { return Ok(String::new()) };
            let (answer, sent, generation) = self.ask(wire)?;
            let read = Unanswered {
                answer,
                sent,
                generation,
                reads: self.loads.asker(),
                seen: self.seen.clone(),
                waits: self.loads.waits(),
                kept_in: Arc::downgrade(&self.unanswered),
            };
            let data = read.wait(wait, &self.unanswered)?;
            Ok(flavour(TEXT, data).map(|f| String::from_utf8_lossy(&f.data).into_owned()).unwrap_or_default())
        }

        /// Text from the current offer, read once a pending bitmap read has finished. A read
        /// with no answer in its wait is kept for the next paste ([`Self::unanswered`]).
        fn observe_text(&self) -> super::portable::TextObservation {
            self.observe_text_with_wait(std::convert::identity)
        }

        /// Verifies text with a wait duration selected after sending the read.
        fn observe_text_with_wait(&self, wait: impl FnOnce(Duration) -> Duration + Send + 'static) -> super::portable::TextObservation {
            let (reads, seen, waits, unanswered) = (self.loads.asker(), self.seen.clone(), self.loads.waits(), self.unanswered.clone());
            Box::new(move || {
                let wire = wire_type(TEXT, &lock(&seen).offered).map(str::to_string);
                let Some(wire) = wire else { return Err(super::ClipboardReadError::OfferChanged) };
                let (answer, sent, generation) = lock(&unanswered).ask(|| reads.ask(wire))?;
                let kept_in = Arc::downgrade(&unanswered);
                let read = Unanswered { answer, sent, generation, reads, seen, waits, kept_in };
                let data = read.wait(wait(waits.load), &unanswered)?;
                Ok(flavour(TEXT, data).map(|f| f.data).unwrap_or_default())
            })
        }

        /// What a paste of one of `mimes` reads: the files a file manager copied, else the first of
        /// `mimes` the clipboard offers. A file list is asked for here and read, with the files,
        /// by the work that comes back, which pastes the first file that is art ([`copied`]) and
        /// else reads `mimes` as [`pick`] does, an error when nothing is pasted and one of its
        /// reads fails ([`picked_or_failed`]). Text is read here, `waits.load` ([`LOAD_WAIT`]) at
        /// most, and pasted unless it is empty; SVG, PDF and PNG are asked for here and waited for,
        /// `waits.image` at most, by the work that comes back. When that read fails or is empty,
        /// the work reads the rest of `mimes` as [`pick`] does. Each read the work makes after the
        /// first waits until `waits.image` after the first was sent, `waits.load` at least. If no
        /// format can be read or scheduled, return the first read failure, if any.
        pub(super) fn read(&mut self, mimes: &[&'static str]) -> Result<Option<ClipboardRead>, String> {
            let Waits { load, image: wait } = self.loads.waits();
            if takes_files(mimes) {
                let offered = lock(&self.seen).offered.clone();
                if let Some(list) = file_list_type(&offered).map(str::to_string) {
                    let (answer, sent, _) = self.ask(list.clone())?;
                    let (reads, seen, mimes) = (self.loads.asker(), self.seen.clone(), mimes.to_vec());
                    return Ok(Some(ClipboardRead::Later(Box::new(move || {
                        let left = || load.max(left(sent, wait, Instant::now()));
                        // The list asked for here is read from its answer, every other type anew.
                        let mut first = Some((list, answer));
                        picked_or_failed(
                            |read| pick_pasted(&offered, &mimes, read),
                            |wire| {
                                let answer = match first.take_if(|(list, _)| list.as_str() == wire) {
                                    Some((_, answer)) => answer,
                                    None => reads.ask(wire.to_string())?,
                                };
                                wait_for_answer(&answer, left())?
                            },
                            Some(&seen),
                        )
                    }))));
                }
            }
            super::first_read(mimes.iter().copied().enumerate(), |(i, mime)| {
                let Some(wire) = self.wire(mime) else { return Ok(None) };
                if mime == TEXT {
                    let text = self.text(load)?;
                    return Ok((!text.is_empty()).then(|| ClipboardRead::Now(Flavour { mime: TEXT, data: text.into_bytes() })));
                }
                let (answer, sent, _) = self.ask(wire)?;
                let (reads, seen, rest) = (self.loads.asker(), self.seen.clone(), mimes.get(i + 1..).unwrap_or_default().to_vec());
                Ok(Some(ClipboardRead::Later(Box::new(move || {
                    if let Some(f) = wait_for_answer(&answer, wait).ok().and_then(Result::ok).and_then(|data| flavour(mime, data)) {
                        return Ok(Some(f));
                    }
                    let offered = lock(&seen).offered.clone();
                    let left = || load.max(left(sent, wait, Instant::now()));
                    // The clipboard offered `mime`: when neither it nor the rest of `mimes` can be
                    // read, it can't be read, unless the clipboard holds this connection's Copy by now.
                    match pick(&offered, &rest, |wire| wait_for_answer(&reads.ask(wire.to_string()).ok()?, left()).ok()?.ok())? {
                        Some(f) => Ok(Some(f)),
                        None if lock(&seen).ours => Ok(None),
                        None => Err(format!("the clipboard's {mime} can't be read")),
                    }
                }))))
            })
        }

        /// Whether the clipboard offers one of `mimes`, or files a file manager copied when a paste
        /// of `mimes` can take a file; nothing is read.
        pub(super) fn has(&self, mimes: &[&'static str]) -> bool {
            let seen = lock(&self.seen);
            (takes_files(mimes) && file_list_type(&seen.offered).is_some()) || mimes.iter().any(|m| wire_type(m, &seen.offered).is_some())
        }

        /// The text read that got no answer in its wait, while its answer has still not come and a
        /// paste of one of `mimes` can take text. Once it has come the answer may be old, and it is
        /// dropped: a new read is made.
        pub(super) fn unanswered(&mut self, mimes: &[&'static str]) -> Option<Unanswered> {
            let unanswered = lock(&self.unanswered).kept.take_if(|_| mimes.contains(&TEXT))?;
            (self.loads.waiting() && matches!(unanswered.answer.try_recv(), Err(mpsc::TryRecvError::Empty))).then_some(unanswered)
        }

        /// Invalidates reads from before a successful copy.
        pub(super) fn forget_unanswered(&mut self) {
            lock(&self.unanswered).forget();
        }

        /// Whether a read sent is still unanswered.
        #[cfg(test)]
        pub(super) fn waiting(&self) -> bool {
            self.loads.waiting()
        }
    }

    /// The protocol objects of a [`DataClipboard`], kept up to date by its worker.
    #[derive(Default)]
    struct Objects {
        device: Option<WlDataDevice>,
        keyboard: Option<WlKeyboard>,
        pointer: Option<WlPointer>,
        /// The serial of the last key press, click or keyboard focus, which a Copy takes the
        /// clipboard with.
        serial: Option<u32>,
        /// The clipboard's offer.
        selection: Option<WlDataOffer>,
        /// The offer of a drag over the window.
        drag: Option<WlDataOffer>,
        /// The last Copy's data source.
        source: Option<WlDataSource>,
    }

    /// An offer's types, as its events give them.
    #[derive(Default)]
    struct OfferData(Mutex<Vec<String>>);

    /// A Copy's types with their data.
    struct SourceData(Vec<(&'static str, Arc<[u8]>)>);

    /// What the protocol worker's event handlers change.
    struct State {
        objects: Arc<Mutex<Objects>>,
        seen: Arc<Mutex<Seen>>,
        sends: Sends,
    }

    impl State {
        /// Lets go of every object, once the clipboard is dropped.
        fn close(&mut self, seat: &WlSeat) {
            let mut o = lock(&self.objects);
            for offer in [o.selection.take(), o.drag.take()].into_iter().flatten() {
                offer.destroy();
            }
            if let Some(source) = o.source.take() {
                source.destroy();
            }
            if let Some(device) = o.device.take().filter(|d| d.version() >= 2) {
                device.release();
            }
            if let Some(keyboard) = o.keyboard.take().filter(|k| k.version() >= 3) {
                keyboard.release();
            }
            if let Some(pointer) = o.pointer.take().filter(|p| p.version() >= 3) {
                pointer.release();
            }
            if seat.version() >= 5 {
                seat.release();
            }
        }
    }

    impl Dispatch<WlRegistry, GlobalListContents> for State {
        fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<WlCallback, ()> for State {
        fn event(_: &mut Self, _: &WlCallback, _: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<WlDataDeviceManager, ()> for State {
        fn event(_: &mut Self, _: &WlDataDeviceManager, _: wl_data_device_manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<WlSeat, ()> for State {
        fn event(state: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
            let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event else { return };
            let mut o = lock(&state.objects);
            if !caps.contains(wl_seat::Capability::Keyboard) {
                if let Some(keyboard) = o.keyboard.take().filter(|k| k.version() >= 3) {
                    keyboard.release();
                }
            } else if o.keyboard.is_none() {
                o.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if !caps.contains(wl_seat::Capability::Pointer) {
                if let Some(pointer) = o.pointer.take().filter(|p| p.version() >= 3) {
                    pointer.release();
                }
            } else if o.pointer.is_none() {
                o.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }

    /// The serial a Copy takes the clipboard with after the keyboard event `event`, `serial` before
    /// it: a key or the keyboard focus coming in sets it, the focus leaving clears it, and other
    /// events leave it. A modifier change's serial is not an input event's, and the release of Ctrl
    /// after Ctrl+C comes before the Copy's data is ready.
    fn keyboard_serial(event: &wl_keyboard::Event, serial: Option<u32>) -> Option<u32> {
        match event {
            wl_keyboard::Event::Enter { serial, .. } | wl_keyboard::Event::Key { serial, .. } => Some(*serial),
            wl_keyboard::Event::Leave { .. } => None,
            _ => serial,
        }
    }

    impl Dispatch<WlKeyboard, ()> for State {
        fn event(state: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            let mut o = lock(&state.objects);
            o.serial = keyboard_serial(&event, o.serial);
        }
    }

    impl Dispatch<WlPointer, ()> for State {
        fn event(state: &mut Self, _: &WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let wl_pointer::Event::Button { serial, .. } = event {
                lock(&state.objects).serial = Some(serial);
            }
        }
    }

    impl Dispatch<WlDataDevice, ()> for State {
        fn event(state: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            let mut o = lock(&state.objects);
            match event {
                wl_data_device::Event::Selection { id } => {
                    let mut offered = id.as_ref().and_then(|offer| offer.data::<OfferData>()).map(|d| lock(&d.0).clone()).unwrap_or_default();
                    offered.dedup();
                    if let Some(old) = std::mem::replace(&mut o.selection, id) {
                        old.destroy();
                    }
                    lock(&state.seen).selection(offered);
                }
                wl_data_device::Event::Enter { id, .. } => {
                    if let Some(old) = std::mem::replace(&mut o.drag, id) {
                        old.destroy();
                    }
                }
                wl_data_device::Event::Leave | wl_data_device::Event::Drop => {
                    if let Some(old) = o.drag.take() {
                        old.destroy();
                    }
                }
                _ => {}
            }
        }

        /// The one event of a data device that makes an object is `data_offer`.
        fn event_created_child(_: u16, qh: &QueueHandle<Self>) -> Arc<dyn ObjectData> {
            qh.make_data::<WlDataOffer, _>(OfferData::default())
        }
    }

    impl Dispatch<WlDataOffer, OfferData> for State {
        fn event(_: &mut Self, _: &WlDataOffer, event: wl_data_offer::Event, data: &OfferData, _: &Connection, _: &QueueHandle<Self>) {
            if let wl_data_offer::Event::Offer { mime_type } = event {
                let mut types = lock(&data.0);
                if types.len() < MAX_TYPES {
                    types.push(mime_type);
                }
            }
        }
    }

    impl Dispatch<WlDataSource, SourceData> for State {
        fn event(state: &mut Self, source: &WlDataSource, event: wl_data_source::Event, data: &SourceData, _: &Connection, _: &QueueHandle<Self>) {
            match event {
                // A type the Copy doesn't offer gets nothing: dropping `fd` closes it.
                wl_data_source::Event::Send { mime_type, fd } => {
                    if let Some((_, bytes)) = data.0.iter().find(|(t, _)| t.eq_ignore_ascii_case(&mime_type)) {
                        state.sends.start(std::fs::File::from(fd), bytes.clone());
                    }
                }
                wl_data_source::Event::Cancelled => {
                    source.destroy();
                    let mut o = lock(&state.objects);
                    if o.source.as_ref() == Some(source) {
                        o.source = None;
                        lock(&state.seen).cancelled();
                    }
                }
                _ => {}
            }
        }
    }

    /// Reads the clipboard's offer for the read worker.
    struct Receiver {
        conn: Connection,
        objects: Arc<Mutex<Objects>>,
        /// Held as long as the connection, which is the window's.
        _window: Arc<winit::window::Window>,
    }

    impl Receiver {
        /// The clipboard's data of type `wire`, read until the app that copied closes the pipe,
        /// [`MAX_BYTES`] at most; an error when that app sends no byte for [`IDLE_WAIT`].
        fn receive(&self, wire: String) -> Got {
            let offer = lock(&self.objects).selection.clone().ok_or("the clipboard is empty")?;
            let (from, to) = std::io::pipe().map_err(|e| format!("couldn't open a pipe for the clipboard's data: {e}"))?;
            offer.receive(wire, to.as_fd());
            // The request carries a copy of the write end: once it is sent, the app that copied
            // holds the only one, and the read ends when that app closes it.
            drop(to);
            self.conn.flush().map_err(|e| format!("couldn't reach the compositor: {e}"))?;
            read_capped(from, MAX_BYTES, IDLE_WAIT)
        }
    }

    pub struct DataClipboard {
        reads: Reads,
        objects: Arc<Mutex<Objects>>,
        manager: WlDataDeviceManager,
        conn: Connection,
        qh: QueueHandle<State>,
        /// Tells the protocol worker to stop.
        stop: Arc<AtomicBool>,
        /// Held as long as the connection, which is the window's.
        _window: Arc<winit::window::Window>,
    }

    impl DataClipboard {
        /// None when `window` isn't a Wayland window, the compositor has no data-device manager or
        /// seat, or a worker can't start.
        pub fn new(window: Arc<winit::window::Window>) -> Option<Self> {
            let conn = connection(&window)?;
            let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
            let qh = queue.handle();
            let manager: WlDataDeviceManager = globals.bind(&qh, 1..=3, ()).ok()?;
            let seat: WlSeat = globals.bind(&qh, 1..=5, ()).ok()?;
            let (objects, seen) = (Arc::<Mutex<Objects>>::default(), Arc::<Mutex<Seen>>::default());
            lock(&objects).device = Some(manager.get_data_device(&seat, &qh, ()));
            let mut state = State { objects: objects.clone(), seen: seen.clone(), sends: Sends::default() };
            // The seat's keyboard and pointer, and the clipboard's offer when the window has focus.
            queue.roundtrip(&mut state).ok()?;
            let receiver = Receiver { conn: conn.clone(), objects: objects.clone(), _window: window.clone() };
            // Dropping doesn't wait for an unanswered read: only arboard's X11 handles hand what the
            // app copied on when the last one goes.
            let loads = Loads::spawn("wayland-clipboard-read", Duration::ZERO, Waits::APP, move |wire| receiver.receive(wire))?;
            let stop = Arc::new(AtomicBool::new(false));
            let (stopped, held) = (stop.clone(), window.clone());
            let work = move || {
                while !stopped.load(Ordering::SeqCst) && queue.blocking_dispatch(&mut state).is_ok() {}
                state.close(&seat);
                let _ = queue.flush();
                drop(held);
            };
            if let Err(e) = std::thread::Builder::new().name("wayland-clipboard".into()).spawn(work) {
                // `Backend::open` retries after a failure, and `Reopen` warns once per outage: debug here.
                log::debug!("clipboard: couldn't start the wayland worker: {e}");
                return None;
            }
            Some(Self { reads: Reads::new(loads, seen), objects, manager, conn, qh, stop, _window: window })
        }

        /// Gives the clipboard to a Copy of `flavours` ([`copy_types`]); none empties it. Err when
        /// the seat has no data device or the window has had no input to take the clipboard with.
        pub fn copy(&mut self, flavours: &[Flavour]) -> Result<(), String> {
            let offered = copy_types(flavours);
            let mut o = lock(&self.objects);
            let device = o.device.clone().ok_or("the seat has no clipboard")?;
            let serial = o.serial.ok_or("the window has had no key press or click to copy with")?;
            let types: Vec<&'static str> = offered.iter().map(|(t, _)| *t).collect();
            let source = (!offered.is_empty()).then(|| {
                let source = self.manager.create_data_source(&self.qh, SourceData(offered));
                for t in &types {
                    source.offer(t.to_string());
                }
                source
            });
            device.set_selection(source.as_ref(), serial);
            if let Some(old) = std::mem::replace(&mut o.source, source) {
                old.destroy();
            }
            lock(&self.reads.seen).copy(types);
            drop(o);
            self.conn.flush().map_err(|e| format!("couldn't reach the compositor: {e}"))
        }

        /// The text, waiting [`LOAD_WAIT`] at most ([`Reads::text`]).
        pub fn text(&mut self) -> Result<String, String> {
            let wait = self.reads.loads.waits().load;
            self.reads.text(wait)
        }

        /// Text from the current offer, once a pending bitmap read has finished.
        pub(super) fn observe_text(&self) -> super::portable::TextObservation {
            self.reads.observe_text()
        }

        /// What a paste of one of `mimes` reads ([`Reads::read`]), SVG and PNG waited for
        /// [`IMAGE_WAIT`](super::loads::IMAGE_WAIT) at most.
        pub fn read(&mut self, mimes: &[&'static str]) -> Result<Option<ClipboardRead>, String> {
            self.reads.read(mimes)
        }

        pub fn has(&self, mimes: &[&'static str]) -> bool {
            self.reads.has(mimes)
        }

        /// The read that got no answer in its wait, when a paste of one of `mimes` can take its
        /// answer ([`Reads::unanswered`]).
        pub(super) fn unanswered(&mut self, mimes: &[&'static str]) -> Option<Unanswered> {
            self.reads.unanswered(mimes)
        }

        /// Drops the read that got no answer in its wait: a paste no longer takes its answer.
        pub fn forget_unanswered(&mut self) {
            self.reads.forget_unanswered();
        }
    }

    impl Drop for DataClipboard {
        /// Stops the protocol worker, which a sync request's answer wakes.
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = self.conn.display().sync(&self.qh, ());
            let _ = self.conn.flush();
        }
    }

    /// A connection on `window`'s Wayland display.
    #[allow(unsafe_code)]
    fn connection(window: &winit::window::Window) -> Option<Connection> {
        use wayland_backend::sys::client::Backend;
        use winit::raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle};
        let RawDisplayHandle::Wayland(d) = window.display_handle().ok()?.as_raw() else { return None };
        // SAFETY: the display is winit's open `wl_display`, which outlives `window`; every user of
        // the connection holds a clone of `window`. A backend made from a foreign display does not
        // close it when dropped.
        let backend = unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) };
        Some(Connection::from_backend(backend))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn flavour_of(mime: &'static str, data: &[u8]) -> Flavour {
            Flavour { mime, data: data.to_vec() }
        }

        fn offered(types: &[&str]) -> Vec<String> {
            types.iter().map(|t| t.to_string()).collect()
        }

        #[test]
        fn a_copy_offers_its_svg_pdf_png_and_text_each_with_its_own_data() {
            let flavours = [flavour_of(TEXT, b"<svg/>"), flavour_of(SVG, b"<svg/>"), flavour_of(PDF, b"%PDF"), flavour_of(PNG, b"png")];
            let types: Vec<(&str, Vec<u8>)> = copy_types(&flavours).into_iter().map(|(t, d)| (t, d.to_vec())).collect();
            assert_eq!(
                types,
                [
                    ("text/plain;charset=utf-8", b"<svg/>".to_vec()),
                    ("UTF8_STRING", b"<svg/>".to_vec()),
                    ("text/plain", b"<svg/>".to_vec()),
                    (SVG, b"<svg/>".to_vec()),
                    ("application/pdf", b"%PDF".to_vec()),
                    (PNG, b"png".to_vec()),
                ]
            );
            // With Include SVG Code off the engine makes no SVG flavour, and none is offered; a
            // flavour with no data is not offered either.
            let types: Vec<&str> = copy_types(&[flavour_of(PNG, b"png"), flavour_of(TEXT, b"")]).into_iter().map(|(t, _)| t).collect();
            assert_eq!(types, [PNG]);
            assert!(copy_types(&[]).is_empty());
        }

        #[test]
        fn a_read_asks_for_the_offers_own_type() {
            let all = offered(&["text/plain", "TEXT", "UTF8_STRING", "Image/PNG", "image/svg+xml", "application/pdf"]);
            assert_eq!(wire_type(TEXT, &all), Some("UTF8_STRING"));
            assert_eq!(wire_type(TEXT, &offered(&["text/plain", "text/plain;charset=UTF-8"])), Some("text/plain;charset=UTF-8"));
            assert_eq!(wire_type(BITMAP, &all), Some("Image/PNG"));
            assert_eq!(wire_type(SVG, &all), Some("image/svg+xml"));
            assert_eq!(wire_type(PDF, &all), Some("application/pdf"));
            // EPS and metafiles are not read here, nor types no reader knows.
            assert_eq!(wire_type(super::super::EPS, &all), None);
            assert_eq!(wire_type(TEXT, &offered(&["text/html", "image/jpeg"])), None);
            assert_eq!(wire_type(SVG, &[]), None);
        }

        #[test]
        fn a_paste_after_unanswered_bitmap_verification_waits_for_the_text_read() {
            let (release, blocked) = mpsc::channel::<()>();
            let mut first_text = true;
            let loads = Loads::spawn("test", Duration::ZERO, Waits { load: Duration::ZERO, image: Duration::MAX }, move |wire: String| {
                if wire == PNG {
                    Ok(b"\x89PNG".to_vec())
                } else if std::mem::take(&mut first_text) {
                    let _ = blocked.recv();
                    Ok(b"https://example.com/art.png".to_vec())
                } else {
                    Ok(b"current text".to_vec())
                }
            })
            .unwrap();
            let mut reads = Reads::new(loads, Arc::new(Mutex::new(Seen::offering(&["text/plain", PNG]))));
            let observe = reads.observe_text();
            assert!(reads.read(&[BITMAP]).unwrap().unwrap().flavour().unwrap().is_some());
            let error = observe().unwrap_err();
            assert!(error.to_string().contains("the clipboard's owner didn't send its data"));

            let late = reads.unanswered(&[TEXT]).expect("the verification read is kept for the next paste");
            let paste = std::thread::spawn(move || late.paste(&[TEXT]));
            drop(release);
            let pasted = paste.join().unwrap().unwrap().expect("the current text is pasted");
            assert_eq!((pasted.mime, pasted.data.as_slice()), (TEXT, b"current text".as_slice()));
        }

        /// A late paste that reads a picture its text names and gets no answer to the text read that
        /// checks it keeps that read, so the next paste waits for it instead of finding the reader
        /// busy. A Copy made while the paste waited is not followed by a kept read.
        #[test]
        fn a_paste_after_an_unanswered_late_verification_waits_for_the_text_read() {
            for copied in [false, true] {
                let (first, first_blocked) = mpsc::channel::<()>();
                let (check, check_blocked) = mpsc::channel::<()>();
                let mut texts = 0;
                let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |wire: String| {
                    if wire == PNG {
                        return Ok(b"\x89PNG".to_vec());
                    }
                    texts += 1;
                    match texts {
                        1 => {
                            let _ = first_blocked.recv();
                            Ok(b"https://example.com/art.png".to_vec())
                        }
                        2 => Ok(b"https://example.com/art.png".to_vec()),
                        3 => {
                            let _ = check_blocked.recv();
                            Ok(b"current text".to_vec())
                        }
                        _ => Ok(b"current text".to_vec()),
                    }
                })
                .unwrap();
                let mut reads = Reads::new(loads, Arc::new(Mutex::new(Seen::offering(&["text/plain", PNG]))));
                assert!(reads.text(Duration::ZERO).is_err());
                let mimes = &[TEXT, BITMAP];
                let late = reads.unanswered(mimes).expect("the text read is kept for the paste");
                drop(first);
                wait_for_answer(&late.answer, Duration::MAX).unwrap().unwrap();
                if copied {
                    reads.forget_unanswered();
                }
                // The text read that checks the picture is the paste's second text read.
                let text_reads = std::cell::Cell::new(0);
                let wait = |wire: &str| {
                    if wire != "text/plain" {
                        return Duration::MAX;
                    }
                    text_reads.set(text_reads.get() + 1);
                    if text_reads.get() == 2 { Duration::ZERO } else { Duration::MAX }
                };
                late.paste_answered(mimes, wait).expect_err("the picture's text is not checked");
                if copied {
                    assert!(reads.unanswered(&[TEXT]).is_none(), "a Copy invalidates the check's text read");
                    drop(check);
                    continue;
                }

                let retry = reads.unanswered(&[TEXT]).expect("the check's text read is kept for the next paste");
                let paste = std::thread::spawn(move || retry.paste(&[TEXT]));
                drop(check);
                let pasted = paste.join().unwrap().unwrap().expect("the current text is pasted");
                assert_eq!((pasted.mime, pasted.data.as_slice()), (TEXT, b"current text".as_slice()));
            }
        }

        /// A verification that times out after a copy cannot be kept for the next paste.
        #[test]
        fn copy_invalidates_pending_bitmap_verification() {
            let (release, blocked) = mpsc::channel::<()>();
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |_: String| {
                let _ = blocked.recv();
                Ok(b"https://example.com/art.png".to_vec())
            })
            .unwrap();
            let mut reads = Reads::new(loads, Arc::new(Mutex::new(Seen::offering(&["text/plain", PNG]))));
            let (sent, pending) = mpsc::channel();
            let (copied, resume) = mpsc::channel();
            let observe = reads.observe_text_with_wait(move |_| {
                sent.send(()).unwrap();
                resume.recv().unwrap();
                Duration::ZERO
            });
            let verify = std::thread::spawn(observe);
            pending.recv().unwrap();
            reads.forget_unanswered();
            copied.send(()).unwrap();
            let error = verify.join().unwrap().unwrap_err();
            assert!(error.to_string().contains("the clipboard's owner didn't send its data"));
            assert!(reads.unanswered(&[TEXT]).is_none());
            drop(release);
        }

        /// What a paste of `mimes` takes from a clipboard holding `data` by type, and the types read.
        fn pasted(data: &[(&str, &[u8])], mimes: &[&'static str]) -> (Option<Flavour>, Vec<String>) {
            let types: Vec<String> = data.iter().map(|(t, _)| t.to_string()).collect();
            let mut read = vec![];
            let f = pick(&types, mimes, |wire| {
                read.push(wire.to_string());
                data.iter().find(|(t, _)| *t == wire).map(|(_, d)| d.to_vec())
            });
            (f.unwrap(), read)
        }

        #[test]
        fn string_only_text_reads_as_latin1() {
            // The PDF gives no data; STRING text comes before the PNG, and UTF8_STRING before STRING.
            let x11 = |data: &[(&str, &[u8])], mimes: &[&'static str]| {
                let types: Vec<String> = data.iter().map(|(t, _)| t.to_string()).collect();
                pick_pasted_x11(&types, mimes, |wire| data.iter().find(|(t, _)| *t == wire).map(|(_, d)| d.to_vec()))
                    .unwrap()
                    .map(|f| (f.mime, f.data))
            };
            let pdf: (&str, &[u8]) = (PDF, b"");
            let png: (&str, &[u8]) = (PNG, b"\x89PNG");
            let string: (&str, &[u8]) = ("STRING", b"caf\xe9\r\nx");
            let mimes = [PDF, TEXT, BITMAP];
            assert_eq!(x11(&[pdf, string, png], &mimes), Some((TEXT, "caf\u{e9}\nx".as_bytes().to_vec())));
            assert_eq!(x11(&[pdf, string, ("UTF8_STRING", b"utf8"), png], &mimes), Some((TEXT, b"utf8".to_vec())));
            assert_eq!(x11(&[pdf, ("STRING", b" "), png], &mimes), Some((PNG, b"\x89PNG".to_vec())));
            assert_eq!(x11(&[pdf, string, png], &[PDF, BITMAP]), Some((PNG, b"\x89PNG".to_vec())));
            assert_eq!(pasted(&[pdf, string, png], &mimes).0.map(|f| f.mime), Some(PNG));
        }

        #[test]
        fn a_paste_takes_svg_then_text_then_png() {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            let svg: (&str, &[u8]) = (SVG, b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
            let text: (&str, &[u8]) = ("text/plain;charset=utf-8", b"a\r\nb");
            let png: (&str, &[u8]) = (PNG, b"\x89PNG");
            let (f, read) = pasted(&[text, png, svg], &PASTE_ORDER);
            assert_eq!(f.map(|f| (f.mime, f.data)), Some((SVG, svg.1.to_vec())));
            assert_eq!(read, [SVG]);
            // Without SVG, the PDF before the text.
            let pdf: (&str, &[u8]) = ("application/pdf", b"%PDF-1.7");
            let (f, read) = pasted(&[text, png, pdf], &PASTE_ORDER);
            assert_eq!(f.map(|f| (f.mime, f.data)), Some((PDF, pdf.1.to_vec())));
            assert_eq!(read, ["application/pdf"]);
            // Text before a bitmap, its line ends made `\n`.
            let (f, _) = pasted(&[png, text], &PASTE_ORDER);
            assert_eq!(f.map(|f| (f.mime, f.data)), Some((TEXT, b"a\nb".to_vec())));
            // An offer of a PNG or SVG alone pastes it.
            assert_eq!(pasted(&[png], &PASTE_ORDER).0.map(|f| (f.mime, f.data)), Some((PNG, png.1.to_vec())));
            assert_eq!(pasted(&[svg], &PASTE_ORDER).0.map(|f| f.mime), Some(SVG));
            // Blank text, or text that only names a picture, gives way to the picture.
            for beside in [&b" \n"[..], b"https://example.com/art.png", b"<img src=\"art.png\">"] {
                let (f, read) = pasted(&[("UTF8_STRING", beside), png], &PASTE_ORDER);
                assert_eq!(f.map(|f| f.mime), Some(PNG));
                assert_eq!(read, ["UTF8_STRING", PNG, "UTF8_STRING"]);
            }
            // With no picture, or a paste of text alone, the text is what there is.
            assert_eq!(pasted(&[("text/plain", &b"https://example.com/art.png"[..])], &PASTE_ORDER).0.map(|f| f.mime), Some(TEXT));
            assert_eq!(pasted(&[("text/plain", &b" "[..]), png], &[TEXT]).0.map(|f| f.mime), Some(TEXT));
            // An empty clipboard, a type no reader knows, data that doesn't come or is empty.
            assert_eq!(pasted(&[], &PASTE_ORDER).0, None);
            assert_eq!(pasted(&[("application/x-other", &b"x"[..])], &PASTE_ORDER).0, None);
            assert_eq!(pasted(&[(PNG, &b""[..])], &PASTE_ORDER).0, None);
            let types = offered(&[PNG]);
            assert_eq!(pick(&types, &PASTE_ORDER, |_| None).unwrap(), None);
        }

        #[test]
        fn a_fallback_bitmap_checks_the_text_after_the_transfer() {
            for wire in ["UTF8_STRING", "STRING"] {
                let offered = offered(&[wire, PNG]);
                let first = b"https://example.com/cat.png";
                let paste = |after: Option<&[u8]>| {
                    let mut transferred = false;
                    pick_pasted_x11(&offered, &[TEXT, BITMAP], |ty| {
                        if ty == PNG {
                            transferred = true;
                            return Some(b"png".to_vec());
                        }
                        if transferred { after.map(<[u8]>::to_vec) } else { Some(first.to_vec()) }
                    })
                };
                assert_eq!(paste(Some(first)).unwrap().expect("matching picture").mime, PNG);
                for after in [&b"new text"[..], b""] {
                    assert_eq!(paste(Some(after)).unwrap_err(), super::super::ClipboardReadError::OfferChanged.to_string());
                }
                assert_eq!(paste(None).unwrap_err(), "the clipboard's text could not be verified");
            }
        }

        #[test]
        fn the_clipboard_holds_a_copy_until_another_app_takes_it() {
            let mut seen = Seen::default();
            let types = vec!["text/plain;charset=utf-8", SVG, PNG];
            seen.copy(types.clone());
            assert!(seen.ours, "a Copy holds the clipboard before its offer comes");
            // An offer made before the Copy and handled after it.
            seen.selection(offered(&[PNG]));
            assert!(!seen.ours);
            // The Copy's own offer, its types in another order.
            seen.selection(offered(&[PNG, SVG, "text/plain;charset=utf-8"]));
            assert!(seen.ours);
            // Another app's copy: an offer with other types, then the source canceled.
            seen.selection(offered(&[PNG, SVG, "text/plain;charset=utf-8", "text/html"]));
            assert!(!seen.ours);
            seen.selection(offered(&[PNG, SVG, "text/plain;charset=utf-8"]));
            seen.cancelled();
            assert!(!seen.ours, "a canceled source no longer holds the clipboard");
            // Another app's offer with the same types after that is not ours.
            seen.selection(offered(&[PNG, SVG, "text/plain;charset=utf-8"]));
            assert!(!seen.ours);
            // An empty Copy empties the clipboard.
            seen.copy(vec![]);
            assert!(!seen.ours);
            seen.selection(vec![]);
            assert!(!seen.ours && seen.offered.is_empty());
        }

        #[test]
        fn a_copy_takes_the_clipboard_with_a_key_press_not_a_modifier_change() {
            let key = |serial| wl_keyboard::Event::Key { serial, time: 0, key: 46, state: WEnum::Value(wl_keyboard::KeyState::Pressed) };
            let modifiers = |serial| wl_keyboard::Event::Modifiers { serial, mods_depressed: 0, mods_latched: 0, mods_locked: 0, group: 0 };
            // Ctrl+C, then Ctrl released before the Copy's data is ready.
            let serial = keyboard_serial(&key(7), None);
            assert_eq!(keyboard_serial(&modifiers(8), serial), Some(7));
            assert_eq!(keyboard_serial(&wl_keyboard::Event::RepeatInfo { rate: 25, delay: 600 }, Some(7)), Some(7));
            assert_eq!(keyboard_serial(&modifiers(9), None), None);
        }

        /// No limit ([`idle_until`]): the other end of each pipe below either moves data or closes.
        const LONG: Duration = Duration::MAX;

        /// A pipe holding `data`, its write end closed when `close`.
        fn pipe_with(data: &[u8], close: bool) -> (std::io::PipeReader, Option<std::io::PipeWriter>) {
            let (from, mut to) = std::io::pipe().unwrap();
            to.write_all(data).unwrap();
            (from, (!close).then_some(to))
        }

        #[test]
        fn a_read_stops_at_its_limit() {
            assert_eq!(MAX_BYTES, 64 * 1024 * 1024);
            assert_eq!(IDLE_WAIT, LOAD_WAIT);
            assert_eq!(read_capped(pipe_with(b"12345678", true).0, 8, Duration::ZERO), Ok(b"12345678".to_vec()));
            assert_eq!(read_capped(pipe_with(b"", true).0, 8, Duration::ZERO), Ok(vec![]));
            assert_eq!(read_capped(pipe_with(&[0u8; 9], true).0, 8, Duration::ZERO), Err("the clipboard's data is larger than 0 MiB".to_string()));
            // More than a pipe holds, from an app that is still sending.
            let (from, to) = std::io::pipe().unwrap();
            assert!(Sends { idle: LONG, ..Sends::default() }.start(to, vec![0u8; (2 << 20) + 1].into()));
            assert_eq!(read_capped(from, 2 << 20, LONG), Err("the clipboard's data is larger than 2 MiB".to_string()));
            // A pipe that can't be read: the write end.
            let (_, to) = std::io::pipe().unwrap();
            let unreadable = std::fs::File::from(std::os::fd::OwnedFd::from(to));
            assert!(read_capped(unreadable, 8, LONG).is_err_and(|e| e.starts_with("couldn't read the clipboard's data")));
        }

        #[test]
        fn a_read_with_an_end_fails_once_the_end_has_passed_whatever_its_idle_wait() {
            let stopped = Err("the app that copied stopped sending the clipboard's data".to_string());
            // Bytes keep the idle wait from running out, but the end has passed.
            let (from, _held) = pipe_with(b"part", false);
            assert_eq!(read_capped_until(from, MAX_BYTES, LONG, Some(Instant::now())), stopped);
            // A pipe that closes before the end gives all of its data.
            let (from, _) = pipe_with(b"whole", true);
            assert_eq!(read_capped_until(from, MAX_BYTES, LONG, Some(Instant::now())), Ok(b"whole".to_vec()));
        }

        #[test]
        fn a_read_from_an_app_that_stops_sending_fails_and_closes_the_pipe() {
            let stopped = Err("the app that copied stopped sending the clipboard's data".to_string());
            // Some bytes and then nothing, the pipe left open: none of them are pasted.
            let (from, to) = pipe_with(b"part", false);
            assert_eq!(read_capped(from, MAX_BYTES, Duration::ZERO), stopped);
            // The read end is closed, so that app's next write fails.
            let mut to = to.unwrap();
            assert_eq!(to.write(b"x").map_err(|e| e.kind()), Err(ErrorKind::BrokenPipe));
            // Nothing at all, and data that fills the limit exactly with more never coming.
            let (from, _held) = pipe_with(b"", false);
            assert_eq!(read_capped(from, MAX_BYTES, Duration::ZERO), stopped);
            let (from, _held) = pipe_with(b"12345678", false);
            assert_eq!(read_capped(from, 8, Duration::ZERO), stopped);
            // The next read gets its data.
            assert_eq!(read_capped(pipe_with(b"words", true).0, MAX_BYTES, Duration::ZERO), Ok(b"words".to_vec()));
        }

        #[test]
        fn a_send_to_an_app_that_stops_reading_fails_and_frees_its_thread() {
            let data: Arc<[u8]> = vec![3u8; 300_000].into();
            // More than a pipe holds, to an app that never reads.
            let (_held, to) = std::io::pipe().unwrap();
            assert_eq!(send(to, &data, Duration::ZERO).map_err(|e| e.kind()), Err(ErrorKind::TimedOut));
            // An app that closes its end before reading.
            let (from, to) = std::io::pipe().unwrap();
            drop(from);
            assert_eq!(send(to, &data, LONG).map_err(|e| e.kind()), Err(ErrorKind::BrokenPipe));
            // A send thread to an app that does not read until the send gives up, its end still open.
            let sends = Sends { idle: Duration::ZERO, ..Sends::default() };
            let (from, to) = std::io::pipe().unwrap();
            assert!(sends.start(to, data.clone()));
            while sends.running() > 0 {
                std::thread::yield_now();
            }
            // What the pipe held when the send gave up, then the end of the data: the send closed it.
            let got = read_capped(from, MAX_BYTES, Duration::ZERO).map(|d| d.len());
            assert!(got.as_ref().is_ok_and(|&n| n > 0 && n < data.len()), "{got:?}");
            // The thread is free for the next paste.
            let (from, to) = std::io::pipe().unwrap();
            assert!(sends.start(to, b"words"[..].into()));
            assert_eq!(read_capped(from, MAX_BYTES, LONG), Ok(b"words".to_vec()));
        }

        #[test]
        fn a_copys_data_is_sent_through_the_pipe_and_closed() {
            assert_eq!(Sends::default().idle, IDLE_WAIT);
            let sends = Sends { idle: LONG, ..Sends::default() };
            let (from, to) = std::io::pipe().unwrap();
            let data: Arc<[u8]> = vec![7u8; 300_000].into();
            assert!(sends.start(to, data.clone()));
            // More than a pipe holds: the write ends once all of it is read, then the pipe closes.
            assert_eq!(read_capped(from, MAX_BYTES, LONG).as_deref(), Ok(&data[..]));
            // An app that closes its end before reading ends the send.
            let (from, to) = std::io::pipe().unwrap();
            drop(from);
            assert!(sends.start(to, data.clone()));
            while sends.running() > 0 {
                std::thread::yield_now();
            }
        }

        #[test]
        fn pastes_that_read_nothing_hold_a_few_sends_at_most() {
            let sends = Sends { idle: LONG, ..Sends::default() };
            let data: Arc<[u8]> = vec![1u8; 300_000].into();
            // Apps that ask for the data and never read it, within the sends' idle wait.
            let stalled: Vec<_> = (0..MAX_SENDS)
                .map(|_| {
                    let (from, to) = std::io::pipe().unwrap();
                    assert!(sends.start(to, data.clone()));
                    from
                })
                .collect();
            // The next paste gets its pipe closed at once, with nothing written.
            let (from, to) = std::io::pipe().unwrap();
            assert!(!sends.start(to, data.clone()));
            assert_eq!(read_capped(from, MAX_BYTES, Duration::ZERO), Ok(vec![]));
            // Once those apps close their pipes, the sends end and others are sent again.
            drop(stalled);
            while sends.running() > 0 {
                std::thread::yield_now();
            }
            let (from, to) = std::io::pipe().unwrap();
            assert!(sends.start(to, data.clone()));
            assert_eq!(read_capped(from, MAX_BYTES, LONG).map(|d| d.len()), Ok(data.len()));
        }

        /// What a clipboard holds, by type.
        type Held = &'static [(&'static str, &'static [u8])];
        const PNG_ONLY: Held = &[(PNG, b"\x89PNG")];
        const SVG_ONLY: Held = &[(SVG, b"<svg/>")];
        const TEXT_ONLY: Held = &[("text/plain;charset=utf-8", b"words")];
        const EMPTY_TEXT: Held = &[("text/plain", b"")];
        const NOTHING: Held = &[];
        const UNKNOWN: Held = &[("application/x-other", b"x")];

        /// Reads of a clipboard holding `data`, answered at once; each read waits for its answer
        /// with no limit.
        fn reads_of(data: Held) -> Reads {
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |wire: String| {
                data.iter().find(|(t, _)| *t == wire).map(|(_, d)| d.to_vec()).ok_or_else(|| "not offered".to_string())
            })
            .unwrap();
            let types: Vec<&str> = data.iter().map(|(t, _)| *t).collect();
            Reads::new(loads, Arc::new(Mutex::new(Seen::offering(&types))))
        }

        #[test]
        fn a_picture_or_svg_alone_can_be_pasted_and_is() {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            for (data, mime) in [(PNG_ONLY, PNG), (SVG_ONLY, SVG)] {
                let mut reads = reads_of(data);
                // The paste check enables Paste from the types alone.
                assert!(reads.has(&PASTE_ORDER));
                let Some(ClipboardRead::Later(work)) = reads.read(&PASTE_ORDER).unwrap() else { panic!("{mime} is read off the UI thread") };
                assert_eq!(work().map(|f| f.map(|f| (f.mime, f.data))), Ok(Some((mime, data[0].1.to_vec()))));
            }
            let mut reads = reads_of(TEXT_ONLY);
            assert!(reads.has(&[TEXT]) && !reads.has(&[BITMAP, SVG]));
            let Some(ClipboardRead::Now(f)) = reads.read(&PASTE_ORDER).unwrap() else { panic!("text is read at once") };
            assert_eq!((f.mime, f.data), (TEXT, b"words".to_vec()));
            // An empty clipboard, or one with no type a paste reads, enables nothing and pastes nothing.
            for data in [NOTHING, UNKNOWN] {
                let mut reads = reads_of(data);
                assert!(!reads.has(&PASTE_ORDER));
                assert!(reads.read(&PASTE_ORDER).unwrap().is_none());
                assert_eq!(reads.text(Duration::MAX), Ok(String::new()));
            }
            // Empty text is not pasted.
            assert!(reads_of(EMPTY_TEXT).read(&[TEXT]).unwrap().is_none());
        }

        #[test]
        fn an_svg_that_sends_nothing_gives_way_to_the_text_or_png_beside_it() {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            const EMPTY_SVG_TEXT: Held = &[(SVG, b""), ("text/plain", b"words"), (PNG, b"\x89PNG")];
            const EMPTY_SVG_PNG: Held = &[(SVG, b""), (PNG, b"\x89PNG")];
            const EMPTY_SVG_URL: Held = &[(SVG, b""), ("text/plain", b"https://example.com/art.png"), (PNG, b"\x89PNG")];
            const EMPTY_PNG: Held = &[(PNG, b"")];
            for (data, mime, bytes) in
                [(EMPTY_SVG_TEXT, TEXT, &b"words"[..]), (EMPTY_SVG_PNG, PNG, &b"\x89PNG"[..]), (EMPTY_SVG_URL, PNG, &b"\x89PNG"[..])]
            {
                // Held while the work runs, as the clipboard is.
                let mut reads = reads_of(data);
                let Some(ClipboardRead::Later(work)) = reads.read(&PASTE_ORDER).unwrap() else { panic!("the SVG is asked for") };
                assert_eq!(work().map(|f| f.map(|f| (f.mime, f.data))), Ok(Some((mime, bytes.to_vec()))));
            }
            // A failed PNG read, last of all, can't be read: an error, not nothing to paste.
            let mut reads = reads_of(EMPTY_PNG);
            let Some(ClipboardRead::Later(work)) = reads.read(&PASTE_ORDER).unwrap() else { panic!("the PNG is asked for") };
            assert!(work().is_err());
        }

        #[test]
        fn a_read_that_fails_is_an_error_not_nothing() {
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, |_: String| {
                Err::<Vec<u8>, _>("the clipboard's data is larger than 64 MiB".to_string())
            })
            .unwrap();
            let mut reads = Reads::new(loads, Arc::new(Mutex::new(Seen::offering(&[PNG, "text/plain"]))));
            assert_eq!(reads.text(Duration::MAX), Err("the clipboard's data is larger than 64 MiB".to_string()));
            // A paste of the text alone says the read failed instead of pasting nothing.
            assert_eq!(reads.read(&[TEXT]).err().as_deref(), Some("the clipboard's data is larger than 64 MiB"));
            let Some(ClipboardRead::Later(work)) = reads.read(&[BITMAP]).unwrap() else { panic!("the PNG is asked for") };
            assert!(work().is_err());
        }

        /// The reads a pick makes can fail: when nothing else pastes, the first failure is the
        /// paste's error, not nothing to paste. A type that reads pastes as before.
        #[test]
        fn a_pick_whose_reads_fail_is_an_error_unless_another_type_pastes() {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            let fail = |_: &str| Err::<Vec<u8>, _>("the transfer failed".to_string());
            let both = offered(&[SVG, PNG]);
            assert_eq!(picked_or_failed(|read| pick_pasted(&both, &PASTE_ORDER, read), fail, None).err(), Some("the transfer failed".to_string()));
            assert!(picked_or_failed(|read| pick_pasted_x11(&both, &PASTE_ORDER, read), fail, None).is_err());
            let with_text = offered(&[SVG, "text/plain", PNG]);
            let read = |wire: &str| if wire == "text/plain" { Ok(b"words".to_vec()) } else { Err("the transfer failed".to_string()) };
            let f = picked_or_failed(|r| pick_pasted(&with_text, &PASTE_ORDER, r), read, None).unwrap().expect("the text is pasted");
            assert_eq!((f.mime, f.data), (TEXT, b"words".to_vec()));
            // Nothing offered that a paste reads, and no read made: nothing to paste.
            let other = offered(&["application/x-other"]);
            assert!(matches!(picked_or_failed(|r| pick_pasted(&other, &PASTE_ORDER, r), fail, None), Ok(None)));
            // A PNG that comes empty can't be read; an empty file list and empty text are nothing.
            let empty = |_: &str| Ok::<_, String>(vec![]);
            let list_and_png = offered(&["text/uri-list", PNG]);
            assert!(picked_or_failed(|r| pick_pasted(&list_and_png, &PASTE_ORDER, r), empty, None).is_err());
            let list_and_text = offered(&["text/uri-list", "text/plain"]);
            assert!(matches!(picked_or_failed(|r| pick_pasted(&list_and_text, &PASTE_ORDER, r), empty, None), Ok(None)));
        }

        /// A clipboard offering `types` whose PNG read fails, its text reads "words" and every other
        /// type empty; each read is answered at once.
        fn reads_failing_png(types: &[&str]) -> Reads {
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, |wire: String| match wire.as_str() {
                PNG => Err("the clipboard's data is larger than 64 MiB".to_string()),
                "text/plain" => Ok(b"words".to_vec()),
                _ => Ok(vec![]),
            })
            .unwrap();
            Reads::new(loads, Arc::new(Mutex::new(Seen::offering(types))))
        }

        /// A file list that names no file, beside a PNG whose read fails: the paste can't read the
        /// picture, which is an error, not nothing to paste. Text beside them still pastes.
        #[test]
        fn a_file_list_paste_whose_picture_read_fails_is_an_error() {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            let mut reads = reads_failing_png(&["text/uri-list", PNG]);
            let Some(ClipboardRead::Later(work)) = reads.read(&PASTE_ORDER).unwrap() else { panic!("the file list is asked for") };
            assert!(work().is_err());
            let mut reads = reads_failing_png(&["text/uri-list", "text/plain", PNG]);
            assert_eq!(paste(&mut reads, &PASTE_ORDER), Some((TEXT, b"words".to_vec())));
        }

        /// Once a late text read is answered, the paste reads the clipboard again: empty text and
        /// a PNG whose read fails can't be pasted, which is an error, not nothing to paste.
        #[test]
        fn a_late_paste_whose_reads_fail_is_an_error() {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            let (release, gate) = std::sync::mpsc::channel::<()>();
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |wire: String| {
                let _ = gate.recv();
                if wire == PNG { Err("the clipboard's data is larger than 64 MiB".to_string()) } else { Ok(vec![]) }
            })
            .unwrap();
            let mut reads = Reads::new(loads, Arc::new(Mutex::new(Seen::offering(&["text/plain", PNG]))));
            assert!(reads.text(Duration::ZERO).is_err());
            let late = reads.unanswered(&PASTE_ORDER).expect("the text read is kept for the paste");
            let paste = std::thread::spawn(move || late.paste(&PASTE_ORDER));
            drop(release);
            assert!(paste.join().unwrap().is_err(), "the paste says the picture can't be read");
        }

        fn pasted_with_copy_during_bitmap(file_list: bool, text: &[u8], picture: Got, after: Got) -> Result<Option<Flavour>, String> {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            let mut types = vec!["text/plain", PNG];
            if file_list {
                types.push(FILE_LIST);
            }
            let seen = Arc::new(Mutex::new(Seen::offering(&types)));
            let clipboard = seen.clone();
            let (release, gate) = mpsc::channel();
            let mut gate = (!file_list).then_some(gate);
            let mut transferred = false;
            let text = text.to_vec();
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |wire: String| match wire.as_str() {
                FILE_LIST => Ok(vec![]),
                PNG => {
                    lock(&clipboard).copy(vec![SVG]);
                    transferred = true;
                    picture.clone()
                }
                "text/plain" if transferred => after.clone(),
                "text/plain" => {
                    if let Some(gate) = gate.take() {
                        gate.recv().unwrap();
                    }
                    Ok(text.clone())
                }
                _ => panic!("unexpected clipboard type: {wire}"),
            })
            .unwrap();
            let mut reads = Reads::new(loads, seen);
            if file_list {
                let Some(ClipboardRead::Later(paste)) = reads.read(&PASTE_ORDER)? else { panic!("the file list is asked for") };
                paste()
            } else {
                assert!(reads.text(Duration::ZERO).is_err());
                let late = reads.unanswered(&PASTE_ORDER).expect("the text read is kept for the paste");
                release.send(()).unwrap();
                late.paste(&PASTE_ORDER)
            }
        }

        fn check_verification_after_local_copy(file_list: bool) {
            let text = b"https://example.com/art.png";
            let paste = |after| pasted_with_copy_during_bitmap(file_list, text, Ok(b"png".to_vec()), after);
            for after in [b"new text".to_vec(), vec![]] {
                assert_eq!(paste(Ok(after)).unwrap_err(), super::super::ClipboardReadError::OfferChanged.to_string());
            }
            assert_eq!(paste(Err("the text transfer failed".to_string())).unwrap_err(), "the clipboard's text could not be verified");
            assert_eq!(paste(Ok(text.to_vec())).unwrap().unwrap().mime, PNG);
            let failed = pasted_with_copy_during_bitmap(file_list, b"", Err("the bitmap transfer failed".to_string()), Ok(vec![]));
            assert!(matches!(failed, Ok(None)));
        }

        #[test]
        fn a_late_wayland_paste_keeps_verification_errors_after_a_local_copy() {
            check_verification_after_local_copy(false);
        }

        #[test]
        fn a_wayland_file_list_paste_keeps_verification_errors_after_a_local_copy() {
            check_verification_after_local_copy(true);
        }

        /// Reads of a clipboard holding `data` by type, answered at once; each read waits for its
        /// answer with no limit.
        fn reads_holding(data: Vec<(String, Vec<u8>)>) -> Reads {
            let types: Vec<String> = data.iter().map(|(t, _)| t.clone()).collect();
            let loads = Loads::spawn("test", Duration::ZERO, Waits::UNTIL_ANSWERED, move |wire: String| {
                data.iter().find(|(t, _)| *t == wire).map(|(_, d)| d.clone()).ok_or_else(|| "not offered".to_string())
            })
            .unwrap();
            let types: Vec<&str> = types.iter().map(String::as_str).collect();
            Reads::new(loads, Arc::new(Mutex::new(Seen::offering(&types))))
        }

        /// The `file:` URI of `path`, its spaces escaped.
        fn file_uri(path: &std::path::Path) -> String {
            format!("file://{}", path.display().to_string().replace(' ', "%20"))
        }

        /// What a paste of `mimes` takes from `reads`.
        fn paste(reads: &mut Reads, mimes: &[&'static str]) -> Option<(&'static str, Vec<u8>)> {
            match reads.read(mimes).ok()?? {
                ClipboardRead::Now(f) => Some((f.mime, f.data)),
                ClipboardRead::Later(work) => work().ok().flatten().map(|f| (f.mime, f.data)),
            }
        }

        #[test]
        fn files_copied_in_a_file_manager_paste_as_their_art() {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            let d = tempfile::Builder::new().prefix("vectorcraft-wayland-files-").tempdir().unwrap();
            let (notes, red) = (d.path().join("notes.txt"), d.path().join("red image.png"));
            let mut png = vec![];
            image::RgbaImage::new(2, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            std::fs::write(&notes, "not art").unwrap();
            std::fs::write(&red, &png).unwrap();
            let list = |paths: &[&std::path::Path]| paths.iter().map(|p| file_uri(p) + "\r\n").collect::<String>().into_bytes();
            let held = |types: &[(&str, Vec<u8>)]| reads_holding(types.iter().map(|(t, d)| (t.to_string(), d.clone())).collect());
            let text = ("text/plain;charset=utf-8", b"the files' paths".to_vec());
            // A file list alone enables Paste and pastes the first file that is art.
            let mut reads = held(&[("text/uri-list", list(&[&notes, &red]))]);
            assert!(reads.has(&PASTE_ORDER) && reads.has(&[BITMAP]));
            assert_eq!(paste(&mut reads, &PASTE_ORDER), Some((PNG, png.clone())));
            // A paste of text alone takes no file.
            assert!(!reads.has(&[TEXT]));
            assert_eq!(paste(&mut reads, &[TEXT]), None);
            // The files come before the other types offered, as on the other platforms; the type in
            // any letter case.
            let mut reads = held(&[(SVG, b"<svg/>".to_vec()), text.clone(), ("Text/URI-List", list(&[&red]))]);
            assert_eq!(paste(&mut reads, &PASTE_ORDER), Some((PNG, png.clone())));
            assert_eq!(paste(&mut reads, &[TEXT]), Some((TEXT, text.1.clone())));
            // With no file that is art, the paste takes the other types.
            let mut reads = held(&[("text/uri-list", list(&[&notes, &d.path().join("gone.png")])), text.clone()]);
            assert_eq!(paste(&mut reads, &PASTE_ORDER), Some((TEXT, text.1.clone())));
            let mut reads = held(&[("text/uri-list", b"https://example.com/art.png\r\n".to_vec())]);
            assert_eq!(paste(&mut reads, &PASTE_ORDER), None);
            // GNOME Files' own list, alone or when the URI list names no local file.
            let gnome = [b"copy\n".to_vec(), file_uri(&red).into_bytes()].concat();
            let mut reads = held(&[("x-special/gnome-copied-files", gnome.clone())]);
            assert!(reads.has(&PASTE_ORDER));
            assert_eq!(paste(&mut reads, &PASTE_ORDER), Some((PNG, png.clone())));
            let mut reads = held(&[("text/uri-list", b"file://server/art.png\r\n".to_vec()), ("x-special/gnome-copied-files", gnome)]);
            assert_eq!(paste(&mut reads, &PASTE_ORDER), Some((PNG, png.clone())));
            // KDE's cut marker is not a file list.
            let mut reads = held(&[("application/x-kde-cutselection", b"1".to_vec())]);
            assert!(!reads.has(&PASTE_ORDER));
            assert_eq!(paste(&mut reads, &PASTE_ORDER), None);
        }

        #[test]
        fn a_file_list_that_cant_be_read_gives_way_to_the_other_types() {
            use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
            let offered = offered(&["text/uri-list", "text/plain"]);
            let mut asked = vec![];
            let f = pick_pasted(&offered, &PASTE_ORDER, |wire| {
                asked.push(wire.to_string());
                (wire == "text/plain").then(|| b"words".to_vec())
            });
            assert_eq!(f.unwrap().map(|f| (f.mime, f.data)), Some((TEXT, b"words".to_vec())));
            assert_eq!(asked, ["text/uri-list", "text/plain"]);
        }
    }
}

/// The macOS pasteboard's vector art and bitmaps as they are (arboard reads text, and of the
/// pictures TIFF only, decoded), and the formats Copy adds to what arboard wrote.
#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSArray, NSData, NSString};

    use super::{Flavour, MAX_BYTES, copy_within, pasteboard_types};

    /// The general pasteboard's change count.
    pub(crate) fn change_count() -> Option<u64> {
        autoreleasepool(|_| u64::try_from(NSPasteboard::generalPasteboard().changeCount()).ok())
    }

    /// Adds `types` ([`super::pasteboard_additions`]: each pasteboard type with its data) to the
    /// item arboard just wrote. A type that can't be added is logged, and what arboard wrote still
    /// carries the copy.
    pub fn add(types: &[(&str, &[u8])]) {
        autoreleasepool(|_| {
            let pasteboard = NSPasteboard::generalPasteboard();
            for &(t, data) in types {
                if !pasteboard.setData_forType(Some(&NSData::with_bytes(data)), &NSString::from_str(t)) {
                    log::warn!("clipboard: couldn't add {t}");
                }
            }
        })
    }

    /// Does the pasteboard hold one of `mimes` ([`pasteboard_types`])? Asks for its types only.
    pub fn has(mimes: &[&'static str]) -> bool {
        autoreleasepool(|_| {
            let types: Vec<_> = mimes.iter().flat_map(|m| pasteboard_types(m)).map(|(t, _)| NSString::from_str(t)).collect();
            let types: Vec<&NSString> = types.iter().map(|t| &**t).collect();
            !types.is_empty() && NSPasteboard::generalPasteboard().availableTypeFromArray(&NSArray::from_slice(&types)).is_some()
        })
    }

    /// The pasteboard's data for `mime`, the first of its types held ([`pasteboard_types`]) that is
    /// not empty and at most [`MAX_BYTES`]: its length is checked before it is copied, and a larger
    /// type is skipped and the next tried.
    pub fn read(mime: &str) -> Option<Flavour> {
        autoreleasepool(|_| {
            let pasteboard = NSPasteboard::generalPasteboard();
            pasteboard_types(mime).iter().find_map(|&(t, mime)| {
                let held = pasteboard.dataForType(&NSString::from_str(t))?;
                let data = copy_within(Some(held.len()), MAX_BYTES, || Some(held.to_vec()))?;
                Some(Flavour { mime, data })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_engine::cmd::clipboard::{EMF, PASTE_ORDER};

    use super::*;

    fn dir(name: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("vectorcraft-clipboard-{name}-")).tempdir().unwrap()
    }

    #[test]
    fn test_directory_is_removed_when_its_handle_is_dropped() {
        let dir = dir("cleanup");
        let path = dir.path().to_path_buf();
        assert!(path.exists());
        drop(dir);
        assert!(!path.exists());
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![];
        image::RgbaImage::new(w, h).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn the_first_copied_file_that_is_art_pastes() {
        let d = dir("art");
        let (notes, red, art) = (d.path().join("notes.txt"), d.path().join("red image.png"), d.path().join("art.svg"));
        std::fs::write(&notes, "not art").unwrap();
        std::fs::write(&red, png(3, 2)).unwrap();
        std::fs::write(&art, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        // Missing files, folders and text are skipped.
        let f = copied_file(vec![d.path().join("gone.png"), d.path().to_path_buf(), notes.clone(), red.clone(), art.clone()], &PASTE_ORDER).unwrap();
        assert_eq!((f.mime, f.data), (PNG, png(3, 2)));
        assert_eq!(copied_file(vec![art.clone(), red.clone()], &PASTE_ORDER).map(|f| f.mime), Some(SVG));
        // Only what Paste asks for.
        assert_eq!(copied_file(vec![art, red.clone()], &[BITMAP]).map(|f| f.mime), Some(PNG));
        assert!(copied_file(vec![red], &[TEXT]).is_none());
        assert!(copied_file(vec![notes], &PASTE_ORDER).is_none());
        assert!(copied_file(vec![], &PASTE_ORDER).is_none());
    }

    /// What another app copied as vector art is asked for under the names the platforms give it,
    /// and read as the flavour the paste imports (#1499).
    #[test]
    fn vector_art_is_read_under_each_platforms_names() {
        let mac = |m| pasteboard_types(m).iter().map(|t| t.0).collect::<Vec<_>>();
        assert_eq!(mac(PDF), ["com.adobe.pdf", "Apple PDF pasteboard type"]);
        assert_eq!(mac(EPS), ["com.adobe.encapsulated-postscript"]);
        assert_eq!(mac(SVG), ["public.svg-image"]);
        assert_eq!(pasteboard_types(BITMAP), [("public.png", PNG), ("public.tiff", "image/tiff")]);
        assert!(windows_formats(EPS).contains(&"Encapsulated PostScript") && windows_formats(PDF).contains(&"Portable Document Format"));
        for asked in PASTE_ORDER {
            // Each type's data is the flavour asked for (a bitmap its own type): what
            // `clipboard.import*` then reads. Text and metafiles come another way.
            assert!(pasteboard_types(asked).iter().all(|(_, mime)| *mime == asked || asked == BITMAP), "{asked}");
            assert_eq!(pasteboard_types(asked).is_empty(), [TEXT, EMF].contains(&asked), "{asked}");
        }
        // Vector art before text, text before bitmaps.
        let at = |m| PASTE_ORDER.iter().position(|x| *x == m).unwrap();
        assert!(at(PDF) < at(EPS) && at(EPS) < at(TEXT) && at(TEXT) < at(BITMAP));
    }

    /// On macOS a Copy puts every format on the pasteboard, not only the text or the picture
    /// arboard writes (#6310): with On Copy: PDF the PDF goes with the picture, and with Include
    /// SVG Code the SVG and the PDF go with the markup as text.
    #[test]
    fn a_copy_adds_its_other_formats_to_the_pasteboard() {
        let flavor = |mime: &'static str, data: &[u8]| Flavor::new(mime, data.to_vec());
        let added = |flavors: &[Flavor]| pasteboard_additions(flavors).into_iter().map(|(t, data)| (t, data.to_vec())).collect::<Vec<_>>();
        // On Copy: PDF alone: arboard writes the picture, and the PDF is added beside it.
        let pdf_only = [flavor(PDF, b"%PDF"), flavor(PNG, b"png")];
        assert_eq!(added(&pdf_only), [("com.adobe.pdf", b"%PDF".to_vec()), ("public.png", b"png".to_vec())]);
        // Include SVG Code with the PDF: arboard writes the markup as text, and the SVG, PDF and
        // picture are added in the order Copy offers them.
        let both = [flavor(TEXT, b"<svg/>"), flavor(SVG, b"<svg/>"), flavor(PDF, b"%PDF"), flavor(PNG, b"png")];
        let types: Vec<_> = added(&both).into_iter().map(|(t, _)| t).collect();
        assert_eq!(types, ["public.svg-image", "com.adobe.pdf", "public.png"]);
        // An empty flavour and a type the pasteboard doesn't carry are left out.
        assert!(added(&[flavor(PDF, b""), flavor(EMF, b"emf"), flavor("text/html", b"<p>")]).is_empty());
    }

    /// An .eps file copied in a file manager pastes as EPS.
    #[test]
    fn a_copied_eps_file_pastes() {
        let d = dir("eps");
        let eps = d.path().join("equation.eps");
        std::fs::write(&eps, "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\n0 0 10 10 rectfill\n").unwrap();
        assert_eq!(copied_file(vec![eps.clone()], &PASTE_ORDER).map(|f| f.mime), Some(EPS));
        assert!(copied_file(vec![eps], &[BITMAP, TEXT]).is_none());
    }

    /// A DXF drawing or an HP-GL plot file copied in a file manager pastes as vector art.
    #[test]
    fn a_copied_cad_file_pastes() {
        use vectorcraft_engine::cmd::clipboard::{DXF, HPGL};
        let d = dir("cad");
        let (dxf, plot) = (d.path().join("plan.dxf"), d.path().join("part.plt"));
        std::fs::write(&dxf, "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n0\n0\nENDSEC\n0\nEOF\n").unwrap();
        std::fs::write(&plot, "IN;SP1;PA0,0;PD1016,0;PU;").unwrap();
        assert_eq!(copied_file(vec![dxf.clone()], &PASTE_ORDER).map(|f| f.mime), Some(DXF));
        assert_eq!(copied_file(vec![plot.clone()], &PASTE_ORDER).map(|f| f.mime), Some(HPGL));
        assert!(copied_file(vec![dxf, plot], &[BITMAP, TEXT]).is_none());
    }

    /// The enhanced metafile the Windows clipboard holds is copied whole, into a buffer of the size
    /// it gives; one of no records or of more than the limit is not copied, and a failed copy gives
    /// nothing.
    #[test]
    fn an_enhanced_metafile_is_copied_within_the_limit() {
        let records: Vec<u8> = (0..40).collect();
        let read = |records: &[u8], fails: bool, limit: usize| {
            let mut copies = 0;
            let got = enhmetafile_bits(
                |buffer| match buffer {
                    None => records.len() as u32,
                    Some(_) if fails => 0,
                    Some(buffer) => {
                        copies += 1;
                        assert_eq!(buffer.len(), records.len());
                        buffer.copy_from_slice(records);
                        records.len() as u32
                    }
                },
                limit,
            );
            (got, copies)
        };
        assert_eq!(read(&records, false, 40), (Some(records.clone()), 1));
        assert_eq!(read(&records, false, 39), (None, 0));
        assert_eq!(read(&[], false, 40), (None, 0));
        assert_eq!(read(&records, true, 40), (None, 0));
    }

    #[test]
    fn a_crlf_left_by_the_uri_list_is_ignored() {
        let d = dir("crlf");
        let red = d.path().join("red.png");
        std::fs::write(&red, png(2, 2)).unwrap();
        let with_cr = PathBuf::from(format!("{}\r", red.display()));
        assert_eq!(copied_file(vec![with_cr], &PASTE_ORDER).map(|f| f.mime), Some(PNG));
    }

    /// A copied file of more than 64 MiB is skipped before it is read, and the next one pastes.
    #[test]
    fn an_oversized_copied_file_is_skipped_before_it_is_read() {
        let d = dir("oversized");
        let (big, small) = (d.path().join("big.png"), d.path().join("small.png"));
        std::fs::write(&big, png(2, 2)).unwrap();
        // Sparse where the file system allows: no 64 MiB is written.
        std::fs::OpenOptions::new().write(true).open(&big).unwrap().set_len(MAX_BYTES as u64 + 1).unwrap();
        std::fs::write(&small, png(3, 2)).unwrap();
        assert!(copied_file(vec![big.clone()], &PASTE_ORDER).is_none());
        let f = copied_file(vec![big, small], &PASTE_ORDER).unwrap();
        assert_eq!((f.mime, f.data), (PNG, png(3, 2)));
    }

    /// A copied file of exactly the limit pastes; one byte more and it is skipped.
    #[test]
    fn a_copied_file_pastes_up_to_the_limit() {
        let d = dir("limit");
        let art = d.path().join("art.svg");
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        std::fs::write(&art, svg).unwrap();
        let read = |limit| copied_file_within(vec![art.clone()], &PASTE_ORDER, limit).map(|f| f.data);
        assert_eq!(read(svg.len()), Some(svg.as_bytes().to_vec()));
        assert_eq!(read(svg.len() - 1), None);
    }

    /// A file that grows past the limit after its size was checked is read to one byte past the
    /// limit and refused.
    #[test]
    fn the_rest_of_a_file_is_read_to_the_limit_at_most() {
        let read = |len: usize, head: usize| {
            let bytes = vec![7u8; len];
            let mut file = Cursor::new(bytes);
            let mut first = vec![0; head];
            file.read_exact(&mut first).unwrap();
            (read_rest(&mut file, first, 16).map(|d| d.len()), file.position())
        };
        assert_eq!(read(16, 4), (Some(16), 16));
        assert_eq!(read(0, 0), (Some(0), 0));
        assert_eq!(read(17, 4), (None, 17));
        assert_eq!(read(1000, 4), (None, 17));
        // First bytes already past the limit: nothing more is read.
        assert_eq!(read(1000, 20), (None, 20));
    }

    fn uri_paths(list: &[u8]) -> Vec<String> {
        uri_list_paths(list).into_iter().map(|p| p.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn a_uri_list_names_the_local_files_of_its_lines() {
        // CRLF or LF, comment lines and blank lines.
        assert_eq!(uri_paths(b"# copied\r\nfile:///home/a/one.svg\r\n\r\nfile:///home/a/two.png\n"), ["/home/a/one.svg", "/home/a/two.png"]);
        assert_eq!(uri_paths(b"file:///a.svg"), ["/a.svg"]);
        // Percent escapes are decoded once; `+` and an escaped `#` are part of the name.
        assert_eq!(uri_paths(b"file:///home/a/red%20image.png"), ["/home/a/red image.png"]);
        assert_eq!(uri_paths(b"file:///home/a/caf%C3%A9.svg\nfile:///home/a/caf\xC3\xA9.svg"), ["/home/a/café.svg", "/home/a/café.svg"]);
        assert_eq!(uri_paths(b"file:///a/%231+2.svg"), ["/a/#1+2.svg"]);
        assert_eq!(uri_paths(b"file:///a/100%2525.svg"), ["/a/100%25.svg"]);
        // No host, `localhost` in any case, and the short form name this machine; a fragment is
        // left out.
        assert_eq!(
            uri_paths(b"file://localhost/a.svg\nFILE://LocalHost/b.svg\nfile:/c.svg\nfile:///d.svg#page=2"),
            ["/a.svg", "/b.svg", "/c.svg", "/d.svg"]
        );
        // Other hosts and schemes, relative paths, queries, bad escapes, an escaped NUL, a name
        // that is not UTF-8 once decoded and a line that is not UTF-8 name no file.
        for uri in [
            &b"file://server/a.svg"[..],
            b"https://example.com/a.svg",
            b"file:a.svg",
            b"file://",
            b"file://localhost",
            b"file:///a.svg?x=1",
            b"file:///a%2",
            b"file:///a%zz.svg",
            b"file:///a%00b.svg",
            b"file:///a%FF.svg",
            b"file:///a\xFF.svg",
            b"/home/a/one.svg",
            b"#file:///a.svg",
        ] {
            assert!(uri_list_paths(uri).is_empty(), "{}", String::from_utf8_lossy(uri));
        }
        // The files beside a URI that names none are kept.
        assert_eq!(uri_paths(b"https://example.com/a.svg\r\nfile:///b.svg\r\n"), ["/b.svg"]);
        assert!(uri_list_paths(b"").is_empty());
    }

    #[test]
    fn a_uri_list_longer_than_the_limit_names_no_file() {
        assert_eq!(MAX_URIS, 1024);
        let list = |n: usize| (0..n).map(|i| format!("# file {i}\r\nfile:///f{i}.svg\r\n")).collect::<String>();
        // Comment lines don't count.
        assert_eq!(uri_list_paths(list(MAX_URIS).as_bytes()).len(), MAX_URIS);
        assert!(uri_list_paths(list(MAX_URIS + 1).as_bytes()).is_empty());
    }

    /// A copied file list of more than 1,024 files pastes none, before any file is looked at,
    /// wherever the list came from; 1,024 files paste the first that is art.
    #[test]
    fn a_copied_file_list_longer_than_the_limit_pastes_no_file() {
        let d = dir("many");
        let art = d.path().join("art.svg");
        std::fs::write(&art, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        let missing = |n: usize| (0..n).map(|i| d.path().join(format!("gone{i}.png"))).collect::<Vec<_>>();
        let last = [missing(MAX_URIS - 1), vec![art.clone()]].concat();
        assert_eq!(copied_file(last, &PASTE_ORDER).map(|f| f.mime), Some(SVG));
        // The art first: no file is opened past the count.
        let first = [vec![art.clone()], missing(MAX_URIS)].concat();
        assert!(copied_file(first, &PASTE_ORDER).is_none());
        assert!(copied_file([missing(MAX_URIS), vec![art]].concat(), &PASTE_ORDER).is_none());
    }

    /// Clipboard data is copied only when the size the clipboard gives is from 1 byte to the limit,
    /// and the copy is not asked for otherwise.
    #[test]
    fn clipboard_data_is_copied_only_when_its_size_fits() {
        let copy = |size: Option<usize>, got: usize| {
            let mut asked = false;
            let data = copy_within(size, 8, || {
                asked = true;
                Some(vec![1; got])
            });
            (data.map(|d| d.len()), asked)
        };
        assert_eq!(copy(Some(8), 8), (Some(8), true));
        assert_eq!(copy(Some(1), 1), (Some(1), true));
        for size in [None, Some(0), Some(9), Some(usize::MAX)] {
            assert_eq!(copy(size, 1), (None, false), "{size:?}");
        }
        // Data that comes to more than the limit after all is refused.
        assert_eq!(copy(Some(8), 9), (None, true));
        assert_eq!(MAX_BYTES, 64 << 20);
    }

    /// Device-independent bitmaps of more than [`MAX_BYTES`] are copied, up to [`MAX_DIB_BYTES`]
    /// for the two formats together; a format that does not fit in what is left is not asked for.
    #[test]
    fn a_dib_larger_than_other_formats_is_copied_up_to_its_own_limit() {
        // Each format has its size, header size, width and height; `bad` names an unreadable header.
        let copy_with = |formats: [(usize, u32, i32, i32); 2], bad: u32| {
            let mut asked = vec![];
            let dibs = copy_dibs(
                [1, 2],
                |id| Some(formats[id as usize - 1].0),
                |id, n| {
                    let (size, header, w, h) = formats[id as usize - 1];
                    if n == size {
                        asked.push(id);
                    }
                    let mut d = if id == bad { vec![] } else { dib(header, w, h, 32, 0, &[], &[]) };
                    d.resize(size.min(n), 0);
                    Some(d)
                },
            );
            (dibs.iter().map(Vec::len).collect::<Vec<_>>(), asked)
        };
        let copy = |formats: [(usize, u32, i32, i32); 2]| copy_with(formats, 0);
        // A 4097 × 4097 picture as a 32-bit DIB with a 40-byte header: just over MAX_BYTES.
        let just_over = 4 * 4097 * 4097 + 40;
        assert!(just_over > MAX_BYTES);
        let large = (just_over, 40, 4097, -4097);
        assert_eq!(copy([large, large]), (vec![just_over; 2], vec![1, 2]));
        // 8192 × 8192 with a BITMAPV5HEADER: the first format leaves no room for the second.
        let v5 = 4 * 8192 * 8192 + 124;
        let full = (v5, 124, 8192, -8192);
        assert_eq!(copy([full, full]), (vec![v5], vec![1]));
        let padded = (MAX_DIB_BYTES - 64, 124, 8192, -8192);
        assert_eq!(copy([padded, (64, 40, 1, 1)]), (vec![MAX_DIB_BYTES - 64, 64], vec![1, 2]));
        assert_eq!(copy([padded, (65, 40, 1, 1)]), (vec![MAX_DIB_BYTES - 64], vec![1]));
        // A first format over the limit is skipped and the second copied.
        assert_eq!(copy([(MAX_DIB_BYTES + 1, 124, 8192, -8192), (64, 40, 1, 1)]), (vec![64], vec![2]));
        // A first format whose header does not read leaves the whole limit to the second.
        assert_eq!(copy_with([full, full], 1), (vec![v5], vec![1, 2]));
        // A readable header with truncated rows also leaves the whole limit to the second.
        assert_eq!(copy([(v5 - 4, 124, 8192, -8192), full]), (vec![v5], vec![1, 2]));
    }

    /// A `get` for [`copy_dibs`] over the bitmaps in `held` (format `id` at `id - 1`): the first
    /// bytes of one are copied, and the whole of it is taken out of `held`.
    fn held_dibs<const N: usize>(mut held: [Option<Vec<u8>>; N]) -> impl FnMut(u32, usize) -> Option<Vec<u8>> {
        move |id, n| {
            let slot = &mut held[id as usize - 1];
            match slot {
                Some(d) if n < d.len() => Some(d[..n].to_vec()),
                _ => slot.take(),
            }
        }
    }

    /// A first format that the decoder's allocation limit refuses leaves the room to the second:
    /// an 8-bit 16384 × 16384 bitmap fits in [`MAX_DIB_BYTES`], but it decodes to 768 MiB of RGB.
    #[test]
    fn a_dib_over_the_decoders_allocation_limit_leaves_room_for_the_next() {
        let mut large = dib(40, 16384, -16384, 8, 0, &[0; 1024], &[]);
        large.resize(40 + 1024 + 16384 * 16384, 0);
        assert!(large.len() <= MAX_DIB_BYTES);
        assert!(dib_image(&large).is_none());
        let small = dib(40, 100, -100, 32, 0, &[], &[0; 4 * 100 * 100]);
        assert!(small.len() > MAX_DIB_BYTES - large.len());
        let (large_len, small_len) = (large.len(), small.len());
        let formats = [Some(large), Some(small)];
        let dibs = copy_dibs([1, 2], |id| Some([large_len, small_len][id as usize - 1]), held_dibs(formats));
        assert_eq!(dibs.iter().map(Vec::len).collect::<Vec<_>>(), [small_len]);
        assert_eq!(dib_image(&dibs[0]).unwrap().dimensions(), (100, 100));
    }

    /// A compressed bitmap is kept on its header while the clipboard is open, without decoding
    /// its pixels; one that then does not decode leaves the next kept format to paste.
    #[test]
    fn a_compressed_dib_is_kept_on_its_header_and_decoded_later() {
        let bad = dib(40, 2, 1, 8, 1, &[0; 1024], &[1, 0]);
        assert!(dib_image(&bad).is_none());
        let small = dib(40, 1, 1, 32, 0, &[], &bgra(&[RED]));
        let expected = dib_image(&small).unwrap();
        let (bad_len, small_len) = (bad.len(), small.len());
        let formats = [Some(bad), Some(small)];
        let dibs = copy_dibs([1, 2], |id| Some([bad_len, small_len][id as usize - 1]), held_dibs(formats));
        assert_eq!(dibs.iter().map(Vec::len).collect::<Vec<_>>(), [bad_len, small_len]);
        assert_eq!(dibs.into_iter().find_map(|d| dib_image(&d)), Some(expected));

        let valid = dib(40, 2, 1, 8, 1, &[0; 1024], &[2, 0, 0x00, 0x01]);
        let valid_len = valid.len();
        let dibs = copy_dibs([1], |_| Some(valid_len), held_dibs([Some(valid)]));
        assert_eq!(dibs.len(), 1);
        assert_eq!(dib_image(&dibs[0]).unwrap().dimensions(), (2, 1));
    }

    /// A compressed first format that will not decode does not take the room of an uncompressed
    /// second one, and a compressed one of more than [`MAX_BYTES`] is let go without being copied.
    #[test]
    fn compressed_dibs_leave_the_shared_budget_for_an_uncompressed_fallback() {
        let fallback_len = 4 * 8192 * 8192 + 124;
        assert!(fallback_len <= MAX_DIB_BYTES);
        for compressed_len in [8192, MAX_BYTES, MAX_BYTES + 1] {
            let mut bad = dib(124, 2, 1, 8, 1, &[0; 1024], &[0, 2, 3, 0]);
            bad.resize(compressed_len, 0);
            assert!(dib_decodes(&bad));
            assert!(dib_image(&bad).is_none());
            assert!(compressed_len + fallback_len > MAX_DIB_BYTES);
            let mut compressed = held_dibs([Some(bad)]);
            let mut asked = vec![];
            let dibs = copy_dibs(
                [1, 2],
                |id| Some(if id == 1 { compressed_len } else { fallback_len }),
                |id, n| {
                    if n > DIB_HEAD {
                        asked.push(id);
                    }
                    if id == 1 {
                        compressed(1, n)
                    } else {
                        let mut fallback = dib(124, 8192, -8192, 32, 0, &[], &[]);
                        fallback.resize(fallback_len.min(n), 0);
                        Some(fallback)
                    }
                },
            );
            let kept = dibs.iter().map(Vec::len).collect::<Vec<_>>();
            if compressed_len <= MAX_BYTES {
                assert_eq!(asked, [1, 2]);
                assert_eq!(kept, [compressed_len, fallback_len]);
            } else {
                assert_eq!(asked, [2]);
                assert_eq!(kept, [fallback_len]);
            }
        }
    }

    /// A compressed bitmap whose size is more than [`MAX_BYTES`] is refused on its header: only its
    /// first [`DIB_HEAD`] bytes are copied, even when the size fits in [`MAX_DIB_BYTES`].
    #[test]
    fn an_oversize_compressed_dib_is_refused_before_it_is_copied() {
        let header = dib(40, 2, 1, 8, 1, &[0; 1024], &[]);
        assert!(dib_compressed(&header));
        for size in [MAX_BYTES + 1, MAX_DIB_BYTES] {
            let mut asked = vec![];
            let dibs = copy_dibs(
                [1],
                |_| Some(size),
                |id, n| {
                    asked.push((id, n));
                    Some(header[..n.min(header.len())].to_vec())
                },
            );
            assert!(dibs.is_empty(), "{size}");
            assert_eq!(asked, [(1, DIB_HEAD)], "{size}");
        }
    }

    /// A bitmap that gives fewer header bytes than its size claims is refused before the rest of
    /// it is copied.
    #[test]
    fn a_dib_with_a_short_header_is_refused_before_it_is_copied() {
        let mut asked = vec![];
        let dibs = copy_dibs(
            [1],
            |_| Some(4096),
            |id, n| {
                asked.push((id, n));
                Some(vec![40, 0, 0])
            },
        );
        assert!(dibs.is_empty());
        assert_eq!(asked, [(1, DIB_HEAD)]);
    }

    /// A bitmap whose pixel data exceeds [`MAX_BYTES`] is copied and decoded on every platform.
    #[test]
    fn a_dib_with_pixels_larger_than_other_formats_is_copied_and_decoded() {
        let mut d = dib(40, 4097, -4097, 32, 0, &[], &[]);
        d.resize(40 + 4 * 4097 * 4097, 0);
        assert!(d.len() - 40 > MAX_BYTES);
        let size = d.len();
        let dibs = copy_dibs([1], |_| Some(size), held_dibs([Some(d)]));
        assert_eq!(dibs.len(), 1);
        let img = dib_image(&dibs[0]).unwrap();
        assert_eq!(img.dimensions(), (4097, 4097));
    }

    /// A device-independent bitmap is read as a BMP file in place: the 14-byte file header, then
    /// the bitmap, with seeks from the start, the end and the read position.
    #[test]
    fn a_dib_reads_as_a_bmp_file_without_a_copy() {
        use std::io::{BufRead, Seek, SeekFrom};

        let d = dib(40, 1, 1, 32, 0, &[], &bgra(&[RED]));
        let mut file = dib_file(&d).unwrap();
        let mut all = vec![];
        file.read_to_end(&mut all).unwrap();
        assert_eq!(&all[..2], b"BM");
        assert_eq!(u32::from_le_bytes(all[2..6].try_into().unwrap()) as usize, all.len());
        assert_eq!(u32::from_le_bytes(all[10..14].try_into().unwrap()), 14 + 40);
        assert_eq!(&all[14..], &d[..]);
        assert_eq!(file.fill_buf().unwrap(), b"");
        assert_eq!(file.seek(SeekFrom::Start(12)).unwrap(), 12);
        assert_eq!(file.fill_buf().unwrap(), &all[12..14]);
        file.consume(2);
        assert_eq!(file.fill_buf().unwrap(), &d[..]);
        assert_eq!(file.seek(SeekFrom::End(-4)).unwrap(), all.len() as u64 - 4);
        let mut last = [0; 8];
        assert_eq!(file.read(&mut last).unwrap(), 4);
        assert_eq!(&last[..4], &all[all.len() - 4..]);
        assert_eq!(file.seek(SeekFrom::Current(-6)).unwrap(), all.len() as u64 - 6);
        assert!(file.seek(SeekFrom::Current(-(all.len() as i64))).is_err());
        // Past the end it reads nothing.
        file.seek(SeekFrom::Start(all.len() as u64 + 10)).unwrap();
        assert_eq!(file.read(&mut last).unwrap(), 0);
    }

    /// The UTF-8 that UTF-16 text comes to is bounded from the UTF-16 block's size alone, before
    /// the text is converted: a block that could pass the limit as UTF-8 is not read.
    #[test]
    fn text_is_bounded_by_what_its_utf8_could_come_to() {
        for text in ["", "a", "\u{20ac}\u{20ac}\u{20ac}", "\u{1f600}", "a\u{20ac}\u{1f600}\u{ffff}"] {
            let utf16 = text.encode_utf16().count() * 2;
            assert!(utf8_most(utf16) >= text.len(), "{text:?}");
        }
        // Every code unit at 3 bytes of UTF-8: the bound is exact.
        assert_eq!(utf8_most("\u{20ac}\u{20ac}".encode_utf16().count() * 2), "\u{20ac}\u{20ac}".len());
        let copied = |utf16: usize| copy_within(Some(utf8_most(utf16)), MAX_BYTES, || Some(vec![])).is_some();
        assert!(copied(MAX_BYTES / 3 * 2));
        assert!(!copied(MAX_BYTES / 3 * 2 + 2));
        assert!(!copied(MAX_BYTES));
        assert_eq!(utf8_most(usize::MAX), usize::MAX);
    }

    /// A listed Windows text format can fail to render. A later format can still be read.
    #[test]
    fn unreadable_windows_text_reports_an_error_and_allows_later_formats() {
        let unreadable = || read_windows_text(true, || Some(2), || None);
        assert!(unreadable().is_err());
        assert!(read_windows_text(true, || None, || panic!("the size is unknown")).is_err());
        assert_eq!(read_windows_text(false, || panic!("text is absent"), || panic!("text is absent")), Ok(None));
        assert_eq!(read_windows_text(true, || Some(2), || Some(vec![])), Ok(None));
        assert_eq!(read_windows_text(true, || Some(MAX_BYTES), || panic!("UTF-8 would exceed the limit")), Ok(None));
        assert_eq!(first_read([TEXT, PNG], |mime| if mime == TEXT { unreadable() } else { Ok(Some(vec![1])) }), Ok(Some(vec![1])));
        assert!(first_read([TEXT, PNG], |mime| if mime == TEXT { unreadable() } else { Ok(None) }).is_err());
    }

    /// A Windows file list (CF_HDROP) of `names`: a DROPFILES header, the names in UTF-16 or one
    /// byte a character, each ended by a NUL, and one more NUL.
    fn drop_files(names: &[&str], wide: bool) -> Vec<u8> {
        let mut block = vec![];
        block.extend(20u32.to_le_bytes());
        block.extend([0u8; 12]);
        block.extend(u32::from(wide).to_le_bytes());
        for name in names.iter().copied().chain([""]) {
            for unit in name.encode_utf16().chain([0]) {
                if wide {
                    block.extend(unit.to_le_bytes());
                } else {
                    block.push(unit as u8);
                }
            }
        }
        block
    }

    /// Count both encodings before extracting any paths, with a separate result for a bad header.
    #[test]
    fn a_windows_file_list_is_counted_before_its_names_are_read() {
        let names = |n: usize| (0..n).map(|i| format!("C:\\art\\{i}.svg")).collect::<Vec<_>>();
        for wide in [true, false] {
            let list = |n: usize| drop_files(&names(n).iter().map(String::as_str).collect::<Vec<_>>(), wide);
            assert_eq!(drop_files_within(&list(MAX_URIS), MAX_URIS), Some(true), "{wide}");
            assert_eq!(drop_files_within(&list(MAX_URIS + 1), MAX_URIS), Some(false), "{wide}");
            assert_eq!(drop_files_within(&list(0), MAX_URIS), Some(true), "{wide}");
            // Names past the list's closing NUL are not counted.
            let mut ended = list(2);
            ended.extend(list(MAX_URIS + 1).get(20..).unwrap());
            assert_eq!(drop_files_within(&ended, 2), Some(true), "{wide}");
            // A list cut short counts the names it holds.
            assert_eq!(drop_files_within(&list(3)[..list(3).len() - 4], 2), Some(false), "{wide}");
        }
        // A header cut short, or names that would start past the block's end.
        assert_eq!(drop_files_within(&drop_files(&["a"], true)[..19], MAX_URIS), None);
        let mut past = drop_files(&["a"], true);
        past[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(drop_files_within(&past, MAX_URIS), None);
    }

    /// Read errors on a listed Windows file list are distinct from absent or oversized lists.
    #[test]
    fn an_unreadable_windows_file_list_reports_an_error() {
        let block = drop_files(&["a.svg"], true);
        let size = || Some(block.len());
        let copy = || Some(block.clone());
        let no_paths = || panic!("the file names should not be read");
        assert!(read_windows_file_list(true, || None, || panic!("the size is unknown"), no_paths).is_err());
        assert!(read_windows_file_list(true, size, || None, no_paths).is_err());
        assert!(read_windows_file_list(true, size, copy, || None).is_err());
        assert!(read_windows_file_list(true, || Some(1), || Some(vec![0]), no_paths).is_err());
        assert!(read_windows_file_list(false, || panic!("no list"), || panic!("no list"), no_paths).unwrap().is_empty());
        let large = || panic!("the block exceeds the limit");
        assert!(read_windows_file_list(true, || Some(MAX_BYTES + 1), large, no_paths).unwrap().is_empty());
        let over = drop_files(&["a.svg"; MAX_URIS + 1], true);
        assert!(read_windows_file_list(true, || Some(over.len()), || Some(over.clone()), no_paths).unwrap().is_empty());
        assert_eq!(read_windows_file_list(true, size, copy, || Some(vec!["a.svg".into()])).unwrap(), [PathBuf::from("a.svg")]);
    }

    /// A failed Windows file list takes precedence only if the clipboard opens and no format reads.
    #[test]
    fn windows_paste_tries_other_formats_after_a_file_list_error() {
        let files = || Err(ClipboardReadError::from("file list error"));
        assert!(
            matches!(read_windows_paste(&[SVG], files, || Ok(None)), Err(ClipboardReadError::Read(ClipboardError::Other(why))) if why == "file list error")
        );
        assert!(matches!(
            read_windows_paste(&[SVG], files, || Err("format error".into())),
            Err(ClipboardReadError::Read(ClipboardError::Other(why))) if why == "file list error"
        ));
        let bitmap = || Ok(Some(ClipboardRead::Later(Box::new(|| Err("decode error".into())))));
        let read = read_windows_paste(&[BITMAP], files, bitmap).unwrap().unwrap();
        assert_eq!(read.flavour().err().as_deref(), Some("file list error"));
        let text = || Ok(Some(ClipboardRead::Now(Flavour { mime: TEXT, data: b"text".to_vec() })));
        let no_files = || panic!("only text was requested");
        assert!(matches!(read_windows_paste(&[SVG, TEXT], files, text), Ok(Some(ClipboardRead::Now(f))) if f.mime == TEXT));
        assert!(matches!(read_windows_paste(&[TEXT], no_files, text), Ok(Some(ClipboardRead::Now(f))) if f.mime == TEXT));
        assert!(matches!(
            read_windows_paste(&[SVG], files, || Err(ClipboardError::Busy.into())),
            Err(ClipboardReadError::Read(ClipboardError::Busy))
        ));
        assert!(matches!(
            read_windows_paste(&[SVG], || Err(ClipboardError::Busy.into()), || panic!("the clipboard did not open")),
            Err(ClipboardReadError::Read(ClipboardError::Busy))
        ));
    }

    #[test]
    fn windows_offer_invalidation_overrides_a_saved_file_error() {
        let result = read_windows_paste(&[SVG], || Err("file list error".into()), || Err(ClipboardReadError::OfferChanged));
        assert!(matches!(result, Err(ClipboardReadError::OfferChanged)));
    }

    #[test]
    fn windows_offer_invalidation_remains_typed_on_the_worker() {
        let mut read = read_on_any_thread_later(true, |_| Err(ClipboardReadError::OfferChanged), |_| u64::MAX).unwrap();
        assert!(matches!(read(&[SVG]), Err(ClipboardReadError::OfferChanged)));
    }

    #[test]
    fn windows_ui_open_shares_the_retry_budget_between_lock_and_system() {
        use std::cell::Cell;
        use std::time::Duration;

        for open_after in [2, 9] {
            let clock = Cell::new(Duration::ZERO);
            let mut locks = 0;
            let mut opens = 0;
            let result = open_ui_clipboard(
                false,
                || {
                    locks += 1;
                    (locks == 9).then_some(())
                },
                || {
                    opens += 1;
                    (opens == open_after).then_some(())
                },
                || clock.get(),
                |delay| clock.set(clock.get() + delay),
            );
            if open_after == 2 {
                assert_eq!(result, Ok(((), ())));
            } else {
                assert!(matches!(result, Err(ClipboardError::Busy)));
            }
            assert!(opens < locks);
        }
    }

    #[test]
    fn windows_snapshot_open_does_not_retry_either_stage() {
        use std::time::Duration;

        for held in [false, true] {
            let mut locks = 0;
            let mut opens = 0;
            let result = open_ui_clipboard(
                true,
                || {
                    locks += 1;
                    held.then_some(())
                },
                || {
                    opens += 1;
                    None::<()>
                },
                || Duration::ZERO,
                |_| panic!("snapshot must not wait"),
            );
            assert!(matches!(result, Err(ClipboardError::Busy)));
            assert_eq!(locks, 1);
            assert_eq!(opens, usize::from(held));
        }
    }

    #[test]
    fn gnome_files_list_names_its_files_after_copy_or_cut() {
        let paths = |list: &[u8]| gnome_copied_paths(list).into_iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(paths(b"copy\nfile:///a.svg\nfile:///b%20c.png"), ["/a.svg", "/b c.png"]);
        assert_eq!(paths(b"cut\r\nfile:///a.svg\r\n"), ["/a.svg"]);
        // Another first line, none, or no files.
        for list in [&b"move\nfile:///a.svg"[..], b"file:///a.svg\nfile:///b.svg", b"copy", b"", b"Copy\nfile:///a.svg"] {
            assert!(gnome_copied_paths(list).is_empty(), "{}", String::from_utf8_lossy(list));
        }
    }

    /// A DIB of `w`×`h` pixels (top row first when `h` is negative): a `header`-byte header (40,
    /// or 124 for a BITMAPV5HEADER with BGRA masks), `extra` (the masks after a 40-byte header, a
    /// colour table), then `rows`, each padded to 4 bytes.
    fn dib(header: u32, w: i32, h: i32, bits: u16, compression: u32, extra: &[u8], rows: &[u8]) -> Vec<u8> {
        let mut d = vec![];
        d.extend(header.to_le_bytes());
        d.extend(w.to_le_bytes());
        d.extend(h.to_le_bytes());
        d.extend(1u16.to_le_bytes());
        d.extend(bits.to_le_bytes());
        d.extend(compression.to_le_bytes());
        d.extend((rows.len() as u32).to_le_bytes());
        // 96 ppi, every colour of the table used.
        d.extend([3780u32, 3780, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
        if header == 124 {
            d.extend([0x00FF_0000u32, 0xFF00, 0xFF, 0xFF00_0000, 0x7352_4742].iter().flat_map(|v| v.to_le_bytes()));
            d.resize(124, 0);
        }
        d.extend_from_slice(extra);
        d.extend_from_slice(rows);
        d
    }

    /// 32-bit BGRA rows of `px` (top row first).
    fn bgra(px: &[[u8; 4]]) -> Vec<u8> {
        px.iter().flat_map(|[r, g, b, a]| [*b, *g, *r, *a]).collect()
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn pixels(img: &image::RgbaImage) -> Vec<[u8; 4]> {
        img.pixels().map(|p| p.0).collect()
    }

    #[test]
    #[cfg(windows)]
    fn dib_fallback_captures_both_formats_before_decoding() {
        use clipboard_win::formats::{CF_DIB, CF_DIBV5};

        let valid = dib(40, 1, 1, 32, 0, &[], &bgra(&[RED]));
        let valid_len = valid.len();
        let mut captured = Vec::new();
        let get = |id: u32| match id {
            CF_DIBV5 => Some(vec![40, 0, 0]),
            CF_DIB => Some(valid.clone()),
            _ => None,
        };
        // A copy of the first `n` bytes at most.
        let first = |id: u32, n: usize| {
            get(id).map(|mut d| {
                d.truncate(n);
                d
            })
        };
        let read = win::read_dibs(
            |id| get(id).map(|d| d.len()),
            |id, n| {
                captured.push((id, n));
                first(id, n)
            },
        )
        .unwrap()
        .unwrap();
        // The 3-byte first format is copied whole with its header bytes, the second after them.
        assert_eq!(captured, [(CF_DIBV5, 3), (CF_DIB, DIB_HEAD), (CF_DIB, valid_len)]);
        let flavour = read.flavour().unwrap().unwrap();
        assert_eq!(flavour.mime, PNG);
        assert_eq!(pixels(&decode_png(&flavour.data).unwrap()), [RED]);
        // A bitmap larger than the limit is not copied, and the other one still pastes.
        captured.clear();
        let read = win::read_dibs(
            |id| if id == CF_DIBV5 { Some(MAX_DIB_BYTES + 1) } else { get(id).map(|d| d.len()) },
            |id, n| {
                captured.push((id, n));
                first(id, n)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(captured, [(CF_DIB, DIB_HEAD), (CF_DIB, valid_len)]);
        assert_eq!(read.flavour().unwrap().map(|f| f.mime), Some(PNG));
        // A first one that claims the whole limit but gives fewer header bytes is refused before
        // it is copied, and leaves room for the second, which pastes.
        captured.clear();
        let read = win::read_dibs(
            |id| if id == CF_DIBV5 { Some(MAX_DIB_BYTES) } else { get(id).map(|d| d.len()) },
            |id, n| {
                captured.push((id, n));
                first(id, n)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(captured, [(CF_DIBV5, DIB_HEAD), (CF_DIB, DIB_HEAD), (CF_DIB, valid_len)]);
        assert_eq!(read.flavour().unwrap().map(|f| f.mime), Some(PNG));
    }

    /// A bitmap that none of the formats decodes, and one whose every format is over the limit,
    /// can't be read: the read says so instead of reading nothing. A clipboard without a bitmap
    /// reads nothing.
    #[test]
    #[cfg(windows)]
    fn a_dib_that_cant_be_read_is_an_error_not_nothing() {
        use clipboard_win::formats::CF_DIBV5;

        let broken = |id: u32| (id == CF_DIBV5).then(|| vec![40, 0, 0]);
        let unread = win::read_dibs(|id| broken(id).map(|d| d.len()), |id, _| broken(id));
        assert!(unread.is_err(), "a bitmap whose header doesn't read is an error");
        // A compressed bitmap is kept on its header; its pixels that don't decode are an error.
        let compressed = |id: u32| (id == CF_DIBV5).then(|| dib(40, 2, 1, 8, 1, &[0; 1024], &[1, 0]));
        let first = |id: u32, n: usize| {
            compressed(id).map(|mut d| {
                d.truncate(n);
                d
            })
        };
        let read = win::read_dibs(|id| compressed(id).map(|d| d.len()), first).unwrap().unwrap();
        assert!(read.flavour().is_err(), "a bitmap that doesn't decode is an error");
        let over = win::read_dibs(|id| (id == CF_DIBV5).then_some(MAX_DIB_BYTES + 1), |_, _| panic!("not copied"));
        assert!(over.is_err(), "a bitmap over the limit is an error");
        let none = win::read_dibs(|_| None, |_, _| panic!("not copied"));
        assert!(matches!(none, Ok(None)), "no bitmap reads nothing");
        // A bitmap the clipboard reports a size for but gives no data for can't be read either.
        let lost = win::read_dibs(|id| (id == CF_DIBV5).then_some(3), |_, _| None);
        assert!(lost.is_err(), "a bitmap that can't be copied is an error");
    }

    #[test]
    fn clipboard_read_uses_later_data_or_keeps_the_first_error() {
        let read = |mime| match mime {
            SVG => Err("SVG read failed"),
            PDF => Err("PDF read failed"),
            TEXT => Ok(Some("readable text")),
            _ => Ok(None),
        };
        assert_eq!(first_read([SVG, EMF, TEXT], read), Ok(Some("readable text")));
        assert_eq!(first_read([SVG, EMF], read), Err("SVG read failed"));
        assert_eq!(first_read([EMF, BITMAP], read), Ok(None));
        assert_eq!(first_read([SVG, PDF], read), Err("SVG read failed"));
    }

    #[test]
    fn a_screenshot_dib_pastes_opaque_and_upright() {
        // CF_DIB as screenshots copy it: 32-bit BI_RGB, bottom row first, the fourth byte zero.
        let rows = bgra(&[[0, 0, 255, 0], [0, 0, 255, 0], [255, 0, 0, 0], [255, 0, 0, 0]]);
        let img = dib_image(&dib(40, 2, 2, 32, 0, &[], &rows)).unwrap();
        assert_eq!(pixels(&img), [RED, RED, BLUE, BLUE]);
        // The same bitmap with an alpha mask (CF_DIBV5), alpha still zero throughout: opaque too.
        let img = dib_image(&dib(124, 2, -2, 32, 3, &[], &bgra(&[[255, 0, 0, 0]; 4]))).unwrap();
        assert_eq!(pixels(&img), [RED; 4]);
    }

    #[test]
    fn a_dibv5_keeps_its_alpha_top_down() {
        // A negative height: top row first.
        let rows = bgra(&[[255, 0, 0, 128], [255, 0, 0, 128], [0, 0, 255, 0], [0, 0, 255, 255]]);
        let img = dib_image(&dib(124, 2, -2, 32, 3, &[], &rows)).unwrap();
        assert_eq!(pixels(&img), [[255, 0, 0, 128], [255, 0, 0, 128], [0, 0, 255, 0], BLUE]);
    }

    #[test]
    fn masks_and_colour_tables_come_before_the_pixels() {
        // BI_BITFIELDS after a 40-byte header: three masks between it and the pixels.
        let masks: Vec<u8> = [0x00FF_0000u32, 0xFF00, 0xFF].iter().flat_map(|v| v.to_le_bytes()).collect();
        let img = dib_image(&dib(40, 1, 1, 32, 3, &masks, &bgra(&[[0, 0, 255, 0]]))).unwrap();
        assert_eq!(pixels(&img), [BLUE]);
        // 8-bit, two colours used, rows padded to 4 bytes, bottom row first.
        let mut table = bgra(&[RED, BLUE]);
        table[3] = 0;
        let mut d = dib(40, 3, 2, 8, 0, &table, &[1, 1, 1, 0, 0, 1, 0, 0]);
        d[32..36].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(pixels(&dib_image(&d).unwrap()), [RED, BLUE, RED, BLUE, BLUE, BLUE]);
        // 24-bit, rows padded.
        let img = dib_image(&dib(40, 1, 2, 24, 0, &[], &[255, 0, 0, 0, 0, 0, 255, 0])).unwrap();
        assert_eq!(pixels(&img), [RED, BLUE]);
    }

    #[test]
    fn untrusted_dibs_are_refused_not_trusted() {
        let one = bgra(&[RED]);
        // Row padding, masks and color tables count toward the bytes required before copying.
        let masks: Vec<u8> = [0x00FF_0000u32, 0xFF00, 0xFF].iter().flat_map(|v| v.to_le_bytes()).collect();
        for mut d in [dib(40, 1, 1, 24, 0, &[], &[0; 4]), dib(40, 1, -1, 32, 3, &masks, &one), dib(40, 1, 1, 8, 0, &[0; 1024], &[0; 4])] {
            assert!(dib_decodes(&d));
            d.pop();
            assert!(!dib_decodes(&d));
        }
        // Too large a side (the pixels aren't even there), cut short, a header or a colour count
        // out of range, no pixels.
        assert!(dib_image(&dib(40, MAX_SIDE as i32 + 1, 1, 32, 0, &[], &one)).is_none());
        assert!(dib_image(&dib(40, 1, -(MAX_SIDE as i32) - 1, 32, 0, &[], &one)).is_none());
        assert!(dib_image(&dib(40, 4096, 4096, 32, 0, &[], &one)).is_none());
        assert!(dib_image(&[40, 0, 0]).is_none());
        assert!(dib_image(&[]).is_none());
        let mut d = dib(40, 1, 1, 32, 0, &[], &one);
        d[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(dib_image(&d).is_none());
        let mut d = dib(40, 1, 1, 8, 0, &[], &[0; 4]);
        d[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(dib_file(&d).is_none());
        assert!(dib_image(&dib(40, 1, 1, 32, 0, &[], &[])).is_none());
        assert!(dib_image(&dib(40, 0, 0, 32, 0, &[], &[])).is_none());
    }

    /// On Windows an app that renders its data only when asked for it (delayed rendering) keeps
    /// the reader waiting until it has: a paste's read asks only whether the clipboard holds the
    /// format at once, and reads it on the thread that runs the work.
    #[test]
    fn a_read_on_any_thread_waits_for_the_owner_in_its_work() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let read_ran = Arc::new(AtomicBool::new(false));
        let ran = read_ran.clone();
        let mut later = read_on_any_thread_later(
            true,
            move |m| {
                assert_eq!(m, [BITMAP]);
                ran.store(true, Ordering::SeqCst);
                Ok(Some(ClipboardRead::Now(Flavour { mime: PNG, data: png(3, 2) })))
            },
            |_| u64::MAX,
        )
        .expect("the clipboard holds a bitmap");
        assert!(!read_ran.load(Ordering::SeqCst), "the clipboard is read in the work, not before it comes back");
        let flavor = std::thread::spawn(move || later(&[BITMAP, "text/html"])).join().unwrap().unwrap().expect("the work reads the bitmap");
        assert!(read_ran.load(Ordering::SeqCst));
        assert_eq!((&*flavor.mime, flavor.data), (PNG, png(3, 2)));

        // Nothing to read: no work, and the clipboard is not read.
        let none = read_on_any_thread_later(false, |_| panic!("nothing is held to read"), |_| u64::MAX);
        assert!(none.is_none());
        // A flavor over the limit is an error from the work.
        let large = read_on_any_thread_later(true, |_| Ok(Some(ClipboardRead::Now(Flavour { mime: TEXT, data: b"abc".to_vec() }))), |_| 2);
        assert_eq!(large.expect("text is held")(&[TEXT]).unwrap_err().to_string(), ClipboardError::TooLarge { limit: 2 }.to_string());
    }

    /// Sequence numbers that our own reads saw an owner's delayed rendering advance through keep
    /// the offer a queued paste captured; a new copy, or another owner, does not.
    #[test]
    fn delayed_rendering_keeps_the_offer_for_queued_reads() {
        let stamp = |sequence| ClipboardStamp { sequence, owner: Some(1), formats: None };
        let rendered = Some((stamp(10), 12));
        assert!(same_offer(&stamp(10), &stamp(12), rendered.as_ref()));
        assert!(same_offer(&stamp(11), &stamp(12), rendered.as_ref()));
        assert!(same_offer(&stamp(12), &stamp(12), None));
        assert!(!same_offer(&stamp(10), &stamp(13), rendered.as_ref()));
        assert!(!same_offer(&stamp(9), &stamp(12), rendered.as_ref()));
        assert!(!same_offer(&stamp(10), &ClipboardStamp { owner: Some(2), ..stamp(12) }, rendered.as_ref()));
        assert!(same_offer(&stamp(u32::MAX), &stamp(1), Some(&(stamp(u32::MAX), 1))));
    }

    #[test]
    fn queued_reads_require_a_retry_when_another_reader_renders_the_offer() {
        let stamp = |sequence, formats| ClipboardStamp { sequence, owner: Some(1), formats: Some(formats) };
        let copied = stamp(10, vec![1, 2]);
        assert!(same_offer(&copied, &stamp(10, vec![1, 2]), None));
        assert!(!same_offer(&copied, &stamp(12, vec![1, 2]), None));
        assert!(same_offer(&copied, &stamp(12, vec![1, 2]), Some(&(stamp(10, vec![1, 2]), 12))));
        assert!(!same_offer(&copied, &stamp(12, vec![1, 3]), None));
        assert!(!same_offer(&copied, &stamp(12, vec![2, 1]), None));
    }

    #[test]
    fn a_second_copy_from_the_same_owner_with_identical_formats_is_rejected() {
        let stamp = |sequence| ClipboardStamp { sequence, owner: Some(1), formats: Some(vec![1, 2]) };
        let copied = stamp(10);
        let rendered = Some((stamp(10), 12));
        assert!(!same_offer(&copied, &stamp(13), rendered.as_ref()));
    }

    #[test]
    fn an_internal_paste_skips_the_busy_system_clipboard() {
        let ours = Some(10);
        let internal: Option<DeferredClipboardRead> = prepare_external_offer(10, ours, || panic!("an internal paste must skip the system clipboard"));
        assert!(internal.is_none());

        let mut external = prepare_external_offer(11, ours, || read_on_any_thread_later(true, |_| Err(ClipboardError::Busy.into()), |_| u64::MAX))
            .unwrap_or_else(|| panic!("a different sequence must prepare a system clipboard read"));
        let Err(error) = external(&[BITMAP]) else { panic!("the external read must report contention") };
        assert_eq!(error.to_string(), ClipboardError::Busy.to_string());
    }

    #[test]
    fn a_busy_deferred_read_returns_an_error() {
        let mut read = read_on_any_thread_later(true, |_| Err(ClipboardError::Busy.into()), |_| u64::MAX).expect("the clipboard has an offer");
        let Err(error) = read(&[BITMAP]) else { panic!("the busy read must fail") };
        assert_eq!(error.to_string(), ClipboardError::Busy.to_string());
    }
}
