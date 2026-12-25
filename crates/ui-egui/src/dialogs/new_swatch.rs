//! New Swatch: the Swatch Options fields (name, colour type, Global, mode, sliders, hex and the
//! colour warnings) prefilled from the active fill or stroke; a gradient, a pattern or a tint of a global colour
//! (saved as a tint swatch, "Name 40%") only takes a name. OK runs `swatch.new`.
//!
//! Add To My Library also puts the swatch in a library of the Libraries panel, picked in the list below it: an
//! existing one (the current library is picked) or a new one. The check box starts off each time the dialog opens. OK
//! that can't save the library, or finds no library with the picked one's id and the name the list shows, makes no
//! swatch and leaves the dialog open with the reason.
//!
//! Fields: `name`, `type`, `global`, `mode` and `color` as in Swatch Options; a gradient, pattern or tint has
//! `name` of these only. Every kind has `addToLibrary`, `library` (a library's id, or [`NEW_LIBRARY`]) and
//! `newLibrary` (the new library's name). The color group the swatch goes into and the `swatch.new` paint of a
//! gradient, pattern or tint are kept by the dialog's OK.

use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use vectorcraft_color::Paint;

use super::color_context::ColorContext;
use super::host::{HeldOptions, open_held_with};
use super::swatch_options::{NO_WINDOW, colour_fields, colour_in_mode, colour_params, colour_rows, field_label, hosted, name_row, with_dialog};
use crate::VectorcraftApp;
use crate::panels::color::gamut;

/// The dialog kind of New Swatch.
pub const KIND: &str = "newSwatch";

/// The `library` field's value for Create New Library. A library's id is the name of its file, so none has a `/`.
const NEW_LIBRARY: &str = "/new";

/// The open New Swatch dialog: the held dialog and the default name, which follows the colour until it is edited.
#[derive(Clone, Debug)]
pub(crate) struct Open {
    /// The held dialog.
    pub(crate) id: DialogId,
    /// The name the dialog proposes for its colour.
    auto: String,
    /// The drawing that supplied the paint and the possible colour group, and its revert count.
    document: (u64, u64),
    color_context: ColorContext,
}

/// Open New Swatch for the active paint, going into color `group`. A color opens as a spot color
/// with `spot`, and as a global process color with `global` alone.
pub fn open(app: &mut VectorcraftApp, spot: bool, global: bool, group: Option<&str>) -> Result<Value, String> {
    let paint = crate::panels::active_paint(app);
    let source = app.session.active().ok_or("no document open")?;
    let document = (source.uid, source.reverts);
    let color_context = ColorContext::new(&source.doc);
    let confirmation_context = color_context.clone();
    let name = source.doc.new_swatch_name(&paint);
    let mut fields = DialogFields::new();
    fields.set("name", name.as_str());
    let (mut rows, kept) = match &paint {
        Paint::Solid { swatch: Some(_), tint, .. } if *tint < 1.0 => (vec![name_row()], Some(crate::panels::paint_params(&paint))),
        Paint::Solid { color, .. } => {
            colour_fields(&mut fields, *color, spot, global);
            (colour_rows(gamut(app)), None)
        }
        Paint::None => return Err("pick a colour, gradient or pattern to save as a swatch".into()),
        other => (vec![name_row()], Some(crate::panels::swatch_paint_params(other))),
    };
    rows.extend(library_rows(app, &mut fields));
    let ctx = app.ui_ctx.clone().ok_or(NO_WINDOW)?;
    let dialog = hosted(&ctx, KIND, tl!("New Swatch"), fields, rows, false, None);
    let group = group.unwrap_or_default().to_owned();
    let listed: Vec<(String, String)> = app.session.libraries.all().iter().map(|(id, l)| (id.clone(), l.name.clone())).collect();
    let ok = move |app: &mut VectorcraftApp, answer: &ParamResult| -> Result<(), String> {
        let active =
            app.session.active().filter(|st| st.uid == document.0).ok_or_else(|| tl!("Return to the original drawing to create this swatch"))?;
        if active.reverts != document.1 {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
        }
        confirmation_context.validate(&active.doc)?;
        // The library must still have the name the list shows: after a rename or a deletion its id can belong to a
        // library with another name, or be another one's name.
        if let Some(id) = picked_library(&answer.fields)
            && app.session.libraries.get(id).is_none_or(|l| !listed.iter().any(|(i, name)| i == id && *name == l.name))
        {
            return Err(tl!("The library was renamed or deleted. Pick another library or reopen this dialog.").into());
        }
        app.run("swatch.new", params(kept.as_ref(), &group, &answer.fields))?;
        app.ui.new_swatch = None;
        Ok(())
    };
    let options = HeldOptions { parent: None, cancel: Some(Box::new(|app: &mut VectorcraftApp| app.ui.new_swatch = None)) };
    let id = open_held_with(app, dialog, ok, options).ok_or(NO_WINDOW)?;
    app.ui.new_swatch = Some(Open { id, auto: name, document, color_context });
    Ok(Value::Null)
}

/// Add To My Library with its library list, which ends with Create New Library, and the new library's name; their
/// opening values go into `fields`.
fn library_rows(app: &VectorcraftApp, fields: &mut DialogFields) -> [Param; 3] {
    let libraries = &app.session.libraries;
    let mut list: Vec<(String, Label)> = libraries.all().iter().map(|(id, l)| (id.clone(), l.name.clone().into())).collect();
    let end = list.len();
    list.push((NEW_LIBRARY.to_owned(), tl!("Create New Library").to_owned().into()));
    let current = libraries.current().unwrap_or(NEW_LIBRARY).to_owned();
    // The list shows names only, so the name offered for a new library is one no library has.
    let taken = |name: &str| libraries.all().iter().any(|(_, l)| l.name.eq_ignore_ascii_case(name));
    let mut new = "My Library".to_owned();
    let mut n = 2;
    while taken(&new) {
        new = format!("My Library {n}");
        n += 1;
    }
    fields.set("addToLibrary", false);
    fields.set("library", current.as_str());
    fields.set("newLibrary", new.as_str());
    [
        Param::new("addToLibrary", tl!("Add To My Library").to_owned(), ParamKind::bool(false)),
        Param::new("library", field_label(tl!("Library:")), ParamKind::choice(list, Some(current)))
            .separated_at(end)
            .enabled_when("addToLibrary", true),
        Param::new("newLibrary", field_label(tl!("Library Name:")), ParamKind::text(new))
            .visible_when("library", NEW_LIBRARY)
            .enabled_when("addToLibrary", true),
    ]
}

/// Keeps the default name following the colour while the name has not been edited, and applies the corrections the
/// colour row asked for.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(open) = app.ui.new_swatch.as_ref().filter(|o| app.session.active().is_some_and(|st| (st.uid, st.reverts) == o.document)) else { return };
    if app.session.active().is_some_and(|st| open.color_context.validate(&st.doc).is_err()) {
        return;
    }
    let (id, auto) = (open.id, open.auto.clone());
    super::swatch_options::correct(app, id);
    let Some(fields) = with_dialog(app, id, |d| d.fields().clone()) else { return };
    if !fields.contains("color") || fields.text("name") != Some(auto.as_str()) {
        return;
    }
    let Some(next) = app.session.active().map(|st| st.doc.new_swatch_name(&Paint::solid(colour_in_mode(&fields)))) else { return };
    if next != auto {
        with_dialog(app, id, |d| d.set_field("name", FieldValue::Text(next.clone())));
        if let Some(open) = app.ui.new_swatch.as_mut() {
            open.auto = next;
        }
    }
}

/// `swatch.new` parameters: the `paint` of a gradient, pattern or tint, else the dialog's color; with the name, the
/// color `group` when there is one, and the library when Add To My Library is on.
fn params(paint: Option<&Value>, group: &str, fields: &DialogFields) -> Value {
    let mut p = paint.cloned().unwrap_or_else(|| colour_params(fields));
    p["name"] = json!(fields.text("name").unwrap_or_default());
    if !group.is_empty() {
        p["group"] = json!(group);
    }
    if let Some(id) = picked_library(fields) {
        p["addToLibrary"] = json!(id);
    } else if fields.bool("addToLibrary") == Some(true) {
        p["newLibrary"] = json!(fields.text("newLibrary").unwrap_or_default());
    }
    p
}

/// The id of the library the swatch goes into: none with Add To My Library off, or with Create New Library picked.
fn picked_library(fields: &DialogFields) -> Option<&str> {
    let library = fields.text("library").unwrap_or_default();
    (fields.bool("addToLibrary") == Some(true) && library != NEW_LIBRARY).then_some(library)
}

#[cfg(test)]
mod tests {
    use craft::ui::dialog::dialog_id;
    use vectorcraft_engine::Session;

    use super::super::swatch_options::{Warning, corrected};
    use super::*;
    use craft::color_ui::ui::ColorPanelMode;

    /// An app with a window for its dialogs and one open document.
    fn setup() -> (egui::Context, VectorcraftApp) {
        let ctx = crate::testing::ui_context();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        (ctx, app)
    }

    #[test]
    fn a_new_swatch_stays_with_its_opening_drawing() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        let ctx = app.ui_ctx.clone().unwrap();
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 500.0)));
        let frame = |app: &mut VectorcraftApp| {
            crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() });
        };
        let new_file = |app: &mut VectorcraftApp| {
            app.run("file.new", json!({"width":100,"height":100,"colorMode":"rgb"})).unwrap();
            app.session.doc().unwrap().uid
        };
        let source = new_file(&mut app);
        let other = new_file(&mut app);
        assert_ne!(source, other);
        app.run("document.activate", json!({"index":0})).unwrap();
        app.run("paint.setFill", json!({"color":"#336699"})).unwrap();
        let undo_source = app.session.doc().unwrap().history.undo.len();
        for _ in 0..4 {
            frame(&mut app);
        }
        app.run("ui.newSwatch", json!({})).unwrap();
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        let name = "Opening Drawing Swatch";
        with_dialog(&app, id, |d| d.set_field("name", FieldValue::Text(name.to_owned()))).unwrap();
        for _ in 0..4 {
            frame(&mut app);
        }

        app.run("document.activate", json!({"index":1})).unwrap();
        let undo_other = app.session.doc().unwrap().history.undo.len();
        assert_eq!(app.session.doc().unwrap().uid, other);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        frame(&mut app);
        let st = app.session.doc().unwrap();
        assert!(st.doc.swatch(name).is_none(), "OK created the opening drawing's swatch in the other drawing");
        assert_eq!(st.history.undo.len(), undo_other);
        assert_eq!(app.ui.new_swatch.as_ref().unwrap().id, id, "the refused draft remains open");

        app.run("document.activate", json!({"index":0})).unwrap();
        assert_eq!(app.session.doc().unwrap().uid, source);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        frame(&mut app);
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.swatch(name).and_then(|s| s.paint.color()).map(|c| c.to_hex()).as_deref(), Some("#336699"));
        assert_eq!(st.history.undo.len(), undo_source + 1);
        assert!(app.ui.new_swatch.is_none());
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.doc().unwrap().doc.swatch(name).is_none());
    }

    #[test]
    fn a_new_swatch_is_not_made_in_the_restored_drawing() {
        let (ctx, mut app) = setup();
        let dir = vectorcraft_testkit::TempDir::new("new-swatch-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("swatch.new", json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        open(&mut app, false, false, None).unwrap();
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let undo = app.session.doc().unwrap().history.undo.len();
        let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.swatches_iter().count();
        let before = count(&app);
        ok(&mut app, &ctx);
        let st = app.session.doc().unwrap();
        assert!(st.doc.swatch("Ink 40%").is_none(), "OK made the draft's swatch in the restored drawing");
        assert_eq!((count(&app), app.session.doc().unwrap().history.undo.len()), (before, undo));
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(id)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));
        assert_eq!(app.ui.new_swatch.as_ref().map(|o| o.id), Some(id), "the refused draft stays open");
    }

    /// Answers OK in the open dialog and lets the host run it.
    fn ok(app: &mut VectorcraftApp, ctx: &egui::Context) {
        app.dialogs().unwrap().with(|h| h.confirm_by_id(ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(app, ctx);
    }

    #[test]
    fn an_untouched_name_uses_the_opening_drawings_swatches() {
        use vectorcraft_color::Color;

        let (ctx, mut app) = setup();
        let suggested = |app: &VectorcraftApp, c: Color| app.session.doc().unwrap().doc.new_swatch_name(&Paint::solid(c));
        let color = Color::from_hex("#336699").unwrap();
        let name = suggested(&app, color);
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        app.run("swatch.new", json!({"name":name,"color":"#445566"})).unwrap();
        assert_ne!(suggested(&app, color), name, "the other drawing would choose a different name");

        app.run("document.activate", json!({"index":0})).unwrap();
        app.run("paint.setFill", json!({"color":"#336699"})).unwrap();
        app.run("ui.newSwatch", json!({})).unwrap();
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        let draft_name = |app: &VectorcraftApp| with_dialog(app, id, |d| d.fields().text("name").unwrap().to_owned()).unwrap();
        assert_eq!(draft_name(&app), name);

        app.run("document.activate", json!({"index":1})).unwrap();
        pump(&mut app, &ctx);
        assert_eq!(draft_name(&app), name);

        app.run("document.activate", json!({"index":0})).unwrap();
        let color = Color::from_hex("#6789ab").unwrap();
        with_dialog(&app, id, |d| d.set_field("color", FieldValue::Json(json!(color)))).unwrap();
        pump(&mut app, &ctx);
        assert_eq!(draft_name(&app), suggested(&app, color));
    }

    /// The untouched name follows the color as the Color Mode shows it, and the draft keeps the color: going back to
    /// the first mode gives the first name again.
    #[test]
    fn an_untouched_name_follows_the_color_mode_there_and_back() {
        let (ctx, mut app) = setup();
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
        open(&mut app, false, false, None).unwrap();
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        let mut name_in = |mode: &str| {
            with_dialog(&app, id, |d| d.set_field("mode", FieldValue::Text(mode.to_owned()))).unwrap();
            pump(&mut app, &ctx);
            let (name, shown) = with_dialog(&app, id, |d| (d.fields().text("name").unwrap().to_owned(), colour_in_mode(d.fields()))).unwrap();
            assert_eq!(name, app.session.doc().unwrap().doc.new_swatch_name(&Paint::solid(shown)), "{mode}");
            name
        };
        let first = name_in("rgb");
        assert_ne!(name_in("cmyk"), first);
        assert_eq!(name_in("rgb"), first);
    }

    #[test]
    fn a_warning_corrects_the_new_colour_only_until_ok() {
        let (ctx, mut app) = setup();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app.run("paint.setFill", json!({"color": "#0000fe"})).unwrap();
        let count = |app: &VectorcraftApp| app.session.active().unwrap().doc.swatches_iter().count();
        let before = count(&app);
        open(&mut app, false, false, None).unwrap();
        let blue = vectorcraft_color::Color::from_hex("#0000fe").unwrap();
        let (web, mode) = corrected(&mut app, Warning::Web, ColorPanelMode::RgbSliders, &blue).unwrap().unwrap();
        assert_eq!((web.to_hex(), mode), ("#0000ff".to_string(), ColorPanelMode::RgbSliders));
        let host = app.dialogs().unwrap();
        host.with(|h| h.set_json_field(&ctx, dialog_id(KIND), "color", json!(web))).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(count(&app), before, "no swatch before OK");
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        let name = with_dialog(&app, id, |d| d.fields().text("name").map(str::to_owned)).flatten().unwrap();
        ok(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc.swatch(&name).and_then(|s| s.paint.color()).map(|c| c.to_hex()), Some("#0000ff".into()));
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(count(&app), before, "one undo step");
    }

    #[test]
    fn a_tint_opens_as_a_named_tint_swatch() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        open(&mut app, false, false, None).unwrap();
        ok(&mut app, &ctx);
        let w = app.session.doc().unwrap().doc.swatch("Ink 40%").cloned().unwrap();
        assert_eq!(w.tint_of(), Some(("Ink", 0.4)));
    }

    /// The names of the colors, gradients and patterns of library `name`.
    fn library_items(app: &VectorcraftApp, name: &str) -> Vec<String> {
        let (_, lib) = app.session.libraries.all().iter().find(|(_, l)| l.name == name).unwrap_or_else(|| panic!("no library {name}"));
        lib.items().map(|(_, _, name)| name.to_owned()).collect()
    }

    /// Opens New Swatch for the active paint, names the swatch `name` and sets `fields`.
    fn open_with(app: &mut VectorcraftApp, name: &str, fields: &[(&str, FieldValue)]) {
        open(app, false, false, None).unwrap();
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        with_dialog(app, id, |d| {
            d.set_field("name", FieldValue::Text(name.to_owned()));
            for (key, value) in fields {
                d.set_field(*key, value.clone());
            }
        })
        .unwrap();
    }

    #[test]
    fn a_new_swatch_goes_into_a_library_only_when_asked_and_on_ok() {
        let (ctx, mut app) = setup();
        app.run("library.create", json!({"name": "Client"})).unwrap();
        app.run("library.create", json!({"name": "Brand"})).unwrap();
        let client = app.session.libraries.all().iter().find(|(_, l)| l.name == "Client").unwrap().0.clone();
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();

        // Off when the dialog opens, with the current library picked: OK makes the swatch alone.
        open_with(&mut app, "Alone", &[]);
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        let opening = with_dialog(&app, id, |d| (d.fields().bool("addToLibrary"), d.fields().text("library").map(str::to_owned))).unwrap();
        assert_eq!(opening, (Some(false), app.session.libraries.current().map(str::to_owned)));
        ok(&mut app, &ctx);
        assert!(app.session.doc().unwrap().doc.swatch("Alone").is_some());
        assert_eq!(library_items(&app, "Brand"), Vec::<String>::new());

        // Checked and canceled: neither the swatch nor the item.
        let chosen = [("addToLibrary", FieldValue::Bool(true)), ("library", FieldValue::Text(client))];
        open_with(&mut app, "Sky", &chosen);
        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.doc().unwrap().doc.swatch("Sky").is_none());
        assert_eq!(library_items(&app, "Client"), Vec::<String>::new());

        // Checked and confirmed: both, in the library picked, which doesn't become the current one.
        open_with(&mut app, "Sky", &chosen);
        ok(&mut app, &ctx);
        assert!(app.session.doc().unwrap().doc.swatch("Sky").is_some());
        assert_eq!(library_items(&app, "Client"), ["Sky"]);
        assert_eq!(library_items(&app, "Brand"), Vec::<String>::new());
        let current = app.session.libraries.current().and_then(|id| app.session.libraries.get(id)).map(|l| l.name.clone());
        assert_eq!(current.as_deref(), Some("Brand"));

        // The check box is off again the next time.
        open_with(&mut app, "Next", &[]);
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        assert_eq!(with_dialog(&app, id, |d| d.fields().bool("addToLibrary")).unwrap(), Some(false));
    }

    #[test]
    fn a_new_gradient_pattern_or_tint_swatch_can_go_into_a_new_library() {
        let (ctx, mut app) = setup();
        let dot = app.run("shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [dot]})).unwrap();
        app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
        app.run("object.pattern.done", json!({})).unwrap();
        app.run("select.none", json!({})).unwrap();
        app.run("swatch.new", json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
        let ramp = json!({"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]});
        for (name, fill) in
            [("Dusk", json!({"gradient": ramp})), ("Spots", json!({"swatch": "Dots"})), ("Pale", json!({"swatch": "Ink", "tint": 40}))]
        {
            app.run("paint.setFill", fill).unwrap();
            let fields = [
                ("addToLibrary", FieldValue::Bool(true)),
                ("library", FieldValue::Text(NEW_LIBRARY.to_owned())),
                ("newLibrary", FieldValue::Text(format!("Lib {name}"))),
            ];
            open_with(&mut app, name, &fields);
            ok(&mut app, &ctx);
            assert!(app.session.doc().unwrap().doc.swatch(name).is_some(), "{name}");
            assert_eq!(library_items(&app, &format!("Lib {name}")), [name]);
        }
    }

    /// The list shows libraries by name, so the name offered for a new one is free.
    #[test]
    fn the_name_offered_for_a_new_library_is_free() {
        let (_ctx, mut app) = setup();
        app.run("library.create", json!({"name": "my library"})).unwrap();
        app.run("library.create", json!({"name": "My Library 2"})).unwrap();
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
        open_with(&mut app, "Sky", &[]);
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        let offered = with_dialog(&app, id, |d| d.fields().text("newLibrary").map(str::to_owned)).unwrap();
        assert_eq!(offered.as_deref(), Some("My Library 3"));
    }

    #[test]
    fn a_library_that_cannot_be_written_keeps_the_dialog_open_without_a_swatch() {
        let (ctx, mut app) = setup();
        let dir = vectorcraft_testkit::TempDir::new("new-swatch-library");
        // The library folder can't be made: a file stands where it goes.
        let blocked = dir.join("Libraries");
        std::fs::write(&blocked, b"").unwrap();
        app.session.libraries.set_dir(Some(blocked.to_string_lossy().into_owned()));
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
        let undo = app.session.doc().unwrap().history.undo.len();

        // Without a library, Create New Library is the one picked.
        open_with(&mut app, "Sky", &[("addToLibrary", FieldValue::Bool(true))]);
        let id = app.ui.new_swatch.as_ref().unwrap().id;
        assert_eq!(with_dialog(&app, id, |d| d.fields().text("library").map(str::to_owned)).unwrap().as_deref(), Some(NEW_LIBRARY));
        ok(&mut app, &ctx);
        assert!(app.session.doc().unwrap().doc.swatch("Sky").is_none());
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
        assert!(app.session.libraries.all().is_empty());
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_))));
        assert_eq!(app.ui.new_swatch.as_ref().map(|o| o.id), Some(id), "the dialog stays open");

        // With the check box off, OK makes the swatch.
        with_dialog(&app, id, |d| d.set_field("addToLibrary", FieldValue::Bool(false))).unwrap();
        ok(&mut app, &ctx);
        assert!(app.session.doc().unwrap().doc.swatch("Sky").is_some());
        assert!(app.ui.new_swatch.is_none());
    }

    /// OK adds to a library with the id and the name the list shows, never to one that has only the id, or is named
    /// like it.
    #[test]
    fn a_library_replaced_while_the_dialog_is_open_gets_no_swatch() {
        for replace in ["renamed", "deleted", "named like its id", "with its id"] {
            let (ctx, mut app) = setup();
            // The id is a file name, so it is not the library's name.
            let id = app.run("library.create", json!({"name": "A/B"})).unwrap()["id"].as_str().unwrap().to_owned();
            assert_ne!(id, "A/B");
            app.run("library.create", json!({"name": "Other"})).unwrap();
            app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
            open_with(&mut app, "Sky", &[("addToLibrary", FieldValue::Bool(true)), ("library", FieldValue::Text(id.clone()))]);
            let dialog = app.ui.new_swatch.as_ref().unwrap().id;
            match replace {
                "renamed" => drop(app.run("library.rename", json!({"library": id, "name": "Client"})).unwrap()),
                "deleted" => drop(app.run("library.delete", json!({"library": id})).unwrap()),
                "named like its id" => {
                    app.run("library.delete", json!({"library": id})).unwrap();
                    app.run("library.rename", json!({"library": "Other", "name": id})).unwrap();
                }
                _ => {
                    app.run("library.delete", json!({"library": id})).unwrap();
                    assert_eq!(app.run("library.create", json!({"name": id})).unwrap()["id"], json!(id));
                }
            }

            ok(&mut app, &ctx);
            assert!(app.session.doc().unwrap().doc.swatch("Sky").is_none(), "{replace}");
            let left = if matches!(replace, "deleted" | "named like its id") { 1 } else { 2 };
            assert_eq!(app.session.libraries.all().len(), left, "{replace}");
            assert!(app.session.libraries.all().iter().all(|(_, l)| l.items().next().is_none()), "{replace}");
            let state = app.dialogs().unwrap().with(|h| h.held_state(dialog));
            assert!(matches!(state, Some(craft::ui::dialog::HeldOk::Refused(_))), "{replace}");

            // The dialog is still open, and Create New Library works.
            let fields = [("library", NEW_LIBRARY), ("newLibrary", "New")];
            with_dialog(&app, dialog, |d| fields.map(|(key, value)| d.set_field(key, FieldValue::Text(value.to_owned())))).unwrap();
            ok(&mut app, &ctx);
            assert_eq!(library_items(&app, "New"), ["Sky"], "{replace}");
        }
    }

    #[test]
    fn the_library_list_follows_the_check_box() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("library.create", json!({"name": "Brand"})).unwrap();
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        open(&mut panel.app(), false, false, None).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.shows("Add To My Library"));
        assert!(!panel.enabled_role("Library", Role::COMBO_BOX), "off until the box is checked");
        assert!(!panel.shows("Library Name"), "an existing library is picked");

        panel.click("Add To My Library");
        panel.frame();
        assert!(panel.enabled_role("Library", Role::COMBO_BOX));
        panel.click_role("Library", Role::COMBO_BOX);
        // Create New Library ends the list.
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        assert!(panel.enabled_role("Library Name", Role::TEXT_INPUT));
        panel.click("OK");
        panel.frame();
        panel.frame();
        let app = panel.app();
        let name = app.session.doc().unwrap().doc.swatches.last().unwrap().name.clone();
        assert_eq!(library_items(&app, "My Library"), [name]);
        assert_eq!(library_items(&app, "Brand"), Vec::<String>::new());
    }
}
