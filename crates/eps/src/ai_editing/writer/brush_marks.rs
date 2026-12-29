//! The overprint of the art that the brush of an overprinting stroke draws.
//!
//! The canvas overprints that art with its stroke. Such a stroke isn't written with its brush
//! ([`Writer::brush_filter`]), so the file has only what each object of the art says, and the objects are
//! written with the overprint. The paint of a symbol's art is in the symbol's definition, which other
//! instances share: an instance in such art is written as its art.

use vectorcraft_color::{BlendMode, GradientKind, Paint};
use vectorcraft_doc::{AppearanceItem, Document, FillLayer, Node, NodeKind, PatternDef, StrokeLayer, tile_overprint};

use super::copies::anchors_held;
use super::{MAX_NEST, Writer};

/// The most objects that the symbols in the art of overprinting brush strokes are written as in one
/// file. The instances of strokes past it stay live, and knock out.
pub(super) const MAX_MARKED_SYMBOL_OBJECTS: usize = 20_000;

pub(in crate::ai_editing) const BRUSH_SYMBOLS_KNOCK_OUT: &str = "symbols in the brush art of some overprinting strokes knock out what is below them in the editing data for other apps: written as their art they would be too many objects or anchors, or nested too deep";

pub(in crate::ai_editing) const BRUSH_MESHES_KNOCK_OUT: &str = "gradient meshes and freeform gradients in the brush art of overprinting strokes knock out what is below them in the editing data for other apps, which has no overprint for them";

pub(in crate::ai_editing) const TILES_KNOCK_OUT: &str = "some objects in overprinting pattern tiles knock out in the editing data for other apps, including objects over another color, images, live art and art that can blend with what is below the fill. Overprint settings are kept for the art of tiles of more than 512 fills, strokes and runs of type";

/// How the art being written follows the overprinting brush stroke it is in.
#[derive(Clone, Copy, Default)]
pub(super) struct BrushMarks {
    /// The art is that of such a stroke's brush: its fills and strokes in Normal mode overprint.
    overprint: bool,
    /// Its symbol instances stay live, as their art has no room ([`MAX_MARKED_SYMBOL_OBJECTS`]).
    live_symbols: bool,
}

/// Takes the objects that the symbol instances in `n` are written as, and the anchors they hold
/// ([`anchors_held`]), off `left`, those of the symbols in their art included, up to [`MAX_NEST`] inside
/// one another. False when they are more than that.
fn take_symbol_art(doc: &Document, n: &Node, nest: u32, left: &mut (usize, usize)) -> bool {
    if nest >= MAX_NEST {
        return true;
    }
    let mut placed: Vec<&str> = vec![];
    n.walk(&mut |m| {
        if let NodeKind::SymbolInstance { symbol, .. } = &m.kind {
            placed.push(symbol);
        }
    });
    placed.into_iter().all(|name| {
        let Some(symbol) = doc.symbols.iter().find(|s| s.name == name) else { return true };
        // The objects first: they bound the art whose anchors are counted.
        let Some(objects) = left.0.checked_sub(symbol.art.count()) else { return false };
        let Some(anchors) = left.1.checked_sub(anchors_held(&symbol.art)) else { return false };
        *left = (objects, anchors);
        take_symbol_art(doc, &symbol.art, nest + 1, left)
    })
}

impl Writer<'_> {
    /// How the art `pieces` that the brush of `st` draws is written: overprinting where `st` does, in
    /// Normal mode.
    pub(super) fn marks_of(&mut self, st: &StrokeLayer, pieces: &[Node]) -> BrushMarks {
        if !st.overprint || st.blend != BlendMode::Normal {
            return BrushMarks::default();
        }
        // Node and anchor budgets together bound the objects written, since each subpath needs an anchor.
        let object_room = self.object_room();
        let room = self.marked_symbol_room.min(object_room / 2);
        let mut left = (room, self.copied_anchor_room().min(self.made_room()).min(object_room) / 2);
        let live_symbols = !pieces.iter().all(|piece| take_symbol_art(self.symbol_doc, piece, self.nest, &mut left));
        if !live_symbols {
            self.marked_symbol_room -= room - left.0;
        } else {
            self.warn(BRUSH_SYMBOLS_KNOCK_OUT);
        }
        BrushMarks { overprint: true, live_symbols }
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

    /// Warn when the gradient mesh written now is in the art of an overprinting brush stroke.
    pub(super) fn warn_unmarked_mesh(&mut self) {
        if self.brush_marks.overprint {
            self.warn(BRUSH_MESHES_KNOCK_OUT);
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

    use craft_geom::{Affine, FillRule, Point, Rect, Vec2, shapes};
    use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientPaint};
    use vectorcraft_doc::live::{GradientMesh, MeshPoint};
    use vectorcraft_doc::{Appearance, NodeId, Symbol};

    use super::super::Xy;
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
            assert_eq!(w.warnings, if overprint { vec![BRUSH_MESHES_KNOCK_OUT] } else { vec![] });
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
