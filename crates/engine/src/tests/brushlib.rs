//! Brush libraries: the built-in libraries, saving a document's brushes as a library (User
//! Defined, or a file), reopening it and adding its brushes to another document (the patterns and
//! symbols their art uses along, one undo step, deduped, renamed on a clash, applied), other
//! documents' brushes, and files that can't be read.

use serde_json::{Value, json};
use vectorcraft_brush::BrushKind;
use vectorcraft_doc::{NodeId, NodeKind};

use crate::*;

include!("support/brushlib.rs");

/// Brush and symbol library saves report a native save error without writing a file.
#[test]
fn oversized_libraries_fail_before_writing() {
    let mut s = session();
    run(&mut s, "brush.addFromLibrary", json!({"library": "dry-media", "name": "Wax Crayon"}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "symbol.new", json!({"name": "Box"}));
    let dir = crate::tests_links::Folder::new("library-too-much-art");
    for (command, file) in [("brush.saveLibrary", "brushes.vectorcraft"), ("symbol.saveLibrary", "symbols.vectorcraft")] {
        let err = vectorcraft_format::with_save_node_budget(0, || s.execute(command, &json!({"path": dir.file(file)}))).unwrap_err();
        assert!(err.to_string().contains(&vectorcraft_format::FormatError::TooMuchArt.to_string()), "{command}: {err}");
        assert!(!dir.0.join(file).exists(), "{command}");
    }
}

/// Whether `p` lies inside the polygon through `pts` (even-odd ray cast).
fn inside(p: craft_geom::Point, pts: &[craft_geom::Point]) -> bool {
    let mut odd = false;
    for (i, a) in pts.iter().enumerate() {
        let b = pts[(i + 1) % pts.len()];
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y) {
            odd = !odd;
        }
    }
    odd
}

/// Dry Media: four art brushes of grainy dry marks (chalk, pencil, crayon, charcoal) with names
/// of their own. Each one's art is a bounded set of filled vector paths 100 pt long that takes the
/// stroke color as tints, with real even-odd gaps in the chalk and the crayon; it draws finite art
/// on curved and short paths, is the same every time it is made, and goes into a document in one
/// undo step, once, applied, and through a saved library unchanged.
#[test]
fn the_dry_media_library_holds_grainy_art_brushes_with_bounded_art() {
    use craft_geom::FillRule;
    use vectorcraft_brush::{ArtScale, Colorization};
    let mut s = session();
    let (info, lib) = cmd::brushlib::library(&s, "dry-media").unwrap();
    assert_eq!((info.name.as_str(), info.category, lib.name.as_str()), ("Dry Media", "builtIn", "Dry Media"));
    let names: Vec<String> = lib.brushes.iter().map(|b| b.name.clone()).collect();
    assert_eq!(names, ["Chalk Grain", "Graphite Pencil", "Wax Crayon", "Charcoal Dust"]);
    let mut total = 0;
    for (b, (height, gaps)) in lib.brushes.iter().zip([(8.0, true), (2.5, false), (6.0, true), (7.0, false)]) {
        let BrushKind::Art(a) = &b.kind else { panic!("{} is not an art brush", b.name) };
        assert_eq!((a.colorization, a.scale, a.width), (Colorization::Tints, ArtScale::Stretch, 100.0), "{}", b.name);
        let (mut paths, mut holes) = (0, 0);
        a.art.walk(&mut |n| match &n.kind {
            NodeKind::Path { path, .. } => {
                paths += 1;
                assert!(path.subpaths.iter().all(|sp| sp.closed && sp.anchors.len() >= 4), "{}", b.name);
            }
            NodeKind::Compound { children, rule } => {
                assert_eq!(*rule, FillRule::EvenOdd, "{}", b.name);
                // The gaps lie inside the band and apart from each other, so each one is a hole.
                let body = anchors(&[&*children[0]]);
                let boxes: Vec<craft_geom::Rect> = children[1..].iter().map(|c| c.path_data().unwrap().bounds().unwrap()).collect();
                for (i, c) in children[1..].iter().enumerate() {
                    assert!(anchors(&[&**c]).iter().all(|p| inside(*p, &body)), "{}: gap {i} leaves the band", b.name);
                    let r = boxes[i];
                    assert!(boxes[..i].iter().all(|o| r.x0 >= o.x1 || o.x0 >= r.x1 || r.y0 >= o.y1 || o.y0 >= r.y1), "{}: gap {i} overlaps", b.name);
                }
                holes += children.len() - 1;
            }
            NodeKind::Group { .. } => {}
            other => panic!("{}: unexpected {other:?}", b.name),
        });
        let pts = anchors(&[&a.art]);
        assert!(pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
        assert!(paths <= 80 && pts.len() <= 500, "{}: {paths} paths, {} anchors", b.name, pts.len());
        assert_eq!(holes > 0, gaps, "{}: {holes} gaps", b.name);
        let r = craft_geom::Rect::from_points(pts[0], pts[0]);
        let r = pts.iter().fold(r, |r, p| r.union_pt(*p));
        assert!(r.x0 >= 0.0 && r.x0 < 0.5 && r.x1 <= 100.0 && r.x1 > 99.5, "{}: {r:?}", b.name);
        assert!((r.height() - height).abs() <= height * 0.25 && r.y0 < 0.0 && r.y1 > 0.0, "{}: {r:?}", b.name);
        total += pts.len();
        // Finite art on a curve and on a 2 pt path.
        for (line, width) in [(vec![(0.0, 0.0), (60.0, -40.0), (140.0, 40.0), (200.0, 0.0)], 1.0), (vec![(0.0, 0.0), (2.0, 0.0)], 3.0)] {
            let mut bp = craft_geom::BezPath::new();
            bp.move_to(line[0]);
            if line.len() == 4 {
                bp.curve_to(line[1], line[2], line[3]);
            } else {
                bp.line_to(line[1]);
            }
            let stroke = vectorcraft_doc::StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), width);
            let pieces = vectorcraft_brush::stroke_pieces(&lib.doc, b, &bp, &stroke);
            let drawn = anchors(&pieces.iter().collect::<Vec<_>>());
            assert!(!drawn.is_empty() && drawn.iter().all(|p| p.x.is_finite() && p.y.is_finite()), "{} on {line:?}", b.name);
        }
    }
    assert!(total <= 1200, "{total} anchors");
    // Made again, the same bytes; the checksum pins them across runs and platforms.
    let bytes = serde_json::to_string(&cmd::brushlib::dry_media().brushes).unwrap();
    assert_eq!(bytes, serde_json::to_string(&lib.brushes).unwrap());
    let fnv = bytes.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    assert_eq!(fnv, 12_859_086_488_513_909_464, "the Dry Media art changed");
    // Names of their own: no default brush's, no other built-in library's.
    let defaults: Vec<&str> = vectorcraft_brush::defaults().iter().map(|b| b.name.as_str()).collect();
    let others: Vec<String> = cmd::brushlib::BUILTIN
        .iter()
        .filter(|b| b.id != "dry-media")
        .flat_map(|b| cmd::brushlib::library(&s, b.id).unwrap().1.brushes.iter().map(|x| x.name.clone()).collect::<Vec<_>>())
        .collect();
    assert!(names.iter().all(|n| !defaults.contains(&n.as_str()) && !others.contains(n)), "{names:?}");

    // Added and applied to a path in one undo step, which undo takes back.
    let path = run(&mut s, "shape.line", json!({"x1": 10, "y1": 10, "x2": 150, "y2": 60}))["id"].as_u64().unwrap();
    let stroke_brush = |s: &Session| doc(s).node(NodeId(path)).unwrap().appearance.stroke().and_then(|st| st.brush.clone());
    let before = (undo_len(&s), brushes(&s));
    let r = run(&mut s, "brush.addFromLibrary", json!({"library": "Dry Media", "name": "Wax Crayon", "apply": true, "ids": [path]}));
    assert_eq!((strs(&r["added"]), r["applied"].clone()), (vec!["Wax Crayon"], json!([path])));
    assert_eq!((undo_len(&s), stroke_brush(&s).as_deref()), (before.0 + 1, Some("Wax Crayon")));
    assert_eq!(&brush(&s, "Wax Crayon"), lib.brush("Wax Crayon").unwrap());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((brushes(&s), stroke_brush(&s)), (before.1.clone(), None));
    run(&mut s, "edit.redo", json!({}));
    // The rest in one more step; then nothing new to add.
    let r = run(&mut s, "brush.addFromLibrary", json!({"library": "dry-media"}));
    assert_eq!((strs(&r["added"]), strs(&r["existing"])), (vec!["Chalk Grain", "Graphite Pencil", "Charcoal Dust"], vec!["Wax Crayon"]));
    assert_eq!(undo_len(&s), before.0 + 2);
    assert_eq!(
        brushes(&s),
        [before.1.clone(), vec!["Wax Crayon".into(), "Chalk Grain".into(), "Graphite Pencil".into(), "Charcoal Dust".into()]].concat()
    );
    let r = run(&mut s, "brush.addFromLibrary", json!({"library": "dry-media"}));
    assert_eq!((strs(&r["added"]).len(), undo_len(&s)), (0, before.0 + 2));
    // Saved as a library and loaded back: the same brushes, in the document's order.
    let saved = run(&mut s, "brush.saveLibrary", json!({ "names": names, "name": "Dry" }));
    let b64 = saved["dataBase64"].as_str().unwrap().to_string();
    let r = run(&mut s, "brush.loadLibrary", json!({"dataBase64": b64, "name": "Dry.vectorcraft"}));
    let (_, reopened) = cmd::brushlib::library(&s, r["library"].as_str().unwrap()).unwrap();
    assert_eq!(reopened.len(), lib.len());
    for b in &lib.brushes {
        assert_eq!(reopened.brush(&b.name), Some(b), "{}", b.name);
    }
}
