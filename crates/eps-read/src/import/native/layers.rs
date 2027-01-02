use std::collections::{BTreeMap, HashMap, HashSet};

use vectorcraft_doc::ink_names::NameLimit;
use vectorcraft_doc::{CanvasKind, cancel};

use crate::PageFonts;
use crate::import::rgb_profile::RgbProfile;

use super::build::{
    PAGE_MOVE, Page, ReadText, alone_scale, build, build_from, build_on_page, build_weighing, build_without_page, clear_compact_masks, reid_page_art,
    same_ink, scale_symbol_art,
};
use super::page_on_layers::{OnLayers, eps_to_page, put_eps_on_layers, put_on_layers};
use super::page_pictures::wants_page_pictures;
use super::slots::{DREW_DIFFERENTLY, LAYERS_UNREAD};
use super::{Affine, Arc, Cow, Document, Imported, Node, NodeId, NodeKind, PathData, Rect, Texts, Vec2, ai};

#[cfg(test)]
thread_local! {
    pub(in super::super) static PDF_PART_RECOVERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The EPS `visible` (read as its page) read through its editing copy instead (its private data, or
/// its program in the legacy format, see [`editing_copy`]): its layers (the
/// hidden ones too), groups, compound paths, clipping groups and artboards, with the text and the
/// strokes around it of the page. When the file has no editing copy, `visible` as it was; when it
/// has one that can't be used, `visible` with a warning that says why, with the swatches of the
/// editing copy's palette ([`use_palette`]), its graphic styles ([`use_styles`]), its symbols
/// ([`use_symbols`]), its variable library ([`use_variables`]) and its perspective grid ([`use_grid`])
/// when it could be read, and with the page's art on its layers when they could be read and hold that
/// art ([`put_eps_on_layers`]), or else with its layer tree, empty, below the page's layer (#2033). A
/// program in the legacy format without layers (`dsc.illustrator`, see [`program_alone`]) is read with
/// its art on one layer; when that can't be used, the file is `visible` as it was. The program of a `.ai`
/// (`ai_file`) in the legacy format keeps the artboard its header gives ([`Page::Program`]), its
/// page too when its layers can't be used ([`on_header_artboard`]).
/// The page's spot inks take the full names that private data has for them
/// ([`restore_page_ink_names`]).
/// `names`: the encoding of names that aren't UTF-8. Cancellation stops recovery of the editing copy.
pub(in super::super) fn layered(
    ps: &[u8],
    mut visible: Box<Imported>,
    page_space: Affine,
    trust: bool,
    dsc: &super::super::Dsc,
    ai_file: bool,
    names: ai::NameEncoding,
) -> Result<Box<Imported>, String> {
    let program_page = if ai_file { Page::Program } else { Page::Art };
    let Some(data) = editing_copy(ps) else {
        let read = dsc.illustrator.then(|| on_one_layer(ps, &visible, program_page, trust, names)).flatten();
        return Ok(read.unwrap_or_else(|| {
            if ai_file {
                on_header_artboard(&mut visible, ps, page_space);
            }
            visible
        }));
    };
    // The layer tree is kept from the structure read, for the page to come in on when the layers
    // can't be used.
    // Private data kept apart from the program: the program's own header gives the author and
    // custom colors the private data's header may lack.
    let private = matches!(data, Ok(Cow::Owned(_)));
    if private && let Ok(d) = data.as_deref() {
        restore_page_ink_names(&mut visible, d, names, NameLimit::POSTSCRIPT);
    }
    let read = |d: &[u8]| if private { ai::read_beside(d, true, ps, true, names) } else { ai::read_program(d, true, ai_file, names) };
    // Private data is an EPS's editing copy, whatever the file is named.
    // `on`: how the page draws the layers, when it is the page of their art.
    let (tree, on, result) = match data.as_deref() {
        Ok(d) => match read(d) {
            Ok(s) => {
                // Data without the mark can have template layers, which its page doesn't draw, as
                // dimmed layers that don't print: it is compared with the layers that print.
                let knows_templates = s.template_layers_flagged || !has_dimmed_non_printing(&s.doc.layers);
                let page = match (private, dsc.own_eps && s.symbols_own_size && knows_templates) {
                    (true, true) => Page::ExportedArt,
                    (true, false) => Page::Art,
                    (false, _) => program_page,
                };
                let on = eps_to_page(&visible.document, &s).map(|_| page);
                (layer_tree(&s.doc.layers), on, from_layers(s, d, &visible, page, trust))
            }
            Err(why) => (vec![], None, Err(why)),
        },
        Err(why) => (vec![], None, Err(why.clone())),
    };
    match result {
        Ok(read) => Ok(read),
        Err(_) if vectorcraft_doc::cancel::is_cancelled() => Err(vectorcraft_doc::cancel::Cancelled.to_string()),
        Err(why) => on_its_page(visible, data.as_deref().ok(), (&tree, on), &why, (page_space, ai_file.then_some(ps)), names),
    }
}

/// Put `page`, the legacy program `ps` of a `.ai` read as its page, on the artboard that its header
/// gives ([`ai::program_artboard`]) in place of its art's bounding box, its art moved with it.
/// `space` takes art space to the page's document. Returns the map to the document as moved. A
/// header that gives no artboard leaves the page as it is, and so does an EPS with private data,
/// whatever the file is named.
#[inline(never)]
pub(in super::super) fn on_header_artboard(page: &mut Imported, ps: &[u8], space: Affine) -> Affine {
    if ai::has_eps_data(ps) {
        return space;
    }
    let Some(board) = ai::program_artboard(ps).map(|board| space.transform_rect_bbox(board)) else { return space };
    let doc = &mut page.document;
    let Some(a) = doc.artboards.first_mut() else { return space };
    let by = -board.origin().to_vec2();
    let old = std::mem::replace(&mut a.rect, board + by);
    for layer in &mut doc.layers {
        place_art(Arc::make_mut(layer), &[old], &[by], &|_| None);
    }
    doc.recenter_canvas();
    for stroke in page.line_strokes.values_mut() {
        Arc::make_mut(stroke).transform(Affine::translate(by), PAGE_MOVE);
    }
    Affine::translate(by) * space
}

/// Most bytes of ink names that [`restore_ink_names`] gives a page's colors: each holds a copy.
const MAX_RESTORED_NAMES: usize = 256 << 20;

/// The warning when spot inks may keep names that the file's page shortens ([`restore_page_ink_names`]).
pub(super) const INK_NAMES_SHORT: &str = "some spot inks may keep their shortened names: not all custom colors of the file could be read";

/// The warning when colors lose the link to their ink ([`restore_ink_names`]).
pub(super) const INK_LINKS_LOST: &str = "some colors lost the link to their spot ink: the ink names take too much memory";

/// Give the spot inks of `page`, whose names the file's page shortens to `limit`, the full names the
/// private data `data` has for them ([`restore_ink_names`]). If the custom color list fills up or a
/// name cannot be read, the inks keep their names and a warning appears if a spot ink's name may be
/// shortened.
fn restore_page_ink_names(page: &mut Imported, data: &[u8], names: ai::NameEncoding, limit: NameLimit) {
    if !page.document.swatches_iter().any(|s| s.spot && limit.may_be_shortened(&s.name)) {
        return;
    }
    if let Some(inks) = ai::shortened_inks(data, names, limit) {
        restore_ink_names(page, &inks, MAX_RESTORED_NAMES);
    } else {
        page.warnings.push(INK_NAMES_SHORT.into());
    }
}

/// The document `visible` of a PDF part and its `warnings`, its spot inks with the full names that
/// the editing data `data` has for them ([`restore_page_ink_names`]).
fn with_ink_names(visible: Document, mut warnings: Vec<String>, data: &[u8], names: ai::NameEncoding) -> (Document, Vec<String>) {
    let mut page = Imported { document: visible, warnings: Vec::new(), preview: false, line_strokes: HashMap::new() };
    restore_page_ink_names(&mut page, data, names, NameLimit::PDF);
    add_notes(&mut warnings, page.warnings);
    (page.document, warnings)
}

/// Give the spot inks of `page` whose names `inks` lists (shortened → full, [`ai::shortened_inks`])
/// their full names, in the swatches and in every color linked to them. An ink whose full name
/// another swatch of the page has keeps its own. Colors past `room` bytes of names keep their color
/// without the link. The page gets one warning if any links are removed.
#[inline(never)]
fn restore_ink_names(page: &mut Imported, inks: &HashMap<String, String>, mut room: usize) {
    if inks.is_empty() {
        return;
    }
    let mut taken: HashSet<String> = page.document.swatches_iter().map(|s| s.name.clone()).collect();
    let mut names: HashMap<String, &str> = HashMap::new();
    for s in page.document.swatches_iter_mut().filter(|s| s.spot) {
        if let Some(full) = inks.get(&s.name).filter(|full| taken.insert((*full).clone())) {
            names.insert(std::mem::replace(&mut s.name, full.clone()), full);
        }
    }
    if names.is_empty() {
        return;
    }
    let mut lost_links = false;
    let mut restore = |_: &mut vectorcraft_color::Color, link: &mut Option<String>, _: &mut f32| {
        let Some(&full) = link.as_deref().and_then(|name| names.get(name)) else { return false };
        let left = room.checked_sub(full.len());
        lost_links |= left.is_none();
        *link = left.map(|_| full.to_string());
        room = left.unwrap_or(0);
        true
    };
    page.document.map_solid_paints(&mut restore);
    for stroke in page.line_strokes.values_mut() {
        vectorcraft_doc::swatches::map_shared_solid_paints(stroke, &mut restore);
    }
    if lost_links {
        page.warnings.push(INK_LINKS_LOST.into());
    }
}

/// Does a layer that shows in `nodes` have its images dimmed, not print, and lack the template flag?
fn has_dimmed_non_printing(nodes: &[Arc<Node>]) -> bool {
    nodes.iter().filter(|n| n.visible).any(|n| match &n.kind {
        NodeKind::Layer { template: false, printable: false, dim_images: Some(_), .. } => true,
        NodeKind::Layer { children, .. } => has_dimmed_non_printing(children),
        _ => false,
    })
}

/// The program `ps`, without layers, read with its art on one layer ([`one_layer`]) and compared
/// with its page `visible`. `None` when it can't be used.
#[inline(never)]
fn on_one_layer(ps: &[u8], visible: &Imported, page: Page, trust: bool, names: ai::NameEncoding) -> Option<Box<Imported>> {
    let program = one_layer(ps)?;
    let read = build(&program, Some(visible), page, false, trust, 1.0, names).ok()?;
    let (document, warnings) = generated_page_layer(read);
    Some(Box::new(with_page_notes(document, warnings, visible)))
}

/// The document of `structure`, the editing copy `data` read, compared with its page `visible`
/// ([`build_from`]), with the notes of both.
#[inline(never)]
fn from_layers(mut structure: Box<ai::Structure>, data: &[u8], visible: &Imported, page: Page, trust: bool) -> Result<Box<Imported>, String> {
    structure.line_strokes = visible.line_strokes.clone();
    build_from(structure, data, Some(&visible.document), page, false, trust, 1.0).map(|read| noted(read, visible))
}

/// The document and the warnings that [`build_from`] gives, with the notes of its page `visible`. Comparing the
/// layers with their page can read the files placed in them, so this is a function of its own, which is not on the
/// stack then.
#[inline(never)]
fn noted((document, warnings): (Document, Vec<String>), visible: &Imported) -> Box<Imported> {
    Box::new(with_page_notes(document, warnings, visible))
}

/// `v`, an EPS read as its page because the layers of its editing copy can't be used (`why`), with
/// what [`layered`] says it takes from that copy (`data`, when it could be read), and with its art on
/// the layers of that copy when `on` says how the page draws them, or else on a layer above its layer
/// tree `tree`. `page_space` takes art space to the page. With the program of a `.ai`, the page then
/// takes the artboard of its header ([`on_header_artboard`]): the art is matched with its layers on the
/// page as the program draws it. An error only when the import was canceled, which ends the matching too:
/// its art is then on no layer for another reason than the file's.
#[inline(never)]
fn on_its_page(
    mut v: Box<Imported>,
    data: Option<&[u8]>,
    (tree, on): (&[Arc<Node>], Option<Page>),
    why: &str,
    (page_space, ai_program): (Affine, Option<&[u8]>),
    names: ai::NameEncoding,
) -> Result<Box<Imported>, String> {
    let on_layers = data.zip(on).and_then(|(data, page)| page_on_layers(&mut v.document, data, page, names));
    vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
    let page_space = ai_program.map_or(page_space, |ps| on_header_artboard(&mut v, ps, page_space));
    if let Some(data) = data {
        let mut read = ai::Names::new(names);
        let have = v.document.patterns.len();
        let own_palette = use_palette(data, &mut v.document, &mut v.warnings, &mut read);
        use_brushes(data, &mut v.document, have, &mut v.warnings, &mut read);
        let page = LibraryPage::Eps(page_space);
        let style_inks = use_styles(data, &mut v.document, have, page, &mut v.warnings, &mut read);
        use_symbols(data, &mut v.document, own_palette, page, &style_inks, &mut v.warnings, &mut read);
        use_variables(data, &mut v.document, &mut v.warnings, &mut read);
        use_grid(data, &mut v.document, page);
        add_notes(&mut v.warnings, read.notes());
    }
    if let Some((left_empty, notes)) = on_layers {
        v.warnings.push(if left_empty {
            format!("{LAYERS_UNREAD} ({why}): {HOLD_EPS_ART}{EPS_LEFT_EMPTY}")
        } else {
            format!("{LAYERS_UNREAD} ({why}): {HOLD_EPS_ART}")
        });
        add_legacy_name_notes(&mut v.warnings, notes);
        return Ok(v);
    }
    if tree.is_empty() {
        v.warnings.push(format!("{LAYERS_UNREAD} ({why}): it comes in as its page, in one layer"));
        return Ok(v);
    }
    let doc = &mut v.document;
    let mut layers: Vec<Arc<Node>> = tree.iter().map(|l| Arc::new(doc.reid(l))).collect();
    let taken: Vec<Option<String>> = layers.iter().map(|l| l.name.clone()).collect();
    layers.append(&mut doc.layers);
    doc.layers = layers;
    // The page's layer takes a name of its own: the file's layers usually have its `Layer 1`.
    for i in taken.len()..doc.layers.len() {
        if doc.layers.get(i).is_some_and(|l| taken.contains(&l.name)) {
            let name = doc.next_layer_name();
            if let Some(l) = doc.layers.get_mut(i) {
                let l = Arc::make_mut(l);
                if l.extras().auto_layer_name.is_some() {
                    l.extras_mut().auto_layer_name = name.strip_prefix("Layer ").and_then(|n| n.parse().ok());
                }
                l.name = Some(name);
            }
        }
    }
    v.warnings.push(format!("{LAYERS_UNREAD} ({why}): it comes in as its page, on a layer above its layers, which come in empty"));
    Ok(v)
}

/// Put the art of `visible`, an EPS read as its page, on the layers of its editing copy `data`, which the
/// page draws as `page` ([`put_eps_on_layers`]). The layers are read again for it: the ones read before
/// are spent on the comparison with the page. Returns whether a layer that the page doesn't draw had
/// art, and the notes of reading the layers, or `None` with `visible` as it was.
#[inline(never)]
fn page_on_layers(visible: &mut Document, data: &[u8], page: Page, names: ai::NameEncoding) -> Option<(bool, Vec<String>)> {
    let layers = ai::read_eps_locks(data, matches!(page, Page::Program), names).ok()?;
    let left_empty = put_eps_on_layers(visible, &layers, Texts::read(data).as_ref(), page.includes_non_printing())?;
    Some((left_empty, layers.warnings))
}

/// `document`, read from the editing copy with the notes `warnings`, followed by the notes of
/// reading `visible` that it doesn't already have.
fn with_page_notes(document: Document, mut warnings: Vec<String>, visible: &Imported) -> Imported {
    for w in &visible.warnings {
        if !warnings.contains(w) {
            warnings.push(w.clone());
        }
    }
    Imported { document, warnings, preview: false, line_strokes: HashMap::new() }
}

/// The layers in `nodes` with only their sublayers in them: names, order and options without the art.
fn layer_tree(nodes: &[Arc<Node>]) -> Vec<Arc<Node>> {
    let layers = nodes.iter().filter(|n| matches!(n.kind, NodeKind::Layer { .. }));
    layers
        .map(|l| {
            let mut l = Node::clone(l);
            if let Some(children) = l.children_mut() {
                *children = layer_tree(children);
            }
            Arc::new(l)
        })
        .collect()
}

/// The `.ai` `visible` (read as its PDF part), or a PDF saved with the editing data, read through
/// its editing copy (`private`, the joined `AIPrivateData` or `AIPDFPrivateData` streams) instead,
/// as [`layered`] reads an EPS: with the layers and objects of the file, its artboards (with the
/// PDF part's bleed), and the art that lies outside them, which its PDF part doesn't have. Type
/// set in an unavailable font uses the PDF part's subset ([`crate::PageFonts`]) when PDF import
/// kept it for editable text and it covers the needed characters. `warnings` are the notes of
/// reading the PDF part; the notes returned are those (without the ones on its mixed inks,
/// [`vectorcraft_pdf::is_inks_note`], when no art of the PDF part comes in with the layers and the
/// layers' own art lost none of the inks it mixes), then the layers' notes, or a note saying why the
/// layers weren't read when the editing data can't be decompressed or its layers can't be read. The
/// flag returned is `true` when the document is the one read from the layers; else the document is
/// `visible`, its pages moved by `place_pages` when the editing data was decompressed but its layers
/// can't be read, and its swatches, brushes, graphic styles, symbols, variables and perspective grid
/// those of the editing data's palette ([`use_palette`]), brushes ([`use_brushes`]), styles
/// ([`use_styles`]), symbols ([`use_symbols`]), variable library ([`use_variables`]) and grid
/// ([`use_grid`]) when it was decompressed: a graphic style library or a symbol library, which has no
/// layers, opens with its styles or its symbols, and editing data with no layers opens on the page of
/// its active artboard under the checks of `place_pages`. `outlined`: the PDF part's type was read as
/// outlines (a file whose type shows then comes in as its PDF part).
/// `trust`: layers that draw differently from the PDF part are used all the same, with a warning.
/// `unit`: the size in points of a unit of the PDF part's user space, its first page's `UserUnit`,
/// by which its art came in scaled. Editing data whose artboard matches the page only in those
/// units comes in `unit` times as large, and so does the artboard layout `place_pages` takes from
/// it. When it matches only at the large canvas scale that it declares, both come in that many times as
/// large. A layout that would reach beyond the canvas at that size leaves the pages in a row, and a note says
/// so. Names that aren't UTF-8 are read as Windows-1252 ([`layered_ai_from`]).
/// Cancellation stops recovery of the editing copy.
pub fn layered_ai(
    private: &[u8],
    visible: Document,
    warnings: Vec<String>,
    outlined: bool,
    trust: bool,
    unit: f64,
) -> Result<(Document, Vec<String>, bool), String> {
    layered_ai_from(AiLayers::decode(private), visible, warnings, outlined, trust, unit, ai::NameEncoding::default())
}

/// [`layered_ai`] of the editing copy `layers`, as far as it was already decoded and read, with the
/// names that aren't UTF-8 read in `names`.
pub fn layered_ai_from(
    layers: AiLayers,
    visible: Document,
    warnings: Vec<String>,
    outlined: bool,
    trust: bool,
    unit: f64,
    names: ai::NameEncoding,
) -> Result<(Document, Vec<String>, bool), String> {
    let (doc, warnings, read, _) = layered_ai_with_mismatch(layers, visible, warnings, outlined, trust, unit, names)?;
    Ok((doc, warnings, read))
}

/// Like [`layered_ai_from`], also reports whether a visual mismatch forced the PDF fallback.
pub fn layered_ai_with_mismatch(
    layers: AiLayers,
    visible: Document,
    mut warnings: Vec<String>,
    outlined: bool,
    trust: bool,
    unit: f64,
    names: ai::NameEncoding,
) -> Result<(Document, Vec<String>, bool, bool), String> {
    cancel::check().map_err(|e| e.to_string())?;
    let AiLayers { data, structure, alone, mut text, page_widths, page_frame, pdf_trim, mut pdf_part } = layers;
    let srgb_but = pdf_part.srgb_but.take();
    let (page, bounding_source) = match page_frame {
        AiPageFrame::Artboard => (Page::Artboard, None),
        AiPageFrame::BoundingBox(source) => (Page::Artboard, Some(source)),
        AiPageFrame::CropBox => (Page::CropBox, None),
    };
    let data = match data {
        Ok(data) => data,
        Err(why) => {
            note_layers(&mut warnings, Some(&why), None);
            cancel::check().map_err(|e| e.to_string())?;
            return Ok((visible, warnings, false, false));
        }
    };
    let (mut visible, mut warnings) = with_ink_names(visible, warnings, &data, names);
    let copy = EditingCopy { data: &data, names, page_widths: &page_widths, pdf_part: &pdf_part, trim: pdf_trim.as_deref(), unit };
    if !has_layers(&data) {
        copy.give_to(&mut visible, &mut warnings, &mut text, false, None)?;
        return Ok((visible, warnings, false, false));
    }
    // The layers read, with the widths the PDF part gives the characters of its fonts.
    let read = || {
        ai::read_over_page(&data, false, names).map(|mut structure| {
            structure.page_widths = page_widths.clone();
            structure
        })
    };
    // The envelopes of type the page doesn't hold against layers that don't draw as it, and how many
    // envelopes of type the layers had.
    let (mut free, mut count) = (None, 0);
    let structure = structure.unwrap_or_else(&read);
    let layers_read = structure.is_ok();
    // The layers' colors are numbers in the document's profile: the page's sRGB ones are converted
    // to it, to be compared with them and to come in among them. The page as it was read stays for
    // when the layers aren't used.
    let profile = structure.as_ref().ok().and_then(|s| RgbProfile::of(&s.doc));
    let in_profile = srgb_but.zip(profile.as_ref()).map(|((numbers, apart), profile)| {
        let mut converted = apart.map_or_else(|| visible.clone(), |page| with_ink_names(*page, vec![], &data, names).0);
        profile.convert_page(&mut converted, &numbers);
        converted
    });
    let page_art = in_profile.as_ref().unwrap_or(&visible);
    // Bounding Box changes the output frame. When the original PDF page matches the only
    // declared artboard, use it for checking the editing copy against the page's artwork.
    // Keep the cropped PDF document for the normal fallback.
    let comparison = bounding_source.and_then(|source| {
        let source = *source;
        let structure = structure.as_ref().ok()?;
        let [board] = structure.doc.artboards.as_slice() else { return None };
        let [page] = visible.artboards.as_slice() else { return None };
        let declared = structure.to_doc.transform_rect_bbox(structure.artboard?);
        let matches_source = |rect: Rect| (rect.width() - source.width()).abs() <= 0.5 && (rect.height() - source.height()).abs() <= 0.5;
        if !matches_source(declared) || !matches_source(board.rect) {
            return None;
        }
        let mut uncropped = page_art.clone();
        uncropped.artboards[0].rect = source;
        Some((uncropped, page.rect + (board.rect.origin() - source.origin())))
    });
    let (mut page_inks, mut visual_mismatch) = (false, false);
    let built = structure.and_then(|structure| {
        count = structure.warped_type.envelope_count();
        let visible_page = comparison.as_ref().map_or(page_art, |(uncropped, _)| uncropped);
        let weigh = || {
            build_weighing(
                structure,
                &data,
                Some((visible_page, &pdf_part.art_pages)),
                None,
                page,
                outlined,
                trust,
                unit,
                &mut free,
                &mut text,
                &mut page_inks,
                &mut visual_mismatch,
            )
        };
        // Both are drawn through that profile, as the images in it are.
        match &profile {
            Some(profile) => profile.active_in(weigh),
            None => weigh(),
        }
    });
    cancel::check().map_err(|e| e.to_string())?;
    // Layers that waited on the page only for their envelopes of type open alone, as they would
    // have without them, unless one opened live with the layers drawing as the page. Alone, each
    // envelope keeps its drawn art but those the page didn't hold against the layers, which open
    // live as they were weighed. They were weighed on the layers as compared with the page, before
    // any object of them came in as the page's art: those layers aren't used here, whatever came of
    // them.
    let live = free.is_none() && matches!(&built, Ok((done, _)) if holds_type_envelope(&done.layers));
    // Layers that waited on it for the pictures of their linked files keep them where the layers with
    // them draw as the page. Else they open alone too, with the files' previews.
    let pictured = free.is_none()
        && built
            .as_ref()
            .is_ok_and(|(_, notes)| notes.iter().any(|n| n == ai::LINKED_PAGE_PICTURES) && !notes.iter().any(|n| n.starts_with(DREW_DIFFERENTLY)));
    if !live
        && !pictured
        && let Some(alone) = alone
    {
        cancel::check().map_err(|e| e.to_string())?;
        let AlonePageFrames { pages, unit } = *alone;
        let retried = read().ok().and_then(|mut structure| {
            // With none free, nothing needs settling again: every envelope keeps its drawn art.
            if let Some(free) = free.as_deref().filter(|free| !free.is_empty()) {
                structure.warped_type.open_alone(free, count);
            }
            let fonts = PageFonts::of(&visible);
            build_without_page(structure, &data, &pages, unit, &mut text, Some(&fonts)).ok()?.ok()
        });
        cancel::check().map_err(|e| e.to_string())?;
        if let Some((mut done, notes)) = retried {
            done.setup.bleed = visible.setup.bleed;
            return Ok((done, notes, true, false));
        }
    }
    match built {
        Ok((mut done, notes)) => {
            clear_compact_masks(&mut done);
            done.setup.bleed = visible.setup.bleed;
            if let Some((_, crop)) = comparison
                && let [board] = done.artboards.as_mut_slice()
            {
                board.rect = crop;
                done.recenter_canvas();
            }
            let mut all = warnings;
            // The layers keep their inks: the notes on the page's mixed inks are only for its own art.
            all.retain(|n| page_inks || !vectorcraft_pdf::is_inks_note(n));
            all.extend(notes.into_iter().filter(|n| !all.contains(n)).collect::<Vec<_>>());
            cancel::check().map_err(|e| e.to_string())?;
            Ok((done, all, true, false))
        }
        Err(why) => {
            #[cfg(test)]
            PDF_PART_RECOVERIES.with(|count| count.set(count.get() + 1));
            copy.give_to(&mut visible, &mut warnings, &mut text, layers_read, Some(&why))?;
            Ok((visible, warnings, false, visual_mismatch))
        }
    }
}

/// The editing data of a `.ai` whose PDF part comes in, in place of the layers of that data, and what is
/// known of that part.
struct EditingCopy<'a> {
    data: &'a [u8],
    /// The encoding of names that aren't UTF-8.
    names: ai::NameEncoding,
    page_widths: &'a vectorcraft_pdf::PageWidths,
    pdf_part: &'a PdfPart,
    trim: Option<&'a PdfTrim>,
    /// The size in points of a unit of the first page's user space.
    unit: f64,
}

impl EditingCopy<'_> {
    /// Give the PDF part `visible`, with its notes `warnings`, what [`layered_ai`] says it takes from this
    /// data: the sizes of its type, its layers or their locks ([`Self::put_on_layers`]) when the layers can
    /// be read (`layers_read`), its artboards, its swatches and the other parts of the document beside the
    /// art. Data without layers gives no layers, and of its artboards only which is the active one. `why`:
    /// as [`note_layers`] takes it. `text`: as far as it was read from this data. An error only when the
    /// import was canceled.
    fn give_to(
        &self,
        visible: &mut Document,
        warnings: &mut Vec<String>,
        text: &mut ReadText,
        layers_read: bool,
        why: Option<&str>,
    ) -> Result<(), String> {
        let Self { data, unit, trim, .. } = *self;
        let canvas = ai::canvas_scale(data);
        // How many points a unit of the data can be on the pages, when it isn't one.
        let units = [unit, canvas];
        let page_units = if self.pdf_part.page_units.is_empty() { std::slice::from_ref(&self.unit) } else { &self.pdf_part.page_units };
        recover_type_sizes(visible, text, data, self.page_widths, &ai::data_units(page_units, canvas));
        let has_layers = has_layers(data);
        // The pages are still in a row, where none lies over another: the artboards may overlap.
        let (mut on_layers, layer_notes) = if has_layers && layers_read { self.put_on_layers(visible, text, units)? } else { (None, Vec::new()) };
        let mut read = ai::Names::new(self.names);
        let mut board_names = ai::Names::new(self.names);
        let (boards, active) = ai::artboards(data, &mut board_names);
        let page_of = on_layers.as_mut().map(|on: &mut OnLayers| std::mem::take(&mut on.page_of)).unwrap_or_default();
        let drew = |n: &Node| page_that_drew(n, &page_of, &self.pdf_part.art_pages);
        let placed = if has_layers { place_pages(&boards, active, visible, units, &drew) } else { None };
        if placed.is_some() {
            read.absorb(board_names);
        } else if !has_layers && board_scale(&boards, visible, units).is_some() {
            visible.opened_artboard = active_page(active, visible);
        }
        let have = visible.patterns.len();
        let own_palette = use_palette(data, visible, warnings, &mut read);
        use_brushes(data, visible, have, warnings, &mut read);
        let page = LibraryPage::Pdf { unit, boards: &boards, trim };
        let style_inks = use_styles(data, visible, have, page, warnings, &mut read);
        if has_layers {
            note_layers(warnings, why, on_layers.as_ref());
            // A PDF part imported again has the notes of the first time.
            warnings.retain(|note| note != PAGES_IN_A_ROW);
            if placed == Some(false) {
                warnings.push(PAGES_IN_A_ROW.to_string());
            }
        }
        use_symbols(data, visible, own_palette, page, &style_inks, warnings, &mut read);
        use_variables(data, visible, warnings, &mut read);
        // The grid can be on any of several artboards: it comes in when each page lies where its artboard is with
        // the trim box at one place in all pages, and the pages were placed at the scale of the grid, which is
        // that of their trim boxes.
        let pages = board_scale(&boards, visible, units).filter(|_| !self.pdf_part.trims_apart);
        let in_place = |k: f64| pages == Some(k) && page_moves(&boards, visible, k).iter().all(|v| v.hypot() <= 0.5);
        let trim_sizes = trim.and_then(|t| t.sizes.as_deref());
        if boards.len() <= 1 || page_scale(visible, unit, canvas, &boards, trim_sizes).is_some_and(in_place) {
            use_grid(data, visible, page);
        }
        add_notes(warnings, read.notes());
        add_legacy_name_notes(warnings, layer_notes);
        cancel::check().map_err(|e| e.to_string())
    }

    /// Put the art of `visible` on the layers of this data, read again for it, or give the layers of
    /// `visible` the locks of those. `units`: as [`put_on_layers`] takes them. Returns how the art went on
    /// the layers, when it did, and the notes of reading them. An error only when the import was canceled.
    fn put_on_layers(&self, visible: &mut Document, text: &mut ReadText, units: [f64; 2]) -> Result<(Option<OnLayers>, Vec<String>), String> {
        let layers = match ai::read_locks(self.data, self.names) {
            Ok(layers) => layers,
            Err(_) if cancel::is_cancelled() => return Err(cancel::Cancelled.to_string()),
            Err(_) => return Ok((None, Vec::new())),
        };
        let texts = text.texts(self.data, self.page_widths);
        let on_layers = put_on_layers(visible, &self.pdf_part.art_pages, &layers, texts, units);
        if on_layers.is_none() {
            apply_layer_locks(visible, &layers);
            return Ok((None, Vec::new()));
        }
        Ok((on_layers, layers.warnings))
    }
}

/// The PDF part `visible` of a `.ai`, imported again after [`layered_ai_from`] opened the file as that part,
/// with what that took from the editing copy `layers` ([`EditingCopy::give_to`]), taken again. `warnings`:
/// the notes of both imports and of the first time, returned with the notes that `visible` adds. `unit` and
/// `names`: as in [`layered_ai_from`]. Without a copy that can be decoded, `visible` as it is. An error only
/// when the import was canceled.
pub fn ai_pdf_part_again(
    layers: Option<AiLayers>,
    visible: Document,
    mut warnings: Vec<String>,
    unit: f64,
    names: ai::NameEncoding,
) -> Result<(Document, Vec<String>), String> {
    let Some(AiLayers { data: Ok(data), mut text, page_widths, pdf_trim, pdf_part, .. }) = layers else {
        note_layers(&mut warnings, None, None);
        cancel::check().map_err(|e| e.to_string())?;
        return Ok((visible, warnings));
    };
    let (mut visible, mut warnings) = with_ink_names(visible, warnings, &data, names);
    let copy = EditingCopy { data: &data, names, page_widths: &page_widths, pdf_part: &pdf_part, trim: pdf_trim.as_deref(), unit };
    copy.give_to(&mut visible, &mut warnings, &mut text, true, None)?;
    Ok((visible, warnings))
}

/// Say in `warnings` that the layers of the editing data aren't used because of `why`, and what the layers
/// of the document are: those with the PDF part's art on them (`on_layers`), or that part's own. Without
/// `why`, for a PDF part imported again, the note that is there says what they are now.
fn note_layers(warnings: &mut Vec<String>, why: Option<&str>, on_layers: Option<&OnLayers>) {
    let left_empty = on_layers.is_some_and(|on| on.left_empty);
    let after = if let Some(why) = why {
        // Each is a whole message, as a translation has it.
        if left_empty {
            warnings.push(format!("{LAYERS_UNREAD} from its editing data ({why}): {HOLD_PAGE_ART}{LEFT_EMPTY}"));
        } else if on_layers.is_some() {
            warnings.push(format!("{LAYERS_UNREAD} from its editing data ({why}): {HOLD_PAGE_ART}"));
        } else {
            warnings.push(format!("{LAYERS_UNREAD} from its editing data ({why}): {FROM_PDF_PART}"));
        }
        warnings.len()
    } else {
        warnings.retain(|note| note != PAGES_APART);
        let Some((at, note)) = warnings.iter_mut().enumerate().find(|(_, note)| note.starts_with(LAYERS_UNREAD)) else { return };
        let Some(end) = note.rfind(FROM_PDF_PART).or_else(|| note.rfind(HOLD_PAGE_ART)) else { return };
        note.truncate(end);
        note.push_str(if on_layers.is_some() { HOLD_PAGE_ART } else { FROM_PDF_PART });
        if left_empty {
            note.push_str(LEFT_EMPTY);
        }
        at + 1
    };
    if on_layers.is_some_and(|on| on.pages_apart) {
        warnings.insert(after, PAGES_APART.to_string());
    }
}

/// Recovers font sizes and character scales from the editing data using the PDF part's page units.
fn recover_type_sizes(visible: &mut Document, text: &mut ReadText, data: &[u8], page_widths: &vectorcraft_pdf::PageWidths, units: &[f64]) {
    if crate::holds_sized_type(visible)
        && let Some(texts) = text.texts(data, page_widths)
    {
        texts.recover_page_sizes(visible, units);
    }
}

/// Where the layers of a `.ai` whose own can't be used come from, at the end of its [`LAYERS_UNREAD`]
/// note.
pub(crate) const FROM_PDF_PART: &str = "they come from its PDF part";

/// The end of that note when the PDF part's art is on the layers of the editing data ([`put_on_layers`]).
pub(crate) const HOLD_PAGE_ART: &str = "they hold the art of its PDF part";

/// What follows [`HOLD_PAGE_ART`] when a layer that the PDF part doesn't draw had art.
const LEFT_EMPTY: &str = ", and the layers that part doesn't draw come in empty";

/// The note that follows when some pages of the PDF part keep a layer of their own over those
/// ([`OnLayers::pages_apart`]).
pub(crate) const PAGES_APART: &str =
    "the art of some pages wasn't matched with the file's layers: each of those pages comes in on a layer of its own";

/// The note when the pages of the PDF part stay in a row ([`place_pages`]).
pub(crate) const PAGES_IN_A_ROW: &str =
    "the artboards come in side by side: in the file's own layout, an artboard or its art would lie beyond the canvas";

/// The end of the [`LAYERS_UNREAD`] note of an EPS, or of a `.ai` in the legacy format, when its page's art
/// is on the layers of its editing data ([`put_eps_on_layers`]).
pub(crate) const HOLD_EPS_ART: &str = "they hold the art of its page";

/// What follows [`HOLD_EPS_ART`] when a layer that the page doesn't draw had art.
pub(crate) const EPS_LEFT_EMPTY: &str = ", and the layers its page doesn't draw come in empty";

/// Is there an envelope of type (one whose contents hold type) in `nodes` or what they hold?
fn holds_type_envelope(nodes: &[Arc<Node>]) -> bool {
    fn holds_type(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Text(_)) || n.children().is_some_and(|c| c.iter().any(|c| holds_type(c)))
    }
    nodes.iter().any(|n| match &n.kind {
        NodeKind::Envelope { content, .. } => content.iter().any(|c| holds_type(c)),
        _ => n.children().is_some_and(|c| holds_type_envelope(c)),
    })
}

/// Lightweight lock metadata snapshot of a node hierarchy, preserving names and lock states
/// without holding `Arc<Node>` references to the artwork tree.
#[derive(Clone, Debug, Default)]
pub(crate) struct LockTree {
    pub name: Option<String>,
    pub locked: bool,
    pub children: Vec<LockTree>,
}

impl LockTree {
    pub fn from_node(node: &Node) -> Self {
        Self {
            name: node.name.clone(),
            locked: node.locked,
            children: node.children().map(|kids| kids.iter().map(|k| Self::from_node(k)).collect()).unwrap_or_default(),
        }
    }
}

/// Match unique names between visible nodes and private lock trees.
fn unique_name_pairs<T: std::ops::Deref<Target = Node>>(vis_nodes: &[T], priv_nodes: &[LockTree]) -> Vec<(usize, usize)> {
    let mut priv_names: std::collections::HashMap<&str, (usize, usize)> = std::collections::HashMap::new();
    for (i, p) in priv_nodes.iter().enumerate() {
        if let Some(name) = p.name.as_deref() {
            let entry = priv_names.entry(name).or_insert((0, i));
            entry.0 += 1;
        }
    }

    let mut vis_names: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for v in vis_nodes.iter() {
        if let Some(name) = v.name.as_deref() {
            *vis_names.entry(name).or_insert(0) += 1;
        }
    }

    let mut pairs = Vec::new();
    for (v_idx, vis) in vis_nodes.iter().enumerate() {
        if let Some(name) = vis.name.as_deref()
            && vis_names.get(name).copied() == Some(1)
            && let Some(&(1, p_idx)) = priv_names.get(name)
        {
            pairs.push((v_idx, p_idx));
        }
    }
    pairs
}

/// Apply the locks of the layers of `data`, a file's editing data as read, to those of `visible`, its PDF part.
fn apply_layer_locks(visible: &mut Document, data: &ai::Structure) {
    let private_layers: Vec<LockTree> = data.doc.layers.iter().map(|l| LockTree::from_node(l)).collect();
    apply_private_layer_locks(&mut visible.layers, &private_layers);
}

/// Apply lock states from private data layers to visible PDF layers.
pub(crate) fn apply_private_layer_locks(visible_layers: &mut [Arc<Node>], private_layers: &[LockTree]) {
    // Only layers that are evidently the same one (a name unique on both sides) take its locks: one
    // layer each is no evidence, since a PDF part without layers comes in on a layer named for its
    // page, and the editing data it was set aside for may not be the art on it.
    for (v_idx, p_idx) in unique_name_pairs(visible_layers, private_layers) {
        apply_node_locks(Arc::make_mut(&mut visible_layers[v_idx]), &private_layers[p_idx]);
    }
}

fn apply_node_locks(vis: &mut Node, priv_: &LockTree) {
    if priv_.locked {
        vis.locked = true;
    }
    let Some(vis_kids) = vis.children_mut() else { return };
    if vis_kids.is_empty() || priv_.children.is_empty() {
        return;
    }

    for (v_idx, p_idx) in unique_name_pairs(vis_kids.as_slice(), &priv_.children) {
        apply_node_locks(Arc::make_mut(&mut vis_kids[v_idx]), &priv_.children[p_idx]);
    }
}

/// The `.ai` whose editing copy is `private` (as [`layered_ai`] takes it) from its layers alone,
/// without its PDF part, whose pages (each its trim box in points, width and height) are `pages`
/// and are in units of `unit` points (its first page's `UserUnit`): the document and the notes of
/// reading it, when the file's text document makes all of its type and nothing in its layers needs
/// the PDF part (see `build_without_page`). Nothing is compared with the PDF part. Else, as the
/// error, what was decoded and read of the editing copy, for [`layered_ai_from`] once the PDF part
/// is imported. `names`: the encoding of names that aren't UTF-8. `page_widths`: the widths the
/// PDF part gives the characters of its fonts, which tell installed copies of a font apart
/// ([`AiLayers::with_page_widths`]).
pub fn ai_layers_alone(
    private: &[u8],
    pages: &[(f64, f64)],
    unit: f64,
    names: ai::NameEncoding,
    page_widths: vectorcraft_pdf::PageWidths,
) -> Result<(Document, Vec<String>), AiLayers> {
    ai_layers_alone_decoded(ai::decode_private(private), pages, unit, names, page_widths)
}

/// [`ai_layers_alone`] of an editing copy already decoded (`decoded`, as [`decode_ai_private`]
/// gives it, or why it can't be).
pub fn ai_layers_alone_decoded(
    decoded: Result<Vec<u8>, String>,
    pages: &[(f64, f64)],
    unit: f64,
    names: ai::NameEncoding,
    page_widths: vectorcraft_pdf::PageWidths,
) -> Result<(Document, Vec<String>), AiLayers> {
    ai_layers_alone_decoded_with_fonts(decoded, pages, unit, names, page_widths, None)
}

/// [`ai_layers_alone_decoded`], with type in fonts that aren't available set, and its frames
/// fitted, in the fonts `fonts` keeps for them (those the file's PDF part carries).
pub fn ai_layers_alone_decoded_with_fonts(
    decoded: Result<Vec<u8>, String>,
    pages: &[(f64, f64)],
    unit: f64,
    names: ai::NameEncoding,
    page_widths: vectorcraft_pdf::PageWidths,
    fonts: Option<&PageFonts>,
) -> Result<(Document, Vec<String>), AiLayers> {
    let data = match decoded {
        Ok(data) => data,
        Err(why) => {
            return Err(AiLayers {
                data: Err(why),
                structure: None,
                alone: None,
                text: Box::default(),
                page_widths,
                page_frame: AiPageFrame::Artboard,
                pdf_trim: None,
                pdf_part: Box::default(),
            });
        }
    };
    if !has_layers(&data) {
        return Err(AiLayers {
            data: Ok(data),
            structure: None,
            alone: None,
            text: Box::default(),
            page_widths,
            page_frame: AiPageFrame::Artboard,
            pdf_trim: None,
            pdf_part: Box::default(),
        });
    }
    // An image past the hard limits is read as an unread box, which the PDF part's art replaces.
    let mut structure = match ai::read_over_page(&data, false, names) {
        Ok(structure) => structure,
        Err(why) => {
            return Err(AiLayers {
                data: Ok(data),
                structure: Some(Err(why)),
                alone: None,
                text: Box::default(),
                page_widths,
                page_frame: AiPageFrame::Artboard,
                pdf_trim: None,
                pdf_part: Box::default(),
            });
        }
    };
    structure.page_widths = page_widths.clone();
    let mut text = Box::<ReadText>::default();
    // An envelope of type opens live only where the layers with it draw as the page, as the other
    // live envelopes do: the PDF part is imported to compare them with. Should none open live, the
    // layers open alone as they would have, the envelopes keeping their drawn art ([`layered_ai_from`]).
    // Linked files that show a preview wait on it too: it may have their pictures. Placed pages and
    // EPS files keep their preview whatever it has.
    let documents = structure.placed_pages.iter().map(|p| p.id).chain(structure.placed_eps.iter().map(|p| p.id)).collect();
    let waits = structure.warped_type.has_envelopes() || wants_page_pictures(&structure.doc, &documents);
    if waits && alone_scale(&structure, &data, pages, unit, &mut text).is_some() {
        let alone = Some(Box::new(AlonePageFrames { pages: pages.to_vec(), unit }));
        return Err(AiLayers {
            data: Ok(data),
            structure: Some(Ok(structure)),
            alone,
            text,
            page_widths,
            page_frame: AiPageFrame::Artboard,
            pdf_trim: None,
            pdf_part: Box::default(),
        });
    }
    match build_without_page(structure, &data, pages, unit, &mut text, fonts) {
        Ok(Ok((doc, notes))) => Ok((doc, notes)),
        Ok(_) => Err(AiLayers {
            data: Ok(data),
            structure: None,
            alone: None,
            text,
            page_widths,
            page_frame: AiPageFrame::Artboard,
            pdf_trim: None,
            pdf_part: Box::default(),
        }),
        Err(structure) => Err(AiLayers {
            data: Ok(data),
            structure: Some(Ok(structure)),
            alone: None,
            text,
            page_widths,
            page_frame: AiPageFrame::Artboard,
            pdf_trim: None,
            pdf_part: Box::default(),
        }),
    }
}

enum AiPageFrame {
    Artboard,
    BoundingBox(Box<Rect>),
    CropBox,
}

/// A `.ai`'s editing copy decoded, and its layers read when they were, for [`layered_ai_from`]:
/// what [`ai_layers_alone`] read isn't decoded or read again.
pub struct AiLayers {
    page_frame: AiPageFrame,
    pdf_trim: Option<Box<PdfTrim>>,
    /// The editing copy decoded, or why it can't be.
    data: Result<Vec<u8>, String>,
    /// Its layers read with [`ai::read`] as [`layered_ai`] reads them, or why they can't be; `None`
    /// when they are still to be read.
    structure: Option<Result<Box<ai::Structure>, String>>,
    /// The pages and their unit the layers open on without the PDF part, when they wait on it only
    /// for their envelopes of type or the pictures of their linked files ([`ai_layers_alone`]).
    /// Selecting a PDF frame clears this fallback.
    alone: Option<Box<AlonePageFrames>>,
    /// The text objects' frames and the text document of the editing copy, as far as they were read.
    text: Box<ReadText>,
    /// The widths the PDF part gives the characters of its fonts ([`Self::with_page_widths`]).
    page_widths: vectorcraft_pdf::PageWidths,
    /// What the import of the PDF part tells about its art.
    pdf_part: Box<PdfPart>,
}

/// What the import of a `.ai`'s PDF part tells about its art.
#[derive(Default)]
struct PdfPart {
    /// How its RGB colors came in, and the page with them ([`AiLayers::with_srgb_but`]).
    srgb_but: Option<(vectorcraft_pdf::RgbNumbers, Option<Box<Document>>)>,
    /// The page that drew each of its objects ([`AiLayers::with_art_pages`]).
    art_pages: vectorcraft_pdf::ArtPages,
    /// The units of its pages ([`AiLayers::with_page_units`]), empty when they aren't known.
    page_units: Vec<f64>,
    /// Whether the trim box isn't at one place in its pages ([`AiLayers::with_trims_apart`]).
    trims_apart: bool,
}

struct AlonePageFrames {
    pages: Vec<(f64, f64)>,
    unit: f64,
}

struct PdfTrim {
    transform: Option<Affine>,
    sizes: Option<Vec<(f64, f64)>>,
}

impl AiLayers {
    /// Only distinct unfiltered streams can justify growing past the ordinary limit.
    pub fn read_data(opened: &vectorcraft_pdf::Opened) -> Option<Result<Vec<u8>, String>> {
        opened.read_illustrator_data(|private| ai::decode_private_from(private, opened.illustrator_data_has_distinct_raw_streams()))
    }

    /// Borrow the editing copy already read when trying the layers alone.
    pub fn data(&self) -> &Result<Vec<u8>, String> {
        &self.data
    }

    /// The editing copy `private` (as [`layered_ai`] takes it), decoded.
    pub fn decode(private: &[u8]) -> Self {
        Self::decoded(ai::decode_private(private))
    }

    /// An editing copy already decoded (`decoded`, as [`decode_ai_private`] gives it, or why it
    /// can't be).
    pub fn decoded(decoded: Result<Vec<u8>, String>) -> Self {
        Self {
            data: decoded,
            structure: None,
            alone: None,
            text: Box::default(),
            page_widths: Default::default(),
            page_frame: AiPageFrame::Artboard,
            pdf_trim: None,
            pdf_part: Box::default(),
        }
    }

    /// How the PDF part's RGB colors came in ([`vectorcraft_pdf::ImportReport::srgb_but`]): those in
    /// sRGB numbers are converted to the RGB profile the editing copy tags the document with. `apart`:
    /// the page those numbers are for, when it isn't the document that came in
    /// ([`vectorcraft_pdf::ImportReport::apart`]).
    pub fn with_srgb_but(mut self, srgb_but: Option<vectorcraft_pdf::RgbNumbers>, apart: Option<Box<Document>>) -> Self {
        self.pdf_part.srgb_but = srgb_but.map(|numbers| (numbers, apart));
        self
    }

    /// The page that drew each object of the PDF part ([`vectorcraft_pdf::ImportReport::art_pages`]). An object
    /// whose page isn't known is taken for the page with most of it.
    pub fn with_art_pages(mut self, art_pages: vectorcraft_pdf::ArtPages) -> Self {
        self.pdf_part.art_pages = art_pages;
        self
    }

    /// Whether the trim box is at another place in one page of the PDF part than in the first
    /// ([`vectorcraft_pdf::ImportReport::trims_apart`]).
    pub fn with_trims_apart(mut self, apart: bool) -> Self {
        self.pdf_part.trims_apart = apart;
        self
    }

    /// Did the layers wait on the PDF part only for what they can open without ([`Self::open_alone`])?
    pub fn opens_alone(&self) -> bool {
        self.alone.is_some()
    }

    /// The layers without the PDF part, and the notes on them, when they waited on it only for their
    /// envelopes of type or the pictures of their linked files ([`ai_layers_alone`]): what they open
    /// as when it can't be imported. The envelopes keep their drawn art and the images their previews.
    /// Type in fonts that aren't available is set in those `fonts` keeps for it.
    pub fn open_alone(self, fonts: Option<&PageFonts>) -> Option<(Document, Vec<String>)> {
        let Self { data, structure, alone, mut text, .. } = self;
        let (data, structure, pages) = (data.ok()?, structure?.ok()?, alone?);
        build_without_page(structure, &data, &pages.pages, pages.unit, &mut text, fonts).ok()?.ok()
    }

    /// Keep the original PDF frame available when the output is cropped to painted bounds.
    pub fn with_bounding_source(mut self, source: Option<Rect>) -> Self {
        if source.is_some() {
            self.alone = None;
        }
        self.page_frame = source.map_or(AiPageFrame::Artboard, |source| AiPageFrame::BoundingBox(Box::new(source)));
        self
    }

    /// Honor the requested Crop Box when the PDF page differs from the editing data's artboard.
    pub fn with_pdf_crop_box(mut self) -> Self {
        self.page_frame = AiPageFrame::CropBox;
        self.alone = None;
        self
    }

    /// Keep the transform from unrotated trim points into the imported page and the source trim sizes.
    /// When the pages use different rotations or scales, `transform` is absent.
    pub fn with_pdf_trim(mut self, transform: Option<Affine>, sizes: Option<Vec<(f64, f64)>>) -> Self {
        self.pdf_trim = (transform != Some(Affine::IDENTITY) || sizes.is_some()).then(|| Box::new(PdfTrim { transform, sizes }));
        self
    }

    /// The editing copy with `page_widths`, the widths the file's PDF part gives the characters of
    /// its fonts ([`vectorcraft_pdf::Opened::page_widths`]). The widths can select the first
    /// matching face when the font record gives no version, or the only matching face of the
    /// recorded version when the search is complete. Layers already read also receive these
    /// widths, and the text document is read again to select its fonts with them.
    pub fn with_page_widths(mut self, page_widths: vectorcraft_pdf::PageWidths) -> Self {
        if let Some(Ok(structure)) = &mut self.structure {
            structure.page_widths = page_widths.clone();
        }
        self.page_widths = page_widths;
        self.text = Box::default();
        self
    }

    /// Sets the user-space units in points for text size recovery from the PDF pages.
    pub fn with_page_units(mut self, page_units: Vec<f64>) -> Self {
        self.pdf_part.page_units = page_units;
        self
    }
}

/// A `.ai`'s editing copy read from its `AIPrivateData` or `AIPDFPrivateData` streams one after the
/// other (`private`), decoded as it is read: the streams aren't joined first, so they are under the
/// limits of the decoded data alone.
pub fn decode_ai_private(private: impl std::io::Read) -> Result<Vec<u8>, String> {
    ai::decode_private_from(private, false)
}

/// The id of the artboard of `doc` that the editing copy `private` (as [`layered_ai`] takes it)
/// names as its active one (`CropAreaActive`, an index into its `ArtboardArray`), for `doc`
/// restored from the document a `.ai` file carries beside that copy: `None` when the copy names
/// the first artboard, names none, can't be decoded, or names an artboard `doc` doesn't have.
pub fn ai_opened_artboard(private: &[u8], doc: &Document) -> Option<u32> {
    ai_opened_artboard_decoded(&ai::decode_private(private).ok()?, doc)
}

/// [`ai_opened_artboard`] of an editing copy already decoded (`data`, as [`decode_ai_private`]
/// gives it).
pub fn ai_opened_artboard_decoded(data: &[u8], doc: &Document) -> Option<u32> {
    active_page(ai::active_artboard(data), doc)
}

/// The id of the artboard of `doc` at `active`, the index of the editing copy's active artboard
/// that the document embedded beside that copy says ([`vectorcraft_pdf::Editing::active_artboard`]),
/// as [`ai_opened_artboard`] gives it from the copy.
pub fn ai_named_artboard(active: usize, doc: &Document) -> Option<u32> {
    active_page(Some(active), doc)
}

/// `doc` (a file read as its page or PDF part, in place of its layers) with the variables, data
/// sets, active data set and lock of the variable library of its editing data `data`, as [`build`]
/// gives a document read from the layers, and the note about what of the library wasn't read
/// added to `warnings`: its bindings aren't, as the objects they bind aren't the layers' objects.
/// Left as it is when the editing data has no library. `names` reads the library's names and keeps
/// the notes on them.
fn use_variables(data: &[u8], doc: &mut Document, warnings: &mut Vec<String>, names: &mut ai::Names) {
    let read = ai::variables(data, names);
    add_notes(warnings, read.note().into_iter().chain(ai::bindings_note(read.bindings.len() + read.bindings_skipped)).collect());
    if read.present {
        doc.variables = read.variables.into();
    }
}

/// Give `doc` (a file read as its page or PDF part, in place of its layers) the perspective grid of its
/// editing data `data` ([`ai::perspective_grid`]), where the art of that data is on `page` and as large. Data
/// without a list of artboards has the one its header gives. Left out when the artboards of the editing data
/// aren't the pages ([`LibraryPage::space`]), or when the page shows its art turned.
fn use_grid(data: &[u8], doc: &mut Document, page: LibraryPage<'_>) {
    let Some(grid) = ai::perspective_grid(data) else { return };
    let only = grid.board.map(|board| [(String::new(), board)]);
    let page = match (page, &only) {
        (LibraryPage::Pdf { unit, boards: [], trim }, Some(boards)) => LibraryPage::Pdf { unit, boards, trim },
        _ => page,
    };
    if let Some(space) = page.space(doc, ai::canvas_scale(data)) {
        grid.give(doc, space);
    }
}

/// `doc` (a `.ai` read as its PDF part, in place of its layers) with the swatches and color groups
/// of the palette of its editing data `data` in place of the default ones, as [`build`] gives a
/// document read from the layers. The spot and pattern swatches of the PDF part's art that the
/// palette doesn't have follow the palette's swatches, and a spot swatch that the palette has as a
/// plain color stays a spot swatch when the header lists it ([`ai::listed_inks`]). When the header
/// lists inks we don't read, one it doesn't list comes in beside the plain color, which takes a free
/// name. The patterns that the editing data defines come in for the palette's pattern swatches, with
/// the images they show; one whose name a pattern of the PDF part already has takes a free variant of
/// it ([`ai::palette`]). Left as it is when the palette is empty. Whether the palette's swatches came
/// in. `names` reads the palette's names and keeps the notes on those the swatches take; the note for
/// the patterns left out is added to `warnings`.
fn use_palette(data: &[u8], doc: &mut Document, warnings: &mut Vec<String>, names: &mut ai::Names) -> bool {
    let Some(read) = ai::palette(data, &doc.patterns, doc.color_mode, names) else { return false };
    let ai::PaletteSwatches { mut swatches, mut groups, patterns, images, notes } = read;
    add_notes(warnings, notes);
    for (key, blob) in images {
        doc.images.entry(key).or_insert(blob);
    }
    for mut p in patterns {
        p.art = p.art.iter().map(|n| Arc::new(reid_page_art(doc, n))).collect();
        doc.patterns.push(p);
    }
    let named = |name: &str| swatches.iter().chain(groups.iter().flat_map(|g| &g.swatches)).any(|s| s.name == name);
    // An ink that took a default swatch's place may be in a color group.
    let art: Vec<_> =
        doc.swatches_iter().filter(|s| (s.spot || matches!(s.paint, vectorcraft_color::Paint::Pattern { .. })) && !named(&s.name)).cloned().collect();
    // The palette has a spot swatch that tints another one as a plain color: the art's ink of its
    // name takes its place, so that the art keeps its plate.
    let inks: HashMap<&str, &vectorcraft_color::Swatch> = doc.swatches_iter().filter(|s| s.spot).map(|s| (s.name.as_str(), s)).collect();
    let plain: Vec<_> = swatches
        .iter_mut()
        .chain(groups.iter_mut().flat_map(|g| &mut g.swatches))
        .filter(|s| !s.spot && !s.global && matches!(s.paint, vectorcraft_color::Paint::Solid { .. }))
        .filter_map(|s| Some((*inks.get(s.name.as_str())?, s)))
        .collect();
    // The art's inks that a plain swatch of their name may be or not: it may be one the header left
    // out, or a process color whose name the page's writer gave another ink.
    let mut unlisted = BTreeMap::new();
    if !plain.is_empty() {
        let (listed, all) = ai::listed_inks(data, names.encoding);
        for (ink, swatch) in plain {
            if listed.contains(&ink.name) {
                swatch.clone_from(ink);
            } else if !all {
                unlisted.entry(ink.name.clone()).or_insert_with(|| ink.clone());
            }
        }
    }
    swatches.extend(art);
    (doc.swatches, doc.swatch_groups) = (swatches.into(), groups.into());
    if !unlisted.is_empty() {
        let mut free = doc.free_swatch_names();
        let renamed: HashMap<String, String> = unlisted.keys().map(|name| (name.clone(), free.take(name))).collect();
        for swatch in doc.swatches.iter_mut().chain(doc.swatch_groups.iter_mut().flat_map(|g| &mut g.swatches)) {
            if let Some(name) = renamed.get(&swatch.name) {
                swatch.name.clone_from(name);
            }
        }
        doc.swatches.extend(unlisted.into_values());
    }
    true
}

/// `notes` added to `warnings`, those it already has left out.
fn add_notes(warnings: &mut Vec<String>, notes: Vec<String>) {
    for n in notes {
        if !warnings.contains(&n) {
            warnings.push(n);
        }
    }
}

/// Add only the notes on names decoded with a legacy encoding.
fn add_legacy_name_notes(warnings: &mut Vec<String>, mut notes: Vec<String>) {
    notes.retain(|note| {
        (note.starts_with("the name `") && note.ends_with("open the file with another legacyNameEncoding"))
            || note.starts_with("more names that aren't UTF-8 were read as ")
    });
    add_notes(warnings, notes);
}

/// `doc` (a file read as its page or PDF part, in place of its layers) with the brushes of its
/// editing data `data` in place of the default ones, as [`build`] gives a document read from the
/// layers, the patterns of the editing data their art paints with (named apart from the first
/// `have` patterns of `doc`, those of the page or PDF part, as [`use_palette`] names them, which
/// may have added some of them already), and the notes on the brushes left out and their settings
/// added to `warnings`. Left as it is when the editing data has no brushes. `names` reads the brushes' names
/// and keeps the notes on them.
fn use_brushes(data: &[u8], doc: &mut Document, have: usize, warnings: &mut Vec<String>, names: &mut ai::Names) {
    let page = doc.patterns.get(..have).unwrap_or(&doc.patterns);
    let Some(ai::Brushes { brushes, patterns, images, notes }) = ai::brushes(data, page, doc.color_mode, names) else { return };
    for (key, blob) in images {
        doc.images.entry(key).or_insert(blob);
    }
    for mut p in patterns {
        if doc.pattern(&p.name).is_some() {
            continue;
        }
        p.art = p.art.iter().map(|n| Arc::new(reid_page_art(doc, n))).collect();
        doc.patterns.push(p);
    }
    vectorcraft_brush::store(doc, &brushes);
    for note in notes {
        if !warnings.contains(&note) {
            warnings.push(note);
        }
    }
}

/// The visible page that supplies placement and scale for the editing data's library artwork and its
/// perspective grid.
#[derive(Clone, Copy)]
enum LibraryPage<'a> {
    Eps(Affine),
    Pdf { unit: f64, boards: &'a [(String, Rect)], trim: Option<&'a PdfTrim> },
}

impl LibraryPage<'_> {
    /// The art space of the editing data, whose declared large canvas scale is `canvas`, → `doc`, the file read
    /// as this page or PDF part. `None` when the artboards of that data aren't the PDF trim boxes
    /// ([`page_scale`]) or the pages use different rotations or scales.
    fn space(self, doc: &Document, canvas: f64) -> Option<Affine> {
        match self {
            Self::Eps(space) => Some(space * Affine::scale(canvas)),
            Self::Pdf { unit, boards, trim } => {
                let (_, first) = boards.first()?;
                let k = page_scale(doc, unit, canvas, boards, trim.and_then(|t| t.sizes.as_deref()))?;
                let from_trim = trim.map_or(Some(Affine::IDENTITY), |t| t.transform)?;
                Some(from_trim * Affine::new([k, 0.0, 0.0, -k, -first.x0 * k, first.y1 * k]))
            }
        }
    }
}

/// `doc` (a file read as its page or PDF part, in place of its layers) with the graphic styles of
/// its editing data `data` in place of the default ones, as [`build`] gives a document read from
/// the layers. EPS patterns use the visible page's origin. PDF styles use the page scale inferred
/// from the editing artboards, and their patterns follow the trim box inside the selected page.
/// `names` reads the styles' names and keeps the notes on them. Returns the ink names changed by
/// the import so the file's symbols can use the same names.
fn use_styles(
    data: &[u8],
    doc: &mut Document,
    have: usize,
    page: LibraryPage<'_>,
    warnings: &mut Vec<String>,
    names: &mut ai::Names,
) -> HashMap<String, String> {
    let page_patterns = doc.patterns.get(..have).unwrap_or(&doc.patterns);
    let visible_space = match page {
        LibraryPage::Eps(space) => Some(space),
        LibraryPage::Pdf { .. } => None,
    };
    let pattern_placement_known = !matches!(page, LibraryPage::Pdf { trim: Some(PdfTrim { transform: None, .. }), .. });
    let ai::GraphicStyles { mut styles, patterns, images, swatches, canvas_scale, own_size, warning, notes, appearance_note } =
        ai::graphic_styles(data, visible_space.is_some(), page_patterns, doc.color_mode, visible_space, pattern_placement_known, names);
    add_notes(warnings, warning.into_iter().chain(notes).chain(appearance_note.map(str::to_owned)).collect());
    if styles.is_empty() {
        return HashMap::new();
    }
    if let LibraryPage::Pdf { unit, boards, trim } = page {
        let scale = data_scale(doc, unit, canvas_scale, boards, trim.and_then(|t| t.sizes.as_deref()));
        let transform = trim.and_then(|t| t.transform);
        for style in &mut styles {
            if let Some(k) = scale {
                super::build::scale_style(style, k, own_size);
                style.appearance.keep_strokes_in_range();
            }
            if let Some(transform) = transform.filter(|&xf| xf != Affine::IDENTITY) {
                super::build::transform_style_patterns(style, transform);
            }
        }
    }
    for (key, blob) in images {
        doc.images.entry(key).or_insert(blob);
    }
    // Keep the visible page's swatches. The style paints and their tiles follow the same imported ink name.
    let renamed = merge_file_inks(doc, swatches, false, None, vec![]);
    let mut follow = |_: &mut vectorcraft_color::Color, link: &mut Option<String>, _: &mut f32| follow_ink(&renamed, link);
    if !renamed.is_empty() {
        for item in styles.iter_mut().flat_map(|style| &mut style.appearance.items) {
            item.paint_mut().map_links(&mut follow);
        }
    }
    for mut pattern in patterns {
        // test-lint: allow name-scan-in-loop the editing data gives at most MAX_PATTERNS patterns
        if let Some((index, existing)) = doc.patterns.iter_mut().enumerate().find(|(_, p)| p.name == pattern.name) {
            // The palette or brushes already brought the same tile from the editing data.
            if index >= have && !renamed.is_empty() {
                for art in &mut existing.art {
                    vectorcraft_doc::swatches::map_node_solid_paints(Arc::make_mut(art), &mut follow);
                }
            }
            continue;
        }
        pattern.art = pattern
            .art
            .iter()
            .map(|n| {
                let mut art = reid_page_art(doc, n);
                if !renamed.is_empty() {
                    vectorcraft_doc::swatches::map_node_solid_paints(&mut art, &mut follow);
                }
                Arc::new(art)
            })
            .collect();
        doc.patterns.push(pattern);
    }
    doc.graphic_styles = styles.into();
    renamed
}

/// [`page_scale`] when it isn't 1.
fn data_scale(doc: &Document, unit: f64, canvas: f64, boards: &[(String, Rect)], trim_sizes: Option<&[(f64, f64)]>) -> Option<f64> {
    if unit == 1.0 && canvas == 1.0 {
        return None;
    }
    page_scale(doc, unit, canvas, boards, trim_sizes).filter(|k| *k != 1.0)
}

/// How many times as large `doc` (a file read as its PDF part) draws the art of its editing data
/// whose declared large canvas scale is `canvas`: 1 when the editing data's artboards are the size of the
/// PDF trim boxes in points, `unit` when they are in units of `unit` points, else `canvas` when they are
/// the trim boxes' size at that scale. Use `doc`'s page sizes without trim metadata.
fn page_scale(doc: &Document, unit: f64, canvas: f64, boards: &[(String, Rect)], trim_sizes: Option<&[(f64, f64)]>) -> Option<f64> {
    match trim_sizes {
        Some(sizes) => board_scale_with_sizes(boards, sizes.iter().copied(), [unit, canvas]),
        None => board_scale(boards, doc, [unit, canvas]),
    }
}

/// `doc` (a file read as its page or PDF part, in place of its layers) with the symbols of its
/// editing data `data` ([`ai::symbols`]), their Symbol Options, the images their art shows, the
/// patterns the placed PDFs in them paint with, without swatches of their own, and
/// the global and spot colors it is linked to that `doc` has no such swatch for (a color whose name
/// another swatch has takes that swatch's place when it is a default swatch and not `own_palette`,
/// the swatches being those of the editing data's palette, and else comes in under a free variant
/// of the name, which the art then names, as does one whose name a color group has), as [`build`] gives a document read from the layers, and
/// the notes about instances that can't be drawn and blends that keep their drawn steps added to
/// `warnings`. An object of their art linked
/// to a graphic style keeps the link when [`use_styles`] gave `doc` the editing data's styles. The
/// symbols' art is drawn as large as a document read from the layers draws it
/// ([`scale_symbol_art`]): at the editing data's declared large canvas scale for EPS, and at the
/// same trim-derived scale as [`use_styles`] for PDF. At its own size in data VectorCraft wrote.
/// Left as it is when `doc` has symbols
/// already or the editing data has none this reads. `names` reads the symbols' names and keeps the
/// notes on them.
fn use_symbols(
    data: &[u8],
    doc: &mut Document,
    own_palette: bool,
    page: LibraryPage<'_>,
    style_inks: &HashMap<String, String>,
    warnings: &mut Vec<String>,
    names: &mut ai::Names,
) {
    if !doc.symbols.is_empty() {
        return;
    }
    let page_scale = |canvas: f64| match page {
        LibraryPage::Eps(_) => Some(canvas),
        LibraryPage::Pdf { unit, boards, trim } => data_scale(doc, unit, canvas, boards, trim.and_then(|t| t.sizes.as_deref())),
    };
    let Some(read) = ai::symbols(data, doc, names, page_scale) else { return };
    let ai::Symbols {
        symbols,
        guides_warning,
        inks_warning,
        swatch_warnings,
        appearance_note,
        mut images,
        patterns,
        swatches,
        scale,
        blends_drawn,
        limit_note,
        text_notes,
    } = read;
    add_notes(warnings, guides_warning.into_iter().chain(inks_warning).chain(swatch_warnings).collect());
    add_notes(warnings, appearance_note.into_iter().chain(limit_note).chain(text_notes).map(str::to_owned).collect());
    let (mut symbols, options): (Vec<_>, Vec<_>) = symbols.into_iter().unzip();
    if let Some(k) = scale {
        scale_symbol_art(&mut symbols, k);
    }
    if blends_drawn && !warnings.iter().any(|n| n == ai::BLEND_DRAWN) {
        warnings.push(ai::BLEND_DRAWN.to_string());
    }
    // An ink gets no name that a plate without a swatch has, which would then take its color.
    let inks: HashSet<&str> = swatches.iter().map(|s| s.name.as_str()).collect();
    let plates = images.values().flat_map(vectorcraft_doc::ImageBlob::spot_plates).map(|(name, _)| name);
    let plates: Vec<String> = plates.filter(|name| !inks.contains(name.as_str())).collect();
    let renamed = merge_file_inks(doc, swatches, !own_palette, Some(style_inks), plates);
    // The plates of separated images follow their inks as the paints do.
    let plates: Vec<_> = if renamed.is_empty() { vec![] } else { images.keys().map(|key| (key.clone(), &renamed)).collect() };
    let shown = ai::plates::rename(&mut images, plates);
    for (key, blob) in images {
        doc.images.entry(key).or_insert(blob);
    }
    let mut follow = |_: &mut vectorcraft_color::Color, link: &mut Option<String>, _: &mut f32| follow_ink(&renamed, link);
    for (mut symbol, options) in symbols.into_iter().zip(options) {
        let mut art = reid_page_art(doc, &symbol.art);
        ai::plates::show(&mut art, &shown);
        if !renamed.is_empty() {
            vectorcraft_doc::swatches::map_node_solid_paints(&mut art, &mut follow);
        }
        symbol.art = Arc::new(art);
        options.give(doc, &symbol.name);
        doc.symbols.push(symbol);
    }
    for mut pattern in patterns {
        for n in &mut pattern.art {
            let mut art = reid_page_art(doc, n);
            ai::plates::show(&mut art, &shown);
            if !renamed.is_empty() {
                vectorcraft_doc::swatches::map_node_solid_paints(&mut art, &mut follow);
            }
            *n = Arc::new(art);
        }
        doc.patterns.push(pattern);
    }
    // Symbols that hold instances of themselves can't be drawn: those instances go.
    doc.limit_depth_noting(warnings);
}

/// Adds the colors `swatches` of a file's editing data to those of `doc`, under names that neither
/// another color, those still to add included, nor `reserved` has. Returns the new names of those that
/// `doc` has under another one.
fn merge_file_inks(
    doc: &mut Document,
    swatches: Vec<vectorcraft_color::Swatch>,
    replace_defaults: bool,
    aliases: Option<&HashMap<String, String>>,
    reserved: Vec<String>,
) -> HashMap<String, String> {
    // A conflicting color takes a default swatch's place only when replacement was requested.
    // Other collisions, including color group names, give the incoming ink a free name.
    let defaults = replace_defaults.then(|| vectorcraft_color::default_swatches(doc.color_mode.model()));
    let is_default = |have: &vectorcraft_color::Swatch| {
        defaults.as_ref().is_some_and(|(swatches, groups)| swatches.iter().chain(groups.iter().flat_map(|g| &g.swatches)).any(|d| d == have))
    };
    // The document's swatches by name, the built-in Registration swatch included, and the names in
    // use, kept up as inks are added: looked up rather than searched for each ink.
    let registration = vectorcraft_color::swatch::registration();
    let mut known: HashMap<String, vectorcraft_color::Swatch> = HashMap::new();
    for have in doc.swatches_iter().chain([registration]) {
        known.entry(have.name.clone()).or_insert_with(|| have.clone());
    }
    let mut taken: HashSet<String> = known.keys().cloned().chain(doc.swatch_groups.iter().map(|g| g.name.clone())).chain(reserved).collect();
    // The names that colors to add keep: no color added before them is numbered to one of these.
    let mut kept: HashSet<String> = swatches.iter().map(|s| s.name.clone()).filter(|name| !taken.contains(name)).collect();
    taken.extend(kept.iter().cloned());
    let (mut renamed, mut next) = (HashMap::new(), HashMap::new());
    for s in swatches {
        // A name in brackets keeps the document's swatch, except from a spot ink in another color.
        let in_brackets = s.name.starts_with('[') && s.name.ends_with(']');
        let reserved = in_brackets && (!s.spot || s.name == registration.name);
        if let Some(alias) = aliases.and_then(|a| a.get(&s.name))
            && known.get(alias).is_some_and(|have| have.paint == s.paint && have.global == s.global && have.spot == s.spot)
        {
            renamed.insert(s.name, alias.clone());
            continue;
        }
        match known.get(&s.name) {
            // A spot ink takes a swatch of its name and color, but for rounding.
            Some(have) if have == &s || same_ink(have, &s) || reserved => {}
            Some(have) if !in_brackets && is_default(have) => {
                if let Some(default) = doc.swatch_mut(&s.name) {
                    default.clone_from(&s);
                    known.insert(s.name.clone(), s);
                }
            }
            _ => {
                let name = if kept.remove(&s.name) { s.name.clone() } else { ai::free_swatch_name(&mut taken, &mut next, &s.name) };
                if name != s.name {
                    renamed.insert(s.name.clone(), name.clone());
                }
                let added = vectorcraft_color::Swatch { name, ..s };
                known.insert(added.name.clone(), added.clone());
                doc.swatches.push(added);
            }
        }
    }
    renamed
}

fn follow_ink(renamed: &HashMap<String, String>, link: &mut Option<String>) -> bool {
    let Some(new) = link.as_ref().and_then(|l| renamed.get(l)) else { return false };
    *link = Some(new.clone());
    true
}

/// How many points a unit of `boards` (the artboards of a file's editing data, in art space) is in
/// `doc` (the file read as its PDF part: a page per artboard): 1 when there are as many artboards as
/// pages, each the size of its page in points, else the first of `units` above 1 with which each is the
/// size of its page in units of that many points. `None` otherwise.
fn board_scale(boards: &[(String, Rect)], doc: &Document, units: [f64; 2]) -> Option<f64> {
    board_scale_with_sizes(boards, doc.artboards.iter().map(|a| (a.rect.width(), a.rect.height())), units)
}

/// [`board_scale`] for pages of the `sizes` given (width, height).
fn board_scale_with_sizes(boards: &[(String, Rect)], sizes: impl ExactSizeIterator<Item = (f64, f64)> + Clone, units: [f64; 2]) -> Option<f64> {
    if boards.is_empty() || boards.len() != sizes.len() {
        return None;
    }
    let fits =
        |k: &f64| boards.iter().zip(sizes.clone()).all(|((_, b), (w, h))| (b.width() - w / k).abs() <= 0.5 && (b.height() - h / k).abs() <= 0.5);
    let larger = units.into_iter().filter(|unit| unit.is_finite() && *unit > 1.0);
    std::iter::once(1.0).chain(larger).find(fits)
}

/// How far each page of `doc` (as [`place_pages`] takes it) is from its artboard of `boards`, a unit of which
/// is `k` points ([`board_scale`]).
fn page_moves(boards: &[(String, Rect)], doc: &Document, k: f64) -> Vec<Vec2> {
    let Some((_, first)) = boards.first() else { return vec![] };
    // Art space (y up) → the document, the first artboard's top left at the origin, as `read` has it,
    // `k` points a unit.
    let to_doc = Affine::new([k, 0.0, 0.0, -k, -first.x0 * k, first.y1 * k]);
    boards.iter().zip(&doc.artboards).map(|((_, b), page)| to_doc.transform_rect_bbox(*b).origin() - page.rect.origin()).collect()
}

/// The pages of `doc` (a `.ai` read as its PDF part: a page per artboard, in a row) named as
/// `boards` (the artboards of its editing data, in art space) name them, and moved, with the art on
/// each, to where they are, so the artboards keep their names and layout when the layers can't be
/// read (#1068); the page of the artboard at `active` (the active one) is the active artboard. Left
/// as they are unless there are as many artboards as pages, each the size of its page in points or in one
/// of `units` ([`board_scale`]): then the layout is drawn that many times as large. The pages take the
/// names and stay in their row when that layout would put a page, or art on one, beyond the canvas
/// ([`CanvasKind::coord_limit`]). `page_of`: the page of an object, when it is known ([`page_that_drew`]).
/// `None` when the pages are left as they are, else whether they are where the artboards are.
fn place_pages(
    boards: &[(String, Rect)],
    active: Option<usize>,
    doc: &mut Document,
    units: [f64; 2],
    page_of: &dyn Fn(&Node) -> Option<usize>,
) -> Option<bool> {
    let k = board_scale(boards, doc, units)?;
    for ((name, _), a) in boards.iter().zip(&mut doc.artboards) {
        a.name.clone_from(name);
    }
    doc.opened_artboard = active_page(active, doc);
    if boards.len() <= 1 {
        return Some(true);
    }
    let pages: Vec<Rect> = doc.artboards.iter().map(|a| a.rect).collect();
    let moves = page_moves(boards, doc, k);
    let canvas = doc.canvas;
    let page_beyond = pages.iter().zip(&moves).any(|(page, v)| !canvas.contains_rect(*page + *v));
    if page_beyond || doc.layers.iter().any(|layer| moves_art_beyond(layer, &pages, &moves, page_of, canvas)) {
        return Some(false);
    }
    for layer in &mut doc.layers {
        place_art(Arc::make_mut(layer), &pages, &moves, page_of);
    }
    for (a, v) in doc.artboards.iter_mut().zip(&moves) {
        a.rect = a.rect + *v;
    }
    doc.recenter_canvas();
    Some(true)
}

/// The id of the page of `doc` (a `.ai` read as its PDF part: a page per artboard) for the artboard
/// at `active` among those of its editing data, to open the file on: `None` for the first, which a
/// file opens on anyway, or when `doc` has no such page.
fn active_page(active: Option<usize>, doc: &Document) -> Option<u32> {
    active.filter(|i| *i > 0).and_then(|i| doc.artboards.get(i)).map(|a| a.id)
}

/// The index of the page that drew the object `n`, when it is known: the one in `page_of`
/// ([`OnLayers::page_of`]) for `n` or, for a group of pieces, for its first piece, else the one that
/// `art_pages` gives.
fn page_that_drew(n: &Node, page_of: &HashMap<NodeId, usize>, art_pages: &vectorcraft_pdf::ArtPages) -> Option<usize> {
    let drawn_by = |n: &Node| page_of.get(&n.id).copied();
    drawn_by(n).or_else(|| n.children().and_then(|pieces| pieces.first()).and_then(|piece| drawn_by(piece))).or_else(|| art_pages.page_of(n))
}

/// The objects in `layer` (and its sublayers) moved by the move of the page they are on ([`move_with_page`]).
fn place_art(layer: &mut Node, pages: &[Rect], moves: &[Vec2], page_of: &dyn Fn(&Node) -> Option<usize>) {
    let Some(children) = layer.children_mut() else { return };
    for child in children {
        if child.is_layer() {
            place_art(Arc::make_mut(child), pages, moves, page_of);
        } else if let Some(v) = move_with_page(child, pages, moves, page_of) {
            Arc::make_mut(child).transform(Affine::translate(v), PAGE_MOVE);
        }
    }
}

/// How far the object `n` goes when each of `pages` goes as far as `moves` says: as far as the page that
/// `page_of` gives, else the one with most of the object. `None` when it stays where it is.
fn move_with_page(n: &Node, pages: &[Rect], moves: &[Vec2], page_of: &dyn Fn(&Node) -> Option<usize>) -> Option<Vec2> {
    let known = page_of(n).filter(|i| *i < pages.len());
    let page = known.or_else(|| n.visual_bounds().and_then(|r| page_with_most(pages, r)))?;
    moves.get(page).copied().filter(|v| *v != Vec2::ZERO)
}

/// Whether [`place_art`] would take an object in `layer` (or its sublayers) that is on `canvas` beyond it.
fn moves_art_beyond(layer: &Node, pages: &[Rect], moves: &[Vec2], page_of: &dyn Fn(&Node) -> Option<usize>, canvas: CanvasKind) -> bool {
    layer.children().into_iter().flatten().any(|child| {
        if child.is_layer() {
            return moves_art_beyond(child, pages, moves, page_of, canvas);
        }
        move_with_page(child, pages, moves, page_of).is_some_and(|v| goes_beyond(child, v, canvas))
    })
}

/// Whether a move by `v` takes the object `n` from `canvas` beyond it. A group is looked into object by
/// object, so the art that a clipping path hides counts too.
fn goes_beyond(n: &Node, v: Vec2, canvas: CanvasKind) -> bool {
    if let NodeKind::Group { children, .. } = &n.kind {
        return children.iter().any(|c| goes_beyond(c, v, canvas));
    }
    n.geometric_bounds().is_some_and(|b| canvas.contains_rect(b) && !canvas.contains_rect(b + v))
}

/// Which of `pages` art with the box `r` is on: the one with most of it (pages keep only the art that
/// reaches into them), else the nearest.
pub(super) fn page_with_most(pages: &[Rect], r: Rect) -> Option<usize> {
    let fit = |p: &Rect| (p.intersect(r).area().max(0.0), -(p.center() - r.center()).hypot());
    pages.iter().map(fit).enumerate().max_by(|(_, a), (_, b)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))).map(|(i, _)| i)
}

/// A `.ai` saved without its PDF part (its pages show only a placeholder) from its editing copy
/// alone (`private`, the joined `AIPrivateData` streams) → the document and the import's notes.
/// Editing data written on a large canvas comes in at its declared scale: no page holds the size.
/// Names that aren't UTF-8 are read as Windows-1252 ([`ai_alone_with`]). An error when it has art that
/// can't be read ([`ai_alone_decoded_with_fonts`] can leave that art out).
pub fn ai_alone(private: &[u8]) -> Result<(Document, Vec<String>), String> {
    ai_alone_with(private, ai::NameEncoding::default(), Default::default())
}

/// [`ai_alone`], with the names that aren't UTF-8 read in `names`, and `page_widths`, the widths the
/// file's PDF part gives the characters of its fonts when it has one that holds the art
/// ([`AiLayers::with_page_widths`]).
pub fn ai_alone_with(private: &[u8], names: ai::NameEncoding, page_widths: vectorcraft_pdf::PageWidths) -> Result<(Document, Vec<String>), String> {
    ai_alone_decoded(&ai::decode_private(private)?, names, page_widths)
}

/// [`ai_alone_with`] of an editing copy already decoded (`data`, as [`decode_ai_private`] gives it).
pub fn ai_alone_decoded(data: &[u8], names: ai::NameEncoding, page_widths: vectorcraft_pdf::PageWidths) -> Result<(Document, Vec<String>), String> {
    ai_alone_decoded_with_fonts(data, names, page_widths, None, false)
}

/// [`ai_alone_decoded`], with type in fonts that aren't available set, and its frames fitted, in
/// the fonts `fonts` keeps for them (those the file's PDF part carries). With `leave_out`, for a file
/// with no page to show instead, art that can't be read is left out with a note that names it, and is
/// an error when the layers hold no other art or the omission would change a clipping path,
/// the opacity mask of a layer or type, or saved art. Without it, any unread art is an error.
pub fn ai_alone_decoded_with_fonts(
    data: &[u8],
    names: ai::NameEncoding,
    page_widths: vectorcraft_pdf::PageWidths,
    fonts: Option<&PageFonts>,
    leave_out: bool,
) -> Result<(Document, Vec<String>), String> {
    let read = if leave_out { ai::read_leaving_out } else { ai::read_in };
    let mut structure = read(data, true, names)?;
    structure.page_widths = page_widths;
    build_weighing(structure, data, None, fonts, Page::Artboard, false, false, 1.0, &mut None, &mut ReadText::default(), &mut false, &mut false)
}

/// [`ai_alone`] for a `.ai` whose PDF part can't be read, its first page `page` (width and height)
/// points large in units of `unit` points (its `UserUnit`): editing data whose first artboard, or
/// whose art's box, has the page's size in those units, and not in points, comes in `unit` times as
/// large, as [`layered_ai`] reads it. A page turned a quarter (`/Rotate 90`) is measured either
/// way round. Art that can't be read is left out, as with `leave_out` in
/// [`ai_alone_decoded_with_fonts`]. `names`: the encoding of names that aren't UTF-8.
pub fn ai_alone_on_page(private: &[u8], page: (f64, f64), unit: f64, names: ai::NameEncoding) -> Result<(Document, Vec<String>), String> {
    ai_alone_on_page_decoded(&ai::decode_private(private)?, page, unit, names)
}

/// [`ai_alone_on_page`] of an editing copy already decoded (`data`, as [`decode_ai_private`] gives
/// it).
pub fn ai_alone_on_page_decoded(data: &[u8], page: (f64, f64), unit: f64, names: ai::NameEncoding) -> Result<(Document, Vec<String>), String> {
    build_on_page(data, page, unit, names)
}

/// Does the editing data (or a program in the legacy format) have layers?
fn has_layers(data: &[u8]) -> bool {
    data.windows(15).any(|w| w == b"%AI5_BeginLayer")
}

/// The editing copy of the art in the PostScript `ps`: an EPS's private data, else the program
/// itself when it has layers (the legacy format). `None` without one.
fn editing_copy(ps: &[u8]) -> Option<Result<Cow<'_, [u8]>, String>> {
    match ai::eps_data(ps) {
        Some(data) => Some(data.map(Cow::Owned)),
        None => has_layers(ps).then_some(Ok(Cow::Borrowed(ps))),
    }
}

/// A file in the legacy format whose page can't be read (a `.ai` in PostScript form that names its
/// prolog without including it) from its layers alone (`ps`: its program, which has them) → the
/// document and the import's notes. A file whose header says it is in the format (`illustrator`)
/// but whose program has no layers (Illustrator 3 had none; image editors still export their
/// paths so, storytold/photocraft#6036) is read with its art on one layer. `None` when the program
/// has no layers and isn't in the format: other PostScript isn't read as the format's operators.
/// The program of a `.ai` (`ai_file`) has the artboard its header gives ([`Page::Program`]).
/// `names`: the encoding of names that aren't UTF-8.
pub(in super::super) fn program_alone(ps: &[u8], illustrator: bool, ai_file: bool, names: ai::NameEncoding) -> Option<Result<Box<Imported>, String>> {
    if ai::has_eps_data(ps) {
        return None;
    }
    let page = if ai_file { Page::Program } else { Page::Art };
    let read = if has_layers(ps) {
        build(ps, None, page, false, false, 1.0, names)
    } else {
        let program = illustrator.then(|| one_layer(ps)).flatten()?;
        build(&program, None, page, false, false, 1.0, names).map(generated_page_layer)
    };
    Some(read.map(|(document, warnings)| Box::new(Imported { document, warnings, preview: false, line_strokes: HashMap::new() })))
}

/// Mark only the outer layer inserted by `one_layer`, leaving authored children alone.
fn generated_page_layer((mut doc, warnings): (Document, Vec<String>)) -> (Document, Vec<String>) {
    if let Some(layer) = doc.layers.first_mut()
        && layer.name.as_deref() == Some("Layer 1")
    {
        Arc::make_mut(layer).extras_mut().auto_layer_name = Some(1);
    }
    (doc, warnings)
}

/// `ps` with its art (from its `%%EndSetup` to its `%%PageTrailer`, else its `%%Trailer`, else its
/// end) on a layer that shows, prints and isn't locked, as the version 5 format writes one. `None`
/// without a `%%EndSetup`: where the art starts isn't known.
fn one_layer(ps: &[u8]) -> Option<Vec<u8>> {
    let setup = line_with(ps, 0, b"%%EndSetup")?;
    let art = line_with(ps, setup + 1, b"").unwrap_or(ps.len());
    let end = line_with(ps, art, b"%%PageTrailer").or_else(|| line_with(ps, art, b"%%Trailer")).unwrap_or(ps.len());
    let mut out = Vec::with_capacity(ps.len() + 80);
    out.extend_from_slice(ps.get(..art)?);
    out.extend_from_slice(b"\n%AI5_BeginLayer\n1 1 1 1 0 0 0 79 128 255 Lb\n(Layer 1) Ln\n");
    out.extend_from_slice(ps.get(art..end)?);
    out.extend_from_slice(b"\nLB\n%AI5_EndLayer--\n");
    out.extend_from_slice(ps.get(end..)?);
    Some(out)
}

/// Where the first line of `ps` from `from` on that starts with `key` starts.
fn line_with(ps: &[u8], from: usize, key: &[u8]) -> Option<usize> {
    (from..ps.len()).find(|&i| (i == 0 || matches!(ps.get(i - 1), Some(b'\n' | b'\r'))) && ps.get(i..).is_some_and(|rest| rest.starts_with(key)))
}

/// `path` with each open subpath whose last anchor lies on its first (within a thousandth of a
/// point) closed there: the object's own path of type round a closed path is written open, ending
/// on its start, and type on an open path stops at its end, so it had no room to run past it.
pub(super) fn closed_where_ends_meet(mut path: PathData) -> PathData {
    for sp in &mut path.subpaths {
        let (Some(first), Some(last)) = (sp.anchors.first(), sp.anchors.last()) else { continue };
        if sp.closed || sp.anchors.len() < 3 || first.p.distance(last.p) >= 1e-3 {
            continue;
        }
        if let Some(l) = sp.anchors.pop()
            && let Some(a0) = sp.anchors.first_mut()
        {
            a0.h_in = l.h_in;
        }
        sp.closed = true;
    }
    path
}

#[cfg(test)]
mod canceled_page_tests {
    use vectorcraft_doc::cancel::{CancelToken, Cancelled, scope};

    use super::{Affine, AiLayers, Document, HashMap, Imported, ai, ai_pdf_part_again, on_its_page};

    /// An import canceled while the page's art is put on the layers is an error, not the page in one layer.
    #[test]
    fn a_canceled_import_does_not_come_in_as_its_page() {
        let read = |token: &CancelToken| {
            let page = Box::new(Imported { document: Document::new(100.0, 100.0), warnings: vec![], preview: false, line_strokes: HashMap::new() });
            let read = || on_its_page(page, None, (&[], None), "why", (Affine::IDENTITY, None), ai::NameEncoding::default());
            scope(token, None, read).map(|v| v.warnings.len())
        };
        let token = CancelToken::new();
        assert_eq!(read(&token), Ok(1));
        token.cancel();
        assert_eq!(read(&token), Err(Cancelled.to_string()));
    }

    /// Reimporting the PDF part returns the document when the editing data is absent or undecodable,
    /// and returns a cancellation error in both cases when canceled.
    #[test]
    fn reimporting_a_pdf_part_checks_cancellation_without_decoded_layers() {
        let read = |token: &CancelToken, layers: Option<AiLayers>| {
            let page = Document::new(100.0, 100.0);
            let rect = page.artboards[0].rect;
            let read = || ai_pdf_part_again(layers, page, vec![], 1.0, ai::NameEncoding::default());
            scope(token, None, read).map(|(doc, _)| doc.artboards[0].rect == rect)
        };
        let token = CancelToken::new();
        let undecodable = || Some(AiLayers::decoded(Err("bad editing data".into())));
        assert_eq!(read(&token, None), Ok(true));
        assert_eq!(read(&token, undecodable()), Ok(true));
        token.cancel();
        assert_eq!(read(&token, None), Err(Cancelled.to_string()));
        assert_eq!(read(&token, undecodable()), Err(Cancelled.to_string()));
    }
}

#[cfg(test)]
mod merge_inks_tests {
    use vectorcraft_color::{Color, Paint, Swatch, SwatchGroup, default_swatches};
    use vectorcraft_doc::swatches::swatch_scans;

    use super::{Document, HashMap, merge_file_inks};

    fn ink(name: &str, k: f32) -> Swatch {
        Swatch { name: name.into(), paint: Paint::solid(Color::gray(k)), global: true, spot: true }
    }

    fn document() -> Document {
        let mut doc = Document::new(100.0, 100.0);
        doc.swatches = vec![ink("Red", 0.1)].into();
        doc.swatch_groups = vec![SwatchGroup { name: "Inks".into(), swatches: vec![ink("Grouped", 0.2)] }].into();
        doc
    }

    #[test]
    fn a_files_inks_take_free_names_and_equal_ones_are_kept() {
        let mut doc = document();
        let theirs = vec![
            // The document's own, in the list and in a group.
            ink("Red", 0.1),
            ink("Grouped", 0.2),
            // Other colors of a name, one of them the name of a color group.
            ink("Red", 0.5),
            ink("Inks", 0.6),
            ink("New", 0.3),
            // The one just added, then another color of its name.
            ink("New", 0.3),
            ink("New", 0.4),
            // Known in the document under another name.
            ink("Alias", 0.1),
        ];
        let aliases = HashMap::from([("Alias".to_string(), "Red".to_string())]);
        let renamed = merge_file_inks(&mut doc, theirs, false, Some(&aliases), vec![]);
        assert_eq!(doc.swatches.to_vec(), [ink("Red", 0.1), ink("Red 2", 0.5), ink("Inks 2", 0.6), ink("New", 0.3), ink("New 2", 0.4)]);
        let pair = |from: &str, to: &str| (from.to_string(), to.to_string());
        assert_eq!(renamed, HashMap::from([pair("Red", "Red 2"), pair("Inks", "Inks 2"), pair("New", "New 2"), pair("Alias", "Red")]));
    }

    /// With replacement a default swatch takes the file's color in its place, once: the file's
    /// second color of that name gets a free name.
    #[test]
    fn a_files_ink_replaces_a_default_swatch_of_its_name() {
        let mut doc = document();
        let (defaults, _) = default_swatches(doc.color_mode.model());
        let default = defaults.into_iter().find(|s| !s.name.starts_with('[')).unwrap();
        let name = default.name.clone();
        doc.swatches = vec![ink("Red", 0.1), default].into();
        let renamed = merge_file_inks(&mut doc, vec![ink(&name, 0.7), ink(&name, 0.8)], true, None, vec![]);
        let second = format!("{name} 2");
        assert_eq!(doc.swatches.to_vec(), [ink("Red", 0.1), ink(&name, 0.7), ink(&second, 0.8)]);
        assert_eq!(renamed, HashMap::from([(name, second)]));
    }

    /// A numbered ink takes no name that a plate without a swatch has.
    #[test]
    fn a_files_ink_takes_no_reserved_name() {
        let mut doc = document();
        let renamed = merge_file_inks(&mut doc, vec![ink("Red", 0.5), ink("New", 0.3)], false, None, vec!["Red 2".to_string()]);
        assert_eq!(doc.swatches.to_vec(), [ink("Red", 0.1), ink("Red 3", 0.5), ink("New", 0.3)]);
        assert_eq!(renamed, HashMap::from([("Red".to_string(), "Red 3".to_string())]));
    }

    /// A numbered ink takes no name that a later ink of the file has: two inks in one color stay apart.
    #[test]
    fn a_files_ink_takes_no_name_of_a_later_one() {
        let mut doc = document();
        let renamed = merge_file_inks(&mut doc, vec![ink("Red", 0.5), ink("Red 2", 0.5)], false, None, vec![]);
        assert_eq!(doc.swatches.to_vec(), [ink("Red", 0.1), ink("Red 3", 0.5), ink("Red 2", 0.5)]);
        assert_eq!(renamed, HashMap::from([("Red".to_string(), "Red 3".to_string())]));
    }

    /// A spot ink with the name in brackets of a swatch in another color gets a number and leaves that
    /// swatch as it is, also a default one. A process color of such a name takes the document's
    /// swatch, and so does `[Registration]`.
    #[test]
    fn a_files_spot_ink_with_a_name_in_brackets_gets_a_number() {
        let mut doc = document();
        let (defaults, _) = default_swatches(doc.color_mode.model());
        let none = defaults.into_iter().find(|s| s.name == "[None]").unwrap();
        let own = vec![none, ink("[Dye]", 0.1), ink("[Gray]", 0.1)];
        doc.swatches = own.clone().into();
        let process = Swatch { spot: false, ..ink("[Gray]", 0.5) };
        let theirs = vec![ink("[None]", 0.5), ink("[Dye]", 0.5), process, ink("[Registration]", 0.5)];
        let renamed = merge_file_inks(&mut doc, theirs, true, None, vec![]);
        assert_eq!(doc.swatches.to_vec(), [own, vec![ink("[None] 2", 0.5), ink("[Dye] 2", 0.5)]].concat());
        let pair = |name: &str| (name.to_string(), format!("{name} 2"));
        assert_eq!(renamed, HashMap::from([pair("[None]"), pair("[Dye]")]));
    }

    #[test]
    fn a_files_inks_are_added_without_searching_the_document_for_each() {
        const INKS: usize = 200;
        let mut doc = document();
        let before = swatch_scans();
        merge_file_inks(&mut doc, (0..INKS).map(|i| ink(&format!("Ink {i}"), 0.5)).collect(), false, None, vec![]);
        assert_eq!(swatch_scans() - before, 0);
        assert_eq!(doc.swatches.len(), INKS + 1);
    }
}

#[cfg(test)]
mod ink_name_tests {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
    use vectorcraft_doc::{Appearance, PatternDef};

    use super::{Arc, Document, HashMap, Imported, MAX_RESTORED_NAMES, NameLimit, Node, Rect, ai, restore_ink_names, restore_page_ink_names};

    const FULL: &str = "Full name";

    /// A path filled with `fill`.
    fn filled(doc: &mut Document, fill: Paint) -> Node {
        let path = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0));
        Node::path(doc.alloc_id(), path, Appearance::basic(fill, Paint::None, 0.0))
    }

    /// A page with the spot ink `Cut` and the global process color `Plain`: paths filled with a tint
    /// of the ink, with a gradient of the ink and with the process color, a pattern whose tile is in
    /// the ink, and a line's stroke in the ink. With the names `Cut` and `Plain` are short for.
    fn page() -> (Imported, HashMap<String, String>) {
        let swatch = |name: &str, spot: bool| Swatch { name: name.into(), paint: Paint::solid(Color::gray(1.0)), global: true, spot };
        let linked = |name: &str| Paint::Solid { color: Color::gray(0.5), swatch: Some(name.into()), tint: 0.5 };
        let mut document = Document::new(100.0, 100.0);
        document.swatches = vec![swatch("Cut", true), swatch("Plain", false)].into();
        document.swatch_groups = vec![].into();
        let stop = GradientStop { swatch: Some("Cut".into()), ..GradientStop::new(0.0, Color::gray(1.0)) };
        let gradient = Gradient::new(GradientKind::Linear, vec![stop, GradientStop::new(1.0, Color::gray(0.0))]);
        let layer = document.layers[0].id;
        for fill in [linked("Cut"), Paint::Gradient(Box::new(GradientPaint::new(gradient))), linked("Plain")] {
            let node = filled(&mut document, fill);
            document.insert(Some(layer), usize::MAX, node).unwrap();
        }
        let tile = filled(&mut document, linked("Cut"));
        document.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let stroke = filled(&mut document, linked("Cut"));
        let line_strokes = HashMap::from([(stroke.id, Arc::new(stroke))]);
        let inks = HashMap::from([("Cut".to_string(), FULL.to_string()), ("Plain".to_string(), "Another".to_string())]);
        (Imported { document, warnings: vec![], preview: false, line_strokes }, inks)
    }

    /// The swatches that the colors of `page` link to: those of the document, then the lines'.
    fn links(page: &Imported) -> Vec<String> {
        let mut links = vec![];
        let mut add = |p: &Paint| match p {
            Paint::Solid { swatch, .. } => links.extend(swatch.clone()),
            Paint::Gradient(g) => links.extend(g.gradient.stops.iter().filter_map(|s| s.swatch.clone())),
            _ => {}
        };
        page.document.visit_paints(&mut add);
        for stroke in page.line_strokes.values() {
            vectorcraft_doc::swatches::visit_node_paints(stroke, &mut add);
        }
        links
    }

    fn swatches(page: &Imported) -> Vec<&str> {
        page.document.swatches_iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn a_shortened_spot_ink_takes_its_full_name_in_the_swatches_and_every_color() {
        let (mut page, inks) = page();
        restore_ink_names(&mut page, &inks, MAX_RESTORED_NAMES);
        assert_eq!(swatches(&page), [FULL, "Plain"], "a process color isn't an ink");
        assert_eq!(links(&page), [FULL, FULL, "Plain", FULL, FULL]);
        assert!(page.warnings.is_empty());
    }

    #[test]
    fn too_many_custom_colors_warn_only_when_a_page_spot_ink_may_have_a_shortened_name() {
        let full = "v".repeat(128);
        let short = &full[..127];
        let creator = crate::ai_editing::CREATOR_TEXT;
        let limit = 1000;
        let mut data = format!("%!PS-Adobe-3.0\n%%Creator: {creator}\n%%CMYKCustomColor: 1 0 0 0 (Ink 0)\n");
        for index in 1..limit {
            data.push_str(&format!("%%+ 1 0 0 0 (Ink {index})\n"));
        }
        data.push_str(&format!("%%+ 1 0 0 0 ({full})\n%%EndComments\n"));
        let warning = "some spot inks may keep their shortened names: not all custom colors of the file could be read";

        for spot in [true, false] {
            let (mut page, _) = page();
            page.document.swatches.push(Swatch { name: short.into(), paint: Paint::solid(Color::gray(0.2)), global: true, spot });
            restore_page_ink_names(&mut page, data.as_bytes(), ai::NameEncoding::default(), NameLimit::POSTSCRIPT);
            assert_eq!(swatches(&page), ["Cut", "Plain", short]);
            if spot {
                assert_eq!(page.warnings, [warning]);
            } else {
                assert!(page.warnings.is_empty());
            }
        }

        let (mut page, _) = page();
        restore_page_ink_names(&mut page, data.as_bytes(), ai::NameEncoding::default(), NameLimit::POSTSCRIPT);
        assert_eq!(swatches(&page), ["Cut", "Plain"]);
        assert!(page.warnings.is_empty());
    }

    /// The numbers of the shortened names count the inks whose names the document leaves out (one of
    /// spaces) or has as another's (one past the length of a swatch's name).
    #[test]
    fn shortened_names_are_numbered_as_the_header_lists_them() {
        let creator = crate::ai_editing::CREATOR_TEXT;
        let inks = |listed: &[&str]| {
            let colors = listed.iter().map(|n| format!("1 0 0 0 ({n})")).collect::<Vec<_>>().join("\n%%+ ");
            let data = format!("%!PS-Adobe-3.0\n%%Creator: {creator}\n%%CMYKCustomColor: {colors}\n%%EndComments\n");
            ai::shortened_inks(data.as_bytes(), ai::NameEncoding::default(), NameLimit::POSTSCRIPT).unwrap()
        };
        let cut = |c: &str, number: &str| format!("{}{number}", c.repeat(if number.is_empty() { 127 } else { 115 }));

        let spaces = " ".repeat(127);
        let [blank, a, b] = [" ", "A", "B"].map(|end| format!("{spaces}{end}"));
        let expected = [(cut(" ", ""), blank.clone()), (cut(" ", " 2"), a.clone()), (cut(" ", " 3"), b.clone())];
        assert_eq!(inks(&[&blank, &a, &b]), HashMap::from(expected));

        let whole = "v".repeat(1025);
        let short = ai::short_swatch_name(&whole).unwrap();
        let other = format!("{}C", "v".repeat(127));
        let expected = [(cut("v", ""), short.clone()), (cut("v", " 2"), short.clone()), (cut("v", " 3"), other.clone())];
        assert_eq!(inks(&[&whole, &short, &other]), HashMap::from(expected));
    }

    /// Two shortened inks with one full name don't both take it.
    #[test]
    fn one_shortened_ink_takes_a_full_name() {
        let (mut page, mut inks) = page();
        page.document.swatches.push(Swatch { name: "Cut 2".into(), paint: Paint::solid(Color::gray(0.2)), global: true, spot: true });
        inks.insert("Cut 2".into(), FULL.into());
        restore_ink_names(&mut page, &inks, MAX_RESTORED_NAMES);
        assert_eq!(swatches(&page), [FULL, "Plain", "Cut 2"]);
        assert_eq!(links(&page), [FULL, FULL, "Plain", FULL, FULL]);
    }

    /// Past the limit a color loses its link, so none links to a swatch that isn't there.
    #[test]
    fn restored_ink_names_have_a_limit() {
        let (mut page, inks) = page();
        restore_ink_names(&mut page, &inks, 2 * FULL.len() - 1);
        assert_eq!(swatches(&page), [FULL, "Plain"]);
        assert_eq!(links(&page), [FULL, "Plain"]);
        assert_eq!(page.warnings, ["some colors lost the link to their spot ink: the ink names take too much memory"]);
    }

    #[test]
    fn a_shortened_ink_keeps_its_name_when_the_page_has_the_full_one() {
        let (mut page, inks) = page();
        page.document.swatches.push(Swatch { name: FULL.into(), paint: Paint::solid(Color::gray(0.2)), global: true, spot: true });
        restore_ink_names(&mut page, &inks, MAX_RESTORED_NAMES);
        assert_eq!(swatches(&page), ["Cut", "Plain", FULL]);
        assert_eq!(links(&page), ["Cut", "Cut", "Plain", "Cut", "Cut"]);
    }
}

#[cfg(test)]
mod closed_ends_tests {
    use super::{PathData, closed_where_ends_meet};
    use craft_geom::Point;

    /// A path drawn round to its start (the last anchor on the first) is closed there, its first
    /// anchor taking the last one's incoming handle; one whose ends are apart stays open.
    #[test]
    fn a_path_ending_on_its_start_is_closed() {
        let mut bp = kurbo::BezPath::new();
        bp.move_to((100.0, 0.0));
        bp.curve_to((100.0, 55.0), (55.0, 100.0), (0.0, 100.0));
        bp.curve_to((-55.0, 100.0), (-100.0, 55.0), (-100.0, 0.0));
        bp.curve_to((-100.0, -55.0), (-55.0, -100.0), (0.0, -100.0));
        bp.curve_to((55.0, -100.0), (100.0, -55.0), (100.0, 0.0001));
        let closed = closed_where_ends_meet(PathData::from_bezpath(&bp));
        let sp = &closed.subpaths[0];
        assert!(sp.closed && sp.anchors.len() == 4, "{sp:?}");
        assert_eq!(sp.anchors[0].h_in, Point::new(100.0, -55.0));
        let mut open = kurbo::BezPath::new();
        open.move_to((0.0, 0.0));
        open.line_to((50.0, 0.0));
        open.line_to((50.0, 50.0));
        assert!(!closed_where_ends_meet(PathData::from_bezpath(&open)).subpaths[0].closed);
    }
}
