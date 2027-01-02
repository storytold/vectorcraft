use craft::color_ui::ui::{ScreenPickGesture, StillCapture};
use vectorcraft_engine::Session;

use super::*;
use crate::panels::color::printable_display;

include!("../../tests/support/dialogs/color_picker/tests.rs");

/// OK makes the picked fill or stroke color the Color Guide's base color; Cancel and an artboard's
/// color leave the base as it is.
#[test]
fn ok_makes_the_picked_color_the_color_guides_base() {
    let (mut app, ctx) = app();
    let base = |app: &VectorcraftApp| crate::panels::color_guide::base_color(app).to_hex();
    app.ui.color_guide_base = Some(Color::WHITE);
    app.run("ui.colorPicker", json!({})).unwrap();
    set_hex(&mut app, &ctx, "#2050a0");
    ok(&mut app, &ctx);
    assert_eq!(base(&app), "#2050a0");
    app.run("ui.colorPicker", json!({"stroke": true})).unwrap();
    set_hex(&mut app, &ctx, "#a02050");
    cancel(&mut app, &ctx);
    assert_eq!(base(&app), "#2050a0", "Cancel keeps the base");
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    set_hex(&mut app, &ctx, "#00ff00");
    ok(&mut app, &ctx);
    assert_eq!(base(&app), "#2050a0", "an artboard's color leaves the base");
}

/// The pipette's pick reaches the dialog, previews on the art, and Cancel restores the original.
#[test]
fn sampler_above_the_field_previews_and_cancel_restores_the_original() {
    let (mut app, ctx) = app();
    app.run("ui.colorPicker", json!({})).unwrap();
    let original = fill_hex(&app);
    let owner = super::owner(id(&app));
    assert_eq!(screen_color::hold(&mut app, &ctx, owner, ScreenPickGesture::Clicked), None);
    assert!(app.screen_pick.busy());
    let green = Srgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
    for _ in 0..2 {
        app.screen_pick.tick_with(&ctx, screen_color::target(&ctx), &|| Box::new(StillCapture::color(green)));
    }
    frame(&mut app, &ctx);
    assert_eq!(fill_hex(&app), "#00ff00");
    cancel(&mut app, &ctx);
    assert_eq!(fill_hex(&app), original);
}

#[test]
fn screen_sample_replaces_a_picked_swatch() {
    let (mut app, ctx) = app();
    let ink = Color::cmyk(0.1, 0.85, 0.35, 0.05);
    app.run("swatch.new", json!({"name": "Own", "color": color_json(&ink)})).unwrap();
    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    pick_swatch_named(&mut app, &ctx, "Own");
    assert_eq!(paint_of(&app, false), Paint::solid(ink));

    let owner = super::owner(id(&app));
    assert_eq!(screen_color::hold(&mut app, &ctx, owner, ScreenPickGesture::Clicked), None);
    assert!(app.screen_pick.busy());
    let green = Srgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
    for _ in 0..2 {
        app.screen_pick.tick_with(&ctx, screen_color::target(&ctx), &|| Box::new(StillCapture::color(green)));
    }
    let sampled = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    frame(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), sampled, "the preview");
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), sampled, "OK");
}

#[test]
fn gradient_picker_edits_selected_stop_and_keeps_gradient() {
    for stroke in [false, true] {
        let (mut app, ctx) = app();
        let stops = json!([
            {"offset": 0, "color": "#ffffff"},
            {"offset": 1, "color": "#000000"},
        ]);
        let set_cmd = if stroke { "paint.setStroke" } else { "paint.setFill" };
        app.run(set_cmd, json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
        app.run("paint.toggleActive", json!({"fill": !stroke})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();

        let before = undo_len(&app);
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        // Opening on stop 1 starts with stop 1's colour (#000000), and OK without change is a no-op.
        assert_eq!(app.color_dialogs.pickers.last().unwrap().start, srgba(&Color::BLACK));
        set_hex(&mut app, &ctx, "#ff0000");
        assert_eq!(gradient_stop_hexes(&app, stroke), vec!["#ffffff", "#ff0000"], "live preview updates only stop 1");
        ok(&mut app, &ctx);
        assert_eq!(gradient_stop_hexes(&app, stroke), vec!["#ffffff", "#ff0000"], "OK keeps the gradient");
        assert_eq!(undo_len(&app), before + 1);

        // Cancel restores the stop colour.
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        set_hex(&mut app, &ctx, "#00ff00");
        assert_eq!(gradient_stop_hexes(&app, stroke), vec!["#ffffff", "#00ff00"]);
        cancel(&mut app, &ctx);
        assert_eq!(gradient_stop_hexes(&app, stroke), vec!["#ffffff", "#ff0000"]);
        assert_eq!(undo_len(&app), before + 1);
    }
}

/// The picker recolors the selected stop in each selected gradient, also where a move left that stop at another index than
/// in the gradient shown. A selected solid fill keeps its color.
#[test]
fn a_gradient_picker_recolors_the_selected_stop_of_each_selected_gradient() {
    let (mut app, ctx) = app();
    let mut ids = vec![app.session.active().unwrap().selection.objects[0]];
    for x in [70, 130] {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap();
        ids.push(app.session.active().unwrap().selection.objects[0]);
    }
    app.run("paint.setFill", json!({"color": "#8030c0"})).unwrap();
    for (id, third) in [(ids[0], 0.6), (ids[1], 0.9)] {
        let stops = json!([
            {"offset": 0, "color": "#ffffff"},
            {"offset": 0.4, "color": "#808080"},
            {"offset": third, "color": "#404040"},
            {"offset": 1, "color": "#000000"},
        ]);
        app.run("paint.setFill", json!({"ids": [id.0], "gradient": {"stops": stops}})).unwrap();
    }
    app.run("select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    app.run("paint.editGradient", json!({"stroke": false, "stop": {"index": 1, "offset": 0.7, "matching": true}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    let fills = |app: &VectorcraftApp| -> Vec<Vec<String>> {
        let doc = &app.session.active().unwrap().doc;
        let hexes = |paint: Paint| match paint {
            Paint::Gradient(g) => g.gradient.stops.iter().map(|stop| stop.color.to_hex()).collect(),
            other => vec![other.color().expect("a solid fill").to_hex()],
        };
        ids.iter().map(|id| hexes(doc.node(*id).unwrap().appearance.fill_paint())).collect()
    };
    let with_moved = |hex: &str| {
        let second = ["#ffffff", hex, "#404040", "#000000"].map(String::from).to_vec();
        vec![["#ffffff", "#404040", hex, "#000000"].map(String::from).to_vec(), second, vec!["#8030c0".to_string()]]
    };
    assert_eq!(fills(&app), with_moved("#808080"), "the moved stop passed its neighbor in the first gradient alone");

    let steps = undo_len(&app);
    for (confirm, after, more) in [(false, "#808080", 0), (true, "#00ff00", 1)] {
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        set_hex(&mut app, &ctx, "#00ff00");
        assert_eq!(fills(&app), with_moved("#00ff00"), "the preview");
        if confirm {
            ok(&mut app, &ctx)
        } else {
            cancel(&mut app, &ctx)
        }
        assert_eq!((fills(&app), undo_len(&app)), (with_moved(after), steps + more), "OK: {confirm}");
    }
}

/// The picker rejects a moved partner and preserves a moved stop that it does not recolor.
#[test]
fn a_gradient_picker_tracks_the_partner_in_the_second_gradient() {
    for (moved, offset, refuses) in [(1, 0.75_f32, true), (2, 0.95, false)] {
        let (mut app, ctx) = app();
        let first = app.session.doc().unwrap().selection.objects[0].0;
        let second = app.run("shape.rectangle", json!({"x": 70, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        for (id, neighbor) in [(first, 0.6), (second, 0.9)] {
            app.run("paint.setFill", json!({"ids": [id], "gradient": {"stops": paired_picker_stops(neighbor)}})).unwrap();
        }
        app.run("select.set", json!({"ids": [first, second]})).unwrap();
        move_picker_pair(&mut app);
        let ramps = |app: &VectorcraftApp| {
            let doc = &app.session.doc().unwrap().doc;
            [first, second].map(|id| picker_ramp(doc.node(NodeId(id)).unwrap().appearance.fill_paint()))
        };
        let [a, b] = ramps(&app);
        assert_eq!((a[2].offset, b[1].offset, b[2].offset), (0.7, 0.7, 0.9));
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        let target = app.color_dialogs.pickers.last().unwrap().target.clone();
        app.run("paint.editGradient", json!({"ids": [second], "stroke": false, "stop": {"index": moved, "offset": offset}})).unwrap();
        let mut expected = ramps(&app);
        assert_eq!(expected[1][moved].offset, offset);
        assert_eq!(expected[1][moved].color, b[moved].color, "the move keeps the stop at its index");
        assert_eq!(target.paint_row_problem(&app).is_some(), refuses);
        let steps = undo_len(&app);
        set_hex(&mut app, &ctx, "#008000");
        ok(&mut app, &ctx);
        if !refuses {
            let color = Color::from_hex("#008000").unwrap();
            expected[0][2].set_color(color, None);
            expected[1][1].set_color(color, None);
        }
        assert_eq!(ramps(&app), expected);
        assert_eq!(undo_len(&app), steps + usize::from(!refuses));
    }
}

/// The two test ramps differ at the neighbor that a matched move can pass.
fn paired_picker_stops(neighbor: f64) -> Value {
    json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"},
        {"offset": neighbor, "color": "#404040"}, {"offset": 1, "color": "#000000"},
    ])
}

/// Move the selected pair's second stops, then select the moved stop at its new index in the first ramp.
fn move_picker_pair(app: &mut VectorcraftApp) {
    app.run("paint.editGradient", json!({"stroke": false, "stop": {"index": 1, "offset": 0.7, "matching": true}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
}

/// Read a test gradient's stops.
fn picker_ramp(paint: Paint) -> Vec<GradientStop> {
    let Paint::Gradient(g) = paint else { panic!("expected a gradient, got {paint:?}") };
    g.gradient.stops
}

#[test]
fn a_gradient_picker_on_whole_type_keeps_each_runs_other_stops() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AB"})).unwrap()["id"].as_u64().unwrap();
    app.run(
        "paint.setFill",
        json!({"ids": [id], "gradient": {"stops": [
            {"offset": 0, "color": "#c00000"}, {"offset": 1, "color": "#1020b0"}
        ]}}),
    )
    .unwrap();
    let state = app.session.doc_mut().unwrap();
    let node = std::sync::Arc::make_mut(&mut state.doc).node_mut(NodeId(id)).unwrap();
    let vectorcraft_doc::NodeKind::Text(text) = &mut node.kind else { panic!("text fixture") };
    let mut second = text.runs[0].clone();
    text.runs[0].text = "A".into();
    second.text = "B".into();
    let Paint::Gradient(gradient) = &mut second.style.fill else { panic!("gradient fixture") };
    gradient.gradient.stops[1].set_color(Color::BLACK, None);
    text.runs.push(second);
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
    let colors: Vec<_> = text
        .runs
        .iter()
        .map(|run| {
            let Paint::Gradient(gradient) = &run.style.fill else { panic!("the run keeps its gradient") };
            gradient.gradient.stops.iter().map(|stop| stop.color.to_hex()).collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(colors, [vec!["#008000", "#1020b0"], vec!["#008000", "#000000"]]);
}

#[test]
fn a_gradient_picker_rejects_a_change_to_solid_character_paint() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AAAA BBBB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    let pick = |app: &mut VectorcraftApp, anchor, caret| {
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
    };
    pick(&mut app, 5, 9);
    app.run("paint.setFill", json!({"color": "#8030c0"})).unwrap();
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    let owner = app.session.proxy_source_id(false);
    assert!(matches!(target, Target::GradientStop { .. }));
    assert!(target.paint_row_problem(&app).is_none());

    pick(&mut app, 0, 4);
    assert!(target.paint_row_problem(&app).is_none(), "the original gradient still shows");

    pick(&mut app, 5, 9);
    assert_eq!(app.session.proxy_source_id(false), owner, "the object and row stay the same");
    assert_eq!(fill_hex(&app), "#8030c0");
    assert!(target.paint_row_problem(&app).is_some());
    let before = app.session.active().unwrap().doc.clone();
    let steps = undo_len(&app);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    assert_eq!(app.session.active().unwrap().doc, before);
    assert_eq!(undo_len(&app), steps);
    assert_eq!(app.ui.status, "The gradient changed while the Color Picker was open. Reopen this dialog to continue.");
}

/// OK with the color left as it opened keeps a fill's or stroke's global or spot swatch, its tint
/// and the document's undo history, and the paint still follows its swatch.
#[test]
fn unchanged_picker_ok_keeps_the_swatch_link_and_tint() {
    for (spot, stroke, tint) in [(false, false, 100), (false, true, 40), (true, false, 40), (true, true, 100)] {
        let (mut app, ctx) = app_with_ink(spot);
        app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": tint})).unwrap();
        let (paint, before) = (paint_of(&app, stroke), undo_len(&app));
        assert!(matches!(&paint, Paint::Solid { swatch: Some(n), .. } if n == "Ink"));
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, stroke), paint, "spot {spot} stroke {stroke} tint {tint}");
        assert_eq!(undo_len(&app), before);
        assert_eq!(app.ui.color_guide_spot.is_some(), spot, "the Color Guide's base is the spot color's tint");
        app.run("swatch.edit", json!({"name": "Ink", "color": "#cc2200"})).unwrap();
        assert_ne!(paint_of(&app, stroke).color(), paint.color(), "the paint follows its swatch");
        if spot {
            assert_eq!(crate::panels::color_guide::base_color(&app), paint_of(&app, stroke).color().unwrap());
        }
    }
}

/// CMYK inks picked over an RGB fill are a change, also when they show the fill's own color.
#[test]
fn ok_writes_inks_that_show_the_color_it_opened_with() {
    let (mut app, ctx) = app();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let (id, start) = (id(&app), app.color_dialogs.pickers.last().unwrap().start);
    let inks = PickedColor::cmyk(start, [0.0, 0.0, 0.0, 100.0]);
    app.dialogs().unwrap().with(|h| h.get_mut_by_id::<ColorPickerDialog>(id).unwrap().set_color(inks));
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false).color(), Some(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
}

/// Picks the swatch `name` of the document in the Color Swatches view of the newest picker, then runs a pass.
fn pick_swatch_named(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str) {
    let open = app.color_dialogs.pickers.last().unwrap();
    let index = open.view[0].2.iter().position(|swatch| swatch.name == name).unwrap();
    let id = open.id;
    app.dialogs().unwrap().with(|h| h.set_json_field(ctx, id, "swatch", json!([0, index])).unwrap());
    frame(app, ctx);
}

/// A picked swatch reaches the art in its own values, also in the preview, and without a link to the swatch.
#[test]
fn a_picked_swatch_paints_in_its_own_values() {
    let cmyk = Color::cmyk(0.1, 0.85, 0.35, 0.05);
    let lab = Color::lab(55.0, 60.0, 35.0);
    for (color, global, spot) in [(cmyk, false, false), (cmyk, true, false), (lab, true, true)] {
        for stroke in [false, true] {
            let case = format!("global {global}, spot {spot}, stroke {stroke}");
            let (mut app, ctx) = app();
            app.run("swatch.new", json!({"name": "Own", "color": color_json(&color), "global": global, "spot": spot})).unwrap();
            app.run(set_cmd(stroke), json!({"color": "#808080"})).unwrap();
            app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
            frame(&mut app, &ctx);
            pick_swatch_named(&mut app, &ctx, "Own");
            assert_eq!(paint_of(&app, stroke), Paint::solid(color), "{case}: the preview");
            ok(&mut app, &ctx);
            assert_eq!(paint_of(&app, stroke), Paint::solid(color), "{case}: OK");
        }
    }
}

/// A gradient stop and an artboard take a picked swatch in its own values too.
#[test]
fn a_picked_swatch_keeps_its_values_on_a_gradient_stop_and_an_artboard() {
    let ink = Color::cmyk(0.1, 0.85, 0.35, 0.05);
    let (mut app, ctx) = app();
    app.run("swatch.new", json!({"name": "Own", "color": color_json(&ink)})).unwrap();
    app.run("ui.colorPicker", json!({"artboard": 0})).unwrap();
    frame(&mut app, &ctx);
    pick_swatch_named(&mut app, &ctx, "Own");
    ok(&mut app, &ctx);
    assert_eq!(app.session.doc().unwrap().doc.artboards[0].color, Some(ink));

    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    pick_swatch_named(&mut app, &ctx, "Own");
    ok(&mut app, &ctx);
    let Paint::Gradient(paint) = paint_of(&app, false) else { panic!("the fill stays a gradient") };
    assert_eq!(paint.gradient.stops.iter().map(|stop| stop.color).collect::<Vec<_>>(), [Color::WHITE, ink]);
}

/// OK on a swatch with the color the fill opened with keeps the fill and its link; one that only looks the same is a change.
#[test]
fn a_picked_swatch_is_compared_with_the_opening_color_in_its_own_values() {
    let (mut app, ctx) = app();
    let ink = Color::cmyk(0.1, 0.85, 0.35, 0.05);
    app.run("swatch.new", json!({"name": "Ink", "color": color_json(&ink), "global": true})).unwrap();
    app.run("swatch.new", json!({"name": "Gray Black", "color": color_json(&Color::gray(1.0))})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink"})).unwrap();
    let (linked, before) = (paint_of(&app, false), undo_len(&app));
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    pick_swatch_named(&mut app, &ctx, "Ink");
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), linked, "the link stays");
    assert_eq!(undo_len(&app), before, "no undo step");

    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    pick_swatch_named(&mut app, &ctx, "Gray Black");
    assert_eq!(paint_of(&app, false), Paint::solid(Color::gray(1.0)), "the preview");
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), Paint::solid(Color::gray(1.0)));
}

/// Renames keep the opening color for comparison while OK resolves the current linked paint.
/// Twelve fresh documents exercise both paint kinds and swatch kinds through three command routes.
#[test]
fn unchanged_picker_ok_follows_committed_swatch_renames() {
    for stroke in [false, true] {
        for spot in [false, true] {
            for route in ["command", "batch", "session"] {
                let (mut app, ctx) = app_with_ink(spot);
                app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
                app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
                frame(&mut app, &ctx);
                let start = app.color_dialogs.pickers.last().unwrap().start;
                let params = json!({"name": "Ink", "newName": "Renamed", "color": "#cc2200"});
                match route {
                    "batch" => {
                        app.run(
                            "command.batch",
                            json!({"commands": [
                                {"command": "swatch.edit", "params": params},
                                {"command": "swatch.edit", "params": {"name": "Renamed", "newName": "Final"}}
                            ]}),
                        )
                        .unwrap();
                    }
                    "session" => {
                        app.session.execute("swatch.edit", &params).unwrap();
                        frame(&mut app, &ctx);
                    }
                    _ => {
                        app.run("swatch.edit", params).unwrap();
                    }
                }
                let expected = paint_of(&app, stroke);
                let before = undo_len(&app);
                assert_ne!(expected.color().map(|c| srgba(&c)), Some(start));
                assert_eq!(app.color_dialogs.pickers.last().unwrap().start, start);
                ok(&mut app, &ctx);
                assert_eq!(paint_of(&app, stroke), expected, "{route}, stroke {stroke}, spot {spot}");
                assert_eq!(app.ui.color_guide_base, expected.color());
                assert_eq!(undo_len(&app), before);
            }
        }
    }
}

#[test]
fn freeform_gradient_picker_edits_selected_point() {
    let (mut app, ctx) = app();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    app.run("paint.freeform.addPoint", json!({"at": [35, 35], "color": "#123456"})).unwrap();
    let before = undo_len(&app);

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    set_hex(&mut app, &ctx, "#abcdef");
    ok(&mut app, &ctx);

    let (fill, _) = crate::panels::current_paints(&app);
    let Paint::Gradient(g) = fill else { panic!("expected freeform gradient") };
    let pts = crate::panels::gradient::shown_points(&g);
    let sel = app.session.selected_freeform_point().unwrap();
    assert_eq!(pts.points[sel].color.to_hex(), "#abcdef");
    assert_eq!(undo_len(&app), before + 1);
}

#[test]
fn freeform_gradient_picker_keeps_cmyk_swatch_values() {
    let (mut app, ctx) = app();
    let ink = Color::cmyk(0.1, 0.85, 0.35, 0.05);
    app.run("swatch.new", json!({"name": "Own", "color": color_json(&ink)})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    app.run("paint.freeform.addPoint", json!({"at": [35, 35], "color": "#123456"})).unwrap();
    let selected = app.session.selected_freeform_point().unwrap();
    let colors = |app: &VectorcraftApp| {
        let Paint::Gradient(g) = paint_of(app, false) else { panic!("expected freeform gradient") };
        crate::panels::gradient::shown_points(&g).points.iter().map(|point| point.color).collect::<Vec<_>>()
    };
    let mut expected = colors(&app);
    expected[selected] = ink;

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    pick_swatch_named(&mut app, &ctx, "Own");
    assert_eq!(colors(&app), expected, "the preview");
    ok(&mut app, &ctx);
    assert_eq!(colors(&app), expected, "OK");
}

#[test]
fn freeform_gradient_picker_edits_point_six_on_wide_art() {
    let (mut app, ctx) = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 70, "width": 120, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    let mut expected = app.session.proxy_freeform(false).unwrap().0.points;
    assert_eq!(expected.len(), 8);
    app.run("paint.freeform.selectPoint", json!({"index": 6})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = &app.color_dialogs.pickers.last().unwrap().target;
    assert!(matches!(target, Target::FreeformPoint { index: 6, .. }), "{target:?}");

    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let actual = app.session.proxy_freeform(false).unwrap().0.points;
    assert_eq!(actual[6].color.to_hex(), "#008000");
    expected[6].color = actual[6].color;
    assert_eq!(actual, expected);
}

#[test]
fn picker_of_new_freeform_points_rejects_changed_selection_with_the_same_first_object() {
    let (mut app, ctx) = app();
    let mut rect = |x, width, height| {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 70, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
        id
    };
    let square = rect(10, 40, 40);
    let wide = rect(60, 120, 40);
    let replacement = rect(190, 120, 40);
    app.run("select.set", json!({"ids": [square, wide]})).unwrap();
    app.run("paint.freeform.addPoint", json!({"at": [30, 90], "color": "#808000"})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(&target, Target::FreeformPoint { added: Some(_), .. }));
    assert!(target.paint_row_problem(&app).is_none());

    app.run("select.set", json!({"ids": [square, replacement]})).unwrap();
    let uid = app.session.proxy_source_id(false).unwrap().0;
    assert_eq!(uid, NodeId(square), "the displayed gradient still belongs to the first object");
    assert!(target.paint_row_problem(&app).is_some(), "the picker refuses a changed set of gradient targets");
}

/// The picker writes to the gradients that were selected when it opened. When others are selected behind the same first
/// object, it previews and writes nothing. When the same ones are selected again, in any order behind the first one, it
/// recolors the stop of each.
#[test]
fn a_gradient_picker_leaves_gradients_selected_later_unchanged() {
    for (opened, later, recolored) in [
        (vec![0, 1], vec![0, 2], vec![]),
        (vec![0, 1], vec![0], vec![]),
        (vec![0, 1], vec![0, 1, 2], vec![]),
        (vec![0, 1], vec![0, 1], vec![0, 1]),
        (vec![0, 1, 2], vec![0, 2, 1], vec![0, 1, 2]),
    ] {
        let (mut app, ctx) = app();
        let ids = [10, 60, 110].map(|x| {
            let id = app.run("shape.rectangle", json!({"x": x, "y": 70, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
            app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
            id
        });
        let select = |app: &mut VectorcraftApp, at: &[usize]| {
            app.run("select.set", json!({"ids": at.iter().map(|i| ids[*i]).collect::<Vec<_>>()})).unwrap();
        };
        let green = |app: &VectorcraftApp| -> Vec<usize> {
            let doc = &app.session.doc().unwrap().doc;
            let first_stop = |id: u64| match doc.node(NodeId(id)).unwrap().appearance.fill_paint() {
                Paint::Gradient(g) => g.gradient.stops[0].color.to_hex(),
                other => panic!("expected a gradient, got {other:?}"),
            };
            (0..ids.len()).filter(|i| first_stop(ids[*i]) == "#008000").collect()
        };
        select(&mut app, &opened);
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        select(&mut app, &later);
        assert_eq!(app.session.proxy_source_id(false), Some((NodeId(ids[0]), None)), "the same gradient shows: {later:?}");
        let steps = undo_len(&app);
        set_hex(&mut app, &ctx, "#008000");
        assert_eq!(green(&app), recolored, "the preview: {later:?}");
        ok(&mut app, &ctx);
        assert_eq!(green(&app), recolored, "OK: {later:?}");
        assert_eq!(undo_len(&app) - steps, usize::from(!recolored.is_empty()), "undo steps: {later:?}");
    }
}

/// Two freeform gradients with eight and four points, a linear gradient and a solid fill, with nothing selected. The ids are
/// in this order.
fn freeform_and_other_fills() -> (VectorcraftApp, egui::Context, [u64; 4]) {
    let (mut app, ctx) = app();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    let fills = [
        (10, 120, json!({"gradient": {"kind": "freeform", "stops": stops}})),
        (135, 40, json!({"gradient": {"kind": "freeform", "stops": stops}})),
        (10, 40, json!({"gradient": {"kind": "linear", "stops": stops}})),
        (60, 40, json!({"color": "#8030c0"})),
    ];
    let mut y = 10;
    let ids = fills.map(|(x, width, fill)| {
        y += 45;
        let id = app.run("shape.rectangle", json!({"x": x, "y": y, "width": width, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", fill).unwrap();
        id
    });
    app.run("select.none", json!({})).unwrap();
    (app, ctx, ids)
}

/// The colors of each object's fill: a freeform gradient's points, a gradient's stops, or the solid color.
fn fill_colors(app: &VectorcraftApp, ids: &[u64]) -> Vec<Vec<String>> {
    let doc = &app.session.doc().unwrap().doc;
    let colors = |id: &u64| {
        let node = doc.node(NodeId(*id)).unwrap();
        if let Some((freeform, _)) = node.proxy_freeform(false, None) {
            return freeform.points.iter().map(|point| point.color.to_hex()).collect();
        }
        match node.appearance.fill_paint() {
            Paint::Gradient(g) => g.gradient.stops.iter().map(|stop| stop.color.to_hex()).collect(),
            other => vec![other.color().expect("a solid fill").to_hex()],
        }
    };
    ids.iter().map(colors).collect()
}

/// The picker recolors the selected freeform point in each selected freeform gradient that has it, in the preview and on
/// OK, as one undo step. Cancel restores every gradient. Selected art without the point keeps its paint.
#[test]
fn a_freeform_point_picker_recolors_the_point_of_each_selected_freeform_gradient() {
    for (point, changed) in [(1, vec![0, 1]), (6, vec![0])] {
        let (mut app, ctx, ids) = freeform_and_other_fills();
        app.run("select.set", json!({"ids": ids})).unwrap();
        app.run("paint.freeform.selectPoint", json!({"index": point})).unwrap();
        let before = fill_colors(&app, &ids);
        assert_eq!(before.iter().map(Vec::len).collect::<Vec<_>>(), [8, 4, 2, 1]);
        let mut want = before.clone();
        for object in &changed {
            want[*object][point] = "#008000".to_string();
        }
        let (doc, steps) = (app.session.doc().unwrap().doc.clone(), undo_len(&app));
        for confirm in [false, true] {
            app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
            frame(&mut app, &ctx);
            set_hex(&mut app, &ctx, "#008000");
            assert_eq!(fill_colors(&app, &ids), want, "point {point}: the preview");
            if confirm {
                ok(&mut app, &ctx);
                assert_eq!(fill_colors(&app, &ids), want, "point {point}: OK");
                assert_eq!(undo_len(&app), steps + 1, "point {point}: one step");
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(fill_colors(&app, &ids), before, "point {point}: undone");
            } else {
                cancel(&mut app, &ctx);
                assert_eq!(app.session.doc().unwrap().doc, doc, "point {point}: Cancel");
                assert_eq!(undo_len(&app), steps, "point {point}: no step");
            }
        }
    }
}

/// The picker writes to the freeform gradients that were selected when it opened. When others are selected behind the same
/// first object, it previews and writes nothing. In another order behind the first one, each changes.
#[test]
fn a_freeform_point_picker_leaves_gradients_selected_later_unchanged() {
    for (opened, later, changed) in
        [(vec![0, 2], vec![0, 1], vec![]), (vec![0], vec![0, 1], vec![]), (vec![0, 1], vec![0], vec![]), (vec![0, 1, 3], vec![0, 3, 1], vec![0, 1])]
    {
        let (mut app, ctx, ids) = freeform_and_other_fills();
        let select = |app: &mut VectorcraftApp, at: &[usize]| {
            app.run("select.set", json!({"ids": at.iter().map(|i| ids[*i]).collect::<Vec<_>>()})).unwrap();
        };
        select(&mut app, &opened);
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        select(&mut app, &later);
        assert_eq!(app.session.proxy_source_id(false), Some((NodeId(ids[0]), None)), "the same gradient shows: {later:?}");
        let mut want = fill_colors(&app, &ids);
        for object in &changed {
            want[*object][0] = "#008000".to_string();
        }
        let steps = undo_len(&app);
        set_hex(&mut app, &ctx, "#008000");
        assert_eq!(fill_colors(&app, &ids), want, "the preview: {opened:?}, then {later:?}");
        ok(&mut app, &ctx);
        assert_eq!(fill_colors(&app, &ids), want, "OK: {opened:?}, then {later:?}");
        assert_eq!(undo_len(&app) - steps, usize::from(!changed.is_empty()), "undo steps: {opened:?}, then {later:?}");
    }
}

/// When a point of the second selected freeform gradient is deleted while the picker is open, another point has the
/// index there. The picker then changes neither gradient. Art that moves with its points does not stop the picker.
#[test]
fn a_freeform_point_picker_stops_when_a_point_of_another_selected_gradient_is_deleted() {
    let (mut app, ctx, ids) = freeform_and_other_fills();
    app.run("select.set", json!({"ids": [ids[0], ids[1]]})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    app.run("object.move", json!({"dx": 7, "dy": 3})).unwrap();
    assert!(target.paint_row_problem(&app).is_none(), "the art moved with its points");

    app.run("paint.freeform.deletePoint", json!({"ids": [ids[1]], "index": 0, "stroke": false})).unwrap();
    let (before, steps) = (fill_colors(&app, &ids), undo_len(&app));
    assert_eq!(before[1].len(), 3);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    assert_eq!(fill_colors(&app, &ids), before);
    assert_eq!(undo_len(&app), steps);
}

/// A point that was added to two freeform gradients at once has another index in each. When the second gradient loses it
/// while the picker is open, the picker changes neither gradient, also when its new points are as many as before.
/// When the second gradient loses a different point, the picker recolors the added point in both.
#[test]
fn a_picker_of_a_point_added_to_two_gradients_stops_when_one_of_them_loses_it() {
    for (deleted, replaced, recolors) in [(4, false, false), (4, true, false), (0, false, true)] {
        let what = format!("point {deleted} deleted, replaced: {replaced}");
        let (mut app, ctx, ids) = freeform_and_other_fills();
        app.run("select.set", json!({"ids": [ids[0], ids[1]]})).unwrap();
        app.run("paint.freeform.addPoint", json!({"at": [40, 70], "color": "#808000"})).unwrap();
        assert_eq!(fill_colors(&app, &ids).iter().map(Vec::len).collect::<Vec<_>>(), [9, 5, 2, 1]);
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        let target = app.color_dialogs.pickers.last().unwrap().target.clone();
        assert!(matches!(&target, Target::FreeformPoint { index: 8, added: Some(_), .. }), "{target:?}");
        assert!(target.paint_row_problem(&app).is_none());

        if replaced {
            let points = [[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9], [0.5, 0.5]].map(|at| json!({"at": at, "color": "#000000"}));
            let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
            let gradient = json!({"kind": "freeform", "stops": stops, "freeform": {"points": points}});
            app.run("paint.setFill", json!({"ids": [ids[1]], "gradient": gradient})).unwrap();
        } else {
            app.run("paint.freeform.deletePoint", json!({"ids": [ids[1]], "index": deleted, "stroke": false})).unwrap();
        }
        let (mut want, steps) = (fill_colors(&app, &ids), undo_len(&app));
        assert_eq!(want[1].len(), if replaced { 5 } else { 4 }, "{what}");
        if recolors {
            want[0][8] = "#008000".to_string();
            want[1][3] = "#008000".to_string();
        }
        set_hex(&mut app, &ctx, "#008000");
        ok(&mut app, &ctx);
        assert_eq!(fill_colors(&app, &ids), want, "{what}");
        assert_eq!(undo_len(&app) - steps, usize::from(recolors), "{what}");
    }
}

/// Recolors a white and black freeform default for the fill or stroke through the picker and checks that its first stop
/// takes the color.
fn recolor_freeform_default(app: &mut VectorcraftApp, ctx: &egui::Context, stroke: bool) {
    app.run("paint.toggleActive", json!({"fill": !stroke})).unwrap();
    let before = undo_len(app);
    app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
    frame(app, ctx);
    assert_eq!(app.color_dialogs.pickers.last().unwrap().start, srgba(&Color::WHITE), "opens on the first stop");
    set_hex(app, ctx, "#123456");
    ok(app, ctx);
    assert_eq!(gradient_stop_hexes(app, stroke), vec!["#123456", "#000000"], "the default's first stop takes the color");
    assert_eq!(undo_len(app), before, "a default is not a document edit");
}

/// With nothing selected, the picker recolors a freeform gradient that is the default for new art, and the next object is
/// drawn with the color.
#[test]
fn freeform_default_takes_the_picked_color() {
    for stroke in [false, true] {
        let (mut app, ctx) = app();
        app.run("select.set", json!({"ids": []})).unwrap();
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
        let cmd = if stroke { "paint.setStroke" } else { "paint.setFill" };
        app.run(cmd, json!({"gradient": {"kind": "freeform", "stops": stops}})).unwrap();
        recolor_freeform_default(&mut app, &ctx, stroke);

        app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap();
        let st = app.session.doc().unwrap();
        let drawn = st.doc.node(st.selection.objects[0]).unwrap().appearance.paint_at(None, !stroke).cloned();
        let Some(Paint::Gradient(g)) = drawn else { panic!("expected a gradient, got {drawn:?}") };
        assert_eq!(g.gradient.kind, vectorcraft_color::GradientKind::Freeform);
        let hexes: Vec<_> = crate::panels::gradient::shown_points(&g).points.iter().map(|p| p.color.to_hex()).collect();
        assert!(hexes.contains(&"#123456".to_string()) && !hexes.contains(&"#ffffff".to_string()), "drawn with {hexes:?}");
    }
}

/// A targeted layer without art leaves the default for new art behind the proxy, and the picker recolors it.
#[test]
fn freeform_default_behind_an_empty_layer_takes_the_picked_color() {
    let (mut app, ctx) = app();
    app.run("select.set", json!({"ids": []})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform", "stops": stops}})).unwrap();
    app.run("layer.new", json!({})).unwrap();
    let layer = app.session.doc().unwrap().active_layer.unwrap();
    app.run("layer.target", json!({"id": layer.0})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.subjects(), [layer], "the empty layer is targeted");
    recolor_freeform_default(&mut app, &ctx, false);
}

#[test]
fn freeform_default_behind_an_empty_group_leaves_the_selected_rectangle_unchanged() {
    let (mut app, ctx) = app();
    let rect = app.session.doc().unwrap().selection.objects[0];
    app.run("paint.setFill", json!({"gradient": {"kind": "linear"}})).unwrap();
    let group = app
        .session
        .edit("Empty group", |doc, _| {
            let id = doc.alloc_id();
            doc.insert(doc.default_layer(), 0, vectorcraft_doc::Node::group(id, vec![]))?;
            Ok(id)
        })
        .unwrap();
    app.run("select.set", json!({"ids": [group.0, rect.0]})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform", "stops": stops}, "defaultsOnly": true})).unwrap();
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects, [group, rect]);
    assert_eq!(app.session.proxy_source_id(false), None);
    let before = st.doc.node(rect).unwrap().appearance.clone();
    let steps = undo_len(&app);

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    assert!(matches!(app.color_dialogs.pickers.last().unwrap().target, Target::GradientStop { owner: None, index: 0, .. }));
    set_hex(&mut app, &ctx, "#123456");
    assert!(!app.session.in_interaction());
    assert_eq!(gradient_stop_hexes(&app, false), vec!["#ffffff", "#000000"]);
    ok(&mut app, &ctx);

    assert_eq!(gradient_stop_hexes(&app, false), vec!["#123456", "#000000"]);
    assert_eq!(app.session.doc().unwrap().doc.node(rect).unwrap().appearance, before);
    assert_eq!(undo_len(&app), steps);
}

/// The picker for the proxy behind opens on its gradient's first stop, whichever stop of the active proxy's is selected.
#[test]
fn the_active_proxys_selected_stop_is_not_the_other_proxys() {
    let (mut app, ctx) = app();
    app.run("select.set", json!({"ids": []})).unwrap();
    for cmd in ["paint.setFill", "paint.setStroke"] {
        app.run(cmd, json!({"gradient": {"kind": "freeform"}})).unwrap();
    }
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": true})).unwrap();
    frame(&mut app, &ctx);
    assert!(matches!(app.color_dialogs.pickers.last().unwrap().target, Target::GradientStop { stroke: true, index: 0, .. }));
}

#[test]
fn a_script_picker_shows_cmyk_in_the_scripts_document_profile() {
    // The front document keeps the working CMYK profile; the script's document is assigned another.
    let (mut app, _ctx) = app();
    assert_ne!(cms::active().settings().cmyk, cms::FOGRA52_CMYK, "the front document uses another CMYK profile");
    let color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
    open_for_script(&mut app, color, true, (None, Some(cms::FOGRA52_CMYK.to_string())), None);
    let open = app.color_dialogs.pickers.last().unwrap();
    let inks = script_inks(&(None, Some(cms::FOGRA52_CMYK.to_string())));
    let shown = |cms: &cms::Cms| {
        let [r, g, b] = working_cmyk(cms).unwrap().to_srgb([1.0, 0.0, 0.0, 0.0]);
        Srgba::rgb(r, g, b)
    };
    assert_eq!(open.start, shown(&inks), "the picker shows the color through the script document's profile");
    assert_ne!(open.start, shown(&cms::active()), "the front document's profile shows the color differently");
    assert_eq!(inks.settings().cmyk, cms::FOGRA52_CMYK, "the CMYK fields and gamut use the script document's profile");
}

#[test]
fn a_script_picker_in_an_rgb_document_fills_cmyk_fields_in_the_scripts_profile() {
    // An RGB document can carry its own CMYK profile; the picker's CMYK fields convert through it.
    let inks = script_inks(&(None, Some(cms::FOGRA52_CMYK.to_string())));
    let fields = picker_cmyk(false, Some(&inks)).map(|c| c.settings().cmyk.clone());
    assert_eq!(fields.as_deref(), Some(cms::FOGRA52_CMYK), "the script document's CMYK profile, in an RGB document too");
    assert!(picker_cmyk(false, None).is_none(), "the front RGB document keeps the built-in CMYK fields");
}

#[test]
fn a_script_picker_opens_an_rgb_color_as_its_rgb_fields_read_it() {
    // The RGB fields read channel values in the working RGB profile, so the opening swatch matches them.
    let inks = script_inks(&(Some(cms::WIDE_GAMUT_RGB.to_string()), None));
    let color = Color::rgb(0.5, 0.3, 0.2);
    let [r, g, b] = inks.display_rgb(&color);
    assert_ne!(Srgba::rgb(r, g, b), srgba(&color), "the two RGB profiles show the color differently");
    assert_eq!(srgba_in(&color, Some(&inks)), srgba(&color), "the opening color and the RGB fields use one profile");
}

/// A CMYK fill or stroke opens with its own inks in the CMYK fields, in a CMYK and in an RGB document, and a value typed
/// into one field changes that ink alone: the others are not worked out again from the color's RGB.
#[test]
fn a_cmyk_color_opens_with_its_inks_and_a_typed_ink_keeps_the_others() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;
    for (mode, stroke) in [("cmyk", false), ("cmyk", true), ("rgb", false)] {
        let (app, _) = app();
        let mut panel = Panel::new(crate::testing::windowed(app), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        let inks = json!({"c": 0, "m": 100, "y": 0, "k": 0});
        let paint = if stroke { "paint.setStroke" } else { "paint.setFill" };
        panel.app().run("file.documentColorMode", json!({"mode": mode})).unwrap();
        panel.app().run(paint, json!({"color": inks})).unwrap();
        panel.app().run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        panel.frame();
        panel.frame();
        let fields = |panel: &Panel| ["Cyan", "Magenta", "Yellow", "Black"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).unwrap_or_default());
        assert_eq!(fields(&panel), ["0", "100", "0", "0"], "{mode} stroke {stroke}: the fields show the stored inks");
        let [r, g, b] = working_cmyk(&cms::active()).unwrap().to_srgb([0.0, 1.0, 0.0, 0.0]);
        let start = panel.app().color_dialogs.pickers.last().unwrap().start;
        assert_eq!(start, Srgba::rgb(r, g, b), "{mode} stroke {stroke}: the inks show through the document's CMYK profile");
        panel.click_role("Yellow", Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("20");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert_eq!(fields(&panel), ["0", "100", "20", "0"], "{mode} stroke {stroke}: the typed ink changes alone");
        let (ctx, id) = (panel.ctx().clone(), id(&panel.app()));
        assert!(panel.app().dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id)));
        panel.frame();
        let (fill, line) = crate::panels::current_paints(&panel.app());
        let got = if stroke { line } else { fill }.color();
        assert_eq!(got, Some(Color::cmyk(0.0, 1.0, 0.2, 0.0)), "{mode} stroke {stroke}: OK keeps the inks as shown");
    }
}

/// The CMYK fields show a picked CMYK swatch in its own inks, in an RGB and in a CMYK document, and a value typed into
/// one field changes that ink alone: the others are not worked out again from the swatch's RGB. The picker of the fill
/// and the one over a dialog's color row both do this.
#[test]
fn a_picked_cmyk_swatch_shows_its_inks_and_a_typed_ink_keeps_the_others() {
    use craft::color_ui::ui::ColorChoice;
    use craft::ui::contract::Role;

    use crate::dialogs::layer_options;
    use crate::tests::panel_harness::Panel;

    for (mode, fill) in [("rgb", true), ("cmyk", true), ("rgb", false)] {
        let case = format!("{mode}, fill {fill}");
        let (app, _) = app();
        let mut panel = Panel::new(crate::testing::windowed(app), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        panel.app().run("file.documentColorMode", json!({"mode": mode})).unwrap();
        let swatch = color_json(&Color::cmyk(0.1, 0.85, 0.35, 0.05));
        panel.app().run("swatch.new", json!({"name": "Own", "color": swatch})).unwrap();
        if fill {
            panel.app().run("ui.colorPicker", json!({"stroke": false})).unwrap();
        } else {
            let mut app = panel.app();
            let layer = app.session.doc().unwrap().doc.layers[0].id;
            app.run(layer_options::KEY, json!({"id": layer.0})).unwrap();
            let request = ColorRequest::new(ColorChoice::CUSTOM_KEY, srgba(&Color::WHITE));
            app.dialogs().unwrap().with(|h| h.get_mut::<layer_options::LayerOptionsDialog>().unwrap().color_request = Some(request));
        }
        panel.frame();
        panel.frame();
        let index = panel.app().color_dialogs.pickers.last().unwrap().view[0].2.iter().position(|swatch| swatch.name == "Own").unwrap();
        let (ctx, picker) = (panel.ctx().clone(), id(&panel.app()));
        let dialogs = panel.app().dialogs().unwrap();
        for (field, value) in [("swatch", json!([0, index])), ("swatches", json!(false))] {
            dialogs.with(|h| h.set_json_field(&ctx, picker, field, value)).unwrap();
        }
        panel.frame();
        panel.frame();
        let fields = |panel: &Panel| ["Cyan", "Magenta", "Yellow", "Black"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).unwrap_or_default());
        assert_eq!(fields(&panel), ["10", "85", "35", "5"], "{case}: the fields show the swatch's inks");
        panel.click_role("Yellow", Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("20");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert_eq!(fields(&panel), ["10", "85", "20", "5"], "{case}: the typed ink changes alone");
        if fill {
            assert!(dialogs.with(|h| h.confirm_by_id(&ctx, picker)));
            panel.frame();
            let (painted, _) = crate::panels::current_paints(&panel.app());
            assert_eq!(painted.color(), Some(Color::cmyk(0.1, 0.85, 0.2, 0.05)), "{case}: OK paints the inks that the fields show");
        }
    }
}

/// A picker for a screen color converts its CMYK fields through the document's CMYK profile, in an RGB and in a CMYK
/// document: a swatch with one ink changed gives the color that these inks have on the canvas. The pickers of an
/// artboard's guide label, of a panel's color row and over a dialog with no drawing of its own all do this.
#[test]
fn a_changed_ink_gives_a_screen_color_through_the_document_s_cmyk_profile() {
    use craft::ui::contract::Role;
    use vectorcraft_engine::cmd::colormgmt::doc_cms;

    use crate::tests::panel_harness::Panel;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::a_changed_ink_gives_a_screen_color_through_the_document_s_cmyk_profile") {
        return;
    }
    let custom_of = |panel: &mut Panel, choice: &str| {
        panel.click_role(choice, Role::COMBO_BOX);
        for key in [egui::Key::End, egui::Key::Enter] {
            panel.key(key, egui::Modifiers::NONE);
        }
    };
    let changed = Color::cmyk(0.1, 0.85, 0.2, 0.05);
    for mode in ["rgb", "cmyk"] {
        for opener in ["Guide Label:", "Color:", "panel row"] {
            let case = format!("{opener} in {mode}");
            let (mut app, _) = app();
            app.run("file.documentColorMode", json!({"mode": mode})).unwrap();
            app.run("edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
            let swatch = color_json(&Color::cmyk(0.1, 0.85, 0.35, 0.05));
            app.run("swatch.new", json!({"name": "Own", "color": swatch, "keepModel": true})).unwrap();
            app.select_tool("artboard");
            crate::panels::artboards::select(&mut app, 0);
            let mut panel = Panel::new(crate::testing::windowed(app), |app, ui| {
                crate::panels::properties::show(app, ui);
                crate::tests::picks::dialogs(app, ui);
            });
            panel.room(egui::vec2(1280.0, 1100.0));
            match opener {
                "Guide Label:" => custom_of(&mut panel, opener),
                "Color:" => {
                    panel.app().run("ui.navigatorPanelOptions", json!({})).unwrap();
                    custom_of(&mut panel, opener);
                }
                _ => {
                    let row = ColorRow::Setting { targets: vec![], key: "lightColor".into(), opened: None };
                    open_for_panel(&mut panel.app(), ColorRequest::new("lightColor", Srgba::rgb(1.0, 1.0, 1.0)), row);
                }
            }
            panel.frame();
            let (dialogs, ctx) = (panel.app().dialogs().unwrap(), panel.ctx().clone());
            let picker = dialogs.with(|h| h.open_dialogs().last().unwrap().id);
            let (index, shown) = {
                let app = panel.app();
                let doc: &Document = &app.session.doc().unwrap().doc;
                let index = view_libraries(&app, Some(doc), true)[0].2.iter().position(|swatch| swatch.name == "Own");
                (index.unwrap(), doc_cms(doc).display_rgb(&changed))
            };
            for (field, value) in [("swatch", json!([0, index])), ("swatches", json!(false))] {
                dialogs.with(|h| h.set_json_field(&ctx, picker, field, value)).unwrap();
            }
            panel.frame();
            panel.frame();
            panel.click_role("Yellow", Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("20");
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            let inks = ["Cyan", "Magenta", "Yellow", "Black"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).unwrap_or_default());
            assert_eq!(inks, ["10", "85", "20", "5"], "{case}");
            let held = dialogs.with(|h| h.get_by_id::<ColorPickerDialog>(picker).and_then(ColorPickerDialog::current)).unwrap().color;
            let off = |rgb: [f32; 3]| held.to_rgb_array().iter().zip(rgb).map(|(a, b)| (a - b).abs()).reduce(f32::max).unwrap();
            assert!(off(shown) < 0.01, "{case}: {held:?} is not {shown:?}");
            let coated = CmykConverter::coated().to_srgb([0.1, 0.85, 0.2, 0.05]);
            assert!(off(coated) > 0.03, "{case}: another profile shows the inks differently, {coated:?}");
        }
    }
}

/// The picker holds a picked CMYK or Lab swatch in the swatch's own values.
#[test]
fn a_picked_swatch_fills_the_fields_in_its_own_model() {
    let (mut app, ctx) = app();
    let colors = [("Ink", Color::cmyk(0.1, 0.85, 0.35, 0.05)), ("Measured", Color::lab(55.0, 60.0, 35.0))];
    for (name, color) in &colors {
        app.run("swatch.new", json!({"name": name, "color": color_json(color), "keepModel": true})).unwrap();
    }
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let picker = id(&app);
    for (name, color) in &colors {
        pick_swatch_named(&mut app, &ctx, name);
        let held = app.dialogs().unwrap().with(|h| h.get_by_id::<ColorPickerDialog>(picker).and_then(ColorPickerDialog::current));
        assert_eq!(held.expect("the picker holds a color").model, Some(model_values(color)), "{name}");
    }
}

/// The picker `open` opens, showing its Color Swatches view over a document in `mode` that holds [`VIVID`] as the swatch
/// "Vivid".
fn swatch_view_panel(mode: &str, open: impl FnOnce(&mut VectorcraftApp)) -> crate::tests::panel_harness::Panel {
    let (mut app, _) = app();
    app.run("file.documentColorMode", json!({"mode": mode})).unwrap();
    app.run("swatch.new", json!({"name": "Vivid", "color": VIVID.to_hex(), "keepModel": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        pump(app, ui.ctx());
    });
    panel.room(egui::vec2(900.0, 700.0));
    open(&mut panel.app());
    let (picker, ctx) = (id(&panel.app()), panel.ctx().clone());
    panel.app().dialogs().unwrap().with(|h| h.set_json_field(&ctx, picker, "swatches", json!(true))).unwrap();
    panel.frame();
    panel
}

/// Clicks the swatch "Vivid" and gives the color the picker then holds.
fn pick_vivid(panel: &mut crate::tests::panel_harness::Panel) -> Srgba {
    panel.click("Vivid");
    let picker = id(&panel.app());
    let picked = panel.app().dialogs().unwrap().with(|h| h.get_by_id::<ColorPickerDialog>(picker).and_then(ColorPickerDialog::current));
    picked.expect("the picker holds a color").color
}

/// Over a CMYK document the Color Swatches view draws an out-of-gamut swatch as its nearest CMYK color, and a pick takes
/// the swatch's own color; over an RGB document the view draws the swatch's own color.
#[test]
fn a_cmyk_documents_swatch_view_draws_printable_colors_and_picks_stored_ones() {
    use crate::tests::panel_harness::{assert_shown_printable, previews_of};

    let open_fill = |app: &mut VectorcraftApp| drop(app.run("ui.colorPicker", json!({})).unwrap());
    let mut panel = swatch_view_panel("cmyk", open_fill);
    let printable = assert_shown_printable(&mut panel, VIVID, 1);
    // The picker shows its drawing's colors, whatever settings are active as it draws.
    let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
    cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
        assert_ne!(crate::panels::color::printable_color(true, VIVID).to_hex(), printable.to_hex(), "the profile reads the color differently");
        assert_eq!(previews_of(&mut panel, printable), 1, "the swatch draws the color a pick takes");
    });
    assert_eq!(pick_vivid(&mut panel), srgba(&VIVID), "the pick is the swatch's own color");

    let mut panel = swatch_view_panel("rgb", open_fill);
    assert_eq!(previews_of(&mut panel, VIVID), 1, "an RGB document's view shows the swatch itself");
}

/// A fill takes a Lab swatch in its own values, so the swatch draws as those print and not as its sRGB color prints.
#[test]
fn a_cmyk_documents_fill_picker_draws_a_lab_swatch_as_its_own_values_print() {
    let lab = Color::lab(50.0, 90.0, -90.0);
    let mut panel = swatch_view_panel("cmyk", |app| {
        app.run("swatch.edit", json!({"name": "Vivid", "color": color_json(&lab), "keepModel": true})).unwrap();
        app.run("ui.colorPicker", json!({})).unwrap();
    });
    let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&panel.app().session.doc().unwrap().doc);
    let own = crate::panels::color::printable_native_display(&profiles, &lab, srgba(&lab));
    let clipped = gamut_of(profiles).nearest(srgba(&lab)).unwrap();
    assert!(!own.same_rgb8(clipped), "the sRGB color of the swatch prints differently");
    assert_eq!(crate::tests::panel_harness::previews_of(&mut panel, Color::rgb(own.r, own.g, own.b)), 1);
}

/// A CMYK document's picker draws screen colors raw and art colors as they print.
#[test]
fn dialog_swatch_views_follow_the_use_of_the_color() {
    use crate::dialogs::{artboard_options, layer_options};
    use crate::tests::panel_harness::{assert_shown_printable, previews_of};
    use craft::color_ui::ui::ColorChoice;
    use craft::ui::runtime::requests::ColorRequest;

    for (artboard, key, printed) in
        [(false, ColorChoice::CUSTOM_KEY, false), (true, artboard_options::GUIDE_LABEL, false), (true, artboard_options::BACKGROUND, true)]
    {
        let mut panel = swatch_view_panel("cmyk", |app| {
            let request = ColorRequest::new(key, srgba(&Color::WHITE));
            if artboard {
                app.run("tool.options", json!({"tool": "artboard"})).unwrap();
                app.dialogs().unwrap().with(|h| {
                    h.get_mut::<artboard_options::ArtboardOptionsDialog>().unwrap().requests.request_color(request);
                });
            } else {
                let layer = app.session.doc().unwrap().doc.layers[0].id;
                app.run(layer_options::KEY, json!({"id": layer.0})).unwrap();
                app.dialogs().unwrap().with(|h| {
                    h.get_mut::<layer_options::LayerOptionsDialog>().unwrap().color_request = Some(request);
                });
            }
            let ctx = app.ui_ctx.clone().unwrap();
            frame(app, &ctx);
        });
        if printed {
            assert_shown_printable(&mut panel, VIVID, 1);
        } else {
            let printable = crate::panels::color::indicator_color(&panel.app(), VIVID);
            assert_ne!(printable.to_hex(), VIVID.to_hex());
            assert_eq!((previews_of(&mut panel, VIVID), previews_of(&mut panel, printable)), (1, 0), "{key}");
        }
    }
}

#[test]
fn artboard_color_picker_follows_the_opening_drawing() {
    use crate::dialogs::artboard_options::{ArtboardOptionsDialog, BACKGROUND};
    use crate::tests::panel_harness::previews_of;
    use craft::ui::runtime::requests::ColorRequest;
    use vectorcraft_engine::cmd::colormgmt::doc_cms;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::artboard_color_picker_follows_the_opening_drawing") {
        return;
    }
    for (opening_mode, front_mode) in [("cmyk", "rgb"), ("rgb", "cmyk")] {
        let mut printable = VIVID;
        let mut panel = swatch_view_panel(opening_mode, |app| {
            app.run("edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
            let profiles = doc_cms(&app.session.doc().unwrap().doc);
            let shown = gamut_of(profiles).nearest(srgba(&VIVID)).expect("outside the owner's gamut");
            printable = Color::from_hex(&shown.to_hex()).unwrap();
            assert_ne!(printable.to_hex(), VIVID.to_hex());

            app.run("tool.options", json!({"tool": "artboard"})).unwrap();
            app.run("file.new", json!({"width": 200, "height": 200, "colorMode": front_mode})).unwrap();
            app.run("document.activate", json!({"index": 1})).unwrap();
            let front_printable = printable_display(true, srgba(&VIVID));
            assert_ne!(shown.to_hex(), front_printable.to_hex(), "the two profiles print the color differently");
            app.run("swatch.new", json!({"name": "Front drawing only", "color": "#17683F", "keepModel": true})).unwrap();
            let ctx = app.ui_ctx.clone().unwrap();
            app.dialogs().unwrap().with(|h| {
                let parent = h.get_mut::<ArtboardOptionsDialog>().unwrap();
                parent.requests.request_color(ColorRequest::new(BACKGROUND, srgba(&Color::WHITE)));
            });
            frame(app, &ctx);
        });

        assert!(panel.shows("Vivid"), "the opening drawing's swatch is listed");
        assert!(!panel.shows("Front drawing only"), "the active drawing's swatch is absent");
        let previews = [printable, VIVID].map(|color| previews_of(&mut panel, color));
        let expected = if opening_mode == "cmyk" { [1, 0] } else { [0, 1] };
        assert_eq!(previews, expected, "{opening_mode} owner with {front_mode} in front");
    }
}

/// A picker opened from Artboard Options while its drawing is in the background shows that drawing's swatches through
/// its assigned RGB profile, not the front drawing's.
#[test]
fn artboard_color_picker_displays_swatches_through_the_opening_drawings_rgb_profile() {
    use crate::dialogs::artboard_options::{ArtboardOptionsDialog, BACKGROUND};
    use crate::dialogs::color_context::ColorContext;
    use crate::tests::panel_harness::previews_of;
    use craft::ui::runtime::requests::ColorRequest;

    if !crate::testing::in_own_process(
        "dialogs::color_picker::tests::artboard_color_picker_displays_swatches_through_the_opening_drawings_rgb_profile",
    ) {
        return;
    }
    let mut expected = None;
    let mut panel = swatch_view_panel("rgb", |app| {
        app.run("swatch.new", json!({"name": "Profile blue", "color": "#336699", "keepModel": true})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        let owner = &app.session.doc().unwrap().doc;
        let color = owner.swatches.iter().find(|s| s.name == "Profile blue").unwrap().paint.color().unwrap();
        let [r, g, b] = ColorContext::new(owner).profiles.display_rgb(&color);
        let owner_shown = Srgba::rgb(r, g, b);

        app.run("tool.options", json!({"tool": "artboard"})).unwrap();
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "rgb"})).unwrap();
        app.run("document.activate", json!({"index": 1})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
        let front_shown = srgba(&color);
        assert_ne!(owner_shown.to_hex(), front_shown.to_hex(), "the fixture must display differently in the two profiles");
        expected = Some([owner_shown, front_shown].map(|shown| Color::from_hex(&shown.to_hex()).unwrap()));

        app.dialogs().unwrap().with(|h| {
            let parent = h.get_mut::<ArtboardOptionsDialog>().unwrap();
            parent.requests.request_color(ColorRequest::new(BACKGROUND, srgba(&Color::WHITE)));
        });
        let ctx = app.ui_ctx.clone().unwrap();
        frame(app, &ctx);
    });

    assert!(panel.shows("Profile blue"));
    assert_eq!(expected.unwrap().map(|color| previews_of(&mut panel, color)), [1, 0]);
}

/// When a command assigns the drawing of an open picker another CMYK profile, the picker shows its swatches and fills its
/// CMYK fields through the new one. It keeps the color it holds, the swatch that was picked and the library it shows,
/// and OK with nothing changed keeps the fill.
#[test]
fn an_open_picker_follows_a_profile_assigned_to_its_drawing() {
    use crate::tests::panel_harness::{Panel, previews_of};
    use craft::ui::contract::Role;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::an_open_picker_follows_a_profile_assigned_to_its_drawing") {
        return;
    }
    let ink = Color::cmyk(0.7, 0.1, 0.4, 0.0);
    let mut panel = swatch_view_panel("cmyk", |app| {
        app.run("swatch.new", json!({"name": "Teal ink", "color": {"c": 70, "m": 10, "y": 40, "k": 0}})).unwrap();
        app.run("ui.colorPicker", json!({})).unwrap();
    });
    let shown = || [srgba(&ink), printable_display(true, srgba(&VIVID))].map(|color| Color::from_hex(&color.to_hex()).unwrap());
    let drawn = |panel: &mut Panel, colors: [Color; 2]| colors.map(|color| previews_of(panel, color));
    let set = |panel: &Panel, field: &str, value: Value| {
        let (ctx, picker) = (panel.ctx().clone(), id(&panel.app()));
        panel.app().dialogs().unwrap().with(|h| h.set_json_field(&ctx, picker, field, value)).unwrap();
    };
    let held = |panel: &Panel| {
        let picker = id(&panel.app());
        panel.app().dialogs().unwrap().with(|h| h.get_by_id::<ColorPickerDialog>(picker).and_then(StackDialog::json_fields)).unwrap()
    };
    let assign = |panel: &mut Panel, profile: &str| {
        panel.app().run("edit.assignProfile", json!({"cmyk": profile})).unwrap();
        panel.frame();
        panel.frame();
    };
    // The inks the CMYK fields give one color, in the Color Models view.
    let inks = |panel: &mut Panel| {
        set(panel, "swatches", json!(false));
        set(panel, "color", json!("#8a9a78"));
        panel.frame();
        panel.frame();
        ["Cyan", "Magenta", "Yellow", "Black"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).expect("a CMYK field"))
    };

    let before = shown();
    assert_eq!(drawn(&mut panel, before), [1, 1], "the ink and the printable color as the drawing opened");
    assign(&mut panel, cms::FOGRA52_CMYK);
    let after = shown();
    assert!(before.iter().zip(&after).all(|(before, after)| before.to_hex() != after.to_hex()), "the profiles show the colors differently");
    assert_eq!((drawn(&mut panel, before), drawn(&mut panel, after)), ([0, 0], [1, 1]), "after the drawing takes another profile");
    panel.click("Teal ink");
    assert_eq!(held(&panel)["color"], srgba(&ink).to_hex(), "a pick is the color the swatch shows");

    set(&panel, "library", json!(1));
    let kept = held(&panel);
    assert!(kept["swatch"].is_array(), "{kept}");
    assign(&mut panel, cms::GENERIC_CMYK);
    assert_eq!(held(&panel), kept, "the color, the picked swatch and the library stay");

    let generic = inks(&mut panel);
    assign(&mut panel, cms::FOGRA52_CMYK);
    let followed = inks(&mut panel);
    assert_ne!(followed, generic, "the two profiles give the color other inks");
    let (ctx, picker) = (panel.ctx().clone(), id(&panel.app()));
    panel.app().dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, picker));
    panel.frame();
    panel.app().run("ui.colorPicker", json!({})).unwrap();
    panel.frame();
    assert_eq!(followed, inks(&mut panel), "the inks a picker opened now gives");
    let picker = id(&panel.app());
    panel.app().dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, picker));
    panel.frame();

    panel.app().run("paint.setFill", json!({"color": {"c": 20, "m": 60, "y": 10, "k": 5}})).unwrap();
    panel.app().run("ui.colorPicker", json!({})).unwrap();
    panel.frame();
    assign(&mut panel, cms::GENERIC_CMYK);
    let picker = id(&panel.app());
    assert!(panel.app().dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, picker)));
    panel.frame();
    assert_eq!(crate::panels::current_paints(&panel.app()).0.color(), Some(Color::cmyk(0.2, 0.6, 0.1, 0.05)), "OK keeps the fill's inks");
}

/// An open picker of an RGB drawing shows its swatches through the RGB profile a command assigns the drawing.
#[test]
fn an_open_picker_of_an_rgb_drawing_follows_its_rgb_profile() {
    use crate::tests::panel_harness::previews_of;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::an_open_picker_of_an_rgb_drawing_follows_its_rgb_profile") {
        return;
    }
    let stored = Color::from_hex("#2a7b9d").unwrap();
    let mut panel = swatch_view_panel("rgb", |app| {
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        app.run("swatch.new", json!({"name": "Blue", "color": "#2a7b9d"})).unwrap();
        app.run("ui.colorPicker", json!({})).unwrap();
    });
    assert_eq!(previews_of(&mut panel, stored), 1, "in Display P3");
    let before = stored.to_hex();
    panel.app().run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
    panel.frame();
    panel.frame();
    assert_ne!(before, stored.to_hex(), "the two profiles show the swatch differently");
    let before = Color::from_hex(&before).unwrap();
    assert_eq!([before, stored].map(|color| previews_of(&mut panel, color)), [0, 1], "in sRGB");
}

/// The gamut warning of the fill's picker offers the nearest printable color of the drawing it opened on, also when
/// another one with other inks comes in front.
#[test]
fn a_fill_pickers_gamut_warning_keeps_its_own_drawings_inks() {
    use crate::tests::panel_harness::Panel;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::a_fill_pickers_gamut_warning_keeps_its_own_drawings_inks") {
        return;
    }
    let (mut app, _) = app();
    app.run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    app.run("edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
    app.run("paint.setFill", json!({"color": VIVID.to_hex()})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 700.0));
    panel.app().run("ui.colorPicker", json!({"stroke": false})).unwrap();
    panel.frame();
    let printable = |app: &VectorcraftApp| gamut(app).nearest(srgba(&VIVID)).expect("outside the gamut").to_hex();
    let own = printable(&panel.app());
    panel.app().run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
    assert_ne!(printable(&panel.app()), own, "the two profiles print the color differently");
    panel.click("Out of gamut for printing: click for the nearest printable color");
    let picker = id(&panel.app());
    let picked = panel.app().dialogs().unwrap().with(|h| h.get_by_id::<ColorPickerDialog>(picker).and_then(ColorPickerDialog::current));
    assert_eq!(picked.expect("the picker holds a color").color.to_hex(), own);
}

/// A script's picker for a CMYK document draws the view through that document's CMYK profile, also while an RGB document
/// is in front.
#[test]
fn a_script_pickers_swatch_view_draws_through_the_scripts_profile() {
    use crate::tests::panel_harness::previews_of;
    use vectorcraft_ui_dialogs::panels::color::GAMUT_MAPS;

    let profiles = (None, Some(cms::FOGRA52_CMYK.to_string()));
    let shown = |color: Srgba| Color::from_hex(&color.to_hex()).unwrap();
    let own = shown(gamut_of(script_inks(&profiles)).nearest(srgba(&VIVID)).expect("outside the script's gamut"));
    let front = shown(printable_display(true, srgba(&VIVID)));
    assert_ne!(own.to_hex(), front.to_hex(), "the two profiles print the color differently");

    let before = GAMUT_MAPS.get();
    let mut panel = swatch_view_panel("rgb", |app| {
        let doc = app.session.active().map(|state| state.doc.clone());
        open_for_script(app, Color::WHITE, true, profiles.clone(), doc.as_deref());
    });
    let mapped = GAMUT_MAPS.get();
    assert!(mapped > before, "the first frame maps the swatches");
    let previews = [own, front, VIVID].map(|color| previews_of(&mut panel, color));
    assert_eq!(previews, [1, 0, 0], "previews through the script's profile, the front one and as stored");
    panel.frame();
    assert_eq!(GAMUT_MAPS.get(), mapped, "later frames reuse the mapped swatches");
    assert_eq!(pick_vivid(&mut panel), srgba(&VIVID));
}

#[test]
fn a_script_picker_lists_swatches_from_its_document() {
    let (mut app, _ctx) = app();
    app.run("swatch.new", json!({"name": "Script document only", "color": "#112233"})).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    app.run("file.new", json!({})).unwrap();
    app.run("swatch.new", json!({"name": "Front document only", "color": "#3366cc"})).unwrap();

    open_for_script(&mut app, Color::BLACK, false, (None, None), Some(&doc));
    let open = app.color_dialogs.pickers.last().unwrap();
    let (.., swatches) = open.view.iter().find(|(key, ..)| key == swatchlib::DOCUMENT_SWATCHES).expect("the document's swatches");
    assert!(swatches.iter().any(|swatch| swatch.name == "Script document only"));
    assert!(!swatches.iter().any(|swatch| swatch.name == "Front document only"));
}

/// The raster options Export As shows draw their custom background as the chosen format writes it, not as the CMYK
/// document prints it, and their colors belong to the drawing that opened Export As while another one is in front.
#[test]
fn export_as_raster_options_draw_colors_for_the_chosen_format_and_drawing() {
    use crate::tests::panel_harness::{Panel, previews_of};

    if !crate::testing::in_own_process("dialogs::color_picker::tests::export_as_raster_options_draw_colors_for_the_chosen_format_and_drawing") {
        return;
    }
    let (app, _) = app();
    let mut panel = Panel::new(app, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        pump(app, ui.ctx());
    });
    panel.room(egui::vec2(1280.0, 1100.0));
    let ctx = panel.ctx().clone();
    // What the front drawing's profiles make of the picked color in a CMYK file.
    let in_inks = |panel: &Panel| {
        let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&panel.app().session.active().unwrap().doc);
        Color::from_hex(&raster_background_preview(&profiles, srgba(&VIVID)).to_hex()).unwrap()
    };
    panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    panel.app().run("edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
    let source_inks = in_inks(&panel);
    panel.app().run("prefs.set", json!({"key": "exportAsRasterOptions", "value": true})).unwrap();
    panel.app().run("file.exportAs", json!({"format": "png"})).unwrap();
    let dialogs = panel.app().dialogs().unwrap();
    let export_as = dialog_id(super::super::export_as::KIND);
    let set = |field: &str, value: Value| dialogs.with(|h| h.set_json_field(&ctx, export_as, field, value)).unwrap();
    // Whether the background row draws the color as picked, and whether it draws it in the source drawing's inks.
    let drawn = |panel: &mut Panel| {
        panel.frame();
        panel.frame();
        [VIVID, source_inks].map(|color| previews_of(panel, color) > 0)
    };

    set("background", json!(VIVID.to_hex()));
    assert_eq!(drawn(&mut panel), [true, false], "PNG writes screen colors, so the background draws as picked");
    set("format", json!("jpg"));
    set("background", json!(VIVID.to_hex()));
    set("colorModel", json!("rgb"));
    assert_eq!(drawn(&mut panel), [true, false], "an RGB JPEG draws the background as picked");
    set("colorModel", json!("cmyk"));
    assert_eq!(drawn(&mut panel), [false, true], "a CMYK JPEG draws the background in its inks");

    panel.app().run("file.new", json!({"width": 50, "height": 50, "colorMode": "cmyk"})).unwrap();
    assert_ne!(in_inks(&panel).to_hex(), source_inks.to_hex(), "the drawing now in front prints the color differently");
    assert_eq!(drawn(&mut panel), [false, true], "the background keeps the inks of the drawing that opened Export As");
}

/// Flag the stop that the picker recolors in a snapshot.
fn flag_stop(stops: &[StopLook], index: usize) -> Vec<StopLook> {
    let mut stops = stops.to_vec();
    if let Some(stop) = stops.get_mut(index) {
        stop.recolors = true;
    }
    stops
}

/// The picker recognizes a change of stop by its flag, offset and paint.
#[test]
fn a_gradient_stop_is_told_from_another_at_its_index() {
    let red = Color::from_hex("#ff0000").unwrap();
    let blue = Color::from_hex("#0000ff").unwrap();
    let green = Color::from_hex("#00ff00").unwrap();
    let look = |offset, color, opacity, swatch, tint| StopLook { offset, paint: (color, opacity, swatch, tint, None), recolors: false };
    let opaque = |offset, color| look(offset, color, 1.0, None, 1.0);
    let replaced = |then: &[StopLook], now: &[StopLook], index| stop_replaced(&flag_stop(then, index), &flag_stop(now, index));
    let then = [opaque(0.0, red), opaque(1.0, blue)];
    assert!(replaced(&then, &[opaque(0.0, blue), opaque(1.0, red)], 0), "the gradient was reversed");
    assert!(replaced(&then, &[opaque(0.0, blue), opaque(1.0, green)], 0), "reversed after a preview");
    assert!(!replaced(&then, &[opaque(0.0, blue), opaque(1.0, blue)], 0), "previewing another stop's color");
    assert!(!replaced(&then, &[opaque(0.0, red), opaque(1.0, green)], 0), "another stop was recolored");
    assert!(!replaced(&then, &then[..1], 0), "a later stop was removed");
    assert!(replaced(&then, &then[..1], 1), "the stop was removed");
    assert!(replaced(&then, &[opaque(0.0, green), then[0].clone(), then[1].clone()], 0), "a stop was inserted at the same offset");
    let shared = [opaque(0.0, red), opaque(0.0, red), opaque(1.0, blue)];
    assert!(replaced(&shared, &shared[1..], 0), "the first stop at a shared offset was removed");
    assert!(!stop_replaced(&[], &[]), "neither snapshot has the stop");
    assert!(stop_replaced(&flag_stop(&then, 0), &flag_stop(&then, 1)), "the flag moves to another stop");
    assert!(stop_replaced(&then, &flag_stop(&then, 0)), "only one list has a flagged stop");
    let transparent = |offset| look(offset, red, 0.0, None, 1.0);
    let fade = [opaque(0.0, red), transparent(1.0)];
    assert!(replaced(&fade, &[transparent(0.0), opaque(1.0, red)], 0), "the fade was reversed");
    let linked = |offset, name: &str, tint| look(offset, red, 1.0, Some(name.to_owned()), tint);
    assert!(
        replaced(&[linked(0.0, "A", 1.0), linked(1.0, "B", 1.0)], &[linked(0.0, "B", 1.0), linked(1.0, "A", 1.0)], 0),
        "the swatch links were reversed"
    );
    assert!(
        replaced(&[linked(0.0, "A", 0.25), linked(1.0, "A", 0.75)], &[linked(0.0, "A", 0.75), linked(1.0, "A", 0.25)], 0),
        "the tints were reversed without changing the colors"
    );
}

/// Two runs that merge in a preview are matched anew. Each other run keeps the picker's stop that it had when the picker
/// opened, or none, unless that stop was moved or removed. After an edit beside the picker that merges runs, the color goes to
/// the stops of the new match, so another stop counts then.
#[test]
fn runs_that_merge_leave_the_picked_stop_of_the_others_as_it_was() {
    let look = |offset, hex: &str| StopLook { offset, paint: (Color::from_hex(hex).unwrap(), 1.0, None, 1.0, None), recolors: false };
    let white = look(0.0, "#ffffff");
    let pair = |hex: &str| flag_stop(&[white.clone(), look(0.5, hex)], 1);
    let run = |start| (NodeId(7), start);
    let third = [white.clone(), look(0.25, "#00ff00"), look(0.75, "#808080"), look(1.0, "#000000")];
    let replaced = |opened: &[StopLook], now: &[StopLook], previewed| {
        let then = BTreeMap::from([(run(0), pair("#ff0000")), (run(2), pair("#0000ff")), (run(4), opened.to_vec())]);
        stop_runs_replaced(&then, &BTreeMap::from([(run(0), pair("#00ffff")), (run(4), now.to_vec())]), previewed)
    };
    let merges = |opened: &[StopLook], now: &[StopLook]| replaced(opened, now, true);
    let at = |index| flag_stop(&third, index);
    assert!(!replaced(&at(1), &at(1), false), "the same stop after another edit");
    assert!(!replaced(&third, &third, false), "no stop after another edit");
    for (opened, now) in [(third.to_vec(), at(3)), (at(1), at(2)), (at(1), third.to_vec())] {
        assert!(replaced(&opened, &now, false), "another edit changes which stop takes the color: {opened:?}, {now:?}");
    }
    assert!(!merges(&third, &at(3)), "a stop goes with the picker's only now");
    assert!(!merges(&at(1), &at(1)), "the same stop");
    assert!(!merges(&at(1), &at(2)), "another stop goes with the picker's now");
    assert!(!merges(&at(1), &third), "no stop goes with the picker's now");
    let mut moved = third.to_vec();
    moved[1].offset = 0.5;
    assert!(merges(&at(1), &flag_stop(&moved, 1)), "the stop was moved");
    let removed = [third[0].clone(), third[2].clone(), third[3].clone()];
    assert!(merges(&at(1), &flag_stop(&removed, 1)), "the stop was removed");
    assert!(merges(&at(3), &removed), "the run has no stop at that index now");
}

/// A run whose picked stop takes the color that the run before it has becomes part of that run in a preview, also when no
/// stop of the run before it goes with the picker's. Another opacity of that stop, another look or offset of another
/// stop, and an edit beside the picker are no such merge.
#[test]
fn a_recolored_run_merges_into_a_run_before_it_without_a_picked_stop() {
    let look = |offset, hex: &str| StopLook { offset, paint: (Color::from_hex(hex).unwrap(), 1.0, None, 1.0, None), recolors: false };
    let before = [look(0.0, "#ffffff"), look(0.5, "#00ffff"), look(1.0, "#000000")];
    let recolored = [look(0.0, "#ffffff"), look(0.5, "#ff0000"), look(1.0, "#000000")];
    let changed = |change: fn(&mut [StopLook])| {
        let mut stops = recolored.clone();
        change(&mut stops);
        stops
    };
    for (what, opened, previewed, replaced) in [
        ("the picked stop takes the color", recolored.clone(), true, false),
        ("an edit beside the picker", recolored.clone(), false, true),
        ("the picked stop has another opacity", changed(|stops| stops[1].paint.1 = 0.5), true, true),
        ("another stop has another color", changed(|stops| stops[2].paint.0 = Color::WHITE), true, true),
        ("another stop has another offset", changed(|stops| stops[2].offset = 0.75), true, true),
    ] {
        let run = |start| (NodeId(7), start);
        let then = BTreeMap::from([(run(0), before.to_vec()), (run(2), flag_stop(&opened, 1))]);
        let now = BTreeMap::from([(run(0), before.to_vec())]);
        assert_eq!(stop_runs_replaced(&then, &now, previewed), replaced, "{what}");
    }
}

#[test]
fn a_gradient_picker_opened_on_characters_recolors_only_them() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABBCC"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 2, "fill": "#8030c0"})).unwrap();
    let pick = |app: &mut VectorcraftApp, anchor, caret| {
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
    };
    let runs = |app: &VectorcraftApp| {
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        text.runs.iter().map(|run| (run.text.clone(), run.style.fill.clone())).collect::<Vec<_>>()
    };
    pick(&mut app, 2, 4);
    let before = runs(&app);
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { owner: None, characters: Some(_), defaults_only: false, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    pick(&mut app, 4, 6);
    assert!(target.paint_row_problem(&app).is_some(), "other characters with the same gradient");
    pick(&mut app, 2, 4);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let after = runs(&app);
    let texts: Vec<&str> = after.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(texts, ["AA", "BB", "CC"]);
    assert_eq!(after[0].1, before[0].1, "the solid characters");
    assert_eq!(after[2].1, before[1].1, "the other gradient characters");
    let Paint::Gradient(g) = &after[1].1 else { panic!("the selected characters keep a gradient") };
    assert!(g.gradient.stops.iter().any(|stop| stop.color.to_hex() == "#008000"));
}

#[test]
fn a_gradient_picker_targets_the_object_when_the_text_range_rounds_to_a_caret() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "Aé"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"id": id, "start": 1, "end": 2}));
    assert_eq!(app.session.proxy_text_selection(), None);
    let (target, _, _) = proxy_target(&app, false, None);
    assert!(matches!(target, Target::GradientStop { owner: Some((owner, _)), characters: None, .. } if owner == NodeId(id)));
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    assert_eq!(gradient_stop_hexes(&app, false)[0], "#008000");
}

#[test]
fn a_gradient_picker_on_characters_rejects_a_gradient_without_its_stop() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    app.run("paint.editGradient", json!({"kind": "linear", "stroke": false, "stops": stops})).unwrap();
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { characters: Some(_), index: 2, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    app.run("paint.editGradient", json!({"stroke": false, "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ffff00"}]})).unwrap();
    assert!(target.paint_row_problem(&app).is_some(), "the stop is gone");
    app.run("paint.editGradient", json!({"stroke": false, "stops": stops})).unwrap();
    assert!(target.paint_row_problem(&app).is_none(), "the stop is back");
    app.run("paint.editGradient", json!({"stroke": false, "kind": "freeform"})).unwrap();
    assert!(target.paint_row_problem(&app).is_some(), "a freeform gradient has points");
}

#[test]
fn a_gradient_stop_picker_rejects_an_object_converted_to_freeform() {
    let (mut app, ctx) = app();
    let stops: Vec<_> = (0..4).map(|i| json!({"offset": f64::from(i) / 3.0, "color": "#ff0000", "opacity": 1.0})).collect();
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { owner: Some(_), index: 1, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    app.run("paint.editGradient", json!({"stroke": false, "kind": "freeform"})).unwrap();
    assert!(target.paint_row_problem(&app).is_some());
}

#[test]
fn a_freeform_point_picker_on_whole_type_keeps_its_owner_after_selecting_characters() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "freeform"}})).unwrap();
    let select_second_run = |app: &mut VectorcraftApp| {
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
    };
    select_second_run(&mut app);
    app.run("paint.freeform.deletePoint", json!({"stroke": false, "index": 0})).unwrap();
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let index = app.session.proxy_freeform(false).unwrap().0.points.len() - 1;
    app.run("paint.freeform.selectPoint", json!({"index": index})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::FreeformPoint { owner: Some(_), characters: None, index: picked, .. } if picked == index), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());

    select_second_run(&mut app);
    assert_eq!(app.session.proxy_freeform(false).unwrap().0.points.len(), index);
    assert!(target.paint_row_problem(&app).is_none());
}

/// A color picked for a freeform point of whole type goes to the runs whose gradient has the point. A run whose gradient
/// has fewer points keeps its fill.
#[test]
fn a_freeform_point_picker_on_whole_type_leaves_out_a_run_without_the_point() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "freeform"}})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
    app.run("paint.freeform.deletePoint", json!({"stroke": false, "index": 0})).unwrap();
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let fills = |app: &VectorcraftApp| {
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        text.runs.iter().map(|run| run.style.fill.clone()).collect::<Vec<_>>()
    };
    let before = fills(&app);
    assert_eq!(before.len(), 2, "two runs with different gradients");
    let index = app.session.proxy_freeform(false).unwrap().0.points.len() - 1;
    app.run("paint.freeform.selectPoint", json!({"index": index})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let after = fills(&app);
    let Paint::Gradient(g) = &after[0] else { panic!("the first run keeps a gradient") };
    assert_eq!(g.freeform.as_ref().unwrap().points[index].color.to_hex(), "#008000");
    assert_eq!(after[1..], before[1..], "the run without the point");
}

#[test]
fn a_gradient_picker_checks_every_selected_run_after_a_preview_merge() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("type");
    let select = |app: &mut VectorcraftApp, start, end| {
        app.session.set_tool_option("textSelection", &json!({"id": id, "start": start, "end": end}));
    };
    select(&mut app, 0, 4);
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    app.run("paint.editGradient", json!({"kind": "linear", "stroke": false, "stops": stops})).unwrap();
    select(&mut app, 2, 4);
    app.run("paint.editGradient", json!({"stroke": false, "stop": {"index": 1, "color": "#8030c0"}})).unwrap();
    select(&mut app, 0, 4);
    let open = |app: &mut VectorcraftApp| {
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(app, &ctx);
        let target = app.color_dialogs.pickers.last().unwrap().target.clone();
        assert!(matches!(target, Target::GradientStop { characters: Some(_), index: 1, .. }), "{target:?}");
        assert_eq!(app.session.proxy_character_paints(false).len(), 2);
        assert!(target.paint_row_problem(app).is_none());
        target
    };
    let target = open(&mut app);
    set_hex(&mut app, &ctx, "#008000");
    assert_eq!(app.session.proxy_character_paints(false).len(), 1, "the preview merged the runs");
    assert!(target.paint_row_problem(&app).is_none());
    cancel(&mut app, &ctx);

    let target = open(&mut app);
    let selection = app.session.proxy_text_selection();
    app.session
        .edit("Remove stop", |doc, _| {
            let vectorcraft_doc::NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text fixture") };
            let Paint::Gradient(g) = &mut text.runs[1].style.fill else { panic!("gradient fixture") };
            g.gradient.stops.remove(1);
            Ok(())
        })
        .unwrap();
    assert_eq!(app.session.proxy_text_selection(), selection);
    assert!(target.paint_row_problem(&app).is_some(), "the second run lost its stop");
}

/// Give the characters of run `run` of type object `id` after its first one another size, which makes them a run of their own.
fn split_run(app: &mut VectorcraftApp, id: u64, run: usize) {
    let split = app.session.edit("Split", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        let mut second = text.runs[run].clone();
        second.text = text.runs[run].text.split_off(1);
        second.style.size = 30.0;
        text.runs.insert(run + 1, second);
        Ok(())
    });
    split.unwrap();
}

/// The picker's stop has another index in the second run. A color that makes the two runs equal merges them, and OK applies it
/// in one undo step, also after an edit beside the picker that splits the run behind the selected characters. A second run that
/// took the stops of the first one in another way stops the picker.
#[test]
fn a_gradient_picker_merges_runs_whose_stops_have_different_indices() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABBCC"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("type");
    let select = |app: &mut VectorcraftApp, start, end| {
        app.session.set_tool_option("textSelection", &json!({"id": id, "start": start, "end": end}));
    };
    let stops = |stops: [(&str, f64); 4]| json!(stops.map(|(color, offset)| json!({"color": color, "offset": offset})));
    let edit = |app: &mut VectorcraftApp, params: Value| app.run("paint.editGradient", params).unwrap();
    select(&mut app, 0, 4);
    let first = stops([("#ffffff", 0.0), ("#ff0000", 0.25), ("#00ff00", 0.75), ("#000000", 1.0)]);
    edit(&mut app, json!({"kind": "linear", "stroke": false, "stops": first}));
    select(&mut app, 2, 4);
    let second = stops([("#ffffff", 0.0), ("#0000ff", 0.25), ("#00ff00", 0.375), ("#000000", 1.0)]);
    edit(&mut app, json!({"stroke": false, "stops": second}));
    select(&mut app, 0, 4);
    // The second stops go together. The one of the second run passes its neighbor.
    edit(&mut app, json!({"stroke": false, "stop": {"index": 1, "offset": 0.5, "matching": true}}));
    select(&mut app, 2, 4);
    for (index, offset) in [(2, 0.75), (1, 0.5)] {
        edit(&mut app, json!({"stroke": false, "stop": {"index": index, "offset": offset}}));
    }
    select(&mut app, 0, 4);
    let paints = |app: &VectorcraftApp| app.session.proxy_character_paints(false).into_iter().map(|(_, _, paint)| paint.clone()).collect::<Vec<_>>();
    let before = paints(&app);
    let colors = |paint: &Paint| picker_ramp(paint.clone()).iter().map(|stop| stop.color.to_hex()).collect::<Vec<_>>();
    let want = [["#ffffff", "#ff0000", "#00ff00", "#000000"], ["#ffffff", "#00ff00", "#0000ff", "#000000"]];
    assert_eq!(before.iter().map(colors).collect::<Vec<_>>(), want);
    let open = |app: &mut VectorcraftApp| {
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(app, &ctx);
        let target = app.color_dialogs.pickers.last().unwrap().target.clone();
        let Target::GradientStop { stops, .. } = &target else { panic!("expected a stop, got {target:?}") };
        let flagged: Vec<_> = stops.values().map(|stops| stops.iter().position(|stop| stop.recolors)).collect();
        assert_eq!(flagged, [Some(1), Some(2)], "the picker's stop in each run");
        target
    };

    let target = open(&mut app);
    split_run(&mut app, id, 2);
    let steps = undo_len(&app);
    set_hex(&mut app, &ctx, "#00ff00");
    assert_eq!(paints(&app).len(), 1, "the preview merged the runs");
    assert_eq!(target.paint_row_problem(&app), None);
    ok(&mut app, &ctx);
    assert_eq!(paints(&app).iter().map(colors).collect::<Vec<_>>(), [["#ffffff", "#00ff00", "#00ff00", "#000000"]]);
    assert_eq!(undo_len(&app), steps + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(paints(&app), before);

    let target = open(&mut app);
    select(&mut app, 2, 4);
    let moved = stops([("#ffffff", 0.0), ("#ff0000", 0.5), ("#00ff00", 0.75), ("#000000", 1.0)]);
    edit(&mut app, json!({"stroke": false, "stops": moved}));
    select(&mut app, 0, 4);
    assert_eq!(paints(&app).len(), 1, "both runs have the stops of the first one");
    assert!(target.paint_row_problem(&app).is_some(), "the second run has other stops");
}

/// The third selected run lost the picker's stop before the picker opened. A color merges the two other runs, and the third one
/// stays as it is: the next color shows too, and OK keeps it in one undo step. An edit beside the picker that splits the first
/// run stops the picker, since a stop of the third run then goes with the picker's, and the third run stays as it is.
#[test]
fn a_gradient_picker_goes_on_when_runs_merge_beside_one_without_its_stop() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABBCC"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("type");
    let select = |app: &mut VectorcraftApp, start, end| {
        app.session.set_tool_option("textSelection", &json!({"id": id, "start": start, "end": end}));
    };
    let edit = |app: &mut VectorcraftApp, params: Value| app.run("paint.editGradient", params).unwrap();
    let stop = |color: &str, offset: f64| json!({"color": color, "offset": offset});
    let four = [stop("#ffffff", 0.0), stop("#ff0000", 0.25), stop("#00ff00", 0.75), stop("#000000", 1.0)];
    let five = [stop("#ffffff", 0.0), stop("#ff0000", 0.25), stop("#00ff00", 0.75), stop("#808080", 0.875), stop("#000000", 1.0)];
    select(&mut app, 0, 4);
    edit(&mut app, json!({"kind": "linear", "stroke": false, "stops": four}));
    select(&mut app, 2, 4);
    edit(&mut app, json!({"stroke": false, "stop": {"index": 1, "color": "#0000ff"}}));
    select(&mut app, 4, 6);
    edit(&mut app, json!({"kind": "linear", "stroke": false, "stops": five}));
    select(&mut app, 0, 6);
    // The first four stops of each run go together. The fifth one of the third run goes with none.
    edit(&mut app, json!({"stroke": false, "stop": {"index": 1, "offset": 0.5, "matching": true}}));
    select(&mut app, 4, 6);
    edit(&mut app, json!({"stroke": false, "stop": {"index": 1, "action": "remove"}}));
    select(&mut app, 0, 6);
    let paints = |app: &VectorcraftApp| app.session.proxy_character_paints(false).into_iter().map(|(_, _, paint)| paint.clone()).collect::<Vec<_>>();
    let colors = |app: &VectorcraftApp| {
        let hexes = |paint: Paint| picker_ramp(paint).iter().map(|stop| stop.color.to_hex()).collect::<Vec<_>>();
        paints(app).into_iter().map(hexes).collect::<Vec<_>>()
    };
    let before = paints(&app);
    let third = ["#ffffff", "#00ff00", "#808080", "#000000"];
    assert_eq!(colors(&app), [["#ffffff", "#ff0000", "#00ff00", "#000000"], ["#ffffff", "#0000ff", "#00ff00", "#000000"], third]);

    let open = |app: &mut VectorcraftApp| {
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(app, &ctx);
        let target = app.color_dialogs.pickers.last().unwrap().target.clone();
        let Target::GradientStop { stops, .. } = &target else { panic!("expected a stop, got {target:?}") };
        let flagged: Vec<_> = stops.values().map(|stops| stops.iter().position(|stop| stop.recolors)).collect();
        assert_eq!(flagged, [Some(1), Some(1), None], "the picker's stop in each run");
        target
    };
    let target = open(&mut app);
    let steps = undo_len(&app);
    for color in ["#00ffff", "#ff8000"] {
        set_hex(&mut app, &ctx, color);
        assert_eq!(colors(&app), [["#ffffff", color, "#00ff00", "#000000"], third], "the preview of {color}");
        assert_eq!(target.paint_row_problem(&app), None, "after {color}");
    }
    ok(&mut app, &ctx);
    assert_eq!(colors(&app), [["#ffffff", "#ff8000", "#00ff00", "#000000"], third]);
    assert_eq!(undo_len(&app), steps + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(paints(&app), before);

    let target = open(&mut app);
    let selection = app.session.proxy_text_selection();
    split_run(&mut app, id, 0);
    assert_eq!(app.session.proxy_text_selection(), selection);
    let split = [before[0].clone(), before[0].clone(), before[1].clone(), before[2].clone()];
    assert_eq!(paints(&app), split);
    assert!(target.paint_row_problem(&app).is_some(), "the color would go to a stop of the third run");
    set_hex(&mut app, &ctx, "#00ffff");
    assert_eq!(paints(&app)[3], split[3], "the third run");
}

#[test]
fn a_freeform_point_is_told_from_another_at_its_index() {
    let at = |xs: &[f64]| xs.iter().map(|x| Point::new(*x, 0.0)).collect::<Vec<_>>();
    let then = at(&[0.0, 10.0, 25.0]);
    assert!(!point_replaced(&then, &at(&[0.0, 15.0, 25.0]), 1), "only the point moved");
    assert!(!point_replaced(&then, &at(&[0.0, 10.0]), 1), "a later point was deleted");
    assert!(!point_replaced(&then, &at(&[10.0, 20.0, 35.0]), 1), "the art moved by the distance between two points");
    assert!(!point_replaced(&then, &at(&[1.0, 21.0, 51.0]), 1), "the art was scaled");
    assert!(!point_replaced(&then, &at(&[0.0, 20.0, 50.0]), 1), "the art was scaled about its first point");
    assert!(!point_replaced(&at(&[0.0, 10.0, 20.0, 35.0]), &at(&[0.0, 20.0, 40.0, 70.0]), 1), "the scaled point lands on an old point");
    assert!(point_replaced(&then, &at(&[0.0, 25.0]), 1), "the point was deleted");
    assert!(point_replaced(&then, &at(&[0.0, 25.0, 40.0]), 1), "the point was deleted and another one added");
    assert!(point_replaced(&then, &at(&[0.0, 10.0]), 2), "the last point was deleted");
    assert!(point_replaced(&at(&[0.0, 10.0, 10.0]), &at(&[0.0, 10.0]), 1), "one coincident point was deleted");
}

/// Two stops can share an offset: the second does not stand for the first once that is deleted.
#[test]
fn a_gradient_picker_does_not_recolor_a_stop_at_the_same_offset() {
    let (mut app, ctx) = app();
    let stop = |offset: f64, color: &str| json!({"offset": offset, "color": color});
    let stops = json!([stop(0.0, "#ff0000"), stop(0.5, "#00ff00"), stop(0.5, "#0000ff"), stop(1.0, "#ffff00")]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { index: 1, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    let fewer = json!([stop(0.0, "#ff0000"), stop(0.5, "#0000ff"), stop(1.0, "#ffff00")]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": fewer})).unwrap();
    assert!(target.paint_row_problem(&app).is_some());
}

#[test]
fn a_gradient_picker_does_not_recolor_a_reversed_gradient() {
    let (mut app, ctx) = app();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { index: 0, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    app.run("paint.editGradient", json!({"stroke": false, "reverse": true})).unwrap();
    assert!(target.paint_row_problem(&app).is_some());
    let (before, steps) = (app.session.doc().unwrap().doc.clone(), undo_len(&app));
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(undo_len(&app), steps);
}

/// A picker does not recolor the freeform point or stop that takes its index when the one it opened on is deleted, on
/// selected characters, on a whole object, and on the second of two selected objects alone.
#[test]
fn a_gradient_picker_does_not_recolor_what_took_its_index() {
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    let fewer = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ffff00"}]);
    let cases = [
        ("characters", "freeform"),
        ("object", "freeform"),
        ("characters", "linear"),
        ("object", "linear"),
        ("second", "linear"),
        ("type", "linear"),
    ];
    for (on, kind) in cases {
        let case = format!("{on}, {kind}");
        let (mut app, ctx) = app();
        let type_at =
            |app: &mut VectorcraftApp, x: f64| app.run("text.create", json!({"x": x, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
        let mut second = None;
        match on {
            "characters" => {
                let id = type_at(&mut app, 20.0);
                app.select_tool("type");
                app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
            }
            "second" | "type" => {
                let ids = [20.0, 120.0].map(|x| match on {
                    "type" => type_at(&mut app, x),
                    _ => app.run("shape.rectangle", json!({"x": x, "y": 70, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap(),
                });
                app.run("select.set", json!({"ids": ids})).unwrap();
                second = Some(ids[1]);
            }
            _ => {}
        }
        app.run("paint.setFill", json!({"gradient": {"kind": kind, "stops": stops.clone()}})).unwrap();
        let (select, delete, mut params) = match kind {
            "freeform" => ("paint.freeform.selectPoint", "paint.freeform.deletePoint", json!({"index": 1, "stroke": false})),
            _ => ("gradient.selectStop", "paint.editGradient", json!({"stops": fewer.clone(), "stroke": false})),
        };
        if let Some(id) = second {
            params["ids"] = json!([id]);
        }
        let open = |app: &mut VectorcraftApp| {
            app.run(select, json!({"index": 1})).unwrap();
            app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
            frame(app, &ctx);
            let target = app.color_dialogs.pickers.last().unwrap().target.clone();
            assert!(matches!(target, Target::FreeformPoint { index: 1, .. } | Target::GradientStop { index: 1, .. }), "{case}: {target:?}");
            assert!(target.paint_row_problem(app).is_none(), "{case}");
            target
        };
        let target = open(&mut app);
        set_hex(&mut app, &ctx, "#008000");
        assert!(target.paint_row_problem(&app).is_none(), "{case}: its own preview");
        cancel(&mut app, &ctx);

        let target = open(&mut app);
        app.run("object.move", json!({"dx": 7, "dy": 3})).unwrap();
        assert!(target.paint_row_problem(&app).is_none(), "{case}: the art moved with its gradient");
        app.run(delete, params).unwrap();
        assert!(target.paint_row_problem(&app).is_some(), "{case}");
        let (before, steps) = (app.session.doc().unwrap().doc.clone(), undo_len(&app));
        set_hex(&mut app, &ctx, "#008000");
        ok(&mut app, &ctx);
        assert_eq!(app.session.doc().unwrap().doc, before, "{case}");
        assert_eq!(undo_len(&app), steps, "{case}");
        assert_eq!(app.ui.status, "The gradient changed while the Color Picker was open. Reopen this dialog to continue.", "{case}");
    }
}

#[test]
fn a_gradient_picker_opened_on_type_keeps_its_gradient_when_characters_are_selected() {
    let (mut app, _) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    let owner = app.session.proxy_source_id(false);
    let original = current_gradient_stops(&app, false, owner, false).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
    let stops = json!([{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#ffff00"}]);
    app.run("paint.editGradient", json!({"stops": stops})).unwrap();
    assert_ne!(current_gradient_stops(&app, false, None, false).unwrap(), original, "the proxy shows the selected characters");
    assert_eq!(current_gradient_stops(&app, false, owner, false).unwrap(), original, "the type object's own gradient");
}

#[test]
fn a_gradient_picker_opened_on_type_recolors_all_of_it_after_characters_are_selected() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
    let first_stop = |paint: &Paint| match paint {
        Paint::Gradient(g) => g.gradient.stops[0].color.to_hex(),
        other => panic!("expected a gradient, got {other:?}"),
    };
    let runs: Vec<_> = text.runs.iter().map(|run| (run.text.clone(), first_stop(&run.style.fill))).collect();
    assert_eq!(runs, [("AABB".to_string(), "#008000".to_string())]);
}

#[test]
fn a_gradient_picker_recolors_the_frame_with_solid_or_gradient_characters() {
    for (kind, paint) in [
        ("solid", json!({"color": "#8030c0"})),
        ("gradient", json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})),
    ] {
        let (mut app, ctx) = app();
        let object = area_type(&mut app);
        app.run("select.set", object.clone()).unwrap();
        app.run("paint.setFill", paint).unwrap();
        let characters = paint_of(&app, false);

        app.run("select.typePath", object.clone()).unwrap();
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
        app.run("paint.editGradient", json!({"kind": "linear", "stops": stops, "stroke": false})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        let target = &app.color_dialogs.pickers.last().unwrap().target;
        assert!(
            matches!(target, Target::GradientStop { owner: Some((_, Some(0))), type_paths, index: 1, .. } if type_paths.len() == 1),
            "{kind}: {target:?}"
        );
        assert!(target.paint_row_problem(&app).is_none(), "{kind}");

        let steps = undo_len(&app);
        set_hex(&mut app, &ctx, "#008000");
        ok(&mut app, &ctx);
        assert_eq!(undo_len(&app), steps + 1, "{kind}");
        let Paint::Gradient(frame) = paint_of(&app, false) else { panic!("expected a frame gradient") };
        assert_eq!(frame.gradient.stops[0].color.to_hex(), "#ffffff", "{kind}");
        assert_eq!(frame.gradient.stops[1].color.to_hex(), "#008000", "{kind}");
        app.run("select.set", object).unwrap();
        assert_eq!(paint_of(&app, false), characters, "{kind}");
    }
}

/// With an active frame row, the picker counts in the gradient on the tool's bar.
#[test]
fn a_frame_picker_recolors_the_partner_in_the_active_row() {
    let (mut app, ctx) = app();
    let mut create = |kind, neighbor| {
        let object = area_type(&mut app);
        app.run("select.typePath", object.clone()).unwrap();
        app.run("paint.editGradient", json!({"kind": kind, "stroke": false, "stops": paired_picker_stops(neighbor)})).unwrap();
        object["ids"][0].as_u64().unwrap()
    };
    let first = create("linear", 0.6);
    let second = create("linear", 0.9);
    app.run("select.typePath", json!({"ids": [first, second]})).unwrap();
    move_picker_pair(&mut app);
    let contour = area_type(&mut app);
    app.run("select.typePath", contour.clone()).unwrap();
    app.run("paint.editGradient", json!({"kind": "contour", "stroke": false, "stops": paired_picker_stops(0.9)})).unwrap();
    let contour = contour["ids"][0].as_u64().unwrap();
    app.run("select.typePath", json!({"ids": [contour, first, second]})).unwrap();
    app.select_tool("gradient");
    app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    let ramps = |app: &VectorcraftApp| {
        let doc = &app.session.doc().unwrap().doc;
        [first, second].map(|id| {
            let vectorcraft_doc::NodeKind::Text(t) = &doc.node(NodeId(id)).unwrap().kind else { panic!("expected a text frame") };
            picker_ramp(t.type_path_appearance().unwrap().fill_paint())
        })
    };
    let mut expected = ramps(&app);
    assert_eq!((expected[0][2].offset, expected[1][1].offset), (0.7, 0.7));
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { owner: Some((id, Some(0))), index: 2, .. } if id.0 == first), "{target:?}");
    app.run("appearance.setActiveItem", json!({"index": null})).unwrap();
    let changed = "The gradient changed while the Color Picker was open. Reopen this dialog to continue.";
    assert_eq!(target.paint_row_problem(&app), Some(changed), "no active row");
    app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
    assert_eq!(target.paint_row_problem(&app), None);
    let steps = undo_len(&app);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let color = Color::from_hex("#008000").unwrap();
    expected[0][2].set_color(color, None);
    expected[1][1].set_color(color, None);
    assert_eq!(ramps(&app), expected);
    assert_eq!(undo_len(&app), steps + 1);
}

#[test]
fn a_point_picker_detects_a_point_deleted_from_the_second_frame() {
    let (mut app, _) = app();
    let first = area_type(&mut app);
    let second = area_type(&mut app);
    let both = json!({"ids": [first["ids"][0], second["ids"][0]]});
    app.run("select.typePath", both.clone()).unwrap();
    app.run("paint.editGradient", json!({"kind": "freeform", "stroke": false})).unwrap();
    let index = app.session.proxy_freeform(false).unwrap().0.points.len() - 1;
    app.run("paint.freeform.selectPoint", json!({"index": index})).unwrap();
    let (target, _, _) = proxy_target(&app, false, None);
    assert!(matches!(&target, Target::FreeformPoint { index: picked, .. } if *picked == index));
    assert!(target.paint_row_problem(&app).is_none());

    app.run("select.typePath", second).unwrap();
    app.run("paint.freeform.deletePoint", json!({"index": index, "stroke": false})).unwrap();
    app.run("select.typePath", both).unwrap();
    assert_eq!(app.session.proxy_freeform(false).unwrap().0.points.len(), index + 1);
    assert!(target.paint_row_problem(&app).is_some());
}

/// A picker for a stop or a point of several type frames stays valid when the same frames are selected again in another
/// order behind the first one. It does not when another frame comes first.
#[test]
fn a_frame_picker_accepts_its_frames_in_another_order() {
    for kind in ["linear", "freeform"] {
        let (mut app, _) = app();
        let [a, b, c] = [(); 3].map(|()| area_type(&mut app)["ids"][0].as_u64().unwrap());
        app.run("select.typePath", json!({"ids": [a, b, c]})).unwrap();
        app.run("paint.editGradient", json!({"kind": kind, "stroke": false, "stops": paired_picker_stops(0.6)})).unwrap();
        let (target, _, _) = proxy_target(&app, false, None);
        assert_eq!(matches!(target, Target::FreeformPoint { .. }), kind == "freeform", "{target:?}");

        for (later, accepted) in [([a, b, c], true), ([a, c, b], true), ([b, a, c], false)] {
            app.run("select.typePath", json!({"ids": later})).unwrap();
            assert_eq!(app.session.doc().unwrap().selection.objects, later.map(NodeId), "{kind}");
            assert_eq!(target.paint_row_problem(&app).is_none(), accepted, "{kind}: {later:?}");
        }
    }
}

#[test]
fn a_frame_gradient_picker_rejects_selecting_the_whole_type_object() {
    let (mut app, _) = app();
    let second = area_type(&mut app);
    let object = area_type(&mut app);
    app.run("select.set", object.clone()).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    let edit = json!({"kind": "linear", "stops": stops, "stroke": false});
    app.run("paint.editGradient", edit.clone()).unwrap();
    app.run("select.typePath", object.clone()).unwrap();
    app.run("paint.editGradient", edit).unwrap();
    let owner = app.session.proxy_source_id(false);
    let (target, _, _) = proxy_target(&app, false, None);
    assert!(matches!(&target, Target::GradientStop { type_paths, .. } if type_paths.len() == 1), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());

    app.run("select.typePath", json!({"ids": second["ids"], "mode": "add"})).unwrap();
    assert_eq!(app.session.proxy_source_id(false), owner);
    assert!(target.paint_row_problem(&app).is_some());

    app.run("select.set", object).unwrap();
    assert_eq!(app.session.proxy_source_id(false), owner);
    assert!(target.paint_row_problem(&app).is_some());
}
