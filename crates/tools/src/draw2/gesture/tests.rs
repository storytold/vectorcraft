use super::*;
use crate::testutil::*;
use vectorcraft_doc::Selection;

fn drag(t: &mut GestureTool, cx: &ToolContext, pts: &[(f64, f64)], m: Mods) -> Vec<Vec<Action>> {
    let mut v = vec![t.pointer(cx, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1))];
    for &(x, y) in &pts[1..] {
        v.push(t.pointer(cx, &PointerEvent::new(PointerKind::Drag, x, y)));
    }
    let l = pts[pts.len() - 1];
    v.push(t.pointer(cx, &PointerEvent::new(PointerKind::Up, l.0, l.1).with_mods(m)));
    v
}

/// The params of the last `path.smoothRegion` the actions send, as a preview or as a command.
fn smoothed(acts: &[Vec<Action>]) -> Option<Value> {
    acts.iter().flatten().rev().find_map(|a| match a {
        Action::Exec(c, v) | Action::Preview(c, v) if c == "path.smoothRegion" => Some(v.clone()),
        _ => None,
    })
}

fn drag_held(t: &mut GestureTool, cx: &ToolContext, pts: &[(f64, f64)], m: Mods) -> Vec<Vec<Action>> {
    let mut v = vec![t.pointer(cx, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1).with_mods(m))];
    for &(x, y) in &pts[1..] {
        v.push(t.pointer(cx, &PointerEvent::new(PointerKind::Drag, x, y).with_mods(m)));
    }
    let l = pts[pts.len() - 1];
    v.push(t.pointer(cx, &PointerEvent::new(PointerKind::Up, l.0, l.1).with_mods(m)));
    v
}

/// The Pencil follows the hand from the press to the release: it ignores Smart Guides and Snap to Point and shows no
/// Smart Guides, hovering or drawing over the art, with Smart Guides on or with only Snap to Point.
#[test]
fn pencil_follows_the_hand_and_shows_no_smart_guides() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let on = cx(&d, &s, &p);
    let snap_to_point = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    // Near the corners at (100, 100) and (200, 200), within Snap to Point's 2 px of them.
    let hand = [(101.0, 99.0), (151.0, 300.0), (250.0, 320.0), (199.0, 201.0)];
    for cx in [&on, &snap_to_point] {
        let mut t = GestureTool::new("pencil");
        t.pointer(cx, &PointerEvent::new(PointerKind::Move, hand[0].0, hand[0].1));
        assert!(t.overlays(cx).is_empty(), "hovering: {:?}", t.overlays(cx));
        t.pointer(cx, &PointerEvent::new(PointerKind::Down, hand[0].0, hand[0].1));
        for &(x, y) in &hand[1..] {
            t.pointer(cx, &PointerEvent::new(PointerKind::Drag, x, y));
            assert!(t.overlays(cx).is_empty(), "drawing: {:?}", t.overlays(cx));
        }
        let last = hand[hand.len() - 1];
        let acts = t.pointer(cx, &PointerEvent::new(PointerKind::Up, last.0, last.1));
        let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
        assert_eq!(v["points"], json!(hand.map(|(x, y)| [x, y])));
    }
    // The Paintbrush follows the hand all the way.
    let mut t = GestureTool::new("paintbrush");
    let acts = drag(&mut t, &on, &[(102.0, 98.0), (151.0, 300.0)], Mods::default());
    let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
    assert_eq!(v["points"][0], json!([102.0, 98.0]));
}

/// #2958: with Snap to Grid on, a freehand Pencil stroke pressed and released near grid points
/// starts and ends where the pointer was, with or without Snap to Pixel.
#[test]
fn a_freehand_pencil_stroke_keeps_its_ends_off_the_grid() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let grid = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let both = ToolContext { snap_to_grid: true, snap_to_pixel: true, ..cx(&d, &s, &p) };
    let hand = [(301.3, 302.6), (351.4, 420.2), (447.7, 452.9)];
    for cx in [&grid, &both] {
        for q in [hand[0], hand[2]] {
            let q = Point::new(q.0, q.1);
            assert!(craft_geom::snap::snap_point_to_grid(q, cx.grid_step()) != q, "{q:?} is off the grid");
        }
        let mut t = GestureTool::new("pencil");
        let acts = drag(&mut t, cx, &hand, Mods::default());
        let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
        assert_eq!(v["points"], json!(hand.map(|(x, y)| [x, y])));
    }
}

/// Snap to Pixel is not Smart Guides: it still moves the ends of a freehand Pencil stroke, while
/// the points between follow the hand. An Alt line ends on the grid or a pixel, whichever snaps.
#[test]
fn pencil_ends_still_snap_to_pixels_and_alt_lines_to_the_grid_too() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let grid = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let pixel = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    let on = |cx: &ToolContext, q: (f64, f64)| match cx.snap_to_grid {
        true => craft_geom::snap::snap_point_to_grid(Point::new(q.0, q.1), cx.grid_step()),
        false => Point::new(q.0.round(), q.1.round()),
    };
    let hand = [(301.3, 302.6), (351.4, 420.2), (447.7, 452.9)];
    for cx in [&grid, &pixel] {
        let (first, last) = (on(cx, hand[0]), on(cx, hand[2]));
        assert!(first != Point::new(hand[0].0, hand[0].1) && last != Point::new(hand[2].0, hand[2].1));
        if !cx.snap_to_grid {
            let mut t = GestureTool::new("pencil");
            let acts = drag(&mut t, cx, &hand, Mods::default());
            let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
            assert_eq!(v["points"], json!([[first.x, first.y], [351.4, 420.2], [last.x, last.y]]));
        }
        // Alt's straight line starts and ends on the grid or a pixel.
        let mut t = GestureTool::new("pencil");
        let acts = drag_held(&mut t, cx, &[hand[0], hand[2]], Mods { alt: true, ..Mods::default() });
        let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
        assert_eq!(v["points"][1], json!([last.x, last.y]));
    }
}

/// The Pencil shows no Smart Guides where Snap to Pixel puts the ends of its stroke or of its Alt
/// line on another object's corners.
#[test]
fn pencil_ends_on_whole_pixels_show_no_smart_guides() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    for alt in [false, true] {
        let mods = Mods { alt, ..Mods::default() };
        let mut t = GestureTool::new("pencil");
        for (kind, x, y) in
            [(PointerKind::Move, 100.2, 99.8), (PointerKind::Down, 100.2, 99.8), (PointerKind::Drag, 151.4, 300.0), (PointerKind::Drag, 200.3, 199.9)]
        {
            t.pointer(&c, &PointerEvent::new(kind, x, y).with_mods(mods));
            assert!(t.overlays(&c).is_empty(), "alt={alt} {kind:?}: {:?}", t.overlays(&c));
        }
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.3, 199.9).with_mods(mods));
        let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
        let points = v["points"].as_array().unwrap();
        assert_eq!(points.last(), Some(&json!([200.0, 200.0])), "alt={alt}: {v}");
        assert!(t.overlays(&c).is_empty(), "alt={alt}: {:?}", t.overlays(&c));
    }
}

/// #852: the Paintbrush sends each point's pen pressure; a mouse (always fully pressed) and
/// the Pencil send plain points.
#[test]
fn paintbrush_sends_pen_pressure() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let stroke = |id: &str, pressures: [f32; 3]| {
        let mut t = GestureTool::new(id);
        let kinds = [PointerKind::Down, PointerKind::Drag, PointerKind::Up];
        let mut last = vec![];
        for ((k, x), f) in kinds.into_iter().zip([0.0, 40.0, 80.0]).zip(pressures) {
            last = t.pointer(&cx, &PointerEvent { pressure: f, ..PointerEvent::new(k, x, 0.0) });
        }
        let Some(Action::Preview(_, v)) = last.first() else { panic!("{last:?}") };
        v["points"].clone()
    };
    assert_eq!(stroke("paintbrush", [0.25, 0.5, 1.0]), json!([[0.0, 0.0, 0.25], [40.0, 0.0, 0.5], [80.0, 0.0, 1.0]]));
    assert_eq!(stroke("paintbrush", [1.0; 3]), json!([[0.0, 0.0], [40.0, 0.0], [80.0, 0.0]]));
    assert_eq!(stroke("pencil", [0.25, 0.5, 1.0]), json!([[0.0, 0.0], [40.0, 0.0], [80.0, 0.0]]));
}

/// A pen that wobbles as it is lifted: the points its wobble leaves keep the pressure read at each,
/// the stroke ends where the pen was lifted with the pressure there, and none turns back.
#[test]
fn a_settled_end_keeps_the_pen_pressure() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("paintbrush");
    let mut hand: Vec<(f64, f64, f32)> = (0..=20).map(|i| (300.0 + 4.0 * f64::from(i), 300.0, 0.5)).collect();
    // Lifted: past the end and back, pressing less and less.
    hand.extend([(383.0, 300.0, 0.4), (386.0, 300.0, 0.3), (383.0, 301.0, 0.2), (384.0, 300.0, 0.1)]);
    for (i, &(x, y, pressure)) in hand.iter().enumerate() {
        let kind = if i == 0 { PointerKind::Down } else { PointerKind::Drag };
        t.pointer(&cx, &PointerEvent { pressure, ..PointerEvent::new(kind, x, y) });
    }
    let acts = t.pointer(&cx, &PointerEvent { pressure: 0.1, ..PointerEvent::new(PointerKind::Up, 384.0, 300.0) });
    let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
    let pts = v["points"].as_array().unwrap();
    assert_eq!(pts.last(), Some(&json!([384.0, 300.0, 0.1])));
    assert!(pts.windows(2).all(|w| w[0][0].as_f64() < w[1][0].as_f64()), "{v}");
    for q in pts {
        let (x, pressure) = (q[0].as_f64().unwrap(), q[2].as_f64().unwrap());
        assert!(hand.iter().any(|h| (h.0 - x).abs() < 1e-6 && (f64::from(h.2) - pressure).abs() < 1e-3), "{q}");
    }
}

/// A stroke that continues a selected path starts at the path's end, and a wobble after the press
/// beside that end leaves no point that turns back before it.
#[test]
fn a_continued_stroke_leaves_the_end_the_way_it_goes() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("pencil");
    let mut hand = vec![(403.0, 300.0), (405.0, 300.0), (402.0, 300.0)];
    hand.extend((1..=10).map(|i| (404.0 + 4.0 * f64::from(i), 300.0)));
    let acts = drag(&mut t, &cx, &hand, Mods::default());
    let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
    assert_eq!(v["extend"]["id"], id.0);
    let pts = v["points"].as_array().unwrap();
    assert_eq!(pts[0], json!([400.0, 300.0]));
    assert!(pts.len() > 8, "the stroke past the wobble stays: {v}");
    assert!(pts.windows(2).all(|w| w[0][0].as_f64() < w[1][0].as_f64()), "{v}");
}

/// #764: the Paintbrush sends each point's pen tilt and barrel rotation where the pen reads
/// them, `null` for what a point lacks; the Pencil sends plain points.
#[test]
fn paintbrush_sends_pen_tilt_and_rotation() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let stroke = |id: &str, pressure: f32, poses: [Option<PenPose>; 3]| {
        let mut t = GestureTool::new(id);
        let kinds = [PointerKind::Down, PointerKind::Drag, PointerKind::Up];
        let mut last = vec![];
        for ((k, x), pen) in kinds.into_iter().zip([0.0, 40.0, 80.0]).zip(poses) {
            last = t.pointer(&cx, &PointerEvent { pressure, pen, ..PointerEvent::new(k, x, 0.0) });
        }
        let Some(Action::Preview(_, v)) = last.first() else { panic!("{last:?}") };
        v["points"].clone()
    };
    let leaning = |x: f32, r: Option<f32>| Some(PenPose { tilt: Some([x, -10.0]), rotation: r, wheel: None });
    assert_eq!(
        stroke("paintbrush", 0.5, [leaning(30.0, Some(45.0)), leaning(40.0, Some(-90.0)), None]),
        json!([[0.0, 0.0, 0.5, 30.0, -10.0, 45.0], [40.0, 0.0, 0.5, 40.0, -10.0, 270.0], [80.0, 0.0, 0.5, null, null, null]])
    );
    // A pen without a rotation axis, pressing fully: no pressure, the tilt alone.
    assert_eq!(stroke("paintbrush", 1.0, [leaning(30.0, None); 3])[1], json!([40.0, 0.0, null, 30.0, -10.0, null]));
    // A pose that reads nothing is a mouse's.
    assert_eq!(stroke("paintbrush", 1.0, [Some(PenPose::default()); 3]), json!([[0.0, 0.0], [40.0, 0.0], [80.0, 0.0]]));
    assert_eq!(stroke("pencil", 0.5, [leaning(30.0, Some(45.0)); 3]), json!([[0.0, 0.0], [40.0, 0.0], [80.0, 0.0]]));
    // An airbrush pen's finger wheel comes seventh, and a point without it sends null.
    let wheel = |w: f32| Some(PenPose { wheel: Some(w), ..PenPose::default() });
    assert_eq!(
        stroke("paintbrush", 1.0, [wheel(0.0), wheel(0.25), None]),
        json!([[0.0, 0.0, null, null, null, null, 0.0], [40.0, 0.0, null, null, null, null, 0.25], [80.0, 0.0, null, null, null, null, null]])
    );
}

#[test]
fn pencil_previews_and_commits() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("pencil");
    let acts = drag(&mut t, &cx, &[(0.0, 0.0), (10.0, 5.0), (20.0, 0.0)], Mods::default());
    assert!(acts[0].is_empty());
    assert_eq!(acts[1][0], Action::Begin("Pencil".into()));
    assert!(matches!(&acts[1][1], Action::Preview(c, v) if c == "path.freehand" && v["points"].as_array().unwrap().len() == 2));
    let last = acts.last().unwrap();
    assert!(matches!(&last[0], Action::Preview(_, v) if v["closed"] == false && v["style"] == "pencil"));
    assert_eq!(last[1], Action::Commit);
    assert!(!t.busy());
}

/// Live curve fitting is the Pencil's, on by default. Off, the previews while a stroke is drawn
/// ask for the points unfitted (`fit: false`), and the release's preview is fitted as before.
#[test]
fn pencil_with_live_curve_fitting_off_previews_the_stroke_unfitted() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let stroke = [(0.0, 0.0), (10.0, 5.0), (20.0, 0.0), (30.0, 6.0), (40.0, 0.0)];
    // The `fit` each preview sends: those while drawn, then the release's.
    let fits = |t: &mut GestureTool| {
        let acts = drag(t, &cx, &stroke, Mods::default());
        let fit = |a: &Action| if let Action::Preview(_, v) = a { Some(v.get("fit").cloned()) } else { None };
        let (drawn, release) = acts.split_at(acts.len() - 1);
        (drawn.iter().flatten().filter_map(fit).collect::<Vec<_>>(), release[0].iter().filter_map(fit).collect::<Vec<_>>())
    };
    let mut t = GestureTool::new("pencil");
    assert_eq!(t.options()["liveFit"], json!(true));
    let (drawn, release) = fits(&mut t);
    assert!(!drawn.is_empty() && drawn.iter().all(Option::is_none), "{drawn:?}");
    assert_eq!(release, [None]);
    t.set_option("liveFit", &json!(false));
    assert_eq!(t.options()["liveFit"], json!(false));
    let (drawn, release) = fits(&mut t);
    assert!(!drawn.is_empty() && drawn.iter().all(|f| *f == Some(json!(false))), "{drawn:?}");
    assert_eq!(release, [None], "the release fits the stroke");
    // Choosing another tool while the stroke is drawn keeps it fitted, too.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
    for &(x, y) in &stroke[1..] {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y));
    }
    let acts = t.deactivate(&cx);
    assert!(matches!(acts.as_slice(), [Action::Preview(_, v), Action::Commit] if v.get("fit").is_none()), "{acts:?}");
    // The Paintbrush has no such option, and its previews are fitted.
    let mut t = GestureTool::new("paintbrush");
    t.set_option("liveFit", &json!(false));
    assert!(t.options().get("liveFit").is_none());
    let (drawn, _) = fits(&mut t);
    assert!(!drawn.is_empty() && drawn.iter().all(Option::is_none), "{drawn:?}");
}

/// A stroke whose Fidelity is finer than half a screen pixel previews fitted at half a pixel, which
/// looks the same at a fraction of the fit's cost (#4565); the release, and another tool chosen
/// while it is drawn, fit it at its own Fidelity. A coarser Fidelity previews as it is kept. Fidelity
/// is in screen pixels, so the stroke is fitted in points at Fidelity / zoom (#5729).
#[test]
fn fine_fidelity_previews_at_half_a_pixel() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let stroke = [(0.0, 0.0), (10.0, 5.0), (20.0, 0.0), (30.0, 5.0)];
    let fidelities = |acts: &[Action]| -> Vec<f64> {
        acts.iter().filter_map(|a| if let Action::Preview(_, v) = a { v["fidelity"].as_f64() } else { None }).collect()
    };
    for id in ["pencil", "paintbrush"] {
        for (zoom, fidelity, drawn, kept) in [(1.0, 0.01, 0.5, 0.01), (4.0, 0.01, 0.125, 0.0025), (1.0, 1.5, 1.5, 1.5), (4.0, 1.5, 0.375, 0.375)] {
            cx.zoom = zoom;
            let mut t = GestureTool::new(id);
            t.set_option("fidelity", &json!(fidelity));
            let acts = drag(&mut t, &cx, &stroke, Mods::default());
            let (release, during) = acts.split_last().unwrap();
            assert_eq!(fidelities(&during.concat()), [drawn; 3], "{id} at {zoom}x, {fidelity} px");
            assert_eq!(fidelities(release), [kept], "{id} at {zoom}x, {fidelity} px: the release");
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
            for &(x, y) in &stroke[1..] {
                t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y));
            }
            let acts = t.deactivate(&cx);
            let stale = if drawn > kept { [kept].to_vec() } else { vec![] };
            assert_eq!(fidelities(&acts), stale, "{id} at {zoom}x, {fidelity} px: another tool chosen");
            assert_eq!(acts.last(), Some(&Action::Commit));
        }
    }
}

/// #5729: the Pencil's and the Paintbrush's Fidelity is in screen pixels. The same stroke drawn on
/// screen at 1x and at 4x is fitted at the same tolerance on screen, so it keeps as many points
/// whatever the zoom (another tool chosen mid-stroke: `fine_fidelity_previews_at_half_a_pixel`).
#[test]
fn fidelity_is_in_screen_pixels_at_any_zoom() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let screen = [(0.0, 0.0), (40.0, 20.0), (80.0, 0.0), (120.0, 20.0)];
    for id in ["pencil", "paintbrush"] {
        let on_screen = |cx: &ToolContext, zoom: f64| {
            let pts: Vec<_> = screen.iter().map(|&(x, y)| (x / zoom, y / zoom)).collect();
            let mut t = GestureTool::new(id);
            t.set_option("fidelity", &json!(1.5));
            let acts = drag(&mut t, cx, &pts, Mods::default());
            let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
            v["fidelity"].as_f64().unwrap() * zoom
        };
        cx.zoom = 1.0;
        let at_1 = on_screen(&cx, 1.0);
        cx.zoom = 4.0;
        let at_4 = on_screen(&cx, 4.0);
        assert_eq!(at_1, 1.5, "{id}");
        assert_eq!(at_4, at_1, "{id}: fidelity in screen px at 1x vs 4x");
    }
}

/// The highest Fidelity (100 px) at the lowest zoom (3.13 %) is sent, while the stroke is drawn and
/// at its release, as [`crate::draw2::MAX_FIT_TOLERANCE`], the coarsest tolerance `path.freehand`
/// reads.
#[test]
fn highest_fidelity_at_the_lowest_zoom_sends_the_coarsest_tolerance() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.zoom = 0.0313;
    let stroke: Vec<_> = [(0.0, 0.0), (40.0, 20.0), (80.0, 0.0), (120.0, 20.0)].iter().map(|&(x, y)| (x / cx.zoom, y / cx.zoom)).collect();
    for id in ["pencil", "paintbrush"] {
        let mut t = GestureTool::new(id);
        t.set_option("fidelity", &json!(100.0));
        let acts = drag(&mut t, &cx, &stroke, Mods::default());
        let sent: Vec<_> =
            acts.concat().into_iter().filter_map(|a| if let Action::Preview(_, v) = a { v["fidelity"].as_f64() } else { None }).collect();
        assert_eq!(sent, [crate::draw2::MAX_FIT_TOLERANCE; 4], "{id}");
    }
}

/// `path.freehand` rejects a `fidelity` outside `MIN_FIT_TOLERANCE..=MAX_FIT_TOLERANCE`, so at a zoom
/// beyond the view's range the Pencil and the Paintbrush send the nearer end of it, while the stroke
/// is drawn and at its release.
#[test]
fn fidelity_sent_stays_within_what_path_freehand_takes() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let (lo, hi) = (crate::draw2::MIN_FIT_TOLERANCE, crate::draw2::MAX_FIT_TOLERANCE);
    for (zoom, fidelity, release) in [(0.01, 100.0, hi), (1000.0, 0.01, lo)] {
        cx.zoom = zoom;
        let stroke: Vec<_> = [(0.0, 0.0), (40.0, 20.0), (80.0, 0.0), (120.0, 20.0)].iter().map(|&(x, y)| (x / zoom, y / zoom)).collect();
        for id in ["pencil", "paintbrush"] {
            let mut t = GestureTool::new(id);
            t.set_option("fidelity", &json!(fidelity));
            let acts = drag(&mut t, &cx, &stroke, Mods::default());
            let sent: Vec<_> =
                acts.concat().into_iter().filter_map(|a| if let Action::Preview(_, v) = a { v["fidelity"].as_f64() } else { None }).collect();
            assert!(sent.iter().all(|f| (lo..=hi).contains(f)), "{id} at {zoom}x: {sent:?}");
            assert_eq!(sent.last(), Some(&release), "{id} at {zoom}x: {sent:?}");
        }
    }
}

/// `path.smoothRegion`, `path.joinScrub` and `path.eraseSegments` refuse a radius, Fidelity,
/// tolerance or width outside their ranges, so at a zoom beyond the view's range the Smooth, Join
/// and Path Eraser tools, and an Alt smoothing drag, send the nearer end of each.
#[test]
fn smooth_join_and_path_eraser_send_values_their_commands_take() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let (reach_lo, reach_hi) = crate::draw2::REACH_RANGE;
    let (tol_lo, tol_hi) = (crate::draw2::SMOOTH_MIN_TOLERANCE, crate::draw2::SMOOTH_MAX_TOLERANCE);
    let alt = Mods { alt: true, ..Default::default() };
    for (zoom, fidelity, reach, tol) in [(0.001, 100.0, reach_hi, tol_hi), (100_000.0, 0.05, reach_lo, tol_lo)] {
        cx.zoom = zoom;
        // The same drag on screen at each zoom.
        let pts: Vec<_> = [(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)].iter().map(|&(x, y)| (x / zoom, y / zoom)).collect();
        let sent = |acts: &[Vec<Action>]| match acts.last().and_then(|a| a.first()) {
            Some(Action::Exec(c, v)) => (c.clone(), v.clone()),
            a => panic!("expected a command at {zoom}x, got: {a:?} in {acts:?}"),
        };
        let mut smooth = GestureTool::new("smooth");
        smooth.set_option("fidelity", &json!(fidelity));
        let mut pencil = GestureTool::new("pencil");
        pencil.set_option("altSmooth", &json!(true));
        pencil.set_option("smoothFidelity", &json!(fidelity));
        for (what, acts) in [("smooth", drag(&mut smooth, &cx, &pts, Mods::default())), ("pencil", drag_held(&mut pencil, &cx, &pts, alt))] {
            let v = smoothed(&acts).unwrap_or_else(|| panic!("{what} at {zoom}x: {acts:?}"));
            assert_eq!((v["radius"].as_f64(), v["fidelity"].as_f64()), (Some(reach), Some(tol)), "{what} at {zoom}x: {v}");
        }
        let (c, v) = sent(&drag(&mut GestureTool::new("join"), &cx, &pts, Mods::default()));
        assert_eq!((c.as_str(), v["tolerance"].as_f64()), ("path.joinScrub", Some(reach)), "join at {zoom}x: {v}");
        let (c, v) = sent(&drag(&mut GestureTool::new("pathEraser"), &cx, &pts, Mods::default()));
        assert_eq!((c.as_str(), v["width"].as_f64()), ("path.eraseSegments", Some(reach)), "path eraser at {zoom}x: {v}");
    }
}

/// The Blob Brush's Fidelity stays in points (#5729 is the Pencil's and the Paintbrush's): its
/// stroke, and another tool chosen while it is drawn, send it as set at any zoom.
#[test]
fn blob_brush_fidelity_stays_in_points_at_any_zoom() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let stroke = [(0.0, 0.0), (40.0, 20.0), (80.0, 0.0), (120.0, 20.0)];
    for zoom in [1.0, 4.0] {
        cx.zoom = zoom;
        let mut t = GestureTool::new("blobBrush");
        t.set_option("fidelity", &json!(1.5));
        let acts = drag(&mut t, &cx, &stroke, Mods::default());
        let sent: Vec<_> = acts
            .concat()
            .into_iter()
            .filter_map(|a| if let Action::Exec(_, v) | Action::Preview(_, v) = a { v["fidelity"].as_f64() } else { None })
            .collect();
        assert_eq!(sent, [1.5], "at {zoom}x");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
        for &(x, y) in &stroke[1..] {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y));
        }
        let acts = t.deactivate(&cx);
        assert!(!acts.iter().any(|a| matches!(a, Action::Preview(id, _) if id == "path.freehand")), "at {zoom}x: {acts:?}");
    }
}

#[test]
fn eraser_release_fits_only_effectively_fixed_tips() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let stroke = [(50.0, 50.0), (100.0, 110.0), (150.0, 160.0)];
    for zoom in [0.01, 1.0, 16.0, 1000.0] {
        cx.zoom = zoom;
        for (mode_key, variation_key) in [("angleMode", "angleVariation"), ("roundnessMode", "roundnessVariation"), ("sizeMode", "sizeVariation")] {
            for mode in Variation::ALL {
                for variation in [0.0, 1.0] {
                    let mut t = GestureTool::new("eraser");
                    t.set_option(mode_key, &json!(mode.id()));
                    t.set_option(variation_key, &json!(variation));
                    let acts = drag(&mut t, &cx, &stroke, Mods::default());
                    let Some(Action::Exec(command, params)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
                    assert_eq!(command, "path.eraseRegion");
                    let tolerance = params["fidelity"].as_f64();
                    if mode == Variation::Fixed || variation == 0.0 {
                        let tolerance = tolerance.expect("an effectively fixed tip requests fitting");
                        assert!((tolerance * zoom - 1.0).abs() < 1e-9, "a screen pixel at zoom {zoom}, not {tolerance} pt");
                    } else {
                        assert!(tolerance.is_none(), "{mode_key}: active {mode:?} variation stays sampled");
                    }
                }
            }
        }
    }
}

/// Keep selected is on by default, and every Pencil and Paintbrush preview sends it.
#[test]
fn pencil_and_paintbrush_send_keep_selected() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    for id in ["pencil", "paintbrush"] {
        let mut t = GestureTool::new(id);
        assert_eq!(t.options()["keepSelected"], json!(true), "{id}");
        for keep in [true, false] {
            t.set_option("keepSelected", &json!(keep));
            assert_eq!(t.options()["keepSelected"], json!(keep), "{id}");
            let acts = drag(&mut t, &cx, &[(0.0, 0.0), (10.0, 5.0), (20.0, 0.0)], Mods::default());
            assert!(acts[1..].iter().all(|a| a.iter().all(|a| !matches!(a, Action::Preview(_, v) if v["keepSelected"] != keep))), "{id}");
            assert!(matches!(&acts.last().unwrap()[0], Action::Preview(_, v) if v["keepSelected"] == keep), "{id}");
        }
    }
}

/// With the Pencil's Live preview off, a stroke previews nothing while it is drawn: a thin line
/// follows the pen (an overlay), and the release draws the path with its fill and stroke. On (the
/// default), every step previews the path and no line is shown. The Paintbrush has no such option.
#[test]
fn pencil_with_live_preview_off_shows_a_thin_line_until_the_release() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let previews = |acts: &[Action]| acts.iter().filter(|a| matches!(a, Action::Preview(..))).count();
    let line = |t: &GestureTool| t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { width, .. } if *width == 1.0));
    let pts = [(0.0, 0.0), (10.0, 5.0), (20.0, 0.0), (30.0, 5.0)];
    for live in [true, false] {
        let mut t = GestureTool::new("pencil");
        assert_eq!(t.options()["livePreview"], json!(true), "on by default");
        t.set_option("livePreview", &json!(live));
        assert_eq!(t.options()["livePreview"], json!(live));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1));
        let mut during = vec![];
        for &(x, y) in &pts[1..] {
            during.extend(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y)));
        }
        assert!(matches!(during.first(), Some(Action::Begin(_))), "live {live}: {during:?}");
        assert_eq!(previews(&during), if live { 3 } else { 0 }, "live {live}: {during:?}");
        assert_eq!(line(&t), !live, "live {live}: the thin line shows only with Live preview off");
        let up = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 30.0, 5.0));
        assert!(matches!(up.as_slice(), [Action::Preview(c, _), Action::Commit] if c == "path.freehand"), "live {live}: {up:?}");
        assert!(!line(&t), "live {live}: no line after the release");
    }
    // Escape mid-stroke with Live preview off cancels the stroke it began.
    let mut t = GestureTool::new("pencil");
    t.set_option("livePreview", &json!(false));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 10.0, 5.0));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    // The Paintbrush keeps previewing: Live preview isn't one of its options.
    let mut b = GestureTool::new("paintbrush");
    assert!(b.options().get("livePreview").is_none());
    b.set_option("livePreview", &json!(false));
    b.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
    let acts = b.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 10.0, 5.0));
    assert_eq!(previews(&acts), 1, "{acts:?}");
}

/// Holding Alt shows the Paintbrush's closing cursor before the press, and the Pencil's and the
/// Paintbrush's while drawing (before a press, Alt gives the Pencil its straight-line cursor); a release
/// with Alt still held closes the path, and Alt let go before the release leaves it open.
/// The freehand tools take every position the pointer passed (`wants_samples`); the Join tool
/// doesn't need them.
#[test]
fn the_freehand_tools_want_every_sample() {
    for id in ["pencil", "paintbrush", "blobBrush", "eraser", "knife", "smooth", "pathEraser"] {
        assert!(GestureTool::new(id).wants_samples(), "{id}");
    }
    assert!(!GestureTool::new("join").wants_samples());
}

#[test]
fn alt_shows_the_closing_cursor_and_a_release_with_alt_closes() {
    let (d, rect) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let at = Point::new(10.0, 5.0);
    for (id, own, closing, style) in
        [("pencil", Cursor::Pencil, Cursor::PencilClose, "pencil"), ("paintbrush", Cursor::Paintbrush, Cursor::PaintbrushClose, "brush")]
    {
        let mut t = GestureTool::new(id);
        assert_eq!(t.cursor(&cx, at, Mods::default()), if id == "pencil" { Cursor::PencilNew } else { own }, "{id}");
        assert_eq!(t.cursor(&cx, at, alt), if id == "pencil" { Cursor::PencilStraight } else { closing }, "{id}");
        for alt_at_release in [true, false] {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 10.0, 5.0).with_mods(alt));
            assert_eq!(t.cursor(&cx, at, alt), closing, "{id} while drawing");
            assert_eq!(t.cursor(&cx, at, Mods::default()), own, "{id} while drawing");
            let up = Mods { alt: alt_at_release, ..Default::default() };
            let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 20.0, 0.0).with_mods(up));
            assert!(
                matches!(&acts[0], Action::Preview(_, v) if v["closed"] == alt_at_release && v["style"] == style),
                "{id}, Alt at the release {alt_at_release}: {acts:?}"
            );
        }
    }
    // With Alt key toggles to Smooth Tool on, Alt lends the Pencil the Smooth tool instead, until
    // a stroke has begun to draw: Alt then neither smooths nor closes, and the cursor stays the Pencil's.
    // With nothing selected to smooth, the Smooth tool it lends shows Not Allowed.
    let mut t = GestureTool::new("pencil");
    t.set_option("altSmooth", &json!(true));
    assert_eq!(t.cursor(&cx, at, alt), Cursor::NotAllowed);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 10.0, 5.0));
    assert_eq!(t.cursor(&cx, at, alt), Cursor::Pencil, "a stroke that has begun");
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 20.0, 0.0).with_mods(alt));
    assert!(matches!(&acts[0], Action::Preview(_, v) if v["closed"] == false), "{acts:?}");
    // A smoothing drag keeps the lent cursor when Alt is let go: Smooth with a selected path, Not
    // Allowed without one.
    let mut selected = Selection::default();
    selected.set([rect]);
    for (sel, c) in [(&s, Cursor::NotAllowed), (&selected, Cursor::Smooth)] {
        let cx = crate::testutil::cx(&d, sel, &p);
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0).with_mods(alt));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 10.0, 5.0).with_mods(alt));
        assert_eq!(t.cursor(&cx, at, Mods::default()), c, "a smoothing drag");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 20.0, 0.0).with_mods(alt));
    }
}

#[test]
fn blob_brush_drag_shows_scrub_length_measurement_labels() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let on = ToolContext { measurement_labels: true, ..cx(&d, &s, &p) };
    let off = ToolContext { measurement_labels: false, ..cx(&d, &s, &p) };
    let mut t = GestureTool::new("blobBrush");
    t.pointer(&on, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&on, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    let want = format!("L: {}", on.len(100.0));
    assert!(t.overlays(&on).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &want)));
    let mut quiet = GestureTool::new("blobBrush");
    quiet.pointer(&off, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    quiet.pointer(&off, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    assert!(!quiet.overlays(&off).iter().any(|o| matches!(o, Overlay::Measure { .. })));
}

/// #4343: while it is dragged, a round Blob Brush shows the outline of the area `path.blob` adds,
/// which reaches half the brush beyond the ends of the stroke (round tips), not a line as wide as
/// the brush that ends square at them.
#[test]
fn blob_brush_preview_is_the_outline_of_the_area_with_round_tips() {
    use craft_geom::kurbo::Shape;
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("blobBrush");
    t.size = 20.0;
    assert_eq!(t.roundness, 100.0, "a round tip by default");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 300.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 300.0));
    let outlines: Vec<_> =
        t.overlays(&cx).into_iter().filter_map(|o| if let Overlay::Path { path, width, .. } = o { Some((path, width)) } else { None }).collect();
    assert!(!outlines.is_empty(), "the stroke shows its outline");
    assert!(outlines.iter().all(|(_, width)| f64::from(*width) < t.size / 2.0), "no line as wide as the brush: {outlines:?}");
    let Some((path, _)) = outlines.iter().max_by(|a, b| a.0.bounding_box().width().total_cmp(&b.0.bounding_box().width())) else {
        panic!("no outline")
    };
    let b = path.bounding_box();
    assert!((b.x0 - 40.0).abs() < 0.5 && (b.x1 - 160.0).abs() < 0.5, "round tips reach half the size past the ends: {b:?}");
    assert!((b.y0 - 290.0).abs() < 0.5 && (b.y1 - 310.0).abs() < 0.5, "{b:?}");
    // Round, not square: the corner of the box a square-ended line would fill is outside the area.
    assert!(!path.contains(craft_geom::Point::new(41.0, 291.0)));
    assert!(path.contains(craft_geom::Point::new(45.0, 300.0)));
}

/// The Blob Brush has Keep selected and Merge only with selection, both off by default, and its
/// stroke sends both.
#[test]
fn blob_brush_sends_keep_selected_and_merge_only_with_selection() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("blobBrush");
    assert_eq!((t.options()["keepSelected"].clone(), t.options()["mergeOnlySelection"].clone()), (json!(false), json!(false)));
    for (keep, only) in [(false, false), (true, false), (false, true)] {
        t.set_option("keepSelected", &json!(keep));
        t.set_option("mergeOnlySelection", &json!(only));
        let acts = drag(&mut t, &cx, &[(50.0, 150.0), (250.0, 150.0)], Mods::default());
        assert!(
            matches!(&acts[2][0], Action::Exec(c, v) if c == "path.blob" && v["keepSelected"] == keep && v["mergeOnlySelection"] == only),
            "{acts:?}"
        );
    }
    // The Eraser keeps Size, Angle and Roundness, each Fixed by default: a round tip by default.
    assert_eq!(
        GestureTool::new("eraser").options(),
        json!({
            "size": 10.0,
            "sizeMode": "fixed",
            "sizeVariation": 0.0,
            "angle": 0.0,
            "angleMode": "fixed",
            "angleVariation": 0.0,
            "roundness": 100.0,
            "roundnessMode": "fixed",
            "roundnessVariation": 0.0
        })
    );
}

/// The Blob Brush has a Fidelity, 1.5 pt by default and 0.01 to 100 pt, and its stroke sends it.
#[test]
fn blob_brush_sends_its_fidelity() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("blobBrush");
    assert_eq!(t.options()["fidelity"], json!(1.5));
    for (set, sent) in [(1.5, 1.5), (6.0, 6.0), (0.001, 0.01), (500.0, 100.0)] {
        t.set_option("fidelity", &json!(set));
        assert_eq!(t.options()["fidelity"], json!(sent));
        let acts = drag(&mut t, &cx, &[(50.0, 150.0), (250.0, 150.0)], Mods::default());
        assert!(matches!(&acts[2][0], Action::Exec(c, v) if c == "path.blob" && v["fidelity"] == json!(sent)), "{set}: {acts:?}");
    }
}

/// Shift keeps a Blob Brush stroke on the horizontal or vertical line through the press point,
/// with its axis chosen by the first clear axial movement. Crossing it never moves earlier samples.
#[test]
fn blob_brush_shift_keeps_the_stroke_horizontal_or_vertical() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = GestureTool::new("blobBrush");
    let ev = |k, x, y, m| PointerEvent::new(k, x, y).with_mods(m);
    for zoom in [0.5, 1.0, 4.0] {
        cx.zoom = zoom;
        t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0, shift));
        t.pointer(&cx, &ev(PointerKind::Drag, 4.0 / zoom, 4.0 / zoom, shift));
        assert_eq!(t.points, vec![Point::ZERO]);
        assert!(t.overlays(&cx).is_empty());
        t.pointer(&cx, &ev(PointerKind::Drag, 1.0 / zoom, 0.5 / zoom, shift));
        assert_eq!(t.points.len(), 1, "small component has a strict bound");
        t.pointer(&cx, &ev(PointerKind::Drag, 1.0 / zoom, 0.0, shift));
        let first = t.points[1];
        t.pointer(&cx, &ev(PointerKind::Drag, 3.0 / zoom, 10.0 / zoom, shift));
        assert_eq!(t.points[1], first);
        assert!(t.points.iter().all(|p| p.y.abs() < 1e-9));
        // Release Shift: freehand resumes without relocating the constrained points.
        t.pointer(&cx, &ev(PointerKind::Drag, 8.0 / zoom, 12.0 / zoom, Mods::default()));
        assert_eq!(t.points.last(), Some(&Point::new(8.0 / zoom, 12.0 / zoom)));
        t.pointer(&cx, &ev(PointerKind::Drag, 0.0, 15.0 / zoom, shift));
        assert_eq!(t.points[1], first);
        assert!(t.points.last().unwrap().x.abs() < 1e-9);
        t.pointer(&cx, &ev(PointerKind::Up, 0.0, 15.0 / zoom, shift));
    }
    // Exact quarter turns preserve the strict half-pixel boundary in either direction.
    for angle in [-450.0, -180.0, -90.0, 90.0, 180.0, 450.0] {
        cx.constrain_angle = angle;
        cx.zoom = 1.0;
        let axes = craft_geom::constrain_axes(angle).unwrap();
        for (x, y) in [(1.0, 0.5), (0.5, 1.0), (-1.0, -0.5), (-0.5, -1.0)] {
            t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0, shift));
            let at = axes * Point::new(x, y);
            t.pointer(&cx, &ev(PointerKind::Drag, at.x, at.y, shift));
            assert_eq!(t.points, vec![Point::ZERO], "angle {angle}, ({x}, {y}) stays pending");
            assert!(t.shift_line.is_none());
            let at = axes * Point::new(x, 0.0);
            t.pointer(&cx, &ev(PointerKind::Drag, at.x, at.y, shift));
            assert_eq!(t.shift_line.is_some(), x.abs() >= 1.0);
            t.clear();
        }
    }
    cx.constrain_angle = 0.0;
    // A pending diagonal released without locking makes the ordinary dot at the press.
    t.pointer(&cx, &ev(PointerKind::Down, 20.0, 20.0, shift));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 30.0, 30.0, shift));
    assert!(matches!(&acts[0], Action::Exec(c, v) if c == "path.blob" && v["points"] == json!([[20.0, 20.0]])), "{acts:?}");
}

/// Alt switches the Blob Brush to the Smooth tool: held before the press, or pressed before the
/// drag has moved, the cursor shows the Smooth tool, the drag shows a thin line and smooths the
/// selected paths (`path.smoothRegion`) instead of painting. Shift does not
/// constrain a smoothing drag, a stroke that has moved keeps painting when Alt goes down, and
/// with nothing selected the release changes no path.
#[test]
fn blob_brush_alt_switches_to_the_smooth_tool() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = ToolContext { measurement_labels: true, ..cx(&d, &s, &p) };
    let alt = Mods { alt: true, ..Default::default() };
    let at = Point::new(50.0, 50.0);
    let mut t = GestureTool::new("blobBrush");
    assert_eq!(t.cursor(&cx, at, alt), Cursor::Smooth);
    assert_eq!(t.cursor(&cx, at, Mods::default()), Cursor::BlobBrush);
    let stroke = [(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)];
    let acts = drag_held(&mut t, &cx, &stroke, alt);
    assert!(!acts.iter().flatten().any(|a| matches!(a, Action::Exec(c, _) | Action::Preview(c, _) if c == "path.blob")), "{acts:?}");
    assert_eq!(acts.last(), Some(&vec![Action::Commit]), "{acts:?}");
    let v = smoothed(&acts).unwrap_or_else(|| panic!("{acts:?}"));
    assert_eq!(
        v,
        json!({"points": [[50.0, 150.0], [150.0, 150.0], [250.0, 160.0]], "radius": cx.tol(12.0), "fidelity": cx.tol(SMOOTH_FIDELITY), "smoothness": SMOOTH_SMOOTHNESS})
    );
    // Mid-drag the cursor stays the Smooth tool's when Alt is let go, and the line is thin with
    // no length label.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0).with_mods(alt));
    assert_eq!(t.cursor(&cx, at, Mods::default()), Cursor::Smooth);
    let o = t.overlays(&cx);
    assert!(o.iter().any(|o| matches!(o, Overlay::Path { width, .. } if *width == 1.0)), "{o:?}");
    assert!(!o.iter().any(|o| matches!(o, Overlay::Measure { .. })), "{o:?}");
    // After another tool is chosen mid-drag, the smoothing done so far is kept, the Blob Brush
    // shows its own cursor when it is chosen again, and so does the Pencil after a drag that Alt
    // key toggles to Smooth Tool made smooth.
    assert_eq!(t.deactivate(&cx), vec![Action::Commit]);
    assert_eq!(t.cursor(&cx, at, Mods::default()), Cursor::BlobBrush);
    let mut pencil = GestureTool::new("pencil");
    pencil.set_option("altSmooth", &json!(true));
    pencil.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0).with_mods(alt));
    pencil.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0).with_mods(alt));
    assert_eq!(pencil.deactivate(&cx), vec![Action::Commit]);
    assert_eq!(pencil.cursor(&cx, at, Mods::default()), Cursor::PencilNew);
    // Alt pressed before the drag has moved smooths too, and Shift leaves the points where the
    // pointer went.
    let alt_shift = Mods { alt: true, shift: true, ..Default::default() };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 170.0).with_mods(alt_shift));
    let acts = [t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 160.0).with_mods(alt_shift))];
    let v = smoothed(&acts).unwrap_or_else(|| panic!("{acts:?}"));
    assert_eq!(v["points"], json!([[50.0, 150.0], [150.0, 170.0], [250.0, 160.0]]));
    // A stroke that has moved keeps painting with Alt down.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    assert_eq!(t.cursor(&cx, at, alt), Cursor::BlobBrush);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 150.0).with_mods(alt));
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0).with_mods(alt));
    assert!(matches!(acts.as_slice(), [Action::Exec(c, v)] if c == "path.blob" && v["points"].as_array().unwrap().len() == 4), "{acts:?}");
    // So does a stroke that has moved too little to add a point.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 50.25, 150.0));
    assert_eq!(t.cursor(&cx, at, alt), Cursor::BlobBrush);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0).with_mods(alt));
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0).with_mods(alt));
    assert!(matches!(acts.as_slice(), [Action::Exec(c, _)] if c == "path.blob"), "{acts:?}");
    // Alt pressed while the pointer stands still at the press point does not paint on the release.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    assert_eq!(t.cursor(&cx, at, alt), Cursor::Smooth);
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 50.0, 150.0).with_mods(alt));
    assert!(acts.is_empty(), "{acts:?}");
    // A release away from the press point with no drag before it paints when Alt goes down.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 150.0).with_mods(alt));
    assert!(matches!(acts.as_slice(), [Action::Exec(c, _)] if c == "path.blob"), "{acts:?}");
    // With nothing selected an Alt drag sends nothing.
    let none = Selection::default();
    let empty = crate::testutil::cx(&d, &none, &p);
    let acts = drag_held(&mut t, &empty, &stroke, alt);
    assert!(acts.iter().all(|a| a.is_empty()), "{acts:?}");
}

/// #3799: Shift held at the press draws a straight Pencil line from the press point, at 45°
/// steps from the Constrain Angle, previewed as it is dragged; the Paintbrush keeps following
/// the hand.
#[test]
fn pencil_shift_draws_a_straight_line_at_45_degree_steps() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let shift = Mods { shift: true, ..Default::default() };
    let pts = |acts: &[Vec<Action>]| -> Vec<Vec<(f64, f64)>> {
        acts.iter()
            .filter_map(|a| a.iter().find_map(|a| if let Action::Preview(_, v) = a { Some(v["points"].clone()) } else { None }))
            .map(|v| v.as_array().unwrap().iter().map(|q| (q[0].as_f64().unwrap(), q[1].as_f64().unwrap())).collect())
            .collect()
    };
    let angle = |q: (f64, f64), from: (f64, f64)| (-(q.1 - from.1)).atan2(q.0 - from.0).to_degrees();
    let mut t = GestureTool::new("pencil");
    // A wavy drag heading up and right at about 40°: a line at 45°, as long as the drag.
    let acts = drag_held(&mut t, &cx, &[(0.0, 0.0), (30.0, -10.0), (50.0, -60.0), (100.0, -84.0)], shift);
    let all = pts(&acts);
    assert!(all.iter().all(|v| v.len() == 2 && v[0] == (0.0, 0.0)), "{all:?}");
    let end = *all.last().unwrap().last().unwrap();
    assert!((angle(end, (0.0, 0.0)) - 45.0).abs() < 1e-9, "{end:?}");
    assert!((end.0.hypot(end.1) - 100f64.hypot(84.0)).abs() < 1e-9, "{end:?}");
    let last = acts.last().unwrap();
    assert!(matches!(&last[0], Action::Preview(_, v) if v["closed"] == false) && last[1] == Action::Commit, "{last:?}");
    // The steps turn with the Constrain Angle: at 30°, a drag at 40° gives 30°, one at 60° gives 75°.
    cx.constrain_angle = 30.0;
    for (to, want) in [((100.0, -84.0), 30.0), ((50.0, -86.6), 75.0)] {
        let all = pts(&drag_held(&mut t, &cx, &[(10.0, 10.0), (to.0 + 10.0, to.1 + 10.0)], shift));
        let end = *all.last().unwrap().last().unwrap();
        assert!((angle(end, (10.0, 10.0)) - want).abs() < 1e-9, "{to:?}: {all:?}");
    }
    // Without Shift, and with the Paintbrush, the stroke follows the hand.
    for (id, m) in [("pencil", Mods::default()), ("paintbrush", shift)] {
        let mut t = GestureTool::new(id);
        let all = pts(&drag_held(&mut t, &cx, &[(0.0, 0.0), (30.0, -10.0), (50.0, -60.0)], m));
        assert_eq!(all.last().unwrap().len(), 3, "{id}: {all:?}");
    }
}

/// #3799: a Shift line shows no Smart Guides, at its press or while it is dragged, and Alt at its
/// release leaves it open.
#[test]
fn pencil_shift_line_shows_no_guides_and_stays_open_with_alt() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = GestureTool::new("pencil");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 102.0, 98.0).with_mods(shift));
    assert!(t.overlays(&cx).is_empty(), "the press: {:?}", t.overlays(&cx));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 140.0).with_mods(shift));
    assert!(t.overlays(&cx).is_empty(), "{:?}", t.overlays(&cx));
    let shift_alt = Mods { shift: true, alt: true, ..Default::default() };
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 300.0, 140.0).with_mods(shift_alt));
    assert!(matches!(&acts[0], Action::Preview(_, v) if v["closed"] == false && v["points"].as_array().unwrap().len() == 2), "{acts:?}");
}

/// Before a press, the Pencil shows its straight-line cursor exactly when the press would draw a
/// straight line; once the press is down, and with the Paintbrush, Shift leaves the tool's own
/// cursor.
#[test]
fn pencil_shows_the_straight_line_cursor_when_a_press_draws_a_line() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let at = Point::new(0.0, 0.0);
    let shift = Mods { shift: true, ..Default::default() };
    let alt = Mods { alt: true, ..Default::default() };
    let shift_alt = Mods { shift: true, alt: true, ..Default::default() };
    // The last drag's preview: two points for a line, all three for a freehand stroke, none
    // for a smoothing drag.
    let straight = |acts: &[Vec<Action>]| {
        acts[acts.len() - 2].iter().any(|a| matches!(a, Action::Preview(_, v) if v["points"].as_array().is_some_and(|q| q.len() == 2)))
    };
    for alt_smooth in [false, true] {
        for m in [Mods::default(), shift, alt, shift_alt] {
            let mut t = GestureTool::new("pencil");
            t.set_option("altSmooth", &json!(alt_smooth));
            let shown = t.cursor(&cx, at, m) == Cursor::PencilStraight;
            let drawn = straight(&drag_held(&mut t, &cx, &[(0.0, 0.0), (30.0, -10.0), (50.0, -60.0)], m));
            assert_eq!(shown, drawn, "altSmooth {alt_smooth}, {m:?}");
        }
    }
    let mut t = GestureTool::new("pencil");
    assert_eq!(t.cursor(&cx, at, Mods::default()), Cursor::PencilNew);
    assert_eq!(t.cursor(&cx, at, shift), Cursor::PencilStraight);
    assert_eq!(t.cursor(&cx, at, alt), Cursor::PencilStraight, "Alt alone draws a line at any angle");
    assert_eq!(t.cursor(&cx, at, shift_alt), Cursor::PencilStraight, "Alt at the release leaves a straight line open");
    // While the line is drawn, the Pencil's own cursor; after the release, Shift shows it again.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0).with_mods(shift));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 40.0, -10.0).with_mods(shift));
    assert_eq!(t.cursor(&cx, at, shift), Cursor::Pencil, "while the line is drawn");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 40.0, -10.0).with_mods(shift));
    assert_eq!(t.cursor(&cx, at, shift), Cursor::PencilStraight, "after the release");
    // Shift pressed during a freehand stroke doesn't make it a line.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 40.0, -10.0).with_mods(shift));
    assert_eq!(t.cursor(&cx, at, shift), Cursor::Pencil, "a freehand stroke");
    assert_eq!(GestureTool::new("paintbrush").cursor(&cx, at, shift), Cursor::Paintbrush);
    assert_eq!(Cursor::PencilStraight.precise(), Cursor::Crosshair, "Use Precise Cursors");
}

/// While a stroke that redraws a selected path is drawn, its previews show the stroke as drawn,
/// joined at its start to the path, unfilled, and leave the path and the selection as they are;
/// the release (or a switch of tool mid-stroke) redraws the path.
#[test]
fn pencil_previews_a_redraw_as_the_stroke_drawn_and_redraws_at_the_release() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let mut t = GestureTool::new("pencil");
    t.set_option("fill", &json!(true));
    // Out from the path and back onto it: within Edit selected paths within all the way.
    let acts = drag(&mut t, &cx, &[(350.0, 304.0), (352.0, 308.0), (356.0, 309.0), (360.0, 303.0)], Mods::default());
    let (release, drawing) = acts.split_last().unwrap();
    let previews: Vec<&Value> = drawing.iter().flatten().filter_map(|a| if let Action::Preview(_, v) = a { Some(v) } else { None }).collect();
    assert!(!previews.is_empty(), "{acts:?}");
    for v in previews {
        assert!(v.get("redraw").is_none() && v["fill"] == false && v["keepSelected"] == false && v["preview"] == true, "{v}");
        assert_eq!(v["points"][0], json!([350.0, 300.0]), "joined to the path where it starts: {v}");
        assert_eq!(v["points"][1], json!([350.0, 304.0]), "{v}");
    }
    // A press beside the path and a wobble there: the preview leaves the path the way the stroke goes.
    let mut t = GestureTool::new("pencil");
    let mut hand = vec![(350.0, 302.0), (348.0, 302.0), (349.0, 301.0)];
    hand.extend((1..=10).map(|i| (350.0, 301.0 + 4.0 * f64::from(i))));
    let acts = drag(&mut t, &cx, &hand, Mods::default());
    let Some([Action::Preview(_, v)]) = acts.iter().rev().nth(1).map(Vec::as_slice) else { panic!("{acts:?}") };
    let pts = v["points"].as_array().unwrap();
    assert_eq!(pts[0], json!([350.0, 300.0]), "{v}");
    assert!(pts.len() > 8, "the stroke past the wobble stays: {v}");
    assert!(pts.iter().all(|q| q[0] == 350.0) && pts.windows(2).all(|w| w[0][1].as_f64() < w[1][1].as_f64()), "{v}");
    assert!(matches!(release.as_slice(), [Action::Preview(_, v), Action::Commit] if v["redraw"]["id"] == id.0 && v["fill"] == true), "{release:?}");
    // A switch of tool mid-stroke keeps the redraw too.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 350.0, 304.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 352.0, 320.0));
    let acts = t.deactivate(&cx);
    assert!(matches!(acts.as_slice(), [Action::Preview(_, v), Action::Commit] if v["redraw"]["id"] == id.0), "{acts:?}");
}

/// Before a press, the Pencil shows its new-path cursor (the star) exactly when the press draws
/// a new path: over an end of a selected open path, which the stroke continues, and over a
/// selected path, which it redraws, it does not. With nothing selected, with Edit Selected Paths
/// off and away from the paths, it does; while a stroke is drawn, it does not.
#[test]
fn pencil_shows_the_star_before_a_press_that_draws_a_new_path() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    // The stroke edits the selected path when its previews continue or redraw it.
    let edits = |acts: &[Vec<Action>]| {
        acts.iter().flatten().any(|a| matches!(a, Action::Preview(_, v) if v.get("extend").is_some() || v.get("redraw").is_some()))
    };
    let (end, middle, away) = (Point::new(405.0, 303.0), Point::new(350.0, 304.0), Point::new(350.0, 360.0));
    for edit_within in [12.0, 0.0] {
        for at in [end, Point::new(296.0, 302.0), middle, away, Point::new(200.0, 200.0)] {
            let mut t = GestureTool::new("pencil");
            t.set_option("editWithin", &json!(edit_within));
            let shown = t.cursor(&cx, at, Mods::default()) == Cursor::PencilNew;
            let acts = drag(&mut t, &cx, &[(at.x, at.y), (360.0, 330.0), (420.0, 350.0)], Mods::default());
            assert_eq!(shown, !edits(&acts), "editWithin {edit_within} at {at:?}");
        }
    }
    let mut t = GestureTool::new("pencil");
    assert_eq!(t.cursor(&cx, end, Mods::default()), Cursor::PencilContinue, "over an end the stroke continues");
    assert_eq!(t.cursor(&cx, middle, Mods::default()), Cursor::Pencil, "over the path the stroke redraws");
    assert_eq!(t.cursor(&cx, away, Mods::default()), Cursor::PencilNew, "away from the path");
    // While a stroke is drawn, the Pencil's own cursor.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, away.x, away.y));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 380.0, 380.0));
    assert_eq!(t.cursor(&cx, Point::new(380.0, 380.0), Mods::default()), Cursor::Pencil, "while a stroke is drawn");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 380.0, 380.0));
    assert_eq!(t.cursor(&cx, away, Mods::default()), Cursor::PencilNew, "after the release");
    // With nothing selected, every press draws a new path.
    let none = Selection::default();
    let cx_none = crate::testutil::cx(&d, &none, &p);
    assert_eq!(GestureTool::new("pencil").cursor(&cx_none, middle, Mods::default()), Cursor::PencilNew, "nothing selected");
    // Shift held: a straight line, with its own cursor; the Paintbrush keeps its cursor.
    let shift = Mods { shift: true, ..Default::default() };
    assert_eq!(GestureTool::new("pencil").cursor(&cx, away, shift), Cursor::PencilStraight);
    assert_eq!(GestureTool::new("paintbrush").cursor(&cx, away, Mods::default()), Cursor::Paintbrush);
}

/// #3799: a Shift line started on an end of a selected open path continues the path from that
/// end, constrained from the end itself.
#[test]
fn pencil_shift_line_continues_a_selected_path_from_its_end() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let mut t = GestureTool::new("pencil");
    // Pressed 5 pt off the end, released 100 pt right and 4 pt above it.
    let acts = drag_held(&mut t, &cx, &[(405.0, 303.0), (450.0, 290.0), (500.0, 296.0)], Mods { shift: true, ..Default::default() });
    let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
    assert_eq!(v["extend"], json!({"id": id.0, "end": "end"}));
    assert_eq!(v["points"], json!([[400.0, 300.0], [400.0 + 100f64.hypot(4.0), 300.0]]));
}

/// Before a press over an end of a selected open path, the Pencil shows its continuation cursor
/// exactly when the press continues the path, freehand or with a straight line; away from the
/// ends, with nothing selected, with Edit Selected Paths off, once the press is down and with
/// the Paintbrush, it does not.
#[test]
fn pencil_shows_the_continuation_cursor_over_an_end_a_line_continues() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let shift = Mods { shift: true, ..Default::default() };
    let alt = Mods { alt: true, ..Default::default() };
    let shift_alt = Mods { shift: true, alt: true, ..Default::default() };
    // The release's stroke continues the path.
    let continues =
        |acts: &[Vec<Action>]| acts.last().and_then(|a| a.first()).is_some_and(|a| matches!(a, Action::Preview(_, v) if v.get("extend").is_some()));
    for alt_smooth in [false, true] {
        for m in [Mods::default(), shift, alt, shift_alt] {
            for (at, other_end) in [(Point::new(405.0, 303.0), (500.0, 296.0)), (Point::new(296.0, 302.0), (200.0, 310.0))] {
                let mut t = GestureTool::new("pencil");
                t.set_option("altSmooth", &json!(alt_smooth));
                let shown = t.cursor(&cx, at, m) == Cursor::PencilContinue;
                let acts = drag_held(&mut t, &cx, &[(at.x, at.y), (450.0, 250.0), other_end], m);
                assert_eq!(shown, continues(&acts), "altSmooth {alt_smooth}, {m:?} at {at:?}");
            }
        }
    }
    let mut t = GestureTool::new("pencil");
    let end = Point::new(405.0, 303.0);
    assert_eq!(t.cursor(&cx, end, shift), Cursor::PencilContinue);
    assert_eq!(t.cursor(&cx, end, alt), Cursor::PencilContinue, "Alt alone continues at any angle");
    assert_eq!(t.cursor(&cx, end, Mods::default()), Cursor::PencilContinue, "a freehand stroke continues it too");
    assert_eq!(t.cursor(&cx, Point::new(350.0, 360.0), shift), Cursor::PencilStraight, "away from the ends");
    // While the line is drawn, the Pencil's own cursor.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, end.x, end.y).with_mods(shift));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 450.0, 303.0).with_mods(shift));
    assert_eq!(t.cursor(&cx, end, shift), Cursor::Pencil, "while the line is drawn");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 450.0, 303.0).with_mods(shift));
    // Edit Selected Paths off: the press draws a new line.
    t.set_option("editWithin", &json!(0.0));
    assert_eq!(t.cursor(&cx, end, shift), Cursor::PencilStraight, "Edit Selected Paths off");
    let none = Selection::default();
    let cx_none = crate::testutil::cx(&d, &none, &p);
    assert_eq!(GestureTool::new("pencil").cursor(&cx_none, end, shift), Cursor::PencilStraight, "nothing selected");
    assert_eq!(GestureTool::new("paintbrush").cursor(&cx, end, shift), Cursor::Paintbrush);
    assert_eq!(Cursor::PencilContinue.precise(), Cursor::Crosshair, "Use Precise Cursors");
}

/// A Pencil stroke continuing a selected path shows the continuation cursor while a release would
/// connect it to an open end of another path selected at the press, and the closing ring while a
/// release would close the path because the stroke ends within Close Paths When Ends Are Within
/// of the path's other end, a straight line too; the release does what the cursor showed.
#[test]
fn a_continued_stroke_shows_where_it_connects_or_closes() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let add = |d: &mut vectorcraft_doc::Document, pts: &[(f64, f64)]| {
        let id = d.alloc_id();
        let mut els = vec![craft_geom::PathEl::MoveTo(Point::new(pts[0].0, pts[0].1))];
        els.extend(pts[1..].iter().map(|&(x, y)| craft_geom::PathEl::LineTo(Point::new(x, y))));
        let pd = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(els));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, pd, vectorcraft_doc::Appearance::default_art())).unwrap();
        id
    };
    let a = add(&mut d, &[(300.0, 300.0), (400.0, 300.0), (400.0, 400.0)]);
    let b = add(&mut d, &[(500.0, 500.0), (600.0, 500.0)]);
    let p = paint();
    let mut both = Selection::default();
    both.set([a, b]);
    let mut cx = cx(&d, &both, &p);
    cx.smart_guides = false;
    cx.snap_to_point = false;
    let none = Mods::default();
    let shift = Mods { shift: true, ..Default::default() };
    // Runs a stroke from `pts[0]`, giving the cursor at its last point before the release and the
    // release's `path.freehand` parameters.
    let run = |t: &mut GestureTool, pts: &[(f64, f64)], m: Mods| {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1).with_mods(m));
        for &(x, y) in &pts[1..] {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y).with_mods(m));
        }
        let (x, y) = pts[pts.len() - 1];
        let shown = t.cursor(&cx, Point::new(x, y), m);
        let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, x, y).with_mods(m));
        let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
        (shown, v.clone())
    };
    let mut t = GestureTool::new("pencil");
    // To the other selected path's start: it connects, and doesn't close.
    let (shown, v) = run(&mut t, &[(400.0, 400.0), (450.0, 450.0), (498.0, 502.0)], none);
    assert_eq!(shown, Cursor::PencilContinue, "near the other path's end");
    assert_eq!(
        (v["extend"].clone(), v["connect"].clone(), v["closed"].clone()),
        (json!({"id": a.0, "end": "end"}), json!({"id": b.0, "end": "start"}), json!(false))
    );
    // Back near the path's own start (10 px from it): the ring, and the release closes it.
    let (shown, v) = run(&mut t, &[(400.0, 400.0), (350.0, 420.0), (290.0, 380.0), (292.0, 306.0)], none);
    assert_eq!(shown, Cursor::PencilClose, "near the path's other end");
    assert_eq!((v["extend"].clone(), v["closed"].clone()), (json!({"id": a.0, "end": "end"}), json!(true)));
    assert!(v.get("connect").is_none(), "{v}");
    // Farther than Close Paths When Ends Are Within (15 px): no ring, and it stays open.
    let (shown, v) = run(&mut t, &[(400.0, 400.0), (350.0, 420.0), (290.0, 380.0), (290.0, 330.0)], none);
    assert_eq!((shown, v["closed"].clone()), (Cursor::Pencil, json!(false)), "away from the other end");
    // A straight line from the end to near the start: the ring, and it closes the path.
    let (shown, v) = run(&mut t, &[(400.0, 400.0), (350.0, 350.0), (306.0, 306.0)], shift);
    assert_eq!(shown, Cursor::PencilClose, "a straight line near the other end");
    assert_eq!((v["points"].as_array().map(Vec::len), v["closed"].clone()), (Some(2), json!(true)));
    // Close Paths When Ends Are Within off: neither ring nor close.
    t.set_option("closeWithin", &json!(0.0));
    let (shown, v) = run(&mut t, &[(400.0, 400.0), (350.0, 420.0), (290.0, 380.0), (292.0, 306.0)], none);
    assert_eq!((shown, v["closed"].clone()), (Cursor::Pencil, json!(false)), "at 0 px");
}

/// The continuation cursor tests where the release ends, after snapping, not the pointer: here
/// Snap to Grid moves a stroke's end from 13 pt away from another selected path's end (outside Edit
/// Selected Paths' 12 px) to 9 pt away, so the release connects, and the cursor says so.
#[test]
fn the_continuation_cursor_follows_the_snapped_release() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let add = |d: &mut vectorcraft_doc::Document, a: (f64, f64), b: (f64, f64)| {
        let id = d.alloc_id();
        let els = vec![craft_geom::PathEl::MoveTo(Point::new(a.0, a.1)), craft_geom::PathEl::LineTo(Point::new(b.0, b.1))];
        let pd = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(els));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, pd, vectorcraft_doc::Appearance::default_art())).unwrap();
        id
    };
    // On the 9 pt grid.
    let a = add(&mut d, (306.0, 306.0), (405.0, 405.0));
    let b = add(&mut d, (504.0, 504.0), (603.0, 504.0));
    let p = paint();
    let mut both = Selection::default();
    both.set([a, b]);
    let mut cx = cx(&d, &both, &p);
    cx.smart_guides = false;
    cx.snap_to_point = false;
    cx.snap_to_grid = true;
    let mut t = GestureTool::new("pencil");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 405.0, 405.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 460.0, 450.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 517.0, 504.0));
    assert_eq!(t.cursor(&cx, Point::new(517.0, 504.0), Mods::default()), Cursor::PencilContinue);
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 517.0, 504.0));
    let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!(v["connect"], json!({"id": b.0, "end": "start"}), "{v}");
}

/// #3846: Alt during a Shift line doesn't promise a close the release can't do, and with Alt
/// Toggles to Smooth, Alt pressed after the press doesn't turn the line into a smoothing drag.
#[test]
fn pencil_shift_line_ignores_alt_for_cursor_and_smoothing() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let shift = Mods { shift: true, ..Default::default() };
    let shift_alt = Mods { shift: true, alt: true, ..Default::default() };
    let mut t = GestureTool::new("pencil");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0).with_mods(shift));
    assert_eq!(t.cursor(&cx, Point::new(0.0, 0.0), shift_alt), Cursor::Pencil);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 0.0, 0.0).with_mods(shift));

    let mut t = GestureTool::new("pencil");
    t.alt_smooth = true;
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0).with_mods(shift));
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 80.0, 0.0).with_mods(shift_alt));
    assert!(matches!(acts.as_slice(), [Action::Begin(_), Action::Preview(..)]), "{acts:?}");
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 80.0, 0.0).with_mods(shift_alt));
    assert!(matches!(&acts[0], Action::Preview(_, v) if v["points"].as_array().unwrap().len() == 2), "{acts:?}");
}

/// #3846: a Shift line dragged back to its press point has no line: the preview is cancelled
/// and the release commits nothing (not the previous end of the line).
#[test]
fn pencil_shift_line_back_at_the_press_point_draws_nothing() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let shift = Mods { shift: true, ..Default::default() };
    // Released back at the press point, and dragged back there first.
    for back_in_drag in [false, true] {
        let mut t = GestureTool::new("pencil");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0).with_mods(shift));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 80.0, 0.0).with_mods(shift));
        let mut acts = vec![];
        if back_in_drag {
            // The shown line goes as soon as the pointer is back, not only at the release.
            let back = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 0.2, 0.0).with_mods(shift));
            assert_eq!(back, vec![Action::Cancel]);
            acts.extend(back);
        }
        acts.extend(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 0.2, 0.0).with_mods(shift)));
        assert!(acts.contains(&Action::Cancel), "{back_in_drag}: {acts:?}");
        assert!(!acts.contains(&Action::Commit) && !acts.iter().any(|a| matches!(a, Action::Preview(..))), "{back_in_drag}: {acts:?}");
    }
}

/// #3799: Alt held at the press draws a straight Pencil line at any angle from the press point
/// to the pointer, previewed as it is dragged, and left open by a release with Alt still held;
/// with Shift too it keeps Shift's 45° steps. Alt pressed after the press keeps the stroke
/// freehand and closes it at the release, and the Paintbrush keeps following the hand.
#[test]
fn pencil_alt_at_the_press_draws_a_straight_line_at_any_angle() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let alt = Mods { alt: true, ..Default::default() };
    let pts = |acts: &[Vec<Action>]| -> Vec<Vec<(f64, f64)>> {
        acts.iter()
            .filter_map(|a| a.iter().find_map(|a| if let Action::Preview(_, v) = a { Some(v["points"].clone()) } else { None }))
            .map(|v| v.as_array().unwrap().iter().map(|q| (q[0].as_f64().unwrap(), q[1].as_f64().unwrap())).collect())
            .collect()
    };
    let wavy = [(0.0, 0.0), (30.0, -10.0), (50.0, -60.0), (100.0, -84.0)];
    let mut t = GestureTool::new("pencil");
    assert_eq!(t.cursor(&cx, Point::new(0.0, 0.0), alt), Cursor::PencilStraight, "before the press");
    let acts = drag_held(&mut t, &cx, &wavy, alt);
    let all = pts(&acts);
    assert_eq!(all.len(), 4, "{all:?}");
    assert!(all.iter().all(|v| v.len() == 2 && v[0] == (0.0, 0.0)), "{all:?}");
    assert_eq!(all[1][1], (50.0, -60.0), "the preview follows the pointer at its own angle");
    assert_eq!(all[3][1], (100.0, -84.0), "{all:?}");
    let last = acts.last().unwrap();
    assert!(matches!(&last[0], Action::Preview(_, v) if v["closed"] == false) && last[1] == Action::Commit, "{last:?}");
    // While the line is drawn, Alt shows no closing ring.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 40.0, 10.0).with_mods(alt));
    assert_eq!(t.cursor(&cx, Point::new(40.0, 10.0), alt), Cursor::Pencil);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 40.0, 10.0).with_mods(alt));
    // Shift with Alt: 45° steps.
    let all = pts(&drag_held(&mut t, &cx, &wavy, Mods { shift: true, alt: true, ..Default::default() }));
    let end = *all.last().unwrap().last().unwrap();
    assert!(((-end.1).atan2(end.0).to_degrees() - 45.0).abs() < 1e-9, "{end:?}");
    // Alt pressed after the press: freehand, closed at the release.
    let acts = drag(&mut t, &cx, &wavy, alt);
    assert_eq!(pts(&acts).last().unwrap().len(), 4, "{acts:?}");
    assert!(matches!(&acts.last().unwrap()[0], Action::Preview(_, v) if v["closed"] == true), "{acts:?}");
    // The Paintbrush with Alt held follows the hand and closes.
    let mut b = GestureTool::new("paintbrush");
    let acts = drag_held(&mut b, &cx, &wavy, alt);
    assert_eq!(pts(&acts).last().unwrap().len(), 4, "{acts:?}");
    assert!(matches!(&acts.last().unwrap()[0], Action::Preview(_, v) if v["closed"] == true), "{acts:?}");
}

/// #3799: with Alt key toggles to Smooth Tool on, Alt held at the press smooths as before and
/// draws no line.
#[test]
fn pencil_alt_with_alt_to_smooth_on_smooths_instead_of_drawing_a_line() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("pencil");
    t.set_option("altSmooth", &json!(true));
    let acts = drag_held(&mut t, &cx, &[(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)], alt);
    assert!(!acts.iter().flatten().any(|a| matches!(a, Action::Preview(c, _) if c == "path.freehand")), "{acts:?}");
    assert_eq!(acts.last(), Some(&vec![Action::Commit]), "{acts:?}");
    assert!(smoothed(&acts).is_some_and(|v| v["points"].as_array().unwrap().len() == 3), "{acts:?}");
}

/// While Alt switches the Pencil to the Smooth tool, the Pencil smooths within the Smooth tool's
/// radius at any Edit selected paths Within value, 0 included.
#[test]
fn pencil_alt_smooths_within_the_smooth_tools_radius() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let pts = [(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)];
    let radius = |acts: &[Vec<Action>]| match smoothed(acts) {
        Some(v) => v["radius"].as_f64().unwrap(),
        None => panic!("expected path.smoothRegion, got: {acts:?}"),
    };
    let alt = Mods { alt: true, ..Default::default() };
    for zoom in [1.0, 2.0] {
        cx.zoom = zoom;
        let want = radius(&drag(&mut GestureTool::new("smooth"), &cx, &pts, Mods::default()));
        for within in [0.0, 5.0, 40.0] {
            let mut t = GestureTool::new("pencil");
            t.set_option("altSmooth", &json!(true));
            t.set_option("editWithin", &json!(within));
            assert_eq!(radius(&drag_held(&mut t, &cx, &pts, alt)), want, "zoom {zoom}, editWithin {within}");
        }
    }
}

/// The dashed paths among the overlays.
fn bands(t: &GestureTool, cx: &ToolContext) -> Vec<craft_geom::BezPath> {
    t.overlays(cx)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Path { path, dashed: true, .. } => Some(path),
            Overlay::SharedPath { path, dash: Some(_), .. } => Some((*path).clone()),
            _ => None,
        })
        .collect()
}

/// How far `q` is from the polyline through `pts`.
fn dist_to_drag(q: Point, pts: &[Point]) -> f64 {
    pts.windows(2)
        .map(|w| {
            let ab = w[1] - w[0];
            let t = if ab.hypot2() > 0.0 { ((q - w[0]).dot(ab) / ab.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
            q.distance(w[0] + ab * t)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Check the band a smoothing drag through the tool's points shows at radius `r`: one dashed path,
/// every point of which is `r` from the drag, around an area that holds every point nearer than `r`
/// and none farther. Returns the path.
fn check_band(t: &GestureTool, cx: &ToolContext, r: f64) -> craft_geom::BezPath {
    use craft_geom::kurbo::Shape;
    let pts = &t.points;
    let found = bands(t, cx);
    let [outline] = found.as_slice() else { panic!("one band, got {found:?}") };
    for seg in outline.segments() {
        for s in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let q = seg.eval(s);
            let dq = dist_to_drag(q, pts);
            assert!((dq - r).abs() < 0.02 * r, "{q:?} on the outline is {dq} from the drag, radius {r}");
        }
    }
    let kept = t.band.take();
    let areas: Vec<_> = kept.iter().flat_map(|b| b.tiles.values().map(|t| t.area.to_bezpath())).collect();
    t.band.set(kept);
    let b = outline.bounding_box();
    let mut probes = 0;
    for i in 0..=80 {
        for j in 0..=80 {
            let q = Point::new(b.x0 - r + (b.width() + 2.0 * r) * f64::from(i) / 80.0, b.y0 - r + (b.height() + 2.0 * r) * f64::from(j) / 80.0);
            let dq = dist_to_drag(q, pts);
            let inside = areas.iter().any(|a| a.contains(q));
            if dq < 0.97 * r {
                assert!(inside, "{q:?} {dq} from the drag is inside the band, radius {r}");
                probes += 1;
            } else if dq > 1.03 * r {
                assert!(!inside, "{q:?} {dq} from the drag is outside the band, radius {r}");
            }
        }
    }
    assert!(probes > 100, "{probes}");
    outline.clone()
}

/// While a smoothing drag has a selected path to smooth, it shows dashed the band its release smooths:
/// everything within the radius it sends of the drag, round at both ends, around the drag's thin
/// line. Alt smoothing with the Pencil, Paintbrush and Blob Brush shows it too; a drag with nothing
/// selected and a Blob Brush stroke that paints do not.
#[test]
fn smoothing_drag_shows_the_band_it_smooths() {
    use craft_geom::kurbo::{ParamCurveArclen, Shape};
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let none = Selection::default();
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let pts = [(50.0, 150.0), (150.0, 150.0)];
    for zoom in [1.0, 2.0, 0.5, 200.0] {
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        cx.zoom = zoom;
        let acts = drag(&mut GestureTool::new("smooth"), &cx, &pts, Mods::default());
        let r = match smoothed(&acts) {
            Some(v) => v["radius"].as_f64().unwrap_or(0.0),
            None => panic!("expected path.smoothRegion, got: {acts:?}"),
        };
        for (id, alt_smooth, m) in [("smooth", false, Mods::default()), ("pencil", true, alt), ("paintbrush", false, alt), ("blobBrush", false, alt)]
        {
            let mut t = GestureTool::new(id);
            t.set_option("altSmooth", &json!(alt_smooth));
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1).with_mods(m));
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, pts[1].0, pts[1].1).with_mods(m));
            let band = check_band(&t, &cx, r);
            let b = band.bounding_box();
            let near = |a: f64, w: f64| (a - w).abs() < 0.02 * r;
            assert!(near(b.x0, 50.0 - r) && near(b.x1, 150.0 + r) && near(b.y0, 150.0 - r) && near(b.y1, 150.0 + r), "{id} at zoom {zoom}: {b:?}");
            // The whole outline shows: two sides and two half circles.
            let length: f64 = band.segments().map(|s| s.arclen(1e-6 * r)).sum();
            let want = 200.0 + 2.0 * std::f64::consts::PI * r;
            assert!((length - want).abs() < 0.02 * want, "{id} at zoom {zoom}: outline {length}, band {want}");
            assert!(
                t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { width, dashed: false, .. } if *width == 1.0)),
                "{id}: the drag's line"
            );
        }
        // Nothing selected: the release smooths nothing, so no band shows.
        let mut empty = crate::testutil::cx(&d, &none, &p);
        empty.zoom = zoom;
        let mut t = GestureTool::new("smooth");
        t.pointer(&empty, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1));
        t.pointer(&empty, &PointerEvent::new(PointerKind::Drag, pts[1].0, pts[1].1));
        assert!(bands(&t, &empty).is_empty());
        // A Blob Brush stroke that paints shows its own area, not the band.
        let mut t = GestureTool::new("blobBrush");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, pts[1].0, pts[1].1));
        assert!(bands(&t, &cx).is_empty());
    }
}

/// The band shown while a long drag goes on, grown step by step, is one outline that holds every
/// point within the radius of the drag and none farther, whether the drag crosses itself or runs
/// on across the page; a zoom change mid-drag with the pointer still asks for frames until the band
/// covers the whole drag at the new radius, and the next drag does not keep the last one's band.
#[test]
fn smoothing_band_follows_a_long_drag() {
    use craft_geom::kurbo::Shape;
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    // A curve that crosses itself, and one that runs on across the page.
    let crossing: Vec<Point> =
        (0..240).map(|i| f64::from(i) * 0.05).map(|a| Point::new(250.0 + 80.0 * (a * 1.3).sin(), 250.0 + 60.0 * (a * 0.7).cos())).collect();
    let across: Vec<Point> =
        (0..900).map(f64::from).map(|i| Point::new(20.0 + 0.5 * i, 250.0 + 100.0 * (i * 0.05).sin() + 30.0 * (i * 0.37).sin())).collect();
    for pts in [crossing, across] {
        cx.zoom = 1.0;
        let mut t = GestureTool::new("smooth");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].x, pts[0].y));
        for q in &pts[1..] {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, q.x, q.y));
            assert_eq!(bands(&t, &cx).len(), 1);
        }
        check_band(&t, &cx, cx.tol(12.0));
        assert!(!t.overlays_pending(), "the band covers the drag");
        // The view zooms in mid-drag while the pointer holds still: the tool asks for frames until
        // the band covers the whole drag at the new radius.
        cx.zoom = 2.0;
        let mut frames = 1;
        bands(&t, &cx);
        while t.overlays_pending() {
            assert!(frames <= pts.len(), "the band reaches the whole drag");
            bands(&t, &cx);
            frames += 1;
        }
        let n = t.points.len();
        assert_eq!(frames, (n - 1).div_ceil(BAND_STEP * BAND_STEPS_PER_CALL), "frames for {n} points");
        check_band(&t, &cx, cx.tol(12.0));
        assert!(!t.overlays_pending());
        // Once finished, the band shows as the same shared path each frame.
        let band_of = |t: &GestureTool| {
            t.overlays(&cx).into_iter().find_map(|o| if let Overlay::SharedPath { path, dash: Some(_), .. } = o { Some(path) } else { None })
        };
        let (a, b) = (band_of(&t), band_of(&t));
        assert!(a.zip(b).is_some_and(|(a, b)| std::sync::Arc::ptr_eq(&a, &b)), "the band is not made again");
        let last = pts[pts.len() - 1];
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, last.x, last.y));
        // The next drag shows only its own band.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 450.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 420.0, 450.0));
        let b = check_band(&t, &cx, cx.tol(12.0)).bounding_box();
        assert!(b.x0 > 390.0 && b.y0 > 440.0, "{b:?}");
    }
}

/// A segment of a drag too long for the squares at the current zoom (a jump drawn zoomed out,
/// viewed zoomed in, or one reaching far off the page) shows as the two sides of its band, and the
/// band goes on past it: the parts dragged before and after it show, and nothing stays pending.
/// Two such segments that cross show no edge inside each other's band, and one that runs back
/// along another shows its sides once.
#[test]
fn smoothing_band_shows_a_segment_too_long_for_its_squares() {
    use craft_geom::kurbo::{ParamCurveArclen, Shape};
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let before = [Point::new(100.0, 100.0), Point::new(130.0, 100.0)];
    let after = [Point::new(20_100.0, 100.0), Point::new(20_100.0, 130.0), Point::new(20_130.0, 130.0)];
    let far = [Point::new(1e17, 100.0)];
    let crossing = [(100.0, 100.0), (30_100.0, 100.0), (30_100.0, 130.0), (15_100.0, -20_000.0), (15_130.0, -20_000.0)].map(Point::from);
    let back = [(100.0, 100.0), (30_100.0, 100.0), (130.0, 100.0)].map(Point::from);
    for (case, pts) in [
        ("jump", [&before[..], &after[..]].concat()),
        ("far", [&before[..], &far[..], &after[..]].concat()),
        ("crossing", crossing.to_vec()),
        ("back", back.to_vec()),
    ] {
        // Drawn zoomed out, where the jump is about 42 half squares, then viewed at 1,000%, where
        // it is more than 4,096.
        cx.zoom = 0.1;
        let mut t = GestureTool::new("smooth");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].x, pts[0].y));
        for q in &pts[1..] {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, q.x, q.y));
            bands(&t, &cx);
        }
        cx.zoom = 10.0;
        let r = cx.tol(12.0);
        let mut frames = 0;
        let mut found = bands(&t, &cx);
        while t.overlays_pending() {
            assert!(frames < pts.len(), "{case}: the band reaches the whole drag");
            found = bands(&t, &cx);
            frames += 1;
        }
        let [outline] = found.as_slice() else { panic!("{case}: one band, got {found:?}") };
        for seg in outline.segments() {
            for s in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let q = seg.eval(s);
                let dq = dist_to_drag(q, &pts);
                assert!((dq - r).abs() < 0.02 * r, "{case}: {q:?} on the outline is {dq} from the drag, radius {r}");
            }
        }
        // The band of each long segment shows on both of its sides, as far as the release reaches,
        // except where the band of another part of the drag holds the side (on the page: a point
        // on a segment to 1e17 resolves only to about 10 units).
        let on_outline = |q: Point| {
            outline.segments().any(|seg| {
                (0..=8).any(|k| seg.eval(f64::from(k) / 8.0).distance(q) < 0.02 * r) || dist_to_drag(q, &[seg.start(), seg.end()]) < 0.02 * r
            })
        };
        for w in pts.windows(2).filter(|w| w[0].distance(w[1]) > 10_000.0 && w[0].x < 1e6 && w[1].x < 1e6) {
            let d = w[1] - w[0];
            let n = craft_geom::kurbo::Vec2::new(-d.y, d.x) * (r / d.hypot());
            for k in 1..40 {
                for q in [w[0].lerp(w[1], f64::from(k) / 40.0) + n, w[0].lerp(w[1], f64::from(k) / 40.0) - n] {
                    if dist_to_drag(q, &pts) > 0.98 * r {
                        assert!(on_outline(q), "{case}: {q:?} on a side of {w:?} shows");
                    }
                }
            }
        }
        if case == "back" {
            // Running back along the jump draws its sides once: two sides and two half circles.
            let length: f64 = outline.segments().map(|s| s.arclen(1e-6 * r)).sum();
            let want = 2.0 * 30_000.0 + 2.0 * std::f64::consts::PI * r;
            assert!((length - want).abs() < 0.01 * want, "{case}: outline {length}, band {want}");
        }
        let kept = t.band.take();
        let areas: Vec<_> = kept.iter().flat_map(|b| b.tiles.values().map(|t| t.area.to_bezpath())).collect();
        t.band.set(kept);
        // Every point near each short part dragged on either side of a long segment is in the band.
        for w in pts.windows(2).filter(|w| w[0].distance(w[1]) < 1_000.0) {
            for q in (0..=20).map(|k| w[0].lerp(w[1], f64::from(k) / 20.0)) {
                for (dx, dy) in [(0.0, 0.0), (0.9, 0.0), (-0.9, 0.0), (0.0, 0.9), (0.0, -0.9)] {
                    let probe = q + craft_geom::kurbo::Vec2::new(dx * r, dy * r);
                    assert!(areas.iter().any(|a| a.contains(probe)), "{case}: {probe:?} near the drag is in the band");
                }
            }
        }
    }
}

/// A drag drawn zoomed out whose every segment is too long for the squares once the view zooms in,
/// and whose segments all cross one another, is outlined over several calls: no call does more
/// than about [`BAND_WORK_PER_CALL`] of work on the long segments, and the band then shows in full.
#[test]
fn smoothing_band_of_many_long_segments_is_made_in_bounded_calls() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    // A star whose chords nearly all pass through its middle, 4,000 units each.
    let step = std::f64::consts::PI * (1.0 - 1.0 / 40.3);
    let pts: Vec<Point> = (0..161).map(|k| f64::from(k) * step).map(|a| Point::new(5000.0 + 2000.0 * a.cos(), 5000.0 + 2000.0 * a.sin())).collect();
    cx.zoom = 0.05;
    let mut t = GestureTool::new("smooth");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].x, pts[0].y));
    for q in &pts[1..] {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, q.x, q.y));
        bands(&t, &cx);
    }
    cx.zoom = 640.0;
    let r = cx.tol(SMOOTH_RADIUS);
    let work = |t: &GestureTool| {
        let kept = t.band.take();
        let w = kept.as_ref().map_or(0, |b| b.work);
        t.band.set(kept);
        w
    };
    let mut found = bands(&t, &cx);
    let mut frames = 1;
    let mut most = work(&t);
    while t.overlays_pending() {
        assert!(frames < 10_000, "the band reaches the whole drag");
        found = bands(&t, &cx);
        most = most.max(work(&t));
        frames += 1;
    }
    assert!(most <= 2 * BAND_WORK_PER_CALL, "{most} work in one call");
    assert!(frames > 2, "{frames} calls");
    let kept = t.band.take();
    let long = kept.as_ref().map_or(0, |b| b.long.len());
    t.band.set(kept);
    assert_eq!(long, pts.len() - 1, "every segment is long");
    let [outline] = found.as_slice() else { panic!("one band, got {}", found.len()) };
    for seg in outline.segments().step_by(7) {
        for s in [0.0, 0.5, 1.0] {
            let q = seg.eval(s);
            let dq = dist_to_drag(q, &pts);
            assert!((dq - r).abs() < 0.02 * r, "{q:?} on the outline is {dq} from the drag, radius {r}");
        }
    }
}

/// The band is kept in squares; a straight drag whose band edge runs along a side of a square, or
/// just inside or outside it, still shows that edge, and the sides between two squares the band
/// fills do not show.
#[test]
fn smoothing_band_shows_an_edge_along_a_square_side() {
    use craft_geom::kurbo::{ParamCurveArclen, Shape};
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    for zoom in [1.0, 3.0] {
        cx.zoom = zoom;
        let r = cx.tol(SMOOTH_RADIUS);
        let side = BAND_TILE_RADII * r;
        // A side of the squares near 230 (across and down: the grid is square).
        let at = (BAND_TILE_OFFSET + (230.0 / side - BAND_TILE_OFFSET).round()) * side;
        let eps = 1e-3 * r;
        for off in [0.0, 0.5 * eps, -0.5 * eps, 1.5 * eps, -1.5 * eps] {
            for (edge, upright) in [(-r, false), (r, false), (-r, true), (r, true)] {
                let c = at + edge + off;
                let ends = if upright {
                    [Point::new(c, 100.0), Point::new(c, 100.0 + 2.5 * side)]
                } else {
                    [Point::new(100.0, c), Point::new(100.0 + 2.5 * side, c)]
                };
                let mut t = GestureTool::new("smooth");
                t.pointer(&cx, &PointerEvent::new(PointerKind::Down, ends[0].x, ends[0].y));
                for i in 1..=20 {
                    let q = ends[0].lerp(ends[1], f64::from(i) / 20.0);
                    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, q.x, q.y));
                }
                let band = check_band(&t, &cx, r);
                // Two sides and two half circles, each shown once.
                let length: f64 = band.segments().map(|s| s.arclen(1e-6 * r)).sum();
                let want = 2.0 * 2.5 * side + 2.0 * std::f64::consts::PI * r;
                assert!(
                    (length - want).abs() < 0.02 * want,
                    "zoom {zoom}, edge {edge}, off {off}, upright {upright}: outline {length}, band {want}, {:?}",
                    band.bounding_box()
                );
            }
        }
    }
}

/// A drag whose band edge runs along a side of a square and then turns across it shows the edge
/// up to the turn and no line where the band goes on across the side.
#[test]
fn smoothing_band_shows_no_seam_where_it_turns_across_a_square_side() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    for zoom in [1.0, 3.0] {
        cx.zoom = zoom;
        let r = cx.tol(SMOOTH_RADIUS);
        let side = BAND_TILE_RADII * r;
        let at = (BAND_TILE_OFFSET + (230.0 / side - BAND_TILE_OFFSET).round()) * side;
        let eps = 1e-3 * r;
        for off in [0.0, 0.5 * eps, -0.5 * eps] {
            for (edge, upright) in [(-r, false), (r, false), (-r, true), (r, true)] {
                let c = at + edge + off;
                // Along the side, then across it.
                let turn = 100.0 + 1.5 * side;
                let corners = [(100.0, c), (turn, c), (turn, c - edge.signum() * 2.0 * side)];
                let pts: Vec<Point> = corners.into_iter().map(|(u, v)| if upright { Point::new(v, u) } else { Point::new(u, v) }).collect();
                let mut t = GestureTool::new("smooth");
                t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].x, pts[0].y));
                for w in pts.windows(2) {
                    for i in 1..=12 {
                        let q = w[0].lerp(w[1], f64::from(i) / 12.0);
                        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, q.x, q.y));
                    }
                }
                check_band(&t, &cx, r);
            }
        }
    }
}

/// Zoomed out far enough that the Smooth tool's radius in points passes the top of
/// [`crate::draw2::REACH_RANGE`], the band a smoothing drag shows has the radius its release sends.
#[test]
fn smoothing_band_at_the_lowest_zoom_has_the_radius_the_release_sends() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    cx.zoom = 0.005;
    let r = crate::draw2::REACH_RANGE.1;
    assert!(cx.tol(SMOOTH_RADIUS) > r, "the radius on screen is past the range at {}x", cx.zoom);
    let ends = [Point::new(1000.0, 1000.0), Point::new(5000.0, 1000.0)];
    let mut t = GestureTool::new("smooth");
    let mut acts = vec![t.pointer(&cx, &PointerEvent::new(PointerKind::Down, ends[0].x, ends[0].y))];
    for i in 1..=20 {
        let q = ends[0].lerp(ends[1], f64::from(i) / 20.0);
        acts.push(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, q.x, q.y)));
    }
    let mut frames = 0;
    while t.overlays_pending() {
        assert!(frames < 10_000, "the band reaches the whole drag");
        bands(&t, &cx);
        frames += 1;
    }
    check_band(&t, &cx, r);
    acts.push(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, ends[1].x, ends[1].y)));
    assert_eq!(acts.last(), Some(&vec![Action::Commit]), "{acts:?}");
    let v = smoothed(&acts).unwrap_or_else(|| panic!("expected path.smoothRegion, got {acts:?}"));
    assert_eq!(v["radius"].as_f64(), Some(r), "{v}");
}

/// One straight piece of a square's outline along a side, where the band goes on across only part
/// of it, shows only the part with nothing across.
#[test]
fn smoothing_band_square_shows_only_the_open_part_of_a_side() {
    use craft_geom::kurbo::{ParamCurveArclen, Shape};
    let mut band = SmoothBand::new(Point::ZERO, 10.0);
    let r = band.tile_rect((0, 0));
    let (x, y) = (r.x0, r.y1);
    let area = |x0: f64, y0: f64, x1: f64, y1: f64| craft_geom::shapes::rectangle(Rect::new(x0, y0, x1, y1));
    let tile = |area| BandTile { area, outline: craft_geom::BezPath::new(), near_long: vec![], cut: craft_geom::BezPath::new() };
    // Along the bottom side from 10 to 60, with the band across it from 40 to 60.
    band.tiles.insert((0, 0), tile(area(x + 10.0, y - 20.0, x + 60.0, y)));
    band.tiles.insert((0, 1), tile(area(x + 40.0, y, x + 60.0, y + 20.0)));
    let outline = band.tile_outline((0, 0));
    let along: f64 = outline.segments().filter(|s| s.bounding_box().height() < 1e-9 && (s.start().y - y).abs() < 1e-9).map(|s| s.arclen(1e-9)).sum();
    assert!((along - 30.0).abs() < 1e-6, "{along} of the side shows: {}", outline.to_svg());
    for s in outline.segments() {
        assert!(!((s.start().y - y).abs() < 1e-9 && (s.end().y - y).abs() < 1e-9 && s.start().x.max(s.end().x) > x + 40.0 + 1e-9), "{s:?}");
    }
}

/// A selection with no path the Smooth tool can change (a two-anchor line) shows no band.
#[test]
fn smoothing_drag_shows_no_band_without_a_path_it_smooths() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("smooth");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 300.0, 300.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 400.0, 300.0));
    let o = t.overlays(&cx);
    assert!(bands(&t, &cx).is_empty(), "{o:?}");
}

/// An Alt smoothing drag uses the Smooth tool's Fidelity for Pencil, Paintbrush and Blob Brush.
#[test]
fn alt_smoothing_uses_the_smooth_tools_fidelity() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let pts = [(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)];
    let fidelity = |acts: &[Vec<Action>]| match smoothed(acts) {
        Some(v) => v["fidelity"].as_f64().unwrap(),
        None => panic!("expected path.smoothRegion, got: {acts:?}"),
    };
    let alt = Mods { alt: true, ..Default::default() };
    let want = fidelity(&drag(&mut GestureTool::new("smooth"), &cx, &pts, Mods::default()));
    for (id, alt_smooth) in [("pencil", true), ("blobBrush", false), ("paintbrush", false), ("paintbrush", true)] {
        let mut t = GestureTool::new(id);
        t.set_option("altSmooth", &json!(alt_smooth));
        t.set_option("fidelity", &json!(10.0));
        assert_eq!(fidelity(&drag_held(&mut t, &cx, &pts, alt)), want, "{id} altSmooth={alt_smooth}");
        t.set_option("smoothFidelity", &json!(7.5));
        assert_eq!(fidelity(&drag_held(&mut t, &cx, &pts, alt)), 7.5, "{id} altSmooth={alt_smooth}");
        // Drawing keeps the tool's own Fidelity; Smooth's setting stays out of its options.
        assert_eq!(t.options()["fidelity"], json!(10.0), "{id}");
        assert!(t.options().get("smoothFidelity").is_none(), "{id}");
    }
}

/// The Smooth tool sends Smooth Tool Options' Smoothness (50% until it is set) with each drag, and
/// an Alt smoothing drag with the Pencil, Paintbrush or Blob Brush sends the one the engine gives it
/// (`smoothSmoothness`). A value that is not a number from 0 to 100 is refused and sets nothing.
#[test]
fn smooth_drags_send_the_smoothness() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let pts = [(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)];
    let smoothness = |acts: &[Vec<Action>]| match smoothed(acts) {
        Some(v) => v["smoothness"].as_f64(),
        None => panic!("expected path.smoothRegion, got: {acts:?}"),
    };
    let mut t = GestureTool::new("smooth");
    assert_eq!(t.options()["smoothness"], json!(50.0));
    assert_eq!(smoothness(&drag(&mut t, &cx, &pts, Mods::default())), Some(50.0));
    for bad in [json!(-1), json!(100.5), json!("30"), json!(true)] {
        assert_eq!(t.check_option("smoothness", &bad), Err("`smoothness` must be a number from 0 to 100".into()), "{bad}");
        t.set_option("smoothness", &bad);
        assert_eq!(t.options()["smoothness"], json!(50.0), "{bad}");
    }
    for ok in [0.0, 75.0, 100.0] {
        assert_eq!(t.check_option("smoothness", &json!(ok)), Ok(()));
        t.set_option("smoothness", &json!(ok));
        assert_eq!(smoothness(&drag(&mut t, &cx, &pts, Mods::default())), Some(ok));
    }
    let alt = Mods { alt: true, ..Default::default() };
    for (id, alt_smooth) in [("pencil", true), ("blobBrush", false), ("paintbrush", false)] {
        let mut t = GestureTool::new(id);
        t.set_option("altSmooth", &json!(alt_smooth));
        assert_eq!(smoothness(&drag_held(&mut t, &cx, &pts, alt)), Some(50.0), "{id}");
        assert_eq!(t.check_option("smoothSmoothness", &json!(101)), Err("`smoothSmoothness` must be a number from 0 to 100".into()), "{id}");
        t.set_option("smoothSmoothness", &json!(101));
        t.set_option("smoothness", &json!(20.0));
        assert_eq!(smoothness(&drag_held(&mut t, &cx, &pts, alt)), Some(50.0), "{id}: only smoothSmoothness sets it");
        t.set_option("smoothSmoothness", &json!(20.0));
        assert_eq!(smoothness(&drag_held(&mut t, &cx, &pts, alt)), Some(20.0), "{id}");
        assert!(t.options().get("smoothness").is_none() && t.options().get("smoothSmoothness").is_none(), "{id}");
    }
}

/// A Smooth drag smooths while it moves: its first step begins one edit named Smooth, each step
/// previews `path.smoothRegion` for the drag so far, and the release keeps it with a commit,
/// previewing first any step after the last preview. Escape cancels the drag, choosing another
/// tool keeps it, a release with no step before it smooths with one command, and with nothing to
/// smooth selected the drag begins nothing.
#[test]
fn smooth_drag_previews_as_it_moves_and_commits_one_step() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let points = |a: &Action| match a {
        Action::Preview(c, v) if c == "path.smoothRegion" => v["points"].as_array().map(Vec::len),
        _ => None,
    };
    let ev = |kind, x, y| PointerEvent::new(kind, x, y);
    let mut t = GestureTool::new("smooth");
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0)).is_empty());
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 150.0));
    assert_eq!(a.first(), Some(&Action::Begin("Smooth".into())), "{a:?}");
    assert_eq!((a.len(), a.get(1).and_then(points)), (2, Some(2)), "{a:?}");
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 250.0, 160.0));
    assert_eq!((a.len(), a.first().and_then(points)), (1, Some(3)), "{a:?}");
    // A release at the last step keeps what it previewed.
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 250.0, 160.0)), vec![Action::Commit]);
    // A release past the last step previews the whole drag first.
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 150.0));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 250.0, 160.0));
    assert_eq!((a.len(), a.first().and_then(points), a.last()), (2, Some(3), Some(&Action::Commit)), "{a:?}");
    // Escape cancels the drag, and the release then sends nothing.
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 150.0));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 250.0, 160.0)).is_empty());
    // Another tool chosen mid-drag keeps it.
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 150.0));
    assert_eq!(t.deactivate(&cx), vec![Action::Commit]);
    // A release with no step before it smooths with one command.
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 250.0, 160.0));
    assert!(matches!(a.as_slice(), [Action::Exec(c, v)] if c == "path.smoothRegion" && v["points"].as_array().map(Vec::len) == Some(2)), "{a:?}");
    // With nothing to smooth selected the drag begins nothing.
    let none = Selection::default();
    let empty = crate::testutil::cx(&d, &none, &p);
    let acts = drag(&mut t, &empty, &[(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)], Mods::default());
    assert!(acts.iter().all(|a| a.is_empty()), "{acts:?}");
}

/// The Smooth tool's Fidelity is in screen pixels: the Smooth tool and an Alt smoothing drag with
/// the Pencil, Paintbrush or Blob Brush send it in points at Fidelity / zoom, so a drag smooths as
/// much on screen at any zoom.
#[test]
fn smooth_fidelity_is_in_screen_pixels_at_any_zoom() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let pts = [(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)];
    let fidelity = |acts: &[Vec<Action>]| match smoothed(acts) {
        Some(v) => v["fidelity"].as_f64().unwrap(),
        None => panic!("expected path.smoothRegion, got: {acts:?}"),
    };
    let alt = Mods { alt: true, ..Default::default() };
    for zoom in [0.25, 1.0, 8.0] {
        cx.zoom = zoom;
        let mut t = GestureTool::new("smooth");
        t.set_option("fidelity", &json!(4.0));
        assert_eq!(fidelity(&drag(&mut t, &cx, &pts, Mods::default())), 4.0 / zoom, "smooth at {zoom}x");
        for (id, alt_smooth) in [("pencil", true), ("blobBrush", false), ("paintbrush", false)] {
            let mut t = GestureTool::new(id);
            t.set_option("altSmooth", &json!(alt_smooth));
            t.set_option("smoothFidelity", &json!(4.0));
            assert_eq!(fidelity(&drag_held(&mut t, &cx, &pts, alt)), 4.0 / zoom, "{id} at {zoom}x");
        }
    }
}

/// Alt pressed after a Paintbrush stroke begins closes it, and an empty selection still draws.
#[test]
fn paintbrush_alt_after_press_closes_without_smoothing_and_empty_selection_draws() {
    let (d, id) = doc_with_rect();
    let mut selected = Selection::default();
    selected.set([id]);
    let empty = Selection::default();
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let pts = [(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)];
    let mut t = GestureTool::new("paintbrush");
    let selected_cx = cx(&d, &selected, &p);
    t.pointer(&selected_cx, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1));
    t.pointer(&selected_cx, &PointerEvent::new(PointerKind::Drag, pts[1].0, pts[1].1).with_mods(alt));
    // While drawing, Alt shows the closing ring though the selection could be smoothed.
    assert_eq!(t.cursor(&selected_cx, Point::new(pts[1].0, pts[1].1), alt), Cursor::PaintbrushClose);
    let last = t.pointer(&selected_cx, &PointerEvent::new(PointerKind::Up, pts[2].0, pts[2].1).with_mods(alt));
    assert!(matches!(last.first(), Some(Action::Preview(c, v)) if c == "path.freehand" && v["closed"] == true), "{last:?}");
    let cx = cx(&d, &empty, &p);
    let last = drag_held(&mut t, &cx, &pts, alt);
    assert!(matches!(last.last().and_then(|a| a.first()), Some(Action::Preview(c, v)) if c == "path.freehand" && v["closed"] == true), "{last:?}");
}

/// The Paintbrush shows Smooth before an Alt press only with a selected path, and through the
/// drag that smooths it, with Alt let go too.
#[test]
fn paintbrush_alt_cursor_matches_selection_at_press() {
    let (d, id) = doc_with_rect();
    let mut selected = Selection::default();
    selected.set([id]);
    let empty = Selection::default();
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("paintbrush");
    assert_eq!(t.cursor(&cx(&d, &selected, &p), Point::new(50.0, 150.0), alt), Cursor::Smooth);
    assert_eq!(t.cursor(&cx(&d, &empty, &p), Point::new(50.0, 150.0), alt), Cursor::PaintbrushClose);
    let selected_cx = cx(&d, &selected, &p);
    t.pointer(&selected_cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0).with_mods(alt));
    t.pointer(&selected_cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0).with_mods(alt));
    assert_eq!(t.cursor(&selected_cx, Point::new(150.0, 150.0), alt), Cursor::Smooth);
    assert_eq!(t.cursor(&selected_cx, Point::new(150.0, 150.0), Mods::default()), Cursor::Smooth);
}

/// A selected text object leaves Alt Paintbrush drawing a closed stroke with its close cursor.
#[test]
fn paintbrush_alt_with_only_text_selected_draws_a_closed_stroke() {
    let (d, text_id) = doc_with_area_type();
    let mut selected = Selection::default();
    selected.set([text_id]);
    let p = paint();
    let cx = cx(&d, &selected, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("paintbrush");
    assert_eq!(t.cursor(&cx, Point::new(50.0, 150.0), alt), Cursor::PaintbrushClose);
    let acts = drag_held(&mut t, &cx, &[(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)], alt);
    assert!(acts.iter().flatten().any(|a| matches!(a, Action::Preview(c, v) if c == "path.freehand" && v["closed"] == true)), "{acts:?}");
    assert!(matches!(acts.last().and_then(|a| a.get(1)), Some(Action::Commit)), "{acts:?}");
}

/// A selected two-anchor line leaves Alt Paintbrush drawing a closed stroke with its close cursor.
#[test]
fn paintbrush_alt_with_only_two_anchor_line_selected_draws_a_closed_stroke() {
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(layer), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut selected = Selection::default();
    selected.set([id]);
    let p = paint();
    let cx = cx(&d, &selected, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("paintbrush");
    assert_eq!(t.cursor(&cx, Point::new(50.0, 150.0), alt), Cursor::PaintbrushClose);
    let acts = drag_held(&mut t, &cx, &[(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)], alt);
    assert!(acts.iter().flatten().any(|a| matches!(a, Action::Preview(c, v) if c == "path.freehand" && v["closed"] == true)), "{acts:?}");
    assert!(matches!(acts.last().and_then(|a| a.get(1)), Some(Action::Commit)), "{acts:?}");
}

/// A selected two-anchor curve can be smoothed, so Alt Paintbrush smooths it with the Smooth cursor,
/// as it does a segment along a line that runs past its end and turns back; a two-anchor line whose
/// handles lie along it between its ends cannot, so Alt still draws the closed stroke.
#[test]
fn paintbrush_alt_with_a_two_anchor_curve_selected_smooths() {
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let cases = [((340.0, 250.0), (360.0, 350.0), true), ((450.0, 300.0), (250.0, 300.0), true), ((330.0, 300.0), (370.0, 300.0), false)];
    for (h1, h2, smooths) in cases {
        let (mut d, _) = doc_with_rect();
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
            craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
            craft_geom::PathEl::CurveTo(Point::new(h1.0, h1.1), Point::new(h2.0, h2.1), Point::new(400.0, 300.0)),
        ]));
        d.insert(Some(layer), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        let mut selected = Selection::default();
        selected.set([id]);
        let cx = cx(&d, &selected, &p);
        let mut t = GestureTool::new("paintbrush");
        let want = if smooths { Cursor::Smooth } else { Cursor::PaintbrushClose };
        assert_eq!(t.cursor(&cx, Point::new(50.0, 150.0), alt), want, "handles {h1:?} {h2:?}");
        let acts = drag_held(&mut t, &cx, &[(300.0, 300.0), (350.0, 300.0), (400.0, 300.0)], alt);
        assert_eq!(smoothed(&acts).is_some(), smooths, "handles {h1:?} {h2:?}: {acts:?}");
    }
}

/// #3799: Alt's line runs from the press to the pointer as a stroke does, snapping to nothing,
/// and pressed on an end of a selected open path it continues the path from that end to the
/// pointer.
#[test]
fn pencil_alt_line_follows_the_hand_and_continues_a_selected_path() {
    let (mut d, _) = doc_with_rect();
    let alt = Mods { alt: true, ..Default::default() };
    let p = paint();
    {
        let s = Selection::default();
        let cx = cx(&d, &s, &p);
        let mut t = GestureTool::new("pencil");
        let acts = drag_held(&mut t, &cx, &[(102.0, 98.0), (151.0, 300.0), (198.0, 203.0)], alt);
        let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
        assert_eq!(v["points"], json!([[102.0, 98.0], [198.0, 203.0]]));
    }
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let mut t = GestureTool::new("pencil");
    let acts = drag_held(&mut t, &cx, &[(405.0, 303.0), (450.0, 340.0), (470.0, 330.0)], alt);
    let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
    assert_eq!(v["extend"], json!({"id": id.0, "end": "end"}));
    assert_eq!(v["points"], json!([[400.0, 300.0], [470.0, 330.0]]));
}

#[test]
fn pencil_alt_closes_and_continues_selected_path() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("paintbrush");
    let acts = drag(&mut t, &cx, &[(0.0, 0.0), (10.0, 5.0), (20.0, 0.0)], Mods { alt: true, ..Default::default() });
    assert!(matches!(&acts.last().unwrap()[0], Action::Preview(_, v) if v["closed"] == true && v["style"] == "brush"));
    // A selected closed rect is not continued; an open path would be (see engine tests).
    let mut s2 = Selection::default();
    s2.set([id]);
    let cx2 = crate::testutil::cx(&d, &s2, &p);
    let acts = drag(&mut t, &cx2, &[(100.0, 100.0), (90.0, 90.0)], Mods::default());
    assert!(matches!(&acts[1][1], Action::Preview(_, v) if v.get("extend").is_none()));
}

/// Edit selected paths within 0 turns editing off: a stroke that starts exactly on an end of a
/// selected open path draws a new path; at 12 px it continues the path from that end.
#[test]
fn edit_selected_paths_within_0_draws_a_new_path_from_an_end() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    for tool in ["pencil", "paintbrush"] {
        let mut t = GestureTool::new(tool);
        for (within, extends) in [(12.0, true), (0.0, false)] {
            t.set_option("editWithin", &json!(within));
            for (x, end) in [(400.0, "end"), (300.0, "start")] {
                let acts = drag(&mut t, &cx, &[(x, 300.0), (x + 20.0, 350.0), (x, 380.0)], Mods::default());
                let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{tool}: {acts:?}") };
                if extends {
                    assert_eq!(v["extend"], json!({"id": id.0, "end": end}), "{tool} from the {end}");
                } else {
                    assert!(v.get("extend").is_none() && v.get("redraw").is_none(), "{tool} from the {end}: {v}");
                }
            }
        }
    }
}

/// A Pencil stroke from an end of a selected open path to an end of another selected open path
/// connects the two; it does not when the other path is not selected, and the Paintbrush does
/// not connect.
#[test]
fn pencil_connects_a_stroke_from_one_selected_path_to_an_end_of_another() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let add = |d: &mut vectorcraft_doc::Document, a: (f64, f64), b: (f64, f64)| {
        let id = d.alloc_id();
        let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
            craft_geom::PathEl::MoveTo(Point::new(a.0, a.1)),
            craft_geom::PathEl::LineTo(Point::new(b.0, b.1)),
        ]));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
        id
    };
    let a = add(&mut d, (300.0, 300.0), (400.0, 300.0));
    let b = add(&mut d, (500.0, 400.0), (600.0, 400.0));
    let p = paint();
    let stroke = [(400.0, 300.0), (450.0, 350.0), (499.0, 401.0)];
    let mut both = Selection::default();
    both.set([a, b]);
    let mut one = Selection::default();
    one.set([a]);
    // The previews select the path continued: after the press only it is selected.
    let last = |tool: &str, at_press: &Selection| {
        let mut t = GestureTool::new(tool);
        t.pointer(&cx(&d, at_press, &p), &PointerEvent::new(PointerKind::Down, stroke[0].0, stroke[0].1));
        let after = cx(&d, &one, &p);
        t.pointer(&after, &PointerEvent::new(PointerKind::Drag, stroke[1].0, stroke[1].1));
        t.pointer(&after, &PointerEvent::new(PointerKind::Drag, stroke[2].0, stroke[2].1));
        let acts = t.pointer(&after, &PointerEvent::new(PointerKind::Up, stroke[2].0, stroke[2].1));
        let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
        v.clone()
    };
    let v = last("pencil", &both);
    assert_eq!((v["extend"].clone(), v["connect"].clone()), (json!({"id": a.0, "end": "end"}), json!({"id": b.0, "end": "start"})));
    assert!(last("paintbrush", &both).get("connect").is_none(), "the Paintbrush");
    let v = last("pencil", &one);
    assert!(v.get("extend").is_some() && v.get("connect").is_none(), "{v}");
}

/// A stroke that continues a path and wobbles where it connects to another path, or closes the path
/// on its other end, ends on that end and leaves no point past it that would turn back.
#[test]
fn a_wobble_where_a_continued_stroke_connects_or_closes_does_not_turn_it() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let mut add = |pts: &[(f64, f64)]| {
        let id = d.alloc_id();
        let anchors = pts.iter().map(|&(x, y)| craft_geom::Anchor::corner(Point::new(x, y))).collect::<Vec<_>>();
        let path = craft_geom::PathData::single(craft_geom::SubPath::new(anchors, false));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        id
    };
    let (a, b) = (add(&[(300.0, 300.0), (400.0, 300.0)]), add(&[(500.0, 300.0), (600.0, 400.0)]));
    let open = add(&[(500.0, 300.0), (450.0, 100.0), (400.0, 300.0)]);
    let p = paint();
    let mut hand: Vec<(f64, f64)> = (0..=24).map(|i| (400.0 + 4.0 * f64::from(i), 300.0)).collect();
    hand.extend([(499.0, 300.0), (502.0, 300.0), (498.0, 300.0), (503.0, 300.0)]);
    for (selected, key) in [(vec![a, b], "connect"), (vec![open], "closed")] {
        let mut s = Selection::default();
        s.set(selected);
        let mut t = GestureTool::new("pencil");
        let acts = drag(&mut t, &cx(&d, &s, &p), &hand, Mods::default());
        let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{acts:?}") };
        assert!(v[key].is_object() || v[key] == true, "{key}: {v}");
        let pts = v["points"].as_array().unwrap();
        assert_eq!(pts.last(), Some(&json!([500.0, 300.0])), "{key}");
        assert!(pts.len() > 20, "the stroke before the wobble stays: {v}");
        assert!(pts.windows(2).all(|w| w[0][0].as_f64() < w[1][0].as_f64()), "{key}: {v}");
    }
}

/// Close paths when ends are within 0 turns closing off: a stroke that ends exactly where it
/// started stays open; at 15 px it is closed.
#[test]
fn close_paths_within_0_leaves_a_stroke_that_ends_at_its_start_open() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    for tool in ["pencil", "paintbrush"] {
        let mut t = GestureTool::new(tool);
        for (within, closes) in [(15.0, true), (0.0, false)] {
            t.set_option("closeWithin", &json!(within));
            let acts = drag(&mut t, &cx, &[(310.0, 330.0), (360.0, 350.0), (330.0, 390.0), (310.0, 330.0)], Mods::default());
            let Some(Action::Preview(_, v)) = acts.last().and_then(|a| a.first()) else { panic!("{tool}: {acts:?}") };
            assert_eq!(v["points"][0], v["points"][3], "{tool}");
            assert_eq!(v["closed"], json!(closes), "{tool} at {within} px");
        }
    }
}

/// A stroke that hasn't yet gone farther than Close Paths When Ends Are Within from its start
/// shows no closing ring and stays open at the release; once it has, coming back shows the ring
/// and the release closes it.
#[test]
fn a_stroke_still_leaving_its_start_does_not_close() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let none = Mods::default();
    let tools = [("pencil", Cursor::Pencil, Cursor::PencilClose), ("paintbrush", Cursor::Paintbrush, Cursor::PaintbrushClose)];
    for (tool, own, closing) in tools {
        let mut t = GestureTool::new(tool);
        t.set_option("closeWithin", &json!(15.0));
        let mut at = |k, x, y| {
            let acts = t.pointer(&cx, &PointerEvent::new(k, x, y));
            (acts, t.cursor(&cx, Point::new(x, y), none))
        };
        at(PointerKind::Down, 310.0, 330.0);
        // 325 is exactly the distance away.
        for (x, y) in [(316.0, 334.0), (325.0, 330.0), (316.0, 324.0), (313.0, 333.0)] {
            assert_eq!(at(PointerKind::Drag, x, y).1, own, "{tool}: still within the distance of the start");
        }
        let (acts, _) = at(PointerKind::Up, 313.0, 333.0);
        let Some(Action::Preview(_, v)) = acts.first() else { panic!("{tool}: {acts:?}") };
        assert_eq!(v["closed"], json!(false), "{tool}: a stroke that never left its start stays open");
        at(PointerKind::Down, 310.0, 330.0);
        at(PointerKind::Drag, 316.0, 334.0);
        at(PointerKind::Drag, 360.0, 350.0);
        assert_eq!(at(PointerKind::Drag, 318.0, 335.0).1, closing, "{tool}: back near the start after leaving it");
        let (acts, _) = at(PointerKind::Up, 318.0, 335.0);
        let Some(Action::Preview(_, v)) = acts.first() else { panic!("{tool}: {acts:?}") };
        assert_eq!(v["closed"], json!(true), "{tool}: the release closes it");
    }
}

/// How far a stroke must have gone is compared with the distance set at the release, also when that
/// changes during the stroke.
#[test]
fn a_closing_distance_changed_during_a_stroke_applies_to_all_of_it() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    // The stroke goes 20 px from its start and returns.
    for (within, closed) in [(25.0, false), (15.0, true)] {
        let mut t = GestureTool::new("pencil");
        t.set_option("closeWithin", &json!(0.0));
        for (kind, x) in [(PointerKind::Down, 310.0), (PointerKind::Drag, 330.0), (PointerKind::Drag, 316.0)] {
            t.pointer(&cx, &PointerEvent::new(kind, x, 330.0));
        }
        t.set_option("closeWithin", &json!(within));
        let actions = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 316.0, 330.0));
        let [Action::Preview(_, params), Action::Commit] = actions.as_slice() else { panic!("{actions:?}") };
        assert_eq!(params["closed"], json!(closed), "{within} px");
    }
}

/// A release outside the threshold stays open even when it keeps a sample inside the threshold.
#[test]
fn an_unsnapped_release_uses_its_own_position_for_proximity_closing() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    for (tool, own) in [("pencil", Cursor::Pencil), ("paintbrush", Cursor::Paintbrush)] {
        let mut t = GestureTool::new(tool);
        t.set_option("closeWithin", &json!(15.0));
        for last_drag in [false, true] {
            for (kind, x) in [(PointerKind::Down, 310.0), (PointerKind::Drag, 317.0), (PointerKind::Drag, 324.4)] {
                t.pointer(&cx, &PointerEvent::new(kind, x, 330.0));
            }
            if last_drag {
                t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 325.1, 330.0));
                assert_eq!(t.cursor(&cx, Point::new(325.1, 330.0), Mods::default()), own, "{tool}");
            }
            let actions = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 325.1, 330.0));
            let [Action::Preview(_, params), Action::Commit] = actions.as_slice() else { panic!("{tool}: {actions:?}") };
            assert_eq!(params["points"], json!([[310.0, 330.0], [317.0, 330.0], [324.4, 330.0]]), "{tool}");
            assert_eq!(params["closed"], json!(false), "{tool}");
        }
    }
}

/// A raw excursion at release counts even when snapping brings the endpoint inside the threshold.
#[test]
fn a_release_that_leaves_the_threshold_and_snaps_back_closes() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    // The release snaps to 335, 15 from the start. Only the first pointer position is outside 15.2.
    for (up, closed) in [(335.3, true), (335.1, false)] {
        let mut t = GestureTool::new("pencil");
        t.set_option("closeWithin", &json!(15.2));
        for (kind, x) in [(PointerKind::Down, 320.0), (PointerKind::Drag, 327.0), (PointerKind::Drag, 334.4)] {
            t.pointer(&cx, &PointerEvent::new(kind, x, 320.0));
        }
        let actions = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, up, 320.0));
        let [Action::Preview(_, params), Action::Commit] = actions.as_slice() else { panic!("{actions:?}") };
        assert_eq!(params["points"], json!([[320.0, 320.0], [327.0, 320.0], [335.0, 320.0]]), "released at {up}");
        assert_eq!(params["closed"], json!(closed), "released at {up}");
    }
}

/// A stroke that continues a path whose ends are close together closes it only after it has gone
/// farther than Close Paths When Ends Are Within from the path's other end. A drag step too short
/// to add a point counts as going there.
#[test]
fn a_continued_stroke_closes_only_after_leaving_the_other_end() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut path = craft_geom::BezPath::new();
    path.move_to((310.0, 300.0));
    path.line_to((360.0, 400.0));
    path.line_to((300.0, 300.0));
    let node = vectorcraft_doc::Node::path(id, craft_geom::PathData::from_bezpath(&path), vectorcraft_doc::Appearance::default_art());
    d.insert(Some(l), 1, node).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    cx.snap_to_point = false;
    let none = Mods::default();
    let tools = [("pencil", Cursor::Pencil, Cursor::PencilClose), ("paintbrush", Cursor::Paintbrush, Cursor::PaintbrushClose)];
    for (tool, own, closing) in tools {
        // The other end is at 310: 295.5 is 14.5 away from it and 294.8 is 15.2 away.
        for (turn, closes) in [(295.5, false), (294.8, true)] {
            let mut t = GestureTool::new(tool);
            t.set_option("closeWithin", &json!(15.0));
            for (kind, x) in [(PointerKind::Down, 300.0), (PointerKind::Drag, 295.5), (PointerKind::Drag, turn), (PointerKind::Drag, 302.0)] {
                t.pointer(&cx, &PointerEvent::new(kind, x, 300.0));
            }
            assert_eq!(t.cursor(&cx, Point::new(302.0, 300.0), none), if closes { closing } else { own }, "{tool} turning at {turn}");
            let actions = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 302.0, 300.0));
            let [Action::Preview(_, params), Action::Commit] = actions.as_slice() else { panic!("{tool}: {actions:?}") };
            assert_eq!(params["extend"], json!({"id": id.0, "end": "end"}), "{tool} turning at {turn}");
            assert_eq!(params["closed"], json!(closes), "{tool} turning at {turn}");
        }
    }
    // A straight line starts on the path's end at 300, but the press beside it counts as well.
    let shift = Mods { shift: true, ..Mods::default() };
    for (press, closes) in [(295.5, false), (294.8, true)] {
        let mut t = GestureTool::new("pencil");
        t.set_option("closeWithin", &json!(15.0));
        for (kind, x) in [(PointerKind::Down, press), (PointerKind::Drag, 304.0)] {
            t.pointer(&cx, &PointerEvent::new(kind, x, 300.0).with_mods(shift));
        }
        let shown = if closes { Cursor::PencilClose } else { Cursor::Pencil };
        assert_eq!(t.cursor(&cx, Point::new(304.0, 300.0), shift), shown, "pressed at {press}");
        let actions = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 304.0, 300.0).with_mods(shift));
        let [Action::Preview(_, params), Action::Commit] = actions.as_slice() else { panic!("{actions:?}") };
        assert_eq!(params["closed"], json!(closes), "pressed at {press}");
    }
}

/// While a stroke is drawn back near its start, the cursor shows the closing ring when a
/// release there closes the path (Close Paths When Ends Are Within), and the tool's own cursor
/// away from the start, at 0 pixels and after the release.
#[test]
fn a_stroke_near_its_start_shows_the_closing_cursor() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let none = Mods::default();
    let tools = [("pencil", Cursor::Pencil, Cursor::PencilClose), ("paintbrush", Cursor::Paintbrush, Cursor::PaintbrushClose)];
    for (tool, own, closing) in tools {
        for within in [15.0, 0.0] {
            let near = if within > 0.0 { closing } else { own };
            let mut t = GestureTool::new(tool);
            t.set_option("closeWithin", &json!(within));
            let mut at = |k, x, y| {
                let acts = t.pointer(&cx, &PointerEvent::new(k, x, y));
                (acts, t.cursor(&cx, Point::new(x, y), none))
            };
            assert_eq!(at(PointerKind::Down, 310.0, 330.0).1, own, "{tool} at the press");
            assert_eq!(at(PointerKind::Drag, 360.0, 350.0).1, own, "{tool} away from the start");
            assert_eq!(at(PointerKind::Drag, 330.0, 390.0).1, own, "{tool} away from the start");
            assert_eq!(at(PointerKind::Drag, 318.0, 335.0).1, near, "{tool} near the start at {within} px");
            assert_eq!(at(PointerKind::Drag, 345.0, 340.0).1, own, "{tool} away from the start again");
            assert_eq!(at(PointerKind::Drag, 318.0, 335.0).1, near, "{tool} back near the start at {within} px");
            let (acts, after) = at(PointerKind::Up, 318.0, 335.0);
            let Some(Action::Preview(_, v)) = acts.first() else { panic!("{tool}: {acts:?}") };
            assert_eq!(v["closed"], json!(within > 0.0), "{tool}: the release does what the cursor showed");
            assert_eq!(after, if tool == "pencil" { Cursor::PencilNew } else { own }, "{tool} after the release");
        }
    }
    // A straight Pencil line (Shift or Alt held at the press) stays open, so it shows no ring
    // near its start.
    for held in [Mods { shift: true, ..Mods::default() }, Mods { alt: true, ..Mods::default() }] {
        let mut t = GestureTool::new("pencil");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 310.0, 330.0).with_mods(held));
        for (x, y) in [(360.0, 330.0), (330.0, 390.0), (318.0, 335.0)] {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y).with_mods(held));
        }
        for m in [held, none] {
            assert_eq!(t.cursor(&cx, Point::new(318.0, 335.0), m), Cursor::Pencil, "a straight line, {held:?}, {m:?}");
        }
    }
}

/// A Paintbrush sample under a pixel from the last point is dropped, and a release there keeps
/// the last point: the closing cursor follows that point, not the pointer.
#[test]
fn the_paintbrush_closing_cursor_follows_the_point_a_release_keeps() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let none = Mods::default();
    let mut t = GestureTool::new("paintbrush");
    t.set_option("closeWithin", &json!(15.0));
    for (k, x, y) in [(PointerKind::Down, 310.0, 330.0), (PointerKind::Drag, 360.0, 350.0), (PointerKind::Drag, 330.0, 390.0)] {
        t.pointer(&cx, &PointerEvent::new(k, x, y));
    }
    // The last point kept is 15.5 from the start, outside Close Paths When Ends Are Within.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 325.5, 330.0));
    assert_eq!(t.cursor(&cx, Point::new(325.5, 330.0), none), Cursor::Paintbrush, "outside the closing distance");
    // The pointer moves 0.7 to 14.8 from the start; the sample is dropped.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 324.8, 330.0));
    assert_eq!(t.cursor(&cx, Point::new(324.8, 330.0), none), Cursor::Paintbrush, "the dropped sample shows no ring");
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 324.8, 330.0));
    let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!(v["closed"], json!(false), "the release keeps the last point and leaves the path open");
}

#[test]
fn eraser_and_knife_exec_on_release() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("eraser");
    let acts = drag(&mut t, &cx, &[(50.0, 150.0), (250.0, 150.0)], Mods::default());
    assert!(acts[1].is_empty());
    assert!(matches!(&acts[2][0], Action::Exec(c, v) if c == "path.eraseRegion" && v["size"] == 10.0));
    let mut k = GestureTool::new("knife");
    k.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    k.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    assert_eq!(k.overlays(&cx).len(), 1);
    let a = k.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0));
    assert!(matches!(&a[0], Action::Exec(c, v) if c == "path.knife" && v["points"].as_array().unwrap().len() == 3));
}

/// With Shift held the Eraser's stroke stays on the line from the press point at the 45° step,
/// from the Constrain Angle, that the pointer lies nearest to once it is 3 screen pixels away:
/// horizontal, vertical or diagonal. The step holds until Shift is released, the tip outline shows
/// on the line, and the drag goes on freehand from the last sample on the line without moving it.
#[test]
fn eraser_shift_keeps_the_stroke_on_a_45_degree_line() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = GestureTool::new("eraser");
    let ev = |k, x, y, m| PointerEvent::new(k, x, y).with_mods(m);
    let on_line = |q: Point, deg: f64| (q.x * deg.to_radians().sin() + q.y * deg.to_radians().cos()).abs() < 1e-9;
    for zoom in [0.5, 1.0, 4.0] {
        cx.zoom = zoom;
        t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0, shift));
        // Within 3 screen pixels of the press the stroke waits there, and so does its tip.
        t.pointer(&cx, &ev(PointerKind::Drag, 2.0 / zoom, 2.0 / zoom, shift));
        assert_eq!(t.points, vec![Point::ZERO]);
        assert_eq!(t.tip_at, Some(Point::ZERO));
        // 22° below the horizontal: the horizontal step, at the pointer's distance.
        t.pointer(&cx, &ev(PointerKind::Drag, 10.0 / zoom, 4.0 / zoom, shift));
        let first = t.points[1];
        assert!((first.x - 116f64.sqrt() / zoom).abs() < 1e-9 && first.y.abs() < 1e-9, "{first:?}");
        assert_eq!(t.tip_at, Some(first));
        // Off the pointer, the tip shows on the canvas and the pointer has none.
        assert_eq!(t.pointer_ring(&cx), None);
        assert!(draws_a_tip(&t.overlays(&cx)));
        // The step holds while Shift stays down.
        t.pointer(&cx, &ev(PointerKind::Drag, 3.0 / zoom, 20.0 / zoom, shift));
        assert!(t.points.iter().all(|q| q.y.abs() < 1e-9), "{:?}", t.points);
        // Released, the drag goes on freehand from there.
        t.pointer(&cx, &ev(PointerKind::Drag, 30.0 / zoom, 25.0 / zoom, Mods::default()));
        assert_eq!(t.points.last(), Some(&Point::new(30.0 / zoom, 25.0 / zoom)));
        assert_eq!(t.tip_at, Some(Point::new(30.0 / zoom, 25.0 / zoom)));
        assert!(t.pointer_ring(&cx).is_some() && !draws_a_tip(&t.overlays(&cx)), "back at the pointer");
        assert_eq!(t.points[1], first);
        // Shift again takes a new step from the press point: the diagonal down and to the right.
        t.pointer(&cx, &ev(PointerKind::Drag, 40.0 / zoom, 36.0 / zoom, shift));
        let q = *t.points.last().unwrap();
        assert!((q.x - q.y).abs() < 1e-9 && q.x > 0.0, "{q:?}");
        let acts = t.pointer(&cx, &ev(PointerKind::Up, 50.0 / zoom, 44.0 / zoom, shift));
        let Some(Action::Exec(c, v)) = acts.first() else { panic!("{acts:?}") };
        assert_eq!(c, "path.eraseRegion");
        let last = v["points"].as_array().unwrap().last().unwrap().clone();
        let (x, y) = (last[0].as_f64().unwrap(), last[1].as_f64().unwrap());
        assert!((x - y).abs() < 1e-9 && x > 0.0, "{last}");
    }
    // The steps go from the Constrain Angle, counter-clockwise on the page: at 30°, a drag at 70°
    // takes the 75° step and one at 105° the 120° step, either way from the press.
    cx.zoom = 1.0;
    cx.constrain_angle = 30.0;
    for (drag, step) in [(70.0_f64, 75.0), (105.0, 120.0), (-150.0, -150.0), (40.0, 30.0)] {
        t.pointer(&cx, &ev(PointerKind::Down, 100.0, 100.0, shift));
        let r = drag.to_radians();
        t.pointer(&cx, &ev(PointerKind::Drag, 100.0 + 20.0 * r.cos(), 100.0 - 20.0 * r.sin(), shift));
        let q = t.points[1] - Point::new(100.0, 100.0);
        assert!(on_line(Point::new(q.x, q.y), step), "drag {drag}: {q:?}");
        assert!((q.hypot() - 20.0).abs() < 1e-9);
        // Along the step's line both ways: back past the press stays on it.
        let r = (step + 180.0).to_radians();
        t.pointer(&cx, &ev(PointerKind::Drag, 100.0 + 5.0 * r.cos() + 3.0, 100.0 - 5.0 * r.sin(), shift));
        let q = *t.points.last().unwrap() - Point::new(100.0, 100.0);
        assert!(on_line(Point::new(q.x, q.y), step), "drag {drag} back: {q:?}");
        t.pointer(&cx, &ev(PointerKind::Up, 100.0, 100.0, Mods::default()));
    }
    // A Shift-drag released within 3 pixels of the press erases at the press.
    cx.constrain_angle = 0.0;
    t.pointer(&cx, &ev(PointerKind::Down, 20.0, 20.0, shift));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 22.0, 21.0, shift));
    assert!(matches!(&acts[0], Action::Exec(c, v) if c == "path.eraseRegion" && v["points"] == json!([[20.0, 20.0]])), "{acts:?}");
}

/// An Alt-drag with the Eraser shows a marquee from the press point to the pointer, without the
/// tip outline, and the release erases that rectangle; a drag back up and left gives the same
/// kind of rectangle, measured from its top-left corner.
#[test]
fn eraser_alt_drag_draws_a_marquee_and_erases_the_rectangle() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = GestureTool::new("eraser");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 120.0, 170.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 250.0, 190.0).with_mods(alt));
    assert_eq!(t.overlays(&cx), vec![Overlay::Marquee(Rect::new(50.0, 150.0, 250.0, 190.0))]);
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 200.0).with_mods(alt));
    assert_eq!(acts, vec![Action::Exec("path.eraseRegion".into(), json!({"rect": [50.0, 150.0, 200.0, 50.0]}))]);
    assert!(!t.busy() && t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Marquee(_))));
    // A click erases nothing.
    let acts = drag_held(&mut t, &cx, &[(250.0, 200.0)], alt);
    assert!(acts.iter().all(Vec::is_empty), "a click: {acts:?}");
    // Alt only at the press is enough, and the drag can go up and left of the press point.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 250.0, 200.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 120.0));
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 100.0, 120.0));
    assert_eq!(acts, vec![Action::Exec("path.eraseRegion".into(), json!({"rect": [100.0, 120.0, 150.0, 80.0]}))]);
    // Without Alt the drag is a stroke.
    let acts = drag(&mut t, &cx, &[(50.0, 150.0), (250.0, 150.0)], Mods::default());
    assert!(matches!(&acts[2][0], Action::Exec(c, v) if c == "path.eraseRegion" && v.get("rect").is_none() && v["points"].is_array()));
}

/// Alt+Shift keeps the Eraser's marquee square on its larger side, in the direction the pointer
/// went; Shift can be pressed or let go during the drag.
#[test]
fn eraser_alt_shift_drag_keeps_the_marquee_square() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let alt_shift = Mods { alt: true, shift: true, ..Mods::default() };
    let mut t = GestureTool::new("eraser");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(alt_shift));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 260.0, 170.0).with_mods(alt_shift));
    assert_eq!(t.overlays(&cx), vec![Overlay::Marquee(Rect::new(200.0, 140.0, 260.0, 200.0))]);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 260.0, 170.0).with_mods(alt));
    assert_eq!(t.overlays(&cx), vec![Overlay::Marquee(Rect::new(200.0, 170.0, 260.0, 200.0))], "Shift let go");
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 190.0, 280.0).with_mods(alt_shift));
    assert_eq!(acts, vec![Action::Exec("path.eraseRegion".into(), json!({"rect": [120.0, 200.0, 80.0, 80.0]}))]);
    // A drag along one axis gives a square too.
    let acts = drag_held(&mut t, &cx, &[(100.0, 100.0), (100.0, 140.0)], alt_shift);
    assert_eq!(acts[2], vec![Action::Exec("path.eraseRegion".into(), json!({"rect": [100.0, 100.0, 40.0, 40.0]}))]);
}

/// A marquee that encloses no area erases nothing, and Escape during the drag cancels the marquee:
/// the release that follows sends nothing.
#[test]
fn eraser_marquee_click_or_escape_erases_nothing() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = GestureTool::new("eraser");
    let acts = drag_held(&mut t, &cx, &[(100.0, 100.0), (100.0, 160.0)], alt);
    assert!(acts.iter().all(Vec::is_empty), "a drag along one axis: {acts:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 200.0).with_mods(alt));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![]);
    assert!(!t.busy() && t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Marquee(_))));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(alt)), vec![]);
    // The next plain drag erases a stroke.
    let acts = drag(&mut t, &cx, &[(50.0, 150.0), (250.0, 150.0)], Mods::default());
    assert!(matches!(&acts[2][0], Action::Exec(c, v) if c == "path.eraseRegion" && v["points"].is_array()));
}

/// The points of the Knife's release command.
fn knife_points(acts: &[Action]) -> Vec<(f64, f64)> {
    let Some(Action::Exec(c, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!(c, "path.knife");
    v["points"].as_array().unwrap().iter().map(|q| (q[0].as_f64().unwrap(), q[1].as_f64().unwrap())).collect()
}

fn overlay_points(t: &GestureTool, cx: &ToolContext) -> Vec<(f64, f64)> {
    let o = t.overlays(cx);
    let Some(Overlay::SharedPath { path, dash: Some(_), .. }) = o.last() else { panic!("{o:?}") };
    path.elements().iter().filter_map(|e| e.end_point()).map(|q| (q.x, q.y)).collect()
}

/// With Alt held at the press, a wavy Knife drag shows and cuts along the straight line from the
/// press point to the pointer, even after Alt is released. Alt first pressed after the press
/// leaves the cut freehand, and a straight cut taken back to the press point sends no command.
#[test]
fn knife_alt_cuts_along_a_straight_line() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let none = Mods::default();
    let ev = |k, x, y, m| PointerEvent::new(k, x, y).with_mods(m);
    let mut t = GestureTool::new("knife");
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0, alt));
    t.pointer(&cx, &ev(PointerKind::Drag, 100.0, 120.0, alt));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 190.0, none));
    assert_eq!(overlay_points(&t, &cx), vec![(50.0, 150.0), (150.0, 190.0)]);
    // Alt let go: the cut stays straight.
    let a = t.pointer(&cx, &ev(PointerKind::Up, 250.0, 160.0, none));
    assert_eq!(knife_points(&a), vec![(50.0, 150.0), (250.0, 160.0)]);
    assert!(matches!(&a[..], [Action::Exec(_, params)] if params.get("fidelity").is_none()), "an Alt cut keeps its exact straight edge");
    // Alt pressed on the first Drag event leaves the cut freehand.
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0, none));
    t.pointer(&cx, &ev(PointerKind::Drag, 100.0, 120.0, alt));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 250.0, 160.0, alt));
    assert_eq!(knife_points(&a), vec![(50.0, 150.0), (100.0, 120.0), (250.0, 160.0)]);
    assert!(
        matches!(&a[..], [Action::Exec(_, params)] if params["fidelity"] == json!(fit_tolerance(&cx, 1.0))),
        "a freehand cut asks for compact edges"
    );
    // Alt pressed after the drag moved: the cut follows the drag.
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0, none));
    t.pointer(&cx, &ev(PointerKind::Drag, 100.0, 120.0, none));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 190.0, alt));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 250.0, 160.0, alt));
    assert_eq!(knife_points(&a), vec![(50.0, 150.0), (100.0, 120.0), (150.0, 190.0), (250.0, 160.0)]);
    // Back at the press point the line goes, and the release cuts nothing.
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 150.0, alt));
    t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 190.0, alt));
    t.pointer(&cx, &ev(PointerKind::Drag, 50.2, 150.0, alt));
    assert!(t.overlays(&cx).is_empty());
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 50.2, 150.0, alt)), vec![]);
}

/// Alt first held after the Knife press leaves the cut freehand, including when the pointer has
/// not moved before Alt is pressed. The release command contains every collected point.
#[test]
fn knife_alt_after_press_keeps_freehand_cut() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("knife");
    for stationary_first in [false, true] {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
        if stationary_first {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 50.0, 150.0).with_mods(alt));
        }
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 120.0).with_mods(alt));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 190.0));
        assert_eq!(overlay_points(&t, &cx), vec![(50.0, 150.0), (100.0, 120.0), (150.0, 190.0)]);
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 160.0));
        assert_eq!(knife_points(&a), vec![(50.0, 150.0), (100.0, 120.0), (150.0, 190.0), (250.0, 160.0)]);
    }
}

/// Alt first held at release leaves a freehand Knife cut on its collected drag points.
#[test]
fn knife_alt_only_at_release_keeps_freehand_cut() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("knife");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 120.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 190.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 160.0).with_mods(alt));
    assert_eq!(knife_points(&a), vec![(50.0, 150.0), (100.0, 120.0), (150.0, 190.0), (250.0, 160.0)]);
}

/// With Shift and Alt held, the Knife's straight cut keeps to 45° steps from the canvas axes
/// and is as long as the line to the pointer. Shift is read on each Drag and Up event: when Shift
/// is let go, the line follows the pointer again. With Shift alone, the cut follows the drag.
#[test]
fn knife_shift_alt_cuts_at_45_degree_steps() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let shift_alt = Mods { shift: true, alt: true, ..Default::default() };
    let alt = Mods { alt: true, ..Default::default() };
    let angle = |q: (f64, f64), from: (f64, f64)| (-(q.1 - from.1)).atan2(q.0 - from.0).to_degrees();
    let mut t = GestureTool::new("knife");
    // A wavy drag heading up and right at about 40°: a cut at 45°, as long as the drag.
    let acts = drag_held(&mut t, &cx, &[(0.0, 0.0), (30.0, -10.0), (50.0, -60.0), (100.0, -84.0)], shift_alt);
    let cut = knife_points(acts.last().unwrap());
    assert_eq!(cut.len(), 2, "{cut:?}");
    assert_eq!(cut[0], (0.0, 0.0));
    assert!((angle(cut[1], (0.0, 0.0)) - 45.0).abs() < 1e-9, "{cut:?}");
    assert!((cut[1].0.hypot(cut[1].1) - 100f64.hypot(84.0)).abs() < 1e-9, "{cut:?}");
    // A nearly vertical drag takes the nearest 90° step, with the same overlay and command endpoints.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0).with_mods(shift_alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 15.0, -90.0).with_mods(shift_alt));
    let shown = overlay_points(&t, &cx);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 15.0, -90.0).with_mods(shift_alt));
    let cut = knife_points(&a);
    assert_eq!(shown, cut);
    assert!((cut[1].0 - 10.0).abs() < 1e-9, "{cut:?}");
    assert!((cut[1].1 - (10.0 - 5f64.hypot(100.0))).abs() < 1e-9, "{cut:?}");
    // Shift goes down mid-drag and up again: the overlay steps, then follows the pointer.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, -84.0).with_mods(shift_alt));
    let shown = overlay_points(&t, &cx);
    assert!((angle(shown[1], (0.0, 0.0)) - 45.0).abs() < 1e-9, "{shown:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, -80.0).with_mods(alt));
    assert_eq!(overlay_points(&t, &cx), vec![(0.0, 0.0), (100.0, -80.0)]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 100.0, -84.0).with_mods(shift_alt));
    assert!((angle(knife_points(&a)[1], (0.0, 0.0)) - 45.0).abs() < 1e-9, "{a:?}");
    // A 30° Constrain Angle does not turn the Knife's horizontal or 45° cuts.
    cx.constrain_angle = 30.0;
    let acts = drag_held(&mut t, &cx, &[(10.0, 10.0), (110.0, 3.0)], shift_alt);
    assert_eq!(knife_points(acts.last().unwrap()), vec![(10.0, 10.0), (10.0 + 100f64.hypot(7.0), 10.0)]);
    let acts = drag_held(&mut t, &cx, &[(10.0, 10.0), (110.0, -74.0)], shift_alt);
    let cut = knife_points(acts.last().unwrap());
    assert!((angle(cut[1], (10.0, 10.0)) - 45.0).abs() < 1e-9, "{cut:?}");
    // Shift alone: the cut follows the drag.
    let acts = drag_held(&mut t, &cx, &[(0.0, 0.0), (30.0, -10.0), (50.0, -60.0)], Mods { shift: true, ..Default::default() });
    assert_eq!(knife_points(acts.last().unwrap()), vec![(0.0, 0.0), (30.0, -10.0), (50.0, -60.0)]);
}

/// With Smart Guides on, a straight Knife cut starts at the anchor or path its press snaps to,
/// and its release snaps the same way, as the Pencil's straight line's ends do. Centers and lines
/// up do not move the press. The overlay shows the same line.
#[test]
fn knife_alt_cut_snaps_where_smart_guides_snap() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("knife");
    // Near the rectangle's corner anchor: the cut starts on it, and the release near the opposite
    // corner ends on that one.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 101.0, 99.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 201.0, 198.0).with_mods(alt));
    assert_eq!(overlay_points(&t, &cx), vec![(100.0, 100.0), (200.0, 200.0)]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 201.0, 198.0).with_mods(alt));
    assert_eq!(knife_points(&a), vec![(100.0, 100.0), (200.0, 200.0)]);
    assert!(t.overlays(&cx).is_empty());
    // Near the top side, away from its anchors: the cut starts on the path.
    let acts = drag_held(&mut t, &cx, &[(130.0, 101.5), (260.0, 240.0)], alt);
    assert_eq!(knife_points(acts.last().unwrap()), vec![(130.0, 100.0), (260.0, 240.0)]);
    // Near the rectangle's center, or in line with its top side, the press stays where it is.
    for press in [(151.0, 149.0), (50.0, 101.5)] {
        let acts = drag_held(&mut t, &cx, &[press, (260.0, 240.0)], alt);
        assert_eq!(knife_points(acts.last().unwrap()), vec![press, (260.0, 240.0)]);
    }
    // An Alt-click on the snapped press cuts nothing, and neither does a drag back to where the
    // pointer went down.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 101.0, 99.0).with_mods(alt));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 101.0, 99.0).with_mods(alt)), vec![]);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 101.0, 99.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 201.0, 198.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 101.2, 99.0).with_mods(alt));
    assert!(!t.overlays(&cx).iter().any(|o| matches!(o, Overlay::SharedPath { dash: Some(_), .. })), "the line goes");
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 101.2, 99.0).with_mods(alt)), vec![]);
    // A freehand cut keeps its press.
    let acts = drag(&mut t, &cx, &[(101.0, 99.0), (150.0, 120.0), (201.0, 198.0)], Mods::default());
    assert_eq!(knife_points(acts.last().unwrap()), vec![(101.0, 99.0), (150.0, 120.0), (201.0, 198.0)]);
}

/// With Smart Guides off, a straight Knife cut starts where it is pressed, with Snap to Point on
/// or off.
#[test]
fn knife_alt_cut_without_smart_guides_keeps_its_press() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.smart_guides = false;
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("knife");
    for snap_to_point in [false, true] {
        cx.snap_to_point = snap_to_point;
        let acts = drag_held(&mut t, &cx, &[(101.0, 99.0), (201.0, 198.0)], alt);
        assert_eq!(knife_points(acts.last().unwrap()), vec![(101.0, 99.0), (201.0, 198.0)], "Snap to Point {snap_to_point}");
    }
}

/// With Smart Guides on, a straight Knife cut does not start on art in a hidden layer, whose own
/// visibility is still on.
#[test]
fn knife_alt_cut_does_not_snap_to_hidden_art() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    d.node_mut(l).unwrap().visible = false;
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let mut t = GestureTool::new("knife");
    let acts = drag_held(&mut t, &cx, &[(101.0, 99.0), (201.0, 198.0)], alt);
    assert_eq!(knife_points(acts.last().unwrap()), vec![(101.0, 99.0), (201.0, 198.0)]);
}

/// With Smart Guides on, Shift and Alt keep the Knife's cut at 45° steps from the snapped press,
/// and an anchor near the release does not pull the cut off that step.
#[test]
fn knife_shift_alt_cut_steps_from_the_snapped_press() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift_alt = Mods { shift: true, alt: true, ..Default::default() };
    let mut t = GestureTool::new("knife");
    // Pressed by the bottom-left corner, released by the top-right one.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 101.0, 199.0).with_mods(shift_alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 203.0, 104.0).with_mods(shift_alt));
    let shown = overlay_points(&t, &cx);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 203.0, 104.0).with_mods(shift_alt));
    let cut = knife_points(&a);
    assert_eq!(shown, cut);
    assert_eq!(cut[0], (100.0, 200.0));
    let step = 103f64.hypot(96.0) / 2f64.sqrt();
    assert!((cut[1].0 - (100.0 + step)).abs() < 1e-9 && (cut[1].1 - (200.0 - step)).abs() < 1e-9, "{cut:?}");
}

/// The Eraser's Angle and Roundness (Eraser Tool Options) go with its stroke, kept within
/// −180–180° and 1–100%; while it drags, a tip that is not round shows the outline of the area
/// it covers, and a round one the drag as wide as the tip.
#[test]
fn the_eraser_sends_its_tip_and_shows_the_area_it_covers() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("eraser");
    t.set_option("size", &json!(20));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    let round = t.overlays(&cx);
    assert!(matches!(&round[..], [Overlay::Band { width, .. }] if *width == 20.0), "{round:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0));
    for (angle, roundness, sent) in [(90.0, 25.0, (90.0, 25.0)), (400.0, 0.0, (180.0, 1.0)), (-400.0, 250.0, (-180.0, 100.0))] {
        t.set_option("angle", &json!(angle));
        t.set_option("roundness", &json!(roundness));
        assert_eq!((t.options()["angle"].as_f64(), t.options()["roundness"].as_f64()), (Some(sent.0), Some(sent.1)));
        let acts = drag(&mut t, &cx, &[(50.0, 150.0), (250.0, 150.0)], Mods::default());
        assert!(
            matches!(&acts[2][0], Action::Exec(c, v) if c == "path.eraseRegion" && v["size"] == 20.0 && v["angle"] == sent.0 && v["roundness"] == sent.1),
            "{acts:?}"
        );
    }
    // A tip 20 pt long and 5 pt wide, standing upright: along a horizontal drag from x 50 to
    // x 150 the outline reaches 2.5 pt either side of the drag and 10 pt above and below
    // its ends.
    t.set_option("angle", &json!(90));
    t.set_option("roundness", &json!(25));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    let o = t.overlays(&cx);
    let [Overlay::Path { path, width, .. }] = &o[..] else { panic!("{o:?}") };
    assert_eq!(*width, 1.0);
    let b = craft_geom::Shape::bounding_box(path);
    assert!((b.x0 - 47.5).abs() < 0.1 && (b.x1 - 152.5).abs() < 0.1, "{b:?}");
    assert!((b.y0 - 140.0).abs() < 0.1 && (b.y1 - 160.0).abs() < 0.1, "{b:?}");
}

/// The Blob Brush's Angle and Roundness (Blob Brush Tool Options, 0° and 100% by default) go with
/// its stroke, kept within −180–180° and 0–100%; while it drags, a tip that is not round shows the
/// outline of the area it covers with the length label, and an Alt drag that smooths shows the
/// Smooth tool's thin line and the dashed band it smooths.
#[test]
fn the_blob_brush_sends_its_tip_and_shows_the_area_it_covers() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = ToolContext { measurement_labels: true, ..cx(&d, &s, &p) };
    let mut t = GestureTool::new("blobBrush");
    assert_eq!((t.options()["angle"].as_f64(), t.options()["roundness"].as_f64()), (Some(0.0), Some(100.0)));
    t.set_option("size", &json!(20));
    for (angle, roundness, sent) in [(45.0, 25.0, (45.0, 25.0)), (400.0, -5.0, (180.0, 0.0)), (-400.0, 250.0, (-180.0, 100.0))] {
        t.set_option("angle", &json!(angle));
        t.set_option("roundness", &json!(roundness));
        assert_eq!((t.options()["angle"].as_f64(), t.options()["roundness"].as_f64()), (Some(sent.0), Some(sent.1)));
        let acts = drag(&mut t, &cx, &[(50.0, 150.0), (250.0, 150.0)], Mods::default());
        assert!(
            matches!(&acts[2][0], Action::Exec(c, v) if c == "path.blob" && v["size"] == 20.0 && v["angle"] == sent.0 && v["roundness"] == sent.1),
            "{acts:?}"
        );
    }
    // A tip 20 pt long and 5 pt wide, standing upright: along a horizontal drag from x 50 to
    // x 150 the outline reaches 2.5 pt either side of the drag and 10 pt above and below its ends.
    t.set_option("angle", &json!(90));
    t.set_option("roundness", &json!(25));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    let o = t.overlays(&cx);
    let Some(Overlay::Path { path, width, .. }) = o.iter().find(|o| matches!(o, Overlay::Path { .. })) else { panic!("{o:?}") };
    assert_eq!(*width, 1.0);
    let b = craft_geom::Shape::bounding_box(path);
    assert!((b.x0 - 47.5).abs() < 0.1 && (b.x1 - 152.5).abs() < 0.1, "{b:?}");
    assert!((b.y0 - 140.0).abs() < 0.1 && (b.y1 - 160.0).abs() < 0.1, "{b:?}");
    assert!(o.iter().any(|o| matches!(o, Overlay::Measure { .. })), "{o:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 150.0));
    let alt = Mods { alt: true, ..Default::default() };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0).with_mods(alt));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0).with_mods(alt));
    let o = t.overlays(&cx);
    let [Overlay::SharedPath { dash: Some(_), .. }, Overlay::Path { path, width, dashed: false, .. }] = &o[..] else { panic!("{o:?}") };
    assert_eq!(*width, 1.0);
    assert!(craft_geom::Shape::bounding_box(path).height() < 0.1, "{o:?}");
}

/// A drag of `n` points (2 to 10 pt apart) that circles round and crosses itself many times,
/// pressed at `pressure(i)` at point `i`, left down.
fn long_area_drag(t: &mut GestureTool, cx: &ToolContext, n: usize, pressure: impl Fn(usize) -> f32) {
    for i in 0..n {
        let s = i as f64;
        let r = 150.0 + 100.0 * (s * 0.0071).sin();
        let (x, y) = (300.0 + r * (s * 0.04).cos(), 300.0 + r * (s * 0.04).sin());
        let kind = if i == 0 { PointerKind::Down } else { PointerKind::Drag };
        t.pointer(cx, &PointerEvent { pressure: pressure(i), ..PointerEvent::new(kind, x, y) });
    }
    assert_eq!(t.points.len(), n, "every point is a sample");
}

/// The work the last `overlays` did on the area's outline, and whether it left some for later.
fn area_work(t: &GestureTool) -> (area::AreaWork, bool) {
    let Some(a) = t.area.take() else { panic!("no outline") };
    let w = (a.work, a.pending(&t.points));
    t.area.set(Some(a));
    assert_eq!(w.1, t.overlays_pending());
    w
}

/// The most work one `overlays` call can do past [`area::WORK_PER_CALL`]: the one step it is in
/// when it reaches it: a segment of the drag listed in, or checked near, up to 129 × 9 squares of
/// up to 128 segments each, and those segments checked once each.
const AREA_STEP: usize = 2 * (129 * 9 * 129 + 256);

/// Call `overlays` until the outline covers the whole drag, checking each call's work; the
/// number of calls it took.
fn drain_area(t: &GestureTool, cx: &ToolContext) -> usize {
    let mut calls = 0;
    loop {
        t.overlays(cx);
        calls += 1;
        let (w, pending) = area_work(t);
        assert!(w.points <= area::POINTS_PER_CALL, "{w:?}");
        assert!(w.outlined <= 2 * area::POINTS_PER_CALL + 2 * (area::PIECE_SEGMENTS + 1), "{w:?}");
        assert!(w.work <= area::WORK_PER_CALL + AREA_STEP, "{w:?}");
        assert!(w.joined <= area::JOIN_PIECES_PER_CALL + area::BLOCK_PIECES, "{w:?}");
        if !pending {
            return calls;
        }
        assert!(calls < 10_000, "the outline never covers the drag");
    }
}

/// The Blob Brush's and the Eraser's outline of a long drag does a bounded amount of work per
/// frame: each call takes at most `POINTS_PER_CALL` new points, outlines a bounded number of them
/// and checks outlines for a bounded amount of work, leaving the rest for later calls
/// (`overlays_pending`), which finish it with the pointer still. A call after that does nothing
/// until the drag moves, and then only the new step's work. The release sends the whole stroke.
#[test]
fn the_blob_brush_and_the_eraser_outline_a_long_drag_a_bounded_amount_per_frame() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    for (id, angle, roundness, pressure) in [
        ("blobBrush", 0.0, 100.0, false),
        ("blobBrush", 30.0, 40.0, false),
        ("eraser", -60.0, 30.0, false),
        ("blobBrush", 0.0, 100.0, true),
        ("eraser", 45.0, 50.0, true),
    ] {
        let mut t = GestureTool::new(id);
        t.set_option("size", &json!(10));
        t.set_option("angle", &json!(angle));
        t.set_option("roundness", &json!(roundness));
        if pressure {
            t.set_option("sizeMode", &json!("pressure"));
            t.set_option("sizeVariation", &json!(4));
        }
        long_area_drag(&mut t, &cx, 3000, |i| if pressure { 0.3 + 0.6 * ((i % 50) as f32 / 50.0) } else { 1.0 });
        let calls = drain_area(&t, &cx);
        assert!(calls > 1, "{id}: a 3,000-point drag takes several frames");
        // Nothing new: nothing to do, at any zoom (the outline is in document space).
        for zoom in [1.0, 4.0] {
            t.overlays(&ToolContext { zoom, ..cx });
            let (w, pending) = area_work(&t);
            assert_eq!((w.points, w.outlined, w.work, w.joined, pending), (0, 0, 0, 0, false), "{id}");
        }
        // One step more: one point, its piece outlined again, and the outlines near it checked.
        t.pointer(&cx, &PointerEvent { pressure: if pressure { 0.5 } else { 1.0 }, ..PointerEvent::new(PointerKind::Drag, 520.0, 300.0) });
        t.overlays(&cx);
        let (w, _) = area_work(&t);
        assert_eq!(w.points, 1, "{id}");
        assert!(w.outlined <= area::PIECE_SEGMENTS + 1, "{id}: {w:?}");
        if pressure {
            // 3,000 one-segment pieces: only the joined paths near the step are joined again.
            assert!(w.joined <= 8 * area::BLOCK_PIECES, "{id}: {w:?}");
        }
        drain_area(&t, &cx);
        let want = t.stroke_json();
        let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 520.0, 300.0));
        let Some(Action::Exec(_, v)) = acts.first() else { panic!("{acts:?}") };
        assert_eq!(v["points"], want, "{id}: the release sends every point");
        assert_eq!(v["points"].as_array().map(Vec::len), Some(3001), "{id}");
        assert!(t.area.take().is_none() && !t.overlays_pending(), "{id}: the release drops the outline");
    }
}

/// The settled paths of the outline of a long Blob Brush or Eraser drag (each the outline of up
/// to `BLOCK_PIECES` pieces) come back from one call to the next, at any zoom, as the same shared
/// paths, which the host draws again without copying or flattening them. A step of the drag
/// replaces only the paths of the pieces near it.
#[test]
fn the_settled_outline_of_a_long_drag_is_the_same_shared_path_each_frame() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let settled = |o: &[Overlay]| -> Vec<std::sync::Arc<BezPath>> {
        o.iter().filter_map(|o| if let Overlay::SharedPath { path, .. } = o { Some(std::sync::Arc::clone(path)) } else { None }).collect()
    };
    let kept = |was: &[std::sync::Arc<BezPath>], now: &[std::sync::Arc<BezPath>]| {
        now.iter().filter(|n| was.iter().any(|w| std::sync::Arc::ptr_eq(w, n))).count()
    };
    for (id, angle, roundness, pressure) in
        [("blobBrush", 0.0, 100.0, false), ("eraser", -60.0, 30.0, false), ("blobBrush", 0.0, 100.0, true), ("eraser", 45.0, 50.0, true)]
    {
        let mut t = GestureTool::new(id);
        t.set_option("size", &json!(10));
        t.set_option("angle", &json!(angle));
        t.set_option("roundness", &json!(roundness));
        if pressure {
            t.set_option("sizeMode", &json!("pressure"));
            t.set_option("sizeVariation", &json!(4));
        }
        let n = if pressure { 3000 } else { 6000 };
        long_area_drag(&mut t, &cx, n, |i| if pressure { 0.3 + 0.6 * ((i % 50) as f32 / 50.0) } else { 1.0 });
        drain_area(&t, &cx);
        let first = settled(&t.overlays(&cx));
        assert!(first.len() > 1, "{id}: {} settled paths", first.len());
        for zoom in [1.0, 4.0, 1.0] {
            let again = settled(&t.overlays(&ToolContext { zoom, ..cx }));
            assert_eq!(again.len(), first.len(), "{id}");
            assert_eq!(kept(&first, &again), first.len(), "{id}: at zoom {zoom}, every settled path is the one shown before");
        }
        // One step more along the drag: with Size set to Pressure each path holds 64 one-segment
        // pieces, part of one turn of the drag, and the paths far from the step stay the ones shown
        // before. (Without it a path holds 64 pieces of 32 segments, many turns round the circle.)
        if !pressure {
            continue;
        }
        let s = n as f64;
        let r = 150.0 + 100.0 * (s * 0.0071).sin();
        let (x, y) = (300.0 + r * (s * 0.04).cos(), 300.0 + r * (s * 0.04).sin());
        t.pointer(&cx, &PointerEvent { pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, x, y) });
        drain_area(&t, &cx);
        let after = settled(&t.overlays(&cx));
        let replaced = after.len() - kept(&first, &after);
        assert!((1..=8).contains(&replaced), "{id}: {replaced} of {} settled paths replaced", after.len());
    }
}

/// The points the last `overlays` call copied into new paths for a drag's line.
fn line_built(t: &GestureTool) -> usize {
    let line = t.line.take();
    let built = line.as_ref().map_or(0, |l| l.built());
    t.line.set(line);
    built
}

/// The points of piece `k` of the line of a drag through `pts`. A piece other than the first starts
/// halfway along the segment after its first point, and a piece other than the last (`settled`)
/// ends halfway along the segment after its last point, where the next piece starts.
fn piece_points(pts: &[Point], k: usize, settled: bool) -> Vec<Point> {
    let from = k * line::PIECE_SEGMENTS;
    let to = if settled { from + line::PIECE_SEGMENTS } else { pts.len() - 1 };
    let mut want = vec![if k == 0 { pts[0] } else { pts[from].midpoint(pts[from + 1]) }];
    want.extend_from_slice(&pts[from + 1..=to]);
    if settled {
        want.push(pts[to].midpoint(pts[to + 1]));
    }
    want
}

/// The line of a long round Eraser, Knife, Path Eraser or Pencil (Live preview off) drag shows in
/// pieces, and the steps of a round Eraser drag whose Size follows the pen each as its own path.
/// They come back from one call to the next, at any zoom, as the same shared paths, which the host
/// draws again without building them again; the call copies no point into a new path. A step of
/// the drag builds again only the last piece, or adds one step. The pieces run through every point
/// of the drag, each from where the one before ends, halfway along a segment, so no part of the
/// line is drawn twice, and the Knife's dashes go on from one piece to the next.
#[test]
fn the_line_of_a_long_drag_is_the_same_shared_pieces_each_frame() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    // Each shared path with its width when it is a band, and where its dashes start.
    let shared = |o: &[Overlay]| -> Vec<(std::sync::Arc<BezPath>, Option<f32>, Option<f64>)> {
        o.iter()
            .filter_map(|o| match o {
                Overlay::SharedPath { path, dash, .. } => Some((std::sync::Arc::clone(path), None, *dash)),
                Overlay::Band { path, width, .. } => Some((std::sync::Arc::clone(path), Some(*width), None)),
                _ => None,
            })
            .collect()
    };
    let points_of = |p: &BezPath| -> Vec<Point> { p.elements().iter().filter_map(|e| e.end_point()).collect() };
    let n = 3000;
    for (id, pressure) in [("eraser", false), ("knife", false), ("pathEraser", false), ("pencil", false), ("eraser", true)] {
        let mut t = GestureTool::new(id);
        t.set_option("size", &json!(10));
        t.set_option("livePreview", &json!(false));
        if pressure {
            t.set_option("sizeMode", &json!("pressure"));
            t.set_option("sizeVariation", &json!(4));
        }
        long_area_drag(&mut t, &cx, n, |i| if pressure { 0.3 + 0.6 * ((i % 50) as f32 / 50.0) } else { 1.0 });
        let first = shared(&t.overlays(&cx));
        assert!(t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Path { .. })), "{id}: no path of the drag is built for the call alone");
        if pressure {
            assert_eq!(first.len(), n - 1, "{id}: a path for each step");
            for (j, (path, width, _)) in first.iter().enumerate() {
                assert_eq!(points_of(path), t.points[j..=j + 1], "{id}: step {j}");
                assert!(width.is_some(), "{id}: step {j} is a band");
            }
        } else {
            assert!(first.len() > 1, "{id}: {} pieces", first.len());
            let mut along = 0.0;
            for (k, (path, width, dash)) in first.iter().enumerate() {
                let got = points_of(path);
                assert_eq!(got, piece_points(&t.points, k, k + 1 < first.len()), "{id}: piece {k}");
                assert_eq!(*width, (id == "eraser").then_some(10.0), "{id}: only the Eraser shows the band its tip covers");
                match dash {
                    Some(at) => assert!(id == "knife" && (at - along).abs() < 1e-6, "{id}: piece {k} dashes from {at}, not {along}"),
                    None => assert_ne!(id, "knife"),
                }
                along += got.windows(2).map(|w| w[0].distance(w[1])).sum::<f64>();
            }
            assert_eq!(first.len() - 1, (n - 3) / line::PIECE_SEGMENTS, "{id}: the last piece holds the points no settled piece holds");
        }
        for zoom in [1.0, 4.0, 1.0] {
            let again = shared(&t.overlays(&ToolContext { zoom, ..cx }));
            assert_eq!(line_built(&t), 0, "{id}: at zoom {zoom}, no point is copied into a new path");
            assert_eq!(again.len(), first.len(), "{id}");
            assert!(
                again.iter().zip(&first).all(|(a, b)| std::sync::Arc::ptr_eq(&a.0, &b.0)),
                "{id}: at zoom {zoom}, every path is the one shown before"
            );
        }
        // One step more along the drag.
        let s = n as f64;
        let r = 150.0 + 100.0 * (s * 0.0071).sin();
        let (x, y) = (300.0 + r * (s * 0.04).cos(), 300.0 + r * (s * 0.04).sin());
        t.pointer(&cx, &PointerEvent { pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, x, y) });
        let after = shared(&t.overlays(&cx));
        let built = line_built(&t);
        let kept = after.iter().filter(|a| first.iter().any(|f| std::sync::Arc::ptr_eq(&a.0, &f.0))).count();
        if pressure {
            assert_eq!((built, after.len(), kept), (2, n, n - 1), "{id}: one step added");
        } else {
            assert!(built <= line::PIECE_SEGMENTS + 2, "{id}: {built} points copied");
            assert_eq!(kept, first.len() - 1, "{id}: only the last piece is built again");
        }
        let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, x, y));
        assert!(!acts.is_empty(), "{id}: the release still acts");
        assert!(t.line.take().is_none(), "{id}: the release drops the pieces");
    }
}

/// The outline a Blob Brush or Eraser drag shows does not change what its release sends: the same
/// drag sends the same command whether or not its outline was drawn along the way.
#[test]
fn drawing_the_outline_of_a_drag_does_not_change_what_its_release_sends() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    for (id, angle, roundness, pressure) in
        [("blobBrush", 0.0, 100.0, false), ("blobBrush", 30.0, 40.0, true), ("eraser", -60.0, 30.0, false), ("eraser", 45.0, 50.0, true)]
    {
        let release = |drawn: bool| {
            let mut t = GestureTool::new(id);
            t.set_option("size", &json!(10));
            t.set_option("angle", &json!(angle));
            t.set_option("roundness", &json!(roundness));
            if pressure {
                t.set_option("sizeMode", &json!("pressure"));
                t.set_option("sizeVariation", &json!(4));
            }
            for i in 0..800 {
                let s = i as f64;
                let r = 150.0 + 100.0 * (s * 0.0071).sin();
                let (x, y) = (300.0 + r * (s * 0.04).cos(), 300.0 + r * (s * 0.04).sin());
                let kind = if i == 0 { PointerKind::Down } else { PointerKind::Drag };
                let pressure = if pressure { 0.3 + 0.6 * ((i % 50) as f32 / 50.0) } else { 1.0 };
                t.pointer(&cx, &PointerEvent { pressure, ..PointerEvent::new(kind, x, y) });
                if drawn {
                    t.overlays(&cx);
                }
            }
            if drawn {
                drain_area(&t, &cx);
            }
            t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 300.0, 300.0))
        };
        let (drawn, not_drawn) = (release(true), release(false));
        assert!(matches!(drawn.first(), Some(Action::Exec(..))), "{id}: {drawn:?}");
        assert_eq!(drawn, not_drawn, "{id}");
    }
}

/// The bounds of the brush tip in the document, at the pointer or on the line of a Shift-drag.
fn tip_bounds(t: &GestureTool, cx: &ToolContext) -> Option<Rect> {
    t.tip(cx).map(|(at, ring)| craft_geom::Shape::bounding_box(&ring.path(at)))
}

/// Do the overlays `o` hold a brush tip: a black line on a white halo?
fn draws_a_tip(o: &[Overlay]) -> bool {
    o.windows(2).any(|pair| matches!(pair, [Overlay::Path { color: [0xff, 0xff, 0xff], width: 3.0, .. }, Overlay::Path { color: [0, 0, 0], .. }]))
}

/// Every flattened point of the paths `o` (the outline shown).
fn shown_points(o: &[Overlay]) -> Vec<(Point, Point)> {
    let mut lines = vec![];
    for o in o {
        let path = match o {
            Overlay::Path { path, .. } => path,
            Overlay::SharedPath { path, .. } => &**path,
            _ => continue,
        };
        let mut pen = Point::ZERO;
        let mut start = Point::ZERO;
        craft_geom::kurbo::flatten(path.elements().iter().copied(), 0.01, |el| match el {
            craft_geom::PathEl::MoveTo(p) => (pen, start) = (p, p),
            craft_geom::PathEl::LineTo(p) => {
                lines.push((pen, p));
                pen = p;
            }
            craft_geom::PathEl::ClosePath => {
                lines.push((pen, start));
                pen = start;
            }
            _ => {}
        });
    }
    lines
}

fn distance_to_line(q: Point, (a, b): (Point, Point)) -> f64 {
    let d = b - a;
    let t = if d.hypot2() > 0.0 { ((q - a).dot(d) / d.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
    q.distance(a + d * t)
}

/// Once a long drag's outline is finished it is the outline of the whole area its tip covers, as
/// `blob_area` and `eraser_area` give it: no line inside the area (where pieces of the drag
/// overlap or it crosses itself), and no gap along its edge.
#[test]
fn the_outline_of_a_long_drag_is_the_edge_of_the_whole_area() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    for (id, angle, roundness) in [("blobBrush", 0.0, 100.0), ("eraser", 30.0, 40.0)] {
        let mut t = GestureTool::new(id);
        t.set_option("size", &json!(12));
        t.set_option("angle", &json!(angle));
        t.set_option("roundness", &json!(roundness));
        long_area_drag(&mut t, &cx, 700, |_| 1.0);
        drain_area(&t, &cx);
        let shown = shown_points(&t.overlays(&cx));
        let tip = if id == "blobBrush" { blob_tip(angle, roundness) } else { eraser_tip(angle, roundness) };
        let squash = tip.inverse();
        let round: Vec<Point> = t.points.iter().map(|p| squash * *p).collect();
        // Nothing shows inside the area: every point shown is about the tip's radius from the drag.
        for &(a, _) in &shown {
            let q = squash * a;
            let inner = round.windows(2).map(|w| distance_to_line(q, (w[0], w[1]))).fold(f64::INFINITY, f64::min);
            assert!(inner > 6.0 * 0.9, "{id}: a line {inner} from the drag, inside the area, at {a:?}");
        }
        // The whole edge shows.
        let exact = if id == "blobBrush" {
            super::super::blob_area(&t.points, 12.0, angle, roundness)
        } else {
            super::super::eraser_area(&t.points, 12.0, angle, roundness)
        };
        let edge = shown_points(&[Overlay::Path { path: exact.to_bezpath(), color: FEEDBACK, width: 1.0, dashed: false }]);
        for &(a, _) in &edge {
            let gap = shown.iter().map(|l| distance_to_line(a, *l)).fold(f64::INFINITY, f64::min);
            assert!(gap < 0.6, "{id}: the edge at {a:?} is {gap} from the outline shown");
        }
    }
}

/// A drag with a very long step (a jump of 20,000 pt with a 1 pt tip) still finishes its outline
/// a bounded amount at a time, and the outline reaches both ends of the jump.
#[test]
fn a_long_jump_in_a_blob_brush_drag_is_outlined_a_bounded_amount_at_a_time() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("blobBrush");
    t.set_option("size", &json!(1));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
    for i in 1..400 {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, f64::from(i) * 2.0, 0.0));
    }
    // Over and back across the first steps, then out 20,000 pt and back over the same line.
    for x in [20_000.0, 400.0, 20_000.0, 10.0] {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, 0.3));
    }
    drain_area(&t, &cx);
    let o = t.overlays(&cx);
    let b = o
        .iter()
        .filter_map(|o| match o {
            Overlay::Path { path, .. } => Some(craft_geom::Shape::bounding_box(path)),
            Overlay::SharedPath { path, .. } => Some(craft_geom::Shape::bounding_box(&**path)),
            _ => None,
        })
        .reduce(|a, b| a.union(b));
    let Some(b) = b else { panic!("{o:?}") };
    assert!((b.x0 + 0.5).abs() < 0.01 && (b.x1 - 20_000.5).abs() < 0.01, "{b:?}");
}

/// A drag of many long steps (60 times the tip's size) lists each step in a bounded number of the
/// grid's squares, so the grid does not grow with the steps' length.
#[test]
fn long_steps_of_a_drag_are_listed_in_a_bounded_number_of_squares() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("eraser");
    t.set_option("size", &json!(1));
    t.set_option("roundness", &json!(50));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
    for i in 1..=2000 {
        let x = if i % 2 == 0 { 0.0 } else { 60.0 };
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, f64::from(i) * 0.05));
    }
    assert_eq!(t.points.len(), 2001);
    drain_area(&t, &cx);
    let Some(a) = t.area.take() else { panic!("no outline") };
    assert!(a.listed() <= 2000 * 3 * (32 + 1) && a.listed() <= area::LISTINGS, "{}", a.listed());
}

/// Escape, the release and leaving the tool drop the outline built so far; the next drag starts
/// a new one, and its length label counts that drag alone.
#[test]
fn escape_and_leaving_the_tool_drop_the_drag_outline() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = ToolContext { measurement_labels: true, ..cx(&d, &s, &p) };
    for id in ["blobBrush", "eraser"] {
        let mut t = GestureTool::new(id);
        t.set_option("roundness", &json!(50));
        long_area_drag(&mut t, &cx, 1000, |_| 1.0);
        t.overlays(&cx);
        assert!(t.overlays_pending(), "{id}: a 1,000-point drag takes more than one frame");
        t.key(&cx, ToolKey::Escape, Mods::default());
        assert!(t.area.take().is_none() && !t.overlays_pending(), "{id}: Escape drops it");
        long_area_drag(&mut t, &cx, 1000, |_| 1.0);
        t.overlays(&cx);
        t.deactivate(&cx);
        assert!(t.area.take().is_none() && !t.overlays_pending(), "{id}: leaving the tool drops it");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
        let o = t.overlays(&cx);
        let want = format!("L: {}", cx.len(100.0));
        assert_eq!(o.iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &want)), id == "blobBrush", "{id}: {o:?}");
    }
}

/// #1661: `[` and `]` step the stroke weight with the Paintbrush, which has no size of its own, and a stroke being
/// drawn keeps its weight. The Pencil leaves the keys alone.
#[test]
fn brackets_step_the_stroke_weight_with_the_paintbrush() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("paintbrush");
    let size = t.size;
    for (key, command) in [(ToolKey::BracketLeft, "stroke.weightDown"), (ToolKey::BracketRight, "stroke.weightUp")] {
        assert!(t.claims_key(&cx, key), "{key:?}");
        assert_eq!(t.key(&cx, key, Mods::default()), vec![Action::Exec(command.into(), json!({"orNewArt": true}))], "{key:?}");
    }
    assert_eq!(t.size, size);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 40.0, 5.0));
    // The key stays the tool's, so no shortcut runs mid-stroke either.
    assert!(t.claims_key(&cx, ToolKey::BracketRight));
    assert_eq!(t.key(&cx, ToolKey::BracketRight, Mods::default()), vec![], "a stroke is being drawn");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 80.0, 0.0));
    assert_eq!(t.key(&cx, ToolKey::BracketRight, Mods::default()).len(), 1, "the stroke is done");
    let mut pencil = GestureTool::new("pencil");
    assert!(!pencil.claims_key(&cx, ToolKey::BracketRight));
    assert_eq!(pencil.key(&cx, ToolKey::BracketRight, Mods::default()), vec![]);
}

/// #4977: the Blob Brush and the Eraser show their tip at the pointer before a press and while
/// painting: its outline at its size, angle and roundness, a black line on a white halo, following
/// `[` / `]` and Tool Options at once. It goes when the hover ends, while Cmd/Ctrl lends a selection
/// tool and while Alt lends the Blob Brush the Smooth tool. The other gesture tools show none.
#[test]
fn the_blob_brush_and_the_eraser_show_their_tip_at_the_pointer() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let bounds = |t: &GestureTool, cx: &ToolContext| {
        assert_eq!(t.pointer_ring(cx), t.tip(cx).map(|(_, ring)| ring), "the pointer has the tip");
        assert!(!draws_a_tip(&t.overlays(cx)), "the canvas draws no second one");
        tip_bounds(t, cx)
    };
    let near = |b: Option<craft_geom::Rect>, want: (f64, f64, f64, f64)| {
        let b = b.unwrap_or_else(|| panic!("no tip"));
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let hover = |t: &mut GestureTool, cx: &ToolContext, m: Mods| t.pointer(cx, &PointerEvent::new(PointerKind::Move, 100.0, 50.0).with_mods(m));
    for id in ["blobBrush", "eraser"] {
        let mut t = GestureTool::new(id);
        assert_eq!(bounds(&t, &cx), None, "{id}: nothing before the pointer comes");
        hover(&mut t, &cx, Mods::default());
        near(bounds(&t, &cx), (95.0, 45.0, 105.0, 55.0));
        // `]` grows it at once, without a move; Tool Options too.
        t.key(&cx, ToolKey::BracketRight, Mods::default());
        near(bounds(&t, &cx), (94.5, 44.5, 105.5, 55.5));
        t.set_option("size", &json!(20));
        near(bounds(&t, &cx), (90.0, 40.0, 110.0, 60.0));
        // Upright and a quarter as wide: 5 pt across, 20 pt tall.
        t.set_option("angle", &json!(90));
        t.set_option("roundness", &json!(25));
        near(bounds(&t, &cx), (97.5, 40.0, 102.5, 60.0));
        // It follows the drag.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 50.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 50.0));
        near(bounds(&t, &cx), (197.5, 40.0, 202.5, 60.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 200.0, 50.0));
        t.hover_ended(&cx);
        assert_eq!(bounds(&t, &cx), None, "{id}: gone with the hover");
        hover(&mut t, &cx, Mods::default());
        assert!(t.deactivate(&cx).is_empty());
        assert_eq!(bounds(&t, &cx), None, "{id}: gone with the tool");
    }
    // Alt before a press lends the Blob Brush the Smooth tool, and Cmd/Ctrl either tool a
    // selection tool, whose cursors show instead.
    let mut t = GestureTool::new("blobBrush");
    hover(&mut t, &cx, Mods { alt: true, ..Default::default() });
    assert_eq!(bounds(&t, &cx), None);
    let mut t = GestureTool::new("eraser");
    hover(&mut t, &cx, Mods { cmd: true, ..Default::default() });
    assert_eq!(bounds(&t, &cx), None);
    for id in ["pencil", "paintbrush", "smooth", "knife", "pathEraser", "join"] {
        let mut t = GestureTool::new(id);
        hover(&mut t, &cx, Mods::default());
        assert_eq!(t.pointer_ring(&cx), None, "{id}");
    }
}

/// A rotation-capable pen shows the current Bristle brush's tip before and during a Paintbrush
/// stroke. A mouse, a pen without rotation and a borrowed selection tool do not.
#[test]
fn bristle_tip_annotator_follows_a_rotation_capable_pen() {
    let (mut d, id) = doc_with_rect();
    d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("Bristle Flat Fan"));
    let s = Selection::default();
    let p = paint();
    let view = cx(&d, &s, &p);
    let bounds = |t: &GestureTool, cx: &ToolContext| {
        assert_eq!(t.pointer_ring(cx), t.tip(cx).map(|(_, ring)| ring), "the pointer has the tip");
        assert!(!draws_a_tip(&t.overlays(cx)), "the canvas draws no second one");
        tip_bounds(t, cx)
    };
    let mut tool = GestureTool::new("paintbrush");
    let at = |rotation| PointerEvent {
        pen: Some(PenPose { tilt: Some([30.0, 0.0]), rotation, wheel: None }),
        ..PointerEvent::new(PointerKind::Move, 100.0, 50.0)
    };
    assert!(bounds(&tool, &view).is_none());
    tool.pointer(&view, &PointerEvent::new(PointerKind::Move, 100.0, 50.0));
    assert!(bounds(&tool, &view).is_none(), "mouse");
    tool.pointer(&view, &at(None));
    assert!(bounds(&tool, &view).is_none(), "pen without rotation");
    tool.pointer(&view, &at(Some(0.0)));
    let horizontal = bounds(&tool, &view).expect("rotating pen shows a tip");
    let mut selected = Selection::default();
    selected.set([id]);
    let selected_view = cx(&d, &selected, &p);
    tool.pointer(&selected_view, &at(Some(0.0)).with_mods(Mods { alt: true, ..Default::default() }));
    assert!(bounds(&tool, &selected_view).is_none(), "Alt borrows Smooth for a selected path");
    tool.pointer(&view, &at(Some(0.0)));
    let mut wider_paint = p.clone();
    wider_paint.stroke_width = 10.0;
    let wider_view = cx(&d, &s, &wider_paint);
    let wider = bounds(&tool, &wider_view).expect("stroke width scales the tip");
    assert!((wider.width() - horizontal.width() * 10.0).abs() < 1e-6, "{horizontal:?}, {wider:?}");
    wider_paint.stroke_width = 0.0;
    assert!(bounds(&tool, &cx(&d, &s, &wider_paint)).is_none(), "a zero-width stroke has no tip");
    tool.pointer(&view, &at(Some(90.0)));
    let vertical = bounds(&tool, &view).expect("tip turns with the barrel");
    assert!(horizontal.width() > horizontal.height() * 2.0, "{horizontal:?}");
    assert!(vertical.height() > vertical.width() * 2.0, "{vertical:?}");
    let mut light = at(Some(0.0));
    light.kind = PointerKind::Down;
    light.pressure = 0.1;
    tool.pointer(&view, &light);
    let light_tip = bounds(&tool, &view).expect("light pressure shows a smaller tip");
    let mut heavy = light;
    heavy.kind = PointerKind::Drag;
    heavy.pressure = 0.9;
    tool.pointer(&view, &heavy);
    let heavy_tip = bounds(&tool, &view).expect("heavy pressure shows a larger tip");
    assert!(heavy_tip.width() > light_tip.width() * 1.5, "{light_tip:?}, {heavy_tip:?}");
    let mut release = heavy;
    release.kind = PointerKind::Up;
    tool.pointer(&view, &release);
    let mut alt_stroke = light;
    alt_stroke.pressure = 0.5;
    tool.pointer(&selected_view, &alt_stroke);
    alt_stroke.kind = PointerKind::Drag;
    alt_stroke.mods.alt = true;
    tool.pointer(&selected_view, &alt_stroke);
    assert!(bounds(&tool, &selected_view).is_some(), "Alt during a drawing stroke keeps the tip");
    alt_stroke.kind = PointerKind::Up;
    tool.pointer(&selected_view, &alt_stroke);
    assert_eq!(tool.cursor(&selected_view, alt_stroke.pos, alt_stroke.mods), Cursor::Smooth);
    assert!(bounds(&tool, &selected_view).is_none(), "Alt release borrows Smooth without a stale tip");
    // A completed stroke can select its new path after `pointer` returns its actions. The overlay
    // must use that current selection even without a further pointer move.
    let mut newly_selected = GestureTool::new("paintbrush");
    let mut new_stroke = light;
    newly_selected.pointer(&view, &new_stroke);
    new_stroke.kind = PointerKind::Drag;
    new_stroke.mods.alt = true;
    newly_selected.pointer(&view, &new_stroke);
    new_stroke.kind = PointerKind::Up;
    newly_selected.pointer(&view, &new_stroke);
    assert!(bounds(&newly_selected, &view).is_some(), "no selected path borrows Smooth yet");
    assert_eq!(newly_selected.cursor(&selected_view, new_stroke.pos, new_stroke.mods), Cursor::Smooth);
    assert!(bounds(&newly_selected, &selected_view).is_none(), "post-commit selection also hides the tip");
    tool.pointer(&view, &at(Some(0.0)));
    assert!(bounds(&tool, &view).is_some(), "a normal pen hover shows the tip");
    tool.pointer(&view, &at(Some(0.0)).with_mods(Mods { cmd: true, ..Default::default() }));
    assert!(bounds(&tool, &view).is_none(), "selection tool borrowed by Cmd");
    tool.pointer(&view, &at(Some(0.0)));
    tool.hover_ended(&view);
    assert!(bounds(&tool, &view).is_none(), "leaving the canvas");

    let (mut d, _) = doc_with_rect();
    d.unknown.insert(vectorcraft_brush::CURRENT_KEY.into(), json!("3 pt. Round"));
    let calligraphic = cx(&d, &s, &p);
    tool.pointer(&calligraphic, &at(Some(0.0)));
    assert!(bounds(&tool, &calligraphic).is_none(), "other brush types keep their cursor");
}

/// Eraser Tool Options' Angle, Roundness and Size variation menus: the Eraser keeps each mode and
/// Variation, the release sends them with the pen's readings along the drag, and while it erases
/// its tip outline at the pointer takes the angle, roundness and size the pen gives there. The Blob
/// Brush's Size takes Fixed and Pressure only, and it has no Angle or Roundness menus.
#[test]
fn the_eraser_tip_follows_its_variation_modes() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let tip = |t: &GestureTool| tip_bounds(t, &cx).unwrap_or_else(|| panic!("no tip"));
    let near = |b: craft_geom::Rect, want: (f64, f64, f64, f64)| {
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let mut t = GestureTool::new("eraser");
    assert_eq!(
        (t.options()["angleMode"].clone(), t.options()["roundnessMode"].clone(), t.options()["sizeMode"].clone()),
        (json!("fixed"), json!("fixed"), json!("fixed")),
        "Fixed by default"
    );
    for (k, v) in [
        ("size", json!(20)),
        ("roundness", json!(25)),
        ("angleMode", json!("rotation")),
        ("angleVariation", json!(90)),
        ("roundnessMode", json!("random")),
        ("roundnessVariation", json!(10)),
        ("sizeMode", json!("tilt")),
        ("sizeVariation", json!(8)),
    ] {
        t.set_option(k, &v);
    }
    let o = t.options();
    assert_eq!(
        [&o["angleMode"], &o["angleVariation"], &o["roundnessMode"], &o["roundnessVariation"], &o["sizeMode"], &o["sizeVariation"]],
        [&json!("rotation"), &json!(90.0), &json!("random"), &json!(10.0), &json!("tilt"), &json!(8.0)]
    );
    // `tool.setOption` takes back what the tool reports, and refuses a mode or Variation it does
    // not take.
    let reported = o.as_object().unwrap().clone();
    assert_eq!(t.check_options(&reported), Ok(()));
    for mode in Variation::ALL {
        for k in ["sizeMode", "angleMode", "roundnessMode"] {
            assert_eq!(t.check_option(k, &json!(mode.id())), Ok(()), "{k} {mode:?}");
        }
    }
    let modes = "must be one of `fixed`, `random`, `pressure`, `tilt`, `bearing`, `rotation`, `stylusWheel`";
    assert_eq!(t.check_option("angleMode", &json!("wheel")), Err(format!("`angleMode` {modes}")));
    assert_eq!(t.check_option("angleVariation", &json!(181)), Err("`angleVariation` must be a number from 0 to 180".into()));
    assert_eq!(t.check_option("roundnessVariation", &json!(500)), Err("`roundnessVariation` must be a number from 0 to 100".into()));
    // A mode it does not have leaves the mode as it was; a Variation is kept within its range.
    t.set_option("angleMode", &json!("wheel"));
    t.set_option("roundnessVariation", &json!(500));
    assert_eq!((t.options()["angleMode"].clone(), t.options()["roundnessVariation"].clone()), (json!("rotation"), json!(100.0)));
    t.set_option("roundnessVariation", &json!(10));
    // Before a press the outline is the set tip: 20 by 5 pt, lying level.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 100.0, 50.0));
    near(tip(&t), (90.0, 47.5, 110.0, 52.5));
    // Erasing with the barrel turned half way round and the pen upright, the tip stands upright and
    // is 28 by 7 pt; Random leaves the roundness as set.
    let pen = Some(PenPose { tilt: Some([0.0, 0.0]), rotation: Some(180.0), wheel: None });
    t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (196.5, 36.0, 203.5, 64.0));
    let acts = t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    let Some(Action::Exec(c, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!(c, "path.eraseRegion");
    assert_eq!(
        [&v["angleMode"], &v["angleVariation"], &v["roundnessMode"], &v["roundnessVariation"], &v["sizeMode"], &v["sizeVariation"]],
        [&json!("rotation"), &json!(90.0), &json!("random"), &json!(10.0), &json!("tilt"), &json!(8.0)]
    );
    assert_eq!(
        v["points"],
        json!([[100.0, 50.0, 0.5, 0.0, 0.0, 180.0], [200.0, 50.0, 0.5, 0.0, 0.0, 180.0]]),
        "the pen's readings go with the points"
    );
    // A mouse drag, which reads no tilt or rotation, keeps the set tip.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 50.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 50.0));
    near(tip(&t), (190.0, 47.5, 210.0, 52.5));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 200.0, 50.0));
    // A point without a reading after one with it goes back to the set tip there, as the release
    // erases it.
    t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (190.0, 47.5, 210.0, 52.5));
    t.pointer(&cx, &PointerEvent { pressure: 0.5, ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
}

/// The Blob Brush's Angle, Roundness and Size each take every variation mode, Fixed by default. Its
/// stroke sends the modes, the Variations and what the pen read. The tip outline and the outline of
/// the area it covers follow the pen, down to a roundness of 0%; a mouse keeps the set tip.
#[test]
fn the_blob_brush_tip_follows_its_modes() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let tip = |t: &GestureTool| tip_bounds(t, &cx).unwrap_or_else(|| panic!("no tip"));
    let near = |b: craft_geom::Rect, want: (f64, f64, f64, f64)| {
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let mut t = GestureTool::new("blobBrush");
    for (mode_key, variation_key, most) in
        [("angleMode", "angleVariation", 180.0), ("roundnessMode", "roundnessVariation", 100.0), ("sizeMode", "sizeVariation", 1000.0)]
    {
        assert_eq!((&t.options()[mode_key], &t.options()[variation_key]), (&json!("fixed"), &json!(0.0)), "Fixed by default");
        for mode in Variation::ALL {
            assert_eq!(t.check_option(mode_key, &json!(mode.id())), Ok(()), "{mode_key} {mode:?}");
            t.set_option(mode_key, &json!(mode.id()));
            assert_eq!(t.options()[mode_key], json!(mode.id()));
        }
        assert!(t.check_option(mode_key, &json!("wheel")).is_err());
        assert_eq!(t.check_option(variation_key, &json!(most)), Ok(()));
        assert!(t.check_option(variation_key, &json!(most + 1.0)).is_err());
        t.set_option(mode_key, &json!("wheel"));
        assert_eq!(t.options()[mode_key], json!(Variation::ALL[Variation::ALL.len() - 1].id()), "an unknown mode leaves the mode as it was");
    }
    for (k, v) in [
        ("size", json!(20)),
        ("roundness", json!(25)),
        ("angleMode", json!("rotation")),
        ("angleVariation", json!(90)),
        ("roundnessMode", json!("random")),
        ("roundnessVariation", json!(10)),
        ("sizeMode", json!("tilt")),
        ("sizeVariation", json!(8)),
    ] {
        t.set_option(k, &v);
    }
    // Before a press the outline is the set tip: 20 by 5 pt, lying level.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 100.0, 50.0));
    near(tip(&t), (90.0, 47.5, 110.0, 52.5));
    // Painting with the barrel turned half way round and the pen upright, the tip stands upright and
    // is 28 by 7 pt; Random leaves the roundness as set.
    let pen = Some(PenPose { tilt: Some([0.0, 0.0]), rotation: Some(180.0), wheel: None });
    t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (196.5, 36.0, 203.5, 64.0));
    let acts = t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    let Some(Action::Exec(c, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!(c, "path.blob");
    assert_eq!(
        [&v["angleMode"], &v["angleVariation"], &v["roundnessMode"], &v["roundnessVariation"], &v["sizeMode"], &v["sizeVariation"]],
        [&json!("rotation"), &json!(90.0), &json!("random"), &json!(10.0), &json!("tilt"), &json!(8.0)]
    );
    assert_eq!(v["points"], json!([[100.0, 50.0, 0.5, 0.0, 0.0, 180.0], [200.0, 50.0, 0.5, 0.0, 0.0, 180.0]]));
    // A mouse drag, which reads no tilt or rotation, keeps the set tip.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 50.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 50.0));
    near(tip(&t), (190.0, 47.5, 210.0, 52.5));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 200.0, 50.0));
    // The area: with the barrel turned half way round the 20 by 5 pt tip stands upright all along
    // the drag.
    t.set_option("sizeMode", &json!("fixed"));
    let area = |t: &GestureTool| {
        drain_area(t, &cx);
        let o = t.overlays(&cx);
        o.iter()
            .filter_map(|o| match o {
                Overlay::Path { path, .. } => Some(craft_geom::Shape::bounding_box(path)),
                Overlay::SharedPath { path, .. } => Some(craft_geom::Shape::bounding_box(&**path)),
                _ => None,
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or_else(|| panic!("{o:?}"))
    };
    let at = |kind, x, pen| PointerEvent { pen, ..PointerEvent::new(kind, x, 150.0) };
    let turned = Some(PenPose { tilt: None, rotation: Some(180.0), wheel: None });
    t.pointer(&cx, &at(PointerKind::Down, 50.0, turned));
    t.pointer(&cx, &at(PointerKind::Drag, 150.0, turned));
    near(area(&t), (47.5, 140.0, 152.5, 160.0));
    t.pointer(&cx, &at(PointerKind::Up, 150.0, turned));
    // Roundness 25% less 40 with the wheel at 0 is 0%: a level tip under a tenth of a point tall, where
    // the Eraser's stays 1% round, 0.2 pt tall.
    for (k, v) in [("angleMode", json!("fixed")), ("roundnessMode", json!("stylusWheel")), ("roundnessVariation", json!(40))] {
        t.set_option(k, &v);
    }
    let low = Some(PenPose { tilt: None, rotation: None, wheel: Some(0.0) });
    t.pointer(&cx, &at(PointerKind::Down, 50.0, low));
    t.pointer(&cx, &at(PointerKind::Drag, 150.0, low));
    let flat = area(&t);
    assert!((flat.width() - 120.0).abs() < 0.01 && flat.height() < 0.1, "{flat:?}");
}

/// The Blob Brush's Size on Stylus Wheel follows the wheel the pen recorded, in the tip outline
/// while it paints (its roundness kept as set, 0% included) and in the points the release sends;
/// a pen that gives no wheel keeps the Size.
#[test]
fn the_blob_brush_size_follows_the_stylus_wheel() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let tip = |t: &GestureTool| tip_bounds(t, &cx).unwrap_or_else(|| panic!("no tip"));
    let near = |b: craft_geom::Rect, want: (f64, f64, f64, f64)| {
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let mut t = GestureTool::new("blobBrush");
    assert_eq!(t.check_option("sizeMode", &json!("stylusWheel")), Ok(()));
    for (k, v) in [("size", json!(20)), ("roundness", json!(50)), ("sizeMode", json!("stylusWheel")), ("sizeVariation", json!(8))] {
        t.set_option(k, &v);
    }
    assert_eq!((t.options()["sizeMode"].clone(), t.options()["sizeVariation"].clone()), (json!("stylusWheel"), json!(8.0)));
    // Before a press the outline is the set tip, 20 by 10 pt.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 100.0, 50.0));
    near(tip(&t), (90.0, 45.0, 110.0, 55.0));
    // The wheel at the far end of its travel gives 28 by 14 pt, and half way 20 by 10.
    let wheel = |w: Option<f32>| Some(PenPose { tilt: None, rotation: None, wheel: w });
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(1.0)), ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(1.0)), ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (186.0, 43.0, 214.0, 57.0));
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(0.5)), ..PointerEvent::new(PointerKind::Drag, 300.0, 50.0) });
    near(tip(&t), (290.0, 45.0, 310.0, 55.0));
    // The wheel turned with the pen held in place: the tip there and the release follow it.
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(0.0)), ..PointerEvent::new(PointerKind::Drag, 300.0, 50.0) });
    near(tip(&t), (294.0, 47.0, 306.0, 53.0));
    let acts = t.pointer(&cx, &PointerEvent { pen: wheel(Some(0.0)), ..PointerEvent::new(PointerKind::Up, 300.0, 50.0) });
    let Some(Action::Exec(c, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!((c.as_str(), &v["sizeMode"], &v["sizeVariation"]), ("path.blob", &json!("stylusWheel"), &json!(8.0)));
    assert_eq!(
        v["points"],
        json!([[100.0, 50.0, null, null, null, null, 1.0], [200.0, 50.0, null, null, null, null, 1.0], [300.0, 50.0, null, null, null, null, 0.0]])
    );
    // A pen without a wheel keeps the set tip.
    t.pointer(&cx, &PointerEvent { pen: wheel(None), ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: wheel(None), ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (190.0, 45.0, 210.0, 55.0));
    t.pointer(&cx, &PointerEvent { pen: wheel(None), ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    // A 0% round tip stays as flat as set while the wheel widens it.
    t.set_option("roundness", &json!(0));
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(1.0)), ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(1.0)), ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    let flat = tip(&t);
    assert!((flat.width() - 28.0).abs() < 0.01 && flat.height() < 0.1, "{flat:?}");
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(1.0)), ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    // Size set from Fixed to Stylus Wheel or Pressure during a drag: the release reads no wheel or
    // pressure for the points before it, so the tip keeps the Size, as the release paints.
    t.set_option("roundness", &json!(50));
    for (mode, pressure) in [("stylusWheel", 1.0), ("pressure", 0.25)] {
        t.set_option("sizeMode", &json!("fixed"));
        let ev = |kind, x| PointerEvent { pen: wheel(Some(1.0)), pressure, ..PointerEvent::new(kind, x, 50.0) };
        t.pointer(&cx, &ev(PointerKind::Down, 100.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 200.0));
        t.set_option("sizeMode", &json!(mode));
        t.pointer(&cx, &ev(PointerKind::Drag, 300.0));
        near(tip(&t), (290.0, 45.0, 310.0, 55.0));
        let acts = t.pointer(&cx, &ev(PointerKind::Up, 300.0));
        let Some(Action::Exec(_, v)) = acts.first() else { panic!("{acts:?}") };
        assert_eq!(v["points"], json!([[100.0, 50.0], [200.0, 50.0], [300.0, 50.0]]), "{mode}");
    }
}

/// An Eraser value on Stylus Wheel follows the wheel the pen recorded, in the tip outline while it
/// erases and in the points the release sends; a pen that gives no wheel reads half way, the value
/// itself.
#[test]
fn the_eraser_tip_follows_the_stylus_wheel() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let tip = |t: &GestureTool| tip_bounds(t, &cx).unwrap_or_else(|| panic!("no tip"));
    let near = |b: craft_geom::Rect, want: (f64, f64, f64, f64)| {
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let mut t = GestureTool::new("eraser");
    for (k, v) in [("size", json!(20)), ("roundness", json!(25)), ("angleMode", json!("stylusWheel")), ("angleVariation", json!(90))] {
        t.set_option(k, &v);
    }
    assert_eq!(t.options()["angleMode"], json!("stylusWheel"));
    // The wheel at the far end of its travel turns the 20 by 5 pt tip upright.
    let wheel = |w: Option<f32>| Some(PenPose { tilt: None, rotation: None, wheel: w });
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(1.0)), ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: wheel(Some(1.0)), ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (197.5, 40.0, 202.5, 60.0));
    let acts = t.pointer(&cx, &PointerEvent { pen: wheel(Some(1.0)), ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    let Some(Action::Exec(c, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!((c.as_str(), &v["angleMode"]), ("path.eraseRegion", &json!("stylusWheel")));
    assert_eq!(v["points"], json!([[100.0, 50.0, null, null, null, null, 1.0], [200.0, 50.0, null, null, null, null, 1.0]]));
    // A pen without a wheel keeps the tip lying level.
    t.pointer(&cx, &PointerEvent { pen: wheel(None), ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: wheel(None), ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (190.0, 47.5, 210.0, 52.5));
    t.pointer(&cx, &PointerEvent { pen: wheel(None), ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
}

/// The Eraser's tip outline follows a pen turned in place, which adds no stroke point, and the
/// release erases with that reading; and its size passes 1296 pt as `path.eraseRegion` sweeps it.
#[test]
fn standing_the_pen_upright_restores_the_carried_bearing_of_previous_samples() {
    for id in ["eraser", "blobBrush"] {
        let mut tool = GestureTool::new(id);
        if id == "eraser" {
            tool.set_option("angleMode", &json!("bearing"));
            tool.set_option("angleVariation", &json!(90.0));
        } else {
            tool.set_option("sizeMode", &json!("stylusWheel"));
            tool.set_option("sizeVariation", &json!(10.0));
        }
        let event = |x, tilt| PointerEvent {
            pen: Some(PenPose { tilt: Some(tilt), rotation: None, wheel: None }),
            ..PointerEvent::new(PointerKind::Drag, x, 50.0)
        };
        tool.push(Point::new(0.0, 50.0), &event(0.0, [45.0, 0.0]));
        let first = tool.bearing;
        assert!(first.is_some());
        for i in 1..256 {
            let x = f64::from(i);
            tool.push(Point::new(x, 50.0), &event(x, [0.0, 0.0]));
        }
        tool.push(Point::new(256.0, 50.0), &event(256.0, [0.0, 45.0]));
        assert_ne!(tool.bearing, first);
        tool.refresh_last_pose(&event(256.0, [0.0, 0.0]));
        assert_eq!(tool.bearing, first);
        assert_eq!(tool.bearings.last().copied(), Some(first));
        assert_eq!(tool.first_bearing, first);
    }
}

#[test]
fn the_eraser_tip_turns_in_place_and_passes_a_nib_size() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let tip = |t: &GestureTool| tip_bounds(t, &cx).unwrap_or_else(|| panic!("no tip"));
    let near = |b: craft_geom::Rect, want: (f64, f64, f64, f64)| {
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let mut t = GestureTool::new("eraser");
    for (k, v) in [("size", json!(20)), ("roundness", json!(25)), ("angleMode", json!("rotation")), ("angleVariation", json!(90))] {
        t.set_option(k, &v);
    }
    let level = Some(PenPose { tilt: None, rotation: Some(0.0), wheel: None });
    let turned = Some(PenPose { tilt: None, rotation: Some(180.0), wheel: None });
    t.pointer(&cx, &PointerEvent { pen: level, pressure: 0.5, ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: level, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (190.0, 47.5, 210.0, 52.5));
    // The barrel turns half way round with the pointer still: the tip stands upright.
    t.pointer(&cx, &PointerEvent { pen: turned, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (197.5, 40.0, 202.5, 60.0));
    let acts = t.pointer(&cx, &PointerEvent { pen: turned, pressure: 0.5, ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    let Some(Action::Exec(_, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!(v["points"], json!([[100.0, 50.0, 0.5, null, null, 0.0], [200.0, 50.0, 0.5, null, null, 180.0]]));
    // A release at the last point erases with the pose the pen has as it lifts.
    t.pointer(&cx, &PointerEvent { pen: level, pressure: 0.5, ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: level, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    let acts = t.pointer(&cx, &PointerEvent { pen: turned, pressure: 0.5, ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    let Some(Action::Exec(_, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!(v["points"], json!([[100.0, 50.0, 0.5, null, null, 0.0], [200.0, 50.0, 0.5, null, null, 180.0]]));
    // A release there that reads no pose keeps the last one.
    t.pointer(&cx, &PointerEvent { pen: level, pressure: 0.5, ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: turned, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    let acts = t.pointer(&cx, &PointerEvent { pressure: 0.5, ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    let Some(Action::Exec(_, v)) = acts.first() else { panic!("{acts:?}") };
    assert_eq!(v["points"], json!([[100.0, 50.0, 0.5, null, null, 0.0], [200.0, 50.0, 0.5, null, null, 180.0]]));
    // With Angle on Bearing, a pen that leaned only at the last point and stands up there again
    // leaves no bearing: the tip lies level, as set.
    t.set_option("angleMode", &json!("bearing"));
    let upright = Some(PenPose { tilt: Some([0.0, 0.0]), rotation: None, wheel: None });
    let leaning = Some(PenPose { tilt: Some([0.0, 45.0]), rotation: None, wheel: None });
    t.pointer(&cx, &PointerEvent { pen: upright, pressure: 0.5, ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: leaning, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    assert!(tip(&t).height() > 6.0, "{:?}", tip(&t));
    t.pointer(&cx, &PointerEvent { pen: upright, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (190.0, 47.5, 210.0, 52.5));
    t.pointer(&cx, &PointerEvent { pen: upright, pressure: 0.5, ..PointerEvent::new(PointerKind::Up, 200.0, 50.0) });
    // Size 1000 with a Variation of 1000 on Tilt, the pen upright: a tip 2000 pt across.
    let mut t = GestureTool::new("eraser");
    for (k, v) in [("size", json!(1000)), ("sizeMode", json!("tilt")), ("sizeVariation", json!(1000))] {
        t.set_option(k, &v);
    }
    let upright = Some(PenPose { tilt: Some([0.0, 0.0]), rotation: None, wheel: None });
    t.pointer(&cx, &PointerEvent { pen: upright, pressure: 0.5, ..PointerEvent::new(PointerKind::Down, 100.0, 50.0) });
    t.pointer(&cx, &PointerEvent { pen: upright, pressure: 0.5, ..PointerEvent::new(PointerKind::Drag, 200.0, 50.0) });
    near(tip(&t), (-800.0, -950.0, 1200.0, 1050.0));
}

/// The outline of the area an Eraser drag covers takes, at each step, the tip the pen gives there
/// on the modes that follow it, as the release erases: turned, made rounder or larger, turned
/// again when the pen turns in place, and turned anew when a Variation changes. A round tip whose Size follows the pen shows each step as
/// wide as that tip, and a mouse, which reads no tilt or rotation, keeps the set tip.
#[test]
fn the_eraser_drag_area_follows_its_variation_modes() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let bounds = |t: &GestureTool| {
        let o = t.overlays(&cx);
        o.iter()
            .filter_map(|o| match o {
                Overlay::Path { path, .. } => Some(craft_geom::Shape::bounding_box(path)),
                Overlay::SharedPath { path, .. } => Some(craft_geom::Shape::bounding_box(&**path)),
                _ => None,
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or_else(|| panic!("{o:?}"))
    };
    let near = |b: craft_geom::Rect, want: (f64, f64, f64, f64)| {
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let set = |t: &mut GestureTool, options: &[(&str, Value)]| {
        for (k, v) in options {
            t.set_option(k, v);
        }
    };
    let upright = Some(PenPose { tilt: Some([0.0, 0.0]), rotation: None, wheel: None });
    let turned = Some(PenPose { tilt: None, rotation: Some(180.0), wheel: None });
    let level = Some(PenPose { tilt: None, rotation: Some(0.0), wheel: None });
    let press = |t: &mut GestureTool, pen: Option<PenPose>, kind: PointerKind, x: f64| {
        t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(kind, x, 150.0) });
    };

    // A tip 20 by 5 pt lying level, its angle on the barrel's rotation by up to 90°.
    let mut t = GestureTool::new("eraser");
    set(&mut t, &[("size", json!(20)), ("roundness", json!(25)), ("angleMode", json!("rotation")), ("angleVariation", json!(90))]);
    // With the barrel turned half way round all along, the tip stands upright: along the
    // horizontal drag from x 50 to x 150 the area reaches 2.5 pt either side and 10 pt above and
    // below.
    press(&mut t, turned, PointerKind::Down, 50.0);
    press(&mut t, turned, PointerKind::Drag, 150.0);
    near(bounds(&t), (47.5, 140.0, 152.5, 160.0));
    // The barrel turns back with the pointer still: the step takes the tip halfway between the
    // two, turned 45°, which reaches √(10² + 2.5²) / √2 pt from the drag every way.
    press(&mut t, level, PointerKind::Drag, 150.0);
    let r = (100.0f64 + 6.25).sqrt() / 2f64.sqrt();
    near(bounds(&t), (50.0 - r, 150.0 - r, 150.0 + r, 150.0 + r));
    press(&mut t, level, PointerKind::Up, 150.0);
    // A Variation changed during the drag gives the outline the new tip: with 45° the turned
    // barrel turns the tip 45°.
    press(&mut t, turned, PointerKind::Down, 50.0);
    press(&mut t, turned, PointerKind::Drag, 150.0);
    near(bounds(&t), (47.5, 140.0, 152.5, 160.0));
    t.set_option("angleVariation", &json!(45));
    near(bounds(&t), (50.0 - r, 150.0 - r, 150.0 + r, 150.0 + r));
    press(&mut t, turned, PointerKind::Up, 150.0);
    t.set_option("angleVariation", &json!(90));
    // A mouse drag keeps the set tip, lying level.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 150.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    near(bounds(&t), (40.0, 147.5, 160.0, 152.5));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 150.0));

    // A round tip whose Roundness follows the tilt by up to 75%, the angle 90°: with the pen
    // lying flat the tip is 25% round and stands upright.
    let mut t = GestureTool::new("eraser");
    set(&mut t, &[("size", json!(20)), ("angle", json!(90)), ("roundnessMode", json!("tilt")), ("roundnessVariation", json!(75))]);
    let flat = Some(PenPose { tilt: Some([90.0, 0.0]), rotation: None, wheel: None });
    press(&mut t, flat, PointerKind::Down, 50.0);
    press(&mut t, flat, PointerKind::Drag, 150.0);
    near(bounds(&t), (47.5, 140.0, 152.5, 160.0));
    press(&mut t, flat, PointerKind::Up, 150.0);

    // Size on Tilt by up to 8 pt, the pen upright: a tip 28 pt long, 7 pt wide standing upright,
    // and a round one 28 pt across.
    for (roundness, want) in [(25.0, (46.5, 136.0, 153.5, 164.0)), (100.0, (36.0, 136.0, 164.0, 164.0))] {
        let mut t = GestureTool::new("eraser");
        set(
            &mut t,
            &[("size", json!(20)), ("angle", json!(90)), ("roundness", json!(roundness)), ("sizeMode", json!("tilt")), ("sizeVariation", json!(8))],
        );
        press(&mut t, upright, PointerKind::Down, 50.0);
        press(&mut t, upright, PointerKind::Drag, 150.0);
        if roundness < 100.0 {
            near(bounds(&t), want);
        } else {
            let o = t.overlays(&cx);
            assert!(matches!(&o[..], [Overlay::Band { width, .. }] if *width == 28.0), "{o:?}");
        }
        press(&mut t, upright, PointerKind::Up, 150.0);
    }
}

/// The outline of an Eraser drag shows the tips the release erases with: once the pen presses less
/// than fully, the steps already outlined take the tip of the pressure at their points, and a mode
/// set to Tilt during the drag, whose tilts the release does not read, leaves the tip as set.
#[test]
fn the_eraser_drag_area_matches_the_release_when_pressure_or_a_mode_starts_during_the_drag() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let bounds = |t: &GestureTool| {
        drain_area(t, &cx);
        let o = t.overlays(&cx);
        o.iter()
            .filter_map(|o| match o {
                Overlay::Path { path, .. } => Some(craft_geom::Shape::bounding_box(path)),
                Overlay::SharedPath { path, .. } => Some(craft_geom::Shape::bounding_box(&**path)),
                _ => None,
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or_else(|| panic!("{o:?}"))
    };
    let near = |b: craft_geom::Rect, want: (f64, f64, f64, f64)| {
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let upright = Some(PenPose { tilt: Some([0.0, 0.0]), rotation: None, wheel: None });
    let leaning = Some(PenPose { tilt: Some([45.0, 0.0]), rotation: None, wheel: None });
    let press = |t: &mut GestureTool, pen: Option<PenPose>, pressure: f32, kind: PointerKind, x: f64| {
        t.pointer(&cx, &PointerEvent { pen, pressure, ..PointerEvent::new(kind, x, 150.0) });
    };

    // A tip 20 by 5 pt lying level, its angle on Pressure by up to 90° and its Roundness on Tilt
    // by up to 75%, so that each step has its own tip from the press on. The pen leans 45°, which
    // keeps the Roundness at 25%.
    let mut t = GestureTool::new("eraser");
    for (k, v) in [
        ("size", json!(20)),
        ("roundness", json!(25)),
        ("angleMode", json!("pressure")),
        ("angleVariation", json!(90)),
        ("roundnessMode", json!("tilt")),
        ("roundnessVariation", json!(75)),
    ] {
        t.set_option(k, &v);
    }
    // Pressed fully, the drag reads as a stroke without pressure: the tip lies level.
    press(&mut t, leaning, 1.0, PointerKind::Down, 50.0);
    press(&mut t, leaning, 1.0, PointerKind::Drag, 100.0);
    press(&mut t, leaning, 1.0, PointerKind::Drag, 150.0);
    near(bounds(&t), (40.0, 147.5, 160.0, 152.5));
    // The pen lifts to no pressure: the release reads full pressure at the first three points, the
    // tip turned 90°, and none at the last, turned -90°. The first two steps stand upright, and
    // the last, halfway between full pressure and none, lies level.
    press(&mut t, leaning, 0.0, PointerKind::Drag, 200.0);
    near(bounds(&t), (47.5, 140.0, 210.0, 160.0));
    press(&mut t, leaning, 0.0, PointerKind::Up, 200.0);

    // The same tip with its angle on Pressure by up to 90°, pressed halfway all along, and
    // Roundness on Tilt by up to 75% set after the first two points: the release reads no tilt,
    // so the tip stays 20 by 5 pt lying level, though the pen stands upright, which would make it
    // round.
    let mut t = GestureTool::new("eraser");
    for (k, v) in [("size", json!(20)), ("roundness", json!(25)), ("angleMode", json!("pressure")), ("angleVariation", json!(90))] {
        t.set_option(k, &v);
    }
    press(&mut t, None, 0.5, PointerKind::Down, 50.0);
    press(&mut t, None, 0.5, PointerKind::Drag, 100.0);
    t.set_option("roundnessMode", &json!("tilt"));
    t.set_option("roundnessVariation", &json!(75));
    press(&mut t, upright, 0.5, PointerKind::Drag, 150.0);
    near(bounds(&t), (40.0, 147.5, 160.0, 152.5));
    let released = t.stroke_json();
    // One entry per press so far (the press and two drags), each of three numbers.
    assert!(released.as_array().is_some_and(|a| a.len() == 3 && a.iter().all(|p| p.as_array().is_some_and(|p| p.len() == 3))), "{released}");
    press(&mut t, upright, 0.5, PointerKind::Up, 150.0);
}

/// The release gives the points of an Eraser drag before the pen first leans the bearing of that
/// first lean, so the outline of a drag that starts upright and then leans is the outline of the
/// same drag leaning that way from the press, the steps already outlined included.
#[test]
fn the_eraser_drag_area_gives_the_first_lean_to_the_points_before_it() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let bounds = |t: &GestureTool| {
        drain_area(t, &cx);
        let o = t.overlays(&cx);
        o.iter()
            .filter_map(|o| match o {
                Overlay::Path { path, .. } => Some(craft_geom::Shape::bounding_box(path)),
                Overlay::SharedPath { path, .. } => Some(craft_geom::Shape::bounding_box(&**path)),
                _ => None,
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or_else(|| panic!("{o:?}"))
    };
    // A tip 20 by 5 pt lying level, its angle on Bearing by up to 90° and its Roundness on
    // Rotation by up to 50%, so that each step has its own tip from the press on. The barrel stays
    // turned 30° all along. `in_place` is a tilt given last, by a drag within a pixel of the last
    // point.
    let drag = |poses: [[f32; 2]; 5], in_place: Option<[f32; 2]>| {
        let mut t = GestureTool::new("eraser");
        for (k, v) in [
            ("size", json!(20)),
            ("roundness", json!(25)),
            ("angleMode", json!("bearing")),
            ("angleVariation", json!(90)),
            ("roundnessMode", json!("rotation")),
            ("roundnessVariation", json!(50)),
        ] {
            t.set_option(k, &v);
        }
        let mut shown = vec![];
        for (i, (tilt, x)) in poses.into_iter().zip([50.0, 100.0, 150.0, 200.0, 250.0]).enumerate() {
            let kind = if i == 0 { PointerKind::Down } else { PointerKind::Drag };
            let pen = Some(PenPose { tilt: Some(tilt), rotation: Some(30.0), wheel: None });
            t.pointer(&cx, &PointerEvent { pen, pressure: 1.0, ..PointerEvent::new(kind, x, 150.0) });
            if i > 0 {
                shown.push(bounds(&t));
            }
        }
        if let Some(tilt) = in_place {
            let pen = Some(PenPose { tilt: Some(tilt), rotation: Some(30.0), wheel: None });
            t.pointer(&cx, &PointerEvent { pen, pressure: 1.0, ..PointerEvent::new(PointerKind::Drag, 250.2, 150.0) });
            shown.push(bounds(&t));
        }
        shown.last().copied().unwrap_or_else(|| panic!("no outline"))
    };
    let same = |b: (craft_geom::Rect, craft_geom::Rect)| {
        assert!([b.0.x0 - b.1.x0, b.0.y0 - b.1.y0, b.0.x1 - b.1.x1, b.0.y1 - b.1.y1].iter().all(|e| e.abs() < 0.01), "{b:?}");
    };
    let leaning = drag([[0.0, 45.0]; 5], None);
    // Upright for four points, outlined as they come, then leaning toward the bottom of the page.
    same((drag([[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [0.0, 45.0]], None), leaning));
    // Upright for all five, then leaning that way in place at the last.
    same((drag([[0.0, 0.0]; 5], Some([0.0, 45.0])), drag([[0.0, 45.0]; 5], Some([0.0, 45.0]))));
}

/// Each step of an Eraser drag's outline takes the tip the release erases with halfway along it:
/// with the angle on Pressure by up to 90°, a step from no pressure (the tip turned -90°) to full
/// pressure (turned 90°) shows the tip lying level, as the release turns it through level there,
/// though the tips at its ends are the same upright tip.
#[test]
fn the_eraser_drag_area_takes_the_tip_halfway_along_each_step() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("eraser");
    for (k, v) in [("size", json!(20)), ("roundness", json!(25)), ("angleMode", json!("pressure")), ("angleVariation", json!(90))] {
        t.set_option(k, &v);
    }
    t.pointer(&cx, &PointerEvent { pressure: 0.0, ..PointerEvent::new(PointerKind::Down, 50.0, 150.0) });
    t.pointer(&cx, &PointerEvent { pressure: 1.0, ..PointerEvent::new(PointerKind::Drag, 150.0, 150.0) });
    drain_area(&t, &cx);
    let o = t.overlays(&cx);
    let b = o
        .iter()
        .filter_map(|o| match o {
            Overlay::Path { path, .. } => Some(craft_geom::Shape::bounding_box(path)),
            Overlay::SharedPath { path, .. } => Some(craft_geom::Shape::bounding_box(&**path)),
            _ => None,
        })
        .reduce(|a, b| a.union(b))
        .unwrap_or_else(|| panic!("{o:?}"));
    // The level tip 20 by 5 pt swept from x 50 to 150.
    let want = (40.0, 147.5, 160.0, 152.5);
    assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?}");
    t.pointer(&cx, &PointerEvent { pressure: 1.0, ..PointerEvent::new(PointerKind::Up, 150.0, 150.0) });
}

/// A step of a round Eraser drag whose Size follows the pen shows as wide as the tip halfway along
/// it, as the release erases: with Size 10 pt on Pressure by up to 20 pt, a step from no pressure
/// (the tip at its 0.1 pt least) to full pressure (30 pt) shows 10 pt wide, not the 15.05 pt
/// halfway between the tips at its ends.
#[test]
fn a_round_eraser_drag_step_is_as_wide_as_the_tip_halfway_along_it() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("eraser");
    for (k, v) in [("size", json!(10)), ("sizeMode", json!("pressure")), ("sizeVariation", json!(20))] {
        t.set_option(k, &v);
    }
    t.pointer(&cx, &PointerEvent { pressure: 0.0, ..PointerEvent::new(PointerKind::Down, 50.0, 150.0) });
    t.pointer(&cx, &PointerEvent { pressure: 1.0, ..PointerEvent::new(PointerKind::Drag, 150.0, 150.0) });
    let o = t.overlays(&cx);
    assert!(matches!(&o[..], [Overlay::Band { width, .. }] if (*width - 10.0).abs() < 1e-4), "{o:?}");
    t.pointer(&cx, &PointerEvent { pressure: 1.0, ..PointerEvent::new(PointerKind::Up, 150.0, 150.0) });
}

/// A pen tilted in place at the last point of an Eraser drag gives the last step the new tip halfway
/// along it, even where the tip at that point stays the same: with Size 10 pt on Tilt by up to 20 pt,
/// the tip at a pen leaning 80° and at one leaning 85° is the 0.1 pt least, while halfway along a
/// step from an upright pen it goes from 12.22 pt to 11.11 pt.
#[test]
fn the_eraser_drag_area_takes_the_new_tip_halfway_along_a_step_whose_end_tip_stays() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let bounds = |t: &GestureTool| {
        drain_area(t, &cx);
        let o = t.overlays(&cx);
        o.iter()
            .filter_map(|o| match o {
                Overlay::Path { path, .. } => Some(craft_geom::Shape::bounding_box(path)),
                Overlay::SharedPath { path, .. } => Some(craft_geom::Shape::bounding_box(&**path)),
                _ => None,
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or_else(|| panic!("{o:?}"))
    };
    // The tip lying level, 4 times as long as it is wide: a step from x 50 to x 150 with a tip
    // `size` long reaches `size` / 2 before and after it and `size` / 8 above and below.
    let near = |b: craft_geom::Rect, size: f64| {
        let want = (50.0 - size / 2.0, 150.0 - size / 8.0, 150.0 + size / 2.0, 150.0 + size / 8.0);
        assert!([b.x0 - want.0, b.y0 - want.1, b.x1 - want.2, b.y1 - want.3].iter().all(|e| e.abs() < 0.01), "{b:?} vs {want:?}");
    };
    let mut t = GestureTool::new("eraser");
    for (k, v) in [("size", json!(10)), ("roundness", json!(25)), ("sizeMode", json!("tilt")), ("sizeVariation", json!(20))] {
        t.set_option(k, &v);
    }
    let press = |t: &mut GestureTool, lean: f32, kind: PointerKind, x: f64| {
        let pen = Some(PenPose { tilt: Some([lean, 0.0]), rotation: None, wheel: None });
        t.pointer(&cx, &PointerEvent { pen, pressure: 1.0, ..PointerEvent::new(kind, x, 150.0) });
    };
    press(&mut t, 0.0, PointerKind::Down, 50.0);
    press(&mut t, 80.0, PointerKind::Drag, 150.0);
    // Tilt reads 1 upright and 1/9 at 80°, 5/9 halfway: 10 + 20 × (2 × 5/9 − 1) pt.
    near(bounds(&t), 10.0 + 20.0 / 9.0);
    // At 85° Tilt reads 1/18, 19/36 halfway.
    press(&mut t, 85.0, PointerKind::Drag, 150.0);
    near(bounds(&t), 10.0 + 20.0 / 18.0);
    press(&mut t, 85.0, PointerKind::Up, 150.0);
}

/// Within one step of a Blob Brush drag the outline goes from the tip at the step's start to the tip
/// at its end, as `path.blob` paints it, with no line inside the area. A barrel that passes 180°
/// turns the tip from one end of its range to the other there.
#[test]
fn the_blob_brush_drag_area_follows_the_tip_along_a_step() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let step = |t: &mut GestureTool, from: PenPose, to: PenPose| {
        t.pointer(&cx, &PointerEvent { pen: Some(from), ..PointerEvent::new(PointerKind::Down, 100.0, 150.0) });
        t.pointer(&cx, &PointerEvent { pen: Some(to), ..PointerEvent::new(PointerKind::Drag, 200.0, 150.0) });
    };
    let shown = |t: &GestureTool| {
        drain_area(t, &cx);
        shown_points(&t.overlays(&cx))
    };
    let options = |t: &mut GestureTool, values: &[(&str, Value)]| {
        for (k, v) in values {
            t.set_option(k, v);
        }
    };
    // 20 pt long, and flat with the wheel at 0 to round with it at 1.
    let mut t = GestureTool::new("blobBrush");
    options(&mut t, &[("size", json!(20)), ("roundness", json!(50)), ("roundnessMode", json!("stylusWheel")), ("roundnessVariation", json!(50))]);
    let wheel = |w: f32| PenPose { tilt: None, rotation: None, wheel: Some(w) };
    step(&mut t, wheel(0.0), wheel(1.0));
    let gap = |lines: &[(Point, Point)], x: f64, y: f64| lines.iter().map(|l| distance_to_line(Point::new(x, y), *l)).fold(f64::INFINITY, f64::min);
    let lines = shown(&t);
    // The tip is x / 10 pt high `x` pt along, and the hull of the tips at the two ends, whose edge
    // goes straight from the flat tip's left end to the round tip, is (x + 10) / 11 pt there. The
    // nearest line to the drag is between the two all along, so nothing shows inside.
    assert!(gap(&lines, 90.0, 150.0) < 0.05 && gap(&lines, 210.0, 150.0) < 0.05, "the ends of the area");
    for x in [10.0, 25.0, 50.0, 75.0, 95.0] {
        let away = gap(&lines, 100.0 + x, 150.0);
        assert!((x / 10.0 - 0.05..(x + 10.0) / 11.0 + 0.05).contains(&away), "{x} pt along, the nearest line is {away} from the drag");
    }
    // The wheel turned back with the pen held in place at the end: the step is flat all along.
    t.pointer(&cx, &PointerEvent { pen: Some(wheel(0.0)), ..PointerEvent::new(PointerKind::Drag, 200.0, 150.0) });
    let flat = shown(&t);
    assert!(!flat.is_empty() && flat.iter().all(|(a, _)| (a.y - 150.0).abs() < 0.05), "{flat:?}");
    t.pointer(&cx, &PointerEvent { pen: Some(wheel(0.0)), ..PointerEvent::new(PointerKind::Up, 200.0, 150.0) });
    // The barrel passing 180° turns a tip 20 by 2 pt from 42.5° through 45° to −45° and −42.5°.
    options(&mut t, &[("roundness", json!(10)), ("roundnessMode", json!("fixed")), ("angleMode", json!("rotation")), ("angleVariation", json!(45))]);
    let barrel = |degrees: f32| PenPose { tilt: None, rotation: Some(degrees), wheel: None };
    step(&mut t, barrel(-170.0), barrel(170.0));
    let lines = shown(&t);
    let (across, up) = (10.0 * 42.5f64.to_radians().cos(), 10.0 * 42.5f64.to_radians().sin());
    assert!(gap(&lines, 100.0 - across, 150.0 + up) < 0.1 && gap(&lines, 100.0 - across, 150.0 - up) > 3.0, "the tip at the start");
    assert!(gap(&lines, 200.0 + across, 150.0 + up) < 0.1 && gap(&lines, 200.0 + across, 150.0 - up) > 3.0, "the tip at the end");
    t.pointer(&cx, &PointerEvent { pen: Some(barrel(170.0)), ..PointerEvent::new(PointerKind::Up, 200.0, 150.0) });
    // At 180° the tip is turned 45°. A barrel that passes 180° there, at the start or the end of the
    // step, shows that tip and the one turned -45° crossed, with nothing between their arms.
    let arm = 10.0 * 45f64.to_radians().cos();
    // The release sends 180.001° as 180°.
    for (from, to, x) in [(180.0, 170.0, 100.0 - arm), (170.0, 180.0, 200.0 + arm), (179.98, 180.001, 200.0 + arm)] {
        step(&mut t, barrel(from), barrel(to));
        let lines = shown(&t);
        for y in [150.0 - arm, 150.0 + arm] {
            assert!(gap(&lines, x, y) < 0.15, "{from}° to {to}°: an arm ends at {x}, {y}");
        }
        assert!(gap(&lines, x, 150.0) > 3.0, "{from}° to {to}°: nothing joins the two arms at {x}");
        t.pointer(&cx, &PointerEvent { pen: Some(barrel(to)), ..PointerEvent::new(PointerKind::Up, 200.0, 150.0) });
    }
    // A pen that leans straight left all along has a bearing of 180°: the tip stays turned 45°.
    options(&mut t, &[("angleMode", json!("bearing"))]);
    let left = PenPose { tilt: Some([-30.0, 0.0]), rotation: None, wheel: None };
    step(&mut t, left, left);
    let lines = shown(&t);
    assert!(gap(&lines, 200.0 + arm, 150.0 - arm) < 0.15 && gap(&lines, 200.0 + arm, 150.0 + arm) > 3.0, "one steady tip");
    t.pointer(&cx, &PointerEvent { pen: Some(left), ..PointerEvent::new(PointerKind::Up, 200.0, 150.0) });
    options(&mut t, &[("angleMode", json!("rotation"))]);
    // A flat tip turned from 60° through upright to 120° covers all the area between its ends, more
    // than 8 pt to either side, and no line shows inside.
    options(&mut t, &[("angle", json!(90)), ("roundness", json!(0)), ("angleVariation", json!(90))]);
    step(&mut t, barrel(60.0), barrel(-60.0));
    let lines = shown(&t);
    for x in [115.0, 130.0, 137.5, 150.0, 162.5, 170.0, 185.0] {
        for y in [143.0, 146.0, 150.0, 154.0, 157.0] {
            assert!(gap(&lines, x, y) > 1.0, "a line inside the area at {x}, {y}");
        }
        assert!(gap(&lines, x, 140.6) < 1.0 && gap(&lines, x, 159.4) < 1.0, "the edge at {x}");
    }
    t.pointer(&cx, &PointerEvent { pen: Some(barrel(-60.0)), ..PointerEvent::new(PointerKind::Up, 200.0, 150.0) });
    // Roundness and Size both from 0 to 100 with the wheel: the tip's height goes up slowly at first,
    // and halfway along the outline stays well inside the hull of the tips at the ends of the step,
    // whose edge is 25 pt from the drag there.
    options(
        &mut t,
        &[
            ("angle", json!(0)),
            ("angleMode", json!("fixed")),
            ("roundness", json!(50)),
            ("roundnessMode", json!("stylusWheel")),
            ("roundnessVariation", json!(50)),
            ("size", json!(50)),
            ("sizeMode", json!("stylusWheel")),
            ("sizeVariation", json!(50)),
        ],
    );
    step(&mut t, wheel(0.0), wheel(1.0));
    let away = gap(&shown(&t), 150.0, 150.0);
    assert!((15.0..20.0).contains(&away), "halfway along, the nearest line is {away} from the drag");
    t.pointer(&cx, &PointerEvent { pen: Some(wheel(1.0)), ..PointerEvent::new(PointerKind::Up, 200.0, 150.0) });
}

/// A thin stretch of a Blob Brush drag that another stretch crosses loses only what lies inside the
/// other one, also where the pen could give a much wider tip.
#[test]
fn the_blob_brush_drag_area_keeps_the_edges_of_a_thin_crossed_step() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("blobBrush");
    for (k, v) in [("size", json!(100)), ("sizeMode", json!("pressure")), ("sizeVariation", json!(100))] {
        t.set_option(k, &v);
    }
    // 2 pt wide at the first point and 0.2 pt wider at each next one: across by 11 pt steps, then
    // back and down through the middle of the third step.
    let path = [(100.0, 150.0), (111.0, 150.0), (122.0, 150.0), (133.0, 150.0), (144.0, 150.0), (144.0, 130.0), (127.5, 130.0), (127.5, 170.0)];
    for (i, (x, y)) in path.into_iter().enumerate() {
        let kind = if i == 0 { PointerKind::Down } else { PointerKind::Drag };
        t.pointer(&cx, &PointerEvent { pressure: 0.01 + 0.001 * i as f32, ..PointerEvent::new(kind, x, y) });
    }
    drain_area(&t, &cx);
    let lines = shown_points(&t.overlays(&cx));
    let gap = |x: f64, y: f64| lines.iter().map(|l| distance_to_line(Point::new(x, y), *l)).fold(f64::INFINITY, f64::min);
    for x in [123.0, 125.0, 130.0, 132.0] {
        let half = 1.0 + 0.1 * (x - 100.0) / 11.0;
        assert!(gap(x, 150.0 - half) < 0.1 && gap(x, 150.0 + half) < 0.1, "both edges of the crossed step at {x}");
    }
    assert!(gap(127.5, 150.0) > 0.9, "nothing inside where they cross");
}

/// A short straight edge between two wide, flat Blob Brush tips loses only the stretch that lies
/// inside a thin step that crosses its middle.
#[test]
fn the_blob_brush_drag_area_keeps_a_short_straight_edge_a_thin_step_crosses() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("blobBrush");
    for (k, v) in [
        ("size", json!(500)),
        ("sizeMode", json!("pressure")),
        ("sizeVariation", json!(500)),
        ("angle", json!(90)),
        ("angleMode", json!("pressure")),
        ("angleVariation", json!(1)),
        ("roundness", json!(1)),
    ] {
        t.set_option(k, &v);
    }
    // An upright tip 500 pt tall and 5 pt wide goes 20 pt to the right. The pen then goes round
    // barely pressed, and down across the middle of the first step's upper edge, 1 pt wide at most.
    let path = [
        (1000.0, 1500.0, 0.5),
        (1020.0, 1500.0, 0.501),
        (3000.0, 3500.0, 0.001),
        (3000.0, 1000.0, 0.001),
        (1010.0, 1000.0, 0.001),
        (1010.0, 1400.0, 0.001),
    ];
    for (i, (x, y, pressure)) in path.into_iter().enumerate() {
        let kind = if i == 0 { PointerKind::Down } else { PointerKind::Drag };
        t.pointer(&cx, &PointerEvent { pressure, ..PointerEvent::new(kind, x, y) });
    }
    drain_area(&t, &cx);
    let lines = shown_points(&t.overlays(&cx));
    for x in [1004.0, 1007.0, 1013.0, 1016.0] {
        let gap = lines.iter().map(|l| distance_to_line(Point::new(x, 1250.0), *l)).fold(f64::INFINITY, f64::min);
        assert!(gap < 0.5, "the upper edge at {x} is {gap} from the outline shown");
    }
}

/// A flat Blob Brush tip whose angle, roundness or size follows the pen shows 0.01 pt thick or more, as
/// `path.blob` paints it, at the pointer and along the drag. One with only its size on Pressure is
/// painted thinner, and shows so.
#[test]
fn a_flat_blob_brush_tip_shows_as_thick_as_it_is_painted() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let pen = Some(PenPose { tilt: Some([0.0, 0.0]), rotation: Some(0.0), wheel: Some(0.0) });
    for (mode_key, mode, variation_key, thick) in [
        ("roundnessMode", "stylusWheel", "roundnessVariation", 0.01),
        ("angleMode", "rotation", "angleVariation", 0.01),
        // The pen never leans, and its tilt still gives a bearing.
        ("angleMode", "bearing", "angleVariation", 0.01),
        ("sizeMode", "bearing", "sizeVariation", 0.01),
        ("sizeMode", "tilt", "sizeVariation", 0.01),
        // 0.1% of 1 pt.
        ("sizeMode", "pressure", "sizeVariation", 0.001),
    ] {
        let mut t = GestureTool::new("blobBrush");
        for (k, v) in [("size", json!(1)), ("roundness", json!(0)), (mode_key, json!(mode)), (variation_key, json!(0.5))] {
            t.set_option(k, &v);
        }
        for (kind, x) in [(PointerKind::Down, 50.0), (PointerKind::Drag, 150.0)] {
            t.pointer(&cx, &PointerEvent { pen, pressure: 0.5, ..PointerEvent::new(kind, x, 150.0) });
        }
        let tip = tip_bounds(&t, &cx).unwrap_or_else(|| panic!("no tip")).height();
        assert!((tip - thick).abs() < 0.1 * thick, "{mode_key} {mode}: the tip is {tip} thick");
        drain_area(&t, &cx);
        let points = shown_points(&t.overlays(&cx)).into_iter().map(|(a, _)| a.y);
        let (low, high) = points.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), y| (low.min(y), high.max(y)));
        assert!((high - low - thick).abs() < 0.1 * thick, "{mode_key} {mode}: the area is {} thick", high - low);
    }
}

/// The Blob Brush and the Eraser show the tip that the readings their release sends give, also where
/// the pen reads finer than those: a barrel at 179.999° is sent as 180°, where the tip has jumped
/// from -45° to 45°, and one at 179.99° is sent as it is, before the jump.
#[test]
fn the_shown_tip_reads_the_pen_as_the_release_sends_it() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let none = PenPose::default();
    let barrel = |r: f32| PenPose { rotation: Some(r), ..none };
    let leaning = |x: f32, y: f32| PenPose { tilt: Some([x, y]), ..none };
    // A Variation of 45° moves the angle by a quarter of the bearing or the rotation.
    let cases: [(&str, f32, PenPose, f64); 9] = [
        ("rotation", 1.0, barrel(179.999), 45.0),
        ("rotation", 1.0, barrel(180.001), 45.0),
        ("rotation", 1.0, barrel(179.99), -44.9975),
        ("rotation", 1.0, barrel(180.01), 44.9975),
        // Leaning left, and down the page by less than the release sends.
        ("bearing", 1.0, leaning(-30.0, 0.004), 45.0),
        // Nearer upright than 1°, and at 1.002° as sent.
        ("bearing", 1.0, leaning(0.9, 0.4352), -6.513),
        ("tilt", 1.0, leaning(0.0, 30.004), 15.0),
        ("pressure", 0.2504, none, -22.5),
        ("stylusWheel", 1.0, PenPose { wheel: Some(0.7496), ..none }, 22.5),
    ];
    for id in ["blobBrush", "eraser"] {
        for (mode, pressure, pose, want) in cases {
            // The tip at the pointer, along the drag and as drawn, and the last point sent.
            let stroke = |pressure: f32, pose: PenPose| {
                let mut t = GestureTool::new(id);
                for (k, v) in [("size", json!(20)), ("roundness", json!(10)), ("angleMode", json!(mode)), ("angleVariation", json!(45))] {
                    t.set_option(k, &v);
                }
                let at = |kind, x| PointerEvent { pen: Some(pose), pressure, ..PointerEvent::new(kind, x, 50.0) };
                t.pointer(&cx, &at(PointerKind::Down, 100.0));
                t.pointer(&cx, &at(PointerKind::Drag, 200.0));
                drain_area(&t, &cx);
                let tips = [t.tip_now(), t.tip_along(0, 0.0), t.tip_between(0), t.tip_along(0, 1.0)];
                let shown = shown_points(&t.overlays(&cx));
                let acts = t.pointer(&cx, &at(PointerKind::Up, 200.0));
                let Some(Action::Exec(_, v)) = acts.first() else { panic!("{acts:?}") };
                (tips, shown, v["points"][1].clone())
            };
            let (tips, shown, sent) = stroke(pressure, pose);
            for [angle, ..] in tips {
                assert!((angle - want).abs() < 0.01, "{id} {mode} {pose:?}: the tip is turned {angle}°, not {want}°");
            }
            // A pen that gives exactly what the release sent shows the same.
            let read = |i: usize| sent.get(i).and_then(Value::as_f64).map(|v| v as f32);
            let resent = PenPose { tilt: read(3).zip(read(4)).map(|(x, y)| [x, y]), rotation: read(5), wheel: read(6) };
            assert_eq!(stroke(read(2).unwrap_or(1.0), resent), (tips, shown, sent.clone()), "{id} {mode} {pose:?}");
        }
    }
}

/// The outline of a Blob Brush drag whose angle follows the pen keeps up with the pen: a call for
/// each step of a wide, flat tip that turns 25° a step leaves nothing for later calls.
#[test]
fn the_blob_brush_drag_area_keeps_up_with_a_turning_tip() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("blobBrush");
    for (k, v) in [("size", json!(50)), ("roundness", json!(25)), ("angleMode", json!("pressure")), ("angleVariation", json!(180))] {
        t.set_option(k, &v);
    }
    for i in 0..=200u16 {
        let kind = if i == 0 { PointerKind::Down } else { PointerKind::Drag };
        // The pressure goes up and down between 0 and 0.98 by 0.07 a step.
        let up = i % 28;
        let pressure = 0.07 * f32::from(up.min(28 - up));
        t.pointer(&cx, &PointerEvent { pressure, ..PointerEvent::new(kind, 100.0 + 3.0 * f64::from(i), 150.0) });
        t.overlays(&cx);
        assert!(!t.overlays_pending(), "step {i}: {:?}", area_work(&t));
    }
    // Nothing shows inside: every line is at least as far from the drag as half the tip's short axis.
    let inside = shown_points(&t.overlays(&cx))
        .into_iter()
        .flat_map(|(a, b)| [a, a.midpoint(b), b])
        .find(|q| (100.0..=700.0).contains(&q.x) && (q.y - 150.0).abs() < 6.0);
    assert_eq!(inside, None);
}

/// The outline of a long Eraser drag whose tip turns and changes shape with the pen is built a
/// bounded amount per frame, and once finished it shows nothing inside the area: no point of it
/// lies well inside the area of any step, each step with the tip halfway along it.
#[test]
fn the_outline_of_a_long_varied_eraser_drag_is_bounded_and_shows_nothing_inside() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("eraser");
    for (k, v) in [
        ("size", json!(12)),
        ("roundness", json!(40)),
        ("angleMode", json!("pressure")),
        ("angleVariation", json!(90)),
        ("roundnessMode", json!("pressure")),
        ("roundnessVariation", json!(30)),
        ("sizeMode", json!("pressure")),
        ("sizeVariation", json!(4)),
    ] {
        t.set_option(k, &v);
    }
    long_area_drag(&mut t, &cx, 700, |i| 0.2 + 0.7 * ((i % 37) as f32 / 37.0));
    drain_area(&t, &cx);
    let shown = shown_points(&t.overlays(&cx));
    assert!(!shown.is_empty());
    let steps: Vec<(Affine, Point, Point, f64)> = (0..t.points.len() - 1)
        .map(|j| {
            let [angle, roundness, size] = t.tip_between(j);
            let round = eraser_tip(angle, roundness).inverse();
            (round, round * t.points[j], round * t.points[j + 1], size / 2.0)
        })
        .collect();
    for &(q, _) in &shown {
        // A curve of an outline is checked at the middles of its pieces, so where it crosses the
        // end of a narrow tip's area, the end of a piece can lie a little way inside it.
        for &(round, a, b, r) in &steps {
            let d = distance_to_line(round * q, (a, b));
            assert!(d > r * 0.85, "a point of the outline {d} from a step, inside its area of radius {r}, at {q:?}");
        }
    }
}

#[test]
fn smooth_needs_selection_and_brackets_resize() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GestureTool::new("smooth");
    let acts = drag(&mut t, &cx, &[(50.0, 150.0), (250.0, 150.0)], Mods::default());
    // test-lint: allow all-unguarded acts holds the actions of the press, the drag and the release
    assert!(acts.iter().all(|a| a.is_empty()));
    let mut b = GestureTool::new("blobBrush");
    b.key(&cx, ToolKey::BracketRight, Mods::default());
    assert_eq!(b.options()["size"], 11.0);
}

/// The Smooth tool shows Not Allowed while no selected path can be smoothed: nothing selected, only
/// type, a path of two anchors or a locked path. A selected path anywhere, alone or in a selected
/// group, gives the Smooth cursor wherever the pointer is, and the cursor follows the selection while
/// the tool stays chosen.
#[test]
fn smooth_shows_not_allowed_without_a_selected_path_to_smooth() {
    use std::sync::Arc;
    let (mut d, rect) = doc_with_rect();
    let layer = d.layers[0].id;
    let line_id = d.alloc_id();
    let line = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(300.0, 300.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 300.0)),
    ]));
    d.insert(Some(layer), 1, vectorcraft_doc::Node::path(line_id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, 350.0, 350.0, 400.0));
    let inner = vectorcraft_doc::Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
    let group = vectorcraft_doc::Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    let group_id = group.id;
    d.insert(Some(layer), 2, group).unwrap();
    let (text_doc, text) = doc_with_area_type();
    let mut locked = d.clone();
    locked.node_mut(rect).unwrap().locked = true;
    let p = paint();
    let sel = |ids: &[NodeId]| {
        let mut s = Selection::default();
        s.set(ids.iter().copied());
        s
    };
    let t = GestureTool::new("smooth");
    let far = Point::new(480.0, 20.0);
    let cases: [(&vectorcraft_doc::Document, Selection, Cursor, &str); 7] = [
        (&d, Selection::default(), Cursor::NotAllowed, "nothing selected"),
        (&text_doc, sel(&[text]), Cursor::NotAllowed, "type"),
        (&d, sel(&[line_id]), Cursor::NotAllowed, "a two-anchor path"),
        (&locked, sel(&[rect]), Cursor::NotAllowed, "a locked path"),
        (&d, sel(&[rect]), Cursor::Smooth, "a path away from the pointer"),
        (&d, sel(&[line_id, rect]), Cursor::Smooth, "a path beside one it cannot smooth"),
        (&d, sel(&[group_id]), Cursor::Smooth, "a group holding a path"),
    ];
    for (doc, s, c, what) in &cases {
        assert_eq!(t.cursor(&cx(doc, s, &p), far, Mods::default()), *c, "{what}");
    }
    // The cursor changes as the selection does, with the same tool.
    let (none, one) = (Selection::default(), sel(&[rect]));
    for (s, c) in [(&none, Cursor::NotAllowed), (&one, Cursor::Smooth), (&none, Cursor::NotAllowed)] {
        assert_eq!(t.cursor(&cx(&d, s, &p), Point::new(150.0, 150.0), Mods::default()), c);
    }
    // A drag with Not Allowed showing sends nothing.
    let mut t = GestureTool::new("smooth");
    let acts = drag(&mut t, &cx(&d, &none, &p), &[(50.0, 150.0), (150.0, 150.0), (250.0, 150.0)], Mods::default());
    // The press, two moves and the release.
    assert_eq!(acts.len(), 4, "{acts:?}");
    assert!(acts.iter().all(|a| a.is_empty()), "{acts:?}");
}

/// The Blob Brush's Alt shows Not Allowed with no selected path to smooth, and the Smooth cursor with
/// one; the Paintbrush's Alt without one keeps the closing cursor, since its release closes the stroke.
#[test]
fn borrowed_smooth_shows_not_allowed_without_a_selected_path_to_smooth() {
    let (d, rect) = doc_with_rect();
    let none = Selection::default();
    let mut one = Selection::default();
    one.set([rect]);
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let at = Point::new(400.0, 400.0);
    let blob = GestureTool::new("blobBrush");
    assert_eq!(blob.cursor(&cx(&d, &none, &p), at, alt), Cursor::NotAllowed);
    assert_eq!(blob.cursor(&cx(&d, &one, &p), at, alt), Cursor::Smooth);
    assert_eq!(blob.cursor(&cx(&d, &none, &p), at, Mods::default()), Cursor::BlobBrush);
    let mut pencil = GestureTool::new("pencil");
    pencil.set_option("altSmooth", &json!(true));
    assert_eq!(pencil.cursor(&cx(&d, &none, &p), at, alt), Cursor::NotAllowed);
    assert_eq!(pencil.cursor(&cx(&d, &one, &p), at, alt), Cursor::Smooth);
    let brush = GestureTool::new("paintbrush");
    assert_eq!(brush.cursor(&cx(&d, &none, &p), at, alt), Cursor::PaintbrushClose);
    assert_eq!(brush.cursor(&cx(&d, &one, &p), at, alt), Cursor::Smooth);
}

/// A Smooth release sends no command while the selection holds no path it can smooth, from the
/// Smooth tool and from the Blob Brush and Pencil with Alt; with a path selected it smooths.
#[test]
fn smoothing_release_sends_nothing_without_a_selected_path_to_smooth() {
    let (text_doc, text) = doc_with_area_type();
    let (d, rect) = doc_with_rect();
    let mut type_only = Selection::default();
    type_only.set([text]);
    let mut one = Selection::default();
    one.set([rect]);
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let stroke = [(50.0, 150.0), (150.0, 150.0), (250.0, 160.0)];
    let smooths = |acts: &[Vec<Action>]| smoothed(acts).is_some() || acts.iter().flatten().any(|a| matches!(a, Action::Begin(_) | Action::Commit));
    for (id, mods) in [("smooth", Mods::default()), ("blobBrush", alt), ("pencil", alt)] {
        let tool = || {
            let mut t = GestureTool::new(id);
            if id == "pencil" {
                t.set_option("altSmooth", &json!(true));
            }
            t
        };
        let mut c = cx(&text_doc, &type_only, &p);
        c.smart_guides = false;
        let acts = drag_held(&mut tool(), &c, &stroke, mods);
        assert!(!smooths(&acts), "{id} with only type selected: {acts:?}");
        let mut c = cx(&d, &one, &p);
        c.smart_guides = false;
        let acts = drag_held(&mut tool(), &c, &stroke, mods);
        assert!(smooths(&acts), "{id} with a path selected: {acts:?}");
    }
}

#[test]
fn pencil_alt_toggles_to_smooth_when_enabled_and_closes_when_disabled() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);

    // Off by default, as Pencil Tool Options ships it; on, Alt lends the Smooth tool.
    let mut t = GestureTool::new("pencil");
    assert_eq!(t.options()["altSmooth"], json!(false));
    t.set_option("altSmooth", &json!(true));

    // When alt is pressed, cursor shows smooth tool.
    let alt_mod = Mods { alt: true, ..Default::default() };
    assert_eq!(t.cursor(&cx, Point::new(50.0, 50.0), alt_mod), Cursor::Smooth);
    assert_eq!(t.cursor(&cx, Point::new(50.0, 50.0), Mods::default()), Cursor::PencilNew);

    // Alt-drag over selected path smooths it.
    let acts = drag_held(&mut t, &cx, &[(50.0, 150.0), (150.0, 150.0), (250.0, 150.0)], alt_mod);
    assert!(
        !acts.iter().flatten().any(|a| matches!(a, Action::Preview(c, _) if c == "path.freehand")),
        "drag does not preview freehand path while smoothing"
    );
    assert_eq!(acts.last(), Some(&vec![Action::Commit]), "{acts:?}");
    assert!(smoothed(&acts).is_some_and(|v| v["points"].as_array().unwrap().len() == 3), "expected path.smoothRegion, got: {acts:?}");

    // When altSmooth is disabled:
    t.set_option("altSmooth", &json!(false));
    assert_eq!(t.options()["altSmooth"], json!(false));
    // Before a press, Alt gives a straight line rather than a closed path.
    assert_eq!(t.cursor(&cx, Point::new(50.0, 50.0), alt_mod), Cursor::PencilStraight);

    // A drag released with Alt held draws a closed pencil path.
    let empty_sel = Selection::default();
    let cx_empty = crate::testutil::cx(&d, &empty_sel, &p);
    let acts = drag(&mut t, &cx_empty, &[(0.0, 0.0), (10.0, 5.0), (20.0, 0.0)], alt_mod);
    assert_eq!(acts[1][0], Action::Begin("Pencil".into()));
    let last = acts.last().unwrap();
    assert!(matches!(&last[0], Action::Preview(_, v) if v["closed"] == true && v["style"] == "pencil"));
    assert_eq!(last[1], Action::Commit);
}

#[test]
fn a_tip_reads_the_wheel_only_with_a_value_on_stylus_wheel() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    for id in ["pencil", "paintbrush", "blobBrush", "eraser"] {
        assert!(!GestureTool::new(id).reads_wheel(&cx), "{id} at its defaults");
    }
    for value in ["angle", "roundness", "size"] {
        let mut t = GestureTool::new("eraser");
        t.set_option(&format!("{value}Mode"), &json!("stylusWheel"));
        assert!(!t.reads_wheel(&cx), "{value} on Stylus Wheel with no Variation");
        t.set_option(&format!("{value}Variation"), &json!(4));
        assert!(t.reads_wheel(&cx), "{value} on Stylus Wheel");
        t.set_option(&format!("{value}Mode"), &json!("pressure"));
        assert!(!t.reads_wheel(&cx), "{value} on Pressure");
    }
    let mut t = GestureTool::new("blobBrush");
    t.set_option("sizeMode", &json!("stylusWheel"));
    t.set_option("sizeVariation", &json!(4));
    assert!(t.reads_wheel(&cx), "the Blob Brush's size on Stylus Wheel");
}

#[test]
fn a_tip_reads_the_pen_only_with_a_value_that_varies_with_it() {
    assert!(GestureTool::new("paintbrush").reads_pen(), "its strokes record the pen");
    for id in ["pencil", "blobBrush", "eraser"] {
        assert!(!GestureTool::new(id).reads_pen(), "{id} at its defaults");
    }
    let mut t = GestureTool::new("eraser");
    t.set_option("angleMode", &json!("tilt"));
    assert!(!t.reads_pen(), "Tilt with no Variation");
    t.set_option("angleVariation", &json!(20));
    assert!(t.reads_pen(), "the Eraser's angle on Tilt");
    t.set_option("angleMode", &json!("random"));
    assert!(!t.reads_pen(), "Random takes nothing from the pen");
    let mut t = GestureTool::new("blobBrush");
    t.set_option("sizeMode", &json!("pressure"));
    t.set_option("sizeVariation", &json!(4));
    assert!(t.reads_pen(), "the Blob Brush's size on Pressure");
}

/// The pressure message a release gives, if any.
fn pressure_message(acts: &[Action]) -> Option<&Action> {
    acts.iter().find(|a| matches!(a, Action::Status(m) | Action::ClearStatus(m) if m == crate::draw2::NO_PEN_PRESSURE))
}

/// A Blob Brush or Eraser stroke with Size on Pressure says in the status bar when the pen read full
/// pressure at every point (a mouse, or a pen whose driver sends no pressure), and clears that
/// message after a stroke that read pressure. A click, Size on Fixed and Size on Pressure with no
/// Variation say nothing.
#[test]
fn a_pressure_stroke_without_pen_pressure_says_so() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let stroke = |t: &mut GestureTool, pressure: f32, to: f64| {
        let at = |kind, x| PointerEvent { pressure, ..PointerEvent::new(kind, x, 100.0) };
        t.pointer(&cx, &at(PointerKind::Down, 50.0));
        t.pointer(&cx, &at(PointerKind::Drag, (50.0 + to) / 2.0));
        t.pointer(&cx, &at(PointerKind::Drag, to));
        t.pointer(&cx, &at(PointerKind::Up, to))
    };
    for tool in ["blobBrush", "eraser"] {
        let mut t = GestureTool::new(tool);
        t.set_option("sizeMode", &json!("pressure"));
        t.set_option("sizeVariation", &json!(4));
        let mouse = stroke(&mut t, 1.0, 150.0);
        assert_eq!(pressure_message(&mouse), Some(&Action::Status(crate::draw2::NO_PEN_PRESSURE.into())), "{tool}: {mouse:?}");
        let pen = stroke(&mut t, 0.4, 150.0);
        assert_eq!(pressure_message(&pen), Some(&Action::ClearStatus(crate::draw2::NO_PEN_PRESSURE.into())), "{tool}: {pen:?}");
        assert_eq!(pressure_message(&stroke(&mut t, 1.0, 50.0)), None, "{tool}: a click");

        t.set_option("sizeVariation", &json!(0));
        assert_eq!(pressure_message(&stroke(&mut t, 1.0, 150.0)), None, "{tool}: Pressure with no Variation");
        t.set_option("sizeVariation", &json!(4));
        t.set_option("sizeMode", &json!("fixed"));
        assert_eq!(pressure_message(&stroke(&mut t, 1.0, 150.0)), None, "{tool}: Fixed");
    }
}
