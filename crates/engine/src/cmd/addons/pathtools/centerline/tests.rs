use super::COMMAND;
use crate::Session;
use serde_json::json;
use vectorcraft_doc::NodeId;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    s
}
fn rectangle(s: &mut Session, x: f64) -> u64 {
    s.execute("shape.rectangle", &json!({"x":x,"y":40,"width":100,"height":16})).unwrap()["id"].as_u64().unwrap()
}
#[test]
fn rectangle_replacement_is_stroked_at_its_thickness_and_undoable() {
    let mut s = session();
    let source = rectangle(&mut s, 40.0);
    let before = s.doc().unwrap().history.undo.len();
    let out = s.execute(COMMAND, &json!({})).unwrap();
    assert!(out["count"].as_u64().unwrap() > 0);
    let ids = out["ids"].as_array().unwrap();
    assert!(!ids.is_empty(), "the command must return the paths it creates");
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(NodeId(source)).is_none());
    for id in ids {
        let n = doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        assert!(n.appearance.fill().unwrap().paint.is_none());
        let stroke = n.appearance.stroke().unwrap();
        assert!(stroke.width > 12.0 && stroke.width < 20.0);
        let b = n.path_data().unwrap().bounds().unwrap();
        assert!(b.width() > 60.0 && b.height() < 3.0, "{b:?}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_some());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_none());
}
#[test]
fn keep_original_and_variable_width_preserve_source_and_write_profile() {
    let mut s = session();
    let source = s
        .execute("path.create", &json!({"anchors":[{"x":20,"y":45},{"x":120,"y":25},{"x":120,"y":75},{"x":20,"y":55}],"closed":true}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let out = s.execute(COMMAND, &json!({"keepOriginal":true,"variableWidth":true})).unwrap();
    let ids = out["ids"].as_array().unwrap();
    assert!(!ids.is_empty(), "the tapered outline must create stroked paths");
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_some());
    let mut varies = false;
    for id in ids {
        let node = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let profile = node.appearance.stroke().unwrap().profile.as_ref().unwrap();
        assert!(profile.points.len() >= 2);
        // Only the ends, which run on to the outline, may close.
        for &(t, a, b) in &profile.points {
            assert!((0.0..=1.0).contains(&t) && a.is_finite() && b.is_finite(), "{:?}", profile.points);
            let end = t == 0.0 || t == 1.0;
            assert!(a > 0.0 && b > 0.0 || end && a >= 0.0 && b >= 0.0, "{:?}", profile.points);
        }
        let lo = profile.points.iter().filter(|p| p.0 > 0.0 && p.0 < 1.0).map(|p| p.1).fold(f64::INFINITY, f64::min);
        let hi = profile.points.iter().map(|p| p.1).fold(0.0, f64::max);
        varies |= hi > lo * 1.5;
    }
    assert!(varies, "a tapered outline must produce a varying stroke profile");
}
#[test]
fn unsupported_object_or_budget_error_keeps_every_source_and_history() {
    let mut s = session();
    let a = rectangle(&mut s, 20.0);
    let b = rectangle(&mut s, 160.0);
    let before = s.doc().unwrap().history.undo.len();
    assert!(s.execute(COMMAND, &json!({"ids":[a,b],"tolerance":0.0001})).is_err());
    assert!(s.execute(COMMAND, &json!({"ids":[a,b],"minimumBranchLength":-1})).is_err());
    assert!(s.execute(COMMAND, &json!({"ids":[a,999999]})).is_err());
    assert_eq!(s.doc().unwrap().history.undo.len(), before);
    assert!(s.doc().unwrap().doc.node(NodeId(a)).is_some());
    assert!(s.doc().unwrap().doc.node(NodeId(b)).is_some());
}

#[test]
fn empty_selection_and_cancel_do_not_create_history() {
    let mut s = session();
    assert!(s.execute(COMMAND, &json!({})).is_err());
    let source = rectangle(&mut s, 40.0);
    let before = s.doc().unwrap().history.undo.len();
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let result = vectorcraft_doc::cancel::scope(&token, None, || s.execute(COMMAND, &json!({})));
    assert!(matches!(result, Err(crate::EngineError::Cancelled)));
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_some());
    assert_eq!(s.doc().unwrap().history.undo.len(), before);
}

#[test]
fn second_unsupported_shape_leaves_first_extraction_uncommitted() {
    let mut s = session();
    let rect = rectangle(&mut s, 40.0);
    let text = s.execute("text.create", &json!({"x":200,"y":80,"text":"Outline first"})).unwrap()["id"].as_u64().unwrap();
    let before = s.doc().unwrap().history.undo.len();
    assert!(s.execute(COMMAND, &json!({"ids":[rect,text]})).is_err());
    assert!(s.doc().unwrap().doc.node(NodeId(rect)).is_some());
    assert!(s.doc().unwrap().doc.node(NodeId(text)).is_some());
    assert_eq!(s.doc().unwrap().history.undo.len(), before);
}

#[test]
fn actual_sampling_budget_rejects_valid_tolerance_without_editing() {
    let mut s = session();
    let source = s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":1000,"height":1000})).unwrap()["id"].as_u64().unwrap();
    let before = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({"tolerance":0.5})).unwrap_err().to_string();
    assert!(error.contains("sampling budget"), "{error}");
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_some());
    assert_eq!(s.doc().unwrap().history.undo.len(), before);
}

/// 260 bars of 0.8 by 40 points, 0.2 points apart, as one path.
fn comb(s: &mut Session) -> u64 {
    let d: String = (0..260).map(|x| format!("M{x},0 H{x}.8 V40 H{x} Z ")).collect();
    s.execute("path.create", &json!({"d":d})).unwrap()["id"].as_u64().unwrap()
}

/// 1,025 square rings, one point thick, as one path.
fn rings(s: &mut Session) -> u64 {
    let ring = |i: usize| {
        let (x, y) = (i % 40 * 10, i / 40 * 10);
        format!("M{x},{y} h7 v7 h-7 Z M{},{} v5 h5 v-5 Z ", x + 1, y + 1)
    };
    let d: String = (0..1025).map(ring).collect();
    s.execute("path.create", &json!({"d":d})).unwrap()["id"].as_u64().unwrap()
}

#[test]
fn a_shape_past_a_skeleton_limit_is_refused_with_the_limit_and_settings_of_this_command() {
    use vectorcraft_trace::TraceError;

    type Draw = fn(&mut Session) -> u64;
    let cases: [(Draw, f64, TraceError, &str); 2] = [
        (comb, 0.4, TraceError::TooManyJunctions { max: 512 }, "more than 512 junctions and line ends"),
        (rings, 2.0, TraceError::TooManyBranches { max: 1024 }, "more than 1024 branches"),
    ];
    for (draw, tolerance, expected, limit) in cases {
        let mut s = session();
        let source = draw(&mut s);
        let before = s.doc().unwrap().doc.layers.clone();
        let history = s.doc().unwrap().history.undo.len();
        for variable in [false, true] {
            let params = json!({"ids":[source],"tolerance":tolerance,"variableWidth":variable});
            let error = s.execute(COMMAND, &params).unwrap_err().to_string();
            assert!(error.contains(&expected.to_string()) && error.contains(limit), "{error}");
            assert!(error.contains("raise the tolerance"), "{error}");
            for other in ["anchor", "Noise", "Paths", "Colors", "preset", "minimum branch length"] {
                assert!(!error.contains(other), "{other}: {error}");
            }
            assert_eq!(s.doc().unwrap().doc.layers, before);
            assert_eq!(s.doc().unwrap().history.undo.len(), history);
        }
    }
}

/// The advice of the error helps: at a tolerance that samples no gap between the bars, the comb is
/// one bar.
#[test]
fn a_higher_tolerance_brings_a_finely_split_shape_under_the_junction_limit() {
    let mut s = session();
    let source = comb(&mut s);
    assert!(s.execute(COMMAND, &json!({"ids":[source],"tolerance":0.4})).is_err());
    let out = s.execute(COMMAND, &json!({"ids":[source],"tolerance":2})).unwrap();
    assert_eq!(out["count"], 1);
    let line = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap().path_data().unwrap().bounds().unwrap();
    assert!(line.width() > 200.0 && line.height() < 3.0, "{line:?}");
}

#[test]
fn compound_hole_survives_and_variable_closed_profile_is_refused_atomically() {
    let mut s = session();
    let a = s.execute("shape.ellipse", &json!({"x":40,"y":40,"width":80,"height":80})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.ellipse", &json!({"x":55,"y":55,"width":50,"height":50})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids":[a,b]})).unwrap();
    let source = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("path.setFillRule", &json!({"ids":[source],"rule":"evenOdd"})).unwrap();
    let before = s.doc().unwrap().history.undo.len();
    assert!(s.execute(COMMAND, &json!({"variableWidth":true})).is_err());
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_some());
    assert_eq!(s.doc().unwrap().history.undo.len(), before);
    let out = s.execute(COMMAND, &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(
        out["ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| { doc.node(NodeId(id.as_u64().unwrap())).unwrap().path_data().unwrap().subpaths.iter().any(|sub| sub.closed) })
    );
}

#[test]
fn translated_multi_shape_outputs_remain_in_document_coordinates() {
    let mut s = session();
    let a = rectangle(&mut s, 40.0);
    let b = rectangle(&mut s, 200.0);
    s.execute("object.move", &json!({"ids":[a,b],"dx":100,"dy":100})).unwrap();
    let before = s.doc().unwrap().history.undo.len();
    let out = s.execute(COMMAND, &json!({"ids":[a,b]})).unwrap();
    let ids = out["ids"].as_array().unwrap();
    assert!(!ids.is_empty(), "the translated shapes must create stroked paths");
    let bounds: Vec<_> =
        ids.iter().map(|id| s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().path_data().unwrap().bounds().unwrap()).collect();
    assert!(!bounds.is_empty());
    assert!(bounds.iter().all(|r| r.y0 > 140.0 && r.y1 < 156.0));
    assert!(bounds.iter().any(|r| r.x0 > 140.0 && r.x0 < 200.0));
    assert!(bounds.iter().any(|r| r.x0 > 300.0));
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
}

#[test]
fn clipping_boundary_refusal_preserves_mask_and_content() {
    let mut s = session();
    let a = rectangle(&mut s, 20.0);
    let mask = rectangle(&mut s, 40.0);
    s.execute("select.set", &json!({"ids":[a,mask]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.layers.clone();
    let history = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({"ids":[mask]})).unwrap_err().to_string();
    assert!(error.contains("clipping"), "{error}");
    assert_eq!(s.doc().unwrap().doc.layers, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}

#[test]
fn stadium_round_caps_recover_the_painted_end_extents() {
    let mut s = session();
    let rect = s.execute("shape.rectangle", &json!({"x":50,"y":50,"width":100,"height":20})).unwrap()["id"].as_u64().unwrap();
    let left = s.execute("shape.ellipse", &json!({"x":40,"y":50,"width":20,"height":20})).unwrap()["id"].as_u64().unwrap();
    let right = s.execute("shape.ellipse", &json!({"x":140,"y":50,"width":20,"height":20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids":[rect,left,right]})).unwrap();
    s.execute("object.pathfinder.unite", &json!({})).unwrap();
    let result = s.execute(COMMAND, &json!({})).unwrap();
    let ids = result["ids"].as_array().unwrap();
    assert!(!ids.is_empty(), "the stadium must create a stroked path");
    let mut matches_extent = false;
    for id in ids {
        let n = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let stroke = n.appearance.stroke().unwrap();
        assert_eq!(stroke.cap, vectorcraft_doc::LineCap::Round);
        let b = n.visual_bounds().unwrap();
        matches_extent |= (b.x0 - 40.0).abs() < 1.0 && (b.x1 - 160.0).abs() < 1.0;
    }
    assert!(matches_extent, "round caps must retain both stadium ends within sampling tolerance");
}

#[test]
fn compound_component_with_only_pruned_branches_is_refused_without_editing() {
    let mut s = session();
    let rect = rectangle(&mut s, 20.0);
    let short = s.execute("shape.rectangle", &json!({"x":140,"y":45,"width":3,"height":2})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids":[rect,short]})).unwrap();
    let source = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let before = s.doc().unwrap().doc.layers.clone();
    let history = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({"minimumBranchLength":5})).unwrap_err().to_string();
    assert!(error.contains("minimum branch length"), "{error}");
    assert_eq!(s.doc().unwrap().doc.layers, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
    let out = s.execute(COMMAND, &json!({"minimumBranchLength":0})).unwrap();
    assert!(out["count"].as_u64().unwrap() >= 2, "{out}");
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_none());
}

#[test]
fn outlined_letters_keep_their_bars_and_stems_on_the_ink() {
    use craft_geom::kurbo::{Line, ParamCurveNearest, PathEl, Point, Shape, flatten};
    let mut s = session();
    let text = s.execute("text.create", &json!({"x":20,"y":120,"text":"fH","size":100,"font":"Source Sans 3","style":"Bold"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids":[text]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    // Each glyph outlines to a path, or to a compound path when it has more than one contour.
    let (mut glyphs, mut parts) = (vec![], vec![]);
    s.doc().unwrap().doc.walk(|n| match &n.kind {
        vectorcraft_doc::NodeKind::Compound { children, .. } => {
            parts.extend(children.iter().map(|c| c.id));
            glyphs.push((n.id, children.iter().filter_map(|c| c.path_data().map(|p| p.to_bezpath())).collect::<Vec<_>>()));
        }
        vectorcraft_doc::NodeKind::Path { path, .. } => glyphs.push((n.id, vec![path.to_bezpath()])),
        _ => {}
    });
    glyphs.retain(|(id, _)| !parts.contains(id));
    assert_eq!(glyphs.len(), 2, "f and H outline to one object each");
    for (index, (id, outline)) in glyphs.into_iter().enumerate() {
        let inside = |p: Point| outline.iter().map(|b| b.winding(p)).sum::<i32>() != 0;
        let out = s.execute(COMMAND, &json!({"ids":[id.0],"keepOriginal":true})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let bounds = outline.iter().map(|b| b.bounding_box()).reduce(|a, b| a.union(b)).unwrap();
        let mut strokes = vec![];
        let mut bars = vec![];
        let mut stems = [vec![], vec![]];
        for line in out["ids"].as_array().unwrap() {
            let node = doc.node(NodeId(line.as_u64().unwrap())).unwrap();
            let mut points = vec![];
            let (mut start, mut previous) = (Point::ORIGIN, Point::ORIGIN);
            let check_ink = |p| assert!(inside(p), "centerline point {p:?} of glyph {id:?} lies outside the glyph");
            flatten(node.path_data().unwrap().to_bezpath(), 0.05, |el| {
                let end = match el {
                    PathEl::MoveTo(p) => {
                        start = p;
                        previous = p;
                        points.push(p);
                        check_ink(p);
                        return;
                    }
                    PathEl::LineTo(p) => {
                        points.push(p);
                        p
                    }
                    PathEl::ClosePath => start,
                    _ => panic!("flatten returned a curve"),
                };
                const SAMPLE_SPACING_PT: f64 = 0.5;
                let steps = (previous.distance(end) / SAMPLE_SPACING_PT).ceil() as usize;
                for step in 1..steps {
                    check_ink(previous.lerp(end, step as f64 / steps as f64));
                }
                check_ink(end);
                previous = end;
            });
            let width = node.appearance.stroke().unwrap().width;
            if index == 1 {
                // Each line of the H is a stem half or the bar. Merged into one crossing, a stem
                // half runs on along the bar to its middle and spans both directions.
                let b = node.path_data().unwrap().bounds().unwrap();
                assert!(b.width().min(b.height()) < width, "H line {b:?} bends from a stem into the bar");
                let (a, b_end) = (*points.first().unwrap(), *points.last().unwrap());
                if b.width() > b.height() {
                    bars.push((width, if a.x <= b_end.x { [a, b_end] } else { [b_end, a] }));
                } else {
                    let side = usize::from(b.center().x > bounds.center().x);
                    stems[side].push(if a.y <= b_end.y { [a, b_end] } else { [b_end, a] });
                }
            }
            strokes.push((width, points));
        }
        if index == 1 {
            assert_eq!(bars.len(), 1, "H must have a single crossbar");
            let (width, bar_ends) = bars[0];
            for (halves, bar_end) in stems.iter_mut().zip(bar_ends) {
                assert_eq!(halves.len(), 2, "each H stem has a half above and below the bar");
                halves.sort_by(|a, b| a[0].y.total_cmp(&b[0].y));
                let (upper_end, lower_end) = (halves[0][1], halves[1][0]);
                assert!(upper_end.distance(lower_end) <= width, "H stem halves do not meet: {halves:?}");
                assert!(
                    upper_end.distance(bar_end) <= width && lower_end.distance(bar_end) <= width,
                    "H crossbar end {bar_end:?} misses its stem junction at {upper_end:?} and {lower_end:?}"
                );
            }
        }
        // How far a point of the glyph lies outside every stroke.
        let uncovered = |p: Point| {
            strokes
                .iter()
                .flat_map(|(width, points)| points.windows(2).map(move |s| Line::new(s[0], s[1]).nearest(p, 1e-6).distance_sq.sqrt() - width / 2.0))
                .fold(f64::INFINITY, f64::min)
        };
        let (mut ink, mut missed) = (0usize, 0usize);
        for y in (0..).map(|k| bounds.y0 + 0.5 * f64::from(k)).take_while(|&y| y < bounds.y1) {
            for x in (0..).map(|k| bounds.x0 + 0.5 * f64::from(k)).take_while(|&x| x < bounds.x1) {
                let p = Point::new(x, y);
                if inside(p) {
                    ink += 1;
                    missed += usize::from(uncovered(p) > 1.0);
                }
            }
        }
        // A dropped crossbar end leaves a block of the f unpainted.
        assert!(missed * 20 < ink, "glyph {id:?}: {missed} of {ink} ink samples lie more than 1 pt outside the strokes");
    }
}

#[test]
fn subpixel_disconnected_contour_is_not_deleted_by_replacement() {
    let mut s = session();
    let rect = rectangle(&mut s, 20.0);
    let tiny = s.execute("shape.ellipse", &json!({"x":140.11,"y":45.11,"width":0.01,"height":0.01})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids":[rect,tiny]})).unwrap();
    let source = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let before = s.doc().unwrap().doc.layers.clone();
    let history = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({})).unwrap_err().to_string();
    assert!(error.contains("interior samples"), "{error}");
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_some());
    assert_eq!(s.doc().unwrap().doc.layers, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}

/// The filled regions produced by the command followed by Object > Expand, without the source artwork.
fn expanded_centerline_ink(s: &mut Session, source: u64, variable: bool) -> Vec<(craft_geom::kurbo::BezPath, craft_geom::FillRule)> {
    let out = s.execute(COMMAND, &json!({"ids":[source],"variableWidth":variable})).unwrap();
    assert!(!out["ids"].as_array().unwrap().is_empty(), "the source creates centerlines");
    assert!(s.doc().unwrap().doc.node(NodeId(source)).is_none(), "the original fill cannot cover a missing part of the result");
    let expanded = s.execute("object.expand", &json!({"object":false,"fill":false,"stroke":true,"trimInnerStrokeLobes":false})).unwrap();
    let regions: Vec<_> = expanded["ids"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|id| s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clip_shapes(None))
        .collect();
    assert!(!regions.is_empty(), "Expand must produce filled stroke outlines");
    regions
}

fn painted_at(regions: &[(craft_geom::kurbo::BezPath, craft_geom::FillRule)], point: craft_geom::Point) -> bool {
    regions.iter().any(|(path, rule)| craft_geom::hit::fill_contains(path, *rule, point))
}

#[test]
fn source_shape_square_ends_stay_square_after_expand() {
    use craft_geom::Point;
    for variable in [false, true] {
        for angle in [0.0_f64, 0.6, std::f64::consts::FRAC_PI_2] {
            let mut s = session();
            let at = |x, y| Point::new(100.0 + x * angle.cos() - y * angle.sin(), 100.0 + x * angle.sin() + y * angle.cos());
            let anchors: Vec<_> = [(0.0, -8.0), (80.0, -8.0), (80.0, 8.0), (0.0, 8.0)]
                .into_iter()
                .map(|(x, y)| {
                    let p = at(x, y);
                    json!({"x":p.x,"y":p.y})
                })
                .collect();
            let source = s.execute("path.create", &json!({"anchors":anchors,"closed":true})).unwrap()["id"].as_u64().unwrap();
            let original = s.doc().unwrap().doc.node(NodeId(source)).unwrap().clip_shapes(None);
            let ink = expanded_centerline_ink(&mut s, source, variable);
            assert!(painted_at(&ink, at(40.0, 0.0)), "the expanded stroke covers the bar's middle");
            for (x, y) in [(1.0, -5.6), (1.0, 5.6), (79.0, -5.6), (79.0, 5.6)] {
                let p = at(x, y);
                assert!(painted_at(&original, p), "the probe is inside the source's square end");
                assert!(painted_at(&ink, p), "square source end retains its corner: angle={angle}, variable={variable}, point={p:?}");
            }
            for x in [-2.0, 82.0] {
                assert!(!painted_at(&ink, at(x, 0.0)), "an end does not project past the source: angle={angle}, variable={variable}");
            }
        }
    }
}

#[test]
fn source_shape_sharp_elbow_keeps_its_outer_corner_after_expand() {
    use craft_geom::Point;
    for variable in [false, true] {
        let mut s = session();
        let anchors: Vec<_> = [(0.0, 0.0), (16.0, 0.0), (16.0, 64.0), (80.0, 64.0), (80.0, 80.0), (0.0, 80.0)]
            .into_iter()
            .map(|(x, y)| json!({"x":x+100.0,"y":y+100.0}))
            .collect();
        let source = s.execute("path.create", &json!({"anchors":anchors,"closed":true})).unwrap()["id"].as_u64().unwrap();
        let original = s.doc().unwrap().doc.node(NodeId(source)).unwrap().clip_shapes(None);
        let ink = expanded_centerline_ink(&mut s, source, variable);
        for p in [Point::new(108.0, 132.0), Point::new(148.0, 172.0)] {
            assert!(painted_at(&ink, p), "both arms survive before checking their join");
        }
        let corner = Point::new(101.0, 179.0);
        assert!(painted_at(&original, corner), "the probe is inside the source's sharp outer corner");
        assert!(painted_at(&ink, corner), "sharp source corner survives Expand: variable={variable}");
        assert!(!painted_at(&ink, Point::new(98.0, 178.0)), "the join stays within the source's outside edge");
    }
}

#[test]
fn source_shape_mixed_ends_keep_their_different_caps_after_expand() {
    use craft_geom::Point;
    for variable in [false, true] {
        let mut s = session();
        let bar = s.execute("shape.rectangle", &json!({"x":100,"y":92,"width":80,"height":16})).unwrap()["id"].as_u64().unwrap();
        let end = s.execute("shape.ellipse", &json!({"x":172,"y":92,"width":16,"height":16})).unwrap()["id"].as_u64().unwrap();
        let united = s.execute("object.pathfinder.unite", &json!({"ids":[bar,end]})).unwrap();
        let source = united["ids"][0].as_u64().unwrap();
        let original = s.doc().unwrap().doc.node(NodeId(source)).unwrap().clip_shapes(None);
        let ink = expanded_centerline_ink(&mut s, source, variable);
        assert!(painted_at(&ink, Point::new(140.0, 100.0)), "the expanded stroke covers the bar's middle");
        let square_corner = Point::new(101.0, 105.6);
        assert!(painted_at(&original, square_corner));
        assert!(painted_at(&ink, square_corner), "the square end stays square even when the other end is round: variable={variable}");
        assert!(painted_at(&ink, Point::new(186.0, 100.0)), "the round end still reaches the source tip");
        let outside_round = Point::new(187.0, 106.4);
        assert!(!painted_at(&original, outside_round));
        assert!(!painted_at(&ink, outside_round), "the round end does not gain a projecting square corner: variable={variable}");
    }
}

fn mixed_outline(s: &mut Session, length: f64) -> u64 {
    let bar = s.execute("shape.rectangle", &json!({"x":100,"y":92,"width":length,"height":16})).unwrap()["id"].as_u64().unwrap();
    let tip = s.execute("shape.ellipse", &json!({"x":92.0+length,"y":92,"width":16,"height":16})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.pathfinder.unite", &json!({"ids":[bar,tip]})).unwrap()["ids"][0].as_u64().unwrap()
}

#[test]
fn only_mixed_free_caps_split_and_both_pieces_undo_together() {
    use vectorcraft_doc::LineCap;

    let mut s = session();
    let uniform = rectangle(&mut s, 10.0);
    let mixed = mixed_outline(&mut s, 100.0);
    let paint = s.doc().unwrap().doc.node(NodeId(mixed)).unwrap().appearance.fill_paint();
    let before = s.doc().unwrap().history.undo.len();
    let result = s.execute(COMMAND, &json!({"ids":[uniform,mixed],"variableWidth":true})).unwrap();
    let ids: Vec<_> = result["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), 3, "one uniform branch plus two pieces of the mixed branch");
    let doc = &s.doc().unwrap().doc;
    let parts: Vec<_> = ids[1..].iter().map(|&id| doc.node(id).unwrap()).collect();
    let strokes: Vec<_> = parts.iter().map(|n| n.appearance.stroke().unwrap()).collect();
    assert!(strokes.iter().any(|stroke| stroke.cap == LineCap::Square));
    assert!(strokes.iter().any(|stroke| stroke.cap == LineCap::Round));
    assert!(strokes.iter().all(|stroke| stroke.paint == paint));
    assert_eq!(strokes[0].width, strokes[1].width);
    let end = |i: usize, first: bool| {
        let anchors = &parts[i].path_data().unwrap().subpaths[0].anchors;
        if first { anchors.first().unwrap().p } else { anchors.last().unwrap().p }
    };
    assert_eq!(end(0, false), end(1, true), "pieces share their seam anchor");
    let left = strokes[0].profile.as_ref().unwrap();
    let right = strokes[1].profile.as_ref().unwrap();
    assert_eq!(left.at(1.0), right.at(0.0));
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(NodeId(uniform)).is_some());
    assert!(doc.node(NodeId(mixed)).is_some());
    assert!(ids.iter().all(|&id| doc.node(id).is_none()));
}

#[test]
fn mixed_gradient_paint_refuses_the_entire_edit() {
    let mut s = session();
    let uniform = rectangle(&mut s, 10.0);
    let mixed = mixed_outline(&mut s, 80.0);
    s.execute(
        "paint.editGradient",
        &json!({"ids":[mixed],"kind":"linear",
        "stops":[{"offset":0,"color":"#ff0000","opacity":0.5},{"offset":1,"color":"#0000ff"}]}),
    )
    .unwrap();
    let before = s.doc().unwrap().doc.layers.clone();
    let history = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({"ids":[uniform,mixed]})).unwrap_err().to_string();
    assert!(error.contains("opaque solid fill"), "{error}");
    assert_eq!(s.doc().unwrap().doc.layers, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}

#[test]
fn a_hidden_fill_row_refuses_mixed_caps_atomically() {
    let mut s = session();
    let mixed = mixed_outline(&mut s, 100.0);
    let row = s.doc().unwrap().doc.node(NodeId(mixed)).unwrap().appearance.items.iter().rposition(|item| item.is_fill()).unwrap();
    s.execute("appearance.setItem", &json!({"ids":[mixed],"index":row,"visible":false})).unwrap();
    let before = s.doc().unwrap().doc.layers.clone();
    let history = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({"ids":[mixed]})).unwrap_err().to_string();
    assert!(error.contains("opaque solid fill"), "{error}");
    assert_eq!(s.doc().unwrap().doc.layers, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
    s.execute("appearance.setItem", &json!({"ids":[mixed],"index":row,"visible":true})).unwrap();
    assert_eq!(s.execute(COMMAND, &json!({"ids":[mixed]})).unwrap()["count"], 2, "the same outline splits once its fill is visible");
}

/// One filled outline made of the union of closed polygons.
fn polygons(s: &mut Session, parts: &[&[(f64, f64)]]) -> u64 {
    let ids: Vec<_> = parts
        .iter()
        .map(|part| {
            let anchors: Vec<_> = part.iter().map(|&(x, y)| json!({"x":x,"y":y})).collect();
            s.execute("path.create", &json!({"anchors":anchors,"closed":true})).unwrap()["id"].as_u64().unwrap()
        })
        .collect();
    match ids[..] {
        [id] => id,
        _ => s.execute("object.pathfinder.unite", &json!({"ids":ids})).unwrap()["ids"][0].as_u64().unwrap(),
    }
}

#[test]
fn a_tapered_bar_ends_at_its_source_faces_in_both_width_modes() {
    use craft_geom::Point;

    for flip in [false, true] {
        for variable in [false, true] {
            let mut s = session();
            let at = |x: f64| if flip { 330.0 - x } else { x };
            let outline: Vec<_> =
                [(100.0, 92.0), (170.0, 92.0), (230.0, 83.0), (230.0, 117.0), (170.0, 108.0), (100.0, 108.0)].map(|(x, y)| (at(x), y)).to_vec();
            let source = polygons(&mut s, &[&outline]);
            let ink = expanded_centerline_ink(&mut s, source, variable);
            for x in [101.2, 165.0, 228.8] {
                assert!(painted_at(&ink, Point::new(at(x), 100.0)), "the stroke reaches both faces: flip={flip}, variable={variable}, x={x}");
            }
            for x in [98.8, 231.2] {
                assert!(!painted_at(&ink, Point::new(at(x), 100.0)), "the stroke stops at both faces: flip={flip}, variable={variable}, x={x}");
            }
        }
    }
}

#[test]
fn a_square_free_end_does_not_paint_outside_the_source_at_its_attached_end() {
    use craft_geom::Point;

    let stem: &[(f64, f64)] = &[(92.0, 60.0), (108.0, 60.0), (108.0, 240.0), (92.0, 240.0)];
    let wide_arm: &[(f64, f64)] = &[(100.0, 134.0), (220.0, 134.0), (220.0, 166.0), (100.0, 166.0)];
    let arm: &[(f64, f64)] = &[(100.0, 142.0), (200.0, 142.0), (200.0, 158.0), (100.0, 158.0)];
    let top: &[(f64, f64)] = &[(92.0, 60.0), (200.0, 60.0), (200.0, 76.0), (92.0, 76.0)];
    let foot: &[(f64, f64)] = &[(92.0, 224.0), (200.0, 224.0), (200.0, 240.0), (92.0, 240.0)];
    // A 16 pt arm from the middle of the stem, 45 degrees above the horizontal.
    let (c, h) = (std::f64::consts::FRAC_1_SQRT_2, 8.0);
    let slanted = [(0.0, -h), (120.0, -h), (120.0, h), (0.0, h)].map(|(x, y)| (100.0 + c * (x + y), 170.0 + c * (y - x)));
    for (name, parts) in [("wide arm", vec![stem, wide_arm]), ("E", vec![stem, top, arm, foot]), ("slanted arm", vec![stem, &slanted])] {
        for variable in [false, true] {
            let mut s = session();
            let source = polygons(&mut s, &parts);
            let original = s.doc().unwrap().doc.node(NodeId(source)).unwrap().clip_shapes(None);
            let ink = expanded_centerline_ink(&mut s, source, variable);
            // Curve fitting may move the outline by the 0.5 pt tolerance, so look past 1 pt.
            let near_source =
                |p: Point| (0..8).any(|k| painted_at(&original, p + craft_geom::Vec2::from_angle(f64::from(k) * std::f64::consts::FRAC_PI_4)));
            let (mut outside, mut missed, mut area) = (vec![], 0, 0);
            for y in 40..260 {
                for x in 70..240 {
                    let p = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                    let inside = painted_at(&original, p);
                    area += usize::from(inside);
                    match (inside, painted_at(&ink, p)) {
                        (true, false) => missed += 1,
                        (false, true) if !near_source(p) => outside.push(p),
                        _ => {}
                    }
                }
            }
            assert!(outside.is_empty(), "{name}, variable={variable}: painted outside the source at {outside:?}");
            assert!(missed * 40 < area, "{name}, variable={variable}: {missed} of {area} source samples are unpainted");
        }
    }
}

#[test]
fn mixed_caps_without_room_for_the_seam_refuse_atomically() {
    let mut s = session();
    let source = mixed_outline(&mut s, 47.0);
    let before = s.doc().unwrap().doc.layers.clone();
    let history = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({"ids":[source],"variableWidth":true})).unwrap_err().to_string();
    assert!(error.contains("constant-width interior seam"), "{error}");
    assert_eq!(s.doc().unwrap().doc.layers, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}

#[test]
fn a_mixed_cap_seam_keeps_the_painted_body_without_a_gap_or_bulge() {
    use craft_geom::Point;

    for variable in [false, true] {
        let mut s = session();
        let source = mixed_outline(&mut s, 100.0);
        let ink = expanded_centerline_ink(&mut s, source, variable);
        for x in (114..190).step_by(7) {
            for y in [94.0, 106.0] {
                assert!(painted_at(&ink, Point::new(f64::from(x), y)), "the joined body has no gap: variable={variable}, x={x}, y={y}");
            }
            for y in [90.0, 110.0] {
                assert!(!painted_at(&ink, Point::new(f64::from(x), y)), "the cap overlap stays inside the body: variable={variable}, x={x}, y={y}");
            }
        }
    }
}

fn compound_ring(s: &mut Session, outer: u64, inner: u64) -> u64 {
    s.execute("select.set", &json!({"ids":[outer,inner]})).unwrap();
    let source = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("path.setFillRule", &json!({"ids":[source],"rule":"evenOdd"})).unwrap();
    source
}

fn d_outline(s: &mut Session, inset: f64) -> u64 {
    let top = 40.0 + inset;
    let height = 120.0 - 2.0 * inset;
    let rect = s.execute("shape.rectangle", &json!({"x":top,"y":top,"width":60.0-inset,"height":height})).unwrap()["id"].as_u64().unwrap();
    let arc = s.execute("shape.ellipse", &json!({"x":top,"y":top,"width":height,"height":height})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.pathfinder.unite", &json!({"ids":[rect,arc]})).unwrap()["ids"][0].as_u64().unwrap()
}

fn expanded_closed_ring_ink(s: &mut Session, source: u64) -> Vec<(craft_geom::kurbo::BezPath, craft_geom::FillRule)> {
    let before = s.doc().unwrap().doc.layers.clone();
    let history = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({"ids":[source],"variableWidth":true})).unwrap_err().to_string();
    assert!(error.contains("closed centerline rings"), "{error}");
    assert_eq!(s.doc().unwrap().doc.layers, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
    let traced = s.execute(COMMAND, &json!({"ids":[source],"keepOriginal":true})).unwrap();
    let ids = traced["ids"].as_array().unwrap();
    assert!(!ids.is_empty(), "the filled frame creates closed centerlines");
    for id in ids {
        let path = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().path_data().unwrap();
        assert!(!path.subpaths.is_empty());
        assert!(path.subpaths.iter().all(|sub| sub.closed), "source corner recovery preserves editable closed topology");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), history + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers, before, "one Undo restores the exact original ring");
    expanded_centerline_ink(s, source, false)
}

#[test]
fn source_shape_closed_rectangle_keeps_all_four_sharp_corners_after_expand() {
    use craft_geom::Point;

    let mut s = session();
    let outer = s.execute("shape.rectangle", &json!({"x":40,"y":40,"width":120,"height":120})).unwrap()["id"].as_u64().unwrap();
    let inner = s.execute("shape.rectangle", &json!({"x":56,"y":56,"width":88,"height":88})).unwrap()["id"].as_u64().unwrap();
    let source = compound_ring(&mut s, outer, inner);
    let original = s.doc().unwrap().doc.node(NodeId(source)).unwrap().clip_shapes(None);
    let ink = expanded_closed_ring_ink(&mut s, source);
    assert!(painted_at(&ink, Point::new(100.0, 42.0)), "the expanded ring paints its straight top edge");
    assert!(!painted_at(&ink, Point::new(100.0, 100.0)), "the frame's hole remains empty");
    for (x, y) in [(41.0, 41.0), (159.0, 41.0), (159.0, 159.0), (41.0, 159.0)] {
        let p = Point::new(x, y);
        assert!(painted_at(&original, p), "the probe lies in a source corner");
        assert!(painted_at(&ink, p), "closed rectangular source corner survives Expand: {p:?}");
    }
    for (x, y) in [(38.0, 42.0), (162.0, 158.0)] {
        assert!(!painted_at(&ink, Point::new(x, y)), "the corner does not jut outside the source");
    }
}

#[test]
fn source_shape_closed_d_keeps_sharp_corners_and_the_round_side_after_expand() {
    use craft_geom::Point;

    let mut s = session();
    let outer = d_outline(&mut s, 0.0);
    let inner = d_outline(&mut s, 16.0);
    let source = compound_ring(&mut s, outer, inner);
    let original = s.doc().unwrap().doc.node(NodeId(source)).unwrap().clip_shapes(None);
    let ink = expanded_closed_ring_ink(&mut s, source);
    for p in [Point::new(42.0, 100.0), Point::new(80.0, 42.0), Point::new(158.0, 100.0)] {
        assert!(painted_at(&original, p), "the body probe lies in the source ring");
        assert!(painted_at(&ink, p), "straight and round parts retain their painted body");
    }
    assert!(!painted_at(&ink, Point::new(100.0, 100.0)), "the D-shaped ring retains its hole");
    for p in [Point::new(41.0, 41.0), Point::new(41.0, 159.0)] {
        assert!(painted_at(&original, p));
        assert!(painted_at(&ink, p), "closed D-shaped source corner survives Expand: {p:?}");
    }
    for p in [Point::new(158.0, 120.0), Point::new(158.0, 150.0), Point::new(162.0, 100.0)] {
        assert!(!painted_at(&original, p), "the negative probe lies outside the curved source");
        assert!(!painted_at(&ink, p), "the round side does not gain a projecting corner");
    }
}
