//! The Liquify tools: their options (Brush Affects, Simplify, Use Pressure Pen, Show Brush Size),
//! Alt-drag brush sizing, holding still, what they leave alone and incremental strokes.

use craft_geom::PathData;
use serde_json::{Value, json};

use crate::*;

include!("support/liquify.rs");

// ---------- incremental strokes ----------

/// Every prefix of `pts` previewed in one interaction gives what the whole prefix gives at once.
fn previews_match_whole_strokes(params: Value, pts: &[Value], select: bool) {
    let setup = || {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
        let b = rect(&mut s, 330.0, 120.0, 120.0, 160.0);
        if select {
            s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        } else {
            s.execute("select.set", &json!({"ids": []})).unwrap();
        }
        (s, a, b)
    };
    let (mut live, a, b) = setup();
    live.begin_interaction("Liquify").unwrap();
    for k in 1..=pts.len() {
        let mut p = params.clone();
        p["points"] = json!(pts[..k]);
        let r = live.preview("object.liquify", &p).unwrap();
        let (mut whole, ..) = setup();
        let w = whole.execute("object.liquify", &p).unwrap();
        assert_eq!(r["ids"], w["ids"], "prefix {k}");
        assert_eq!((path(&live, a), path(&live, b)), (path(&whole, a), path(&whole, b)), "prefix {k} of {params}");
    }
    assert!(live.liquify_stroke.is_some(), "the drag goes on from the last preview");
    live.commit_interaction().unwrap();
}

#[test]
fn a_stroke_applied_as_it_grows_equals_the_whole_stroke() {
    let path_pts: Vec<Value> = (0..14).map(|i| json!([250 + i * 12, 130 + (i * 37) % 90])).collect();
    previews_match_whole_strokes(json!({"tool": "warp", "width": 70, "height": 50, "angle": 20, "intensity": 0.8}), &path_pts, false);
    previews_match_whole_strokes(json!({"tool": "crystallize", "width": 60, "height": 60, "complexity": 4}), &path_pts, true);
    // Holds (repeated points) and pressure.
    let mut held: Vec<Value> = path_pts.iter().take(5).cloned().collect();
    held.extend([json!([298, 200, 0.4]), json!([298, 200, 0.4]), json!([298, 200, 0.9]), json!([310, 210, 1])]);
    previews_match_whole_strokes(json!({"tool": "pucker", "usePressure": true}), &held, false);
    previews_match_whole_strokes(json!({"tool": "twirl", "rate": 120}), &held, true);
}
