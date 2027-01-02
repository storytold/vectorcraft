//! Vector pattern fills as pattern swatches. The swatch's tile is the part of the pattern's drawing
//! that the file repeats, scaled by the tile's placement. Fills that show the same part of one
//! drawing share a swatch when their placements fall in the same scale classes.

use std::collections::HashMap;
use std::sync::Arc;

use craft_cdr::Warning;
use craft_cdr::model as cd;
use kurbo::{Affine, Rect, Shape as _};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::geom::{FillRule, PathData};
use vectorcraft_doc::{Node, NodeKind, PatternDef};

use super::shapes::{Builder, MAX_OUTLINE_WIDTH, affine, in_range, outline_of, outline_width};
use super::tiles::{MAX_PATTERNS, MIN_TILE, lays_tiles, size_class};

/// The total objects, subpaths, path segments and dashes allowed across copies of vector pattern
/// drawings for each chunk of the file, excluding the clipping groups added around tiles. Fills
/// needing more copies are left out.
pub(super) const MAX_PATTERN_ART: usize = 1 << 18;
/// How far, in points, art may reach past its tile without being clipped to it.
const EDGE: f64 = 1e-6;
/// The shortest side a swatch's tile repeats at: [`PatternDef::width`] and [`PatternDef::height`]
/// lengthen a shorter one.
const MIN_SWATCH_SIDE: f64 = 1e-3;

/// A drawing's address, the bits of the part of it a tile shows, and its stretch and size classes.
type DrawingKey = (usize, [u64; 4], [i32; 2]);
/// A pattern swatch: its name, and how many RGB and CMYK colors its art uses.
type MadeSwatch = (String, [u64; 2]);
/// Pattern swatches already made, each with its drawing kept alive.
pub(super) type Made = HashMap<DrawingKey, (Arc<Vec<cd::Object>>, MadeSwatch)>;
/// Each pattern drawing's bounds and outlines, by its address, with the drawing kept alive.
pub(super) type Drawings = HashMap<usize, (Arc<Vec<cd::Object>>, DrawingLimits)>;

/// The control-point bounds, widest outline and longest dash or gap of shapes within range at
/// drawing size, and whether the drawing has any outlines.
#[derive(Clone, Copy, Default)]
pub(super) struct DrawingLimits {
    bounds: Option<Rect>,
    widest_outline: f64,
    longest_dash: f64,
    outlined: bool,
}

impl Builder {
    /// Vector pattern fill `t` of a shape with the box `area` in the document, placed by `to_doc`,
    /// as pattern paint. `None`, with the unsupported-fills warning, when it is past a limit or none
    /// of its drawing can be mapped.
    pub(super) fn vector_tile_fill(&mut self, t: &cd::VectorTiles, to_doc: Affine, area: Rect) -> Option<Paint> {
        let paint = self.vector_pattern_fill(t, to_doc, area);
        if paint.is_none() {
            self.note(Warning::UnsupportedFills);
        }
        paint
    }

    fn vector_pattern_fill(&mut self, t: &cd::VectorTiles, to_doc: Affine, area: Rect) -> Option<Paint> {
        let [left, bottom, right, top] = t.part;
        let to_page = to_doc * affine(&t.matrix);
        let (w, h) = (right - left, top - bottom);
        // From the part's top left corner with y pointing down to drawing coordinates.
        let from_part = Affine::translate((left, top)) * Affine::FLIP_Y;
        let place_part = to_page * from_part;
        if ![w, h].iter().all(|side| (MIN_TILE..=f64::MAX).contains(side)) || !lays_tiles(place_part, w, h, area) {
            return None;
        }
        let [a, b, c, d, _, _] = to_page.as_coeffs();
        let [stretch, size] = size_class([a.hypot(b), c.hypot(d)]);
        let limits = self.drawing_limits(&t.objects);
        // The paint matrix applies any uneven stretch to outlines, including their caps and dashes.
        let stretch = if limits.outlined { 0 } else { stretch };
        let wider = 2f64.powf(f64::from(stretch) / 2.0);
        if !(wider.is_finite() && wider > 0.0) {
            return None;
        }
        let (w, h) = (w * wider, h / wider);
        // A smaller class would change the period, since the pattern renderer lengthens short sides.
        let min_size = ((MIN_SWATCH_SIDE / w.min(h)).log2() / 5.0).ceil() as i32;
        // A small placement alone does not shrink the swatch: very short dashes draw as a solid line.
        let size = limits.fit_size(min_size, size.max(min_size).max(0), t.part, wider)?;
        let scale = 32f64.powi(size);
        let (w, h) = (w * scale, h * scale);
        let to_part = Affine::scale_non_uniform((wider * scale).recip(), wider / scale);
        let xf = place_part * to_part;
        let key = (Arc::as_ptr(&t.objects) as usize, t.part.map(f64::to_bits), [stretch, size]);
        if let Some((_, (pattern, [rgb, cmyk]))) = self.vector_patterns.get(&key) {
            // The inks of every fill count toward the document's color mode.
            self.rgb = self.rgb.saturating_add(*rgb);
            self.cmyk = self.cmyk.saturating_add(*cmyk);
            return Some(Paint::Pattern { pattern: pattern.clone(), xf });
        }
        if self.doc.patterns.len() >= self.chunks.count(MAX_PATTERNS) {
            return None;
        }
        let made = self.vector_swatch(&t.objects, (from_part * to_part).inverse(), Rect::new(0.0, 0.0, w, h), scale)?;
        let pattern = made.0.clone();
        self.vector_patterns.insert(key, (Arc::clone(&t.objects), made));
        Some(Paint::Pattern { pattern, xf })
    }

    /// Measures each drawing once, even when several swatches show different parts of it.
    fn drawing_limits(&mut self, drawing: &Arc<Vec<cd::Object>>) -> DrawingLimits {
        let made = || (Arc::clone(drawing), DrawingLimits::measure(drawing));
        self.pattern_drawings.entry(Arc::as_ptr(drawing) as usize).or_insert_with(made).1
    }

    /// Adds the swatch whose `tile` shows `objects` placed by `to_tile`, with outline lengths
    /// multiplied by `scale`. `None` when the art is empty, when its clipping group doesn't fit the
    /// document, or when it is past [`MAX_PATTERN_ART`], after which no more swatches are made.
    fn vector_swatch(&mut self, objects: &[cd::Object], to_tile: Affine, tile: Rect, scale: f64) -> Option<MadeSwatch> {
        if self.pattern_art_left == 0 {
            return None;
        }
        let Some(left) = self.pattern_art_left.checked_sub(super::copy_cost(objects)) else {
            self.pattern_art_left = 0;
            return None;
        };
        self.pattern_art_left = left;
        let before = [self.rgb, self.cmyk];
        let room = self.room;
        // The drawing of a pattern is a `.cmx` file, whose open curves show their fills.
        let previous = (std::mem::replace(&mut self.pattern_scale, scale), std::mem::take(&mut self.hides_open_fills));
        let art = self.objects(objects, to_tile);
        (self.pattern_scale, self.hides_open_fills) = previous;
        if art.is_empty() {
            return None;
        }
        let Some(art) = self.clipped_to(tile, art) else {
            [self.rgb, self.cmyk] = before;
            self.room = room;
            return None;
        };
        let name = self.names.take(&format!("Pattern {}", self.doc.patterns.len() + 1));
        let paint = Paint::Pattern { pattern: name.clone(), xf: Affine::IDENTITY };
        self.doc.swatches.push(Swatch { name: name.clone(), paint, global: false, spot: false });
        self.doc.patterns.push(PatternDef { tile, ..PatternDef::new(&name, art) });
        Some((name, [self.rgb - before[0], self.cmyk - before[1]]))
    }

    /// `art` in a clipping group the size of `tile` when it reaches past the tile, which the tiles
    /// next to it would show otherwise. `None`, with the limits warning, when the document has no room
    /// for the group and its clipping path.
    fn clipped_to(&mut self, tile: Rect, art: Vec<Arc<Node>>) -> Option<Vec<Arc<Node>>> {
        let reach = tile.inflate(EDGE, EDGE);
        if art.iter().filter_map(|n| n.visual_bounds()).all(|b| reach.contains_rect(b)) {
            return Some(art);
        }
        let path = PathData::from_bezpath(&tile.to_path(0.1));
        if !self.take_room(path.anchor_count(), 2) {
            return None;
        }
        let kind = NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: true, guide: false };
        let mut children = vec![Arc::new(Node::new(self.doc.alloc_id(), kind))];
        children.extend(art);
        Some(vec![Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: true }))])
    }
}

impl DrawingLimits {
    /// Measures all curve objects the CMX pattern reader supplies, including those in groups.
    fn measure(objects: &[cd::Object]) -> Self {
        let mut limits = Self::default();
        let mut stack: Vec<&cd::Object> = objects.iter().collect();
        while let Some(o) = stack.pop() {
            match o {
                cd::Object::Shape(s) => limits.include_shape(s),
                cd::Object::Group { objects, .. } => stack.extend(objects),
                cd::Object::Clip { container, objects } => {
                    limits.include_shape(container);
                    stack.extend(objects);
                }
                cd::Object::Text(t) => {
                    limits.outlined |= t.paragraphs.iter().flat_map(|p| &p.runs).any(|r| r.outline.is_some());
                }
                cd::Object::Image(_) => {}
            }
        }
        limits
    }

    /// Includes the shape's outline flag and measures the geometry and width of shapes in range.
    fn include_shape(&mut self, s: &cd::Shape) {
        self.outlined |= s.outline.is_some();
        let bounds = outline_of(&s.geometry, affine(&s.matrix))
            .filter(|(path, _)| !path.is_empty() && in_range(path))
            .and_then(|(path, _)| path.control_bounds());
        if let Some(bounds) = bounds {
            self.bounds = Some(self.bounds.map_or(bounds, |previous| previous.union(bounds)));
            if let Some(o) = &s.outline {
                let width = outline_width(o, &s.matrix);
                self.widest_outline = self.widest_outline.max(width);
                self.longest_dash = o.dashes.iter().fold(self.longest_dash, |longest, d| longest.max(d * width));
            }
        }
    }

    /// The largest size class from `min` to `max` at which the tile that shows `part`, the drawing as
    /// far as it reaches from the tile's corner, and its outlines and dashes are all within the
    /// document's limits. `None` when there is none, or when no shape of the drawing is in range.
    fn fit_size(self, min: i32, max: i32, [left, bottom, right, top]: [f64; 4], wider: f64) -> Option<i32> {
        let b = self.bounds?.union(Rect::new(left, bottom, right, top));
        let x = (left - b.x0).max(b.x1 - left) * wider;
        let y = (top - b.y0).max(b.y1 - top) / wider;
        let longest = x.max(y).max(self.longest_dash);
        (min..=max).rev().find(|&size| {
            let scale = 32f64.powi(size);
            longest * scale <= crate::MAX_COORD && self.widest_outline * scale <= MAX_OUTLINE_WIDTH
        })
    }
}

/// The tests, and the vector pattern [`tests::tiles`] that the tests of pictures' tiles use too.
#[cfg(test)]
pub(super) mod tests {
    use craft_cdr::synth::{self, V, chunk, list};
    use craft_cdr::synth_cmx as cmx;
    use vectorcraft_doc::appearance::AppearanceItem;

    use super::*;

    const AREA: Rect = Rect::new(0.0, 0.0, 40.0, 40.0);

    /// The fill of a square with 36 × 18 point tiles that show the inch around the center of a
    /// drawing: a red square of half an inch, up and right from the center.
    pub(in crate::cdr) fn tiles() -> cd::VectorTiles {
        let v = V(1300);
        let red = cmx::square(&cmx::attrs(Some(1), None, false), 0, 0, 127_000);
        let page = cmx::page(&[cmx::begin_page(Some((2_540_000, 2_540_000))), cmx::begin_layer("Art", None), red, cmx::end_layer(), cmx::end_page()]);
        let mut parts = vec![cmx::cont(b'4', 1e-7), page];
        parts.extend(cmx::tables());
        let tile = synth::Tile { picture: 9, size: [127_000, 63_500], ..Default::default() };
        let fill = v.vector_pattern(1, tile, [-127_000, 127_000, 127_000, -127_000], false);
        let paints = list(b"doc ", vec![list(b"filt", vec![chunk(b"fild", fill)]), list(b"vect", vec![synth::vpat(9, &cmx::riff(&parts))])]);
        let square = synth::object(v, 1, &[(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(40.0, 40.0, 0.0))], None);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", vec![square])]);
        let bytes = synth::riff(1300, &[chunk(b"vrsn", 1300u16.to_le_bytes().to_vec()), paints, page]);
        let d = craft_cdr::read(&bytes, Default::default()).unwrap();
        let cd::Object::Shape(s) = &d.pages[0].layers[0].objects[0] else { panic!("{d:?}") };
        s.vector_tiles.clone().unwrap()
    }

    /// A black outline of 4 points.
    fn outline() -> cd::Outline {
        cd::Outline {
            width: 4.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: Vec::new(),
            behind_fill: false,
            scale_with: false,
        }
    }

    /// `t` showing `part` of its drawing on tiles of the same scale.
    fn showing(t: &cd::VectorTiles, part: [f64; 4]) -> cd::VectorTiles {
        let mut t = t.clone();
        t.part = part;
        t
    }

    /// `t` with a drawing whose only shape is `change`d.
    fn redrawn(t: &cd::VectorTiles, change: impl FnOnce(&mut cd::Shape)) -> cd::VectorTiles {
        let [cd::Object::Shape(s)] = t.objects.as_slice() else { panic!("{:?}", t.objects) };
        let mut s = s.clone();
        change(&mut s);
        let mut t = t.clone();
        t.objects = Arc::new(vec![cd::Object::Shape(s)]);
        t
    }

    /// The matrix that places the first tile of the paint `t` opens as.
    fn placed(b: &mut Builder, t: &cd::VectorTiles, to_doc: Affine) -> (String, Affine) {
        let Some(Paint::Pattern { pattern, xf }) = b.vector_tile_fill(t, to_doc, AREA) else { panic!("{to_doc:?} has no fill") };
        (pattern, xf)
    }

    fn clips(def: &PatternDef) -> bool {
        matches!(def.art.as_slice(), [n] if matches!(n.kind, NodeKind::Group { clip: true, .. }))
    }

    /// Ordinary fills of one part share a swatch and count its inks each. A fill stretched far
    /// along one axis uses its own swatch with similar scales along both axes.
    #[test]
    fn fills_of_one_part_of_a_drawing_share_a_swatch() {
        let t = tiles();
        let mut b = Builder::new();
        let part = Rect::new(t.part[0], t.part[1], t.part[2], t.part[3]);
        let rows: [(Affine, usize); _] =
            [(Affine::FLIP_Y, 1), (Affine::scale(2.0), 1), (Affine::scale_non_uniform(1.2, 1.0), 1), (Affine::scale_non_uniform(1.0, 16.0), 2)];
        for (inks, (to_doc, swatches)) in (1u64..).zip(rows) {
            let (name, xf) = placed(&mut b, &t, to_doc);
            assert_eq!(b.doc.patterns.len(), swatches, "{to_doc:?}");
            let [a, _, _, d, _, _] = xf.as_coeffs();
            assert!((0.7..1.5).contains(&(a / d).abs()), "{xf:?}");
            let tile = b.doc.pattern(&name).unwrap().tile;
            assert!((tile.area() - part.area()).abs() < 1e-6, "{tile:?}");
            let got = xf.transform_rect_bbox(tile);
            let want = (to_doc * affine(&t.matrix)).transform_rect_bbox(part);
            assert!((got.origin() - want.origin()).hypot() < 1e-6, "{got:?} is not {want:?}");
            assert!((got.size() - want.size()).to_vec2().hypot() < 1e-6, "{got:?} is not {want:?}");
            assert_eq!((b.rgb, b.cmyk), (inks, 0));
        }
        placed(&mut b, &showing(&t, [0.0, 0.0, 36.0, 36.0]), Affine::FLIP_Y);
        assert_eq!(b.doc.patterns.len(), 3);
        assert!(b.notes.is_empty(), "{:?}", b.notes);
    }

    /// An open curve in the drawing of a pattern shows its fill where the open curves of the page
    /// don't, and they still don't after it.
    #[test]
    fn open_curves_of_a_pattern_show_their_fills() {
        let pt = |x, y| cd::Pt { x, y };
        let open =
            cd::SubPath { start: pt(0.0, 0.0), segments: vec![cd::Segment::Line(pt(20.0, 0.0)), cd::Segment::Line(pt(20.0, 20.0))], closed: false };
        let t = redrawn(&tiles(), |s| s.geometry = cd::Geometry::Path(cd::Path { subpaths: vec![open] }));
        let mut b = Builder::new();
        b.hides_open_fills = true;
        let (name, _) = placed(&mut b, &t, Affine::FLIP_Y);
        let [curve] = b.doc.pattern(&name).unwrap().art.as_slice() else { panic!("{:?}", b.doc.patterns) };
        assert_eq!(curve.path_data().unwrap().anchor_count(), 3);
        assert!(curve.appearance.has_visible_fill(), "{:?}", curve.appearance);
        assert_eq!((b.hides_open_fills, b.open_fills_hidden), (true, false));
    }

    #[test]
    fn small_parts_open_at_their_placed_sizes() {
        let mut t = showing(&tiles(), [0.0, 0.0, 0.025, 0.025]);
        t.matrix = cd::Matrix::IDENTITY;
        let mut b = Builder::new();
        let rows: [([f64; 2], bool); _] = [([1.0, 16.0], true), ([20.0, 320.0], false), ([4000.0, 4000.0], false)];
        for ([sx, sy], narrow) in rows {
            let to_doc = Affine::scale_non_uniform(sx, sy);
            let (name, xf) = placed(&mut b, &t, to_doc);
            let def = b.doc.pattern(&name).unwrap();
            let first = xf.transform_rect_bbox(def.tile);
            assert!((first.size().to_vec2() - kurbo::Vec2::new(sx * 0.025, sy * 0.025)).hypot() < 1e-9, "{first:?}");
            assert_eq!(def.tile.width() < MIN_TILE, narrow);
            let [a, _, _, d, _, _] = xf.as_coeffs();
            assert!(a.abs().max(d.abs()) < 1e3, "{xf:?}");
        }
        let (name, _) = placed(&mut b, &t, Affine::scale(3000.0));
        assert_eq!(b.doc.patterns.len(), rows.len());
        assert_eq!(name, b.doc.patterns[2].name);
        assert!(b.notes.is_empty(), "{:?}", b.notes);
    }

    #[test]
    fn enlarged_swatches_keep_paths_that_reach_past_the_tile() {
        let base = tiles();
        let rows: [(f64, Affine); _] = [(5000.0, Affine::scale(1000.0)), (3000.0, Affine::scale_non_uniform(1000.0, 250.0))];
        for (width, placement) in rows {
            let mut t = showing(&redrawn(&base, |s| s.geometry = cd::Geometry::Rect { w: width, h: 1.0, radii: [0.0; 4] }), [0.0, 0.0, 1.0, 1.0]);
            let oversized = redrawn(&t, |s| s.matrix.0[4] = 2.0 * crate::MAX_COORD);
            Arc::make_mut(&mut t.objects).extend(oversized.objects.iter().cloned());
            t.matrix = cd::Matrix::IDENTITY;
            let mut b = Builder::new();
            let (name, xf) = placed(&mut b, &t, placement);
            let def = b.doc.pattern(&name).unwrap();
            assert!(def.tile.width() > 1.0, "art outside the drawing range should not reduce the scale: {:?}", def.tile);
            assert!(clips(def), "{:?}", def.art);
            assert_eq!(xf.transform_rect_bbox(def.tile), placement.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0)));
        }
    }

    /// A long tile and a long dash, here in a group, keep the swatch at the drawing's size, where
    /// both fit.
    #[test]
    fn long_tiles_and_dashes_limit_enlargement() {
        let dashed = |dash: f64| redrawn(&tiles(), |s| s.outline = Some(cd::Outline { dashes: vec![dash, 1.0], ..outline() }));
        let rows: [(f64, [f64; 4], Affine); _] =
            [(2.0, [0.0, 0.0, 150_000.0, 10.0], Affine::scale_non_uniform(0.5, 128.0)), (50_000.0, [0.0, 0.0, 10.0, 10.0], Affine::scale(64.0))];
        for (dash, part, placement) in rows {
            let mut t = showing(&dashed(dash), part);
            t.objects = Arc::new(vec![cd::Object::Group { objects: t.objects.to_vec(), flags: cd::Flags::default() }]);
            t.matrix = cd::Matrix::IDENTITY;
            let mut b = Builder::new();
            let (name, xf) = placed(&mut b, &t, placement);
            let def = b.doc.pattern(&name).unwrap();
            assert_eq!(def.tile, Rect::new(0.0, 0.0, part[2], part[3]));
            assert_eq!(xf.transform_rect_bbox(def.tile), placement.transform_rect_bbox(def.tile));
            let NodeKind::Group { children, clip: true } = &def.art[0].kind else { panic!("{:?}", def.art) };
            let Some([shape]) = children[1].children().map(Vec::as_slice) else { panic!("{children:?}") };
            let stroke = shape.appearance.stroke().unwrap();
            assert_eq!(stroke.dash.as_ref().unwrap().pattern, [dash * 4.0, 4.0]);
        }
    }

    #[test]
    fn swatch_tiles_with_unrepresentable_periods_are_refused() {
        let mut t = redrawn(&tiles(), |s| s.geometry = cd::Geometry::Rect { w: 1.0, h: 5000.0, radii: [0.0; 4] });
        t.matrix = cd::Matrix::IDENTITY;
        let rows: [([f64; 4], Affine); _] =
            [([0.0, 0.0, MIN_TILE, 1.0], Affine::scale_non_uniform(1.0, 1024.0)), ([0.0, 0.0, 1.0, 1e308], Affine::scale_non_uniform(100.0, 1e-308))];
        for (part, xf) in rows {
            let mut b = Builder::new();
            assert!(b.vector_tile_fill(&showing(&t, part), xf, AREA).is_none(), "{part:?}, {xf:?}");
            assert_eq!(b.notes, [Warning::UnsupportedFills]);
        }
    }

    #[test]
    fn a_drawing_with_only_out_of_range_art_makes_no_swatch() {
        let t = redrawn(&tiles(), |s| s.matrix.0[4] = 2.0 * crate::MAX_COORD);
        let mut b = Builder::new();
        assert!(b.vector_tile_fill(&t, Affine::scale(1000.0), AREA).is_none());
        assert!(b.doc.patterns.is_empty());
        assert_eq!(b.pattern_art_left, MAX_PATTERN_ART);
    }

    #[test]
    fn vector_tiles_keep_their_period_at_small_scales() {
        let mut t = showing(&redrawn(&tiles(), |s| s.outline = Some(outline())), [0.0, 0.0, MIN_TILE, 10_000.0]);
        t.matrix = cd::Matrix::IDENTITY;
        let mut b = Builder::new();
        let (name, xf) = placed(&mut b, &t, Affine::scale_non_uniform(1.0, 1e-5));
        let def = b.doc.pattern(&name).unwrap();
        let (w, h) = def.period();
        assert!((xf.transform_rect_bbox(Rect::new(0.0, 0.0, w, h)).width() - MIN_TILE).abs() < 1e-9);
        assert!((xf.transform_rect_bbox(Rect::new(0.0, 0.0, w, h)).height() - 0.1).abs() < 1e-9);
    }

    #[test]
    fn swatch_sizes_keep_placed_outline_lengths() {
        let t = redrawn(&tiles(), |s| s.outline = Some(cd::Outline { dashes: vec![2.0, 1.0], ..outline() }));
        let mut b = Builder::new();
        for scale in [64.0, 1.0, 0.03125] {
            let to_doc = Affine::scale(scale);
            let (name, xf) = placed(&mut b, &t, to_doc);
            let def = b.doc.pattern(&name).unwrap();
            let NodeKind::Group { children, clip: true } = &def.art[0].kind else { panic!("{:?}", def.art) };
            let stroke = children[1].appearance.stroke().unwrap();
            let [placement, _, _, _, _, _] = xf.as_coeffs();
            let [want, _, _, _, _, _] = (to_doc * affine(&t.matrix)).as_coeffs();
            assert!((placement * stroke.width - want * 4.0).abs() < 1e-9);
            let dash = stroke.dash.as_ref().unwrap();
            assert!((placement * dash.pattern[0] - want * 8.0).abs() < 1e-9);
            assert!((placement * dash.pattern[1] - want * 4.0).abs() < 1e-9);
        }
        // The small placement shares the swatch of the drawing's own size.
        assert_eq!(b.doc.patterns.len(), 2);
        assert_eq!(b.stroke(&outline(), &cd::Matrix::IDENTITY).width, 4.0);
    }

    /// An outline of 2,000 points, wider than a stroke may be, keeps its placed width and dashes on
    /// a swatch smaller than the drawing.
    #[test]
    fn outlines_past_the_width_limit_shrink_the_swatch() {
        let t = redrawn(&tiles(), |s| {
            s.matrix = cd::Matrix([4.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            s.outline = Some(cd::Outline { width: 1000.0, scale_with: true, dashes: vec![2.0, 1.0], ..outline() });
        });
        let mut b = Builder::new();
        for scale in [1000.0, 0.03125] {
            let placement = Affine::scale(scale);
            let (name, xf) = placed(&mut b, &t, placement);
            let def = b.doc.pattern(&name).unwrap();
            let NodeKind::Group { children, clip: true } = &def.art[0].kind else { panic!("{:?}", def.art) };
            let stroke = children[1].appearance.stroke().unwrap();
            let factor = xf.as_coeffs()[0];
            let want = (placement * affine(&t.matrix)).as_coeffs()[0] * 2000.0;
            assert!((factor * stroke.width - want).abs() < want * 1e-9);
            assert!((factor * stroke.dash.as_ref().unwrap().pattern[0] - 2.0 * want).abs() < want * 1e-9);
        }
        assert_eq!(b.doc.patterns.len(), 1);
    }

    #[test]
    fn hairlines_scale_and_scaled_dashes_stay_in_range() {
        let mut b = Builder::new();
        let hairline = cd::Outline { width: 0.0, dashes: vec![2.0, 1.0], ..outline() };
        let page = b.stroke(&hairline, &cd::Matrix::IDENTITY);
        b.pattern_scale = 32.0;
        let tile = b.stroke(&hairline, &cd::Matrix::IDENTITY);
        assert_eq!(tile.width, page.width * b.pattern_scale);
        assert_eq!(tile.dash.unwrap().pattern, page.dash.unwrap().pattern.iter().map(|d| d * b.pattern_scale).collect::<Vec<_>>());
        let long = cd::Outline { dashes: vec![crate::MAX_COORD / 32.0, 1.0], ..outline() };
        let tile = b.stroke(&long, &cd::Matrix::IDENTITY);
        assert_eq!(tile.dash.unwrap().pattern, [crate::MAX_COORD, tile.width]);
    }

    #[test]
    fn cached_pattern_inks_and_later_colors_count_past_u32() {
        let ink = cd::Color::Cmyk([1.0, 0.0, 0.0, 0.0]);
        let t = redrawn(&tiles(), |s| s.outline = Some(cd::Outline { color: ink.clone(), ..outline() }));
        let mut b = Builder::new();
        let (name, _) = placed(&mut b, &t, Affine::FLIP_Y);
        let start = u64::from(u32::MAX);
        (b.rgb, b.cmyk) = (start, start);
        let (reused, _) = placed(&mut b, &t, Affine::FLIP_Y);
        assert_eq!(reused, name);
        b.paint(&cd::Color::Rgb([1.0, 0.0, 0.0]));
        b.paint(&ink);
        assert_eq!((b.rgb, b.cmyk), (start + 2, start + 2));
    }

    #[test]
    fn vector_tile_size_limits_use_the_part_placement_and_swatch() {
        let t = redrawn(&tiles(), |s| s.outline = Some(outline()));
        let rows: [([f64; 4], Affine); _] = [
            ([0.0, 0.0, 0.005, 1.0], Affine::scale(32.0)),
            ([0.0, 0.0, 1.0, 1.0], Affine::scale_non_uniform(0.005, 32.0)),
            // A part past the document's range, placed within it.
            ([0.0, 0.0, 1.25 * crate::MAX_COORD, 0.025], Affine::scale_non_uniform(0.5, 1e4)),
            // 4,000 × 4,000 tiles.
            ([0.0, 0.0, 1.0, 1.0], Affine::scale(0.01)),
            // Both sides along one line.
            ([0.0, 0.0, 10.0, 10.0], Affine::new([1.0, 1.0, 1.0, 1.0, 0.0, 0.0])),
            ([0.0, 0.0, 10.0, 10.0], Affine::translate((2.0 * crate::MAX_COORD, 0.0))),
        ];
        for (part, xf) in rows {
            let mut t = showing(&t, part);
            t.matrix = cd::Matrix::IDENTITY;
            let mut b = Builder::new();
            assert!(b.vector_tile_fill(&t, xf, AREA).is_none(), "{part:?}, {xf:?}");
            assert!(b.notes.contains(&Warning::UnsupportedFills));
            assert!(b.doc.patterns.is_empty());
        }
    }

    /// Art that reaches past its tile, by its path or by its stroke alone, is clipped to the tile;
    /// art that ends at the tile's edges is not.
    #[test]
    fn art_past_the_tile_is_clipped_to_it() {
        let t = tiles();
        let stroked = redrawn(&t, |s| s.outline = Some(outline()));
        let rows: [(cd::VectorTiles, bool); _] = [(t.clone(), false), (showing(&t, [0.0, 0.0, 18.0, 36.0]), true), (stroked, true)];
        for (fill, clipped) in rows {
            let mut b = Builder::new();
            let (name, _) = placed(&mut b, &fill, Affine::FLIP_Y);
            let def = b.doc.pattern(&name).unwrap();
            assert_eq!(clips(def), clipped, "{:?}", def.art);
            let [art] = def.art.as_slice() else { panic!("{:?}", def.art) };
            if let NodeKind::Group { children, .. } = &art.kind {
                let [clip, shape] = children.as_slice() else { panic!("{children:?}") };
                let NodeKind::Path { path, clipping: true, .. } = &clip.kind else { panic!("{:?}", clip.kind) };
                assert_eq!(path.bounds(), Some(def.tile));
                assert!(matches!(shape.kind, NodeKind::Path { clipping: false, .. }), "{:?}", shape.kind);
            }
        }
    }

    /// A clipped swatch takes the room of its drawing, its clipping path and the group around them from
    /// what a saved document may hold. One that doesn't fit is left out and takes none.
    #[test]
    fn swatches_past_what_a_saved_document_may_hold_are_left_out() {
        use super::super::room::Room;
        let t = showing(&tiles(), [0.0, 0.0, 18.0, 36.0]);
        let mut b = Builder::new();
        placed(&mut b, &t, Affine::FLIP_Y);
        let taken = Room { anchors: Room::FULL.anchors - b.room.anchors, objects: Room::FULL.objects - b.room.objects };
        assert_eq!(taken, Room { anchors: 8, objects: 3 });
        for room in [Room { anchors: 7, ..taken }, Room { objects: 2, ..taken }] {
            let mut b = Builder::new();
            b.room = room;
            assert!(b.vector_tile_fill(&t, Affine::FLIP_Y, AREA).is_none(), "{room:?}");
            assert_eq!((b.room, b.notes.as_slice()), (room, [Warning::TooDeep, Warning::UnsupportedFills].as_slice()));
            assert_eq!((b.doc.patterns.len(), b.rgb, b.cmyk), (0, 0, 0));
        }
    }

    /// At ordinary sizes the swatch keeps the drawing's proportions and its outline widths.
    /// The fill matrix stretches both.
    #[test]
    fn a_drawing_with_outlines_keeps_its_proportions() {
        let t = redrawn(&tiles(), |s| s.outline = Some(outline()));
        let mut b = Builder::new();
        for to_doc in [Affine::FLIP_Y, Affine::scale_non_uniform(1.0, 16.0)] {
            let (name, xf) = placed(&mut b, &t, to_doc);
            let [def] = b.doc.patterns.as_slice() else { panic!("{:?}", b.doc.patterns) };
            assert_eq!(def.name, name);
            assert!((def.tile.width() - 72.0).abs() < 1e-3 && (def.tile.height() - 72.0).abs() < 1e-3, "{:?}", def.tile);
            let NodeKind::Group { children, clip: true } = &def.art[0].kind else { panic!("{:?}", def.art) };
            let [_, AppearanceItem::Stroke(stroke)] = children[1].appearance.items.as_slice() else { panic!("{children:?}") };
            assert_eq!(stroke.width, 4.0);
            let [a, _, _, d, _, _] = xf.as_coeffs();
            let [ta, _, _, td, _, _] = (to_doc * affine(&t.matrix)).as_coeffs();
            assert_eq!((a, d), (ta, -td));
        }
    }

    /// Fills past the number of swatches, past the art all swatches may take or without a tile large
    /// enough are left out with the warning, and one whose swatch is made still opens.
    #[test]
    fn fills_past_a_limit_are_left_out() {
        use vectorcraft_doc::source::Chunks;

        let t = tiles();
        let other = showing(&t, [0.0, 0.0, 36.0, 36.0]);
        let one = crate::cdr::copy_cost(&t.objects);
        // The chunks, the swatches made before the fill, the room for art, the fill and whether it opens.
        let rows = [
            (1, MAX_PATTERNS - 1, one, &other, true),
            (1, MAX_PATTERNS, one, &other, false),
            #[cfg(not(target_family = "wasm"))]
            (2, MAX_PATTERNS, one, &other, true),
            #[cfg(not(target_family = "wasm"))]
            (2, 2 * MAX_PATTERNS, one, &other, false),
            (1, 1, one - 1, &other, false),
            (1, 1, one, &showing(&t, [0.0, 0.0, 1e-3, 36.0]), false),
            (1, 1, one, &showing(&t, [0.0, 0.0, f64::INFINITY, 36.0]), false),
        ];
        for (chunks, made, art_left, fill, opens) in rows {
            let mut b = Builder::in_chunks(Chunks::of(chunks, 1));
            placed(&mut b, &t, Affine::FLIP_Y);
            let def = b.doc.patterns[0].clone();
            b.doc.patterns.resize(made, def);
            b.pattern_art_left = art_left;
            placed(&mut b, &t, Affine::scale(2.0));
            assert!(b.notes.is_empty(), "{:?}", b.notes);
            assert_eq!(b.vector_tile_fill(fill, Affine::FLIP_Y, AREA).is_some(), opens, "{made} made, {:?}", fill.part);
            assert_eq!(b.notes.contains(&Warning::UnsupportedFills), !opens);
            assert_eq!(b.doc.patterns.len(), made + usize::from(opens));
        }
        let mut b = Builder::new();
        b.pattern_art_left = one;
        let clipped = showing(&t, [0.0, 0.0, 18.0, 36.0]);
        let (name, _) = placed(&mut b, &clipped, Affine::FLIP_Y);
        assert!(clips(b.doc.pattern(&name).unwrap()));
        assert_eq!(b.pattern_art_left, 0);
        let small = showing(&t, [0.0, 0.0, 18.0, 18.0]);
        assert!(b.vector_tile_fill(&small, Affine::FLIP_Y, AREA).is_none());
        assert_eq!(b.notes, [Warning::UnsupportedFills]);
        assert_eq!(placed(&mut b, &clipped, Affine::FLIP_Y).0, name);
        assert_eq!(b.doc.patterns.len(), 1);
    }

    /// A container whose outline is behind its fill has the pattern on its clipping path only, not on
    /// the shape that holds the outline.
    #[test]
    fn a_container_keeps_its_pattern_on_the_clipping_path() {
        let geometry = cd::Geometry::Rect { w: 40.0, h: 40.0, radii: [0.0; 4] };
        let behind = cd::Outline { behind_fill: true, ..outline() };
        let plain = cd::Shape::new(geometry, cd::Matrix::IDENTITY, None, Some(behind));
        let container = Box::new(cd::Shape { vector_tiles: Some(tiles()), ..plain.clone() });
        let clip = cd::Object::Clip { container, objects: vec![cd::Object::Shape(Box::new(plain))] };
        let mut b = Builder::new();
        let art = b.objects(&[clip], Affine::FLIP_Y);
        let [pair] = art.as_slice() else { panic!("{art:?}") };
        let Some([outline, group]) = pair.children().map(Vec::as_slice) else { panic!("{pair:?}") };
        let fills = |n: &Node| n.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Pattern { .. })).count();
        assert_eq!(fills(outline), 0, "{outline:?}");
        let Some([clip, _]) = group.children().map(Vec::as_slice) else { panic!("{group:?}") };
        assert_eq!(fills(clip), 1, "{clip:?}");
    }

    /// The spot colors of a pattern's drawing stay spot colors, on a shape and on a clipping
    /// container: its art links to their swatches, and its own swatch takes a name they leave free.
    #[test]
    fn spot_colors_of_a_drawing_become_swatches() {
        let spot = cd::Color::Spot { name: "Pattern 1".into(), tint: 1.0, look: Some([1.0, 0.0, 0.0]) };
        let t = redrawn(&tiles(), |s| s.fill = Some(spot));
        let square = cd::Geometry::Rect { w: 40.0, h: 40.0, radii: [0.0; 4] };
        let plain = cd::Shape::new(square, cd::Matrix::IDENTITY, None, None);
        let filled = Box::new(cd::Shape { vector_tiles: Some(t), ..plain.clone() });
        let clipping = cd::Object::Clip { container: filled.clone(), objects: vec![cd::Object::Shape(Box::new(plain))] };
        for object in [cd::Object::Shape(filled), clipping] {
            let layer =
                cd::Layer { name: "L".into(), kind: cd::LayerKind::Drawing, flags: cd::Flags::default(), objects: vec![object], guides: vec![] };
            let d = cd::Drawing {
                version: 1300,
                page_size: None,
                pages: vec![cd::Page { size: None, layers: vec![layer] }],
                master: vec![],
                guides: vec![],
                warnings: vec![],
                left_out: Default::default(),
                open_curves_filled: None,
            };
            let doc = Builder::new().document(&d);
            let [def] = doc.patterns.as_slice() else { panic!("{:?}", doc.patterns) };
            assert_ne!(def.name, "Pattern 1");
            let [art] = def.art.as_slice() else { panic!("{:?}", def.art) };
            let Paint::Solid { swatch, .. } = art.appearance.items[0].paint() else { panic!("{:?}", art.appearance) };
            assert_eq!(swatch.as_deref(), Some("Pattern 1"));
            assert_eq!(doc.swatches.iter().filter(|s| s.name == "Pattern 1" && s.spot).count(), 1);
        }
    }
}
