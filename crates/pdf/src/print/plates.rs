//! Separations: the inks of a job ([`print_inks`]) and the document as one ink's plate, every
//! colour (and image pixel) replaced by the grey of that ink's coverage. An image placed from a
//! DCS file prints its own plates ([`vectorcraft_doc::separated`]), and any other CMYK image its
//! ink amounts ([`CmykImages`]).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};
use vectorcraft_brush::BrushLookup;
use vectorcraft_brush::serde_json::{Value, to_value};
use vectorcraft_color::cms::{self, Cms, CmykLut, Model, PROCESS_PLATES, ProfileKind};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, GradientKind, GradientStop, Paint};
use vectorcraft_doc::cmyk::TooLarge;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::inks::{Link, StopPlates, inks_with, plates, spot_color, stop_inks_with, tree_blends_on_spot_ink, visit_node_colors};
use vectorcraft_doc::overprint::{
    DiscardWhite, OverprintBlack, any_overprints, clear_overprints, colorized_shown_key, darken_overprints_except, image_overprints_whole,
    image_row_draws, is_black_ink, is_colorized_image, knockout_shape_of, knocks_out_as_painted, mode_overprints, only_knocks_out,
    over_knockout_shape, refuses_colorize,
};
use vectorcraft_doc::placed_document::RESOURCE_PREFIX;
use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::separated::{InkPlate, PlatesStopped, Separated};
use vectorcraft_doc::swatches::{ShownArt, node_paints};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, CopiedArtIds, Document, ImageBlob, Knockout, MAX_INLINE_DEPTH, MeshCorner, Node, NodeKind, PatternDef,
    PlacedDocument, SYMBOL_EXPORT_TYPE, SYMBOL_NINE_SLICE, SYMBOL_PIXEL_ALIGNED, SYMBOL_REGISTRATION, SYMBOL_SIZES, StrokeLayer, Symbol, cancel,
};
use vectorcraft_effects::WrittenLayers;

pub(super) use vectorcraft_doc::swatches::override_paints;

use super::depth::{PRINTED, drawn_inline_symbols, drawn_nodes};
use super::{DEFAULT_FREQUENCY, InkSettings, OutputMode, PostScriptLevel, PrintInk, PrintSettings, overprint_black_spots};
use crate::PdfError;
use crate::output::{CmykImages, PSD_PROFILE_UNUSED, incomplete_cmyk_space, incomplete_image_profile, separated_again};

/// Whether plate `plate` is a spot ink's. A spot ink named like a process plate prints on that plate.
fn spot_plate(plate: &str) -> bool {
    !cms::PROCESS_PLATES.contains(&plate)
}

/// The options of [`super::PrintOutput::inks`] by ink name, the first for a name winning: looked
/// up, not searched for each ink.
fn ink_options(set: &PrintSettings) -> HashMap<&str, &InkSettings> {
    let mut options = HashMap::new();
    for o in &set.output.inks {
        options.entry(o.name.as_str()).or_insert(o);
    }
    options
}

/// The spot inks of `doc` that separations of `set` print on the process plates: all of them
/// with Convert All Spot Colors to Process, else those set to convert to process.
pub(super) fn converted_spots(doc: &Document, set: &PrintSettings) -> BTreeSet<String> {
    let spots = doc.spot_ink_names();
    if set.output.spots_to_process {
        return spots;
    }
    let options = ink_options(set);
    spots.into_iter().filter(|name| options.get(name.as_str()).is_some_and(|o| o.convert_to_process)).collect()
}

/// Run `run` with the gradient mesh pieces that it makes keeping the inks of a separation of `doc`
/// with `set` ([`vectorcraft_doc::with_mesh_inks`]): Registration and the inks that don't convert to
/// process, those of placed documents included, whose swatches `doc` doesn't have yet. A process
/// swatch of a placed document is left out when the plates are made ([`PlateColors::has_plate`]).
pub(super) fn with_mesh_plates<T>(doc: &Document, set: &PrintSettings, run: impl FnOnce() -> T) -> T {
    let spots = doc.spot_ink_names();
    let process = doc.swatches_iter().map(|s| s.name.as_str()).filter(|name| !spots.contains(*name));
    let converted = ink_options(set).into_iter().filter(|(_, o)| o.convert_to_process).map(|(name, _)| name);
    let without_plates: HashSet<String> = process.chain(converted).map(str::to_string).collect();
    let spots_to_process = set.output.spots_to_process;
    vectorcraft_doc::with_mesh_inks(move |name| name == REGISTRATION || (!spots_to_process && !without_plates.contains(name)), run)
}

/// The inks of a separation of `doc`: the process inks, then one per spot swatch (none for a spot
/// ink that prints as process, [`document_inks`]), with the options of
/// [`super::PrintOutput::inks`]; and the notes of [`document_inks`].
pub fn print_inks(doc: &Document, set: &PrintSettings) -> (Vec<PrintInk>, Vec<String>) {
    let (mut list, notes) = document_inks(doc, set);
    list.retain(|p| !p.convert_to_process);
    (list, notes)
}

/// Every ink of `doc` as a separation lists it: the process inks, then one per spot swatch, with
/// the options of [`super::PrintOutput::inks`]. A spot ink prints as process inks
/// ([`PrintInk::convert_to_process`]) with Convert All Spot Colors to Process or its own
/// `convertToProcess`; its other options are kept for when it prints as a spot ink again. Notes:
/// one warning naming the options that name no ink, and one naming the process inks whose
/// options ask for a conversion they don't take.
pub fn document_inks(doc: &Document, set: &PrintSettings) -> (Vec<PrintInk>, Vec<String>) {
    let out = &set.output;
    let options = ink_options(set);
    let list: Vec<PrintInk> = plates(doc)
        .into_iter()
        .map(|p| {
            let o = options.get(p.name.as_str()).copied();
            PrintInk {
                print: o.is_none_or(|o| o.print),
                frequency: o.and_then(|o| o.frequency).unwrap_or(DEFAULT_FREQUENCY),
                angle: o.and_then(|o| o.angle).unwrap_or_else(|| PrintInk::default_angle(&p.name)),
                convert_to_process: p.spot && (out.spots_to_process || o.is_some_and(|o| o.convert_to_process)),
                spot: p.spot,
                name: p.name,
            }
        })
        .collect();
    // One warning for all the options naming no ink, each list cut short: the options and the
    // inks both come from the file. A spot ink printing as process is still an ink of the job.
    let names: BTreeSet<&str> = list.iter().map(|p| p.name.as_str()).collect();
    let unknown: Vec<&str> = out.inks.iter().map(|i| i.name.as_str()).filter(|n| !names.contains(n)).collect();
    let mut notes = vec![];
    if !unknown.is_empty() {
        notes.push(unknown_inks_warning(&unknown, &list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>()));
    }
    let process: Vec<&str> =
        list.iter().filter(|p| !p.spot && options.get(p.name.as_str()).is_some_and(|o| o.convert_to_process)).map(|p| p.name.as_str()).collect();
    if !process.is_empty() {
        // A document has four process inks, so the list is never cut short.
        let (names, _) = few(&process);
        notes.push(format!("{names} print as process inks already: only spot inks convert to process"));
    }
    (list, notes)
}

/// The most names a warning of [`print_inks`] lists.
const MAX_NAMED: usize = 10;

/// The first [`MAX_NAMED`] of `all` for a warning, and how many more there are.
fn few(all: &[&str]) -> (String, usize) {
    let shown: Vec<String> = all.iter().take(MAX_NAMED).map(|n| format!("`{n}`")).collect();
    (shown.join(", "), all.len().saturating_sub(MAX_NAMED))
}

/// The warning that the options `unknown` name none of `inks`.
fn unknown_inks_warning(unknown: &[&str], inks: &[&str]) -> String {
    let (names, n) = few(unknown);
    let (inks, others) = few(inks);
    match (n, others) {
        (0, 0) => format!("there is no ink named {names} to print (inks: {inks})"),
        (_, 0) => format!("there is no ink named {names} and {n} more to print (inks: {inks})"),
        (0, _) => format!("there is no ink named {names} to print (inks: {inks} and others)"),
        _ => format!("there is no ink named {names} and {n} more to print (inks: {inks} and others)"),
    }
}

/// The document's colour settings with the CMYK printer profile when one was selected.
fn separation_cms(own: Arc<Cms>, set: &PrintSettings) -> Arc<Cms> {
    match cms::profile(set.color.profile.trim()) {
        Some(p) if p.kind == ProfileKind::Cmyk && cms::canonical_name(&own.settings().cmyk) != p.name => {
            let settings = cms::ColorSettings { cmyk: p.name, ..own.settings().clone() };
            Cms::new(&settings).map_or(own, Arc::new)
        }
        _ => own,
    }
}

/// Returns one warning per CMYK profile that the job uses and that lacks a required colorimetric
/// table. The job uses the document profile when it reads colors through it. Separations use the
/// selected CMYK printer profile or the document profile, and composite PDF output uses a selected
/// CMYK printer profile. Image profile warnings follow.
pub(super) fn profile_warnings(doc: &Document, set: &PrintSettings, postscript: bool) -> Vec<String> {
    let own = crate::output::document_cms(doc).0;
    let press = separation_cms(own.clone(), set);
    let separates = set.output.mode.separates();
    let printer = cms::profile(set.color.profile.trim()).is_some_and(|p| p.kind == ProfileKind::Cmyk);
    let document = incomplete_cmyk_space(&own).filter(|_| reads_cmyk_profile(doc, PRINTED));
    let press = incomplete_cmyk_space(&press).filter(|_| separates || (printer && !postscript));
    let images = if separates || postscript {
        image_profile_warnings(doc, separates || doc.color_mode == ColorMode::Cmyk, Some((set, postscript)))
    } else {
        // The writer of a composite PDF warns about its images itself.
        vec![]
    };
    each_once(document.into_iter().chain(press).chain(images))
}

/// The warnings for the CMYK profiles that the art of `doc`, a document made ready to print, shows
/// through when Print as Bitmap draws it, each once: the document's and, in an RGB document, those of
/// the images shown in their own profiles.
pub fn bitmap_profile_warnings(doc: &Document) -> Vec<String> {
    let own = crate::output::document_cms(doc).0;
    let document = incomplete_cmyk_space(&own).filter(|_| reads_cmyk_profile(doc, PRINTED));
    let images = if doc.color_mode == ColorMode::Cmyk { vec![] } else { image_profile_warnings(doc, false, None) };
    each_once(document.into_iter().chain(images))
}

/// `warnings` in their order, without repeated ones.
fn each_once(warnings: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    warnings.filter(|warning| seen.insert(warning.clone())).collect()
}

/// Returns warnings for embedded CMYK profiles that lack a required colorimetric table or that host
/// separations cannot use to mix PSD spot inks into process inks. Without `all_images`, the scan
/// includes images shown through their embedded profiles, including those in enabled opacity masks.
/// With it, the scan includes every drawn image, and those of the masks that the job reads through
/// their profiles ([`mask_images_in_own_profiles`]). `job` supplies the print settings and whether the
/// output is PostScript. Print as Bitmap passes `None` when scanning the art it draws.
fn image_profile_warnings(doc: &Document, all_images: bool, job: Option<(&PrintSettings, bool)>) -> Vec<String> {
    if !doc.images.values().any(crate::images::declares_icc) {
        return vec![];
    }
    let (mut drawn, mut masks) = (HashSet::new(), vec![]);
    if all_images {
        let found = DrawnArt::visit(doc, doc, WrittenLayers { masks: false, ..PRINTED }, |part| {
            if let ArtPart::Object(n) = part
                && let Some(mask) = n.extras().mask.as_deref().filter(|mask| !mask.disabled)
            {
                masks.push((mask.art.clone(), true));
            }
        });
        drawn = found.images;
    } else {
        DrawnArt::visit(doc, doc, PRINTED, |part| drawn.extend(shown_in_own_profile(doc, part)));
    }
    let masked = mask_images_in_own_profiles(doc, masks, job);
    let separator = job.filter(|(set, _)| set.output.mode == OutputMode::Separations).map(|(set, postscript)| Separator::new(doc, set, postscript));
    let mut profiles = HashMap::new();
    // The warning for an image that is read through its profile. With `psd`, the image is a PSD whose
    // plates are separated, and with `mixes` its spot inks are mixed into the process plates.
    let mut warning_for = |blob: &ImageBlob, psd: Option<&Separator<'_>>, mixes: bool| -> Option<String> {
        let icc = blob.cmyk_icc_profile()?;
        let digest: [u8; 32] = Sha256::digest(&icc).into();
        let warning = profiles.entry((digest, psd.is_some(), mixes)).or_insert_with(|| {
            let unused = psd.is_some_and(|sep| !sep.document_cms.has_cmyk_icc(&icc) && sep.image_space(&icc, mixes).is_none());
            if unused { Some(PSD_PROFILE_UNUSED.to_owned()) } else { incomplete_image_profile(&icc, mixes) }
        });
        warning.clone()
    };
    let mut warnings = vec![];
    for (key, blob) in &doc.images {
        if drawn.contains(key) {
            let psd = separator.as_ref().filter(|_| blob.is_psd_separated());
            let mixes = psd.is_some_and(|sep| sep.mixes_swatches(blob));
            // The process plates of such an image keep their amounts with Preserve CMYK Numbers, and without
            // equivalents of its spot inks in the profile.
            let keeps_amounts = psd.is_some_and(|sep| !blob.stores_psd_equivalents() || (sep.colors.preserve_numbers && !mixes));
            let warning = if keeps_amounts { None } else { warning_for(blob, psd, mixes) };
            // Checked last, as it can read the plates.
            let keeps_plates = || job.is_some_and(|(set, postscript)| postscript && postscript_preserves_image_plates(doc, set, blob));
            warnings.extend(warning.filter(|_| !keeps_plates()));
        }
        if masked.contains(key) {
            warnings.extend(warning_for(blob, None, false));
        }
    }
    warnings
}

/// The key of the image that `part`, art of `doc`, shows through the CMYK profile it embeds.
fn shown_in_own_profile(doc: &Document, part: ArtPart<'_>) -> Option<String> {
    let ArtPart::Object(n) = part else { return None };
    let NodeKind::Image(im) = &n.kind else { return None };
    n.extras().embedded_profile.then(|| doc.shown_image(n, im).key.clone())
}

/// The keys of the images that `masks`, the art of opacity masks of `doc`, draws at any depth and that
/// separations of `job` read through the CMYK profiles they embed. The PDF page of
/// [`OutputMode::InRip`] converts every image with a profile. Art with a mask is flattened for
/// PostScript as the canvas shows it, where an image of an RGB document shows through its own profile
/// when its object says so. The plates of a PDF file hold the amounts of these images as they are.
fn mask_images_in_own_profiles(doc: &Document, masks: Vec<(Arc<Node>, bool)>, job: Option<(&PrintSettings, bool)>) -> HashSet<String> {
    let Some((set, postscript)) = job.filter(|_| !masks.is_empty()) else { return HashSet::new() };
    let reads = if postscript { doc.color_mode != ColorMode::Cmyk } else { set.output.mode == OutputMode::InRip };
    if !reads {
        return HashSet::new();
    }
    let mut own = HashSet::new();
    let found = DrawnArt::visit_from(masks, (doc, doc), PRINTED, |part| own.extend(shown_in_own_profile(doc, part)));
    if postscript { own } else { found.images }
}

/// Whether PostScript writes the plates of the image instead of reading its inks through the profile it
/// embeds. A composite page does when the spot plates can have inks of their own
/// ([`Separated::device_n_spots`]), and the plates can be read.
fn postscript_preserves_image_plates(doc: &Document, set: &PrintSettings, blob: &ImageBlob) -> bool {
    match set.output.mode {
        OutputMode::InRip => blob.is_separated(),
        OutputMode::Composite => {
            doc.color_mode == ColorMode::Cmyk
                && set.graphics.postscript == PostScriptLevel::Three
                && blob.spot_plates().iter().any(|(name, _)| spot_color(doc, name).is_some())
                && blob.separated_cancellable().is_ok_and(|plates| plates.is_some_and(|plates| plates.device_n_spots(doc).is_some()))
        }
        OutputMode::Separations => false,
    }
}

type ProcessImages<'a> = BTreeMap<&'a str, [Option<ImageBlob>; 4]>;
/// Run `write` with the color settings that separations of `doc` convert with ([`separation_cms`],
/// at the job's rendering intent) as the active ones: a writer that draws a page for
/// [`OutputMode::InRip`] converts the colors of images and brushes with them.
pub fn in_separation_spaces<T>(doc: &Document, set: &PrintSettings, write: impl FnOnce() -> T) -> T {
    let own = separation_cms(crate::output::document_cms(doc).0, set);
    let settings = cms::ColorSettings { intent: set.color.intent, ..own.settings().clone() };
    let own = if settings == *own.settings() { own } else { Cms::new(&settings).map_or(own, Arc::new) };
    cms::with_active(own, write)
}

/// Separates the process inks of the images with spot plates that flattening `doc` made for `flat`
/// again, as a job of `set` without Preserve CMYK Numbers does with a CMYK image: such a job prints
/// an image that holds plates as it is, which is right for the plates of a placed DCS file only.
/// Refused when there isn't enough memory for the plates of one.
pub fn separate_flattened_images(flat: &mut Document, doc: &Document, set: &PrintSettings) -> Result<(), PdfError> {
    if set.color.preserve_numbers || !set.output.mode.separates() {
        return Ok(());
    }
    let mut made = flat.images.iter_mut().filter(|(key, blob)| blob.is_separated() && !doc.images.contains_key(*key)).peekable();
    if made.peek().is_none() {
        return Ok(());
    }
    let pixels = separated_again(&separation_cms(crate::output::document_cms(doc).0, set), set.color.intent);
    for (_, blob) in made {
        let Some(image) = blob.try_separated().map_err(|TooLarge| PdfError::NoPlateMemory)? else { continue };
        let [c, m, y, k] = cms::PROCESS_PLATES.map(|ink| image.coverage(ink, &|_| true));
        let inks: Vec<u8> = (0..c.len()).flat_map(|i| [c[i], m[i], y[i], k[i]]).collect();
        let (inks, _) = pixels.convert(&inks);
        let process = cms::PROCESS_PLATES.iter().enumerate().map(|(i, ink)| InkPlate {
            name: (*ink).into(),
            cmyk: [0.0; 4],
            data: inks.iter().skip(i).step_by(4).copied().collect(),
        });
        let plates = process.chain(image.spots().cloned()).collect();
        if let Some(separated) = Separated::new(image.width, image.height, plates).and_then(|image| ImageBlob::separated_tiff(&image, None, &[])) {
            *blob = separated;
        }
    }
    Ok(())
}

/// `doc` with the spot swatches that `set` converts to process ([`converted_spots`]) as process
/// swatches, so they have no ink of their own.
pub(super) fn without_converted_spots(doc: &Document, set: &PrintSettings) -> Document {
    let converted = converted_spots(doc, set);
    let mut d = doc.clone();
    for s in d.swatches_iter_mut().filter(|s| converted.contains(&s.name)) {
        s.spot = false;
    }
    d
}

/// The definitions copied for opacity masks ([`with_own_mask_art`]), each as the name of the source and
/// that of the copy.
pub struct MaskCopies {
    pub symbols: Vec<(String, String)>,
    pub patterns: Vec<(String, String)>,
    /// The keys of the placed files mounted once more. Not those of the files placed in them.
    pub placed_files: Vec<(String, String)>,
}

/// `doc` with its opacity masks using copies of their own of the images, symbols, patterns, brushes
/// and placed documents they show, so the rest of the art can change without them, and the names of
/// those copies. `None` when it has no opacity masks. The engine calls this before rendering raster
/// effects, so the copies keep their source IDs for random Transform effects and decode-loss
/// attribution.
pub fn with_own_mask_art(doc: &Document) -> Option<(Document, MaskCopies)> {
    let mask_brushes = MaskBrushes::new(doc);
    let art = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| &p.art));
    let mut placed = doc.placed_art();
    let masked = art.map(Arc::as_ref).chain(mask_brushes.art()).any(holds_mask);
    if !masked && !placed.iter().any(|(_, art)| holds_mask(art)) {
        return None;
    }
    let mut d = doc.clone();
    let mut masks = MaskArt::new(doc, &mask_brushes, placed.iter().map(|(_, art)| art));
    masks.keep_source_ids = true;
    placed.retain(|(_, art)| holds_mask(art));
    for (key, mut art) in placed {
        keep_mask_pixels(&mut art, &mut masks);
        d.set_placed_art(&key, art);
    }
    let symbols = d.symbols.iter_mut().map(|s| &mut s.art);
    for n in d.layers.iter_mut().chain(symbols).chain(d.patterns.iter_mut().flat_map(|p| p.art.iter_mut())) {
        keep_mask_pixels(n, &mut masks);
    }
    let copies = masks.finish(&mut d, BTreeMap::new());
    Some((d, copies))
}

/// The composite page of [`OutputMode::InRip`]: `doc` in CMYK, every color separated as a plate of
/// [`OutputMode::Separations`] separates it. The spot inks that print as spot inks and Registration
/// keep their swatch links. An amount of cyan, magenta or yellow up to half a percent beside a 100%
/// black is left out, as an overprinting black's is on a PostScript plate ([`Separator::no_ink`]).
/// The document's `brush_plate` converts the art of brushes, which is made while drawing from the
/// strokes' own paints ([`keep_brush_paints`]). It hides remaining color adjustments after conversion.
pub(super) fn in_rip_document(doc: &Document, set: &PrintSettings) -> Document {
    let colors = Separator::new(doc, set, true).colors;
    let mut d = without_converted_spots(doc, set);
    d.color_mode = ColorMode::Cmyk;
    // Opacity masks keep their source colors: the symbols and patterns they use get copies.
    let mask_brushes = MaskBrushes::new(doc);
    let mut placed = mask_brushes.used_placed_art(doc);
    let mut masks = MaskArt::new(doc, &mask_brushes, placed.iter().map(|(_, art)| art));
    // The effects in stamped symbols apply before the ink conversion.
    let keep_stamp_symbols = mask_brushes.stamps_with_effects(doc);
    let mut brush_symbols = BTreeMap::new();
    let layers = d.layers.iter_mut().map(|n| (None, n));
    let symbols = d.symbols.iter_mut().map(|s| (Some(s.name.as_str()), &mut s.art));
    let tiles = d.patterns.iter_mut().flat_map(|p| p.color_roots_mut()).map(|n| (None, n));
    for (symbol, n) in layers.chain(symbols).chain(tiles).chain(placed.iter_mut().map(|(_, n)| (None, n))) {
        keep_mask_pixels(n, &mut masks);
        let stamped = symbol.filter(|_| keep_stamp_symbols);
        if let Some(name) = stamped {
            brush_symbols.entry(name.to_owned()).or_insert_with(|| n.clone());
        }
        let n = Arc::make_mut(n);
        keep_brush_paints(n, false);
        colors.composite(doc, n);
        if stamped.is_some() {
            vectorcraft_effects::hide_adjustments(n);
        }
    }
    for (key, art) in placed {
        d.set_placed_art(&key, art);
    }
    masks.finish(&mut d, BTreeMap::new());
    let swatches = swatch_document(doc);
    let discard_white = DiscardWhite::of(&d);
    d.brush_plate = Some(vectorcraft_doc::BrushPlate::postscript(
        move |piece| {
            colors.composite(&swatches, piece);
            vectorcraft_effects::hide_adjustments(piece);
        },
        discard_white,
        brush_symbols,
    ));
    d
}

/// A document of no art with the swatches of `doc`, which color conversions look up.
fn swatch_document(doc: &Document) -> Document {
    let mut d = Document::new(1.0, 1.0);
    d.swatches.clone_from(&doc.swatches);
    d.swatch_groups.clone_from(&doc.swatch_groups);
    d.spot_use_lab = doc.spot_use_lab;
    d
}

/// The corners that the pieces of a mesh patch share and the ink a plate has at each, or `None` when
/// no corner has a plate of its own.
type PatchInks = (Arc<[MeshCorner; 4]>, Option<[f32; 4]>);

/// The most colors that [`PlateColors`] keeps the process inks of, which take a few megabytes.
const MOST_SEPARATED: usize = 1 << 16;

#[cfg(test)]
thread_local! {
    /// How many colors this thread separated that [`PlateColors`] did not have the process inks of.
    static SEPARATED: Cell<usize> = const { Cell::new(0) };
}

/// The color conversion shared by stored artwork and brush pieces generated while drawing.
struct PlateColors {
    cms: Arc<Cms>,
    intent: cms::Intent,
    preserve_numbers: bool,
    spots_to_process: bool,
    converted: HashSet<String>,
    /// The process inks of the colors separated so far, by [`Color::key`]. Every plate asks for them again.
    separated: Mutex<HashMap<[u32; 5], [f32; 4]>>,
}

impl PlateColors {
    /// Registration always prints on every ink. Other spot colors can convert to process.
    fn converts(&self, name: &str) -> bool {
        name != REGISTRATION && (self.spots_to_process || self.converted.contains(name))
    }

    /// How much of ink `plate` colour `c` (with swatch link `link`) prints, 0..1.
    fn ink(&self, doc: &Document, plate: &str, c: &Color, link: Link) -> f32 {
        let link = link.filter(|(name, _)| !self.converts(name));
        inks_with(doc, link, || self.process_inks(c)).on_plate(plate)
    }

    /// The process inks that color `c` prints by itself. Inks that come from a CMYK profile are kept for the
    /// other plates.
    fn process_inks(&self, c: &Color) -> [f32; 4] {
        let cmyk = matches!(c, Color::Cmyk { .. });
        let separate = || {
            // Without Preserve Numbers, CMYK colors are separated again from their appearance.
            let source = if cmyk && !self.preserve_numbers { self.cms.convert(c, Model::Lab, self.intent) } else { *c };
            self.cms.to_cmyk(&source, self.intent)
        };
        if matches!(c, Color::Gray { .. }) || (cmyk && self.preserve_numbers) || self.cms.cmyk_is_device() {
            return separate();
        }
        let key = c.key();
        let lock = || self.separated.lock().unwrap_or_else(PoisonError::into_inner);
        let separated = lock();
        if let Some(inks) = separated.get(&key) {
            return *inks;
        }
        let has_room = separated.len() < MOST_SEPARATED;
        drop(separated);

        #[cfg(test)]
        SEPARATED.set(SEPARATED.get() + 1);
        let inks = separate();
        if has_room {
            let mut separated = lock();
            if separated.len() < MOST_SEPARATED {
                separated.insert(key, inks);
            }
        }
        inks
    }

    /// The process plates `plates` of a spot stop as the job prints them: without Preserve Numbers
    /// they are separated again, as [`Self::process_inks`] does a CMYK color.
    fn stop_plates(&self, plates: StopPlates) -> StopPlates {
        let [c, m, y, k] = plates?;
        if self.preserve_numbers || [c, m, y, k].iter().all(|v| *v <= 0.0) {
            return plates;
        }
        Some(self.process_inks(&Color::cmyk(c, m, y, k)))
    }

    /// A stop can print a spot tint alongside its own process plates. Converting that spot to
    /// process layers its equivalent over the stop's process coverage.
    fn stop_ink(&self, doc: &Document, plate: &str, c: &Color, link: Link, plates: StopPlates) -> f32 {
        let plates = self.stop_plates(plates);
        let own = stop_inks_with(doc, link, plates, || self.process_inks(c));
        let Some((name, tint)) = own.spot.as_ref().filter(|(name, _)| self.converts(name)) else {
            return own.on_plate(plate);
        };
        if plates.is_none() {
            return self.ink(doc, plate, c, None);
        }
        let Some(i) = cms::PROCESS_PLATES.iter().position(|p| *p == plate) else {
            return 0.0;
        };
        let spot = spot_color(doc, name).map_or(0.0, |s| self.ink(doc, plate, &s.tinted(*tint), None));
        1.0 - (1.0 - own.cmyk[i]) * (1.0 - spot)
    }

    /// Whether a color linked to swatch `name` prints on the plate of a spot ink, or on every plate.
    fn has_plate(&self, doc: &Document, name: &str) -> bool {
        name == REGISTRATION || (!self.converts(name) && doc.swatch(name).is_some_and(|s| s.spot && s.paint.color().is_some()))
    }

    /// Paint the mesh pieces of `n` that mix a color with a plate of its own
    /// ([`vectorcraft_doc::FillLayer::mesh_inks`]) with the amount of ink `plate` that their corners
    /// mix to, as a tint of Registration, which prints that amount on any plate. `last` holds the
    /// corners of the last piece. The notes of lost inks are left out of the plate: the printed
    /// document has been searched for them ([`super::mesh_losses::loses_mesh_inks`]).
    fn mesh_pieces(&self, doc: &Document, plate: &str, n: &mut Node, last: &mut Option<PatchInks>) {
        if let Some(extras) = n.extras_if_any() {
            extras.mesh_ink_sources = None;
        }
        for item in &mut n.appearance.items {
            let AppearanceItem::Fill(fill) = item else { continue };
            let Some(inks) = fill.mesh_inks.take() else { continue };
            let Some((corners, weights)) = inks.of(&fill.paint) else { continue };
            let amounts = match last {
                Some((patch, amounts)) if Arc::ptr_eq(patch, corners) => *amounts,
                _ => {
                    let ink = |(c, name, tint): &MeshCorner| self.stop_ink(doc, plate, c, name.as_deref().map(|name| (name, *tint)), None);
                    let amounts = inks.links(|name| self.has_plate(doc, name)).then(|| corners.each_ref().map(ink));
                    *last = Some((Arc::clone(corners), amounts));
                    amounts
                }
            };
            let Some(amounts) = amounts else { continue };
            let tint = amounts.iter().zip(weights).map(|(a, w)| a * w).sum::<f32>().clamp(0.0, 1.0);
            fill.paint = Paint::Solid { color: Color::Gray { k: 1.0 }, swatch: Some(REGISTRATION.to_string()), tint };
        }
        for c in n.children_mut().into_iter().flatten() {
            self.mesh_pieces(doc, plate, Arc::make_mut(c), last);
        }
    }

    /// Recolour the artwork to the gray of each color's coverage. Mask luminance stays in source colors.
    fn node(&self, doc: &Document, plate: &str, n: &mut Node) {
        visit_node_colors(n, &mut |c, swatch, tint, plates| {
            *c = Color::Gray { k: self.stop_ink(doc, plate, c, swatch.as_deref().map(|s| (s, *tint)), *plates) };
            *swatch = None;
            *tint = 1.0;
            *plates = None;
        });
    }

    /// Recolor the artwork to the CMYK amounts its colors separate into, except the colors that
    /// print a spot ink of `doc` or Registration ([`in_rip_document`]). The meshes that the artwork's
    /// pieces come from are recolored with them.
    fn composite(&self, doc: &Document, n: &mut Node) {
        vectorcraft_doc::recolor_with_mesh_sources(n, |n| self.composite_colors(doc, n));
    }

    /// [`Self::composite`] of the colors in `n` alone.
    fn composite_colors(&self, doc: &Document, n: &mut Node) {
        visit_node_colors(n, &mut |c, swatch, tint, plates| {
            if swatch.as_deref() == Some(REGISTRATION) {
                // Art that is written without its link prints the tint on the process plates.
                let ink = if tint.is_finite() { tint.clamp(0.0, 1.0) } else { 0.0 };
                *c = Color::cmyk(ink, ink, ink, ink);
                return;
            }
            if swatch.as_deref().is_some_and(|name| !self.converts(name) && doc.swatch(name).is_some_and(|s| s.spot && s.paint.color().is_some())) {
                *plates = self.stop_plates(*plates);
                return;
            }
            let link = swatch.as_deref().map(|s| (s, *tint));
            let mut inks = cms::PROCESS_PLATES.map(|plate| self.stop_ink(doc, plate, c, link, *plates));
            if plates.is_none() && is_black_ink(c, 1.0, false) {
                for ink in inks.iter_mut().take(3).filter(|ink| **ink <= 0.005) {
                    *ink = 0.0;
                }
            }
            let [cyan, m, y, k] = inks;
            *c = Color::cmyk(cyan, m, y, k);
            *swatch = None;
            *tint = 1.0;
            *plates = None;
        });
    }
}

/// The art that objects which isolate blending ([`Node::isolate`]) draw: the names of the symbols and
/// patterns, and the colorized images inside the objects.
#[derive(Default)]
struct IsolatedArt<'a> {
    symbols: HashSet<&'a str>,
    patterns: HashSet<&'a str>,
    images: HashSet<*const Node>,
}

impl<'a> IsolatedArt<'a> {
    fn of(doc: &'a Document) -> Self {
        let mut symbols = HashMap::new();
        for s in &doc.symbols {
            symbols.entry(s.name.as_str()).or_insert(&s.art);
        }
        let mut patterns = HashMap::new();
        for p in &doc.patterns {
            patterns.entry(p.name.as_str()).or_insert(&p.art);
        }
        let mut found = Self::default();
        // The symbols and patterns whose art is still to be visited.
        let (mut symbol_names, mut pattern_names) = (vec![], vec![]);
        let roots = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| &p.art));
        for n in roots {
            found.visit(n, false, &mut symbol_names, &mut pattern_names);
        }
        loop {
            let art = if let Some(name) = symbol_names.pop() {
                symbols.get(name).map_or(&[][..], |art| std::slice::from_ref(*art))
            } else if let Some(name) = pattern_names.pop() {
                patterns.get(name).map_or(&[][..], |art| art.as_slice())
            } else {
                return found;
            };
            for n in art {
                found.visit(n, true, &mut symbol_names, &mut pattern_names);
            }
        }
    }

    /// Adds what `n` draws. `isolated`: `n` is inside an object that isolates blending. Each name is
    /// added to `symbols` or `patterns` once, when it is first found.
    fn visit(&mut self, n: &'a Node, isolated: bool, symbols: &mut Vec<&'a str>, patterns: &mut Vec<&'a str>) {
        if isolated && is_colorized_image(n) {
            self.images.insert(std::ptr::from_ref(n));
        }
        let isolated = isolated || n.isolate;
        if isolated {
            let (instance, runs) = match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => (Some(symbol), &[][..]),
                NodeKind::Text(t) => (None, t.runs.as_slice()),
                _ => (None, &[][..]),
            };
            let names = instance.into_iter().chain(runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| &art.symbol));
            symbols.extend(names.map(String::as_str).filter(|name| self.symbols.insert(*name)));
            for paint in node_paints(n).chain(override_paints(n)) {
                if let Paint::Pattern { pattern, .. } = paint
                    && self.patterns.insert(pattern)
                {
                    patterns.push(pattern);
                }
            }
        }
        for c in n.children().into_iter().flatten() {
            self.visit(c, isolated, symbols, patterns);
        }
    }
}

/// How an object is drawn, for [`IsolatedCopies`].
#[derive(Clone, Copy, Default)]
struct Drawn {
    /// It isolates blending, or is inside an object that does.
    isolated: bool,
    /// A symbol instance, repeat or live blend draws it, and can give it another paint.
    repainted: bool,
}

impl Drawn {
    /// Object `n`, in an object drawn as `self`, on a PostScript plate or not (`postscript`).
    fn member(self, n: &Node, postscript: bool) -> Self {
        let repainted = self.repainted || matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_));
        Self { isolated: self.isolated || keeps_inkless_paint(n, postscript), repainted }
    }
}

/// Whether the paint in `n` that puts none of a plate's ink down keeps its place on the plate: `n`
/// isolates blending and is a transparency group there, or it is the knockout shape of an object
/// ([`KnockoutShapes`]). PostScript plates (`postscript`) have no transparency groups.
fn keeps_inkless_paint(n: &Node, postscript: bool) -> bool {
    n.isolate && (!postscript || only_knocks_out(n))
}

/// Gives the elements of the knockout groups and page of a plate that lose paint without ink on it
/// ([`Separator::clear_inkless_overprints`]) their whole shape below them ([`over_knockout_shape`]).
/// Each element of a knockout group is composited with the backdrop of the group (ISO 32000-1,
/// 11.4.6.2), so an overprinting object hides the members below it on every plate, and a plate
/// without its ink shows the backdrop there.
struct KnockoutShapes<'s, 'a> {
    separator: &'s Separator<'a>,
    plate: &'s str,
    discard_white: &'s DiscardWhite,
    defer_stroke: &'s dyn Fn(&StrokeLayer) -> bool,
    /// The definitions that objects draw with, by name or key.
    symbols: HashMap<String, Arc<Node>>,
    patterns: HashMap<String, Vec<Arc<Node>>>,
    placed: HashMap<String, Arc<Node>>,
    /// Whether a definition loses paint at given definition and inline depths, for completed walks.
    known: RefCell<HashMap<(DefinitionUse, usize), bool>>,
    /// The shallowest definition depth visited at each inline depth while walking one element.
    seen: RefCell<HashMap<DefinitionUse, usize>>,
    /// How many definition walks stopped at a prior visit or the depth limit.
    stopped: Cell<usize>,
}

/// The kinds of definitions in [`KnockoutShapes`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Definition {
    Symbol,
    Pattern,
    Placed,
}

/// A definition by kind and name or key, with the inline graphics around the art that draws it.
type DefinitionUse = (Definition, String, u32);

impl KnockoutShapes<'_, '_> {
    /// Whether `n`, or an object in it, is a knockout group whatever is around it.
    fn holds_knockout(n: &Node) -> bool {
        n.knockout == Knockout::On || n.children().is_some_and(|c| c.iter().any(|c| Self::holds_knockout(c)))
    }

    /// Adds the shapes to the art of `d`, whose placed files have the art `placed`. Returns whether it
    /// added any.
    fn add(
        (separator, plate): (&Separator, &str),
        d: &mut Document,
        placed: &mut [(String, Arc<Node>)],
        masks: &mut MaskArt,
        discard_white: &DiscardWhite,
        defer_stroke: &dyn Fn(&StrokeLayer) -> bool,
    ) -> bool {
        let on_page = d.layers_in_knockout_page();
        let page = d.layers.iter().any(|l| on_page(l.id));
        let definitions = || d.symbols.iter().map(|s| &s.art).chain(d.patterns.iter().flat_map(|p| &p.art)).chain(placed.iter().map(|(_, art)| art));
        if !page && !d.layers.iter().chain(definitions()).any(|n| Self::holds_knockout(n)) {
            return false;
        }
        let shapes = KnockoutShapes {
            separator,
            plate,
            discard_white,
            defer_stroke,
            // The first definition of a name is the one drawn.
            symbols: d.symbols.iter().rev().map(|s| (s.name.clone(), s.art.clone())).collect(),
            patterns: d.patterns.iter().rev().map(|p| (p.name.clone(), p.art.clone())).collect(),
            placed: placed.iter().cloned().collect(),
            known: RefCell::default(),
            seen: RefCell::default(),
            stopped: Cell::default(),
        };
        let mut added = shapes.add_in(&mut d.layers, (page, false), None, masks);
        // The art of a definition is one element where it is drawn.
        let art = d.symbols.iter_mut().map(|s| &mut s.art).chain(d.patterns.iter_mut().flat_map(|p| p.art.iter_mut()));
        for n in art.chain(placed.iter_mut().map(|(_, art)| art)) {
            if Self::holds_knockout(n) {
                added |= shapes.add_in(std::slice::from_mut(n), (false, false), None, masks);
            }
        }
        added
    }

    /// [`Self::add`] for the members `nodes` of an object, with the place `clip` of its clipping path.
    /// `knockout`: they knock each other out. `isolated`: their paint without ink keeps its place.
    fn add_in(&self, nodes: &mut [Arc<Node>], (knockout, isolated): (bool, bool), clip: Option<usize>, masks: &mut MaskArt) -> bool {
        let mut added = false;
        for (i, slot) in nodes.iter_mut().enumerate() {
            if !knockout && !Self::holds_knockout(slot) {
                continue;
            }
            let whole = slot.clone();
            let inside = isolated || keeps_inkless_paint(&whole, self.separator.postscript);
            if !vectorcraft_effects::combines_members(&whole)
                && let Some(members) = Arc::make_mut(slot).children_mut()
            {
                added |= self.add_in(members, (whole.knocks_out(knockout), inside), whole.clipping_path_index(), masks);
            }
            if knockout
                && clip != Some(i)
                // The job has dropped the layers that it does not print (`keep_layers`), and draws the others.
                && knocks_out_as_painted(&whole, true)
                && let Some(drawn) = self.without_lost_paint(&whole, isolated, 0, 0, false)
            {
                let mut made = [Arc::new(knockout_shape_of(&whole, &drawn)), Arc::new(Node::group(whole.id, vec![]))];
                // The flattening of PostScript plates looks objects up by ID. On a PDF plate the shape keeps
                // the IDs of the object, for random effects. Without IDs left, a PostScript plate knocks out
                // only where the object has ink.
                if !self.separator.postscript || masks.number_copy(&mut made) {
                    let [shape, around] = made;
                    let element = std::mem::replace(slot, around.clone());
                    *slot = Arc::new(Node { id: around.id, ..over_knockout_shape(element, shape) });
                    added = true;
                }
            }
        }
        added
    }

    /// `n` without the paint it loses on the plate. Paint without ink keeps its place when
    /// `isolated`. Symbol roots draw even when hidden. `depth` counts the definitions above `n`.
    /// `inline` counts the inline graphics above it.
    /// Returns `None` when neither `n` nor the art it draws by name loses any paint.
    fn without_lost_paint(&self, n: &Node, isolated: bool, depth: usize, inline: u32, forced: bool) -> Option<Node> {
        if !forced && !n.visible {
            return None;
        }
        if depth == 0 {
            self.seen.borrow_mut().clear();
            self.stopped.set(0);
        }
        let mut plate = n.clone();
        plate.visible = true;
        let own = any_overprints(n)
            && self.separator.clear_inkless_overprints(self.plate, &mut plate, self.discard_white, &self.defer_stroke, false, isolated);
        let loses = own || (!isolated && self.draws_art_that_does(n, depth, inline, forced));
        loses.then_some(plate)
    }

    /// Whether `n` draws a symbol, a pattern or a placed file whose art loses paint on the plate.
    /// Skip subtrees that keep their inkless paint.
    fn draws_art_that_does(&self, n: &Node, depth: usize, inline: u32, forced: bool) -> bool {
        let mut names = vec![];
        let mut nodes = vec![(n, forced)];
        while let Some((c, forced)) = nodes.pop() {
            if (!forced && !c.visible) || keeps_inkless_paint(c, self.separator.postscript) {
                continue;
            }
            match &c.kind {
                NodeKind::SymbolInstance { symbol, .. } => names.push((Definition::Symbol, symbol.clone(), inline)),
                NodeKind::PlacedDocument(p) => names.push((Definition::Placed, p.key.clone(), inline)),
                NodeKind::Text(t) if inline < MAX_INLINE_DEPTH => {
                    names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| (Definition::Symbol, i.symbol.clone(), inline + 1)));
                }
                _ => {}
            }
            let patterns = super::tiles::drawn_patterns(c, |name| self.symbols.get(name).map(|art| &**art));
            names.extend(patterns.into_iter().map(|name| (Definition::Pattern, name, inline)));
            nodes.extend(c.children().into_iter().flatten().rev().map(|child| (child.as_ref(), false)));
        }
        names.into_iter().any(|name| self.definition_loses_paint(name, depth + 1))
    }

    /// Whether the definition draws paint the plate leaves out at `depth` and the inline depth in `name`.
    fn definition_loses_paint(&self, name: DefinitionUse, depth: usize) -> bool {
        let key = (name, depth);
        if let Some(&known) = self.known.borrow().get(&key) {
            return known;
        }
        let name = &key.0;
        if depth > MAX_DRAWN_DEPTH || self.seen.borrow().get(name).is_some_and(|&was| was <= depth) {
            self.stopped.set(self.stopped.get().saturating_add(1));
            return false;
        }
        let stopped = self.stopped.get();
        self.seen.borrow_mut().insert(name.clone(), depth);
        let one = |art: &HashMap<String, Arc<Node>>| art.get(&name.1).cloned().into_iter().collect::<Vec<_>>();
        let art = match name.0 {
            Definition::Symbol => one(&self.symbols),
            Definition::Placed => one(&self.placed),
            Definition::Pattern => self.patterns.get(&name.1).cloned().unwrap_or_default(),
        };
        // On a PostScript plate the tiles of an overprinting pattern, and the files that they place, also lose
        // paint that does not overprint.
        let copies = &self.separator.overprinting_tiles;
        let tiles = match name.0 {
            Definition::Pattern => copies.patterns.values().any(|copy| *copy == name.1),
            Definition::Placed => copies.files.contains(&name.1),
            Definition::Symbol => false,
        };
        let forced = name.0 == Definition::Symbol;
        let marked = |n: &Node| self.separator.mark_inkless_tile_art(self.plate, &mut n.clone(), self.discard_white, &self.defer_stroke);
        let loses = art.iter().any(|n| self.without_lost_paint(n, false, depth, name.2, forced).is_some() || (tiles && marked(n)));
        // An incomplete walk cannot answer for another element.
        if self.stopped.get() == stopped {
            self.known.borrow_mut().insert(key, loses);
        }
        loses
    }
}

/// Gives the objects of a plate that isolate blending ([`Node::isolate`]), and the knockout shapes on it
/// ([`KnockoutShapes`]), copies of the symbols, patterns and placed art they draw, so that the copies
/// keep the paint that has no ink on the plate ([`Separator::clear_inkless_overprints`]) and the art
/// other objects draw doesn't.
struct IsolatedCopies<'m, 'a> {
    masks: &'m mut MaskArt<'a>,
    discard_white: &'m DiscardWhite,
    /// The plate is a spot ink's: the copies blend with the modes the ink takes
    /// ([`tree_blends_on_spot_ink`]), as the art of the document and `files` already does.
    spot_ink: bool,
    /// The plate is a PostScript plate, where only the knockout shapes draw with the copies.
    postscript: bool,
    /// The art of the placed files, by key.
    files: BTreeMap<String, Arc<Node>>,
    /// The key of the copy of each placed file.
    placed: BTreeMap<String, String>,
    /// The name of the copy of each symbol.
    symbols: BTreeMap<String, String>,
    /// The name of the copy of each pattern, and whether all of its paint overprints
    /// ([`overprints_throughout`]).
    patterns: BTreeMap<String, (String, bool)>,
    /// The copies whose own art is still to be visited, each symbol with the name it was copied from,
    /// and each placed file with the key it was copied from and its own.
    pending_placed: Vec<(String, String, Arc<Node>)>,
    pending_symbols: Vec<(String, Symbol)>,
    pending_patterns: Vec<PatternDef>,
}

impl<'m, 'a> IsolatedCopies<'m, 'a> {
    /// Adds the copies after the definitions of `d`, a clone of the document of `masks`, and after
    /// `placed`, the art of the files placed in it ([`MaskBrushes::used_placed_art`]). With
    /// `spot_ink`, the art of both has the modes of [`tree_blends_on_spot_ink`] already.
    fn add(
        d: &mut Document,
        placed: &mut Vec<(String, Arc<Node>)>,
        masks: &'m mut MaskArt<'a>,
        discard_white: &'m DiscardWhite,
        (spot_ink, postscript): (bool, bool),
    ) {
        let mut copies = Self {
            masks,
            discard_white,
            spot_ink,
            postscript,
            files: placed.iter().cloned().collect(),
            placed: BTreeMap::new(),
            symbols: BTreeMap::new(),
            patterns: BTreeMap::new(),
            pending_placed: vec![],
            pending_symbols: vec![],
            pending_patterns: vec![],
        };
        for n in d.layers.iter_mut().chain(d.patterns.iter_mut().flat_map(|p| p.art.iter_mut())) {
            copies.visit(n, Drawn::default());
        }
        for s in &mut d.symbols {
            copies.visit(&mut s.art, Drawn { isolated: false, repainted: true });
        }
        for (_, art) in placed.iter_mut() {
            copies.visit(art, Drawn::default());
        }
        loop {
            if let Some((source, mut symbol)) = copies.pending_symbols.pop() {
                copies.visit(&mut symbol.art, Drawn { isolated: true, repainted: true });
                copy_symbol_metadata(copies.masks.doc, d, &source, &symbol.name);
                d.symbols.push(symbol);
            } else if let Some(mut tile) = copies.pending_patterns.pop() {
                for n in &mut tile.art {
                    copies.visit(n, Drawn { isolated: true, repainted: false });
                }
                d.patterns.push(tile);
            } else if let Some((source, key, mut art)) = copies.pending_placed.pop() {
                copies.visit(&mut art, Drawn { isolated: true, repainted: false });
                d.copy_placed_art(&source, &key, art.clone());
                placed.push((key, art));
            } else {
                break;
            }
        }
        keep_unsliced_copies(copies.masks.doc, d, &copies.symbols);
    }

    /// Points `n`, in an object drawn as `within`, and its members at the copies where they isolate.
    fn visit(&mut self, n: &mut Arc<Node>, within: Drawn) {
        let n = Arc::make_mut(n);
        let drawn = within.member(n, self.postscript);
        if drawn.isolated {
            self.point_at_copies(n, drawn.repainted);
        }
        let repeat = matches!(n.kind, NodeKind::Repeat(_)).then_some(self.masks.doc);
        for c in n.children_mut().into_iter().flatten() {
            keep_template_name(c, repeat, |c| self.visit(c, drawn));
        }
    }

    fn point_at_copies(&mut self, n: &mut Node, repainted: bool) {
        match &mut n.kind {
            NodeKind::SymbolInstance { symbol, .. } => self.symbol(symbol),
            NodeKind::PlacedDocument(p) => self.placed(&mut p.key),
            NodeKind::Text(text) => {
                for inline in text.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
                    self.symbol(&mut inline.symbol);
                }
            }
            _ => {}
        }
        // The fill of an instance recolors the art of its symbol and is not drawn itself.
        let keeps_paint = !repainted && !matches!(n.kind, NodeKind::SymbolInstance { .. });
        let frame = match &mut n.kind {
            NodeKind::Text(text) => text.type_path_paint.as_deref_mut(),
            _ => None,
        };
        for row in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|a| &mut a.items)) {
            // A renderer that draws the tile by itself finds no art below its Darken. With Darken on
            // the row, the tile leaves the inks of the group's other art there too. Effects and brush
            // art can have paint of their own.
            if self.pattern(row.paint_mut()) && keeps_paint && row.blend() == BlendMode::Normal && row.effects().is_empty() {
                match row {
                    AppearanceItem::Fill(l) => l.blend = BlendMode::Darken,
                    AppearanceItem::Stroke(l) if l.brush.is_none() => l.blend = BlendMode::Darken,
                    AppearanceItem::Stroke(_) => {}
                }
            }
        }
        for paint in vectorcraft_doc::swatches::node_paints_mut(n) {
            self.pattern(paint);
        }
        if let Some(extras) = n.extras_if_any() {
            for paint in extras.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten() {
                self.pattern(paint);
            }
        }
    }

    /// Points `name` at the copy of the symbol. It stays when the document has no such symbol or no
    /// IDs left for the copy. The symbol shown in its place without 9-slice guides
    /// ([`Document::unsliced_copy`]) gets a copy too.
    fn symbol(&mut self, name: &mut String) {
        if let Some(copy) = self.symbols.get(name.as_str()) {
            name.clone_from(copy);
        } else if let Some(source) = self.masks.symbol_defs.get(name.as_str()) {
            let mut symbol = (*source).clone();
            if self.masks.number_copy(std::slice::from_mut(&mut symbol.art)) {
                if self.spot_ink {
                    tree_blends_on_spot_ink(Arc::make_mut(&mut symbol.art));
                }
                symbol.name = self.masks.private_name(name, "isolated");
                let source = std::mem::replace(name, symbol.name.clone());
                self.symbols.insert(source.clone(), symbol.name.clone());
                let unsliced = self.masks.doc.unsliced_copy(&source).map(str::to_owned);
                self.pending_symbols.push((source, symbol));
                if let Some(mut unsliced) = unsliced {
                    self.symbol(&mut unsliced);
                }
            }
        }
    }

    /// Points `key` at the copy of the placed file, keeping its node IDs for random effects.
    fn placed(&mut self, key: &mut String) {
        if let Some(copy) = self.placed.get(key.as_str()) {
            key.clone_from(copy);
        } else if let Some(art) = self.files.get(key.as_str()) {
            let copy = self.masks.private_name(key, "isolated");
            let source = std::mem::replace(key, copy.clone());
            self.placed.insert(source.clone(), copy.clone());
            self.pending_placed.push((source, copy, art.clone()));
        }
    }

    /// Points `paint` at the copy of its pattern, as [`Self::symbol`] does, and returns whether all of
    /// the pattern's paint overprints. `false` for a paint that is no pattern or is a copy already.
    fn pattern(&mut self, paint: &mut Paint) -> bool {
        let Paint::Pattern { pattern, .. } = paint else { return false };
        if let Some((copy, overprints)) = self.patterns.get(pattern.as_str()) {
            pattern.clone_from(copy);
            return *overprints;
        }
        let Some(source) = self.masks.pattern_defs.get(pattern.as_str()) else { return false };
        let mut tile = (*source).clone();
        if !self.masks.number_copy(&mut tile.art) {
            return false;
        }
        if self.spot_ink {
            for n in tile.color_roots_mut() {
                tree_blends_on_spot_ink(Arc::make_mut(n));
            }
        }
        tile.name = self.masks.private_name(pattern, "isolated");
        let overprints = tile.art.iter().all(|n| overprints_throughout(n, self.discard_white));
        let source = std::mem::replace(pattern, tile.name.clone());
        self.patterns.insert(source, (tile.name.clone(), overprints));
        self.pending_patterns.push(tile);
        overprints
    }
}

/// Whether all the paint of `n`, art of a pattern, overprints the art below the pattern. `false` when
/// that takes more than the fills and strokes of paths to tell.
fn overprints_throughout(n: &Node, discard_white: &DiscardWhite) -> bool {
    if !n.visible {
        return true;
    }
    let members = match &n.kind {
        // The members of a compound path are painted as one, with the compound's rows.
        NodeKind::Path { .. } | NodeKind::Compound { .. } => &[][..],
        NodeKind::Group { children, .. } => children.as_slice(),
        _ => return false,
    };
    let overprints = |row: &AppearanceItem| {
        let brushed = matches!(row, AppearanceItem::Stroke(st) if st.brush.is_some());
        let plain = !brushed && !matches!(row.paint(), Paint::Pattern { .. }) && row.effects().is_empty() && row.blend() == BlendMode::Normal;
        plain && row.overprint() && !discard_white.discards(row.paint())
    };
    // Paint in a group of its own finds no art below the group.
    let grouped = n.isolate || n.opacity < 1.0 || n.extras().mask.is_some() || !n.appearance.effects.is_empty();
    !grouped
        && n.blend == BlendMode::Normal
        && n.appearance.items.iter().filter(|row| row.visible() && !row.paint().is_none()).all(overprints)
        && members.iter().all(|c| overprints_throughout(c, discard_white))
}

/// Separates colours into inks as the job's colour options say.
pub(super) struct Separator<'a> {
    pub doc: &'a Document,
    colors: Arc<PlateColors>,
    document_cms: Arc<Cms>,
    spots: BTreeSet<String>,
    mask_brushes: std::cell::OnceCell<MaskBrushes>,
    brush_swatches: std::cell::OnceCell<Arc<Document>>,
    cmyk_images: CmykImages,
    /// The warning for a CMYK image that prints on a plate and whose profile can't be used
    /// ([`CmykImages::read`]).
    pub image_warning: std::cell::Cell<Option<&'static str>>,
    /// The plates are written as PostScript, which has no blending modes.
    postscript: bool,
    /// The copies of patterns that only overprinting fills and strokes use, and of the placed files in
    /// their tiles and in the art of overprinting brushes, on PostScript plates ([`super::tiles::overprinting_tiles`]).
    pub(super) overprinting_tiles: Arc<super::tiles::OverprintingTiles>,
}

/// Finds the colorized images that separations hide on every plate they print.
pub struct InklessImages<'a> {
    separator: Separator<'a>,
    discard_white: DiscardWhite,
    inks: Vec<String>,
    /// With Overprint Black on, the swatches whose colors it doesn't take for black.
    overprint_black_spots: Option<Vec<String>>,
    brushes: BrushLookup,
    /// The images that are a symbol's art or an object of a pattern's tile by themselves: the
    /// writer draws those hidden too.
    drawn_hidden: HashSet<*const Node>,
    /// The images inside an object that isolates blending, which cover the art below it. None on
    /// PostScript plates, which have no transparency groups.
    isolated: HashSet<*const Node>,
}

impl<'a> InklessImages<'a> {
    /// `postscript`: the plates are written as PostScript.
    pub fn new(doc: &'a Document, set: &PrintSettings, postscript: bool) -> Self {
        let separator = Separator::new(doc, set, postscript);
        let discard_white = DiscardWhite::printing(doc, |n| !separator.colors.converts(n));
        let inks = print_inks(doc, set).0.into_iter().filter(|ink| ink.print).map(|ink| ink.name).collect();
        let overprint_black_spots = (set.output.mode == OutputMode::Separations && set.output.overprint_black).then(|| overprint_black_spots(doc));
        let roots = doc.symbols.iter().map(|s| &s.art).chain(doc.patterns.iter().flat_map(|p| &p.art));
        let drawn_hidden = roots.filter(|n| is_colorized_image(n)).map(Arc::as_ptr).collect();
        let isolated = if postscript { HashSet::new() } else { IsolatedArt::of(doc).images };
        Self { separator, discard_white, inks, overprint_black_spots, brushes: BrushLookup::default(), drawn_hidden, isolated }
    }

    /// Whether image `n` of the document overprints as a whole, puts down none of the inks that
    /// print, is not drawn hidden and, in a PDF, is not inside an object that isolates blending.
    pub fn omits(&self, n: &Node) -> bool {
        if [&self.drawn_hidden, &self.isolated].iter().any(|kept| kept.contains(&std::ptr::from_ref(n))) {
            return false;
        }
        let mut overprinted;
        let n = if let Some(spots) = &self.overprint_black_spots
            && is_colorized_image(n)
        {
            overprinted = n.clone();
            OverprintBlack::default().apply(&mut overprinted, spots);
            &overprinted
        } else {
            n
        };
        let defer_stroke = |st: &StrokeLayer| self.brushes.stroke(self.separator.doc, st).is_some();
        image_overprints_whole(n, &self.discard_white, &self.separator.doc.images)
            && self.inks.iter().all(|ink| self.separator.inkless_image(ink, n, &defer_stroke))
    }
}

impl<'a> Separator<'a> {
    pub fn new(doc: &'a Document, set: &PrintSettings, postscript: bool) -> Self {
        let (document_cms, _) = crate::output::document_cms(doc);
        let colors = PlateColors {
            cms: separation_cms(document_cms.clone(), set),
            intent: set.color.intent,
            preserve_numbers: set.color.preserve_numbers,
            spots_to_process: set.output.spots_to_process,
            converted: ink_options(set).into_iter().filter(|(_, o)| o.convert_to_process).map(|(name, _)| name.to_owned()).collect(),
            separated: Mutex::default(),
        };
        let spots = plates(doc).into_iter().filter(|p| p.spot && !colors.converts(&p.name)).map(|p| p.name).collect();
        let separator = Self::with_colors(doc, Arc::new(colors), postscript);
        Self { document_cms, spots, ..separator }
    }

    fn with_colors(doc: &'a Document, colors: Arc<PlateColors>, postscript: bool) -> Self {
        let cmyk_images = CmykImages::new(colors.cms.clone(), colors.intent, !colors.preserve_numbers);
        Self {
            doc,
            document_cms: colors.cms.clone(),
            spots: BTreeSet::new(),
            colors,
            mask_brushes: Default::default(),
            brush_swatches: Default::default(),
            cmyk_images,
            image_warning: Default::default(),
            postscript,
            overprinting_tiles: Default::default(),
        }
    }

    pub(super) fn node(&self, plate: &str, n: &mut Node) {
        self.colors.node(self.doc, plate, n);
    }

    /// Convert brush pieces after baking their effects in their source colors. Hide any remaining
    /// color adjustments on the converted art so they cannot change the plate's ink.
    fn brush_plate(&self, plate: &str, discard_white: DiscardWhite, symbols: BTreeMap<String, Arc<Node>>) -> vectorcraft_doc::BrushPlate {
        let colors = self.colors.clone();
        let swatches = self.brush_swatches.get_or_init(|| Arc::new(swatch_document(self.doc))).clone();
        let plate = plate.to_owned();
        let spot = spot_plate(&plate);
        let made = if self.postscript {
            let policy = discard_white.clone();
            let tiles = self.overprinting_tiles.clone();
            vectorcraft_doc::BrushPlate::postscript(
                move |piece| {
                    super::tiles::use_copies(piece, &tiles.patterns);
                    let separator = Separator::with_colors(&swatches, colors.clone(), true);
                    separator.clear_inkless_overprints(&plate, piece, &policy, &|_| false, false, false);
                    separator.node(&plate, piece);
                    vectorcraft_effects::hide_adjustments(piece);
                },
                discard_white,
                symbols,
            )
            .with_overprinting_files(self.overprinting_tiles.stamps.clone())
        } else {
            vectorcraft_doc::BrushPlate::with_source_symbols(
                move |piece| {
                    colors.node(&swatches, &plate, piece);
                    vectorcraft_effects::hide_adjustments(piece);
                },
                Some(discard_white),
                symbols,
            )
        };
        made.on_spot_ink(spot)
    }

    /// Whether paint `p` puts none of ink `plate` down: a solid color, a gradient whose every stop
    /// does, or a freeform gradient with color points whose every point does (points carry no
    /// swatch link). Any ink above zero puts ink down, except on PostScript plates for a color that
    /// counts as 100% black ([`vectorcraft_doc::overprint::is_black_ink`], as
    /// [`vectorcraft_doc::overprint::OverprintBlack::default`] judges it) and is not linked to a
    /// spot swatch or to Registration: up to the half a percent of another ink such a black may
    /// carry counts as none. A link to a swatch the document lacks separates as the color's own
    /// values, so such a black counts as unlinked.
    fn no_ink(&self, plate: &str, p: &Paint) -> bool {
        match p {
            Paint::Solid { color, swatch, tint } => {
                self.none(color, self.process(swatch.as_deref()), self.colors.ink(self.doc, plate, color, swatch.as_deref().map(|s| (s, *tint))))
            }
            Paint::Gradient(g) => match g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
                Some(f) => f.points.iter().all(|pt| self.point_none(plate, &pt.color)),
                None => !g.gradient.stops.is_empty() && g.gradient.stops.iter().all(|s| self.stop_none(plate, s)),
            },
            _ => false,
        }
    }

    /// Whether a color linked to swatch `swatch` separates as process inks: no link, or a link
    /// to a process swatch or to one the document lacks, other than Registration.
    fn process(&self, swatch: Option<&str>) -> bool {
        swatch.is_none_or(|n| n != REGISTRATION && self.doc.swatch(n).is_none_or(|w| !w.spot))
    }

    /// Whether `ink` of color `c` (separating as process inks when `process` is true) counts as
    /// none, as [`Self::no_ink`] says.
    fn none(&self, c: &Color, process: bool, ink: f32) -> bool {
        ink <= 0.0 || (self.postscript && process && ink <= 0.005 && is_black_ink(c, 1.0, false))
    }

    /// Whether gradient stop `s` puts none of ink `plate` down, as [`Self::no_ink`] says.
    fn stop_none(&self, plate: &str, s: &GradientStop) -> bool {
        let ink = self.colors.stop_ink(self.doc, plate, &s.color, s.swatch.as_deref().map(|n| (n, s.tint)), s.plates);
        self.none(&s.color, s.plates.is_none() && self.process(s.swatch.as_deref()), ink)
    }

    /// Whether a freeform gradient's point of color `c` puts none of ink `plate` down, as
    /// [`Self::no_ink`] says.
    fn point_none(&self, plate: &str, c: &Color) -> bool {
        self.none(c, true, self.colors.ink(self.doc, plate, c, None))
    }

    /// On a PostScript plate, make paper white the stops and points of overprinting gradient `p`
    /// that put none of ink `plate` down while others do ([`Self::no_ink`]'s rule for each): the
    /// writer leaves the plate below as it is where the gradient is paper white. Returns whether there
    /// are any.
    fn clear_inkless_stops(&self, plate: &str, p: &mut Paint) -> bool {
        let Paint::Gradient(g) = p else { return false };
        if !self.postscript {
            return false;
        }
        let paper = Color::Gray { k: 0.0 };
        let mut cleared = false;
        match g.freeform.as_mut().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
            Some(f) => {
                for pt in f.points.iter_mut().filter(|pt| self.point_none(plate, &pt.color)) {
                    pt.color = paper;
                    cleared = true;
                }
            }
            None => {
                for s in g.gradient.stops.iter_mut().filter(|s| self.stop_none(plate, s)) {
                    *s = GradientStop { color: paper, swatch: None, tint: 1.0, plates: None, ..s.clone() };
                    cleared = true;
                }
            }
        }
        cleared
    }

    /// Whether an image overprinting as a whole has no ink in its color or drawing rows on this plate.
    fn inkless_image(&self, plate: &str, n: &Node, defer_stroke: &impl Fn(&StrokeLayer) -> bool) -> bool {
        n.extras().colorize.as_deref().is_some_and(|p| self.no_ink(plate, p))
            && n.appearance
                .items
                .iter()
                .filter(|i| image_row_draws(i))
                .all(|i| !matches!(i, AppearanceItem::Stroke(st) if defer_stroke(st)) && self.no_ink(plate, i.paint()))
    }

    /// Overprinting fills and strokes of `a`'s subtree with a Normal blending mode, and
    /// overprinting character fills and strokes, that put none of ink `plate` down leave its plate
    /// as it is: they are drawn as nothing on it. Paper white ones that `discard_white` knocks out
    /// ([`DiscardWhite::discards`]) stop overprinting instead, and knock out the ink below them on
    /// the plate as in composite output. A writer without blending modes (PostScript) then keeps the ink below them,
    /// where it would draw their Darken as a knockout. One that puts any ink down is drawn, and on
    /// a PostScript plate its ink replaces the ink below, as a nonzero component of an overprinting
    /// color replaces the backdrop's with overprint mode 1 (ISO 32000-1, 11.7.4.2). On a
    /// PostScript plate, the stops and points of such a gradient that put none of the ink down
    /// become paper white ([`Self::clear_inkless_stops`]), which the writer leaves out there. A
    /// colorized image that overprints as a whole ([`image_overprints_whole`]) and whose color puts
    /// none of the ink down is hidden on the plate once none of its rows draws there; while a row
    /// draws, the PostScript writer leaves out the image's paper-white pixels and draws the row.
    /// A colorized image that does not overprint as a whole, or whose pixels don't take its color
    /// ([`refuses_colorize`]) and so print as they are, knocks out on the plate. `tile`: `n` is art of
    /// a pattern, where [`vectorcraft_doc::PatternDef::stand_in_paint`] takes an overprinting row
    /// without a paint for one cleared here, so a row that has none of its own stops overprinting.
    /// It keeps its setting elsewhere: a symbol instance or a blend can give it a paint. `isolated`:
    /// `n` is drawn inside an object that isolates blending. On a PDF plate such an object is an
    /// isolated group, so the paint inside it that puts none of the ink down keeps its place there:
    /// its Darken leaves the inks of the group's other art and covers the art below the group. An
    /// image that overprints as a whole does so with the art below it, also when it isolates. The
    /// knockout shape of an object keeps its paint on every plate ([`keeps_inkless_paint`]). Returns
    /// whether visible paint was left out: `n` then covers less of the plate than it does of the page.
    fn clear_inkless_overprints(
        &self,
        plate: &str,
        n: &mut Node,
        discard_white: &DiscardWhite,
        defer_stroke: &impl Fn(&StrokeLayer) -> bool,
        tile: bool,
        isolated: bool,
    ) -> bool {
        let shows = n.visible;
        let whole = image_overprints_whole(n, discard_white, &self.doc.images);
        let inside = isolated || keeps_inkless_paint(n, self.postscript);
        let covers = if whole { isolated } else { inside };
        let inkless = |overprint: bool, p: &Paint| !covers && overprint && !p.is_none() && !discard_white.discards(p) && self.no_ink(plate, p);
        if n.colorize_overprints() && !whole {
            n.extras_mut().colorize_overprint = false;
        }
        let image = whole && !isolated && self.inkless_image(plate, n, defer_stroke);
        let mut left_out = image;
        let frame = match &mut n.kind {
            NodeKind::Text(text) => text.type_path_paint.as_deref_mut(),
            _ => None,
        };
        for it in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|appearance| &mut appearance.items)) {
            if tile && it.paint().is_none() {
                *it.overprint_mut() = false;
            }
            // Symbol overrides and live blends can change the brush's source ink before it draws.
            if let AppearanceItem::Stroke(st) = it
                && st.overprint
                && defer_stroke(st)
            {
                // A PostScript plate leaves out the art of the brush that has no ink as it is made.
                left_out |= self.postscript && st.visible && inkless(true, &st.paint);
                continue;
            }
            if it.overprint() && discard_white.discards(it.paint()) {
                *it.overprint_mut() = false;
            }
            let normal = match it {
                AppearanceItem::Fill(l) => l.blend == BlendMode::Normal,
                AppearanceItem::Stroke(l) => l.blend == BlendMode::Normal,
            };
            if normal && inkless(it.overprint(), it.paint()) {
                // In a pattern, a gradient that shows on no plate isn't counted on this one either.
                if tile && matches!(it.paint(), Paint::Gradient(g) if !vectorcraft_doc::coverage::gradient_has_positive_opacity(g)) {
                    *it.overprint_mut() = false;
                }
                *it.paint_mut() = Paint::None;
                left_out |= it.visible();
            } else if normal && it.overprint() {
                left_out |= self.clear_inkless_stops(plate, it.paint_mut()) && it.visible();
            }
        }
        if image {
            n.visible = false;
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for r in &mut t.runs {
                r.style.overprint_fill &= !discard_white.discards(&r.style.fill);
                r.style.overprint_stroke &= !discard_white.discards(&r.style.stroke);
                if inkless(r.style.overprint_fill, &r.style.fill) {
                    r.style.fill = Paint::None;
                    left_out = true;
                } else if r.style.overprint_fill {
                    left_out |= self.clear_inkless_stops(plate, &mut r.style.fill);
                }
                if inkless(r.style.overprint_stroke, &r.style.stroke) {
                    r.style.stroke = Paint::None;
                    left_out = true;
                } else if r.style.overprint_stroke {
                    left_out |= self.clear_inkless_stops(plate, &mut r.style.stroke);
                }
            }
        }
        let tile = tile && !matches!(n.kind, NodeKind::Blend { .. });
        for c in n.children_mut().into_iter().flatten() {
            left_out |= self.clear_inkless_overprints(plate, Arc::make_mut(c), discard_white, defer_stroke, tile, inside);
        }
        left_out && shows
    }

    /// Mark to overprint the solid fills, strokes and characters of `n`, art in the tiles of an
    /// overprinting pattern on a PostScript plate, that put none of ink `plate` down
    /// ([`Self::no_ink`]) and that `discard_white` doesn't knock out. They become paper white, and
    /// one marked so is cut out of the tile, not painted. So is a gradient mesh none of whose points
    /// has the ink. The parts of gradients without the ink
    /// become paper white, which the writer leaves out in these tiles. A stroke whose art a brush makes
    /// (`defer_stroke`) isn't marked: the writer overprints its art only where it leaves the art of the
    /// tiles out, so that it covers the art below it where the tiles knock out or are flattened.
    /// Returns whether it marked or cleared any.
    fn mark_inkless_tile_art(&self, plate: &str, n: &mut Node, discard_white: &DiscardWhite, defer_stroke: &impl Fn(&StrokeLayer) -> bool) -> bool {
        // Exactly paper white: a black can carry a trace of another ink that counts as none.
        let paper = || Paint::solid(Color::Gray { k: 0.0 });
        let leaves = |p: &Paint| matches!(p, Paint::Solid { .. }) && !discard_white.discards(p) && self.no_ink(plate, p);
        let marked = Cell::new(false);
        let mark = |p: &mut Paint, overprint: &mut bool| {
            if leaves(p) {
                (*p, *overprint) = (paper(), true);
                marked.set(true);
            }
            if self.clear_inkless_stops(plate, p) {
                marked.set(true);
            }
        };
        // An opaque mesh covers the plates of all its points' inks, and is cut out of the others.
        let outline = match &n.kind {
            NodeKind::Mesh(m) if m.is_valid() => m.points.iter().all(|p| p.opacity >= 1.0 && leaves(&p.paint())).then(|| m.outline()),
            _ => None,
        };
        if let Some(outline) = outline {
            let mut look = Appearance::basic(paper(), Paint::None, 0.0);
            look.items.iter_mut().for_each(|i| *i.overprint_mut() = true);
            look.effects = std::mem::take(&mut n.appearance.effects);
            n.kind = Node::path(n.id, outline, Appearance::default()).kind;
            n.appearance = look.into();
            return n.visible;
        }
        let frame = match &mut n.kind {
            NodeKind::Text(t) => {
                for r in &mut t.runs {
                    mark(&mut r.style.fill, &mut r.style.overprint_fill);
                    mark(&mut r.style.stroke, &mut r.style.overprint_stroke);
                }
                t.type_path_paint.as_deref_mut()
            }
            _ => None,
        };
        for it in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|appearance| &mut appearance.items)) {
            match it {
                AppearanceItem::Stroke(st) if defer_stroke(st) => {}
                AppearanceItem::Stroke(st) if st.blend == BlendMode::Normal => mark(&mut st.paint, &mut st.overprint),
                AppearanceItem::Fill(fl) if fl.blend == BlendMode::Normal => mark(&mut fl.paint, &mut fl.overprint),
                _ => {}
            }
        }
        let mut marked = marked.get();
        for c in n.children_mut().into_iter().flatten() {
            marked |= self.mark_inkless_tile_art(plate, Arc::make_mut(c), discard_white, defer_stroke);
        }
        marked && n.visible
    }

    /// Whether a spot plate of PSD image `blob` prints in the process inks of its swatch's color.
    fn mixes_swatches(&self, blob: &ImageBlob) -> bool {
        let color = |name: &str| self.doc.swatch(name).and_then(|w| w.paint.color());
        blob.spot_plates().iter().any(|(name, _)| !self.spots.contains(name) && color(name).is_some())
    }

    /// Process components of PSDs for a CMYK print destination, mixed and converted once
    /// per image. An image whose profile can't be used has its inks in the document's CMYK space.
    /// The named ink planes are still extracted directly when their plates are drawn.
    pub fn psd_process_images<'ink>(&self, print_inks: impl IntoIterator<Item = &'ink str>) -> Result<ProcessImages<'_>, cancel::Cancelled> {
        let mut requested = [false; 4];
        for name in print_inks {
            if let Some(i) = PROCESS_PLATES.iter().position(|process| *process == name) {
                requested[i] = true;
            }
        }
        let mut result = BTreeMap::new();
        if self.colors.preserve_numbers || !requested.contains(&true) {
            return Ok(result);
        }
        let intent = self.colors.intent;
        let own = |name: &str| self.spots.contains(name);
        let mut profiles = HashMap::new();
        for (key, blob) in &self.doc.images {
            cancel::check()?;
            if !blob.is_psd_separated() {
                continue;
            }
            // Without a CMYK printer profile the destination is the document itself. Only
            // a file with its own profile could need conversion in that case.
            let icc = blob.cmyk_icc_profile();
            if icc.is_none() && Arc::ptr_eq(&self.colors.cms, &self.document_cms) {
                continue;
            }
            let separated = match blob.separated_cancellable() {
                Err(PlatesStopped::Cancelled) => return Err(cancel::Cancelled),
                // Each plate reads the image again, and is refused when it draws it without memory.
                Err(PlatesStopped::TooLarge) | Ok(None) => continue,
                Ok(Some(separated)) => separated,
            };
            // An older tagged image lacks equivalents in the embedded space.
            if icc.is_some() && !separated.has_psd_equivalents() {
                continue;
            }
            let mixes = self.mixes_swatches(blob);
            let digest = icc.as_ref().map(|icc| <[u8; 32]>::from(Sha256::digest(icc)));
            let (embedded, unused, transform) = profiles.entry((digest, mixes)).or_insert_with(|| {
                let own = icc.as_deref().filter(|bytes| !self.document_cms.has_cmyk_icc(bytes));
                let embedded = own.and_then(|bytes| self.image_space(bytes, mixes));
                let unused = own.is_some() && embedded.is_none();
                let source = embedded.as_ref().unwrap_or(&self.document_cms);
                let dest = &self.colors.cms;
                let same = match icc.as_deref().filter(|_| !unused) {
                    Some(bytes) => dest.has_cmyk_icc(bytes),
                    None => Arc::ptr_eq(dest, &self.document_cms),
                };
                let transform = (!same).then(|| CmykLut::build(|[c, m, y, k]| source.inks_in(dest, &Color::cmyk(c, m, y, k), intent)));
                (embedded, unused, transform)
            });
            let equivalent = |p: &InkPlate| self.psd_equivalent(&separated, p, embedded.as_ref(), *unused);
            let mut samples = separated.process_inks(&own, &equivalent).data;
            if let Some(transform) = transform {
                for pixel in samples.as_chunks_mut::<4>().0 {
                    // Untouched paper in a spot-only image must not print a process screen.
                    if *pixel != [0; 4] {
                        *pixel = transform.apply8(*pixel);
                    }
                }
            }
            let images = std::array::from_fn(|i| {
                if !requested[i] {
                    return None;
                }
                separated.coverage_png(samples.as_chunks::<4>().0.iter().map(|pixel| pixel[i]).collect())
            });
            result.insert(key.as_str(), images);
        }
        Ok(result)
    }

    /// The CMYK space `icc` that a PSD image with spot plates embeds. `None` when its inks can't be read
    /// in it or, with `mixes` ([`Self::mixes_swatches`]), no color separates into it.
    fn image_space(&self, icc: &[u8], mixes: bool) -> Option<Cms> {
        let own = self.document_cms.with_cmyk_icc(icc).ok()?;
        (!mixes || own.separating_intent(self.colors.intent).is_some()).then_some(own)
    }

    fn psd_equivalent(&self, plates: &Separated, p: &InkPlate, embedded: Option<&Cms>, unused: bool) -> [f32; 4] {
        let swatch = self.doc.swatch(&p.name).and_then(|w| Some(self.doc.linked_color(w.paint.color()?, w.spot)));
        match (embedded, swatch) {
            (Some(space), Some(color)) => {
                let intent = space.separating_intent(self.colors.intent).unwrap_or(self.colors.intent);
                self.document_cms.inks_in(space, &color, intent)
            }
            (None, Some(color)) => self.document_cms.to_cmyk(&color, self.colors.intent),
            (_, None) if unused => p.cmyk,
            (_, None) => plates.psd_equivalent(&p.name).unwrap_or(p.cmyk),
        }
    }

    /// The document as plate `plate`: art, symbols, pattern tiles and images in the grey of the
    /// ink's coverage. Opacity masks keep their source pixels. Overprinting fills and strokes
    /// darken so the underlying plate shows through where they have none of this ink. On a
    /// PostScript plate they keep their overprint setting and blending mode: those with none of
    /// this ink are cleared already. On a spot ink's plate, art blends with the modes the ink takes
    /// ([`BlendMode::on_spot_ink`]).
    pub fn plate(&self, plate: &str) -> Document {
        let process_images = cancel::quiet(|| self.psd_process_images([plate])).unwrap_or_default();
        let own_plates = |_: &Document, _: &str, blob: &ImageBlob| Ok::<_, std::convert::Infallible>(blob.separated());
        let Ok(document) = self.plate_inner(plate, &process_images, own_plates, |_, _| Ok(true));
        document
    }

    /// Print planning stops between native plane reads and returns no partial document. It is
    /// refused when there isn't enough memory for the own plates or the ink amounts of an image that
    /// it draws ([`DrawnArt`]). `process_images`: those of [`Self::psd_process_images`] for the
    /// inks of the job.
    pub fn plate_cancellable(&self, plate: &str, process_images: &ProcessImages<'_>) -> Result<Document, PdfError> {
        cancel::check().map_err(|_| PdfError::Cancelled)?;
        // Both callbacks get the same art for every image of the plate.
        let drawn = std::cell::OnceCell::new();
        let no_memory = |art: &Document, key: &str| {
            let draws = drawn.get_or_init(|| DrawnArt::of(art, self.doc)).images.contains(key);
            if draws { Err(PdfError::NoPlateMemory) } else { Ok(false) }
        };
        let own_plates = |art: &Document, key: &str, blob: &ImageBlob| match blob.separated_cancellable() {
            Err(PlatesStopped::Cancelled) => Err(PdfError::Cancelled),
            Err(PlatesStopped::TooLarge) => no_memory(art, key).map(|_| None),
            Ok(plates) => Ok(plates),
        };
        let document = self.plate_inner(plate, process_images, own_plates, no_memory)?;
        cancel::check().map_err(|_| PdfError::Cancelled)?;
        Ok(document)
    }

    /// What separated image `blob`, which holds the plates `s`, prints on plate `plate`: its plate of
    /// that ink, with the equivalents of the spot plates that the job doesn't print as spot inks
    /// mixed onto a process plate. A spot plate printing as process prints as the document's swatch of
    /// its ink does, when there is one; else as the process equivalent its file gives.
    fn own_plate(&self, plate: &str, blob: &ImageBlob, s: &Separated) -> Option<ImageBlob> {
        let own = |name: &str| self.spots.contains(name);
        let document_space_psd = blob.is_psd_separated() && blob.cmyk_icc_profile().is_none();
        let own_profile = Some(s)
            .filter(|s| PROCESS_PLATES.contains(&plate) && s.has_psd_equivalents())
            .and_then(|_| blob.cmyk_icc_profile())
            .filter(|icc| !self.document_cms.has_cmyk_icc(icc));
        let embedded = own_profile.as_deref().and_then(|icc| self.image_space(icc, self.mixes_swatches(blob)));
        let unused = own_profile.is_some() && embedded.is_none();
        let equivalent = |p: &InkPlate| {
            if s.has_psd_equivalents() || document_space_psd {
                return self.psd_equivalent(s, p, embedded.as_ref(), unused);
            }
            let swatch = self.doc.swatch(&p.name).and_then(|w| Some(self.doc.linked_color(w.paint.color()?, w.spot)));
            swatch.map_or_else(
                || s.psd_equivalent(&p.name).unwrap_or(p.cmyk),
                |color| PROCESS_PLATES.map(|q| self.colors.ink(self.doc, q, &color, None)),
            )
        };
        s.plate_png(plate, &own, &equivalent)
    }

    /// [`Self::plate`], with the process components `process_images` of the images that
    /// [`Self::psd_process_images`] converts, `own_plates` reading the plates another image holds
    /// itself, and `no_memory` called for an image whose ink amounts there isn't enough memory for: the
    /// image is separated from its RGB pixels when it returns `true` and stays as it is when it returns
    /// `false`. Both callbacks get the plate's art, in which the opacity masks and colorized images of
    /// the layers, symbols and patterns already use copies of their images under other keys, and the
    /// key the image is stored as. The first error of either ends the plate.
    fn plate_inner<E>(
        &self,
        plate: &str,
        process_images: &ProcessImages<'_>,
        own_plates: impl Fn(&Document, &str, &ImageBlob) -> Result<Option<Arc<Separated>>, E>,
        no_memory: impl Fn(&Document, &str) -> Result<bool, E>,
    ) -> Result<Document, E> {
        let mask_brushes = self.mask_brushes.get_or_init(|| MaskBrushes::new(self.doc));
        let source = self.doc;
        let mut d = source.clone();
        let discard_white = DiscardWhite::printing(source, |n| !self.colors.converts(n));
        let mut colorized = BTreeMap::new();
        // A file that prints nowhere keeps its own art, which every plate shares.
        let mut placed = mask_brushes.used_placed_art(source);
        // The art of a brush names the copies of patterns and files once it is made, so those files aren't
        // found as used, nor are the ones that only the tiles of such patterns show.
        let found: BTreeSet<String> = placed.iter().map(|(key, _)| key.clone()).collect();
        let stamps: BTreeSet<&String> = self.overprinting_tiles.stamps.values().collect();
        let more = self.overprinting_tiles.files.iter().chain(stamps.iter().copied()).filter(|key| !found.contains(*key));
        placed.extend(more.filter_map(|key| Some((key.clone(), source.placed_art_of(key)?))));
        let mut masks = MaskArt::new(source, mask_brushes, placed.iter().map(|(_, art)| art));
        let brushes = BrushLookup::default();
        let defer_stroke = |st: &StrokeLayer| brushes.stroke(source, st).is_some();
        let effects = mask_brushes.stamps_with_effects(source);
        let keep_stamp_symbols = effects || (mask_brushes.uses_symbols() && (self.postscript || source.setup.discard_white_overprint));
        let mut brush_symbols = BTreeMap::new();
        let spot_ink = spot_plate(plate);
        if spot_ink {
            // Before the isolated copies and the overprints: paint whose mode becomes Normal overprints
            // as any other.
            let definitions = d.symbols.iter_mut().map(|s| &mut s.art).chain(d.patterns.iter_mut().flat_map(|p| p.color_roots_mut()));
            for n in d.layers.iter_mut().chain(definitions).chain(placed.iter_mut().map(|(_, art)| art)) {
                tree_blends_on_spot_ink(Arc::make_mut(n));
            }
            for (_, art) in placed.iter_mut().filter(|(key, _)| stamps.contains(key)) {
                let art = Arc::make_mut(art);
                vectorcraft_brush::mark_brush_overprints(art);
                super::tiles::use_copies(art, &self.overprinting_tiles.patterns);
            }
        }
        let placed_count = placed.len();
        let shapes = KnockoutShapes::add((self, plate), &mut d, &mut placed, &mut masks, &discard_white, &defer_stroke);
        // PostScript plates have no transparency groups.
        if !self.postscript || shapes {
            IsolatedCopies::add(&mut d, &mut placed, &mut masks, &discard_white, (spot_ink, self.postscript));
        }
        // The definitions after those of the source are the copies that isolating objects draw.
        let (symbol_count, pattern_count) = (source.symbols.len(), source.patterns.len());
        let copies: BTreeSet<&str> = self.overprinting_tiles.patterns.values().map(String::as_str).collect();
        let files = &self.overprinting_tiles.files;
        // The symbol the art is of, the art, whether it is of a pattern and whether only overprinting
        // patterns draw it, and whether an object that isolates blending draws it.
        let nodes = d
            .layers
            .iter_mut()
            .map(|n| (None, n, (false, false), false))
            .chain(d.symbols.iter_mut().enumerate().map(|(i, s)| (Some(s.name.as_str()), &mut s.art, (false, false), i >= symbol_count)))
            .chain(d.patterns.iter_mut().enumerate().flat_map(|(i, p)| {
                let (copy, overprints) = (i >= pattern_count, copies.contains(p.name.as_str()));
                p.color_roots_mut().map(move |n| (None, n, (true, overprints), copy))
            }))
            .chain(placed.iter_mut().enumerate().map(|(i, (key, n))| (None, n, (false, files.contains(key)), i >= placed_count)));
        for (symbol, n, (tile, overprinted), inside) in nodes {
            keep_mask_pixels(n, &mut masks);
            if keep_stamp_symbols && let Some(name) = symbol {
                brush_symbols.entry(name.to_owned()).or_insert_with(|| {
                    let mut art = n.clone();
                    keep_colorized_pixels(&mut art, &d.images, &mut colorized, &mut masks.taken);
                    art
                });
            }
            keep_brush_paints(Arc::make_mut(n), false);
            self.colors.mesh_pieces(source, plate, Arc::make_mut(n), &mut None);
            self.clear_inkless_overprints(plate, Arc::make_mut(n), &discard_white, &defer_stroke, tile, inside);
            if overprinted {
                self.mark_inkless_tile_art(plate, Arc::make_mut(n), &discard_white, &defer_stroke);
            }
            if !self.postscript {
                darken_overprints_except(n, &discard_white, &d.images, &defer_stroke);
            }
            self.node(plate, Arc::make_mut(n));
            // A stamp past the limits on what effects make draws this art, in the plate's ink.
            if effects && symbol.is_some() {
                vectorcraft_effects::hide_adjustments(Arc::make_mut(n));
            }
            keep_colorized_pixels(n, &d.images, &mut colorized, &mut masks.taken);
        }
        for (key, art) in &placed {
            d.set_placed_art(key, art.clone());
        }
        let process_index = PROCESS_PLATES.iter().position(|name| *name == plate);
        let mut images = std::mem::take(&mut d.images);
        let mut warned = BTreeMap::new();
        for (key, blob) in &mut images {
            let process = process_index.and_then(|index| process_images.get(key.as_str())?[index].as_ref());
            if let Some(image) = process {
                *blob = image.clone();
                continue;
            }
            // A separated image prints its named plates, or mixes their equivalents onto process.
            if let Some(s) = own_plates(&d, key, blob)? {
                if let Some(gray) = self.own_plate(plate, blob, &s) {
                    *blob = gray;
                }
                continue;
            }
            match self.cmyk_images.read(blob) {
                Ok(Some((inks, warning))) => {
                    warned.extend(warning.map(|w| (key.clone(), w)));
                    if let Some(gray) = plate_image(plate, &inks) {
                        *blob = gray;
                    }
                    continue;
                }
                Ok(None) => {}
                Err(TooLarge) if no_memory(&d, key)? => {}
                Err(TooLarge) => continue,
            }
            let gray = blob.map_rgb(|[r, g, b]| {
                let rgb = |v: u8| v as f32 / 255.0;
                let v = (255.0 * (1.0 - self.colors.ink(self.doc, plate, &Color::rgb(rgb(r), rgb(g), rgb(b)), None))).round() as u8;
                [v; 3]
            });
            if let Some(gray) = gray {
                *blob = gray;
            }
        }
        d.images = images;
        // The images of layers that don't print and those of masks don't warn: no art names them here.
        if !warned.is_empty() {
            let resources = d.symbols.iter().map(|s| &s.art).chain(d.patterns.iter().flat_map(|p| &p.art));
            for n in d.layers.iter().chain(resources).chain(placed.iter().map(|(_, art)| art)) {
                n.walk_art(&mut |n| {
                    if let NodeKind::Image(im) = &n.kind
                        && let Some(w) = warned.get(&im.key)
                    {
                        self.image_warning.set(Some(*w));
                    }
                });
            }
        }
        masks.finish(&mut d, colorized);
        // The separated artwork uses RGB gray values. Masks retain their source colors.
        d.color_mode = ColorMode::Rgb;
        d.brush_plate = Some(self.brush_plate(plate, discard_white, brush_symbols));
        Ok(d)
    }
}

/// Whether colors of `doc` are read in its CMYK profile: those of a CMYK document, and in an RGB one the
/// CMYK colors and images of the art that an output of the layers `written` holds. An image that shows
/// through the CMYK profile it embeds counts only when that profile can't be used.
pub(crate) fn reads_cmyk_profile(doc: &Document, written: WrittenLayers) -> bool {
    let mut reads = doc.color_mode == ColorMode::Cmyk;
    if !reads {
        let mut image_profiles = HashMap::new();
        DrawnArt::visit(doc, doc, written, |part| reads = reads || in_document_inks(doc, part, &mut image_profiles));
    }
    reads
}

/// Whether `part`, which is art of `doc`, has a CMYK color or shows inks in the CMYK profile of `doc`.
fn in_document_inks(doc: &Document, part: ArtPart<'_>, image_profiles: &mut HashMap<*const Vec<u8>, bool>) -> bool {
    let ink = |color: &Color| matches!(color, Color::Cmyk { .. });
    let usable = |icc: Vec<u8>| cms::IccProfile::from_bytes(None, &icc).is_ok_and(|own| own.converts_to_srgb());
    match part {
        ArtPart::Paint(Paint::Solid { color, .. }) => ink(color),
        ArtPart::Paint(Paint::Gradient(g)) => {
            g.gradient.stops.iter().any(|s| ink(&s.color)) || g.freeform.iter().flat_map(|f| &f.points).any(|p| ink(&p.color))
        }
        ArtPart::Paint(_) => false,
        ArtPart::Object(n) => match &n.kind {
            NodeKind::Mesh(mesh) => mesh.points.iter().any(|p| ink(&p.color)),
            NodeKind::Image(im) => doc.image_blob(&doc.shown_image(n, im)).is_some_and(|blob| {
                blob.is_cmyk()
                    && !(n.extras().embedded_profile
                        && *image_profiles.entry(Arc::as_ptr(&blob.bytes)).or_insert_with(|| blob.cmyk_icc_profile().is_some_and(usable)))
            }),
            // Without its art, the file shows the preview stored as its key.
            NodeKind::PlacedDocument(p) => doc.placed_art_of(&p.key).is_none() && doc.images.get(&p.key).is_some_and(ImageBlob::is_cmyk),
            _ => false,
        },
    }
}

/// What [`DrawnArt::visit`] comes across.
enum ArtPart<'a> {
    /// An object that draws.
    Object(&'a Node),
    /// A paint that such an object shows.
    Paint(&'a Paint),
}

/// The images, symbols and patterns that printed art draws, on a plate in the gray of its ink. Opacity
/// masks and colorized images draw from the source pixels ([`MaskArt`]), so theirs are left out.
#[derive(Default)]
pub(super) struct DrawnArt {
    /// The keys of the pixels that image objects show, and of the placed documents that draw.
    images: HashSet<String>,
    /// The names of the symbols.
    pub(super) symbols: HashSet<String>,
    /// The transparent objects of the symbols' art that the opacity override of an instance shows, by
    /// their addresses in the document.
    revealed: HashSet<*const Node>,
    /// The names of the patterns.
    pub(super) patterns: HashSet<String>,
}

impl DrawnArt {
    /// What the layers of `doc` draw, and the symbols, patterns, brushes and placed files that they
    /// draw with, at any depth. A placed file counts with the art `doc` gives it, which
    /// can be a copy with a key of its own ([`IsolatedCopies`]) and images under the first one.
    /// Hidden objects count only where the writer shows them ([`drawn_nodes`]). `source` is
    /// the document that `doc` is a plate of, with its images, or `doc` itself.
    pub(super) fn of(doc: &Document, source: &Document) -> Self {
        Self::visit(doc, source, WrittenLayers { masks: false, ..PRINTED }, |_| {})
    }

    /// [`Self::of`] in an output of the layers `written`. `seen` gets each object that draws and each
    /// paint that it shows.
    fn visit(doc: &Document, source: &Document, written: WrittenLayers, seen: impl FnMut(ArtPart<'_>)) -> Self {
        Self::visit_from(doc.layers.iter().map(|n| (n.clone(), false)).collect(), (doc, source), written, seen)
    }

    /// [`Self::visit`] of the art `pending` in place of the layers, each with whether it draws when it is
    /// hidden itself, as the art of a definition and of an opacity mask does.
    fn visit_from(
        mut pending: Vec<(Arc<Node>, bool)>,
        (doc, source): (&Document, &Document),
        written: WrittenLayers,
        mut seen: impl FnMut(ArtPart<'_>),
    ) -> Self {
        let mut found = Self::default();
        let brushes = BrushLookup::default();
        // An image object can show the preview of a placed file, so the files visited are kept apart.
        let (mut stamps, mut files) = (HashSet::new(), HashSet::new());
        // The first symbol of a name counts, as in [`Document::symbol`].
        let definitions: HashMap<&str, &Symbol> = doc.symbols.iter().rev().map(|s| (s.name.as_str(), s)).collect();
        while let Some((root, force)) = pending.pop() {
            for (n, _) in drawn_nodes(doc, &root, (1, force), written).filter(|(n, _)| !matches!(n.kind, NodeKind::Path { guide: true, .. })) {
                seen(ArtPart::Object(n));
                let (mut instances, mut type_path) = (vec![], &[][..]);
                match &n.kind {
                    NodeKind::Image(_) if is_colorized_image(n) && !refuses_colorize(n, &source.images) => {}
                    NodeKind::Image(im) => {
                        found.images.insert(source.shown_image(n, im).key.clone());
                    }
                    NodeKind::PlacedDocument(p) => {
                        // Without its art, the file shows the preview stored as its key.
                        found.images.insert(p.key.clone());
                        if files.insert(p.key.clone())
                            && let Some(art) = doc.placed_art_of(&p.key)
                        {
                            pending.push((art, true));
                        }
                    }
                    NodeKind::SymbolInstance { symbol, .. } => {
                        instances.push(symbol.as_str());
                        if let Some(symbol) = definitions.get(symbol.as_str()) {
                            found.reveal(&symbol.art, n);
                        }
                    }
                    NodeKind::Text(t) => {
                        instances.extend(drawn_inline_symbols(doc, t));
                        type_path = t.type_path_appearance().map_or(&[][..], |a| a.items.as_slice());
                    }
                    _ => {}
                }
                for name in instances {
                    if found.symbols.insert(name.to_owned())
                        && let Some(symbol) = definitions.get(name)
                    {
                        pending.push((symbol.art.clone(), true));
                    }
                }
                let rows = || n.appearance.items.iter().chain(type_path).filter(|row| row.visible());
                for row in rows() {
                    if let AppearanceItem::Stroke(st) = row
                        && st.brush.is_some()
                        && stamps.insert((st.brush_placement.clone(), st.brush.clone()))
                        && let Some(brush) = brushes.stroke(source, st)
                    {
                        pending.extend(brush.art().into_iter().map(|art| (Arc::new(art.clone()), true)));
                    }
                }
                let runs = match &n.kind {
                    NodeKind::Text(t) => t.runs.as_slice(),
                    _ => &[],
                };
                let paints = rows()
                    .map(AppearanceItem::paint)
                    .chain(runs.iter().flat_map(|r| [Some(&r.style.fill), r.style.has_stroke().then_some(&r.style.stroke)]).flatten())
                    .chain(n.extras().colorize.as_deref())
                    .chain(n.extras().repeater_color.as_deref())
                    .chain(override_paints(n));
                for paint in paints {
                    seen(ArtPart::Paint(paint));
                    if let Paint::Pattern { pattern, .. } = paint
                        && found.patterns.insert(pattern.clone())
                        && let Some(tile) = doc.pattern(pattern)
                    {
                        pending.extend(tile.art.iter().map(|art| (art.clone(), true)));
                    }
                }
            }
        }
        found
    }

    /// Add the transparent objects of `art`, a symbol's art in the document, that instance `n` shows. A
    /// transparent instance counts too: the steps of a blend can show it.
    fn reveal(&mut self, art: &Node, n: &Node) {
        let parts = vectorcraft_doc::symbol_overrides::revealed_parts(art, &n.extras().symbol_overrides);
        self.revealed.extend(parts.into_iter().map(std::ptr::from_ref));
    }

    /// Whether object `n` of a symbol's art in the document draws in an instance.
    pub(super) fn shows(&self, shown: ShownArt, n: &Node) -> bool {
        shown.includes(n) || (shown.includes_definition(n) && self.revealed.contains(&std::ptr::from_ref(n)))
    }
}

/// `inks` on plate `plate` as a grayscale PNG, black for solid ink: white on a spot ink's plate.
/// `None` when it can't be written.
fn plate_image(plate: &str, inks: &vectorcraft_doc::cmyk::Inks) -> Option<ImageBlob> {
    let ink = cms::PROCESS_PLATES.iter().position(|p| *p == plate);
    let gray = inks.data.as_chunks::<4>().0.iter().map(|px| 255 - ink.and_then(|i| px.get(i)).copied().unwrap_or(0)).collect();
    let img = image::GrayImage::from_raw(inks.width, inks.height, gray)?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(ImageBlob::png(png))
}

/// Retain original paints for live blends and brush colorization before separating them.
fn keep_brush_paints(node: &mut Node, blend_key: bool) {
    if let NodeKind::Blend { children, spec } = &mut node.kind {
        vectorcraft_doc::blend::retain_plate_sources(children, spec);
    }
    // A plain key can supply its paint to a generated stroke that uses the other key's brush.
    let is_color_paint = |paint: &Paint| matches!(paint, Paint::Solid { .. } | Paint::Gradient(_));
    let frame = match &mut node.kind {
        NodeKind::Text(text) => {
            if blend_key {
                for run in &mut text.runs {
                    let style = &mut run.style;
                    if style.overprint_fill && is_color_paint(&style.fill) {
                        style.fill_plate_source = Some(Box::new(style.fill.clone()));
                    }
                    if style.overprint_stroke && is_color_paint(&style.stroke) {
                        style.stroke_plate_source = Some(Box::new(style.stroke.clone()));
                    }
                }
            }
            text.type_path_paint.as_deref_mut()
        }
        _ => None,
    };
    for item in node.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|appearance| &mut appearance.items)) {
        match item {
            AppearanceItem::Fill(fill) if blend_key && fill.overprint && is_color_paint(&fill.paint) => {
                fill.plate_source = Some(Box::new(fill.paint.clone()));
            }
            AppearanceItem::Stroke(st) if (blend_key || st.brush.is_some()) && is_color_paint(&st.paint) => {
                st.plate_source = Some(Box::new(st.paint.clone()));
            }
            _ => {}
        }
    }
    vectorcraft_doc::symbol_overrides::keep_plate_paints(node, blend_key);
    let blend_key = blend_key || matches!(node.kind, NodeKind::Blend { .. });
    for child in node.children_mut().into_iter().flatten() {
        keep_brush_paints(Arc::make_mut(child), blend_key);
    }
}

/// Point the colorized images in `n`'s subtree at private keys, collecting the mapping in
/// `keys`. A colorized image with a color mask is separated as it shows: its masked pixels
/// ([`Document::shown_image`]). When the displayed pixels cannot take colorization
/// ([`ImageBlob::takes_colorize`]), the displayed image is separated without the paint.
/// Those in an opacity mask's art ([`keep_mask_pixels`]) are kept too.
fn keep_colorized_pixels(n: &mut Arc<Node>, images: &BTreeMap<String, ImageBlob>, keys: &mut BTreeMap<String, String>, taken: &mut BTreeSet<String>) {
    if !is_colorized_image(n) && n.children().is_none_or(|ch| ch.is_empty()) {
        return;
    }
    let node = Arc::make_mut(n);
    let shown = colorized_shown_key(node, images);
    if refuses_colorize(node, images) {
        node.extras_mut().colorize = None;
    }
    if let Some(key) = shown.filter(|key| is_colorized_image(node) && images.contains_key(key)) {
        if let Some(e) = node.extras_if_any() {
            e.color_mask = None;
        }
        if let NodeKind::Image(im) = &mut node.kind {
            let private = keys.entry(key).or_insert_with_key(|source| {
                let name = private_key(source, "colorized", |n| taken.contains(n));
                taken.insert(name.clone());
                name
            });
            im.key.clone_from(private);
        }
    }
    if let Some(ch) = node.children_mut() {
        for c in ch.iter_mut() {
            keep_colorized_pixels(c, images, keys, taken);
        }
    }
}

/// Masks retain their source pixels under separate keys, even when artwork shares a blob.
fn keep_mask_pixels(n: &mut Arc<Node>, masks: &mut MaskArt<'_>) {
    let node = Arc::make_mut(n);
    if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        keep_mask_art(&mut mask.art, masks);
    }
    for child in node.children_mut().into_iter().flatten() {
        keep_mask_pixels(child, masks);
    }
}

/// Keeps opacity masks drawing with the original art of definitions affected by simulation.
pub(super) fn keep_mask_definitions(source: &Document, d: &mut Document) {
    let unchanged = |a: &PatternDef, b: &PatternDef| a.color_roots().map(Arc::as_ptr).eq(b.color_roots().map(Arc::as_ptr));
    let symbols = source.symbols.iter().zip(&d.symbols).filter(|(a, b)| !Arc::ptr_eq(&a.art, &b.art)).map(|(a, _)| a.name.clone());
    let patterns = source.patterns.iter().zip(&d.patterns).filter(|(a, b)| !unchanged(a, b)).map(|(a, _)| a.name.clone());
    let source_placed = source.placed_art();
    let replaced: BTreeSet<_> = d.replaced_placed_art().into_iter().map(|(key, _)| key).collect();
    let files = source_placed.iter().filter(|(key, art)| replaced.contains(key) && art.has_overprint()).map(|(key, _)| key.clone());
    let mut changed: BTreeSet<_> = symbols.chain(patterns).chain(files).collect();
    if changed.is_empty() {
        return;
    }
    let brushes = MaskBrushes::new(source);
    extend_changed_definitions(source, &source_placed, &brushes, &mut changed);
    let placed = brushes.used_placed_art(d);
    let mut masks = MaskArt::new(source, &brushes, source_placed.iter().map(|(_, art)| art));
    masks.changed = Some(changed);
    let symbols = d.symbols.iter_mut().map(|s| &mut s.art);
    for n in d.layers.iter_mut().chain(symbols).chain(d.patterns.iter_mut().flat_map(|p| p.art.iter_mut())).filter(|n| holds_mask(n)) {
        keep_mask_pixels(n, &mut masks);
    }
    for (key, mut art) in placed.into_iter().filter(|(_, art)| holds_mask(art)) {
        keep_mask_pixels(&mut art, &mut masks);
        d.set_placed_art(&key, art);
    }
    masks.finish(d, BTreeMap::new());
}

/// Adds definitions that use changed art, directly or through other definitions.
fn extend_changed_definitions(source: &Document, placed: &[(String, Arc<Node>)], brushes: &MaskBrushes, changed: &mut BTreeSet<String>) {
    let symbols = source.symbols.iter().map(|s| (s.name.as_str(), s.art.as_ref()));
    let patterns = source.patterns.iter().flat_map(|p| p.art.iter().map(move |art| (p.name.as_str(), art.as_ref())));
    let files = placed.iter().map(|(key, art)| (key.as_str(), art.as_ref()));
    let brush_art = brushes
        .definitions
        .iter()
        .map(|brush| (brush.name.as_str(), brush))
        .chain(brushes.mounted.values().flat_map(|library| library.iter().map(|(name, brush)| (name.as_str(), brush))));
    let brush_art = brush_art.flat_map(|(name, brush)| brush.art().into_iter().map(move |art| (name, art)));
    let roots: Vec<_> = symbols.chain(patterns).chain(files).chain(brush_art).collect();
    let definitions: BTreeSet<_> = roots.iter().map(|&(name, _)| name).collect();
    let mut dependents = BTreeMap::<&str, BTreeSet<&str>>::new();
    for (name, art) in roots {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |node| {
            visit_definition_names(node, |used| {
                if definitions.contains(used) {
                    dependents.entry(used).or_default().insert(name);
                }
            });
        });
    }
    let mut pending: Vec<_> = changed.iter().filter_map(|name| definitions.get(name.as_str()).copied()).collect();
    while let Some(name) = pending.pop() {
        for &dependent in dependents.get(name).into_iter().flatten() {
            if changed.insert(dependent.to_owned()) {
                pending.push(dependent);
            }
        }
    }
}

/// Whether `n` or an object in it has an opacity mask.
fn holds_mask(n: &Node) -> bool {
    n.extras().mask.is_some() || n.children().is_some_and(|children| children.iter().any(|c| holds_mask(c)))
}

const SYMBOL_METADATA: [&str; 5] = [SYMBOL_REGISTRATION, SYMBOL_EXPORT_TYPE, SYMBOL_NINE_SLICE, SYMBOL_PIXEL_ALIGNED, SYMBOL_SIZES];

/// Give symbol `to` of `d` the size, 9-slice guides and options of symbol `from` of `source`, the
/// document `d` was cloned from.
fn copy_symbol_metadata(source: &Document, d: &mut Document, from: &str, to: &str) {
    d.copy_symbol_placement(source, from, to);
    for field in SYMBOL_METADATA {
        if let Some(entries) = d.unknown.get_mut(field).and_then(Value::as_object_mut)
            && let Some(value) = entries.get(from).cloned()
        {
            entries.insert(to.to_owned(), value);
        }
    }
}

/// Pair the `copies` in `d` of the symbols of `source`, by name, as the symbols are paired there: each
/// with the one shown in its place without 9-slice guides ([`Document::unsliced_copy`]).
fn keep_unsliced_copies(source: &Document, d: &mut Document, copies: &BTreeMap<String, String>) {
    for (name, copy) in copies {
        if let Some(unsliced) = source.unsliced_copy(name).and_then(|unsliced| copies.get(unsliced)) {
            d.set_unsliced_copy(copy, unsliced);
        }
    }
}

/// Copies named definitions once per plate, preserving sharing and cycles.
struct MaskArt<'a> {
    doc: &'a Document,
    taken: BTreeSet<String>,
    symbol_defs: BTreeMap<&'a str, &'a Symbol>,
    pattern_defs: BTreeMap<&'a str, &'a PatternDef>,
    brush_resources: &'a MaskBrushes,
    keep_source_ids: bool,
    copy_ids: Option<CopiedArtIds>,
    images: BTreeMap<String, ImageBlob>,
    image_keys: BTreeMap<String, String>,
    symbols: BTreeMap<String, String>,
    pending: Vec<(String, Symbol)>,
    patterns: BTreeMap<String, String>,
    pending_patterns: Vec<PatternDef>,
    brushes: BTreeMap<String, String>,
    pending_brushes: Vec<(usize, vectorcraft_brush::Brush)>,
    mounted_brushes: BTreeMap<(&'a str, &'a str), String>,
    pending_mounted_brushes: Vec<(&'a str, &'a str, String, Vec<Arc<Node>>)>,
    placements: BTreeMap<String, PlacedDocument>,
    /// Names to copy for a composite page, where images stay shared and node IDs stay the same.
    /// `None` copies all eligible definitions for separations.
    changed: Option<BTreeSet<String>>,
    /// The key of the copy of each placed file, and the copies whose own art is still to be visited,
    /// each with the key it was copied from and its own.
    placed_copies: BTreeMap<String, String>,
    pending_placed: Vec<(String, String, Arc<Node>)>,
}

/// The brushes of a document and of the files placed in it.
pub(super) struct MaskBrushes {
    definitions: Vec<vectorcraft_brush::Brush>,
    stored_slots: Vec<usize>,
    indices: BTreeMap<String, usize>,
    prepared: Vec<usize>,
    mounted: BTreeMap<String, BTreeMap<String, vectorcraft_brush::Brush>>,
}

/// The art of the files placed in `doc`, as printing prepares it, that the layers show, in the art of
/// the brushes that strokes draw with too ([`MaskBrushes::used_placed_art`]).
pub(super) fn used_placed_art_with_brushes(doc: &Document) -> Vec<(String, Arc<Node>)> {
    if doc.placed_resource_documents().next().is_none() {
        return vec![];
    }
    MaskBrushes::new(doc).used_placed_art(doc)
}

/// Add the names that the art of the brushes of `doc` and of the files placed in it uses to `taken`.
pub(super) fn reserve_brush_names(doc: &Document, taken: &mut BTreeSet<String>) {
    for art in MaskBrushes::new(doc).art() {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| reserve_node_names(n, taken));
    }
}

/// Whether a file that keeps overprints marks any art of `doc` that the layers show, in the brush tiles
/// that strokes can draw too ([`Document::has_marked_overprint`], [`vectorcraft_brush::Brush::drawn_art`]).
/// With Discard White Overprint, whether a tile overprints depends on the colors that the stroke gives it. A
/// tile with any ink in them ([`vectorcraft_brush::has_ink`]) overprints with its stroke, also when that stroke
/// is white. Where the size of its copies counts, they decide instead
/// ([`vectorcraft_brush::Brush::copies_have_ink`]).
pub(super) fn has_marked_overprint(doc: &Document) -> bool {
    use std::borrow::Cow;

    // Whether an overprinting stroke draws a tile with ink. Nothing more is looked for then.
    let marked_art = std::cell::Cell::new(false);
    let white = DiscardWhite::of(doc);
    let brushes = MaskBrushes::new(doc);
    // The tiles given so far, by their address, the text of the colors of their stroke and whether they were asked for ink.
    let given = std::cell::RefCell::new(HashSet::new());
    // The brush renderer omits symbols and pattern paints that draw brushed strokes.
    let drawn_tiles: BTreeMap<_, std::cell::OnceCell<Option<Node>>> =
        brushes.art().map(|art| (std::ptr::from_ref(art), std::cell::OnceCell::new())).collect();
    let marked = doc.has_marked_overprint(|file, n, stroke| {
        // A stroke without paint keeps the name of its brush.
        let name = stroke.brush.as_deref().filter(|_| !stroke.paint.is_none() && !marked_art.get());
        let Some(brush) = name.and_then(|name| brushes.named(file, name)) else { return vec![] };
        let colors = if doc.setup.discard_white_overprint { vectorcraft_brush::TileColors::of(brush, stroke) } else { None };
        let colors = colors.map(|colors| (format!("{colors:?}"), colors));
        let overprints = stroke.overprint && stroke.width > 0.0 && stroke.opacity > 0.0 && mode_overprints(stroke.blend);
        let by_copies = if overprints { brush.copies_have_ink(doc, n, stroke, &mut |p| white.discards(p)) } else { None };
        if by_copies == Some(true) {
            marked_art.set(true);
            return vec![];
        }
        let by_tiles = overprints && by_copies.is_none();
        let drawn = |(_, art): (usize, &Node)| {
            let address = std::ptr::from_ref(art);
            let tile = drawn_tiles.get(&address)?.get_or_init(|| vectorcraft_brush::drawn_tile(doc, art)).as_ref()?;
            if !given.borrow_mut().insert((address, colors.as_ref().map(|(key, _)| key.clone()), by_tiles)) {
                return None;
            }
            let mut tile = Cow::Borrowed(tile);
            if let Some((_, colors)) = &colors {
                colors.apply(tile.to_mut());
            }
            if by_tiles && vectorcraft_brush::has_ink(doc, [&*tile], &mut |p| white.discards(p)) {
                marked_art.set(true);
            }
            Some(tile)
        };
        brush.drawn_art(n, stroke, || n.stroke_path()).into_iter().filter_map(drawn).collect()
    });
    marked || marked_art.get()
}

impl MaskBrushes {
    pub(super) fn new(doc: &Document) -> Self {
        let (definitions, stored_slots) =
            doc.unknown.get(vectorcraft_brush::DOC_KEY).map(vectorcraft_brush::parse_library_with_slots).unwrap_or_default();
        let mut indices = BTreeMap::new();
        let mut prepared = vec![];
        for (index, brush) in definitions.iter().enumerate() {
            indices.insert(brush.name.clone(), index);
            let mut needs_private_pixels = false;
            for root in brush.art() {
                root.walk(&mut |node| needs_private_pixels |= node.extras().mask.is_some() || is_colorized_image(node));
            }
            if needs_private_pixels {
                prepared.push(index);
            }
        }
        let mounted = vectorcraft_brush::mounted_libraries(doc).map(|(key, brushes)| (key.to_owned(), brushes)).collect();
        Self { definitions, stored_slots, indices, prepared, mounted }
    }

    fn art(&self) -> impl Iterator<Item = &Node> {
        self.definitions.iter().chain(self.mounted.values().flat_map(|brushes| brushes.values())).flat_map(|brush| brush.art())
    }

    fn uses_symbols(&self) -> bool {
        self.art().any(|art| {
            let mut found = false;
            art.walk(&mut |node| found |= matches!(node.kind, NodeKind::SymbolInstance { .. }));
            found
        })
    }

    /// Whether these brushes stamp symbols of `doc`, and there are live effects in the art of its symbols, on
    /// a stamp or around one. They apply to the source colors of the symbols.
    fn stamps_with_effects(&self, doc: &Document) -> bool {
        let needs_bake = vectorcraft_effects::needs_bake;
        self.uses_symbols() && (doc.symbols.iter().any(|s| needs_bake(&s.art)) || self.art().any(needs_bake))
    }

    /// The art of the files placed in `doc` that the layers show, in the art of the brushes that
    /// strokes draw with too ([`Document::used_placed_art_with_brushes`]).
    pub(super) fn used_placed_art<'a>(&'a self, doc: &'a Document) -> Vec<(String, Arc<Node>)> {
        doc.used_placed_art_with_brushes(|file, name| self.named(file, name).map_or_else(Vec::new, |brush| brush.art()))
    }

    /// The brush that a stroke names `name`, in the file placed under the key `file` if any. A stroke of a
    /// file without such a brush draws with the document's own.
    fn named(&self, file: Option<&str>, name: &str) -> Option<&vectorcraft_brush::Brush> {
        let mounted = file.and_then(|key| self.mounted.get(key)?.get(name));
        mounted.or_else(|| self.indices.get(name).map(|&index| &self.definitions[index]))
    }

    /// What tells the brush that [`Self::named`] gives from those of other files: its name, after the key of
    /// its file if a placed one has it.
    pub(super) fn key(&self, file: Option<&str>, name: &str) -> String {
        match file.filter(|key| self.mounted.get(*key).is_some_and(|brushes| brushes.contains_key(name))) {
            Some(file) => format!("{file}\0{name}"),
            None => name.to_string(),
        }
    }

    /// The art of each brush, with its [`Self::key`].
    pub(super) fn keyed_art(&self) -> impl Iterator<Item = (String, Vec<&Node>)> {
        let own = self.indices.iter().map(|(name, &index)| (name.clone(), self.definitions[index].art()));
        let of_files =
            self.mounted.iter().flat_map(|(file, brushes)| brushes.iter().map(move |(name, brush)| (format!("{file}\0{name}"), brush.art())));
        own.chain(of_files)
    }
}

impl<'a> MaskArt<'a> {
    /// `placed`: the art of the files placed in `doc` ([`MaskBrushes::used_placed_art`]).
    fn new<'p>(doc: &'a Document, brush_resources: &'a MaskBrushes, placed: impl Iterator<Item = &'p Arc<Node>>) -> Self {
        let mut symbol_defs = BTreeMap::new();
        for symbol in &doc.symbols {
            symbol_defs.entry(symbol.name.as_str()).or_insert(symbol);
        }
        let mut pattern_defs = BTreeMap::new();
        for pattern in &doc.patterns {
            pattern_defs.entry(pattern.name.as_str()).or_insert(pattern);
        }
        // Reserve references as well as definitions: allocating a missing resource's name
        // would silently make it resolve to unrelated art in the returned document.
        let mut taken: BTreeSet<String> =
            doc.images.keys().cloned().chain(doc.symbols.iter().map(|s| s.name.clone())).chain(doc.patterns.iter().map(|p| p.name.clone())).collect();
        for field in SYMBOL_METADATA.into_iter().chain([vectorcraft_brush::SEED_NAMES]) {
            if let Some(entries) = doc.unknown.get(field).and_then(Value::as_object) {
                taken.extend(entries.keys().cloned());
            }
        }
        let brushes = &brush_resources.definitions;
        taken.extend(brushes.iter().map(|brush| brush.name.clone()));
        taken.extend(brush_resources.mounted.values().flat_map(|brushes| brushes.keys().cloned()));
        if let Some(entries) = doc.unknown.get(vectorcraft_brush::DOC_KEY).and_then(Value::as_array) {
            taken.extend(entries.iter().filter_map(|entry| entry.get("name")?.as_str()).map(str::to_owned));
        }
        let roots = doc
            .layers
            .iter()
            .chain(doc.symbols.iter().map(|s| &s.art))
            .chain(doc.patterns.iter().flat_map(|p| &p.art))
            .chain(doc.graph_designs.iter().map(|g| &g.art))
            .chain(doc.mounted_art.iter().map(|(art, _)| art))
            .map(Arc::as_ref)
            .chain(brush_resources.art());
        for root in roots {
            vectorcraft_doc::swatches::walk_with_masks(root, &mut |node| reserve_node_names(node, &mut taken));
        }
        for root in placed {
            vectorcraft_doc::swatches::walk_with_masks(root, &mut |node| reserve_node_names(node, &mut taken));
        }
        Self {
            doc,
            taken,
            symbol_defs,
            pattern_defs,
            brush_resources,
            keep_source_ids: false,
            copy_ids: None,
            images: BTreeMap::new(),
            image_keys: BTreeMap::new(),
            symbols: BTreeMap::new(),
            pending: vec![],
            patterns: BTreeMap::new(),
            pending_patterns: vec![],
            brushes: BTreeMap::new(),
            pending_brushes: vec![],
            mounted_brushes: BTreeMap::new(),
            pending_mounted_brushes: vec![],
            placements: BTreeMap::new(),
            changed: None,
            placed_copies: BTreeMap::new(),
            pending_placed: vec![],
        }
    }

    fn should_copy(&self, name: &str) -> bool {
        self.changed.as_ref().is_none_or(|changed| changed.contains(name))
    }

    fn symbol(&mut self, name: &mut String) {
        if !self.should_copy(name) {
            return;
        }
        if let Some(private) = self.symbols.get(name) {
            name.clone_from(private);
        } else if let Some(source) = self.symbol_defs.get(name.as_str()) {
            let mut symbol = (*source).clone();
            if self.number_copy(std::slice::from_mut(&mut symbol.art)) {
                symbol.name = self.private_name(name, "opacity-mask");
                self.symbols.insert(name.clone(), symbol.name.clone());
                let source = std::mem::replace(name, symbol.name.clone());
                let unsliced = self.doc.unsliced_copy(&source).map(str::to_owned);
                self.pending.push((source, symbol));
                if let Some(mut unsliced) = unsliced {
                    self.symbol(&mut unsliced);
                }
            }
        }
    }

    fn paint(&mut self, paint: &mut Paint) {
        let Paint::Pattern { pattern, .. } = paint else {
            return;
        };
        if !self.should_copy(pattern) {
            return;
        }
        if let Some(private) = self.patterns.get(pattern) {
            pattern.clone_from(private);
        } else if let Some(source) = self.pattern_defs.get(pattern.as_str()) {
            let mut tile = (*source).clone();
            if self.number_copy(&mut tile.art) {
                tile.name = self.private_name(pattern, "opacity-mask");
                self.patterns.insert(pattern.clone(), tile.name.clone());
                pattern.clone_from(&tile.name);
                self.pending_patterns.push(tile);
            }
        }
    }

    fn brush(&mut self, name: &mut String) {
        if !self.should_copy(name) {
            return;
        }
        if let Some(private) = self.brushes.get(name) {
            name.clone_from(private);
            return;
        }
        let Some(&index) = self.brush_resources.indices.get(name.as_str()) else {
            return;
        };
        let original = &self.brush_resources.definitions[index];
        let mut roots: Vec<_> = original.art().into_iter().cloned().map(Arc::new).collect();
        if !roots.is_empty() && self.number_copy(&mut roots) {
            let mut brush = original.clone();
            for (node, art) in brush.art_mut().into_iter().zip(roots) {
                *node = Arc::unwrap_or_clone(art);
            }
            brush.name = self.private_name(name, "opacity-mask");
            self.brushes.insert(name.clone(), brush.name.clone());
            name.clone_from(&brush.name);
            self.pending_brushes.push((index, brush));
        }
    }

    fn mounted_brush(&mut self, key: &str, name: &mut String) {
        if !self.should_copy(name) {
            return;
        }
        let Some((key, brushes)) = self.brush_resources.mounted.get_key_value(key) else { return };
        let Some((original, brush)) = brushes.get_key_value(name.as_str()) else { return };
        let entry = (key.as_str(), original.as_str());
        if let Some(private) = self.mounted_brushes.get(&entry) {
            name.clone_from(private);
            return;
        }
        let mut art: Vec<_> = brush.art().into_iter().cloned().map(Arc::new).collect();
        if !art.is_empty() && self.number_copy(&mut art) {
            let private = self.private_name(name, "opacity-mask");
            self.mounted_brushes.insert(entry, private.clone());
            self.pending_mounted_brushes.push((entry.0, entry.1, private.clone(), art));
            *name = private;
        }
    }

    fn private_name(&mut self, source: &str, role: &str) -> String {
        let key = private_key(source, role, |n| self.taken.contains(n));
        self.taken.insert(key.clone());
        key
    }

    /// Copy the file's original art for a composite page, or mount it under a private key for separations.
    fn placed(&mut self, placed: &mut PlacedDocument) {
        if !self.should_copy(&placed.key) {
            return;
        }
        if self.changed.is_some() {
            return self.copy_placed(&mut placed.key);
        }
        if !self.doc.prepared_placement(&placed.key) || !self.doc.images.contains_key(&placed.key) {
            return;
        }
        let private = self.placements.entry(placed.key.clone()).or_insert_with(|| {
            let key = private_key(&placed.key, "opacity-mask", |key| {
                let prefix = format!("{RESOURCE_PREFIX}{key}/");
                self.taken.contains(key) || self.taken.range(prefix.clone()..).next().is_some_and(|name| name.starts_with(&prefix))
            });
            self.taken.insert(key.clone());
            PlacedDocument { key, ..placed.clone() }
        });
        placed.key.clone_from(&private.key);
    }

    /// Points `key` at a copy of the art of the placed file, which keeps its node IDs for random
    /// effects. It stays when the file was not read.
    fn copy_placed(&mut self, key: &mut String) {
        if let Some(copy) = self.placed_copies.get(key.as_str()) {
            key.clone_from(copy);
        } else if let Some(art) = self.doc.placed_art_of(key) {
            let copy = self.private_name(key, "opacity-mask");
            let source = std::mem::replace(key, copy.clone());
            self.placed_copies.insert(source.clone(), copy.clone());
            self.pending_placed.push((source, copy, art));
        }
    }

    /// Put the copies into `d`, and return the names of those that are definitions.
    fn finish(mut self, d: &mut Document, mut colorized: BTreeMap<String, String>) -> MaskCopies {
        let mut updated_brushes = vec![];
        for &index in &self.brush_resources.prepared {
            let original = &self.brush_resources.definitions[index];
            let mut brush = original.clone();
            for node in brush.art_mut() {
                let mut art = Arc::new(node.clone());
                keep_mask_pixels(&mut art, &mut self);
                if self.changed.is_none() {
                    keep_colorized_pixels(&mut art, &self.doc.images, &mut colorized, &mut self.taken);
                }
                *node = Arc::unwrap_or_clone(art);
            }
            if brush != *original {
                updated_brushes.push((index, brush));
            }
        }
        for (key, brushes) in &self.brush_resources.mounted {
            for (name, brush) in brushes {
                let mut changed = false;
                let mut art = Vec::new();
                for node in brush.art() {
                    let mut prepared = Arc::new(node.clone());
                    keep_mask_pixels(&mut prepared, &mut self);
                    if self.changed.is_none() {
                        keep_colorized_pixels(&mut prepared, &self.doc.images, &mut colorized, &mut self.taken);
                    }
                    changed |= prepared.as_ref() != node;
                    art.push(Arc::unwrap_or_clone(prepared));
                }
                if changed {
                    let source = self.doc.mounted_brush_art(key, name).map_or(name.as_str(), |(source, _)| source);
                    d.set_mounted_brush_art(key, name.clone(), source.to_owned(), art);
                }
            }
        }
        let private_brushes = self.copy_pending(d);
        if let Some(entries) = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut) {
            // Copy the source slot before updating it for ordinary artwork. Its mask references
            // may differ from those in the private brush.
            for (index, brush) in private_brushes {
                let mut raw = entries[self.brush_resources.stored_slots[index]].clone();
                if patch_brush(&mut raw, &self.brush_resources.definitions[index], &brush) {
                    entries.push(raw);
                }
            }
            for (index, brush) in updated_brushes {
                let raw = &mut entries[self.brush_resources.stored_slots[index]];
                patch_brush(raw, &self.brush_resources.definitions[index], &brush);
            }
        }
        vectorcraft_brush::keep_stroke_seed_names(d, &self.brushes);
        // Coverage for colorized images and opacity masks comes from the source samples.
        d.images.extend(colorized.into_iter().filter_map(|(source, key)| Some((key, self.doc.images.get(&source)?.clone()))));
        d.images.extend(self.images);
        if let Some(ids) = self.copy_ids {
            ids.finish(d);
        }
        let placed_files = self.placements.iter().map(|(source, copy)| (source.clone(), copy.key.clone())).collect();
        d.mount_placed_aliases(self.doc, self.placements);
        MaskCopies { symbols: self.symbols.into_iter().collect(), patterns: self.patterns.into_iter().collect(), placed_files }
    }

    fn prepare_copy(&mut self, art: &mut Arc<Node>) {
        if self.changed.is_some() {
            clear_overprints(art);
        }
        keep_mask_art(art, self);
    }

    fn copy_pending(&mut self, d: &mut Document) -> Vec<(usize, vectorcraft_brush::Brush)> {
        let mut private_brushes = vec![];
        loop {
            if let Some((source, mut symbol)) = self.pending.pop() {
                self.prepare_copy(&mut symbol.art);
                copy_symbol_metadata(self.doc, d, &source, &symbol.name);
                d.symbols.push(symbol);
            } else if let Some(mut pattern) = self.pending_patterns.pop() {
                for art in pattern.color_roots_mut() {
                    self.prepare_copy(art);
                }
                d.patterns.push(pattern);
            } else if let Some((index, mut brush)) = self.pending_brushes.pop() {
                for node in brush.art_mut() {
                    let mut art = Arc::new(node.clone());
                    self.prepare_copy(&mut art);
                    *node = Arc::unwrap_or_clone(art);
                }
                private_brushes.push((index, brush));
            } else if let Some((key, source, private, mut art)) = self.pending_mounted_brushes.pop() {
                for root in &mut art {
                    self.prepare_copy(root);
                }
                d.set_mounted_brush_art(key, private, source.to_owned(), art.into_iter().map(Arc::unwrap_or_clone).collect());
            } else if let Some((source, copy, mut art)) = self.pending_placed.pop() {
                self.prepare_copy(&mut art);
                d.copy_placed_art(&source, &copy, art);
            } else {
                break;
            }
        }
        keep_unsliced_copies(self.doc, d, &self.symbols);
        private_brushes
    }

    fn number_copy(&mut self, art: &mut [Arc<Node>]) -> bool {
        if self.keep_source_ids || self.changed.is_some() {
            return true;
        }
        let unmounted = || self.brush_resources.art();
        self.copy_ids.get_or_insert_with(|| CopiedArtIds::new(self.doc, unmounted())).number_with_gaps(art, self.doc, unmounted())
    }
}

/// Apply only the changes made while preparing private image resources. Brush parsing normalizes known fields
/// and discards unknown ones, so writing the parsed brush would change unrelated data.
fn patch_brush(raw: &mut Value, original: &vectorcraft_brush::Brush, updated: &vectorcraft_brush::Brush) -> bool {
    let (Ok(before), Ok(after)) = (to_value(original), to_value(updated)) else {
        return false;
    };
    patch_value(raw, &before, after);
    true
}

fn patch_value(raw: &mut Value, before: &Value, after: Value) {
    if *before == after {
        return;
    }
    match (raw, before, after) {
        (Value::Object(raw), Value::Object(before), Value::Object(after)) => {
            raw.retain(|key, _| !before.contains_key(key) || after.contains_key(key));
            for (key, value) in after {
                if let Some(old) = before.get(&key) {
                    if *old != value {
                        patch_value(raw.entry(key).or_insert(Value::Null), old, value);
                    }
                } else {
                    raw.insert(key, value);
                }
            }
        }
        (Value::Array(raw), Value::Array(before), Value::Array(after)) if raw.len() == before.len() && before.len() == after.len() => {
            for ((raw, before), after) in raw.iter_mut().zip(before).zip(after) {
                patch_value(raw, before, after);
            }
        }
        (raw, _, after) => *raw = after,
    }
}

pub(super) fn reserve_node_names(node: &Node, taken: &mut BTreeSet<String>) {
    if let NodeKind::Image(image) = &node.kind {
        taken.insert(image.key.clone());
    }
    if let Some(mask) = &node.extras().color_mask {
        taken.insert(mask.key.clone());
    }
    visit_definition_names(node, |name| {
        taken.insert(name.to_owned());
    });
}

fn visit_definition_names<'a>(node: &'a Node, mut visit: impl FnMut(&'a str)) {
    match &node.kind {
        NodeKind::PlacedDocument(placed) => visit(&placed.key),
        NodeKind::SymbolInstance { symbol, .. } => visit(symbol),
        NodeKind::Text(text) => {
            for inline in text.runs.iter().filter_map(|r| r.inline.as_ref()) {
                visit(&inline.symbol);
            }
        }
        _ => {}
    }
    let type_path = match &node.kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref(),
        _ => None,
    };
    for item in node.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items)) {
        if let AppearanceItem::Stroke(stroke) = item
            && let Some(brush) = &stroke.brush
        {
            visit(brush);
        }
    }
    for paint in node_paints(node).chain(override_paints(node)) {
        if let Paint::Pattern { pattern, .. } = paint {
            visit(pattern);
        }
    }
}

/// A name for a copy of `source` that serves as `role`, which `taken` says nothing else has.
pub(super) fn private_key(source: &str, role: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = format!("{}.{role}", source.replace('%', "%25").replace('\0', "%00"));
    if !taken(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}.{n}")).find(|key| !taken(key)).unwrap_or(base)
}

fn keep_mask_art(n: &mut Arc<Node>, masks: &mut MaskArt<'_>) {
    let images = &masks.doc.images;
    let node = Arc::make_mut(n);
    let shown = match &node.kind {
        NodeKind::Image(im) => {
            let color_mask = Document::color_mask_of(node).filter(|m| m.made_for(im) && images.contains_key(&m.key));
            Some(color_mask.map_or(&im.key, |m| &m.key).clone())
        }
        _ => None,
    };
    if let Some(shown) = shown.filter(|_| masks.changed.is_none())
        && let Some(blob) = images.get(&shown)
    {
        let key = masks
            .image_keys
            .entry(shown.clone())
            .or_insert_with(|| {
                let key = private_key(&shown, "opacity-mask", |n| masks.taken.contains(n));
                masks.taken.insert(key.clone());
                key
            })
            .clone();
        masks.images.insert(key.clone(), blob.clone());
        if let NodeKind::Image(im) = &mut node.kind {
            im.key = key;
        }
        if let Some(extras) = node.extras_if_any() {
            extras.color_mask = None;
        }
    }
    for paint in vectorcraft_doc::swatches::node_paints_mut(node) {
        masks.paint(paint);
    }
    let type_path = match &mut node.kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref_mut(),
        _ => None,
    };
    for item in node.appearance.items.iter_mut().chain(type_path.into_iter().flat_map(|a| &mut a.items)) {
        if let AppearanceItem::Stroke(stroke) = item
            && let Some(brush) = &mut stroke.brush
        {
            if let Some(key) = &stroke.brush_placement {
                masks.mounted_brush(key, brush);
            } else {
                masks.brush(brush);
            }
        }
    }
    if let Some(extras) = node.extras_if_any() {
        for paint in extras.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten() {
            masks.paint(paint);
        }
    }
    match &mut node.kind {
        NodeKind::PlacedDocument(placed) => masks.placed(placed),
        NodeKind::SymbolInstance { symbol, .. } => masks.symbol(symbol),
        NodeKind::Text(text) => {
            for inline in text.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
                masks.symbol(&mut inline.symbol);
            }
        }
        _ => {}
    }
    if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        masks.prepare_copy(&mut mask.art);
    }
    let repeat = matches!(node.kind, NodeKind::Repeat(_)).then_some(masks.doc);
    for child in node.children_mut().into_iter().flatten() {
        keep_template_name(child, repeat, |child| keep_mask_art(child, masks));
    }
}

/// Runs `change`, which can point `n` at a copy of its symbol. When `n` is in a repeat of the document
/// `repeat`, it keeps the name by which a Template Repeater finds the area it fills.
fn keep_template_name(n: &mut Arc<Node>, repeat: Option<&Document>, change: impl FnOnce(&mut Arc<Node>)) {
    if repeat.is_none() {
        return change(n);
    }
    let name = template_name_in(n, repeat).map(str::to_owned);
    change(n);
    if template_name_in(n, repeat) != name.as_deref() {
        Arc::make_mut(n).name = name;
    }
}

#[cfg(test)]
mod mask_tests {
    use super::super::PrintSettings;
    use super::*;
    use crate::{ImportOptions, ImportReport, import_with_report};
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

    /// Without Preserve CMYK Numbers, the process inks that flattening puts beside a spot ink, in a
    /// gradient's stops and in images, separate as a flat color of the same amounts does. The plates
    /// of an image that the document held before are kept.
    #[test]
    fn process_inks_beside_a_spot_ink_separate_again() {
        let mut doc = Document::new(10.0, 10.0);
        doc.color_mode = ColorMode::Cmyk;
        let mut set = PrintSettings::default();
        set.output.mode = OutputMode::Separations;
        set.color.profile = cms::FOGRA51_CMYK.into();
        let black = [0.0, 0.0, 0.0, 1.0];
        let kept = Separator::new(&doc, &set, false).colors;
        assert_eq!(kept.stop_plates(Some(black)), Some(black), "Preserve CMYK Numbers");
        set.color.preserve_numbers = false;
        let colors = Separator::new(&doc, &set, false).colors;
        let flat = cms::PROCESS_PLATES.map(|plate| colors.ink(&doc, plate, &Color::cmyk(0.0, 0.0, 0.0, 1.0), None));
        assert!(flat.iter().zip(black).any(|(a, b)| (a - b).abs() > 0.05), "black alone separates into other amounts: {flat:?}");
        assert_eq!(colors.stop_plates(Some(black)), Some(flat));
        assert_eq!(colors.stop_plates(Some([0.0; 4])), Some([0.0; 4]));

        let plate = |name: &str, cmyk: [f32; 4], value: u8| InkPlate { name: name.into(), cmyk, data: vec![value] };
        let spot = plate("Spot", [0.0, 1.0, 0.0, 0.0], 128);
        let image = Separated::new(1, 1, vec![plate("Black", [0.0; 4], 255), spot.clone()]).unwrap();
        let blob = ImageBlob::separated_tiff(&image, None, &[]).unwrap();
        doc.images.insert("placed".into(), blob.clone());
        let mut out = doc.clone();
        out.images.insert("flattened".into(), blob);
        separate_flattened_images(&mut out, &doc, &set).unwrap();
        assert_eq!(out.images["placed"].bytes, doc.images["placed"].bytes);
        let made = out.images["flattened"].separated().unwrap();
        assert_eq!(made.spots().cloned().collect::<Vec<_>>(), [spot]);
        for (plate, want) in cms::PROCESS_PLATES.iter().zip(flat) {
            let got = f32::from(made.coverage(plate, &|_| true)[0]) / 255.0;
            assert!((got - want).abs() < 0.02, "{plate}: {got}, not {want}");
        }
    }

    /// Every plate of a job asks for the inks of the same colors. One that is not in process inks is separated
    /// once for all of them, also in a gradient stop whose process plates have no spot ink beside them, and so
    /// is a CMYK color without Preserve CMYK Numbers. Colors past the most that are kept still print their own
    /// inks, and are separated once each time a plate asks.
    #[test]
    fn a_color_is_separated_once_for_all_plates() {
        let doc = Document::new(10.0, 10.0);
        let mut set = PrintSettings::default();
        set.output.mode = OutputMode::Separations;
        set.color.profile = cms::FOGRA51_CMYK.into();
        let (rgb, lab) = (Color::rgb(0.8, 0.3, 0.1), Color::Lab { l: 40.0, a: 30.0, b: -20.0 });
        let (gray, cmyk) = (Color::Gray { k: 0.3 }, Color::cmyk(0.2, 0.4, 0.6, 0.1));
        for (preserve, times) in [(true, [1, 1, 0, 0]), (false, [1, 1, 0, 1])] {
            set.color.preserve_numbers = preserve;
            let colors = Separator::new(&doc, &set, false).colors;
            let inks = |color: &Color| {
                let before = SEPARATED.get();
                let flat = cms::PROCESS_PLATES.map(|plate| colors.ink(&doc, plate, color, None));
                let stop = |plates: StopPlates| cms::PROCESS_PLATES.map(|plate| colors.stop_ink(&doc, plate, color, None, plates));
                ([flat, stop(None), stop(Some([0.0; 4]))], SEPARATED.get() - before)
            };
            for (color, times) in [rgb, lab, gray, cmyk].into_iter().zip(times) {
                let again = !preserve && matches!(color, Color::Cmyk { .. });
                let from = if again { colors.cms.convert(&color, Model::Lab, colors.intent) } else { color };
                let own = colors.cms.to_cmyk(&from, colors.intent);
                assert_eq!(inks(&color), ([own; 3], times), "{color:?}, Preserve CMYK Numbers {preserve}");
            }
            colors.separated.lock().unwrap().extend((0..MOST_SEPARATED as u32).map(|i| ([u32::MAX, i, 0, 0, 0], [0.0; 4])));
            let kept = colors.separated.lock().unwrap().len();
            let late = Color::rgb(0.1, 0.7, 0.4);
            let own = colors.cms.to_cmyk(&late, colors.intent);
            assert_eq!(inks(&late), ([own; 3], 12), "{kept} are kept");
            assert_eq!(colors.separated.lock().unwrap().len(), kept);
        }
    }

    #[test]
    fn device_cmyk_separates_colors_without_caching() {
        let doc = Document::new(10.0, 10.0);
        let mut set = PrintSettings::default();
        set.output.mode = OutputMode::Separations;
        set.color.profile = cms::DEVICE_CMYK.into();
        set.color.preserve_numbers = false;
        let colors = Separator::new(&doc, &set, false).colors;
        let rgb = Color::rgb(0.8, 0.3, 0.1);
        let lab = Color::Lab { l: 40.0, a: 30.0, b: -20.0 };
        let cmyk = Color::cmyk(0.2, 0.4, 0.6, 0.1);
        let cmyk_lab = colors.cms.convert(&cmyk, Model::Lab, colors.intent);
        for (color, source) in [(rgb, rgb), (lab, lab), (cmyk, cmyk_lab)] {
            let printed = cms::PROCESS_PLATES.map(|plate| colors.ink(&doc, plate, &color, None));
            assert_eq!(printed, colors.cms.to_cmyk(&source, colors.intent), "{color:?}");
        }
        assert!(colors.separated.lock().unwrap().is_empty());
    }

    #[test]
    fn preparing_a_brush_mask_keeps_unrecognized_library_entries() {
        use vectorcraft_brush::{Brush, BrushKind, DOC_KEY, Scatter};
        use vectorcraft_doc::{NodeId, OpacityMask};

        for scenario in ["untouched", "updated", "copied", "missing-image"] {
            let mut d = separation_report("/DeviceGray", 2, 8, "", "0080", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut image = None;
            d.walk(|node| {
                if matches!(node.kind, NodeKind::Image(_)) {
                    image = Some(node.clone());
                }
            });
            let image = image.unwrap();
            let NodeKind::Image(im) = &image.kind else { panic!("image") };
            let source_key = im.key.clone();
            let original = d.images[&source_key].clone();
            if scenario == "missing-image" {
                d.images.remove(&source_key);
            }
            let mut art = Node::group(NodeId(1), vec![]);
            if scenario != "untouched" {
                let art_with_image = Node::group(NodeId(2), vec![Arc::new(image)]);
                art.extras_mut().mask = Some(Box::new(OpacityMask::new(art_with_image, true)));
            }
            let mut brush = to_value(Brush { name: "Mask".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }).unwrap();
            brush["futureField"] = serde_json::json!({"keep": true});
            if scenario != "untouched" {
                brush["art"]["mask"]["art"]["kind"]["children"][0]["futureNodeField"] = serde_json::json!([1, 2]);
            }
            let other = serde_json::json!({"type": "future", "name": "Mask.opacity-mask", "data": [1, 2, 3]});
            let mut untouched = to_value(Brush {
                name: "Plain".into(),
                kind: BrushKind::Scatter(Scatter { art: Node::group(NodeId(3), vec![]), ..Default::default() }),
            })
            .unwrap();
            untouched["futureField"] = serde_json::json!({"keep": true});
            let raw = serde_json::json!([other, untouched, null, brush, other]);
            d.unknown.insert(DOC_KEY.into(), raw.clone());
            if scenario == "copied" {
                d.unknown.insert(vectorcraft_brush::SEED_NAMES.into(), serde_json::json!({"Mask.opacity-mask.2": 17}));
                insert_brush_mask(&mut d);
            }
            let settings = PrintSettings::default();
            let plate = Separator::new(&d, &settings, false).plate("SpotRed");
            let entries = plate.unknown[DOC_KEY].as_array().unwrap();
            for slot in [0, 1, 2, 4] {
                assert_eq!(entries[slot], raw[slot], "{scenario}: untouched slot {slot}");
            }
            assert_eq!(d.unknown[DOC_KEY], raw, "source library stays intact");
            let brushes = vectorcraft_brush::library(&plate);
            assert_eq!(brushes[1].name, "Mask", "updated brush keeps its slot");
            assert_eq!(entries.len(), if scenario == "copied" { 6 } else { 5 });
            if matches!(scenario, "untouched" | "missing-image") {
                assert_eq!(plate.unknown[DOC_KEY], raw, "{scenario}");
            }
            if scenario == "untouched" {
                assert!(!plate.unknown.contains_key(vectorcraft_brush::SEED_NAMES));
                continue;
            }
            for entry in entries[3..].iter().filter(|entry| entry["type"] == "scatter") {
                assert_eq!(entry["futureField"], raw[3]["futureField"]);
                assert_eq!(
                    entry["art"]["mask"]["art"]["kind"]["children"][0]["futureNodeField"],
                    raw[3]["art"]["mask"]["art"]["kind"]["children"][0]["futureNodeField"]
                );
            }
            if scenario == "copied" {
                assert_ne!(brushes[2].name, "Mask.opacity-mask");
                assert_ne!(brushes[2].name, "Mask.opacity-mask.2");
                assert_eq!(plate.unknown[vectorcraft_brush::SEED_NAMES]["Mask.opacity-mask.2"], 17);
                let first = brushes[1].art()[0];
                let copy = brushes[2].art()[0];
                assert_ne!(copy.id, first.id);
                assert_ne!(copy.extras().mask.as_ref().unwrap().art.id, first.extras().mask.as_ref().unwrap().art.id);
            }
            assert_brush_mask_pixels(&plate, &brushes[1..], &source_key, &original, scenario == "missing-image");
        }
    }

    fn assert_brush_mask_pixels(plate: &Document, brushes: &[vectorcraft_brush::Brush], source_key: &str, original: &ImageBlob, missing: bool) {
        for brush in brushes {
            let mask = brush.art()[0].extras().mask.as_ref().unwrap();
            let NodeKind::Image(im) = &mask.art.children().unwrap()[0].kind else { panic!("image mask") };
            if missing {
                assert_eq!(im.key, source_key);
                assert!(!plate.images.contains_key(&im.key));
            } else {
                assert_ne!(im.key, source_key);
                assert_eq!(&plate.images[&im.key], original);
            }
        }
    }

    fn insert_brush_mask(d: &mut Document) {
        use vectorcraft_doc::OpacityMask;

        let mut mask_art = Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)),
            vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
        );
        for item in &mut mask_art.appearance.items {
            if let AppearanceItem::Stroke(stroke) = item {
                stroke.brush = Some("Mask".into());
            }
        }
        let mut owner = Node::group(d.alloc_id(), vec![]);
        owner.extras_mut().mask = Some(Box::new(OpacityMask::new(mask_art, true)));
        d.insert(d.default_layer(), 0, owner).unwrap();
    }

    #[test]
    fn preparing_a_brush_mask_leaves_other_brush_image_ids_alone() {
        use vectorcraft_brush::{Brush, BrushKind, DOC_KEY, Scatter};
        use vectorcraft_doc::{NodeId, OpacityMask};

        let mut doc = separation_report("/DeviceGray", 2, 8, "", "0080", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
        let mut image = None;
        doc.walk(|node| {
            if matches!(node.kind, NodeKind::Image(_)) {
                image = Some(node.clone());
            }
        });
        let mut image = image.unwrap();
        image.id = NodeId(0);
        let source = image.clone();
        let masked = Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(OpacityMask::new(image, true))));
        let scatter = |name: &str, art| Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
        let mut plain = to_value(scatter("Plain", source)).unwrap();
        plain["futureField"] = serde_json::json!({"keep": true});
        let raw = serde_json::json!([plain, scatter("Masked", masked)]);
        doc.unknown.insert(DOC_KEY.into(), raw.clone());
        let plate = Separator::new(&doc, &PrintSettings::default(), false).plate("Black");
        assert_ne!(plate.unknown[DOC_KEY][1], raw[1], "the masked brush was prepared");
        assert_eq!(plate.unknown[DOC_KEY][0], raw[0], "the other brush is unchanged");
    }

    #[test]
    fn opacity_mask_text_frame_uses_a_private_image_brush() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::{NodeId, OpacityMask, TextKind, TextObject};

        let mut doc = separation_report("/DeviceGray", 2, 8, "", "0080", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
        let mut image = None;
        doc.walk(|node| {
            if matches!(node.kind, NodeKind::Image(_)) {
                image = Some(node.clone());
            }
        });
        let mut image = image.unwrap();
        image.id = NodeId(0);
        let NodeKind::Image(im) = &image.kind else { panic!("brush image") };
        let source_key = im.key.clone();
        let brush = Brush { name: "Image brush".into(), kind: BrushKind::Scatter(Scatter { art: image, ..Default::default() }) };
        vectorcraft_brush::store(&mut doc, &[brush]);

        let id = doc.alloc_id();
        let mut visible = brush_line(id, Paint::solid(Color::BLACK), "Image brush");
        let mut text = TextObject::point(craft_geom::Point::ZERO, "", Default::default());
        text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0)) };
        text.type_path_paint = Some(Box::new((*visible.appearance).clone()));
        let frame = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        visible.extras_mut().mask = Some(Box::new(OpacityMask::new(frame, true)));
        doc.insert(doc.default_layer(), 0, visible).unwrap();

        let plate = Separator::new(&doc, &PrintSettings::default(), false).plate("Black");
        let visible = plate.node(id).unwrap();
        assert_eq!(visible.appearance.stroke().unwrap().brush.as_deref(), Some("Image brush"));
        let frame = visible.extras().mask.as_ref().unwrap().art.type_path_shape().unwrap();
        let private = frame.appearance.stroke().unwrap().brush.as_deref().unwrap();
        assert_ne!(private, "Image brush");
        let brush = vectorcraft_brush::find(&plate, private).unwrap();
        let NodeKind::Image(im) = &brush.art()[0].kind else { panic!("private brush image") };
        assert_ne!(im.key, source_key);
        assert_eq!(plate.images[&im.key], doc.images[&source_key]);
    }

    #[test]
    fn opacity_mask_symbol_copies_reserve_all_metadata_keys() {
        use vectorcraft_doc::{NodeId, OpacityMask};

        for (field, value) in [
            (SYMBOL_REGISTRATION, serde_json::json!([0, 0])),
            (SYMBOL_EXPORT_TYPE, serde_json::json!("graphic")),
            (SYMBOL_NINE_SLICE, serde_json::json!({"future": true})),
            (SYMBOL_PIXEL_ALIGNED, serde_json::json!(true)),
            (SYMBOL_SIZES, serde_json::json!([22, 33])),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let original_id = doc.alloc_id();
            doc.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(Node::group(original_id, vec![])), dynamic: false });
            let metadata = serde_json::json!({"Mark.opacity-mask": value, "Mark": value});
            doc.unknown.insert(field.into(), metadata.clone());
            let mut owner = Node::group(doc.alloc_id(), vec![]);
            let mask = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
            owner.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            doc.insert(doc.default_layer(), 0, owner).unwrap();
            let plate = Separator::new(&doc, &PrintSettings::default(), false).plate("Black");
            let copy = &plate.symbols[1];
            assert_ne!(copy.name, "Mark.opacity-mask", "{field}");
            assert_eq!(plate.unknown[field]["Mark.opacity-mask"], metadata["Mark.opacity-mask"]);
            assert_eq!(plate.unknown[field][&copy.name], metadata["Mark"]);
        }
    }

    /// A Template Repeater finds the source of an area by its name, which for an unnamed instance is its
    /// symbol's. A source that draws a copy of the symbol on a plate takes that name.
    #[test]
    fn a_repeaters_source_keeps_its_template_name_on_a_symbol_copy() {
        use vectorcraft_doc::{Appearance, NodeId, OpacityMask, RepeatSpec};

        for masked in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let shape = |side: f64| craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, side, side));
            let square = |id: NodeId, side: f64| Node::path(id, shape(side), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let art = Arc::new(square(doc.alloc_id(), 10.0));
            doc.symbols.push(Symbol { name: "Star".into(), art, dynamic: false });
            let source = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY });
            let boundary = Arc::new(square(doc.alloc_id(), 50.0));
            let spec = RepeatSpec::repeater(vec![Arc::new(source)], boundary);
            let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
            let owner = if masked {
                let mut owner = Node::group(doc.alloc_id(), vec![]);
                owner.extras_mut().mask = Some(Box::new(OpacityMask::new(repeat, true)));
                owner
            } else {
                repeat.isolate = true;
                repeat
            };
            doc.insert(doc.default_layer(), 0, owner).unwrap();
            let plate = Separator::new(&doc, &PrintSettings::default(), false).plate("Black");
            let mut sources = vec![];
            for layer in &plate.layers {
                vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| {
                    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                        sources.push((symbol.clone(), n.name.clone()));
                    }
                });
            }
            let copy = if masked { "Star.opacity-mask" } else { "Star.isolated" };
            assert_eq!(sources, [(copy.to_owned(), Some("Star".to_owned()))], "masked: {masked}");
        }
    }

    #[test]
    fn opacity_mask_resources_keep_source_art_at_the_id_ceiling() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
        use vectorcraft_doc::{Appearance, NodeId, OpacityMask};

        for next in [(1 << 62) - 1, 1 << 62] {
            let mut doc = Document::new(100.0, 100.0);
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
            let symbol_child = Arc::new(Node::path(doc.alloc_id(), shape.clone(), Appearance::basic(red.clone(), Paint::None, 0.0)));
            let symbol_art = Arc::new(Node::group(doc.alloc_id(), vec![symbol_child]));
            doc.symbols.push(Symbol { name: "Mark".into(), art: symbol_art, dynamic: false });
            let tile = Arc::new(Node::path(doc.alloc_id(), shape.clone(), Appearance::basic(red.clone(), Paint::None, 0.0)));
            doc.patterns.push(PatternDef::new("Tile", vec![tile]));
            let brush_art = Node::path(doc.alloc_id(), shape.clone(), Appearance::basic(red.clone(), Paint::None, 0.0));
            vectorcraft_brush::store(
                &mut doc,
                &[Brush { name: "Stroke".into(), kind: BrushKind::Art(ArtBrush { art: brush_art, ..Default::default() }) }],
            );
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
            let paint = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
            let mut traced = Node::path(doc.alloc_id(), shape, Appearance::basic(paint, red.clone(), 1.0));
            for item in &mut traced.appearance.items {
                if let AppearanceItem::Stroke(stroke) = item {
                    stroke.brush = Some("Stroke".into());
                }
            }
            let mask = Node::group(NodeId(0), vec![Arc::new(instance), Arc::new(traced)]);
            let id = doc.alloc_id();
            doc.insert(doc.default_layer(), 0, Node::group(id, vec![]).with_mask(Some(Box::new(OpacityMask::new(mask, true))))).unwrap();
            doc.raise_next_id(next);
            let plate = Separator::new(&doc, &PrintSettings::default(), false).plate("Cyan");
            let mask = &plate.node(id).unwrap().extras().mask.as_ref().unwrap().art;
            let children = mask.children().unwrap();
            let NodeKind::SymbolInstance { symbol, .. } = &children[0].kind else { panic!("symbol mask") };
            let Paint::Pattern { pattern, .. } = children[1].appearance.fill_paint() else { panic!("pattern mask") };
            let brush = children[1]
                .appearance
                .items
                .iter()
                .find_map(|item| match item {
                    AppearanceItem::Stroke(stroke) => stroke.brush.as_deref(),
                    _ => None,
                })
                .unwrap();
            assert_ne!(symbol, "Mark");
            assert_ne!(pattern, "Tile");
            assert_ne!(brush, "Stroke");
            let symbol = plate.symbols.iter().find(|definition| definition.name == *symbol).unwrap();
            let tile = &plate.pattern(&pattern).unwrap().art[0];
            let brush = vectorcraft_brush::find(&plate, brush).unwrap();
            assert_eq!(symbol.art.children().unwrap()[0].appearance.fill_paint(), red);
            assert_eq!(tile.appearance.fill_paint(), red);
            assert_eq!(brush.art()[0].appearance.fill_paint(), red);
            let mut ids = BTreeSet::new();
            plate.visit_stored(|node, _| assert!(ids.insert(node.id), "copied art needs a distinct ID"));
            for brush in vectorcraft_brush::library(&plate) {
                for art in brush.art() {
                    assert!(ids.insert(art.id), "copied brush art needs a distinct ID");
                }
            }
        }
    }

    #[test]
    fn opacity_mask_placed_art_keeps_source_pixels() {
        use vectorcraft_doc::placed_document::{PageBox, RESOURCE_PREFIX, prime};
        use vectorcraft_doc::{LinkInfo, NodeId, OpacityMask, PlacedDocument};

        for scenario in ["readable", "missing", "unreadable", "brush-only"] {
            let mut doc = Document::new(100.0, 100.0);
            let source = separation_report("/DeviceRGB", 2, 8, "", "FF00000000FF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut image = None;
            source.walk(|node| {
                if let NodeKind::Image(im) = &node.kind {
                    image = Some(im.key.clone());
                }
            });
            let image = image.unwrap();
            let blob = source.images[&image].clone();
            let key = format!("print-placed-mask-{scenario}");
            let placed = PlacedDocument {
                link: LinkInfo::new("print-placed-mask.pdf"),
                key: key.clone(),
                bounding: false,
                page_box: PageBox::Crop,
                width: 100.0,
                height: 100.0,
                xf: craft_geom::Affine::IDENTITY,
                placement: Default::default(),
            };
            let placement = |id| Node::new(id, NodeKind::PlacedDocument(Box::new(placed.clone())));
            if scenario != "missing" {
                let file = ImageBlob::new("application/pdf", vec![1, 2, 3]);
                if matches!(scenario, "readable" | "brush-only") {
                    let art = Node::group(NodeId(0), source.layers.clone());
                    prime(&placed, file.bytes.clone(), (source, art, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)));
                }
                doc.images.insert(key.clone(), file);
            }
            let shared = format!("{RESOURCE_PREFIX}{key}/{image}");
            let taken = format!("{RESOURCE_PREFIX}{key}.opacity-mask/{image}");
            let unrelated = ImageBlob::new("application/json", vec![9, 8, 7]);
            doc.images.insert(taken.clone(), unrelated.clone());
            if scenario == "brush-only" {
                use vectorcraft_brush::{Brush, BrushKind, Scatter};
                let art = Node::group(NodeId(0), vec![]).with_mask(Some(Box::new(OpacityMask::new(placement(NodeId(0)), true))));
                let brush = Brush { name: "Placed Mask".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
                vectorcraft_brush::store(&mut doc, &[brush]);
                let line = brush_line(doc.alloc_id(), Paint::solid(Color::BLACK), "Placed Mask");
                doc.insert(doc.default_layer(), 0, line).unwrap();
                let plate = super::super::plate_document(&doc, &PrintSettings::default(), "SpotRed");
                assert!(plate.mounted_art.is_empty());
                assert_eq!(plate.images[&taken], unrelated);
                let brushes = vectorcraft_brush::library(&plate);
                let mask = &brushes[0].art()[0].extras().mask.as_ref().unwrap().art;
                assert_placed_mask_samples(&plate, mask, &shared, &blob);
                continue;
            }
            let artwork = doc.alloc_id();
            doc.insert(doc.default_layer(), 0, placement(artwork)).unwrap();
            let owner_id = doc.alloc_id();
            let owner = Node::group(owner_id, vec![]).with_mask(Some(Box::new(OpacityMask::new(placement(NodeId(0)), true))));
            doc.insert(doc.default_layer(), 0, owner).unwrap();
            let plate = super::super::plate_document(&doc, &PrintSettings::default(), "SpotRed");
            assert!(matches!(plate.node(artwork).unwrap().kind, NodeKind::PlacedDocument(_)));
            assert_eq!(plate.images[&taken], unrelated);
            let mask = &plate.node(owner_id).unwrap().extras().mask.as_ref().unwrap().art;
            if scenario == "readable" {
                assert_placed_mask_samples(&plate, mask, &shared, &blob);
            } else {
                assert!(matches!(mask.kind, NodeKind::PlacedDocument(_)));
            }
        }
    }

    #[test]
    fn links_used_by_a_brush_inside_a_brush_mask_keep_source_pixels() {
        use craft_geom::Affine;
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::{NodeId, OpacityMask};

        let mut doc = Document::new(100.0, 100.0);
        let source = separation_report("/DeviceRGB", 2, 8, "", "FF00000000FF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
        let (image, blob) = source.images.iter().next().unwrap();
        let shared = format!("{}nested-brush-mask-link/{image}", vectorcraft_doc::placed_document::RESOURCE_PREFIX);
        let blob = blob.clone();
        let art = Node::group(NodeId(0), source.layers.clone());
        let bounds = doc.artboards[0].rect;
        let placed = place_brush_file(&mut doc, "nested-brush-mask-link", Affine::IDENTITY, (source, art, bounds));
        let inner = Brush { name: "Inner".into(), kind: BrushKind::Scatter(Scatter { art: placed, ..Default::default() }) };
        let mask = brush_line(NodeId(0), Paint::solid(Color::BLACK), &inner.name);
        let art = Node::group(NodeId(0), vec![]).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        let outer = Brush { name: "Outer".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
        let line = brush_line(doc.alloc_id(), Paint::solid(Color::BLACK), &outer.name);
        doc.insert(doc.default_layer(), 0, line).unwrap();
        vectorcraft_brush::store(&mut doc, &[outer, inner]);

        let plate = super::super::plate_document(&doc, &PrintSettings::default(), "SpotRed");
        assert!(plate.prepared_placement("nested-brush-mask-link"));
        let outer = vectorcraft_brush::find(&plate, "Outer").unwrap();
        let mask = &outer.art()[0].extras().mask.as_ref().unwrap().art;
        let inner = vectorcraft_brush::find(&plate, mask.appearance.stroke().unwrap().brush.as_deref().unwrap()).unwrap();
        assert_placed_mask_samples(&plate, inner.art()[0], &shared, &blob);
    }

    fn assert_placed_mask_samples(plate: &Document, mask: &Node, shared: &str, blob: &ImageBlob) {
        assert_ne!(&plate.images[shared], blob);
        let mut preserved = vec![];
        let NodeKind::PlacedDocument(placed) = &mask.kind else { panic!("the mask keeps its linked document") };
        for art in placed.art_in(mask, Some(plate)) {
            art.walk(&mut |node| {
                if let NodeKind::Image(im) = &node.kind {
                    preserved.push(&plate.images[&im.key]);
                }
            });
        }
        assert_eq!(preserved, [blob]);
    }

    /// Every plate takes a dense pattern's color from the same row of its art: a row that overprints
    /// without the plate's ink still counts there, and one that never had a paint doesn't.
    #[test]
    fn plates_take_the_stand_in_paint_of_a_pattern_from_one_row() {
        use vectorcraft_doc::{Appearance, NodeId};

        let square = |id: u64, paint: Paint, overprint: bool| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut n = Node::path(NodeId(id), shape, Appearance::basic(paint, Paint::None, 0.0));
            n.appearance.fill_mut().unwrap().overprint = overprint;
            Arc::new(n)
        };
        let ink = |c: f32, m: f32| Paint::solid(Color::cmyk(c, m, 0.0, 0.0));
        let mut d = Document::new(100.0, 100.0);
        d.color_mode = ColorMode::Cmyk;
        d.patterns
            .push(PatternDef::new("Tile", vec![square(901, Paint::None, true), square(902, ink(1.0, 0.0), true), square(903, ink(0.0, 1.0), false)]));
        let separator = Separator::new(&d, &PrintSettings::default(), false);
        let stand_in = |plate: &str| separator.plate(plate).pattern("Tile").unwrap().stand_in_paint(true, &|_| false);
        let cyan = stand_in("Cyan").unwrap();
        assert!(cyan.overprint && matches!(cyan.paint, Paint::Solid { .. }), "{cyan:?}");
        let magenta = stand_in("Magenta").unwrap();
        assert!(magenta.overprint && magenta.paint.is_none(), "{magenta:?}");
    }

    /// The paint kept for a pattern whose art became an image separates as the art it is from does: with its
    /// inks on their plates, those that a gradient stop mixes too, and still overprinting on the others, also
    /// where a gradient starts in the white that Discard White Overprint knocks out of a solid paint.
    #[test]
    fn plates_separate_the_stand_in_paint_kept_for_a_pattern() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Swatch};
        use vectorcraft_doc::{Appearance, NodeId};

        let plates = |tile: &PatternDef| {
            let mut d = Document::new(100.0, 100.0);
            d.color_mode = ColorMode::Cmyk;
            d.setup.discard_white_overprint = true;
            let orange = Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0));
            d.swatches.push(Swatch { name: "Ink".into(), paint: orange, global: true, spot: true });
            d.patterns.push(tile.clone());
            let separator = Separator::new(&d, &PrintSettings::default(), false);
            ["Cyan", "Magenta", "Ink"].map(|plate| separator.plate(plate).pattern("Tile").unwrap().stand_in_paint(true, &|_| false).unwrap())
        };
        let (swatch, plated) = (Some("Ink".into()), Some([0.5, 0.0, 0.0, 0.0]));
        let mix = GradientStop { swatch, tint: 0.5, plates: plated, ..GradientStop::new(0.0, Color::cmyk(0.5, 0.3, 0.5, 0.0)) };
        let ramp = |stops: Vec<GradientStop>| Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let mixed = ramp(vec![mix.clone(), GradientStop { offset: 1.0, ..mix }]);
        let [white, magenta] = [0.0, 1.0].map(|m| GradientStop::new(m, Color::cmyk(0.0, m, 0.0, 0.0)));
        for (paint, inked) in [
            (Paint::solid(Color::cmyk(0.5, 0.0, 0.0, 0.0)), [true, false, false]),
            (mixed, [true, false, true]),
            (ramp(vec![white, magenta]), [false, true, false]),
        ] {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut square = Node::path(NodeId(901), shape, Appearance::basic(paint, Paint::None, 0.0));
            square.appearance.fill_mut().unwrap().overprint = true;
            let drawn = PatternDef::new("Tile", vec![Arc::new(square)]);
            let mut kept = drawn.clone();
            kept.stand_in_art = drawn.art_to_stand_in(&|_| false);
            kept.art.clear();
            let expected = plates(&drawn);
            let looks = expected.each_ref().map(|found| (!found.paint.is_none(), found.overprint));
            assert_eq!(looks, inked.map(|ink| (ink, true)), "{expected:?}");
            assert_eq!(plates(&kept), expected);
        }
    }

    /// The overprinting fill of a clipping path counts on the plates it puts no ink on too, before the
    /// art it clips.
    #[test]
    fn plates_take_the_stand_in_paint_of_a_clipping_path_from_one_row() {
        use vectorcraft_doc::{Appearance, NodeId};

        let square = |id: u64, color: Color, overprint: bool| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut n = Node::path(NodeId(id), shape, Appearance::basic(Paint::solid(color), Paint::None, 0.0));
            n.appearance.fill_mut().unwrap().overprint = overprint;
            Arc::new(n)
        };
        let children = vec![square(901, Color::cmyk(1.0, 0.0, 0.0, 0.0), true), square(902, Color::cmyk(0.0, 1.0, 0.0, 0.0), false)];
        let mut d = Document::new(100.0, 100.0);
        d.color_mode = ColorMode::Cmyk;
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(Node::new(NodeId(903), NodeKind::Group { children, clip: true }))]));
        let separator = Separator::new(&d, &PrintSettings::default(), false);
        let stand_in = |plate: &str| separator.plate(plate).pattern("Tile").unwrap().stand_in_paint(true, &|_| false).unwrap();
        assert!(matches!(stand_in("Cyan").paint, Paint::Solid { .. }));
        let magenta = stand_in("Magenta");
        assert!(magenta.overprint && magenta.paint.is_none(), "{magenta:?}");
    }

    /// An overprinting gradient whose stops are all at 0% opacity shows on no plate, so each plate
    /// takes a dense pattern's color from the row after it. In a symbol, whose instances can give the
    /// row a paint, it keeps its overprint.
    #[test]
    fn plates_skip_a_clear_gradient_for_the_stand_in_paint_of_a_pattern() {
        use vectorcraft_color::{Gradient, GradientPaint};
        use vectorcraft_doc::{Appearance, NodeId};

        let square = |id: u64, paint: Paint| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut n = Node::path(NodeId(id), shape, Appearance::basic(paint, Paint::None, 0.0));
            n.appearance.fill_mut().unwrap().overprint = true;
            Arc::new(n)
        };
        let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        for opacity in [0.0, 1.0] {
            let stops = [0.0, 1.0].map(|at| GradientStop { opacity, ..GradientStop::new(at, cyan) }).to_vec();
            let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            let mut d = Document::new(100.0, 100.0);
            d.color_mode = ColorMode::Cmyk;
            let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Ramp".into(), art: square(903, ramp.clone()), dynamic: true });
            d.patterns.push(PatternDef::new("Tile", vec![square(901, ramp), square(902, magenta)]));
            let separator = Separator::new(&d, &PrintSettings::default(), false);
            let plate = separator.plate("Black");
            let fill = plate.symbols[0].art.appearance.fill().unwrap();
            assert!(fill.overprint && fill.paint.is_none(), "the symbol's fill at {opacity}: {fill:?}");
            let blank = |plate: &str| separator.plate(plate).pattern("Tile").unwrap().stand_in_paint(true, &|_| false).unwrap().paint.is_none();
            // The magenta square puts no ink on the cyan plate, and the visible gradient none on the magenta one.
            assert_eq!([blank("Cyan"), blank("Magenta")], [opacity == 0.0, opacity > 0.0], "at {opacity}");
        }
    }

    /// A symbol instance can give a paint to a fill, a stroke or a brushed stroke that has none in the
    /// symbol, so each keeps its overprint on the plates. A row in a pattern's tile stops overprinting.
    #[test]
    fn a_row_without_a_paint_keeps_its_overprint_on_plates_outside_pattern_tiles() {
        use vectorcraft_doc::{Appearance, NodeId, Symbol};

        let art = |brush: bool| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut n = Node::path(NodeId(901), shape, Appearance::basic(Paint::None, Paint::None, 2.0));
            for i in &mut n.appearance.items {
                *i.overprint_mut() = true;
                if let AppearanceItem::Stroke(st) = i
                    && brush
                {
                    st.brush = Some("Custom".into());
                }
            }
            Arc::new(n)
        };
        let mut d = Document::new(100.0, 100.0);
        d.color_mode = ColorMode::Cmyk;
        let tip = vectorcraft_brush::ArtBrush { art: (*art(false)).clone(), ..Default::default() };
        vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Custom".into(), kind: vectorcraft_brush::BrushKind::Art(tip) }]);
        for (name, brush) in [("Plain", false), ("Brushed", true)] {
            d.symbols.push(Symbol { name: name.into(), art: art(brush), dynamic: true });
            d.patterns.push(PatternDef::new(name, vec![art(brush)]));
        }
        let plate = Separator::new(&d, &PrintSettings::default(), false).plate("Black");
        let overprints = |n: &Node| n.appearance.items.iter().map(|i| (i.is_fill(), i.overprint())).collect::<Vec<_>>();
        for name in ["Plain", "Brushed"] {
            let symbol = plate.symbols.iter().find(|s| s.name == name).unwrap();
            assert_eq!(overprints(&symbol.art), [(true, true), (false, true)], "symbol {name}");
            assert_eq!(overprints(&plate.pattern(name).unwrap().art[0]), [(true, false), (false, false)], "pattern {name}");
        }
    }

    #[test]
    fn an_unused_brush_placement_cannot_resolve_a_white_fills_swatch() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::Appearance;

        let mut d = Document::new(100.0, 100.0);
        d.setup.discard_white_overprint = true;
        let bounds = d.artboards[0].rect;
        let background = Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(d.default_layer(), 0, background).unwrap();
        let white = Paint::Solid { color: Color::WHITE, swatch: Some("Proof".into()), tint: 1.0 };
        let mut patch = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)), Appearance::basic(white, Paint::None, 0.0));
        if let AppearanceItem::Fill(fill) = &mut patch.appearance.items[0] {
            fill.overprint = true;
        }
        d.insert(d.default_layer(), 1, patch).unwrap();
        let mut linked = Document::new(100.0, 100.0);
        linked.swatches.push(vectorcraft_color::Swatch { name: "Proof".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
        let art = Node::group(linked.alloc_id(), vec![]);
        let tip = place_brush_file(&mut d, "unused-proof-brush", Affine::IDENTITY, (linked, art, bounds));
        vectorcraft_brush::store(&mut d, &[Brush { name: "Unused".into(), kind: BrushKind::Scatter(Scatter { art: tip, ..Default::default() }) }]);
        let plate = crate::print::plate_document(&d, &process_plate("Black"), "Black");
        let pixels = vectorcraft_testkit::raster::render_artboard(&plate);
        assert!(pixels.over_white(50, 50)[0] > 240, "the paper-white fill knocks out the Black plate");
        assert!(pixels.over_white(20, 20)[0] < 32, "the backdrop carries Black ink outside the fill");
    }

    #[test]
    fn repeated_placed_masks_share_the_link_and_its_own_brush_library_across_plates() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
        use vectorcraft_doc::placed_document::{PageBox, prime};
        use vectorcraft_doc::{LinkInfo, NodeId, OpacityMask, PlacedDocument};

        let bounds = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        let rect = |id, color| {
            Node::path(id, craft_geom::shapes::rectangle(bounds), vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0))
        };
        let brush = |color| Brush {
            name: "Custom".into(),
            kind: BrushKind::Art(ArtBrush {
                art: Node::path(
                    NodeId(0),
                    craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0)),
                    vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0),
                ),
                colorization: Colorization::None,
                ..Default::default()
            }),
        };
        let mut linked = Document::new(100.0, 100.0);
        vectorcraft_brush::store(&mut linked, &[brush(Color::WHITE)]);
        let mut stroke = Node::path(
            linked.alloc_id(),
            craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&[(10.0, 50.0).into(), (90.0, 50.0).into()], false)]),
            vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 22.0),
        );
        for item in &mut stroke.appearance.items {
            if let AppearanceItem::Stroke(style) = item {
                style.brush = Some("Custom".into());
            }
        }
        let linked_art = Node::group(NodeId(0), vec![Arc::new(stroke)]);
        let placed = PlacedDocument {
            link: LinkInfo::new("placed-with-brush.vectorcraft"),
            key: "repeated-placed-mask-brush".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 100.0,
            height: 100.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut doc = Document::new(100.0, 100.0);
        vectorcraft_brush::store(&mut doc, &[brush(Color::BLACK)]);
        let blob = ImageBlob::new("application/json", vec![1, 2, 3]);
        prime(&placed, blob.bytes.clone(), (linked, linked_art, bounds));
        doc.images.insert(placed.key.clone(), blob);
        let owner_ids: Vec<_> = (0..32)
            .map(|i| {
                let id = doc.alloc_id();
                let art = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placed.clone())));
                let owner = rect(id, Color::cmyk(0.0, 0.0, 0.0, 1.0)).with_mask(Some(Box::new(OpacityMask::new(art, true))));
                doc.insert(doc.default_layer(), i, owner).unwrap();
                id
            })
            .collect();
        let settings = PrintSettings::default();
        let prepared = super::super::printed_document(&doc, &settings);
        let source = prepared.mounted_placement(&placed).unwrap();
        let separator = Separator::new(&prepared, &settings, false);
        let mut seen_keys = BTreeSet::new();
        for ink in ["Cyan", "Black"] {
            let plate = separator.plate(ink);
            if ink == "Black" {
                let pixels = vectorcraft_testkit::raster::render_region(&plate, bounds, 1.0);
                assert!(pixels.over_white(50, 50)[0] < pixels.over_white(50, 10)[0], "the linked white brush reveals the center of the black plate");
            }
            for id in &owner_ids {
                let mask = &plate.node(*id).unwrap().extras().mask.as_ref().unwrap().art;
                let NodeKind::PlacedDocument(mask_link) = &mask.kind else { panic!("mask art was copied into the plate") };
                seen_keys.insert(mask_link.key.clone());
                let read = plate.mounted_placement(mask_link).unwrap();
                assert!(Arc::ptr_eq(source, read), "placements reuse the linked artwork and resource scope");
            }
        }
        assert_eq!(seen_keys.len(), 1, "one private link for all the occurrences and plates");

        let settings = black_plate_settings();
        let report = crate::print(&doc, &crate::PrintOptions { settings, ..Default::default() }).unwrap();
        let imported = crate::import(&report.bytes).unwrap();
        let pixels = vectorcraft_testkit::raster::render_region(&imported, bounds, 1.0);
        assert!(pixels.over_white(50, 50)[0] < pixels.over_white(50, 10)[0], "the exported Black plate uses the linked white brush");
    }

    fn black_plate_settings() -> PrintSettings {
        serde_json::from_value(serde_json::json!({
            "placement": {"origin": "topLeft"},
            "autoRotate": false,
            "output": {
                "mode": "separations",
                "inks": [
                    {"name": "Cyan", "print": false},
                    {"name": "Magenta", "print": false},
                    {"name": "Yellow", "print": false}
                ]
            }
        }))
        .unwrap()
    }

    fn linked_brush_art(brush: vectorcraft_brush::Brush, in_symbol: bool) -> (Document, Node, craft_geom::Rect) {
        use vectorcraft_doc::{Appearance, NodeId, StrokeLayer};
        let bounds = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut linked = Document::new(100.0, 100.0);
        vectorcraft_brush::store(&mut linked, std::slice::from_ref(&brush));
        let mut style = StrokeLayer::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
        style.brush = Some(brush.name);
        let appearance = Appearance { items: vec![AppearanceItem::Stroke(style)], ..Default::default() };
        let path = craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&[(10.0, 50.0).into(), (90.0, 50.0).into()], false)]);
        let stroke = Node::path(linked.alloc_id(), path, appearance);
        let art = if in_symbol {
            linked.symbols.push(Symbol { name: "Line".into(), art: Arc::new(stroke), dynamic: false });
            Node::new(linked.alloc_id(), NodeKind::SymbolInstance { symbol: "Line".into(), xf: craft_geom::Affine::IDENTITY })
        } else {
            stroke
        };
        (linked, Node::group(NodeId(0), vec![Arc::new(art)]), bounds)
    }

    fn place_brush_file(doc: &mut Document, key: &str, transform: craft_geom::Affine, source: (Document, Node, craft_geom::Rect)) -> Node {
        use vectorcraft_doc::placed_document::{PageBox, prime};
        let placed = PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("brush.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: source.2.width(),
            height: source.2.height(),
            xf: transform,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        prime(&placed, blob.bytes.clone(), source);
        doc.images.insert(key.into(), blob);
        Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)))
    }

    fn file_in_drawn_brush(key: &str, file: Document, art: Arc<Node>) -> Document {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};

        let mut doc = Document::new(100.0, 100.0);
        let bounds = file.artboards[0].rect;
        let art = Node::group(vectorcraft_doc::NodeId(0), vec![art]);
        let placed = place_brush_file(&mut doc, key, craft_geom::Affine::IDENTITY, (file, art, bounds));
        let brush = Brush { name: "Drawn".into(), kind: BrushKind::Scatter(Scatter { art: placed, ..Default::default() }) };
        vectorcraft_brush::store(&mut doc, &[brush]);
        let line = brush_line(doc.alloc_id(), Paint::solid(Color::BLACK), "Drawn");
        doc.insert(doc.default_layer(), 0, line).unwrap();
        doc
    }

    #[test]
    fn overprint_black_reaches_a_file_drawn_by_a_brush() {
        let key = "overprint-black-in-brush-file";
        let black = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 0.0, 1.0), false);
        let doc = file_in_drawn_brush(key, Document::new(100.0, 100.0), black);
        let mut settings = process_plate("Black");
        for enabled in [true, false] {
            settings.output.overprint_black = enabled;
            let printed = super::super::printed_document(&doc, &settings);
            assert!(printed.used_placed_art().is_empty());
            let art = printed.placed_art_of(key).unwrap();
            let fill = art.children().unwrap()[0].appearance.fill().unwrap();
            assert_eq!(fill.overprint, enabled);
            assert_eq!(printed.replaced_placed_art().iter().any(|(name, _)| name == key), enabled);
        }
    }

    #[test]
    fn composite_overprints_reach_a_file_drawn_by_a_brush() {
        let key = "composite-overprint-in-brush-file";
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        let doc = file_in_drawn_brush(key, Document::new(100.0, 100.0), yellow);
        for (how, overprint, blend) in
            [("preserve", true, BlendMode::Normal), ("simulate", false, BlendMode::Darken), ("discard", false, BlendMode::Normal)]
        {
            let settings: PrintSettings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": how}})).unwrap();
            let printed = super::super::printed_document(&doc, &settings);
            assert!(printed.used_placed_art().is_empty(), "{how}: only the brush shows the file");
            let art = printed.placed_art_of(key).unwrap();
            let fill = art.children().unwrap()[0].appearance.fill().unwrap();
            assert_eq!((fill.overprint, fill.blend), (overprint, blend), "{how}");
        }
    }

    /// Simulated overprints go by the marks that a brush has of its own, whatever the paint of its stroke: a color leaves
    /// the black below it, and a white that Discard White Overprint knocks out covers it, half opaque too.
    #[test]
    fn simulated_overprints_go_by_the_marks_of_a_brush() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
        use vectorcraft_doc::NodeId;
        use vectorcraft_testkit::raster::{render_artboard, render_artboard_overprints};

        let filled =
            |id: NodeId, area: Rect, color: Color| Node::path(id, shapes::rectangle(area), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let [white, yellow, black] = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)].map(|(y, k)| Color::cmyk(0.0, 0.0, y, k));
        // Stretched along the line of the stroke, the white covers its right half.
        let marks = [(0.0, yellow), (40.0, white)].map(|(x, color)| Arc::new(filled(NodeId(0), Rect::new(x, 0.0, 80.0, 10.0), color)));
        let art = ArtBrush { art: Node::group(NodeId(0), marks.to_vec()), colorization: Colorization::None, ..Default::default() };
        let brush = Brush { name: "Marks".into(), kind: BrushKind::Art(art) };
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({
            "placement": {"origin": "topLeft"}, "autoRotate": false, "advanced": {"overprints": "simulate"}
        }))
        .unwrap();
        for (paint, discard_white) in [(white, true), (black, true), (white, false)] {
            let mut doc = Document::new(100.0, 100.0);
            doc.color_mode = ColorMode::Cmyk;
            doc.setup.discard_white_overprint = discard_white;
            vectorcraft_brush::store(&mut doc, std::slice::from_ref(&brush));
            let below = filled(doc.alloc_id(), Rect::new(0.0, 0.0, 100.0, 100.0), black);
            doc.insert(doc.default_layer(), 0, below).unwrap();
            let mut line = brush_line(doc.alloc_id(), Paint::solid(paint), "Marks");
            line.appearance.stroke_mut().unwrap().overprint = true;
            let line_id = line.id;
            doc.insert(doc.default_layer(), 1, line).unwrap();
            let prepared = super::super::printed_document(&doc, &settings);
            for (name, pixels) in [
                ("prepared", render_artboard(&prepared)),
                ("overprint preview", render_artboard_overprints(&prepared)),
                ("file", render_artboard(&printed_plate(&doc, settings.clone()))),
            ] {
                assert!(pixels.over_white(30, 30)[0] < 64, "{name}, {paint:?}: the yellow leaves the black");
                assert_eq!(pixels.over_white(70, 30)[0] > 192, discard_white, "{name}, {paint:?}: the white");
            }
            doc.node_mut(line_id).unwrap().appearance.stroke_mut().unwrap().opacity = 0.5;
            for (name, printed) in
                [("prepared", super::super::printed_document(&doc, &settings).into_owned()), ("file", printed_plate(&doc, settings.clone()))]
            {
                let pixels = render_artboard(&printed);
                assert!(pixels.over_white(30, 30)[0] < 64, "{name}, half opaque, {paint:?}: the yellow leaves the black");
                assert_eq!(pixels.over_white(70, 30)[0] > 96, discard_white, "{name}, half opaque, {paint:?}: the white");
            }
        }
    }

    /// In simulated overprints, an inline graphic or a color glyph of type in a brush leaves the ink below it beside a
    /// white letter, which covers that ink. Without an overprint the picture covers it too.
    #[test]
    fn simulated_overprints_leave_the_ink_below_pictures_in_brush_type() {
        use craft_geom::{Affine, Point, Rect, shapes};
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::{CharStyle, InlineArt, NodeId, TextObject, TextRun};
        use vectorcraft_testkit::raster::render_artboard;
        use vectorcraft_text::FontDb;
        use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, COLOUR_PPEM, colour_bitmap_font_as, colr_alpha_font, solid_png};

        let filled = |id: NodeId, side: f64, color: Color| {
            Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
        };
        let [white, yellow, black] = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)].map(|(y, k)| Color::cmyk(0.0, 0.0, y, k));
        let fonts = FontDb::global();
        let colr = "PDF Brush Overprint COLR";
        let bitmap = "PDF Brush Overprint Bitmap";
        assert!(fonts.add_font(colr_alpha_font(colr, 1.0).unwrap()) > 0);
        let png = solid_png(COLOUR_PPEM.into(), COLOUR_LARGE);
        assert!(fonts.add_font(colour_bitmap_font_as(bitmap, true, &png).unwrap()) > 0);
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({
            "placement": {"origin": "topLeft"}, "autoRotate": false, "advanced": {"overprints": "simulate"}
        }))
        .unwrap();
        for (picture, family, characters, inline) in [
            ("inline graphic", "Source Sans 3", "H".to_string(), true),
            ("COLR glyph", colr, format!("{COLOUR_CHAR}  H"), false),
            ("bitmap glyph", bitmap, format!("{COLOUR_CHAR}  H"), false),
            ("bitmap glyph under a letter", bitmap, format!("{COLOUR_CHAR}H"), false),
        ] {
            let style = CharStyle { font_family: family.into(), size: 8.0, fill: Paint::solid(white), ..Default::default() };
            // Spaces keep the bitmap clear of the letter. Without them the bitmap extends under the left stem.
            let mut text = TextObject::point(Point::new(0.0, 8.0), &characters, style.clone());
            if inline {
                text.runs.insert(0, TextRun::inline(InlineArt::new("Dot"), style));
            }
            let mut doc = Document::new(100.0, 100.0);
            doc.color_mode = ColorMode::Cmyk;
            doc.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(filled(NodeId(0), 10.0, yellow)), dynamic: false });
            let art = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
            let mut scatter = Scatter { art, ..Default::default() };
            let mut line = brush_line(doc.alloc_id(), Paint::solid(white), "Type");
            line.transform(Affine::translate((0.0, 20.0)), false);
            let width = vectorcraft_brush::scatter_art_width_in(&doc, &scatter).unwrap() * line.appearance.stroke().unwrap().width;
            // Copies 80 pt apart put one on the line, in the middle of the page.
            let spacing = 8_000.0 / width;
            scatter.spacing = (spacing, spacing);
            let brush = Brush { name: "Type".into(), kind: BrushKind::Scatter(scatter) };
            vectorcraft_brush::store(&mut doc, std::slice::from_ref(&brush));
            let below = filled(doc.alloc_id(), 100.0, black);
            doc.insert(doc.default_layer(), 0, below).unwrap();
            let line_id = line.id;
            doc.insert(doc.default_layer(), 1, line).unwrap();
            for overprint in [true, false] {
                doc.node_mut(line_id).unwrap().appearance.stroke_mut().unwrap().overprint = overprint;
                let prepared = super::super::printed_document(&doc, &settings).into_owned();
                for (name, printed) in [("prepared", prepared), ("file", printed_plate(&doc, settings.clone()))] {
                    let pixels = render_artboard(&printed);
                    let colors = || (20..80).flat_map(|y| (20..80).map(move |x| (x, y))).map(|(x, y)| pixels.over_white(x, y));
                    let letter = colors().filter(|&[r, g, b]| r.min(g).min(b) > 200).count();
                    let saturated = colors().filter(|&[r, g, b]| r.max(g).max(b) - r.min(g).min(b) > 100).count();
                    assert!((20..1000).contains(&letter), "{picture}, {name}, overprint={overprint}: the white letter on {letter} pixels");
                    assert_eq!(saturated > 20, !overprint, "{picture}, {name}, overprint={overprint}: the picture on {saturated} pixels");
                }
            }
        }
    }

    #[test]
    fn overprint_black_reaches_a_repainted_symbol_in_a_file_drawn_by_a_brush() {
        let key = "overprint-black-symbol-in-brush-file";
        let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        let mut file = Document::new(100.0, 100.0);
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), false);
        file.symbols.push(Symbol { name: "Chip".into(), art: yellow, dynamic: true });
        let kind = NodeKind::SymbolInstance { symbol: "Chip".into(), xf: craft_geom::Affine::IDENTITY };
        let mut chip = Node::new(file.alloc_id(), kind);
        chip.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { fill: Some(Paint::solid(black)), ..Default::default() });
        let doc = file_in_drawn_brush(key, file, Arc::new(chip));
        let mut settings = process_plate("Black");
        settings.output.overprint_black = true;

        let printed = super::super::printed_document(&doc, &settings);
        assert!(printed.used_placed_art().is_empty());
        let art = printed.placed_art_of(key).unwrap();
        let mut overprints = false;
        art.walk(&mut |node| {
            overprints |= matches!(node.kind, NodeKind::Path { .. })
                && node.appearance.fill().is_some_and(|fill| fill.overprint && fill.paint.color() == Some(black));
        });
        assert!(overprints, "the repainted black path overprints");
    }

    #[test]
    fn a_file_drawn_by_a_brush_reports_an_unusable_image_profile() {
        let mut file = Document::new(100.0, 100.0);
        // The TIFF stores the CMYK tag, but the profile header is incomplete.
        let mut icc = [0; 128];
        icc[16..20].copy_from_slice(b"CMYK");
        let inks = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![0, 0, 0, 255]).unwrap();
        file.images.insert("image".into(), inks.into_cmyk_tiff(Some(&icc), None).unwrap());
        let image = vectorcraft_doc::ImageObject {
            key: "image".into(),
            width: 1,
            height: 1,
            xf: craft_geom::Affine::scale(20.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let art = Arc::new(Node::new(file.alloc_id(), NodeKind::Image(Box::new(image))));
        let doc = file_in_drawn_brush("image-profile-in-brush-file", file, art);
        let settings = process_plate("Black");
        let printed = super::super::printed_document(&doc, &settings);
        let separator = Separator::new(&printed, &settings, false);
        separator.plate("Black");
        assert_eq!(separator.image_warning.get(), Some(crate::output::CMYK_PROFILE_UNUSED));
    }

    /// A 20 pt square with its top left corner at `at`, filled with `color`.
    fn square(at: (f64, f64), color: Color, overprint: bool) -> Arc<Node> {
        let id = vectorcraft_doc::NodeId(1000 + 100 * at.0 as u64 + at.1 as u64);
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::from_origin_size(at, (20.0, 20.0)));
        let mut look = vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        look.fill_mut().unwrap().overprint = overprint;
        Arc::new(Node::path(id, shape, look))
    }

    /// A 100 pt document of a cyan backdrop, or none, below a placed file of `squares`.
    fn placed_squares(key: &str, backdrop: bool, squares: Vec<Arc<Node>>) -> Document {
        placed_file(key, backdrop, squares, vec![])
    }

    /// [`placed_squares`], the placed file with `symbols`.
    fn placed_file(key: &str, backdrop: bool, art: Vec<Arc<Node>>, symbols: Vec<Symbol>) -> Document {
        let mut file = Document::new(100.0, 100.0);
        file.symbols = symbols;
        let mut doc = Document::new(100.0, 100.0);
        doc.color_mode = ColorMode::Cmyk;
        let bounds = doc.artboards[0].rect;
        if backdrop {
            let cyan = vectorcraft_doc::Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0);
            let sheet = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(bounds), cyan);
            doc.insert(doc.default_layer(), 0, sheet).unwrap();
        }
        let art = Node::group(vectorcraft_doc::NodeId(0), art);
        let placed = place_brush_file(&mut doc, key, craft_geom::Affine::IDENTITY, (file, art, bounds));
        doc.insert(doc.default_layer(), usize::MAX, placed).unwrap();
        doc
    }

    /// The preview of plate `ink` of `doc` and the plate in the file, as drawn, by name.
    fn drawn_plates(doc: &Document, ink: &str, overprint_black: bool) -> [(&'static str, vectorcraft_testkit::raster::Image); 2] {
        let mut settings = process_plate(ink);
        settings.output.overprint_black = overprint_black;
        let preview = super::super::plate_document(doc, &settings, ink);
        [("preview", preview), ("file", printed_plate(doc, settings))].map(|(name, d)| (name, vectorcraft_testkit::raster::render_artboard(&d)))
    }

    #[test]
    fn the_art_of_placed_files_prints_on_the_plates_of_its_inks_only() {
        use vectorcraft_doc::placed_document::prime;
        let (cyan, black) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let (outer, inner) = ("plate-placed-outer", "plate-placed-inner");
        let mut linked = Document::new(100.0, 100.0);
        let bounds = linked.artboards[0].rect;
        let source = || (Document::new(100.0, 100.0), Node::group(vectorcraft_doc::NodeId(0), vec![square((50.0, 10.0), cyan, false)]), bounds);
        let nested = place_brush_file(&mut linked, inner, craft_geom::Affine::IDENTITY, source());
        // The host reads the nested file under its mounted name.
        let NodeKind::PlacedDocument(link) = &nested.kind else { panic!("placed artwork") };
        let mounted = PlacedDocument { key: format!("{RESOURCE_PREFIX}{outer}/{inner}"), ..(**link).clone() };
        prime(&mounted, linked.images[inner].bytes.clone(), source());
        let art = vec![square((10.0, 10.0), cyan, false), square((10.0, 50.0), black, false), Arc::new(nested)];
        let mut doc = Document::new(100.0, 100.0);
        doc.color_mode = ColorMode::Cmyk;
        let art = Node::group(vectorcraft_doc::NodeId(0), art);
        let placed = place_brush_file(&mut doc, outer, craft_geom::Affine::IDENTITY, (linked, art, bounds));
        doc.insert(doc.default_layer(), 0, placed).unwrap();

        for (ink, inked) in [("Cyan", [true, true, false]), ("Black", [false, false, true]), ("Magenta", [false; 3])] {
            for (name, pixels) in drawn_plates(&doc, ink, false) {
                let found = [("its art", 20, 20), ("a file placed in it", 60, 20), ("its black", 20, 60)];
                for ((art, x, y), inked) in found.into_iter().zip(inked) {
                    let shown = pixels.over_white(x, y);
                    let right = if inked { shown.iter().all(|v| *v < 32) } else { shown.iter().all(|v| *v > 240) };
                    assert!(right, "{ink} plate, {name}, {art}: {shown:?}");
                }
            }
        }
    }

    /// The black in a placed file, a square's own and that an instance gives its symbol's yellow
    /// square, takes the cyan below it away unless Overprint Black is on.
    #[test]
    fn overprint_black_keeps_the_inks_under_the_black_of_a_placed_file() {
        let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        let symbol = Symbol { name: "Chip".into(), art: square((50.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), false), dynamic: true };
        let kind = NodeKind::SymbolInstance { symbol: "Chip".into(), xf: craft_geom::Affine::IDENTITY };
        let mut chip = Node::new(vectorcraft_doc::NodeId(2), kind);
        chip.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { fill: Some(Paint::solid(black)), ..Default::default() });
        let art = vec![square((10.0, 10.0), black, false), Arc::new(chip)];
        let doc = placed_file("plate-placed-overprint-black", true, art, vec![symbol]);
        for overprint_black in [false, true] {
            for (name, pixels) in drawn_plates(&doc, "Cyan", overprint_black) {
                for (art, x) in [("the square", 20), ("the instance", 60)] {
                    let cyan = pixels.over_white(x, 20)[0];
                    let right = if overprint_black { cyan < 32 } else { cyan > 240 };
                    assert!(right, "{name}, {art}, overprint black {overprint_black}: {cyan}");
                }
                assert!(pixels.over_white(60, 60)[0] < 32, "{name}: the backdrop prints");
            }
        }
    }

    /// One file shown twice: overprinting yellow leaves all of the cyan below it, at half opacity
    /// here, except in the object that isolates blending, whose art covers what is below the object.
    #[test]
    fn an_isolating_object_covers_the_plate_with_the_placed_art_in_it() {
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        let mut doc = placed_squares("plate-placed-isolated", true, vec![yellow]);
        let mut again = (*doc.layers[0].children().unwrap()[1]).clone();
        doc.node_mut(again.id).unwrap().opacity = 0.5;
        again.id = doc.alloc_id();
        again.transform(craft_geom::Affine::translate((50.0, 0.0)), false);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(again)]);
        group.isolate = true;
        doc.insert(doc.default_layer(), usize::MAX, group).unwrap();
        for (name, pixels) in drawn_plates(&doc, "Cyan", false) {
            assert!(pixels.over_white(20, 20)[0] < 32, "{name}: the cyan below the overprint prints");
            assert!(pixels.over_white(70, 20)[0] > 240, "{name}: the isolating object covers the cyan");
        }
    }

    /// In an isolating object, a file placed at twice its size shows the copy of its symbol without
    /// 9-slice guides, as the file does outside: the guides would cut the scale of the placement too.
    #[test]
    fn the_isolated_symbols_of_a_scaled_placed_file_show_without_their_guides() {
        use vectorcraft_doc::SymbolNineSlice;
        let guides = SymbolNineSlice::default();
        let mut file = Document::new(100.0, 100.0);
        let bounds = file.artboards[0].rect;
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        file.symbols.push(Symbol { name: "Badge".into(), art: yellow, dynamic: false });
        file.set_symbol_nine_slice("Badge", Some(guides));
        let kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
        let art = Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(Node::new(vectorcraft_doc::NodeId(2), kind))]);
        let mut doc = Document::new(200.0, 200.0);
        doc.color_mode = ColorMode::Cmyk;
        let placed = place_brush_file(&mut doc, "plate-placed-isolated-guides", craft_geom::Affine::scale(2.0), (file, art, bounds));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(placed.clone())]);
        group.isolate = true;
        doc.insert(doc.default_layer(), 0, group).unwrap();

        let plate = super::super::plate_document(&doc, &process_plate("Cyan"), "Cyan");
        let isolated = plate.node(placed.id).unwrap();
        let NodeKind::PlacedDocument(mut link) = isolated.kind.clone() else { panic!("placed artwork") };
        let instances = |art: &[Node]| {
            let mut names = vec![];
            for n in art {
                n.walk(&mut |n| {
                    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                        names.push(symbol.clone());
                    }
                });
            }
            names
        };
        let scaled = instances(&link.art_in(isolated, Some(&plate)));
        assert_eq!(scaled.len(), 1);
        assert!(plate.symbol(&scaled[0]).is_some() && scaled[0].ends_with(".isolated"), "a copy for the isolating object: {scaled:?}");
        assert_eq!(plate.symbol_nine_slice(&scaled[0]), None);
        // Effects and envelopes evaluate that art as they evaluate the file's own.
        let own = vectorcraft_effects::expand_live(Some(&doc.with_placed_art()), &placed);
        let copy = vectorcraft_effects::expand_live(Some(&plate), isolated);
        assert_eq!(instances(&copy).len(), instances(&own).len());

        link.xf = craft_geom::Affine::IDENTITY;
        let natural = instances(&link.art_in(isolated, Some(&plate)));
        assert_eq!(natural.iter().map(|name| plate.symbol_nine_slice(name)).collect::<Vec<_>>(), [Some(guides)]);
    }

    /// The composite page of In-RIP Separations holds the CMYK amounts of the RGB art of a file.
    #[test]
    fn in_rip_pages_convert_the_art_of_placed_files() {
        let doc = placed_squares("in-rip-placed", false, vec![square((10.0, 10.0), Color::rgb(1.0, 0.0, 0.0), false)]);
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "inRipSeparations"}})).unwrap();
        let printed = super::super::printed_document(&doc, &settings);
        let page = in_rip_document(&printed, &settings);
        let color = |d: &Document| d.placed_art()[0].1.children().unwrap()[0].appearance.fill_paint().color().unwrap();
        assert_eq!(color(&printed), Color::rgb(1.0, 0.0, 0.0));
        let Color::Cmyk { c, m, y, .. } = color(&page) else { panic!("the page is in CMYK") };
        assert!(m > 0.5 && y > 0.5 && c < 0.5, "red prints magenta and yellow: {c} {m} {y}");
    }

    /// Composite output darkens the overprints of placed art, or drops them, as it does for other art.
    #[test]
    fn composite_overprints_reach_the_art_of_placed_files() {
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        let doc = placed_squares("composite-placed-overprint", true, vec![yellow]);
        for (how, overprint, blend) in
            [("preserve", true, BlendMode::Normal), ("simulate", false, BlendMode::Darken), ("discard", false, BlendMode::Normal)]
        {
            let settings: PrintSettings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": how}})).unwrap();
            let printed = super::super::printed_document(&doc, &settings);
            let art = printed.placed_art().remove(0).1;
            let fill = art.children().unwrap()[0].appearance.fill().unwrap();
            assert_eq!((fill.overprint, fill.blend), (overprint, blend), "{how}");
            assert_eq!(printed.has_overprint(), overprint, "{how}");
        }

        let key = "composite-placed-symbol-overprint";
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        let symbol = Symbol { name: "Chip".into(), art: yellow, dynamic: false };
        let kind = NodeKind::SymbolInstance { symbol: "Chip".into(), xf: craft_geom::Affine::IDENTITY };
        let instance = Arc::new(Node::new(vectorcraft_doc::NodeId(2), kind));
        let doc = placed_file(key, false, vec![instance], vec![symbol]);
        let NodeKind::PlacedDocument(placed) = &doc.layers[0].children().unwrap()[0].kind else { panic!("placed artwork") };
        for (how, blend) in [("simulate", BlendMode::Darken), ("discard", BlendMode::Normal)] {
            let settings: PrintSettings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": how}})).unwrap();
            let printed = super::super::printed_document(&doc, &settings);
            let read = printed.mounted_placement(placed).unwrap();
            assert!(read.replaced_art().is_some(), "{how}");
            let symbol = printed.symbol(&format!("{RESOURCE_PREFIX}{key}/Chip")).unwrap();
            let fill = symbol.art.appearance.fill().unwrap();
            assert_eq!((fill.overprint, fill.blend), (false, blend), "{how}");
        }

        let mut doc = Document::new(100.0, 100.0);
        let bounds = doc.artboards[0].rect;
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        let source = (Document::new(100.0, 100.0), (*yellow).clone(), bounds);
        let mask = place_brush_file(&mut doc, "composite-placed-mask-overprint", craft_geom::Affine::IDENTITY, source);
        let NodeKind::PlacedDocument(placed) = mask.kind.clone() else { panic!("placed artwork") };
        let owner = (*square((10.0, 10.0), Color::BLACK, false)).clone();
        let owner = owner.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
        doc.insert(doc.default_layer(), 0, owner).unwrap();
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": "simulate"}})).unwrap();
        let printed = super::super::printed_document(&doc, &settings);
        assert!(printed.mounted_placement(&placed).unwrap().replaced_art().is_none());
    }

    /// Yellow that overprints a black square of the same place turns black in simulated output, except
    /// in an opacity mask: masks draw without overprints, so the yellow there still shows the object.
    #[test]
    fn simulated_overprints_leave_opacity_masks_that_use_the_same_art() {
        use craft_geom::Affine;
        use vectorcraft_doc::{NodeId, OpacityMask};
        use vectorcraft_testkit::raster::{render_artboard, render_artboard_overprints};

        let art = || {
            let mut below = (*square((10.0, 10.0), Color::cmyk(0.0, 0.0, 0.0, 1.0), false)).clone();
            below.id = NodeId(900);
            vec![Arc::new(below), square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true)]
        };
        let chip = || Symbol { name: "Chip".into(), art: Arc::new(Node::group(NodeId(901), art())), dynamic: false };
        let instance = |id: u64| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Chip".into(), xf: Affine::IDENTITY });
        // A black square 50 pt right of and below `shown`, with a mask of the same art there.
        let masked = |shown: &Node| {
            let mut mask = shown.clone();
            mask.transform(Affine::translate((50.0, 50.0)), true);
            let owner = (*square((60.0, 60.0), Color::cmyk(0.0, 0.0, 0.0, 1.0), false)).clone();
            owner.with_mask(Some(Box::new(OpacityMask::new(mask, true))))
        };
        // `doc` with [`masked`] of its first object.
        let with_mask = |mut doc: Document| {
            let owner = masked(&doc.layers[0].children().unwrap()[0]);
            doc.insert(doc.default_layer(), usize::MAX, owner).unwrap();
            doc
        };
        let mut own = Document::new(100.0, 100.0);
        own.color_mode = ColorMode::Cmyk;
        own.symbols.push(chip());
        own.insert(own.default_layer(), 0, instance(902)).unwrap();
        let mut tiled = Document::new(100.0, 100.0);
        tiled.color_mode = ColorMode::Cmyk;
        tiled.patterns.push(PatternDef::new("Tile", art()));
        let mut fill = (*square((10.0, 10.0), Color::BLACK, false)).clone();
        *fill.appearance.fill_mut().unwrap() = vectorcraft_doc::FillLayer::new(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
        tiled.insert(tiled.default_layer(), 0, fill).unwrap();
        let shown = instance(902);
        let owner = Arc::new(masked(&shown));
        let docs = [
            ("a placed file", with_mask(placed_squares("simulated-mask-file", false, art()))),
            ("a symbol in a placed file", with_mask(placed_file("simulated-mask-symbol", false, vec![Arc::new(instance(902))], vec![chip()]))),
            ("a mask in a placed file", placed_file("simulated-mask-inside", false, vec![Arc::new(shown), owner], vec![chip()])),
            ("a symbol", with_mask(own)),
            ("a pattern", with_mask(tiled)),
        ];
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({
            "placement": {"origin": "topLeft"}, "autoRotate": false, "advanced": {"overprints": "simulate"}
        }))
        .unwrap();
        for (what, doc) in docs {
            let preview = super::super::printed_document(&doc, &settings);
            for (name, pixels) in [
                ("prepared", render_artboard(&preview)),
                ("overprint preview", render_artboard_overprints(&preview)),
                ("file", render_artboard(&printed_plate(&doc, settings.clone()))),
            ] {
                assert!(pixels.over_white(20, 20)[0] < 128, "{what}, {name}: the overprint is simulated in the art");
                assert!(pixels.over_white(70, 70)[0] < 128, "{what}, {name}: the mask shows the object");
            }
        }
    }

    /// The symbols of a mask get copies when simulated overprints change them, and its images, which
    /// they don't change, stay shared with the other art.
    #[test]
    fn simulated_overprints_keep_the_images_of_masks_shared() {
        use vectorcraft_doc::{NodeId, OpacityMask};

        let mut doc = separation_report("/DeviceGray", 2, 8, "", "0080", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
        let key = doc.images.keys().next().unwrap().clone();
        let mut image = None;
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                image = Some(n.clone());
            }
        });
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        doc.symbols.push(Symbol { name: "Chip".into(), art: yellow, dynamic: false });
        let kind = NodeKind::SymbolInstance { symbol: "Chip".into(), xf: craft_geom::Affine::IDENTITY };
        let mask = Node::group(NodeId(0), vec![Arc::new(image.unwrap()), Arc::new(Node::new(NodeId(0), kind))]);
        let id = doc.alloc_id();
        let owner = Node::group(id, vec![]).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        doc.insert(doc.default_layer(), 0, owner).unwrap();
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": "simulate"}})).unwrap();
        let printed = super::super::printed_document(&doc, &settings);
        let mask = &printed.node(id).unwrap().extras().mask.as_ref().unwrap().art;
        let [image, instance] = &mask.children().unwrap()[..] else { panic!("the art of the mask") };
        assert!(matches!(&image.kind, NodeKind::Image(im) if im.key == key));
        assert_eq!(printed.images.len(), doc.images.len());
        let NodeKind::SymbolInstance { symbol, .. } = &instance.kind else { panic!("the instance") };
        let art = |name: &str| &printed.symbol(name).unwrap().art;
        let blend = |name: &str| art(name).appearance.fill().unwrap().blend;
        assert_eq!((blend(symbol), blend("Chip")), (BlendMode::Normal, BlendMode::Darken));
        assert!(!art(symbol).has_overprint());
        assert_eq!(art(symbol).id, art("Chip").id, "random effects in the copy draw as in its source");
    }

    /// The paint kept for a pattern whose art became an image simulates its overprint on the page, and is
    /// plain in the copy of the pattern for an opacity mask.
    #[test]
    fn simulated_overprints_leave_the_paint_kept_for_the_pattern_of_a_mask() {
        let mut tile = PatternDef::new("Tile", vec![square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true)]);
        tile.stand_in_art = tile.art_to_stand_in(&|_| false);
        tile.art.clear();
        let mut doc = Document::new(100.0, 100.0);
        doc.patterns.push(tile);
        let tiled = |at| {
            let mut fill = (*square(at, Color::BLACK, false)).clone();
            let paint = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
            *fill.appearance.fill_mut().unwrap() = vectorcraft_doc::FillLayer::new(paint);
            fill
        };
        let owner = tiled((10.0, 10.0)).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(tiled((20.0, 20.0)), true))));
        let id = doc.insert(doc.default_layer(), 0, owner).unwrap();
        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": "simulate"}})).unwrap();
        let printed = super::super::printed_document(&doc, &settings);
        let mask = &printed.node(id).unwrap().extras().mask.as_ref().unwrap().art;
        let Paint::Pattern { pattern: copy, .. } = &mask.appearance.fill().unwrap().paint else { panic!("the pattern of the mask") };
        let kept = |name: &str| printed.pattern(name).unwrap().stand_in_art.as_ref().unwrap().appearance.fill().unwrap();
        assert_eq!((kept(copy).blend, kept("Tile").blend), (BlendMode::Normal, BlendMode::Darken));
        assert!(!kept(copy).overprint);
    }

    #[test]
    fn simulated_overprints_keep_missing_symbols_unresolved_in_mask_files() {
        use craft_geom::Affine;
        use vectorcraft_doc::{NodeId, OpacityMask};

        let mut file = Document::new(100.0, 100.0);
        let bounds = file.artboards[0].rect;
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        file.symbols.push(Symbol { name: "Chip".into(), art: yellow, dynamic: false });
        let instances = ["Chip", "Chip.opacity-mask"]
            .into_iter()
            .map(|symbol| Arc::new(Node::new(file.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })))
            .collect();
        let art = Node::group(NodeId(0), instances);
        let mut doc = Document::new(100.0, 100.0);
        let key = "simulated-mask-file-missing-symbol";
        let mask = place_brush_file(&mut doc, key, Affine::IDENTITY, (file, art, bounds));
        let id = doc.alloc_id();
        let owner = Node::group(id, vec![]).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        doc.insert(doc.default_layer(), 0, owner).unwrap();

        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": "simulate"}})).unwrap();
        let printed = super::super::printed_document(&doc, &settings);
        let mask = &printed.node(id).unwrap().extras().mask.as_ref().unwrap().art;
        let NodeKind::PlacedDocument(placed) = &mask.kind else { panic!("placed mask") };
        assert_ne!(placed.key, key);
        let art = printed.placed_art_of(&placed.key).unwrap();
        let [first, second] = &art.children().unwrap()[..] else { panic!("mask file instances") };
        let NodeKind::SymbolInstance { symbol, .. } = &first.kind else { panic!("first instance") };
        assert_eq!(printed.symbol(symbol).unwrap().art.appearance.fill().unwrap().blend, BlendMode::Normal);
        let NodeKind::SymbolInstance { symbol, .. } = &second.kind else { panic!("second instance") };
        assert!(printed.symbol(symbol).is_none(), "{symbol} should still be missing");
    }

    #[test]
    fn simulated_overprints_keep_unchanged_mask_files_mounted() {
        use craft_geom::Affine;
        use vectorcraft_doc::{NodeId, OpacityMask};

        let instance = |id, name: &str| Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let mut file = Document::new(100.0, 100.0);
        let bounds = file.artboards[0].rect;
        file.symbols.push(Symbol { name: "Chip".into(), art: square((10.0, 10.0), Color::BLACK, false), dynamic: false });
        let chip = instance(file.alloc_id(), "Chip");
        let art = Node::group(NodeId(0), vec![Arc::new(chip)]);

        let mut doc = Document::new(100.0, 100.0);
        let yellow = square((10.0, 10.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), true);
        doc.symbols.push(Symbol { name: "Yellow".into(), art: yellow, dynamic: false });
        let yellow = instance(doc.alloc_id(), "Yellow");
        doc.insert(doc.default_layer(), 0, yellow).unwrap();
        let key = "simulated-mask-file-unchanged";
        let mask = place_brush_file(&mut doc, key, Affine::IDENTITY, (file, art, bounds));
        let id = doc.alloc_id();
        let owner = Node::group(id, vec![]).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        doc.insert(doc.default_layer(), 1, owner).unwrap();

        let settings: PrintSettings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": "simulate"}})).unwrap();
        let printed = super::super::printed_document(&doc, &settings);
        assert_eq!(printed.symbol("Yellow").unwrap().art.appearance.fill().unwrap().blend, BlendMode::Darken);
        let mask = &printed.node(id).unwrap().extras().mask.as_ref().unwrap().art;
        let NodeKind::PlacedDocument(placed) = &mask.kind else { panic!("placed mask") };
        assert_eq!(placed.key, key);
        assert!(printed.mounted_placement(placed).unwrap().replaced_art().is_none());
    }

    /// A plate holds art of its own for the placed files that print, also those in the art of the
    /// brushes that strokes draw with, and shares the art of the other files with the document.
    #[test]
    fn plates_change_only_the_placed_files_that_print() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::placed_document::prime;
        use vectorcraft_doc::{Appearance, NodeId, OpacityMask, TextObject};

        let bounds = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        let cyan = || Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let source = || (Document::new(100.0, 100.0), Node::group(NodeId(0), vec![square((10.0, 10.0), cyan(), false)]), bounds);
        let brush = |name: &str, art: Node| Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
        let mut doc = placed_squares("plate-file-shown", false, vec![square((10.0, 10.0), cyan(), false)]);
        let place = |doc: &mut Document, key: &str| place_brush_file(doc, key, craft_geom::Affine::IDENTITY, source());

        // A brush of the document shows a file through a symbol, and another brush draws nothing.
        let tip = place(&mut doc, "plate-file-in-brush");
        doc.symbols.push(Symbol { name: "Tip".into(), art: Arc::new(tip), dynamic: false });
        let kind = NodeKind::SymbolInstance { symbol: "Tip".into(), xf: craft_geom::Affine::IDENTITY };
        let unused = place(&mut doc, "plate-file-in-unused-brush");
        vectorcraft_brush::store(&mut doc, &[brush("Drawn", Node::new(NodeId(0), kind)), brush("Unused", unused)]);
        let line = brush_line(doc.alloc_id(), Paint::solid(Color::BLACK), "Drawn");
        doc.insert(doc.default_layer(), 0, line).unwrap();
        let mut hidden = brush_line(doc.alloc_id(), Paint::solid(Color::BLACK), "Unused");
        hidden.appearance.stroke_mut().unwrap().visible = false;
        doc.insert(doc.default_layer(), 0, hidden).unwrap();
        let mut zero_width = brush_line(doc.alloc_id(), Paint::solid(Color::BLACK), "Unused");
        zero_width.appearance.stroke_mut().unwrap().width = 0.0;
        doc.insert(doc.default_layer(), 0, zero_width).unwrap();
        let mut text = TextObject::point(craft_geom::Point::new(10.0, 50.0), "Type", Default::default());
        let mut path_paint = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        path_paint.stroke_mut().unwrap().brush = Some("Unused".into());
        text.type_path_paint = Some(Box::new(path_paint));
        let point_type = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        doc.insert(doc.default_layer(), 0, point_type).unwrap();

        // So does a brush of a placed file.
        let (outer, inner) = ("plate-file-with-brush", "plate-file-in-its-brush");
        let mut linked = Document::new(100.0, 100.0);
        let nested = place(&mut linked, inner);
        let blob = linked.images[inner].clone();
        let NodeKind::PlacedDocument(link) = &nested.kind else { panic!("placed artwork") };
        let nested_key = format!("{RESOURCE_PREFIX}{outer}/{inner}");
        prime(&PlacedDocument { key: nested_key.clone(), ..(**link).clone() }, blob.bytes.clone(), source());
        let (mut linked, art, frame) = linked_brush_art(brush("Nested", nested), false);
        linked.images.insert(inner.into(), blob);
        let placed = place_brush_file(&mut doc, outer, craft_geom::Affine::IDENTITY, (linked, art, frame));
        doc.insert(doc.default_layer(), 0, placed).unwrap();

        // No object uses the symbol, and a mask draws the file with its own colors.
        let art = place(&mut doc, "plate-file-in-unused-symbol");
        doc.symbols.push(Symbol { name: "Unused".into(), art: Arc::new(art), dynamic: false });
        let mask = place(&mut doc, "plate-file-in-mask");
        let owner = Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        doc.insert(doc.default_layer(), 0, owner).unwrap();

        let settings = process_plate("Magenta");
        let printed = super::super::printed_document(&doc, &settings);
        let keys = |d: &Document| d.replaced_placed_art().into_iter().map(|(key, _)| key).collect::<BTreeSet<_>>();
        assert!(keys(&printed).is_empty());
        let all = printed.placed_art().into_iter().map(|(key, _)| key).collect::<BTreeSet<_>>();
        for unused in ["plate-file-in-unused-symbol", "plate-file-in-mask"] {
            assert!(all.contains(unused), "{unused} was read");
        }
        let expected = BTreeSet::from(["plate-file-shown", "plate-file-in-brush", outer, nested_key.as_str()].map(str::to_owned));
        assert_eq!(keys(&Separator::new(&printed, &settings, false).plate("Magenta")), expected, "the Magenta plate");
        assert_eq!(keys(&in_rip_document(&printed, &settings)), expected, "the In-RIP page");
    }

    #[test]
    fn placed_brush_artwork_prints_only_its_own_ink() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
        use vectorcraft_doc::{Appearance, NodeId};
        let mut doc = Document::new(100.0, 100.0);
        let bounds = doc.artboards[0].rect;
        for (i, in_symbol) in [false, true].into_iter().enumerate() {
            let brush = Brush {
                name: "Magenta".into(),
                kind: BrushKind::Art(ArtBrush {
                    art: Node::path(
                        NodeId(0),
                        craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 2.0, 8.0)),
                        Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
                    ),
                    colorization: Colorization::None,
                    ..Default::default()
                }),
            };
            let key = if in_symbol { "plate-symbol-brush" } else { "plate-direct-brush" };
            let placed =
                place_brush_file(&mut doc, key, craft_geom::Affine::translate((0.0, 20.0 * i as f64 - 10.0)), linked_brush_art(brush, in_symbol));
            if in_symbol {
                let mut mask = placed.clone();
                mask.id = NodeId(0);
                mask.transform(craft_geom::Affine::translate((0.0, 25.0)), true);
                let patch = Node::path(
                    doc.alloc_id(),
                    craft_geom::shapes::rectangle(bounds),
                    Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
                )
                .with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
                doc.insert(doc.default_layer(), i, patch).unwrap();
            }
            doc.insert(doc.default_layer(), i, placed).unwrap();
        }
        let reference = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(2.0, 35.0, 8.0, 45.0)),
            Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        doc.insert(doc.default_layer(), 0, reference).unwrap();
        for (ink_off, ink_on) in [("Magenta", "Black"), ("Black", "Magenta")] {
            let settings = serde_json::from_value(serde_json::json!({
                "placement": {"origin": "topLeft"}, "autoRotate": false, "color": {"preserveNumbers": true},
                "output": {"mode": "separations", "overprintBlack": true, "inks": [
                    {"name": "Cyan", "print": false}, {"name": "Yellow", "print": false}, {"name": ink_off, "print": false}
                ]}
            }))
            .unwrap();
            let report = crate::print(&doc, &crate::PrintOptions { settings, ..Default::default() }).unwrap();
            let imported = crate::import(&report.bytes).unwrap();
            let pixels = vectorcraft_testkit::raster::render_artboard(&imported);
            if ink_on == "Magenta" {
                let mask = pixels.over_white(50, 85)[0];
                assert!(mask.saturating_sub(pixels.over_white(50, 60)[0]) > 32 && mask < 250, "the original brush color shapes the mask: {mask}");
            }
            for y in [40, 60] {
                let sample = pixels.over_white(50, y);
                assert_eq!(sample, pixels.over_white(5, 40), "{ink_on} plate matches native artwork with the same ink at y={y}");
                assert_eq!(sample[0] > 192, ink_on == "Black", "{ink_on} plate at y={y}: {sample:?}");
            }
        }
    }

    #[test]
    fn mounted_scatter_masks_keep_the_source_image_samples() {
        use craft_geom::Affine;
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::OpacityMask;

        let mut image_doc = separation_report("/DeviceGray", 2, 8, "", "0080", &[], "q 20 0 0 10 0 0 cm /Im1 Do Q").document;
        let mut image = None;
        image_doc.walk(|node| {
            if matches!(node.kind, NodeKind::Image(_)) {
                image = Some(node.clone());
            }
        });
        let image = image.unwrap();
        let NodeKind::Image(im) = &image.kind else { panic!("image tip") };
        let blob = image_doc.images.remove(&im.key).unwrap();
        let tip = image.clone().with_mask(Some(Box::new(OpacityMask::new(image.clone(), true))));
        let brush = Brush { name: "Image stamp".into(), kind: BrushKind::Scatter(Scatter { art: tip, ..Default::default() }) };
        let (mut linked, art, frame) = linked_brush_art(brush, true);
        linked.images.insert(im.key.clone(), blob.clone());
        let mut d = Document::new(100.0, 100.0);
        let key = "mounted-scatter-mask-samples";
        let placed = place_brush_file(&mut d, key, Affine::IDENTITY, (linked, art, frame));
        d.insert(d.default_layer(), 0, placed).unwrap();
        let plate = crate::print::plate_document(&d, &PrintSettings::default(), "SpotRed");
        let symbol = plate.symbols.iter().find(|sym| sym.name == format!("{RESOURCE_PREFIX}{key}/Line")).unwrap();
        let stroke = symbol.art.appearance.stroke().unwrap();
        let brush = BrushLookup::default().stroke(&plate, stroke).unwrap();
        let tip = brush.art()[0];
        let NodeKind::Image(paint_image) = &tip.kind else { panic!("paint image") };
        let NodeKind::Image(mask_image) = &tip.extras().mask.as_ref().unwrap().art.kind else { panic!("mask image") };
        assert_ne!(paint_image.key, mask_image.key);
        assert_eq!(plate.images[&mask_image.key], blob, "the mask keeps the source samples");
        assert_ne!(plate.images[&paint_image.key], blob, "the visible image separates normally");
        let (_, library) = vectorcraft_brush::mounted_libraries(&plate).find(|(owner, _)| *owner == key).unwrap();
        assert_eq!(library["Image stamp"].art()[0], tip, "print preview uses the same mask resources");
    }

    #[test]
    fn an_inline_symbol_in_a_mounted_mask_keeps_its_natural_size() {
        use craft_geom::{Affine, Point, Rect, shapes};
        use vectorcraft_doc::{Appearance, InlineArt, OpacityMask, TextObject, TextRun};

        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut linked = Document::new(100.0, 100.0);
        let badge = Node::path(
            linked.alloc_id(),
            shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        linked.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(badge), dynamic: false });
        linked.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Badge": [80, 20] }));
        let mut text = TextObject::point(Point::ZERO, "", Default::default());
        text.runs = vec![TextRun::inline(InlineArt::new("Badge"), Default::default())];
        let mask = Node::new(linked.alloc_id(), NodeKind::Text(Box::new(text)));
        let patch = Node::path(linked.alloc_id(), shapes::rectangle(bounds), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
            .with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        linked.symbols.push(Symbol { name: "Patch".into(), art: Arc::new(patch), dynamic: false });
        let art = Node::new(linked.alloc_id(), NodeKind::SymbolInstance { symbol: "Patch".into(), xf: Affine::IDENTITY });
        let mut d = Document::new(100.0, 100.0);
        let key = "inline-size-in-mounted-mask";
        let placed = place_brush_file(&mut d, key, Affine::IDENTITY, (linked, art, bounds));
        d.insert(d.default_layer(), 0, placed).unwrap();
        let plate = crate::print::plate_document(&d, &process_plate("Black"), "Black");
        let patch = plate.symbols.iter().find(|s| s.name == format!("{RESOURCE_PREFIX}{key}/Patch")).unwrap();
        let NodeKind::Text(text) = &patch.art.extras().mask.as_ref().unwrap().art.kind else { panic!("inline mask") };
        let badge = &text.runs[0].inline.as_ref().unwrap().symbol;
        assert_eq!(plate.symbol_natural_xf(badge), Affine::scale_non_uniform(4.0, 1.0));
        assert!(plate.unknown.get(SYMBOL_SIZES).and_then(|sizes| sizes.get(badge)).is_none());
    }

    #[test]
    fn smooth_color_blend_uses_the_same_step_positions_on_every_plate() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::blend::blend_expand;
        use vectorcraft_doc::{Appearance, BlendSpec};

        let mut doc = Document::new(300.0, 100.0);
        let mut key = |x, color| {
            let path = shapes::rectangle(Rect::new(x, 20.0, x + 20.0, 40.0));
            Arc::new(Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0)))
        };
        let children = vec![
            key(20.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)),
            key(120.0, Color::cmyk(0.0, 0.5, 0.0, 0.0)),
            key(240.0, Color::cmyk(0.0, 0.0, 0.0, 0.0)),
        ];
        let spec = Box::new(BlendSpec { no_spine: true, ..Default::default() });
        let positions = |children: &[Arc<Node>], spec: &BlendSpec| {
            blend_expand(children, spec).into_iter().map(|step| step.visual_bounds().unwrap().center()).collect::<Vec<_>>()
        };
        let expected = positions(&children, &spec);
        assert!(expected.len() > 100, "Smooth Color generates intermediate artwork");
        let id = doc.alloc_id();
        doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Blend { children, spec })).unwrap();

        for ink in ["Cyan", "Magenta", "Black"] {
            let plate = crate::print::plate_document(&doc, &process_plate(ink), ink);
            let NodeKind::Blend { children, spec } = &plate.node(id).unwrap().kind else { panic!("live blend keys") };
            let actual = positions(children, spec);
            assert_eq!(actual.len(), expected.len(), "{ink} plate");
            assert!(actual.iter().zip(&expected).all(|(a, b)| a.distance(*b) < 0.001), "{ink} plate");
        }
    }

    /// The first pair of keys changes more in cyan than in opacity and the second only in opacity,
    /// so every plate needs both the composite's color change and its opacity change.
    #[test]
    fn smooth_color_plate_counts_the_larger_of_the_composite_color_and_opacity_changes() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::blend::blend_steps;
        use vectorcraft_doc::{Appearance, BlendSpec};

        let mut doc = Document::new(300.0, 100.0);
        let mut key = |x, cyan, opacity| {
            let path = shapes::rectangle(Rect::new(x, 20.0, x + 20.0, 40.0));
            let mut appearance = Appearance::basic(Paint::solid(Color::cmyk(cyan, 0.0, 0.0, 0.0)), Paint::None, 0.0);
            appearance.fill_mut().unwrap().opacity = opacity;
            Arc::new(Node::path(doc.alloc_id(), path, appearance))
        };
        let children = vec![key(20.0, 1.0, 1.0), key(120.0, 0.0, 0.75), key(240.0, 0.0, 0.25)];
        let spec = Box::new(BlendSpec { no_spine: true, ..Default::default() });
        assert_eq!(blend_steps(&children, &spec), vec![254, 127], "composite");
        let id = doc.alloc_id();
        doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Blend { children, spec })).unwrap();

        for ink in ["Cyan", "Magenta", "Black"] {
            let plate = crate::print::plate_document(&doc, &process_plate(ink), ink);
            let NodeKind::Blend { children, spec } = &plate.node(id).unwrap().kind else { panic!("live blend keys") };
            assert_eq!(blend_steps(children, spec), vec![254, 127], "{ink} plate");
        }
    }

    /// With Fill to Stroke as Rings, the first pair of keys changes only in the opacity between its
    /// fill and its stroke, and the second changes more in cyan than in opacity. The steps between
    /// each pair are rings, so every plate counts both changes from the composite's rows.
    #[test]
    fn smooth_color_plate_counts_the_color_and_opacity_changes_of_rings() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::blend::blend_steps;
        use vectorcraft_doc::{Appearance, BlendSpec};

        let mut doc = Document::new(300.0, 100.0);
        let mut key = |x, appearance| {
            let path = shapes::rectangle(Rect::new(x, 20.0, x + 20.0, 40.0));
            Arc::new(Node::path(doc.alloc_id(), path, appearance))
        };
        let cyan = |c| Paint::solid(Color::cmyk(c, 0.0, 0.0, 0.0));
        let filled = |c, opacity| {
            let mut appearance = Appearance::basic(cyan(c), Paint::None, 0.0);
            appearance.fill_mut().unwrap().opacity = opacity;
            appearance
        };
        let mut stroked = Appearance::basic(Paint::None, cyan(1.0), 4.0);
        stroked.stroke_mut().unwrap().opacity = 0.5;
        let children = vec![key(20.0, filled(1.0, 1.0)), key(120.0, stroked), key(240.0, filled(0.0, 0.25))];
        let spec = Box::new(BlendSpec { no_spine: true, rings: true, ..Default::default() });
        assert_eq!(blend_steps(&children, &spec), vec![127, 254], "composite");
        let id = doc.alloc_id();
        doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Blend { children, spec })).unwrap();

        for ink in ["Cyan", "Magenta", "Black"] {
            let plate = crate::print::plate_document(&doc, &process_plate(ink), ink);
            let NodeKind::Blend { children, spec } = &plate.node(id).unwrap().kind else { panic!("live blend keys") };
            assert_eq!(blend_steps(children, spec), vec![127, 254], "{ink} plate");
        }
    }

    #[test]
    fn smooth_color_plate_measures_composite_overprint_strokes_after_scaling() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::blend::blend_steps;
        use vectorcraft_doc::{Appearance, BlendSpec, LineJoin, StrokeLayer};

        for (size, gap, weight, colors, expected) in [(0.1, 2.0, 3.0, [0.5, 0.575], 19), (1.0, 100.0, 10.0, [1.0, 1.0], 8)] {
            let mut doc = Document::new(300.0, 100.0);
            let mut key = |x, magenta| {
                let path = shapes::rectangle(Rect::new(x, 20.0, x + size, 20.0 + size));
                let mut appearance = Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0);
                let mut stroke = StrokeLayer::new(Paint::solid(Color::cmyk(0.0, magenta, 0.0, 0.0)), weight);
                stroke.overprint = true;
                stroke.join = LineJoin::Round;
                appearance.items.push(AppearanceItem::Stroke(stroke));
                Arc::new(Node::path(doc.alloc_id(), path, appearance))
            };
            let children = vec![key(20.0, colors[0]), key(20.0 + gap, colors[1])];
            let spec = Box::new(BlendSpec { no_spine: true, ..Default::default() });
            let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec });
            let id = blend.id;
            doc.insert(doc.default_layer(), 0, blend.clone()).unwrap();
            let plate = crate::print::plate_document(&doc, &process_plate("Cyan"), "Cyan");
            let mut separated = plate.node(id).unwrap().clone();
            let steps = |node: &Node| {
                let NodeKind::Blend { children, spec } = &node.kind else { panic!("live blend keys") };
                blend_steps(children, spec)
            };
            assert_eq!(steps(&blend), vec![expected]);
            assert_eq!(steps(&separated), steps(&blend));

            for node in [&mut blend, &mut separated] {
                node.transform(Affine::scale_non_uniform(0.4, 0.25), false);
            }
            assert_eq!(steps(&separated), steps(&blend));
        }
    }

    #[test]
    fn a_plain_blend_key_supplies_source_paint_to_a_brushed_step() {
        use craft_geom::{PathData, SubPath};
        use vectorcraft_doc::blend::{blend_expand, lerp_paint};
        use vectorcraft_doc::{Appearance, StrokeLayer};
        let mut d = Document::new(100.0, 100.0);
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let mut key = |source, brush: Option<&str>, y| {
            let mut style = StrokeLayer::new(source, 2.0);
            style.brush = brush.map(str::to_owned);
            style.overprint = true;
            let path = PathData::single(SubPath::polyline(&[(10.0, y).into(), (90.0, y).into()], false));
            Arc::new(Node::path(d.alloc_id(), path, Appearance { items: vec![AppearanceItem::Stroke(style)], ..Default::default() }))
        };
        let children = vec![key(cyan.clone(), Some("3 pt. Round"), 10.0), key(magenta.clone(), None, 90.0)];
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), no_spine: true, ..Default::default() };
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
        let id = blend.id;
        d.insert(d.default_layer(), 0, blend).unwrap();
        let plate = crate::print::plate_document(&d, &process_plate("Cyan"), "Cyan");
        let NodeKind::Blend { children, spec } = &plate.node(id).unwrap().kind else { panic!("live blend keys") };
        let steps = blend_expand(children, spec);
        let first = steps[1].appearance.stroke().unwrap();
        assert!(first.brush.is_some());
        assert_eq!(first.plate_source.as_deref(), Some(&lerp_paint(&cyan, &magenta, 0.25)));
        assert!(steps[3].appearance.stroke().unwrap().brush.is_none());
        assert_eq!(steps.last().unwrap().appearance.stroke().unwrap().plate_source.as_deref(), Some(&magenta));
    }

    #[test]
    fn inkless_overprints_switch_at_halfway_in_live_blends() {
        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_doc::blend::blend_expand;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, CharStyle, FillLayer, NodeId, TextObject};

        let mut d = Document::new(100.0, 100.0);
        let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), no_spine: true, ..Default::default() };
        let mut insert_blend = |children| {
            let id = d.alloc_id();
            let blend = Node::new(id, NodeKind::Blend { children, spec: Box::new(spec.clone()) });
            d.insert(d.default_layer(), 0, blend).unwrap();
            id
        };
        let path = |id, x, overprint, extra_fill| {
            let mut appearance = Appearance::basic(magenta.clone(), Paint::None, 0.0);
            appearance.fill_mut().unwrap().overprint = overprint;
            if extra_fill {
                appearance.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::None)));
            }
            Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), appearance))
        };
        let same = insert_blend(vec![path(NodeId(10), 0.0, false, false), path(NodeId(11), 50.0, true, false)]);
        let different = insert_blend(vec![path(NodeId(12), 0.0, false, false), path(NodeId(13), 50.0, true, true)]);
        let text = |id, x, overprint| {
            let style = CharStyle {
                fill: magenta.clone(),
                stroke: magenta.clone(),
                stroke_width: 2.0,
                overprint_fill: overprint,
                overprint_stroke: overprint,
                ..Default::default()
            };
            let text = TextObject::point(Point::new(x, 20.0), "Type", style);
            Arc::new(Node::new(id, NodeKind::Text(Box::new(text))))
        };
        let characters = insert_blend(vec![text(NodeId(14), 0.0, false), text(NodeId(15), 50.0, true)]);
        let plate = crate::print::plate_document(&d, &process_plate("Cyan"), "Cyan");
        let steps = |id| {
            let NodeKind::Blend { children, spec } = &plate.node(id).unwrap().kind else { panic!("live blend keys") };
            blend_expand(children, spec)
        };
        for id in [same, different] {
            let steps = steps(id);
            let early = steps[1].appearance.fill().unwrap();
            let late = steps[3].appearance.fill().unwrap();
            assert!(!early.paint.is_none() && !early.overprint);
            assert!(late.paint.is_none() && late.overprint);
        }
        let steps = steps(characters);
        let NodeKind::Text(early) = &steps[1].kind else { panic!("early text step") };
        let NodeKind::Text(late) = &steps[3].kind else { panic!("late text step") };
        let (early, late) = (&early.runs[0].style, &late.runs[0].style);
        assert!(!early.fill.is_none() && !early.overprint_fill);
        assert!(!early.stroke.is_none() && !early.overprint_stroke);
        assert!(late.fill.is_none() && late.overprint_fill);
        assert!(late.stroke.is_none() && late.overprint_stroke);

        let mut unpainted = path(NodeId(17), 50.0, true, false);
        Arc::make_mut(&mut unpainted).appearance.fill_mut().unwrap().paint = Paint::None;
        let composite = blend_expand(&[path(NodeId(16), 0.0, false, false), unpainted], &spec);
        let late = composite[3].appearance.fill().unwrap();
        assert_eq!(late.paint, magenta);
        assert!(!late.overprint);
    }

    /// The cyan and magenta of overprinting keys go over into each other on their plates, as on the
    /// plates of keys that knock out (#15088), and the keys themselves stay clear of the other ink.
    #[test]
    fn overprinting_blend_steps_print_the_tints_of_both_inks() {
        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_color::{Gradient, GradientPaint};
        use vectorcraft_doc::blend::blend_expand;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, CharStyle, FillLayer, NodeId, TextObject};

        type Key<'a> = &'a dyn Fn(Paint, f64, bool) -> Node;
        let mut d = Document::new(200.0, 200.0);
        let spot = Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1));
        d.swatches.push(vectorcraft_color::Swatch { name: "Gold".into(), paint: spot, global: true, spot: true });
        let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let gold = Paint::Solid { color: Color::cmyk(0.0, 0.2, 0.8, 0.1), swatch: Some("Gold".into()), tint: 1.0 };
        let square = |appearance, x: f64| Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), appearance);
        let fill = |p: Paint, x: f64, on: bool| {
            let mut a = Appearance::basic(p, Paint::None, 0.0);
            a.fill_mut().unwrap().overprint = on;
            square(a, x)
        };
        // One key has another row, so the stacks don't match.
        let unmatched = |p: Paint, x: f64, on: bool| {
            let mut n = fill(p, x, on);
            if x > 0.0 {
                n.appearance.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::None)));
            }
            n
        };
        let stroke = |p: Paint, x: f64, on: bool| {
            let mut a = Appearance::basic(Paint::None, p, 2.0);
            a.stroke_mut().unwrap().overprint = on;
            square(a, x)
        };
        let unmatched_stroke = |p: Paint, x: f64, on: bool| {
            let mut n = stroke(p, x, on);
            if x > 0.0 {
                n.appearance.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::None)));
                n.appearance.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::None)));
                n.appearance.stroke_mut().unwrap().width = 4.0;
            }
            n
        };
        let text = |p: Paint, x: f64, on: bool| {
            let style = CharStyle { fill: p, overprint_fill: on, ..Default::default() };
            Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 0.0), "A", style))))
        };
        let text_stroke = |p: Paint, x: f64, on: bool| {
            let style = CharStyle { fill: Paint::None, stroke: p, stroke_width: 1.0, overprint_stroke: on, ..Default::default() };
            Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 0.0), "A", style))))
        };
        // A filled key and a stroked one, blended with Fill to Stroke as Rings.
        let ring = |p: Paint, x: f64, on: bool| if x > 0.0 { stroke(p, x, on) } else { fill(p, x, on) };
        let gradient = |c: Color| {
            let stops = vec![GradientStop::new(0.0, c), GradientStop::new(1.0, c.tinted(0.5))];
            Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
        };
        let solid = (Paint::solid(cyan), Paint::solid(magenta));
        let kinds: [(&str, Key, (Paint, Paint)); _] = [
            ("fills", &fill, solid.clone()),
            ("fills of other stacks", &unmatched, solid.clone()),
            ("strokes", &stroke, solid.clone()),
            ("strokes of other stacks", &unmatched_stroke, solid.clone()),
            ("rings", &ring, solid.clone()),
            ("characters", &text, solid.clone()),
            ("character strokes", &text_stroke, solid),
            ("a gradient and a solid", &fill, (gradient(cyan), Paint::solid(magenta))),
            ("gradients", &fill, (gradient(cyan), gradient(magenta))),
            ("a spot ink", &fill, (gold, Paint::solid(magenta))),
        ];
        let paint = |n: &Node| match &n.kind {
            NodeKind::Text(t) if t.runs[0].style.stroke_width > 0.0 => t.runs[0].style.stroke.clone(),
            NodeKind::Text(t) => t.runs[0].style.fill.clone(),
            _ => n.appearance.items.iter().rev().map(|i| i.paint().clone()).find(|p| !p.is_none()).unwrap_or(Paint::None),
        };
        let width = |n: &Node| match &n.kind {
            NodeKind::Text(t) => Some(t.runs[0].style.stroke_width),
            _ => n.appearance.stroke().map(|s| s.width),
        };
        let ink = |p: &Paint| match p {
            Paint::None => vec![0.0],
            Paint::Solid { color: Color::Gray { k }, .. } => vec![*k],
            Paint::Gradient(g) => g.gradient.stops.iter().map(|s| if let Color::Gray { k } = s.color { k } else { panic!("{s:?}") }).collect(),
            _ => panic!("{p:?}"),
        };
        for (what, key, (a, b)) in kinds {
            let spec = BlendSpec { spacing: BlendSpacing::Steps(3), no_spine: true, rings: what == "rings", ..Default::default() };
            let ids = [false, true].map(|on| {
                let children = [(&a, 0.0), (&b, 50.0)].map(|(p, x)| {
                    let mut n = key(p.clone(), x, on);
                    n.id = d.alloc_id();
                    Arc::new(n)
                });
                let id = d.alloc_id();
                d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Blend { children: children.into(), spec: Box::new(spec.clone()) })).unwrap();
                id
            });
            let first = if what == "a spot ink" { "Gold" } else { "Cyan" };
            for (name, full) in [(first, [1.0, 0.75, 0.5, 0.25, 0.0]), ("Magenta", [0.0, 0.25, 0.5, 0.75, 1.0])] {
                for postscript in [false, true] {
                    let set = process_plate(name);
                    let plate = Separator::new(&d, &set, postscript).plate(name);
                    let [knockout, overprint] = ids.map(|id| {
                        let NodeKind::Blend { children, spec } = &plate.node(id).unwrap().kind else { panic!("live blend keys") };
                        let steps = blend_expand(children, spec);
                        let widths: Vec<_> = steps.iter().map(width).collect();
                        (steps.iter().map(&paint).collect::<Vec<_>>(), widths)
                    });
                    let case = format!("{what}, {name}, PostScript: {postscript}");
                    let ((knockout, widths), (overprint, overprint_widths)) = (knockout, overprint);
                    assert_eq!(overprint_widths, widths, "{case}: the strokes are as wide");
                    if what == "strokes of other stacks" {
                        assert_eq!(widths, [2.0, 2.5, 3.0, 3.5, 4.0].map(Some), "{case}");
                    }
                    for ((k, o), full) in knockout.iter().zip(&overprint).zip(full) {
                        assert!((ink(o)[0] - full).abs() < 1e-5, "{case}: {full} of the ink, got {o:?}");
                        assert!(o.is_none() == (full == 0.0), "{case}: only a key without the ink is clear");
                        assert!(o.is_none() || ink(k) == ink(o), "{case}: {k:?} and {o:?}");
                    }
                }
            }
        }
    }

    /// A cleared gradient with other stops than the other key's, or of another kind, stays exactly 0% of the
    /// ink: where the other key is blank too, a PostScript plate leaves out only a stretch without any ink.
    #[test]
    fn blank_stretches_of_overprinting_blend_steps_stay_exactly_blank() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::{Gradient, GradientMethod, GradientPaint};
        use vectorcraft_doc::blend::blend_expand;
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec};

        let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let blank = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        let two = vec![GradientStop::new(0.0, cyan), GradientStop::new(1.0, cyan.tinted(0.5))];
        let half = |blank_first: bool| {
            let ends = if blank_first { [blank, magenta] } else { [magenta, blank] };
            vec![GradientStop::new(0.0, ends[0]), GradientStop::new(0.5, blank), GradientStop::new(1.0, ends[1])]
        };
        let kinds = [
            (GradientKind::Linear, GradientKind::Linear),
            (GradientKind::Linear, GradientKind::Freeform),
            (GradientKind::Freeform, GradientKind::Linear),
        ];
        for ((cleared, other), blank_first) in kinds.into_iter().flat_map(|k| [(k, true), (k, false)]) {
            let mut d = Document::new(200.0, 200.0);
            let children = [(cleared, two.clone(), 0.0), (other, half(blank_first), 50.0)].map(|(kind, stops, x)| {
                let mut g = Gradient::new(kind, stops);
                if kind == GradientKind::Linear {
                    g.method = GradientMethod::Perceptual;
                }
                let mut a = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0);
                a.fill_mut().unwrap().overprint = true;
                Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), a))
            });
            let spec = BlendSpec { spacing: BlendSpacing::Steps(3), no_spine: true, ..Default::default() };
            let id = d.alloc_id();
            d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Blend { children: children.into(), spec: Box::new(spec) })).unwrap();
            let set = process_plate("Magenta");
            let plate = Separator::new(&d, &set, true).plate("Magenta");
            let NodeKind::Blend { children, spec } = &plate.node(id).unwrap().kind else { panic!("live blend keys") };
            let steps = blend_expand(children, spec);
            assert_eq!(steps.len(), 5);
            for step in &steps[1..4] {
                let case = format!("{cleared:?} against {other:?}, blank first: {blank_first}");
                let Some(Paint::Gradient(g)) = step.appearance.fill().map(|f| &f.paint) else { panic!("{case}: {:?}", step.appearance.items) };
                let points = g.freeform.iter().flat_map(|f| &f.points).map(|p| p.color);
                let colors: Vec<Color> = if cleared == other { g.gradient.stops.iter().map(|s| s.color).collect() } else { points.collect() };
                assert!(!colors.is_empty(), "{case}: {g:?}");
                // Rounding would leave a trace of ink.
                let traces = colors.iter().filter(|c| c.to_rgb().iter().any(|v| (0.9999..1.0).contains(v)));
                assert_eq!(traces.count(), 0, "{case}: {colors:?}");
                if other == GradientKind::Linear {
                    // The freeform gradient has two of its four points in each half.
                    assert_eq!(colors.iter().filter(|c| **c == Color::gray(0.0)).count(), 2, "{case}: {colors:?}");
                }
                if cleared == other {
                    let halves = g.gradient.stops.iter().filter(|s| if blank_first { s.offset <= 0.5 } else { s.offset >= 0.5 });
                    assert_eq!(halves.map(|s| s.color).collect::<Vec<_>>(), [Color::gray(0.0); 2], "{case}: {colors:?}");
                }
            }
        }
    }

    #[test]
    fn mounted_pdf_keeps_tiny_paths_at_large_source_offsets() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::{Appearance, NodeId};
        let mut d = Document::new(100.0, 100.0);
        let frame = Rect::new(100_000.0, 100_000.0, 100_000.001, 100_000.001);
        let art = Node::path(NodeId(1), shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0));
        let mask_rect = Rect::new(frame.x0, frame.y0, frame.center().x, frame.y1);
        let mask_art = Node::path(NodeId(2), shapes::rectangle(mask_rect), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
        let mut mask = vectorcraft_doc::OpacityMask::new(mask_art, true);
        mask.linked = false;
        let masked = art.clone().with_mask(Some(Box::new(mask)));
        for (index, (key, offset, art)) in [("tiny-distant-placement", 10.0, art), ("tiny-distant-masked", 30.0, masked)].into_iter().enumerate() {
            let source = (Document::new(100.0, 100.0), art, frame);
            let mut placed = place_brush_file(&mut d, key, Affine::translate((offset, 10.0)), source);
            let NodeKind::PlacedDocument(link) = &mut placed.kind else { panic!("placed artwork") };
            link.width = 8.0;
            link.height = 8.0;
            d.insert(d.default_layer(), index, placed).unwrap();
        }
        let settings = process_plate("Black");
        let pdf = crate::print(&d, &crate::PrintOptions { settings, ..Default::default() }).unwrap();
        let imported = crate::import(&pdf.bytes).unwrap();
        let pixels = vectorcraft_testkit::raster::render_artboard(&imported);
        let paper = pixels.over_white(5, 5)[0];
        let square = pixels.over_white(14, 14)[0];
        let masked = pixels.over_white(32, 14)[0];
        let clipped = pixels.over_white(36, 14)[0];
        assert!(paper.saturating_sub(square) > 128, "the linked square keeps its area: square {square}, paper {paper}");
        assert!(paper.saturating_sub(masked) > 128, "the unlinked mask shares the artwork's rebased coordinates: {masked}");
        assert_eq!(clipped, paper, "the unlinked mask still clips the artwork");
    }

    #[test]
    fn mounted_symbol_masks_follow_the_artboard_rebase() {
        use craft_geom::{Affine, Point, Rect, shapes};
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
        use vectorcraft_doc::{Appearance, EnvelopeKind, InlineArt, NodeId, OpacityMask, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        let frame = Rect::new(1_000.0, 2_000.0, 1_020.0, 2_020.0);
        let rect = |id, bounds, color| Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        let instance = |id, name: &str, xf| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf });

        let mut linked = Document::new(20.0, 20.0);
        let mut mask = OpacityMask::new(rect(1, Rect::new(frame.x0, frame.y0, frame.x0 + 10.0, frame.y1), Color::WHITE), true);
        mask.linked = false;
        let masked = rect(2, Rect::new(0.0, 0.0, 20.0, 20.0), black).with_mask(Some(Box::new(mask)));
        linked.symbols.push(Symbol { name: "Inner".into(), art: Arc::new(masked.clone()), dynamic: false });
        linked.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(instance(3, "Inner", Affine::IDENTITY)), dynamic: false });
        let art = instance(4, "Outer", Affine::translate(frame.origin().to_vec2()));
        let envelope = Node::new(
            NodeId(5),
            NodeKind::Envelope {
                content: vec![Arc::new(art.clone())],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        );
        let mut text = TextObject::point(Point::ZERO, "", Default::default());
        text.runs = vec![TextRun::inline(InlineArt::new("Inner"), vectorcraft_doc::CharStyle { size: frame.height(), ..Default::default() })];
        let resolved = linked.inline_resolved(&text);
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &resolved);
        let inline_origin = layout.inlines[0].xf * Point::ZERO;
        text.xf = Affine::translate(frame.origin() - inline_origin);
        let inline = Node::new(NodeId(6), NodeKind::Text(Box::new(text)));

        let brush = Brush {
            name: "Masked strip".into(),
            kind: BrushKind::Art(ArtBrush { art: masked, colorization: Colorization::None, ..Default::default() }),
        };
        vectorcraft_brush::store(&mut linked, &[brush]);
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(black), 1.0);
        stroke.stroke_mut().unwrap().brush = Some("Masked strip".into());
        let brush_art = Node::path(NodeId(7), shapes::line((frame.x0, frame.center().y).into(), (frame.x1, frame.center().y).into()), stroke);
        for (index, (kind, art)) in [("instance", art), ("envelope", envelope), ("inline", inline), ("brush", brush_art)].into_iter().enumerate() {
            let pos = Affine::translate((10.0 + 20.0 * index as f64, 10.0));
            let placed = place_brush_file(&mut d, &format!("rebased-mounted-mask-{kind}"), pos, (linked.clone(), art, frame));
            d.insert(d.default_layer(), index, placed).unwrap();
        }

        let printed = printed_plate(&d, process_plate("Black"));
        let pixels = vectorcraft_testkit::raster::render_artboard(&printed);
        let paper = pixels.over_white(5, 5)[0];
        for (i, kind) in ["instance", "envelope", "inline", "brush"].into_iter().enumerate() {
            let masked = pixels.over_white(15 + 20 * i as u32, 20)[0];
            assert!(paper.saturating_sub(masked) > 128, "{kind}: the unlinked mask covers the rebased left half: {masked}");
            assert_eq!(pixels.over_white(25 + 20 * i as u32, 20)[0], paper, "{kind}: the right half stays clipped");
        }
    }

    #[test]
    fn mounted_symbol_patterns_keep_the_phase_of_direct_art() {
        use craft_geom::{Affine, Point, Rect, shapes};
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
        use vectorcraft_doc::{Appearance, EnvelopeKind, InlineArt, NodeId, TextObject, TextRun};
        let mut d = Document::new(100.0, 150.0);
        let frame = Rect::new(1004.0, 2000.0, 1028.0, 2024.0);
        let local = Rect::new(0.0, 0.0, frame.width(), frame.height());
        let rect = |id, bounds, fill| Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0));
        let stripe = rect(1, Rect::new(0.0, 0.0, 4.0, 8.0), Paint::solid(Color::BLACK));
        let mut tile = PatternDef::new("Stripe", vec![Arc::new(stripe)]);
        tile.tile = Rect::new(0.0, 0.0, 8.0, 8.0);
        let paint = vectorcraft_doc::pattern::pattern_paint("Stripe");
        let mut linked = Document::new(24.0, 24.0);
        linked.patterns.push(tile);
        linked.symbols.push(Symbol { name: "Stripe box".into(), art: Arc::new(rect(2, local, paint.clone())), dynamic: false });
        let direct = rect(3, frame, paint.clone());
        let instance =
            Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Stripe box".into(), xf: Affine::translate(frame.origin().to_vec2()) });
        let envelope = Node::new(
            NodeId(5),
            NodeKind::Envelope {
                content: vec![Arc::new(instance.clone())],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        );
        let mut text = TextObject::point(Point::ZERO, "", Default::default());
        text.runs = vec![TextRun::inline(InlineArt::new("Stripe box"), vectorcraft_doc::CharStyle { size: frame.height(), ..Default::default() })];
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &linked.inline_resolved(&text));
        text.xf = Affine::translate(frame.origin() - layout.inlines[0].xf * Point::ZERO);
        let inline = Node::new(NodeId(6), NodeKind::Text(Box::new(text)));

        let ribbon = Brush {
            name: "Patterned ribbon".into(),
            kind: BrushKind::Art(ArtBrush { art: rect(7, local, paint.clone()), colorization: Colorization::None, ..Default::default() }),
        };
        let calligraphic = vectorcraft_brush::find(&linked, "3 pt. Round").unwrap();
        vectorcraft_brush::store(&mut linked, &[ribbon, calligraphic]);
        let stroke = |id, key, brush: &str| {
            let line = shapes::line((frame.x0, frame.center().y).into(), (frame.x1, frame.center().y).into());
            let mut appearance = Appearance::basic(Paint::None, key, 1.0);
            appearance.stroke_mut().unwrap().brush = Some(brush.into());
            Node::path(NodeId(id), line, appearance)
        };
        let ribbon = stroke(8, Paint::solid(Color::BLACK), "Patterned ribbon");
        let calligraphic = stroke(9, paint, "3 pt. Round");
        for (index, art) in [direct, instance, envelope, inline, ribbon, calligraphic].into_iter().enumerate() {
            let pos = Affine::translate((10.0, 5.0 + 24.0 * index as f64));
            let placed = place_brush_file(&mut d, &format!("rebased-mounted-pattern-{index}"), pos, (linked.clone(), art, frame));
            d.insert(d.default_layer(), index, placed).unwrap();
        }
        let printed = printed_plate(&d, process_plate("Black"));
        let pixels = vectorcraft_testkit::raster::render_artboard(&printed);
        let sample = |row: u32| [12, 16, 20, 24].map(|x| pixels.over_white(x, 17 + 24 * row)[0] < 128);
        let expected = sample(0);
        assert_ne!(expected[0], expected[1], "the direct art shows both bands of the pattern");
        for (row, kind) in [(1, "symbol"), (2, "envelope"), (3, "inline symbol"), (4, "art brush"), (5, "calligraphic brush")] {
            assert_eq!(sample(row), expected, "{kind}: its pattern has the same phase as the direct art");
        }
    }

    #[test]
    fn repainted_brushes_apply_white_overprint_to_the_final_paint() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::Appearance;
        use vectorcraft_doc::symbol_overrides::SymbolOverride;
        let mut d = Document::new(100.0, 100.0);
        let background = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
            Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0),
        );
        d.insert(d.default_layer(), 0, background).unwrap();
        let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        for (index, (name, source, final_paint, dy)) in
            [("White to cyan", white.clone(), cyan.clone(), 0.0), ("Cyan to white", cyan.clone(), white.clone(), 30.0)].into_iter().enumerate()
        {
            let mut stroke = brush_line(d.alloc_id(), source, "3 pt. Round");
            stroke.appearance.stroke_mut().unwrap().overprint = true;
            let art = Node::group(d.alloc_id(), vec![Arc::new(stroke)]);
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: true });
            let mut symbol = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((0.0, dy)) });
            symbol.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], stroke: Some(final_paint), ..Default::default() }];
            d.insert(d.default_layer(), index + 1, symbol).unwrap();
        }
        let mut key = |paint, y| {
            let mut stroke = brush_line(d.alloc_id(), paint, "3 pt. Round");
            let style = stroke.appearance.stroke_mut().unwrap();
            style.width = 1.0; // Keep the key and intermediate strokes from overlapping.
            style.overprint = true;
            stroke.transform(Affine::translate((0.0, y - 30.0)), false);
            Arc::new(stroke)
        };
        let children = vec![key(white, 75.0), key(cyan, 95.0)];
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), no_spine: true, ..Default::default() };
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
        d.insert(d.default_layer(), 3, blend).unwrap();

        for discard in [true, false] {
            d.setup.discard_white_overprint = discard;
            let printed = printed_plate(&d, process_plate("Black"));
            let pixels = vectorcraft_testkit::raster::render_artboard(&printed);
            let backdrop = pixels.over_white(5, 30);
            assert_eq!(pixels.over_white(50, 30), backdrop, "the recolored cyan brush leaves the Black ink underneath");
            assert_eq!(pixels.over_white(50, 60)[0] > 128, discard, "the recolored white brush knocks out only when requested");
            assert_eq!(pixels.over_white(50, 75)[0] > 128, discard, "the white blend key knocks out only when requested");
            assert_eq!(pixels.over_white(50, 80), backdrop, "cyan from the other blend key leaves the Black ink underneath");
        }
    }

    #[test]
    fn white_stroke_paint_does_not_knock_out_ink_from_an_uncolorized_brush() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, Scatter};
        use vectorcraft_doc::Appearance;
        let mut d = Document::new(100.0, 100.0);
        let rectangle = |id, bounds, ink| Node::path(id, shapes::rectangle(bounds), Appearance::basic(Paint::solid(ink), Paint::None, 0.0));
        let background = rectangle(d.alloc_id(), Rect::new(0.0, 0.0, 100.0, 100.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        d.insert(d.default_layer(), 0, background).unwrap();
        let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let art = rectangle(d.alloc_id(), Rect::new(0.0, 0.0, 8.0, 8.0), cyan);
        vectorcraft_brush::store(
            &mut d,
            &[
                Brush {
                    name: "Ribbon".into(),
                    kind: BrushKind::Art(ArtBrush { art: art.clone(), colorization: Colorization::None, ..Default::default() }),
                },
                Brush { name: "Scatter".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) },
            ],
        );
        for (index, name) in ["Ribbon", "Scatter"].into_iter().enumerate() {
            let mut stroke = brush_line(d.alloc_id(), Paint::solid(Color::WHITE), name);
            stroke.appearance.stroke_mut().unwrap().overprint = true;
            stroke.transform(craft_geom::Affine::translate((0.0, 30.0 * index as f64)), false);
            d.insert(d.default_layer(), index + 1, stroke).unwrap();
        }
        for (ink, dark) in [("Black", true), ("Cyan", false)] {
            let settings = process_plate(ink);
            let printed = printed_plate(&d, settings.clone());
            let preview = crate::print::plate_document(&d, &settings, ink);
            for (kind, doc) in [("PDF", &printed), ("preview", &preview)] {
                let pixels = vectorcraft_testkit::raster::render_artboard(doc);
                let backdrop = pixels.over_white(5, 30)[0];
                assert_eq!(backdrop < 128, dark, "{kind} {ink}: background");
                for y in [30, 60] {
                    let darkest = (20..80).map(|x| pixels.over_white(x, y)[0]).min().unwrap();
                    let lightest = (20..80).map(|x| pixels.over_white(x, y)[0]).max().unwrap();
                    if dark {
                        assert_eq!(lightest, backdrop, "{kind} {ink}: brush at y={y} preserves the backdrop");
                    } else {
                        assert!(darkest < 128, "{kind} {ink}: brush at y={y} lays down cyan");
                    }
                }
            }
        }
    }

    #[test]
    fn scatter_symbol_paint_knocks_out_white_and_overprints_ink() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
        use vectorcraft_doc::Appearance;

        let mut d = Document::new(100.0, 100.0);
        d.setup.discard_white_overprint = true;
        let bounds = d.artboards[0].rect;
        let rectangle = |id, bounds, ink| Node::path(id, shapes::rectangle(bounds), Appearance::basic(Paint::solid(ink), Paint::None, 0.0));
        let backdrop = rectangle(d.alloc_id(), bounds, Color::cmyk(0.0, 0.0, 0.0, 1.0));
        d.insert(d.default_layer(), 0, backdrop).unwrap();
        let white = rectangle(d.alloc_id(), Rect::new(-10.0, -10.0, 10.0, 0.0), Color::WHITE);
        let cyan = rectangle(d.alloc_id(), Rect::new(-10.0, 0.0, 10.0, 10.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(white), Arc::new(cyan)]));
        d.symbols.push(Symbol { name: "Two paints".into(), art, dynamic: false });
        let tip = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Two paints".into(), xf: Affine::IDENTITY });
        let brush = Brush {
            name: "Symbol stamp".into(),
            kind: BrushKind::Scatter(Scatter { art: tip, size: (25.0, 25.0), colorization: Colorization::None, ..Default::default() }),
        };
        vectorcraft_brush::store(&mut d, &[brush]);
        let mut line = brush_line(d.alloc_id(), Paint::solid(Color::BLACK), "Symbol stamp");
        line.appearance.stroke_mut().unwrap().overprint = true;
        d.insert(d.default_layer(), 1, line).unwrap();
        let printed = printed_plate(&d, process_plate("Black"));
        let pixels = vectorcraft_testkit::raster::render_artboard(&printed);
        assert!((20..80).any(|x| pixels.over_white(x, 25)[0] > 240), "the white symbol paint knocks out Black");
        assert!((20..80).all(|x| pixels.over_white(x, 35)[0] < 32), "the cyan symbol paint preserves Black");
    }

    #[test]
    fn colorized_brush_images_keep_coverage_for_local_and_mounted_stamps() {
        use craft_geom::Affine;
        use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};

        let mut source = separation_report("/DeviceGray", 2, 8, "", "0080", &[], "q 20 0 0 20 -10 -10 cm /Im1 Do Q").document;
        let mut image = None;
        source.walk(|node| {
            if matches!(node.kind, NodeKind::Image(_)) {
                image = Some(node.clone());
            }
        });
        let plain = image.unwrap();
        let NodeKind::Image(im) = &plain.kind else { panic!("expected image") };
        let key = im.key.clone();
        let blob = source.images.remove(&key).unwrap();
        let mut colorized = plain.clone();
        colorized.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
        let stamp = |name: &str, art| Brush {
            name: name.into(),
            kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }),
        };
        let brush = stamp("Colored", colorized.clone());
        let mut missing = colorized;
        let NodeKind::Image(im) = &mut missing.kind else { panic!("expected image") };
        im.key = "missing-image".into();
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert(key.clone(), blob.clone());
        vectorcraft_brush::store(&mut doc, &[brush.clone(), stamp("Plain", plain), stamp("Missing", missing)]);
        let (mut linked, art, frame) = linked_brush_art(brush, true);
        linked.images.insert(key.clone(), blob.clone());
        let owner = "colorized-brush-mount";
        let placed = place_brush_file(&mut doc, owner, Affine::IDENTITY, (linked, art, frame));
        doc.insert(doc.default_layer(), 0, placed).unwrap();

        let plate = crate::print::plate_document(&doc, &process_plate("Cyan"), "Cyan");
        let local = BrushLookup::default();
        let get_key = |brush: &Brush| {
            let NodeKind::Image(im) = &brush.art()[0].kind else { panic!("expected image tip") };
            im.key.clone()
        };
        let local_key = |name| get_key(&local.get(&plate, name).unwrap());
        let mounted = plate.symbols.iter().find(|s| s.name == format!("{RESOURCE_PREFIX}{owner}/Line")).unwrap();
        let brush = local.stroke(&plate, mounted.art.appearance.stroke().unwrap()).unwrap();
        for (coverage, ordinary) in [(local_key("Colored"), key.clone()), (get_key(&brush), format!("{RESOURCE_PREFIX}{owner}/{key}"))] {
            assert_ne!(coverage, ordinary);
            assert_eq!(plate.images[&coverage], blob);
            assert_ne!(plate.images[&ordinary], blob);
        }
        assert_eq!(local_key("Plain"), key);
        assert_eq!(local_key("Missing"), "missing-image");
        assert!(!plate.images.contains_key("missing-image"));
    }

    #[test]
    fn overprinting_symbol_stamps_keep_gray_samples_for_colorization() {
        use craft_geom::Affine;
        use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};

        let mut d = Document::new(100.0, 100.0);
        d.setup.discard_white_overprint = true;
        let source = separation_report("/DeviceGray", 2, 8, "", "0080", &[], "q 20 0 0 20 -10 -10 cm /Im1 Do Q").document;
        let mut image = None;
        source.walk(|node| {
            if matches!(node.kind, NodeKind::Image(_)) {
                image = Some(node.clone());
            }
        });
        let mut art = image.unwrap();
        let NodeKind::Image(im) = &art.kind else { panic!("expected image art") };
        let key = im.key.clone();
        let original = source.images[&key].clone();
        assert!(original.takes_colorize());
        d.images.extend(source.images);
        art.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
        d.symbols.push(Symbol { name: "Gray image".into(), art: Arc::new(art), dynamic: false });
        let tip = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Gray image".into(), xf: Affine::IDENTITY });
        let brush = Brush {
            name: "Image stamp".into(),
            kind: BrushKind::Scatter(Scatter { art: tip, size: (25.0, 25.0), colorization: Colorization::None, ..Default::default() }),
        };
        let mut line = brush_line(d.alloc_id(), Paint::solid(Color::BLACK), &brush.name);
        line.appearance.stroke_mut().unwrap().overprint = true;
        let id = line.id;
        d.insert(d.default_layer(), 0, line).unwrap();
        vectorcraft_brush::store(&mut d, &[brush]);

        let plate = crate::print::plate_document(&d, &process_plate("Cyan"), "Cyan");
        let line = plate.node(id).unwrap();
        let stroke = line.appearance.stroke().unwrap();
        let brush = vectorcraft_brush::BrushLookup::default().stroke(&plate, stroke).unwrap();
        let path = line.path_data().unwrap().to_bezpath();
        let (pieces, _) = vectorcraft_brush::drawing_pieces(&plate, &brush, &path, stroke, plate.brush_plate.as_ref());
        let mut keys = Vec::new();
        for piece in pieces {
            piece.walk(&mut |node| {
                if let NodeKind::Image(im) = &node.kind {
                    keys.push(im.key.clone());
                }
            });
        }
        assert!(!keys.is_empty());
        assert!(keys.iter().all(|key| plate.images[key] == original), "every stamp uses the original gray samples");
        assert_ne!(plate.images[&key], original);
    }

    #[test]
    fn painted_brush_clipping_paths_keep_overprinting() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
        use vectorcraft_doc::Appearance;

        let white = Paint::solid(Color::gray(0.0));
        let black = Paint::solid(Color::gray(1.0));
        let backdrop = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 1.0));
        let rectangle = |id, bounds, look| Node::path(id, shapes::rectangle(bounds), look);
        let inked_fill = Appearance::basic(black.clone(), Paint::None, 0.0);
        for (case, look, member, inked_edge, opacity) in [
            ("unpainted", Appearance::default(), None, false, 1.0),
            ("white fill", Appearance::basic(white.clone(), Paint::None, 0.0), None, false, 1.0),
            ("inked fill", inked_fill.clone(), None, true, 1.0),
            ("inked stroke", Appearance::basic(Paint::None, black.clone(), 2.0), None, true, 1.0),
            ("translucent inked stroke", Appearance::basic(Paint::None, black.clone(), 2.0), None, true, 0.75),
            ("unpainted compound", Appearance::default(), Some(inked_fill.clone()), false, 1.0),
            ("white compound", Appearance::basic(white.clone(), Paint::None, 0.0), Some(inked_fill), false, 1.0),
        ] {
            let mut d = Document::new(100.0, 100.0);
            d.setup.discard_white_overprint = true;
            let background = rectangle(d.alloc_id(), d.artboards[0].rect, Appearance::basic(backdrop.clone(), Paint::None, 0.0));
            d.insert(d.default_layer(), 0, background).unwrap();
            let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
            let cyan_patch = rectangle(d.alloc_id(), Rect::new(55.0, 10.0, 80.0, 50.0), Appearance::basic(cyan, Paint::None, 0.0));
            d.insert(d.default_layer(), 1, cyan_patch).unwrap();
            let bounds = Rect::new(0.0, 0.0, 8.0, 8.0);
            let mut clip = if let Some(member) = member {
                let child = rectangle(d.alloc_id(), bounds, member);
                let mut compound =
                    Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(child)], rule: craft_geom::FillRule::NonZero });
                compound.appearance = look.into();
                compound
            } else {
                rectangle(d.alloc_id(), bounds, look)
            };
            clip.set_clipping_path(true);
            let body = rectangle(d.alloc_id(), bounds.inflate(0.0, -2.0), Appearance::basic(Paint::solid(Color::gray(0.25)), Paint::None, 0.0));
            let art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(body)], clip: true });
            // Tints and Shades maps the light-gray body to the white key and keeps the black endpoint.
            let brush = Brush {
                name: "Clipped".into(),
                kind: BrushKind::Art(ArtBrush { art, colorization: Colorization::TintsAndShades, ..Default::default() }),
            };
            let mut stroke = brush_line(d.alloc_id(), white.clone(), &brush.name);
            let style = stroke.appearance.stroke_mut().unwrap();
            style.overprint = true;
            style.opacity = opacity;
            vectorcraft_brush::store(&mut d, &[brush]);
            d.insert(d.default_layer(), 2, stroke).unwrap();

            for ink in ["Black", "Cyan"] {
                let settings = process_plate(ink);
                let printed = printed_plate(&d, settings.clone());
                let preview = crate::print::plate_document(&d, &settings, ink);
                for (output, doc) in [("PDF", &printed), ("preview", &preview)] {
                    let pixels = vectorcraft_testkit::raster::render_artboard(doc);
                    assert!(pixels.over_white(5, 30)[0] < 128, "{output} {ink} {case}: the background prints");
                    assert!(pixels.over_white(50, 30)[0] > 128, "{output} {ink} {case}: the white center knocks out");
                    if inked_edge {
                        assert!(pixels.over_white(65, 16)[0] < 128, "{output} {ink} {case}: the edge prints Black over Cyan");
                    }
                }
            }
        }
    }

    #[test]
    fn paper_white_brushes_knock_out_only_with_discard_white_overprint() {
        use craft_geom::{Affine, PathData, Rect, SubPath, shapes};
        use vectorcraft_doc::{Appearance, NodeId, StrokeLayer};
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut d = Document::new(100.0, 100.0);
        let background =
            Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0));
        d.insert(d.default_layer(), 0, background).unwrap();
        let stroke = |id, y, paint: Color, brush: &str| {
            let mut style = StrokeLayer::new(Paint::solid(paint), 2.0);
            style.brush = Some(brush.into());
            style.overprint = true;
            Node::path(
                id,
                PathData::new(vec![SubPath::polyline(&[(10.0, y).into(), (90.0, y).into()], false)]),
                Appearance { items: vec![AppearanceItem::Stroke(style)], ..Default::default() },
            )
        };
        let white = stroke(d.alloc_id(), 20.0, Color::WHITE, "3 pt. Round");
        let white_id = white.id;
        d.insert(d.default_layer(), 1, white).unwrap();
        let cyan = stroke(d.alloc_id(), 40.0, Color::cmyk(1.0, 0.0, 0.0, 0.0), "3 pt. Round");
        d.insert(d.default_layer(), 2, cyan).unwrap();
        let missing = stroke(d.alloc_id(), 60.0, Color::WHITE, "Missing");
        d.insert(d.default_layer(), 3, missing).unwrap();
        let linked = (Document::new(100.0, 100.0), stroke(NodeId(1), 80.0, Color::WHITE, "3 pt. Round"), bounds);
        let placement = place_brush_file(&mut d, "white-overprint-brush", Affine::IDENTITY, linked);
        d.insert(d.default_layer(), 4, placement).unwrap();

        for discard in [false, true] {
            d.setup.discard_white_overprint = discard;
            let settings = process_plate("Black");
            let plate = crate::print::plate_document(&d, &settings, "Black");
            assert!(plate.node(white_id).unwrap().appearance.stroke().unwrap().overprint);
            let pdf = crate::print(&d, &crate::PrintOptions { settings, ..Default::default() }).unwrap();
            let imported = crate::import(&pdf.bytes).unwrap();
            let pixels = vectorcraft_testkit::raster::render_artboard(&imported);
            for y in [20, 60, 80] {
                assert_eq!(pixels.over_white(50, y)[0] > 128, discard, "white stroke at y={y}");
            }
            assert!(pixels.over_white(50, 40)[0] < 32, "cyan has no Black ink and leaves the backdrop");
        }
    }

    fn process_plate(ink: &str) -> PrintSettings {
        let others: Vec<_> =
            cms::PROCESS_PLATES.iter().filter(|name| **name != ink).map(|name| serde_json::json!({"name": name, "print": false})).collect();
        serde_json::from_value(serde_json::json!({
            "placement": {"origin": "topLeft"}, "autoRotate": false,
            "color": {"preserveNumbers": true},
            "output": {"mode": "separations", "overprintBlack": false, "inks": others}
        }))
        .unwrap()
    }

    fn printed_plate(doc: &Document, settings: PrintSettings) -> Document {
        let bytes = crate::print(doc, &crate::PrintOptions { settings, ..Default::default() }).unwrap().bytes;
        crate::import(&bytes).unwrap()
    }

    fn brush_line(id: vectorcraft_doc::NodeId, paint: Paint, brush: &str) -> Node {
        let mut appearance = vectorcraft_doc::Appearance::basic(Paint::None, paint, 4.0);
        appearance.stroke_mut().unwrap().brush = Some(brush.into());
        let path = craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&[(10.0, 30.0).into(), (90.0, 30.0).into()], false)]);
        Node::path(id, path, appearance)
    }

    /// The effects in a brush's art apply in its own colors, before the pieces take the ink of a plate: a red
    /// stamp that Hue/Saturation turns green prints the inks that the same pieces print as objects, also when
    /// the stamp is a symbol, with the effect in its art, on the instance that the brush holds or on a group
    /// around it. So does a stamp that Transform makes larger.
    #[test]
    fn effects_in_brush_art_apply_before_the_plate() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
        use vectorcraft_doc::NodeId;

        let green = ("adjust.hueSaturation", serde_json::json!({"hue": 120.0}));
        let larger = ("distort.transform", serde_json::json!({"scaleH": 150.0, "scaleV": 150.0}));
        let stamp = |effect: Option<&(&str, serde_json::Value)>| {
            let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), Paint::None, 0.0);
            // The 4 pt stroke draws it at 20 x 20 pt. It lies around its origin, by which a brush places a symbol.
            let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(-2.5, -2.5, 2.5, 2.5)), red);
            n.appearance.effects =
                effect.map(|(id, params)| vectorcraft_doc::Effect { id: (*id).into(), params: params.clone(), visible: true }).into_iter().collect();
            n
        };
        let places = ["a path", "a symbol", "an instance", "a group"];
        let cases = [&green, &larger].into_iter().flat_map(|fx| places.into_iter().flat_map(move |on| [false, true].map(|white| (fx, on, white))));
        for (effect, effect_on, discard_white) in cases {
            let made = |effect: Option<&(&str, serde_json::Value)>| {
                let mut brushed = Document::new(100.0, 60.0);
                brushed.setup.discard_white_overprint = discard_white;
                let mut art = stamp(effect);
                if effect_on != "a path" {
                    let effects = if effect_on == "a symbol" { vec![] } else { std::mem::take(&mut art.appearance.effects) };
                    brushed.symbols.push(Symbol { name: "Stamp".into(), art: Arc::new(art), dynamic: false });
                    art = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
                    if effect_on == "a group" {
                        art = Node::group(NodeId(0), vec![Arc::new(art)]);
                    }
                    art.appearance.effects = effects;
                }
                let kind = BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() });
                let brush = Brush { name: "Stamps".into(), kind };
                let line = brush_line(brushed.alloc_id(), Paint::solid(Color::BLACK), &brush.name);
                let path = line.path_data().unwrap().to_bezpath();
                let pieces = vectorcraft_brush::stroke_pieces(&brushed, &brush, &path, line.appearance.stroke().unwrap());
                let mut objects = brushed.clone();
                for mut piece in pieces {
                    piece.id = objects.alloc_id();
                    objects.insert(objects.default_layer(), usize::MAX, piece).unwrap();
                }
                brushed.insert(brushed.default_layer(), 0, line).unwrap();
                vectorcraft_brush::store(&mut brushed, &[brush]);
                (brushed, objects)
            };
            // The gray that each plate prints in the middle of a stamp and where only a larger one reaches.
            let inks = |d: &Document| {
                ["Cyan", "Magenta", "Yellow"].map(|ink| {
                    let plate = vectorcraft_testkit::raster::render_artboard(&printed_plate(d, process_plate(ink)));
                    [30, 43].map(|y| plate.over_white(50, y))
                })
            };
            let (brushed, objects) = made(Some(effect));
            let what = format!("{} on {effect_on}, Discard White Overprint {discard_white}", effect.0);
            assert_eq!(inks(&brushed), inks(&objects), "{what}");
            assert_ne!(inks(&brushed), inks(&made(None).0), "the stamp prints other inks without the effect: {what}");
        }
    }

    /// Brush art that takes plate ink has its color adjustments hidden. The source art keeps them for baking.
    #[test]
    fn a_stamped_symbol_in_plate_ink_has_no_live_color_adjustment() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::NodeId;

        let mut doc = Document::new(100.0, 60.0);
        let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let mut art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), red);
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "adjust.hueSaturation".into(),
            params: serde_json::json!({"hue": 120.0}),
            visible: true,
        });
        doc.symbols.push(Symbol { name: "Stamp".into(), art: Arc::new(art), dynamic: false });
        let art = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let line = brush_line(doc.alloc_id(), Paint::solid(Color::BLACK), "Stamps");
        doc.insert(doc.default_layer(), 0, line).unwrap();
        let in_rip: PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "inRipSeparations"}})).unwrap();
        let separated = |postscript| Separator::new(&doc, &PrintSettings::default(), postscript).plate("Cyan");
        for (what, page) in
            [("a plate", separated(false)), ("a PostScript plate", separated(true)), ("an In-RIP page", in_rip_document(&doc, &in_rip))]
        {
            let (drawn, plate) = (&page.symbols[0].art, page.brush_plate.as_ref().unwrap());
            let source = plate.source_symbol_art("Stamp").unwrap();
            assert_eq!([drawn.as_ref(), source].map(vectorcraft_effects::has_adjustment), [false, true], "{what}");
            assert_eq!(source.appearance.fill_paint(), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), "{what}");
            assert_ne!(drawn.appearance.fill_paint(), source.appearance.fill_paint(), "{what}");
            let mut piece = source.clone();
            plate.convert(&mut piece);
            assert!(piece.path_data().is_some() && !vectorcraft_effects::has_adjustment(&piece), "{what}");
        }
    }

    /// Brush art, made for the plate when its stroke is drawn, takes the modes of spot inks there.
    #[test]
    fn a_spot_inks_plate_makes_its_brush_art_for_a_spot_ink() {
        let doc = Document::new(100.0, 100.0);
        for postscript in [false, true] {
            let on_spot_ink = |ink: &str| Separator::new(&doc, &PrintSettings::default(), postscript).plate(ink).brush_plate.unwrap().is_spot_ink();
            assert!(on_spot_ink("Gold") && !on_spot_ink("Cyan"), "PostScript: {postscript}");
        }
    }

    #[test]
    fn a_gradient_brush_retains_its_process_ink() {
        use vectorcraft_color::{Gradient, GradientPaint};
        use vectorcraft_testkit::raster::render_artboard;
        let mut doc = Document::new(100.0, 100.0);
        let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.0))];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let line = brush_line(doc.alloc_id(), paint, "3 pt. Round");
        doc.insert(doc.default_layer(), 0, line).unwrap();

        let pixels = render_artboard(&printed_plate(&doc, process_plate("Magenta")));
        assert!(pixels.over_white(22, 30)[0].saturating_sub(pixels.over_white(78, 30)[0]) > 80, "the stroke prints its gradient coverage");
    }

    #[test]
    fn repainted_symbol_brushes_print_with_the_instances_ink() {
        use craft_geom::Affine;
        use vectorcraft_testkit::raster::render_artboard;
        let mut doc = Document::new(100.0, 100.0);
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let line = brush_line(doc.alloc_id(), cyan, "3 pt. Round");
        doc.symbols.push(Symbol { name: "Line".into(), art: Arc::new(line), dynamic: true });
        for (slot, y) in [0.0, 30.0].into_iter().enumerate() {
            let mut inst = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::translate((0.0, y)) });
            if slot == 0 {
                inst.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { stroke: Some(magenta.clone()), ..Default::default() });
            } else {
                inst.appearance.set_fill(magenta.clone());
            }
            doc.insert(doc.default_layer(), slot, inst).unwrap();
        }
        let cyan = render_artboard(&printed_plate(&doc, process_plate("Cyan")));
        let magenta = render_artboard(&printed_plate(&doc, process_plate("Magenta")));
        for y in [30, 60] {
            assert!(cyan.over_white(50, y)[0].saturating_sub(magenta.over_white(50, y)[0]) > 192, "only the instance's Magenta prints at y={y}");
        }
    }

    #[test]
    fn preview_separates_the_ink_of_generated_brush_art() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
        use vectorcraft_testkit::raster::render_artboard;
        let mut doc = Document::new(100.0, 100.0);
        let art = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 4.0, 8.0)),
            vectorcraft_doc::Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        vectorcraft_brush::store(
            &mut doc,
            &[Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() }) }],
        );
        let line = brush_line(doc.alloc_id(), Paint::solid(Color::BLACK), "Ribbon");
        let tile = doc.artboards[0].rect;
        let mut pattern = PatternDef::new("Ribbon tile", vec![Arc::new(line.clone())]);
        pattern.tile = tile;
        doc.patterns.push(pattern);
        let pattern = Paint::Pattern { pattern: "Ribbon tile".into(), xf: craft_geom::Affine::translate((0.0, 40.0)) };
        let fill = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 50.0, 100.0, 90.0)),
            vectorcraft_doc::Appearance::basic(pattern, Paint::None, 0.0),
        );
        doc.insert(doc.default_layer(), 0, line).unwrap();
        doc.insert(doc.default_layer(), 1, fill).unwrap();

        for (ink, paints) in [("Black", false), ("Magenta", true)] {
            let settings = process_plate(ink);
            let preview = render_artboard(&crate::plate_document(&doc, &settings, ink));
            let printed = render_artboard(&printed_plate(&doc, settings));
            for y in [30, 70] {
                let sample = preview.over_white(50, y);
                assert_eq!(sample, printed.over_white(50, y), "preview matches the printed ink at y={y}");
                assert_eq!(sample[0] < 64, paints, "coverage on the {ink} plate at y={y}");
            }
        }
    }

    #[test]
    fn a_link_used_only_by_a_linked_scatter_brush_exports() {
        use craft_geom::{Affine, Rect};
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_testkit::raster::render_artboard;
        fn tip_art() -> (Document, Node, Rect) {
            let mut tile = Document::new(8.0, 8.0);
            let frame = tile.artboards[0].rect;
            let square = Node::path(
                tile.alloc_id(),
                craft_geom::shapes::rectangle(frame),
                vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            (tile, square, frame)
        }
        // The nested read uses a qualified key. Teach the loader about the fixture bytes so the
        // export can read them under that key instead of relying on the locally primed read.
        vectorcraft_doc::placed_document::set_loader(|_, bytes| (bytes.as_slice() == b"scatter-tip").then(tip_art));
        let mut linked = Document::new(100.0, 100.0);
        let tip = place_brush_file(&mut linked, "scatter-tip", Affine::IDENTITY, tip_art());
        let brush = Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art: tip, spacing: (160.0, 160.0), ..Default::default() }) };
        vectorcraft_brush::store(&mut linked, &[brush]);
        let line = brush_line(linked.alloc_id(), Paint::solid(Color::BLACK), "Stamps");
        let mut host = Document::new(100.0, 100.0);
        let art = place_brush_file(&mut host, "scatter-source", Affine::IDENTITY, (linked, line, Rect::new(0.0, 0.0, 100.0, 100.0)));
        host.insert(host.default_layer(), 0, art).unwrap();

        let pdf = crate::export(&host, &Default::default()).unwrap();
        let pixels = render_artboard(&crate::import(&pdf).unwrap());
        assert!((15..85).any(|x| pixels.over_white(x, 22)[0] < 64), "the nested link draws beyond the unbrushed stroke");
    }

    #[test]
    fn sibling_repeats_in_mounted_art_share_the_pdf_generation_budget() {
        use craft_geom::{Affine, Rect};
        use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec};
        use vectorcraft_testkit::raster::render_artboard;
        let mut linked = Document::new(100.0, 100.0);
        let frame = linked.artboards[0].rect;
        let mut children = Vec::new();
        for y in [20.0, 60.0] {
            let square = Node::path(
                linked.alloc_id(),
                craft_geom::shapes::rectangle(Rect::new(10.0, y, 15.0, y + 5.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            let kind = RepeatKind::Grid {
                h_spacing: 2.0,
                v_spacing: 0.0,
                rows: 1,
                cols: 8,
                grid_type: Default::default(),
                flip_rows: false,
                flip_cols: false,
            };
            children.push(Arc::new(Node::new(linked.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![Arc::new(square)] }))));
        }
        let group = Node::group(linked.alloc_id(), children);
        let mut host = Document::new(100.0, 100.0);
        let art = place_brush_file(&mut host, "budget-source", Affine::IDENTITY, (linked, group, frame));
        host.insert(host.default_layer(), 0, art).unwrap();

        let draw = || render_artboard(&crate::import(&crate::export(&host, &Default::default()).unwrap()).unwrap());
        let ordinary = draw();
        assert!(ordinary.over_white(12, 22)[0] < 64 && ordinary.over_white(12, 62)[0] < 64);
        // There is room for the mounted group and one expanded repeat.
        let limited = crate::export::GENERATION_LIMIT.replace(25);
        let cropped = draw();
        crate::export::GENERATION_LIMIT.set(limited);
        assert!(cropped.over_white(12, 22)[0] < 64 && cropped.over_white(12, 62)[0] > 192, "only the first repeat fits the shared budget");
    }

    /// A placed file on a page of 100 by 100 points with a distorted Repeater and a black square at
    /// (80, 80), under `key` in `host`, and [`Node::count`] of its art as the file has it.
    fn place_distorted_repeater(host: &mut Document, key: &str) -> (Node, usize) {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::repeater::BoundaryDistortion;
        use vectorcraft_doc::{Appearance, Effect, RepeatKind, RepeatSpec};
        let mut linked = Document::new(100.0, 100.0);
        let frame = linked.artboards[0].rect;
        let mut square =
            |rect| Arc::new(Node::path(linked.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let mut spec = RepeatSpec::repeater(vec![square(Rect::new(0.0, 0.0, 5.0, 5.0))], square(Rect::new(0.0, 0.0, 50.0, 50.0)));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.distorted = true;
        let effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveH": 5 }), visible: true }];
        grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
        let plain = square(Rect::new(70.0, 70.0, 90.0, 90.0));
        let repeater = Arc::new(Node::new(linked.alloc_id(), NodeKind::Repeat(spec)));
        let group = Node::group(linked.alloc_id(), vec![repeater, plain]);
        let count = group.count();
        (place_brush_file(host, key, Affine::IDENTITY, (linked, group, frame)), count)
    }

    /// A knockout group in live art is drawn through soft masks of its placed art. When those masks leave
    /// too little of the generation budget to draw the same art, the group is written as a PDF knockout
    /// group, so no mask keeps the distorted shape of art that is written undistorted.
    #[test]
    fn knockout_masks_give_way_when_the_placed_art_they_draw_no_longer_fits() {
        use crate::export::{GENERATION_LIMIT, KNOCKOUT_SHAPES};
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Knockout, RepeatKind, RepeatSpec};
        use vectorcraft_effects::REPEATER_UNDISTORTED;
        let mut host = Document::new(100.0, 100.0);
        let (mut placed, _) = place_distorted_repeater(&mut host, "knockout-budget");
        // The mask of the lowest square draws the placed art, whose opacity does not define its knockout
        // shape. The opacity of the top square does, so the group needs masks.
        let [below, mut top] = [(); 2].map(|()| {
            let page = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
            Node::path(host.alloc_id(), page, Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0))
        });
        placed.opacity = 0.5;
        (top.opacity, top.knockout_shape) = (0.5, true);
        let mut group = Node::group(host.alloc_id(), [below, placed, top].map(Arc::new).to_vec());
        group.knockout = Knockout::On;
        // The copies of a repeat share one budget with the placed art in them.
        let kind =
            RepeatKind::Grid { h_spacing: 0.0, v_spacing: 0.0, rows: 1, cols: 1, grid_type: Default::default(), flip_rows: false, flip_cols: false };
        let repeat = Node::new(host.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![Arc::new(group)] }));
        host.insert(host.default_layer(), 0, repeat).unwrap();

        let warned = |limit: usize| {
            let limited = GENERATION_LIMIT.replace(limit);
            let report = crate::export_with_report(&host, &Default::default()).unwrap();
            GENERATION_LIMIT.set(limited);
            [REPEATER_UNDISTORTED, KNOCKOUT_SHAPES].map(|w| report.warnings.iter().any(|x| x == w))
        };
        // The least limit at which the masks and the drawn art fit.
        let (mut short, mut room) = (20, 100_000);
        assert_eq!((warned(short), warned(room)), ([true; 2], [false; 2]));
        while room - short > 1 {
            let limit = (short + room) / 2;
            *(if warned(limit) == [false; 2] { &mut room } else { &mut short }) = limit;
        }
        // One object less leaves the masks whole and the drawn art without room.
        assert_eq!(warned(short), [true; 2], "the masks are left out with the distortion");
    }

    /// Baked art of a placed file that does not fit in the generation budget gives way to the art of the
    /// file: what else is in the file is still written, and the export says that the Repeater is not
    /// distorted.
    #[test]
    fn placed_art_too_large_when_baked_is_written_as_the_file_has_it() {
        use vectorcraft_effects::REPEATER_UNDISTORTED;
        use vectorcraft_testkit::raster::render_artboard;
        let mut host = Document::new(100.0, 100.0);
        let (art, count) = place_distorted_repeater(&mut host, "baked-too-large");
        let room = count + 1;
        host.insert(host.default_layer(), 0, art).unwrap();

        let draw = || {
            let report = crate::export_with_report(&host, &Default::default()).unwrap();
            let pixels = render_artboard(&crate::import(&report.bytes).unwrap());
            let warned = [REPEATER_UNDISTORTED, "placed artwork exceeded the live expansion limit"].map(|w| report.warnings.iter().any(|x| x == w));
            (pixels.over_white(80, 80)[0] < 64, warned)
        };
        assert_eq!(draw(), (true, [false; 2]), "the baked art fits");
        // There is room for the placed document and the art as the file has it.
        let limited = crate::export::GENERATION_LIMIT.replace(room);
        let short = draw();
        crate::export::GENERATION_LIMIT.set(limited);
        assert_eq!(short, (true, [true; 2]), "the other art of the file is written");
    }

    #[test]
    fn translated_placed_scatter_masks_match_preview_and_export() {
        assert_placed_scatter_mask(false);
    }

    #[test]
    fn repeated_placed_scatter_masks_match_preview_and_export() {
        assert_placed_scatter_mask(true);
    }

    fn assert_placed_scatter_mask(repeated: bool) {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::{Appearance, NodeId, OpacityMask};
        use vectorcraft_testkit::raster::{perceptual_diff, render_region};
        let mut doc = Document::new(if repeated { 270.0 } else { 160.0 }, 120.0);
        let bounds = doc.artboards[0].rect;
        let brush = Brush {
            name: "Random dashes".into(),
            kind: BrushKind::Scatter(Scatter {
                art: Node::path(
                    NodeId(0),
                    craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0)),
                    Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
                ),
                size: (60.0, 140.0),
                scatter: (-180.0, 180.0),
                rotation: (-45.0, 45.0),
                ..Default::default()
            }),
        };
        // Read files are kept by key for every test of the process: each document has a key of its own.
        let key = if repeated { "repeated-scatter-mask" } else { "translated-scatter-mask" };
        let placed = place_brush_file(&mut doc, key, craft_geom::Affine::translate((31.0, 13.0)), linked_brush_art(brush, true));
        let mask = if repeated {
            let grid = vectorcraft_doc::RepeatKind::Grid {
                h_spacing: 10.0,
                v_spacing: 0.0,
                rows: 1,
                cols: 2,
                grid_type: Default::default(),
                flip_rows: false,
                flip_cols: false,
            };
            let repeat = vectorcraft_doc::RepeatSpec { kind: grid, source: vec![Arc::new(placed)] };
            Node::new(doc.alloc_id(), NodeKind::Repeat(repeat))
        } else {
            placed
        };
        let owner = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(bounds),
            Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0),
        )
        .with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        doc.insert(doc.default_layer(), 0, owner).unwrap();
        let settings = black_plate_settings();
        let plate = crate::plate_document(&doc, &settings, "Black");
        let preview = render_region(&plate, bounds, 2.0);
        let report = crate::print(&doc, &crate::PrintOptions { settings, ..Default::default() }).unwrap();
        let imported = crate::import(&report.bytes).unwrap();
        let printed = render_region(&imported, bounds, 2.0);
        assert!((70..240).any(|x| (95..155).any(|y| preview.over_white(x, y)[0] < 64)), "the scatter mask reveals ink");
        let difference = perceptual_diff(&preview, &printed, 24.0);
        assert!(difference.bad_pixels < 100, "{difference:?}");
    }

    /// The imported images' blobs, in paint order.
    fn image_blobs(d: &Document) -> Vec<(ImageBlob, bool)> {
        let mut out = vec![];
        for l in &d.layers {
            l.walk(&mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    out.push((d.images[&im.key].clone(), n.extras().colorize.is_some()));
                }
            });
        }
        out
    }

    /// A synthetic image page with optional extra objects and its import diagnostics.
    fn separation_report(space: &str, w: u32, bpc: u8, more: &str, hex: &str, extra: &[&str], content: &str) -> ImportReport {
        let filter = if more.contains("/Filter") { "" } else { "/Filter /ASCIIHexDecode" };
        let image = format!(
            "<< /Type /XObject /Subtype /Image /Width {w} /Height 1 /ColorSpace {space} /BitsPerComponent {bpc} {more} {filter} /Length {} >>\nstream\n{hex}>\nendstream",
            hex.len() + 1
        );
        let resources = format!("/XObject << /Im1 {} 0 R >>", first_extra(1));
        let mut objects = vec![image.as_str()];
        objects.extend_from_slice(extra);
        let pdf = pdf_with(&[PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) }], &objects, None);
        import_with_report(&pdf, &ImportOptions::default()).unwrap()
    }

    /// Mask instances use original pixels while ordinary instances still separate.
    #[test]
    fn symbol_opacity_masks_keep_private_pixels_and_nested_definitions() {
        use vectorcraft_doc::{NodeId, OpacityMask, Symbol};
        let instance = |name: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
        for scenario in ["shared", "cycle", "missing-image", "missing-symbol"] {
            let mut d = separation_report("/DeviceRGB", 2, 8, "", "FF00000000FF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut source = None;
            d.walk(|n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    source = Some(n.clone());
                }
            });
            let source = source.unwrap();
            let NodeKind::Image(im) = &source.kind else { panic!("image") };
            let original = d.images[&im.key].clone();
            let collision = format!("{}.opacity-mask", im.key);
            d.images.insert(collision.clone(), original.clone());
            if scenario == "missing-image" {
                d.images.remove(&im.key);
            }
            d.symbols.push(Symbol { name: "Pixels".into(), art: Arc::new(source.clone()), dynamic: true });
            let mut children = vec![Arc::new(instance("Pixels")), Arc::new(instance("Pixels"))];
            if scenario == "cycle" {
                children.push(Arc::new(instance("Outer")));
            }
            let outer = Node::group(d.alloc_id(), children);
            d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
            // An existing definition must not be overwritten by a private copy.
            d.symbols.push(Symbol { name: "Outer.opacity-mask".into(), art: Arc::new(source.clone()), dynamic: false });
            d.set_symbol_nine_slice("Outer", Some(Default::default()));
            d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({"Outer": [60.0, 40.0]}));
            let target = if scenario == "missing-symbol" { "Absent" } else { "Outer" };
            let mut owner = Node::group(d.alloc_id(), vec![Arc::new(instance("Outer"))]);
            owner.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(target), true)));
            d.insert(d.default_layer(), 0, owner).unwrap();
            let settings = PrintSettings::default();
            let plate = Separator::new(&d, &settings, false).plate("SpotRed");
            // Ordinary definitions still print as artwork, and the source document stays intact.
            if scenario != "missing-image" {
                assert_eq!(image::load_from_memory(&plate.images[&im.key].bytes).unwrap().into_rgb8().into_raw(), [255; 6]);
                assert_eq!(d.images[&im.key], original);
            }
            let mut target = None;
            plate.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    let NodeKind::SymbolInstance { symbol, .. } = &mask.art.kind else { panic!("instance") };
                    target = Some(symbol.clone());
                }
            });
            let target = target.unwrap();
            if scenario == "missing-symbol" {
                assert_eq!(target, "Absent");
                assert_eq!(plate.symbols.len(), d.symbols.len());
                continue;
            }
            assert_ne!(target, "Outer");
            assert_ne!(target, "Outer.opacity-mask");
            assert_eq!(plate.symbol_nine_slice(&target), d.symbol_nine_slice("Outer"));
            assert_eq!(plate.symbol_natural_xf(&target), d.symbol_natural_xf("Outer"));
            let outer = plate.symbols.iter().find(|s| s.name == target).unwrap();
            let children = outer.art.children().unwrap();
            let NodeKind::SymbolInstance { symbol: pixels, .. } = &children[0].kind else { panic!("nested instance") };
            let NodeKind::SymbolInstance { symbol: again, .. } = &children[1].kind else { panic!("nested instance") };
            assert_eq!(pixels, again, "shared definitions stay shared");
            let private = plate.symbols.iter().find(|s| s.name == *pixels).unwrap();
            assert!(private.dynamic);
            let NodeKind::Image(mask_image) = &private.art.kind else { panic!("private image") };
            if scenario == "missing-image" {
                assert_eq!(mask_image.key, im.key);
                assert!(!plate.images.contains_key(&mask_image.key));
            } else {
                assert_ne!(mask_image.key, collision);
                assert_eq!(plate.images[&mask_image.key], original);
            }
            if scenario == "cycle" {
                let NodeKind::SymbolInstance { symbol, .. } = &children[2].kind else { panic!("cycle") };
                assert_eq!(symbol, &target, "cycles refer to their private copy");
            }
            assert_eq!(plate.symbols.len(), d.symbols.len() + 2, "one private definition per referenced symbol");
        }
    }

    /// Pattern tiles and inline graphics in masks also retain their shared image dependencies.
    #[test]
    fn opacity_mask_patterns_and_inline_graphics_keep_private_resources() {
        use vectorcraft_doc::{Appearance, InlineArt, NodeId, OpacityMask, PatternDef, Symbol, TextObject, TextRun};
        for missing in [false, true] {
            let mut d = separation_report("/DeviceRGB", 2, 8, "", "FF00000000FF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut source = None;
            d.walk(|n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    source = Some(n.clone());
                }
            });
            let source = source.unwrap();
            let NodeKind::Image(im) = &source.kind else { panic!("image") };
            let original = d.images[&im.key].clone();
            if !missing {
                d.symbols.push(Symbol { name: "Pixels".into(), art: Arc::new(source.clone()), dynamic: false });
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(source)]));
            }
            if !missing {
                use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath};
                let path = Node::group(d.alloc_id(), vec![]);
                let member = Node::group(d.alloc_id(), vec![]);
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(path.clone()), Arc::new(member.clone())]);
                group.extras_mut().objects_on_path = Some(Box::new(ObjectsOnPath::new(path.id, &[&member], CENTER, 0.0)));
                group.extras_mut().trace = Some(Box::new(serde_json::json!({})));
                group.set_trace_made(&vectorcraft_doc::TraceMade::of([member.id]));
                let mask_id = d.alloc_id();
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(mask_id, vec![]), true)));
                d.patterns[0].art.push(Arc::new(group));
            }
            let pattern = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
            let rectangle = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let tile = Node::path(NodeId(0), rectangle, Appearance::basic(pattern.clone(), Paint::None, 0.0));
            if !missing {
                d.patterns[0].art.push(Arc::new(tile.clone()));
            }
            let mut text = TextObject::point(craft_geom::Point::ZERO, "", Default::default());
            text.runs = vec![TextRun::inline(InlineArt::new("Pixels"), Default::default())];
            let mut inline = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
            inline
                .extras_mut()
                .symbol_overrides
                .push(vectorcraft_doc::symbol_overrides::SymbolOverride { fill: Some(pattern), ..Default::default() });
            let art = Node::group(NodeId(0), vec![Arc::new(tile), Arc::new(inline)]);
            let mut owner = Node::group(d.alloc_id(), vec![]);
            owner.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            d.insert(d.default_layer(), 0, owner).unwrap();
            let settings = PrintSettings::default();
            let plate = Separator::new(&d, &settings, false).plate("SpotRed");
            let mut checked = false;
            plate.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    let children = mask.art.children().unwrap();
                    let Paint::Pattern { pattern, .. } = children[0].appearance.fill_paint() else { panic!("pattern") };
                    let NodeKind::Text(text) = &children[1].kind else { panic!("text") };
                    let symbol = &text.runs[0].inline.as_ref().unwrap().symbol;
                    let Paint::Pattern { pattern: override_pattern, .. } = children[1].extras().symbol_overrides[0].fill.as_ref().unwrap() else {
                        panic!("override")
                    };
                    assert_eq!(&pattern, override_pattern, "all references share one private tile");
                    if missing {
                        assert_eq!(pattern, "Tile");
                        assert_eq!(symbol, "Pixels");
                        assert!(plate.patterns.is_empty());
                        assert!(plate.symbols.is_empty());
                    } else {
                        assert_ne!(pattern, "Tile");
                        assert_ne!(symbol, "Pixels");
                        let private = plate.pattern(&pattern).unwrap();
                        let original_tile = plate.pattern("Tile").unwrap();
                        let copied_group = &private.art[1];
                        let copied_record = copied_group.extras().objects_on_path.as_ref().unwrap();
                        let copied_mask = &copied_group.extras().mask.as_ref().unwrap().art;
                        assert_ne!(copied_group.id, original_tile.art[1].id);
                        assert_ne!(copied_mask.id, original_tile.art[1].extras().mask.as_ref().unwrap().art.id);
                        assert_eq!(copied_record.path, copied_group.children().unwrap()[0].id);
                        assert_eq!(copied_record.members[0].id, copied_group.children().unwrap()[1].id);
                        let copied_trace = copied_group.trace_made().unwrap();
                        assert!(copied_trace.contains(copied_record.members[0].id));
                        assert!(!copied_trace.contains(copied_record.path));
                        assert!(!copied_trace.contains(original_tile.art[1].children().unwrap()[1].id));
                        assert!(Arc::ptr_eq(plate.stored_node(copied_mask.id).unwrap().0, copied_mask));
                        let Paint::Pattern { pattern: recursive, .. } = private.art[2].appearance.fill_paint() else { panic!("recursive tile") };
                        assert_eq!(&recursive, &private.name, "pattern cycles stay within the private definitions");
                        let NodeKind::Image(image) = &private.art[0].kind else { panic!("tile image") };
                        let tile_image = image.key.clone();
                        assert_eq!(plate.images[&image.key], original);
                        let private = plate.symbols.iter().find(|s| s.name == *symbol).unwrap();
                        let NodeKind::Image(image) = &private.art.kind else { panic!("inline image") };
                        assert_ne!(private.art.id, plate.symbols[0].art.id);
                        assert!(Arc::ptr_eq(plate.stored_node(private.art.id).unwrap().0, &private.art));
                        assert_eq!(image.key, tile_image, "mask resources share preserved image bytes");
                        assert_eq!(plate.images[&image.key], original);
                    }
                    checked = true;
                }
            });
            assert!(checked);
        }
    }

    /// Private copies never fill a dangling image, symbol or pattern reference.
    #[test]
    fn opacity_mask_private_keys_reserve_dangling_references() {
        use vectorcraft_doc::{Appearance, NodeId, OpacityMask, PatternDef, Symbol};
        for dangling in [false, true] {
            let mut d = separation_report("/DeviceRGB", 2, 8, "", "FF00000000FF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut image = None;
            d.walk(|n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    image = Some(n.clone());
                }
            });
            let image = image.unwrap();
            let NodeKind::Image(im) = &image.kind else { panic!("image") };
            let source_key = im.key.clone();
            let original = d.images[&source_key].clone();
            d.symbols.push(Symbol { name: "Pixels".into(), art: Arc::new(image.clone()), dynamic: false });
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(image.clone())]));
            let symbol = |name: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
            let tile = |name: &str| {
                Node::path(
                    NodeId(0),
                    craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)),
                    Appearance::basic(Paint::Pattern { pattern: name.into(), xf: craft_geom::Affine::IDENTITY }, Paint::None, 0.0),
                )
            };
            let missing_image = format!("{source_key}.opacity-mask");
            let missing_symbol = "Pixels.opacity-mask";
            let missing_pattern = "Tile.opacity-mask";
            let mut children = vec![Arc::new(image.clone()), Arc::new(symbol("Pixels")), Arc::new(tile("Tile"))];
            if dangling {
                let mut missing = image;
                let NodeKind::Image(im) = &mut missing.kind else { panic!("image") };
                im.key = missing_image.clone();
                children.extend([Arc::new(missing), Arc::new(symbol(missing_symbol)), Arc::new(tile(missing_pattern))]);
            }
            let mut owner = Node::group(d.alloc_id(), vec![]);
            owner.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(NodeId(0), children), true)));
            d.insert(d.default_layer(), 0, owner).unwrap();
            let settings = PrintSettings::default();
            let plate = Separator::new(&d, &settings, false).plate("SpotRed");
            let mut checked = false;
            plate.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    let children = mask.art.children().unwrap();
                    let NodeKind::Image(im) = &children[0].kind else { panic!("image") };
                    assert_ne!(im.key, source_key);
                    assert_eq!(plate.images[&im.key], original);
                    let NodeKind::SymbolInstance { symbol, .. } = &children[1].kind else { panic!("symbol") };
                    assert_ne!(symbol, "Pixels");
                    assert!(plate.symbols.iter().any(|s| s.name == *symbol));
                    let Paint::Pattern { pattern, .. } = children[2].appearance.fill_paint() else { panic!("pattern") };
                    assert_ne!(pattern, "Tile");
                    assert!(plate.pattern(&pattern).is_some());
                    if dangling {
                        assert!(!plate.images.contains_key(&missing_image));
                        assert!(!plate.symbols.iter().any(|s| s.name == missing_symbol));
                        assert!(plate.pattern(missing_pattern).is_none());
                        let NodeKind::Image(im) = &children[3].kind else { panic!("missing image") };
                        assert_eq!(im.key, missing_image);
                        let NodeKind::SymbolInstance { symbol, .. } = &children[4].kind else { panic!("missing symbol") };
                        assert_eq!(symbol, missing_symbol);
                        let Paint::Pattern { pattern, .. } = children[5].appearance.fill_paint() else { panic!("missing pattern") };
                        assert_eq!(pattern, missing_pattern);
                    }
                    checked = true;
                }
            });
            assert!(checked);
        }
    }

    /// Native separated and ordinary CMYK images retain mask samples on spot and process print plates.
    #[test]
    fn separated_and_cmyk_opacity_masks_keep_their_pixels_on_print_plates() {
        use vectorcraft_doc::separated::{InkPlate, Separated};

        let mask = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n0080>\nendstream";
        let more = format!("/SMask {} 0 R", first_extra(1) + 1);
        for native in [true, false] {
            let mut d = separation_report("/DeviceCMYK", 2, 8, &more, "FF0000000000FF00", &[mask], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut native_key = None;
            if native {
                let separated = Separated::new(
                    2,
                    1,
                    vec![
                        InkPlate { name: "Black".into(), cmyk: [0.0, 0.0, 0.0, 1.0], data: vec![64, 192] },
                        InkPlate { name: "SpotRed".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128, 32] },
                    ],
                )
                .unwrap();
                let mut key = None;
                d.walk(|n| {
                    if let NodeKind::Image(im) = &n.kind {
                        key = Some(im.key.clone());
                    }
                });
                let key = key.unwrap();
                d.images.insert(key.clone(), ImageBlob::separated_tiff(&separated, None, &[]).unwrap());
                native_key = Some(key);
                d.swatches.push(vectorcraft_color::Swatch {
                    name: "SpotRed".into(),
                    paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)),
                    global: true,
                    spot: true,
                });
            }
            // The mask blob is also artwork: it must still separate in that role.
            let mut art = None;
            d.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    art = Some((*mask.art).clone());
                }
            });
            let mut art = art.unwrap();
            art.id = d.alloc_id();
            let layer = d.default_layer().unwrap();
            d.insert(Some(layer), 0, art).unwrap();
            for plate in ["SpotRed", "Black"] {
                let set = PrintSettings::default();
                let separated = Separator::new(&d, &set, false).plate(plate);
                let mut masks = 0;
                separated.walk(|n| {
                    if let Some(mask) = &n.extras().mask {
                        let NodeKind::Image(im) = &mask.art.kind else { panic!("image mask") };
                        assert_eq!(
                            image::load_from_memory(&separated.images[&im.key].bytes).unwrap().into_luma8().into_raw(),
                            [0, 128],
                            "native={native} {plate}"
                        );
                        masks += 1;
                    }
                });
                assert!(masks > 0);
                if plate == "SpotRed" {
                    if let Some(key) = &native_key {
                        assert_eq!(separated.images[key].coverage().unwrap().2, [128, 32]);
                    }
                    let images = image_blobs(&separated);
                    assert!(
                        images.iter().any(|(b, _)| image::load_from_memory(&b.bytes).unwrap().into_luma8().into_raw() == [255, 255]),
                        "shared mask used as artwork still separates"
                    );
                }
            }
            // Mask images can also sit inside groups and nested opacity masks.
            let mut grouped = d.clone();
            let group_id = grouped.alloc_id();
            let mut owner = None;
            grouped.walk(|n| {
                if n.extras().mask.is_some() {
                    owner = Some(n.id);
                }
            });
            let owner = grouped.node_mut(owner.unwrap()).unwrap();
            let owner_id = owner.id;
            let mask = owner.extras_if_any().unwrap().mask.as_deref_mut().unwrap();
            let mut group = Node::group(group_id, vec![mask.art.clone()]);
            group.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*mask.art).clone(), true)));
            mask.art = Arc::new(group);
            let set = PrintSettings::default();
            let plate = Separator::new(&grouped, &set, false).plate("SpotRed");
            let mut mask_images = 0;
            plate.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |n| {
                        if let NodeKind::Image(im) = &n.kind {
                            assert_eq!(image::load_from_memory(&plate.images[&im.key].bytes).unwrap().into_luma8().into_raw(), [0, 128]);
                            mask_images += 1;
                        }
                    });
                }
            });
            assert_eq!(mask_images, 2, "both mask references retain their samples");
            let mut missing = None;
            d.walk(|n| {
                if let Some(mask) = &n.extras().mask
                    && let NodeKind::Image(im) = &mask.art.kind
                {
                    missing = Some(im.key.clone());
                }
            });
            let missing = missing.unwrap();
            let pixels = d.images.remove(&missing).unwrap();
            let set = PrintSettings::default();
            let plate = Separator::new(&d, &set, false).plate("SpotRed");
            let mask = plate.node(owner_id).expect("masked owner").extras().mask.as_ref().expect("missing-source mask retained");
            let NodeKind::Image(im) = &mask.art.kind else { panic!("image mask") };
            assert_eq!(im.key, missing);
            assert!(!plate.images.contains_key(&im.key), "missing mask pixels are not fabricated");
            // A color mask can supply the shown pixels even when the original blob is missing.
            d.images.insert("masked-pixels".into(), pixels);
            let mut owner = None;
            d.walk(|n| {
                if n.extras().mask.is_some() {
                    owner = Some(n.id);
                }
            });
            let owner = d.node_mut(owner.unwrap()).unwrap();
            let mask = owner.extras_if_any().unwrap().mask.as_deref_mut().unwrap();
            Arc::make_mut(&mut mask.art).extras_mut().color_mask =
                Some(Box::new(serde_json::from_value(serde_json::json!({"key": "masked-pixels", "from": missing})).unwrap()));
            let plate = Separator::new(&d, &set, false).plate("SpotRed");
            let mask = plate.node(owner_id).expect("masked owner").extras().mask.as_ref().expect("replacement-source mask retained");
            let NodeKind::Image(im) = &mask.art.kind else { panic!("image mask") };
            assert_eq!(image::load_from_memory(&plate.images[&im.key].bytes).unwrap().into_luma8().into_raw(), [0, 128]);
        }
    }

    /// A sampled symbol that stays an instance on a plate keeps its source Repeater color for the
    /// brushed strokes of its art, while the color it draws with becomes the plate's coverage.
    #[test]
    fn a_plate_keeps_a_sampled_symbols_source_repeater_color() {
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(100.0, 100.0);
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let art = Arc::new(Node::path(doc.alloc_id(), shape, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0)));
        doc.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
        instance.extras_mut().repeater_color = Some(Box::new(cyan.clone()));
        let id = instance.id;
        doc.insert(doc.default_layer(), 0, instance).unwrap();

        let plate = Separator::new(&doc, &PrintSettings::default(), false).plate("Cyan");
        let extras = plate.node(id).unwrap().extras();
        assert_eq!(extras.plate_repeater_color.as_deref(), Some(&cyan));
        assert_ne!(extras.repeater_color.as_deref(), Some(&cyan), "the drawn color is the plate's coverage");
    }
}
