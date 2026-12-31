//! The Save for Web colour table model: the edits over the engine's `colorTable` value.

use serde_json::{Value, json};
use vectorcraft_engine::cmd::webexport;

use craft::ui::patterns::form_dialogs::{ColorTableEdit, TableMarks, TableOrder};

use super::color_table::{apply, marks, restore, shift};
use super::tests::{app, frame, host, id, save, set};
use crate::VectorcraftApp;

include!("../../tests/support/dialogs/save_for_web/tests_table.rs");

const A: [u8; 3] = [0x00, 0x00, 0x00];
const B: [u8; 3] = [0x11, 0x11, 0x11];
const C: [u8; 3] = [0x22, 0x22, 0x22];
const D: [u8; 3] = [0x33, 0x33, 0x33];

fn run(table: &mut Value, edit: ColorTableEdit, colors: &[[u8; 3]], shown: &[[u8; 3]]) -> Result<(), String> {
    apply(table, &edit, colors, shown)
}

#[test]
fn every_table_edit_changes_the_lists_it_names() {
    let shown = [A, B, C, D];
    let mut t = json!({});
    // Lock and Transparent: on when any selected colour is not in the list, off when all are.
    run(&mut t, ColorTableEdit::Lock, &[B], &shown).unwrap();
    run(&mut t, ColorTableEdit::Lock, &[B, C], &shown).unwrap();
    assert_eq!(t["locked"], json!(["#111111", "#222222"]));
    run(&mut t, ColorTableEdit::Lock, &[B, C], &shown).unwrap();
    assert_eq!(t["locked"], json!([]));
    run(&mut t, ColorTableEdit::Transparent, &[D], &shown).unwrap();
    assert_eq!(t["transparent"], json!(["#333333"]));
    // A hand-shifted colour stays locked: Lock does nothing to it.
    shift(&mut t, B, [255, 136, 0]).unwrap();
    run(&mut t, ColorTableEdit::Lock, &[B], &shown).unwrap();
    assert_eq!(t["locked"], json!([]));
    // Web Shift takes the hand shift away; Unshift takes colours out of webShift only.
    run(&mut t, ColorTableEdit::WebShift, &[B, C], &shown).unwrap();
    assert_eq!((&t["webShift"], &t["shifted"]), (&json!(["#111111", "#222222"]), &json!({})));
    run(&mut t, ColorTableEdit::Unshift, &[B], &shown).unwrap();
    assert_eq!(t["webShift"], json!(["#222222"]));
    // A shift takes the colour out of webShift; one to the source colour takes it away.
    shift(&mut t, C, [0, 255, 0]).unwrap();
    assert_eq!((&t["webShift"], &t["shifted"]), (&json!([]), &json!({"#222222": "#00ff00"})));
    shift(&mut t, C, C).unwrap();
    assert_eq!(t["shifted"], json!({}));
    // The Shift edit is a shift of the first selected colour.
    run(&mut t, ColorTableEdit::Shift([1, 2, 3]), &[A], &shown).unwrap();
    assert_eq!(t["shifted"], json!({"#000000": "#010203"}));
    // Unshift All and Sort act on the whole table, whatever is selected.
    run(&mut t, ColorTableEdit::WebShift, &[D], &shown).unwrap();
    run(&mut t, ColorTableEdit::UnshiftAll, &[], &shown).unwrap();
    assert_eq!((&t["shifted"], &t["webShift"]), (&json!({}), &json!([])));
    for (order, id) in
        [(TableOrder::Hue, "hue"), (TableOrder::Luminance, "luminance"), (TableOrder::Popularity, "popularity"), (TableOrder::Unsorted, "none")]
    {
        run(&mut t, ColorTableEdit::Sort(order), &[], &shown).unwrap();
        assert_eq!(t["sort"], json!(id));
    }
    // The marks read the same lists, and skip entries that are not colours.
    let t = json!({"locked": ["#000000", "nope", 7], "transparent": ["#ABCDEF"], "shifted": {"#111111": "#222222", "x": "#000000", "#333333": 5}});
    let m = marks(&t);
    assert_eq!((m.locked, m.transparent, m.shifted), (vec![A], vec![[0xab, 0xcd, 0xef]], vec![(B, C)]));
    // The web-shifted colors are the ones in webShift that are not shifted by hand, as the engine reports them.
    let t = json!({"webShift": ["#00f", "#111111", "nope"], "shifted": {"#111111": "#222222"}});
    assert_eq!(marks(&t).web_shifted, Some(vec![[0, 0, 0xff]]));
    let t = json!(7);
    let mut empty = TableMarks::default();
    empty.web_shifted = Some(Vec::new());
    assert_eq!(marks(&t), empty);
}

#[test]
fn delete_color_fixes_the_palette_and_always_keeps_a_color() {
    let shown = [A, B, C, D];
    let mut t = json!({"locked": ["#222222", "#000000"], "webShift": ["#333333"], "shifted": {"#222222": "#ffffff"}});
    run(&mut t, ColorTableEdit::Delete, &[C, D], &shown).unwrap();
    assert_eq!(
        t,
        json!({
            "locked": ["#000000"], "webShift": [], "shifted": {},
            "customPalette": ["#000000", "#111111", "#222222", "#333333"],
            "deleted": ["#222222", "#333333"],
        })
    );
    // No selection: nothing changes.
    let before = t.clone();
    run(&mut t, ColorTableEdit::Delete, &[], &shown).unwrap();
    assert_eq!(t, before);
    // The colours left can't all go.
    assert_eq!(run(&mut t, ColorTableEdit::Delete, &[A, B], &shown), Err(webexport::KEEP_ONE.to_string()));
    assert_eq!(t, before);
    // Nor can the last colour that is not mapped to transparent.
    run(&mut t, ColorTableEdit::Transparent, &[B], &shown).unwrap();
    let before = t.clone();
    assert_eq!(run(&mut t, ColorTableEdit::Delete, &[A], &shown), Err(webexport::KEEP_ONE.to_string()));
    assert_eq!(t, before);
}

#[test]
fn an_edit_skips_selected_colors_the_table_does_not_show() {
    let shown = [A, B];
    let gone = [0xab, 0xcd, 0xef];
    for edit in [ColorTableEdit::Lock, ColorTableEdit::Transparent, ColorTableEdit::WebShift, ColorTableEdit::Unshift, ColorTableEdit::Delete] {
        let mut t = json!({});
        run(&mut t, edit.clone(), &[gone], &shown).unwrap();
        assert_eq!(t, json!({}), "{edit:?}");
    }
    let mut t = json!({});
    run(&mut t, ColorTableEdit::Shift([1, 2, 3]), &[gone], &shown).unwrap();
    assert_eq!(t, json!({}));
    // A selection partly shown edits only the shown part.
    run(&mut t, ColorTableEdit::Delete, &[gone, B], &shown).unwrap();
    assert_eq!((&t["customPalette"], &t["deleted"]), (&json!(["#000000", "#111111"]), &json!(["#111111"])));
}

/// With 256 colours shifted, shifting another colour is refused with the engine's limit error and
/// changes nothing; a shifted colour can still be shifted again or have its shift taken away.
#[test]
fn a_shift_holds_at_most_256_colors() {
    let full: serde_json::Map<String, Value> = (0..256).map(|i| (format!("#{i:06x}"), json!("#ffffff"))).collect();
    let mut t = json!({"shifted": full});
    let before = t.clone();
    let e = shift(&mut t, [0x12, 0x34, 0x56], A).unwrap_err();
    assert_eq!((e, &t), (webexport::too_many("shifted"), &before));
    // The Shift edit reports the same error.
    let new = [0x12, 0x34, 0x56];
    assert_eq!(run(&mut t, ColorTableEdit::Shift(A), &[new], &[new]), Err(webexport::too_many("shifted")));
    assert_eq!(t, before);
    shift(&mut t, [0, 0, 5], A).unwrap();
    assert_eq!((t["shifted"]["#000005"].as_str(), t["shifted"].as_object().map(|m| m.len())), (Some("#000000"), Some(256)));
    shift(&mut t, [0, 0, 5], [0, 0, 5]).unwrap();
    shift(&mut t, new, A).unwrap();
    assert_eq!(t["shifted"]["#123456"], "#000000");
}

/// Entries the engine drops (a colour shifted to itself, a deleted colour) do not count toward the
/// 256 shifts, and a new shift writes the map without them. A map the engine refuses is kept whole.
#[test]
fn a_shift_skips_entries_the_engine_drops() {
    let mut full: serde_json::Map<String, Value> = (0..255).map(|i| (format!("#{i:06x}"), json!(format!("#{i:06x}")))).collect();
    full.insert("#abcdef".into(), json!("#000000"));
    let mut t = json!({"shifted": full, "deleted": ["#ABCDEF"]});
    shift(&mut t, [0x12, 0x34, 0x56], A).unwrap();
    assert_eq!(t["shifted"], json!({"#123456": "#000000"}));
    for shifted in [json!({"nope": "NOPE"}), json!({"#abcdef": "nope"}), json!({"#f00": "#f00", "#FF0000": "#00ff00"})] {
        let mut t = json!({"shifted": shifted.clone(), "deleted": ["#abcdef"]});
        shift(&mut t, [0x12, 0x34, 0x56], A).unwrap();
        let mut want = shifted.as_object().cloned().unwrap_or_default();
        want.insert("#123456".into(), json!("#000000"));
        assert_eq!(t["shifted"], Value::Object(want), "{shifted}");
    }
}

/// A map with more than 256 entries is one the engine refuses, so none of its entries are dropped:
/// with 257 colours shifted to themselves, a new shift and a new target for a shifted colour are
/// refused with the limit error and nothing changes. Taking a shift away still works.
#[test]
fn a_shift_keeps_a_map_over_the_limit_whole() {
    let over: serde_json::Map<String, Value> = (0..257).map(|i| (format!("#{i:06x}"), json!(format!("#{i:06x}")))).collect();
    let mut t = json!({"shifted": over});
    let before = t.clone();
    let e = shift(&mut t, [0x12, 0x34, 0x56], A).unwrap_err();
    assert_eq!((e, &t), (webexport::too_many("shifted"), &before));
    let e = shift(&mut t, [0, 0, 5], [0x12, 0x34, 0x56]).unwrap_err();
    assert_eq!((e, &t), (webexport::too_many("shifted"), &before));
    shift(&mut t, [0, 0, 5], [0, 0, 5]).unwrap();
    assert_eq!(t["shifted"].as_object().map(|m| m.len()), Some(256));
}

/// A key or list entry written another way (`#F00`, upper case, `blue`) still names its colour:
/// a new shift replaces it, Unshift and the buttons take it out, the marks show it, and a
/// spelling with alpha names no colour.
#[test]
fn table_edits_match_a_color_written_another_way() {
    let (red, blue) = ([0xff, 0, 0], [0, 0, 0xff]);
    let shown = [red, blue];
    let mut t = json!({"shifted": {"#F00": "#00ff00", "nope": "#000000"}, "webShift": ["#0000FF"]});
    shift(&mut t, red, [0x12, 0x34, 0x56]).unwrap();
    assert_eq!(t["shifted"], json!({"#ff0000": "#123456", "nope": "#000000"}));
    shift(&mut t, blue, [0x65, 0x43, 0x21]).unwrap();
    assert_eq!(t["webShift"], json!([]));
    // Lock leaves a colour shifted under another spelling alone.
    let mut t = json!({"shifted": {"#F00": "#00ff00"}});
    run(&mut t, ColorTableEdit::Lock, &[red], &shown).unwrap();
    assert_eq!(t.get("locked"), None);
    // Each list's button takes out an entry written another way, as Unlock, Restore and Unshift do.
    for (list, edit) in [("locked", ColorTableEdit::Lock), ("transparent", ColorTableEdit::Transparent), ("webShift", ColorTableEdit::Unshift)] {
        let mut t = json!({ list: ["#00F", " #0000FF "] });
        let m = marks(&t);
        if list != "webShift" {
            assert_eq!(if list == "locked" { m.locked } else { m.transparent }, vec![blue], "{list}");
        }
        run(&mut t, edit, &[blue], &shown).unwrap();
        assert_eq!(t[list], json!([]), "{list}");
    }
    // Web Shift of a colour in the list under another spelling takes it out.
    let mut t = json!({"webShift": ["#00f"]});
    run(&mut t, ColorTableEdit::WebShift, &[blue], &shown).unwrap();
    assert_eq!(t["webShift"], json!([]));
    // A spelling with alpha names no colour.
    let mut t = json!({"locked": ["#0000ff80"]});
    assert_eq!(marks(&t).locked, Vec::<[u8; 3]>::new());
    run(&mut t, ColorTableEdit::Lock, &[blue], &shown).unwrap();
    assert_eq!(t["locked"], json!(["#0000ff80", "#0000ff"]));
}

/// Delete Color compares the lists as colours: with blue mapped to transparent as `#00f`, deleting
/// red, the only other colour, is refused with nothing changed, and a deleted colour written
/// another way in `locked` (`blue`, ` #0000FF `) is taken out of the list.
#[test]
fn delete_color_compares_lists_written_another_way() {
    let (red, blue) = ([0xff, 0, 0], [0, 0, 0xff]);
    let shown = [blue, red];
    let mut t = json!({"transparent": ["#00f"]});
    let before = t.clone();
    assert_eq!(run(&mut t, ColorTableEdit::Delete, &[red], &shown), Err(webexport::KEEP_ONE.to_string()));
    assert_eq!(t, before);
    let mut t = json!({"locked": ["blue", " #0000FF ", "#ff0000"], "deleted": ["#00F"]});
    run(&mut t, ColorTableEdit::Delete, &[blue], &shown).unwrap();
    assert_eq!((&t["locked"], &t["deleted"]), (&json!(["#ff0000"]), &json!(["#00f"])));
}

/// Opening a colour of the table asks the Color Picker for it: its OK shifts the colour, its Cancel shifts nothing.
#[test]
fn a_picked_color_becomes_a_shift_and_cancel_shifts_nothing() {
    let dir = vectorcraft_testkit::temp_dir("sfw-shift-color");
    let (mut app, _) = app(&dir, false);
    app.run("shape.rectangle", json!({"x": 40, "y": 0, "width": 20, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    for (k, v) in [("format", json!("gif")), ("antiAlias", json!("none")), ("dither", json!("none"))] {
        set(&mut app, k, v);
    }
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    crate::dialogs::host::pump(&mut app, &ctx);
    let picker = open_cell(&mut app, &ctx, "#0000ff");
    host(&app).with(|h| h.cancel_by_id(&ctx, picker));
    for _ in 0..3 {
        app_frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(app.web_export.table.get("shifted").cloned().unwrap_or(json!({})), json!({}));
    let picker = open_cell(&mut app, &ctx, "#0000ff");
    host(&app).with(|h| h.set_json_field(&ctx, picker, "color", json!("#00ff00"))).unwrap();
    host(&app).with(|h| h.confirm_by_id(&ctx, picker));
    for _ in 0..3 {
        app_frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(app.web_export.table["shifted"], json!({"#0000ff": "#00ff00"}));
}

/// The Color Picker of a color table cell draws a CMYK document's swatches in their own colors, as the pick becomes a
/// web color.
#[test]
fn a_table_cells_picker_draws_swatches_as_the_web_shows_them() {
    let dir = vectorcraft_testkit::temp_dir("sfw-swatch-view");
    let (mut app, _) = app(&dir, false);
    let vivid = vectorcraft_color::Color::rgb8(3, 7, 250);
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("swatch.new", json!({"name": "Vivid", "color": vivid.to_hex(), "keepModel": true})).unwrap();
    app.run("shape.rectangle", json!({"x": 40, "y": 0, "width": 20, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#ffffff"})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    for (k, v) in [("format", json!("gif")), ("antiAlias", json!("none")), ("dither", json!("none"))] {
        set(&mut app, k, v);
    }
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    crate::dialogs::host::pump(&mut app, &ctx);
    let printable = crate::panels::color::indicator_color(&app, vivid);
    assert_ne!(printable.to_hex(), vivid.to_hex(), "the color is outside the CMYK gamut");

    let picker = open_cell(&mut app, &ctx, "#ffffff");
    host(&app).with(|h| h.set_json_field(&ctx, picker, "swatches", json!(true))).unwrap();
    app_frame(&mut app, &ctx, vec![]);
    let raw = egui::RawInput { time: Some(ctx.input(|i| i.time) + 0.05), focused: true, ..Default::default() };
    let shapes = crate::testing::app_frame(&mut app, &ctx, raw).shapes;
    let fills = |color: vectorcraft_color::Color| {
        let [r, g, b, _] = color.to_rgba8(1.0);
        let fill = egui::Color32::from_rgb(r, g, b);
        shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Rect(rect) if rect.fill == fill)).count()
    };
    assert_eq!((fills(vivid), fills(printable)), (1, 0), "the swatch's own color and its printable one");
}

/// The dialog is told which colors are web-shifted: a web-shifted selection offers Unshift and not Web Shift. A
/// selection that also holds a color shifted by hand offers both, and its Unshift takes the web shift away and
/// keeps the hand shift.
#[test]
fn the_dialog_offers_unshift_for_web_shifted_colors_and_keeps_a_hand_shift() {
    let dir = vectorcraft_testkit::temp_dir("sfw-web-shifted");
    let (mut app, _) = app(&dir, false);
    app.run("shape.rectangle", json!({"x": 40, "y": 0, "width": 20, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    for (k, v) in [("format", json!("gif")), ("antiAlias", json!("none")), ("dither", json!("none"))] {
        set(&mut app, k, v);
    }
    app.web_export.table = json!({"webShift": ["#0000ff"], "shifted": {"#cc3300": "#00ff00"}});
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    crate::dialogs::host::pump(&mut app, &ctx);
    let mut rect = None;
    for _ in 0..20 {
        app_frame(&mut app, &ctx, vec![]);
        let now = (0..256).find_map(|i| find(&mut app, &ctx, &format!("{i} #0000ff")));
        if now.is_some() && now == rect {
            break;
        }
        rect = now;
    }
    assert!(rect.is_some(), "the table shows #0000ff");
    let frames = |app: &mut VectorcraftApp| (0..3).for_each(|_| app_frame(app, &ctx, vec![]));
    set(&mut app, "colorSelection", json!(["#0000ff"]));
    frames(&mut app);
    let shown = |app: &mut VectorcraftApp| (find(app, &ctx, "Shift to Web Palette").is_some(), find(app, &ctx, "Unshift Colors").is_some());
    assert_eq!(shown(&mut app), (false, true), "a web-shifted selection offers Unshift alone");
    set(&mut app, "colorSelection", json!(["#0000ff", "#cc3300"]));
    frames(&mut app);
    assert_eq!(shown(&mut app), (true, true), "a mixed selection offers both");
    let rect = find(&mut app, &ctx, "Unshift Colors").expect("the Unshift button");
    let at = egui::pos2((rect[0] + rect[2] / 2.0) as f32, (rect[1] + rect[3] / 2.0) as f32);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] {
        app_frame(&mut app, &ctx, events);
    }
    assert_eq!((&app.web_export.table["webShift"], &app.web_export.table["shifted"]), (&json!([]), &json!({"#cc3300": "#00ff00"})));
}

#[test]
fn restore_brings_back_a_preview_that_failed() {
    let dir = vectorcraft_testkit::temp_dir("sfw-restore-table");
    let (mut app, _) = app(&dir, false);
    app.run("shape.rectangle", json!({"x": 40, "y": 0, "width": 20, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    let mut table = json!({"deleted": ["#cc3300"], "customPalette": ["#cc3300", "#0000ff"], "transparent": ["#0000ff"]});
    let params = |t: &Value| json!({"format": "gif", "antiAlias": "none", "colorTable": t});
    assert!(app.session.execute("document.exportForWeb.preview", &params(&table)).is_err(), "the preview fails");
    restore(&mut table);
    assert_eq!((&table["deleted"], &table["customPalette"]), (&json!([]), &json!([])));
    assert!(app.session.execute("document.exportForWeb.preview", &params(&table)).is_ok(), "the preview is back");
}

/// A picked preset replaces the edited table with its own: when the dialog's next pass takes the pick, when Done comes
/// before that pass, and while another document is active, where the pick refuses nothing.
#[test]
fn a_picked_preset_brings_its_own_color_table() {
    let dir = vectorcraft_testkit::temp_dir("sfw-preset-table");
    let (mut app, _) = app(&dir, false);
    app.run("webExport.presets.save", json!({"name": "Red kept", "format": "gif", "colorTable": {"locked": ["#cc3300"]}})).unwrap();
    let edited = json!({"locked": ["#0000ff"], "transparent": ["#00ff00"]});
    let lists = |table: &Value| (table["locked"].clone(), table["transparent"].clone());
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    for taken_by_a_pass in [true, false] {
        app.run("file.saveForWeb", json!({})).unwrap();
        app.web_export.table = edited.clone();
        app.web_export.optimized = Some(json!({"art": super::art_key(&app)}));
        set(&mut app, "preset", json!("Red kept"));
        if taken_by_a_pass {
            frame(&mut app);
            assert_eq!(lists(&app.web_export.table), (json!(["#cc3300"]), json!([])));
            assert!(app.web_export.optimized.is_none(), "the size measured with the other table is dropped");
        }
        set(&mut app, "choice", json!("done"));
        let dialog = id(&app);
        host(&app).with(|h| h.confirm_by_id(&ctx, dialog));
        for _ in 0..3 {
            frame(&mut app);
        }
        let remembered = app.session.last_web_settings().color_table;
        assert_eq!((remembered.locked, remembered.transparent), (vec!["#cc3300".to_owned()], vec![]), "taken by a pass: {taken_by_a_pass}");
    }

    // The dialog's list has the preset as it was when the dialog opened, so the table is the one of that time too.
    app.run("file.saveForWeb", json!({})).unwrap();
    app.run("webExport.presets.save", json!({"name": "Red kept", "format": "gif", "colorTable": {"locked": ["#00ff00"]}})).unwrap();
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.web_export.table = edited;
    app.status("");
    set(&mut app, "preset", json!("Red kept"));
    frame(&mut app);
    assert_eq!(lists(&app.web_export.table), (json!(["#cc3300"]), json!([])));
    assert_eq!(app.ui.status, "", "nothing was refused");
}

/// Edits applied together: a preset with another table moves the cells, and the reason a later edit is refused is kept
/// for the status line, with the preset's table in place.
#[test]
fn a_refused_edit_after_a_preset_gives_its_reason() {
    let dir = vectorcraft_testkit::temp_dir("sfw-refused-edit");
    let (mut app, _) = app(&dir, false);
    let preset = json!({"name": "Red kept", "format": "gif", "antiAlias": "none", "dither": "none", "colorTable": {"locked": ["#cc3300"]}});
    app.run("webExport.presets.save", preset).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "preset", json!("Red kept"));
    let (options, mut events) = host(&app).with(|h| {
        let dialog = h.get_mut::<super::HostedSaveForWeb>().expect("Save for Web is open");
        (dialog.current().clone(), dialog.take_table_events())
    });
    let mut delete_all = events.last().expect("the pick is a table event").clone();
    delete_all.edit = ColorTableEdit::Delete;
    delete_all.colors = super::shown_colors(&mut app, &options).unwrap();
    events.push(delete_all);
    let applied = super::apply_table_events(&mut app, &options, &events);
    assert_eq!((applied.moves_cells, applied.refused.as_deref()), (true, Some(webexport::KEEP_ONE)));
    assert_eq!((&app.web_export.table["locked"], &app.web_export.table["deleted"]), (&json!(["#cc3300"]), &json!([])));
}

/// Save with an edit that no pass took, and that is refused: the reason shows, and nothing is remembered or written.
#[test]
fn a_refused_edit_left_at_save_writes_nothing() {
    let dir = vectorcraft_testkit::temp_dir("sfw-refused-at-save");
    let (mut app, _) = app(&dir, false);
    let preset = json!({"name": "Red kept", "format": "gif", "antiAlias": "none", "dither": "none", "colorTable": {"locked": ["#cc3300"]}});
    app.run("webExport.presets.save", preset).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    let path = dir.join("refused.gif");
    set(&mut app, "path", json!(path.to_str().expect("a Unicode path")));
    set(&mut app, "preset", json!("Red kept"));
    let (ctx, dialog) = (app.ui_ctx().clone().expect("the app has a window"), id(&app));
    let windows = host(&app);
    windows.with(|h| h.confirm_by_id(&ctx, dialog));
    ctx.run_ui(Default::default(), |ui| windows.with(|h| h.run(ui))).textures_delta.clear();
    let Some(craft::ui::dialog::DialogResult::Ok(mut result)) = windows.with(|h| h.take::<super::HostedSaveForWeb>()) else {
        panic!("Save closes the dialog");
    };
    let mut delete_all = result.table_events.last().expect("the pick is left for the result").clone();
    delete_all.edit = ColorTableEdit::Delete;
    delete_all.colors = super::shown_colors(&mut app, &result.options).unwrap();
    result.table_events.push(delete_all);
    super::finish(&mut app, result);
    assert_eq!(app.ui.status, webexport::KEEP_ONE);
    assert_eq!(app.session.last_web_settings().color_table.locked, Vec::<String>::new());
    assert!(!path.exists());
}

/// The saved file lacks the deleted colour, whose pixels take the colour left; the edit is
/// remembered and reopens with the dialog.
#[test]
fn delete_color_reaches_the_saved_file_and_is_remembered() {
    let dir = vectorcraft_testkit::temp_dir("sfw-delete-color");
    let (mut app, _) = app(&dir, false);
    app.run("shape.rectangle", json!({"x": 40, "y": 0, "width": 20, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    for (k, v) in [("format", json!("gif")), ("antiAlias", json!("none")), ("dither", json!("none"))] {
        set(&mut app, k, v);
    }
    frame(&mut app);
    let red = [0xcc, 0x33, 0x00];
    apply(&mut app.web_export.table, &ColorTableEdit::Delete, &[red], &[red, [0, 0, 255]]).unwrap();
    frame(&mut app);
    save(&mut app);
    let path =
        std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "gif")).expect("the GIF is saved");
    let image = image::open(path).unwrap().to_rgba8();
    assert_eq!((image.get_pixel(20, 14).0, image.get_pixel(50, 20).0), ([0, 0, 255, 255], [0, 0, 255, 255]));
    assert_eq!(app.session.last_web_settings().color_table.deleted, ["#cc3300"]);
    app.run("file.saveForWeb", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(app.web_export.table["deleted"], json!(["#cc3300"]));
}
