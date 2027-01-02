//! The internal clipboard and system clipboard interchange.
//!
//! Copy keeps the objects together with the document resources they use ([`Clipboard`]), so
//! pasting into any document brings those along (see `resources`).
//!
//! System clipboard: the copied objects as SVG markup (what other apps paste), and SVG markup from
//! other apps turned into clipboard objects (pasted with the Paste commands). The UI owns the
//! platform clipboard; these commands only convert. Within VectorCraft the internal clipboard stays
//! lossless (live effects, masks, symbols); SVG is the outside format, with PNG, PDF and plain
//! text besides it (see `flavours`).

mod flavours;
#[cfg(test)]
mod layer_tests;
#[cfg(feature = "craft-objects")]
pub mod objects;
mod private;
pub(crate) mod resources;
mod table;
mod type_paste;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use craft_geom::{PathData, Rect};
use serde_json::{Value, json};
use vectorcraft_brush::Brush;
use vectorcraft_color::{Color, Swatch};
use vectorcraft_doc::{
    ChangedMasks, ColorMode, ColorProfiles, Document, EmptyInstances, GraphDesign, GraphicStyle, ImageBlob, Node, NodeId, NodeKind, PatternDef,
    RasterEffectsSettings, Selection, Symbol, TextObject, TextStyleDef, TypeFragment, name_template_sources_in_with, name_template_sources_with,
};

#[cfg(feature = "craft-objects")]
pub use craft_objects::{Report, model::Feature};
#[cfg(feature = "craft-objects")]
pub use flavours::OBJECTS;
pub use flavours::{
    AI, AICB, BITMAP, COPIES, DWG, DXF, EMF, EPS, FILE_HEAD, FREEHAND, FREEHAND_8, FREEHAND_9, FREEHAND_10, FREEHAND_11, FREEHAND_MX, Flavour, HPGL,
    PASTE_ORDER, PDF, PNG, PUBLIC_ORDER, SVG, TEXT, file_flavour, is_address, names_a_picture, table_before_picture, types_after,
};
pub use flavours::{ArtRead, art_command, read_art};
pub use flavours::{ImageRead, ImageWork, ImportedImage, read_image, read_pixels};
pub use flavours::{MadeFlavour, put_metafile_after_picture};
pub use private::PRIVATE;
pub(crate) use resources::SwatchChoices;
pub use resources::{ArtResources, SymbolOptions, art_resources};

use super::links::LinkPaths;
use super::{CommandSpec, Result, Session, always, bad, cmd, has_doc, optional_point, recorded_number_or, str_param};
use crate::DocState;
use crate::file_access::ScopeHandle;
use crate::session::each_text_in;

pub fn specs() -> Vec<CommandSpec> {
    let mut v = vec![
        cmd!(query "clipboard.exportSvg", "Clipboard as SVG", [], None, "{} → {svg, warnings: [text] (as for document.export: art the SVG leaves out or changes)} the copied objects as standalone SVG ({svg: null} when the clipboard is empty), the size of what they draw (brush art and effects included), its width and height in a unit set by the source document's units (mm for millimeters, Q and Ha; cm for centimeters and meters; in for inches, feet, feet and inches, and yards; pc for picas; pt for points; none for pixels). Under automation read roots it is refused while the SVG would name a linked image's file outside them (an image whose pixels the clipboard doesn't hold; a relative path is followed from where the document the objects came from was when they were copied). An error when edit.paste refuses the objects for the opacity mask they share", always, export_svg),
        cmd!(
            query "clipboard.importSvg",
            "Load SVG into Clipboard",
            [],
            None,
            "{svg | dataBase64 (SVG or SVGZ bytes), center?: [x, y]} replace the clipboard with the SVG's objects (and the images, patterns and symbols they use), centred on `center` (default: the first artboard) → {count, warnings: [text] (what reading the SVG left out or changed)}; the objects of a layer that clips or has an opacity, blend mode, fill, stroke, effect, mask or other look of its own come in as one group with it; then run edit.pasteInPlace",
            has_doc,
            import_svg
        ),
        cmd!(
            query "clipboard.conflicts",
            "Swatch Conflicts",
            [],
            None,
            "{profileMismatch?: as edit.paste, allArtboards?: false (true: for edit.pasteOnAllArtboards, which leaves the background colors of copied artboards behind), into?: {id, start, end, clear?} (as text.paste: for the characters copied last from type, as they paste there; an error when the clipboard holds none)} → {swatches: [{name, document, clipboard, spot}]} the global or spot swatches the copied objects (with into: the copied characters) use whose name the active document gives another colour (`document`/`clipboard`: #rrggbb, the pasted colour as the paste brings it, converted when profileMismatch or the policy converts it): Paste asks Merge or Add for each (pass the answer as edit.paste* or text.paste {swatchConflict}). Pasting back into the document the objects came from raises none, unless the paste converts its colours. An error when edit.paste refuses the objects for the opacity mask they share",
            has_doc,
            conflicts
        ),
        cmd!(
            query "clipboard.profileMismatch",
            "Paste Profile Mismatch",
            [],
            None,
            "{sourceDocument?, ids?: as edit.dropSelection, allArtboards?: false (true: for edit.pasteOnAllArtboards, which leaves the background colors of copied artboards behind), into?: as clipboard.conflicts (not with sourceDocument and ids)} → {mismatches: [{model: \"rgb\"|\"cmyk\", clipboard, document, default: \"preserveNumbers\"|\"convert\", convertible}]} the color models whose colors the copied objects (with sourceDocument and ids: the objects edit.dropSelection drops; with into: the copied characters) use and whose profile in the document they were copied from (its assigned profile, else the working space then; an assigned profile removed since: the working space) is not the active document's: Paste keeps their numbers or converts them into the document's profile as edit.paste*, text.paste and edit.dropSelection {profileMismatch} say, else as the model's policy of edit.colorSettings does (convert: converts; the others: keeps the numbers). convertible: false when either profile is not available (removed with color.removeProfile): the colors then keep their numbers whatever the choice, and default is preserveNumbers. An error when edit.paste or edit.dropSelection refuses the objects for the opacity mask they share. With askMismatchPaste on, the desktop app asks first. Objects from outside an open document have none",
            has_doc,
            profile_mismatch
        ),
    ];
    v.extend(flavours::specs());
    v
}

/// Is `text` SVG markup (as other apps put on the clipboard)?
pub fn looks_like_svg(text: &str) -> bool {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    (t.starts_with("<svg") || t.starts_with("<?xml") || t.starts_with("<!--") || t.starts_with("<!DOCTYPE svg")) && t.contains("<svg")
}

/// Tells this process, or this load of the web app, from another: document ids
/// ([`Clipboard::source_doc`]) are only unique within one. `None` when the system gives no random
/// numbers: a copy then names no source document, and SVG Source edits and patches are refused.
pub(super) fn process_tag() -> Option<u64> {
    if process_tag_disabled_for_test() {
        return None;
    }
    static TAG: std::sync::LazyLock<Option<u64>> = std::sync::LazyLock::new(|| {
        getrandom::u64()
            .inspect_err(|e| log::warn!("copies name no source document, and SVG Source edits and patches are refused: no random numbers ({e})"))
            .ok()
    });
    *TAG
}

#[cfg(test)]
thread_local! {
    static NO_TEST_PROCESS_TAG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn process_tag_disabled_for_test() -> bool {
    NO_TEST_PROCESS_TAG.with(std::cell::Cell::get)
}

#[cfg(not(test))]
const fn process_tag_disabled_for_test() -> bool {
    false
}

#[cfg(test)]
pub(super) struct WithoutProcessTag(bool);

#[cfg(test)]
impl WithoutProcessTag {
    pub(super) fn new() -> Self {
        Self(NO_TEST_PROCESS_TAG.replace(true))
    }
}

#[cfg(test)]
impl Drop for WithoutProcessTag {
    fn drop(&mut self) {
        NO_TEST_PROCESS_TAG.set(self.0);
    }
}

/// Whether `layer` changes how its art draws: hidden, or with a look of its own ([`layer_has_look`]).
pub(super) fn layer_looks(layer: &Node) -> bool {
    !layer.visible || layer_has_look(layer)
}

/// Whether `layer`, hidden or not, has a look of its own: clipping, transparent, masked, or with
/// fills, strokes or effects.
pub(super) fn layer_has_look(layer: &Node) -> bool {
    let plain = Node::new(layer.id, NodeKind::Group { children: vec![], clip: false });
    matches!(layer.kind, NodeKind::Layer { clip: true, .. })
        || layer.opacity != plain.opacity
        || layer.blend != plain.blend
        || layer.isolate != plain.isolate
        || layer.knockout != plain.knockout
        || layer.knockout_shape != plain.knockout_shape
        || !layer.appearance.items.is_empty()
        || !layer.appearance.effects.is_empty()
        || layer.extras().mask.is_some()
}

/// `layer` as an unlocked group of its art, its sublayers as groups too, without ruler guides.
/// `None` for a template layer and one without art.
fn layer_as_group(layer: &Node) -> Option<Node> {
    let NodeKind::Layer { children, clip, template: false, .. } = &layer.kind else { return None };
    let art: Vec<Arc<Node>> = children
        .iter()
        .filter(|c| !c.is_ruler_guide())
        .filter_map(|c| if c.is_layer() { layer_as_group(c).map(Arc::new) } else { Some(c.clone()) })
        .collect();
    if art.is_empty() {
        return None;
    }
    let mut group = layer.clone();
    group.kind = NodeKind::Group { children: art, clip: *clip };
    // A layer is locked to protect its art while the document is edited.
    group.locked = false;
    Some(group)
}

/// How the linked files of a [`Clipboard`] are read: the file access in force where it was copied,
/// and where its links are looked for from. Neither for one read from a file or another app.
#[derive(Clone, Debug, Default)]
pub(crate) struct CopyScope {
    access: Option<ScopeHandle>,
    links: LinkPaths,
}

impl CopyScope {
    /// That of a Copy from the open document `st` on this thread.
    fn of(st: &DocState) -> Self {
        Self { access: Some(ScopeHandle::capture()), links: LinkPaths::of(st) }
    }
}

impl PartialEq for CopyScope {
    // They do not change the clipboard's content.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// What Copy puts on the internal clipboard: the objects and every document resource they use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clipboard {
    /// The copied objects in paint order (document coordinates).
    pub nodes: Vec<Node>,
    /// Complete ordered text threads whose frames are all in the copied nodes.
    pub text_threads: Vec<Vec<NodeId>>,
    /// Blobs of the images the objects show, by key.
    pub images: BTreeMap<String, ImageBlob>,
    /// Symbols the objects place (also inside other symbols and patterns).
    pub symbols: Vec<Symbol>,
    /// The Symbol Options of [`Self::symbols`] (which the document keeps by name), by symbol name.
    pub symbol_options: BTreeMap<String, SymbolOptions>,
    /// Which of [`Self::symbols`] are variants of a dynamic symbol, by name: pasted back into their
    /// document they are its variants again.
    pub symbol_variants: BTreeMap<String, vectorcraft_doc::SymbolVariant>,
    /// Patterns the objects paint with (pasting makes their swatches again).
    pub patterns: Vec<PatternDef>,
    /// Global and spot swatches the objects' colours link to, the tint swatches of the tints they
    /// use and the gradient swatches their gradients came from. Never the built-in [Registration]
    /// swatch, which every document has.
    pub swatches: Vec<Swatch>,
    /// The sources of the tints of [`Self::swatches`], by swatch name ([`Document::tint_sources`]).
    pub tint_sources: BTreeMap<String, vectorcraft_color::gradient::TintSource>,
    /// Graphic styles the objects are linked to.
    pub graphic_styles: Vec<GraphicStyle>,
    pub char_styles: Vec<TextStyleDef>,
    pub para_styles: Vec<TextStyleDef>,
    /// What [`Self::char_styles`] and [`Self::para_styles`] lie over. Pasting leaves it behind: the
    /// document pasted into has its own.
    pub normal_type: NormalType,
    /// Brushes the objects' strokes use.
    pub brushes: Vec<Brush>,
    /// Graph designs the copied graphs draw their columns, bars or markers with. Pasting adds the
    /// ones the document lacks; a design the document has under the same name stays as it is.
    pub graph_designs: Vec<GraphDesign>,
    /// Names of graph designs whose wrap shapes changed before placement.
    pub rewrapped_designs: BTreeSet<String>,
    /// The composite fonts the objects' type, graph labels, dimensions and text styles name.
    pub composite_fonts: Vec<vectorcraft_doc::CompositeFont>,
    /// The artboard the objects were copied from (none when they lie on no artboard; the first of
    /// [`Self::artboards`] when there are any): Paste on All Artboards keeps their offset to it.
    pub source_artboard: Option<Rect>,
    /// Per object: the layer or sublayer it was copied from and the layers around it (Paste
    /// Remembers Layers); none when that layer has no name.
    pub source_layers: Vec<Option<SourceLayer>>,
    /// The open document the objects came from ([`DocState::uid`]): pasting back into it uses its
    /// own resources as they are now.
    pub source_doc: Option<u64>,
    /// File access in force and the document's location at Copy, kept in memory for deferred encoders.
    pub(crate) copy_scope: CopyScope,
    /// The artboards copied with the Artboard tool (`artboard.copy`); `nodes` are then their art.
    /// Pasting adds a copy of each with the art.
    pub artboards: Vec<vectorcraft_doc::Artboard>,
    /// The selected ruler guides copied with (or without) the objects (#3226), as canvas guides on
    /// no layer: pasting puts them on the layer new art goes to, moved as the objects are.
    pub guides: Vec<vectorcraft_doc::Guide>,
    /// The Symbol Set Density recorded at Copy for each copied symbol set, by its id in
    /// [`Self::nodes`]: a pasted set packs from it.
    pub set_densities: BTreeMap<NodeId, Value>,
    /// [`Self::set_densities`] for the symbol sets in the art of the symbols, patterns, graph designs and
    /// brushes that the objects use, by their ids there.
    pub stored_set_densities: BTreeMap<NodeId, Value>,
    /// The RGB and CMYK profiles the objects' colors showed through in the document they were
    /// copied from (its assigned profiles, else the working spaces then), by name. Shared copies
    /// that have already been converted carry the profiles their colors were decoded into.
    /// Paste compares them with the destination's
    /// ([`super::colormgmt::paste_mismatches`]).
    pub source_profiles: Option<[String; 2]>,
    /// The colors were converted for this paste ([`super::colormgmt::paste_profiles`]): back in the
    /// source document its resources of the same names are compared with them, as another
    /// document's are, while its layers are still found by id.
    pub colors_converted: bool,
    /// The objects' type was reset for this paste to these attributes of the document it is pasted
    /// into (Paste without Formatting): its family is that document's, not one of
    /// [`Self::composite_fonts`].
    pub(crate) unformatted: Option<Arc<super::textstyles::PlainType>>,
    /// The objects were read from another app's data (`clipboard.importEmf` and the like): the
    /// tiles of their patterns move with them when they are pasted.
    pub foreign: bool,
    /// The units of the document the objects came from. The clipboard's SVG writes its size in
    /// them, as Save As SVG writes that document's.
    pub units: vectorcraft_doc::Unit,
    /// Document Setup › Don't Fill Open Paths of the document the objects came from: what Copy
    /// offers other apps draws their open paths without fills. The objects keep the fills, and a
    /// paste follows the setting of the document it goes to.
    pub dont_fill_open_paths: bool,
    /// The color and raster effects settings of the document the objects came from, which what Copy
    /// offers other apps is drawn with ([`Self::shown_document`]). A paste follows the settings of
    /// the document it goes to.
    pub source_settings: SourceSettings,
    /// The type a Copy or Cut in the Type tool took, at its size in the document, for a paste
    /// into type being edited; none for copied objects. [`Self::nodes`] then holds it as point
    /// type.
    pub type_range: Option<Arc<TypeFragment>>,
    /// The bitmap another app copied that [`Self::nodes`] show, as `clipboard.importImage` read it.
    pub imported: Option<Arc<ImportedImage>>,
    /// What reading the SVG, PDF, EPS, metafile or CAD drawing the objects came from left out or
    /// changed, including warnings from measuring art read for placement.
    pub read_warnings: Vec<String>,
    /// When the copied type was measured, as [`Document::type_measured`] says it of a document's:
    /// type measured before the fonts last changed is measured again ([`Session::poll_fonts`]).
    pub type_measured: vectorcraft_doc::TypeMeasured,
    /// The canvas of the document the objects came from: its coordinate limit bounds the Auto Size
    /// frames measured again here.
    pub source_canvas: vectorcraft_doc::CanvasKind,
    /// How many more objects one paste of a copy makes because its objects share opacity masks, as
    /// paths copied out of a compound path do ([`super::object::shared_mask_objects`]). Counted at
    /// Copy: converting the colors or measuring the type of [`Self::nodes`] gives each object a mask of
    /// its own.
    pub shared_mask_objects: usize,
    /// How many more objects than [`Self::shared_mask_objects`] a copy that holds [`Self::symbols`],
    /// [`Self::patterns`] and [`Self::graph_designs`] too has, because objects in their art share opacity
    /// masks with each other or with the objects copied. Counted when they are gathered. The art of a brush
    /// shares none.
    pub shared_definition_masks: usize,
    /// The `clipboard.import*` command that put the objects here; none for a copy.
    pub import: ImportStamp,
}

/// The settings of a document that its colors and raster effects (shadows, glows, blurs) are drawn
/// and exported with.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SourceSettings {
    /// A CMYK document shows a CMYK image through its own profile, never through the one the image
    /// embeds.
    pub color_mode: ColorMode,
    pub color_profiles: ColorProfiles,
    /// Whether spot colors defined in Lab show from their Lab values ([`Document::spot_use_lab`]).
    pub spot_use_lab: bool,
    /// Keeps the bytes of [`Self::color_profiles`] the document's file carried
    /// ([`Document::profile_owners`]).
    #[serde(skip)]
    pub profile_owners: vectorcraft_color::cms::ProfileOwners,
    pub raster_effects: RasterEffectsSettings,
    pub raster_effects_ppi: f64,
}

impl SourceSettings {
    fn of(d: &Document) -> Self {
        Self {
            color_mode: d.color_mode,
            color_profiles: d.color_profiles.clone(),
            spot_use_lab: d.spot_use_lab,
            profile_owners: d.profile_owners.clone(),
            raster_effects: d.raster_effects.clone(),
            raster_effects_ppi: d.raster_effects_ppi,
        }
    }

    /// Settings read from another process, within the limits a document's file is held to.
    fn within_limits(mut self) -> Self {
        let around = self.raster_effects.add_around;
        self.raster_effects.add_around = around.clamp(0.0, vectorcraft_doc::rastersettings::MAX_ADD_AROUND);
        self.raster_effects_ppi = Some(self.raster_effects_ppi).filter(|v| v.is_finite()).unwrap_or(72.0).clamp(1.0, 2400.0);
        self
    }

    /// The names in [`Self::color_profiles`] of profiles that the document's own file carried.
    fn carried_names(&self) -> impl Iterator<Item = &str> {
        use vectorcraft_color::cms;
        let tags = [&self.color_profiles.rgb, &self.color_profiles.cmyk];
        tags.into_iter().flatten().map(String::as_str).filter(|n| cms::document_profile_name(n).is_some())
    }

    /// The ICC files of the profiles that the document's own file carried, by name. Another process
    /// doesn't have them.
    fn carried_profiles(&self) -> BTreeMap<String, Vec<u8>> {
        self.carried_names().filter_map(|n| Some((n.to_string(), vectorcraft_color::cms::icc_bytes(n).ok()?.to_vec()))).collect()
    }

    /// Register the ones of `profiles` that these settings name ([`Self::carried_profiles`]), and keep
    /// them as long as the settings.
    fn adopt_profiles(&mut self, profiles: &BTreeMap<String, Vec<u8>>) {
        let owners: Vec<_> = self
            .carried_names()
            .filter_map(|name| {
                let made = vectorcraft_color::cms::register_document_icc(profiles.get(name)?, name);
                made.inspect_err(|e| log::warn!("clipboard profile {name}: {e}")).ok()?.1
            })
            .collect();
        self.profile_owners.extend(owners);
    }

    fn give(&self, d: &mut Document) {
        d.color_mode = self.color_mode;
        d.color_profiles = self.color_profiles.clone();
        d.spot_use_lab = self.spot_use_lab;
        d.profile_owners = self.profile_owners.clone();
        d.raster_effects = self.raster_effects.clone();
        d.raster_effects_ppi = self.raster_effects_ppi;
    }
}

/// The settings of a new document.
impl Default for SourceSettings {
    fn default() -> Self {
        Self {
            color_mode: ColorMode::default(),
            color_profiles: ColorProfiles::default(),
            spot_use_lab: true,
            profile_owners: Default::default(),
            raster_effects: RasterEffectsSettings::default(),
            raster_effects_ppi: 72.0,
        }
    }
}

/// Names the `clipboard.import*` command that filled a [`Clipboard`], so a host with a system
/// clipboard can tell a new import from the last one it saw. Each import in the process gets a
/// larger number. A note about the clipboard, not its content: two clipboards are equal whatever
/// it holds.
#[derive(Clone, Copy, Debug, Default)]
pub struct ImportStamp(u64);

impl ImportStamp {
    /// A stamp for the import running now.
    fn next() -> Self {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1)
    }

    /// The import's number; `None` when no import filled the clipboard.
    pub fn number(self) -> Option<u64> {
        (self.0 != 0).then_some(self.0)
    }
}

impl PartialEq for ImportStamp {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// The Normal styles of the document a copy was made in, by which its other text styles are read.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NormalType {
    /// `[Normal Character Style]`, when the document redefined it.
    pub char_style: Option<TextStyleDef>,
    /// `[Normal Paragraph Style]`, when the document redefined it.
    pub para_style: Option<TextStyleDef>,
    /// The fill of type that no style gives any ([`Document::normal_char_default_color`]).
    pub color: Option<vectorcraft_color::Color>,
    /// The swatches the two styles link to that [`Clipboard::swatches`] does not hold.
    pub swatches: Vec<Swatch>,
}

impl NormalType {
    fn of(d: &Document) -> Self {
        let named = |defs: &[TextStyleDef], name: &str| defs.iter().find(|s| s.name == name).cloned();
        Self {
            char_style: named(&d.char_styles, super::textstyles::NORMAL_CHAR),
            para_style: named(&d.para_styles, super::textstyles::NORMAL_PARA),
            color: d.normal_char_default_color,
            swatches: vec![],
        }
    }
}

/// The layer an object was copied from, as Paste Remembers Layers finds it again: the top-level
/// layer first, down to the layer or sublayer that holds the object.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SourceLayer {
    /// The layers' ids in the source document ([`Clipboard::source_doc`]).
    pub ids: Vec<NodeId>,
    /// The layers' names (an unnamed layer above the one that holds the object is "").
    pub names: Vec<String>,
}

impl SourceLayer {
    /// The layers around the object `anc` ends with ([`Document::ancestry`]); none when the layer
    /// that holds it has no name.
    fn of(d: &Document, anc: &[NodeId]) -> Option<Self> {
        let layers: Vec<&Node> = anc.iter().rev().skip(1).filter_map(|a| d.node(*a).filter(|l| l.is_layer())).collect();
        layers.first()?.name.as_ref()?;
        Some(Self {
            ids: layers.iter().rev().map(|l| l.id).collect(),
            names: layers.iter().rev().map(|l| l.name.clone().unwrap_or_default()).collect(),
        })
    }
}

/// Indices of segments selected on `sp` (either explicitly or via incident anchors).
pub(crate) fn subpath_selected_segments(
    sp: &craft_geom::SubPath,
    si: usize,
    seg_refs: Option<&BTreeSet<(usize, usize)>>,
    anchor_refs: Option<&BTreeSet<(usize, usize)>>,
) -> BTreeSet<usize> {
    let seg_count = sp.segment_count();
    if seg_count == 0 {
        return BTreeSet::new();
    }
    let n = sp.anchors.len();
    let mut selected_segs = BTreeSet::new();

    // Segments picked anywhere on the path leave anchors out of it, as Clear does.
    let has_explicit_segs = seg_refs.is_some_and(|segments| !segments.is_empty());
    if has_explicit_segs {
        if let Some(segments) = seg_refs {
            selected_segs.extend(super::path::subpath_refs(segments, si).filter(|&seg| seg < seg_count));
        }
        return selected_segs;
    }

    if let Some(anchors) = anchor_refs {
        let sub_anchors: BTreeSet<usize> = super::path::subpath_refs(anchors, si).filter(|&a| a < n).collect();
        if !sub_anchors.is_empty() {
            for i in 0..seg_count {
                let next = (i + 1) % n;
                if sub_anchors.contains(&i) && sub_anchors.contains(&next) {
                    selected_segs.insert(i);
                }
            }

            for &i in &sub_anchors {
                let prev_selected = if sp.closed { sub_anchors.contains(&((i + n - 1) % n)) } else { i > 0 && sub_anchors.contains(&(i - 1)) };
                let next_selected = if sp.closed { sub_anchors.contains(&((i + 1) % n)) } else { i + 1 < n && sub_anchors.contains(&(i + 1)) };
                if !prev_selected && !next_selected {
                    if sp.closed {
                        selected_segs.insert((i + n - 1) % n);
                        selected_segs.insert(i);
                    } else {
                        if i > 0 {
                            selected_segs.insert(i - 1);
                        }
                        if i < seg_count {
                            selected_segs.insert(i);
                        }
                    }
                }
            }
        }
    }

    selected_segs
}

/// When direct selection is active on a path (some anchors or segments selected), extract only
/// the selected runs as new open path nodes (with retracted endpoint handles). Returns `None`
/// when the node is selected whole or is not a path.
pub(crate) fn extract_direct_selection(node: &Node, selection: &Selection) -> Option<Vec<Node>> {
    let seg_refs = selection.segments.get(&node.id);
    let anchor_refs = selection.anchors.get(&node.id);
    if seg_refs.is_none() && anchor_refs.is_none() {
        return None;
    }
    let path = node.path_data()?;
    let mut subpath_segs = Vec::new();
    let mut total_segs = 0;
    let mut total_selected = 0;

    for (si, sp) in path.subpaths.iter().enumerate() {
        let segs = subpath_selected_segments(sp, si, seg_refs, anchor_refs);
        total_segs += sp.segment_count();
        total_selected += segs.len();
        subpath_segs.push(segs);
    }

    if total_selected == 0 {
        return None;
    }

    // When every segment of the path is selected, copy the object unchanged.
    if total_segs > 0 && total_selected == total_segs {
        return None;
    }

    let mut pieces = vec![];
    for (sp, selected_segs) in path.subpaths.iter().zip(subpath_segs) {
        let seg_count = sp.segment_count();
        if selected_segs.is_empty() || seg_count == 0 {
            continue;
        }
        let unselected: BTreeSet<usize> = (0..seg_count).filter(|i| !selected_segs.contains(i)).collect();
        let surviving = if unselected.is_empty() { vec![sp.clone()] } else { super::path::without_segments(sp.clone(), &unselected) };
        for surviving_sp in surviving {
            let mut piece = node.clone();
            if let NodeKind::Path { rule, clipping, guide, .. } = &node.kind {
                piece.kind = NodeKind::Path { path: PathData::single(surviving_sp), rule: *rule, live: None, clipping: *clipping, guide: *guide };
            }
            pieces.push(piece);
        }
    }
    if pieces.is_empty() { None } else { Some(pieces) }
}

/// Does Copy take `node` unchanged under direct selection, as [`extract_direct_selection`]
/// returning `None` means: no anchors or segments of it are picked, it is not a path, or the
/// picked ones cover every segment?
pub(crate) fn copied_whole(node: &Node, selection: &Selection) -> bool {
    let seg_refs = selection.segments.get(&node.id);
    let anchor_refs = selection.anchors.get(&node.id);
    if seg_refs.is_none() && anchor_refs.is_none() {
        return true;
    }
    let Some(path) = node.path_data() else { return true };
    let (mut total_segs, mut total_selected) = (0, 0);
    for (si, sp) in path.subpaths.iter().enumerate() {
        total_segs += sp.segment_count();
        total_selected += subpath_selected_segments(sp, si, seg_refs, anchor_refs).len();
    }
    total_selected == 0 || total_selected == total_segs
}

/// An id above `other` and the ids of the objects in `nodes`, those in opacity masks included: a layer that takes
/// it leaves them theirs ([`Document::fix_next_id`]).
fn id_above(nodes: &[Node], other: u64) -> NodeId {
    let (mut top, mut masks) = (other, HashSet::new());
    for n in nodes {
        vectorcraft_doc::swatches::walk_with_masks_once(n, &mut masks, &mut |c| top = top.max(c.id.0));
    }
    NodeId(top.saturating_add(1))
}

/// Union of the visual bounds of `nodes`, with symbol instances measured by the symbols of `d`.
fn visual_bounds_in(d: &Document, nodes: &[Node]) -> Option<Rect> {
    let symbols = d.symbol_boxes();
    nodes.iter().filter_map(|n| n.visual_bounds_with(&symbols)).reduce(|a, b| a.union(b))
}

/// [`Clipboard::shown_bounds`] of `nodes`, with symbol instances measured by the symbols of `d`.
fn shown_bounds_in(mut d: Document, nodes: &[Node]) -> Option<Rect> {
    let mut empty = EmptyInstances::new(&d, nodes);
    let art: Vec<Node> = nodes
        .iter()
        .filter(|n| !n.is_guide())
        .map(|n| {
            let n = empty.hidden_in(n);
            n.without_guides().unwrap_or_else(|| n.into_owned())
        })
        .collect();
    let (symbols, made) = empty.into_symbols();
    d.symbols = symbols;
    for (name, of) in made {
        SymbolOptions::of(&d, &of).give(&mut d, &name);
    }
    let symbols = d.symbol_boxes();
    art.into_iter()
        .filter_map(|n| {
            // Pruned as the member of a plain group, so that the object itself is left out when it
            // is hidden or shows no art.
            let group = Node::group(NodeId(0), vec![Arc::new(n)]);
            let shown = vectorcraft_doc::without_hidden_members(&group, false).unwrap_or(group);
            shown.children()?.first()?.visual_bounds_with(&symbols)
        })
        .reduce(|a, b| a.union(b))
}

/// The bounds that the pasted objects `ids` have in `d`, measured as [`Clipboard::pasted_bounds`] measures the copies
/// before they go in.
pub(crate) fn placed_bounds(d: &Document, ids: &[NodeId], shown: bool) -> Option<Rect> {
    let art = || shown_bounds_in(d.clone(), &ids.iter().filter_map(|id| d.node(*id).cloned()).collect::<Vec<_>>());
    shown.then(art).flatten().or_else(|| d.bounds_of(ids, true))
}

#[cfg(test)]
thread_local! {
    /// Tests: how many documents [`Clipboard::linked_document`] made on this thread.
    pub(crate) static DOCUMENTS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Clipboard {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.artboards.is_empty() && self.guides.is_empty()
    }

    /// Does it hold art (objects or artboards) for other apps? Ruler guides stay in VectorCraft:
    /// a Copy of guides alone empties the system clipboard (#3226).
    pub fn has_art(&self) -> bool {
        !self.nodes.is_empty() || !self.artboards.is_empty()
    }

    /// The type a Copy or Cut in the Type tool takes: bytes `range` of type object `id`, or with
    /// `None` the whole threaded story `id` is a frame of. It is kept for a paste into type
    /// ([`Self::type_range`]) and as point type with the document resources it uses. `None` when
    /// there are no characters to copy.
    pub fn of_type(st: &DocState, id: NodeId, range: Option<std::ops::Range<usize>>) -> Option<Self> {
        Self::of_type_in(&st.doc, Some(st), id, range)
    }

    /// Copies type and its resources from the supplied document snapshot, one of the open document
    /// `source` (`None`: of no open document).
    pub fn of_type_in(doc: &Document, source: Option<&DocState>, id: NodeId, range: Option<std::ops::Range<usize>>) -> Option<Self> {
        let text = |id: NodeId| match &doc.node(id)?.kind {
            NodeKind::Text(t) => Some(t),
            _ => None,
        };
        let copy = |t: &TextObject, a, b| t.fragment_to_document(vectorcraft_text::edit::copy_range(t, a, b));
        let mut fragment = match range {
            Some(r) => copy(text(id)?, r.start, r.end),
            None => {
                let mut all = TypeFragment::default();
                for t in doc.story_of(id).into_iter().filter_map(text) {
                    all.append(copy(t, 0, usize::MAX));
                }
                all
            }
        };
        if fragment.runs.iter().all(|r| r.text.is_empty()) {
            return None;
        }
        let mut t = TextObject::point(craft_geom::Point::ZERO, "", vectorcraft_doc::CharStyle::default());
        t.runs = fragment.runs.clone();
        t.ruby = fragment.ruby.clone();
        t.set_paragraph_styles(fragment.paras.clone());
        t.keep_type_values_in_range();
        let mut clip = Self::gather(doc, vec![Node::new(NodeId(1), NodeKind::Text(Box::new(t)))]);
        clip.source_doc = source.map(|st| st.uid);
        clip.copy_scope = source.map(CopyScope::of).unwrap_or_default();
        clip.source_profiles = Some(super::colormgmt::effective_profiles(doc));
        clip.type_measured = doc.type_measured.clone();
        clip.source_canvas = doc.canvas;
        // As `gather` does for the point type.
        Session::resolve_copied_fonts(doc, &mut fragment.runs);
        clip.type_range = Some(Arc::new(fragment));
        Some(clip)
    }

    /// Objects `roots` of `st`'s document with their resources, source artboard and layers.
    pub(crate) fn copy(st: &DocState, roots: &[NodeId], direct: bool) -> Self {
        let d = &*st.doc;
        let mut nodes = vec![];
        let mut source_layers = vec![];
        // Each compound's bounds, measured once however many of its members are copied.
        let mut compound_bounds: std::collections::HashMap<NodeId, Option<craft_geom::Rect>> = std::collections::HashMap::new();
        for id in roots {
            let (Some(n), Some(anc)) = (d.node(*id), d.ancestry(*id)) else { continue };
            let source_layer = SourceLayer::of(d, &anc);
            let compound_parent = anc.iter().rev().skip(1).find_map(|a| d.node(*a).filter(|p| matches!(p.kind, NodeKind::Compound { .. })));
            // Gradients fitted to the compound's bounds are pinned there, as a split pins them.
            let gradient_box = compound_parent
                .filter(|p| p.appearance.has_unplaced_gradient())
                .and_then(|p| *compound_bounds.entry(p.id).or_insert_with(|| p.geometric_bounds()));
            let pieces = if direct { extract_direct_selection(n, &st.selection) } else { None };
            // An object copied out of a live object or compound path, or its pieces, have its text wrap
            // options, unless what is copied is too large for them.
            let wrap = d.parent_of(*id).and_then(|p| {
                let holder = super::textwrap::wrap_holder_left(d, *id, p, None)?;
                pieces.as_ref().map_or_else(|| super::textwrap::wrap_from_holder(holder, n), |pieces| holder.text_wrap_to_give(pieces))
            });
            // A compound's member or piece copied on its own takes the compound's look (its paint,
            // transparency, opacity mask, pixel alignment and fill rule), so it pastes as it looked.
            // It is linked to the compound's graphic style while it still has that style's look
            // (a gradient pinned to the compound's bounds does not), else to none.
            let inherit_appearance = |mut piece: Node| {
                if wrap.is_some() {
                    piece.extras_mut().wrap = wrap;
                }
                if let Some(parent) = compound_parent
                    && let (NodeKind::Compound { rule: compound_rule, .. }, NodeKind::Path { rule, .. }) = (&parent.kind, &mut piece.kind)
                {
                    *rule = *compound_rule;
                    piece.appearance = parent.appearance.clone();
                    if let Some(bounds) = gradient_box {
                        piece.appearance.pin_gradients(bounds);
                    }
                    super::object::copy_transparency(&mut piece, parent);
                    piece.extras_mut().pixel_aligned = parent.extras().pixel_aligned;
                    let link = parent
                        .extras()
                        .graphic_style
                        .and_then(|g| d.graphic_style_by_id(g))
                        .filter(|g| super::style::in_sync(&piece, g))
                        .map(|g| g.id);
                    piece.extras_mut().graphic_style = link;
                }
                piece
            };
            if let Some(pieces) = pieces {
                for piece in pieces {
                    nodes.push(inherit_appearance(piece));
                    source_layers.push(source_layer.clone());
                }
            } else {
                nodes.push(inherit_appearance(n.clone()));
                source_layers.push(source_layer);
            }
        }
        let shared_mask_objects = super::object::shared_mask_objects(&nodes);
        // Art on no artboard has no source artboard: in-place pastes put it back where it was (#1924).
        let artboard = |nodes: &[Node], art: &Document| {
            let symbols = art.symbol_boxes();
            let bounds = nodes.iter().filter_map(|n| n.visual_bounds_with(&symbols)).reduce(|a, b| a.union(b));
            bounds.and_then(|b| d.artboard_at(b.center())).and_then(|i| d.artboards.get(i)).map(|a| a.rect)
        };
        let mut clip = Self { shared_mask_objects, ..Self::gather_resources(d, nodes) };
        let source_artboard = if !d.unresolved_fonts.is_empty() && clip.check_document_masks().is_ok() {
            clip = Session::resolve_clipboard_fonts(d, clip);
            artboard(&clip.nodes, &clip.measuring_document())
        } else {
            artboard(&clip.nodes, d)
        };
        Self {
            source_artboard,
            source_layers,
            source_doc: Some(st.uid),
            copy_scope: CopyScope::of(st),
            source_profiles: Some(super::colormgmt::effective_profiles(d)),
            type_measured: d.type_measured.clone(),
            source_canvas: d.canvas,
            ..clip
        }
    }

    /// An error when pasting the objects `times` times would copy the opacity masks they share into too
    /// many objects ([`Self::shared_mask_objects`]).
    pub(crate) fn check_mask_copies(&self, times: usize) -> Result<()> {
        super::object::check_mask_objects(self.shared_mask_objects.saturating_mul(times))
    }

    /// An error when a document of the clipboard ([`Self::to_document`]) would copy the opacity masks that
    /// the objects share, and those shared in the art of the symbols, patterns and graph designs they use,
    /// into too many objects.
    pub(crate) fn check_document_masks(&self) -> Result<()> {
        super::object::check_mask_objects(self.shared_mask_objects.saturating_add(self.shared_definition_masks))
    }

    /// How many more objects `d` holds with the symbols, patterns and graph designs added because objects
    /// in their art share opacity masks. `same_doc`: `d` is the document the objects came from, which gets
    /// only the definitions it no longer has. Once the clipboard gives each object a mask of its own, the
    /// share of each definition is not known: all of [`Self::shared_definition_masks`] counts when one is
    /// added.
    fn added_definition_masks(&self, d: &Document, same_doc: bool) -> usize {
        if !same_doc || self.shared_definition_masks == 0 {
            return self.shared_definition_masks;
        }
        let symbols: BTreeSet<&str> = d.symbols.iter().map(|s| s.name.as_str()).collect();
        let patterns: BTreeSet<&str> = d.patterns.iter().map(|p| p.name.as_str()).collect();
        let designs: BTreeSet<&str> = d.graph_designs.iter().map(|g| g.name.as_str()).collect();
        let symbols = self.symbols.iter().filter(|s| !symbols.contains(s.name.as_str())).map(|s| &s.art);
        let patterns = self.patterns.iter().filter(|p| !patterns.contains(p.name.as_str())).flat_map(|p| &p.art);
        let designs = self.graph_designs.iter().filter(|g| !designs.contains(g.name.as_str())).map(|g| &g.art);
        let art: Vec<&Node> = symbols.chain(patterns).chain(designs).map(|art| &**art).collect();
        if art.is_empty() {
            return 0;
        }
        if resources::shared_definition_masks(&self.nodes, &self.symbols, &self.patterns, &self.graph_designs) < self.shared_definition_masks {
            return self.shared_definition_masks;
        }
        // A mask that the objects have too is copied again for the first definition that shares it.
        super::object::shared_mask_objects(self.nodes.iter().chain(art)).saturating_sub(super::object::shared_mask_objects(&self.nodes))
    }

    /// An error when adding the symbols, patterns and graph designs to `d` would copy the opacity masks
    /// shared in their art into too many objects ([`Self::added_definition_masks`]).
    pub(super) fn check_added_masks(&self, d: &Document, same_doc: bool) -> Result<()> {
        super::object::check_mask_objects(self.added_definition_masks(d, same_doc))
    }

    /// An error when pasting the objects `times` times into the document of `st` would copy shared opacity
    /// masks into too many objects: those of the objects, and those in the art of the symbols, patterns
    /// and graph designs that the paste adds. A paste that converts the colors copies the art of them all.
    pub(crate) fn check_paste_masks(&self, st: &DocState, times: usize) -> Result<()> {
        let same_doc = self.source_doc == Some(st.uid)
            && self.source_profiles.as_ref().is_none_or(|from| *from == super::colormgmt::effective_profiles(&st.doc));
        let objects = self.shared_mask_objects.saturating_mul(times);
        super::object::check_mask_objects(objects.saturating_add(self.added_definition_masks(&st.doc, same_doc)))
    }

    /// Every object of `src` (each top-level layer's contents) with its resources, for Place and
    /// pasting outside SVG. Their layers don't count for Paste Remembers Layers.
    pub fn from_document(src: &Document) -> Self {
        // Ruler guides are not objects: the ones of `src`'s layers and sublayers stay behind.
        let nodes = src
            .layers
            .iter()
            .flat_map(|l| l.children().into_iter().flatten())
            .filter(|n| !n.is_ruler_guide())
            .map(|n| {
                let mut n = (**n).clone();
                n.strip_ruler_guides();
                n
            })
            .collect();
        Self { type_measured: src.type_measured.clone(), source_canvas: src.canvas, ..Self::gather(src, nodes) }
    }

    /// Measure the type of `doc`, a file or copy just read for the clipboard, that has no bounds yet
    /// (a native document does not store them, and the SVG and CAD readers leave them out), in
    /// `doc`'s own composite fonts: the clipboard is centered on its bounds. `fonts` is the count of
    /// font changes ([`super::fonts::generation`]) before the read → the notes of measuring.
    fn measure_read(doc: &mut Document, fonts: u64) -> Vec<String> {
        let own = doc.composite_fonts.clone();
        let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&own);
        let notes = Session::refresh_text_bounds(doc);
        doc.type_measured.set(fonts);
        notes
    }

    /// The art of `src` as it draws, with its resources: the contents of each top-level layer, or
    /// the layer as a group when it is hidden, clips its art or has a look of its own
    /// ([`layer_looks`]). Sublayers become groups. Template layers, empty layers and ruler guides
    /// are left out. Also gives the top-level layer each object came from.
    pub(crate) fn from_layers(src: &Document) -> (Self, Vec<NodeId>) {
        let (mut nodes, mut from) = (vec![], vec![]);
        for layer in &src.layers {
            let Some(group) = layer_as_group(layer) else { continue };
            if layer_looks(layer) {
                nodes.push(group);
            } else {
                nodes.extend(group.children().into_iter().flatten().map(|c| (**c).clone()));
            }
            from.resize(nodes.len(), layer.id);
        }
        (Self::gather(src, nodes), from)
    }

    /// Union of the objects' visual bounds, with symbol instances measured by the art of the
    /// symbols the clipboard holds.
    pub fn bounds(&self) -> Option<Rect> {
        let clip = self.with_template_names();
        visual_bounds_in(&clip.symbols_document(), &clip.nodes)
    }

    /// The bounds the objects have once pasted into `d`, before the paste moves them. `imported` is
    /// what [`Self::import_into`] did to `d`: the copies take the resources of `d`, whose fonts,
    /// symbols and graph designs can give them another size than they have on the clipboard. Type is
    /// measured in the composite fonts lent to the thread. A frame whose thread is not copied whole
    /// is measured as a story of its own, which its copy is. `shown` gives [`Self::shown_bounds`],
    /// and [`Self::bounds`] when nothing shows.
    pub(crate) fn pasted_bounds(&self, d: &Document, imported: &mut resources::Imported, shown: bool) -> Option<Rect> {
        let threaded = self.text_threads.iter().flatten().copied().collect();
        let mut nodes = self.nodes.clone();
        let mut masks = resources::RelinkedMasks::default();
        for n in &mut nodes {
            super::threads::start_unthreaded_stories(n, &threaded);
            n.set_clipping_path(false);
            imported.apply_with(n, d, &mut masks);
        }
        let settled = imported.settled(d, &mut nodes);
        let inline = settled.inline_bounds();
        let mut masks = ChangedMasks::default();
        for n in &mut nodes {
            each_text_in(n, &mut masks, &mut |t| t.cached_bounds.is_none() || t.runs.iter().any(|r| r.inline.is_some()), &mut |t| {
                let resolved = match inline.resolve(t) {
                    Cow::Owned(resolved) => Some(resolved),
                    Cow::Borrowed(_) => None,
                };
                if let Some(resolved) = resolved {
                    *t = resolved;
                }
                if t.cached_bounds.is_none() {
                    super::typecmd::refresh_bounds(t);
                }
            });
        }
        let art = if shown { shown_bounds_in(Document::clone(&settled), &nodes) } else { None };
        art.or_else(|| visual_bounds_in(&settled, &nodes))
    }

    /// [`Self::bounds`] without the hidden objects, the template layers, the guides, the symbol
    /// instances whose symbols draw nothing and the clip groups that show no art, those in groups and symbols too. An
    /// instance whose overrides take a paint away is measured by its art without that paint. `None`
    /// when nothing else is left.
    pub(crate) fn shown_bounds(&self) -> Option<Rect> {
        let clip = self.with_template_names();
        shown_bounds_in(clip.symbols_document(), &clip.nodes)
    }

    /// A document that holds only the clipboard's symbols, with their Symbol Options, to measure
    /// their instances with.
    fn symbols_document(&self) -> Document {
        let mut d = Document::new(100.0, 100.0);
        d.symbols = self.symbols.clone();
        for (name, options) in &self.symbol_options {
            options.give(&mut d, name);
        }
        d
    }

    /// The swatch name conflicts pasting into `st` raises, as (pasted, document) swatches: none
    /// back in the document the objects came from.
    pub fn swatch_conflicts<'a>(&'a self, st: &'a DocState) -> Vec<(&'a Swatch, &'a Swatch)> {
        if self.source_doc == Some(st.uid) && !self.colors_converted {
            return vec![];
        }
        self.conflicts(&st.doc, &self.used(&st.doc))
    }

    /// The clipboard with each unnamed Template Repeater source that draws a variant named after its
    /// base symbol ([`name_template_sources_with`]), for a document without the variants' links.
    pub(crate) fn with_template_names(&self) -> Cow<'_, Self> {
        if self.symbol_variants.is_empty() {
            return Cow::Borrowed(self);
        }
        let base = |name: &str| self.symbol_variants.get(name).map(|v| v.of.as_str());
        let mut clip = self.clone();
        let mut masks = ChangedMasks::default();
        let art = clip.nodes.iter_mut().chain(clip.brushes.iter_mut().flat_map(|b| b.art_mut()));
        art.for_each(|n| name_template_sources_with(n, &base, &mut masks));
        clip.symbols
            .iter_mut()
            .map(|s| &mut s.art)
            .chain(clip.patterns.iter_mut().flat_map(|p| &mut p.art))
            .chain(clip.graph_designs.iter_mut().map(|g| &mut g.art))
            .for_each(|art| {
                name_template_sources_in_with(art, &base, &mut masks);
            });
        Cow::Owned(clip)
    }

    /// A standalone document holding the objects and their resources (SVG export).
    pub fn to_document(&self) -> Document {
        self.with_template_names().linked_document()
    }

    /// [`Self::to_document`] with the objects as the clipboard holds them: the sources of their
    /// Template Repeaters may need the links of [`Self::symbol_variants`]. Each object, in the art of the
    /// symbols, patterns and graph designs too, gets a copy of its own of an opacity mask that objects
    /// share, so callers whose objects can share one call [`Self::check_document_masks`] first.
    fn linked_document(&self) -> Document {
        #[cfg(test)]
        DOCUMENTS_MADE.with(|c| c.set(c.get() + 1));
        let mut d = Document::new(100.0, 100.0);
        d.setup.dont_fill_open_paths = self.dont_fill_open_paths;
        d.images = self.images.clone();
        d.symbols = self.symbols.clone();
        d.patterns = self.patterns.clone();
        d.swatches.extend(self.swatches.iter().cloned());
        d.tint_sources = self.tint_sources.clone().into();
        d.graphic_styles.extend(self.graphic_styles.iter().cloned());
        d.char_styles = self.char_styles.clone().into();
        d.para_styles = self.para_styles.clone().into();
        d.graph_designs = self.graph_designs.clone();
        d.composite_fonts = self.composite_fonts.clone().into();
        if !self.brushes.is_empty() {
            let mut lib = vectorcraft_brush::library(&d);
            // Each brush's place in the library by name: finding it by scanning the growing list
            // made a library of N brushes cost N² comparisons.
            let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
            for (i, b) in lib.iter().enumerate() {
                at.entry(b.name.clone()).or_insert(i);
            }
            for b in &self.brushes {
                match at.get(&b.name).and_then(|&i| lib.get_mut(i)) {
                    Some(x) => *x = b.clone(),
                    None => {
                        at.insert(b.name.clone(), lib.len());
                        lib.push(b.clone());
                    }
                }
            }
            vectorcraft_brush::store(&mut d, &lib);
        }
        // The layer's id is above every copied object's, so the document saves and reopens as
        // a native file, and above those of the stored symbol sets, which keep theirs then.
        let stored = self.stored_set_densities.keys().map(|id| id.0).max().unwrap_or(0);
        let mut layer = Node::layer(id_above(&self.nodes, stored), "Clipboard", vectorcraft_doc::LayerColor::Preset(0));
        if let Some(ch) = layer.children_mut() {
            *ch = self.nodes.iter().cloned().map(Arc::new).collect();
        }
        d.layers = vec![Arc::new(layer)];
        d.text_threads = self.text_threads.clone();
        d.add_set_densities(self.set_densities.clone());
        d.add_set_densities(self.stored_set_densities.clone());
        d.fix_next_id();
        // Symbol instances and inline graphics are placed with their symbols' natural sizes and
        // 9-slice guides.
        for (name, options) in &self.symbol_options {
            options.give(&mut d, name);
        }
        // Art past a standard canvas's limit is kept on an infinite canvas; a copy within the limit stays on a
        // standard one, which older versions read.
        if d.has_beyond_canvas(vectorcraft_doc::CanvasKind::Standard) {
            d.canvas = vectorcraft_doc::CanvasKind::Infinite;
        }
        d
    }

    /// [`Self::to_document`] with the color and raster effects settings of the document the objects
    /// came from, so a copy in another format draws them as that document's export does. The CMYK
    /// images of a CMYK document don't show through the profiles they embed in it either.
    pub(super) fn shown_document(&self) -> Document {
        let mut d = self.to_document();
        if self.source_settings.color_mode == ColorMode::Cmyk {
            d.edit_nodes_where(|n| n.extras().embedded_profile, |n| n.extras_mut().embedded_profile = false);
        }
        self.source_settings.give(&mut d);
        d
    }

    /// The color spaces the objects' colors showed through when they were copied
    /// ([`Self::source_profiles`]), whichever document is in front and whatever the working spaces are
    /// now; without them, those of the profiles assigned to the document the objects came from. The
    /// active ones when neither is known.
    pub(super) fn color_spaces(&self) -> Arc<vectorcraft_color::cms::Cms> {
        use vectorcraft_color::cms;
        let assigned = &self.source_settings.color_profiles;
        match (&self.source_profiles, assigned.rgb.as_deref(), assigned.cmyk.as_deref()) {
            (Some([rgb, cmyk]), ..) => cms::for_document(Some(rgb), Some(cmyk)),
            (None, None, None) => cms::active(),
            (None, rgb, cmyk) => cms::for_document(rgb, cmyk),
        }
    }

    /// A document to measure the type of the clipboard in, for [`Self::with_type_of`]: the objects as
    /// the clipboard holds them, with the variants among its symbols linked. The base symbol of one,
    /// when the clipboard leaves it out, is there without art, after the clipboard's symbols.
    pub(crate) fn measuring_document(&self) -> Document {
        let mut d = self.linked_document();
        for (name, v) in &self.symbol_variants {
            if !d.symbols.iter().any(|s| s.name == v.of) {
                let art = Arc::new(Node::group(d.alloc_id(), vec![]));
                d.symbols.push(Symbol { name: v.of.clone(), art, dynamic: true });
            }
            d.set_symbol_variant(name, Some(v));
        }
        d
    }

    /// [`Self::to_document`] in color `mode`, with the swatches and graphic styles a new document of
    /// that mode starts with. The clipboard's own take the place of those with their name or, for a
    /// style, its id, so a link in the art has one swatch or style to find.
    pub(crate) fn document_in(&self, mode: ColorMode) -> Document {
        let mut d = self.to_document();
        let new = Document::new_with_mode(100.0, 100.0, mode);
        let names: BTreeSet<&str> = self.swatches.iter().map(|x| x.name.as_str()).collect();
        let mut swatches = new.swatches.to_vec();
        swatches.retain(|x| !names.contains(x.name.as_str()));
        swatches.extend(self.swatches.iter().cloned());
        let mut groups = new.swatch_groups.to_vec();
        groups.iter_mut().for_each(|g| g.swatches.retain(|x| !names.contains(x.name.as_str())));
        let mut styles = new.graphic_styles.to_vec();
        styles.retain(|x| !self.graphic_styles.iter().any(|own| own.id == x.id || own.name == x.name));
        styles.extend(self.graphic_styles.iter().cloned());
        d.color_mode = mode;
        d.swatches = swatches.into();
        d.swatch_groups = groups.into();
        d.graphic_styles = styles.into();
        d
    }

    /// A standalone document holding the objects and only the resources the clipboard carries:
    /// not the swatches, graphic styles and brushes every new document starts with.
    fn own_document(&self) -> Document {
        let mut d = self.linked_document();
        d.swatches = self.swatches.clone().into();
        d.swatch_groups = Default::default();
        d.graphic_styles = self.graphic_styles.clone().into();
        vectorcraft_brush::store(&mut d, &self.brushes);
        d
    }

    /// The clipboard with its objects and the resources they use taken from `d`, a document
    /// [`Self::own_document`] made, and the rest (images, Symbol Options, source and paste
    /// details) from `self`.
    fn with_document(&self, d: &Document) -> Self {
        // `own_document` puts the objects in its one layer.
        let nodes = d.layers.first().and_then(|l| l.children()).map(|ch| ch.iter().map(|n| (**n).clone()).collect()).unwrap_or_default();
        let brushes = vectorcraft_brush::library(d);
        let [set_densities, stored_set_densities] = self.set_densities_from(d, &brushes);
        Self {
            nodes,
            text_threads: d.text_threads.clone(),
            symbols: d.symbols.clone(),
            patterns: d.patterns.clone(),
            swatches: d.swatches.to_vec(),
            tint_sources: (*d.tint_sources).clone(),
            graphic_styles: d.graphic_styles.to_vec(),
            char_styles: d.char_styles.to_vec(),
            para_styles: d.para_styles.to_vec(),
            normal_type: self.normal_type.clone(),
            brushes,
            graph_designs: d.graph_designs.clone(),
            rewrapped_designs: self.rewrapped_designs.clone(),
            composite_fonts: d.composite_fonts.to_vec(),
            images: self.images.clone(),
            symbol_options: self.symbol_options.clone(),
            symbol_variants: self.symbol_variants.clone(),
            source_artboard: self.source_artboard,
            source_layers: self.source_layers.clone(),
            source_doc: self.source_doc,
            copy_scope: self.copy_scope.clone(),
            artboards: self.artboards.clone(),
            guides: self.guides.clone(),
            set_densities,
            stored_set_densities,
            source_profiles: self.source_profiles.clone(),
            colors_converted: self.colors_converted,
            unformatted: self.unformatted.clone(),
            foreign: self.foreign,
            units: self.units,
            dont_fill_open_paths: self.dont_fill_open_paths,
            source_settings: self.source_settings.clone(),
            type_range: self.type_range.clone(),
            imported: self.imported.clone(),
            read_warnings: self.read_warnings.clone(),
            type_measured: self.type_measured.clone(),
            source_canvas: self.source_canvas,
            shared_mask_objects: self.shared_mask_objects,
            shared_definition_masks: self.shared_definition_masks,
            import: self.import,
        }
    }

    /// The clipboard with the art that can hold type (its objects, symbols, patterns and graph
    /// designs) and the text threads taken from `d`, [`Self::measuring_document`] with that type
    /// measured again, and the rest from `self`.
    pub(crate) fn with_type_of(&self, mut d: Document) -> Self {
        // The base symbols that `measuring_document` added.
        d.symbols.truncate(self.symbols.len());
        // `measuring_document` puts the objects in its one layer.
        let nodes = d.layers.first().and_then(|l| l.children()).map(|ch| ch.iter().map(|n| (**n).clone()).collect()).unwrap_or_default();
        let [set_densities, stored_set_densities] = self.set_densities_from(&d, &self.brushes);
        Self {
            nodes,
            text_threads: d.text_threads,
            symbols: d.symbols,
            patterns: d.patterns,
            graph_designs: d.graph_designs,
            set_densities,
            stored_set_densities,
            ..self.clone()
        }
    }

    /// [`Self::set_densities`] and [`Self::stored_set_densities`] by the ids that the symbol sets have in `d`, a
    /// document made of this clipboard, and in `brushes`: [`Self::linked_document`] gives an object whose id is
    /// taken a new one.
    fn set_densities_from(&self, d: &Document, brushes: &[Brush]) -> [BTreeMap<NodeId, Value>; 2] {
        let mut placed = d.layers.first().map(|layer| d.set_densities_of(std::slice::from_ref(&**layer))).unwrap_or_default();
        // `d` has one record for both, which keeps the old id of a stored set that got a new one. An object on the
        // layer, or in an opacity mask there, can have that id.
        let mut others = BTreeSet::new();
        if let Some(layer) = d.layers.first().filter(|_| !placed.is_empty()) {
            vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| {
                if placed.contains_key(&n.id) && !vectorcraft_doc::is_symbol_set(n) {
                    others.insert(n.id);
                }
            });
        }
        placed.retain(|id, _| self.set_densities.contains_key(id) || (!self.stored_set_densities.contains_key(id) && !others.contains(id)));
        let symbols = d.symbols.iter().map(|s| &*s.art);
        let patterns = d.patterns.iter().flat_map(|p| p.art.iter().map(|art| &**art));
        let designs = d.graph_designs.iter().map(|g| &*g.art);
        let stored = d.set_densities_in(symbols.chain(patterns).chain(designs).chain(brushes.iter().flat_map(Brush::art)));
        [placed, stored]
    }

    /// The clipboard with every color of its objects and of the resources it carries (swatches,
    /// symbols, patterns, graphic styles, brushes, character and paragraph styles, the background
    /// colors of copied artboards) mapped by `conv`, as Document Color Mode maps a document's
    /// ([`super::colormgmt::convert_art_and_style_colors`]).
    /// Tint sources use `tint_rgb`, and images keep their pixels.
    pub(crate) fn with_colors(&self, conv: &dyn Fn(&Color) -> Color, tint_rgb: &dyn Fn(&Color) -> Color, initialize_dimension_inks: bool) -> Self {
        let mut d = self.own_document();
        // Only a CMYK document's spot inks mix their tints from an RGB color.
        d.color_mode = self.source_settings.color_mode;
        // Not the stand-in document's own artboard and Document Setup colors: only what the
        // clipboard carries is mapped.
        super::colormgmt::convert_art_and_style_colors(&mut d, conv, tint_rgb, initialize_dimension_inks);
        let mut clip = self.with_document(&d);
        // The background colors of copied artboards map too.
        for a in &mut clip.artboards {
            if let Some(c) = a.color.as_mut() {
                *c = conv(c);
            }
        }
        // Conversion is for a paste of the objects.
        clip.type_range = None;
        clip.normal_type = NormalType::default();
        clip
    }

    /// The objects as standalone SVG (`None` when there are none, and when it would copy the opacity
    /// masks they share into too many objects: [`Self::check_document_masks`]).
    pub fn svg(&self) -> Option<String> {
        self.copy_svg().map(|(svg, _)| svg)
    }

    /// The SVG Copy offers ([`Self::svg_with_warnings`]); `None` also when it can't be made.
    pub fn copy_svg(&self) -> Option<flavours::Svg> {
        self.svg_with_warnings().inspect_err(|e| log::warn!("clipboard SVG: {e}")).ok().flatten()
    }

    /// [`Self::copy_svg`] with the effects drawn as pixels at 72 ppi, for a Copy that has to make the
    /// markup at once and has no other format to offer.
    pub fn quick_svg(&self) -> Option<flavours::Svg> {
        let made = self.svg_of(|d| d.raster_effects_ppi = 72.0);
        made.inspect_err(|e| log::warn!("clipboard SVG: {e}")).ok().flatten()
    }

    /// Runs `f`, which makes a format of the clipboard, with the file access of both the Copy and the
    /// calling thread: it reads no linked file that the script or automation that copied could not.
    fn with_copy_scope<T>(&self, f: impl FnOnce() -> T) -> T {
        let _output = vectorcraft_doc::placed_document::OutputReads::begin();
        match &self.copy_scope.access {
            Some(scope) => scope.clone().within_current().run(f),
            None => f(),
        }
    }

    /// `make`, which makes a format of the clipboard, with colors converted through
    /// [`Self::color_spaces`] and the file access of [`Self::with_copy_scope`].
    fn as_copied<T>(&self, make: impl FnOnce() -> T) -> T {
        self.with_copy_scope(|| vectorcraft_color::cms::with_active(self.color_spaces(), make))
    }

    /// The objects as standalone SVG, with the warnings an SVG export gives about art it leaves out
    /// or changes; `None` when there are none. Linked files that the clipboard holds only as
    /// previews are read again, as for the PDF and the PNG ([`Self::pdf`], [`Self::png`]): a relative
    /// path is followed from where the document was at Copy. An error when the SVG would copy the opacity
    /// masks the objects share into too many objects ([`Self::check_document_masks`]).
    pub fn svg_with_warnings(&self) -> Result<Option<flavours::Svg>> {
        self.svg_of(|_| {})
    }

    /// [`Self::svg_with_warnings`] of the clipboard's document as `change` leaves it.
    fn svg_of(&self, change: impl FnOnce(&mut Document)) -> Result<Option<flavours::Svg>> {
        if !self.has_art() {
            return Ok(None);
        }
        self.check_document_masks()?;
        self.as_copied(|| {
            let mut d = self.shown_document();
            change(&mut d);
            // Sized in the source document's units, so SVG readers that treat unitless lengths as
            // CSS pixels (96 per inch) read a millimeter document's art at its size.
            d.units = self.units;
            // A Points document has no SVG unit of its own, so it would be written as bare numbers,
            // which every other reader takes as CSS pixels (75% of the size). Say `pt`. Pixel
            // documents keep bare numbers: they are pixels to web consumers too.
            d.svg_size_in_points = self.units == vectorcraft_doc::Unit::Points;
            let options = json!({ "useArtboards": false, "objectIds": "minimal" });
            let base = self.copy_scope.links.base();
            let (bytes, warnings) = super::fileio::encode_with_warnings_and_base(&d, "svg", &options, base)?;
            let svg = String::from_utf8(bytes).map_err(|e| crate::EngineError::Other(e.to_string()))?;
            Ok(Some((svg, warnings)))
        })
    }
}

impl Session {
    /// The internal clipboard as standalone SVG (`None` when it is empty, and when the SVG is refused:
    /// [`Self::clipboard_svg_refused`]).
    pub fn clipboard_svg(&self) -> Option<String> {
        if self.clipboard_svg_refused() {
            return None;
        }
        self.clipboard.svg()
    }

    /// Would the internal clipboard's SVG name a linked image's file outside the read roots in
    /// force? It names the file of an image whose pixels the clipboard doesn't hold. A relative
    /// path is followed from where the document the objects came from was at Copy; without a file,
    /// it counts as outside. The SVG is also refused when it would copy the opacity masks the objects
    /// share into too many objects ([`Clipboard::check_document_masks`]).
    pub fn clipboard_svg_refused(&self) -> bool {
        self.check_clipboard_svg("clipboard.exportSvg").is_err()
    }

    /// [`Self::clipboard_svg_refused`] as `cmd`'s error, which names no file or folder.
    fn check_clipboard_svg(&self, cmd: &str) -> Result<()> {
        self.clipboard.check_document_masks()?;
        if crate::file_access::current().is_none() || !self.clipboard.has_art() {
            return Ok(());
        }
        super::fileio::check_images_in(cmd, "svg", &self.clipboard.to_document(), self.clipboard.copy_scope.links.base(), &json!({}))
    }
}

fn export_svg(s: &mut Session, _: &Value) -> Result<Value> {
    s.check_clipboard_svg("clipboard.exportSvg")?;
    Ok(match s.clipboard.svg_with_warnings()? {
        Some((svg, warnings)) => json!({ "svg": svg, "warnings": warnings }),
        None => json!({ "svg": null }),
    })
}

/// Whether an import has nothing to paste: no objects, or only clip groups without art after objects beyond the
/// canvas were removed.
fn empty_import(clip: &Clipboard, warnings: &[String]) -> bool {
    clip.is_empty()
        || (warnings.iter().any(|note| {
            vectorcraft_doc::BeyondCanvas::is_removal(note)
                && note.split_ascii_whitespace().nth(1).is_some_and(|kind| matches!(kind, "object" | "objects"))
        }) && clip.nodes.iter().all(|node| !node.shows_art() && only_clips(node)))
}

/// Whether `node` is a group that holds nothing besides clipping paths.
fn only_clips(node: &Node) -> bool {
    let path = node.clipping_path_index();
    node.children().is_some_and(|members| members.iter().enumerate().all(|(i, member)| Some(i) == path || only_clips(member)))
}

/// Returns the error for command `cmd` when an import has no objects and `warnings` report omitted
/// template sublayers, art that was nested or drawn too deep, or what lay beyond the canvas.
fn nothing_left(cmd: &str, warnings: &[String]) -> Option<crate::EngineError> {
    use vectorcraft_doc::depth::{merged_note, symbols_note};

    use super::place::OMITTED_TEMPLATE_SUBLAYERS_WARNING;

    let template_omitted = warnings.iter().any(|warning| warning == OMITTED_TEMPLATE_SUBLAYERS_WARNING);
    let template_error = "nothing is left to paste without the template sublayers of layers with a look of their own";
    let depth_notes = [symbols_note(), merged_note()].into_iter().filter(|note| warnings.contains(note));
    let far = warnings.iter().filter(|warning| vectorcraft_doc::BeyondCanvas::is_removal(warning)).cloned();
    let notes: Vec<String> = depth_notes.chain(far).collect();
    match (template_omitted, notes.is_empty()) {
        (true, false) => Some(bad(cmd, format!("{template_error}; {}", notes.join("; ")))),
        (true, true) => Some(bad(cmd, template_error)),
        (false, false) => Some(bad(cmd, format!("nothing is left to paste: {}", notes.join("; ")))),
        (false, true) => None,
    }
}

fn import_svg(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "clipboard.importSvg";
    let (svg, unread) = match (str_param(p, "svg"), str_param(p, "dataBase64")) {
        (Some(svg), _) => (std::borrow::Cow::Borrowed(svg), None),
        (None, Some(b64)) => {
            let bytes = vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(C, "bad base64"))?;
            let read = vectorcraft_svg::read_text(vectorcraft_doc::source::Source::Borrowed(&bytes)).map_err(|e| bad(C, e.to_string()))?;
            (read.text.into_owned().into(), read.warning)
        }
        (None, None) => return Err(bad(C, "give svg, or dataBase64 of an SVG or SVGZ file")),
    };
    let fonts = super::fonts::generation();
    let (mut src, mut warnings) = super::fileio::import_svg(&svg, None).map_err(|e| bad(C, e.to_string()))?;
    if let Some(unread) = unread.filter(|warning| !warnings.contains(warning)) {
        warnings.push(unread);
    }
    warnings.extend(src.bring_within_a_canvas());
    super::place::group_styled_layers(&mut src, false, &mut warnings);
    for note in Clipboard::measure_read(&mut src, fonts) {
        if !warnings.contains(&note) {
            warnings.push(note);
        }
    }
    flavours::hide_objects_of_hidden_layers(&mut src);
    let mut clip = Clipboard::from_document(&src);
    if empty_import(&clip, &warnings) {
        if let Some(error) = nothing_left(C, &warnings) {
            return Err(error);
        }
        return Err(bad(C, "the SVG has no drawable objects"));
    }
    clip.read_warnings.clone_from(&warnings);
    let count = s.load_clipboard(clip, p, C)?;
    Ok(json!({ "count": count, "warnings": warnings }))
}

/// Checks the answers in `p`, the params of paste command `cmd`: `swatchConflict` and `profileMismatch`.
pub fn check_paste_answers(p: &Value, cmd: &str) -> Result<()> {
    SwatchChoices::parse(cmd, p)?;
    super::colormgmt::PasteProfile::param(p, cmd)?;
    Ok(())
}

/// The characters copied last from type as `text.paste` pastes them into `into` (`{id, start, end,
/// clear?}`) of `p`, the params of paste query `cmd`; `None` without it.
fn typed_into(s: &Session, p: &Value, cmd: &str) -> Result<Option<Clipboard>> {
    const KEYS: [&str; 4] = ["into.id", "into.start", "into.end", "into.clear"];
    let Some(into) = super::given(p, "into") else { return Ok(None) };
    let Some(given) = into.as_object() else { return Err(bad(cmd, "`into` must be {id, start, end, clear?}")) };
    if let Some(key) = given.keys().map(|k| format!("into.{k}")).find(|k| !KEYS.contains(&k.as_str())) {
        return Err(super::params::unknown(cmd, &key, &KEYS));
    }
    Ok(Some(super::textedit::type_paste(s, into, cmd)?.clip))
}

fn conflicts(s: &mut Session, p: &Value) -> Result<Value> {
    let hex = |w: &Swatch| w.paint.color().map(|c| c.to_hex());
    // The swatches as the paste brings them: converted from another profile when it converts.
    const CMD: &str = "clipboard.conflicts";
    let profile = super::colormgmt::PasteProfile::param(p, CMD)?;
    // Paste on All Artboards leaves the copied artboards, and so their backgrounds, behind.
    let all_artboards = super::switch_or(p, "allArtboards", false, CMD)?;
    let typed = typed_into(s, p, CMD)?;
    let clip = typed.as_ref().unwrap_or(&s.clipboard);
    let st = s.doc()?;
    let same_doc = clip.source_doc == Some(st.uid);
    // Converting the colors copies each object's mask, so what no paste takes is refused here too.
    clip.check_paste_masks(st, 1)?;
    let (converted, _) = super::colormgmt::paste_profiles(clip, &st.doc, profile, !all_artboards, same_doc);
    let list: Vec<Value> = converted
        .as_ref()
        .unwrap_or(clip)
        .swatch_conflicts(st)
        .into_iter()
        .map(|(c, t)| json!({"name": c.name, "document": hex(t), "clipboard": hex(c), "spot": c.spot}))
        .collect();
    Ok(json!({ "swatches": list }))
}

fn profile_mismatch(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "clipboard.profileMismatch";
    // With `sourceDocument` and `ids`, the objects a drop brings, with `into` the copied characters,
    // else the clipboard's objects.
    let typed = typed_into(s, p, CMD)?;
    let drops = p.get("sourceDocument").is_some() || p.get("ids").is_some();
    if drops && typed.is_some() {
        return Err(bad(CMD, "give `into`, or `sourceDocument` and `ids`, not both"));
    }
    let dropped = if drops { Some(super::edit::drop_clip(s, p, CMD)?) } else { typed };
    let clip = dropped.as_ref().unwrap_or(&s.clipboard);
    // Finding the color models copies each object's mask, as converting the colors does.
    clip.check_paste_masks(s.doc()?, 1)?;
    // Paste on All Artboards leaves the copied artboards, and so their backgrounds, behind.
    let all_artboards = super::switch_or(p, "allArtboards", false, CMD)?;
    let list: Vec<Value> = super::colormgmt::paste_mismatches(clip, &s.doc()?.doc, !all_artboards).iter().map(|m| m.to_json()).collect();
    Ok(json!({ "mismatches": list }))
}
