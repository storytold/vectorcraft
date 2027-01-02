//! EMF and WMF for every path that writes or reads Windows metafiles (`vectorcraft_metafile`):
//! `document.export {format: emf|wmf}` and Export As (one picture of an artboard, or one per
//! artboard with Use Artboards; raster effects as images, rendered at the document's raster
//! effects resolution), `document.open` and File → Place (one artboard, the picture's frame).
//! QuickDraw pictures (PICT) are written (`format: pict`) and open and place the same way. Binary
//! Computer Graphics Metafiles (CGM) open and place the same way; they are never written.

use craft_geom::Rect;
use serde_json::Value;
use vectorcraft_doc::Document;
use vectorcraft_metafile::{Kind, Picture, ReadError};

use super::super::rasterfx::{BLENDS_LOST, LostImages, flatten_raster_effects_in_rgb, flatten_raster_effects_in_rgb_unclipped};
use super::super::{Result, bad};
use super::reader::{Read, Reading, Source};
use super::{ArtboardPick, Encoded, FormatOption};
use crate::EngineError;

const C: &str = "document.export";

/// The options `document.formats` lists for EMF, WMF and PICT.
pub(super) const OPTIONS: &[FormatOption] = &[super::ARTBOARD, super::ARTBOARDS, super::RANGE, super::USE_ARTBOARDS];

/// Encode `doc` as `kind`: the chosen artboard (default the first), or with `use_artboards` one
/// picture per chosen artboard (default all).
pub(super) fn encode(doc: &Document, p: &Value, use_artboards: Option<bool>, kind: Kind) -> Result<Encoded> {
    encode_flattening(doc, p, use_artboards, kind, flattener(kind))
}

/// What prepares the raster effects of a document for `kind`: a WMF or PICT can't clip art.
fn flattener(kind: Kind) -> fn(&Document) -> (Option<Document>, LostImages) {
    if kind == Kind::Emf { flatten_raster_effects_in_rgb } else { flatten_raster_effects_in_rgb_unclipped }
}

/// Checks whether the writer for `kind` accepts each region.
pub(super) fn check_regions(cmd: &str, regions: &[Rect], kind: Kind) -> Result<()> {
    vectorcraft_metafile::check_regions_for(regions, kind).map_err(|e| bad(cmd, e))
}

/// [`encode`] with `flatten` turning raster effects into images, with the images that failed to
/// decode in them and those that lose a blend mode. The chosen artboards are checked first, so an
/// export that is refused does not call `flatten`. The whole export runs on a deep thread where `doc`
/// needs one, and is refused (before it writes anything) where none can be started.
pub(super) fn encode_flattening(
    doc: &Document,
    p: &Value,
    use_artboards: Option<bool>,
    kind: Kind,
    flatten: impl Fn(&Document) -> (Option<Document>, LostImages) + Sync,
) -> Result<Encoded> {
    super::super::rasterfx::on_deep_stack_refusing(doc, || encode_flattening_here(doc, p, use_artboards, kind, &flatten))
        .map_err(EngineError::Other)?
}

/// [`encode_flattening`] on the thread that runs it.
fn encode_flattening_here<F>(doc: &Document, p: &Value, use_artboards: Option<bool>, kind: Kind, flatten: &F) -> Result<Encoded>
where
    F: Fn(&Document) -> (Option<Document>, LostImages) + Sync,
{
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
    check_regions(C, &rects, kind)?;
    use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_raster_lobe_fallbacks};

    // Keep the writer's own region and clipping rules, and carry any raster fallback with
    // the pixels it produced.
    let hidden = super::export::HiddenArtwork::Omitted;
    let mut prepared = vec![];
    let mut flattened = None;
    let mut lost = LostImages::default();
    let mut blends_lost = false;
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    let mut write = || {
        // Raster effects are prepared for the whole document; the warnings cover the art over the
        // chosen artboards.
        let mut placement_refusal = false;
        let prepare = || {
            super::export::counting_cuts_over(
                doc,
                &rects,
                hidden,
                || {
                    let shown: Vec<_> = rects.iter().map(|r| r.abs()).collect();
                    let (prepared, refused) = super::export::observe_prepared_placements(doc, &shown, hidden, || flatten(doc));
                    placement_refusal = refused;
                    prepared
                },
                flattener(kind),
            )
        };
        let ((flat, missed), warnings) = super::export::with_band_warning_over(doc, doc, &rects, hidden, prepare, |_| None, |d| flattener(kind)(d).0);
        (prepared, lost) = (warnings, missed);
        prepared.extend(placement_refusal.then_some(super::super::rasterfx::NESTED_PLACEMENT_LIMIT));
        let art = flat.as_ref().unwrap_or(doc);
        blends_lost = writes_blend_loss(art, &rects, kind, &lost);
        let refused = vectorcraft_render::refused_placed_expansions();
        let out = vectorcraft_metafile::export_regions(art, &rects, kind);
        prepared.extend(super::super::rasterfx::nested_placement_warning(refused));
        flattened = flat;
        out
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
    let regions: Vec<Rect> = enc.files.iter().filter_map(|(b, _)| b.and_then(|b| doc.artboards.get(b))).map(|a| a.rect).collect();
    // The writer finds only the finished pixels of raster effects.
    lost.note_over(doc, Some(&rects), hidden, true, &mut enc.warnings);
    lost.note_unturned(doc, Some(&rects), hidden, true, &mut enc.warnings);
    // A WMF or PICT writes one color for a pattern.
    if kind != Kind::Emf {
        lost.omit_pattern_tiles();
    }
    lost.note_resolution_over(doc, flattened.as_ref().unwrap_or(doc), Some(&rects), hidden, true, &mut enc.warnings);
    // Only an EMF clips the art to its artboard; a WMF or PICT writes it whole, past the edge too.
    if kind == Kind::Emf {
        enc.warnings.extend(crate::cmd::fonts::export_type_warnings(doc, &doc.layers, Some(&regions)));
    } else {
        enc.warnings.extend(crate::cmd::fonts::whole_art_warnings(doc, &doc.layers, Some(&regions)));
    }
    enc.add_warnings(prepared);
    enc.add_warnings(blends_lost.then_some(BLENDS_LOST));
    enc.metafile_changes_look |= blends_lost;
    enc.areas = Some(regions);
    enc.held = super::HeldArt { hidden, masks: false, tiles: kind == Kind::Emf, non_printing: true };
    Ok(enc)
}

/// Whether the pictures of `kind` of `art`, whose raster effects are images, over `regions` hold one of
/// the images of `lost` that lose a blend mode. The writer leaves opacity masks out, and writes the
/// tiles of patterns only in EMF.
fn writes_blend_loss(art: &Document, regions: &[Rect], kind: Kind, lost: &LostImages) -> bool {
    if lost.blends_lost.is_empty() {
        return false;
    }
    let mut written = art.clone();
    written.edit_nodes_where(|n| n.extras().mask.is_some(), |n| n.extras_mut().mask = None);
    if kind != Kind::Emf {
        written.patterns.clear();
    }
    super::export::writes_blend_loss(&written, regions, super::export::HiddenArtwork::Omitted, &lost.blends_lost)
}

/// Reads an EMF or WMF file record by record.
pub(super) fn read(file: Source<'_>, _: &Reading<'_>) -> Result<Read> {
    let i = vectorcraft_metafile::import_from(file).map_err(failed)?;
    Ok(Read::of(i.document, i.warnings))
}

/// Reads a QuickDraw picture opcode by opcode.
pub(super) fn read_pict(file: Source<'_>, _: &Reading<'_>) -> Result<Read> {
    vectorcraft_metafile::import_pict_from(file).map(picture).map_err(failed)
}

/// Reads a binary CGM's first picture element by element.
pub(super) fn read_cgm(file: Source<'_>, _: &Reading<'_>) -> Result<Read> {
    vectorcraft_metafile::import_cgm_from(file).map(picture).map_err(failed)
}

fn picture(p: Picture) -> Read {
    Read::of(p.document, p.warnings)
}

/// The error of an import: a canceled or failed read of the file stays one.
fn failed(e: ReadError) -> EngineError {
    match e {
        ReadError::Source(e) => e.into(),
        ReadError::Metafile(e) => super::err(e),
    }
}

/// The QuickDraw picture `bytes`, `None` when they aren't one that can be read. An error when the memory
/// runs out or the read is canceled.
pub(super) fn pict_in(bytes: &[u8]) -> Result<Option<Read>> {
    match vectorcraft_metafile::import_pict_from(Source::Borrowed(bytes)) {
        Ok(p) => Ok(Some(picture(p))),
        Err(ReadError::Metafile(_)) => Ok(None),
        Err(ReadError::Source(e)) => Err(e.into()),
    }
}
