use super::*;
use craft::ui::dialog::DialogId;
use vectorcraft_engine::Session;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

#[test]
fn changing_one_tip_component_preserves_the_other_fractional_tool_setting() {
    use crate::tests::panel_harness::Panel;
    use egui::{Key, Modifiers};

    for tool in ["eraser", "blobBrush"] {
        for component in ["none", "angle", "roundness"] {
            for save in [false, true] {
                let mut app = app();
                app.run("tool.setOption", json!({"tool": tool, "values": {"angle": 17.25, "roundness": 25.5}})).unwrap();
                let original = app.session.tool_options_of(tool);
                assert_eq!(original["angle"], 17.25);
                assert_eq!(original["roundness"], 25.5);
                let document = app.session.active().unwrap().doc.clone();
                let revision = app.session.active().unwrap().revision;
                let undo = app.session.active().unwrap().history.undo.len();
                let mut panel = Panel::new(app, crate::tests::picks::dialogs);
                panel.room(egui::vec2(1000.0, 1200.0));
                crate::toolbar::open_options(&mut panel.app(), tool).unwrap();
                panel.frame();
                let mut expected = original.clone();
                if component != "none" {
                    // Focus is an actual accessibility action. A disc click would itself edit the tip.
                    panel.focus("Tip");
                    assert!(panel.focused("Tip"));
                    if component == "angle" {
                        panel.key(Key::ArrowRight, Modifiers::NONE);
                        expected["angle"] = json!(18.0);
                    } else {
                        panel.key(Key::ArrowUp, Modifiers::ALT);
                        expected["roundness"] = json!(27.0);
                    }
                }
                let draft = panel.app().dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().unwrap().fields().clone());
                assert_eq!(draft.number("angle"), expected["angle"].as_f64());
                assert_eq!(draft.number("roundness"), expected["roundness"].as_f64(), "editing one component must not round its untouched partner");
                assert_eq!(panel.app().session.tool_options_of(tool), original, "the tool changes only on OK");
                panel.click(if save { "OK" } else { "Cancel" });
                panel.frame();
                panel.frame();
                assert!(!panel.app().dialogs().unwrap().with(|host| host.is_open::<HostedParamDialog>()));
                assert_eq!(panel.app().session.tool_options_of(tool), if save { expected } else { original });
                assert_eq!(panel.app().session.active().unwrap().doc, document);
                assert_eq!(panel.app().session.active().unwrap().revision, revision);
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            }
        }
    }
}

/// The id of the open dialog `key`.
fn open_id(app: &VectorcraftApp, key: &str) -> DialogId {
    app.dialogs()
        .expect("a window")
        .with(|host| host.open_dialogs().into_iter().find(|d| d.key.as_deref() == Some(key)).map(|d| d.id))
        .unwrap_or_else(|| panic!("`{key}` is open"))
}

/// Opens `tool`'s Tool Options as the user does, sets `fields` through the open dialog, presses OK and lets the
/// held answer through.
fn set_through_dialog(app: &mut VectorcraftApp, tool: &str, fields: &[(&str, Value)]) {
    let key = app.run("tool.options", json!({"tool": tool})).unwrap()["dialog"].as_str().unwrap().to_owned();
    let (ctx, id) = (app.ui_ctx.clone().expect("a window"), open_id(app, &key));
    let host = app.dialogs().expect("a window");
    for (field, value) in fields {
        host.with(|host| host.set_json_field(&ctx, id, field, value.clone())).unwrap();
    }
    // The frames after OK take the held answer and close the dialog, before the next open.
    assert!(crate::dialogs::tests::confirm(app), "{tool}: OK closes the dialog");
}

#[test]
fn the_fidelity_keys_step_finely_at_the_low_end() {
    let up: Vec<f64> = std::iter::successors(Some(0.01), |&v| Some(fidelity_step(v, 1.0))).take(21).collect();
    assert_eq!(up, [0.01, 0.02, 0.03, 0.04, 0.05, 0.06, 0.07, 0.08, 0.09, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 2.0, 3.0]);
    // Down retraces the same steps.
    let down: Vec<f64> = std::iter::successors(Some(3.0), |&v| Some(fidelity_step(v, -1.0))).take(21).collect();
    assert_eq!(down, up.iter().rev().copied().collect::<Vec<_>>());
    // Ten steps at once (Shift) multiply or divide by ten.
    assert_eq!((fidelity_step(0.01, 10.0), fidelity_step(0.1, 10.0), fidelity_step(1.0, 10.0)), (0.1, 1.0, 10.0));
    assert_eq!((fidelity_step(10.0, -10.0), fidelity_step(1.0, -10.0), fidelity_step(0.1, -10.0), fidelity_step(0.03, 10.0)), (1.0, 0.1, 0.01, 0.3));
    // A value between steps goes to the next one in its direction.
    assert_eq!((fidelity_step(0.035, 1.0), fidelity_step(0.035, -1.0), fidelity_step(1.5, 1.0), fidelity_step(1.5, -1.0)), (0.04, 0.03, 2.0, 1.0));
}

/// Smooth Tool Options shows Smoothness under Fidelity, at 50% until it is set, and OK sets it from 0% to 100%; a
/// Smoothness past 100% is refused and sets nothing. The other freehand tools have no Smoothness.
#[test]
fn smooth_tool_options_set_the_smoothness() {
    let mut app = app();
    let smooth = app.session.tool_options_of("smooth");
    assert_eq!(smooth["smoothness"], json!(50.0));
    let present: Vec<&str> = KEYS.iter().copied().filter(|key| smooth.get(*key).is_some()).collect();
    let keys: Vec<String> = params("smooth", &present).iter().map(|p| p.key.to_string()).collect();
    let (fidelity, smoothness) = (keys.iter().position(|k| k == "fidelity"), keys.iter().position(|k| k == "smoothness"));
    assert!(fidelity.is_some() && fidelity < smoothness, "{keys:?}");
    for value in [30.0, 0.0, 100.0] {
        set_through_dialog(&mut app, "smooth", &[("smoothness", json!(value))]);
        assert_eq!(app.session.tool_options_of("smooth")["smoothness"], json!(value));
    }
    let key = app.run("tool.options", json!({"tool": "smooth"})).unwrap()["dialog"].as_str().unwrap().to_owned();
    let (ctx, id) = (app.ui_ctx.clone().expect("a window"), open_id(&app, &key));
    let host = app.dialogs().expect("a window");
    assert!(host.with(|host| host.set_json_field(&ctx, id, "smoothness", json!(120))).is_err(), "120% is refused");
    host.with(|host| host.cancel_by_id(&ctx, id));
    assert_eq!(app.session.tool_options_of("smooth")["smoothness"], json!(100.0));
    for tool in ["pencil", "paintbrush", "blobBrush", "eraser"] {
        assert!(app.session.tool_options_of(tool).get("smoothness").is_none(), "{tool}");
    }
}

/// Paintbrush Tool Options opens on the `paintbrushClickDrawsDot` preference and OK stores it, not as a tool option;
/// Cancel leaves it as it was. The other freehand tools have no such row.
#[test]
fn paintbrush_tool_options_show_and_store_click_draws_a_dot() {
    let mut app = app();
    let field = |app: &VectorcraftApp| app.dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().unwrap().fields().bool(CLICK_DOT));
    let key = app.run("tool.options", json!({"tool": "paintbrush"})).unwrap()["dialog"].as_str().unwrap().to_owned();
    assert_eq!(field(&app), Some(false));
    let (ctx, id) = (app.ui_ctx.clone().expect("a window"), open_id(&app, &key));
    app.dialogs().unwrap().with(|host| {
        host.set_json_field(&ctx, id, CLICK_DOT, json!(true)).unwrap();
        host.cancel_by_id(&ctx, id);
    });
    assert!(!app.session.prefs.paintbrush_click_draws_dot);

    set_through_dialog(&mut app, "paintbrush", &[(CLICK_DOT, json!(true))]);
    assert!(app.session.prefs.paintbrush_click_draws_dot);
    assert!(app.session.tool_options_of("paintbrush").get(CLICK_DOT).is_none());
    app.run("tool.options", json!({"tool": "paintbrush"})).unwrap();
    assert_eq!(field(&app), Some(true));

    // Left alone in the dialog, the switch follows a value the preference was given meanwhile, and OK keeps it.
    app.run("prefs.set", json!({"key": "paintbrushClickDrawsDot", "value": false})).unwrap();
    crate::dialogs::host::sync(&mut app);
    let id = open_id(&app, &key);
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, "fidelity", json!(3.0))).unwrap();
    assert_eq!(field(&app), Some(false));
    assert!(crate::dialogs::tests::confirm(&mut app));
    assert!(!app.session.prefs.paintbrush_click_draws_dot);
    for tool in ["pencil", "smooth", "blobBrush", "eraser"] {
        assert!(params(tool, &KEYS).iter().all(|row| row.key != CLICK_DOT), "{tool}");
    }
}

/// Each tool's dialog, opened as the user opens it, stores the values set in it as the tool's options: the field
/// keys, the units (Liquify's percent is a fraction) and the companion keys of the variation rows.
#[test]
fn ok_sets_each_tools_options() {
    let mut app = app();
    let layers = app.session.doc().unwrap().doc.layers.clone();
    let circle = vectorcraft_tools::circle::ID;
    let arc = vectorcraft_tools::three_point_arc::ID;
    let curvature = vectorcraft_tools::curvature_circle::ID;
    // The tool opened, the fields set, the tool whose options are read, and the options expected there.
    let rows: Vec<(&str, Value, &str, Value)> = vec![
        (
            "pencil",
            json!({"fidelity": 6.5, "fill": true, "altSmooth": true, "closeWithin": 0, "editWithin": 20, "liveFit": false}),
            "pencil",
            json!({"fidelity": 6.5, "fill": true, "altSmooth": true, "closeWithin": 0.0, "editWithin": 20.0, "liveFit": false}),
        ),
        ("paintbrush", json!({"fidelity": 3, "keepSelected": false}), "paintbrush", json!({"fidelity": 3.0, "keepSelected": false})),
        ("smooth", json!({"fidelity": 5, "smoothness": 75}), "smooth", json!({"fidelity": 5.0, "smoothness": 75.0})),
        (
            "blobBrush",
            json!({"angle": 45, "roundness": 0, "sizeMode": "pressure", "sizeVariation": 6, "fidelity": 0.01, "keepSelected": true, "mergeOnlySelection": true}),
            "blobBrush",
            json!({"angle": 45.0, "roundness": 0.0, "sizeMode": "pressure", "sizeVariation": 6.0, "fidelity": 0.01, "keepSelected": true, "mergeOnlySelection": true}),
        ),
        (
            "eraser",
            json!({"angle": 90, "roundness": 25, "size": 20, "angleMode": "bearing", "angleVariation": 30, "roundnessMode": "random",
                   "roundnessVariation": 20, "sizeMode": "rotation", "sizeVariation": 5}),
            "eraser",
            json!({"angle": 90.0, "roundness": 25.0, "size": 20.0, "angleMode": "bearing", "angleVariation": 30.0, "roundnessMode": "random",
                   "roundnessVariation": 20.0, "sizeMode": "rotation", "sizeVariation": 5.0}),
        ),
        (
            circle,
            json!({"radii": false, "standardAnchors": false, "dragThird": false, "color": "magenta"}),
            circle,
            json!({"radii": false, "standardAnchors": false, "dragThird": false, "color": "magenta"}),
        ),
        (
            curvature,
            json!({"snapTolerance": 8, "annotateRadius": false, "standardAnchors": false}),
            curvature,
            json!({"snapTolerance": 8.0, "snapWithoutGuides": true, "annotateRadius": false, "standardAnchors": false, "constantRadius": true}),
        ),
        (arc, json!({"direction": true}), arc, json!({"direction": true})),
        ("objectsOnPath", json!({"pivot": 7, "rotate": 30}), "objectsOnPath", json!({"pivot": 7, "rotate": 30.0})),
        (
            "twirl",
            json!({"width": 80, "intensity": 30, "rate": -120, "simplifyOn": false, "showBrush": false}),
            "twirl",
            json!({"width": 80.0, "intensity": 0.3, "rate": -120.0, "simplifyOn": false, "showBrush": false}),
        ),
        // One brush serves the eight Symbolism tools. Each tool's dialog takes the rows that tool shows and enables
        // (od.OD4): the Sprayer's own options in its dialog, Intensity, Method, pressure and the Sizer's own in the
        // Sizer's.
        (
            "symbolSprayer",
            json!({"diameter": 120, "density": 2, "showBrush": false, "sprayStain": "userDefined", "spraySpin": "userDefined"}),
            "symbolScreener",
            json!({"diameter": 120.0, "density": 2.0, "showBrush": false, "sprayStain": "userDefined", "spraySpin": "userDefined"}),
        ),
        (
            "symbolSizer",
            json!({"intensity": 9, "method": "random", "usePressure": true, "proportional": false, "affectsDensity": true}),
            "symbolScreener",
            json!({"diameter": 120.0, "intensity": 9.0, "density": 2.0, "method": "random", "usePressure": true, "showBrush": false,
                   "sprayStain": "userDefined", "spraySpin": "userDefined", "proportional": false, "affectsDensity": true}),
        ),
        ("flare", json!({"rays": 4, "ringsOn": false, "growth": 80}), "flare", json!({"rays": 4.0, "ringsOn": false, "growth": 80.0})),
    ];
    for (tool, set, read, expected) in rows {
        let set: Vec<(&str, Value)> = set.as_object().unwrap().iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        set_through_dialog(&mut app, tool, &set);
        let options = app.session.tool_options_of(read);
        for (key, want) in expected.as_object().unwrap() {
            let got = &options[key.as_str()];
            let same = match (got.as_f64(), want.as_f64()) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                _ => got == want,
            };
            assert!(same, "{tool}: `{key}` is {got}, expected {want}");
        }
    }
    assert_eq!(app.session.doc().unwrap().doc.layers, layers, "OK from a toolbar draws nothing");
}

/// Live curve fitting (the Pencil's, on by default): on, the path shown while a stroke is
/// drawn is fitted; off, it joins the stroke's points with straight segments, and the release
/// fits it as with the option on.
#[test]
fn live_curve_fitting_off_shows_the_points_until_the_release_fits_them() {
    let mut app = app();
    // The window's first frames fit the view, as the dialog's frames below would: the Pencil's Fidelity is in screen
    // pixels, so both strokes are drawn at one zoom.
    crate::dialogs::tests::frame(&mut app, vec![]);
    crate::dialogs::tests::frame(&mut app, vec![]);
    // The anchors of the newest path while a wave around height `y0` is drawn and after the
    // release, with nothing selected (a stroke starting at the end of a selected path would
    // continue it).
    let draw = |app: &mut VectorcraftApp, y0: f64| {
        app.run("select.set", json!({"ids": []})).unwrap();
        app.select_tool("pencil");
        let view = app.view_info();
        let pts: Vec<_> = (0..=40).map(|i| (20.0 + i as f64 * 8.0, y0 + 30.0 * (i as f64 * 0.25).sin())).collect();
        let pointer = |kind, (x, y)| vectorcraft_tools::PointerEvent::new(kind, x, y);
        let newest = |app: &VectorcraftApp| {
            let doc = &app.session.doc().unwrap().doc;
            doc.layers[0].children().unwrap().last().unwrap().path_data().unwrap().subpaths[0].anchors.to_vec()
        };
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Down, pts[0]), view);
        for p in &pts[1..] {
            crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Drag, *p), view);
        }
        let drawing = newest(app);
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Up, pts[40]), view);
        (drawing, newest(app))
    };
    let corners = |anchors: &[craft_geom::Anchor]| anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p);
    // On by default.
    assert_eq!(app.session.tool_options_of("pencil")["liveFit"].as_bool(), Some(true));
    let (drawing, on) = draw(&mut app, 100.0);
    assert!(!corners(&drawing) && drawing.len() < 20, "fitted while drawn: {} anchors", drawing.len());
    // Off: the points while the stroke is drawn, fitted at the release.
    set_through_dialog(&mut app, "pencil", &[("liveFit", json!(false))]);
    app.select_tool("selection");
    assert_eq!(app.session.tool_options_of("pencil")["liveFit"].as_bool(), Some(false), "it lasts while another tool is chosen");
    let (drawing, off) = draw(&mut app, 200.0);
    assert!(corners(&drawing) && drawing.len() > 30, "the points while drawn: {} anchors", drawing.len());
    assert_eq!(off.len(), on.len(), "the release fits the stroke as with the option on");
    assert!(off.iter().zip(&on).all(|(a, b)| (a.p.x - b.p.x).abs() < 1e-9 && (a.p.y - b.p.y - 100.0).abs() < 1e-9), "{off:?}");
    assert!(app.session.tool_options_of("paintbrush").get("liveFit").is_none());
}

#[test]
fn a_new_fidelity_changes_what_the_pencil_draws() {
    let mut app = app();
    // The anchors of a wave drawn around height `y0`, with nothing selected (a stroke starting
    // at the end of a selected path would continue it).
    let anchors = |app: &mut VectorcraftApp, y0: f64| {
        app.run("select.set", json!({"ids": []})).unwrap();
        app.select_tool("pencil");
        let view = app.view_info();
        let pts: Vec<_> = (0..=40).map(|i| (20.0 + i as f64 * 8.0, y0 + 30.0 * (i as f64 * 0.25).sin())).collect();
        let pointer = |kind, (x, y)| vectorcraft_tools::PointerEvent::new(kind, x, y);
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Down, pts[0]), view);
        for p in &pts[1..] {
            crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Drag, *p), view);
        }
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Up, pts[40]), view);
        let doc = &app.session.doc().unwrap().doc;
        doc.layers[0].children().unwrap().last().unwrap().path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>())
    };
    let precise = anchors(&mut app, 100.0);
    set_through_dialog(&mut app, "pencil", &[("fidelity", json!(12))]);
    let smooth = anchors(&mut app, 200.0);
    assert!(smooth < precise, "{smooth} anchors at fidelity 12, {precise} at the default");
}

/// The Blob Brush's Fidelity, set in its Tool Options, changes the shape its strokes paint: at
/// 0.01 pt the brush follows a stroke's jitter, and at the default 1.5 pt it smooths it away.
#[test]
fn a_new_fidelity_changes_what_the_blob_brush_draws() {
    let mut app = app();
    // The anchors of the blob a jittery wave paints around height `y0`.
    let anchors = |app: &mut VectorcraftApp, y0: f64| {
        app.select_tool("blobBrush");
        let view = app.view_info();
        let jitter = |i: i32| if i % 2 == 0 { 1.0 } else { -1.0 };
        let pts: Vec<_> = (0..=40).map(|i| (20.0 + f64::from(i) * 8.0, y0 + 30.0 * (f64::from(i) * 0.25).sin() + jitter(i))).collect();
        let pointer = |kind, (x, y)| vectorcraft_tools::PointerEvent::new(kind, x, y);
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Down, pts[0]), view);
        for p in &pts[1..] {
            crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Drag, *p), view);
        }
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Up, pts[40]), view);
        let doc = &app.session.doc().unwrap().doc;
        doc.layers[0].children().unwrap().last().unwrap().path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>())
    };
    assert_eq!(app.session.tool_options_of("blobBrush")["fidelity"].as_f64(), Some(1.5));
    let smooth = anchors(&mut app, 100.0);
    set_through_dialog(&mut app, "blobBrush", &[("fidelity", json!(0.01))]);
    app.select_tool("selection");
    assert_eq!(app.session.tool_options_of("blobBrush")["fidelity"].as_f64(), Some(0.01), "it lasts while another tool is chosen");
    let precise = anchors(&mut app, 200.0);
    assert!(smooth > 0 && smooth < precise, "{smooth} anchors at the default, {precise} at fidelity 0.01");
}

#[test]
fn the_new_path_is_selected_only_with_keep_selected_on() {
    let mut app = app();
    // A stroke of `tool` along height `y0`; the ids selected afterwards and the new path's id.
    let stroke = |app: &mut VectorcraftApp, tool: &str, y0: f64| {
        app.select_tool(tool);
        let view = app.view_info();
        let pointer = |kind, x| vectorcraft_tools::PointerEvent::new(kind, x, y0);
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Down, 20.0), view);
        for x in [60.0, 100.0, 140.0] {
            crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Drag, x), view);
        }
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Up, 180.0), view);
        let st = app.session.doc().unwrap();
        (st.selection.objects.clone(), st.doc.layers[0].children().unwrap().last().unwrap().id)
    };
    for tool in ["pencil", "paintbrush"] {
        app.run("select.set", json!({"ids": []})).unwrap();
        // On by default: the new path is selected.
        assert_eq!(app.session.tool_options_of(tool)["keepSelected"].as_bool(), Some(true), "{tool}");
        let (selected, id) = stroke(&mut app, tool, 100.0);
        assert_eq!(selected, vec![id], "{tool}");
        // Off: the next stroke leaves nothing selected, the earlier path included (#5752).
        set_through_dialog(&mut app, tool, &[("keepSelected", json!(false))]);
        // It lasts while another tool is chosen.
        app.select_tool("selection");
        assert_eq!(app.session.tool_options_of(tool)["keepSelected"].as_bool(), Some(false), "{tool}");
        let (selected, new) = stroke(&mut app, tool, 200.0);
        assert_ne!(new, id, "{tool} drew a new path");
        assert!(selected.is_empty(), "{tool}: the earlier path is no longer selected either");
    }
}

#[test]
fn the_blob_brush_options_set_what_a_stroke_merges_with_and_selects() {
    let mut app = app();
    // A Blob Brush stroke across the canvas at height 100; the ids selected afterwards.
    let stroke = |app: &mut VectorcraftApp| {
        app.select_tool("blobBrush");
        let view = app.view_info();
        let pointer = |kind, x| vectorcraft_tools::PointerEvent::new(kind, x, 100.0);
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Down, 20.0), view);
        for x in [80.0, 140.0, 200.0, 260.0] {
            crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Drag, x), view);
        }
        crate::canvas::dispatch(app, &pointer(vectorcraft_tools::PointerKind::Up, 300.0), view);
        app.session.doc().unwrap().selection.objects.clone()
    };
    let ids = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>();
    // Two blobs the stroke crosses, drawn with the same color.
    let blob = |app: &mut VectorcraftApp, x: f64| {
        let r = app.run("path.blob", json!({"points": [[x, 60], [x, 140]], "size": 20})).unwrap();
        vectorcraft_doc::NodeId(r["id"].as_u64().unwrap())
    };
    let (a, b) = (blob(&mut app, 100.0), blob(&mut app, 240.0));
    // Both are off by default.
    let o = app.session.tool_options_of("blobBrush");
    assert_eq!((o["keepSelected"].as_bool(), o["mergeOnlySelection"].as_bool()), (Some(false), Some(false)));
    set_through_dialog(&mut app, "blobBrush", &[("keepSelected", json!(true)), ("mergeOnlySelection", json!(true))]);
    let o = app.session.tool_options_of("blobBrush");
    assert_eq!((o["keepSelected"].as_bool(), o["mergeOnlySelection"].as_bool()), (Some(true), Some(true)));
    // With `b` selected, the stroke merges into `b` alone, and leaves it selected.
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    assert_eq!(stroke(&mut app), vec![b]);
    assert_eq!(ids(&app), vec![a, b], "merged into b only");
}

/// The Blob Brush's and the Eraser's Size is Fixed or Pressure (#4590, #3961), with the Variation
/// Pressure adds and takes; OK sets both, each tool keeping its own, and the Pencil has neither.
#[test]
fn the_blob_brush_and_eraser_size_can_follow_the_pen_pressure() {
    let mut app = app();
    for (tool, variation) in [("blobBrush", 6.0), ("eraser", 4.0)] {
        let o = app.session.tool_options_of(tool);
        assert_eq!((o["sizeMode"].as_str(), o["sizeVariation"].as_f64()), (Some("fixed"), Some(0.0)), "{tool}: Fixed with no variation by default");
        set_through_dialog(&mut app, tool, &[("sizeMode", json!("pressure")), ("sizeVariation", json!(variation))]);
        let o = app.session.tool_options_of(tool);
        assert_eq!((o["sizeMode"].clone(), o["sizeVariation"].as_f64()), (json!("pressure"), Some(variation)), "{tool}");
    }
    let o = app.session.tool_options_of("pencil");
    assert!(o.get("sizeMode").is_none() && o.get("sizeVariation").is_none());
}

/// The Blob Brush's and the Eraser's Size on Pressure with a Variation of 0 says under the Variation field that the
/// size does not change, until a Variation above 0 is typed; Size on Fixed says nothing.
#[test]
fn a_pressure_size_with_no_variation_says_it_does_not_change() {
    use crate::tests::panel_harness::Panel;
    let help = "At a Variation of 0, the value does not change.";
    for tool in ["blobBrush", "eraser"] {
        for mode in ["fixed", "pressure"] {
            let mut app = app();
            app.run("tool.setOption", json!({"tool": tool, "values": {"sizeMode": mode, "sizeVariation": 0}})).unwrap();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1000.0, 1200.0));
            crate::toolbar::open_options(&mut panel.app(), tool).unwrap();
            panel.frame();
            // One line: the Eraser's Angle and Roundness stay Fixed.
            assert_eq!(panel.painted(help).len(), usize::from(mode == "pressure"), "{tool} {mode}");
            if mode == "pressure" {
                crate::dialogs::tests::set(&mut panel.app(), "sizeVariation", json!(3));
                panel.frame();
                assert!(panel.painted(help).is_empty(), "{tool}: a Variation above 0 takes the line away");
            }
        }
    }
}

/// The names and values the window's access tree shows.
fn shown_text(app: &mut VectorcraftApp) -> String {
    crate::dialogs::tests::settle(app);
    let out = crate::dialogs::tests::frame(app, vec![]);
    let update = out.platform_output.accesskit_update.expect("an accessibility tree");
    update.nodes.iter().flat_map(|(_, node)| [node.label(), node.value()]).flatten().collect::<Vec<_>>().join("\n")
}

/// The Blob Brush's Size menu offers Stylus Wheel beside Fixed and Pressure, Fixed still the
/// default; the menu shows it once chosen, and OK sets it with the Variation.
#[test]
fn the_blob_brush_size_offers_the_stylus_wheel() {
    let mut app = app();
    app.run("tool.options", json!({"tool": "blobBrush"})).unwrap();
    assert_eq!(crate::dialogs::tests::fields(&app)["sizeMode"], json!("fixed"), "Fixed by default");
    crate::dialogs::tests::set(&mut app, "sizeMode", json!("stylusWheel"));
    crate::dialogs::tests::set(&mut app, "sizeVariation", json!(5));
    let text = shown_text(&mut app);
    assert!(text.contains("Stylus Wheel"), "{text}");
    assert!(crate::dialogs::tests::confirm(&mut app), "OK closes the dialog");
    let o = app.session.tool_options_of("blobBrush");
    assert_eq!((o["sizeMode"].clone(), o["sizeVariation"].as_f64()), (json!("stylusWheel"), Some(5.0)));
    app.run("tool.options", json!({"tool": "blobBrush"})).unwrap();
    let text = shown_text(&mut app);
    assert!(text.contains("Stylus Wheel"), "it shows again on the next open: {text}");
}

/// The Blob Brush's Angle and Roundness have the Eraser's variation menus and Variation fields: they
/// start Fixed, the dialog shows the mode chosen, and OK sets them. The Blob Brush keeps its Roundness
/// from 0%.
#[test]
fn the_blob_brush_angle_and_roundness_have_variation_menus() {
    let mut app = app();
    app.run("tool.options", json!({"tool": "blobBrush"})).unwrap();
    let o = crate::dialogs::tests::fields(&app);
    assert_eq!((&o["angleMode"], &o["roundnessMode"]), (&json!("fixed"), &json!("fixed")), "Fixed by default");
    let chosen = [
        ("angleMode", json!("bearing")),
        ("angleVariation", json!(120.0)),
        ("roundness", json!(0.0)),
        ("roundnessMode", json!("random")),
        ("roundnessVariation", json!(35.0)),
        ("sizeMode", json!("tilt")),
        ("sizeVariation", json!(4.0)),
    ];
    for (key, value) in &chosen {
        crate::dialogs::tests::set(&mut app, key, value.clone());
    }
    let text = shown_text(&mut app);
    for mode in ["Bearing", "Random", "Tilt"] {
        assert!(text.contains(mode), "{mode}: {text}");
    }
    assert!(crate::dialogs::tests::confirm(&mut app), "OK closes the dialog");
    let o = app.session.tool_options_of("blobBrush");
    for (key, value) in &chosen {
        assert_eq!(&o[*key], value, "{key}");
    }
}

/// The Fidelity the open Tool Options dialog holds, `None` once it is closed.
fn draft_fidelity(panel: &crate::tests::panel_harness::Panel) -> Option<f64> {
    panel.app().dialogs().and_then(|d| d.with(|host| host.get::<HostedParamDialog>().and_then(|dialog| dialog.fields().number("fidelity"))))
}

/// The Fidelity slider of every freehand tool steps through the field's values: an arrow key takes the next hundredth
/// at the Accurate end, Shift with an arrow multiplies by ten, and a wheel notch takes one step back.
#[test]
fn the_fidelity_slider_keys_and_wheel_step_finely_at_the_low_end() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers, vec2};
    for tool in ["pencil", "paintbrush", "smooth", "blobBrush"] {
        let min = vectorcraft_tools::draw2::min_fidelity(tool);
        let mut app = app();
        app.run("tool.setOption", json!({"tool": tool, "values": {"fidelity": min}})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.room(vec2(1000.0, 1200.0));
        crate::toolbar::open_options(&mut panel.app(), tool).unwrap();
        panel.frame();
        assert_eq!(draft_fidelity(&panel), Some(min), "{tool}");
        // The field comes after the slider, so Shift+Tab from the field gives the slider the focus.
        panel.click_role("Fidelity", Role::SPIN_BUTTON);
        panel.key(Key::Tab, Modifiers::SHIFT);
        let at = |hundredths: f64| fidelity_round(min + hundredths / 100.0);
        panel.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(draft_fidelity(&panel), Some(at(1.0)), "{tool}: an arrow takes the next hundredth");
        panel.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(draft_fidelity(&panel), Some(at(2.0)), "{tool}");
        panel.key(Key::ArrowRight, Modifiers::SHIFT);
        assert_eq!(draft_fidelity(&panel), Some(fidelity_round(at(2.0) * 10.0)), "{tool}: Shift multiplies by ten");
        panel.key(Key::ArrowLeft, Modifiers::NONE);
        assert_eq!(draft_fidelity(&panel), Some(fidelity_step(fidelity_round(at(2.0) * 10.0), -1.0)), "{tool}");
        let before = draft_fidelity(&panel).unwrap();
        let thumb = panel.rect_role("Fidelity", Role::SLIDER).center();
        panel.frame_with(vec![egui::Event::PointerMoved(thumb)]);
        panel.frame_with(vec![craft::ui::testing::pointer::wheel_lines(-1.0)]);
        panel.frame();
        assert_eq!(draft_fidelity(&panel), Some(fidelity_step(before, -1.0)), "{tool}: a wheel notch takes one step");
        assert_eq!(panel.app().session.tool_options_of(tool)["fidelity"].as_f64(), Some(min), "{tool}: the tool changes only on OK");
    }
}

/// The Smooth tool's Fidelity slider and field: a drag or a typed value that Escape cancels leaves the dialog's Fidelity
/// and the tool's as they were; a finished drag or a typed value left with Tab sets the dialog's, and OK sets the tool's.
#[test]
fn a_canceled_fidelity_drag_or_typed_value_leaves_the_dialog_and_the_tool() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers, vec2};
    let mut app = app();
    app.run("tool.setOption", json!({"tool": "smooth", "values": {"fidelity": 2.5}})).unwrap();
    let original = app.session.tool_options_of("smooth");
    let document = app.session.active().unwrap().doc.clone();
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1000.0, 1200.0));
    crate::toolbar::open_options(&mut panel.app(), "smooth").unwrap();
    panel.frame();
    assert_eq!(draft_fidelity(&panel), Some(2.5));

    // On the track, above the Accurate and Smooth marks.
    let track = |panel: &crate::tests::panel_harness::Panel| {
        let r = panel.rect_role("Fidelity", Role::SLIDER);
        egui::pos2(r.center().x, r.top() + 5.0)
    };
    let from = track(&panel);
    panel.drag_hold_between(from, from + vec2(60.0, 0.0));
    assert_ne!(draft_fidelity(&panel), Some(2.5), "the dialog's Fidelity follows the drag");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(draft_fidelity(&panel), Some(2.5), "Escape puts back the Fidelity from before the drag");

    panel.click_role("Fidelity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("7");
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("smooth"), original, "the canceled typed value leaves the tool");
    if draft_fidelity(&panel).is_none() {
        crate::toolbar::open_options(&mut panel.app(), "smooth").unwrap();
        panel.frame();
    }
    assert_eq!(draft_fidelity(&panel), Some(2.5), "the dialog shows the Fidelity from before the typing");

    let from = track(&panel);
    panel.drag_hold_between(from, from + vec2(60.0, 0.0));
    panel.release();
    let dragged = draft_fidelity(&panel).unwrap();
    assert!(dragged > 2.5, "a finished drag sets the dialog's Fidelity: {dragged}");
    assert_eq!(dragged, fidelity_round(dragged), "to the slider's step");
    panel.click_role("Fidelity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("7");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(draft_fidelity(&panel), Some(7.0), "a typed value left with Tab sets the dialog's Fidelity");
    assert_eq!(panel.app().session.tool_options_of("smooth"), original, "the tool keeps its Fidelity until OK");
    panel.click("OK");
    panel.frame();
    assert_eq!(draft_fidelity(&panel), None, "OK closes the dialog");
    assert_eq!(panel.app().session.tool_options_of("smooth")["fidelity"].as_f64(), Some(7.0));
    assert_eq!(panel.app().session.active().unwrap().doc, document);

    panel.app().run("tool.setOption", json!({"tool": "smooth", "values": {"fidelity": 50}})).unwrap();
    crate::toolbar::open_options(&mut panel.app(), "smooth").unwrap();
    panel.frame();
    let from = track(&panel);
    panel.drag_hold_between(from, from - vec2(60.0, 0.0));
    assert!(draft_fidelity(&panel).is_some_and(|x| x <= FIDELITY_MAX), "the drag runs along the slider");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(draft_fidelity(&panel), Some(50.0), "Escape puts back a Fidelity above the slider's end");
}

/// Paintbrush Tool Options: toggling Edit selected paths turns editWithin off (0) and restores the
/// previous distance when re-enabled; the Reset footer button restores the tool's defaults without
/// closing the dialog.
#[test]
fn paintbrush_options_toggle_edit_selected_paths_and_reset_defaults() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers, vec2};

    let mut app = app();
    app.run("tool.setOption", json!({"tool": "paintbrush", "values": {"fidelity": 6.0, "fill": true, "keepSelected": false, "editWithin": 14.0}}))
        .unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1000.0, 1200.0));
    crate::toolbar::open_options(&mut panel.app(), "paintbrush").unwrap();
    panel.frame();

    let draft = |panel: &crate::tests::panel_harness::Panel| {
        panel.app().dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().map(|d| d.fields().clone()))
    };
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(14.0));

    // Setting editWithin to 0 by command on a freshly opened dialog remembers 14 px before disabling.
    crate::dialogs::tests::set(&mut panel.app(), "editWithin", json!(0));
    panel.frame();
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.0));
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(14.0));

    // Unchecking Edit selected paths sets editWithin to 0; checking again restores 14 px.
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.0));
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(14.0));

    // Typing 0 disables the option while remembering the prior positive distance (14 px).
    panel.click_role("Edit selected paths within", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("0");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.0));
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(14.0));

    // Canceling a Within slider drag with Escape keeps a typed distance above 20 px intact.
    panel.click_role("Edit selected paths within", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("60");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(60.0));
    let r = panel.rect_role("Edit selected paths within", Role::SLIDER);
    panel.drag_hold_between(egui::pos2(r.right() - 4.0, r.center().y), egui::pos2(r.left() + 4.0, r.center().y));
    assert!(draft(&panel).unwrap().number("editWithin").is_some_and(|x| x <= WITHIN_SLIDER_MAX));
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(60.0));

    // Sub-1 px accepted distances (0.5 px) are restored verbatim across uncheck/recheck.
    crate::dialogs::tests::set(&mut panel.app(), "editWithin", json!(0.5));
    panel.frame();
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.0));
    panel.click_role("Edit selected paths", Role::CHECK_BOX);
    assert_eq!(draft(&panel).unwrap().number("editWithin"), Some(0.5));

    // Editing Fidelity and clicking Reset restores factory defaults without closing the dialog.
    panel.click_role("Fidelity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("9");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(draft(&panel).unwrap().number("fidelity"), Some(9.0));

    panel.click("Reset");
    panel.frame();
    let reset = draft(&panel).expect("Reset keeps Paintbrush Options open");
    assert_eq!(reset.number("fidelity"), Some(1.5));
    assert_eq!(reset.bool("fill"), Some(false));
    assert_eq!(reset.bool("keepSelected"), Some(true));
    assert_eq!(reset.number("editWithin"), Some(12.0));
    assert_eq!(reset.number("closeWithin"), Some(15.0));

    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(draft(&panel).is_none(), "OK closes the dialog");
    let opts = panel.app().session.tool_options_of("paintbrush");
    assert_eq!(opts["fidelity"], json!(1.5));
    assert_eq!(opts["fill"], json!(false));
    assert_eq!(opts["keepSelected"], json!(true));
    assert_eq!(opts["editWithin"], json!(12.0));
}
