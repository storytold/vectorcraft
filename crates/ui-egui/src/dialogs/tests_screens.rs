//! Export for Screens, driven through the dialog host headlessly: the fields it opens on (defaults,
//! then the document's last settings, and the artboards the Artboard tool has selected), the
//! artboard choice, Format Settings, desktop folders, the export on the background thread and web
//! downloads.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use craft::host::PickKind;
use egui::accesskit::Role;
use serde_json::{Map, Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use super::export_for_screens;
use super::screen_formats::{self, PresetPick};
use super::tests_export::{fields, frame, kind, set, try_confirm};
use crate::tests_background::{Files, Gate, written};
use crate::{Services, VectorcraftApp, background};

pub(super) type Log = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// An app with `artboards` 60×40 pt artboards and an ellipse on the first; `web` gives it a
/// download service (recorded in the log) instead of a file manager (whose reveals are recorded).
fn app(artboards: usize, web: bool) -> (VectorcraftApp, Log) {
    let log = Log::default();
    let l = log.clone();
    let mut services = Services::default();
    if web {
        services.download = Some(Box::new(move |name: &str, bytes: &[u8]| {
            l.borrow_mut().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
    } else {
        services.reveal = Some(Box::new(move |path: &str| {
            l.borrow_mut().push((path.to_string(), vec![]));
            Ok(())
        }));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        services.write_new = Some(crate::testing::new_file_writer());
        services.write = Some(Box::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
    }
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 60, "height": 40, "artboards": artboards})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    (app, log)
}

/// The open dialog's fields.
fn values(app: &VectorcraftApp) -> Map<String, Value> {
    let Value::Object(fields) = fields(app) else { panic!("a dialog is open") };
    fields
}

/// The open dialog's value of `k`; null when it has none.
pub(super) fn field(app: &VectorcraftApp, k: &str) -> Value {
    values(app).get(k).cloned().unwrap_or(Value::Null)
}

fn open(app: &mut VectorcraftApp) {
    app.run("file.exportForScreens", json!({})).unwrap();
    assert_eq!(kind(app).as_deref(), Some(export_for_screens::KIND));
}

/// In a pane too narrow for both tabs, the More tabs menu opens the tab that does not fit.
#[test]
fn the_more_tabs_menu_opens_the_assets_tab() {
    let fields = Rc::new(RefCell::new(Map::new()));
    let drawn = Rc::clone(&fields);
    let app = VectorcraftApp::new(Session::new(), Services::default());
    let mut panel = crate::tests::panel_harness::Panel::showing(app, move |_, ui| {
        export_for_screens::item_tabs(ui, &mut drawn.borrow_mut(), false);
    });
    panel.pick_hidden_tab("Assets");
    assert_eq!(fields.borrow().get("tab"), Some(&json!("assets")));
}

#[test]
fn filename_pattern_numbers_the_artboards_and_reopens_with_the_exported_value() {
    let (mut app, log) = app(2, true);
    for (index, name) in ["Cover", "Inside"].into_iter().enumerate() {
        app.run("artboard.rename", json!({"index": index, "name": name})).unwrap();
    }
    open(&mut app);
    assert_eq!(field(&app, "name"), "");
    set(&mut app, "prefix", json!("proof-"));
    set(&mut app, "name", json!("<name>-####"));
    set(&mut app, "subfolders", json!(false));
    try_confirm(&mut app).unwrap();
    {
        let log = log.borrow();
        let [(_, bytes)] = log.as_slice() else { panic!("one download with both artboards") };
        assert_eq!(zip_names(bytes), ["proof-Cover-0001.png", "proof-Inside-0002.png"]);
    }
    open(&mut app);
    assert_eq!(field(&app, "name"), "<name>-####");
    set(&mut app, "name", json!(""));
    try_confirm(&mut app).unwrap();
    let log = log.borrow();
    assert_eq!(zip_names(&log.last().unwrap().1), ["proof-Cover.png", "proof-Inside.png"]);
}

#[test]
fn filename_pattern_reuses_the_documents_saved_date() {
    let (mut app, log) = app(1, true);
    let active = app.session.active_mut().unwrap();
    Arc::make_mut(&mut active.doc).export_settings =
        Map::from_iter([("name".into(), json!("<date>-<name>")), ("date".into(), json!("2022-04-09")), ("folders".into(), json!("none"))]);
    open(&mut app);
    try_confirm(&mut app).unwrap();
    assert_eq!(log.borrow().iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["20220409-Artboard 1.png"]);
    assert_eq!(app.run("document.exportSettings", json!({})).unwrap()["settings"]["date"], "2022-04-09");
}

#[test]
fn export_presets_keep_explicit_dates_and_ignore_an_old_invalid_document_counter() {
    let (mut app, log) = app(1, true);
    let saved = app
        .run(
            "document.exportPresets.save",
            json!({
                "name": "Dated",
                "settings": {"name": "<date>-<name>-#", "date": "2022-04-09", "counterStart": 50, "counterPer": "file"},
            }),
        )
        .unwrap();
    assert_eq!(saved["settings"]["date"], "2022-04-09");
    let active = app.session.active_mut().unwrap();
    Arc::make_mut(&mut active.doc).export_settings =
        Map::from_iter([("name".into(), json!("<name>-#")), ("counterPer".into(), json!("future")), ("folders".into(), json!("none"))]);
    open(&mut app);
    assert_eq!(field(&app, "name"), "<name>-#");
    try_confirm(&mut app).unwrap();
    assert_eq!(log.borrow().last().unwrap().0, "Artboard 1-1.png");

    open(&mut app);
    let mut dialog = values(&app);
    let saved = preset(&mut app, "Dated");
    screen_formats::preset_pick(&mut app, &mut dialog, PresetPick::Apply(saved));
    assert_eq!(dialog["date"], "2022-04-09");
    assert_eq!(dialog["counterStart"], 50);

    let defaults = json!({"name": "Default numbering", "settings": {"name": "<date>-<name>-#"}});
    screen_formats::preset_pick(&mut app, &mut dialog, PresetPick::Apply(defaults));
    assert_eq!(dialog["name"], "<date>-<name>-#");
    for field in ["date", "counterStart", "counterPer"] {
        assert!(!dialog.contains_key(field), "{field} should use the new preset's default");
    }

    let clears_pattern = json!({"name": "Original filenames", "settings": {"name": null}});
    screen_formats::preset_pick(&mut app, &mut dialog, PresetPick::Apply(clears_pattern));
    assert_eq!(dialog["name"], "");
}

#[test]
fn invalid_preset_counter_is_rejected_by_the_menu_and_dialog_set() {
    use craft::automation::{ControlRequest, Reply};
    let (mut app, _) = app(1, false);
    let invalid = json!({"name": "Old counter", "settings": {"counterPer": "row", "name": "<name>-#"}});
    assert!(app.run("document.exportPresets.save", invalid.clone()).unwrap_err().contains("counterPer"));
    // An older copy may still exist in preferences.
    app.session
        .prefs
        .screen_export_presets
        .push(fileio::ScreenExportPreset { name: "Old counter".into(), settings: invalid["settings"].as_object().unwrap().clone() });
    open(&mut app);
    let initial = values(&app);
    let mut menu_fields = initial.clone();
    screen_formats::preset_pick(&mut app, &mut menu_fields, PresetPick::Apply(invalid));
    assert_eq!(menu_fields, initial);
    assert!(app.ui.status.contains("counterPer"));

    let ctx = crate::testing::ui_context();
    let (req, _rx) = ControlRequest::new("ui.dialog.set", json!({"field": "exportPreset", "value": "Old counter"}));
    let Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &req) else { panic!("not done") };
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(values(&app), initial);
}

#[test]
fn the_first_artboard_is_clickable_on_open_in_a_short_web_viewport() {
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    for view in ["grid", "list"] {
        let (mut app, log) = app(2, true);
        app.run("artboard.rename", json!({"indices": [0], "name": "First audit board"})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 500.0));
        let mut time = 0.0;
        let mut draw = |app: &mut VectorcraftApp, events| {
            time += 0.2;
            crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time), screen_rect: Some(screen), ..Default::default() })
        };
        draw(&mut app, vec![]);
        open(&mut app);
        set(&mut app, "view", json!(view));
        for _ in 0..5 {
            draw(&mut app, vec![]);
        }
        let out = draw(&mut app, vec![]);
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let bounds = nodes
            .iter()
            .find_map(|(_, node)| {
                if node.role() == Role::CheckBox && node.label().is_some_and(|label| label.contains("First audit board")) {
                    node.bounds()
                } else {
                    None
                }
            })
            .expect("the first artboard has a checkbox");
        let pos = pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32);

        assert_eq!(field(&app, "boards"), json!([true, true]));
        draw(&mut app, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(&mut app, vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        draw(&mut app, vec![]);
        assert_eq!(field(&app, "boards"), json!([false, true]), "the first {view} checkbox should be clickable without scrolling");
        assert!(log.borrow().is_empty());
    }
}

/// Presses OK, which the dialog refuses or does not offer: it stays open.
fn stays_open(app: &mut VectorcraftApp) {
    let _ = try_confirm(app);
    assert_eq!(kind(app).as_deref(), Some(export_for_screens::KIND));
}

#[test]
fn a_queued_download_requires_fresh_confirmation_after_file_revert() {
    use craft::ui::dialog::{HeldOk, dialog_id};

    for artboards in [1, 2] {
        let dir = vectorcraft_testkit::TempDir::new("screens-held-revert");
        let path = dir.join("saved.vectorcraft").to_string_lossy().into_owned();
        let (mut app, log) = app(artboards, true);
        app.run("artboard.rename", json!({"indices": [0], "name": "Saved"})).unwrap();
        app.session.execute("document.save", &json!({"path": path})).unwrap();
        app.run("artboard.rename", json!({"indices": [0], "name": "Edited"})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let reverts = app.session.active().unwrap().reverts;
        open(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(export_for_screens::KIND);
        assert!(!dialogs.with(|host| host.confirm_by_id(&ctx, id)));
        assert_eq!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Waiting));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        assert_eq!(app.session.active().unwrap().uid, uid);
        assert!(app.session.active().unwrap().reverts > reverts, "the actual file was loaded back into its tab");
        let settings = app.session.active().unwrap().doc.export_settings.clone();
        export_for_screens::pump(&mut app, &ctx);
        assert!(log.borrow().is_empty(), "the retired drawing's approval exports no restored content");
        assert_eq!(app.session.active().unwrap().doc.export_settings, settings);
        assert!(matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))));
        try_confirm(&mut app).unwrap();
        let log = log.borrow();
        let [(name, bytes)] = log.as_slice() else { panic!("one download") };
        if artboards == 1 {
            assert_eq!(name, "Saved.png");
        } else {
            let names = zip_names(bytes);
            assert!(names.iter().any(|name| name.ends_with("Saved.png")));
            assert!(!names.iter().any(|name| name.contains("Edited")));
        }
    }
}

#[test]
fn a_queued_download_still_uses_ordinary_edits_in_the_same_loaded_drawing() {
    use craft::ui::dialog::dialog_id;

    let (mut app, log) = app(1, true);
    open(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let id = dialog_id(export_for_screens::KIND);
    assert!(!dialogs.with(|host| host.confirm_by_id(&ctx, id)));
    app.run("artboard.rename", json!({"indices": [0], "name": "Current"})).unwrap();
    export_for_screens::pump(&mut app, &ctx);
    assert_eq!(log.borrow().iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Current.png"]);
}

#[test]
fn a_queued_export_requires_fresh_confirmation_after_switching_documents() {
    use craft::ui::dialog::{HeldOk, dialog_id};

    let (mut app, log) = app(1, true);
    let source = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 40, "height": 30})).unwrap();
    app.run("artboard.rename", json!({"indices": [0], "name": "Destination"})).unwrap();
    let destination = app.session.active().unwrap().uid;
    app.run("window.previousDocument", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, source);
    open(&mut app);

    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let id = dialog_id(export_for_screens::KIND);
    dialogs.with(|host| {
        assert!(!host.confirm_by_id(&ctx, id));
        assert_eq!(host.held_state(id), Some(HeldOk::Waiting));
    });
    app.run("window.nextDocument", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, destination);
    export_for_screens::pump(&mut app, &ctx);

    assert!(log.borrow().is_empty(), "the earlier OK cannot download from the destination tab");
    assert!(matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))));
    try_confirm(&mut app).unwrap();
    assert_eq!(log.borrow().iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Destination.png"]);
}

fn temp_folder(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("vc-efs-{tag}-{}", std::process::id()))
}

/// The files under `dir`, as paths below it with `/`, sorted.
pub(super) fn files_under(dir: &std::path::Path) -> Vec<String> {
    fn walk(at: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(at).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, out);
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"));
            }
        }
    }
    let mut out = vec![];
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// The names of the entries of ZIP archive `zip`, in order: each local file header holds its name
/// 30 bytes in, its compressed size at byte 18 and the lengths of the name and the extra field at
/// bytes 26 and 28.
pub(super) fn zip_names(zip: &[u8]) -> Vec<String> {
    const HEADER: [u8; 4] = [b'P', b'K', 3, 4];
    let mut names = vec![];
    let mut at = 0;
    while zip.get(at..at + 4) == Some(&HEADER[..]) {
        let short = |i: usize| usize::from(u16::from_le_bytes([zip[at + i], zip[at + i + 1]]));
        let size = u32::from_le_bytes([zip[at + 18], zip[at + 19], zip[at + 20], zip[at + 21]]) as usize;
        let (name, extra) = (short(26), short(28));
        names.push(String::from_utf8_lossy(&zip[at + 30..at + 30 + name]).into_owned());
        at += 30 + name + extra + size;
    }
    names
}

/// The saved or built-in format preset `name`.
fn preset(app: &mut VectorcraftApp, name: &str) -> Value {
    export_for_screens::export_presets(app).as_array().unwrap().iter().find(|p| p["name"] == name).cloned().unwrap()
}

/// The dialog's own request, with a row of every format its Format menu offers and every format's
/// settings as it opens, gets no note about an option a file doesn't read.
#[test]
fn the_dialogs_own_rows_and_settings_get_no_unused_option_notes() {
    let (mut app, _) = app(1, true);
    open(&mut app);
    let rows: Vec<Value> = [
        json!({"format": "png"}),
        json!({"format": "png8"}),
        json!({"format": "jpg", "quality": 100}),
        json!({"format": "webp"}),
        json!({"format": "gif"}),
        json!({"format": "tiff"}),
        json!({"format": "svg"}),
        json!({"format": "pdf"}),
        json!({"format": "pdf", "marks": {"trim": true}, "suffix": "-print"}),
        json!({"format": "eps"}),
        json!({"format": "ai"}),
        json!({"format": "vectorcraft"}),
    ]
    .into_iter()
    .map(|mut r| {
        r["scale"] = json!("1x");
        r
    })
    .collect();
    set(&mut app, "formats", json!(rows));
    let p = export_for_screens::params(&app, &values(&app)).unwrap().pictures.unwrap();
    let r = app.session.execute("document.exportForScreens", &p).unwrap();
    let unused: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("was not used")).collect();
    assert!(unused.is_empty(), "{unused:?}");
}

/// A resolution kept in a format's settings, which no file uses, is left out of the dialog, from the
/// document's settings and from a preset. The format's other settings and the row's resolution stay.
#[test]
fn a_resolution_in_kept_format_settings_is_left_out_of_the_dialog() {
    let (mut app, _) = app(1, true);
    let kept = json!({"formats": [{"format": "png", "scale": "300ppi"}], "settings": {"png": {"ppi": 150, "interlaced": true}}});
    app.run("assets.settings.set", kept.clone()).unwrap();
    app.run("document.exportPresets.save", json!({"name": "Print", "settings": kept})).unwrap();
    open(&mut app);
    let opened = values(&app);
    let mut applied = opened.clone();
    applied.insert("formats".into(), json!([{"format": "png", "scale": "1x", "suffix": ""}]));
    applied.insert("settings".into(), json!({}));
    screen_formats::apply_preset(&mut applied, &preset(&mut app, "Print")).unwrap();
    for (from, fields) in [("document", &opened), ("preset", &applied)] {
        let png = &fields["settings"]["png"];
        assert_eq!((png.get("ppi"), &png["interlaced"]), (None, &json!(true)), "{from}: {png}");
        assert_eq!(fields["formats"][0]["scale"], "300ppi", "{from}");
    }
}

#[test]
fn checked_artboards_read_as_a_range() {
    let (mut app, _) = app(5, false);
    open(&mut app);
    set(&mut app, "boards", json!([true, false, true, true, false]));
    frame(&mut app);
    // Nothing clicked: the fields stay as set.
    assert_eq!(field(&app, "boards"), json!([true, false, true, true, false]));
    for (boards, text) in [
        (vec![true, true, true], "1-3"),
        (vec![false, true, false, true], "2, 4"),
        (vec![true, false, true, true, false, true], "1, 3-4, 6"),
        (vec![false], ""),
    ] {
        assert_eq!(export_for_screens::range_text(&boards), text);
    }
}

/// The rect the frame `shapes` paint `texture` over; `None` when none paints it.
fn painted(shapes: &[egui::epaint::ClippedShape], texture: egui::TextureId) -> Option<egui::Rect> {
    let mut out: Option<egui::Rect> = None;
    for (shape, transform, _) in crate::tests_labels::painted_shapes(shapes) {
        if let egui::Shape::Mesh(mesh) = shape
            && mesh.texture_id == texture
        {
            let at = transform * mesh.calc_bounds();
            out = Some(out.map_or(at, |r| r.union(at)));
        }
    }
    out
}

/// The grid's tiles and the list's thumbnails are square; an artboard of another shape keeps its
/// proportions in them.
#[test]
fn an_artboards_picture_keeps_its_proportions() {
    let (mut app, _) = app(1, false);
    open(&mut app);
    for view in ["grid", "list"] {
        set(&mut app, "view", json!(view));
        frame(&mut app);
        let ctx = app.ui_ctx.clone().expect("a test app has a window");
        let out = crate::testing::part_frame(&mut app, &ctx, Default::default(), |app, ui| app.ui(ui));
        let tex = app.canvas.artboard_thumbs.as_ref().and_then(|(_, thumbs)| thumbs.first().cloned().flatten()).expect("the artboard has a picture");
        let drawn = painted(&out.shapes, tex.id()).expect("the artboard's picture is drawn");
        let (picture, shown) = (tex.size_vec2(), drawn.size());
        assert!(picture.x > picture.y, "the 60×40 pt artboard is wider than high");
        assert!((shown.x / shown.y - picture.x / picture.y).abs() < 0.02, "{view}: a {picture:?} picture is drawn {shown:?}");
    }
}

#[test]
fn opens_with_the_artboards_the_artboard_tool_selected_and_exports_only_them() {
    let (mut app, log) = app(4, true);
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let view = app.view_info();
    let click = |app: &mut VectorcraftApp, i: usize, shift: bool| {
        let mods = Mods { shift, ..Default::default() };
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(app, &PointerEvent { kind, pos: boards[i].center(), mods, backquote: false, pressure: 1.0, pen: None }, view);
        }
    };
    // A click on artboard 2 and a Shift-click on artboard 3 select those two. The dialog opens with
    // them checked, and Download writes only them.
    click(&mut app, 1, false);
    click(&mut app, 2, true);
    open(&mut app);
    assert_eq!(
        (field(&app, "select"), field(&app, "range"), field(&app, "boards")),
        (json!("range"), json!("2-3"), json!([false, true, true, false]))
    );
    frame(&mut app);
    assert_eq!(field(&app, "boards"), json!([false, true, true, false]), "drawing the dialog keeps them");
    try_confirm(&mut app).unwrap();
    // Create Sub-folders is on by default, a folder per scale.
    {
        let log = log.borrow();
        let [(_, zip)] = log.as_slice() else { panic!("one zip") };
        assert_eq!(zip_names(zip), ["1x/Artboard-2.png", "1x/Artboard-3.png"]);
    }
    // With every artboard selected it opens on All.
    click(&mut app, 0, true);
    click(&mut app, 3, true);
    open(&mut app);
    assert_eq!((field(&app, "select"), field(&app, "range"), field(&app, "boards")), (json!("all"), json!("1-4"), json!([true, true, true, true])));
}

#[test]
fn opens_with_the_rows_selected_in_the_artboards_panel_else_on_the_saved_choice() {
    let (mut app, _) = app(4, true);
    // An export of the full document with a prefix and a JPEG row is the saved choice.
    app.run("file.exportForScreens", json!({"fullDocument": true, "prefix": "proof-", "formats": [{"format": "jpg", "quality": 80, "scale": "2x"}]}))
        .unwrap();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    let ctx = crate::testing::ui_context();
    let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 400.0)));
    let panel = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let raw = egui::RawInput { events, time: Some(time), screen_rect: screen, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| crate::panels::artboards::show(app, ui));
        out.textures_delta.clear();
        out
    };
    // With the Artboard tool in use, a click on Artboard 2's row and a Shift-click on Artboard 3's
    // select those two. The dialog opens with them checked instead of the saved Full Document.
    let rows = panel(&mut app, 0.0, vec![]);
    for (time, label, modifiers) in [(1.0, "Artboard 2", egui::Modifiers::NONE), (2.0, "Artboard 3", egui::Modifiers::SHIFT)] {
        let at = screen_text_at(&rows, label);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers };
        panel(&mut app, time, vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at), button(true), button(false)]);
        // The frame after the click, as the hosts draw it: the list reports a Shift-click's range there.
        panel(&mut app, time + 0.1, vec![]);
    }
    assert_eq!(crate::panels::artboards::picked(&app, 4), [1, 2], "the panel highlights rows 2 and 3");
    open(&mut app);
    let picked = values(&app);
    assert_eq!((&picked["select"], &picked["range"], &picked["boards"]), (&json!("range"), &json!("2-3"), &json!([false, true, true, false])));
    // With the Selection tool in use, the dialog opens on the saved choice.
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    open(&mut app);
    assert_eq!((field(&app, "select"), field(&app, "range"), field(&app, "boards")), (json!("full"), json!("1-4"), json!([true, true, true, true])));
    assert_eq!((field(&app, "prefix"), field(&app, "formats")[0]["format"].clone()), (json!("proof-"), json!("jpg")));
    // Only the artboard fields differ.
    let others = |fields: &serde_json::Map<String, Value>| {
        let mut f = fields.clone();
        for k in ["select", "range", "boards"] {
            f.remove(k);
        }
        f
    };
    assert_eq!(others(&picked), others(&values(&app)));
}

#[test]
fn exports_into_the_folder_and_shows_it() {
    let (mut app, log) = app(2, false);
    let dir = temp_folder("desk");
    let folder = dir.to_string_lossy().replace('\\', "/");
    open(&mut app);
    set(&mut app, "folder", json!(folder));
    set(&mut app, "subfolders", json!(true));
    set(
        &mut app,
        "formats",
        json!([{"format": "png", "scale": "1x", "suffix": ""}, {"format": "png", "scale": "120w", "suffix": "@120w"}, {"format": "svg", "scale": "1x", "suffix": ""}]),
    );
    // A bad range keeps the dialog open; so does no folder.
    set(&mut app, "select", json!("range"));
    set(&mut app, "range", json!("7"));
    stays_open(&mut app);
    set(&mut app, "range", json!("2"));
    set(&mut app, "folder", json!(" "));
    assert!(try_confirm(&mut app).is_err());
    set(&mut app, "folder", json!(folder));
    try_confirm(&mut app).unwrap();
    assert_eq!(kind(&app), None);
    assert_eq!(files_under(&dir), ["120w/Artboard-2@120w.png", "1x/Artboard-2.png", "SVG/Artboard-2.svg"]);
    let png = craft_image_codecs::decode(&std::fs::read(dir.join("120w").join("Artboard-2@120w.png")).unwrap())
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap();
    assert_eq!((png.width(), png.height()), (120, 80));
    assert_eq!(
        log.borrow().iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
        [format!("{folder}/1x/Artboard-2.png")],
        "Open Location shows the first file"
    );
    // It reopens on those settings.
    open(&mut app);
    assert_eq!((field(&app, "select"), field(&app, "range"), field(&app, "boards")), (json!("range"), json!("2"), json!([false, true])));
    assert_eq!(field(&app, "formats")[1]["scale"], json!("120w"));
    assert_eq!((field(&app, "subfolders"), field(&app, "folder")), (json!(true), json!(folder)));
    let _ = std::fs::remove_dir_all(dir);
}

/// [`app`] on the desktop with Background Export's thread-safe writer, which records the files it
/// is given once `gate` opens.
fn app_with_worker(artboards: usize, gate: &Gate) -> (VectorcraftApp, Log, Files) {
    let (mut app, log) = app(artboards, false);
    let (files, g) = (Files::default(), gate.clone());
    let recorded = files.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        g.wait();
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    (app, log, files)
}

/// A scripted exclusive writer using the test's existing recording and failure callbacks.
fn exclusive_writer(app: &mut VectorcraftApp) {
    #[cfg(not(target_arch = "wasm32"))]
    if !app.session.prefs.background_export {
        app.services.write_new = Some(crate::testing::new_file_writer());
        return;
    }
    if let Some(write) = app.services.write_shared.clone() {
        app.services.write_new = Some(Arc::new(move |p, b| {
            if std::path::Path::new(p).exists() {
                return Ok(false);
            }
            write(p, b).map(|()| true)
        }));
    }
}

fn background_export(app: &mut VectorcraftApp, on: bool) {
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": on}})).unwrap();
}

/// The files reply `r` names (its `files`, else the ZIP at its `path`) as they are on disk.
fn on_disk(r: &Value) -> Vec<(String, Vec<u8>)> {
    let paths: Vec<&str> = match r["path"].as_str() {
        Some(zip) => vec![zip],
        None => r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect(),
    };
    paths.into_iter().map(|p| (p.to_string(), std::fs::read(p).unwrap())).collect()
}

/// With Background Export on, OK closes the dialog with nothing written, and the background thread
/// writes the files OK writes at once with it off: the same names (`-2` included), sub-folders and
/// bytes, and the same status; Open Location shows the first file once it is written. The same
/// holds for one ZIP in the folder.
#[test]
fn the_files_are_written_in_the_background_as_at_once() {
    let rows = json!([{"format": "png", "scale": "1x", "suffix": ""}, {"format": "png", "scale": "2x", "suffix": "@2x"}, {"format": "svg", "scale": "1x", "suffix": ""}]);
    let dir = temp_folder("background");
    let folder = dir.to_string_lossy().replace('\\', "/");
    for zip in [false, true] {
        let gate = Gate::default();
        let (mut app, log, files) = app_with_worker(2, &gate);
        app.run("artboard.setProps", json!({"index": 0, "name": "Icon"})).unwrap();
        app.run("artboard.setProps", json!({"index": 1, "name": "icon"})).unwrap();
        // The zip through the command, the files through the dialog's OK, whose files are the ones in the folder.
        let export = |app: &mut VectorcraftApp| -> Option<Value> {
            if zip {
                let p = json!({"folder": folder, "zip": true, "folders": "rows", "name": "<name>", "formats": rows, "openLocation": true});
                return Some(app.run("file.exportForScreens", p).unwrap());
            }
            open(app);
            set(app, "folder", json!(folder));
            set(app, "subfolders", json!(true));
            set(app, "formats", rows.clone());
            try_confirm(app).unwrap();
            assert_eq!(kind(app), None, "closed");
            None
        };
        let in_folder = || -> Vec<(String, Vec<u8>)> {
            files_under(&dir).into_iter().map(|f| (format!("{folder}/{f}"), std::fs::read(dir.join(&f)).unwrap())).collect()
        };
        background_export(&mut app, false);
        let want = export(&mut app).map_or_else(in_folder, |r| on_disk(&r));
        if !zip {
            assert_eq!(want.len(), 6);
            assert!(want.iter().any(|(f, _)| *f == format!("{folder}/1x/icon-2.png")), "a name taken gets -2");
        }
        let (status, shown) = (app.ui.status.clone(), log.borrow().clone());
        assert_eq!(shown.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
        log.borrow_mut().clear();
        background_export(&mut app, true);
        if let Some(r) = export(&mut app) {
            assert_eq!(r["background"], true, "{r}");
        }
        assert_eq!(app.ui.status, format!("Exporting {}…", dir.file_name().unwrap().to_string_lossy()));
        assert!(written(&files).is_empty() && log.borrow().is_empty(), "nothing written yet");
        gate.open();
        background::wait_all(&mut app);
        let mut got = files.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, want, "zip: {zip}");
        assert_eq!((app.ui.status.clone(), log.borrow().clone()), (status, shown));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_asset_export_panel_writes_in_the_background_as_at_once() {
    let gate = Gate::default();
    let (mut app, _, files) = app_with_worker(1, &gate);
    app.run("select.all", json!({})).unwrap();
    app.run("assets.add", json!({"multiple": false})).unwrap();
    let dir = temp_folder("assets-background");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let p = json!({"folder": folder, "formats": [{"format": "png", "scale": "2x", "suffix": "@2x"}, {"format": "svg"}]});
    background_export(&mut app, false);
    let want = on_disk(&crate::io::export_files(&mut app, "assets.export", p.clone()).unwrap());
    assert_eq!(want.len(), 2);
    let status = app.ui.status.clone();
    std::fs::remove_dir_all(&dir).unwrap();
    background_export(&mut app, true);
    assert_eq!(crate::io::export_files(&mut app, "assets.export", p).unwrap()["background"], true);
    assert!(written(&files).is_empty(), "nothing written yet");
    gate.open();
    background::wait_all(&mut app);
    assert_eq!((files.lock().unwrap().clone(), app.ui.status.clone()), (want, status));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn edits_after_ok_do_not_reach_the_files() {
    let gate = Gate::default();
    let (mut app, _, files) = app_with_worker(1, &gate);
    let dir = temp_folder("snapshot");
    let p = json!({"folder": dir.to_string_lossy().replace('\\', "/"), "formats": [{"format": "svg"}]});
    background_export(&mut app, false);
    let want = on_disk(&app.run("file.exportForScreens", p.clone()).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    background_export(&mut app, true);
    assert_eq!(app.run("file.exportForScreens", p).unwrap()["background"], true);
    app.run("select.all", json!({})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(*files.lock().unwrap(), want, "the document as it was at OK");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two exports written in the background one after the other each journal their step, except an asset
/// export behind an Export for Screens: it would play with the settings that one leaves in the document.
#[test]
fn a_background_export_behind_another_keeps_its_step() {
    let (screens, assets) = ("document.exportForScreens", "assets.export");
    for (first, second, kept) in [(screens, screens, true), (assets, screens, true), (assets, assets, true), (screens, assets, false)] {
        let gate = Gate::default();
        let (mut app, _, files) = app_with_worker(1, &gate);
        app.run("select.all", json!({})).unwrap();
        app.run("assets.add", json!({"multiple": false})).unwrap();
        background_export(&mut app, true);
        let dir = temp_folder("two-steps");
        let folders = ["first", "second"].map(|name| dir.join(name).to_string_lossy().replace('\\', "/"));
        let start = app.session.journal.len();
        for (id, folder) in [first, second].into_iter().zip(&folders) {
            let p = json!({"folder": folder, "formats": [{"format": "svg"}]});
            assert_eq!(crate::io::export_files(&mut app, id, p).unwrap()["background"], true);
        }
        assert_eq!(app.session.journal.len(), start, "no file is finished yet");
        gate.open();
        background::wait_all(&mut app);
        assert_eq!(written(&files).len(), 2, "{first}, {second}");
        let steps: Vec<_> = app.session.journal.since(start).iter().map(|(id, p)| (id.as_str(), p["folder"].as_str().unwrap())).collect();
        let want = [(first, folders[0].as_str()), (second, folders[1].as_str())];
        assert_eq!(steps, want[..if kept { 2 } else { 1 }], "{first}, {second}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// An export into the folder its export preset keeps, with no folder of its own, is written in the
/// background as one into a folder it names, and the status bar names that folder.
#[test]
fn an_export_into_a_presets_folder_writes_in_the_background() {
    let gate = Gate::default();
    let (mut app, _, files) = app_with_worker(1, &gate);
    let dir = temp_folder("preset-folder");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let settings = json!({"formats": [{"format": "svg"}], "folder": folder});
    app.run("document.exportPresets.save", json!({"name": "Kept", "settings": settings})).unwrap();
    let p = json!({"exportPreset": "Kept"});
    background_export(&mut app, false);
    let want = on_disk(&app.run("file.exportForScreens", p.clone()).unwrap());
    assert_eq!(want.len(), 1);
    let status = app.ui.status.clone();
    assert_eq!(status, format!("Exported 1 file to {folder}"));
    std::fs::remove_dir_all(&dir).unwrap();
    background_export(&mut app, true);
    assert_eq!(app.run("file.exportForScreens", p).unwrap()["background"], true);
    assert!(written(&files).is_empty(), "nothing written yet");
    gate.open();
    background::wait_all(&mut app);
    assert_eq!((files.lock().unwrap().clone(), app.ui.status.clone()), (want, status));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Cancel stops the export before its next file; the file being written when it came stays.
#[test]
fn cancel_stops_the_export_before_its_next_file() {
    let (gate, writing) = (Gate::default(), Gate::default());
    let (mut app, _) = app(3, false);
    let files = Files::default();
    let (f, g, w) = (files.clone(), gate.clone(), writing.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        w.open();
        g.wait();
        f.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    let dir = temp_folder("cancel");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let r = app.run("file.exportForScreens", json!({"folder": folder, "formats": [{"format": "svg"}]})).unwrap();
    assert_eq!(r["background"], true, "{r}");
    writing.wait();
    assert_eq!(app.run("file.cancelExport", json!({})).unwrap()["cancelled"], 1);
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files), [format!("{folder}/Artboard-1.svg")]);
    assert_eq!(app.ui.status, crate::io::EXPORT_CANCELLED);
    assert!(app.session.active().unwrap().doc.export_settings.is_empty(), "a canceled worker does not remember its settings");
    let _ = std::fs::remove_dir_all(&dir);
}

/// With Background Export turned off, an export into the same folder is written after the one in
/// the background, and the interface does not wait for either. Its files hold the artwork as it was
/// when the export was asked for, and an action that starts to record meanwhile gets no step for it.
#[test]
fn an_export_made_at_once_waits_for_one_in_the_background() {
    let gate = Gate::default();
    let (mut app, _, files) = app_with_worker(1, &gate);
    let dir = temp_folder("twice");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let p = json!({"folder": folder, "formats": [{"format": "svg"}]});
    assert_eq!(app.run("file.exportForScreens", p.clone()).unwrap()["background"], true);
    background_export(&mut app, false);
    let waited = gate.open_on_wait();
    let r = app.run("file.exportForScreens", p).unwrap();
    assert_eq!(r, json!({"background": true, "queued": true}));
    assert!(!waited.get(), "the interface waited for the export in the background");
    let file = format!("{folder}/Artboard-1.svg");
    assert!(!std::path::Path::new(&file).exists());
    let start = app.session.journal.len();
    app.ui.recording = Some((0, "Take".into(), start));
    app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
    gate.open();
    background::wait_all(&mut app);
    // The one in the background goes through its own writer, and the one made at once writes the file.
    assert_eq!(written(&files), [file.as_str()]);
    assert_eq!(std::fs::read(&file).unwrap(), files.lock().unwrap()[0].1, "both hold the same artwork");
    let steps: Vec<String> = app.session.journal_for_action(start).into_iter().map(|(id, _)| id).collect();
    assert_eq!(steps, ["shape.rectangle"]);
    assert!(app.ui.recording.is_some());
    assert_eq!(app.ui.status, format!("Exported 1 file to {folder}"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without a folder (a script or an agent on the desktop) the files come back in the reply at once,
/// with Background Export on too.
#[test]
fn an_export_without_a_folder_replies_with_its_files() {
    let (mut app, _, files) = app_with_worker(1, &Gate::default());
    let r = app.run("file.exportForScreens", json!({"formats": [{"format": "svg"}]})).unwrap();
    assert!(r.get("background").is_none(), "{r}");
    assert_eq!(r["files"][0]["name"], "Artboard-1.svg");
    assert!(app.background.jobs.is_empty() && written(&files).is_empty());
}

/// OK asks before it replaces files that are in the folder, with Background Export off and on:
/// nothing is written while it asks, Cancel writes nothing, and OK writes every file.
#[test]
fn export_asks_before_replacing_files_that_are_there() {
    for background in [false, true] {
        let gate = Gate::default();
        gate.open();
        let (mut app, _, files) = app_with_worker(2, &gate);
        background_export(&mut app, background);
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        exclusive_writer(&mut app);
        let dir = vectorcraft_testkit::TempDir::new("screens-replace");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let there = format!("{folder}/Artboard-1.png");
        std::fs::write(&there, b"other art").unwrap();
        let export = |app: &mut VectorcraftApp| {
            open(app);
            for (key, value) in
                [("folder", json!(folder)), ("subfolders", json!(false)), ("formats", json!([{"format": "png", "scale": "1x", "suffix": ""}]))]
            {
                set(app, key, value);
            }
            confirm_export(app);
            background::wait_all(app);
            assert_eq!(super::confirm::open_replace_files(app), Some(vec![there.clone()]), "in the background: {background}");
            assert_eq!(files_under(&dir), ["Artboard-1.png"], "nothing is written while it asks");
            assert!(written(&files).is_empty());
        };
        export(&mut app);
        crate::tests::picks::answer_replace(&mut app, false);
        background::wait_all(&mut app);
        assert_eq!(files_under(&dir), ["Artboard-1.png"], "Cancel writes nothing");
        assert_eq!(std::fs::read(&there).unwrap(), b"other art");
        assert!(written(&files).is_empty());
        export(&mut app);
        crate::tests::picks::answer_replace(&mut app, true);
        background::wait_all(&mut app);
        if background {
            assert_eq!(written(&files), [there.clone(), format!("{folder}/Artboard-2.png")]);
        } else {
            assert_eq!(files_under(&dir), ["Artboard-1.png", "Artboard-2.png"]);
            assert!(std::fs::read(&there).unwrap().starts_with(b"\x89PNG"), "OK replaces the file");
        }
    }
}

/// An export waiting on the background thread behind another one into the same folder asks about
/// the files that one writes, and OK writes it as the document was when it started.
#[test]
fn an_export_queued_behind_another_asks_about_its_files() {
    let gate = Gate::default();
    let (mut app, _) = app(1, false);
    let dir = vectorcraft_testkit::TempDir::new("screens-replace-queued");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let g = gate.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        g.wait();
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
    exclusive_writer(&mut app);
    let p = json!({"folder": folder, "formats": [{"format": "svg"}]});
    let file = format!("{folder}/Artboard-1.svg");
    for fill in ["#ff0000", "#00ff00"] {
        app.run("select.all", json!({})).unwrap();
        app.run("paint.setFill", json!({"color": fill})).unwrap();
        assert_eq!(app.run("file.exportForScreens", p.clone()).unwrap()["background"], true);
    }
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    gate.open();
    background::wait_all(&mut app);
    let svg = || std::fs::read_to_string(&file).unwrap();
    assert_eq!(super::confirm::open_replace_files(&app), Some(vec![file.clone()]));
    assert!(svg().contains("#ff0000") || svg().contains("red"), "{}", svg());
    crate::tests::picks::answer_replace(&mut app, true);
    background::wait_all(&mut app);
    assert!(svg().contains("#00ff00") || svg().contains("lime"), "{}", svg());
}

/// A canceled queued export leaves only unrelated edits in the journal; failed writes do too.
#[test]
fn queued_exports_do_not_journal_cancellation_or_failure() {
    for fail in [false, true] {
        let gate = Gate::default();
        let (mut app, _) = app(1, false);
        let dir = vectorcraft_testkit::TempDir::new("queued-export-journal");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let g = gate.clone();
        app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
            g.wait();
            if fail { Err("write refused".into()) } else { std::fs::write(p, b).map_err(|e| e.to_string()) }
        }));
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        exclusive_writer(&mut app);
        let p = json!({"folder": folder, "formats": [{"format": "svg"}]});
        let before = app.session.journal.len();
        app.run("file.exportForScreens", p.clone()).unwrap();
        app.run("file.exportForScreens", p).unwrap();
        app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
        let edit = app.session.journal.last().unwrap().clone();
        gate.open();
        background::wait_all(&mut app);
        if fail {
            assert!(app.ui.status.contains("write refused"), "{}", app.ui.status);
        } else {
            assert!(super::confirm::open_replace_files(&app).is_some());
            crate::tests::picks::answer_replace(&mut app, false);
        }
        assert!(
            app.session.journal.since(before).iter().all(|(id, _)| id != "document.exportForScreens"),
            "canceled, failed, or superseded prepared exports are not recorded"
        );
        assert!(app.session.journal.since(before).contains(&edit), "the later edit stays");
    }
}

/// Presses OK on Export for Screens, with the frames that close it and open what follows.
fn confirm_export(app: &mut VectorcraftApp) {
    try_confirm(app).unwrap();
    frame(app);
    frame(app);
}

/// The ZIP of an export is asked about under its own name, and an export to files that are not
/// there asks nothing.
#[test]
fn export_asks_about_the_zip_it_writes() {
    let (mut app, _) = app(1, false);
    app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
    exclusive_writer(&mut app);
    let dir = vectorcraft_testkit::TempDir::new("screens-replace-zip");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let p = json!({"folder": folder, "zip": true, "formats": [{"format": "svg"}]});
    let zip = app.run("file.exportForScreens", p.clone()).unwrap()["path"].as_str().unwrap().to_string();
    std::fs::write(&zip, b"other files").unwrap();
    let r = app.run("file.exportForScreens", p).unwrap();
    assert_eq!(r["pending"], super::confirm::REPLACE_FILES, "{r}");
    assert_eq!(super::confirm::open_replace_files(&app), Some(vec![zip.clone()]));
    assert_eq!(std::fs::read(&zip).unwrap(), b"other files");
    crate::tests::picks::answer_replace(&mut app, true);
    assert!(std::fs::read(&zip).unwrap().starts_with(b"PK"), "OK replaces the ZIP");
}

/// The command's refusal keeps the dialog open and starts nothing, as at once.
#[test]
fn a_refused_export_keeps_the_dialog_open_with_background_export_on() {
    let (mut app, _, files) = app_with_worker(2, &Gate::default());
    open(&mut app);
    set(&mut app, "folder", json!(temp_folder("refused").to_string_lossy().replace('\\', "/")));
    set(&mut app, "formats", json!([{"format": "dxf", "scale": "1x", "suffix": ""}]));
    let e = try_confirm(&mut app).unwrap_err();
    assert!(e.contains("Export for Screens writes png"), "{e}");
    assert_eq!((kind(&app).as_deref(), app.ui.status.as_str()), (Some(export_for_screens::KIND), e.as_str()));
    assert!(app.background.jobs.is_empty() && written(&files).is_empty());
}

#[test]
fn the_web_downloads_one_zip_or_the_file() {
    let (mut app, log) = app(2, true);
    open(&mut app);
    frame(&mut app);
    set(
        &mut app,
        "formats",
        json!([{"format": "png", "scale": "1x", "suffix": ""}, {"format": "jpg", "quality": 80, "scale": "2x", "suffix": "@2x"}]),
    );
    set(&mut app, "settings", json!({"png": {"background": "black"}}));
    try_confirm(&mut app).unwrap();
    {
        // Four files: one zip.
        let log = log.borrow();
        let [(name, zip)] = log.as_slice() else { panic!("one download: {:?}", log.iter().map(|(n, _)| n).collect::<Vec<_>>()) };
        assert_eq!(name, "Untitled-1.zip");
        assert_eq!(zip_names(zip), ["1x/Artboard-1.png", "2x/Artboard-1@2x.jpg", "1x/Artboard-2.png", "2x/Artboard-2@2x.jpg"]);
    }
    // One file downloads as itself, with the format's settings.
    log.borrow_mut().clear();
    open(&mut app);
    assert_eq!(field(&app, "settings")["png"]["background"], json!("black"), "remembered");
    set(&mut app, "select", json!("range"));
    set(&mut app, "range", json!("1"));
    set(&mut app, "formats", json!([{"format": "png", "scale": "1x", "suffix": ""}]));
    try_confirm(&mut app).unwrap();
    let log = log.borrow();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].0, "Artboard-1.png");
    assert_eq!(
        craft_image_codecs::decode(&log[0].1)
            .map(|__cimg| {
                let (__w, __h) = __cimg.dimensions();
                match (__cimg.layout(), __cimg.sample_type()) {
                    (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
                }
            })
            .unwrap()
            .to_rgba8()
            .get_pixel(1, 1)
            .0,
        [0, 0, 0, 255],
        "the PNG settings' background"
    );
}

/// Two identical format rows write one file: the status line counts it once, and the web
/// downloads that file as itself rather than as a ZIP of one file.
#[test]
fn identical_format_rows_count_and_download_as_one_file() {
    let (mut app, log) = app(1, true);
    open(&mut app);
    let row = json!({"format": "png", "scale": "1x", "suffix": ""});
    set(&mut app, "formats", json!([row.clone(), row]));
    let names = Window::default().names(&mut app);
    assert!(names.iter().any(|n| n.contains("Selected: 1, Total number of files to export: 1")), "{names:?}");
    try_confirm(&mut app).unwrap();
    let log = log.borrow();
    let downloads: Vec<&str> = log.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(downloads, ["Artboard-1.png"]);
}

/// Include Artboard Fill: checked, the file shows the artboard's background color behind the art
/// (on transparency too); unchecked, it doesn't, and the dialog reopens unchecked.
#[test]
fn include_artboard_fill_reaches_the_files_and_is_remembered() {
    let (mut app, log) = app(1, true);
    app.run("artboard.setProps", json!({"index": 0, "color": "#ff0000"})).unwrap();
    for include in [true, false] {
        log.borrow_mut().clear();
        open(&mut app);
        assert_eq!(field(&app, "includeArtboardFill"), json!(true), "on until unchecked");
        set(&mut app, "includeArtboardFill", json!(include));
        set(&mut app, "settings", json!({"png": {"background": "transparent"}}));
        frame(&mut app);
        try_confirm(&mut app).unwrap();
        let px = craft_image_codecs::decode(&log.borrow()[0].1)
            .map(|__cimg| {
                let (__w, __h) = __cimg.dimensions();
                match (__cimg.layout(), __cimg.sample_type()) {
                    (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
                }
            })
            .unwrap()
            .to_rgba8()
            .get_pixel(58, 38)
            .0;
        assert_eq!(px, if include { [255, 0, 0, 255] } else { [0, 0, 0, 0] }, "include {include}");
        if include {
            continue;
        }
        open(&mut app);
        assert_eq!(field(&app, "includeArtboardFill"), json!(false), "remembered");
    }
}

#[test]
fn the_status_bar_says_when_an_image_could_not_be_decoded() {
    const NOTE: &str = "with 1 note: an image couldn't be decoded and is missing from the picture";
    // A PNG whose header reads but whose pixel data is cut short: the renderer draws nothing for it.
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let place = |app: &mut VectorcraftApp| vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({"at": [10, 10]}));
    let rows = json!([{"format": "png", "scale": "1x", "suffix": ""}, {"format": "jpg", "scale": "2x", "suffix": "@2x"}]);
    let dir = temp_folder("undecoded");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let (mut desktop, log) = app(1, false);
    desktop.run("file.exportForScreens", json!({"folder": folder, "formats": rows})).unwrap();
    assert_eq!(desktop.ui.status, format!("Exported 2 files to {folder}"));
    place(&mut desktop);
    desktop.run("file.exportForScreens", json!({"folder": folder, "formats": rows, "openLocation": true})).unwrap();
    assert_eq!(desktop.ui.status, format!("Saved {folder} {NOTE}"));
    assert_eq!(log.borrow().len(), 1, "Open Location still shows the first file");
    let r = desktop.run("file.exportForScreens", json!({"folder": folder, "formats": rows, "zip": true})).unwrap();
    assert_eq!(desktop.ui.status, format!("Saved {} {NOTE}", r["path"].as_str().unwrap()));
    // The Asset Export panel's export goes the same way.
    desktop.run("select.all", json!({})).unwrap();
    desktop.run("assets.add", json!({"multiple": false})).unwrap();
    crate::io::export_files(&mut desktop, "assets.export", json!({"folder": folder, "formats": rows})).unwrap();
    assert_eq!(desktop.ui.status, format!("Saved {folder} {NOTE}"), "assets.export");
    let (mut web, _) = app(1, true);
    place(&mut web);
    web.run("file.exportForScreens", json!({"zip": true, "formats": rows})).unwrap();
    assert_eq!(web.ui.status, format!("Saved Untitled-1.zip {NOTE}"));
    let _ = std::fs::remove_dir_all(dir);
}

/// An export into a folder with several notes, from Export for Screens and from the Asset Export
/// panel: the status bar names the first, counts them, and keeps every one of them for its hover.
#[test]
fn an_export_into_a_folder_keeps_every_note_for_the_hover() {
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let dir = temp_folder("notes");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let rows = json!([{"format": "png", "scale": "1x", "suffix": ""}]);
    let (mut app, _) = app(1, false);
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({"at": [10, 10]}));
    app.run("text.create", json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let r = app.run("file.exportForScreens", json!({"folder": folder, "formats": rows})).unwrap();
    let notes = crate::io::notes_of(&r);
    assert_eq!(notes.len(), 2, "{r}");
    assert!(app.ui.status.starts_with(&format!("Saved {folder} with 2 notes: {}", notes[0])), "{}", app.ui.status);
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)));
    app.ui.status_notes = None;
    app.run("select.all", json!({})).unwrap();
    app.run("assets.add", json!({"multiple": false})).unwrap();
    let r = crate::io::export_files(&mut app, "assets.export", json!({"folder": folder, "formats": rows})).unwrap();
    let notes = crate::io::notes_of(&r);
    assert_eq!(notes.len(), 2, "{r}");
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)), "assets.export");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_preset_export_reopens_on_its_rows() {
    let (mut app, _) = app(1, true);
    app.run("file.exportForScreens", json!({"preset": "density", "fullDocument": true})).unwrap();
    open(&mut app);
    assert_eq!(field(&app, "preset"), json!("density"));
    assert_eq!(field(&app, "select"), json!("full"));
    assert_eq!(field(&app, "subfolders"), json!(true));
    let rows = field(&app, "formats");
    assert_eq!(rows.as_array().unwrap().len(), 6);
    assert_eq!((rows[0]["scale"].clone(), rows[0]["folder"].clone()), (json!("0.75x"), json!("ldpi")));
    frame(&mut app);
    // Agents' numeric sizes show as text.
    app.run(
        "file.exportForScreens",
        json!({"formats": [{"format": "png", "width": 64}, {"format": "png", "scale": 3}, {"format": "png", "ppi": 144}]}),
    )
    .unwrap();
    open(&mut app);
    let scales: Vec<Value> = field(&app, "formats").as_array().unwrap().iter().map(|r| r["scale"].clone()).collect();
    assert_eq!(scales, [json!("64w"), json!("3x"), json!("144ppi")]);
}

fn screen_text_at(out: &egui::FullOutput, label: &str) -> egui::Pos2 {
    crate::tests_labels::text_shapes(out)
        .into_iter()
        .find(|(t, _)| t.galley.text().trim() == label)
        .map(|(t, transform)| (transform * t.visual_bounding_rect()).center())
        .unwrap_or_else(|| panic!("missing {label}: {}", crate::tests_labels::shapes_text(out)))
}

/// First-directory entries of the big-endian TIFF chosen below: tag, type, count, inline value.
fn big_tiff_tags(bytes: &[u8]) -> Vec<(u16, u16, u32, u16)> {
    assert_eq!(&bytes[..4], b"MM\0*");
    let short = |at| u16::from_be_bytes(bytes[at..at + 2].try_into().unwrap());
    let long = |at| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    let dir = long(4) as usize;
    (0..usize::from(short(dir)))
        .map(|i| {
            let at = dir + 2 + 12 * i;
            (short(at), short(at + 2), long(at + 4), short(at + 8))
        })
        .collect()
}

/// Frames of the app's own window (`app.ui_ctx`, where its dialogs are) with the accessibility
/// tree, input events and a clock; each frame runs the dialog layer's pump after it. The window is
/// 1280 by 900 unless `sized` gives another size.
#[derive(Default)]
pub(super) struct Window {
    time: f64,
    size: Option<egui::Vec2>,
}

impl Window {
    /// A window of `size` instead of the default 1280 by 900.
    fn sized(size: egui::Vec2) -> Self {
        Self { size: Some(size), ..Self::default() }
    }

    fn run(&mut self, app: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
        let ctx = app.ui_ctx.clone().expect("a test app has a window");
        ctx.enable_accesskit();
        self.time += 0.1;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, self.size.unwrap_or(egui::vec2(1280.0, 900.0)));
        let input = egui::RawInput { events, time: Some(self.time), screen_rect: Some(screen), ..Default::default() };
        // The window's frame with the app's frame input, as the hosts run it: the controls' commands reach the app.
        let out = crate::testing::part_frame(app, &ctx, input, |app, ui| app.ui(ui));
        super::host::pump(app, &ctx);
        out
    }

    /// The names the accessibility tree gives what the window shows, after the frame that lays the
    /// dialogs out.
    pub(super) fn names(&mut self, app: &mut VectorcraftApp) -> Vec<String> {
        self.run(app, vec![]);
        let out = self.run(app, vec![]);
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        nodes.iter().filter_map(|(_, n)| n.label().map(str::to_string)).collect()
    }

    /// The bounds of the control of `role` named `label`, with the frame they are from.
    fn bounds(&mut self, app: &mut VectorcraftApp, label: &str, role: Role) -> (egui::Rect, egui::FullOutput) {
        self.run(app, vec![]);
        let out = self.run(app, vec![]);
        let nodes = out.platform_output.accesskit_update.as_ref().map(|u| u.nodes.as_slice()).unwrap_or_default();
        let (_, n) =
            nodes.iter().find(|(_, n)| n.label() == Some(label) && n.role() == role).unwrap_or_else(|| panic!("no {role:?} named {label:?}"));
        let b = n.bounds().expect("bounds");
        let rect = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
        (rect, out)
    }

    /// The center of the control of `role` named `label`.
    fn at(&mut self, app: &mut VectorcraftApp, label: &str, role: Role) -> egui::Pos2 {
        self.bounds(app, label, role).0.center()
    }

    /// Presses and releases the primary button at `at`.
    fn click(&mut self, app: &mut VectorcraftApp, at: egui::Pos2) {
        for pressed in [true, false] {
            let button = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            self.run(app, vec![egui::Event::PointerMoved(at), button]);
        }
    }

    /// Clicks the control of `role` named `label`.
    pub(super) fn press(&mut self, app: &mut VectorcraftApp, label: &str, role: Role) {
        let at = self.at(app, label, role);
        self.click(app, at);
        self.run(app, vec![]);
    }

    /// Double-clicks the name painted on the tile or row named `label`.
    fn double_click_name(&mut self, app: &mut VectorcraftApp, label: &str) {
        let (item, out) = self.bounds(app, label, Role::ListItem);
        // A long name is cut in its middle, so its start finds it. The dialog paints over the window, so the last such
        // text inside the item is the item's own.
        let start = label.chars().next().expect("a name");
        let name = crate::tests_labels::text_shapes(&out)
            .into_iter()
            .filter(|(t, _)| t.galley.text().starts_with(start))
            .map(|(t, transform)| (transform * t.visual_bounding_rect()).center())
            .rfind(|at| item.contains(*at))
            .unwrap_or_else(|| panic!("no name painted on {label:?}"));
        self.click(app, name);
        self.click(app, name);
        self.run(app, vec![]);
    }

    /// Presses and releases `key`.
    fn key(&mut self, app: &mut VectorcraftApp, key: egui::Key) {
        self.key_with(app, key, egui::Modifiers::NONE);
    }

    /// Presses and releases `key` with `modifiers` held.
    fn key_with(&mut self, app: &mut VectorcraftApp, key: egui::Key, modifiers: egui::Modifiers) {
        for pressed in [true, false] {
            self.run(app, vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
        }
        self.run(app, vec![]);
    }

    /// The name the accessibility tree gives the control with the keyboard focus, after the frame that lays the dialogs
    /// out; `None` when the focused node has no name.
    fn focused(&mut self, app: &mut VectorcraftApp) -> Option<String> {
        self.run(app, vec![]);
        let update = self.run(app, vec![]).platform_output.accesskit_update?;
        update.nodes.iter().find(|(id, _)| *id == update.focus).and_then(|(_, n)| n.label().map(str::to_string))
    }

    /// Whether the keyboard focus is in a text field, after the frame that lays the dialogs out.
    fn in_text_field(&mut self, app: &mut VectorcraftApp) -> bool {
        self.run(app, vec![]);
        let update = self.run(app, vec![]).platform_output.accesskit_update.expect("an accessibility tree");
        update.nodes.iter().any(|(id, n)| *id == update.focus && n.role() == Role::TextInput)
    }

    /// Types `text` where the focus is.
    fn type_text(&mut self, app: &mut VectorcraftApp, text: &str) {
        self.run(app, vec![egui::Event::Text(text.into())]);
    }
}

/// The gear opens Format Settings on the format of the saved first row, whatever its spelling, and
/// edits there keep the saved rows and reach the file.
fn saved_tiff_alias_gear(alias: &str, asset_panel: bool) {
    let (mut app, log) = app(1, true);
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("object.convertDocumentColorMode", json!({"mode": "cmyk"})).unwrap();
    let asset = asset_panel.then(|| app.run("assets.add", json!({"name": "Badge"})).unwrap()["assets"][0].as_u64().unwrap());
    let rows = json!([{"format": alias, "scale": "2x", "suffix": "@2x", "antiAlias": "none"}]);
    app.run(
        "assets.settings.set",
        json!({
            "formats": rows.clone(),
            "settings": {
                "tiff": {"colorModel": "rgb", "byteOrder": "little", "lzw": false, "embedIcc": false, "antiAlias": "type"},
                "png": {"interlaced": true}
            }
        }),
    )
    .unwrap();
    let saved_before = app.session.active().unwrap().doc.export_settings.clone();
    let mut w = Window::default();
    match asset {
        // The Asset Export panel's gear opens the dialog on its Assets tab with the rows' Format Settings.
        Some(id) => {
            export_for_screens::open_assets(&mut app, Some(&[id]));
            set(&mut app, "__settings", json!(screen_formats::settings_format(rows.as_array().unwrap())));
        }
        None => {
            open(&mut app);
            w.press(&mut app, "Format Settings", Role::Button);
        }
    }
    assert_eq!(field(&app, "__settings"), "tiff", "gear for {alias}, asset panel={asset_panel}");
    assert_eq!(field(&app, "tab"), if asset_panel { "assets" } else { "artboards" });
    assert_eq!(field(&app, "formats"), rows, "opening the gear preserves the saved spelling and row options");
    assert_eq!(app.session.active().unwrap().doc.export_settings, saved_before, "opening settings does not save them");
    let mut expected = field(&app, "settings");
    assert_eq!(expected["tiff"]["colorModel"], "rgb", "saved RGB overrides the CMYK document default");
    assert_eq!(expected["tiff"]["lzw"], false);
    assert_eq!(expected["tiff"]["embedIcc"], false);
    assert_eq!(expected["tiff"]["antiAlias"], "type");
    assert_eq!(expected["png"]["interlaced"], true);
    expected["tiff"]["byteOrder"] = json!("big");
    set(&mut app, "settings", expected.clone());
    set(&mut app, "__settings", json!(""));
    assert_eq!(field(&app, "formats"), rows);
    try_confirm(&mut app).unwrap();
    assert_eq!(kind(&app), None, "{}", app.ui.status);
    {
        let log = log.borrow();
        let [(name, bytes)] = log.as_slice() else { panic!("expected one TIFF download for {alias}") };
        assert_eq!(name, if asset_panel { "Badge@2x.tif" } else { "Artboard-1@2x.tif" });
        let tags = big_tiff_tags(bytes); // The edited canonical settings reach the aliased row.
        assert!(tags.contains(&(259, 3, 1, 1)), "saved uncompressed option survives");
        assert!(tags.contains(&(262, 3, 1, 2)), "saved RGB survives");
        assert!(!tags.iter().any(|t| t.0 == 34675), "saved profile-off option survives");
    }
    let saved = app.run("document.exportSettings", json!({})).unwrap()["settings"].clone();
    assert_eq!(saved["formats"], rows, "export preserves the alias, scale, suffix and row override");
    assert_eq!(saved["settings"], expected, "canonical TIFF edits and other format settings persist");
    open(&mut app);
    assert_eq!(field(&app, "formats"), rows);
    assert_eq!(field(&app, "settings"), expected);
}

#[test]
fn tiff_saved_alias_gear_opens_and_edits_settings_in_screens() {
    for alias in ["tiff", "tif", "TIFF", ".tif"] {
        saved_tiff_alias_gear(alias, false);
    }
}

#[test]
fn tiff_saved_alias_gear_opens_and_edits_settings_in_asset_export() {
    for alias in ["tiff", "tif", "TIFF", ".tif"] {
        saved_tiff_alias_gear(alias, true);
    }
}

#[test]
fn tiff_dropdown_exports_scaled_artboards_with_options_and_reopens() {
    let (mut app, log) = app(2, true);
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#c03020"})).unwrap();
    let mut w = Window::default();
    w.names(&mut app);
    open(&mut app);
    set(&mut app, "formats", json!([{"format": "png", "scale": "2x", "suffix": "@2x"}]));
    set(&mut app, "prefix", json!("proof-"));
    set(&mut app, "subfolders", json!(false));
    // TIFF is chosen from the row's format list.
    w.press(&mut app, "Format", Role::ComboBox);
    w.press(&mut app, "TIFF", Role::ListBoxOption);
    assert_eq!(field(&app, "formats"), json!([{"format": "tiff", "scale": "2x", "suffix": "@2x"}]));
    // Only the first of two boards stays checked (a tile's check box is named for what it selects).
    w.press(&mut app, "Select 2  Artboard 2", Role::CheckBox);
    assert_eq!((field(&app, "boards"), field(&app, "range")), (json!([true, false]), json!("1")));
    set(&mut app, "__settings", json!("tiff"));
    let mut settings = field(&app, "settings");
    assert_eq!((settings["tiff"]["byteOrder"].clone(), settings["tiff"]["lzw"].clone()), (json!("little"), json!(true)));
    settings["tiff"]["byteOrder"] = json!("big");
    settings["tiff"]["lzw"] = json!(false);
    settings["tiff"]["embedIcc"] = json!(false);
    set(&mut app, "settings", settings.clone());
    set(&mut app, "__settings", json!(""));
    w.press(&mut app, "Download", Role::Button);
    assert_eq!(kind(&app), None, "{}", app.ui.status);
    {
        let log = log.borrow();
        let [(name, bytes)] = log.as_slice() else { panic!("expected one TIFF download") };
        assert_eq!(name, "proof-Artboard-1@2x.tif");
        let tags = big_tiff_tags(bytes);
        assert!(tags.contains(&(259, 3, 1, 1)), "uncompressed as selected");
        assert!(!tags.iter().any(|t| t.0 == 34675), "ICC profile disabled");
    }
    open(&mut app);
    assert_eq!(field(&app, "formats"), json!([{"format": "tiff", "scale": "2x", "suffix": "@2x"}]));
    assert_eq!((field(&app, "boards"), field(&app, "prefix")), (json!([true, false]), json!("proof-")));
    assert_eq!(field(&app, "settings")["tiff"], settings["tiff"]);
}

/// iOS and Android, and a saved preset made of the mobile rows, set the rows those platforms use, in
/// sub-folders by scale.
#[test]
fn a_mobile_button_or_preset_sets_the_rows() {
    let mobile = json!(fileio::screen_preset_rows("mobile").unwrap());
    let density = json!(fileio::screen_preset_rows("density").unwrap());
    for (how, preset, rows) in [("iOS", "mobile", &mobile), ("Android", "density", &density), ("Phones", "mobile", &mobile)] {
        let (mut app, _) = app(1, false);
        app.run("document.exportPresets.save", json!({"name": "Phones", "settings": {"preset": "mobile", "subfolders": true}})).unwrap();
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "subfolders", json!(false));
        set(&mut app, "subfolderBy", json!("format"));
        if how == "Phones" {
            set(&mut app, "exportPreset", json!("Phones"));
        } else {
            w.press(&mut app, how, Role::Button);
        }
        assert_eq!(&field(&app, "formats"), rows, "{how}");
        assert_eq!(
            (field(&app, "preset"), field(&app, "subfolders"), field(&app, "subfolderBy")),
            (json!(preset), json!(true), json!("scale")),
            "{how}"
        );
    }
}

/// Clear Selection unchecks every artboard, so nothing is exported until one is checked again.
#[test]
fn clear_selection_leaves_nothing_to_export() {
    let (mut app, _) = app(2, false);
    let mut w = Window::default();
    w.names(&mut app);
    open(&mut app);
    w.press(&mut app, "Clear Selection", Role::Button);
    assert_eq!((field(&app, "boards"), field(&app, "select")), (json!([false, false]), json!("range")));
    set(&mut app, "folder", json!(temp_folder("cleared").to_string_lossy()));
    stays_open(&mut app);
}

/// Create Sub-folders sorts the files into a folder per scale or per format; Export PDFs As ›
/// Single file writes the chosen artboards as one PDF named after the document.
#[test]
fn sub_folders_and_single_file_pdfs() {
    let (mut app, _) = app(3, false);
    let dir = temp_folder("subfolders");
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.to_string_lossy().to_string();
    let title = app.session.active().unwrap().doc.title.clone();
    let rows = json!([
        {"format": "png", "scale": "1x", "suffix": ""},
        {"format": "png", "scale": "2x", "suffix": "@2x"},
        {"format": "pdf", "scale": "1x", "suffix": ""}
    ]);
    let files = |app: &mut VectorcraftApp, extra: &[(&str, Value)]| -> Vec<String> {
        let _ = std::fs::remove_dir_all(&dir);
        open(app);
        let base = [("folder", json!(folder)), ("select", json!("range")), ("range", json!("1-2")), ("formats", rows.clone())];
        for (k, v) in base.into_iter().chain(extra.iter().cloned()) {
            set(app, k, v);
        }
        frame(app);
        try_confirm(app).unwrap();
        files_under(&dir)
    };
    let by_scale = files(&mut app, &[("subfolders", json!(true)), ("subfolderBy", json!("scale"))]);
    assert!(by_scale.contains(&"1x/Artboard-1.png".to_string()) && by_scale.contains(&"2x/Artboard-1@2x.png".to_string()), "{by_scale:?}");
    let by_format = files(&mut app, &[("subfolders", json!(true)), ("subfolderBy", json!("format")), ("pdfs", json!("single"))]);
    let pdf = format!("pdf/{title}.pdf");
    assert_eq!(by_format, [pdf.as_str(), "png/Artboard-1.png", "png/Artboard-1@2x.png", "png/Artboard-2.png", "png/Artboard-2@2x.png"]);
    let flat = files(&mut app, &[("subfolders", json!(false)), ("pdfs", json!("multiple"))]);
    assert_eq!(flat.len(), 6);
    assert!(flat.contains(&"Artboard-2.pdf".to_string()), "{flat:?}");
    // The status line counts the files Single file writes.
    open(&mut app);
    for (k, v) in [("select", json!("range")), ("range", json!("1-2")), ("formats", rows.clone()), ("pdfs", json!("single"))] {
        set(&mut app, k, v);
    }
    let names = Window::default().names(&mut app);
    assert!(names.iter().any(|n| n.contains("Selected: 2, Total number of files to export: 5")), "{names:?}");
    // A format preset sets the rows, their settings and the sub-folders, not a prefix it lacks.
    let mut f = values(&app);
    f.insert("prefix".into(), json!("x-"));
    screen_formats::apply_preset(&mut f, &preset(&mut app, "Logo Package")).unwrap();
    assert_eq!(f["formats"].as_array().unwrap().len(), 5);
    assert_eq!(
        (&f["subfolders"], &f["subfolderBy"], &f["exportPreset"], &f["prefix"]),
        (&json!(true), &json!("format"), &json!("Logo Package"), &json!("x-"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save Preset… updates the visible naming pattern and keeps the preset's script-only settings.
#[test]
fn saving_an_applied_preset_keeps_the_keys_the_dialog_does_not_show() {
    let (mut app, _) = app(2, false);
    app.run(
        "document.exportPresets.save",
        json!({
            "name": "Repeat",
            "settings": {"formats": [{"format": "png"}], "name": "<name>-###", "counterPer": "file", "antiAlias": "none", "prefix": "a-"}
        }),
    )
    .unwrap();
    open(&mut app);
    set(&mut app, "exportPreset", json!("Repeat"));
    assert_eq!(field(&app, "name"), "<name>-###");
    set(&mut app, "name", json!("<name>-####"));
    set(&mut app, "prefix", json!("b-"));
    set(&mut app, "subfolders", json!(true));
    set(&mut app, "subfolderBy", json!("format"));
    let mut f = values(&app);
    screen_formats::preset_pick(&mut app, &mut f, PresetPick::Save("Repeat".into()));
    let saved = app.session.prefs.screen_export_presets.iter().find(|p| p.name == "Repeat").unwrap_or_else(|| panic!("{}", app.ui.status));
    let s = &saved.settings;
    assert_eq!((s.get("counterPer"), s.get("antiAlias"), s.get("name")), (Some(&json!("file")), Some(&json!("none")), Some(&json!("<name>-####"))));
    assert_eq!((s.get("prefix"), s.get("folders")), (Some(&json!("b-")), Some(&json!("format"))));
    assert_eq!(f["exportPreset"], "Repeat");
}

/// Save Preset… on an applied preset saves the dialog's Include Bleed and Include Artboard Fill.
#[test]
fn saving_an_applied_preset_keeps_its_bleed_and_fill() {
    let (mut app, _) = app(2, false);
    let settings = json!({"formats": [{"format": "png"}], "includeBleed": true, "includeArtboardFill": false});
    app.run("document.exportPresets.save", json!({"name": "Bleed", "settings": settings})).unwrap();
    open(&mut app);
    set(&mut app, "exportPreset", json!("Bleed"));
    let mut f = values(&app);
    screen_formats::preset_pick(&mut app, &mut f, PresetPick::Save("Bleed".into()));
    let saved = app.session.prefs.screen_export_presets.iter().find(|p| p.name == "Bleed").unwrap_or_else(|| panic!("{}", app.ui.status));
    let s = &saved.settings;
    assert_eq!((s.get("includeBleed"), s.get("includeArtboardFill")), (Some(&json!(true)), Some(&json!(false))));
}

/// Remembered settings and a preset that hold keys the export no longer reads, in a row, in a
/// format's settings and inside an object option, and settings for a format it doesn't write, open
/// without them, so the dialog's export is not refused.
#[test]
fn saved_keys_no_longer_read_are_left_out_of_the_dialog_s_export() {
    let (mut app, _) = app(1, false);
    let stale = json!({
        "formats": [{"format": "png", "scale": "2x", "noSuchOption": 1}, {"format": "pdf", "marks": {"trim": true, "noSuchMark": 1}}],
        "settings": {"png": {"noSuchSetting": true}, "dxf": {}, "pdf": {"bleed": {"top": 1, "inner": 2}}}
    });
    let Value::Object(saved) = stale.clone() else { panic!("an object") };
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).export_settings = saved;
    let folder = temp_folder("stale");
    let check = |app: &VectorcraftApp, fields: &Map<String, Value>| {
        let p = export_for_screens::params(app, fields).unwrap().pictures.unwrap();
        app.session.check_params("document.exportForScreens", &p).unwrap_or_else(|e| panic!("{e}: {p}"));
        p
    };
    open(&mut app);
    set(&mut app, "folder", json!(folder.to_string_lossy()));
    let mut f = values(&app);
    let p = check(&app, &f);
    assert_eq!(p["formats"][0]["scale"], json!("2x"));
    assert_eq!(p["formats"][1]["marks"]["trim"], json!(true));
    screen_formats::apply_preset(&mut f, &json!({"name": "Old", "settings": stale})).unwrap();
    check(&app, &f);
    let _ = std::fs::remove_dir_all(&folder);
}

/// A preset that puts each item in its own folder (`item` or `itemFormat`, which the dialog has no
/// control for) keeps that folder mode when it is exported or saved again from the dialog, until
/// the sub-folder controls change (in the dialog or by `ui.dialog.set`).
#[test]
fn an_applied_preset_keeps_its_item_folders() {
    use craft::automation::{ControlRequest, Reply};
    for mode in ["item", "itemFormat"] {
        let (mut app, _) = app(2, false);
        app.run("document.exportPresets.save", json!({"name": "Items", "settings": {"formats": [{"format": "png"}], "folders": mode}})).unwrap();
        open(&mut app);
        let mut f = values(&app);
        screen_formats::apply_preset(&mut f, &preset(&mut app, "Items")).unwrap();
        f.insert("folder".into(), json!("out"));
        let p = export_for_screens::params(&app, &f).unwrap().pictures.unwrap();
        assert_eq!(p["folders"], json!(mode), "exported");
        screen_formats::preset_pick(&mut app, &mut f, PresetPick::Save("Items".into()));
        let saved = app.session.prefs.screen_export_presets.iter().find(|p| p.name == "Items").unwrap_or_else(|| panic!("{}", app.ui.status));
        assert_eq!(saved.settings.get("folders"), Some(&json!(mode)), "saved");

        // `ui.dialog.set` of the sub-folder controls, as a change in the dialog, ends the item folders:
        // the files go where the controls say, not into a folder per item.
        for (on, first) in [(false, "Artboard-1.png"), (true, "1x/Artboard-1.png")] {
            let dir = temp_folder(&format!("items-{mode}-{on}"));
            let _ = std::fs::remove_dir_all(&dir);
            open(&mut app);
            set(&mut app, "exportPreset", json!("Items"));
            set(&mut app, "folder", json!(dir.to_string_lossy()));
            let (req, _rx) = ControlRequest::new("ui.dialog.set", json!({"field": "subfolders", "value": on}));
            let Reply::Done(r) = crate::control::handle(&mut app, &crate::testing::ui_context(), &req) else { panic!("not done") };
            assert_eq!(r["ok"], true, "{r}");
            try_confirm(&mut app).unwrap();
            assert_eq!(files_under(&dir).first().map(String::as_str), Some(first), "subfolders {on}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// A preset whose `folders` is empty turns Create Sub-folders off whatever its `subfolders`, as
/// the export command puts every file in the folder itself; without `folders` it uses its
/// `subfolders`, and without either it keeps the dialog's sub-folders.
#[test]
fn a_preset_with_empty_folders_exports_into_the_folder() {
    let (mut app, _) = app(2, false);
    open(&mut app);
    let mut f = values(&app);
    let apply =
        |f: &mut Map<String, Value>, settings: Value| screen_formats::apply_preset(f, &json!({"name": "Empty", "settings": settings})).unwrap();
    for settings in [json!({"folders": ""}), json!({"folders": "", "subfolders": true})] {
        f.insert("subfolders".into(), json!(true));
        apply(&mut f, settings.clone());
        assert_eq!(f["subfolders"], json!(false), "{settings}");
    }
    apply(&mut f, json!({"subfolders": true}));
    assert_eq!(f["subfolders"], json!(true));
    f.insert("subfolderBy".into(), json!("format"));
    apply(&mut f, json!({}));
    assert_eq!((&f["subfolders"], &f["subfolderBy"]), (&json!(true), &json!("format")));
}

/// The Asset Export panel menu's Export Preset… writes a preset to a file and its Import Preset… adds
/// the presets of a file, which the open dialog then offers, as it does after opening the file (the
/// web's Import).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn export_preset_and_import_preset_go_through_files() {
    let dir = temp_folder("preset-files");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pack.vcexportpresets").to_string_lossy().to_string();
    let services = Services { write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let picker = crate::tests_picks::scripted(&mut app);
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    let ctx = app.ui_ctx.clone().expect("a window");
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("document.exportPresets.save", json!({"name": "Pack", "settings": {"formats": [{"format": "svg"}], "folders": "format"}})).unwrap();
    open(&mut app);
    let names = |app: &mut VectorcraftApp| -> Vec<String> {
        export_for_screens::export_presets(app).as_array().unwrap().iter().filter_map(|p| p["name"].as_str().map(str::to_string)).collect()
    };
    let exported = Rc::new(RefCell::new(None));
    let to = exported.clone();
    screen_formats::export_preset(&mut app, "Pack", move |_, r| *to.borrow_mut() = Some(r));
    // The save panel suggests the preset's name, not the document's.
    assert!(picker.requests().last().and_then(|p| p.file_name.as_deref()).is_some_and(|name| crate::io::has_dated_settings_filename(
        name,
        "Pack",
        "vcexportpresets"
    )));
    picker.answer_saved(&file, None);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(std::fs::metadata(&file).is_ok(), "{:?}", exported.borrow());
    app.run("document.exportPresets.delete", json!({"name": "Pack"})).unwrap();
    assert_eq!(names(&mut app), ["Logo Package", "Print-Ready PDF"]);
    let imported = Rc::new(RefCell::new(None));
    let to = imported.clone();
    screen_formats::import_presets(&mut app, move |_, r| *to.borrow_mut() = Some(r));
    picker.answer(&[&file]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(imported.borrow_mut().take(), Some(Ok(vec!["Pack".to_string()])));
    assert_eq!(app.ui.status, "Imported export presets: Pack");
    frame(&mut app);
    assert_eq!(names(&mut app), ["Logo Package", "Print-Ready PDF", "Pack"]);
    set(&mut app, "exportPreset", json!("Pack"));
    assert_eq!((field(&app, "formats")[0]["format"].clone(), field(&app, "subfolderBy")), (json!("svg"), json!("format")));
    // The file opened again: a second copy, numbered, which the open dialog offers.
    let bytes = std::fs::read(&file).unwrap();
    crate::io::open_bytes(&mut app, &file, &bytes, Some(file.clone())).unwrap();
    frame(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND));
    assert_eq!(names(&mut app), ["Logo Package", "Print-Ready PDF", "Pack", "Pack 2"]);
    set(&mut app, "exportPreset", json!("Pack 2"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Export Preset… suggests the preset's name as a file name, as Export Library… does a library's.
#[test]
fn an_exported_preset_file_is_named_after_the_preset() {
    let name = screen_formats::preset_file_name;
    for (original, stem) in
        [("Logo Package 2", "Logo Package 2"), ("Print-Ready PDF", "Print-Ready PDF"), ("Web/App: v1.2", "Web-App- v1-2"), ("CON", "CON-")]
    {
        let file = name(original);
        assert!(crate::io::has_dated_settings_filename(&file, stem, "vcexportpresets"), "{file}");
    }
}

/// `ui.dialog.set` of `exportPreset` applies the preset it names, as a pick in the ☰ menu does, so
/// the dialog holds the settings of the preset it names; a name that is no preset's is an error and
/// leaves the dialog as it was.
#[test]
fn setting_the_export_preset_field_applies_the_preset() {
    use craft::automation::{ControlRequest, Reply};
    let (mut app, _) = app(1, false);
    let ctx = crate::testing::ui_context();
    open(&mut app);
    let set_preset = |app: &mut VectorcraftApp, name: &str| {
        let (req, _rx) = ControlRequest::new("ui.dialog.set", json!({"field": "exportPreset", "value": name}));
        let Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("not done") };
        r
    };
    let r = set_preset(&mut app, "Logo Package");
    assert_eq!(r["ok"], true, "{r}");
    let rows: Vec<Value> = field(&app, "formats").as_array().unwrap().iter().map(|r| r["format"].clone()).collect();
    assert_eq!(rows, [json!("svg"), json!("png"), json!("png"), json!("pdf"), json!("pdf")]);
    assert_eq!(field(&app, "subfolderBy"), json!("format"));
    assert_eq!(r["result"]["fields"]["subfolderBy"], "format", "{r}");
    let r = set_preset(&mut app, "Never saved");
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(field(&app, "exportPreset"), "Logo Package");
    assert_eq!(field(&app, "subfolderBy"), "format");
    // A request that fails on a later field changes none of its fields.
    let fields = json!({"fields": [{"field": "subfolderBy", "value": "scale"}, {"field": "exportPreset", "value": "Never saved"}]});
    let (req, _rx) = ControlRequest::new("ui.dialog.set", fields);
    let Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("not done") };
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!((field(&app, "exportPreset"), field(&app, "subfolderBy")), (json!("Logo Package"), json!("format")));
    // In one request the fields apply in order: a field after the preset goes over it.
    let fields = json!({"fields": [{"field": "exportPreset", "value": "Logo Package"}, {"field": "subfolderBy", "value": "scale"}]});
    let (req, _rx) = ControlRequest::new("ui.dialog.set", fields);
    let Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("not done") };
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!((field(&app, "exportPreset"), field(&app, "subfolderBy")), (json!("Logo Package"), json!("scale")));
}

/// A refused batch keeps the choice of folder per item, which the older field for it would replace.
#[test]
fn a_refused_batch_keeps_a_folder_per_item() {
    let (mut app, _) = app(1, false);
    open(&mut app);
    set(&mut app, "folders", json!("item"));
    let prefix = field(&app, "prefix");
    let batch = [("prefix", json!("x")), ("exportPreset", json!("Never saved"))];
    super::batch::refused_in::<super::export_for_screens::ExportForScreensDialog>(&app, &batch);
    assert_eq!((field(&app, "folders"), field(&app, "prefix")), (json!("item"), prefix));
}

/// The Asset Export panel menu's Import Preset… and Export Preset… show their file dialogs off the UI
/// thread (as sheets on macOS) and read or write the file when the dialog answers.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn preset_files_ask_off_the_ui_thread() {
    use crate::panels::asset_export;
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let picker = crate::tests_picks::scripted_sheets(&mut app, true);
    let ctx = app.ui_ctx.clone().expect("a window");
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("document.exportPresets.save", json!({"name": "Pack", "settings": {"formats": [{"format": "svg"}]}})).unwrap();
    let dir = temp_folder("preset-sheets");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pack.vcexportpresets");
    std::fs::write(&file, app.run("document.exportPresets.export", json!({"names": ["Pack"]})).unwrap()["data"].as_str().unwrap()).unwrap();
    let file = file.to_string_lossy().to_string();
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    let names = |app: &VectorcraftApp| app.session.prefs.screen_export_presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    let doc = app.session.active().unwrap().uid;
    asset_export::preset(&mut app, doc, PresetPick::Export("Pack".into()));
    let asked = picker.requests();
    assert!(
        matches!(asked.as_slice(), [p] if p.kind == PickKind::Save && p.file_name.as_deref().is_some_and(|name| crate::io::has_dated_settings_filename(name, "Pack", "vcexportpresets"))),
        "{asked:?}"
    );
    assert!(picker.written().is_empty() && app.ui.status.is_empty(), "{}", app.ui.status);
    picker.answer_saved("/presets/pack.vcexportpresets", None);
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(picker.written(), ["/presets/pack.vcexportpresets"], "{}", app.ui.status);
    asset_export::preset(&mut app, doc, PresetPick::Import);
    assert!(picker.requests().last().is_some_and(|p| p.kind == PickKind::Open), "{:?}", picker.requests());
    assert_eq!(names(&app), ["Pack"]);
    picker.answer(&[&file]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(names(&app), ["Pack", "Pack 2"], "{}", app.ui.status);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Starts renaming the artboard whose tile is named `tile` (F2 on it) and types `text`.
fn type_artboard_name(w: &mut Window, app: &mut VectorcraftApp, tile: &str, text: &str) {
    w.press(app, tile, Role::ListItem);
    w.key(app, egui::Key::F2);
    w.type_text(app, text);
}

/// A name committed in an artboard tile renames the artboard (`artboard.rename`, undoable) and the
/// dialog stays open on the same checks; Escape cancels only the name.
#[test]
fn renaming_an_artboard_in_export_for_screens_renames_it() {
    for view in ["grid", "list"] {
        let (mut app, log) = app(2, true);
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        let old = app.session.active().unwrap().doc.artboards[0].name.clone();
        type_artboard_name(&mut w, &mut app, &format!("1  {old}"), "Renamed");
        let before = field(&app, "boards");
        w.key(&mut app, egui::Key::Enter);
        assert_eq!(app.session.active().unwrap().doc.artboards[0].name, "Renamed", "{view}");
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND), "{view}");
        assert_eq!(field(&app, "boards"), before, "{view}: renaming must not change the checked artboards");
        assert!(log.borrow().is_empty(), "{view}: renaming must not export");
        type_artboard_name(&mut w, &mut app, "1  Renamed", "Discard");
        w.key(&mut app, egui::Key::Escape);
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND), "{view}");
        assert_eq!(app.session.active().unwrap().doc.artboards[0].name, "Renamed", "{view}");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc.artboards[0].name, old, "{view}");
    }
}

/// File > Export Selection opens the Assets tab on the asset it made, scrolled to it: a name committed in that asset's
/// tile or row renames the asset (`assets.rename`, undoable), and the dialog stays open on the same checks.
#[test]
fn renaming_an_asset_after_export_selection_renames_it() {
    for view in ["grid", "list"] {
        let (mut app, log) = app(2, true);
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("file.exportSelection", json!({})).unwrap();
        let asset = |app: &VectorcraftApp| app.session.active().unwrap().doc.assets.last().map(|a| a.name.clone()).unwrap();
        let old = asset(&app);
        let mut w = Window::default();
        w.names(&mut app);
        set(&mut app, "view", json!(view));
        w.names(&mut app);
        let before = field(&app, "assets");
        w.press(&mut app, &old, Role::ListItem);
        w.key(&mut app, egui::Key::F2);
        w.type_text(&mut app, "Logo");
        w.key(&mut app, egui::Key::Enter);
        assert_eq!(asset(&app), "Logo", "{view}: the typed name renames the asset");
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND), "{view}");
        assert_eq!(field(&app, "assets"), before, "{view}: renaming must not change the checked assets");
        assert!(log.borrow().is_empty(), "{view}: renaming must not export");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(asset(&app), old, "{view}: Undo restores the name");
    }
}

/// A double click on an artboard's name opens it for typing in the grid and in the list: Enter renames the artboard
/// (undoable), Escape cancels only the name, and neither changes the checked artboards, exports or closes the dialog.
#[test]
fn double_clicking_an_artboard_name_in_export_for_screens_renames_it() {
    for view in ["grid", "list"] {
        let (mut app, log) = app(2, true);
        let name = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards[0].name.clone();
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        let (old, before) = (name(&app), field(&app, "boards"));
        w.double_click_name(&mut app, &format!("1  {old}"));
        w.type_text(&mut app, "Cover");
        w.key(&mut app, egui::Key::Enter);
        assert_eq!(name(&app), "Cover", "{view}: the typed name renames the artboard");
        w.double_click_name(&mut app, "1  Cover");
        assert!(w.in_text_field(&mut app), "{view}: the second double click opens the name for typing");
        w.type_text(&mut app, "Discard");
        w.key(&mut app, egui::Key::Escape);
        assert_eq!(name(&app), "Cover", "{view}: Escape keeps the name");
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND), "{view}: the dialog stays open");
        assert_eq!(field(&app, "boards"), before, "{view}: the checked artboards stay");
        assert!(log.borrow().is_empty(), "{view}: renaming must not export");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(name(&app), old, "{view}: Undo restores the name");
    }
}

/// A double click on an asset's name on the Assets tab opens it for typing in the grid and in the list: Enter renames
/// the asset (undoable), Escape cancels only the name, and neither changes the checked assets, exports or closes the
/// dialog.
#[test]
fn double_clicking_an_asset_name_in_export_for_screens_renames_it() {
    for view in ["grid", "list"] {
        let (mut app, log) = app(1, true);
        let badge = app.run("assets.add", json!({"name": "Badge"})).unwrap()["assets"][0].as_u64().unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        app.run("assets.add", json!({"name": "Banner"})).unwrap();
        let names = |app: &VectorcraftApp| app.session.active().unwrap().doc.assets.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        set(&mut app, "tab", json!("assets"));
        set(&mut app, "assets", json!([badge]));
        let before = field(&app, "assets");
        // Badge is checked and Banner is not.
        for (old, new, all) in [("Badge", "Logo", ["Logo", "Banner"]), ("Banner", "Header", ["Logo", "Header"])] {
            w.double_click_name(&mut app, old);
            w.type_text(&mut app, new);
            w.key(&mut app, egui::Key::Enter);
            assert_eq!(names(&app), all, "{view}: the typed name renames the asset");
        }
        w.double_click_name(&mut app, "Logo");
        assert!(w.in_text_field(&mut app), "{view}: the last double click opens the name for typing");
        w.type_text(&mut app, "Discard");
        w.key(&mut app, egui::Key::Escape);
        assert_eq!(names(&app), ["Logo", "Header"], "{view}: Escape keeps the name");
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND), "{view}: the dialog stays open");
        assert_eq!(field(&app, "assets"), before, "{view}: the checked assets stay");
        assert!(log.borrow().is_empty(), "{view}: renaming must not export");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(names(&app), ["Logo", "Banner"], "{view}: Undo restores the name");
    }
}

/// A rename begun before File Revert cannot rename an artboard restored from the saved file.
#[test]
fn an_artboard_name_cannot_reach_the_contents_loaded_by_file_revert() {
    for view in ["grid", "list"] {
        let dir = vectorcraft_testkit::TempDir::new("screens-rename-revert");
        let path = dir.join("saved.vectorcraft").to_string_lossy().into_owned();
        let (mut app, log) = app(2, true);
        app.session.execute("document.save", &json!({"path": path})).unwrap();
        app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
        let reverts = app.session.active().unwrap().reverts;
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        type_artboard_name(&mut w, &mut app, "2  Artboard 2", "Retired Name");
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        assert!(app.session.active().unwrap().reverts > reverts);
        w.key(&mut app, egui::Key::Enter);
        assert_eq!(app.session.active().unwrap().doc.artboards[1].name, "Artboard 2");
        assert!(app.session.active().unwrap().history.undo.is_empty());
        assert!(log.borrow().is_empty(), "the stale name does not export either");
    }
}

/// A name typed while another document becomes active (a command from the control channel or MCP)
/// renames no artboard of the active document.
#[test]
fn an_artboard_name_stays_with_its_document() {
    let (mut app, log) = app(2, true);
    app.run("file.new", json!({"width": 60, "height": 40, "artboards": 2})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    let mut w = Window::default();
    w.names(&mut app);
    open(&mut app);
    let names = |app: &VectorcraftApp, i: usize| app.session.documents()[i].doc.artboards.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
    type_artboard_name(&mut w, &mut app, "2  Artboard 2", "Elsewhere");
    app.run("document.activate", json!({"index": 1})).unwrap();
    w.key(&mut app, egui::Key::Enter);
    assert_eq!(names(&app, 0), ["Artboard 1", "Artboard 2"]);
    assert_eq!(names(&app, 1), ["Artboard 1", "Artboard 2"]);
    assert!(log.borrow().is_empty(), "renaming must not export");
}

/// A rename begun on the Artboards tab stays on that tab: after the Assets tab opens (a field set from the control
/// channel or MCP), Enter renames no asset, even one whose id is the artboard's, and with an asset checked it neither
/// downloads it nor closes the dialog. The same holds after Shift+Enter commits the name.
#[test]
fn an_artboard_rename_does_not_carry_over_to_the_assets_tab() {
    for (view, shift) in [("grid", false), ("list", false), ("grid", true), ("list", true)] {
        let (mut app, log) = app(12, true);
        let id = app.run("assets.add", json!({"name": "Badge"})).unwrap()["assets"][0].as_u64().unwrap();
        let doc = &app.session.active().unwrap().doc;
        let at = doc.artboards.iter().position(|a| u64::from(a.id) == id).expect("an artboard whose id is the asset's");
        let board = doc.artboards[at].name.clone();
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        type_artboard_name(&mut w, &mut app, &format!("{}  {board}", at + 1), "Carried");
        if shift {
            w.key_with(&mut app, egui::Key::Enter, egui::Modifiers::SHIFT);
        }
        set(&mut app, "tab", json!("assets"));
        set(&mut app, "assets", json!([id]));
        w.names(&mut app);
        w.key(&mut app, egui::Key::Enter);
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(doc.assets.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Badge"], "{view}: the artboard's name renames no asset");
        assert_eq!(doc.artboards[at].name, if shift { "Carried" } else { board.as_str() }, "{view}, Shift+Enter {shift}");
        assert!(log.borrow().is_empty(), "{view}, Shift+Enter {shift}: Enter after the tab switch downloads nothing");
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND), "{view}, Shift+Enter {shift}: the dialog stays open");
    }
}

/// A tab set from the fields after a rename was canceled leaves the keyboard focus where it is (here the Prefix field).
#[test]
fn a_tab_switch_after_a_canceled_rename_keeps_the_focus() {
    for view in ["grid", "list"] {
        let (mut app, _) = app(2, true);
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        type_artboard_name(&mut w, &mut app, "1  Artboard 1", "Dropped");
        w.key(&mut app, egui::Key::Escape);
        w.press(&mut app, "Prefix:", Role::TextInput);
        assert_eq!(w.focused(&mut app).as_deref(), Some("Prefix:"), "{view}");
        set(&mut app, "tab", json!("assets"));
        assert_eq!(w.focused(&mut app).as_deref(), Some("Prefix:"), "{view}: the tab switch leaves the focus in the Prefix field");
        assert_eq!(app.session.active().unwrap().doc.artboards[0].name, "Artboard 1", "{view}");
    }
}

/// A tab set from the fields in the frame where Tab moves the keyboard focus from an artboard tile to the next control
/// leaves the focus on that control.
#[test]
fn a_tab_switch_as_the_focus_leaves_the_items_keeps_the_focus() {
    for view in ["grid", "list"] {
        let mut seen = Vec::new();
        for switch in [false, true] {
            let (mut app, _) = app(2, true);
            let mut w = Window::default();
            w.names(&mut app);
            open(&mut app);
            set(&mut app, "view", json!(view));
            w.press(&mut app, "1  Artboard 1", Role::ListItem);
            if switch {
                set(&mut app, "tab", json!("assets"));
            }
            let tab =
                |pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
            w.run(&mut app, vec![tab(true), tab(false)]);
            seen.push(w.focused(&mut app));
        }
        assert!(seen[0].as_deref().is_some_and(|name| !name.starts_with("1  ")), "{view}: Tab leaves the items: {seen:?}");
        assert_eq!(seen[1], seen[0], "{view}: the tab switch leaves the focus where Tab put it");
    }
}

/// A tab set from the fields immediately after an item click moves the live keyboard focus to the tab strip.
#[test]
fn a_tab_switch_immediately_after_an_item_click_focuses_the_strip() {
    for view in ["grid", "list"] {
        let (mut app, _) = app(2, true);
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        let at = w.at(&mut app, "1  Artboard 1", Role::ListItem);
        let button =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        w.run(&mut app, vec![egui::Event::PointerMoved(at), button(true), button(false)]);
        set(&mut app, "tab", json!("assets"));
        assert_eq!(w.focused(&mut app).as_deref(), Some("Assets"), "{view}");
    }
}

/// A tab switch after scrolling an active artboard rename out of view leaves Enter on the tab strip.
#[test]
fn a_tab_switch_after_scrolling_a_rename_out_of_view_focuses_the_strip() {
    for view in ["grid", "list"] {
        let (mut app, log) = app(12, true);
        let id = app.run("assets.add", json!({"name": "Badge"})).unwrap()["assets"][0].as_u64().unwrap();
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        type_artboard_name(&mut w, &mut app, "1  Artboard 1", "Carried");
        let out = w.run(&mut app, vec![]);
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let bounds = nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Export for Screens") && matches!(n.role(), Role::ListBox | Role::List))
            .and_then(|(_, n)| n.bounds())
            .expect("the items view has bounds");
        let pane = egui::Rect::from_min_max(egui::pos2(bounds.x0 as f32, bounds.y0 as f32), egui::pos2(bounds.x1 as f32, bounds.y1 as f32));
        let ctx = app.ui_ctx.clone().unwrap();
        let editor = ctx.memory(|m| m.focused()).expect("the rename editor has focus");
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        };
        for _ in 0..10 {
            w.run(&mut app, vec![egui::Event::PointerMoved(pane.center()), wheel.clone()]);
        }
        w.run(&mut app, vec![]);
        let editor_rect = ctx.read_response(editor).expect("the scrolled rename editor is still drawn").rect;
        assert!(!pane.contains(editor_rect.center()), "{view}: the editor at {editor_rect:?} is outside {pane:?}");
        assert_eq!(ctx.memory(|m| m.focused()), Some(editor), "{view}: scrolling keeps the editor focused");
        set(&mut app, "tab", json!("assets"));
        set(&mut app, "assets", json!([id]));
        assert_eq!(w.focused(&mut app).as_deref(), Some("Assets"), "{view}");
        w.key(&mut app, egui::Key::Enter);
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(doc.assets.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Badge"], "{view}: the artboard's name renames no asset");
        assert_eq!(doc.artboards[0].name, "Artboard 1", "{view}");
        assert!(log.borrow().is_empty(), "{view}: Enter after the tab switch downloads nothing");
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND), "{view}: the dialog stays open");
    }
}

/// In a window of the default size and in one of the app's least size, every control of the dialog stays between its
/// sides, the format rows stay in the right column, and in the default window the Formats heading's buttons end at
/// the column's right edge.
#[test]
fn the_format_rows_fit_the_right_column_at_the_default_and_least_window_sizes() {
    let rows = json!([
        {"scale": "1x", "suffix": "", "format": "png"},
        {"scale": "2x", "suffix": "@2x-long-suffix", "format": "jpg", "quality": 100},
        {"scale": "100w", "format": "pdf"},
    ]);
    // The default window, then the least size the desktop app's window takes.
    for (size, default) in [(egui::vec2(1280.0, 900.0), true), (egui::vec2(800.0, 500.0), false)] {
        let (mut app, _) = app(2, false);
        let mut w = Window::sized(size);
        w.run(&mut app, vec![]);
        open(&mut app);
        set(&mut app, "formats", rows.clone());
        w.run(&mut app, vec![]);
        let out = w.run(&mut app, vec![]);
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let rect = |n: &egui::accesskit::Node| {
            n.bounds().map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
        };
        let find = |label: &str, role: Role| {
            nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label) && n.role() == role)
                .and_then(|(_, n)| rect(n))
                .unwrap_or_else(|| panic!("no {role:?} {label:?}"))
        };
        let Some((dialog_id, dialog)) = nodes.iter().find(|(_, n)| n.role() == Role::Dialog) else { panic!("no dialog at {size:?}") };
        let dialog = rect(dialog).expect("the dialog's bounds");
        // The Export to: section spans the right column.
        let column = find("Export to:", Role::Group);
        let by_id: std::collections::HashMap<_, _> = nodes.iter().map(|(id, n)| (*id, n)).collect();
        let mut under = vec![*dialog_id];
        while let Some(id) = under.pop() {
            let Some(n) = by_id.get(&id) else { continue };
            under.extend(n.children().iter().copied());
            if let Some(r) = rect(n) {
                assert!(
                    r.left() >= dialog.left() - 0.5 && r.right() <= dialog.right() + 0.5,
                    "{:?} {:?} at {r:?} is outside the dialog at {dialog:?} in a {size:?} window",
                    n.role(),
                    n.label()
                );
            }
        }
        // Each control with how many of it the three rows show.
        let format_rows = [
            ("Formats:", Role::Label, 1),
            ("iOS", Role::Button, 1),
            ("Android", Role::Button, 1),
            ("Format Presets", Role::Button, 1),
            ("Format Settings", Role::Button, 1),
            ("Scale", Role::ComboBox, 3),
            ("Suffix", Role::TextInput, 3),
            ("Format", Role::ComboBox, 3),
            ("Remove", Role::Button, 3),
            ("+ Add Scale", Role::Button, 1),
        ];
        for (label, role, count) in format_rows {
            let shown: Vec<_> = nodes.iter().filter(|(_, n)| n.label() == Some(label) && n.role() == role).collect();
            assert_eq!(shown.len(), count, "{role:?} {label:?} in a {size:?} window");
            for (_, n) in shown {
                let r = rect(n).expect("bounds");
                assert!(
                    r.left() >= column.left() - 0.5 && r.right() <= column.right() + 0.5,
                    "{label} at {r:?} is outside the column at {column:?} in a {size:?} window"
                );
            }
        }
        if default {
            let gear = find("Format Settings", Role::Button);
            assert!((gear.right() - column.right()).abs() <= 0.5, "the gear at {gear:?} ends at the column's edge {column:?}");
        }
    }
}

/// Check painted triangles, since intersecting a hollow frame's bounds with its clip can leave no paint.
fn frame_paint_is_visible(r: &egui::epaint::RectShape, clip: egui::Rect, pane: egui::Rect) -> bool {
    let visible = clip.intersect(pane);
    let mut mesh = egui::Mesh::default();
    let options = egui::epaint::TessellationOptions { feathering: false, ..Default::default() };
    let mut tessellator = egui::epaint::Tessellator::new(1.0, options, [1, 1], Vec::new());
    tessellator.tessellate_shape(egui::Shape::Rect(r.clone()), &mut mesh);
    mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
        let points = tri.map(|i| mesh.vertices[i as usize].pos);
        let bounds = egui::Rect::from_points(&points).intersect(visible);
        if !bounds.is_positive() {
            return false;
        }
        let corners = [bounds.left_top(), bounds.right_top(), bounds.right_bottom(), bounds.left_bottom()];
        // Separating axes of the rectangle were checked above; now check each triangle edge.
        (0..3).all(|i| {
            let a = points[i];
            let edge = points[(i + 1) % 3] - a;
            let cross = |p: egui::Pos2| edge.x * (p.y - a.y) - edge.y * (p.x - a.x);
            let inside = cross(points[(i + 2) % 3]);
            corners.iter().any(|p| cross(*p) * inside >= 0.0)
        })
    })
}

#[test]
fn a_clipped_frame_needs_visible_paint() {
    let pane = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(100.0, 80.0));
    for kind in [egui::StrokeKind::Inside, egui::StrokeKind::Middle, egui::StrokeKind::Outside] {
        let frame = |rect, fill, stroke| egui::epaint::RectShape::new(rect, 0.0, fill, stroke, kind);
        let outline = frame(pane.expand(10.0), egui::Color32::TRANSPARENT, egui::Stroke::new(1.0, egui::Color32::BLACK));
        assert!(!frame_paint_is_visible(&outline, pane, pane), "all edges are clipped: {kind:?}");
        let outline = frame(pane.shrink(2.0), egui::Color32::TRANSPARENT, egui::Stroke::new(1.0, egui::Color32::BLACK));
        assert!(frame_paint_is_visible(&outline, pane, pane), "an outline inside the clip: {kind:?}");
        let filled = frame(pane.expand(10.0), egui::Color32::WHITE, egui::Stroke::NONE);
        assert!(frame_paint_is_visible(&filled, pane, pane), "a clipped fill remains visible");
        let empty = frame(pane, egui::Color32::TRANSPARENT, egui::Stroke::NONE);
        assert!(!frame_paint_is_visible(&empty, pane, pane), "no paint");
        assert!(!frame_paint_is_visible(&filled, pane.translate(egui::vec2(200.0, 0.0)), pane), "disjoint clip");
    }
    let rounded = egui::epaint::RectShape::new(pane, 20.0, egui::Color32::WHITE, egui::Stroke::NONE, egui::StrokeKind::Inside);
    let corner = egui::Rect::from_min_size(pane.min, egui::vec2(2.0, 2.0));
    assert!(!frame_paint_is_visible(&rounded, corner, pane), "bounds at a rounded corner do not prove visible fill");
}

/// The items pane, in the grid and in the list, with one artboard and with many: the artboards sit in a sunken frame
/// at least one and a half tiles or five rows tall, the view buttons and the prefix sit under the frame, and the checked
/// artboards are the selected ones.
#[test]
fn the_artboards_sit_in_a_framed_view_as_tall_as_the_pane_and_the_checked_ones_are_selected() {
    for (boards, view) in [(1, "grid"), (1, "list"), (12, "grid"), (12, "list")] {
        let (mut app, _) = app(boards, false);
        let mut w = Window::default();
        w.run(&mut app, vec![]);
        open(&mut app);
        set(&mut app, "view", json!(view));
        let shown = |w: &mut Window, app: &mut VectorcraftApp| {
            w.run(app, vec![]);
            let out = w.run(app, vec![]);
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            (out.shapes, nodes)
        };
        let rect = |n: &egui::accesskit::Node| {
            n.bounds().map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
        };
        let (shapes, nodes) = shown(&mut w, &mut app);
        let find = |label: &str, role: Role| {
            nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label) && n.role() == role)
                .and_then(|(_, n)| rect(n))
                .unwrap_or_else(|| panic!("{view}: no {role:?} {label:?}"))
        };
        let pane = nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Export for Screens") && matches!(n.role(), Role::ListBox | Role::List))
            .and_then(|(_, n)| rect(n))
            .unwrap_or_else(|| panic!("{boards} {view}: no items view"));
        let clear = find("Clear Selection", Role::Button);
        let tile = find("1  Artboard 1", Role::ListItem);
        // The frame: a filled or outlined rectangle that holds the items view, where it shows inside its clip. With many
        // artboards the dialog's body scrolls, and the items view's bounds end where the body's viewport cuts it.
        fn rects(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<(egui::epaint::RectShape, egui::Rect)>) {
            match shape {
                egui::Shape::Rect(r) => out.push((r.clone(), clip)),
                egui::Shape::Vec(v) => v.iter().for_each(|s| rects(s, clip, out)),
                _ => {}
            }
        }
        let mut painted = Vec::new();
        shapes.iter().for_each(|c| rects(&c.shape, c.clip_rect, &mut painted));
        let near: Vec<_> = painted
            .iter()
            .filter(|(r, clip)| {
                let shown = r.rect.intersect(*clip);
                shown.expand(4.0).contains_rect(pane) && pane.expand(4.0).contains_rect(shown)
            })
            .collect();
        let framed = near.iter().any(|(r, clip)| frame_paint_is_visible(r, *clip, pane));
        assert!(framed, "{boards} {view}: the items view at {pane:?} has a frame: {near:?}");
        assert!(clear.top() >= pane.bottom(), "{boards} {view}: Clear Selection {clear:?} is under the items {pane:?}");
        // One and a half tiles tall in the grid, five rows in the list, whatever the count of artboards.
        let least = if view == "grid" { 1.5 } else { 5.0 } * tile.height();
        assert!(pane.height() >= least, "{boards} {view}: the items view {pane:?} is at least {least} tall (an item is {tile:?})");
        let selected = |nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)]| {
            nodes.iter().find(|(_, n)| n.label() == Some("1  Artboard 1") && n.role() == Role::ListItem).and_then(|(_, n)| n.is_selected())
        };
        assert_eq!(selected(&nodes), Some(true), "{boards} {view}: the checked artboard is selected");
        let mut off = vec![true; boards];
        off[0] = false;
        set(&mut app, "boards", json!(off));
        let (_, nodes) = shown(&mut w, &mut app);
        assert_ne!(selected(&nodes), Some(true), "{boards} {view}: an artboard that is not checked is not selected");
    }
}

/// With two artboards checked, the arrow keys move to a checked one and, a frame later, Space unchecks only that one,
/// in the grid and in the list.
#[test]
fn space_on_a_checked_artboard_flips_only_its_own_check() {
    for (view, back) in [("grid", egui::Key::ArrowLeft), ("list", egui::Key::ArrowUp)] {
        let (mut app, _) = app(3, false);
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "view", json!(view));
        set(&mut app, "boards", json!([true, true, false]));
        w.press(&mut app, "3  Artboard 3", Role::ListItem);
        assert_eq!(field(&app, "boards"), json!([true, true, false]), "{view}: a click on the third artboard leaves the checks");
        w.key(&mut app, back);
        w.run(&mut app, vec![]);
        w.key(&mut app, egui::Key::Space);
        assert_eq!(field(&app, "boards"), json!([true, false, false]), "{view}: Space unchecks only the second artboard");
    }
}

/// A successful background export with no intervening commands is journaled once.
#[test]
fn a_completed_background_export_is_journaled_once() {
    let gate = Gate::default();
    gate.open();
    let (mut app, _, _) = app_with_worker(1, &gate);
    let dir = vectorcraft_testkit::TempDir::new("completed-export-journal");
    let before = app.session.journal.len();
    app.run("file.exportForScreens", json!({"folder": dir.to_string_lossy(), "formats": [{"format": "svg"}]})).unwrap();
    background::wait_all(&mut app);
    assert_eq!(app.session.journal.since(before).iter().filter(|(id, _)| id == "document.exportForScreens").count(), 1);
}

/// A queued cancellation or write error leaves the last successful settings alone.
#[test]
fn queued_exports_remember_settings_only_after_success() {
    for outcome in ["cancel", "accept", "fail"] {
        let gate = Gate::default();
        let (mut app, _) = app(1, false);
        let dir = vectorcraft_testkit::TempDir::new("queued-export-settings");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let g = gate.clone();
        app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
            g.wait();
            std::fs::write(p, b).map_err(|e| e.to_string())
        }));
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        exclusive_writer(&mut app);
        let mut p = json!({"folder": folder, "formats": [{"format": "svg"}], "openLocation": false});
        app.run("file.exportForScreens", p.clone()).unwrap();
        p["openLocation"] = json!(true);
        app.run("file.exportForScreens", p).unwrap();
        assert!(app.session.active().unwrap().doc.export_settings.is_empty());
        gate.open();
        background::wait_all(&mut app);
        assert!(super::confirm::open_replace_files(&app).is_some());
        assert_eq!(app.session.active().unwrap().doc.export_settings["openLocation"], false);
        if outcome == "fail" {
            let path = dir.join("Artboard-1.svg");
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
        }
        crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
        background::wait_all(&mut app);
        assert_eq!(app.session.active().unwrap().doc.export_settings["openLocation"], outcome == "accept");
    }
}

/// Relative replacement names from a write-only preset still grant the exact file on approval.
#[test]
fn a_write_only_presets_replacement_can_be_confirmed() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    for worker in [false, true] {
        let (mut app, _) = app(1, false);
        let dir = vectorcraft_testkit::TempDir::new("preset-replace-scope");
        let (read, write) = (dir.join("read"), dir.join("write"));
        std::fs::create_dir(&read).unwrap();
        std::fs::create_dir(&write).unwrap();
        let folder = write.to_string_lossy().replace('\\', "/");
        let file = write.join("Artboard-1.svg");
        std::fs::write(&file, b"old picture").unwrap();
        app.run("document.exportPresets.save", json!({"name": "Kept", "settings": {"folder": folder, "formats": [{"format": "svg"}]}})).unwrap();
        background_export(&mut app, worker);
        app.services.write_shared = Some(Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        exclusive_writer(&mut app);
        let roots = AutomationRoots::new(&[read.as_path()], &[write.as_path()]).unwrap();
        confine(roots.as_ref(), || app.run("file.exportForScreens", json!({"exportPreset": "Kept"}))).unwrap();
        background::wait_all(&mut app);
        assert_eq!(std::fs::read(&file).unwrap(), b"old picture");
        let asked = super::confirm::open_replace_files(&app).expect("the file needs confirmation");
        assert!(asked.iter().map(std::path::Path::new).eq([file.as_path()]));
        crate::tests::picks::answer_replace(&mut app, true);
        background::wait_all(&mut app);
        assert!(std::fs::read_to_string(&file).unwrap().contains("<svg"), "{}", app.ui.status);
        assert!(super::confirm::open_replace_files(&app).is_none());
    }
}

/// A file appearing at commit is preserved, and approval resumes the encoded snapshot.
#[test]
fn background_exports_preserve_files_created_at_commit() {
    for worker in [false, true] {
        for zip in [false, true] {
            for outcome in ["cancel", "accept", "fail", "unsupported"] {
                let (mut app, _) = app(1, false);
                background_export(&mut app, worker);
                app.services.write_new = None;
                let dir = vectorcraft_testkit::TempDir::new("screens-commit-collision");
                let folder = dir.to_string_lossy().replace('\\', "/");
                app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
                app.services.write_shared = Some(Arc::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
                if outcome != "unsupported" {
                    app.services.write_new = Some(Arc::new(move |p, _| {
                        if outcome == "fail" {
                            return Err("disk full".into());
                        }
                        std::fs::write(p, b"late file").map_err(|e| e.to_string())?;
                        Ok(false)
                    }));
                }
                app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
                let r = app.run("file.exportForScreens", json!({"folder": folder, "zip": zip, "formats": [{"format": "svg"}]}));
                if !worker && (outcome == "fail" || outcome == "unsupported") {
                    assert!(r.unwrap_err().contains(if outcome == "fail" { "disk full" } else { "cannot create files" }));
                    assert!(files_under(&dir).is_empty());
                    continue;
                }
                let r = r.unwrap();
                if worker {
                    assert_eq!(r["background"], true);
                }
                background::wait_all(&mut app);
                if outcome == "fail" || outcome == "unsupported" {
                    assert!(super::confirm::open_replace_files(&app).is_none());
                    assert!(app.ui.status.contains(if outcome == "fail" { "disk full" } else { "cannot create files" }), "{}", app.ui.status);
                    assert!(app.session.active().unwrap().doc.export_settings.is_empty());
                    assert!(files_under(&dir).is_empty(), "failed creation leaves no output");
                    continue;
                }
                let paths = super::confirm::open_replace_files(&app).expect("exclusive creation found the collision");
                assert_eq!(paths.len(), 1);
                let path = &paths[0];
                assert_eq!(std::fs::read(path).unwrap(), b"late file");
                app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
                crate::tests::picks::answer_replace(&mut app, outcome == "accept");
                background::wait_all(&mut app);
                let bytes = std::fs::read(path).unwrap();
                if outcome == "accept" {
                    if zip {
                        assert!(bytes.starts_with(b"PK"));
                    } else {
                        let svg = String::from_utf8(bytes).unwrap();
                        assert!(svg.contains("red") || svg.contains("#ff0000"), "{svg}");
                    }
                    assert!(!app.session.active().unwrap().doc.export_settings.is_empty());
                } else {
                    assert_eq!(bytes, b"late file");
                    assert!(app.session.active().unwrap().doc.export_settings.is_empty());
                }
            }
        }
    }
}

/// A late collision after a completed output tells keyboard users what Cancel still skips.
#[test]
fn a_late_collision_explains_completed_files_and_escape_skips_the_rest() {
    let (mut app, _) = app(2, false);
    let dir = vectorcraft_testkit::TempDir::new("screens-partial-commit");
    let folder = dir.to_string_lossy().replace('\\', "/");
    app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
    app.services.write_shared = Some(Arc::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.services.write_new = Some(Arc::new(|p, b| {
        if p.ends_with("Artboard-2.svg") {
            std::fs::write(p, b"late file").map_err(|e| e.to_string())?;
            Ok(false)
        } else {
            std::fs::write(p, b).map_err(|e| e.to_string()).map(|()| true)
        }
    }));
    app.run("file.exportForScreens", json!({"folder": folder, "formats": [{"format": "svg"}]})).unwrap();
    background::wait_all(&mut app);
    let first = dir.join("Artboard-1.svg");
    let second = dir.join("Artboard-2.svg");
    let written = std::fs::read(&first).unwrap();
    assert!(written.starts_with(b"<svg") || String::from_utf8_lossy(&written).contains("<svg"));
    let mut window = Window::default();
    let names = window.names(&mut app);
    assert!(names.iter().any(|n| n.contains("already been exported") && n.contains("remaining files")), "{names:?}");
    window.key(&mut app, egui::Key::Escape);
    background::wait_all(&mut app);
    assert!(super::confirm::open_replace_files(&app).is_none());
    assert_eq!(std::fs::read(&first).unwrap(), written);
    assert_eq!(std::fs::read(&second).unwrap(), b"late file");
    assert!(app.session.active().unwrap().doc.export_settings.is_empty());
}

/// Commit failures preserve unreadable preset folder privacy, while explicit destinations stay visible.
#[test]
fn background_write_errors_hide_only_unreadable_preset_folders() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    for given in [false, true] {
        for existing in [false, true] {
            let (mut app, _) = app(1, false);
            let dir = vectorcraft_testkit::TempDir::new("preset-commit-error");
            let (read, write) = (dir.join("read"), dir.join("write"));
            std::fs::create_dir(&read).unwrap();
            std::fs::create_dir(&write).unwrap();
            let folder = write.to_string_lossy().replace('\\', "/");
            let path = write.join("Artboard-1.svg");
            if existing {
                std::fs::write(&path, b"old picture").unwrap();
            }
            app.run("document.exportPresets.save", json!({"name": "Kept", "settings": {"folder": folder, "formats": [{"format": "svg"}]}})).unwrap();
            app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
            app.services.write_shared = Some(Arc::new(|p, _| Err(format!("{p}: disk full"))));
            app.services.write_new = Some(Arc::new(|p, _| Err(format!("{p}: disk full"))));
            let mut params = json!({"exportPreset": "Kept"});
            if given {
                params["folder"] = json!(folder);
            }
            let roots = AutomationRoots::new(&[read.as_path()], &[write.as_path()]).unwrap();
            confine(roots.as_ref(), || app.run("file.exportForScreens", params)).unwrap();
            background::wait_all(&mut app);
            if existing {
                crate::tests::picks::answer_replace(&mut app, true);
                background::wait_all(&mut app);
                assert_eq!(std::fs::read(&path).unwrap(), b"old picture");
            } else {
                assert!(!path.exists());
            }
            assert!(app.ui.status.contains("disk full"), "{}", app.ui.status);
            assert_eq!(app.ui.status.contains(&folder), given, "{}", app.ui.status);
            assert!(app.session.active().unwrap().doc.export_settings.is_empty());
        }
    }
}

/// Both writer contracts preserve the failed file's name without repeating an existing path prefix.
#[test]
fn background_write_errors_name_the_failed_file_once() {
    for named in [false, true] {
        for existing in [false, true] {
            let (mut app, _) = app(1, false);
            let dir = vectorcraft_testkit::TempDir::new("screens-write-error-name");
            let folder = dir.to_string_lossy().replace('\\', "/");
            let path = dir.join("Artboard-1.svg");
            if existing {
                std::fs::write(&path, b"old picture").unwrap();
            }
            app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
            let message = Arc::new(move |p: &str| if named { format!("{p}: disk full") } else { "disk full".to_string() });
            let error = message.clone();
            app.services.write_shared = Some(Arc::new(move |p, _| Err(error(p))));
            app.services.write_new = Some(Arc::new(move |p, _| Err(message(p))));
            app.run("file.exportForScreens", json!({"folder": folder, "formats": [{"format": "svg"}]})).unwrap();
            background::wait_all(&mut app);
            if existing {
                crate::tests::picks::answer_replace(&mut app, true);
                background::wait_all(&mut app);
                assert_eq!(std::fs::read(&path).unwrap(), b"old picture");
            } else {
                assert!(!path.exists());
            }
            let name = path.file_name().unwrap().to_string_lossy();
            assert_eq!(app.ui.status.matches(name.as_ref()).count(), 1, "{}", app.ui.status);
            assert!(app.ui.status.contains("disk full"));
            assert!(app.session.active().unwrap().doc.export_settings.is_empty());
        }
    }
}

/// The first replacement question keeps the same snapshot with either export preference.
#[test]
fn the_initial_screen_question_retains_the_prepared_artwork() {
    for worker in [false, true] {
        for outcome in ["accept", "cancel", "fail"] {
            let (mut app, _) = app(1, false);
            background_export(&mut app, worker);
            let dir = vectorcraft_testkit::TempDir::new("screens-first-question-snapshot");
            let target = dir.join("Artboard-1.svg");
            std::fs::write(&target, b"other artwork").unwrap();
            app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
            app.services.write_shared = Some(Arc::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
            app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
            let r = app.run("file.exportForScreens", json!({"folder": dir.to_str().unwrap(), "formats": [{"format": "svg"}]})).unwrap();
            assert_eq!(r["pending"], "replaceFiles");
            app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
            if outcome == "fail" {
                std::fs::remove_file(&target).unwrap();
                std::fs::create_dir(&target).unwrap();
            }
            crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
            background::wait_all(&mut app);
            if outcome == "accept" {
                let svg = std::fs::read_to_string(&target).unwrap();
                assert!(svg.contains("red") || svg.contains("#ff0000"), "{svg}");
                assert!(!svg.contains("#0000ff"));
            } else if outcome == "cancel" {
                assert_eq!(std::fs::read(&target).unwrap(), b"other artwork");
            } else {
                assert!(target.is_dir() && app.ui.status.contains("Artboard-1.svg"));
            }
        }
    }
}

/// Different rows cannot commit different images to one destination through folder aliases.
#[cfg(unix)]
#[test]
fn screen_exports_reject_aliased_output_destinations_before_commit() {
    for mode in ["separate", "alias", "late-alias", "failure"] {
        let (mut app, _) = app(1, false);
        background_export(&mut app, false);
        let dir = vectorcraft_testkit::TempDir::new("screens-output-alias");
        let a = dir.join("A");
        let b = dir.join("B");
        std::fs::create_dir(&a).unwrap();
        if mode == "alias" {
            std::os::unix::fs::symlink(&a, &b).unwrap();
        } else if mode != "late-alias" {
            std::fs::create_dir(&b).unwrap();
        }
        let linked = std::sync::atomic::AtomicBool::new(false);
        let (first, second) = (a.clone(), b.clone());
        app.services.exists = Some(Arc::new(move |path| {
            if mode == "late-alias"
                && std::path::Path::new(path).parent() == Some(second.as_path())
                && !linked.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                std::os::unix::fs::symlink(&first, &second).unwrap();
            }
            std::path::Path::new(path).exists()
        }));
        if mode == "failure" {
            app.services.write_new = Some(Arc::new(|_, _| Err("screen write refused".into())));
        }
        let result = app.run(
            "file.exportForScreens",
            json!({"folder": dir.to_str().unwrap(), "subfolders": true,
            "formats": [{"format": "png", "scale": "1x", "suffix": "", "folder": "A"},
                        {"format": "png", "scale": "2x", "suffix": "", "folder": "B"}]}),
        );
        if mode == "separate" {
            let files = result.unwrap()["files"].as_array().unwrap().clone();
            assert_eq!(files.len(), 2);
            let first = image::open(files[0].as_str().unwrap()).unwrap();
            let second = image::open(files[1].as_str().unwrap()).unwrap();
            assert!(second.width() > first.width());
        } else {
            let error = result.unwrap_err();
            assert!(error.contains(if mode == "failure" { "screen write refused" } else { "same file" }), "{error}");
            assert!(std::fs::read_dir(&a).unwrap().next().is_none());
            assert!(app.session.active().unwrap().doc.export_settings.is_empty());
        }
    }
}

/// #3784: File › Export As and Export for Screens warn about type cut off at an artboard's edge
/// only with File Handling › Warn When Type Runs Over an Artboard's Edge on, whether Background
/// Export writes the files or they are written at once.
#[test]
fn export_as_and_export_for_screens_warn_about_type_over_the_edge_with_the_preference() {
    let dir = temp_folder("type-edge");
    let folder = dir.to_string_lossy().replace('\\', "/");
    std::fs::create_dir_all(&dir).unwrap();
    let edge = |app: &VectorcraftApp| {
        app.ui.status_notes.as_ref().is_some_and(|(_, notes)| notes.iter().any(|n| n.contains("runs over the edge of its artboard")))
    };
    for background in [false, true] {
        for warn in [false, true] {
            let gate = Gate::default();
            gate.open();
            let (mut app, _, _) = app_with_worker(1, &gate);
            app.run("text.create", json!({"x": 5, "y": 30, "text": "This line is much too long for the artboard", "size": 12})).unwrap();
            let prefs = json!({"values": {"backgroundExport": background, "warnTypeOverArtboardEdge": warn}});
            app.session.execute("prefs.set", &prefs).unwrap();
            let what = format!("background {background}, warning {warn}");
            app.ui.status_notes = None;
            let r = app.run("file.exportAs", json!({"format": "png", "path": format!("{folder}/{background}-{warn}.png")})).unwrap();
            assert_eq!(r["background"] == true, background, "Export As, {what}: {r}");
            background::wait_all(&mut app);
            assert_eq!(edge(&app), warn, "Export As, {what}: {:?}", app.ui.status_notes);
            app.ui.status_notes = None;
            let p = json!({"folder": format!("{folder}/{background}-{warn}"), "formats": [{"format": "png"}, {"format": "pdf"}]});
            let r = app.run("file.exportForScreens", p).unwrap();
            assert_eq!(r["background"] == true, background, "Export for Screens, {what}: {r}");
            background::wait_all(&mut app);
            assert_eq!(edge(&app), warn, "Export for Screens, {what}: {:?}", app.ui.status_notes);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
