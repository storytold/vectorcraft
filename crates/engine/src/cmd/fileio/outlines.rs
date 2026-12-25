//! Type as outlines in all the art of a document that is opened or placed with its type as outlines
//! ([`super::load::outlined_if_asked`]): the objects of the layers, the art of opacity masks, and
//! the definitions of symbols, graph designs, patterns and brushes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::Value;
use vectorcraft_brush::{Brush, BrushKind, DOC_KEY};
use vectorcraft_color::Paint;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{AppearanceItem, Document, GraphDesign, Node, NodeId, NodeKind, PatternDef, symbol_overrides};
use vectorcraft_render::effects;

use crate::cmd::expand::has_seeded;
use crate::cmd::flatten::{LiveClipWork, in_clipping_path, outline_text_in_place};
use crate::cmd::graph::holds_total;

/// The paths, in a symbol's art, of the objects that an instance changes, each with whether one
/// changes the object's fill or stroke, which type takes as the paint of its characters.
type Paths = HashMap<Vec<u32>, bool>;

/// What the type of one document became.
#[derive(Default)]
pub(super) struct TypeOutliner {
    /// The work left for the regions of live objects in clipping paths, shared by all the art.
    work: LiveClipWork,
    /// Type stays in a live object of a clipping path that makes too many objects.
    too_many: bool,
    /// Type stays in a mask or a definition that would draw another way with its outlines.
    held: bool,
}

/// How the art of a mask or a definition is used, which tells the type in it that would draw another
/// way as outlines.
#[derive(Clone, Copy, Default)]
struct Use<'a> {
    /// The objects of a symbol's art that an instance changes.
    parts: Option<&'a Paths>,
    /// The art is drawn away from where it is stored: the pattern tiles of characters go with the
    /// type, and those of its outlines stay on the page.
    moved: bool,
    /// The art is drawn at other sizes: character strokes scale with the type, and the strokes of
    /// its outlines keep their weight.
    scaled: bool,
    /// The art is a graph design, whose type can hold the value of a column.
    totals: bool,
}

/// What an object is in.
#[derive(Clone, Copy, Default)]
struct Around {
    /// The outermost live Repeat or Blend, which places its copies or steps by the box of the type.
    copies: Option<NodeId>,
    /// An envelope, which bends the strokes and pattern tiles of outlines and not those of type.
    bent: bool,
    /// An object whose gradient or effects fit the box of its members, or whose fill or stroke has
    /// an effect.
    fitted: bool,
}

/// An object of type in some art.
struct Type {
    id: NodeId,
    /// [`Around::copies`].
    copies: Option<NodeId>,
    /// It would draw another way as outlines.
    differs: bool,
}

impl TypeOutliner {
    /// Make outlines of the type of `doc`: in the layers, in the opacity masks there, and once in
    /// each definition, however many objects use it.
    pub(super) fn document(&mut self, doc: &mut Document) {
        let mut texts = vec![];
        doc.walk(|n| texts.extend(is_type(n).then_some(n.id)));
        self.outline(doc, texts);
        let mut layers = std::mem::take(&mut doc.layers);
        for layer in &mut layers {
            self.masks(doc, layer, Use::default());
        }
        doc.layers = layers;
        self.definitions(doc);
    }

    /// One note for each reason type stays type.
    pub(super) fn warnings(&self) -> impl Iterator<Item = String> {
        [
            (self.too_many, "type in a clipping path that makes too many objects was not converted to outlines"),
            (
                self.held,
                "type in an opacity mask, symbol, graph design, pattern or brush that would look different as outlines was not converted to outlines",
            ),
        ]
        .into_iter()
        .filter(|(stays, _)| *stays)
        .map(|(_, note)| note.to_string())
    }

    fn outline(&mut self, doc: &mut Document, texts: Vec<NodeId>) {
        for text in texts {
            self.too_many |= outline_text_in_place(doc, text, &mut self.work, &|_| {}).is_err();
        }
    }

    /// `art` with the type of its objects as outlines, its opacity masks left as they are. Type
    /// that its use tells apart stays type. In the art of a symbol with a part that an instance
    /// changes, clipping type stays type too: its outlines can add an object, which moves what the
    /// paths of the parts name.
    fn objects(&mut self, doc: &mut Document, art: &Arc<Node>, used: Use) -> Arc<Node> {
        let mut texts = vec![];
        types(art, Around::default(), used, &mut texts);
        if texts.is_empty() {
            return Arc::clone(art);
        }
        let paths = used.parts.filter(|paths| !paths.is_empty());
        let paints = paths.into_iter().flatten().filter(|(_, paints)| **paints);
        // A gradient that an instance gives a group fits the box of the type in it.
        let mut painted: HashSet<NodeId> = HashSet::new();
        for part in paints.filter_map(|(path, _)| symbol_overrides::part(art, path)) {
            part.walk(&mut |n| painted.extend(is_type(n).then_some(n.id)));
        }
        // The objects of a document are found by id in its layers.
        let layers = std::mem::replace(&mut doc.layers, vec![Arc::clone(art)]);
        let all = texts.len();
        texts.retain(|t| {
            let moves_parts = paths.is_some() && in_clipping_path(doc, t.id);
            // A live object in a clipping path becomes the region it clips to, its copies in place.
            let spaces_copies = t.copies.is_some_and(|live| !in_clipping_path(doc, live));
            !(t.differs || painted.contains(&t.id) || moves_parts || spaces_copies)
        });
        self.held |= texts.len() < all;
        self.outline(doc, texts.into_iter().map(|t| t.id).collect());
        let outlined = std::mem::replace(&mut doc.layers, layers);
        outlined.into_iter().next().unwrap_or_else(|| Arc::clone(art))
    }

    /// Make outlines of the type in the opacity masks of `art` and of the objects in it, masks
    /// within the art of masks included. Objects without such type stay shared.
    fn masks(&mut self, doc: &mut Document, art: &mut Arc<Node>, used: Use) {
        // The paths of a symbol's parts name no object of a mask.
        if let Some(changed) = self.with_masks_outlined(doc, art, Use { parts: None, ..used }) {
            *art = Arc::new(changed);
        }
    }

    fn with_masks_outlined(&mut self, doc: &mut Document, n: &Node, used: Use) -> Option<Node> {
        let mask = n.extras().mask.as_ref().and_then(|mask| {
            let mut art = self.objects(doc, &mask.art, used);
            self.masks(doc, &mut art, used);
            (!Arc::ptr_eq(&art, &mask.art)).then_some(art)
        });
        // An envelope bends the masks of its contents, and copies and steps take theirs along.
        let live = places_by_box(n) || matches!(n.kind, NodeKind::Envelope { .. });
        let used = Use { moved: used.moved || live, scaled: used.scaled || live, ..used };
        let children: Vec<(usize, Node)> =
            n.children().into_iter().flatten().enumerate().filter_map(|(i, c)| Some((i, self.with_masks_outlined(doc, c, used)?))).collect();
        if mask.is_none() && children.is_empty() {
            return None;
        }
        let mut out = n.clone();
        if let Some(art) = mask
            && let Some(mask) = out.extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
        if let Some(members) = out.children_mut() {
            for (i, child) in children {
                if let Some(member) = members.get_mut(i) {
                    *member = Arc::new(child);
                }
            }
        }
        Some(out)
    }

    /// `art`, the art of a definition, with its type as outlines. Its objects keep their type when
    /// `same` finds that their outlines change what uses of the definition are measured by.
    fn definition(&mut self, doc: &mut Document, art: &Arc<Node>, used: Use, same: impl Fn(&Node, &Node) -> bool) -> Arc<Node> {
        let mut out = self.objects(doc, art, used);
        if !Arc::ptr_eq(&out, art) && !same(art, &out) {
            self.held = true;
            out = Arc::clone(art);
        }
        self.masks(doc, &mut out, used);
        out
    }

    fn definitions(&mut self, doc: &mut Document) {
        let mut brushes = stored_brushes(doc);
        let brush_type = brushes.iter().any(|(_, b)| b.art().into_iter().any(holds_type));
        // The layers' art is already done, so what is left is in the definitions.
        if !brush_type && !doc.art_roots().skip(doc.layers.len()).any(|art| holds_type(art)) {
            return;
        }
        let uses = Uses::of(doc, &brushes);
        let arts: Vec<(String, Arc<Node>)> = doc.symbols.iter().map(|s| (s.name.clone(), Arc::clone(&s.art))).collect();
        for (i, (name, art)) in arts.iter().enumerate() {
            let measured = uses.measured.contains(name);
            let used = Use { parts: uses.parts.get(name), moved: true, scaled: uses.scaled.contains(name), totals: false };
            let out = self.definition(doc, art, used, |a, b| !measured || same_box(a.geometric_bounds(), b.geometric_bounds()));
            if let Some(symbol) = doc.symbols.get_mut(i) {
                symbol.art = out;
            }
        }
        let designs: Vec<Arc<Node>> = doc.graph_designs.iter().map(|d| Arc::clone(&d.art)).collect();
        for (i, art) in designs.iter().enumerate() {
            let mut out = self.definition(doc, art, Use { parts: None, moved: true, scaled: true, totals: true }, same_design);
            if !Arc::ptr_eq(&out, art) && out.count_with_masks() > GraphDesign::MAX_NODES {
                self.held = true;
                out = Arc::clone(art);
            }
            if let Some(design) = doc.graph_designs.get_mut(i) {
                design.art = out;
            }
        }
        // The document keeps its patterns meanwhile: type can be painted with another one.
        for (i, mut pattern) in doc.patterns.clone().into_iter().enumerate() {
            self.pattern(doc, &mut pattern);
            if let Some(stored) = doc.patterns.get_mut(i) {
                *stored = pattern;
            }
        }
        if let Some(mut edit) = doc.pattern_edit.take() {
            if let Some(original) = &mut edit.original {
                self.pattern(doc, original);
            }
            doc.pattern_edit = Some(edit);
        }
        if brush_type {
            for (slot, brush) in &mut brushes {
                self.brush(doc, *slot, brush);
            }
        }
    }

    /// A pattern repeats by its stored tile, whatever the box of its art.
    fn pattern(&mut self, doc: &mut Document, pattern: &mut PatternDef) {
        for art in &mut pattern.art {
            *art = self.definition(doc, art, Use::default(), |_, _| true);
        }
    }

    /// `brush`, the entry `slot` of the stored library, written back when its type became outlines.
    /// Art and Pattern brushes bend paths and leave type out, so theirs stays type, as does the
    /// type of art with random effects, which are seeded by the ids of the objects.
    fn brush(&mut self, doc: &mut Document, slot: usize, brush: &mut Brush) {
        if !brush.art().into_iter().any(holds_type) {
            return;
        }
        let scatter = match &mut brush.kind {
            BrushKind::Scatter(scatter) if !has_seeded(&scatter.art) => scatter,
            _ => {
                self.held = true;
                return;
            }
        };
        // The objects of brushes can have the ids of others.
        let own = Arc::new(doc.reid(&scatter.art));
        let same = |a: &Node, b: &Node| same_box(a.visual_bounds(), b.visual_bounds()) && same_box(a.geometric_bounds(), b.geometric_bounds());
        // The strokes of the art scale with its copies.
        let out = self.definition(doc, &own, Use { moved: true, ..Use::default() }, same);
        if Arc::ptr_eq(&out, &own) {
            return;
        }
        scatter.art = Arc::unwrap_or_clone(out);
        if let Ok(stored) = serde_json::to_value(&*brush)
            && let Some(entry) = doc.unknown.get_mut(DOC_KEY).and_then(Value::as_array_mut).and_then(|list| list.get_mut(slot))
        {
            *entry = stored;
        }
    }
}

fn is_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_))
}

/// Does `n` hold type, opacity masks included?
fn holds_type(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |c| found |= is_type(c));
    found
}

/// Add the type of `n` and the objects in it to `out`, opacity masks left out. `around` tells what
/// `n` is in.
fn types(n: &Node, around: Around, used: Use, out: &mut Vec<Type>) {
    if let NodeKind::Text(t) = &n.kind {
        let tiled = |paint: &Paint| matches!(paint, Paint::Pattern { .. });
        let runs = t.runs.iter().any(|run| {
            let style = &run.style;
            // Outlines hold no inline graphics.
            run.inline.is_some()
                || ((used.scaled || around.bent) && style.has_stroke())
                || ((used.moved || around.bent) && (tiled(&style.fill) || tiled(&style.stroke)))
        });
        // Random effects are seeded by the id of the object, and the outlines have another one.
        // Crop marks stand around the box of the type.
        let differs = runs || around.fitted || has_seeded(n) || effects::has_crop_marks(n) || (used.totals && holds_total(n));
        out.push(Type { id: n.id, copies: around.copies, differs });
    }
    // The effects of a fill or stroke work on type as one shape, and on each piece of its outlines
    // (such as those of a run of another color) by itself.
    let painted_with_effects = |item: &AppearanceItem| effects::paints(item) && item.effects().iter().any(|e| e.visible);
    let fits = n.appearance.has_unplaced_gradient()
        || effects::has_geometry(&n.appearance.effects)
        || effects::has_crop_marks(n)
        || n.appearance.items.iter().any(painted_with_effects);
    let inside = Around {
        copies: around.copies.or(places_by_box(n).then_some(n.id)),
        bent: around.bent || matches!(n.kind, NodeKind::Envelope { .. }),
        fitted: around.fitted || fits,
    };
    for child in n.children().into_iter().flatten() {
        types(child, inside, used, out);
    }
}

/// Does `n` place copies or steps by the boxes of the objects in it?
fn places_by_box(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. })
}

/// The brushes of `doc`'s stored library that read as one, each with its place in the library.
fn stored_brushes(doc: &Document) -> Vec<(usize, Brush)> {
    let stored = doc.unknown.get(DOC_KEY).and_then(Value::as_array);
    stored.into_iter().flatten().enumerate().filter_map(|(slot, raw)| Some((slot, Brush::from_json(raw.clone()).ok()?))).collect()
}

/// What the uses of the symbols of a document ask of their art, by the symbols' names.
#[derive(Default)]
struct Uses {
    /// The parts of each symbol that instances change.
    parts: HashMap<String, Paths>,
    /// The symbols whose box takes part in placing art: those with 9-slice guides, which stand at
    /// fractions of the box, those in a Repeat, a Blend, a graph design or a brush, those shown as
    /// inline graphics, and those in their art.
    measured: HashSet<String>,
    /// The symbols drawn at another size than their art's, and those in their art.
    scaled: HashSet<String>,
}

impl Uses {
    fn of(doc: &Document, brushes: &[(usize, Brush)]) -> Self {
        let mut uses = Self::default();
        uses.measured.extend(doc.symbols.iter().filter(|s| doc.symbol_nine_slice(&s.name).is_some()).map(|s| s.name.clone()));
        for art in doc.art_roots() {
            uses.note(art, false, false);
        }
        for art in doc.graph_designs.iter().map(|d| &*d.art).chain(brushes.iter().flat_map(|(_, b)| b.art())) {
            uses.note(art, true, true);
        }
        uses.measured = with_nested(doc, uses.measured);
        uses.scaled = with_nested(doc, uses.scaled);
        uses
    }

    /// Note the instances in `n`, opacity masks included. `measured` and `scaled` tell that art
    /// around `n` places it by its box or draws it at other sizes.
    fn note(&mut self, n: &Node, measured: bool, scaled: bool) {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                let extras = n.extras();
                for o in &extras.symbol_overrides {
                    *self.parts.entry(symbol.clone()).or_default().entry(o.path.clone()).or_default() |= o.fill.is_some() || o.stroke.is_some();
                }
                if measured {
                    self.measured.insert(symbol.clone());
                }
                if scaled || !keeps_size(*xf) || n.art_stroke_scale() != 1.0 || extras.perspective.is_some() {
                    self.scaled.insert(symbol.clone());
                }
            }
            NodeKind::Text(t) => {
                for art in t.runs.iter().filter_map(|run| run.inline.as_ref()) {
                    self.measured.insert(art.symbol.clone());
                    self.scaled.insert(art.symbol.clone());
                }
            }
            _ => {}
        }
        let placed = places_by_box(n);
        let (measured, scaled) = (measured || placed, scaled || placed || matches!(n.kind, NodeKind::Envelope { .. }));
        for child in n.children().into_iter().flatten() {
            self.note(child, measured, scaled);
        }
        if let Some(mask) = &n.extras().mask {
            self.note(&mask.art, measured, scaled);
        }
    }
}

/// `names` with the symbols that instances in their art show, however deep.
fn with_nested(doc: &Document, mut names: HashSet<String>) -> HashSet<String> {
    let mut arts: HashMap<&str, &Node> = HashMap::new();
    for symbol in &doc.symbols {
        arts.entry(&symbol.name).or_insert(&symbol.art);
    }
    let mut left: Vec<&Node> = names.iter().filter_map(|name| arts.get(name.as_str()).copied()).collect();
    while let Some(art) = left.pop() {
        walk_with_masks(art, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && names.insert(symbol.clone())
            {
                left.extend(arts.get(symbol.as_str()).copied());
            }
        });
    }
    names
}

/// Does `xf` only move, turn and mirror?
fn keeps_size(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    [a.hypot(b) - 1.0, c.hypot(d) - 1.0, a * c + b * d].iter().all(|v| v.abs() < 1e-6)
}

/// Are `a` and `b` the same box, up to rounding?
fn same_box(a: Option<Rect>, b: Option<Rect>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Does a graph fit design art `b` as it fits `a`: by the box of its backmost object, or by its own,
/// and with no more objects than a design may have?
fn same_design(a: &Node, b: &Node) -> bool {
    let backmost = |n: &Node| n.children().and_then(|c| c.first()).and_then(|c| c.geometric_bounds());
    same_box(a.geometric_bounds(), b.geometric_bounds()) && same_box(backmost(a), backmost(b)) && b.count_with_masks() <= GraphDesign::MAX_NODES
}
