//! HP-GL export: the instructions written, pens, origins, what is cut and left out, limits, and
//! plots read back by the HP-GL reader.

use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, shapes};
use kurbo::PathEl;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, LayerColor, Node, NodeKind, TextObject};

use super::*;

/// A 200 × 100 pt document whose first layer holds what `nodes` makes.
fn doc_with(nodes: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
    let mut d = Document::new(200.0, 100.0);
    let nodes = nodes(&mut d);
    let layer = d.layers[0].id;
    for n in nodes {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

fn stroked(d: &mut Document, p: PathData, c: Color) -> Node {
    Node::path(d.alloc_id(), p, Appearance::basic(Paint::None, Paint::solid(c), 1.0))
}

fn filled(d: &mut Document, p: PathData, c: Color) -> Node {
    Node::path(d.alloc_id(), p, Appearance::basic(Paint::solid(c), Paint::None, 1.0))
}

fn placed_image(d: &mut Document) -> Node {
    let image = vectorcraft_doc::ImageObject {
        key: "raster-1".into(),
        width: 4,
        height: 2,
        xf: Affine::translate((10.0, 20.0)) * Affine::scale(5.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))
}

/// The pieces made to see whether a brushed stroke draws come off what the plot may look at. A stroke
/// with more of them counts as drawing, so its blur is reported.
#[test]
fn brush_pieces_come_off_what_the_plot_may_look_at() {
    let tile = |opacity: f32| {
        let mut n =
            Node::path(vectorcraft_doc::NodeId(0), rect(0.0, 0.0, 10.0, 4.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.opacity = opacity;
        n
    };
    // A closed path takes no start tile, so only the clear side tiles are placed on it.
    let pattern = vectorcraft_brush::PatternBrush { side: tile(0.0), start: Some(tile(1.0)), ..Default::default() };
    let d = doc_with(|d| {
        vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Clear".into(), kind: vectorcraft_brush::BrushKind::Pattern(pattern) }]);
        let mut n = stroked(d, rect(20.0, 20.0, 80.0, 80.0), Color::BLACK);
        let stroke = n.appearance.stroke_mut().unwrap();
        stroke.brush = Some("Clear".into());
        stroke.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
        vec![n]
    });
    for (limit, warned) in [(vectorcraft_effects::MAX_LOOKED_AT, false), (30, true)] {
        let mut walk = Walk::new(&d, d.artboards[0].rect, 0.1);
        walk.look_left = limit;
        walk.node(&d.layers[0], false);
        assert_eq!(walk.warnings.iter().any(|w| w == RASTER_FX), warned, "{limit} to look at: {:?}", walk.warnings);
        assert!(limit - walk.look_left > 20, "{limit} to look at, {} left", walk.look_left);
    }
}

fn line(a: (f64, f64), b: (f64, f64)) -> PathData {
    let mut bp = BezPath::new();
    bp.move_to(a);
    bp.line_to(b);
    PathData::from_bezpath(&bp)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PathData {
    shapes::rectangle(Rect::new(x0, y0, x1, y1))
}

/// The options with the first artboard as the region.
fn opts(d: &Document) -> HpglOptions {
    HpglOptions { region: d.artboards[0].rect, ..HpglOptions::default() }
}

fn plot(d: &Document, o: &HpglOptions) -> HpglOutput {
    match export(d, o) {
        Ok(out) => out,
        Err(e) => panic!("{e}"),
    }
}

fn text(out: &HpglOutput) -> String {
    String::from_utf8(out.bytes.clone()).expect("ASCII")
}

/// A black square outline, a red line and a blue ellipse filled without a stroke.
fn three() -> Document {
    doc_with(|d| {
        vec![
            stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK),
            stroked(d, line((70.0, 20.0), (150.0, 80.0)), Color::rgb8(255, 0, 0)),
            filled(d, shapes::ellipse(Rect::new(70.0, 30.0, 130.0, 70.0)), Color::rgb8(0, 0, 255)),
        ]
    })
}

/// Every instruction in the HP-GL reference guide's form: a two-letter mnemonic, integer
/// parameters separated by commas, and a semicolon (https://support.hp.com/sg-en/document/c01121263).
#[test]
fn a_plot_is_pen_moves_in_plotter_units_from_the_bottom_left() {
    let d = doc_with(|d| vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK)]);
    let out = plot(&d, &opts(&d));
    // 1016 units to the inch, y up from the artboard's bottom edge; the square closes.
    assert_eq!(text(&out), "IN;PU;SP1;PU141,1270;PD847,1270,847,847,141,847,141,1270;PU;SP0;");
    for i in text(&out).split_terminator(';') {
        let (op, params) = i.split_at(2);
        assert!(op.bytes().all(|c| c.is_ascii_uppercase()), "{i}");
        assert!(params.is_empty() || params.split(',').all(|v| v.parse::<i64>().is_ok()), "{i}");
    }
    assert_eq!(out.pens, [[0, 0, 0]]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn the_origin_can_be_the_center() {
    let d = doc_with(|d| vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK)]);
    let out = plot(&d, &HpglOptions { origin: Origin::Center, ..opts(&d) });
    // The artboard's center is (100, 50): x from -1270, y from 564 (40 pt up).
    assert_eq!(text(&out), "IN;PU;SP1;PU-1270,564;PD-564,564,-564,141,-1270,141,-1270,564;PU;SP0;");
}

#[test]
fn each_new_color_is_the_next_pen_and_pens_draw_in_turn() {
    let d = doc_with(|d| {
        vec![
            stroked(d, line((10.0, 10.0), (20.0, 10.0)), Color::rgb8(255, 0, 0)),
            stroked(d, line((10.0, 20.0), (20.0, 20.0)), Color::BLACK),
            stroked(d, line((10.0, 30.0), (20.0, 30.0)), Color::rgb8(255, 0, 0)),
        ]
    });
    let out = plot(&d, &opts(&d));
    assert_eq!(out.pens, [[255, 0, 0], [0, 0, 0]]);
    assert_eq!(text(&out), "IN;PU;SP1;PU141,1270;PD282,1270;PU141,988;PD282,988;PU;SP2;PU141,1129;PD282,1129;PU;SP0;");
    // A pen table: each color takes the nearest pen's (red is as near black as blue, and black
    // comes first).
    let table = plot(&d, &HpglOptions { pens: vec![[0, 0, 0], [0, 0, 255]], ..opts(&d) });
    assert_eq!(table.pens, [[0, 0, 0], [0, 0, 255]]);
    assert!(text(&table).starts_with("IN;PU;SP1;PU141,1270;"), "{}", text(&table));
    assert!(!text(&table).contains("SP2"), "{}", text(&table));
}

#[test]
fn classic_hpgl_preserves_explicit_pen_gaps_and_path_order() {
    let d = doc_with(|d| {
        vec![
            stroked(d, line((130.0, 70.0), (140.0, 80.0)), Color::rgb8(0, 0, 255)),
            stroked(d, line((10.0, 20.0), (20.0, 40.0)), Color::rgb8(255, 0, 0)),
            stroked(d, line((80.0, 60.0), (90.0, 70.0)), Color::rgb8(0, 0, 255)),
        ]
    });
    let out =
        plot(&d, &HpglOptions { version: Version::Hpgl, origin: Origin::Center, pens: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255]], ..opts(&d) });
    // The empty green pen must leave the two blue paths on pen three.
    assert_eq!(out.bytes, b"IN;PU;SP1;PU-1270,423;PD-1129,141;PU;SP3;PU423,-282;PD564,-423;PU-282,-141;PD-141,-282;PU;SP0;");
}

#[test]
fn a_filled_path_is_its_closed_outline_and_a_stroke_its_line() {
    let d = doc_with(|d| {
        let mut open = BezPath::new();
        open.move_to((10.0, 10.0));
        open.line_to((20.0, 10.0));
        open.line_to((20.0, 20.0));
        let open = PathData::from_bezpath(&open);
        let both = Node::path(d.alloc_id(), open.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb8(255, 0, 0)), 1.0));
        vec![filled(d, open.clone(), Color::BLACK), stroked(d, open, Color::BLACK), both]
    });
    let out = plot(&d, &opts(&d));
    let t = text(&out);
    assert!(t.contains("PU141,1270;PD282,1270,282,1129,141,1270;"), "the fill closes: {t}");
    assert!(t.contains("PU141,1270;PD282,1270,282,1129;PU;"), "the stroke doesn't: {t}");
    // A path with a fill and a stroke is closed too, in its stroke's color.
    assert_eq!(out.pens, [[0, 0, 0], [255, 0, 0]]);
    assert!(t.ends_with("SP2;PU141,1270;PD282,1270,282,1129,141,1270;PU;SP0;"), "{t}");
}

/// A gradient mesh is its outline, once, in the average of its points' colors.
#[test]
fn a_gradient_mesh_is_its_outline() {
    let d = doc_with(|d| {
        let mesh = vectorcraft_doc::live::GradientMesh::from_surface(4, 4, &|u, v| Point::new(10.0 + u * 50.0, 10.0 + v * 50.0), &|u, _| {
            if u < 0.5 { Color::rgb8(255, 0, 0) } else { Color::rgb8(0, 0, 255) }
        });
        vec![Node::new(d.alloc_id(), NodeKind::Mesh(mesh))]
    });
    let out = plot(&d, &opts(&d));
    let t = text(&out);
    assert_eq!(t.matches("PD").count(), 1, "{t}");
    assert!(t.starts_with("IN;PU;SP1;PU"), "{t}");
    // The square's four corners are on the line it draws.
    for corner in ["141,1270", "847,1270", "847,564", "141,564"] {
        assert!(t.contains(corner), "{corner} in {t}");
    }
    let [r, g, b] = out.pens[0];
    assert!(r > 0 && b > 0 && g == 0, "{:?}", out.pens);
}

/// A square gradient mesh, 30 pt a side, at `x`.
fn mesh_at(x: f64) -> vectorcraft_doc::live::GradientMesh {
    vectorcraft_doc::live::GradientMesh::from_surface(4, 4, &|u, v| Point::new(x + u * 30.0, 10.0 + v * 30.0), &|_, _| Color::BLACK)
}

fn blend_of(d: &mut Document, keys: Vec<Node>, steps: u32) -> Node {
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(steps), ..Default::default() };
    Node::new(d.alloc_id(), NodeKind::Blend { children: keys.into_iter().map(Arc::new).collect(), spec: Box::new(spec) })
}

/// A mesh inside a blend is its outline too: a blend of two meshes with one step between them
/// draws three outlines. A mesh whose every point is at 0% opacity draws nothing.
#[test]
fn meshes_in_blends_are_outlines_and_clear_meshes_draw_nothing() {
    let d = doc_with(|d| {
        let keys = vec![Node::new(d.alloc_id(), NodeKind::Mesh(mesh_at(10.0))), Node::new(d.alloc_id(), NodeKind::Mesh(mesh_at(110.0)))];
        let mut clear = mesh_at(60.0);
        clear.points.iter_mut().for_each(|p| p.opacity = 0.0);
        vec![blend_of(d, keys, 1), Node::new(d.alloc_id(), NodeKind::Mesh(clear))]
    });
    let t = text(&plot(&d, &opts(&d)));
    assert_eq!(t.matches("PD").count(), 3, "{t}");
}

/// A path whose stroke has a gradient of only clear stops and `brush`.
fn clear_brushed(d: &mut Document, brush: &str) -> Node {
    let paint = Paint::Gradient(Box::new(clear_gradient()));
    let mut n = Node::path(d.alloc_id(), rect(10.0, 10.0, 40.0, 40.0), Appearance::basic(Paint::None, paint, 1.0));
    if let Some(s) = n.appearance.stroke_mut() {
        s.brush = Some(brush.into());
    }
    n
}

/// `plots_nothing` picks the objects and layers that a plot draws nothing of: a path that paints
/// nothing (one with a gradient of only clear stops included, unless a brush draws its own art
/// along it), type that paints nothing, objects at 0% opacity, placed images, meshes with every
/// point at 0% opacity and non-printing layers. Painted paths, type and meshes stay in the plot.
#[test]
fn plots_nothing_picks_what_a_plot_draws_nothing_of() {
    type Make = fn(&mut Document) -> Node;
    let cases: [(&str, Make, bool); 14] = [
        ("stroked", |d| stroked(d, rect(10.0, 10.0, 40.0, 40.0), Color::BLACK), false),
        ("unpainted", |d| Node::path(d.alloc_id(), rect(10.0, 10.0, 40.0, 40.0), Appearance::basic(Paint::None, Paint::None, 1.0)), true),
        (
            "clear gradients",
            |d| {
                let paint = Paint::Gradient(Box::new(clear_gradient()));
                Node::path(d.alloc_id(), rect(10.0, 10.0, 40.0, 40.0), Appearance::basic(paint.clone(), paint, 1.0))
            },
            true,
        ),
        (
            "gradient with one shown stop",
            |d| {
                let mut g = clear_gradient();
                g.gradient.stops[1].opacity = 0.5;
                Node::path(d.alloc_id(), rect(10.0, 10.0, 40.0, 40.0), Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 1.0))
            },
            false,
        ),
        ("brush art under a clear gradient", |d| clear_brushed(d, "Leaves"), false),
        ("calligraphic brush in a clear gradient", |d| clear_brushed(d, "3 pt. Round"), true),
        (
            "type in a clear gradient",
            |d| {
                let style = CharStyle { size: 30.0, fill: Paint::Gradient(Box::new(clear_gradient())), ..CharStyle::default() };
                Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "O", style))))
            },
            true,
        ),
        (
            "unpainted type",
            |d| {
                let style = CharStyle { size: 30.0, fill: Paint::None, ..CharStyle::default() };
                Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "O", style))))
            },
            true,
        ),
        (
            "type with a solid fill",
            |d| {
                let style = CharStyle { size: 30.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
                Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "O", style))))
            },
            false,
        ),
        (
            "clear",
            |d| {
                let mut n = filled(d, rect(10.0, 10.0, 40.0, 40.0), Color::BLACK);
                n.opacity = 0.0;
                n
            },
            true,
        ),
        ("image", placed_image, true),
        (
            "image with Crop Marks",
            |d| {
                let mut n = placed_image(d);
                n.appearance.effects.push(vectorcraft_doc::Effect { id: "cropMarks".into(), params: serde_json::json!({}), visible: true });
                n
            },
            false,
        ),
        ("mesh", |d| Node::new(d.alloc_id(), NodeKind::Mesh(mesh_at(10.0))), false),
        (
            "clear mesh",
            |d| {
                let mut clear = mesh_at(10.0);
                clear.points.iter_mut().for_each(|p| p.opacity = 0.0);
                Node::new(d.alloc_id(), NodeKind::Mesh(clear))
            },
            true,
        ),
    ];
    for (name, make, nothing) in cases {
        let mut held = None;
        let d = doc_with(|d| {
            let n = make(d);
            held = Some(n.clone());
            vec![n]
        });
        let Some(n) = held else { panic!("{name}") };
        assert_eq!(plots_nothing(&d, &Default::default(), &n), nothing, "{name}");
        assert_eq!(text(&plot(&d, &opts(&d))) == "IN;PU;SP0;", nothing, "{name}");
    }
    let mut d = doc_with(|d| vec![stroked(d, rect(10.0, 10.0, 40.0, 40.0), Color::BLACK)]);
    let layer = d.layers[0].id;
    assert!(!plots_nothing(&d, &Default::default(), &d.layers[0]));
    if let Some(NodeKind::Layer { printable, .. }) = d.node_mut(layer).map(|n| &mut n.kind) {
        *printable = false;
    }
    assert!(plots_nothing(&d, &Default::default(), &d.layers[0]));
    assert_eq!(text(&plot(&d, &opts(&d))), "IN;PU;SP0;");
}

/// A hidden effect draws nothing, so `plots_nothing` still picks unpainted paths and type that have
/// one, on the object, a fill of its own or its type path. Those with a visible effect are not picked.
#[test]
fn plots_nothing_picks_unpainted_art_with_a_hidden_effect() {
    for visible in [false, true] {
        let blur = || vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible };
        let unpainted = || Appearance::basic(Paint::None, Paint::None, 1.0);
        let mut d = Document::new(200.0, 100.0);
        let mut path = Node::path(d.alloc_id(), rect(10.0, 10.0, 40.0, 40.0), unpainted());
        path.appearance.effects.push(blur());
        let style = CharStyle { size: 30.0, fill: Paint::None, ..CharStyle::default() };
        let mut area = TextObject::point(Point::ZERO, "O", style);
        area.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 60.0)) };
        let mut own = Node::new(d.alloc_id(), NodeKind::Text(Box::new(area.clone())));
        own.appearance.effects.push(blur());
        let mut on_fill = Node::new(d.alloc_id(), NodeKind::Text(Box::new(area.clone())));
        let mut look = unpainted();
        look.fill_mut().unwrap().effects.push(blur());
        on_fill.appearance = look.into();
        // A type path without paint has no look at all, so this one has a clear gradient.
        let mut frame = Appearance::basic(Paint::Gradient(Box::new(clear_gradient())), Paint::None, 1.0);
        frame.effects.push(blur());
        area.type_path_paint = Some(Box::new(frame));
        let on_frame = Node::new(d.alloc_id(), NodeKind::Text(Box::new(area)));
        for (what, n) in [("a path", path), ("type", own), ("a fill of type", on_fill), ("a type path", on_frame)] {
            assert_eq!(plots_nothing(&d, &Default::default(), &n), !visible, "{what}, effect visible: {visible}");
        }
    }
}

/// Live art that makes more objects than the plot's limit (1,000 in tests) is left out with a
/// warning.
#[test]
fn live_art_past_its_limit_is_left_out() {
    let d = doc_with(|d| {
        let keys = vec![stroked(d, line((10.0, 10.0), (10.0, 20.0)), Color::BLACK), stroked(d, line((190.0, 10.0), (190.0, 20.0)), Color::BLACK)];
        vec![blend_of(d, keys, 1_200)]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == LIVE_LEFT_OUT), "{:?}", out.warnings);
    assert_eq!(text(&out), "IN;PU;SP0;");
}

/// `steps` steps between a clipping group with a red member and a blue path.
fn group_to_path_blend(steps: u32) -> Document {
    doc_with(|d| {
        let clip = Node::path(d.alloc_id(), rect(10.0, 10.0, 30.0, 30.0), Appearance::basic(Paint::None, Paint::None, 0.0));
        let member = filled(d, rect(10.0, 10.0, 30.0, 30.0), Color::rgb8(255, 0, 0));
        let mut window = Node::group(d.alloc_id(), vec![clip.into(), member.into()]);
        window.set_clips(true);
        let last = filled(d, rect(150.0, 10.0, 170.0, 30.0), Color::rgb8(0, 0, 255));
        vec![blend_of(d, vec![window, last], steps)]
    })
}

/// The first step of a blend between a clipping group and a path is the clipping group with the
/// path's fill as its own: the outline of that fill is drawn with the pen of the path.
#[test]
fn a_step_that_is_a_group_with_a_fill_of_its_own_is_drawn() {
    let d = group_to_path_blend(3);
    let out = plot(&d, &HpglOptions { version: Version::Hpgl2, ..opts(&d) });
    assert!(!out.warnings.iter().any(|w| w == LIVE_LEFT_OUT), "{:?}", out.warnings);
    let lines = polylines(&super::super::import(&out.bytes).unwrap().document);
    // The reader's artboard is round what the art paints, whose left edge is at 10.
    let edge = lines.iter().flat_map(|l| &l.0).map(|p| p.x).fold(f64::INFINITY, f64::min) - 10.0;
    let blue = Paint::solid(Color::rgb8(0, 0, 255));
    for (x0, x1) in [(45.0, 65.0), (80.0, 100.0), (115.0, 135.0), (150.0, 170.0)] {
        let inside = |p: &Point| (x0 - 0.2..=x1 + 0.2).contains(&(p.x - edge));
        let drawn = lines.iter().any(|(points, color)| color.as_ref() == Some(&blue) && points.iter().any(inside));
        assert!(drawn, "a blue outline from {x0} to {x1}: {lines:?}");
    }
}

/// The fills that groups among the steps have of their own count toward the plot's limit (1,000 in
/// tests): 450 steps fit, and the fills of the 225 that are groups do not all fit after them.
#[test]
fn the_paint_of_steps_past_the_limit_for_live_art_is_reported() {
    for (steps, warned) in [(3, false), (450, true)] {
        let d = group_to_path_blend(steps);
        let out = plot(&d, &opts(&d));
        assert_eq!(out.warnings.iter().any(|w| w == LIVE_LEFT_OUT), warned, "{steps} steps: {:?}", out.warnings);
        assert!(text(&out).contains("PD"), "{steps} steps are plotted");
    }
}

#[test]
fn invisible_group_paint_leaves_room_to_plot_a_later_blend() {
    let mut d = Document::new(200.0, 100.0);
    let first = filled(&mut d, rect(10.0, 10.0, 30.0, 30.0), Color::BLACK);
    let last = filled(&mut d, rect(150.0, 10.0, 170.0, 30.0), Color::BLACK);
    let mut painted = Node::group(d.alloc_id(), vec![Arc::new(first.clone())]);
    painted.appearance = first.appearance.clone();
    let blend = blend_of(&mut d, vec![first, last], 3);
    let blend_art = vectorcraft_effects::expand_live(Some(&d), &blend);
    let room = blend_art.iter().map(|c| c.count() as u64).sum::<u64>();

    for hidden in [true, false] {
        let mut skipped = Node::group(d.alloc_id(), vec![Arc::new(painted.clone())]);
        skipped.visible = !hidden;
        skipped.opacity = if hidden { 1.0 } else { 0.0 };
        let expanded = Node::group(d.alloc_id(), vec![Arc::new(skipped)]);
        let mut walk = Walk::new(&d, d.artboards[0].rect, 0.1);
        walk.origin = Some(Point::ZERO);
        walk.generated = MAX_GENERATED - room;

        walk.paint_groups(&mut [expanded]);
        walk.node(&blend, false);

        assert!(!walk.warnings.iter().any(|w| w == LIVE_LEFT_OUT), "hidden {hidden}: {:?}", walk.warnings);
        assert!(!walk.runs.is_empty(), "blend plots with hidden {hidden}");
    }
}

/// A placed file whose baked art takes more than what is left of the limit is drawn as the file has
/// it, and counts as art left out.
#[test]
fn a_placed_file_whose_baked_art_does_not_fit_is_drawn_as_the_file_has_it() {
    // The plotted runs, whether art counts as left out, and whether the plot leaves out live art.
    let draw = |baked: Option<(usize, u64)>| {
        let d = crate::tests::with_placed_file("hpgl-baked-too-large", baked.map(|(n, _)| n));
        let mut walk = Walk::new(&d, d.artboards[0].rect, 0.1);
        walk.generated = baked.map_or(0, |(_, generated)| generated);
        let before = vectorcraft_effects::art_left_out();
        walk.node(&d.layers[0], false);
        (walk.runs.len(), [vectorcraft_effects::art_left_out() != before, walk.warned(LIVE_LEFT_OUT)])
    };
    let (own, left_out) = draw(None);
    assert!(own > 0 && left_out == [false; 2]);
    let (all, left_out) = draw(Some((200, 0)));
    assert!(all > own && left_out == [false; 2]);
    // More than the whole limit, and more than what other art left of it.
    for baked in [(1_200, 0), (200, 900)] {
        assert_eq!(draw(Some(baked)), (own, [true, false]), "{baked:?}");
    }
}

/// A line shorter than a plotter unit draws nothing and takes no pen.
#[test]
fn a_line_that_draws_nothing_takes_no_pen() {
    let d = doc_with(|d| {
        vec![stroked(d, line((10.0, 10.0), (10.01, 10.0)), Color::rgb8(255, 0, 0)), stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK)]
    });
    let out = plot(&d, &opts(&d));
    assert_eq!(out.pens, [[0, 0, 0]]);
    assert!(text(&out).starts_with("IN;PU;SP1;PU141,1270;"), "{}", text(&out));
    let two = plot(&d, &HpglOptions { version: Version::Hpgl2, ..opts(&d) });
    assert!(two.bytes.starts_with(b"IN;NP2;PC1,0,0,0;PU;SP1;PE"), "{:?}", String::from_utf8_lossy(&two.bytes));
}

/// The plots of one export share the pens: a color is the same pen in each, numbered in the
/// order the plots first draw in it.
#[test]
fn the_plots_of_one_export_share_their_pens() {
    let d = doc_with(|d| {
        vec![
            stroked(d, line((10.0, 10.0), (20.0, 10.0)), Color::BLACK),
            stroked(d, line((110.0, 10.0), (120.0, 10.0)), Color::rgb8(255, 0, 0)),
            stroked(d, line((110.0, 20.0), (120.0, 20.0)), Color::BLACK),
        ]
    });
    let regions = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(100.0, 0.0, 200.0, 100.0)];
    let plots = export_regions(&d, &HpglOptions::default(), &regions).unwrap();
    assert_eq!(plots.len(), 2);
    for p in &plots {
        assert_eq!(p.pens, [[0, 0, 0], [255, 0, 0]]);
    }
    assert_eq!(text(&plots[0]), "IN;PU;SP1;PU141,1270;PD282,1270;PU;SP0;");
    assert_eq!(text(&plots[1]), "IN;PU;SP1;PU141,1129;PD282,1129;PU;SP2;PU141,1270;PD282,1270;PU;SP0;");
}

#[test]
fn hidden_and_non_printing_art_is_left_out() {
    let mut d = doc_with(|d| {
        let mut hidden = stroked(d, rect(10.0, 10.0, 20.0, 20.0), Color::BLACK);
        hidden.visible = false;
        let none = Node::path(d.alloc_id(), rect(30.0, 10.0, 40.0, 20.0), Appearance::basic(Paint::None, Paint::None, 1.0));
        vec![hidden, none]
    });
    let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
    if let NodeKind::Layer { printable, .. } = &mut layer.kind {
        *printable = false;
    }
    let art = stroked(&mut d, rect(50.0, 10.0, 60.0, 20.0), Color::BLACK);
    layer.children_mut().unwrap().push(Arc::new(art));
    d.layers.push(Arc::new(layer));
    let out = plot(&d, &opts(&d));
    assert_eq!(text(&out), "IN;PU;SP0;");
    assert_eq!((out.empty, out.left_out), (true, LeftOut { off: false, hidden: true, unpainted: true }));
}

/// A plot says whether it draws lines, and why art of the document is not in it. Art on another
/// artboard is only reported by a plot without lines, and a clipping path without paint not at all.
#[test]
fn a_plot_tells_why_art_is_left_out() {
    fn hidden(d: &mut Document) -> Node {
        let mut n = stroked(d, rect(10.0, 10.0, 20.0, 20.0), Color::BLACK);
        n.visible = false;
        n
    }
    fn bare(d: &mut Document, r: PathData) -> Node {
        Node::path(d.alloc_id(), r, Appearance::basic(Paint::None, Paint::None, 1.0))
    }
    fn on(d: &mut Document) -> Node {
        stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK)
    }
    fn off(d: &mut Document) -> Node {
        stroked(d, rect(300.0, 10.0, 360.0, 40.0), Color::BLACK)
    }
    fn group(d: &mut Document, members: Vec<Node>, clip: bool) -> Node {
        Node::new(d.alloc_id(), NodeKind::Group { children: members.into_iter().map(Arc::new).collect(), clip })
    }
    let none = LeftOut::default();
    let second = Rect::new(280.0, 0.0, 480.0, 100.0);
    /// What is drawn, the art, whether there is a second artboard, whether the plot is empty, and why.
    type Case = (&'static str, fn(&mut Document) -> Vec<Node>, bool, bool, LeftOut);
    let cases: [Case; _] = [
        ("art on the artboard", |d| vec![on(d)], false, false, none),
        ("no art", |_| vec![], false, true, none),
        ("art off the artboard", |d| vec![off(d)], false, true, LeftOut { off: true, ..none }),
        ("art on and off it", |d| vec![on(d), off(d)], false, false, LeftOut { off: true, ..none }),
        (
            "a symbol without paint off the artboard",
            |d| {
                let art = Arc::new(bare(d, rect(300.0, 10.0, 360.0, 40.0)));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art });
                vec![on(d), Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY })]
            },
            false,
            false,
            none,
        ),
        (
            "a stained instance of a symbol without paint off the artboard",
            |d| {
                let art = Arc::new(bare(d, rect(300.0, 10.0, 360.0, 40.0)));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art });
                let mut stained = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
                stained.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
                vec![on(d), stained]
            },
            false,
            false,
            none,
        ),
        (
            "a symbol whose root is hidden off the artboard",
            |d| {
                let mut art = off(d);
                art.visible = false;
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art: Arc::new(art) });
                vec![on(d), Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY })]
            },
            false,
            false,
            LeftOut { off: true, ..none },
        ),
        (
            "an instance off the artboard that paints a symbol without paint, beside one that does not",
            |d| {
                let art = Arc::new(bare(d, rect(300.0, 10.0, 360.0, 40.0)));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "s".into(), art });
                let plain = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
                let mut painted = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
                let stroke = Some(Paint::solid(Color::BLACK));
                painted.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { stroke, ..Default::default() });
                vec![on(d), group(d, vec![plain, painted], false)]
            },
            false,
            false,
            LeftOut { off: true, ..none },
        ),
        (
            "a member off it",
            |d| {
                let members = vec![on(d), off(d)];
                vec![group(d, members, false)]
            },
            false,
            false,
            LeftOut { off: true, ..none },
        ),
        ("art on another artboard", |d| vec![on(d), off(d)], true, false, none),
        (
            "a filled path whose closing segment crosses another artboard",
            |d| {
                let mut bp = BezPath::new();
                bp.move_to((270.0, 50.0));
                bp.line_to((270.0, -10.0));
                bp.line_to((490.0, -10.0));
                bp.line_to((490.0, 50.0));
                vec![on(d), filled(d, PathData::from_bezpath(&bp), Color::BLACK)]
            },
            true,
            false,
            none,
        ),
        (
            "a frame around another artboard",
            |d| vec![on(d), stroked(d, rect(270.0, -10.0, 490.0, 110.0), Color::BLACK)],
            true,
            false,
            LeftOut { off: true, ..none },
        ),
        (
            "a compound frame around another artboard",
            |d| {
                let outer = stroked(d, rect(260.0, -20.0, 500.0, 120.0), Color::BLACK);
                let inner = stroked(d, rect(270.0, -10.0, 490.0, 110.0), Color::BLACK);
                let look = outer.appearance.clone();
                let mut frame =
                    Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(inner)], rule: FillRule::EvenOdd });
                frame.appearance = look;
                vec![on(d), frame]
            },
            true,
            false,
            LeftOut { off: true, ..none },
        ),
        ("only art on another artboard", |d| vec![off(d)], true, true, LeftOut { off: true, ..none }),
        (
            "a frame around the artboard",
            |d| vec![stroked(d, rect(-50.0, -50.0, 250.0, 150.0), Color::BLACK)],
            false,
            true,
            LeftOut { off: true, ..none },
        ),
        ("hidden art", |d| vec![hidden(d)], false, true, LeftOut { hidden: true, ..none }),
        (
            "a hidden image",
            |d| {
                let mut image = placed_image(d);
                image.visible = false;
                vec![image]
            },
            false,
            true,
            none,
        ),
        (
            "art on the artboard and a frame around it",
            |d| vec![on(d), stroked(d, rect(-50.0, -50.0, 250.0, 150.0), Color::BLACK)],
            false,
            false,
            LeftOut { off: true, ..none },
        ),
        (
            "a frame that a clipping mask hides",
            |d| {
                let members = vec![bare(d, rect(50.0, 20.0, 80.0, 60.0)), stroked(d, rect(-50.0, -50.0, 250.0, 150.0), Color::BLACK)];
                vec![group(d, members, true)]
            },
            false,
            true,
            none,
        ),
        (
            "a path without paint in a group with a hidden fill",
            |d| {
                let path = bare(d, rect(10.0, 10.0, 20.0, 20.0));
                let mut g = group(d, vec![path], false);
                let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0);
                if let Some(AppearanceItem::Fill(f)) = look.items.first_mut() {
                    f.visible = false;
                }
                g.appearance = look.into();
                vec![g]
            },
            false,
            true,
            LeftOut { unpainted: true, ..none },
        ),
        (
            "an empty hidden group",
            |d| {
                let mut empty = group(d, vec![], false);
                empty.visible = false;
                vec![on(d), empty]
            },
            false,
            false,
            none,
        ),
        ("a path without paint", |d| vec![bare(d, rect(10.0, 10.0, 20.0, 20.0))], false, true, LeftOut { unpainted: true, ..none }),
        ("a point without paint", |d| vec![on(d), bare(d, line((10.0, 10.0), (10.0, 10.0)))], false, false, none),
        (
            "a path that only moves between two points",
            |d| {
                let mut bp = BezPath::new();
                bp.move_to((10.0, 10.0));
                bp.move_to((20.0, 20.0));
                vec![bare(d, PathData::from_bezpath(&bp))]
            },
            false,
            true,
            none,
        ),
        (
            "a clipping path without paint",
            |d| {
                let members = vec![bare(d, rect(0.0, 0.0, 30.0, 30.0)), on(d), off(d)];
                vec![group(d, members, true)]
            },
            false,
            false,
            none,
        ),
    ];
    for (what, nodes, two, empty, left_out) in cases {
        let mut d = doc_with(nodes);
        if two {
            let board = vectorcraft_doc::Artboard { id: 2, rect: second, ..d.artboards[0].clone() };
            d.artboards.push(board);
        }
        let out = plot(&d, &opts(&d));
        assert_eq!((out.empty, out.left_out), (empty, left_out), "{what}: {}", text(&out));
    }
}

/// A clipped layer or group counts as one object. The mask's bounds determine whether it is off the artboard.
#[test]
fn art_under_the_clipping_mask_of_a_layer_is_left_out_as_one_object() {
    fn clipped(d: &mut Document, layer: bool, mask: Node, art: Node) -> Node {
        let mut holder = if layer { Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(1)) } else { Node::group(d.alloc_id(), vec![]) };
        holder.children_mut().unwrap().extend([Arc::new(mask), Arc::new(art)]);
        holder.set_clips(true);
        holder
    }

    #[derive(Debug)]
    enum Mask {
        Bare,
        GroupedStroke,
        Stroked,
    }
    #[derive(Debug)]
    enum Layout {
        BesidePlot,
        OnSecondBesidePlot,
        OnlyOnSecond,
        UnderOnBoardMask,
    }
    use Layout::{BesidePlot, OnSecondBesidePlot, OnlyOnSecond, UnderOnBoardMask};
    use Mask::{Bare, GroupedStroke, Stroked};

    let none = LeftOut::default();
    let off = LeftOut { off: true, ..none };
    let unpainted = LeftOut { unpainted: true, ..none };
    // Each row gives the mask's left edge, its paint, whether the clipped art is painted, the layout,
    // whether the plot is empty, and what it leaves out. The clipped art is off the first artboard.
    let cases = [
        (300.0, Bare, true, BesidePlot, false, off),
        (300.0, Bare, true, OnSecondBesidePlot, false, none),
        (300.0, Bare, true, OnlyOnSecond, true, off),
        (300.0, Bare, true, UnderOnBoardMask, true, none),
        (300.0, Bare, false, BesidePlot, false, unpainted),
        (300.0, GroupedStroke, true, BesidePlot, false, off),
        (300.0, GroupedStroke, false, BesidePlot, false, unpainted),
        (300.0, Stroked, false, BesidePlot, false, LeftOut { unpainted: true, ..off }),
        (100.0, Bare, true, BesidePlot, false, none),
    ];
    for (left, mask, painted, layout, empty, left_out) in cases {
        for layer in [true, false] {
            let mut d = doc_with(|d| {
                let area = rect(left, 0.0, 400.0, 100.0);
                let clip = match mask {
                    Bare => Node::path(d.alloc_id(), area, Appearance::default()),
                    GroupedStroke => {
                        let member = Arc::new(stroked(d, area, Color::BLACK));
                        Node::group(d.alloc_id(), vec![member])
                    }
                    Stroked => stroked(d, area, Color::BLACK),
                };
                let stroke = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
                let art = Node::path(d.alloc_id(), rect(310.0, 10.0, 360.0, 40.0), Appearance::basic(Paint::None, stroke, 1.0));
                let holder = clipped(d, layer, clip, art);
                let on_board = rect(10.0, 10.0, 60.0, 40.0);
                match layout {
                    BesidePlot | OnSecondBesidePlot => vec![stroked(d, on_board, Color::BLACK), holder],
                    OnlyOnSecond => vec![holder],
                    UnderOnBoardMask => {
                        let outer = Node::path(d.alloc_id(), on_board, Appearance::default());
                        vec![clipped(d, true, outer, holder)]
                    }
                }
            });
            if matches!(layout, OnSecondBesidePlot | OnlyOnSecond) {
                let board = vectorcraft_doc::Artboard { id: 2, rect: Rect::new(280.0, 0.0, 480.0, 100.0), ..d.artboards[0].clone() };
                d.artboards.push(board);
            }
            let out = plot(&d, &opts(&d));
            assert_eq!(
                (out.empty, out.left_out),
                (empty, left_out),
                "mask {mask:?} from {left}, painted {painted}, layout {layout:?}, layer {layer}"
            );
        }
    }
}

/// Blur on an unpainted clipping mask leaves the art under it unpainted.
#[test]
fn blur_on_an_unpainted_clipping_mask_does_not_count_as_off_the_artboard() {
    for layer in [true, false] {
        let d = doc_with(|d| {
            let unpainted = || Appearance::basic(Paint::None, Paint::None, 1.0);
            let mut clip = Node::path(d.alloc_id(), rect(300.0, 0.0, 400.0, 100.0), unpainted());
            clip.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
            let art = Node::path(d.alloc_id(), rect(310.0, 10.0, 360.0, 40.0), unpainted());
            let mut holder = if layer { Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(1)) } else { Node::group(d.alloc_id(), vec![]) };
            holder.children_mut().unwrap().extend([Arc::new(clip), Arc::new(art)]);
            holder.set_clips(true);
            vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK), holder]
        });
        let out = plot(&d, &opts(&d));
        assert_eq!((out.empty, out.left_out), (false, LeftOut { unpainted: true, ..LeftOut::default() }), "layer: {layer}");
    }
}

/// A live object off the artboard is left out only when the objects it is made from would plot. The
/// boundary of a Repeater draws nothing, and the steps of a blend can draw where its keys do not.
#[test]
fn a_live_object_off_the_artboard_is_left_out_when_its_art_would_plot() {
    fn key(d: &mut Document, x: f64, stroke: Paint) -> Node {
        Node::path(d.alloc_id(), rect(x, 10.0, x + 30.0, 40.0), Appearance::basic(Paint::None, stroke, 1.0))
    }
    fn live(d: &mut Document, kind: NodeKind) -> Node {
        Node::new(d.alloc_id(), kind)
    }
    fn arcs(keys: Vec<Node>) -> Vec<Arc<Node>> {
        keys.into_iter().map(Arc::new).collect()
    }
    let left_out = |make: &dyn Fn(&mut Document) -> Node| {
        let d = doc_with(|d| vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK), make(d)]);
        let out = plot(&d, &opts(&d));
        (out.empty, out.left_out)
    };
    let off = |off: bool| (false, LeftOut { off, ..LeftOut::default() });

    type Make = fn(&mut Document, Vec<Node>) -> Node;
    let kinds: [(&str, Make); _] = [
        ("a blend", |d, keys| blend_of(d, keys, 2)),
        ("an envelope", envelope),
        ("an envelope in a blend", |d, keys| {
            let (first, second) = (envelope(d, keys), key(d, 420.0, Paint::None));
            blend_of(d, vec![first, second], 2)
        }),
        ("a grid repeat", |d, keys| live(d, NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(arcs(keys), 5.0, 5.0)))),
        ("a Repeater in a painted boundary", |d, keys| {
            let boundary = stroked(d, rect(300.0, 0.0, 400.0, 100.0), Color::BLACK);
            live(d, NodeKind::Repeat(vectorcraft_doc::RepeatSpec::repeater(arcs(keys), Arc::new(boundary))))
        }),
        ("intertwined objects", |d, keys| live(d, NodeKind::Intertwine { children: arcs(keys) })),
    ];
    for (what, make) in kinds {
        for painted in [true, false] {
            let stroke = || if painted { Paint::solid(Color::BLACK) } else { Paint::None };
            let found = left_out(&|d| {
                let keys = vec![key(d, 300.0, stroke()), key(d, 340.0, stroke())];
                make(d, keys)
            });
            assert_eq!(found, off(painted), "{what}, painted: {painted}");
        }
    }

    // Neither key plots, but the steps have half the opacity of one and half the stroke of the other.
    let faded = |d: &mut Document, x: f64| {
        let (mut clear, thin) = (key(d, x, Paint::solid(Color::BLACK)), rect(x + 40.0, 10.0, x + 70.0, 40.0));
        clear.opacity = 0.0;
        let thin = Node::path(d.alloc_id(), thin, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0));
        blend_of(d, vec![clear, thin], 1)
    };
    let on_board = doc_with(|d| vec![faded(d, 10.0)]);
    assert!(!plot(&on_board, &opts(&on_board)).empty, "a step between keys that draw nothing");
    assert_eq!(left_out(&|d| faded(d, 300.0)), off(true), "a blend whose steps alone draw");

    // The copies of a Repeater can take a color from what is behind them in place of a clear paint.
    for sampled in [true, false] {
        let found = left_out(&|d| {
            let clear = key(d, 340.0, Paint::Gradient(Box::new(clear_gradient())));
            let boundary = stroked(d, rect(300.0, 0.0, 400.0, 100.0), Color::BLACK);
            let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(clear)], Arc::new(boundary));
            let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            if sampled {
                grid.backdrop.colorizer = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
            }
            live(d, NodeKind::Repeat(spec))
        });
        assert_eq!(found, off(sampled), "a Repeater of a clear path, sampled: {sampled}");
    }
}

/// A frame of blank intertwined type counts as off the artboard only if its stroke would plot.
#[test]
fn a_painted_frame_of_blank_intertwined_type_counts_as_off_the_artboard() {
    let cases = [
        ("visible stroke", Paint::solid(Color::BLACK), 1.0, true),
        ("zero-width stroke", Paint::solid(Color::BLACK), 0.0, false),
        ("clear gradient", Paint::Gradient(Box::new(clear_gradient())), 1.0, false),
    ];
    for (what, paint, width, off) in cases {
        let d = doc_with(|d| {
            let mut area = TextObject::point(Point::ZERO, "", CharStyle::default());
            area.kind = vectorcraft_doc::TextKind::Area { frame: rect(300.0, 10.0, 360.0, 40.0) };
            area.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, paint, width)));
            let framed = Node::new(d.alloc_id(), NodeKind::Text(Box::new(area)));
            let intertwined = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(framed)] });
            vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK), intertwined]
        });
        let out = plot(&d, &opts(&d));
        assert_eq!((out.empty, out.left_out), (false, LeftOut { off, ..LeftOut::default() }), "{what}");
    }
}

/// A Template Repeater counts as off the artboard only if an area names its painted source.
#[test]
fn a_template_repeater_counts_only_sources_named_by_its_areas() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    for (name, off) in [("Tile", true), ("Unused", false)] {
        let d = doc_with(|d| {
            let mut source = stroked(d, rect(310.0, 10.0, 340.0, 40.0), Color::BLACK);
            source.name = Some(name.into());
            let boundary = stroked(d, rect(300.0, 0.0, 400.0, 100.0), Color::BLACK);
            let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.geometry = RepeaterGeometry::Template;
            let area = TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) };
            grid.template = Some(Box::new(RepeaterTemplate::new(vec![area]).unwrap()));
            let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
            vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK), repeat]
        });
        let out = plot(&d, &opts(&d));
        assert_eq!((out.empty, out.left_out), (false, LeftOut { off, ..LeftOut::default() }), "source: {name}");
    }
}

/// The search for art that is left out copies symbol art only within its limit. An instance past the limit
/// counts as drawing nothing. The objects of a symbol's art are counted once.
#[test]
fn the_search_for_left_out_art_copies_symbol_art_within_a_limit() {
    let bare = Node::path(NodeId(900), rect(10.0, 10.0, 60.0, 40.0), Appearance::basic(Paint::None, Paint::None, 1.0));
    let d = symbol_doc(bare, |n| {
        let stroke = Some(Paint::solid(Color::BLACK));
        n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { stroke, ..Default::default() });
    });
    let instance = &d.layers[0].children().unwrap()[0];
    let copies = left_out::SeenSymbols::new(1);
    let draws = || left_out::draws(&d, &Default::default(), instance, 0, &copies);
    assert!(draws(), "the instance paints the path of its symbol");
    assert_eq!(copies.left.get(), 0);
    assert!(!draws(), "nothing more is copied");

    copies.left.set(1);
    let counted = copies.sizes.borrow_mut().insert(d.symbols[0].name.clone(), 2);
    assert_eq!(counted, Some(1), "the first look counted the symbol's art");
    assert!(!draws(), "the count of the symbol's art is kept");
    assert_eq!(copies.left.get(), 1, "art that is too large takes nothing");
}

/// A symbol whose art was cut off by the nesting limit is looked at again where fewer symbols are around
/// it. A symbol that holds itself draws nothing.
#[test]
fn the_search_for_left_out_art_looks_again_at_a_symbol_nested_less_deep() {
    let instance = |id: u64, symbol: String| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
    let drawn = Node::path(NodeId(900), rect(10.0, 10.0, 60.0, 40.0), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let mut d = doc_with(|_| vec![]);
    let mut add = |name: String, art: Node| d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name, art: Arc::new(art) });
    add("s0".into(), drawn);
    for i in 1..=8 {
        add(format!("s{i}"), instance(900 + i, format!("s{}", i - 1)));
    }
    add("itself".into(), Node::group(NodeId(920), vec![Arc::new(instance(921, "itself".into()))]));

    // `s8` puts eight symbols around the instance of `s0`, and `s1` puts one around it.
    for (symbols, expected) in [(&["s8"][..], false), (&["s1"], true), (&["s8", "s1"], true), (&["s1", "s8"], true), (&["itself"], false)] {
        let members = symbols.iter().zip(930..).map(|(s, id)| Arc::new(instance(id, s.to_string()))).collect();
        let group = Node::group(NodeId(929), members);
        let seen = left_out::SeenSymbols::new(0);
        assert_eq!(left_out::draws(&d, &Default::default(), &group, 0, &seen), expected, "{symbols:?}");
    }

    // One search keeps what it found for the objects after it.
    let seen = left_out::SeenSymbols::new(0);
    for (symbol, expected) in [("s8", false), ("s1", true), ("s8", false), ("s1", true)] {
        let n = instance(930, symbol.to_string());
        assert_eq!(left_out::draws(&d, &Default::default(), &n, 0, &seen), expected, "{symbol} after others");
    }
}

/// The search for art that is left out looks at the art of a symbol once for all plain instances of it,
/// whether it draws or not: symbols that trade their art after the first look keep what it found.
#[test]
fn the_search_for_left_out_art_looks_once_at_a_symbol_of_many_instances() {
    let path = |stroke: Paint| Arc::new(Node::path(NodeId(900), rect(10.0, 10.0, 60.0, 40.0), Appearance::basic(Paint::None, stroke, 1.0)));
    let (drawn, bare) = (path(Paint::solid(Color::BLACK)), path(Paint::None));
    let instance = |symbol: &str| Node::new(NodeId(930), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let with_art = |first: &Arc<Node>, second: &Arc<Node>| {
        let mut d = doc_with(|_| vec![]);
        for (name, art) in [("first", first), ("second", second)] {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::clone(art) });
        }
        d
    };
    let found =
        |d: &Document, seen: &left_out::SeenSymbols| ["first", "second"].map(|s| left_out::draws(d, &Default::default(), &instance(s), 0, seen));
    let (before, after) = (with_art(&drawn, &bare), with_art(&bare, &drawn));
    let seen = left_out::SeenSymbols::new(0);
    assert_eq!(found(&before, &seen), [true, false]);
    assert_eq!(found(&after, &seen), [true, false], "the art is not looked at again");
    assert_eq!(found(&after, &left_out::SeenSymbols::new(0)), [false, true], "another search looks at it");
}

/// A symbol that holds an instance with changes of its own is looked at again when more is left to copy
/// than at the look that left that instance out, and not when as much is left.
#[test]
fn the_search_for_left_out_art_looks_again_when_more_is_left_to_copy() {
    let bare = Node::path(NodeId(900), rect(10.0, 10.0, 60.0, 40.0), Appearance::basic(Paint::None, Paint::None, 1.0));
    let mut d = symbol_doc(bare, |n| {
        let stroke = Some(Paint::solid(Color::BLACK));
        n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { stroke, ..Default::default() });
    });
    let changed = Arc::clone(&d.layers[0].children().unwrap()[0]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "outer".into(), art: changed });
    let outer = Node::new(NodeId(930), NodeKind::SymbolInstance { symbol: "outer".into(), xf: Affine::IDENTITY });
    let seen = left_out::SeenSymbols::new(0);
    let draws = || left_out::draws(&d, &Default::default(), &outer, 0, &seen);
    assert_eq!([draws(), draws()], [false, false], "nothing is left to copy");
    seen.left.set(1);
    assert!(draws(), "the changed instance paints the path of its symbol");
    assert_eq!(seen.left.get(), 0);
    assert!(draws(), "what the look found is kept");
}

/// An instance that is too large for what is left to copy takes nothing of it, so a symbol that drew nothing
/// with more left can draw with less.
#[test]
fn the_search_for_left_out_art_looks_again_when_less_is_left_to_copy() {
    let bare = |id: u64| Node::path(NodeId(id), rect(10.0, 10.0, 60.0, 40.0), Appearance::basic(Paint::None, Paint::None, 1.0));
    let changed = |id: u64, symbol: &str, change: vectorcraft_doc::SymbolOverride| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        n.extras_mut().symbol_overrides.push(change);
        Arc::new(n)
    };
    let mut d = doc_with(|_| vec![]);
    let mut add = |name: &str, art: Node| d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
    add("large", Node::group(NodeId(900), (901..905).map(|id| Arc::new(bare(id))).collect()));
    add("small", bare(910));
    let faded = vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() };
    let painted = vectorcraft_doc::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() };
    add("both", Node::group(NodeId(920), vec![changed(921, "large", faded), changed(922, "small", painted)]));
    let both = Node::new(NodeId(930), NodeKind::SymbolInstance { symbol: "both".into(), xf: Affine::IDENTITY });
    let large = d.symbols[0].art.count_with_masks();
    let seen = left_out::SeenSymbols::new(large);
    let draws = || left_out::draws(&d, &Default::default(), &both, 0, &seen);
    assert!(!draws(), "the large instance takes all that is left");
    assert_eq!(seen.left.get(), 0);
    seen.left.set(large - 1);
    assert!(draws(), "the small instance is copied");
    assert_eq!(seen.left.get(), large - 2);
}

/// Symbols that hold each other in a circle draw what one of them paints, in whatever order they are looked
/// at: what the look at one finds of those in it, while it counts as drawing nothing in its own art, does
/// not stay.
#[test]
fn the_search_for_left_out_art_finds_what_symbols_in_a_circle_draw() {
    let instance = |id: u64, symbol: &str| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }));
    for painted in [true, false] {
        let mut d = doc_with(|_| vec![]);
        let stroke = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
        let path = Node::path(NodeId(900), rect(10.0, 10.0, 60.0, 40.0), Appearance::basic(Paint::None, stroke, 1.0));
        let mut add = |name: &str, members: Vec<Arc<Node>>| {
            let art = Arc::new(Node::group(NodeId(910), members));
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art });
        };
        add("painted", vec![instance(920, "back"), instance(921, "through"), Arc::new(path)]);
        add("back", vec![instance(922, "painted")]);
        add("through", vec![instance(923, "back")]);
        for order in [["painted", "back", "through"], ["through", "back", "painted"], ["back", "painted", "through"]] {
            let seen = left_out::SeenSymbols::new(0);
            let found = order.map(|symbol| left_out::draws(&d, &Default::default(), &instance(930, symbol), 0, &seen));
            assert_eq!(found, [painted; 3], "{order:?}");
        }
    }
}

/// Art with only a blur draws no lines, so it does not count as off the artboard. Its paths have no paint.
#[test]
fn a_blur_without_paint_does_not_count_as_off_the_artboard() {
    let blur = || vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true };
    let holders: [(&str, Holder); _] = [("path", |_, n| n), ("group", in_group), ("symbol", in_symbol)];
    for (what, holder) in holders {
        for painted in [true, false] {
            for blurs_path in [true, false] {
                let d = doc_with(|d| {
                    let stroke = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
                    let mut path = Node::path(d.alloc_id(), rect(300.0, 10.0, 360.0, 40.0), Appearance::basic(Paint::None, stroke, 1.0));
                    if blurs_path {
                        path.appearance.effects.push(blur());
                    }
                    let mut held = holder(d, path);
                    if !blurs_path {
                        held.appearance.effects.push(blur());
                    }
                    vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK), held]
                });
                let out = plot(&d, &opts(&d));
                // The art of a symbol is not looked at for paths without paint.
                let want = LeftOut { off: painted, unpainted: !painted && what != "symbol", hidden: false };
                assert_eq!((out.empty, out.left_out), (false, want), "{what}, painted: {painted}, blur on the path: {blurs_path}");
            }
        }
    }
}

/// An instance whose art its box does not measure counts as off the artboards by the art that would plot: a
/// path without paint on an artboard does not count for it, and a painted one does.
#[test]
fn a_path_without_paint_on_an_artboard_does_not_keep_an_instance_on_it() {
    for (painted, off) in [(false, true), (true, false)] {
        let mut d = doc_with(|d| {
            let stroke = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
            let on_second = Node::path(d.alloc_id(), rect(300.0, 10.0, 360.0, 40.0), Appearance::basic(Paint::None, stroke, 1.0));
            let mut beyond = stroked(d, rect(600.0, 10.0, 660.0, 40.0), Color::BLACK);
            let params = serde_json::json!({ "moveV": 5.0 });
            beyond.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            let art = Node::group(d.alloc_id(), vec![Arc::new(on_second), Arc::new(beyond)]);
            vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK), in_symbol(d, art)]
        });
        let second = vectorcraft_doc::Artboard { id: 2, rect: Rect::new(280.0, 0.0, 480.0, 100.0), ..d.artboards[0].clone() };
        d.artboards.push(second);
        let out = plot(&d, &opts(&d));
        assert_eq!((out.empty, out.left_out), (false, LeftOut { off, ..LeftOut::default() }), "painted: {painted}");
    }
}

/// What moves the line of [`placed_past_box`] out of the box of its file.
#[derive(Clone, Copy, PartialEq)]
enum Moved {
    /// Nothing: it is drawn there.
    Drawn,
    /// A Transform effect on it.
    Effect,
    /// A Transform effect on it in a symbol of the file.
    SymbolEffect,
}

/// A file placed with its 10 pt box at `x`, 40, with a line from 60 to 90 pt right of the left side of the
/// box, at half its height.
fn placed_past_box(d: &mut Document, key: &str, x: f64, moved: Moved) -> Node {
    let mut file = Document::new(10.0, 10.0);
    let from = if moved == Moved::Drawn { 60.0 } else { 0.0 };
    let mut art = stroked(&mut file, line((from, 5.0), (from + 30.0, 5.0)), Color::BLACK);
    if moved != Moved::Drawn {
        let params = serde_json::json!({"moveH": 60.0});
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    }
    if moved == Moved::SymbolEffect {
        file.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "moved".into(), art: Arc::new(art) });
        art = Node::new(file.alloc_id(), NodeKind::SymbolInstance { symbol: "moved".into(), xf: Affine::IDENTITY });
    }
    place_in_box(d, key, x, file, vec![art])
}

/// `file`, which draws `art`, placed with its 10 pt box at `x`, 40.
fn place_in_box(d: &mut Document, key: &str, x: f64, file: Document, art: Vec<Node>) -> Node {
    let p = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/past.vectorcraft"),
        key: format!("hpgl-past-{key}"),
        bounding: true,
        page_box: Default::default(),
        width: 10.0,
        height: 10.0,
        xf: Affine::translate((x, 40.0)),
        placement: Default::default(),
    };
    let art = Node::group(NodeId(0), art.into_iter().map(Arc::new).collect());
    let blob = vectorcraft_doc::ImageBlob::new("application/json", vec![]);
    vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 10.0, 10.0)));
    d.images.insert(p.key.clone(), blob);
    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))
}

/// A file placed with its 10 pt box at `x`, 40, with `count` lines from 60 to 90 pt right of the left side of
/// the box.
fn placed_lines(d: &mut Document, key: &str, x: f64, count: usize) -> Node {
    let mut file = Document::new(10.0, 10.0);
    let art = (0..count).map(|_| stroked(&mut file, line((60.0, 5.0), (90.0, 5.0)), Color::BLACK)).collect();
    place_in_box(d, key, x, file, art)
}

/// Puts an object into another one.
type Holder = fn(&mut Document, Node) -> Node;

fn in_group(d: &mut Document, n: Node) -> Node {
    Node::group(d.alloc_id(), vec![Arc::new(n)])
}

fn in_symbol(d: &mut Document, n: Node) -> Node {
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "holder".into(), art: Arc::new(n) });
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "holder".into(), xf: Affine::IDENTITY })
}

/// A file that shows placed file `n` at its origin, placed where `n` was.
fn in_file(d: &mut Document, n: Node) -> Node {
    let NodeKind::PlacedDocument(p) = &n.kind else { panic!("a placed document") };
    let (at, blob) = (p.xf.translation(), d.images[&p.key].clone());
    // Mounting the outer file reads the inner one again, under this name.
    let outer = format!("around {}", p.key);
    let mounted = vectorcraft_doc::PlacedDocument { key: format!("placed:hpgl-past-{outer}/{}", p.key), ..(**p).clone() };
    let read = p.art_read(Some(d)).0.expect("the inner file");
    let art = (Document::clone(&read.doc), Node::clone(&read.art), read.frame);
    vectorcraft_doc::placed_document::prime(&mounted, blob.bytes.clone(), art);
    let mut file = Document::new(10.0, 10.0);
    file.images.insert(p.key.clone(), blob);
    let inner = vectorcraft_doc::PlacedDocument { xf: Affine::IDENTITY, ..(**p).clone() };
    let inner = Node::new(file.alloc_id(), NodeKind::PlacedDocument(Box::new(inner)));
    place_in_box(d, &outer, at.x, file, vec![inner])
}

fn in_intertwine(d: &mut Document, n: Node) -> Node {
    Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(n)] })
}

/// What can hold a placed file with too many objects.
const HOLDERS: [(&str, Holder); 4] = [("direct", |_, n| n), ("group", in_group), ("symbol", in_symbol), ("intertwine", in_intertwine)];

/// A placed file with too many objects gives a warning, with its box off the plot or on it, and leaves
/// the objects that live art and placed files may make to the other files.
#[test]
fn a_placed_file_with_too_many_objects_leaves_the_others_in_the_plot() {
    let alone = doc_with(|d| vec![placed_lines(d, "on by itself", -35.0, 600)]);
    let want = plot(&alone, &opts(&alone));
    for (holder_name, holder) in HOLDERS {
        for x in [-35.0, 20.0] {
            let case = format!("{holder_name}, box at {x}");
            let d = doc_with(|d| {
                let large = placed_lines(d, "too many", x, 1_100);
                let large = holder(d, large);
                vec![placed_lines(d, "first off", -535.0, 600), large, placed_lines(d, "second off", -535.0, 600), placed_lines(d, "on", -35.0, 600)]
            });
            let out = plot(&d, &opts(&d));
            let warned = |out: &HpglOutput| [LIVE_LEFT_OUT, FILES_LEFT_OUT].map(|limit| out.warnings.iter().any(|w| w == limit));
            assert_eq!([warned(&out), warned(&want)], [[false, true], [false, false]], "{case}");
            assert_eq!(text(&out).matches("PD").count(), 600, "{case}");
            assert_eq!(out.bytes, want.bytes, "{case}");
        }
    }
}

/// A placed file whose art is a clip group around a file with too many objects still plots the stroke of
/// the clipping path.
#[test]
fn a_stroked_clipping_path_around_a_placed_file_with_too_many_objects_is_plotted() {
    let d = doc_with(|d| {
        let mut file = Document::new(10.0, 10.0);
        let large = placed_lines(&mut file, "too many", 20.0, 1_100);
        // Mounting the outer file reads the inner one again, under this name.
        let NodeKind::PlacedDocument(p) = &large.kind else { panic!("a placed document") };
        let mounted = vectorcraft_doc::PlacedDocument { key: format!("placed:hpgl-past-frame/{}", p.key), ..(**p).clone() };
        let read = p.art_read(Some(&file)).0.expect("the inner file");
        let art = (Document::clone(&read.doc), Node::clone(&read.art), read.frame);
        vectorcraft_doc::placed_document::prime(&mounted, file.images[&p.key].bytes.clone(), art);
        let clip = stroked(&mut file, rect(60.0, 5.0, 90.0, 25.0), Color::BLACK);
        let mut group = Node::group(file.alloc_id(), vec![Arc::new(clip), Arc::new(large)]);
        group.set_clips(true);
        vec![place_in_box(d, "frame", -35.0, file, vec![group])]
    });
    let out = plot(&d, &opts(&d));
    assert!(!out.empty, "{}", text(&out));
    assert!(out.warnings.iter().any(|w| w == FILES_LEFT_OUT), "{:?}", out.warnings);
}

/// The Crop Marks of a group that holds only a file with too many objects are plotted, and the file is not.
#[test]
fn the_crop_marks_around_a_placed_file_with_too_many_objects_are_plotted() {
    let d = doc_with(|d| {
        let mut file = Document::new(10.0, 10.0);
        let large = placed_lines(&mut file, "too many marked", 20.0, 1_100);
        // Mounting the outer file reads the inner one again, under this name.
        let NodeKind::PlacedDocument(p) = &large.kind else { panic!("a placed document") };
        let mounted = vectorcraft_doc::PlacedDocument { key: format!("placed:hpgl-past-marked frame/{}", p.key), ..(**p).clone() };
        let read = p.art_read(Some(&file)).0.expect("the inner file");
        let art = (Document::clone(&read.doc), Node::clone(&read.art), read.frame);
        vectorcraft_doc::placed_document::prime(&mounted, file.images[&p.key].bytes.clone(), art);
        let mut group = Node::group(file.alloc_id(), vec![Arc::new(large)]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "cropMarks".into(), params: serde_json::json!({}), visible: true });
        vec![place_in_box(d, "marked frame", 20.0, file, vec![group])]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == FILES_LEFT_OUT), "{:?}", out.warnings);
    let lines = polylines_of(&text(&out));
    assert!((1..=8).contains(&lines.len()), "the marks at the corners and not the 1,100 lines: {lines:?}");
}

/// The warning about a placed file with too many objects goes by the art that each instance of a symbol
/// shows: an instance that shows the file gives it, whatever the symbol and another instance do.
#[test]
fn an_instance_that_shows_a_placed_file_with_too_many_objects_gives_a_warning() {
    for clear in [true, false] {
        // The opacity that each instance gives the file, and whether one of them shows it.
        for (given, shown) in [(vec![None], !clear), (vec![Some(0.0)], false), (vec![Some(1.0)], true), (vec![Some(0.0), Some(1.0)], true)] {
            let d = doc_with(|d| {
                let mut large = placed_lines(d, "off, in an instance", -535.0, 1_100);
                if clear {
                    large.opacity = 0.0;
                }
                let held = in_group(d, large);
                let instance = in_symbol(d, held);
                let of_opacity = |d: &mut Document, opacity: &Option<f32>| {
                    let mut n = Node::new(d.alloc_id(), instance.kind.clone());
                    if opacity.is_some() {
                        let change = vectorcraft_doc::SymbolOverride { path: vec![0], opacity: *opacity, ..Default::default() };
                        n.extras_mut().symbol_overrides.push(change);
                    }
                    n
                };
                given.iter().map(|opacity| of_opacity(d, opacity)).collect()
            });
            let out = plot(&d, &opts(&d));
            assert_eq!(out.warnings.iter().any(|w| w == FILES_LEFT_OUT), shown, "clear: {clear}, {given:?}: {:?}", out.warnings);
        }
    }
}

/// An instance whose symbol has more objects than may be copied leaves the copies to the instances after it,
/// and a symbol with exactly as many is copied.
#[test]
fn a_symbol_too_large_to_copy_does_not_hide_a_later_instance_that_shows_a_large_file() {
    let limit = super::left_out::MAX_INSTANCE_COPIES;
    let unpainted = |d: &mut Document, count: usize| -> Vec<Arc<Node>> {
        let path = |_| Arc::new(Node::path(d.alloc_id(), rect(0.0, 0.0, 5.0, 5.0), Appearance::basic(Paint::None, Paint::None, 1.0)));
        (0..count).map(path).collect()
    };
    // An instance of a new symbol with `art`, which shows the first member of it.
    let instance = |d: &mut Document, name: &str, art: Vec<Arc<Node>>| {
        let art = Node::group(d.alloc_id(), art);
        let size = art.count_with_masks();
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let change = vectorcraft_doc::SymbolOverride { path: vec![0], opacity: Some(1.0), ..Default::default() };
        n.extras_mut().symbol_overrides.push(change);
        (n, size)
    };
    for (before, beside, shown) in [(limit, 0, true), (0, limit - 2, true), (0, limit - 1, false)] {
        let d = doc_with(|d| {
            let art = unpainted(d, before);
            let (first, first_size) = instance(d, "first", art);
            let mut file = placed_lines(d, "off, after a large symbol", -535.0, 1_100);
            file.opacity = 0.0;
            let mut art = vec![Arc::new(file)];
            art.extend(unpainted(d, beside));
            let (second, second_size) = instance(d, "second", art);
            assert_eq!((first_size, second_size), (before + 1, beside + 2), "each group and its members");
            if before > 0 { vec![first, second] } else { vec![second] }
        });
        let out = plot(&d, &opts(&d));
        assert_eq!(out.warnings.iter().any(|w| w == FILES_LEFT_OUT), shown, "{before} before, {beside} beside: {:?}", out.warnings);
    }
}

/// A placed file with too many objects gives no warning where no plot would show it: hidden or at 0%
/// opacity in a visible group, in a symbol without an instance, or in one with only a hidden instance.
#[test]
fn a_placed_file_with_too_many_objects_that_is_not_shown_gives_no_warning() {
    let visible = |d: &mut Document| stroked(d, line((10.0, 20.0), (50.0, 20.0)), Color::BLACK);
    let alone = doc_with(|d| vec![visible(d)]);
    let want = plot(&alone, &opts(&alone));
    let cases: [(&str, Holder); 4] = [
        ("hidden in a group", |d, mut n| {
            n.visible = false;
            in_group(d, n)
        }),
        ("clear in a group", |d, mut n| {
            n.opacity = 0.0;
            in_group(d, n)
        }),
        ("symbol without an instance", |d, n| {
            in_symbol(d, n);
            Node::group(d.alloc_id(), vec![])
        }),
        ("hidden instance", |d, n| {
            let mut n = in_symbol(d, n);
            n.visible = false;
            in_group(d, n)
        }),
    ];
    for (case, holder) in cases {
        let d = doc_with(|d| {
            let large = placed_lines(d, "not shown", 20.0, 1_100);
            vec![holder(d, large), visible(d)]
        });
        let out = plot(&d, &opts(&d));
        assert_eq!((&out.bytes, &out.warnings), (&want.bytes, &want.warnings), "{case}");
    }
}

/// A placed file with too many objects does not count as art off the artboard, alone or beside art that is
/// plotted. One that would be plotted there counts.
#[test]
fn a_placed_file_with_too_many_objects_is_not_reported_as_off_the_artboard() {
    for (holder_name, holder) in HOLDERS {
        for (key, count, off) in [("off, too many", 1_100, false), ("off, few", 2, true)] {
            for beside in [false, true] {
                let case = format!("{holder_name}, {key}, beside plotted art: {beside}");
                let d = doc_with(|d| {
                    let file = placed_lines(d, key, -535.0, count);
                    let mut nodes = vec![holder(d, file)];
                    if beside {
                        nodes.push(stroked(d, line((10.0, 20.0), (50.0, 20.0)), Color::BLACK));
                    }
                    nodes
                });
                let out = plot(&d, &opts(&d));
                assert_eq!((out.empty, out.left_out), (!beside, LeftOut { off, ..LeftOut::default() }), "{case}");
                assert_eq!(out.warnings.iter().any(|w| w == FILES_LEFT_OUT), !off, "{case}");
            }
        }
    }
}

/// A placed file with too many objects, on the region asked for but past the plotter's range, is reported
/// as not plotted and not as cut off by that range.
#[test]
fn a_placed_file_with_too_many_objects_past_the_plotter_range_is_not_cut_off() {
    let d = doc_with(|d| vec![stroked(d, line((10.0, 20.0), (50.0, 20.0)), Color::BLACK), placed_lines(d, "past range", 650_000.0, 1_100)]);
    let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 700_000.0, 100.0), ..HpglOptions::default() });
    assert_eq!((out.empty, out.warnings), (false, vec![FILES_LEFT_OUT.to_string()]));
}

/// A placed file whose art lies past its box on both sides of the artboard, but not on it, counts as art
/// off the artboard beside art that is plotted, also in a group and where the file is placed in another one.
#[test]
fn a_placed_file_with_its_box_and_art_on_two_sides_of_the_artboard_is_left_out() {
    let holders: [(&str, Holder); _] = [("alone", |_, n| n), ("group", in_group), ("another file", in_file)];
    for (what, holder) in holders {
        let mut d = doc_with(|d| {
            let placed = placed_past_box(d, &format!("sides {what}"), -35.0, Moved::Drawn);
            vec![stroked(d, line((2.0, 5.0), (8.0, 5.0)), Color::BLACK), holder(d, placed)]
        });
        // The line starts at 25, and the box round what its stroke can paint starts 5 pt before that.
        d.artboards[0].rect = Rect::new(0.0, 0.0, 15.0, 100.0);
        let out = plot(&d, &opts(&d));
        assert_eq!((out.empty, out.left_out.off), (false, true), "{what}: {}", text(&out));
    }
}

/// A placed file whose art reaches onto the artboard from a box off it is plotted, also inside other
/// objects and where an effect in the file moves its art. One with all its art off the artboard is left
/// out.
#[test]
fn a_placed_file_plots_the_art_it_draws_past_its_box() {
    let alone: Holder = |_, n| n;
    let cases: [(&str, Moved, Holder); 7] = [
        ("alone", Moved::Drawn, alone),
        ("effect", Moved::Effect, alone),
        ("symbol effect", Moved::SymbolEffect, alone),
        ("group", Moved::Drawn, in_group),
        ("intertwine", Moved::Effect, in_intertwine),
        ("clip", Moved::Drawn, |d, n| {
            let clip = Node::path(d.alloc_id(), rect(-40.0, 30.0, 100.0, 60.0), Appearance::basic(Paint::None, Paint::None, 1.0));
            let mut g = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(n)]);
            g.set_clips(true);
            g
        }),
        ("symbol", Moved::Drawn, in_symbol),
    ];
    let plain = doc_with(|d| vec![stroked(d, line((25.0, 45.0), (55.0, 45.0)), Color::BLACK)]);
    let want = plot(&plain, &opts(&plain));
    assert!(!want.empty);
    for (what, moved, holder) in cases {
        let of = |x: f64| {
            let d = doc_with(|d| {
                let n = placed_past_box(d, what, x, moved);
                vec![holder(d, n)]
            });
            plot(&d, &opts(&d))
        };
        let out = of(-35.0);
        assert_eq!((text(&out), out.left_out.off), (text(&want), false), "{what}");
        if what != "clip" {
            let out = of(-535.0);
            assert_eq!((out.empty, out.left_out.off), (true, true), "{what}: all of it off the artboard");
        }
    }
}

fn envelope(d: &mut Document, content: Vec<Node>) -> Node {
    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let content = content.into_iter().map(Arc::new).collect();
    let options = vectorcraft_doc::live::EnvelopeOptions::NEW;
    Node::new(d.alloc_id(), NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 100.0, editing: false, options, frame: Default::default() })
}

/// An envelope that distorts appearance bends the outline of each stroke. A plot of it draws the bent
/// path once, open or closed, also where the envelope is in a symbol or in another envelope.
#[test]
fn a_stroke_in_an_envelope_is_its_center_line() {
    fn art(d: &mut Document) -> Node {
        let mut square = stroked(d, rect(60.0, 40.0, 90.0, 70.0), Color::BLACK);
        square.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::BLACK), 4.0).into();
        let open = stroked(d, line((100.0, 40.0), (130.0, 70.0)), Color::BLACK);
        envelope(d, vec![square, open])
    }
    let alone = doc_with(|d| vec![art(d)]);
    let nested = doc_with(|d| {
        let inner = art(d);
        vec![envelope(d, vec![inner])]
    });
    let mut in_symbol = symbol_doc(Node::group(NodeId(900), vec![]), |_| {});
    let content = art(&mut in_symbol);
    in_symbol.symbols[0].art = Arc::new(content);
    for (what, d) in [("alone", alone), ("nested", nested), ("in a symbol", in_symbol)] {
        let ends: Vec<bool> = polylines_of(&text(&plot(&d, &opts(&d)))).iter().map(|l| l.first() == l.last()).collect();
        assert_eq!(ends, [true, false], "{what}: the square closes and the line stays open");
    }
}

/// The points of each pen-down line of the plot `t`, in the order they are drawn. A `PU` without
/// coordinates ends a line too, also when a `PD` without coordinates follows it.
fn polylines_of(t: &str) -> Vec<Vec<(i64, i64)>> {
    let mut lines: Vec<Vec<(i64, i64)>> = vec![];
    let mut lifted = false;
    for i in t.split_terminator(';') {
        let (op, params) = i.split_at(2);
        if !matches!(op, "PU" | "PD") {
            continue;
        }
        if params.is_empty() {
            lifted |= op == "PU";
            continue;
        }
        let after_lift = std::mem::take(&mut lifted);
        let goes_on = op == "PD" && !after_lift;
        let numbers: Vec<i64> = params.split(',').map(|v| v.parse().unwrap()).collect();
        let points = numbers.as_chunks::<2>().0.iter().map(|[x, y]| (*x, *y));
        match lines.last_mut().filter(|_| goes_on) {
            Some(line) => line.extend(points),
            None => lines.push(points.collect()),
        }
    }
    lines
}

/// The lines that tests read from a plot end where the pen is lifted, with or without a move.
#[test]
fn a_lifted_pen_ends_a_line() {
    assert_eq!(polylines_of("IN;PU;SP1;PU0,0;PD1,1;PD2,2;PU;SP0;"), [vec![(0, 0), (1, 1), (2, 2)]]);
    assert_eq!(polylines_of("PU0,0;PD1,1;PU;PD2,2;"), [vec![(0, 0), (1, 1)], vec![(2, 2)]]);
    assert_eq!(polylines_of("PU0,0;PD1,1;PU;PD;PD2,2;"), [vec![(0, 0), (1, 1)], vec![(2, 2)]]);
    assert_eq!(polylines_of("PU0,0;PD;PD1,1;"), [vec![(0, 0), (1, 1)]]);
}

/// The moves of a long path are split over several `PD` instructions of at most 255 bytes, with the pen
/// down throughout, so that a reader with a short buffer takes each one whole.
#[test]
fn a_long_path_takes_short_instructions() {
    let points: Vec<Point> = (0..600).map(|i| Point::new(10.0 + f64::from(i) * 0.25, if i % 2 == 0 { 10.0 } else { 90.0 })).collect();
    let d = doc_with(|d| {
        let mut bp = BezPath::new();
        for (i, p) in points.iter().enumerate() {
            if i == 0 { bp.move_to(*p) } else { bp.line_to(*p) }
        }
        vec![stroked(d, PathData::from_bezpath(&bp), Color::BLACK)]
    });
    let t = text(&plot(&d, &opts(&d)));
    let longest = t.split_inclusive(';').map(str::len).max();
    assert!(longest.is_some_and(|n| n <= 255), "{longest:?}");
    assert!(t.matches("PD").count() > 1, "{t}");
    let drawn: Vec<(i64, i64)> = points.iter().map(|p| to_plu(*p, Point::new(0.0, 100.0))).collect();
    assert_eq!(polylines_of(&t), [drawn]);
}

/// Hidden and template layers, guides of either kind and placed images draw nothing; an image
/// comes back as a warning.
#[test]
fn layers_guides_and_images_that_draw_nothing_are_left_out() {
    let mut d = doc_with(|d| {
        let mut guide = stroked(d, rect(10.0, 10.0, 20.0, 20.0), Color::BLACK);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let ruler = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 50.0, angle: 0.0, artboard: None });
        let image = vectorcraft_doc::ImageObject {
            key: "raster-1".into(),
            width: 4,
            height: 2,
            xf: Affine::translate((10.0, 20.0)) * Affine::scale(5.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        vec![ruler, guide, Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))]
    });
    let hidden = d.add_layer(Some("Notes"));
    let template = d.add_layer(Some("Tracing"));
    for l in [hidden, template] {
        let n = stroked(&mut d, rect(30.0, 10.0, 40.0, 20.0), Color::BLACK);
        d.insert(Some(l), 0, n).unwrap();
    }
    if let Some(n) = d.node_mut(hidden) {
        n.visible = false;
    }
    if let Some(NodeKind::Layer { template, .. }) = d.node_mut(template).map(|n| &mut n.kind) {
        *template = true;
    }
    let out = plot(&d, &opts(&d));
    assert_eq!(text(&out), "IN;PU;SP0;");
    assert_eq!(out.warnings, [IMAGES]);
}

/// A non-printing layer's Crop Marks are left out with the layer, and so is a template layer's.
#[test]
fn the_crop_marks_of_a_layer_left_out_are_left_out() {
    for template in [false, true] {
        let mut d = doc_with(|d| vec![stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK)]);
        let layer = d.layers[0].id;
        if let Some(n) = d.node_mut(layer) {
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "cropMarks".into(), params: serde_json::json!({}), visible: true });
            if let NodeKind::Layer { printable, template: t, .. } = &mut n.kind {
                (*printable, *t) = (template, template);
            }
        }
        assert_eq!(text(&plot(&d, &opts(&d))), "IN;PU;SP0;", "template: {template}");
    }
}

/// A guide's Crop Marks are left out with the guide, in the layers and in a symbol's art.
#[test]
fn the_crop_marks_of_a_guide_are_left_out() {
    let guide = |d: &mut Document| {
        let mut g = stroked(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK);
        g.appearance.effects.push(vectorcraft_doc::Effect { id: "cropMarks".into(), params: serde_json::json!({}), visible: true });
        if let NodeKind::Path { guide, .. } = &mut g.kind {
            *guide = true;
        }
        g
    };
    let d = doc_with(|d| {
        let g = guide(d);
        vec![Node::group(d.alloc_id(), vec![Arc::new(g)])]
    });
    assert_eq!(text(&plot(&d, &opts(&d))), "IN;PU;SP0;");
    let mut d = Document::new(200.0, 100.0);
    let g = guide(&mut d);
    let art = Node::group(d.alloc_id(), vec![Arc::new(g)]);
    let d = symbol_doc(art, |_| {});
    assert_eq!(text(&plot(&d, &opts(&d))), "IN;PU;SP0;");
}

/// Inline graphics in type are left out with a warning.
#[test]
fn inline_graphics_in_type_are_left_out_with_a_warning() {
    let d = doc_with(|d| {
        let style = CharStyle { size: 30.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(10.0, 60.0), "O", style.clone());
        t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("mark"), style));
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == INLINE_GRAPHICS), "{:?}", out.warnings);
}

/// A gradient's pen is the average of its stops' colors.
#[test]
fn a_gradient_takes_the_average_of_its_stops() {
    let mut g = vectorcraft_color::GradientPaint::new(Default::default());
    g.gradient.stops[0].color = Color::rgb8(255, 0, 0);
    g.gradient.stops[1].color = Color::rgb8(0, 0, 255);
    let d =
        doc_with(|d| vec![Node::path(d.alloc_id(), rect(10.0, 10.0, 60.0, 40.0), Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 1.0))]);
    assert_eq!(plot(&d, &opts(&d)).pens, [[128, 0, 128]]);
}

/// A CMYK document draws a solid color, a gradient's stops, the art of a pattern and the points of a
/// gradient mesh in the inks they separate into, and the pens have the colors those show.
#[test]
fn the_pens_of_a_cmyk_document_have_the_colors_its_inks_show() {
    let (gray, blue, red, green) = (Color::gray(0.5), Color::rgb8(0, 0, 255), Color::rgb8(255, 0, 0), Color::rgb8(0, 255, 0));
    let mut g = vectorcraft_color::GradientPaint::new(Default::default());
    // One color, so that the average is that color's.
    g.gradient.stops.iter_mut().for_each(|s| s.color = red);
    let mut d = doc_with(|d| {
        let mesh = vectorcraft_doc::live::GradientMesh::from_surface(2, 2, &|u, v| Point::new(150.0 + u * 30.0, 10.0 + v * 30.0), &|_, _| green);
        let mut with = |x: f64, paint: Paint| Node::path(d.alloc_id(), rect(x, 10.0, x + 30.0, 40.0), Appearance::basic(paint, Paint::None, 1.0));
        let solid = with(10.0, Paint::solid(gray));
        let gradient = with(50.0, Paint::Gradient(Box::new(g)));
        let pattern = with(100.0, vectorcraft_doc::pattern::pattern_paint("tiles"));
        vec![solid, gradient, pattern, Node::new(d.alloc_id(), NodeKind::Mesh(mesh))]
    });
    let art = filled(&mut d, rect(0.0, 0.0, 5.0, 5.0), blue);
    d.patterns.push(vectorcraft_doc::PatternDef::new("tiles", vec![Arc::new(art)]));
    let rgb8 = |c: Color| {
        let [r, g, b, _] = c.to_rgba8(1.0);
        [r, g, b]
    };
    let colors = [gray, red, blue, green];
    assert_eq!(plot(&d, &opts(&d)).pens, colors.map(rgb8));
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    assert_eq!(plot(&d, &opts(&d)).pens, colors.map(|c| rgb8(c.separated())));
}

/// A white to black gradient with both stops at 0% opacity.
fn clear_gradient() -> vectorcraft_color::GradientPaint {
    let mut g = vectorcraft_color::GradientPaint::new(Default::default());
    g.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    g
}

/// An open path that Document Setup leaves unfilled plots as the path itself, and `plots_nothing`
/// counts it as drawn. One that has no fill plots nothing, as with the setting off.
#[test]
fn an_open_path_left_unfilled_plots_and_counts_as_drawn() {
    for (fill, nothing) in [(Paint::solid(Color::BLACK), false), (Paint::None, true)] {
        let mut d = doc_with(|d| {
            let line = craft_geom::SubPath::polyline(&[Point::new(10.0, 10.0), Point::new(50.0, 10.0), Point::new(50.0, 40.0)], false);
            vec![Node::path(d.alloc_id(), PathData::new(vec![line]), Appearance::basic(fill.clone(), Paint::None, 0.0))]
        });
        for on in [false, true] {
            d.setup.dont_fill_open_paths = on;
            assert_eq!(text(&plot(&d, &opts(&d))) == "IN;PU;SP0;", nothing, "{fill:?}, setting: {on}");
            let drawn = d.with_open_fills_hidden();
            let n = &drawn.layers[0].children().unwrap()[0];
            assert_eq!(plots_nothing(&drawn, &Default::default(), n), nothing, "{fill:?}, setting: {on}");
        }
    }
}

/// With the fills of open paths taken away, an open path that had only a gradient with every stop at
/// 0% opacity plots nothing. One that had a red fill plots its line in black, also under a stroke
/// of such a gradient, with a geometry effect, beside a closed subpath (which stays red) and in a
/// symbol's art.
#[test]
fn an_open_path_left_unfilled_plots_by_the_color_its_fill_showed() {
    let (red, clear) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::Gradient(Box::new(clear_gradient())));
    for (fill, stroke, plots) in [(&clear, &Paint::None, false), (&clear, &clear, false), (&red, &clear, true), (&red, &Paint::None, true)] {
        let cases = [false, true].into_iter().flat_map(|m| [(m, false, false), (m, true, false), (m, false, true), (m, true, true)]);
        for (mixed, effect, symbol) in cases {
            let mut art = Vec::new();
            let mut d = doc_with(|d| {
                let line = craft_geom::SubPath::polyline(&[Point::new(10.0, 10.0), Point::new(50.0, 10.0), Point::new(50.0, 40.0)], false);
                let mut path = PathData::new(vec![line]);
                if mixed {
                    path.subpaths.extend(rect(70.0, 10.0, 90.0, 30.0).subpaths);
                }
                let mut n = Node::path(d.alloc_id(), path, Appearance::basic(fill.clone(), stroke.clone(), 1.0));
                if effect {
                    let params = serde_json::json!({"scaleH": 50, "scaleV": 100});
                    n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
                }
                if !symbol {
                    return vec![n];
                }
                art.push(Arc::new(n));
                vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY })]
            });
            if symbol {
                let art = Arc::new(Node::group(d.alloc_id(), art));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art });
            }
            d.setup.dont_fill_open_paths = true;
            let case = format!("{fill:?}, {stroke:?}, mixed: {mixed}, effect: {effect}, symbol: {symbol}");
            let mut pens = plot(&d, &opts(&d)).pens;
            pens.sort();
            let expected: &[[u8; 3]] = match (plots, mixed) {
                (false, _) => &[],
                (true, false) => &[[0, 0, 0]],
                (true, true) => &[[0, 0, 0], [255, 0, 0]],
            };
            assert_eq!(pens, expected, "{case}");
            if !effect {
                let drawn = d.with_open_fills_hidden();
                let held = if symbol { &drawn.symbols[0].art } else { &drawn.layers[0] };
                assert_eq!(plots_nothing(&drawn, &Default::default(), &held.children().unwrap()[0]), !plots, "{case}");
            }
        }
    }
}

/// An open path that a colored stroke draws plots in that color alone once its fill is taken away,
/// also when the stroke's own geometry effect makes it a piece of its own, apart from a stroke of a
/// gradient with every stop at 0% opacity, and in a symbol's art beside a closed subpath.
#[test]
fn an_open_path_left_unfilled_plots_once_when_its_stroke_draws() {
    let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
    let cases = [None, Some(false), Some(true)].into_iter().flat_map(|e| [(false, e), (true, e)]);
    for (mixed, effect) in cases {
        let mut d = Document::new(200.0, 100.0);
        let line = craft_geom::SubPath::polyline(&[Point::new(10.0, 10.0), Point::new(50.0, 10.0), Point::new(50.0, 40.0)], false);
        let mut path = PathData::new(vec![line]);
        if mixed {
            path.subpaths.extend(rect(70.0, 10.0, 90.0, 30.0).subpaths);
        }
        let mut n = Node::path(d.alloc_id(), path, Appearance::basic(red.clone(), blue.clone(), 1.0));
        if let Some(strokes) = effect {
            let params = serde_json::json!({"moveH": 5, "strokes": strokes});
            let stroke = n.appearance.stroke_mut().unwrap();
            let mut under = stroke.clone();
            under.paint = Paint::Gradient(Box::new(clear_gradient()));
            stroke.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            n.appearance.insert_item(1, AppearanceItem::Stroke(under));
        }
        let in_layer = doc_with(|_| vec![n.clone()]);
        let in_symbol = symbol_doc(Node::group(d.alloc_id(), vec![Arc::new(n)]), |_| {});
        for mut d in [in_layer, in_symbol] {
            d.setup.dont_fill_open_paths = true;
            let pens = plot(&d, &opts(&d)).pens;
            assert!(pens.contains(&[0, 0, 255]) && !pens.contains(&[0; 3]), "mixed: {mixed}, effect: {effect:?}, {pens:?}");
        }
    }
}

/// A fill or stroke whose gradient has only stops at 0% opacity plots as one without a paint: it
/// draws no line, gives no color and closes no open path.
#[test]
fn a_gradient_of_clear_stops_plots_as_no_paint() {
    let doc = |clear: Paint| {
        doc_with(|d| {
            let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
            let mut open = BezPath::new();
            open.move_to((100.0, 10.0));
            open.line_to((120.0, 10.0));
            open.line_to((120.0, 30.0));
            let paths = [
                (rect(10.0, 10.0, 20.0, 20.0), clear.clone(), Paint::None),
                (rect(30.0, 10.0, 40.0, 20.0), Paint::None, clear.clone()),
                (rect(50.0, 10.0, 60.0, 20.0), blue, clear.clone()),
                (PathData::from_bezpath(&open), clear.clone(), red),
            ];
            paths.into_iter().map(|(p, fill, stroke)| Node::path(d.alloc_id(), p, Appearance::basic(fill, stroke, 1.0))).collect()
        })
    };
    let (clear, none) = (doc(Paint::Gradient(Box::new(clear_gradient()))), doc(Paint::None));
    let (clear, none) = (plot(&clear, &opts(&clear)), plot(&none, &opts(&none)));
    assert_eq!(clear.pens, [[0, 0, 255], [255, 0, 0]]);
    assert_eq!(text(&clear), text(&none));
}

/// Explicit points determine freeform gradient opacity even without stops. A linear gradient
/// without stops draws regardless of stored freeform points.
#[test]
fn a_gradient_with_stored_freeform_points_plots_according_to_its_kind() {
    use vectorcraft_color::{Freeform, FreeformPoint, GradientKind};
    for (kind, stop, point, plots) in [
        (GradientKind::Freeform, Some(0.0), 1.0, true),
        (GradientKind::Freeform, Some(1.0), 0.0, false),
        (GradientKind::Freeform, None, 0.0, false),
        (GradientKind::Linear, None, 0.0, true),
    ] {
        let mut g = clear_gradient();
        g.gradient.kind = kind;
        match stop {
            Some(opacity) => g.gradient.stops.iter_mut().for_each(|s| s.opacity = opacity),
            None => g.gradient.stops.clear(),
        }
        let points = vec![FreeformPoint { opacity: point, ..FreeformPoint::new(Point::new(30.0, 20.0), Color::BLACK) }];
        g.freeform = Some(Freeform { points, ..Freeform::default() });
        let appearance = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 1.0);
        let d = doc_with(|d| vec![Node::path(d.alloc_id(), rect(10.0, 10.0, 60.0, 40.0), appearance)]);
        assert_eq!(text(&plot(&d, &opts(&d))) != "IN;PU;SP0;", plots, "{kind:?}, stops at {stop:?}, point at {point}");
    }
}

/// A clipping path, or clipping type, whose stroke is a gradient of only clear stops is drawn in
/// its fill, below the art it clips.
#[test]
fn a_clear_gradient_stroke_leaves_a_clipping_path_to_its_fill() {
    let (blue, clear) = (Paint::solid(Color::rgb8(0, 0, 255)), Paint::Gradient(Box::new(clear_gradient())));
    for is_type in [false, true] {
        let d = doc_with(|d| {
            let clip = if is_type {
                let style = CharStyle { size: 30.0, fill: blue.clone(), stroke: clear.clone(), stroke_width: 1.0, ..CharStyle::default() };
                Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "O", style))))
            } else {
                Node::path(d.alloc_id(), rect(20.0, 20.0, 60.0, 60.0), Appearance::basic(blue.clone(), clear.clone(), 1.0))
            };
            let clipped = stroked(d, line((0.0, 50.0), (200.0, 50.0)), Color::BLACK);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
            group.set_clips(true);
            vec![group]
        });
        assert_eq!(plot(&d, &opts(&d)).pens, [[0, 0, 255], [0, 0, 0]], "type: {is_type}");
    }
}

/// A marked group of type that clips is drawn as the type in it is on its own: letters with a stroke in its color over the
/// clipped art, others in their fill below it, and a painted frame in its own color below both.
#[test]
fn a_clipping_group_of_painted_type_plots_as_its_type_does() {
    let paint = |r, g, b| Paint::solid(Color::rgb8(r, g, b));
    let pens = [
        (false, false, vec![[255, 255, 0], [0, 0, 255], [0, 0, 0]]),
        (true, false, vec![[255, 255, 0], [0, 0, 0], [255, 0, 0]]),
        (true, true, vec![[255, 255, 0], [0, 0, 255], [0, 0, 0], [255, 0, 0]]),
    ];
    for (stroked_type, mixed, want) in pens {
        let plotted = |grouped: bool| {
            let d = doc_with(|d| {
                let stroke = if stroked_type { paint(255, 0, 0) } else { Paint::None };
                let style = CharStyle { size: 30.0, fill: paint(0, 0, 255), stroke, stroke_width: 1.0, ..CharStyle::default() };
                let mut area = TextObject::point(Point::ZERO, "O", style);
                area.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 60.0)) };
                area.type_path_paint = Some(Box::new(Appearance::basic(paint(255, 255, 0), Paint::None, 1.0)));
                let mut clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(area)));
                if grouped {
                    let mut frames = vec![Arc::new(clip)];
                    if mixed {
                        let style = CharStyle { size: 30.0, fill: paint(0, 0, 255), ..CharStyle::default() };
                        let mut frame = TextObject::point(Point::ZERO, "O", style);
                        frame.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(100.0, 10.0, 180.0, 60.0)) };
                        frames.push(Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(frame)))));
                    }
                    clip = Node::group(d.alloc_id(), frames);
                    clip.extras_mut().clip_pieces = true;
                }
                let clipped = stroked(d, line((0.0, 25.0), (200.0, 25.0)), Color::BLACK);
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
                group.set_clips(true);
                vec![group]
            });
            plot(&d, &opts(&d))
        };
        let grouped = plotted(true);
        assert_eq!(grouped.pens, want, "stroked: {stroked_type}, mixed: {mixed}");
        if !mixed {
            assert_eq!(text(&grouped), text(&plotted(false)), "stroked: {stroked_type}");
        }
    }
}

#[test]
fn a_fill_only_path_in_a_type_clip_plots_below_the_clipped_art() {
    let d = doc_with(|d| {
        let blue = filled(d, rect(10.0, 10.0, 90.0, 60.0), Color::rgb8(0, 0, 255));
        let style =
            CharStyle { size: 30.0, fill: Paint::None, stroke: Paint::solid(Color::rgb8(255, 0, 0)), stroke_width: 1.0, ..Default::default() };
        let text = TextObject::point(Point::new(100.0, 40.0), "O", style);
        let frame = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let mut mask = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(blue)]);
        mask.extras_mut().clip_pieces = true;
        let art = stroked(d, line((0.0, 25.0), (200.0, 25.0)), Color::BLACK);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
        group.set_clips(true);
        vec![group]
    });
    assert_eq!(plot(&d, &opts(&d)).pens, [[0, 0, 255], [0, 0, 0], [255, 0, 0]]);
}

/// Two squares that clip by their overlap are plotted with their fill or stroke when they overlap. Apart
/// they clip to nothing, and neither they nor the clipped line are plotted.
#[test]
fn clipping_pieces_apart_are_not_plotted() {
    let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
    for (fill, stroke, painted) in [(blue.clone(), Paint::None, vec![[0u8, 0, 255], [0, 255, 0]]), (blue, red, vec![[0, 255, 0], [255, 0, 0]])] {
        for (second, overlap) in [(20.0, true), (60.0, false)] {
            let d = doc_with(|d| {
                let look = Appearance::basic(fill.clone(), stroke.clone(), 1.0);
                let parts = [10.0, second].map(|x| Arc::new(Node::path(d.alloc_id(), rect(x, 10.0, x + 30.0, 40.0), look.clone())));
                let mut clip = Node::group(d.alloc_id(), parts.to_vec());
                clip.extras_mut().clip_pieces = true;
                clip.extras_mut().clip_intersect = true;
                let clipped = stroked(d, line((0.0, 25.0), (200.0, 25.0)), Color::rgb8(0, 255, 0));
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
                group.set_clips(true);
                vec![group, stroked(d, line((0.0, 90.0), (200.0, 90.0)), Color::BLACK)]
            });
            let mut want = if overlap { painted.clone() } else { vec![] };
            want.push([0, 0, 0]);
            assert_eq!(plot(&d, &opts(&d)).pens, want, "second from {second}, stroked: {}", !stroke.is_none());
        }
    }
}

/// An object or group at 0% opacity shows nothing, and a fill or stroke at 0% opacity gives a
/// path no color: here only the blue fill's outline is drawn.
#[test]
fn art_at_no_opacity_is_left_out() {
    let (red, green, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 255, 0), Color::rgb8(0, 0, 255));
    let d = doc_with(|d| {
        let mut faded = stroked(d, rect(10.0, 10.0, 20.0, 20.0), red);
        faded.opacity = 0.0;
        let inner = stroked(d, line((30.0, 10.0), (40.0, 10.0)), green);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
        group.opacity = 0.0;
        let mut clear_fill = filled(d, rect(10.0, 30.0, 20.0, 40.0), green);
        let mut fill_and_clear_stroke =
            Node::path(d.alloc_id(), rect(50.0, 10.0, 60.0, 20.0), Appearance::basic(Paint::solid(blue), Paint::solid(red), 1.0));
        for item in clear_fill.appearance.items.iter_mut().chain(fill_and_clear_stroke.appearance.items.iter_mut()) {
            match item {
                AppearanceItem::Fill(f) if f.paint == Paint::solid(green) => f.opacity = 0.0,
                AppearanceItem::Stroke(s) => s.opacity = 0.0,
                _ => {}
            }
        }
        vec![faded, group, clear_fill, fill_and_clear_stroke]
    });
    let out = plot(&d, &opts(&d));
    assert_eq!(out.pens, [[0, 0, 255]]);
    assert_eq!(text(&out).matches("PD").count(), 1, "{}", text(&out));
}

/// A pattern's pen is the color of its first visible solid fill: a hidden tile object, one at 0%
/// opacity and a fill at 0% opacity are skipped.
#[test]
fn a_pattern_takes_the_color_of_its_first_visible_fill() {
    let mut d = doc_with(|_| vec![]);
    let mut hidden = filled(&mut d, rect(0.0, 0.0, 5.0, 5.0), Color::rgb8(255, 0, 0));
    hidden.visible = false;
    let mut faded = filled(&mut d, rect(0.0, 5.0, 5.0, 10.0), Color::rgb8(0, 255, 0));
    faded.opacity = 0.0;
    let mut clear_fill = filled(&mut d, rect(5.0, 5.0, 10.0, 10.0), Color::rgb8(255, 255, 0));
    for item in &mut clear_fill.appearance.items {
        if let AppearanceItem::Fill(f) = item {
            f.opacity = 0.0;
        }
    }
    let shown = filled(&mut d, rect(5.0, 0.0, 10.0, 5.0), Color::rgb8(0, 0, 255));
    let art = [hidden, faded, clear_fill, shown].map(Arc::new).to_vec();
    d.patterns.push(vectorcraft_doc::PatternDef::new("tiles", art));
    let path = Node::path(
        d.alloc_id(),
        rect(10.0, 10.0, 50.0, 50.0),
        Appearance::basic(Paint::Pattern { pattern: "tiles".into(), xf: Default::default() }, Paint::None, 1.0),
    );
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, path).unwrap();
    assert_eq!(plot(&d, &opts(&d)).pens, [[0, 0, 255]]);
}

/// A fill's raster effect is left out with a warning, and that of a hidden fill or one at 0%
/// opacity, which draw nothing, without one.
#[test]
fn a_hidden_or_clear_fills_raster_effect_gives_no_warning() {
    for (visible, opacity) in [(true, 1.0), (false, 1.0), (true, 0.0)] {
        let d = doc_with(|d| {
            let mut n = filled(d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK);
            let fill = n.appearance.fill_mut().unwrap();
            fill.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
            fill.visible = visible;
            fill.opacity = opacity;
            vec![n, stroked(d, line((70.0, 20.0), (150.0, 80.0)), Color::BLACK)]
        });
        let warnings = plot(&d, &opts(&d)).warnings;
        assert_eq!(warnings.iter().any(|w| w == RASTER_FX), visible && opacity > 0.0, "visible {visible}, opacity {opacity}: {warnings:?}");
    }
}

/// The art of a brush draws under a gradient with only clear stops, so the blur of its stroke is
/// reported. A stroke with no brush, or with one that draws with the stroke's paint, is clear, and
/// so is one on a path too short for the brush's first copy.
#[test]
fn the_blur_of_brush_art_under_a_clear_gradient_gives_a_warning() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let clear = |offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) };
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]))));
    for (brush, side, art) in [(Some("Leaves"), 40.0, true), (Some("Leaves"), 1.0, false), (Some("3 pt. Round"), 40.0, false), (None, 40.0, false)] {
        let d = doc_with(|d| {
            let appearance = Appearance::basic(Paint::solid(Color::BLACK), paint.clone(), 1.0);
            let mut n = Node::path(d.alloc_id(), rect(10.0, 10.0, 10.0 + side, 10.0 + side), appearance);
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.brush = brush.map(Into::into);
            stroke.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
            vec![n]
        });
        let warnings = plot(&d, &opts(&d)).warnings;
        assert_eq!(warnings.iter().any(|w| w == RASTER_FX), art, "{brush:?}, side {side}: {warnings:?}");
    }
}

#[test]
fn art_is_cut_at_the_artboard_and_by_clipping_masks() {
    let d = doc_with(|d| {
        let across = stroked(d, line((-50.0, 50.0), (250.0, 50.0)), Color::BLACK);
        let clip = Node::path(d.alloc_id(), rect(20.0, 20.0, 40.0, 40.0), Appearance::default());
        let clipped = stroked(d, line((0.0, 30.0), (200.0, 30.0)), Color::BLACK);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
        if let NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        vec![across, group]
    });
    let t = text(&plot(&d, &opts(&d)));
    assert_eq!(t, "IN;PU;SP1;PU0,706;PD2822,706;PU282,988;PD564,988;PU;SP0;");
}

#[test]
fn type_is_drawn_as_its_outlines() {
    let d = doc_with(|d| {
        let style = CharStyle { size: 30.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "Ol", style))))]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == TEXT_OUTLINES), "{:?}", out.warnings);
    // A pen-up move to each contour (the O's two and the l's one), and the two around the pen.
    let t = text(&out);
    assert!(t.matches("PU").count() >= 5, "{t}");
}

/// Stroked type whose letters run against each other is plotted along the line of its stroke, once
/// whether it has a fill too or not.
#[test]
fn type_with_a_fill_and_a_stroke_is_plotted_once() {
    let plotted = |fill: Paint| {
        let stroke = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let style = CharStyle { size: 50.0, fill, stroke, stroke_width: 1.0, ..CharStyle::default() };
        let d = doc_with(|d| {
            let t = vectorcraft_text::test_fonts::crossed_type(Point::new(10.0, 60.0), false, style).unwrap();
            vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
        });
        text(&plot(&d, &opts(&d)))
    };
    let unfilled = plotted(Paint::None);
    assert!(unfilled.contains("PD"), "{unfilled}");
    let filled = plotted(Paint::solid(Color::BLACK));
    assert_eq!(filled, unfilled);
}

/// Black 20 pt type "Plan A" of `kind`, with a left indent, alone, in a group, in a symbol or in
/// an Intertwine object.
fn type_in(holder: &str, kind: vectorcraft_doc::TextKind, left_indent: f64) -> Document {
    let style = CharStyle { size: 20.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let mut t = TextObject::point(Point::ZERO, "Plan A", style);
    t.kind = kind;
    t.para.left_indent = left_indent;
    let type_node = |d: &mut Document| Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    match holder {
        "type" => doc_with(|d| vec![type_node(d)]),
        "group" => doc_with(|d| {
            let text = Arc::new(type_node(d));
            vec![Node::group(d.alloc_id(), vec![text])]
        }),
        "symbol" => {
            let art = type_node(&mut Document::new(200.0, 100.0));
            symbol_doc(art, |_| {})
        }
        "intertwine" => doc_with(|d| {
            let text = Arc::new(type_node(d));
            vec![Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![text] })]
        }),
        other => panic!("no holder {other}"),
    }
}

/// Area type whose frame is right of the artboard, and whose negative left indent sets its
/// characters on it, is plotted, alone and in a group and a symbol. Type that stays in its frame,
/// and type that hangs past its frame without reaching the artboard, is left out without a warning.
#[test]
fn area_type_whose_glyphs_hang_past_its_frame_onto_the_artboard_is_plotted() {
    let area = |frame: Rect| vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) };
    let (right, above) = (Rect::new(210.0, 10.0, 300.0, 60.0), Rect::new(60.0, -60.0, 160.0, -10.0));
    for holder in ["type", "group", "symbol"] {
        for (frame, indent, plotted) in [(right, -60.0, true), (right, 0.0, false), (above, -60.0, false)] {
            let d = type_in(holder, area(frame), indent);
            let out = plot(&d, &opts(&d));
            if plotted {
                assert!(text(&out).contains("PD"), "{holder}: {}", text(&out));
                assert_eq!(out.warnings, [TEXT_OUTLINES], "{holder}");
            } else {
                assert_eq!(text(&out), "IN;PU;SP0;", "{holder}, {frame:?}");
                assert!(out.warnings.is_empty(), "{holder}, {frame:?}: {:?}", out.warnings);
            }
        }
    }
}

/// Type on a path below the artboard is plotted when its characters, which stand on the path, reach
/// the artboard.
#[test]
fn type_on_a_path_off_the_artboard_is_plotted_where_its_glyphs_reach_it() {
    for holder in ["type", "group", "symbol"] {
        for (y, plotted) in [(105.0, true), (150.0, false)] {
            let kind = vectorcraft_doc::TextKind::OnPath { path: line((10.0, y), (190.0, y)), start: 0.0, end: None };
            let d = type_in(holder, kind, 0.0);
            assert_eq!(text(&plot(&d, &opts(&d))).contains("PD"), plotted, "{holder}, path at {y}");
        }
    }
}

/// Area type past the plotter's range whose frame is right of the region asked for, and whose
/// characters hang onto that region, is cut off with a warning. Type that stays in its frame, and
/// type below the region that hangs past its frame beside it, gives no warning. No case warns that
/// type is drawn as outlines, as none is drawn.
#[test]
fn area_type_that_hangs_onto_the_region_past_the_plotter_range_warns() {
    for holder in ["type", "group", "symbol"] {
        for (top, indent, warned) in [(10.0, -60.0, true), (10.0, 0.0, false), (120.0, -60.0, false)] {
            let frame = shapes::rectangle(Rect::new(700_010.0, top, 700_100.0, top + 50.0));
            let d = type_in(holder, vectorcraft_doc::TextKind::Area { frame }, indent);
            let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 700_000.0, 100.0), ..HpglOptions::default() });
            let case = format!("{holder}, top {top}, indent {indent}: {:?}", out.warnings);
            assert_eq!(out.warnings.iter().any(|w| w == OUT_OF_RANGE), warned, "{case}");
            assert!(!out.warnings.iter().any(|w| w == TEXT_OUTLINES), "{case}");
            assert_eq!(text(&out), "IN;PU;SP0;", "{case}");
        }
    }
}

/// An opacity mask and a blur on `n`, which a plot leaves out with a warning each.
fn masked_and_blurred(n: &mut Node) {
    let mask =
        Node::path(vectorcraft_doc::NodeId(0), rect(-500.0, -500.0, 500.0, 500.0), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    n.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
}

/// The warnings of `out` are `expected`, in any order.
#[track_caller]
fn assert_warnings(out: &HpglOutput, expected: &[&str], context: &str) {
    let mut warnings: Vec<&str> = out.warnings.iter().map(String::as_str).collect();
    let mut expected = expected.to_vec();
    warnings.sort_unstable();
    expected.sort_unstable();
    assert_eq!(warnings, expected, "{context}");
}

/// The opacity mask and the blur of area type, or of a group, a symbol instance or a layer that holds
/// it, off the artboard give their warnings when the type hangs past its frame and is plotted. There
/// is no warning when it hangs toward no part of the artboard. When only the space left of its first
/// character, which its line's box holds, lies on the artboard, the blur of the character next to
/// the artboard is all that is left out.
#[test]
fn a_mask_and_a_blur_off_the_artboard_warn_only_when_type_under_them_is_plotted() {
    let (right, above) = (Rect::new(210.0, 10.0, 300.0, 60.0), Rect::new(60.0, -60.0, 160.0, -10.0));
    for holder in ["type", "group", "symbol", "layer"] {
        let cases: [(Rect, f64, bool, &[&str]); 3] =
            [(right, -60.0, true, &[TEXT_OUTLINES, MASKS, RASTER_FX]), (above, -60.0, false, &[]), (right, -10.5, false, &[RASTER_FX])];
        for (frame, indent, plotted, expected) in cases {
            let kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) };
            let mut d = type_in(if holder == "layer" { "type" } else { holder }, kind, indent);
            let layer = Arc::make_mut(&mut d.layers[0]);
            if holder == "layer" {
                masked_and_blurred(layer);
            } else {
                masked_and_blurred(Arc::make_mut(&mut layer.children_mut().unwrap()[0]));
            }
            let out = plot(&d, &opts(&d));
            assert_eq!(text(&out).contains("PD"), plotted, "{holder}, {frame:?}, indent {indent}: {}", text(&out));
            assert_warnings(&out, expected, &format!("{holder}, {frame:?}, indent {indent}"));
        }
    }
}

/// The shadow of a layer whose art lies just off the artboard can fall on it, so it gives its warning
/// though nothing is plotted. That of a layer farther off gives none. The art is measured where it
/// lies: type where it hangs past its frame, symbol art where a Transform effect moves it, and clipped
/// art inside its clipping path. A clipping mask around the object with the shadow cuts the shadow.
#[test]
fn a_shadow_warns_only_when_it_can_fall_on_the_artboard() {
    let shadow = |n: &mut Node, x: f64| {
        n.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({ "x": x, "y": 0.0, "blur": 0.0 }),
            visible: true,
        });
    };
    let near = |x: f64| {
        let mut d = doc_with(|d| vec![stroked(d, line((x - 20.0, 50.0), (x, 50.0)), Color::BLACK)]);
        shadow(Arc::make_mut(&mut d.layers[0]), 10.0);
        d
    };
    let hanging = |indent: f64| {
        let frame = shapes::rectangle(Rect::new(260.0, 10.0, 350.0, 60.0));
        let mut d = type_in("type", vectorcraft_doc::TextKind::Area { frame }, indent);
        shadow(Arc::make_mut(&mut d.layers[0]), -20.0);
        d
    };
    let moved = |by: f64| {
        let mut art = stroked(&mut Document::new(200.0, 100.0), line((-30.0, 10.0), (-20.0, 10.0)), Color::BLACK);
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({ "moveH": by }),
            visible: true,
        });
        symbol_doc(art, |n| shadow(n, 10.0))
    };
    // A line across the artboard's right edge in a layer that clips it to a rectangle right of the
    // artboard, from `left` on. The layer has the shadow, or a group around the line inside the clip.
    let clipped = |left: f64, on_layer: bool| {
        let mut d = doc_with(|d| {
            let clip = Node::path(d.alloc_id(), rect(left, 0.0, 400.0, 100.0), Appearance::default());
            let art = Arc::new(stroked(d, line((100.0, 50.0), (400.0, 50.0)), Color::BLACK));
            let mut group = Node::group(d.alloc_id(), vec![art]);
            if !on_layer {
                shadow(&mut group, 10.0);
            }
            vec![clip, group]
        });
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(true);
        if on_layer {
            shadow(layer, 10.0);
        }
        d
    };
    // The document of `near`, with its layer or its line changed.
    let near_with = |x: f64, change: &dyn Fn(&mut Node)| {
        let mut d = near(x);
        change(Arc::make_mut(&mut d.layers[0]));
        d
    };
    let in_line = |layer: &mut Node, change: &dyn Fn(&mut Node)| change(Arc::make_mut(&mut layer.children_mut().unwrap()[0]));
    // Either shadow alone ends 8 pt short of the artboard.
    let shadowed_line = near_with(-18.0, &|layer| in_line(layer, &|n| shadow(n, 10.0)));
    let brushed_line = near_with(-30.0, &|layer| in_line(layer, &|n| n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into())));
    let hidden_shadow = near_with(-60.0, &|layer| {
        let mut items = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
        for item in &mut items {
            if let AppearanceItem::Fill(f) = item {
                f.visible = false;
                let params = serde_json::json!({ "x": 100.0, "y": 0.0, "blur": 0.0 });
                f.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
        }
        layer.appearance.items = items;
    });
    let unpainted = {
        let mut d = doc_with(|d| {
            let path = Node::path(d.alloc_id(), line((-28.0, 50.0), (-8.0, 50.0)), Appearance::default());
            vec![Node::group(d.alloc_id(), vec![Arc::new(path)])]
        });
        shadow(Arc::make_mut(&mut d.layers[0]), 10.0);
        d
    };
    // `art` in a symbol, whose instance is in a layer with a shadow.
    let in_symbol = |art: Node| {
        let mut d = symbol_doc(art, |_| {});
        shadow(Arc::make_mut(&mut d.layers[0]), 10.0);
        d
    };
    // Symbol art is measured to the end of its line, so either shadow alone ends 8 pt short.
    let shadowed_symbol = {
        let mut art = stroked(&mut Document::new(200.0, 100.0), line((-38.0, 50.0), (-18.0, 50.0)), Color::BLACK);
        shadow(&mut art, 10.0);
        in_symbol(art)
    };
    // A group right of the artboard that clips a line with a shadow of its own, from `from` on, to a
    // rectangle from `left` on, which has the look `paint` and a shadow of its own.
    let (no_paint, fill, stroke) = (
        Appearance::default(),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0),
    );
    let clip_group = |left: f64, from: f64, paint: &Appearance| {
        let mut d = Document::new(200.0, 100.0);
        let mut clip = Node::path(d.alloc_id(), rect(left, 0.0, 400.0, 100.0), paint.clone());
        shadow(&mut clip, 10.0);
        let mut art = stroked(&mut d, line((from, 50.0), (400.0, 50.0)), Color::BLACK);
        shadow(&mut art, 10.0);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        group
    };
    let in_layer = |group: Node| {
        let mut d = doc_with(|_| vec![group]);
        shadow(Arc::make_mut(&mut d.layers[0]), 10.0);
        d
    };
    // The document of `clipped`, whose layer's clipping path has the look `paint` and a shadow.
    let clipped_by = |paint: &Appearance| {
        let mut d = clipped(215.0, true);
        let clip = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
        clip.appearance = paint.clone().into();
        shadow(clip, 10.0);
        d
    };
    // Type in a symbol that hangs 50 pt left of its frame, which starts 80 pt right of the artboard,
    // with a shadow of its own.
    let hanging_symbol = {
        let frame = shapes::rectangle(Rect::new(280.0, 10.0, 370.0, 60.0));
        let mut d = type_in("symbol", vectorcraft_doc::TextKind::Area { frame }, -50.0);
        shadow(Arc::make_mut(&mut d.symbols[0].art), -20.0);
        shadow(Arc::make_mut(&mut d.layers[0]), -20.0);
        d
    };
    // A path of a compound path has a shadow, which nothing draws.
    let compound = in_layer({
        let mut d = Document::new(200.0, 100.0);
        let mut part = filled(&mut d, rect(-40.0, 10.0, -18.0, 40.0), Color::BLACK);
        let look = part.appearance.clone();
        shadow(&mut part, 10.0);
        let mut n = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(part)], rule: Default::default() });
        n.appearance = look;
        n
    });
    // The path without paint has a white background of its own.
    let white_background = {
        let mut d = unpainted.clone();
        let group = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
        let params = serde_json::json!({ "background": "white" });
        let effect = vectorcraft_doc::Effect { id: vectorcraft_effects::RASTERIZE.into(), params, visible: true };
        Arc::make_mut(&mut group.children_mut().unwrap()[0]).appearance.effects.push(effect);
        d
    };
    // The line has a fill at 0% opacity with a longer shadow.
    let clear_fill = near_with(-60.0, &|layer| {
        in_line(layer, &|n| {
            let mut items = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
            for item in &mut items {
                if let AppearanceItem::Fill(f) = item {
                    f.opacity = 0.0;
                    let params = serde_json::json!({ "x": 100.0, "y": 0.0, "blur": 0.0 });
                    f.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
                }
            }
            n.appearance.items.extend(items);
        });
    });
    let filled_type = |fill: Paint| {
        let style = CharStyle { size: 20.0, fill, ..CharStyle::default() };
        let text = TextObject::point(Point::new(205.0, 50.0), "Plan A", style);
        let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))]);
        shadow(Arc::make_mut(&mut d.layers[0]), -20.0);
        d
    };
    // A frame that starts 10 pt right of the artboard, with type that starts 60 pt inside it. The
    // frame has no fill, a hidden one or a shown one.
    let framed = |fill: Option<bool>| {
        let frame = shapes::rectangle(Rect::new(210.0, 10.0, 400.0, 60.0));
        let mut d = type_in("type", vectorcraft_doc::TextKind::Area { frame }, 60.0);
        let layer = Arc::make_mut(&mut d.layers[0]);
        if let NodeKind::Text(t) = &mut Arc::make_mut(&mut layer.children_mut().unwrap()[0]).kind
            && let Some(shown) = fill
        {
            let mut paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            paint.fill_mut().unwrap().visible = shown;
            t.type_path_paint = Some(Box::new(paint));
        }
        shadow(layer, -20.0);
        d
    };
    // A square that ends at `right`, whose fill has a shadow of its own.
    let square = |right: f64, by: f64| {
        let mut n = filled(&mut Document::new(200.0, 100.0), rect(right - 10.0, 40.0, right, 50.0), Color::BLACK);
        shadow(&mut n, by);
        n
    };
    // Placing the art at a quarter of its size leaves its shadow at 20 pt.
    let small_symbol = {
        let mut d = symbol_doc(square(-100.0, 20.0), |n| {
            if let NodeKind::SymbolInstance { xf, .. } = &mut n.kind {
                *xf = Affine::scale(0.25);
            }
        });
        shadow(Arc::make_mut(&mut d.layers[0]), 10.0);
        d
    };
    // A 10 pt square placed at ten times its size, which ends 50 pt left of the artboard. A zoom blur
    // reaches as far as 70 pt from the large square, and 7 pt from the small one.
    let large_symbol = |effect: &str, params: serde_json::Value| {
        let mut art = filled(&mut Document::new(200.0, 100.0), rect(-15.0, 0.0, -5.0, 10.0), Color::BLACK);
        art.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
        let mut d = symbol_doc(art, |n| {
            if let NodeKind::SymbolInstance { xf, .. } = &mut n.kind {
                *xf = Affine::scale(10.0);
            }
        });
        shadow(Arc::make_mut(&mut d.layers[0]), 10.0);
        d
    };
    let zoomed_symbol = large_symbol("blur.radial", serde_json::json!({ "method": "zoom", "amount": 100.0 }));
    let large_shadow = large_symbol("stylize.dropShadow", serde_json::json!({ "x": 20.0, "y": 0.0, "blur": 0.0 }));
    // The instance shows a square that is at 0% opacity in the symbol.
    let changed_symbol = |shows: bool| {
        let mut art = square(-25.0, 20.0);
        art.opacity = 0.0;
        let mut d = symbol_doc(Node::group(vectorcraft_doc::NodeId(901), vec![Arc::new(art)]), |n| {
            if shows {
                let change = vectorcraft_doc::SymbolOverride { path: vec![0], opacity: Some(1.0), ..Default::default() };
                n.extras_mut().symbol_overrides.push(change);
            }
        });
        d.symbols[0].dynamic = true;
        shadow(Arc::make_mut(&mut d.layers[0]), 10.0);
        d
    };
    let hidden_keys = {
        let mut d = Document::new(200.0, 100.0);
        let keys = [-65.0, -25.0].map(|right| {
            let mut key = square(right, 20.0);
            key.visible = false;
            key
        });
        let blend = blend_of(&mut d, keys.to_vec(), 3);
        in_layer(blend)
    };
    // A square with a 50 pt shadow, repeated within a boundary that ends 30 pt left of the artboard.
    let repeater = |clipped: bool| {
        let boundary = filled(&mut Document::new(200.0, 100.0), rect(-80.0, 20.0, -30.0, 70.0), Color::BLACK);
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(square(-50.0, 50.0))], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = clipped;
        in_layer(Node::new(vectorcraft_doc::NodeId(901), NodeKind::Repeat(spec)))
    };
    let brushed = {
        let mut n = stroked(&mut Document::new(200.0, 100.0), line((0.0, 45.0), (10.0, 45.0)), Color::BLACK);
        n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        n
    };
    // A chain of nine symbols, whose last has a square with a shadow. The first is placed far off the
    // artboard, where the eighth is too deep to draw the ninth, and the eighth is placed near it.
    let deep = {
        let instance = |of: usize, x: f64| {
            let kind = NodeKind::SymbolInstance { symbol: format!("s{of}"), xf: Affine::translate((x, 0.0)) };
            Node::new(vectorcraft_doc::NodeId(901 + of as u64), kind)
        };
        let mut d = doc_with(|_| vec![instance(1, -1000.0), instance(8, 0.0)]);
        for i in 1..10 {
            let art = if i == 9 { square(-25.0, 20.0) } else { instance(i + 1, 0.0) };
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: format!("s{i}"), art: Arc::new(art) });
        }
        shadow(Arc::make_mut(&mut d.layers[0]), 10.0);
        d
    };
    // Only the fill of the clipping path is near the artboard: a Transform effect moves its stroke away.
    let moved_stroke = {
        let mut paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
        let params = serde_json::json!({ "moveH": 100 });
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
        paint.stroke_mut().unwrap().effects.push(effect);
        let mut d = doc_with(|d| {
            let clip = Node::path(d.alloc_id(), rect(205.0, 0.0, 245.0, 100.0), paint);
            vec![clip, stroked(d, line((320.0, 50.0), (340.0, 50.0)), Color::BLACK)]
        });
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(true);
        shadow(layer, 10.0);
        d
    };
    // A document placed 25 pt left of the artboard, whose box is 10 pt a side.
    let placed = |what: &str, art: Node| {
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/shadow.vectorcraft"),
            key: format!("hpgl-placed-{what}"),
            bounding: true,
            page_box: Default::default(),
            width: 10.0,
            height: 10.0,
            xf: Affine::translate((-35.0, 40.0)),
            placement: Default::default(),
        };
        let art = Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(art)]);
        let file = (Document::new(0.0, 0.0), art, Rect::new(0.0, 40.0, 10.0, 50.0));
        let blob = vectorcraft_doc::ImageBlob::new("application/json", vec![]);
        vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), file);
        let key = placed.key.clone();
        let mut d = in_layer(Node::new(vectorcraft_doc::NodeId(901), NodeKind::PlacedDocument(Box::new(placed))));
        d.images.insert(key, blob);
        d
    };
    // The clipping path of a layer near the artboard has a stroke, and a fill with a shadow.
    let fill_and_stroke = {
        let mut paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
        let params = serde_json::json!({ "x": 20.0, "y": 0.0, "blur": 0.0 });
        paint.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        let mut d = clipped(215.0, true);
        let clip = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
        clip.appearance = paint.into();
        d
    };
    for (what, d, warned) in [
        ("a small instance of art with a shadow", small_symbol, true),
        ("a large instance of art with a zoom blur", zoomed_symbol, true),
        ("a large instance of art with a shadow", large_shadow, false),
        ("an instance that shows a clear square with a shadow", changed_symbol(true), true),
        ("an instance of a clear square with a shadow", changed_symbol(false), false),
        ("a blend between hidden keys with shadows", hidden_keys, true),
        ("a clipped Repeater of a square with a shadow", repeater(true), false),
        ("a Repeater of a square with a shadow", repeater(false), true),
        ("a placed document whose art has a shadow", placed("shadow", square(10.0, 20.0)), true),
        ("a placed document whose shadow is short", placed("short shadow", square(10.0, 1.0)), false),
        ("a placed document of a line with a brush", placed("brush", brushed), true),
        ("a symbol first measured where it nests too deep", deep, true),
        ("a layer whose clipping path has a stroke moved away from its fill", moved_stroke, true),
        ("a layer whose clipping path has a stroke, and a shadow on its fill", fill_and_stroke, false),
        ("a line with a shadow of its own under the layer's", shadowed_line, true),
        ("a line with a brush", brushed_line, true),
        ("a layer whose longer shadow is on a hidden fill", hidden_shadow, false),
        ("a group of a path without paint", unpainted, false),
        ("a path without paint that has a white background", white_background, true),
        ("a line whose longer shadow is on a clear fill", clear_fill, false),
        ("a symbol of a line with a shadow", shadowed_symbol, true),
        ("a clip group near the artboard", in_layer(clip_group(205.0, 100.0, &no_paint)), true),
        ("a clip group that cuts the shadow of its line", in_layer(clip_group(215.0, 100.0, &no_paint)), false),
        ("a clip group whose line lies far inside", in_layer(clip_group(205.0, 300.0, &no_paint)), false),
        ("a clip group that cuts the shadow of its fill", in_layer(clip_group(215.0, 300.0, &fill)), false),
        ("a clip group whose filled clipping path is near the artboard", in_layer(clip_group(205.0, 300.0, &fill)), true),
        ("a clip group whose stroked clipping path has a shadow", in_layer(clip_group(215.0, 300.0, &stroke)), true),
        ("a symbol of a clip group near the artboard", in_symbol(clip_group(205.0, 100.0, &no_paint)), true),
        ("a symbol of a clip group that cuts the shadow of its line", in_symbol(clip_group(215.0, 100.0, &no_paint)), false),
        ("a symbol of a clip group that cuts the shadow of its fill", in_symbol(clip_group(215.0, 100.0, &fill)), false),
        ("a symbol of a clip group whose stroked clipping path has a shadow", in_symbol(clip_group(215.0, 100.0, &stroke)), true),
        ("a layer that clips the shadow of its clipping path's fill", clipped_by(&fill), false),
        ("a layer whose stroked clipping path has a shadow", clipped_by(&stroke), true),
        ("a symbol of hanging type with a shadow", hanging_symbol, true),
        ("a compound path with a shadow on one of its paths", compound, false),
        ("two shadows on the layer", near_with(-18.0, &|layer| shadow(layer, 10.0)), true),
        ("two shadows on the layer that end 2 pt short", near_with(-22.0, &|layer| shadow(layer, 10.0)), false),
        ("one shadow on the layer", near(-18.0), false),
        ("type in a filled frame near the artboard", framed(Some(true)), true),
        ("type in a frame with a hidden fill", framed(Some(false)), false),
        ("type in an unpainted frame near the artboard", framed(None), false),
        ("painted type near the artboard", filled_type(Paint::solid(Color::BLACK)), true),
        ("type without paint near the artboard", filled_type(Paint::None), false),
        ("a layer near the artboard", near(-8.0), true),
        ("a layer far off", near(-500.0), false),
        ("type that hangs near the artboard", hanging(-50.0), true),
        ("type in its frame", hanging(0.0), false),
        ("symbol art moved near the artboard", moved(12.0), true),
        ("symbol art moved away from it", moved(-4.0), false),
        ("a layer clipped near the artboard", clipped(205.0, true), true),
        ("a layer clipped far off", clipped(300.0, true), false),
        ("a group in a layer clipped near the artboard", clipped(205.0, false), false),
    ] {
        let out = plot(&d, &opts(&d));
        assert_eq!(text(&out), "IN;PU;SP0;", "{what}");
        assert_warnings(&out, if warned { &[RASTER_FX] } else { &[] }, what);
    }
}

/// An object just off the artboard whose own shadow can fall on it gives the warning about raster
/// effects, though nothing is plotted and nothing around it has effects: a path, a stroke, a member of
/// a group, symbol art and a clipping path. One farther off gives none, and neither does a shadow that
/// a clipping mask cuts.
#[test]
fn an_object_s_own_shadow_warns_only_when_it_can_fall_on_the_artboard() {
    let shadow = |x: f64| vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({ "x": x, "y": 0.0, "blur": 0.0 }),
        visible: true,
    };
    // A line that ends at `x`, left of the artboard, with a shadow 10 pt to the right.
    let shadowed = |d: &mut Document, x: f64| {
        let mut n = stroked(d, line((x - 20.0, 50.0), (x, 50.0)), Color::BLACK);
        n.appearance.effects.push(shadow(10.0));
        n
    };
    // Type in a frame that ends at `x`. The stroke of the frame has a shadow 10 pt to the right.
    let framed_type = |x: f64| {
        let mut frame = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        frame.effects.push(shadow(10.0));
        let mut area = TextObject::point(Point::ZERO, "O", CharStyle { size: 8.0, ..CharStyle::default() });
        area.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(x - 40.0, 30.0, x, 60.0)) };
        area.type_path_paint = Some(Box::new(frame));
        Node::new(vectorcraft_doc::NodeId(900), NodeKind::Text(Box::new(area)))
    };
    // A square right of the artboard with a fill and a stroke. Its fill has a shadow to the left, or its
    // stroke. It is a clipping path or an object of its own.
    let square = |fill: bool, clips: bool| {
        let mut d = doc_with(|d| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0);
            let mut n = Node::path(d.alloc_id(), rect(205.0, 0.0, 300.0, 100.0), look);
            n.appearance.items.iter_mut().filter(|i| i.is_fill() == fill).for_each(|i| i.effects_mut().push(shadow(-20.0)));
            vec![n]
        });
        Arc::make_mut(&mut d.layers[0]).set_clips(clips);
        d
    };
    for (what, d, warned) in [
        ("a line near the artboard", doc_with(|d| vec![shadowed(d, -8.0)]), true),
        ("a line whose shadow ends short of it", doc_with(|d| vec![shadowed(d, -18.0)]), false),
        (
            "a line whose stroke has the shadow",
            doc_with(|d| {
                let mut n = stroked(d, line((-28.0, 50.0), (-8.0, 50.0)), Color::BLACK);
                n.appearance.stroke_mut().unwrap().effects.push(shadow(10.0));
                vec![n]
            }),
            true,
        ),
        (
            "a line in a group in a group",
            doc_with(|d| {
                let inner = Node::group(d.alloc_id(), vec![Arc::new(shadowed(d, -8.0))]);
                vec![Node::group(d.alloc_id(), vec![Arc::new(inner)])]
            }),
            true,
        ),
        (
            "a group with a line near the artboard and a shadow farther off",
            doc_with(|d| {
                let near = stroked(d, line((-28.0, 50.0), (-8.0, 50.0)), Color::BLACK);
                vec![Node::group(d.alloc_id(), vec![Arc::new(near), Arc::new(shadowed(d, -60.0))])]
            }),
            false,
        ),
        ("symbol art near the artboard", symbol_doc(shadowed(&mut Document::new(200.0, 100.0), -8.0), |_| {}), true),
        ("symbol art farther off", symbol_doc(shadowed(&mut Document::new(200.0, 100.0), -60.0), |_| {}), false),
        ("symbol art of type whose frame has the shadow", symbol_doc(framed_type(-8.0), |_| {}), true),
        ("symbol art of type whose frame has the shadow farther off", symbol_doc(framed_type(-160.0), |_| {}), false),
        (
            "an instance near the artboard",
            symbol_doc(shadowed(&mut Document::new(200.0, 100.0), -18.0), |n| n.appearance.effects.push(shadow(10.0))),
            true,
        ),
        ("a square whose fill has a shadow", square(true, false), true),
        ("a clipping path whose fill has a shadow", square(true, true), false),
        ("a clipping path whose stroke has a shadow", square(false, true), true),
        (
            "a clip group whose clipping path is its top member",
            doc_with(|d| {
                let art = stroked(d, line((250.0, 50.0), (400.0, 50.0)), Color::BLACK);
                let mut clip = stroked(d, rect(205.0, 0.0, 300.0, 100.0), Color::BLACK);
                clip.appearance.effects.push(shadow(-20.0));
                clip.set_clipping_path(true);
                vec![Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(art), Arc::new(clip)], clip: true })]
            }),
            true,
        ),
    ] {
        let out = plot(&d, &opts(&d));
        assert_eq!(text(&out), "IN;PU;SP0;", "{what}");
        assert_warnings(&out, if warned { &[RASTER_FX] } else { &[] }, what);
    }
}

/// A group or layer with fills and strokes of its own plots the outline of each member once, as a path
/// with those fills and strokes does: in the color of the top stroke, closed where it has a fill. A
/// row whose own effect moves its outline is drawn as well.
#[test]
fn the_fills_and_strokes_of_a_group_plot_each_outline_once() {
    let (red, green, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 255, 0), Color::rgb8(0, 0, 255));
    let mut open = BezPath::new();
    open.move_to((10.0, 10.0));
    open.line_to((20.0, 30.0));
    open.line_to((10.0, 30.0));
    // The two squares lie on one another, and each is an outline of its own.
    let paths = [PathData::from_bezpath(&open), rect(40.0, 10.0, 60.0, 30.0), rect(40.0, 10.0, 60.0, 30.0)];
    let both = Appearance::basic(Paint::solid(blue), Paint::solid(red), 1.0);
    let mut strokes = Appearance::basic(Paint::None, Paint::solid(red), 3.0);
    let mut upper = strokes.items.iter().find(|i| !i.is_fill()).unwrap().clone();
    if let AppearanceItem::Stroke(s) = &mut upper {
        s.paint = Paint::solid(green);
        s.width = 1.0;
    }
    strokes.items.push(upper);
    for (look, pen, open_ends) in [(both.clone(), [255, 0, 0], false), (strokes, [0, 255, 0], true)] {
        let alone = doc_with(|d| paths.iter().map(|p| Node::path(d.alloc_id(), p.clone(), look.clone())).collect());
        let bare = |d: &mut Document| paths.iter().map(|p| Node::path(d.alloc_id(), p.clone(), Appearance::default())).collect::<Vec<_>>();
        let grouped = doc_with(|d| {
            let members = bare(d).into_iter().map(Arc::new).collect();
            let mut group = Node::group(d.alloc_id(), members);
            group.appearance = look.clone().into();
            vec![group]
        });
        let mut layered = doc_with(bare);
        Arc::make_mut(&mut layered.layers[0]).appearance = look.clone().into();
        for (what, d) in [("paths", alone), ("a group", grouped), ("a layer", layered)] {
            let out = plot(&d, &opts(&d));
            let lines = polylines_of(&text(&out));
            assert_eq!(out.pens, [pen], "{what}");
            let [first, second, third] = lines.as_slice() else { panic!("{what}: {lines:?}") };
            assert_eq!(first.first() != first.last(), open_ends, "{what}: {first:?}");
            assert_eq!(second.first(), second.last(), "{what}");
            assert_eq!(second, third, "{what}");
        }
    }

    let mut mixed = doc_with(|d| {
        let mut path = paths[0].clone();
        path.subpaths.extend(paths[1].subpaths.iter().cloned());
        let member = Node::path(d.alloc_id(), path, Appearance::default());
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        group.appearance = both.clone().into();
        vec![group]
    });
    mixed.setup.dont_fill_open_paths = true;
    let out = plot(&mixed, &opts(&mixed));
    let lines = polylines_of(&text(&out));
    assert_eq!(out.pens, [[255, 0, 0]]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines.iter().filter(|line| line.first() != line.last()).count(), 1, "{lines:?}");

    // A fill of the open part alone: the stroke draws both parts, and the fill the open one closed.
    mixed.setup.dont_fill_open_paths = false;
    let parts = vectorcraft_doc::Effect { id: vectorcraft_doc::open_fills::OPEN_PARTS.into(), params: Default::default(), visible: true };
    let layer = mixed.layers[0].id;
    let group = mixed.node(layer).unwrap().children().unwrap()[0].id;
    mixed.node_mut(group).unwrap().appearance.fill_mut().unwrap().effects.push(parts);
    let out = plot(&mixed, &opts(&mixed));
    let lines = polylines_of(&text(&out));
    assert_eq!(out.pens.len(), 2, "{:?}", out.pens);
    let open = |line: &Vec<_>| line.first() != line.last();
    assert_eq!(lines.iter().map(|line| (line.len(), open(line))).filter(|(_, open)| *open).collect::<Vec<_>>(), [(3, true)], "{lines:?}");
    assert_eq!(lines.len(), 3, "{lines:?}");

    // A fill and two strokes, the upper of which moves its outline: the lower one draws for the fill.
    let mut stacked = both.clone();
    let mut upper = stacked.items.iter().find(|i| !i.is_fill()).unwrap().clone();
    let params = serde_json::json!({ "moveH": 5.0 });
    upper.effects_mut().push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    stacked.items.push(upper);
    let mut moved = both.clone();
    let mut blurred = both;
    for (look, effect, params) in [
        (&mut moved, "distort.transform", serde_json::json!({ "moveH": 5.0 })),
        (&mut blurred, "blur.gaussian", serde_json::json!({ "radius": 2.0 })),
    ] {
        let fill = look.fill_mut().unwrap();
        fill.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
    }
    for (look, drawn, warned) in [(stacked, 2, false), (moved, 2, false), (blurred, 1, true)] {
        let d = doc_with(|d| {
            let member = Node::path(d.alloc_id(), rect(40.0, 10.0, 60.0, 30.0), Appearance::default());
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
            group.appearance = look.into();
            vec![group]
        });
        let out = plot(&d, &opts(&d));
        assert_eq!(polylines_of(&text(&out)).len(), drawn, "{}", text(&out));
        assert_eq!(out.warnings.iter().any(|w| w == RASTER_FX), warned, "{:?}", out.warnings);
    }
}

/// Round Corners on the upper of two strokes changes the outline of a square member and leaves a line
/// and a member of two lines as they are: the lower stroke draws the square alone.
#[test]
fn an_effect_that_changes_one_member_leaves_the_outlines_of_the_others_drawn_once() {
    let mut two = line((10.0, 60.0), (90.0, 60.0));
    two.subpaths.extend(line((10.0, 70.0), (90.0, 70.0)).subpaths);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), 1.0);
    let mut upper = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 255, 0)), 1.0);
    let params = serde_json::json!({ "radius": 5.0 });
    upper.stroke_mut().unwrap().effects.push(vectorcraft_doc::Effect { id: "stylize.roundCorners".into(), params, visible: true });
    look.items.extend(upper.items.into_iter().filter(|i| !i.is_fill()));
    let d = doc_with(|d| {
        let members = [rect(10.0, 10.0, 40.0, 40.0), line((10.0, 50.0), (90.0, 50.0)), two];
        let members = members.map(|p| Arc::new(Node::path(d.alloc_id(), p, Appearance::default())));
        let mut group = Node::group(d.alloc_id(), members.to_vec());
        group.appearance = look.into();
        vec![group]
    });
    let out = plot(&d, &opts(&d));
    let lines = polylines_of(&text(&out));
    assert_eq!(out.pens, [[255, 0, 0], [0, 255, 0]]);
    // The first pen draws the square, and the second the rounded square and the three lines.
    assert_eq!(lines.iter().map(|l| l.len() == 2).collect::<Vec<_>>(), [false, false, true, true, true], "{lines:?}");
}

/// Two equal strokes of a clip group that holds only its clipping path draw the outline of that path once.
#[test]
fn equal_strokes_of_a_group_that_holds_only_its_clipping_path_draw_once() {
    for strokes in [1, 2] {
        let d = doc_with(|d| {
            let clip = Node::path(d.alloc_id(), rect(10.0, 10.0, 40.0, 40.0), Appearance::default());
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
            group.set_clips(true);
            let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let stroke = look.items.iter().find(|i| !i.is_fill()).unwrap();
            group.appearance.items.extend(std::iter::repeat_n(stroke.clone(), strokes));
            vec![group]
        });
        let out = plot(&d, &opts(&d));
        assert_eq!(polylines_of(&text(&out)).len(), 1, "{strokes} strokes: {}", text(&out));
    }
}

/// The comparison of outlines stops after 100 different ones: two equal strokes left after that are both
/// drawn, with a warning.
#[test]
fn the_outline_comparison_limit_warns_when_two_pieces_are_left() {
    for (count, warned, drawn) in [(102, true, 102), (3, false, 2)] {
        let d = doc_with(|d| {
            let member = Node::path(d.alloc_id(), rect(10.0, 10.0, 20.0, 20.0), Appearance::default());
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
            let look = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 0)), 1.0);
            let stroke = look.items.iter().find(|i| !i.is_fill()).unwrap();
            // The two matching strokes sit below the moved strokes, which are compared first.
            for i in 0..count {
                let mut stroke = stroke.clone();
                if i >= 2 {
                    let params = serde_json::json!({ "moveH": i });
                    stroke.effects_mut().push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
                }
                group.appearance.items.push(stroke);
            }
            vec![group]
        });
        let out = plot(&d, &opts(&d));
        assert_eq!(out.warnings.iter().any(|w| w == OUTLINE_WORK), warned, "{count} strokes: {:?}", out.warnings);
        assert_eq!(polylines_of(&text(&out)).len(), drawn, "{count} strokes");
    }
}

/// Measuring the shadows in nested instances that each change their art copies the art of up to 100,000
/// objects. Past that, the art is measured as the symbols have it.
#[test]
fn measuring_shadows_in_changed_symbols_copies_a_limited_amount_of_art() {
    let shadow = || vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({ "x": 20.0, "y": 0.0, "blur": 0.0 }),
        visible: true,
    };
    let instance = |of: usize| {
        let mut n = Node::new(vectorcraft_doc::NodeId(901), NodeKind::SymbolInstance { symbol: format!("s{of}"), xf: Affine::IDENTITY });
        n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() });
        n
    };
    let mut d = doc_with(|_| vec![instance(1)]);
    for i in 1..9 {
        let art = if i == 8 {
            let mut n = filled(&mut Document::new(200.0, 100.0), rect(-35.0, 40.0, -25.0, 50.0), Color::BLACK);
            n.appearance.effects.push(shadow());
            n
        } else {
            Node::group(vectorcraft_doc::NodeId(900), (0..8).map(|_| Arc::new(instance(i + 1))).collect())
        };
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: format!("s{i}"), art: Arc::new(art) });
    }
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(shadow());
    let mut walk = Walk::new(&d, d.artboards[0].rect, 0.1);
    walk.node(&d.layers[0], false);
    assert_eq!(walk.copies_left.get(), 0);
    assert_eq!(walk.warnings, [RASTER_FX]);
    assert!(walk.runs.is_empty());
}

/// Looking at whether the shadow of a stroke off the artboard draws, to measure how far a shadow around
/// it can fall, takes nothing from what the plot may look at.
#[test]
fn measuring_a_shadow_off_the_artboard_takes_nothing_from_what_the_plot_may_look_at() {
    let shadow = || vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({ "x": 10.0, "y": 0.0, "blur": 0.0 }),
        visible: true,
    };
    let mut d = doc_with(|d| {
        let mut n = stroked(d, line((-320.0, 50.0), (-300.0, 50.0)), Color::BLACK);
        let stroke = n.appearance.stroke_mut().unwrap();
        stroke.brush = Some("3 pt. Round".into());
        stroke.effects.push(shadow());
        vec![n]
    });
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(shadow());
    let mut walk = Walk::new(&d, d.artboards[0].rect, 0.1);
    walk.node(&d.layers[0], false);
    assert_eq!(walk.look_left, vectorcraft_effects::MAX_LOOKED_AT);
    assert!(walk.range_walks.look_left < vectorcraft_effects::MAX_LOOKED_AT, "the brushed stroke was looked at");
    assert!(walk.warnings.is_empty(), "{:?}", walk.warnings);
}

/// The opacity mask and the blur of an instance off the artboard, whose symbol's art a Transform
/// effect moves, give their warnings only when that art reaches the artboard.
#[test]
fn a_mask_and_a_blur_on_symbol_art_an_effect_moves_warn_only_when_it_is_plotted() {
    for (moved, plotted) in [(40.0, true), (5.0, false)] {
        let mut art = stroked(&mut Document::new(200.0, 100.0), line((-30.0, 10.0), (-20.0, 10.0)), Color::BLACK);
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({ "moveH": moved }),
            visible: true,
        });
        let d = symbol_doc(art, masked_and_blurred);
        let out = plot(&d, &opts(&d));
        assert_eq!(text(&out).contains("PD"), plotted, "moved {moved}: {}", text(&out));
        assert_warnings(&out, if plotted { &[MASKS, RASTER_FX] } else { &[] }, &format!("moved {moved}"));
    }
}

/// The opacity mask and the blur of a group across the artboard's edge give their warnings only when
/// the clipping mask around it leaves some of it on the artboard.
#[test]
fn a_mask_and_a_blur_in_a_clipping_mask_warn_only_when_art_in_it_is_plotted() {
    for (left, plotted) in [(20.0, true), (300.0, false)] {
        let mut d = doc_with(|d| {
            let clip = Node::path(d.alloc_id(), rect(left, 0.0, 400.0, 100.0), Appearance::default());
            let art = Arc::new(stroked(d, line((100.0, 50.0), (400.0, 50.0)), Color::BLACK));
            let mut group = Node::group(d.alloc_id(), vec![art]);
            masked_and_blurred(&mut group);
            vec![clip, group]
        });
        Arc::make_mut(&mut d.layers[0]).set_clips(true);
        let out = plot(&d, &opts(&d));
        assert_eq!(text(&out).contains("PD"), plotted, "clipped from {left}: {}", text(&out));
        assert_warnings(&out, if plotted { &[MASKS, RASTER_FX] } else { &[] }, &format!("clipped from {left}"));
    }
}

/// A triangular clipping mask can hide a line that lies in the triangle's box. The opacity mask of the
/// line's group then gives no warning, and nor does type that would be drawn as outlines.
#[test]
fn an_opacity_mask_gives_no_warning_where_a_triangle_clips_all_of_its_art() {
    for (y, plotted) in [(20.0, true), (90.0, false)] {
        let mut d = doc_with(|d| {
            let mut triangle = BezPath::new();
            triangle.move_to((20.0, 0.0));
            triangle.line_to((190.0, 0.0));
            triangle.line_to((20.0, 95.0));
            triangle.close_path();
            let clip = Node::path(d.alloc_id(), PathData::from_bezpath(&triangle), Appearance::default());
            let style = CharStyle { size: 10.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
            let type_node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, y), "O", style))));
            let art = stroked(d, line((100.0, y), (120.0, y)), Color::BLACK);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(type_node)]);
            masked_and_blurred(&mut group);
            group.appearance.effects.clear();
            vec![clip, group]
        });
        Arc::make_mut(&mut d.layers[0]).set_clips(true);
        let out = plot(&d, &opts(&d));
        assert_eq!(text(&out).contains("PD"), plotted, "at {y}: {}", text(&out));
        assert_warnings(&out, if plotted { &[MASKS, TEXT_OUTLINES] } else { &[] }, &format!("at {y}"));
    }
}

/// The opacity mask of a line gives no warning when the clipping mask around it leaves less of the line
/// than a plotter unit, which is not written.
#[test]
fn an_opacity_mask_gives_no_warning_where_less_than_a_plotter_unit_is_left_of_its_art() {
    for (right, plotted) in [(50.02, false), (51.0, true)] {
        let mut d = doc_with(|d| {
            let clip = Node::path(d.alloc_id(), rect(50.0, 0.0, 150.0, 100.0), Appearance::default());
            let mut art = stroked(d, line((20.0, 50.0), (right, 50.0)), Color::BLACK);
            masked_and_blurred(&mut art);
            art.appearance.effects.clear();
            vec![clip, art]
        });
        Arc::make_mut(&mut d.layers[0]).set_clips(true);
        let out = plot(&d, &opts(&d));
        assert_eq!(text(&out).contains("PD"), plotted, "to {right}: {}", text(&out));
        assert_warnings(&out, if plotted { &[MASKS] } else { &[] }, &format!("to {right}"));
    }
}

/// A zoom blur of 100 reaches as far past a square as half its diagonal. In a symbol it is measured
/// from the square as large as the instance places it, up to a fifth further: enlarged, enlarged in an
/// instance that is made smaller, and in the center cell of 9-slice guides, which takes all of the
/// stretch.
#[test]
fn a_zoom_blur_in_a_symbol_is_measured_from_the_square_as_placed() {
    let instance = |symbol: &str, scale: f64| {
        Node::new(vectorcraft_doc::NodeId(901), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::scale(scale) })
    };
    for (what, scale, sliced, nested, side) in [
        ("natural size", 1.0, false, None, 20.0),
        ("enlarged", 10.0, false, None, 200.0),
        ("made smaller again", 16.0, false, Some(1.0 / 16.0), 20.0),
        // The guides leave the outer 40 pt on each side as they are, so the center is 120 pt wide.
        ("center cell", 2.0, true, None, 120.0),
    ] {
        let mut d = Document::new(200.0, 100.0);
        let frame = Node::path(d.alloc_id(), rect(0.0, 0.0, 100.0, 100.0), Appearance::default());
        let mut square = filled(&mut d, rect(40.0, 40.0, 60.0, 60.0), Color::BLACK);
        let params = serde_json::json!({ "method": "zoom", "amount": 100.0 });
        square.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.radial".into(), params, visible: true });
        let art = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(square)]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art: Arc::new(art) });
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "outer".into(), art: Arc::new(instance("s", scale)) });
        if sliced {
            d.set_symbol_nine_slice("s", vectorcraft_doc::SymbolNineSlice::new(0.4, 0.4, 0.4, 0.4));
        }
        let walk = Walk::new(&d, d.artboards[0].rect, 0.1);
        let placed = nested.map_or_else(|| instance("s", scale), |outer| instance("outer", outer));
        let reach = walk.inner_effects_reach(&placed, 0, 0);
        let expected = side * std::f64::consts::FRAC_1_SQRT_2;
        assert!((expected - 1e-6..expected * 1.2).contains(&reach), "{what}: {reach}, not {expected}");
    }
}

/// The blurred stroke of a clipping path reaches as far when the path lies above its art.
#[test]
fn the_stroke_of_a_clipping_path_on_top_of_its_art_reaches_as_far() {
    let mut d = Document::new(200.0, 100.0);
    let art = filled(&mut d, rect(0.0, 0.0, 50.0, 50.0), Color::BLACK);
    let mut mask = stroked(&mut d, rect(40.0, 40.0, 60.0, 60.0), Color::BLACK);
    let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true };
    mask.appearance.stroke_mut().unwrap().effects.push(blur);
    mask.set_clipping_path(true);
    let (art, mask) = (Arc::new(art), Arc::new(mask));
    let id = d.alloc_id();
    let walk = Walk::new(&d, d.artboards[0].rect, 0.1);
    let reach = |children: Vec<Arc<Node>>| walk.inner_effects_reach(&Node::new(id, NodeKind::Group { children, clip: true }), 0, 0);
    let (first, on_top) = (reach(vec![mask.clone(), art.clone()]), reach(vec![art, mask]));
    assert!(first > 1.0, "{first}");
    assert!((first - on_top).abs() < 1e-9, "{first} first, {on_top} on top");
}

/// The points of a line shorter than a plotter unit come off the plot's budget, though the line is not
/// kept to be written.
#[test]
fn a_line_shorter_than_a_plotter_unit_takes_its_points_off_the_budget() {
    for (right, kept) in [(50.02, 0), (51.0, 1)] {
        let d = doc_with(|d| vec![stroked(d, line((50.0, 50.0), (right, 50.0)), Color::BLACK)]);
        let mut walk = Walk::new(&d, d.artboards[0].rect, 0.1);
        walk.origin = Some(Point::ZERO);
        walk.node(&d.layers[0], false);
        assert_eq!((walk.runs.len(), walk.points), (kept, 2), "to {right}");
    }
}

/// Changed symbol art that holds more objects than may still be copied is not copied to measure it:
/// the shadow in the symbol's own art counts, and nothing more is copied.
#[test]
fn changed_symbol_art_past_the_limit_on_copies_is_measured_as_the_symbol_has_it() {
    for (left, warned) in [(1, true), (2, false)] {
        let mut square = filled(&mut Document::new(200.0, 100.0), rect(-35.0, 40.0, -25.0, 50.0), Color::BLACK);
        let params = serde_json::json!({ "x": 20.0, "y": 0.0, "blur": 0.0 });
        let shadow = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true };
        square.appearance.effects.push(shadow.clone());
        let mut d = symbol_doc(Node::group(vectorcraft_doc::NodeId(901), vec![Arc::new(square)]), |n| {
            // The instance hides the square, which only a copy of its art shows.
            let change = vectorcraft_doc::SymbolOverride { path: vec![0], opacity: Some(0.0), ..Default::default() };
            n.extras_mut().symbol_overrides.push(change);
        });
        d.symbols[0].dynamic = true;
        Arc::make_mut(&mut d.layers[0]).appearance.effects.push(shadow);
        let mut walk = Walk::new(&d, d.artboards[0].rect, 0.1);
        walk.copies_left.set(left);
        walk.node(&d.layers[0], false);
        assert_eq!(walk.copies_left.get(), 0, "{left} left");
        assert_eq!(walk.warnings.iter().any(|w| w == RASTER_FX), warned, "{left} left: {:?}", walk.warnings);
    }
}

/// A hidden object on the artboard, or one at 0% opacity, does not make the opacity mask and the blur
/// of its group or layer, whose other art lies far off the artboard, give their warnings.
#[test]
fn a_hidden_object_on_the_artboard_gives_no_mask_or_blur_warning() {
    for in_group in [true, false] {
        for (visible, opacity) in [(true, 1.0), (false, 1.0), (true, 0.0)] {
            let context = format!("in a group {in_group}, visible {visible}, opacity {opacity}");
            let mut d = doc_with(|d| {
                let mut on = stroked(d, line((10.0, 50.0), (60.0, 50.0)), Color::BLACK);
                on.visible = visible;
                on.opacity = opacity;
                let off = stroked(d, line((-500.0, 50.0), (-480.0, 50.0)), Color::BLACK);
                if !in_group {
                    return vec![off, on];
                }
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(off), Arc::new(on)]);
                masked_and_blurred(&mut group);
                vec![group]
            });
            if !in_group {
                masked_and_blurred(Arc::make_mut(&mut d.layers[0]));
            }
            let plotted = visible && opacity > 0.0;
            let out = plot(&d, &opts(&d));
            assert_eq!(text(&out).contains("PD"), plotted, "{context}: {}", text(&out));
            assert_warnings(&out, if plotted { &[MASKS, RASTER_FX] } else { &[] }, &context);
        }
    }
}

/// A distorted Repeater that stays live gives its warning only when the clipping mask around it leaves
/// some of its copies on the artboard.
#[test]
fn a_distorted_repeater_in_a_clipping_mask_warns_only_when_copies_are_plotted() {
    use vectorcraft_doc::repeater::BoundaryDistortion;
    let square = |d: &mut Document, side: f64| Arc::new(filled(d, rect(0.0, 0.0, side, side), Color::BLACK));
    for (left, plotted) in [(0.0, true), (300.0, false)] {
        let mut d = doc_with(|d| {
            let clip = Node::path(d.alloc_id(), rect(left, 0.0, left + 100.0, 100.0), Appearance::default());
            let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![square(d, 10.0)], square(d, 60.0));
            let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.distorted = true;
            let effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveH": 5 }), visible: true }];
            grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
            vec![clip, Node::new(d.alloc_id(), NodeKind::Repeat(spec))]
        });
        Arc::make_mut(&mut d.layers[0]).set_clips(true);
        // The walk by itself: an export bakes the distortion of a Repeater this small first.
        let mut walk = Walk::new(&d, d.artboards[0].rect, 0.1);
        walk.node(&d.layers[0], false);
        assert_eq!(!walk.runs.is_empty(), plotted, "clipped from {left}");
        let expected: &[&str] = if plotted { &[vectorcraft_effects::REPEATER_UNDISTORTED] } else { &[] };
        assert_eq!(walk.warnings, expected, "clipped from {left}");
    }
}

/// Distorted Repeater of a square of 10 pt in a square boundary of 60 pt, whose copies move by 5 pt.
fn moved_copies(d: &mut Document) -> Node {
    let tile = Arc::new(filled(d, rect(0.0, 0.0, 10.0, 10.0), Color::BLACK));
    let boundary = Arc::new(filled(d, rect(0.0, 0.0, 60.0, 60.0), Color::BLACK));
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![tile], boundary);
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    let effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveH": 5 }), visible: true }];
    grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
    Node::new(d.alloc_id(), NodeKind::Repeat(spec))
}

/// A Pathfinder group over an instance of the symbol `Copies`, a distorted Repeater ([`moved_copies`]).
fn group_over_copies() -> Document {
    let mut d = doc_with(|d| {
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Copies".into(), xf: Affine::IDENTITY });
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        vec![group]
    });
    let art = Arc::new(moved_copies(&mut d));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Copies".into(), art });
    d
}

/// Of the plots of a region with a group that keeps its effects, one with other art and an empty one, only the
/// first warns of effects that combine the members. The second one warns too when an effect can move art.
#[test]
fn a_plot_warns_of_a_kept_group_effect_only_when_its_region_can_show_the_group() {
    for (moves, warns) in [(false, [true, false, false]), (true, [true, true, false])] {
        let mut d = group_over_copies();
        if moves {
            let group = d.layers[0].children().unwrap()[0].id;
            let params = serde_json::json!({ "moveH": 5 });
            let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
            d.node_mut(group).unwrap().appearance.effects.push(effect);
        }
        let beside = filled(&mut d, rect(130.0, 10.0, 150.0, 30.0), Color::BLACK);
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, beside).unwrap();
        let regions = [(0.0, 0.0), (120.0, 0.0), (0.0, 200.0)].map(|(x, y)| Rect::new(x, y, x + 80.0, y + 100.0));
        let plots = vectorcraft_effects::with_repeater_allowance(0, || export_regions(&d, &opts(&d), &regions)).unwrap();
        let warned: Vec<bool> = plots.iter().map(|out| out.warnings.iter().any(|w| w == vectorcraft_effects::GROUP_EFFECTS_LEFT_OUT)).collect();
        assert_eq!(plots.iter().map(|out| out.empty).collect::<Vec<_>>(), [false, false, true], "moves: {moves}");
        assert_eq!(warned, warns, "moves: {moves}");
    }
}

/// The effects of a member of a blend and of a clipping path count for the object that holds them. Those of a
/// member of a group and of a clipped member do not, as a plot draws these members as objects of their own.
#[test]
fn kept_effects_count_for_a_blend_and_a_clip_group_that_hold_them() {
    let mut d = Document::new(200.0, 100.0);
    let plain = filled(&mut d, rect(30.0, 10.0, 40.0, 20.0), Color::BLACK);
    let member = filled(&mut d, rect(10.0, 10.0, 20.0, 20.0), Color::BLACK);
    let mut combined = Node::group(d.alloc_id(), vec![Arc::new(member)]);
    combined.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let mut group = |members: [&Node; 2], clips: bool| {
        let mut group = Node::group(d.alloc_id(), members.map(|n| Arc::new(n.clone())).to_vec());
        group.set_clips(clips);
        group
    };
    let clipped_by_it = group([&combined, &plain], true);
    let clips_it = group([&plain, &combined], true);
    let around_it = group([&combined, &plain], false);
    let blend = blend_of(&mut d, vec![combined, plain], 1);
    assert_eq!([&blend, &clipped_by_it, &clips_it, &around_it].map(keeps_effects), [true, true, false, false]);
}

/// A kept effect that moves art counts for the plots of all regions, also deep in a layer. One that combines
/// the members where they are, and one of a hidden group, do not. A hidden key of a blend counts, as it shows
/// in the steps.
#[test]
fn a_kept_effect_that_moves_art_is_told_from_one_that_combines_it() {
    let holds = |id: &str, visible: bool, in_blend: bool| {
        let d = doc_with(|d| {
            let member = filled(d, rect(10.0, 10.0, 20.0, 20.0), Color::BLACK);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
            group.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({}), visible: true });
            assert!(keeps_effects(&group), "{id}");
            group.visible = visible;
            if in_blend {
                let key = filled(d, rect(30.0, 10.0, 40.0, 20.0), Color::BLACK);
                return vec![blend_of(d, vec![group, key], 1)];
            }
            vec![Node::group(d.alloc_id(), vec![Arc::new(group)])]
        });
        holds_moving_effect(&d.layers, false)
    };
    let found = [holds("distort.transform", true, false), holds("pathfinder.add", true, false), holds("distort.transform", false, false)];
    assert_eq!(found, [true, false, false]);
    assert_eq!([holds("distort.transform", false, true), holds("pathfinder.add", false, true)], [true, false], "a hidden key");
}

/// A plot makes nothing of the art in opacity masks, which it leaves out: a group whose effect would move a
/// distorted Repeater in the mask of a member takes no more work than one with an empty mask.
#[test]
fn the_repeater_in_an_opacity_mask_takes_no_work_from_a_plot() {
    const ROOM: usize = 1_000_000;
    let plotted = |repeater: bool| {
        let d = doc_with(|d| {
            let art = if repeater { moved_copies(d) } else { Node::group(d.alloc_id(), vec![]) };
            let mut member = filled(d, rect(20.0, 20.0, 40.0, 40.0), Color::BLACK);
            member.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
            let params = serde_json::json!({ "moveV": 5 });
            group.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            vec![group]
        });
        let mut left = ROOM;
        let (out, _) = vectorcraft_doc::live::with_placement_work(&mut left, || (plot(&d, &opts(&d)), 0)).unwrap();
        assert_warnings(&out, &[MASKS], if repeater { "a Repeater" } else { "an empty mask" });
        (text(&out), ROOM - left)
    };
    let (lines, work) = plotted(false);
    assert_eq!(polylines_of(&lines).len(), 1, "{lines}");
    assert_eq!(plotted(true), (lines, work));
}

/// Masks whose art is made when it is drawn get empty art that hides nothing, in groups, layers and
/// symbols. A mask of plain paths stays as it is.
#[test]
fn masks_with_live_art_are_emptied_for_a_plot() {
    let masked = |d: &mut Document, art: Node| {
        let mut n = filled(d, rect(20.0, 20.0, 40.0, 40.0), Color::BLACK);
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        n
    };
    let plain = doc_with(|d| {
        let art = filled(d, rect(0.0, 0.0, 30.0, 30.0), Color::WHITE);
        vec![masked(d, art)]
    });
    assert!(left_out::document_without_made_masks(&plain).is_none());

    let mut live = plain;
    let copies = moved_copies(&mut live);
    let member = Arc::new(masked(&mut live, copies.clone()));
    let group = Node::group(live.alloc_id(), vec![member.clone()]);
    let layer = live.layers[0].id;
    live.insert(Some(layer), usize::MAX, group).unwrap();
    live.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Masked".into(), art: member });
    Arc::make_mut(&mut live.layers[0]).extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(copies, true)));
    let out = left_out::document_without_made_masks(&live).unwrap();
    let mask = |n: &Node| n.extras().mask.as_ref().map(|m| (m.clip, m.art.children().map(Vec::len)));
    let emptied = Some((false, Some(0)));
    let shapes = out.layers[0].children().unwrap();
    assert_eq!(mask(&shapes[0]), Some((true, None)), "a mask of one path");
    assert_eq!(mask(&shapes[1].children().unwrap()[0]), emptied, "in a group");
    assert_eq!([mask(&out.layers[0]), mask(&out.symbols[0].art)], [emptied, emptied], "on a layer and in a symbol");
}

/// A mask of a plain path is emptied when a geometry effect is on the path, its fill or its stroke, and stays
/// when that effect is hidden.
#[test]
fn a_mask_with_a_geometry_effect_on_a_fill_or_stroke_is_emptied_for_a_plot() {
    for place in ["the object", "the fill", "the stroke"] {
        for visible in [true, false] {
            let d = doc_with(|d| {
                let mut art = filled(d, rect(0.0, 0.0, 30.0, 30.0), Color::WHITE);
                art.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0).into();
                let effects = match place {
                    "the object" => &mut art.appearance.effects,
                    "the fill" => &mut art.appearance.fill_mut().unwrap().effects,
                    _ => &mut art.appearance.stroke_mut().unwrap().effects,
                };
                effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({ "copies": 3 }), visible });
                let mut n = filled(d, rect(20.0, 20.0, 40.0, 40.0), Color::BLACK);
                n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
                vec![n]
            });
            let out = left_out::document_without_made_masks(&d);
            let members = out.as_ref().map(|out| {
                let n = &out.layers[0].children().unwrap()[0];
                n.extras().mask.as_ref().unwrap().art.children().map(Vec::len)
            });
            assert_eq!(members, visible.then_some(Some(0)), "{place}, visible: {visible}");
        }
    }
}

/// A Pathfinder group whose effect would take in more copies of a distorted Repeater, in the art of an
/// instance, than one export may make is plotted without its effect, with a warning.
#[test]
fn a_pathfinder_group_over_an_instance_whose_repeater_does_not_fit_warns() {
    let d = group_over_copies();
    for (limit, warned) in [(0, true), (vectorcraft_doc::live::MAX_GENERATED, false)] {
        let out = vectorcraft_effects::with_repeater_allowance(limit, || plot(&d, &opts(&d)));
        assert!(text(&out).contains("PD"), "room for {limit}: {}", text(&out));
        let left_out = out.warnings.iter().any(|w| w == vectorcraft_effects::GROUP_EFFECTS_LEFT_OUT);
        assert_eq!(left_out, warned, "room for {limit}: {:?}", out.warnings);
    }
}

/// Area type past the plotter's range in a frame above the region asked for hangs left of that
/// frame, so none of it is cut off: there is no warning, alone and in a group and a symbol.
#[test]
fn type_past_the_plotter_range_that_hangs_away_from_the_region_gives_no_warning() {
    for holder in ["type", "group", "symbol"] {
        let frame = shapes::rectangle(Rect::new(650_060.0, -60.0, 650_160.0, -10.0));
        let d = type_in(holder, vectorcraft_doc::TextKind::Area { frame }, -60.0);
        let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 700_000.0, 100.0), ..HpglOptions::default() });
        assert!(out.warnings.is_empty(), "{holder}: {:?}", out.warnings);
        assert_eq!(text(&out), "IN;PU;SP0;", "{holder}");
    }
}

/// Symbols and live art placed only to measure the type in them past the plotter's range take nothing
/// from the plot's limits, plot nothing and leave its other warnings as they are.
#[test]
fn measuring_type_past_the_plotter_range_takes_nothing_from_the_plot() {
    for (holder, top, reaches) in [("symbol", -60.0, false), ("symbol", 10.0, true), ("intertwine", -60.0, false), ("intertwine", 10.0, true)] {
        let context = format!("{holder}, top {top}");
        // Above the region asked for, or right of it.
        let left = if reaches { 700_010.0 } else { 650_060.0 };
        let frame = shapes::rectangle(Rect::new(left, top, left + 100.0, top + 50.0));
        let d = type_in(holder, vectorcraft_doc::TextKind::Area { frame }, -60.0);
        let object = d.layers[0].children().unwrap()[0].clone();
        let region = Rect::new(0.0, 0.0, 700_000.0, 100.0);
        let mut walk = Walk::new(&d, Rect::new(0.0, 0.0, 590_000.0, 100.0), 0.1);
        walk.range = Some((Rect::new(-590_000.0, -590_000.0, 590_000.0, 590_000.0), region));
        walk.asked = Region::new(vec![corners(region)], FillRule::NonZero);
        let spent = |w: &Walk| (w.symbol_nodes, w.generated, w.clip_tests, w.look_left, w.points);
        let before = spent(&walk);
        walk.node(&object, false);
        assert_eq!(spent(&walk), before, "{context}");
        assert!(walk.runs.is_empty() && !walk.range_walking, "{context}");
        let measured = if holder == "symbol" { walk.range_walks.symbol_nodes } else { walk.range_walks.generated };
        assert!(measured > 0, "{context}: its art was made to be measured");
        let expected: &[&str] = if reaches { &[OUT_OF_RANGE] } else { &[] };
        assert_eq!(walk.warnings, expected, "{context}");
    }
}

/// Type and paths past the plotter's range on the region asked for are cut off with a warning when
/// they paint, and give none when their fills and strokes paint nothing: type that hangs onto the
/// region, type whose frame lies on it, and a path on it, each alone, in a group and in a symbol.
#[test]
fn art_that_paints_nothing_past_the_plotter_range_gives_no_warning() {
    let hanging = Rect::new(700_010.0, 10.0, 700_100.0, 60.0);
    let inside = Rect::new(690_000.0, 10.0, 690_090.0, 60.0);
    for holder in ["type", "group", "symbol"] {
        for (what, painted) in [("hanging", true), ("hanging", false), ("inside", true), ("inside", false), ("path", true), ("path", false)] {
            let (frame, indent) = if what == "hanging" { (hanging, -60.0) } else { (inside, 0.0) };
            let mut d = type_in(holder, vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) }, indent);
            let change = |n: &mut Node| {
                if what == "path" {
                    let fill = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
                    *n = Node::path(n.id, shapes::rectangle(inside), Appearance::basic(fill, Paint::None, 0.0));
                } else if let NodeKind::Text(t) = &mut n.kind
                    && !painted
                {
                    t.runs.iter_mut().for_each(|r| (r.style.fill, r.style.stroke) = (Paint::None, Paint::None));
                }
            };
            if holder == "symbol" {
                change(Arc::make_mut(&mut d.symbols[0].art));
            } else {
                let mut n = Arc::make_mut(&mut d.layers[0]).children_mut().and_then(|c| c.last_mut()).map(Arc::make_mut).expect("art");
                if holder == "group" {
                    n = n.children_mut().and_then(|c| c.last_mut()).map(Arc::make_mut).expect("a member");
                }
                change(n);
            }
            let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 700_000.0, 100.0), ..HpglOptions::default() });
            let warnings: &[&str] = if painted { &[OUT_OF_RANGE] } else { &[] };
            assert_eq!(out.warnings, warnings, "{holder}, {what}, painted: {painted}");
            assert_eq!(text(&out), "IN;PU;SP0;", "{holder}, {what}, painted: {painted}");
        }
    }
}

/// An image on the region asked for past the plotter's range is left out with the warning that any
/// image gives, alone, in a group and in a symbol, and a path that shows only the white background
/// of its Rasterize effect with the warning of raster effects. Off that region they give none.
#[test]
fn art_without_lines_past_the_plotter_range_is_left_out_with_its_warning() {
    let backed = |x: f64| {
        let mut n = Node::path(vectorcraft_doc::NodeId(900), rect(x, 20.0, x + 20.0, 30.0), Appearance::basic(Paint::None, Paint::None, 0.0));
        let params = serde_json::json!({"background": "white"});
        n.appearance.effects.push(vectorcraft_doc::Effect { id: vectorcraft_effects::RASTERIZE.into(), params, visible: true });
        n
    };
    let image = |x: f64| {
        let image = vectorcraft_doc::ImageObject {
            key: "raster-1".into(),
            width: 4,
            height: 2,
            xf: Affine::translate((x, 20.0)) * Affine::scale(5.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        Node::new(vectorcraft_doc::NodeId(900), NodeKind::Image(Box::new(image)))
    };
    let (on, off) = (690_000.0, 700_100.0);
    for (art, x, warnings) in [(image(on), on, &[IMAGES][..]), (image(off), off, &[]), (backed(on), on, &[RASTER_FX]), (backed(off), off, &[])] {
        let alone = doc_with(|_| vec![art.clone()]);
        let group = doc_with(|d| vec![Node::group(d.alloc_id(), vec![Arc::new(art.clone())])]);
        for (holder, d) in [("alone", alone), ("group", group), ("symbol", symbol_doc(art, |_| {}))] {
            let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 700_000.0, 100.0), ..HpglOptions::default() });
            assert_eq!(out.warnings, warnings, "{holder} at {x}");
            assert_eq!(text(&out), "IN;PU;SP0;", "{holder} at {x}");
        }
    }
}

/// Walking art that is not plotted, to see whether it crosses the region past the plotter's range,
/// spends none of the objects that plotted symbol art may hold.
#[test]
fn art_walked_for_the_range_warning_leaves_the_plots_limits_alone() {
    let frame = shapes::rectangle(Rect::new(700_010.0, 120.0, 700_100.0, 170.0));
    let mut d = type_in("symbol", vectorcraft_doc::TextKind::Area { frame }, -60.0);
    let art = stroked(&mut d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "plotted".into(), art: Arc::new(art) });
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "plotted".into(), xf: Affine::IDENTITY })).unwrap();
    // Room for the one object of the plotted symbol.
    crate::expansion_test::with_used(vectorcraft_doc::MAX_SYMBOL_NODES - 1, || {
        let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 700_000.0, 100.0), ..HpglOptions::default() });
        assert!(text(&out).contains("PD"), "{}", text(&out));
        assert!(!out.warnings.iter().any(|w| w == SYMBOLS_LEFT_OUT || w == OUT_OF_RANGE), "{:?}", out.warnings);
    });
}

#[test]
fn an_empty_or_zero_length_plot_has_no_moves() {
    let empty = Document::new(200.0, 100.0);
    assert_eq!(text(&plot(&empty, &opts(&empty))), "IN;PU;SP0;");
    let d =
        doc_with(|d| vec![stroked(d, line((10.0, 10.0), (10.0, 10.0)), Color::BLACK), stroked(d, line((10.0, 10.0), (10.01, 10.0)), Color::BLACK)]);
    assert_eq!(text(&plot(&d, &opts(&d))), "IN;PU;SP0;");
    let bad = HpglOptions { region: Rect::new(0.0, 0.0, 0.0, 10.0), ..HpglOptions::default() };
    assert_eq!(export(&d, &bad).err().as_deref(), Some("the export region is empty"));
    let nan = HpglOptions { region: Rect::new(0.0, 0.0, f64::NAN, 10.0), ..HpglOptions::default() };
    assert!(export(&d, &nan).is_err());
}

/// A tolerance outside its range and a pen table of more than 255 pens are errors, not changed.
#[test]
fn bad_options_are_errors() {
    let d = three();
    for tolerance in [0.0, 0.009, 10.01, f64::NAN, f64::INFINITY] {
        let o = HpglOptions { tolerance, ..opts(&d) };
        assert_eq!(export(&d, &o).err().as_deref(), Some("the curve tolerance must be from 0.01 to 10 points"), "{tolerance}");
    }
    for tolerance in [0.01, 10.0] {
        assert!(export(&d, &HpglOptions { tolerance, ..opts(&d) }).is_ok(), "{tolerance}");
    }
    let o = HpglOptions { pens: vec![[0, 0, 0]; MAX_PENS + 1], ..opts(&d) };
    assert_eq!(export(&d, &o).err().as_deref(), Some("the pen table holds more than 255 pens"));
    assert!(export(&d, &HpglOptions { pens: vec![[0, 0, 0]; MAX_PENS], ..opts(&d) }).is_ok());
}

#[test]
fn art_past_the_plotter_range_is_cut_off() {
    let d = doc_with(|d| vec![stroked(d, line((0.0, 50.0), (1e9, 50.0)), Color::BLACK)]);
    let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 1e9, 100.0), ..HpglOptions::default() });
    assert!(out.warnings.iter().any(|w| w == OUT_OF_RANGE), "{:?}", out.warnings);
    assert_eq!(text(&out), format!("IN;PU;SP1;PU0,706;PD{MAX_COORD},706;PU;SP0;"));
    // Art past the range but off the region asked for would be cut off anyway: no warning.
    let d = doc_with(|d| vec![stroked(d, line((-1e9, 50.0), (10.0, 50.0)), Color::BLACK)]);
    let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 1e9, 100.0), ..HpglOptions::default() });
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(text(&out), "IN;PU;SP1;PU0,706;PD141,706;PU;SP0;");
}

/// HP-GL past 16-bit coordinates is written as it is, with a warning; HP-GL/2 gets none.
#[test]
fn hpgl_past_16_bit_coordinates_warns() {
    let region = Rect::new(-2400.0, 0.0, 2400.0, 100.0);
    // Past 32,767 from the bottom-left corner, within the range from the center.
    let d = doc_with(|d| vec![stroked(d, line((-2000.0, 50.0), (2000.0, 50.0)), Color::BLACK)]);
    let out = plot(&d, &HpglOptions { region, ..HpglOptions::default() });
    assert_eq!(out.warnings, [PAST_CLASSIC_RANGE]);
    assert_eq!(text(&out), "IN;PU;SP1;PU5644,706;PD62089,706;PU;SP0;");
    let out = plot(&d, &HpglOptions { region, origin: Origin::Center, ..HpglOptions::default() });
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(text(&out), "IN;PU;SP1;PU-28222,0;PD28222,0;PU;SP0;");
    // Past −32,768 and 32,767 from the center.
    let d = doc_with(|d| vec![stroked(d, line((-2400.0, 50.0), (2400.0, 50.0)), Color::BLACK)]);
    let out = plot(&d, &HpglOptions { region, origin: Origin::Center, ..HpglOptions::default() });
    assert_eq!(out.warnings, [PAST_CLASSIC_RANGE]);
    assert_eq!(text(&out), "IN;PU;SP1;PU-33867,0;PD33867,0;PU;SP0;");
    let out = plot(&d, &HpglOptions { region, origin: Origin::Center, version: Version::Hpgl2, ..HpglOptions::default() });
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn a_plot_stops_at_its_point_budget() {
    let d = doc_with(|d| (0..MAX_POINTS / 4).map(|i| stroked(d, rect(1.0, 1.0, 2.0 + (i % 50) as f64, 3.0), Color::BLACK)).collect());
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == TOO_MANY_POINTS), "{:?}", out.warnings);
    assert!(text(&out).matches("PU").count() <= MAX_POINTS / 5 + 3);
}

/// The points a plain plot moves through.
fn moves(t: &str) -> usize {
    t.split_terminator(';')
        .filter(|i| i.starts_with("PU") || i.starts_with("PD"))
        .map(|i| i[2..].split(',').filter(|v| !v.is_empty()).count() / 2)
        .sum()
}

#[test]
fn one_path_longer_than_the_budget_is_cut_at_it() {
    let d = doc_with(|d| {
        let mut bp = BezPath::new();
        bp.move_to((1.0, 1.0));
        for i in 0..MAX_POINTS + 10 {
            bp.line_to((if i % 2 == 0 { 2.0 } else { 1.0 }, 1.0 + (i % 50) as f64));
        }
        vec![stroked(d, PathData::from_bezpath(&bp), Color::BLACK)]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == TOO_MANY_POINTS), "{:?}", out.warnings);
    let n = moves(&text(&out));
    assert!(n > 2 && n <= MAX_POINTS, "{n}");
}

/// A path whose flattening stops at the budget while its moves so far lie off the artboard: the
/// rest, over the artboard, is left out with a warning.
#[test]
fn a_path_cut_short_by_the_budget_warns() {
    let d = doc_with(|d| {
        let mut bp = BezPath::new();
        bp.move_to((-50.0, 10.0));
        for i in 0..MAX_POINTS * 4 + 10 {
            bp.line_to((if i % 2 == 0 { -40.0 } else { -50.0 }, 10.0));
        }
        bp.line_to((50.0, 50.0));
        bp.line_to((60.0, 50.0));
        vec![stroked(d, PathData::from_bezpath(&bp), Color::BLACK)]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == TOO_MANY_POINTS), "{:?}", out.warnings);
}

/// A filled path cut short by the budget is not closed: the move from where it stopped back to its
/// start is not on its outline. Only its first move, along y = 50 off the artboard's left edge,
/// is drawn.
#[test]
fn a_filled_path_cut_short_stays_open() {
    let d = doc_with(|d| {
        let mut bp = BezPath::new();
        bp.move_to((10.0, 50.0));
        bp.line_to((-40.0, 50.0));
        for i in 0..MAX_POINTS * 4 + 10 {
            bp.line_to((if i % 2 == 0 { -40.0 } else { -50.0 }, 10.0));
        }
        vec![filled(d, PathData::from_bezpath(&bp), Color::BLACK)]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == TOO_MANY_POINTS), "{:?}", out.warnings);
    assert_eq!(text(&out), "IN;PU;SP1;PU141,706;PD0,706;PU;SP0;");
}

/// A blend's steps that its bent spine turns onto the region plotted are drawn, although its keys
/// and spine lie off it.
#[test]
fn blend_steps_a_spine_turns_onto_the_region_are_drawn() {
    let d = doc_with(|d| {
        let keys =
            vec![stroked(d, line((-400.0, -200.0), (200.0, -200.0)), Color::BLACK), stroked(d, line((-560.0, -60.0), (40.0, -60.0)), Color::BLACK)];
        let mut spine = BezPath::new();
        spine.move_to((-100.0, -200.0));
        spine.quad_to((-100.0, -60.0), (-260.0, -60.0));
        let spec = vectorcraft_doc::BlendSpec {
            spacing: vectorcraft_doc::BlendSpacing::Steps(20),
            spine: Some(PathData::from_bezpath(&spine)),
            orientation: vectorcraft_doc::BlendOrientation::AlignToPath,
            ..Default::default()
        };
        vec![Node::new(d.alloc_id(), NodeKind::Blend { children: keys.into_iter().map(Arc::new).collect(), spec: Box::new(spec) })]
    });
    // The keys and spine lie above y = -55; the steps turned along the spine cross this area.
    let region = Rect::new(-300.0, 0.0, -200.0, 50.0);
    let t = text(&plot(&d, &HpglOptions { region, ..HpglOptions::default() }));
    assert!(t.contains("PD"), "{t}");
}

/// A closed path that starts on the artboard, leaves it and comes back is one line, with no
/// pen lift where it started.
#[test]
fn a_closed_path_cut_at_the_artboard_is_one_line() {
    let d = doc_with(|d| {
        let mut bp = BezPath::new();
        bp.move_to((150.0, 10.0));
        bp.line_to((250.0, 10.0));
        bp.line_to((250.0, 50.0));
        bp.line_to((150.0, 50.0));
        bp.close_path();
        vec![stroked(d, PathData::from_bezpath(&bp), Color::BLACK)]
    });
    let t = text(&plot(&d, &opts(&d)));
    assert_eq!(t, "IN;PU;SP1;PU2822,706;PD2117,706,2117,1270,2822,1270;PU;SP0;");
}

/// A clipping path that paints is drawn once: where its fill paints (before the art it clips),
/// or where its stroke paints (after it).
#[test]
fn a_clipping_path_is_drawn_where_it_paints() {
    let clip_doc = |fill: Paint, stroke: Paint| {
        doc_with(|d| {
            let clip = Node::path(d.alloc_id(), rect(20.0, 20.0, 40.0, 40.0), Appearance::basic(fill, stroke, 1.0));
            let clipped = stroked(d, line((0.0, 30.0), (200.0, 30.0)), Color::BLACK);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            vec![group]
        })
    };
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let filled = clip_doc(red.clone(), Paint::None);
    assert_eq!(plot(&filled, &opts(&filled)).pens, [[255, 0, 0], [0, 0, 0]]);
    let stroked = clip_doc(Paint::None, red.clone());
    assert_eq!(plot(&stroked, &opts(&stroked)).pens, [[0, 0, 0], [255, 0, 0]]);
    let both = clip_doc(Paint::solid(Color::rgb8(0, 0, 255)), red);
    let out = plot(&both, &opts(&both));
    assert_eq!(out.pens, [[0, 0, 0], [255, 0, 0]], "drawn once, in its stroke's color");
    // Two pen changes, a move to each of the two paths, and the last pen up.
    assert_eq!(text(&out).matches("PU").count(), 5, "{}", text(&out));
    // A stroke at 0% opacity isn't drawn: the clipping path is drawn in its fill, below.
    let faded = doc_with(|d| {
        let mut clip = Node::path(
            d.alloc_id(),
            rect(20.0, 20.0, 40.0, 40.0),
            Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(255, 0, 0)), 1.0),
        );
        for item in &mut clip.appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                s.opacity = 0.0;
            }
        }
        let clipped = Node::path(d.alloc_id(), line((0.0, 30.0), (200.0, 30.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
        if let NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        vec![group]
    });
    assert_eq!(plot(&faded, &opts(&faded)).pens, [[0, 0, 255], [0, 0, 0]]);
    // An open clipping path with a fill and a stroke is drawn closed, as other filled paths are.
    let mut open = BezPath::new();
    open.move_to((20.0, 20.0));
    open.line_to((40.0, 20.0));
    open.line_to((40.0, 40.0));
    let open = PathData::from_bezpath(&open);
    let open_doc = doc_with(|d| {
        let clip = Node::path(d.alloc_id(), open, Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(255, 0, 0)), 1.0));
        let clipped = Node::path(d.alloc_id(), line((0.0, 30.0), (200.0, 30.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
        if let NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        vec![group]
    });
    let t = text(&plot(&open_doc, &opts(&open_doc)));
    assert!(t.ends_with("SP2;PU282,1129;PD564,1129,564,847,282,1129;PU;SP0;"), "{t}");
    // A stroke with a geometry effect of its own is drawn once, over the art it clips, in its color.
    let moved = doc_with(|d| {
        let (blue, red) = (Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(255, 0, 0)));
        let mut clip = Node::path(d.alloc_id(), rect(20.0, 20.0, 40.0, 40.0), Appearance::basic(blue, red, 1.0));
        for item in &mut clip.appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                let params = serde_json::json!({"moveH": 5});
                s.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            }
        }
        let clipped = Node::path(d.alloc_id(), line((0.0, 30.0), (200.0, 30.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
        if let NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        vec![group]
    });
    assert_eq!(plot(&moved, &opts(&moved)).pens, [[0, 0, 0], [255, 0, 0]]);
    // So are the stroke's pieces when an effect around them put them in a group of their own.
    let grouped = |opacity: f32| {
        doc_with(|d| {
            // One path for each, carrying only that fill or stroke.
            let piece = |d: &mut Document, fill: bool| {
                let mut a = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(255, 0, 0)), 1.0);
                a.items.retain(|i| matches!(i, AppearanceItem::Fill(_)) == fill);
                Arc::new(Node::path(d.alloc_id(), rect(20.0, 20.0, 40.0, 40.0), a))
            };
            let (fill, stroke) = (piece(d, true), piece(d, false));
            let mut copies = Node::group(d.alloc_id(), vec![stroke]);
            copies.opacity = opacity;
            let mut clip = Node::group(d.alloc_id(), vec![fill, Arc::new(copies)]);
            clip.extras_mut().clip_pieces = true;
            let black = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let clipped = Node::path(d.alloc_id(), line((0.0, 30.0), (200.0, 30.0)), black);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            vec![group]
        })
    };
    let shown = grouped(1.0);
    assert_eq!(plot(&shown, &opts(&shown)).pens, [[0, 0, 0], [255, 0, 0]]);
    // In a group at 0% opacity they are not drawn, and the clipping path is drawn in its fill.
    let faded = grouped(0.0);
    assert_eq!(plot(&faded, &opts(&faded)).pens, [[0, 0, 255], [0, 0, 0]]);
    // An open clipping path with a fill is drawn closed also where its stroke's effect moved it.
    let open_moved = |fill_opacity: f32| {
        doc_with(|d| {
            let mut open = BezPath::new();
            open.move_to((20.0, 20.0));
            open.line_to((40.0, 20.0));
            open.line_to((40.0, 40.0));
            let a = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(255, 0, 0)), 1.0);
            let mut clip = Node::path(d.alloc_id(), PathData::from_bezpath(&open), a);
            for item in &mut clip.appearance.items {
                match item {
                    AppearanceItem::Fill(f) => f.opacity = fill_opacity,
                    AppearanceItem::Stroke(s) => {
                        let params = serde_json::json!({"moveH": 5});
                        s.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
                    }
                }
            }
            let black = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let clipped = Node::path(d.alloc_id(), line((0.0, 30.0), (200.0, 30.0)), black);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(clipped)]);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            vec![group]
        })
    };
    let filled = open_moved(1.0);
    let t = text(&plot(&filled, &opts(&filled)));
    assert!(t.ends_with("SP2;PU353,1129;PD635,1129,635,847,353,1129;PU;SP0;"), "{t}");
    // A fill at 0% opacity does not close it.
    let unfilled = open_moved(0.0);
    let t = text(&plot(&unfilled, &opts(&unfilled)));
    assert!(t.ends_with("SP2;PU353,1129;PD635,1129,635,847;PU;SP0;"), "{t}");
}

/// A symbol `art` and an instance of it at its place.
fn symbol_doc(art: Node, instance: impl FnOnce(&mut Node)) -> Document {
    let mut d = doc_with(|d| {
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
        instance(&mut n);
        vec![n]
    });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art: Arc::new(art) });
    d
}

/// `p` with a black stroke that a Transform effect copies `copies` times, each 0.1 pt to the right of the
/// one before.
fn copied(d: &mut Document, p: PathData, copies: usize) -> Node {
    let mut n = stroked(d, p, Color::BLACK);
    let params = serde_json::json!({"moveH": 0.1, "copies": copies});
    n.appearance.stroke_mut().unwrap().effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    n
}

/// The copies that effects make in the art of all the instances of a plot count together. An instance
/// whose copies do not fit is drawn without them, with a warning.
#[test]
fn copies_in_symbol_art_stop_at_the_limit() {
    const COPIES: usize = 400;
    // Two instances fit the limit of 1,000 objects.
    for (instances, lines) in [(2, 2 * (COPIES + 1)), (4, 2 * (COPIES + 1) + 2)] {
        let mut d = doc_with(|d| {
            let place = |i: u32| NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::translate((0.0, 20.0 * f64::from(i))) };
            (0..instances).map(|i| Node::new(d.alloc_id(), place(i))).collect()
        });
        let art = copied(&mut d, rect(10.0, 10.0, 20.0, 20.0), COPIES);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art: Arc::new(art) });
        let out = plot(&d, &opts(&d));
        assert_eq!(out.warnings.iter().any(|w| w == vectorcraft_effects::ART_LEFT_OUT), instances == 4, "{:?}", out.warnings);
        assert_eq!(text(&out).matches("PD").count(), lines, "{instances} instances");
    }
}

/// A plot of an instance of a symbol of each of `arts`, in order, and whether it warns of effects that
/// were left out.
fn plot_symbols(d: &mut Document, arts: Vec<Node>) -> (String, bool) {
    let layer = d.layers[0].id;
    for (i, art) in arts.into_iter().enumerate() {
        let (id, name) = (d.alloc_id(), format!("s{i}"));
        d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: name.clone(), xf: Affine::IDENTITY })).unwrap();
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name, art: Arc::new(art) });
    }
    let out = plot(d, &opts(d));
    (text(&out), out.warnings.iter().any(|w| w == vectorcraft_effects::ART_LEFT_OUT))
}

/// Once the copies in the art of a symbol did not fit, an effect in a later symbol that makes no copies
/// still moves its art, and one that makes copies is left out.
#[test]
fn effects_without_copies_apply_in_symbols_after_the_limit() {
    let moved = |x: f64| {
        let mut d = doc_with(|_| vec![]);
        let past = copied(&mut d, rect(10.0, 10.0, 20.0, 20.0), 1_100);
        let mut later = stroked(&mut d, line((x, 50.0), (x + 10.0, 50.0)), Color::BLACK);
        if x == 10.0 {
            let params = serde_json::json!({"moveH": 30.0, "copies": 0});
            later.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        }
        let copies = copied(&mut d, rect(60.0, 10.0, 70.0, 20.0), 5);
        plot_symbols(&mut d, vec![past, later, copies])
    };
    let (plotted, warned) = moved(10.0);
    assert!(warned);
    assert_eq!(plotted.matches("PD").count(), 3, "no copy is drawn: {plotted}");
    assert_eq!((plotted, warned), moved(40.0), "the line is drawn where the effect moves it");
}

/// The copies of a hidden object in the art of a symbol take nothing from what those of the shown
/// objects may make.
#[test]
fn copies_of_hidden_symbol_art_leave_room_for_the_shown() {
    const COPIES: usize = 400;
    let mut d = doc_with(|_| vec![]);
    let hidden = Node { visible: false, ..copied(&mut d, rect(10.0, 40.0, 20.0, 50.0), COPIES) };
    let shown = copied(&mut d, rect(10.0, 10.0, 20.0, 20.0), COPIES);
    let both = Node::group(d.alloc_id(), vec![Arc::new(hidden), Arc::new(shown)]);
    let second = copied(&mut d, rect(60.0, 10.0, 70.0, 20.0), COPIES);
    // The copies of the two shown objects fit the limit of 1,000 objects. Those of all three do not.
    let (plotted, warned) = plot_symbols(&mut d, vec![both, second]);
    assert!(!warned);
    assert_eq!(plotted.matches("PD").count(), 2 * (COPIES + 1));
}

/// Symbols nested more than 8 deep are left out with a warning.
#[test]
fn symbols_nested_too_deep_are_left_out_with_a_warning() {
    let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s9".into(), xf: Affine::IDENTITY })]);
    let art = stroked(&mut d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s0".into(), art: Arc::new(art) });
    for i in 1..10 {
        let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("s{}", i - 1), xf: Affine::IDENTITY });
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: format!("s{i}"), art: Arc::new(inner) });
    }
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == TOO_DEEP), "{:?}", out.warnings);
    assert_eq!(text(&out), "IN;PU;SP0;");
}

#[test]
fn rejected_symbol_keeps_the_budget_for_a_later_fitting_symbol() {
    let mut d = doc_with(|_| vec![]);
    let leaf = stroked(&mut d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK);
    let big = Node::group(d.alloc_id(), vec![Arc::new(leaf.clone()), Arc::new(leaf.clone())]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "big".into(), art: Arc::new(big) });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "small".into(), art: Arc::new(leaf) });
    let mut first = None;
    for name in ["big", "small"] {
        let id = d.alloc_id();
        first.get_or_insert(id);
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })).unwrap();
    }
    let mut expected = d.clone();
    expected.remove(first.unwrap()).unwrap();
    crate::expansion_test::with_used(vectorcraft_doc::MAX_SYMBOL_NODES - 1, || {
        let actual = plot(&d, &opts(&d));
        let control = plot(&expected, &opts(&expected));
        assert!(actual.warnings.iter().any(|w| w == SYMBOLS_LEFT_OUT), "{:?}", actual.warnings);
        assert_ne!(text(&control), "IN;PU;SP0;");
        assert_eq!(text(&actual), text(&control), "HP-GL keeps the later fitting instance");
    });
}

/// A symbol instance stained by its fill draws in the stained color.
#[test]
fn a_stained_symbol_instance_takes_its_stain() {
    let mut d = Document::new(200.0, 100.0);
    let art = stroked(&mut d, rect(10.0, 10.0, 60.0, 40.0), Color::BLACK);
    let d = symbol_doc(art, |n| n.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 1.0).into());
    assert_eq!(plot(&d, &opts(&d)).pens, [[255, 0, 0]]);
}

/// The geometry effects in a symbol's art apply: a line moved 30 pt right by a Transform effect.
#[test]
fn a_symbol_draws_its_art_with_its_effects() {
    let mut d = Document::new(200.0, 100.0);
    let mut art = stroked(&mut d, line((10.0, 10.0), (20.0, 10.0)), Color::BLACK);
    art.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 30.0}),
        visible: true,
    });
    let d = symbol_doc(art, |_| {});
    assert_eq!(text(&plot(&d, &opts(&d))), "IN;PU;SP1;PU564,1270;PD706,1270;PU;SP0;");
}

/// Art an effect moves onto the artboard from off it is drawn, for an instance on its own and
/// one in a group: the bounds that skip art off the artboard don't measure symbol effects.
#[test]
fn symbol_art_an_effect_moves_onto_the_artboard_is_drawn() {
    let mut d = Document::new(200.0, 100.0);
    let mut art = stroked(&mut d, line((-30.0, 10.0), (-20.0, 10.0)), Color::BLACK);
    art.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 40.0}),
        visible: true,
    });
    let alone = symbol_doc(art.clone(), |_| {});
    assert_eq!(text(&plot(&alone, &opts(&alone))), "IN;PU;SP1;PU141,1270;PD282,1270;PU;SP0;");
    let mut grouped = doc_with(|d| {
        let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
        vec![Node::group(d.alloc_id(), vec![Arc::new(n)])]
    });
    grouped.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art: Arc::new(art.clone()) });
    assert_eq!(text(&plot(&grouped, &opts(&grouped))), "IN;PU;SP1;PU141,1270;PD282,1270;PU;SP0;");
    // Other art off the artboard is still skipped: a blend there doesn't spend the live art's
    // limit (1,000 objects in tests) before the blend on the artboard.
    let mut d = doc_with(|d| {
        let off =
            vec![stroked(d, line((-500.0, 10.0), (-500.0, 20.0)), Color::BLACK), stroked(d, line((-400.0, 10.0), (-400.0, 20.0)), Color::BLACK)];
        let on = vec![stroked(d, line((10.0, 10.0), (10.0, 20.0)), Color::BLACK), stroked(d, line((30.0, 10.0), (30.0, 20.0)), Color::BLACK)];
        vec![blend_of(d, off, 1_200), blend_of(d, on, 1)]
    });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "unused".into(), art: Arc::new(art) });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(text(&out).matches("PD").count(), 3, "{}", text(&out));
}

/// A rectangle with `per_side` straight moves along each side.
fn fine_rect(x0: f64, y0: f64, x1: f64, y1: f64, per_side: u32) -> PathData {
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let mut bp = BezPath::new();
    bp.move_to(corners[0]);
    for (k, a) in corners.iter().enumerate() {
        let b = corners[(k + 1) % 4];
        for i in 1..=per_side {
            let t = f64::from(i) / f64::from(per_side);
            bp.line_to((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
        }
    }
    bp.close_path();
    PathData::from_bezpath(&bp)
}

/// Nested clipping masks of 6,000 points each pass the 10,000 points masks may hold together
/// in tests: the inner one is left out with a warning, and the line is cut by the outer one only.
#[test]
fn masks_past_their_point_budget_are_left_out() {
    let d = doc_with(|d| {
        let clip_group = |d: &mut Document, mask: PathData, art: Node| {
            let mask = Node::path(d.alloc_id(), mask, Appearance::basic(Paint::None, Paint::None, 1.0));
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            group
        };
        let across = Node::path(d.alloc_id(), line((0.0, 50.0), (200.0, 50.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        let inner = clip_group(d, fine_rect(50.0, 30.0, 150.0, 70.0, 1500), across);
        vec![clip_group(d, fine_rect(10.0, 10.0, 190.0, 90.0, 1500), inner)]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == MASK_POINTS), "{:?}", out.warnings);
    assert_eq!(text(&out), "IN;PU;SP1;PU141,706;PD2681,706;PU;SP0;");
}

/// A line through the 500 teeth of a comb-shaped mask crosses its edges about 1,000 times, and
/// each piece between crossings is tested against all 2,002 edges: that spends the clipping
/// budget, so the line is drawn whole with a warning.
#[test]
fn a_mask_crossed_many_times_spends_the_clipping_budget() {
    let d = doc_with(|d| {
        let mut pts = vec![];
        for i in 0..500 {
            let x = f64::from(i) * 0.4;
            pts.extend([(x, 20.0), (x + 0.2, 20.0), (x + 0.2, 50.0), (x + 0.4, 50.0)]);
        }
        pts.extend([(200.0, 80.0), (0.0, 80.0)]);
        let mut bp = BezPath::new();
        bp.move_to(pts[0]);
        pts[1..].iter().for_each(|&p| bp.line_to(p));
        bp.close_path();
        let comb = Node::path(d.alloc_id(), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, Paint::None, 1.0));
        let clipped = stroked(d, line((0.5, 35.0), (199.5, 35.0)), Color::BLACK);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(comb), Arc::new(clipped)]);
        if let NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        vec![group]
    });
    let out = plot(&d, &opts(&d));
    assert!(out.warnings.iter().any(|w| w == CLIP_WORK), "{:?}", out.warnings);
    assert_eq!(text(&out).matches("PD").count(), 1, "{}", text(&out));
}

#[test]
fn more_colors_than_pens_share_the_nearest_pen() {
    let d = doc_with(|d| (0..300).map(|i| stroked(d, rect(1.0, 1.0, 5.0, 5.0), Color::rgb8((i % 256) as u8, (i / 256) as u8, 7))).collect());
    let out = plot(&d, &opts(&d));
    assert_eq!(out.pens.len(), MAX_PENS);
    assert!(out.warnings.iter().any(|w| w == MANY_COLORS), "{:?}", out.warnings);
}

#[test]
fn sorting_draws_the_nearest_path_next() {
    let d = doc_with(|d| {
        vec![
            stroked(d, line((150.0, 90.0), (150.0, 80.0)), Color::BLACK),
            stroked(d, line((10.0, 80.0), (10.0, 90.0)), Color::BLACK),
            stroked(d, line((80.0, 90.0), (80.0, 80.0)), Color::BLACK),
        ]
    });
    let unsorted = text(&plot(&d, &opts(&d)));
    assert_eq!(unsorted, "IN;PU;SP1;PU2117,141;PD2117,282;PU141,282;PD141,141;PU1129,141;PD1129,282;PU;SP0;");
    // From the origin: the left line drawn backwards from its lower end, then the middle and the
    // right one from the end the pen is nearest.
    let sorted = text(&plot(&d, &HpglOptions { sort: true, ..opts(&d) }));
    assert_eq!(sorted, "IN;PU;SP1;PU141,141;PD141,282;PU1129,282;PD1129,141;PU2117,141;PD2117,282;PU;SP0;");
}

/// A closed path is as near as its nearest point, and starts there.
#[test]
fn sorting_measures_a_closed_path_by_its_nearest_point() {
    let d = doc_with(|d| vec![stroked(d, rect(40.0, 60.0, 50.0, 70.0), Color::BLACK), stroked(d, rect(10.0, 10.0, 190.0, 90.0), Color::BLACK)]);
    let t = text(&plot(&d, &HpglOptions { sort: true, ..opts(&d) }));
    // The large square's bottom-left corner is nearer the origin than any point of the small one.
    assert_eq!(t, "IN;PU;SP1;PU141,141;PD141,1270,2681,1270,2681,141,141,141;PU564,423;PD564,564,706,564,706,423,564,423;PU;SP0;");
}

#[test]
fn sorting_stops_at_its_budget_and_keeps_every_path() {
    let d = doc_with(|d| (0..600).map(|i| stroked(d, line((1.0 + (i % 100) as f64, 10.0), (1.0 + (i % 100) as f64, 20.0)), Color::BLACK)).collect());
    let out = plot(&d, &HpglOptions { sort: true, ..opts(&d) });
    assert_eq!(out.setting_notes, [UNSORTED]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(text(&out).matches("PD").count(), 600);
}

/// `x` points in plotter units.
fn plu(x: f64) -> i64 {
    (x * 1016.0 / 72.0).round() as i64
}

/// The left edge of each path a plain HP-GL plot draws, in drawing order (plotter units).
fn lefts(out: &HpglOutput) -> Vec<i64> {
    let mut lefts: Vec<i64> = vec![];
    for i in text(out).split_terminator(';') {
        let xs = i.get(2..).unwrap_or_default().split(',').step_by(2).filter(|x| !x.is_empty()).map(|x| x.parse::<i64>().unwrap());
        match i.get(..2) {
            Some("PU") => lefts.extend(xs.min()),
            Some("PD") => {
                if let (Some(l), Some(x)) = (lefts.last_mut(), xs.min()) {
                    *l = (*l).min(x);
                }
            }
            _ => {}
        }
    }
    lefts
}

/// A letter O made as one path: its outline, then its counter.
#[test]
fn inside_first_cuts_a_letters_counter_before_its_outline() {
    let d = doc_with(|d| {
        let mut bp = rect(10.0, 10.0, 60.0, 90.0).to_bezpath();
        bp.extend(shapes::ellipse(Rect::new(25.0, 30.0, 45.0, 70.0)).to_bezpath());
        vec![filled(d, PathData::from_bezpath(&bp), Color::BLACK)]
    });
    assert_eq!(lefts(&plot(&d, &opts(&d))), [plu(10.0), plu(25.0)]);
    assert_eq!(lefts(&plot(&d, &HpglOptions { inside_first: true, ..opts(&d) })), [plu(25.0), plu(10.0)]);
}

/// A part drawn before its two holes: the holes are cut first, nearest first with `sort`.
#[test]
fn a_part_with_two_holes_is_cut_holes_first() {
    let d = doc_with(|d| {
        vec![
            stroked(d, rect(10.0, 10.0, 190.0, 90.0), Color::BLACK),
            stroked(d, shapes::ellipse(Rect::new(160.0, 40.0, 180.0, 60.0)), Color::BLACK),
            stroked(d, shapes::ellipse(Rect::new(20.0, 40.0, 40.0, 60.0)), Color::BLACK),
        ]
    });
    let (part, right, left) = (plu(10.0), plu(160.0), plu(20.0));
    assert_eq!(lefts(&plot(&d, &opts(&d))), [part, right, left]);
    assert_eq!(lefts(&plot(&d, &HpglOptions { inside_first: true, ..opts(&d) })), [right, left, part]);
    // Sorting alone starts at the part's corner, nearest the origin; inside first, the nearest
    // hole comes first, then the other, then the part.
    assert_eq!(lefts(&plot(&d, &HpglOptions { sort: true, ..opts(&d) })), [part, left, right]);
    let both = plot(&d, &HpglOptions { sort: true, inside_first: true, ..opts(&d) });
    assert_eq!(lefts(&both), [left, right, part]);
    assert!(both.warnings.is_empty(), "{:?}", both.warnings);
}

/// Rings inside rings are cut innermost first, and a ring with nothing inside it keeps its place
/// in paint order.
#[test]
fn nested_rings_are_cut_innermost_first() {
    let d = doc_with(|d| {
        vec![
            stroked(d, rect(120.0, 10.0, 190.0, 90.0), Color::BLACK),
            stroked(d, rect(10.0, 10.0, 100.0, 90.0), Color::BLACK),
            stroked(d, rect(20.0, 20.0, 90.0, 80.0), Color::BLACK),
            stroked(d, rect(30.0, 30.0, 80.0, 70.0), Color::BLACK),
        ]
    });
    let out = plot(&d, &HpglOptions { inside_first: true, ..opts(&d) });
    assert_eq!(lefts(&out), [plu(120.0), plu(30.0), plu(20.0), plu(10.0)]);
}

/// Each pen's paths are ordered among themselves: a red square inside a black part is drawn with
/// the red pen, after the black part.
#[test]
fn inside_first_orders_each_pens_paths() {
    let d = doc_with(|d| {
        vec![
            stroked(d, rect(10.0, 10.0, 190.0, 90.0), Color::BLACK),
            stroked(d, rect(20.0, 20.0, 40.0, 40.0), Color::rgb8(255, 0, 0)),
            stroked(d, rect(50.0, 20.0, 70.0, 40.0), Color::BLACK),
        ]
    });
    let out = plot(&d, &HpglOptions { inside_first: true, ..opts(&d) });
    assert_eq!(lefts(&out), [plu(50.0), plu(10.0), plu(20.0)]);
}

/// Finding which of 100 nested rings lie inside which is past the budget: they are drawn in
/// paint order, with a note on the option.
#[test]
fn inside_first_past_its_budget_draws_in_paint_order() {
    let d = doc_with(|d| (0..100).map(|i| stroked(d, rect(1.0 + 0.4 * f64::from(i), 10.0, 199.0, 90.0), Color::BLACK)).collect());
    let out = plot(&d, &HpglOptions { inside_first: true, ..opts(&d) });
    assert_eq!(out.setting_notes, [UNNESTED]);
    let l = lefts(&out);
    assert_eq!(l.len(), 100);
    assert!(l.windows(2).all(|w| w[0] <= w[1]), "{l:?}");
    // With `sort` too, the budget is spent before sorting starts: paint order, with both notes.
    let out = plot(&d, &HpglOptions { sort: true, inside_first: true, ..opts(&d) });
    assert_eq!(out.setting_notes, [UNNESTED, UNSORTED]);
    assert_eq!(lefts(&out), l);
}

/// Sorting 600 lines inside two rings runs out of work: every path is drawn, the inner ring and
/// then the outer one last.
#[test]
fn inside_first_past_its_sorting_budget_keeps_the_rings_last() {
    let d = doc_with(|d| {
        let mut v = vec![stroked(d, rect(0.5, 5.0, 150.0, 30.0), Color::BLACK), stroked(d, rect(0.7, 7.0, 140.0, 25.0), Color::BLACK)];
        v.extend((0..600).map(|i| stroked(d, line((1.0 + (i % 100) as f64, 10.0), (1.0 + (i % 100) as f64, 20.0)), Color::BLACK)));
        v
    });
    let out = plot(&d, &HpglOptions { sort: true, inside_first: true, ..opts(&d) });
    assert_eq!(out.setting_notes, [UNSORTED_INSIDE]);
    let l = lefts(&out);
    assert_eq!(l.len(), 602);
    assert_eq!(l.get(600..), Some(&[plu(0.7), plu(0.5)][..]));
}

/// Without `sort`, 1,000 lines inside a ring are drawn in paint order and the ring after them,
/// within the budget.
#[test]
fn inside_first_alone_keeps_paint_order_for_many_paths() {
    let d = doc_with(|d| {
        let mut v = vec![stroked(d, rect(0.5, 5.0, 199.0, 30.0), Color::BLACK)];
        v.extend((0..1000).map(|i| stroked(d, line((1.0 + 0.19 * f64::from(i), 10.0), (1.0 + 0.19 * f64::from(i), 20.0)), Color::BLACK)));
        v
    });
    let out = plot(&d, &HpglOptions { inside_first: true, ..opts(&d) });
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let l = lefts(&out);
    assert_eq!(l.len(), 1001);
    assert_eq!(l.last(), Some(&plu(0.5)));
    assert!(l.get(..1000).is_some_and(|l| l.windows(2).all(|w| w[0] < w[1])), "{l:?}");
}

#[test]
fn art_wholly_past_the_plotter_range_is_cut_off_with_a_warning() {
    let d = doc_with(|d| vec![stroked(d, line((7e8, 50.0), (7e8 + 10.0, 50.0)), Color::BLACK)]);
    let out = plot(&d, &HpglOptions { region: Rect::new(0.0, 0.0, 1e9, 100.0), ..HpglOptions::default() });
    assert!(out.warnings.iter().any(|w| w == OUT_OF_RANGE), "{:?}", out.warnings);
    assert_eq!(text(&out), "IN;PU;SP0;");
}

/// The reference guide's example of an encoded number: 10,525 is written as the bytes 121, 71
/// and 196 (https://support.hp.com/sg-en/document/c01121263).
#[test]
fn encoded_numbers_follow_the_reference_guide() {
    let mut out = vec![];
    pe_number(&mut out, 10_525);
    assert_eq!(out, [121, 71, 196]);
    out.clear();
    pe_number(&mut out, -1);
    pe_number(&mut out, 0);
    // The sign in the low bit: -1 is 3.
    assert_eq!(out, [194, 191]);
}

/// The app adapter must preserve raw bytes and position across the one-based pen table.
#[test]
fn hpgl2_shared_writer_preserves_raw_bytes_and_pen_indices() {
    let paths = vec![vec![vec![(32, -32)]], vec![], vec![vec![(33, -31)], vec![(34, -30)]]];
    let pens = [[1, 2, 3], [4, 5, 6], [7, 8, 9]];
    assert_eq!(encoded(&paths, &pens), b"IN;NP4;PC1,1,2,3;PC2,4,5,6;PC3,7,8,9;PU;SP1;PE<=?\xc0@\xc0;PU;SP3;PE<\xc1\xc1<\xc1\xc1;PU;SP0;");
}

#[test]
fn hpgl2_shared_writer_preserves_empty_and_last_admitted_pen() {
    assert_eq!(encoded(&[], &[]), b"IN;PU;SP0;");
    let pens = vec![[0, 0, 0]; MAX_PENS];
    let mut paths = vec![vec![]; MAX_PENS];
    paths[MAX_PENS - 1] = vec![vec![(0, 0)]];
    let bytes = encoded(&paths, &pens);
    assert!(bytes.starts_with(b"IN;NP256;PC1,0,0,0;"));
    assert!(bytes.ends_with(b"PC255,0,0,0;PU;SP255;PE<=\xbf\xbf;PU;SP0;"));
}

#[test]
fn hpgl2_writes_the_palette_and_encoded_polylines() {
    let out = plot(&three(), &HpglOptions { version: Version::Hpgl2, ..opts(&three()) });
    let b = &out.bytes;
    assert!(b.starts_with(b"IN;NP4;PC1,0,0,0;PC2,255,0,0;PC3,0,0,255;PU;SP1;PE<="), "{:?}", String::from_utf8_lossy(b));
    assert!(b.ends_with(b";PU;SP0;"));
    assert_eq!(b.windows(4).filter(|w| w == b";PE<").count(), 3, "one encoded polyline per pen");
    // Encoded moves take fewer bytes than the same moves written as text.
    let plain = plot(&three(), &opts(&three()));
    assert!(b.len() < plain.bytes.len(), "{} against {}", b.len(), plain.bytes.len());
}

/// A move longer than 8,388,607 units is written absolute (`=`), so every number stays in the
/// range: here from about −5,000,000 to +5,000,000 units around a centered origin.
#[test]
fn hpgl2_writes_a_move_past_the_range_absolute() {
    let d = doc_with(|d| {
        vec![
            stroked(d, line((-354_000.0, 50.0), (-353_990.0, 50.0)), Color::BLACK),
            stroked(d, line((353_990.0, 50.0), (354_000.0, 50.0)), Color::BLACK),
        ]
    });
    let o = HpglOptions {
        version: Version::Hpgl2,
        origin: Origin::Center,
        region: Rect::new(-400_000.0, 0.0, 400_000.0, 100.0),
        ..HpglOptions::default()
    };
    let out = plot(&d, &o);
    assert_eq!(out.bytes.iter().filter(|b| **b == b'=').count(), 2, "{:?}", String::from_utf8_lossy(&out.bytes));
    let back = super::super::import(&out.bytes).unwrap();
    let mut xs = vec![];
    back.document.walk(|n| {
        if let Some(p) = n.path_data() {
            xs.extend(p.to_bezpath().elements().iter().filter_map(|e| if let PathEl::MoveTo(p) = e { Some(p.x) } else { None }));
        }
    });
    assert_eq!(xs.len(), 2);
    assert!((xs[1] - xs[0] - 707_990.0).abs() < 0.2, "{xs:?}");
}

/// The points of every path `doc` holds, in paint order.
fn polylines(doc: &Document) -> Vec<(Vec<Point>, Option<Paint>)> {
    let mut out = vec![];
    doc.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            let bp = path.to_bezpath();
            let pts = bp.elements().iter().filter_map(|e| match e {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => Some(*p),
                _ => None,
            });
            let stroke = n.appearance.items.iter().find_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.paint.clone()) } else { None });
            out.push((pts.collect(), stroke));
        }
    });
    out
}

/// Each version's plot read back: the same lines, within the tolerance and half a plotter unit,
/// and with HP-GL/2 the same colors.
#[test]
fn plots_read_back_as_the_same_lines() {
    let d = three();
    for version in Version::ALL {
        let out = plot(&d, &HpglOptions { version, ..opts(&d) });
        let back = super::super::import(&out.bytes).unwrap();
        assert!(back.warnings.is_empty(), "{:?}", back.warnings);
        let lines = polylines(&back.document);
        assert_eq!(lines.len(), 3, "{version:?}");
        // The reader's artboard is round what the art paints: line the two up by the square.
        let shift = lines[0].0[0] - Point::new(10.0, 10.0);
        // Two roundings to whole plotter units (1/1016 in) apart at most.
        let near = |p: Point, q: Point| (p - shift).distance(q) <= 0.11;
        let square = [(10.0, 10.0), (60.0, 10.0), (60.0, 40.0), (10.0, 40.0), (10.0, 10.0)].map(Point::from);
        assert!(lines[0].0.iter().zip(square).all(|(p, q)| near(*p, q)) && lines[0].0.len() == 5, "{:?}", lines[0].0);
        assert!(near(lines[1].0[0], Point::new(70.0, 20.0)) && near(lines[1].0[1], Point::new(150.0, 80.0)), "{:?}", lines[1].0);
        // The ellipse's every point lies on it, within the tolerance and the rounding.
        let ellipse = kurbo::Ellipse::new((100.0, 50.0), (30.0, 20.0), 0.0);
        for p in &lines[2].0 {
            let q = p.to_vec2() - shift - kurbo::Vec2::new(100.0, 50.0);
            let r = (q.x / 30.0).hypot(q.y / 20.0);
            assert!((r - 1.0).abs() * 20.0 <= DEFAULT_TOLERANCE + 0.1, "{p:?} off the ellipse");
        }
        assert!(lines[2].0.len() > 16 && ellipse.area() > 0.0);
        if version == Version::Hpgl2 {
            let colors: Vec<Option<Paint>> = lines.iter().map(|l| l.1.clone()).collect();
            assert_eq!(
                colors,
                [Paint::solid(Color::rgb8(0, 0, 0)), Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255))].map(Some)
            );
        }
    }
}

/// A marked clipping path above the art it clips plots as it does below that art: a path that is
/// filled, stroked or both, and type whose characters and frame paint.
#[test]
fn a_clipping_path_above_its_art_plots_the_same() {
    let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
    let mut type_clip =
        TextObject::point(Point::ZERO, "H", CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() });
    type_clip.kind = vectorcraft_doc::TextKind::Area { frame: rect(20.0, 20.0, 180.0, 90.0) };
    type_clip.type_path_paint = Some(Box::new(Appearance::basic(red.clone(), Paint::None, 0.0)));
    let path =
        |fill: Paint, stroke: Paint| Node::path(vectorcraft_doc::NodeId(0), rect(20.0, 20.0, 40.0, 40.0), Appearance::basic(fill, stroke, 1.0));
    for (what, clip) in [
        ("filled", path(blue.clone(), Paint::None)),
        ("stroked", path(Paint::None, red.clone())),
        ("both", path(blue, red)),
        ("type", Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(type_clip)))),
    ] {
        let mut above = doc_with(|d| {
            let mut clip = clip;
            clip.id = d.alloc_id();
            let art = stroked(d, line((0.0, 30.0), (200.0, 30.0)), Color::BLACK);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
            group.set_clips(true);
            vec![group]
        });
        above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
        assert_eq!(above.layers[0].children().unwrap()[0].clipping_path_index(), Some(1), "{what}");
        let mut below = above.clone();
        below.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
        assert_eq!(text(&plot(&above, &opts(&above))), text(&plot(&below, &opts(&below))), "{what}");
    }
}

/// A frame plots once behind clipping text, including text whose characters have strokes.
#[test]
fn review10_clip_frame_background_matches_separate_art() {
    for content in ["", "H"] {
        for character_stroke in [false, true] {
            let d = doc_with(|d| {
                let style = CharStyle {
                    stroke: if character_stroke { Paint::solid(Color::BLACK) } else { Paint::None },
                    stroke_width: 1.0,
                    ..CharStyle::default()
                };
                let mut t = TextObject::point(Point::ZERO, content, style);
                t.kind = vectorcraft_doc::TextKind::Area { frame: rect(20.0, 20.0, 180.0, 90.0) };
                t.type_path_paint =
                    Some(Box::new(Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)), 2.0)));
                let clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
                group.set_clips(true);
                vec![group]
            });
            let mut expected = d.clone();
            let group_id = expected.layers[0].children().unwrap()[0].id;
            let mut group = expected.node(group_id).unwrap().clone();
            let mut clip = (**group.children().unwrap().first().unwrap()).clone();
            let mut frame = clip.type_path_shape().unwrap();
            frame.id = expected.alloc_id();
            group.id = expected.alloc_id();
            let NodeKind::Text(t) = &mut clip.kind else { panic!("expected text") };
            t.type_path_paint = None;
            *group.children_mut().unwrap() = vec![Arc::new(clip)];
            *expected.node_mut(group_id).unwrap() = Node::group(group_id, vec![Arc::new(frame), Arc::new(group)]);
            let out = plot(&d, &opts(&d));
            let reference = plot(&expected, &opts(&expected));
            assert!(!reference.pens.is_empty());
            assert_eq!(out.pens, reference.pens, "{content:?}, character stroke={character_stroke}");
            assert_eq!(text(&out), text(&reference), "{content:?}, character stroke={character_stroke}");
        }
    }
}
