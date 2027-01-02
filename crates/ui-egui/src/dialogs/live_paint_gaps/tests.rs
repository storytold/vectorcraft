use craft::ui::dialog::HeldOk;
use serde_json::{Value, json};
use vectorcraft_doc::{GapOptions, GapSize, NodeId};
use vectorcraft_tools::Overlay;

use super::super::option_form::OptionForm;
use super::super::option_form::tests::{app, cancel, fields, held, is_open, press_ok, pump_all, set};
use super::*;
use crate::VectorcraftApp;

/// The warning about paths with too many segments or pieces.
const GAPS_LIMITED: &str = "Live Paint: the paths have too many segments or pieces to show every gap";

fn options(app: &VectorcraftApp, g: u64) -> GapOptions {
    app.session.doc().unwrap().doc.node(NodeId(g)).unwrap().gap_options()
}

fn faces(app: &VectorcraftApp, g: u64) -> usize {
    vectorcraft_tools::builder::faces(app.session.doc().unwrap().doc.node(NodeId(g)).unwrap()).len()
}

/// An open path round a square, its end 2 pt short of its start, made a Live Paint group.
fn gapped_group(app: &mut VectorcraftApp) -> u64 {
    let anchors = [(0, 0), (100, 0), (100, 100), (0, 100), (0, 2)].map(|(x, y)| json!({"x": x, "y": y}));
    let p = app.run("path.create", json!({ "anchors": anchors })).unwrap();
    app.run("select.set", json!({"ids": [p["id"]]})).unwrap();
    app.run("livePaint.make", json!({})).unwrap()["id"].as_u64().unwrap()
}

fn open_with_matching_groups(app: &mut VectorcraftApp) -> u64 {
    let group = gapped_group(app);
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    assert_eq!(gapped_group(app), group, "the new document reuses the group ID");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(app, "detect", json!(true)).unwrap();
    group
}

#[test]
fn gap_confirmation_stays_with_its_document() {
    let mut app = app();
    let group = open_with_matching_groups(&mut app);
    app.run("document.activate", json!({"index": 1})).unwrap();
    let undo = app.session.doc().unwrap().history.undo.len();
    assert!(!press_ok(&mut app), "the unrelated group cannot take the edit");
    assert_eq!(options(&app, group), GapOptions::default());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
    app.run("document.activate", json!({"index": 0})).unwrap();
    pump_all(&mut app);
    assert!(held(&app).is_none(), "the stale refusal clears on the original tab");
    assert!(press_ok(&mut app), "the original group's edit can be retried");
    assert!(options(&app, group).detect);
}

#[test]
fn gap_refusal_clears_on_return_in_another_language() {
    use crate::i18n::{Lang, in_language, tr};

    const REASON: &str = "Gap Options can only be applied in the document this dialog was opened for.";
    let mut app = app();
    open_with_matching_groups(&mut app);
    app.run("document.activate", json!({"index": 1})).unwrap();
    assert!(!in_language(Lang::PSEUDO, || press_ok(&mut app)));
    let Some(HeldOk::Refused(shown)) = held(&app) else { panic!("Gap Options keeps its refused OK") };
    assert_eq!(shown.as_str(), tr(Lang::PSEUDO, REASON));
    assert_ne!(shown.as_str(), REASON);

    app.run("document.activate", json!({"index": 0})).unwrap();
    in_language(Lang::EN, || pump_all(&mut app));
    assert!(held(&app).is_none());
}

#[test]
fn closing_the_original_document_dismisses_gap_options() {
    let mut app = app();
    let group = open_with_matching_groups(&mut app);
    app.run("document.activate", json!({"index": 1})).unwrap();
    assert!(app.session.close_document(0));
    pump_all(&mut app);
    assert!(!is_open(&app));
    assert_eq!(options(&app, group), GapOptions::default());
}

#[test]
fn gap_preview_disappears_in_another_document_and_resumes_on_return() {
    let mut app = app();
    let group = open_with_matching_groups(&mut app);
    set(&app, "preview", json!(true)).unwrap();
    pump_all(&mut app);
    assert!(options(&app, group).detect);
    assert!(!overlays(&app).is_empty());
    app.run("document.activate", json!({"index": 1})).unwrap();
    let unrelated_overlays = overlays(&app);
    pump_all(&mut app);
    let paused = |app: &VectorcraftApp| app.dialogs().unwrap().with(|host| host.get::<OptionForm>().unwrap().preview_paused);
    assert!(paused(&app));
    assert_eq!(fields(&app)["preview"], json!(true));
    assert_eq!(options(&app, group), GapOptions::default());
    assert!(!app.session.in_interaction());
    assert!(unrelated_overlays.is_empty());
    assert!(overlays(&app).is_empty());
    app.run("document.activate", json!({"index": 0})).unwrap();
    pump_all(&mut app);
    assert!(!paused(&app));
    assert!(options(&app, group).detect);
    assert!(!overlays(&app).is_empty());
    cancel(&mut app);
    assert_eq!(options(&app, group), GapOptions::default());
}

#[test]
fn gap_preview_and_ok_do_not_edit_live_paint_restored_by_revert() {
    let mut app = app();
    let dir = vectorcraft_testkit::TempDir::new("live-paint-gap-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let group = gapped_group(&mut app);
    let saved = options(&app, group);
    app.run("file.saveAs", json!({"path": dir.join("Live Paint.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 140, "y": 140, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(&app, "detect", json!(true)).unwrap();
    set(&app, "preview", json!(true)).unwrap();
    pump_all(&mut app);
    assert!(options(&app, group).detect);

    let source = app.session.active().unwrap();
    let (uid, reverts) = (source.uid, source.reverts);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let current = app.session.active().unwrap();
    assert_eq!((current.uid, current.reverts), (uid, reverts + 1));
    let undo = current.history.undo.len();
    pump_all(&mut app);
    assert_eq!(options(&app, group), saved);
    assert!(overlays(&app).is_empty());
    assert!(!press_ok(&mut app));
    assert_eq!(options(&app, group), saved);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    cancel(&mut app);

    app.run("select.set", json!({"ids": [group]})).unwrap();
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(&app, "detect", json!(true)).unwrap();
    assert!(press_ok(&mut app));
    assert!(options(&app, group).detect);
}

#[test]
fn the_menu_item_opens_gap_options_which_preview_the_gaps_and_ok_keeps_them() {
    let available = |app: &VectorcraftApp| {
        crate::menus::menu_entries(app)
            .into_iter()
            .find(|row| row.command.as_deref() == Some("ui.livePaintGapOptions"))
            .expect("the Object menu's Gap Options entry")
            .enabled
    };
    let mut app = app();
    assert!(!available(&app), "Gap Options is disabled without a Live Paint group");
    let anchors = [(0, 0), (100, 0), (100, 100), (0, 100), (0, 2)].map(|(x, y)| json!({"x": x, "y": y}));
    let p = app.run("path.create", json!({ "anchors": anchors })).unwrap();
    app.run("select.set", json!({"ids": [p["id"]]})).unwrap();
    // Without a Live Paint group the dialog does not open.
    assert!(!available(&app), "a plain path cannot open Gap Options");
    assert!(app.run("ui.livePaintGapOptions", json!({})).is_err());
    let g = app.run("livePaint.make", json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(available(&app), "a selected Live Paint group enables Gap Options");
    // Object › Live Paint › Gap Options… runs the command that opens the dialog.
    let tree = crate::menus::menu_tree();
    let (_, object) = tree.iter().find(|(t, _)| *t == "Object").unwrap();
    let live = object
        .iter()
        .find_map(|n| match n {
            crate::menus::Node::Submenu { label, children, .. } if label == "Live Paint" => Some(children),
            _ => None,
        })
        .unwrap();
    assert!(
        live.iter().any(|n| matches!(n, crate::menus::Node::Item(i) if i.label == "Gap Options…" && i.command.id == "ui.livePaintGapOptions")),
        "{live:?}"
    );
    crate::menus::invoke(&mut app, "ui.livePaintGapOptions", json!({}));
    assert!(is_open(&app), "Object › Live Paint › Gap Options… opens the dialog");
    let shown = fields(&app);
    assert_eq!((&shown["detect"], &shown["size"], &shown["color"]), (&json!(false), &json!("small"), &json!("#ff4f4f")));
    pump_all(&mut app);
    assert!(overlays(&app).is_empty(), "no preview yet");
    // Preview with Gap Detection and Small Gaps: the square fills as one face and its gap shows.
    set(&app, "detect", json!(true)).unwrap();
    set(&app, "size", json!("small")).unwrap();
    set(&app, "color", json!("Green")).unwrap();
    set(&app, "preview", json!(true)).unwrap();
    pump_all(&mut app);
    assert_eq!(faces(&app, g), 1, "previewed");
    let shown = overlays(&app);
    assert_eq!(shown.len(), 1);
    assert!(matches!(&shown[0], Overlay::Path { color: [0x4f, 0xff, 0x4f], .. }), "{shown:?}");
    // Cancel rolls the preview back.
    cancel(&mut app);
    assert_eq!((faces(&app, g), options(&app, g)), (0, GapOptions::default()));
    assert!(overlays(&app).is_empty());
    // OK keeps a custom size as one undo step.
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(&app, "detect", json!(true)).unwrap();
    set(&app, "size", json!("custom")).unwrap();
    set(&app, "custom", json!(2.5)).unwrap();
    pump_all(&mut app);
    let depth = app.session.doc().unwrap().history.undo.len();
    assert!(press_ok(&mut app));
    assert_eq!(app.session.doc().unwrap().history.undo.len(), depth + 1);
    assert_eq!(options(&app, g).size, GapSize::Custom(2.5));
    assert_eq!(faces(&app, g), 1);
    // The dialog opens again on those options; Close Gaps With Paths adds the closing path.
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    let shown = fields(&app);
    assert_eq!((&shown["size"], shown["custom"].as_f64()), (&json!("custom"), Some(2.5)));
    set(&app, "detect", json!(false)).unwrap();
    set(&app, "closeGaps", json!(true)).unwrap();
    assert!(press_ok(&mut app));
    assert_eq!(faces(&app, g), 1, "closed by a path");
    let info = app.run("livePaint.info", json!({"group": g})).unwrap();
    assert_eq!((info["sources"].as_u64(), info["gaps"].as_array().map(Vec::len)), (Some(2), Some(0)));
    // OK keeps Medium Gaps, and the dialog opens again on Large Gaps.
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(&app, "size", json!("medium")).unwrap();
    assert!(press_ok(&mut app));
    assert_eq!(options(&app, g).size, GapSize::Medium);
    app.run("livePaint.gapOptions", json!({"id": g, "size": "large"})).unwrap();
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    let shown = fields(&app);
    assert_eq!((&shown["size"], shown["custom"].as_f64()), (&json!("large"), Some(GapSize::LARGE)));
}

/// OK on the options the group has, with Preview on or off, closes the dialog and records no
/// undo step: the redo step stays and a saved document stays saved.
#[test]
fn ok_on_unchanged_options_records_no_undo_step() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let g = app.run("livePaint.make", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    app.run("select.set", json!({"ids": [g]})).unwrap();
    app.session.doc_mut().unwrap().mark_saved();
    let state = |app: &VectorcraftApp| {
        let st = app.session.doc().unwrap();
        (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
    };
    let before = state(&app);
    for preview in [false, true] {
        app.run("ui.livePaintGapOptions", json!({})).unwrap();
        set(&app, "preview", json!(preview)).unwrap();
        pump_all(&mut app);
        assert!(press_ok(&mut app), "preview={preview}: OK closes the dialog");
        assert!(!is_open(&app));
        assert_eq!(state(&app), before, "preview={preview}: no undo step");
        assert_eq!(options(&app, g), GapOptions::default());
    }
    // A changed option is one undo step.
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(&app, "detect", json!(true)).unwrap();
    assert!(press_ok(&mut app));
    assert_eq!(state(&app).0, before.0 + 1);
}

/// The canvas draws the gaps Gap Options previews, in its preview color, and stops when Preview goes off.
#[test]
fn the_canvas_draws_the_previewed_gaps() {
    let mut app = app();
    gapped_group(&mut app);
    let green = egui::Color32::from_rgb(0x4f, 0xff, 0x4f);
    let drawn = |app: &mut VectorcraftApp| {
        let ctx = app.ui_ctx.clone().unwrap();
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(app, ui));
        out.textures_delta.clear();
        ctx.tessellate(out.shapes, out.pixels_per_point).into_iter().any(|p| match p.primitive {
            egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.iter().any(|v| v.color == green),
            egui::epaint::Primitive::Callback(_) => false,
        })
    };
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(&app, "detect", json!(true)).unwrap();
    set(&app, "color", json!("Green")).unwrap();
    set(&app, "preview", json!(true)).unwrap();
    pump_all(&mut app);
    assert!(!overlays(&app).is_empty());
    assert!(drawn(&mut app), "the previewed gap draws on the canvas");
    set(&app, "preview", json!(false)).unwrap();
    pump_all(&mut app);
    assert!(!drawn(&mut app), "no preview, no gap");
}

/// A preview that fails after one that found gaps leaves no gaps drawn from the earlier one.
#[test]
fn a_failed_preview_draws_no_earlier_gaps() {
    let mut app = app();
    gapped_group(&mut app);
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(&app, "detect", json!(true)).unwrap();
    set(&app, "preview", json!(true)).unwrap();
    pump_all(&mut app);
    assert_eq!(overlays(&app).len(), 1, "the gap is previewed");
    // A custom size past 72 pt is refused, and the preview with it fails.
    set(&app, "size", json!("custom")).unwrap();
    set(&app, "custom", json!(100.0)).unwrap();
    pump_all(&mut app);
    assert!(overlays(&app).is_empty(), "{:?}", overlays(&app));
}

/// A preview that applies while the gap search passes its work limit says in the status bar
/// that the preview shows only some of the gaps.
#[test]
fn a_preview_past_the_gap_search_limit_says_so() {
    let mut app = app();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    // 80 circles a hair apart and a line that stops 0.04 pt short of the outermost one.
    let mut ids: Vec<Value> = (0..80)
        .map(|i| {
            let r = 10.0 + f64::from(i) * 0.0001;
            app.run("shape.ellipse", json!({"x": 100.0 - r, "y": 100.0 - r, "width": 2.0 * r, "height": 2.0 * r})).unwrap()["id"].clone()
        })
        .collect();
    let x = 100.0 + 10.0 + 79.0 * 0.0001 + 0.04;
    ids.push(app.run("shape.line", json!({"x1": x, "y1": 100.0, "x2": 120.0, "y2": 100.0})).unwrap()["id"].clone());
    app.run("select.set", json!({ "ids": ids })).unwrap();
    app.run("livePaint.make", json!({})).unwrap();
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    set(&app, "size", json!("custom")).unwrap();
    set(&app, "custom", json!(0.05)).unwrap();
    set(&app, "preview", json!(true)).unwrap();
    pump_all(&mut app);
    assert_eq!(app.ui.status, GAPS_LIMITED);
}

/// With Preview on, a Gap Preview Color with an alpha part is not previewed: the group keeps
/// its own color, the gaps draw in black, OK refuses the color and Cancel rolls the preview back.
#[test]
fn a_color_with_an_alpha_part_is_not_previewed() {
    for color in ["#ff000080", "#f008"] {
        let mut app = app();
        let g = gapped_group(&mut app);
        let own = options(&app, g).color;
        app.run("ui.livePaintGapOptions", json!({})).unwrap();
        set(&app, "preview", json!(true)).unwrap();
        set(&app, "detect", json!(true)).unwrap();
        set(&app, "color", json!(color)).unwrap();
        let depth = app.session.doc().unwrap().history.undo.len();
        pump_all(&mut app);
        assert_eq!((options(&app, g).detect, options(&app, g).color), (true, own), "the group keeps its own color");
        let shown = overlays(&app);
        assert!(matches!(&shown[..], [Overlay::Path { color: [0, 0, 0], .. }]), "{color}: {shown:?}");
        assert!(!press_ok(&mut app), "{color} is refused");
        assert!(is_open(&app), "the dialog stays open");
        assert!(matches!(held(&app), Some(HeldOk::Refused(_))), "with the reason");
        cancel(&mut app);
        let undo = app.session.doc().unwrap().history.undo.len();
        assert_eq!((options(&app, g), undo), (GapOptions::default(), depth), "Cancel rolls the preview back");
    }
}
