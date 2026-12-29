//! Which pages show art that flattening changes. The flattening warning of a print job, an EPS and a
//! PDF file names art that flattening replaces on a page that is output. Opaque art that keeps its
//! look, gaps between objects and the parts that clipping paths hide give no warning.

use std::borrow::Cow;
use std::collections::HashSet;

use vectorcraft_doc::{SymbolBoxes, split_clipping_path};

use super::analysis::{container_carry, has_effects, painted, reach};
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
            self.extend(objects.art(layer, effects::PixelGrid { px, line: 72.0 / doc.raster_ppi() }, false));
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

    /// Where the objects in `n`, drawn on `grid`, paint. `tiles`: `n` is in a group of pattern tiles.
    fn art(&self, n: &Node, grid: effects::PixelGrid, tiles: bool) -> Vec<ReplacedArt> {
        if !n.visible || n.opacity <= 0.0 || n.is_guide() {
            return vec![];
        }
        if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            // A live object draws its members in other places too.
            let changed = if tiles { self.tile_changes(n) } else { self.count(n) > 0 };
            return changed.then(|| Self::leaf_art(n, tiles)).flatten().into_iter().collect();
        }
        let tiles = tiles || self.ids.contains(&n.id);
        if !has_effects(n) {
            return self.members(n, grid, tiles);
        }
        if !tiles && self.count(n) == 0 {
            return vec![];
        }
        let Some(drawn) = self.reshaped(n) else {
            return vectorcraft_render::effect_bounds(&self.symbols, n).map(ReplacedArt::within).into_iter().collect();
        };
        let (carry, grid) = container_carry(&self.symbols, &drawn, grid).unwrap_or((0.0, grid));
        let mut art = self.members(&drawn, grid, tiles);
        if carry > 0.0 {
            for art in &mut art {
                *art = ReplacedArt::within(art.bounds.inflate(carry, carry));
            }
        }
        art
    }

    /// The frame of a tile image, or the painted bounds when the frame is unavailable or effects can extend beyond it.
    fn leaf_art(n: &Node, tiles: bool) -> Option<ReplacedArt> {
        if tiles
            && !has_effects(n)
            && let Some(frame) = n.image_frame()
            && let Some(art) = ReplacedArt::filling(PathData::from_bezpath(&frame), FillRule::NonZero)
        {
            return Some(art);
        }
        painted(n).map(ReplacedArt::within)
    }

    /// Where the objects among the members of group or layer `n` paint inside its clipping path.
    fn members(&self, n: &Node, grid: effects::PixelGrid, tiles: bool) -> Vec<ReplacedArt> {
        let children = n.children().map_or(&[][..], Vec::as_slice);
        let Some((path, clipped)) = split_clipping_path(children).filter(|_| n.clips()) else {
            return children.iter().flat_map(|c| self.art(c, grid, tiles)).collect();
        };
        let clip = || effects::clip_outline(path).map(|(outline, rule)| (PathData::from_bezpath(&outline), rule));
        if tiles {
            let Some((clip, rule)) = clip() else { return vec![] };
            // Art represented by its bounds shares one outline. Other frames retain separate fills,
            // so mirrored frames cannot cancel overlapping frames.
            let (whole, cut): (Vec<_>, Vec<_>) = clipped.flat_map(|c| self.art(c, grid, true)).partition(|art| art.outlines.is_empty());
            let painted = PathData::new(whole.iter().flat_map(|art| shapes::rectangle(art.bounds).subpaths).collect());
            let art = ReplacedArt::filling(painted, FillRule::NonZero).into_iter().chain(cut).collect();
            return ClipArea::new(clip, rule).cut(art);
        }
        let mut art: Vec<_> = clipped.flat_map(|c| self.art(c, grid, false)).collect();
        if !art.is_empty() {
            art = clip().map_or(vec![], |(clip, rule)| ClipArea::new(clip, rule).cut(art));
        }
        // The clipping path itself paints inside the clip groups around this one alone.
        art.extend(self.art(path, grid, false));
        art
    }

    /// Group or layer `n` with its geometry effects applied to its members. `None` when an effect can
    /// draw the objects in places or shapes that their ids do not lead to.
    fn reshaped<'n>(&self, n: &'n Node) -> Option<Cow<'n, Node>> {
        let raster = |e: &Effect| !e.visible || effects::is_raster(&e.id) || effects::is_adjustment(&e.id);
        if n.appearance.effects.iter().all(raster) && !effects::has_pathfinder(n) {
            return Some(Cow::Borrowed(n));
        }
        let built_in = |e: &Effect| effects::is_geometry(&e.id) && vectorcraft_plugins::effect::plugin_id(&e.id).is_none();
        let mut kept = true;
        n.walk(&mut |c| {
            let fx = &c.appearance.effects;
            kept &= fx.iter().all(|e| raster(e) || built_in(e)) && !effects::geometry_makes_copies(fx) && !effects::has_pathfinder(c);
        });
        let drawn = kept.then(|| effects::evaluate_container(Some(self.doc), n)).flatten()?;
        (self.count(&drawn) == self.count(n)).then_some(Cow::Owned(drawn))
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, BezPath, Point};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, CharStyle, GradientMesh, ImageObject, LayerColor, TextObject};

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

    /// Two squares 100 pt apart in a group with `effect`, the second one changed: `(where it was,
    /// where the unchanged one is, 100 pt right of where it was)` show changed art.
    fn shown_with(effect: Option<Effect>) -> [bool; 3] {
        let mut doc = Document::new(400.0, 100.0);
        let square = |doc: &mut Document, x: f64| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(doc.alloc_id(), rect(x, 0.0, x + 20.0, 20.0), look)
        };
        let (still, changed) = (square(&mut doc, 0.0), square(&mut doc, 100.0));
        let ids = HashSet::from([changed.id]);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(still), Arc::new(changed)]);
        group.appearance.effects.extend(effect);
        let mut layer = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
        layer.children_mut().unwrap().push(Arc::new(group));
        doc.layers = vec![Arc::new(layer)];
        let mut art = FlattenedArt::default();
        art.add_objects(&doc, &ids, &FlattenOptions::default());
        [105.0, 5.0, 205.0].map(|x| art.shows_on(Some(&[Rect::new(x, 5.0, x + 10.0, 15.0)])))
    }

    /// An effect on a group moves the changed object or carries it a little further. Its unchanged
    /// sibling and the gap between them do not count, except where the effect makes copies.
    #[test]
    fn only_the_changed_object_of_a_group_with_effects_counts() {
        let effect = |id: &str, params| Some(Effect { id: id.into(), params, visible: true });
        assert_eq!(shown_with(None), [true, false, false]);
        assert_eq!(shown_with(effect("stylize.feather", serde_json::json!({"radius": 5.0}))), [true, false, false]);
        assert_eq!(shown_with(effect("distort.transform", serde_json::json!({"moveH": 100.0}))), [false, false, true]);
        assert_eq!(shown_with(effect("distort.transform", serde_json::json!({"moveH": 100.0, "copies": 1}))), [true, true, true]);
    }
}
