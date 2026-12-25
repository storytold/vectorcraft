//! Symbols: their definitions, the symbol list and their instances (see [`crate::ai_editing`] for
//! the form).

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use craft_geom::Affine;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, Document, Knockout, Node, NodeId, NodeKind, StrokeLayer, Symbol, SymbolExportType};

use super::copies::{SHORT_TEXT, long_text};
use super::gradient_art::holds_gradient_art;
use super::{MAX_NEST, Writer, Xy};
use crate::ai_editing::AiVersion;
use crate::import::MAX_SYMBOLS;
use crate::ps;

pub(in crate::ai_editing) const SYMBOL_ART: &str = "symbol instances with a fill, appearance changes, isolation, knockout or knockout shape of their own, instances of symbols with 9-slice guides or pattern paint, instances in pattern tiles or in art cut to a clipping object, instances scaled almost flat, instances that turn, mirror or scale symbols holding type, live objects, instances written as their art, shapes with rounded live corners or strokes written as outlines or brush art, instances that scale their symbol more than 100 times, instances that stretch symbols painted with freeform gradients or turn them by other than quarter turns, instances on the layers of a large canvas, instances in copies of art without room for their changes or their symbol's name, and instances of symbols past 4,096 are written as their art in the editing data for other apps";
pub(in crate::ai_editing) const SYMBOL_OPTIONS: &str =
    "the 9-slice guides and export types of symbols are left out of the editing data for other apps";
pub(in crate::ai_editing) const SYMBOL_CHANGES: &str =
    "the changes of dynamic symbol instances are kept in dictionary entries of their own, which other apps leave out";
pub(crate) const DYNAMIC_KEY: &str = "VectorCraftDynamicSymbol";
pub(crate) const OVERRIDES_KEY: &str = "VectorCraftSymbolOverrides";
/// What makes a symbol the base symbol's art with nested symbols replaced ([`vectorcraft_doc::SymbolVariant`]).
pub(crate) const VARIANT_KEY: &str = "VectorCraftSymbolVariant";
/// Version 1 declares that pattern matrices in this definition use its art coordinates.
/// Foreign definitions without that declaration retain the reader's conservative fallback.
pub(crate) const PATTERN_SPACE_KEY: &str = "VectorCraftSymbolPatternSpace";
const MAX_OVERRIDES_BYTES: usize = 1 << 20;

#[cfg(test)]
thread_local! {
    pub(in crate::ai_editing) static OVERRIDE_SERIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || s.len() / 2 > MAX_OVERRIDES_BYTES {
        return None;
    }
    s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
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
    /// regardless of its state.
    root_collapses: bool,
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
        let root_collapses = first.is_some() && kept_count == 1 && matches!(n.kind, NodeKind::Group { .. });
        Self { first, root_collapses }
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

/// Does child `i` of a clipping group of `count` children, the first one `first`, have another place
/// or paint as the group is written ([`Writer::clipped`])? They all do when the art is cut to an
/// object that isn't a path. When the clipping path can't paint its fills and strokes, they are paths
/// of their own: its fills come before the other children and move them, and its strokes come after
/// them. The clipping path itself is then unpainted. A gradient written as art is one it can't
/// paint, but under an opacity mask it is the average color, which the path can.
fn moved_in_clip(first: &Node, i: usize, count: usize, version: AiVersion) -> bool {
    let gradient_art = first.extras().mask.is_none() && holds_gradient_art(first, version);
    let apart = gradient_art || super::splits(first) || outlines_a_stroke(first, version);
    super::clip_path(first).is_none() || (apart && (i == 0 || i >= count || super::visible_items(first).iter().any(|i| i.is_fill())))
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
fn serialized(overrides: &[vectorcraft_doc::SymbolOverride], most: usize) -> Option<Vec<u8>> {
    #[cfg(test)]
    OVERRIDE_SERIALIZATIONS.with(|count| count.set(count.get() + 1));
    let mut json = Capped { bytes: vec![], most };
    serde_json::to_writer(&mut json, overrides).ok()?;
    Some(json.bytes)
}

/// Whether the targets of the changes `overrides` to `art` remain safe after import. `version`: the
/// data's.
fn changes_kept(
    art: &Node,
    overrides: &[vectorcraft_doc::SymbolOverride],
    omissions: &mut HashMap<*const Node, OmissionFacts>,
    version: AiVersion,
) -> bool {
    for o in overrides {
        let Some(n) = kept_part(art, &o.path, !o.is_empty(), omissions, version) else { return false };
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
                return false;
            }
        }
        // A part painted with such a gradient is a group in the definition, which a new fill or
        // stroke would paint over, and a path past the part names an object in the group.
        if !o.is_empty()
            && holds_gradient_art(n, version)
            && (o.fill.is_some() || o.stroke.is_some() || vectorcraft_doc::symbol_overrides::part(art, &o.path).is_none())
        {
            return false;
        }
    }
    true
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
            && let Some(sym) = doc.symbols.iter().find(|s| s.name == name)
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

/// The object of `art` that `path` names, or the last one on the way to it; `None` when the path
/// names another object once the editing data is read back. `used`: something is kept for the object,
/// so its place in a clipping group counts ([`moved_in_clip`]). `version`: the data's.
fn kept_part<'n>(
    art: &'n Node,
    path: &[u32],
    used: bool,
    omissions: &mut HashMap<*const Node, OmissionFacts>,
    version: AiVersion,
) -> Option<&'n Node> {
    fn group_kids(n: &Node) -> Option<&Vec<std::sync::Arc<Node>>> {
        n.children().filter(|_| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }))
    }
    if omissions.entry(std::ptr::from_ref(art)).or_insert_with(|| OmissionFacts::of(art)).root_collapses {
        return None;
    }
    let mut n = art;
    for &i in path.iter().take(vectorcraft_doc::symbol_overrides::MAX_PATH_DEPTH) {
        let Some(kids) = group_kids(n) else { break };
        if n.clips() && used && kids.first().is_some_and(|first| moved_in_clip(first, i as usize, kids.len(), version)) {
            return None;
        }
        let Some(c) = kids.get(i as usize) else { break };
        let facts = omissions.entry(std::ptr::from_ref(n)).or_insert_with(|| OmissionFacts::of(n));
        if facts.first.is_some_and(|f| f <= i as usize) {
            return None;
        }
        n = c;
    }
    Some(n)
}

/// Does `xf` scale evenly, by quarter turns and mirrors at most? A freeform gradient mixes its
/// colors by distance over the box it paints, so its colors move with the art only then.
fn even_scale(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let close = |x: f64, y: f64| (x.abs() - y.abs()).abs() <= 1e-6 * a.hypot(b).max(c.hypot(d));
    (close(b, 0.0) && close(c, 0.0) && close(a, d)) || (close(a, 0.0) && close(d, 0.0) && close(b, c))
}

/// The most that `xf` scales along an axis of the art it places.
fn stretch(xf: Affine) -> f64 {
    let [a, b, c, d, ..] = xf.as_coeffs();
    a.hypot(b).max(c.hypot(d))
}

impl Writer<'_> {
    /// Whether instance `n` of symbol `symbol`, placed by `xf`, is written as an instance: not on the
    /// layers of a large canvas, in a pattern's tile or in art cut to a clipping object, without a
    /// fill, generated color, scaled art strokes or appearance changes of its own (which stain or change the art it draws;
    /// a dynamic symbol's instance keeps its changes only when they are within the reader's limit and [`changes_kept`]) and without
    /// isolation, knockout or knockout shape of its own (which an instance's transparency doesn't
    /// hold), of a symbol without 9-slice guides and without pattern paint in its art (the canvas
    /// keeps an instance's pattern tiles where the document puts them, and a definition's art moves
    /// with each instance) whose definition can be written ([`Self::define_symbol`]), by a matrix
    /// that keeps the art's area as it is written and scales it as the definition allows
    /// ([`Self::keeps_scale`]), and in a copy of art only while the symbol's name and the changes fit
    /// in the room for copies ([`Self::instance_text`]).
    pub(super) fn live_instance(&mut self, n: &Node, symbol: &str, xf: Affine) -> bool {
        self.placed_as_instance(n, symbol, xf)
            && self.define_symbol(symbol)
            && !self.symbol_paints_pattern(symbol)
            && self.keeps_scale(symbol, xf)
            && self.instance_changes(n, symbol)
    }

    /// [`Self::instance_text`] of instance `n` of `symbol`.
    pub(super) fn instance_changes(&mut self, n: &Node, symbol: &str) -> bool {
        let sym = self.symbol_doc.symbols.iter().find(|s| s.name == symbol);
        sym.is_some_and(|s| self.instance_text(n.id, s, &n.extras().symbol_overrides))
    }

    /// The part of [`Self::live_instance`] that needs the definition of `symbol`, for an instance placed
    /// by `xf` whose record is written already ([`Self::instance_record`]).
    pub(super) fn live_instance_defined(&mut self, symbol: &str, xf: Affine) -> bool {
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
        let Some(sym) = self.symbol_doc.symbols.iter().find(|s| s.name == symbol) else { return false };
        let overrides = &n.extras().symbol_overrides;
        if !self.placed_as_instance(n, symbol, xf) || self.symbol_paints_pattern(symbol) {
            return false;
        }
        let (scale, fixed) = self.scale_held(symbol, 0, &mut HashMap::new());
        self.scale_kept(symbol, xf, fixed)
            && (fixed || stretch(xf) * scale <= MAX_SCALE)
            && (overrides.is_empty()
                || (serialized(overrides, MAX_OVERRIDES_BYTES).is_some()
                    && changes_kept(&sym.art, overrides, &mut self.symbol_omissions, self.version)))
    }

    /// The most that instances in the art of `symbol` scale the art of theirs, as
    /// [`Self::symbol_scales`] holds it, and whether the definition of `symbol` takes only matrices
    /// that move it ([`Self::fixed_symbols`]): both as far as the art tells while the symbol isn't
    /// defined. `known` keeps what was found of each symbol, and `depth` is how many symbols this one
    /// is looked through in: an instance that [`Self::define_symbol`] finds too deep, of a symbol the
    /// document doesn't have, or of a symbol in its own art is written as its art.
    fn scale_held(&self, symbol: &str, depth: u32, known: &mut HashMap<String, (f64, bool)>) -> (f64, bool) {
        if self.defined_symbols.contains(symbol) {
            return (self.symbol_scales.get(symbol).copied().unwrap_or(1.0), self.fixed_symbols.contains(symbol));
        }
        if let Some(held) = known.get(symbol) {
            return *held;
        }
        let Some(sym) = self.symbol_doc.symbols.iter().find(|s| s.name == symbol) else { return (1.0, true) };
        if depth >= MAX_NEST {
            return (1.0, true);
        }
        known.insert(symbol.to_string(), (1.0, true));
        let (mut scale, mut fixed) = (1.0, false);
        vectorcraft_doc::swatches::walk_with_masks(&sym.art, &mut |m| {
            fixed |= redrawn(m);
            if let NodeKind::SymbolInstance { symbol, xf } = &m.kind {
                let (inner, inner_fixed) = self.scale_held(symbol, depth + 1, known);
                let within = stretch(*xf) * inner;
                // One written as its art doesn't scale with the art around it.
                if inner_fixed || within > MAX_SCALE || !self.needs_definition(m, symbol, *xf) {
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
    /// placed by `xf`, lies, and whether it asks for the definition ([`Self::needs_definition`]).
    fn placed_as_instance(&self, n: &Node, symbol: &str, xf: Affine) -> bool {
        (self.symbols_live || self.in_symbol) && self.defining.is_empty() && self.clip.is_none() && self.needs_definition(n, symbol, xf)
    }

    /// Whether the texts that live instance `id` of symbol `sym` is written with are kept: the symbol's
    /// name and the instance's changes `overrides` ([`serialized`], [`changes_kept`]), which go in
    /// [`Self::instance_entries`]. In a copy of art they must fit in the room for copies
    /// ([`Self::text_room`]), where they are then charged ([`long_text`]).
    fn instance_text(&mut self, id: NodeId, sym: &Symbol, overrides: &[vectorcraft_doc::SymbolOverride]) -> bool {
        let name = long_text(sym.name.len());
        let Some(room) = self.text_room().checked_sub(name) else {
            self.refuse_text(0);
            return false;
        };
        let mut charged = name;
        if !overrides.is_empty() {
            // Each byte is written as two digits.
            let most = MAX_OVERRIDES_BYTES.min(room.saturating_add(SHORT_TEXT) / 2);
            let Some(json) = serialized(overrides, most) else {
                if most < MAX_OVERRIDES_BYTES {
                    self.refuse_text(most);
                }
                return false;
            };
            if !changes_kept(&sym.art, overrides, &mut self.symbol_omissions, self.version) {
                return false;
            }
            let changes = hex_encode(&json);
            charged += long_text(changes.len());
            self.instance_entries = Some((id, format!("%_{} /String ({OVERRIDES_KEY}) ,\n", ps::bytes(changes.as_bytes()))));
        }
        if self.copied > 0 {
            self.copied_anchors += charged;
        }
        true
    }

    /// Whether instance `n` of symbol `symbol`, placed by `xf`, asks for the symbol's definition where
    /// instances are written live ([`Self::live_instance`]): its own state, the symbol's lack of
    /// 9-slice guides and its matrix allow an instance.
    fn needs_definition(&self, n: &Node, symbol: &str, xf: Affine) -> bool {
        let dynamic = self.symbol_doc.symbols.iter().find(|s| s.name == symbol).is_some_and(|s| s.dynamic);
        let own = vectorcraft_brush::stain(n).is_some()
            || n.extras().repeater_color.is_some()
            || vectorcraft_doc::symbol_overrides::scales_art_strokes(n)
            || (!dynamic && !n.extras().symbol_overrides.is_empty());
        let group_state = n.isolate || n.knockout != Knockout::Neutral || n.knockout_shape;
        // The matrix as written (to ten decimals) must still keep the art's area.
        let m = Affine::new((self.instance_space * xf).as_coeffs().map(|v| (v * 1e10).round() / 1e10));
        !own && !group_state
            && self.doc.symbol_nine_slice(symbol).is_none()
            && m.as_coeffs().iter().all(|v| v.is_finite())
            && m.determinant().abs() >= 1e-12
    }

    /// What makes symbol `name` a variant, as its dictionary keeps it; `None` for an ordinary symbol,
    /// and when its replacements would name other objects of the base symbol's art once read back.
    fn variant_kept(&mut self, name: &str) -> Option<Vec<u8>> {
        let doc = self.symbol_doc;
        let v = doc.symbol_variant(name)?;
        let base = doc.symbols.iter().find(|s| s.name == v.of)?;
        let json = serde_json::to_vec(&v).ok()?;
        let kept = v.swaps.iter().all(|s| kept_part(&base.art, &s.path, true, &mut self.symbol_omissions, self.version).is_some());
        (kept && json.len() <= MAX_OVERRIDES_BYTES).then_some(json)
    }

    /// Whether instance matrix `xf` places symbol `symbol`'s definition as the canvas draws the
    /// instance. A definition holding art the canvas works out again after placing an instance
    /// ([`redrawn`], strokes written as outlines or brush art, and instances written as their art)
    /// takes only matrices that move it;
    /// any other takes a scale up to [`MAX_SCALE`], nested instances' scales included, and one
    /// holding a freeform gradient's mesh only an even one ([`even_scale`]). A live instance in a
    /// symbol's art passes all three to that symbol.
    fn keeps_scale(&mut self, symbol: &str, xf: Affine) -> bool {
        let fixed = self.fixed_symbols.contains(symbol);
        let keeps = self.scale_kept(symbol, xf, fixed);
        if keeps && self.in_symbol {
            self.wrote_fixed |= fixed;
            self.wrote_freeform |= self.freeform_symbols.contains(symbol);
            self.inner_scale = self.inner_scale.max(self.scale_within(symbol, xf));
        }
        keeps
    }

    /// The scale instance matrix `xf` gives symbol `symbol`'s art, nested instances' scales included.
    fn scale_within(&self, symbol: &str, xf: Affine) -> f64 {
        stretch(xf) * self.symbol_scales.get(symbol).copied().unwrap_or(1.0)
    }

    /// [`Self::keeps_scale`] for a definition that takes only matrices that move it (`fixed`) or others
    /// too, noting nothing.
    fn scale_kept(&self, symbol: &str, xf: Affine, fixed: bool) -> bool {
        if fixed {
            let [a, b, c, d, ..] = xf.as_coeffs();
            return (a - 1.0).abs() < 1e-9 && b.abs() < 1e-9 && c.abs() < 1e-9 && (d - 1.0).abs() < 1e-9;
        }
        self.scale_within(symbol, xf) <= MAX_SCALE && (!self.freeform_symbols.contains(symbol) || even_scale(xf))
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
        if let Some(sym) = doc.symbols.iter().find(|s| s.name == name) {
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
        let m = self.instance_space * xf;
        let _ = write!(self.body, "/SymbolInstance :\n{} /SymbolRef ,\n", ps::bytes(symbol.as_bytes()));
        for v in m.as_coeffs() {
            self.body.push_str(&super::images::precise(v));
            self.body.push(' ');
        }
        self.body.push_str("/RTransformMatrix\n;\n");
    }

    /// Write symbol `name`'s definition, once: `%AI14_BeginSymbol`, `(name)`, `0 A`, `0 Xw`, `0 Ae`,
    /// the art in the symbol's space (y down: its numbers are the symbol's own) as a group (`u` …
    /// `U`; art that isn't a group, or is a plain group of one object, in a group of its own), the
    /// symbol's registration point (`AI13PatternRegistrationType`, 1 to 9 from the top left, row by
    /// row) in that group's dictionary, `9 () XW`, `%AI10_EndSymbol`. Linked images in the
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
        let Some(sym) = doc.symbols.iter().find(|s| s.name == name) else { return false };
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
        if doc.symbol_export_type(name) != SymbolExportType::default() || doc.symbol_nine_slice(name).is_some() {
            self.warn(SYMBOL_OPTIONS);
        }
        // The art's effects are its own, not those of a drawn look that first places it, and its
        // text wrap options are its own, not left out with the drawn art that first places it. Nor is
        // it art of the pattern's tile whose opacity mask first places it.
        // It isn't a copy, whatever copy of art first places it.
        let placed_in = (
            std::mem::take(&mut self.in_look),
            std::mem::take(&mut self.drawn),
            std::mem::take(&mut self.pattern_mask_art),
            std::mem::take(&mut self.copied),
        );
        self.defining_symbols.push(name.to_string());
        // The objects of this definition and of those it defines first.
        let before = self.charges();
        self.define_placed_symbols(&sym.art);
        if self.symbol_defs.len() + self.defining_symbols.len() > MAX_SYMBOLS {
            self.defining_symbols.pop();
            self.keep_since(before);
            self.warn(SYMBOL_COUNT);
            (self.in_look, self.drawn, self.pattern_mask_art, self.copied) = placed_in;
            return false;
        }
        // The group that holds the art is an object of the definition ([`Self::take_objects`]);
        // without room for it, or for all the art, there is no definition.
        // The symbols of its art that weren't defined for their depth count from the first of them.
        let art_start = super::Charges { depth_refusals: before.depth_refusals, ..self.charges() };
        let (bound, assets) = (self.bound.len(), self.asset_order.len());
        let (texts, typed) = (self.texts.written(), self.typed_definitions);
        if !self.take_objects(1) {
            self.defining_symbols.pop();
            let short = self.shortfall(art_start, short);
            self.short_symbols.insert(name.to_string(), short);
            self.keep_since(before);
            (self.in_look, self.drawn, self.pattern_mask_art, self.copied) = placed_in;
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
            (self.block_start, self.block_end),
            (std::mem::replace(&mut self.in_symbol, true), std::mem::take(&mut self.hidden), std::mem::take(&mut self.flat_gradients)),
            self.root_entries.take(),
            std::mem::take(&mut self.wrote_pattern),
            (std::mem::take(&mut self.wrote_fixed), std::mem::replace(&mut self.inner_scale, 1.0)),
            (std::mem::take(&mut self.wrote_gradient_art), std::mem::take(&mut self.wrote_freeform)),
            // The art's masks' objects are written with their art styles, those of no other art.
            (std::mem::replace(&mut self.styled, self.symbol_styled.get(name).cloned().unwrap_or_default()), self.mask_level.take()),
            // The styles that hold its type's patterns place them in this art's space.
            std::mem::take(&mut self.texts.links),
        );
        // The matrices of gradients, instances and type's patterns are written about the canvas point
        // of art space's origin, y up; `Bg` places a gradient on the art as it lies in the symbol's space.
        (self.to_art, self.grad_space, self.canvas, self.instance_space) = (Affine::IDENTITY, about_origin, Affine::IDENTITY, about_origin);
        self.block_end = usize::MAX;
        let registration = u16::from(doc.symbol_registration(name).0.min(8)) + 1;
        let mut entries = format!("%_{registration} /Int (AI13PatternRegistrationType) ,\n");
        if sym.dynamic {
            let _ = writeln!(entries, "%_1 /Int ({DYNAMIC_KEY}) ,");
        }
        if let Some(json) = self.variant_kept(name) {
            let _ = writeln!(entries, "%_{} /String ({VARIANT_KEY}) ,", ps::bytes(hex_encode(&json).as_bytes()));
        }
        // The canvas draws a symbol's art even when its root is hidden, so the root is written shown.
        let shown;
        let root: &Node = if sym.art.visible {
            &sym.art
        } else {
            let mut a = (*sym.art).clone();
            a.visible = true;
            shown = a;
            &shown
        };
        // A definition holds a group: art of another kind, and a plain group of one object (which
        // the reader takes for that group), are written in one.
        let wrap = !matches!(root.kind, NodeKind::Group { clip: false, .. }) || crate::import::symbol_art_member(root).is_some();
        let nest = std::mem::replace(&mut self.nest, 1);
        let rebound = std::mem::take(&mut self.on_path.rebound);
        if wrap {
            self.line("u");
            self.node(root);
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
        self.nest = nest;
        self.rebound_symbol(name, rebound);
        // Objects the writing doesn't pass through one by one (clipping paths, a clipping group's
        // own path) count as well.
        vectorcraft_doc::swatches::walk_with_masks(&sym.art, &mut |m| self.wrote_fixed |= redrawn(m));
        let (pattern, fixed, gradient_art, freeform) = (self.wrote_pattern, self.wrote_fixed, self.wrote_gradient_art, self.wrote_freeform);
        let scale = self.inner_scale;
        let art;
        (
            art,
            (self.to_art, self.grad_space, self.canvas, self.instance_space),
            self.state,
            self.gs,
            (self.clip, self.shown),
            (self.block_start, self.block_end),
            (self.in_symbol, self.hidden, self.flat_gradients),
            self.root_entries,
            self.wrote_pattern,
            (self.wrote_fixed, self.inner_scale),
            (self.wrote_gradient_art, self.wrote_freeform),
            (self.styled, self.mask_level),
            self.texts.links,
        ) = saved;
        self.doc = page_doc;
        (self.in_look, self.drawn, self.pattern_mask_art, self.copied) = placed_in;
        let art = std::mem::replace(&mut self.body, art);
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
