//! Symbols: their definitions, the symbol list and their instances (see [`crate::ai_editing`] for
//! the form).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    AppearanceItem, Document, Knockout, Node, NodeId, NodeKind, StrokeLayer, Symbol, SymbolExportType, SymbolOverride, VariantLookup,
};
use vectorcraft_eps_read::ai_editing::{DYNAMIC_KEY, MAX_OVERRIDES_BYTES, OVERRIDES_KEY, PATTERN_SPACE_KEY, VARIANT_KEY};

use super::copies::{SHORT_TEXT, long_text};
use super::gradient_art::holds_gradient_art;
use super::styles::members;
use super::texts::TextDoc;
use super::{MAX_NEST, Writer, Xy};
use crate::ai_editing::AiVersion;
use crate::import::MAX_SYMBOLS;
use crate::{ps, symbol_guides};

pub(in crate::ai_editing) const SYMBOL_ART: &str = "symbol instances with a fill, appearance changes, isolation, knockout or knockout shape of their own, instances of symbols with pattern paint, instances in pattern tiles, in the brush art of overprinting strokes or in art cut to a clipping object, instances scaled almost flat, instances that turn, mirror or scale symbols whose 9-slice guides are left out, that have such guides and freeform gradients, or that hold type, live objects, effects that change their shape, instances written as their art, shapes with rounded live corners or strokes written as outlines or brush art, instances that scale their symbol or the part between its 9-slice guides more than 100 times, instances that stretch symbols painted with freeform gradients or turn them by other than quarter turns, instances on the layers of a large canvas, instances in copies of art without room for their changes or their symbol's name, and instances of symbols past 4,096 are written as their art in the editing data for other apps";
pub(in crate::ai_editing) const SYMBOL_GUIDES: &str = "the 9-slice guides of symbols whose art has no width, no height, brushed strokes, strokes written as outlines that change its size or live effects that change its shape are left out of the editing data for other apps";
pub(in crate::ai_editing) const SYMBOL_CHANGES: &str =
    "the changes of dynamic symbol instances are kept in dictionary entries of their own, which other apps leave out";

#[cfg(test)]
thread_local! {
    pub(in crate::ai_editing) static OVERRIDE_SERIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn hex_encode(b: &[u8]) -> String {
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, v| {
        let _ = write!(s, "{v:02x}");
        s
    })
}

pub(in crate::ai_editing) const MISSING_SYMBOL: &str =
    "symbol instances of symbols the document doesn't have are written as empty groups in the editing data for other apps";
/// The most an instance may scale its symbol's art, nested instances' scales included: the art's
/// numbers are written to four decimals, so a scale of 100 places them within 0.005 pt.
const MAX_SCALE: f64 = 100.0;
pub(in crate::ai_editing) const SYMBOL_COUNT: &str = "symbols past 4,096 are left out of the editing data for other apps";

/// Does instance matrix `xf` only move its symbol?
pub(super) fn only_moves(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    (a - 1.0).abs() < 1e-9 && b.abs() < 1e-9 && c.abs() < 1e-9 && (d - 1.0).abs() < 1e-9
}

/// Whether the canvas works `n` itself (not its children) out again after placing an instance:
/// type, live objects and shapes with rounded live corners, whose strokes, steps and corners depend
/// on where the instance puts them.
pub(in crate::ai_editing) fn redrawn(n: &Node) -> bool {
    let rounded = |l: &vectorcraft_doc::LiveShape| match l {
        vectorcraft_doc::LiveShape::Rectangle { radii, .. } => radii.iter().any(|r| *r > 0.0),
        vectorcraft_doc::LiveShape::Polygon { radii, .. }
        | vectorcraft_doc::LiveShape::Star { radii, .. }
        | vectorcraft_doc::LiveShape::Path { radii, .. } => radii.iter().any(|r| *r > 0.0),
        vectorcraft_doc::LiveShape::Ellipse { .. } | vectorcraft_doc::LiveShape::Line { .. } => false,
    };
    match &n.kind {
        NodeKind::Path { live: Some(l), .. } => rounded(l),
        NodeKind::Text(_)
        | NodeKind::Blend { .. }
        | NodeKind::Envelope { .. }
        | NodeKind::Mesh(_)
        | NodeKind::Repeat(_)
        | NodeKind::PlacedDocument(_)
        | NodeKind::Intertwine { .. } => true,
        _ => false,
    }
}

/// What leaving out a group's paths and compound paths without anchors ([`Writer::shape`]) does to
/// it in the editing data, worked out once for each group of a symbol's art.
pub(super) struct OmissionFacts {
    /// The first omitted child's index. Overrides targeting this child or later children are unsafe.
    first: Option<usize>,
    /// A symbol root group with an omitted child and one kept child is treated as collapsing,
    /// regardless of its state. A clipping root stays a group.
    root_collapses: bool,
    mask_order: MaskOrder,
}

#[derive(Clone, Copy)]
enum MaskOrder {
    Unchanged,
    MoveFirst(usize),
    Unsupported,
}

impl OmissionFacts {
    fn of(n: &Node) -> Self {
        fn omitted(c: &Node) -> bool {
            match &c.kind {
                NodeKind::Path { path, .. } => path.is_empty(),
                NodeKind::Compound { .. } => c.children().is_none_or(|k| k.iter().filter_map(|m| m.path_data()).all(|p| p.is_empty())),
                _ => false,
            }
        }
        let mut first = None;
        let mut kept_count = 0;
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            if omitted(c) {
                first.get_or_insert(i);
            } else {
                kept_count += 1;
            }
        }
        let root_collapses = first.is_some() && kept_count == 1 && matches!(n.kind, NodeKind::Group { clip: false, .. });
        let mask_order = if let Some(index) = n.clipping_path_index().filter(|&i| i != 0)
            && let Some(children) = n.children()
        {
            let mask = &children[index];
            // Clip writing can emit painted siblings or several clipping paths. Only a simple,
            // unpainted mask has a reliable one-child permutation on readback.
            let simple = matches!(&mask.kind, NodeKind::Path { path, guide: false, live: None, .. }
                if path.subpaths.len() == 1 && !path.subpaths[0].anchors.is_empty())
                && mask.extras().mask.is_none()
                && mask.appearance.effects.is_empty()
                && mask.appearance.items.iter().all(|i| i.paint().is_none() && i.effects().is_empty());
            if simple && !children.iter().enumerate().any(|(i, c)| i != index && c.is_clipping_path()) {
                MaskOrder::MoveFirst(index)
            } else {
                MaskOrder::Unsupported
            }
        } else {
            MaskOrder::Unchanged
        };
        Self { first, root_collapses, mask_order }
    }
}

/// Has `n` a shown stroke that is written as its filled outline or its brush's art: one that a plain
/// line can't draw, and in the data of a `version` before 16 one with a gradient
/// ([`Writer::direct_stroke`])? A gradient the data can't hold is written as its average color
/// ([`Writer::items`]), which a plain line draws. One along or across the stroke doesn't count here
/// either: [`holds_gradient_art`] tells of it.
fn outlines_a_stroke(n: &Node, version: AiVersion) -> bool {
    let outlined = !version.holds(16);
    super::visible_items(n).into_iter().any(|i| {
        let AppearanceItem::Stroke(s) = i else { return false };
        if s.path_gradient().is_some() {
            let averaged = StrokeLayer { paint: Paint::solid(Color::BLACK), ..s.clone() };
            return !crate::ai_ops::plain_stroke(&averaged);
        }
        !crate::ai_ops::plain_stroke(s) || (outlined && matches!(&s.paint, Paint::Gradient(g) if super::paints::writable_gradient(&g.gradient)))
    })
}

/// Whether `n` has a shown stroke whose shape is written as filled paths
/// ([`crate::symbol_guides::OutlinedStroke`]): one that [`outlines_a_stroke`] tells of, or one with a
/// gradient along or across it, which is written as pieces of it.
pub(in crate::ai_editing) fn outlined_stroke(n: &Node, version: AiVersion) -> Option<symbol_guides::OutlinedStroke> {
    let items = super::visible_items(n);
    let along = items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.path_gradient().is_some()));
    if !along && !outlines_a_stroke(n, version) {
        return None;
    }
    // A fill is written on the object's own path.
    let filled = items.iter().any(|i| matches!(i, AppearanceItem::Fill(_)));
    Some(if filled { symbol_guides::OutlinedStroke::WithFill } else { symbol_guides::OutlinedStroke::Alone })
}

/// Does child `i` of clipping group `n` have another place or paint as the group is written
/// ([`Writer::clipped`]), apart from the clipping path's move below the others ([`MaskOrder`])? They
/// all do when the art is cut to an object that isn't a path. When the clipping path can't paint its
/// fills and strokes, they are paths of their own: its fills come before the other children and move
/// them, and its strokes come after them. The clipping path itself is then unpainted. A gradient
/// written as art is one it can't paint, but under an opacity mask it is the average color, which the
/// path can.
fn moved_in_clip(n: &Node, i: usize, version: AiVersion) -> bool {
    let Some(clip) = n.clipping_path() else { return false };
    let own = n.clipping_path_index() == Some(i) || n.children().is_none_or(|c| i >= c.len());
    let gradient_art = clip.extras().mask.is_none() && holds_gradient_art(clip, version);
    let apart = gradient_art || super::splits(clip) || outlines_a_stroke(clip, version);
    super::clip_path(clip).is_none() || (apart && (own || super::visible_items(clip).iter().any(|i| i.is_fill())))
}

/// `overrides` of the parts of symbol art `art` with their gradients placed on the art as its
/// definition holds it: symbol space is mapped by `xf` there ([`symbol_guides::definition_xf`]).
/// A gradient without a place of its own is first fixed to its fit on the part in `art`, as
/// [`Node::transform`] does, when fitting it again after `xf` would give another place. Characters
/// hold their paint in the type's own space, so the gradients of type go to the space it is read
/// back in ([`super::texts::read_space`]).
fn changes_held<'a>(art: &Node, overrides: &'a [SymbolOverride], xf: Affine) -> Cow<'a, [SymbolOverride]> {
    let to_held = |o: &SymbolOverride| match vectorcraft_doc::symbol_overrides::part(art, &o.path).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => super::texts::read_space(t, xf),
        _ => xf,
    };
    let maps: Vec<Affine> = overrides.iter().map(to_held).collect();
    if maps.iter().all(|m| *m == Affine::IDENTITY) {
        return Cow::Borrowed(overrides);
    }
    let refits = vectorcraft_doc::node::keeps_gradient_fit(xf);
    let mut held = overrides.to_vec();
    for ((o, given), map) in held.iter_mut().zip(overrides).zip(maps) {
        let unplaced = |p: &Paint| matches!(p, Paint::Gradient(g) if !g.is_placed());
        // The part with the change on it, whose stroke has the weight it is drawn with. A gradient
        // on type is fitted to the type again wherever it is.
        if !refits
            && [&o.fill, &o.stroke].into_iter().flatten().any(unplaced)
            && let Some(part) = vectorcraft_doc::symbol_overrides::changed_parts(art, std::slice::from_ref(given)).next()
            && !matches!(part.kind, NodeKind::Text(_))
            && let Some(bounds) = part.geometric_bounds()
        {
            if let Some(Paint::Gradient(g)) = &mut o.fill {
                g.pin(bounds);
            }
            if let (Some(Paint::Gradient(g)), Some(s)) = (&mut o.stroke, part.appearance.stroke()) {
                g.pin(s.paint_bounds(bounds));
            }
        }
        for paint in [&mut o.fill, &mut o.stroke].into_iter().flatten() {
            if let Paint::Gradient(g) = paint {
                g.transform(map);
            }
        }
    }
    Cow::Owned(held)
}

/// Bytes written until there are more than `most`, which is an error.
struct Capped {
    bytes: Vec<u8>,
    most: usize,
}

impl std::io::Write for Capped {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > self.most.saturating_sub(self.bytes.len()) {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The changes `overrides` serialized, or `None` when they take more than `most` bytes, where
/// serializing them stops.
fn serialized(overrides: &[SymbolOverride], most: usize) -> Option<Vec<u8>> {
    #[cfg(test)]
    OVERRIDE_SERIALIZATIONS.with(|count| count.set(count.get() + 1));
    let mut json = Capped { bytes: vec![], most };
    serde_json::to_writer(&mut json, overrides).ok()?;
    Some(json.bytes)
}

/// Does type `n` of a symbol's art have fills, strokes or effects of its own that its definition holds
/// as outlines: is it not among `typed`, the type written there as type with an art style?
fn outlined_type(n: &Node, typed: Option<&HashSet<NodeId>>) -> bool {
    !super::texts::plain(n) && typed.is_none_or(|typed| !typed.contains(&n.id))
}

/// Whether the changes `overrides` to a symbol's art `live` change the same parts of `art`, what baking
/// left of it for the symbol's definition. Where baking made art of a part, such as outlines of type in
/// a group with a Warp, a new fill or stroke would paint over that art, and a path past the part names
/// an object in it. A path through a container that baking gave other members names another object.
pub(super) fn names_same_parts(live: &Node, art: &Node, overrides: &[SymbolOverride]) -> bool {
    overrides.iter().filter(|o| !o.is_empty()).all(|o| {
        let (mut live, mut art) = (live, art);
        for &i in o.path.iter().take(vectorcraft_doc::symbol_overrides::MAX_PATH_DEPTH) {
            let (before, after) = match (members(live), members(art)) {
                (None, None) => break,
                (Some(before), Some(after)) if before.len() == after.len() && live.clips() == art.clips() => (before, after),
                _ => return false,
            };
            let (Some(next), Some(made)) = (before.get(i as usize), after.get(i as usize)) else { break };
            (live, art) = (next, made);
        }
        let shape = |n: &Node| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        let same = std::mem::discriminant(&live.kind) == std::mem::discriminant(&art.kind) || (shape(live) && shape(art));
        same || (o.fill.is_none() && o.stroke.is_none())
    })
}

/// Paths of changes to a symbol's art that name another place in its definition, each with the index of
/// its change.
type MovedPaths = Vec<(usize, Vec<u32>)>;

/// Returns the index and new path of each override whose target moves when a clipping path is
/// written first. Returns `None` when an override cannot be preserved after import.
/// The transform `held` maps symbol space to the definition's space
/// ([`symbol_guides::definition_xf`]). The set `typed` identifies text written with an art style
/// ([`Writer::keep_definition_type`]). The text document supplies the styles used by each run.
fn changes_kept(
    art: &Node,
    overrides: &[SymbolOverride],
    typed: Option<&HashSet<NodeId>>,
    omissions: &mut HashMap<*const Node, OmissionFacts>,
    held: Affine,
    version: AiVersion,
    texts: &TextDoc,
) -> Option<MovedPaths> {
    // A tint goes on every paint in its object, and the definition can hold some of those as other art.
    if overrides.iter().any(|o| o.tint.is_some()) {
        return None;
    }
    let mut moved = vec![];
    for (at, o) in overrides.iter().enumerate() {
        let (n, path) = kept_part(art, &o.path, !o.is_empty(), omissions, version)?;
        if let Cow::Owned(path) = path {
            moved.push((at, path));
        }
        // A part written as several objects is a group, and one with a stroke alone written as its
        // outline is a filled path: it takes a change of its opacity or blending mode, but none of its
        // fill or stroke, and a path past the part names an object in the group. A single fill's or
        // stroke's own transparency is the part's, which a change sets.
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !o.is_empty() {
            let kept = match super::visible_items(n).as_slice() {
                [one] if super::translucent(one) => false,
                _ if super::splits(n) || outlines_a_stroke(n, version) => {
                    o.fill.is_none() && o.stroke.is_none() && vectorcraft_doc::symbol_overrides::part(art, &o.path).is_some()
                }
                _ => true,
            };
            if !kept {
                return None;
            }
        }
        // Type with fills, strokes or effects of its object's own is a group of its outlines where it
        // has no art style, which a new fill or stroke would paint over, and a path past it names an
        // object in the group. A stroke that type is given must keep its weight.
        if let NodeKind::Text(t) = &n.kind
            && !o.is_empty()
        {
            let grouped = outlined_type(n, typed);
            let repainted = o.fill.is_some() || o.stroke.is_some() || vectorcraft_doc::symbol_overrides::part(art, &o.path).is_none();
            let stroked = o.stroke.as_ref().is_some_and(|p| !p.is_none());
            // The definition holds the stroke beside such type's characters as the object's, which a change
            // of the characters' stroke would leave ([`Writer::own_symbol_strokes`]).
            let own_stroke = o.stroke.is_some() && typed.is_some_and(|typed| typed.contains(&n.id)) && super::texts::strokes_beside(t);
            if (grouped && repainted) || own_stroke || (stroked && !texts.keeps_given_stroke(t, held)) {
                return None;
            }
        }
        // A part painted with such a gradient is a group in the definition, which a new fill or
        // stroke would paint over, and a path past the part names an object in the group.
        if !o.is_empty()
            && holds_gradient_art(n, version)
            && (o.fill.is_some() || o.stroke.is_some() || vectorcraft_doc::symbol_overrides::part(art, &o.path).is_none())
        {
            return None;
        }
    }
    Some(moved)
}

/// What the document's brushes and placed documents draw ([`Writer::resource_symbols`]).
#[derive(Default)]
pub(super) struct ResourceSymbols<'d> {
    /// What the art of each brush places, by the brush's name. A brush whose art places no symbol is
    /// left out, and so are the symbols that a brush doesn't draw ([`vectorcraft_brush::draws_brushed`]).
    pub(super) brushes: HashMap<String, PlacedSymbols<'d>>,
    /// The art of a brush holds type.
    pub(super) typed: bool,
    /// The document whose reads the art of placed documents comes from.
    pub(super) doc: Option<&'d Document>,
    /// The names of the document's symbols, those of its placed documents included.
    pub(super) names: HashSet<&'d str>,
}

/// The symbols that art, looked through on its own, places, each once in the order they come.
#[derive(Default)]
pub(super) struct PlacedSymbols<'d> {
    /// Those whose definitions it asks for: those of its instances.
    pub(super) asked: Vec<&'d str>,
    /// Those whose art is always written in its place: inline graphics in type.
    pub(super) drawn: Vec<&'d str>,
}

impl<'d> PlacedSymbols<'d> {
    /// Those of `art`, those of the art of the brushes in `resources` that strokes of `art` or of its
    /// type's frames and paths name included. A stroke without paint counts, as a dynamic symbol's
    /// instance can paint it. A document placed in `art` is looked through as the art it shows.
    ///
    /// Every instance asks for its symbol's definition, also one written as the symbol's art: the
    /// definition writes those of the symbols in that art first ([`Writer::define_symbol`]), and an
    /// instance there can be live with the state and the matrix it takes from the one it is in.
    pub(super) fn of(art: &'d Node, resources: &ResourceSymbols<'d>) -> Self {
        let (mut asked, mut drawn) = (vec![], vec![]);
        let (mut seen_asked, mut seen_drawn) = (HashSet::new(), HashSet::new());
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if !resources.brushes.is_empty() {
                let frame = match &n.kind {
                    NodeKind::Text(t) => t.type_path_paint.as_deref(),
                    _ => None,
                };
                let items = n.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items));
                let named = items.filter_map(|i| match i {
                    AppearanceItem::Stroke(s) if s.visible => resources.brushes.get(s.brush.as_deref()?),
                    _ => None,
                });
                for brush in named {
                    asked.extend(brush.asked.iter().copied().filter(|s| seen_asked.insert(*s)));
                    drawn.extend(brush.drawn.iter().copied().filter(|s| seen_drawn.insert(*s)));
                }
            }
            match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => {
                    if seen_asked.insert(symbol.as_str()) {
                        asked.push(symbol.as_str());
                    }
                }
                NodeKind::Text(t) => {
                    let inline = t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str());
                    drawn.extend(inline.filter(|s| seen_drawn.insert(*s)));
                }
                NodeKind::PlacedDocument(p) if !resources.names.is_empty() => {
                    for shown in p.art_in(n, resources.doc) {
                        let own = PlacedSymbols::of(&shown, resources);
                        let known = |s: &str| resources.names.get(s).copied();
                        asked.extend(own.asked.into_iter().filter_map(known).filter(|s| seen_asked.insert(*s)));
                        drawn.extend(own.drawn.into_iter().filter_map(known).filter(|s| seen_drawn.insert(*s)));
                    }
                }
                _ => {}
            }
        });
        Self { asked, drawn }
    }
}

/// The symbols whose definitions are asked for where `art` is written, each once: those of its
/// instances, those that its brushes and placed documents in `resources` place, and those that the art
/// of `doc`'s symbols asks for where it is written in place of inline graphics in type. `known` keeps
/// what the art of each of those symbols places, so that it is looked through once.
pub(super) fn asked_symbols<'a: 'd, 'd>(
    doc: &'a Document,
    symbols: &VariantLookup,
    art: &'d Node,
    resources: &ResourceSymbols<'a>,
    known: &mut HashMap<&'a str, PlacedSymbols<'a>>,
) -> Vec<&'d str> {
    let PlacedSymbols { mut asked, drawn: mut todo } = PlacedSymbols::of(art, resources);
    let mut seen: HashSet<&str> = asked.iter().copied().collect();
    let mut expanded = HashSet::new();
    while let Some(name) = todo.pop() {
        if !expanded.insert(name) {
            continue;
        }
        if !known.contains_key(name)
            && let Some(sym) = symbols.symbol(doc, name)
        {
            known.insert(&sym.name, PlacedSymbols::of(&sym.art, resources));
        }
        if let Some(placed) = known.get(name) {
            asked.extend(placed.asked.iter().copied().filter(|s| seen.insert(*s)));
            todo.extend(&placed.drawn);
        }
    }
    asked
}

/// The object of `art` that `path` names, or the last one on the way to it, and the path that names it
/// once the editing data is read back, which is another where a clipping path is written below the
/// members under it ([`MaskOrder`]); `None` when no path is sure to name it. `used`: something is kept
/// for the object, so its place in a clipping group counts ([`moved_in_clip`]). `version`: the data's.
fn kept_part<'n, 'p>(
    art: &'n Node,
    path: &'p [u32],
    used: bool,
    omissions: &mut HashMap<*const Node, OmissionFacts>,
    version: AiVersion,
) -> Option<(&'n Node, Cow<'p, [u32]>)> {
    fn group_kids(n: &Node) -> Option<&Vec<std::sync::Arc<Node>>> {
        n.children().filter(|_| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }))
    }
    if omissions.entry(std::ptr::from_ref(art)).or_insert_with(|| OmissionFacts::of(art)).root_collapses {
        return None;
    }
    let mut n = art;
    let mut written = Cow::Borrowed(path);
    for (depth, &i) in path.iter().take(vectorcraft_doc::symbol_overrides::MAX_PATH_DEPTH).enumerate() {
        let Some(kids) = group_kids(n) else { break };
        if used && moved_in_clip(n, i as usize, version) {
            return None;
        }
        let Some(c) = kids.get(i as usize) else { break };
        let facts = omissions.entry(std::ptr::from_ref(n)).or_insert_with(|| OmissionFacts::of(n));
        if facts.first.is_some_and(|f| f <= i as usize) {
            return None;
        }
        let mapped = match facts.mask_order {
            MaskOrder::Unchanged => i,
            MaskOrder::MoveFirst(mask) => u32::try_from(vectorcraft_doc::child_index_after_move(i as usize, mask, 0)).ok()?,
            MaskOrder::Unsupported => return None,
        };
        if mapped != i
            && let Some(place) = written.to_mut().get_mut(depth)
        {
            *place = mapped;
        }
        // Traverse the source tree with the original index, including for omission checks.
        n = c;
    }
    Some((n, written))
}

/// Does `xf` scale evenly, by quarter turns and mirrors at most? A freeform gradient mixes its
/// colors by distance over the box it paints, so its colors move with the art only then.
fn even_scale(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let close = |x: f64, y: f64| (x.abs() - y.abs()).abs() <= 1e-6 * a.hypot(b).max(c.hypot(d));
    (close(b, 0.0) && close(c, 0.0) && close(a, d)) || (close(a, 0.0) && close(d, 0.0) && close(b, c))
}

impl Writer<'_> {
    /// Whether instance `n` of symbol `symbol`, placed by `xf`, is written as an instance: not on the
    /// layers of a large canvas, in a pattern's tile or in art cut to a clipping object, without a
    /// fill, generated color, scaled art strokes or appearance changes of its own (which stain or change the art it draws;
    /// a dynamic symbol's instance keeps its changes only when they are within the reader's limit and [`changes_kept`]) and without
    /// isolation, knockout or knockout shape of its own (which an instance's transparency doesn't
    /// hold), of a symbol without pattern paint in its art (the canvas
    /// keeps an instance's pattern tiles where the document puts them, and a definition's art moves
    /// with each instance) whose definition can be written ([`Self::define_symbol`]), by a matrix
    /// that keeps the art's area as it is written and scales it as the definition allows
    /// ([`Self::keeps_scale`]), and in a copy of art only while the symbol's name and the changes fit
    /// in the room for copies ([`Self::instance_text`]).
    pub(super) fn live_instance(&mut self, n: &Node, symbol: &str, xf: Affine) -> bool {
        let xf = xf * self.definition_xf(symbol).inverse();
        self.placed_as_instance(n, symbol, xf)
            && self.define_symbol(symbol)
            && !self.symbol_paints_pattern(symbol)
            && self.keeps_scale(symbol, xf)
            && self.instance_changes(n, symbol)
    }

    /// [`Self::instance_text`] of instance `n` of `symbol`.
    pub(super) fn instance_changes(&mut self, n: &Node, symbol: &str) -> bool {
        let sym = self.symbol_lookup.symbol(self.symbol_doc, symbol);
        sym.is_some_and(|s| self.instance_text(n.id, s, &n.extras().symbol_overrides))
    }

    /// The part of [`Self::live_instance`] that needs the definition of `symbol`, for an instance placed
    /// by `xf` whose record is written already ([`Self::instance_record`]).
    pub(super) fn live_instance_defined(&mut self, symbol: &str, xf: Affine) -> bool {
        let xf = xf * self.definition_xf(symbol).inverse();
        let live = self.define_symbol(symbol) && !self.symbol_paints_pattern(symbol) && self.keeps_scale(symbol, xf);
        if live {
            self.instance_of(symbol);
        }
        live
    }

    /// An instance of `symbol`, which is defined, is written: it holds what the definition does.
    fn instance_of(&mut self, symbol: &str) {
        self.wrote_gradient_art |= self.gradient_symbols.contains(symbol);
        self.rebound_instance(symbol);
    }

    /// Whether instance `n` of `symbol`, placed by `xf`, would be written as an instance
    /// ([`Self::live_instance`]) with room for all of it, without writing its symbol's definition.
    /// The instances in the opacity masks of its art count as its definition would hold them
    /// ([`Self::scale_held`]). Meant for a symbol whose art is plain paths, compound paths and groups:
    /// other art's definition may take fewer matrices than this finds.
    pub(super) fn instance_with_room(&mut self, n: &Node, symbol: &str, xf: Affine) -> bool {
        let Some(sym) = self.symbol_lookup.symbol(self.symbol_doc, symbol) else { return false };
        let overrides = &n.extras().symbol_overrides;
        let to_held = self.definition_xf(symbol);
        let xf = xf * to_held.inverse();
        if !self.placed_as_instance(n, symbol, xf) || self.symbol_paints_pattern(symbol) {
            return false;
        }
        let (inner, fixed) = self.scale_held(symbol, 0, &mut HashMap::new());
        self.scale_kept(symbol, xf, inner, fixed)
            && (overrides.is_empty()
                || (serialized(overrides, MAX_OVERRIDES_BYTES).is_some() && self.changes_moved(sym, overrides, to_held).is_some()))
    }

    /// The art of symbol `sym` as it is before baking makes outlines of its type
    /// ([`Self::unbaked_art`]), whose parts the changes `overrides` name, with what [`changes_kept`]
    /// gives for them there. `None` when they aren't kept, or change parts that baking made other art
    /// of ([`names_same_parts`]).
    fn changes_moved(&mut self, sym: &Symbol, overrides: &[SymbolOverride], to_held: Affine) -> Option<(Arc<Node>, MovedPaths)> {
        let (art, _) = self.unbaked_art(&sym.name, &sym.art);
        let live = self.live_lookup.symbol(self.live, &sym.name);
        if live.is_some_and(|live| !names_same_parts(&live.art, &art, overrides)) {
            return None;
        }
        let typed = self.symbol_type.get(&sym.name);
        let moved = changes_kept(&art, overrides, typed, &mut self.symbol_omissions, to_held, self.version, &self.texts)?;
        Some((art, moved))
    }

    /// The most that instances in the art of `symbol` scale the art of theirs, as
    /// [`Self::symbol_scales`] holds it, and whether the definition of `symbol` takes only matrices
    /// that move it ([`Self::moved_only`]): both as far as the art, as the definition holds it, and the
    /// symbol's 9-slice guides tell while the symbol isn't defined. `known` keeps what was found of each
    /// symbol, and `depth` is how many symbols this one is looked through in: an instance that
    /// [`Self::define_symbol`] finds too deep, of a symbol the document doesn't have, or of a symbol in
    /// its own art is written as its art.
    fn scale_held(&self, symbol: &str, depth: u32, known: &mut HashMap<String, (f64, bool)>) -> (f64, bool) {
        if self.defined_symbols.contains(symbol) {
            return (self.symbol_scales.get(symbol).copied().unwrap_or(1.0), self.moved_only(symbol));
        }
        if let Some(held) = known.get(symbol) {
            return *held;
        }
        let Some(sym) = self.symbol_lookup.symbol(self.symbol_doc, symbol) else { return (1.0, true) };
        if depth >= MAX_NEST {
            return (1.0, true);
        }
        known.insert(symbol.to_string(), (1.0, true));
        // Guides that the definition is without cut scaled instances all the same, and effects with a
        // length of their own don't scale.
        let (mut scale, mut fixed) = (1.0, matches!(self.symbol_grids.get(symbol), Some(Err(true))) || self.shaped_symbols.sized.contains(symbol));
        let art = symbol_guides::definition_art(self.symbol_doc, sym);
        vectorcraft_doc::swatches::walk_with_masks(&art, &mut |m| {
            fixed |= redrawn(m);
            if let NodeKind::SymbolInstance { symbol, xf } = &m.kind {
                let xf = *xf * self.definition_xf(symbol).inverse();
                let (inner, inner_fixed) = self.scale_held(symbol, depth + 1, known);
                let within = self.placed_scale(symbol, xf, true) * inner;
                // One written as its art doesn't scale with the art around it.
                if inner_fixed || within > MAX_SCALE || self.changes_effects(symbol, xf) || !self.needs_definition(m, symbol, xf) {
                    fixed = true;
                } else {
                    scale = f64::max(scale, within);
                }
            }
        });
        known.insert(symbol.to_string(), (scale, fixed));
        (scale, fixed)
    }

    /// The part of [`Self::live_instance`] that needs no definition: where instance `n` of `symbol`,
    /// which places the symbol's definition by `xf`, lies, and whether it asks for the definition
    /// ([`Self::needs_definition`]).
    fn placed_as_instance(&self, n: &Node, symbol: &str, xf: Affine) -> bool {
        (self.symbols_live || self.in_symbol) && self.defining.is_empty() && self.clip.is_none() && self.needs_definition(n, symbol, xf)
    }

    /// Whether the texts that live instance `id` of symbol `sym` is written with are kept: the symbol's
    /// name and the instance's changes `overrides` ([`serialized`], [`Self::changes_moved`]), which go in
    /// [`Self::instance_entries`] as the symbol's definition holds the art ([`changes_held`]). In a copy
    /// of art they must fit in the room for copies ([`Self::text_room`]), where they are then charged
    /// ([`long_text`]).
    fn instance_text(&mut self, id: NodeId, sym: &Symbol, overrides: &[SymbolOverride]) -> bool {
        let name = long_text(sym.name.len());
        let Some(room) = self.text_room().checked_sub(name) else {
            self.refuse_text(0);
            return false;
        };
        let mut charged = name;
        if !overrides.is_empty() {
            // Each byte is written as two digits.
            let most = MAX_OVERRIDES_BYTES.min(room.saturating_add(SHORT_TEXT) / 2);
            let mut json = serialized(overrides, most);
            if json.is_some() {
                let to_held = self.definition_xf(&sym.name);
                let Some((art, moved)) = self.changes_moved(sym, overrides, to_held) else { return false };
                // Changes past the limit aren't copied to place their gradients.
                let mut held = changes_held(&art, overrides, to_held);
                for (at, path) in moved {
                    if let Some(o) = held.to_mut().get_mut(at) {
                        o.path = path;
                    }
                }
                if let Cow::Owned(held) = held {
                    json = serialized(&held, most);
                }
            }
            let Some(json) = json else {
                if most < MAX_OVERRIDES_BYTES {
                    self.refuse_text(most);
                }
                return false;
            };
            let changes = hex_encode(&json);
            charged += long_text(changes.len());
            self.instance_entries = Some((id, format!("%_{} /String ({OVERRIDES_KEY}) ,\n", ps::bytes(changes.as_bytes()))));
        }
        if self.copied > 0 {
            self.copied_anchors += charged;
        }
        true
    }

    /// [`symbol_guides::definition_xf`] of symbol `name`.
    fn definition_xf(&self, name: &str) -> Affine {
        symbol_guides::definition_xf(self.symbol_doc, name)
    }

    /// How much an instance of symbol `name` that scales it by `scale` (along its width and height)
    /// stretches the most stretched part of its art on each axis: with 9-slice guides, the part
    /// between them takes up what the parts outside them don't. In a symbol's art (`nested`), the most
    /// it does for each time an instance of that symbol scales it up.
    fn stretch(&self, name: &str, scale: [f64; 2], nested: bool) -> [f64; 2] {
        let Some(g) = self.symbol_doc.symbol_nine_slice(name) else { return scale };
        let axis = |scale: f64, near: f64, far: f64| {
            let start = near.clamp(0.0, 1.0);
            let middle = (1.0 - far).clamp(start, 1.0) - start;
            // With no art between the guides, all of it keeps its size at most.
            if middle <= 0.0 {
                scale
            } else if nested {
                scale / middle
            } else {
                scale.max((scale - 1.0 + middle) / middle)
            }
        };
        [axis(scale[0], g.left, g.right), axis(scale[1], g.top, g.bottom)]
    }

    /// Whether instance `n` of symbol `symbol`, which places the symbol's definition by `xf`, asks for
    /// that definition where instances are written live ([`Self::live_instance`]): its own state and
    /// its matrix allow an instance.
    fn needs_definition(&self, n: &Node, symbol: &str, xf: Affine) -> bool {
        let dynamic = self.symbol_lookup.symbol(self.symbol_doc, symbol).is_some_and(|s| s.dynamic);
        let own = vectorcraft_brush::stain(n).is_some()
            || n.extras().repeater_color.is_some()
            || vectorcraft_doc::symbol_overrides::scales_art_strokes(n)
            || (!dynamic && !n.extras().symbol_overrides.is_empty());
        let group_state = n.isolate || n.knockout != Knockout::Neutral || n.knockout_shape;
        // The matrix as written (to ten decimals) must still keep the art's area.
        let m = Affine::new((self.instance_space * xf).as_coeffs().map(|v| (v * 1e10).round() / 1e10));
        !own && !group_state && m.as_coeffs().iter().all(|v| v.is_finite()) && m.determinant().abs() >= 1e-12
    }

    /// What makes symbol `name` a variant, as its dictionary keeps it; `None` for an ordinary symbol,
    /// and when its replacements would name other objects of the base symbol's art once read back.
    /// The scale of each replacement is the one between the instances as they are written, from the
    /// definitions of their symbols ([`Self::definition_xf`]).
    fn variant_kept(&mut self, name: &str) -> Option<Vec<u8>> {
        let doc = self.symbol_doc;
        let mut v = Arc::unwrap_or_clone(self.symbol_lookup.variant(doc, name)?);
        let base = self.symbol_lookup.symbol(doc, &v.of)?;
        let (omissions, version) = (&mut self.symbol_omissions, self.version);
        let written = v.swaps.iter().map(|s| kept_part(&base.art, &s.path, true, omissions, version).map(|(_, path)| path.into_owned()));
        let written: Vec<Vec<u32>> = written.collect::<Option<_>>()?;
        for swap in &mut v.swaps {
            let Some(NodeKind::SymbolInstance { symbol: old, .. }) = vectorcraft_doc::symbol_overrides::part(&base.art, &swap.path).map(|n| &n.kind)
            else {
                continue;
            };
            // Neither natural size is zero ([`Document::symbol_natural_xf`]).
            let ([ow, _, _, oh, ..], [nw, _, _, nh, ..]) = (self.definition_xf(old).as_coeffs(), self.definition_xf(&swap.symbol).as_coeffs());
            swap.scale = [swap.scale[0] * (ow / nw), swap.scale[1] * (oh / nh)];
        }
        for (swap, path) in v.swaps.iter_mut().zip(written) {
            swap.path = path;
        }
        let json = serde_json::to_vec(&v).ok()?;
        (json.len() <= MAX_OVERRIDES_BYTES).then_some(json)
    }

    /// Whether instance matrix `xf` places symbol `symbol`'s definition as the canvas draws the
    /// instance. A definition holding art the canvas works out again after placing an instance
    /// ([`redrawn`], effects that change its shape, strokes written as outlines or brush art, and instances written as their art),
    /// or without the 9-slice guides the canvas cuts the instance by, takes only matrices that move
    /// it. So does one with such guides and a freeform gradient's mesh, which they would stretch
    /// under an even scale too. Any other takes a scale up to [`MAX_SCALE`], nested instances'
    /// scales and what 9-slice guides add ([`Self::stretch`]) included, and one holding a freeform
    /// gradient's mesh only an even one ([`even_scale`]). A live instance in a symbol's art passes
    /// all three to that symbol, whose instances can scale it up.
    fn keeps_scale(&mut self, symbol: &str, xf: Affine) -> bool {
        let fixed = self.moved_only(symbol);
        let inner = self.symbol_scales.get(symbol).copied().unwrap_or(1.0);
        let keeps = self.scale_kept(symbol, xf, inner, fixed);
        self.warn_kept_effects(symbol, xf * self.definition_xf(symbol));
        if keeps && self.in_symbol {
            self.wrote_fixed |= fixed;
            self.wrote_freeform |= self.freeform_symbols.contains(symbol);
            self.inner_scale = self.inner_scale.max(self.placed_scale(symbol, xf, true) * inner);
        }
        keeps
    }

    /// Whether the definition of `symbol`, which is written, takes only matrices that move it
    /// ([`Self::keeps_scale`]).
    fn moved_only(&self, symbol: &str) -> bool {
        self.fixed_symbols.contains(symbol) || (self.freeform_symbols.contains(symbol) && self.symbol_doc.symbol_nine_slice(symbol).is_some())
    }

    /// The most that an instance placing the definition of `symbol` by `xf` scales a part of its art
    /// along an axis ([`Self::stretch`]). `nested`: the instance is in a symbol's art.
    fn placed_scale(&self, symbol: &str, xf: Affine, nested: bool) -> f64 {
        let [a, b, c, d, ..] = xf.as_coeffs();
        let [across, down] = self.stretch(symbol, [a.hypot(b), c.hypot(d)], nested);
        across.max(down)
    }

    /// [`Self::keeps_scale`] for a definition whose nested instances scale art by `inner` and that takes
    /// only matrices that move it (`fixed`) or others too, noting nothing.
    fn scale_kept(&self, symbol: &str, xf: Affine, inner: f64, fixed: bool) -> bool {
        if self.changes_effects(symbol, xf) {
            return false;
        }
        if fixed {
            return only_moves(xf);
        }
        self.placed_scale(symbol, xf, self.in_symbol) * inner <= MAX_SCALE && (!self.freeform_symbols.contains(symbol) || even_scale(xf))
    }

    /// Does placing the definition of `symbol` by `xf` change what the effects in its art give
    /// ([`super::expanded::ShapedSymbols::changed_by`])? They were applied in the symbol's own space, which
    /// a definition at the symbol's natural size scales already ([`Self::definition_xf`]).
    fn changes_effects(&self, symbol: &str, xf: Affine) -> bool {
        self.shaped_symbols.changed_by(symbol, xf * self.definition_xf(symbol))
    }

    /// Is instance `n` of symbol `symbol`, placed by `xf` on the layers or in a symbol's definition
    /// (`in_symbol`), written as an instance ([`Self::live_instance`]) of a definition that takes only
    /// matrices that move it, as one with an envelope does ([`Self::keeps_scale`])? One of a symbol that
    /// shows itself is not: some of its art is written as art. In a document of more symbols than
    /// [`MAX_SYMBOLS`], any symbol not defined yet may be one of those left out
    /// ([`Self::define_symbol`]), whose instances are written as art.
    pub(super) fn keeps_moved_definition(&mut self, n: &Node, symbol: &str, xf: Affine, in_symbol: bool) -> bool {
        let sym = self.symbol_lookup.symbol(self.symbol_doc, symbol);
        let overrides = &n.extras().symbol_overrides;
        let held = self.definition_xf(symbol);
        let xf = xf * held.inverse();
        (self.symbols_live || in_symbol)
            && (self.symbol_doc.symbols.len() <= MAX_SYMBOLS || self.defined_symbols.contains(symbol))
            && only_moves(xf)
            && !self.changes_effects(symbol, xf)
            && self.needs_definition(n, symbol, xf)
            && !self.symbol_paints_pattern(symbol)
            && !self.shows_itself(symbol)
            && (overrides.is_empty()
                || serialized(overrides, MAX_OVERRIDES_BYTES).is_some() && sym.is_some_and(|s| self.changes_moved(s, overrides, held).is_some()))
    }

    /// Does the art of symbol `name` show the symbol again, at any depth?
    fn shows_itself(&mut self, name: &str) -> bool {
        let (mut seen, mut todo) = (HashSet::new(), vec![name.to_string()]);
        while let Some(next) = todo.pop() {
            for used in self.symbol_own_patterns(&next).1 {
                if used == name {
                    return true;
                }
                if seen.insert(used.clone()) {
                    todo.push(used);
                }
            }
        }
        false
    }

    /// Whether the art of symbol `name`, an opacity mask in it or the art of a symbol it holds an
    /// instance of, at any depth, fills or strokes something (type included) with a pattern, or its
    /// definition holds pattern tiles. Worked out once a symbol, after it is defined.
    fn symbol_paints_pattern(&mut self, name: &str) -> bool {
        if self.pattern_written.contains(name) {
            return true;
        }
        if let Some(known) = self.patterned_symbols.get(name) {
            return *known;
        }
        let mut seen = HashSet::from([name.to_string()]);
        let mut todo = vec![name.to_string()];
        let mut found = false;
        while let Some(next) = todo.pop() {
            let (own, used) = self.symbol_own_patterns(&next);
            if own {
                found = true;
                break;
            }
            for u in used {
                if seen.insert(u.clone()) {
                    todo.push(u);
                }
            }
        }
        self.patterned_symbols.insert(name.to_string(), found);
        found
    }

    /// Whether the art of symbol `name` or an opacity mask in it fills or strokes something (type
    /// included) with a pattern, and the symbols its instances and inline graphics there use; looked
    /// at once a symbol.
    fn symbol_own_patterns(&mut self, name: &str) -> (bool, Vec<String>) {
        if let Some(known) = self.pattern_symbols.get(name) {
            return known.clone();
        }
        let doc = self.symbol_doc;
        let mut own = false;
        let mut used = vec![];
        if let Some(sym) = self.symbol_lookup.symbol(doc, name) {
            let pattern = |p: &Paint| matches!(p, Paint::Pattern { .. });
            vectorcraft_doc::swatches::walk_with_masks(&sym.art, &mut |m| {
                own |= vectorcraft_doc::pattern::uses_pattern(m, None);
                match &m.kind {
                    NodeKind::Text(t) => {
                        own |= t.runs.iter().any(|r| pattern(&r.style.fill) || pattern(&r.style.stroke));
                        // Inline graphics are written as their symbols' art.
                        used.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| art.symbol.clone()));
                    }
                    NodeKind::SymbolInstance { symbol, .. } => used.push(symbol.clone()),
                    _ => {}
                }
            });
        }
        self.pattern_symbols.insert(name.to_string(), (own, used.clone()));
        (own, used)
    }

    /// An instance of `symbol` placed by `xf`, of transparency `xy`: `/SymbolInstance :`, `(name)
    /// /SymbolRef ,`, the matrix taking the symbol's art to art space (in a symbol's art, to the
    /// canvas's space turned y up about art space's origin there) as `a b c d tx ty
    /// /RTransformMatrix` (to ten decimals), `;`, then its state block as a group's: `Xy`, `0 0 Xd`
    /// and `6 () XW` when it has transparency, else `9 () XW`. Its dictionary goes between the two.
    /// The art is as the definition holds it ([`Self::definition_xf`]).
    #[inline(never)]
    pub(super) fn symbol_instance(&mut self, n: &Node, symbol: &str, xf: Affine, xy: Xy) {
        self.instance_record(n, symbol, xf);
        // An instance with isolation, knockout or knockout shape of its own is written as its art
        // ([`Self::live_instance`]); these are the values of the others.
        let xy = Xy { isolate: false, knockout: Knockout::Neutral, shape: false, ..xy };
        self.block_start = self.body.len();
        if xy == Xy::PLAIN {
            self.line("9 () XW");
        } else {
            self.write_xy(xy);
            self.line("0 0 Xd\n6 () XW");
        }
        self.block_end = self.body.len();
    }

    /// The record of instance `n` of `symbol`, placed by `xf` ([`Self::symbol_instance`]), and the
    /// warning about its appearance changes, which its dictionary holds.
    pub(super) fn instance_record(&mut self, n: &Node, symbol: &str, xf: Affine) {
        if self.instance_entries.as_ref().is_some_and(|(id, _)| *id == n.id) {
            self.warn(SYMBOL_CHANGES);
        }
        self.instance_of(symbol);
        let m = self.instance_space * xf * self.definition_xf(symbol).inverse();
        let _ = write!(self.body, "/SymbolInstance :\n{} /SymbolRef ,\n", ps::bytes(symbol.as_bytes()));
        for v in m.as_coeffs() {
            self.body.push_str(&crate::ai_ops::precise(v));
            self.body.push(' ');
        }
        self.body.push_str("/RTransformMatrix\n;\n");
    }

    /// Write symbol `name`'s definition, once: `%AI14_BeginSymbol`, `(name)`, `0 A`, `0 Xw`, `0 Ae`,
    /// the art in the symbol's space (y down: its numbers are the symbol's own) as a group (`u` …
    /// `U`; art that isn't a group, or is a plain group of one object, in a group of its own), the
    /// symbol's registration point (`AI13PatternRegistrationType`, 1 to 9 from the top left, row by
    /// row), its export type when it is Graphic and its 9-slice guides ([`crate::symbol_guides`]) in
    /// that group's dictionary, `9 () XW`, `%AI10_EndSymbol`. The art of a symbol with 9-slice guides
    /// is at its natural size ([`Self::definition_xf`]). Linked images in the
    /// art are embedded. The symbols its art's instances use are defined first, and the art is
    /// written from the top of the nesting whatever the instance that asks for it, so a definition
    /// is the same wherever its first instance lies. False when it can't be: the document doesn't
    /// have the symbol, it is being written (its art holds an instance of itself), it is reached
    /// through more than [`MAX_NEST`] definitions being written, the definitions written and
    /// being written leave no place under [`MAX_SYMBOLS`], or its art doesn't all fit within the
    /// limits ([`Self::take_art`]). Art that didn't fit is written again only when there is more room
    /// than there was for it, another definition has been written since, or fewer definitions are being
    /// written, so that symbols in it that were too deep can be defined ([`Self::still_short`]).
    pub(super) fn define_symbol(&mut self, name: &str) -> bool {
        if self.defined_symbols.contains(name) {
            return true;
        }
        let doc = self.symbol_doc;
        let Some(sym) = self.symbol_lookup.symbol(doc, name) else { return false };
        if self.defining_symbols.iter().any(|d| d == name) {
            return false;
        }
        if self.defining_symbols.len() >= MAX_NEST as usize {
            self.depth_refusals += 1;
            return false;
        }
        // Art that didn't fit is written again only when it may fit now.
        let short = self.short_symbols.get(name).copied();
        if self.still_short(short) {
            return false;
        }
        // The reader keeps no more definitions than this, and each definition being written takes
        // one when it ends.
        if self.symbol_defs.len() + self.defining_symbols.len() >= MAX_SYMBOLS {
            self.warn(SYMBOL_COUNT);
            return false;
        }
        let held = symbol_guides::definition_art(doc, sym);
        let art: &Node = &held;
        // The art's effects are its own, not those of a drawn look that first places it, and its
        // text wrap options are its own, not left out with the drawn art that first places it. Nor is
        // it art of the pattern's tile whose opacity mask first places it.
        // It isn't a copy, whatever copy of art first places it, nor in the art of a brush stroke.
        let placed_in = (
            std::mem::take(&mut self.in_look),
            std::mem::take(&mut self.drawn),
            std::mem::take(&mut self.pattern_mask_art),
            std::mem::take(&mut self.copied),
            std::mem::take(&mut self.brush_marks),
        );
        self.defining_symbols.push(name.to_string());
        // The objects of this definition and of those it defines first.
        let before = self.charges();
        self.define_placed_symbols(&sym.art);
        if self.symbol_defs.len() + self.defining_symbols.len() > MAX_SYMBOLS {
            self.defining_symbols.pop();
            self.keep_since(before);
            self.warn(SYMBOL_COUNT);
            (self.in_look, self.drawn, self.pattern_mask_art, self.copied, self.brush_marks) = placed_in;
            return false;
        }
        // The group that holds the art is an object of the definition ([`Self::take_objects`]);
        // without room for it, or for all the art, there is no definition.
        // The symbols of its art that weren't defined for their depth count from the first of them.
        let art_start = super::Charges { depth_refusals: before.depth_refusals, ..self.charges() };
        let (bound, assets) = (self.bound.len(), self.asset_order.len());
        let (texts, typed) = (self.texts.written(), self.typed_definitions);
        let type_around = std::mem::take(&mut self.definition_type);
        if !self.take_objects(1) {
            self.definition_type = type_around;
            self.defining_symbols.pop();
            let short = self.shortfall(art_start, short);
            self.short_symbols.insert(name.to_string(), short);
            self.keep_since(before);
            (self.in_look, self.drawn, self.pattern_mask_art, self.copied, self.brush_marks) = placed_in;
            return false;
        }
        #[cfg(test)]
        super::DEFINITIONS_WRITTEN.with(|c| c.set(c.get() + 1));
        // The art is written in the symbol's space, from the state `0 A` and `0 Xw` set, from the
        // document at its own size.
        let origin = self.canvas_origin;
        let about_origin = Affine::new([1.0, 0.0, 0.0, -1.0, -origin.0, origin.1]);
        let page_doc = std::mem::replace(&mut self.doc, doc);
        let saved = (
            std::mem::take(&mut self.body),
            (self.to_art, self.grad_space, self.canvas, self.instance_space),
            self.state.replace((false, false)),
            self.gs.replace(Xy::OPAQUE),
            (self.clip.take(), std::mem::take(&mut self.shown)),
            // Every instance draws the one definition, also one in a knockout group, so the art's live
            // objects get the setting they need there. It draws the same elsewhere.
            (self.block_start, self.block_end, std::mem::replace(&mut self.knocks_out, true)),
            (std::mem::replace(&mut self.in_symbol, true), std::mem::take(&mut self.hidden), std::mem::take(&mut self.flat_gradients)),
            self.root_entries.take(),
            std::mem::take(&mut self.wrote_pattern),
            (std::mem::take(&mut self.wrote_fixed), std::mem::replace(&mut self.inner_scale, 1.0)),
            (std::mem::take(&mut self.wrote_gradient_art), std::mem::take(&mut self.wrote_freeform)),
            // The art's type and its masks' objects are written with their art styles, those of no other art.
            (std::mem::replace(&mut self.styled, self.symbol_styled.get(name).cloned().unwrap_or_default()), self.mask_level.take()),
            // The type whose characters' stroke moves to the object is found below for this art.
            std::mem::take(&mut self.own_strokes),
            // Nor is any of it a member of a group being written around the instance.
            (self.group_level.take(), std::mem::take(&mut self.styled_around), self.gradients_flat, self.gradients_limited),
            // The styles that hold its type's patterns place them in this art's space, and its type is at
            // its own size on a large canvas too.
            (std::mem::take(&mut self.texts.links), std::mem::replace(&mut self.texts.canvas_scale, 1.0)),
        );
        // The matrices of gradients, instances and type's patterns are written about the canvas point
        // of art space's origin, y up; `Bg` places a gradient on the art as it lies in the symbol's space.
        (self.to_art, self.grad_space, self.canvas, self.instance_space) = (Affine::IDENTITY, about_origin, Affine::IDENTITY, about_origin);
        self.block_end = usize::MAX;
        let registration = u16::from(doc.symbol_registration(name).0.min(8)) + 1;
        let mut entries = format!("%_{registration} /Int (AI13PatternRegistrationType) ,\n");
        if doc.symbol_export_type(name) == SymbolExportType::Graphic {
            let _ = writeln!(entries, "%_{} /Int ({}) ,", symbol_guides::GRAPHIC, symbol_guides::EXPORT_TYPE_KEY);
        }
        // Whether the canvas cuts scaled instances by guides that the definition doesn't hold.
        let mut uncut = false;
        if let Some(grid) = self.symbol_grids.get(name).copied() {
            match grid {
                Ok(grid) => {
                    let grid = grid.map(crate::ai_ops::precise).join(" ");
                    let _ = write!(
                        entries,
                        "%_1 /Bool ({}) ,\n%_{grid} 0 0 /RealMatrix\n%_ ({}) ,\n",
                        symbol_guides::ENABLED_KEY,
                        symbol_guides::GRID_KEY
                    );
                }
                Err(cuts) => {
                    self.warn(SYMBOL_GUIDES);
                    uncut = cuts;
                }
            }
        }
        if sym.dynamic {
            let _ = writeln!(entries, "%_1 /Int ({DYNAMIC_KEY}) ,");
        }
        if let Some(json) = self.variant_kept(name) {
            let _ = writeln!(entries, "%_{} /String ({VARIANT_KEY}) ,", ps::bytes(hex_encode(&json).as_bytes()));
        }
        // The canvas draws a symbol's art even when its root is hidden, so the root is written shown.
        let shown;
        let root: &Node = if art.visible {
            art
        } else {
            let mut a = art.clone();
            a.visible = true;
            shown = a;
            &shown
        };
        let sliced = self.symbol_grids.get(name).is_some_and(Result::is_ok);
        let own_strokes = self.own_symbol_strokes(root, sliced);
        let root = own_strokes.as_deref().unwrap_or(root);
        // A definition holds a group: art of another kind, and a plain group of one object (which
        // the reader takes for that group), are written in one, and so is type written with an art
        // style ([`Self::wrapped_symbol_art`]).
        let wrap = !matches!(root.kind, NodeKind::Group { clip: false, .. }) || crate::import::symbol_art_member(root).is_some();
        // A definition is read back on its own, so its art is as deep as that group makes it.
        let (nest, depth) = (std::mem::replace(&mut self.nest, 1), std::mem::replace(&mut self.depth, usize::from(wrap)));
        let pattern_depth = std::mem::take(&mut self.pattern_depth);
        let rebound = std::mem::take(&mut self.on_path.rebound);
        if self.wrapped_symbol_art(root, wrap) {
            if self.symbols_live && self.wrote_pattern {
                let _ = writeln!(entries, "%_1 /Int ({PATTERN_SPACE_KEY}) ,");
            }
            let _ = write!(self.body, "U\n%_/ArtDictionary :\n{entries}%_;\n%_\n9 () XW\n");
        } else {
            // A group always writes its dictionary ([`Self::dictionary`]), which takes the entries.
            // It counts itself, in the room kept for it above.
            self.root_entries = Some((root.id, entries));
            self.objects -= 1;
            self.node(root);
        }
        (self.nest, self.depth, self.pattern_depth) = (nest, depth, pattern_depth);
        self.rebound_symbol(name, rebound);
        // Objects the writing doesn't pass through one by one (clipping paths, a clipping group's
        // own path) count as well.
        vectorcraft_doc::swatches::walk_with_masks(&sym.art, &mut |m| self.wrote_fixed |= redrawn(m));
        // Effects that change its shape have their own size in each instance.
        self.wrote_fixed |= self.unbaked_type.contains_key(name) || self.shaped_symbols.sized.contains(name);
        let (pattern, fixed, gradient_art, freeform) = (self.wrote_pattern, self.wrote_fixed || uncut, self.wrote_gradient_art, self.wrote_freeform);
        let scale = self.inner_scale;
        let art;
        (
            art,
            (self.to_art, self.grad_space, self.canvas, self.instance_space),
            self.state,
            self.gs,
            (self.clip, self.shown),
            (self.block_start, self.block_end, self.knocks_out),
            (self.in_symbol, self.hidden, self.flat_gradients),
            self.root_entries,
            self.wrote_pattern,
            (self.wrote_fixed, self.inner_scale),
            (self.wrote_gradient_art, self.wrote_freeform),
            (self.styled, self.mask_level),
            self.own_strokes,
            (self.group_level, self.styled_around, self.gradients_flat, self.gradients_limited),
            (self.texts.links, self.texts.canvas_scale),
        ) = saved;
        self.doc = page_doc;
        (self.in_look, self.drawn, self.pattern_mask_art, self.copied, self.brush_marks) = placed_in;
        let art = std::mem::replace(&mut self.body, art);
        let own_type = std::mem::replace(&mut self.definition_type, type_around);
        self.defining_symbols.pop();
        if self.left_out_since(art_start) {
            self.give_back(art_start, &art);
            self.bound.truncate(bound);
            self.assets_back(assets);
            self.texts_back(texts, typed);
            let short = self.shortfall(art_start, short);
            self.short_symbols.insert(name.to_string(), short);
            self.keep_since(before);
            return false;
        }
        self.keep_since(before);
        // What the definition holds, noted only now that it stays: one taken out may be written
        // again later without it.
        for (holds, symbols) in [
            (pattern, &mut self.pattern_written),
            (fixed, &mut self.fixed_symbols),
            (gradient_art, &mut self.gradient_symbols),
            (freeform, &mut self.freeform_symbols),
        ] {
            if holds {
                symbols.insert(name.to_string());
            }
        }
        if scale > 1.0 {
            self.symbol_scales.insert(name.to_string(), scale);
        }
        let ae = if self.version.number().is_some() { "" } else { "0 Ae\n" };
        let text = format!("%AI14_BeginSymbol\n{}\n0 A\n0 Xw\n{ae}{art}%AI10_EndSymbol\n", ps::bytes(name.as_bytes()));
        self.defined_symbols.insert(name.to_string());
        self.keep_definition_type(name, &sym.art, own_type);
        self.typed_definitions += usize::from(self.texts.added_since(texts));
        self.symbol_defs.push(text);
        true
    }

    /// Every symbol of the document defined, in its order (those its art uses before it): the
    /// Symbols panel keeps the ones no instance uses too, and on a large canvas all of them. The
    /// copies of a placed document's symbols without 9-slice guides are defined where one is used.
    pub(in crate::ai_editing) fn symbols(&mut self) {
        let doc = self.symbol_doc;
        for s in doc.symbols.iter().filter(|s| !doc.is_unsliced_copy(&s.name)) {
            self.define_symbol(&s.name);
        }
    }

    /// The symbol definitions, in the setup after the patterns: `%AI5_Begin_NonPrinting`, `Np`, each
    /// definition, `%AI5_End_NonPrinting--`.
    pub(in crate::ai_editing) fn symbol_definitions(&self, s: &mut String) {
        if self.symbol_defs.is_empty() {
            return;
        }
        s.push_str("%AI5_Begin_NonPrinting\nNp\n");
        for d in &self.symbol_defs {
            s.push_str(d);
        }
        s.push_str("%AI5_End_NonPrinting--\n");
    }

    /// The symbol list, after the palette: the names of the symbols defined in the document's order
    /// (the Symbols panel's), between `%AI24_BeginSymbolList` and `%AI24_EndSymbolList`
    /// (`%AI10_BeginSymbolList` and `%AI10_EndSymbolList` in an older version's data) in a non-printing block.
    pub(in crate::ai_editing) fn symbol_list(&self, s: &mut String) {
        if self.symbol_defs.is_empty() {
            return;
        }
        let since = if self.version.number().is_some() { 10 } else { 24 };
        let _ = writeln!(s, "%AI5_Begin_NonPrinting\nNp\n%AI{since}_BeginSymbolList");
        for sym in &self.symbol_doc.symbols {
            if self.defined_symbols.contains(&sym.name) {
                let _ = writeln!(s, "{}", ps::bytes(sym.name.as_bytes()));
            }
        }
        let _ = writeln!(s, "%AI{since}_EndSymbolList\n%AI5_End_NonPrinting--");
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{SymbolSwap, SymbolVariant, symbols_read};

    use super::*;

    /// Each of many variants of one symbol keeps the symbol that replaces its nested one, and the names of the
    /// document's symbols are read once for all of them.
    #[test]
    fn many_variants_are_kept_with_one_read_of_the_symbols() {
        const COUNT: usize = 60;
        let variant =
            |i: usize| SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![0], symbol: format!("Star {i}"), scale: [1.0, 1.0] }] };
        let mut doc = Document::new(100.0, 100.0);
        let dot = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
        let card = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(dot)]));
        for i in 0..COUNT {
            let name = format!("Card {i}");
            doc.symbols.push(Symbol { name: name.clone(), art: card.clone(), dynamic: true });
            doc.set_symbol_variant(&name, Some(&variant(i)));
        }
        // The base symbol is the last one, so that a search for it passes all the others.
        doc.symbols.push(Symbol { name: "Card".into(), art: card, dynamic: true });

        let mut writer = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let before = symbols_read();
        let kept: Vec<Vec<u8>> = (0..COUNT).map(|i| writer.variant_kept(&format!("Card {i}")).unwrap()).collect();
        assert_eq!(symbols_read() - before, doc.symbols.len());
        let read: Vec<SymbolVariant> = kept.iter().map(|json| serde_json::from_slice(json).unwrap()).collect();
        assert_eq!(read, (0..COUNT).map(variant).collect::<Vec<_>>());
    }
}
