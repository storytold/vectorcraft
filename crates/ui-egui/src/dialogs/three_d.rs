//! The host of the 3D effects' dialog: opens it through the held-dialog mechanism, keeps the app facts its rows read,
//! runs the live preview, and refuses values the effect cannot draw. The rows are built by [`super::revolve`].

use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, Weak};

use craft::ui::contract::Bind;
use craft::ui::contract::overlay::{FloatPlace, OverlayFit, Place as OverlayPlace, ViewportShare, layer_room};
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, ParamDialog, ParamLayout, ParamResult};
use craft::ui::runtime::env::{Env, Label};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, Selection, Unit};
use vectorcraft_effects::{MAP_ART, MAP_INVISIBLE, MAP_RUNS, MAP_SHADE, MapSurface, SurfaceKind, is_classic_three_d};
use vectorcraft_engine::EngineError;

use super::form::{fields_of, json_of};
use super::host::{HeldOptions, open_held_with};
use super::preview::LivePreview;
use super::revolve::{self, BevelChoice, Place};
use crate::VectorcraftApp;
use crate::caches::MapSurfacesKey;
use crate::i18n::{Lang, in_language};

/// The page whose rows are Map Art's.
const MAP_ART_PAGE: &str = "mapArt";

/// The open 3D dialog and what its pump keeps between passes.
pub(crate) struct Session {
    id: DialogId,
    source: Option<(u64, u64)>,
    effect: String,
    label: String,
    // PLAN: the contract has `item: Option<usize>`; the command needs `null` (the object's effects) apart from an omitted item.
    item: Option<Value>,
    index: Option<usize>,
    edit_target: Value,
    aligned: bool,
    /// The effects of the edit's objects as the effect dialog read them, when it edits an applied effect.
    effects: Option<super::effect::ReadEffects>,
    preview: LivePreview,
    preview_owner: Option<PreviewOwner>,
    /// The command params of the last Preview-off try; `None` while Preview is on, so turning it off tries again.
    tried: Option<Value>,
    /// What the rows read, pushed each pump.
    pub(crate) data: Arc<RwLock<Data>>,
    /// The themed line width as a share of the current viewport.
    width_share: Arc<RwLock<f32>>,
    /// When opened from Action Studio's Effect Settings…, `(doc_uid, reverts, entry_id)`.
    action_studio_entry: Option<(u64, u64, u64)>,
}

/// The interaction and preview last written by the 3D dialog.
struct PreviewOwner {
    selection: Weak<Selection>,
    command: Option<(String, Value)>,
}

/// The app facts the 3D dialog and panel read.
#[derive(Clone)]
pub(crate) struct Data {
    /// The effect the rows are for.
    pub effect: Option<String>,
    /// The general unit lengths are shown in.
    pub unit: Unit,
    /// Numbers Without Units Are Points.
    pub bare_points: bool,
    /// The Bevel Shape entries.
    pub bevels: Vec<BevelChoice>,
    /// Whether a bevels file is open (Edit Bevels… needs it). PLAN: not in the contract's `Data`.
    pub bevels_file: bool,
    /// The active document, for the symbol pictures.
    pub doc: Option<Arc<Document>>,
    /// The opening document generation while it can still supply artwork to the Graphics drop target.
    pub document: Option<(u64, u64)>,
    /// The active document's version.
    pub revision: u64,
    /// Whether the active document has a selection.
    pub selected: bool,
    /// The numbered surfaces Map Art shows; set only while its page shows.
    pub surfaces: Option<Arc<Vec<MapSurface>>>,
    pub surface_error: Option<String>,
}

fn read(data: &RwLock<Data>) -> RwLockReadGuard<'_, Data> {
    data.read().unwrap_or_else(PoisonError::into_inner)
}

/// The facts of `app` the rows of `effect` read, with `params` as the values the bevel list is built for.
pub(crate) fn data(app: &VectorcraftApp, effect: Option<&str>, params: &Map<String, Value>) -> Data {
    let st = app.session.active();
    Data {
        effect: effect.map(str::to_owned),
        unit: app.session.general_unit(),
        bare_points: app.session.prefs.numbers_without_units_are_points,
        bevels: effect.map(|e| revolve::bevel_options(app, params, e).0).unwrap_or_default(),
        bevels_file: app.session.bevels.path().is_some(),
        doc: st.map(|s| s.doc.clone()),
        document: st.map(|s| (s.uid, s.reverts)),
        revision: st.map_or(0, |s| s.revision),
        selected: st.is_some_and(|s| !s.selection.objects.is_empty()),
        surfaces: None,
        surface_error: None,
    }
}

/// The labels of the settings `place` shows for 3D effect `effect`, in English and in `lang`, for the effect's default
/// values ([`revolve::setting_labels`]).
pub(crate) fn setting_names(app: &VectorcraftApp, lang: Lang, effect: &str, place: Place) -> Vec<(String, String)> {
    let Some(Value::Object(defaults)) = vectorcraft_effects::default_params(effect) else { return Vec::new() };
    let labels = |lang| in_language(lang, || revolve::setting_labels(&data(app, Some(effect), &defaults), &defaults, place));
    labels(Lang::EN).into_iter().zip(labels(lang)).collect()
}

fn dialog_width_share(ctx: &egui::Context) -> f32 {
    let line = Env::of_root(ctx).tokens.size.dialog.wrap;
    line / layer_room(ctx).width().max(line)
}

impl Session {
    pub(crate) fn owner(&self) -> Option<(DialogId, u64)> {
        self.source.map(|(uid, _)| (self.id, uid))
    }

    fn is_current_drawing(&self, app: &VectorcraftApp) -> bool {
        self.source == active_drawing(app)
    }

    fn check_source(&self, app: &VectorcraftApp) -> Result<(), String> {
        let active = active_drawing(app);
        if active == self.source {
            Ok(())
        } else if active.map(|(id, _)| id) == self.source.map(|(id, _)| id) {
            Err(tl!("The document was reverted. Reopen this dialog to continue.").into())
        } else {
            Err(tl!("Return to the original drawing to apply the effect").into())
        }
    }

    fn owns_preview(&self, app: &VectorcraftApp) -> bool {
        self.is_current_drawing(app)
            && self.preview_owner.as_ref().is_some_and(|owner| {
                app.session.active().and_then(|doc| doc.interaction.as_ref()).is_some_and(|interaction| {
                    owner.selection.upgrade().is_some_and(|selection| Arc::ptr_eq(&selection, &interaction.selection))
                        && owner.command == interaction.preview
                })
            })
    }

    fn cancel_preview(&mut self, app: &mut VectorcraftApp) {
        let owned = self.owns_preview(app);
        let preview = std::mem::take(&mut self.preview);
        self.preview_owner = None;
        if owned && !finish_unchanged_preview(app) {
            preview.cancel(app);
        }
    }

    fn ready_to_edit(&mut self, app: &mut VectorcraftApp) -> Result<bool, String> {
        if self.owns_preview(app) {
            return Ok(true);
        }
        self.preview = LivePreview::default();
        self.preview_owner = None;
        if app.session.in_interaction() {
            app.keep_typing()?;
        }
        Ok(!app.session.in_interaction())
    }

    fn run_preview(&mut self, app: &mut VectorcraftApp, cmd: &str, params: &Value) -> Option<Result<(), String>> {
        match self.ready_to_edit(app) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(why) => return Some(Err(why)),
        }
        let verdict = self.preview.run(app, true, &self.label, cmd, params)?.map(|_| ());
        self.preview_owner = app
            .session
            .active()
            .and_then(|doc| doc.interaction.as_ref())
            .map(|interaction| PreviewOwner { selection: Arc::downgrade(&interaction.selection), command: interaction.preview.clone() });
        Some(verdict)
    }

    /// The command OK runs, and the params it takes.
    fn command(&self, params: &Map<String, Value>) -> (&'static str, Value) {
        super::effect::command_for(&self.effect, self.item.as_ref(), self.index, &self.edit_target, self.aligned, params.clone(), None)
    }

    /// The command, its params and the effect's params for the dialog's values.
    fn request(&self, fields: &DialogFields) -> (&'static str, Value, Map<String, Value>) {
        let rows = revolve::params(&read(&self.data), fields, Place::Dialog);
        let mut params = json_of(&rows, fields);
        for key in super::three_d_classic::MAP_ROWS {
            params.remove(key);
        }
        revolve::drop_untaken_light_keys(&self.effect, &mut params);
        let (cmd, p) = self.command(&params);
        (cmd, p, params)
    }
}

fn active_drawing(app: &VectorcraftApp) -> Option<(u64, u64)> {
    app.session.active().map(|doc| (doc.uid, doc.reverts))
}

/// Opens the dialog for the record `effect::open` resolved: `effect`, `item`, `index`, `aligned`, `editTarget` and the
/// `params` to start from.
///
/// `effects` is what the effect dialog read for an edit of an applied effect: OK is refused once those effects have
/// changed ([`super::effect::ReadEffects::check`]).
pub(crate) fn open(app: &mut VectorcraftApp, p: &Value, effects: Option<super::effect::ReadEffects>) -> Result<Value, String> {
    let effect = p.get("effect").and_then(Value::as_str).ok_or("no effect")?.to_owned();
    let info = vectorcraft_effects::effect_info(&effect).ok_or_else(|| format!("unknown effect `{effect}`"))?;
    let label = info.label.trim_end_matches('…').to_owned();
    let params = p.get("params").and_then(Value::as_object).cloned().or_else(|| info.defaults.as_object().cloned()).unwrap_or_default();
    let source = active_drawing(app);
    let action_studio_entry = p.get("actionStudioEntry").and_then(Value::as_u64).and_then(|entry| source.map(|(u, r)| (u, r, entry)));
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let shared = Arc::new(RwLock::new(data(app, Some(&effect), &params)));
    let width_share = Arc::new(RwLock::new(dialog_width_share(&ctx)));
    let mut fields = fields_of(&revolve::params(&read(&shared), &DialogFields::new(), Place::Dialog), &params);
    fields.set("__effect", effect.clone());
    fields.set("__page", revolve::pages(&effect, Place::Dialog).first().map_or("rotation", |p| p.0).to_string());
    fields.set("__light", 0i64);
    let build_data = Arc::clone(&shared);
    let title = label.clone();
    let footer_effect = effect.clone();
    // The canvas of the current window: the gizmo and the droppers work there while the dialog is open.
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    // At the canvas's top, a section's gap in from the window's end edge (the right edge, or the left one in a
    // right-to-left interface), where the 3D panel docks, so the dialog leaves the art the gizmo turns in view.
    let rtl = app.ui_direction().is_rtl();
    let window = ctx.content_rect().shrink2(egui::vec2(Env::of_root(&ctx).tokens.space.gap.section, 0.0));
    let (edge, align) = if rtl { (window.left(), egui::Align2::LEFT_TOP) } else { (window.right(), egui::Align2::RIGHT_TOP) };
    let beside = app.canvas_view().map(|v| egui::pos2(edge, v.rect.top()));
    let build_width_share = Arc::clone(&width_share);
    let dialog = HostedParamDialog::new(&ctx, "effect.dialog", fields, move |f| {
        let rows = revolve::params(&read(&build_data), f, Place::Dialog);
        let reset = revolve::reset_all_button(&footer_effect, f).or_else(|| super::three_d_classic::map_done_button(f));
        let dialog = ParamDialog::new("effect.dialog", title.clone(), rows).values(Bind::bound(f)).previews(true).layout(ParamLayout::Stacked);
        let dialog = match reset {
            Some(reset) => dialog.extra_buttons(vec![reset]),
            None => dialog,
        };
        let line_share = *build_width_share.read().unwrap_or_else(PoisonError::into_inner);
        let dialog = dialog.shaped(move |d| {
            d.overlay(|mut o| {
                if let OverlayFit::ContentCapped(share) = o.fit {
                    o.fit = OverlayFit::ContentCapped(ViewportShare::new(line_share.min(share.x), share.y));
                }
                match beside {
                    Some(corner) => o.place(OverlayPlace::Float(FloatPlace::corner_at(corner, align))),
                    None => o,
                }
            })
        });
        match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    });
    let cancelled = Arc::clone(&shared);
    let options = HeldOptions { cancel: Some(Box::new(move |app| cancel(app, &cancelled))), ..HeldOptions::default() };
    let id = open_held_with(app, dialog, ok, options).ok_or("no window")?;
    if let Some(mut old) = app.three_d_dialog.take() {
        old.cancel_preview(app);
    }
    app.three_d_dialog = Some(Session {
        id,
        source,
        effect,
        label,
        item: p.get("item").cloned(),
        index: p.get("index").and_then(Value::as_u64).and_then(|k| usize::try_from(k).ok()),
        edit_target: p.get("editTarget").cloned().unwrap_or(Value::Null),
        aligned: p.get("aligned").and_then(Value::as_bool) == Some(true),
        effects,
        preview: LivePreview::default(),
        preview_owner: None,
        tried: None,
        data: shared,
        width_share,
        action_studio_entry,
    });
    Ok(Value::Null)
}

/// The reason `ui.dialog.confirm` of the dialog `id` fails, when `id` is the 3D dialog and the effects it read have
/// changed: the reply comes at once, as the question's does, and not after the held OK.
pub(crate) fn check_confirm(app: &VectorcraftApp, id: DialogId) -> Result<(), String> {
    let Some(s) = app.three_d_dialog.as_ref().filter(|s| s.id == id) else { return Ok(()) };
    s.check_source(app).and_then(|()| super::effect::ReadEffects::check(s.effects.as_ref(), app, &s.edit_target))
}

/// OK: the preview becomes one undo step. A refusal keeps the dialog, and the session, open.
fn ok(app: &mut VectorcraftApp, answer: &ParamResult) -> Result<(), String> {
    let mut s = app.three_d_dialog.take().ok_or_else(|| "the 3D dialog is gone".to_string())?;
    let ready = s
        .check_source(app)
        .and_then(|()| super::effect::ReadEffects::check(s.effects.as_ref(), app, &s.edit_target))
        .and_then(|()| if s.ready_to_edit(app)? { Ok(()) } else { Err(tl!("Finish the current edit before applying the effect").into()) });
    if let Err(why) = ready {
        app.three_d_dialog = Some(s);
        return Err(why);
    }
    let (cmd, p, params) = s.request(&answer.fields);
    if let Some((_, _, entry_id)) = s.action_studio_entry {
        if let Err(why) = super::effect::update_action_studio_effect(app, entry_id, &s.effect, params, None) {
            app.three_d_dialog = Some(s);
            return Err(why);
        }
        s.cancel_preview(app);
        return Ok(());
    }
    // OK must validate afresh: the live preview also caches refused requests. The running preview is ended first;
    // a fresh preview refuses to start while another interaction is open, which left OK refused and the old
    // preview's interaction open.
    s.cancel_preview(app);
    match s.run_preview(app, cmd, &p) {
        Some(Ok(())) if finish_unchanged_preview(app) => return Ok(()),
        Some(Err(why)) => {
            app.three_d_dialog = Some(s);
            return Err(why);
        }
        _ => {}
    }
    match std::mem::take(&mut s.preview).commit(app, cmd, p.clone()) {
        Ok(_) => {
            // Last Effect repeats applied effects, not edits.
            if cmd == "effect.apply" {
                app.last_effect = Some((s.effect.clone(), p["params"].clone()));
            }
            Ok(())
        }
        Err(e) => {
            s.preview_owner = None;
            app.three_d_dialog = Some(s);
            Err(e)
        }
    }
}

/// Cancel: the preview rolls back.
fn cancel(app: &mut VectorcraftApp, opening: &Arc<RwLock<Data>>) {
    if app.three_d_dialog.as_ref().is_some_and(|s| Arc::ptr_eq(opening, &s.data))
        && let Some(mut s) = app.three_d_dialog.take()
    {
        s.cancel_preview(app);
    }
}

fn dialog_of<R>(app: &VectorcraftApp, id: DialogId, f: impl FnOnce(&mut HostedParamDialog) -> R) -> Option<R> {
    app.dialogs()?.with(|h| h.get_mut_by_id::<HostedParamDialog>(id).map(f))
}

fn peek<R>(app: &VectorcraftApp, f: impl FnOnce(&HostedParamDialog) -> R) -> Option<R> {
    let id = app.three_d_dialog.as_ref().filter(|s| s.is_current_drawing(app))?.id;
    app.dialogs()?.with(|h| h.get_by_id::<HostedParamDialog>(id).map(f))
}

/// Whether the active canvas should give its selection marks to the 3D dialog.
pub(crate) fn editing_current_drawing(app: &VectorcraftApp) -> bool {
    app.three_d_dialog.as_ref().is_some_and(|s| s.is_current_drawing(app))
}

/// Gives the gizmo and the outline the open dialog; `None` when there is none.
pub(crate) fn with_fields<R>(app: &mut VectorcraftApp, f: impl FnOnce(&mut HostedParamDialog) -> R) -> Option<R> {
    let id = app.three_d_dialog.as_ref()?.id;
    dialog_of(app, id, f)
}

/// Whether the artboard shows the rotation and light gizmos.
pub(crate) fn gizmo_shown(app: &VectorcraftApp) -> bool {
    peek(app, HostedParamDialog::is_previewing).unwrap_or(false)
}

/// The hint the help bar shows; `None` when no 3D dialog is open.
pub(crate) fn hint(app: &VectorcraftApp) -> Option<&'static str> {
    let effect = app.three_d_dialog.as_ref()?.effect.clone();
    peek(app, |d| hint_for(&effect, d.is_previewing(), d.fields()))
}

/// The hint for `effect` with the dialog's `fields`: the gizmo's use while Preview is on and the page has one.
fn hint_for(effect: &str, previewing: bool, fields: &DialogFields) -> &'static str {
    let lighting = fields.text("__page") == Some("lighting");
    let lit = if is_classic_three_d(effect) {
        matches!(fields.text("surface"), Some("diffuse" | "plastic"))
    } else {
        fields.bool("shade").unwrap_or(false)
    };
    if !previewing || (lighting && !lit) {
        tl!("Drag values or labels. Double-click a value to type.")
    } else if lighting {
        tl!("Drag the light, or its rings. Shift snaps to 15°.")
    } else {
        tl!("Drag rings to rotate. Shift snaps to 15°.")
    }
}

/// The surfaces Map Art numbers, kept in the canvas cache until the document, the object or a setting that shapes the
/// solid changes (the maps themselves do not).
fn surfaces(
    app: &mut VectorcraftApp,
    s: &Session,
    fields: &DialogFields,
    request: &Value,
    params: &Map<String, Value>,
) -> Option<Result<Arc<Vec<MapSurface>>, String>> {
    if !vectorcraft_effects::takes_map_art(&s.effect) || fields.text("__page") != Some(MAP_ART_PAGE) {
        return None;
    }
    let st = app.session.active()?;
    let targets = app.session.effect_dialog_targets(request, s.index).ok()?;
    let &(object, item, index) = targets.first()?;
    let index = s.index.map(|_| index);
    let whole_side = super::three_d_classic::whole_side(fields);
    let mut shaping = params.clone();
    for key in [MAP_ART, MAP_RUNS, MAP_SHADE, MAP_INVISIBLE] {
        shaping.remove(key);
    }
    if whole_side {
        // Which surfaces Revolve (Classic) lists turns on whether it has maps around its whole side, not on what
        // those maps are.
        shaping.insert(MAP_ART.into(), json!([{"surface": 1, "symbol": "-"}]));
    }
    let key = MapSurfacesKey {
        uid: st.uid,
        revision: st.revision,
        trim: vectorcraft_render::effects::stroke::trim_key(),
        object,
        item,
        index,
        effect: s.effect.clone(),
        params: Value::Object(shaping),
    };
    if let Some((kept_key, kept)) = &app.canvas.map_surfaces
        && *kept_key == key
    {
        return Some(kept.clone());
    }
    let node = st.doc.node(object)?;
    let listed = vectorcraft_render::effects::stroke::with_trim_inner_lobes(key.trim & 1 != 0, || {
        vectorcraft_effects::map_surfaces_with_checked(Some(&st.doc), node, (item, index), &s.effect, &key.params)
    })?;
    let listed = listed.map(Arc::new);
    app.canvas.map_surfaces = Some((key, listed.clone()));
    Some(listed)
}

/// The dialog's `fields` once Map Art's Split has given each part of the profile its own surface: the maps move with it,
/// and the page shows the surface the map is on. The reason, on the page, when the side cannot be split.
fn split_side(app: &VectorcraftApp, s: &Session, mut fields: DialogFields) -> DialogFields {
    use super::three_d_classic::{MAP_KEYS, MAP_SPLIT, MAP_SURFACE};

    let (_, request, params) = s.request(&fields);
    let targets = match app.session.effect_dialog_targets(&request, s.index) {
        Ok(targets) => targets,
        Err(why) => {
            fields.set(MAP_SPLIT, why.to_string());
            return fields;
        }
    };
    let [(object, item, index)] = targets.as_slice() else {
        fields.set(MAP_SPLIT, "Select one object to split its side");
        return fields;
    };
    let trim = vectorcraft_render::effects::stroke::trim_key();
    let node = app.session.active().and_then(|st| st.doc.node(*object).map(|n| (&st.doc, n)));
    let Some((doc, node)) = node else { return fields };
    let split = vectorcraft_render::effects::stroke::with_trim_inner_lobes(trim & 1 != 0, || {
        vectorcraft_effects::split_side_map(Some(doc), node, (*item, s.index.map(|_| *index)), &Value::Object(params))
    });
    match split {
        Ok(params) => {
            let maps = vectorcraft_effects::surface_maps(&params);
            let surface = maps.first().map_or(1, |m| m.surface);
            if let Some(m) = maps.first() {
                let [x, y, ..] = MAP_KEYS;
                fields.set(x, m.x);
                fields.set(y, m.y);
            }
            fields.set(MAP_ART, FieldValue::Json(params.get(MAP_ART).cloned().unwrap_or_else(|| json!([]))));
            fields.set(MAP_RUNS, true);
            fields.set(MAP_SURFACE, surface as f64);
            fields.remove(MAP_SPLIT);
        }
        Err(why) => fields.set(MAP_SPLIT, why),
    }
    fields
}

/// Refresh drop eligibility before the dialog can receive a release in this frame.
pub(crate) fn sync_graphics_source(app: &VectorcraftApp) {
    let Some(open) = &app.three_d_dialog else { return };
    let source = open.source.filter(|&(uid, reverts)| app.session.documents().iter().any(|d| (d.uid, d.reverts) == (uid, reverts)));
    open.data.write().unwrap_or_else(PoisonError::into_inner).document = source;
}

/// Refresh the themed width share before the shell measures the dialog in the current viewport.
pub(crate) fn sync_layout(app: &VectorcraftApp, ctx: &egui::Context) {
    if let Some(open) = &app.three_d_dialog {
        let share = dialog_width_share(ctx);
        *open.width_share.write().unwrap_or_else(PoisonError::into_inner) = share;
    }
}

/// Once per frame: refreshes the rows' data, runs the preview, and, with Preview off, tries the values so the dialog
/// still says why OK would fail. `refuse` is called only from a result this pump produced: an idle pump leaves a
/// refusal standing until the values change.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(mut s) = app.three_d_dialog.take() else { return };
    let current = s.is_current_drawing(app);
    // A dialog that closed is finished by the held drain (OK or Cancel), which owns the session's end.
    let Some((fields, previewing)) = dialog_of(app, s.id, |d| {
        match d.take_action().as_deref() {
            Some(revolve::RESET_ALL) => revolve::reset_all(d, &s.effect),
            Some(super::three_d_classic::MAP_DONE) => super::three_d_classic::map_done(d, &s.effect),
            _ => {}
        }
        (d.fields().clone(), d.is_previewing())
    }) else {
        app.three_d_dialog = Some(s);
        return;
    };
    let fields = if current && fields.bool(super::three_d_classic::MAP_SPLIT) == Some(true) {
        let split = split_side(app, &s, fields);
        dialog_of(app, s.id, |d| {
            for key in super::three_d_classic::SPLIT_KEYS {
                match split.get(key) {
                    Some(value) => d.set_field(key, value.clone()),
                    None => d.clear_field(key),
                }
            }
        });
        split
    } else {
        fields
    };
    let (cmd, p, params) = s.request(&fields);
    // Map Art keeps its read-only surface list current. While away, editable document data
    // such as symbol names and artwork drop ownership still belongs to the opening drawing.
    let mut fresh = if current { data(app, Some(&s.effect), &params) } else { read(&s.data).clone() };
    (fresh.surfaces, fresh.surface_error) = match surfaces(app, &s, &fields, &p, &params) {
        Some(Ok(listed)) => (Some(listed), None),
        Some(Err(why)) => (None, Some(why)),
        None => (None, None),
    };
    let whole = fresh.surfaces.as_ref().is_some_and(|listed| listed.iter().any(|surface| surface.kind == SurfaceKind::Side));
    if fields.bool(super::three_d_classic::MAP_WHOLE).unwrap_or(false) != whole {
        dialog_of(app, s.id, |d| d.set_field(super::three_d_classic::MAP_WHOLE, FieldValue::from(whole)));
    }
    *s.data.write().unwrap_or_else(PoisonError::into_inner) = fresh;
    if !current {
        s.tried = None;
        app.three_d_dialog = Some(s);
        return;
    }
    let verdict = if super::effect::ReadEffects::check(s.effects.as_ref(), app, &s.edit_target).is_err() {
        // Nothing previews on, or is tried against, an effect that is not the one the dialog read. OK stays on, as in
        // the other effect dialogs: a refusal here would outlast a change that is taken back before OK, which OK
        // checks itself.
        s.cancel_preview(app);
        s.tried = None;
        None
    } else if previewing {
        s.tried = None;
        s.run_preview(app, cmd, &p)
    } else {
        s.cancel_preview(app);
        if s.tried.as_ref() == Some(&p) {
            None
        } else if app.session.in_interaction() {
            // Clear the old refusal now and try again once the other interaction ends.
            Some(Ok(()))
        } else {
            let tested = try_values(app, &s.label, cmd, &p);
            s.tried = Some(p);
            Some(tested)
        }
    };
    if let Some(v) = verdict {
        dialog_of(app, s.id, |d| d.refuse(v.err().map(Label::from)));
    }
    app.three_d_dialog = Some(s);
}

/// Ends an unchanged 3D interaction without advancing the revision or recording a temporary command as an action.
fn finish_unchanged_preview(app: &mut VectorcraftApp) -> bool {
    let Some(doc) = app.session.active_mut() else { return false };
    let Some(interaction) = doc.interaction.as_mut() else { return false };
    if !Arc::ptr_eq(&doc.doc, &interaction.doc) || doc.selection != *interaction.selection {
        return false;
    }
    interaction.preview = None;
    let _ = app.session.commit_interaction();
    true
}

/// With Preview off, try changed values as a temporary interaction to expose engine refusals.
fn try_values(app: &mut VectorcraftApp, label: &str, cmd: &str, params: &Value) -> Result<(), String> {
    app.begin_interaction(label)?;
    let verdict = app.session.preview(cmd, params).map(|_| ()).map_err(|error| match error {
        EngineError::BadParams { msg, .. } => msg,
        other => other.to_string(),
    });
    if !finish_unchanged_preview(app) {
        let _ = app.session.cancel_interaction();
    }
    verdict
}

#[cfg(test)]
pub(crate) mod tests_support;

#[cfg(test)]
mod unchanged_tests {
    use craft::ui::dialog::{HeldOk, StackDialog as _};

    use super::tests_support::ThreeD;
    use super::*;
    use serde_json::json;

    fn existing_effect(effect: &str) -> ThreeD {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
        app.run("effect.apply", json!({"effect": effect, "item": null, "params": {"rotationX": 12.345}})).unwrap();
        let mut h = ThreeD::new(app);
        h.settle();
        h
    }

    #[test]
    fn unchanged_three_d_dialog_approval_keeps_the_exact_document_and_history() {
        for effect in [vectorcraft_effects::EXTRUDE, vectorcraft_effects::CLASSIC_EXTRUDE] {
            for preview in [false, true] {
                let mut h = existing_effect(effect);
                let (document, undo, revision) = {
                    let app = h.app();
                    let st = app.session.active().unwrap();
                    (st.doc.clone(), st.history.undo.len(), st.revision)
                };
                h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                h.settle();
                h.set("preview", json!(preview));
                h.ok();
                let app = h.app();
                let st = app.session.active().unwrap();
                assert_eq!(st.history.undo.len(), undo, "unchanged approval adds no Undo (effect={effect}, preview={preview})");
                assert_eq!(st.doc, document, "unchanged approval preserves the exact stored effect");
                assert_eq!(st.revision, revision, "unchanged preview and approval do not change the revision");
            }
        }
    }

    #[test]
    fn unchanged_three_d_dialog_preview_cancel_and_ok_record_no_action_steps() {
        let effect = vectorcraft_effects::CLASSIC_EXTRUDE;
        for preview in [false, true] {
            for accept in [false, true] {
                let mut h = existing_effect(effect);
                let start = h.app().session.journal.len();
                h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                h.settle();
                h.set("preview", json!(preview));
                if accept {
                    h.ok();
                } else {
                    h.cancel();
                }
                assert!(
                    h.app().session.journal_for_action(start).is_empty(),
                    "unchanged dialog adds no recorded step (preview={preview}, accept={accept})"
                );
            }
        }
    }

    #[test]
    fn refused_three_d_preview_confirmation_retries_the_same_draft() {
        let effect = vectorcraft_effects::CLASSIC_EXTRUDE;
        let mut h = existing_effect(effect);
        let (document, selection, undo, redo, revision, start) = {
            let app = h.app();
            let st = app.session.active().unwrap();
            (st.doc.clone(), st.selection.clone(), st.history.undo.len(), st.history.redo.len(), st.revision, app.session.journal.len())
        };
        h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        h.settle();
        h.set("preview", json!(true));
        let ctx = h.fixture.ctx().clone();
        // Capture the actual held answer before the pump reports the engine refusal. The custom
        // row accepts this draft, but the engine requires profile points for a custom bevel.
        let answer = with_fields(&mut h.app(), |d| {
            d.set_json_field(&ctx, "bevel", json!("custom")).unwrap();
            assert!(d.confirm(&ctx).is_none());
            d.take_ok().unwrap()
        })
        .unwrap();
        h.settle();
        let refusal = h.app().dialogs().unwrap().with(|host| host.held_state(answer.id));
        assert!(matches!(&refusal, Some(HeldOk::Refused(why)) if why.as_str().contains("bevel custom needs bevelProfile")));
        {
            let app = h.app();
            assert!(app.three_d_dialog.as_ref().unwrap().owns_preview(&app));
        }
        with_fields(&mut h.app(), |d| {
            assert!(d.confirm(&ctx).is_none());
            assert!(d.take_ok().is_none(), "native OK stays disabled for the refused draft");
        })
        .unwrap();
        // Preview's refusal correctly disables native OK. Exercise its held callback directly,
        // without clearing the refusal or weakening the dialog's validation.
        for _ in 0..2 {
            let why = ok(&mut h.app(), &answer).unwrap_err();
            assert!(why.contains("bevel custom needs bevelProfile"), "{why}");
            h.settle();
            assert_eq!(h.fields(), answer.fields, "refusal preserves the draft");
            let app = h.app();
            assert!(app.three_d_dialog.is_some());
            assert_eq!(app.dialogs().unwrap().with(|host| host.held_state(answer.id)), refusal);
            let st = app.session.active().unwrap();
            assert!(Arc::ptr_eq(&st.doc, &document));
            assert_eq!(st.selection, selection);
            assert_eq!(st.history.undo.len(), undo);
            assert_eq!(st.history.redo.len(), redo);
            assert_eq!(st.revision, revision);
            assert_eq!(app.session.journal.len(), start);
            assert!(app.session.journal_for_action(start).is_empty());
        }
        h.set("bevel", json!("none"));
        h.set("rotationX", json!(25.0));
        h.ok();
        let app = h.app();
        assert!(app.three_d_dialog.is_none(), "corrected values can be confirmed");
        let st = app.session.active().unwrap();
        assert!(st.interaction.is_none());
        assert_ne!(st.doc, document);
        assert_eq!(st.selection, selection);
        assert_eq!(st.history.undo.len(), undo + 1);
        assert_eq!(app.session.journal_for_action(start).len(), 1);
    }

    #[test]
    fn three_d_dialog_changed_options_commit_once_or_cancel() {
        for effect in [vectorcraft_effects::EXTRUDE, vectorcraft_effects::CLASSIC_EXTRUDE] {
            for preview in [false, true] {
                for accept in [false, true] {
                    let mut h = existing_effect(effect);
                    let (document, undo, start) = {
                        let app = h.app();
                        let st = app.session.active().unwrap();
                        (st.doc.clone(), st.history.undo.len(), app.session.journal.len())
                    };
                    h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                    h.settle();
                    h.set("preview", json!(preview));
                    h.set("rotationX", json!(25.0));
                    if accept {
                        h.ok();
                        {
                            let app = h.app();
                            let st = app.session.active().unwrap();
                            assert_eq!(st.history.undo.len(), undo + 1, "a changed approval saves once");
                            assert_ne!(st.doc, document);
                            assert_eq!(app.session.journal_for_action(start).len(), 1, "only the committed change records an action step");
                        }
                        h.app().run("edit.undo", json!({})).unwrap();
                    } else {
                        h.cancel();
                        assert!(h.app().session.journal_for_action(start).is_empty(), "cancel records no action step");
                    }
                    let app = h.app();
                    let st = app.session.active().unwrap();
                    assert_eq!(st.doc, document, "Cancel and Undo restore the exact effect");
                    assert_eq!(st.history.undo.len(), undo);
                }
            }
        }
    }
}

#[cfg(test)]
mod drawing_tests {
    use craft::ui::dialog::StackDialog as _;
    use serde_json::json;
    use vectorcraft_doc::NodeId;
    use vectorcraft_effects::EXTRUDE;

    use super::*;

    fn drawing() -> (VectorcraftApp, u64) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let node = rectangle(&mut app, 10);
        (app, node)
    }

    fn rectangle(app: &mut VectorcraftApp, x: u32) -> u64 {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()
    }

    fn second_drawing(app: &mut VectorcraftApp) -> u64 {
        app.run("file.new", json!({"width": 220, "height": 220})).unwrap();
        rectangle(app, 80)
    }

    fn open_effect(app: &mut VectorcraftApp, preview: bool) {
        app.run("effect.dialog", json!({"effect": EXTRUDE})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        with_fields(app, |dialog| dialog.set_json_field(&ctx, "preview", json!(preview))).unwrap().unwrap();
    }

    fn applied(app: &VectorcraftApp, node: u64) -> Vec<String> {
        app.session.active().unwrap().doc.node(NodeId(node)).unwrap().appearance.effects.iter().map(|effect| effect.id.clone()).collect()
    }

    fn frame(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        super::super::host::pump(app, &ctx);
    }

    fn hold_ok(app: &VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        let id = app.three_d_dialog.as_ref().unwrap().id;
        assert!(!app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id)));
    }

    #[test]
    fn three_d_ownership_preview_resumes_only_in_the_opening_drawing() {
        let (mut app, original) = drawing();
        open_effect(&mut app, true);
        frame(&mut app);
        assert_eq!(applied(&app, original), [EXTRUDE]);
        let opening_document = read(&app.three_d_dialog.as_ref().unwrap().data).doc.clone().unwrap();
        let other = second_drawing(&mut app);
        frame(&mut app);
        assert!(applied(&app, other).is_empty(), "3D preview reached the other drawing");
        assert!(!app.session.in_interaction());
        assert!(!gizmo_shown(&app));
        assert!(!crate::canvas::revolve_editing(&app));
        let drawn_document = read(&app.three_d_dialog.as_ref().unwrap().data).doc.clone().unwrap();
        assert!(Arc::ptr_eq(&drawn_document, &opening_document), "Map Art keeps the opening document");
        app.run("document.activate", json!({"index": 0})).unwrap();
        frame(&mut app);
        assert_eq!(applied(&app, original), [EXTRUDE]);
        assert!(gizmo_shown(&app));
        assert!(crate::canvas::revolve_editing(&app));
    }

    #[test]
    fn three_d_ownership_ok_refuses_the_other_drawing_and_can_retry() {
        let (mut app, original) = drawing();
        open_effect(&mut app, false);
        hold_ok(&app);
        let other = second_drawing(&mut app);
        let history = app.session.active().unwrap().history.undo.len();
        frame(&mut app);
        assert!(applied(&app, other).is_empty(), "3D OK reached the other drawing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history);
        app.run("document.activate", json!({"index": 0})).unwrap();
        let history = app.session.active().unwrap().history.undo.len();
        hold_ok(&app);
        frame(&mut app);
        assert_eq!(applied(&app, original), [EXTRUDE]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    }

    #[test]
    fn three_d_ownership_cancel_leaves_the_other_drawings_preview_running() {
        let (mut app, _) = drawing();
        open_effect(&mut app, true);
        frame(&mut app);
        second_drawing(&mut app);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let ctx = app.ui_ctx.clone().unwrap();
        let id = app.three_d_dialog.as_ref().unwrap().id;
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
        frame(&mut app);
        assert!(app.session.in_interaction(), "3D Cancel ended the other drawing's edit");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn three_d_ownership_preview_off_preserves_another_drawings_interaction() {
        let (mut app, _) = drawing();
        open_effect(&mut app, true);
        frame(&mut app);
        let other = second_drawing(&mut app);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let ctx = app.ui_ctx.clone().unwrap();
        with_fields(&mut app, |dialog| dialog.set_json_field(&ctx, "preview", json!(false))).unwrap().unwrap();
        frame(&mut app);
        assert!(app.session.in_interaction());
        assert!(app.session.active().unwrap().doc == before);
        assert!(applied(&app, other).is_empty());
    }

    #[test]
    fn three_d_ownership_replacement_keeps_its_own_preview() {
        let (mut app, original) = drawing();
        open_effect(&mut app, true);
        frame(&mut app);
        app.run("effect.dialog", json!({"effect": vectorcraft_effects::REVOLVE})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        with_fields(&mut app, |dialog| dialog.set_json_field(&ctx, "preview", json!(true))).unwrap().unwrap();
        frame(&mut app);
        assert!(app.three_d_dialog.is_some(), "a replaced 3D dialog's Cancel removed the new opening");
        assert_eq!(applied(&app, original), [vectorcraft_effects::REVOLVE]);
        hold_ok(&app);
        frame(&mut app);
        assert_eq!(applied(&app, original), [vectorcraft_effects::REVOLVE]);
    }

    #[test]
    fn three_d_ownership_new_graphics_context_rolls_back_the_old_preview_and_keeps_the_new_opening() {
        let (mut app, original) = drawing();
        open_effect(&mut app, true);
        frame(&mut app);
        assert_eq!(applied(&app, original), [EXTRUDE]);

        app.adopt_context(&crate::testing::ui_context());
        frame(&mut app);
        assert!(!app.session.in_interaction(), "the old context's 3D preview is still running");
        assert!(app.three_d_dialog.is_none());
        assert!(applied(&app, original).is_empty());

        open_effect(&mut app, true);
        frame(&mut app);
        assert!(app.three_d_dialog.is_some(), "the old opening's Cancel removed the new opening");
        assert_eq!(applied(&app, original), [EXTRUDE]);
        let history = app.session.active().unwrap().history.undo.len();
        hold_ok(&app);
        frame(&mut app);
        assert_eq!(applied(&app, original), [EXTRUDE]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    }

    #[test]
    fn three_d_ownership_ok_refuses_the_reloaded_drawing() {
        let (mut app, original) = drawing();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let folder = vectorcraft_testkit::TempDir::new("three-d-opening-revert");
        let path = folder.join("drawing.vectorcraft");
        app.run("file.saveAs", json!({"path": path})).unwrap();
        rectangle(&mut app, 80);
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let source = app.session.active().unwrap();
        let (uid, generation) = (source.uid, source.reverts);
        open_effect(&mut app, false);
        hold_ok(&app);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let reloaded = app.session.active().unwrap();
        assert_eq!(reloaded.uid, uid);
        assert_ne!(reloaded.reverts, generation);
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let history = app.session.active().unwrap().history.undo.len();
        frame(&mut app);
        assert!(applied(&app, original).is_empty(), "3D OK reached the reloaded drawing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history);
        open_effect(&mut app, false);
        hold_ok(&app);
        frame(&mut app);
        assert_eq!(applied(&app, original), [EXTRUDE]);
    }
}

#[cfg(test)]
mod place_tests {
    use super::tests_support::ThreeD;
    use super::*;
    use serde_json::json;

    /// The rect of the one dialog shown.
    fn dialog_rect(h: &ThreeD) -> egui::Rect {
        let dialogs = h.fixture.by_role(craft::ui::contract::Role::DIALOG);
        assert_eq!(dialogs.len(), 1, "the 3D dialog is the one dialog shown");
        dialogs[0].rect
    }

    /// The dialog opens a section's gap in from the window's end edge, where the 3D panel docks: the right edge, or
    /// the left one in a right-to-left interface.
    #[test]
    fn the_dialog_opens_at_the_end_edge_of_the_window() {
        for rtl in [false, true] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.session.prefs.ui_direction = if rtl { "rtl" } else { "ltr" }.to_owned();
            app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
            app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
            let mut h = ThreeD::new(app);
            h.settle();
            h.open(json!({"effect": vectorcraft_effects::EXTRUDE, "item": null}));
            h.settle();
            let window = h.fixture.ctx().content_rect();
            let (ok, cancel) = (h.target("OK").rect, h.target("Cancel").rect);
            let middle = window.center().x;
            let dialog = dialog_rect(&h);
            let gap = if rtl { dialog.left() - window.left() } else { window.right() - dialog.right() };
            let section = Env::of_root(h.fixture.ctx()).tokens.space.gap.section;
            assert!((gap - section).abs() < 1.0, "rtl {rtl}: {dialog:?} stands {gap} from the edge of {window:?}, not {section}");
            if rtl {
                assert!(ok.right() < middle && cancel.right() < middle, "rtl: OK {ok:?} and Cancel {cancel:?} are in the left half of {window:?}");
            } else {
                assert!(ok.left() > middle && cancel.left() > middle, "ltr: OK {ok:?} and Cancel {cancel:?} are in the right half of {window:?}");
            }
        }
    }

    fn localized_drawing() -> ThreeD {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.prefs.interface_language = "de".to_owned();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
        ThreeD::new(app)
    }

    fn open_localized_dialog(effect: &str, room: egui::Vec2) -> ThreeD {
        let mut h = localized_drawing();
        h.fixture.window(room);
        h.settle();
        h.open(json!({"effect": effect, "item": null}));
        h
    }

    fn assert_footer_inside(h: &ThreeD, dialog: egui::Rect, effect: &str, page: &str) {
        for label in ["OK", tl!("Cancel")] {
            let rect = h.target(label).rect;
            assert!(rect.is_positive() && dialog.contains_rect(rect), "{effect} {page}: {label} {rect:?} in {dialog:?}");
        }
    }

    /// Every localized 3D dialog page, including Map Art, fits the themed line width and leaves room for the
    /// canvas, with OK and Cancel visible below the rows.
    #[test]
    fn every_page_of_the_dialog_is_as_wide_as_its_rows() {
        for effect in vectorcraft_effects::effect_catalog().into_iter().map(|info| info.id).filter(|id| vectorcraft_effects::is_three_d(id)) {
            let mut h = open_localized_dialog(effect, egui::vec2(1440.0, 900.0));
            let window = h.fixture.ctx().content_rect();
            let line = Env::of_root(h.fixture.ctx()).tokens.size.dialog.wrap;
            let mut pages: Vec<_> = revolve::pages(effect, Place::Dialog).into_iter().map(|(page, _)| page).collect();
            if vectorcraft_effects::takes_map_art(effect) {
                pages.push(MAP_ART_PAGE);
            }
            for page in pages {
                h.set("__page", json!(page));
                let dialog = dialog_rect(&h);
                assert!(dialog.width() <= window.width() / 3.0, "{effect} {page}: {dialog:?} in {window:?}");
                assert!(dialog.width() <= line + 0.5, "{effect} {page}: {dialog:?} exceeds the {line}-point line");
                assert_footer_inside(&h, dialog, effect, page);
            }
        }
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_line_width_on_the_resize_frame() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(1440.0, 900.0));
        h.set("__page", json!("object"));
        let initial_width = dialog_rect(&h).width();
        let line = Env::of_root(h.fixture.ctx()).tokens.size.dialog.wrap;
        // Check the resize frame before an extra pass can correct its layout.
        h.fixture.ctx().options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
        for width in [1920.0, 1440.0] {
            h.fixture.room(egui::vec2(width, 900.0)).frame(Vec::new());
            let dialog = dialog_rect(&h);
            assert!(dialog.width() <= line + 0.5, "at {width} points the dialog {dialog:?} exceeds the {line}-point line");
            assert!(dialog.width() + 0.5 >= initial_width, "at {width} points the dialog {dialog:?} is squeezed from {initial_width}");
            assert_footer_inside(&h, dialog, effect, "object");
        }
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_line_width_before_canvas_layout() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = localized_drawing();
        {
            let mut app = h.app();
            app.adopt_context(h.fixture.ctx());
            assert!(app.canvas_view().is_none(), "the canvas has not laid out");
            app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        }
        h.settle();
        h.set("__page", json!("object"));
        let dialog = dialog_rect(&h);
        let line = Env::of_root(h.fixture.ctx()).tokens.size.dialog.wrap;
        assert!(dialog.width() <= line + 0.5, "the dialog {dialog:?} exceeds the {line}-point line");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_width_cap_in_a_narrow_window() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(500.0, 900.0));
        h.set("__page", json!("object"));
        let window = h.fixture.ctx().content_rect();
        let dialog = dialog_rect(&h);
        assert!(dialog.width() <= window.width() * 0.8 + 0.5, "the dialog {dialog:?} exceeds its width cap in {window:?}");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_height_cap_in_a_short_window() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(1440.0, 600.0));
        h.set("__page", json!("object"));
        let window = h.fixture.ctx().content_rect();
        let dialog = dialog_rect(&h);
        assert!(dialog.height() <= window.height() * 0.9 + 0.5, "the dialog {dialog:?} exceeds its height cap in {window:?}");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }
}
