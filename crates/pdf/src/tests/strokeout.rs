//! Strokes a PDF stroke can't draw — width profiles, brushes — are written as the canvas's filled
//! outlines; aligned strokes are clipped like on the canvas, open paths stroke centred.

use craft_geom::{PathData, Point, Rect, SubPath};
use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, LineJoin, Node, NodeId, StrokeAlign, StrokeLayer, WidthProfile};
use vectorcraft_testkit::raster::{render_artboard, render_region};

use crate::tests_stroke::{line_doc, painted_boxes};
use crate::*;

fn black(width: f64, f: impl FnOnce(&mut StrokeLayer)) -> StrokeLayer {
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), width);
    f(&mut st);
    st
}

#[test]
fn a_lens_profile_is_written_as_a_fill() {
    let (d, _) = line_doc(black(10.0, |s| s.profile = Some(WidthProfile::lens())));
    let (fills, strokes) = painted_boxes(&d);
    assert!(strokes.is_empty(), "{strokes:?}");
    assert_eq!(fills.len(), 1);
    // The lens is full width (10 pt) only in the middle of the 20..80 line.
    assert!((fills[0].height() - 10.0).abs() < 0.05 && (fills[0].width() - 60.0).abs() < 0.05, "{:?}", fills[0]);
}

#[test]
fn an_open_path_with_inside_alignment_strokes_centred() {
    let (d, _) = line_doc(black(4.0, |s| s.align = StrokeAlign::Inside));
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    let mut widths = vec![];
    back.walk(|m| {
        assert!(!matches!(m.kind, vectorcraft_doc::NodeKind::Group { clip: true, .. }), "no clip");
        widths.extend(m.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.width) } else { None }));
    });
    assert_eq!(widths.len(), 1);
    assert!((widths[0] - 4.0).abs() < 1e-3, "{widths:?}");
}

#[test]
fn brushed_strokes_are_written_as_their_art() {
    let (d, _) = line_doc(black(2.0, |s| s.brush = Some("Tapered Stroke".into())));
    let (fills, strokes) = painted_boxes(&d);
    assert!(strokes.is_empty() && !fills.is_empty(), "{fills:?} {strokes:?}");
}

/// The outer band of an outside stroke and the tip of a miter lie past the box a freeform gradient
/// is painted on: they have the colors the canvas gives them, those at the box's edge, also beside a
/// gradient point there.
#[test]
fn a_freeform_gradient_past_its_box_has_the_colors_of_the_canvas() {
    let (green, red) = (Color::rgb(0.0, 1.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
    let square = craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 160.0, 160.0));
    let peak = SubPath::polyline(&[Point::new(85.0, 100.0), Point::new(100.0, 40.0), Point::new(115.0, 100.0)], false);
    // The gradient's box starts at x 30 for the square and at y 36 for the peak, whose tip runs up
    // to y 23.5.
    let band = (square, 20.0, StrokeAlign::Outside, [(18.0, 100.0), (44.0, 100.0)], (22, 100));
    let tip = (PathData::single(peak), 8.0, StrokeAlign::Center, [(100.0, 28.0), (100.0, 46.0)], (100, 29));
    for (shape, width, align, [near, far], (x, y)) in [band, tip] {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        g.freeform =
            Some(Freeform { points: vec![FreeformPoint::new(near.into(), green), FreeformPoint::new(far.into(), red)], ..Default::default() });
        let mut st = StrokeLayer::new(Paint::Gradient(Box::new(g)), width);
        (st.align, st.join, st.miter_limit) = (align, LineJoin::Miter, 10.0);
        let mut d = Document::new(200.0, 200.0);
        let mut n = Node::path(NodeId(0), shape, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
        n.id = d.alloc_id();
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, n).unwrap();
        let want = render_artboard(&d).over_white(x, y);
        let got = render_artboard(&import(&export(&d, &PdfOptions::default()).unwrap()).unwrap()).over_white(x, y);
        assert!(want[0] > 80 && want[1] > 80 && want[2] < 40, "the canvas mixes both points at {x}, {y}: {want:?}");
        assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 24), "at {x}, {y}: {got:?}, not {want:?}");
    }
}

/// The stretch at the edge of a freeform gradient that has one color is as narrow as on the canvas in
/// a pattern's tile drawn enlarged, as wide as there in a tile the canvas draws smaller than its size
/// on the page, and as narrow on a page long enough to be written in larger units.
#[test]
fn a_freeform_gradients_edge_is_sized_as_it_is_drawn() {
    let filled = |r: Rect, points: [Point; 2]| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let [green, red] = points;
        let points = vec![FreeformPoint::new(green, Color::rgb(0.0, 1.0, 0.0)), FreeformPoint::new(red, Color::rgb(1.0, 0.0, 0.0))];
        g.freeform = Some(Freeform { points, ..Default::default() });
        Node::path(NodeId(0), craft_geom::shapes::rectangle(r), Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0))
    };
    // Each gradient's box starts halfway between a green and a red point close to its left side.
    let tiled = |side: f64, scale: f64, art: Node| {
        let mut d = Document::new(100.0, 100.0);
        let mut def = vectorcraft_doc::PatternDef::new("Tile", vec![std::sync::Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, side, side);
        d.patterns.push(def);
        let paint = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::scale(scale) };
        let page = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        (d, Node::path(NodeId(0), page, Appearance::basic(paint, Paint::None, 0.0)))
    };
    let (enlarged, tiles) = tiled(10.0, 10.0, filled(Rect::new(1.0, 1.0, 9.0, 9.0), [Point::new(0.2, 5.0), Point::new(1.8, 5.0)]));
    // The canvas draws a tile this large at 2 pixels a unit, so the gradient's box is 64 cells wide,
    // and the center of its first cell is halfway between the points. At the tile's size on the page
    // it would be 256 cells wide.
    let near = [Point::new(1.0, 8.0), Point::new(2.5625, 8.0)];
    let (large, large_tiles) = tiled(1024.0, 8.0, filled(Rect::new(1.0, 1.0, 101.0, 101.0), near));
    let long = Document::new(144_000.0, 200.0);
    let square = filled(Rect::new(10.0, 10.0, 110.0, 110.0), [Point::new(2.0, 60.0), Point::new(18.0, 60.0)]);
    let cases =
        [(enlarged, tiles, 50, "an enlarged tile"), (large, large_tiles, 64, "a tile past the longest side"), (long, square, 60, "a long page")];
    for (mut d, mut n, y, name) in cases {
        d.raster_effects_ppi = 300.0;
        n.id = d.alloc_id();
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, n).unwrap();
        let settings: PdfSettings = serde_json::from_value(serde_json::json!({"longPagesInPoints": false})).unwrap();
        let mut back = import(&export(&d, &PdfOptions { settings, ..Default::default() }).unwrap()).unwrap();
        // Only the corner with the gradient is drawn of the long page.
        let [want, got] = [&mut d, &mut back].map(|d| {
            d.artboards[0].rect = Rect::new(0.0, 0.0, 120.0, 120.0);
            render_artboard(d).over_white(11, y)
        });
        assert!(want[0] > 80 && want[1] > 60, "{name}: the canvas mixes both points there: {want:?}");
        assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 35), "{name}: {got:?}, not {want:?}");
    }
}

/// The canvas rounds the scale it draws a pattern's tile at up to a power of two, so the edge of a
/// freeform gradient in the tile has the colors of smaller cells than the gradient's size on the page
/// asks for. The export has the canvas's colors.
#[test]
fn a_freeform_gradients_edge_in_a_tile_follows_the_scale_the_canvas_rounds_to() {
    // The gradient's box is 40 units wide from x 8. At two pixels a point the canvas draws the tile at
    // 4 pixels a unit, so the box is 64 cells wide, and the center of the first is halfway between the
    // points. At the 3 pixels a unit the page asks for it would be 32 cells wide, the first centered on
    // the red point.
    let points = [(8.0, Color::rgb(0.0, 1.0, 0.0)), (8.625, Color::rgb(1.0, 0.0, 0.0))];
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    let points = points.map(|(x, c)| FreeformPoint::new(Point::new(x, 28.625), c));
    g.freeform = Some(Freeform { points: points.to_vec(), ..Default::default() });
    let mut st = StrokeLayer::new(Paint::Gradient(Box::new(g)), 8.0);
    st.align = StrokeAlign::Outside;
    let square = craft_geom::shapes::rectangle(Rect::new(12.0, 12.0, 44.0, 44.0));
    let art = Node::path(NodeId(0), square, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
    let mut d = Document::new(100.0, 100.0);
    let mut def = vectorcraft_doc::PatternDef::new("Tile", vec![std::sync::Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 200.0, 200.0);
    d.patterns.push(def);
    let paint = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::scale(1.5) };
    let page = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut n = Node::path(NodeId(0), page, Appearance::basic(paint, Paint::None, 0.0));
    n.id = d.alloc_id();
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, n).unwrap();
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    // In the stroke's outer band, past the box, two pixels a point.
    let [want, got] = [&d, &back].map(|d| render_region(d, d.artboards[0].rect, 2.0).over_white(18, 86));
    assert!(want[0] > 80 && want[1] > 80, "the canvas mixes both points there: {want:?}");
    assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 24), "{got:?}, not {want:?}");
}

/// In a CMYK document the canvas draws a gradient of Lab points in larger cells, so its colors past
/// the box come from farther in; an opacity mask's art keeps the smaller cells. The export has the
/// canvas's colors for both.
#[test]
fn lab_points_past_the_box_have_the_colors_of_the_canvas_in_a_cmyk_document() {
    // The gradient's box is 512 points wide from x 40: the center of its first cell is halfway
    // between the black and the white point in cells of 8 points, and beside the black one in cells
    // of 2.
    let stroked = || {
        let points = [(40.0, 0.0), (48.0, 100.0)].map(|(x, l)| FreeformPoint::new(Point::new(x, 296.0), Color::lab(l, 0.0, 0.0)));
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        g.freeform = Some(Freeform { points: points.to_vec(), ..Default::default() });
        let mut st = StrokeLayer::new(Paint::Gradient(Box::new(g)), 40.0);
        st.align = StrokeAlign::Outside;
        let square = craft_geom::shapes::rectangle(Rect::new(60.0, 60.0, 532.0, 532.0));
        Node::path(NodeId(0), square, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() })
    };
    let page = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 600.0, 600.0));
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let mut masked = Node::path(NodeId(0), page, Appearance::basic(black, Paint::None, 0.0));
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(stroked(), true)));
    for (mut n, shows, name) in [(stroked(), 80..=170, "art"), (masked, 200..=255, "mask art")] {
        let mut d = Document::new(600.0, 600.0);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        n.id = d.alloc_id();
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, n).unwrap();
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        // The outer band of the stroke at x 30, two pixels a point.
        let [want, got] = [&d, &back].map(|d| render_region(d, d.artboards[0].rect, 2.0).over_white(60, 592));
        assert!((0..3).all(|i| shows.contains(&want[i])), "{name}: the canvas shows {want:?}");
        assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 24), "{name}: {got:?}, not {want:?}");
    }
}

/// The clip frame of an outside stroke covers its miter spikes: a thin spike far above a sharp
/// apex is as dark in the exported PDF as on the canvas.
#[test]
fn outside_strokes_keep_their_miter_spikes() {
    let mut d = Document::new(300.0, 300.0);
    let tri = SubPath::polyline(&[Point::new(130.0, 250.0), Point::new(170.0, 250.0), Point::new(150.0, 100.0)], true);
    let st = black(10.0, |s| {
        s.align = StrokeAlign::Outside;
        s.join = LineJoin::Miter;
        s.miter_limit = 10.0;
    });
    let mut n = Node::path(NodeId(0), PathData::single(tri), Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
    n.id = d.alloc_id();
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, n).unwrap();
    // The spike's tip is ~76 pt above the apex (10 pt / sin 7.6°); 60 pt up it is still 4 pt wide.
    let (x, y) = (150, 40);
    let canvas = render_artboard(&d);
    let back = render_artboard(&import(&export(&d, &PdfOptions::default()).unwrap()).unwrap());
    let dark = |p: [u8; 3]| p.iter().all(|c| *c < 64);
    assert!(dark(canvas.over_white(x, y)), "the canvas draws the spike: {:?}", canvas.over_white(x, y));
    assert!(dark(back.over_white(x, y)), "the PDF keeps the spike: {:?}", back.over_white(x, y));
    assert!(!dark(back.over_white(x, 20)), "past its tip");
}
