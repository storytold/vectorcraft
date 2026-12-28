//! Gray images on the black plate, in PDF/X files whose CMYK colors are DeviceCMYK.
//!
//! The PDF writer tags an image without a profile of its own as it tags every color, and a gray one
//! gets a gray ICC profile, which a RIP can convert to four inks. [`untagged`] puts such an image in
//! DeviceGray, which prints with black ink alone beside DeviceCMYK
//! ([`crate::output::ColorOut::device_cmyk`]). An image that carries a gray profile keeps it, unless it
//! is the writer's own, which the file can't tell apart. So does the image an opacity mask draws, whose
//! brightness masks: the writer writes an image that the page draws too once, so the mask gets a copy.

use std::collections::{HashMap, HashSet};

use craft::pdf::write::backend as krilla;
use krilla::configure::PdfVersion;

use crate::PdfError;
use crate::device_n::HEAD;
use crate::encrypt::Obj;
use crate::export::mask_groups;
use crate::lab_spot::find;
use crate::patch::{Patch, Xref, number};
use crate::rgb_spot::writer_profile;
use crate::syntax::{indirect, ref_spans};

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
    images.retain(|(n, .., space)| !masks.contains(n) && spaces.iter().any(|(n, _)| *n as usize == *space));
    copy_for_masks(&pdf, &xref, &mut patch, &masks, &images.iter().map(|(n, ..)| *n).collect());
    for (_, start, end, _) in images {
        patch.replace(start, end, b"/DeviceGray".to_vec());
    }
    patch.apply(&pdf, &xref)
}

/// Give the forms and patterns `masks`, which only opacity masks draw, copies of their own of those
/// `images` they draw, which the page draws too.
fn copy_for_masks(pdf: &[u8], xref: &Xref, patch: &mut Patch, masks: &HashSet<u32>, images: &HashSet<u32>) {
    let object = |n: u32| indirect(pdf, xref.offset(pdf, n)?);
    // The copy of each image, and the resources that name copies, by the number of the original.
    let (mut copies, mut resources) = (HashMap::new(), HashMap::new());
    let mut masks: Vec<u32> = masks.iter().copied().collect();
    masks.sort_unstable();
    for mask in masks.into_iter().filter_map(object) {
        let Some(named) = mask.value.get(b"Resources") else { continue };
        let refs = ref_spans(pdf, mask.value_span.0, mask.value_span.1);
        // The dictionary that names the images: the mask's own, or the object its resources are in.
        let shared = if let Obj::Ref(n, _) = named { object(*n).map(|o| (*n, o.value_span)) } else { None };
        let (start, end) = shared.map_or(mask.value_span, |(_, span)| span);
        let drawn: Vec<_> = ref_spans(pdf, start, end).into_iter().filter(|(.., n)| images.contains(n)).collect();
        if drawn.is_empty() {
            continue;
        }
        let mut copied = vec![];
        for (from, to, n) in drawn {
            let Some(body) = object(n).and_then(|o| pdf.get(o.value_span.0..o.endobj)) else { continue };
            let copy = *copies.entry(n).or_insert_with(|| patch.add_object(body.trim_ascii_end().to_vec()));
            copied.push((from, to, format!("{copy} 0 R").into_bytes()));
        }
        let Some((n, _)) = shared else {
            copied.into_iter().for_each(|(from, to, copy)| patch.replace(from, to, copy));
            continue;
        };
        let own = *resources.entry(n).or_insert_with(|| {
            let (mut dict, mut at) = (vec![], start);
            for (from, to, copy) in copied {
                dict.extend_from_slice(pdf.get(at..from).unwrap_or_default());
                dict.extend(copy);
                at = to;
            }
            dict.extend_from_slice(pdf.get(at..end).unwrap_or_default());
            patch.add_object(dict)
        });
        if let Some((from, to, _)) = refs.into_iter().find(|(.., to)| *to == n) {
            patch.replace(from, to, format!("{own} 0 R").into_bytes());
        }
    }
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
