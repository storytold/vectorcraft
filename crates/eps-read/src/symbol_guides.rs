//! Symbol Options › Export Type and Enable Guides for 9-Slice Scaling in the editing data of a
//! `.ai` file: entries of the dictionary after a symbol's art, next to its registration point.
//!
//! - [`EXPORT_TYPE_KEY`] (`/Int`): 1 for Graphic, 2 for Movie Clip.
//! - [`ENABLED_KEY`] (`/Bool`): 1 when the 9-slice guides are on.
//! - [`GRID_KEY`] (`/RealMatrix`, six numbers): the left, right, top and bottom guides in points
//!   from the lower-left corner of the box of the symbol's art, its strokes included, the last two
//!   numbers 0. The top and bottom guides are measured up from the bottom edge. A file can hold a
//!   grid while the guides are off.
//!
//! The document keeps the guides as fractions of the art's box without its strokes
//! ([`SymbolNineSlice`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_doc::{Document, MAX_GUIDE_FRACTION, Node, NodeKind, Symbol, SymbolBoxes, SymbolExportType, SymbolNineSlice, SymbolRegistration};

/// The entry with a symbol's Export Type.
pub const EXPORT_TYPE_KEY: &str = "AI13PatternExportType";
/// [`EXPORT_TYPE_KEY`]'s number for a Graphic symbol.
pub const GRAPHIC: u8 = 1;
/// The entry that says whether a symbol's 9-slice guides are on.
pub const ENABLED_KEY: &str = "AI13PatternEnableGuides";
/// The entry with the places of a symbol's 9-slice guides.
pub const GRID_KEY: &str = "AI13Pattern9SliceScalingGridKey";

pub(crate) const UNREAD: &str = "9-slice guides that couldn't be read were left out of their symbols, whose instances scale whole";

/// The left, right, top and bottom guides as [`GRID_KEY`] holds them.
pub(crate) type Grid = [f64; 4];

/// A symbol's Symbol Options, which the document keeps by the symbol's name.
pub(crate) struct Options {
    pub(crate) registration: SymbolRegistration,
    export_type: SymbolExportType,
    guides: Option<SymbolNineSlice>,
}

impl Options {
    /// The options `doc` keeps for symbol `name`.
    pub(crate) fn of(doc: &Document, name: &str) -> Self {
        Self { registration: doc.symbol_registration(name), export_type: doc.symbol_export_type(name), guides: doc.symbol_nine_slice(name) }
    }

    /// Gives them to symbol `name` of `doc`.
    pub(crate) fn give(self, doc: &mut Document, name: &str) {
        doc.set_symbol_registration(name, self.registration);
        doc.set_symbol_export_type(name, self.export_type);
        doc.set_symbol_nine_slice(name, self.guides);
    }
}

/// Symbol space → the art as the definition of symbol `name` of `doc` holds it: as it is, or at its
/// natural size ([`Document::symbol_natural_xf`]) for a symbol with 9-slice guides, whose outer
/// parts keep the size they have there and which the format has no other place for.
pub fn definition_xf(doc: &Document, name: &str) -> Affine {
    if doc.symbol_nine_slice(name).is_some() { doc.symbol_natural_xf(name) } else { Affine::IDENTITY }
}

/// The art of symbol `symbol` of `doc` as its definition holds it ([`definition_xf`]).
pub fn definition_art<'a>(doc: &Document, symbol: &'a Symbol) -> Cow<'a, Arc<Node>> {
    let xf = definition_xf(doc, &symbol.name);
    if xf == Affine::IDENTITY {
        return Cow::Borrowed(&symbol.art);
    }
    let mut art = Node::clone(&symbol.art);
    art.transform(xf, false);
    Cow::Owned(Arc::new(art))
}

/// The box that the 9-slice guides of each symbol of `doc` that has them cut, by symbol name; `None`
/// for a symbol whose art has live effects that change its shape, which the canvas applies after
/// cutting the art.
pub(crate) type Cuts = HashMap<String, Option<Rect>>;

/// The [`Cuts`] of `doc`, its live effects not applied yet.
pub fn cuts(doc: &Document) -> Cuts {
    let boxes = doc.symbol_boxes();
    let sliced = doc.symbols.iter().filter(|s| doc.symbol_nine_slice(&s.name).is_some());
    let cut = |s: &Symbol| boxes.art_bounds(&s.name).filter(|_| !vectorcraft_effects::needs_reshaping(&s.art));
    sliced.map(|s| (s.name.clone(), cut(s))).collect()
}

/// Whether `a` and `b` are the same box to a millionth of a point.
fn same(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6)
}

/// An object with a stroke whose shape the file holds as filled paths, which are then part of the box
/// its art has when it is read back.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OutlinedStroke {
    /// The object's own path is written too, with its fill.
    WithFill,
    /// The outline takes the place of the object's own path.
    Alone,
}

/// The [`OutlinedStroke`] of an object as the file holds it.
pub(crate) type Outlined<'f> = &'f dyn Fn(&Node) -> Option<OutlinedStroke>;

/// What the symbols of a document are measured with, which measures the art of each one once.
struct Measure<'a> {
    doc: &'a Document,
    boxes: SymbolBoxes<'a>,
    /// Boxes that take in how far brush art reaches past its strokes.
    brushed: SymbolBoxes<'a>,
}

impl<'a> Measure<'a> {
    fn new(doc: &'a Document) -> Self {
        Self { doc, boxes: doc.symbol_boxes(), brushed: doc.symbol_boxes().with_brush_art(vectorcraft_brush::instance_reach) }
    }

    /// The box that the 9-slice guides of symbol `symbol` cut and the box of its art with its strokes,
    /// both as its definition holds the art. `None` when the art has no width or no height to slice,
    /// or has brushed strokes, whose brush art reaches past their weight.
    fn art_boxes(&self, symbol: &Symbol) -> Option<(Rect, Rect)> {
        let art = definition_art(self.doc, symbol);
        let shape = definition_xf(self.doc, &symbol.name).transform_rect_bbox(self.boxes.art_bounds(&symbol.name)?);
        let drawn = art.visual_bounds_with(&self.boxes)?;
        let brushed =
            vectorcraft_brush::reach_within(&self.boxes, &art) > 0.0 || !art.visual_bounds_with(&self.brushed).is_some_and(|b| same(b, drawn));
        let usable = |r: &Rect| r.is_finite() && r.width() > 1e-9 && r.height() > 1e-9;
        (!brushed && usable(&shape) && usable(&drawn)).then_some((shape, drawn))
    }

    /// The symbols whose art can have another box once `outlined` strokes are read back as filled
    /// paths, by name, those that place such a symbol at the edge of their box included.
    fn resized(&self, outlined: Outlined) -> HashSet<&'a str> {
        let mut order: Vec<_> = self.doc.symbols.iter().map(|s| (self.boxes.depth(&s.name).unwrap_or(usize::MAX), s)).collect();
        order.sort_by_key(|(depth, _)| *depth);
        let mut resized = HashSet::new();
        for (_, s) in order {
            let Some(shape) = self.boxes.art_bounds(&s.name) else { continue };
            let shape = definition_xf(self.doc, &s.name).transform_rect_bbox(shape);
            if self.resizes(&definition_art(self.doc, s), shape, &resized, outlined) {
                resized.insert(s.name.as_str());
            }
        }
        resized
    }

    /// Can the `outlined` strokes in `n`, or the instances in it of symbols in `resized`, change the
    /// box `shape` of the art that `n` is in?
    fn resizes(&self, n: &Node, shape: Rect, resized: &HashSet<&'a str>, outlined: Outlined) -> bool {
        let changed = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } if resized.contains(symbol.as_str()) => Some(OutlinedStroke::Alone),
            _ => outlined(n),
        };
        // An outline inside the box leaves it as it is. Without the object's own path, the box can also
        // lose an edge that this path lies on.
        let margin = match changed {
            Some(OutlinedStroke::WithFill) => -1e-6,
            _ => 1e-6,
        };
        let inside = |b: Rect| b.x0 >= shape.x0 + margin && b.y0 >= shape.y0 + margin && b.x1 <= shape.x1 - margin && b.y1 <= shape.y1 - margin;
        if changed.is_some() && n.visual_bounds_with(&self.boxes).is_some_and(|b| !inside(b)) {
            return true;
        }
        // The members of a compound path have no paint of their own, and clipped art is measured by its
        // clipping path.
        let members = match &n.kind {
            NodeKind::Compound { .. } => 0,
            _ if n.clips() => 1,
            _ => usize::MAX,
        };
        n.children().into_iter().flatten().take(members).any(|c| self.resizes(c, shape, resized, outlined))
    }
}

/// The 9-slice guides of each symbol of a document that has them, by symbol name: as [`GRID_KEY`]
/// holds them, or, when it can't, whether the canvas cuts scaled instances by them.
pub type Grids = HashMap<String, Result<Grid, bool>>;

/// The [`Grids`] of `doc`, with `cuts` the boxes cut before live effects were applied. A symbol whose
/// box the `outlined` strokes change has none: its guides would be read as other fractions of it.
pub fn grids(doc: &Document, cuts: &Cuts, outlined: Outlined) -> Grids {
    let sliced: Vec<_> = doc.symbols.iter().filter_map(|s| Some((s, doc.symbol_nine_slice(&s.name)?))).collect();
    if sliced.is_empty() {
        return Grids::new();
    }
    let measure = Measure::new(doc);
    let resized = measure.resized(outlined);
    let held = |(s, guides): (&Symbol, SymbolNineSlice)| {
        let scaled = definition_xf(doc, &s.name) * Affine::scale(2.0);
        let grid = if resized.contains(s.name.as_str()) { None } else { grid_of(s, guides, cuts, &measure) };
        (s.name.clone(), grid.ok_or_else(|| measure.boxes.slice_map(&s.name, scaled).is_some()))
    };
    sliced.into_iter().map(held).collect()
}

/// `guides` of `symbol` as [`GRID_KEY`] holds them. `None` when the box of its art isn't the one
/// they cut before live effects were applied, or can't be told ([`Measure::art_boxes`]).
fn grid_of(symbol: &Symbol, guides: SymbolNineSlice, cuts: &Cuts, measure: &Measure) -> Option<Grid> {
    let now = measure.boxes.art_bounds(&symbol.name)?;
    // Symbols that applying the effects added aren't in `cuts`.
    if cuts.get(&symbol.name).is_some_and(|cut| !cut.is_some_and(|cut| same(cut, now))) {
        return None;
    }
    let (shape, drawn) = measure.art_boxes(symbol)?;
    let grid = [
        shape.x0 + guides.left * shape.width() - drawn.x0,
        shape.x1 - guides.right * shape.width() - drawn.x0,
        drawn.y1 - (shape.y0 + guides.top * shape.height()),
        drawn.y1 - (shape.y1 - guides.bottom * shape.height()),
    ];
    grid.iter().all(|v| v.is_finite()).then_some(grid)
}

/// The guides `grid` gives `symbol`; `None` when they aren't ones a symbol can have
/// ([`SymbolNineSlice::new`]) or the art's box can't be told ([`Measure::art_boxes`]).
fn guides_of([left, right, top, bottom]: Grid, symbol: &Symbol, measure: &Measure) -> Option<SymbolNineSlice> {
    let (shape, drawn) = measure.art_boxes(symbol)?;
    // The art's numbers are rounded in the file, so a guide at the limit can come out just past it.
    let near = |v: f64| if v.abs() < MAX_GUIDE_FRACTION + 0.01 { v.clamp(-MAX_GUIDE_FRACTION, MAX_GUIDE_FRACTION) } else { v };
    SymbolNineSlice::new(
        near((drawn.x0 + left - shape.x0) / shape.width()),
        near((drawn.y1 - top - shape.y0) / shape.height()),
        near((shape.x1 - (drawn.x0 + right)) / shape.width()),
        near((shape.y1 - (drawn.y1 - bottom)) / shape.height()),
    )
}

/// Scales the guides `read` for symbols whose art is scaled by `s`.
pub(crate) fn scale(read: &mut [(String, Option<Grid>)], s: f64) {
    for guide in read.iter_mut().filter_map(|(_, grid)| grid.as_mut()).flatten() {
        *guide *= s;
    }
}

/// Gives the symbols of `doc` the guides read for them, by symbol name (`None` for guides that are
/// on without a usable grid), once their art is whole: type in it takes part in its box. Symbols go by
/// how deep symbols nest in their art, so that the boxes of those that hold others are measured with
/// the guides of these. Names the document has no symbol for are skipped. The warning when one of
/// the others got no guides.
pub(crate) fn settle(doc: &mut Document, read: &[(String, Option<Grid>)]) -> Option<String> {
    let mut found: Vec<(usize, usize, Option<Grid>)> = vec![];
    if !read.is_empty() {
        let boxes = doc.symbol_boxes();
        let places: HashMap<&str, usize> = doc.symbols.iter().enumerate().map(|(i, s)| (s.name.as_str(), i)).collect();
        let deep = |name: &str| boxes.depth(name).unwrap_or(usize::MAX);
        found.extend(read.iter().filter_map(|(name, grid)| Some((deep(name), *places.get(name.as_str())?, *grid))));
    }
    found.sort_by_key(|(depth, ..)| *depth);
    let mut all = true;
    for level in found.chunk_by(|a, b| a.0 == b.0) {
        let measure = Measure::new(doc);
        let symbols = level.iter().filter_map(|(_, i, grid)| Some((doc.symbols.get(*i)?, grid)));
        let guides: Vec<_> = symbols.map(|(s, grid)| (s.name.clone(), grid.and_then(|g| guides_of(g, s, &measure)))).collect();
        drop(measure);
        for (name, guides) in guides {
            all &= guides.is_some();
            if guides.is_some() {
                doc.set_symbol_nine_slice(&name, guides);
            }
        }
    }
    (!all).then(|| UNREAD.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    /// A symbol `S` that is a `shape` rectangle with a centered stroke `stroke` points wide.
    fn with_symbol(shape: Rect, stroke: f64) -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let paint = if stroke > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
        let art = Node::path(doc.alloc_id(), shapes::rectangle(shape), Appearance::basic(Paint::solid(Color::BLACK), paint, stroke));
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        doc
    }

    /// Whether the symbol of `doc` got guides from `grid`, and them as `[left, top, right, bottom]`.
    fn settled(mut doc: Document, grid: Option<Grid>) -> (bool, Option<[f64; 4]>) {
        let all = settle(&mut doc, &[("S".into(), grid), ("Missing".into(), None)]).is_none();
        (all, doc.symbol_nine_slice("S").map(|g| [g.left, g.top, g.right, g.bottom]))
    }

    /// The grid of the guides `[left, top, right, bottom]` of the symbol of `doc`.
    fn grid(mut doc: Document, [left, top, right, bottom]: [f64; 4]) -> Option<Grid> {
        doc.set_symbol_nine_slice("S", SymbolNineSlice::new(left, top, right, bottom));
        grids(&doc, &cuts(&doc), &|_| None)["S"].ok()
    }

    /// The grid is measured from the lower-left corner of the art's box, so the guides of a 40 × 20
    /// symbol 10 pt from the left, 4 pt from the right, 2 pt from the top and 5 pt from the bottom
    /// are 10, 36, 18 and 5.
    #[test]
    fn guides_are_points_from_the_lower_left_corner_of_the_art() {
        let doc = with_symbol(Rect::new(-10.0, 30.0, 30.0, 50.0), 0.0);
        assert_eq!(grid(doc.clone(), [0.25, 0.1, 0.1, 0.25]), Some([10.0, 36.0, 18.0, 5.0]));
        assert_eq!(settled(doc, Some([10.0, 36.0, 18.0, 5.0])), (true, Some([0.25, 0.1, 0.1, 0.25])));
    }

    /// The box is taken with the art's strokes: a 4 pt stroke puts its corner 2 pt outside the
    /// 40 × 20 shape, so the same guides are 2 pt further from it.
    #[test]
    fn the_box_takes_in_the_strokes() {
        let doc = with_symbol(Rect::new(0.0, 0.0, 40.0, 20.0), 4.0);
        assert_eq!(grid(doc.clone(), [0.25, 0.1, 0.1, 0.25]), Some([12.0, 38.0, 20.0, 7.0]));
        assert_eq!(settled(doc, Some([12.0, 38.0, 20.0, 7.0])), (true, Some([0.25, 0.1, 0.1, 0.25])));
    }

    /// Guides in the wrong order, on one line, too far out or missing aren't read, nor are those of
    /// art without a height.
    #[test]
    fn unusable_guides_are_left_out() {
        let shape = Rect::new(0.0, 0.0, 40.0, 20.0);
        for grid in [None, Some([0.0; 4]), Some([30.0, 10.0, 15.0, 5.0]), Some([10.0, 30.0, 5.0, 15.0]), Some([-1e6, 30.0, 15.0, 5.0])] {
            assert_eq!(settled(with_symbol(shape, 0.0), grid), (false, None), "{grid:?}");
        }
        let flat = with_symbol(Rect::new(0.0, 0.0, 40.0, 0.0), 2.0);
        assert_eq!(grid(flat.clone(), [0.25; 4]), None);
        assert_eq!(settled(flat, Some([10.0, 30.0, 1.5, 0.5])), (false, None));
    }

    /// A guide 16 times the art's width from its edge, the farthest one may lie, is read as such when
    /// the file's rounded numbers put it a hair further.
    #[test]
    fn a_guide_a_hair_past_the_limit_is_read_at_it() {
        let doc = with_symbol(Rect::new(0.0, 0.0, 40.0, 20.0), 0.0);
        assert_eq!(settled(doc, Some([-640.00001, 30.0, 15.0, 5.0])), (true, Some([-MAX_GUIDE_FRACTION, 0.25, 0.25, 0.25])));
    }

    /// A symbol whose art scales an instance of another one with guides is measured with those: the
    /// inner symbol's stroked square, 4 pt outside its frame, stays there in an instance 4 times as
    /// large, so the outer symbol's box starts 4 pt left of the frame.
    #[test]
    fn nested_guides_take_part_in_the_box() {
        let mut doc = with_symbol(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        let mut bar = Node::clone(&with_symbol(Rect::new(1.0, 40.0, 11.0, 50.0), 10.0).symbols[0].art);
        bar.id = doc.alloc_id();
        let art = Node::group(doc.alloc_id(), vec![doc.symbols[0].art.clone(), Arc::new(bar)]);
        doc.symbols[0] = Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(art) };
        let outer = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::scale(4.0) });
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(outer) });
        let mut guided = doc.clone();
        guided.set_symbol_nine_slice("Inner", Some(SymbolNineSlice::default()));
        let inner = grids(&guided, &cuts(&guided), &|_| None)["Inner"].ok();
        let outer = grid(guided, [0.25; 4]);
        assert_eq!(outer, Some([104.0, 304.0, 300.0, 100.0]));
        assert_eq!(settle(&mut doc, &[("Inner".into(), inner), ("S".into(), outer)]), None);
        assert_eq!([doc.symbol_nine_slice("Inner"), doc.symbol_nine_slice("S")], [Some(SymbolNineSlice::default()); 2]);
    }

    /// Symbols whose drawn box isn't the one their guides cut have no grid: art with a brushed
    /// stroke, whose brush art reaches past the stroke's weight, read or written, and art with a
    /// live effect that changes its shape, which the definition holds as its result.
    #[test]
    fn art_that_draws_past_the_box_its_guides_cut_has_no_grid() {
        let mut brushed = with_symbol(Rect::new(0.0, 0.0, 40.0, 20.0), 4.0);
        let stroke = |d: &mut Document| {
            let art = Arc::make_mut(&mut d.symbols[0].art);
            art.appearance.stroke_mut().unwrap().brush = Some("Charcoal".into());
        };
        stroke(&mut brushed);
        assert_eq!(grid(brushed.clone(), [0.25; 4]), None);
        assert_eq!(settled(brushed, Some([12.0, 38.0, 20.0, 7.0])), (false, None));
        let mut offset = with_symbol(Rect::new(0.0, 0.0, 40.0, 20.0), 0.0);
        let effect = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 10}), visible: true };
        Arc::make_mut(&mut offset.symbols[0].art).appearance.effects.push(effect);
        assert!(vectorcraft_effects::needs_reshaping(&offset.symbols[0].art));
        assert_eq!(grid(offset, [0.25; 4]), None);
    }

    /// A color adjustment leaves the shape as it is, so art with one has the grid it has without it,
    /// also in a group and when it is on a fill. Next to an effect that changes the shape, there is none.
    #[test]
    fn art_with_a_color_adjustment_keeps_its_grid() {
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let hue = || effect("adjust.hueSaturation", serde_json::json!({"hue": 90}));
        let plain = with_symbol(Rect::new(0.0, 0.0, 40.0, 20.0), 0.0);
        let want = grid(plain.clone(), [0.25, 0.1, 0.1, 0.25]);
        assert_eq!(want, Some([10.0, 36.0, 18.0, 5.0]));
        let mut own = plain.clone();
        Arc::make_mut(&mut own.symbols[0].art).appearance.effects.push(hue());
        let mut on_fill = plain.clone();
        if let Some(fill) = Arc::make_mut(&mut on_fill.symbols[0].art).appearance.items.first_mut() {
            fill.effects_mut().push(hue());
        }
        let mut grouped = own.clone();
        let group = Node::group(grouped.alloc_id(), vec![own.symbols[0].art.clone()]);
        grouped.symbols[0].art = Arc::new(group);
        for (what, doc) in [("on the object", own.clone()), ("on its fill", on_fill), ("in a group", grouped)] {
            assert!(vectorcraft_effects::needs_bake(&doc.symbols[0].art), "{what}");
            assert_eq!(grid(doc, [0.25, 0.1, 0.1, 0.25]), want, "{what}");
        }
        Arc::make_mut(&mut own.symbols[0].art).appearance.effects.push(effect("path.offsetPath", serde_json::json!({"offset": 10})));
        assert_eq!(grid(own, [0.25; 4]), None);
    }

    /// The guides cut the box that takes in the art's hidden objects
    /// ([`SymbolBoxes::art_bounds`]), so a 40 × 20 symbol with a hidden object to the right of its
    /// 20 × 20 square has the guides of a 40 × 20 one, from the corner of what it draws.
    #[test]
    fn the_guides_cut_the_box_the_canvas_cuts() {
        let mut doc = with_symbol(Rect::new(0.0, 0.0, 20.0, 20.0), 0.0);
        let mut hidden = Node::clone(&doc.symbols[0].art);
        (hidden.id, hidden.visible) = (doc.alloc_id(), false);
        hidden.transform(Affine::translate((20.0, 0.0)), false);
        let art = Node::group(doc.alloc_id(), vec![doc.symbols[0].art.clone(), Arc::new(hidden)]);
        doc.symbols[0].art = Arc::new(art);
        assert_eq!(doc.symbol_boxes().art_bounds("S"), Some(Rect::new(0.0, 0.0, 40.0, 20.0)));
        assert_eq!(grid(doc.clone(), [0.25, 0.1, 0.1, 0.25]), Some([10.0, 36.0, 18.0, 5.0]));
        assert_eq!(settled(doc, Some([10.0, 36.0, 18.0, 5.0])), (true, Some([0.25, 0.1, 0.1, 0.25])));
    }
}
