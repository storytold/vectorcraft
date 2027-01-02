//! Strokes about as thin as a device unit, which a format writes as filled outlines: they have no gaps, at any
//! angle and wherever they lie between the units.

use craft_geom::{BezPath, FillRule, Shape, Vec2};
use vectorcraft_doc::{StrokeAlign, WidthProfile};

use super::*;
use crate::scene::{Op, Scene};

const PAGE: Rect = Rect::new(0.0, 0.0, 144.0, 144.0);
/// The formats and their device units a point on [`PAGE`]: 0.01 mm, 1/1440 inch and 1/1152 inch.
const FORMATS: [(Kind, f64); 3] = [(Kind::Emf, 2540.0 / 72.0), (Kind::Wmf, 20.0), (Kind::Pict, 16.0)];

/// The paths of `d` written as `kind` and read back, in points.
fn read_back(d: &Document, kind: Kind) -> Vec<BezPath> {
    let out = export(d, d.artboards[0].rect, kind).unwrap();
    assert!(out.warnings.is_empty(), "{kind:?}: {:?}", out.warnings);
    let back = if kind == Kind::Pict { import_pict(&out.bytes).unwrap().document } else { import(&out.bytes).unwrap().document };
    let mut found = vec![];
    for child in back.layers.iter().filter_map(|l| l.children()).flatten() {
        child.walk(&mut |n| {
            if let NodeKind::Path { path, clipping: false, .. } = &n.kind {
                found.push(path.to_bezpath());
            }
        });
    }
    found
}

/// The places between `a` and `b`, as parts of the way, where `outline` paints nothing within 2.5 units of `unit`
/// points on either side. They include places close to both ends.
fn gaps(outline: &BezPath, a: Point, b: Point, unit: f64) -> Vec<f64> {
    let across = (b - a).normalize().turn_90() * unit;
    let painted = |t: f64| (-25..=25).any(|tenth| outline.winding(a.lerp(b, t) + across * (f64::from(tenth) / 10.0)) % 2 != 0);
    [0.005, 0.1, 0.3, 0.5, 0.7, 0.9, 0.995].into_iter().filter(|&t| !painted(t)).collect()
}

/// 64 places that divide a unit of `unit` points into eighths both ways.
fn places(unit: f64) -> impl Iterator<Item = Vec2> {
    (0..64).map(move |i| Vec2::new(f64::from(i % 8), f64::from(i / 8)) * (unit / 8.0))
}

fn stroked(p: PathData, width: f64, profile: Option<&WidthProfile>, align: StrokeAlign) -> Node {
    let mut n = path(p, Paint::None, blue(), width);
    let st = n.appearance.stroke_mut().unwrap();
    (st.profile, st.align) = (profile.cloned(), align);
    n
}

/// A PICT holds every line as an outline. EMF and WMF have pens for plain lines and hold one with a width profile as
/// an outline. The narrow end of the profile is under a unit wide in each row.
#[test]
fn a_thin_line_has_no_gaps_at_any_angle_or_place() {
    let profile = WidthProfile { points: vec![(0.0, 0.3, 0.3), (1.0, 1.0, 1.0)] };
    for (kind, units) in FORMATS {
        let unit = 1.0 / units;
        for (width, profile) in [(0.01, None), (unit, None), (0.01, Some(&profile)), (2.0 * unit, Some(&profile))] {
            if profile.is_none() && kind != Kind::Pict {
                continue;
            }
            for degrees in [0.0_f64, 17.0, 30.0, 45.0, 60.0, 90.0, 135.0] {
                let along = Vec2::from_angle(degrees.to_radians()) * 40.0;
                let ends: Vec<(Point, Point)> = places(unit).map(|by| Point::new(60.0, 60.0) + by).map(|a| (a, a + along)).collect();
                let lines = ends.iter().map(|&(a, b)| stroked(shapes::line(a, b), width, profile, StrokeAlign::Center)).collect();
                let found = read_back(&doc_with(PAGE.width(), PAGE.height(), lines), kind);
                let name = format!("{kind:?}, {width} pt, {profile:?}, {degrees} degrees");
                assert_eq!(found.len(), ends.len(), "{name}");
                for (outline, (a, b)) in found.iter().zip(ends) {
                    let gaps = gaps(outline, a, b, unit);
                    assert!(gaps.is_empty(), "{name}, from {a:?}: gaps at {gaps:?} of {outline:?}");
                }
            }
        }
    }
}

/// A stroke inside or outside of its path is a filled outline in each format.
#[test]
fn a_thin_stroke_on_one_side_of_its_path_has_no_gaps() {
    for (kind, units) in FORMATS {
        let unit = 1.0 / units;
        for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
            let corners: Vec<[Point; 4]> =
                places(unit).map(|by| [(70.0, 40.0), (100.0, 57.0), (83.0, 87.0), (53.0, 70.0)].map(|p| Point::from(p) + by)).collect();
            let shape = |corners: &[Point; 4]| {
                let mut bp = BezPath::new();
                bp.move_to(corners[0]);
                corners[1..].iter().for_each(|p| bp.line_to(*p));
                bp.close_path();
                stroked(PathData::from_bezpath(&bp), 0.01, None, align)
            };
            let found = read_back(&doc_with(PAGE.width(), PAGE.height(), corners.iter().map(shape).collect()), kind);
            assert_eq!(found.len(), corners.len(), "{kind:?}, {align:?}");
            for (outline, corners) in found.iter().zip(&corners) {
                for (a, b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
                    let gaps = gaps(outline, *a, *b, unit);
                    assert!(gaps.is_empty(), "{kind:?}, {align:?}, from {a:?} to {b:?}: gaps at {gaps:?} of {outline:?}");
                }
                assert_eq!(outline.winding(Point::new(76.0, 63.0)) % 2, 0, "{kind:?}, {align:?}: the middle is open");
            }
        }
    }
}

/// A PICT of a page 2,500 points wide has 13 units a point, so the sides of a line one unit wide at whole points lie
/// halfway between units.
#[test]
fn a_thin_level_or_upright_line_is_one_pict_unit_wide() {
    for (side, units) in [(144.0, 16.0), (2500.0, 13.0)] {
        for step in [1.0, 1.03] {
            let at: Vec<f64> = (1..100).map(|i| f64::from(i) * step).collect();
            let level = at.iter().map(|&y| shapes::line(Point::new(10.0, y), Point::new(110.0, y)));
            let upright = at.iter().map(|&x| shapes::line(Point::new(x, 10.0), Point::new(x, 110.0)));
            let lines = level.chain(upright).map(|p| stroked(p, 0.01, None, StrokeAlign::Center)).collect();
            let found = read_back(&doc_with(side, side, lines), Kind::Pict);
            assert_eq!(found.len(), 2 * at.len(), "{side}, {step}");
            for (i, outline) in found.iter().enumerate() {
                let b = outline.bounding_box();
                let wide = if i < at.len() { b.height() } else { b.width() } * units;
                assert!((wide - 1.0).abs() < 0.05, "{side}, {step}, line {i}: {wide} units wide, {b:?}");
            }
        }
    }
}

/// The sides of this line lie just before the middle between two units, where a fill with the same edges rounds down.
#[test]
fn a_thick_level_pict_line_lies_where_a_fill_does() {
    let y = 20.031_249_98;
    let line = stroked(shapes::line(Point::new(10.0, y), Point::new(110.0, y)), 4.0, None, StrokeAlign::Center);
    let fill = path(shapes::rectangle(Rect::new(10.0, y - 2.0, 110.0, y + 2.0)), blue(), Paint::None, 0.0);
    let found = read_back(&doc_with(PAGE.width(), PAGE.height(), vec![line, fill]), Kind::Pict);
    let sides: Vec<[f64; 2]> = found.iter().map(|p| p.bounding_box()).map(|b| [(b.y0 * 16.0).round(), (b.y1 * 16.0).round()]).collect();
    assert_eq!(sides, [[288.0, 352.0]; 2], "in device units");
}

/// A red line just inside its tile is widened past the tile, onto the blue fill of the next one. The tiles are then
/// written one after another, so that the order of both stays. A line farther inside leaves the tiles one shape for
/// each part, and so does a tile with the line alone.
#[test]
fn tiles_with_a_line_widened_past_them_are_not_merged() {
    let profile = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
    for (x, with_fill, merged) in [(9.99, true, false), (9.0, true, true), (9.99, false, true)] {
        let mut line = stroked(shapes::line(Point::new(x, 1.0), Point::new(x, 9.0)), 0.01, Some(&profile), StrokeAlign::Center);
        line.appearance.stroke_mut().unwrap().paint = red();
        let fill = path(shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 10.0)), blue(), Paint::None, 0.0);
        let art = std::iter::once(line).chain(with_fill.then_some(fill)).map(Arc::new).collect();
        let mut d = doc_with(40.0, 40.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), pattern("tile"), Paint::None, 0.0)]);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("tile", art) });
        let (ops, _) = Scene::new(&d, d.artboards[0].rect, true).with_units(2540.0 / 72.0).run();
        let reds = ops.iter().filter(|op| matches!(op, Op::Fill { rgb: [255, 0, 0], .. })).count();
        assert_eq!(reds == 1, merged, "{x}, {with_fill}: {reds} red shapes");
    }
}

/// A gradient on a thin stroke is an image clipped to the outline of the stroke, which the writer rounds as it rounds
/// a fill. Without device units, for a writer that does not round, each outline has the width of its stroke.
#[test]
fn a_thin_outline_is_widened_for_each_paint_where_points_are_rounded() {
    let r = Rect::new(36.0, 36.0, 72.0, 108.0);
    for paint in [blue(), Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))] {
        let mut n = stroked(shapes::rectangle(r), 0.01, None, StrokeAlign::Inside);
        n.appearance.stroke_mut().unwrap().paint = paint.clone();
        let d = doc_with(PAGE.width(), PAGE.height(), vec![n]);
        let width = |scene: Scene| {
            let area = |op: &Op| match op {
                Op::Fill { path, .. } => Some(path.area().abs()),
                Op::Clip { path, rule: FillRule::NonZero } if path.bounding_box() != PAGE => Some(path.area().abs()),
                _ => None,
            };
            let areas: Vec<f64> = scene.run().0.iter().filter_map(area).collect();
            assert_eq!(areas.len(), 1, "{paint:?}");
            areas[0] / r.perimeter(0.1)
        };
        let (rounded, own) = (width(Scene::new(&d, PAGE, true).with_units(16.0)), width(Scene::new(&d, PAGE, true)));
        assert!((1.38..1.42).contains(&(rounded * 16.0)), "{paint:?}: {rounded}");
        assert!((own - 0.01).abs() < 0.0002, "{paint:?}: {own}");
    }
}
