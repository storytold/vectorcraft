//! File → Print as a print-ready PDF: each page is a sheet of the chosen paper with the art laid
//! out on it as the [`PrintSettings`] say.
//!
//! - General: copies (collated or not), reverse order, the artboards (all, a range or ignored:
//!   all the art as one page), blank artboards skipped, the paper and its orientation (or turned
//!   to each artboard's), transverse, which layers print (template layers never do), the
//!   placement on the imageable area (or where the Print Tiling tool put the pages,
//!   [`TileOrigin`]), and the scale: none, fit, custom, or tiles of the paper or of its imageable
//!   area, overlapping, a range of them. Without tiles, copies per sheet repeats the artboard
//!   (with its bleed and marks) across then down the imageable area, as many times as fit,
//!   `gutter` apart, and places the grid as it places one copy.
//! - Marks and bleed as PDF export draws them ([`crate::MarkSettings`], [`crate::BleedSettings`]),
//!   around the artboard on the paper, at the paper's scale.
//! - Output: composite, or separations, one page per ink that prints ([`print_inks`]) in the
//!   gray of its coverage (overprints honored, every spot color or chosen ones as process if
//!   asked), or In-RIP Separations, one composite CMYK page with its spot inks that the output
//!   device separates; emulsion down (mirrored), negative (inverted).
//! - Colour management: the printer profile composite colours are converted to (and
//!   separations separate with), the rendering intent, and whether CMYK colours keep their
//!   numbers.
//! - Advanced: overprints in composite output preserved, discarded or simulated (as Overprint
//!   Preview shows them). Print as Bitmap and the flattener preset need the renderer and the
//!   flattener: the app applies them to the document before printing it.
//!
//! Halftone screens and flatness are left to the output device (warnings say so). [`preview`]
//! lists the pages, tiles and inks without writing the file; [`plan`] lays the job out for other
//! writers (PostScript), which can write screens and flatness themselves; [`tiling`] turns the
//! layout into the pages in document space (View → Show Print Tiling).

mod depth;
mod layout;
mod mesh_losses;
mod plates;
mod settings;
mod tiles;
mod tiling;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use kurbo::{Affine, Rect, Vec2};
use serde::Serialize;
use vectorcraft_brush::BrushLookup;
use vectorcraft_color::cms::{self, ProfileKind};
use vectorcraft_doc::marks::PrinterMarks;
use vectorcraft_doc::overprint::{DiscardWhite, OverprintBlack, clear_appearance_overprints, clear_overprints, darken_overprints};
use vectorcraft_doc::{ColorMode, Document, ImageBlob, Node, NodeKind};

pub use layout::{MAX_COPIES_PER_SHEET, MAX_TILES, TileGrid};
pub use plates::{InklessImages, MaskCopies, document_inks, in_separation_spaces, print_inks, separate_flattened_images, with_own_mask_art};
pub use settings::*;
pub use tiling::{TilingPage, tiling};

pub(crate) use mesh_losses::MESH_INKS_LOST;

use crate::export::{Exporter, Sheet, Writer, grouping_masked_pages, leaving_out_undecodable};
use crate::marks::PageBoxes;
use crate::{AdvancedSettings, ColorConversion, CompressionSettings, OutputSettings, Overprint, PdfError, PdfSettings, ProfileInclusion};
use depth::PlacementDepth;
use layout::Layout;
use plates::Separator;

/// Most pages of a job, copies and inks included.
pub const MAX_PAGES: usize = 2000;

/// Whether a PDF print job can hold the data of `image` as it is, damaged or not: a JPEG whose
/// headers read up to and including its scan's, with no more pixels than are written. A job that
/// separates or converts the colors writes the data of one it can't decode. A JPEG cut off before
/// the scan has no [`header_size`](vectorcraft_doc::ImageBlob::header_size) and is left out.
pub fn print_holds_jpeg(image: &vectorcraft_doc::ImageBlob) -> bool {
    matches!(image.mime.as_str(), "image/jpeg" | "image/jpg")
        && image.header_size().is_some_and(|(w, h)| u64::from(w) * u64::from(h) <= crate::images::max_embed_pixels())
}

const SEPARATION_PLACEMENT_WARNING: &str =
    "Separation art exceeded the placement limits. Sampled Repeater colors, partly stained symbols or black overprints may be incorrect.";

/// A print job: the settings plus what one run decides.
#[derive(Clone, Debug, Default)]
pub struct PrintOptions {
    pub settings: PrintSettings,
    /// The title in the metadata and the page information; `None` = the document's title.
    pub title: Option<String>,
    /// When the job ran, Unix seconds (UTC); `None` = now (native) / none (wasm).
    pub created: Option<i64>,
    /// Content streams uncompressed (readable operators, for tests and debugging).
    pub uncompressed: bool,
    /// The job is written as PostScript, which carries halftone screens and flatness: no
    /// warnings that they are left to the device.
    pub postscript: bool,
    /// The job goes to a print queue, which puts each page on the paper as it is (macOS does
    /// not turn a landscape page to the paper): a page whose paper the layout turned to landscape
    /// is turned back to the paper's own shape, the art a quarter anticlockwise, as a printer driver
    /// turns a landscape job. Letter is written upright, and paper that is itself wide (a 4 × 2 in
    /// label) wide. Paper that is wide in Portrait, and transverse pages, stay as they are.
    pub for_printer: bool,
    /// How composite PDF output writes the colors of a CMYK document that has no printer profile.
    pub colors: DocumentColors,
    /// With [`DocumentColors::Srgb`], write pure CMYK black, black ink alone at 100%, as RGB black
    /// (Appearance of Black › Printing / Exporting). Images, and art written as pixels, convert
    /// through the profile either way.
    pub rich_black: bool,
}

/// A printed job.
#[derive(Clone, Debug)]
pub struct PrintReport {
    pub bytes: Vec<u8>,
    pub pages: usize,
    /// What the job leaves out of the document or prints differently.
    pub warnings: Vec<String>,
    /// Notes on the options: one the job didn't apply or applied another way.
    pub setting_notes: Vec<String>,
}

/// One page of a job, as [`preview`] lists it (one copy).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageSummary {
    /// 0-based artboard (`None`: artboards ignored).
    pub artboard: Option<usize>,
    /// 1-based tile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tile: Option<usize>,
    /// The ink of a separation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ink: Option<String>,
    /// The page size in points.
    pub width: f64,
    pub height: f64,
    pub orientation: Orientation,
    /// Horizontal and vertical scale in percent.
    pub scale: [f64; 2],
    /// Document space → the page (pt, y down from its top-left corner): where the art lands,
    /// turned and mirrored as it prints.
    pub transform: [f64; 6],
    /// The part of the document this page prints (`[x0, y0, x1, y1]`, document space): the
    /// artboard with its bleed, or what of it a tile shows.
    pub area: [f64; 4],
    /// The artboard (trim box) on the page, `[x0, y0, x1, y1]`; with copies per sheet, the box
    /// around every copy's.
    pub trim: [f64; 4],
    /// With copies per sheet, each copy's artboard on the page, `[x0, y0, x1, y1]`, across then
    /// down (the first is where `transform` puts it).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<[f64; 4]>,
    /// Each copy's offset from the first, in page axes and points, independent of placement.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copy_offsets: Vec<[f64; 2]>,
    /// The imageable area on the page, `[x0, y0, x1, y1]`: inside the margin, or the PPD's.
    pub imageable: [f64; 4],
}

/// What a job prints, without printing it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintPreview {
    /// Pages in all, copies included.
    pub pages: usize,
    /// One copy's pages, in order.
    pub sheets: Vec<PageSummary>,
    /// The tiles of each artboard, when tiling.
    pub tiles: Vec<TileGrid>,
    /// The inks of a separation (empty for composite output).
    pub inks: Vec<PrintInk>,
    /// Every ink of the document as a separation lists it, the spot inks printing as process
    /// (which `inks` leaves out) included ([`document_inks`]); empty for composite output.
    pub document_inks: Vec<PrintInk>,
    /// What the job leaves out of the document or prints differently.
    pub warnings: Vec<String>,
    /// Notes on the options: one the job doesn't apply or applies another way. They aren't
    /// serialized: a reply lists them in `warnings`, after what the job leaves out.
    #[serde(skip)]
    pub setting_notes: Vec<String>,
}

/// A laid-out job.
struct Job<'a> {
    /// The document as it prints: live effects applied, the layers that print.
    doc: Cow<'a, Document>,
    layouts: Vec<Layout>,
    tiles: Vec<TileGrid>,
    /// The inks of a separation (every one, printed or not).
    inks: Vec<PrintInk>,
    /// Every ink of the document, the spot inks printing as process included.
    document_inks: Vec<PrintInk>,
    /// The inks that print (indices into `inks`): each a plate. None with [`OutputMode::InRip`],
    /// whose plates the output device makes.
    plates: Vec<usize>,
    /// One copy's pages: (layout, plate).
    sheets: Vec<(usize, Option<usize>)>,
    /// What the job leaves out of the document or prints differently.
    warnings: Vec<String>,
    /// Notes on the options: one the job doesn't apply or applies another way.
    setting_notes: Vec<String>,
}

/// Keep the layers of `nodes` that print as `which` says, shown (hidden ones print with All),
/// down through sublayers (also what the Print dialog's preview shows).
pub fn keep_layers(nodes: &mut Vec<Arc<Node>>, which: PrintLayers) {
    nodes.retain_mut(|n| {
        let NodeKind::Layer { printable, .. } = n.kind else { return true };
        let keep = match which {
            PrintLayers::VisiblePrintable => n.visible && printable,
            PrintLayers::Visible => n.visible,
            PrintLayers::All => true,
        };
        if keep {
            let layer = Arc::make_mut(n);
            layer.visible = true;
            if let Some(children) = layer.children_mut() {
                keep_layers(children, which);
            }
        }
        keep
    });
}

/// `doc` as `set` prints it: live effects applied (raster effects are rendered by the app first),
/// only the layers that print, overprints in composite output as [`PrintAdvanced::overprints`]
/// says, and black art overprinting in separations with [`PrintOutput::overprint_black`].
pub fn printed_document<'a>(doc: &'a Document, set: &PrintSettings) -> Cow<'a, Document> {
    prepare_printed_document(doc, set).0
}

/// [`printed_document`], with warnings about what its art lost, which a job that prints the copy
/// cannot find in it.
pub fn printed_document_noting<'a>(doc: &'a Document, set: &PrintSettings) -> (Cow<'a, Document>, Vec<String>) {
    let (printed, losses) = prepare_printed_document(doc, set);
    (printed, losses.warnings())
}

/// What preparing separation art could not print as it draws.
#[derive(Clone, Copy, Default)]
struct SeparationLosses {
    /// A placement limit left art live ([`SEPARATION_PLACEMENT_WARNING`]).
    placement_limited: bool,
    /// Placement expanded a distorted Repeater that baking left live, so the PDF writer no longer
    /// sees it ([`vectorcraft_effects::REPEATER_UNDISTORTED`]).
    undistorted: bool,
    /// Placement expanded placed files without what baking made of their art, which did not fit
    /// ([`vectorcraft_effects::ART_LEFT_OUT`]).
    art_left_out: bool,
    /// Art made of gradient meshes prints without a spot ink that the meshes mix
    /// ([`MESH_INKS_LOST`]).
    mesh_inks: bool,
}

impl SeparationLosses {
    fn warnings(self) -> Vec<String> {
        let placement = self.placement_limited.then_some(SEPARATION_PLACEMENT_WARNING);
        let distortion = self.undistorted.then_some(vectorcraft_effects::REPEATER_UNDISTORTED);
        let art = self.art_left_out.then_some(vectorcraft_effects::ART_LEFT_OUT);
        let mesh_inks = self.mesh_inks.then_some(MESH_INKS_LOST);
        placement.into_iter().chain(distortion).chain(art).chain(mesh_inks).map(str::to_owned).collect()
    }
}

/// Run `run`, which bakes effects of `doc` for a print job with `set`. In separations, the pieces
/// that it cuts gradient meshes into keep the inks they mix ([`vectorcraft_doc::with_mesh_inks`]),
/// for the plates and the images of raster effects to print. For In-RIP Separations they also name
/// those inks for the writers, which warn about the pieces that they write without them
/// ([`vectorcraft_doc::symbol_overrides::with_source_inks`]).
pub fn keeping_mesh_inks<T>(doc: &Document, set: &PrintSettings, run: impl FnOnce() -> T) -> T {
    match set.output.mode {
        OutputMode::Composite => run(),
        OutputMode::Separations => plates::with_mesh_plates(doc, set, run),
        OutputMode::InRip => vectorcraft_doc::symbol_overrides::with_source_inks(|| plates::with_mesh_plates(doc, set, run)),
    }
}

/// The printed document and what its separation art lost.
fn prepare_printed_document<'a>(doc: &'a Document, set: &PrintSettings) -> (Cow<'a, Document>, SeparationLosses) {
    keeping_mesh_inks(doc, set, || prepare_art(doc, set))
}

fn prepare_art<'a>(doc: &'a Document, set: &PrintSettings) -> (Cow<'a, Document>, SeparationLosses) {
    // The layers that do not print are left out first, so the art placed for symbols is only
    // the art that prints; the layers kept are shown.
    let mut kept = doc.with_open_fills_hidden().into_owned();
    keep_layers(&mut kept.layers, set.print_layers);
    let layers = vectorcraft_effects::WrittenLayers { non_printing: true, masks: true, tiles: true, ..Default::default() };
    vectorcraft_brush::scope_placed_brushes(&mut kept);
    let bake = || vectorcraft_effects::bake_document_placing_symbols(&kept, true, layers);
    let separations = set.output.mode == OutputMode::Separations;
    // Composite pages keep the source meshes of baked pieces, for the plates of those that overprint.
    let baked = if separations { vectorcraft_effects::keeping_spot_blends(bake) } else { vectorcraft_doc::with_mesh_sources(bake) };
    let mut d = baked.unwrap_or(kept);
    composite_overprints(&mut d, set);
    let mut losses = separation_overprint_black(&mut d, set);
    losses.mesh_inks = set.output.mode.separates() && mesh_losses::loses_mesh_inks(&d, set);
    (Cow::Owned(d), losses)
}

/// The plate of ink `ink` in a separation of `doc` with `set`, as the printed page draws it: the
/// document as it prints ([`printed_document`]), every color the gray of that ink's coverage.
/// The caller must render raster effects first, as for [`printed_document`], and render the
/// returned document with character overprints enabled.
pub fn plate_document(doc: &Document, set: &PrintSettings, ink: &str) -> Document {
    let print = || vectorcraft_effects::keeping_spot_blends(|| printed_document(doc, set));
    let printed = plates::with_mesh_plates(doc, set, print);
    Separator::new(&printed, set, false).plate(ink)
}

/// Separate already prepared art so tests can inspect the plate before writing it.
#[cfg(test)]
pub(crate) fn separate_prepared_art(doc: &Document, set: &PrintSettings, ink: &str) -> Document {
    Separator::new(doc, set, false).plate(ink)
}

/// Output › Overprint Black in separations: every fill and stroke of solid 100% process black or
/// 100% gray, each to within half a percent ([`vectorcraft_doc::overprint::is_black_ink`]), or a
/// gradient whose every stop is (every point of a freeform one), the characters' too, overprints. Rich black, RGB and Lab black,
/// tints below 99.5%, and colors linked to a spot swatch or to Registration keep
/// knocking out ([`OverprintBlack::default`]). Art that overprints already keeps doing so. A
/// generated Repeat copy or symbol instance that repaints its art is judged by the paints it prints with
/// ([`place_repainted_instances`]).
fn separation_overprint_black(doc: &mut Document, set: &PrintSettings) -> SeparationLosses {
    if !set.output.mode.separates() {
        return SeparationLosses::default();
    }
    let losses = place_repainted_instances(doc, set.output.overprint_black);
    if !set.output.overprint_black {
        return losses;
    }
    let spots = overprint_black_spots(doc);
    let op = OverprintBlack::default();
    let symbols = doc.symbols.iter_mut().map(|s| &mut s.art);
    for n in doc.layers.iter_mut().chain(symbols).chain(doc.patterns.iter_mut().flat_map(|p| p.color_roots_mut())) {
        op.apply_deep(n, &spots);
    }
    // Stored also when only its symbols and patterns changed, so that it draws with them.
    let placed = plates::used_placed_art_with_brushes(doc);
    doc.change_placed_art(placed, |_, art| {
        op.apply_deep(art, &spots);
    });
    losses
}

fn overprint_black_spots(doc: &Document) -> Vec<String> {
    let mut spots = doc.spot_names();
    spots.push(vectorcraft_color::swatch::REGISTRATION.to_string());
    spots
}

/// Replace each symbol instance in `doc`'s layers and patterns whose own fill or stroke changes
/// ([`vectorcraft_doc::symbol_overrides::SymbolOverride`]) or fill stain repaint its symbol's art
/// ([`repaints`]), or whose symbol's art holds such an instance or a sampled Repeater at any depth, with that art as
/// the instance prints it ([`Placing::instance`]). Then the same is done inside the art of the
/// symbols type shows as inline graphics, which draw their symbol's art as it is. Only definitions that printing
/// layers can reach are placed ([`PlacementDepth::definition_roots`]). The PDF writer draws such roots regardless of visibility.
/// Live arrangements that contain these objects are evaluated before their source art changes.
/// Once the layers and patterns, with the art placed for symbols already, hold
/// [`vectorcraft_doc::MAX_SYMBOL_NODES`] objects, the remaining instances stay as they are, and so
/// do instances whose art would draw deeper than [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`].
/// Returns whether a limit prevented placement, and whether placement lost a Repeater's distortion or other
/// effects in placed files.
/// Art from placed files the layers show, including through brushes, counts as more layers.
fn place_repainted_instances(doc: &mut Document, overprint_black: bool) -> SeparationLosses {
    let placed = plates::used_placed_art_with_brushes(doc);
    let layers = doc.layers.len();
    doc.layers.extend(placed.iter().map(|(_, art)| art.clone()));
    let losses = place_repainted_instances_bounded(doc, overprint_black, vectorcraft_doc::MAX_SYMBOL_NODES as usize);
    for ((key, before), art) in placed.into_iter().zip(doc.layers.split_off(layers)) {
        if !Arc::ptr_eq(&before, &art) {
            doc.set_placed_art(&key, art);
        }
    }
    losses
}

fn place_repainted_instances_bounded(doc: &mut Document, overprint_black: bool, limit: usize) -> SeparationLosses {
    let holders = repainting_symbols(doc, overprint_black);
    let patterns = || doc.patterns.iter().flat_map(|p| p.art.iter());
    if holders.is_empty()
        && !doc.layers.iter().any(|n| holds_repaint(doc, n, &holders, overprint_black))
        && !patterns().any(|n| holds_repaint_in(doc, n, &holders, overprint_black, true, false))
    {
        return SeparationLosses::default();
    }
    // Placed art can have another box, and the type that shows a symbol inline keeps its layout.
    doc.keep_inline_sizes_of(&doc.clone());
    let held: i128 = doc.layers.iter().map(|n| n.count_with_masks() as i128).sum();
    let mut placing = Placing {
        holders,
        overprint_black,
        heights: PlacementDepth::of(doc),
        budget: limit as i128 - held,
        generation_left: limit,
        limited: false,
        undistorted: false,
        art_left_out: false,
    };
    let mut counted_patterns = PatternCharges::default();
    let mut refused_definitions = HashSet::new();
    // Placement can expose new instances, patterns or inline graphics. Revisit the drawing
    // graph after each pass, up to the drawing depth limit.
    placing.charge_patterns(doc, &mut counted_patterns);
    for _ in 0..=vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        placing.limited = false;
        let mut changed = false;
        for i in 0..doc.layers.len() {
            if let Some(layer) = placing.subtree(doc, &doc.layers[i], Some(1)) {
                placing.heights.replace_layer(doc, i, &layer);
                doc.layers[i] = layer;
                placing.charge_patterns(doc, &mut counted_patterns);
                changed = true;
            }
        }
        let roots = placing.heights.definition_roots().to_vec();
        let layer_limited = std::mem::take(&mut placing.limited);
        for root in roots {
            if placing.heights.definition_roots().binary_search(&root).is_err() {
                continue;
            }
            let before = placing.budget;
            if placing.definitions(doc, &[root]) {
                if let Some(charge) = counted_patterns.roots.get_mut(&root) {
                    *charge += before - placing.budget;
                }
                placing.charge_patterns(doc, &mut counted_patterns);
                changed = true;
            }
            if std::mem::take(&mut placing.limited) {
                refused_definitions.insert(root);
            } else {
                refused_definitions.remove(&root);
            }
        }
        placing.limited = layer_limited;
        if !changed {
            break;
        }
    }
    let placement_limited = placing.limited || placing.heights.definition_roots().iter().any(|root| refused_definitions.contains(root));
    SeparationLosses { placement_limited, undistorted: placing.undistorted, art_left_out: placing.art_left_out, mesh_inks: false }
}

/// Must the art of symbol instance `n` be placed before the inks are separated? A generated Repeater
/// color replaces its paints, and a partial stain mixes with them in their own colors
/// ([`vectorcraft_doc::symbol_overrides::mixes_paints`]). Overprint Black reads the paints that any
/// fill or stroke change or stain gives the art.
fn repaints(n: &Node, overprint_black: bool) -> bool {
    use vectorcraft_doc::symbol_overrides;
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        && (n.extras().repeater_color.is_some() || symbol_overrides::mixes_paints(n) || (overprint_black && symbol_overrides::repaints(n)))
}

fn repeat_draws_copies(doc: &Document, repeat: &vectorcraft_doc::RepeatSpec) -> bool {
    !matches!(repeat.kind, vectorcraft_doc::RepeatKind::Repeater(_)) || repeat.instances(Some(doc)) != 0
}

fn colors_repeater_copies(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(r) if matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(g) if g.backdrop.colorizer == vectorcraft_doc::repeater::BackdropMode::BackdropContent))
}

fn repeat_holds_repaint(doc: &Document, n: &Node, repeat: &vectorcraft_doc::RepeatSpec, holders: &HashSet<String>, overprint_black: bool) -> bool {
    colors_repeater_copies(n) || repeat.repeated().iter().any(|child| holds_repaint(doc, child, holders, overprint_black))
}

fn shown_for_placement(n: &Node, force: bool) -> bool {
    (n.visible || force) && !matches!(n.kind, NodeKind::Layer { template: true, .. })
}

/// Does `n`'s subtree hold a sampled Repeater, a repainting instance ([`repaints`]), a blend whose steps
/// can stain an instance in part ([`vectorcraft_doc::symbol_overrides::blends_a_stain`]) or an instance of
/// one of the symbols `holders`?
fn holds_repaint(doc: &Document, n: &Node, holders: &HashSet<String>, overprint_black: bool) -> bool {
    holds_repaint_in(doc, n, holders, overprint_black, false, false)
}

fn holds_repaint_in(doc: &Document, n: &Node, holders: &HashSet<String>, overprint_black: bool, force: bool, blend_step: bool) -> bool {
    if !shown_for_placement(n, force || blend_step) {
        return false;
    }
    if let NodeKind::Repeat(repeat) = &n.kind {
        return repeat_holds_repaint(doc, n, repeat, holders, overprint_black) && repeat_draws_copies(doc, repeat);
    }
    let holder = matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if holders.contains(symbol));
    holder || repaints(n, overprint_black) || vectorcraft_doc::symbol_overrides::blends_a_stain(n) || {
        // Generated Blend steps make their keys and interpolated group members visible.
        let blend_step = matches!(n.kind, NodeKind::Blend { .. }) || (blend_step && matches!(n.kind, NodeKind::Group { .. }));
        n.children().is_some_and(|c| c.iter().any(|c| holds_repaint_in(doc, c, holders, overprint_black, false, blend_step)))
    }
}

/// The names of the symbols whose art holds a sampled Repeater or repainting instance ([`repaints`]) at any depth,
/// through the instances of other symbols too.
fn repainting_symbols(doc: &Document, overprint_black: bool) -> HashSet<String> {
    let mut out = HashSet::new();
    loop {
        let before = out.len();
        for s in &doc.symbols {
            if !out.contains(&s.name) && holds_repaint_in(doc, &s.art, &out, overprint_black, true, false) {
                out.insert(s.name.clone());
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// What [`place_repainted_instances`] places instances with.
struct Placing {
    /// The symbols whose art needs generated copies or repainting instances ([`repainting_symbols`]).
    holders: HashSet<String>,
    overprint_black: bool,
    heights: PlacementDepth,
    /// The objects left to place. A document can already be over this limit until staged
    /// artwork removes a pattern's last use.
    budget: i128,
    /// Objects that can still be generated across all passes, including discarded art. Art that gives way
    /// to less baked art of placed files is not counted
    /// ([`vectorcraft_effects::painted_live_group_charged`]).
    generation_left: usize,
    /// Whether a limit left any required art live.
    limited: bool,
    /// Whether an arrangement was expanded with a distorted Repeater that baking left live, or with one of
    /// a placed file whose baked art did not fit ([`vectorcraft_effects::REPEATER_UNDISTORTED`]).
    undistorted: bool,
    /// Whether an arrangement was expanded with a placed file that lost other effects, as its baked art did not
    /// fit ([`vectorcraft_effects::art_left_out`]).
    art_left_out: bool,
}

#[derive(Default)]
struct PatternCharges {
    revision: Option<usize>,
    roots: HashMap<DefinitionRoot, i128>,
}

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum DefinitionRoot {
    Pattern(usize, usize),
    InlineSymbol(usize),
}

impl DefinitionRoot {
    fn art(self, doc: &Document) -> &Arc<Node> {
        match self {
            Self::Pattern(pattern, root) => &doc.patterns[pattern].art[root],
            Self::InlineSymbol(symbol) => &doc.symbols[symbol].art,
        }
    }

    fn art_mut(self, doc: &mut Document) -> &mut Arc<Node> {
        match self {
            Self::Pattern(pattern, root) => &mut doc.patterns[pattern].art[root],
            Self::InlineSymbol(symbol) => &mut doc.symbols[symbol].art,
        }
    }
}

impl Placing {
    fn check_limit<T>(&mut self, result: Option<T>) -> Option<T> {
        self.limited |= result.is_none();
        result
    }

    fn charge_patterns(&mut self, doc: &Document, counted: &mut PatternCharges) {
        let revision = self.heights.definition_revision();
        if doc.patterns.is_empty() || counted.revision == Some(revision) {
            return;
        }
        counted.revision = Some(revision);
        let roots = self.heights.definition_roots();
        counted.roots.retain(|root, charge| {
            let drawn = roots.binary_search(root).is_ok();
            if !drawn {
                self.budget += *charge;
            }
            drawn
        });
        for &root in roots.iter().take_while(|root| matches!(root, DefinitionRoot::Pattern(..))) {
            counted.roots.entry(root).or_insert_with(|| {
                let charge = root.art(doc).count_with_masks() as i128;
                self.budget -= charge;
                charge
            });
        }
    }

    fn definitions(&mut self, doc: &mut Document, roots: &[DefinitionRoot]) -> bool {
        let mut changed = false;
        for &root in roots {
            let before = (self.budget, self.limited, self.undistorted, self.art_left_out);
            let Some(placed) = self.definition_subtree(doc, root.art(doc)) else { continue };
            if self.heights.replace_definition(doc, root, &placed) {
                *root.art_mut(doc) = placed;
                changed = true;
                continue;
            }
            // The refused art does not print, so what it lost is no loss of the job.
            (self.budget, self.limited, self.undistorted, self.art_left_out) = before;
            if Self::splittable_children(root.art(doc)) == 0 {
                self.limited = true;
                continue;
            }
            let mut counts = self.heights.definition_counts(doc, root.art(doc));
            changed |= self.retry_definition_branch(doc, root, &mut counts, &mut Vec::new());
        }
        changed
    }

    /// The writer forces a definition root to draw. Use that visibility during placement and
    /// depth checks, then keep the stored flag on the replacement.
    fn definition_subtree(&mut self, doc: &Document, root: &Arc<Node>) -> Option<Arc<Node>> {
        if root.visible {
            return self.subtree(doc, root, None);
        }
        let mut shown = root.clone();
        Arc::make_mut(&mut shown).visible = true;
        let mut placed = self.subtree(doc, &shown, None)?;
        Arc::make_mut(&mut placed).visible = false;
        Some(placed)
    }

    /// A live arrangement or instance is an indivisible placement.
    fn splittable_children(node: &Node) -> usize {
        match &node.kind {
            NodeKind::Repeat(_)
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Intertwine { .. }
            | NodeKind::SymbolInstance { .. } => 0,
            _ => node.children().map_or(0, Vec::len),
        }
    }

    fn definition_branch<'a>(mut node: &'a Arc<Node>, path: &[usize]) -> Option<&'a Arc<Node>> {
        for &i in path {
            node = node.children()?.get(i)?;
        }
        Some(node)
    }

    fn definition_branch_mut<'a>(mut node: &'a mut Arc<Node>, path: &[usize]) -> Option<&'a mut Arc<Node>> {
        for &i in path {
            node = Arc::make_mut(node).children_mut()?.get_mut(i)?;
        }
        Some(node)
    }

    fn retry_definition_branch(&mut self, doc: &mut Document, root: DefinitionRoot, counts: &mut depth::DepthCounts, path: &mut Vec<usize>) -> bool {
        let Some(node) = Self::definition_branch(root.art(doc), path) else { return false };
        let len = Self::splittable_children(node);
        match len {
            0 => {
                self.limited = true;
                false
            }
            1 => self.definition_children(doc, root, counts, path, 0..1),
            _ => self.split_definition_children(doc, root, counts, path, 0..len),
        }
    }

    fn definition_children(
        &mut self,
        doc: &mut Document,
        root: DefinitionRoot,
        counts: &mut depth::DepthCounts,
        path: &mut Vec<usize>,
        slots: std::ops::Range<usize>,
    ) -> bool {
        let before = (self.budget, self.limited, self.undistorted, self.art_left_out);
        let Some(children) = Self::definition_branch(root.art(doc), path).and_then(|n| n.children()) else { return false };
        let level = path.len() + 2;
        let replacements: Vec<_> = slots.clone().filter_map(|i| self.subtree(doc, &children[i], None).map(|child| (i, child))).collect();
        if replacements.is_empty() {
            return false;
        }
        let reflow = self.stage_symbol_children(doc, root, path, &replacements);
        if reflow.unwrap_or_else(|| self.heights.replace_children(doc, root, counts, children, &replacements, level)) {
            if let Some(children) = Self::definition_branch_mut(root.art_mut(doc), path).and_then(|n| Arc::make_mut(n).children_mut()) {
                for (i, child) in replacements {
                    children[i] = child;
                }
            }
            if reflow.is_some() {
                *counts = self.heights.definition_counts(doc, root.art(doc));
            }
            return true;
        }
        (self.budget, self.limited, self.undistorted, self.art_left_out) = before;
        if slots.len() == 1 {
            path.push(slots.start);
            let changed = self.retry_definition_branch(doc, root, counts, path);
            path.pop();
            return changed;
        }
        self.split_definition_children(doc, root, counts, path, slots)
    }

    fn stage_symbol_children(&mut self, doc: &Document, root: DefinitionRoot, path: &[usize], replacements: &[(usize, Arc<Node>)]) -> Option<bool> {
        if !self.heights.has_symbol_layout_users(root) {
            return None;
        }
        let mut candidate = root.art(doc).clone();
        let children = Arc::make_mut(Self::definition_branch_mut(&mut candidate, path)?).children_mut()?;
        for (i, child) in replacements {
            children[*i] = child.clone();
        }
        self.heights.refresh_symbol_users(doc, root, &candidate, replacements, path.len() + 2)
    }

    fn split_definition_children(
        &mut self,
        doc: &mut Document,
        root: DefinitionRoot,
        counts: &mut depth::DepthCounts,
        path: &mut Vec<usize>,
        slots: std::ops::Range<usize>,
    ) -> bool {
        let mid = slots.start + slots.len() / 2;
        let left = self.definition_children(doc, root, counts, path, slots.start..mid);
        let right = self.definition_children(doc, root, counts, path, mid..slots.end);
        left || right
    }

    /// Generate sampled Repeater copies and place repainting instances ([`Self::instance`]) in
    /// `n`'s subtree. A layer supplies its drawing level. A staged definition gets its
    /// depth checked from its printing layers when the batch is applied to the depth index.
    /// Copy only changed ancestors. Hidden objects and template layers stay as they are.
    fn subtree(&mut self, doc: &Document, n: &Arc<Node>, level: Option<usize>) -> Option<Arc<Node>> {
        if !shown_for_placement(n, false) {
            return None;
        }
        let arrange = match &n.kind {
            NodeKind::Repeat(repeat) => {
                if !repeat_draws_copies(doc, repeat) {
                    return None;
                }
                repeat_holds_repaint(doc, n, repeat, &self.holders, self.overprint_black)
            }
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Intertwine { .. } => {
                holds_repaint(doc, n, &self.holders, self.overprint_black)
            }
            _ => false,
        };
        if arrange {
            return self.arrangement(doc, n, level).map(Arc::new);
        }
        if let Some(g) = self.instance(doc, n, level) {
            return Some(Arc::new(g));
        }
        let mut copy = None;
        for (i, child) in n.children()?.iter().enumerate() {
            if let Some(child) = self.subtree(doc, child, level.map(|at| at + 1))
                && let Some(children) = Arc::make_mut(copy.get_or_insert_with(|| n.clone())).children_mut()
            {
                children[i] = child;
            }
        }
        copy
    }

    /// Place the original layout before replacing its members or testing generated paints.
    fn arrangement(&mut self, doc: &Document, n: &Node, level: Option<usize>) -> Option<Node> {
        let limit = self.generation_left.min(usize::try_from(self.budget.max(0)).unwrap_or(usize::MAX));
        self.check_limit((limit > 0 && level.is_none_or(|at| at <= vectorcraft_doc::depth::MAX_DRAWN_DEPTH)).then_some(()))?;
        let mut generation_left = limit;
        // The group that replaces the live object is no longer drawn as live art, whose groups the PDF
        // writer paints, so the groups in it are painted here. The object stays live when that does
        // not fit or draws too deep, also with the art of placed files as the files have it.
        let takes = |g: &Node| {
            let drawn = |at| self.heights.deepest(doc, g, at) <= vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
            g.count_with_masks() as i128 <= self.budget && level.is_none_or(drawn)
        };
        let left_out = vectorcraft_effects::art_left_out();
        let (expanded, undistorted) = vectorcraft_effects::expand_finding_undistorted(doc, n, Default::default(), || {
            vectorcraft_doc::with_mesh_sources(|| {
                vectorcraft_doc::symbol_overrides::with_source_inks(|| {
                    vectorcraft_effects::painted_live_group_charged(doc, n, &mut generation_left, takes)
                })
            })
        });
        self.generation_left -= limit - generation_left;
        let mut g = self.check_limit(expanded)?;
        self.budget -= g.count_with_masks() as i128;
        self.undistorted |= undistorted;
        self.art_left_out |= vectorcraft_effects::art_left_out() != left_out;
        g.take_effects_as_group(n);
        if vectorcraft_doc::live::draws_as_one_element(n) || vectorcraft_effects::draws_without_knockout(doc, n, &g) {
            g.knockout = vectorcraft_doc::Knockout::Off;
        }
        g.extras_mut().attrs = n.extras().attrs.clone();
        Some(g)
    }

    /// Symbol instance `n`, placed `level` deep, when it repaints its art ([`repaints`]) or its
    /// symbol is one of [`Self::holders`], as a group of that art placed as the exporter places
    /// it, with the instance's id, name, visibility, transparency, opacity mask, effects and
    /// attributes. `None` for other objects, for instances of a missing symbol, when the art does
    /// not fit in [`Self::budget`] (which it is taken from), and when it would draw deeper than
    /// [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`].
    fn instance(&mut self, doc: &Document, n: &Node, level: Option<usize>) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        if !repaints(n, self.overprint_black) && !self.holders.contains(symbol) {
            return None;
        }
        let sym = doc.symbols.iter().find(|s| s.name == *symbol)?;
        self.check_limit(
            (self.budget > 0 && self.generation_left > 0 && level.is_none_or(|at| at <= vectorcraft_doc::depth::MAX_DRAWN_DEPTH)).then_some(()),
        )?;
        let source = self.heights.source_for(symbol, &sym.art, n).clone();
        let source_count = self.heights.source_count(symbol, &source);
        let slice = doc.symbol_slice_map(symbol, *xf);
        if slice.is_none() {
            self.check_limit((source_count as i128 <= self.budget).then_some(()))?;
        }
        let generation_left = self.check_limit(self.generation_left.checked_sub(source_count))?;
        self.generation_left = generation_left;
        let art = vectorcraft_doc::symbol_overrides::instance_art(&source, n);
        // Placing can split the repainted art at its slice guides. Charge the larger count
        // before cloning the placed art so a rejected instance still spends generation work.
        let most = slice.map_or(source_count as u64, |m| m.most_placed(&art, doc));
        let left = self.budget - i128::from(most);
        self.check_limit((left >= 0).then_some(()))?;
        let additional = usize::try_from(most.saturating_sub(source_count as u64)).ok();
        self.generation_left = self.check_limit(additional.and_then(|count| self.generation_left.checked_sub(count)))?;
        let mut placed = self.check_limit(doc.place_symbol_art(symbol, &art, *xf))?;
        // The writer forces the root of a symbol's placed art to draw.
        placed.visible = true;
        let mut g = Node::group(n.id, vec![Arc::new(placed)]);
        g.name = n.name.clone();
        g.visible = n.visible;
        g.opacity = n.opacity;
        g.blend = n.blend;
        g.isolate = n.isolate;
        // One element of an enclosing knockout group, as the instance is: its pieces never knock
        // each other out.
        g.knockout = vectorcraft_doc::Knockout::Off;
        g.knockout_shape = n.knockout_shape;
        g.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(n);
        g.extras_mut().mask = n.extras().mask.clone();
        g.extras_mut().attrs = n.extras().attrs.clone();
        self.check_limit((level.is_none_or(|at| self.heights.deepest(doc, &g, at) <= vectorcraft_doc::depth::MAX_DRAWN_DEPTH)).then_some(()))?;
        self.budget = left;
        Some(g)
    }
}

/// Overprinting fills and strokes in composite output: discarded (they knock out) or simulated
/// (drawn with Darken, as Overprint Preview shows them), or preserved. Simulation keeps the
/// character flags for text rendering, and opacity masks draw without overprints, so theirs keep
/// their blending modes. Separations always honour them.
fn composite_overprints(doc: &mut Document, set: &PrintSettings) {
    let how = set.advanced.overprints;
    if set.output.mode.separates() || how == PrintOverprints::Preserve {
        return;
    }
    let source = (how == PrintOverprints::Simulate).then(|| doc.clone());
    let discard_white = DiscardWhite::of(doc);
    let brushes = BrushLookup::default();
    let symbols = doc.symbols.iter_mut().map(|s| &mut s.art);
    let nodes = doc.layers.iter_mut().chain(symbols).chain(doc.patterns.iter_mut().flat_map(|p| p.color_roots_mut()));
    let apply = |n: &mut Arc<Node>, images: &BTreeMap<String, ImageBlob>| match &source {
        Some(source) => {
            darken_overprints(n, &discard_white, images, &|n, st| brushes.marks_overprint(source, n, st, &mut |p| discard_white.discards(p)));
            clear_appearance_overprints(n);
        }
        None => clear_overprints(n),
    };
    for n in nodes {
        apply(n, &doc.images);
    }
    let placed = plates::used_placed_art_with_brushes(doc);
    doc.change_placed_art(placed, |doc, n| apply(n, &doc.images));
    if let Some(source) = source {
        plates::keep_mask_definitions(&source, doc);
    }
}

/// Whether composite PDF output of `doc` with `set` writes every color as plain sRGB
/// ([`DocumentColors::Srgb`]).
fn writes_plain_srgb(doc: &Document, set: &PrintSettings, colors: DocumentColors) -> bool {
    colors == DocumentColors::Srgb
        && set.output.mode == OutputMode::Composite
        && doc.color_mode == ColorMode::Cmyk
        && set.color.profile.trim().is_empty()
}

/// How composite output writes the colors of `doc`, a document as [`printed_document`] gives it:
/// converted to the printer profile (CMYK colours keep their numbers with Preserve CMYK Numbers),
/// or, in a CMYK document without one, as `colors` says. When output uses the document CMYK
/// profile and preserves overprints, `overprints` reports whether the printed art overprints and
/// determines whether the profile is an output intent. Overprints are kept unless they are
/// discarded or simulated, or the colors are written as sRGB. The page of [`OutputMode::InRip`]
/// already uses the CMYK numbers it separates into ([`plates::in_rip_document`]). It keeps its
/// overprints and converts only its images to a CMYK profile. [`print_inner`] separates its CMYK
/// images again without Preserve CMYK Numbers.
fn composite_pdf(
    doc: &Document,
    set: &PrintSettings,
    colors: DocumentColors,
    overprints: impl FnOnce() -> bool,
) -> (OutputSettings, AdvancedSettings) {
    let profile = set.color.profile.trim();
    if set.output.mode == OutputMode::InRip {
        let destination = if cms::profile(profile).is_some_and(|p| p.kind == ProfileKind::Cmyk) { profile.to_string() } else { String::new() };
        let output = OutputSettings { conversion: ColorConversion::PreserveNumbers, destination, ..Default::default() };
        return (output, AdvancedSettings { overprint: Overprint::Preserve, ..Default::default() });
    }
    let plain_srgb = writes_plain_srgb(doc, set, colors);
    let keeps_overprints = set.advanced.overprints == PrintOverprints::Preserve && !plain_srgb;
    let output = if !profile.is_empty() {
        let conversion = if set.color.preserve_numbers { ColorConversion::PreserveNumbers } else { ColorConversion::Destination };
        OutputSettings { conversion, destination: profile.to_string(), ..Default::default() }
    } else if plain_srgb {
        OutputSettings { conversion: ColorConversion::Destination, destination: cms::SRGB.into(), ..Default::default() }
    } else if doc.color_mode != ColorMode::Cmyk || colors != DocumentColors::Profile {
        OutputSettings::default()
    } else if keeps_overprints && overprints() {
        // Nonzero overprint mode covers device CMYK only: an ICC-based color would knock out the
        // inks it has none of.
        let output_intent = crate::output::document_cms(doc).0.settings().cmyk.clone();
        OutputSettings { output_intent, ..Default::default() }
    } else {
        OutputSettings { profiles: Some(ProfileInclusion::All), ..Default::default() }
    };
    let overprint = if keeps_overprints { Overprint::Preserve } else { Overprint::Discard };
    (output, AdvancedSettings { overprint, ..Default::default() })
}

/// Whether printing `doc` with `set` puts its CMYK colours on the plates of their own numbers:
/// separations with Preserve CMYK Numbers, composite PostScript (no `colors`), which prints the
/// document's colours, and composite PDF as [`crate::keeps_process_numbers`] says for the printer
/// profile, or for `colors` without one.
pub fn prints_process_numbers(doc: &Document, set: &PrintSettings, colors: Option<DocumentColors>) -> bool {
    if set.output.mode.separates() {
        return set.color.preserve_numbers;
    }
    let Some(colors) = colors else { return true };
    let (output, advanced) = composite_pdf(doc, set, colors, || plates::has_marked_overprint(doc));
    crate::keeps_process_numbers(doc, &PdfSettings { output, advanced, ..Default::default() })
}

/// Whether printing `doc` with `set` as a PDF whose colors are `colors` prints the spot plates of its
/// images: separations do, and a composite page does as [`crate::keeps_spot_plates`] says.
pub fn prints_spot_plates(doc: &Document, set: &PrintSettings, colors: DocumentColors) -> bool {
    if set.output.mode.separates() {
        return true;
    }
    // Spot plate retention depends on the destination.
    let (output, advanced) = composite_pdf(doc, set, colors, || false);
    crate::keeps_spot_plates(doc, &PdfSettings { output, advanced, ..Default::default() })
}

/// The spot inks of `doc` that printing with `set` puts on the process plates: those separations
/// convert to process. Composite output keeps them as spot inks (PostScript has no `colors`),
/// except where `colors` converts every color to sRGB.
pub fn spots_printed_as_process(doc: &Document, set: &PrintSettings, colors: Option<DocumentColors>) -> BTreeSet<String> {
    if set.output.mode.separates() {
        return plates::converted_spots(doc, set);
    }
    if colors.is_some_and(|colors| writes_plain_srgb(doc, set, colors)) {
        return doc.spot_ink_names();
    }
    BTreeSet::new()
}

/// What of `doc` prints on pages of its own: each artboard printed (its rect), or all the art
/// (`None`) with artboards ignored.
pub fn print_regions(doc: &Document, set: &PrintSettings) -> Result<Vec<(Option<usize>, kurbo::Rect)>, PdfError> {
    set.check()?;
    layout::regions(&printed_document(doc, set), set)
}

/// The scale `set` prints the region `r` of `printed` (a document as [`printed_document`] gives
/// it, `r` one of [`print_regions`]) at on paper (1 = 100%): its horizontal and vertical scales,
/// with Fit to Page worked out for that region. `None` when it prints on no page.
pub fn print_region_scale(printed: &Document, set: &PrintSettings, r: kurbo::Rect) -> Option<(f64, f64)> {
    layout::region_scale(printed, set, r)
}

/// Is there art that prints in `r` of `printed`, a document as [`printed_document`] gives it?
pub fn prints_art_in(printed: &Document, r: kurbo::Rect) -> bool {
    layout::has_art(printed, r)
}

impl<'a> Job<'a> {
    fn new(doc: &'a Document, set: &PrintSettings, postscript: bool) -> Result<Self, PdfError> {
        set.check()?;
        let (doc, losses) = prepare_printed_document(doc, set);
        Self::from_printed_document(doc, losses, set, postscript)
    }

    fn from_printed_document(doc: Cow<'a, Document>, losses: SeparationLosses, set: &PrintSettings, postscript: bool) -> Result<Self, PdfError> {
        let (mut warnings, mut setting_notes) = (losses.warnings(), vec![]);
        let separations = set.output.mode.separates();
        let in_rip = set.output.mode == OutputMode::InRip;
        if postscript && !separations && !set.color.profile.trim().is_empty() {
            setting_notes.push("the printer profile converts the colours of PDF output: PostScript prints the document's colours".into());
        }
        let (layouts, tiles) = layout::layout(&doc, set, &mut warnings, &mut setting_notes)?;
        let (document_inks, more) = if separations { document_inks(&doc, set) } else { Default::default() };
        setting_notes.extend(more);
        let inks: Vec<PrintInk> = document_inks.iter().filter(|i| !i.convert_to_process).cloned().collect();
        let mut plates: Vec<usize> = (0..inks.len()).filter(|i| inks[*i].print).collect();
        if separations && plates.is_empty() {
            return Err(PdfError::BadSetting("output.inks: no ink is set to print".into()));
        }
        if in_rip {
            // The output device makes the plates from one composite page.
            plates.clear();
        }
        let printed: Vec<Option<usize>> = if separations && !in_rip { (0..plates.len()).map(Some).collect() } else { vec![None] };
        // Counted before the sheets are made: layouts times inks can be far more than the limit.
        if layouts.len().saturating_mul(printed.len()).saturating_mul(set.copies as usize) > MAX_PAGES {
            return Err(PdfError::BadSetting(format!("the job would print more than {MAX_PAGES} pages")));
        }
        let sheets: Vec<(usize, Option<usize>)> = (0..layouts.len()).flat_map(|l| printed.iter().map(move |i| (l, *i))).collect();
        if sheets.len().saturating_mul(set.copies as usize) > MAX_PAGES {
            return Err(PdfError::BadSetting(format!("the job would print more than {MAX_PAGES} pages")));
        }
        if separations && doc.color_mode == ColorMode::Rgb {
            warnings.push("the document is RGB: separations convert its colours to CMYK with the colour settings".into());
        }
        if !postscript && in_rip {
            setting_notes.push(
                "only PostScript output asks the output device for In-RIP Separations: PDF output prints one composite page with its spot inks"
                    .into(),
            );
        } else if !postscript && separations && set.output.inks.iter().any(|i| i.frequency.is_some() || i.angle.is_some()) {
            setting_notes.push("ink frequencies and angles are not written as halftone screens yet: the output device's screens apply".into());
        }
        if separations && set.advanced.print_as_bitmap {
            setting_notes.push("Print as Bitmap is for composite output: separations print the art as it is".into());
        }
        if separations && cms::profile(set.color.profile.trim()).is_some_and(|p| p.kind != ProfileKind::Cmyk) {
            setting_notes.push("separations separate with a CMYK profile: the RGB printer profile is left out".into());
        }
        if !postscript && !set.graphics.auto_flatness {
            setting_notes.push("a fixed flatness is not written yet: the output device flattens curves".into());
        }
        // PDF output embeds a subset of each font its license allows, as a saved PDF does;
        // PostScript output follows Fonts.
        if !postscript && set.graphics.fonts != FontDownload::Subset {
            setting_notes.push(format!(
                "PDF print embeds subsets of the fonts whose licenses allow it and draws the others as outlines: Fonts: {} applies to PostScript output",
                set.graphics.fonts.label()
            ));
        }
        Ok(Self { doc, layouts, tiles, inks, document_inks, plates, sheets, warnings, setting_notes })
    }

    /// The ink of plate `plate` (`None`: composite).
    fn ink(&self, plate: Option<usize>) -> Option<&PrintInk> {
        self.inks.get(*self.plates.get(plate?)?)
    }

    /// Every page, copies included, in print order: indices into `sheets`.
    fn order(&self, set: &PrintSettings) -> Vec<usize> {
        let copies = set.copies.max(1) as usize;
        let sheets = 0..self.sheets.len();
        let mut v: Vec<usize> = if set.collate {
            (0..copies).flat_map(|_| sheets.clone()).collect()
        } else {
            sheets.flat_map(|s| std::iter::repeat_n(s, copies)).collect()
        };
        if set.reverse {
            v.reverse();
        }
        v
    }
}

/// The order used by the Print dialog's sheet list and any overlay for a listed sheet.
fn preview_sheets(sheets: &[(usize, Option<usize>)], reverse: bool) -> impl ExactSizeIterator<Item = &(usize, Option<usize>)> {
    (0..sheets.len()).map(move |index| {
        let index = if reverse { sheets.len() - 1 - index } else { index };
        &sheets[index]
    })
}

/// What printing `doc` as a PDF with `set` makes: pages, tiles, inks and warnings.
pub fn preview(doc: &Document, set: &PrintSettings) -> Result<PrintPreview, PdfError> {
    preview_for_output(doc, set, false)
}

/// Print layout and setting notes for PDF or, when `postscript` is true, PostScript.
pub fn preview_for_output(doc: &Document, set: &PrintSettings, postscript: bool) -> Result<PrintPreview, PdfError> {
    let job = Job::new(doc, set, postscript)?;
    let sheets = preview_sheets(&job.sheets, set.reverse)
        .filter_map(|(l, plate)| {
            let l = job.layouts.get(*l)?;
            let [a, b, c, d, _, _] = l.view.as_coeffs();
            Some(PageSummary {
                artboard: l.artboard,
                tile: l.tile.map(|t| t.0 + 1),
                ink: job.ink(*plate).map(|i| i.name.clone()),
                width: l.size.0,
                height: l.size.1,
                orientation: l.orientation,
                scale: [l.scale.0 * 100.0, l.scale.1 * 100.0],
                transform: (l.view * l.place).as_coeffs(),
                area: [l.area.x0, l.area.y0, l.area.x1, l.area.y1],
                trim: [l.page_trim.x0, l.page_trim.y0, l.page_trim.x1, l.page_trim.y1],
                copies: l.copies.iter().map(|m| l.view.transform_rect_bbox(l.trim + *m)).map(|r| [r.x0, r.y0, r.x1, r.y1]).collect(),
                copy_offsets: l.copies.iter().map(|m| [a * m.x + c * m.y, b * m.x + d * m.y]).collect(),
                imageable: [l.imageable.x0, l.imageable.y0, l.imageable.x1, l.imageable.y1],
            })
        })
        .collect();
    Ok(PrintPreview {
        pages: job.sheets.len() * set.copies.max(1) as usize,
        sheets,
        tiles: job.tiles,
        inks: job.inks,
        document_inks: job.document_inks,
        warnings: job.warnings,
        setting_notes: job.setting_notes,
    })
}

/// Printer's marks for a preview sheet, with page-space geometry and each copy's transform.
pub struct PreviewMarks {
    /// The writer's marks, in drawing space and separated for the sheet's ink when applicable.
    pub art: Node,
    /// The paper in page space.
    pub paper: Rect,
    /// The visible part of a tile in page space, when tiling.
    pub tile_clip: Option<Rect>,
    /// Drawing space to page space, including the translation of each copy.
    pub copies: Vec<Affine>,
}

/// Prepared printer-mark layout shared by the preview sheets of one print job.
pub struct PreviewMarkJob {
    job: Job<'static>,
    settings: PrintSettings,
}

impl PreviewMarkJob {
    pub fn new(doc: &Document, settings: &PrintSettings) -> Result<Option<Self>, PdfError> {
        if !crate::printer_marks(&settings.marks).any() {
            return Ok(None);
        }
        settings.check()?;
        let (prepared, losses) = prepare_printed_document(doc, settings);
        let job = Job::from_printed_document(Cow::Owned(prepared.into_owned()), losses, settings, false)?;
        Ok(Some(Self { job, settings: settings.clone() }))
    }

    pub fn sheet(&self, index: usize) -> Option<PreviewMarks> {
        let marks = crate::printer_marks(&self.settings.marks);
        marks_for_sheet(&self.job, &self.settings, &marks, index)
    }
}

/// Marks for one sheet of the preview. Produce the same marks as the writer without preparing every plate's art.
pub fn preview_marks(doc: &Document, set: &PrintSettings, index: usize) -> Result<Option<PreviewMarks>, PdfError> {
    let marks = crate::printer_marks(&set.marks);
    if !marks.any() {
        return Ok(None);
    }
    let job = Job::new(doc, set, false)?;
    Ok(marks_for_sheet(&job, set, &marks, index))
}

fn marks_for_sheet(job: &Job<'_>, set: &PrintSettings, marks: &vectorcraft_doc::marks::PrinterMarks, index: usize) -> Option<PreviewMarks> {
    let mut sheets = preview_sheets(&job.sheets, set.reverse);
    let (l, plate) = sheets.nth(index.min(sheets.len().saturating_sub(1)))?;
    let l = &job.layouts[*l];
    let ink = job.ink(*plate);
    // An In-RIP page has no color bar patches for the spot inks that print as process.
    let in_rip = (set.output.mode == OutputMode::InRip).then(|| plates::without_converted_spots(&job.doc, set));
    let doc = in_rip.as_ref().unwrap_or(&job.doc);
    let mut art = marks_art(doc, marks, l, ink, &job.doc.title, vectorcraft_doc::metadata::output_time())?;
    if let Some(ink) = ink {
        Separator::new(&job.doc, set, false).node(&ink.name, &mut art);
    }
    let paper = Rect::new(0.0, 0.0, l.size.0, l.size.1);
    let tile_clip = l.window.map(|window| l.view.transform_rect_bbox(window).intersect(paper));
    let moves = if l.copies.is_empty() { &[Vec2::ZERO] } else { l.copies.as_slice() };
    let copies = moves.iter().map(|m| l.view * Affine::translate(*m)).collect();
    Some(PreviewMarks { art, paper, tile_clip, copies })
}

/// One sheet of a laid-out job, ready for a writer (PDF here, PostScript in the EPS writer).
#[derive(Clone, Debug)]
pub struct PlannedSheet {
    /// The page size in points.
    pub size: (f64, f64),
    /// The TrimBox and BleedBox, in page space (y down from the top-left corner).
    pub trim: Rect,
    pub bleed: Rect,
    /// Drawing space → page space.
    pub view: Affine,
    /// The part of the drawing space that shows (a tile): art and marks are clipped to it.
    pub window: Option<Rect>,
    /// Document space → drawing space.
    pub place: Affine,
    /// With copies per sheet, each copy's move in drawing space from where [`Self::place`] puts
    /// the art, across then down (the first is zero): the art and the marks are drawn once per
    /// copy. Empty: one copy.
    pub copies: Vec<Vec2>,
    /// The art drawn, in document space (the bleed box): what lies outside it is left out.
    pub area: Rect,
    /// Printer's marks, in drawing space (separated for the sheet's ink).
    pub marks: Option<Node>,
    /// Invert the page: paper black, ink clear (a film negative).
    pub negative: bool,
    /// The plate the sheet prints ([`PrintPlan::plates`]); `None`: composite.
    pub plate: Option<usize>,
    /// The ink of a separation, with its screen.
    pub ink: Option<PrintInk>,
}

impl PlannedSheet {
    fn sheet(&self) -> Sheet<'_> {
        Sheet {
            size: self.size,
            unit: 1.0,
            trim: self.trim,
            bleed: self.bleed,
            view: self.view,
            window: self.window,
            place: self.place,
            copies: &self.copies,
            area: self.area,
            clip: true,
            marks: self.marks.as_ref(),
            negative: self.negative,
            // A printed sheet has no links to click.
            links: false,
        }
    }
}

/// A laid-out job: the documents it draws, its sheets and the order they print in.
#[derive(Debug)]
pub struct PrintPlan<'a> {
    /// The document as it prints: live effects applied, the layers that print. With
    /// [`OutputMode::InRip`], in the CMYK amounts it separates into, its spot inks kept.
    pub doc: Cow<'a, Document>,
    /// With separations, one grey document per ink that prints (its coverage).
    pub plates: Vec<Document>,
    /// With [`OutputMode::InRip`], every ink the output device can make a plate for, printed or
    /// not; empty for the other modes.
    pub device_inks: Vec<PrintInk>,
    /// One copy's sheets.
    pub sheets: Vec<PlannedSheet>,
    /// Every page in print order, copies included: indices into `sheets`.
    pub order: Vec<usize>,
    pub title: String,
    /// When the job ran (Unix seconds, UTC).
    pub created: Option<i64>,
    /// What the job leaves out of the document or prints differently.
    pub warnings: Vec<String>,
    /// Notes on the options: one the job doesn't apply or applies another way.
    pub setting_notes: Vec<String>,
}

/// Lay out printing `doc` as `opts` say, for a writer to draw.
pub fn plan<'a>(doc: &'a Document, opts: &PrintOptions) -> Result<PrintPlan<'a>, PdfError> {
    vectorcraft_doc::cancel::check().map_err(|_| PdfError::Cancelled)?;
    let set = &opts.settings;
    let mut job = Job::new(doc, set, opts.postscript)?;
    let mut overprinting_tiles = tiles::OverprintingTiles::default();
    if opts.postscript
        && set.output.mode == OutputMode::Separations
        && let Some((copied, names)) = tiles::overprinting_tiles(&job.doc)
    {
        job.doc = Cow::Owned(copied);
        if names.limited {
            job.warnings.push(tiles::SYMBOLS_KNOCK_OUT.into());
        }
        let distortion = vectorcraft_effects::REPEATER_UNDISTORTED;
        if names.undistorted && !job.warnings.iter().any(|w| w == distortion) {
            job.warnings.push(distortion.into());
        }
        overprinting_tiles = names;
    }
    let title = opts.title.clone().unwrap_or_else(|| job.doc.title.clone());
    let created = opts.created.or_else(vectorcraft_doc::metadata::output_time);
    let mut sep = Separator::new(&job.doc, set, opts.postscript);
    sep.overprinting_tiles = Arc::new(overprinting_tiles);
    let inks: Vec<_> = (0..job.plates.len()).filter_map(|p| job.ink(Some(p))).collect();
    let process_images = sep.psd_process_images(inks.iter().filter(|i| !i.spot).map(|i| i.name.as_str())).map_err(|_| PdfError::Cancelled)?;
    let plates: Vec<Document> = inks.into_iter().map(|i| sep.plate_cancellable(&i.name, &process_images)).collect::<Result<_, _>>()?;
    let marks = crate::printer_marks(&set.marks);
    let in_rip = (set.output.mode == OutputMode::InRip).then(|| plates::in_rip_document(&job.doc, set));
    let device_inks = if in_rip.is_some() { job.inks.clone() } else { vec![] };
    let printed = in_rip.as_ref().unwrap_or(&job.doc);
    let sheets = job
        .sheets
        .iter()
        .filter_map(|(l, plate)| {
            let l = job.layouts.get(*l)?;
            let ink = job.ink(*plate);
            let art = marks_art(printed, &marks, l, ink, &title, created).map(|mut art| {
                if let Some(ink) = ink {
                    sep.node(&ink.name, &mut art);
                }
                art
            });
            let sheet = PlannedSheet {
                size: l.size,
                trim: l.page_trim,
                bleed: l.page_bleed,
                view: l.view,
                window: l.window,
                place: l.place,
                copies: l.copies.clone(),
                area: l.area,
                marks: art,
                negative: set.output.image == PrintImage::Negative,
                plate: *plate,
                ink: ink.cloned(),
            };
            // Only the paper the layout turned: custom paper can be wide in Portrait.
            let turned = l.orientation.landscape() && !set.transverse;
            Some(if opts.for_printer && turned { turned_back(sheet) } else { sheet })
        })
        .collect();
    let order = job.order(set);
    vectorcraft_doc::cancel::check().map_err(|_| PdfError::Cancelled)?;
    let mut warnings = job.warnings;
    warnings.extend(sep.image_warning.get().map(str::to_owned));
    let doc = in_rip.map_or(job.doc, Cow::Owned);
    Ok(PrintPlan { plates, device_inks, sheets, order, title, created, warnings, setting_notes: job.setting_notes, doc })
}

/// Sheet `s`, whose paper the layout turned to landscape, back on the paper as it is
/// ([`PrintOptions::for_printer`]): a quarter anticlockwise, its top to the paper's left edge. A
/// square one stays.
fn turned_back(mut s: PlannedSheet) -> PlannedSheet {
    let (w, h) = s.size;
    if w == h {
        return s;
    }
    // y down: the top-right corner (w, 0) goes to the top-left, the top-left to the bottom-left.
    let turn = Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, w]);
    s.size = (h, w);
    s.view = turn * s.view;
    s.trim = turn.transform_rect_bbox(s.trim);
    s.bleed = turn.transform_rect_bbox(s.bleed);
    s
}

/// Print `doc` to a PDF as `opts` say.
pub fn print(doc: &Document, opts: &PrintOptions) -> Result<PrintReport, PdfError> {
    use vectorcraft_effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

    let (report, fallback) = crate::output::in_document_spaces(doc, || {
        with_lobe_fallback(|| {
            craft::pdf::write::guard(|| {
                leaving_out_undecodable(doc, |left_out| {
                    let mut overprints = None;
                    grouping_masked_pages(|masked| print_inner(doc, opts, left_out, masked, &mut overprints))
                })
            })
        })
    });
    let mut report = report?;
    if fallback {
        report.warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    Ok(report)
}

/// Draws the job and returns `None` when more pages need grouping (`masked`) or when the sheets'
/// actual overprints change the PDF color settings. Records the sheets' overprints in `overprints`
/// when those settings depend on them, so a retry uses the observed value.
fn print_inner(
    doc: &Document,
    opts: &PrintOptions,
    left_out: &mut HashSet<String>,
    masked: &mut HashSet<usize>,
    overprints: &mut Option<bool>,
) -> Result<Option<PrintReport>, PdfError> {
    let plan = plan(doc, opts)?;
    let doc = &*plan.doc;
    let separations = opts.settings.output.mode == OutputMode::Separations;
    let mut expected = None;
    // Plates are greys already: only composite colours go to the printer profile.
    let (output, advanced) = if separations {
        Default::default()
    } else {
        composite_pdf(doc, &opts.settings, opts.colors, || *expected.insert(overprints.unwrap_or_else(|| plates::has_marked_overprint(doc))))
    };
    let plain_rgb = writes_plain_srgb(doc, &opts.settings, opts.colors);
    let compression = CompressionSettings { compress_text: !opts.uncompressed, ..Default::default() };
    let pdf = PdfSettings { compression, output, advanced, ..Default::default() };
    let mut w = Writer::new(doc, &pdf, &plan.title, plan.created, !separations && doc.color_mode == ColorMode::Cmyk)?;
    w.masked_pages = masked.clone();
    if opts.settings.output.mode == OutputMode::InRip
        && let Some(out) = Arc::get_mut(&mut w.out)
    {
        out.separate_images(opts.settings.color.intent, !opts.settings.color.preserve_numbers);
    }
    // One exporter per ink (one for composite), each drawing its own document.
    let mut exporters: Vec<Exporter> =
        if separations { plan.plates.iter().map(|d| Exporter::new(d, &pdf)).collect() } else { vec![Exporter::new(doc, &pdf)] };
    for ex in &mut exporters {
        ex.non_printing = true;
        // The intent is the printer profile's: an sRGB job converts with the color settings', as the
        // canvas and the job's images do.
        if !plain_rgb {
            ex.intent = opts.settings.color.intent;
        }
        // The writer's colour output: the printer profile's conversion.
        ex.out = w.out.clone();
        ex.plain_rgb = plain_rgb;
        ex.rich_black = plain_rgb && opts.rich_black;
        // Only the document's own profile asks to include profiles ([`composite_pdf`]).
        ex.ink_colors = plain_rgb || pdf.output.profiles.is_some();
        // Composite output keeps overprints as the Advanced option says (plates darken them).
        ex.overprint = !separations && pdf.advanced.overprint == Overprint::Preserve;
        // Draw overprinting characters with the same blend as their appearance rows.
        ex.set_darken_overprints(
            separations || (opts.settings.output.mode == OutputMode::Composite && opts.settings.advanced.overprints == PrintOverprints::Simulate),
        );
        // Composite output shows the RGB and Lab stops of a spot gradient as they are. A file that the
        // output device separates keeps the inks.
        ex.shown_colors = opts.settings.output.mode == OutputMode::Composite;
        ex.left_out = left_out.clone();
        if opts.settings.output.mode == OutputMode::InRip {
            ex.brush_colors = doc.brush_plate.as_ref();
        }
        // With a flattener preset, `doc` was flattened for the job before it came here.
        ex.flattened = !opts.settings.advanced.flattener_preset.trim().is_empty();
    }
    for &i in &plan.order {
        vectorcraft_doc::cancel::check().map_err(|_| PdfError::Cancelled)?;
        let Some(s) = plan.sheets.get(i) else { continue };
        let Some(ex) = exporters.get_mut(s.plate.unwrap_or(0)) else { continue };
        w.page(ex, &s.sheet())?;
        // The output device would make the plates without the image, or from its RGB preview.
        if opts.settings.output.mode == OutputMode::InRip && ex.lacks_inks {
            return Err(PdfError::NoPlateMemory);
        }
    }
    vectorcraft_doc::cancel::check().map_err(|_| PdfError::Cancelled)?;
    if w.masked_pages.len() > masked.len() {
        *masked = w.masked_pages;
        return Ok(None);
    }
    let overprinted = exporters.iter().any(|ex| ex.overprinted);
    // Settled by the first drawing, so the job is drawn again for this once at most.
    if overprints.is_none()
        && let Some(expected) = expected
    {
        *overprints = Some(overprinted);
        if overprinted != expected && composite_pdf(doc, &opts.settings, opts.colors, || overprinted).0 != pdf.output {
            return Ok(None);
        }
    }
    let invisible = exporters.iter().any(|ex| ex.invisible);
    for ex in exporters {
        w.absorb(ex);
    }
    let (bytes, more, settings) = w.finish(left_out, false)?;
    let bytes = crate::forms::finish(bytes, doc, &pdf, false, overprinted, invisible)?;
    vectorcraft_doc::cancel::check().map_err(|_| PdfError::Cancelled)?;
    let mut warnings = plan.warnings;
    for m in more {
        if !warnings.contains(&m) {
            warnings.push(m);
        }
    }
    let mut setting_notes: Vec<String> = vec![];
    for m in plan.setting_notes.into_iter().chain(settings) {
        if !warnings.contains(&m) && !setting_notes.contains(&m) {
            setting_notes.push(m);
        }
    }
    Ok(Some(PrintReport { bytes, pages: plan.order.len(), warnings, setting_notes }))
}

/// The printer's marks of page `l` (`None` without marks), with its page information: the
/// title, artboard and date, the tile, and the ink with its screen.
fn marks_art(doc: &Document, marks: &PrinterMarks, l: &Layout, ink: Option<&PrintInk>, title: &str, created: Option<i64>) -> Option<Node> {
    if !marks.any() {
        return None;
    }
    let mut info = String::new();
    if marks.page_info {
        info = crate::marks::page_info_of(doc, title, l.artboard, created);
        if let Some((t, n)) = l.tile {
            info.push_str(&format!("  ·  tile {} of {n}", t + 1));
        }
        if let Some(ink) = ink {
            info.push_str(&format!("  ·  {} {} lpi {}°", ink.name, ink.frequency, ink.angle));
        }
    }
    let boxes = PageBoxes::new(l.trim, l.bleed, marks);
    crate::marks::art(doc, marks, &boxes, l.bleed, &info)
}

#[cfg(test)]
mod repeater_review_tests {
    use super::*;

    fn test_definition_roots(doc: &Document, inline: bool) -> Vec<DefinitionRoot> {
        if inline {
            doc.symbols
                .iter()
                .enumerate()
                .filter(|(_, symbol)| matches!(symbol.name.as_str(), "Sampled" | "Independent"))
                .map(|(index, _)| DefinitionRoot::InlineSymbol(index))
                .collect()
        } else {
            doc.patterns.iter().enumerate().flat_map(|(p, tile)| (0..tile.art.len()).map(move |root| DefinitionRoot::Pattern(p, root))).collect()
        }
    }

    #[test]
    fn separations_place_repainted_art_at_forced_definition_roots() {
        use craft_geom::shapes;
        use vectorcraft_doc::{Appearance, CharStyle, InlineArt, PatternDef, RepeatKind, RepeatSpec, Symbol, TextObject};

        for use_as in ["pattern", "inline", "instance"] {
            let mut doc = Document::new(100.0, 100.0);
            let square = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
            let source = Arc::new(square(doc.alloc_id()));
            let boundary = Arc::new(square(doc.alloc_id()));
            let mut repeat = RepeatSpec::repeater(vec![source], boundary);
            let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("grid") };
            grid.backdrop.colorizer = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
            let mut root = Node::new(doc.alloc_id(), NodeKind::Repeat(repeat));
            root.visible = false;
            let mut hidden = root.clone();
            hidden.id = doc.alloc_id();
            let hidden_id = hidden.id;
            doc.insert(doc.default_layer(), usize::MAX, hidden).unwrap();

            let user = if use_as == "pattern" {
                doc.patterns.push(PatternDef::new("Art", vec![Arc::new(root)]));
                let mut path = square(doc.alloc_id());
                path.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Art"));
                path
            } else {
                doc.symbols.push(Symbol { name: "Art".into(), dynamic: false, art: Arc::new(root) });
                let kind = if use_as == "inline" {
                    let mut text = TextObject::point(craft_geom::Point::ZERO, "\u{FFFC}", CharStyle::default());
                    text.runs[0].inline = Some(InlineArt::new("Art"));
                    NodeKind::Text(Box::new(text))
                } else {
                    NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY }
                };
                Node::new(doc.alloc_id(), kind)
            };
            let user_id = user.id;
            doc.insert(doc.default_layer(), usize::MAX, user).unwrap();

            assert!(!place_repainted_instances(&mut doc, false).placement_limited);
            if use_as == "instance" {
                let placed = doc.node(user_id).unwrap();
                let art = &placed.children().expect("printed symbol art")[0];
                assert!(matches!(art.kind, NodeKind::Group { .. }));
                assert!(art.visible);
            } else {
                let art = sampled_definition(&mut doc, use_as == "inline", "Art");
                assert!(matches!(art.kind, NodeKind::Group { .. }), "{use_as} root must be placed");
                assert!(!art.visible);
            }
            assert!(matches!(doc.node(hidden_id).unwrap().kind, NodeKind::Repeat(_)));
        }
    }

    /// The group that separations make of a repainting Repeater leaves out the Repeater's visible
    /// Pathfinder effect and keeps the hidden one. A real group around a Repeater keeps its effect.
    #[test]
    fn separations_do_not_combine_a_repeaters_art_by_its_pathfinder_effect() {
        use craft_geom::shapes;
        use vectorcraft_doc::{Appearance, Effect, RepeatKind, RepeatSpec};

        let effect = |id: &str, visible| Effect { id: id.into(), params: serde_json::json!({}), visible };
        let effects = vec![effect("pathfinder.add", true), effect("pathfinder.divide", false)];
        let mut doc = Document::new(100.0, 100.0);
        let square = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(square(doc.alloc_id()))], Arc::new(square(doc.alloc_id())));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("Repeater") };
        grid.backdrop.colorizer = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
        let repeater = |doc: &mut Document| Node::new(doc.alloc_id(), NodeKind::Repeat(repeat.clone()));

        let member = Arc::new(repeater(&mut doc));
        let objects = [repeater(&mut doc), Node::group(doc.alloc_id(), vec![member])];
        let ids = objects.map(|mut n| {
            n.appearance.effects = effects.clone();
            let id = n.id;
            doc.insert(doc.default_layer(), usize::MAX, n).unwrap();
            id
        });

        assert!(!place_repainted_instances(&mut doc, false).placement_limited);
        let [placed, group] = ids.map(|id| doc.node(id).unwrap());
        assert!(matches!(placed.kind, NodeKind::Group { .. }), "the art is placed");
        assert_eq!(placed.appearance.effects, effects[1..]);
        assert_eq!(group.appearance.effects, effects, "a real group");
    }

    #[test]
    fn separations_place_only_definitions_reached_from_printed_art() {
        use craft_geom::{Point, shapes};
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, InlineArt, PatternDef, RepeatKind, RepeatSpec, Symbol, TextObject};

        let mut doc = Document::new(100.0, 100.0);
        let square = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(square(doc.alloc_id()))], Arc::new(square(doc.alloc_id())));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("Repeater") };
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        let unused_tile = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(repeat.clone())));
        let inline_art = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(repeat)));
        doc.symbols.push(Symbol { dynamic: false, name: "Inline".into(), art: inline_art.clone() });
        doc.patterns.push(PatternDef::new("Unused", vec![unused_tile.clone()]));
        let mut label = TextObject::point(Point::ZERO, "\u{FFFC}", Default::default());
        label.runs[0].inline = Some(InlineArt::new("Inline"));
        let label = Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(label))));
        doc.patterns.push(PatternDef::new("Label", vec![label]));
        let printed = square(doc.alloc_id());
        let id = printed.id;
        doc.insert(doc.default_layer(), usize::MAX, printed).unwrap();

        assert!(!place_repainted_instances_bounded(&mut doc, false, 2).placement_limited, "unused definitions cannot trigger a placement limit");
        assert!(Arc::ptr_eq(&doc.patterns[0].art[0], &unused_tile));
        assert!(Arc::ptr_eq(&doc.symbols[0].art, &inline_art), "the unused pattern's inline reference cannot require placement");

        doc.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Label"));
        let losses = place_repainted_instances_bounded(&mut doc, false, 2);
        assert!(losses.placement_limited, "the printed inline art cannot fit the same placement limit");
        assert!(!place_repainted_instances(&mut doc, false).placement_limited);
        assert!(matches!(doc.symbols[0].art.kind, NodeKind::Group { .. }), "the printed pattern's inline art must be placed");
        assert!(Arc::ptr_eq(&doc.patterns[0].art[0], &unused_tile), "an unrelated pattern stays live");
    }

    #[test]
    fn placement_rechecks_existing_users_when_a_definition_grows() {
        for inline in [false, true] {
            for fits in [false, true] {
                check_definition_placement(inline, fits, false, 0);
            }
        }
    }

    #[test]
    fn a_rejected_pattern_placement_leaves_budget_for_an_independent_tile() {
        check_definition_placement(false, false, true, 0);
    }

    #[test]
    fn a_rejected_inline_symbol_placement_leaves_budget_for_an_independent_symbol() {
        check_definition_placement(true, false, true, 0);
    }

    #[test]
    fn a_rejected_definition_root_keeps_its_safe_sibling_placement() {
        for inline in [false, true] {
            check_definition_placement(inline, false, true, 1);
        }
    }

    #[test]
    fn a_rejected_branch_batches_placement_in_wide_definitions() {
        let siblings = 128;
        for inline in [false, true] {
            depth::SUMMARY_NODES.with(|count| count.set(0));
            check_definition_placement(inline, false, true, siblings);
            let visited = depth::SUMMARY_NODES.with(std::cell::Cell::get);
            assert!(visited < siblings * siblings / 2, "{visited} depth visits for {siblings} safe siblings");
        }
    }

    #[test]
    fn many_rejected_siblings_do_not_rescan_the_definition() {
        let siblings = 128;
        for inline in [false, true] {
            depth::SUMMARY_NODES.with(|count| count.set(0));
            check_definition_placement_case(inline, false, true, siblings, siblings, false);
            let visited = depth::SUMMARY_NODES.with(std::cell::Cell::get);
            assert!(visited < siblings * siblings, "{visited} depth visits for {siblings} rejected siblings");
        }
    }

    #[test]
    fn unused_deep_symbol_does_not_block_pattern_placement() {
        check_definition_placement_case(false, true, false, 0, 0, true);
    }

    // Each definition fits the saved tree limit. Together they reach near the drawn depth limit.
    fn depth_chain(doc: &mut Document, mut art: Node, mut remaining: usize) -> Node {
        while remaining > 0 {
            let depth = remaining.min(vectorcraft_doc::depth::MAX_DEPTH);
            remaining -= depth;
            for _ in 1..depth {
                art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
            }
            let name = format!("Depth {remaining}");
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.clone(), art: Arc::new(art) });
            art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
        }
        art
    }

    #[test]
    fn review_inline_definition_placement_uses_the_printed_inline_depth() {
        use craft_geom::{Point, shapes};
        use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, InlineArt, RepeatKind, RepeatSpec, Symbol, TextObject};

        let mut doc = Document::new(100.0, 100.0);
        let inline = |id, name| {
            let mut text = TextObject::point(Point::ZERO, "\u{FFFC}", Default::default());
            text.runs[0].inline = Some(InlineArt::new(name));
            Node::new(id, NodeKind::Text(Box::new(text)))
        };
        let shape = |id, size| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art());
        let deep = shape(doc.alloc_id(), 10.0);
        let deep = depth_chain(&mut doc, deep, MAX_DRAWN_DEPTH);
        doc.symbols.push(Symbol { name: "Deep".into(), dynamic: false, art: Arc::new(deep) });
        for (name, next) in [("Third", "Deep"), ("Second", "Third"), ("First", "Second")] {
            let art = Arc::new(inline(doc.alloc_id(), next));
            doc.symbols.push(Symbol { name: name.into(), dynamic: false, art });
        }
        let text = Arc::new(inline(doc.alloc_id(), "First"));
        let mark = Arc::new(shape(doc.alloc_id(), 5.0));
        let source = Node::group(doc.alloc_id(), vec![mark, text]);
        let boundary = shape(doc.alloc_id(), 10.0);
        let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("Repeater") };
        grid.clipped = false;
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        let repeat = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(spec)));
        let index = doc.symbols.len();
        doc.symbols.push(Symbol { name: "Repeater".into(), dynamic: false, art: repeat.clone() });
        let user = inline(doc.alloc_id(), "Repeater");
        doc.insert(doc.default_layer(), usize::MAX, user).unwrap();

        let expanded = vectorcraft_effects::expanded_live_group_bounded(Some(&doc), &repeat, 1000).unwrap().0;
        assert!(PlacementDepth::of(&doc).deepest(&doc, &expanded, 1) > MAX_DRAWN_DEPTH, "the fourth inline branch is too deep in isolation");
        assert!(!place_repainted_instances(&mut doc, true).placement_limited, "the printed layer already used one inline expansion");
        assert!(matches!(doc.symbols[index].art.kind, NodeKind::Group { .. }), "the Repeater was placed for separations");
    }

    /// The copies of a Repeater placed for separations never knock each other out, as on the canvas,
    /// and neither do the solids of its 3D effect.
    #[test]
    fn a_placed_repeaters_copies_never_knock_each_other_out() {
        use craft_geom::shapes;
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, Knockout, RepeatKind, RepeatSpec};

        for visible in [true, false] {
            let mut doc = Document::new(100.0, 100.0);
            let shape = |id, size| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art());
            let (mark, boundary) = (shape(doc.alloc_id(), 5.0), shape(doc.alloc_id(), 20.0));
            let mut spec = RepeatSpec::repeater(vec![Arc::new(mark)], Arc::new(boundary));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("Repeater") };
            grid.clipped = false;
            grid.backdrop.colorizer = BackdropMode::BackdropContent;
            let id = doc.alloc_id();
            let mut repeat = Node::new(id, NodeKind::Repeat(spec));
            repeat.knockout = Knockout::On;
            let mut effect = vectorcraft_effects::new_effect(vectorcraft_effects::EXTRUDE, &serde_json::json!({})).unwrap();
            effect.visible = visible;
            repeat.appearance.effects.push(effect);
            doc.insert(doc.default_layer(), usize::MAX, repeat).unwrap();

            assert!(!place_repainted_instances(&mut doc, true).placement_limited);
            let group = doc.node(id).unwrap();
            assert!(matches!(group.kind, NodeKind::Group { .. }), "{:?}", group.kind);
            assert_eq!(group.appearance.effects.len(), 1);
            assert_eq!(group.knockout, Knockout::Off, "3D effect visible: {visible}");
        }
    }

    /// Separations place a blend whose key holds a stained symbol as a group. With a 3D effect and
    /// Knockout Group On it keeps the setting where the effect builds nothing, as a key holds an image,
    /// and has it Off where the effect builds solids.
    #[test]
    fn a_placed_blend_keeps_its_knockout_group_where_its_3d_effect_builds_nothing() {
        use craft_geom::{Affine, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, ImageObject, Knockout, Symbol};

        for (with_picture, want) in [(true, Knockout::On), (false, Knockout::Off)] {
            let mut doc = Document::new(100.0, 100.0);
            let gray = Appearance::basic(Paint::solid(Color::gray(0.5)), Paint::None, 0.0);
            let square = |id, x: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), gray.clone()));
            let art = square(doc.alloc_id(), 10.0);
            doc.symbols.push(Symbol { name: "Square".into(), dynamic: false, art });
            let mut stained = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
            stained.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            let mut members = vec![square(doc.alloc_id(), 20.0)];
            if with_picture {
                let picture = ImageObject {
                    key: "k".into(),
                    width: 10,
                    height: 10,
                    xf: Affine::IDENTITY,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                members.push(Arc::new(Node::new(doc.alloc_id(), NodeKind::Image(Box::new(picture)))));
            }
            let keys = [Node::group(doc.alloc_id(), vec![Arc::new(stained)]), Node::group(doc.alloc_id(), members)];
            let children = keys.into_iter().map(|key| Arc::new(Node { opacity: 0.5, ..key })).collect();
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
            let id = doc.alloc_id();
            let mut blend = Node::new(id, NodeKind::Blend { children, spec });
            blend.knockout = Knockout::On;
            blend.appearance.effects.push(vectorcraft_effects::new_effect(vectorcraft_effects::EXTRUDE, &serde_json::json!({})).unwrap());
            doc.insert(doc.default_layer(), usize::MAX, blend).unwrap();

            assert!(!place_repainted_instances(&mut doc, true).placement_limited);
            let group = doc.node(id).unwrap();
            assert!(matches!(group.kind, NodeKind::Group { .. }), "{:?}", group.kind);
            assert_eq!(group.knockout, want, "with an image: {with_picture}");
        }
    }

    #[test]
    fn rejected_patterns_do_not_remeasure_unrelated_art() {
        use craft_geom::shapes;
        use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, PatternDef, RepeatKind, RepeatSpec, Symbol};

        fn checked_summaries(unrelated: usize) -> usize {
            let mut doc = Document::new(100.0, 100.0);
            let shape = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
            let base = shape(doc.alloc_id());
            let art = depth_chain(&mut doc, base, MAX_DRAWN_DEPTH - 5);
            let mut repeat = RepeatSpec::repeater(vec![Arc::new(art)], Arc::new(shape(doc.alloc_id())));
            let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("grid") };
            grid.clipped = false;
            grid.backdrop.colorizer = BackdropMode::BackdropContent;
            for i in 0..16 {
                let name = format!("Pattern {i}");
                let art = Node::new(doc.alloc_id(), NodeKind::Repeat(repeat.clone()));
                doc.patterns.push(PatternDef::new(&name, vec![Arc::new(art)]));
                let mut user = shape(doc.alloc_id());
                user.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint(&name));
                let outer = format!("Outer {i}");
                doc.patterns.push(PatternDef::new(&outer, vec![Arc::new(user)]));
                let mut user = shape(doc.alloc_id());
                user.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint(&outer));
                doc.insert(doc.default_layer(), usize::MAX, user).unwrap();
            }
            for i in 0..unrelated {
                let art = Arc::new(shape(doc.alloc_id()));
                doc.symbols.push(Symbol { dynamic: false, name: format!("Unrelated {i}"), art });
            }
            let mut placing = Placing {
                holders: HashSet::new(),
                overprint_black: true,
                heights: PlacementDepth::of(&doc),
                budget: 1000,
                generation_left: usize::MAX,
                limited: false,
                undistorted: false,
                art_left_out: false,
            };
            depth::SUMMARIES.with(|count| count.set(0));
            let roots = placing.heights.definition_roots().to_vec();
            assert!(!placing.definitions(&mut doc, &roots));
            assert!(placing.limited);
            assert_eq!(placing.budget, 1000);
            depth::SUMMARIES.with(std::cell::Cell::get)
        }

        assert_eq!(checked_summaries(128), checked_summaries(0));
    }

    #[test]
    fn rejected_definition_generation_is_charged_across_rollbacks() {
        use craft_geom::shapes;
        use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, PatternDef, RepeatKind, RepeatSpec};

        let mut doc = Document::new(100.0, 100.0);
        let shape = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        let base = shape(doc.alloc_id());
        let deep = depth_chain(&mut doc, base, MAX_DRAWN_DEPTH - 5);
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(deep)], Arc::new(shape(doc.alloc_id())));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("grid") };
        grid.clipped = false;
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        let rejected = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(repeat.clone())));
        let cost = vectorcraft_effects::expanded_live_group_bounded(Some(&doc), &rejected, usize::MAX).unwrap().1;
        doc.patterns.push(PatternDef::new("Rejected", vec![Arc::clone(&rejected)]));
        let mut user = shape(doc.alloc_id());
        user.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Rejected"));
        doc.patterns.push(PatternDef::new("Outer", vec![Arc::new(user)]));
        let mut user = shape(doc.alloc_id());
        user.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Outer"));
        doc.insert(doc.default_layer(), usize::MAX, user).unwrap();
        let independent = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(repeat)));
        doc.patterns.push(PatternDef::new("Independent", vec![Arc::clone(&independent)]));

        let mut placing = Placing {
            holders: HashSet::new(),
            overprint_black: true,
            heights: PlacementDepth::of(&doc),
            budget: cost as i128,
            generation_left: cost,
            limited: false,
            undistorted: false,
            art_left_out: false,
        };
        assert!(!placing.definitions(&mut doc, &[DefinitionRoot::Pattern(0, 0)]));
        assert_eq!(placing.budget, cost as i128, "discarded art does not take retained capacity");
        assert!(Arc::ptr_eq(&doc.patterns[0].art[0], &rejected));
        assert!(!placing.definitions(&mut doc, &[DefinitionRoot::Pattern(2, 0)]), "earlier discarded art used the generation allowance");
        assert!(Arc::ptr_eq(&doc.patterns[2].art[0], &independent));
        assert!(placing.limited);
        placing.generation_left = cost;
        assert!(placing.definitions(&mut doc, &[DefinitionRoot::Pattern(2, 0)]), "the independent art fits with generation capacity");
    }

    fn sampled_definition<'a>(doc: &'a mut Document, inline: bool, name: &str) -> &'a mut Arc<Node> {
        if inline { &mut doc.symbols.iter_mut().find(|s| s.name == name).unwrap().art } else { &mut doc.patterns[0].art[0] }
    }

    fn check_definition_placement(inline: bool, fits: bool, independent: bool, siblings: usize) {
        check_definition_placement_case(inline, fits, independent, siblings, 1, false);
    }

    fn assert_placement_preserves_siblings(doc: &mut Document, inline: bool, name: &str, deep: &Arc<Node>, siblings: usize, rejected: usize) {
        let (expected_live, live, placed) = if siblings > 0 {
            let root = sampled_definition(doc, inline, name);
            let (live, placed) = Arc::make_mut(root).children_mut().unwrap().split_at_mut(rejected);
            assert!(live.iter().all(|n| matches!(n.kind, NodeKind::Repeat(_))));
            assert!(placed.iter().all(|n| matches!(n.kind, NodeKind::Group { .. })));
            (&deep.children().unwrap()[0], &live[0], &mut placed[0])
        } else if inline {
            let (safe, other) = doc.symbols.split_last_mut().unwrap();
            (deep, &other[other.len() - 2].art, &mut safe.art)
        } else {
            let (too_deep, safe) = doc.patterns.split_at_mut(1);
            (deep, &too_deep[0].art[0], &mut safe[0].art[0])
        };
        assert!(Arc::ptr_eq(expected_live, live), "the too-deep art stays live");
        assert!(matches!(placed.kind, NodeKind::Group { .. }));
        OverprintBlack::default().apply_deep(placed, &[]);
        assert!(placed.children().unwrap()[0].has_overprint(), "the placed black override overprints");
    }

    fn check_definition_placement_case(inline: bool, fits: bool, independent: bool, siblings: usize, rejected: usize, unused: bool) {
        use craft_geom::shapes;
        use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, PatternDef, RepeatKind, RepeatSpec, Symbol};

        let same_root = siblings > 0;
        let mut doc = Document::new(100.0, 100.0);
        let shape = |id, size| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art());
        let instance = |id, symbol| Node::new(id, NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
        let base = shape(doc.alloc_id(), 10.0);
        let art = depth_chain(&mut doc, base, MAX_DRAWN_DEPTH - 4 - usize::from(fits) - usize::from(same_root));
        let mut spec = RepeatSpec::repeater(vec![Arc::new(art)], Arc::new(shape(doc.alloc_id(), 20.0)));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("grid") };
        grid.clipped = false;
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        let repeat = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(spec)));
        let repeat = if same_root { Arc::new(Node::group(doc.alloc_id(), vec![repeat])) } else { repeat };
        let name = "Sampled";
        let user = if inline {
            doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: repeat });
            let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "\u{FFFC}", vectorcraft_doc::CharStyle::default());
            text.runs[0].inline = Some(vectorcraft_doc::InlineArt::new(name));
            Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
        } else {
            let mut pattern = PatternDef::new(name, vec![repeat]);
            pattern.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
            doc.patterns.push(pattern);
            let mut user = shape(doc.alloc_id(), 20.0);
            user.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint(name));
            user
        };
        doc.insert(doc.default_layer(), usize::MAX, user).unwrap();
        if unused {
            let mut user = shape(doc.alloc_id(), 20.0);
            user.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint(name));
            let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(user)]))]));
            doc.symbols.push(Symbol { dynamic: false, name: "Unused".into(), art });
        }
        let heights = PlacementDepth::of(&doc);
        let old_depth = heights.deepest(&doc, &doc.layers[0], 1);
        assert_eq!(old_depth, MAX_DRAWN_DEPTH + usize::from(!fits));
        let mut placing = Placing {
            holders: HashSet::new(),
            overprint_black: true,
            heights,
            budget: 1000,
            generation_left: usize::MAX,
            limited: false,
            undistorted: false,
            art_left_out: false,
        };
        let place = |placing: &mut Placing, doc: &mut Document| placing.definitions(doc, &test_definition_roots(doc, inline));
        if independent {
            use vectorcraft_color::{Color, Paint};
            use vectorcraft_doc::symbol_overrides::SymbolOverride;

            // Let the deep placement exhaust the budget initially. Its rejection must give
            // the independent definition a chance even if it could not stage on the first try.
            let deep = if inline { doc.symbols.last().unwrap().art.clone() } else { doc.patterns[0].art[0].clone() };
            assert!(placing.subtree(&doc, &deep, Some(1)).is_some());
            let budget = 1000 - placing.budget + siblings as i128;
            placing.budget = budget;
            let source = Arc::new(shape(doc.alloc_id(), 10.0));
            doc.symbols.push(Symbol { name: "Source".into(), dynamic: true, art: source });
            let mut painted = instance(doc.alloc_id(), "Source".into());
            painted
                .extras_mut()
                .symbol_overrides
                .push(SymbolOverride { fill: Some(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))), ..Default::default() });
            let painted = Arc::new(painted);
            if same_root {
                let others: Vec<_> = (1..siblings)
                    .map(|_| {
                        let mut copy = (*painted).clone();
                        copy.id = doc.alloc_id();
                        Arc::new(copy)
                    })
                    .collect();
                let rejected_siblings: Vec<_> = (1..rejected)
                    .map(|_| {
                        let mut copy = (*deep.children().unwrap()[0]).clone();
                        copy.id = doc.alloc_id();
                        Arc::new(copy)
                    })
                    .collect();
                let root = sampled_definition(&mut doc, inline, name);
                let children = Arc::make_mut(root).children_mut().unwrap();
                children.extend(rejected_siblings);
                children.push(painted);
                children.extend(others);
            } else if inline {
                doc.symbols.push(Symbol { name: "Independent".into(), dynamic: false, art: painted });
            } else {
                doc.patterns.push(PatternDef::new("Independent", vec![painted]));
            }
            placing.heights = PlacementDepth::of(&doc);
            let changed = place(&mut placing, &mut doc);
            assert!(changed, "the independent definition is still placed");
            assert!(placing.limited, "the depth refusal stays reportable");
            assert_placement_preserves_siblings(&mut doc, inline, name, &deep, siblings, rejected);
            assert_eq!(placing.budget, budget - siblings.max(1) as i128, "only the accepted placement spends budget");
            assert_eq!(placing.heights.deepest(&doc, &doc.layers[0], 1), old_depth);
            assert_eq!(PlacementDepth::of(&doc).deepest(&doc, &doc.layers[0], 1), old_depth);
            return;
        }
        assert_eq!(place(&mut placing, &mut doc), fits);
        assert_eq!(placing.limited, !fits);
        assert_eq!(placing.heights.deepest(&doc, &doc.layers[0], 1), old_depth);
        assert_eq!(PlacementDepth::of(&doc).deepest(&doc, &doc.layers[0], 1), old_depth);
        assert_eq!(placing.budget < 1000, fits);
        if fits {
            assert!(place(&mut placing, &mut doc), "the next pass places a symbol colored by the Repeater");
            assert_eq!(placing.heights.deepest(&doc, &doc.layers[0], 1), MAX_DRAWN_DEPTH);
            assert!(!placing.limited);
        }
    }
    #[test]
    fn review_print_repeater_placement_respects_visibility_depth_and_budget() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, NodeId, RepeatKind, RepeatSpec};
        let doc = Document::new(100.0, 100.0);
        let square = |id, size| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art()));
        let mut spec = RepeatSpec::repeater(vec![square(1, 10.0)], square(2, 20.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("grid") };
        grid.backdrop.colorizer = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
        let mut n = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(spec)));
        let mut placing = Placing {
            holders: HashSet::new(),
            overprint_black: true,
            heights: PlacementDepth::of(&doc),
            budget: 0,
            generation_left: usize::MAX,
            limited: false,
            undistorted: false,
            art_left_out: false,
        };
        assert!(placing.subtree(&doc, &n, Some(1)).is_none());
        assert!(placing.limited, "a sampled Repeater left live must flag the placement limit");
        placing.limited = false;
        placing.budget = i128::from(vectorcraft_doc::MAX_SYMBOL_NODES);
        assert!(placing.subtree(&doc, &n, Some(vectorcraft_doc::depth::MAX_DRAWN_DEPTH + 1)).is_none());
        assert!(placing.limited, "a depth refusal must flag the placement limit");
        assert!(placing.subtree(&doc, &n, Some(1)).is_some());
        let outer = Arc::new(Node::new(NodeId(4), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::clone(&n)], 0.0, 0.0))));
        placing.budget = 1;
        assert!(placing.subtree(&doc, &outer, Some(1)).is_none());
        assert_eq!(placing.budget, 1, "refusing the enclosing layout spends no budget");
        placing.budget = i128::from(vectorcraft_doc::MAX_SYMBOL_NODES);
        let placed = placing.subtree(&doc, &outer, Some(1)).unwrap();
        let first = &placed.children().unwrap()[0].children().unwrap()[0];
        assert!(matches!(first.kind, NodeKind::Repeat(_)), "the enclosing Grid Repeat is evaluated first");
        Arc::make_mut(&mut n).visible = false;
        placing.limited = false;
        assert!(placing.subtree(&doc, &n, Some(1)).is_none());
        assert!(!placing.limited, "hidden art needs no placement");
    }

    #[test]
    fn review_print_hidden_repeat_source_does_not_spend_placement_budget() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, NodeId, RepeatKind, RepeatSpec};
        let doc = Document::new(100.0, 100.0);
        let square = |id, size| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art()));
        let mut spec = RepeatSpec::repeater(vec![square(1, 10.0)], square(2, 20.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("grid") };
        grid.backdrop.colorizer = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
        let mut hidden = Node::new(NodeId(3), NodeKind::Repeat(spec));
        hidden.visible = false;
        let hidden = Arc::new(hidden);
        let outer = Arc::new(Node::new(NodeId(4), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::clone(&hidden), square(5, 20.0)], 0.0, 0.0))));
        for budget in [0, i128::from(vectorcraft_doc::MAX_SYMBOL_NODES)] {
            let mut placing = Placing {
                holders: HashSet::new(),
                overprint_black: true,
                heights: PlacementDepth::of(&doc),
                budget,
                generation_left: usize::MAX,
                limited: false,
                undistorted: false,
                art_left_out: false,
            };
            assert!(placing.subtree(&doc, &outer, Some(1)).is_none());
            assert!(!placing.limited, "a hidden Repeat source cannot require placement");
            assert_eq!(placing.budget, budget);
        }
        let blend = Node::new(
            NodeId(6),
            NodeKind::Blend {
                children: vec![hidden, square(5, 20.0)],
                spec: Box::new(vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(3), ..Default::default() }),
            },
        );
        assert!(vectorcraft_doc::live::expand_live(&blend).iter().any(|n| n.visible && colors_repeater_copies(n)));
        assert!(holds_repaint(&doc, &blend, &HashSet::new(), false), "a Blend step can make its hidden key visible");
    }

    /// Separations place a blend whose key holds a stained symbol as a plain group. The first step
    /// between that key, a clipping group, and a path is the clipping group with the path's fill as
    /// its own, which is art in the group placed. With room for one object less, the blend stays live
    /// and the limit is flagged.
    #[test]
    fn the_paint_of_a_placed_blends_steps_is_made_within_the_placement_budget() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, NodeId, Symbol};
        let mut doc = Document::new(200.0, 40.0);
        let square = |id: u64, x: f64, fill: Paint| {
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), Appearance::basic(fill, Paint::None, 0.0)))
        };
        doc.symbols.push(Symbol { name: "Square".into(), dynamic: false, art: square(901, 10.0, Paint::solid(Color::gray(0.5))) });
        let mut stained = Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        stained.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let mut window = Node::group(NodeId(903), vec![square(904, 10.0, Paint::None), Arc::new(stained)]);
        window.set_clips(true);
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let children = vec![Arc::new(window), square(905, 150.0, blue.clone())];
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        let blend = Arc::new(Node::new(NodeId(906), NodeKind::Blend { children, spec }));
        let place = |room: usize| {
            let mut placing = Placing {
                holders: HashSet::new(),
                overprint_black: true,
                heights: PlacementDepth::of(&doc),
                budget: i128::from(vectorcraft_doc::MAX_SYMBOL_NODES),
                generation_left: room,
                limited: false,
                undistorted: false,
                art_left_out: false,
            };
            let placed = placing.subtree(&doc, &blend, Some(1));
            (placed, room - placing.generation_left, placing.limited)
        };
        let (placed, spent, limited) = place(1000);
        assert!(!limited);
        let placed = placed.unwrap();
        let step = &placed.children().unwrap()[1];
        assert!(!vectorcraft_effects::has_plain_group_paint(step), "the step has no fill left of its own");
        assert!(step.children().unwrap().iter().any(|c| c.appearance.fill_paint() == blue), "its fill is art among its members");
        let (placed, _, limited) = place(spent);
        assert!(placed.is_some() && !limited, "the blend and the paint of its steps fit exactly");
        let (placed, _, limited) = place(spent - 1);
        assert!(placed.is_none() && limited);
    }

    /// Separations place an envelope around a stained symbol as a plain group. A placed file in it shows its
    /// baked art where that fits, and the art that the file holds with room for one object less, and where only
    /// the baked art draws too deep. Only where neither will do does the envelope stay live and flag the limit.
    #[test]
    fn a_placed_envelope_shows_the_baked_art_of_a_file_where_it_fits() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
        use vectorcraft_doc::{Appearance, NodeId, Symbol};
        const KEY: &str = "print-envelope-in-room";
        let square = |id: u64, x: f64| {
            let fill = Appearance::basic(Paint::solid(Color::gray(0.5)), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)), fill))
        };
        let squares = |n: usize| Node::group(NodeId(901), vec![square(902, 10.0); n]);
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { name: "Square".into(), dynamic: false, art: square(903, 60.0) });
        let mut stained = Node::new(NodeId(904), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        stained.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let file = crate::tests::placed_file(&mut doc, KEY, squares(1), Rect::new(0.0, 0.0, 50.0, 50.0), Affine::IDENTITY);
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(file), Arc::new(stained)],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: EnvelopeOptions { distort_appearance: true, ..Default::default() },
            fidelity: 50.0,
            editing: false,
        };
        doc.insert(doc.default_layer(), 0, Node::new(NodeId(905), envelope)).unwrap();
        let mut doc = doc.with_placed_art().into_owned();
        // Inside 20 groups, one in another.
        doc.bake_placed_art(KEY, (0..20).fold(squares(40), |art, at| Node::group(NodeId(910 + at), vec![Arc::new(art)])));
        let envelope = doc.layers[0].children().unwrap()[0].clone();
        // The objects placed, if any, what they cost, and whether the limit is flagged.
        let place = |level: usize, room: usize| {
            let mut placing = Placing {
                holders: HashSet::new(),
                overprint_black: true,
                heights: PlacementDepth::of(&doc),
                budget: i128::from(vectorcraft_doc::MAX_SYMBOL_NODES),
                generation_left: room,
                limited: false,
                undistorted: false,
                art_left_out: false,
            };
            let placed = placing.subtree(&doc, &envelope, Some(level)).map(|n| n.count());
            (placed, room - placing.generation_left, placing.limited)
        };
        let (baked, cost, limited) = place(1, 10_000);
        assert!(baked > Some(40) && !limited, "{baked:?}");
        assert_eq!(place(1, cost), (baked, cost, false));
        let (own, own_cost, limited) = place(1, cost - 1);
        assert!(own.is_some() && own < baked && own_cost < cost && !limited, "{own:?} of {baked:?}");
        let (none, _, limited) = place(1, own_cost - 1);
        assert_eq!((none, limited), (None, true));
        assert_eq!(place(MAX_DRAWN_DEPTH - 10, 10_000), (own, own_cost, false), "the baked art draws too deep");
        let (none, _, limited) = place(MAX_DRAWN_DEPTH, 10_000);
        assert_eq!((none, limited), (None, true), "all the art draws too deep");
    }

    #[test]
    fn review_print_flags_symbol_refused_after_sampled_repeat() {
        use craft_geom::shapes;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
        use vectorcraft_doc::symbol_overrides::SymbolOverride;
        use vectorcraft_doc::{Appearance, NodeId, RepeatKind, RepeatSpec, Symbol};

        let square = |id, size| {
            Arc::new(Node::path(
                NodeId(id),
                shapes::rectangle(Rect::new(0.0, 0.0, size, size)),
                Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
            ))
        };
        let mut spec = RepeatSpec::repeater(vec![square(1, 10.0)], square(2, 20.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("grid") };
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        grid.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(100.0), vec![[255, 0, 0]]).unwrap()));
        let repeat = Arc::new(Node::new(NodeId(3), NodeKind::Repeat(spec)));
        let mut instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Ink".into(), xf: Affine::IDENTITY });
        instance
            .extras_mut()
            .symbol_overrides
            .push(SymbolOverride { fill: Some(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))), ..Default::default() });
        let instance = Arc::new(instance);
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { dynamic: true, name: "Ink".into(), art: square(5, 10.0) });
        let repeat_cost = vectorcraft_effects::expanded_live_group_bounded(Some(&doc), &repeat, usize::MAX).unwrap().1 as u64;
        assert!(repeat_cost > 1, "the Repeater generates copies");
        let group = Arc::new(Node::group(NodeId(6), vec![repeat, instance]));
        let mut placing = Placing {
            holders: HashSet::new(),
            overprint_black: true,
            heights: PlacementDepth::of(&doc),
            budget: i128::from(repeat_cost),
            generation_left: usize::MAX,
            limited: false,
            undistorted: false,
            art_left_out: false,
        };
        let placed = placing.subtree(&doc, &group, Some(1)).unwrap();
        let children = placed.children().unwrap();
        assert!(matches!(children[0].kind, NodeKind::Group { .. }));
        assert!(matches!(children[1].kind, NodeKind::SymbolInstance { .. }));
        assert!(placing.limited, "the remaining black override may knock out the cyan plate");

        placing.budget = i128::from(repeat_cost) + 1;
        placing.limited = false;
        let placed = placing.subtree(&doc, &group, Some(1)).unwrap();
        assert!(matches!(placed.children().unwrap()[1].kind, NodeKind::Group { .. }));
        assert!(!placing.limited, "a budget that fits both placements needs no warning");
    }

    #[test]
    fn removing_the_last_pattern_use_releases_capacity_for_the_next_placement() {
        use craft_geom::shapes;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
        use vectorcraft_doc::symbol_overrides::SymbolOverride;
        use vectorcraft_doc::{Appearance, PatternDef, RepeatKind, RepeatSpec, Symbol};

        let mut doc = Document::new(100.0, 100.0);
        let mut square = |size| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art());
        let tile = Arc::new(square(8.0));
        let mut source = square(10.0);
        source.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        let boundary = Arc::new(square(20.0));
        let pieces: Vec<_> = (0..16).map(|_| Arc::new(square(10.0))).collect();
        let definition = Arc::new(Node::group(doc.alloc_id(), pieces));
        let source_count = definition.count_with_masks();
        doc.symbols.push(Symbol { name: "Ink".into(), art: definition, dynamic: true });
        doc.patterns.push(PatternDef::new("Tile", vec![tile]));

        let mut repeat = RepeatSpec::repeater(vec![Arc::new(source)], boundary);
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("the sampled Repeater") };
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        grid.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(100.0), vec![[255, 0, 0]]).unwrap()));
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(repeat));
        let repeat_cost = vectorcraft_effects::expanded_live_group_bounded(Some(&doc), &repeat, usize::MAX).unwrap().1;
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Ink".into(), xf: Affine::IDENTITY });
        instance.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::BLACK)), ..Default::default() });
        let instance_id = instance.id;
        let layer = doc.default_layer();
        doc.insert(layer, usize::MAX, repeat).unwrap();
        doc.insert(layer, usize::MAX, instance).unwrap();
        assert!(PlacementDepth::of(&doc).definition_roots().contains(&DefinitionRoot::Pattern(0, 0)));

        let held = doc.layers[0].count_with_masks();
        assert!(source_count > held, "a failed first attempt would exhaust generation capacity");
        let limit = held + repeat_cost + source_count;
        let mut short = doc.clone();
        assert!(place_repainted_instances_bounded(&mut short, true, limit - 1).placement_limited);
        assert!(matches!(short.node(instance_id).unwrap().kind, NodeKind::SymbolInstance { .. }));
        assert!(!place_repainted_instances_bounded(&mut doc, true, limit).placement_limited);
        assert!(matches!(doc.node(instance_id).unwrap().kind, NodeKind::Group { .. }));
        assert!(PlacementDepth::of(&doc).definition_roots().is_empty());
    }

    #[test]
    fn review_print_previews_report_separation_placement_limits() {
        use craft_geom::shapes;
        use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec};

        let mut doc = Document::new(100.0, 100.0);
        let base = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        // The Repeater's copy group takes the deepest art past the drawing limit.
        let art = depth_chain(&mut doc, base, MAX_DRAWN_DEPTH - 3);
        let boundary = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        let mut spec = RepeatSpec::repeater(vec![Arc::new(art)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("grid") };
        grid.clipped = false;
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        let repeater = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        let layer = doc.default_layer().unwrap();
        assert_eq!(PlacementDepth::of(&doc).deepest(&doc, &repeater, 2), MAX_DRAWN_DEPTH + 1);
        doc.insert(Some(layer), usize::MAX, repeater).unwrap();

        let mut set = PrintSettings::default();
        let warned = |set: &PrintSettings| preview(&doc, set).unwrap().warnings.iter().any(|w| w == SEPARATION_PLACEMENT_WARNING);
        assert!(!warned(&set), "composite jobs do not place art for separations");
        set.output.mode = OutputMode::Separations;
        assert!(warned(&set), "separation preview warns when the arrangement cannot be placed");
        let opts = PrintOptions { settings: set, ..Default::default() };
        assert!(plan(&doc, &opts).unwrap().warnings.iter().any(|w| w == SEPARATION_PLACEMENT_WARNING));
    }

    /// Separations expand a Repeater with sampled colors before the PDF writer sees it, so the
    /// print job itself says that it lost its distortion.
    #[test]
    fn separations_warn_of_a_sampled_distorted_repeater_that_stays_live() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::repeater::{BackdropMode, BoundaryDistortion};
        use vectorcraft_doc::{Appearance, Effect, NodeId, RepeatKind, RepeatSpec};
        use vectorcraft_effects::{REPEATER_UNDISTORTED, with_repeater_allowance};
        let mut doc = Document::new(100.0, 100.0);
        let square = |id, size| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art()));
        let mut spec = RepeatSpec::repeater(vec![square(901, 10.0)], square(902, 50.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("grid") };
        grid.distorted = true;
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        let effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20}), visible: true }];
        grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
        let repeater = Node::new(NodeId(900), NodeKind::Repeat(spec));
        let warned = |doc: &Document, mode| {
            let mut set = PrintSettings::default();
            set.output.mode = mode;
            let opts = PrintOptions { settings: set, ..Default::default() };
            print(doc, &opts).unwrap().warnings.iter().filter(|w| *w == REPEATER_UNDISTORTED).count()
        };
        let mut tiled = doc.clone();
        let layer = doc.default_layer().unwrap();
        doc.insert(Some(layer), usize::MAX, repeater.clone()).unwrap();
        for mode in [OutputMode::Composite, OutputMode::Separations] {
            assert_eq!(warned(&doc, mode), 0, "{mode:?}: the Repeater fits in the allowance");
            assert_eq!(with_repeater_allowance(0, || warned(&doc, mode)), 1, "{mode:?}: the Repeater prints undistorted");
        }
        // In the art of a pattern that prints, and not in one that no object uses.
        tiled.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(repeater)]));
        let mut shape = Node::path(NodeId(910), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default_art());
        let layer = tiled.default_layer().unwrap();
        tiled.insert(Some(layer), usize::MAX, shape.clone()).unwrap();
        assert_eq!(with_repeater_allowance(0, || warned(&tiled, OutputMode::Separations)), 0, "an unused pattern prints nothing");
        shape.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        *tiled.node_mut(NodeId(910)).unwrap() = shape;
        assert_eq!(with_repeater_allowance(0, || warned(&tiled, OutputMode::Separations)), 1, "the pattern's Repeater prints undistorted");
    }

    /// Object `id`, a square with its top-left corner at the origin.
    fn square_at_origin(id: u64, size: f64) -> Node {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, size, size));
        Node::path(vectorcraft_doc::NodeId(id), path, vectorcraft_doc::Appearance::default_art())
    }

    /// Object `id` of `doc`, the placed file `key` with one square that an effect moves.
    fn file_with_an_effect(doc: &mut Document, key: &str, id: u64) -> Node {
        let mut moved = square_at_origin(902, 10.0);
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20}), visible: true };
        moved.appearance.effects.push(effect);
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("placed.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = vectorcraft_doc::ImageBlob::new("application/json", vec![48]);
        let art = Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(moved)]);
        let read = (Document::new(100.0, 100.0), art, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0));
        vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), read);
        doc.images.insert(key.into(), blob);
        Node::new(vectorcraft_doc::NodeId(id), NodeKind::PlacedDocument(Box::new(placed)))
    }

    /// `doc` where baking made 1,000 objects of its placed file `key`.
    fn with_a_large_baked_file(doc: &Document, key: &str) -> Document {
        let mut doc = doc.with_placed_art().into_owned();
        let squares = (0..1000).map(|i| Arc::new(square_at_origin(1000 + i, 5.0))).collect();
        doc.bake_placed_art(key, Node::group(vectorcraft_doc::NodeId(0), squares));
        doc
    }

    /// Separations expand an envelope that holds a recolored symbol instance. A placed file in it whose baked art
    /// does not fit is expanded as the file has it, and the job says that its effects can be missing.
    #[test]
    fn separations_warn_of_placed_file_effects_that_do_not_fit() {
        use craft_geom::Affine;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::symbol_overrides::SymbolOverride;
        use vectorcraft_doc::{EnvelopeKind, NodeId, Symbol};
        const KEY: &str = "separated-file-effects";
        let mut doc = Document::new(100.0, 100.0);
        doc.raise_next_id(10_000);
        doc.symbols.push(Symbol { name: "Ink".into(), dynamic: true, art: Arc::new(square_at_origin(900, 10.0)) });
        let mut instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Ink".into(), xf: Affine::IDENTITY });
        instance.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::BLACK)), ..Default::default() });
        let file = file_with_an_effect(&mut doc, KEY, 903);
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(Node::group(NodeId(904), vec![Arc::new(file), Arc::new(instance)]))],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: vectorcraft_doc::live::EnvelopeOptions { distort_appearance: true, ..Default::default() },
            fidelity: 50.0,
            editing: false,
        };
        doc.insert(doc.default_layer(), 0, Node::new(NodeId(905), envelope)).unwrap();
        // Baking made more objects than the smaller limit below.
        let doc = with_a_large_baked_file(&doc, KEY);
        let warnings = |limit| {
            let mut placed = doc.clone();
            let losses = place_repainted_instances_bounded(&mut placed, true, limit);
            assert!(matches!(placed.node(NodeId(905)).unwrap().kind, NodeKind::Group { .. }), "expanded within {limit}");
            losses.warnings()
        };
        assert_eq!(warnings(1_000_000), Vec::<String>::new(), "the baked art fits");
        assert_eq!(warnings(900), [vectorcraft_effects::ART_LEFT_OUT], "the file shows its own art");
    }

    /// The art of a pattern that would draw too deep once it is expanded stays as it is, so what the refused art
    /// lost gives no warning. The same Repeater in a pattern with less depth is expanded, and warns.
    #[test]
    fn a_refused_pattern_gives_no_warning_of_what_its_art_lost() {
        use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
        use vectorcraft_doc::repeater::{BackdropMode, BoundaryDistortion};
        use vectorcraft_doc::{Effect, PatternDef, RepeatKind, RepeatSpec};
        for (depth, fits) in [(3, true), (MAX_DRAWN_DEPTH - 1, false)] {
            let mut doc = Document::new(100.0, 100.0);
            doc.raise_next_id(10_000);
            let deep = depth_chain(&mut doc, square_at_origin(900, 10.0), depth);
            let mut spec = RepeatSpec::repeater(vec![Arc::new(deep)], Arc::new(square_at_origin(904, 20.0)));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("the sampled Repeater") };
            grid.distorted = true;
            grid.backdrop.colorizer = BackdropMode::BackdropContent;
            let effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20}), visible: true }];
            grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
            let repeat = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(spec)));
            doc.patterns.push(PatternDef::new("Tile", vec![repeat]));
            let mut user = square_at_origin(905, 20.0);
            user.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
            doc.insert(doc.default_layer(), 0, user).unwrap();

            let losses = place_repainted_instances_bounded(&mut doc, true, 100_000);
            assert_eq!(matches!(doc.patterns[0].art[0].kind, NodeKind::Group { .. }), fits, "the pattern is expanded at depth {depth}");
            assert_eq!((losses.undistorted, losses.placement_limited), (fits, !fits), "depth {depth}");
        }
    }

    #[test]
    fn postscript_separations_warn_of_a_distorted_repeater_in_an_overprinting_tile() {
        use craft_geom::{Affine, shapes};
        use vectorcraft_doc::repeater::BoundaryDistortion;
        use vectorcraft_doc::{Appearance, Effect, PatternDef, RepeatKind, RepeatSpec, Symbol};
        use vectorcraft_effects::{REPEATER_UNDISTORTED, with_repeater_allowance};

        let mut doc = Document::new(100.0, 100.0);
        let mut square = |size| Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art()));
        let (art, boundary) = (square(10.0), square(50.0));
        doc.symbols.push(Symbol { name: "Square".into(), art, dynamic: false });
        let instance = Arc::new(Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY }));
        let mut spec = RepeatSpec::repeater(vec![instance], boundary);
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("expected a Repeater") };
        grid.distorted = true;
        let effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20}), visible: true }];
        grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
        let repeater = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(spec)));
        doc.patterns.push(PatternDef::new("Tile", vec![repeater]));
        let mut look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), vectorcraft_color::Paint::None, 0.0);
        look.fill_mut().unwrap().overprint = true;
        let painted = Node::path(doc.alloc_id(), shapes::rectangle(doc.artboards[0].rect), look);
        let mut nested = doc.clone();
        doc.insert(doc.default_layer(), 0, painted.clone()).unwrap();

        let mut opts = PrintOptions { postscript: true, ..Default::default() };
        opts.settings.output.mode = OutputMode::Separations;
        let count_warning = |warnings: &[String]| warnings.iter().filter(|w| *w == REPEATER_UNDISTORTED).count();
        with_repeater_allowance(0, || {
            let job = Job::new(&doc, &opts.settings, true).unwrap();
            assert!(matches!(job.doc.pattern("Tile").unwrap().art[0].kind, NodeKind::Repeat(_)));
            assert_eq!(count_warning(&job.warnings), 0);

            let plan = plan(&doc, &opts).unwrap();
            let art = &plan.doc.pattern("Tile.overprint").unwrap().art[0];
            assert!(matches!(art.kind, NodeKind::Group { .. }));
            assert_eq!(count_warning(&plan.warnings), 1);
        });

        // In a pattern and a symbol that no object uses, and then in the pattern of an object that prints.
        nested.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(painted.clone()), dynamic: false });
        nested.patterns.push(PatternDef::new("Outer", vec![Arc::new(painted)]));
        let mut shape = Node::path(nested.alloc_id(), shapes::rectangle(nested.artboards[0].rect), Appearance::default_art());
        nested.insert(nested.default_layer(), 0, shape.clone()).unwrap();
        let warned = |doc: &Document| with_repeater_allowance(0, || count_warning(&plan(doc, &opts).unwrap().warnings));
        assert_eq!(warned(&nested), 0, "unused definitions print nothing");
        shape.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Outer"));
        let id = shape.id;
        *nested.node_mut(id).unwrap() = shape;
        assert_eq!(warned(&nested), 1, "the Repeater in the pattern's tile prints undistorted");
    }
}
