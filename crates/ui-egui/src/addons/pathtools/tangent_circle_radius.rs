//! The Tangent Circle Tool's radius dialog, which opens when a click on the second segment finds a
//! circle and Ask For Circle Radius is on. Its Diameter and Radius, each of which updates the
//! other, start at the size of the circle the click found, and each radius previews on the canvas
//! the circle of that radius touching the two segments nearest the click
//! ([`tangent_circle::radius_circle`]). A radius that gives no circle there shows the tool's note
//! and leaves OK off, as does an edit to either segment after the click. OK draws the circle with
//! `shape.circleThroughPoints` in one undo step, which also adds an anchor point where the circle
//! touches each segment when Add Points to Existing Paths was in effect at the click
//! ([`tangent_circle::RadiusCircle::command`]); the preview shows only the circle. With Auto-Update
//! Default on, OK also sets the tool's `radius` if the given radius is in the tool's range. Cancel
//! draws nothing.

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_tools::DrawingSelection;
use vectorcraft_tools::addons::tangent_circle::{self, RadiusCircle};

use super::tangent_circle::{size_fields, size_rows};
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::dialogs::host::{HeldOptions, PreviewsOn as _, open_held_with, preview_canvas};
use crate::dialogs::preview::LivePreview;

/// The dialog's kind.
pub const KIND: &str = tangent_circle::RADIUS_DIALOG;
/// The command that draws the circle.
const DRAW: &str = "shape.circleThroughPoints";
/// The error for a radius outside the tool's range.
const RADIUS_RANGE: &str = "`radius` must be from 0.01 to 1000000 pt";
/// The same range as a diameter, shown with [`RADIUS_RANGE`].
const DIAMETER_RANGE: &str = "`diameter` must be from 0.02 to 2000000 pt";

/// The open radius dialog: the dialog, what the tool found (the segments, the click and its circle), the id of the
/// document the click was in (`DocState::uid`), the circle last looked for and the live preview.
pub(crate) struct Open {
    id: DialogId,
    click: Value,
    doc: Option<u64>,
    /// The radius and the document's coordinate limit the circle was last looked for at, and the circle (`None`: no
    /// circle).
    tried: Option<((f64, f64), Option<RadiusCircle>)>,
    /// Why there is no circle at the radius the dialog held at the last frame (in English), which the dialog shows
    /// under its rows with OK off; `None` while there is one.
    note: Option<String>,
    preview: LivePreview,
    /// The document that was active when the preview last ran (`DocState::uid`).
    shown_in: Option<u64>,
}

/// Open the dialog on what the tool found (its [`tangent_circle::RADIUS_DIALOG`] parameters).
pub(crate) fn open(app: &mut VectorcraftApp, p: &Value) {
    let radius = p.get("radius").and_then(Value::as_f64).unwrap_or(tangent_circle::RADIUS);
    let doc = app.session.doc().ok().map(|s| s.uid);
    let Some(ctx) = app.ui_ctx.clone() else {
        app.status("no window");
        return;
    };
    // A dialog still open from an earlier click closes without an answer, and its preview is rolled back. The new
    // dialog has the same id (the dialog's kind), and its own held answer and cancel hook replace the earlier ones.
    if let Some(mut old) = app.addon_dialogs.tangent_radius.take() {
        if let Some(host) = app.dialogs() {
            host.with(|h| {
                h.cancel_by_id(&ctx, old.id);
                let _ = h.take_by_id::<HostedParamDialog>(old.id);
            });
        }
        take_preview(app, &mut old).cancel(app);
    }
    let lengths = general_lengths(app);
    let fields = DialogFields::from_pairs(size_fields(radius));
    // The fields have no bounds, so an out-of-range value stays as typed and the dialog shows both field ranges.
    let canvas = preview_canvas(app);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        ParamDialog::new(KIND, tl!("Tangent Circle"), size_rows(radius, lengths).to_vec()).values(Bind::bound(fields)).previews_on(true, canvas)
    });
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(|app| {
        if let Some(mut open) = app.addon_dialogs.tangent_radius.take() {
            take_preview(app, &mut open).cancel(app);
        }
    });
    match open_held_with(app, dialog, ok, HeldOptions { parent: None, cancel: Some(cancel) }) {
        Some(id) => {
            app.addon_dialogs.tangent_radius =
                Some(Open { id, click: p.clone(), doc, tried: None, note: None, preview: LivePreview::default(), shown_in: doc });
        }
        None => app.status("no window"),
    }
}

/// The document the click was in, while it is the active one. A preview adds the circle to it and
/// leaves the two segments as they are.
fn doc<'a>(app: &'a VectorcraftApp, open: &Open) -> Option<&'a Document> {
    let clicked = open.doc?;
    app.session.doc().ok().filter(|s| s.uid == clicked).map(|s| &*s.doc)
}

/// The id of the active document (`DocState::uid`).
fn active_uid(app: &VectorcraftApp) -> Option<u64> {
    app.session.doc().ok().map(|s| s.uid)
}

/// The dialog's live preview, taken out of `open`. With another document active than the one it previewed in, the
/// preview is forgotten instead: the switch already rolled it back there, and rolling back here would cancel an
/// interaction of the document now active.
fn take_preview(app: &VectorcraftApp, open: &mut Open) -> LivePreview {
    let preview = std::mem::take(&mut open.preview);
    if open.shown_in == active_uid(app) { preview } else { LivePreview::default() }
}

/// Whether `r` is in the tool's radius range.
fn in_range(r: f64) -> bool {
    let (lo, hi) = tangent_circle::RADIUS_RANGE;
    (lo..=hi).contains(&r)
}

/// The radius `fields` hold, when it is in the tool's range or is the radius of the circle the click found
/// (which a click without Shift may find outside that range).
fn radius(open: &Open, fields: &DialogFields) -> Result<f64, String> {
    let found = open.click.get("radius").and_then(Value::as_f64);
    fields.number("radius").filter(|r| in_range(*r) || Some(*r) == found).ok_or_else(|| RADIUS_RANGE.to_string())
}

/// The radius `fields` hold and the circle of that radius, with [`DRAW`]'s parameters. `Err` says why there is none:
/// a radius outside the tool's range, no document clicked in, either segment in it no longer the one clicked (a
/// control request edited or removed its path), or no circle of that radius there. The circle is looked for again
/// only when the radius or the document's coordinate limit changed.
fn circle(app: &VectorcraftApp, open: &mut Open, fields: &DialogFields) -> Result<(f64, RadiusCircle), String> {
    let r = radius(open, fields)?;
    let no_circle = || tangent_circle::NO_CIRCLE.to_string();
    if !doc(app, open).is_some_and(|doc| tangent_circle::segments_unchanged(doc, &open.click)) {
        return Err(no_circle());
    }
    // The circle may lie as far out as the clicked document's canvas allows.
    let limit = doc(app, open).map_or(vectorcraft_doc::MAX_COORD, Document::coord_limit);
    let found = match &open.tried {
        Some((tried, found)) if *tried == (r, limit) => found.clone(),
        _ => {
            let _limit = vectorcraft_doc::canvas::CoordLimit::set(limit);
            let found = tangent_circle::radius_circle(&open.click, r);
            open.tried = Some(((r, limit), found.clone()));
            found
        }
    };
    let mut circle = found.ok_or_else(no_circle)?;
    if !app.session.prefs.select_newly_drawn_objects {
        circle.params["select"] = json!(false);
    }
    Ok((r, circle))
}

/// The command that draws `circle`, with its parameters, and the selection to give back once it ran: with Select
/// Newly Drawn Objects off, the one from before the anchor points it adds, which change the selection. `Err` when a
/// path that gets an anchor point cannot be edited now ([`anchor_refusal`]).
fn command(app: &VectorcraftApp, open: &Open, circle: RadiusCircle) -> Result<(&'static str, Value, Option<DrawingSelection>), String> {
    if let Some(why) = anchor_refusal(app, open, &circle) {
        return Err(why);
    }
    let st = app.session.doc().map_err(|e| e.to_string())?;
    // The command replaces the preview, so it starts from the selection the preview started from.
    let selection = st.interaction.as_ref().map_or(&st.selection, |it| &*it.selection);
    let (cmd, params) = circle.command(&st.doc, selection, &open.click);
    let give_back = cmd != DRAW && !app.session.prefs.select_newly_drawn_objects;
    Ok((cmd, params, give_back.then(|| DrawingSelection::new(&st.doc, selection.clone()))))
}

/// Selects `before` again in the active document, without the point and segment picks on paths that changed.
fn select_again(app: &mut VectorcraftApp, before: DrawingSelection) -> Result<(), String> {
    let st = app.session.doc().map_err(|e| e.to_string())?;
    let (uid, selection) = (st.uid, before.into_selection(&st.doc));
    app.session.restore_tool_selection(uid, selection).map_err(|e| e.to_string())
}

/// Why the active document cannot take a new circle now: its target layer is locked or hidden. The draw would be
/// refused, with or without a preview.
fn target_refusal(app: &VectorcraftApp) -> Option<String> {
    app.session.doc().ok()?.target_parent().err().map(|e| e.to_string())
}

/// Why the anchor points of `circle` cannot be added now: a path that gets one is locked, hidden, outside
/// isolation, or a guide that cannot be picked in the current view.
fn anchor_refusal(app: &VectorcraftApp, open: &Open, circle: &RadiusCircle) -> Option<String> {
    let st = app.session.doc().ok()?;
    // Draw Inside can wrap the new art in a clipping group during preview. Measure the original
    // art with its starting exemptions against the current artboards.
    let locks = match st.interaction.as_ref().filter(|_| open.preview.owns(app)) {
        Some(it) => it.doc.locked_artboards_from(&st.doc.artboards).with_new_art(&it.selection),
        None => st.doc.locked_artboards(),
    };
    let editable = |id| st.doc.is_editable_with(&locks, id);
    let guides_unpickable = !app.session.guides_pickable(app.ui.view.guides_shown());
    circle.refusal(&st.doc, editable, st.isolation, guides_unpickable, &open.click).map(str::to_string)
}

/// The words the dialog shows for `why` ([`circle`]'s error), in the interface's language.
fn shown(why: &str) -> String {
    if why == tangent_circle::NO_CIRCLE { tl!(tangent_circle::NO_CIRCLE).to_string() } else { crate::i18n::msg(why) }
}

/// The lines the dialog shows under its rows for `why`: a radius outside the tool's range gives the range of each field.
fn note_lines(why: &str) -> Vec<String> {
    if why == RADIUS_RANGE { vec![shown(DIAMETER_RANGE), shown(RADIUS_RANGE)] } else { vec![shown(why)] }
}

/// Once a frame: previews the circle of the radius the dialog holds, or rolls the preview back and shows why there
/// is none, with OK off.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(mut open) = app.addon_dialogs.tangent_radius.take() else { return };
    let Some(host) = app.dialogs() else {
        app.addon_dialogs.tangent_radius = Some(open);
        return;
    };
    let id = open.id;
    let Some((previewing, fields)) = host.with(|h| h.get_by_id::<HostedParamDialog>(id).map(|d| (d.is_previewing(), d.fields().clone()))) else {
        app.addon_dialogs.tangent_radius = Some(open);
        return;
    };
    let mut preview = take_preview(app, &mut open);
    let found = circle(app, &mut open, &fields);
    // Without a circle the preview rolls back; the preview reports its own failures on the status line.
    let previewed = match &found {
        Ok((_, circle)) => (previewing, circle.params.clone()),
        Err(_) => (false, Value::Null),
    };
    let _ = preview.run(app, previewed.0, "Tangent Circle", DRAW, &previewed.1);
    open.preview = preview;
    open.shown_in = active_uid(app);
    // A target layer, or a path that gets an anchor point, locked or hidden after the circle previewed refuses the
    // draw: OK stays off.
    open.note = match found {
        Err(why) => Some(why),
        Ok((_, circle)) => target_refusal(app).or_else(|| anchor_refusal(app, &open, &circle)),
    };
    let notes = open.note.as_deref().map_or_else(Vec::new, note_lines);
    let ready = if notes.is_empty() { Ok(()) } else { Err(Label::from(notes.join(" "))) };
    app.addon_dialogs.tangent_radius = Some(open);
    host.with(|h| {
        if let Some(d) = h.get_mut_by_id::<HostedParamDialog>(id) {
            d.set_notes(notes.into_iter().map(Label::from).collect());
            d.set_ready(ready);
        }
    });
}

/// OK: draw the circle in place of its preview, with the anchor points it adds, and close; with Auto-Update
/// Default on, the radius becomes the tool's when it is in the tool's range. Without a circle the dialog stays open.
fn ok(app: &mut VectorcraftApp, result: &ParamResult) -> Result<(), String> {
    let Some(mut open) = app.addon_dialogs.tangent_radius.take() else { return Err(shown(tangent_circle::NO_CIRCLE)) };
    let found = circle(app, &mut open, &result.fields).and_then(|(r, circle)| Ok((r, command(app, &open, circle)?)));
    let (r, (cmd, params, before)) = match found {
        Ok(found) => found,
        Err(why) => {
            app.addon_dialogs.tangent_radius = Some(open);
            return Err(note_lines(&why).join(" "));
        }
    };
    let auto = app.session.tool_options_of(tangent_circle::ID).get("autoUpdateDefault").and_then(Value::as_bool) == Some(true);
    // A failed commit ends the preview: the dialog stays open and previews again on its next pass.
    let outer = app.session.set_drawn_by_hand(true);
    let drawn = open.preview.clone().commit(app, cmd, params);
    app.session.set_drawn_by_hand(outer);
    if let Err(e) = drawn {
        app.addon_dialogs.tangent_radius = Some(open);
        return Err(e);
    }
    // The circle is drawn: a selection that cannot come back does not keep the dialog open.
    if let Some(before) = before
        && let Err(e) = select_again(app, before)
    {
        app.status(e);
    }
    if auto && in_range(r) {
        app.run("tool.setOption", json!({ "tool": tangent_circle::ID, "key": "radius", "value": r }))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use craft::ui::contract::Role;
    use serde_json::{Value, json};
    use vectorcraft_engine::{Session, ViewInfo};
    use vectorcraft_tools::addons::tangent_circle as tool;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    use crate::VectorcraftApp;
    use crate::addons::dialogs::tests::{cancel, confirm, dialog_id, frame, read, set};
    use crate::testing::panel_harness::Panel;

    fn count(app: &VectorcraftApp) -> usize {
        app.session.doc().unwrap().doc.layers[0].children().unwrap().len()
    }

    fn undo_steps(app: &VectorcraftApp) -> usize {
        app.session.doc().unwrap().history.undo.len()
    }

    /// A test window with a 500 pt document, the lines `ys` from x 100 to 300, and the tool with Ask For Circle
    /// Radius on.
    fn app_with_lines(ys: &[i64]) -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 500, "height": 500})).unwrap();
        for y in ys {
            app.run("path.create", json!({"anchors": [{"x": 100, "y": y}, {"x": 300, "y": y}]})).unwrap();
        }
        app.session.select_tool(tool::ID, ViewInfo::default()).unwrap();
        app.run("tool.setOption", json!({"tool": tool::ID, "key": "askRadius", "value": true})).unwrap();
        app
    }

    /// A click with the active tool at (`x`, `y`), Shift held when `shift`, with what it asks the
    /// interface for done.
    fn click(app: &mut VectorcraftApp, x: f64, y: f64, shift: bool) {
        for kind in [PointerKind::Down, PointerKind::Up] {
            let mut ev = PointerEvent::new(kind, x, y);
            ev.mods.shift = shift;
            let r = app.session.pointer(&ev, ViewInfo::default());
            crate::canvas::apply_requests(app, r);
        }
    }

    fn is_open(app: &VectorcraftApp) -> bool {
        app.addon_dialogs.tangent_radius.is_some()
    }

    /// Why the dialog shows no circle and leaves OK off, at the last frame.
    fn note(app: &VectorcraftApp) -> Option<String> {
        app.addon_dialogs.tangent_radius.as_ref()?.note.clone()
    }

    /// Presses OK and lets the held answer through: whether the dialog closed.
    fn press_ok(app: &mut VectorcraftApp) -> bool {
        let id = dialog_id(app);
        let enabled = confirm(app, id);
        frame(app);
        frame(app);
        enabled && !is_open(app)
    }

    /// Presses OK while it is off: it takes no press, and the dialog stays open.
    fn press_ok_while_off(app: &mut VectorcraftApp) {
        let id = dialog_id(app);
        assert!(!confirm(app, id), "OK is off");
        frame(app);
        assert!(is_open(app));
    }

    #[test]
    fn the_radius_dialog_follows_select_newly_drawn_objects() {
        for select_new in [true, false] {
            let mut app = app_with_lines(&[100, 140]);
            app.run("prefs.set", json!({"key": "selectNewlyDrawnObjects", "value": select_new})).unwrap();
            let before = app.session.doc().unwrap().selection.objects.clone();
            assert_eq!(before.len(), 1);
            app.run("actionStudio.setRecording", json!({"paused": false})).unwrap();
            let steps = undo_steps(&app);

            click(&mut app, 150.0, 100.0, false);
            click(&mut app, 200.0, 140.0, false);
            frame(&mut app);
            let st = app.session.doc().unwrap();
            let children = st.doc.layers[0].children().unwrap();
            assert_eq!(children.len(), 3);
            let circle = children.last().unwrap().id;
            let after = if select_new { vec![circle] } else { before.clone() };
            assert_eq!(st.selection.objects, after);

            assert!(press_ok(&mut app), "{}", app.ui.status);
            assert_eq!((count(&app), undo_steps(&app)), (3, steps + 1));
            assert_eq!(app.session.doc().unwrap().selection.objects, after);
            let list = app.run("actionStudio.list", json!({})).unwrap();
            let entry = list["actionStudio"]["nodes"].as_array().unwrap().iter().find(|n| n["command"] == super::DRAW).unwrap();
            assert_eq!(entry["params"].as_object().unwrap().get("select"), None, "Action Studio plays it selecting its art");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(count(&app), 2);
            assert_eq!(app.session.doc().unwrap().selection.objects, before);
            app.run("edit.redo", json!({})).unwrap();
            assert_eq!(count(&app), 3);
            assert_eq!(app.session.doc().unwrap().selection.objects, after);
        }
    }

    /// With Add Points to Existing Paths on, OK adds the anchor points and the circle in one undo step, with its
    /// preview on or off, and the selection follows Select Newly Drawn Objects as in a direct draw.
    #[test]
    fn ok_adds_the_anchor_points_with_the_circle_in_one_undo_step() {
        use std::collections::{BTreeMap, BTreeSet};

        for (select_new, preview) in [(true, true), (false, true), (true, false), (false, false)] {
            let mut app = app_with_lines(&[100, 140, 240]);
            app.run("prefs.set", json!({"key": "selectNewlyDrawnObjects", "value": select_new})).unwrap();
            app.run("tool.setOption", json!({"tool": tool::ID, "key": "addPoints", "value": true})).unwrap();
            let lines: Vec<_> = app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
            let (touched, other) = (lines[0], lines[2]);
            // An anchor picked on a line that gets a point, and one on a line that does not.
            let first_anchor = BTreeSet::from([(0, 0)]);
            let picks = BTreeMap::from([(touched, first_anchor.clone()), (other, first_anchor.clone())]);
            app.session
                .select(|_, sel| {
                    sel.set([touched, other]);
                    sel.anchors.clone_from(&picks);
                })
                .unwrap();
            let steps = undo_steps(&app);
            let anchors = |app: &VectorcraftApp| {
                let doc = &app.session.doc().unwrap().doc;
                [lines[0], lines[1], lines[2]].map(|id| doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.len())
            };
            click(&mut app, 150.0, 100.0, false);
            click(&mut app, 200.0, 140.0, false);
            let id = dialog_id(&app);
            set(&app, id, "preview", json!(preview));
            frame(&mut app);
            assert_eq!((count(&app), anchors(&app)), (if preview { 4 } else { 3 }, [2, 2, 2]), "the preview adds no anchors");

            assert!(press_ok(&mut app), "{}", app.ui.status);
            let case = format!("select_new {select_new}, preview {preview}: {}", app.ui.status);
            assert_eq!((count(&app), anchors(&app), undo_steps(&app)), (4, [3, 3, 2], steps + 1), "{case}");
            assert!(!app.session.in_interaction(), "{case}");
            let st = app.session.doc().unwrap();
            let circle = st.doc.layers[0].children().unwrap().last().unwrap().id;
            let after = if select_new { (vec![circle], BTreeMap::new()) } else { (vec![touched, other], BTreeMap::from([(other, first_anchor)])) };
            assert_eq!((&st.selection.objects, &st.selection.anchors), (&after.0, &after.1), "{case}");

            app.run("edit.undo", json!({})).unwrap();
            assert_eq!((count(&app), anchors(&app), undo_steps(&app)), (3, [2, 2, 2], steps), "{case}");
            let st = app.session.doc().unwrap();
            assert_eq!((&st.selection.objects, &st.selection.anchors), (&vec![touched, other], &picks), "{case}");
            app.run("edit.redo", json!({})).unwrap();
            assert_eq!((count(&app), anchors(&app)), (4, [3, 3, 2]), "{case}");
            let st = app.session.doc().unwrap();
            assert_eq!((&st.selection.objects, &st.selection.anchors), (&after.0, &after.1), "{case}");
        }
    }

    #[test]
    fn the_recorded_radius_dialog_draws_behind_and_selects_its_circle() {
        let mut app = app_with_lines(&[100, 140, 240]);
        let lines = app.session.doc().unwrap().doc.layers[0].children().unwrap();
        let (first, second, other) = (lines[0].id, lines[1].id, lines[2].id);
        app.run("select.set", json!({"ids": [other.0]})).unwrap();
        app.run("view.drawMode", json!({"mode": "behind"})).unwrap();
        app.run("prefs.set", json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
        app.run("tool.setOption", json!({"tool": tool::ID, "key": "addPoints", "value": true})).unwrap();
        app.run("actionStudio.setRecording", json!({"paused": false})).unwrap();

        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        let id = dialog_id(&app);
        set(&app, id, "preview", json!(true));
        frame(&mut app);
        assert_eq!(count(&app), 4);
        assert!(press_ok(&mut app), "{}", app.ui.status);
        assert_eq!(app.session.doc().unwrap().selection.objects, [other]);

        let list = app.run("actionStudio.list", json!({})).unwrap();
        let entry =
            list["actionStudio"]["nodes"].as_array().unwrap().iter().find(|n| n["kind"] == "entry" && n["command"] == "command.batch").unwrap();
        let id = entry["id"].as_u64().unwrap();
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(count(&app), 3);
        assert_eq!(app.session.doc().unwrap().selection.objects, [other]);
        app.run("actionStudio.play", json!({"id": id})).unwrap();

        let st = app.session.doc().unwrap();
        for id in [first, second] {
            assert_eq!(st.doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.len(), 3);
        }
        let [circle] = st.selection.objects[..] else { panic!("{:?}", st.selection.objects) };
        assert!(![first, second, other].contains(&circle));
        let (circle_parent, circle_index, _) = st.doc.position(circle).unwrap();
        let (other_parent, other_index, _) = st.doc.position(other).unwrap();
        assert_eq!((count(&app), circle_parent, circle_index + 1), (4, other_parent, other_index));
    }

    #[test]
    fn ok_splits_the_other_path_when_a_locked_contact_is_already_an_anchor() {
        let mut app = app_with_lines(&[100]);
        app.run("path.create", json!({"anchors": [{"x": 100, "y": 140}, {"x": 350, "y": 140}]})).unwrap();
        let touched = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        app.run("tool.setOption", json!({"tool": tool::ID, "key": "addPoints", "value": true})).unwrap();

        // The tangent points are (300, 100), an existing endpoint, and (300, 140), inside the longer line.
        click(&mut app, 300.0, 100.0, false);
        click(&mut app, 299.0, 140.0, false);
        let id = dialog_id(&app);
        set(&app, id, "preview", json!(false));
        frame(&mut app);
        app.run("object.setProps", json!({"ids": [touched.0], "locked": true})).unwrap();
        frame(&mut app);
        assert_eq!(note(&app), None);
        assert!(press_ok(&mut app), "{}", app.ui.status);

        let children = app.session.doc().unwrap().doc.layers[0].children().unwrap();
        assert_eq!(children.len(), 3);
        assert!(children[0].locked);
        assert_eq!(children[0].path_data().unwrap().subpaths[0].anchors.len(), 2);
        assert_eq!(children[1].path_data().unwrap().subpaths[0].anchors.len(), 3);
    }

    /// A touched path locked or left out of isolation while the dialog is open gets no anchor point. The dialog
    /// says why, with OK off, until the path can be edited again. These changes only matter when adding anchors.
    #[test]
    fn a_locked_path_that_would_get_an_anchor_leaves_ok_off() {
        for add_points in [true, false] {
            let mut app = app_with_lines(&[100, 140, 240]);
            app.run("tool.setOption", json!({"tool": tool::ID, "key": "addPoints", "value": add_points})).unwrap();
            let lines = app.session.doc().unwrap().doc.layers[0].children().unwrap();
            let (touched, other) = (lines[0].id, lines[2].id);
            click(&mut app, 150.0, 100.0, false);
            click(&mut app, 200.0, 140.0, false);
            let id = dialog_id(&app);
            set(&app, id, "preview", json!(false));
            frame(&mut app);
            assert_eq!(note(&app), None);

            let check_refusal = |app: &mut VectorcraftApp, why| {
                frame(app);
                assert_eq!(note(app).as_deref(), add_points.then_some(why));
                if add_points {
                    press_ok_while_off(app);
                }
            };
            app.run("object.isolate", json!({"id": other.0})).unwrap();
            check_refusal(&mut app, tool::OUTSIDE_ISOLATION);
            app.run("object.exitIsolation", json!({})).unwrap();
            frame(&mut app);
            assert_eq!(note(&app), None);

            app.run("view.guides.lock", json!({"locked": false})).unwrap();
            app.run("select.set", json!({"ids": [touched.0]})).unwrap();
            app.run("view.guides.make", json!({})).unwrap();
            frame(&mut app);
            assert_eq!(note(&app), None);
            app.run("view.guides.lock", json!({"locked": true})).unwrap();
            check_refusal(&mut app, tool::PATH_LOCKED);
            app.run("view.guides.lock", json!({"locked": false})).unwrap();
            frame(&mut app);
            assert_eq!(note(&app), None);
            app.run("view.guides", json!({})).unwrap();
            check_refusal(&mut app, tool::PATH_LOCKED);
            app.run("view.guides", json!({})).unwrap();
            frame(&mut app);
            assert_eq!(note(&app), None);
            app.run("view.guides.release", json!({"ids": [touched.0]})).unwrap();

            set(&app, id, "preview", json!(true));
            frame(&mut app);
            app.run("object.setProps", json!({"ids": [touched.0], "locked": true})).unwrap();
            check_refusal(&mut app, tool::PATH_LOCKED);
            if add_points {
                app.run("object.setProps", json!({"ids": [touched.0], "locked": false})).unwrap();
                frame(&mut app);
                assert_eq!(note(&app), None);
            }
            assert!(press_ok(&mut app), "{}", app.ui.status);
            assert_eq!(count(&app), 4);
        }
    }

    /// OK draws the circle on the current layer, where the preview shows it, also when it puts back a selection on
    /// another layer; and it shows the warning of an anchor point that expands Live Corners.
    #[test]
    fn ok_with_anchor_points_keeps_the_layer_and_shows_the_warning() {
        let mut app = app_with_lines(&[300]);
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        app.run("object.setLiveShape", json!({"radius": 40})).unwrap();
        app.run("path.create", json!({"anchors": [{"x": 250, "y": 20}, {"x": 250, "y": 200}]})).unwrap();
        app.run("tool.setOption", json!({"tool": tool::ID, "key": "addPoints", "value": true})).unwrap();
        let line = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        app.run("layer.new", json!({"top": true})).unwrap();
        let top = app.session.doc().unwrap().doc.layers[1].id;
        app.run("select.set", json!({"ids": [line.0]})).unwrap();
        app.run("layer.setCurrent", json!({"id": top.0})).unwrap();
        // The middle of the top right corner's curve, 40 pt from (160, 140), and the line beside it.
        let reach = 40.0 * std::f64::consts::FRAC_1_SQRT_2;
        click(&mut app, 160.0 + reach, 140.0 - reach, false);
        click(&mut app, 250.0, 86.0, false);
        frame(&mut app);
        let on_top = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[1].children().unwrap().len();
        assert_eq!((count(&app), on_top(&app)), (3, 1), "{}", app.ui.status);
        app.status("");
        assert!(press_ok(&mut app), "{}", app.ui.status);
        assert_eq!((count(&app), on_top(&app)), (3, 1));
        let st = app.session.doc().unwrap();
        assert_eq!((st.current_layer(), st.highlighted_rows()), (Some(top), vec![top]));
        assert!(app.ui.status.contains("Live Corners"), "{}", app.ui.status);
    }

    #[test]
    fn a_new_path_on_a_locked_artboard_can_be_split_with_or_without_preview() {
        for (preview, draw_inside) in [(false, false), (true, false), (true, true)] {
            let mut app = app_with_lines(&[140]);
            app.run("artboard.setProps", json!({"index": 0, "height": 120})).unwrap();
            app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
            app.run("prefs.set", json!({"key": "selectNewlyDrawnObjects", "value": true})).unwrap();
            let path = if draw_inside { "M100 100 H300 V130 H100 Z" } else { "M100 100 H300" };
            let added = app.run("path.create", json!({"d": path})).unwrap();
            let new_path = vectorcraft_doc::NodeId(added["id"].as_u64().unwrap());
            let st = app.session.doc().unwrap();
            let parent = st.doc.parent_of(new_path);
            assert!(st.selection.new_art.contains(&new_path));
            assert!(st.doc.is_editable(new_path));
            if draw_inside {
                app.run("view.drawMode", json!({"mode": "inside"})).unwrap();
            }
            app.run("tool.setOption", json!({"tool": tool::ID, "key": "addPoints", "value": true})).unwrap();

            click(&mut app, 150.0, 100.0, false);
            click(&mut app, 200.0, 140.0, false);
            let id = dialog_id(&app);
            set(&app, id, "preview", json!(preview));
            frame(&mut app);
            let st = app.session.doc().unwrap();
            // The previewed circle becomes the selected new art. In Draw Inside its clipping group does, with the path in it.
            assert_eq!(st.doc.is_editable(new_path), !preview || draw_inside, "preview {preview}, Draw Inside {draw_inside}");
            assert_eq!(st.doc.parent_of(new_path) != parent, draw_inside, "only Draw Inside wraps the path");
            assert_eq!(count(&app), if preview && !draw_inside { 3 } else { 2 });
            assert_eq!(note(&app), None, "preview {preview}, Draw Inside {draw_inside}");
            assert!(press_ok(&mut app), "preview {preview}: {}", app.ui.status);
            let doc = &app.session.doc().unwrap().doc;
            assert_eq!(count(&app), if draw_inside { 2 } else { 3 });
            assert_eq!(doc.node(new_path).unwrap().path_data().unwrap().subpaths[0].anchors.len(), if draw_inside { 5 } else { 3 });
        }
    }

    #[test]
    fn ok_refuses_a_path_hidden_after_the_last_frame() {
        let mut app = app_with_lines(&[100, 140]);
        app.run("tool.setOption", json!({"tool": tool::ID, "key": "addPoints", "value": true})).unwrap();
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        let id = dialog_id(&app);
        set(&app, id, "preview", json!(false));
        frame(&mut app);
        assert_eq!(note(&app), None);

        let touched = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        app.run("object.setProps", json!({"ids": [touched.0], "visible": false})).unwrap();
        let steps = undo_steps(&app);
        assert!(confirm(&app, id), "OK was enabled in the last frame");
        frame(&mut app);
        frame(&mut app);

        assert!(is_open(&app));
        assert_eq!(note(&app).as_deref(), Some(tool::PATH_LOCKED));
        assert_eq!((count(&app), undo_steps(&app)), (2, steps));
        for line in app.session.doc().unwrap().doc.layers[0].children().unwrap() {
            assert_eq!(line.path_data().unwrap().subpaths[0].anchors.len(), 2);
        }
    }

    #[test]
    fn the_radius_dialog_previews_says_when_there_is_none_cancels_and_draws_on_ok() {
        let mut app = app_with_lines(&[100, 140]);
        app.run("path.create", json!({"anchors": [{"x": 100, "y": 300}, {"x": 300, "y": 300}, {"x": 300, "y": 400}]})).unwrap();
        let (paths, steps) = (count(&app), undo_steps(&app));
        // A click on each line: the dialog at the click's circle (radius 20), previewed.
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        assert!(is_open(&app), "{}", app.ui.status);
        let id = dialog_id(&app);
        assert!((read(&app, id, |f| f.number("radius")).unwrap() - 20.0).abs() < 1e-6);
        frame(&mut app);
        assert_eq!(count(&app), paths + 1, "previewed: {}", app.ui.status);
        assert_eq!(note(&app), None);
        // Lines 40 pt apart take no other radius: the note, nothing previewed, and OK off.
        set(&app, id, "radius", json!(25));
        frame(&mut app);
        assert_eq!(note(&app).as_deref(), Some(tool::NO_CIRCLE));
        assert_eq!(count(&app), paths);
        press_ok_while_off(&mut app);
        assert_eq!(count(&app), paths);
        // A radius outside the tool's range (as a control request can set it) is an error.
        for (key, bad) in [
            ("radius", json!(0)),
            ("radius", json!(-20)),
            ("radius", json!(2e6)),
            ("radius", json!(f64::MAX)),
            ("radius", json!(f64::MIN)),
            ("diameter", json!(0.01)),
            ("diameter", json!(2_000_002)),
        ] {
            set(&app, id, key, bad.clone());
            let diameter = read(&app, id, |f| f.number("diameter")).unwrap();
            assert!(diameter.is_finite(), "{bad}");
            assert_eq!(diameter.is_sign_negative(), bad.as_f64().unwrap().is_sign_negative(), "{bad}");
            frame(&mut app);
            assert_eq!(note(&app).as_deref(), Some(super::RADIUS_RANGE), "{bad}");
            press_ok_while_off(&mut app);
            assert_eq!(count(&app), paths, "{bad}");
        }
        // Each field updates the other. Back at a radius of 20, previewed again; Cancel draws nothing and leaves no
        // undo step.
        set(&app, id, "radius", json!(15));
        assert_eq!(read(&app, id, |f| f.number("diameter")), Some(30.0));
        set(&app, id, "diameter", json!(40));
        assert_eq!(read(&app, id, |f| f.number("radius")), Some(20.0));
        frame(&mut app);
        assert_eq!(count(&app), paths + 1);
        cancel(&app, id);
        frame(&mut app);
        assert!(!is_open(&app));
        assert_eq!((count(&app), undo_steps(&app)), (paths, steps));
        // The first line stays picked: a click on the second asks again, and OK draws the circle in
        // one undo step; the tool's radius stays.
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert!(press_ok(&mut app), "{}", app.ui.status);
        assert_eq!((count(&app), undo_steps(&app)), (paths + 1, steps + 1));
        let st = app.session.doc().unwrap();
        let b = st.doc.bounds_of(&[st.doc.layers[0].children().unwrap()[paths].id], false).unwrap();
        assert!((b.x0 - 130.0).abs() < 1e-3 && (b.y0 - 100.0).abs() < 1e-3 && (b.width() - 40.0).abs() < 1e-3, "{b:?}");
        assert_eq!(app.session.tool_options_of(tool::ID)["radius"], json!(tool::RADIUS));
        // Auto-Update Default: Shift in the L's corner asks at the tool's radius; Cancel keeps the
        // tool's radius, and OK with another radius draws that fillet and makes it the tool's.
        app.run("tool.setOption", json!({"tool": tool::ID, "key": "autoUpdateDefault", "value": true})).unwrap();
        click(&mut app, 150.0, 300.0, false);
        click(&mut app, 300.0, 350.0, true);
        let id = dialog_id(&app);
        assert_eq!(read(&app, id, |f| (f.number("diameter"), f.number("radius"))), (Some(2.0 * tool::RADIUS), Some(tool::RADIUS)));
        set(&app, id, "radius", json!(12));
        frame(&mut app);
        cancel(&app, id);
        frame(&mut app);
        assert_eq!(app.session.tool_options_of(tool::ID)["radius"], json!(tool::RADIUS));
        click(&mut app, 300.0, 350.0, true);
        let id = dialog_id(&app);
        set(&app, id, "diameter", json!(20));
        frame(&mut app);
        assert!(press_ok(&mut app), "{}", app.ui.status);
        assert_eq!((count(&app), undo_steps(&app)), (paths + 2, steps + 2));
        assert_eq!(app.session.tool_options_of(tool::ID)["radius"], json!(10.0));
    }

    #[test]
    fn the_radius_dialog_shows_both_ranges_until_the_diameter_is_corrected() {
        let mut panel = Panel::new(app_with_lines(&[100, 140]), crate::testing::picks::dialogs);
        panel.room(egui::vec2(800.0, 600.0));
        let paths = count(&panel.app());
        click(&mut panel.app(), 150.0, 100.0, false);
        click(&mut panel.app(), 200.0, 140.0, false);
        panel.frame();
        let id = dialog_id(&panel.app());
        assert_eq!(count(&panel.app()), paths + 1);

        let type_diameter = |panel: &mut Panel, text: &str| {
            panel.click_role("Diameter", Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(text);
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            panel.frame();
        };
        type_diameter(&mut panel, "2000002 pt");
        assert_eq!(read(&panel.app(), id, |f| f.number("diameter")), Some(2_000_002.0));
        assert_eq!(count(&panel.app()), paths);
        for reason in [super::DIAMETER_RANGE, super::RADIUS_RANGE].map(super::shown) {
            assert!(!panel.painted(&reason).is_empty(), "missing dialog note {reason}");
        }
        assert!(!panel.enabled("OK"));
        type_diameter(&mut panel, "40 pt");
        assert_eq!(read(&panel.app(), id, |f| f.number("diameter")), Some(40.0));
        assert_eq!(count(&panel.app()), paths + 1);
        assert!(panel.enabled("OK"));
    }

    #[test]
    fn another_document_or_a_segment_changed_after_the_click_gives_no_circle() {
        let mut app = app_with_lines(&[100, 140]);
        let paths = count(&app);
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert_eq!(note(&app), None);
        assert_eq!(count(&app), paths + 1);
        // Clicked in another document than the active one: no circle and OK off, until that one is
        // active again.
        let clicked = app.addon_dialogs.tangent_radius.as_ref().and_then(|o| o.doc);
        assert_eq!(clicked, Some(app.session.doc().unwrap().uid));
        let set_doc = |app: &mut VectorcraftApp, doc: Option<u64>| app.addon_dialogs.tangent_radius.as_mut().unwrap().doc = doc;
        set_doc(&mut app, clicked.map(|d| d + 1));
        frame(&mut app);
        assert_eq!(note(&app).as_deref(), Some(tool::NO_CIRCLE));
        assert_eq!(count(&app), paths);
        press_ok_while_off(&mut app);
        set_doc(&mut app, clicked);
        frame(&mut app);
        assert_eq!(note(&app), None);
        assert_eq!(count(&app), paths + 1);
        // The dialog holds a first segment the document no longer has (as when a control request
        // moves that line): no circle, nothing previewed, and OK refused.
        app.addon_dialogs.tangent_radius.as_mut().unwrap().click["first"] = json!([[100.0, 110.0], [100.0, 110.0], [300.0, 110.0], [300.0, 110.0]]);
        frame(&mut app);
        assert_eq!(note(&app).as_deref(), Some(tool::NO_CIRCLE));
        assert_eq!(count(&app), paths);
        press_ok_while_off(&mut app);
        assert_eq!(count(&app), paths);
    }

    #[test]
    fn a_canvas_made_infinite_while_the_dialog_is_open_takes_a_circle_past_the_standard_limit() {
        let mut app = app_with_lines(&[]);
        // Two lines at right angles, 100 pt inside the standard canvas's right edge and apart at the corner: a circle
        // of radius 60 that touches both reaches 20 pt past the edge.
        let x = vectorcraft_doc::MAX_COORD - 100.0;
        for (a, b) in [([x + 10.0, 100.0], [x + 95.0, 100.0]), ([x, 120.0], [x, 400.0])] {
            app.run("path.create", json!({"anchors": [{"x": a[0], "y": a[1]}, {"x": b[0], "y": b[1]}]})).unwrap();
        }
        app.session.select_tool(tool::ID, ViewInfo::default()).unwrap();
        let paths = count(&app);
        click(&mut app, x + 40.0, 100.0, false);
        click(&mut app, x, 140.0, true);
        assert!(is_open(&app), "{}", app.ui.status);
        let id = dialog_id(&app);
        set(&app, id, "radius", json!(60));
        frame(&mut app);
        assert_eq!(note(&app).as_deref(), Some(tool::NO_CIRCLE));
        assert_eq!(count(&app), paths);
        app.run("document.setup", json!({"canvas": "infinite"})).unwrap();
        frame(&mut app);
        assert_eq!(note(&app), None, "the circle is looked for again at the same radius");
        assert_eq!(count(&app), paths + 1);
    }

    #[test]
    fn a_canvas_made_standard_while_the_dialog_is_open_refuses_the_clicked_circle_past_its_limit() {
        let mut app = app_with_lines(&[]);
        app.run("document.setup", json!({"canvas": "infinite"})).unwrap();
        // The lines of the test above, on an infinite canvas: the click itself finds the circle that reaches past the
        // standard canvas's edge.
        let x = vectorcraft_doc::MAX_COORD - 100.0;
        for (a, b) in [([x + 10.0, 100.0], [x + 95.0, 100.0]), ([x, 120.0], [x, 400.0])] {
            app.run("path.create", json!({"anchors": [{"x": a[0], "y": a[1]}, {"x": b[0], "y": b[1]}]})).unwrap();
        }
        app.session.select_tool(tool::ID, ViewInfo::default()).unwrap();
        app.run("tool.setOption", json!({"tool": tool::ID, "key": "radius", "value": 60})).unwrap();
        click(&mut app, x + 40.0, 100.0, false);
        click(&mut app, x, 140.0, true);
        assert!(is_open(&app), "{}", app.ui.status);
        let id = dialog_id(&app);
        assert_eq!(read(&app, id, |f| f.number("radius")), Some(60.0));
        set(&app, id, "preview", json!(false));
        frame(&mut app);
        assert_eq!(note(&app), None);
        app.run("document.setup", json!({"canvas": "standard"})).unwrap();
        frame(&mut app);
        assert_eq!(note(&app).as_deref(), Some(tool::NO_CIRCLE));
        press_ok_while_off(&mut app);
    }

    #[test]
    fn a_failed_ok_keeps_the_preview_for_cancel() {
        let mut app = app_with_lines(&[100, 140]);
        let (paths, steps) = (count(&app), undo_steps(&app));
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert_eq!(count(&app), paths + 1);
        // The layer the preview started from is locked before OK, so OK's draw is refused and the dialog stays open.
        {
            let st = app.session.doc_mut().unwrap();
            let layer = st.doc.layers[0].id;
            let it = st.interaction.as_mut().unwrap();
            std::sync::Arc::make_mut(&mut it.doc).node_mut(layer).unwrap().locked = true;
        }
        let id = dialog_id(&app);
        assert!(confirm(&app, id), "OK is on");
        frame(&mut app);
        assert!(is_open(&app));
        assert!(app.session.in_interaction());
        // The dialog still owns the interaction: a radius with no circle there ends it.
        set(&app, id, "radius", json!(25));
        frame(&mut app);
        assert_eq!(note(&app).as_deref(), Some(tool::NO_CIRCLE));
        assert!(!app.session.in_interaction());
        // Cancel closes it with nothing drawn and no undo step.
        cancel(&app, id);
        frame(&mut app);
        assert!(!is_open(&app));
        assert!(!app.session.in_interaction());
        assert_eq!((count(&app), undo_steps(&app)), (paths, steps));
    }

    #[test]
    fn cancel_right_after_a_failed_ok_rolls_the_preview_back() {
        let mut app = app_with_lines(&[100, 140]);
        let (paths, steps) = (count(&app), undo_steps(&app));
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert_eq!(count(&app), paths + 1);
        {
            let st = app.session.doc_mut().unwrap();
            let layer = st.doc.layers[0].id;
            let it = st.interaction.as_mut().unwrap();
            std::sync::Arc::make_mut(&mut it.doc).node_mut(layer).unwrap().locked = true;
        }
        let id = dialog_id(&app);
        assert!(confirm(&app, id), "OK is on");
        frame(&mut app);
        assert!(is_open(&app));
        assert!(app.session.in_interaction());
        // Cancel is the next press after the refused OK, with no radius change or other frame in between.
        cancel(&app, id);
        frame(&mut app);
        assert!(!is_open(&app));
        assert!(!app.session.in_interaction());
        assert_eq!((count(&app), undo_steps(&app)), (paths, steps));
    }

    #[test]
    fn a_click_found_radius_outside_the_tool_range_can_be_drawn() {
        // Lines 2,400,000 pt apart: a click on each finds the circle of radius 1,200,000, past the
        // largest radius the tool takes.
        let mut app = app_with_lines(&[100, 2_400_100]);
        app.run("tool.setOption", json!({"tool": tool::ID, "key": "autoUpdateDefault", "value": true})).unwrap();
        let (paths, steps) = (count(&app), undo_steps(&app));
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 2_400_100.0, false);
        let id = dialog_id(&app);
        assert!((read(&app, id, |f| f.number("radius")).unwrap() - 1_200_000.0).abs() < 1e-3, "{}", app.ui.status);
        frame(&mut app);
        assert_eq!(note(&app), None);
        // OK draws it; the tool's radius stays, since the tool does not take that radius.
        assert!(press_ok(&mut app), "{}", app.ui.status);
        assert_eq!((count(&app), undo_steps(&app)), (paths + 1, steps + 1));
        assert_eq!(app.session.tool_options_of(tool::ID)["radius"], json!(tool::RADIUS));
    }

    #[test]
    fn a_second_click_replaces_the_open_dialog() {
        let mut app = app_with_lines(&[100, 140]);
        let (paths, steps) = (count(&app), undo_steps(&app));
        let open_ids = |app: &VectorcraftApp| app.dialogs().unwrap().with(|h| h.open_dialogs().iter().map(|d| d.id).collect::<Vec<_>>());
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert_eq!(count(&app), paths + 1);
        // The first line stays picked: another click on the second (as a control request can send while the dialog
        // is open) asks again in one dialog, previewing one circle.
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert_eq!(open_ids(&app).len(), 1);
        assert!(is_open(&app));
        assert_eq!(count(&app), paths + 1);
        // Cancel closes it and rolls its preview back, with no undo step.
        cancel(&app, dialog_id(&app));
        frame(&mut app);
        assert!(!is_open(&app));
        assert!(open_ids(&app).is_empty());
        assert_eq!((count(&app), undo_steps(&app)), (paths, steps));
        // Asked again, OK draws one circle in one undo step.
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert!(press_ok(&mut app), "{}", app.ui.status);
        assert_eq!((count(&app), undo_steps(&app)), (paths + 1, steps + 1));
    }

    #[test]
    fn a_switch_to_another_document_leaves_its_interaction_alone() {
        let mut app = app_with_lines(&[100, 140]);
        let paths = count(&app);
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert_eq!(count(&app), paths + 1);
        // Another document comes to the front (which rolls the preview back in the first) and starts an interaction
        // of its own before the dialog's next frame: the dialog leaves that interaction running.
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.begin_interaction("Other").unwrap();
        app.session.preview("path.create", &json!({"anchors": [{"x": 10, "y": 10}, {"x": 50, "y": 10}]})).unwrap();
        frame(&mut app);
        assert_eq!(note(&app).as_deref(), Some(tool::NO_CIRCLE));
        assert!(app.session.in_interaction());
        assert_eq!(count(&app), 1);
        // Cancel leaves it running too.
        cancel(&app, dialog_id(&app));
        frame(&mut app);
        assert!(!is_open(&app));
        assert!(app.session.in_interaction());
        assert_eq!(count(&app), 1);
    }

    #[test]
    fn a_circle_the_target_layer_cannot_take_shows_why_and_leaves_ok_off() {
        let mut app = app_with_lines(&[100, 140]);
        let paths = count(&app);
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        frame(&mut app);
        assert_eq!(note(&app), None);
        assert_eq!(count(&app), paths + 1);
        // A control request locks the only layer while the dialog is open: no layer takes the circle, nothing previews,
        // and OK is off.
        app.run("layer.setProps", json!({"locked": true})).unwrap();
        let steps = undo_steps(&app);
        frame(&mut app);
        assert!(note(&app).is_some_and(|n| n.contains("locked")), "{:?}", note(&app));
        press_ok_while_off(&mut app);
        assert_eq!((count(&app), undo_steps(&app)), (paths, steps));
        // Unlocked again at the same radius: previewed, and OK draws the circle.
        app.run("layer.setProps", json!({"locked": false})).unwrap();
        frame(&mut app);
        assert_eq!(note(&app), None);
        assert_eq!(count(&app), paths + 1);
        assert!(press_ok(&mut app), "{}", app.ui.status);
        assert_eq!(count(&app), paths + 1);
    }

    /// A control request that locks a touched path while the circle previews is an undo step of its own: Cancel, turning
    /// Preview off and OK keep the lock.
    #[test]
    fn a_path_locked_during_the_preview_stays_locked_however_the_dialog_ends() {
        for ending in ["Cancel", "Preview off", "OK"] {
            let mut app = app_with_lines(&[100, 140]);
            let touched = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
            let (paths, steps) = (count(&app), undo_steps(&app));
            click(&mut app, 150.0, 100.0, false);
            click(&mut app, 200.0, 140.0, false);
            let id = dialog_id(&app);
            frame(&mut app);
            assert_eq!(count(&app), paths + 1, "{ending}: {}", app.ui.status);

            app.run("object.setProps", json!({"ids": [touched.0], "locked": true})).unwrap();
            assert_eq!(undo_steps(&app), steps + 1, "{ending}: the lock is a step of its own");
            frame(&mut app);
            assert_eq!(count(&app), paths + 1, "{ending}: the circle previews again");
            let drawn = match ending {
                "Cancel" => {
                    cancel(&app, id);
                    frame(&mut app);
                    0
                }
                "Preview off" => {
                    set(&app, id, "preview", json!(false));
                    frame(&mut app);
                    0
                }
                _ => {
                    assert!(press_ok(&mut app), "{}", app.ui.status);
                    1
                }
            };
            assert!(app.session.doc().unwrap().doc.node(touched).unwrap().locked, "{ending} unlocked the path");
            assert_eq!((count(&app), undo_steps(&app)), (paths + drawn, steps + 1 + drawn), "{ending}");
            assert!(!app.session.in_interaction(), "{ending}");
        }
    }

    #[test]
    fn a_radius_that_is_not_a_number_is_refused_and_keeps_the_circle() {
        let mut app = app_with_lines(&[100, 140]);
        let paths = count(&app);
        click(&mut app, 150.0, 100.0, false);
        click(&mut app, 200.0, 140.0, false);
        let id = dialog_id(&app);
        let ctx = crate::addons::dialogs::tests::ctx(&app);
        let sizes = |app: &VectorcraftApp| read(app, id, |f| (f.number("diameter"), f.number("radius")));
        let opened = sizes(&app);
        for (key, bad) in [("radius", json!("x")), ("radius", Value::Null), ("diameter", json!("x")), ("diameter", Value::Null)] {
            assert!(app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, key, bad.clone())).is_err(), "{key} {bad}");
            frame(&mut app);
            assert_eq!(sizes(&app), opened, "{key} {bad}");
            assert_eq!(note(&app), None, "{bad}");
            assert_eq!(count(&app), paths + 1, "{bad}");
        }
    }
}
