//! Patterns a definition can't hold as they are: ones whose tiles aren't a grid, or whose art
//! reaches past the tile. The tiling repeats on its period ([`PatternDef::period`]), so the art of
//! one period, cut at its edge, is a grid tile that draws the same pattern.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, FillRule, Point, Rect, Vec2};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeExtras, NodeId, NodeKind, PatternDef, Scaling};

use super::paints::art_within;
use super::{MAX_NEST, Writer, copies};

/// The most objects the copies of a pattern's art in one period may hold, the art of their symbols
/// included.
const MAX_FOLDED: usize = 20_000;
/// The most copies looked at to find those that reach into the period.
const MAX_COPIES: usize = 4_000_000;
/// How far, in points, art may reach into the period without being seen there, and two copies may
/// lie apart and still be the same (at most a ten-thousandth of the period's shorter side).
const SLACK: f64 = 1e-3;

#[cfg(test)]
thread_local! {
    /// The most objects one period may hold on this thread.
    pub(in crate::ai_editing) static FOLD_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_FOLDED) };
}

/// The most objects one period may hold.
#[cfg(not(test))]
const fn max_folded() -> usize {
    MAX_FOLDED
}

#[cfg(test)]
fn max_folded() -> usize {
    FOLD_LIMIT.with(std::cell::Cell::get)
}

/// What a pattern's definition holds.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TileForm {
    /// The tile and its art.
    Tile,
    /// One period of the tiling, with the art that reaches into it ([`Fold`]).
    Period,
}

/// What a pattern's definition holds and how deep its tiles nest ([`super::paints::tile_levels`]);
/// `None` when it can't be defined.
pub(super) type NestedForm = Option<(TileForm, u32)>;

/// One period of a pattern's tiling.
pub(super) struct Fold {
    /// The period from the tile's origin, in the art's coordinates.
    pub(super) cell: Rect,
    /// The copies of the art that reach into it, in paint order: how far each is moved, and the
    /// index of its object in [`PatternDef::art`].
    copies: Vec<(Vec2, usize)>,
    /// [`SLACK`] for this period.
    slack: f64,
}

impl Fold {
    /// One period of `def`, a pattern of `doc`; `None` when the tile has no area, nothing reaches
    /// into the period, finding what does takes more than [`MAX_COPIES`] copies, the copies hold
    /// more than [`MAX_FOLDED`] objects, or a clipping group
    /// around them would nest deeper than a document may.
    pub(super) fn of(def: &PatternDef, doc: &Document) -> Option<Self> {
        let t = def.tile;
        let cell = def.swatch_bounds();
        let sizes = [t.width(), t.height(), cell.width(), cell.height()];
        if !sizes.iter().all(|v| v.is_finite() && *v > 0.0) || !(cell.x0.is_finite() && cell.y0.is_finite()) {
            return None;
        }
        let mut masks = HashMap::new();
        if def.art.iter().any(|n| depth(n, &mut masks) >= vectorcraft_doc::MAX_DEPTH) {
            return None;
        }
        let slack = SLACK.min(1e-4 * cell.width().min(cell.height()));
        let reach: Vec<Reach> = def.art.iter().map(|n| Reach::of(n)).collect();
        let mut counted = HashMap::new();
        let counts: Vec<usize> = def.art.iter().map(|n| objects(n, doc, 0, &mut counted)).collect();
        let mut copies = vec![];
        let mut total = 0usize;
        // The canvas draws the period from the same tiles, in the same order.
        let offsets = def.offsets_covering(Rect::from_origin_size(Point::ORIGIN, cell.size()));
        if offsets.len().saturating_mul(def.art.len()) > MAX_COPIES {
            return None;
        }
        for o in offsets {
            for (i, (reach, count)) in reach.iter().zip(&counts).enumerate() {
                if !reach.seen_in(cell, o, slack) {
                    continue;
                }
                total = total.saturating_add(*count);
                if total > max_folded() {
                    return None;
                }
                copies.push((o, i));
            }
        }
        (!copies.is_empty()).then_some(Self { cell, copies, slack })
    }

    /// The anchors and mesh points that the copies of the art of `def` in the period hold in all, when
    /// they hold an object of the art more than once.
    pub(super) fn repeated_anchors(&self, def: &PatternDef) -> Option<usize> {
        let mut seen = HashSet::new();
        if self.copies.iter().all(|(_, i)| seen.insert(*i)) {
            return None;
        }
        let each: Vec<usize> = def.art.iter().map(|n| copies::anchors_held(n)).collect();
        Some(self.copies.iter().filter_map(|(_, i)| each.get(*i)).fold(0, |all, n| all.saturating_add(*n)))
    }
}

/// Where an object of a pattern's art draws.
enum Reach {
    Nowhere,
    Within(Rect),
    /// Not surely within its box (effects, brush art, symbols, type and live objects).
    Unknown,
}

impl Reach {
    fn of(n: &Node) -> Self {
        if !measured(n) {
            return Self::Unknown;
        }
        n.visual_bounds().map_or(Self::Nowhere, Self::Within)
    }

    /// Whether the object, moved by `o`, may be seen in `cell`: whether more of it than `slack` is
    /// there, or, for an object narrower than twice that, half of it.
    fn seen_in(&self, cell: Rect, o: Vec2, slack: f64) -> bool {
        match self {
            Self::Nowhere => false,
            Self::Unknown => true,
            Self::Within(b) => {
                let b = *b + o;
                let within = |b0: f64, b1: f64, c0: f64, c1: f64| {
                    let inside = b1.min(c1) - b0.max(c0);
                    inside > slack || (inside > 0.0 && 2.0 * inside >= b1 - b0)
                };
                within(b.x0, b.x1, cell.x0, cell.x1) && within(b.y0, b.y1, cell.y0, cell.y1)
            }
        }
    }
}

/// Does `n` draw within its visual box ([`Node::visual_bounds`]) only: images, paths without brush
/// art, and groups of them, without effects?
fn measured(n: &Node) -> bool {
    let ap = &n.appearance;
    if !ap.effects.is_empty() || ap.items.iter().any(|i| !i.effects().is_empty()) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => ap.painted_strokes().all(|s| s.brush.is_none()),
        NodeKind::Image(_) => ap.items.is_empty(),
        // The clipping path keeps the other members within it.
        NodeKind::Group { clip: true, .. } => {
            ap.items.is_empty()
                && n.clipping_path().is_some_and(|c| matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && measured(c))
        }
        NodeKind::Group { children, clip: false } => ap.items.is_empty() && children.iter().all(|c| measured(c)),
        _ => false,
    }
}

/// The objects of `n`, its opacity masks' art and the art of its symbol instances included, those in
/// other symbols' art too down to [`MAX_NEST`] (deeper art isn't written). `counted` keeps the count
/// of each symbol's art at each level.
fn objects<'a>(n: &'a Node, doc: &'a Document, level: u32, counted: &mut HashMap<(&'a str, u32), usize>) -> usize {
    let mut total = 0usize;
    let mut used = vec![];
    vectorcraft_doc::swatches::walk_with_mask_uses([n], &mut |c, uses| {
        total = total.saturating_add(uses);
        if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
            used.push((symbol.as_str(), uses));
        }
    });
    if level >= MAX_NEST {
        return total;
    }
    for (name, uses) in used {
        let count = match counted.get(&(name, level)) {
            Some(&count) => count,
            None => {
                let count = doc.symbols.iter().find(|s| s.name == name).map_or(0, |s| objects(&s.art, doc, level + 1, counted));
                counted.insert((name, level), count);
                count
            }
        };
        total = total.saturating_add(count.saturating_mul(uses));
    }
    total
}

/// How many levels of objects `n` holds, itself and its opacity masks' art included. `masks` keeps the levels
/// of the art of each mask, by the address of the art, which stays in memory and unchanged.
fn depth(n: &Node, masks: &mut HashMap<*const Node, usize>) -> usize {
    let members = n.children().into_iter().flatten().map(|c| depth(c, masks)).max().unwrap_or(0);
    let Some(mask) = n.extras().mask.as_ref() else { return 1 + members };
    let levels = match masks.get(&Arc::as_ptr(&mask.art)) {
        Some(&levels) => levels,
        None => {
            let levels = depth(&mask.art, masks);
            masks.insert(Arc::as_ptr(&mask.art), levels);
            levels
        }
    };
    1 + members.max(levels)
}

/// Does `a` moved by `d` draw what `b` draws, their points at most `slack` apart? For objects
/// [`Writer::opaque`] passes, whose looks hold no coordinates.
fn same_moved(a: &Node, b: &Node, d: Vec2, slack: f64) -> bool {
    let near = |p: Point, q: Point| (q - p - d).hypot() <= slack;
    let all = |a: &[Arc<Node>], b: &[Arc<Node>]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_moved(a, b, d, slack));
    if a.appearance != b.appearance || !same_extras(a.extras(), b.extras()) {
        return false;
    }
    match (&a.kind, &b.kind) {
        (NodeKind::Image(a), NodeKind::Image(b)) => {
            let (w, h) = (f64::from(a.width), f64::from(a.height));
            (&a.key, a.width, a.height, &a.link) == (&b.key, b.width, b.height, &b.link)
                && [(0.0, 0.0), (w, 0.0), (0.0, h)].iter().all(|&p| near(a.xf * Point::from(p), b.xf * Point::from(p)))
        }
        (NodeKind::Path { path: p, rule: r, .. }, NodeKind::Path { path: q, rule: s, .. }) => {
            r == s
                && p.subpaths.len() == q.subpaths.len()
                && p.subpaths.iter().zip(&q.subpaths).all(|(p, q)| {
                    p.closed == q.closed
                        && p.anchors.len() == q.anchors.len()
                        && p.anchors.iter().zip(q.anchors.iter()).all(|(x, y)| near(x.p, y.p) && near(x.h_in, y.h_in) && near(x.h_out, y.h_out))
                })
        }
        (NodeKind::Compound { children: a, rule: r }, NodeKind::Compound { children: b, rule: s }) => r == s && all(a, b),
        (NodeKind::Group { children: a, clip: r }, NodeKind::Group { children: b, clip: s }) => r == s && all(a, b),
        _ => false,
    }
}

/// Whether the extras match apart from the axes of connector ports, which draw nothing.
fn same_extras(a: &NodeExtras, b: &NodeExtras) -> bool {
    if a.port_frame.is_none() && a.port_segment_delta.is_none() && b.port_frame.is_none() && b.port_segment_delta.is_none() {
        return a == b;
    }
    let without_ports = |e: &NodeExtras| NodeExtras { port_frame: None, port_segment_delta: None, ..e.clone() };
    without_ports(a) == without_ports(b)
}

impl Writer<'_> {
    /// The art of period `fold` of pattern `def`: the copies that reach into it, without those that
    /// lie exactly under another copy that hides them, in one group clipped to the period when any
    /// reaches past it.
    pub(super) fn folded_art(&mut self, def: &PatternDef, fold: &Fold) -> Vec<Arc<Node>> {
        let opaque: Vec<bool> = def.art.iter().map(|n| self.opaque(n)).collect();
        // The opaque copies kept, by the place of their box's center in steps of the slack.
        let mut kept: HashMap<(i64, i64), Vec<(Vec2, &Node)>> = HashMap::new();
        let mut art = vec![];
        // The copy on top is the one kept.
        for &(o, i) in fold.copies.iter().rev() {
            let (Some(a), Some(opaque)) = (def.art.get(i), opaque.get(i)) else { continue };
            if let Some(b) = a.geometric_bounds().filter(|_| *opaque) {
                let c = b.center() + o;
                let (x, y) = ((c.x / fold.slack).floor() as i64, (c.y / fold.slack).floor() as i64);
                let hidden = (-1..=1)
                    .flat_map(|i| (-1..=1).map(move |j| (x.saturating_add(i), y.saturating_add(j))))
                    .any(|at| kept.get(&at).is_some_and(|over| over.iter().any(|(s, b)| same_moved(a, b, o - *s, fold.slack))));
                if hidden {
                    continue;
                }
                kept.entry((x, y)).or_default().push((o, a.as_ref()));
            }
            // Patterns in the art move with it, as the canvas draws them.
            let scaling = Scaling { patterns: true, ..Scaling::default() };
            let named = self.art_to_copy(a);
            art.push(Arc::new(vectorcraft_doc::pattern::placed_copy(&named, Affine::translate(o), scaling)));
        }
        art.reverse();
        if art_within(&art, fold.cell, self.doc) {
            return art;
        }
        let path = craft_geom::shapes::rectangle(fold.cell);
        let edge = Node::new(NodeId(0), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: true, guide: false });
        let children = std::iter::once(Arc::new(edge)).chain(art).collect();
        vec![Arc::new(Node::new(NodeId(0), NodeKind::Group { children, clip: true }))]
    }

    /// Does `n` hide what an exact copy of it draws below it: images without transparency, paths
    /// painted with colors, and groups of them, all opaque and in Normal mode?
    fn opaque(&mut self, n: &Node) -> bool {
        let e = n.extras();
        let ap = &n.appearance;
        if !n.visible
            || n.opacity < 1.0
            || n.blend != BlendMode::Normal
            || !ap.effects.is_empty()
            || *e
                != (NodeExtras {
                    embedded_profile: e.embedded_profile,
                    pixelated: e.pixelated,
                    port_frame: e.port_frame,
                    port_segment_delta: e.port_segment_delta,
                    ..NodeExtras::default()
                })
        {
            return false;
        }
        match &n.kind {
            NodeKind::Image(im) => {
                let doc = self.doc;
                let Some(blob) = doc.image_blob(im).filter(|_| ap.items.is_empty()) else { return false };
                let in_profile = self.image_in_profile(n, blob, self.image_placed(im));
                self.samples(blob, in_profile).is_some_and(|read| read.0.opaque())
            }
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => ap.items.iter().all(covers),
            NodeKind::Group { children, .. } => ap.items.is_empty() && children.iter().all(|c| self.opaque(c)),
            _ => false,
        }
    }
}

/// Is `i` a fill or stroke of a color that hides what is below it?
fn covers(i: &AppearanceItem) -> bool {
    let brushed = matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
    matches!(i.paint(), Paint::None | Paint::Solid { .. })
        && !brushed
        && i.opacity() >= 1.0
        && i.blend() == BlendMode::Normal
        && !i.overprint()
        && i.effects().is_empty()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use vectorcraft_doc::shared_mask_art::{LEVELS, rows};
    use vectorcraft_doc::{Document, Node, NodeKind, Symbol};

    use super::{Affine, NodeExtras, Vec2, depth, objects, same_extras};

    /// The art of an opacity mask counts for each object that has the mask, with the art of the symbols in it.
    /// Masks that are in one another by sharing do not take a count for each way into them.
    #[test]
    fn tile_art_counts_the_objects_of_shared_masks_for_each_use() {
        let mut doc = Document::new(100.0, 100.0);
        let parts = (0..2).map(|_| Arc::new(Node::group(doc.alloc_id(), vec![]))).collect();
        let art = Arc::new(Node::group(doc.alloc_id(), parts));
        doc.symbols.push(Symbol { name: "Dots".into(), art, dynamic: false });
        let dots = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: Affine::IDENTITY });
        // A group and the two objects with the masks, at each level, and the instance with the three objects of
        // its symbol.
        let uses = 1usize << LEVELS;
        let wants = [(3 * (uses - 1) + 4 * uses, 2 * LEVELS + 1), (3 + 4 * 2, 3), (1 + 4, 2)];
        for (row, want) in rows(&mut doc, &dots).iter().zip(wants) {
            let found = (objects(&row.art, &doc, 0, &mut HashMap::new()), depth(&row.art, &mut HashMap::new()));
            assert_eq!(found, want, "{}: objects and levels", row.name);
        }
    }

    #[test]
    fn same_extras_ignores_port_axes() {
        let base = NodeExtras::default();
        let frame = NodeExtras { port_frame: Some(Affine::IDENTITY), ..NodeExtras::default() };
        let segment = NodeExtras { port_segment_delta: Some(Vec2::new(2.0, 3.0)), ..NodeExtras::default() };
        let pixelated = NodeExtras { pixelated: true, ..segment.clone() };

        assert!(same_extras(&base, &frame));
        assert!(same_extras(&base, &segment));
        assert!(!same_extras(&base, &pixelated));
    }
}
