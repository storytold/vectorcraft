//! The brushes graphic style libraries keep: the definitions their styles' strokes name, and those
//! the strokes in the tiles of their patterns name, standing alone like the styles
//! ([`standalone`]), and how they come into a document with the styles.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use vectorcraft_brush::{self as brush, Brush, BrushKind};
use vectorcraft_color::Paint;
use vectorcraft_doc::style_libs::{art_brushes, unlink_art_with_inks};
use vectorcraft_doc::swatches::{graph_paints, node_paints, walk_with_masks};
use vectorcraft_doc::{Appearance, AppearanceItem, ChangedMasks, Document, GraphicStyle, Node, NodeKind, StyleLibrary};

use super::{by_name, clipping_paths_on_top};
use crate::cmd::brushsym::referenced_brush_names;
use crate::cmd::unique_name;

/// `b` as a library holds it: its art unlinked from swatches and graphic styles, with pattern tiles
/// detached from their source swatches. The art keeps its ids, which seed the random settings of
/// its effects. `None` when the brush art holds an object
/// other than a path, compound path or group (an image, type or a gradient mesh, for example), or
/// uses a symbol, an image, a pattern or another brush. For a brush of `doc`, a gradient that shows two of its spot
/// inks printed over each other takes the in-between stops of that mix.
fn standalone(b: &Brush, doc: Option<&Document>) -> Option<Brush> {
    if !b.art().into_iter().all(stands_alone) {
        return None;
    }
    let mut b = b.clone();
    if let BrushKind::Pattern(pattern) = &mut b.kind {
        pattern.side_swatch = None;
        pattern.outer_corner_swatch = None;
        pattern.inner_corner_swatch = None;
        pattern.start_swatch = None;
        pattern.end_swatch = None;
    }
    b.art_mut().into_iter().for_each(|art| unlink_art_with_inks(art, doc));
    Some(b)
}

/// The looks a Shaper group's recipe gives its faces and strokes.
pub(super) fn recipe_looks(n: &Node) -> impl Iterator<Item = &Appearance> {
    n.extras().shaper.iter().flat_map(|spec| spec.looks())
}

/// Is `art` made only of vector objects that name no pattern, brush, symbol or image?
fn stands_alone(art: &Node) -> bool {
    let mut alone = true;
    walk_with_masks(art, &mut |n| {
        alone &= matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. })
            && !n.appearance.items.iter().any(|it| matches!(it, AppearanceItem::Stroke(s) if s.brush.is_some()))
            && !node_paints(n).chain(graph_paints(n)).any(|p| matches!(p, Paint::Pattern { .. }))
            && !effects_need_document(&n.appearance)
            && recipe_looks(n).all(|look| {
                !look
                    .items
                    .iter()
                    .any(|it| matches!(it.paint(), Paint::Pattern { .. }) || matches!(it, AppearanceItem::Stroke(s) if s.brush.is_some()))
                    && !effects_need_document(look)
            });
    });
    alone
}

/// Do the 3D effects of `look` show a symbol, or a material with images the document stores?
pub(super) fn effects_need_document(look: &Appearance) -> bool {
    look.material_texture_keys().next().is_some() || !vectorcraft_render::effects::appearance_graphic_symbols(look).is_empty()
}

/// The brushes `lib` holds.
fn read(lib: &StyleLibrary) -> Vec<Brush> {
    brush::parse_library(&Value::Array(lib.brushes.clone()))
}

/// The names of the brushes `lib`'s styles draw with: those their strokes use and those used in the
/// tile art of the library patterns they paint with.
fn used(lib: &StyleLibrary) -> HashSet<&str> {
    let tiles = by_name(&lib.patterns, |p| &p.name);
    lib.styles.iter().flat_map(|g| g.brushes_with_tiles(|name| tiles.get(name).copied())).collect()
}

/// The first of `lib`'s styles that draws with brush `name` ([`used`]).
pub(super) fn style_using<'a>(lib: &'a StyleLibrary, name: &str) -> Option<&'a GraphicStyle> {
    let tiles = by_name(&lib.patterns, |p| &p.name);
    lib.styles.iter().find(|g| g.brushes_with_tiles(|name| tiles.get(name).copied()).contains(&name))
}

/// Give `lib` the brushes of `d` that its styles use, in their strokes or in the tiles of their
/// patterns. Returns the names of those it can't hold ([`standalone`]), which are left out.
pub(super) fn fill_in(lib: &mut StyleLibrary, d: &Document) -> Vec<String> {
    if used(lib).is_empty() {
        return vec![];
    }
    keep(lib, brush::library(d), Some(d))
}

/// Keep the brushes a library file holds that its styles use and that stand alone, in the form
/// [`standalone`] gives them.
pub(super) fn tidy(lib: &mut StyleLibrary) {
    if !lib.brushes.is_empty() {
        let brushes = read(lib);
        keep(lib, brushes, None);
    }
}

/// Make those of `brushes`, the brushes of `doc` when given, that `lib`'s styles use its brushes. Returns the names of
/// those left out because they don't stand alone.
fn keep(lib: &mut StyleLibrary, brushes: Vec<Brush>, doc: Option<&Document>) -> Vec<String> {
    let used = used(lib);
    let (mut kept, mut left_out) = (vec![], vec![]);
    for b in brushes.into_iter().filter(|b| used.contains(b.name.as_str())) {
        match standalone(&b, doc).and_then(|b| serde_json::to_value(b).ok()) {
            Some(v) => kept.push(v),
            None => left_out.push(b.name),
        }
    }
    lib.brushes = kept;
    left_out
}

/// A library's brushes beside those of the document its styles are added to.
pub(super) struct Brushes {
    theirs: Vec<Brush>,
    /// The document's brushes, then those that came along.
    ours: Vec<Brush>,
    /// The places in `theirs` and in `ours` of the first brush of each name.
    their_places: HashMap<String, usize>,
    our_places: HashMap<String, usize>,
    /// How many of `ours` the document had.
    had: usize,
    /// The names of the document's stored brushes, those that can't be read included
    /// ([`brush::stored_names`]).
    stored: HashSet<String>,
    /// `ours` as a library would hold them ([`standalone`]).
    plain: Vec<Option<Brush>>,
    /// Library brush name → its name in the document, filled in as they come.
    names: HashMap<String, String>,
    /// The brush names the library's styles use, in their strokes or pattern tiles.
    lib_used: HashSet<String>,
    /// Brush names referenced by document strokes, including in type paths, opacity masks,
    /// Shaper edits, symbols, graph designs, pattern tiles, graphic styles and the art of unused brushes.
    doc_used: HashSet<String>,
}

impl Brushes {
    /// The brushes of `lib` and `d` (none are read when the library holds none).
    pub(super) fn new(d: &Document, lib: &StyleLibrary) -> Self {
        let theirs = if lib.brushes.is_empty() { vec![] } else { read(lib) };
        let ours = if theirs.is_empty() { vec![] } else { brush::library(d) };
        let plain = ours.iter().map(|b| standalone(b, Some(d))).collect();
        let had = ours.len();
        let stored = brush::stored_names(d).map(str::to_string).collect();
        let lib_used = used(lib).into_iter().map(str::to_string).collect();
        let doc_used = if theirs.is_empty() { HashSet::new() } else { referenced_brush_names(d, &ours).collect() };
        let places = |brushes: &[Brush]| {
            let mut places = HashMap::with_capacity(brushes.len());
            for (i, b) in brushes.iter().enumerate() {
                places.entry(b.name.clone()).or_insert(i);
            }
            places
        };
        let (their_places, our_places) = (places(&theirs), places(&ours));
        Self { theirs, ours, their_places, our_places, had, stored, plain, names: HashMap::new(), lib_used, doc_used }
    }

    /// The library's brush `name`.
    fn their_brush(&self, name: &str) -> Option<&Brush> {
        self.theirs.get(*self.their_places.get(name)?)
    }

    /// Whether the document has a brush called `name`, one that can't be read or that came along included.
    fn has(&self, name: &str) -> bool {
        self.stored.contains(name) || self.our_places.contains_key(name)
    }

    fn is_at(&self, i: usize, def: &Brush) -> bool {
        self.plain[i].as_ref().is_some_and(|b| b.kind == def.kind)
    }

    /// Compare document brush `kept` with library brush `name` by definition when both exist,
    /// or by name when either is missing. A document brush that can't be read matches no brush
    /// that the library has.
    fn matches_name(&self, kept: &str, name: &str) -> bool {
        let Some(def) = self.their_brush(name) else { return kept == name };
        self.our_places.get(kept).map_or(kept == name && !self.stored.contains(kept), |&i| self.is_at(i, def))
    }

    /// Name the brushes of library style `candidate` as the document's style `have` names the same
    /// ones. A missing brush matches a library definition of the same name, which can be restored
    /// by [`Self::restore`]. False when a brush of theirs differs.
    pub(super) fn match_names(&self, candidate: &mut GraphicStyle, have: &GraphicStyle) -> bool {
        candidate.appearance.items.iter_mut().zip(&have.appearance.items).all(|(item, have)| {
            let AppearanceItem::Stroke(stroke) = item else { return true };
            let Some(name) = &mut stroke.brush else { return true };
            let kept = match have {
                AppearanceItem::Stroke(s) => s.brush.as_deref(),
                AppearanceItem::Fill(_) => None,
            };
            if let Some(kept) = kept {
                if !self.matches_name(kept, name) {
                    return false;
                }
                if *name != kept {
                    *name = kept.to_string();
                }
            }
            true
        })
    }

    /// Compare the brushes of document tile `have` and library tile `wanted` in stroke order, wherever
    /// each clip keeps its clipping path.
    pub(super) fn match_tile_names(&self, have: &[Arc<Node>], wanted: &[Arc<Node>]) -> bool {
        let (have, wanted) = (clipping_paths_on_top(have), clipping_paths_on_top(wanted));
        let (have, wanted) = (tile_brushes(&have), tile_brushes(&wanted));
        have.len() == wanted.len() && have.into_iter().zip(wanted).all(|(kept, name)| self.matches_name(kept, name))
    }

    /// Would [`Self::restore_tile`] add a brush for the document's pattern tile `art`?
    pub(super) fn restores_tile(&self, art: &[Arc<Node>]) -> bool {
        tile_brushes(art).into_iter().any(|name| !self.has(name) && self.their_places.contains_key(name))
    }

    /// Restore the brushes the strokes of the document's pattern tile `art` use that the document
    /// doesn't have, under those names, from the library.
    pub(super) fn restore_tile(&mut self, art: &[Arc<Node>]) {
        self.restore_names(tile_brushes(art).into_iter());
    }

    /// The name of the document's brush that library brush `def` matches: the one of the same name
    /// when that matches, else the first that does.
    fn ours_for(&self, def: &Brush) -> Option<String> {
        if self.our_places.get(&def.name).is_some_and(|&i| self.is_at(i, def)) {
            return Some(def.name.clone());
        }
        (0..self.ours.len()).find(|&i| self.is_at(i, def)).map(|i| self.ours[i].name.clone())
    }

    /// Restore the missing brushes the strokes of a reused style use, under the names they reference.
    pub(super) fn restore(&mut self, style: &GraphicStyle) {
        self.restore_names(style.brushes());
    }

    /// Add the library's brushes `names` that the document doesn't have, under those names.
    fn restore_names<'a>(&mut self, names: impl Iterator<Item = &'a str>) {
        for name in names {
            if !self.has(name)
                && let Some(def) = self.their_brush(name).cloned()
            {
                self.add(def);
            }
        }
    }

    /// Whether any brushes will be added to the document.
    pub(super) fn has_additions(&self) -> bool {
        self.ours.len() > self.had
    }

    pub(super) fn count(&self) -> usize {
        self.ours.len()
    }

    fn add(&mut self, new: Brush) {
        self.our_places.entry(new.name.clone()).or_insert(self.ours.len());
        self.plain.push(Some(new.clone()));
        self.ours.push(new);
    }

    /// Bring along the brushes of library style `g`, naming them as the document does: its own
    /// when it has the same brush (under any name), else the library's, added under a free name.
    pub(super) fn bring(&mut self, g: &mut GraphicStyle) {
        for item in &mut g.appearance.items {
            if let AppearanceItem::Stroke(stroke) = item
                && let Some(name) = &mut stroke.brush
            {
                *name = self.named(name);
            }
        }
    }

    /// Bring along the brushes the strokes of library pattern tile `art` use, as [`Self::bring`]
    /// does for a style's, and name them in `art` as the document does. Only the objects that hold
    /// a renamed stroke, and those that hold them, are copied.
    pub(super) fn bring_tile(&mut self, art: &mut [Arc<Node>]) {
        let renamed: HashMap<String, String> = tile_brushes(art)
            .into_iter()
            .filter_map(|name| {
                let placed = self.named(name);
                (placed != name).then(|| (name.to_string(), placed))
            })
            .collect();
        if !renamed.is_empty() {
            let mut masks = ChangedMasks::default();
            for n in art {
                if let Some(rewritten) = rename_strokes(n, &renamed, &mut masks) {
                    *n = rewritten;
                }
            }
        }
    }

    /// The document's name for library brush `name`, placing it the first time ([`Self::place`]).
    fn named(&mut self, name: &str) -> String {
        if let Some(placed) = self.names.get(name) {
            return placed.clone();
        }
        let placed = self.place(name);
        self.names.insert(name.to_string(), placed.clone());
        placed
    }

    fn place(&mut self, name: &str) -> String {
        let Some(def) = self.their_brush(name) else { return name.to_string() };
        if let Some(ours) = self.ours_for(def) {
            return ours;
        }
        let kind = def.kind.clone();
        // Reserving names referenced by document strokes or other library styles keeps those
        // strokes from picking up this brush by accident. The checks above find a reused style's
        // missing brush after [`Self::restore`] brings it in.
        let placed = unique_name(name, |n| self.has(n) || self.doc_used.contains(n) || (n != name && self.lib_used.contains(n)));
        self.add(Brush { name: placed.clone(), kind });
        placed
    }

    /// Add the brushes that came along to those `d` stores. Entries of its list that can't be read
    /// as brushes stay.
    pub(super) fn store(&self, d: &mut Document) {
        brush::append(d, &self.ours[self.had..]);
    }
}

/// The names of the brushes pattern tile `art` draws with, in [`art_brushes`] order.
fn tile_brushes(art: &[Arc<Node>]) -> Vec<&str> {
    let mut names = vec![];
    for n in art {
        art_brushes(n, false, &mut |b| names.push(b));
    }
    names
}

/// The first brush a tile draws with that the library does not include.
pub(super) fn missing_tile_brush<'a>(art: &'a [Arc<Node>], held: &[&str]) -> Option<&'a str> {
    tile_brushes(art).into_iter().find(|name| !held.contains(name))
}

/// Pattern tile `art` with its brush names blanked for artwork comparison, those of Shaper looks
/// that are never drawn included.
pub(super) fn tile_key(art: &[Arc<Node>]) -> Vec<Arc<Node>> {
    let mut renamed = HashMap::new();
    for n in art {
        art_brushes(n, true, &mut |name| {
            renamed.insert(name.to_string(), String::new());
        });
    }
    let mut art = art.to_vec();
    if !renamed.is_empty() {
        let mut masks = ChangedMasks::default();
        for n in &mut art {
            if let Some(rewritten) = rename_strokes(n, &renamed, &mut masks) {
                *n = rewritten;
            }
        }
    }
    art
}

/// Rewrite brush names in the node's strokes, including type paths, Shaper looks, mask art and children.
/// Return a copy only when the node or a descendant has a renamed stroke. `masks` is for all the trees
/// renamed with the same `renamed`.
fn rename_strokes(n: &Arc<Node>, renamed: &HashMap<String, String>, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    let mut out = None;
    if let Some(mask) = n.extras().mask.as_deref()
        && let Some(art) = masks.changed(&mask.art, |art, masks| rename_strokes(art, renamed, masks))
    {
        let copy = Arc::make_mut(out.get_or_insert_with(|| Arc::clone(n)));
        if let Some(mask) = copy.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
            mask.art = art;
        }
    }
    for (i, child) in n.children().into_iter().flatten().enumerate() {
        if let Some(child) = rename_strokes(child, renamed, masks) {
            let copy = Arc::make_mut(out.get_or_insert_with(|| Arc::clone(n)));
            if let Some(slot) = copy.children_mut().and_then(|children| children.get_mut(i)) {
                *slot = child;
            }
        }
    }
    let rename = |items: &mut [AppearanceItem]| {
        for it in items {
            if let AppearanceItem::Stroke(s) = it
                && s.brush_placement.is_none()
                && let Some(to) = s.brush.as_ref().and_then(|b| renamed.get(b))
            {
                s.brush = Some(to.clone());
            }
        }
    };
    let renames = |items: &[AppearanceItem]| {
        items.iter().any(
            |it| matches!(it, AppearanceItem::Stroke(s) if s.brush_placement.is_none() && s.brush.as_ref().is_some_and(|b| renamed.contains_key(b))),
        )
    };
    if renames(&n.appearance.items) {
        let copy = Arc::make_mut(out.get_or_insert_with(|| Arc::clone(n)));
        rename(&mut copy.appearance.items);
    }
    if let NodeKind::Text(t) = &n.kind
        && let Some(appearance) = &t.type_path_paint
        && renames(&appearance.items)
    {
        let copy = Arc::make_mut(out.get_or_insert_with(|| Arc::clone(n)));
        if let NodeKind::Text(t) = &mut copy.kind
            && let Some(appearance) = &mut t.type_path_paint
        {
            rename(&mut appearance.items);
        }
    }
    if recipe_looks(n).any(|look| renames(&look.items)) {
        let copy = Arc::make_mut(out.get_or_insert_with(|| Arc::clone(n)));
        if let Some(spec) = copy.extras_mut().shaper.as_deref_mut() {
            spec.looks_mut().for_each(|look| rename(&mut look.items));
        }
    }
    out
}

/// The brushes the document's styles `names` use, in their strokes or in the tiles of their
/// patterns, that the document doesn't have, each once.
pub(super) fn missing<'a>(d: &'a Document, names: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let (styles, tiles) = (by_name(&d.graphic_styles, |g| &g.name), by_name(&d.patterns, |p| &p.name));
    let drawn = names.filter_map(|n| styles.get(n).copied()).flat_map(|g| g.brushes_with_tiles(|name| tiles.get(name).copied()));
    let mut seen = HashSet::new();
    let mut used: Vec<&str> = drawn.filter(|b| seen.insert(*b)).collect();
    if !used.is_empty() {
        let have = brush::library(d);
        let have: HashSet<&str> = have.iter().map(|b| b.name.as_str()).collect();
        used.retain(|n| !have.contains(n));
    }
    used
}
