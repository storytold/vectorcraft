//! White art in the Difference and Exclusion blending modes inverts the art below it: the records each
//! format inverts with, the art that must lie under it, and what stays white.

use craft_geom::kurbo::Circle;
use craft_geom::{BezPath, FillRule, Shape, Vec2};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{AppearanceItem, ColorMode, Effect, FillLayer, Knockout, LayerColor, OpacityMask, PatternEdit, StrokeAlign, WidthProfile};

use super::pict_export::polys;
use super::*;
use crate::encode::{OVERSIZED_INVERSIONS, THINNED_OUTLINES, UNCUT_FILLS, UNRESOLVED_FILLS};
use crate::scene::{BLENDING, CLIPPING, INK_INVERSIONS, MASKS, Op, Scene, keeps_look};

const PAGE: Rect = Rect::new(0.0, 0.0, 144.0, 144.0);
/// The white shape: 36 points are half an inch.
const SHAPE: Rect = Rect::new(36.0, 36.0, 72.0, 108.0);
/// [`SHAPE`] in hundredths of a millimeter, the unit of EMF.
const SHAPE_EMF: Rect = Rect::new(1270.0, 1270.0, 2540.0, 3810.0);
/// [`SHAPE`] in 20 units a point, which WMF has on [`PAGE`].
const SHAPE_WMF: Rect = Rect::new(720.0, 720.0, 1440.0, 2160.0);
/// [`SHAPE`] in 16 units a point, which PICT has on [`PAGE`].
const SHAPE_PICT: Rect = Rect::new(576.0, 576.0, 1152.0, 1728.0);
const WHITE: [u8; 3] = [255; 3];

fn white() -> Paint {
    Paint::solid(Color::WHITE)
}

fn rect(r: Rect, fill: Paint) -> Node {
    path(shapes::rectangle(r), fill, Paint::None, 0.0)
}

/// `bp` filled even-odd.
fn even_odd(bp: &BezPath, fill: Paint) -> Node {
    let mut n = path(PathData::from_bezpath(bp), fill, Paint::None, 0.0);
    if let NodeKind::Path { rule, .. } = &mut n.kind {
        *rule = FillRule::EvenOdd;
    }
    n
}

/// A white line across the page, `width` points wide.
fn line(width: f64) -> Node {
    path(shapes::line(Point::new(20.0, 72.0), Point::new(124.0, 72.0)), Paint::None, white(), width)
}

fn dashed_line() -> Node {
    let mut n = line(10.0);
    n.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![10.0, 5.0], offset: 0.0, align_corners: false });
    n
}

fn in_mode(mut n: Node, blend: BlendMode) -> Node {
    n.blend = blend;
    n
}

fn difference(n: Node) -> Node {
    in_mode(n, BlendMode::Difference)
}

fn at_opacity(mut n: Node, opacity: f32) -> Node {
    n.opacity = opacity;
    n
}

/// `n` at half its opacity.
fn faint(n: Node) -> Node {
    at_opacity(n, 0.5)
}

fn isolated(mut n: Node) -> Node {
    n.isolate = true;
    n
}

/// `n` with an opacity mask of the white shape.
fn masked(mut n: Node) -> Node {
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(rect(SHAPE, white()), true)));
    n
}

fn blurred(mut n: Node) -> Node {
    n.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
    n
}

/// A red rectangle over the whole page.
fn ground() -> Node {
    rect(PAGE, red())
}

/// The white shape in Difference.
fn shape() -> Node {
    difference(rect(SHAPE, white()))
}

/// A red shape with a second fill, white in Difference.
fn two_fills() -> Node {
    let mut n = rect(SHAPE, red());
    n.appearance.items.push(AppearanceItem::Fill(FillLayer { blend: BlendMode::Difference, ..FillLayer::new(white()) }));
    n
}

fn group(children: Vec<Node>) -> Node {
    Node::group(NodeId(0), children.into_iter().map(Arc::new).collect())
}

/// A knockout group of `n` and a clear rectangle, which cuts the left part of the shape out of it.
fn with_hole(n: Node) -> Node {
    let mut group = group(vec![n, at_opacity(rect(Rect::new(0.0, 0.0, 54.0, 144.0), blue()), 0.0)]);
    group.knockout = Knockout::On;
    group
}

/// A group of `art` clipped to `r`.
fn clipped(r: Rect, art: Node) -> Node {
    let kind = NodeKind::Path { path: shapes::rectangle(r), rule: FillRule::NonZero, live: None, clipping: true, guide: false };
    let children = vec![Arc::new(Node::new(NodeId(0), kind)), Arc::new(art)];
    Node::new(NodeId(0), NodeKind::Group { children, clip: true })
}

fn page(nodes: Vec<Node>) -> Document {
    doc_with(PAGE.width(), PAGE.height(), nodes)
}

/// What a writer that inverts, and that clips if `clips`, gets of `d`, and the warnings about what looks
/// different.
fn written(d: &Document, clips: bool) -> (Vec<Op>, Vec<String>) {
    let (ops, mut warnings) = Scene::new(d, PAGE, clips).with_inversions(16.0, f64::INFINITY).run();
    warnings.retain(|w| !keeps_look(w));
    (ops, warnings)
}

/// The boxes of the inversions in `ops`.
fn inverted(ops: &[Op]) -> Vec<Rect> {
    ops.iter().filter_map(|op| if let Op::Invert { path, .. } = op { Some(path.bounding_box()) } else { None }).collect()
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= 0.05)
}

/// The closed figure with the corners `points`.
fn polygon(points: impl IntoIterator<Item = (f64, f64)>) -> BezPath {
    let mut bp = BezPath::new();
    for p in points {
        if bp.elements().is_empty() { bp.move_to(p) } else { bp.line_to(p) }
    }
    bp.close_path();
    bp
}

/// The pairs of 16-bit numbers in `data`, each number read by `number`.
fn pairs(data: &[u8], number: fn([u8; 2]) -> i16) -> Vec<(f64, f64)> {
    data.as_chunks::<4>().0.iter().map(|&[a, b, c, d]| (f64::from(number([a, b])), f64::from(number([c, d])))).collect()
}

/// The polygons that the PICT in `bytes` inverts (InvertPoly), in its units. Each has its size, then the top,
/// left, bottom and right of its box, and then the vertical and horizontal position of each point.
fn pict_figures(bytes: &[u8]) -> Vec<BezPath> {
    let figure = |data: &[u8]| {
        let numbers = pairs(&data[2..], i16::from_be_bytes);
        let figure = polygon(numbers[2..].iter().map(|&(y, x)| (x, y)));
        let ((top, left), (bottom, right)) = (numbers[0], numbers[1]);
        assert_eq!(figure.bounding_box(), Rect::new(left, top, right, bottom));
        figure
    };
    polys(bytes).into_iter().filter(|(opcode, _)| *opcode == 0x0073).map(|(_, data)| figure(data)).collect()
}

/// The one figure of straight sides that `out`, a file of `kind`, inverts, in the units of the file.
fn figure(out: &Output, kind: Kind) -> BezPath {
    match kind {
        Kind::Emf => {
            // After the path: EMR_SETROP2 to R2_NOT (6), EMR_FILLPATH with the box of the path, and
            // EMR_SETROP2 back to R2_COPYPEN (13).
            let records = emf_records(&out.bytes);
            let at = records.iter().position(|(kind, r)| *kind == 20 && u32_at(r, 8) == 6).expect("R2_NOT");
            let [_, (62, fill), (20, back)] = &records[at..at + 3] else { panic!("{:?}", kinds(&records[at..])) };
            assert_eq!(u32_at(back, 8), 13);
            let start = records[..at].iter().rposition(|(kind, _)| *kind == 59).expect("EMR_BEGINPATH");
            let mut points = vec![];
            for (kind, r) in &records[start..at] {
                // EMR_MOVETOEX has one point, and EMR_POLYLINETO a box and a count before its points.
                let from = match kind {
                    27 => 8,
                    6 => 28,
                    _ => continue,
                };
                points.extend(r[from..].as_chunks::<8>().0.iter().map(|p| (f64::from(i32_at(p, 0)), f64::from(i32_at(p, 4)))));
            }
            let figure = polygon(points);
            let side = |at: usize| f64::from(i32_at(fill, at));
            assert_eq!(figure.bounding_box(), Rect::new(side(8), side(12), side(16), side(20)));
            figure
        }
        Kind::Wmf => {
            // META_SETROP2 to the same modes around one META_POLYPOLYGON of one polygon.
            let records = wmf_records(&out.bytes);
            let mode = |mode: u16| records.iter().position(|(kind, r)| *kind == 0x0104 && u16_at(r, 6) == mode);
            let (on, off) = mode(6).zip(mode(13)).expect("R2_NOT, then R2_COPYPEN");
            let drawn: Vec<&[u8]> = records[on..off].iter().filter(|(kind, _)| *kind == 0x0538).map(|(_, r)| *r).collect();
            assert_eq!((drawn.len(), u16_at(drawn[0], 6)), (1, 1));
            polygon(pairs(&drawn[0][10..], i16::from_le_bytes))
        }
        Kind::Pict => {
            let mut figures = pict_figures(&out.bytes);
            assert_eq!(figures.len(), 1);
            figures.remove(0)
        }
    }
}

#[test]
fn white_in_difference_inverts_what_is_below_it_in_each_format() {
    let d = page(vec![ground(), shape()]);
    for (kind, want) in [(Kind::Emf, SHAPE_EMF), (Kind::Wmf, SHAPE_WMF), (Kind::Pict, SHAPE_PICT)] {
        let out = export(&d, PAGE, kind).unwrap();
        assert!(out.warnings.is_empty() && !out.changes_look, "{kind:?}: {:?}", out.warnings);
        assert_eq!(figure(&out, kind).bounding_box(), want, "{kind:?}");
    }
}

/// It shows at every angle, also on a page so wide that a unit of its WMF or PICT is about a third of a point.
#[test]
fn a_line_thinner_than_a_device_unit_is_inverted_wide_enough_to_show() {
    for side in [PAGE.width(), 10_000.0] {
        let page = Rect::new(0.0, 0.0, side, side);
        for half in [(40.0, 0.0), (40.0, 17.0), (40.0, 40.0), (17.0, 40.0), (0.0, 40.0), (-17.0, 40.0), (-40.0, 40.0), (-40.0, 17.0)] {
            let half = Vec2::from(half);
            // A pen draws the line without a width profile, and the one with it is a filled outline.
            for profile in [None, Some(WidthProfile { points: vec![(0.0, 0.2, 0.2), (1.0, 0.2, 0.2)] })] {
                let mut thin = path(shapes::line(page.center() - half, page.center() + half), Paint::None, white(), 0.001);
                thin.appearance.stroke_mut().unwrap().profile = profile.clone();
                let d = doc_with(side, side, vec![rect(page, red()), difference(thin)]);
                for kind in [Kind::Emf, Kind::Wmf, Kind::Pict] {
                    let out = export(&d, page, kind).unwrap();
                    let name = format!("{kind:?}, {half:?}, {side}, {profile:?}");
                    assert!(!out.changes_look, "{name}: {:?}", out.warnings);
                    let drawn = figure(&out, kind);
                    let length = drawn.bounding_box().size().to_vec2().hypot();
                    let width = drawn.area().abs() / length;
                    assert!(length > 200.0 && (0.5..3.0).contains(&width), "{name}: {length} long, {width} wide");
                }
            }
        }
    }
}

/// `r` with a white stroke `width` points wide on its `align` side.
fn framed(r: Rect, width: f64, align: StrokeAlign) -> Node {
    let mut n = path(shapes::rectangle(r), Paint::None, white(), width);
    n.appearance.stroke_mut().unwrap().align = align;
    n
}

/// The widths of the inverted outlines around `perimeter` in `ops`, in the units of [`written`].
fn inverted_widths(ops: &[Op], perimeter: f64) -> Vec<f64> {
    let area = |op: &Op| if let Op::Invert { path, .. } = op { Some(path.area().abs()) } else { None };
    ops.iter().filter_map(area).map(|area| 16.0 * area / perimeter).collect()
}

/// A stroke inside or outside of its path is written as its filled outline. The stroke, its object or a group around
/// it can have the blending mode.
#[test]
fn a_thin_stroke_on_one_side_of_its_path_is_inverted_wide_enough_to_show() {
    for (align, limits) in [(StrokeAlign::Inside, 1.38..1.42), (StrokeAlign::Outside, 1.41..1.45)] {
        // Four fifths of a device unit.
        let plain = || framed(SHAPE, 0.05, align);
        let mut own = plain();
        own.appearance.stroke_mut().unwrap().blend = BlendMode::Difference;
        for (name, art) in [("its own", own), ("the object's", difference(plain())), ("a group's", difference(group(vec![plain()])))] {
            let (ops, warnings) = written(&page(vec![ground(), art]), true);
            let widths = inverted_widths(&ops, SHAPE.perimeter(0.1));
            assert!(widths.len() == 1 && limits.contains(&widths[0]) && warnings.is_empty(), "{align:?}, {name}: {widths:?}, {warnings:?}");
        }
        // It keeps its width where it is wide enough.
        let (ops, _) = written(&page(vec![ground(), difference(framed(SHAPE, 1.0, align))]), true);
        assert!((15.0..17.0).contains(&inverted_widths(&ops, SHAPE.perimeter(0.1))[0]), "{align:?}: {ops:?}");
        // One that is not inverted is painted as wide.
        let (ops, _) = written(&page(vec![ground(), plain()]), true);
        let normal = fills(&ops).iter().find(|(_, rgb)| *rgb == WHITE).map(|(p, _)| p.area().abs()).expect("the white outline");
        assert!(limits.contains(&(16.0 * normal / SHAPE.perimeter(0.1))), "{align:?}: {normal}");
        // A thin red stroke is painted over the same area that the white one inverts.
        let mut below = plain();
        below.appearance.stroke_mut().unwrap().paint = red();
        let (ops, warnings) = written(&page(vec![below, difference(plain())]), true);
        let widths = inverted_widths(&ops, SHAPE.perimeter(0.1));
        assert!(widths.len() == 1 && limits.contains(&widths[0]) && warnings.is_empty(), "{align:?}: {widths:?}, {warnings:?}");
    }
}

/// The left side of this stroke narrows while its right side widens, so the stroke is as wide as its weight all along.
#[test]
fn a_thin_stroke_whose_sides_are_widest_at_different_ends_is_inverted_wide_enough_to_show() {
    let mut thin = line(0.001);
    thin.appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: vec![(0.0, 2.0, 0.0), (1.0, 0.0, 2.0)] });
    let (ops, warnings) = written(&page(vec![ground(), difference(thin)]), true);
    let widths = inverted_widths(&ops, 104.0);
    assert!(widths.len() == 1 && (1.38..1.45).contains(&widths[0]) && warnings.is_empty(), "{widths:?}, {warnings:?}");
}

/// In a tile of half the size, the stroke gets its least width on the page. In a stretched tile, no stroke has one width
/// on the page, so a thin one stays white.
#[test]
fn a_thin_stroke_on_one_side_of_its_path_in_a_tile_is_inverted_wide_enough_or_stays_white() {
    let middle = Rect::new(18.0, 18.0, 54.0, 54.0);
    let cell = Rect::new(0.0, 0.0, 288.0, 288.0);
    for (xf, width, want) in [
        (Affine::scale(0.5), 0.1, Some(1.38..1.42)),
        (Affine::scale_non_uniform(0.5, 0.25), 0.1, None),
        (Affine::scale_non_uniform(0.5, 0.25), 1.0, Some(5.0..7.0)),
    ] {
        let art = vec![rect(cell, red()), difference(framed(middle, width, StrokeAlign::Inside))];
        let (ops, warnings) = written(&pattern_page(xf, cell, art, None), true);
        let widths = inverted_widths(&ops, xf.transform_rect_bbox(middle).perimeter(0.1));
        match want {
            Some(limits) => assert!(
                widths.iter().all(|w| limits.contains(w)) && !widths.is_empty() && warnings.is_empty(),
                "{xf:?}, {width}: {widths:?}, {warnings:?}"
            ),
            None => assert!(widths.is_empty() && warnings == [BLENDING], "{xf:?}, {width}: {widths:?}, {warnings:?}"),
        }
    }
}

/// The tiles of a fill that inverts as a whole are one path. The fill, its object or a group around it can have the
/// blending mode. Each tile has a frame inside of a square that starts at 3 points, its stroke 0.05 points wide.
#[test]
fn a_thin_stroke_in_the_tiles_of_an_inverted_fill_is_inverted_wide_enough_or_stays_white() {
    let frame = framed(Rect::new(3.0, 3.0, 9.0, 9.0), 0.05, StrokeAlign::Inside);
    for (xf, inverts) in [(Affine::IDENTITY, true), (Affine::scale_non_uniform(1.0, 0.5), false)] {
        let filled = || rect(SHAPE, Paint::Pattern { pattern: "tile".into(), xf });
        let mut own = filled();
        own.appearance.fill_mut().unwrap().blend = BlendMode::Difference;
        for (name, art) in [("the fill's", own), ("the object's", difference(filled())), ("a group's", difference(group(vec![filled()])))] {
            let mut def = PatternDef::new("tile", vec![Arc::new(frame.clone())]);
            def.tile = Rect::new(0.0, 0.0, 12.0, 12.0);
            let mut d = page(vec![ground(), art]);
            d.patterns.push(def);
            let (ops, warnings) = written(&d, true);
            let paths: Vec<&BezPath> = ops.iter().filter_map(|op| if let Op::Invert { path, .. } = op { Some(path) } else { None }).collect();
            if inverts {
                // The least width is 0.088 points, in each of two tiles.
                let [path] = paths[..] else { panic!("{name}: {ops:?}") };
                let inside = |x: f64| path.winding(Point::new(x, 42.0)) != 0;
                for left in [39.0, 51.0] {
                    assert!(inside(left + 0.02) && inside(left + 0.08) && !inside(left + 0.1), "{name}, {left}: {path:?}");
                }
                assert!(warnings.is_empty(), "{name}: {warnings:?}");
            } else {
                assert!(paths.is_empty() && warnings == [BLENDING], "{name}: {ops:?}, {warnings:?}");
            }
        }
    }
}

#[test]
fn white_art_inverts_where_a_shape_lies_under_all_of_it() {
    let oval = || path(shapes::ellipse(SHAPE), white(), Paint::None, 0.0);
    let style = CharStyle { size: 40.0, fill: white(), ..CharStyle::default() };
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 100.0), "HI", style))));
    let letters = written(&page(vec![text.clone()]), true).0;
    let letters = fills(&letters).iter().map(|(p, _)| p.bounding_box()).reduce(|a, b| a.union(b)).expect("the letters");
    let other = Rect::new(84.0, 36.0, 120.0, 108.0);
    let cases = [
        ("a larger rectangle", vec![ground(), shape()], SHAPE),
        ("a larger rectangle, in Exclusion", vec![ground(), in_mode(rect(SHAPE, white()), BlendMode::Exclusion)], SHAPE),
        ("a larger rectangle, under a half opaque one", vec![ground(), faint(ground()), shape()], SHAPE),
        ("a larger rectangle, over a half opaque one", vec![faint(ground()), ground(), shape()], SHAPE),
        ("a rectangle whose four sides it reaches", vec![rect(SHAPE, red()), difference(oval())], SHAPE),
        ("the same curved outline", vec![oval(), difference(oval())], SHAPE),
        ("the same outline in an equal clip", vec![clipped(SHAPE, oval()), clipped(SHAPE, difference(oval()))], SHAPE),
        ("a clipping group under an equal clipping group", vec![clipped(SHAPE, ground()), difference(clipped(SHAPE, rect(SHAPE, white())))], SHAPE),
        ("a rectangle in another group", vec![group(vec![ground()]), group(vec![shape()])], SHAPE),
        (
            "each path over its own rectangle",
            vec![rect(SHAPE, red()), rect(other, blue()), difference(group(vec![rect(SHAPE, white()), rect(other, white())]))],
            SHAPE.union(other),
        ),
        ("a rectangle in an isolated group", vec![isolated(group(vec![ground()])), shape()], SHAPE),
        ("a rectangle in the same isolated group", vec![isolated(group(vec![ground(), shape()]))], SHAPE),
        ("a fill of the same object", vec![two_fills()], SHAPE),
        ("a larger rectangle, under a line", vec![ground(), difference(line(10.0))], Rect::new(20.0, 67.0, 124.0, 77.0)),
        ("a larger rectangle, under a dashed line", vec![ground(), difference(dashed_line())], Rect::new(20.0, 67.0, 120.0, 77.0)),
        ("a larger rectangle, under type", vec![ground(), difference(text)], letters),
    ];
    for (name, nodes, want) in cases {
        let d = page(nodes);
        for clips in [true, false] {
            let (ops, warnings) = written(&d, clips);
            let found = inverted(&ops);
            assert!(found.len() == 1 && near(found[0], want), "{name}, clips={clips}: {found:?}, not {want:?}");
            // A writer that doesn't clip gives its own warning for clipped art.
            assert_eq!(warnings.iter().filter(|w| *w == BLENDING).count(), 0, "{name}, clips={clips}: {warnings:?}");
        }
    }
}

/// In device units, the red triangle is written with the corners (1, 1), (101, 1) and (1, 101), so it ends where
/// x + y = 102. The white one is 0.04, 1.8 or 2.2 units inside this slanted side. In the first case, it would be
/// written with the corners (51, 52) and (2, 101), which are past it.
#[test]
fn white_art_near_a_slanted_side_stays_white_in_each_format() {
    let non_zero = |bp: &BezPath, fill: Paint| path(PathData::from_bezpath(bp), fill, Paint::None, 0.0);
    let by_rule: [fn(&BezPath, Paint) -> Node; 2] = [even_odd, non_zero];
    for (kind, units) in [(Kind::Emf, 2540.0 / 72.0), (Kind::Wmf, 20.0), (Kind::Pict, 16.0)] {
        let triangle = |corners: [(f64, f64); 3]| polygon(corners.map(|(x, y)| (x / units, y / units)));
        let below = triangle([(1.1, 1.1), (101.1, 1.1), (1.1, 101.1)]);
        for (up, inverts) in [(0.0, false), (2.5, false), (3.0, true)] {
            let above = triangle([(50.6, 51.55 - up), (1.6, 100.55 - up), (1.6, 51.55 - up)]);
            for fill in by_rule {
                let out = export(&page(vec![fill(&below, red()), difference(fill(&above, white()))]), PAGE, kind).unwrap();
                if inverts {
                    assert!(out.warnings.is_empty(), "{kind:?}: {:?}", out.warnings);
                    let drawn = figure(&out, kind);
                    let end = drawn.elements().iter().filter_map(|el| el.end_point()).map(|p| p.x + p.y).fold(0.0, f64::max);
                    assert!((95.0..=102.0).contains(&end), "{kind:?}: it ends where x + y = {end}");
                } else {
                    assert_eq!(out.warnings, [BLENDING], "{kind:?}, {up} units up");
                }
            }
        }
    }
}

/// A WMF holds coordinates up to 1,638 points from the top left corner of the page. It limits those of the first
/// triangle, which turns the slanted side over the white shape. The second triangle ends before that, on a page that
/// is farther from the origin.
#[test]
fn a_slanted_side_past_the_coordinates_of_a_wmf_has_no_inversion_below_it() {
    let first = [(-4000.0, 0.0), (4000.0, 144.0), (0.0, 4000.0)];
    let second = [(0.0, 0.0), (144.0, 10.0), (0.0, 1600.0)];
    for (left, corners, in_wmf) in [(0.0, first, false), (2000.0, second, true)] {
        let to_page = Vec2::new(left, 0.0);
        let triangle = polygon(corners.map(|(x, y)| (x + left, y)));
        let shape = Rect::new(60.0, 74.0, 84.0, 100.0) + to_page;
        let d = page(vec![even_odd(&triangle, red()), difference(rect(shape, white()))]);
        for kind in [Kind::Emf, Kind::Wmf, Kind::Pict] {
            let (ops, warnings) = scene_for(&d, PAGE + to_page, kind).run();
            let want = if in_wmf || kind != Kind::Wmf { (vec![shape], vec![]) } else { (vec![], vec![BLENDING.to_string()]) };
            assert_eq!((inverted(&ops), warnings), want, "{kind:?}, {left}");
        }
    }
}

/// The units of a WMF of this width are 1/224 inch. The top of the red shape goes from row 100 of them to row 101,
/// and would stay in row 101 of units of 1/225 inch.
#[test]
fn a_shape_is_inverted_by_the_units_that_its_wmf_has() {
    let wide = Rect::new(0.0, 0.0, 10_485.44, 100.0);
    let below = polygon([(0.0, 32.207), (10_000.0, 32.319), (10_000.0, 90.0), (0.0, 90.0)]);
    let above = rect(Rect::new(1000.0, 32.3, 8000.0, 80.0), white());
    let d = doc_with(wide.width(), wide.height(), vec![even_odd(&below, red()), difference(above)]);
    let out = export(&d, wide, Kind::Wmf).unwrap();
    // The header has the units an inch.
    assert_eq!(u16_at(&out.bytes, 14), 224);
    assert_eq!(out.warnings, [BLENDING]);
}

/// Write `cases` for a writer that inverts: nothing is inverted, the art is what a writer gets that can't
/// invert, and a warning tells that the blending mode is left out.
fn stay_white<const N: usize>(cases: [(&str, Vec<Node>); N]) {
    for (name, nodes) in cases {
        let d = page(nodes);
        for clips in [true, false] {
            let (ops, warnings) = written(&d, clips);
            assert!(inverted(&ops).is_empty(), "{name}, clips={clips}");
            let plain = Scene::new(&d, PAGE, clips).with_units(16.0).run().0;
            assert!(!ops.is_empty() && fills(&ops) == fills(&plain), "{name}, clips={clips}: as for a writer that can't invert");
            let strokes = |ops: Vec<Op>| {
                ops.into_iter().filter_map(|op| if let Op::Stroke { path, pen } = op { Some((path, pen)) } else { None }).collect::<Vec<_>>()
            };
            assert_eq!(strokes(ops), strokes(plain), "{name}, clips={clips}");
            assert!(warnings.iter().any(|w| w == BLENDING), "{name}, clips={clips}: {warnings:?}");
        }
    }
}

/// White in Difference shows white over nothing, so it stays white where it may lie over nothing. Other art
/// doesn't invert.
#[test]
fn other_art_in_a_blending_mode_stays_as_it_is_with_a_warning() {
    let half = Rect::new(0.0, 0.0, 54.0, 144.0);
    let mut knockout = group(vec![ground(), shape()]);
    knockout.knockout = Knockout::On;
    // The middle of the star is open.
    let star = polygon([(72.0, 2.0), (113.0, 129.0), (5.0, 50.0), (139.0, 50.0), (31.0, 129.0)]);
    let middle = Rect::new(67.0, 67.0, 77.0, 77.0);
    // A gap of the dashes is longer than the line.
    let mut gap = line(10.0);
    gap.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![10.0, 1000.0], offset: 100.0, align_corners: false });
    // The overlaps of a thousand squares take more work than a union may.
    let mut squares = BezPath::new();
    (0..1000).for_each(|_| squares.extend(SHAPE.to_path(0.1)));
    let squares = path(PathData::from_bezpath(&squares), white(), Paint::None, 0.0);
    // Its outline is filled, wider than it is.
    let thin = || framed(SHAPE, 0.05, StrokeAlign::Inside);
    let mut red_outside = framed(SHAPE, 0.05, StrokeAlign::Outside);
    red_outside.appearance.stroke_mut().unwrap().paint = red();
    stay_white([
        ("a thin stroke over nothing", vec![difference(thin())]),
        ("a thin stroke beside another one", vec![red_outside, difference(thin())]),
        ("a thin stroke and a blue shape", vec![ground(), difference(group(vec![thin(), rect(half, blue())]))]),
        ("nothing below", vec![shape()]),
        ("a rectangle below half of it", vec![rect(half, red()), shape()]),
        ("a rectangle clipped to half of it", vec![clipped(half, ground()), shape()]),
        ("a line over the same line", vec![line(10.0), difference(line(10.0))]),
        ("two clipping groups", vec![ground(), difference(group(vec![clipped(half, rect(SHAPE, white())), clipped(SHAPE, rect(SHAPE, white()))]))]),
        ("a clipping group beside a path", vec![ground(), difference(group(vec![clipped(half, rect(SHAPE, white())), rect(middle, white())]))]),
        ("the middle of a star", vec![even_odd(&star, red()), difference(rect(middle, white()))]),
        ("a rectangle above", vec![shape(), ground()]),
        ("a rectangle below its isolated group", vec![ground(), isolated(group(vec![shape()]))]),
        ("a rectangle in the same knockout group", vec![knockout]),
        ("a knockout group with a hole", vec![ground(), difference(with_hole(rect(SHAPE, white())))]),
        ("half opaque", vec![ground(), faint(shape())]),
        ("half opaque, like the art below", vec![ground(), faint(rect(half, blue())), faint(shape())]),
        ("blue", vec![ground(), difference(rect(SHAPE, blue()))]),
        ("white and blue", vec![ground(), difference(group(vec![rect(SHAPE, white()), rect(half, blue())]))]),
        ("no area", vec![ground(), difference(gap)]),
        ("too many overlaps", vec![ground(), difference(group(vec![squares, rect(half, white())]))]),
        ("Multiply", vec![ground(), in_mode(rect(SHAPE, white()), BlendMode::Multiply)]),
    ]);
}

#[test]
fn white_art_stays_white_with_page_knockout() {
    let mut d = page(vec![ground(), shape()]);
    d.page_knockout = true;
    for clips in [true, false] {
        let (ops, warnings) = written(&d, clips);
        assert!(inverted(&ops).is_empty(), "clips={clips}");
        assert_eq!(fills(&ops).iter().map(|(_, rgb)| *rgb).collect::<Vec<_>>(), [[255, 0, 0], WHITE], "clips={clips}");
        assert_eq!(warnings, [BLENDING], "clips={clips}");
    }
}

/// The layer of a pattern that is being edited does not mix with the page, and the knockout of the page does
/// not apply to it.
#[test]
fn the_layer_of_an_edited_pattern_inverts_its_own_art_only() {
    for (knockout, on_page, art, edit_first, want) in [
        (false, ground(), vec![shape()], false, vec![]),
        (true, ground(), vec![ground(), shape()], false, vec![SHAPE]),
        (false, shape(), vec![ground()], true, vec![]),
    ] {
        let mut d = page(vec![on_page]);
        d.page_knockout = knockout;
        d.patterns.push(PatternDef::new("tile", vec![]));
        let id = d.alloc_id();
        let mut layer = Node::layer(id, "Tile", LayerColor::Preset(1));
        layer.children_mut().expect("a layer").extend(art.into_iter().map(Arc::new));
        let at = if edit_first { 0 } else { d.layers.len() };
        d.layers.insert(at, Arc::new(layer));
        d.pattern_edit = Some(PatternEdit { pattern: "tile".into(), layer: id, original: None });
        for clips in [true, false] {
            assert_eq!(inverted(&written(&d, clips).0), want, "page knockout {knockout}, edited layer first {edit_first}, clips {clips}");
        }
    }
}

/// The layer of the edited pattern is looked up once for a picture, whatever the number of layers.
#[test]
fn more_page_layers_do_not_add_edited_layer_lookups() {
    let lookups = |extra_layers| {
        let mut d = page(vec![]);
        d.page_knockout = true;
        for _ in 0..extra_layers {
            d.add_layer(Some("Page"));
        }
        d.patterns.push(PatternDef::new("tile", vec![]));
        let layer = d.add_layer(Some("Tile"));
        d.pattern_edit = Some(PatternEdit { pattern: "tile".into(), layer, original: None });
        let before = vectorcraft_doc::path_lookups();
        let _ = Scene::new(&d, PAGE, true).run();
        let between = vectorcraft_doc::path_lookups();
        let _ = Scene::new(&d, PAGE, false).run_by_layer();
        (between - before, vectorcraft_doc::path_lookups() - between)
    };
    let (by_page, by_layer) = lookups(0);
    assert!(by_page > 0 && by_layer > 0, "{by_page}, {by_layer}");
    assert_eq!(lookups(32), (by_page, by_layer));
}

/// The picture shows such art opaque, and the document may show nothing through it.
#[test]
fn white_art_stays_white_over_art_that_may_be_see_through() {
    stay_white([
        ("half opaque", vec![faint(ground()), shape()]),
        ("an opacity that is not a number", vec![at_opacity(ground(), f32::NAN), shape()]),
        ("in a half opaque group", vec![faint(group(vec![ground()])), shape()]),
        ("half opaque, in an isolated group", vec![isolated(group(vec![faint(ground())])), shape()]),
        ("with a mask", vec![masked(ground()), shape()]),
        ("with a mask, in an isolated group", vec![isolated(group(vec![masked(ground())])), shape()]),
        ("with a blur", vec![blurred(ground()), shape()]),
        ("with a hole from a knockout group", vec![with_hole(ground()), shape()]),
    ]);
}

#[test]
fn white_art_stays_white_over_an_opaque_image() {
    let mut d = page(vec![]);
    let image = image_node(&mut d, png(2, 2, [255, 0, 0, 255]), 2, 2, Affine::scale(72.0));
    add(&mut d, image);
    add(&mut d, shape());
    for clips in [true, false] {
        let (ops, warnings) = written(&d, clips);
        assert!(ops.iter().any(|op| matches!(op, Op::Image { .. })), "clips {clips}");
        assert!(inverted(&ops).is_empty(), "clips {clips}");
        assert_eq!(fills(&ops).iter().map(|(_, rgb)| *rgb).collect::<Vec<_>>(), [WHITE], "clips {clips}");
        assert!(warnings.iter().any(|w| w == BLENDING), "clips {clips}");
    }
}

#[test]
fn white_art_stays_white_over_an_opaque_gradient() {
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let d = page(vec![rect(PAGE, gradient), shape()]);
    for clips in [true, false] {
        let (ops, warnings) = written(&d, clips);
        let fills = fills(&ops);
        if clips {
            assert!(ops.iter().any(|op| matches!(op, Op::Image { .. })));
        } else {
            assert!(fills.iter().any(|(path, _)| path.bounding_box() == PAGE));
        }
        assert!(inverted(&ops).is_empty(), "clips {clips}");
        assert!(fills.iter().any(|(path, rgb)| path.bounding_box() == SHAPE && *rgb == WHITE), "clips {clips}");
        assert!(warnings.iter().any(|w| w == BLENDING), "clips {clips}");
    }
}

/// The mask is left out of the object and of each of its fills, as it is for any other art.
#[test]
fn a_masked_shape_is_inverted_without_its_mask() {
    for n in [shape(), two_fills()] {
        let (ops, warnings) = written(&page(vec![ground(), masked(n)]), true);
        assert_eq!(inverted(&ops), [SHAPE]);
        assert_eq!(warnings, [MASKS]);
    }
}

/// The art of both groups is written whole, with a warning. Equal clips tell that one lies under the other.
#[test]
fn a_clipped_shape_is_inverted_whole_in_a_format_that_does_not_clip() {
    let half = Rect::new(0.0, 0.0, 54.0, 144.0);
    let d = page(vec![clipped(half, ground()), clipped(half, shape())]);
    for (kind, want) in [(Kind::Wmf, SHAPE_WMF), (Kind::Pict, SHAPE_PICT)] {
        let out = export(&d, PAGE, kind).unwrap();
        assert_eq!(out.warnings, [CLIPPING], "{kind:?}");
        assert_eq!(figure(&out, kind).bounding_box(), want, "{kind:?}");
    }
}

#[test]
fn a_clipping_group_in_difference_inverts_inside_its_clip() {
    let half = Rect::new(0.0, 0.0, 54.0, 144.0);
    let d = page(vec![ground(), difference(clipped(half, rect(SHAPE, white())))]);
    let (ops, warnings) = written(&d, true);
    let [Op::Clip { .. }, Op::Fill { .. }, Op::Clip { path: clip, .. }, Op::Invert { path, .. }, Op::Unclip, Op::Unclip] = ops.as_slice() else {
        panic!("unexpected operations: {ops:?}");
    };
    assert_eq!(clip.bounding_box(), half);
    assert_eq!(path.bounding_box(), SHAPE);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(export(&d, PAGE, Kind::Emf).unwrap().warnings.is_empty());
    for (kind, want) in [(Kind::Wmf, SHAPE_WMF), (Kind::Pict, SHAPE_PICT)] {
        let out = export(&d, PAGE, kind).unwrap();
        assert_eq!(out.warnings, [CLIPPING], "{kind:?}");
        assert_eq!(figure(&out, kind).bounding_box(), want, "{kind:?}");
    }
}

#[test]
fn the_clip_of_a_masked_inversion_ends_before_the_next_shape() {
    let half = Rect::new(SHAPE.x0, SHAPE.y0, SHAPE.center().x, SHAPE.y1);
    let d = page(vec![clipped(half, ground()), masked(difference(clipped(half, rect(SHAPE, white())))), shape()]);
    let (ops, warnings) = written(&d, true);
    assert_eq!(inverted(&ops), [SHAPE]);
    assert!(matches!(ops.as_slice(), [.., Op::Fill { path, rgb: WHITE, .. }, Op::Unclip] if path.bounding_box() == SHAPE));
    assert_eq!(warnings, [MASKS, BLENDING]);
}

/// Two inversions would give the colors back where the shapes overlap.
#[test]
fn overlapping_shapes_of_one_object_invert_once() {
    let parts = [Rect::new(36.0, 36.0, 60.0, 108.0), Rect::new(48.0, 36.0, 72.0, 108.0)].map(|r| rect(r, white()));
    let (ops, warnings) = written(&page(vec![ground(), difference(group(Vec::from(parts)))]), true);
    assert!(warnings.is_empty(), "{warnings:?}");
    let inversions: Vec<&BezPath> =
        ops.iter().filter_map(|op| if let Op::Invert { path, rule: FillRule::NonZero } = op { Some(path) } else { None }).collect();
    assert_eq!(inversions.len(), 1, "{ops:?}");
    assert!((inversions[0].area().abs() - SHAPE.area()).abs() < 0.5, "{:?}", inversions[0]);
    assert_ne!(inversions[0].winding(SHAPE.center()), 0);
}

/// The page filled with a pattern of `art` in tiles of `cell`, placed by `xf`.
fn pattern_page(xf: Affine, cell: Rect, art: Vec<Node>, above: Option<Node>) -> Document {
    let mut def = PatternDef::new("tile", art.into_iter().map(Arc::new).collect());
    def.tile = cell;
    let paint = Paint::Pattern { pattern: "tile".into(), xf };
    let mut nodes = vec![rect(PAGE, paint)];
    nodes.extend(above);
    let mut d = page(nodes);
    d.patterns.push(def);
    d
}

/// The objects of a tile mix with each other. The page shows four tiles.
#[test]
fn white_art_in_a_pattern_inverts_the_tile_below_it() {
    let cell = Rect::new(0.0, 0.0, 72.0, 72.0);
    let middle = Rect::new(18.0, 18.0, 54.0, 54.0);
    let d = pattern_page(Affine::IDENTITY, cell, vec![rect(cell, red()), difference(rect(middle, white()))], None);
    let (ops, warnings) = written(&d, true);
    assert!(warnings.is_empty(), "{warnings:?}");
    let found = inverted(&ops);
    assert_eq!(found.len(), 4, "{found:?}");
    for offset in [(0.0, 0.0), (72.0, 0.0), (0.0, 72.0), (72.0, 72.0)] {
        assert!(found.iter().any(|r| near(*r, middle + Vec2::from(offset))), "{offset:?}: {found:?}");
    }
}

/// The white rectangle reaches three sides of the red one. They are slanted on the page where the pattern is
/// turned, and level or upright where it is mirrored. The page shows four mirrored tiles.
#[test]
fn white_art_in_a_placed_pattern_inverts_by_the_sides_on_the_page() {
    let cell = Rect::new(0.0, 0.0, 72.0, 72.0);
    let (below, above) = (Rect::new(10.0, 10.0, 62.0, 62.0), Rect::new(10.0, 10.0, 36.0, 62.0));
    for (xf, inversions, want) in [(Affine::FLIP_X, 4, vec![]), (Affine::rotate(0.5), 0, vec![BLENDING])] {
        let d = pattern_page(xf, cell, vec![rect(below, red()), difference(rect(above, white()))], None);
        let (ops, warnings) = written(&d, true);
        assert_eq!(inverted(&ops).len(), inversions, "{xf:?}: {ops:?}");
        assert_eq!(warnings, want, "{xf:?}");
    }
}

#[test]
fn strokes_and_groups_of_multiple_paths_in_a_tile_stay_white() {
    let other = Rect::new(84.0, 36.0, 120.0, 108.0);
    for art in [line(10.0), group(vec![rect(SHAPE, white()), rect(other, white())])] {
        let d = pattern_page(Affine::IDENTITY, PAGE, vec![ground(), difference(art)], None);
        let (ops, warnings) = written(&d, true);
        assert!(inverted(&ops).is_empty(), "{ops:?}");
        let white_fill = fills(&ops).iter().any(|(_, rgb)| *rgb == WHITE);
        let white_stroke = ops.iter().any(|op| matches!(op, Op::Stroke { pen, .. } if pen.rgb == WHITE));
        assert!(white_fill || white_stroke, "{ops:?}");
        assert_eq!(warnings, [BLENDING]);
    }
}

#[test]
fn a_pattern_fill_does_not_cover_an_inversion_outside_its_tile() {
    let d = pattern_page(Affine::IDENTITY, PAGE, vec![ground()], Some(clipped(PAGE, shape())));
    let (ops, warnings) = written(&d, true);
    assert!(inverted(&ops).is_empty(), "{ops:?}");
    assert_eq!(fills(&ops).iter().map(|(_, rgb)| *rgb).collect::<Vec<_>>(), [[255, 0, 0], WHITE]);
    assert_eq!(warnings, [BLENDING]);
}

/// The document shows each ink inverted there, and the picture each of red, green and blue.
#[test]
fn an_inverted_shape_of_a_cmyk_document_has_a_warning() {
    let paper = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let mut d = page(vec![ground(), difference(rect(SHAPE, paper))]);
    d.color_mode = ColorMode::Cmyk;
    let (ops, warnings) = written(&d, true);
    assert_eq!(inverted(&ops), [SHAPE]);
    assert_eq!(warnings, [INK_INVERSIONS]);
}

/// A shape with more points than a polygon holds is inverted in two parts, without a loss: the second
/// polygon inverts its holes back.
#[test]
fn a_pict_inverts_a_shape_with_many_holes_in_parts() {
    let hole = |i: u32| Point::new(f64::from(10 + 2 * (i % 50)), f64::from(10 + 2 * (i / 50)));
    let mut bp = Rect::new(8.0, 8.0, 112.0, 92.0).to_path(0.1);
    (0..2000).for_each(|i| bp.extend(Rect::from_origin_size(hole(i), (1.0, 1.0)).to_path(0.1)));
    let out = export(&page(vec![ground(), difference(even_odd(&bp, white()))]), PAGE, Kind::Pict).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let parts = pict_figures(&out.bytes);
    assert_eq!(parts.len(), 2);
    // 16 units a point.
    let turned = |p: Point| parts.iter().filter(|part| part.winding(Point::new(p.x * 16.0, p.y * 16.0)) % 2 != 0).count() % 2 != 0;
    for i in [0, 49, 1000, 1999] {
        assert!(!turned(hole(i) + (0.5, 0.5)), "hole {i}");
        assert!(turned(hole(i) + (1.5, 0.5)), "beside hole {i}");
    }
}

#[test]
fn a_pict_inverts_many_circles_in_parts_at_full_detail() {
    let side = 20;
    let radius = 3.25;
    let mut bp = BezPath::new();
    for y in 0..side {
        for x in 0..side {
            let center = (5.0 + 7.0 * f64::from(x), 5.0 + 7.0 * f64::from(y));
            bp.extend(Circle::new(center, radius).to_path(0.01));
        }
    }
    let out = export(&page(vec![ground(), difference(even_odd(&bp, white()))]), PAGE, Kind::Pict).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let parts = pict_figures(&out.bytes);
    assert!(parts.len() > 1, "{} inverted polygons", parts.len());
    let area: f64 = parts.iter().map(|part| part.area().abs()).sum();
    let expected = f64::from(side * side) * std::f64::consts::PI * (16.0 * radius).powi(2);
    assert!((area / expected - 1.0).abs() < 0.01, "area {area}, expected {expected}");
}

/// Returns the PICT polygon opcodes and the warning about a visible loss. The white path uses Difference
/// and lies over the red rectangle `below`.
fn pict_with_loss(bp: &BezPath, rule: FillRule, below: Rect) -> (Vec<u16>, String) {
    let fill = if rule == FillRule::EvenOdd { even_odd(bp, white()) } else { path(PathData::from_bezpath(bp), white(), Paint::None, 0.0) };
    let mut out = export(&page(vec![rect(below, red()), difference(fill)]), PAGE, Kind::Pict).unwrap();
    assert!(out.warnings.len() == 1 && out.changes_look, "{:?}", out.warnings);
    (polys(&out.bytes).iter().map(|(opcode, _)| *opcode).collect(), out.warnings.remove(0))
}

/// A zigzag of `count` points, whose neighbors stay apart when they are rounded.
fn zigzag(count: u32) -> BezPath {
    polygon((0..count).map(|i| (10.0 + 100.0 * f64::from(i) / f64::from(count), if i.is_multiple_of(2) { 20.0 } else { 100.0 })))
}

/// WMF and PICT paint a fill of very many points with fewer, which would not lie under all of the inversion.
#[test]
fn a_matching_fill_covers_only_an_outline_within_the_point_limit() {
    for (points, inverts) in [(400, true), (4_100, false)] {
        let outline = zigzag(points);
        let d = page(vec![even_odd(&outline, red()), difference(even_odd(&outline, white()))]);
        for clips in [true, false] {
            let (ops, warnings) = written(&d, clips);
            let want = if inverts { vec![outline.bounding_box()] } else { vec![] };
            assert_eq!(inverted(&ops), want, "{points} points, clips {clips}");
            let white_fill = fills(&ops).iter().any(|(_, rgb)| *rgb == WHITE);
            assert_eq!(white_fill, !inverts, "{points} points, clips {clips}");
            assert_eq!(warnings.iter().any(|w| w == BLENDING), !inverts, "{points} points, clips {clips}");
        }
    }
}

#[test]
fn a_pict_inverts_an_outline_of_too_many_points_with_fewer() {
    assert_eq!(pict_with_loss(&zigzag(10_000), FillRule::EvenOdd, PAGE), (vec![0x0071, 0x0073], THINNED_OUTLINES.to_string()));
}

/// The bar turns the other way, so the thousand rectangles that it crosses can't be united in parts.
#[test]
fn a_pict_inverts_a_fill_that_is_too_complex_to_resolve_even_odd() {
    let mut bp = BezPath::new();
    (0..1000).for_each(|_| bp.extend(SHAPE.to_path(0.1)));
    bp.extend(Rect::new(90.0, 60.0, 20.0, 70.0).to_path(0.1));
    assert_eq!(pict_with_loss(&bp, FillRule::NonZero, PAGE), (vec![0x0071, 0x0073], UNRESOLVED_FILLS.to_string()));
}

#[test]
fn a_pict_warns_when_an_inversion_that_cannot_be_cut_exceeds_its_coordinate_range() {
    let mut bp = BezPath::new();
    let outside = Rect::new(36.0, 36.0, 5000.0, 108.0).to_path(0.1);
    (0..1001).for_each(|_| bp.extend(outside.iter()));
    let below = Rect::new(0.0, 0.0, 6000.0, 144.0);
    assert_eq!(pict_with_loss(&bp, FillRule::EvenOdd, below), (vec![0x0071, 0x0073], UNCUT_FILLS.to_string()));
}

#[test]
fn a_wmf_leaves_out_an_inverted_outline_of_too_many_points() {
    let out = wmf(&page(vec![ground(), difference(even_odd(&zigzag(70_000), white()))]));
    assert_eq!(out.warnings, [OVERSIZED_INVERSIONS]);
    assert!(out.changes_look);
    assert_eq!(wmf_records(&out.bytes).iter().filter(|(kind, r)| *kind == 0x0104 && u16_at(r, 6) == 6).count(), 0);
}

#[test]
fn painted_layers_keep_white_art_in_difference_white() {
    let art = painted_layers(&page(vec![ground(), shape()]), PAGE).unwrap();
    let colors: Vec<_> =
        art.layers.iter().flat_map(|(_, art)| art).map(|p| if let Painted::Fill { rgb, .. } = p { Some(*rgb) } else { None }).collect();
    assert_eq!(colors, [Some([255, 0, 0]), Some(WHITE)]);
    assert_eq!(art.warnings, [BLENDING]);
}
