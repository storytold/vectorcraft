//! Image resolution metadata (pixels per inch): PNG `pHYs`, JPEG JFIF density or EXIF, TIFF and
//! WebP and JPEG XL EXIF resolution tags, BMP pixels per metre, a Photoshop document's ResolutionInfo, a PCX
//! header's HDpi and VDpi, JP2 capture and display resolution boxes, or a HEIF image's EXIF
//! resolution tags. Place
//! sizes an image by it (72 ppi when the file has none); images converted to PNG on import keep it
//! as a `pHYs` chunk. The formats the image decoder reads are read by [`vectorcraft_doc::ppi`].

use vectorcraft_doc::ppi::{in_range, tiff};
pub use vectorcraft_doc::ppi::{png_chunks, with_png_resolution};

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
        jxl(bytes)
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

/// `n` bytes at `at` (`None` past the end; offsets come from the file, so no overflow either).
fn slice(b: &[u8], at: usize, n: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(n)?)
}
fn bytes<const N: usize>(b: &[u8], at: usize) -> Option<[u8; N]> {
    slice(b, at, N)?.try_into().ok()
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    bytes(b, at).map(u32::from_be_bytes)
}

fn jxl(b: &[u8]) -> Option<(f64, f64)> {
    if !b.starts_with(&[0, 0, 0, 12, b'J', b'X', b'L', b' ', 13, 10, 135, 10]) {
        return None;
    }
    let mut at = 12;
    while at < b.len() {
        let size = be32(b, at)?;
        let ty = slice(b, at.checked_add(4)?, 4)?;
        let (header, len) = match size {
            0 => (8, b.len().checked_sub(at)?),
            1 => (16, usize::try_from(u64::from_be_bytes(bytes(b, at.checked_add(8)?)?)).ok()?),
            _ => (8, size as usize),
        };
        if len < header {
            return None;
        }
        let payload = slice(b, at.checked_add(header)?, len - header)?;
        if ty == b"Exif" {
            let offset = usize::try_from(be32(payload, 0)?).ok()?;
            return tiff(payload.get(4usize.checked_add(offset)?..)?);
        }
        at = at.checked_add(len)?;
    }
    None
}
