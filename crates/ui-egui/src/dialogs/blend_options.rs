//! Object → Blend → Blend Options (also the Blend tool's double-click, Alt-click and toolbar
//! button): Spacing (Smooth Color, Specified Steps or Specified Distance) with its value and
//! Orientation (Align to Page or Align to Path), opened on the selected blend's options and
//! previewed live on it; OK keeps the preview as one undo step (`object.blend.options`). With no
//! blend selected it sets the options new blends start with.
//!
//! Object → Blend → Make (its menu item and shortcut, [`open_make`]) opens the same dialog on the
//! options the blend will get, previewing the blend of the selected objects live; OK makes it as
//! one undo step (`object.blend.make`) and keeps its spacing and orientation for new blends, and
//! Cancel makes nothing.
//!
//! Fields: `spacing` (`smooth` | `steps` | `distance`), `steps` (1..1000), `distance` (pt),
//! `orientation` (`page` | `path`), `preview`, and `__target` (`blend` or `defaults`, from
//! `object.blend.info`, or `make`).

use craft::behavior::IconId;
use craft::ui::choice::Segmented;
use std::sync::{Arc, Weak};

use craft::ui::contract::{Bind, Entry, Show as _};
use craft::ui::dialog::dialog_id;
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::LengthUnits;
use serde_json::{Value, json};
use vectorcraft_doc::live::{BlendOrientation, BlendSpacing};
use vectorcraft_doc::{NodeId, Selection};

use super::host::{HeldOptions, PreviewsOn as _, open_held_with, preview_canvas};
use super::preview::LivePreview; // PLAN: assumed path of wg.A20's `LivePreview`
use crate::VectorcraftApp;
use crate::canvas::general_lengths;

/// The dialog kind of Blend Options.
pub const KIND: &str = "blendOptions";

const CMD: &str = "object.blend.options";

/// The command whose menu item and shortcut open the dialog to make a blend.
pub const MAKE_CMD: &str = "object.blend.make";

/// The label of the undo step the live preview records.
const PREVIEW_LABEL: &str = "Blend Options";

/// The label of the undo step the preview of Make records.
const MAKE_LABEL: &str = "Make Blend";

/// Spacing modes: (value, label).
pub(crate) const SPACING: [(&str, &str); 3] = [("smooth", "Smooth Color"), ("steps", "Specified Steps"), ("distance", "Specified Distance")];

pub(crate) struct Open {
    opening: Arc<()>,
    document: (u64, u64),
    blends: Vec<NodeId>,
    preview: LivePreview,
    preview_selection: Option<Weak<Selection>>,
}

impl Open {
    fn selection_matches(&self, app: &VectorcraftApp) -> bool {
        self.blends == app.session.selected_blend_ids()
    }

    fn drawing_problem(&self, app: &VectorcraftApp) -> Option<&'static str> {
        let (uid, reverts) = self.document;
        match app.session.active() {
            Some(st) if (st.uid, st.reverts) == (uid, reverts) => None,
            Some(st) if st.uid == uid => Some(tl!("The document was reverted. Reopen this dialog to continue.")),
            _ => Some(tl!("Return to the original drawing to apply Blend Options.")),
        }
    }

    fn selection_snapshot(app: &VectorcraftApp) -> Option<&Arc<Selection>> {
        app.session.active().and_then(|st| st.interaction.as_ref().map(|it| &it.selection))
    }

    fn owns_preview(&self, app: &VectorcraftApp) -> bool {
        self.drawing_problem(app).is_none()
            && self.preview_selection.as_ref().zip(Self::selection_snapshot(app)).is_some_and(|(source, current)| {
                // An outside edit can rebase the marked preview onto a new selection snapshot.
                source.as_ptr() == Arc::as_ptr(current) || app.session.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog)
            })
    }

    fn take_preview(&mut self) -> LivePreview {
        self.preview_selection = None;
        std::mem::take(&mut self.preview)
    }

    fn later_selection<'a>(&self, app: &'a VectorcraftApp) -> Option<&'a Selection> {
        let st = app.session.active()?;
        let before = &st.interaction.as_ref()?.selection;
        (&st.selection != before.as_ref()).then_some(&st.selection)
    }

    fn cancel_preview(&mut self, app: &mut VectorcraftApp) {
        if self.owns_preview(app) {
            let selection = self.later_selection(app).cloned();
            self.take_preview().cancel(app);
            if let Some(selection) = selection {
                let _ = app.session.select(|_, current| *current = selection);
            }
        }
    }

    fn cancel(mut self, app: &mut VectorcraftApp) {
        self.cancel_preview(app);
    }
}

/// The open dialog of Make: the drawing it makes the blend in and the blend it previews there.
pub(crate) struct Making {
    opening: Arc<()>,
    document: (u64, u64),
    preview: LivePreview,
    /// The selection the last preview left (the previewed blend), so a selection made after it is told apart.
    shown: Option<Selection>,
}

impl Making {
    /// Rolls the preview back when the selection changed after it, keeping the new selection: the next preview and
    /// OK then blend the objects selected now.
    fn drop_moved_preview(&mut self, app: &mut VectorcraftApp) {
        let Some(shown) = self.shown.take() else { return };
        let Some(st) = app.session.active() else { return };
        let mut current = st.selection.clone();
        if current != shown {
            // The previewed blend goes with the preview: a selection holding it holds its original inputs instead.
            if current.objects.iter().any(|id| shown.objects.contains(id))
                && let Some(interaction) = &st.interaction
            {
                let mut objects: Vec<NodeId> = vec![];
                for id in &current.objects {
                    let keys: Vec<NodeId> = if shown.objects.contains(id) { interaction.selection.objects.clone() } else { vec![*id] };
                    for key in keys {
                        if !objects.contains(&key) {
                            objects.push(key);
                        }
                    }
                }
                current.set(objects);
            }
            std::mem::take(&mut self.preview).cancel(app);
            let _ = app.session.select(|_, selection| *selection = current);
        } else {
            self.shown = Some(shown);
        }
    }

    fn drawing_problem(&self, app: &VectorcraftApp) -> Option<&'static str> {
        let (uid, reverts) = self.document;
        match app.session.active() {
            Some(st) if (st.uid, st.reverts) == (uid, reverts) => None,
            Some(st) if st.uid == uid => Some(tl!("The document was reverted. Reopen this dialog to continue.")),
            _ => Some(tl!("Return to the original drawing to make the blend.")),
        }
    }

    fn cancel(mut self, app: &mut VectorcraftApp) {
        if self.drawing_problem(app).is_none() {
            self.drop_moved_preview(app);
            self.preview.cancel(app);
        }
    }
}

/// The spacing and orientation Make gives the blend of the selection: those of the first blend among the selected
/// roots in paint order, which takes the others in, else those new blends start with.
fn make_options(app: &VectorcraftApp) -> (BlendSpacing, BlendOrientation) {
    let blend = app.session.active().and_then(|st| {
        st.selection
            .in_paint_order(&st.doc)
            .into_iter()
            .filter(|id| {
                let ancestors = st.doc.ancestry(*id).unwrap_or_default();
                !ancestors[..ancestors.len().saturating_sub(1)].iter().any(|ancestor| st.selection.objects.contains(ancestor))
            })
            .find_map(|id| match &st.doc.node(id)?.kind {
                vectorcraft_doc::NodeKind::Blend { spec, .. } => Some((spec.spacing, spec.orientation)),
                _ => None,
            })
    });
    blend.unwrap_or_else(|| {
        let d = app.session.prefs.blend_options.unwrap_or_default();
        (d.spacing, d.orientation)
    })
}

/// Closes the state of an earlier Blend Options or Make dialog, rolling back its preview.
fn retire(app: &mut VectorcraftApp) {
    if let Some(retired) = app.object_dialogs.blend.take() {
        retired.cancel(app);
    }
    if let Some(retired) = app.object_dialogs.blend_make.take() {
        retired.cancel(app);
    }
}

/// Make's menu item and shortcut: Blend Options on the options the blend will get (those of a blend among the
/// selected objects, else those new blends start with), previewing the blend of the selection; OK makes it.
pub fn open_make(app: &mut VectorcraftApp) -> Result<Value, String> {
    retire(app);
    if app.session.active().is_none_or(|st| st.selection.objects.len() < 2) {
        return Err(tl!("Select at least two objects to blend.").into());
    }
    let (spacing, orientation) = make_options(app);
    let (mode, steps, distance) = match spacing {
        BlendSpacing::SmoothColor => ("smooth", 5, 10.0),
        BlendSpacing::Steps(n) => ("steps", i64::from(n), 10.0),
        BlendSpacing::Distance(d) => ("distance", 5, d),
    };
    let mut fields = DialogFields::new();
    fields.set("spacing", FieldValue::Text(mode.to_owned()));
    fields.set("steps", FieldValue::Int(steps));
    fields.set("distance", FieldValue::Number(distance));
    fields.set("orientation", FieldValue::Json(json!(if orientation == BlendOrientation::AlignToPath { "path" } else { "page" })));
    fields.set("__target", FieldValue::Text("make".into()));
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let lengths = general_lengths(app);
    let document = app.session.active().map(|st| (st.uid, st.reverts)).ok_or("no document")?;
    let canvas = preview_canvas(app);
    let opening = Arc::new(());
    let cancelled = Arc::clone(&opening);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| dialog(true, lengths, canvas).values(Bind::bound(fields)));
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(move |app| {
        if app.object_dialogs.blend_make.as_ref().is_some_and(|open| Arc::ptr_eq(&open.opening, &cancelled))
            && let Some(open) = app.object_dialogs.blend_make.take()
        {
            open.cancel(app);
        }
    });
    if open_held_with(app, dialog, ok, HeldOptions { cancel: Some(cancel), ..Default::default() }).is_none() {
        return Err("no window".into());
    }
    app.object_dialogs.blend_make = Some(Making { opening, document, preview: LivePreview::default(), shown: None });
    Ok(Value::Null)
}

/// `object.blend.make` parameters from the fields: every option, since the new blend takes them all.
fn make_params(fields: &DialogFields) -> Value {
    let mut p = json!({ "orientation": orientation(fields) });
    match fields.text("spacing").unwrap_or_default() {
        "steps" => p["steps"] = json!(fields.int("steps").unwrap_or(5).clamp(1, 1000)),
        "distance" => p["distance"] = json!(fields.number("distance").unwrap_or(10.0)),
        _ => p["smooth"] = json!(true),
    }
    p
}

/// Runs the live preview of Make's dialog while its Preview box is on.
fn pump_make(app: &mut VectorcraftApp) {
    let Some(mut open) = app.object_dialogs.blend_make.take() else { return };
    if open.drawing_problem(app).is_none() {
        let state = app
            .dialogs()
            .and_then(|d| d.with(|host| host.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| (d.is_previewing(), make_params(d.fields())))));
        if let Some((previewing, p)) = state {
            open.drop_moved_preview(app);
            // The answer is not used: a refused preview is reported on the status line.
            if open.preview.run(app, previewing, MAKE_LABEL, MAKE_CMD, &p).is_some() {
                open.shown = app.session.active().map(|st| st.selection.clone());
            } else if !previewing {
                open.shown = None;
            }
            open.preview.keep_outside_edits(app);
        }
    }
    app.object_dialogs.blend_make = Some(open);
}

/// OK of Make: keeps the previewed blend as one undo step (or makes it, with Preview off), then keeps its spacing
/// and orientation as the options new blends start with. A refusal keeps the dialog open.
fn ok_make(app: &mut VectorcraftApp, result: &ParamResult) -> Result<(), String> {
    let mut open = app.object_dialogs.blend_make.take().ok_or("Blend Options is no longer open")?;
    if let Some(reason) = open.drawing_problem(app) {
        app.object_dialogs.blend_make = Some(open);
        return Err(reason.to_owned());
    }
    open.drop_moved_preview(app);
    let Making { opening, document, preview, .. } = open;
    let p = make_params(&result.fields);
    if let Err(e) = preview.commit(app, MAKE_CMD, p.clone()) {
        // The attempt ended the preview; the next frame starts a new one over the same values.
        app.object_dialogs.blend_make = Some(Making { opening, document, preview: LivePreview::default(), shown: None });
        return Err(e);
    }
    let mut defaults = p;
    defaults["defaults"] = json!(true);
    app.run(CMD, defaults).map(|_| ())
}

/// Open Blend Options on the selected blend's options (else those new blends start with).
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    retire(app);
    let mut info = app.session.execute("object.blend.info", &json!({})).map_err(|e| e.to_string())?;
    let target = info["target"].as_str().unwrap_or("defaults").to_owned();
    let Some(o) = info.as_object_mut() else { return Err("no blend options".into()) };
    o.retain(|k, _| matches!(k.as_str(), "spacing" | "steps" | "distance" | "orientation"));
    let mut fields = DialogFields::new();
    fields.set("spacing", FieldValue::Text(o.get("spacing").and_then(Value::as_str).unwrap_or("smooth").to_owned()));
    fields.set("steps", FieldValue::Int(o.get("steps").and_then(Value::as_f64).map_or(5, |n| n.round() as i64)));
    fields.set("distance", FieldValue::Number(o.get("distance").and_then(Value::as_f64).unwrap_or(10.0)));
    fields.set("orientation", FieldValue::Json(o.get("orientation").cloned().unwrap_or_else(|| json!("page"))));
    fields.set("__opened", FieldValue::Json(Value::Object(o.clone())));
    fields.set("__target", FieldValue::Text(target.clone()));
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let lengths = general_lengths(app);
    // Only a blend previews: the defaults target has nothing on the canvas to show.
    let on_blend = target == "blend";
    let opening = Arc::new(());
    let cancelled = Arc::clone(&opening);
    let document = app.session.active().map(|st| (st.uid, st.reverts));
    let canvas = preview_canvas(app);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| dialog(on_blend, lengths, canvas).values(Bind::bound(fields)));
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(move |app| {
        if app.object_dialogs.blend.as_ref().is_some_and(|open| Arc::ptr_eq(&open.opening, &cancelled))
            && let Some(open) = app.object_dialogs.blend.take()
        {
            open.cancel(app);
        }
    });
    if open_held_with(app, dialog, ok, HeldOptions { cancel: Some(cancel), ..Default::default() }).is_none() {
        return Err("no window".into());
    }
    if on_blend && let Some(document) = document {
        app.object_dialogs.blend =
            Some(Open { opening, document, blends: app.session.selected_blend_ids(), preview: LivePreview::default(), preview_selection: None });
    }
    Ok(Value::Null)
}

/// The dialog over its rows; Steps shows (disabled for Smooth Color) with the two modes that have a count of steps.
/// It previews a blend on `canvas`.
fn dialog<'a>(on_blend: bool, lengths: LengthUnits, canvas: Option<egui::Id>) -> ParamDialog<'a> {
    let spacing = SPACING.iter().map(|(value, label)| ((*value).to_owned(), tl!(label).into())).collect();
    let params = vec![
        Param::new("spacing", tl!("Spacing:"), ParamKind::choice(spacing, None)),
        Param::new("steps", tl!("Steps"), ParamKind::int(Some(1), Some(1000), 5))
            .enabled_when("spacing", "steps")
            .visible_when_in("spacing", ["smooth", "steps"]),
        Param::number("distance", tl!("Distance"), 10.0, 1.0, 3).length(lengths).bounds(Some(0.001), None).visible_when("spacing", "distance"),
        Param::custom("orientation", tl!("Orientation:"), orientation_row),
    ];
    ParamDialog::new(KIND, tl!("Blend Options"), params).previews_on(on_blend, canvas)
}

/// The orientation the fields hold: `page` unless it is `path`.
fn orientation(fields: &DialogFields) -> &'static str {
    if matches!(fields.get("orientation"), Some(FieldValue::Json(Value::String(s))) if s == "path") { "path" } else { "page" }
}

/// The Align to Page / Align to Path buttons.
fn orientation_row(ui: &mut egui::Ui, fields: &mut DialogFields, _cx: &mut CustomContext) -> egui::Response {
    let entries = [
        Entry::new("page", tl!("Align to Page")).icon(IconId::new("dc-blend-align-page")),
        Entry::new("path", tl!("Align to Path")).icon(IconId::new("dc-blend-align-path")),
    ];
    let shown = orientation(fields);
    let mut value = shown;
    let response = Segmented::new(tl!("Orientation:"), Bind::bound(&mut value), &entries).show(ui).response;
    if value != shown {
        fields.set("orientation", FieldValue::Json(json!(value)));
    }
    response
}

/// `object.blend.options` parameters from the fields differing from the values the dialog opened with,
/// so each selected blend keeps its own values for the rest. Spacing and its count go together.
fn params(fields: &DialogFields) -> Value {
    let opened = |k: &str| match fields.get("__opened") {
        Some(FieldValue::Json(o)) => o.get(k).cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let mode = fields.text("spacing").unwrap_or_default();
    let count = match mode {
        "steps" => Some(("steps", fields.int("steps").unwrap_or(5).clamp(1, 1000) as f64)),
        "distance" => Some(("distance", fields.number("distance").unwrap_or(10.0))),
        _ => None,
    };
    let mut p = json!({});
    if opened("spacing") != json!(mode) || count.is_some_and(|(k, v)| opened(k).as_f64() != Some(v)) {
        p["spacing"] = json!(mode);
        if let Some((k, v)) = count {
            p[k] = json!(v);
        }
    }
    let orientation = orientation(fields);
    if opened("orientation") != json!(orientation) {
        p["orientation"] = json!(orientation);
    }
    p
}

/// Runs the live preview of the open dialog while its Preview box is on.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    pump_make(app);
    let Some(mut open) = app.object_dialogs.blend.take() else { return };
    let state = app
        .dialogs()
        .and_then(|d| d.with(|host| host.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| (d.is_previewing(), params(d.fields())))));
    let owns_preview = open.owns_preview(app);
    if let Some((previewing, p)) = state
        && open.drawing_problem(app).is_none()
        && (!app.session.in_interaction() || owns_preview)
    {
        if !owns_preview {
            open.take_preview();
        } else if open.later_selection(app).is_some() {
            // The next preview must start from the user's current selection.
            open.cancel_preview(app);
        }
        // Only the blends that supplied the opening values can preview this draft.
        let on = previewing && open.selection_matches(app);
        let ran = open.preview.run(app, on, PREVIEW_LABEL, CMD, &p).is_some();
        open.preview.keep_outside_edits(app);
        if !on {
            open.preview_selection = None;
        } else if ran {
            open.preview_selection = Open::selection_snapshot(app).map(Arc::downgrade);
        }
    }
    app.object_dialogs.blend = Some(open);
}

/// OK: keeps the preview as one undo step on a blend; sets the defaults otherwise.
fn ok(app: &mut VectorcraftApp, result: &ParamResult) -> Result<(), String> {
    if result.fields.text("__target") == Some("make") {
        return ok_make(app, result);
    }
    let on_blend = result.fields.text("__target") == Some("blend");
    if on_blend {
        let open = app.object_dialogs.blend.as_ref().ok_or("Blend Options is no longer open")?;
        if let Some(reason) = open.drawing_problem(app) {
            return Err(reason.to_owned());
        }
        if app.session.in_interaction() && !open.owns_preview(app) {
            return Err(tl!("Finish the current edit before applying Blend Options.").into());
        }
        if !open.selection_matches(app) {
            return Err(tl!("Select the original blends before applying these options.").into());
        }
    } else if app.session.has_selected_blend() {
        return Err(tl!("Deselect any selected blends before applying the options for new blends.").into());
    }
    let p = params(&result.fields);
    if !on_blend {
        return app.run(CMD, p).map(|_| ());
    }
    let mut open = app.object_dialogs.blend.take().ok_or("Blend Options is no longer open")?;
    if open.later_selection(app).is_some() {
        open.cancel_preview(app);
    }
    let owned = open.owns_preview(app);
    let preview = open.take_preview();
    let preview = if owned { preview } else { LivePreview::default() };
    preview.commit(app, CMD, p).map(|_| ()).inspect_err(|_| {
        // The dialog stays open on the refusal and can start a new preview.
        app.object_dialogs.blend = Some(open);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::ui::dialog::DialogHost;
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::live::{BlendOrientation, BlendSpacing};
    use vectorcraft_engine::Session;

    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app = crate::testing::windowed(app); // PLAN: assumed path of sh.SH4
        app
    }

    /// One app frame: the dialog pump runs and the dialogs draw, so an accepted OK closes its dialog.
    fn frame(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        crate::testing::app_frame(app, &ctx, egui::RawInput::default());
    }

    fn with<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
        app.dialogs().unwrap().with(f)
    }

    fn fields(app: &VectorcraftApp) -> DialogFields {
        with(app, |h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.fields().clone())).expect("Blend Options is open")
    }

    fn is_open(app: &VectorcraftApp) -> bool {
        with(app, |h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).is_some())
    }

    fn set(app: &VectorcraftApp, key: &str, value: Value) {
        let ctx = app.ui_ctx.clone().unwrap();
        with(app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
    }

    /// Presses OK; the pump then runs the held answer.
    fn confirm(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        with(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND)));
        frame(app);
        frame(app);
    }

    fn cancel(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        with(app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
        frame(app);
    }

    fn spec(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::BlendSpec {
        match &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
            NodeKind::Blend { spec, .. } => (**spec).clone(),
            _ => panic!("not a blend"),
        }
    }

    fn app_with_smooth_blend() -> (VectorcraftApp, u64) {
        let mut app = app();
        let id = add_blend_drawing(&mut app);
        (app, id)
    }

    fn add_blend_drawing(app: &mut VectorcraftApp) -> u64 {
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        for x in [0, 200] {
            app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap()
    }

    /// The spacing of every blend in the active drawing.
    fn blends(app: &VectorcraftApp) -> Vec<BlendSpacing> {
        let mut found = vec![];
        app.session.doc().unwrap().doc.walk(|n| {
            if let NodeKind::Blend { spec, .. } = &n.kind {
                found.push(spec.spacing);
            }
        });
        found
    }

    /// A drawing with two rectangles selected.
    fn app_with_two_objects() -> VectorcraftApp {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        for x in [0, 200] {
            app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app
    }

    #[test]
    fn make_from_the_menu_previews_the_blend_and_ok_makes_it_as_one_step() {
        let mut app = app_with_two_objects();
        let undo = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        assert!(is_open(&app), "Make opens Blend Options");
        assert_eq!(fields(&app).text("__target"), Some("make"));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(4));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Steps(4)], "the blend previews with the dialog's options");
        set(&app, "steps", json!(9));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Steps(9)], "a changed value replaces the previewed blend");

        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(blends(&app), [BlendSpacing::Steps(9)]);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.prefs.blend_options.unwrap().spacing, BlendSpacing::Steps(9), "new blends start with the options chosen");
    }

    #[test]
    fn cancelling_make_leaves_the_drawing_and_history_as_they_were() {
        let mut app = app_with_two_objects();
        let undo = app.session.doc().unwrap().history.undo.len();
        let defaults = app.session.prefs.blend_options;
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        set(&app, "spacing", json!("distance"));
        set(&app, "distance", json!(30));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Distance(30.0)]);

        cancel(&mut app);
        assert!(!is_open(&app));
        assert!(blends(&app).is_empty(), "Cancel makes no blend");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "Cancel records no undo step");
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().selection.objects.len(), 2, "the two objects stay selected");
        assert_eq!(app.session.prefs.blend_options, defaults);
    }

    #[test]
    fn make_preview_and_cancel_keep_an_outside_rectangle() {
        let mut app = app_with_two_objects();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(4));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Steps(4)]);

        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        frame(&mut app);
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_some(), "the next preview keeps the outside edit");
        cancel(&mut app);
        assert!(!is_open(&app));
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_some(), "Cancel keeps the outside edit");
        assert!(blends(&app).is_empty(), "Cancel leaves no preview blend");
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_none(), "the rectangle has its own undo step");
    }

    #[test]
    fn make_with_preview_off_shows_nothing_until_ok() {
        let mut app = app_with_two_objects();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        set(&app, "preview", json!(false));
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        assert!(blends(&app).is_empty(), "nothing previews with Preview off");
        confirm(&mut app);
        assert_eq!(blends(&app).len(), 1);
        let id = app.session.selected_blend_ids()[0];
        assert_eq!(spec(&app, id.0).orientation, BlendOrientation::AlignToPath);
    }

    #[test]
    fn make_on_two_blends_opens_on_the_options_the_command_would_keep() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let mut made = vec![];
        for (y, options) in [(0, json!({"steps": 3})), (100, json!({"distance": 12, "orientation": "path"}))] {
            let ids: Vec<Value> =
                [0, 200].map(|x| app.run("shape.rectangle", json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap()["id"].clone()).into();
            app.run("select.set", json!({ "ids": ids })).unwrap();
            made.push(app.run(MAKE_CMD, options).unwrap()["id"].clone());
        }
        // Selected front one first: the command still takes the options of the first blend in paint order.
        app.run("select.set", json!({"ids": [made[1], made[0]]})).unwrap();
        app.run(MAKE_CMD, json!({})).unwrap();
        let expected = blends(&app);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(expected.len(), 1);

        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(blends(&app), expected, "OK without changes makes the blend the command makes");
    }

    #[test]
    fn make_ignores_options_of_a_blend_inside_a_selected_group() {
        let mut app = app_with_two_objects();
        let blend = app.run(MAKE_CMD, json!({"steps": 3})).unwrap()["id"].clone();
        let group = app.run("object.group", json!({})).unwrap()["id"].clone();
        let other = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [group, blend, other]})).unwrap();
        app.run(MAKE_CMD, json!({})).unwrap();
        let expected = blends(&app);
        app.run("edit.undo", json!({})).unwrap();

        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        assert!(is_open(&app));
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(blends(&app), expected, "the selected roots supply the same options as the command");
    }

    #[test]
    fn a_selection_made_after_the_make_preview_is_kept_and_blended_instead() {
        let mut app = app_with_two_objects();
        let undo = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(4));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Steps(4)]);

        app.run("select.none", json!({})).unwrap();
        frame(&mut app);
        assert!(blends(&app).is_empty(), "the preview of the old selection is rolled back");
        assert!(app.session.active().unwrap().selection.objects.is_empty(), "Deselect stays in effect");
        confirm(&mut app);
        assert!(is_open(&app), "OK has nothing to blend");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);

        cancel(&mut app);
        assert!(!is_open(&app));
        assert!(blends(&app).is_empty());
        assert!(app.session.active().unwrap().selection.objects.is_empty(), "Cancel keeps the later selection");
        assert!(!app.session.in_interaction());
    }

    #[test]
    fn selecting_the_previewed_blend_with_another_object_blends_its_keys_and_that_object() {
        let mut app = app_with_two_objects();
        let pair: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
        let third = app.run("shape.rectangle", json!({"x": 100, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({ "ids": pair })).unwrap();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        frame(&mut app);
        let previewed = app.session.selected_blend_ids();
        assert_eq!(previewed.len(), 1, "the blend of two previews and is selected");

        // A canvas selection can include the temporary blend that outside commands cannot address.
        app.session.select(|_, selection| selection.set([previewed[0], NodeId(third)])).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        let made = app.session.selected_blend_ids();
        let keys = match &app.session.doc().unwrap().doc.node(made[0]).unwrap().kind {
            NodeKind::Blend { children, .. } => children.len(),
            _ => panic!("not a blend"),
        };
        assert_eq!((blends(&app).len(), keys), (1, 3), "one blend of the two keys and the third object");
    }

    #[test]
    fn selecting_the_previewed_blend_with_another_object_restores_an_existing_blend_input() {
        let mut app = app_with_two_objects();
        let mut expected: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
        let original = app.run("object.blend.make", json!({"steps": 3})).unwrap()["id"].as_u64().unwrap();
        let second = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let third = app.run("shape.rectangle", json!({"x": 100, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        expected.extend([second, third]);
        app.run("select.set", json!({"ids": [original, second]})).unwrap();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        assert!(is_open(&app));
        frame(&mut app);
        let previewed = app.session.selected_blend_ids();
        assert_eq!(previewed.len(), 1, "the blend of the original blend and the second object previews and is selected");

        // A canvas selection can include the temporary blend that outside commands cannot address.
        app.session.select(|_, selection| selection.set([previewed[0], NodeId(third)])).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(blends(&app).len(), 1, "no empty blend is left behind");
        let made = app.session.selected_blend_ids();
        assert_eq!(made.len(), 1);
        let keys: Vec<u64> = match &app.session.doc().unwrap().doc.node(made[0]).unwrap().kind {
            NodeKind::Blend { children, .. } => children.iter().map(|child| child.id.0).collect(),
            _ => panic!("not a blend"),
        };
        assert_eq!(keys, expected, "one blend holds the original two keys, the second object and the third object");
    }

    #[test]
    fn make_needs_two_objects_and_the_command_itself_opens_no_dialog() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        assert!(!is_open(&app), "one object gives no dialog");

        app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run(MAKE_CMD, json!({"steps": 3})).unwrap();
        assert!(!is_open(&app), "a script's Make runs without the dialog");
        assert_eq!(blends(&app), [BlendSpacing::Steps(3)]);
    }

    #[test]
    fn opening_blend_defaults_does_not_edit_a_later_selected_blend() {
        let (mut app, id) = app_with_smooth_blend();
        app.run("select.none", json!({})).unwrap();
        app.run("ui.blendOptions", json!({})).unwrap();
        assert_eq!(fields(&app).text("__target"), Some("defaults"));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        app.run("select.set", json!({"ids": [id]})).unwrap();

        let undo = app.session.active().unwrap().history.undo.len();
        confirm(&mut app);
        assert_eq!(spec(&app, id).spacing, BlendSpacing::SmoothColor, "a newly selected blend keeps its spacing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(is_open(&app));

        app.run("select.none", json!({})).unwrap();
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(app.session.prefs.blend_options.unwrap().spacing, BlendSpacing::Steps(7));
    }

    #[test]
    fn opening_blend_options_for_a_selection_does_not_write_defaults() {
        let (mut app, id) = app_with_smooth_blend();
        let defaults = app.session.prefs.blend_options;
        app.run("ui.blendOptions", json!({})).unwrap();
        assert_eq!(fields(&app).text("__target"), Some("blend"));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        app.run("select.none", json!({})).unwrap();

        frame(&mut app);
        assert_eq!(app.session.prefs.blend_options, defaults, "the blend preview leaves new-blend defaults intact");
        assert!(!app.session.in_interaction());
        confirm(&mut app);
        assert_eq!(app.session.prefs.blend_options, defaults);
        assert!(is_open(&app));

        app.run("select.set", json!({"ids": [id]})).unwrap();
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(spec(&app, id).spacing, BlendSpacing::Steps(7));
    }

    #[test]
    fn opens_on_the_blend_previews_and_keeps_smooth_color() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let id = app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap();
        // The menu item opens the dialog on the blend's own options.
        crate::menus::invoke(&mut app, CMD, json!({}));
        assert!(is_open(&app));
        frame(&mut app);
        assert_eq!(fields(&app).text("spacing"), Some("smooth"));
        // OK without changes keeps Smooth Color (it used to become 5 steps).
        confirm(&mut app);
        assert_eq!(spec(&app, id).spacing, BlendSpacing::SmoothColor);
        // Specified Steps and Align to Path preview on the blend; Cancel rolls them back.
        app.run("ui.blendOptions", json!({})).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(3));
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        assert_eq!(spec(&app, id).spacing, BlendSpacing::Steps(3), "previewed");
        cancel(&mut app);
        assert_eq!(spec(&app, id).spacing, BlendSpacing::SmoothColor);
        // OK keeps them as one undo step.
        app.run("ui.blendOptions", json!({})).unwrap();
        set(&app, "spacing", json!("distance"));
        set(&app, "distance", json!(25));
        frame(&mut app);
        let depth = app.session.doc().unwrap().history.undo.len();
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(spec(&app, id).spacing, BlendSpacing::Distance(25.0));
        assert_eq!(app.session.doc().unwrap().history.undo.len(), depth + 1);
    }

    #[test]
    fn blend_options_preview_and_cancel_keep_an_outside_rectangle() {
        let (mut app, blend) = app_with_smooth_blend();
        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));

        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        frame(&mut app);
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_some(), "the next preview keeps the outside edit");
        cancel(&mut app);
        assert!(!is_open(&app));
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_some(), "Cancel keeps the outside edit");
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor, "Cancel leaves no previewed options");
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_none(), "the rectangle has its own undo step");
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor);
    }

    #[test]
    fn on_several_blends_ok_sets_only_the_fields_changed() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let blend = |app: &mut VectorcraftApp, y: f64, options: Value| {
            let ids: Vec<Value> =
                [0.0, 200.0].map(|x| app.run("shape.rectangle", json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap()["id"].clone()).into();
            app.run("select.set", json!({ "ids": ids })).unwrap();
            app.run("object.blend.make", options).unwrap()["id"].as_u64().unwrap()
        };
        let a = blend(&mut app, 0.0, json!({"spacing": "steps", "steps": 3}));
        let b = blend(&mut app, 100.0, json!({"spacing": "distance", "distance": 12, "orientation": "path"}));
        let both = |app: &VectorcraftApp| {
            let (sa, sb) = (spec(app, a), spec(app, b));
            ((sa.spacing, sa.orientation), (sb.spacing, sb.orientation))
        };
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        // The dialog shows the first blend's options; changing only the orientation leaves each
        // blend's spacing as it was.
        app.run("ui.blendOptions", json!({})).unwrap();
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        confirm(&mut app);
        let path = BlendOrientation::AlignToPath;
        assert_eq!(both(&app), ((BlendSpacing::Steps(3), path), (BlendSpacing::Distance(12.0), path)));
        // Changing only the step count gives both blends that count and keeps their orientation.
        app.run("object.blend.options", json!({"id": b, "orientation": "page"})).unwrap();
        app.run("ui.blendOptions", json!({})).unwrap();
        set(&app, "steps", json!(8));
        frame(&mut app);
        confirm(&mut app);
        assert_eq!(both(&app), ((BlendSpacing::Steps(8), path), (BlendSpacing::Steps(8), BlendOrientation::AlignToPage)));
        // An orientation set back to the opened value sends nothing: each blend keeps its own.
        app.run("ui.blendOptions", json!({})).unwrap();
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        confirm(&mut app);
        assert_eq!(both(&app), ((BlendSpacing::Steps(8), path), (BlendSpacing::Steps(8), BlendOrientation::AlignToPage)));
        // OK without changes changes nothing and records no undo step.
        let depth = app.session.doc().unwrap().history.undo.len();
        app.run("ui.blendOptions", json!({})).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), depth);
    }

    #[test]
    fn with_nothing_selected_it_sets_what_new_blends_start_with() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("ui.blendOptions", json!({})).unwrap();
        assert_eq!(fields(&app).text("__target"), Some("defaults"));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        confirm(&mut app);
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let id = app.run("object.blend.make", json!({})).unwrap()["id"].as_u64().unwrap();
        let s = spec(&app, id);
        assert_eq!((s.spacing, s.orientation), (BlendSpacing::Steps(7), BlendOrientation::AlignToPath));
    }

    #[test]
    fn blend_step_count_keeps_a_live_keyboard_edit() {
        use craft::ui::testing::Fixture;
        use std::cell::RefCell;
        use std::rc::Rc;

        let (mut app, blend) = app_with_smooth_blend();
        app.run("object.blend.options", json!({"id": blend, "spacing": "steps", "steps": 7})).unwrap();
        let app = Rc::new(RefCell::new(app));
        let shown = app.clone();
        let mut fixture = Fixture::new(move |ui| {
            let mut app = shown.borrow_mut();
            let dialogs = app.dialogs().unwrap();
            dialogs.with(|host| host.run(ui));
            super::super::host::pump(&mut app, ui.ctx());
        });
        fixture.room(egui::vec2(880.0, 720.0));
        {
            let mut app = app.borrow_mut();
            app.ui_ctx = Some(fixture.ctx().clone());
            open(&mut app).unwrap();
        }
        fixture.settle();
        assert_eq!(fields(&app.borrow()).int("steps"), Some(7), "the dialog opens with the blend's existing step count");
        let steps = fixture.by_label("Steps").expect("the enabled Steps field");
        fixture.click(&steps).key(egui::Key::A, egui::Modifiers::COMMAND).type_text("9").key(egui::Key::Tab, egui::Modifiers::NONE).settle();
        {
            let mut app = app.borrow_mut();
            assert_eq!(fields(&app).int("steps"), Some(9), "the hosted form keeps its keyboard edit");
            confirm(&mut app);
            assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(9));
        }
    }

    #[test]
    fn blend_options_preview_and_cancel_leave_another_drawings_blend_alone() {
        let (mut app, original) = app_with_smooth_blend();
        let second = add_blend_drawing(&mut app);
        app.run("document.activate", json!({"index": 0})).unwrap();
        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, original).spacing, BlendSpacing::Steps(7));

        app.run("document.activate", json!({"index": 1})).unwrap();
        frame(&mut app);
        assert_eq!(spec(&app, second).spacing, BlendSpacing::SmoothColor);
        confirm(&mut app);
        assert!(is_open(&app));
        assert_eq!(spec(&app, second).spacing, BlendSpacing::SmoothColor);

        app.session.begin_interaction("An independent blend edit").unwrap();
        app.session.preview(CMD, &json!({"id": second, "steps": 11})).unwrap();
        cancel(&mut app);
        assert!(app.session.in_interaction());
        assert_eq!(spec(&app, second).spacing, BlendSpacing::Steps(11));
    }

    #[test]
    fn blend_options_does_not_apply_to_art_restored_by_revert() {
        let (mut app, blend) = app_with_smooth_blend();
        let dir = vectorcraft_testkit::TempDir::new("blend-options-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run(CMD, json!({"id": blend, "steps": 4})).unwrap();
        open(&mut app).unwrap();
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [blend]})).unwrap();
        frame(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor);
        let undo = app.session.active().unwrap().history.undo.len();
        confirm(&mut app);
        assert!(is_open(&app));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);

        cancel(&mut app);
        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        confirm(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));
    }

    #[test]
    fn deselect_after_blend_preview_stays_in_effect() {
        let (mut app, blend) = app_with_smooth_blend();
        let undo = app.session.active().unwrap().history.undo.len();
        let defaults = app.session.prefs.blend_options;
        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));

        app.run("select.none", json!({})).unwrap();
        frame(&mut app);
        assert!(app.session.active().unwrap().selection.objects.is_empty(), "rolling back the preview preserves Deselect");
        frame(&mut app);
        assert!(!app.session.in_interaction());
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor);
        confirm(&mut app);
        assert!(is_open(&app), "OK waits for a selected blend");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert_eq!(app.session.prefs.blend_options, defaults);

        app.run("select.set", json!({"ids": [blend]})).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    #[test]
    fn cancel_keeps_a_selection_made_after_blend_preview() {
        let (mut app, blend) = app_with_smooth_blend();
        let path = app.run("shape.rectangle", json!({"x": 90, "y": 90, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [blend]})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));

        app.run("select.set", json!({"ids": [path]})).unwrap();
        cancel(&mut app);
        assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(path)]);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(!app.session.in_interaction());
    }

    #[test]
    fn blend_options_do_not_transfer_to_another_blend_in_the_same_drawing() {
        let (mut app, original) = app_with_smooth_blend();
        let ends = [35, 235].map(|x| app.run("shape.rectangle", json!({"x": x, "y": 120, "width": 20, "height": 20})).unwrap()["id"].clone());
        app.run("select.set", json!({"ids": ends})).unwrap();
        let other = app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();

        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, original).spacing, BlendSpacing::Steps(7));

        app.run("select.set", json!({"ids": [other]})).unwrap();
        frame(&mut app);
        frame(&mut app);
        assert_eq!(spec(&app, original).spacing, BlendSpacing::SmoothColor);
        assert_eq!(spec(&app, other).spacing, BlendSpacing::SmoothColor, "the old form does not preview another blend");
        assert!(!app.session.in_interaction());
        confirm(&mut app);
        assert!(is_open(&app), "OK waits for the blends that opened the form");
        assert_eq!(app.session.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(other)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);

        app.run("select.set", json!({"ids": [original]})).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(spec(&app, original).spacing, BlendSpacing::Steps(7));
        assert_eq!(spec(&app, other).spacing, BlendSpacing::SmoothColor);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }
}
