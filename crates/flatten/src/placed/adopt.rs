//! Resources placed art brings along: the images, symbols, pattern swatches, colour swatches and
//! brushes it uses (also through symbol, pattern and brush art and through tint swatches) and the
//! graph designs its graphs name, with what their art uses, join the document. A name the document
//! already uses for something different gets a free variant (`Star 2`, `pdf-image-1 2`…) and the
//! art's references follow, as does a definition whose name art of the document gives for a design,
//! symbol, pattern, brush or image that the document lacks; a colour linked to a swatch the document
//! defines differently keeps its colour, unlinked, and a graph lets go of a design that its file lacks
//! and the document has. Likewise art that names another resource that its file lacks and the document
//! has gets a free variant of the name, which defines nothing. Text styles are left as they are: the
//! art carries its own formatting.

use std::cell::OnceCell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_brush::{Brush, BrushKind};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::connector::Space;
use vectorcraft_doc::placed_document::{RESOURCE_PREFIX, brushed_strokes, strokes_mut};
use vectorcraft_doc::random_transform::settled_to_compare;
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{
    AppearanceItem, ArtTrees, ChangedMasks, CompositeFont, Document, GraphDesign, GraphSpec, ImageBlob, Node, NodeId, NodeKind, PatternDef,
    PlacedDocument, StrokeLayer, Symbol, SymbolVariant, VariantLookup, name_template_sources_in_with, numbered_by_place, same_art_exactly,
};
pub use vectorcraft_engine_art::each_mut;
use vectorcraft_engine_art::each_mut_with;
use vectorcraft_render::effects::plain_transforms;
use vectorcraft_tools::distort::perspective::{attachment, release};

use super::routes::with_routes_of;
use crate::families::{CompositeImport, node_families, plan_import};
use crate::loops::components;
use crate::names::SymbolOptions;
use crate::names::unique_name;
use crate::names::{numbered_swatch_copy, numbered_swatch_name};
use crate::plates::{SpotPlates, document_plate_usage, mapped_plate_names, rename_image_plates};
use vectorcraft_engine_base::Result;

/// A reference from art to a document resource.
enum Ref<'a> {
    // The flag selects embedded raster references, which can take a rewritten TIFF.
    Image(&'a mut String, bool),
    LinkedPlate(&'a str),
    Symbol(&'a mut String),
    Pattern(&'a mut String),
    Brush(&'a mut String),
    /// A colour's (or gradient's) swatch link; renaming it to `None` unlinks it.
    Swatch(&'a mut Option<String>),
    /// The design a graph's series names for its markers or columns; renaming it to `None` gives
    /// the series its default marks.
    GraphDesign(&'a mut Option<String>),
}

/// Every resource reference held by paint `p`.
fn paint_refs(p: &mut Paint, f: &mut impl FnMut(Ref)) {
    match p {
        Paint::Pattern { pattern, .. } => f(Ref::Pattern(pattern)),
        Paint::Gradient(g) if g.swatch.is_some() => f(Ref::Swatch(&mut g.swatch)),
        _ => {}
    }
    p.map_links(&mut |_, link, _| {
        if link.is_some() {
            f(Ref::Swatch(link));
        }
        false
    });
}

/// Visit only the records the shared reader accepted, in their original order. Consuming
/// each accepted record once also leaves ignored duplicate surfaces and capped records alone.
fn accepted_graphic_refs<T: PartialEq>(
    list: &mut serde_json::Value,
    accepted: Vec<T>,
    parse: impl Fn(&serde_json::Value) -> Option<T>,
    f: &mut impl FnMut(Ref),
) {
    let Some(list) = list.as_array_mut() else { return };
    let mut accepted = accepted.into_iter().peekable();
    for value in list {
        let Some(next) = accepted.peek() else { break };
        if parse(value).as_ref() != Some(next) {
            continue;
        }
        let _ = accepted.next();
        if let Some(serde_json::Value::String(symbol)) = value.get_mut("symbol") {
            f(Ref::Symbol(symbol));
        }
    }
}

/// Symbol references in accepted Graphics and Map Art records, including fill/stroke effects.
/// Each stored name is visited once, so a rename cannot feed a second rename in the same map.
fn appearance_graphic_refs(appearance: &mut vectorcraft_doc::Appearance, f: &mut impl FnMut(Ref)) {
    use vectorcraft_render::effects as fx;

    if fx::appearance_graphic_symbols(appearance).is_empty() {
        return;
    }
    let (effects, items) = (&mut appearance.effects, &mut appearance.items);
    for effect in effects.iter_mut().chain(items.iter_mut().flat_map(|item| item.effects_mut())) {
        if fx::takes_graphics(&effect.id) {
            let accepted = fx::mapped_graphics(&effect.params);
            if let Some(list) = effect.params.get_mut(fx::GRAPHICS) {
                accepted_graphic_refs(list, accepted, |value| fx::MappedGraphic::from_value(value).ok(), f);
            }
        } else if fx::takes_map_art(&effect.id) {
            let accepted = fx::surface_maps(&effect.params);
            if let Some(list) = effect.params.get_mut(fx::MAP_ART) {
                accepted_graphic_refs(list, accepted, |value| fx::SurfaceMap::from_value(value).ok(), f);
            }
        }
    }
}

/// The brushes of the strokes of `appearance`, an object's own or its type path's, and the symbols
/// and material textures of its effects. [`refs`] visits its paints.
fn appearance_refs(appearance: &mut vectorcraft_doc::Appearance, f: &mut impl FnMut(Ref)) {
    appearance_graphic_refs(appearance, f);
    appearance.map_material_texture_keys(|key| f(Ref::Image(key, false)));
    for item in &mut appearance.items {
        if let AppearanceItem::Stroke(stroke) = item
            && let Some(brush) = &mut stroke.brush
        {
            f(Ref::Brush(brush));
        }
    }
}

/// The paints of `graph` and the designs its series name.
fn graph_refs(graph: &mut GraphSpec, f: &mut impl FnMut(Ref)) {
    let own_legend_fill = graph.label_styles.legend_fill_is_own();
    vectorcraft_doc::swatches::graph_paints_mut(graph).for_each(|paint| paint_refs(paint, f));
    // A black legend fill of the labels' own stays theirs when it loses its link.
    if own_legend_fill && !graph.label_styles.legend_fill_is_own() {
        graph.label_styles.legend_fill_set = true;
    }
    graph.map_designs(|design| f(Ref::GraphDesign(design)));
}

/// Every resource reference in `n` and its descendants. `masks` is for all the trees of one pass: `f` gets each
/// reference in an opacity mask that objects share once, and the objects go on sharing the mask.
fn refs(n: &mut Node, masks: &mut ChangedMasks, f: &mut impl FnMut(Ref)) {
    each_mut_with(n, masks, &mut |n| {
        appearance_refs(&mut n.appearance, f);
        vectorcraft_doc::swatches::node_paints_mut(n).for_each(|p| paint_refs(p, f));
        match &mut n.kind {
            NodeKind::Text(t) => {
                if let Some(path) = t.type_path_paint.as_deref_mut() {
                    appearance_refs(path, f);
                }
                for inline in t.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
                    f(Ref::Symbol(&mut inline.symbol));
                }
                if let Some(fonts) = &mut t.file_fonts {
                    fonts.map_keys(|key| f(Ref::Image(key, false)));
                }
            }
            NodeKind::Mesh(mesh) => {
                for point in mesh.points.iter_mut().filter(|p| p.swatch.is_some()) {
                    f(Ref::Swatch(&mut point.swatch));
                    if point.swatch.is_none() {
                        point.tint = 1.0;
                    }
                }
            }
            NodeKind::Image(im) => {
                f(Ref::Image(&mut im.key, im.link.is_none()));
                if let Some(link) = &im.link {
                    for name in mapped_plate_names(link) {
                        f(Ref::LinkedPlate(name));
                    }
                }
            }
            NodeKind::PlacedDocument(pl) => f(Ref::Image(&mut pl.key, false)),
            NodeKind::SymbolInstance { symbol, .. } => f(Ref::Symbol(symbol)),
            _ => {}
        }
        if let Some(extras) = n.extras_if_any() {
            extras
                .symbol_overrides
                .iter_mut()
                .flat_map(|override_| [&mut override_.fill, &mut override_.stroke])
                .flatten()
                .for_each(|paint| paint_refs(paint, f));
            if let Some(graph) = extras.graph.as_deref_mut() {
                graph_refs(graph, f);
            }
            if let Some(shaper) = extras.shaper.as_deref_mut() {
                for look in shaper.looks_mut() {
                    appearance_refs(look, f);
                    look.items.iter_mut().for_each(|item| paint_refs(item.paint_mut(), f));
                }
            }
        }
        // A color-masked image's masked pixels come along, and the key they were made from
        // follows the image's.
        let embedded_raster = matches!(&n.kind, NodeKind::Image(im) if im.link.is_none());
        if let Some(cm) = n.extras_if_any().and_then(|e| e.color_mask.as_deref_mut()) {
            f(Ref::Image(&mut cm.key, false));
            f(Ref::Image(&mut cm.from, embedded_raster));
        }
    });
}

/// Resource names in first-use order.
#[derive(Default)]
struct Used {
    images: Vec<String>,
    embedded_rasters: Vec<String>,
    original_images: BTreeSet<String>,
    linked_plates: BTreeSet<String>,
    symbols: Vec<String>,
    variants: BTreeMap<String, Arc<SymbolVariant>>,
    patterns: Vec<String>,
    brushes: Vec<String>,
    swatches: Vec<String>,
    graph_designs: Vec<String>,
}

impl Used {
    fn note(&mut self, r: Ref) {
        let (list, name) = match r {
            Ref::Image(k, embedded) => {
                if embedded {
                    if !self.embedded_rasters.contains(k) {
                        self.embedded_rasters.push(k.clone());
                    }
                } else {
                    self.original_images.insert(k.clone());
                }
                (&mut self.images, &*k)
            }
            Ref::LinkedPlate(name) => {
                self.linked_plates.insert(name.to_owned());
                return;
            }
            Ref::Symbol(k) => (&mut self.symbols, &*k),
            Ref::Pattern(k) => (&mut self.patterns, &*k),
            Ref::Brush(k) => (&mut self.brushes, &*k),
            Ref::Swatch(Some(k)) => (&mut self.swatches, &*k),
            Ref::GraphDesign(Some(k)) => (&mut self.graph_designs, &*k),
            Ref::Swatch(None) | Ref::GraphDesign(None) => return,
        };
        if !list.contains(name) {
            list.push(name.clone());
        }
    }
}

/// What each resource the art uses is called in the document (`None`: a swatch link or a graph
/// design to drop) and whether its definition is copied in.
type Renames = BTreeMap<String, (Option<String>, bool)>;

/// The base and nested replacement symbols that must follow an imported variant.
fn variant_symbols(variant: &SymbolVariant) -> impl Iterator<Item = &String> {
    std::iter::once(&variant.of).chain(variant.swaps.iter().map(|swap| &swap.symbol))
}

fn remap_variant(variant: &SymbolVariant, symbols: &Renames) -> Option<SymbolVariant> {
    let name = |old: &str| symbols.get(old)?.0.clone();
    let mut variant = variant.clone();
    variant.of = name(&variant.of)?;
    for swap in &mut variant.swaps {
        swap.symbol = name(&swap.symbol)?;
    }
    Some(variant)
}

// Images, symbols, patterns, brushes, swatches, rewritten embedded rasters, and graph designs.
type ResourceNames<'a> = [&'a Renames; 7];

fn image_names<'a>(key: &str, embedded: bool, images: &'a Renames, rasters: &'a Renames) -> &'a Renames {
    if embedded && rasters.contains_key(key) { rasters } else { images }
}

/// Names in `dst` for the `used` definitions of `src`: the same name when `dst` has none
/// (copied) or one that is the `same` (shared), else a free variant (copied). A name that `src` does
/// not define shows nothing in its art: when `dst` defines it, it becomes a free variant that `dst`
/// does not define either. No copy gets a name that `avoid` takes ([`LackingNames`]).
fn names<'a, T>(
    used: impl Iterator<Item = &'a String> + Clone,
    src: &Definitions<'_, T>,
    dst: &Definitions<'_, T>,
    avoid: impl Fn(&str) -> bool,
    same: impl Fn(&T, &T) -> bool,
) -> Renames {
    let mut out = Renames::new();
    let mut claimed: BTreeSet<String> = used.clone().cloned().collect();
    for name in used {
        let entry = match (src.get(name), dst.get(name)) {
            (None, None) => continue,
            (None, Some(_)) => (Some(free_name(name, &mut claimed, dst, |_| false)), false),
            (Some(_), None) if !avoid(name) => (Some(name.clone()), true),
            (Some(d), Some(e)) if same(e, d) => (Some(name.clone()), false),
            (Some(_), _) => (Some(free_name(name, &mut claimed, dst, &avoid)), true),
        };
        out.insert(name.clone(), entry);
    }
    out
}

/// The first variant of `name` that `dst` does not hold, `avoid` does not take and `claimed` does not
/// have, which it joins.
fn free_name<T>(name: &str, claimed: &mut BTreeSet<String>, dst: &Definitions<'_, T>, avoid: impl Fn(&str) -> bool) -> String {
    let free = unique_name(name, |c| dst.get(c).is_some() || claimed.contains(c) || avoid(c));
    claimed.insert(free.clone());
    free
}

/// The first definition with each name in a document, as the document name lookups find it.
struct Definitions<'a, T>(BTreeMap<&'a str, &'a T>);

impl<'a, T> Definitions<'a, T> {
    fn new(definitions: impl IntoIterator<Item = (&'a str, &'a T)>) -> Self {
        let mut first = BTreeMap::new();
        for (name, definition) in definitions {
            count_name();
            first.entry(name).or_insert(definition);
        }
        Self(first)
    }

    fn get(&self, name: &str) -> Option<&'a T> {
        count_name();
        self.0.get(name).copied()
    }

    fn iter(&self) -> impl Iterator<Item = (&'a str, &'a T)> {
        self.0.iter().map(|(&name, &definition)| {
            count_name();
            (name, definition)
        })
    }
}

/// The [`Definitions`] of the resources whose copies are matched by what they draw.
struct DocumentDefinitions<'a> {
    symbols: &'a Definitions<'a, Symbol>,
    patterns: &'a Definitions<'a, PatternDef>,
    brushes: &'a Definitions<'a, Brush>,
    designs: &'a Definitions<'a, GraphDesign>,
}

/// The names in a list of [`Used`], each counted when it is read.
fn listed(names: &[String]) -> impl Iterator<Item = &String> + Clone {
    names.iter().inspect(|_| count_name())
}

#[cfg(test)]
std::thread_local! {
    /// The names that [`Definitions`] and [`listed`] read on this thread, for tests that count work.
    static NAMES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_name() {
    #[cfg(test)]
    NAMES_READ.with(|n| n.set(n.get() + 1));
}

/// The art `parts` of one definition as `dst` would copy it in ([`Document::reid_with_connectors`]), with its
/// objects numbered by their place, to compare: art copied in once, which differs from the file's only in its ids,
/// is the same as the file's. An opacity mask that objects share is copied once.
fn canon(dst: &Document, parts: &[Arc<Node>]) -> ArtTrees {
    canon_parts(dst, parts, |own, parts| parts.iter().map(|n| own.reid_with_connectors(n)).collect())
}

/// [`canon`] with the connectors of the art attached to the objects among `parts`, and with the paragraphs
/// that go on from another frame ([`Document::reid_stored_parts`]), as `dst` copies the art of symbols and
/// patterns in.
fn canon_linked(dst: &Document, parts: &[Arc<Node>]) -> ArtTrees {
    canon_parts(dst, parts, Document::reid_stored_parts)
}

/// [`canon`] with the objects of `parts` copied by `copy` into a document of their own, and the art of their
/// opacity masks by [`Document::reid_stored`].
fn canon_parts(dst: &Document, parts: &[Arc<Node>], copy: impl Fn(&mut Document, &[Arc<Node>]) -> Vec<Node>) -> ArtTrees {
    let mut own = canon_document(dst, parts.iter().map(|n| &**n));
    let whole = Arc::new(Node::group(NodeId(0), parts.to_vec()));
    ArtTrees::of(&[whole]).map(|tree, root| {
        let mut copied = if root {
            let copies = copy(&mut own, tree.children().map_or(&[][..], Vec::as_slice));
            Node::group(NodeId(0), copies.into_iter().map(Arc::new).collect())
        } else {
            own.reid_stored(&tree)
        };
        clear_layout_caches(&mut copied);
        numbered_by_place(Arc::new(copied))
    })
}

/// The document that [`canon_parts`] copies `parts` into: it has the images of `dst` that decide the keys
/// of the pixels they carry.
fn canon_document<'a>(dst: &Document, parts: impl IntoIterator<Item = &'a Node>) -> Document {
    let mut own = Document::new(0.0, 0.0);
    // Pixels the art carries take a key `dst` doesn't use for other pixels, as they do in `dst`.
    let mut keys = vec![];
    let mut seen = HashSet::new();
    for n in parts {
        walk_with_masks_once(n, &mut seen, &mut |c| {
            if let NodeKind::Image(im) = &c.kind
                && im.pixels.is_some()
            {
                keys.push(im.key.clone());
            }
        });
    }
    for (k, blob) in &dst.images {
        if keys.iter().any(|key| k == key || k.strip_prefix(key.as_str()).is_some_and(|rest| rest.starts_with('-'))) {
            own.images.insert(k.clone(), blob.clone());
        }
    }
    own
}

/// Derived layout caches do not define the stored art's resource identity.
fn clear_layout_caches(art: &mut Node) {
    each_mut(art, &mut |node| {
        if let NodeKind::Text(text) = &mut node.kind {
            text.cached_bounds = None;
            text.cached_baselines.clear();
            text.cached_ink = None;
            text.cached_fit = None;
        }
    });
}

/// The art `ours` of a definition of `dst`, with the names that art to place has already got for the sources
/// of its Template Repeaters that draw a variant ([`crate::placed::symbols::fit`]).
fn named(dst: &Document, ours: &[Arc<Node>]) -> Vec<Arc<Node>> {
    let mut ours = ours.to_vec();
    let mut masks = ChangedMasks::default();
    for n in &mut ours {
        name_template_sources_in_with(n, &|name| dst.variant_base(name), &mut masks);
    }
    ours
}

/// Is the definition art `ours` of `dst` the art `theirs` to place, whatever ids they have
/// ([`canon_linked`]), with the names that [`named`] gives `ours`? Both are compared as [`settled`]
/// with `limit` gives them, and with the densities of their symbol sets ([`same_densities`]).
fn same_art(dst: &Document, docs: [&Document; 2], ours: &[Arc<Node>], theirs: &[Arc<Node>], limit: usize) -> bool {
    if ours.len() != theirs.len() {
        return false;
    }
    let settle = |parts: &[Arc<Node>]| {
        let mut remaining = limit;
        settled(parts, &mut remaining)
    };
    let (ours, theirs) = (settle(ours), settle(theirs));
    canon_linked(dst, &named(dst, &ours)).same(&canon_linked(dst, &theirs)) && same_densities(docs, &ours, &theirs)
}

/// Do the symbol sets of `ours`, art of the first of `docs`, have the Symbol Set Densities that the second
/// records for those at the same places in `theirs`, the same art there?
fn same_densities([own, other]: [&Document; 2], ours: &[Arc<Node>], theirs: &[Arc<Node>]) -> bool {
    let densities = other.set_densities_in(theirs.iter().map(|art| &**art));
    own.has_set_densities(ours.iter().zip(theirs).map(|(a, b)| (&**a, &**b)), &densities)
}

/// The art `parts` of one definition with its random Transform effects as its objects draw them there
/// before it gets ids of another document.
fn settled(parts: &[Arc<Node>], remaining: &mut usize) -> Vec<Arc<Node>> {
    let mut parts = parts.to_vec();
    super::settle_random_parts(&mut parts, remaining);
    parts
}

/// How many objects [`settled`] may add to the art of a symbol. The blends of a dynamic one stay blends:
/// its instances refer to the objects in it by their places.
fn symbol_limit(dynamic: bool) -> usize {
    if dynamic { 0 } else { vectorcraft_doc::live::max_generated() }
}

/// Do symbol `ours` of `dst` and symbol `theirs` to place draw the same, with their connectors
/// attached to the same objects of the art, whatever ids it has ([`same_art`])? `ours` can also be what
/// `theirs` became when it joined `dst` before, with its moves in the values of its effects
/// ([`plain_transforms`]). `docs` are the documents that hold `ours` and `theirs`.
fn same_symbol(dst: &Document, docs: [&Document; 2], ours: &Symbol, theirs: &Symbol) -> bool {
    let Symbol { name, art, dynamic } = ours;
    let limit = symbol_limit(*dynamic);
    let same = |theirs: &Arc<Node>| same_art(dst, docs, std::slice::from_ref(art), std::slice::from_ref(theirs), limit);
    let same_when_joined = || {
        let mut remaining = limit;
        let mut joined = settled_one(&theirs.art, &mut remaining);
        plain_transforms(Arc::make_mut(&mut joined)) && same(&joined)
    };
    *name == theirs.name && *dynamic == theirs.dynamic && (same(&theirs.art) || same_when_joined())
}

/// The variant has to rebuild the fitted art and retain its symbol options. Structural validity
/// alone does not check paints and effects on the parts that were not replaced, or a natural size
/// that placement fitted for 9-slice scaling.
fn variant_rebuilds_symbol(doc: &Document, variants: &VariantLookup, symbol: &Symbol, variant: &SymbolVariant) -> bool {
    let Some(base) = variants.symbol(doc, &variant.of) else { return false };
    if base.dynamic != symbol.dynamic
        || SymbolOptions::of(doc, &base.name) != SymbolOptions::of(doc, &symbol.name)
        || !variants.holds(doc, &symbol.art, variant)
    {
        return false;
    }
    let rebuilt = variants.art_with_swaps(doc, &base.art, &variant.swaps);
    let size = doc.symbol_natural_xf(&base.name);
    let actual = if size.inverse().is_finite() { size } else { craft_geom::Affine::IDENTITY };
    let rebuilt = with_routes_of(rebuilt, &symbol.art, Space { boxes: &variants.symbol_boxes(doc), actual });
    canon_linked(doc, std::slice::from_ref(&symbol.art)).same(&canon_linked(doc, std::slice::from_ref(&rebuilt)))
}

fn adopted_variant(doc: &Document, variants: &VariantLookup, symbol: &Symbol) -> Option<Arc<SymbolVariant>> {
    variants.variant(doc, &symbol.name).filter(|v| variant_rebuilds_symbol(doc, variants, symbol, v))
}

/// Do pattern `ours` of `dst` and pattern `theirs` to place draw the same, with their connectors
/// attached to the same objects of the art, whatever ids it has ([`same_art`])? `docs` are the documents
/// that hold `ours` and `theirs`.
fn same_pattern(dst: &Document, docs: [&Document; 2], ours: &PatternDef, theirs: &PatternDef) -> bool {
    let bare = |p: &PatternDef| PatternDef { art: vec![], ..p.clone() };
    bare(ours) == bare(theirs) && same_art(dst, docs, &ours.art, &theirs.art, vectorcraft_doc::live::max_generated())
}

/// Is brush `ours` of `dst` brush `theirs` to place, once its art has the names that `theirs` has
/// got ([`named`]), whatever ids the art has ([`same_brush_art`]), with symbol sets of the same densities
/// ([`same_densities`])? `docs` are the documents that hold `ours` and `theirs`.
fn same_brush(dst: &Document, docs: [&Document; 2], ours: &Brush, theirs: &Brush) -> bool {
    let ((ours, our_art), (theirs, their_art)) = (ours.apart(), theirs.apart());
    ours == theirs
        && (same_art_exactly(&named(dst, &our_art), &their_art) || same_brush_art(dst, &our_art, &their_art))
        && same_densities(docs, &our_art, &their_art)
}

/// Does the random variation of `brush`, if its kind has any, start from the same name as brush `a_name`
/// of `a` and as brush `b_name` of `b`?
fn same_brush_seed(a: &Document, a_name: &str, b: &Document, b_name: &str, brush: &Brush) -> bool {
    !brush.varies_by_name() || vectorcraft_brush::seed_name(a, a_name) == vectorcraft_brush::seed_name(b, b_name)
}

/// Is `ours`, the pieces of art of a brush of `dst`, the art `theirs` of a brush to place, whatever ids they
/// have ([`canon`])? A brush of `dst` keeps the file's ids but those of its symbol sets, and random Transform
/// effects draw by the ids, so both are compared with the values they give ([`settled_to_compare`]).
fn same_brush_art(dst: &Document, ours: &[Arc<Node>], theirs: &[Arc<Node>]) -> bool {
    ours.len() == theirs.len() && canon_own_brush_art(dst, ours).same(&canon_brush_art(dst, theirs))
}

/// The pieces of art of a brush to place, to compare in [`same_brush_art`].
fn canon_brush_art(dst: &Document, theirs: &[Arc<Node>]) -> ArtTrees {
    canon(dst, &settled_to_compare(theirs, &|_| false))
}

/// The pieces of art of a brush of `dst`, to compare in [`same_brush_art`].
fn canon_own_brush_art(dst: &Document, ours: &[Arc<Node>]) -> ArtTrees {
    canon(dst, &named(dst, &settled_to_compare(ours, &|_| false)))
}

/// Do graph designs `a` and `b` draw the same, with their connectors attached to the same objects of
/// the art, whatever ids it has, and with symbol sets of the same densities ([`same_densities`])? `docs` are
/// the documents that hold `a` and `b`. A graph starts the first paragraph of the type in a design's art, but
/// not in the opacity masks there ([`Document::reid_connector_parts`]), so only the masks are compared by the
/// paragraphs that go on from another frame.
fn same_design(dst: &Document, docs: [&Document; 2], a: &GraphDesign, b: &GraphDesign) -> bool {
    if Arc::ptr_eq(&a.art, &b.art) {
        return same_densities(docs, std::slice::from_ref(&a.art), std::slice::from_ref(&b.art));
    }
    let [a, b] = [a, b].map(|design| [settled_one(&design.art, &mut vectorcraft_doc::live::max_generated())]);
    let linked = |art: &[Arc<Node>]| canon_parts(dst, art, Document::reid_connector_parts);
    linked(&a).same(&linked(&b)) && same_densities(docs, &a, &b)
}

/// [`settled`] for the one object `art`.
fn settled_one(art: &Arc<Node>, remaining: &mut usize) -> Arc<Node> {
    let mut art = art.clone();
    super::settle_random_parts(std::slice::from_mut(&mut art), remaining);
    art
}

/// Does art `a` use a resource that `m` (images, symbols, patterns, brushes, swatches, graph
/// designs) gives another name, or a swatch or design that `m` drops?
fn uses_moved(a: &Node, m: ResourceNames<'_>) -> bool {
    let moved = |map: &Renames, k: &str| map.get(k).is_some_and(|(new, _)| new.as_deref() != Some(k));
    let (mut a, mut any) = (a.clone(), false);
    refs(&mut a, &mut ChangedMasks::default(), &mut |r| {
        any |= match r {
            Ref::Image(k, embedded) => moved(image_names(k, embedded, m[0], m[5]), k),
            Ref::Symbol(k) => moved(m[1], k),
            Ref::Pattern(k) => moved(m[2], k),
            Ref::Brush(k) => moved(m[3], k),
            Ref::Swatch(link) => link.as_deref().is_some_and(|k| moved(m[4], k)),
            Ref::GraphDesign(design) => design.as_deref().is_some_and(|k| moved(m[6], k)),
            Ref::LinkedPlate(_) => false,
        }
    });
    any
}

/// Copy each of `shared` in `map` under a free name, as [`names`] does for a definition `dst`
/// holds differently: a numbered variant of what `stem` gives for its name.
fn unshare<'a, T>(
    map: &mut Renames,
    shared: &[String],
    used: impl Iterator<Item = &'a String>,
    dst: &Definitions<'_, T>,
    avoid: impl Fn(&str) -> bool,
    stem: impl Fn(&str) -> &str,
) {
    if shared.is_empty() {
        return;
    }
    let mut claimed: BTreeSet<String> = used.cloned().chain(map.values().filter_map(|(n, _)| n.clone())).collect();
    for name in shared {
        let stem = stem(name);
        // A cut stem can be free itself, but the copy is found again only by its number.
        claimed.insert(stem.to_string());
        let free = free_name(stem, &mut claimed, dst, &avoid);
        map.insert(name.clone(), (Some(free), true));
    }
}

/// The renamed resources whose definitions are copied: (name in `src`, name in `dst`).
fn copies(m: &Renames) -> Vec<(&str, &str)> {
    m.iter().filter(|(_, (_, copy))| *copy).filter_map(|(old, (new, _))| Some((old.as_str(), new.as_deref()?))).collect()
}

/// The art a brush holds.
fn brush_art(b: &mut Brush) -> Vec<&mut Node> {
    match &mut b.kind {
        BrushKind::Scatter(s) => vec![&mut s.art],
        BrushKind::Art(a) => vec![&mut a.art],
        BrushKind::Pattern(p) => {
            [Some(&mut p.side), p.outer_corner.as_mut(), p.inner_corner.as_mut(), p.start.as_mut(), p.end.as_mut()].into_iter().flatten().collect()
        }
        BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => vec![],
    }
}

/// Point `link` at the name `map` gives, or drop it when `map` does.
fn relink(link: &mut Option<String>, map: &Renames) {
    if let Some((new, _)) = link.as_deref().and_then(|key| map.get(key)) {
        *link = new.clone();
    }
}

/// Apply the final resource-name plan to one incoming reference.
fn rename_ref(r: Ref<'_>, maps: ResourceNames<'_>) {
    let (map, key) = match r {
        Ref::Image(key, embedded) => (image_names(key, embedded, maps[0], maps[5]), key),
        Ref::Symbol(key) => (maps[1], key),
        Ref::Pattern(key) => (maps[2], key),
        Ref::Brush(key) => (maps[3], key),
        Ref::LinkedPlate(_) => return,
        Ref::Swatch(link) => return relink(link, maps[4]),
        Ref::GraphDesign(design) => return relink(design, maps[6]),
    };
    if let Some((Some(new), _)) = map.get(key.as_str()) {
        *key = new.clone();
    }
}

/// The kinds of [`Definition`], in the order of the plans in [`resource_names`].
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum ResourceKind {
    Symbol,
    Pattern,
    Brush,
    GraphDesign,
}

type ResourceKey = (ResourceKind, String);

/// A definition that can use others and that others can use.
enum Definition<'a> {
    Symbol(&'a Symbol, Option<Arc<SymbolVariant>>),
    Pattern(&'a PatternDef),
    Brush(&'a Brush),
    GraphDesign(&'a GraphDesign),
}

impl Definition<'_> {
    /// The definitions it uses, each once, in the order of the first references to them in its art, and
    /// then those that only its variant names.
    fn links(&self) -> Vec<ResourceKey> {
        let (art, variant): (Vec<Node>, _) = match self {
            Self::Symbol(symbol, variant) => (vec![Node::clone(&symbol.art)], variant.as_deref()),
            Self::Pattern(pattern) => (pattern.art.iter().map(|art| Node::clone(art)).collect(), None),
            Self::Brush(brush) => (brush_art(&mut Brush::clone(brush)).into_iter().map(|art| art.clone()).collect(), None),
            Self::GraphDesign(design) => (vec![Node::clone(&design.art)], None),
        };
        let mut links = vec![];
        let mut masks = ChangedMasks::default();
        for mut n in art {
            refs(&mut n, &mut masks, &mut |r| {
                links.push(match r {
                    Ref::Symbol(name) => (ResourceKind::Symbol, name.clone()),
                    Ref::Pattern(name) => (ResourceKind::Pattern, name.clone()),
                    Ref::Brush(name) => (ResourceKind::Brush, name.clone()),
                    Ref::GraphDesign(Some(name)) => (ResourceKind::GraphDesign, name.clone()),
                    Ref::Image(..) | Ref::Swatch(_) | Ref::LinkedPlate(_) | Ref::GraphDesign(None) => return,
                });
            });
        }
        links.extend(variant.into_iter().flat_map(variant_symbols).map(|name| (ResourceKind::Symbol, name.clone())));
        first_of_each(links)
    }
}

/// `items` without those that an earlier one equals. What objects that share an opacity mask use is then the
/// same as when each has a copy of it.
fn first_of_each<T: Ord + Clone>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut seen = BTreeSet::new();
    items.into_iter().filter(|item| seen.insert(item.clone())).collect()
}

/// The document `src` whose resources come into `dst`, with its brushes and the variants among the
/// symbols to bring in.
#[derive(Clone, Copy)]
struct Placing<'a> {
    dst: &'a Document,
    src: &'a Document,
    brushes: &'a [Brush],
    variants: &'a BTreeMap<String, Arc<SymbolVariant>>,
}

impl Placing<'_> {
    /// The definitions that the one of `src` named by `key` uses ([`Definition::links`]).
    fn links(&self, key: &ResourceKey) -> Vec<ResourceKey> {
        let name = &key.1;
        let definition = match key.0 {
            ResourceKind::Symbol => {
                self.src.symbols.iter().find(|symbol| symbol.name == *name).map(|symbol| Definition::Symbol(symbol, self.variants.get(name).cloned()))
            }
            ResourceKind::Pattern => self.src.pattern(name).map(Definition::Pattern),
            ResourceKind::Brush => self.brushes.iter().find(|brush| brush.name == *name).map(Definition::Brush),
            ResourceKind::GraphDesign => self.src.graph_designs.iter().find(|design| design.name == *name).map(Definition::GraphDesign),
        };
        definition.map_or_else(Vec::new, |definition| definition.links())
    }
}

/// The base name and the number of a canonical numbered variant from `unique_name`.
fn numbered_variant(name: &str) -> Option<(&str, u64)> {
    let (base, suffix) = name.rsplit_once(' ')?;
    if suffix.starts_with('0') || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = suffix.parse::<u64>().ok()?;
    (number >= 2).then_some((base, number))
}

/// The definitions that a document holds, for [`matching_name`].
struct Held<'a, T> {
    definitions: &'a Definitions<'a, T>,
    /// By base name, the canonical numbered variants from `unique_name` that no incoming resource
    /// uses as its name.
    numbered: BTreeMap<&'a str, BTreeMap<u64, (&'a str, &'a T)>>,
}

impl<'a, T> Held<'a, T> {
    fn new<'u>(definitions: &'a Definitions<'a, T>, used: impl Iterator<Item = &'u String>) -> Self {
        let used: BTreeSet<&str> = used.map(String::as_str).collect();
        let mut numbered: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
        for (candidate, definition) in definitions.iter() {
            if let Some((base, number)) = numbered_variant(candidate)
                && !used.contains(candidate)
            {
                numbered.entry(base).or_default().insert(number, (candidate, definition));
            }
        }
        Self { definitions, numbered }
    }

    /// Keep the variant `name` for the incoming resource that uses it now.
    fn take(&mut self, name: &str) {
        if let Some((base, number)) = numbered_variant(name)
            && let Some(variants) = self.numbered.get_mut(base)
        {
            variants.remove(&number);
        }
    }

    /// The names that [`matching_name`] looks at, in its order.
    fn candidates<'s>(&'s self, base: &'s str, stem: &str) -> Vec<&'s str> {
        let original = self.definitions.get(base).map(|_| base);
        let numbered = self.numbered.get(stem).into_iter().flat_map(|variants| variants.values().map(|(name, _)| *name));
        original.into_iter().chain(numbered).collect()
    }

    /// The definition `only` when it is the `same`, or without one, the match that [`matching_name`] finds.
    fn matching(&self, base: &str, stem: &str, only: Option<&str>, same: impl FnMut(&T) -> bool) -> Option<String> {
        match only {
            Some(name) => self.definitions.get(name).is_some_and(same).then(|| name.to_string()),
            None => matching_name(base, stem, self, same),
        }
    }
}

/// Prefer the original name, then only canonical numbered variants from `unique_name`, which
/// start with `stem`. Another incoming name is never stolen.
fn matching_name<T>(base: &str, stem: &str, held: &Held<'_, T>, mut same: impl FnMut(&T) -> bool) -> Option<String> {
    if held.definitions.get(base).is_some_and(&mut same) {
        return Some(base.to_string());
    }
    held.numbered.get(stem)?.values().find(|(_, definition)| same(definition)).map(|(name, _)| name.to_string())
}

/// The symbols, patterns, brushes and graph designs that a document holds.
struct HeldResources<'a> {
    symbols: Held<'a, Symbol>,
    variants: VariantLookup,
    patterns: Held<'a, PatternDef>,
    brushes: Held<'a, Brush>,
    designs: Held<'a, GraphDesign>,
}

impl HeldResources<'_> {
    /// The names that a copy of the incoming resource `key` can have here, the preferred first.
    fn candidates<'s>(&'s self, key: &'s ResourceKey) -> Vec<&'s str> {
        let name = &key.1;
        match key.0 {
            ResourceKind::Symbol => self.symbols.candidates(name, name),
            ResourceKind::Pattern => self.patterns.candidates(name, name),
            ResourceKind::Brush => self.brushes.candidates(name, name),
            ResourceKind::GraphDesign => self.designs.candidates(name, GraphDesign::numbered_stem(name)),
        }
    }

    /// The definitions that the one named by `key` in `dst`, the document that holds these, uses
    /// ([`Definition::links`]).
    fn links(&self, dst: &Document, key: &ResourceKey) -> Vec<ResourceKey> {
        let name = &key.1;
        let definition = match key.0 {
            ResourceKind::Symbol => {
                self.symbols.definitions.get(name).map(|symbol| Definition::Symbol(symbol, adopted_variant(dst, &self.variants, symbol)))
            }
            ResourceKind::Pattern => self.patterns.definitions.get(name).map(Definition::Pattern),
            ResourceKind::Brush => self.brushes.definitions.get(name).map(Definition::Brush),
            ResourceKind::GraphDesign => self.designs.definitions.get(name).map(Definition::GraphDesign),
        };
        definition.map_or_else(Vec::new, |definition| definition.links())
    }
}

/// One of the incoming definitions that use each other in a loop.
struct LoopMember<'a> {
    /// The names that a copy of it can have in the document.
    offered: BTreeSet<&'a str>,
    /// The definitions it uses ([`Definition::links`]): those of the loop by their incoming names,
    /// with true, and the others by their names in the document.
    links: Vec<(ResourceKey, bool)>,
}

impl<'a> LoopMember<'a> {
    /// The definitions of the loop that this one uses, with their names in the document when the
    /// definition that uses `theirs` there is its copy. `None` when that one uses others.
    fn used_by_copy(&'a self, theirs: &[ResourceKey]) -> Option<Vec<LoopCopy<'a>>> {
        if self.links.len() != theirs.len() {
            return None;
        }
        let mut used = vec![];
        for ((ours, looped), theirs) in self.links.iter().zip(theirs) {
            if ours.0 != theirs.0 || (!looped && ours.1 != theirs.1) {
                return None;
            }
            if *looped {
                used.push((ours, theirs.1.clone()));
            }
        }
        Some(used)
    }
}

/// A definition of a loop with the name of what could be its copy in the document.
type LoopCopy<'a> = (&'a ResourceKey, String);

/// One name in the document for each definition of a loop.
type LoopNames<'a> = BTreeMap<&'a ResourceKey, String>;

/// The work of a [`LoopSearch`] at most: 1 for each copy looked at and 1 for each link of the incoming
/// definition that it is compared with. Past it, the definitions of the loop are copied again.
const MAX_LOOP_WORK: usize = 2_000_000;

/// The search for copies in the document of the definitions in the loop `members`. It looks at each
/// copy once, however many searches reach it.
struct LoopSearch<'k> {
    members: &'k BTreeMap<&'k ResourceKey, LoopMember<'k>>,
    dst: &'k Document,
    held: &'k HeldResources<'k>,
    /// What is left of [`MAX_LOOP_WORK`]. At 0 the search is over and finds nothing more.
    work_left: usize,
    copies: Vec<LoopCopy<'k>>,
    /// Where each copy is in `copies`.
    places: BTreeMap<LoopCopy<'k>, usize>,
    /// The places of the copies that each of `copies` uses: `None` for one that does not fit.
    uses: Vec<Option<Vec<usize>>>,
    /// The links of each definition read in the document.
    links: BTreeMap<ResourceKey, Vec<ResourceKey>>,
    /// The names that [`Self::names`] found and has not given yet, by the place of the copy among them
    /// that the search starts at.
    found: BTreeMap<usize, LoopNames<'k>>,
}

impl<'k> LoopSearch<'k> {
    fn new(members: &'k BTreeMap<&'k ResourceKey, LoopMember<'k>>, dst: &'k Document, held: &'k HeldResources<'k>) -> Self {
        Self {
            members,
            dst,
            held,
            work_left: MAX_LOOP_WORK,
            copies: vec![],
            places: BTreeMap::new(),
            uses: vec![],
            links: BTreeMap::new(),
            found: BTreeMap::new(),
        }
    }

    fn place(&mut self, copy: LoopCopy<'k>) -> usize {
        let next = self.copies.len();
        let place = *self.places.entry(copy.clone()).or_insert(next);
        if place == next {
            self.copies.push(copy);
        }
        place
    }

    /// The names of all the definitions when `first`, one of them, is the one named `start` in the
    /// document and the copies use each other as the definitions of the loop do. No two of a kind
    /// share a name.
    fn names(&mut self, first: &'k ResourceKey, start: &str) -> Option<LoopNames<'k>> {
        if self.work_left == 0 {
            return None;
        }
        let from = self.copies.len();
        let place = self.place((first, start.to_string()));
        while let Some((key, name)) = self.copies.get(self.uses.len()).cloned() {
            let cost = self.members[key].links.len().saturating_add(1);
            let left = self.work_left.checked_sub(cost);
            self.work_left = left.unwrap_or(0);
            left?;
            let used = self.used_by(key, name);
            let used = used.map(|used| {
                let mut places: Vec<_> = used.into_iter().map(|copy| self.place(copy)).collect();
                places.sort_unstable();
                places.dedup();
                places
            });
            self.uses.push(used);
        }
        // No copy that an earlier search looked at uses a new one, so no group holds both.
        let graph: Vec<Vec<usize>> =
            self.uses[from..].iter().map(|used| used.iter().flatten().filter_map(|i| i.checked_sub(from)).collect()).collect();
        for (group, _) in components(&graph) {
            let group: Vec<usize> = group.into_iter().map(|i| i + from).collect();
            if let Some(names) = self.names_in(&group) {
                let of_first = group.iter().find(|i| self.copies[**i].0 == first);
                self.found.extend(of_first.map(|i| (*i, names)));
            }
        }
        self.found.remove(&place)
    }

    /// The copies that the one of `key` named `name` uses, when it fits.
    fn used_by(&mut self, key: &'k ResourceKey, name: String) -> Option<Vec<LoopCopy<'k>>> {
        let member = self.members.get(key).filter(|member| member.offered.contains(name.as_str()))?;
        let (dst, held) = (self.dst, self.held);
        let theirs = self.links.entry((key.0, name)).or_insert_with_key(|key| held.links(dst, key));
        member.used_by_copy(theirs)
    }

    /// The names of the copies `group`, places in order of copies that use each other, when they are
    /// one copy of each definition and use no copy outside the group.
    fn names_in(&self, group: &[usize]) -> Option<LoopNames<'k>> {
        let inside = |i: &usize| self.uses[*i].as_ref().is_some_and(|used| used.iter().all(|other| group.binary_search(other).is_ok()));
        if group.len() != self.members.len() || !group.iter().all(inside) {
            return None;
        }
        let names: LoopNames<'k> = group.iter().map(|i| self.copies[*i].clone()).collect();
        let distinct: BTreeSet<(ResourceKind, &String)> = names.iter().map(|(key, name)| (key.0, name)).collect();
        let complete = distinct.len() == self.members.len();
        complete.then_some(names)
    }
}

/// Share the definitions of `group`, which use each other in a loop and only resources outside it
/// whose names are final, when the document holds copies of them all that use each other in the same
/// way. Each definition is compared with the names of all the others in force.
///
/// The one with the fewest copies in the document is taken for each of them in turn, which gives the
/// copies of the others ([`LoopSearch`]). A copy is in one set of names at most, so each is compared
/// once at most.
fn reuse_loop(group: &[&ResourceKey], placing: Placing<'_>, held: &HeldResources<'_>, fixed: [&Renames; 3], plans: &mut [&mut Renames; 4]) {
    let maps = resource_names(fixed, plans);
    if group.iter().any(|key| keeps_name(key, maps)) {
        return;
    }
    let looped: BTreeSet<&ResourceKey> = group.iter().copied().collect();
    let members: BTreeMap<&ResourceKey, LoopMember<'_>> = group
        .iter()
        .map(|&key| {
            let links = placing.links(key).into_iter().filter_map(|link| {
                if looped.contains(&link) {
                    return Some((link, true));
                }
                let name = match planned(link.0, maps).get(&link.1) {
                    Some((name, _)) => name.clone()?,
                    None => link.1,
                };
                Some(((link.0, name), false))
            });
            // Two definitions to place can have the same name in the document.
            (key, LoopMember { offered: held.candidates(key).into_iter().collect(), links: first_of_each(links) })
        })
        .collect();
    let Some(first) = members.iter().min_by_key(|(_, member)| member.offered.len()).map(|(key, _)| *key) else { return };
    let mut search = LoopSearch::new(&members, placing.dst, held);
    for start in held.candidates(first) {
        let Some(names) = search.names(first, start) else { continue };
        let mut before = vec![];
        for (key, name) in &names {
            before.extend(plans[key.0 as usize].insert(key.1.clone(), (Some(name.clone()), false)).map(|plan| (*key, plan)));
        }
        let maps = resource_names(fixed, plans);
        if names.iter().all(|(key, name)| reusable_name(key, placing, held, maps, Some(name.as_str())).is_some()) {
            return;
        }
        for (key, plan) in before {
            plans[key.0 as usize].insert(key.1.clone(), plan);
        }
    }
}

/// Share the images that an earlier placement brought into the document, which holds `dst`, under
/// a free name (`photo 2`) instead of copying them again. The art that uses them can then match its
/// earlier copy too. A copy planned under its original name keeps that name.
fn reuse_image_copies(src: &Definitions<'_, ImageBlob>, dst: &Definitions<'_, ImageBlob>, used: &[String], images: &mut Renames) {
    let held = Held::new(dst, listed(used));
    for (key, entry) in images.iter_mut().filter(|(key, (name, copy))| *copy && name.as_ref() != Some(*key)) {
        let Some(blob) = src.get(key) else { continue };
        if let Some(name) = matching_name(key, key, &held, |other| other == blob) {
            *entry = (Some(name), false);
        }
    }
}

/// Gives each image of `images` that `src` lacks the image of `dst` under its key. A key made from an
/// image's bytes names the same image in every document.
fn name_lacking_images(src: &Definitions<'_, ImageBlob>, dst: &Definitions<'_, ImageBlob>, images: &mut Renames) {
    for (key, (new, _)) in images.iter_mut().filter(|(key, _)| src.get(key).is_none()) {
        if dst.get(key).is_some_and(|blob| blob.content_key() == *key) {
            *new = Some(key.clone());
        }
    }
}

/// The names of all resources: those of images, swatches and rewritten embedded rasters in `fixed`, and
/// `plans` by [`ResourceKind`].
fn resource_names<'a>(fixed: [&'a Renames; 3], plans: &'a [&mut Renames; 4]) -> ResourceNames<'a> {
    [fixed[0], &*plans[0], &*plans[1], &*plans[2], fixed[1], fixed[2], &*plans[3]]
}

/// The names in `maps` of the resources of a kind.
fn planned(kind: ResourceKind, maps: ResourceNames<'_>) -> &Renames {
    match kind {
        ResourceKind::Symbol => maps[1],
        ResourceKind::Pattern => maps[2],
        ResourceKind::Brush => maps[3],
        ResourceKind::GraphDesign => maps[6],
    }
}

/// Whether resource `key` keeps its original name in the document.
fn keeps_name(key: &ResourceKey, maps: ResourceNames<'_>) -> bool {
    planned(key.0, maps).get(&key.1).is_some_and(|(name, _)| name.as_deref() == Some(key.1.as_str()))
}

/// The name of the document's definition that is the same as the incoming one named by `key`, `only`
/// that one when it is given. Compare final incoming content, not the original references or
/// destination's resource name.
fn reusable_name(
    key: &ResourceKey,
    Placing { dst, src, brushes, variants }: Placing<'_>,
    held: &HeldResources<'_>,
    maps: ResourceNames<'_>,
    only: Option<&str>,
) -> Option<String> {
    let mut masks = ChangedMasks::default();
    let mut rename = |r: Ref<'_>| rename_ref(r, maps);
    match key.0 {
        ResourceKind::Symbol => {
            let source = src.symbols.iter().find(|symbol| symbol.name == key.1)?;
            let mut incoming = source.clone();
            refs(Arc::make_mut(&mut incoming.art), &mut masks, &mut rename);
            let variant = match variants.get(&key.1) {
                Some(v) => Some(remap_variant(v, maps[1])?),
                None => None,
            };
            held.symbols.matching(&key.1, &key.1, only, |candidate| {
                let mut normalized = candidate.clone();
                normalized.name = incoming.name.clone();
                adopted_variant(dst, &held.variants, candidate).as_deref() == variant.as_ref()
                    && same_symbol(dst, [dst, src], &normalized, &incoming)
                    && SymbolOptions::of(dst, &candidate.name) == SymbolOptions::of(src, &source.name)
            })
        }
        ResourceKind::Pattern => {
            let mut incoming = src.pattern(&key.1)?.clone();
            for art in &mut incoming.art {
                refs(Arc::make_mut(art), &mut masks, &mut rename);
            }
            held.patterns.matching(&key.1, &key.1, only, |candidate| {
                let mut normalized = candidate.clone();
                normalized.name = incoming.name.clone();
                same_pattern(dst, [dst, src], &normalized, &incoming)
            })
        }
        ResourceKind::Brush => {
            let mut incoming = brushes.iter().find(|brush| brush.name == key.1)?.clone();
            for art in brush_art(&mut incoming) {
                refs(art, &mut masks, &mut rename);
            }
            let (incoming, art) = incoming.apart();
            // The candidates are compared with one copy of the art.
            let theirs = std::cell::OnceCell::new();
            held.brushes.matching(&key.1, &key.1, only, |candidate| {
                let (mut normalized, own) = candidate.apart();
                normalized.name = incoming.name.clone();
                normalized == incoming
                    && same_brush_seed(dst, &candidate.name, src, &key.1, &incoming)
                    && own.len() == art.len()
                    && canon_own_brush_art(dst, &own).same(theirs.get_or_init(|| canon_brush_art(dst, &art)))
                    && same_densities([dst, src], &own, &art)
            })
        }
        ResourceKind::GraphDesign => {
            let mut incoming = src.graph_designs.iter().find(|design| design.name == key.1)?.clone();
            refs(Arc::make_mut(&mut incoming.art), &mut masks, &mut rename);
            held.designs.matching(&key.1, GraphDesign::numbered_stem(&key.1), only, |candidate| same_design(dst, [dst, src], candidate, &incoming))
        }
    }
}

/// Finalize the name of each copied definition only after those of the copied definitions it uses,
/// and the names of definitions that use each other in a loop together: a symbol can draw another
/// one's variant, which names its base symbol for editing.
fn reuse_remapped_resources(
    placing: Placing<'_>,
    dst_definitions: &DocumentDefinitions<'_>,
    used: &Used,
    fixed: [&Renames; 3],
    mut plans: [&mut Renames; 4],
) {
    let mut keys: Vec<ResourceKey> = vec![];
    for kind in [ResourceKind::Symbol, ResourceKind::Pattern, ResourceKind::Brush, ResourceKind::GraphDesign] {
        keys.extend(plans[kind as usize].iter().filter(|(_, (_, copy))| *copy).map(|(name, _)| (kind, name.clone())));
    }
    let places: BTreeMap<&ResourceKey, usize> = keys.iter().enumerate().map(|(i, key)| (key, i)).collect();
    let uses: Vec<Vec<usize>> = keys
        .iter()
        .map(|key| {
            let uses: BTreeSet<usize> = placing.links(key).iter().filter_map(|link| places.get(link).copied()).collect();
            uses.into_iter().collect()
        })
        .collect();
    let mut held = HeldResources {
        symbols: Held::new(dst_definitions.symbols, listed(&used.symbols)),
        variants: VariantLookup::default(),
        patterns: Held::new(dst_definitions.patterns, listed(&used.patterns)),
        brushes: Held::new(dst_definitions.brushes, listed(&used.brushes)),
        designs: Held::new(dst_definitions.designs, listed(&used.graph_designs)),
    };
    for (group, looped) in components(&uses) {
        let group: Vec<&ResourceKey> = group.into_iter().map(|i| &keys[i]).collect();
        if looped {
            reuse_loop(&group, placing, &held, fixed, &mut plans);
        } else {
            for key in &group {
                let maps = resource_names(fixed, &plans);
                // A copy planned under its original name keeps that name.
                let reused = if keeps_name(key, maps) { None } else { reusable_name(key, placing, &held, maps, None) };
                if let Some(name) = reused {
                    plans[key.0 as usize].insert(key.1.clone(), (Some(name), false));
                }
            }
        }
        // Long names can share a stem: a copy that one design reuses is not free.
        for key in group.iter().filter(|key| key.0 == ResourceKind::GraphDesign) {
            if let Some((Some(name), false)) = plans[key.0 as usize].get(&key.1) {
                held.designs.take(name);
            }
        }
    }
}

/// Remap only incoming resources before resource equality decides whether to share or copy. The
/// placed nodes keep their families until nothing can fail anymore.
/// Report actual family renaming for the final copied-resource reuse phase.
fn remap_composite_families(src: &Document, used: &Used, brushes: &mut [Brush], plan: &CompositeImport) -> (Document, bool) {
    let mut staged = src.clone();
    let mut aliased = false;
    let mut masks = ChangedMasks::default();
    let symbols = staged.symbols.iter_mut().filter(|symbol| used.symbols.contains(&symbol.name)).map(|symbol| &mut symbol.art);
    let designs = staged.graph_designs.iter_mut().filter(|design| used.graph_designs.contains(&design.name)).map(|design| &mut design.art);
    for art in symbols.chain(designs) {
        each_mut_with(Arc::make_mut(art), &mut masks, &mut |node| {
            node_families(node, &mut |family| {
                aliased |= plan.rename(family);
            });
        });
    }
    for pattern in staged.patterns.iter_mut().filter(|pattern| used.patterns.contains(&pattern.name)) {
        for art in &mut pattern.art {
            each_mut_with(Arc::make_mut(art), &mut masks, &mut |node| {
                node_families(node, &mut |family| {
                    aliased |= plan.rename(family);
                });
            });
        }
    }
    for brush in brushes.iter_mut().filter(|brush| used.brushes.contains(&brush.name)) {
        for art in brush_art(brush) {
            each_mut_with(art, &mut masks, &mut |node| {
                node_families(node, &mut |family| {
                    aliased |= plan.rename(family);
                });
            });
        }
    }
    (staged, aliased)
}

/// Discover the incoming resource frontier and its composite-font users before planning
/// names or changing either document. Resource order and the no-composite fast path stay shared.
/// What the art of graph designs uses counts with `designs`.
fn collect_resources(
    src: &Document,
    nodes: &mut [Node],
    composites: bool,
    designs: bool,
    variants: Option<&VariantLookup>,
) -> (Used, Vec<Brush>, BTreeSet<String>, BTreeSet<String>) {
    let mut used = Used::default();
    let mut families = BTreeSet::new();
    let mut dimension_families = BTreeSet::new();
    let mut note_families = |node: &mut Node| {
        if let Some(dimension) = &node.extras().dimension {
            dimension_families.insert(dimension.options.font_family.to_lowercase());
        }
        node_families(node, &mut |name| {
            families.insert(name.to_lowercase());
        });
    };
    // The opacity masks whose references, and whose fonts, have been noted.
    let (mut noted, mut searched) = (ChangedMasks::default(), ChangedMasks::default());
    for n in nodes.iter_mut() {
        refs(n, &mut noted, &mut |r| used.note(r));
        if composites {
            each_mut_with(n, &mut searched, &mut note_families);
        }
    }
    let src_brushes = vectorcraft_brush::library(src);
    // Symbol, pattern, brush and graph design art and tint swatches can use more resources (the
    // lists grow while they are walked).
    let (mut si, mut pi, mut wi, mut bi, mut ii, mut gi) = (0, 0, 0, 0, 0, 0);
    loop {
        let mut art: Vec<Node> = vec![];
        if let Some(name) = used.embedded_rasters.get(ii) {
            ii += 1;
            if let Some(image) = src.images.get(name) {
                for (name, _) in image.spot_plates() {
                    if !used.swatches.contains(&name) {
                        used.swatches.push(name);
                    }
                }
            }
        } else if let Some(name) = used.symbols.get(si) {
            si += 1;
            if let Some(symbol) = src.symbols.iter().find(|s| s.name == *name) {
                if let Some(variant) = variants.and_then(|variants| adopted_variant(src, variants, symbol)) {
                    let name = name.clone();
                    for dependency in variant_symbols(&variant) {
                        if !used.symbols.contains(dependency) {
                            used.symbols.push(dependency.clone());
                        }
                    }
                    used.variants.insert(name, variant);
                }
                art.push((*symbol.art).clone());
            }
        } else if let Some(name) = used.patterns.get(pi) {
            pi += 1;
            art.extend(src.pattern(name).into_iter().flat_map(|p| p.art.iter().map(|a| (**a).clone())));
        } else if let Some(name) = used.swatches.get(wi) {
            wi += 1;
            if let Some(mut paint) = src.swatch(name).map(|w| w.paint.clone()) {
                paint_refs(&mut paint, &mut |r| used.note(r));
            }
        } else if let Some(name) = used.brushes.get(bi) {
            bi += 1;
            if let Some(mut b) = src_brushes.iter().find(|b| b.name == *name).cloned() {
                art.extend(brush_art(&mut b).into_iter().map(|a| a.clone()));
            }
        } else if let Some(name) = used.graph_designs.get(gi).filter(|_| designs) {
            gi += 1;
            art.extend(src.graph_designs.iter().find(|g| g.name == *name).map(|g| (*g.art).clone()));
        } else {
            break;
        }
        for mut a in art {
            refs(&mut a, &mut noted, &mut |r| used.note(r));
            if composites {
                each_mut_with(&mut a, &mut searched, &mut note_families);
            }
        }
    }
    (used, src_brushes, families, dimension_families)
}

/// The names of the symbols of `src` that `nodes` use, directly or through other resources, graph
/// designs included.
pub(super) fn used_symbols(src: &Document, nodes: &mut [Node]) -> BTreeSet<String> {
    collect_resources(src, nodes, false, true, Some(&VariantLookup::default())).0.symbols.into_iter().collect()
}

struct RasterInks<'a> {
    swatches: Renames,
    images: BTreeMap<&'a str, vectorcraft_doc::ImageBlob>,
}

/// The inks of the embedded rasters coming in, and the names those that can't keep theirs take.
#[derive(Default)]
struct PlateAliases {
    inks: BTreeSet<String>,
    /// Every swatch and plate name coming in.
    incoming: BTreeSet<String>,
    /// The plate names of the document's images.
    destination: BTreeSet<String>,
    /// The names no new alias can have.
    taken: BTreeSet<String>,
    names: BTreeMap<String, String>,
}

impl PlateAliases {
    /// Name ink `name` after itself with a free number.
    fn add(&mut self, name: &str, cmd: &str) -> Result<String> {
        let taken = &self.taken;
        let alias = (2..=taken.len().saturating_add(2))
            .map(|index| numbered_swatch_name(name, index, true))
            .find(|candidate| !taken.contains(candidate))
            .ok_or_else(|| vectorcraft_engine_base::bad(cmd, "could not choose a free name for a placed image plate"))?;
        self.taken.insert(alias.clone());
        self.names.insert(name.to_owned(), alias.clone());
        Ok(alias)
    }

    /// Whether the document's swatch `held` can stand for swatch `name`: it has that name, or is a
    /// numbered copy of ink `name` that nothing else coming in uses.
    fn can_share(&self, name: &str, held: &str) -> bool {
        name == held
            || (self.inks.contains(name)
                && numbered_swatch_copy(name, held)
                && !self.incoming.contains(held)
                && !self.names.values().any(|alias| alias == held))
    }
}

/// The paint a copy of swatch `source` called `name` has in the document. `rename` gives the new
/// name (`None`: dropped) of each link that changes. A gradient swatch's paint can name the swatch
/// itself.
fn relinked_paint(source: &Swatch, name: &str, rename: impl Fn(&str) -> Option<Option<String>>) -> Paint {
    let mut paint = source.paint.clone();
    paint_refs(&mut paint, &mut |r| {
        let Ref::Swatch(link) = r else { return };
        if link.as_ref() == Some(&source.name) {
            *link = Some(name.to_owned());
        } else if let Some(new) = link.as_deref().and_then(&rename) {
            *link = new;
        }
    });
    paint
}

/// The swatch links of `paint` by position, `None` for a color without one.
fn link_positions(paint: &Paint) -> Vec<Option<String>> {
    let mut links = match paint {
        Paint::Gradient(gradient) => vec![gradient.swatch.clone()],
        _ => vec![],
    };
    paint.clone().map_links(&mut |_, link, _| {
        links.push(link.clone());
        false
    });
    links
}

fn same_swatch_kind(a: &Swatch, b: &Swatch) -> bool {
    (a.global, a.spot) == (b.global, b.spot)
}

type SwatchLinks<'a> = BTreeMap<&'a str, BTreeSet<&'a str>>;

/// The swatches whose names in the document are still to be decided.
struct Undecided<'a> {
    /// Each one with the other undecided swatches it links to.
    links: SwatchLinks<'a>,
    /// The swatches that link to each one.
    users: SwatchLinks<'a>,
    /// Those that link to no undecided swatch.
    ready: BTreeSet<&'a str>,
    /// Where [`Self::next_group`] went, each one leading to the next: it goes on from the last that
    /// is still undecided.
    path: Vec<&'a str>,
}

impl<'a> Undecided<'a> {
    fn new(waiting: &[(&'a str, &Swatch)]) -> Self {
        let names: BTreeSet<&'a str> = waiting.iter().map(|(name, _)| *name).collect();
        let (mut links, mut users) = (SwatchLinks::new(), SwatchLinks::new());
        for (name, source) in waiting {
            let positions = link_positions(&source.paint);
            let bases: BTreeSet<&'a str> =
                positions.iter().flatten().filter_map(|base| names.get(base.as_str()).copied()).filter(|base| base != name).collect();
            for base in &bases {
                users.entry(*base).or_default().insert(*name);
            }
            links.insert(*name, bases);
        }
        let ready = links.iter().filter(|(_, bases)| bases.is_empty()).map(|(name, _)| *name).collect();
        Self { links, users, ready, path: vec![] }
    }

    /// The undecided swatches that `start` leads to along `edges`, `start` included.
    fn reach(&self, start: &'a str, edges: &SwatchLinks<'a>) -> BTreeSet<&'a str> {
        let mut seen = BTreeSet::from([start]);
        let mut open = vec![start];
        while let Some(name) = open.pop() {
            for next in edges.get(name).into_iter().flatten() {
                if self.links.contains_key(next) && seen.insert(*next) {
                    open.push(*next);
                }
            }
        }
        seen
    }

    /// The swatches to decide next: one that links to no undecided swatch, else swatches that link
    /// to each other and to no other undecided one.
    fn next_group(&mut self) -> Option<BTreeSet<&'a str>> {
        if let Some(name) = self.ready.first() {
            return Some(BTreeSet::from([*name]));
        }
        while self.path.last().is_some_and(|name| !self.links.contains_key(name)) {
            self.path.pop();
        }
        if self.path.is_empty() {
            self.path.push(self.links.keys().next()?);
        }
        loop {
            let at = *self.path.last()?;
            let bases = self.reach(at, &self.links);
            let users = self.reach(at, &self.users);
            match bases.difference(&users).next() {
                Some(base) => self.path.push(base),
                None => return Some(bases),
            }
        }
    }

    fn decided(&mut self, name: &str) {
        self.links.remove(name);
        self.ready.remove(name);
        for user in self.users.get(name).into_iter().flatten() {
            if let Some(bases) = self.links.get_mut(user) {
                bases.remove(name);
                if bases.is_empty() {
                    self.ready.insert(*user);
                }
            }
        }
    }
}

/// Names for swatch `name` and the undecided swatches it leads to that make `name` the document's
/// swatch `held`, when `dst` holds what the copy of each would be. The links of `held` give the
/// names of the swatches that `name` links to, and so on. A link that `held` lacks is to a swatch
/// that is dropped, which an ink never is.
fn held_names(
    dst: &Document,
    src: &Document,
    (name, held): (&str, &str),
    undecided: &Undecided<'_>,
    swatches: &Renames,
    plates: &PlateAliases,
) -> Option<BTreeMap<String, Option<String>>> {
    let mut found: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut open = vec![(name.to_owned(), Some(held.to_owned()))];
    while let Some((name, held)) = open.pop() {
        if let Some(known) = found.get(&name) {
            if *known != held {
                return None;
            }
            continue;
        }
        if let Some(held) = &held {
            let (source, candidate) = (src.swatch(&name)?, dst.swatch(held)?);
            if !same_swatch_kind(source, candidate) || !plates.can_share(&name, held) {
                return None;
            }
            for (base, new) in link_positions(&source.paint).into_iter().zip(link_positions(&candidate.paint)) {
                if let Some(base) = base.filter(|base| *base != name && undecided.links.contains_key(base.as_str())) {
                    open.push((base, new));
                }
            }
        } else if plates.inks.contains(&name) {
            return None;
        }
        found.insert(name, held);
    }
    let rename = |base: &str| found.get(base).cloned().or_else(|| swatches.get(base).map(|(new, _)| new.clone()));
    let like_copy = |name: &str, held: &str| {
        src.swatch(name)
            .zip(dst.swatch(held))
            .is_some_and(|(source, candidate)| relinked_paint(source, held, rename) == relinked_paint(candidate, held, |_| None))
    };
    found.iter().all(|(name, held)| held.as_deref().is_none_or(|held| like_copy(name, held))).then_some(found)
}

/// Names in `dst` for the swatches the art uses. One that the document holds as its copy would be,
/// with the links that a copy drops or renames (a tint or gradient whose base swatch `dst` defines
/// differently), is shared. Another one that a raster prints goes by an alias, and the links to any
/// other are dropped, as are those to a swatch that `dst` has and `src` does not.
fn swatch_names(dst: &Document, src: &Document, used: &Used, plates: &mut PlateAliases, cmd: &str) -> Result<Renames> {
    let mut swatches = Renames::new();
    let mut waiting = vec![];
    for name in &used.swatches {
        let held = dst.swatch(name);
        let Some(source) = src.swatch(name) else {
            if held.is_some() {
                swatches.insert(name.clone(), (None, false));
            }
            continue;
        };
        let ink = plates.inks.contains(name);
        let occupied = held.is_some() || (ink && (dst.swatch_name_taken(name) || plates.destination.contains(name)));
        if !occupied {
            swatches.insert(name.clone(), (Some(name.clone()), true));
        } else if ink || held.is_some_and(|held| same_swatch_kind(source, held)) {
            waiting.push((name.as_str(), source));
        } else {
            swatches.insert(name.clone(), (None, false));
        }
    }
    // A swatch is compared after those it links to, and swatches that link to each other together.
    let mut undecided = Undecided::new(&waiting);
    while let Some(group) = undecided.next_group() {
        let shared = group.iter().find_map(|name| {
            let ink = plates.inks.contains(*name);
            let numbered = dst.swatches_iter().map(|swatch| swatch.name.as_str()).filter(|held| ink && held != name && plates.can_share(name, held));
            std::iter::once(*name).chain(numbered).find_map(|held| held_names(dst, src, (name, held), &undecided, &swatches, plates))
        });
        let mut names = Renames::new();
        if let Some(shared) = shared {
            for (name, held) in shared {
                if let Some(alias) = held.as_ref().filter(|held| **held != name) {
                    plates.names.insert(name.clone(), alias.clone());
                }
                names.insert(name, (held, false));
            }
        } else {
            // Without the others, an ink can still be one that the document holds.
            names.extend(group.iter().filter(|name| !plates.inks.contains(**name)).map(|name| ((*name).to_owned(), (None, false))));
            if names.is_empty() {
                for name in group {
                    names.insert(name.to_owned(), (Some(plates.add(name, cmd)?), true));
                }
            }
        }
        for name in names.keys() {
            undecided.decided(name);
        }
        swatches.extend(names);
    }
    Ok(swatches)
}

/// Group by plate count and ordered equivalents. Treat both representations of zero alike.
fn plate_equivalents(plates: &[(String, [f32; 4])]) -> Vec<[u32; 4]> {
    plates.iter().map(|(_, color)| color.map(|value| if value == 0.0 { 0 } else { value.to_bits() })).collect()
}

/// Destinations that share the ordered equivalents can still have unrelated names. Index each
/// position by name so only rows with a possible replacement reach TIFF verification.
type PlatePositions<'a> = BTreeMap<(usize, &'a str), Vec<usize>>;

struct PlateCandidates<'a> {
    destination: &'a [SpotPlates],
    by_equivalents: BTreeMap<Vec<[u32; 4]>, PlatePositions<'a>>,
}

impl<'a> PlateCandidates<'a> {
    fn new(destination: &'a [SpotPlates]) -> Self {
        let mut by_equivalents: BTreeMap<_, PlatePositions<'_>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (row, plates) in destination.iter().enumerate() {
            let equivalents = plate_equivalents(plates);
            let names: Vec<_> = plates.iter().map(|(name, _)| name.as_str()).collect();
            if !seen.insert((equivalents.clone(), names)) {
                continue;
            }
            let positions = by_equivalents.entry(equivalents).or_default();
            for (index, (name, _)) in plates.iter().enumerate() {
                positions.entry((index, name)).or_default().push(row);
            }
        }
        Self { destination, by_equivalents }
    }

    fn matching(&self, source: &SpotPlates, available: &BTreeMap<String, BTreeSet<&str>>) -> impl Iterator<Item = &'a SpotPlates> {
        let mut rows = BTreeSet::new();
        if let Some(positions) = self.by_equivalents.get(&plate_equivalents(source)) {
            for (index, (name, _)) in source.iter().enumerate() {
                for alias in available.get(name).into_iter().flatten() {
                    rows.extend(positions.get(&(index, alias)).into_iter().flatten().copied());
                }
            }
        }
        let destination = self.destination;
        rows.into_iter().map(move |row| &destination[row])
    }
}

/// The ordered plate metadata proposes mappings for unbound aliases. Verify them
/// against the entire rewritten TIFF before reuse.
fn matching_plate_aliases(
    source: &[(String, [f32; 4])],
    target: &[(String, [f32; 4])],
    aliases: &BTreeMap<String, String>,
    available: &BTreeMap<String, BTreeSet<&str>>,
) -> Option<BTreeMap<String, String>> {
    if source.len() != target.len() {
        return None;
    }
    let mut reused = BTreeMap::new();
    for ((name, color), (candidate, other_color)) in source.iter().zip(target) {
        if color != other_color {
            return None;
        }
        if aliases.get(name).unwrap_or(name) == candidate {
            continue;
        }
        if !available.get(name).is_some_and(|names| names.contains(candidate.as_str())) || reused.values().any(|alias| alias == candidate) {
            return None;
        }
        reused.insert(name.clone(), candidate.clone());
    }
    (!reused.is_empty()).then_some(reused)
}

fn previous_raster_aliases<'a>(
    dst: &Document,
    blob: &ImageBlob,
    source: &SpotPlates,
    destination: impl Iterator<Item = &'a SpotPlates>,
    aliases: &BTreeMap<String, String>,
    available: &BTreeMap<String, BTreeSet<&str>>,
) -> Option<(BTreeMap<String, String>, ImageBlob)> {
    // Reuse is optional. Similar plate metadata can belong to many different sample streams.
    const MAX_REWRITES: usize = 4;
    let mut tried = BTreeSet::new();
    let mut plans = destination
        .filter_map(|candidate| matching_plate_aliases(source, candidate, aliases, available))
        .filter(|plan| tried.insert(plan.clone()))
        .take(MAX_REWRITES);
    plans.find_map(|plan| {
        let mut proposed = aliases.clone();
        proposed.extend(plan.clone());
        let renamed = rename_image_plates(blob, &proposed).ok().flatten()?;
        let existing = dst.images.get(&renamed.content_key())?;
        (!existing.is_proxy() && existing.bytes == renamed.bytes).then_some((plan, renamed))
    })
}

fn reuse_verified_plate_aliases<'a>(
    dst: &Document,
    src: &Document,
    embedded: &BTreeMap<&'a str, SpotPlates>,
    destination: &[SpotPlates],
    incoming: &BTreeSet<String>,
    aliases: &mut BTreeMap<String, String>,
) -> BTreeMap<&'a str, ImageBlob> {
    let existing_names: BTreeSet<_> = destination.iter().flatten().map(|(name, _)| name.as_str()).filter(|name| !incoming.contains(*name)).collect();
    let assigned: BTreeSet<_> = aliases.values().map(String::as_str).collect();
    let mut available: BTreeMap<_, _> = aliases
        .iter()
        .filter(|(name, _)| src.swatch(name).is_none())
        .map(|(name, _)| {
            let candidates = existing_names
                .iter()
                .copied()
                .filter(|candidate| !assigned.contains(candidate))
                .filter(|candidate| !dst.swatch_name_taken(candidate) && numbered_swatch_copy(name, candidate))
                .collect::<BTreeSet<_>>();
            (name.clone(), candidates)
        })
        .filter(|(_, candidates)| !candidates.is_empty())
        .collect();
    if available.is_empty() {
        return BTreeMap::new();
    }
    let candidates = PlateCandidates::new(destination);
    let mut reused = BTreeMap::new();
    for (&key, plates) in embedded {
        if !plates.iter().any(|(name, _)| available.contains_key(name)) {
            continue;
        }
        let selected = candidates.matching(plates, &available);
        let Some((plan, blob)) = previous_raster_aliases(dst, &src.images[key], plates, selected, aliases, &available) else { continue };
        for (name, alias) in plan {
            available.retain(|_, candidates| {
                candidates.remove(alias.as_str());
                !candidates.is_empty()
            });
            aliases.insert(name, alias);
        }
        // A later match must use the same assignments for every plate in this image.
        for (name, _) in plates {
            available.remove(name);
        }
        reused.insert(key, blob);
    }
    reused
}

fn placed_raster_inks<'a>(dst: &Document, src: &Document, used: &'a Used, cmd: &str) -> Result<RasterInks<'a>> {
    let plate_names = |key: &'a String| Some((key.as_str(), src.images.get(key)?.spot_plates()));
    let embedded: BTreeMap<_, _> = used.embedded_rasters.iter().filter_map(plate_names).filter(|(_, plates)| !plates.is_empty()).collect();
    let inks: BTreeSet<_> = embedded.values().flatten().map(|(name, _)| name.clone()).collect();
    if inks.is_empty() {
        let swatches = swatch_names(dst, src, used, &mut PlateAliases::default(), cmd)?;
        return Ok(RasterInks { swatches, images: BTreeMap::new() });
    }
    let mut incoming = inks.clone();
    incoming.extend(used.swatches.iter().cloned());
    incoming.extend(used.linked_plates.iter().cloned());
    incoming.extend(used.original_images.iter().filter_map(plate_names).flat_map(|(_, plates)| plates.into_iter().map(|(name, _)| name)));
    let (destination, linked) = document_plate_usage(dst);
    let destination_inks: BTreeSet<_> = destination.iter().flatten().map(|(name, _)| name.clone()).chain(linked.iter().cloned()).collect();
    let taken = incoming
        .iter()
        .chain(&destination_inks)
        .chain(dst.swatches_iter().map(|swatch| &swatch.name))
        .chain(dst.swatch_groups.iter().map(|group| &group.name))
        .cloned()
        .collect();
    let unbound: Vec<_> = inks.iter().filter(|name| src.swatch(name).is_none() && dst.swatch_name_taken(name)).cloned().collect();
    let mut plates = PlateAliases { inks, incoming, destination: destination_inks, taken, names: BTreeMap::new() };
    let swatches = swatch_names(dst, src, used, &mut plates, cmd)?;
    for name in unbound {
        plates.add(&name, cmd)?;
    }
    let PlateAliases { mut incoming, names: mut aliases, .. } = plates;
    if aliases.is_empty() {
        return Ok(RasterInks { swatches, images: BTreeMap::new() });
    }
    incoming.extend(linked);
    let mut renamed_images = reuse_verified_plate_aliases(dst, src, &embedded, &destination, &incoming, &mut aliases);
    for key in embedded.into_keys() {
        if let std::collections::btree_map::Entry::Vacant(entry) = renamed_images.entry(key)
            && let Some(renamed) = rename_image_plates(&src.images[key], &aliases).map_err(|why| vectorcraft_engine_base::bad(cmd, why))?
        {
            entry.insert(renamed);
        }
    }
    Ok(RasterInks { swatches, images: renamed_images })
}

/// Store edited rasters independently of the source file's content key.
fn map_renamed_raster_keys(
    dst: &Document,
    src: &Document,
    renamed_images: &BTreeMap<&str, ImageBlob>,
    images: &Renames,
    cmd: &str,
) -> Result<Renames> {
    let mut rasters = Renames::new();
    let mut planned: BTreeMap<String, &ImageBlob> =
        copies(images).into_iter().filter_map(|(old, new)| src.images.get(old).map(|blob| (new.to_string(), blob))).collect();
    // Keep the source key available for linked images and for later placements of the original.
    for (source_key, blob) in renamed_images {
        let key = blob.content_key();
        let existing = dst.images.get(&key).filter(|blob| !blob.is_proxy());
        let conflicts = |other: &ImageBlob| other.bytes != blob.bytes;
        if existing.is_some_and(conflicts) || planned.get(&key).is_some_and(|other| conflicts(other)) {
            return Err(vectorcraft_engine_base::bad(cmd, "renamed image plates conflict with existing image data"));
        }
        let copy = existing.is_none() && !planned.contains_key(&key);
        planned.insert(key.clone(), blob);
        rasters.insert(source_key.to_string(), (Some(key), copy));
    }
    Ok(rasters)
}

/// Equal font bytes can reuse an existing image entry whose runtime lease is still empty.
/// Transfer the validated lease of `blob` too: cached text nodes hold only weak references.
fn share_file_font(target: &mut ImageBlob, blob: &ImageBlob) {
    if blob.mime != vectorcraft_doc::FILE_FONT_MIME {
        return;
    }
    let owner = blob.file_font.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(face) = owner.as_ref().filter(|face| std::ptr::eq(face.bytes(), blob.bytes.as_slice()) || face.bytes() == blob.bytes.as_slice()) {
        *target.file_font.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(face.clone());
    }
}

/// The placed documents that `nodes`, art of `d`, show, one for each key, those in the art of the
/// symbols, patterns and brushes they use included.
pub(super) fn placed_documents(d: &Document, nodes: &[Node]) -> Vec<PlacedDocument> {
    let mut nodes = nodes.to_vec();
    // A graph shows its own copies of its designs, not the art stored in the document.
    let (used, brushes, ..) = collect_resources(d, &mut nodes, false, false, None);
    let mut placed = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut visit = |n: &Node| {
        walk_with_masks_once(n, &mut seen, &mut |n| {
            if let NodeKind::PlacedDocument(p) = &n.kind {
                placed.entry(p.key.clone()).or_insert_with(|| (**p).clone());
            }
        });
    };
    nodes.iter().for_each(&mut visit);
    d.symbols.iter().filter(|s| used.symbols.contains(&s.name)).for_each(|s| visit(&s.art));
    d.patterns.iter().filter(|p| used.patterns.contains(&p.name)).flat_map(|p| &p.art).for_each(|n| visit(n));
    brushes.iter().filter(|b| used.brushes.contains(&b.name)).flat_map(|b| b.art()).for_each(&mut visit);
    placed.into_values().collect()
}

/// Add `w`, a copy of the swatch `name` of `src`, to `dst` with the RGB color that its tints are mixed
/// from ([`Document::own_ink`]).
fn add_swatch(dst: &mut Document, src: &Document, name: &str, w: Swatch) {
    let new = w.name.clone();
    dst.swatches.push(w);
    if let Some(rgb) = src.ink_color(name).and_then(|ink| ink.tints) {
        dst.set_tint_source(&new, rgb);
    }
}

/// Give the swatches that `dst` had already, and that swatches of `src` are there (`names`), the RGB color
/// that the tints of those are mixed from. A swatch keeps one of its own.
fn share_sources(dst: &mut Document, src: &Document, names: &Renames) {
    if src.tint_sources.is_empty() {
        return;
    }
    for (old, held) in names.iter().filter(|(_, (_, copy))| !copy).filter_map(|(old, (new, _))| Some((old, new.as_deref()?))) {
        if let Some(rgb) = src.ink_color(old).and_then(|ink| ink.tints)
            && dst.ink_color(held).is_some_and(|ink| ink.tints.is_none())
        {
            dst.set_tint_source(held, rgb);
        }
    }
}

/// Copy the resources that `n` uses and `dst` lacks from `src`, a copy of `dst` that resources were
/// added to, under the names they have there. The symbol sets in their art have the Symbol Set Densities that
/// `src` records.
pub(crate) fn copy_added(dst: &mut Document, src: &Document, n: &mut Node) {
    let composites = src.composite_fonts.len() > dst.composite_fonts.len();
    let (used, src_brushes, families, dimension_families) = collect_resources(src, std::slice::from_mut(n), composites, true, None);
    // The ids of the art added to `src` stay out of those `dst` gives out.
    dst.raise_next_id(src.peek_next_id());
    for name in &used.images {
        let Some(blob) = src.images.get(name) else { continue };
        match dst.images.get_mut(name) {
            Some(target) => share_file_font(target, blob),
            None => {
                dst.images.insert(name.clone(), blob.clone());
            }
        }
    }
    // `used` lists each name once, so what a loop adds is not looked for again.
    let held: HashSet<&str> = dst.symbols.iter().map(|s| s.name.as_str()).collect();
    let lacking: Vec<&String> = used.symbols.iter().filter(|name| !held.contains(name.as_str())).collect();
    for name in lacking {
        if let Some(symbol) = src.symbols.iter().find(|s| s.name == *name) {
            dst.symbols.push(symbol.clone());
            dst.add_set_densities(src.set_densities_in([&*symbol.art]));
            SymbolOptions::of(src, name).give(dst, name);
        }
    }
    for name in &used.patterns {
        if dst.pattern(name).is_none()
            && let Some(pattern) = src.pattern(name)
        {
            dst.patterns.push(pattern.clone());
            dst.add_set_densities(src.set_densities_in(pattern.art.iter().map(|art| &**art)));
        }
    }
    let held: HashSet<&str> = dst.graph_designs.iter().map(|g| g.name.as_str()).collect();
    let lacking: Vec<&String> = used.graph_designs.iter().filter(|name| !held.contains(name.as_str())).collect();
    for name in lacking {
        if let Some(design) = src.graph_designs.iter().find(|g| g.name == *name) {
            dst.graph_designs.push(design.clone());
            dst.add_set_densities(src.set_densities_in([&*design.art]));
        }
    }
    for name in &used.swatches {
        if dst.swatch(name).is_none()
            && let Some(swatch) = src.swatch(name)
        {
            add_swatch(dst, src, name, swatch.clone());
        }
    }
    let held = vectorcraft_brush::library(dst);
    let lacks = |name: &&String| !held.iter().any(|b| b.name == **name);
    let brushes: Vec<Brush> = used.brushes.iter().filter(lacks).filter_map(|name| src_brushes.iter().find(|b| b.name == *name)).cloned().collect();
    vectorcraft_brush::append(dst, &brushes);
    for Brush { name, .. } in &brushes {
        vectorcraft_brush::set_seed_name(dst, name, vectorcraft_brush::seed_name(src, name));
    }
    dst.add_set_densities(src.set_densities_in(brushes.iter().flat_map(Brush::art)));
    let named =
        |name: &String| CompositeFont::named(&src.composite_fonts, name).filter(|f| CompositeFont::named(&dst.composite_fonts, &f.name).is_none());
    let fonts: Vec<CompositeFont> = families.union(&dimension_families).filter_map(named).cloned().collect();
    if !fonts.is_empty() {
        dst.composite_fonts = dst.composite_fonts.iter().cloned().chain(fonts).collect::<Vec<_>>().into();
    }
}

/// A resource that art names.
enum ArtName<'a> {
    Image(&'a str),
    Symbol(&'a str),
    Pattern(&'a str),
    Brush(&'a str),
    GraphDesign(&'a str),
}

/// Calls `f` with the symbols, textures and brushes that `look` names. A stroke with a brush of a placed
/// file counts too, since it can draw with the document's brush of that name instead.
fn look_names(look: &vectorcraft_doc::Appearance, f: &mut dyn FnMut(ArtName<'_>)) {
    for symbol in vectorcraft_render::effects::appearance_graphic_symbols(look) {
        f(ArtName::Symbol(&symbol));
    }
    for key in look.material_texture_keys() {
        f(ArtName::Image(key));
    }
    for item in &look.items {
        if let AppearanceItem::Stroke(stroke) = item
            && let Some(brush) = &stroke.brush
        {
            f(ArtName::Brush(brush));
        }
    }
}

/// Calls `f` with the patterns that `paints` name.
fn pattern_names<'a>(paints: impl Iterator<Item = &'a Paint>, f: &mut dyn FnMut(ArtName<'_>)) {
    for paint in paints {
        if let Paint::Pattern { pattern, .. } = paint {
            f(ArtName::Pattern(pattern));
        }
    }
}

/// Calls `f` with the images, symbols, patterns, brushes and graph designs that `n` itself names, those
/// that [`refs`] visits.
fn node_names(n: &Node, f: &mut dyn FnMut(ArtName<'_>)) {
    use vectorcraft_doc::swatches::{graph_paints, node_paints, override_paints};

    look_names(&n.appearance, f);
    pattern_names(node_paints(n).chain(override_paints(n)).chain(graph_paints(n)), f);
    match &n.kind {
        NodeKind::Text(t) => {
            if let Some(path) = t.type_path_paint.as_deref() {
                look_names(path, f);
            }
            for inline in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                f(ArtName::Symbol(&inline.symbol));
            }
            for font in t.file_fonts.iter().flat_map(|fonts| &fonts.fonts) {
                f(ArtName::Image(&font.key));
            }
        }
        NodeKind::Image(im) => f(ArtName::Image(&im.key)),
        NodeKind::PlacedDocument(pl) => f(ArtName::Image(&pl.key)),
        NodeKind::SymbolInstance { symbol, .. } => f(ArtName::Symbol(symbol)),
        _ => {}
    }
    if let Some(graph) = &n.extras().graph {
        graph.design_names().for_each(|name| f(ArtName::GraphDesign(name)));
    }
    if let Some(shaper) = n.extras().shaper.as_deref() {
        for look in shaper.looks() {
            look_names(look, f);
            pattern_names(look.items.iter().map(AppearanceItem::paint), f);
        }
    }
    if let Some(cm) = n.extras().color_mask.as_deref() {
        f(ArtName::Image(&cm.key));
        f(ArtName::Image(&cm.from));
    }
}

/// The fills and strokes that the character styles of `d` set, and those its paragraph styles give their
/// characters.
fn text_style_paints(d: &Document) -> impl Iterator<Item = Paint> {
    let attrs = d.char_styles.iter().map(|s| &s.attrs).chain(d.para_styles.iter().map(|s| &s.char_attrs));
    let set = attrs.flat_map(|attrs| ["fill", "stroke"].into_iter().filter_map(move |key| attrs.get(key)));
    set.filter_map(|paint| serde_json::from_value::<Paint>(paint.clone()).ok())
}

/// The names that art gives for resources that its document does not have, by kind, with those of the
/// stored brushes that can't be read.
#[derive(Clone, Default)]
pub struct LackingNames {
    pub images: BTreeSet<String>,
    pub symbols: BTreeSet<String>,
    pub patterns: BTreeSet<String>,
    pub brushes: BTreeSet<String>,
    pub designs: BTreeSet<String>,
}

impl LackingNames {
    /// The names that the art, graphic styles, text styles and swatches of `d` and the art of its `brushes`
    /// give for resources that `d` does not have, and the names of its stored brushes that are not in
    /// `brushes`, as those that can't be read ([`vectorcraft_brush::stored_names`]). The tile that Cancel puts
    /// back in pattern editing counts as art of `d`.
    pub fn of(d: &Document, brushes: &[Brush]) -> Self {
        let held_symbols: HashSet<&str> = d.symbols.iter().map(|s| s.name.as_str()).collect();
        let held_patterns: HashSet<&str> = d.patterns.iter().map(|p| p.name.as_str()).collect();
        let held_brushes: HashSet<&str> = brushes.iter().map(|b| b.name.as_str()).collect();
        let held_designs: HashSet<&str> = d.graph_designs.iter().map(|g| g.name.as_str()).collect();
        let unread = vectorcraft_brush::stored_names(d).filter(|name| !held_brushes.contains(name));
        let mut lacking = Self { brushes: unread.map(str::to_owned).collect(), ..Self::default() };
        let mut note = |named: ArtName<'_>| {
            let (names, name, held) = match named {
                ArtName::Image(key) => (&mut lacking.images, key, d.images.contains_key(key)),
                ArtName::Symbol(name) => (&mut lacking.symbols, name, held_symbols.contains(name)),
                ArtName::Pattern(name) => (&mut lacking.patterns, name, held_patterns.contains(name)),
                ArtName::Brush(name) => (&mut lacking.brushes, name, held_brushes.contains(name)),
                ArtName::GraphDesign(name) => (&mut lacking.designs, name, held_designs.contains(name)),
            };
            if !held && !names.contains(name) {
                names.insert(name.to_owned());
            }
        };
        for style in d.graphic_styles.iter() {
            look_names(&style.appearance, &mut note);
            pattern_names(style.appearance.items.iter().map(AppearanceItem::paint), &mut note);
        }
        pattern_names(d.swatches_iter().map(|swatch| &swatch.paint), &mut note);
        let painted: Vec<Paint> = text_style_paints(d).collect();
        pattern_names(painted.iter(), &mut note);
        let mut seen = HashSet::new();
        let art = d.art_roots().map(|root| &**root).chain(brushes.iter().flat_map(Brush::art));
        art.for_each(|n| walk_with_masks_once(n, &mut seen, &mut |n| node_names(n, &mut note)));
        lacking
    }

    fn is_empty(&self) -> bool {
        let Self { images, symbols, patterns, brushes, designs } = self;
        [images, symbols, patterns, brushes, designs].into_iter().all(BTreeSet::is_empty)
    }

    /// Take in the names of `other`.
    pub fn add(&mut self, mut other: Self) {
        self.images.append(&mut other.images);
        self.symbols.append(&mut other.symbols);
        self.patterns.append(&mut other.patterns);
        self.brushes.append(&mut other.brushes);
        self.designs.append(&mut other.designs);
    }
}

/// The names that are not free for the definitions that come into a document, such as those of placed files,
/// because art gives them for resources that the document lacks, or because stored brushes that can't be read
/// have them. One value serves for files whose art goes into the document only once all of them have joined it
/// ([`adopt_among`]), and for the imports of one command. A copy shares the names until one of the two changes.
#[derive(Clone, Default)]
pub struct NamesInArt {
    /// Those that the art of the files and imports so far gives.
    of_files: Arc<LackingNames>,
    /// Those and the ones that the document's own art gives, once a definition needed them.
    all: OnceCell<Arc<LackingNames>>,
}

impl NamesInArt {
    /// All the names, those of document `d` with the brushes `library` included. They are looked up in `d`
    /// the first time only.
    fn in_document(&self, d: &Document, library: &[Brush]) -> &LackingNames {
        self.looked_up(|| LackingNames::of(d, library))
    }

    /// [`Self::in_document`] with the brushes that `d` stores, which are read only when the names are looked up.
    pub fn of_document(&self, d: &Document) -> &LackingNames {
        self.looked_up(|| LackingNames::of(d, &vectorcraft_brush::library(d)))
    }

    /// All the names, with those that `in_document` finds the first time.
    fn looked_up(&self, in_document: impl FnOnce() -> LackingNames) -> &LackingNames {
        self.all.get_or_init(|| {
            let mut all = in_document();
            all.add((*self.of_files).clone());
            Arc::new(all)
        })
    }

    /// Take in the names `lacking` that the art of one more file or import gives.
    pub fn add(&mut self, lacking: LackingNames) {
        if !lacking.is_empty() {
            let names = self.all.get_mut().unwrap_or(&mut self.of_files);
            Arc::make_mut(names).add(lacking);
        }
    }
}

/// Is `key` in `lacking`, and not one that `src` made from the bytes of its image? Such a key names the
/// same image in every document.
fn takes_image(lacking: &BTreeSet<String>, src: &Definitions<'_, ImageBlob>, key: &str) -> bool {
    lacking.contains(key) && src.get(key).is_none_or(|blob| blob.content_key() != key)
}

/// The names that `renames` gives those of the `used` resources that `src` does not define.
fn undefined<T>(used: &[String], src: &Definitions<'_, T>, renames: &Renames) -> BTreeSet<String> {
    let new = |name: &String| renames.get(name).and_then(|(new, _)| new.clone()).unwrap_or_else(|| name.clone());
    used.iter().filter(|name| !src.0.contains_key(name.as_str())).map(new).collect()
}

/// An error for `cmd` when `dst` has no room for the graph designs `new_designs` ([`copies`]) or one of them has
/// a name that is too long.
fn check_new_designs(dst: &Document, new_designs: &[(&str, &str)], cmd: &str) -> Result<()> {
    if !new_designs.is_empty() && dst.graph_designs.len() + new_designs.len() > GraphDesign::MAX {
        return Err(vectorcraft_engine_base::bad(cmd, format!("a document keeps at most {} graph designs", GraphDesign::MAX)));
    }
    // The graphs of a file can name any number of designs that it lacks, whose names are not free.
    if let Some((name, _)) = new_designs.iter().find(|(_, new)| new.chars().count() > GraphDesign::MAX_NAME) {
        let message = format!("no name of at most {} characters is free for the graph design {name:?}", GraphDesign::MAX_NAME);
        return Err(vectorcraft_engine_base::bad(cmd, message));
    }
    Ok(())
}

/// The art `art` of a definition of `src` as `reid` copies it with ids of `dst`, with the Symbol Set Densities
/// `src` records, which [`same_densities`] compares.
fn own_copy(dst: &mut Document, src: &Document, art: &Node, reid: impl FnOnce(&mut Document, &Node) -> Node) -> Arc<Node> {
    let copy = reid(dst, art);
    dst.carry_set_densities(art, &copy, &src.set_densities_in([art]));
    Arc::new(copy)
}

/// Adds the brushes `copied` ([`copies`]) of `brushes`, the library of `src`, to that of `dst`, the
/// references in their art changed by `rename`. The random variation of a brush starts from its name in
/// the file, whatever its name is here.
fn copy_brushes(
    dst: &mut Document,
    (src, brushes): (&Document, &[Brush]),
    copied: &[(&str, &str)],
    masks: &mut ChangedMasks,
    rename: &mut impl FnMut(Ref),
) {
    let mut added = vec![];
    for (old, new) in copied {
        if let Some(mut def) = brushes.iter().find(|b| b.name == *old).cloned() {
            def.name = (*new).to_string();
            for a in brush_art(&mut def) {
                refs(a, masks, rename);
            }
            // The ids in the art are those of `src`, which other sets of `dst` can have.
            let densities = src.set_densities_in(def.art());
            def.own_symbol_sets(dst, &densities);
            added.push(def);
        }
    }
    vectorcraft_brush::append(dst, &added);
    for (old, new) in copied {
        vectorcraft_brush::set_seed_name(dst, new, vectorcraft_brush::seed_name(src, old));
    }
}

/// Bring the resources `nodes` (art from `src`) use into `dst`, renaming on conflict, and point
/// `nodes` at the names they got. The perspective grid of `src` stays there, so `nodes` leave its
/// planes ([`leave_planes`]). Returns the renamed image and placed document keys and whether a blend
/// in a copied definition outside a dynamic symbol could not keep the random values of its keys.
pub fn adopt(dst: &mut Document, src: &Document, nodes: &mut [Node], cmd: &str) -> Result<(BTreeMap<String, String>, bool)> {
    adopt_among(dst, src, nodes, &mut NamesInArt::default(), cmd)
}

/// [`adopt`] for one of several files whose art is not in `dst` yet when the next one joins it. `in_art`
/// goes from one call to the next: the definitions of a file do not get the names that the art of those
/// before it gives for resources they lack.
pub fn adopt_among(
    dst: &mut Document,
    src: &Document,
    nodes: &mut [Node],
    in_art: &mut NamesInArt,
    cmd: &str,
) -> Result<(BTreeMap<String, String>, bool)> {
    let composites = !src.composite_fonts.is_empty() || !dst.composite_fonts.is_empty();
    let source_variants = VariantLookup::default();
    let (used, mut src_brushes, families, dimension_families) = collect_resources(src, nodes, composites, true, Some(&source_variants));
    // The source's type was measured without its composite fonts that fail their checks (the font
    // database does not lend them), so they don't come in.
    let fonts =
        src.composite_fonts.iter().filter(|font| families.contains(&font.name.to_lowercase()) && font.check().is_ok()).cloned().collect::<Vec<_>>();
    // A family the source does not define as a composite font, which the destination defines as
    // one, would draw in the destination's composite font after placement.
    let undefined_clash =
        families.iter().any(|family| CompositeFont::named(&fonts, family).is_none() && CompositeFont::named(&dst.composite_fonts, family).is_some());
    // All representability/validation errors precede incoming or destination mutation.
    let plan = if fonts.is_empty() && !undefined_clash { None } else { Some(plan_import(fonts, families, dimension_families, dst, cmd)?) };
    // An incoming raster plate can carry a swatch under an alias. Other conflicting swatches
    // leave their linked colors as unlinked colors.
    let RasterInks { swatches, images: renamed_images } = placed_raster_inks(dst, src, &used, cmd)?;
    let [src_images, dst_images] = [src, &*dst].map(|d| Definitions::new(d.images.iter().map(|(key, blob)| (key.as_str(), blob))));
    // A definition copied under a name that art of the document gives for one it lacks would show in
    // that art, so a copy avoids those names. They are looked up only when something is copied.
    let dst_brushes = vectorcraft_brush::library(dst);
    let known = &*in_art;
    let unmet = || known.in_document(dst, &dst_brushes);
    let mut images = names(listed(&used.images), &src_images, &dst_images, |key| takes_image(&unmet().images, &src_images, key), |a, b| a == b);
    name_lacking_images(&src_images, &dst_images, &mut images);
    reuse_image_copies(&src_images, &dst_images, &used.images, &mut images);
    images.retain(|key, _| used.original_images.contains(key) || !renamed_images.contains_key(key.as_str()));
    let rasters = map_renamed_raster_keys(dst, src, &renamed_images, &images, cmd)?;

    let staged;
    let mut aliased = false;
    let src = if let Some(plan) = &plan {
        (staged, aliased) = remap_composite_families(src, &used, &mut src_brushes, plan);
        &staged
    } else {
        src
    };

    // Symbol and pattern art copied in takes ids of `dst`, so their art is compared by what it
    // draws: placing the same file again shares what the first placement brought.
    let [src_symbols, dst_symbols] = [src, &*dst].map(|d| Definitions::new(d.symbols.iter().map(|s| (s.name.as_str(), s))));
    let destination_variants = VariantLookup::default();
    let mut symbols = names(
        listed(&used.symbols),
        &src_symbols,
        &dst_symbols,
        |name| unmet().symbols.contains(name),
        |a, b| {
            adopted_variant(dst, &destination_variants, a).as_deref() == used.variants.get(&b.name).map(Arc::as_ref)
                && same_symbol(dst, [dst, src], a, b)
                && SymbolOptions::of(dst, &a.name) == SymbolOptions::of(src, &b.name)
        },
    );
    let [src_patterns, dst_patterns] = [src, &*dst].map(|d| Definitions::new(d.patterns.iter().map(|p| (p.name.as_str(), p))));
    let mut patterns = names(
        listed(&used.patterns),
        &src_patterns,
        &dst_patterns,
        |name| unmet().patterns.contains(name),
        |a, b| same_pattern(dst, [dst, src], a, b),
    );
    // A brush whose art uses a resource that moves to another name isn't the document's brush of
    // that name, whatever it looks like.
    let moved = |map: &Renames, k: &str| map.get(k).is_some_and(|(new, _)| new.as_deref() != Some(k));
    let moves_art = |b: &Brush| {
        let (mut b, mut any) = (b.clone(), false);
        let mut masks = ChangedMasks::default();
        for a in brush_art(&mut b) {
            refs(a, &mut masks, &mut |r| {
                any |= match r {
                    Ref::Image(k, embedded) => moved(image_names(k, embedded, &images, &rasters), k),
                    Ref::Symbol(k) => moved(&symbols, k),
                    Ref::Pattern(k) => moved(&patterns, k),
                    Ref::Swatch(link) => link.as_deref().is_some_and(|k| moved(&swatches, k)),
                    // The loop below compares the brushes and graph designs that the art uses.
                    Ref::Brush(_) | Ref::GraphDesign(_) | Ref::LinkedPlate(_) => false,
                }
            });
        }
        any
    };
    let [src_named_brushes, dst_named_brushes] = [&src_brushes, &dst_brushes].map(|list| Definitions::new(list.iter().map(|b| (b.name.as_str(), b))));
    let mut brushes = names(
        listed(&used.brushes),
        &src_named_brushes,
        &dst_named_brushes,
        |name| unmet().brushes.contains(name),
        |a, b| same_brush_seed(dst, &a.name, src, &b.name, b) && same_brush(dst, [dst, src], a, b) && !moves_art(b),
    );
    // The document's graph designs are shared here, and the loop below copies those that draw
    // otherwise. A graph that names a design its file lacks draws without one: it lets go of the
    // name when the document has a design under it. A name that a graph of the document gives for a
    // design that the document lacks is not free: the graph would draw with the design copied in
    // under it. The loop copies such a design under a free name too.
    let [src_designs, dst_designs] = [src, &*dst].map(|d| Definitions::new(d.graph_designs.iter().map(|g| (g.name.as_str(), g))));
    let no_designs = BTreeSet::new();
    let lacking = if used.graph_designs.is_empty() { &no_designs } else { &unmet().designs };
    let mut designs = names(listed(&used.graph_designs), &src_designs, &dst_designs, |_| false, |_, _| true);
    designs.iter_mut().filter(|(name, _)| lacking.contains(name.as_str())).for_each(|(_, (_, copy))| *copy = false);
    let mut differing: BTreeSet<&String> = lacking.iter().collect();
    for name in listed(&used.graph_designs) {
        match (src_designs.get(name), dst_designs.get(name)) {
            (None, Some(_)) => {
                designs.insert(name.clone(), (None, false));
            }
            (Some(a), Some(b)) if !same_design(dst, [src, dst], a, b) => {
                differing.insert(name);
            }
            _ => {}
        }
    }
    // Likewise a symbol, pattern, brush or graph design whose art uses a resource that moves isn't
    // the document's of that name: it is copied under a free name, which can move what uses it in
    // turn.
    loop {
        let maps = [&images, &symbols, &patterns, &brushes, &swatches, &rasters, &designs];
        let shared = |map: &Renames| map.iter().filter(|(_, (_, copy))| !*copy).map(|(k, _)| k.clone()).collect::<Vec<_>>();
        let sym: Vec<String> = shared(&symbols)
            .into_iter()
            .filter(|n| {
                src.symbols.iter().any(|s| s.name == *n && uses_moved(&s.art, maps))
                    || used.variants.get(n).is_some_and(|v| variant_symbols(v).any(|name| moved(&symbols, name)))
            })
            .collect();
        let pat: Vec<String> =
            shared(&patterns).into_iter().filter(|n| src.pattern(n).is_some_and(|p| p.art.iter().any(|a| uses_moved(a, maps)))).collect();
        let bru: Vec<String> = shared(&brushes)
            .into_iter()
            .filter(|n| src_brushes.iter().find(|b| b.name == *n).is_some_and(|b| brush_art(&mut b.clone()).into_iter().any(|a| uses_moved(a, maps))))
            .collect();
        let des: Vec<String> = shared(&designs)
            .into_iter()
            .filter(|n| src_designs.get(n).is_some_and(|design| differing.contains(n) || uses_moved(&design.art, maps)))
            .collect();
        if sym.is_empty() && pat.is_empty() && bru.is_empty() && des.is_empty() {
            break;
        }
        unshare(&mut symbols, &sym, listed(&used.symbols), &dst_symbols, |name| unmet().symbols.contains(name), |name| name);
        unshare(&mut patterns, &pat, listed(&used.patterns), &dst_patterns, |name| unmet().patterns.contains(name), |name| name);
        unshare(&mut brushes, &bru, listed(&used.brushes), &dst_named_brushes, |name| unmet().brushes.contains(name), |name| name);
        unshare(&mut designs, &des, listed(&used.graph_designs).chain(lacking), &dst_designs, |_| false, GraphDesign::numbered_stem);
    }

    if aliased || !rasters.is_empty() || [&symbols, &patterns, &brushes, &designs].into_iter().flat_map(|map| map.values()).any(|(_, copy)| *copy) {
        reuse_remapped_resources(
            Placing { dst, src, brushes: &src_brushes, variants: &used.variants },
            &DocumentDefinitions { symbols: &dst_symbols, patterns: &dst_patterns, brushes: &dst_named_brushes, designs: &dst_designs },
            &used,
            [&images, &swatches, &rasters],
            [&mut symbols, &mut patterns, &mut brushes, &mut designs],
        );
    }
    let new_designs = copies(&designs);
    check_new_designs(dst, &new_designs, cmd)?;

    // Nothing below fails.
    let mut lacked = LackingNames {
        images: undefined(&used.images, &src_images, &images),
        symbols: undefined(&used.symbols, &src_symbols, &symbols),
        patterns: undefined(&used.patterns, &src_patterns, &patterns),
        brushes: undefined(&used.brushes, &src_named_brushes, &brushes),
        designs: undefined(&used.graph_designs, &src_designs, &designs),
    };
    // A graph lets go of a design that only the document has.
    lacked.designs.retain(|name| !dst_designs.0.contains_key(name.as_str()));
    in_art.add(lacked);
    if let Some(plan) = plan {
        let mut masks = ChangedMasks::default();
        for n in nodes.iter_mut() {
            each_mut_with(n, &mut masks, &mut |n| {
                node_families(n, &mut |family| {
                    plan.rename(family);
                });
            });
        }
        dst.composite_fonts = plan.combined.into();
    }
    let mut rename = |r: Ref| rename_ref(r, [&images, &symbols, &patterns, &brushes, &swatches, &rasters, &designs]);
    let mut masks = ChangedMasks::default();
    for n in nodes.iter_mut() {
        refs(n, &mut masks, &mut rename);
    }
    dst.images.extend(copies(&images).into_iter().filter_map(|(old, new)| src.images.get(old).map(|blob| (new.to_string(), blob.clone()))));
    dst.images.extend(copies(&rasters).into_iter().map(|(old, new)| (new.to_string(), renamed_images[old].clone())));
    for (old, (new, copy)) in &images {
        if !*copy && let (Some(blob), Some(target)) = (src.images.get(old), new.as_ref().and_then(|key| dst.images.get_mut(key))) {
            share_file_font(target, blob);
        }
    }
    let mut remaining = vectorcraft_doc::live::max_generated();
    let mut random_blend_refused = false;
    let new_symbols = copies(&symbols);
    for &(old, new) in &new_symbols {
        if let Some(mut def) = src.symbols.iter().find(|s| s.name == old).cloned() {
            def.name = new.to_string();
            refs(Arc::make_mut(&mut def.art), &mut masks, &mut rename);
            // The art takes ids of `dst`: those of `src` may name objects of `dst` already.
            random_blend_refused |= super::settle_symbol(&mut def, &mut remaining);
            plain_transforms(Arc::make_mut(&mut def.art));
            def.art = own_copy(dst, src, &def.art, Document::reid_stored);
            dst.symbols.push(def);
            SymbolOptions::of(src, old).give(dst, new);
        }
    }
    // Validate links after all copied definitions are in place. If a fit or a remapping cannot
    // represent the original swap, the destination still has the exact art that was placed.
    let mut destination_variants = VariantLookup::default();
    for (old, new) in new_symbols {
        if let Some(variant) = used.variants.get(old).and_then(|v| remap_variant(v, &symbols))
            && let Some(symbol) = destination_variants.symbol(dst, new)
            && variant_rebuilds_symbol(dst, &destination_variants, symbol, &variant)
        {
            destination_variants.set(dst, new, Some(&variant));
        }
    }
    for (old, new) in copies(&patterns) {
        if let Some(mut def) = src.pattern(old).cloned() {
            def.name = new.to_string();
            for a in &mut def.art {
                refs(Arc::make_mut(a), &mut masks, &mut rename);
            }
            random_blend_refused |= super::settle_random_parts(&mut def.art, &mut remaining);
            let copies = dst.reid_stored_parts(&def.art);
            for (art, copy) in def.art.iter().zip(&copies) {
                dst.carry_set_densities(art, copy, &src.set_densities_in([&**art]));
            }
            def.art = copies.into_iter().map(Arc::new).collect();
            dst.patterns.push(def);
        }
    }
    for (old, new) in new_designs {
        if let Some(mut def) = src.graph_designs.iter().find(|g| g.name == old).cloned() {
            def.name = new.to_string();
            refs(Arc::make_mut(&mut def.art), &mut masks, &mut rename);
            random_blend_refused |= super::settle_random_parts(std::slice::from_mut(&mut def.art), &mut remaining);
            // A graph starts the first paragraph of the type in a design's art ([`same_design`]).
            def.art = own_copy(dst, src, &def.art, Document::reid_with_connectors);
            dst.graph_designs.push(def);
        }
    }
    copy_brushes(dst, (src, &src_brushes), &copies(&brushes), &mut masks, &mut rename);
    for (old, new) in copies(&swatches) {
        if let Some(mut w) = src.swatch(old).cloned() {
            w.name = new.to_string();
            paint_refs(&mut w.paint, &mut rename);
            add_swatch(dst, src, old, w);
        }
    }
    share_sources(dst, src, &swatches);
    leave_planes(nodes);
    let renamed = images.iter().filter_map(|(old, (new, _))| new.as_ref().filter(|new| *new != old).map(|new| (old.clone(), new.clone()))).collect();
    Ok((renamed, random_blend_refused))
}

/// A brush of a placed file: the key of the file ([`StrokeLayer::brush_placement`]) and the name the
/// brush has there.
type PlacedBrush = (Arc<str>, String);

/// The brush of a placed file that `st` names, unless `dst` has that file mounted as well: its strokes
/// find the brush there.
fn placed_brush(dst: &Document, st: &StrokeLayer) -> Option<PlacedBrush> {
    let key = st.brush_placement.as_ref().filter(|key| !dst.prepared_placement(key))?;
    Some((key.clone(), st.brush.clone()?))
}

/// Point the strokes of `root` that name a brush of a placed file ([`placed_brush`]) at that brush under
/// a name of its own, as the file's other resources have ([`RESOURCE_PREFIX`]). `found` gets each one, and `masks`
/// is for all the trees of one pass.
fn point_at_placed_brushes(dst: &Document, root: &mut Node, masks: &mut ChangedMasks, found: &mut BTreeMap<String, PlacedBrush>) {
    each_mut_with(root, masks, &mut |n| {
        for st in strokes_mut(n) {
            if let Some((key, name)) = placed_brush(dst, st) {
                let mounted = format!("{RESOURCE_PREFIX}{key}/{name}");
                (st.brush, st.brush_placement, st.brush_space) = (Some(mounted.clone()), None, None);
                found.entry(mounted).or_insert((key, name));
            }
        }
    });
}

/// Does a stroke in `root` name a brush of a placed file ([`placed_brush`])?
fn uses_placed_brush(dst: &Document, root: &Node) -> bool {
    let mut uses = false;
    walk_with_masks_once(root, &mut HashSet::new(), &mut |n| uses |= brushed_strokes(n).any(|st| placed_brush(dst, st).is_some()));
    uses
}

/// Bring the brushes of placed files that `nodes` use, also through symbols, patterns and other
/// brushes, into the library of `src` under names of their own, and point their strokes at them. →
/// those names, each with the name the brush has in its file.
fn mount_placed_brushes(dst: &Document, src: &mut Document, nodes: &mut [Node]) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut masks = ChangedMasks::default();
    for n in nodes.iter_mut().filter(|n| uses_placed_brush(dst, n)) {
        point_at_placed_brushes(dst, n, &mut masks, &mut found);
    }
    let patterns = src.patterns.iter_mut().flat_map(|p| p.art.iter_mut());
    for art in src.symbols.iter_mut().map(|s| &mut s.art).chain(patterns) {
        if uses_placed_brush(dst, art) {
            point_at_placed_brushes(dst, Arc::make_mut(art), &mut masks, &mut found);
        }
    }
    let (mut mounted, mut seeds) = (BTreeSet::new(), vec![]);
    // Each pass finds the brushes that the art of those the pass before it added uses.
    while found.len() > mounted.len() {
        let mut added = vec![];
        for name in collect_resources(src, nodes, false, false, None).0.brushes {
            let Some((key, own)) = found.get(&name).cloned() else { continue };
            if !mounted.insert(name.clone()) {
                continue;
            }
            // A brush that its file does not have gets no definition.
            let Some(mut brush) = vectorcraft_brush::mounted_brush(src, &key, &own) else { continue };
            let seed = src.placed_brush_owner(&key).map_or_else(|| own.clone(), |file| vectorcraft_brush::seed_name(&file, &own).to_owned());
            seeds.push((name.clone(), seed));
            brush.name = name;
            brush_art(&mut brush).into_iter().for_each(|n| point_at_placed_brushes(dst, n, &mut masks, &mut found));
            added.push(brush);
        }
        if added.is_empty() {
            break;
        }
        vectorcraft_brush::append(src, &added);
    }
    for (name, seed) in seeds {
        vectorcraft_brush::set_seed_name(src, &name, &seed);
    }
    found.into_iter().map(|(mounted, (_, own))| (mounted, own)).collect()
}

/// `nodes`, and the resources they use, use symbols, patterns, images, brushes and swatches that `src`,
/// a copy of `dst`, has from its placed files under names of their own ([`RESOURCE_PREFIX`]), the
/// brushes in the libraries of those files. Point them at copies in `src` that have the names they have
/// in their files, for [`adopt`] to bring in as Object › Expand does. Where `nodes` also use another
/// resource of that name, a copy takes a free variant, and a color keeps its look without the link to
/// its swatch. A name that its file has no resource for becomes one that `src` has none for either, so
/// the art goes on showing nothing for it. A copy replaces a definition of `src` that `nodes` do not
/// use, so `src` serves only to adopt `nodes` from then on. The sources of Template Repeaters get the
/// names that [`adopt`] compares the resources of `dst` with ([`super::symbols::name_changed_sources`]).
pub fn take_file_names(dst: &Document, src: &mut Document, nodes: &mut [Node]) {
    let placed_brushes = mount_placed_brushes(dst, src, nodes);
    super::symbols::name_changed_sources(src, nodes);
    let (used, mut library, ..) = collect_resources(src, nodes, false, false, None);
    let of_file = |name: &str, held: bool| if held { None } else { name_in_file(name).map(str::to_owned) };
    // An image under a key made from its bytes is the one that a file lacking it names by that key.
    let holds_image = |k: &str| src.images.get(k).is_some_and(|blob| k.starts_with(RESOURCE_PREFIX) || blob.content_key() != k);
    let images = file_names(&used.images, |k| of_file(k, dst.images.contains_key(k)), holds_image, |a, b| src.images.get(a) == src.images.get(b));
    let symbol = |name: &str| src.symbols.iter().find(|s| s.name == name);
    let symbols = file_names(
        &used.symbols,
        |k| of_file(k, dst.symbols.iter().any(|s| s.name == k)),
        |k| symbol(k).is_some(),
        |a, b| {
            symbol(a).zip(symbol(b)).is_some_and(|(x, y)| {
                let named = Symbol { name: y.name.clone(), ..x.clone() };
                same_symbol(dst, [src, src], &named, y) && SymbolOptions::of(src, a) == SymbolOptions::of(src, b)
            })
        },
    );
    let patterns = file_names(
        &used.patterns,
        |k| of_file(k, dst.pattern(k).is_some()),
        |k| src.pattern(k).is_some(),
        |a, b| {
            let named = |x: &PatternDef, y: &PatternDef| PatternDef { name: y.name.clone(), ..x.clone() };
            src.pattern(a).zip(src.pattern(b)).is_some_and(|(x, y)| same_pattern(dst, [src, src], &named(x, y), y))
        },
    );
    let brush = |name: &str| library.iter().find(|b| b.name == name);
    let brushes = file_names(
        &used.brushes,
        |k| placed_brushes.get(k).cloned(),
        |k| brush(k).is_some(),
        |a, b| {
            brush(a).zip(brush(b)).is_some_and(|(x, y)| {
                same_brush_seed(src, a, src, b, x) && same_brush(dst, [src, src], &Brush { name: y.name.clone(), ..x.clone() }, y)
            })
        },
    );
    let private = src.private_placed_swatches();
    let mut swatches = file_names(
        &used.swatches,
        |k| private.get(k).map(|w| w.name.clone()),
        |k| src.swatch(k).is_some(),
        |a, b| src.swatch(a).zip(src.swatch(b)).is_some_and(|(x, y)| Swatch { name: y.name.clone(), ..x.clone() } == *y),
    );
    for (mounted, name) in &mut swatches {
        if name.0.as_deref() != private.get(mounted).map(|w| w.name.as_str()) {
            *name = (None, false);
        }
    }

    let none = Renames::new();
    let mut rename = |r: Ref| rename_ref(r, [&images, &symbols, &patterns, &brushes, &swatches, &none, &none]);
    let mut masks = ChangedMasks::default();
    for n in nodes {
        refs(n, &mut masks, &mut rename);
    }
    let (mut new_symbols, mut new_options) = (vec![], vec![]);
    for (old, new) in copies(&symbols) {
        let Some(mut def) = symbol(old).cloned() else { continue };
        def.name = new.to_owned();
        refs(Arc::make_mut(&mut def.art), &mut masks, &mut rename);
        new_symbols.push(def);
        new_options.push((new, SymbolOptions::of(src, old)));
    }
    let mut new_patterns = vec![];
    for (old, new) in copies(&patterns) {
        let Some(mut def) = src.pattern(old).cloned() else { continue };
        def.name = new.to_owned();
        for art in &mut def.art {
            refs(Arc::make_mut(art), &mut masks, &mut rename);
        }
        new_patterns.push(def);
    }
    let mut new_brushes = vec![];
    for (old, new) in copies(&brushes) {
        let Some(mut def) = brush(old).cloned() else { continue };
        def.name = new.to_owned();
        brush_art(&mut def).into_iter().for_each(|art| refs(art, &mut masks, &mut rename));
        new_brushes.push(def);
    }
    let mut new_swatches = vec![];
    for (old, new) in copies(&swatches) {
        let Some(mut def) = src.swatch(old).cloned() else { continue };
        def.name = new.to_owned();
        paint_refs(&mut def.paint, &mut rename);
        new_swatches.push(def);
    }
    let new_images: Vec<_> = copies(&images).into_iter().filter_map(|(old, new)| Some((new.to_owned(), src.images.get(old)?.clone()))).collect();

    src.images.extend(new_images);
    let added = replace_named(src.symbols.iter_mut(), new_symbols, |s| &s.name);
    src.symbols.extend(added);
    for (name, options) in new_options {
        options.give(src, name);
    }
    let added = replace_named(src.patterns.iter_mut(), new_patterns, |p| &p.name);
    src.patterns.extend(added);
    if !new_brushes.is_empty() {
        let added = replace_named(library.iter_mut(), new_brushes, |b| &b.name);
        library.extend(added);
        vectorcraft_brush::store(src, &library);
        let seeds: Vec<_> = copies(&brushes).into_iter().map(|(old, new)| (new, vectorcraft_brush::seed_name(src, old).to_owned())).collect();
        for (new, seed) in seeds {
            vectorcraft_brush::set_seed_name(src, new, &seed);
        }
    }
    if !new_swatches.is_empty() {
        let added = replace_named(src.swatches_iter_mut(), new_swatches, |w| &w.name);
        src.swatches.extend(added);
    }
}

/// Put each of the `new` definitions in the place of the first one of `held` that has its name. →
/// those whose name `held` does not have, in order, for the caller to add. Of several `new` ones with
/// one name, the last counts, in the place of the first.
fn replace_named<'a, T: 'a>(held: impl Iterator<Item = &'a mut T>, new: Vec<T>, name: impl Fn(&T) -> &str) -> Vec<T> {
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut defs: Vec<Option<T>> = vec![];
    for def in new {
        match places.entry(name(&def).to_owned()) {
            Entry::Occupied(at) => defs[*at.get()] = Some(def),
            Entry::Vacant(at) => {
                at.insert(defs.len());
                defs.push(Some(def));
            }
        }
    }
    if places.is_empty() {
        return vec![];
    }
    for old in held {
        if let Some(def) = places.remove(name(old)).and_then(|at| defs[at].take()) {
            *old = def;
            if places.is_empty() {
                break;
            }
        }
    }
    defs.into_iter().flatten().collect()
}

/// What each of the `used` resources from a placed file is called once it has the name it has in its
/// file (`in_file`; `None` for the document's own): that name, or a free variant where another used
/// resource that is not the `same` has it. Each is copied under its new name. A resource that the file
/// lacks shows nothing: its name becomes one that nothing `holds`.
fn file_names(used: &[String], in_file: impl Fn(&str) -> Option<String>, holds: impl Fn(&str) -> bool, same: impl Fn(&str, &str) -> bool) -> Renames {
    let mut out = Renames::new();
    // The names in use, each with the resource that has it.
    let mut taken: BTreeMap<String, &str> = used.iter().filter(|name| in_file(name).is_none()).map(|name| (name.clone(), name.as_str())).collect();
    for name in used {
        let Some(base) = in_file(name) else { continue };
        let lacking = !holds(name);
        // Two resources that are both lacking can have one name.
        let differs = |held: &str| if lacking { holds(held) } else { !same(held, name) };
        let new = unique_name(&base, |c| (lacking && holds(c)) || taken.get(c).is_some_and(|held| differs(held)));
        taken.entry(new.clone()).or_insert(name);
        out.insert(name.clone(), (Some(new), true));
    }
    out
}

/// The name in its file of the resource `mounted` of a placed document ([`RESOURCE_PREFIX`]), the
/// file placed in others as well.
fn name_in_file(mounted: &str) -> Option<&str> {
    let (mut rest, mut files) = (mounted, 0);
    while let Some(inner) = rest.strip_prefix(RESOURCE_PREFIX) {
        (rest, files) = (inner, files + 1);
    }
    for _ in 0..files {
        rest = rest.split_once('/')?.1;
    }
    (files > 0 && !rest.is_empty()).then_some(rest)
}

/// Take `nodes`, and all they hold, off the perspective planes of the document they come from, as
/// Release with Perspective does.
pub fn leave_planes(nodes: &mut [Node]) {
    let mut masks = ChangedMasks::default();
    for n in nodes {
        each_mut_with(n, &mut masks, &mut |n| {
            if attachment(n).is_some() {
                release(n);
            }
        });
    }
}

#[cfg(test)]
mod linked_swatch_tests {
    use super::*;
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Gradient, GradientPaint};
    use vectorcraft_doc::{Appearance, NodeId, pattern::pattern_paint};

    const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };

    fn linked(name: &str) -> Paint {
        Paint::Solid { color: RED, swatch: Some(name.into()), tint: 1.0 }
    }

    /// Gradient swatch `name`, whose first stop links to `base`.
    fn gradient(name: &str, base: &str) -> Paint {
        let mut paint = GradientPaint::new(Gradient::default());
        paint.gradient.stops[0].set_color(RED, Some((base.into(), 1.0)));
        paint.swatch = Some(name.into());
        Paint::Gradient(Box::new(paint))
    }

    fn filled(id: u64, fill: Paint) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(fill, Paint::None, 0.0))
    }

    fn fill(n: &Node) -> &Paint {
        &n.appearance.fill().unwrap().paint
    }

    /// A document with global swatches of `paints`.
    fn holding(paints: &[(&str, Paint)]) -> Document {
        let mut d = Document::new(10.0, 10.0);
        d.swatches.extend(paints.iter().map(|(name, paint)| Swatch { name: (*name).into(), paint: paint.clone(), global: true, spot: false }));
        d
    }

    /// A file with a tint and a gradient linked to its red `Ink`, and a gradient linked to the tint.
    fn file() -> Document {
        holding(&[("Ink", Paint::solid(RED)), ("Tint", linked("Ink")), ("Fade", gradient("Fade", "Ink")), ("Blend", gradient("Blend", "Tint"))])
    }

    /// A spot ink whose tints are mixed from an RGB color comes in with that color, placed or copied
    /// from an expanded copy of the document.
    #[test]
    fn an_ink_comes_in_with_the_rgb_color_of_its_tints() {
        let (ink, rgb) = (Color::cmyk(0.85, 0.55, 0.0, 0.0), Color::rgb(0.08, 0.43, 0.82));
        let blank = || Document::new_with_mode(10.0, 10.0, vectorcraft_doc::ColorMode::Cmyk);
        let mut file = blank();
        file.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
        assert!(file.set_tint_source("Ink", rgb));
        let art = filled(1, file.tint_paint("Ink", 1.0).unwrap());
        let (mut placed, mut copied) = (blank(), blank());
        adopt(&mut placed, &file, &mut [art.clone()], "file.place").unwrap();
        copy_added(&mut copied, &file, &mut art.clone());
        for (d, what) in [(placed, "placed"), (copied, "copied")] {
            assert_eq!(d.tint_paint("Ink", 0.5).and_then(|p| p.color()), Some(rgb.tinted(0.5)), "{what}");
        }
    }

    /// The symbol sets in the symbol, pattern, graph design and brush copied from an expanded copy of the
    /// document have the densities recorded there. The set of an object on a layer there leaves its own behind.
    #[test]
    fn copied_definitions_bring_the_densities_of_their_sets() {
        let set = |id: u64| {
            let mut set = Node::group(NodeId(id), vec![Arc::new(filled(id + 1, Paint::solid(RED)))]);
            set.name = Some(vectorcraft_doc::SYMBOL_SET.into());
            set
        };
        let mut from = holding(&[]);
        from.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(set(900)) });
        from.patterns.push(PatternDef::new("Tile", vec![Arc::new(set(910))]));
        from.graph_designs.push(GraphDesign { name: "Bar".into(), art: Arc::new(set(920)) });
        let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art: set(930), ..Default::default() });
        vectorcraft_brush::store(&mut from, &[Brush { name: "Nib".into(), kind }]);
        let layer = from.layers[0].id;
        from.insert(Some(layer), 0, set(940)).unwrap();
        from.raise_next_id(1000);
        let densities = serde_json::json!({"900": 2.0, "910": 3.0, "920": 4.0, "930": 6.0, "940": 7.0});
        from.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), densities);

        let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
        let mut painted = filled(2, pattern_paint("Tile"));
        painted.appearance.set_stroke(Paint::solid(RED));
        painted.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
        let mut graph = Node::group(NodeId(3), vec![]);
        graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: vec![Some("Bar".into())], ..Default::default() }));
        let mut art = Node::group(NodeId(4), [instance, painted, graph].map(Arc::new).to_vec());
        let mut d = holding(&[]);
        copy_added(&mut d, &from, &mut art);
        assert_eq!((d.symbols.len(), d.patterns.len(), d.graph_designs.len()), (1, 1, 1));
        assert_eq!(d.unknown[Document::SYMBOL_SET_DENSITY_KEY], serde_json::json!({"900": 2.0, "910": 3.0, "920": 4.0, "930": 6.0}));
    }

    /// The symbol and the pattern that come in keep a paragraph that goes on from another frame, a graph design
    /// starts it, and the symbol sets of all three keep their densities. Placing the file again adds none.
    #[test]
    fn placed_definitions_keep_continued_paragraphs_and_densities() {
        let set = |id: u64| {
            let mut frame = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Rest", vectorcraft_doc::CharStyle::default());
            frame.first_para_continues = true;
            let mut set = Node::group(NodeId(id), vec![Arc::new(Node::new(NodeId(id + 1), NodeKind::Text(Box::new(frame))))]);
            set.name = Some(vectorcraft_doc::SYMBOL_SET.into());
            set
        };
        let mut file = holding(&[]);
        file.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(set(900)) });
        file.patterns.push(PatternDef::new("Tile", vec![Arc::new(set(910))]));
        file.graph_designs.push(GraphDesign { name: "Bar".into(), art: Arc::new(set(920)) });
        file.raise_next_id(1000);
        file.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"900": 2.0, "910": 3.0, "920": 4.0}));

        let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
        let mut graph = Node::group(NodeId(3), vec![]);
        graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: vec![Some("Bar".into())], ..Default::default() }));
        let art = Node::group(NodeId(4), [instance, filled(2, pattern_paint("Tile")), graph].map(Arc::new).to_vec());
        let mut d = holding(&[]);
        for _ in 0..2 {
            adopt(&mut d, &file, &mut [art.clone()], "file.place").unwrap();
            assert_eq!((d.symbols.len(), d.patterns.len(), d.graph_designs.len()), (1, 1, 1));
        }
        let state = |art: &Node| {
            let NodeKind::Text(t) = &art.children().unwrap()[0].kind else { panic!("type") };
            (t.first_para_continues, d.set_densities_in([art]).get(&art.id).and_then(serde_json::Value::as_f64))
        };
        let states = [&d.symbols[0].art, &d.patterns[0].art[0], &d.graph_designs[0].art].map(|art| state(art));
        assert_eq!(states, [(true, Some(2.0)), (true, Some(3.0)), (false, Some(4.0))]);
    }

    /// A symbol, pattern, graph design and brush of the document that have the art of the file's but sets of
    /// another density are not used for them. The file's come in beside them, once.
    #[test]
    fn definitions_whose_sets_have_another_density_are_not_shared() {
        let set = |id: u64| {
            let mut set = Node::group(NodeId(id), vec![Arc::new(filled(id + 1, Paint::solid(RED)))]);
            set.name = Some(vectorcraft_doc::SYMBOL_SET.into());
            set
        };
        let mut file = holding(&[]);
        file.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(set(900)) });
        file.patterns.push(PatternDef::new("Tile", vec![Arc::new(set(910))]));
        file.graph_designs.push(GraphDesign { name: "Bar".into(), art: Arc::new(set(920)) });
        let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art: set(930), ..Default::default() });
        vectorcraft_brush::store(&mut file, &[Brush { name: "Nib".into(), kind }]);
        file.raise_next_id(1000);
        file.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"900": 2.0, "910": 2.0, "920": 2.0, "930": 2.0}));

        let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
        let mut painted = filled(2, pattern_paint("Tile"));
        painted.appearance.set_stroke(Paint::solid(RED));
        painted.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
        let mut graph = Node::group(NodeId(3), vec![]);
        graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: vec![Some("Bar".into())], ..Default::default() }));
        let art = Node::group(NodeId(4), [instance, painted, graph].map(Arc::new).to_vec());
        let place = |d: &mut Document| {
            adopt(d, &file, &mut [art.clone()], "file.place").unwrap();
            let brushes = vectorcraft_brush::library(d).iter().filter(|b| b.name.starts_with("Nib")).count();
            [d.symbols.len(), d.patterns.len(), d.graph_designs.len(), brushes]
        };
        let mut d = holding(&[]);
        assert_eq!([place(&mut d), place(&mut d)], [[1; 4]; 2]);
        let record = d.unknown.get_mut(Document::SYMBOL_SET_DENSITY_KEY).and_then(serde_json::Value::as_object_mut).unwrap();
        assert_eq!(record.len(), 4);
        record.values_mut().for_each(|density| *density = serde_json::json!(9.0));
        assert_eq!([place(&mut d), place(&mut d)], [[2; 4]; 2]);
    }

    /// An ink that the document holds in the same CMYK color takes the RGB color of the file's, unless it
    /// has one of its own.
    #[test]
    fn a_shared_ink_takes_the_rgb_color_of_its_tints() {
        let (ink, rgb, own) = (Color::cmyk(0.85, 0.55, 0.0, 0.0), Color::rgb(0.08, 0.43, 0.82), Color::rgb(0.2, 0.4, 0.7));
        let holding = |source: Option<Color>| {
            let mut d = Document::new_with_mode(10.0, 10.0, vectorcraft_doc::ColorMode::Cmyk);
            d.swatches.push(Swatch { name: "Quay Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
            assert!(source.is_none_or(|rgb| d.set_tint_source("Quay Ink", rgb)));
            d
        };
        let file = holding(Some(rgb));
        let art = filled(1, file.tint_paint("Quay Ink", 1.0).unwrap());
        for (source, want) in [(None, rgb), (Some(own), own)] {
            let mut placed = holding(source);
            adopt(&mut placed, &file, &mut [art.clone()], "file.place").unwrap();
            assert_eq!(placed.swatches_iter().filter(|w| w.name.starts_with("Quay Ink")).count(), 1, "with {source:?}");
            assert_eq!(placed.tint_paint("Quay Ink", 0.5).and_then(|p| p.color()), Some(want.tinted(0.5)), "with {source:?}");
        }
    }

    /// A pattern and a brush whose art links to a swatch that the document defines differently, or
    /// to one that comes in without its base, join once: placing the file again uses them, also
    /// when the document has others of their names.
    #[test]
    fn placing_again_adds_no_copy_of_a_pattern_or_brush_whose_art_lost_a_link() {
        let resources = |d: &mut Document, art: Node| {
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(art.clone())]));
            let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() });
            vectorcraft_brush::store(d, &[Brush { name: "Nib".into(), kind }]);
        };
        for (case, paint) in [("solid", linked("Ink")), ("tint", linked("Tint")), ("gradient", gradient("Fade", "Ink"))] {
            let mut source = file();
            resources(&mut source, filled(900, paint));
            for (held, tile, nib) in [(false, "Tile", "Nib"), (true, "Tile 2", "Nib 2")] {
                let mut target = holding(&[("Ink", Paint::solid(Color::BLACK))]);
                vectorcraft_brush::store(&mut target, &[]);
                if held {
                    resources(&mut target, filled(900, Paint::solid(Color::BLACK)));
                }
                for time in 1..=3 {
                    // Each is placed on its own, so that neither makes the other share its copy.
                    let mut tiled = [filled(1, pattern_paint("Tile"))];
                    adopt(&mut target, &source, &mut tiled, "file.place").unwrap();
                    assert_eq!(fill(&tiled[0]), &pattern_paint(tile), "{case}, time {time}");
                    let mut brushed = [filled(2, Paint::None)];
                    brushed[0].appearance.set_stroke(Paint::solid(RED));
                    brushed[0].appearance.stroke_mut().unwrap().brush = Some("Nib".into());
                    adopt(&mut target, &source, &mut brushed, "file.place").unwrap();
                    assert_eq!(brushed[0].appearance.stroke().unwrap().brush.as_deref(), Some(nib), "{case}, time {time}");
                    let want = if held { 2 } else { 1 };
                    assert_eq!((target.patterns.len(), vectorcraft_brush::library(&target).len()), (want, want), "{case}, time {time}");
                }
            }
        }
    }

    /// A brush of the document is not used for the file's when only the ids in their art differ and a random
    /// Transform effect, on an object or on the keys of a blend, takes other values by them. The file's comes in
    /// beside it, once.
    #[test]
    fn a_brush_whose_ids_give_other_random_values_is_not_shared() {
        use vectorcraft_doc::BlendSpec;

        let moving = |id: u64| {
            let mut n = filled(id, Paint::solid(RED));
            n.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveH": 30, "random": true}),
                visible: true,
            });
            n
        };
        let blend = |id: u64| {
            let keys = [id + 1, id + 2].map(|id| Arc::new(moving(id))).to_vec();
            Node::new(NodeId(id), NodeKind::Blend { children: keys, spec: Box::new(BlendSpec::default()) })
        };
        let with_brush = |art: Node| {
            let mut d = holding(&[]);
            d.raise_next_id(1000);
            let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() });
            vectorcraft_brush::store(&mut d, &[Brush { name: "Nib".into(), kind }]);
            d
        };
        let place = |d: &mut Document, file: &Document| {
            let mut brushed = [filled(2, Paint::None)];
            brushed[0].appearance.set_stroke(Paint::solid(RED));
            brushed[0].appearance.stroke_mut().unwrap().brush = Some("Nib".into());
            adopt(d, file, &mut brushed, "file.place").unwrap();
            brushed[0].appearance.stroke().unwrap().brush.clone().unwrap()
        };
        for (case, [ours, theirs]) in [("object", [500, 900].map(moving)), ("blend", [500, 900].map(blend))] {
            let mut d = with_brush(ours.clone());
            assert_eq!(place(&mut d, &with_brush(ours)), "Nib", "{case}");
            let file = with_brush(theirs);
            assert_eq!([place(&mut d, &file), place(&mut d, &file)], ["Nib 2", "Nib 2"], "{case}");
        }
        // The path of an Objects on Path group in a key has no random value, so its id does not count.
        let on_path = |path: u64| {
            use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath};
            let member = moving(702);
            let record = ObjectsOnPath::new(NodeId(path), &[&member], CENTER, 0.0);
            let mut key = Node::group(NodeId(701), vec![Arc::new(filled(path, Paint::None)), Arc::new(member)]);
            key.extras_mut().objects_on_path = Some(Box::new(record));
            Node::new(NodeId(700), NodeKind::Blend { children: vec![Arc::new(key), Arc::new(moving(703))], spec: Box::default() })
        };
        for path in [500, 900] {
            let mut d = with_brush(on_path(500));
            assert_eq!(place(&mut d, &with_brush(on_path(path))), "Nib", "path {path}");
        }
    }

    /// Placed objects that share an opacity mask go on sharing it with the links that placing it changes, and a
    /// pattern whose objects share one joins once.
    #[test]
    fn placed_objects_go_on_sharing_an_opacity_mask() {
        let mut source = file();
        let mask = vectorcraft_doc::OpacityMask::new(filled(900, linked("Ink")), true);
        let masked = |id, fill| filled(id, fill).with_mask(Some(Box::new(mask.clone())));
        source.patterns.push(PatternDef::new("Tile", [901, 902].map(|id| Arc::new(masked(id, Paint::None))).to_vec()));
        let mut target = holding(&[("Ink", Paint::solid(Color::BLACK))]);
        for time in 1..=2 {
            let mut placed = [1, 2].map(|id| masked(id, pattern_paint("Tile")));
            adopt(&mut target, &source, &mut placed, "file.place").unwrap();
            assert_eq!(fill(&placed[0]), &pattern_paint("Tile"), "time {time}");
            let [first, second] = placed.map(|n| Arc::clone(&n.extras().mask.as_deref().unwrap().art));
            assert!(Arc::ptr_eq(&first, &second), "time {time}");
            assert_eq!(fill(&first), &Paint::solid(RED), "time {time}");
            assert_eq!(target.patterns.iter().filter(|p| p.name.starts_with("Tile")).count(), 1, "time {time}");
        }
    }

    /// A graph design whose objects share an opacity mask is the one whose objects each have their own copy of it,
    /// and not one with another mask.
    #[test]
    fn a_graph_design_matches_whichever_objects_share_a_mask() {
        let document = holding(&[]);
        let mask = |fill| vectorcraft_doc::OpacityMask::new(filled(900, fill), true);
        let design = |masks: [vectorcraft_doc::OpacityMask; 2]| {
            let objects = masks.into_iter().zip(901..).map(|(mask, id)| Arc::new(filled(id, Paint::None).with_mask(Some(Box::new(mask)))));
            GraphDesign { name: "Bar".into(), art: Arc::new(Node::group(NodeId(910), objects.collect())) }
        };
        let red = mask(linked("Ink"));
        let shared = design([red.clone(), red.clone()]);
        let apart = design([red.clone(), mask(linked("Ink"))]);
        let other = design([red, mask(Paint::solid(Color::BLACK))]);
        assert_eq!([&apart, &other].map(|design| same_design(&document, [&document; 2], &shared, design)), [true, false]);
    }

    /// A swatch that links to one the document defines differently comes in without that link. Art
    /// placed again keeps its link to the swatch.
    #[test]
    fn placing_again_shares_swatches_that_came_in_without_their_base() {
        let source = file();
        let mut target = holding(&[("Ink", Paint::solid(Color::BLACK))]);
        let mut first = None;
        for time in 1..=3 {
            let paints = [linked("Tint"), gradient("Fade", "Ink"), gradient("Blend", "Tint")];
            let mut placed = paints.map(|paint| filled(1, paint));
            adopt(&mut target, &source, &mut placed, "file.place").unwrap();
            assert_eq!(fill(&placed[0]), &linked("Tint"), "time {time}");
            let Paint::Gradient(fade) = fill(&placed[1]) else { panic!("a gradient") };
            assert_eq!((fade.swatch.as_deref(), fade.gradient.stops[0].swatch.as_deref()), (Some("Fade"), None), "time {time}");
            assert_eq!(fill(&placed[2]), &gradient("Blend", "Tint"), "time {time}");
            assert_eq!(target.swatch("Ink").map(|w| &w.paint), Some(&Paint::solid(Color::BLACK)), "time {time}");
            let now = target.swatches.clone();
            assert_eq!(first.get_or_insert_with(|| now.clone()), &now, "time {time}");
        }
    }

    /// A swatch of the color a tint has without its base is another swatch when it isn't global, or
    /// is a spot color: art placed with the tint keeps its color without a link.
    #[test]
    fn a_swatch_of_another_kind_is_not_shared() {
        for (global, spot, shared) in [(true, false, true), (false, false, false), (true, true, false)] {
            let mut target = holding(&[("Ink", Paint::solid(Color::BLACK))]);
            target.swatches.push(Swatch { name: "Tint".into(), paint: Paint::solid(RED), global, spot });
            let before = target.swatches.clone();
            let mut placed = [filled(1, linked("Tint"))];
            adopt(&mut target, &file(), &mut placed, "file.place").unwrap();
            let want = if shared { linked("Tint") } else { Paint::solid(RED) };
            assert_eq!(fill(&placed[0]), &want, "global {global}, spot {spot}");
            assert_eq!(target.swatches, before, "global {global}, spot {spot}");
        }
    }

    /// Art placed with a tint whose base the document defines differently does not take the
    /// document's equal tint, which links to that other base: it keeps its color without a link.
    #[test]
    fn an_equal_tint_of_another_base_is_not_shared() {
        for (base, shared) in [(RED, true), (Color::BLACK, false)] {
            let mut target = holding(&[("Ink", Paint::solid(base)), ("Tint", linked("Ink")), ("Fade", gradient("Fade", "Ink"))]);
            let before = target.swatches.clone();
            let mut placed = [filled(1, linked("Tint")), filled(2, gradient("Fade", "Ink"))];
            adopt(&mut target, &file(), &mut placed, "file.place").unwrap();
            assert_eq!(fill(&placed[0]), &if shared { linked("Tint") } else { Paint::solid(RED) }, "{base:?}");
            let Paint::Gradient(fade) = fill(&placed[1]) else { panic!("a gradient") };
            assert_eq!(fade.swatch.is_some(), shared, "{base:?}");
            assert_eq!(target.swatches, before, "{base:?}");
        }
    }

    /// Of two swatches that link to each other, one that joined without its link is shared.
    #[test]
    fn placing_again_shares_a_swatch_that_lost_its_link_to_its_own_tint() {
        let source = holding(&[("Aa", linked("Bb")), ("Bb", linked("Aa"))]);
        let mut target = holding(&[("Aa", Paint::solid(Color::BLACK))]);
        let defaults = holding(&[]).swatches.len();
        for time in 1..=3 {
            let mut placed = [filled(1, linked("Bb"))];
            adopt(&mut target, &source, &mut placed, "file.place").unwrap();
            assert_eq!(fill(&placed[0]), &linked("Bb"), "time {time}");
            assert_eq!(target.swatch("Bb").map(|w| &w.paint), Some(&Paint::solid(RED)), "time {time}");
            assert_eq!(target.swatches.len() - defaults, 2, "time {time}");
        }
    }

    /// Pairs of swatches that link to each other, each pair also to the next one: the last pair comes
    /// first, and the walk to it isn't made again for the pairs before it.
    #[test]
    fn pairs_that_link_to_the_next_pair_are_walked_once() {
        let mut swatches = vec![];
        for pair in 0..4 {
            let (one, two) = (format!("{pair} a"), format!("{pair} b"));
            let mut paint = GradientPaint::new(Gradient::default());
            paint.gradient.stops[0].set_color(RED, Some((two.clone(), 1.0)));
            if pair < 3 {
                paint.gradient.stops[1].set_color(RED, Some((format!("{} a", pair + 1), 1.0)));
            }
            swatches.push((one.clone(), Paint::Gradient(Box::new(paint))));
            swatches.push((two, linked(&one)));
        }
        let held: Vec<(&str, Paint)> = swatches.iter().map(|(name, paint)| (name.as_str(), paint.clone())).collect();
        let source = holding(&held);
        let waiting: Vec<(&str, &Swatch)> = held.iter().map(|(name, _)| (*name, source.swatch(name).unwrap())).collect();
        let mut undecided = Undecided::new(&waiting);
        for pair in (0..4).rev() {
            let group: Vec<&str> = undecided.next_group().unwrap().into_iter().collect();
            assert_eq!(group, [format!("{pair} a"), format!("{pair} b")]);
            // One step for each pair on the way, kept from the first walk.
            assert_eq!(undecided.path.len(), pair + 1);
            for name in group {
                undecided.decided(name);
            }
        }
        assert!(undecided.next_group().is_none());
    }

    /// A swatch is compared with the links it gets once the swatches it links to are settled,
    /// whatever order the art names them in: a `Blend` without a link to the shared `Tint` is
    /// another swatch.
    #[test]
    fn a_swatch_is_compared_after_the_swatches_it_links_to() {
        let mut unlinked = gradient("Blend", "Tint");
        unlinked.map_links(&mut |_, link, _| link.take().is_some());
        let held = [("Ink", Paint::solid(Color::BLACK)), ("Tint", Paint::solid(RED)), ("Blend", unlinked)];
        let art = [filled(1, linked("Tint")), filled(2, gradient("Blend", "Tint"))];
        for [tint, blend] in [[0, 1], [1, 0]] {
            let mut target = holding(&held);
            let mut placed = art.clone();
            if tint == 1 {
                placed.reverse();
            }
            adopt(&mut target, &file(), &mut placed, "file.place").unwrap();
            assert_eq!(fill(&placed[tint]), &linked("Tint"), "tint at {tint}");
            let Paint::Gradient(g) = fill(&placed[blend]) else { panic!("a gradient") };
            assert_eq!(g.swatch, None, "tint at {tint}");
            assert_eq!(target.swatches, holding(&held).swatches, "tint at {tint}");
        }
    }
}

#[cfg(test)]
mod separated_image_tests {
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeId};

    #[test]
    fn editable_placement_refuses_conflicting_renamed_raster_storage() {
        let mut source = Document::new(10.0, 10.0);
        let plate = InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] };
        let blob = ImageBlob::separated_tiff(&Separated::new(1, 1, vec![plate]).unwrap(), None, &[]).unwrap();
        let key = blob.content_key();
        source.images.insert(key.clone(), blob.clone());
        source.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
        let mut art = [Node::new(
            NodeId(0),
            NodeKind::Image(Box::new(ImageObject {
                key,
                width: 1,
                height: 1,
                xf: craft_geom::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        )];
        let mut target = Document::new(10.0, 10.0);
        target.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
        let renamed = rename_image_plates(&blob, &BTreeMap::from([("Ink".into(), "Ink 2".into())])).unwrap().unwrap();
        target.images.insert(renamed.content_key(), blob);
        let before = target.images.clone();
        assert!(adopt(&mut target, &source, &mut art, "file.place").is_err());
        assert_eq!(target.images, before);
        assert!(target.swatch("Ink 2").is_none());
    }

    fn raster_with_spot() -> (Document, Node) {
        let mut source = Document::new(10.0, 10.0);
        let plate = InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] };
        let blob = ImageBlob::separated_tiff(&Separated::new(1, 1, vec![plate]).unwrap(), None, &[]).unwrap();
        let key = blob.content_key();
        source.images.insert(key.clone(), blob);
        source.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
        let node = Node::new(
            NodeId(0),
            NodeKind::Image(Box::new(ImageObject {
                key,
                width: 1,
                height: 1,
                xf: craft_geom::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        (source, node)
    }

    #[test]
    fn editable_placement_reuses_pattern_with_a_remapped_raster() {
        let (mut source, raster) = raster_with_spot();
        let mut tile = PatternDef::new("Tile", vec![Arc::new(raster)]);
        source.patterns.push(tile.clone());
        let mut paint = vectorcraft_doc::Appearance::default();
        paint.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        let node = Node::path(NodeId(1), craft_geom::PathData::default(), paint);
        let mut target = Document::new(10.0, 10.0);
        target.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });

        for _ in 0..2 {
            adopt(&mut target, &source, &mut [node.clone()], "file.place").unwrap();
        }
        assert_eq!(target.patterns.len(), 1, "the repeated tile shares the remapped definition");

        tile.tile.x1 += 2.0;
        source.patterns[0] = tile;
        adopt(&mut target, &source, &mut [node], "file.place").unwrap();
        assert_eq!(target.patterns.len(), 2, "a different tile keeps its own definition");
    }

    /// Spot swatch `name`, a tint of `base` when it has one.
    fn spot(name: &str, color: Color, base: Option<&str>) -> Swatch {
        Swatch { name: name.into(), paint: Paint::Solid { color, swatch: base.map(Into::into), tint: 1.0 }, global: true, spot: true }
    }

    /// A document with swatches of `tints` (name, base) and an image that prints `inks`.
    fn raster_with_tints(tints: &[(&str, Option<&str>)], inks: &[&str]) -> (Document, Node) {
        let (_, mut node) = raster_with_spot();
        let mut source = Document::new(10.0, 10.0);
        source.swatches.extend(tints.iter().map(|(name, base)| spot(name, Color::cmyk(0.0, 1.0, 1.0, 0.0), *base)));
        let plates = inks.iter().map(|name| InkPlate { name: (*name).into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] }).collect();
        let blob = ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap();
        let NodeKind::Image(image) = &mut node.kind else { panic!("embedded image") };
        image.key = blob.content_key();
        source.images.insert(image.key.clone(), blob);
        (source, node)
    }

    /// Place `node` in `target` and return the plate names of its image.
    fn place_raster(target: &mut Document, source: &Document, node: &Node) -> Vec<String> {
        let mut placed = node.clone();
        adopt(target, source, std::slice::from_mut(&mut placed), "file.place").unwrap();
        let NodeKind::Image(image) = &placed.kind else { panic!("placed image") };
        let names = target.images[&image.key].spot_plates().into_iter().map(|(name, _)| name).collect();
        placed.id = target.alloc_id();
        target.insert(target.default_layer(), 0, placed).unwrap();
        names
    }

    /// A tint swatch that an image prints joins once, with the link to its base renamed or dropped:
    /// placing the file again uses that swatch and that image.
    #[test]
    fn placing_again_reuses_a_raster_ink_that_is_a_tint_of_another_swatch() {
        type Tints = &'static [(&'static str, Option<&'static str>)];
        type Names = &'static [&'static str];
        let direct: Tints = &[("Zinc", None), ("Tint", Some("Zinc"))];
        let nested: Tints = &[("Zinc", None), ("Middle", Some("Zinc")), ("Tint", Some("Middle"))];
        let cases: [(Tints, Names, Names, Names, Option<&str>); 6] = [
            (direct, &["Tint"], &["Zinc"], &["Tint"], None),
            (direct, &["Tint"], &["Zinc", "Tint"], &["Tint 2"], None),
            (direct, &["Tint", "Zinc"], &["Zinc"], &["Tint", "Zinc 2"], Some("Zinc 2")),
            (direct, &["Tint", "Zinc"], &["Zinc", "Tint"], &["Tint 2", "Zinc 2"], Some("Zinc 2")),
            (nested, &["Tint"], &["Zinc", "Tint"], &["Tint 2"], Some("Middle")),
            (nested, &["Tint"], &["Zinc", "Middle", "Tint"], &["Tint 2"], None),
        ];
        for (tints, inks, held, want, link) in cases {
            let (source, node) = raster_with_tints(tints, inks);
            let mut target = Document::new(10.0, 10.0);
            target.swatches.extend(held.iter().map(|name| spot(name, Color::BLACK, None)));
            let mut first = None;
            for time in 1..=3 {
                assert_eq!(place_raster(&mut target, &source, &node), want, "{inks:?} on {held:?}, time {time}");
                let Paint::Solid { swatch, .. } = &target.swatch(want[0]).unwrap().paint else { panic!("a solid color") };
                assert_eq!(swatch.as_deref(), link, "{inks:?} on {held:?}, time {time}");
                assert_eq!(target.images.len(), 1, "{inks:?} on {held:?}, time {time}");
                let now = target.swatches.clone();
                assert_eq!(first.get_or_insert_with(|| now.clone()), &now, "{inks:?} on {held:?}, time {time}");
            }
        }
    }

    /// Inks that are tints of each other get names of their own, which placing the file again uses.
    /// So does an ink that is a tint of them.
    #[test]
    fn raster_inks_that_are_tints_of_each_other_take_aliases() {
        let tints = [("Aa", Some("Bb")), ("Bb", Some("Aa")), ("A tint", Some("Aa"))];
        for (inks, want, count) in
            [(&["Aa", "Bb"][..], &["Aa 2", "Bb 2"][..], 5), (&["Aa"], &["Aa 2"], 4), (&["A tint", "Aa", "Bb"], &["A tint 2", "Aa 2", "Bb 2"], 6)]
        {
            let (source, node) = raster_with_tints(&tints, inks);
            let mut target = Document::new(10.0, 10.0);
            let defaults = target.swatches.len();
            target.swatches.extend(["Aa", "Bb", "A tint"].map(|name| spot(name, Color::BLACK, None)));
            for time in 1..=3 {
                assert_eq!(place_raster(&mut target, &source, &node), want, "time {time}");
                assert_eq!((target.swatches.len() - defaults, target.images.len()), (count, 1), "{inks:?}, time {time}");
            }
        }
    }

    /// The document's swatch of the ink's name, equal to the one coming in, is another one when it
    /// links to a base that the document defines differently.
    #[test]
    fn a_raster_ink_does_not_use_an_equal_tint_of_another_base() {
        for (inks, want, link, count) in [(&["Tint"][..], &["Tint 2"][..], None, 3), (&["Tint", "Zinc"], &["Tint 2", "Zinc 2"], Some("Zinc 2"), 4)] {
            let (source, node) = raster_with_tints(&[("Zinc", None), ("Tint", Some("Zinc"))], inks);
            let mut target = Document::new(10.0, 10.0);
            let defaults = target.swatches.len();
            target.swatches.extend([spot("Zinc", Color::BLACK, None), source.swatch("Tint").unwrap().clone()]);
            for time in 1..=3 {
                assert_eq!(place_raster(&mut target, &source, &node), want, "time {time}");
                let Paint::Solid { swatch, .. } = &target.swatch("Tint 2").unwrap().paint else { panic!("a solid color") };
                assert_eq!(swatch.as_deref(), link, "{inks:?}, time {time}");
                assert_eq!((target.swatches.len() - defaults, target.images.len()), (count, 1), "{inks:?}, time {time}");
            }
        }
    }

    /// Of two inks that are tints of each other, neither uses a swatch of the document that has no
    /// link: each joins with a link to the new name of the other. An ink whose link is dropped uses it.
    #[test]
    fn raster_inks_that_are_tints_of_each_other_use_only_a_swatch_like_their_copy() {
        let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        for (inks, like, want, links) in [
            (&["Aa", "Bb"][..], "Aa", &["Aa 2", "Bb 2"][..], [Some("Bb 2"), Some("Aa 2")]),
            (&["Aa", "Bb"], "Bb", &["Aa 2", "Bb 2"], [Some("Bb 2"), Some("Aa 2")]),
            (&["Aa"], "Aa", &["Aa"], [None, None]),
        ] {
            let (source, node) = raster_with_tints(&[("Aa", Some("Bb")), ("Bb", Some("Aa"))], inks);
            let mut target = Document::new(10.0, 10.0);
            target.swatches.extend(["Aa", "Bb"].map(|name| spot(name, if name == like { red } else { Color::BLACK }, None)));
            assert_eq!(place_raster(&mut target, &source, &node), want, "{inks:?}, {like}");
            for (name, link) in want.iter().zip(links) {
                let Paint::Solid { swatch, .. } = &target.swatch(name).unwrap().paint else { panic!("a solid color") };
                assert_eq!(swatch.as_deref(), link, "{inks:?}, {like}: {name}");
            }
        }
    }

    #[test]
    fn editable_placement_preserves_embedded_plates_shared_with_a_link() {
        let (source, embedded) = raster_with_spot();
        let NodeKind::Image(image) = &embedded.kind else { panic!("embedded image") };
        let key = &image.key;
        let mut linked = embedded.clone();
        let NodeKind::Image(image) = &mut linked.kind else { panic!("linked image") };
        let link_info = Some(vectorcraft_doc::links::LinkInfo::new("/images/ink.tiff"));
        image.link.clone_from(&link_info);

        for conflict in [false, true] {
            let mut target = Document::new(10.0, 10.0);
            if conflict {
                target.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
            }
            let mut art = [linked.clone(), embedded.clone()];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let [NodeKind::Image(link), NodeKind::Image(embed)] = art.each_ref().map(|node| &node.kind) else { panic!("placed images") };
            assert_eq!(link.key, *key);
            assert_eq!(link.link, link_info);
            assert_eq!(target.images[key], source.images[key]);
            assert_eq!(embed.key != *key, conflict);
            let blob = &target.images[&embed.key];
            assert_eq!(embed.key, blob.content_key());
            let sep = blob.separated().unwrap();
            assert_eq!(sep.plates[0].data, [128]);
            let spot = target.swatch(&sep.plates[0].name).unwrap();
            assert_eq!(spot.paint, source.swatch("Ink").unwrap().paint);
        }

        let mut target = Document::new(10.0, 10.0);
        adopt(&mut target, &source, &mut [linked], "file.place").unwrap();
        assert!(target.swatch("Ink").is_none());
    }

    #[test]
    fn editable_placement_reserves_other_linked_plate_names() {
        let (mut source, embedded) = raster_with_spot();
        let NodeKind::Image(image) = &embedded.kind else { panic!("embedded image") };
        let mut shared = embedded.clone();
        let mut linked_only = embedded.clone();
        let NodeKind::Image(shared_image) = &mut shared.kind else { panic!("linked image") };
        shared_image.link = Some(vectorcraft_doc::links::LinkInfo::new("/images/ink.tiff"));
        let NodeKind::Image(linked_image) = &mut linked_only.kind else { panic!("linked image") };
        let linked = rename_image_plates(&source.images[&image.key], &BTreeMap::from([("Ink".into(), "Ink 2".into())])).unwrap().unwrap();
        linked_image.key = linked.content_key();
        linked_image.link = Some(vectorcraft_doc::links::LinkInfo::new("/images/ink-2.tiff"));
        let linked_key = linked_image.key.clone();
        linked_image.link.as_mut().unwrap().plate_names.insert("Stored".into(), "Ink 2".into());

        for have_tiff in [true, false] {
            source.images.remove(&linked_key);
            if have_tiff {
                source.images.insert(linked_key.clone(), linked.clone());
                let NodeKind::Image(link) = &mut linked_only.kind else { panic!("linked image") };
                link.link.as_mut().unwrap().plate_names.clear();
            } else {
                let NodeKind::Image(link) = &mut linked_only.kind else { panic!("linked image") };
                link.link.as_mut().unwrap().plate_names.insert("Stored".into(), "Ink 2".into());
            }
            let mut target = Document::new(10.0, 10.0);
            target.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
            let mut art = [shared.clone(), linked_only.clone(), embedded.clone()];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let [_, NodeKind::Image(link), NodeKind::Image(embed)] = art.each_ref().map(|node| &node.kind) else { panic!("placed images") };
            assert_eq!(target.images.get(&link.key), have_tiff.then_some(&linked));
            assert!(target.swatch("Ink 2").is_none(), "the linked plate keeps its stored color");
            let embedded_plates = target.images[&embed.key].spot_plates();
            assert!(target.swatch(&embedded_plates[0].0).is_some_and(|swatch| swatch.spot));
        }
    }

    #[test]
    fn editable_placement_reserves_destination_link_mappings() {
        let (source, embedded) = raster_with_spot();
        for absent in [false, true] {
            let mut target = Document::new(10.0, 10.0);
            target.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
            let mut linked = embedded.clone();
            let NodeKind::Image(image) = &mut linked.kind else { panic!("linked image") };
            let mut link = vectorcraft_doc::links::LinkInfo::new("/images/ink.tiff");
            link.plate_names.insert("Stored".into(), "Ink 2".into());
            if absent {
                link.absent_plates.insert("Stored".into());
            }
            image.link = Some(link);
            let layer = target.layers.first_mut().unwrap();
            Arc::make_mut(layer).children_mut().unwrap().push(Arc::new(linked));
            let mut placed = [embedded.clone()];
            adopt(&mut target, &source, &mut placed, "file.place").unwrap();
            let NodeKind::Image(image) = &placed[0].kind else { panic!("placed image") };
            let plates = target.images[&image.key].spot_plates();
            assert_eq!(plates[0].0 == "Ink 2", absent);
            assert_eq!(target.swatch("Ink 2").is_some(), absent);
        }
    }

    #[test]
    fn editable_placement_searches_only_compatible_raster_alias_metadata() {
        let cyan = [1.0, 0.0, 0.0, 0.0];
        let magenta = [0.0, 1.0, 0.0, 0.0];
        let magenta_signed_zero = [-0.0, 1.0, 0.0, 0.0];
        let source = vec![("Ink".into(), magenta), ("Second".into(), cyan)];
        let destination = [
            vec![("Ink 2".into(), magenta)],
            vec![("Ink 2".into(), cyan), ("Second".into(), magenta)],
            vec![("Another Ink".into(), magenta), ("Second".into(), cyan)],
            vec![("Ink 2".into(), magenta_signed_zero), ("Second".into(), cyan)],
            vec![("Ink 2".into(), magenta), ("Second".into(), cyan)],
            vec![("Second".into(), magenta), ("Ink 2".into(), cyan)],
        ];
        let candidates = PlateCandidates::new(&destination);
        let available = BTreeMap::from([("Ink".into(), BTreeSet::from(["Ink 2"]))]);
        assert_eq!(candidates.matching(&source, &available).collect::<Vec<_>>(), [&destination[3]]);
        assert_eq!(candidates.matching(&source, &BTreeMap::new()).count(), 0);
    }

    #[test]
    fn editable_placement_limits_optional_tiff_rewrites() {
        let (source, node) = raster_with_spot();
        let NodeKind::Image(image) = &node.kind else { panic!("source image") };
        let blob = &source.images[&image.key];
        let plates = blob.spot_plates();
        let mut target = Document::new(10.0, 10.0);
        let mut destination = Vec::new();
        let mut candidates = BTreeSet::new();
        for index in 2..=17 {
            let name = format!("Ink {index}");
            destination.push(vec![(name.clone(), plates[0].1)]);
            candidates.insert(name);
        }
        let matching = rename_image_plates(blob, &BTreeMap::from([("Ink".into(), "Ink 17".into())])).unwrap().unwrap();
        target.images.insert(matching.content_key(), matching);
        let candidates = BTreeMap::from([("Ink".into(), candidates.iter().map(String::as_str).collect())]);
        let planned = BTreeMap::from([("Ink".into(), "Ink 18".into())]);
        assert!(previous_raster_aliases(&target, blob, &plates, destination.iter(), &planned, &candidates).is_none());
        destination.rotate_right(1);
        assert!(previous_raster_aliases(&target, blob, &plates, destination.iter(), &planned, &candidates).is_some());
    }

    #[test]
    fn editable_placement_reuses_matching_unbound_raster_aliases() {
        let (mut source, node) = raster_with_spot();
        source.swatches.retain(|swatch| swatch.name != "Ink");
        let mut target = Document::new(10.0, 10.0);
        target.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
        let other = InkPlate { name: "Ink 2".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![42] };
        let other = ImageBlob::separated_tiff(&Separated::new(1, 1, vec![other]).unwrap(), None, &[]).unwrap();
        let mut existing = node.clone();
        let NodeKind::Image(image) = &mut existing.kind else { panic!("existing image") };
        image.key = other.content_key();
        target.images.insert(image.key.clone(), other);
        let layer = target.layers[0].id;
        existing.id = target.alloc_id();
        let other_id = existing.id;
        target.insert(Some(layer), 0, existing).unwrap();

        let [mut first, mut second, mut third] = [node.clone(), node.clone(), node.clone()];
        adopt(&mut target, &source, std::slice::from_mut(&mut first), "file.place").unwrap();
        first.id = target.alloc_id();
        target.insert(Some(layer), 0, first.clone()).unwrap();
        adopt(&mut target, &source, std::slice::from_mut(&mut second), "file.place").unwrap();
        let (NodeKind::Image(first), NodeKind::Image(second)) = (&first.kind, &second.kind) else { panic!("placed images") };
        let plates = target.images[&first.key].separated().unwrap();
        assert_ne!(plates.plates[0].name, "Ink 2", "different samples occupy their own plate");
        assert_eq!(plates.plates[0].data, [128]);
        assert_eq!(first.key, second.key, "repeated placement shares the rewritten TIFF");
        assert_eq!(target.images.len(), 2);

        target.swatches.push(Swatch { name: plates.plates[0].name.clone(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
        adopt(&mut target, &source, std::slice::from_mut(&mut third), "file.place").unwrap();
        let NodeKind::Image(third) = &third.kind else { panic!("placed image") };
        assert_ne!(first.key, third.key, "an alias that now has a swatch cannot be reused");
        assert!(target.swatch(&target.images[&third.key].spot_plates()[0].0).is_none());

        target.remove(other_id).unwrap();
        let mut placed_after_removal = [node.clone()];
        adopt(&mut target, &source, &mut placed_after_removal, "file.place").unwrap();
        let NodeKind::Image(placed_after_removal) = &placed_after_removal[0].kind else { panic!("placed image") };
        assert_eq!(target.images[&placed_after_removal.key].spot_plates()[0].0, "Ink 2");
    }

    #[test]
    fn editable_placement_reuses_unambiguous_numbered_plate_aliases() {
        let name = "A".repeat(240);
        let alias = format!("{name} 2");
        let mut results = Vec::new();
        for bound in [true, false] {
            let (mut source, mut node) = raster_with_spot();
            let NodeKind::Image(image) = &mut node.kind else { panic!("embedded image") };
            let original = source.images.remove(&image.key).unwrap();
            let rename = |name: &str| rename_image_plates(&original, &BTreeMap::from([("Ink".into(), name.into())])).unwrap().unwrap();
            let incoming = rename(&name);
            image.key = incoming.content_key();
            source.images.insert(image.key.clone(), incoming);
            let source_ink = source.swatch("Ink").unwrap().clone();
            source.swatches.retain(|swatch| swatch.name != "Ink");
            if bound {
                source.swatches.push(Swatch { name: name.clone(), ..source_ink.clone() });
            }
            let mut target = Document::new(10.0, 10.0);
            target.swatches.push(Swatch { name: name.clone(), paint: Paint::solid(Color::BLACK), ..source_ink.clone() });
            if bound {
                target.swatches.push(Swatch { name: alias.clone(), ..source_ink });
            }
            let existing = rename(&alias);
            let existing_key = existing.content_key();
            target.images.insert(existing_key.clone(), existing);
            let mut existing_node = node.clone();
            let NodeKind::Image(image) = &mut existing_node.kind else { panic!("existing image") };
            image.key.clone_from(&existing_key);
            existing_node.id = target.alloc_id();
            target.insert(target.default_layer(), 0, existing_node).unwrap();
            let swatches = target.swatches.len();

            adopt(&mut target, &source, std::slice::from_mut(&mut node), "file.place").unwrap();
            let NodeKind::Image(image) = &node.kind else { panic!("placed image") };
            results.push((bound, image.key == existing_key, target.images.len(), target.swatches.len() - swatches));
        }
        assert_eq!(results, [(true, true, 1, 0), (false, true, 1, 0)]);
    }

    #[test]
    fn editable_placement_reserves_legacy_plate_aliases_without_provenance() {
        // The legacy limit falls inside the last UTF-8 character of this prefix.
        let prefix = "é".repeat(116) + "€";
        let name = format!("{prefix}Original");
        let legacy = format!("{} 2", &prefix[..232]);
        let (mut source, mut node) = raster_with_spot();
        let NodeKind::Image(image) = &mut node.kind else { panic!("embedded image") };
        let original = source.images.remove(&image.key).unwrap();
        let rename =
            |from: &ImageBlob, old: &str, new: &str| rename_image_plates(from, &BTreeMap::from([(old.into(), new.into())])).unwrap().unwrap();
        let blob = rename(&original, "Ink", &name);
        image.key = blob.content_key();
        source.images.insert(image.key.clone(), blob);
        let source_swatch = source.swatches.iter_mut().find(|swatch| swatch.name == "Ink").unwrap();
        source_swatch.name.clone_from(&name);
        let source_swatch = source_swatch.clone();

        for (same_swatch, same_pixels) in [(true, true), (true, false), (false, true)] {
            let mut target = Document::new(10.0, 10.0);
            let conflict = Swatch { name: name.clone(), paint: Paint::solid(Color::BLACK), ..source_swatch.clone() };
            target.swatches.push(conflict.clone());
            let old = if same_pixels {
                rename(&original, "Ink", &legacy)
            } else {
                let mut plates = original.separated().unwrap().as_ref().clone();
                plates.plates[0].data[0] ^= 1;
                ImageBlob::separated_tiff(&plates, None, &[]).map(|blob| rename(&blob, "Ink", &legacy)).unwrap()
            };
            let old_key = old.content_key();
            let mut legacy_image = node.clone();
            let NodeKind::Image(image) = &mut legacy_image.kind else { panic!("legacy image") };
            image.key.clone_from(&old_key);
            legacy_image.id = target.alloc_id();
            target.insert(Some(target.layers[0].id), 0, legacy_image).unwrap();
            target.images.insert(old_key.clone(), old);
            target.swatches.push(Swatch { name: legacy.clone(), ..if same_swatch { source_swatch.clone() } else { conflict } });
            let mut art = [node.clone()];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let NodeKind::Image(image) = &art[0].kind else { panic!("placed image") };
            assert_ne!(image.key, old_key, "same swatch {same_swatch}, same samples {same_pixels}");
            assert_ne!(target.images[&image.key].spot_plates()[0].0, legacy);
            let mut repeated = [node.clone()];
            adopt(&mut target, &source, &mut repeated, "file.place").unwrap();
            let NodeKind::Image(repeated) = &repeated[0].kind else { panic!("placed image") };
            assert_eq!(repeated.key, image.key);
        }
    }

    #[test]
    fn editable_placement_does_not_confuse_a_literal_source_with_a_legacy_prefix() {
        let prefix = "A".repeat(vectorcraft_doc::separated::MAX_NAME - 21);
        let (mut source, mut node) = raster_with_spot();
        let NodeKind::Image(image) = &mut node.kind else { panic!("embedded image") };
        let original = source.images.remove(&image.key).unwrap();
        let rename = |name: String| rename_image_plates(&original, &BTreeMap::from([("Ink".into(), name)])).unwrap().unwrap();
        let blob = rename(prefix.clone());
        image.key = blob.content_key();
        source.images.insert(image.key.clone(), blob);
        let mut swatch = source.swatch("Ink").unwrap().clone();
        source.swatches.retain(|swatch| swatch.name != "Ink");
        swatch.name.clone_from(&prefix);
        source.swatches.push(swatch.clone());
        let mut target = Document::new(10.0, 10.0);
        target.swatches.push(Swatch { paint: Paint::solid(Color::BLACK), ..swatch.clone() });
        let legacy = format!("{prefix} 2");
        let legacy_blob = rename(legacy.clone());
        let legacy_key = legacy_blob.content_key();
        target.images.insert(legacy_key.clone(), legacy_blob);
        target.swatches.push(Swatch { name: legacy, ..swatch });

        adopt(&mut target, &source, std::slice::from_mut(&mut node), "file.place").unwrap();
        let NodeKind::Image(image) = &node.kind else { panic!("placed image") };
        assert_ne!(image.key, legacy_key);
    }

    #[test]
    fn editable_placement_keeps_distinct_long_plate_names_separate() {
        let mut target = Document::new(10.0, 10.0);
        let prefix = "S".repeat(vectorcraft_doc::separated::MAX_NAME - 1);
        let mut keys = Vec::new();
        for suffix in ['A', 'B'] {
            let name = format!("{prefix}{suffix}");
            let (mut source, mut node) = raster_with_spot();
            let NodeKind::Image(image) = &mut node.kind else { panic!("embedded image") };
            let original = source.images.remove(&image.key).unwrap();
            let blob = rename_image_plates(&original, &BTreeMap::from([("Ink".into(), name.clone())])).unwrap().unwrap();
            image.key = blob.content_key();
            source.images.insert(image.key.clone(), blob);
            source.swatches.iter_mut().find(|swatch| swatch.name == "Ink").unwrap().name.clone_from(&name);
            target.swatches.push(Swatch { name, paint: Paint::solid(Color::BLACK), global: true, spot: true });
            for _ in 0..2 {
                let mut art = [node.clone()];
                adopt(&mut target, &source, &mut art, "file.place").unwrap();
                let NodeKind::Image(image) = &art[0].kind else { panic!("placed image") };
                keys.push(image.key.clone());
            }
        }
        assert_eq!(keys[0], keys[1]);
        assert_eq!(keys[2], keys[3]);
        assert_ne!(keys[0], keys[2], "different source inks retain separate aliases when their names are shortened");
        assert_eq!(target.images.len(), 2);
    }

    #[test]
    fn editable_placement_preserves_the_fallback_of_a_plate_without_a_swatch() {
        let (mut source, node) = raster_with_spot();
        source.swatches.retain(|swatch| swatch.name != "Ink");
        for conflict in [false, true] {
            let mut target = Document::new(10.0, 10.0);
            if conflict {
                target.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: false });
            } else {
                // Placing the same unbound plate again should keep its common separation.
                adopt(&mut target, &source, &mut [node.clone()], "file.place").unwrap();
            }
            let mut art = [node.clone()];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let NodeKind::Image(image) = &art[0].kind else { panic!("placed image") };
            let sep = target.images[&image.key].separated().unwrap();
            let plate = &sep.plates[0];
            assert_eq!(plate.name != "Ink", conflict);
            assert!(target.swatch(&plate.name).is_none());
            assert_eq!(plate.cmyk, [0.0, 1.0, 1.0, 0.0]);
            assert_eq!(plate.data, [128]);
        }
    }
}

#[cfg(test)]
mod reference_tests {
    use super::*;
    use craft_geom::{Point, Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{
        Appearance, CharStyle, ColumnDesign, Effect, GradientMesh, GraphKind, MeshPoint, NodeId, SeriesPaint, TextKind, TextObject, TextStyleDef,
    };

    /// The swatch of a mesh point and of a graph, the brush and symbol on a type path and the
    /// texture of a 3D material, by the names `art` ([`art`]) gives them; `-` for no swatch.
    fn names_in(art: &[Node; 4]) -> [String; 5] {
        let [mesh, graph, text, solid] = art;
        let NodeKind::Mesh(mesh) = &mesh.kind else { panic!("a mesh") };
        let Some(Paint::Solid { swatch, .. }) = &graph.extras().graph.as_ref().unwrap().series_paints[0].fill else { panic!("a solid fill") };
        let NodeKind::Text(text) = &text.kind else { panic!("type") };
        let path = text.type_path_paint.as_ref().unwrap();
        let link = |swatch: &Option<String>| swatch.clone().unwrap_or_else(|| "-".into());
        [
            link(&mesh.points[0].swatch),
            link(swatch),
            path.stroke().unwrap().brush.clone().unwrap(),
            path.effects[0].params["graphics"][0]["symbol"].as_str().unwrap().into(),
            solid.appearance.material_texture_keys().next().unwrap().into(),
        ]
    }

    /// A gradient mesh, a graph, area type whose frame has a brushed stroke and a graphic on its
    /// 3D effect, and a path with a textured 3D material.
    fn art() -> [Node; 4] {
        let linked = |name: &str| Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some(name.into()), tint: 1.0 };
        let extrude = |params| Effect { id: "threeD.extrude".into(), params, visible: true };
        let frame = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));

        let corners = [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0), (10.0, 10.0)];
        let mut points = corners.map(|(x, y)| MeshPoint::new(Point::new(x, y), Color::WHITE, 1.0, Default::default())).to_vec();
        points[0].set_paint(&linked("Mesh Ink"));
        let mesh = Node::new(NodeId(1), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points }));

        let mut graph = Node::group(NodeId(2), vec![]);
        let series = SeriesPaint { fill: Some(linked("Graph Ink")), ..Default::default() };
        graph.extras_mut().graph = Some(Box::new(GraphSpec { series_paints: vec![series], ..Default::default() }));

        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Nib".into());
        look.effects.push(extrude(json!({"graphics": [{"symbol": "Leaf"}]})));
        let mut text = TextObject::point(Point::ZERO, "", Default::default());
        text.kind = TextKind::Area { frame: frame.clone() };
        text.type_path_paint = Some(Box::new(look));

        let mut solid = Node::path(NodeId(4), frame, Appearance::default_art());
        solid.appearance.effects.push(extrude(json!({"material": {"maps": {"baseColor": {"key": "texture"}}}})));
        [mesh, graph, Node::new(NodeId(3), NodeKind::Text(Box::new(text))), solid]
    }

    /// A document with a resource under each name that [`art`] uses.
    fn holding(color: Color, brush: usize, texture: u8) -> Document {
        let mut d = Document::new(10.0, 10.0);
        d.swatches.extend(["Mesh Ink", "Graph Ink"].map(|name| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: false }));
        let leaf =
            Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        d.symbols.push(Symbol { dynamic: false, name: "Leaf".into(), art: Arc::new(leaf) });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Nib".into(), ..vectorcraft_brush::defaults()[brush].clone() }]);
        d.images.insert("texture".into(), ImageBlob::new("image/png", vec![texture]));
        d
    }

    /// Placed art brings in what its gradient meshes, graphs, type paths and 3D materials use. A
    /// name that the document has for something else is changed, or unlinked for a swatch.
    #[test]
    fn editable_placement_brings_in_what_meshes_graphs_type_paths_and_materials_use() {
        let red = Color::rgb8(255, 0, 0);
        let source = holding(red, 0, 1);
        for (mut target, swatches, want) in [
            (Document::new(10.0, 10.0), red, ["Mesh Ink", "Graph Ink", "Nib", "Leaf", "texture"]),
            (holding(Color::BLACK, 1, 2), Color::BLACK, ["-", "-", "Nib 2", "Leaf 2", "texture 2"]),
        ] {
            let mut art = art();
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let names = names_in(&art);
            assert_eq!(names, want);
            for name in ["Mesh Ink", "Graph Ink"] {
                assert_eq!(target.swatch(name).map(|w| &w.paint), Some(&Paint::solid(swatches)), "{name}");
            }
            let [.., nib, leaf, texture] = names;
            let brushes = vectorcraft_brush::library(&target);
            let source_nib = vectorcraft_brush::find(&source, "Nib").expect("the source's brush");
            assert_eq!(brushes.iter().find(|b| b.name == nib).map(|b| &b.kind), Some(&source_nib.kind));
            let symbol = target.symbols.iter().find(|s| s.name == leaf).map(|s| &s.art.appearance);
            assert_eq!(symbol, Some(&source.symbols[0].art.appearance));
            assert_eq!(target.images.get(&texture), source.images.get("texture"));
        }
    }

    /// A graph whose first series names `marker` and whose second names `column`.
    fn graph(marker: &str, column: &str) -> Node {
        let mut n = Node::group(NodeId(2), vec![]);
        n.extras_mut().graph = Some(Box::new(GraphSpec {
            series_markers: vec![Some(marker.into())],
            series_columns: vec![None, Some(ColumnDesign { design: column.into(), ..Default::default() })],
            ..Default::default()
        }));
        n
    }

    /// The designs that [`graph`] names for its marker and its columns; `-` for none.
    fn designs_in(n: &Node) -> [String; 2] {
        let extras = n.extras();
        let spec = extras.graph.as_deref().unwrap();
        let named = [spec.series_markers[0].clone(), spec.series_columns[1].as_ref().map(|c| c.design.clone())];
        named.map(|design| design.unwrap_or_else(|| "-".into()))
    }

    fn design(name: &str, art: Node) -> GraphDesign {
        GraphDesign { name: name.into(), art: Arc::new(art) }
    }

    fn square(id: u64, color: Color) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    }

    /// The names of `d`'s graph designs and symbols, in order.
    fn held(d: &Document) -> (Vec<&str>, Vec<&str>) {
        (d.graph_designs.iter().map(|g| g.name.as_str()).collect(), d.symbols.iter().map(|s| s.name.as_str()).collect())
    }

    /// Placed graphs bring in the designs they name and the symbols that the designs' art uses. A
    /// design that draws the same as the document's is shared, also when the file is placed again.
    /// One whose art uses a symbol that comes in under another name is copied under a free name.
    #[test]
    fn editable_placement_brings_in_the_designs_that_graphs_name() {
        let with_designs = |color: Color| {
            let mut d = holding(color, 0, 1);
            let leaf = Node::new(NodeId(910), NodeKind::SymbolInstance { symbol: "Leaf".into(), xf: craft_geom::Affine::IDENTITY });
            d.graph_designs = vec![design("Coin", leaf), design("Dot", square(911, Color::BLACK))];
            d
        };
        let source = with_designs(Color::rgb8(255, 0, 0));
        for (mut target, named, designs, symbols) in [
            (Document::new(10.0, 10.0), ["Coin", "Dot"], vec!["Coin", "Dot"], vec!["Leaf"]),
            (with_designs(Color::BLACK), ["Coin 2", "Dot"], vec!["Coin", "Dot", "Coin 2"], vec!["Leaf", "Leaf 2"]),
        ] {
            for _ in 0..2 {
                let mut art = [graph("Coin", "Dot")];
                adopt(&mut target, &source, &mut art, "file.place").unwrap();
                assert_eq!(designs_in(&art[0]), named);
                assert_eq!(held(&target), (designs.clone(), symbols.clone()));
            }
            let coin = target.graph_designs.iter().find(|g| g.name == named[0]).unwrap();
            let NodeKind::SymbolInstance { symbol, .. } = &coin.art.kind else { panic!("a symbol instance") };
            assert_eq!(Some(symbol.as_str()), symbols.last().copied());
        }
    }

    /// A graph design, a symbol, a pattern or a brush whose art shows an image, and an image on its
    /// own, come in under free names once when the document has others of those names. Placing the
    /// file again uses them, and an image with other pixels gets a name of its own.
    #[test]
    fn placing_again_shares_the_images_that_came_in_under_free_names() {
        let picture = |id: u64| {
            let image = vectorcraft_doc::ImageObject {
                key: "photo".into(),
                width: 1,
                height: 1,
                xf: craft_geom::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            Node::new(NodeId(id), NodeKind::Image(Box::new(image)))
        };
        let photo = |byte: u8| ImageBlob::new("image/png", vec![byte]);
        let with_photo = |byte: u8| {
            let mut d = Document::new(10.0, 10.0);
            d.images.insert("photo".into(), photo(byte));
            d.symbols.push(Symbol { dynamic: false, name: "Leaf".into(), art: Arc::new(picture(900)) });
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(picture(901))]));
            let kind = BrushKind::Scatter(vectorcraft_brush::Scatter { art: picture(902), ..Default::default() });
            vectorcraft_brush::store(&mut d, &[Brush { name: "Nib".into(), kind }]);
            d.graph_designs.push(design("Coin", picture(903)));
            d
        };
        let leaf = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Leaf".into(), xf: craft_geom::Affine::IDENTITY });
        let mut tiled = square(3, Color::BLACK);
        tiled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        let mut brushed = square(4, Color::BLACK);
        brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
        brushed.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
        let counts = |d: &Document| {
            let brushes = vectorcraft_brush::library(d).len();
            [d.images.len(), d.graph_designs.len(), d.symbols.len(), d.patterns.len(), brushes]
        };
        // Each kind of art is placed on its own, so that no other one makes it share its copy.
        let coin = graph("Coin", "Coin");
        for (kind, node) in [("design", coin), ("symbol", leaf), ("pattern", tiled), ("brush", brushed), ("image", picture(5))] {
            let mut target = with_photo(2);
            let mut placed = vec![];
            for _ in 0..2 {
                let mut art = node.clone();
                adopt(&mut target, &with_photo(1), std::slice::from_mut(&mut art), "file.place").unwrap();
                placed.push((art, counts(&target)));
            }
            assert_eq!(placed[0], placed[1], "{kind}: placing again adds nothing");
            assert_eq!(target.images.get("photo 2"), Some(&photo(1)), "{kind}");
            adopt(&mut target, &with_photo(3), &mut [node], "file.place").unwrap();
            assert_eq!((target.images.len(), target.images.get("photo 3")), (3, Some(&photo(3))), "{kind}: other pixels stay apart");
        }
    }

    /// Placed art does not take the document's symbol, brush, image or swatch for one its file lacks: it
    /// names one that the document lacks too, or drops the link of a swatch and keeps the color.
    #[test]
    fn placed_art_does_not_take_the_documents_definitions_for_those_its_file_lacks() {
        let source = Document::new(10.0, 10.0);
        let mut target = holding(Color::BLACK, 1, 2);
        let before = target.clone();
        for time in 1..=2 {
            let mut art = art();
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            assert_eq!(names_in(&art), ["-", "-", "Nib 2", "Leaf 2", "texture 2"], "time {time}");
            let graph = art[1].extras().graph.clone().unwrap();
            let Some(Paint::Solid { color, .. }) = &graph.series_paints[0].fill else { panic!("a solid fill") };
            assert_eq!(*color, Color::rgb8(255, 0, 0), "time {time}");
            assert_eq!(held(&target), held(&before), "time {time}");
            assert_eq!((&target.images, &target.swatches), (&before.images, &before.swatches), "time {time}");
        }
    }

    /// A file whose definitions have names that art of the document gives for ones it lacks brings them in
    /// under other names, wherever that art is, and shares them when it is placed again.
    #[test]
    fn placed_definitions_do_not_fill_names_that_the_documents_art_gives_for_missing_ones() {
        let tiled = || {
            let paint = vectorcraft_doc::pattern::pattern_paint("Tile");
            Node::path(NodeId(6), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(paint, Paint::None, 0.0))
        };
        let mut source = holding(Color::BLACK, 1, 2);
        source.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(901, Color::BLACK))]));
        for place in ["layer", "symbol", "brush"] {
            let mut target = Document::new(10.0, 10.0);
            let own = Node::group(NodeId(9), art().into_iter().chain([tiled()]).map(Arc::new).collect());
            let own_symbols: &[&str] = if place == "symbol" { &["Own"] } else { &[] };
            if place == "symbol" {
                target.symbols.push(Symbol { dynamic: false, name: "Own".into(), art: Arc::new(own) });
            } else if place == "brush" {
                let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art: own, ..Default::default() });
                vectorcraft_brush::store(&mut target, &[Brush { name: "Own".into(), kind }]);
            } else {
                let own = target.reid_with_connectors(&own);
                target.insert(Some(target.layers[0].id), 0, own).unwrap();
            }
            for time in 1..=2 {
                let (mut placed, mut tile) = (art(), [tiled()]);
                adopt(&mut target, &source, &mut placed, "file.place").unwrap();
                adopt(&mut target, &source, &mut tile, "file.place").unwrap();
                let names = names_in(&placed);
                assert_eq!(names[2..], ["Nib 2", "Leaf 2", "texture 2"], "in a {place}, time {time}");
                let Paint::Pattern { pattern, .. } = &tile[0].appearance.fill().unwrap().paint else { panic!("a pattern") };
                assert_eq!(pattern, "Tile 2", "in a {place}, time {time}");
                let symbols: Vec<&str> = own_symbols.iter().copied().chain(["Leaf 2"]).collect();
                assert_eq!(held(&target).1, symbols, "in a {place}, time {time}");
                assert_eq!(target.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Tile 2"], "in a {place}, time {time}");
                assert_eq!(target.images.keys().collect::<Vec<_>>(), ["texture 2"], "in a {place}, time {time}");
            }
        }
    }

    /// A pattern that comes in with a file takes no name that a character style, or a paragraph style for its
    /// characters, gives for a missing pattern, and it is shared when the file is placed again.
    #[test]
    fn a_placed_pattern_does_not_fill_a_name_that_a_text_style_gives_for_a_missing_one() {
        let tile = vectorcraft_doc::pattern::pattern_paint("Tile");
        let mut source = Document::new(10.0, 10.0);
        source.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(901, Color::BLACK))]));
        for (paint, of_paragraphs) in [("fill", false), ("stroke", true)] {
            let attrs = serde_json::Map::from_iter([(paint.to_string(), json!(tile))]);
            let mut target = Document::new(10.0, 10.0);
            if of_paragraphs {
                target.para_styles.push(TextStyleDef { char_attrs: attrs, ..TextStyleDef::new("Tiled", Default::default()) });
            } else {
                target.char_styles.push(TextStyleDef::new("Tiled", attrs));
            }
            for time in 1..=2 {
                let mut placed = [square(6, Color::BLACK)];
                placed[0].appearance.set_fill(tile.clone());
                adopt(&mut target, &source, &mut placed, "file.place").unwrap();
                let fill = placed[0].appearance.fill().map(|fill| fill.paint.clone());
                assert_eq!(fill, Some(vectorcraft_doc::pattern::pattern_paint("Tile 2")), "{paint}, time {time}");
                assert_eq!(target.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Tile 2"], "{paint}, time {time}");
            }
        }
    }

    /// The name that art of one file gets for a symbol, brush or image its file lacks stays free when another
    /// file brings one of the original name, and is given again when the first file is placed again.
    #[test]
    fn a_later_file_does_not_fill_the_names_of_what_an_earlier_one_lacks() {
        let without = Document::new(10.0, 10.0);
        let with = holding(Color::WHITE, 2, 3);
        let mut target = holding(Color::BLACK, 1, 2);
        let files = [(&without, ["Nib 2", "Leaf 2", "texture 2"]), (&with, ["Nib 3", "Leaf 3", "texture 3"])];
        for time in 1..=2 {
            for (file, want) in files {
                let mut placed = art();
                adopt(&mut target, file, &mut placed, "file.place").unwrap();
                assert_eq!(names_in(&placed)[2..], want, "time {time}");
                let own = target.reid_with_connectors(&Node::group(NodeId(9), placed.map(Arc::new).to_vec()));
                target.insert(Some(target.layers[0].id), 0, own).unwrap();
            }
            assert_eq!(held(&target).1, ["Leaf", "Leaf 3"], "time {time}");
        }
    }

    /// The names that the art of one file gives count for the next files too while the document does not
    /// hold that art, whether a file before them had the names of the document looked up or not.
    #[test]
    fn names_that_the_art_of_one_file_gives_are_not_free_for_the_next_one() {
        let shown = Node::new(NodeId(910), NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY });
        let mut first = Document::new(10.0, 10.0);
        first.symbols.push(Symbol { dynamic: false, name: "Star".into(), art: Arc::new(square(900, Color::BLACK)) });
        let without = Document::new(10.0, 10.0);
        let with = holding(Color::BLACK, 1, 2);
        for (looked_up, symbols) in [(true, &["Star", "Leaf 2"][..]), (false, &["Leaf 2"][..])] {
            let mut target = Document::new(10.0, 10.0);
            let mut in_art = NamesInArt::default();
            if looked_up {
                adopt_among(&mut target, &first, &mut [shown.clone()], &mut in_art, "file.place").unwrap();
            }
            assert_eq!(in_art.all.get().is_some(), looked_up, "a symbol that comes in needs the names");
            for (file, want) in [(&without, ["Nib", "Leaf", "texture"]), (&with, ["Nib 2", "Leaf 2", "texture 2"])] {
                let mut placed = art();
                adopt_among(&mut target, file, &mut placed, &mut in_art, "file.place").unwrap();
                assert_eq!(names_in(&placed)[2..], want, "looked up before: {looked_up}");
            }
            assert_eq!(held(&target).1, symbols, "looked up before: {looked_up}");
        }
    }

    /// The paints and brushes that a Shaper group keeps for its edges are those of its file after Expand
    /// Appearance, next to other ones of the document with the same names.
    #[test]
    fn expanded_shaper_groups_keep_the_paints_and_brushes_of_their_file() {
        use vectorcraft_doc::shaper::{EdgeEdit, ShaperSpec};

        let mut target = holding(Color::BLACK, 1, 2);
        target.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(901, Color::BLACK))]));
        let mut within = target.clone();
        let tile = format!("{RESOURCE_PREFIX}a/Tile");
        within.patterns.push(PatternDef::new(&tile, vec![Arc::new(square(902, Color::WHITE))]));
        let mut look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint(&tile), Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.brush_placement) = (Some("Nib".into()), Some("a".into()));
        let edge = EdgeEdit { source: 0, sides: [vec![0], vec![]], anchor: Point::ZERO, erase: false, paint: Some(look) };
        let mut shaper = Node::group(NodeId(8), vec![]);
        shaper.extras_mut().shaper = Some(Box::new(ShaperSpec { edges: vec![edge], ..Default::default() }));

        let mut nodes = [shaper];
        take_file_names(&target, &mut within, &mut nodes);
        adopt(&mut target, &within, &mut nodes, "Expand Appearance").unwrap();
        let look = nodes[0].extras().shaper.as_ref().unwrap().looks().next().unwrap();
        let Paint::Pattern { pattern, .. } = &look.fill().unwrap().paint else { panic!("a pattern") };
        assert_eq!(pattern, "Tile 2");
        assert_eq!(target.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Tile", "Tile 2"]);
        // The file is not at hand, so its brush has no definition: the stroke does not get the document's.
        let stroke = look.stroke().unwrap();
        assert_eq!((stroke.brush.as_deref(), stroke.brush_placement.as_deref()), (Some("Nib 2"), None));
    }

    /// A brush that comes in under another name keeps the random variation it has in its file, which starts
    /// from the name it has there or from the one the file keeps for it.
    #[test]
    fn a_renamed_brush_keeps_the_random_variation_of_its_file() {
        for (kept, want) in [(None, "Nib"), (Some("Pen"), "Pen")] {
            let mut source = holding(Color::BLACK, 1, 2);
            if let Some(seed) = kept {
                vectorcraft_brush::set_seed_name(&mut source, "Nib", seed);
            }
            let mut target = holding(Color::WHITE, 2, 3);
            for time in 1..=2 {
                let mut placed = art();
                adopt(&mut target, &source, &mut placed, "file.place").unwrap();
                assert_eq!(names_in(&placed)[2], "Nib 2", "{want}, time {time}");
                assert_eq!(vectorcraft_brush::seed_name(&target, "Nib 2"), want, "{want}, time {time}");
                assert_eq!(vectorcraft_brush::seed_name(&target, "Nib"), "Nib", "the document's own, {want}, time {time}");
            }
        }
    }

    #[test]
    fn copy_added_preserves_the_brush_seed_name() {
        let mut target = Document::new(10.0, 10.0);
        vectorcraft_brush::store(&mut target, &[]);
        let mut source = holding(Color::BLACK, 1, 2);
        vectorcraft_brush::set_seed_name(&mut source, "Nib", "Pen");
        let [_, _, mut text, _] = art();

        copy_added(&mut target, &source, &mut text);

        assert!(vectorcraft_brush::find(&target, "Nib").is_some());
        assert_eq!(vectorcraft_brush::seed_name(&target, "Nib"), "Pen");
    }

    /// Two files whose brushes differ only in the name their random variation starts from bring in two.
    #[test]
    fn brushes_with_different_seed_names_stay_separate_when_placed_again() {
        let mut first = holding(Color::BLACK, 7, 2);
        assert!(vectorcraft_brush::find(&first, "Nib").unwrap().varies_by_name());
        let mut second = first.clone();
        vectorcraft_brush::set_seed_name(&mut first, "Nib", "Pen");
        vectorcraft_brush::set_seed_name(&mut second, "Nib", "Quill");
        let mut target = Document::new(10.0, 10.0);
        vectorcraft_brush::store(&mut target, &[]);

        for _ in 0..2 {
            let mut placed = art();
            adopt(&mut target, &first, &mut placed, "file.place").unwrap();
            assert_eq!(names_in(&placed)[2], "Nib");
            let mut placed = art();
            adopt(&mut target, &second, &mut placed, "file.place").unwrap();
            assert_eq!(names_in(&placed)[2], "Nib 2");

            let names: Vec<_> = vectorcraft_brush::library(&target).into_iter().map(|brush| brush.name).collect();
            assert_eq!(names, ["Nib", "Nib 2"]);
            assert_eq!(vectorcraft_brush::seed_name(&target, "Nib"), "Pen");
            assert_eq!(vectorcraft_brush::seed_name(&target, "Nib 2"), "Quill");
        }
    }

    /// Art brushes and calligraphic brushes with fixed values have no random variation, so that name does not keep
    /// them apart.
    #[test]
    fn art_brushes_with_different_seed_names_share_a_definition_when_placed_again() {
        for brush in [3, 1] {
            let mut first = holding(Color::BLACK, brush, 2);
            let mut second = first.clone();
            vectorcraft_brush::set_seed_name(&mut first, "Nib", "Pen");
            vectorcraft_brush::set_seed_name(&mut second, "Nib", "Quill");
            let mut target = Document::new(10.0, 10.0);
            vectorcraft_brush::store(&mut target, &[]);

            for _ in 0..2 {
                for source in [&first, &second] {
                    let mut placed = art();
                    adopt(&mut target, source, &mut placed, "file.place").unwrap();
                    assert_eq!(names_in(&placed)[2], "Nib", "default brush {brush}");
                }
                let names: Vec<_> = vectorcraft_brush::library(&target).into_iter().map(|brush| brush.name).collect();
                assert_eq!(names, ["Nib"], "default brush {brush}");
            }
        }
    }

    /// An image whose key is made from its bytes keeps the key, also when art of the document names it
    /// without having it.
    #[test]
    fn an_image_comes_in_under_the_key_of_its_bytes_that_the_documents_art_names() {
        let blob = ImageBlob::new("image/png", vec![7]);
        let key = blob.content_key();
        let [.., mut solid] = art();
        solid.appearance.effects[0].params = json!({"material": {"maps": {"baseColor": {"key": key}}}});
        let mut source = Document::new(10.0, 10.0);
        source.images.insert(key.clone(), blob);
        let mut target = Document::new(10.0, 10.0);
        let own = target.reid_with_connectors(&solid);
        target.insert(Some(target.layers[0].id), 0, own).unwrap();
        let mut placed = [solid];
        adopt(&mut target, &source, &mut placed, "file.place").unwrap();
        assert_eq!(placed[0].appearance.material_texture_keys().next(), Some(key.as_str()));
        assert_eq!(target.images.keys().collect::<Vec<_>>(), [&key]);
    }

    /// Expanded art of a placed file that names a symbol, brush or image its file lacks does not get the
    /// document's of that name, nor one of that name from another file. An image key made from the bytes of
    /// the image is kept.
    #[test]
    fn expanded_art_does_not_take_the_documents_definitions_for_those_its_file_lacks() {
        let shown = |name: &str| Node::new(NodeId(910), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
        let blob = ImageBlob::new("image/png", vec![7]);
        let key = blob.content_key();
        let mut target = holding(Color::BLACK, 1, 2);
        target.images.insert(key.clone(), blob);
        let mut within = target.clone();
        let other = format!("{RESOURCE_PREFIX}b/Leaf");
        within.symbols.push(Symbol { dynamic: false, name: other.clone(), art: Arc::new(square(900, Color::WHITE)) });

        let [.., mut text, mut solid] = art();
        let NodeKind::Text(t) = &mut text.kind else { panic!("type") };
        let path = t.type_path_paint.as_deref_mut().unwrap();
        path.stroke_mut().unwrap().brush_placement = Some("a".into());
        path.effects[0].params["graphics"][0]["symbol"] = json!(format!("{RESOURCE_PREFIX}a/Leaf"));
        let maps = json!({"baseColor": {"key": format!("{RESOURCE_PREFIX}a/texture")}, "roughness": {"key": format!("{RESOURCE_PREFIX}a/{key}")}});
        solid.appearance.effects[0].params = json!({"material": {"maps": maps}});
        let mut nodes = [text, solid, shown("Leaf"), shown(&other)];

        take_file_names(&target, &mut within, &mut nodes);
        adopt(&mut target, &within, &mut nodes, "Expand Appearance").unwrap();

        let [text, solid, own, of_other] = &nodes;
        let NodeKind::Text(t) = &text.kind else { panic!("type") };
        let path = t.type_path_paint.as_deref().unwrap();
        assert_eq!(path.stroke().unwrap().brush.as_deref(), Some("Nib 2"));
        assert_eq!(path.effects[0].params["graphics"][0]["symbol"], "Leaf 2");
        assert_eq!(solid.appearance.material_texture_keys().collect::<Vec<_>>(), ["texture 2", key.as_str()]);
        for (n, want) in [(own, "Leaf"), (of_other, "Leaf 3")] {
            assert!(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == want), "{want}: {:?}", n.kind);
        }
        assert_eq!(held(&target).1, ["Leaf", "Leaf 3"]);
        assert_eq!(target.images.len(), 2);
    }

    /// [`node_names`] visits the same resources as [`refs`].
    #[test]
    fn the_names_read_from_art_are_those_that_placing_changes() {
        use vectorcraft_doc::shaper::{EdgeEdit, ShaperSpec};

        let mut nodes = art().to_vec();
        let mut bars = Node::group(NodeId(6), vec![]);
        let fill = Some(vectorcraft_doc::pattern::pattern_paint("Bars"));
        let series_paints = vec![SeriesPaint { fill, ..Default::default() }];
        bars.extras_mut().graph = Some(Box::new(GraphSpec { series_paints, ..Default::default() }));
        nodes.push(bars);
        nodes.push(Node::new(NodeId(7), NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY }));

        let fill = vectorcraft_doc::pattern::pattern_paint("Tiles");
        let stroke = Paint::Solid { color: Color::BLACK, swatch: Some("Edge Ink".into()), tint: 1.0 };
        let mut look = Appearance::basic(fill, stroke, 1.0);
        look.stroke_mut().unwrap().brush = Some("Quill".into());
        look.effects.push(Effect {
            id: "threeD.extrude".into(),
            params: json!({"graphics": [{"symbol": "Badge"}], "material": {"maps": {"baseColor": {"key": "edge-texture"}}}}),
            visible: true,
        });
        let edge = EdgeEdit { source: 0, sides: [vec![0], vec![]], anchor: Point::ZERO, erase: false, paint: Some(look) };
        let mut shaper = Node::group(NodeId(8), vec![]);
        shaper.extras_mut().shaper = Some(Box::new(ShaperSpec { edges: vec![edge], ..Default::default() }));
        nodes.push(shaper);

        let mut used = Used::default();
        nodes.push(graph("Coin", "Bar"));
        let mut read: [Vec<String>; 5] = Default::default();
        for n in &mut nodes {
            node_names(n, &mut |named| {
                let (kind, name) = match named {
                    ArtName::Image(name) => (0, name),
                    ArtName::Symbol(name) => (1, name),
                    ArtName::Pattern(name) => (2, name),
                    ArtName::Brush(name) => (3, name),
                    ArtName::GraphDesign(name) => (4, name),
                };
                read[kind].push(name.to_owned());
            });
            refs(n, &mut ChangedMasks::default(), &mut |r| used.note(r));
        }
        assert_eq!(read, [used.images, used.symbols, used.patterns, used.brushes, used.graph_designs]);
        assert_eq!(
            read,
            [vec!["texture", "edge-texture"], vec!["Leaf", "Star", "Badge"], vec!["Bars", "Tiles"], vec!["Nib", "Quill"], vec!["Coin", "Bar"]]
        );
        assert_eq!(used.swatches, ["Mesh Ink", "Graph Ink", "Edge Ink"]);
    }

    /// A symbol of the file whose art shows a symbol that the file lacks does not show the document's of
    /// that name. It is found again when the file is placed again.
    #[test]
    fn a_placed_symbol_does_not_show_the_documents_symbol_for_one_its_file_lacks() {
        let shown = |name: &str| Node::new(NodeId(910), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
        let mut source = Document::new(10.0, 10.0);
        source.symbols.push(Symbol { dynamic: false, name: "Card".into(), art: Arc::new(shown("Leaf")) });
        let mut target = holding(Color::BLACK, 1, 2);
        for time in 1..=2 {
            let mut art = [shown("Card")];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            assert!(matches!(&art[0].kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Card"), "time {time}: {:?}", art[0].kind);
            assert_eq!(held(&target).1, ["Leaf", "Card"], "time {time}");
            let card = &target.symbols[1].art.kind;
            assert!(matches!(card, NodeKind::SymbolInstance { symbol, .. } if symbol == "Leaf 2"), "time {time}: {card:?}");
        }
    }

    /// An image key made from the bytes of the image, and the built-in Registration swatch, mean the same
    /// in every document: art keeps them when its file does not hold them.
    #[test]
    fn placed_art_keeps_names_that_mean_the_same_in_every_document() {
        let blob = ImageBlob::new("image/png", vec![7]);
        let key = blob.content_key();
        let mut target = Document::new(10.0, 10.0);
        target.images.insert(key.clone(), blob);
        let [.., mut solid] = art();
        solid.appearance.effects[0].params = json!({"material": {"maps": {"baseColor": {"key": key}}}});
        let marks =
            Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::registration(), Paint::None, 0.0));
        let mut placed = [solid, marks];
        adopt(&mut target, &Document::new(10.0, 10.0), &mut placed, "file.place").unwrap();
        assert_eq!(placed[0].appearance.material_texture_keys().next(), Some(key.as_str()));
        assert!(placed[1].appearance.fill().unwrap().paint.is_registration());
    }

    /// A graph lets go of a design its file lacks when the document has one of that name, and
    /// keeps the name otherwise.
    #[test]
    fn a_placed_graph_does_not_take_the_documents_design_for_one_its_file_lacks() {
        let source = Document::new(10.0, 10.0);
        for (held, want) in [(false, ["Gone", "Gone"]), (true, ["-", "-"])] {
            let mut target = Document::new(10.0, 10.0);
            if held {
                target.graph_designs.push(design("Gone", square(900, Color::BLACK)));
            }
            let mut art = [graph("Gone", "Gone")];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            assert_eq!(designs_in(&art[0]), want);
            assert_eq!(target.graph_designs.len(), usize::from(held));
        }
    }

    /// A design whose name a graph of the document gives for one that the document lacks comes in
    /// under another name, so that graph does not draw with it. It is shared when the file is
    /// placed again. The numbered names that such graphs give are not free either.
    #[test]
    fn a_placed_design_does_not_take_the_name_of_one_the_documents_graphs_lack() {
        let mut source = Document::new(10.0, 10.0);
        source.graph_designs.push(design("Coin", square(900, Color::WHITE)));
        for (own, want) in [(["Coin", "Coin"], "Coin 2"), (["Coin", "Coin 2"], "Coin 3"), (["Coin 2", "Gone"], "Coin")] {
            for place in ["layer", "symbol", "brush"] {
                let mut target = Document::new(10.0, 10.0);
                let own_graph = graph(own[0], own[1]);
                if place == "symbol" {
                    target.symbols.push(Symbol { dynamic: false, name: "Chart".into(), art: Arc::new(own_graph) });
                } else if place == "brush" {
                    let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art: own_graph, ..Default::default() });
                    vectorcraft_brush::store(&mut target, &[Brush { name: "Chart".into(), kind }]);
                } else {
                    target.insert(Some(target.layers[0].id), 0, own_graph).unwrap();
                }
                for _ in 0..2 {
                    let mut art = [graph("Coin", "Coin")];
                    adopt(&mut target, &source, &mut art, "file.place").unwrap();
                    assert_eq!(designs_in(&art[0]), [want, want], "{own:?}, in a {place}");
                    assert_eq!(held(&target).0, [want], "{own:?}, in a {place}");
                }
            }
        }
    }

    /// The free name of a design is no longer than a design's name can be, and the design is
    /// found under it when the file is placed again.
    #[test]
    fn a_design_with_a_long_name_gets_a_free_name_that_fits() {
        let name = "C".repeat(GraphDesign::MAX_NAME);
        let (mut source, mut target) = (Document::new(10.0, 10.0), Document::new(10.0, 10.0));
        source.graph_designs.push(design(&name, square(900, Color::WHITE)));
        target.graph_designs.push(design(&name, square(900, Color::BLACK)));
        for _ in 0..2 {
            let mut art = [graph(&name, &name)];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let [marker, column] = designs_in(&art[0]);
            assert_eq!(marker, column);
            assert_ne!(marker, name);
            assert_eq!(GraphDesign::clean_name(&marker).as_ref(), Some(&marker));
            assert_eq!(target.graph_designs.len(), 2);
            assert_eq!(target.graph_designs[1].name, marker);
        }
    }

    /// Placing fails and leaves the document as it was when the graphs name every numbered variant
    /// of a long name that fits, as designs their file lacks.
    #[test]
    fn placement_refuses_a_design_without_a_free_name_that_fits() {
        let name = "C".repeat(GraphDesign::MAX_NAME);
        let (mut source, mut target) = (Document::new(10.0, 10.0), Document::new(10.0, 10.0));
        source.graph_designs.push(design(&name, square(900, Color::WHITE)));
        target.graph_designs.push(design(&name, square(900, Color::BLACK)));
        let stem = GraphDesign::numbered_stem(&name);
        let naming = |last: usize| {
            let mut named = graph(&name, &name);
            named.extras_mut().graph.as_mut().unwrap().series_markers.extend((2..=last).map(|i| Some(format!("{stem} {i}"))));
            named
        };
        let mut art = [naming(9_998)];
        adopt(&mut target.clone(), &source, &mut art, "file.place").unwrap();
        assert_eq!(designs_in(&art[0]), [format!("{stem} 9999"), format!("{stem} 9999")]);

        let mut art = [naming(9_999)];
        assert!(adopt(&mut target, &source, &mut art, "file.place").is_err());
        assert_eq!((target.graph_designs.len(), designs_in(&art[0])), (1, [name.clone(), name.clone()]));

        // The same design under a numbered name, which no graph names for another, is used.
        target.graph_designs.push(design(&format!("{stem} 10"), square(900, Color::WHITE)));
        art[0].extras_mut().graph.as_mut().unwrap().series_markers.retain(|marker| marker.as_deref() != Some(target.graph_designs[1].name.as_str()));
        adopt(&mut target, &source, &mut art, "file.place").unwrap();
        assert_eq!((target.graph_designs.len(), designs_in(&art[0])), (2, [format!("{stem} 10"), format!("{stem} 10")]));
    }

    /// Two designs that look the same, whose long names are cut to the same start, get a free name
    /// each, and keep one each when the file is placed again.
    #[test]
    fn designs_whose_long_names_start_the_same_stay_apart() {
        let names = ["A", "B"].map(|end| "C".repeat(GraphDesign::MAX_NAME - 1) + end);
        let (mut source, mut target) = (Document::new(10.0, 10.0), Document::new(10.0, 10.0));
        source.graph_designs = names.iter().map(|name| design(name, square(900, Color::WHITE))).collect();
        target.graph_designs = names.iter().map(|name| design(name, square(900, Color::BLACK))).collect();
        let mut place = || {
            let mut art = [graph(&names[0], &names[1])];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            (designs_in(&art[0]), target.graph_designs.len())
        };
        let first = place();
        assert_ne!(first.0[0], first.0[1]);
        assert_eq!(first.1, 4);
        assert_eq!(place(), first);
    }

    /// Type in a font that the document defines as a composite font of its own gets a family of its
    /// own when placing works, and stays as it was when the document's designs would pass the limit.
    #[test]
    fn a_refused_placement_keeps_the_fonts_of_the_placed_type() {
        let mut source = Document::new(10.0, 10.0);
        source.graph_designs.push(design("Coin", square(900, Color::WHITE)));
        let mut text = TextObject::point(Point::ZERO, "Label", Default::default());
        text.runs[0].style.font_family = "Adopt Mix".into();
        let placed = [graph("Coin", "Coin"), Node::new(NodeId(3), NodeKind::Text(Box::new(text)))];

        let mut target = Document::new(10.0, 10.0);
        target.composite_fonts.push(CompositeFont::new("Adopt Mix", "Adopt Mix Part", "Regular"));
        let art = Arc::new(square(900, Color::BLACK));
        target.graph_designs = (1..GraphDesign::MAX).map(|i| GraphDesign { name: format!("Design {i}"), art: art.clone() }).collect();
        let mut nodes = placed.clone();
        adopt(&mut target.clone(), &source, &mut nodes, "file.place").unwrap();
        let NodeKind::Text(text) = &nodes[1].kind else { panic!("type") };
        assert_eq!(text.runs[0].style.font_family, "Adopt Mix 2");

        target.graph_designs.push(GraphDesign { name: "Last".into(), art });
        let mut nodes = placed.clone();
        assert!(adopt(&mut target, &source, &mut nodes, "file.place").is_err());
        assert_eq!(nodes, placed, "the refused art keeps its font family");
    }

    /// Placing fails and leaves the document as it was when its designs would pass the limit.
    #[test]
    fn placement_refuses_more_graph_designs_than_a_document_keeps() {
        let mut source = holding(Color::WHITE, 0, 1);
        source.graph_designs.push(design("Coin", square(900, Color::WHITE)));
        let mut target = Document::new(10.0, 10.0);
        let art = Arc::new(square(900, Color::BLACK));
        target.graph_designs = (1..GraphDesign::MAX).map(|i| GraphDesign { name: format!("Design {i}"), art: art.clone() }).collect();
        let mut fits = target.clone();
        adopt(&mut fits, &source, &mut [graph("Coin", "Coin")], "file.place").unwrap();
        assert_eq!(fits.graph_designs.len(), GraphDesign::MAX);

        target.graph_designs.push(GraphDesign { name: "Last".into(), art });
        let leaf = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Leaf".into(), xf: craft_geom::Affine::IDENTITY });
        assert!(adopt(&mut target, &source, &mut [graph("Coin", "Coin"), leaf], "file.place").is_err());
        assert_eq!((target.graph_designs.len(), target.symbols.len()), (GraphDesign::MAX, 0));
    }

    /// A mesh point that loses its swatch link has tint 1, as every unlinked point has, and keeps
    /// its color. A linked one keeps its tint.
    #[test]
    fn editable_placement_resets_the_tint_of_a_mesh_point_that_loses_its_link() {
        let red = Color::rgb8(255, 0, 0);
        let shown = red.tinted(0.5);
        let source = holding(red, 0, 1);
        for (mut target, swatch, tint) in [(Document::new(10.0, 10.0), Some("Mesh Ink"), 0.5), (holding(Color::BLACK, 0, 1), None, 1.0)] {
            let mut art = art();
            let NodeKind::Mesh(mesh) = &mut art[0].kind else { panic!("a mesh") };
            mesh.points[0].set_paint(&Paint::Solid { color: shown, swatch: Some("Mesh Ink".into()), tint: 0.5 });
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let NodeKind::Mesh(mesh) = &art[0].kind else { panic!("a mesh") };
            assert_eq!(mesh.points[0].paint(), Paint::Solid { color: shown, swatch: swatch.map(str::to_owned), tint });
        }
    }

    /// A black legend fill linked to a swatch stays the legend labels' own when it loses the link,
    /// so a pie with Legends in Wedges does not pick their fill. The default black stays the default.
    #[test]
    fn editable_placement_keeps_a_black_legend_fill_that_loses_its_link() {
        let source = holding(Color::BLACK, 0, 1);
        let linked = Paint::Solid { color: Color::BLACK, swatch: Some("Graph Ink".into()), tint: 1.0 };
        for (fill, picks) in [(linked, false), (Paint::solid(Color::BLACK), true)] {
            let mut target = holding(Color::rgb8(255, 0, 0), 0, 1);
            let mut art = art();
            let graph = art[1].extras_if_any().unwrap().graph.as_deref_mut().unwrap();
            (graph.kind, graph.legend, graph.pie_legend_in_wedges) = (GraphKind::Pie, true, true);
            graph.label_styles.legend = Some(CharStyle { fill, ..Default::default() });
            assert_eq!(graph.picks_legend_fill(), picks, "before placement");
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let graph = art[1].extras().graph.as_deref().unwrap();
            assert_eq!(graph.label_styles.legend.as_ref().unwrap().fill, Paint::solid(Color::BLACK));
            assert_eq!(graph.picks_legend_fill(), picks, "after placement");
        }
    }
}

#[cfg(test)]
mod naming_tests {
    use super::*;
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, NodeId, SymbolSwap};

    const COUNT: usize = 300;

    fn numbered(base: &str, number: usize) -> String {
        if number == 1 { base.to_string() } else { format!("{base} {number}") }
    }

    fn instance(symbol: &str) -> Node {
        Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    #[test]
    fn editable_placement_reuses_the_variant_and_its_renamed_dependencies() {
        let square =
            |color| Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let symbol = |name: &str, art, dynamic| Symbol { name: name.into(), art: Arc::new(art), dynamic };
        let mut source = Document::new(20.0, 20.0);
        source.symbols.extend([
            symbol("Dot", square(Color::BLACK), false),
            symbol("Star", square(Color::WHITE), false),
            symbol("Card", instance("Dot"), true),
            symbol("Card changed", instance("Star"), true),
        ]);
        let variant = SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![], symbol: "Star".into(), scale: [1.0; 2] }] };
        source.set_symbol_variant("Card changed", Some(&variant));
        assert!(source.variant_holds(&source.symbols[3].art, &variant));

        let mut target = Document::new(20.0, 20.0);
        target.symbols.extend([
            symbol("Card", square(Color::BLACK), true),
            symbol("Star", square(Color::BLACK), false),
            symbol("Card changed", instance("Star"), true),
        ]);
        for translation in [(10.0, 12.0), (20.0, 25.0)] {
            let mut source = source.clone();
            let mut art = [instance("Card changed")];
            crate::placed::symbols::fit(&mut source, &mut art, Affine::translate(translation), "file.place").unwrap();
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
            assert_eq!(symbol, "Card changed 2");
            let variant = target.symbol_variant(symbol).expect("the placed instance still uses a dynamic variant");
            assert_eq!(variant.of, "Card 2");
            assert_eq!(variant.swaps[0].symbol, "Star 2");
            let derived = target.symbols.iter().find(|s| s.name == *symbol).unwrap();
            assert!(target.variant_holds(&derived.art, &variant));
            assert!(target.symbol_variant("Card changed").is_none());
            assert_eq!(target.symbols.len(), 7, "repeated placement shares the original adopted definitions");
        }

        // A fitting pass can change the natural size without changing the symbol's stored art.
        let mut fitted = SymbolOptions::of(&source, "Card changed");
        fitted.size = Some((8.0, 5.0));
        fitted.give(&mut source, "Card changed");
        let mut target = Document::new(20.0, 20.0);
        adopt(&mut target, &source, &mut [instance("Card changed")], "file.place").unwrap();
        assert_eq!(SymbolOptions::of(&target, "Card changed"), fitted);
        assert!(target.symbol_variant("Card changed").is_none(), "the base cannot restore this natural size");
    }

    #[test]
    fn a_fitted_symbol_keeps_its_effect_when_the_original_variant_cannot_rebuild_it() {
        let square =
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut blurred = square.clone();
        blurred.appearance.effects.push(vectorcraft_doc::Effect {
            id: "blur.gaussian".into(),
            params: serde_json::json!({"radius": 2}),
            visible: true,
        });
        let base = Arc::new(Node::group(NodeId(5), vec![Arc::new(instance("Dot")), Arc::new(blurred)]));
        let variant = SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![0], symbol: "Star".into(), scale: [1.0; 2] }] };
        let mut source = Document::new(20.0, 20.0);
        source.symbols.extend([
            Symbol { name: "Dot".into(), art: Arc::new(square.clone()), dynamic: false },
            Symbol { name: "Star".into(), art: Arc::new(square), dynamic: false },
            Symbol { name: "Card".into(), art: base.clone(), dynamic: true },
        ]);
        let changed = source.art_with_swaps(&base, &variant.swaps);
        source.symbols.push(Symbol { name: "Card changed".into(), art: changed, dynamic: true });
        source.set_symbol_variant("Card changed", Some(&variant));

        let mut art = [instance("Card changed")];
        crate::placed::symbols::fit(&mut source, &mut art, Affine::scale(2.0), "file.place").unwrap();
        let mut target = Document::new(40.0, 40.0);
        adopt(&mut target, &source, &mut art, "file.place").unwrap();
        let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
        let copy = target.symbols.iter().find(|s| s.name == *symbol).unwrap();
        assert_eq!(copy.art.children().unwrap()[1].appearance.effects[0].params["radius"].as_f64(), Some(4.0));
        assert!(target.symbol_variant(symbol).is_none(), "the base with the smaller blur cannot rebuild this art");
    }

    /// A placed variant stays one when a connector in its art goes to the port of a replacement of another size,
    /// and an object on that connector moves with it.
    #[test]
    fn a_placed_variant_with_a_connector_to_its_replacement_stays_a_variant() {
        use craft_geom::{Point, Vec2};
        use vectorcraft_doc::connector::{Binding, Connector, Port, Route};
        use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath, place, place_along};
        let square = |half: f64| {
            let art = shapes::rectangle(Rect::new(-half, -half, half, half));
            Node::path(NodeId(1), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let route = |x: f64| Route::Straight.path(Point::new(x, 0.0), Point::new(90.0, 0.0), Vec2::ZERO, Vec2::ZERO);
        let dot = instance("Dot");
        let mut wire = Node::path(NodeId(2), route(50.0), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        let start = Some(Binding { object: dot.id, port: Port::Right });
        wire.extras_mut().connector = Some(Connector { route: Route::Straight, start, end: None, keep_copied_route: false });
        let mut mark = square(2.0);
        mark.id = NodeId(3);
        let on_path = ObjectsOnPath::new(wire.id, &[&mark], CENTER, 0.0);
        let mut along = Node::group(NodeId(4), vec![Arc::new(wire), Arc::new(mark)]);
        along.extras_mut().objects_on_path = Some(Box::new(on_path));
        let mut source = Document::new(20.0, 20.0);
        place(&mut along, &source.symbol_boxes());
        let base = Arc::new(Node::group(NodeId(5), vec![Arc::new(dot), Arc::new(along)]));
        let variant = SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![0], symbol: "Star".into(), scale: [1.0; 2] }] };
        source.symbols.extend([
            Symbol { name: "Dot".into(), art: Arc::new(square(50.0)), dynamic: false },
            Symbol { name: "Star".into(), art: Arc::new(square(25.0)), dynamic: false },
            Symbol { name: "Card".into(), art: base.clone(), dynamic: true },
        ]);
        let mut changed = source.art_with_swaps(&base, &variant.swaps);
        let along = Arc::make_mut(&mut Arc::make_mut(&mut changed).children_mut().unwrap()[1]);
        let before = along.clone();
        *Arc::make_mut(&mut along.children_mut().unwrap()[0]).path_data_mut().unwrap() = route(25.0);
        place_along(&before, along, &source.symbol_boxes(), Affine::scale_non_uniform(2.0, 1.0));
        source.symbols.push(Symbol { name: "Card changed".into(), art: changed, dynamic: true });
        source.set_symbol_variant("Card changed", Some(&variant));
        for name in ["Card", "Card changed"] {
            crate::symbols::set_natural_size(&mut source, name, Some((40.0, 20.0)));
        }

        let mut target = Document::new(20.0, 20.0);
        let mut art = [instance("Card changed")];
        adopt(&mut target, &source, &mut art, "file.place").unwrap();
        let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
        assert_eq!(target.symbol_variant(symbol).map(|v| v.of), Some("Card".into()));
        let placed = target.symbols.iter().find(|s| s.name == *symbol).unwrap();
        let along = placed.art.children().unwrap()[1].children().unwrap();
        let ends = |path: &craft_geom::PathData| path.subpaths[0].anchors.iter().map(|a| a.p.x).collect::<Vec<_>>();
        assert_eq!(ends(along[0].path_data().unwrap()), [25.0, 90.0]);
        let middle = along[1].geometric_bounds().unwrap().center();
        assert!(middle.distance(Point::new(25.0, 0.0)) < 1e-6, "the object starts the connector: {middle:?}");

        let assert_ordinary = |source: &Document| {
            let mut target = Document::new(20.0, 20.0);
            let mut art = [instance("Card changed")];
            adopt(&mut target, source, &mut art, "file.place").unwrap();
            let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
            assert_eq!(target.symbol_variant(symbol), None);
        };

        // The base symbol does not give a route that ends off the port.
        let art = &mut source.symbols.iter_mut().find(|s| s.name == "Card changed").unwrap().art;
        let along = Arc::make_mut(&mut Arc::make_mut(art).children_mut().unwrap()[1]);
        *Arc::make_mut(&mut along.children_mut().unwrap()[0]).path_data_mut().unwrap() = route(40.0);
        assert_ordinary(&source);

        // Both routes meet the same port on an unchanged object.
        let mut fixed = square(50.0);
        fixed.id = NodeId(6);
        let fixed = Arc::new(fixed);
        for name in ["Card", "Card changed"] {
            let art = &mut source.symbols.iter_mut().find(|s| s.name == name).unwrap().art;
            let children = Arc::make_mut(art).children_mut().unwrap();
            let mut wire = (*children[1].children().unwrap()[0]).clone();
            wire.extras_mut().connector.as_mut().unwrap().start = Some(Binding { object: fixed.id, port: Port::Right });
            let mut path = route(50.0);
            if name == "Card" {
                path.subpaths[0].anchors[0].h_out.y += 20.0;
            }
            *wire.path_data_mut().unwrap() = path;
            children[1] = Arc::new(wire);
            children.push(fixed.clone());
        }
        assert_ordinary(&source);

        // The base route ends off that port. The port does not move with a symbol, so the connector stays there.
        let mut set_base_route = |x: f64| {
            let art = &mut source.symbols.iter_mut().find(|s| s.name == "Card").unwrap().art;
            let wire = &mut Arc::make_mut(art).children_mut().unwrap()[1];
            *Arc::make_mut(wire).path_data_mut().unwrap() = route(x);
            source.clone()
        };
        assert_ordinary(&set_base_route(60.0));

        // With the same route in both, the symbol stays a variant.
        let source = set_base_route(50.0);
        let mut target = Document::new(20.0, 20.0);
        let mut art = [instance("Card changed")];
        adopt(&mut target, &source, &mut art, "file.place").unwrap();
        let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
        assert_eq!(target.symbol_variant(symbol).map(|v| v.of), Some("Card".into()));
    }

    /// A placed variant stays one when a replacement turns an object about the port that a connector is attached
    /// to, which changes the shape of that connector and not its ends.
    #[test]
    fn a_placed_variant_with_a_connector_to_a_turned_object_stays_a_variant() {
        use craft_geom::{Point, Vec2};
        use vectorcraft_doc::connector::{Binding, Connector, Port, Route};
        use vectorcraft_doc::objects_on_path::{ObjectsOnPath, place, place_along};
        const RIGHT_MIDDLE: u8 = 5;
        let square = |half: f64| {
            let art = shapes::rectangle(Rect::new(-half, -half, half, half));
            Node::path(NodeId(1), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let wire = |id, route, path, start, end| {
            let mut wire = Node::path(id, path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
            wire.extras_mut().connector = Some(Connector { route, start, end, keep_copied_route: false });
            wire
        };
        let pin = Symbol { name: "Pin".into(), art: Arc::new(square(2.0)), dynamic: false };
        let mut measured = Document::new(20.0, 20.0);
        measured.symbols.push(pin.clone());
        let boxes = measured.symbol_boxes();
        let guide_route = |x: f64| Route::Straight.path(Point::new(0.0, -100.0), Point::new(x, 0.0), Vec2::ZERO, Vec2::ZERO);
        let on_mark = Binding { object: NodeId(3), port: Port::Right };
        let curve = |along: &Node| {
            let (port, dir) = on_mark.resolve_on(&along.children().unwrap()[1], &boxes).unwrap();
            assert!(port.distance(Point::new(0.0, -100.0)) < 1e-6, "the mark turns about its port: {port:?}");
            Route::Curved.path(port, Point::new(-80.0, -60.0), dir, Vec2::ZERO)
        };
        let dot = instance("Dot");
        let guide = wire(NodeId(2), Route::Straight, guide_route(50.0), None, Some(Binding { object: dot.id, port: Port::Right }));
        let mut mark = instance("Pin");
        mark.id = NodeId(3);
        let on_path = ObjectsOnPath::new(guide.id, &[&mark], RIGHT_MIDDLE, 0.0);
        let mut along = Node::group(NodeId(4), vec![Arc::new(guide), Arc::new(mark)]);
        along.extras_mut().objects_on_path = Some(Box::new(on_path));
        place(&mut along, &boxes);
        let own = curve(&along);
        let to_mark = wire(NodeId(6), Route::Curved, own.clone(), Some(on_mark), None);
        let base = Arc::new(Node::group(NodeId(5), vec![Arc::new(dot), Arc::new(along.clone()), Arc::new(to_mark)]));
        let variant = SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![0], symbol: "Star".into(), scale: [1.0; 2] }] };
        let mut source = Document::new(20.0, 20.0);
        source.symbols.extend([
            pin,
            Symbol { name: "Dot".into(), art: Arc::new(square(50.0)), dynamic: false },
            Symbol { name: "Star".into(), art: Arc::new(square(25.0)), dynamic: false },
            Symbol { name: "Card".into(), art: base.clone(), dynamic: true },
        ]);
        let mut changed = source.art_with_swaps(&base, &variant.swaps);
        let mut turned = along.clone();
        *Arc::make_mut(&mut turned.children_mut().unwrap()[0]).path_data_mut().unwrap() = guide_route(25.0);
        place_along(&along, &mut turned, &boxes, Affine::IDENTITY);
        let bent = curve(&turned);
        assert_ne!(bent, own);
        let children = Arc::make_mut(&mut changed).children_mut().unwrap();
        children[1] = Arc::new(turned);
        *Arc::make_mut(&mut children[2]).path_data_mut().unwrap() = bent.clone();
        source.symbols.push(Symbol { name: "Card changed".into(), art: changed, dynamic: true });
        source.set_symbol_variant("Card changed", Some(&variant));

        let mut target = Document::new(20.0, 20.0);
        let mut art = [instance("Card changed")];
        adopt(&mut target, &source, &mut art, "file.place").unwrap();
        let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
        assert_eq!(target.symbol_variant(symbol).map(|v| v.of), Some("Card".into()));
        let placed = target.symbols.iter().find(|s| s.name == *symbol).unwrap();
        assert_eq!(placed.art.children().unwrap()[2].path_data(), Some(&bent));
    }

    #[test]
    fn repeated_placement_reuses_a_base_that_draws_its_own_changed_variant() {
        let square =
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut source = Document::new(20.0, 20.0);
        source.symbols.extend([
            Symbol { name: "Star".into(), art: Arc::new(square.clone()), dynamic: false },
            Symbol { name: "Card".into(), art: Arc::new(instance("Changed")), dynamic: true },
            Symbol { name: "Changed".into(), art: Arc::new(instance("Star")), dynamic: true },
        ]);
        let variant = SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![], symbol: "Star".into(), scale: [1.0; 2] }] };
        source.set_symbol_variant("Changed", Some(&variant));
        assert!(source.variant_holds(&source.symbols[2].art, &variant));

        let mut target = Document::new(20.0, 20.0);
        target.symbols.extend(["Card", "Changed"].into_iter().map(|name| Symbol { name: name.into(), art: Arc::new(square.clone()), dynamic: true }));
        for _ in 0..2 {
            let mut art = [instance("Card")];
            adopt(&mut target, &source, &mut art, "file.place").unwrap();
            let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
            assert_eq!(symbol, "Card 2");
            assert_eq!(target.symbol_variant("Changed 2").unwrap().of, "Card 2");
            assert_eq!(target.symbols.len(), 5, "both definitions are reused together");
        }
    }

    /// A source document with `symbols` and `patterns`, in which each of `variants` is a variant of
    /// `Card` whose object at the root shows another symbol.
    fn looped(symbols: &[(&str, Node)], patterns: &[(&str, Node)], variants: &[(&str, &str)]) -> Document {
        let mut source = Document::new(20.0, 20.0);
        source.symbols.extend(symbols.iter().map(|(name, art)| Symbol {
            name: (*name).into(),
            art: Arc::new(art.clone()),
            dynamic: *name == "Card",
        }));
        source.patterns.extend(patterns.iter().map(|(name, art)| PatternDef::new(name, vec![Arc::new(art.clone())])));
        for (name, shown) in variants {
            let symbol = source.symbols.iter_mut().find(|symbol| symbol.name == *name).unwrap();
            symbol.dynamic = true;
            let art = symbol.art.clone();
            let variant = SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![], symbol: (*shown).into(), scale: [1.0; 2] }] };
            source.set_symbol_variant(name, Some(&variant));
            assert!(source.variant_holds(&art, &variant), "{name} is a valid variant");
        }
        source
    }

    /// Symbols that use each other through a third symbol, a pattern or two variants of one symbol
    /// are copied by the first placement and reused by the next ones. When one of the copies has
    /// changed, the next placement makes new copies of them all, and the one after it reuses those.
    #[test]
    fn repeated_placement_reuses_definitions_that_use_each_other() {
        let square = |paint| Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(paint, Paint::None, 0.0));
        let (star, dot) = (square(Paint::solid(Color::BLACK)), square(Paint::solid(Color::WHITE)));
        let tiled = square(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() });
        let pair = Node::group(NodeId(1), vec![Arc::new(instance("Changed")), Arc::new(instance("Other"))]);
        let through_symbol = looped(
            &[("Star", star.clone()), ("Card", instance("Middle")), ("Middle", instance("Changed")), ("Changed", instance("Star"))],
            &[],
            &[("Changed", "Star")],
        );
        let through_pattern = looped(
            &[("Star", star.clone()), ("Card", instance("Middle")), ("Middle", tiled), ("Changed", instance("Star"))],
            &[("Tile", instance("Changed"))],
            &[("Changed", "Star")],
        );
        let two_variants = looped(
            &[
                ("Star", star.clone()),
                ("Dot", dot),
                ("Card", instance("Middle")),
                ("Middle", pair),
                ("Changed", instance("Star")),
                ("Other", instance("Dot")),
            ],
            &[],
            &[("Changed", "Star"), ("Other", "Dot")],
        );
        for (what, source, variants) in [
            ("a third symbol", through_symbol, &["Changed"][..]),
            ("a pattern", through_pattern, &["Changed"]),
            ("two variants", two_variants, &["Changed", "Other"]),
        ] {
            let mut target = Document::new(20.0, 20.0);
            let taken = ["Card", "Middle", "Changed", "Other"].map(|name| Symbol { name: name.into(), art: Arc::new(star.clone()), dynamic: true });
            target.symbols.extend(taken);
            target.patterns.push(PatternDef::new("Tile", vec![Arc::new(star.clone())]));
            let place = |target: &mut Document| {
                let mut art = [instance("Card")];
                adopt(target, &source, &mut art, "file.place").unwrap();
                let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
                (symbol.clone(), target.symbols.len(), target.patterns.len())
            };
            let first = place(&mut target);
            assert_eq!(first.0, "Card 2", "{what}");
            for name in variants {
                assert_eq!(target.symbol_variant(&format!("{name} 2")).unwrap().of, "Card 2", "{what}");
            }
            assert_eq!(place(&mut target), first, "{what}: the copies are reused");

            let middle = target.symbols.iter_mut().find(|symbol| symbol.name == "Middle 2").unwrap();
            middle.art = Arc::new(Node::group(NodeId(1), vec![middle.art.clone()]));
            let second = place(&mut target);
            assert_eq!(second.0, "Card 3", "{what}: a changed copy is not reused");
            for name in variants {
                assert_eq!(target.symbol_variant(&format!("{name} 3")).unwrap().of, "Card 3", "{what}");
            }
            assert_eq!(place(&mut target), second, "{what}: the new copies are reused");
        }
    }

    /// Places an instance of symbol `Card` of `source` in `target`, and gives the name that the symbol
    /// has there and how many symbols and graph designs `target` holds then.
    fn place_card(target: &mut Document, source: &Document) -> (String, usize, usize) {
        let mut art = [instance("Card")];
        adopt(target, source, &mut art, "file.place").unwrap();
        let NodeKind::SymbolInstance { symbol, .. } = &art[0].kind else { panic!("an instance") };
        (symbol.clone(), target.symbols.len(), target.graph_designs.len())
    }

    /// A document whose symbols `Card`, `Middle` and `Changed` are not those of a placed file.
    fn with_other_symbols(art: &Node) -> Document {
        let mut target = Document::new(20.0, 20.0);
        let taken = ["Card", "Middle", "Changed"].map(|name| Symbol { name: name.into(), art: Arc::new(art.clone()), dynamic: true });
        target.symbols.extend(taken);
        target
    }

    /// A symbol of a loop whose name is free in the document takes it, so the others get new copies
    /// that use it, although older copies of them all are there. The next placement reuses the new ones.
    #[test]
    fn a_loop_with_a_free_name_is_copied_under_it_and_then_reused() {
        let star =
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let source = looped(
            &[("Star", star.clone()), ("Card", instance("Middle")), ("Middle", instance("Changed")), ("Changed", instance("Star"))],
            &[],
            &[("Changed", "Star")],
        );
        let mut target = with_other_symbols(&star);
        assert_eq!(place_card(&mut target, &source).0, "Card 2");
        target.symbols.retain(|symbol| symbol.name != "Middle");

        let copied = place_card(&mut target, &source);
        assert_eq!(copied.0, "Card 3");
        let shown = |name: &str| {
            let NodeKind::SymbolInstance { symbol, .. } = &target.symbol(name).unwrap().art.kind else { panic!("an instance") };
            symbol.clone()
        };
        assert_eq!([shown("Card 3"), shown("Middle")], ["Middle", "Changed 3"]);
        assert_eq!(target.symbol_variant("Changed 3").unwrap().of, "Card 3");
        assert_eq!(place_card(&mut target, &source), copied);
    }

    /// Two designs of a loop that look the same, whose long names are cut to the same start, do not
    /// become one design of the document.
    #[test]
    fn designs_of_a_loop_do_not_share_one_copy() {
        let star =
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let names = ["A", "B"].map(|end| "C".repeat(GraphDesign::MAX_NAME - 1) + end);
        let graph = |names: [&String; 2]| {
            let mut n = Node::group(NodeId(2), vec![]);
            n.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: names.map(|name| Some(name.clone())).to_vec(), ..Default::default() }));
            n
        };
        let mut source = looped(
            &[("Star", star.clone()), ("Card", instance("Middle")), ("Middle", graph([&names[0], &names[1]])), ("Changed", instance("Star"))],
            &[],
            &[("Changed", "Star")],
        );
        let designs =
            |art: &Node| -> Vec<GraphDesign> { names.iter().map(|name| GraphDesign { name: name.clone(), art: Arc::new(art.clone()) }).collect() };
        source.graph_designs = designs(&instance("Changed"));
        let mut target = with_other_symbols(&star);
        target.graph_designs = designs(&star);

        let first = place_card(&mut target, &source);
        assert_eq!((first.0.as_str(), first.2), ("Card 2", 4));
        assert_eq!(place_card(&mut target, &source), first);

        let shared = target.graph_designs[2].name.clone();
        let middle = target.symbols.iter_mut().find(|symbol| symbol.name == "Middle 2").unwrap();
        middle.art = Arc::new(graph([&shared, &shared]));
        let second = place_card(&mut target, &source);
        assert_eq!((second.0.as_str(), second.2), ("Card 3", 6));
        assert_eq!(place_card(&mut target, &source), second);
    }

    /// A file with symbols `Star`, `Star 2`… of a square in `color`, or, `nested`, of an instance of
    /// symbol `Base` with that square; and an instance of each.
    fn file(color: Color, nested: bool) -> (Document, Vec<Node>) {
        let mut d = Document::new(10.0, 10.0);
        let square =
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let mut add = |name: String, art: Node| d.symbols.push(Symbol { name, art: Arc::new(art), dynamic: false });
        if nested {
            add("Base".into(), square.clone());
        }
        let mut art = vec![];
        for i in 1..=COUNT {
            let name = numbered("Star", i);
            art.push(instance(&name));
            add(name, if nested { instance("Base") } else { square.clone() });
        }
        (d, art)
    }

    /// Placing files whose symbol names all clash reads each name a few times, not once for each
    /// symbol, both when the symbols differ and when they show a symbol that differs. Placing one
    /// again uses the symbols it brought.
    #[test]
    fn naming_clashing_symbols_reads_each_name_a_few_times() {
        let (red, blue, green) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255), Color::rgb8(0, 255, 0));
        for nested in [false, true] {
            let mut target = Document::new(10.0, 10.0);
            let per_file = COUNT + usize::from(nested);
            // The number that a clashing `Star`, and any other clashing name, gets.
            for (time, (color, files, star, other)) in
                [(red, 1, 1, 1), (blue, 2, COUNT + 1, 2), (blue, 2, COUNT + 1, 2), (green, 3, COUNT + 2, 3)].into_iter().enumerate()
            {
                let (source, mut art) = file(color, nested);
                NAMES_READ.set(0);
                adopt(&mut target, &source, &mut art, "file.place").unwrap();
                let (read, held) = (NAMES_READ.get(), target.symbols.len());
                assert_eq!(held, files * per_file, "nested {nested}, time {time}");
                assert!(read < 10 * (held + per_file), "nested {nested}, time {time}: read {read} names for {held} symbols");
                assert_eq!(art.len(), COUNT);
                for (i, n) in art.iter().enumerate() {
                    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { panic!("an instance") };
                    let want = if i == 0 { numbered("Star", star) } else { numbered(&numbered("Star", i + 1), other) };
                    assert_eq!(*symbol, want, "nested {nested}, time {time}");
                }
            }
        }
    }

    /// Art that uses the document's own symbol and pattern still uses them after it takes the names of
    /// placed files, also when they hold a Template Repeater whose unnamed source draws a variant.
    #[test]
    fn art_with_file_names_shares_the_documents_own_resources_that_hold_a_variant() {
        use vectorcraft_doc::repeater::RepeaterGeometry;
        use vectorcraft_doc::{RepeatKind, RepeatSpec, SymbolVariant};

        let square = |id: u64, fill: Paint| {
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(fill, Paint::None, 0.0))
        };
        let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut spec = RepeatSpec::repeater(vec![Arc::new(instance("Card variant"))], Arc::new(square(2, red())));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        let repeater = Node::new(NodeId(3), NodeKind::Repeat(spec));
        let mut d = Document::new(10.0, 10.0);
        for (name, art) in [("Card", square(1, red())), ("Card variant", square(1, red())), ("Holder", repeater.clone())] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        d.set_symbol_variant("Card variant", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
        d.patterns.push(PatternDef::new("Tiles", vec![Arc::new(repeater)]));

        let mut art = [instance("Holder"), square(4, vectorcraft_doc::pattern::pattern_paint("Tiles"))];
        let mut within = d.clone();
        take_file_names(&d, &mut within, &mut art);
        adopt(&mut d, &within, &mut art, "Expand Appearance").unwrap();

        assert_eq!(d.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Card", "Card variant", "Holder"]);
        assert_eq!(d.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Tiles"]);
        assert!(matches!(&art[0].kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Holder"));
        assert!(matches!(&art[1].appearance.fill().unwrap().paint, Paint::Pattern { pattern, .. } if pattern == "Tiles"));
    }

    /// A new definition takes the place of the first held one with its name, and the others keep their
    /// order. Of two new ones with one name, the last counts. Each name is read once at most, and none
    /// of the held ones after the last match.
    #[test]
    fn new_definitions_take_the_place_of_the_first_with_their_name() {
        /// The definitions left to add, and the number of names read.
        fn put(held: &mut [(&'static str, i32)], new: &[(&'static str, i32)]) -> (Vec<(&'static str, i32)>, usize) {
            let reads = std::cell::Cell::new(0);
            let added = replace_named(held.iter_mut(), new.to_vec(), |def| {
                reads.set(reads.get() + 1);
                def.0
            });
            (added, reads.get())
        }
        let mut held = [("Star", 1), ("Moon", 2), ("Star", 3), ("Sun", 4)];
        let new = [("Nova", 5), ("Star", 6), ("Comet", 7), ("Nova", 8), ("Sun", 9), ("Sun", 10)];
        assert_eq!(put(&mut held, &new), (vec![("Nova", 8), ("Comet", 7)], 10));
        assert_eq!(held, [("Star", 6), ("Moon", 2), ("Star", 3), ("Sun", 10)]);

        assert_eq!(put(&mut held, &[("Moon", 11)]), (vec![], 3));
        assert_eq!(held, [("Star", 6), ("Moon", 11), ("Star", 3), ("Sun", 10)]);

        assert_eq!(put(&mut held, &[]), (vec![], 0));
    }

    /// The same for the designs that a graph names and for images, whose copies are found again too.
    #[test]
    fn naming_clashing_designs_and_images_reads_each_name_a_few_times() {
        let designs = |i: u8| {
            let mut d = Document::new(10.0, 10.0);
            let look = Appearance::basic(Paint::solid(Color::rgb8(i, 0, 0)), Paint::None, 0.0);
            let art = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), look));
            d.graph_designs = (1..=COUNT).map(|i| GraphDesign { name: numbered("Star", i), art: art.clone() }).collect();
            let mut graph = Node::group(NodeId(2), vec![]);
            let series_markers = d.graph_designs.iter().map(|g| Some(g.name.clone())).collect();
            graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers, ..Default::default() }));
            (d, vec![graph])
        };
        let images = |i: u8| {
            let mut d = Document::new(10.0, 10.0);
            let mut art = vec![];
            for n in 1..=COUNT {
                let key = numbered("Star", n);
                d.images.insert(key.clone(), ImageBlob::new("image/png", vec![i]));
                let image = vectorcraft_doc::ImageObject {
                    key,
                    width: 1,
                    height: 1,
                    xf: Affine::IDENTITY,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                art.push(Node::new(NodeId(1), NodeKind::Image(Box::new(image))));
            }
            (d, art)
        };
        type SourceFile<'a> = &'a dyn Fn(u8) -> (Document, Vec<Node>);
        let sources: [(&str, SourceFile<'_>); 2] = [("designs", &designs), ("images", &images)];
        for (kind, file) in sources {
            let mut target = Document::new(10.0, 10.0);
            // The look of the file, the looks placed so far, and the number that a clashing `Star`, and
            // any other clashing name, gets.
            let placements = [(1, 1, 1, 1), (2, 2, COUNT + 1, 2), (2, 2, COUNT + 1, 2), (3, 3, COUNT + 2, 3)];
            for (time, (look, files, star, other)) in placements.into_iter().enumerate() {
                let (source, mut art) = file(look);
                NAMES_READ.set(0);
                adopt(&mut target, &source, &mut art, "file.place").unwrap();
                let (read, held) = (NAMES_READ.get(), target.graph_designs.len() + target.images.len());
                assert_eq!(held, files * COUNT, "{kind}, time {time}");
                assert!(read < 10 * (held + COUNT), "{kind}, time {time}: read {read} names for {held} {kind}");
                let names: Vec<String> = match &art[0].extras().graph {
                    Some(graph) => graph.series_markers.iter().flatten().cloned().collect(),
                    None => art.iter().filter_map(|n| if let NodeKind::Image(image) = &n.kind { Some(image.key.clone()) } else { None }).collect(),
                };
                let want = (1..=COUNT).map(|i| if i == 1 { numbered("Star", star) } else { numbered(&numbered("Star", i), other) });
                assert_eq!(names, want.collect::<Vec<_>>(), "{kind}, time {time}");
            }
        }
    }

    /// The first definition with a name counts, the original goes before its variants, and those
    /// go by number. A variant that is an incoming name, or that `unique_name` does not write, is
    /// not used.
    #[test]
    fn a_match_is_the_original_or_its_lowest_free_numbered_variant() {
        let definitions =
            [("Star", 0), ("Star 10", 1), ("Star 3", 1), ("Star 3", 2), ("Star 2", 3), ("Star 04", 4), ("Star x", 4), ("Star 1", 4), ("Star 3 2", 5)];
        let used = ["Star".to_string(), "Star 2".to_string(), "Star 3".to_string()];
        let find = |used: &[String], base: &str, look: i32| {
            let definitions = Definitions::new(definitions.iter().map(|(name, other)| (*name, other)));
            matching_name(base, base, &Held::new(&definitions, used.iter()), |other| *other == look)
        };
        assert_eq!(find(&used, "Star", 0).as_deref(), Some("Star"));
        assert_eq!(find(&used, "Star", 1).as_deref(), Some("Star 10"));
        assert_eq!(find(&used[..1], "Star", 1).as_deref(), Some("Star 3"));
        assert_eq!(find(&used, "Star 3", 5).as_deref(), Some("Star 3 2"));
        for (base, look) in [("Star", 2), ("Star", 3), ("Star", 4), ("Star", 5), ("Nova", 0)] {
            assert_eq!(find(&used, base, look), None, "{base}, {look}");
        }
    }
}
