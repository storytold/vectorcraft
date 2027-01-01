//! The overprint of the art that the brush of an overprinting stroke draws.
//!
//! The canvas overprints that art with its stroke. Such a stroke isn't written with its brush
//! ([`Writer::brush_filter`]), so the file has only what each object of the art says, and the objects are
//! written with the overprint. The paint of a symbol's art is in the symbol's definition, which other
//! instances share: an instance in such art is written as its art.

use vectorcraft_color::{BlendMode, Color, GradientKind, Paint};
use vectorcraft_doc::{AppearanceItem, FillLayer, Node, NodeKind, PatternDef, StrokeLayer, tile_overprint};

use super::copies::{anchor_count, anchors_held};
use super::{MAX_NEST, Writer, Xy, object_count, visible_items};

/// The most objects that the symbols in the art of overprinting brush strokes are written as in one
/// file. The instances of strokes past it stay live, and knock out.
pub(super) const MAX_MARKED_SYMBOL_OBJECTS: usize = 20_000;

pub(in crate::ai_editing) const BRUSH_SYMBOLS_KNOCK_OUT: &str = "symbols in the brush art of some overprinting strokes knock out what is below them in the editing data for other apps: written as their art they would be too many objects or anchors, or nested too deep";

pub(in crate::ai_editing) const BRUSH_ART_KNOCKS_OUT: &str = "images, gradient meshes and freeform gradients in the brush art of overprinting strokes knock out what is below them in the editing data for other apps, which has no overprint for them";

pub(in crate::ai_editing) const TILES_KNOCK_OUT: &str = "some objects in overprinting pattern tiles knock out in the editing data for other apps, including objects over another color, images, live art and art that can blend with what is below the fill. Overprint settings are kept for the art of tiles of more than 512 fills, strokes and runs of type";

/// How the art being written follows the overprinting brush stroke it is in.
#[derive(Clone, Copy, Default)]
pub(super) struct BrushMarks {
    /// The art is that of such a stroke's brush: its fills and strokes in Normal mode overprint.
    overprint: bool,
    /// Its symbol instances stay live, as their art has no room ([`MAX_MARKED_SYMBOL_OBJECTS`]).
    live_symbols: bool,
}

/// Estimates written objects by counting the paths for each paint and the groups that hold them.
fn symbol_art_objects(n: &Node) -> usize {
    let mut count = 0usize;
    n.walk(&mut |node| {
        let paints = node.appearance.items.iter().filter(|item| vectorcraft_effects::draws(item)).count().max(1);
        let paths = match &node.kind {
            NodeKind::Path { path, .. } => object_count(path.subpaths.len()).max(1),
            NodeKind::Compound { .. } => {
                let mut paths = 1usize;
                node.walk(&mut |part| {
                    if let Some(path) = part.path_data() {
                        paths = paths.saturating_add(path.subpaths.len());
                    }
                });
                paths
            }
            _ => 1,
        };
        count = count.saturating_add(paths.saturating_mul(paints)).saturating_add(usize::from(paints > 1));
    });
    count
}

impl Writer<'_> {
    /// Takes the objects that the symbol instances in `n` are written as, and the anchors they are
    /// charged for ([`anchors_held`], [`Self::anchors_repeated`]), off `left`, those of the symbols in
    /// their art included, up to [`MAX_NEST`] inside one another. False when they are more than that.
    fn take_symbol_art(&self, n: &Node, nest: u32, left: &mut (usize, usize)) -> bool {
        if nest >= MAX_NEST {
            return true;
        }
        let mut placed: Vec<&str> = vec![];
        n.walk(&mut |m| {
            if let NodeKind::SymbolInstance { symbol, .. } = &m.kind {
                placed.push(symbol);
            }
        });
        let doc = self.symbol_doc;
        placed.into_iter().all(|name| {
            let Some(symbol) = doc.symbols.iter().find(|s| s.name == name) else { return true };
            // The objects first: they bound the art whose anchors are counted.
            let Some(objects) = left.0.checked_sub(symbol_art_objects(&symbol.art)) else { return false };
            let charged = anchors_held(&symbol.art).saturating_add(self.anchors_repeated(&symbol.art));
            let Some(anchors) = left.1.checked_sub(charged) else { return false };
            *left = (objects, anchors);
            self.take_symbol_art(&symbol.art, nest + 1, left)
        })
    }

    /// The anchors that the paths and compound paths in `n`, those of its opacity masks included, are
    /// charged for beyond the once that [`anchors_held`] counts them: each fill and stroke written as an
    /// object of its own repeats its path. The tiles, brush art and outlines that a paint can be written
    /// as aren't known before they are made ([`Self::marked_instance`]).
    fn anchors_repeated(&self, n: &Node) -> usize {
        let compound = matches!(n.kind, NodeKind::Compound { .. });
        let anchors = match &n.kind {
            NodeKind::Path { path, guide: false, .. } => anchor_count(&path.subpaths),
            NodeKind::Compound { children, .. } => anchor_count(children.iter().filter_map(|c| c.path_data()).flat_map(|p| &p.subpaths)),
            _ => 0,
        };
        let own = if anchors == 0 { 0 } else { anchors.saturating_mul(self.paint_objects(n).saturating_sub(1)) };
        // A compound path paints its members, which have no paint of their own.
        let members = if compound { None } else { n.children() };
        let mask = n.extras().mask.as_deref().map(|m| &*m.art);
        members.into_iter().flatten().map(|c| &**c).chain(mask).fold(own, |sum, c| sum.saturating_add(self.anchors_repeated(c)))
    }

    /// The path objects that the fills and strokes of path or compound path `n` are written as: one for
    /// a fill with a plain stroke over it, unless they are cut to a region ([`Writer::path_object`]),
    /// else one for each. A gradient that [`Writer::items`] places counts as a color. A freeform one
    /// counts apart from the stroke over it.
    fn paint_objects(&self, n: &Node) -> usize {
        let mut items: Vec<AppearanceItem> = visible_items(n).into_iter().cloned().collect();
        for item in &mut items {
            let placed = matches!(item.paint(), Paint::Gradient(g) if g.gradient.kind != GradientKind::Freeform);
            match item {
                AppearanceItem::Fill(f) if placed => f.paint = Paint::solid(Color::BLACK),
                AppearanceItem::Stroke(s) if placed && s.path_gradient().is_none() && self.version.holds(16) => s.paint = Paint::solid(Color::BLACK),
                _ => {}
            }
        }
        match self.plain_paint(&items, Xy::of(n)) {
            Some((Some(_), Some(_), _)) if self.clip.is_some() => 2,
            Some(_) => 1,
            None => items.len(),
        }
    }

    /// Whether a symbol instance here is written with [`Self::marked_instance`].
    pub(super) fn tries_marked_art(&self, n: &Node) -> bool {
        matches!(n.kind, NodeKind::SymbolInstance { .. }) && self.brush_marks.overprint && !self.brush_marks.live_symbols && self.nest < MAX_NEST
    }

    /// [`Writer::write_object`] for symbol instance `n` in the art of an overprinting brush stroke, as
    /// its art. When some of that art is left out at a limit, all of it is taken out again. The instance
    /// and those after it in the stroke's art then stay live, with a warning. An instance that the format
    /// can't hold live keeps what was written of its art.
    #[inline(never)]
    pub(super) fn marked_instance(&mut self, n: &Node, around: u32, knocks_out: bool, tag: Option<String>) {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return self.write_object(n, around, knocks_out, tag) };
        let (copy, charges, warnings) = (self.copy_start(), self.charges(), self.warnings.len());
        self.write_object(n, around, knocks_out, tag.clone());
        let whole = !self.art_left_out_since(charges) && self.symbols_left_out == charges.symbols_left_out;
        if whole || !self.instance_with_room(n, symbol, *xf) {
            return;
        }
        // The warnings of a definition written since stay with it.
        let defined = self.definition_objects != charges.kept_objects;
        let made = self.symbol_nodes;
        self.take_out(copy);
        // An instance whose definition doesn't fit is written as its art again, with the same room. The
        // first try counts afterwards, so strokes that fail one after another stay bounded.
        self.symbol_nodes = charges.symbol_nodes + (self.definition_symbol_nodes - charges.kept_symbol_nodes);
        self.forget_left_out(charges);
        self.symbols_left_out = charges.symbols_left_out;
        if !defined {
            self.warnings_back(warnings);
        }
        self.warn(BRUSH_SYMBOLS_KNOCK_OUT);
        self.brush_marks.live_symbols = true;
        self.write_object(n, around, knocks_out, tag);
        self.symbol_nodes = self.symbol_nodes.max(made);
    }

    /// How the art `pieces` that the brush of `st` draws is written: overprinting where `st` does, in
    /// Normal mode.
    pub(super) fn marks_of(&mut self, st: &StrokeLayer, pieces: &[Node]) -> BrushMarks {
        if !st.overprint || st.blend != BlendMode::Normal {
            return BrushMarks::default();
        }
        // Leave room for the surrounding art in the file's object and anchor budgets.
        let object_room = self.object_room();
        let room = self.marked_symbol_room.min(object_room / 2);
        let mut left = (room, self.copied_anchor_room().min(self.made_room()).min(object_room) / 2);
        let live_symbols = !pieces.iter().all(|piece| self.take_symbol_art(piece, self.nest, &mut left));
        if !live_symbols {
            self.marked_symbol_room -= room - left.0;
        } else {
            self.warn(BRUSH_SYMBOLS_KNOCK_OUT);
        }
        BrushMarks { overprint: true, live_symbols }
    }

    /// Whether the art being written overprints with a brush stroke.
    pub(super) fn in_overprinting_brush(&self) -> bool {
        self.brush_marks.overprint
    }

    /// Whether a symbol instance here is written as its art because it overprints with a brush stroke.
    /// One inside [`MAX_NEST`] others stays live, with a warning: its art would be left out.
    pub(super) fn expands_marked_symbols(&mut self) -> bool {
        let marked = self.brush_marks.overprint && !self.brush_marks.live_symbols;
        if marked && self.nest >= MAX_NEST {
            self.warn(BRUSH_SYMBOLS_KNOCK_OUT);
            return false;
        }
        marked
    }

    /// Fill or stroke `item`, its paint ready to write, with the overprint of the brush stroke it is in.
    /// A freeform gradient written as a mesh, which holds no overprint, stays as it is.
    pub(super) fn with_brush_mark(&self, mut item: AppearanceItem) -> AppearanceItem {
        let mesh = matches!(item.paint(), Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform);
        if self.brush_marks.overprint && item.blend() == BlendMode::Normal && !mesh {
            *item.overprint_mut() = true;
        }
        item
    }

    /// Warn when art written without overprint is in an overprinting brush stroke.
    pub(super) fn warn_unmarked_art(&mut self) {
        if self.brush_marks.overprint {
            self.warn(BRUSH_ART_KNOCKS_OUT);
        }
    }

    /// The art of a tile of fill `f` with the pattern `def`, whose tiles are written one by one. Those of
    /// an overprinting fill overprint what is below it, but not one another, with a warning where some of
    /// their art still knocks out ([`tile_overprint::printed_tile`]).
    pub(super) fn printed_tile(&mut self, f: &FillLayer, def: &PatternDef) -> Vec<Node> {
        let (art, knocks_out) = tile_overprint::printed_tile(f, def, def.tile_art());
        if knocks_out && !self.in_look {
            self.warn(TILES_KNOCK_OUT);
        }
        art
    }

    /// Text object `n` with the overprint of the brush stroke it is in. `None` when it stays as it is.
    pub(super) fn marked_type(&self, n: &Node) -> Option<Node> {
        self.brush_marks.overprint.then(|| {
            let mut marked = n.clone();
            vectorcraft_brush::mark_brush_overprints(&mut marked);
            marked
        })
    }

    /// Whether the color of image `n` overprints: by its own setting, or with the brush stroke it is in.
    pub(super) fn image_overprints(&self, n: &Node) -> bool {
        n.colorize_overprints() || (self.brush_marks.overprint && n.extras().colorize.as_deref().is_some_and(|p| !p.is_none()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, FillRule, PathData, Point, Rect, Vec2, shapes};
    use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientPaint};
    use vectorcraft_doc::live::{GradientMesh, MeshPoint};
    use vectorcraft_doc::{Appearance, Document, NodeId, Symbol};

    use super::*;

    /// A document with the symbol `Dot`, a black square, and `Pair`, a group of two instances of it.
    fn pairs() -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let dot = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), black);
        let pair = Node::group(NodeId(0), vec![Arc::new(instance("Dot")), Arc::new(instance("Dot"))]);
        for (name, art) in [("Dot", dot), ("Pair", pair)] {
            doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        doc
    }

    /// An instance of the symbol `name` where its art is.
    fn instance(name: &str) -> Node {
        Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
    }

    /// The symbols in overprinting brush art are written as their art while there is room for all of it,
    /// the symbols in that art counted: the group and two instances of `Pair` and their two squares. Past
    /// that they stay live, with a warning. A stroke without overprint marks nothing.
    #[test]
    fn symbols_in_overprinting_brush_art_are_expanded_while_there_is_room() {
        let doc = pairs();
        let pieces = [instance("Pair")];
        let overprinting = StrokeLayer { overprint: true, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        // Half of the room for anchors is for these symbols: the squares have eight.
        for (room, anchors, objects, expanded) in [(5, 16, 16, true), (4, 16, 16, false), (5, 15, 16, false), (5, 16, 15, false)] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            (w.marked_symbol_room, w.max_copied_anchors, w.max_objects) = (room, anchors, objects);
            w.brush_marks = w.marks_of(&overprinting, &pieces);
            assert_eq!(
                (w.brush_marks.overprint, w.expands_marked_symbols()),
                (true, expanded),
                "room for {room}, {anchors} anchors, {objects} objects"
            );
            assert_eq!(w.marked_symbol_room, if expanded { 0 } else { room });
            assert_eq!(w.warnings, if expanded { vec![] } else { vec![BRUSH_SYMBOLS_KNOCK_OUT] });
            w.brush_marks = w.marks_of(&StrokeLayer { overprint: false, ..overprinting.clone() }, &pieces);
            assert!(!w.brush_marks.overprint && !w.expands_marked_symbols());
        }
    }

    /// Each fill writes both subpaths and a compound path, all in one group.
    #[test]
    fn symbol_art_budget_counts_each_fill_and_subpath() {
        let mut doc = Document::new(100.0, 100.0);
        let path = PathData::new(
            [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(20.0, 0.0, 30.0, 10.0)]
                .into_iter()
                .flat_map(|rect| shapes::rectangle(rect).subpaths)
                .collect(),
        );
        let items = [Color::BLACK, Color::rgb(1.0, 0.0, 0.0)].map(|color| AppearanceItem::Fill(FillLayer::new(Paint::solid(color))));
        let art = Node::path(NodeId(0), path, Appearance { items: items.to_vec(), ..Appearance::default() });
        doc.symbols.push(Symbol { dynamic: false, name: "Pair".into(), art: Arc::new(art) });
        let pieces = [instance("Pair")];
        let stroke = StrokeLayer { overprint: true, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        let needed = 2 * 3 + 1;
        for (room, expanded) in [(needed, true), (needed - 1, false)] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.marked_symbol_room = room;
            w.brush_marks = w.marks_of(&stroke, &pieces);
            assert_eq!(w.expands_marked_symbols(), expanded);
            assert_eq!(w.marked_symbol_room, if expanded { 0 } else { room });
            assert_eq!(w.warnings, if expanded { vec![] } else { vec![BRUSH_SYMBOLS_KNOCK_OUT] });
        }
    }

    /// Each fill and stroke of a symbol's art that is written as an object of its own counts the anchors
    /// of its path again: three fills of a path or a compound path do, and a plain stroke over one fill
    /// doesn't, unless the art is cut to a region. Without room for all of them the instance stays live.
    #[test]
    fn symbol_art_budget_counts_the_anchors_of_each_written_paint() {
        let fill = |red: f32| AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(red, 0.0, 0.0))));
        let fills = vec![fill(0.0), fill(0.5), fill(1.0)];
        let stroked = [fill(1.0), AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0))];
        // Not placed yet, as a new gradient is.
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let lines = 2 * vectorcraft_doc::live::gradient_lines(&gradient, None);
        let gradients = [AppearanceItem::Fill(FillLayer::new(gradient.clone())), AppearanceItem::Stroke(StrokeLayer::new(gradient, 1.0))];
        let square = |x: f64, items: &[AppearanceItem]| {
            let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            Node::path(NodeId(0), path, Appearance { items: items.to_vec(), ..Appearance::default() })
        };
        let children = vec![Arc::new(square(0.0, &fills)), Arc::new(square(20.0, &fills))];
        let mut compound = Node::new(NodeId(0), NodeKind::Compound { children, rule: FillRule::NonZero });
        compound.appearance.items.clone_from(&fills);
        let region = shapes::rectangle(Rect::new(-50.0, -50.0, 50.0, 50.0));
        let stroke = StrokeLayer { overprint: true, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        let cases = [
            ("three fills", square(0.0, &fills), None, 12),
            ("a compound path", compound, None, 24),
            ("a stroke over a fill", square(0.0, &stroked), None, 4),
            ("gradients on both", square(0.0, &gradients), None, 4 + lines),
            ("a cut stroke over a fill", square(0.0, &stroked), Some(region), 8),
        ];
        for (name, art, clip, needed) in cases {
            let mut doc = Document::new(100.0, 100.0);
            doc.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
            // Half of the room for anchors is for these symbols.
            for (anchors, expanded) in [(2 * needed, true), (2 * needed - 1, false)] {
                let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
                (w.max_copied_anchors, w.clip) = (anchors, clip.clone());
                w.brush_marks = w.marks_of(&stroke, &[instance("Art")]);
                assert_eq!(w.expands_marked_symbols(), expanded, "{name}, room for {anchors} anchors");
                assert_eq!(w.warnings, if expanded { vec![] } else { vec![BRUSH_SYMBOLS_KNOCK_OUT] }, "{name}");
            }
        }
    }

    /// A symbol instance whose art turns out not to fit as it is written, for its anchors, its objects or
    /// the limit on symbol art, is written live with one warning, and nothing counts as left out.
    #[test]
    fn a_marked_symbol_whose_art_does_not_fit_is_written_live() {
        type Take = fn(&mut Writer<'_>);
        let doc = pairs();
        let stroke = StrokeLayer { overprint: true, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        let whole = |_: &mut Writer<'_>| {};
        let few_anchors = |w: &mut Writer<'_>| w.copied_anchors = w.max_copied_anchors - 3;
        let few_objects = |w: &mut Writer<'_>| w.max_objects = w.objects + 1;
        let few_symbols = |w: &mut Writer<'_>| w.symbol_nodes = vectorcraft_doc::MAX_SYMBOL_NODES;
        let cases: [(&str, Take, bool); 4] =
            [("room", whole, true), ("anchors", few_anchors, false), ("objects", few_objects, false), ("symbol art", few_symbols, false)];
        for (name, take, expanded) in cases {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            assert!(w.define_symbol("Dot"), "{name}");
            let piece = instance("Dot");
            w.brush_marks = w.marks_of(&stroke, std::slice::from_ref(&piece));
            assert!(w.expands_marked_symbols(), "{name}");
            // The art around it takes the room after the stroke's symbols were counted.
            take(&mut w);
            (w.copied, w.nest, w.drawn) = (1, 1, 1);
            w.node(&piece);
            assert_eq!(w.body.matches("/SymbolInstance :").count(), usize::from(!expanded), "{name}: {}", w.body);
            assert_eq!(w.body.lines().filter(|line| *line == "1 O").count(), usize::from(expanded), "{name}: {}", w.body);
            assert_eq!((w.left_out, w.missing_anchors, w.symbols_left_out), (0, 0, 0), "{name}");
            // The art of the first try counts toward the limit on symbol art, also when it was taken out.
            assert_eq!(w.symbol_nodes, if name == "symbol art" { vectorcraft_doc::MAX_SYMBOL_NODES } else { 1 }, "{name}");
            assert_eq!(w.warnings, [if expanded { super::super::symbols::SYMBOL_ART } else { BRUSH_SYMBOLS_KNOCK_OUT }], "{name}");
        }
    }

    /// An isolated instance can't be written live, and another one can't without room for its symbol's
    /// definition: what fits of the art is written, also with room for one copy in the limit on symbol art.
    #[test]
    fn a_marked_symbol_that_can_not_be_live_keeps_the_art_that_fit() {
        let mut doc = pairs();
        let dot = doc.symbols[0].art.clone();
        let art = Node::group(NodeId(0), vec![dot.clone(), dot]);
        let nodes = art.count() as u64;
        doc.symbols.push(Symbol { dynamic: false, name: "Two".into(), art: Arc::new(art) });
        for isolate in [true, false] {
            let mut piece = instance("Two");
            piece.isolate = isolate;
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.brush_marks = BrushMarks { overprint: true, live_symbols: false };
            (w.copied, w.nest, w.drawn) = (1, 1, 1);
            // Room for the instance's group, the group of the art and one of its two squares.
            (w.max_objects, w.symbol_nodes) = (3, vectorcraft_doc::MAX_SYMBOL_NODES - nodes);
            w.node(&piece);
            assert_eq!(w.body.lines().filter(|line| *line == "1 O").count(), 1, "isolated {isolate}: {}", w.body);
            assert_eq!((w.left_out - w.replaced, w.symbols_left_out), (1, 0), "isolated {isolate}");
            assert_eq!(w.brush_marks.live_symbols, !isolate);
        }
    }

    /// A symbol whose art holds an isolated instance too deep to be written is written live. Where it can't
    /// be, the rest of its art stays, with a warning.
    #[test]
    fn a_marked_symbol_with_art_nested_too_deep_is_written_live() {
        let mut doc = pairs();
        let mut inner = instance("Dot");
        inner.isolate = true;
        let art = Node::group(NodeId(0), vec![doc.symbols[0].art.clone(), Arc::new(inner)]);
        doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(art) });
        for isolate in [false, true] {
            let mut piece = instance("Outer");
            piece.isolate = isolate;
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.brush_marks = BrushMarks { overprint: true, live_symbols: false };
            (w.copied, w.nest, w.drawn) = (1, MAX_NEST - 1, 1);
            w.node(&piece);
            assert_eq!(w.body.matches("/SymbolInstance :").count(), usize::from(!isolate), "isolated {isolate}: {}", w.body);
            assert_eq!(w.body.lines().filter(|line| *line == "1 O").count(), usize::from(isolate), "isolated {isolate}: {}", w.body);
            assert_eq!(w.symbols_left_out, usize::from(isolate), "isolated {isolate}");
            let warned = |warning: &str| w.warnings.iter().any(|x| x == warning);
            let told = (warned(super::super::DEEP_ART), warned(BRUSH_SYMBOLS_KNOCK_OUT));
            assert_eq!(told, (isolate, !isolate), "isolated {isolate}: {:?}", w.warnings);
        }
    }

    /// An instance in overprinting brush art that is nested too deep to be written as its art stays live,
    /// with a warning.
    #[test]
    fn symbols_nested_too_deep_in_overprinting_brush_art_stay_live() {
        let doc = pairs();
        for (nest, expanded) in [(MAX_NEST - 1, true), (MAX_NEST, false)] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            (w.nest, w.brush_marks.overprint) = (nest, true);
            assert_eq!(w.expands_marked_symbols(), expanded, "nested {nest} deep");
            assert_eq!(w.warnings, if expanded { vec![] } else { vec![BRUSH_SYMBOLS_KNOCK_OUT] });
        }
    }

    /// A gradient mesh in overprinting brush art is written with a warning, as it knocks out.
    #[test]
    fn a_mesh_in_overprinting_brush_art_is_written_with_a_warning() {
        let doc = pairs();
        let points = (0..4).map(|i| {
            let at = Point::new(f64::from(i % 2) * 20.0, f64::from(i / 2) * 30.0);
            MeshPoint::new(at, Color::rgb(1.0, 0.0, 0.0), 1.0, [Vec2::ZERO; 4])
        });
        let mesh = Node::new(NodeId(0), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points: points.collect() }));
        for overprint in [true, false] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.brush_marks.overprint = overprint;
            w.node(&mesh);
            assert_eq!(w.warnings, if overprint { vec![BRUSH_ART_KNOCKS_OUT] } else { vec![] });
        }
    }

    /// In overprinting brush art, fills in Normal mode overprint. A fill in another mode and a freeform
    /// gradient, which is written as a mesh, stay as they are.
    #[test]
    fn fills_in_normal_mode_take_the_overprint_of_their_brush_stroke() {
        let doc = pairs();
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let normal = FillLayer::new(Paint::solid(Color::BLACK));
        let multiplied = FillLayer { blend: BlendMode::Multiply, ..normal.clone() };
        let gradient = Gradient { kind: GradientKind::Freeform, ..Gradient::default() };
        let freeform = FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
        for overprint in [true, false] {
            w.brush_marks = BrushMarks { overprint, live_symbols: false };
            let marked = [&normal, &multiplied, &freeform].map(|f| w.with_brush_mark(AppearanceItem::Fill(f.clone())).overprint());
            assert_eq!(marked, [overprint, false, false]);
        }
    }

    /// A freeform fill written as a flat color takes the brush stroke's overprint.
    #[test]
    fn a_freeform_fill_written_as_its_average_color_takes_the_brush_mark() {
        let doc = pairs();
        let path = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 60.0));
        let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
        gradient.set_freeform(Freeform {
            points: vec![FreeformPoint::new((30.0, 30.0).into(), Color::BLACK), FreeformPoint::new((70.0, 50.0).into(), Color::BLACK)],
            ..Default::default()
        });
        let fill = FillLayer::new(Paint::Gradient(Box::new(gradient)));
        for (overprint, expected) in [(true, "1 O"), (false, "0 O")] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.freeform_patches = 0;
            w.brush_marks.overprint = overprint;
            w.fill_object(&path, FillRule::NonZero, &fill, Xy::OPAQUE);
            let marks: Vec<_> = w.body.lines().filter(|line| line.ends_with(" O")).collect();
            assert_eq!(marks, [expected]);
        }
    }
}
