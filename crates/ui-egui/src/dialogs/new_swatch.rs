//! New Swatch: the Swatch Options fields (name, colour type, Global, mode, sliders, hex and the
//! colour warnings) prefilled from the active fill or stroke; a gradient, a pattern or a tint of a global colour
//! (saved as a tint swatch, "Name 40%") only takes a name. OK runs `swatch.new`.
//!
//! Fields: `name`, `type`, `global`, `mode` and `color` as in Swatch Options; a gradient, pattern or tint has
//! `name` only. The colour group the swatch goes into and the `swatch.new` paint of a gradient, pattern or
//! tint are kept by the dialog's OK.

use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, ParamResult};
use serde_json::{Value, json};
use vectorcraft_color::Paint;

use super::color_context::ColorContext;
use super::host::{HeldOptions, open_held_with};
use super::swatch_options::{NO_WINDOW, colour_fields, colour_in_mode, colour_params, colour_rows, hosted, name_row, with_dialog};
use crate::VectorcraftApp;
use crate::panels::color::gamut;

/// The dialog kind of New Swatch.
pub const KIND: &str = "newSwatch";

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
    let (rows, kept) = match &paint {
        Paint::Solid { swatch: Some(_), tint, .. } if *tint < 1.0 => (vec![name_row()], Some(crate::panels::paint_params(&paint))),
        Paint::Solid { color, .. } => {
            colour_fields(&mut fields, *color, spot, global);
            (colour_rows(gamut(app)), None)
        }
        Paint::None => return Err("pick a colour, gradient or pattern to save as a swatch".into()),
        other => (vec![name_row()], Some(crate::panels::swatch_paint_params(other))),
    };
    let ctx = app.ui_ctx.clone().ok_or(NO_WINDOW)?;
    let dialog = hosted(&ctx, KIND, tl!("New Swatch"), fields, rows, false, None);
    let group = group.unwrap_or_default().to_owned();
    let ok = move |app: &mut VectorcraftApp, answer: &ParamResult| -> Result<(), String> {
        let active =
            app.session.active().filter(|st| st.uid == document.0).ok_or_else(|| tl!("Return to the original drawing to create this swatch"))?;
        if active.reverts != document.1 {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
        }
        confirmation_context.validate(&active.doc)?;
        app.run("swatch.new", params(kept.as_ref(), &group, &answer.fields))?;
        app.ui.new_swatch = None;
        Ok(())
    };
    let options = HeldOptions { parent: None, cancel: Some(Box::new(|app: &mut VectorcraftApp| app.ui.new_swatch = None)) };
    let id = open_held_with(app, dialog, ok, options).ok_or(NO_WINDOW)?;
    app.ui.new_swatch = Some(Open { id, auto: name, document, color_context });
    Ok(Value::Null)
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

/// `swatch.new` parameters: the `paint` of a gradient, pattern or tint, else the dialog's colour; with the name and
/// the colour `group` when there is one.
fn params(paint: Option<&Value>, group: &str, fields: &DialogFields) -> Value {
    let mut p = paint.cloned().unwrap_or_else(|| colour_params(fields));
    p["name"] = json!(fields.text("name").unwrap_or_default());
    if !group.is_empty() {
        p["group"] = json!(group);
    }
    p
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
}
