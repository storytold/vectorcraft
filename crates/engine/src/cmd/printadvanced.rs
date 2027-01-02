//! File → Print › Advanced, what needs the renderer and the flattener (the PDF writer does the
//! rest): Print as Bitmap renders each printed region as one image (at `advanced.bitmapResolution`,
//! or the document's raster effects resolution), and a flattener preset
//! flattens transparency, both on the document as it prints (only the layers that print,
//! overprints discarded or simulated in composite output) before it is laid out on paper.
//! PostScript separations flatten their plates instead ([`FlatPlates`]).

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_brush::Brush;
use vectorcraft_color::Paint;
use vectorcraft_doc::cancel;
use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, MAX_SYMBOL_NODES};
use vectorcraft_doc::marks::{MarkedFramesLeftOut, outset};
use vectorcraft_doc::overprint::{DiscardWhite, any_overprints, clear_overprints, darken_overprints};
use vectorcraft_doc::random_transform::{settle_own, takes_own_shares};
use vectorcraft_doc::symbol_overrides::repaints;
use vectorcraft_doc::{
    CharStyle, Document, ImageBlob, ImageObject, InlineBounds, InlinePlacement, Knockout, LayerColor, MAX_INLINE_DEPTH, Node, NodeId, NodeKind,
    SymbolBoxes, TextObject, live,
};
use vectorcraft_eps::Level;
use vectorcraft_flatten::document_shows_transparency;
use vectorcraft_flatten::gradient_inks::{MIXES_SHIFTED, SPOTS_TO_PROCESS};
use vectorcraft_pdf::{DocumentColors, OutputMode, PrintOverprints, PrintPlan, PrintSettings, ProcessPage};
use vectorcraft_render::effects::MarkedFrames;
use vectorcraft_render::{AntiAlias, RenderOptions, effects};
use vectorcraft_text::{FontDb, decorations, laid_out};

use super::fileio::pdf::pdf_error;
use super::flatten::{
    FlattenOptions, FlattenedArt, FlattenerPreset, OverWhite, flatten_document_noting_undecoded, live_instance_warning, mask_drops_on,
};
use super::menucmds::{MAX_PIXELS, unique_key};
use super::rasterfx::{contour_counts, contour_warnings};
use super::{EngineError, Result, bad};

/// The flattener options of `set`'s preset (`None`: transparency prints live); an error naming
/// `cmd` for a preset that is neither built in nor in `saved`.
pub(crate) fn flattener(cmd: &str, set: &PrintSettings, saved: &[FlattenerPreset]) -> Result<Option<FlattenOptions>> {
    let name = set.advanced.flattener_preset.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let o = FlattenOptions::find_preset(name, saved)
        .ok_or_else(|| bad(cmd, format!("flattenerPreset `{name}`: high, medium, low or a saved one (see flattener.presets.list)")))?;
    Ok(Some(o))
}

/// `doc` as Print as Bitmap and the flattener preset of `set` print it (from `saved` presets), or
/// `None` when neither applies. Print as Bitmap is for composite output.
/// `rich_black`: Appearance of Black › Printing / Exporting › Output All Blacks as Rich Black.
#[cfg(test)]
pub(crate) fn prepare(cmd: &str, doc: &Document, set: &PrintSettings, saved: &[FlattenerPreset], rich_black: bool) -> Result<Option<Document>> {
    prepare_noting(cmd, doc, set, saved, rich_black, JobFormat::Pdf(DocumentColors::Profile), &mut PreparedNotes::default())
}

/// The kind of file a print job makes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum JobFormat {
    /// A PDF, and how it writes a CMYK document's colors without a printer profile.
    Pdf(DocumentColors),
    /// PostScript of a language level, which prints the document's colors and takes no printer
    /// profile, and see-through image pixels over white ([`FlattenOptions::over_white`]).
    PostScript(Level),
}

impl JobFormat {
    fn colors(self) -> Option<DocumentColors> {
        match self {
            Self::Pdf(colors) => Some(colors),
            Self::PostScript(_) => None,
        }
    }

    fn level(self) -> Option<Level> {
        match self {
            Self::Pdf(_) => None,
            Self::PostScript(level) => Some(level),
        }
    }
}

/// The inks that `set` gives no plates of their own, by the first options given for each: those that
/// convert to process, a placed file's included, and those that don't print. The RIP makes the plates
/// of In-RIP Separations, also of inks that don't print here.
fn unprinted_plates(set: &PrintSettings) -> BTreeSet<String> {
    let mut seen = HashSet::new();
    let in_rip = set.output.mode == OutputMode::InRip;
    let first = set.output.inks.iter().filter(|ink| seen.insert(ink.name.as_str()));
    first.filter(|ink| ink.convert_to_process || (!ink.print && !in_rip)).map(|ink| ink.name.clone()).collect()
}

/// What [`prepare_noting`] reports about the art it prepares for printing.
#[derive(Default)]
pub(crate) struct PreparedNotes {
    /// Notes on the options, such as an image Print as Bitmap prints below its resolution.
    pub(crate) notes: Vec<String>,
    /// What the printed art loses, such as an image that couldn't be decoded or a Repeater's
    /// distortion, which the job that prints the art cannot find in it.
    pub(crate) losses: Vec<String>,
    /// PostScript only: transparent art was flattened into art on the printed sheets, or pattern fills
    /// were expanded for the images in their tiles.
    pub(crate) transparency_flattened: bool,
    /// PostScript separations only: each plate of a process ink was flattened by itself ([`FlatPlates`]), so
    /// art blends with each of these inks alone.
    pub(crate) process_plates_apart: bool,
    /// Type and strokes that the outline options leave as they are on [`FlatPlates`], for one
    /// [`live_instance_warning`] about all of them.
    pub(crate) live_text: bool,
    pub(crate) live_strokes: bool,
    /// The contour gradients that the flattener drew with their first stop, and at a lower resolution
    /// ([`super::rasterfx::contour_counts`]), on the printed sheets and off them. `losses` has the
    /// notes for those that print.
    pub(crate) flattened_contours: (usize, usize),
}

impl PreparedNotes {
    /// Add what [`flatten_plate`] noted in `plate`, each loss once.
    fn add_plate(&mut self, plate: Self) {
        let mut noted: HashSet<String> = self.losses.iter().cloned().collect();
        self.losses.extend(plate.losses.into_iter().filter(|loss| noted.insert(loss.clone())));
        self.transparency_flattened |= plate.transparency_flattened;
        self.live_text |= plate.live_text;
        self.live_strokes |= plate.live_strokes;
        self.flattened_contours.0 += plate.flattened_contours.0;
        self.flattened_contours.1 += plate.flattened_contours.1;
    }
}

/// [`prepare`], with the note on an image Print as Bitmap prints below `advanced.bitmapResolution`
/// added to `output.notes`. `output.losses` takes what the printed copy lost
/// ([`vectorcraft_pdf::printed_document_noting`]). It also records decode failures that leave art
/// missing from an image made by Print as Bitmap or the flattener, the type and strokes the preset's
/// outline options leave, contour gradients that the flattener draws with their first stop or at a
/// lower resolution, and what the flattener did to art that nests too deep in placed files.
/// These notes use the final sheet areas when available. When the sheets cannot be laid out, losses
/// anywhere in the art count.
pub(crate) fn prepare_noting(
    cmd: &str,
    doc: &Document,
    set: &PrintSettings,
    saved: &[FlattenerPreset],
    rich_black: bool,
    format: JobFormat,
    output: &mut PreparedNotes,
) -> Result<Option<Document>> {
    let composite = set.output.mode == OutputMode::Composite;
    let bitmap = set.advanced.print_as_bitmap && composite;
    let flattener = flattener(cmd, set, saved)?;
    if !bitmap && flattener.is_none() {
        return Ok(None);
    }
    let (mut printed, losses) = vectorcraft_pdf::printed_document_noting(doc, set);
    output.losses.extend(losses);
    if bitmap {
        effects::count_effects_left_incomplete(&printed);
        let failed = vectorcraft_render::decode_failures();
        let (out, resolutions) = bitmap_document(cmd, &printed, set, rich_black)?;
        let lowest = lowest_printed_resolution(&printed, &out, set, resolutions);
        if vectorcraft_render::decode_failures() > failed {
            // The areas come from the bitmap document that prints.
            let pages = vectorcraft_pdf::preview(&out, set).ok().map(|pv| super::print::areas(&pv));
            let undecoded = match pages.as_deref() {
                Some(pages) => bitmap_draws_undecoded(cmd, &printed, set, rich_black, pages)?,
                None => true,
            };
            if undecoded {
                output.losses.push(super::rasterfx::UNDECODED.to_owned());
            }
        }
        output.notes.extend(capped_note(set, lowest));
        return Ok(Some(out));
    }
    let Some(mut o) = flattener else { return Ok(None) };
    if composite && set.advanced.overprints == PrintOverprints::Simulate {
        outline_simulated_characters(cmd, printed.to_mut(), MAX_CHARACTER_OUTLINE_WORK)?;
    }
    // Composite overprints that were discarded or simulated aren't preserved either. Discarding them
    // leaves the spot inks.
    o.discards_overprints = o.preserve_overprints && composite && set.advanced.overprints == PrintOverprints::Discard;
    o.preserve_overprints &= !composite || set.advanced.overprints == PrintOverprints::Preserve;
    o.prints_overprints = o.preserve_overprints;
    o.converts_spots = !composite && set.output.spots_to_process;
    o.converts_process = !vectorcraft_pdf::prints_process_numbers(&printed, set, format.colors());
    o.converted_spots = vectorcraft_pdf::spots_printed_as_process(&printed, set, format.colors());
    o.unprinted_plates = (!composite).then(|| unprinted_plates(set));
    // Level 3 masks fully clear pixels out; Level 2 writes them white too.
    o.over_white = format.level().map(|level| OverWhite::of(&printed, level == Level::Three)).transpose()?;
    o.ink_images = true;
    o.process_images = match format {
        JobFormat::Pdf(colors) => !vectorcraft_pdf::prints_spot_plates(&printed, set, colors),
        JobFormat::PostScript(level) => level != Level::Three,
    };
    o.process_mixes = o.process_images && matches!(format, JobFormat::Pdf(_));
    // Ignoring artboards or skipping blank ones makes the sheets depend on the art. When flattening
    // changes the sheets, check damaged images, art that stays live, art nested too deep, the inks of
    // outlined strokes and flattened PostScript art on the new sheets.
    let mut pages = vectorcraft_pdf::preview(&printed, set).ok().map(|pv| super::print::areas(&pv));
    let postscript = format.level().is_some();
    let follows_art = set.skip_blank || matches!(set.artboards, vectorcraft_pdf::PrintArtboards::Ignore);
    let mut art = (postscript && follows_art).then(FlattenedArt::default);
    let contours = contour_counts();
    let (mut flat, mut notes) = flatten_document_noting_undecoded(&printed, &o, pages.as_deref(), art.as_mut())?;
    if let Some(flat) = &mut flat {
        vectorcraft_pdf::separate_flattened_images(flat, &printed, set).map_err(|e| super::fileio::pdf::pdf_error(cmd, e))?;
    }
    let spots_in_process = notes.spots;
    if follows_art {
        let after = vectorcraft_pdf::preview(flat.as_ref().unwrap_or(&printed), set).ok().map(|pv| super::print::areas(&pv));
        output.losses.extend(notes.lost_inks_warning(after.as_deref()).map(str::to_owned));
        if sheets_changed(pages.as_deref(), after.as_deref()) {
            if notes.undecoded_anywhere || notes.live_anywhere || notes.nested_anywhere || notes.stroke_inks_anywhere {
                // Recheck all the losses in one flattening using the new sheet areas.
                notes = flatten_document_noting_undecoded(&printed, &o, after.as_deref(), None)?.1;
            }
            if let Some(art) = art {
                notes.flattened_on_pages = art.shows_on(after.as_deref());
            }
        }
        pages = after;
    } else {
        output.losses.extend(notes.lost_inks_warning(pages.as_deref()).map(str::to_owned));
    }
    // See-through images over bare paper are not flattened, and neither is a pattern fill that
    // PostScript writes in one paint when nothing else is flattened.
    output.transparency_flattened = postscript && notes.flattened_on_pages;
    note_flattened_contours(&printed, &o, pages.as_deref(), contours, output);
    if notes.undecoded {
        output.losses.push(super::rasterfx::UNDECODED.to_owned());
    }
    output.losses.extend(live_instance_warning(notes.live_text, notes.live_strokes));
    output.losses.extend(notes.clipping_text_warning().map(str::to_owned));
    if spots_in_process {
        output.losses.push(super::flatten::SPOTS_IN_PROCESS.to_owned());
    }
    output.losses.extend(notes.stroke_inks_lost.then(|| SPOTS_TO_PROCESS.to_owned()));
    if notes.shifted {
        output.losses.push(MIXES_SHIFTED.to_owned());
    }
    output.losses.extend(notes.nested);
    Ok(Some(flat.unwrap_or_else(|| printed.into_owned())))
}

/// Count in `output` the contour gradients drawn with their first stop or at a lower resolution since
/// [`contour_counts`] stood at `before`, when `doc` was flattened with `o`, and add the notes for those
/// that show on `pages` to its losses, once each. `None` for `pages`: those anywhere.
fn note_flattened_contours(doc: &Document, o: &FlattenOptions, pages: Option<&[Rect]>, before: (usize, usize), output: &mut PreparedNotes) {
    use super::fileio::{HiddenArtwork, flattened_contour_warnings_over};

    let drew_contours = contour_warnings(before).next().is_some();
    // No sheet means that no artwork is printed.
    if drew_contours && pages.is_none_or(|pages| !pages.is_empty()) {
        let areas = super::print::shown_areas(pages.unwrap_or_default(), false);
        // Print output leaves the layers at 0% opacity out of the flattening.
        let flattener = (o.line_art_ppi.min(o.gradient_ppi), true);
        let flatten = |art: &Document| flatten_document_noting_undecoded(art, o, pages, None).ok().and_then(|(flat, _)| flat);
        for warning in flattened_contour_warnings_over(doc, &areas, flattener, HiddenArtwork::Omitted, flatten) {
            if !output.losses.iter().any(|loss| loss == warning) {
                output.losses.push(warning.to_owned());
            }
        }
    }
    let drawn = contour_counts();
    output.flattened_contours.0 += drawn.0 - before.0;
    output.flattened_contours.1 += drawn.1 - before.1;
}

/// The document as it prints that separations of `set` start from when their plates are flattened with
/// `preset`: placed documents are groups of their art, so that their colors take each plate's ink
/// where they flatten, and keep the Pathfinder effects that combine the faces of their 3D effects. The
/// art's own overprints are gone when `preset` doesn't preserve overprints
/// ([`FlattenOptions::preserve_overprints`]). A plate shows no overprint that put none of its ink down,
/// so they can't be dropped once the plates are made. Overprint Black
/// ([`vectorcraft_pdf::PrintOutput::overprint_black`]) is a setting of the job and applies when the
/// plates are made, whatever `preset` says. `None` when that leaves `doc` as it is. `output.losses`
/// takes what the printed copy lost.
pub(crate) fn separation_source(doc: &Document, set: &PrintSettings, preset: &FlattenOptions, output: &mut PreparedNotes) -> Option<Document> {
    // What brushes draw counts too, also the symbols and patterns that only their art uses, and the art that
    // stands in for a tile of images.
    let brushes_overprint = || {
        let resources = doc.symbols.iter().map(|s| &s.art).chain(doc.patterns.iter().flat_map(|p| p.color_roots()));
        vectorcraft_brush::library(doc).iter().any(brush_art_overprints)
            || vectorcraft_brush::mounted_libraries(doc).any(|(_, library)| library.values().any(brush_art_overprints))
            || resources.map(Arc::as_ref).any(any_overprints)
    };
    let drops = !preset.preserve_overprints && (doc.has_overprint() || brushes_overprint());
    if !drops && !doc.has_placed() {
        return None;
    }
    let (printed, losses) = vectorcraft_pdf::printed_document_noting(doc, set);
    output.losses.extend(losses);
    let mut out = printed.into_owned();
    out.placed_as_groups_awaiting_faces();
    effects::settle_document_pieces(&mut out);
    if !preset.preserve_overprints {
        let symbols = out.symbols.iter_mut().map(|s| &mut s.art);
        let tiles = out.patterns.iter_mut().flat_map(|p| p.color_roots_mut());
        out.layers.iter_mut().chain(symbols).chain(tiles).for_each(clear_overprints);
        clear_brush_overprints(&mut out);
    }
    Some(out)
}

/// Whether the art of `brush` holds anything set to overprint.
fn brush_art_overprints(brush: &Brush) -> bool {
    brush.art().into_iter().any(any_overprints)
}

/// Stop the art of the brushes of `doc` and of its placed documents overprinting.
fn clear_brush_overprints(doc: &mut Document) {
    let clear = |brush: &mut Brush| {
        for art in brush.art_mut() {
            let mut cleared = Arc::new(art.clone());
            clear_overprints(&mut cleared);
            *art = Arc::unwrap_or_clone(cleared);
        }
    };
    let mut brushes = vectorcraft_brush::library(doc);
    if brushes.iter().any(brush_art_overprints) {
        brushes.iter_mut().for_each(clear);
        vectorcraft_brush::store(doc, &brushes);
    }
    let mut mounted = vec![];
    for (key, library) in vectorcraft_brush::mounted_libraries(doc) {
        for (name, mut brush) in library.into_iter().filter(|(_, b)| brush_art_overprints(b)) {
            clear(&mut brush);
            let source = doc.mounted_brush_art(key, &name).map_or(name.as_str(), |(source, _)| source).to_owned();
            mounted.push((key.to_owned(), name, source, brush.art().into_iter().cloned().collect()));
        }
    }
    for (key, name, source, art) in mounted {
        doc.set_mounted_brush_art(&key, name, source, art);
    }
}

/// The plates of a PostScript separation with their transparency flattened with a preset, made one at a time
/// as the writer asks for them. When the process inks can share transparency flattening, their plates are made
/// from one CMYK page ([`ProcessPage`]), so these inks are composited together. The plate of a spot ink is
/// flattened by itself, and art in a spot ink stays on it. Each process plate is flattened by itself too
/// when the job has no such page.
pub(crate) struct FlatPlates<'a> {
    plan: &'a PrintPlan<'a>,
    set: &'a PrintSettings,
    preset: &'a FlattenOptions,
    level: Level,
    process: ProcessPlates,
    /// The process plates that the writer has still to ask for.
    left: usize,
}

/// What [`FlatPlates`] makes the process plates from.
enum ProcessPlates {
    /// The printed process plates have yet to be checked for transparency.
    Unmade,
    /// The process plates show no transparency. Keep the scanned options for outlining.
    NoTransparency(BTreeMap<usize, FlattenOptions>),
    /// Each process plate composites transparency by itself, using the options already scanned when available.
    Each(BTreeMap<usize, FlattenOptions>),
    /// This holds the page before flattening and the flattened document if it changed.
    Page(Box<(ProcessPage, Option<Document>)>),
}

impl<'a> FlatPlates<'a> {
    /// The plates of `plan`, a separation of `set` for PostScript of `level`, flattened with `preset`.
    pub(crate) fn new(plan: &'a PrintPlan<'a>, set: &'a PrintSettings, preset: &'a FlattenOptions, level: Level) -> Self {
        let process = plan.sheets.iter().filter(|sheet| sheet.ink.as_ref().is_some_and(|ink| !ink.spot)).filter_map(|sheet| sheet.plate);
        let left = process.collect::<BTreeSet<_>>().len();
        Self { plan, set, preset, level, process: ProcessPlates::Unmade, left }
    }

    /// The plate that sheet `sheet` of the plan prints, or `None` when it has no transparency to flatten.
    /// `output` takes what the plates report, once for all the plates of a job.
    pub(crate) fn of_sheet(&mut self, sheet: usize, output: &mut PreparedNotes) -> Result<Option<Document>> {
        let plan = self.plan;
        let Some(sheet) = plan.sheets.get(sheet) else { return Ok(None) };
        let Some(index) = sheet.plate else { return Ok(None) };
        let Some(plate) = plan.plates.get(index) else { return Ok(None) };
        let pages = super::print::sheet_areas(plan.sheets.iter().filter(|other| other.plate == sheet.plate));
        let Some(ink) = sheet.ink.as_ref().filter(|ink| !ink.spot) else {
            return flatten_plate(plate, &plate_options(plate, self.preset, self.level)?, &pages, output);
        };
        if matches!(self.process, ProcessPlates::Unmade) {
            self.process = self.process_page(index, &pages, output)?;
            output.process_plates_apart |= matches!(self.process, ProcessPlates::Each(_));
        }
        self.left = self.left.saturating_sub(1);
        if let ProcessPlates::NoTransparency(options) | ProcessPlates::Each(options) = &mut self.process {
            let options = match options.remove(&index) {
                Some(options) => options,
                None => plate_options(plate, self.preset, self.level)?,
            };
            return flatten_plate(plate, &options, &pages, output);
        }
        let ProcessPlates::Page(page) = &self.process else { return Ok(None) };
        let (page, flat) = &**page;
        let made = flat.as_ref().map(|flat| page.plate(flat, plate, &ink.name)).transpose().map_err(|e| pdf_error(super::print::PRINT, e));
        if self.left == 0 {
            // The page is not kept in memory for the plates of the spot inks.
            self.process = ProcessPlates::Unmade;
        }
        made
    }

    /// The page of the process inks, flattened for the parts `pages` of the document that the sheets of each
    /// process plate print. The scan starts at plate `first` and stops at the first printed process plate
    /// that shows transparency.
    fn process_page(&self, first: usize, pages: &[Rect], output: &mut PreparedNotes) -> Result<ProcessPlates> {
        let plan = self.plan;
        let process = plan.sheets.iter().filter(|sheet| sheet.ink.as_ref().is_some_and(|ink| !ink.spot)).filter_map(|sheet| sheet.plate);
        let mut options = BTreeMap::new();
        let mut transparent = false;
        for index in std::iter::once(first).chain(process) {
            if options.contains_key(&index) {
                continue;
            }
            let Some(plate) = plan.plates.get(index) else { continue };
            let o = plate_options(plate, self.preset, self.level)?;
            let areas = if index == first {
                Cow::Borrowed(pages)
            } else {
                Cow::Owned(super::print::sheet_areas(plan.sheets.iter().filter(|sheet| sheet.plate == Some(index))))
            };
            transparent = document_shows_transparency(plate, &o, &areas);
            options.insert(index, o);
            if transparent {
                break;
            }
        }
        if !transparent {
            return Ok(ProcessPlates::NoTransparency(options));
        }
        // The images of a CMYK page that are made for art with alpha are in screen colors.
        if self.preset.preserve_alpha {
            return Ok(ProcessPlates::Each(options));
        }
        let page = ProcessPage::of(&self.plan.doc, self.set).map_err(|e| pdf_error(super::print::PRINT, e))?;
        let Some(page) = page else { return Ok(ProcessPlates::Each(options)) };
        let mut notes = PreparedNotes::default();
        let flatten = || flatten_plate(page.art(), &plate_options(page.art(), self.preset, self.level)?, pages, &mut notes);
        let flat = vectorcraft_pdf::in_separation_spaces(&self.plan.doc, self.set, flatten)?;
        if flat.as_ref().is_some_and(|flat| !page.gives_plates(flat)) {
            // The page doesn't print, so the job reports only what the plates note. The counts are of all the
            // contour gradients that were drawn.
            output.add_plate(PreparedNotes { flattened_contours: notes.flattened_contours, ..Default::default() });
            return Ok(ProcessPlates::Each(options));
        }
        output.add_plate(notes);
        Ok(ProcessPlates::Page(Box::new((page, flat))))
    }
}

/// `plate`, the grays of one ink or the CMYK page of the process inks, with its transparency flattened with
/// `o`, or `None` when it has none to flatten. The sheets of the plate print the parts in `pages`.
/// `output` takes what the plate reports, once for all the plates of a job.
fn flatten_plate(plate: &Document, o: &FlattenOptions, pages: &[Rect], output: &mut PreparedNotes) -> Result<Option<Document>> {
    cancel::check()?;
    let contours = contour_counts();
    let (flat, notes) = flatten_document_noting_undecoded(plate, o, Some(pages), None)?;
    output.transparency_flattened |= notes.flattened_on_pages;
    note_flattened_contours(plate, o, Some(pages), contours, output);
    output.live_text |= notes.live_text;
    output.live_strokes |= notes.live_strokes;
    if notes.undecoded && !output.losses.iter().any(|loss| loss == super::rasterfx::UNDECODED) {
        output.losses.push(super::rasterfx::UNDECODED.to_owned());
    }
    Ok(flat)
}

/// This sets up the flattening options for a grayscale plate or a CMYK page.
fn plate_options(plate: &Document, preset: &FlattenOptions, level: Level) -> Result<FlattenOptions> {
    cancel::check()?;
    // The overprints left on a plate put its ink down, and the art they show is composited here. Images made
    // for a CMYK page hold ink amounts.
    let mut o = FlattenOptions { preserve_overprints: true, plate: true, ink_images: true, ..preset.clone() };
    o.over_white = Some(OverWhite::of(plate, level == Level::Three)?);
    Ok(o)
}

fn sheets_changed(before: Option<&[Rect]>, after: Option<&[Rect]>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => {
            before.len() != after.len()
                || !before.iter().zip(after).all(|(a, b)| {
                    (a.x0 - b.x0).abs() <= 1e-6 && (a.y0 - b.y0).abs() <= 1e-6 && (a.x1 - b.x1).abs() <= 1e-6 && (a.y1 - b.y1).abs() <= 1e-6
                })
        }
        (None, None) => false,
        _ => true,
    }
}

/// Shared limit on artwork copied or generated while outlining simulated character overprints.
const MAX_CHARACTER_OUTLINE_WORK: usize = 100_000;

/// The flattener needs the simulated glyphs' blend on their drawn paths. Ordinary vector PDF
/// printing can simulate them as live text. Mask text has no inks to overprint.
pub(crate) fn outline_simulated_characters(cmd: &str, doc: &mut Document, remaining: usize) -> Result<()> {
    cancel::check()?;
    // Overrides can supply paint or give a stroke weight, so only the flags are known here.
    if !doc.any_node(has_character_overprint_flags) {
        return Ok(());
    }
    let symbols = doc.symbol_boxes().quick();
    let inline_bounds = doc.inline_bounds();
    let remaining = Cell::new(remaining);
    let pass = CharacterOutlines {
        cmd,
        doc,
        white: DiscardWhite::of(doc),
        symbols: &symbols,
        inline_bounds: &inline_bounds,
        remaining: &remaining,
        row_effects: effects::InstanceEffectTransfer::new(&symbols).with_allowance(&remaining),
        passes_on: Cell::new(false),
        reaches: RefCell::default(),
        ids_shared: Cell::new(false),
    };
    let placed = pass.run()?;
    cancel::check()?;
    *doc = placed;
    Ok(())
}

fn has_character_overprint_flags(node: &Node) -> bool {
    matches!(&node.kind, NodeKind::Text(text) if text.runs.iter().any(|run| has_overprint_flags(&run.style)))
}

fn has_overprint_flags(style: &CharStyle) -> bool {
    style.overprint_fill || style.overprint_stroke
}

/// Hidden and fully transparent subtrees paint nothing, so they need no simulated copy.
fn paints(node: &Node) -> bool {
    node.visible && node.opacity > 0.0
}

/// Can interpolating `keys` give a step a flagged character row with paint? A step takes its
/// flags from one key and its paint from both, so the flag and the paint may come from different
/// keys. Paint that `white` discards in every key stays paper white in the steps and gives no ink.
/// Symbol references can repaint characters, so keys holding them count as inking.
fn blend_may_ink(keys: &[Arc<Node>], white: &DiscardWhite) -> bool {
    let inks = |paint: &Paint| !paint.is_none() && !white.discards(paint);
    let (mut fill_flag, mut fill_paint, mut stroke_flag, mut stroke_paint, mut stroke_width, mut references) =
        (false, false, false, false, false, false);
    for key in keys {
        key.walk(&mut |node| match &node.kind {
            NodeKind::Text(text) => {
                for run in &text.runs {
                    references |= run.inline.is_some();
                    let style = &run.style;
                    fill_flag |= style.overprint_fill;
                    fill_paint |= inks(&style.fill);
                    stroke_flag |= style.overprint_stroke;
                    stroke_paint |= inks(&style.stroke);
                    stroke_width |= style.stroke_width > 0.0;
                }
            }
            NodeKind::SymbolInstance { .. } => references = true,
            _ => {}
        });
    }
    references || (fill_flag && fill_paint) || (stroke_flag && stroke_paint && stroke_width)
}

fn has_simulated_ink(style: &CharStyle, white: &DiscardWhite) -> bool {
    let inks = |flag: bool, paint: &Paint| flag && !paint.is_none() && !white.discards(paint);
    inks(style.overprint_fill, &style.fill) || (style.stroke_width > 0.0 && inks(style.overprint_stroke, &style.stroke))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum CharacterScan {
    Flags,
    Ink,
    /// At the drawing limit, require the run to contribute an outlined glyph or decoration.
    DrawnInk,
    PossibleFlags,
    PossibleInk,
}

impl CharacterScan {
    /// A screen ignores the layout and any costly paint overrides.
    fn possible(self) -> Self {
        match self {
            Self::Flags | Self::PossibleFlags => Self::PossibleFlags,
            Self::Ink | Self::DrawnInk | Self::PossibleInk => Self::PossibleInk,
        }
    }

    fn matches_style(self, style: &CharStyle, white: &DiscardWhite) -> bool {
        match self {
            Self::Flags | Self::PossibleFlags => has_overprint_flags(style),
            Self::Ink | Self::DrawnInk | Self::PossibleInk => has_simulated_ink(style, white),
        }
    }
}

#[derive(Clone, Copy)]
struct OutlineDepth<'a> {
    remaining: usize,
    // Added levels on this branch so far, and the enclosing slice groups in this placement.
    slice_levels: usize,
    clip_groups: Option<&'a HashSet<*const Node>>,
    // The art is what an envelope bends. The envelope draws the art of type and symbol instances in
    // perspective on their planes itself, outside the live objects in it (`in_live`).
    in_envelope: bool,
    in_live: bool,
    // [`Surroundings::painted_in_envelope`].
    painted_in_envelope: bool,
    // What becomes of type frames that only Crop Marks draw.
    frames: MarkedFrames,
    // A symbol instance around the art puts it on its plane.
    on_plane: bool,
    // What the objects around the art draw from the type in it.
    type_use: TypeUse,
}

impl OutlineDepth<'_> {
    fn descend(self, levels: usize, slice_levels: usize) -> Self {
        // Once the drawing depth runs out, only the source levels displaced by slicing remain.
        let beyond = levels.saturating_sub(self.remaining);
        OutlineDepth {
            remaining: self.remaining.saturating_sub(levels),
            slice_levels: (self.slice_levels + slice_levels).saturating_sub(beyond),
            clip_groups: None,
            in_envelope: self.in_envelope,
            in_live: self.in_live,
            painted_in_envelope: self.painted_in_envelope,
            frames: self.frames,
            on_plane: self.on_plane,
            type_use: self.type_use,
        }
    }

    /// Does the art of an instance in perspective stay flat here, for the envelope around it to draw?
    fn leaves_flat(self) -> bool {
        self.in_envelope && !self.in_live
    }
}

/// What the objects around an object of the document mean for its outlines.
#[derive(Clone, Copy)]
struct Surroundings {
    /// An envelope bends the outlines later.
    in_envelope: bool,
    /// Between the innermost such envelope and the object, a group has a fill or stroke of its own
    /// ([`painted_in_envelope`]).
    painted_in_envelope: bool,
    /// What the objects around the object draw from the type in it.
    type_use: TypeUse,
    /// The object is in a repeat, which can scale its copies.
    in_repeat: bool,
    /// What becomes of type frames that only Crop Marks draw.
    frames: MarkedFrames,
    /// A group or layer around the object has a fill or stroke of its own. The pieces of the outlines keep
    /// the ids that they share until that paint is art ([`CharacterOutlines::replace`]).
    shared_ids: bool,
    /// Only groups and layers are between the object and that group, so painting it
    /// ([`effects::paint_groups_of_shared_ids`]) paints the groups in the object too.
    painted_around: bool,
    /// The clipping type of the clip group around the object. What that type paints has its id.
    clip_id: Option<NodeId>,
    /// Whether an object at 0% opacity here changes what prints.
    clear: ClearArt,
}

/// What makes objects at 0% opacity change the art around them. Other such objects print nothing.
#[derive(Clone, Copy, Default)]
struct ClearArt {
    /// The objects are in a knockout group, where their shapes remove what is below.
    knockout: bool,
    /// An object around them uses their shapes or bounds: a live object, a compound path or shape, a clipping
    /// path, or a group with a fill, stroke or effect of its own.
    shapes: bool,
}

impl ClearArt {
    /// That of the members of `node`, which is in art with this one.
    fn in_members_of(self, node: &Node) -> Self {
        let made_of_shapes = matches!(node.kind, NodeKind::Compound { .. })
            || node.is_compound_shape()
            || live::is_live(node)
            || node.extras().shaper.is_some()
            || effects::has_own_paint(node)
            || node.appearance.effects.iter().any(|e| e.visible);
        Self { knockout: node.members_knock_out(self.knockout), shapes: self.shapes || made_of_shapes }
    }

    /// Does `node` in this art paint, or change what is painted?
    fn shows(self, node: &Node) -> bool {
        paints(node) || (node.visible && (self.shapes || (self.knockout && !node.knockout_shape)))
    }
}

/// Does `node` draw from the outlines of the type in it, which its characters paint? A compound shape, a Shaper
/// group and a group or layer with a fill or stroke of its own do, and one with effects that do not reshape the
/// faces of its members ([`effects::reshapes_three_d_members`]). So does a symbol instance or live object with
/// effects or a Repeater whose boundary distorts it, but not an envelope, which bends such type as one object. Of
/// the effects on the fills and strokes of `node`, those count that an instance passes on to its art
/// ([`effects::passes_row_effects`]), and on the page the color adjustments and 3D effects too, with which the
/// canvas draws `node` as art. An envelope around `node` (`in_envelope`) bends the type in such an instance or
/// live object so too, and puts the raster effects and color adjustments of `node` itself on the bent art, so
/// those do not count there. [`TypeUse::in_members_of`] has the objects on the page that leave the type as it
/// is although this says that they take its outlines.
fn takes_outlines(node: &Node, in_envelope: bool) -> bool {
    let shown = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible);
    let on_bent_art = |id: &str| in_envelope && (effects::is_raster(id) || effects::is_adjustment(id));
    match &node.kind {
        NodeKind::Envelope { .. } | NodeKind::Text(_) => false,
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            effects::has_pathfinder(node)
                || effects::has_own_paint(node)
                || node.extras().shaper.is_some()
                || (shown(&node.appearance.effects) && !effects::reshapes_three_d_members(node))
        }
        _ => {
            node.appearance.effects.iter().any(|e| e.visible && !on_bent_art(&e.id))
                || matches!(&node.kind, NodeKind::Repeat(r) if r.distorted())
                || effects::passes_row_effects(node)
                || (!in_envelope && (effects::has_adjustment(node) || effects::has_solid(node) || effects::has_revolve(node)))
        }
    }
}

/// What the objects around type draw from it ([`CharacterOutlines::stays_type`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeUse {
    /// The type as it is: only groups, layers and symbol instances are around it, which leave it where it is.
    Page,
    /// The same in a group with a fill or stroke of its own. That paints the outlines of the type and leaves
    /// the type itself as it is, but it takes the shapes that the envelopes in the group bend.
    Painted,
    /// The type with the faces of its own 3D effect, moved, copied or bent.
    Faces,
    /// The solids of a group or layer with a 3D effect, from the fills and strokes of the type.
    Solids,
    /// The outlines, with the paint of the characters. An envelope between the type and the repeat that takes
    /// them bends the type as one object.
    Outlines,
    /// The outlines, also of what an envelope in it bends.
    Shapes,
}

impl TypeUse {
    /// That of the type in `node`, an object of `doc` or of its symbols which has this one itself. An envelope
    /// is around `node` or is `node` for `in_envelope`.
    fn in_members_of(self, doc: &Document, node: &Node, in_envelope: bool) -> Self {
        let only_raster = || node.appearance.effects.iter().all(|e| !e.visible || effects::is_raster(&e.id));
        let three_d = effects::has_solid(node) || effects::has_revolve(node);
        match (self, &node.kind) {
            (Self::Shapes, _) | (_, NodeKind::Text(_)) => self,
            (Self::Solids, _) => {
                if effects::only_holds_members(node) && !shows_effects(node) {
                    self
                } else {
                    Self::Shapes
                }
            }
            // The fills and strokes of the groups around an instance do not paint its art.
            (Self::Painted, NodeKind::SymbolInstance { .. }) if !takes_outlines(node, in_envelope) => Self::Page,
            (Self::Painted, _) => {
                if only_raster() && (effects::holds_or_clips_members(node) || paints_beside_members(node)) {
                    self
                } else {
                    Self::Shapes
                }
            }
            (_, NodeKind::Envelope { .. }) => Self::Faces,
            (Self::Page, _) if paints_beside_members(node) && only_raster() => Self::Painted,
            // Check for solids only when some characters overprint and all visible type paints its own solids.
            // Keeping that type avoids exceeding the solids' member limit when print outlines a symbol instance.
            (Self::Page, _) if three_d && members_keep_type(node) == Some(true) && effects::draws_member_solids(doc, node) => Self::Solids,
            _ if takes_outlines(node, in_envelope) => {
                let bends_first = matches!(node.kind, NodeKind::Repeat(_))
                    && !three_d
                    && !node.appearance.effects.iter().any(|e| e.visible && effects::is_pathfinder(&e.id));
                if bends_first { Self::Outlines } else { Self::Shapes }
            }
            (Self::Outlines, _) => self,
            (Self::Page, NodeKind::SymbolInstance { .. }) => self,
            (Self::Page, _) if effects::holds_or_clips_members(node) && only_raster() => self,
            _ => Self::Faces,
        }
    }

    /// That of the inline graphics in type, or of the symbol instances in a live object, which has this one
    /// itself.
    fn in_inline_graphics(self) -> Self {
        match self {
            Self::Page | Self::Faces => Self::Faces,
            Self::Outlines => self,
            Self::Painted | Self::Solids | Self::Shapes => Self::Shapes,
        }
    }

    /// That of type whose outlines are taken when `taken`, and this one otherwise.
    fn or_shapes(self, taken: bool) -> Self {
        if taken { Self::Shapes } else { self }
    }
}

/// Is `node` a group or layer whose own fills and strokes paint the outlines of its members beside them? Not
/// one that clips, combines or replaces them.
fn paints_beside_members(node: &Node) -> bool {
    effects::has_own_paint(node) && !node.clips() && !node.is_compound_shape() && node.extras().shaper.is_none() && !effects::has_pathfinder(node)
}

/// Does `node` have a visible effect on the object itself?
fn shows_effects(node: &Node) -> bool {
    node.appearance.effects.iter().any(|e| e.visible)
}

/// Is `node` type whose own fills and strokes alone paint the solids of a group with a 3D effect around it?
/// Not type with effects, with inline graphics, or made of what clipping type paints.
fn paints_solids_itself(node: &Node) -> bool {
    matches!(&node.kind, NodeKind::Text(text) if text.runs.iter().all(|run| run.inline.is_none()))
        && node.appearance.items.iter().any(effects::paints)
        && !shows_effects(node)
        && !node.extras().clip_type_paint
}

/// Returns whether any visible member has overprinting characters. Returns `None` if any visible
/// member fails [`keeps_type`].
fn members_keep_type(node: &Node) -> Option<bool> {
    node.children().into_iter().flatten().filter(|member| member.visible).try_fold(false, |found, member| Some(keeps_type(member)? || found))
}

/// Accepts type that paints its own solids and reports whether its characters have overprint flags.
/// Rejects symbol instances and live objects. For other members, checks their visible children and
/// accepts overprinting descendants only in containers that simply hold their members without effects.
fn keeps_type(node: &Node) -> Option<bool> {
    match &node.kind {
        NodeKind::Text(_) => paints_solids_itself(node).then(|| has_character_overprint_flags(node)),
        NodeKind::SymbolInstance { .. } => None,
        _ if live::is_live(node) => None,
        _ => {
            let found = members_keep_type(node)?;
            (!found || (effects::only_holds_members(node) && !shows_effects(node))).then_some(found)
        }
    }
}

/// Is `node`, a group or layer in the surroundings `around`, painted before the outlines in it get ids of
/// their own? An envelope takes the fills and strokes of the groups in it as they are, and a repeat can
/// scale its copies, but not the distances of the geometry effects in them.
fn paints_own(node: &Node, around: Surroundings) -> bool {
    let kept = around.in_envelope || (around.in_repeat && effects::has_geometry(&node.appearance.effects));
    !kept && !around.painted_around && effects::has_own_paint(node)
}

/// Does a group in the envelope around the members of `node` paint them with a fill or stroke of its own?
/// `painted` says so for `node` itself, and `in_envelope` whether an envelope is around it.
fn painted_in_envelope(node: &Node, in_envelope: bool, painted: bool) -> bool {
    !matches!(node.kind, NodeKind::Envelope { .. }) && (painted || (in_envelope && effects::has_own_paint(node)))
}

impl Surroundings {
    /// Those of an artwork root of the document, a layer or stored art, which can be in a knockout group
    /// (`knockout`).
    fn root(is_layer: bool, knockout: bool) -> Self {
        Self {
            in_envelope: false,
            painted_in_envelope: false,
            type_use: if is_layer { TypeUse::Page } else { TypeUse::Faces },
            in_repeat: false,
            frames: MarkedFrames::Members,
            shared_ids: false,
            painted_around: false,
            clip_id: None,
            clear: ClearArt { knockout, shapes: false },
        }
    }

    /// Those of the members of `node`, an object of `doc` which has these itself. The guard is that of
    /// [`MarkedFrames::in_members_of`].
    fn in_members_of(self, doc: &Document, node: &Node) -> (Self, Option<MarkedFramesLeftOut>) {
        let (frames, left_out) = self.frames.in_members_of(node, false);
        let members = Self {
            in_envelope: self.in_envelope || matches!(node.kind, NodeKind::Envelope { .. }),
            painted_in_envelope: painted_in_envelope(node, self.in_envelope, self.painted_in_envelope),
            type_use: self.type_use.in_members_of(doc, node, self.in_envelope),
            in_repeat: self.in_repeat || matches!(node.kind, NodeKind::Repeat(_)),
            frames,
            painted_around: self.painted_around && matches!(node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }),
            clip_id: clipping_text(node).map(|clip| clip.id),
            clear: self.clear.in_members_of(node),
            ..self
        };
        (members, left_out)
    }
}

/// Collect the ids of `node`, its descendants and the art of the opacity masks in it.
fn collect_ids(node: &Node, ids: &mut HashSet<NodeId>) {
    ids.insert(node.id);
    if let Some(mask) = &node.extras().mask {
        collect_ids(&mask.art, ids);
    }
    for child in node.children().into_iter().flatten() {
        collect_ids(child, ids);
    }
}

/// The objects that get new ids: those with one of these ids, or all of them for `None`.
type Renewed<'a> = Option<&'a HashSet<NodeId>>;

/// Does `node` get a new id that changes the values of a Transform effect of its own with Random on?
fn takes_other_shares(node: &Node, renewed: Renewed<'_>) -> bool {
    renewed.is_none_or(|ids| ids.contains(&node.id)) && takes_own_shares(node)
}

/// [`takes_other_shares`] for blend key `key` or an object in it that draws under its own id. The copies
/// of a repeat draw with id 0.
fn key_takes_other_shares(key: &Node, renewed: Renewed<'_>) -> bool {
    takes_other_shares(key, renewed)
        || (!matches!(key.kind, NodeKind::Repeat(_)) && key.children().into_iter().flatten().any(|c| key_takes_other_shares(c, renewed)))
}

type ReachCache<'a> = HashMap<(&'a str, usize, u32, CharacterScan), bool>;
type RowOutliner<'a> = &'a dyn Fn(&Node, usize, usize, bool) -> Option<Node>;

struct CharacterOutlines<'a> {
    cmd: &'a str,
    doc: &'a Document,
    white: DiscardWhite,
    symbols: &'a SymbolBoxes<'a>,
    inline_bounds: &'a InlineBounds<'a>,
    remaining: &'a Cell<usize>,
    row_effects: effects::InstanceEffectTransfer<'a>,
    /// Does an instance around the art being outlined add its fill and stroke effects to it later?
    passes_on: Cell<bool>,
    reaches: RefCell<ReachCache<'a>>,
    /// Outlines in the group being painted have kept the ids that their pieces share.
    ids_shared: Cell<bool>,
}

impl<'a> CharacterOutlines<'a> {
    fn run(&self) -> Result<Document> {
        let mut placed = self.doc.clone();
        // A definition can be drawn at several inline depths. Outline its actual placements and
        // keep the shared original, including its geometry for inline layout.
        let symbols = std::mem::take(&mut placed.symbols);
        let mut roots: Vec<_> = placed.art_roots().cloned().collect();
        let on_page = self.doc.layers_in_knockout_page();
        for (i, root) in roots.iter_mut().enumerate() {
            // The roots after the layers are stored art, which can be drawn in a knockout group.
            let is_layer = i < self.doc.layers.len();
            let around = Surroundings::root(is_layer, !is_layer || on_page(root.id));
            self.replace(root, &mut placed, MAX_DRAWN_DEPTH, around)?;
        }
        for (root, outlined) in placed.art_roots_mut().zip(roots) {
            *root = outlined;
        }
        placed.symbols = symbols;
        Ok(placed)
    }

    /// The scans follow the same symbol and inline depth limits.
    fn reaches_characters(&self, node: &Node, depth: usize, inline_depth: u32, scan: CharacterScan) -> Result<bool> {
        cancel::check()?;
        if depth == 0 {
            return Ok(false);
        }
        match &node.kind {
            NodeKind::Text(text) => {
                return self.text_reaches_characters(text, depth, inline_depth, scan);
            }
            NodeKind::SymbolInstance { symbol, .. } if matches!(scan, CharacterScan::Ink | CharacterScan::DrawnInk) => {
                return self.instance_reaches_ink(node, symbol, depth - 1, inline_depth, scan);
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                let scan = if scan == CharacterScan::PossibleInk && repaints(node) { CharacterScan::PossibleFlags } else { scan };
                return self.symbol_reaches_characters(symbol, depth - 1, inline_depth, scan);
            }
            NodeKind::Blend { children, .. } => {
                // Interpolation can produce visible ink even when a key is hidden or has no drawn ink.
                // At the drawing limit, a step can take a key's flag and a paint mixed from both keys.
                if scan == CharacterScan::DrawnInk && !blend_may_ink(children, &self.white) {
                    return Ok(false);
                }
                for child in children {
                    if self.reaches_characters(child, depth - 1, inline_depth, CharacterScan::PossibleFlags)? {
                        return Ok(true);
                    }
                }
            }
            _ => {
                // Symbol and inline roots draw as placed. Ordinary children obey visibility.
                let skipped = node.clipping_path_index().filter(|_| clipping_text(node).is_none());
                let members = node.children().into_iter().flatten().enumerate().filter(|(i, child)| skipped != Some(*i) && paints(child));
                for (_, child) in members {
                    if self.reaches_characters(child, depth - 1, inline_depth, scan)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn text_reaches_characters(&self, text: &TextObject, depth: usize, inline_depth: u32, scan: CharacterScan) -> Result<bool> {
        let own_ink = text.runs.iter().any(|run| scan.matches_style(&run.style, &self.white));
        if own_ink && !matches!(scan, CharacterScan::Ink | CharacterScan::DrawnInk) {
            return Ok(true);
        }
        // Candidate scans recurse through references without layout or repainted copies.
        let possible = scan.possible();
        let mut inline_candidate = false;
        if inline_depth < MAX_INLINE_DEPTH && depth > 1 {
            for graphic in text.runs.iter().filter_map(|run| run.inline.as_ref()) {
                if self.symbol_reaches_characters(&graphic.symbol, depth - 1, inline_depth + 1, possible)? {
                    inline_candidate = true;
                    break;
                }
            }
        }
        if scan == possible || !(own_ink || inline_candidate) {
            return Ok(inline_candidate);
        }
        let text = self.inline_bounds.resolve(text);
        let db = FontDb::global();
        let drawn = laid_out(&text);
        if own_ink {
            let inks = |run: usize| text.runs.get(run).is_some_and(|run| has_simulated_ink(&run.style, &self.white));
            if drawn.glyphs.iter().chain(&drawn.ruby).any(|g| !g.outline.elements().is_empty() && inks(g.run))
                || decorations(&drawn, db, &text).into_iter().any(|(run, _)| inks(run))
            {
                return Ok(true);
            }
        }
        if inline_candidate {
            for inline in &drawn.inlines {
                let Some(graphic) = text.runs.get(inline.run).and_then(|run| run.inline.as_ref()) else { continue };
                if self.symbol_reaches_characters(&graphic.symbol, depth - 1, inline_depth + 1, scan)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn instance_reaches_ink(&self, node: &Node, name: &str, depth: usize, inline_depth: u32, scan: CharacterScan) -> Result<bool> {
        // Placements with unchanged paints share the definition's ink result.
        if !repaints(node) {
            return self.symbol_reaches_characters(name, depth, inline_depth, scan);
        }
        // Repainting preserves character flags and symbol references, so reuse the definition's flag result.
        if !self.symbol_reaches_characters(name, depth, inline_depth, CharacterScan::Flags)? {
            return Ok(false);
        }
        let Some(symbol) = self.symbols.symbol(name) else { return Ok(false) };
        self.charge_copy(&symbol.art)?;
        let painted = vectorcraft_render::instance_art(&symbol.art, node);
        self.reaches_characters(&painted, depth, inline_depth, scan)
    }

    fn symbol_reaches_characters(&self, name: &str, depth: usize, inline_depth: u32, scan: CharacterScan) -> Result<bool> {
        cancel::check()?;
        let Some(symbol) = self.symbols.symbol(name) else { return Ok(false) };
        let key = (symbol.name.as_str(), depth, inline_depth, scan);
        if let Some(&reaches) = self.reaches.borrow().get(&key) {
            return Ok(reaches);
        }
        let reaches = self.reaches_characters(&symbol.art, depth, inline_depth, scan)?;
        self.reaches.borrow_mut().insert(key, reaches);
        Ok(reaches)
    }

    /// Replace the type and symbol instances under `node` that draw simulated ink with their outlines.
    ///
    /// The marks that characters carry, and what clipping type paints beside its clip group, are told by
    /// the ids they share, so a group or layer with a fill or stroke of its own is painted before the
    /// outlines in it get ids of their own ([`paints_own`]).
    fn replace(&self, node: &mut Arc<Node>, placed: &mut Document, depth: usize, mut around: Surroundings) -> Result<()> {
        cancel::check()?;
        if depth == 0 || !paints(node) {
            return Ok(());
        }
        if matches!(node.kind, NodeKind::Blend { .. }) {
            around.type_use = around.type_use.in_members_of(self.doc, node, around.in_envelope);
            let Some(mut art) = self.expand_character_blend(node, depth, 0)? else { return Ok(()) };
            super::live::fix_ids(placed, &mut art);
            *node = Arc::new(art);
        }
        if !paints_own(node, around) {
            return self.replace_parts(node, placed, depth, around);
        }
        let source = Arc::clone(node);
        self.replace_parts(node, placed, depth, Surroundings { shared_ids: true, painted_around: true, ..around })?;
        if self.ids_shared.get() {
            self.paint_groups_of_shared_ids(node)?;
            if !around.shared_ids {
                self.ids_shared.set(false);
                self.renew_ids(placed, &source, node, around.clear)?;
            }
        }
        Ok(())
    }

    /// [`Self::replace`] in `node`, which is no blend, without painting `node`.
    fn replace_parts(&self, node: &mut Arc<Node>, placed: &mut Document, depth: usize, around: Surroundings) -> Result<()> {
        effects::unmark_empty_type_clip(node, around.frames);
        // Those of the members of a clip group, which is taken apart here. `replace_children` finds the others.
        let members = if clipping_text(node).is_some() { around.in_members_of(self.doc, node).0 } else { around };
        let contents = member_pointers(node);
        let mut replace_part = |part: &mut Arc<Node>| {
            // What the clipping type paints is drawn as outlines.
            let type_use = members.type_use.or_shapes(!contents.contains(&Arc::as_ptr(part)));
            self.replace(part, placed, depth - 1, Surroundings { type_use, ..members })
        };
        if let Some(clip) = clipping_text(node)
            && self.reaches_characters(clip, depth - 1, 0, CharacterScan::Ink)?
            && let Some(mut separated) = effects::try_separate_type_clip_reserving(node, |nodes| self.charge(nodes), &mut replace_part)?
        {
            self.charge(effects::carry_marks_without_region(node, &mut separated, members.frames))?;
            let mut separated = Arc::new(separated);
            if around.shared_ids && effects::shares_ids(&separated) {
                self.ids_shared.set(true);
            } else {
                self.renew_ids(placed, node, &mut separated, around.clear)?;
            }
            *node = separated;
        } else if matches!(node.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. })
            && self.reaches_characters(node, depth, 0, CharacterScan::Ink)?
        {
            // With `in_live`, objects in perspective are put on their planes here, and the envelope bends the result.
            let Surroundings { in_envelope, painted_in_envelope, frames, type_use, .. } = around;
            let depth = OutlineDepth {
                remaining: depth,
                slice_levels: 0,
                clip_groups: None,
                in_envelope,
                in_live: in_envelope,
                painted_in_envelope,
                frames,
                on_plane: false,
                type_use,
            };
            self.outline(node, depth, 0, &effects::InstanceRowEffects::default())?;
            // Only the outlines of characters overprint here, which take no brush.
            darken_overprints(node, &self.white, &placed.images, &|_, _| false);
            clear_overprints(node);
            if matches!(node.kind, NodeKind::Text(_)) {
                // It stays the object it is, with its id and effects ([`Self::stays_type`]).
                return Ok(());
            }
            let keeps_ids = around.shared_ids && (around.clip_id == Some(node.id) || effects::shares_ids(node));
            if !in_envelope && !(keeps_ids && around.painted_around) {
                self.paint_groups_of_shared_ids(node)?;
            }
            if keeps_ids {
                self.ids_shared.set(true);
            } else {
                let mut settled = self.settled(node, None, true, around.clear)?.unwrap_or_else(|| Node::clone(node));
                effects::keep_pieces_told(&mut settled);
                *node = Arc::new(placed.reid(&settled));
            }
        } else if node.children().is_some() {
            self.replace_children(Arc::make_mut(node), placed, depth - 1, around)?;
        }
        Ok(())
    }

    /// Paint the groups whose pieces are told by shared ids before the outlines get ids of their own.
    fn paint_groups_of_shared_ids(&self, node: &mut Arc<Node>) -> Result<()> {
        let mut left = self.remaining.get();
        let painted = effects::paint_groups_of_shared_ids(Some(self.doc), node, &mut left);
        self.remaining.set(left);
        if painted { Ok(()) } else { Err(self.row_effect_error()) }
    }

    /// [`Self::replace`] the members of `node`. An envelope keeps mapping from the box of the objects it holds,
    /// as their outlines and symbol art can have another one, and a Repeat keeps where its copies are.
    fn replace_children(&self, node: &mut Node, placed: &mut Document, depth: usize, around: Surroundings) -> Result<()> {
        let (source, repeated) = (live::envelope_source(node), repeat_source(node));
        let clip = node.clipping_path_index();
        let _shapes = effects::TypeOnOnePath::in_members_of(node);
        let (members, _left_out) = around.in_members_of(self.doc, node);
        for (_, child) in node.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| clip != Some(*i)) {
            self.replace(child, placed, depth, members)?;
        }
        live::keep_envelope_source(node, source);
        keep_repeat_source(node, &repeated);
        Ok(())
    }

    fn expand_character_blend(&self, node: &Node, depth: usize, inline_depth: u32) -> Result<Option<Node>> {
        let NodeKind::Blend { children, .. } = &node.kind else { return Ok(None) };
        // Steps whose flagged rows can never take paint draw no simulated ink.
        if !blend_may_ink(children, &self.white) || !self.reaches_characters(node, depth, inline_depth, CharacterScan::PossibleFlags)? {
            return Ok(None);
        }
        let steps = self.reserving(|reserve| live::expand_live_hooks(node, live::Hooks { reserve: Some(reserve), ..Default::default() }))?;
        // Match the live expansion, including its knockout rules for opaque steps and for the solids
        // of a 3D effect. The group keeps the Blend's object effects, as the flattener's own
        // expansion does.
        let mut group = live::expanded_group_with_children(node, steps);
        group.take_effects_as_group(node);
        if effects::draws_without_knockout(self.doc, node, &group) {
            group.knockout = Knockout::Off;
        }
        Ok(Some(group))
    }

    /// What `make` makes with a hook that charges the nodes it adds, or the error of a refused charge.
    fn reserving<T>(&self, make: impl FnOnce(&dyn Fn(usize) -> bool) -> T) -> Result<T> {
        let failure = Cell::new(None);
        let made = make(&|nodes| match self.charge(nodes) {
            Ok(()) => true,
            Err(error) => {
                failure.set(Some(error));
                false
            }
        });
        failure.into_inner().map_or(Ok(made), Err)
    }

    /// Give new ids to the pieces of `outlined`, the outlined copy of `source`, that have the id of another
    /// piece or one that `source` does not have, such as those of symbol art. Their Transform effects with
    /// Random on keep the values that they take by the ids they had. `clear` is that of the art around it.
    fn renew_ids(&self, placed: &mut Document, source: &Node, outlined: &mut Arc<Node>, clear: ClearArt) -> Result<()> {
        let (mut own, mut made) = (HashSet::new(), HashSet::from([NodeId(0)]));
        collect_ids(source, &mut own);
        collect_ids(outlined, &mut made);
        made.retain(|id| *id == NodeId(0) || !own.contains(id));
        let (mut seen, mut renewed) = (HashSet::new(), made.clone());
        outlined.walk(&mut |piece| {
            if !seen.insert(piece.id) {
                renewed.insert(piece.id);
            }
        });
        if let Some(settled) = self.settled(outlined, Some(&renewed), true, clear)? {
            *outlined = Arc::new(settled);
        }
        effects::keep_pieces_told(Arc::make_mut(outlined));
        effects::fresh_ids_with(placed, Arc::make_mut(outlined), &mut made.clone(), Some(&made), &mut |_, _| {});
        Ok(())
    }

    /// `node` with the values that the Transform effects with Random on in it take by the ids they have,
    /// for the objects that are `renewed`. `None` when nothing changes.
    ///
    /// The steps of a blend copy the effects of its keys and draw with id 0, so a blend with such an effect
    /// on a key becomes the group of its keys and steps. In other blends, the opacity masks alone are
    /// settled: the steps copy those with their ids, and `own_ids` is off for the keys. The objects in a
    /// repeat and the masks in it all draw with id 0. Hidden objects and disabled masks are left as they
    /// are, except a hidden part of a compound path or a hidden clipping path, which gives a shape, and the
    /// hidden objects in the keys of a blend, whose steps show them. Objects and masks at 0% opacity that
    /// print nothing are left as they are too ([`ClearArt::shows`]): the steps of such a blend would take
    /// room for objects that do not print. `clear` is that of the art around `node`.
    fn settled(&self, node: &Node, renewed: Renewed<'_>, own_ids: bool, clear: ClearArt) -> Result<Option<Node>> {
        let mut out = (own_ids && takes_other_shares(node, renewed)).then(|| {
            let mut own = node.clone();
            settle_own(&mut own);
            own
        });
        if let Some(mask) = node.extras().mask.as_ref().filter(|mask| !mask.disabled && mask.art.opacity > 0.0)
            && let Some(art) = self.settled(&mask.art, renewed, true, ClearArt::default())?
            && let Some(mask) = out.get_or_insert_with(|| node.clone()).extras_mut().mask.as_mut()
        {
            mask.art = Arc::new(art);
        }
        if matches!(node.kind, NodeKind::Repeat(_)) {
            return Ok(out);
        }
        let mut own_ids = own_ids;
        if let NodeKind::Blend { children, .. } = &node.kind {
            own_ids &= children.iter().any(|key| key_takes_other_shares(key, renewed));
            if own_ids && let Some(group) = self.blend_as_group(out.as_ref().unwrap_or(node))? {
                out = Some(group);
            }
        }
        let source = out.as_ref().unwrap_or(node);
        let shapes = matches!(source.kind, NodeKind::Compound { .. } | NodeKind::Blend { .. });
        let clip = source.clipping_path_index();
        let clear = clear.in_members_of(source);
        let mut members = vec![];
        for (i, child) in source.children().into_iter().flatten().enumerate() {
            let clear = ClearArt { shapes: clear.shapes || clip == Some(i), ..clear };
            if (shapes || !own_ids || clear.shows(child) || clip == Some(i))
                && let Some(child) = self.settled(child, renewed, own_ids, clear)?
            {
                members.push((i, child));
            }
        }
        if !members.is_empty()
            && let Some(children) = out.get_or_insert_with(|| node.clone()).children_mut()
        {
            for (i, member) in members {
                if let Some(child) = children.get_mut(i) {
                    *child = Arc::new(member);
                }
            }
        }
        Ok(out)
    }

    /// Blend `node` as the group of its keys and steps, `None` when it has no art.
    fn blend_as_group(&self, node: &Node) -> Result<Option<Node>> {
        let mut group = self.reserving(|reserve| live::blend_as_group(node, reserve))?;
        if let Some(group) = group.as_mut().filter(|_| effects::builds_solid(node)) {
            group.knockout = Knockout::Off;
        }
        Ok(group)
    }

    /// Reserve the nodes a placement will copy before transforming or painting the definition.
    fn charge_copy(&self, art: &Node) -> Result<()> {
        self.charge(1)?;
        if let Some(mask) = &art.extras().mask {
            self.charge_copy(&mask.art)?;
        }
        for child in art.children().into_iter().flatten() {
            self.charge_copy(child)?;
        }
        Ok(())
    }

    fn charge(&self, nodes: usize) -> Result<()> {
        cancel::check()?;
        let remaining = self.remaining.get().checked_sub(nodes).ok_or_else(|| self.artwork_limit())?;
        self.remaining.set(remaining);
        Ok(())
    }

    fn row_effect_error(&self) -> EngineError {
        if cancel::is_cancelled() { EngineError::Cancelled } else { self.artwork_limit() }
    }

    fn artwork_limit(&self) -> EngineError {
        bad(self.cmd, "Simulated character overprints exceed the print artwork limit")
    }

    fn check_outline_depth(&self, node: &Node, depth: OutlineDepth, inline_depth: u32) -> Result<()> {
        // Outside the drawing budget, only ink the added groups pushed past the boundary
        // can require simulation. Use the same visibility, layout and effective-ink checks.
        if self.reaches_characters(node, depth.slice_levels, inline_depth, CharacterScan::DrawnInk)? {
            return Err(self.artwork_limit());
        }
        Ok(())
    }

    fn outline(&self, node: &mut Arc<Node>, depth: OutlineDepth, inline_depth: u32, rows: &effects::InstanceRowEffects) -> Result<()> {
        cancel::check()?;
        let Some(remaining) = depth.remaining.checked_sub(1) else {
            return self.check_outline_depth(node, depth, inline_depth);
        };
        let mut depth = OutlineDepth { remaining, ..depth };
        if depth.clip_groups.is_some_and(|groups| groups.contains(&Arc::as_ptr(node))) {
            // The enclosing group and the cell group each take one of the source object's levels.
            depth.slice_levels += 2;
        }
        depth.painted_in_envelope = painted_in_envelope(node, depth.in_envelope, depth.painted_in_envelope);
        depth.in_envelope |= matches!(node.kind, NodeKind::Envelope { .. });
        let flat = depth.leaves_flat();
        // Live objects are made from art that is on its plane.
        depth.in_live |= live::is_live(node);
        depth.type_use = depth.type_use.in_members_of(self.doc, node, depth.in_envelope);
        if self.stays_type(node, depth) {
            return Ok(());
        }
        if self.outline_framed_type(node, depth, inline_depth, rows)? {
            return Ok(());
        }
        let projection = drawn_projection(node);
        depth.on_plane |= projection.is_some() && !flat;
        let art = match &node.kind {
            NodeKind::Text(_) => effects::outline_text_with_inlines(
                self.symbols,
                self.inline_bounds,
                node,
                rows,
                |nodes| self.charge(nodes),
                |art, placement| {
                    let mut placed = self.place_inline(art, placement, depth, inline_depth, rows)?;
                    if let Some(graphic) = placed.as_mut().filter(|_| depth.on_plane && !flat) {
                        // The effects of the type measure its letters without this graphic.
                        Arc::make_mut(graphic).extras_mut().inline_art = true;
                    }
                    Ok(placed)
                },
            )?,
            NodeKind::SymbolInstance { symbol, xf } => self.place_instance(node, symbol, *xf, depth, inline_depth)?,
            NodeKind::Blend { .. } => {
                if let Some(art) = self.expand_character_blend(node, remaining + 1, inline_depth)? {
                    *node = Arc::new(art);
                    self.outline_children(node, depth, inline_depth, rows)?;
                    // The art of a live object with a 3D effect keeps all of its effects.
                    if depth.on_plane && !flat && !(effects::has_solid(node) || effects::has_revolve(node)) {
                        let mut art = Node::clone(node);
                        art.appearance.effects = self.run_effects_on_flat_art(node, &mut art, depth)?;
                        *node = Arc::new(art);
                    }
                }
                return Ok(());
            }
            _ => return self.outline_children(node, depth, inline_depth, rows),
        };
        if let Some(mut art) = art {
            // On a plane, the object's own geometry effects run first, as on the canvas.
            let mut source = Cow::Borrowed(node.as_ref());
            if depth.on_plane && !flat {
                source.to_mut().appearance.effects = self.run_effects_on_flat_art(node, &mut art, depth)?;
                effects::unmark_inlines(&mut art);
            }
            if let Some(projection) = projection.filter(|_| !flat) {
                let _fitted = effects::FittedGradients::enter(depth.in_envelope);
                // The live objects in the art and in linked masks are evaluated for projection, so
                // charge what they make too.
                if !self.reserving(|reserve| effects::project_leaves_reserving(&mut art, &projection, Some(self.doc), reserve))? {
                    return Err(self.row_effect_error());
                }
            }
            let mut art = super::flatten::carry(self.doc, &source, art, false);
            art.knockout = Knockout::Off;
            art.visible = node.visible;
            if let Some(projection) = projection.filter(|_| flat) {
                art.extras_mut().flat_of = Some(Box::new(projection));
            }
            *node = Arc::new(art);
        }
        Ok(())
    }

    /// Does `node` print as it is: type with a 3D effect on a fill or stroke of its own, which does not paint
    /// its characters ([`effects::draws_item_solids`]), or type in a group or layer that draws the solids of its
    /// members ([`TypeUse::Solids`]) and paints them itself ([`paints_solids_itself`])? Type that something takes
    /// as outlines does not, nor does type that the plane of an instance around it takes, as the canvas outlines
    /// it for that plane.
    fn stays_type(&self, node: &Node, depth: OutlineDepth) -> bool {
        if depth.on_plane {
            return false;
        }
        match depth.type_use {
            TypeUse::Page | TypeUse::Painted | TypeUse::Faces => {
                // Outside an envelope, a Vector Bevel of the type draws in place of the solids.
                (depth.in_envelope || !effects::has_vector_bevel(node)) && effects::draws_item_solids(Some(self.doc), node)
            }
            TypeUse::Solids => paints_solids_itself(node),
            TypeUse::Outlines | TypeUse::Shapes => false,
        }
    }

    /// Outline type whose frame only Crop Marks draw, and give the art that frame as
    /// [`OutlineDepth::frames`] says. `depth` is that of the type's own art. Returns `false`, changing
    /// nothing, for anything else and where the frame is left out.
    fn outline_framed_type(&self, node: &mut Arc<Node>, depth: OutlineDepth, inline_depth: u32, rows: &effects::InstanceRowEffects) -> Result<bool> {
        let frames = depth.frames;
        let Some(mut group) = effects::framed_type_group(Some(self.doc), node, frames) else { return Ok(false) };
        // The group and the frame. The characters take the place of the type.
        self.charge(2)?;
        if let Some(pieces) = group.children_mut()
            && let [frame, text] = pieces.as_mut_slice()
        {
            rows.apply_to_art(Some(self.doc), Arc::make_mut(frame));
            // The characters are at the drawing level of the type.
            self.outline(text, OutlineDepth { remaining: depth.remaining + 1, clip_groups: None, ..depth }, inline_depth, rows)?;
        }
        // Copies without room are refused before they are made. The charge below counts those made.
        if effects::framed_group_copies(&group, frames) > self.remaining.get() {
            return Err(self.artwork_limit());
        }
        let nodes = group.count_with_masks();
        let made = effects::framed_group_art_within(Some(self.doc), group, frames, self.remaining.get());
        let art = made.ok_or_else(|| self.row_effect_error())?;
        self.charge(art.count_with_masks().saturating_sub(nodes))?;
        *node = Arc::new(art);
        Ok(true)
    }

    /// Run the geometry effects of `node` on `art`, the group of its art, before a plane takes the art,
    /// and return the effects that are left for the group. In an instance that passes effects on, strokes that
    /// become filled paths are marked for those, as [`Self::draw_members`] marks them.
    fn run_effects_on_flat_art(&self, node: &Node, art: &mut Node, depth: OutlineDepth) -> Result<Vec<vectorcraft_doc::Effect>> {
        let _fitted = effects::FittedGradients::enter(depth.in_envelope);
        let marked = self.passes_on.get();
        let left = self.reserving(|reserve| effects::run_effects_on_flat_art(self.doc, node, art, reserve, marked))?;
        left.ok_or_else(|| self.row_effect_error())
    }

    fn place_inline(
        &self,
        art: &Node,
        placement: InlinePlacement,
        depth: OutlineDepth,
        inline_depth: u32,
        rows: &effects::InstanceRowEffects,
    ) -> Result<Option<Arc<Node>>> {
        cancel::check()?;
        if inline_depth >= MAX_INLINE_DEPTH {
            return Ok(None);
        }
        if depth.remaining == 0 {
            // Ink the slice groups pushed past the boundary still needs the explicit limit error.
            self.check_outline_depth(art, depth, inline_depth + 1)?;
            if depth.slice_levels == 0 {
                // The source drawing depth already omits this inline, so it needs no copy.
                return Ok(None);
            }
        }
        self.charge_copy(art)?;
        let depth = OutlineDepth { clip_groups: None, type_use: depth.type_use.in_inline_graphics(), ..depth };
        let mut placed = art.clone();
        placed.visible = true;
        placement.place(&mut placed);
        self.with_row_transfer(depth, inline_depth + 1, |reserve, outline| {
            self.row_effects.transfer_inline(rows, &mut placed, reserve, outline).then_some(())
        })?;
        let mut placed = Arc::new(placed);
        self.outline(&mut placed, depth, inline_depth + 1, rows)?;
        Ok(Some(placed))
    }

    /// Envelope evaluation needs the placement callback before it maps the text and inline art.
    /// The outliner returns an optional node, so keep a failure until the transfer unwinds.
    fn with_row_transfer<T>(
        &self,
        depth: OutlineDepth,
        inline_depth: u32,
        transfer: impl FnOnce(&dyn Fn(usize) -> bool, RowOutliner<'_>) -> Option<T>,
    ) -> Result<T> {
        let failure = RefCell::new(None);
        let _frames = depth.frames.enter();
        let reserve = |nodes| failure.borrow().is_none() && self.charge(nodes).is_ok();
        let held = effects::inline_graphics_held();
        let outline = |node: &Node, levels, slice_levels, clipping| {
            // Symbol instances are placed before the warp, as ordinary evaluation places them.
            let instance = matches!(node.kind, NodeKind::SymbolInstance { .. });
            if !(instance || matches!(node.kind, NodeKind::Text(_))) || (instance && clipping) || failure.borrow().is_some() {
                return None;
            }
            // Count inline graphics entered since this outliner was created.
            let inline_depth = inline_depth.saturating_add(effects::inline_graphics_held().saturating_sub(held));
            let frames = MarkedFrames::here();
            // The caller makes the art of type from its outlines. It bends the type in an instance as other type.
            let type_use = depth.type_use.in_inline_graphics().or_shapes(!instance);
            // The groups between the envelope and `node` are not known here, so they count as painting it.
            let depth = OutlineDepth {
                in_envelope: true,
                in_live: false,
                painted_in_envelope: true,
                frames,
                type_use,
                ..depth.descend(levels, slice_levels)
            };
            // An envelope or a geometry effect reshapes the outlines as the canvas does, with a fill and
            // stroke on one path.
            let _shapes = effects::TypeOnOnePath::enter();
            // Transfer the enclosing effects after warping. Outlining records which filled
            // pieces came from character strokes so they still take the instance's stroke effects.
            let result = if clipping {
                // Clip geometry is independent of the text artwork's drawing limit.
                effects::clipping_type_art(node, self.inline_bounds, |nodes| self.charge(nodes))
            } else if depth.remaining == 0 {
                self.check_outline_depth(node, depth, inline_depth).map(|()| None)
            } else {
                // The transfer draws the frame of `node` itself. Its inline graphics are drawn here.
                let mut characters = node.clone();
                effects::remove_marked_type_frame(&mut characters);
                let mut art = Arc::new(characters);
                self.outline(&mut art, depth, inline_depth, &effects::InstanceRowEffects::default()).map(|()| Some(Arc::unwrap_or_clone(art)))
            };
            match result {
                Ok(art) => art,
                Err(error) => {
                    failure.replace(Some(error));
                    None
                }
            }
        };
        let result = transfer(&reserve, &outline);
        match failure.into_inner() {
            Some(error) => Err(error),
            None => result.ok_or_else(|| self.row_effect_error()),
        }
    }

    /// [`Self::outline`] the members of `node`. An envelope keeps its source box and a Repeat its layout, as
    /// in [`Self::replace_children`].
    fn outline_children(&self, node: &mut Arc<Node>, depth: OutlineDepth, inline_depth: u32, rows: &effects::InstanceRowEffects) -> Result<()> {
        let (source, repeated) = (live::envelope_source(node), repeat_source(node));
        effects::unmark_empty_type_clip(node, depth.frames);
        let (frames, _left_out) = depth.frames.in_members_of(node, false);
        let depth = OutlineDepth { frames, ..depth };
        let clip = clipping_text(node);
        if let Some(clip) = clip.filter(|_| depth.remaining == 0) {
            self.check_outline_depth(clip, depth, inline_depth)?;
        }
        let _shapes = effects::TypeOnOnePath::in_members_of(node);
        let outline = |child: &mut Arc<Node>, depth: OutlineDepth| {
            if paints(child) { self.outline(child, depth, inline_depth, rows) } else { Ok(()) }
        };
        // What the clipping type paints takes no effects of an instance around it, also as separate art, and
        // is drawn as outlines. The other parts are the members of the group.
        let members = member_pointers(node);
        let outline_part = |part: &mut Arc<Node>| -> Result<()> {
            let member = members.contains(&Arc::as_ptr(part));
            outline(part, OutlineDepth { type_use: depth.type_use.or_shapes(!member), ..depth })?;
            if !member {
                effects::mark_clip_paint(Arc::make_mut(part));
            }
            Ok(())
        };
        if clip.is_some()
            && depth.remaining > 0
            && let Some(mut separated) = effects::try_separate_type_clip_reserving(node, |nodes| self.charge(nodes), outline_part)?
        {
            self.charge(effects::carry_marks_without_region(node, &mut separated, frames))?;
            *node = Arc::new(separated);
            return Ok(());
        }
        let clip = node.clipping_path_index();
        if node.children().is_some()
            && let Some(children) = Arc::make_mut(node).children_mut()
        {
            for (_, child) in children.iter_mut().enumerate().filter(|(i, _)| clip != Some(*i)) {
                outline(child, depth)?;
            }
        }
        if source.is_some() {
            live::keep_envelope_source(Arc::make_mut(node), source);
        }
        if !repeated.is_empty() {
            keep_repeat_source(Arc::make_mut(node), &repeated);
        }
        Ok(())
    }

    fn place_instance(&self, node: &Node, name: &str, xf: Affine, depth: OutlineDepth, inline_depth: u32) -> Result<Option<Node>> {
        let Some(symbol) = self.symbols.symbol(name) else { return Ok(None) };
        self.charge_copy(&symbol.art)?;
        let mut painted = vectorcraft_render::instance_art(&symbol.art, node);
        painted.visible = true;
        cancel::check()?;
        let sheared = vectorcraft_doc::orient::has_shear(xf);
        let (mut placed, paths) = if let Some(slice) = self.symbols.slice_map(name, xf) {
            let estimate = slice.most_placed_with(&painted, self.symbols);
            if estimate > MAX_SYMBOL_NODES {
                return Err(self.artwork_limit());
            }
            self.charge(usize::try_from(estimate).unwrap_or(usize::MAX))?;
            slice.keeping_box_angle(sheared).place_with_clip_groups(&painted, self.symbols)
        } else {
            let sc = vectorcraft_doc::Scaling { keep_box_angle: sheared, ..Default::default() };
            painted.transform(xf, sc);
            (painted, Vec::new())
        };
        placed.visible = true;
        let turn = if sheared { node.bbox_angle } else { vectorcraft_doc::orient::placed_turn(node.bbox_angle, xf) };
        if turn != 0.0 {
            placed.turn_boxes(turn);
        }
        // Outlining and the members' effects can move these groups to another place in the art.
        let sliced: HashSet<NodeId> = paths
            .iter()
            .filter_map(|path| path.iter().try_fold(&placed, |node, &i| Some(node.children()?.get(i)?.as_ref())))
            .map(|group| group.id)
            .collect();
        let clip_groups = |root: &Node| slice_groups(root, &sliced);
        let mut placed = Arc::new(placed);
        let on_plane = drawn_projection(node).is_some() && !depth.leaves_flat();
        // Before a plane takes the art, the effects of its members run on it without the effects that the
        // instance's fill and stroke pass on, as on the canvas. With a symbol that shows itself, those are
        // passed on first, as they leave out the instances of a symbol inside itself while these are instances.
        let passes_on = effects::has_item_geometry(node) || effects::has_instance_row_raster(node);
        let members_first = on_plane && !(passes_on && self.shows_a_symbol_in_itself(name)?);
        if members_first {
            let marked = passes_on || self.passes_on.get();
            let around = self.passes_on.replace(marked);
            let drawn = self.draw_members_first(node, &mut placed, &clip_groups, depth, inline_depth, marked);
            self.passes_on.set(around);
            drawn?;
        }
        let groups = clip_groups(&placed);
        let rows = self.with_row_transfer(depth, inline_depth, |reserve, outline| {
            self.row_effects.transfer_instance(node, Arc::make_mut(&mut placed), reserve, outline, &groups)
        })?;
        // The transfer can leave type in the live art that it evaluates, and it can copy these groups.
        let groups = clip_groups(&placed);
        self.outline_placed(node, &mut placed, &groups, depth, inline_depth, &rows)?;
        if on_plane && !members_first {
            self.draw_members(node, &mut placed, depth, false)?;
        }
        let mut group = Node::group(node.id, vec![placed]);
        group.bbox_angle = node.bbox_angle;
        if !depth.painted_in_envelope {
            // The fills and strokes of the groups around the instance do not paint its art. Those of a group
            // in an envelope do, as the envelope bends the instance as plain art. The mark cannot tell that
            // group from one around the envelope, which then paints the art too.
            group.extras_mut().symbol_art = true;
        }
        Ok(Some(group))
    }

    /// Does the symbol named `name`, or one that its art shows, show itself again?
    fn shows_a_symbol_in_itself(&self, name: &str) -> Result<bool> {
        let reserve = |nodes| self.charge(nodes).is_ok();
        self.row_effects.shows_a_symbol_in_itself(name, &reserve).ok_or_else(|| self.row_effect_error())
    }

    /// Outline `placed`, the art of symbol instance `node`, and run the effects of its members, without the
    /// effects that the instance passes on. `groups` finds the groups made for its 9-slice guides. With
    /// `marked`, for effects that are added later, the live objects are evaluated first and what becomes of
    /// their strokes and clipping paths is marked.
    fn draw_members_first(
        &self,
        node: &Node,
        placed: &mut Arc<Node>,
        groups: &dyn Fn(&Node) -> HashSet<*const Node>,
        depth: OutlineDepth,
        inline_depth: u32,
        marked: bool,
    ) -> Result<()> {
        let _pending = effects::PendingRowEffects::enter(node);
        let rows = effects::InstanceRowEffects::default();
        let found = groups(placed);
        self.outline_placed(node, placed, &found, depth, inline_depth, &rows)?;
        if marked {
            let found = groups(placed);
            let marks = self.with_row_transfer(depth, inline_depth, |reserve, outline| {
                self.row_effects.evaluate_live_art(node, Arc::make_mut(placed), reserve, outline, &found)
            })?;
            // That art can hold type.
            let found = groups(placed);
            self.outline_placed(node, placed, &found, depth, inline_depth, &marks)?;
        }
        self.draw_members(node, placed, depth, marked)
    }

    /// Outline `placed`, the art of symbol instance `node`, whose `groups` were made for its 9-slice guides.
    fn outline_placed(
        &self,
        node: &Node,
        placed: &mut Arc<Node>,
        groups: &HashSet<*const Node>,
        depth: OutlineDepth,
        inline_depth: u32,
        rows: &effects::InstanceRowEffects,
    ) -> Result<()> {
        let depth = OutlineDepth { clip_groups: (!groups.is_empty()).then_some(groups), ..depth };
        // The instance's effects go on the group around its art.
        let _shapes = effects::TypeOnOnePath::in_members_of(node);
        self.outline(placed, depth, inline_depth, rows)
    }

    /// Run the effects of the members of `placed`, the flat outlined art of symbol instance `node`, for a
    /// plane that takes it next. What they make comes out of the artwork limit. With `marked`, strokes that
    /// become filled paths are marked for the effects that are added later.
    fn draw_members(&self, node: &Node, placed: &mut Arc<Node>, depth: OutlineDepth, marked: bool) -> Result<()> {
        let _fitted = effects::FittedGradients::enter(depth.in_envelope);
        let art = std::mem::replace(placed, Arc::new(Node::group(node.id, vec![])));
        let mut group = Node::group(node.id, vec![art]);
        let mut left = self.remaining.get();
        let drawn = effects::draw_print_members(&mut group, node, Some(self.doc), &mut left, marked);
        self.remaining.set(left);
        let art = group.children_mut().and_then(Vec::pop).filter(|_| drawn);
        *placed = art.ok_or_else(|| self.row_effect_error())?;
        Ok(())
    }
}

/// The objects that `node` copies, for [`keep_repeat_source`] once print has replaced the type and the symbol
/// instances in them. Empty when `node` is not a Repeat.
fn repeat_source(node: &Node) -> Vec<Arc<Node>> {
    let NodeKind::Repeat(repeat) = &node.kind else { return Vec::new() };
    repeat.repeated().to_vec()
}

/// Lay out the copies of `node`, a Repeat, by `source`, the objects that it copied before print replaced type
/// and symbol instances in them: their boxes, also along turned axes, and their names differ from those of the
/// art they draw.
fn keep_repeat_source(node: &mut Node, source: &[Arc<Node>]) {
    for (before, drawn) in source.iter().zip(node.children_mut().into_iter().flatten()) {
        if Arc::ptr_eq(before, drawn) || before == drawn {
            continue;
        }
        let original = before.extras().laid_out_as.as_ref().unwrap_or(before);
        Arc::make_mut(drawn).extras_mut().laid_out_as = Some(original.clone());
    }
}

/// The groups in `root` that enclose the 9-slice cells of the objects with the ids `sliced`: every member of
/// one is a clip group, and the clip group has no id of its own.
fn slice_groups(root: &Node, sliced: &HashSet<NodeId>) -> HashSet<*const Node> {
    let mut found = HashSet::new();
    let mut pending = if sliced.is_empty() { vec![] } else { vec![root] };
    while let Some(node) = pending.pop() {
        let Some(children) = node.children() else { continue };
        let encloses_cells = sliced.contains(&node.id) && !children.is_empty() && children.iter().all(|c| c.clips() && c.id == NodeId(0));
        if encloses_cells {
            // The copies in the cells have the id of the object too.
            found.insert(std::ptr::from_ref(node));
        } else {
            pending.extend(children.iter().map(Arc::as_ref));
        }
    }
    found
}

/// The projection that the art of `node` is drawn through. `None` for an object with a 3D effect, which draws
/// the solid of its flat art.
fn drawn_projection(node: &Node) -> Option<craft_geom::Homography> {
    node.projection().filter(|_| !(effects::has_solid(node) || effects::has_revolve(node)))
}

/// The members of `node` when it is a clip group whose clipping path is type ([`clipping_text`]), by which
/// they are told from what that type paints. Empty for other objects.
fn member_pointers(node: &Node) -> HashSet<*const Node> {
    clipping_text(node).and_then(|_| node.children()).into_iter().flatten().map(Arc::as_ptr).collect()
}

/// A clipping text's glyph region and painted artwork must be processed separately.
fn clipping_text(node: &Node) -> Option<&Node> {
    let clip = node.clipping_path()?;
    (clip.visible && clip.clips_as_type()).then_some(clip)
}

/// Leave guides out of `nodes`: guide paths (the renderer draws them; they never print) and ruler
/// guides.
fn drop_guides(nodes: &mut Vec<Arc<Node>>) {
    fn has_guides(n: &Node) -> bool {
        n.is_guide() || n.children().is_some_and(|c| c.iter().any(|c| has_guides(c)))
    }
    nodes.retain(|n| !n.is_guide());
    for n in nodes.iter_mut().filter(|n| has_guides(n)) {
        if let Some(children) = Arc::make_mut(n).children_mut() {
            drop_guides(children);
        }
    }
}

/// The resolution Print as Bitmap renders `doc` at with `set` (ppi): `advanced.bitmapResolution`,
/// or the document's raster effects resolution when that is 0 (72 ppi when the stored value isn't a
/// number).
fn bitmap_ppi(doc: &Document, set: &PrintSettings) -> f64 {
    let asked = set.advanced.bitmap_resolution;
    if asked > 0.0 { asked } else { doc.raster_ppi() }
}

/// The pixels per document point Print as Bitmap renders `area` at so that it prints at `ppi` on
/// paper when the page scales it by `placed` on each axis (1 = 100%): at most MAX_PIXELS, and
/// no side longer than the renderer draws (rounded up to whole pixels when it renders).
fn bitmap_scale(area: Rect, ppi: f64, placed: (f64, f64)) -> (f64, f64) {
    let (w, h) = (area.width() * ppi / 72.0 * placed.0, area.height() * ppi / 72.0 * placed.1);
    let longest = f64::from(vectorcraft_render::MAX_RASTER_SIDE) - 2.0;
    let limit = 1.0_f64.min((MAX_PIXELS / (w * h).max(1.0)).sqrt()).min(longest / w.max(1.0)).min(longest / h.max(1.0));
    let (w, h) = (w * limit, h * limit);
    let rounding = if whole_pixels(w) * whole_pixels(h) > MAX_PIXELS { ((MAX_PIXELS - w - h - 1.0) / (w * h)).sqrt() } else { 1.0 };
    (w * rounding / area.width(), h * rounding / area.height())
}

/// The whole pixels Print as Bitmap renders `len` pixels of art as: rounded up, at least 1, with
/// the rounding error of `len` scaled down and up again left out.
fn whole_pixels(len: f64) -> f64 {
    (len - 1e-6).ceil().max(1.0)
}

/// The horizontal and vertical scales (1 = 100%) the page prints the region `r` of `printed`
/// at with `set`, both 1 when it prints on no page.
fn placed_scale(printed: &Document, set: &PrintSettings, r: Rect) -> (f64, f64) {
    vectorcraft_pdf::print_region_scale(printed, set, r).filter(|(x, y)| x.is_finite() && *x > 0.0 && y.is_finite() && *y > 0.0).unwrap_or((1.0, 1.0))
}

/// The note on Print as Bitmap printing below the `advanced.bitmapResolution` of `set`, when the
/// `lowest` resolution (ppi) an image prints at is lower. None when the job leaves the resolution
/// to the document.
fn capped_note(set: &PrintSettings, lowest: Option<f64>) -> Option<String> {
    let asked = set.advanced.bitmap_resolution;
    let lowest = lowest.filter(|l| asked > 0.0 && l.is_finite() && *l < asked - 1e-6)?;
    Some(format!(
        "Print as Bitmap prints at {} ppi, not the {asked} ppi bitmapResolution asks for: a page prints as at most 64 million pixels and 32,768 pixels a side",
        lowest.floor()
    ))
}

/// What [`prepare`] notes on Print as Bitmap for `doc` printed with `set`, without rendering it,
/// for the preview: a page with art that prints whose image the pixel limits keep below
/// `advanced.bitmapResolution`. The art is judged by its bounds, so a page holding only art that
/// draws nothing (fully transparent) is counted, while the print itself leaves its image out.
pub(crate) fn bitmap_notes(cmd: &str, doc: &Document, set: &PrintSettings) -> Result<Vec<String>> {
    let asked = set.advanced.bitmap_resolution;
    if !(set.advanced.print_as_bitmap && set.output.mode == OutputMode::Composite && asked > 0.0) {
        return Ok(vec![]);
    }
    let printed = vectorcraft_pdf::printed_document(doc, set);
    let regions = vectorcraft_pdf::print_regions(&printed, set).map_err(|e| pdf_error(cmd, e))?;
    let bleed = vectorcraft_pdf::page_bleed(&set.bleed, &printed);
    let resolutions = regions
        .iter()
        .map(|(_, r)| (outset(*r, bleed), placed_scale(&printed, set, *r)))
        .filter(|(area, _)| vectorcraft_pdf::prints_art_in(&printed, *area))
        .map(|(area, placed)| {
            let (x, y) = bitmap_scale(area, asked, placed);
            (area, (x / placed.0).min(y / placed.1) * 72.0)
        });
    let lowest = lowest_printed_resolution(&printed, &printed, set, resolutions);
    Ok(capped_note(set, lowest).into_iter().collect())
}

/// The lowest capped resolution among regions with artwork on a selected sheet.
fn lowest_printed_resolution(
    source: &Document,
    laid_out: &Document,
    set: &PrintSettings,
    resolutions: impl IntoIterator<Item = (Rect, f64)>,
) -> Option<f64> {
    let asked = set.advanced.bitmap_resolution;
    let mut capped = resolutions.into_iter().filter(|(_, ppi)| asked > 0.0 && ppi.is_finite() && *ppi < asked - 1e-6).peekable();
    capped.peek()?;
    let pages = vectorcraft_pdf::preview(laid_out, set).ok().map(|pv| super::print::areas(&pv));
    capped
        .filter(|(area, _)| {
            pages.as_ref().is_none_or(|pages| {
                pages.iter().any(|page| {
                    let intersection = area.intersect(*page);
                    intersection.area() > 0.0 && vectorcraft_pdf::prints_art_in(source, intersection)
                })
            })
        })
        .map(|(_, ppi)| ppi)
        .reduce(f64::min)
}

/// The options Print as Bitmap draws `doc` with.
fn bitmap_options(doc: &Document, set: &PrintSettings, rich_black: bool) -> RenderOptions {
    let anti_alias = if doc.raster_effects.anti_alias { AntiAlias::Art } else { AntiAlias::None };
    RenderOptions {
        skip_templates: true,
        anti_alias,
        rich_black,
        overprint_preview: set.advanced.overprints == PrintOverprints::Simulate,
        rasterize_bands: true,
        ..Default::default()
    }
}

/// Whether a printed part of a region could lose masked art or counts an image decode failure
/// when drawn at the region's horizontal and vertical bitmap scales.
fn bitmap_draws_undecoded(cmd: &str, doc: &Document, set: &PrintSettings, rich_black: bool, pages: &[Rect]) -> Result<bool> {
    let regions = vectorcraft_pdf::print_regions(doc, set).map_err(|e| pdf_error(cmd, e))?;
    let bleed = vectorcraft_pdf::page_bleed(&set.bleed, doc);
    let mut art = doc.clone();
    drop_guides(&mut art.layers);
    let opts = bitmap_options(doc, set, rich_black);
    let ppi = bitmap_ppi(doc, set);
    let mut renderer = vectorcraft_render::Renderer::new();
    for (_, r) in regions {
        cancel::check()?;
        let area = outset(r, bleed);
        let placed = placed_scale(doc, set, r);
        let scale = bitmap_scale(area, ppi, placed);
        if !(scale.0.is_finite() && scale.0 > 0.0 && scale.1.is_finite() && scale.1 > 0.0) {
            continue;
        }
        for &page in pages {
            cancel::check()?;
            let intersection = area.intersect(page);
            if intersection.area() <= 0.0 {
                continue;
            }
            let width = whole_pixels(intersection.width() * scale.0) as u32;
            let height = whole_pixels(intersection.height() * scale.1) as u32;
            let view = Affine::scale_non_uniform(scale.0, scale.1) * Affine::translate((-intersection.x0, -intersection.y0));
            let failed = vectorcraft_render::decode_failures();
            renderer.render(&art, width, height, view, &opts);
            cancel::check()?;
            if vectorcraft_render::decode_failures() > failed {
                return Ok(true);
            }
            // Check the mask within the raster if the sheet draw does not detect a decode failure.
            if mask_drops_on(doc, art.layers.iter().map(Arc::as_ref), intersection, area, scale, &opts)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// `doc` (as it prints) with its art replaced by one image of each printed region (an artboard
/// with its bleed, or all the art), at [`bitmap_ppi`] within [`bitmap_scale`]'s limits; regions
/// where nothing is drawn get none. Also the region and resolution of each image (ppi).
fn bitmap_document(cmd: &str, doc: &Document, set: &PrintSettings, rich_black: bool) -> Result<(Document, Vec<(Rect, f64)>)> {
    let regions = vectorcraft_pdf::print_regions(doc, set).map_err(|e| pdf_error(cmd, e))?;
    let bleed = vectorcraft_pdf::page_bleed(&set.bleed, doc);
    let ppi = bitmap_ppi(doc, set);
    let mut art = doc.clone();
    drop_guides(&mut art.layers);
    let opts = bitmap_options(doc, set, rich_black);
    let mut out = doc.clone();
    let mut renderer = vectorcraft_render::Renderer::new();
    let mut images = vec![];
    let mut resolutions = vec![];
    for (_, r) in regions {
        let area = outset(r, bleed);
        let placed = placed_scale(doc, set, r);
        let scale = bitmap_scale(area, ppi, placed);
        if !(scale.0.is_finite() && scale.0 > 0.0 && scale.1.is_finite() && scale.1 > 0.0) {
            continue;
        }
        // Whole pixels.
        let width = whole_pixels(area.width() * scale.0) as u32;
        let height = whole_pixels(area.height() * scale.1) as u32;
        let view = Affine::scale_non_uniform(scale.0, scale.1) * Affine::translate((-area.x0, -area.y0));
        let img = renderer.render(&art, width, height, view, &opts);
        if img.pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 0) {
            continue;
        }
        let key = unique_key(&out, "print-bitmap");
        out.images.insert(key.clone(), ImageBlob::new("image/png", img.to_png().map_err(EngineError::Other)?));
        let xf = Affine::translate(area.origin().to_vec2()) * Affine::scale_non_uniform(1.0 / scale.0, 1.0 / scale.1);
        let image = ImageObject { key, width: img.width, height: img.height, xf, link: None, placement: Default::default(), pixels: None };
        images.push(Arc::new(Node::new(out.alloc_id(), NodeKind::Image(Box::new(image)))));
        let printed_ppi = (scale.0 / placed.0).min(scale.1 / placed.1) * 72.0;
        resolutions.push((area, printed_ppi));
    }
    let mut layer = Node::layer(out.alloc_id(), "Bitmap", LayerColor::Preset(0));
    if let Some(children) = layer.children_mut() {
        *children = images;
    }
    out.layers = vec![Arc::new(layer)];
    Ok((out, resolutions))
}

#[cfg(test)]
#[test]
fn a_process_page_is_made_when_plates_show_transparency() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, ColorMode};
    use vectorcraft_pdf::{PrintOptions, plan};

    let mut set = PrintSettings::default();
    set.output.mode = OutputMode::Separations;
    let opts = PrintOptions { settings: set, postscript: true, ..Default::default() };
    let preset = FlattenOptions::default();
    for (opacity, needs_page) in [(1.0, false), (0.5, true)] {
        let mut doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0));
        let mut node = Node::path(doc.alloc_id(), square, Appearance::basic(black, Paint::None, 0.0));
        node.opacity = opacity;
        doc.insert(doc.default_layer(), 0, node).unwrap();
        let job = plan(&doc, &opts).unwrap();
        let cyan = job.sheets.iter().position(|sheet| sheet.ink.as_ref().is_some_and(|ink| ink.name == "Cyan")).unwrap();
        let mut plates = FlatPlates::new(&job, &opts.settings, &preset, Level::Three);
        let mut notes = PreparedNotes::default();
        let _ = plates.of_sheet(cyan, &mut notes).unwrap();
        assert_eq!(matches!(plates.process, ProcessPlates::Page(_)), needs_page, "opacity {opacity}");
        assert!(!notes.process_plates_apart);
    }
}

#[cfg(test)]
#[test]
fn process_plates_flatten_apart_when_only_a_later_plate_shows_transparency() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, ColorMode};
    use vectorcraft_pdf::{PrintOptions, plan};

    let mut set = PrintSettings::default();
    set.output.mode = OutputMode::Separations;
    let opts = PrintOptions { settings: set, postscript: true, ..Default::default() };
    let preset = FlattenOptions::default();
    let mut doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0));
    let mut appearance = Appearance::basic(black, Paint::None, 0.0);
    let fill = appearance.fill_mut().unwrap();
    fill.overprint = true;
    fill.opacity = 0.5;
    let node = Node::path(doc.alloc_id(), square, appearance);
    doc.insert(doc.default_layer(), 0, node).unwrap();

    let job = plan(&doc, &opts).unwrap();
    for (sheet, name, transparent) in [(job.order[0], "Cyan", false), (job.order[3], "Black", true)] {
        let sheet = &job.sheets[sheet];
        assert_eq!(sheet.ink.as_ref().unwrap().name, name);
        let plate = &job.plates[sheet.plate.unwrap()];
        let options = plate_options(plate, &preset, Level::Three).unwrap();
        let pages = super::print::sheet_areas(job.sheets.iter().filter(|other| other.plate == sheet.plate));
        assert_eq!(document_shows_transparency(plate, &options, &pages), transparent, "{name}");
    }
    let mut plates = FlatPlates::new(&job, &opts.settings, &preset, Level::Three);
    let mut notes = PreparedNotes::default();
    let _ = plates.of_sheet(job.order[0], &mut notes).unwrap();
    assert!(notes.process_plates_apart);
}

#[cfg(test)]
#[test]
fn a_process_plate_reuses_the_image_checks_from_the_transparency_scan() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::decode::decodes;
    use vectorcraft_doc::{Appearance, ColorMode};
    use vectorcraft_pdf::{PrintOptions, plan};

    let mut set = PrintSettings::default();
    set.output.mode = OutputMode::Separations;
    let opts = PrintOptions { settings: set, postscript: true, ..Default::default() };
    let preset = FlattenOptions::default();
    let mut doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0));
    let node = Node::path(doc.alloc_id(), square, Appearance::basic(cyan, Paint::None, 0.0));
    doc.insert(doc.default_layer(), 0, node).unwrap();
    let mut job = plan(&doc, &opts).unwrap();
    let sheet = job.order[0];
    let plate = &mut job.plates[job.sheets[sheet].plate.unwrap()];

    // Two different stored images make each scan miss the cache, and neither is drawn.
    for shade in [80_u8, 180] {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([shade, 0, 0, 255]));
        let mut png = Vec::new();
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        plate.images.insert(shade.to_string(), ImageBlob::png(png));
    }
    let before = decodes();
    let _ = plate_options(plate, &preset, Level::Three).unwrap();
    let one_scan = decodes() - before;
    assert!(one_scan > 0);

    let mut plates = FlatPlates::new(&job, &opts.settings, &preset, Level::Three);
    let before = decodes();
    let _ = plates.of_sheet(sheet, &mut PreparedNotes::default()).unwrap();
    assert_eq!(decodes() - before, one_scan);
}

#[cfg(test)]
#[test]
fn bitmap_resolution_note_only_counts_art_on_selected_tiles() {
    use serde_json::json;

    let mut session = crate::Session::new();
    session.execute("file.new", &json!({"width": 9000, "height": 2})).unwrap();
    session.execute("shape.rectangle", &json!({"x": 8990, "y": 0, "width": 10, "height": 2})).unwrap();
    let settings = json!({
        "scaling": "tileFull", "autoRotate": false,
        "advanced": {"printAsBitmap": true, "bitmapResolution": 600}
    });
    let all = session.execute("print.preview", &json!({"settings": settings})).unwrap();
    let last_tile = all["tiles"][0]["tiles"].as_array().unwrap().len();
    assert!(last_tile > 1);
    for (tile, expected) in [(1, false), (last_tile, true)] {
        let mut settings = settings.clone();
        settings["tileRange"] = json!(tile.to_string());
        for command in ["print.preview", "file.print"] {
            let result = session.execute(command, &json!({"settings": settings})).unwrap();
            let capped =
                result["warnings"].as_array().unwrap().iter().any(|warning| warning.as_str().unwrap().starts_with("Print as Bitmap prints at"));
            assert_eq!(capped, expected, "{command}, tile {tile}");
        }
    }
}
