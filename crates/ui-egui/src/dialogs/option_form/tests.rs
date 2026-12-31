use craft::ui::dialog::{HeldOk, StackDialog as _};
use serde_json::{Map, Value, json};

use super::super::live_paint_gaps;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;
use craft::ui::contract::Role;
use egui::{Key, Modifiers};
use vectorcraft_engine::Session;

use super::*;

#[test]
fn properties_commits_live_paint_options_to_the_active_tool() {
    let mut app = app();
    app.select_tool("livePaintBucket");
    let mut panel = Panel::new(app, crate::panels::properties::show);
    assert!(panel.shows("Paint Fills") && panel.shows("Tool Options…"));
    let options = |panel: &Panel, tool| panel.app().session.tool_options_of(tool);
    assert_eq!(options(&panel, "livePaintBucket")["paintFills"], json!(true));
    panel.click("Paint Fills");
    assert_eq!(options(&panel, "livePaintBucket")["paintFills"], json!(false));
    panel.app().select_tool("livePaintSelection");
    panel.frame();
    assert!(panel.shows("Select Fills") && !panel.shows("Paint Fills"));
    let before = options(&panel, "livePaintSelection")["selectFills"].as_bool().unwrap();
    panel.click("Select Fills");
    assert_eq!(options(&panel, "livePaintSelection")["selectFills"], json!(!before));
    assert_eq!(options(&panel, "livePaintBucket")["paintFills"], json!(false));
}

#[test]
fn live_paint_width_is_committed_before_the_canvas_handles_a_press() {
    for tool in ["livePaintBucket", "livePaintSelection"] {
        let mut app = app();
        app.select_tool(tool);
        let before = app.session.tool_options_of(tool)["width"].clone();
        let mut panel = Panel::new(app, crate::panels::properties::show);
        panel.focus("Width");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("5");
        assert_eq!(panel.app().session.tool_options_of(tool)["width"], before);
        crate::panels::properties::commit_tool_draft(&mut panel.app());
        assert_eq!(panel.app().session.tool_options_of(tool)["width"].as_f64(), Some(5.0));
    }
}

/// An app with a window context for the dialog host and a blank document.
pub(in crate::dialogs) fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// The pumps of the dialogs of the form, in the order a frame runs them.
pub(in crate::dialogs) fn pump_all(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    pump(app, &ctx);
    live_paint_gaps::pump(app, &ctx);
}

/// Whether the form is open.
pub(in crate::dialogs) fn is_open(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|host| host.is_open::<OptionForm>())
}

/// The fields of the open form, as automation lists them.
pub(in crate::dialogs) fn fields(app: &VectorcraftApp) -> Value {
    app.dialogs().unwrap().with(|host| host.get::<OptionForm>().expect("a dialog of the form is open").json_fields().unwrap())
}

/// Sets `field` of the open form as automation does.
pub(in crate::dialogs) fn set(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|host| {
        let id = host.get::<OptionForm>().expect("a dialog of the form is open").id();
        host.set_json_field(&ctx, id, field, value)
    })
}

/// Where the held OK of the open form stands.
pub(in crate::dialogs) fn held(app: &VectorcraftApp) -> Option<HeldOk> {
    app.dialogs().unwrap().with(|host| host.get::<OptionForm>().and_then(|form| form.held_state()))
}

/// Presses OK: the form files its values, the pumps answer them, and an accepted OK closes the dialog. Whether the
/// dialog closed; a refused OK leaves it open with the reason.
pub(in crate::dialogs) fn press_ok(app: &mut VectorcraftApp) -> bool {
    let ctx = app.ui_ctx.clone().unwrap();
    let host = app.dialogs().unwrap();
    host.with(|host| host.confirm::<OptionForm>(&ctx));
    pump_all(app);
    // Another OK after a refusal would file the refused values again.
    host.with(|host| host.get::<OptionForm>().and_then(|form| form.held_state()) == Some(HeldOk::Accepted) && host.confirm::<OptionForm>(&ctx))
}

/// Closes the open form as Cancel or Escape does, then runs the pumps, which release what the dialog held.
pub(in crate::dialogs) fn cancel(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|host| host.cancel::<OptionForm>(&ctx));
    pump_all(app);
}

#[test]
fn cancelling_a_shape_builder_gap_preset_keeps_the_custom_length_on_ok() {
    let mut app = app();
    app.run("tool.setOption", json!({"tool": "shapeBuilder", "values": {"gapDetection": true, "gapLength": 17}})).unwrap();
    let original = app.session.tool_options_of("shapeBuilder");
    let document = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1000.0, 1000.0));
    crate::toolbar::open_options(&mut panel.app(), "shapeBuilder").unwrap();
    panel.frame();
    let before = fields(&panel.app());
    panel.click_role("Gap Length", Role::COMBO_BOX);
    // Custom is the last entry: Up highlights the preceding Large preset.
    panel.key(Key::ArrowUp, Modifiers::NONE);
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(fields(&panel.app()), before, "the preset popup must not replace a custom numeric length");
    assert_eq!(panel.app().session.tool_options_of("shapeBuilder"), original);
    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(!is_open(&panel.app()));
    assert_eq!(panel.app().session.tool_options_of("shapeBuilder"), original);
    assert_eq!(panel.app().session.active().unwrap().doc, document);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
}

#[test]
fn bucket_width_escape_restores_the_draft_and_only_ok_sets_accepted_typing() {
    for commit in [false, true] {
        let app = app();
        let original = app.session.tool_options_of("livePaintBucket");
        let document = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        crate::toolbar::open_options(&mut panel.app(), "livePaintBucket").unwrap();
        panel.frame();
        let before = fields(&panel.app());
        panel.click_role("Width", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("9");
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(!is_open(&panel.app()), "Escape from the Width draft cancels the modal");
        assert_eq!(panel.app().session.tool_options_of("livePaintBucket"), original);
        crate::toolbar::open_options(&mut panel.app(), "livePaintBucket").unwrap();
        panel.frame();
        assert_eq!(fields(&panel.app()), before);
        panel.click_role("Width", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("9");
        assert_eq!(fields(&panel.app())["width"], 9.0, "typing proposes the width");
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert!(is_open(&panel.app()), "leaving the field keeps the dialog open");
        assert_eq!(fields(&panel.app()), before, "leaving the field on text that is not a number restores the opening width");
        if commit {
            panel.click_role("Width", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("9");
            panel.key(Key::Tab, Modifiers::NONE);
            assert_eq!(fields(&panel.app())["width"], 9.0);
        }
        assert_eq!(panel.app().session.tool_options_of("livePaintBucket"), original, "field edits remain draft values until OK");
        assert_eq!(panel.app().session.active().unwrap().doc, document);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!is_open(&panel.app()));
        assert_eq!(panel.app().session.tool_options_of("livePaintBucket")["width"], if commit { 9.0 } else { 4.0 });
        assert_eq!(panel.app().session.active().unwrap().doc, document);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    }
}

/// Normal Gap Options supplies numeric points. This hosted row fixture separately checks
/// the nullable length helper's contract, including restoring an empty opening value.
#[test]
fn a_nullable_length_row_restores_null_when_its_typing_is_canceled() {
    static NULL_LENGTH: OptionSpec = OptionSpec {
        key: "nullableLengthTest",
        title: || "Nullable Length".into(),
        tool: None,
        keys: &["length"],
        colors: &[],
        preview: false,
        body: |ui, rows| rows.length(ui, "length", "Length", 0.0..=72.0, true),
        inactive: |_, _| false,
        run: |_, _, _| Ok(Value::Null),
        cancelled: None,
    };
    let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 900.0));
    open(&mut *panel.app(), &NULL_LENGTH, Map::from_iter([("length".into(), Value::Null)]), Value::Null).unwrap();
    panel.frame();
    panel.click_role("Length", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("9 pt");
    assert_eq!(fields(&panel.app())["length"], 9.0, "the row still supports live proposals");
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(!is_open(&panel.app()));
    open(&mut *panel.app(), &NULL_LENGTH, Map::from_iter([("length".into(), Value::Null)]), Value::Null).unwrap();
    panel.frame();
    assert_eq!(fields(&panel.app())["length"], Value::Null);
    panel.click_role("Length", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("9 pt");
    assert_eq!(fields(&panel.app())["length"], 9.0);
    panel.type_text("x");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    assert!(is_open(&panel.app()), "leaving the field keeps the dialog open");
    assert_eq!(fields(&panel.app())["length"], Value::Null, "leaving the field on text that is not a length restores null");
}

/// Whether `a` and `b` are the same value, numbers by their value.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

/// One dialog of the table: the tool that opens it, what it opens on, what is set and what OK leaves.
struct Case {
    tool: &'static str,
    opens_on: Vec<(&'static str, Value)>,
    sets: Vec<(&'static str, Value)>,
    leaves: Vec<(&'static str, Value)>,
}

/// Double-clicking a tool opens its options on the tool's values; a field set and OK give them to the tool, which
/// keeps them across tools, and the dialog opens on them again.
#[test]
fn each_options_dialog_opens_on_its_tools_options_and_ok_sets_them() {
    let cases = [
        Case {
            tool: "livePaintBucket",
            opens_on: vec![
                ("paintFills", json!(true)),
                ("paintStrokes", json!(false)),
                ("cursorSwatchPreview", json!(true)),
                ("highlight", json!(true)),
                ("color", json!("#ff2a2a")),
                ("width", json!(4.0)),
            ],
            sets: vec![
                ("paintFills", json!(false)),
                ("paintStrokes", json!(true)),
                ("cursorSwatchPreview", json!(false)),
                ("color", json!("Green")),
                ("width", json!(8)),
            ],
            leaves: vec![
                ("paintFills", json!(false)),
                ("paintStrokes", json!(true)),
                ("cursorSwatchPreview", json!(false)),
                ("color", json!("#4fff4f")),
                ("width", json!(8.0)),
            ],
        },
        Case {
            tool: "livePaintSelection",
            opens_on: vec![("selectFills", json!(true)), ("selectStrokes", json!(true)), ("color", json!("#ff2a2a")), ("width", json!(4.0))],
            sets: vec![("selectFills", json!(false)), ("color", json!("Green")), ("width", json!(8))],
            leaves: vec![("selectFills", json!(false)), ("selectStrokes", json!(true)), ("color", json!("#4fff4f")), ("width", json!(8.0))],
        },
        Case {
            tool: "shapeBuilder",
            opens_on: vec![
                ("openFilledAsClosed", json!(true)),
                ("pickColorFrom", json!("swatches")),
                ("cursorSwatchPreview", json!(false)),
                ("selection", json!("freeform")),
                ("highlightFill", json!(true)),
                ("highlightStroke", json!(true)),
                ("highlightColor", json!("#ff4f4f")),
            ],
            sets: vec![
                ("openFilledAsClosed", json!(false)),
                ("pickColorFrom", json!("swatches")),
                ("cursorSwatchPreview", json!(true)),
                ("selection", json!("straightLine")),
                ("highlightFill", json!(false)),
                ("highlightColor", json!("Green")),
            ],
            leaves: vec![
                ("openFilledAsClosed", json!(false)),
                ("pickColorFrom", json!("swatches")),
                ("cursorSwatchPreview", json!(true)),
                ("selection", json!("straightLine")),
                ("highlightFill", json!(false)),
                ("highlightColor", json!("#4fff4f")),
            ],
        },
    ];
    for Case { tool, opens_on, sets, leaves } in cases {
        let mut app = app();
        crate::toolbar::open_options(&mut app, tool).unwrap();
        let shown = fields(&app);
        for (key, want) in &opens_on {
            assert!(same(&shown[*key], want), "{tool}: {key} opens on {want}, not {}", shown[*key]);
        }
        assert!(set(&app, "nope", json!(true)).is_err(), "{tool}: a key the dialog has not is refused");
        for (key, value) in sets {
            set(&app, key, value).unwrap_or_else(|e| panic!("{tool}: {e}"));
        }
        assert!(press_ok(&mut app), "{tool}: OK closes the dialog");
        assert!(!is_open(&app));
        // The tool keeps them while another tool is chosen, and the dialog opens on them again.
        app.select_tool("selection");
        let kept = app.session.tool_options_of(tool);
        for (key, want) in &leaves {
            assert!(same(&kept[*key], want), "{tool}: {key} stays {want}, not {}", kept[*key]);
        }
        crate::toolbar::open_options(&mut app, tool).unwrap();
        let shown = fields(&app);
        for (key, want) in &leaves {
            assert!(same(&shown[*key], want), "{tool}: {key} reopens on {want}, not {}", shown[*key]);
        }
    }
}

/// A row that takes no input refuses its field; a colour with an alpha part is refused at OK: the dialog stays
/// open with the reason and the tool's options stay as they were.
#[test]
fn a_disabled_row_refuses_its_field_and_a_bad_colour_keeps_the_dialog_open() {
    let mut app = app();
    crate::toolbar::open_options(&mut app, "livePaintBucket").unwrap();
    set(&app, "highlight", json!(false)).unwrap();
    assert!(set(&app, "color", json!("Green")).is_err(), "Color takes no input while Highlight is off");
    set(&app, "highlight", json!(true)).unwrap();
    set(&app, "color", json!("#ff000080")).unwrap();
    assert!(!press_ok(&mut app));
    assert!(is_open(&app));
    assert!(matches!(held(&app), Some(HeldOk::Refused(_))));
    assert_eq!(app.session.tool_options_of("livePaintBucket")["color"], json!("#ff2a2a"));
    set(&app, "color", json!("#ff0000")).unwrap();
    assert!(press_ok(&mut app));
    assert_eq!(app.session.tool_options_of("livePaintBucket")["color"], json!("#ff0000"));
}
