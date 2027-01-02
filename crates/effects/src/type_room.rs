//! The room a Rasterize image needs for type that it draws on whole pixels of its own
//! ([`Rasterize::hinted`]). Each letter moves by up to half a pixel there
//! ([`vectorcraft_text::TextLayout::snap_to_pixels`]), so a letter at the edge of the art can pass
//! the edge of an image that is sized from the art before the move.

use std::cell::{Cell, LazyCell};
use std::sync::Arc;

use craft_geom::{Affine, BezPath, Rect, Shape};
use vectorcraft_doc::depth::MAX_DEPTH;
use vectorcraft_doc::live::{generation_refusals, shows_hidden_members, undoing_failed_work, without_second_charge};
use vectorcraft_doc::symbol_overrides::instance_art;
use vectorcraft_doc::{Appearance, AppearanceItem, MAX_INLINE_DEPTH, MAX_SYMBOL_NODES, Node, NodeKind, SymbolBoxes, TextObject, charge_symbol_art};
use vectorcraft_text::{FontDb, PositionedGlyph, TextLayout};

use crate::raster::drawn_rasterize;
use crate::{RASTERIZE, RasterFx, Rasterize, item_effects_in, outer_effects, paints, raster_effects_of};

/// How many times the letters are placed on an image that grew to hold them. A row or a column more
/// leaves their places as they are, except where rounding decides a tie the other way.
const PASSES: u32 = 3;

/// Takes the box of what a moved letter paints and the number of inline placements around it.
type AddLetter<'a> = &'a mut dyn FnMut(Rect, u32);

/// Is the type in `n` (`n` itself, or a member of the art around it) drawn as live type? Effects that
/// reshape it, and perspective, draw outlines, and a Rasterize effect draws it on the pixels of an
/// image of its own.
pub fn draws_type_live(n: &Node) -> bool {
    !outlines_type(n) && !rasterizes(n)
}

/// Does a Vector Bevel effect of `n` draw the type in it as facets made from its outlines
/// ([`crate::vector_bevel_art`])? Not in a group or layer that shows a clipping path of type, which the
/// effect leaves as it is.
fn bevels_type(n: &Node) -> bool {
    /// Is `n`, or an object in it that is visible or that the steps of a blend can show, a clip group or
    /// clipping layer that type clips? `in_blend` is as for [`shows_hidden_members`].
    fn clips_by_type(n: &Node, in_blend: bool) -> bool {
        let in_blend = shows_hidden_members(n, in_blend);
        n.clipping_path().is_some_and(|path| may_draw_type(path))
            || n.children().is_some_and(|members| members.iter().any(|c| (c.visible || in_blend) && clips_by_type(c, in_blend)))
    }
    crate::has_vector_bevel(n) && !clips_by_type(n, false)
}

/// Do effects that reshape the type in `n`, or perspective, draw it as outlines?
pub fn outlines_type(n: &Node) -> bool {
    crate::has_geometry(&n.appearance.effects)
        || bevels_type(n)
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

/// `b`, what the raster effects of `n` start from, for the image of its Rasterize effect: grown in
/// whole pixels where a letter in `n`, or its stroke, passes the edge of the image once it is on
/// whole pixels. The image keeps its pixel grid. An image that holds the letters as drawn, or that
/// does not move them, takes `b` as it is. Members that `left_out` holds need no room.
pub fn with_letters_room(symbols: &SymbolBoxes, n: &Node, b: Rect, left_out: &dyn Fn(&Node) -> bool) -> Rect {
    let Some((before, r)) = type_image(n) else { return b };
    let (placed, copied) = (Cell::new(0), Cell::new(0));
    let mut live = FindType::new(Drawing { symbols, left_out, placed: &placed, copied: &copied });
    live.each(n);
    grown((before.as_slice(), &r), b, &live, &|_| true)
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
    let (placed, copied) = (Cell::new(0), Cell::new(0));
    let mut live = FindType::new(Drawing { symbols, left_out: &left_out, placed: &placed, copied: &copied });
    nodes.iter().for_each(|n| live.member(n));
    grown((&[], r), b, &live, &shows)
}

/// The most that [`with_letters_room`] adds to a side of the image of the Rasterize effects in `fx`,
/// at the raster effects resolution `ppi`, without looking for type: one pixel for each pass that
/// can grow the image, or zero when no image draws type on whole pixels.
pub fn most_letters_room(fx: &[RasterFx], ppi: f64) -> f64 {
    let first = drawn_rasterize(fx).iter().find_map(|fx| match fx {
        RasterFx::Rasterize(r) => Some(*r),
        _ => None,
    });
    first.filter(|r| r.anti_alias && r.hinted).map_or(0.0, |r| f64::from(PASSES) * r.cell(72.0 / ppi))
}

/// `b` with room for the letters of `live`, those whose box `shows`, on the grid of an image of
/// Rasterize `r`, which is made over `b` as far as the effects `before` spread it.
fn grown((before, r): (&[RasterFx], &Rasterize), b: Rect, live: &FindType, shows: &dyn Fn(Rect) -> bool) -> Rect {
    if live.found.is_empty() {
        return b;
    }
    let symbols = live.drawing.symbols;
    let line = 72.0 / symbols.document().raster_ppi();
    let cell = r.cell(line);
    let mut out = b;
    // Each pass places the same inline symbols again, with the same room for their objects.
    let (placed, copied) = (live.drawing.placed.get(), live.drawing.copied.get());
    for _ in 0..PASSES {
        live.drawing.placed.set(placed);
        live.drawing.copied.set(copied);
        let area = spread(symbols, before, out);
        let image = r.image(area, line);
        // The part of the image where a letter still leaves room for what `before` paints around it.
        let (x0, y0) = (image.x0 + out.x0 - area.x0, image.y0 + out.y0 - area.y0);
        let (x1, y1) = (image.x1 + out.x1 - area.x1, image.y1 + out.y1 - area.y1);
        let mut next = out;
        live.moved(r.to_pixels(image, line), &mut |letter, inline_depth| {
            if !shows(letter) {
                return;
            }
            // Each inline placement can snap in addition to the letter itself.
            let reach = cell * (1.0 + f64::from(inline_depth));
            let passes = |past: f64| past > 1e-6 && past < reach;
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

/// The drawing whose letters are measured.
#[derive(Clone, Copy)]
struct Drawing<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    /// Does the drawing leave out this object?
    left_out: &'a dyn Fn(&Node) -> bool,
    /// How many objects of symbol art have been made ([`charge_symbol_art`]).
    placed: &'a Cell<u64>,
    /// How many objects of the copies that live objects draw have been made. They have a limit of their own, which
    /// a live object whose copies do not fit uses up.
    copied: &'a Cell<u64>,
}

/// A type object that a drawing draws live.
struct LiveType<'d> {
    node: Node,
    /// The raster effects of the objects around it and its own, the innermost first.
    around: Vec<RasterFx>,
    /// The symbols whose art it is in, each inside the one before it.
    inside: Vec<&'d str>,
    /// How many inline graphics it is in, each inside the one before it.
    inlines: u32,
}

/// Finds the type that a drawing draws live. The same type is then measured on more than one pixel grid
/// ([`Self::moved`]).
struct FindType<'a, 'd> {
    drawing: Drawing<'a, 'd>,
    /// The raster effects of the objects looked into, each inside the one before it.
    around: Vec<Vec<RasterFx>>,
    /// The symbols whose art is looked at, each inside the one before it.
    inside: Vec<&'d str>,
    /// How many inline graphics the art looked at is in, each inside the one before it.
    inlines: u32,
    found: Vec<LiveType<'d>>,
}

impl<'a, 'd> FindType<'a, 'd> {
    fn new(drawing: Drawing<'a, 'd>) -> Self {
        Self { drawing, around: vec![], inside: vec![], inlines: 0, found: vec![] }
    }

    /// Calls `add` with the box of what each letter paints that a drawing through `view` moves to whole
    /// pixels, with the raster effects and the depth of the inline placements around it.
    fn moved(&self, view: Affine, add: AddLetter<'_>) {
        let symbols = self.drawing.symbols;
        for live in &self.found {
            moved_letters(self.drawing, live, view, &mut |letter, depth| add(spread(symbols, &live.around, letter), depth));
        }
    }

    /// Finds the type in `n`, without the raster effects of `n` itself. Of a clip group, only the
    /// clipping path counts, since the group shows nothing outside it.
    fn each(&mut self, n: &Node) {
        match &n.kind {
            NodeKind::Text(_) => {
                let around = self.around.iter().rev().flatten().cloned().collect();
                self.found.push(LiveType { node: n.clone(), around, inside: self.inside.clone(), inlines: self.inlines });
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                let clips = matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. });
                // The clipping path can lie between the members it clips.
                let (at, shown) = if clips { (vectorcraft_doc::clipping_path_in(children).unwrap_or(0), 1) } else { (0, usize::MAX) };
                for c in children.iter().skip(at).take(shown).filter(|c| clips || c.visible) {
                    self.member(c);
                }
            }
            NodeKind::SymbolInstance { symbol, xf } => self.instance(n, symbol, *xf),
            NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => self.copies(n),
            _ => {}
        }
    }

    /// [`Self::each`] of `c`, an object in the art, with its own raster effects.
    fn member(&mut self, c: &Node) {
        if draws_type_live(c) && !(self.drawing.left_out)(c) {
            self.around.push(raster_effects_of(outer_effects(c), c.id.0));
            self.each(c);
            self.around.pop();
        }
    }

    /// [`Self::each`] of `n`, an instance of symbol `name` placed by `xf`: of the art it draws. An
    /// instance with effects of its own draws its type as outlines ([`crate::outline_art`]).
    fn instance(&mut self, n: &Node, name: &str, xf: Affine) {
        if has_visible_effects(n) {
            return;
        }
        let symbols = self.drawing.symbols;
        let Some(symbol) = symbols.symbol(name) else { return };
        // With no room left, the art is not even copied to be counted.
        if self.drawing.placed.get() >= MAX_SYMBOL_NODES || self.inside.len() >= MAX_DEPTH || self.inside.contains(&symbol.name.as_str()) {
            return;
        }
        if !may_draw_type(&symbol.art) {
            return;
        }
        let doc = symbols.document();
        // The art with the changes of `n` to it, copied only when it is cut or placed.
        let own = LazyCell::new(|| instance_art(&symbol.art, n));
        // Through 9-slice guides an object can become many, so those are counted before any is made. A
        // fill or stroke that `n` changes can change how many.
        let sliced = symbols.slice_map(name, xf);
        let most = sliced.map_or_else(|| symbol.art.count() as u64, |map| map.most_placed_with(&own, symbols));
        let art = charged(self.drawing.placed, most, |_| {
            let art = doc.place_symbol_art(name, &own, xf);
            let count = art.as_ref().map_or(0, |art| art.count() as u64);
            (art, count)
        });
        if let Some(art) = art.flatten() {
            self.inside.push(symbol.name.as_str());
            self.member(&art);
            self.inside.pop();
        }
    }

    /// [`Self::each`] of blend, repeat or intertwine `n`: of the objects it draws. One with effects of
    /// its own draws its type as outlines ([`crate::outline_art`]). Nothing is found in objects past the
    /// limits of a drawing, which leaves some of them out.
    fn copies(&mut self, n: &Node) {
        if has_visible_effects(n) || !may_draw_type(n) {
            return;
        }
        let doc = self.drawing.symbols.document();
        let copies = charged(self.drawing.copied, 1, |remaining| {
            let mut left = remaining as usize;
            // Measuring copies keeps the enclosing evaluation's budget and refusals intact.
            let copies = undoing_failed_work(|| {
                let refusals = generation_refusals();
                let copies = without_second_charge(refusals, || crate::live::expand_live_charged(Some(doc), n, &mut left));
                Err::<(), _>(copies.filter(|_| generation_refusals() == refusals))
            })
            .err()
            .flatten();
            let spent = if copies.is_some() { remaining - left as u64 } else { remaining };
            (copies, spent)
        });
        for c in copies.flatten().iter().flatten().filter(|c| c.visible) {
            self.member(c);
        }
    }
}

/// [`charge_symbol_art`] of the objects that `used` counts. `make` gets how many more fit.
fn charged<T>(used: &Cell<u64>, most: u64, make: impl FnOnce(u64) -> (T, u64)) -> Option<T> {
    let mut made = used.get();
    let remaining = MAX_SYMBOL_NODES - made;
    let art = charge_symbol_art(&mut made, most, || make(remaining));
    used.set(made);
    art
}

fn has_visible_effects(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible)
}

/// Can `n` draw type, its own or that in a symbol?
fn may_draw_type(n: &Node) -> bool {
    let mut holds_type = false;
    n.walk(&mut |c| holds_type |= matches!(c.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. }));
    holds_type
}

/// Calls `add` with the box of what each letter of `live` paints that `drawing` moves to whole pixels
/// through `view`, those in the art of its inline symbols included.
fn moved_letters<'d>(drawing: Drawing<'_, 'd>, live: &LiveType<'d>, view: Affine, add: AddLetter<'_>) {
    let n = &live.node;
    let NodeKind::Text(t) = &n.kind else { return };
    let doc = drawing.symbols.document();
    let t = doc.inline_resolved(t);
    let t = &*t;
    let laid = vectorcraft_text::shared_layout(t).unwrap_or_else(|| vectorcraft_text::laid_out(t));
    let mut moved = Arc::clone(&laid);
    if Arc::make_mut(&mut moved).snap_to_pixels(view * t.xf) {
        moved_glyphs(drawing.symbols, (n, t), (&laid, &moved), add);
    }
    // Inline graphics deeper than this are not drawn.
    if live.inlines >= MAX_INLINE_DEPTH {
        return;
    }
    for (before, inline) in laid.inlines.iter().zip(&moved.inlines) {
        let Some(art) = t.runs.get(inline.run).and_then(|r| r.inline.as_ref()) else { continue };
        let placement = doc.inline_placement(&art.symbol, t.xf * inline.xf);
        let instance = doc.inline_instance(n.id, &art.symbol, placement);
        if before.xf != inline.xf
            && let Some(b) = instance.visual_bounds_with(drawing.symbols)
        {
            add(b, 1);
        }
        let mut letters = FindType { inside: live.inside.clone(), inlines: live.inlines + 1, ..FindType::new(drawing) };
        letters.each(&instance);
        letters.moved(view, &mut |letter, depth| add(letter, depth + 1));
    }
}

/// [`moved_letters`] of the glyphs of type `n`, which is `t`: those of layout `laid` that are in
/// another place in `moved`.
fn moved_glyphs(symbols: &SymbolBoxes, (n, t): (&Node, &TextObject), (laid, moved): (&TextLayout, &TextLayout), add: AddLetter<'_>) {
    // Each run's own paint, drawn in the space of the type, and the fills and strokes of the object,
    // drawn around the placed outlines, each with its raster effects.
    let runs: Vec<Appearance> = t.runs.iter().map(|r| r.style.appearance()).collect();
    let rows: Vec<(Appearance, Vec<RasterFx>)> = n.appearance.items.iter().filter(|i| paints(i)).map(|i| row(n, i)).collect();
    let mut outlined = |run: usize, outline: &BezPath| {
        let b = outline.bounding_box();
        add(t.xf.transform_rect_bbox(runs.get(run).map_or(b, |run| run.stroked_bounds(b, || outline.clone()))), 0);
        if rows.is_empty() {
            return;
        }
        let placed = t.xf * outline;
        let b = placed.bounding_box();
        for (paint, fx) in &rows {
            add(spread(symbols, fx, paint.stroked_bounds(b, || placed.clone())), 0);
        }
    };
    let changed = |(before, after): &(&PositionedGlyph, &PositionedGlyph)| before.origin != after.origin;
    for (_, g) in laid.glyphs.iter().zip(&moved.glyphs).filter(changed).filter(|(_, g)| !g.outline.elements().is_empty()) {
        outlined(g.run, &g.outline);
    }
    for (run, bar) in vectorcraft_text::decorations(moved, FontDb::global(), t) {
        outlined(run, &bar);
    }
    // Images and color art of glyphs.
    for (_, g) in laid.glyphs.iter().zip(&moved.glyphs).filter(changed) {
        vectorcraft_text::glyph_art_ink(g).for_each(|ink| add(t.xf.transform_rect_bbox(ink), 0));
    }
}

/// Fill or stroke `item` of `n` as an appearance of its own, and its raster effects.
fn row(n: &Node, item: &AppearanceItem) -> (Appearance, Vec<RasterFx>) {
    let fx = raster_effects_of(&item_effects_in(&n.appearance.effects, item.effects(), n.id.0), n.id.0);
    (Appearance { items: vec![item.clone()], ..Default::default() }, fx)
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::live::{generation_left, with_generation_budget};
    use vectorcraft_doc::{CharStyle, Document, NodeId, RepeatKind, RepeatSpec, Symbol, SymbolOverride};

    use super::*;

    /// How many objects are placed to find the type in `n`, a symbol instance, with room for `room`.
    fn placed_with_room(symbols: &SymbolBoxes, n: &Node, room: u64) -> u64 {
        let used = MAX_SYMBOL_NODES - room;
        let placed = Cell::new(used);
        FindType::new(Drawing { symbols, left_out: &|_| false, placed: &placed, copied: &Cell::new(0) }).each(n);
        placed.get() - used
    }

    /// A Vector Bevel outlines the type in a group unless a clip group that type clips shows in it. A hidden one
    /// shows in the steps of a blend, which one with a single key does not make.
    #[test]
    fn a_bevel_leaves_type_live_when_blend_steps_show_a_hidden_type_clip() {
        let clipped = |id, visible| {
            let text = TextObject::point(craft_geom::Point::new(3.0, 40.0), "H", CharStyle::default());
            let text = Node::new(NodeId(id + 1), NodeKind::Text(Box::new(text)));
            let mut n = Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(text)], clip: true });
            n.visible = visible;
            Node::group(NodeId(id + 2), vec![Arc::new(n)])
        };
        let empty = || Node::group(NodeId(20), vec![]);
        let blend = |keys: Vec<Node>| {
            let children = keys.into_iter().map(Arc::new).collect();
            Node::new(NodeId(30), NodeKind::Blend { children, spec: Default::default() })
        };
        let cases = [
            ("a visible clip group", clipped(10, true), false),
            ("a hidden clip group", clipped(10, false), true),
            ("a hidden clip group in a key of a blend", blend(vec![clipped(10, false), empty()]), false),
            ("a hidden clip group in the only key of a blend", blend(vec![clipped(10, false)]), true),
        ];
        for (what, member, outlined) in cases {
            let mut group = Node::group(NodeId(1), vec![Arc::new(member)]);
            let bevel = vectorcraft_doc::Effect { id: crate::VECTOR_BEVEL.into(), params: serde_json::json!({}), visible: true };
            group.appearance.effects.push(bevel);
            assert_eq!(outlines_type(&group), outlined, "{what}");
        }
    }

    /// A repeat whose copies do not fit uses up what is left for copies, and the type of a symbol beside it is
    /// found all the same.
    #[test]
    fn a_repeat_that_does_not_fit_uses_the_rest_of_the_measuring_budget() {
        let mut doc = Document::new(60.0, 60.0);
        let text = TextObject::point(craft_geom::Point::new(3.0, 40.0), "H", CharStyle::default());
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        doc.symbols.push(Symbol { dynamic: false, name: "Letter".into(), art: Arc::new(text.clone()) });
        let mut spec = RepeatSpec::grid(vec![Arc::new(text)], 4.0, 0.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
            (*rows, *cols) = (1, 2);
        }
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
        let symbols = doc.symbol_boxes();
        let (placed, copied) = (Cell::new(0), Cell::new(MAX_SYMBOL_NODES - 1));
        let mut live = FindType::new(Drawing { symbols: &symbols, left_out: &|_| false, placed: &placed, copied: &copied });
        with_generation_budget(1, || {
            let refusals = generation_refusals();
            live.copies(&repeat);
            assert_eq!(copied.get(), MAX_SYMBOL_NODES);
            assert!(live.found.is_empty());
            assert_eq!(generation_left(), Some(1));
            assert_eq!(generation_refusals(), refusals);
        });
        live.member(&instance);
        assert_eq!(live.found.len(), 1, "the type of the symbol beside the repeat");
    }

    /// Type with no letters of its own that shows an inline symbol, whose art is a square and type of the
    /// same kind, down to a letter in the innermost of `levels` symbols.
    fn nested_inline_type(doc: &mut Document, levels: u32) -> Arc<Node> {
        use craft_geom::{Point, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::text::{InlineArt, TextRun};

        let style = |size: f64| CharStyle { font_family: "Source Sans 3".into(), size, ..Default::default() };
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let square = Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 50.0)), black));
        let letter = TextObject::point(Point::new(0.51, 40.0), "H", style(33.0));
        let mut art = Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(letter))));
        for level in 0..levels {
            let name = format!("Level {level}");
            let group = Arc::new(Node::group(doc.alloc_id(), vec![Arc::clone(&square), art]));
            doc.symbols.push(Symbol { dynamic: false, name: name.as_str().into(), art: group });
            let style = style(doc.symbol_art_bounds(&name).unwrap().height());
            let mut t = TextObject::point(Point::new(0.51, 40.0), "", style.clone());
            t.runs = vec![TextRun::inline(InlineArt::new(&name), style)];
            doc.resolve_text_inline(&mut t);
            art = Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t))));
        }
        art
    }

    /// Inline symbols are measured as deep as they are drawn: one inside [`MAX_INLINE_DEPTH`] others
    /// draws nothing and needs no room.
    #[test]
    fn inline_symbols_past_the_depth_that_is_drawn_need_no_room() {
        if vectorcraft_text::CRAFT_FONTS.is_empty() {
            eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
            return;
        }
        for (levels, measured) in [(MAX_INLINE_DEPTH - 1, MAX_INLINE_DEPTH - 1), (MAX_INLINE_DEPTH + 2, MAX_INLINE_DEPTH)] {
            let mut doc = Document::new(60.0, 80.0);
            let art = nested_inline_type(&mut doc, levels);
            let symbols = doc.symbol_boxes();
            let (placed, copied) = (Cell::new(0), Cell::new(0));
            let mut live = FindType::new(Drawing { symbols: &symbols, left_out: &|_| false, placed: &placed, copied: &copied });
            live.member(&art);
            let mut deepest = 0;
            live.moved(Affine::IDENTITY, &mut |_, depth| deepest = deepest.max(depth));
            assert_eq!(deepest, measured, "the depth measured of {levels} nested inline symbols");
        }
    }

    /// An image that grows twice for a letter in nested inline symbols finds that letter each time, with
    /// room for the objects of the symbols once.
    #[test]
    fn each_pass_has_the_same_room_for_inline_symbols() {
        use serde_json::json;

        if vectorcraft_text::CRAFT_FONTS.is_empty() {
            eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
            return;
        }
        let mut doc = Document::new(60.0, 80.0);
        let art = nested_inline_type(&mut doc, 2);
        let effect = vectorcraft_doc::Effect {
            id: RASTERIZE.into(),
            params: json!({"useDocumentResolution": false, "resolution": 72, "antiAlias": "type"}),
            visible: true,
        };
        let fx = raster_effects_of(&[effect], 1);
        let [RasterFx::Rasterize(raster)] = fx.as_slice() else { panic!("expected one Rasterize effect") };

        let symbols = doc.symbol_boxes();
        let (placed, copied) = (Cell::new(0), Cell::new(0));
        let mut live = FindType::new(Drawing { symbols: &symbols, left_out: &|_| false, placed: &placed, copied: &copied });
        live.member(&art);
        // The letter is narrower than the squares beside it, whose boxes are also given.
        let mut right = f64::NEG_INFINITY;
        live.moved(Affine::IDENTITY, &mut |b, depth| {
            if depth == 2 && b.width() < 29.0 {
                right = right.max(b.x1);
            }
        });
        let objects = placed.get();
        assert!(objects > 0 && right.is_finite(), "the letter is found in {objects} objects, up to {right}");

        // The letter ends more than a pixel past the image, in the second column after it.
        let b = Rect::new(0.0, 0.0, right.ceil() - 2.0, 80.0);
        for used in [0, MAX_SYMBOL_NODES - objects] {
            placed.set(used);
            let end = grown((&[], raster), b, &live, &|_| true).x1;
            assert!((end - right.ceil()).abs() < 1e-6, "with {used} objects used, the image ends at {end}, the letter at {right}");
        }
    }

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
            assert_eq!(placed_with_room(&symbols, &instance, room) > 0, placed, "with room for {room} objects of {most}");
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
            assert_eq!(placed_with_room(&symbols, &instance, room), placed, "with room for {room} objects of {most}");
        }
    }
}
