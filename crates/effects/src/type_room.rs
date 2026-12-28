//! The room a Rasterize image needs for type that it draws on whole pixels of its own
//! ([`Rasterize::hinted`]). Each letter moves by up to half a pixel there
//! ([`vectorcraft_text::TextLayout::snap_to_pixels`]), so a letter at the edge of the art can pass
//! the edge of an image that is sized from the art before the move.

use std::cell::LazyCell;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, Rect, Shape};
use vectorcraft_doc::depth::MAX_DEPTH;
use vectorcraft_doc::symbol_overrides::instance_art;
use vectorcraft_doc::{Appearance, AppearanceItem, MAX_SYMBOL_NODES, Node, NodeKind, SymbolBoxes, TextObject, charge_symbol_art};
use vectorcraft_text::{FontDb, PositionedGlyph};

use crate::raster::drawn_rasterize;
use crate::{RASTERIZE, RasterFx, Rasterize, item_effects_in, outer_effects, paints, raster_effects_of};

/// How many times the letters are placed on an image that grew to hold them. A row or a column more
/// leaves their places as they are, except where rounding decides a tie the other way.
const PASSES: usize = 3;

/// Takes the box of what a moved letter paints.
type AddLetter<'a> = &'a mut dyn FnMut(Rect);

/// Is the type in `n` (`n` itself, or a member of a group or layer) drawn as live type? Effects that
/// reshape it, and perspective, draw outlines, and a Rasterize effect draws it on the pixels of an
/// image of its own.
pub fn draws_type_live(n: &Node) -> bool {
    !outlines_type(n) && !rasterizes(n)
}

/// Do effects that reshape the type in `n`, or perspective, draw it as outlines?
pub fn outlines_type(n: &Node) -> bool {
    crate::has_geometry(&n.appearance.effects)
        || crate::has_item_geometry(n)
        || crate::has_pathfinder(n)
        || crate::has_revolve(n)
        || crate::has_solid(n)
        || crate::addons::halftone::has_halftone(n)
        || n.is_compound_shape()
        || n.projection().is_some()
}

/// Has `n` a visible Rasterize effect of its own?
fn rasterizes(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && e.id == RASTERIZE)
}

/// Can the image of `n`'s own Rasterize effect move the letters in it to whole pixels
/// ([`with_letters_room`])?
pub fn fits_letters(n: &Node) -> bool {
    type_image(n).is_some()
}

/// The raster effects of `n` before its first Rasterize that is drawn, and that Rasterize, when its
/// image draws the type in `n` on whole pixels.
fn type_image(n: &Node) -> Option<(Vec<RasterFx>, Rasterize)> {
    if !rasterizes(n) || !matches!(n.kind, NodeKind::Text(_) | NodeKind::Group { .. } | NodeKind::Layer { .. }) || outlines_type(n) {
        return None;
    }
    let mut before = vec![];
    for fx in drawn_rasterize(&raster_effects_of(outer_effects(n), n.id.0)).iter() {
        match fx {
            RasterFx::Rasterize(r) => return (r.anti_alias && r.hinted).then_some((before, *r)),
            fx => before.push(fx.clone()),
        }
    }
    None
}

/// `b`, what the raster effects of `n` start from, for the image of its Rasterize effect: with one
/// pixel of that image more on each side where a letter in `n`, or its stroke, passes the edge of
/// the image once it is on whole pixels. The other sides stay, so the image keeps its pixel grid. An
/// image that holds the letters as drawn, or that does not move them, takes `b` as it is. Members that
/// `left_out` holds are not drawn, so they need no room.
pub fn with_letters_room(symbols: &SymbolBoxes, n: &Node, b: Rect, left_out: &dyn Fn(&Node) -> bool) -> Rect {
    let Some((before, r)) = type_image(n) else { return b };
    grown(symbols, (before.as_slice(), &r), b, &|view, add| MovedLetters::new(symbols, view, left_out).each(n, add))
}

/// `b`, the box of `nodes`, for the one image that Rasterize `r` makes of them all for output, without
/// their template layers, with room for their letters as [`with_letters_room`] gives it. With `clip`,
/// the image shows only the art in that box, and letters outside it need no room.
pub fn with_letters_room_of(symbols: &SymbolBoxes, nodes: &[Node], r: &Rasterize, b: Rect, clip: Option<Rect>) -> Rect {
    if !(r.anti_alias && r.hinted) {
        return b;
    }
    let left_out = |n: &Node| n.hidden_by_view(true, true);
    let shows = |letter: Rect| clip.is_none_or(|c| letter.x0 < c.x1 && c.x0 < letter.x1 && letter.y0 < c.y1 && c.y0 < letter.y1);
    grown(symbols, (&[], r), b, &|view, add| {
        let mut letters = MovedLetters::new(symbols, view, &left_out);
        let mut add_shown = |letter: Rect| {
            if shows(letter) {
                add(letter);
            }
        };
        nodes.iter().for_each(|n| letters.member(n, &mut add_shown));
    })
}

/// The most that [`with_letters_room`] adds to a side of the image of the Rasterize effects in `fx`,
/// at the raster effects resolution `ppi`, without looking for type: a pixel of the image that draws
/// type on whole pixels, 0 when none does.
pub fn most_letters_room(fx: &[RasterFx], ppi: f64) -> f64 {
    let first = drawn_rasterize(fx).iter().find_map(|fx| match fx {
        RasterFx::Rasterize(r) => Some(*r),
        _ => None,
    });
    first.filter(|r| r.anti_alias && r.hinted).map_or(0.0, |r| r.cell(72.0 / ppi))
}

/// `b` with room for the boxes that `letters` gives for the grid of an image of Rasterize `r`, which
/// is made over `b` as far as the effects `before` spread it.
fn grown(symbols: &SymbolBoxes, (before, r): (&[RasterFx], &Rasterize), b: Rect, letters: &dyn Fn(Affine, AddLetter<'_>)) -> Rect {
    let line = 72.0 / symbols.document().raster_ppi();
    let cell = r.cell(line);
    // A letter moves by half a pixel at most: one farther past the edge is not in `b`.
    let passes = |past: f64| past > 1e-6 && past < cell;
    let mut out = b;
    for _ in 0..PASSES {
        let area = spread(symbols, before, out);
        let image = r.image(area, line);
        // The part of the image where a letter still leaves room for what `before` paints around it.
        let (x0, y0) = (image.x0 + out.x0 - area.x0, image.y0 + out.y0 - area.y0);
        let (x1, y1) = (image.x1 + out.x1 - area.x1, image.y1 + out.y1 - area.y1);
        let mut next = out;
        letters(r.to_pixels(image, line), &mut |letter| {
            if passes(x0 - letter.x0) {
                next.x0 = out.x0 - cell;
            }
            if passes(y0 - letter.y0) {
                next.y0 = out.y0 - cell;
            }
            if passes(letter.x1 - x1) {
                next.x1 = out.x1 + cell;
            }
            if passes(letter.y1 - y1) {
                next.y1 = out.y1 + cell;
            }
        });
        if next == out {
            break;
        }
        out = next;
    }
    out
}

/// `b` as far as the raster effects `fx` spread it, one after the other.
fn spread(symbols: &SymbolBoxes, fx: &[RasterFx], b: Rect) -> Rect {
    let ppi = symbols.document().raster_ppi();
    fx.iter().fold(b, |b, fx| fx.at_document_ppi(ppi).spread(b, 72.0 / ppi))
}

/// Finds the letters that a drawing through `view` moves to whole pixels.
struct MovedLetters<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    view: Affine,
    /// Does the drawing leave out this object?
    left_out: &'a dyn Fn(&Node) -> bool,
    /// The symbols whose art is looked at, each inside the one before it.
    inside: Vec<&'d str>,
    /// How many objects of symbol art have been placed ([`charge_symbol_art`]).
    placed: u64,
}

impl<'a, 'd> MovedLetters<'a, 'd> {
    fn new(symbols: &'a SymbolBoxes<'d>, view: Affine, left_out: &'a dyn Fn(&Node) -> bool) -> Self {
        Self { symbols, view, left_out, inside: vec![], placed: 0 }
    }

    /// Calls `add` with the box of what each moved letter in `n` paints, with the raster effects of the
    /// members of `n`. Of a clip group, only the clipping path counts, since the group shows nothing
    /// outside it.
    fn each(&mut self, n: &Node, add: &mut dyn FnMut(Rect)) {
        match &n.kind {
            NodeKind::Text(t) => moved_letters(self.symbols, n, t, self.view, add),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                let clips = matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. });
                // The clipping path can lie between the members it clips.
                let (at, shown) = if clips { (vectorcraft_doc::clipping_path_in(children).unwrap_or(0), 1) } else { (0, usize::MAX) };
                for c in children.iter().skip(at).take(shown).filter(|c| clips || c.visible) {
                    self.member(c, add);
                }
            }
            NodeKind::SymbolInstance { symbol, xf } => self.instance(n, symbol, *xf, add),
            _ => {}
        }
    }

    /// [`Self::each`] of `c`, an object in the art, with its own raster effects.
    fn member(&mut self, c: &Node, add: &mut dyn FnMut(Rect)) {
        if draws_type_live(c) && !(self.left_out)(c) {
            let (symbols, fx) = (self.symbols, raster_effects_of(outer_effects(c), c.id.0));
            self.each(c, &mut |letter| add(spread(symbols, &fx, letter)));
        }
    }

    /// [`Self::each`] of `n`, an instance of symbol `name` placed by `xf`: of the art it draws. An
    /// instance with effects of its own draws its type as outlines ([`crate::outline_art`]).
    fn instance(&mut self, n: &Node, name: &str, xf: Affine, add: &mut dyn FnMut(Rect)) {
        if n.appearance.effects.iter().any(|e| e.visible) {
            return;
        }
        let Some(symbol) = self.symbols.symbol(name) else { return };
        // With no room left, the art is not even copied to be counted.
        if self.placed >= MAX_SYMBOL_NODES || self.inside.len() >= MAX_DEPTH || self.inside.contains(&symbol.name.as_str()) {
            return;
        }
        let mut holds_type = false;
        symbol.art.walk(&mut |c| holds_type |= matches!(c.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. }));
        if !holds_type {
            return;
        }
        let doc = self.symbols.document();
        // The art with the changes of `n` to it, copied only when it is cut or placed.
        let own = LazyCell::new(|| instance_art(&symbol.art, n));
        // Through 9-slice guides an object can become many, so those are counted before any is made. A
        // fill or stroke that `n` changes can change how many.
        let sliced = self.symbols.slice_map(name, xf);
        let most = sliced.map_or_else(|| symbol.art.count() as u64, |map| map.most_placed_with(&own, self.symbols));
        let placed = charge_symbol_art(&mut self.placed, most, || {
            let art = doc.place_symbol_art(name, &own, xf);
            let count = art.as_ref().map_or(0, |art| art.count() as u64);
            (art, count)
        });
        if let Some(art) = placed.flatten() {
            self.inside.push(symbol.name.as_str());
            self.member(&art, add);
            self.inside.pop();
        }
    }
}

/// [`MovedLetters::each`] of type `n`, which is `t`, in a drawing through `view`.
fn moved_letters(symbols: &SymbolBoxes, n: &Node, t: &TextObject, view: Affine, add: &mut dyn FnMut(Rect)) {
    let doc = symbols.document();
    let t = doc.inline_resolved(t);
    let t = &*t;
    let db = FontDb::global();
    let laid = vectorcraft_text::shared_layout(t).unwrap_or_else(|| Arc::new(vectorcraft_text::layout(db, t)));
    let mut moved = Arc::clone(&laid);
    if !Arc::make_mut(&mut moved).snap_to_pixels(view * t.xf) {
        return;
    }
    // Each run's own paint, drawn in the space of the type, and the fills and strokes of the object,
    // drawn around the placed outlines, each with its raster effects.
    let runs: Vec<Appearance> = t.runs.iter().map(|r| r.style.appearance()).collect();
    let rows: Vec<(Appearance, Vec<RasterFx>)> = n.appearance.items.iter().filter(|i| paints(i)).map(|i| row(n, i)).collect();
    let mut outlined = |run: usize, outline: &BezPath| {
        let b = outline.bounding_box();
        add(t.xf.transform_rect_bbox(runs.get(run).map_or(b, |run| run.stroked_bounds(b, || outline.clone()))));
        if rows.is_empty() {
            return;
        }
        let placed = t.xf * outline;
        let b = placed.bounding_box();
        for (paint, fx) in &rows {
            add(spread(symbols, fx, paint.stroked_bounds(b, || placed.clone())));
        }
    };
    let changed = |(before, after): &(&PositionedGlyph, &PositionedGlyph)| before.origin != after.origin;
    for (_, g) in laid.glyphs.iter().zip(&moved.glyphs).filter(changed).filter(|(_, g)| !g.outline.elements().is_empty()) {
        outlined(g.run, &g.outline);
    }
    for (run, bar) in vectorcraft_text::decorations(&moved, db, t) {
        outlined(run, &bar);
    }
    // Images and color art of glyphs, and inline graphics.
    for (_, g) in laid.glyphs.iter().zip(&moved.glyphs).filter(changed) {
        vectorcraft_text::glyph_art_ink(g).for_each(|ink| add(t.xf.transform_rect_bbox(ink)));
    }
    for (_, inline) in laid.inlines.iter().zip(&moved.inlines).filter(|(before, after)| before.xf != after.xf) {
        let Some(art) = t.runs.get(inline.run).and_then(|r| r.inline.as_ref()) else { continue };
        let placement = doc.inline_placement(&art.symbol, t.xf * inline.xf);
        if let Some(b) = doc.inline_instance(n.id, &art.symbol, placement).visual_bounds_with(symbols) {
            add(b);
        }
    }
}

/// Fill or stroke `item` of `n` as an appearance of its own, and its raster effects.
fn row(n: &Node, item: &AppearanceItem) -> (Appearance, Vec<RasterFx>) {
    let fx = raster_effects_of(&item_effects_in(&n.appearance.effects, item.effects(), n.id.0), n.id.0);
    (Appearance { items: vec![item.clone()], ..Default::default() }, fx)
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{CharStyle, Document, NodeId, Symbol, SymbolOverride};

    use super::*;

    /// The art of an instance that 9-slice guides cut is placed only where there is room for all the
    /// pieces it can become, as where it is drawn, not for its own objects alone.
    #[test]
    fn sliced_symbol_art_is_placed_only_with_room_for_its_pieces() {
        let mut d = Document::new(400.0, 400.0);
        let t = TextObject::point(craft_geom::Point::new(40.0, 100.0), "Hello", CharStyle::default());
        let text = Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(t))));
        d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(Node::group(NodeId(3), vec![text])) });
        d.set_symbol_nine_slice("Type", Some(Default::default()));
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Type".into(), xf });
        let symbols = d.symbol_boxes();
        let most = symbols.slice_map("Type", xf).unwrap().most_placed_with(&d.symbols[0].art, &symbols);
        for (room, placed) in [(most, true), (most - 1, false)] {
            let mut letters = MovedLetters::new(&symbols, Affine::IDENTITY, &|_| false);
            let used = MAX_SYMBOL_NODES - room;
            letters.placed = used;
            letters.each(&instance, &mut |_| {});
            assert_eq!(letters.placed > used, placed, "with room for {room} objects of {most}");
        }
    }

    /// The pieces are counted in the art with the instance's own paints on it: a gradient fill is drawn
    /// in a clip group for each cell, and the solid fill that an instance puts in its place is cut whole.
    #[test]
    fn sliced_symbol_art_is_counted_with_the_paints_of_the_instance() {
        use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
        let mut d = Document::new(400.0, 400.0);
        let gradient = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))), Paint::None, 0.0);
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0));
        let square = Arc::new(Node::path(NodeId(2), square, gradient));
        // In the middle cell.
        let t = TextObject::point(craft_geom::Point::new(140.0, 155.0), "Hi", CharStyle::default());
        let text = Arc::new(Node::new(NodeId(3), NodeKind::Text(Box::new(t))));
        d.symbols.push(Symbol { dynamic: true, name: "Card".into(), art: Arc::new(Node::group(NodeId(4), vec![square, text])) });
        d.set_symbol_nine_slice("Card", Some(Default::default()));
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let mut instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Card".into(), xf });
        let solid = SymbolOverride { path: vec![0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() };
        instance.extras_mut().symbol_overrides.push(solid);
        let symbols = d.symbol_boxes();
        let map = symbols.slice_map("Card", xf).unwrap();
        let stored = map.most_placed_with(&d.symbols[0].art, &symbols);
        // The group, the square and the type.
        let most = 3;
        assert!(stored > most, "the gradient square is drawn in {stored} pieces");
        for (room, placed) in [(most, most), (most - 1, 0)] {
            let mut letters = MovedLetters::new(&symbols, Affine::IDENTITY, &|_| false);
            let used = MAX_SYMBOL_NODES - room;
            letters.placed = used;
            letters.each(&instance, &mut |_| {});
            assert_eq!(letters.placed - used, placed, "with room for {room} objects of {most}");
        }
    }
}
