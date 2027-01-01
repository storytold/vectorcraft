//! Fills of repeated tiles (two-color patterns, bitmaps and textures) as pattern swatches. A small
//! two-color picture becomes a tile of paths, which keeps its colors as inks and spot swatches; any
//! other picture becomes a tile of the image a placed bitmap opens as. Shapes filled with one
//! picture in one pair of colors share one swatch while their tiles have similar proportions and
//! sizes, and each fill places and sizes the tiles for itself. The limits here are VectorCraft's own.

use std::collections::HashMap;
use std::sync::Arc;

use craft_cdr::Warning;
use craft_cdr::model::{self as cd, Pixels, Raster};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::appearance::{Appearance, AppearanceItem, FillLayer};
use vectorcraft_doc::geom::{FillRule, PathData};
use vectorcraft_doc::{Node, NodeKind, PatternDef};

use super::bitmaps::{image_kind, mono_colors, shows_pixels};
use super::shapes::{Builder, affine};

/// The most pattern swatches made for each chunk of a drawing: as many as the `.ai` importer makes.
pub(super) const MAX_PATTERNS: usize = 4096;
/// The most tiles one fill may lay over its shape's box, a margin of [`TILE_MARGIN`] rows and
/// columns included. The canvas draws one tile and repeats it, and what places tiles one by one
/// has a lower limit of its own ([`PatternDef::offsets_covering`]).
const MAX_TILES: f64 = 10_000_000.0;
const TILE_MARGIN: f64 = 8.0;
/// The shortest tile side, in points.
pub(super) const MIN_TILE: f64 = 0.01;
/// The most pixels of a two-color picture drawn as paths: 128 × 128.
const MAX_VECTOR_PIXELS: u64 = 1 << 14;
/// The most rectangles one two-color picture is drawn with; a busier one becomes an image.
const MAX_CELLS: usize = 4096;
/// The most rectangles all two-color pictures are drawn with for each chunk of a drawing; the pictures
/// after them become images.
pub(super) const MAX_ALL_CELLS: usize = 1 << 18;

/// A color as a map key: its model, its values' bits, and a spot color's name.
type InkKey = (u8, [u32; 4], String);
/// A picture's address, the colors of its 1-bit pixels, and the [`size_class`] of its tile.
type TileKey = (usize, [Option<InkKey>; 2], [i32; 2]);
/// A pattern swatch: its name, its tile's size, and whether paths in the picture's inks draw it.
type MadeSwatch = (String, [f64; 2], bool);
/// Cached pictures and swatches. `None` means the picture could not be stored or the art did not fit.
pub(super) type Made = HashMap<TileKey, (Arc<Raster>, Option<MadeSwatch>)>;

impl Builder {
    /// Whether the pattern limit is reached. It holds for the swatches of all fills, those of vector
    /// patterns included, and for the pictures tried here.
    fn patterns_full(&self) -> bool {
        self.doc.patterns.len().max(self.patterns.len()) >= self.chunks.count(MAX_PATTERNS)
    }

    /// Whether a gray mask tile can reuse a pattern or has room for a new one.
    pub(super) fn gray_pattern_has_room(&self, raster: Option<&Arc<Raster>>, xf: Affine) -> bool {
        !self.patterns_full()
            || raster.is_some_and(|r| {
                let key = (Arc::as_ptr(r) as usize, [None, None], size_class(tile_size(r, xf)));
                self.patterns.get(&key).is_some_and(|(_, made)| made.is_some())
            })
    }

    /// Fill `t` of a shape with the box `area` in the document, placed by `to_doc`, as pattern
    /// paint. `None` when its picture shows no pixels, or, with the unsupported-fills warning, when
    /// it is past a limit or can't be stored.
    pub(super) fn tile_fill(&mut self, t: &cd::Tiles, to_doc: Affine, area: Rect) -> Option<Paint> {
        if !shows_pixels(&t.raster, t.mono.as_ref()) {
            return None;
        }
        let paint = self.pattern_fill(&t.raster, t.mono.as_ref(), to_doc * affine(&t.matrix), area);
        if paint.is_none() {
            self.note(Warning::UnsupportedFills);
        }
        paint
    }

    /// Pattern paint for a shape with the box `area` that shows picture `r`, its 1-bit pixels in the
    /// colors of `mono`, on tiles whose first one `xf` places, from pixel space. `None` when it is
    /// past a limit or can't be stored.
    pub(super) fn pattern_fill(&mut self, r: &Arc<Raster>, mono: Option<&cd::Mono>, xf: Affine, area: Rect) -> Option<Paint> {
        let (w, h) = (f64::from(r.width), f64::from(r.height));
        if !lays_tiles(xf, w, h, area) {
            return None;
        }
        let size = tile_size(r, xf);
        // Taken for every fill, so that the inks of each one drawn with paths count toward the
        // document's color mode.
        let counts = (self.rgb, self.cmyk);
        let two_inks = mono.filter(|_| matches!(r.pixels, Pixels::Mono(_)));
        let inks = two_inks.map(|m| [&m.foreground, &m.background].map(|c| c.as_ref().map(|c| self.paint(c))));
        let ink_keys = two_inks.map_or([None, None], |m| [&m.foreground, &m.background].map(|c| c.as_ref().map(ink_key)));
        let key = (Arc::as_ptr(r) as usize, ink_keys, size_class(size));
        let made = match self.patterns.get(&key) {
            Some((_, made)) => made.clone(),
            None if self.patterns_full() => None,
            None => {
                // The swatch's tile is as large as the first fill's.
                let made = self.tile_art(r, mono, inks, size).map(|art| {
                    let name = self.names.take(&format!("Pattern {}", self.doc.patterns.len() + 1));
                    let def = PatternDef { tile: Rect::new(0.0, 0.0, size[0], size[1]), ..PatternDef::new(&name, art) };
                    let paint = Paint::Pattern { pattern: name.clone(), xf: Affine::IDENTITY };
                    self.doc.swatches.push(Swatch { name: name.clone(), paint, global: false, spot: false });
                    let in_inks = !def.art.iter().any(|n| matches!(n.kind, NodeKind::Image(_)));
                    self.doc.patterns.push(def);
                    (name, size, in_inks)
                });
                self.patterns.insert(key, (Arc::clone(r), made.clone()));
                made
            }
        };
        if !made.as_ref().is_some_and(|(_, _, in_inks)| *in_inks) {
            (self.rgb, self.cmyk) = counts;
        }
        let (pattern, [tile_w, tile_h], _) = made?;
        // From the swatch's tile to this fill's first one.
        Some(Paint::Pattern { pattern, xf: xf * Affine::scale_non_uniform(w / tile_w, h / tile_h) })
    }

    /// Makes the art of a tile `size` big from the origin that shows picture `r`. Small two-color
    /// pictures use paths in `inks` (of their foreground and background pixels) when their
    /// rectangles fit the anchor budget. Other pictures use an image, with 1-bit pixels in the
    /// colors of `mono`. Returns `None` if the art does not fit or the picture cannot be stored.
    fn tile_art(&mut self, r: &Arc<Raster>, mono: Option<&cd::Mono>, inks: Option<[Option<Paint>; 2]>, size: [f64; 2]) -> Option<Vec<Arc<Node>>> {
        let to_tile = Affine::scale_non_uniform(size[0] / f64::from(r.width), size[1] / f64::from(r.height));
        // Each rectangle has four anchors.
        let most = MAX_CELLS.min(self.cells_left).min(self.room.anchors / 4);
        if let Some(parts) = inks.and_then(|inks| two_color(r, inks, most)) {
            let anchors = parts.iter().map(|(cells, _)| 4 * cells.len()).sum();
            if !self.take_room(anchors, parts.len()) {
                return None;
            }
            return Some(
                parts
                    .into_iter()
                    .map(|(cells, paint)| {
                        self.cells_left = self.cells_left.saturating_sub(cells.len());
                        let mut path = BezPath::new();
                        for cell in &cells {
                            path.extend(cell.path_elements(0.1));
                        }
                        let path = PathData::from_bezpath(&(to_tile * path));
                        let kind = NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false };
                        let mut n = Node::new(self.doc.alloc_id(), kind);
                        n.appearance = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(paint))], ..Appearance::default() }.into();
                        Arc::new(n)
                    })
                    .collect(),
            );
        }
        let colors = mono_colors(r, mono)?;
        let before = self.room;
        if !self.take_room(0, 1) {
            return None;
        }
        let Some(stored) = self.stored_bitmap(r, colors) else {
            self.room = before;
            return None;
        };
        let is_ink = |c: &cd::Color| !matches!(c, cd::Color::Rgb(_) | cd::Color::Gray(_));
        self.pattern_inks_lost |= mono.iter().flat_map(|m| m.foreground.iter().chain(&m.background)).any(is_ink);
        Some(vec![Arc::new(Node::new(self.doc.alloc_id(), image_kind(stored, to_tile)))])
    }
}

/// The lengths of the picture's tile sides in document space.
fn tile_size(r: &Raster, xf: Affine) -> [f64; 2] {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    [a.hypot(b) * f64::from(r.width), c.hypot(d) * f64::from(r.height)]
}

/// Whether tiles of `w` × `h` pixels or points, the first placed by `xf`, can fill a shape in
/// `area`: that tile lies in the document's range, its sides are at least [`MIN_TILE`] long and not
/// in one line, and the fill lays at most [`MAX_TILES`].
pub(super) fn lays_tiles(xf: Affine, w: f64, h: f64, area: Rect) -> bool {
    let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(x, y)| xf * Point::new(x, y));
    if !corners.iter().all(|p| p.x.abs() <= crate::MAX_COORD && p.y.abs() <= crate::MAX_COORD) {
        return false;
    }
    let [a, b, c, d, _, _] = xf.as_coeffs();
    let (tile_w, tile_h) = (a.hypot(b) * w, c.hypot(d) * h);
    let tile = xf * Affine::scale_non_uniform(w, h);
    if tile_w < MIN_TILE || tile_h < MIN_TILE || tile.determinant().abs() < 1e-3 * tile_w * tile_h {
        return false;
    }
    let tiles = tile.inverse().transform_rect_bbox(area);
    (tiles.width() + TILE_MARGIN) * (tiles.height() + TILE_MARGIN) <= MAX_TILES
}

/// The proportions of a tile of `w` × `h` points to the nearest power of 2 and its size to the
/// nearest power of 32. Fills whose tiles agree in both share a swatch: the canvas draws a swatch's
/// tile at one scale for both axes, so one stretched much further along one axis looks blurred.
pub(super) fn size_class([w, h]: [f64; 2]) -> [i32; 2] {
    [(w / h).log2().round() as i32, ((w * h).log2() / 10.0).round() as i32]
}

/// Two-color picture `r` in `inks` as rectangles in pixel space with their paint, in paint order: a
/// background under the foreground pixels, or the pixels of the one color it has. `None` when `r`
/// has other pixels, is larger than [`MAX_VECTOR_PIXELS`] or takes more than `most` rectangles.
fn two_color(r: &Raster, inks: [Option<Paint>; 2], most: usize) -> Option<Vec<(Vec<Rect>, Paint)>> {
    let Pixels::Mono(bits) = &r.pixels else { return None };
    let row = (r.width as usize).div_ceil(8);
    if r.alpha.is_some() || u64::from(r.width) * u64::from(r.height) > MAX_VECTOR_PIXELS || bits.len() != row * r.height as usize {
        return None;
    }
    let whole = || vec![Rect::new(0.0, 0.0, f64::from(r.width), f64::from(r.height))];
    let cells = |bit: u8, most: usize| pixel_cells(bits, row, r.width as usize, bit, most);
    let parts = match inks {
        [Some(fg), Some(bg)] => vec![(whole(), bg), (cells(0, most.checked_sub(1)?)?, fg)],
        [Some(fg), None] => vec![(cells(0, most)?, fg)],
        [None, Some(bg)] => vec![(cells(1, most)?, bg)],
        [None, None] => return None,
    };
    // A picture of one color has no pixels of the other.
    Some(parts.into_iter().filter(|(cells, _)| !cells.is_empty()).collect())
}

/// The pixels of value `bit` in `bits`, rows of `row` bytes that hold `width` pixels, as rectangles
/// that don't overlap: a run of pixels, as far down as the rows repeat it. `None` past `most`.
fn pixel_cells(bits: &[u8], row: usize, width: usize, bit: u8, most: usize) -> Option<Vec<Rect>> {
    let rect = |(x0, x1, y0): (usize, usize, usize), y1: usize| Rect::new(x0 as f64, y0 as f64, x1 as f64, y1 as f64);
    let mut out = Vec::new();
    // The runs of the row above, left to right, each with the row it started in.
    let mut open: Vec<(usize, usize, usize)> = Vec::new();
    let mut rows = 0;
    for (y, line) in bits.chunks_exact(row.max(1)).enumerate() {
        rows = y + 1;
        let is = |x: usize| line.get(x / 8).is_some_and(|b| (b >> (7 - x % 8)) & 1 == bit);
        let mut runs: Vec<(usize, usize, usize)> = Vec::new();
        let mut x = 0;
        while x < width {
            let start = x;
            while x < width && is(x) {
                x += 1;
            }
            if x > start {
                runs.push((start, x, y));
            }
            x += 1;
        }
        for above in open {
            match runs.binary_search_by_key(&above.0, |r| r.0).ok().and_then(|i| runs.get_mut(i)) {
                Some(run) if run.1 == above.1 => run.2 = above.2,
                _ => out.push(rect(above, y)),
            }
        }
        open = runs;
        if out.len() + open.len() > most {
            return None;
        }
    }
    out.extend(open.into_iter().map(|run| rect(run, rows)));
    Some(out)
}

/// Color `c` as a map key.
fn ink_key(c: &cd::Color) -> InkKey {
    let bits = |v: [f32; 4]| v.map(f32::to_bits);
    match c {
        cd::Color::Rgb([r, g, b]) => (0, bits([*r, *g, *b, 0.0]), String::new()),
        cd::Color::Cmyk(v) => (1, bits(*v), String::new()),
        cd::Color::Gray(k) => (2, bits([*k, 0.0, 0.0, 0.0]), String::new()),
        cd::Color::Registration => (3, [0; 4], String::new()),
        cd::Color::Spot { name, tint, look: None } => (4, bits([0.0, 0.0, 0.0, *tint]), name.clone()),
        cd::Color::Spot { name, tint, look: Some([r, g, b]) } => (5, bits([*r, *g, *b, *tint]), name.clone()),
    }
}

/// The tests, and the picture tiles [`tests::tiles`] that the tests of shapes use too.
#[cfg(test)]
pub(super) mod tests {
    use craft_cdr::synth::{self, V, chunk, list};
    use craft_geom::FillRule;
    use vectorcraft_color::Color;

    use super::*;

    /// The tiles of a square filled with an 8 × 2 two-color pattern of 36 × 18 point tiles, as the
    /// reader gives them.
    pub(in crate::cdr) fn tiles() -> cd::Tiles {
        let v = V(1300);
        let inks = [synth::color(2, [0, 100, 0, 0]), synth::color(5, [0, 0, 255, 0])];
        let fill = v.tiles(1, synth::Tile { picture: 9, size: [127_000, 63_500], ..Default::default() }, Some(inks));
        let picture = synth::bmpf(9, 8, &[vec![0b1010_0000], vec![0b0000_1111]]);
        let paints = list(b"doc ", vec![list(b"filt", vec![chunk(b"fild", fill)]), list(b"bmpt", vec![picture])]);
        let square = synth::object(v, 1, &[(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(40.0, 40.0, 0.0))], None);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", vec![square])]);
        let bytes = synth::riff(1300, &[chunk(b"vrsn", 1300u16.to_le_bytes().to_vec()), paints, page]);
        let d = craft_cdr::read(&bytes, Default::default()).unwrap();
        let cd::Object::Shape(s) = &d.pages[0].layers[0].objects[0] else { panic!("{d:?}") };
        s.tiles.clone().unwrap()
    }

    /// `t` with a picture of `width` × `height` pixels whose bits are `bits`.
    fn showing(t: &cd::Tiles, width: u32, height: u32, bits: Vec<u8>) -> cd::Tiles {
        let mut t = t.clone();
        t.raster = Arc::new(Raster { width, height, pixels: Pixels::Mono(bits), alpha: None });
        t
    }

    /// `t` with its 0 bits in `foreground` and its 1 bits in `background`.
    fn inked(t: &cd::Tiles, foreground: Option<cd::Color>, background: Option<cd::Color>) -> cd::Tiles {
        let mut t = t.clone();
        t.mono = Some(cd::Mono { foreground, background });
        t
    }

    const AREA: Rect = Rect::new(0.0, 0.0, 40.0, 40.0);

    #[test]
    fn a_tile_that_cannot_be_stored_takes_no_room() {
        let mut t = tiles();
        t.raster = Arc::new(Raster { width: 2, height: 1, pixels: Pixels::Gray(vec![0]), alpha: None });
        t.mono = None;
        let mut b = Builder::new();
        let room = b.room;
        assert!(b.tile_fill(&t, Affine::IDENTITY, AREA).is_none());
        assert_eq!(b.room, room);
        assert_eq!(b.notes, [Warning::UnsupportedFills]);
    }

    /// A fill is laid only while its tiles are in the document's range, have an area and are not
    /// too many for the shape.
    #[test]
    fn tiles_past_a_limit_are_not_laid() {
        let whole = Rect::new(0.0, 0.0, 1000.0, 1000.0);
        let flip = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        for (xf, area, laid) in [
            (flip, AREA, true),
            // Turned.
            (Affine::new([0.6, 0.8, -0.8, 0.6, 5.0, 5.0]), AREA, true),
            // 1,000 × 1,000 tiles, then 5,000 × 5,000.
            (Affine::scale(0.1), whole, true),
            (Affine::scale(0.02), whole, false),
            (Affine::scale(0.0), AREA, false),
            (Affine::scale(1e-4), Rect::ZERO, false),
            // Both sides along one line.
            (Affine::new([1.0, 1.0, 1.0, 1.0, 0.0, 0.0]), AREA, false),
            (Affine::scale(f64::NAN), AREA, false),
            (Affine::scale(f64::INFINITY), AREA, false),
            (Affine::translate((5e6, 0.0)), AREA, false),
            (Affine::scale(1e6), AREA, false),
        ] {
            assert_eq!(lays_tiles(xf, 10.0, 10.0, area), laid, "{xf:?} over {area:?}");
        }
    }

    /// The pixels of one value become rectangles that cover each of them once: a run goes on down
    /// while the rows repeat it, and the bits past the width are not pixels.
    #[test]
    fn pixels_of_one_value_become_rectangles() {
        // Ten pixels wide.
        let rows = [[0b1100_0001, 0b1011_1111], [0b1100_0001, 0b0011_1111], [0b0110_0000, 0b0100_0000]];
        let cells = pixel_cells(rows.as_flattened(), 2, 10, 1, 100).unwrap();
        for (y, row) in rows.iter().enumerate() {
            for x in 0..10 {
                let at = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let set = (row[x / 8] >> (7 - x % 8)) & 1 == 1;
                assert_eq!(cells.iter().filter(|c| c.contains(at)).count(), usize::from(set), "pixel {x}, {y}");
            }
        }
        assert!(cells.contains(&Rect::new(0.0, 0.0, 2.0, 2.0)), "{cells:?}");
        assert_eq!(cells.len(), 5, "{cells:?}");
        assert!(pixel_cells(rows.as_flattened(), 2, 10, 1, 4).is_none(), "more than four rectangles");
    }

    /// A picture that is too large, or takes too many rectangles by itself or after the pictures
    /// before it, is a tile of an image, which notes that the inks became RGB; the same picture
    /// within the limits is one of paths.
    #[test]
    fn a_busy_two_color_picture_becomes_an_image() {
        let t = tiles();
        let checks = |w: u32, h: u32| {
            let row = |y: u32| vec![if y.is_multiple_of(2) { 0x55 } else { 0xaa }; w.div_ceil(8) as usize];
            showing(&t, w, h, (0..h).flat_map(row).collect())
        };
        for (fill, cells_left, image) in [
            (checks(64, 64), MAX_ALL_CELLS, false),
            // 2,048 rectangles and one for the background.
            (checks(64, 64), 2048, true),
            (checks(128, 128), MAX_ALL_CELLS, true),
            (showing(&t, 256, 128, vec![0; 256 / 8 * 128]), MAX_ALL_CELLS, true),
        ] {
            let mut b = Builder::new();
            b.cells_left = cells_left;
            assert!(b.tile_fill(&fill, Affine::IDENTITY, AREA).is_some());
            let [def] = b.doc.patterns.as_slice() else { panic!("{:?}", b.doc.patterns) };
            assert_eq!(matches!(def.art[0].kind, NodeKind::Image(_)), image, "{} × {}", fill.raster.width, fill.raster.height);
            assert_eq!(b.doc.images.len(), usize::from(image));
            assert_eq!(b.pattern_inks_lost, image);
            // The inks, a CMYK and an RGB one, count toward the color mode only while they are kept.
            assert_eq!((b.rgb, b.cmyk), if image { (0, 0) } else { (1, 1) });
            assert_eq!(b.cells_left, if image { cells_left } else { MAX_ALL_CELLS - 2049 });
        }
    }

    /// A color the pattern does not have leaves its pixels clear, and a pattern without colors is
    /// no fill and no warning.
    #[test]
    fn a_missing_color_leaves_its_pixels_clear() {
        let t = tiles();
        let magenta = Some(cd::Color::Cmyk([0.0, 1.0, 0.0, 0.0]));
        for (fill, shows) in [(inked(&t, magenta.clone(), None), [false, true]), (inked(&t, None, magenta), [true, false])] {
            let mut b = Builder::new();
            assert!(b.tile_fill(&fill, Affine::IDENTITY, AREA).is_some());
            let [def] = b.doc.patterns.as_slice() else { panic!("{:?}", b.doc.patterns) };
            let [art] = def.art.as_slice() else { panic!("{:?}", def.art) };
            assert_eq!(art.appearance.items[0].paint(), &Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)));
            let NodeKind::Path { path, .. } = &art.kind else { panic!("{:?}", art.kind) };
            // The first two pixels of the top row, 4.5 points wide and 9 high: 1, then 0.
            for (x, shown) in [2.0, 6.5].into_iter().zip(shows) {
                let at = Point::new(x, 4.5);
                assert_eq!(craft_geom::hit::fill_contains(&path.to_bezpath(), FillRule::NonZero, at), shown, "at {x}");
            }
        }
        let mut b = Builder::new();
        assert!(b.tile_fill(&inked(&t, None, None), Affine::IDENTITY, AREA).is_none());
        assert!(b.doc.patterns.is_empty() && b.notes.is_empty(), "{:?}", b.notes);
    }

    /// Fills share a swatch while their tiles have similar proportions and sizes; the fill scales
    /// its tile to its own. One stretched far along one axis, or far larger, has its own swatch.
    #[test]
    fn fills_of_similar_tiles_share_a_swatch() {
        let t = tiles();
        let mut b = Builder::new();
        for (to_doc, swatches) in [
            (Affine::IDENTITY, 1),
            (Affine::scale(2.0), 1),
            (Affine::scale_non_uniform(1.2, 1.0), 1),
            (Affine::scale_non_uniform(1.0, 8.0), 2),
            (Affine::scale(100.0), 3),
        ] {
            let Some(Paint::Pattern { pattern, xf }) = b.tile_fill(&t, to_doc, AREA) else { panic!("{to_doc:?} has no fill") };
            assert_eq!(b.doc.patterns.len(), swatches, "{to_doc:?}");
            let got = xf.transform_rect_bbox(b.doc.pattern(&pattern).unwrap().tile);
            let want = (to_doc * affine(&t.matrix)).transform_rect_bbox(Rect::new(0.0, 0.0, 8.0, 2.0));
            assert!((got.origin() - want.origin()).hypot() < 1e-6, "{got:?} is not {want:?}");
            assert!((got.size() - want.size()).to_vec2().hypot() < 1e-6, "{got:?} is not {want:?}");
        }
    }

    /// Fills past the number of swatches a drawing may make are left out with the warning, and one
    /// whose swatch is made still opens.
    #[test]
    fn swatches_past_the_limit_are_left_out() {
        let t = tiles();
        let mut b = Builder::new();
        assert!(b.tile_fill(&t, Affine::IDENTITY, AREA).is_some());
        let raster = &t.raster;
        b.patterns.extend((1..MAX_PATTERNS).map(|at| ((at, [None, None], [0, 0]), (Arc::clone(raster), None))));
        assert_eq!(b.patterns.len(), MAX_PATTERNS);
        assert!(b.tile_fill(&t, Affine::scale(2.0), AREA).is_some());
        assert!(b.notes.is_empty(), "{:?}", b.notes);
        assert!(b.tile_fill(&inked(&t, Some(cd::Color::Gray(1.0)), None), Affine::IDENTITY, AREA).is_none());
        assert_eq!(b.notes, [Warning::UnsupportedFills]);
        assert_eq!(b.doc.patterns.len(), 1);
        let vector = super::super::vector_tiles::tests::tiles();
        assert!(b.vector_tile_fill(&vector, Affine::IDENTITY, AREA).is_some());
        assert_eq!(b.doc.patterns.len(), 2);
        // With room for one more picture, the vector swatch does not take it.
        b.patterns.remove(&(1, [None, None], [0, 0]));
        assert!(b.tile_fill(&inked(&t, Some(cd::Color::Gray(1.0)), None), Affine::IDENTITY, AREA).is_some());
        assert_eq!(b.doc.patterns.len(), 3);
    }

    #[test]
    fn vector_and_picture_swatches_share_the_limit() {
        let mut vector = super::super::vector_tiles::tests::tiles();
        let picture = tiles();
        let mut b = Builder::new();
        for i in 0..MAX_PATTERNS - 1 {
            let left = i as f64 / MAX_PATTERNS as f64;
            vector.part = [left, 0.0, left + 1.0, 1.0];
            assert!(b.vector_tile_fill(&vector, Affine::IDENTITY, AREA).is_some());
        }
        assert!(b.tile_fill(&picture, Affine::IDENTITY, AREA).is_some());
        assert_eq!(b.doc.patterns.len(), MAX_PATTERNS);
        assert!(b.tile_fill(&picture, Affine::scale(100.0), AREA).is_none());
        vector.part = [0.0, 0.0, 2.0, 2.0];
        assert!(b.vector_tile_fill(&vector, Affine::IDENTITY, AREA).is_none());
        assert!(b.tile_fill(&picture, Affine::IDENTITY, AREA).is_some());
        assert_eq!(b.notes, [Warning::UnsupportedFills]);
        assert_eq!(b.doc.patterns.len(), MAX_PATTERNS);

        #[cfg(not(target_family = "wasm"))]
        for (made, opens) in [(MAX_PATTERNS, true), (2 * MAX_PATTERNS, false)] {
            let mut two = Builder::in_chunks(vectorcraft_doc::source::Chunks::of(2, 1));
            two.doc.patterns.resize(made, PatternDef::new("Tile", vec![]));
            assert_eq!(two.tile_fill(&picture, Affine::IDENTITY, AREA).is_some(), opens);
            assert_eq!(two.doc.patterns.len(), made + usize::from(opens));
        }
    }

    /// A swatch uses an image when its paths need too many anchors. A swatch that exceeds the
    /// object limit leaves out the fill and gives both warnings.
    #[test]
    fn swatches_past_what_a_saved_document_may_hold_are_left_out() {
        use super::super::room::Room;
        let paths = tiles();
        let image = showing(&paths, 256, 128, vec![0; 256 / 8 * 128]);
        let anchors_of = |n: &Arc<Node>| if let NodeKind::Path { path, .. } = &n.kind { path.anchor_count() } else { 0 };
        for (t, objects) in [(paths, 2), (image, 1)] {
            let mut b = Builder::new();
            assert!(b.tile_fill(&t, Affine::IDENTITY, AREA).is_some());
            let [def] = b.doc.patterns.as_slice() else { panic!("{:?}", b.doc.patterns) };
            let anchors: usize = def.art.iter().map(anchors_of).sum();
            assert_eq!(def.art.len(), objects);
            assert_eq!(b.room, Room { anchors: Room::FULL.anchors - anchors, objects: Room::FULL.objects - objects });
            for room in [Room { anchors, objects: objects - 1 }, Room { anchors: anchors.saturating_sub(1), objects: 0 }] {
                let mut b = Builder::new();
                b.room = room;
                assert!(b.tile_fill(&t, Affine::IDENTITY, AREA).is_none(), "{room:?}");
                assert_eq!((b.room, b.notes.as_slice()), (room, [Warning::TooDeep, Warning::UnsupportedFills].as_slice()));
                assert_eq!((b.doc.patterns.len(), b.doc.images.len()), (0, 0));
            }
            if let Some(anchors) = anchors.checked_sub(1) {
                let mut b = Builder::new();
                b.room = Room { anchors, objects: 1 };
                assert!(b.tile_fill(&t, Affine::IDENTITY, AREA).is_some());
                let [def] = b.doc.patterns.as_slice() else { panic!("{:?}", b.doc.patterns) };
                assert!(matches!(def.art.as_slice(), [n] if matches!(n.kind, NodeKind::Image(_))));
                assert_eq!(b.room, Room { anchors, objects: 0 });
                assert!(b.notes.is_empty(), "{:?}", b.notes);
            }
        }
    }

    /// A picture stored as an image is stored again in other colors only while the pixels for that
    /// last.
    #[test]
    fn a_picture_is_stored_in_a_bounded_number_of_colors() {
        let t = showing(&tiles(), 256, 128, vec![0x0f; 256 / 8 * 128]);
        let mut b = Builder::new();
        b.recolored_left = 256 * 128;
        for (gray, fills) in [(0.1, true), (0.5, true), (0.9, false), (0.1, true)] {
            let fill = b.tile_fill(&inked(&t, Some(cd::Color::Rgb([gray; 3])), None), Affine::IDENTITY, AREA);
            assert_eq!(fill.is_some(), fills, "{gray}");
        }
        assert_eq!((b.doc.images.len(), b.doc.patterns.len()), (2, 2));
        assert_eq!(b.notes, [Warning::UnsupportedFills]);
        assert!(!b.pattern_inks_lost, "the colors are RGB");
        // Placed bitmaps count too: one stored already opens, one in new colors is left out.
        let (white, black) = (Some([255; 3]), Some([0; 3]));
        assert!(b.stored_bitmap(&t.raster, [white, black]).is_none());
        b.recolored_left = 256 * 128;
        assert!(b.stored_bitmap(&t.raster, [white, black]).is_some());
        assert!(b.stored_bitmap(&t.raster, [black, white]).is_none());
        assert!(b.stored_bitmap(&t.raster, [white, black]).is_some());
    }

    /// The spot colors of a two-color pattern stay spot colors: its tile links to their swatches,
    /// and its own swatch takes a name they leave free.
    #[test]
    fn spot_colors_of_a_pattern_become_swatches() {
        let spot = |name: &str| Some(cd::Color::Spot { name: name.into(), tint: 1.0, look: Some([1.0, 0.0, 0.0]) });
        let t = inked(&tiles(), spot("Pattern 1"), spot("Red ink"));
        let square = cd::Geometry::Rect { w: 40.0, h: 40.0, radii: [0.0; 4] };
        let shape = cd::Shape { tiles: Some(t), ..cd::Shape::new(square, cd::Matrix::IDENTITY, None, None) };
        let objects = vec![cd::Object::Shape(Box::new(shape))];
        let layer = cd::Layer { name: "L".into(), kind: cd::LayerKind::Drawing, flags: cd::Flags::default(), objects, guides: vec![] };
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
        let linked: Vec<_> = def
            .art
            .iter()
            .filter_map(|n| match n.appearance.items.first()?.paint() {
                Paint::Solid { swatch, .. } => swatch.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(linked, ["Red ink", "Pattern 1"]);
        for name in linked {
            assert_eq!(doc.swatches.iter().filter(|s| s.name == name && s.spot).count(), 1, "{name}");
        }
    }
}
