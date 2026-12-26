//! Use Preview Bounds: the Transform panel values, the bounding box, Align and Distribute measure
//! visual bounds (strokes, geometry, projected 3D and raster effects included) when it is on.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_tools::{Cursor, Mods, PointerEvent, PointerKind};

use crate::*;

include!("support/previewbounds.rs");

#[test]
fn a_hover_checks_the_memo_as_often_however_many_objects_are_selected() {
    let checks = |objects: u32| {
        let mut s = session();
        for i in 0..objects {
            rect(&mut s, f64::from(i), 1.0, 0.0);
        }
        run(&mut s, "select.all", json!({}));
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        // Off the art, so the hover walks every selected object and finds no anchor or center.
        let hover = |s: &mut Session| {
            s.pointer(&PointerEvent::new(PointerKind::Move, 350.0, 350.0), v).unwrap();
            s.cursor(Point::new(350.0, 350.0), Mods::default(), v)
        };
        let _steady = steady_live_inputs();
        with_steady_reads(|| {
            hover(&mut s);
            let before = s.preview_memo.checks();
            hover(&mut s);
            s.preview_memo.checks() - before
        })
    };
    let few = checks(3);
    assert!(few > 0, "a hover asks the memo");
    assert_eq!(checks(60), few, "a check compares the whole selection: one per object is quadratic");
}

#[test]
fn hovering_over_an_unchanged_document_measures_nothing_again() {
    // A selected square with Offset Path 10, drawn from 90 to 210, with Use Preview Bounds and Smart
    // Guides on: the bounding box and the center Smart Guides label are measured once.
    let mut s = session();
    let id = offset_square(&mut s, 100.0);
    preview(&mut s, true);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let hover = |s: &mut Session, x: f64| {
        s.pointer(&PointerEvent::new(PointerKind::Move, x, 150.0), v).unwrap();
        s.cursor(Point::new(x, 150.0), Mods::default(), v)
    };
    let xs = [210.0, 150.0, 151.0, 180.0, 250.0];
    let _steady = steady_live_inputs();
    let (measured, again) = with_steady_reads(|| {
        for x in xs {
            hover(&mut s, x);
        }
        let measured = s.preview_memo.measurements();
        for x in xs {
            hover(&mut s, x);
        }
        (measured, s.preview_memo.measurements())
    });
    assert!(measured > 0, "the first hover measures");
    assert_eq!(again, measured, "hovering again measures nothing");
    assert_eq!(hover(&mut s, 210.0), Cursor::ResizeH, "the right edge of the offset shape");
    assert_ne!(hover(&mut s, 230.0), Cursor::ResizeH);

    // Offset Path 30 draws the square from 70 to 230: the box is measured again.
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"offset": 30}, "ids": [id.0], "item": null}));
    assert_eq!(hover(&mut s, 230.0), Cursor::ResizeH, "the right edge of the new offset shape");
    let measured_again = s.preview_memo.measurements();
    assert!(measured_again > measured);

    // Moved 50 pt to the right, the square is drawn from 120 to 280.
    run(&mut s, "object.move", json!({"dx": 50, "dy": 0}));
    assert_eq!(hover(&mut s, 280.0), Cursor::ResizeH, "the right edge of the moved offset shape");
    assert!(s.preview_memo.measurements() > measured_again);
}

#[test]
fn transform_review_unrelated_global_edit_skips_resize_trial_refreshes() {
    for mixed in [false, true] {
        let mut s = session();
        let port = rect(&mut s, 91.0, 9.0, 0.0);
        let aligned = rect(&mut s, 101.0, 9.0, 0.0);
        run(&mut s, "object.setPixelAligned", json!({"id": aligned.0}));
        let wire = run(&mut s, "connector.create", json!({"start": {"object": port.0, "port": "right"}, "end": [105, 165]}))["id"].clone();
        let line = mixed.then(|| run(&mut s, "path.create", json!({"d": "M105 110 L180 180"}))["id"].clone());
        run(&mut s, "select.set", json!({"ids": [aligned.0]}));
        assert_eq!(run(&mut s, "select.globalEdit", json!({"appearance": false, "size": true}))["count"], 2);
        for related in [false, true] {
            let ids = if related { json!([wire, port.0]) } else { json!([wire]) };
            run(&mut s, "select.set", json!({"ids": ids}));
            if let Some(line) = &line {
                run(&mut s, "select.anchors", json!({"id": line, "anchors": [[0, 0]], "mode": "add"}));
            }
            let before = crate::session::snap_candidate_refreshes();
            s.begin_interaction("Resize").unwrap();
            s.preview("object.setBounds", &json!({"basis": "page", "reference": 0, "x": 103.0, "width": 11.4})).unwrap();
            let refreshed = crate::session::snap_candidate_refreshes() > before;
            assert_eq!(refreshed, related, "mixed={mixed}, related={related}");
            s.cancel_interaction().unwrap();
        }
    }
}
