//! `appearance.setNewArt`, `livePaint.fill` and `livePaint.strokeEdge` take a pattern by name with
//! `pattern` and place it with `patternMatrix`, as `paint.setFill` does.

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, NodeId};
use vectorcraft_engine::{Session, check_keys, find_command};

const MATRIX: [f64; 6] = [0.0, 2.0, -2.0, 0.0, 5.0, 7.0];

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn rect(s: &mut Session, x: f64, y: f64, size: f64) -> NodeId {
    let r = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": size, "height": size}));
    NodeId(r["id"].as_u64().unwrap())
}

/// A document with a pattern "Dots", made from a square that stays at the top left.
fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let tile = rect(&mut s, 0.0, 0.0, 10.0);
    run(&mut s, "object.pattern.make", json!({"ids": [tile.0], "name": "Dots", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.none", json!({}));
    s
}

/// A Live Paint group of two overlapping squares: (275, 250) is in the face they share, and
/// (300, 250) is on the edge at its right.
fn live(s: &mut Session) -> NodeId {
    let ids = [rect(s, 200.0, 200.0, 100.0).0, rect(s, 250.0, 200.0, 100.0).0];
    let g = NodeId(run(s, "livePaint.make", json!({"ids": ids}))["id"].as_u64().unwrap());
    run(s, "select.none", json!({}));
    g
}

fn look(s: &Session, id: NodeId) -> Appearance {
    (*s.doc().unwrap().doc.node(id).unwrap().appearance).clone()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn dots(xf: Affine) -> Paint {
    Paint::Pattern { pattern: "Dots".into(), xf }
}

#[test]
fn the_next_object_takes_the_pattern_new_art_names() {
    let mut s = session();
    let picked = rect(&mut s, 400.0, 400.0, 50.0);
    run(&mut s, "select.set", json!({"ids": [picked.0]}));
    let (was, steps) = (look(&s, picked), undo_len(&s));
    let paints = json!({"fill": {"pattern": "Dots", "patternMatrix": MATRIX}, "stroke": {"pattern": "Dots", "none": false, "color": null}});
    assert_eq!(run(&mut s, "appearance.setNewArt", paints.clone()), json!({"changed": true}));
    assert_eq!(run(&mut s, "appearance.setNewArt", paints), json!({"changed": false}), "the same paints again");
    assert_eq!((look(&s, picked), undo_len(&s)), (was, steps), "the selected art and the history stay");

    run(&mut s, "select.none", json!({}));
    let drawn = rect(&mut s, 200.0, 200.0, 100.0);
    let new = look(&s, drawn);
    assert_eq!((new.fill_paint(), new.stroke_paint()), (dots(Affine::new(MATRIX)), dots(Affine::IDENTITY)));
}

#[test]
fn a_live_paint_face_and_edge_take_a_pattern_by_name() {
    let mut s = session();
    let g = live(&mut s);
    let (placed, plain) = (dots(Affine::new(MATRIX)), dots(Affine::IDENTITY));
    let fill = json!({"group": g.0, "point": [275, 250], "pattern": "Dots", "patternMatrix": MATRIX});
    let edge = json!({"group": g.0, "point": [300, 250], "width": 3, "pattern": "Dots", "patternMatrix": MATRIX});
    let mut painted = vec![];
    for (cmd, part, params) in [("livePaint.fill", "face", fill), ("livePaint.strokeEdge", "edge", edge)] {
        let text = find_command(cmd).unwrap().params;
        check_keys(cmd, text, &params).unwrap_or_else(|e| panic!("the parameter text of {cmd} lists the keys: {e}"));
        check_keys(cmd, text, &json!({"gradient": {}})).unwrap_or_else(|e| panic!("the parameter text of {cmd} lists a gradient: {e}"));

        let steps = undo_len(&s);
        let id = NodeId(run(&mut s, cmd, params.clone())[part].as_u64().unwrap());
        let paint = |s: &Session| if part == "face" { look(s, id).fill_paint() } else { look(s, id).stroke_paint() };
        assert_eq!((paint(&s), undo_len(&s)), (placed.clone(), steps + 1), "{cmd}: one undo step");
        run(&mut s, cmd, params.clone());
        assert_eq!(undo_len(&s), steps + 1, "{cmd}: the paint it already has records nothing");
        run(&mut s, "edit.undo", json!({}));
        assert!(!matches!(paint(&s), Paint::Pattern { .. }), "{cmd}: undo");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(paint(&s), placed, "{cmd}: redo");

        // Without a matrix the pattern goes to the identity, whatever the placement it replaces.
        let mut unplaced = params.clone();
        unplaced.as_object_mut().unwrap().remove("patternMatrix");
        run(&mut s, cmd, unplaced);
        assert_eq!(paint(&s), plain, "{cmd}: no matrix");
        run(&mut s, cmd, params);
        painted.push(id);
    }

    let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let saved = vectorcraft_format::load(&bytes).unwrap();
    run(&mut s, "livePaint.expand", json!({"id": g.0}));
    for doc in [&saved, &*s.doc().unwrap().doc] {
        let (face, edge) = (doc.node(painted[0]).unwrap(), doc.node(painted[1]).unwrap());
        assert_eq!((face.appearance.fill_paint(), edge.appearance.stroke_paint()), (placed.clone(), placed.clone()));
    }
}

/// Each command refuses a pattern the document does not have, one next to another paint or a tint,
/// and a matrix that is bad or has no pattern, and changes nothing.
#[test]
fn a_bad_pattern_is_refused_with_nothing_changed() {
    let mut s = session();
    let g = live(&mut s);
    let bad_matrix = "`patternMatrix` must be [a, b, c, d, e, f]";
    let cases = [
        (json!({"pattern": 5}), "`pattern` must be a string"),
        (json!({"pattern": "Missing"}), "no pattern `Missing`"),
        (json!({"pattern": "Dots", "color": "#ff0000"}), "give `color` or `pattern`, not both"),
        (json!({"pattern": "Dots", "swatch": "Dots"}), "give `swatch` or `pattern`, not both"),
        (json!({"pattern": "Dots", "gradient": {"angle": 0}}), "give `gradient` or `pattern`, not both"),
        (json!({"pattern": "Dots", "none": true}), "give `none` or `pattern`, not both"),
        (json!({"pattern": "Dots", "tint": 50}), "`tint`"),
        (json!({"patternMatrix": MATRIX, "color": "#ff0000"}), "`patternMatrix` goes with a `pattern`"),
        (json!({"pattern": "Dots", "patternMatrix": [1, 0, 0, 1, 0]}), bad_matrix),
        (json!({"pattern": "Dots", "patternMatrix": [1, 1, 1, 1, 0, 0]}), bad_matrix),
    ];
    let commands = [
        ("appearance.setNewArt", None),
        ("livePaint.fill", Some(json!({"group": g.0, "point": [275, 250]}))),
        ("livePaint.strokeEdge", Some(json!({"group": g.0, "point": [300, 250]}))),
    ];
    let before = (s.doc().unwrap().doc.clone(), s.new_art(), undo_len(&s));
    for (cmd, target) in &commands {
        for (paint, why) in &cases {
            let params = match target {
                None => json!({"fill": paint}),
                Some(target) => {
                    let mut p = target.clone();
                    p.as_object_mut().unwrap().extend(paint.as_object().unwrap().clone());
                    p
                }
            };
            let e = s.execute(cmd, &params).unwrap_err().to_string();
            assert!(e.contains(why), "{cmd} {params}: {e}");
            assert!((s.doc().unwrap().doc.clone(), s.new_art(), undo_len(&s)) == before, "{cmd} {params} changed something");
        }
    }
}

/// Every command that paints art refuses `pattern` next to a color, a gradient, none, a swatch, or a tint, among
/// its own parameters or in its `fill` or `stroke`, and changes nothing.
#[test]
fn a_pattern_next_to_another_paint_is_refused_by_the_commands_that_paint_art() {
    let mut s = session();
    let r = rect(&mut s, 200.0, 200.0, 100.0);
    let parts = [rect(&mut s, 400.0, 200.0, 40.0).0, rect(&mut s, 460.0, 200.0, 40.0).0];
    let instance = run(&mut s, "symbol.new", json!({"name": "Pair", "ids": parts, "type": "dynamic"}))["id"].clone();
    let g = live(&mut s);
    let object = json!({"ids": [r.0]});
    let part = json!({"id": instance, "path": [0]});
    let area = json!({"ids": [r.0], "point": [250, 250]});
    let commands = [
        ("paint.setFill", object.clone(), None),
        ("paint.setStroke", object, None),
        ("appearance.setItem", json!({"ids": [r.0], "index": 0}), None),
        ("livePaint.fill", json!({"group": g.0, "point": [275, 250]}), None),
        ("appearance.setNewArt", json!({}), Some("fill")),
        ("appearance.setNewArt", json!({}), Some("stroke")),
        ("symbol.instance.setAppearance", part.clone(), Some("fill")),
        ("symbol.instance.setAppearance", part, Some("stroke")),
        ("shapeBuilder.merge", json!({"ids": [r.0], "points": [[250, 250]]}), Some("fill")),
        ("shapeBuilder.copyRegion", area.clone(), Some("fill")),
        ("shapeBuilder.copyRegion", area, Some("stroke")),
    ];
    let cases = [
        ("color", json!("#ff0000"), "give `color` or `pattern`, not both"),
        ("gradient", json!({"angle": 0}), "give `gradient` or `pattern`, not both"),
        ("none", json!(true), "give `none` or `pattern`, not both"),
        ("swatch", json!("Dots"), "give `swatch` or `pattern`, not both"),
        ("tint", json!(50), "`tint`"),
    ];
    let before = (s.doc().unwrap().doc.clone(), s.new_art(), undo_len(&s));
    for (cmd, target, inside) in &commands {
        for (key, value, why) in &cases {
            let mut p = target.clone();
            let paint = match inside {
                None => &mut p,
                Some(part) => &mut p[*part],
            };
            paint["pattern"] = json!("Dots");
            paint[*key] = value.clone();
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains(why), "{cmd} {p}: {e}");
            assert!((s.doc().unwrap().doc.clone(), s.new_art(), undo_len(&s)) == before, "{cmd} {p} changed something");
        }
    }
}

/// `swatch.new` and `swatch.edit` use the `pattern` and leave the paint given next to it unused.
#[test]
fn the_swatch_commands_use_the_pattern_before_another_paint() {
    let mut s = session();
    let bar = rect(&mut s, 0.0, 100.0, 10.0);
    run(&mut s, "object.pattern.make", json!({"ids": [bar.0], "name": "Bars", "width": 20, "height": 20, "edit": false}));
    let bars = Paint::Pattern { pattern: "Bars".into(), xf: Affine::IDENTITY };
    let stored = |s: &Session, name: &str| s.doc().unwrap().doc.swatch(name).unwrap().paint.clone();
    for (key, value) in [("color", json!("#ff0000")), ("swatch", json!("Dots")), ("gradient", json!({"angle": 0})), ("none", json!(true))] {
        let made = run(&mut s, "swatch.new", json!({"name": "Made", "pattern": "Bars", key: value}));
        assert_eq!(stored(&s, made["name"].as_str().unwrap()), bars, "swatch.new with {key}");

        assert_eq!(stored(&s, "Dots"), dots(Affine::IDENTITY), "before swatch.edit with {key}");
        run(&mut s, "swatch.edit", json!({"name": "Dots", "paint": {"pattern": "Bars", key: value}}));
        assert_eq!(stored(&s, "Dots"), bars, "swatch.edit with {key}");
        run(&mut s, "edit.undo", json!({}));
    }
}
