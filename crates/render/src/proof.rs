//! Soft proofing (View → Proof Colors), Overprint Preview and Separations Preview.
//!
//! * **Proof Colors** post-processes the rendered frame: every pixel goes display sRGB → proof
//!   space (CMYK press or RGB/colour-blindness simulation) → display, through a cached 17³ LUT.
//!   With Preserve CMYK or RGB Numbers ([`preserves`]) each color of an RGB document is proofed
//!   from its own numbers as it is painted instead ([`crate::ink::Ink::Proofed`]), and placed images
//!   from their own inks or pixels ([`plate_image`]); a CMYK document's ink planes are composed and
//!   their inks shown through the proof ([`crate::ink::compose`]).
//! * **Separations Preview** recolours the *document* before rendering: each paint colour is split
//!   into process inks (colour-managed), or a spot ink at the colour's tint when it's linked to a
//!   spot swatch (solid colours and gradient stops alike), with the process plates a gradient stop
//!   prints beside its spot ink ([`vectorcraft_color::GradientStop::plates`]). With one plate visible, it
//!   composites as grayscale ink coverage (black = 100%), then can tint the finished image in
//!   the ink's color. With several plates, the visible inks are
//!   composited through the proof profile, spots multiplied on top. Colours linked to the
//!   Registration swatch print their tint on every plate, spot plates included.
//!   Placed raster images show their pixels' process inks the same way ([`plate_image`]): a CMYK
//!   image its own inks, an RGB one its pixels separated through the color settings. They carry
//!   no spot ink; a colorized image takes its color's plates, as a fill of it does. Opaque
//!   colorized images apply each sample's darkness to their source color before mapping plates. An image
//!   placed from a DCS file shows its own plates, spot plates included ([`plates_shown`]).
//!   A spot ink that only a placed file has shows on a plate of its own, as printed separations
//!   write it ([`placed_plates`]).
//! * **Overprint Preview** (and Separations Preview, which implies it): fills and strokes that
//!   overprint ([`vectorcraft_doc::FillLayer::overprint`], characters' too) are drawn with
//!   Darken, which approximates their inks printing over the inks below: a zero ink lets the
//!   inks below show through, where a knockout would replace them.
//!
//! The app's current view state lives in [`view`] / [`set_view`]; the canvas copies it into
//! [`crate::RenderOptions`] with [`active_proof`] and [`overprint_preview_on`].

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};

use vectorcraft_brush::BrushLookup;
use vectorcraft_brush::serde_json::{Map, Value};
use vectorcraft_color::cms::{self, Cms, CmykLut, PROCESS_PLATES, ProofLut, lab};
pub use vectorcraft_color::cms::{Intent, ProofSetup, ProofTarget};
use vectorcraft_color::{BlendMode, Color, GradientKind, GradientStop, Paint, Swatch, SwatchGroup};
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
pub use vectorcraft_doc::inks::{Inks, Link, Plate, inks, map_document_colors, map_node_colors, plate_names, plates, spot_color};
use vectorcraft_doc::inks::{StopPlates, map_node_inks, node_blends_on_spot_ink, stop_inks};
use vectorcraft_doc::live::shows_hidden_members;
use vectorcraft_doc::overprint::{
    DiscardWhite, InklessOverprints, OverprintJudge, PaintJudge, any_overprints, clear_overprints, darken_overprints, draws_from_paints,
    follows_strokes, knockout_shape_of, knocks_out_as_painted, leave_out_item, leave_out_paint_of, over_its_knockout_shape, over_knockout_shape,
};
use vectorcraft_doc::pattern::MAX_TILE_DEPTH;
pub use vectorcraft_doc::placed_document::PlacedFiles;
use vectorcraft_doc::placed_document::{PlacedBrushIdentity, PlacedInputs, PlacedScan, PlacedSources, reads_revision};
use vectorcraft_doc::symbol_overrides::{art_effects, changed_parts, instance_art, keep_plate_paints};
use vectorcraft_doc::{
    AppearanceItem, Document, ImageBlob, Knockout, MAX_INLINE_DEPTH, Node, NodeId, NodeKind, Shared, StrokeLayer, SymbolNineSlice,
};
use vello_cpu::Pixmap;
use vello_cpu::color::PremulRgba8;

use crate::RenderOptions;
use crate::blobs::lookup;
use crate::images::{self, ImageKey};
use crate::node_checks::{HeldThreeD, ThreeDDefinitions, drawn_through_art, has_three_d, type_path_has_three_d};

/// Whether overprinting shows: Overprint Preview, or Separations Preview (which implies it).
/// Both prepare each placed file as they prepare the document ([`prepare`]).
pub(crate) fn overprints(opts: &RenderOptions) -> bool {
    opts.overprint_preview || separates(opts)
}

/// Whether Separations Preview shows.
pub(crate) fn separates(opts: &RenderOptions) -> bool {
    opts.proof.as_ref().is_some_and(|p| p.separations.is_some())
}

/// The options with the visible plates that `doc`, the document drawn, has: each of its plates when
/// every plate shows ([`ProofSetup::every_plate`]), else those listed, without the spot plates carried
/// over from a document that defined them. The preview panel and the renderer then count the same
/// visible plates when deciding whether one plate is soloed. `None` when `opts` lists them already.
pub(crate) fn document_separations(doc: &Document, opts: &RenderOptions) -> Option<RenderOptions> {
    let proof = opts.proof.as_ref()?;
    let visible = proof.separations.as_ref()?;
    if proof.every_plate {
        if plate_names(doc).eq(visible.iter().map(String::as_str)) {
            return None;
        }
        let mut adjusted = opts.clone();
        if let Some(visible) = adjusted.proof.as_mut().and_then(|proof| proof.separations.as_mut()) {
            *visible = plate_names(doc).map(str::to_string).collect();
        }
        return Some(adjusted);
    }
    let available = |name: &str| PROCESS_PLATES.contains(&name) || spot_color(doc, name).is_some();
    if visible.iter().all(|name| available(name)) {
        return None;
    }
    let mut adjusted = opts.clone();
    if let Some(visible) = adjusted.proof.as_mut().and_then(|proof| proof.separations.as_mut()) {
        visible.retain(|name| available(name));
    }
    Some(adjusted)
}

/// A plate list and the state of the placed files when it was collected.
pub struct PlacedPlates {
    pub plates: Vec<Plate>,
    /// False if a placed file could not be read or was past the limits on nested files.
    pub complete: bool,
    /// A number for each file placed in the document that was not read in full
    /// ([`vectorcraft_doc::placed_document::PlacedSwatches::unread`]).
    pub unread: Vec<u64>,
    /// How the scan of each file of [`Self::unread`] ended, in the same order.
    pub unread_scans: Vec<PlacedScan>,
    /// A number for each file that was read, those placed in other files included
    /// ([`vectorcraft_doc::placed_document::PlacedSwatches::read`]).
    pub read: Vec<u64>,
    reads: u64,
    sources: PlacedSources,
}

impl PlacedPlates {
    /// The document's own plates, with no placed file looked in.
    fn own(doc: &Document, complete: bool, reads: u64) -> Self {
        Self {
            plates: plates(doc),
            complete,
            unread: Vec::new(),
            unread_scans: Vec::new(),
            read: Vec::new(),
            reads,
            sources: PlacedSources::default(),
        }
    }

    /// Whether every preview-only source had its full bytes available at the end of the scan.
    pub fn has_full_bytes(&self) -> bool {
        self.sources.has_full_bytes()
    }

    /// Which placed files were not read in full, and which preview-only sources had their full bytes
    /// available: it changes when a file read later draws in place of its preview, also when it adds
    /// no plate.
    pub fn read_state(&self) -> (Vec<u64>, Vec<bool>) {
        (self.unread.clone(), self.sources.cached())
    }

    /// Whether the list still reflects the placed files for the same document and scan mode.
    pub fn is_current(&self) -> bool {
        placed_scan_is_current(self.reads, self.complete, &self.sources)
    }
}

fn placed_scan_is_current(reads: u64, complete: bool, sources: &PlacedSources) -> bool {
    // A complete scan survives parsed-file eviction while its preview-only sources still have the same bytes available,
    // until a file placed in another cannot be read again.
    sources.nested_unchanged() && (reads == reads_revision() || (complete && sources.unchanged()))
}

/// The plates of `doc` with those of the spot inks that only its placed `files` have, as printed
/// separations list them. A name is one ink: the document's swatch of that name defines it, else that
/// of the first file read. When that swatch is a process color there is no spot plate of the name.
pub fn placed_plates(doc: &Document, files: PlacedFiles) -> PlacedPlates {
    let reads = reads_revision();
    if doc.images.is_empty() {
        return PlacedPlates::own(doc, true, reads);
    }
    if files == PlacedFiles::Read && !doc.may_show_placed_reads() {
        return PlacedPlates::own(doc, false, reads);
    }
    let found = vectorcraft_brush::with_placed_brushes(doc).placed_swatches(files);
    let plates = if found.swatches.is_empty() {
        plates(doc)
    } else {
        let mut joined = doc.clone();
        joined.swatches.extend(found.swatches);
        plates(&joined)
    };
    PlacedPlates {
        plates,
        complete: found.complete,
        unread: found.unread,
        unread_scans: found.unread_scans,
        read: found.read,
        reads,
        sources: found.sources,
    }
}

/// Read the `files` placed in `doc` that [`PlacedPlates::unread`] names, with the files placed in them.
/// Call `each` after scanning each named file with its number and how the scan of it and its nested files ended.
pub fn read_placed_files(doc: &Document, files: &[u64], each: &mut dyn FnMut(u64, PlacedScan)) {
    vectorcraft_brush::with_placed_brushes(doc).read_placed_files(files, each);
}

/// The swatches of a document drawn with Separations Preview joined with those of its placed files
/// ([`Document::placed_swatches`]), kept from frame to frame with what they were made from.
pub(crate) struct PlacedInks {
    /// The art, brushes and swatches of the document.
    roots: Vec<Arc<Node>>,
    library: Shared<Map<String, Value>>,
    own: Shared<Vec<Swatch>>,
    groups: Shared<Vec<SwatchGroup>>,
    /// Which placed files the scan looked in.
    files: PlacedFiles,
    /// The images and kept reads the placed files came from.
    inputs: PlacedInputs,
    /// The placed-file cache revision before the swatch scan.
    reads: u64,
    complete: bool,
    sources: PlacedSources,
    /// The files that were not read in full ([`vectorcraft_doc::placed_document::PlacedSwatches::unread`]).
    unread: Vec<u64>,
    /// The swatches of the document, then those of the placed files; `None` when these bring none.
    joined: Option<Shared<Vec<Swatch>>>,
}

#[cfg(test)]
thread_local! {
    /// How many times [`PlacedInks::scan`] looked through a document on this thread.
    pub(crate) static PLACED_INK_SCANS: Cell<usize> = const { Cell::new(0) };
}

impl PlacedInks {
    /// Look in the placed `files` of `doc` for swatches. The same swatches as those of `was` keep their
    /// allocation, which the art and tables made from them are compared by.
    fn scan(doc: &Document, files: PlacedFiles, was: Option<&Self>) -> Self {
        #[cfg(test)]
        PLACED_INK_SCANS.set(PLACED_INK_SCANS.get() + 1);
        let reads = reads_revision();
        let found = vectorcraft_brush::with_placed_brushes(doc).placed_swatches(files);
        let joined = (!found.swatches.is_empty()).then(|| {
            let mut all = doc.swatches.clone();
            all.extend(found.swatches);
            was.and_then(|k| k.joined.clone()).filter(|was| *was == all).unwrap_or(all)
        });
        Self {
            roots: doc.art_roots().cloned().collect(),
            library: doc.unknown.clone(),
            own: doc.swatches.clone(),
            groups: doc.swatch_groups.clone(),
            files,
            inputs: doc.placed_inputs(),
            reads,
            complete: found.complete,
            sources: found.sources,
            unread: found.unread,
            joined,
        }
    }

    /// The files that were not read in full, and the swatches of the placed files.
    fn brought(&self) -> (&[u64], &[Swatch]) {
        (&self.unread, self.joined.as_ref().map_or(&[][..], |all| &all[self.own.len()..]))
    }

    fn is_of(&self, doc: &Document, files: PlacedFiles) -> bool {
        self.files == files
            && Shared::ptr_eq(&self.own, &doc.swatches)
            && Shared::ptr_eq(&self.groups, &doc.swatch_groups)
            && Shared::ptr_eq(&self.library, &doc.unknown)
            && self.roots.iter().map(Arc::as_ptr).eq(doc.art_roots().map(Arc::as_ptr))
            && self.inputs.are_of(doc)
            && placed_scan_is_current(self.reads, self.complete, &self.sources)
    }
}

/// `doc` as Separations Preview draws it, with the swatches of its placed files after its own
/// ([`placed_plates`]); `None` when they bring none or the preview is off. The files looked in are
/// those that a frame with `opts` draws: a canvas frame ([`RenderOptions::progressive_placed`]) reads
/// none from disk, and its next frames take the inks of the files read in the background.
pub(crate) fn with_placed_inks(doc: &Document, opts: &RenderOptions, kept: &mut Option<PlacedInks>) -> Option<Document> {
    if doc.images.is_empty() || opts.proof.as_ref().is_none_or(|proof| proof.separations.is_none()) {
        *kept = None;
        return None;
    }
    let files = if opts.progressive_placed && !cfg!(target_arch = "wasm32") { PlacedFiles::Held } else { PlacedFiles::Drawn };
    if kept.as_ref().is_none_or(|k| !k.is_of(doc, files)) {
        *kept = Some(PlacedInks::scan(doc, files, kept.as_ref()));
    }
    let swatches = kept.as_ref()?.joined.clone()?;
    let mut joined = doc.clone();
    joined.swatches = swatches;
    Some(joined)
}

/// Whether `new` and `old` differ in placed-file swatches or in the list of files that have not
/// been read in full, in scan order. Adding, removing, or reordering an unread file counts as a
/// change even when no swatch is known. The comparison reads no files and runs only in Separations Preview.
/// `kept` is what a canvas frame kept ([`with_placed_inks`]): it answers for `old` when it was made from
/// it, and is then that of `new` for the next frame. The inks of files that a frame read stay as they are.
pub(crate) fn placed_inks_changed(old: &Document, new: &Document, opts: &RenderOptions, kept: &mut Option<PlacedInks>) -> bool {
    if !separates(opts) || (old.images.is_empty() && new.images.is_empty()) {
        return false;
    }
    let files = PlacedFiles::Held;
    let mut own = None;
    let kept = if kept.as_ref().is_none_or(|k| k.files == files) { kept } else { &mut own };
    let before = match kept.take() {
        Some(k) if k.is_of(old, files) => k,
        was => PlacedInks::scan(old, files, was.as_ref()),
    };
    if before.is_of(new, files) {
        *kept = Some(before);
        return false;
    }
    let after = PlacedInks::scan(new, files, Some(&before));
    let changed = before.brought() != after.brought();
    *kept = Some(after);
    changed
}

/// The swatches a placed file is separated with in the document that shows it, and that document's
/// Discard White Overprint.
#[derive(PartialEq)]
pub(crate) struct HostInks {
    swatches: Shared<Vec<Swatch>>,
    groups: Shared<Vec<SwatchGroup>>,
    spot_use_lab: bool,
    discard_white_overprint: bool,
}

impl HostInks {
    pub(crate) fn of(host: &Document) -> Self {
        Self {
            swatches: host.swatches.clone(),
            groups: host.swatch_groups.clone(),
            spot_use_lab: host.spot_use_lab,
            discard_white_overprint: host.setup.discard_white_overprint,
        }
    }

    /// `file`, the document of a placed file, with this Discard White Overprint, these swatches and
    /// those of its own whose name none of these has: a color linked to a name prints on the plate of
    /// the spot swatch that the document showing the file has under that name. When that swatch is a
    /// process color, the color separates as it is stored ([`inks`]), as in printed separations.
    pub(crate) fn applied_to(&self, file: &Document) -> Document {
        let own = {
            let held = self.swatches.iter().chain(self.groups.iter().flat_map(|g| &g.swatches));
            let mut names: HashSet<&str> = held.map(|w| w.name.as_str()).chain([vectorcraft_color::swatch::REGISTRATION]).collect();
            file.swatches_iter().filter(|w| names.insert(w.name.as_str())).cloned().collect::<Vec<_>>()
        };
        let mut doc = file.clone();
        doc.swatches = self.swatches.clone();
        if !own.is_empty() {
            doc.swatches.extend(own);
        }
        doc.swatch_groups = self.groups.clone();
        doc.spot_use_lab = self.spot_use_lab;
        doc.setup.discard_white_overprint = self.discard_white_overprint;
        doc
    }
}

/// Whether the frame is showing a single plate in ink color.
pub(crate) fn colored_plate(opts: &RenderOptions) -> Option<&str> {
    if !opts.color_single_plate || opts.outline {
        return None;
    }
    match opts.proof.as_ref()?.separations.as_deref()? {
        [plate] => Some(plate),
        _ => None,
    }
}

/// Whether an effect raster can reuse editing marks without painting them in the current frame.
/// `node` and the art of each symbol in it count as drawn whatever their own visibility, as
/// [`crate::Renderer::draw_forced_arc`] draws them. The objects inside keep theirs.
pub(crate) fn raster_can_hold_editor_marks(f: &crate::frame::Frame, node: &Node) -> bool {
    f.opts.outline || node_holds_marks(f, node, &mut MarkScan::new())
}

/// Whether the tiles of a pattern `paint` can hold editor marks, read with the options frame `f`
/// draws tiles with: those that show separated plates leave out guides and templates.
pub(crate) fn paint_can_hold_editor_marks(f: &crate::frame::Frame, paint: &Paint) -> bool {
    let separated = f.plates.is_some_and(|plates| plates.separation_proof().is_some());
    let opts = RenderOptions { mark_undecoded_images: f.opts.mark_undecoded_images, skip_templates: separated, ..Default::default() };
    paint_holds_marks(&crate::frame::Frame { opts: &opts, ..*f }, paint, &mut MarkScan::new())
}

/// An editor mark scan of art and the definitions it uses.
struct MarkScan {
    /// The symbols and patterns read, by the depth of pattern tiles around them. None is a
    /// definition being visited. A cycle can draw a placeholder; completed results are reused so
    /// shared symbol and pattern graphs are scanned only once at each depth.
    definitions: HashMap<(String, u32), Option<bool>>,
    /// The pattern tiles around the art being read, those the frame is drawn in included.
    tiles: u32,
}

impl MarkScan {
    fn new() -> Self {
        Self { definitions: HashMap::new(), tiles: crate::pattern::tile_depth() }
    }

    fn definition(&mut self, name: String, scan: impl FnOnce(&mut Self) -> bool) -> bool {
        let key = (name, self.tiles);
        if let Some(marks) = self.definitions.get(&key) {
            return marks.unwrap_or(true);
        }
        self.definitions.insert(key.clone(), None);
        let marks = scan(self);
        self.definitions.insert(key, Some(marks));
        marks
    }
}

fn symbol_holds_marks(f: &crate::frame::Frame, name: &str, seen: &mut MarkScan) -> bool {
    seen.definition(format!("symbol:{name}"), |seen| f.symbols.symbol(name).is_some_and(|s| node_holds_marks(f, &s.art, seen)))
}

/// A missing pattern, and one nested past [`MAX_TILE_DEPTH`] whose art gives no color, paint a gray
/// placeholder.
fn paint_holds_marks(f: &crate::frame::Frame, paint: &Paint, seen: &mut MarkScan) -> bool {
    let Paint::Pattern { pattern, .. } = paint else { return false };
    let Some(def) = f.doc.pattern(pattern) else { return true };
    if seen.tiles >= MAX_TILE_DEPTH {
        return crate::pattern::stand_in(def, f).is_none();
    }
    seen.definition(format!("pattern:{pattern}"), |seen| {
        seen.tiles += 1;
        let marks = def.art.iter().any(|art| member_holds_marks(f, art, seen));
        seen.tiles -= 1;
        marks
    })
}

/// Whether `node`, a member of a container or of pattern art, holds marks. One left out of the frame
/// holds none.
fn member_holds_marks(f: &crate::frame::Frame, node: &Node, seen: &mut MarkScan) -> bool {
    !crate::node_checks::left_out(f.opts, f.doc, node) && node_holds_marks(f, node, seen)
}

/// Whether `node`, drawn whatever its own visibility, holds marks.
fn node_holds_marks(f: &crate::frame::Frame, node: &Node, seen: &mut MarkScan) -> bool {
    let own = match &node.kind {
        NodeKind::Path { guide: true, .. } => f.opts.guide.0 != [255; 3],
        NodeKind::Layer { preview: false, template: false, .. } if f.opts.dim_templates && !f.opts.skip_templates => true,
        NodeKind::Image(_) if f.opts.mark_undecoded_images || f.opts.kept_images_only => true,
        NodeKind::PlacedDocument(_) => true,
        NodeKind::Text(_) if f.opts.highlight_substitutions => true,
        NodeKind::SymbolInstance { symbol: name, .. } => symbol_holds_marks(f, name, seen) || overrides_hold_marks(f, name, node, seen),
        _ => f.opts.trace_views && node.extras().trace.is_some() || node.drawn_children().any(|child| member_holds_marks(f, child, seen)),
    };
    own || paints_hold_marks(f, node, seen)
}

/// Whether the objects of symbol `name` that instance `inst` gives paints of its own hold marks in
/// those paints. The symbol's art as other instances show it is read by [`symbol_holds_marks`].
fn overrides_hold_marks(f: &crate::frame::Frame, name: &str, inst: &Node, seen: &mut MarkScan) -> bool {
    let overrides = &inst.extras().symbol_overrides;
    !overrides.is_empty() && f.symbols.symbol(name).is_some_and(|s| changed_parts(&s.art, overrides).any(|part| paints_hold_marks(f, &part, seen)))
}

/// Whether the fills, strokes and characters of `node` itself hold marks, without its members.
fn paints_hold_marks(f: &crate::frame::Frame, node: &Node, seen: &mut MarkScan) -> bool {
    // Type in perspective does not draw its type path ([`Node::type_path_shape`]).
    let type_path = match &node.kind {
        NodeKind::Text(t) if node.extras().perspective.is_none() => t.type_path_appearance(),
        _ => None,
    };
    appearance_holds_marks(f, &node.appearance, seen)
        || type_path.is_some_and(|appearance| appearance_holds_marks(f, appearance, seen))
        || matches!(&node.kind, NodeKind::Text(t) if t.runs.iter().any(|r| {
            paint_holds_marks(f, &r.style.fill, seen) || paint_holds_marks(f, &r.style.stroke, seen)
                || r.inline.as_ref().is_some_and(|inline| symbol_holds_marks(f, &inline.symbol, seen))
        }))
}

/// Brush pieces are generated after this scan. Their definitions can carry guides or other editing
/// marks, so a brushed stroke counts as holding marks.
fn appearance_holds_marks(f: &crate::frame::Frame, appearance: &vectorcraft_doc::Appearance, seen: &mut MarkScan) -> bool {
    appearance.painted_strokes().any(|stroke| stroke.brush.is_some())
        || appearance.items.iter().filter(|i| i.visible()).any(|i| paint_holds_marks(f, i.paint(), seen))
}

/// Whether Proof Colors sends the colors' own numbers to the device it simulates (Preserve CMYK
/// or RGB Numbers on a CMYK or RGB device, outside Separations Preview): each color is proofed as
/// it is painted ([`crate::ink::Ink::Proofed`]) and placed images from their own inks or pixels
/// ([`plate_image`]), and the drawn frame is not proofed again ([`post`]).
pub(crate) fn preserves(proof: &ProofSetup) -> bool {
    proof.preserve_numbers
        && proof.separations.is_none()
        && matches!(proof.target, ProofTarget::WorkingCmyk | ProofTarget::Cmyk(_) | ProofTarget::Rgb(_))
}

/// The proof of [`RenderOptions::proof`] when it [`preserves`] the colors' numbers.
pub(crate) fn preserving(opts: &RenderOptions) -> Option<&ProofSetup> {
    opts.proof.as_ref().filter(|p| preserves(p))
}

/// What the `visible` plates print of `ink`, as display sRGB, without the spot inks over several
/// plates: with one plate visible its ink as a grey (black = 100%), else the visible process inks
/// through the proof profile.
fn plate_rgb(c: &Cms, proof: &ProofSetup, visible: &[String], ink: &Inks) -> [f32; 3] {
    if let [one] = visible {
        return [1.0 - ink.on_plate(one); 3];
    }
    let mut cmyk = ink.cmyk;
    for (i, p) in PROCESS_PLATES.iter().enumerate() {
        if !visible.iter().any(|v| v == p) {
            cmyk[i] = 0.0;
        }
    }
    c.proof_cmyk_to_srgb(cmyk, proof)
}

fn plate_color(doc: &Document, c: &Cms, proof: &ProofSetup, visible: &[String], color: &Color, link: Link, plates: StopPlates) -> Color {
    let ink = stop_inks(doc, c, color, link, plates, proof.intent);
    let mut rgb = plate_rgb(c, proof, visible, &ink);
    // Over several plates the visible spot inks print on top.
    for name in visible.iter().filter(|v| visible.len() != 1 && !PROCESS_PLATES.contains(&v.as_str())) {
        let t = ink.spot_tint(name);
        if t > 0.0
            && let Some(sc) = spot_color(doc, name)
        {
            let s = c.display_rgb(&sc);
            for i in 0..3 {
                rgb[i] *= 1.0 - t * (1.0 - s[i]);
            }
        }
    }
    let [r, g, b] = c.srgb_to_rgb(rgb);
    Color::Rgb { r, g, b }
}

#[cfg(test)]
thread_local! {
    pub(crate) static OPAQUE_TABLE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct OpaqueTintTable {
    plates: Plates,
    paint: Paint,
    ink: crate::ink::Ink,
    display: u64,
    /// Full-cache misses for this conversion since this entry was last used.
    cold_misses: u8,
    table: Arc<[[u32; 3]; 256]>,
}

// Bounded independently of image pixels; each entry retains its source conversion identity.
static OPAQUE_TINT_TABLES: Mutex<Vec<OpaqueTintTable>> = Mutex::new(Vec::new());

/// Opaque image samples apply darkness to the source color and linked ink tint before
/// mapping visible plates. Reuse the table before looking up derived image pixels.
pub(crate) fn opaque_tint_table(doc: &Document, paint: &Paint, proof: &ProofSetup, ink: crate::ink::Ink) -> Option<Arc<[[u32; 3]; 256]>> {
    let visible = proof.separations.as_deref()?;
    let Paint::Solid { color, swatch, tint } = paint else { return None };
    let c = cms::active();
    cms::with_active(c.clone(), || {
        let plates = Plates::new(doc, proof, &c);
        let display = crate::ink::conversion_identity();
        let mut tables = OPAQUE_TINT_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        tables.retain(|e| e.plates.cms.strong_count() > 0);
        if let Some(entry) = tables.iter_mut().find(|e| e.plates == plates && e.paint == *paint && e.ink == ink && e.display == display) {
            entry.cold_misses = 0;
            return Some(entry.table.clone());
        }
        #[cfg(test)]
        OPAQUE_TABLE_BUILDS.with(|n| n.set(n.get() + 1));
        let table = Arc::new(std::array::from_fn(|dark| {
            let dark = dark as f32 / 255.0;
            let link = swatch.as_deref().map(|s| (s, tint * dark));
            ink.rgb(&plate_color(doc, &c, proof, visible, &color.tinted(dark), link, None)).map(f32::to_bits)
        }));
        // Retain a useful resident set during scans larger than the cache. Admitting each
        // miss would evict the next frame's first hit and rebuild the entire scan. Age each
        // entry separately so hits protect only the tables actually used, allowing changed
        // paints and proof settings to replace stale entries even amid frequent hits.
        if tables.iter().filter(|e| e.display == display).count() >= 64 {
            for entry in tables.iter_mut().filter(|e| e.display == display) {
                entry.cold_misses = entry.cold_misses.saturating_add(1);
            }
            tables.retain(|e| e.display != display || e.cold_misses < 64);
            if tables.iter().filter(|e| e.display == display).count() >= 64 {
                return Some(table);
            }
        }
        tables.push(OpaqueTintTable { plates, paint: paint.clone(), ink, display, cold_misses: 0, table: table.clone() });
        Some(table)
    })
}

/// A configured effect color is still in its original inks when the effect creates pixels.
pub(crate) fn effect_color(doc: &Document, opts: &RenderOptions, color: Color) -> Color {
    let Some((proof, visible)) = opts.proof.as_ref().and_then(|p| Some((p, p.separations.as_deref()?))) else { return color };
    plate_color(doc, &cms::active(), proof, visible, &color, None, None)
}

/// Whether Separations Preview shows spot plates alone, where art blends with the modes of spot
/// inks, as print makes a spot plate. With a process plate visible the inks show as one picture,
/// which keeps the modes of the art.
pub(crate) fn shows_spot_plates_alone(opts: &RenderOptions) -> bool {
    opts.proof.as_ref().and_then(|p| p.separations.as_deref()).is_some_and(spot_plates_alone)
}

/// [`shows_spot_plates_alone`] of the `visible` plates.
fn spot_plates_alone(visible: &[String]) -> bool {
    !visible.is_empty() && visible.iter().all(|plate| !PROCESS_PLATES.contains(&plate.as_str()))
}

/// Give `n` and its members, art made after the document was prepared, the blending modes that spot
/// inks blend with ([`node_blends_on_spot_ink`]). The members of an object that an effect draws in
/// their own colors keep theirs, as in [`prepare_node`].
pub(crate) fn blend_generated_on_spot_plates(n: &mut Node) {
    node_blends_on_spot_ink(n, &crate::fx::effects_in_source_colors);
    if !crate::fx::draws_from_whole_color(&n.appearance.effects) {
        for child in n.children_mut().into_iter().flatten() {
            blend_generated_on_spot_plates(Arc::make_mut(child));
        }
    }
}

/// Separate vector colors generated after the document was prepared, such as COLR glyph layers.
pub(crate) fn generated_colors(doc: &Document, opts: &RenderOptions, art: &Arc<Node>) -> Arc<Node> {
    let mut arts = [art.clone()];
    separate_generated(doc, opts, &mut arts, None);
    let [art] = arts;
    art
}

/// [`generated_colors`] for each of `arts`, which are all made in the colors of `doc`.
pub(crate) fn separate_generated(doc: &Document, opts: &RenderOptions, arts: &mut [Arc<Node>], definitions: Option<&ThreeDDefinitions>) {
    let Some((proof, visible)) = opts.proof.as_ref().and_then(|p| p.separations.as_deref().map(|s| (p, s))) else { return };
    let c = cms::active();
    let discard_white = DiscardWhite::of(doc);
    let how = How::separating(doc, &discard_white, (&c, proof, visible));
    if let Some(definitions) = definitions {
        let _ = how.three_d.set(Cow::Borrowed(definitions));
    }
    for art in arts {
        *art = prepare_node(art, None, &how);
    }
}

/// Separate `art`, made from an object in its own colors ([`How::separates_art`]). The objects in
/// it that are drawn through 3D art of their own keep their colors until that art is made. With
/// `made`, `art` is what the effects of an object made and is drawn as it is, so the object it
/// stands for is not one of those. `around` is what is around the art.
pub(crate) fn generated_three_d(
    doc: &Document,
    discard_white: &DiscardWhite,
    opts: &RenderOptions,
    art: &Arc<Node>,
    (made, around): (bool, Around),
    definitions: Option<&ThreeDDefinitions>,
) -> Arc<Node> {
    let Some((proof, visible)) = opts.proof.as_ref().and_then(|p| p.separations.as_deref().map(|s| (p, s))) else { return art.clone() };
    let c = cms::active();
    let how = How::separating(doc, discard_white, (&c, proof, visible));
    how.around.set(around);
    if let Some(definitions) = definitions {
        let _ = how.three_d.set(Cow::Borrowed(definitions));
    }
    // A live object is evaluated, and a symbol instance places its art, when it is drawn, and the
    // art made then is separated.
    let evaluated = |n: &Node| vectorcraft_doc::live::is_drawn_live(n) || matches!(n.kind, NodeKind::SymbolInstance { .. });
    let own = made && !evaluated(art);
    let mut source = art.clone();
    if !around.knocks_out && !visible.iter().any(|plate| plate == "Black") {
        // Black shading that overprints leaves the plates under it as they are, also at its edges.
        // In the art of an instance that recolors it in a knockout group, it stays to knock out.
        // Objects whose art is made later keep their paints for it.
        let later = |n: &Node| evaluated(n) || how.separates_art(n) || crate::fx::draws_from_whole_color(&n.appearance.effects);
        if own || !later(&source) {
            hide_generated_black(Arc::make_mut(&mut source), &later);
        }
    }
    if own { prepare_own(&source, None, &how) } else { prepare_node(&source, None, &how) }
}

/// What the plates of art separated by [`generated_three_d`] depend on besides the art.
#[derive(PartialEq)]
pub(crate) struct Separation {
    plates: Plates,
    discard_white: bool,
    images: u64,
}

impl Separation {
    /// That of `doc` drawn with `opts`, whose images hash to what `images` gives, or `None` without
    /// Separations Preview.
    pub(crate) fn of(doc: &Document, opts: &RenderOptions, images: impl FnOnce() -> u64) -> Option<Self> {
        let proof = opts.proof.as_ref().filter(|p| p.separations.is_some())?;
        let plates = Plates::new(doc, proof, &cms::active());
        Some(Self { plates, discard_white: doc.setup.discard_white_overprint, images: images() })
    }
}

/// Map grayscale inks created after document preparation to the visible plates.
pub(crate) fn generated_black(doc: &Document, proof: &ProofSetup, art: &Arc<Node>) -> Arc<Node> {
    let Some(visible) = proof.separations.as_deref() else { return art.clone() };
    let c = cms::active();
    let mut made = Node::clone(art);
    if !visible.iter().any(|plate| plate == "Black") {
        hide_generated_black(&mut made, &|_| false);
    }
    let mut changed = false;
    map_node_inks(&mut made, &mut |color, link, plates| {
        // Document colors are already display RGB; newly generated black retains its Gray ink.
        if matches!(color, Color::Gray { .. }) {
            changed = true;
            plate_color(doc, &c, proof, visible, color, link, plates)
        } else {
            *color
        }
    });
    if changed {
        // Opaque images and the inputs of effects that read whole colors retain their source colors until the pixels are made.
        restore_raster_sources(&mut made, art);
        Arc::new(made)
    } else {
        art.clone()
    }
}

/// Restore image paints and the source paints of effects that read whole colors after mapping
/// generated art without changing its structure.
fn restore_raster_sources(mapped: &mut Node, source: &Node) {
    if crate::fx::draws_from_whole_color(&source.appearance.effects) {
        *mapped = source.clone();
        return;
    }
    if source.colorize_opaque() {
        mapped.extras_mut().colorize = source.extras().colorize.clone();
    }
    restore_source_items(&mut mapped.appearance, &source.appearance);
    if let NodeKind::Text(t) = &source.kind {
        restore_type_path_source(mapped, t.type_path_paint.as_deref());
    }
    if let (Some(mapped), Some(source)) = (mapped.children_mut(), source.children()) {
        for (mapped, source) in mapped.iter_mut().zip(source) {
            restore_raster_sources(Arc::make_mut(mapped), source);
        }
    }
}

/// Restore the fills and strokes of `source` whose effects read whole colors.
fn restore_source_items(mapped: &mut vectorcraft_doc::Appearance, source: &vectorcraft_doc::Appearance) {
    for (mapped, source) in mapped.items.iter_mut().zip(&source.items) {
        if crate::fx::draws_from_whole_color(source.effects()) {
            *mapped = source.clone();
        }
    }
}

/// Restore the paint of the area type frame or type path of type `mapped` from `source` where its
/// effects, or those of one of its fills and strokes, read whole colors.
fn restore_type_path_source(mapped: &mut Node, source: Option<&vectorcraft_doc::Appearance>) {
    let Some(source) = source else { return };
    if let NodeKind::Text(t) = &mut mapped.kind
        && let Some(paint) = t.type_path_paint.as_deref_mut()
    {
        if crate::fx::draws_from_whole_color(&source.effects) {
            *paint = source.clone();
        } else {
            restore_source_items(paint, source);
        }
    }
}

/// Keep the paints of the type path of type `node` beside those the visible plates give them, when
/// the type path has a 3D effect: the frame of type that clips makes its 3D art from its own colors
/// ([`take_kept_colors`]).
fn keep_type_path_paints(node: &mut Node) {
    if !type_path_has_three_d(node) {
        return;
    }
    let NodeKind::Text(t) = &mut node.kind else { return };
    for item in t.type_path_paint.iter_mut().flat_map(|ap| &mut ap.items) {
        let (paint, kept) = match item {
            AppearanceItem::Fill(f) => (&f.paint, &mut f.plate_source),
            AppearanceItem::Stroke(st) => (&st.paint, &mut st.plate_source),
        };
        if !paint.is_none() {
            *kept = Some(Box::new(paint.clone()));
        }
    }
}

/// Give the fills and strokes of `node` and of its members the colors they had before the visible
/// plates changed them, where they kept them ([`keep_type_path_paints`]). Gradients and patterns stay
/// where they are.
pub(crate) fn take_kept_colors(node: &mut Node) {
    for item in &mut node.appearance.items {
        let (paint, kept) = match item {
            AppearanceItem::Fill(f) => (&mut f.paint, f.plate_source.take()),
            AppearanceItem::Stroke(st) => (&mut st.paint, st.plate_source.take()),
        };
        let Some(kept) = kept else { continue };
        match (paint, &*kept) {
            (Paint::Gradient(own), Paint::Gradient(source)) => {
                own.gradient.clone_from(&source.gradient);
                let points = own.freeform.iter_mut().flat_map(|f| &mut f.points);
                for (own, source) in points.zip(source.freeform.iter().flat_map(|f| &f.points)) {
                    own.color = source.color;
                }
            }
            // A plate changes a pattern's tile and not the paint that shows it.
            (Paint::Pattern { .. }, Paint::Pattern { .. }) => {}
            (own, source) => own.clone_from(source),
        }
    }
    for child in node.children_mut().into_iter().flatten() {
        take_kept_colors(Arc::make_mut(child));
    }
}

/// Hide the black shading that 3D (Classic) effects overprint, which they multiply over a face and
/// darken along its seams, and other overprinting black drawn with those blend modes: without the
/// Black plate it leaves what is below it as it is. The members of `node` that `later` accepts stay
/// as they are. Strokes with a brush stay visible, as do fills and strokes with a visible effect
/// of their own, so the renderer still draws their effects.
fn hide_generated_black(node: &mut Node, later: &dyn Fn(&Node) -> bool) {
    let black = |overprint: bool, blend: BlendMode, paint: &Paint| {
        overprint
            && matches!(blend, BlendMode::Multiply | BlendMode::Darken)
            && matches!(paint, Paint::Solid { color: Color::Gray { .. }, swatch: None, .. })
    };
    for item in &mut node.appearance.items {
        if item.effects().iter().any(|effect| effect.visible) {
            continue;
        }
        match item {
            AppearanceItem::Fill(layer) if black(layer.overprint, layer.blend, &layer.paint) => layer.visible = false,
            AppearanceItem::Stroke(layer) if layer.brush.is_none() && black(layer.overprint, layer.blend, &layer.paint) => layer.visible = false,
            _ => {}
        }
    }
    for child in node.children_mut().into_iter().flatten() {
        if !later(child) {
            hide_generated_black(Arc::make_mut(child), later);
        }
    }
}

/// Separations Preview's tables for placed images: what the visible plates show of display pixels
/// and of a CMYK image's own inks ([`plate_rgb`]), for one proof setup, color settings and set of
/// profiles. Each table is made when an image first needs it.
pub(crate) struct PlateLut {
    proof: ProofSetup,
    /// The document's solid swatches: name, whether it is a spot color, and its color. An image
    /// placed from a DCS file shows a spot plate on its own ink only when it is one of the spot
    /// ones, in that swatch's color, and else as the swatch of its name ([`plates_shown`]).
    swatches: Vec<(String, bool, Color)>,
    cms: Arc<Cms>,
    /// [`cms::profiles_generation`].
    profiles: u64,
    /// What pixels shown through these tables are kept under ([`ImageKey::plates`]): never reused.
    pub(crate) generation: u64,
    /// Display sRGB → display sRGB.
    rgb: OnceLock<ProofLut>,
    /// Inks → XYZ (inks mix close to linearly in light, as in `ink::InkLut`).
    cmyk: OnceLock<CmykLut>,
}

impl PlateLut {
    pub(crate) fn separation_proof(&self) -> Option<&ProofSetup> {
        self.proof.separations.as_ref().map(|_| &self.proof)
    }

    /// What the visible plates show of process inks `cmyk`, as display sRGB; with Preserve
    /// Numbers outside Separations Preview, the inks as the proof's device shows them.
    fn shown(&self, cmyk: [f32; 4]) -> [f32; 3] {
        match self.proof.separations.as_deref() {
            Some(visible) => plate_rgb(&self.cms, &self.proof, visible, &Inks { cmyk, spot: None, registration: false }),
            None => {
                let [c, m, y, k] = cmyk;
                self.cms.proof_color(&Color::Cmyk { c, m, y, k }, &self.proof)
            }
        }
    }

    /// What display pixel `rgb` shows as: its inks separated with the proof's intent through the
    /// visible plates, or with Preserve Numbers outside Separations Preview, its numbers as the
    /// proof's device shows them.
    fn shown_rgb(&self, rgb: [f32; 3]) -> [f32; 3] {
        match self.proof.separations {
            Some(_) => self.shown(self.cms.srgb_to_cmyk(rgb, self.proof.intent)),
            None => self.cms.proof_srgb(rgb, &self.proof),
        }
    }

    /// Show finished premultiplied display pixels through the same tables as a placed RGB image.
    pub(crate) fn show_rgb_pixels(&self, pixels: &mut Pixmap) {
        let t = self.rgb.get_or_init(|| ProofLut::build(|rgb| self.shown_rgb(rgb)));
        for px in pixels.data_mut().iter_mut().filter(|p| p.a > 0) {
            let a = f32::from(px.a);
            let un = |v: u8| (f32::from(v) / a).min(1.0);
            let [r, g, b] = t.apply([un(px.r), un(px.g), un(px.b)]).map(|v| (v.clamp(0.0, 1.0) * a).round() as u8);
            (px.r, px.g, px.b) = (r, g, b);
        }
    }

    /// Show art drawn in its ink planes `cmy` and `k` ([`crate::ink::Ink::planes`]) in `cmy`: each
    /// pixel's own inks, as a placed CMYK image shows its own.
    pub(crate) fn show_ink_planes(&self, cmy: &mut Pixmap, k: &Pixmap) {
        let t = self.ink_table();
        for (p, q) in cmy.data_mut().iter_mut().zip(k.data()).filter(|(p, _)| p.a > 0) {
            let a = f32::from(p.a);
            // A plane holds the complement of its inks.
            let ink = |v: u8, a: u8| if a == 0 { 0.0 } else { 1.0 - (f32::from(v) / f32::from(a)).min(1.0) };
            let [x, y, z, _] = t.apply([ink(p.r, p.a), ink(p.g, p.a), ink(p.b, p.a), ink(q.r, q.a)]);
            let [r, g, b] = lab::xyz_to_srgb([x, y, z]).map(|v| (v.clamp(0.0, 1.0) * a).round() as u8);
            (p.r, p.g, p.b) = (r, g, b);
        }
    }

    /// The table of what process inks show as, in XYZ.
    fn ink_table(&self) -> &CmykLut {
        self.cmyk.get_or_init(|| {
            CmykLut::build(|inks| {
                let [x, y, z] = lab::srgb_to_xyz(self.shown(inks));
                [x, y, z, 0.0]
            })
        })
    }
}

/// The tables [`plate_lut`] handed out last, the newest last: a few, so renderers drawing with
/// different proof setups don't make them again and again.
static PLATE_LUTS: Mutex<Vec<Arc<PlateLut>>> = Mutex::new(Vec::new());
/// The last [`PlateLut::generation`] handed out.
static PLATE_GENERATION: AtomicU64 = AtomicU64::new(0);

/// The tables the placed images of `doc` show through in art drawn with `ink` apart from a frame's
/// options (a pattern's tiles): with a proof that preserves the colors' numbers
/// ([`crate::ink::Ink::Proofed`]), that proof's ([`plate_lut`]); else `None`.
pub(crate) fn ink_plate_lut(ink: crate::ink::Ink, doc: &Document) -> Option<Arc<PlateLut>> {
    let proof = crate::ink::proof_of(ink)?;
    plate_lut(&RenderOptions { proof: Some(proof), ..Default::default() }, doc)
}

/// The tables the placed images of `doc` show Separations Preview's visible plates through with
/// `opts`, or their colors as a proof that [`preserves`] the numbers shows them; `None` when
/// neither is on.
pub(crate) fn plate_lut(opts: &RenderOptions, doc: &Document) -> Option<Arc<PlateLut>> {
    plate_lut_kept(opts, doc, None)
}

/// Reuse the placement's plate tables even when the shared recent-table cache is full.
pub(crate) fn plate_lut_kept(opts: &RenderOptions, doc: &Document, kept: Option<&Arc<PlateLut>>) -> Option<Arc<PlateLut>> {
    let proof = opts.proof.as_ref().filter(|p| p.separations.is_some() || preserves(p))?;
    let (c, profiles) = (cms::active(), cms::profiles_generation());
    // The spot ones are the spot plates of `vectorcraft_doc::inks::plates`; their colors are part
    // of the tables' identity, so a swatch edit shows.
    let swatches: Vec<(String, bool, Color)> = doc
        .swatches_iter()
        .filter_map(|s| match &s.paint {
            vectorcraft_color::Paint::Solid { color, .. } => Some((s.name.clone(), s.spot, doc.linked_color(*color, s.spot))),
            _ => None,
        })
        .collect();
    let matches = |lut: &Arc<PlateLut>| Arc::ptr_eq(&lut.cms, &c) && lut.profiles == profiles && lut.proof == *proof && lut.swatches == swatches;
    if let Some(lut) = kept.filter(|lut| matches(lut)) {
        return Some(lut.clone());
    }
    let mut luts = PLATE_LUTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = luts.iter().find(|lut| matches(lut)) {
        return Some(l.clone());
    }
    if luts.len() >= 4 {
        luts.remove(0);
    }
    let generation = PLATE_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let l = Arc::new(PlateLut { proof: proof.clone(), swatches, cms: c, profiles, generation, rgb: OnceLock::new(), cmyk: OnceLock::new() });
    luts.push(l.clone());
    Some(l)
}

/// Image pixels `pm` (kept as `key`, from `blob` when it is a document's image as it is) as the
/// visible plates show them through `lut`, kept with the images, and their key: a CMYK image shows
/// its own inks, other pixels their inks separated with the proof's intent. `touch` marks them
/// used there. `None` when there isn't enough memory for the image's own plates or inks: it then
/// counts as one there was no room for.
pub(crate) fn plate_image(lut: &PlateLut, key: &ImageKey, pm: &Pixmap, blob: Option<&ImageBlob>, touch: bool) -> Option<(ImageKey, Arc<Pixmap>)> {
    let want = ImageKey { plates: lut.generation, ..key.clone() };
    if let Some(p) = lookup(&want, touch) {
        return Some((want, p));
    }
    // An image placed from a DCS file shows its own plates, spot plates included.
    if let Some(b) = blob.filter(|b| lut.proof.separations.is_some() && crate::ink::shows_own_inks(key) && b.is_separated())
        && let Some(s) = b.try_separated().inspect_err(|_| crate::paint::refuse_inks(&key.content)).ok()?
    {
        let out = images::store().insert(want.clone(), Arc::new(plates_shown(lut, &s, pm)));
        return Some((want, out));
    }
    // A proof that preserves the numbers shows darkened pixels (a shadow's) as they are drawn,
    // not the image's own inks.
    let darkened = lut.proof.separations.is_none() && key.ink.is_darkened();
    let raw = if darkened { None } else { crate::ink::sized_key_inks(key, blob, (pm.width(), pm.height()), &want).ok()? };
    let mut out = pm.clone();
    match raw {
        Some(inks) => {
            let t = lut.ink_table();
            for (o, p) in out.data_mut().iter_mut().zip(inks.iter()) {
                let [x, y, z, _] = t.apply(p.map(|v| f32::from(v) / 255.0));
                let a = o.a;
                let [r, g, b] = lab::xyz_to_srgb([x, y, z]).map(|v| (v.clamp(0.0, 1.0) * f32::from(a)).round() as u8);
                *o = PremulRgba8 { r, g, b, a };
            }
        }
        None => lut.show_rgb_pixels(&mut out),
    }
    let out = images::store().insert(want.clone(), Arc::new(out));
    Some((want, out))
}

/// The visible plates of separated image `s` drawn at the size of `pm` (each pixel the mean of the
/// plate pixels it covers, [`Fit`]): with one spot plate visible its ink as a grey, else the
/// visible process inks through `lut` with the visible spot inks multiplied on top, each in the
/// color of the document's spot swatch of its ink. A spot plate whose ink the document has no spot
/// swatch for shows on the process plates as it prints
/// ([`vectorcraft_doc::separated::Separated::coverage_as`]): as the document's swatch of its name
/// when there is one, else as the process equivalent its file gives.
fn plates_shown(lut: &PlateLut, s: &vectorcraft_doc::separated::Separated, pm: &Pixmap) -> Pixmap {
    let visible = lut.proof.separations.as_deref().unwrap_or_default();
    let shown = |name: &str| visible.iter().any(|v| v == name);
    let swatch = |name: &str| lut.swatches.iter().find(|(n, ..)| n == name);
    let own = |name: &str| swatch(name).is_some_and(|(_, spot, _)| *spot);
    let (w, h) = (usize::from(pm.width()).max(1), usize::from(pm.height()).max(1));
    let fit = Fit::new(((s.width as usize).max(1), (s.height as usize).max(1)), (w, h));
    let alone = match visible {
        [one] if !PROCESS_PLATES.contains(&one.as_str()) => Some(s.plates.iter().find(|p| p.name == *one && own(&p.name))),
        _ => None,
    };
    let spots: Vec<(&[u8], [f32; 3])> = s
        .spots()
        .filter(|p| own(&p.name) && shown(&p.name))
        .map(|p| (p.data.as_slice(), swatch(&p.name).map_or_else(|| lut.cms.cmyk_to_srgb(p.cmyk, false), |(.., c)| lut.cms.display_rgb(c))))
        .collect();
    // The plates that print on the process plates, each with the process inks it stands for.
    let process: Vec<(&[u8], [f32; 4])> = s
        .plates
        .iter()
        .filter(|p| !p.spot() || !own(&p.name))
        .map(|p| {
            let inks = match swatch(&p.name) {
                Some((.., c)) if p.spot() => lut.cms.to_cmyk(c, lut.proof.intent),
                _ => p.cmyk,
            };
            (p.data.as_slice(), inks)
        })
        .collect();
    let t = lut.ink_table();
    let mut out = pm.clone();
    for (at, o) in out.data_mut().iter_mut().enumerate() {
        let ink = |data: &[u8]| fit.ink(data, at);
        let rgb = match alone {
            Some(p) => [1.0 - p.map_or(0.0, |p| ink(&p.data)); 3],
            None => {
                let mut clear = [1.0f32; 4];
                for (data, inks) in &process {
                    let a = ink(data);
                    for (c, e) in clear.iter_mut().zip(inks) {
                        *c *= 1.0 - a * e;
                    }
                }
                let [x, y, z, _] = t.apply(clear.map(|c| 1.0 - c));
                let mut rgb = lab::xyz_to_srgb([x, y, z]);
                for (data, c) in &spots {
                    let a = ink(data);
                    for (v, c) in rgb.iter_mut().zip(c) {
                        *v *= 1.0 - a * (1.0 - c);
                    }
                }
                rgb
            }
        };
        let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        *o = PremulRgba8 { r, g, b, a: 255 };
    }
    out
}

/// Plates of `from` (width, height) pixels drawn at `to` pixels: each pixel the mean of the plate
/// pixels it covers, so a reduced image (a smaller mip level) keeps the coverage the plate has; the
/// nearest plate pixel when it covers less than one. It keeps only the spans of each column and
/// row, not a copy of any plate.
struct Fit {
    /// The plate's width.
    sw: usize,
    /// The shown width.
    w: usize,
    /// The plate columns each shown column covers, `start..end`.
    columns: Vec<(usize, usize)>,
    /// The plate rows each shown row covers, `start..end`.
    rows: Vec<(usize, usize)>,
}

impl Fit {
    fn new((sw, sh): (usize, usize), (w, h): (usize, usize)) -> Self {
        // The plate pixels each shown column or row covers: at least one.
        // In 64 bits: a plate's width times the shown width may not fit 32 (the web build).
        let span = |i: usize, n: usize, of: usize| {
            let at = |i: usize| usize::try_from(i as u64 * of as u64 / n as u64).unwrap_or(of);
            let start = at(i).min(of - 1);
            (start, at(i + 1).clamp(start + 1, of))
        };
        Self { sw, w, columns: (0..w).map(|x| span(x, w, sw)).collect(), rows: (0..h).map(|y| span(y, h, sh)).collect() }
    }

    /// The ink of plate `data` at shown pixel `at` (row by row), from 0 to 1.
    fn ink(&self, data: &[u8], at: usize) -> f32 {
        let (Some(&(x0, x1)), Some(&(y0, y1))) = (self.columns.get(at % self.w), self.rows.get(at / self.w)) else { return 0.0 };
        let mut sum = 0u64;
        for row in y0..y1 {
            sum += data.get(row * self.sw + x0..row * self.sw + x1).map_or(0, |r| r.iter().map(|&v| u64::from(v)).sum());
        }
        let n = ((y1 - y0) * (x1 - x0)) as u64;
        sum as f32 / n as f32 / 255.0
    }
}

/// The art a renderer drew with Overprint Preview or Separations Preview, kept for its next frame
/// ([`prepare`]): the document's layers and symbol art as they were, each beside the art drawn for
/// it, and what that art was made with. The kept nodes keep their addresses: no other node gets
/// one of them while they are kept.
pub(crate) struct Prepared {
    inputs: Inputs,
    /// The swatches `inputs.discard_white` was read from, while Discard White Overprint is on.
    spots: Option<SpotSwatches>,
    /// What was read so far of `inputs.brushes`.
    brushes: BrushLookup,
    /// The layout inputs of type with which the marks of a brush decided for a stroke of the art ([`How::darken`]).
    /// The art of the document's symbols and patterns can change that too. `None` when no marks decided.
    pub(crate) brush_marks: Option<u64>,
    layers: (Vec<Arc<Node>>, Vec<Arc<Node>>),
    /// The names of the symbols that `art` is the art of, and of the patterns that `patterns` is
    /// the art of.
    names: (Vec<String>, Vec<String>),
    art: ArtPair,
    patterns: Vec<ArtPair>,
    /// The art the document holds in place of that of placed files
    /// ([`Document::replaced_placed_art`]).
    placed: ArtPair,
    /// The symbol copy cost of prepared subtrees and of the shapes wrapped around them, by address.
    shape_costs: HashMap<usize, usize>,
    /// Whether a symbol was left out of its shape for lack of room.
    refused_shape: bool,
    /// The symbols that instances in knockout shapes name, each with what places its art there.
    shape_symbols: BTreeMap<String, ShapePlacement>,
}

/// What places the art of a symbol besides its instance: its 9-slice guides and its natural transform.
type ShapePlacement = (Option<SymbolNineSlice>, craft_geom::Affine);

impl Prepared {
    /// Whether the knockout shapes hold the art of symbols as `doc` has it and places it, also of symbols that
    /// lose no paint themselves, beside art that does.
    fn holds_shapes_of(&self, doc: &Document) -> bool {
        let same = |(name, was): (&String, &ShapePlacement)| *was == (doc.symbol_nine_slice(name), doc.symbol_natural_xf(name));
        self.shape_symbols.is_empty() || (self.holds_art_of(doc) && self.shape_symbols.iter().all(same))
    }

    /// Reuse the frame's white-ink classification when the text uses the same swatches.
    pub(crate) fn discard_white_for(&self, doc: &Document) -> Option<Arc<DiscardWhite>> {
        let spots = self.spots.as_ref()?;
        (doc.setup.discard_white_overprint && Shared::ptr_eq(&spots.swatches, &doc.swatches) && Shared::ptr_eq(&spots.groups, &doc.swatch_groups))
            .then(|| self.inputs.discard_white.clone())
    }

    /// Whether `doc` holds the symbols and patterns that this was made for, by name and art.
    fn holds_art_of(&self, doc: &Document) -> bool {
        let symbols = self.names.0.iter().zip(&self.art.0);
        let patterns = self.names.1.iter().zip(&self.patterns);
        symbols.len() == doc.symbols.len()
            && patterns.len() == doc.patterns.len()
            && symbols.zip(&doc.symbols).all(|((name, art), s)| *name == s.name && Arc::ptr_eq(art, &s.art))
            && patterns
                .zip(&doc.patterns)
                .all(|((name, (art, _)), p)| *name == p.name && art.iter().map(Arc::as_ptr).eq(p.color_roots().map(Arc::as_ptr)))
    }
}

type ArtPair = (Vec<Arc<Node>>, Vec<Arc<Node>>);

/// What [`prepare`] reads besides the art.
#[derive(PartialEq)]
struct Inputs {
    /// Discard White Overprint, with the spot inks a white tint of which still overprints.
    discard_white: Arc<DiscardWhite>,
    /// With Discard White Overprint on, the brushes: whether a white stroke darkens depends on its brush
    /// ([`How::darken`]).
    brushes: Option<BrushSource>,
    /// [`images_state`]: which pixels a colorized image shows, and whether they take its color
    /// ([`ImageBlob::takes_colorize`]), and so whether it darkens, depend on the document's images.
    images: u64,
    plates: Option<Plates>,
    /// With `plates`, the symbols and patterns whose art holds a 3D effect ([`How::three_d`]).
    three_d: ThreeDDefinitions,
    /// With `plates`, what the view leaves out, for [`Self::drawn_symbols`].
    view: Option<View>,
    /// With `plates`, what is around the symbols drawn ([`drawn_symbols`]).
    drawn_symbols: BTreeMap<String, Around>,
    /// With `plates`, when the page is a knockout group ([`How::keep_knockout_shapes`]): the layers that are
    /// being edited and are drawn apart from it.
    off_knockout_page: Option<Vec<NodeId>>,
    /// The 9-slice guides and the natural transform of the symbols whose art can be in a knockout shape
    /// ([`How::with_symbol_art`]).
    placements: Vec<ShapePlacement>,
}

/// What of [`crate::node_checks::left_out`] is not in the art of the layers.
#[derive(PartialEq)]
struct View {
    hidden: HashSet<NodeId>,
    items: crate::view_items::ViewItems,
    /// The instance whose symbol is being edited in its place.
    edited: Option<NodeId>,
}

impl View {
    fn of(doc: &Document, opts: &RenderOptions) -> Self {
        Self {
            hidden: opts.hidden.clone(),
            items: crate::view_items::ViewItems::left_out(opts),
            edited: opts.isolated.and_then(|_| doc.symbol_edit.as_ref()?.instance),
        }
    }
}

/// What the brushes of a document are read from: what it stores beside its art, the files mounted in it, and whether
/// the open paths in their art are drawn without their fills ([`Document::hides_open_fills`]).
type BrushSource = (Shared<Map<String, Value>>, Option<PlacedBrushIdentity>, bool);

/// The document's swatches and swatch groups, which name its spot inks ([`DiscardWhite`]): while
/// they are unchanged, the spot ink names are not read again.
#[derive(PartialEq)]
struct SpotSwatches {
    swatches: Shared<Vec<Swatch>>,
    groups: Shared<Vec<SwatchGroup>>,
}

/// A hash of `images`' keys and the address of each one's bytes and whether they are a preview
/// ([`ImageBlob::is_proxy`]): it changes when an image is added, removed or given other bytes,
/// without reading any pixels.
pub(crate) fn images_state(images: &BTreeMap<String, ImageBlob>) -> u64 {
    let mut h = DefaultHasher::new();
    for (key, b) in images {
        (key, Arc::as_ptr(&b.bytes), b.is_proxy()).hash(&mut h);
    }
    h.finish()
}

/// What the colors of Separations Preview's plates are made from ([`plate_color`]).
struct Plates {
    /// The proof setup, with the visible plates.
    proof: ProofSetup,
    /// The document's swatches, swatch groups and Spot Colors option.
    swatches: Shared<Vec<Swatch>>,
    groups: Shared<Vec<SwatchGroup>>,
    spot_use_lab: bool,
    /// The color settings, held weakly: no other settings get their address while they are kept.
    cms: Weak<Cms>,
    /// [`cms::profiles_generation`].
    profiles: u64,
}

impl Plates {
    fn new(doc: &Document, proof: &ProofSetup, c: &Arc<Cms>) -> Self {
        Self {
            proof: proof.clone(),
            swatches: doc.swatches.clone(),
            groups: doc.swatch_groups.clone(),
            spot_use_lab: doc.spot_use_lab,
            cms: Arc::downgrade(c),
            profiles: cms::profiles_generation(),
        }
    }
}

impl PartialEq for Plates {
    fn eq(&self, o: &Self) -> bool {
        (&self.proof, &self.swatches, &self.groups, self.spot_use_lab, self.profiles)
            == (&o.proof, &o.swatches, &o.groups, o.spot_use_lab, o.profiles)
            && Weak::ptr_eq(&self.cms, &o.cms)
    }
}

/// What [`prepare`] does to the fills and strokes of each node: overprinting ones darken
/// ([`darken_overprints`]), and with Separations Preview every color shows as the visible plates
/// print it ([`plate_color`]), with the blending modes of spot inks where only those show
/// ([`How::blend_on_spot_plates`]).
struct How<'a> {
    doc: &'a Document,
    discard_white: &'a DiscardWhite,
    /// The brushes of `doc`, read when first needed.
    brushes: BrushLookup,
    /// Whether the marks of a brush decided for a stroke of this frame, or of an earlier one that it reuses.
    asked_brush_marks: Cell<bool>,
    /// Separations Preview: the color settings, the proof setup and the visible plates.
    plates: Option<(&'a Cms, &'a ProofSetup, &'a [String])>,
    /// The symbols and patterns whose art holds a 3D effect, found when first needed.
    three_d: OnceCell<Cow<'a, ThreeDDefinitions>>,
    /// Whether the nodes being prepared are in a blend that can hold a brushed stroke
    /// ([`blends_brushed_stroke`], [`Self::keep_brush_paints`]).
    in_brushed_blend: Cell<bool>,
    /// What is around the symbols drawn ([`drawn_symbols`]).
    drawn_symbols: &'a BTreeMap<String, Around>,
    /// What the view leaves out, which the knockout shapes leave out too.
    view: Option<&'a View>,
    /// The groups around the node being prepared, with the node itself.
    around: Cell<Around>,
    /// Whether the nodes being prepared are the members of a knockout group or page.
    knockout: Cell<bool>,
    /// How many more symbol objects this frame can copy into knockout shapes.
    shape_nodes_left: Cell<usize>,
    /// Symbol copy costs from the earlier frame, when its art can be reused.
    earlier_shape_costs: Option<&'a HashMap<usize, usize>>,
    /// Symbol copy costs recorded in this frame.
    shape_costs: RefCell<HashMap<usize, usize>>,
    /// Whether this frame ran out of room for a symbol in a shape.
    refused_shape: Cell<bool>,
    /// The symbols that instances in the shapes name ([`Prepared::shape_symbols`]), those of the shapes kept
    /// from the earlier frame included.
    shape_symbols: RefCell<BTreeMap<String, ShapePlacement>>,
    /// How many objects the art of each symbol copied into a shape has, those in its masks included.
    symbol_sizes: RefCell<HashMap<*const Node, usize>>,
    /// Whether the nodes are art made while drawing, whose type keeps its paints for its color
    /// glyphs: the document does not hold them.
    generated: bool,
}

/// What an overprint in a node meets below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Around {
    /// The node, or a group around it, has a blend mode of its own.
    blends: bool,
    /// The node, or a group around it, is isolated: the art below that group is out of reach.
    isolated: bool,
    /// The paints are needed when the node is drawn: it, or a group or instance around it, has an effect that
    /// draws from them ([`draws_from_paints`]), an instance around it gives its art other paints
    /// ([`crate::node_checks::repaints_symbol`]), a Repeater around it gives its copies the color of its backdrop
    /// in place of each paint, or a blend around it mixes them into its steps.
    needs_paints: bool,
    /// An effect on the node, or on a group or instance around it, follows the strokes ([`follows_strokes`]).
    follows_strokes: bool,
    /// The node, or a group around it, is a knockout group.
    knocks_out: bool,
}

impl Around {
    /// Are overprinting paints without ink left out here ([`How::clear_inkless_overprints`])?
    fn leaves_out(self) -> bool {
        self.blends && !self.isolated && !self.needs_paints
    }

    /// For the paints of `n` and for its members, in what is around `n`.
    fn with(self, n: &Node) -> Self {
        let live = match &n.kind {
            NodeKind::Blend { .. } => true,
            NodeKind::Repeat(spec) => spec.samples_colors(),
            _ => false,
        };
        let made = self.with_made(n);
        Self { needs_paints: made.needs_paints || live || crate::node_checks::repaints_symbol(n), ..made }
    }

    /// For the art made from `n`, which has the paints it is drawn in, in what is around `n`.
    fn with_made(self, n: &Node) -> Self {
        Self {
            blends: self.blends || n.blend != BlendMode::Normal,
            isolated: self.isolated || n.isolate,
            needs_paints: self.needs_paints || draws_from_paints(&n.appearance.effects),
            follows_strokes: self.follows_strokes || follows_strokes(&n.appearance),
            knocks_out: self.knocks_out || n.knockout == Knockout::On,
        }
    }

    /// What is around the art made from `n`, an object of a prepared document, as far as it leaves out paints.
    pub(crate) fn made_from(n: &Node) -> Self {
        match n.extras().inkless_overprints {
            Some(InklessOverprints::LeftOut { follows_strokes }) => Self { blends: true, follows_strokes, ..Self::default() },
            Some(InklessOverprints::KnockOut) => Self { needs_paints: true, knocks_out: true, ..Self::default() },
            None => Self::default(),
        }
    }

    /// Whether nothing around a symbol but a knockout group matters to its paints.
    fn is_plain(self) -> bool {
        Self { knocks_out: false, ..self } == Self::default()
    }
}

static NO_SYMBOLS: BTreeMap<String, Around> = BTreeMap::new();

/// What is around the symbols that `doc`'s layers draw in a blend mode or an isolated group, when a symbol has
/// overprints. Every instance of a symbol shares the art prepared for it, so one in an isolated group, where that
/// art covers what is below it, counts for all, and so does one that repaints the art or is in a knockout group.
/// A recolored instance in the art of a symbol with a use in a knockout group therefore keeps the paints without
/// ink in every use of that symbol.
/// A symbol in type counts as isolated, whatever is around the type.
/// What a frame drawn with `opts` leaves out ([`crate::node_checks::left_out`]) doesn't, but for the hidden keys that
/// the steps of a blend show.
fn drawn_symbols(doc: &Document, opts: &RenderOptions) -> BTreeMap<String, Around> {
    /// The art of each symbol by name, with what is around the instances of it found so far, each with the depth of
    /// inline graphics it was found at.
    type Drawn<'a> = HashMap<&'a str, (&'a Node, HashSet<(Around, u32)>)>;
    /// Where a node is drawn: in the steps of a blend, in the copies of a Repeat, and the depth of inline graphics.
    #[derive(Clone, Copy, Default)]
    struct Place {
        in_blend: bool,
        in_copies: bool,
        inline: u32,
    }
    /// Art waiting to be visited.
    enum Art<'a> {
        /// A node in the current tree.
        Node(&'a Node),
        /// A definition whose drawing context still needs to be recorded.
        Symbol(&'a str),
    }
    if !doc.symbols.iter().any(|s| s.art.has_overprint() || character_overprints(&s.art)) {
        return BTreeMap::new();
    }
    let mut drawn = Drawn::new();
    for symbol in &doc.symbols {
        drawn.entry(&symbol.name).or_insert_with(|| (symbol.art.as_ref(), HashSet::new()));
    }
    let left_out = |n: &Node, in_copies: bool| {
        if in_copies { crate::node_checks::copy_left_out(opts, n) } else { crate::node_checks::left_out(opts, doc, n) }
    };
    let on_page = doc.layers_in_knockout_page();
    let around_layer = |l: &Node| Around { knocks_out: on_page(l.id), ..Around::default() };
    let mut next: Vec<_> =
        doc.layers.iter().rev().filter(|l| !left_out(l, false)).map(|l| (Art::Node(l), around_layer(l), Place::default())).collect();
    while let Some((art, around, place)) = next.pop() {
        let n = match art {
            Art::Node(n) => n,
            Art::Symbol(name) => {
                let Some((art, known)) = drawn.get_mut(name) else { continue };
                if !known.insert((around, place.inline)) {
                    continue;
                }
                *art
            }
        };
        let around = around.with(n);
        let place =
            Place { in_blend: shows_hidden_members(n, place.in_blend), in_copies: place.in_copies || matches!(n.kind, NodeKind::Repeat(_)), ..place };
        for child in n.children().into_iter().flatten().rev().filter(|c| place.in_blend || !left_out(c, place.in_copies)) {
            next.push((Art::Node(child), around, place));
        }
        if let NodeKind::Text(t) = &n.kind
            && place.inline < MAX_INLINE_DEPTH
        {
            let isolated = Around { isolated: true, ..Around::default() };
            for graphic in t.runs.iter().rev().filter_map(|r| r.inline.as_ref()) {
                next.push((Art::Symbol(&graphic.symbol), isolated, Place { inline: place.inline + 1, ..Place::default() }));
            }
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            next.push((Art::Symbol(symbol), around, Place { in_copies: false, ..place }));
        }
    }
    let all = |known: &HashSet<(Around, u32)>| {
        let any = |of: fn(&Around) -> bool| known.iter().any(|(around, _)| of(around));
        Around {
            blends: any(|a| a.blends),
            isolated: any(|a| a.isolated),
            needs_paints: any(|a| a.needs_paints),
            follows_strokes: any(|a| a.follows_strokes),
            knocks_out: any(|a| a.knocks_out),
        }
    };
    let drawn = drawn.into_iter().map(|(name, (_, known))| (name.to_string(), all(&known)));
    drawn.filter(|(_, around)| *around != Around::default()).collect()
}

/// Whether Separations Preview draws the symbols of `new` otherwise than those of `old` because of what is around
/// their instances ([`drawn_symbols`]), also those of the instances that did not change.
pub(crate) fn drawn_symbols_changed(old: &Document, new: &Document, opts: &RenderOptions) -> bool {
    separates(opts) && drawn_symbols(old, opts) != drawn_symbols(new, opts)
}

/// Whether `n`, an object in Multiply or Color Burn, only holds paths, type and groups of them, all in the
/// Normal blend mode and some with overprints: drawn alone, its overprints darken inside it only.
pub(crate) fn overprints_alone(n: &Node) -> bool {
    matches!(n.blend, BlendMode::Multiply | BlendMode::ColorBurn) && holds_plain_art(n) && (n.has_overprint() || character_overprints(n))
}

/// Whether what `n` paints is in the Normal blend mode, and is of paths, type and groups without brushes
/// or effects.
fn holds_plain_art(n: &Node) -> bool {
    let plain = |ap: &vectorcraft_doc::Appearance| {
        let item = |i: &AppearanceItem| {
            i.blend() == BlendMode::Normal && i.effects().is_empty() && !matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some())
        };
        ap.effects.is_empty() && ap.items.iter().all(item)
    };
    let kind = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Text(t) => t.type_path_paint.as_deref().is_none_or(plain),
        NodeKind::Group { children, .. } => children.iter().all(|c| c.blend == BlendMode::Normal && holds_plain_art(c)),
        _ => false,
    };
    kind && plain(&n.appearance)
}

/// Whether type in `n` has an overprinting character fill or stroke.
fn character_overprints(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke))
        || n.children().is_some_and(|c| c.iter().any(|c| character_overprints(c)))
}

impl<'a> How<'a> {
    /// What separates art made in the colors of `doc` for the visible plates of `plates`.
    fn separating(doc: &'a Document, discard_white: &'a DiscardWhite, plates: (&'a Cms, &'a ProofSetup, &'a [String])) -> Self {
        Self {
            doc,
            discard_white,
            brushes: BrushLookup::default(),
            asked_brush_marks: Cell::new(false),
            plates: Some(plates),
            three_d: OnceCell::new(),
            in_brushed_blend: Cell::new(false),
            drawn_symbols: &NO_SYMBOLS,
            view: None,
            around: Cell::default(),
            knockout: Cell::new(false),
            shape_nodes_left: Cell::new(MAX_SHAPE_NODES),
            earlier_shape_costs: None,
            shape_costs: RefCell::default(),
            refused_shape: Cell::new(false),
            shape_symbols: RefCell::default(),
            symbol_sizes: RefCell::default(),
            generated: true,
        }
    }
}

impl How<'_> {
    /// Draw the overprints of `a` and its members with Darken ([`darken_overprints`]). When `a` is a copy of an object
    /// without its members, `whole` is that object: the members of a compound path hold the path that its strokes
    /// follow, and that path tells which art of a brush they draw.
    fn darken(&self, a: &mut Arc<Node>, whole: Option<&Node>) {
        darken_overprints(a, self.discard_white, &self.doc.images, &|n, st| {
            self.asked_brush_marks.set(true);
            self.brushes.marks_overprint(self.doc, whole.unwrap_or(n), st, &mut |p| self.discard_white.discards(p))
        });
    }

    /// Keep on the root of each of `made`, the art drawn for the symbol art `sources`, how its overprints were
    /// prepared, for the instances that repaint it ([`OverprintJudge`]). `earlier` is the art of the earlier
    /// frame, whose roots have theirs.
    fn keep_judges(&self, sources: &[Arc<Node>], made: &mut [Arc<Node>], earlier: &[Arc<Node>]) {
        for (i, (source, made)) in sources.iter().zip(made).enumerate() {
            let reused = made.extras().overprint_judge.is_some() || earlier.get(i).is_some_and(|was| Arc::ptr_eq(was, made));
            if reused || !any_overprints(source) {
                continue;
            }
            let judge = if self.plates.is_some() {
                OverprintJudge::Plates
            } else {
                let can_mark = |n: &Node, st: &StrokeLayer| {
                    self.asked_brush_marks.set(true);
                    self.brushes.marks_can_overprint(self.doc, n, st, &mut |p| self.discard_white.discards(p))
                };
                OverprintJudge::Paints(Arc::new(PaintJudge::of(source, self.discard_white.clone(), can_mark)))
            };
            Arc::make_mut(made).extras_mut().overprint_judge = Some(judge);
        }
    }

    /// With Separations Preview showing spot plates alone, give `n` the blending modes that spot
    /// inks blend with ([`shows_spot_plates_alone`], [`node_blends_on_spot_ink`]).
    fn blend_on_spot_plates(&self, n: &mut Arc<Node>) {
        if self.plates.is_some_and(|(.., visible)| spot_plates_alone(visible)) {
            node_blends_on_spot_ink(Arc::make_mut(n), &crate::fx::effects_in_source_colors);
        }
    }

    /// Whether Separations Preview separates the art made from `n` rather than `n`: `n` has a 3D
    /// effect, or is drawn through art that holds one ([`drawn_through_art`]). 3D shading darkens
    /// the object's own inks, as printing does, so it cannot work from a plate's gray.
    /// [`crate::Renderer::separates_art`] finds the same for the node as drawn.
    fn separates_art(&self, n: &Node) -> bool {
        let held = || {
            let held = HeldThreeD::of(n);
            held.alone().unwrap_or_else(|| self.definitions().held_by(&held))
        };
        self.plates.is_some() && (has_three_d(n) || (drawn_through_art(n) && held()))
    }

    /// What the symbols and patterns of the document hold, found when first needed.
    fn definitions(&self) -> &ThreeDDefinitions {
        self.three_d.get_or_init(|| Cow::Owned(ThreeDDefinitions::of(self.doc)))
    }

    /// Whether the art made from `n`, which keeps its colors ([`Self::keeps_colors`]), has overprinting art that an
    /// instance recolors: `n` is such an instance, or a Repeat, an envelope or another object that shows one. An
    /// object with a 3D effect has shading of its own and does not count.
    fn makes_recolored_overprints(&self, n: &Node) -> bool {
        crate::node_checks::repaints_symbol(n) || (!has_three_d(n) && self.definitions().shows_recolored_overprints(&HeldThreeD::of(n)))
    }

    /// Whether Separations Preview draws `n` and the objects in it in their own colors and separates
    /// what is made from them ([`prepare_node`]).
    fn keeps_colors(&self, n: &Node) -> bool {
        self.plates.is_some() && (crate::fx::draws_from_whole_color(&n.appearance.effects) || self.separates_art(n))
    }

    /// Whether [`Self::apply`] can change `n`: with Separations Preview any node, else a node with
    /// an overprinting fill or stroke, a colorized image whose color overprints, or an object that is drawn alone
    /// ([`overprints_alone`]).
    fn changes(&self, n: &Node) -> bool {
        self.plates.is_some() || n.appearance.items.iter().any(|i| i.overprint()) || n.colorize_overprints() || overprints_alone(n)
    }

    /// Whether type `n` has an overprinting character fill or stroke that Discard White Overprint
    /// knocks out ([`DiscardWhite::discards`]).
    fn white_characters(&self, n: &Node) -> bool {
        // Composite drawing can still apply instance paints after preparation. The text
        // renderer decides from the final paint, before applying Darken.
        if self.plates.is_none() {
            return false;
        }
        let white = |r: &vectorcraft_doc::TextRun| {
            (r.style.overprint_fill && self.discard_white.discards(&r.style.fill))
                || (r.style.overprint_stroke && self.discard_white.discards(&r.style.stroke))
        };
        matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(white))
    }

    /// In a blend mode, leave out the overprinting paints of `a` that put no ink on the visible plates, as
    /// printed separations do ([`Self::apply`] has darkened the others). Darken leaves the art below such a
    /// paint as it is, but in a group that blends, that art would then blend with itself. In an isolated
    /// group the paint covers what is below it there, on the plates too. Art that needs its paints when it is
    /// drawn keeps them ([`Around::needs_paints`]), and a stroke that an effect follows is hidden but still
    /// measured ([`Around::follows_strokes`]). `around` is what is around the paints. Returns whether a
    /// visible paint was left out.
    fn clear_inkless_overprints(&self, a: &mut Arc<Node>, around: Around) -> bool {
        let Some((c, proof, visible)) = self.plates else { return false };
        if !around.leaves_out() {
            return false;
        }
        let mut left_out = false;
        let none = |ink: vectorcraft_doc::inks::Inks| visible.iter().all(|plate| ink.on_plate(plate) <= 0.0);
        let inkless = |p: &Paint| match p {
            Paint::Solid { color, swatch, tint } => none(stop_inks(self.doc, c, color, swatch.as_deref().map(|s| (s, *tint)), None, proof.intent)),
            Paint::Gradient(g) => match g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
                Some(f) => f.points.iter().all(|pt| none(stop_inks(self.doc, c, &pt.color, None, None, proof.intent))),
                None => {
                    let stop = |s: &GradientStop| stop_inks(self.doc, c, &s.color, s.swatch.as_deref().map(|n| (n, s.tint)), s.plates, proof.intent);
                    !g.gradient.stops.is_empty() && g.gradient.stops.iter().all(|s| none(stop(s)))
                }
            },
            _ => false,
        };
        let n = Arc::make_mut(a);
        let frame = match &mut n.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref_mut().filter(|ap| !draws_from_paints(&ap.effects)),
            _ => None,
        };
        let frame_strokes = around.follows_strokes || frame.as_deref().is_some_and(follows_strokes);
        let own = n.appearance.items.iter_mut().map(|item| (item, around.follows_strokes));
        for (item, strokes) in own.chain(frame.into_iter().flat_map(|ap| &mut ap.items).map(|item| (item, frame_strokes))) {
            // The art of a brush has inks of its own.
            let brushed = matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some());
            if item.darkened() && !brushed && !draws_from_paints(item.effects()) && inkless(item.paint()) {
                left_out |= item.visible();
                leave_out_item(item, strokes);
            }
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for style in t.runs.iter_mut().map(|r| &mut r.style) {
                if style.overprint_fill && !self.discard_white.discards(&style.fill) && inkless(&style.fill) {
                    style.fill = Paint::None;
                    left_out = true;
                }
                if style.overprint_stroke && !self.discard_white.discards(&style.stroke) && inkless(&style.stroke) {
                    style.stroke = Paint::None;
                    left_out = true;
                }
            }
        }
        left_out
    }

    /// Give each element of a knockout group that is drawn without some of its paint
    /// ([`Self::clear_inkless_overprints`]) its whole shape below it, as printed separations do
    /// ([`over_knockout_shape`]): the paint hides the members below it, and the plate shows what is below the
    /// group there. `members` are the `nodes` of the group as prepared, `earlier` those of an earlier frame,
    /// whose art is kept where it is the same, and `apart` tells which places hold no element of the group:
    /// that of its clipping path, and those of the layers that are drawn apart from the page.
    fn keep_knockout_shapes(&self, nodes: &[Arc<Node>], members: &mut [Arc<Node>], earlier: &[Arc<Node>], apart: &dyn Fn(usize) -> bool) {
        if self.plates.is_none() {
            return;
        }
        let around = self.around.get();
        for (i, (n, member)) in nodes.iter().zip(members).enumerate() {
            if apart(i) || !knocks_out_as_painted(n, false) || !self.leaves_out(n, around, 0, false, &mut HashMap::new()) {
                continue;
            }
            let before = self.shape_nodes_left.get();
            let same = earlier.get(i).filter(|was| {
                !Arc::ptr_eq(was, member)
                    && Arc::ptr_eq(over_its_knockout_shape(was), member)
                    && self.reserve_shape_nodes(self.earlier_shape_cost(was))
            });
            *member = match same {
                Some(was) => was.clone(),
                None => {
                    let mut shape = knockout_shape_of(n, &self.without_lost_paint(n, around, false));
                    if let Some(whole) = shape.children_mut().and_then(|c| c.first_mut()) {
                        *whole = self.with_symbol_art(whole, 0, !self.generated, true);
                    }
                    take_ids(&mut shape);
                    Arc::new(over_knockout_shape(member.clone(), Arc::new(shape)))
                }
            };
            self.record_shape_cost(member, before);
        }
    }

    /// The room this subtree or wrapper took in the earlier frame.
    fn earlier_shape_cost(&self, n: &Arc<Node>) -> usize {
        self.earlier_shape_costs.and_then(|costs| costs.get(&(Arc::as_ptr(n) as usize))).copied().unwrap_or(0)
    }

    /// Record a subtree or wrapper that used some of the frame's allowance.
    fn record_shape_cost(&self, n: &Arc<Node>, before: usize) {
        let cost = before - self.shape_nodes_left.get();
        if cost != 0 {
            self.shape_costs.borrow_mut().insert(Arc::as_ptr(n) as usize, cost);
        }
    }

    /// Take `size` objects off the frame's allowance if they fit.
    fn reserve_shape_nodes(&self, size: usize) -> bool {
        let rest = self.shape_nodes_left.get().checked_sub(size);
        rest.inspect(|&rest| self.shape_nodes_left.set(rest)).is_some()
    }

    /// Whether `n` or the symbols it draws lose paint. Symbol roots are drawn even when hidden.
    /// Record the shallowest visit to each symbol so a deeper visit cannot rule out a shallower one.
    fn leaves_out<'n>(&'n self, n: &'n Node, around: Around, depth: usize, forced: bool, seen: &mut HashMap<&'n str, usize>) -> bool {
        if depth > MAX_DRAWN_DEPTH || (!forced && (!n.visible || self.view_hides(n))) || self.keeps_colors(n) {
            return false;
        }
        let around = around.with(n);
        if around.leaves_out() && self.leaves_out_own(n, around) {
            return true;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && let Some(&in_symbol) = self.drawn_symbols.get(symbol.as_str()).filter(|around| !around.is_plain())
            && seen.get(symbol.as_str()).is_none_or(|&was| depth < was)
            && let Some(def) = self.doc.symbol(symbol)
        {
            seen.insert(symbol, depth);
            if self.leaves_out(&def.art, in_symbol, depth + 1, true, seen) {
                return true;
            }
        }
        n.children().into_iter().flatten().any(|c| self.leaves_out(c, around, depth + 1, false, seen))
    }

    /// [`Self::leaves_out`] for the paints of `n` itself, in an `around` that leaves paints out.
    fn leaves_out_own(&self, n: &Node, around: Around) -> bool {
        if !n.appearance.items.iter().any(|i| i.overprint()) && !matches!(n.kind, NodeKind::Text(_)) {
            return false;
        }
        self.own_without_lost_paint(n, around).1
    }

    /// `n` without its members and without the paints of its own that it is drawn without in `around`, and
    /// whether there are such paints.
    fn own_without_lost_paint(&self, n: &Node, around: Around) -> (Arc<Node>, bool) {
        let mut own = n.clone();
        if let Some(members) = own.children_mut() {
            members.clear();
        }
        let mut own = Arc::new(own);
        self.blend_on_spot_plates(&mut own);
        self.darken(&mut own, Some(n));
        let lost = self.clear_inkless_overprints(&mut own, around);
        (own, lost)
    }

    /// `n` and its members without the paints they lose. Draw a symbol root regardless of visibility.
    fn without_lost_paint(&self, n: &Arc<Node>, around: Around, forced: bool) -> Arc<Node> {
        let mut drawn = n.clone();
        if forced && !drawn.visible {
            Arc::make_mut(&mut drawn).visible = true;
        }
        if (!forced && (!n.visible || self.view_hides(n))) || self.keeps_colors(n) {
            return drawn;
        }
        let around = around.with(n);
        if around.leaves_out() {
            drawn = self.own_without_lost_paint(&drawn, around).0;
        }
        if let Some(members) = n.children()
            && let Some(slots) = Arc::make_mut(&mut drawn).children_mut()
        {
            *slots = members.iter().map(|c| self.without_lost_paint(c, around, false)).collect();
        }
        drawn
    }

    /// Whether the view does not draw `n` because of its id ([`View`]).
    fn view_hides(&self, n: &Node) -> bool {
        self.view.is_some_and(|v| v.hidden.contains(&n.id) || v.edited == Some(n.id))
    }

    /// How many objects `art`, that of a symbol, has with those in its masks. Each symbol is counted once in a
    /// frame, whatever the number of its instances.
    fn symbol_size(&self, art: &Arc<Node>) -> usize {
        *self.symbol_sizes.borrow_mut().entry(Arc::as_ptr(art)).or_insert_with(|| {
            let mut size = 0;
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |_| size += 1);
            #[cfg(test)]
            SHAPE_OBJECTS_COUNTED.with(|counted| counted.set(counted.get() + size));
            size
        })
    }

    /// Replace instances in the shape with the paint their symbols lose, or their whole art if
    /// `trim` is false or placement changes the paints. Charge the frame for each copy.
    /// The shape root and symbol roots skip the view's visibility checks.
    fn with_symbol_art(&self, n: &Arc<Node>, depth: usize, trim: bool, forced: bool) -> Arc<Node> {
        if !forced && (!n.visible || self.view_hides(n)) {
            return if n.visible { Arc::new(Node { visible: false, ..Node::clone(n) }) } else { n.clone() };
        }
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
            if !self.shape_symbols.borrow().contains_key(symbol) {
                let placement = (self.doc.symbol_nine_slice(symbol), self.doc.symbol_natural_xf(symbol));
                self.shape_symbols.borrow_mut().insert(symbol.clone(), placement);
            }
            let Some(def) = self.doc.symbol(symbol).filter(|_| depth < MAX_DRAWN_DEPTH) else { return n.clone() };
            let size = self.symbol_size(&def.art);
            let refused = || {
                self.refused_shape.set(true);
                Arc::new(Node { visible: false, ..Node::clone(n) })
            };
            if !self.reserve_shape_nodes(size) {
                return refused();
            }
            // The guides measure the unchanged definition by name.
            let trim = trim && !crate::node_checks::repaints_symbol(n);
            let mut original = def.art.clone();
            if !original.visible {
                Arc::make_mut(&mut original).visible = true;
            }
            if trim {
                let around = self.drawn_symbols.get(symbol.as_str()).copied().unwrap_or_default();
                let drawn = self.without_lost_paint(&def.art, around, true);
                leave_out_paint_of(&mut original, &drawn);
            }
            let mut placed = instance_art(&original, n);
            // Placement forces the root to show. Keep it hidden if trimming removed it.
            placed.visible = original.visible;
            // The 9-slice guides can cut the art into more objects.
            let reserve = |most: u64| usize::try_from(most).is_ok_and(|most| self.reserve_shape_nodes(most.saturating_sub(size)));
            let art = self.doc.place_symbol_art_reserving(symbol, &placed, *xf, reserve);
            let Some(art) = art else { return refused() };
            let mut art = Arc::new(art);
            clear_overprints(&mut art);
            let mut group = Node::clone(n);
            group.kind = NodeKind::Group { children: vec![self.with_symbol_art(&art, depth + 1, trim, true)], clip: false };
            if group.knockout == Knockout::Neutral {
                group.knockout = Knockout::Off;
            }
            // Its fill recolors the art of the symbol and is not drawn itself.
            group.appearance.items.clear();
            group.appearance.effects = art_effects(n);
            return Arc::new(group);
        }
        let mut out = n.clone();
        for (i, member) in n.children().into_iter().flatten().enumerate() {
            let shown = self.with_symbol_art(member, depth + 1, trim, false);
            if !Arc::ptr_eq(&shown, member)
                && let Some(slot) = Arc::make_mut(&mut out).children_mut().and_then(|members| members.get_mut(i))
            {
                *slot = shown;
            }
        }
        out
    }

    /// Whether the visible inks show as one picture, which blends in display colors: Overprint Preview,
    /// and Separations Preview of several plates.
    fn shows_composite(&self) -> bool {
        self.plates.is_none_or(|(.., visible)| visible.len() != 1)
    }

    /// Change the fills, strokes and other colors of node `a`, a copy of `whole` that holds no members.
    /// Character fills and strokes that Discard White Overprint knocks out stop overprinting, judged on
    /// their own colors before Separations Preview maps them to the visible plates; the renderer
    /// darkens the others.
    fn apply(&self, a: &mut Arc<Node>, whole: &Node) {
        // First: an overprint whose mode becomes Normal darkens as any other.
        self.blend_on_spot_plates(a);
        self.darken(a, Some(whole));
        self.clear_inkless_overprints(a, self.around.get());
        // A transparent Bitmap's cutoff and the filters that redraw the art from its tones use the
        // source paint, before mapping it to visible plates.
        // Keep the overprint blend that has just been prepared along with that paint.
        let whole_color_items: Vec<_> = if self.plates.is_some() {
            a.appearance
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| crate::fx::draws_from_whole_color(item.effects()))
                .map(|(i, item)| (i, item.clone()))
                .collect()
        } else {
            Vec::new()
        };
        let type_path = match &a.kind {
            NodeKind::Text(t) if self.plates.is_some() => {
                let whole = |ap: &vectorcraft_doc::Appearance| {
                    crate::fx::draws_from_whole_color(&ap.effects) || ap.items.iter().any(|i| crate::fx::draws_from_whole_color(i.effects()))
                };
                t.type_path_paint.clone().filter(|ap| whole(ap))
            }
            _ => None,
        };
        if self.white_characters(a)
            && let NodeKind::Text(t) = &mut Arc::make_mut(a).kind
        {
            for r in &mut t.runs {
                r.style.overprint_fill &= !self.discard_white.discards(&r.style.fill);
                r.style.overprint_stroke &= !self.discard_white.discards(&r.style.stroke);
            }
        }
        if let Some((c, proof, visible)) = self.plates {
            let node = Arc::make_mut(a);
            self.keep_brush_paints(node);
            keep_type_path_paints(node);
            // Opaque images apply sample darkness before the plate conversion, in image_tint.
            let colorize = node.colorize_opaque().then(|| node.extras_mut().colorize.take()).flatten();
            map_node_inks(node, &mut |col, sw, plates| plate_color(self.doc, c, proof, visible, col, sw, plates));
            if let Some(colorize) = colorize {
                node.extras_mut().colorize = Some(colorize);
            }
            for (i, item) in whole_color_items {
                node.appearance.items[i] = item;
            }
            restore_type_path_source(node, type_path.as_deref());
        }
    }

    /// Keep the paints of `node`'s brushed strokes beside those the visible plates give them, as the
    /// plates that separations print do: a brush makes its art from the stroke's own color, and that
    /// art is separated ([`separate_generated`]). In a blend that can hold a brushed stroke, plain
    /// strokes keep their source paint too. Each key keeps its top fill when it is a solid color, as
    /// the stain it contributes to the steps of a blend with an instance.
    fn keep_brush_paints(&self, node: &mut Node) {
        let frame = match &mut node.kind {
            NodeKind::Text(t) => {
                if self.generated {
                    for style in t.runs.iter_mut().map(|r| &mut r.style) {
                        style.fill_plate_source = Some(Box::new(style.fill.clone()));
                        style.stroke_plate_source = Some(Box::new(style.stroke.clone()));
                    }
                }
                t.type_path_paint.as_deref_mut()
            }
            _ => None,
        };
        for item in node.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|ap| &mut ap.items)) {
            if let AppearanceItem::Stroke(st) = item
                && (st.brush.is_some() || self.in_brushed_blend.get())
                && !st.paint.is_none()
            {
                st.plate_source = Some(Box::new(st.paint.clone()));
            }
        }
        keep_plate_paints(node, self.in_brushed_blend.get());
    }
}

/// The most symbol objects copied into knockout shapes in one frame. Past this limit an instance
/// knocks out in Separations Preview only where it still has paint.
const MAX_SHAPE_NODES: usize = 100_000;

#[cfg(test)]
std::thread_local! {
    /// The objects that [`How::symbol_size`] has counted on this thread.
    pub(crate) static SHAPE_OBJECTS_COUNTED: Cell<usize> = const { Cell::new(0) };
}

/// Take the ids off `n`, a copy of an object that is drawn too, and off its members, so that isolation finds
/// the object. Type, and art with an effect or a brush, whose random shapes come from the id, keep theirs.
fn take_ids(n: &mut Node) {
    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
    let shaped = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty() || brushed(i));
    if !shaped && !matches!(n.kind, NodeKind::Text(_)) {
        n.id = NodeId(0);
    }
    for member in n.children_mut().into_iter().flatten() {
        take_ids(Arc::make_mut(member));
    }
}

/// Whether `n` is a blend with a brushed stroke in its keys, or a symbol instance, whose art can hold
/// one.
fn blends_brushed_stroke(n: &Node) -> bool {
    let mut brushed = false;
    if matches!(n.kind, NodeKind::Blend { .. }) {
        n.walk(&mut |c| {
            let frame = match &c.kind {
                NodeKind::Text(t) => t.type_path_paint.as_deref(),
                _ => None,
            };
            let mut items = c.appearance.items.iter().chain(frame.into_iter().flat_map(|ap| &ap.items));
            brushed |= matches!(c.kind, NodeKind::SymbolInstance { .. });
            brushed |= items.any(|i| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some()));
        });
    }
    brushed
}

/// The document as it should be drawn for these options (overprints, separations). `kept` holds
/// the art of an earlier frame ([`Prepared`]): when that frame's inputs were the same, each layer,
/// symbol art and member that is still the node its kept art was made from is drawn from that art,
/// with its `Arc`. If brush marks were consulted, reuse also requires the same symbol and pattern
/// art and the same layout inputs of type. `kept` then holds this frame's art, or nothing when
/// neither preview is on.
pub(crate) fn prepare<'a>(doc: &'a Document, opts: &RenderOptions, kept: &mut Option<Prepared>) -> Cow<'a, Document> {
    if !overprints(opts) {
        *kept = None;
        return Cow::Borrowed(doc);
    }
    let seps = opts.proof.as_ref().and_then(|p| p.separations.as_ref().map(|s| (p, s)));
    let c = cms::active();
    let spots = doc.setup.discard_white_overprint.then(|| SpotSwatches { swatches: doc.swatches.clone(), groups: doc.swatch_groups.clone() });
    let read = kept.as_ref().filter(|k| k.spots == spots).map(|k| k.inputs.discard_white.clone());
    let symbol_art: Vec<Arc<Node>> = doc.symbols.iter().map(|s| s.art.clone()).collect();
    let three_d = match kept.as_ref().filter(|k| k.inputs.plates.is_some() && k.holds_art_of(doc)) {
        _ if seps.is_none() => ThreeDDefinitions::default(),
        Some(k) => k.inputs.three_d.clone(),
        None => ThreeDDefinitions::of(doc),
    };
    let same_layers = |k: &Prepared| k.layers.0.iter().map(Arc::as_ptr).eq(doc.layers.iter().map(Arc::as_ptr));
    let view = seps.map(|_| View::of(doc, opts));
    let on_page = doc.layers_in_knockout_page();
    let off_knockout_page: Option<Vec<NodeId>> =
        (seps.is_some() && doc.layers.iter().any(|l| on_page(l.id))).then(|| doc.layers.iter().map(|l| l.id).filter(|id| !on_page(*id)).collect());
    let same_places = |k: &Prepared| k.inputs.view == view && k.inputs.off_knockout_page == off_knockout_page && same_layers(k);
    let around_symbols = match kept.as_ref().filter(|k| k.inputs.plates.is_some() && k.holds_art_of(doc) && same_places(k)) {
        _ if seps.is_none() => BTreeMap::new(),
        Some(k) => k.inputs.drawn_symbols.clone(),
        None => drawn_symbols(doc, opts),
    };
    let in_shapes = around_symbols.iter().filter(|(_, around)| around.leaves_out());
    let placements: Vec<_> = in_shapes.map(|(name, _)| (doc.symbol_nine_slice(name), doc.symbol_natural_xf(name))).collect();
    // The knockout shape of an instance holds the art of its symbol.
    let shapes_hold_symbols = !placements.is_empty();
    let inputs = Inputs {
        discard_white: read.unwrap_or_else(|| Arc::new(DiscardWhite::of(doc))),
        brushes: doc.setup.discard_white_overprint.then(|| (doc.unknown.clone(), doc.mounted_brush_identity(), doc.hides_open_fills())),
        images: images_state(&doc.images),
        plates: seps.map(|(proof, _)| Plates::new(doc, proof, &c)),
        three_d: three_d.clone(),
        view,
        drawn_symbols: around_symbols,
        off_knockout_page,
        placements,
    };
    let same_shapes = |k: &Prepared| (!shapes_hold_symbols || k.holds_art_of(doc)) && k.holds_shapes_of(doc);
    let layout_inputs = vectorcraft_text::layout_inputs();
    let mut earlier = kept.take().filter(|k| {
        !k.refused_shape && k.inputs == inputs && same_shapes(k) && k.brush_marks.is_none_or(|was| was == layout_inputs && k.holds_art_of(doc))
    });
    let how = How {
        doc,
        discard_white: &inputs.discard_white,
        brushes: earlier.as_mut().map(|k| std::mem::take(&mut k.brushes)).unwrap_or_default(),
        asked_brush_marks: Cell::new(earlier.as_ref().is_some_and(|k| k.brush_marks.is_some())),
        plates: seps.map(|(proof, visible)| (&*c, proof, visible.as_slice())),
        three_d: OnceCell::from(Cow::Owned(three_d)),
        in_brushed_blend: Cell::new(false),
        drawn_symbols: &inputs.drawn_symbols,
        view: inputs.view.as_ref(),
        around: Cell::default(),
        knockout: Cell::new(false),
        shape_nodes_left: Cell::new(MAX_SHAPE_NODES),
        earlier_shape_costs: earlier.as_ref().map(|k| &k.shape_costs),
        shape_costs: RefCell::default(),
        refused_shape: Cell::new(false),
        shape_symbols: RefCell::new(earlier.as_ref().map(|k| k.shape_symbols.clone()).unwrap_or_default()),
        symbol_sizes: RefCell::default(),
        generated: false,
    };
    let none = (vec![], vec![]);
    let (layers, art, placed) = earlier.as_ref().map_or((&none, &none, &none), |k| (&k.layers, &k.art, &k.placed));
    // Called for each layer before it is prepared.
    let enter_layer = |i: usize| {
        let knocks_out = on_page(doc.layers[i].id);
        how.knockout.set(knocks_out);
        Around { knocks_out, ..Around::default() }
    };
    let mut made_layers = prepare_list_in(&doc.layers, &layers.0, &layers.1, &how, &enter_layer);
    how.knockout.set(false);
    how.keep_knockout_shapes(&doc.layers, &mut made_layers, &layers.1, &|i| !on_page(doc.layers[i].id));
    let around_symbol = |i: usize| doc.symbols.get(i).and_then(|s| how.drawn_symbols.get(&s.name)).copied().unwrap_or_default();
    let mut made_art = prepare_list_in(&symbol_art, &art.0, &art.1, &how, &around_symbol);
    how.keep_judges(&symbol_art, &mut made_art, &art.1);
    // The renderer prepares the art of the other placed files with their own documents.
    let (placed_keys, placed_art): (Vec<String>, Vec<Arc<Node>>) = doc.replaced_placed_art().into_iter().unzip();
    let made_placed = prepare_list(&placed_art, &placed.0, &placed.1, &how);
    let same = |made: &[Arc<Node>], from: &[Arc<Node>]| made.iter().zip(from).all(|(a, b)| Arc::ptr_eq(a, b));
    let patterns = prepare_patterns(doc, earlier.as_ref(), &how);
    let same_patterns = patterns.iter().all(|(original, drawn)| same(original, drawn));
    let same_placed = same(&made_placed, &placed_art);
    let out = if same(&made_layers, &doc.layers) && same(&made_art, &symbol_art) && same_patterns && same_placed {
        Cow::Borrowed(doc)
    } else {
        let mut d = doc.clone();
        d.layers.clone_from(&made_layers);
        for (s, a) in d.symbols.iter_mut().zip(&made_art) {
            // test-lint: allow lost-symbol-size other colors and blending do not change the box of the art
            s.art = a.clone();
        }
        for (def, (_, drawn)) in d.patterns.iter_mut().zip(&patterns) {
            def.color_roots_mut().zip(drawn).for_each(|(root, drawn)| root.clone_from(drawn));
        }
        if !same_placed {
            for (key, art) in placed_keys.iter().zip(&made_placed) {
                d.set_placed_art(key, art.clone());
            }
        }
        Cow::Owned(d)
    };
    let layers = (doc.layers.clone(), made_layers);
    let names = (doc.symbols.iter().map(|s| s.name.clone()).collect(), doc.patterns.iter().map(|p| p.name.clone()).collect());
    let refused_shape = how.refused_shape.get();
    let shape_costs = how.shape_costs.into_inner();
    let shape_symbols = how.shape_symbols.into_inner();
    let brushes = how.brushes;
    let brush_marks = how.asked_brush_marks.get().then_some(layout_inputs);
    *kept = Some(Prepared {
        inputs,
        spots,
        brushes,
        brush_marks,
        layers,
        names,
        art: (symbol_art, made_art),
        patterns,
        placed: (placed_art, made_placed),
        shape_costs,
        refused_shape,
        shape_symbols,
    });
    out
}

/// The original colors of a separated drawing, with overprint blends prepared as they are in
/// Overprint Preview. A Bitmap cutoff can then use the same source symbols as ordinary Rasterize.
pub(crate) fn source_colors<'a>(doc: &'a Document, opts: &RenderOptions, kept: &mut Option<Prepared>) -> Option<Cow<'a, Document>> {
    if opts.proof.as_ref().is_some_and(|proof| proof.separations.is_some()) {
        let source = RenderOptions { overprint_preview: true, ..Default::default() };
        Some(prepare(doc, &source, kept))
    } else {
        *kept = None;
        None
    }
}

/// The source and plate-prepared art of each pattern, with that its stand-in paint is from
/// ([`vectorcraft_doc::PatternDef::color_roots`]), reusing the previous tile's art by position.
fn prepare_patterns(doc: &Document, earlier: Option<&Prepared>, how: &How) -> Vec<ArtPair> {
    let empty = (Vec::new(), Vec::new());
    doc.patterns
        .iter()
        .enumerate()
        .map(|(i, def)| {
            let (was, made) = earlier.and_then(|k| k.patterns.get(i)).unwrap_or(&empty);
            let roots: Vec<Arc<Node>> = def.color_roots().cloned().collect();
            let drawn = prepare_list(&roots, was, made, how);
            (roots, drawn)
        })
        .collect()
}

/// `nodes` as drawn with `how` ([`prepare_node`]), each against its earlier version in `was`: the
/// node at its place when that node has its id, else the node with its id. `made` holds the art
/// drawn for `was`, place by place, over its knockout shape where it has one
/// ([`How::keep_knockout_shapes`]).
fn prepare_list(nodes: &[Arc<Node>], was: &[Arc<Node>], made: &[Arc<Node>], how: &How) -> Vec<Arc<Node>> {
    let around = how.around.get();
    prepare_list_in(nodes, was, made, how, &|_| around)
}

/// [`prepare_list`] with what `around` gives around each node, by its place.
fn prepare_list_in(nodes: &[Arc<Node>], was: &[Arc<Node>], made: &[Arc<Node>], how: &How, around: &dyn Fn(usize) -> Around) -> Vec<Arc<Node>> {
    let outer = how.around.get();
    let mut places: Option<HashMap<NodeId, usize>> = None;
    nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let at = match was.get(i) {
                Some(w) if w.id == n.id => Some(i),
                _ => places.get_or_insert_with(|| was.iter().enumerate().map(|(j, w)| (w.id, j)).collect()).get(&n.id).copied(),
            };
            how.around.set(around(i));
            let node = prepare_node(n, at.and_then(|j| Some((was.get(j)?, over_its_knockout_shape(made.get(j)?)))), how);
            how.around.set(outer);
            node
        })
        .collect()
}

/// `n` as drawn with `how`: the art of `earlier` (a node and the art drawn for it) when that art
/// was made from `n` itself; else a copy of `n` with its own fills and strokes changed
/// ([`How::apply`]) and its members prepared against those of `earlier` ([`prepare_list`]), or `n`
/// itself when neither changes.
fn prepare_node(n: &Arc<Node>, earlier: Option<(&Arc<Node>, &Arc<Node>)>, how: &How) -> Arc<Node> {
    // Revisit subtrees that used room so their shapes are charged in preparation order.
    if let Some((was, made)) = earlier
        && Arc::ptr_eq(was, n)
        && how.earlier_shape_cost(made) == 0
    {
        return made.clone();
    }
    // An object-level transparent Bitmap, or a filter that redraws the art from its tones, first
    // draws this whole subtree in its own source colors. The resulting image is separated
    // afterward, just as Object › Rasterize's is. 3D art is made from the whole object in its own
    // colors too, and separated afterward ([`generated_three_d`]). Overprints darken here, so the
    // groups around them are drawn over what is below.
    if how.keeps_colors(n) {
        // The prepared frame keeps a separate identity from the source node, even when its paints agree.
        let mut source = Arc::new(Node::clone(n));
        how.blend_on_spot_plates(&mut source);
        how.darken(&mut source, None);
        let around = how.around.get().with_made(n);
        let inkless = if around.knocks_out && how.makes_recolored_overprints(n) {
            Some(InklessOverprints::KnockOut)
        } else if around.leaves_out() && !around.knocks_out {
            Some(InklessOverprints::LeftOut { follows_strokes: around.follows_strokes })
        } else {
            None
        };
        if inkless.is_some() {
            Arc::make_mut(&mut source).extras_mut().inkless_overprints = inkless;
        }
        return source;
    }
    let before = how.shape_nodes_left.get();
    let made = prepare_own(n, earlier, how);
    how.record_shape_cost(&made, before);
    made
}

/// [`prepare_node`] for a node whose own colors are separated: `n` with its fills and strokes
/// changed and its members prepared.
fn prepare_own(n: &Arc<Node>, earlier: Option<(&Arc<Node>, &Arc<Node>)>, how: &How) -> Arc<Node> {
    let brushed_blend = how.plates.is_some() && blends_brushed_stroke(n);
    let around = how.around.replace(how.around.get().with(n));
    let made = prepare_within(n, earlier, how, brushed_blend);
    how.around.set(around);
    made
}

/// [`prepare_own`] with `n` in what `how` has around it.
fn prepare_within(n: &Arc<Node>, earlier: Option<(&Arc<Node>, &Arc<Node>)>, how: &How, brushed_blend: bool) -> Arc<Node> {
    let members = n.children().map(|ch| {
        // The strokes of a blend that held no brushed stroke did not keep their paints, and the
        // members of an object that kept its own colors were not separated. The members of a group that
        // changes to or from the Normal blend mode, isolation, or a knockout setting are made again too.
        let same_group = |was: &Node| was.knockout == n.knockout && Around::default().with(was) == Around::default().with(n);
        let earlier = earlier.filter(|(was, _)| (!brushed_blend || blends_brushed_stroke(was)) && !how.keeps_colors(was) && same_group(was));
        let (was, made) = earlier.and_then(|(w, m)| Some((w.children()?.as_slice(), m.children()?.as_slice()))).unwrap_or_default();
        let outer = how.in_brushed_blend.replace(how.in_brushed_blend.get() || brushed_blend);
        let knocks_out = !crate::effects::combines_members(n) && n.knocks_out(how.knockout.get());
        let knockout = how.knockout.replace(knocks_out);
        let mut members = prepare_list(ch, was, made, how);
        how.knockout.set(knockout);
        how.in_brushed_blend.set(outer);
        if knocks_out {
            let clip = n.clipping_path_index();
            how.keep_knockout_shapes(ch, &mut members, made, &|i| clip == Some(i));
        }
        members
    });
    let same_members = match (&members, n.children()) {
        (Some(m), Some(ch)) => m.iter().zip(ch).all(|(a, b)| Arc::ptr_eq(a, b)),
        _ => true,
    };
    if same_members && !how.changes(n) {
        return n.clone();
    }
    let mut own = Node::clone(n);
    if let Some(ch) = own.children_mut() {
        ch.clear();
    }
    let mut a = Arc::new(own);
    how.apply(&mut a, n);
    if let (Some(m), Some(ch)) = (members, Arc::make_mut(&mut a).children_mut()) {
        *ch = m;
    }
    // A picture in display colors can't leave out a paint on some plates only. Multiply and Color Burn leave
    // the inks that an object lacks as they are, so drawn alone it doesn't blend the art below with itself.
    if how.shows_composite() && !how.around.get().isolated && overprints_alone(n) {
        Arc::make_mut(&mut a).isolate = true;
    }
    a
}

/// Center of the one-point document cell that contains `at`, using the last cell at the far edge.
pub fn plate_sample_center(doc: &Document, at: craft_geom::Point) -> Option<craft_geom::Point> {
    if !doc.within_limit(at) {
        return None;
    }
    let edge = doc.coord_limit() - 0.5;
    let center = |axis: f64| (axis.floor() + 0.5).min(edge);
    Some(craft_geom::Point::new(center(at.x), center(at.y)))
}

/// Sample the composited coverage of one ink where the preview would draw it. The grayscale
/// plate uses white for no ink, including empty paper, and does not include editor marks. `None` for
/// a point off the canvas, or when there isn't enough memory for the inks of an image there.
pub fn sample_plate(renderer: &mut crate::Renderer, doc: &Document, setup: &ProofSetup, plate: &str, at: craft_geom::Point) -> Option<f64> {
    let at = plate_sample_center(doc, at)?;
    let region = craft_geom::Rect::new(at.x - 0.5, at.y - 0.5, at.x + 0.5, at.y + 0.5);
    let opts = RenderOptions {
        background: Some([255; 4]),
        artboards: false,
        skip_templates: true,
        proof: Some(ProofSetup { separations: Some(vec![plate.to_string()]), every_plate: false, ..setup.clone() }),
        ..Default::default()
    };
    let failed = crate::decode_failures();
    let sample = renderer.render_region_with(doc, region, 1.0, &opts);
    if crate::DecodeFailures::since(failed).no_memory_for_inks() {
        return None;
    }
    let [gray, _, _, _] = *sample.pixels.as_chunks::<4>().0.first()?;
    Some(f64::from(255 - gray) * 100.0 / 255.0)
}

/// The sRGB color of a full-coverage process or spot ink.
fn ink_rgb(doc: &Document, c: &Cms, plate: &str) -> [f32; 3] {
    if let Some(i) = PROCESS_PLATES.iter().position(|name| *name == plate) {
        let mut ink = [0.0; 4];
        ink[i] = 1.0;
        return c.cmyk_to_srgb(ink, false);
    }
    spot_color(doc, plate).map_or([0.0; 3], |color| c.display_rgb(&color))
}

/// Color a solo plate after its objects and images have composited in neutral grayscale.
fn tint_plate(pixels: &mut [u8], rgb: [f32; 3], reference: Option<&[u8]>, visibility: Option<&[Vec<u8>; 2]>) {
    let rgb = rgb.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u16);
    let reference = reference.filter(|reference| reference.len() == pixels.len()).map(|reference| reference.as_chunks::<4>().0);
    let visibility = visibility.filter(|[dark, light]| dark.len() == pixels.len() && light.len() == pixels.len());
    for (at, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        // Separated artwork is neutral. Chroma belongs to an editor mark already composited
        // with the artwork, including at type edges, and keeps that displayed color.
        if px[0] != px[1] || px[1] != px[2] {
            continue;
        }
        // The reference carries ink coverage without editor paint. Visibility attenuates
        // tint where a blended mark survives later artwork.
        let [r, g, b, alpha] = reference.map_or(*px, |sample| sample[at]);
        let preserved = visibility.map_or(0, |[dark, light]| {
            let offset = at * 4;
            dark[offset].abs_diff(light[offset]).max(dark[offset + 1].abs_diff(light[offset + 1])).max(dark[offset + 2].abs_diff(light[offset + 2]))
        });
        let coverage = (u16::from(alpha.saturating_sub(r.max(g).max(b))) * u16::from(255 - preserved) + 127) / 255;
        let alpha = px[3];
        for (out, &ink) in px[..3].iter_mut().zip(&rgb) {
            *out = out.saturating_add(((coverage * ink + 127) / 255) as u8).min(alpha);
        }
    }
}

/// Soft-proof the rendered (premultiplied RGBA8) pixels in place.
pub(crate) fn post(pixels: &mut [u8], opts: &RenderOptions, doc: &Document, guide_reference: Option<&[u8]>, visibility: Option<&[Vec<u8>; 2]>) {
    let Some(proof) = opts.proof.as_ref() else { return };
    if proof.separations.is_some() {
        if let Some(plate) = colored_plate(opts) {
            tint_plate(pixels, ink_rgb(doc, &cms::active(), plate), guide_reference, visibility);
        }
        return;
    }
    if preserves(proof) || matches!(proof.target, ProofTarget::MonitorRgb | ProofTarget::Srgb) {
        return;
    }
    let lut = cms::active().proof_lut(proof);
    let mut last_in = [0u8; 4];
    let mut last_out = [0u8; 4];
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            continue;
        }
        if *px == last_in {
            px.copy_from_slice(&last_out);
            continue;
        }
        last_in.copy_from_slice(px);
        let un = |c: u8| if a == 255 { c } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
        let out = lut.apply8([un(px[0]), un(px[1]), un(px[2])]);
        for i in 0..3 {
            px[i] = if a == 255 { out[i] } else { ((out[i] as u32 * a as u32 + 127) / 255) as u8 };
        }
        last_out.copy_from_slice(px);
    }
}

/// Solid color `[r, g, b, a]` (straight alpha) under the art of a frame drawn with `opts`: with a
/// proof that [`preserves`] the numbers, whose art [`prepare`] proofs before drawing, as the
/// proof's device shows it (white paper takes Simulate Paper Color's tint), so the art's
/// transparency and edges mix with it as they print; else as it is.
pub(crate) fn under_art(opts: &RenderOptions, [r, g, b, a]: [u8; 4]) -> [u8; 4] {
    let Some(proof) = preserving(opts) else { return [r, g, b, a] };
    let [r, g, b] = cms::active().proof_srgb([r, g, b].map(|v| f32::from(v) / 255.0), proof).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    [r, g, b, a]
}

/// View-level proof state (View → Proof Setup / Proof Colors / Overprint Preview, Separations
/// Preview panel). Process-wide: the app has one proof state for all windows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProofView {
    /// View → Proof Setup.
    pub setup: ProofSetup,
    /// View → Proof Colors.
    pub proof_colors: bool,
    /// View → Overprint Preview.
    pub overprint: bool,
    /// Separations Preview: `Some(visible plates)` when on.
    pub separations: Option<Vec<String>>,
    /// Separations Preview shows every plate, those found after it was turned on included:
    /// `separations` then holds the plates there were when this was set.
    pub every_plate: bool,
    /// Whether a single visible plate shows in its ink color.
    pub color_single_plate: bool,
}

impl ProofView {
    /// Whether the plate `name` shows. Every plate does while Separations Preview is off.
    pub fn shows_plate(&self, name: &str) -> bool {
        self.every_plate || self.separations.as_ref().is_none_or(|shown| shown.iter().any(|plate| plate == name))
    }

    /// Turns Separations Preview on with every plate shown, `plates` being those there are now.
    pub fn show_every_plate(&mut self, plates: &[String]) {
        self.separations = Some(plates.to_vec());
        self.every_plate = true;
    }

    /// Turns Separations Preview on with only the plates named shown.
    pub fn show_plates(&mut self, plates: Vec<String>) {
        self.separations = Some(plates);
        self.every_plate = false;
    }
}

static VIEW: RwLock<Option<ProofView>> = RwLock::new(None);

pub fn view() -> ProofView {
    VIEW.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

pub fn set_view(v: ProofView) {
    *VIEW.write().unwrap_or_else(|e| e.into_inner()) = Some(v);
}

/// The proof to pass in [`RenderOptions::proof`] for the current view state.
pub fn active_proof() -> Option<ProofSetup> {
    proof_from_view(view())
}

fn proof_from_view(v: ProofView) -> Option<ProofSetup> {
    match v.separations {
        Some(s) => Some(ProofSetup { separations: Some(s), every_plate: v.every_plate, ..v.setup }),
        None if v.proof_colors => Some(ProofSetup { separations: None, every_plate: false, ..v.setup }),
        None => None,
    }
}

/// Whether [`RenderOptions::overprint_preview`] should be on (Separations Preview implies it).
pub fn overprint_preview_on() -> bool {
    VIEW.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|v| v.overprint || v.separations.is_some())
}

/// Whether one visible plate should use its ink color.
pub fn color_single_plate() -> bool {
    VIEW.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|v| v.color_single_plate)
}
