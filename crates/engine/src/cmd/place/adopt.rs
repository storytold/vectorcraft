//! Resources placed art brings along: the images, symbols, pattern swatches, colour swatches and
//! brushes it uses (also through symbol, pattern and brush art and through tint swatches) and the
//! graph designs its graphs name, with what their art uses, join the document. A name the document
//! already uses for something different gets a free variant (`Star 2`, `pdf-image-1 2`…) and the
//! art's references follow; a colour linked to a swatch the document defines differently keeps its
//! colour, unlinked, and a graph lets go of a design that its file lacks and the document has. Text
//! styles are left as they are: the art carries its own formatting.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vectorcraft_brush::{Brush, BrushKind};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::{
    AppearanceItem, CompositeFont, Document, GraphDesign, GraphSpec, ImageBlob, Node, NodeKind, PatternDef, PlacedDocument, Symbol,
};

use super::super::Result;
use super::super::clipboard::SymbolOptions;
use super::super::clipboard::resources::{numbered_swatch_copy, numbered_swatch_name};
use super::super::compositefonts::{CompositeImport, node_families, plan_import};
use super::super::links::{SpotPlates, document_plate_usage, mapped_plate_names, rename_image_plates};
use super::unique_name;

/// Visit `n` and every descendant (children and opacity-mask art) mutably.
pub(super) fn each_mut(n: &mut Node, f: &mut impl FnMut(&mut Node)) {
    f(n);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        each_mut(Arc::make_mut(&mut m.art), f);
    }
    if let Some(ch) = n.children_mut() {
        for c in ch {
            each_mut(Arc::make_mut(c), f);
        }
    }
}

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

/// The brushes of the strokes of `appearance`, and the symbols and material textures of its effects.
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

/// Every resource reference in `n` and its descendants.
fn refs(n: &mut Node, f: &mut impl FnMut(Ref)) {
    each_mut(n, &mut |n| {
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

// Images, symbols, patterns, brushes, swatches, rewritten embedded rasters, and graph designs.
type ResourceNames<'a> = [&'a Renames; 7];

fn image_names<'a>(key: &str, embedded: bool, images: &'a Renames, rasters: &'a Renames) -> &'a Renames {
    if embedded && rasters.contains_key(key) { rasters } else { images }
}

/// Names in `dst` for the `used` definitions of `src`: the same name when `dst` has none
/// (copied) or one that is the `same` (shared), else a free variant (copied).
fn names<'a, T>(
    used: impl Iterator<Item = &'a String> + Clone,
    src: &Definitions<'_, T>,
    dst: &Definitions<'_, T>,
    same: impl Fn(&T, &T) -> bool,
) -> Renames {
    let mut out = Renames::new();
    let mut claimed: BTreeSet<String> = used.clone().cloned().collect();
    for name in used {
        let Some(d) = src.get(name) else { continue };
        let entry = match dst.get(name) {
            None => (Some(name.clone()), true),
            Some(e) if same(e, d) => (Some(name.clone()), false),
            Some(_) => (Some(free_name(name, &mut claimed, dst)), true),
        };
        out.insert(name.clone(), entry);
    }
    out
}

/// The first variant of `name` that neither `dst` holds nor `claimed` has, which it joins.
fn free_name<T>(name: &str, claimed: &mut BTreeSet<String>, dst: &Definitions<'_, T>) -> String {
    let free = unique_name(name, |c| dst.get(c).is_some() || claimed.contains(c));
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

/// `n` as `dst` would copy it in ([`Document::reid`]), with the ids a document of its own gives it:
/// art copied in once, which differs from the file's only in its ids, compares equal to the file's.
fn canon(dst: &Document, n: &Node) -> Node {
    let mut own = Document::new(0.0, 0.0);
    // Pixels the art carries take a key `dst` doesn't use for other pixels, as they do in `dst`.
    let mut keys = vec![];
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
        if let NodeKind::Image(im) = &c.kind
            && im.pixels.is_some()
        {
            keys.push(im.key.clone());
        }
    });
    for (k, blob) in &dst.images {
        if keys.iter().any(|key| k == key || k.strip_prefix(key.as_str()).is_some_and(|rest| rest.starts_with('-'))) {
            own.images.insert(k.clone(), blob.clone());
        }
    }
    let mut canonical = own.reid(n);
    // Derived layout caches do not define the stored art's resource identity.
    each_mut(&mut canonical, &mut |node| {
        if let NodeKind::Text(text) = &mut node.kind {
            text.cached_bounds = None;
            text.cached_baselines.clear();
            text.cached_ink = None;
        }
    });
    canonical
}

/// Do symbols `a` and `b` draw the same, whatever ids their art has ([`canon`])?
fn same_symbol(dst: &Document, a: &Symbol, b: &Symbol) -> bool {
    let own = |s: &Symbol| Symbol { art: Arc::new(canon(dst, &s.art)), ..s.clone() };
    own(a) == own(b)
}

/// Do patterns `a` and `b` draw the same, whatever ids their art has ([`canon`])?
fn same_pattern(dst: &Document, a: &PatternDef, b: &PatternDef) -> bool {
    let bare = |p: &PatternDef| PatternDef { art: vec![], ..p.clone() };
    bare(a) == bare(b) && a.art.len() == b.art.len() && a.art.iter().zip(&b.art).all(|(x, y)| canon(dst, x) == canon(dst, y))
}

/// Do graph designs `a` and `b` draw the same, whatever ids their art has ([`canon`])?
fn same_design(dst: &Document, a: &GraphDesign, b: &GraphDesign) -> bool {
    Arc::ptr_eq(&a.art, &b.art) || canon(dst, &a.art) == canon(dst, &b.art)
}

/// Does art `a` use a resource that `m` (images, symbols, patterns, brushes, swatches, graph
/// designs) gives another name, or a swatch or design that `m` drops?
fn uses_moved(a: &Node, m: ResourceNames<'_>) -> bool {
    let moved = |map: &Renames, k: &str| map.get(k).is_some_and(|(new, _)| new.as_deref() != Some(k));
    let (mut a, mut any) = (a.clone(), false);
    refs(&mut a, &mut |r| {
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
        let free = free_name(stem, &mut claimed, dst);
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

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum ResourceKind {
    Symbol,
    Pattern,
    Brush,
    GraphDesign,
}

type ResourceKey = (ResourceKind, String);

/// A source definition's dependencies whose planned names have not been finalized yet.
fn pending_dependencies(key: &ResourceKey, src: &Document, brushes: &[Brush], pending: &BTreeSet<ResourceKey>) -> BTreeSet<ResourceKey> {
    let mut dependencies = BTreeSet::new();
    let mut note = |r: Ref<'_>| {
        let key = match r {
            Ref::Symbol(name) => (ResourceKind::Symbol, name.clone()),
            Ref::Pattern(name) => (ResourceKind::Pattern, name.clone()),
            Ref::Brush(name) => (ResourceKind::Brush, name.clone()),
            Ref::GraphDesign(Some(name)) => (ResourceKind::GraphDesign, name.clone()),
            Ref::Image(..) | Ref::Swatch(_) | Ref::LinkedPlate(_) | Ref::GraphDesign(None) => return,
        };
        if pending.contains(&key) {
            dependencies.insert(key);
        }
    };
    match key.0 {
        ResourceKind::Symbol => {
            if let Some(symbol) = src.symbols.iter().find(|symbol| symbol.name == key.1) {
                refs(&mut (*symbol.art).clone(), &mut note);
            }
        }
        ResourceKind::Pattern => {
            if let Some(pattern) = src.pattern(&key.1) {
                for art in &pattern.art {
                    refs(&mut (**art).clone(), &mut note);
                }
            }
        }
        ResourceKind::Brush => {
            if let Some(mut brush) = brushes.iter().find(|brush| brush.name == key.1).cloned() {
                for art in brush_art(&mut brush) {
                    refs(art, &mut note);
                }
            }
        }
        ResourceKind::GraphDesign => {
            if let Some(design) = src.graph_designs.iter().find(|design| design.name == key.1) {
                refs(&mut (*design.art).clone(), &mut note);
            }
        }
    }
    dependencies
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
}

/// Prefer the original name, then only canonical numbered variants from `unique_name`, which
/// start with `stem`. Another incoming name is never stolen.
fn matching_name<T>(base: &str, stem: &str, held: &Held<'_, T>, same: impl Fn(&T) -> bool) -> Option<String> {
    if held.definitions.get(base).is_some_and(&same) {
        return Some(base.to_string());
    }
    held.numbered.get(stem)?.values().find(|(_, definition)| same(definition)).map(|(name, _)| name.to_string())
}

/// The symbols, patterns, brushes and graph designs that a document holds.
struct HeldResources<'a> {
    symbols: Held<'a, Symbol>,
    patterns: Held<'a, PatternDef>,
    brushes: Held<'a, Brush>,
    designs: Held<'a, GraphDesign>,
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

/// Compare final incoming content, not the original references or destination's resource name.
/// A copy planned under its original name keeps that name.
fn reusable_name(
    key: &ResourceKey,
    dst: &Document,
    src: &Document,
    src_brushes: &[Brush],
    held: &HeldResources<'_>,
    maps: ResourceNames<'_>,
) -> Option<String> {
    let planned = match key.0 {
        ResourceKind::Symbol => maps[1],
        ResourceKind::Pattern => maps[2],
        ResourceKind::Brush => maps[3],
        ResourceKind::GraphDesign => maps[6],
    };
    if planned.get(&key.1).is_some_and(|(name, _)| name.as_deref() == Some(key.1.as_str())) {
        return None;
    }
    match key.0 {
        ResourceKind::Symbol => {
            let source = src.symbols.iter().find(|symbol| symbol.name == key.1)?;
            let mut incoming = source.clone();
            refs(Arc::make_mut(&mut incoming.art), &mut |r| rename_ref(r, maps));
            matching_name(&key.1, &key.1, &held.symbols, |candidate| {
                let mut normalized = candidate.clone();
                normalized.name = incoming.name.clone();
                same_symbol(dst, &normalized, &incoming) && SymbolOptions::of(dst, &candidate.name) == SymbolOptions::of(src, &source.name)
            })
        }
        ResourceKind::Pattern => {
            let mut incoming = src.pattern(&key.1)?.clone();
            for art in &mut incoming.art {
                refs(Arc::make_mut(art), &mut |r| rename_ref(r, maps));
            }
            matching_name(&key.1, &key.1, &held.patterns, |candidate| {
                let mut normalized = candidate.clone();
                normalized.name = incoming.name.clone();
                same_pattern(dst, &normalized, &incoming)
            })
        }
        ResourceKind::Brush => {
            let mut incoming = src_brushes.iter().find(|brush| brush.name == key.1)?.clone();
            for art in brush_art(&mut incoming) {
                refs(art, &mut |r| rename_ref(r, maps));
                *art = canon(dst, art);
            }
            matching_name(&key.1, &key.1, &held.brushes, |candidate| {
                let mut normalized = candidate.clone();
                normalized.name = incoming.name.clone();
                for art in brush_art(&mut normalized) {
                    *art = canon(dst, art);
                }
                normalized == incoming
            })
        }
        ResourceKind::GraphDesign => {
            let mut incoming = src.graph_designs.iter().find(|design| design.name == key.1)?.clone();
            refs(Arc::make_mut(&mut incoming.art), &mut |r| rename_ref(r, maps));
            matching_name(&key.1, GraphDesign::numbered_stem(&key.1), &held.designs, |candidate| same_design(dst, candidate, &incoming))
        }
    }
}

/// Finalize each copied definition only after its copied dependencies. Each key/edge is
/// processed once; a cycle (and its unresolved parents) conservatively keeps the planned copies.
fn reuse_remapped_resources(
    dst: &Document,
    src: &Document,
    src_brushes: &[Brush],
    dst_definitions: &DocumentDefinitions<'_>,
    used: &Used,
    fixed: [&Renames; 3],
    changing: [&mut Renames; 4],
) {
    let [symbols, patterns, brushes, designs] = changing;
    let mut pending = BTreeSet::new();
    for (kind, map) in [
        (ResourceKind::Symbol, &*symbols),
        (ResourceKind::Pattern, &*patterns),
        (ResourceKind::Brush, &*brushes),
        (ResourceKind::GraphDesign, &*designs),
    ] {
        pending.extend(map.iter().filter(|(_, (_, copy))| *copy).map(|(name, _)| (kind, name.clone())));
    }
    let mut waiting = BTreeMap::new();
    let mut parents: BTreeMap<ResourceKey, Vec<ResourceKey>> = BTreeMap::new();
    let mut ready = BTreeSet::new();
    for key in &pending {
        let dependencies = pending_dependencies(key, src, src_brushes, &pending);
        if dependencies.is_empty() {
            ready.insert(key.clone());
        }
        waiting.insert(key.clone(), dependencies.len());
        for dependency in dependencies {
            parents.entry(dependency).or_default().push(key.clone());
        }
    }
    let mut held = HeldResources {
        symbols: Held::new(dst_definitions.symbols, listed(&used.symbols)),
        patterns: Held::new(dst_definitions.patterns, listed(&used.patterns)),
        brushes: Held::new(dst_definitions.brushes, listed(&used.brushes)),
        designs: Held::new(dst_definitions.designs, listed(&used.graph_designs)),
    };
    while let Some(key) = ready.pop_first() {
        let maps = [fixed[0], &*symbols, &*patterns, &*brushes, fixed[1], fixed[2], &*designs];
        if let Some(name) = reusable_name(&key, dst, src, src_brushes, &held, maps) {
            let map = match key.0 {
                ResourceKind::Symbol => &mut *symbols,
                ResourceKind::Pattern => &mut *patterns,
                ResourceKind::Brush => &mut *brushes,
                ResourceKind::GraphDesign => {
                    // Long names can share a stem: a copy that one design reuses is not free.
                    held.designs.take(&name);
                    &mut *designs
                }
            };
            map.insert(key.1.clone(), (Some(name), false));
        }
        for parent in parents.remove(&key).into_iter().flatten() {
            if let Some(count) = waiting.get_mut(&parent) {
                *count -= 1;
                if *count == 0 {
                    ready.insert(parent);
                }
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
    let symbols = staged.symbols.iter_mut().filter(|symbol| used.symbols.contains(&symbol.name)).map(|symbol| &mut symbol.art);
    let designs = staged.graph_designs.iter_mut().filter(|design| used.graph_designs.contains(&design.name)).map(|design| &mut design.art);
    for art in symbols.chain(designs) {
        each_mut(Arc::make_mut(art), &mut |node| {
            node_families(node, &mut |family| {
                aliased |= plan.rename(family);
            });
        });
    }
    for pattern in staged.patterns.iter_mut().filter(|pattern| used.patterns.contains(&pattern.name)) {
        for art in &mut pattern.art {
            each_mut(Arc::make_mut(art), &mut |node| {
                node_families(node, &mut |family| {
                    aliased |= plan.rename(family);
                });
            });
        }
    }
    for brush in brushes.iter_mut().filter(|brush| used.brushes.contains(&brush.name)) {
        for art in brush_art(brush) {
            each_mut(art, &mut |node| {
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
fn collect_resources(src: &Document, nodes: &mut [Node], composites: bool, designs: bool) -> (Used, Vec<Brush>, BTreeSet<String>, BTreeSet<String>) {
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
    for n in nodes.iter_mut() {
        refs(n, &mut |r| used.note(r));
        if composites {
            each_mut(n, &mut note_families);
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
            art.extend(src.symbols.iter().find(|s| s.name == *name).map(|s| (*s.art).clone()));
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
            refs(&mut a, &mut |r| used.note(r));
            if composites {
                each_mut(&mut a, &mut note_families);
            }
        }
    }
    (used, src_brushes, families, dimension_families)
}

/// The names of the symbols of `src` that `nodes` use, directly or through other resources, graph
/// designs included.
pub(super) fn used_symbols(src: &Document, nodes: &mut [Node]) -> BTreeSet<String> {
    collect_resources(src, nodes, false, true).0.symbols.into_iter().collect()
}

struct RasterInks<'a> {
    aliases: BTreeMap<String, String>,
    images: BTreeMap<&'a str, vectorcraft_doc::ImageBlob>,
}

fn matching_alias_swatch(source: &Swatch, candidate: &Swatch) -> bool {
    *candidate == Swatch { name: candidate.name.clone(), ..source.clone() }
}

/// Share the swatches of `dst` that differ from those of `src` only in the links that a copy
/// drops or renames: a tint or gradient whose base swatch `dst` defines differently.
fn share_relinked_swatches(dst: &Document, src: &Document, used: &Used, swatches: &mut Renames) {
    let same = |a: &Swatch, b: &Swatch| (a.global, a.spot) == (b.global, b.spot);
    let mut waiting: Vec<_> = used
        .swatches
        .iter()
        .rev()
        .filter(|name| matches!(swatches.get(*name), Some((None, _))))
        .filter_map(|name| Some((name, src.swatch(name)?, dst.swatch(name)?)))
        .filter(|(_, a, b)| same(a, b))
        .collect();
    // A swatch is compared after those it links to; swatches that link to each other stay dropped.
    // A gradient swatch's paint can name the swatch itself.
    let mut undecided: BTreeSet<&String> = waiting.iter().map(|(name, ..)| *name).collect();
    loop {
        let before = waiting.len();
        waiting.retain(|(name, incoming, held)| {
            let (mut paint, mut early) = (incoming.paint.clone(), false);
            paint_refs(&mut paint, &mut |r| {
                let Ref::Swatch(link) = r else { return };
                let Some(base) = link.as_ref().filter(|base| *base != *name) else { return };
                early |= undecided.contains(base);
                if let Some((new, _)) = swatches.get(base) {
                    *link = new.clone();
                }
            });
            if early {
                return true;
            }
            undecided.remove(*name);
            if paint == held.paint {
                swatches.insert((*name).clone(), (Some((*name).clone()), false));
            }
            false
        });
        if waiting.len() == before {
            break;
        }
    }
}

fn placed_plate_aliases(
    dst: &Document,
    src: &Document,
    raster_inks: &BTreeSet<String>,
    incoming_names: &BTreeSet<String>,
    destination_inks: &BTreeSet<String>,
    cmd: &str,
) -> Result<BTreeMap<String, String>> {
    let mut aliases = BTreeMap::new();
    let mut taken: BTreeSet<_> = incoming_names
        .iter()
        .chain(destination_inks)
        .chain(dst.swatches_iter().map(|swatch| &swatch.name))
        .chain(dst.swatch_groups.iter().map(|group| &group.name))
        .cloned()
        .collect();
    for name in raster_inks {
        let source = src.swatch(name);
        let occupied = dst.swatch_name_taken(name) || (source.is_some() && destination_inks.contains(name));
        if !occupied || source.is_some_and(|swatch| dst.swatch(name) == Some(swatch)) {
            continue;
        }
        let existing = source.and_then(|source| {
            dst.swatches_iter().find(|candidate| {
                numbered_swatch_copy(name, &candidate.name)
                    && !incoming_names.contains(&candidate.name)
                    && !aliases.values().any(|name| *name == candidate.name)
                    && matching_alias_swatch(source, candidate)
            })
        });
        let alias = existing
            .map(|swatch| swatch.name.clone())
            .or_else(|| {
                (2..=taken.len().saturating_add(2)).map(|index| numbered_swatch_name(name, index, true)).find(|candidate| !taken.contains(candidate))
            })
            .ok_or_else(|| super::super::bad(cmd, "could not choose a free name for a placed image plate"))?;
        taken.insert(alias.clone());
        aliases.insert(name.clone(), alias);
    }
    Ok(aliases)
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
    let raster_inks: BTreeSet<_> = embedded.values().flatten().map(|(name, _)| name.clone()).collect();
    if raster_inks.is_empty() {
        return Ok(RasterInks { aliases: BTreeMap::new(), images: BTreeMap::new() });
    }
    let mut incoming = raster_inks.clone();
    incoming.extend(used.swatches.iter().cloned());
    incoming.extend(used.linked_plates.iter().cloned());
    incoming.extend(used.original_images.iter().filter_map(plate_names).flat_map(|(_, plates)| plates.into_iter().map(|(name, _)| name)));
    let (destination, linked) = document_plate_usage(dst);
    let destination_inks = destination.iter().flatten().map(|(name, _)| name.clone()).chain(linked.iter().cloned()).collect();
    let mut aliases = placed_plate_aliases(dst, src, &raster_inks, &incoming, &destination_inks, cmd)?;
    if aliases.is_empty() {
        return Ok(RasterInks { aliases, images: BTreeMap::new() });
    }
    incoming.extend(linked);
    let mut renamed_images = reuse_verified_plate_aliases(dst, src, &embedded, &destination, &incoming, &mut aliases);
    for key in embedded.into_keys() {
        if let std::collections::btree_map::Entry::Vacant(entry) = renamed_images.entry(key)
            && let Some(renamed) = rename_image_plates(&src.images[key], &aliases).map_err(|why| super::super::bad(cmd, why))?
        {
            entry.insert(renamed);
        }
    }
    Ok(RasterInks { aliases, images: renamed_images })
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
            return Err(super::super::bad(cmd, "renamed image plates conflict with existing image data"));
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
    let (used, brushes, ..) = collect_resources(d, &mut nodes, false, false);
    let mut placed = BTreeMap::new();
    let mut visit = |n: &Node| {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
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

/// Copy the resources that `n` uses and `dst` lacks from `src`, a copy of `dst` that resources were
/// added to, under the names they have there.
pub(crate) fn copy_added(dst: &mut Document, src: &Document, n: &mut Node) {
    let composites = src.composite_fonts.len() > dst.composite_fonts.len();
    let (used, src_brushes, families, dimension_families) = collect_resources(src, std::slice::from_mut(n), composites, true);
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
    for name in &used.symbols {
        if !dst.symbols.iter().any(|s| s.name == *name)
            && let Some(symbol) = src.symbols.iter().find(|s| s.name == *name)
        {
            dst.symbols.push(symbol.clone());
            SymbolOptions::of(src, name).give(dst, name);
        }
    }
    for name in &used.patterns {
        if dst.pattern(name).is_none()
            && let Some(pattern) = src.pattern(name)
        {
            dst.patterns.push(pattern.clone());
        }
    }
    for name in &used.graph_designs {
        if !dst.graph_designs.iter().any(|g| g.name == *name)
            && let Some(design) = src.graph_designs.iter().find(|g| g.name == *name)
        {
            dst.graph_designs.push(design.clone());
        }
    }
    for name in &used.swatches {
        if dst.swatch(name).is_none()
            && let Some(swatch) = src.swatch(name)
        {
            dst.swatches.push(swatch.clone());
        }
    }
    let mut brushes = vectorcraft_brush::library(dst);
    let had = brushes.len();
    for name in &used.brushes {
        if !brushes.iter().any(|b| b.name == *name)
            && let Some(brush) = src_brushes.iter().find(|b| b.name == *name)
        {
            brushes.push(brush.clone());
        }
    }
    if brushes.len() > had {
        vectorcraft_brush::store(dst, &brushes);
    }
    let named =
        |name: &String| CompositeFont::named(&src.composite_fonts, name).filter(|f| CompositeFont::named(&dst.composite_fonts, &f.name).is_none());
    let fonts: Vec<CompositeFont> = families.union(&dimension_families).filter_map(named).cloned().collect();
    if !fonts.is_empty() {
        dst.composite_fonts = dst.composite_fonts.iter().cloned().chain(fonts).collect::<Vec<_>>().into();
    }
}

/// The names that the graphs of `d`, of the art of its `brushes` and of the art `beside` give for
/// designs that `d` does not have.
fn lacking_designs(d: &Document, brushes: &[Brush], beside: &[&Node]) -> BTreeSet<String> {
    let held: BTreeSet<&str> = d.graph_designs.iter().map(|g| g.name.as_str()).collect();
    let mut names = BTreeSet::new();
    let mut note = |n: &Node| {
        if let Some(graph) = &n.extras().graph {
            names.extend(graph.design_names().filter(|name| !held.contains(name)).map(str::to_owned));
        }
    };
    d.visit_stored(|n, _| note(n));
    let apart = brushes.iter().flat_map(Brush::art).chain(beside.iter().copied());
    apart.for_each(|n| vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| note(n)));
    names
}

/// Bring the resources `nodes` (art from `src`) use into `dst`, renaming on conflict, and point
/// `nodes` at the names they got.
pub(crate) fn adopt(dst: &mut Document, src: &Document, nodes: &mut [Node], cmd: &str) -> Result<()> {
    adopt_beside(dst, src, nodes, &[], cmd)
}

/// [`adopt`] for art shown with the art `beside`, which names the resources of `dst` and is not
/// stored in it.
pub(super) fn adopt_beside(dst: &mut Document, src: &Document, nodes: &mut [Node], beside: &[&Node], cmd: &str) -> Result<()> {
    let composites = !src.composite_fonts.is_empty() || !dst.composite_fonts.is_empty();
    let (used, mut src_brushes, families, dimension_families) = collect_resources(src, nodes, composites, true);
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
    let RasterInks { aliases, images: renamed_images } = placed_raster_inks(dst, src, &used, cmd)?;
    let [src_images, dst_images] = [src, &*dst].map(|d| Definitions::new(d.images.iter().map(|(key, blob)| (key.as_str(), blob))));
    let mut images = names(listed(&used.images), &src_images, &dst_images, |a, b| a == b);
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
    let mut symbols = names(listed(&used.symbols), &src_symbols, &dst_symbols, |a, b| {
        same_symbol(dst, a, b) && SymbolOptions::of(dst, &a.name) == SymbolOptions::of(src, &b.name)
    });
    let [src_patterns, dst_patterns] = [src, &*dst].map(|d| Definitions::new(d.patterns.iter().map(|p| (p.name.as_str(), p))));
    let mut patterns = names(listed(&used.patterns), &src_patterns, &dst_patterns, |a, b| same_pattern(dst, a, b));
    // An incoming raster plate can carry a swatch under an alias. Other conflicting swatches
    // leave their linked colors as unlinked colors.
    let mut swatches: Renames = used
        .swatches
        .iter()
        .filter_map(|n| {
            let w = src.swatch(n)?;
            let entry = match (aliases.get(n), dst.swatch(n)) {
                (Some(alias), _) => (Some(alias.clone()), dst.swatch(alias).is_none()),
                (None, None) => (Some(n.clone()), true),
                (None, Some(e)) if e == w => (Some(n.clone()), false),
                (None, Some(_)) => (None, false),
            };
            Some((n.clone(), entry))
        })
        .collect();
    share_relinked_swatches(dst, src, &used, &mut swatches);
    // A brush whose art uses a resource that moves to another name isn't the document's brush of
    // that name, whatever it looks like.
    let moved = |map: &Renames, k: &str| map.get(k).is_some_and(|(new, _)| new.as_deref() != Some(k));
    let moves_art = |b: &Brush| {
        let (mut b, mut any) = (b.clone(), false);
        for a in brush_art(&mut b) {
            refs(a, &mut |r| {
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
    let mut dst_brushes = vectorcraft_brush::library(dst);
    let [src_named_brushes, dst_named_brushes] = [&src_brushes, &dst_brushes].map(|list| Definitions::new(list.iter().map(|b| (b.name.as_str(), b))));
    let mut brushes = names(listed(&used.brushes), &src_named_brushes, &dst_named_brushes, |a, b| a == b && !moves_art(b));
    // The document's graph designs are shared here, and the loop below copies those that draw
    // otherwise. A graph that names a design its file lacks draws without one: it lets go of the
    // name when the document has a design under it. A name that a graph of the document gives for a
    // design that the document lacks is not free: the graph would draw with the design copied in
    // under it. The loop copies such a design under a free name too.
    let [src_designs, dst_designs] = [src, &*dst].map(|d| Definitions::new(d.graph_designs.iter().map(|g| (g.name.as_str(), g))));
    let lacking = if used.graph_designs.is_empty() { BTreeSet::new() } else { lacking_designs(dst, &dst_brushes, beside) };
    let mut designs = names(listed(&used.graph_designs), &src_designs, &dst_designs, |_, _| true);
    designs.iter_mut().filter(|(name, _)| lacking.contains(name.as_str())).for_each(|(_, (_, copy))| *copy = false);
    let mut differing: BTreeSet<&String> = lacking.iter().collect();
    for name in listed(&used.graph_designs) {
        match (src_designs.get(name), dst_designs.get(name)) {
            (None, Some(_)) => {
                designs.insert(name.clone(), (None, false));
            }
            (Some(a), Some(b)) if !same_design(dst, a, b) => {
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
        let sym: Vec<String> =
            shared(&symbols).into_iter().filter(|n| src.symbols.iter().any(|s| s.name == *n && uses_moved(&s.art, maps))).collect();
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
        unshare(&mut symbols, &sym, listed(&used.symbols), &dst_symbols, |name| name);
        unshare(&mut patterns, &pat, listed(&used.patterns), &dst_patterns, |name| name);
        unshare(&mut brushes, &bru, listed(&used.brushes), &dst_named_brushes, |name| name);
        unshare(&mut designs, &des, listed(&used.graph_designs).chain(&lacking), &dst_designs, GraphDesign::numbered_stem);
    }

    if aliased || !rasters.is_empty() || [&symbols, &patterns, &brushes, &designs].into_iter().flat_map(|map| map.values()).any(|(_, copy)| *copy) {
        reuse_remapped_resources(
            dst,
            src,
            &src_brushes,
            &DocumentDefinitions { symbols: &dst_symbols, patterns: &dst_patterns, brushes: &dst_named_brushes, designs: &dst_designs },
            &used,
            [&images, &swatches, &rasters],
            [&mut symbols, &mut patterns, &mut brushes, &mut designs],
        );
    }
    let new_designs = copies(&designs);
    if !new_designs.is_empty() && dst.graph_designs.len() + new_designs.len() > GraphDesign::MAX {
        return Err(super::super::bad(cmd, format!("a document keeps at most {} graph designs", GraphDesign::MAX)));
    }
    // The graphs of a file can name any number of designs that it lacks, whose names are not free.
    if let Some((name, _)) = new_designs.iter().find(|(_, new)| new.chars().count() > GraphDesign::MAX_NAME) {
        let message = format!("no name of at most {} characters is free for the graph design {name:?}", GraphDesign::MAX_NAME);
        return Err(super::super::bad(cmd, message));
    }

    // Nothing below fails.
    if let Some(plan) = plan {
        for n in nodes.iter_mut() {
            each_mut(n, &mut |n| {
                node_families(n, &mut |family| {
                    plan.rename(family);
                });
            });
        }
        dst.composite_fonts = plan.combined.into();
    }
    let mut rename = |r: Ref| rename_ref(r, [&images, &symbols, &patterns, &brushes, &swatches, &rasters, &designs]);
    for n in nodes.iter_mut() {
        refs(n, &mut rename);
    }
    dst.images.extend(copies(&images).into_iter().filter_map(|(old, new)| src.images.get(old).map(|blob| (new.to_string(), blob.clone()))));
    dst.images.extend(copies(&rasters).into_iter().map(|(old, new)| (new.to_string(), renamed_images[old].clone())));
    for (old, (new, copy)) in &images {
        if !*copy && let (Some(blob), Some(target)) = (src.images.get(old), new.as_ref().and_then(|key| dst.images.get_mut(key))) {
            share_file_font(target, blob);
        }
    }
    for (old, new) in copies(&symbols) {
        if let Some(mut def) = src.symbols.iter().find(|s| s.name == old).cloned() {
            def.name = new.to_string();
            refs(Arc::make_mut(&mut def.art), &mut rename);
            // The art takes ids of `dst`: those of `src` may name objects of `dst` already.
            def.art = Arc::new(dst.reid(&def.art));
            dst.symbols.push(def);
            SymbolOptions::of(src, old).give(dst, new);
        }
    }
    for (old, new) in copies(&patterns) {
        if let Some(mut def) = src.pattern(old).cloned() {
            def.name = new.to_string();
            for a in &mut def.art {
                refs(Arc::make_mut(a), &mut rename);
                *a = Arc::new(dst.reid(a));
            }
            dst.patterns.push(def);
        }
    }
    for (old, new) in new_designs {
        if let Some(mut def) = src.graph_designs.iter().find(|g| g.name == old).cloned() {
            def.name = new.to_string();
            refs(Arc::make_mut(&mut def.art), &mut rename);
            def.art = Arc::new(dst.reid(&def.art));
            dst.graph_designs.push(def);
        }
    }
    let new_brushes = copies(&brushes);
    if !new_brushes.is_empty() {
        for (old, new) in new_brushes {
            if let Some(mut def) = src_brushes.iter().find(|b| b.name == old).cloned() {
                def.name = new.to_string();
                for a in brush_art(&mut def) {
                    refs(a, &mut rename);
                }
                dst_brushes.push(def);
            }
        }
        vectorcraft_brush::store(dst, &dst_brushes);
    }
    for (old, new) in copies(&swatches) {
        if let Some(mut w) = src.swatch(old).cloned() {
            w.name = new.to_string();
            paint_refs(&mut w.paint, &mut rename);
            dst.swatches.push(w);
        }
    }
    Ok(())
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
    use serde_json::json;
    use vectorcraft_color::Color;
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeId};

    #[test]
    fn editable_placement_and_swatch_edit_keep_the_raster_spot_plate() {
        let mut source = Document::new(10.0, 10.0);
        let plate = InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] };
        let blob = ImageBlob::separated_tiff(&Separated::new(1, 1, vec![plate]).unwrap(), None, &[]).unwrap();
        let source_key = blob.content_key();
        source.images.insert(source_key.clone(), blob);
        source.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
        let mut art = Node::new(
            NodeId(0),
            NodeKind::Image(Box::new(ImageObject {
                key: source_key.clone(),
                width: 1,
                height: 1,
                xf: craft_geom::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 10, "height": 10})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": "#0000ff", "spot": true})).unwrap();
        s.edit("Place", |d, _| {
            let mut second = art.clone();
            adopt(d, &source, std::slice::from_mut(&mut art), "file.place")?;
            adopt(d, &source, std::slice::from_mut(&mut second), "file.place")?;
            assert!(d.swatch("Ink 3").is_none());
            art.id = d.alloc_id();
            d.insert(d.default_layer(), 0, art).unwrap();
            Ok(())
        })
        .unwrap();
        let check = |s: &crate::Session, name: &str| {
            let d = &s.doc().unwrap().doc;
            let NodeKind::Image(image) = &d.layers[0].children().unwrap()[0].kind else { panic!("placed image") };
            assert_eq!(image.key, d.images[&image.key].content_key());
            let separated = d.images[&image.key].separated().unwrap();
            assert_eq!(separated.plates[0].name, name);
            assert_eq!(separated.plates[0].data, [128]);
            assert!(d.swatch(name).unwrap().spot);
        };
        check(&s, "Ink 2");
        s.execute("swatch.edit", &json!({"name": "Ink 2", "newName": "Print Ink"})).unwrap();
        check(&s, "Print Ink");
        s.execute("edit.undo", &json!({})).unwrap();
        check(&s, "Ink 2");
    }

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
        Appearance, CharStyle, ColumnDesign, Effect, GradientMesh, GraphKind, MeshPoint, NodeId, SeriesPaint, TextKind, TextObject,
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
            assert_eq!(brushes.iter().find(|b| b.name == nib).map(|b| &b.kind), Some(&vectorcraft_brush::defaults()[0].kind));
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
    use vectorcraft_doc::{Appearance, NodeId};

    const COUNT: usize = 300;

    fn numbered(base: &str, number: usize) -> String {
        if number == 1 { base.to_string() } else { format!("{base} {number}") }
    }

    fn instance(symbol: &str) -> Node {
        Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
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
