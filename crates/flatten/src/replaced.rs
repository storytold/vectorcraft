//! Which pages show art that flattening changes. The flattening warning of a print job, an EPS and a
//! PDF file names art that flattening replaces on a page that is output. Opaque art that keeps its
//! look, gaps between objects and the parts that clipping paths hide give no warning.

use std::borrow::Cow;
use std::collections::HashSet;

use vectorcraft_doc::live::generation_refusals;
use vectorcraft_doc::{Appearance, AppearanceItem, SymbolBoxes, split_clipping_path};

use super::analysis::{container_carry, has_effects, has_outward_contour, painted, reach};
use super::apply::{ClippedPage, raster_scale};
use super::compose::is_box;
use super::options::FlattenOptions;
use super::{Arc, Document, Effect, FillRule, Node, NodeId, NodeKind, PathData, Rect, effects, shapes};

/// The most work that one check of an output's pages takes: the anchors of the outlines it intersects
/// and [`OUTLINE_WORK`] for each. Art left when it runs out counts as shown, so that no warning is
/// missing.
pub(super) const MAX_PAGE_WORK: usize = 1 << 19;

/// What an outline adds to the work besides its anchors.
const OUTLINE_WORK: usize = 16;

/// The most subpaths of a stroked path that are measured one by one. A path with more counts as one piece.
const MAX_SUBPATHS: usize = 1 << 10;

#[cfg(test)]
thread_local! {
    /// How many outlines [`ClipArea::new`] has measured on this thread.
    static CLIPS_MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The area of an outline that cuts art, measured once for all the art inside it: an outline of a
/// raster can have as many anchors as there are pieces of art.
pub(super) struct ClipArea {
    /// `None` for an empty outline.
    bounds: Option<Rect>,
    /// The outline and its fill rule, `None` for a box, which `bounds` gives whole.
    outline: Option<(Arc<PathData>, FillRule)>,
}

impl ClipArea {
    /// The area `path` fills by `rule`. It keeps the bounds alone for a box, and also the outline for
    /// any other path.
    pub(super) fn new(path: PathData, rule: FillRule) -> Self {
        #[cfg(test)]
        CLIPS_MEASURED.with(|n| n.set(n.get() + 1));
        Self { bounds: path.bounds(), outline: (!is_box(&path)).then(|| (Arc::new(path), rule)) }
    }

    /// `art` limited to this area, without the art whose bounds lie outside it. Art that only the
    /// outline hides stays, and [`ReplacedArt::shows_in`] finds that it does not show.
    pub(super) fn cut(&self, art: Vec<ReplacedArt>) -> Vec<ReplacedArt> {
        art.into_iter().filter_map(|art| art.inside(self)).collect()
    }
}

/// Art that flattening changes: the part of `bounds` inside all of `outlines`.
#[derive(Clone)]
pub(super) struct ReplacedArt {
    bounds: Rect,
    outlines: Vec<(Arc<PathData>, FillRule)>,
}

impl ReplacedArt {
    /// Art that can paint anywhere in `bounds`.
    pub(super) fn within(bounds: Rect) -> Self {
        Self { bounds, outlines: vec![] }
    }

    /// The bounds of the part inside all of the outlines, or a rectangle around it when they are too
    /// complex to intersect. `None` when they have no part in common.
    pub(super) fn shown_bounds(&self) -> Option<Rect> {
        if self.outlines.is_empty() {
            return Some(self.bounds);
        }
        self.outlines_by_complexity()
            .into_iter()
            .fold(ClippedPage::new(self.bounds), |shown, (outline, rule)| shown.clipped_by(outline, *rule))
            .shown_bounds()
    }

    /// The area `path` fills by `rule`. `None` for an empty path.
    pub(super) fn filling(path: PathData, rule: FillRule) -> Option<Self> {
        let bounds = path.bounds()?;
        let outlines = if is_box(&path) { vec![] } else { vec![(Arc::new(path), rule)] };
        Some(Self { bounds, outlines })
    }

    /// The part inside `clip`. `None` when the bounds have no part in common.
    pub(super) fn inside(mut self, clip: &ClipArea) -> Option<Self> {
        self.bounds = self.bounds.intersect(clip.bounds?);
        self.outlines.extend(clip.outline.clone());
        (self.bounds.area() > 0.0).then_some(self)
    }

    /// Whether it shows in `part` of its bounds, which takes from `work` what the check needs. True
    /// when not enough is left, or in a canceled operation.
    fn shows_in(&self, part: Rect, work: &mut usize) -> bool {
        if part.area() <= 1e-6 {
            return false;
        }
        let mut shown = ClippedPage::new(part);
        for (outline, rule) in self.outlines_by_complexity() {
            let cost = outline.anchor_count() + OUTLINE_WORK;
            if cost > *work || vectorcraft_doc::cancel::is_cancelled() {
                return true;
            }
            *work -= cost;
            shown = shown.clipped_by(outline, *rule);
            if shown.is_empty() {
                return false;
            }
        }
        true
    }

    /// Simple outlines come first so their shape can narrow the search when a later intersection fails.
    fn outlines_by_complexity(&self) -> Vec<&(Arc<PathData>, FillRule)> {
        let mut outlines: Vec<_> = self.outlines.iter().collect();
        outlines.sort_by_key(|(outline, _)| outline.anchor_count());
        outlines
    }
}

/// Whether one of `pages` (anywhere when `None`) shows part of `art`, looked at with at most `work`.
pub(super) fn shown_on(art: &[ReplacedArt], pages: Option<&[Rect]>, mut work: usize) -> bool {
    art.iter().any(|art| match pages {
        None => art.shows_in(art.bounds, &mut work),
        Some(pages) => pages.iter().any(|page| art.shows_in(art.bounds.intersect(*page), &mut work)),
    })
}

/// The art that a flattening changes, to check against the pages it is output on, sheets laid out
/// after the flattening too.
#[derive(Default)]
pub struct FlattenedArt(Vec<ReplacedArt>);

impl FlattenedArt {
    /// Whether one of `pages` (anywhere when `None`) shows part of it.
    pub fn shows_on(&self, pages: Option<&[Rect]>) -> bool {
        shown_on(&self.0, pages, MAX_PAGE_WORK)
    }

    pub(super) fn extend(&mut self, art: impl IntoIterator<Item = ReplacedArt>) {
        self.0.extend(art);
    }

    /// Adds where `doc` paints the objects `ids`: those that flattening changes in place, and the
    /// groups of pattern tiles that take the place of filled shapes. The unchanged copies of the
    /// other fills and strokes of such a shape do not count.
    pub(super) fn add_objects(&mut self, doc: &Document, ids: &HashSet<NodeId>, o: &FlattenOptions) {
        if ids.is_empty() {
            return;
        }
        let objects = Objects { doc, symbols: doc.symbol_boxes(), ids, options: o };
        let ppi = o.line_art_ppi.min(o.gradient_ppi).max(1.0);
        for layer in &doc.layers {
            let px = reach(layer).map_or(72.0 / ppi, |bounds| 1.0 / raster_scale(bounds, ppi));
            self.extend(objects.art(layer, effects::PixelGrid { px, line: 72.0 / doc.raster_ppi() }, false, None));
        }
    }
}

/// Finds where the objects `ids` of `doc` paint.
struct Objects<'a> {
    doc: &'a Document,
    symbols: SymbolBoxes<'a>,
    ids: &'a HashSet<NodeId>,
    options: &'a FlattenOptions,
}

impl Objects<'_> {
    /// How many of the objects `n` is or holds.
    fn count(&self, n: &Node) -> usize {
        let mut count = 0;
        n.walk(&mut |n| count += usize::from(self.ids.contains(&n.id)));
        count
    }

    /// Whether a tile leaf counts toward the warning. Count art whose contents cannot be determined.
    fn tile_changes(&self, n: &Node) -> bool {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Mesh(_) => false,
            NodeKind::Image(im) => {
                let shown = self.doc.shown_image(n, im);
                if n.extras().colorize.is_some() && self.doc.image_blob(&shown).is_none_or(vectorcraft_doc::ImageBlob::takes_colorize) {
                    return self.options.counts_colorize(self.doc, n);
                }
                self.options.see_through_keys().is_some_and(|keys| keys.contains(&im.key) || keys.contains(&shown.key))
            }
            _ => true,
        }
    }

    /// Whether `n` is or holds one of the objects, or with `traced` art that can come from one.
    fn changes(&self, n: &Node, traced: Option<&Traced>) -> bool {
        traced.map_or_else(|| self.count(n) > 0, |traced| traced.changes(n))
    }

    /// Where the objects in `n`, drawn on `grid`, paint. `tiles`: `n` is in a group of pattern tiles.
    /// `traced`: `n` is in the art that the effects of a group make, with what tells its objects apart.
    fn art(&self, n: &Node, grid: effects::PixelGrid, tiles: bool, traced: Option<&Traced>) -> Vec<ReplacedArt> {
        if !n.visible || n.opacity <= 0.0 || n.is_guide() {
            return vec![];
        }
        if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            // A live object draws its members in other places too.
            let changed = if tiles { self.tile_changes(n) } else { self.changes(n, traced) };
            return if changed { Self::leaf_art(n, tiles) } else { vec![] };
        }
        // The copies of one object lie in a group with its id, which holds no pattern tiles.
        let tiles = tiles || traced.map_or(self.ids, |traced| &traced.tiles).contains(&n.id);
        if !tiles && (traced.is_some() || has_effects(n)) && !self.changes(n, traced) {
            return vec![];
        }
        if !has_effects(n) {
            return self.members(n, grid, tiles, traced);
        }
        let Some((drawn, told)) = self.reshaped(n, tiles, traced.is_some()) else {
            return vectorcraft_render::effect_bounds(&self.symbols, n).map(ReplacedArt::within).into_iter().collect();
        };
        let (carry, grid) = container_carry(&self.symbols, &drawn, grid).unwrap_or((0.0, grid));
        let mut art = self.members(&drawn, grid, tiles, told.as_ref().or(traced));
        if carry > 0.0 {
            for art in &mut art {
                *art = ReplacedArt::within(art.bounds.inflate(carry, carry));
            }
        }
        art
    }

    /// The frame of a tile image, or the painted bounds when the frame is unavailable or effects can extend
    /// beyond it. Outside of pattern tiles, the area of a path or compound path with only fills, and the painted
    /// bounds of each subpath of one with strokes.
    fn leaf_art(n: &Node, tiles: bool) -> Vec<ReplacedArt> {
        if tiles
            && !has_effects(n)
            && let Some(frame) = n.image_frame()
            && let Some(art) = ReplacedArt::filling(PathData::from_bezpath(&frame), FillRule::NonZero)
        {
            return vec![art];
        }
        let shape = if tiles || has_effects(n) { None } else { Self::shape(n) };
        shape.and_then(|(path, rule)| Self::shape_art(n, path, rule)).unwrap_or_else(|| painted(n).map(ReplacedArt::within).into_iter().collect())
    }

    /// The outline of path or compound path `n` and its fill rule.
    fn shape(n: &Node) -> Option<(PathData, FillRule)> {
        match &n.kind {
            NodeKind::Path { path, rule, .. } => Some((path.clone(), *rule)),
            NodeKind::Compound { children, rule } => {
                let paths = children.iter().map(|c| c.path_data()).collect::<Option<Vec<_>>>()?;
                Some((PathData::new(paths.into_iter().flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule))
            }
            _ => None,
        }
    }

    /// The art of `n`, an object without effects whose outline is `path`: none without a fill or stroke that
    /// paints. `None` with more than [`MAX_SUBPATHS`] subpaths under a stroke, and when a brush or a contour
    /// gradient can draw past them.
    fn shape_art(n: &Node, path: PathData, rule: FillRule) -> Option<Vec<ReplacedArt>> {
        let mut painting = n.appearance.items.iter().filter(|i| effects::paints(i)).peekable();
        if painting.peek().is_none() {
            return Some(vec![]);
        }
        if has_outward_contour(n) {
            return None;
        }
        let mut strokes = painting.filter(|i| !i.is_fill()).peekable();
        if strokes.peek().is_none() {
            return Some(ReplacedArt::filling(path, rule).into_iter().collect());
        }
        if path.subpaths.len() > MAX_SUBPATHS || strokes.any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some())) {
            return None;
        }
        let bounds = path.subpaths.into_iter().map(|subpath| {
            let mut part = Node::path(n.id, PathData::new(vec![subpath]), Appearance::default());
            part.appearance = n.appearance.clone();
            painted(&part).map(ReplacedArt::within)
        });
        bounds.collect()
    }

    /// Where the objects among the members of group or layer `n` paint inside its clipping path.
    fn members(&self, n: &Node, grid: effects::PixelGrid, tiles: bool, traced: Option<&Traced>) -> Vec<ReplacedArt> {
        let children = n.children().map_or(&[][..], Vec::as_slice);
        let Some((path, clipped)) = split_clipping_path(children).filter(|_| n.clips()) else {
            return children.iter().flat_map(|c| self.art(c, grid, tiles, traced)).collect();
        };
        let clip = || effects::clip_outline(path).map(|(outline, rule)| (PathData::from_bezpath(&outline), rule));
        if tiles {
            let Some((clip, rule)) = clip() else { return vec![] };
            // Art represented by its bounds shares one outline. Other frames retain separate fills,
            // so mirrored frames cannot cancel overlapping frames.
            let (whole, cut): (Vec<_>, Vec<_>) = clipped.flat_map(|c| self.art(c, grid, true, traced)).partition(|art| art.outlines.is_empty());
            let painted = PathData::new(whole.iter().flat_map(|art| shapes::rectangle(art.bounds).subpaths).collect());
            let art = ReplacedArt::filling(painted, FillRule::NonZero).into_iter().chain(cut).collect();
            return ClipArea::new(clip, rule).cut(art);
        }
        let mut art: Vec<_> = clipped.flat_map(|c| self.art(c, grid, false, traced)).collect();
        if !art.is_empty() {
            art = clip().map_or(vec![], |(clip, rule)| ClipArea::new(clip, rule).cut(art));
        }
        // The clipping path itself paints inside the clip groups around this one alone.
        art.extend(self.art(path, grid, false, traced));
        art
    }

    /// Group or layer `n` with its geometry, Pathfinder and plug-in effects applied to its members, and what
    /// tells the art of the objects from the other art when their ids alone do not. `tiles`: `n` is or is
    /// in a group of pattern tiles. `made`: `n` is in art that effects made. `None` when an effect draws
    /// other art, does not run in full, or draws pattern tiles in shapes that do not tell their images.
    fn reshaped<'n>(&self, n: &'n Node, tiles: bool, made: bool) -> Option<(Cow<'n, Node>, Option<Traced>)> {
        let raster = |e: &Effect| !e.visible || effects::is_raster(&e.id) || effects::is_adjustment(&e.id);
        if n.appearance.effects.iter().all(raster) && !effects::has_pathfinder(n) {
            return Some((Cow::Borrowed(n), None));
        }
        let (mut reshapes, mut copies, mut joins) = (true, false, false);
        n.walk(&mut |c| {
            let fx = &c.appearance.effects;
            reshapes &= fx.iter().all(|e| raster(e) || effects::is_geometry(&e.id) || effects::is_pathfinder(&e.id));
            copies |= effects::geometry_makes_copies(fx);
            joins |= joins_members(c);
        });
        if !reshapes || made || (tiles && joins) {
            return None;
        }
        let refusals = generation_refusals();
        let (drawn, incomplete) = effects::noting_incomplete_effects(|| effects::evaluate_container(Some(self.doc), n));
        let drawn = drawn?;
        if incomplete || generation_refusals() != refusals {
            return None;
        }
        if !copies && !joins && self.count(&drawn) == self.count(n) {
            return Some((Cow::Owned(drawn), None));
        }
        let mut traced = Traced::default();
        self.trace(n, &mut traced);
        Some((Cow::Owned(drawn), Some(traced)))
    }

    /// Adds the unchanged objects and the groups of pattern tiles in `n` to `traced`.
    fn trace(&self, n: &Node, traced: &mut Traced) {
        let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        if self.ids.contains(&n.id) {
            if container {
                traced.tiles.insert(n.id);
            }
        } else if self.count(n) == 0 {
            // Generated art has the id 0, which names no object.
            n.walk(&mut |c| {
                if c.id != NodeId(0) {
                    traced.unchanged.insert(c.id);
                }
            });
        } else if container && !joins_members(n) {
            traced.painting.insert(n.id);
            n.children().into_iter().flatten().for_each(|c| self.trace(c, traced));
        }
    }
}

/// Whether an effect of `n` can draw several members of `n` as one piece, which has the id of one of them:
/// a Pathfinder or plug-in effect, or the operation of a compound shape.
fn joins_members(n: &Node) -> bool {
    let plugin = |e: &Effect| e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some();
    effects::has_pathfinder(n) || n.appearance.effects.iter().any(plugin)
}

/// What tells the objects that flattening changes from the others in the art that the effects of a group
/// make. The copies and pieces of an object have its id. Art with an id that is not listed counts as
/// changed.
#[derive(Default)]
struct Traced {
    /// The objects that flattening does not change.
    unchanged: HashSet<NodeId>,
    /// The groups that hold changed objects. Only the shapes that their own fills and strokes paint have
    /// their ids, and flattening does not change those.
    painting: HashSet<NodeId>,
    /// The groups of pattern tiles.
    tiles: HashSet<NodeId>,
}

impl Traced {
    /// Whether `n` is or holds art that can come from an object that flattening changes.
    fn changes(&self, n: &Node) -> bool {
        if self.unchanged.contains(&n.id) {
            return false;
        }
        match &n.kind {
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().any(|c| self.changes(c)),
            _ => !self.painting.contains(&n.id),
        }
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, BezPath, Point};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, GradientMesh, ImageObject, LayerColor, TextObject};

    use super::super::compose::Builder;
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PathData {
        shapes::rectangle(Rect::new(x0, y0, x1, y1))
    }

    fn ring() -> PathData {
        PathData::new([rect(0.0, 0.0, 100.0, 100.0), rect(20.0, 20.0, 80.0, 80.0)].into_iter().flat_map(|p| p.subpaths).collect())
    }

    /// A sheet in the hole of an outline shows none of it. When the outline needs more work than the
    /// check has left, the sheet counts as showing it.
    #[test]
    fn a_sheet_in_a_hole_counts_past_the_work_limit_alone() {
        let art = [ReplacedArt::filling(ring(), FillRule::EvenOdd).unwrap()];
        let (hole, band, beside) = (Rect::new(30.0, 30.0, 70.0, 70.0), Rect::new(5.0, 30.0, 15.0, 70.0), Rect::new(200.0, 0.0, 300.0, 100.0));
        let needed = 8 + OUTLINE_WORK;
        for (sheet, exact, over) in [(hole, false, true), (band, true, true), (beside, false, false)] {
            assert_eq!(shown_on(&art, Some(&[sheet]), needed), exact, "{sheet:?}");
            assert_eq!(shown_on(&art, Some(&[sheet]), needed - 1), over, "{sheet:?}");
        }
        // Every sheet takes from the same work.
        assert!(!shown_on(&art, Some(&[hole, hole]), 2 * needed));
        assert!(shown_on(&art, Some(&[hole, hole]), 2 * needed - 1));
    }

    /// The outlines of clipping paths count, not their bounds.
    #[test]
    fn art_shows_inside_all_the_outlines_around_it() {
        let triangle = ClipArea::new(PathData::from_bezpath(&BezPath::from_svg("M0 0H100L0 100Z").unwrap()), FillRule::NonZero);
        let art = [ReplacedArt::filling(rect(0.0, 0.0, 100.0, 100.0), FillRule::NonZero).unwrap().inside(&triangle).unwrap()];
        assert!(shown_on(&art, Some(&[Rect::new(10.0, 10.0, 20.0, 20.0)]), MAX_PAGE_WORK));
        assert!(!shown_on(&art, Some(&[Rect::new(80.0, 80.0, 100.0, 100.0)]), MAX_PAGE_WORK));
        let apart = ClipArea::new(rect(200.0, 0.0, 300.0, 100.0), FillRule::NonZero);
        assert!(art[0].clone().inside(&apart).is_none());
        assert!(art[0].clone().inside(&ClipArea::new(PathData::default(), FillRule::NonZero)).is_none());
    }

    /// The clip outline is also measured once, however many shapes it cuts.
    #[test]
    fn painted_shapes_share_their_clip_outline() {
        CLIPS_MEASURED.with(|n| n.set(0));
        let clip = Node::path(NodeId(1), shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
        let square = |id, x| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(id), rect(x, 40.0, x + 10.0, 50.0), look)
        };
        let children = [clip, square(2, 30.0), square(3, 60.0)].into_iter().map(Arc::new).collect();
        let group = Node::new(NodeId(4), NodeKind::Group { children, clip: true });
        let mut builder = Builder::default();
        let elems = [builder.elem(&group).unwrap()];
        let art = builder.replaced(&builder.painting(&elems));
        assert_eq!(art.len(), 2);
        assert!(Arc::ptr_eq(&art[0].outlines[0].0, &art[1].outlines[0].0));
        assert_eq!(CLIPS_MEASURED.with(std::cell::Cell::get), 1);
    }

    /// The see-through images in pattern tiles count where the clipping shape shows them.
    #[test]
    fn only_the_images_of_pattern_tiles_count() {
        let mut doc = Document::new(400.0, 100.0);
        let path = |doc: &mut Document, outline: PathData, fill: Paint| {
            let look = Appearance::basic(fill, Paint::None, 0.0);
            Node::path(doc.alloc_id(), outline, look)
        };
        let clipped = |doc: &mut Document, clip: Node, art: Vec<Node>| {
            let children = std::iter::once(clip).chain(art).map(Arc::new).collect();
            Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true })
        };
        let image = |doc: &mut Document, xf: Affine, key: &str| {
            let image = ImageObject { key: key.into(), width: 20, height: 100, xf, link: None, placement: Default::default(), pixels: None };
            Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)))
        };
        let upright = |doc: &mut Document, x: f64, key: &str| image(doc, Affine::translate((x, 0.0)), key);
        let shape = path(&mut doc, rect(0.0, 0.0, 400.0, 50.0), Paint::None);
        let square = path(&mut doc, rect(30.0, 0.0, 50.0, 100.0), Paint::solid(Color::BLACK));
        // The image from 120 to 140 shows in the lower left half of its upper 40 pt.
        let triangle = PathData::from_bezpath(&BezPath::from_svg("M120 0V40H140Z").unwrap());
        let (corner, cut) = (path(&mut doc, triangle, Paint::None), upright(&mut doc, 120.0, "tile"));
        let cut = clipped(&mut doc, corner, vec![cut]);
        let rotated = Affine::new([1.0, 1.0, -1.0, 1.0, 250.0, 0.0]);
        let mirrored = rotated * Affine::new([-1.0, 0.0, 0.0, 1.0, 20.0, 0.0]);
        let skewed = Affine::new([1.0, 0.0, 0.5, 1.0, 150.0, 0.0]);
        let mut distorted = upright(&mut doc, 310.0, "tile");
        distorted.set_image_corners([(320.0, 0.0), (365.0, 0.0), (380.0, 100.0), (350.0, 100.0)].map(Point::from)).unwrap();
        let mesh = GradientMesh::from_surface(1, 1, &|u, v| Point::new(385.0 + u * 10.0, v * 50.0), &|_, _| Color::BLACK);
        let mesh = Node::new(doc.alloc_id(), NodeKind::Mesh(mesh));
        let art = vec![
            square,
            mesh,
            upright(&mut doc, 0.0, "tile"),
            upright(&mut doc, 60.0, "tile"),
            upright(&mut doc, 90.0, "opaque"),
            cut,
            image(&mut doc, skewed, "tile"),
            image(&mut doc, rotated, "tile"),
            image(&mut doc, mirrored, "tile"),
            distorted,
        ];
        let tiles = clipped(&mut doc, shape, art);
        let ids = HashSet::from([tiles.id]);
        let mut layer = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
        layer.children_mut().unwrap().push(Arc::new(tiles));
        doc.layers = vec![Arc::new(layer)];
        let mut art = FlattenedArt::default();
        let options = FlattenOptions { no_transparency: Some(["tile".into()].into()), ..FlattenOptions::default() };
        art.add_objects(&doc, &ids, &options);
        let on_images = [(5.0, 5.0), (65.0, 5.0), (121.0, 30.0), (175.0, 35.0), (245.0, 20.0)];
        let unchanged = [(35.0, 5.0), (85.0, 5.0), (5.0, 60.0), (134.0, 2.0), (95.0, 5.0), (151.0, 35.0), (260.0, 2.0)];
        let shown = |(x, y): (f64, f64)| art.shows_on(Some(&[Rect::new(x, y, x + 5.0, y + 5.0)]));
        assert_eq!(on_images.map(shown), [true; 5]);
        assert_eq!(unchanged.map(shown), [false; 7]);
        assert!(shown((345.0, 20.0)), "sheet on the warped frame");
        assert!(!shown((321.0, 40.0)), "sheet on the affine frame outside the quad");
        assert!(!shown((388.0, 20.0)), "sheet on the mesh");
        let objects = Objects { doc: &doc, symbols: doc.symbol_boxes(), ids: &ids, options: &options };
        let text = TextObject::point(Point::ZERO, "Text", CharStyle::default());
        assert!(!objects.tile_changes(&Node::new(NodeId(1000), NodeKind::Text(Box::new(text)))));
    }

    /// Two squares 100 pt apart in a group with `effect`, the second one changed: whether changed art shows
    /// where it was, where the unchanged one is, 100 pt right of where it was and in the gap between them.
    fn shown_with(effect: Option<Effect>) -> [bool; 4] {
        shown_in(effect, Appearance::default())
    }

    /// [`shown_with`] for a group whose own fills and strokes are those of `look`.
    fn shown_in(effect: Option<Effect>, look: Appearance) -> [bool; 4] {
        let mut doc = Document::new(400.0, 100.0);
        let square = |doc: &mut Document, x: f64| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(doc.alloc_id(), rect(x, 0.0, x + 20.0, 20.0), look)
        };
        let (still, changed) = (square(&mut doc, 0.0), square(&mut doc, 100.0));
        let ids = HashSet::from([changed.id]);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(still), Arc::new(changed)]);
        group.appearance = look.into();
        group.appearance.effects.extend(effect);
        let mut layer = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
        layer.children_mut().unwrap().push(Arc::new(group));
        doc.layers = vec![Arc::new(layer)];
        let mut art = FlattenedArt::default();
        art.add_objects(&doc, &ids, &FlattenOptions::default());
        [105.0, 5.0, 205.0, 55.0].map(|x| art.shows_on(Some(&[Rect::new(x, 5.0, x + 10.0, 15.0)])))
    }

    /// A path with only a fill counts where it fills. One with a stroke counts in the bounds of each of
    /// its subpaths, and in the gap between them with a brush, which can draw past them.
    #[test]
    fn the_subpaths_of_a_changed_path_count_apart() {
        let triangles = PathData::from_bezpath(&BezPath::from_svg("M0 0H100L0 100ZM200 0H300V100Z").unwrap());
        let shown = |look: Appearance| {
            let art = Objects::leaf_art(&Node::path(NodeId(1), triangles.clone(), look), false);
            [(10.0, 10.0), (285.0, 10.0), (85.0, 85.0), (145.0, 45.0)]
                .map(|(x, y)| shown_on(&art, Some(&[Rect::new(x, y, x + 10.0, y + 10.0)]), MAX_PAGE_WORK))
        };
        let stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        let mut brushed = stroked.clone();
        brushed.stroke_mut().unwrap().brush = Some("Brush".into());
        assert_eq!(shown(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)), [true, true, false, false]);
        assert_eq!(shown(stroked), [true, true, true, false]);
        assert_eq!(shown(brushed), [true, true, true, true]);
        assert_eq!(shown(Appearance::default()), [false; 4], "a path without a fill or stroke paints nothing");
    }

    /// An effect on a group moves or copies the changed object, or carries it a little further. Its
    /// unchanged sibling, the copies of the sibling and the gaps between them do not count. The pieces
    /// of a Pathfinder effect all count, without the gaps. The whole group counts with a plug-in effect
    /// that is not installed.
    #[test]
    fn only_the_changed_object_of_a_group_with_effects_counts() {
        let effect = |id: &str, params| Some(Effect { id: id.into(), params, visible: true });
        assert_eq!(shown_with(None), [true, false, false, false]);
        assert_eq!(shown_with(effect("stylize.feather", serde_json::json!({"radius": 5.0}))), [true, false, false, false]);
        assert_eq!(shown_with(effect("distort.transform", serde_json::json!({"moveH": 100.0}))), [false, false, true, false]);
        assert_eq!(shown_with(effect("distort.transform", serde_json::json!({"moveH": 100.0, "copies": 1}))), [true, false, true, false]);
        // The copy of the unchanged square lies 100 pt right of the changed one.
        let apart = effect("distort.transform", serde_json::json!({"moveH": 200.0, "copies": 1}));
        assert_eq!(shown_with(apart.clone()), [true, false, false, false]);
        // Flattening does not change what the fill of the group paints on both squares.
        let filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        assert_eq!(shown_in(apart, filled), [true, false, false, false]);
        assert_eq!(shown_with(effect("pathfinder.add", serde_json::json!({}))), [true, true, false, false]);
        assert_eq!(shown_with(effect("plugin.test.absent", serde_json::json!({}))), [true, true, false, true]);
    }
}
