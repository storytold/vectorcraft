//! The dialogs the window's dialog host shows, driven through the whole-window frame.

use egui::accesskit::Role;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

include!("../tests/support/dialogs/tests.rs");

pub(super) use crate::testing::windowed as window;

fn can_reset(app: &VectorcraftApp) -> bool {
    let id = top(app).0;
    app.dialogs().expect("a window app").with(|host| host.can_reset_by_id(id))
}

fn reset(app: &mut VectorcraftApp) -> bool {
    let (id, ctx) = (top(app).0, app.ui_ctx.clone().expect("a window app"));
    let done = app.dialogs().expect("a window app").with(|host| host.reset_by_id(&ctx, id));
    frame(app, vec![]);
    done
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, |c| c.iter().filter(|c| !c.is_ruler_guide()).count())).sum()
}

#[test]
fn confirm_runs_each_dialogs_command() {
    let mut app = app();
    open_tool_dialog(&mut app, "star", json!({"x": 50, "y": 50}));
    set_all(&mut app, [("radius1", json!(40)), ("radius2", json!(20)), ("points", json!(6))]);
    assert!(confirm(&mut app));
    open_tool_dialog(&mut app, "lineSegment", json!({"x": 0, "y": 0}));
    set_all(&mut app, [("length", json!(30)), ("angle", json!(90))]);
    assert!(confirm(&mut app));
    assert_eq!(objects(&app), 2);
    app.run("select.all", json!({})).unwrap();
    // Scale with Uniform uses the horizontal value for both axes; Copy keeps the original.
    crate::menus::invoke(&mut app, "object.scale", json!({}));
    set_all(&mut app, [("sx", json!(200)), ("sy", json!(50)), ("uniform", json!(true)), ("copy", json!(true))]);
    assert!(confirm(&mut app));
    assert_eq!(objects(&app), 4);
    // The parameter dialog closes, then runs its command with the edited values.
    app.run("ui.paramDialog", json!({"command": "view.saved.new", "label": "New View", "params": {"name": "Close-up"}})).unwrap();
    assert!(confirm(&mut app));
    assert!(!is_open(&app));
    assert_eq!(app.session.doc().unwrap().doc.views.last().map(|v| v.name.as_str()), Some("Close-up"));
    let (command, params) = app.session.journal.last().unwrap();
    assert_eq!((command.as_str(), &params["name"]), ("view.saved.new", &json!("Close-up")));
    // New Document creates the document and closes.
    let docs = app.session.documents().len();
    app.run("file.newDialog", json!({})).unwrap();
    set_all(
        &mut app,
        [
            ("width", json!("300 pt")),
            ("height", json!("200 pt")),
            ("units", json!("Points")),
            ("name", json!("Card")),
            ("artboards", json!(1)),
            ("colorMode", json!("RGB")),
        ],
    );
    assert!(confirm(&mut app));
    assert!(!is_open(&app));
    assert_eq!(app.session.documents().len(), docs + 1);
}

/// A label followed by its value takes the UI language's colon (#7991): a style's attribute list shows one colon.
#[test]
fn label_and_value_colons_follow_the_ui_language() {
    let fr = crate::i18n::Lang::from_code("fr").unwrap();
    crate::i18n::set_current(fr);
    let attribute = super::form::attribute_line("fontSize", &json!(12));
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(attribute, format!("{}\u{a0}: 12", crate::i18n::tr(fr, "Font Size")));
    assert_eq!(super::form::attribute_line("fontSize", &json!(12)), "Font Size: 12");
}

/// Drop Shadow's, Inner Glow's and Outer Glow's Mode is a blend-mode menu of every mode the effect draws, opening on the
/// effect's default, in the dialog and in the Appearance panel's editor (the same rows over the stored values, where a
/// mode in another spelling shows as its menu entry). Picking Multiply in a glow's dialog stores `multiply`, and a mode
/// the menu lacks is refused as it is set.
#[test]
fn shadow_and_glow_dialogs_pick_mode_from_a_blend_mode_menu() {
    use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, ParamKind};
    let modes: Vec<String> = vectorcraft_doc::color::BlendMode::ALL.into_iter().map(vectorcraft_effects::blend_mode_id).collect();
    for (effect, default) in [("stylize.dropShadow", "multiply"), ("stylize.innerGlow", "screen"), ("stylize.outerGlow", "screen")] {
        let mut app = app();
        for editing in [false, true] {
            let cx = super::effect_params::EffectCx::new(&app, effect, editing);
            let rows = super::effect_params::effect_params(&cx, &DialogFields::new());
            let row = rows.iter().find(|p| p.key == "mode").unwrap_or_else(|| panic!("{effect}: a Mode row"));
            let ParamKind::Blend { modes: listed, default: shown, .. } = &row.kind else { panic!("{effect}: Mode is {:?}", row.kind) };
            let listed: Vec<String> = listed.iter().map(|(entry, _)| entry.key.clone()).collect();
            assert_eq!(listed, modes, "{effect}");
            assert_eq!(shown.as_deref(), Some(default), "{effect}");
            let stored = serde_json::Map::from_iter([("mode".to_string(), json!("Color Burn"))]);
            let fields = super::form::fields_of(&rows, &stored);
            assert_eq!(fields.get("mode"), Some(&FieldValue::from("colorBurn")), "{effect}");
        }
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("effect.dialog", json!({"effect": effect})).unwrap();
        settle(&mut app);
        assert_eq!(fields(&app)["mode"], json!(default), "{effect}");
        let (dialog, ctx) = (top(&app).0, app.ui_ctx.clone().expect("a window app"));
        let refused = app.dialogs().expect("a window app").with(|h| h.set_json_field(&ctx, dialog, "mode", json!("multipy")));
        assert!(refused.is_err(), "{effect}: a mode the menu lacks");
        let want = if default == "multiply" { "colorBurn" } else { "multiply" };
        let mode = if default == "multiply" { "Color Burn" } else { "Multiply" };
        let params = match effect {
            "stylize.dropShadow" => json!({"field": "mode", "value": mode}),
            "stylize.innerGlow" => json!({"dialog": dialog.value(), "fields": [{"field": "mode", "value": mode}]}),
            _ => json!({"dialog": dialog.value().to_string(), "fields": [{"field": "mode", "value": mode}]}),
        };
        crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.set", params);
        assert_eq!(fields(&app)["mode"], json!(want));
        frame(&mut app, vec![]);
        assert!(confirm(&mut app), "{effect}");
        let n = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        assert_eq!(n.appearance.effects[0].params["mode"], json!(want), "{effect}");
    }
}

#[test]
fn raster_filter_dialogs_preview_and_apply() {
    for (effect, key, value) in [
        ("artistic.cutout", "levels", "6"),
        ("artistic.neonGlow", "color", "#ff00ff"),
        ("artistic.posterEdges", "edgeThickness", "5"),
        ("artistic.smudgeStick", "strokeLength", "6"),
        ("artistic.sponge", "definition", "20"),
        ("artistic.watercolor", "texture", "2"),
        ("blur.radial", "method", "zoom"),
        ("blur.smart", "quality", "high"),
        ("blur.smart", "blurMode", "overlayEdge"),
        ("sharpen.unsharpMask", "amount", "120"),
        ("pixelate.colorHalftone", "channel1", "30"),
        ("pixelate.crystallize", "cellSize", "20"),
        ("pixelate.mezzotint", "type", "longLines"),
        ("pixelate.pointillize", "cellSize", "12"),
        ("sketch.basRelief", "lightDirection", "left"),
        ("sketch.charcoal", "thickness", "5"),
        ("sketch.conteCrayon", "texture", "brick"),
        ("sketch.conteCrayon", "foregroundLevel", "16"),
        ("sketch.halftonePattern", "patternType", "line"),
        ("sketch.photocopy", "darkness", "40"),
        ("sketch.stamp", "lightDarkBalance", "10"),
        ("sketch.plaster", "lightDirection", "bottomLeft"),
        ("texture.craquelure", "crackDepth", "9"),
        ("texture.grain", "grainType", "stippled"),
        ("texture.mosaicTiles", "tileSize", "20"),
        ("texture.patchwork", "relief", "20"),
        ("texture.stainedGlass", "borderThickness", "2"),
        ("texture.texturizer", "lightDirection", "bottomLeft"),
        // Drop Shadow chooses a color or a darkness; Warp's Bend is a number the dialog takes whole.
        ("stylize.dropShadow", "darkness", "40"),
        ("warp.arc", "bend", "-37"),
    ] {
        let mut app = app();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("effect.dialog", json!({"effect": effect})).unwrap();
        let v: Value = value.parse::<f64>().map_or_else(|_| json!(value), |n| json!(n));
        // A colour row takes the framework's `[r, g, b]`; the effect stores it as hex.
        let sent = match value.strip_prefix('#').and_then(|hex| u32::from_str_radix(hex, 16).ok()) {
            Some(n) => json!([16, 8, 0].map(|shift| f64::from((n >> shift) & 255) / 255.0)),
            None => v.clone(),
        };
        // Darkness takes input once it is chosen over Color: a greyed-out row refuses it.
        if key == "darkness" && effect == "stylize.dropShadow" {
            set(&mut app, "shade", json!("darkness"));
        }
        set(&mut app, key, sent);
        frame(&mut app, vec![]);
        assert!(app.session.in_interaction(), "{effect}: previews");
        assert!(confirm(&mut app));
        let n = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        assert_eq!(n.appearance.effects.len(), 1, "{effect}");
        // Whole numbers are stored as JSON integers: a number compares by value.
        let stored = &n.appearance.effects[0].params[key];
        assert_eq!(stored.as_f64().map_or_else(|| stored.clone(), Value::from), v, "{effect}");
    }
    // Fields follow the effect's documented order (its dialog's), not the alphabet.
    let doc = vectorcraft_effects::effect_info("blur.smart").unwrap().params;
    let ranks: Vec<usize> = ["radius", "threshold", "quality", "blurMode"].iter().map(|k| super::effect_params::doc_rank(doc, k)).collect();
    assert!(ranks.windows(2).all(|w| w[0] < w[1]) && ranks[3] < usize::MAX, "{ranks:?}");
    assert_eq!(super::effect_params::doc_rank(doc, "nope"), usize::MAX);
    let doc = vectorcraft_effects::effect_info("pixelate.colorHalftone").unwrap().params;
    let ranks: Vec<usize> =
        ["maxRadius", "channel1", "channel2", "channel3", "channel4"].iter().map(|k| super::effect_params::doc_rank(doc, k)).collect();
    assert!(ranks.windows(2).all(|w| w[0] < w[1]) && ranks[4] < usize::MAX, "{ranks:?}");
    let doc = vectorcraft_effects::effect_info("texture.texturizer").unwrap().params;
    let ranks: Vec<usize> =
        ["texture", "scaling", "relief", "lightDirection", "invert"].iter().map(|k| super::effect_params::doc_rank(doc, k)).collect();
    assert!(ranks.windows(2).all(|w| w[0] < w[1]) && ranks[4] < usize::MAX, "{ranks:?}");
}

#[test]
fn scribble_dialog_shows_the_angle_as_stored_and_each_variation() {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("effect.dialog", json!({"effect": "stylize.scribble"})).unwrap();
    set(&mut app, "angle", json!(270));
    frame(&mut app, vec![]);
    assert_eq!(field(&app, "angle"), Some(-90.0), "the field reads what is stored");
    assert!(confirm(&mut app));
    let n = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    assert_eq!(n.appearance.effects[0].params["angle"].as_f64(), Some(-90.0));
    // Each variation follows the option it varies, as in the reference app's Scribble Options.
    let doc = vectorcraft_effects::effect_info("stylize.scribble").unwrap().params;
    let order = ["angle", "overlap", "overlapVariation", "strokeWidth", "curviness", "curvinessVariation", "spacing", "spacingVariation", "seed"];
    let ranks: Vec<usize> = order.iter().map(|k| super::effect_params::doc_rank(doc, k)).collect();
    assert!(ranks.windows(2).all(|w| w[0] < w[1]) && ranks[8] < usize::MAX, "{ranks:?}");
}

/// Object › Path › Split Into Grid opens on a grid the size of the selection, previews on the canvas and, on OK, splits
/// the path and adds the guides as one undo step.
#[test]
fn split_into_grid_opens_at_the_selections_size_and_previews() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 112, "height": 62})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let undo = app.session.doc().unwrap().history.undo.len();
    assert!(super::object_dialogs::open_from_menu(&mut app, "object.path.splitIntoGrid"));
    assert_eq!((num(&app, "totalWidth"), num(&app, "totalHeight"), flag(&app, "addGuides")), (112.0, 62.0, false));
    set_all(&mut app, [("columns", json!(3)), ("columnGutter", json!(8)), ("addGuides", json!(true)), ("preview", json!(true))]);
    frame(&mut app, vec![]);
    // The preview: 2 × 3 cells and the guides along their edges, not yet an undo step.
    assert_eq!((objects(&app), app.session.doc().unwrap().doc.ruler_guides().len()), (6, 10));
    assert!(app.session.in_interaction());
    assert!(confirm(&mut app));
    let st = app.session.doc().unwrap();
    assert_eq!((objects(&app), st.doc.ruler_guides().len(), st.history.undo.len()), (6, 10, undo + 1));
    assert!(!is_open(&app) && !app.session.in_interaction());
    // Cancel rolls a preview back.
    app.run("select.all", json!({})).unwrap();
    assert!(super::object_dialogs::open_from_menu(&mut app, "object.path.splitIntoGrid"));
    set(&mut app, "preview", json!(true));
    frame(&mut app, vec![]);
    assert_eq!(objects(&app), 4, "one grid over the six cells");
    cancel(&mut app);
    assert_eq!(objects(&app), 6);
}

/// Leaving a Split Into Grid field on text that is not a number cancels the typing, and the grid goes back to what it
/// was before it.
#[test]
fn a_canceled_split_into_grid_number_restores_the_grid() {
    use craft::ui::contract::Role as Control;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 112, "height": 62})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    assert!(super::object_dialogs::open_from_menu(&mut panel.app(), "object.path.splitIntoGrid"));
    panel.frame();
    for name in ["Rows:", "Height:", "Rows: Gutter:", "Columns: Total:"] {
        let before = fields(&panel.app());
        panel.click_role(name, Control::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("4");
        assert_ne!(fields(&panel.app()), before, "typing into {name} proposes a value");
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert!(is_open(&panel.app()), "leaving {name} keeps the dialog open");
        assert_eq!(fields(&panel.app()), before, "leaving {name} on text that is not a number restores the grid");
    }
}

/// A fraction with a unit typed into Move's Horizontal field moves the object by that part of the unit, whatever unit the
/// document is in.
#[test]
fn a_fraction_of_an_inch_in_move_moves_by_half_an_inch() {
    use crate::tests::panel_harness::Panel;

    for units in ["Points", "Millimeters"] {
        let mut app = app();
        app.run("document.setUnits", json!({"units": units})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        app.run("select.all", json!({})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        assert!(crate::dialogs::object_dialogs::open_from_menu(&mut panel.app(), "object.move"));
        panel.frame();
        type_scale(&mut panel, "Horizontal", "1/2 in");
        panel.click("OK");
        panel.frame();
        let app = panel.app();
        assert!(!is_open(&app), "{units}: OK closes the dialog");
        let x = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
        assert!((x - 46.0).abs() < 1e-6, "{units}: the left edge is at {x}");
    }
}

/// Reset puts the corners of an applied Free Distort back on the box, and is enabled only while they are off it; OK keeps
/// that.
#[test]
fn free_distort_reset_puts_the_corners_back() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let moved = json!([[0.2, 0.1], [0.9, 0.0], [1.0, 3.0], [0.0, 1.0]]);
    app.run("effect.apply", json!({"effect": "distort.freeDistort", "params": {"corners": moved}})).unwrap();
    app.run("effect.dialog", json!({"effect": "distort.freeDistort", "index": 0})).unwrap();
    settle(&mut app);
    assert_eq!(fields(&app)["corners"], moved);
    assert!(can_reset(&app), "the corners are off the box");
    assert!(reset(&mut app));
    let rest = json!(super::free_distort::IDENTITY);
    assert_eq!(free_distort_corners(&app), (rest.clone(), rest.clone()));
    assert!(!can_reset(&app), "the corners are on the box");
    assert!(confirm(&mut app));
    let s = app.session.active().unwrap();
    let effects = &s.doc.node(s.selection.objects[0]).unwrap().appearance.effects;
    assert_eq!((effects.len(), effects[0].params["corners"].clone()), (1, rest));
}

/// A real Key Color pick returns to its initiating tool when choosing its replacement fails.
#[test]
fn a_failed_tool_choice_restores_the_brush_key_color_initiator() {
    use egui::{Event, Modifiers, PointerButton};

    /// Presses the Brush Options pipette button, which arms the pick and selects the Eyedropper.
    fn arm(app: &mut VectorcraftApp) {
        let mut bounds = None;
        for _ in 0..12 {
            let output = frame(app, vec![]);
            bounds = output.platform_output.accesskit_update.as_ref().and_then(|update| {
                update
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Eyedropper: click the art to sample the key color"))
                    .and_then(|(_, node)| node.bounds())
            });
            if bounds.is_some() {
                break;
            }
        }
        let bounds = bounds.expect("the real Brush Options pipette button");
        let at = egui::pos2(((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
        frame(app, vec![Event::ModifiersChanged(Modifiers::NONE), Event::PointerMoved(at)]);
        for pressed in [true, false] {
            frame(app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        assert_eq!(app.session.tool_id(), "eyedropper");
        assert_eq!(app.session.tool_options()["brushKeyColor"], true);
        assert_eq!(app.session.tool_options()["stop"], "paintbrush");
    }

    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    let art = app.run("shape.rectangle", json!({"x": 300, "y": 30, "width": 20, "height": 12})).unwrap()["id"].clone();
    let brush = "Failed tool choice fixture";
    app.run(
        "brush.new",
        json!({"type": "art", "name": brush, "ids": [art],
        "params": {"colorization": {"method": "hueShift", "key": vectorcraft_color::Color::BLACK}}}),
    )
    .unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("paintbrush");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true;
    app.session.prefs.interface_language = "en".into();
    crate::i18n::set_current(crate::i18n::Lang::EN);
    app.run("ui.brushOptions", json!({"name": brush})).unwrap();
    arm(&mut app);
    let unchanged = |app: &VectorcraftApp| {
        let state = app.session.active().unwrap();
        (
            json!({"uid": state.uid, "doc": state.doc, "selection": state.selection, "revision": state.revision,
            "undo": state.history.undo.len(), "redo": state.history.redo.len()}),
            app.session.paint.clone(),
        )
    };
    let before = unchanged(&app);
    let draft = fields(&app);
    let group_tools = app.ui.group_tool.clone();
    let drawing_tool = app.ui.touch_drawing_tool.clone();

    // The existing failure hook exercises a valid replacement, not an unknown tool id.
    app.fail_next_tool_choice = Some("key-color replacement failed".into());
    assert_eq!(app.try_select_tool("rectangle"), Err(String::from("key-color replacement failed")));
    assert!(app.fail_next_tool_choice.is_none());
    assert_eq!(app.session.tool_options_of("eyedropper")["brushKeyColor"], false);
    assert!(app.session.tool_options_of("eyedropper")["stop"].is_null());
    assert_eq!(fields(&app), draft);
    assert_eq!(app.ui.group_tool, group_tools);
    assert_eq!(app.ui.touch_drawing_tool, drawing_tool);
    assert_eq!(unchanged(&app), before);
    assert_eq!(app.session.tool_id(), "paintbrush", "a failed replacement must restore the pick's initiating tool");

    cancel(&mut app);
    assert!(!is_open(&app));
    assert_eq!(app.session.tool_id(), "paintbrush", "Cancel cannot return an already consumed pick twice");
    assert_eq!(unchanged(&app), before);
    app.run("ui.brushOptions", json!({"name": brush})).unwrap();
    arm(&mut app);
    app.try_select_tool("rectangle").unwrap();
    assert_eq!(app.session.tool_id(), "rectangle", "a successful replacement stays selected");
    assert_eq!(app.session.tool_options_of("eyedropper")["brushKeyColor"], false);
    assert!(app.session.tool_options_of("eyedropper")["stop"].is_null());
    assert_eq!(fields(&app), draft);
    assert_eq!(unchanged(&app), before);
    cancel(&mut app);
    assert!(!is_open(&app));
    assert_eq!(app.session.tool_id(), "rectangle", "Cancel must preserve the successful replacement");
    assert_eq!(unchanged(&app), before);
}

/// The `key` of each dialog `ui.inspect` lists, bottom first, `None` for a dialog without one.
fn dialog_entries(app: &VectorcraftApp) -> Vec<Option<String>> {
    let ctx = app.ui_ctx.clone().expect("a window app");
    let ui = crate::control::inspect(app, &ctx);
    ui["dialogs"].as_array().into_iter().flatten().map(|d| d["key"].as_str().map(str::to_string)).collect()
}

/// A drawing every dialog `ui.menuDialog` lists can open on: two artboards and two selected rectangles, the first a
/// crease, and for `command` a selected envelope when Reset or Envelope Options needs one.
fn menu_dialog_app(command: &str) -> VectorcraftApp {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200, "artboards": 2})).unwrap();
    let crease = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 60, "height": 20})).unwrap();
    app.run(crate::addons::packaging::SET_ROLE, json!({"role": "crease", "ids": [crease]})).unwrap();
    // A variable and a data set, for the dialogs that edit one.
    app.session.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    app.session.execute("dataset.new", &json!({"name": "Row"})).unwrap();
    app.run("select.all", json!({})).unwrap();
    if let Some(make) = envelope_for(command) {
        app.session.execute(make, &json!({})).unwrap();
    }
    app
}

/// The command that makes the envelope `command`'s dialog needs selected, if it needs one.
fn envelope_for(command: &str) -> Option<&'static str> {
    match command {
        "object.envelope.resetWithWarp" | "object.envelope.options" => Some("object.envelope.makeWithWarp"),
        "object.envelope.resetWithMesh" => Some("object.envelope.makeWithMesh"),
        _ => None,
    }
}

/// Whether `clause` names command `id` as a word of its own.
fn names(clause: &str, id: &str) -> bool {
    clause.split([' ', ',']).any(|word| word == id)
}

/// Each command `ui.menuDialog`'s params text lists opens the dialog that text names, by the `key` `ui.inspect`
/// reports: the command id unless the text names another key for that command, none for the commands the text says
/// have no key, and the slider's key for Smooth and Simplify, whose sliders show over the canvas. Every key the text
/// names is one a listed command opens.
#[test]
fn menu_dialog_opens_the_dialog_keys_its_params_text_names() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == "ui.menuDialog").expect("registered").3;
    let list = doc.strip_prefix("{command: ").and_then(|rest| rest.split_once('}')).expect("a command list").0;
    let keyless = clause(doc, "the dialogs of ", &[';']);
    let except = clause(doc, "is the command id, except ", &[';']);
    let mut opened = Vec::new();
    for id in list.split('|') {
        let expected = except
            .split(',')
            .filter_map(|entry| entry.split_once('`')?.1.split_once("` for "))
            .find_map(|(key, commands)| names(commands, id).then_some(key))
            .unwrap_or(id);
        let mut app = menu_dialog_app(id);
        app.run("ui.menuDialog", json!({"command": id})).unwrap_or_else(|e| panic!("{id}: {e}"));
        settle(&mut app);
        let entries = dialog_entries(&app);
        assert_eq!(
            entries.last().is_some_and(Option::is_none),
            names(keyless, id),
            "{id}: whether its dialog has a `key` differs from the params text"
        );
        let keys: Vec<String> = entries.into_iter().flatten().collect();
        match keys.last() {
            None => assert!(names(keyless, id), "{id} opens no dialog"),
            Some(key) => assert_eq!(key, expected, "{id}: its dialog key differs from the params text"),
        }
        // Smooth and Simplify open the slider over the canvas, which ui.inspect lists under its own key.
        let showing = match id {
            "object.path.simplify" => crate::dialogs::simplify_slider::showing(&app),
            "object.path.smooth" => crate::dialogs::smooth_slider::showing(&app),
            _ => true,
        };
        assert!(showing, "{id}: its slider is not showing");
        opened.extend(keys);
    }
    for named in except.split('`').skip(1).step_by(2) {
        assert!(opened.iter().any(|key| key == named), "the params text names `{named}`, which no listed command opens");
    }
    // Simplify opens its dialog, under its command id, with the kept tolerance once OK in that dialog has kept the
    // settings.
    let mut app = menu_dialog_app("object.path.simplify");
    app.run("ui.menuDialog", json!({"command": "object.path.simplify"})).unwrap();
    settle(&mut app);
    app.run("ui.simplifyMoreOptions", json!({})).unwrap();
    settle(&mut app);
    set_all(&mut app, [("tolerance", json!(7.5)), ("retain", json!(true))]);
    assert!(confirm(&mut app), "OK in the Simplify dialog is taken");
    settle(&mut app);
    app.run("ui.menuDialog", json!({"command": "object.path.simplify"})).unwrap();
    settle(&mut app);
    assert_eq!(dialog_keys(&app), ["object.path.simplify"]);
    assert_eq!(field(&app, "tolerance"), Some(7.5), "the reopened dialog shows the kept tolerance");
    assert!(flag(&app, "retain"), "the reopened dialog keeps Retain on");
}

/// Every command whose dialog `ui.menuDialog` opens and `ui.inspect` lists, with a `key` or without one, is one its
/// params text lists. The forward test above already checks the listed commands. Open Simplify and
/// Smooth sliders count as dialogs too.
#[test]
fn menu_dialog_params_text_lists_every_command_whose_dialog_it_opens() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == "ui.menuDialog").expect("registered").3;
    let list: Vec<&str> = doc.strip_prefix("{command: ").and_then(|rest| rest.split_once('}')).expect("a command list").0.split('|').collect();
    let mut app = menu_dialog_app("");
    let ids: Vec<String> =
        app.session.commands().into_iter().map(|c| c.id.to_string()).chain(crate::menus::UI_COMMANDS.iter().map(|c| c.0.to_string())).collect();
    let mut missing = Vec::new();
    for id in ids.into_iter().filter(|id| !list.contains(&id.as_str())) {
        // The Reset and Envelope Options dialogs open only with an envelope selected.
        if envelope_for(&id).is_some() {
            app = menu_dialog_app(&id);
        }
        if app.run("ui.menuDialog", json!({"command": id})).is_err() {
            if envelope_for(&id).is_some() {
                app = menu_dialog_app("");
            }
            continue;
        }
        settle(&mut app);
        let opened =
            !dialog_entries(&app).is_empty() || crate::dialogs::simplify_slider::showing(&app) || crate::dialogs::smooth_slider::showing(&app);
        if opened {
            missing.push(id);
        }
        app = menu_dialog_app("");
    }
    assert!(missing.is_empty(), "ui.menuDialog opens a dialog for {missing:?}, which its params text does not list");
}

/// More Options on the Simplify slider opens the dialog whose `key` the ui.simplifyMoreOptions params text names.
#[test]
fn simplify_more_options_opens_the_dialog_key_its_params_text_names() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == "ui.simplifyMoreOptions").expect("registered").3;
    let mut app = menu_dialog_app("object.path.simplify");
    app.run("ui.menuDialog", json!({"command": "object.path.simplify"})).unwrap();
    settle(&mut app);
    app.run("ui.simplifyMoreOptions", json!({})).unwrap();
    settle(&mut app);
    let keys = dialog_keys(&app);
    let key = keys.last().expect("More Options opens a dialog");
    assert!(doc.contains(&format!("(dialog `{key}`")), "More Options opens `{key}`, which its params text does not name");
}
