//! Resources placed art brings along: the images, symbols, pattern swatches, colour swatches and
//! brushes it uses (also through symbol, pattern and brush art and through tint swatches) join the
//! document. A name the document already uses for something different gets a free variant (`Star 2`,
//! `pdf-image-1 2`…) and the art's references follow; a colour linked to a swatch the document
//! defines differently keeps its colour, unlinked. Text styles are left as they are: the art carries
//! its own formatting.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use vectorcraft_brush::{Brush, BrushKind};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::placed_document::RESOURCE_PREFIX;
use vectorcraft_doc::{AppearanceItem, CompositeFont, Document, ImageBlob, Node, NodeKind, PatternDef, StrokeLayer, Symbol, name_template_sources};
pub(crate) use vectorcraft_engine_art::each_mut;
use vectorcraft_tools::distort::perspective::{attachment, release};

use super::super::Result;
use super::super::clipboard::SymbolOptions;
use super::super::clipboard::resources::{numbered_swatch_copy, numbered_swatch_name};
use super::super::compositefonts::{CompositeImport, node_families, plan_import};
use super::super::links::{SpotPlates, document_plate_usage, mapped_plate_names, rename_image_plates};
use super::unique_name;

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

/// Every resource reference held by `appearance`: an object's own or its type path's.
fn appearance_refs(appearance: &mut vectorcraft_doc::Appearance, f: &mut impl FnMut(Ref)) {
    appearance_graphic_refs(appearance, f);
    for it in &mut appearance.items {
        match it {
            AppearanceItem::Fill(fl) => paint_refs(&mut fl.paint, f),
            AppearanceItem::Stroke(st) => {
                paint_refs(&mut st.paint, f);
                if let Some(brush) = &mut st.brush {
                    f(Ref::Brush(brush));
                }
            }
        }
    }
}

/// Every resource reference in `n` and its descendants.
fn refs(n: &mut Node, f: &mut impl FnMut(Ref)) {
    each_mut(n, &mut |n| {
        appearance_refs(&mut n.appearance, f);
        match &mut n.kind {
            NodeKind::Text(t) => {
                if let Some(appearance) = t.type_path_paint.as_deref_mut() {
                    appearance_refs(appearance, f);
                }
                for r in &mut t.runs {
                    paint_refs(&mut r.style.fill, f);
                    paint_refs(&mut r.style.stroke, f);
                    if let Some(inline) = &mut r.inline {
                        f(Ref::Symbol(&mut inline.symbol));
                    }
                }
                if let Some(fonts) = &mut t.file_fonts {
                    fonts.map_keys(|key| f(Ref::Image(key, false)));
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
            Ref::Swatch(None) => return,
        };
        if !list.contains(name) {
            list.push(name.clone());
        }
    }
}

/// What each resource the art uses is called in the document (`None`: a swatch link to drop) and
/// whether its definition is copied in.
type Renames = BTreeMap<String, (Option<String>, bool)>;

// Images, symbols, patterns, brushes, swatches, and rewritten embedded rasters.
type ResourceNames<'a> = [&'a Renames; 6];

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
    let mut canonical = canon_document(dst, [n]).reid(n);
    clear_layout_caches(&mut canonical);
    canonical
}

/// The art `parts` of one definition as [`canon`] gives it, with its connectors attached to the
/// objects among them ([`Document::reid_connector_parts`]), as `dst` copies symbol and pattern art in.
fn canon_linked(dst: &Document, parts: &[Arc<Node>]) -> Vec<Node> {
    let mut canonical = canon_document(dst, parts.iter().map(|n| &**n)).reid_connector_parts(parts);
    canonical.iter_mut().for_each(clear_layout_caches);
    canonical
}

/// The document that [`canon`] copies `parts` into: it has the images of `dst` that decide the keys
/// of the pixels they carry.
fn canon_document<'a>(dst: &Document, parts: impl IntoIterator<Item = &'a Node>) -> Document {
    let mut own = Document::new(0.0, 0.0);
    // Pixels the art carries take a key `dst` doesn't use for other pixels, as they do in `dst`.
    let mut keys = vec![];
    for n in parts {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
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

/// [`canon`] of `dst`'s own art `n`, with the names that art to place has already got for the sources
/// of its Template Repeaters that draw a variant ([`super::symbols::fit`]).
fn canon_own(dst: &Document, n: &Node) -> Node {
    let mut own = canon(dst, n);
    name_template_sources(&mut own, &|name| dst.variant_base(name));
    own
}

/// Is the definition art `ours` of `dst` the art `theirs` to place, whatever ids they have
/// ([`canon_linked`]), with the names that [`canon_own`] gives `ours`?
fn same_art(dst: &Document, ours: &[Arc<Node>], theirs: &[Arc<Node>]) -> bool {
    if ours.len() != theirs.len() {
        return false;
    }
    let mut own = canon_linked(dst, ours);
    own.iter_mut().for_each(|n| name_template_sources(n, &|name| dst.variant_base(name)));
    own == canon_linked(dst, theirs)
}

/// Do symbol `ours` of `dst` and symbol `theirs` to place draw the same, with their connectors
/// attached to the same objects of the art, whatever ids it has ([`same_art`])?
fn same_symbol(dst: &Document, ours: &Symbol, theirs: &Symbol) -> bool {
    let Symbol { name, art, dynamic } = ours;
    *name == theirs.name && *dynamic == theirs.dynamic && same_art(dst, std::slice::from_ref(art), std::slice::from_ref(&theirs.art))
}

/// Do pattern `ours` of `dst` and pattern `theirs` to place draw the same, with their connectors
/// attached to the same objects of the art, whatever ids it has ([`same_art`])?
fn same_pattern(dst: &Document, ours: &PatternDef, theirs: &PatternDef) -> bool {
    let bare = |p: &PatternDef| PatternDef { art: vec![], ..p.clone() };
    bare(ours) == bare(theirs) && same_art(dst, &ours.art, &theirs.art)
}

/// Is brush `ours` of `dst` brush `theirs` to place, once its art has the names that `theirs` has
/// got ([`canon_own`])?
fn same_brush(dst: &Document, ours: &Brush, theirs: &Brush) -> bool {
    let mut named = ours.clone();
    brush_art(&mut named).into_iter().for_each(|n| name_template_sources(n, &|name| dst.variant_base(name)));
    named == *theirs
}

/// Does art `a` use a resource that `m` (images, symbols, patterns, brushes, swatches) gives
/// another name, or a swatch whose link `m` drops?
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
            Ref::LinkedPlate(_) => false,
        }
    });
    any
}

/// Copy each of `shared` in `map` under a free name, as [`names`] does for a definition `dst`
/// holds differently.
fn unshare<'a, T>(map: &mut Renames, shared: &[String], used: impl Iterator<Item = &'a String>, dst: &Definitions<'_, T>) {
    if shared.is_empty() {
        return;
    }
    let mut claimed: BTreeSet<String> = used.cloned().chain(map.values().filter_map(|(n, _)| n.clone())).collect();
    for name in shared {
        let free = free_name(name, &mut claimed, dst);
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

/// Apply the final resource-name plan to one incoming reference.
fn rename_ref(r: Ref<'_>, maps: ResourceNames<'_>) {
    let (map, key) = match r {
        Ref::Image(key, embedded) => (image_names(key, embedded, maps[0], maps[5]), key),
        Ref::Symbol(key) => (maps[1], key),
        Ref::Pattern(key) => (maps[2], key),
        Ref::Brush(key) => (maps[3], key),
        Ref::LinkedPlate(_) => return,
        Ref::Swatch(link) => {
            if let Some((new, _)) = link.as_deref().and_then(|key| maps[4].get(key)) {
                *link = new.clone();
            }
            return;
        }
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
            Ref::Image(..) | Ref::Swatch(_) | Ref::LinkedPlate(_) => return,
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
    }
    dependencies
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
            let Some((base, suffix)) = candidate.rsplit_once(' ') else { continue };
            if suffix.starts_with('0') || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
                continue;
            }
            let Ok(number) = suffix.parse::<u64>() else { continue };
            if number >= 2 && !used.contains(candidate) {
                numbered.entry(base).or_default().insert(number, (candidate, definition));
            }
        }
        Self { definitions, numbered }
    }
}

/// Prefer the original name, then only canonical numbered variants from `unique_name`.
/// A free original name keeps its planned copy; another incoming name is never stolen.
fn matching_name<T>(base: &str, held: &Held<'_, T>, same: impl Fn(&T) -> bool) -> Option<String> {
    let original = held.definitions.get(base)?;
    if same(original) {
        return Some(base.to_string());
    }
    held.numbered.get(base)?.values().find(|(_, definition)| same(definition)).map(|(name, _)| name.to_string())
}

/// The symbols, patterns and brushes that a document holds.
struct HeldResources<'a> {
    symbols: Held<'a, Symbol>,
    patterns: Held<'a, PatternDef>,
    brushes: Held<'a, Brush>,
}

/// Compare final incoming content, not the original references or destination's resource name.
fn reusable_name(
    key: &ResourceKey,
    dst: &Document,
    src: &Document,
    src_brushes: &[Brush],
    held: &HeldResources<'_>,
    maps: ResourceNames<'_>,
) -> Option<String> {
    match key.0 {
        ResourceKind::Symbol => {
            let source = src.symbols.iter().find(|symbol| symbol.name == key.1)?;
            let mut incoming = source.clone();
            refs(Arc::make_mut(&mut incoming.art), &mut |r| rename_ref(r, maps));
            matching_name(&key.1, &held.symbols, |candidate| {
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
            matching_name(&key.1, &held.patterns, |candidate| {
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
            matching_name(&key.1, &held.brushes, |candidate| {
                let mut normalized = candidate.clone();
                normalized.name = incoming.name.clone();
                for art in brush_art(&mut normalized) {
                    *art = canon_own(dst, art);
                }
                normalized == incoming
            })
        }
    }
}

/// Finalize each copied definition only after its copied dependencies. Each key/edge is
/// processed once; a cycle (and its unresolved parents) conservatively keeps the planned copies.
fn reuse_remapped_resources(
    dst: &Document,
    src: &Document,
    src_brushes: &[Brush],
    (dst_symbols, dst_patterns, dst_brushes): (&Definitions<'_, Symbol>, &Definitions<'_, PatternDef>, &Definitions<'_, Brush>),
    used: &Used,
    fixed: [&Renames; 3],
    changing: [&mut Renames; 3],
) {
    let [symbols, patterns, brushes] = changing;
    let mut pending = BTreeSet::new();
    for (kind, map) in [(ResourceKind::Symbol, &*symbols), (ResourceKind::Pattern, &*patterns), (ResourceKind::Brush, &*brushes)] {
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
    let held = HeldResources {
        symbols: Held::new(dst_symbols, listed(&used.symbols)),
        patterns: Held::new(dst_patterns, listed(&used.patterns)),
        brushes: Held::new(dst_brushes, listed(&used.brushes)),
    };
    while let Some(key) = ready.pop_first() {
        let maps = [fixed[0], &*symbols, &*patterns, &*brushes, fixed[1], fixed[2]];
        if let Some(name) = reusable_name(&key, dst, src, src_brushes, &held, maps) {
            let map = match key.0 {
                ResourceKind::Symbol => &mut *symbols,
                ResourceKind::Pattern => &mut *patterns,
                ResourceKind::Brush => &mut *brushes,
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

/// Remap only incoming users before resource equality decides whether to share or copy.
/// Report actual family renaming for the final copied-resource reuse phase.
fn remap_composite_families(src: &Document, nodes: &mut [Node], used: &Used, brushes: &mut [Brush], plan: &CompositeImport) -> (Document, bool) {
    let mut staged = src.clone();
    let mut aliased = false;
    for node in nodes.iter_mut() {
        each_mut(node, &mut |node| {
            node_families(node, &mut |family| {
                aliased |= plan.rename(family);
            });
        });
    }
    for symbol in staged.symbols.iter_mut().filter(|symbol| used.symbols.contains(&symbol.name)) {
        each_mut(Arc::make_mut(&mut symbol.art), &mut |node| {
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
fn collect_resources(src: &Document, nodes: &mut [Node], composites: bool) -> (Used, Vec<Brush>, BTreeSet<String>, BTreeSet<String>) {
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
    // Symbol, pattern and brush art and tint swatches can use more resources (the lists grow while
    // they are walked).
    let (mut si, mut pi, mut wi, mut bi, mut ii) = (0, 0, 0, 0, 0);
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

/// The names of the symbols of `src` that `nodes` use, directly or through other resources.
pub(super) fn used_symbols(src: &Document, nodes: &mut [Node]) -> BTreeSet<String> {
    collect_resources(src, nodes, false).0.symbols.into_iter().collect()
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
            .ok_or_else(|| super::super::bad(cmd, "could not choose a free name for a placed image plate"))?;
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
/// other are dropped.
fn swatch_names(dst: &Document, src: &Document, used: &Used, plates: &mut PlateAliases, cmd: &str) -> Result<Renames> {
    let mut swatches = Renames::new();
    let mut waiting = vec![];
    for name in &used.swatches {
        let Some(source) = src.swatch(name) else { continue };
        let held = dst.swatch(name);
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
            && let Some(renamed) = rename_image_plates(&src.images[key], &aliases).map_err(|why| super::super::bad(cmd, why))?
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
            return Err(super::super::bad(cmd, "renamed image plates conflict with existing image data"));
        }
        let copy = existing.is_none() && !planned.contains_key(&key);
        planned.insert(key.clone(), blob);
        rasters.insert(source_key.to_string(), (Some(key), copy));
    }
    Ok(rasters)
}

/// Bring the resources `nodes` (art from `src`) use into `dst`, renaming on conflict, and point
/// `nodes` at the names they got. The perspective grid of `src` stays there, so `nodes` leave its
/// planes ([`leave_planes`]). → the keys of images and placed documents that changed, each with its
/// new one.
pub(crate) fn adopt(dst: &mut Document, src: &Document, nodes: &mut [Node], cmd: &str) -> Result<BTreeMap<String, String>> {
    let composites = !src.composite_fonts.is_empty() || !dst.composite_fonts.is_empty();
    let (used, mut src_brushes, families, dimension_families) = collect_resources(src, nodes, composites);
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
    let mut images = names(listed(&used.images), &src_images, &dst_images, |a, b| a == b);
    images.retain(|key, _| used.original_images.contains(key) || !renamed_images.contains_key(key.as_str()));
    let rasters = map_renamed_raster_keys(dst, src, &renamed_images, &images, cmd)?;

    let staged;
    let mut aliased = false;
    let src = if let Some(plan) = &plan {
        (staged, aliased) = remap_composite_families(src, nodes, &used, &mut src_brushes, plan);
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
                    Ref::Brush(_) | Ref::LinkedPlate(_) => false,
                }
            });
        }
        any
    };
    let dst_brushes = vectorcraft_brush::library(dst);
    let [src_named_brushes, dst_named_brushes] = [&src_brushes, &dst_brushes].map(|list| Definitions::new(list.iter().map(|b| (b.name.as_str(), b))));
    let mut brushes = names(listed(&used.brushes), &src_named_brushes, &dst_named_brushes, |a, b| same_brush(dst, a, b) && !moves_art(b));
    // Likewise a symbol, pattern or brush whose art uses a resource that moves isn't the
    // document's of that name: it is copied under a free name, which can move what uses it in turn.
    loop {
        let maps = [&images, &symbols, &patterns, &brushes, &swatches, &rasters];
        let shared = |map: &Renames| map.iter().filter(|(_, (_, copy))| !*copy).map(|(k, _)| k.clone()).collect::<Vec<_>>();
        let sym: Vec<String> =
            shared(&symbols).into_iter().filter(|n| src.symbols.iter().any(|s| s.name == *n && uses_moved(&s.art, maps))).collect();
        let pat: Vec<String> =
            shared(&patterns).into_iter().filter(|n| src.pattern(n).is_some_and(|p| p.art.iter().any(|a| uses_moved(a, maps)))).collect();
        let bru: Vec<String> = shared(&brushes)
            .into_iter()
            .filter(|n| src_brushes.iter().find(|b| b.name == *n).is_some_and(|b| brush_art(&mut b.clone()).into_iter().any(|a| uses_moved(a, maps))))
            .collect();
        if sym.is_empty() && pat.is_empty() && bru.is_empty() {
            break;
        }
        unshare(&mut symbols, &sym, listed(&used.symbols), &dst_symbols);
        unshare(&mut patterns, &pat, listed(&used.patterns), &dst_patterns);
        unshare(&mut brushes, &bru, listed(&used.brushes), &dst_named_brushes);
    }

    if aliased || !rasters.is_empty() || [&symbols, &patterns, &brushes].into_iter().flat_map(|map| map.values()).any(|(_, copy)| *copy) {
        reuse_remapped_resources(
            dst,
            src,
            &src_brushes,
            (&dst_symbols, &dst_patterns, &dst_named_brushes),
            &used,
            [&images, &swatches, &rasters],
            [&mut symbols, &mut patterns, &mut brushes],
        );
    }

    if let Some(plan) = plan {
        dst.composite_fonts = plan.combined.into();
    }
    let mut rename = |r: Ref| rename_ref(r, [&images, &symbols, &patterns, &brushes, &swatches, &rasters]);
    for n in nodes.iter_mut() {
        refs(n, &mut rename);
    }
    dst.images.extend(copies(&images).into_iter().filter_map(|(old, new)| src.images.get(old).map(|blob| (new.to_string(), blob.clone()))));
    dst.images.extend(copies(&rasters).into_iter().map(|(old, new)| (new.to_string(), renamed_images[old].clone())));
    // Equal font bytes can reuse an existing image entry whose runtime lease is still empty.
    // Transfer the validated source lease too: cached text nodes hold only weak references.
    for (old, (new, copy)) in &images {
        if *copy {
            continue;
        }
        let Some(blob) = src.images.get(old).filter(|b| b.mime == vectorcraft_doc::FILE_FONT_MIME) else { continue };
        let Some(target) = new.as_ref().and_then(|key| dst.images.get_mut(key)) else { continue };
        let owner = blob.file_font.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(face) = owner.as_ref().filter(|face| std::ptr::eq(face.bytes(), blob.bytes.as_slice()) || face.bytes() == blob.bytes.as_slice()) {
            *target.file_font.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(face.clone());
        }
    }
    for (old, new) in copies(&symbols) {
        if let Some(mut def) = src.symbols.iter().find(|s| s.name == old).cloned() {
            def.name = new.to_string();
            refs(Arc::make_mut(&mut def.art), &mut rename);
            // The art takes ids of `dst`: those of `src` may name objects of `dst` already.
            def.art = Arc::new(dst.reid_with_connectors(&def.art));
            dst.symbols.push(def);
            SymbolOptions::of(src, old).give(dst, new);
        }
    }
    for (old, new) in copies(&patterns) {
        if let Some(mut def) = src.pattern(old).cloned() {
            def.name = new.to_string();
            for a in &mut def.art {
                refs(Arc::make_mut(a), &mut rename);
            }
            def.art = dst.reid_connector_parts(&def.art).into_iter().map(Arc::new).collect();
            dst.patterns.push(def);
        }
    }
    let mut new_brushes = vec![];
    for (old, new) in copies(&brushes) {
        if let Some(mut def) = src_brushes.iter().find(|b| b.name == old).cloned() {
            def.name = new.to_string();
            for a in brush_art(&mut def) {
                refs(a, &mut rename);
            }
            new_brushes.push(def);
        }
    }
    vectorcraft_brush::append(dst, &new_brushes);
    for (old, new) in copies(&swatches) {
        if let Some(mut w) = src.swatch(old).cloned() {
            w.name = new.to_string();
            paint_refs(&mut w.paint, &mut rename);
            dst.swatches.push(w);
        }
    }
    leave_planes(nodes);
    Ok(images.iter().filter_map(|(old, (new, _))| new.as_ref().filter(|new| *new != old).map(|new| (old.clone(), new.clone()))).collect())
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

/// The strokes of `n` itself and of the path its type is on.
fn own_strokes(n: &mut Node) -> impl Iterator<Item = &mut StrokeLayer> {
    let type_path = match &mut n.kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref_mut(),
        _ => None,
    };
    let items = n.appearance.items.iter_mut().chain(type_path.into_iter().flat_map(|a| &mut a.items));
    items.filter_map(|item| if let AppearanceItem::Stroke(st) = item { Some(st) } else { None })
}

/// Point the strokes of `root` that name a brush of a placed file ([`placed_brush`]) at that brush under
/// a name of its own, as the file's other resources have ([`RESOURCE_PREFIX`]). `found` gets each one.
fn point_at_placed_brushes(dst: &Document, root: &mut Node, found: &mut BTreeMap<String, PlacedBrush>) {
    each_mut(root, &mut |n| {
        for st in own_strokes(n) {
            if let Some((key, name)) = placed_brush(dst, st) {
                let mounted = format!("{RESOURCE_PREFIX}{key}/{name}");
                (st.brush, st.brush_placement) = (Some(mounted.clone()), None);
                found.entry(mounted).or_insert((key, name));
            }
        }
    });
}

/// Does a stroke in `root` name a brush of a placed file ([`placed_brush`])?
fn uses_placed_brush(dst: &Document, root: &Node) -> bool {
    let mut uses = false;
    vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
        let type_path = if let NodeKind::Text(text) = &n.kind { text.type_path_paint.as_deref() } else { None };
        uses |= n
            .appearance
            .items
            .iter()
            .chain(type_path.into_iter().flat_map(|a| &a.items))
            .any(|item| matches!(item, AppearanceItem::Stroke(st) if placed_brush(dst, st).is_some()));
    });
    uses
}

/// Bring the brushes of placed files that `nodes` use, also through symbols, patterns and other
/// brushes, into the library of `src` under names of their own, and point their strokes at them. →
/// those names, each with the name the brush has in its file.
fn mount_placed_brushes(dst: &Document, src: &mut Document, nodes: &mut [Node]) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for n in nodes.iter_mut().filter(|n| uses_placed_brush(dst, n)) {
        point_at_placed_brushes(dst, n, &mut found);
    }
    let patterns = src.patterns.iter_mut().flat_map(|p| p.art.iter_mut());
    for art in src.symbols.iter_mut().map(|s| &mut s.art).chain(patterns) {
        if uses_placed_brush(dst, art) {
            point_at_placed_brushes(dst, Arc::make_mut(art), &mut found);
        }
    }
    let mut mounted = BTreeSet::new();
    // Each pass finds the brushes that the art of those the pass before it added uses.
    while found.len() > mounted.len() {
        let mut added = vec![];
        for name in collect_resources(src, nodes, false).0.brushes {
            let Some((key, own)) = found.get(&name).cloned() else { continue };
            if !mounted.insert(name.clone()) {
                continue;
            }
            // The stroke keeps the name of a brush that its file does not have, as Object › Expand
            // leaves it.
            let Some(mut brush) = vectorcraft_brush::mounted_brush(src, &key, &own) else { continue };
            brush.name = name;
            brush_art(&mut brush).into_iter().for_each(|n| point_at_placed_brushes(dst, n, &mut found));
            added.push(brush);
        }
        if added.is_empty() {
            break;
        }
        vectorcraft_brush::append(src, &added);
    }
    found.into_iter().map(|(mounted, (_, own))| (mounted, own)).collect()
}

/// `nodes`, and the resources they use, use symbols, patterns, images, brushes and swatches that `src`,
/// a copy of `dst`, has from its placed files under names of their own ([`RESOURCE_PREFIX`]), the
/// brushes in the libraries of those files. Point them at copies in `src` that have the names they have
/// in their files, for [`adopt`] to bring in as Object › Expand does. Where `nodes` also use another
/// resource of that name, a copy takes a free variant, and a color keeps its look without the link to
/// its swatch. A copy replaces a definition of `src` that `nodes` do not use, so `src` serves only to
/// adopt `nodes` from then on. The sources of Template Repeaters get the names that [`adopt`] compares
/// the resources of `dst` with ([`super::symbols::name_changed_sources`]).
pub(crate) fn take_file_names(dst: &Document, src: &mut Document, nodes: &mut [Node]) {
    let placed_brushes = mount_placed_brushes(dst, src, nodes);
    super::symbols::name_changed_sources(src, nodes);
    let (used, mut library, ..) = collect_resources(src, nodes, false);
    let of_file = |name: &str, held: bool| if held { None } else { name_in_file(name).map(str::to_owned) };
    let images = file_names(&used.images, |k| of_file(k, dst.images.contains_key(k)), |a, b| src.images.get(a) == src.images.get(b));
    let symbol = |name: &str| src.symbols.iter().find(|s| s.name == name);
    let symbols = file_names(
        &used.symbols,
        |k| of_file(k, dst.symbols.iter().any(|s| s.name == k)),
        |a, b| {
            symbol(a).zip(symbol(b)).is_some_and(|(x, y)| {
                let named = Symbol { name: y.name.clone(), ..x.clone() };
                same_symbol(dst, &named, y) && SymbolOptions::of(src, a) == SymbolOptions::of(src, b)
            })
        },
    );
    let patterns = file_names(
        &used.patterns,
        |k| of_file(k, dst.pattern(k).is_some()),
        |a, b| src.pattern(a).zip(src.pattern(b)).is_some_and(|(x, y)| same_pattern(dst, &PatternDef { name: y.name.clone(), ..x.clone() }, y)),
    );
    let brush = |name: &str| library.iter().find(|b| b.name == name);
    let brushes = file_names(
        &used.brushes,
        |k| placed_brushes.get(k).cloned(),
        |a, b| brush(a).zip(brush(b)).is_some_and(|(x, y)| same_brush(dst, &Brush { name: y.name.clone(), ..x.clone() }, y)),
    );
    let private = src.private_placed_swatches();
    let mut swatches = file_names(
        &used.swatches,
        |k| private.get(k).map(|w| w.name.clone()),
        |a, b| src.swatch(a).zip(src.swatch(b)).is_some_and(|(x, y)| Swatch { name: y.name.clone(), ..x.clone() } == *y),
    );
    for (mounted, name) in &mut swatches {
        if name.0.as_deref() != private.get(mounted).map(|w| w.name.as_str()) {
            *name = (None, false);
        }
    }

    let none = Renames::new();
    let mut rename = |r: Ref| rename_ref(r, [&images, &symbols, &patterns, &brushes, &swatches, &none]);
    for n in nodes {
        refs(n, &mut rename);
    }
    let (mut new_symbols, mut new_options) = (vec![], vec![]);
    for (old, new) in copies(&symbols) {
        let Some(mut def) = symbol(old).cloned() else { continue };
        def.name = new.to_owned();
        refs(Arc::make_mut(&mut def.art), &mut rename);
        new_symbols.push(def);
        new_options.push((new, SymbolOptions::of(src, old)));
    }
    let mut new_patterns = vec![];
    for (old, new) in copies(&patterns) {
        let Some(mut def) = src.pattern(old).cloned() else { continue };
        def.name = new.to_owned();
        for art in &mut def.art {
            refs(Arc::make_mut(art), &mut rename);
        }
        new_patterns.push(def);
    }
    let mut new_brushes = vec![];
    for (old, new) in copies(&brushes) {
        let Some(mut def) = brush(old).cloned() else { continue };
        def.name = new.to_owned();
        brush_art(&mut def).into_iter().for_each(|art| refs(art, &mut rename));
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
/// resource that is not the `same` has it. Each is copied under its new name.
fn file_names(used: &[String], in_file: impl Fn(&str) -> Option<String>, same: impl Fn(&str, &str) -> bool) -> Renames {
    let mut out = Renames::new();
    // The names in use, each with the resource that has it.
    let mut taken: BTreeMap<String, &str> = used.iter().filter(|name| in_file(name).is_none()).map(|name| (name.clone(), name.as_str())).collect();
    for name in used {
        let Some(base) = in_file(name) else { continue };
        let new = unique_name(&base, |c| taken.get(c).is_some_and(|held| !same(held, name)));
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
pub(crate) fn leave_planes(nodes: &mut [Node]) {
    for n in nodes {
        each_mut(n, &mut |n| {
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
            matching_name(base, &Held::new(&definitions, used.iter()), |other| *other == look)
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
