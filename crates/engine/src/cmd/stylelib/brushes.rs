//! The brushes graphic style libraries keep: the definitions their styles' strokes name, standing
//! alone like the styles ([`standalone`]), and how they come into a document with the styles.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use vectorcraft_brush::{self as brush, Brush, BrushKind};
use vectorcraft_color::Paint;
use vectorcraft_doc::style_libs::unlink_paint;
use vectorcraft_doc::swatches::{graph_paints, map_node_paints, node_paints, walk_with_masks};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, GraphicStyle, Node, NodeKind, StyleLibrary};

use crate::cmd::brushsym::referenced_brush_names;
use crate::cmd::unique_name;

/// `b` as a library holds it: its art unlinked from swatches and graphic styles, with pattern tiles
/// detached from their source swatches. The art keeps its ids, which seed the random settings of
/// its effects. `None` when the brush art holds an object
/// other than a path, compound path or group (an image, type or a gradient mesh, for example), or
/// uses a symbol, a pattern or another brush.
fn standalone(b: &Brush) -> Option<Brush> {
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
    for art in b.art_mut() {
        map_node_paints(art, &mut |p| {
            let mut plain = p.clone();
            unlink_paint(&mut plain);
            (plain != *p).then_some(plain)
        });
        unlink_recipe_paints(art);
        drop_style_links(art);
    }
    Some(b)
}

/// The looks a Shaper group's recipe gives its faces and strokes.
fn recipe_looks(n: &Node) -> impl Iterator<Item = &Appearance> {
    n.extras()
        .shaper
        .iter()
        .flat_map(|spec| spec.faces.iter().filter_map(|f| f.paint.as_ref()).chain(spec.edges.iter().filter_map(|e| e.paint.as_ref())))
}

/// Unlink the Shaper recipe looks of `n` and its subtree, opacity masks included, from swatches.
fn unlink_recipe_paints(n: &mut Node) {
    if let Some(e) = n.extras_if_any() {
        if let Some(mask) = e.mask.as_deref_mut() {
            unlink_recipe_paints(Arc::make_mut(&mut mask.art));
        }
        if let Some(spec) = e.shaper.as_deref_mut() {
            let looks = spec.faces.iter_mut().filter_map(|f| f.paint.as_mut()).chain(spec.edges.iter_mut().filter_map(|e| e.paint.as_mut()));
            looks.flat_map(|look| look.items.iter_mut()).for_each(|item| unlink_paint(item.paint_mut()));
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        unlink_recipe_paints(Arc::make_mut(c));
    }
}

/// Is `art` made only of vector objects that name no pattern, brush or symbol?
fn stands_alone(art: &Node) -> bool {
    let mut alone = true;
    walk_with_masks(art, &mut |n| {
        alone &= matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. })
            && !n.appearance.items.iter().any(|it| matches!(it, AppearanceItem::Stroke(s) if s.brush.is_some()))
            && !node_paints(n).chain(graph_paints(n)).any(|p| matches!(p, Paint::Pattern { .. }))
            && vectorcraft_render::effects::appearance_graphic_symbols(&n.appearance).is_empty()
            && recipe_looks(n).all(|look| {
                !look
                    .items
                    .iter()
                    .any(|it| matches!(it.paint(), Paint::Pattern { .. }) || matches!(it, AppearanceItem::Stroke(s) if s.brush.is_some()))
                    && vectorcraft_render::effects::appearance_graphic_symbols(look).is_empty()
            });
    });
    alone
}

/// Unlink `n` and its subtree, opacity masks included, from the graphic styles of its document.
fn drop_style_links(n: &mut Node) {
    if let Some(e) = n.extras_if_any() {
        if let Some(mask) = e.mask.as_deref_mut() {
            drop_style_links(Arc::make_mut(&mut mask.art));
        }
        if e.graphic_style.is_some() {
            n.extras_mut().graphic_style = None;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        drop_style_links(Arc::make_mut(c));
    }
}

/// The brushes `lib` holds.
fn read(lib: &StyleLibrary) -> Vec<Brush> {
    brush::parse_library(&Value::Array(lib.brushes.clone()))
}

/// Give `lib` the brushes of `d` that its styles use. Returns the names of those it can't hold
/// ([`standalone`]), which are left out.
pub(super) fn fill_in(lib: &mut StyleLibrary, d: &Document) -> Vec<String> {
    if lib.styles.iter().all(|g| g.brushes().next().is_none()) {
        return vec![];
    }
    keep(lib, brush::library(d))
}

/// Keep the brushes a library file holds that its styles use and that stand alone, in the form
/// [`standalone`] gives them.
pub(super) fn tidy(lib: &mut StyleLibrary) {
    if !lib.brushes.is_empty() {
        let brushes = read(lib);
        keep(lib, brushes);
    }
}

/// Make those of `brushes` that `lib`'s styles use its brushes. Returns the names of those left out
/// because they don't stand alone.
fn keep(lib: &mut StyleLibrary, brushes: Vec<Brush>) -> Vec<String> {
    let used: HashSet<&str> = lib.styles.iter().flat_map(GraphicStyle::brushes).collect();
    let (mut kept, mut left_out) = (vec![], vec![]);
    for b in brushes.into_iter().filter(|b| used.contains(b.name.as_str())) {
        match standalone(&b).and_then(|b| serde_json::to_value(b).ok()) {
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
    /// How many of `ours` the document had.
    had: usize,
    /// `ours` as a library would hold them ([`standalone`]).
    plain: Vec<Option<Brush>>,
    /// Library brush name → its name in the document, filled in as they come.
    names: HashMap<String, String>,
    /// The brush names the library's styles use.
    lib_used: HashSet<String>,
    /// Brush names referenced by document strokes, including in type paths, opacity masks,
    /// symbols, graph designs, pattern tiles, graphic styles and the art of unused brushes.
    doc_used: HashSet<String>,
}

impl Brushes {
    /// The brushes of `lib` and `d` (none are read when the library holds none).
    pub(super) fn new(d: &Document, lib: &StyleLibrary) -> Self {
        let theirs = if lib.brushes.is_empty() { vec![] } else { read(lib) };
        let ours = if theirs.is_empty() { vec![] } else { brush::library(d) };
        let plain = ours.iter().map(standalone).collect();
        let had = ours.len();
        let lib_used = lib.styles.iter().flat_map(GraphicStyle::brushes).map(str::to_string).collect();
        let doc_used = if theirs.is_empty() { HashSet::new() } else { referenced_brush_names(d, &ours).collect() };
        Self { theirs, ours, had, plain, names: HashMap::new(), lib_used, doc_used }
    }

    fn is_at(&self, i: usize, def: &Brush) -> bool {
        self.plain[i].as_ref().is_some_and(|b| b.kind == def.kind)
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
            let (Some(kept), Some(def)) = (kept, self.theirs.iter().find(|b| b.name == *name)) else {
                // Leave the names for the style comparison to check.
                return true;
            };
            if let Some(i) = self.ours.iter().position(|b| b.name == kept) {
                if !self.is_at(i, def) {
                    return false;
                }
                *name = kept.to_string();
                true
            } else {
                kept == name.as_str()
            }
        })
    }

    /// Restore the missing brushes of a reused style under the names it already references.
    pub(super) fn restore(&mut self, style: &GraphicStyle) {
        for name in style.brushes() {
            if !self.ours.iter().any(|b| b.name == name)
                && let Some(def) = self.theirs.iter().find(|b| b.name == name)
            {
                self.add(def.clone());
            }
        }
    }

    /// Whether any brushes will be added to the document.
    pub(super) fn has_additions(&self) -> bool {
        self.ours.len() > self.had
    }

    fn add(&mut self, new: Brush) {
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
                if !self.names.contains_key(name) {
                    let placed = self.place(name);
                    self.names.insert(name.clone(), placed);
                }
                name.clone_from(&self.names[name.as_str()]);
            }
        }
    }

    fn place(&mut self, name: &str) -> String {
        let Some(def) = self.theirs.iter().find(|b| b.name == name) else { return name.to_string() };
        if self.ours.iter().position(|b| b.name == name).is_some_and(|i| self.is_at(i, def)) {
            return name.to_string();
        }
        if let Some(i) = (0..self.ours.len()).find(|&i| self.is_at(i, def)) {
            return self.ours[i].name.clone();
        }
        // Reserving names referenced by document strokes or other library styles keeps those
        // strokes from picking up this brush by accident. The checks above find a reused style's
        // missing brush after [`Self::restore`] brings it in.
        let placed =
            unique_name(name, |n| self.ours.iter().any(|b| b.name == n) || self.doc_used.contains(n) || (n != name && self.lib_used.contains(n)));
        self.add(Brush { name: placed.clone(), kind: def.kind.clone() });
        placed
    }

    /// Add the brushes that came along to those `d` stores. Entries of its list that can't be read
    /// as brushes stay.
    pub(super) fn store(&self, d: &mut Document) {
        let added = &self.ours[self.had..];
        if added.is_empty() {
            return;
        }
        match d.unknown.get_mut(brush::DOC_KEY).and_then(Value::as_array_mut) {
            Some(stored) => stored.extend(added.iter().filter_map(|b| serde_json::to_value(b).ok())),
            None => brush::store(d, &self.ours),
        }
    }
}

/// The brushes the document's styles `names` use that the document doesn't have, each once.
pub(super) fn missing<'a>(d: &'a Document, names: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut used: Vec<&str> = vec![];
    for b in names.filter_map(|n| d.graphic_style(n)).flat_map(GraphicStyle::brushes) {
        if !used.contains(&b) {
            used.push(b);
        }
    }
    if !used.is_empty() {
        let have = brush::library(d);
        used.retain(|n| !have.iter().any(|b| b.name == *n));
    }
    used
}
