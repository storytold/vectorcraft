//! EMF and WMF for every path that writes or reads Windows metafiles (`vectorcraft_metafile`):
//! `document.export {format: emf|wmf}` and Export As (one picture of an artboard, or one per
//! artboard with Use Artboards; raster effects as images, rendered at the document's raster
//! effects resolution), `document.open` and File → Place (one artboard, the picture's frame).
//! QuickDraw pictures (PICT) are written (`format: pict`) and open and place the same way. Binary
//! Computer Graphics Metafiles (CGM) open and place the same way; they are never written.

use serde_json::Value;
use vectorcraft_doc::Document;
use vectorcraft_metafile::Kind;

use super::super::rasterfx::{BLENDS_LOST, BlendLosses};
use super::super::{Result, bad};
use super::{ArtboardPick, Encoded, FormatOption};

const C: &str = "document.export";

/// The options `document.formats` lists for EMF, WMF and PICT.
pub(super) const OPTIONS: &[FormatOption] = &[super::ARTBOARD, super::ARTBOARDS, super::RANGE, super::USE_ARTBOARDS];

/// Encode `doc` as `kind`: the chosen artboard (default the first), or with `use_artboards` one
/// picture per chosen artboard (default all).
pub(super) fn encode(doc: &Document, p: &Value, use_artboards: Option<bool>, kind: Kind) -> Result<Encoded> {
    encode_flattening(doc, p, use_artboards, kind, |doc| {
        let (flat, notes) = crate::cmd::rasterfx::flatten_raster_effects_noting(doc, None);
        (flat, notes.blends_lost)
    })
}

/// [`encode`] with `flatten` turning raster effects into images and returning those that lose a blend
/// mode. The chosen artboards are checked first, so an export that is refused does not call `flatten`.
pub(super) fn encode_flattening(
    doc: &Document,
    p: &Value,
    use_artboards: Option<bool>,
    kind: Kind,
    flatten: impl FnOnce(&Document) -> (Option<Document>, BlendLosses),
) -> Result<Encoded> {
    let f = super::format(kind.id()).ok_or_else(|| bad(C, "no metafile format"))?;
    let pick: ArtboardPick = super::encode::options(f, p)?;
    let n = doc.artboards.len();
    let boards = match use_artboards {
        Some(true) => pick.resolve(n).map_err(|e| bad(C, e))?.unwrap_or_else(|| (0..n).collect()),
        _ => vec![pick.one(n).map_err(|e| bad(C, e))?],
    };
    if boards.is_empty() {
        return Err(bad(C, "the document has no artboard"));
    }
    let rects = boards
        .iter()
        .map(|&b| doc.artboards.get(b).map(|a| a.rect).ok_or_else(|| bad(C, format!("no artboard {}", b + 1))))
        .collect::<Result<Vec<_>>>()?;
    vectorcraft_metafile::check_regions_for(&rects, kind).map_err(|e| bad(C, e))?;
    use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_raster_lobe_fallbacks};

    // Keep the writer's own region and clipping rules, and carry any raster fallback with
    // the pixels it produced.
    let (mut band, mut blends_lost) = (None, false);
    let hidden = super::export::HiddenArtwork::Omitted;
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    let write = || {
        // Raster effects are prepared for the whole document; the band and blend mode warnings cover
        // the art over the chosen artboards.
        let ((flat, lost), warning) =
            super::export::with_band_warning_over(doc, doc, &rects, hidden, || flatten(doc), |_| None, crate::flatten_raster_effects);
        band = warning;
        let doc = flat.as_ref().unwrap_or(doc);
        blends_lost = !lost.is_empty() && {
            // The writer leaves opacity masks out, and writes the tiles of patterns only in EMF.
            let mut written = doc.clone();
            written.edit_nodes_where(|n| n.extras().mask.is_some(), |n| n.extras_mut().mask = None);
            if kind != Kind::Emf {
                written.patterns.clear();
            }
            super::export::writes_blend_loss(&written, &rects, hidden, &lost)
        };
        vectorcraft_metafile::export_regions(doc, &rects, kind)
    };
    let outs = if trims_inner_lobes() { with_raster_lobe_fallbacks(write) } else { write() }.map_err(|e| bad(C, e))?;
    let mut enc = Encoded::default();
    // The writer makes the dots of the whole document too.
    enc.warnings.extend(super::export::uncut_strokes_warning_over(doc, &rects, hidden, uncut_before).map(str::to_owned));
    for (b, out) in boards.into_iter().zip(outs) {
        enc.files.push((Some(b), out.bytes));
        enc.metafile_changes_look |= out.changes_look;
        for w in out.warnings {
            if !enc.warnings.contains(&w) {
                enc.warnings.push(w);
            }
        }
    }
    if enc.files.is_empty() {
        return Err(bad(C, "the document has no artboard"));
    }
    let regions: Vec<craft_geom::Rect> = enc.files.iter().filter_map(|(b, _)| b.and_then(|b| doc.artboards.get(b))).map(|a| a.rect).collect();
    // Only an EMF clips the art to its artboard; a WMF or PICT writes it whole, past the edge too.
    if kind == Kind::Emf {
        enc.warnings.extend(crate::cmd::fonts::export_type_warnings(doc, &doc.layers, Some(&regions)));
    } else {
        enc.warnings.extend(crate::cmd::fonts::export_overflow_warning(doc, &doc.layers, Some(&regions)));
    }
    enc.warnings.extend(band.map(str::to_owned));
    enc.warnings.extend(blends_lost.then(|| BLENDS_LOST.to_owned()));
    enc.metafile_changes_look |= blends_lost;
    enc.areas = Some(regions);
    Ok(enc)
}

/// A metafile's document and the import's warnings.
pub(super) fn import(bytes: &[u8]) -> Result<(Document, Vec<String>)> {
    let i = vectorcraft_metafile::import(bytes).map_err(super::err)?;
    Ok((i.document, i.warnings))
}

/// A QuickDraw picture's document and the import's warnings.
pub(super) fn import_pict(bytes: &[u8]) -> Result<(Document, Vec<String>)> {
    let p = vectorcraft_metafile::import_pict(bytes).map_err(super::err)?;
    Ok((p.document, p.warnings))
}

/// A binary CGM's first picture as a document, and the import's warnings.
pub(super) fn import_cgm(bytes: &[u8]) -> Result<(Document, Vec<String>)> {
    let p = vectorcraft_metafile::import_cgm(bytes).map_err(super::err)?;
    Ok((p.document, p.warnings))
}
