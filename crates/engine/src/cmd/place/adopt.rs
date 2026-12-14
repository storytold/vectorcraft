//! Resources placed art brings along: the images, symbols, pattern swatches, colour swatches and
//! brushes it uses (also through symbol, pattern and brush art and through tint swatches) join the
//! document. A name the document already uses for something different gets a free variant (`Star 2`,
//! `pdf-image-1 2`…) and the art's references follow; a colour linked to a swatch the document
//! defines differently keeps its colour, unlinked. Text styles are left as they are: the art carries
//! its own formatting.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vectorcraft_brush::{Brush, BrushKind};
use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, CompositeFont, Document, ImageBlob, Node, NodeKind, PatternDef, Symbol};

use super::super::Result;
use super::super::clipboard::SymbolOptions;
use super::super::compositefonts::{CompositeImport, node_families, plan_import};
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
    Image(&'a mut String, bool),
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

/// Every resource reference in `n` and its descendants.
fn refs(n: &mut Node, f: &mut impl FnMut(Ref)) {
    each_mut(n, &mut |n| {
        appearance_graphic_refs(&mut n.appearance, f);
        for it in &mut n.appearance.items {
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
        match &mut n.kind {
            NodeKind::Text(t) => {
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
            NodeKind::Image(im) => f(Ref::Image(&mut im.key, im.link.is_some())),
            NodeKind::PlacedDocument(pl) => f(Ref::Image(&mut pl.key, true)),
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
        if let Some(cm) = n.extras_if_any().and_then(|e| e.color_mask.as_deref_mut()) {
            f(Ref::Image(&mut cm.key, false));
            f(Ref::Image(&mut cm.from, false));
        }
    });
}

/// Resource names in first-use order.
#[derive(Default)]
struct Used {
    images: Vec<String>,
    linked_images: BTreeSet<String>,
    symbols: Vec<String>,
    patterns: Vec<String>,
    brushes: Vec<String>,
    swatches: Vec<String>,
}

impl Used {
    fn note(&mut self, r: Ref) {
        let (list, name) = match r {
            Ref::Image(k, linked) => {
                if linked {
                    self.linked_images.insert(k.clone());
                }
                (&mut self.images, &*k)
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

/// Names in `dst` for the `used` definitions of `src` (`def`): the same name when `dst` has none
/// (copied) or one that is the `same` (shared), else a free variant (`taken`, copied).
fn names<T>(
    used: &[String],
    def: impl Fn(&str) -> Option<T>,
    existing: impl Fn(&str) -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
    taken: impl Fn(&str) -> bool,
) -> Renames {
    let mut out = Renames::new();
    for name in used {
        let Some(d) = def(name) else { continue };
        let entry = match existing(name) {
            None => (Some(name.clone()), true),
            Some(e) if same(&e, &d) => (Some(name.clone()), false),
            Some(_) => {
                (Some(unique_name(name, |c| taken(c) || used.iter().any(|u| u == c) || out.values().any(|(n, _)| n.as_deref() == Some(c)))), true)
            }
        };
        out.insert(name.clone(), entry);
    }
    out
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

/// Does art `a` use a resource that `m` (images, symbols, patterns, brushes, swatches) gives
/// another name, or a swatch whose link `m` drops?
fn uses_moved(a: &Node, m: [&Renames; 5]) -> bool {
    let moved = |map: &Renames, k: &str| map.get(k).is_some_and(|(new, _)| new.as_deref() != Some(k));
    let (mut a, mut any) = (a.clone(), false);
    refs(&mut a, &mut |r| {
        any |= match r {
            Ref::Image(k, _) => moved(m[0], k),
            Ref::Symbol(k) => moved(m[1], k),
            Ref::Pattern(k) => moved(m[2], k),
            Ref::Brush(k) => moved(m[3], k),
            Ref::Swatch(link) => link.as_deref().is_some_and(|k| moved(m[4], k)),
        }
    });
    any
}

/// Copy each of `shared` in `map` under a free name, as [`names`] does for a definition `dst`
/// holds differently.
fn unshare(map: &mut Renames, shared: &[String], used: &[String], taken: impl Fn(&str) -> bool) {
    for name in shared {
        let free = unique_name(name, |c| taken(c) || used.iter().any(|u| u == c) || map.values().any(|(n, _)| n.as_deref() == Some(c)));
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
fn rename_ref(r: Ref<'_>, maps: [&Renames; 5]) {
    let (map, key) = match r {
        Ref::Image(key, _) => (maps[0], key),
        Ref::Symbol(key) => (maps[1], key),
        Ref::Pattern(key) => (maps[2], key),
        Ref::Brush(key) => (maps[3], key),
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
            Ref::Image(..) | Ref::Swatch(_) => return,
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

/// Prefer the original name, then only canonical numbered variants from `unique_name`.
/// A free original name keeps its planned copy; another incoming name is never stolen.
fn matching_name<T>(base: &str, definitions: &[T], used: &[String], name: impl Fn(&T) -> &str, same: impl Fn(&T) -> bool) -> Option<String> {
    let original = definitions.iter().find(|definition| name(definition) == base)?;
    if same(original) {
        return Some(base.to_string());
    }
    let prefix = format!("{base} ");
    let mut seen = BTreeSet::new();
    let mut aliases: Vec<_> = definitions
        .iter()
        .filter_map(|definition| {
            let candidate = name(definition);
            // Match the first definition, as the document name lookups do.
            if !seen.insert(candidate.to_string()) {
                return None;
            }
            let suffix = candidate.strip_prefix(&prefix)?;
            if suffix.starts_with('0') || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let number = suffix.parse::<u64>().ok()?;
            (number >= 2 && !used.iter().any(|used| used == candidate)).then_some((number, definition))
        })
        .collect();
    aliases.sort_unstable_by_key(|(number, _)| *number);
    aliases.into_iter().find_map(|(_, definition)| same(definition).then(|| name(definition).to_string()))
}

/// Compare final incoming content, not the original references or destination's resource name.
fn reusable_name(
    key: &ResourceKey,
    dst: &Document,
    src: &Document,
    src_brushes: &[Brush],
    dst_brushes: &[Brush],
    used: &Used,
    maps: [&Renames; 5],
) -> Option<String> {
    match key.0 {
        ResourceKind::Symbol => {
            let source = src.symbols.iter().find(|symbol| symbol.name == key.1)?;
            let mut incoming = source.clone();
            refs(Arc::make_mut(&mut incoming.art), &mut |r| rename_ref(r, maps));
            matching_name(
                &key.1,
                &dst.symbols,
                &used.symbols,
                |symbol| &symbol.name,
                |candidate| {
                    let mut normalized = candidate.clone();
                    normalized.name = incoming.name.clone();
                    same_symbol(dst, &normalized, &incoming) && SymbolOptions::of(dst, &candidate.name) == SymbolOptions::of(src, &source.name)
                },
            )
        }
        ResourceKind::Pattern => {
            let mut incoming = src.pattern(&key.1)?.clone();
            for art in &mut incoming.art {
                refs(Arc::make_mut(art), &mut |r| rename_ref(r, maps));
            }
            matching_name(
                &key.1,
                &dst.patterns,
                &used.patterns,
                |pattern| &pattern.name,
                |candidate| {
                    let mut normalized = candidate.clone();
                    normalized.name = incoming.name.clone();
                    same_pattern(dst, &normalized, &incoming)
                },
            )
        }
        ResourceKind::Brush => {
            let mut incoming = src_brushes.iter().find(|brush| brush.name == key.1)?.clone();
            for art in brush_art(&mut incoming) {
                refs(art, &mut |r| rename_ref(r, maps));
                *art = canon(dst, art);
            }
            matching_name(
                &key.1,
                dst_brushes,
                &used.brushes,
                |brush| &brush.name,
                |candidate| {
                    let mut normalized = candidate.clone();
                    normalized.name = incoming.name.clone();
                    for art in brush_art(&mut normalized) {
                        *art = canon(dst, art);
                    }
                    normalized == incoming
                },
            )
        }
    }
}

/// Finalize each copied definition only after its copied dependencies. Each key/edge is
/// processed once; a cycle (and its unresolved parents) conservatively keeps the planned copies.
fn reuse_remapped_resources(
    dst: &Document,
    src: &Document,
    src_brushes: &[Brush],
    dst_brushes: &[Brush],
    used: &Used,
    fixed: [&Renames; 2],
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
    while let Some(key) = ready.pop_first() {
        let maps = [fixed[0], &*symbols, &*patterns, &*brushes, fixed[1]];
        if let Some(name) = reusable_name(&key, dst, src, src_brushes, dst_brushes, used, maps) {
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
        if let Some(name) = used.images.get(ii) {
            ii += 1;
            if !used.linked_images.contains(name)
                && let Some(image) = src.images.get(name)
            {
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

struct RasterInks<'a> {
    aliases: BTreeMap<String, String>,
    images: BTreeMap<&'a str, vectorcraft_doc::ImageBlob>,
}

fn placed_raster_inks<'a>(dst: &Document, src: &Document, used: &'a Used, cmd: &str) -> Result<RasterInks<'a>> {
    let embedded_images = || used.images.iter().filter(|key| !used.linked_images.contains(key.as_str()));
    let raster_inks: BTreeSet<_> =
        embedded_images().filter_map(|key| src.images.get(key)).flat_map(vectorcraft_doc::ImageBlob::spot_plates).map(|(name, _)| name).collect();
    let mut aliases = BTreeMap::new();
    if !raster_inks.is_empty() {
        let mut names = dst.free_swatch_names();
        for name in &used.swatches {
            names.insert(name);
        }
        let destination_inks: BTreeSet<_> = dst.images.values().flat_map(vectorcraft_doc::ImageBlob::spot_plates).map(|(name, _)| name).collect();
        for name in &destination_inks {
            names.insert(name);
        }
        for name in &raster_inks {
            let Some(w) = src.swatch(name) else { continue };
            if (dst.swatch_name_taken(name) || destination_inks.contains(name)) && dst.swatch(name) != Some(w) {
                let max = vectorcraft_doc::separated::MAX_NAME - 21;
                let mut end = name.len().min(max);
                while !name.is_char_boundary(end) {
                    end -= 1;
                }
                let base = &name[..end];
                names.insert(base);
                let existing = dst.swatches_iter().find(|swatch| {
                    swatch
                        .name
                        .strip_prefix(base)
                        .and_then(|suffix| suffix.strip_prefix(' '))
                        .and_then(|suffix| suffix.parse::<usize>().ok())
                        .is_some_and(|index| index >= 2)
                        && !raster_inks.contains(&swatch.name)
                        && !aliases.values().any(|name| *name == swatch.name)
                        && *swatch == &vectorcraft_color::Swatch { name: swatch.name.clone(), ..w.clone() }
                });
                aliases.insert(name.clone(), existing.map_or_else(|| names.take(base), |swatch| swatch.name.clone()));
            }
        }
    }
    let mut renamed_images = BTreeMap::new();
    if !aliases.is_empty() {
        for key in embedded_images() {
            if let Some(blob) = src.images.get(key).filter(|blob| blob.spot_plates().iter().any(|(name, _)| aliases.contains_key(name))) {
                let renamed = blob.with_spot_plate_names(&aliases).ok_or_else(|| super::super::bad(cmd, "could not rename placed image plates"))?;
                renamed_images.insert(key.as_str(), renamed);
            }
        }
    }
    Ok(RasterInks { aliases, images: renamed_images })
}

/// Store edited rasters independently of the source file's content key.
fn map_renamed_raster_keys(
    dst: &Document,
    src: &Document,
    renamed_images: &BTreeMap<&str, ImageBlob>,
    images: &mut Renames,
    cmd: &str,
) -> Result<()> {
    // An edited TIFF must not occupy the source's content key: placing the original later
    // would otherwise reuse these renamed plates through the raster placement cache.
    for (source_key, blob) in renamed_images {
        let key = blob.content_key();
        let conflicts = dst.images.get(&key).is_some_and(|other| !other.is_proxy() && other.bytes != blob.bytes)
            || images.iter().any(|(old, (target, _))| {
                old.as_str() != *source_key
                    && target.as_deref() == Some(key.as_str())
                    && renamed_images.get(old.as_str()).or_else(|| src.images.get(old)).is_some_and(|other| other.bytes != blob.bytes)
            });
        if conflicts {
            return Err(super::super::bad(cmd, "renamed image plates conflict with existing image data"));
        }
        let copy = dst.images.get(&key).is_none_or(ImageBlob::is_proxy);
        images.insert(source_key.to_string(), (Some(key), copy));
    }
    Ok(())
}

/// Bring the resources `nodes` (art from `src`) use into `dst`, renaming on conflict, and point
/// `nodes` at the names they got.
pub(crate) fn adopt(dst: &mut Document, src: &Document, nodes: &mut [Node], cmd: &str) -> Result<()> {
    let composites = !src.composite_fonts.is_empty() || !dst.composite_fonts.is_empty();
    let (used, mut src_brushes, families, dimension_families) = collect_resources(src, nodes, composites);
    // The source's type was measured without its composite fonts that fail their checks or are
    // named like an installed font (the font database does not lend them), so they don't come in.
    let db = vectorcraft_text::FontDb::global();
    let fonts = src
        .composite_fonts
        .iter()
        .filter(|font| families.contains(&font.name.to_lowercase()) && font.check().is_ok() && !db.has_installed_family(&font.name))
        .cloned()
        .collect::<Vec<_>>();
    // A family the source does not define as a composite font, which the destination defines as
    // one, would draw in the destination's composite font after placement.
    let undefined_clash =
        families.iter().any(|family| CompositeFont::named(&fonts, family).is_none() && CompositeFont::named(&dst.composite_fonts, family).is_some());
    // All representability/validation errors precede incoming or destination mutation.
    let plan = if fonts.is_empty() && !undefined_clash { None } else { Some(plan_import(fonts, families, dimension_families, dst, cmd)?) };
    let staged;
    let mut aliased = false;
    let src = if let Some(plan) = &plan {
        (staged, aliased) = remap_composite_families(src, nodes, &used, &mut src_brushes, plan);
        &staged
    } else {
        src
    };

    let RasterInks { aliases, images: renamed_images } = placed_raster_inks(dst, src, &used, cmd)?;
    let mut images = names(
        &used.images,
        |key| renamed_images.get(key).or_else(|| src.images.get(key)),
        |key| dst.images.get(key),
        |a, b| a == b,
        |key| dst.images.contains_key(key),
    );
    map_renamed_raster_keys(dst, src, &renamed_images, &mut images, cmd)?;
    // Symbol and pattern art copied in takes ids of `dst`, so their art is compared by what it
    // draws: placing the same file again shares what the first placement brought.
    let mut symbols = names(
        &used.symbols,
        |n| src.symbols.iter().find(|s| s.name == n),
        |n| dst.symbols.iter().find(|s| s.name == n),
        |a, b| same_symbol(dst, a, b) && SymbolOptions::of(dst, &a.name) == SymbolOptions::of(src, &b.name),
        |c| dst.symbols.iter().any(|s| s.name == c),
    );
    let mut patterns = names(&used.patterns, |n| src.pattern(n), |n| dst.pattern(n), |a, b| same_pattern(dst, a, b), |c| dst.pattern(c).is_some());
    // A swatch the document defines differently isn't renamed (that would add look-alike swatches):
    // the colours linked to it keep their look, unlinked.
    let swatches: Renames = used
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
    // A brush whose art uses a resource that moves to another name isn't the document's brush of
    // that name, whatever it looks like.
    let moved = |map: &Renames, k: &str| map.get(k).is_some_and(|(new, _)| new.as_deref() != Some(k));
    let moves_art = |b: &Brush| {
        let (mut b, mut any) = (b.clone(), false);
        for a in brush_art(&mut b) {
            refs(a, &mut |r| {
                any |= match r {
                    Ref::Image(k, _) => moved(&images, k),
                    Ref::Symbol(k) => moved(&symbols, k),
                    Ref::Pattern(k) => moved(&patterns, k),
                    Ref::Swatch(link) => link.as_deref().is_some_and(|k| moved(&swatches, k)),
                    Ref::Brush(_) => false,
                }
            });
        }
        any
    };
    let mut dst_brushes = vectorcraft_brush::library(dst);
    let mut brushes = names(
        &used.brushes,
        |n| src_brushes.iter().find(|b| b.name == n).map(|b| (b, moves_art(b))),
        |n| dst_brushes.iter().find(|b| b.name == n).map(|b| (b, false)),
        |a, b| a == b,
        |c| dst_brushes.iter().any(|b| b.name == c),
    );
    // Likewise a symbol, pattern or brush whose art uses a resource that moves isn't the
    // document's of that name: it is copied under a free name, which can move what uses it in turn.
    loop {
        let maps = [&images, &symbols, &patterns, &brushes, &swatches];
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
        unshare(&mut symbols, &sym, &used.symbols, |c| dst.symbols.iter().any(|s| s.name == c));
        unshare(&mut patterns, &pat, &used.patterns, |c| dst.pattern(c).is_some());
        unshare(&mut brushes, &bru, &used.brushes, |c| dst_brushes.iter().any(|b| b.name == c));
    }

    if aliased || symbols.values().any(|(_, copy)| *copy) {
        reuse_remapped_resources(dst, src, &src_brushes, &dst_brushes, &used, [&images, &swatches], [&mut symbols, &mut patterns, &mut brushes]);
    }

    if let Some(plan) = plan {
        dst.composite_fonts = plan.combined.into();
    }
    let mut rename = |r: Ref| rename_ref(r, [&images, &symbols, &patterns, &brushes, &swatches]);
    for n in nodes.iter_mut() {
        refs(n, &mut rename);
    }
    for (old, new) in copies(&images) {
        if let Some(blob) = renamed_images.get(old).or_else(|| src.images.get(old)) {
            dst.images.insert(new.to_string(), blob.clone());
        }
    }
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
mod separated_image_tests {
    use super::*;
    use serde_json::json;
    use vectorcraft_color::{Color, Swatch};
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
        let renamed = blob.with_spot_plate_names(&BTreeMap::from([("Ink".into(), "Ink 2".into())])).unwrap();
        target.images.insert(renamed.content_key(), blob);
        let before = target.images.clone();
        assert!(adopt(&mut target, &source, &mut art, "file.place").is_err());
        assert_eq!(target.images, before);
        assert!(target.swatch("Ink 2").is_none());
    }
}
