//! The tiles of an overprinting pattern fill.
//!
//! On the canvas a tile's objects cover each other, and the finished tiling overprints what is below
//! the fill. PostScript has no groups to hold a tile in, and in the graphics state of the fill every
//! object overprints: where two of them overlap, both print. So an object is drawn outside the area of
//! each object that covers it, in its own tile and in the tiles painted later. Where the fill shows an
//! object that covers another and has no outline to cut by, the tiles knock out, with a warning.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Vec2};
use kurbo::Shape;
use vectorcraft_brush::Colorization;
use vectorcraft_color::{BlendMode, Color, GradientKind, Paint};
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::overprint::is_white;
use vectorcraft_doc::pattern::{MAX_COMPARED_TILE_OBJECTS, MAX_SEARCHED_TILE_LEVELS, MAX_SEARCHED_TILE_OBJECTS, touching_tile_objects};
use vectorcraft_doc::{AppearanceItem, Dash, ImageObject, Node, NodeKind, PatternDef, StrokeLayer, TextObject};
use vectorcraft_effects::stroke::{self, WrittenShape};

use super::{MAX_NEST, Scene, TOO_LARGE, clip_op, push_dash};

/// The warning for an overprinting pattern whose tiles knock out.
pub(super) const TILES_KNOCK_OUT: &str = concat!(
    "some overprinting patterns knock out what is below them: objects in their tiles are covered by type, images, patterns, brushes, ",
    "hairline strokes, live art, clipped art or see-through gradients, are type in several paints, or are too many"
);

/// The most segments the cuts of one pattern fill hold, over all of its tiles.
const MAX_CUT_ELEMENTS: usize = 1 << 20;
/// The most pairs of pieces checked for cuts in one pattern fill.
const MAX_CUT_COMPARISONS: usize = 1 << 24;
/// The most arrangements of neighboring tiles a tiling is looked at for: one for a grid, one for each
/// row or column of a brick or hex tiling that repeats, and those at the edges of the fill.
const MAX_ARRANGEMENTS: usize = 256;
/// The most places in one tile where two pieces can print in each other, kept to look for in the fill.
const MAX_UNCUT: usize = 1 << 12;
/// How far a line of one device pixel can print from its path, in points: a pixel at 72 per inch.
const HAIRLINE: f64 = 1.0;
/// The most tiles, pieces, anchors and segments of cuts that a scene keeps for the pattern fills inside tiles.
const MAX_KNOWN_CUTS: usize = 1 << 20;

/// How the tiles of a pattern fill are drawn.
#[derive(Clone)]
pub(super) enum TileCuts {
    /// As they are, in the overprint state of the fill.
    Apart,
    /// With their objects cut out of one another.
    Cut(Rc<CutTiles>),
    /// With overprinting off.
    Mixed,
}

/// What [`Scene::tile_cuts`] depends on in a scene: the address of the pattern, the bits of how it is
/// placed on the page but for where, of the fill's bounds and of the tiles' offsets, the symbols around it,
/// whether tiles on a plate leave art out, and whether a brush stroke around it overprints.
#[derive(PartialEq, Eq, Hash)]
struct CutsKey {
    def: usize,
    placed: [u64; 4],
    area: [u64; 4],
    offsets: Vec<[u64; 2]>,
    nest: u32,
    keeps_below: bool,
    brush_overprints: bool,
}

/// The cuts found for the pattern fills in the tiles of others: each outer tile holds the same ones.
#[derive(Default)]
pub(super) struct KnownCuts {
    found: HashMap<CutsKey, TileCuts>,
    /// What `found` holds, counted as for [`MAX_KNOWN_CUTS`].
    size: usize,
    /// How many times the art of a pattern was searched for cuts.
    #[cfg(test)]
    pub(super) searches: usize,
}

impl KnownCuts {
    /// Keeps `cuts`, in place of all others where there is no room left, unless [`CutTiles::size`] can't
    /// tell what they hold.
    fn keep(&mut self, key: CutsKey, cuts: &TileCuts) {
        let held = match cuts {
            TileCuts::Cut(tiles) => tiles.size(),
            TileCuts::Apart | TileCuts::Mixed => Some(1),
        };
        let Some(size) = held.map(|held| held + key.offsets.len()) else { return };
        if size > MAX_KNOWN_CUTS {
            return;
        }
        if self.size + size > MAX_KNOWN_CUTS {
            self.found.clear();
            self.size = 0;
        }
        self.size += size;
        self.found.insert(key, cuts.clone());
    }
}

/// The objects of a pattern's tile, and what of each is left out in each tile.
pub(super) struct CutTiles {
    pieces: Pieces,
    arrangements: Vec<Arrangement>,
    /// The arrangement of each tile, as an index into `arrangements`.
    of: Vec<usize>,
}

impl CutTiles {
    /// How many tiles, pieces, anchors and segments this holds, `None` with an object other than a path in
    /// flat colors or patterns, or with a dashed stroke, a width profile, brush options or effects.
    fn size(&self) -> Option<usize> {
        if !self.pieces.lossy.is_empty() {
            return None;
        }
        let arranged = |a: &Arrangement| a.later.len() + a.cut.cuts.len() + a.cut.elements + a.cut.uncut.len();
        let arrangements: usize = self.arrangements.iter().map(arranged).sum();
        self.pieces.pieces.iter().try_fold(self.of.len() + arrangements, |size, piece| Some(size + piece.size()?))
    }
}

/// The other tiles whose art reaches the tile at `offset`, reused a whole number of periods away.
struct Neighbors {
    offset: Vec2,
    /// Each neighbor's shift and the number of its pieces that reach the tile's art.
    around: Vec<(Vec2, usize)>,
}

/// The tiles of the fill painted over a tile.
struct Arrangement {
    /// The [`Neighbors`] of the tile, by index.
    neighbors: usize,
    /// Shifts of the neighbors that the fill draws above the tile, in paint order.
    later: Vec<Vec2>,
    cut: Cuts,
}

/// What of the pieces of a tile is left out.
struct Cuts {
    /// For each piece, the even-odd clips to what lies outside the pieces that cover it.
    cuts: Vec<Vec<BezPath>>,
    /// How many segments `cuts` holds.
    elements: usize,
    /// Where two pieces print in each other because the upper one has no outline to cut by, or one piece
    /// does in itself ([`Piece::tangled`]).
    uncut: Vec<Rect>,
}

/// A clipping path and the rule it clips by.
type Clip = (BezPath, FillRule);

/// One fill or stroke of a path, or one type object, image or live object, in the space of the pattern's
/// art.
struct Piece {
    node: Node,
    /// Symbols around the object, as [`Scene::node`] counts them.
    nest: u32,
    /// The clipping paths around it, outermost first.
    clips: Vec<Arc<Clip>>,
    /// The box of what it paints.
    area: Rect,
    /// Whether it mixes with or knocks out what is below it whatever covers what: it overprints on its
    /// own, or is white that [`Scene::draw_solid`] knocks out.
    settled: bool,
    /// Whether it paints all of its area on a plate, white where it has none of the ink, so that what it
    /// covers needs no cut.
    opaque: bool,
    /// Its paint when it is one solid color.
    solid: Option<Paint>,
    /// Whether that color is left out on a plate ([`Scene::leaves_ink`]). White that knocks out can have
    /// the same paint.
    left_out: bool,
    /// Whether its own objects cover each other, or can, in different colors, without cuts between them.
    tangled: bool,
    /// Whether the fill shows a part of it in some tile. What it leaves out covers nothing, and nothing
    /// covers it.
    seen: bool,
}

impl Piece {
    /// [`CutTiles::size`] of this piece.
    fn size(&self) -> Option<usize> {
        let mut size = self.clips.iter().map(|clip| clip.0.elements().len()).sum::<usize>();
        let short = |i: &AppearanceItem| {
            let lists = matches!(i, AppearanceItem::Stroke(st) if st.dash.is_some() || st.profile.is_some() || !st.brush_options.is_empty());
            !lists && i.effects().is_empty() && !matches!(i.paint(), Paint::Gradient(_))
        };
        let mut plain = true;
        self.node.walk(&mut |n| {
            plain &= matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                && n.extras().mask.is_none()
                && n.appearance.effects.is_empty()
                && n.appearance.items.iter().all(short);
            size += 1 + n.appearance.items.len() + n.own_anchors();
        });
        plain.then_some(size)
    }

    /// Would this piece, moved by `shift`, mix its inks with those of `below`, which it covers?
    /// `touching` is how far they reach into each other before they overlap.
    fn covers(&self, below: &Piece, shift: Vec2, touching: f64) -> bool {
        if !(self.seen && below.seen) {
            return false;
        }
        // A color that is left out doesn't cover the white below it, which would hide what is below the tile.
        let one_color = self.solid.is_some() && self.solid == below.solid && (below.left_out || !self.left_out);
        !self.settled && !self.opaque && !one_color && share_area(self.area + shift, below.area, touching)
    }
}

/// The objects found in a pattern's art, in paint order.
#[derive(Default)]
struct Pieces {
    pieces: Vec<Piece>,
    /// Groups and symbol instances whose look EPS can't hold.
    lossy: Vec<Node>,
    visited: usize,
}

impl Pieces {
    /// Counts `objects` more, `None` past the limit.
    fn visit(&mut self, objects: usize) -> Option<()> {
        self.visited = self.visited.saturating_add(objects);
        (self.visited <= MAX_SEARCHED_TILE_OBJECTS).then_some(())
    }

    /// Adds `piece`, `None` past the limit.
    fn add(&mut self, mut piece: Piece) -> Option<()> {
        for clip in &piece.clips {
            piece.area = piece.area.intersect(clip.0.bounding_box());
        }
        self.pieces.push(piece);
        (self.pieces.len() <= MAX_COMPARED_TILE_OBJECTS).then_some(())
    }

    /// Does a piece reach more than `touching` over another color?
    fn mixes(&self, touching: f64) -> bool {
        let covers = |(i, above): (usize, &Piece)| self.pieces.iter().take(i).any(|below| above.covers(below, Vec2::ZERO, touching));
        self.pieces.iter().enumerate().any(covers)
    }

    /// Keeps the container `n` for the warnings of its look.
    fn note(&mut self, n: &Node) {
        if n.opacity < 1.0 || n.blend != BlendMode::Normal || n.extras().mask.is_some() || !n.appearance.effects.is_empty() {
            self.lossy.push(n.clone());
        }
    }
}

/// Where the walk through a pattern's art is.
#[derive(Clone, Copy)]
struct Depth {
    /// Groups and symbols around the object.
    level: usize,
    /// Symbols around it, as [`Scene::node`] counts them.
    nest: u32,
    /// Whether the object is drawn though it is hidden: the art of a symbol.
    forced: bool,
    /// Whether the object is brush art that is left out on the plates without its ink, so that it isn't
    /// [`Piece::opaque`].
    leaves: bool,
}

impl Depth {
    fn deeper(self) -> Self {
        Self { level: self.level + 1, forced: false, ..self }
    }
}

/// Do `a` and `b` reach more than `touching` into each other?
fn share_area(a: Rect, b: Rect, touching: f64) -> bool {
    let shared = a.intersect(b);
    shared.width() > touching && shared.height() > touching
}

/// The path that [`Scene::shape`] paints for path or compound path `n`.
fn written_path(n: &Node) -> Option<Clip> {
    let (path, rule) = match &n.kind {
        NodeKind::Path { path, rule, .. } => (path.to_bezpath(), *rule),
        NodeKind::Compound { children, rule } => {
            let mut path = BezPath::new();
            for p in children.iter().filter_map(|c| c.path_data()) {
                path.extend(p.to_bezpath());
            }
            (path, *rule)
        }
        _ => return None,
    };
    (!path.elements().is_empty()).then_some((path, rule))
}

/// Whether [`Scene::shape`] draws row `i`.
fn draws(i: &AppearanceItem) -> bool {
    let width = !matches!(i, AppearanceItem::Stroke(st) if !(st.width > 0.0 && st.width.is_finite()));
    let paint = i.paint();
    let clear = matches!(paint, Paint::Gradient(g) if g.contour().is_some() && g.has_only_transparent_stops());
    i.visible() && i.opacity() > 0.0 && width && !paint.is_none() && !clear
}

/// Does `p` paint all of the area it fills?
fn fills_its_area(p: &Paint) -> bool {
    match p {
        Paint::Solid { .. } => true,
        Paint::Gradient(g) => {
            !matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour) && g.gradient.stops.iter().all(|s| s.opacity >= 1.0)
        }
        _ => false,
    }
}

/// Is `d` a whole number of periods `period`?
fn whole_periods(d: Vec2, period: (f64, f64)) -> bool {
    [d.x / period.0, d.y / period.1].iter().all(|v| (v - v.round()).abs() <= 1e-6)
}

/// Tile offset `o` in 1024ths of `period`, the same for a tile found from another one's offset.
fn tile_index(o: Vec2, period: (f64, f64)) -> (i64, i64) {
    ((o.x / period.0 * 1024.0).round() as i64, (o.y / period.1 * 1024.0).round() as i64)
}

impl Scene<'_> {
    /// How the tiles of `def`, placed by `paint_xf`, are drawn at `offsets` in a fill with the bounds
    /// `area`. Only the tiles of an overprinting fill need a cut; on a plate every paint is opaque. For a fill
    /// in another pattern's tile, found once for all of those tiles.
    pub(super) fn tile_cuts(&mut self, def: &PatternDef, paint_xf: Affine, offsets: &[Vec2], area: Rect) -> TileCuts {
        let Some(&first) = offsets.first() else { return TileCuts::Apart };
        if !self.overprinting || (self.plate && !self.tiles_keep_below) {
            return TileCuts::Apart;
        }
        let area = def.surely_in(paint_xf.inverse().transform_rect_bbox(area));
        let key = (self.pattern_depth > 0).then(|| self.cuts_key(def, paint_xf, offsets, area));
        if let Some(cuts) = key.as_ref().and_then(|key| self.known_cuts.found.get(key)) {
            return cuts.clone();
        }
        #[cfg(test)]
        {
            self.known_cuts.searches += 1;
        }
        let placed = self.placed;
        self.placed = placed * paint_xf * def.instance_xf(first);
        let mut found = Pieces::default();
        let depth = Depth { level: 0, nest: self.nest, forced: false, leaves: false };
        let known = def.art.iter().try_for_each(|n| self.find_pieces(n, &[], depth, &mut found));
        let cuts = known.and_then(|()| self.arrange(def, found, offsets, area)).unwrap_or(TileCuts::Mixed);
        self.placed = placed;
        if let Some(key) = key {
            self.known_cuts.keep(key, &cuts);
        }
        cuts
    }

    /// What the cuts of the tiles of `def` depend on, placed by `paint_xf` at `offsets` in a fill with the
    /// bounds `area` in pattern space.
    fn cuts_key(&self, def: &PatternDef, paint_xf: Affine, offsets: &[Vec2], area: Rect) -> CutsKey {
        let [a, b, c, d, _, _] = (self.placed * paint_xf).as_coeffs();
        CutsKey {
            def: std::ptr::from_ref(def).addr(),
            placed: [a, b, c, d].map(f64::to_bits),
            area: [area.x0, area.y0, area.x1, area.y1].map(f64::to_bits),
            offsets: offsets.iter().map(|o| [o.x.to_bits(), o.y.to_bits()]).collect(),
            nest: self.nest,
            keeps_below: self.tiles_keep_below,
            brush_overprints: self.brush_overprints,
        }
    }

    /// Adds what [`Self::node`] draws for `n` inside `clips` to `found`. `None` for art whose own objects
    /// may overlap and past the limits.
    fn find_pieces(&self, n: &Node, clips: &[Arc<Clip>], depth: Depth, found: &mut Pieces) -> Option<()> {
        if !(n.visible || depth.forced) || n.is_template() || n.is_guide() || n.opacity.is_nan() || n.opacity <= 0.0 {
            return Some(());
        }
        found.visit(1)?;
        if depth.level > MAX_SEARCHED_TILE_LEVELS {
            return None;
        }
        match &n.kind {
            NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
                found.note(n);
                children.iter().try_for_each(|c| self.find_pieces(c, clips, depth.deeper(), found))
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                found.note(n);
                self.find_clipped(children, clips, depth.deeper(), found)
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let doc = self.doc;
                let Some(sym) = doc.symbols.iter().find(|s| &s.name == symbol).filter(|_| depth.nest < MAX_NEST) else { return Some(()) };
                found.visit(sym.art.count())?;
                let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
                let Some(art) = doc.place_symbol_art(symbol, &art, *xf) else { return Some(()) };
                found.note(n);
                self.find_pieces(&art, clips, Depth { level: depth.level + 1, nest: depth.nest + 1, forced: true, leaves: depth.leaves }, found)
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => self.find_rows(n, (clips, depth), found),
            NodeKind::Text(t) => self.find_type(n, t, (clips, depth), found),
            NodeKind::Image(im) if !n.is_distorted_image() => {
                let Some(area) = n.visual_bounds_with(&self.symbols) else { return Some(()) };
                let settled = self.settles_image(n, im);
                found.add(Piece {
                    node: shown(n),
                    nest: depth.nest,
                    clips: clips.to_vec(),
                    area,
                    settled,
                    opaque: self.plate,
                    solid: None,
                    left_out: false,
                    tangled: false,
                    seen: true,
                })
            }
            // Live art, distorted images included.
            _ => {
                let written = vectorcraft_effects::WrittenArt { clear: false, masks: false, ..Default::default() };
                let (art, _) = vectorcraft_effects::expand_with_undistorted_copies(self.doc, n, written, self.placed);
                let members: Vec<&Node> = art.children().into_iter().flatten().map(|c| &**c).collect();
                self.find_whole((shown(n), clips, false), &members, depth.deeper(), depth.nest, found)
            }
        }
    }

    /// Adds `node`, which draws `members`, as one piece inside `clips`, [`Piece::tangled`] when the members
    /// need cuts of their own. `settled` is [`Piece::settled`].
    fn find_whole(
        &self,
        (node, clips, settled): (Node, &[Arc<Clip>], bool),
        members: &[&Node],
        member_depth: Depth,
        nest: u32,
        found: &mut Pieces,
    ) -> Option<()> {
        let mut inner = Pieces { visited: found.visited, ..Default::default() };
        members.iter().try_for_each(|m| self.find_pieces(m, &[], member_depth, &mut inner))?;
        found.visited = inner.visited;
        inner.pieces.iter_mut().for_each(|p| p.opaque &= !member_depth.leaves);
        let Some(first) = inner.pieces.first() else { return Some(()) };
        let tangled = inner.pieces.iter().any(|p| p.tangled) || (!settled && inner.mixes(self.touching()));
        let area = inner.pieces.iter().fold(first.area, |area, p| area.union(p.area));
        let same = |p: &Piece| (&p.solid, p.left_out) == (&first.solid, first.left_out);
        let (solid, left_out) = (first.solid.clone().filter(|_| inner.pieces.iter().all(same)), first.left_out);
        let opaque = inner.pieces.iter().all(|p| p.opaque);
        found.add(Piece { node, nest, clips: clips.to_vec(), area, settled, opaque, solid, left_out, tangled, seen: true })
    }

    /// [`Self::find_whole`] of `node`, whose only row is stroke `st` along `path` drawn with `brush`.
    fn find_brushed(
        &self,
        (node, path, st): (Node, &BezPath, &StrokeLayer),
        brush: &vectorcraft_brush::Brush,
        (clips, depth): (&[Arc<Clip>], Depth),
        found: &mut Pieces,
    ) -> Option<()> {
        // All of an overprinting stroke's art overprints there ([`Scene::brush_art`]).
        let settled = self.in_rip && st.overprint;
        // Shades and shifted hues of the plate's gray can be one color where those of the stroke's own paint
        // aren't, and so can its tints where white knocks out.
        let discards = |p: &Paint| self.doc.brush_plate.as_ref().is_some_and(|plate| plate.discards_white(p));
        let own = Some(&st.brush_options).filter(|o| self.tiles_keep_below && !o.is_empty()).and_then(|o| brush.with_stroke_options(o).ok());
        let colorization = own.as_ref().unwrap_or(brush).kind.colorization();
        let by_hue = matches!(colorization, Colorization::TintsAndShades | Colorization::HueShift { .. });
        let by_source = self.tiles_keep_below && (by_hue || discards(&Paint::solid(Color::Gray { k: 0.0 })));
        let given = st.plate_source.as_deref().filter(|_| by_source).map(|p| StrokeLayer { paint: p.clone(), ..st.clone() });
        let mut left = MAX_SEARCHED_TILE_OBJECTS.saturating_sub(found.visited);
        let art = vectorcraft_brush::stroke_pieces_within(self.doc, brush, path, given.as_ref().unwrap_or(st), &mut left);
        if left == 0 {
            return None;
        }
        let art = self.brush_effects.measure(self.doc, art);
        let members: Vec<&Node> = art.iter().collect();
        // On a plate the art without its ink is left out as it is drawn ([`Scene::brush_art`]), so colors of
        // the brush that cover each other need cuts.
        let inside = Depth { nest: depth.nest + 1, leaves: self.tiles_keep_below, ..depth.deeper() };
        let before = found.pieces.len();
        self.find_whole((node, clips, settled), &members, inside, depth.nest, found)?;
        for whole in found.pieces.iter_mut().skip(before) {
            whole.left_out &= !whole.solid.as_ref().is_some_and(discards);
            // Art all in the stroke's own paint is compared with the tile's other art by the plate's.
            if let Some(source) = given.as_ref().map(|given| &given.paint).filter(|source| whole.solid.as_ref() == Some(*source)) {
                whole.left_out = self.leaves_ink(true, &st.paint) && !discards(source);
                whole.solid = Some(st.paint.clone());
            } else if self.tiles_keep_below && (given.is_some() || (brush.has_art() && colorization == Colorization::None)) {
                // A color of the art's own that isn't CMYK can look like one of the plate's grays.
                whole.solid = whole.solid.take().filter(|p| matches!(p, Paint::Solid { color: Color::Cmyk { .. }, .. }));
            }
        }
        Some(())
    }

    /// [`Self::find_pieces`] of the members `children` of a clipping group, as [`Self::clip_group`] draws
    /// them.
    fn find_clipped(&self, children: &[Arc<Node>], clips: &[Arc<Clip>], depth: Depth, found: &mut Pieces) -> Option<()> {
        let Some((clip, mut rest)) = vectorcraft_doc::split_clipping_path(children) else { return Some(()) };
        let paint = clip.clip_paint();
        if let Some(background) = &paint.background {
            self.find_pieces(background, clips, depth, found)?;
        }
        let Some(outline) = vectorcraft_effects::clip_outline(clip) else { return Some(()) };
        let mut inside = clips.to_vec();
        inside.push(Arc::new(outline));
        if let Some(fill) = &paint.fill {
            self.find_pieces(fill, &inside, depth, found)?;
        }
        rest.try_for_each(|c| self.find_pieces(c, &inside, depth, found))?;
        paint.stroke.iter().try_for_each(|stroke| self.find_pieces(stroke, clips, depth, found))
    }

    /// [`Self::find_pieces`] of the fills and strokes of path or compound path `n`.
    fn find_rows(&self, n: &Node, (clips, depth): (&[Arc<Clip>], Depth), found: &mut Pieces) -> Option<()> {
        let Some((path, _)) = written_path(n) else { return Some(()) };
        if n.appearance.keeps_outline() {
            // The file holds the unpainted path, which covers no area.
            let mut node = shown(n);
            node.appearance.items.retain(|i| !draws(i));
            let area = Rect::from_center_size(path.bounding_box().center(), (0.0, 0.0));
            found.add(Piece {
                node,
                nest: depth.nest,
                clips: clips.to_vec(),
                area,
                settled: true,
                opaque: false,
                solid: None,
                left_out: false,
                tangled: false,
                seen: true,
            })?;
        }
        for row in n.appearance.items.iter().filter(|i| draws(i)) {
            let mut node = shown(n);
            node.appearance.items = vec![row.clone()];
            if let AppearanceItem::Stroke(st) = row
                && depth.nest < MAX_NEST
                && let Some(brush) = self.brushes.stroke(self.doc, st)
            {
                self.find_brushed((node, &path, st), &brush, (clips, depth), found)?;
                continue;
            }
            let Some(area) = node.visual_bounds_with(&self.symbols) else { continue };
            let extra = if let AppearanceItem::Stroke(st) = row { self.hairline_reach(&node, st) } else { 0.0 };
            let area = area.inflate(extra, extra);
            let paint = row.paint();
            let settled = self.settles(row.overprint(), paint);
            let solid = matches!(paint, Paint::Solid { .. }).then(|| paint.clone());
            let opaque = self.covers_plate(row.overprint(), paint);
            let left_out = self.leaves_ink(row.overprint() || depth.leaves, paint);
            let clips = clips.to_vec();
            found.add(Piece { node, nest: depth.nest, clips, area, settled, opaque, solid, left_out, tangled: false, seen: true })?;
        }
        Some(())
    }

    /// [`Self::find_pieces`] of type object `n`, which is one piece, [`Piece::tangled`] unless one paint draws
    /// all of it. Its frame or path with paint of its own and its inline graphics are parts of the piece.
    fn find_type(&self, n: &Node, t: &TextObject, (clips, depth): (&[Arc<Clip>], Depth), found: &mut Pieces) -> Option<()> {
        let frame = n.type_path_shape().filter(|shape| shape.appearance.items.iter().any(draws));
        let joined = frame.is_some() || t.runs.iter().any(|r| r.inline.is_some());
        let rows = n.appearance.items.iter().filter(|i| draws(i)).map(|i| (i.overprint(), i.paint()));
        let characters = t.runs.iter().filter(|r| !r.text.is_empty()).flat_map(|r| {
            let stroke = r.style.has_stroke().then_some((r.style.overprint_stroke, &r.style.stroke));
            [Some((r.style.overprint_fill, &r.style.fill)).filter(|(_, p)| !p.is_none()), stroke]
        });
        let mut paints = rows.chain(characters.flatten());
        let first = paints.next();
        let tangled = joined || paints.any(|p| Some(p) != first) || {
            let layout = vectorcraft_text::laid_out(t);
            layout.glyphs.iter().any(|g| g.placed_image().is_some() || g.placed_colour(Affine::IDENTITY).is_some())
        };
        let area = n.visual_bounds_with(&self.symbols).map(|area| {
            let reach = vectorcraft_brush::reach_within(&self.symbols, n)
                + self.brush_effects.reach(&self.symbols, &self.brushes, n)
                + vectorcraft_effects::type_reach_within(&self.symbols, n);
            let hairline = frame.as_ref().map_or(0.0, |shape| self.hairlines_reach(shape)).max(self.type_hairlines_reach(n, t));
            area.inflate(reach + hairline, reach + hairline)
        });
        let (node, nest, clips) = (shown(n), depth.nest, clips.to_vec());
        if tangled {
            let area = area?;
            return found.add(Piece { node, nest, clips, area, settled: false, opaque: false, solid: None, left_out: false, tangled, seen: true });
        }
        let (Some((overprint, paint)), Some(area)) = (first, area) else { return Some(()) };
        let settled = self.settles(overprint, paint);
        let solid = matches!(paint, Paint::Solid { .. }).then(|| paint.clone());
        let opaque = self.covers_plate(overprint, paint);
        let left_out = self.leaves_ink(overprint || depth.leaves, paint);
        found.add(Piece { node, nest, clips, area, settled, opaque, solid, left_out, tangled, seen: true })
    }

    /// The largest [`Self::hairline_reach`] of the strokes that path `node` draws.
    fn hairlines_reach(&self, node: &Node) -> f64 {
        let reach = |i: &AppearanceItem| if let AppearanceItem::Stroke(st) = i { self.hairline_reach(node, st) } else { 0.0 };
        node.appearance.items.iter().filter(|i| draws(i)).map(reach).fold(0.0, f64::max)
    }

    /// The largest [`Self::line_reach`] of the strokes of type object `n`: its own, and those of the characters
    /// of `t`, which are as wide as the type's transform makes them in its narrowest direction.
    fn type_hairlines_reach(&self, n: &Node, t: &TextObject) -> f64 {
        let own =
            n.appearance.items.iter().filter(|i| draws(i)).filter_map(|i| if let AppearanceItem::Stroke(st) = i { Some(st.width) } else { None });
        let narrowest = t.xf.determinant().abs() / max_stretch(t.xf);
        let characters = t.runs.iter().filter(|r| !r.text.is_empty() && r.style.has_stroke()).map(|r| r.style.stroke_width * narrowest);
        own.chain(characters).map(|width| self.line_reach(width, || self.writes_hairline(width))).fold(0.0, f64::max)
    }

    /// [`Self::line_reach`] of stroke `st` of `node`.
    fn hairline_reach(&self, node: &Node, st: &StrokeLayer) -> f64 {
        self.line_reach(st.width, || {
            written_path(node).is_some_and(|(path, rule)| {
                let shape = stroke::for_writer_placed(&path, rule, st, self.placed).shape;
                matches!(shape, WrittenShape::Stroke { width } if self.writes_hairline(width))
            })
        })
    }

    /// How far beyond its box a stroke `width` wide can print: a [`HAIRLINE`] where the file holds it as a line
    /// of one device pixel, else 0. `written_thin`: does the file hold it so? It is asked for a stroke that
    /// isn't thin enough to be one in any case.
    fn line_reach(&self, width: f64, written_thin: impl FnOnce() -> bool) -> f64 {
        let thin = 2.0 * self.touching();
        if width > thin && width * max_stretch(self.placed) > HAIRLINE / 100.0 {
            return 0.0;
        }
        if width > thin && !written_thin() {
            return 0.0;
        }
        // The least that the placement scales any length by.
        let on_page = self.page_xf * self.placed;
        let shrink = on_page.determinant().abs() / max_stretch(on_page);
        let reach = HAIRLINE / shrink;
        if reach.is_finite() { reach.max(thin) } else { thin }
    }

    /// Does a native stroke `width` wide have the width 0 in the file, one device pixel?
    fn writes_hairline(&self, width: f64) -> bool {
        let mut written = String::new();
        crate::ps::push_num_places(&mut written, width, self.places());
        written == "0"
    }

    /// How far two objects of a tile drawn here reach into each other before they overlap.
    fn touching(&self) -> f64 {
        touching_tile_objects(max_stretch(self.placed))
    }

    /// [`Piece::settled`] of a row of `paint` marked to overprint (`overprint`).
    fn settles(&self, overprint: bool, paint: &Paint) -> bool {
        if self.leaves_ink(overprint, paint) {
            return false;
        }
        let knocks_out = self.in_rip && matches!(paint, Paint::Solid { .. }) && !self.overprints(true, paint);
        knocks_out || self.overprints(overprint, paint)
    }

    /// [`Piece::opaque`] of a row of `paint` marked to overprint (`overprint`): not of one that is left out
    /// ([`Self::leaves_ink`]) or that can leave a part of its area.
    fn covers_plate(&self, overprint: bool, paint: &Paint) -> bool {
        let whole = match paint {
            Paint::Gradient(g) => g.gradient.kind != GradientKind::Freeform && !g.gradient.stops.iter().any(|s| is_white(&Paint::solid(s.color))),
            Paint::Pattern { .. } => false,
            _ => true,
        };
        self.plate && whole && !self.leaves_ink(overprint, paint)
    }

    /// [`Piece::settled`] of image `im` of `n`: it draws in its colorize paint and either overprints
    /// or is discarded white that knocks out on its own on an in-RIP page.
    fn settles_image(&self, n: &Node, im: &ImageObject) -> bool {
        let Some(paint @ Paint::Solid { .. }) = n.extras().colorize.as_deref() else { return false };
        if !self.draws_colorized(self.doc.image_blob(&self.doc.shown_image(n, im))) {
            return false;
        }
        let discarded = self.discards_image_white(paint);
        if discarded { self.in_rip } else { n.colorize_overprints() }
    }

    /// Marks which of `pieces` the fill shows, with the bounds `area` in pattern space and tiles of `def` at
    /// `offsets` ([`Piece::seen`]). All that are left count as shown past the limit.
    fn mark_seen(&self, def: &PatternDef, pieces: &mut [Piece], offsets: &[Vec2], area: Rect) {
        let touching = self.touching();
        let mut left = MAX_CUT_COMPARISONS;
        for piece in pieces {
            piece.seen = offsets.iter().any(|&o| {
                left = left.saturating_sub(1);
                left == 0 || share_area(piece.area, area - def.instance_xf(o).translation(), touching)
            });
        }
    }

    /// The cuts of the objects `found` in the tiles of `def` at `offsets`, which are in paint order, for a fill
    /// with the bounds `area` in pattern space. `None` when the fill shows an object that covers another and
    /// has no outline to cut by, and past the limits.
    fn arrange(&self, def: &PatternDef, mut found: Pieces, offsets: &[Vec2], area: Rect) -> Option<TileCuts> {
        let touching = self.touching();
        self.mark_seen(def, &mut found.pieces, offsets, area);
        let seen = found.pieces.iter().filter(|p| p.seen).map(|p| p.area);
        let Some(reach) = seen.reduce(|a, b| a.union(b)) else { return Some(TileCuts::Apart) };
        let covers: Vec<OnceCell<Option<BezPath>>> = found.pieces.iter().map(|_| OnceCell::new()).collect();
        let period = def.period();
        let drawn: HashMap<_, _> = offsets.iter().enumerate().map(|(i, &o)| (tile_index(o, period), i)).collect();
        let (mut tiles, mut arrangements): (Vec<Neighbors>, Vec<Arrangement>) = (vec![], vec![]);
        let (mut of, mut elements) = (Vec::with_capacity(offsets.len()), 0usize);
        let mut comparisons_left = MAX_CUT_COMPARISONS;
        for (position, &offset) in offsets.iter().enumerate() {
            let t = tiles.iter().position(|t| whole_periods(offset - t.offset, period)).unwrap_or(tiles.len());
            if t == tiles.len() {
                if t == MAX_ARRANGEMENTS {
                    return None;
                }
                tiles.push(self.neighbors(def, &found.pieces, reach, offset)?);
            }
            // A brick stagger can wrap into another row even when the neighbor shifts repeat.
            let mut compared = found.pieces.len();
            let mut later = vec![];
            for &(shift, count) in &tiles.get(t)?.around {
                if let Some(&above) = drawn.get(&tile_index(offset + shift, period))
                    && above > position
                {
                    compared += count;
                    if compared > MAX_COMPARED_TILE_OBJECTS {
                        return None;
                    }
                    later.push((above, shift));
                }
            }
            later.sort_unstable_by_key(|&(above, _)| above);
            let later: Vec<Vec2> = later.into_iter().map(|(_, shift)| shift).collect();
            let known = arrangements.iter().position(|a| a.neighbors == t && a.later == later);
            let i = known.unwrap_or(arrangements.len());
            if known.is_none() {
                if i == MAX_ARRANGEMENTS {
                    return None;
                }
                let cut = self.cuts(&found.pieces, (&covers, reach), &later, &mut comparisons_left)?;
                arrangements.push(Arrangement { neighbors: t, later, cut });
            }
            let cut = &arrangements.get(i)?.cut;
            comparisons_left = comparisons_left.checked_sub(cut.uncut.len())?;
            let shown = area - def.instance_xf(offset).translation();
            if cut.uncut.iter().any(|&place| share_area(place, shown, touching)) {
                return None;
            }
            elements = elements.saturating_add(cut.elements);
            if elements > MAX_CUT_ELEMENTS {
                return None;
            }
            of.push(i);
        }
        if elements == 0 {
            return Some(TileCuts::Apart);
        }
        Some(TileCuts::Cut(Rc::new(CutTiles { pieces: found, arrangements, of })))
    }

    /// The other tiles of `def` with `pieces` that reach the art box `reach` of the tile at `offset`.
    /// `None` past the limits.
    fn neighbors(&self, def: &PatternDef, pieces: &[Piece], reach: Rect, offset: Vec2) -> Option<Neighbors> {
        // The art of two tiles can meet only if their offsets differ by at most the art box's width and height.
        // The search uses the tile because a box tested by offsets_covering always contains it.
        let search = def.tile.inflate(reach.width(), reach.height());
        let near = def.offsets_covering(search + def.instance_xf(offset).translation());
        if !near.contains(&offset) {
            return None;
        }
        let touching = self.touching();
        let mut collected = 0;
        let mut around = vec![];
        for shift in near.into_iter().filter(|&o| o != offset).map(|o| o - offset) {
            let over = pieces.iter().filter(|p| p.seen && share_area(p.area + shift, reach, touching)).count();
            if over == 0 {
                continue;
            }
            collected += over;
            if collected > 2 * MAX_COMPARED_TILE_OBJECTS {
                return None;
            }
            around.push((shift, over));
        }
        Some(Neighbors { offset, around })
    }

    /// What of each of `pieces`, whose boxes lie in `reach`, is left out in a tile under the ones `later`
    /// away from it. `covers` holds what [`Self::outside`] gave for each piece so far.
    fn cuts(
        &self,
        pieces: &[Piece],
        (covers, reach): (&[OnceCell<Option<BezPath>>], Rect),
        later: &[Vec2],
        comparisons_left: &mut usize,
    ) -> Option<Cuts> {
        let touching = self.touching();
        let others: Vec<_> = later
            .iter()
            .flat_map(|&shift| pieces.iter().enumerate().filter_map(move |(j, p)| share_area(p.area + shift, reach, touching).then_some((j, shift))))
            .collect();
        let (mut all, mut elements) = (Vec::with_capacity(pieces.len()), 0usize);
        let mut uncut: Vec<Rect> = pieces.iter().filter(|p| p.seen && p.tangled).map(|p| p.area).collect();
        for (i, below) in pieces.iter().enumerate() {
            let own = (i + 1..pieces.len()).map(|j| (j, Vec2::ZERO));
            *comparisons_left = comparisons_left.checked_sub(own.len() + others.len())?;
            let mut cuts = vec![];
            for (j, shift) in own.chain(others.iter().copied()) {
                let piece = pieces.get(j)?;
                if !piece.covers(below, shift, touching) {
                    continue;
                }
                let Some(outside) = covers.get(j)?.get_or_init(|| self.outside(piece, reach)) else {
                    if uncut.len() >= MAX_UNCUT {
                        return None;
                    }
                    uncut.push((piece.area + shift).intersect(below.area));
                    continue;
                };
                elements = elements.saturating_add(outside.elements().len());
                if elements > MAX_CUT_ELEMENTS {
                    return None;
                }
                cuts.push(Affine::translate(shift) * outside);
            }
            all.push(cuts);
        }
        Some(Cuts { cuts: all, elements, uncut })
    }

    /// The even-odd clip to what lies outside `piece`, for the art in `reach` of each tile that overlaps
    /// it. `None` when it has no outline to cut by, or one that can't be verified.
    fn outside(&self, piece: &Piece, reach: Rect) -> Option<BezPath> {
        let row = piece.node.appearance.items.first()?;
        if !piece.clips.is_empty() || !fills_its_area(row.paint()) {
            return None;
        }
        let (path, rule) = written_path(&piece.node)?;
        let (area, rule) = match row {
            AppearanceItem::Fill(_) => (path, rule),
            AppearanceItem::Stroke(st) if st.brush.is_some() || st.path_gradient().is_some() => return None,
            AppearanceItem::Stroke(st) => {
                let st = self.written_dashes(&path, rule, st)?;
                let outline = stroke::contour_region_placed(&PathData::from_bezpath(&path), rule, &st, self.placed).ok()?;
                (outline.to_bezpath(), FillRule::NonZero)
            }
        };
        // Two tiles that overlap are no farther apart than the size of their art.
        let frame = reach.inflate(2.0 * reach.width() + 1.0, 2.0 * reach.height() + 1.0);
        let (outside, exact) = stroke::outside_clip(&area, rule, frame, max_stretch(self.placed));
        exact.then_some(outside)
    }

    /// Stroke `st` of `path` with the dash lengths that [`push_dash`] writes for it: rounded where the file
    /// holds the stroke with a dash array. A native stroke that writes as a device hairline has no fixed outline.
    fn written_dashes<'a>(&self, path: &BezPath, rule: FillRule, st: &'a StrokeLayer) -> Option<Cow<'a, StrokeLayer>> {
        let WrittenShape::Stroke { width } = stroke::for_writer_placed(path, rule, st, self.placed).shape else {
            return Some(Cow::Borrowed(st));
        };
        if self.writes_hairline(width) {
            return None;
        }
        if st.dash.is_none() {
            return Some(Cow::Borrowed(st));
        }
        let mut written = String::new();
        push_dash(&mut written, st, self.places());
        let (pattern, offset) = written.strip_prefix('[')?.strip_suffix(" d\n")?.split_once("] ")?;
        let pattern: Vec<f64> = pattern.split_whitespace().map(|v| v.parse().ok()).collect::<Option<_>>()?;
        let offset = offset.parse().ok()?;
        let dash = (!pattern.is_empty()).then_some(Dash { pattern, offset, align_corners: false });
        Some(Cow::Owned(StrokeLayer { dash, ..st.clone() }))
    }

    /// Draw tile `i` of `cuts` in the space of the pattern's art.
    pub(super) fn cut_tile(&mut self, cuts: &CutTiles, i: usize) {
        let Some(arrangement) = cuts.of.get(i).and_then(|&a| cuts.arrangements.get(a)) else { return };
        if i == 0 {
            cuts.pieces.lossy.iter().for_each(|n| self.note_losses(n));
        }
        for (piece, outside) in cuts.pieces.pieces.iter().zip(&arrangement.cut.cuts) {
            if self.size() >= self.max_body {
                self.warn(TOO_LARGE);
                return;
            }
            let was = self.body.len();
            self.line("q");
            for clip in &piece.clips {
                self.push_path(&clip.0);
                self.body.push_str(clip_op(clip.1));
            }
            for path in outside {
                self.push_path(path);
                self.body.push_str(clip_op(FillRule::EvenOdd));
            }
            let empty = self.size();
            let nest = std::mem::replace(&mut self.nest, piece.nest);
            self.node(&piece.node, false);
            self.nest = nest;
            if self.size() == empty {
                self.body.truncate(was);
            } else {
                self.line("Q");
            }
        }
    }
}

/// `n`, drawn whether or not it is hidden.
fn shown(n: &Node) -> Node {
    Node { visible: true, ..n.clone() }
}
