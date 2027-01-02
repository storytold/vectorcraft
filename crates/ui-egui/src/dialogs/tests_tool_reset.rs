//! The Reset button of the tool options windows: it puts the tool's defaults in the fields and leaves the window open, so
//! OK stores them and Cancel keeps the options as they were. A window that edits an object has no such button.

use serde_json::{Map, Value, json};

use super::tests::{app, fields, is_open, set, set_all};
use crate::tests::panel_harness::Panel;

/// The dialogs of the app in a window that fits the tallest of them.
fn panel() -> Panel {
    let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(1000.0, 1000.0));
    panel
}

/// Opens the options window of `tool` as a double-click on the tool does.
fn open(panel: &mut Panel, tool: &str) {
    crate::toolbar::open_options(&mut panel.app(), tool).unwrap_or_else(|e| panic!("{tool}: {e}"));
    panel.frame();
    panel.frame();
}

/// Presses the button `name` and draws the frames that take its answer.
fn press(panel: &mut Panel, name: &str) {
    panel.click(name);
    panel.frame();
    panel.frame();
}

/// What the rows of the open window show: its fields without the ones it keeps for itself.
fn shown(panel: &Panel) -> Map<String, Value> {
    let Value::Object(mut shown) = fields(&panel.app()) else { return Map::new() };
    shown.retain(|key, _| !key.starts_with("__"));
    shown
}

#[test]
fn reset_puts_the_defaults_back_and_cancel_keeps_the_saved_options() {
    let cases = [
        ("shapeBuilder", json!({"gapDetection": true, "gapLength": 17.0, "selection": "straightLine", "highlightColor": "#00ff00"})),
        ("livePaintBucket", json!({"paintFills": false, "paintStrokes": true, "color": "#00ff00", "width": 9.0})),
    ];
    for (tool, changed) in cases {
        let mut panel = panel();
        let defaults = panel.app().session.tool_options_of(tool);
        panel.app().run("tool.setOption", json!({"tool": tool, "values": changed})).unwrap();
        let saved = panel.app().session.tool_options_of(tool);
        assert_ne!(saved, defaults, "{tool}");

        open(&mut panel, tool);
        press(&mut panel, "Reset");
        assert!(is_open(&panel.app()), "{tool}: Reset leaves the window open");
        for (key, value) in shown(&panel) {
            assert_eq!(value, defaults[&key], "{tool}: {key}");
        }
        assert_eq!(panel.app().session.tool_options_of(tool), saved, "{tool}: Reset stores nothing");
        press(&mut panel, "Cancel");
        assert!(!is_open(&panel.app()), "{tool}");
        assert_eq!(panel.app().session.tool_options_of(tool), saved, "{tool}: Cancel keeps the saved options");

        // `ui.dialogReset` does the same and answers with the window as `ui.inspect` lists it. OK stores the defaults.
        open(&mut panel, tool);
        let reset = panel.app().run("ui.dialogReset", json!({})).unwrap();
        let ctx = panel.ctx().clone();
        let listed = crate::control::inspect(&panel.app(), &ctx)["dialogs"].as_array().and_then(|open| open.last().cloned());
        assert_eq!(Some(&reset), listed.as_ref(), "{tool}: the reply is the open window");
        for key in shown(&panel).keys() {
            assert_eq!(reset["fields"][key], defaults[key], "{tool}: {key} in the reply");
        }
        press(&mut panel, "OK");
        assert!(!is_open(&panel.app()), "{tool}");
        assert_eq!(panel.app().session.tool_options_of(tool), defaults, "{tool}: OK stores the defaults");
    }
}

/// Reset ends a number that is typed but not yet the field's value, so leaving the field does not put it back.
#[test]
fn reset_ends_what_is_typed_in_a_field() {
    let mut panel = panel();
    open(&mut panel, "livePaintBucket");
    let default = shown(&panel)["width"].clone();
    panel.click_role("Width", craft::ui::contract::Role::SPIN_BUTTON);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("9");
    assert_ne!(shown(&panel)["width"], default);
    press(&mut panel, "Reset");
    assert_eq!(shown(&panel)["width"], default);
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
    assert_eq!(shown(&panel)["width"], default);
}

/// Each window opens on the defaults in a new app. After other options are stored, Reset shows those values again and OK
/// stores them.
#[test]
fn each_tool_options_window_resets_to_what_a_new_app_opens_on() {
    let cases = [
        ("livePaintSelection", json!({"selectFills": false})),
        ("fillArea", json!({"openFilledAsClosed": false})),
        ("circle", json!({"center": false, "color": "red"})),
        ("curvatureCircle", json!({"snapTolerance": 9.0, "annotateRadius": false})),
        ("threePointArc", json!({"direction": true, "tangentSnap": false})),
        ("selectByPath", json!({"ignoreFillAreas": true})),
        ("eyedropper", json!({"sampleSize": "5"})),
        ("perspectiveGrid", json!({"position": "bottomRight", "anchorPoint": false})),
        ("blend", json!({"spacing": "steps", "steps": 22})),
        ("warp", json!({"width": 33.0, "intensity": 70.0})),
        ("wrinkle", json!({"horizontal": 40.0, "affectAnchors": true})),
        ("symbolSprayer", json!({"diameter": 120.0, "density": 7.0})),
        ("symbolStainer", json!({"intensity": 8.0, "method": "random"})),
        ("flare", json!({"diameter": 44.0, "raysOn": false})),
        ("lineSegment", json!({"length": 44.0, "fillLine": true, "join": true})),
        ("arc", json!({"lengthX": 44.0, "slope": 20.0, "baseAlong": "y"})),
        ("ellipse", json!({"anchors": 7})),
        ("rectangularGrid", json!({"width": 44.0, "rows": 9, "fill": true})),
        ("polarGrid", json!({"height": 44.0, "compound": true})),
        ("blobBrush", json!({"fidelity": 9.0, "size": 33.0})),
        ("anchorEraserBrush", json!({"size": 44.0, "pressure": true})),
        ("extendPath", json!({"mode": "arc"})),
        ("trimAtCrossings", json!({"join": false})),
        ("measureInspect", json!({"measureCurveNormalDivisions": 44})),
        ("tangentCircle", json!({"radius": 44.0, "center": false, "color": "green"})),
    ];
    for (tool, changed) in cases {
        let mut panel = panel();
        open(&mut panel, tool);
        let defaults = shown(&panel);
        for (field, value) in changed.as_object().unwrap() {
            set(&mut panel.app(), field, value.clone());
        }
        panel.frame();
        press(&mut panel, "OK");
        assert!(!is_open(&panel.app()), "{tool}: OK stores the options");

        open(&mut panel, tool);
        let stored = shown(&panel);
        assert_ne!(stored, defaults, "{tool}: the window opens on the stored options");
        press(&mut panel, "Reset");
        assert_eq!(shown(&panel), defaults, "{tool}: Reset leaves the window open on the defaults");
        press(&mut panel, "Cancel");
        open(&mut panel, tool);
        assert_eq!(shown(&panel), stored, "{tool}: Cancel after Reset keeps the stored options");
        press(&mut panel, "Reset");
        press(&mut panel, "OK");
        open(&mut panel, tool);
        assert_eq!(shown(&panel), defaults, "{tool}: OK after Reset stores the defaults");
    }
}

/// Reset in the Symbolism tools' window keeps the tool chosen there.
#[test]
fn symbolism_reset_keeps_the_chosen_tool() {
    let mut panel = panel();
    open(&mut panel, "symbolSprayer");
    set_all(&mut panel.app(), [("tool", json!("symbolSizer")), ("diameter", json!(120.0))]);
    panel.frame();
    press(&mut panel, "Reset");
    assert_eq!((&shown(&panel)["tool"], &shown(&panel)["diameter"]), (&json!("symbolSizer"), &json!(80.0)));
}

/// Eyedropper Options keeps the branches of its trees open or closed over Reset.
#[test]
fn eyedropper_reset_keeps_the_branches_as_they_are() {
    let mut panel = panel();
    open(&mut panel, "eyedropper");
    set_all(&mut panel.app(), [("__applyOpen", json!([false, false, false])), ("sampleSize", json!("5"))]);
    panel.frame();
    press(&mut panel, "Reset");
    let fields = fields(&panel.app());
    assert_eq!((&fields["__applyOpen"], &fields["sampleSize"]), (&json!([false, false, false]), &json!("1")));
}

/// The windows that edit an object or a preference of the app have no Reset button.
#[test]
fn a_window_that_edits_an_object_has_no_reset_button() {
    let mut panel = panel();
    crate::dialogs::tile_edge_color::open(&mut *panel.app()).unwrap();
    panel.frame();
    assert!(panel.shows("OK") && !panel.shows("Reset"));
    assert!(panel.app().run("ui.dialogReset", json!({})).is_err());
    press(&mut panel, "Cancel");

    panel.app().run("shape.flare", json!({"cx": 90, "cy": 90})).unwrap();
    open(&mut panel, "flare");
    assert!(panel.shows("OK") && !panel.shows("Reset"));
    press(&mut panel, "Cancel");

    for x in [10, 120] {
        panel.app().run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap();
    }
    panel.app().run("select.all", json!({})).unwrap();
    panel.app().run("object.blend.make", json!({})).unwrap();
    open(&mut panel, "blend");
    assert!(panel.shows("OK") && !panel.shows("Reset"));
}
