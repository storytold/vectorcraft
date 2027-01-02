//! Object → Blend → Blend Options (also the Blend tool's double-click, Alt-click and toolbar
//! button): Spacing (Smooth Color, Specified Steps or Specified Distance) with its value and
//! Orientation (Align to Page or Align to Path), opened on the selected blend's options and
//! previewed live on it; OK keeps the preview as one undo step (`object.blend.options`). With no
//! blend selected it sets the options new blends start with, and Reset puts their defaults in the fields.
//!
//! Object → Blend → Make (its menu item and shortcut, [`open_make`]) opens the same dialog on the
//! options the blend will get, previewing the blend of the selected objects live; OK makes it as
//! one undo step (`object.blend.make`) and keeps its spacing and orientation for new blends, and
//! Cancel makes nothing.
//!
//! Fields: `spacing` (`smooth` | `steps` | `distance`), `steps` (1..1000), `distance` (pt),
//! `orientation` (`page` | `path`), `preview`, and `__target` (`blend` or `defaults`, from
//! `object.blend.info`, or `make`). A field in which the selected blends differ opens without a
//! value, and each blend keeps its own value until one is set.

use craft::behavior::{IconId, Mixed};
use craft::ui::choice::Segmented;
use std::collections::HashSet;
use std::mem::discriminant;
use std::sync::{Arc, Weak};

use craft::ui::contract::{Bind, Entry, Show as _};
use craft::ui::dialog::dialog_id;
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::LengthUnits;
use serde_json::{Map, Value, json};
use vectorcraft_doc::live::{BlendDefaults, BlendOrientation, BlendSpacing};
use vectorcraft_doc::{BlendSpec, NodeId, NodeKind, Selection};

use super::form;
use super::host::{HeldOptions, PreviewsOn as _, open_held_with, preview_canvas};
use super::preview::LivePreview; // PLAN: assumed path of wg.A20's `LivePreview`
use super::set_rules::set_choice;
use super::tool_options::ToolRows;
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
pub(crate) const SPACING: [(&str, &str); 3] =
    [("smooth", tl_later!("Smooth Color")), ("steps", tl_later!("Specified Steps")), ("distance", tl_later!("Specified Distance"))];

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
                let mut listed = HashSet::new();
                for id in &current.objects {
                    let keys = if shown.objects.contains(id) { interaction.selection.objects.as_slice() } else { std::slice::from_ref(id) };
                    objects.extend(keys.iter().copied().filter(|key| listed.insert(*key)));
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
                NodeKind::Blend { spec, .. } => Some((spec.spacing, spec.orientation)),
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
    let mut fields = option_fields(spacing, orientation);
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

/// The rows' values for a blend of this spacing and orientation. The count that the spacing does not use has its default.
fn option_fields(spacing: BlendSpacing, orientation: BlendOrientation) -> DialogFields {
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
    fields
}

/// The option rows of the Blend tool with the options new blends start with.
pub(crate) fn rows(app: &vectorcraft_ui_dialogs::VectorcraftApp) -> ToolRows {
    let saved = app.session().prefs.blend_options.unwrap_or_default();
    ToolRows::new(option_params(general_lengths(app)), option_fields(saved.spacing, saved.orientation), save_defaults)
}

/// The options new blends start with, by the keys of [`rows`]. The Control bar shows them.
pub(crate) fn defaults(app: &VectorcraftApp) -> Value {
    let ToolRows { params, fields, .. } = rows(app);
    Value::Object(form::json_of(&params, &fields))
}

/// Sets the options new blends start with to the `changed` ones of [`rows`]. No blend changes.
pub(crate) fn save_defaults(app: &mut vectorcraft_ui_dialogs::VectorcraftApp, _: &str, changed: Map<String, Value>) -> Result<(), String> {
    let ToolRows { params: option_params, mut fields, .. } = rows(app);
    for (key, value) in form::fields_of(&option_params, &changed).iter() {
        fields.set(key, value.clone());
    }
    let spacing_changed = ["spacing", "steps", "distance"].iter().any(|key| changed.contains_key(*key));
    let mut p = if spacing_changed { make_params(&fields) } else { json!({}) };
    p["defaults"] = json!(true);
    if changed.contains_key("orientation") {
        p["orientation"] = json!(orientation(&fields));
    } else if let Some(p) = p.as_object_mut() {
        p.remove("orientation");
    }
    app.run(CMD, p).map(|_| ())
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

/// The fields in which the blends `ids` differ. Blends of different spacing modes share neither count; blends of one
/// mode can differ in the count of that mode.
fn differing(app: &VectorcraftApp, ids: &[NodeId]) -> Vec<&'static str> {
    let Some(st) = app.session.active() else { return vec![] };
    let spec = |id: &NodeId| match &st.doc.node(*id)?.kind {
        NodeKind::Blend { spec, .. } => Some(&**spec),
        _ => None,
    };
    let blends: Vec<&BlendSpec> = ids.iter().filter_map(spec).collect();
    let Some((first, rest)) = blends.split_first() else { return vec![] };
    let mut keys = vec![];
    if rest.iter().any(|blend| discriminant(&blend.spacing) != discriminant(&first.spacing)) {
        keys.extend(["spacing", "steps", "distance"]);
    } else if rest.iter().any(|blend| blend.spacing != first.spacing) {
        keys.push(if matches!(first.spacing, BlendSpacing::Steps(_)) { "steps" } else { "distance" });
    }
    if rest.iter().any(|blend| blend.orientation != first.orientation) {
        keys.push("orientation");
    }
    keys
}

/// Open Blend Options on the options of the selected blends (else those new blends start with). An option in which
/// the blends differ opens mixed.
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
    let blends = app.session.selected_blend_ids();
    for key in differing(app, &blends) {
        fields.set_mixed(key);
        o.remove(key);
    }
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
    let unset = BlendDefaults::default();
    let defaults = option_fields(unset.spacing, unset.orientation);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        let dialog = dialog(on_blend, lengths, canvas).values(Bind::bound(fields));
        // The options of a selected blend are not the tool's, so their dialog has no Reset button.
        if on_blend { dialog } else { dialog.reset_to(defaults.clone()).reset_button(true) }
    });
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
        app.object_dialogs.blend = Some(Open { opening, document, blends, preview: LivePreview::default(), preview_selection: None });
    }
    Ok(Value::Null)
}

/// The dialog over its rows. It previews a blend on `canvas`.
fn dialog<'a>(on_blend: bool, lengths: LengthUnits, canvas: Option<egui::Id>) -> ParamDialog<'a> {
    ParamDialog::new(KIND, tl!("Blend Options"), option_params(lengths)).previews_on(on_blend, canvas)
}

/// The rows. Steps shows with Smooth Color, disabled, and with Specified Steps. Neither count shows while the spacing
/// is mixed.
fn option_params(lengths: LengthUnits) -> Vec<Param> {
    let spacing = SPACING.iter().map(|(value, label)| ((*value).to_owned(), tl!(label).into())).collect();
    vec![
        Param::new("spacing", tl!("Spacing:"), ParamKind::choice(spacing, None)),
        Param::new("steps", tl!("Steps"), ParamKind::int(Some(1), Some(1000), 5))
            .enabled_when("spacing", "steps")
            .visible_when_in("spacing", ["smooth", "steps"]),
        Param::number("distance", tl!("Distance"), 10.0, 1.0, 3).length(lengths).bounds(Some(0.001), None).visible_when("spacing", "distance"),
        Param::custom("orientation", tl!("Orientation:"), orientation_row)
            .on_set(|fields, key, value| set_choice(fields, key, &value, ["page", "path"])),
    ]
}

/// The orientation the fields hold: `page` unless it is `path`.
fn orientation(fields: &DialogFields) -> &'static str {
    match fields.get("orientation") {
        Some(FieldValue::Json(Value::String(s)) | FieldValue::Text(s)) if s == "path" => "path",
        _ => "page",
    }
}

/// The Align to Page / Align to Path buttons, neither of them on while the orientation is mixed.
fn orientation_row(ui: &mut egui::Ui, fields: &mut DialogFields, _cx: &mut CustomContext) -> egui::Response {
    let entries = [
        Entry::new("page", tl!("Align to Page")).icon(IconId::new("dc-blend-align-page")),
        Entry::new("path", tl!("Align to Path")).icon(IconId::new("dc-blend-align-path")),
    ];
    let held = if fields.is_mixed("orientation") { Mixed::Mixed } else { Mixed::Same(orientation(fields)) };
    let out = Segmented::new(tl!("Orientation:"), Bind::given(held), &entries).show(ui);
    if let Some(&value) = out.events.committed().filter(|&&value| held != Mixed::Same(value)) {
        fields.set("orientation", FieldValue::Json(json!(value)));
    }
    out.response
}

/// `object.blend.options` parameters from the fields differing from the values the dialog opened with,
/// so each selected blend keeps its own values for the rest. Spacing and its count go together, and a count left mixed
/// stays out.
fn params(fields: &DialogFields) -> Value {
    let opened = |k: &str| match fields.get("__opened") {
        Some(FieldValue::Json(o)) => o.get(k).cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let mut p = json!({});
    if let Some(mode) = fields.text("spacing") {
        let count = match mode {
            "steps" if !fields.is_mixed("steps") => Some(("steps", fields.int("steps").unwrap_or(5).clamp(1, 1000) as f64)),
            "distance" if !fields.is_mixed("distance") => Some(("distance", fields.number("distance").unwrap_or(10.0))),
            _ => None,
        };
        if opened("spacing") != json!(mode) || count.is_some_and(|(k, v)| opened(k).as_f64() != Some(v)) {
            p["spacing"] = json!(mode);
            if let Some((k, v)) = count {
                p[k] = json!(v);
            }
        }
    }
    let orientation = orientation(fields);
    if !fields.is_mixed("orientation") && opened("orientation") != json!(orientation) {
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
    use vectorcraft_engine::Session;

    include!("../tests/support/dialogs/blend_options/tests.rs");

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
        let reply = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "orientation", "value": "curve"}));
        assert_eq!((&reply["ok"], fields(&app).text("orientation")), (&json!(false), Some("path")), "{reply}");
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
}
