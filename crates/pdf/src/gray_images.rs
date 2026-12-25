//! Gray images on the black plate, in PDF/X files whose CMYK colors are DeviceCMYK.
//!
//! The PDF writer tags an image without a profile of its own as it tags every color, and a gray one
//! gets a gray ICC profile, which a RIP can convert to four inks. [`untagged`] puts such an image in
//! DeviceGray, which prints with black ink alone beside DeviceCMYK
//! ([`crate::output::ColorOut::device_cmyk`]). An image that carries a gray profile keeps it, and so
//! does one that only an opacity mask draws, whose brightness masks.

use craft::pdf::write::backend as krilla;
use krilla::configure::PdfVersion;

use crate::PdfError;
use crate::device_n::HEAD;
use crate::encrypt::Obj;
use crate::export::mask_groups;
use crate::lab_spot::find;
use crate::patch::{Patch, Xref, number};
use crate::rgb_spot::writer_profile;
use crate::syntax::indirect;

const COLOR_SPACE: &[u8] = b"/ColorSpace";

/// `pdf` (as the export writes it: uncompressed objects, a cross-reference table), of `version`, with
/// the images that the PDF writer tagged with its own gray profile in DeviceGray.
pub(crate) fn untagged(pdf: Vec<u8>, version: PdfVersion) -> Result<Vec<u8>, PdfError> {
    let failed = |why: &str| PdfError::Write(format!("can't write gray images in black ink: {why}"));
    let xref = Xref::read(&pdf).ok_or_else(|| failed("no cross-reference table"))?;
    let (mut spaces, mut images) = (vec![], vec![]);
    for (n, at) in xref.objects(&pdf) {
        let head = pdf.get(at..pdf.len().min(at + HEAD)).unwrap_or_default();
        if find(head, b"[/ICCBased", 0).is_some() {
            if let Some(Obj::Array(items)) = indirect(&pdf, at).map(|o| o.value)
                && let [Obj::Name(b"ICCBased"), Obj::Ref(profile, _)] = items.as_slice()
            {
                spaces.push((n, *profile));
            }
        } else if let Some((start, end)) = image_space(&pdf, &xref, n)
            && let Some((space, _)) = number(&pdf, start)
        {
            images.push((n, start, end, space));
        }
    }
    spaces.retain(|(n, _)| images.iter().any(|(.., space)| *space == *n as usize));
    if spaces.is_empty() {
        return Ok(pdf);
    }
    let gray = writer_profile(version, krilla::color::luma::Color::black().into())?.ok_or_else(|| failed("no gray profile"))?;
    spaces.retain(|(_, profile)| {
        let stream = xref.offset(&pdf, *profile).and_then(|at| indirect(&pdf, at)).and_then(|o| pdf.get(o.value_span.0..o.endobj));
        stream.is_some_and(|s| s.trim_ascii_end() == gray)
    });
    if spaces.is_empty() {
        return Ok(pdf);
    }
    let masks = mask_groups(&pdf);
    let mut patch = Patch::new(&xref);
    for (n, start, end, space) in images {
        if !masks.contains(&n) && spaces.iter().any(|(n, _)| *n as usize == space) {
            patch.replace(start, end, b"/DeviceGray".to_vec());
        }
    }
    patch.apply(&pdf, &xref)
}

/// Where the dictionary of object `n`, an image, refers to its color space (`5 0 R`); `None` when it
/// names a device one or holds an array, and for other objects.
fn image_space(pdf: &[u8], xref: &Xref, n: u32) -> Option<(usize, usize)> {
    let (start, end) = xref.dict(pdf, n)?;
    let dict = pdf.get(start..find(pdf, b"stream", start).filter(|s| *s < end)?)?;
    find(dict, b"/Subtype/Image", 0)?;
    let at = start + find(dict, COLOR_SPACE, 0)? + COLOR_SPACE.len();
    let (_, after) = number(pdf, at)?;
    pdf.get(after..after + 4).filter(|r| *r == b" 0 R").map(|_| (at, after + 4))
}
