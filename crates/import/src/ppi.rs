//! Image resolution metadata (pixels per inch): PNG `pHYs`, JPEG JFIF density or EXIF, TIFF and
//! WebP and JPEG XL EXIF resolution tags, BMP pixels per metre, a Photoshop document's ResolutionInfo, a PCX
//! header's HDpi and VDpi, JP2 capture and display resolution boxes, or a HEIF image's EXIF
//! resolution tags. Place
//! sizes an image by it (72 ppi when the file has none); images converted to PNG on import keep it
//! as a `pHYs` chunk. The formats the image decoder reads are read by [`vectorcraft_doc::ppi`].

use std::cell::{Cell, RefCell};
use std::ops::Range;

use vectorcraft_doc::ppi::{in_range, tiff, tiff_at};
pub use vectorcraft_doc::ppi::{png_chunks, with_png_resolution};
use vectorcraft_doc::source::{Source, SourceError};

use super::boxparts::MAX_ENTRIES;
use super::window::Window;

/// Points per pixel of a raster image at the resolution it declares (72 ppi when none).
pub fn pt_per_px(ppi: Option<(f64, f64)>) -> (f64, f64) {
    let (x, y) = ppi.unwrap_or((72.0, 72.0));
    (72.0 / x, 72.0 / y)
}

const INCH_M: f64 = 0.0254;

/// [`resolution`] of a PSD or PSB file.
pub(super) fn psd_resolution(file: &super::psdsource::PsdSource<'_>) -> Option<(f64, f64)> {
    super::psdread::resolution(file).filter(in_range)
}

/// The resolution a file declares as (horizontal, vertical) ppi; `None` when it declares none (or
/// only an aspect ratio), and for an AVIF file, whose resolution [`super::avifread::decode`] gives
/// with its pixels.
pub fn resolution(bytes: &[u8]) -> Option<(f64, f64)> {
    if vectorcraft_doc::ppi::reads(bytes) {
        return vectorcraft_doc::ppi::resolution(bytes);
    }
    let r = if super::jxlread::is_jxl(bytes) {
        jxl(Source::Borrowed(bytes)).ok().and_then(|found| found.ppi)
    } else if super::psdread::is_psd(bytes) {
        return psd_resolution(&bytes.into());
    } else if super::pcxread::is_pcx(bytes) {
        super::pcxread::resolution(bytes)
    } else if super::jp2read::is_jpeg2000(bytes) {
        jp2(bytes)
    } else if super::heifread::is_heif(bytes) {
        super::heifread::with_exif(bytes, tiff)
    } else {
        None
    };
    r.filter(in_range)
}

fn jp2_axis(n: u16, d: u16, e: i8) -> Option<f64> {
    if d == 0 {
        return None;
    }
    let ppi = f64::from(n) / f64::from(d) * 10f64.powi(i32::from(e)) * INCH_M;
    (ppi.is_finite() && (1.0..=100_000.0).contains(&ppi)).then_some(ppi)
}

/// JP2 resolution is independent on each axis. A valid display (`resd`) value, the resolution the
/// image is meant to be reproduced at, wins over a capture (`resc`) value whichever box comes first;
/// the capture value is used for an axis with no valid display value. Within one box type, later
/// boxes replace earlier valid values for that axis; an invalid later axis leaves the earlier value intact.
fn jp2(b: &[u8]) -> Option<(f64, f64)> {
    if !b.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n") {
        return Some((72.0, 72.0));
    }
    // [capture, display], each (x, y).
    let mut found = [(None, None); 2];
    for (_, header) in super::jp2read::boxes(b).filter(|(ty, _)| *ty == b"jp2h") {
        for (_, res) in super::jp2read::boxes(header).filter(|(ty, _)| *ty == b"res ") {
            for (ty, data) in super::jp2read::boxes(res).filter(|(ty, _)| *ty == b"resc" || *ty == b"resd") {
                let Some([vn0, vn1, vd0, vd1, hn0, hn1, hd0, hd1, ve, he]): Option<[u8; 10]> = data.get(..10).and_then(|v| v.try_into().ok()) else {
                    continue;
                };
                let (x, y) = &mut found[usize::from(ty == b"resd")];
                if let Some(value) = jp2_axis(u16::from_be_bytes([hn0, hn1]), u16::from_be_bytes([hd0, hd1]), he as i8) {
                    *x = Some(value);
                }
                if let Some(value) = jp2_axis(u16::from_be_bytes([vn0, vn1]), u16::from_be_bytes([vd0, vd1]), ve as i8) {
                    *y = Some(value);
                }
            }
        }
    }
    let [(cx, cy), (dx, dy)] = found;
    Some((dx.or(cx).unwrap_or(72.0), dy.or(cy).unwrap_or(72.0)))
}

/// The resolution of a JPEG XL file.
#[derive(Debug, Default, PartialEq)]
pub(super) struct JxlResolution {
    /// The tags in the first `Exif` box of the container.
    pub(super) ppi: Option<(f64, f64)>,
    /// The first [`MAX_ENTRIES`] boxes after the signature have no `Exif` box, and more boxes follow that
    /// were not looked at.
    pub(super) unfinished: bool,
}

/// The resolution of the JPEG XL file `source`.
pub(super) fn jxl(source: Source<'_>) -> Result<JxlResolution, SourceError> {
    if !source.head().starts_with(&super::jxlread::CONTAINER) {
        return Ok(JxlResolution::default());
    }
    let mut exif = None;
    let mut count = 0;
    let mut unfinished = false;
    super::boxparts::each_box(source, super::jxlread::CONTAINER.len() as u64, |b| {
        count += 1;
        unfinished = count > MAX_ENTRIES;
        let cut_short = b.end > source.len();
        exif = Some(b).filter(|b| &b.kind == b"Exif" && !cut_short && !unfinished);
        exif.is_none() && !cut_short && !unfinished
    })?;
    let ppi = exif.map(|exif| exif_resolution(source, exif.data..exif.end)).transpose()?.flatten();
    Ok(JxlResolution { ppi, unfinished })
}

/// The resolution tags of the EXIF block at `block` of `source`, behind the offset of the TIFF
/// structure in it. Only the structure's header, its first directory and the values are read,
/// whatever the block holds besides.
fn exif_resolution(source: Source<'_>, block: Range<u64>) -> Result<Option<(f64, f64)>, SourceError> {
    let mut window = Window::new(source);
    let whole_offset = block.end.saturating_sub(block.start) >= 4;
    let Some(offset) = window.array::<4>(block.start)?.filter(|_| whole_offset) else { return Ok(None) };
    let start = block.start + 4 + u64::from(u32::from_be_bytes(offset));
    let (window, fault) = (RefCell::new(window), Cell::new(None));
    let found = tiff_at(&|at, out| {
        let within = |at: &u64| at.checked_add(out.len() as u64).is_some_and(|end| end <= block.end);
        let Some(at) = start.checked_add(at as u64).filter(within) else { return false };
        match window.borrow_mut().get(at, out.len()) {
            Ok(Some(bytes)) => {
                out.copy_from_slice(bytes);
                true
            }
            Ok(None) => false,
            Err(e) => {
                fault.set(Some(e));
                false
            }
        }
    });
    fault.into_inner().map_or(Ok(found.filter(in_range)), Err)
}
