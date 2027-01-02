//! Object → Flatten Transparency: a preset, the raster/vector balance, the resolutions and the
//! outline and preserve options, previewed live on the canvas (off at first: flattening complex
//! art takes a while); OK keeps the result as one undo step (`object.flattenTransparency`). The
//! presets row saves the options as a preset, and renames or deletes a saved one (`flattener.presets.save`,
//! `flattener.presets.delete`).
//!
//! Fields: `preset` (a built-in or saved preset's name: setting it loads its options), the option
//! keys of [`FlattenOptions`] (`balance`, `lineArtPpi`, `gradientPpi`, `textToOutlines`,
//! `strokesToOutlines`, `clipComplexRegions`, `antiAlias`, `preserveAlpha`, `preserveOverprints`)
//! and `preview`.

use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::fileio::pdf;
use vectorcraft_engine::cmd::{FlattenOptions, FlattenerPreset, bristle_strokes};
use vectorcraft_pdf::Overprint;

use craft::ui::contract::{Bind, TooltipSpec};
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, HostedPdfExport, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::patterns::presets::{NamedPresetEvent, PresetFns, PresetPicker, PresetRow, PresetRowMenu, PresetSource};
use craft::ui::runtime::env::{Env, UnitKind};
use craft::ui::value_drag::SliderScale;

use super::form;
use super::host::{HeldOptions, open_held_with};
use super::preview::LivePreview;
use super::save_pdf::SavePdfJob;
use crate::VectorcraftApp;

/// The key of the Flatten Transparency dialog.
const KEY: &str = "flattenTransparency";

const CMD: &str = "object.flattenTransparency";

/// The name of the preview's interaction.
const LABEL: &str = "Flatten Transparency";

/// The switches the PDF 1.3 writer sets itself, which Custom Transparency Flattener Options show
/// but can't change: rasterized areas are always clipped to their regions and keep no alpha, and
/// overprints are kept only with Overprint set to Preserve.
pub(crate) const FIXED: [&str; 3] = ["clipComplexRegions", "preserveAlpha", "preserveOverprints"];

/// The `preserveOverprints` value Custom Transparency Flattener Options opened on, before
/// Overprint applies to it.
const KEPT_OVERPRINTS: &str = "__keptOverprints";

/// The key of Custom Transparency Flattener Options.
const CUSTOM_KEY: &str = "pdfFlattenerOptions";

/// The holder of the open Flatten Transparency: the live preview must outlive the frame that
/// opened the dialog.
#[derive(Default)]
pub struct FlattenDialog {
    /// The open dialog.
    pub open: Option<Open>,
}

/// An open Flatten Transparency.
pub struct Open {
    /// The dialog on the host.
    pub id: DialogId,
    /// The drawing the dialog opened on and its revert count then.
    source: Option<(u64, u64)>,
    preview: LivePreview,
    /// The UI language and saved options last supplied to this dialog's preset list.
    listed_presets: Option<(crate::i18n::Lang, Vec<FlattenerPreset>)>,
}

impl Open {
    /// Is the active drawing the one the dialog opened on, as it was then? Another drawing, or
    /// the same one reverted meanwhile, is the refusal.
    fn check_source(&self, app: &VectorcraftApp) -> Result<(), String> {
        let active = app.session().active().map(|doc| (doc.uid, doc.reverts));
        match (active, self.source) {
            (Some(now), Some(source)) if now == source => Ok(()),
            (Some((uid, _)), Some((source, _))) if uid == source => {
                Err(tl_later!("The document was reverted. Reopen this dialog to continue.").into())
            }
            _ => Err(tl_later!("Return to the original drawing to flatten its transparency").into()),
        }
    }

    /// Is the interaction running in the opening drawing this dialog's preview?
    fn owns_preview(&self, app: &VectorcraftApp) -> bool {
        self.check_source(app).is_ok()
            && app
                .session()
                .active()
                .and_then(|doc| doc.interaction.as_ref())
                .is_some_and(|interaction| interaction.preview.as_ref().map_or_else(|| interaction.label == LABEL, |(command, _)| command == CMD))
    }

    /// Rolls the preview back, leaving any other drawing's interaction alone.
    fn cancel_preview(self, app: &mut VectorcraftApp) {
        if self.owns_preview(app) {
            self.preview.cancel(app);
        }
    }
}

/// Write `o` into the option fields.
pub(crate) fn put_options(fields: &mut Map<String, Value>, o: &FlattenOptions) {
    if let Value::Object(m) = serde_json::to_value(o).unwrap_or_default() {
        fields.extend(m);
    }
}

/// `o` as the values of the [`option_params`] rows.
pub fn option_fields(o: &FlattenOptions) -> DialogFields {
    let mut map = Map::new();
    put_options(&mut map, o);
    form::fields_of(&option_params(&[], ""), &map)
}

/// The flattener options as Flatten Transparency, the preset manager and the Flattener Preview
/// panel edit them: the raster/vector balance, both resolutions and the six switches. The switches
/// named in `fixed` show but can't be changed (the file format or another control sets them);
/// `reasons` is what their tooltip says.
pub fn option_params(fixed: &[&str], reasons: &'static str) -> Vec<Param> {
    let d = FlattenOptions::default();
    let ppi = |key, label, default| Param::number(key, label, default, 1.0, 0).bounds(Some(1.0), Some(2400.0)).unit(UnitKind::PixelsPerInch);
    let switches = [
        ("textToOutlines", tl!("Convert All Text to Outlines")),
        ("strokesToOutlines", tl!("Convert All Strokes to Outlines")),
        ("clipComplexRegions", tl!("Clip Complex Regions")),
        ("antiAlias", tl!("Anti-alias Rasters")),
        ("preserveAlpha", tl!("Preserve Alpha Transparency")),
        ("preserveOverprints", tl!("Preserve Overprints and Spot Colors")),
    ];
    let mut params = vec![
        Param::new("balance", tl!("Raster/Vector Balance:"), ParamKind::range(0.0, 100.0, d.balance, SliderScale::Linear))
            .marks_labelled([(0.0, tl!("Rasters")), (100.0, tl!("Vectors"))]),
        ppi("lineArtPpi", tl!("Line Art and Text Resolution:"), d.line_art_ppi),
        ppi("gradientPpi", tl!("Gradient and Mesh Resolution:"), d.gradient_ppi),
    ];
    params.extend(switches.into_iter().map(|(key, label)| {
        let row = Param::new(key, label, ParamKind::bool(false));
        if fixed.contains(&key) {
            row.enabled_when_in(key, std::iter::empty::<FieldValue>()).tooltip(TooltipSpec::new(reasons).disabled_text(reasons))
        } else {
            row
        }
    }));
    params
}

/// Is `name` a built-in flattener preset's?
pub fn is_builtin(name: &str) -> bool {
    FlattenOptions::PRESETS.iter().any(|id| FlattenOptions::preset_label(id) == Some(name))
}

/// The presets the session lists, as (name, shown name): a built-in preset's name is translated.
pub fn preset_names(app: &VectorcraftApp) -> Vec<(String, String)> {
    let shown = |name: &str| if is_builtin(name) { tl!(name).to_string() } else { name.to_string() };
    app.session().flattener_presets().iter().map(|p| (p.name.clone(), shown(&p.name))).collect()
}

/// The rows of (name, shown name) pairs.
fn name_rows(names: &&[(String, String)], _: &Env) -> Vec<PresetRow<String>> {
    names.iter().map(|(name, shown)| PresetRow::item(name.clone(), shown.clone(), 0)).collect()
}

/// What a presets row takes: the rows, the values each applies, and the built-in names.
pub(crate) type PresetRows = (Vec<PresetRow<String>>, Vec<(String, DialogFields)>, Vec<String>);

/// The presets the session lists, as what a presets row takes: the rows (the built-in ones
/// translated), the values each applies, and the built-in names.
pub fn preset_rows(app: &VectorcraftApp) -> PresetRows {
    let presets = app.session().flattener_presets();
    let rows = preset_names(app).into_iter().map(|(name, shown)| PresetRow::item(name, shown, 0)).collect();
    let values = presets.iter().map(|p| (p.name.clone(), option_fields(&p.options))).collect();
    let built_in = presets.iter().filter(|p| is_builtin(&p.name)).map(|p| p.name.clone()).collect();
    (rows, values, built_in)
}

/// A picker over `presets` ([`preset_names`]) bound to the text field `key`, for a `Param::custom`
/// row. While `custom` is true no preset is current and the picker shows `[Custom]`.
pub fn preset_picker(ui: &mut egui::Ui, fields: &mut DialogFields, key: &str, presets: &[(String, String)], custom: bool) -> egui::Response {
    let current = if custom { None } else { fields.text(key).map(str::to_string) };
    let mut value = current.clone();
    let source = PresetSource::new(presets, PresetFns::new(name_rows).can_rename(|_, _| false).can_delete(|_, _| false));
    let out = PresetPicker::new(tl!("Preset:"), Bind::bound(&mut value), &source, Bind::kept())
        .placeholder(tl!("[Custom]"))
        .row_menu(PresetRowMenu::Off)
        .show(ui);
    if value != current
        && let Some(name) = value
    {
        fields.set(key, name);
    }
    out.edit.response
}

/// `o` as the PDF 1.3 writer flattens with it (see [`FIXED`]).
pub(crate) fn as_written(o: &mut FlattenOptions, overprint: Overprint) {
    o.clip_complex_regions = true;
    o.preserve_alpha = false;
    o.preserve_overprints &= overprint != Overprint::Discard;
}

/// The name of the flattener preset Save PDF `parent` flattens with, as the list names it.
pub fn preset_name(parent: &HostedPdfExport) -> String {
    let name = parent.settings().flattener_preset.trim();
    let name = if name.is_empty() { pdf::DEFAULT_FLATTENER } else { name };
    FlattenOptions::preset_label(&name.to_ascii_lowercase()).unwrap_or(name).to_string()
}

/// Custom Transparency Flattener Options over Save PDF `parent`, on the options it flattens with:
/// the job's own, else its preset's (`saved` lists them; the default preset's when it is gone).
// PLAN: `ctx` added to the contract signature: `HostedParamDialog::new` needs it.
pub fn custom_dialog(ctx: &egui::Context, parent: &HostedPdfExport, job: &SavePdfJob, saved: &[(String, DialogFields)]) -> HostedParamDialog {
    let params = option_params(&[], "");
    let name = preset_name(parent);
    let listed = || {
        let (_, fields) = saved.iter().find(|(n, _)| n.eq_ignore_ascii_case(&name))?;
        FlattenOptions::from_params_with(&Value::Object(form::json_of(&params, fields)), &[]).ok()
    };
    let mut o = job.flattener.clone().or_else(listed).unwrap_or_else(|| FlattenOptions::preset(pdf::DEFAULT_FLATTENER).unwrap_or_default());
    let kept = o.preserve_overprints;
    as_written(&mut o, parent.settings().advanced.overprint);
    let mut fields = option_fields(&o);
    fields.set(KEPT_OVERPRINTS, kept);
    HostedParamDialog::new(ctx, CUSTOM_KEY, fields, |fields| {
        ParamDialog::new(
            CUSTOM_KEY,
            tl!("Custom Transparency Flattener Options"),
            option_params(&FIXED, tl!("PDF 1.3 files clip rasterized areas to their regions, and Overprint sets whether overprints are kept.")),
        )
        .values(Bind::bound(fields))
    })
}

/// OK of Custom Transparency Flattener Options: `job` flattens with these `fields` over its
/// preset (High Resolution when a saved preset was deleted meanwhile; then the result is `true`:
/// the caller blanks the parent's preset name). Options equal to the preset's leave the preset
/// alone; bad options are the refusal.
pub fn apply_custom(job: &mut SavePdfJob, parent: &HostedPdfExport, fields: &DialogFields, saved: &[FlattenerPreset]) -> Result<bool, String> {
    let mut o = FlattenOptions::from_params_with(&Value::Object(form::json_of(&option_params(&[], ""), fields)), &[])?;
    let name = preset_name(parent);
    let kept = fields.bool(KEPT_OVERPRINTS).or_else(|| {
        let custom = job.flattener.as_ref().and_then(|f| serde_json::to_value(f).ok());
        FlattenOptions::for_export(Some(&name), custom.as_ref(), saved).ok().map(|before| before.preserve_overprints)
    });
    let (base, deleted) = match FlattenOptions::find_preset(&name, saved) {
        Some(base) => (base, false),
        None => (FlattenOptions::preset(pdf::DEFAULT_FLATTENER).unwrap_or_default(), true),
    };
    // The writer sets the first two itself, so they take the preset's values: options that
    // otherwise match the preset leave its name showing. The writer keeps overprints only where the
    // options and Overprint both keep them, so the options keep the value they opened with, even
    // when their preset was deleted, changed or made again under its name meanwhile.
    o.clip_complex_regions = base.clip_complex_regions;
    o.preserve_alpha = base.preserve_alpha;
    o.preserve_overprints = kept.unwrap_or(o.preserve_overprints);
    job.flattener = (o != base).then_some(o);
    Ok(deleted)
}

/// Open Flatten Transparency for the selection with the default preset. A line under the options
/// gives the warning about a document with many bristle brush strokes.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx().ok_or("no window")?;
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    let bristles = app.session().active().and_then(|state| bristle_strokes::warning(&state.doc));
    let dialog = HostedParamDialog::new(&ctx, KEY, option_fields(&FlattenOptions::default()), move |fields| {
        let mut params = option_params(&[], "");
        params.extend(bristles.map(|warning| {
            let shown = crate::i18n::message(crate::i18n::current(), warning);
            Param::content_line("bristleStrokes", format!("⚠ {shown}"))
        }));
        let dialog = ParamDialog::new(KEY, tl!("Flatten Transparency"), params).values(Bind::bound(fields)).previews(true);
        match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    })
    // Flattening complex art is slow: the preview waits until it is turned on.
    .preview_off();
    let held = HeldOptions {
        parent: None,
        cancel: Some(Box::new(|app: &mut VectorcraftApp| {
            if let Some(open) = app.flatten_dialog_open_mut().take() {
                open.cancel_preview(app);
            }
        })),
    };
    let source = app.session().active().map(|doc| (doc.uid, doc.reverts));
    let id = open_held_with(app, dialog, ok, held).ok_or("no window")?;
    *app.flatten_dialog_open_mut() = Some(Open { id, source, preview: LivePreview::default(), listed_presets: None });
    Ok(json!({ "dialog": KEY }))
}

/// The `object.flattenTransparency` parameters the fields hold.
fn command_params(params: &[Param], fields: &DialogFields, saved: &[FlattenerPreset]) -> Result<Value, String> {
    let o = FlattenOptions::from_params_with(&Value::Object(form::json_of(params, fields)), saved)?;
    let mut map = Map::new();
    put_options(&mut map, &o);
    Ok(Value::Object(map))
}

/// OK: flatten with the dialog's options, keeping the preview as the one undo step. A refusal
/// keeps the dialog open with its reason, still on the drawing it opened on; OK in another drawing
/// is refused.
fn ok(app: &mut VectorcraftApp, result: &ParamResult) -> Result<(), String> {
    let params = command_params(&option_params(&[], ""), &result.fields, &app.session().prefs.flattener_presets)?;
    let Some(mut open) = app.flatten_dialog_open_mut().take() else { return Err("the Flatten Transparency dialog is closed".into()) };
    if let Err(why) = open.check_source(app) {
        *app.flatten_dialog_open_mut() = Some(open);
        return Err(why);
    }
    let preview = if open.owns_preview(app) { std::mem::take(&mut open.preview) } else { LivePreview::default() };
    let committed = preview.commit(app, CMD, params).map(|_| ());
    if let Err(e) = &committed {
        app.status(e.clone());
        *app.flatten_dialog_open_mut() = Some(open);
    }
    committed
}

/// Gives the dialog `id` the session's flattener presets.
fn list_presets(app: &VectorcraftApp, host: &mut craft::ui::dialog::DialogHost, id: DialogId) {
    if let Some(d) = host.get_mut_by_id::<HostedParamDialog>(id) {
        let (rows, values, built_in) = preset_rows(app);
        d.set_presets(rows, values, built_in);
    }
}

/// Saves `params` as the preset `name` and selects it in the dialog `id`; a refusal (a built-in
/// name) goes to the status bar.
fn create(app: &mut VectorcraftApp, ctx: &egui::Context, id: DialogId, params: Value, name: &str) {
    let Value::Object(mut p) = params else { return };
    p.insert("name".into(), json!(name));
    match app.run("flattener.presets.save", Value::Object(p)) {
        Ok(r) => {
            let saved = r["name"].as_str().unwrap_or(name).to_string();
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| {
                    list_presets(app, host, id);
                    // A dialog that closed meanwhile has nothing to select in.
                    let _ = host.set_json_field(ctx, id, "preset", json!(saved));
                });
            }
        }
        Err(e) => app.status(e),
    }
}

/// Once per frame: lists the presets, runs the live preview for the dialog's values and saves the
/// presets the user created.
pub fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(open) = app.flatten_dialog_open().as_ref() else { return };
    let id = open.id;
    let Some(dialogs) = app.dialogs() else { return };
    let language = crate::i18n::current();
    let refresh = open.listed_presets.as_ref().is_none_or(|(lang, saved)| *lang != language || saved != &app.session().prefs.flattener_presets);
    let params = option_params(&[], "");
    let seen = dialogs.with(|host| {
        if refresh {
            list_presets(app, host, id);
        }
        host.get_mut_by_id::<HostedParamDialog>(id).map(|d| (d.is_previewing(), d.fields().clone(), d.take_preset_events()))
    });
    let Some((previewing, fields, events)) = seen else { return };
    let options = command_params(&params, &fields, &app.session().prefs.flattener_presets);
    if let Some(mut open) = app.flatten_dialog_open_mut().take() {
        if refresh {
            open.listed_presets = Some((language, app.session().prefs.flattener_presets.clone()));
        }
        // In another drawing the preview waits; the switch rolled the shown one back.
        if !open.owns_preview(app) {
            open.preview = LivePreview::default();
        }
        if open.check_source(app).is_ok() {
            match &options {
                Ok(p) => {
                    // The answer is the preview's own; a refusal reaches the status bar inside `run`.
                    let _ = open.preview.run(app, previewing, LABEL, CMD, p);
                }
                // Invalid values keep the last preview; with the preview off there is nothing to keep.
                Err(_) if previewing => {}
                Err(_) => {
                    let _ = open.preview.run(app, false, LABEL, CMD, &Value::Null);
                }
            }
        }
        *app.flatten_dialog_open_mut() = Some(open);
    }
    for event in events {
        match event {
            NamedPresetEvent::Create { name, .. } => match &options {
                Ok(p) => create(app, ctx, id, p.clone(), &name),
                Err(e) => app.status(e.clone()),
            },
            NamedPresetEvent::Rename { key, text, .. } => edit(app, id, "flattener.presets.save", json!({"name": key, "newName": text})),
            NamedPresetEvent::Delete(name) => edit(app, id, "flattener.presets.delete", json!({"name": name})),
            _ => {}
        }
    }
}

/// Runs the preset command `command` and lists the presets it leaves in the dialog `id`; a refusal goes to the status
/// bar.
fn edit(app: &mut VectorcraftApp, id: DialogId, command: &str, params: Value) {
    if let Err(e) = app.run(command, params) {
        app.status(e);
        return;
    }
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| list_presets(app, host, id));
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{DialogFields, DialogId, FlattenerPreset, Param, Value, VectorcraftApp};

    /// `command_params` of this module.
    pub fn command_params(params: &[Param], fields: &DialogFields, saved: &[FlattenerPreset]) -> Result<Value, String> {
        super::command_params(params, fields, saved)
    }

    /// `create` of this module.
    pub fn create(app: &mut VectorcraftApp, ctx: &egui::Context, id: DialogId, params: Value, name: &str) {
        super::create(app, ctx, id, params, name)
    }
}
