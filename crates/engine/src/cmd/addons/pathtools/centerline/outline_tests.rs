//! Strokes that follow the source outline.

use super::COMMAND;
use crate::Session;
use craft_geom::kurbo::{BezPath, ParamCurve, ParamCurveDeriv, ParamCurveNearest};
use craft_geom::{FillRule, Point};
use serde_json::json;
use vectorcraft_doc::NodeId;

/// Wide heavy letters 100 pt tall, with strokes of about 28 pt.
const S: &str = "M120,0 L38,0 Q0,0 0,32 Q0,62 38,62 L84,62 Q92,62 92,68 Q92,74 84,74 L2,74 L2,100 L84,100 Q122,100 122,68 \
                 Q122,38 84,38 L38,38 Q30,38 30,32 Q30,26 38,26 L120,26 Z";
const A: &str = "M0,100 L50,12 Q58,0 72,0 Q86,0 94,12 L144,100 L110,100 L101,83 L43,83 L34,100 Z M56,59 L88,59 L72,31 Z";
const P: &str = "M0,100 L0,0 L85,0 Q130,0 130,36 Q130,72 85,72 L30,72 L30,100 Z M30,27 L30,46 L82,46 Q100,46 100,36 Q100,27 82,27 Z";
const E: &str = "M120,0 L40,0 Q0,0 0,40 L0,60 Q0,100 40,100 L120,100 L120,74 L42,74 Q32,74 31,63 L112,63 L112,38 L31,38 \
                 Q32,26 42,26 L120,26 Z";

type Regions = Vec<(BezPath, FillRule)>;

fn draw(s: &mut Session, d: &str) -> u64 {
    s.execute("path.create", &json!({"d":d})).unwrap()["id"].as_u64().unwrap()
}

fn regions(s: &Session, ids: &serde_json::Value) -> Regions {
    let doc = &s.doc().unwrap().doc;
    ids.as_array().unwrap().iter().flat_map(|id| doc.node(NodeId(id.as_u64().unwrap())).unwrap().clip_shapes(None)).collect()
}

/// The regions in straight pieces: the winding of a quadratic curve stored as a cubic can be wrong near the curve.
fn flat(regions: &Regions) -> Regions {
    let flatten = |path: &BezPath| {
        let mut out = BezPath::new();
        craft_geom::kurbo::flatten(path.elements().iter().copied(), 1e-3, |el| out.push(el));
        out
    };
    regions.iter().map(|(path, rule)| (flatten(path), *rule)).collect()
}

fn painted(regions: &Regions, p: Point) -> bool {
    regions.iter().any(|(path, rule)| craft_geom::hit::fill_contains(path, *rule, p))
}

/// Probes `by` to each side of the source outline that `ink` paints otherwise than the source does.
fn strays(source: &Regions, ink: &Regions, by: f64) -> Vec<Point> {
    let mut strays = vec![];
    let mut probes = 0;
    let segments: Vec<_> = source.iter().flat_map(|(path, _)| path.segments()).collect();
    let (source, ink) = (flat(source), flat(ink));
    for segment in segments.iter().map(|s| s.to_cubic()) {
        for k in 0..12 {
            let u = (f64::from(k) + 0.5) / 12.0;
            let along = segment.deriv().eval(u).to_vec2().normalize();
            for side in [by, -by] {
                let p = segment.eval(u) + craft_geom::kurbo::Vec2::new(-along.y, along.x) * side;
                // Near a corner the probe can lie closer to the next edge than `by`.
                if segments.iter().any(|s| s.nearest(p, 1e-3).distance_sq < (0.9 * by).powi(2)) {
                    continue;
                }
                probes += 1;
                if painted(&ink, p) != painted(&source, p) {
                    strays.push(p);
                }
            }
        }
    }
    assert!(probes > 20, "the outline is probed");
    strays
}

fn variable_width_ink(d: &str, tolerance: f64) -> (Regions, Regions) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = draw(&mut s, d);
    let source = regions(&s, &json!([id]));
    s.execute(COMMAND, &json!({"ids":[id],"tolerance":tolerance,"minimumBranchLength":2,"variableWidth":true})).unwrap();
    let expanded = s.execute("object.expand", &json!({"object":false,"fill":false,"stroke":true,"trimInnerStrokeLobes":false})).unwrap();
    let ink = regions(&s, &expanded["ids"]);
    (source, ink)
}

#[test]
fn variable_width_strokes_of_heavy_letters_stay_within_the_tolerance_of_their_outlines() {
    for (name, d) in [("S", S), ("A", A), ("P", P), ("E", E)] {
        let (source, ink) = variable_width_ink(d, 0.5);
        let strays = strays(&source, &ink, 0.5);
        assert!(strays.is_empty(), "{name} departs from its outline at {strays:?}");
    }
}

#[test]
fn slanted_tapered_and_pointed_ends_run_on_to_the_outline() {
    for (name, d) in [("slanted", "M0,0 L90,0 L110,24 L20,24 Z"), ("tapered", "M0,20 L100,0 L100,50 L0,30 Z"), ("pointed", "M0,0 L100,20 L0,40 Z")] {
        let (source, ink) = variable_width_ink(d, 0.5);
        let strays = strays(&source, &ink, 0.6);
        assert!(strays.is_empty(), "the {name} shape departs from its outline at {strays:?}");
    }
}

#[test]
fn a_profile_keeps_few_points_of_a_heavy_letter() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = draw(&mut s, S);
    let out = s.execute(COMMAND, &json!({"ids":[id],"variableWidth":true})).unwrap();
    assert_eq!(out["count"], 1);
    let node = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
    let points = &node.appearance.stroke().unwrap().profile.as_ref().unwrap().points;
    assert!(points.iter().any(|p| (p.1 - p.2).abs() > 0.2), "a bend is wider on its outside");
    assert!(points.len() < 100, "{} points for a measured line of more than 1,000", points.len());
}

#[test]
fn a_one_cell_thick_rectangle_keeps_width_in_the_middle() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = draw(&mut s, "M20,20 H100 V20.25 H20 Z");
    let out = s.execute(COMMAND, &json!({"ids":[id],"tolerance":0.5,"variableWidth":true})).unwrap();
    assert_eq!(out["count"], 1);
    let node = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
    let stroke = node.appearance.stroke().unwrap();
    let (left, right) = stroke.profile.as_ref().unwrap().at(0.5);
    assert!((left + right) * stroke.width > 0.0);
}
