//! Gray images on the black plate, in PDF/X files whose CMYK colors are DeviceCMYK.
//!
//! The PDF writer tags an image without a profile of its own as it tags every color, and a gray one
//! gets a gray ICC profile, which a RIP can convert to four inks. [`untagged`] puts such an image in
//! DeviceGray, which prints with black ink alone beside DeviceCMYK
//! ([`crate::output::ColorOut::device_cmyk`]). An image that carries a gray profile keeps it, unless it
//! is the writer's own, which the file can't tell apart. So does the image an opacity mask draws, whose
//! brightness masks: the writer writes art that the page draws too once, so the mask gets a copy.

use std::collections::{HashMap, HashSet};

use craft::pdf::write::backend as krilla;
use krilla::configure::PdfVersion;

use crate::PdfError;
use crate::device_n::HEAD;
use crate::encrypt::Obj;
use crate::export::{luminosity_mask_groups, mask_art};
use crate::lab_spot::find;
use crate::patch::{Patch, Xref, number};
use crate::rgb_spot::writer_profile;
use crate::syntax::{Indirect, indirect, ref_spans};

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
    let (inside, elsewhere) = mask_art(&pdf);
    images.retain(|(n, .., space)| (elsewhere.contains(n) || !inside.contains(n)) && spaces.iter().any(|(n, _)| *n as usize == *space));
    if images.is_empty() {
        return Ok(pdf);
    }
    let numbers = images.iter().map(|(n, ..)| *n).collect();
    let mut masks = MaskCopies { pdf: &pdf, xref: &xref, patch: Patch::new(&xref), images: numbers, elsewhere, copies: HashMap::new() };
    for (at, group) in luminosity_mask_groups(&pdf) {
        if let Some(copy) = masks.copy(group) {
            masks.patch.replace(at, at + group.to_string().len(), copy.to_string().into_bytes());
        }
    }
    let mut patch = masks.patch;
    for (_, start, end, _) in images {
        patch.replace(start, end, b"/DeviceGray".to_vec());
    }
    patch.apply(&pdf, &xref)
}

/// Art that opacity masks share with the pages: the writer writes identical images, forms and patterns once.
struct MaskCopies<'p, 'x> {
    pdf: &'p [u8],
    xref: &'x Xref,
    patch: Patch<'p>,
    /// The images that become DeviceGray.
    images: HashSet<u32>,
    /// What is drawn outside the masks ([`mask_art`]).
    elsewhere: HashSet<u32>,
    /// What masks draw instead of each object visited, when it isn't the object itself.
    copies: HashMap<u32, Option<u32>>,
}

impl MaskCopies<'_, '_> {
    /// The copy of object `n` that masks draw, whose images keep their profile. `None` when they can draw
    /// `n` itself: it has none of [`Self::images`], or only masks draw it and it now names the copies.
    fn copy(&mut self, n: u32) -> Option<u32> {
        if let Some(copy) = self.copies.get(&n) {
            return *copy;
        }
        self.copies.insert(n, None);
        let object = indirect(self.pdf, self.xref.offset(self.pdf, n)?)?;
        let (start, end) = (object.value_span.0, object.endobj);
        let edits = if self.images.contains(&n) { vec![] } else { self.resources(&object)? };
        if !self.images.contains(&n) && !self.elsewhere.contains(&n) {
            edits.into_iter().for_each(|(from, to, new)| self.patch.replace(from, to, new));
            return None;
        }
        let copy = self.patch.add_object(spliced(self.pdf, start, end, edits));
        self.copies.insert(n, Some(copy));
        Some(copy)
    }

    /// The edits that make form or pattern `object` name the copies of what it draws, `None` without any.
    /// Resources in an object of their own, which others can name too, get a copy.
    fn resources(&mut self, object: &Indirect) -> Option<Vec<(usize, usize, Vec<u8>)>> {
        if matches!(object.value.get(b"Type"), Some(Obj::Name(b"Font"))) {
            return None;
        }
        let own = object.value_span;
        let shared = match object.value.get(b"Resources")? {
            Obj::Ref(n, _) => Some((*n, indirect(self.pdf, self.xref.offset(self.pdf, *n)?)?.value_span)),
            _ => None,
        };
        let (start, end) = shared.map_or(own, |(_, span)| span);
        let mut edits = vec![];
        for (from, to, n) in ref_spans(self.pdf, start, end) {
            if let Some(copy) = self.copy(n) {
                edits.push((from, to, format!("{copy} 0 R").into_bytes()));
            }
        }
        if edits.is_empty() {
            return None;
        }
        let Some((n, _)) = shared else { return Some(edits) };
        let (from, to, _) = ref_spans(self.pdf, own.0, own.1).into_iter().find(|(.., to)| *to == n)?;
        let copy = self.patch.add_object(spliced(self.pdf, start, end, edits));
        Some(vec![(from, to, format!("{copy} 0 R").into_bytes())])
    }
}

/// `pdf[start..end]` with `edits`, which are in order.
fn spliced(pdf: &[u8], start: usize, end: usize, edits: Vec<(usize, usize, Vec<u8>)>) -> Vec<u8> {
    let (mut out, mut at) = (vec![], start);
    for (from, to, new) in edits {
        out.extend_from_slice(pdf.get(at..from).unwrap_or_default());
        out.extend(new);
        at = to;
    }
    out.extend_from_slice(pdf.get(at..end).unwrap_or_default().trim_ascii_end());
    out
}

/// Where the dictionary of object `n`, an image, refers to its color space (`5 0 R`); `None` when it
/// names a device one or holds an array, and for other objects.
fn image_space(pdf: &[u8], xref: &Xref, n: u32) -> Option<(usize, usize)> {
    let (start, end) = xref.dict(pdf, n)?;
    let dict = pdf.get(start..end)?;
    let dict = dict.get(..find(dict, b"stream", 0)?)?;
    find(dict, b"/Subtype/Image", 0)?;
    let at = start + find(dict, COLOR_SPACE, 0)? + COLOR_SPACE.len();
    let (_, after) = number(pdf, at)?;
    pdf.get(after..after + 4).filter(|r| *r == b" 0 R").map(|_| (at, after + 4))
}
