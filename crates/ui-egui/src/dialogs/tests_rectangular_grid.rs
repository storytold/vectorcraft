//! Rectangular Grid click-to-size flow, from canvas dispatch through the hosted dialog.
//! All geometry here is original, synthetic test data. The host helpers below are shared by the
//! other Tool Options dialogs' tests.

use craft::ui::dialog::{HeldOk, OpenDialog, dialog_id};
use craft::ui::shell::WindowDialogs;
use craft_geom::{PathData, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::VectorcraftApp;

include!("../tests/support/dialogs/tests_rectangular_grid.rs");

/// Tool Options with a width the tool refuses is an error that keeps the dialog open and sets
/// nothing.
#[test]
fn rectangular_grid_tool_options_with_a_refused_width_stay_open() {
    let mut app = app();
    let before = app.session.tool_options_of(KIND);
    super::shapes::open_options(&mut app, KIND).unwrap();
    set(&mut app, "width", json!(0));
    let e = try_confirm(&mut app, KIND).unwrap_err();
    assert!(e.contains("`width`"), "{e}");
    assert!(is_open(&app, KIND));
    assert_eq!(app.session.tool_options_of(KIND), before);
}

/// Both grids' dialogs send their skews, their switch (`frame` / `compound`) and the fill; OK draws
/// with them and stores them.
#[test]
fn a_grid_dialog_sends_its_skews_switch_and_fill() {
    let at = Point::new(10.0, 20.0);
    for kind in [KIND, "polarGrid"] {
        let mut app = app();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        let (options, initial, edits) = if kind == KIND {
            (
                json!({"rowSkew": 100, "frame": false}),
                [("rowSkew", json!(100.0)), ("columnSkew", json!(0.0)), ("frame", json!(false)), ("fill", json!(false))],
                [
                    ("width", json!(100)),
                    ("height", json!(100)),
                    ("rows", json!(3)),
                    ("columns", json!(1)),
                    ("columnSkew", json!(-250)),
                    ("fill", json!(true)),
                ],
            )
        } else {
            (
                json!({"concentric": 3, "radial": 4, "radialSkew": 500}),
                [("concentricSkew", json!(0.0)), ("radialSkew", json!(500.0)), ("compound", json!(false)), ("fill", json!(false))],
                [
                    ("concentricSkew", json!(100)),
                    ("compound", json!(true)),
                    ("fill", json!(true)),
                    ("width", json!(100)),
                    ("height", json!(100)),
                    ("reference", json!(0)),
                ],
            )
        };
        app.run("tool.setOption", json!({"tool": kind, "values": options})).unwrap();
        if kind == KIND {
            click(&mut app, at);
        } else {
            super::shapes::open(&mut app, kind, Some(super::shapes::Click { at, alt: false }));
            assert!(is_open(&app, kind));
        }
        for (key, value) in initial {
            assert_eq!(field_of(&app, kind, key), value, "{kind} {key}");
        }
        for (key, value) in edits {
            set_of(&mut app, kind, key, value).unwrap();
        }
        let id = confirm_of(&mut app, kind);
        let doc = &app.session.doc().unwrap().doc;
        let children = doc.node(id).unwrap().children().unwrap();
        assert!(children.iter().all(|n| n.appearance.fill().is_some_and(|f| f.paint != vectorcraft_color::Paint::None)), "{kind}");
        if kind == KIND {
            let paths = paths(&app, id);
            // No frame: four sides, then the dividers, crowded toward the top (100 %: 1/16, 1/4 and 9/16 down).
            assert_eq!(paths.len(), 8);
            assert!(paths.iter().all(|p| !p.is_closed()));
            for (path, y) in paths[4..7].iter().zip([6.25, 25.0, 56.25]) {
                assert_path(path, &[Point::new(10.0, 20.0 + y), Point::new(110.0, 20.0 + y)], false);
            }
            let x = paths[7].subpaths[0].anchors[0].p.x;
            assert!(x > 10.0 && x < 30.0, "toward the left: {x}");
            let saved = json!({"rows": 3, "columns": 1, "rowSkew": 100.0, "columnSkew": -250.0, "frame": false, "fill": true, "width": 100.0, "height": 100.0, "reference": 0});
            assert_eq!(app.session.tool_options_of(KIND), saved);
            // A drag draws with the same options.
            pointer(&mut app, PointerKind::Down, Point::new(300.0, 300.0));
            pointer(&mut app, PointerKind::Drag, Point::new(400.0, 400.0));
            pointer(&mut app, PointerKind::Up, Point::new(400.0, 400.0));
            let dragged = app.session.doc().unwrap().selection.objects[0];
            assert_ne!(dragged, id);
            let doc = &app.session.doc().unwrap().doc;
            let offset = |id: NodeId| {
                doc.node(id).unwrap().children().unwrap().iter().map(|n| n.path_data().unwrap().subpaths[0].anchors[0].p).collect::<Vec<_>>()
            };
            for (a, b) in offset(id).iter().zip(offset(dragged)) {
                assert!((b.x - a.x - 290.0).abs() < 1e-9 && (b.y - a.y - 280.0).abs() < 1e-9, "{a:?} {b:?}");
            }
            let drawn = doc.node(dragged).unwrap().children().unwrap();
            assert_eq!(drawn.len(), 8);
            assert!(drawn.iter().all(|n| n.appearance.fill().is_some_and(|f| f.paint != vectorcraft_color::Paint::None)));
        } else {
            // Two rings under four radial dividers.
            assert_eq!(
                children.iter().map(|n| matches!(n.kind, NodeKind::Compound { .. })).collect::<Vec<_>>(),
                [true, true, false, false, false, false]
            );
            let widths: Vec<f64> = children[0].children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().width()).collect();
            assert!((widths[0] - 100.0).abs() < 1e-6 && (widths[1] - 93.75).abs() < 1e-6, "outward: {widths:?}");
            let tips: Vec<f64> = children[3..].iter().map(|n| n.path_data().unwrap().subpaths[0].anchors[1].p.x).collect();
            assert_eq!(tips.len(), 3);
            assert!(tips.iter().all(|x| *x > 60.0), "right of the top divider: {tips:?}");
            let saved = json!({
                "concentric": 3, "radial": 4, "concentricSkew": 100.0, "radialSkew": 500.0, "compound": true, "fill": true,
                "width": 100.0, "height": 100.0, "reference": 0,
            });
            assert_eq!(app.session.tool_options_of(kind), saved);
        }
    }
}
