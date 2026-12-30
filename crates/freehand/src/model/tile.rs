//! Tile fills: the art of a group, repeated across a shape.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use kurbo::{Affine, Rect};

use super::{Builder, Fill, Image, Item, Matrix, Text, apply, has_drawable, mul, outline_bounds};
use crate::Error;
use crate::records::TileRec;

/// The shortest side of a tile, in points, both as it is drawn and as it is placed.
const MIN_SIDE: f64 = 1e-3;
/// The warning for a tile whose place no drawing has confirmed.
const UNSURE_PLACE: &str =
    "tile fills that are turned, or that are on a shape with its own transform or in a group or symbol with one, may be placed differently";

/// The art a tile fill repeats, in y-down points. Each copy of the box touches the next one. Many
/// shapes can share a tile, also inside other tiles, so its debug text gives its address, and a tile is
/// equal to itself without a look at its art.
#[derive(Clone)]
pub struct Tile {
    pub items: Vec<Item>,
    /// Left, top, right and bottom of one tile: the box of the art's outlines, without the width of
    /// its strokes.
    pub bounds: [f64; 4],
}

impl fmt::Debug for Tile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tile").field("items", &self.items.len()).field("bounds", &self.bounds).field("at", &std::ptr::from_ref(self)).finish()
    }
}

impl PartialEq for Tile {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || (self.bounds == other.bounds && self.items == other.items)
    }
}

impl Tile {
    /// Whether the tile placed by `xf` ([`Fill::Tile`]) is large enough to draw.
    pub(crate) fn has_size(&self, xf: [f64; 6]) -> bool {
        let [x0, y0, x1, y1] = self.bounds;
        let (width, height) = (x1 - x0, y1 - y0);
        let [a, b, c, d, ..] = xf;
        let area = ((a * d - b * c) * width * height).abs();
        let sides = (a * width).hypot(b * width) >= MIN_SIDE && (c * height).hypot(d * height) >= MIN_SIDE;
        xf.iter().all(|v| v.is_finite()) && sides && area >= MIN_SIDE * MIN_SIDE
    }
}

/// The tile a group makes, kept for every shape filled with it.
pub(super) struct BuiltTile {
    tile: Option<Arc<Tile>>,
    /// How many objects are nested in its art, those of the tiles inside it included.
    levels: usize,
    /// Set when objects were left out of its art because of an object around the tile.
    cut: Option<Cut>,
    /// The objects read for its art.
    holds: Arc<Holds>,
    /// The ids of objects that were around it and that it does not hold.
    outside: HashSet<u32>,
    /// Whether its art or the tiles inside it have text, also text that was not drawn.
    text: bool,
}

/// The objects read for a tile.
#[derive(Default)]
struct Holds {
    /// Their ids, except those in the tiles inside it, sorted.
    ids: Vec<u32>,
    /// The tiles inside it.
    tiles: Vec<Arc<Holds>>,
}

impl Holds {
    /// Whether an object of `stack` is in the tile or in a tile inside it, and how many places a
    /// tile inside another one was looked up.
    fn meets(&self, stack: &[u32]) -> (bool, usize) {
        let (mut looked, mut seen, mut left) = (0, HashSet::new(), vec![self]);
        while let Some(holds) = left.pop() {
            if stack.iter().any(|id| holds.ids.binary_search(id).is_ok()) {
                return (true, looked);
            }
            looked += holds.tiles.len();
            left.extend(holds.tiles.iter().filter(|tile| seen.insert(Arc::as_ptr(tile))).map(|tile| &**tile));
        }
        (false, looked)
    }
}

/// What the tile being made holds so far.
#[derive(Default)]
pub(super) struct Held {
    /// The ids of its objects, in the order they are read.
    pub(super) ids: Vec<u32>,
    /// The tiles inside it.
    tiles: Vec<Arc<Holds>>,
    /// Where the last tile made of a record is in `tiles`, by the id of the record.
    last: HashMap<u32, usize>,
}

impl Held {
    /// Add the tile made of record `art`, once for all the shapes filled with it.
    fn add(&mut self, art: u32, holds: &Arc<Holds>) {
        let last = self.last.get(&art).and_then(|&at| self.tiles.get(at));
        if last.is_none_or(|last| !Arc::ptr_eq(last, holds)) {
            self.last.insert(art, self.tiles.len());
            self.tiles.push(Arc::clone(holds));
        }
    }

    fn done(mut self) -> Holds {
        self.ids.sort_unstable();
        self.ids.dedup();
        Holds { ids: self.ids, tiles: self.tiles }
    }
}

impl BuiltTile {
    /// Whether the tile can be used inside the objects of `stack`, and the work to find out.
    /// `in_tiles` are the ids of the objects read for any tile so far. A tile that lacks art because of an object
    /// around it needs that object. Any other one can be used unless one of the objects it holds is
    /// around it: that object would be left out of a tile made there.
    fn applies(&mut self, stack: &[u32], in_tiles: &HashSet<u32>) -> (bool, usize) {
        if let Some(cut) = &self.cut {
            return (cut.applies(stack), 0);
        }
        // Most objects around a tile are in no tile, and the others are looked up once.
        let shared: Vec<u32> = stack.iter().copied().filter(|id| in_tiles.contains(id) && !self.outside.contains(id)).collect();
        if shared.is_empty() {
            return (true, 0);
        }
        let (meets, looked) = self.holds.meets(&shared);
        if !meets {
            self.outside.extend(shared);
        }
        (!meets, looked)
    }
}

/// Why a tile lacks some of its art.
struct Cut {
    /// The place in the stack of the first object that was the reason, and its id.
    at: usize,
    id: u32,
    /// How many objects were around the tile.
    base: usize,
}

impl Cut {
    /// Whether the tile can be used again inside the objects of `stack`: the object is still around
    /// it, and there is no more room than there was. Only the first object is compared. When several
    /// were the reason, the tile can lack art of one that is no longer around it, and it can show one
    /// that is around it now and was not then. Comparing them all would build a tile again for each
    /// set of objects around it.
    fn applies(&self, stack: &[u32]) -> bool {
        stack.get(self.at) == Some(&self.id) && stack.len() >= self.base
    }
}

impl Builder<'_> {
    /// The fill `rec` gives a shape whose parent `outer` places on the page. `placed` is true for a
    /// shape with a transform of its own, which the fill's transform does not follow.
    pub(super) fn tile_fill(&mut self, rec: TileRec, outer: Matrix, placed: bool) -> Result<Fill, Error> {
        let matrix = mul(outer, self.xform(rec.xform));
        let met = self.texts;
        // The art of a fill that no tile can have a size in is not read, so it does not count toward the limits.
        let tile = if can_place(&rec, matrix) { self.tile(rec.art)? } else { None };
        let Some((tile, xf)) = tile.and_then(|tile| placement(&rec, &tile, matrix).map(|xf| (tile, xf))) else {
            // A shape in a line of text that met text here is left out whole.
            if !(self.in_shape && self.texts != met) {
                self.note("tile fills were left unfilled");
            }
            return Ok(Fill::None);
        };
        if rec.unknown || placed || self.base != Some(outer) || rec.turn % 360.0 != 0.0 {
            self.note(UNSURE_PLACE);
        }
        Ok(Fill::Tile { tile, xf })
    }

    /// The tile made of record `art`. `None` when it draws nothing, has no size, or is nested too
    /// deep. A tile is built once, unless objects were left out of it because of where it is used:
    /// it is then built again outside the object that was the reason, which may show them. A tile that
    /// shows all its objects is built again inside one of them, without that one, as it is when the
    /// object is drawn first.
    fn tile(&mut self, art: u32) -> Result<Option<Arc<Tile>>, Error> {
        // A tile is never drawn inside its own art, also when it is already kept.
        let lost = self.lost;
        if art != 0 && self.cut_off(art) {
            self.lost = lost;
            return Ok(None);
        }
        let use_tile = |tiles: &mut HashMap<u32, BuiltTile>| tiles.get_mut(&art).map_or((false, 0), |kept| kept.applies(&self.stack, &self.in_tiles));
        let (for_shapes, first) = if self.in_shape { use_tile(&mut self.shape_tiles) } else { (false, 0) };
        let (for_page, second) = if for_shapes { (false, 0) } else { use_tile(&mut self.tiles) };
        self.spend_work(first + second)?;
        let tiles = if for_shapes { &self.shape_tiles } else { &self.tiles };
        // A shape reads the tile again if text may still fit within the depth limit.
        if (for_shapes || for_page)
            && let Some(BuiltTile { tile, levels, cut, holds, text, .. }) = tiles.get(&art)
            && !(self.in_shape && *text && self.stack.len() + levels > usize::from(self.depth_cap))
        {
            // A tile around this one lacks the same art.
            self.cut_at = self.cut_at.min(cut.as_ref().map_or(usize::MAX, |cut| cut.at));
            // A kept tile that does not fit here is left out whole.
            let deepest = self.stack.len() + levels;
            if deepest > usize::from(self.depth_cap) {
                self.note_too_deep();
                return Ok(None);
            }
            if let Some(held) = &mut self.held {
                held.add(art, holds);
            }
            self.texts += usize::from(*text);
            let tile = tile.clone();
            self.deepest = self.deepest.max(deepest);
            return Ok(tile);
        }
        let base = self.stack.len();
        let around = std::mem::replace(&mut self.deepest, base);
        // The art of a tile is drawn even when the shape it fills is a clipping mask.
        let mask_only = std::mem::replace(&mut self.mask_only, false);
        // The page's corner is no place in the art of a tile.
        let corner = self.corner.take();
        let cut_around = std::mem::replace(&mut self.cut_at, usize::MAX);
        let held_around = self.held.replace(Held::default());
        // A tile is only a fill. Blends in it, objects it lacks and curves cut in its envelopes do not
        // count for a blend or an envelope around a shape filled with it.
        let before = (self.lost, self.blends, self.added);
        let texts = self.page_text.len();
        let down = [1.0, 0.0, 0.0, 0.0, -1.0, 0.0];
        let base_around = self.base.replace(down);
        let met = self.texts;
        let items = self.one(art, down);
        let text = self.texts != met;
        self.base = base_around;
        (self.lost, self.blends, self.added) = before;
        self.mask_only = mask_only;
        self.corner = corner;
        for _ in self.page_text.split_off(texts) {
            self.note("text whose path could not be read was left out of a tile fill");
        }
        let levels = self.deepest - base;
        self.deepest = self.deepest.max(around);
        let cut_at = self.cut_at;
        self.cut_at = cut_at.min(cut_around);
        let held = std::mem::replace(&mut self.held, held_around);
        let items = items?;
        let holds = Arc::new(held.unwrap_or_default().done());
        self.in_tiles.extend(&holds.ids);
        if let Some(held) = &mut self.held {
            held.add(art, &holds);
        }
        let tile = items_box(&items)
            .filter(|b| b.is_finite() && b.width() >= MIN_SIDE && b.height() >= MIN_SIDE && has_drawable(&items))
            .map(|b| Arc::new(Tile { items, bounds: [b.x0, b.y0, b.x1, b.y1] }));
        if tile.as_ref().is_some_and(|tile| has_text(&tile.items)) {
            self.note("the size of a tile with text in it was taken from the text's frame");
        }
        // Art cut off by an object inside the tile, past the end of the stack here, is cut off
        // everywhere.
        let cut = self.stack.get(cut_at).map(|&id| Cut { at: cut_at, id, base });
        // Keep tiles with text separate for shapes and the page. When a shape rebuilds a tile
        // without its text, replace any earlier shape entry and preserve the page tile's text.
        let tiles = if self.in_shape && (text || self.shape_tiles.contains_key(&art) || self.tiles.get(&art).is_some_and(|kept| kept.text)) {
            &mut self.shape_tiles
        } else {
            &mut self.tiles
        };
        tiles.insert(art, BuiltTile { tile: tile.clone(), levels, cut, holds, outside: HashSet::new(), text });
        Ok(tile)
    }
}

/// Whether a tile can have a size with the scale of `rec` and the transform `matrix`: both scales are above 0,
/// and `matrix` does not put everything on one line.
fn can_place(rec: &TileRec, matrix: Matrix) -> bool {
    let [sx, sy] = rec.scale;
    let [a, b, _, c, d, _] = matrix;
    sx > 0.0 && sy > 0.0 && (a * d - b * c).abs() > 0.0
}

/// Where the tile's top-left corner and its sides go on the page, for [`Fill::Tile`]. FreeHand puts
/// the lower left corner of the art at the origin, then scales it, turns it, adds the offset and
/// applies `matrix`. `None` when the tile placed that way has no size. [`can_place`] checks the scale first.
fn placement(rec: &TileRec, tile: &Tile, matrix: Matrix) -> Option<[f64; 6]> {
    let [sx, sy] = rec.scale;
    let height = tile.bounds[3] - tile.bounds[1];
    let (sin, cos) = rec.turn.to_radians().sin_cos();
    let turned = [cos * sx, -sin * sy, rec.offset[0], sin * sx, cos * sy, rec.offset[1]];
    // From the tile's top-left corner with y down to its lower left corner with y up.
    let m = mul(mul(matrix, turned), [1.0, 0.0, 0.0, 0.0, -1.0, height]);
    let xf = [m[0], m[3], m[1], m[4], m[2], m[5]];
    tile.has_size(xf).then_some(xf)
}

/// The box of the outlines in `items`, painted or not. A clipping path cuts off what is outside it.
fn items_box(items: &[Item]) -> Option<Rect> {
    let boxes = items.iter().filter_map(|item| match item {
        Item::Group(kids) => items_box(kids),
        // The steps lie between the two objects.
        Item::Blend { ends, .. } => items_box(&ends[..]),
        Item::Path(path) | Item::Compound(path) | Item::ClipGroup { clip: path, .. } => outline_bounds(&path.subpaths, Affine::IDENTITY),
        Item::Text(text) => text_box(text),
        Item::Image(Image { origin, right, down, .. }) => corners([right[0], down[0], origin[0], right[1], down[1], origin[1]], 1.0, 1.0),
    });
    boxes.reduce(|a, b| a.union(b))
}

fn text_box(text: &Text) -> Option<Rect> {
    let [a, b, c, d] = text.axes;
    match &text.path {
        Some(line) => outline_bounds(std::slice::from_ref(line), Affine::new([a, b, c, d, text.x, text.y])),
        None => corners([a, c, text.x, b, d, text.y], text.width, text.height),
    }
}

/// The box around the rectangle from the origin to (`width`, `height`), placed by `m`.
fn corners(m: Matrix, width: f64, height: f64) -> Option<Rect> {
    let [first, rest @ ..] = [[0.0, 0.0], [width, 0.0], [0.0, height], [width, height]].map(|p| kurbo::Point::from((apply(m, p)[0], apply(m, p)[1])));
    let around = rest.iter().fold(Rect::from_points(first, first), |r, p| r.union_pt(*p));
    around.is_finite().then_some(around)
}

fn has_text(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Group(kids) | Item::ClipGroup { children: kids, .. } => has_text(kids),
        Item::Blend { ends, .. } => has_text(&ends[..]),
        Item::Text(_) => true,
        Item::Path(_) | Item::Compound(_) | Item::Image(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{FillRec, IDENTITY, ImageFile, Limits, PATHLESS_TEXT, Path, RawFile, Rec, Rgba, ShapeRec, Stroke, rect_sub};
    use super::*;
    use crate::records::{ColorRec, Node3, PerspectiveRec};

    const FLIP: Matrix = [1.0, 0.0, 0.0, 0.0, -1.0, 100.0];

    fn rec(art: u32) -> TileRec {
        TileRec { xform: 0, art, unknown: false, scale: [1.0; 2], offset: [0.0; 2], turn: 0.0 }
    }

    fn rect(style: u32, b: [f64; 4]) -> Rec {
        Rec::Shape(ShapeRec::Rect { style, xform: 0, b, rx: 0.0, ry: 0.0 })
    }

    fn group(elements: u32) -> Rec {
        Rec::Group { style: 0, elements, xform: 0, clip: false }
    }

    fn envelope(art: u32) -> Rec {
        let corners = Some([[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]]);
        Rec::Perspective(PerspectiveRec { style: 0, art, corners, plain: true })
    }

    /// Style 3 is black. Group 8 holds a black square from (30, 40) to (34, 44) in the lower left of
    /// an unpainted frame that ends at (40, 60). Transform 9 doubles, then moves by (5, 6).
    fn tile_file(more: Vec<Rec>) -> RawFile {
        let mut names: Vec<std::rc::Rc<str>> = vec!["Color6".into(), "MName".into()];
        names.extend((2..9 + more.len()).map(|_| "Other".into()));
        let mut recs = vec![
            Rec::Color(ColorRec::Rgb(0.0, 0.0, 0.0)),
            Rec::Str("fill".into()),
            Rec::Pairs { parent: 0, pairs: vec![(2, 4)] },
            Rec::Fill(FillRec::Solid(1)),
            rect(3, [30.0, 40.0, 34.0, 44.0]),
            rect(0, [30.0, 40.0, 40.0, 60.0]),
            Rec::List { ids: vec![5, 6] },
            group(7),
            Rec::Xform([2.0, 0.0, 5.0, 0.0, 2.0, 6.0]),
        ];
        recs.extend(more);
        RawFile { version: 11, names, block_id: 0, props_id: 0, fallback: None, recs }
    }

    fn filled(builder: &mut Builder<'_>, rec: TileRec, placed: bool) -> Option<(Arc<Tile>, Affine)> {
        builder.base = Some(FLIP);
        match builder.tile_fill(rec, FLIP, placed).expect("within the budgets") {
            Fill::Tile { tile, xf } => Some((tile, Affine::new(xf))),
            Fill::None => None,
            other => panic!("{other:?}"),
        }
    }

    /// Where the page shows the point `x` across and `y` up from the lower left corner of the tile.
    fn on_page((tile, xf): &(Arc<Tile>, Affine), x: f64, y: f64) -> [f64; 2] {
        let p = *xf * kurbo::Point::new(x, tile.bounds[3] - tile.bounds[1] - y);
        [p.x, p.y].map(|v| (v * 1e6).round() / 1e6)
    }

    #[test]
    fn a_tile_is_the_box_of_its_outlines_with_the_lower_left_corner_at_the_origin() {
        let file = tile_file(vec![]);
        let mut builder = Builder::new(&file, &Limits::default());
        let made = filled(&mut builder, rec(8), false).expect("a tile");
        assert_eq!(made.0.bounds, [30.0, -60.0, 40.0, -40.0], "the unpainted frame gives the size");
        assert_eq!(on_page(&made, 0.0, 0.0), [0.0, 100.0]);
        assert_eq!(on_page(&made, 10.0, 20.0), [10.0, 80.0]);
        assert!(builder.notes.is_empty(), "{:?}", builder.notes);
        let again = filled(&mut builder, TileRec { offset: [7.0, 0.0], ..rec(8) }, false).expect("a tile");
        assert!(Arc::ptr_eq(&made.0, &again.0), "one tile for both fills");
    }

    #[test]
    fn the_offset_is_added_after_the_scale_and_before_the_transform() {
        let file = tile_file(vec![]);
        let mut builder = Builder::new(&file, &Limits::default());
        let made = filled(&mut builder, TileRec { xform: 9, scale: [0.5, 3.0], offset: [10.0, 20.0], ..rec(8) }, false).expect("a tile");
        // (0, 0) is offset to (10, 20), and the transform takes that to (25, 46).
        assert_eq!(on_page(&made, 0.0, 0.0), [25.0, 54.0]);
        // (10, 20) is scaled to (5, 60), offset to (15, 80), and placed at (35, 166).
        assert_eq!(on_page(&made, 10.0, 20.0), [35.0, -66.0]);
    }

    #[test]
    fn a_turned_tile_turns_counterclockwise_with_a_warning() {
        let file = tile_file(vec![]);
        let warned = |rec: TileRec, placed: bool| {
            let mut builder = Builder::new(&file, &Limits::default());
            let made = filled(&mut builder, rec, placed).expect("a tile");
            (made, builder.notes.into_keys().collect::<Vec<_>>())
        };
        let (made, notes) = warned(TileRec { turn: 90.0, scale: [2.0, 1.0], offset: [3.0, 0.0], ..rec(8) }, false);
        // The lower edge, 10 wide and scaled to 20, runs up the page from the offset corner.
        assert_eq!(on_page(&made, 0.0, 0.0), [3.0, 100.0]);
        assert_eq!(on_page(&made, 10.0, 0.0), [3.0, 80.0]);
        assert_eq!(on_page(&made, 0.0, 20.0), [-17.0, 100.0]);
        assert_eq!(notes, [UNSURE_PLACE]);
        assert_eq!(warned(TileRec { unknown: true, ..rec(8) }, false).1, [UNSURE_PLACE]);
        assert_eq!(warned(rec(8), true).1, [UNSURE_PLACE]);
        assert!(warned(TileRec { turn: 360.0, ..rec(8) }, false).1.is_empty(), "a full turn is no turn");
    }

    #[test]
    fn a_tile_follows_the_groups_around_the_shape_but_not_the_shapes_own_transform() {
        let mut file = tile_file(vec![
            Rec::Xform([1.0, 0.0, 100.0, 0.0, 1.0, 0.0]),
            Rec::Fill(FillRec::Tile(rec(8))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 11)] },
            Rec::Shape(ShapeRec::Rect { style: 12, xform: 10, b: [0.0, 0.0, 9.0, 9.0], rx: 0.0, ry: 0.0 }),
            Rec::List { ids: vec![13] },
        ]);
        file.names.push("Group".into());
        file.recs.push(Rec::Group { style: 0, elements: 14, xform: 9, clip: false });
        let mut builder = Builder::new(&file, &Limits::default());
        let group = builder.one(15, FLIP).expect("within the budgets");
        let [Item::Group(kids)] = group.as_slice() else { panic!("{group:?}") };
        let [Item::Path(shape)] = kids.as_slice() else { panic!("{kids:?}") };
        let Fill::Tile { tile, xf } = &shape.fill else { panic!("{:?}", shape.fill) };
        let made = (Arc::clone(tile), Affine::new(*xf));
        // Transform 9 of the group doubles, then moves by (5, 6).
        assert_eq!(on_page(&made, 0.0, 0.0), [5.0, 94.0]);
        assert_eq!(on_page(&made, 10.0, 20.0), [25.0, 54.0]);
        let outline = outline_bounds(&shape.subpaths, Affine::IDENTITY).expect("an outline");
        assert_eq!(outline, Rect::new(205.0, 76.0, 223.0, 94.0), "the shape follows both");
        assert!(builder.notes.contains_key(UNSURE_PLACE), "{:?}", builder.notes);
    }

    #[test]
    fn a_tile_on_a_shape_in_a_group_warns_when_the_group_has_a_transform() {
        let grouped = |elements, xform| Rec::Group { style: 0, elements, xform, clip: false };
        let file = tile_file(vec![
            Rec::Fill(FillRec::Tile(rec(8))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 10)] },
            rect(11, [0.0, 0.0, 9.0, 9.0]),
            Rec::List { ids: vec![12] },
            grouped(13, 0),
            grouped(13, 9),
            envelope(14),
            envelope(15),
            // The art of the tile on square 20 is the group without a transform.
            Rec::Fill(FillRec::Tile(rec(14))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 18)] },
            rect(19, [0.0, 0.0, 9.0, 9.0]),
            Rec::List { ids: vec![16] },
            grouped(21, 0),
            grouped(21, 9),
            envelope(23),
        ]);
        for (what, id, warns) in [
            ("no group", 12, false),
            ("a group without a transform", 14, false),
            ("a group with one", 15, true),
            ("an envelope of the group without one", 16, false),
            ("an envelope of the group with one", 17, true),
            ("a tile of the group without one", 20, false),
            ("a group without one around an envelope", 22, false),
            ("a group with one around an envelope", 23, true),
            ("an envelope of a group with one around an envelope", 24, true),
        ] {
            let mut builder = Builder::new(&file, &Limits::default());
            builder.base = Some(FLIP);
            builder.one(id, FLIP).expect("within the budgets");
            assert_eq!(builder.notes.contains_key(UNSURE_PLACE), warns, "{what}: {:?}", builder.notes);
            assert_eq!(builder.base, Some(FLIP), "{what}");
        }
    }

    #[test]
    fn a_tile_without_art_or_size_leaves_the_shape_unfilled_with_a_warning() {
        let line = |to: [f64; 2]| {
            let node = |a| Node3 { a, cin: a, cout: a };
            Rec::Path { style: 3, closed: false, even_odd: false, nodes: vec![node([0.0, 0.0]), node(to)] }
        };
        // 10 is a group without children, 11 a flat line, 12 an unpainted frame, and 13 a transform
        // that puts everything on one line.
        let file = tile_file(vec![group(0), line([9.0, 0.0]), rect(0, [0.0, 0.0, 9.0, 9.0]), Rec::Xform([1.0, 1.0, 0.0, 1.0, 1.0, 0.0])]);
        for (what, rec) in [
            ("no group", rec(0)),
            ("an id past the records", rec(77)),
            ("an empty group", rec(10)),
            ("no height", rec(11)),
            ("no paint", rec(12)),
            ("no scale across", TileRec { scale: [0.0, 1.0], ..rec(8) }),
            ("a negative scale", TileRec { scale: [1.0, -1.0], ..rec(8) }),
            ("a flat transform", TileRec { xform: 13, ..rec(8) }),
        ] {
            let mut builder = Builder::new(&file, &Limits::default());
            assert!(filled(&mut builder, rec, false).is_none(), "{what}");
            assert_eq!(builder.notes.into_iter().collect::<Vec<_>>(), [("tile fills were left unfilled".to_string(), 1)], "{what}");
        }
    }

    #[test]
    fn the_art_of_a_tile_that_cannot_be_placed_does_not_count_toward_the_limits() {
        let file = tile_file(vec![Rec::Xform([1.0, 1.0, 0.0, 1.0, 1.0, 0.0])]);
        // The two rectangles of the tile have eight sides.
        let limits = Limits { max_geometry: 7, ..Limits::default() };
        for (what, rec) in [
            ("no scale across", TileRec { scale: [0.0, 1.0], ..rec(8) }),
            ("a negative scale", TileRec { scale: [1.0, -1.0], ..rec(8) }),
            ("a scale that is no number", TileRec { scale: [f64::NAN, 1.0], ..rec(8) }),
            ("a flat transform", TileRec { xform: 10, ..rec(8) }),
        ] {
            let mut builder = Builder::new(&file, &limits);
            assert!(filled(&mut builder, rec, false).is_none(), "{what}");
            assert_eq!(builder.geometry, 7, "{what}");
            assert_eq!(builder.notes.into_iter().collect::<Vec<_>>(), [("tile fills were left unfilled".to_string(), 1)], "{what}");
        }
        assert!(Builder::new(&file, &limits).tile_fill(rec(8), FLIP, false).is_err(), "a tile that can be placed is read");
    }

    /// Square 10 is filled with the art of group 14, which holds the black square and square 15 with
    /// the same fill.
    fn tile_in_itself() -> RawFile {
        tile_file(vec![
            rect(11, [0.0, 0.0, 9.0, 9.0]),
            Rec::Pairs { parent: 0, pairs: vec![(2, 12)] },
            Rec::Fill(FillRec::Tile(rec(14))),
            Rec::List { ids: vec![5, 15] },
            group(13),
            rect(11, [0.0, 0.0, 9.0, 9.0]),
        ])
    }

    #[test]
    fn a_tile_that_contains_itself_stops_with_a_warning() {
        let file = tile_in_itself();
        let mut builder = Builder::new(&file, &Limits::default());
        let shapes = builder.one(10, FLIP).expect("within the budgets");
        let [Item::Path(shape)] = shapes.as_slice() else { panic!("{shapes:?}") };
        let Fill::Tile { tile, .. } = &shape.fill else { panic!("{:?}", shape.fill) };
        let [Item::Group(kids)] = tile.items.as_slice() else { panic!("{:?}", tile.items) };
        let fills: Vec<_> = kids.iter().map(|k| if let Item::Path(p) = k { &p.fill } else { panic!("{k:?}") }).collect();
        assert_eq!(fills, [&Fill::Solid(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }), &Fill::None]);
        assert!(builder.notes.contains_key("cyclic or deeply nested objects were left out"), "{:?}", builder.notes);
        assert!(builder.notes.contains_key("tile fills were left unfilled"), "{:?}", builder.notes);
        let (again, _) = filled(&mut builder, rec(14), false).expect("a tile");
        assert!(Arc::ptr_eq(tile, &again), "it is cut off the same way everywhere, so it is kept");
    }

    #[test]
    fn a_tile_that_was_cut_short_in_its_own_art_is_whole_elsewhere() {
        let file = tile_in_itself();
        let mut builder = Builder::new(&file, &Limits::default());
        // Group 14 is drawn first, so its own square cannot use it as a tile.
        let drawn = builder.one(14, FLIP).expect("within the budgets");
        assert_eq!(drawn.iter().map(tiles_deep).sum::<usize>(), 0);
        let (tile, _) = filled(&mut builder, rec(14), false).expect("a tile");
        assert_eq!(tile.bounds, [0.0, -44.0, 34.0, 0.0], "both squares");
    }

    /// Drawing `id` gives the same art whether or not a tile of group 14 was made before.
    fn drawn_the_same_after_the_tile(file: &RawFile, id: u32) {
        let mut first = Builder::new(file, &Limits::default());
        let alone = first.one(id, FLIP).expect("within the budgets");
        let mut second = Builder::new(file, &Limits::default());
        let (whole, _) = filled(&mut second, rec(14), false).expect("a tile");
        assert_eq!(second.one(id, FLIP).expect("within the budgets"), alone);
        assert_eq!((first.lost, second.lost), (0, 0), "an envelope around the shapes gets no warning");
        for notes in [first.notes, second.notes.clone()] {
            assert!(notes.contains_key("cyclic or deeply nested objects were left out"), "{notes:?}");
        }
        // The tile made inside its own art does not take the place of the whole one.
        let (again, _) = filled(&mut second, rec(14), false).expect("a tile");
        assert_eq!(again, whole);
    }

    #[test]
    fn a_kept_tile_does_not_fill_a_shape_in_its_own_art() {
        let file = tile_in_itself();
        drawn_the_same_after_the_tile(&file, 14);
        let mut builder = Builder::new(&file, &Limits::default());
        filled(&mut builder, rec(14), false).expect("a tile");
        let drawn = builder.one(14, FLIP).expect("within the budgets");
        assert_eq!(drawn.iter().map(tiles_deep).sum::<usize>(), 0, "the square in the group stays unfilled");
    }

    #[test]
    fn a_kept_tile_is_made_again_inside_a_group_it_holds() {
        // Group 14 holds the black square and group 16, whose square 15 is filled with the art of group 14.
        let file = tile_file(vec![
            Rec::Fill(FillRec::Tile(rec(14))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 10)] },
            Rec::List { ids: vec![15] },
            Rec::List { ids: vec![5, 16] },
            group(13),
            rect(11, [0.0, 0.0, 9.0, 9.0]),
            group(12),
        ]);
        drawn_the_same_after_the_tile(&file, 16);
        let mut builder = Builder::new(&file, &Limits::default());
        let (whole, _) = filled(&mut builder, rec(14), false).expect("a tile");
        assert_eq!(whole.bounds, [0.0, -44.0, 34.0, 0.0], "both squares");
        let drawn = builder.one(16, FLIP).expect("within the budgets");
        let [Item::Group(kids)] = drawn.as_slice() else { panic!("{drawn:?}") };
        let [Item::Path(Path { fill: Fill::Tile { tile, .. }, .. })] = kids.as_slice() else { panic!("{kids:?}") };
        assert_eq!(tile.bounds, [30.0, -44.0, 34.0, -40.0], "without the group around it");
    }

    #[test]
    fn a_kept_tile_is_made_again_inside_a_compound_path_it_holds() {
        let path = |side: f64| {
            let nodes = [[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]].map(|a| Node3 { a, cin: a, cout: a }).to_vec();
            Rec::Path { style: 0, closed: true, even_odd: false, nodes }
        };
        // Group 14 holds the black square and compound path 15, made of path 17 and compound path 18.
        // Compound path 18 is filled with the art of group 14.
        let file = tile_file(vec![
            Rec::Fill(FillRec::Tile(rec(14))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 10)] },
            Rec::List { ids: vec![5, 15] },
            Rec::List { ids: vec![17, 18] },
            group(12),
            Rec::Composite { style: 3, elements: 13 },
            Rec::List { ids: vec![19] },
            path(9.0),
            Rec::Composite { style: 11, elements: 16 },
            path(20.0),
        ]);
        drawn_the_same_after_the_tile(&file, 18);
    }

    #[test]
    fn a_kept_tile_is_made_again_inside_the_content_fill_of_a_mask_it_holds() {
        // Group 14 holds the black square and clip group 15. Its mask, square 17, has square 19 as its
        // content fill, and square 19 is filled with the art of group 14.
        let mut file = tile_file(vec![
            Rec::Fill(FillRec::Tile(rec(14))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 10)] },
            Rec::List { ids: vec![5, 15] },
            Rec::List { ids: vec![17, 18] },
            group(12),
            Rec::Group { style: 0, elements: 13, xform: 0, clip: true },
            Rec::Pairs { parent: 0, pairs: vec![(20, 19)] },
            rect(16, [0.0, 0.0, 9.0, 9.0]),
            rect(3, [1.0, 1.0, 5.0, 5.0]),
            rect(11, [0.0, 0.0, 9.0, 9.0]),
            Rec::Str("contents".into()),
        ]);
        file.names[19] = "MName".into();
        drawn_the_same_after_the_tile(&file, 17);
    }

    #[test]
    fn a_nested_tile_costs_the_shapes_that_share_it_no_more_work() {
        // Group 11 holds the black square `squares` times. Square 14 is filled with that tile, and
        // square 17 with a tile of square 14. Group 19 holds square 17 `shapes` times.
        let work = |squares: usize, shapes: usize| {
            let file = tile_file(vec![
                Rec::List { ids: vec![5; squares] },
                group(10),
                Rec::Fill(FillRec::Tile(rec(11))),
                Rec::Pairs { parent: 0, pairs: vec![(2, 12)] },
                rect(13, [0.0, 0.0, 9.0, 9.0]),
                Rec::Fill(FillRec::Tile(rec(14))),
                Rec::Pairs { parent: 0, pairs: vec![(2, 15)] },
                rect(16, [0.0, 0.0, 9.0, 9.0]),
                Rec::List { ids: vec![17; shapes] },
                group(18),
            ]);
            let budget = 1_000;
            let mut builder = Builder::new(&file, &Limits { max_items: budget, ..Limits::default() });
            // Square 17 is in a tile of its own too, so it is looked up in the tile it is filled with.
            filled(&mut builder, rec(17), false).expect("a tile");
            let drawn = builder.one(19, FLIP).expect("within the budgets");
            assert_eq!(drawn.iter().map(tiles_deep).sum::<usize>(), 2);
            budget - builder.budget
        };
        // Each square takes one unit in the list and one when it is read.
        assert_eq!(work(41, 2) - work(1, 2), 80, "more squares in the innermost tile");
        assert_eq!(work(1, 41) - work(1, 1), 80, "more shapes with the tile");
    }

    #[test]
    fn a_kept_tile_is_made_again_inside_an_object_of_a_tile_in_it() {
        // Group 14 holds the black square and square 15, which is filled with the art of group 18.
        // Group 18 holds the black square and square 19, which is filled with the art of group 14.
        let file = tile_file(vec![
            Rec::Fill(FillRec::Tile(rec(18))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 10)] },
            Rec::List { ids: vec![5, 15] },
            Rec::Fill(FillRec::Tile(rec(14))),
            group(12),
            rect(11, [0.0, 0.0, 9.0, 9.0]),
            Rec::Pairs { parent: 0, pairs: vec![(2, 13)] },
            Rec::List { ids: vec![5, 19] },
            group(17),
            rect(16, [0.0, 0.0, 9.0, 9.0]),
        ]);
        drawn_the_same_after_the_tile(&file, 18);
    }

    /// Eight groups hold eight squares each, filled with the art of the next group, and the last
    /// group leads back to the first. Building every tile again for each square takes millions of
    /// visits.
    #[test]
    fn tiles_in_a_ring_are_not_built_again_for_each_shape() {
        let groups = 8u32;
        let id = |group: u32, record: u32| 10 + 5 * (group % groups) + record;
        let recs = (0..groups).flat_map(|g| {
            [
                Rec::Fill(FillRec::Tile(rec(id(g + 1, 4)))),
                Rec::Pairs { parent: 0, pairs: vec![(2, id(g, 0))] },
                rect(id(g, 1), [0.0, 0.0, 9.0, 9.0]),
                Rec::List { ids: [vec![5], vec![id(g, 2); 8]].concat() },
                group(id(g, 3)),
            ]
        });
        let file = tile_file(recs.collect());
        let mut builder = Builder::new(&file, &Limits { max_items: 1_000, ..Limits::default() });
        let (tile, _) = filled(&mut builder, rec(id(0, 4)), false).expect("a tile");
        assert_eq!(tile.bounds, [0.0, -44.0, 34.0, 0.0], "all its squares");
        assert_eq!(tile.items.iter().map(tiles_deep).sum::<usize>(), 7, "one tile for each of the other groups");
        assert!(builder.notes.contains_key("cyclic or deeply nested objects were left out"), "{:?}", builder.notes);
    }

    #[test]
    fn a_tile_cut_short_is_used_again_only_where_the_reason_is_still_around_it() {
        let cut = Cut { at: 1, id: 7, base: 3 };
        assert!(cut.applies(&[5, 7, 9]));
        assert!(cut.applies(&[5, 7, 8, 9]), "deeper in the same object");
        assert!(!cut.applies(&[5, 7]), "there is more room here");
        assert!(!cut.applies(&[5, 6, 9]), "another object is there");
        assert!(!cut.applies(&[]));
    }

    #[test]
    fn a_tile_with_text_takes_its_size_from_the_frame_with_a_warning() {
        let size = |id, value: u32| crate::records::Prop { kind: 0, id, num: value << 16 };
        let text = crate::records::TextRec { xform: 0, text: 12, attrs: 0, props: vec![size(0x140C, 60), size(0x131C, 20)] };
        let file = tile_file(vec![
            Rec::Str("Ink".into()),
            Rec::Paragraph(crate::records::ParaRec { block: 10, runs: vec![] }),
            Rec::Story { paras: vec![11] },
            Rec::Text(text),
            Rec::List { ids: vec![5, 13] },
            group(14),
        ]);
        let mut builder = Builder::new(&file, &Limits::default());
        let (tile, _) = filled(&mut builder, rec(15), false).expect("a tile");
        assert_eq!([tile.bounds[0], tile.bounds[2]], [0.0, 60.0], "the frame is wider than the square");
        assert!(builder.notes.contains_key("the size of a tile with text in it was taken from the text's frame"), "{:?}", builder.notes);
    }

    #[test]
    fn text_that_lost_its_path_does_not_stretch_a_tile() {
        let text = crate::records::TextRec { xform: 0, text: 12, attrs: 0, props: vec![] };
        let mut file = tile_file(vec![
            Rec::Str("Ink".into()),
            Rec::Paragraph(crate::records::ParaRec { block: 10, runs: vec![] }),
            Rec::Story { paras: vec![11] },
            Rec::Text(text),
            Rec::List { ids: vec![5, 13] },
            group(14),
            envelope(15),
        ]);
        file.names[12] = "TFOnPath".into();
        let mut builder = Builder::new(&file, &Limits::default());
        builder.corner = Some([300.0, 50.0]);
        let (tile, _) = filled(&mut builder, rec(15), false).expect("a tile");
        assert_eq!(tile.bounds, [30.0, -44.0, 34.0, -40.0], "the square alone");
        let left_out = "text whose path could not be read was left out of a tile fill";
        assert_eq!(builder.notes.get(left_out), Some(&1), "{:?}", builder.notes);
        // An envelope in a tile has no page to put the text on either.
        let (tile, _) = filled(&mut builder, rec(16), false).expect("a tile");
        for (side, wanted) in tile.bounds.iter().zip([50.0, -90.0, 150.0, -10.0]) {
            assert!((side - wanted).abs() < 1e-6, "the corners of the envelope: {:?}", tile.bounds);
        }
        assert!(!has_text(&tile.items), "{:?}", tile.items);
        assert_eq!(builder.notes.get(left_out), Some(&2), "{:?}", builder.notes);
        assert!(!builder.notes.contains_key(PATHLESS_TEXT), "{:?}", builder.notes);
        // The same text on the page still goes to the page's corner.
        let text = builder.one(13, FLIP).expect("within the budgets");
        assert!(matches!(text.as_slice(), [Item::Text(t)] if t.x == 300.0), "{text:?}");
    }

    #[test]
    fn text_that_a_tile_leaves_out_of_a_clip_group_warns_and_takes_no_copy_of_the_clipping_path() {
        let text = crate::records::TextRec { xform: 0, text: 12, attrs: 0, props: vec![] };
        // The clip group 15 holds the black square and two texts, clipped by the black square.
        let mut file = tile_file(vec![
            Rec::Str("Ink".into()),
            Rec::Paragraph(crate::records::ParaRec { block: 10, runs: vec![] }),
            Rec::Story { paras: vec![11] },
            Rec::Text(text),
            Rec::List { ids: vec![5, 5, 13, 13] },
            Rec::Group { style: 0, elements: 14, xform: 0, clip: true },
        ]);
        file.names[12] = "TFOnPath".into();
        // The clipping path and the square have four sides each, and there is no room for another path.
        let mut builder = Builder::new(&file, &Limits { max_geometry: 8, ..Limits::default() });
        let (tile, _) = filled(&mut builder, rec(15), false).expect("a tile");
        assert_eq!(builder.geometry, 0);
        assert!(!has_text(&tile.items), "{:?}", tile.items);
        let left_out = "text whose path could not be read was left out of a tile fill";
        assert_eq!(builder.notes.get(left_out), Some(&2), "{:?}", builder.notes);
    }

    #[test]
    fn the_stored_paths_stand_in_for_text_that_a_tile_leaves_out_of_a_blend() {
        let text = crate::records::TextRec { xform: 0, text: 12, attrs: 0, props: vec![] };
        // Blend 18 goes from text 13 to square 5, and list 16 holds the path of the text.
        let mut file = tile_file(vec![
            Rec::Str("Ink".into()),
            Rec::Paragraph(crate::records::ParaRec { block: 10, runs: vec![] }),
            Rec::Story { paras: vec![11] },
            Rec::Text(text),
            rect(3, [10.0, 10.0, 20.0, 20.0]),
            Rec::List { ids: vec![13, 5] },
            Rec::List { ids: vec![14] },
            Rec::List { ids: vec![5] },
            Rec::Blend { lists: [15, 16, 17], steps: Some(3) },
        ]);
        file.names[12] = "TFOnPath".into();
        let mut builder = Builder::new(&file, &Limits::default());
        let (tile, _) = filled(&mut builder, rec(18), false).expect("a tile");
        assert_eq!(tile.bounds, [10.0, -44.0, 34.0, -10.0], "both squares: {:?}", tile.items);
    }

    #[test]
    fn art_left_out_of_a_tile_does_not_count_for_the_shapes_filled_with_it() {
        let file = tile_file(vec![
            // 12 is a tile that lacks a movie, and square 15 is filled with it.
            Rec::Movie,
            Rec::List { ids: vec![5, 10] },
            group(11),
            Rec::Fill(FillRec::Tile(rec(12))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 13)] },
            rect(14, [0.0, 0.0, 9.0, 9.0]),
            Rec::List { ids: vec![15, 15] },
            Rec::Blend { lists: [16, 0, 0], steps: Some(3) },
            envelope(15),
        ]);
        for id in [17, 18] {
            let mut builder = Builder::new(&file, &Limits::default());
            let shown = builder.one(id, FLIP).expect("within the budgets");
            let shape = match shown.as_slice() {
                [Item::Blend { ends, steps: 3 }] if id == 17 => &ends[0],
                [shape] if id == 18 => shape,
                _ => panic!("{id}: {shown:?}"),
            };
            assert!(matches!(shape, Item::Path(path) if matches!(path.fill, Fill::Tile { .. })), "{id}: {shape:?}");
            assert!(builder.notes.contains_key("placed Flash movies were left out"), "{id}: {:?}", builder.notes);
            assert!(!builder.notes.keys().any(|note| note.contains("fitted without art")), "{id}: {:?}", builder.notes);
        }
    }

    /// How many tiles are nested in the fill of `item`.
    fn tiles_deep(item: &Item) -> usize {
        match item {
            Item::Path(path) => match &path.fill {
                Fill::Tile { tile, .. } => 1 + tile.items.iter().map(tiles_deep).max().unwrap_or(0),
                _ => 0,
            },
            Item::Group(kids) => kids.iter().map(tiles_deep).max().unwrap_or(0),
            other => panic!("{other:?}"),
        }
    }

    /// Each square is filled with a tile made of the square before it. The squares are drawn from
    /// the innermost out, so every tile is already kept when the next one uses it.
    #[test]
    fn a_chain_of_kept_tiles_stops_at_the_depth_cap() {
        let links = 100u32;
        let mut recs = Vec::new();
        let mut inner = 5;
        for _ in 0..links {
            let first = 10 + u32::try_from(recs.len()).unwrap();
            recs.extend([
                Rec::Fill(FillRec::Tile(rec(inner))),
                Rec::Pairs { parent: 0, pairs: vec![(2, first)] },
                rect(first + 1, [0.0, 0.0, 9.0, 9.0]),
            ]);
            inner = first + 2;
        }
        let file = tile_file(recs);
        let mut builder = Builder::new(&file, &Limits::default());
        let depths: Vec<usize> =
            (0..links).map(|i| builder.one(12 + 3 * i, IDENTITY).expect("within the budgets").iter().map(tiles_deep).sum()).collect();
        assert_eq!(depths[..3], [1, 2, 3]);
        let cap = usize::from(builder.depth_cap);
        assert!(depths.iter().max().is_some_and(|&deepest| deepest < cap), "{depths:?}");
        assert!(builder.notes.contains_key("cyclic or deeply nested objects were left out"), "{:?}", builder.notes);
    }

    #[test]
    fn a_tile_shared_by_many_shapes_is_built_once() {
        let file = tile_file(vec![]);
        let mut builder = Builder::new(&file, &Limits { max_geometry: 8, ..Limits::default() });
        for _ in 0..50 {
            assert!(filled(&mut builder, rec(8), false).is_some());
        }
        assert_eq!(builder.geometry, 0, "two rectangles of four sides");
    }

    #[test]
    fn a_blend_in_a_tile_does_not_take_the_steps_from_a_blend_of_shapes_filled_with_it() {
        let blend = |list| Rec::Blend { lists: [list, 0, 0], steps: Some(3) };
        let file = tile_file(vec![
            // 13 is a tile whose art is blend 12, between the black square and square 10.
            rect(3, [50.0, 40.0, 54.0, 44.0]),
            Rec::List { ids: vec![5, 10] },
            blend(11),
            group(17),
            Rec::Fill(FillRec::Tile(rec(13))),
            Rec::Pairs { parent: 0, pairs: vec![(2, 14)] },
            rect(15, [0.0, 0.0, 9.0, 9.0]),
            Rec::List { ids: vec![12] },
            Rec::List { ids: vec![16, 16] },
            blend(18),
        ]);
        let mut builder = Builder::new(&file, &Limits::default());
        builder.base = Some(FLIP);
        for turn in ["built", "kept"] {
            let shown = builder.one(19, FLIP).expect("within the budgets");
            let [Item::Blend { ends, steps: 3 }] = shown.as_slice() else { panic!("{turn}: {shown:?}") };
            let Item::Path(end) = &ends[0] else { panic!("{turn}: {ends:?}") };
            let Fill::Tile { tile, .. } = &end.fill else { panic!("{turn}: {:?}", end.fill) };
            assert_eq!(tile.bounds, [30.0, -44.0, 54.0, -40.0], "{turn}: the box goes around both squares");
        }
        assert!(builder.notes.is_empty(), "{:?}", builder.notes);
    }

    #[test]
    fn the_art_of_a_tile_on_a_mask_keeps_its_content_fills() {
        // Shape 11 is filled with the drawing 5 through the `contents` property 13.
        let mut file = tile_file(vec![Rec::Pairs { parent: 0, pairs: vec![(12, 5)] }, rect(10, [0.0, 0.0, 9.0, 9.0]), Rec::Str("contents".into())]);
        file.names[11] = "MName".into();
        let mut builder = Builder::new(&file, &Limits::default());
        builder.mask_only = true;
        let (tile, _) = filled(&mut builder, rec(11), false).expect("a tile");
        assert!(matches!(tile.items.as_slice(), [Item::ClipGroup { .. }]), "{:?}", tile.items);
        assert!(builder.mask_only, "the shape is still a mask");
    }

    #[test]
    fn the_paint_of_a_clipping_path_is_enough_to_draw_a_tile() {
        let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        let square = |fill, width: Option<f64>| {
            let stroke = width.map(|width| Stroke { color: black, width, dash: vec![], start_arrow: None, end_arrow: None });
            Path { subpaths: vec![rect_sub([0.0, 0.0, 9.0, 9.0], 0.0, 0.0).unwrap()], even_odd: false, fill, stroke }
        };
        for (fill, width, drawn) in
            [(Fill::None, None, false), (Fill::None, Some(0.0), false), (Fill::None, Some(1.0), true), (Fill::Solid(black), None, true)]
        {
            let shape = square(fill, width);
            assert_eq!(has_drawable(&[Item::Path(shape.clone())]), drawn, "{shape:?}");
            let clipped = Item::ClipGroup { clip: shape, children: vec![Item::Path(square(Fill::None, None))] };
            assert_eq!(has_drawable(std::slice::from_ref(&clipped)), drawn, "{clipped:?}");
        }
    }

    #[test]
    fn the_box_of_clipped_art_text_and_images_is_what_they_cover() {
        let square = |b| Path { subpaths: vec![rect_sub(b, 0.0, 0.0).unwrap()], even_odd: false, fill: Fill::None, stroke: None };
        let clipped = Item::ClipGroup { clip: square([1.0, 1.0, 3.0, 4.0]), children: vec![Item::Path(square([0.0, 0.0, 90.0, 90.0]))] };
        assert_eq!(items_box(&[clipped]), Some(Rect::new(1.0, 1.0, 3.0, 4.0)));
        let file = ImageFile::Stored(Arc::new(vec![]));
        let image =
            Item::Image(Image { origin: [5.0, 5.0], right: [0.0, 4.0], down: [-2.0, 0.0], size: [4.0, 2.0], color: None, transparent: false, file });
        assert_eq!(items_box(std::slice::from_ref(&image)), Some(Rect::new(3.0, 5.0, 5.0, 9.0)));
        let text = Text { x: 10.0, y: 0.0, width: 6.0, height: 2.0, axes: [2.0, 0.0, 0.0, 1.0], runs: vec![], path: None, baseline: None };
        assert_eq!(text_box(&text), Some(Rect::new(10.0, 0.0, 22.0, 2.0)));
        assert_eq!(items_box(&[image, Item::Text(text)]), Some(Rect::new(3.0, 0.0, 22.0, 9.0)));
        assert_eq!(items_box(&[Item::Group(vec![])]), None);
    }
}
