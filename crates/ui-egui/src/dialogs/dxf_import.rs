//! DXF Import Options: opening or placing a DXF or DWG drawing asks which layout to import (model space
//! or a paper layout, previewed), its scale (fitted to the artboard, or 1 unit of the art = N
//! drawing units: by default the drawing at 1:1 in its own unit), whether lineweights scale with
//! it, whether it is centred, and whether its layers merge into one.
//!
//! Fields: `mode` (`open` | `place`), `layouts` (model space first), `units` and `version` (what
//! the drawing declares), and the `dxf` options of `document.open`: `layout`, `fit`, `unit` (a
//! unit name), `scale`, `scaleLineweights`, `center`, `mergeLayers`. The file, its name and path
//! and the other `file.place` params stay with the dialog's OK, which opens or places the drawing
//! and remembers the fit, lineweight, centring and layer choices for the next one; errors keep
//! the dialog open.

use std::sync::Arc;

use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, HoldsOk, StackDialog, dialog_id};
use craft::ui::display::{Picture, PictureSize, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ThumbSize;
use craft::ui::pickers::Select;
use craft::ui::primitives::textures::Revision;
use craft::ui::runtime::env::Label;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::text::NumberField;
use egui::{Color32, ColorImage, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_engine::cmd::fileio;

use super::host::open_held;
use super::import_pdf::{DialogFile, other_place_params, place_source, render_preview, with_file};
use crate::{VectorcraftApp, io};

pub const KIND: &str = "dxfImport";

/// The choices the next drawing starts from (the scale belongs to each drawing's units).
const REMEMBERED: [&str; 4] = ["fit", "scaleLineweights", "center", "mergeLayers"];

/// What DXF Import Options answers with.
#[derive(Clone, PartialEq)]
pub struct DxfChoices {
    /// The layout to import: `Model` or a paper layout's name.
    pub layout: String,
    /// Scale to Fit Artboard.
    pub fit: bool,
    /// The unit of the art in `1 unit = scale drawing units`.
    pub unit: Unit,
    /// The drawing units one unit of the art stands for.
    pub scale: f64,
    /// Whether lineweights scale with the drawing.
    pub scale_lineweights: bool,
    /// Whether the art is centred.
    pub center: bool,
    /// Whether the layers merge into one.
    pub merge_layers: bool,
}

impl Default for DxfChoices {
    fn default() -> Self {
        DxfChoices {
            layout: "Model".into(),
            fit: false,
            unit: Unit::Millimeters,
            scale: 1.0,
            scale_lineweights: false,
            center: true,
            merge_layers: false,
        }
    }
}

/// What the dialog's OK needs besides its choices.
struct Source {
    /// The `file.place` params the drawing is placed with; `None` opens it.
    place: Option<Value>,
    name: String,
    path: Option<String>,
    file: Arc<DialogFile>,
    /// What a DWG drawing converted off the UI thread brings.
    converted: Option<Converted>,
}

/// A DWG drawing converted off the UI thread ([`converted`]).
pub(crate) struct Converted {
    /// Its conversion, kept while the dialog is open, and for a place until the place's read is
    /// done ([`crate::placing::Placing::keep_next`]), so that its previews, its OK and that read
    /// read the drawing without converting it again.
    held: vectorcraft_cad::dwg::Held,
    /// Where it is placed, taken when Place started; `None` when it opens.
    placement: Option<crate::opening::Placement>,
}

/// The DXF Import Options dialog: the layout preview and what the drawing declares on the left, the
/// choices on the right. OK files the choices for the app, which imports and answers; an error stays
/// under the choices until one changes.
pub struct DxfImportDialog {
    id: DialogId,
    placing: bool,
    file: Arc<DialogFile>,
    layouts: Vec<String>,
    units: String,
    version: String,
    choices: DxfChoices,
    opening: DxfChoices,
    /// The picture of the layout the pump rendered last, with the layout's revision.
    preview: Option<(Revision, Arc<ColorImage>)>,
    held: HeldAnswer<DxfChoices>,
}

impl DxfImportDialog {
    /// The dialog for `file`'s `info`, starting from `choices`.
    fn new(placing: bool, file: Arc<DialogFile>, info: &vectorcraft_cad::DxfInfo, choices: DxfChoices) -> Self {
        let text = |v: Value| match v {
            Value::String(s) => s,
            other => other.to_string(),
        };
        DxfImportDialog {
            id: dialog_id(KIND),
            placing,
            file,
            layouts: info.layouts.clone(),
            units: text(json!(info.units)),
            version: text(json!(info.version)),
            opening: choices.clone(),
            choices,
            preview: None,
            held: HeldAnswer::new(),
        }
    }

    /// The revision of the shown layout while its picture has not been handed over ([`set_preview`](Self::set_preview)).
    pub fn wanted_preview(&self) -> Option<Revision> {
        let wanted = Revision::of(&self.choices.layout);
        self.preview.as_ref().is_none_or(|(shown, _)| *shown != wanted).then_some(wanted)
    }

    /// Hands over the picture of the layout whose revision is `key`.
    pub fn set_preview(&mut self, key: Revision, image: Arc<ColorImage>) {
        self.preview = Some((key, image));
    }
}

impl StackDialog for DxfImportDialog {
    type Result = DxfChoices;

    fn id(&self) -> DialogId {
        self.id
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<DxfChoices>> {
        // The app accepted the held OK: this pass closes the dialog with it. A measuring run closes nothing.
        let finish = self.held.is_accepted() && !craft::ui::runtime::measure::active(ui.ctx());
        let refusal = self.held.refusal().map(|(reason, refused)| (reason.clone(), refused.clone()));
        let title = if self.placing { tl!("Place DXF") } else { tl!("DXF Import Options") };
        let layouts: Vec<Entry<String>> = self.layouts.iter().map(|l| Entry::new(l.clone(), l.clone())).collect();
        let units: Vec<Entry<Unit>> = Unit::ALL.iter().filter(|u| **u != Unit::FeetInches).map(|u| Entry::new(*u, u.label())).collect();
        let (revision, image) = match &self.preview {
            Some((revision, image)) => (*revision, Some(image.clone())),
            None => (Revision::default(), None),
        };
        let picture = || image.as_ref().map_or_else(|| ColorImage::filled([1, 1], Color32::TRANSPARENT), |i| ColorImage::clone(i));
        let declared = format!("DXF {} · {}", self.version, self.units);
        let (token, scale_range) = (self.file.token, *vectorcraft_cad::SCALE_RANGE.start()..=*vectorcraft_cad::SCALE_RANGE.end());
        let shown = craft::ui::patterns::form_dialogs::FormDialog::new(title, Bind::bound(&mut self.choices))
            .opening(self.opening.clone())
            .accept_stays_open(true)
            .ok_enabled(!self.held.is_waiting())
            .show(ui, |ui, form, c| {
                Row::new().show(ui, |ui, _| {
                    Stack::new().show(ui, |ui, _| {
                        Picture::new(tl!("Preview"), token, &picture).revision(revision).extent(PictureSize::Thumb(ThumbSize::Large)).show(ui);
                        Text::new(declared.clone()).show(ui);
                    });
                    Stack::new().show(ui, |ui, _| {
                        Field::new(tl!("Layout")).show(ui, |ui, _| {
                            if let Some(layout) =
                                Select::new(tl!("Layout"), Bind::given(c.layout.clone()), &layouts).show(ui).events.landed().cloned()
                            {
                                c.layout = layout;
                            }
                        });
                        FieldGroup::new(tl!("Scaling")).show(ui, |ui, _| {
                            if let Some(fit) =
                                craft::ui::choice::Checkbox::new(Bind::given(c.fit)).label(tl!("Scale to Fit Artboard")).show(ui).value().copied()
                            {
                                c.fit = fit;
                            }
                            Field::new(tl!("Scale")).show(ui, |ui, _| {
                                Row::new().show(ui, |ui, _| {
                                    Text::new("1").show(ui);
                                    if let Some(unit) =
                                        Select::new(tl!("Unit"), Bind::given(c.unit), &units).enabled(!c.fit).show(ui).events.landed().copied()
                                    {
                                        c.unit = unit;
                                    }
                                    Text::new("=").show(ui);
                                    let scale = NumberField::new(tl!("Scale"), Bind::given(Some(c.scale)))
                                        .range(scale_range.clone())
                                        .enabled(!c.fit)
                                        .show(ui)
                                        .edit
                                        .events
                                        .landed()
                                        .copied()
                                        .flatten();
                                    if let Some(scale) = scale {
                                        c.scale = scale;
                                    }
                                    Text::new(tl!("Units")).show(ui);
                                });
                            });
                            if let Some(on) = craft::ui::choice::Checkbox::new(Bind::given(c.scale_lineweights))
                                .label(tl!("Scale Lineweights"))
                                .show(ui)
                                .value()
                                .copied()
                            {
                                c.scale_lineweights = on;
                            }
                        });
                        FieldGroup::new(tl!("Options")).show(ui, |ui, _| {
                            if let Some(on) =
                                craft::ui::choice::Checkbox::new(Bind::given(c.center)).label(tl!("Center Artwork")).show(ui).value().copied()
                            {
                                c.center = on;
                            }
                            if let Some(on) =
                                craft::ui::choice::Checkbox::new(Bind::given(c.merge_layers)).label(tl!("Merge Layers")).show(ui).value().copied()
                            {
                                c.merge_layers = on;
                            }
                        });
                    });
                });
                if let Some((reason, _)) = refusal.as_ref().filter(|(_, refused)| refused == c) {
                    Text::new(reason.clone()).show(ui);
                }
                if finish {
                    form.request_close_as(CloseReason::Activated);
                }
                true
            });
        if self.held.refusal().is_some_and(|(_, refused)| *refused != self.choices) {
            self.held.clear_refusal();
        }
        // The pass reports a press only in the pass that took the input, so a second pass of the frame files nothing.
        if shown.picked == Some(0) && !self.held.is_waiting() {
            self.held.file(self.choices.clone());
        }
        if finish && shown.closed == Some(CloseReason::Activated) {
            return Some(self.held.finish().map_or(DialogResult::Cancel, DialogResult::Ok));
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    /// OK as the button: files the choices and answers none, and answers the held choices once the app
    /// accepted them.
    fn confirm(&mut self, _: &egui::Context) -> Option<DxfChoices> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        if self.held.is_waiting() {
            return None;
        }
        self.held.file(self.choices.clone());
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        let c = &self.choices;
        Some(json!({
            "mode": if self.placing { "place" } else { "open" },
            "layouts": self.layouts,
            "layout": c.layout,
            "units": self.units,
            "version": self.version,
            "fit": c.fit,
            "unit": c.unit.label(),
            "scale": c.scale,
            "scaleLineweights": c.scale_lineweights,
            "center": c.center,
            "mergeLayers": c.merge_layers,
        }))
    }

    /// The layout is kept as typed: a layout the file lacks is refused when OK imports, with the
    /// dialog still open.
    fn set_json_field(&mut self, ctx: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        let rejected = || FieldRefusal::Rejects(&value).message(field);
        let flag = || value.as_bool().ok_or_else(rejected);
        let c = &mut self.choices;
        match field {
            "layout" => c.layout = value.as_str().ok_or_else(rejected)?.to_owned(),
            "unit" => c.unit = value.as_str().and_then(Unit::named).ok_or_else(rejected)?,
            "scale" => {
                c.scale = value.as_f64().ok_or_else(rejected)?.clamp(*vectorcraft_cad::SCALE_RANGE.start(), *vectorcraft_cad::SCALE_RANGE.end())
            }
            "fit" => c.fit = flag()?,
            "scaleLineweights" => c.scale_lineweights = flag()?,
            "center" => c.center = flag()?,
            "mergeLayers" => c.merge_layers = flag()?,
            _ => return Err(format!("unknown field `{field}`")),
        }
        ctx.request_repaint();
        Ok(())
    }
}

impl HoldsOk for DxfImportDialog {
    type Answer = DxfChoices;

    /// OK always files its choices for the app to judge.
    fn held_ok(self) -> Self {
        self
    }

    fn take_ok(&mut self) -> Option<DxfChoices> {
        self.held.take()
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.held.answer(answer);
    }
}

/// Is `ext` the extension (or format id) of a drawing this dialog opens (DXF, or DWG converted to
/// DXF)?
pub(crate) fn is_drawing_ext(ext: &str) -> bool {
    ext == "dxf" || is_dwg_ext(ext)
}

/// Is `ext` the extension (or format id) of a DWG drawing: `.dwg`, a `.dws` standards file or a
/// `.dwt` template?
pub(crate) fn is_dwg_ext(ext: &str) -> bool {
    fileio::readable_format(ext).is_some_and(|f| fileio::reads_as_dwg(f.id))
}

/// Open `bytes` (or place them with the `file.place` params `place`) through the dialog when they
/// are a DXF or DWG drawing; false when they aren't (or can't be read: the loader then says why).
pub fn offer(app: &mut VectorcraftApp, name: &str, bytes: &[u8], path: Option<String>, place: Option<&Value>) -> bool {
    if fileio::detect(name, bytes).is_none_or(|f| !is_drawing_ext(f.id)) {
        return false;
    }
    let Ok(info) = vectorcraft_cad::info(bytes) else { return false };
    show(app, name, bytes, path, place, &info, None)
}

/// [`offer`] for a file the user opens or places where files are read off the UI thread: a DWG
/// drawing is converted on a job of its own ([`crate::opening::convert_drawing`]) and its dialog
/// opens once that is done ([`converted`]) → true; false when `bytes` aren't a DWG drawing.
pub fn convert_in_background(app: &mut VectorcraftApp, name: &str, bytes: &[u8], path: Option<String>, place: Option<&Value>) -> bool {
    if !vectorcraft_cad::dwg::DECODES || !vectorcraft_cad::is_dwg(bytes) || fileio::detect(name, bytes).is_none_or(|f| !fileio::reads_as_dwg(f.id)) {
        return false;
    }
    crate::opening::convert_drawing(app, name, bytes.to_vec(), path, place.cloned());
    true
}

/// [`offer_place`] for a file the user places where files are read off the UI thread: a DWG
/// drawing is converted first ([`convert_in_background`]) → true; false when `p` names no DWG
/// drawing. Place's checks run first, as for other files read for Place: a bad param, or a
/// selection that `replace` can't swap, is reported in the status bar at once and nothing is
/// converted (true).
pub fn convert_place_in_background(app: &mut VectorcraftApp, p: &Value) -> bool {
    let named = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).map(fileio::extension);
    if !vectorcraft_cad::dwg::DECODES || p.get("dxf").is_some() || !named.as_deref().is_some_and(is_dwg_ext) {
        return false;
    }
    let Some((name, bytes, path)) = place_source(app, p, is_dwg_ext) else { return false };
    if !vectorcraft_cad::is_dwg(&bytes) {
        return false;
    }
    if p.get("replace").and_then(Value::as_bool) == Some(true) {
        // The edit the tool computes on another thread comes first: the object Replace swaps is the
        // one selected after it.
        let r = app.session.finish_tool_edit();
        crate::canvas::apply_requests(app, r);
    }
    if let Err(e) = app.session.prepare_place(p) {
        app.status(e.to_string());
        return true;
    }
    convert_in_background(app, &name, &bytes, path, Some(p))
}

/// A DWG drawing converted off the UI thread ([`convert_in_background`]): its dialog opens, to
/// place it with the `file.place` params `place` where `placement` says, or else to open it (it
/// then goes on the recent files); a drawing that can't be read is reported.
pub(crate) fn converted(
    app: &mut VectorcraftApp,
    name: &str,
    conversion: crate::opening::Conversion,
    path: Option<String>,
    place: Option<&Value>,
    placement: Option<crate::opening::Placement>,
) {
    let (bytes, info) = conversion;
    match info {
        Ok((info, held)) => {
            let opens = place.is_none();
            if show(app, name, &bytes, path.clone(), place, &info, Some(Converted { held, placement }))
                && opens
                && let Some(path) = &path
            {
                io::note_recent(app, path);
            }
        }
        Err(e) if place.is_some() => app.status(e),
        Err(e) => io::report_open_error(app, &fileio::file_name(name), &e),
    }
}

/// Open the dialog for `bytes`, the drawing `info` describes (see [`offer`]), with what its
/// conversion off the UI thread brings, if it was converted there.
fn show(
    app: &mut VectorcraftApp,
    name: &str,
    bytes: &[u8],
    path: Option<String>,
    place: Option<&Value>,
    info: &vectorcraft_cad::DxfInfo,
    converted: Option<Converted>,
) -> bool {
    let mut choices = DxfChoices {
        layout: info.layouts.first().cloned().unwrap_or_else(|| "Model".into()),
        unit: info.unit,
        scale: info.scale,
        ..DxfChoices::default()
    };
    if let Some(last) = app.ui.dxf_import.as_object() {
        let slots = [&mut choices.fit, &mut choices.scale_lineweights, &mut choices.center, &mut choices.merge_layers];
        for (key, slot) in REMEMBERED.into_iter().zip(slots) {
            if let Some(v) = last.get(key).and_then(Value::as_bool) {
                *slot = v;
            }
        }
    }
    let file = DialogFile::new(bytes.to_vec());
    let source = Source { place: place.map(|p| other_place_params(p, &["dxf"])), name: name.to_string(), path, file: file.clone(), converted };
    let dialog = DxfImportDialog::new(place.is_some(), file, info, choices);
    open_held(app, dialog, move |app, choices| confirm(app, &source, choices)).is_some()
}

/// `file.place` with params `p` asks first (true) when they name a `.dxf`, `.dwg`, `.dws` or `.dwt`
/// drawing and no `dxf` options.
pub fn offer_place(app: &mut VectorcraftApp, p: &Value) -> bool {
    let named = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).map(fileio::extension);
    if p.get("dxf").is_some() || !named.as_deref().is_some_and(is_drawing_ext) {
        return false;
    }
    let Some((name, bytes, path)) = place_source(app, p, is_drawing_ext) else { return false };
    offer(app, &name, &bytes, path, Some(p))
}

/// The `dxf` options a drawing `file.place` params `p` name is placed with when Show Import Options
/// is off: the choices confirmed last (fit, lineweights, centring, layers), the drawing at 1:1 in
/// its own unit. `None` when `p` names no DXF or DWG drawing ([`is_drawing_ext`]) or already gives
/// `dxf` options.
pub fn last_options(app: &VectorcraftApp, p: &Value) -> Option<Value> {
    let named = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).map(fileio::extension);
    if p.get("dxf").is_some() || !named.as_deref().is_some_and(is_drawing_ext) {
        return None;
    }
    Some(remembered(app))
}

/// The `dxf` options of the choices confirmed last (fit, lineweights, centring, layers; `{}` when
/// none was).
pub fn remembered(app: &VectorcraftApp) -> Value {
    let last = app.ui.dxf_import.as_object();
    Value::Object(REMEMBERED.iter().filter_map(|k| last?.get(*k).filter(|v| v.is_boolean()).map(|v| (k.to_string(), v.clone()))).collect())
}

/// The `dxf` options of `document.open` and `file.place` the choices set.
fn options(c: &DxfChoices) -> Value {
    let mut o = json!({
        "layout": c.layout,
        "fit": c.fit,
        "scaleLineweights": c.scale_lineweights,
        "center": c.center,
        "mergeLayers": c.merge_layers,
    });
    if !c.fit {
        o["unit"] = json!(c.unit.label());
        o["scale"] = json!(c.scale);
    }
    o
}

/// OK: open or place the drawing with the choices; an error keeps the dialog open.
fn confirm(app: &mut VectorcraftApp, source: &Source, choices: &DxfChoices) -> Result<(), String> {
    let dxf = options(choices);
    let remembered = Value::Object(REMEMBERED.iter().map(|k| (k.to_string(), dxf[*k].clone())).collect());
    match &source.place {
        Some(place) => {
            let placement = source.converted.as_ref().and_then(|c| c.placement.as_ref());
            if let Some(placement) = placement {
                placement.check(app)?;
            }
            app.ui.dxf_import = remembered;
            let mut p = with_file(place, source.path.as_deref(), &source.name, &source.file);
            p["dxf"] = dxf;
            // Where new art goes now is taken before Replace selects the object it swaps again.
            let current = placement.and_then(|_| crate::placing::Insertion::of(app));
            // A drawing converted off the UI thread replaces the object selected when Place
            // started, selected again, unless it changed meanwhile. When the drawing is not placed,
            // the user's selection comes back.
            let mut user_selection = None;
            if let Some((old, node)) = placement.and_then(|pl| pl.replaced.as_ref()) {
                let st = app.session.doc().map_err(|e| e.to_string())?;
                if st.doc.node(*old) != Some(node) {
                    return Err("replace: the object to replace was changed or deleted".into());
                }
                if st.selection.objects != [*old] || st.selection.symbol_part.is_some() {
                    let user = st.selection.clone();
                    app.session.execute("select.set", &json!({ "ids": [old.0] })).map_err(|e| e.to_string())?;
                    let st = app.session.doc().map_err(|e| e.to_string())?;
                    user_selection = Some(crate::placing::Reselect {
                        doc: st.uid,
                        swapped: st.selection.clone(),
                        selections: st.selections,
                        art: st.doc.clone(),
                        isolation: st.isolation,
                        user,
                    });
                }
            }
            // It goes where new art went when Place started, and what the user changed since is
            // kept, as for other files read for Place.
            let restore = placement.and_then(|pl| pl.insertion.clone()).map(|insertion| {
                let insertion = insertion.or_now(current.as_ref(), app, false);
                insertion.clone().set(app);
                insertion
            });
            if let Some(converted) = &source.converted {
                app.placing.keep_next = Some(Box::new(converted.held.clone()));
            }
            // The drawing placed is the one the dialog showed, not the file as it is on disk now;
            // its link and the journal keep the path.
            if let Some(path) = &source.path {
                app.placing.bytes_next = Some((path.clone(), source.file.clone()));
            }
            app.placing.select_on_failure = user_selection.clone();
            let r = crate::place::run_for_user(app, &p).map(|_| ());
            app.placing.keep_next = None;
            app.placing.bytes_next = None;
            app.placing.select_on_failure = None;
            if let (Some(current), Some(insertion)) = (current, restore) {
                current.restore_changed(&insertion, app);
            }
            if r.is_err()
                && let Some(back) = &user_selection
            {
                crate::placing::reselect(app, back);
            }
            r
        }
        None => {
            app.ui.dxf_import = remembered;
            io::open_document(app, &source.name, &source.file.bytes, source.path.clone(), &json!({ "dxf": dxf })).map(|_| ())
        }
    }
}

/// Renders the picture of the layout the open dialog wants, once per layout. A layout that can't be
/// read gets an empty picture, so it isn't read again.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(windows) = app.dialogs() else { return };
    let wanted = windows.with(|h| {
        let dialog = h.get::<DxfImportDialog>()?;
        Some((dialog.wanted_preview()?, dialog.file.clone(), dialog.choices.layout.clone()))
    });
    let Some((key, file, layout)) = wanted else { return };
    let o = vectorcraft_cad::ImportOptions { layout: Some(layout), fit: true, ..Default::default() };
    let image = vectorcraft_cad::import(&file.bytes, &o)
        .ok()
        .and_then(|imported| render_preview(app, ctx, &imported.document))
        .unwrap_or_else(|| Arc::new(ColorImage::filled([1, 1], Color32::TRANSPARENT)));
    windows.with(|h| {
        if let Some(dialog) = h.get_mut::<DxfImportDialog>() {
            dialog.set_preview(key, image);
        }
    });
}

#[cfg(test)]
mod tests {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_engine::doc::NodeKind;

    use super::super::text_import::test_support as host;
    use super::*;

    /// A millimetre drawing: a line in model space and a circle on a paper layout.
    fn drawing() -> Vec<u8> {
        let pairs: &[(i32, &str)] = &[
            (0, "SECTION"),
            (2, "HEADER"),
            (9, "$INSUNITS"),
            (70, "4"),
            (0, "ENDSEC"),
            (0, "SECTION"),
            (2, "ENTITIES"),
            (0, "LINE"),
            (8, "Walls"),
            (10, "0"),
            (20, "0"),
            (11, "100"),
            (21, "50"),
            (0, "CIRCLE"),
            (67, "1"),
            (10, "0"),
            (20, "0"),
            (40, "5"),
            (0, "ENDSEC"),
            (0, "EOF"),
        ];
        pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
    }

    fn set(app: &VectorcraftApp, k: &str, v: Value) {
        host::set(app, KIND, k, v);
    }

    fn actual_dialog() -> Panel {
        let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 800.0));
        io::open_bytes(&mut panel.app(), "plan.dxf", &drawing(), None).unwrap();
        panel.frame();
        panel
    }

    fn preview_key(panel: &Panel) -> Option<Revision> {
        panel.app().dialogs().unwrap().with(|host| host.get::<DxfImportDialog>().unwrap().preview.as_ref().map(|(key, _)| *key))
    }

    fn accept_and_check_width(panel: &mut Panel, unit: Unit, width: f64) {
        panel.click("OK");
        panel.frame();
        assert!(!host::is_open(&panel.app(), KIND));
        let app = panel.app();
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(doc.units, unit);
        assert!((doc.artboards[0].rect.width() - width).abs() < 1e-6, "the imported drawing uses the accepted layout, unit and scale");
    }

    fn canceled_choice_keeps_the_original_import(field: &str) {
        let mut panel = actual_dialog();
        let original = host::fields(&panel.app(), KIND);
        assert_eq!(preview_key(&panel), Some(Revision::of(&"Model".to_owned())));
        panel.click_role(field, Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.frame();
        let changed = host::fields(&panel.app(), KIND);
        if field == "Layout" {
            assert_eq!(changed["layout"], "Layout1");
            assert_eq!(preview_key(&panel), Some(Revision::of(&"Layout1".to_owned())), "the proposed layout is previewed");
        } else {
            assert_eq!(changed["unit"], "Centimeters");
        }
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(host::fields(&panel.app(), KIND), original, "Escape restores the choices normal OK will import");
        assert_eq!(preview_key(&panel), Some(Revision::of(&"Model".to_owned())));
        accept_and_check_width(&mut panel, Unit::Millimeters, 100.0 * Unit::Millimeters.points());
    }

    #[test]
    fn actual_layout_popup_escape_restores_the_preview_and_import() {
        canceled_choice_keeps_the_original_import("Layout");
    }

    #[test]
    fn actual_unit_popup_escape_restores_the_import_unit() {
        canceled_choice_keeps_the_original_import("Unit");
    }

    #[test]
    fn escape_while_typing_a_scale_cancels_the_import() {
        let mut panel = actual_dialog();
        let count = panel.app().session.documents().len();
        panel.click("Scale");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("2");
        assert_eq!(host::fields(&panel.app(), KIND)["scale"], 2.0);
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(!host::is_open(&panel.app(), KIND));
        assert_eq!(panel.app().session.documents().len(), count);
        io::open_bytes(&mut panel.app(), "plan.dxf", &drawing(), None).unwrap();
        panel.frame();
        assert_eq!(host::fields(&panel.app(), KIND)["scale"], 1.0);
    }

    #[test]
    fn a_scale_the_field_refuses_on_tab_imports_the_scale_it_restores() {
        let mut panel = actual_dialog();
        panel.click("Scale");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("2");
        assert_eq!(host::fields(&panel.app(), KIND)["scale"], 2.0);
        panel.type_text("*");
        panel.key(Key::Tab, Modifiers::NONE);
        assert!(host::is_open(&panel.app(), KIND));
        assert_eq!(host::fields(&panel.app(), KIND)["scale"], 1.0, "the refused text restores the scale from before the edit");
        accept_and_check_width(&mut panel, Unit::Millimeters, 100.0 * Unit::Millimeters.points());
    }

    #[test]
    fn actual_layout_and_unit_enter_and_scale_blur_import_the_accepted_choices() {
        let mut panel = actual_dialog();
        for field in ["Layout", "Unit"] {
            panel.click_role(field, Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Enter, Modifiers::NONE);
        }
        panel.click("Scale");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("2");
        panel.key(Key::Tab, Modifiers::NONE);
        let choices = host::fields(&panel.app(), KIND);
        assert_eq!(choices["layout"], "Layout1");
        assert_eq!(choices["unit"], "Centimeters");
        assert_eq!(choices["scale"], 2.0);
        accept_and_check_width(&mut panel, Unit::Centimeters, 10.0 * Unit::Centimeters.points() / 2.0);
    }

    #[test]
    fn opening_a_drawing_asks_for_the_import_options() {
        let mut app = host::app();
        io::open_bytes(&mut app, "plan.dxf", &drawing(), None).unwrap();
        let f = host::fields(&app, KIND);
        assert_eq!((&f["mode"], &f["layout"], &f["unit"]), (&json!("open"), &json!("Model"), &json!("Millimeters")));
        assert_eq!(f["layouts"], json!(["Model", "Layout1"]));
        // A paper layout with its layers merged opens.
        set(&app, "fit", json!(true));
        set(&app, "layout", json!("Layout1"));
        set(&app, "mergeLayers", json!(true));
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        let st = app.session.doc().unwrap();
        let mut circles = 0;
        st.doc.walk(|n| circles += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        assert_eq!(circles, 1, "the paper layout's circle");
        assert_eq!(st.doc.layers.len(), 1);
        // The next drawing starts from these choices, its own scale.
        io::open_bytes(&mut app, "plan.dxf", &drawing(), None).unwrap();
        let f = host::fields(&app, KIND);
        assert!(f["fit"] == true && f["mergeLayers"] == true);
        assert_eq!(f["layout"], "Model");
    }

    #[test]
    fn bad_options_keep_the_dialog_open() {
        let mut app = host::app();
        io::open_bytes(&mut app, "plan.dxf", &drawing(), None).unwrap();
        set(&app, "layout", json!("Sheet 9"));
        assert!(host::confirm(&mut app, KIND).is_err());
        assert!(host::is_open(&app, KIND));
        assert_eq!(host::fields(&app, KIND)["layout"], "Sheet 9", "the typed values stay");
        set(&app, "layout", json!("Model"));
        set(&app, "unit", json!("Points"));
        set(&app, "scale", json!(1));
        host::confirm(&mut app, KIND).unwrap();
        let w = app.session.doc().unwrap().doc.artboards[0].rect.width();
        assert_eq!(w, 100.0, "1 pt = 1 unit");
    }

    /// craft-dwg reads and writes DWG everywhere but wasm32 and FreeBSD on aarch64.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_opens_and_places_through_the_dialog() {
        vectorcraft_engine::dwg::allow_in_process();
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        let mut app = host::app();
        io::open_bytes(&mut app, "plan.dwg", &dwg, None).unwrap();
        let f = host::fields(&app, KIND);
        assert_eq!((&f["mode"], &f["layout"], &f["unit"]), (&json!("open"), &json!("Model"), &json!("Millimeters")));
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        let w = app.session.doc().unwrap().doc.artboards[0].rect.width();
        assert!((w - 100.0 * Unit::Millimeters.points()).abs() < 1e-6, "the model space line at 1:1: {w}");
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        crate::place::run(&mut app, &json!({"name": "plan.dwg", "dataBase64": vectorcraft_format::base64_encode(&dwg)})).unwrap();
        assert_eq!(host::fields(&app, KIND)["mode"], "place");
    }

    /// Where files the user opens and places are read off the UI thread, a DWG drawing is converted
    /// on a job: its dialog opens once the conversion is done, not while File › Open or Place runs.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_is_converted_off_the_ui_thread_before_its_dialog_opens() {
        let converted = finish_conversions;
        vectorcraft_engine::dwg::allow_in_process();
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        let dir = crate::tests_folder::Folder::new("dxf-import-dwg-background");
        let (plan, bad) = (dir.join("plan.dwg"), dir.join("bad.dwg"));
        std::fs::write(&plan, &dwg).unwrap();
        std::fs::write(&bad, &dwg[..dwg.len() / 3]).unwrap();
        let (plan, bad) = (plan.to_string_lossy().into_owned(), bad.to_string_lossy().into_owned());
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert!(!host::is_open(&app, KIND), "the dialog waits for the conversion");
            assert_eq!(app.opening.converting.len(), 1);
            assert!(crate::opening::long_operation_busy(&app));
            assert_eq!(app.ui.status, "Converting plan.dwg…");
            // Asked for again while it is converted, it is converted once.
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert_eq!(app.opening.converting.len(), 1);
            converted(&mut app);
            assert!(app.opening.converting.is_empty() && app.ui.status.is_empty(), "{}", app.ui.status);
            assert_eq!(host::fields(&app, KIND)["mode"], "open");
            assert_eq!(app.ui.recent_files.first(), Some(&plan));
            host::confirm(&mut app, KIND).unwrap();
            let w = app.session.doc().unwrap().doc.artboards[0].rect.width();
            assert!((w - 100.0 * Unit::Millimeters.points()).abs() < 1e-6, "the model space line at 1:1: {w}");
            // Placed by the user, it is converted first too.
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            assert!(!host::is_open(&app, KIND));
            converted(&mut app);
            assert_eq!(host::fields(&app, KIND)["mode"], "place");
            host::cancel(&app, KIND);
            // A drawing that can't be converted is reported, and doesn't go on the recent files.
            crate::io::open_file(&mut app, &bad, true).unwrap();
            converted(&mut app);
            assert!(!host::is_open(&app, KIND));
            assert!(app.ui.status.starts_with("Couldn't open bad.dwg"), "{}", app.ui.status);
            assert_ne!(app.ui.recent_files.first(), Some(&bad));
        });
    }

    /// A `.dwt` template and a `.dws` standards file are DWG drawings: they are converted off the UI
    /// thread and go through the dialog as a `.dwg` does, and the template opens untitled.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwt_template_and_a_dws_file_open_and_place_as_dwg_drawings() {
        vectorcraft_engine::dwg::allow_in_process();
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        let dir = crate::tests_folder::Folder::new("dxf-import-dwt-dws");
        let (template, standards) = (dir.join("plan.dwt"), dir.join("plan.dws"));
        std::fs::write(&template, &dwg).unwrap();
        std::fs::write(&standards, &dwg).unwrap();
        let (template, standards) = (template.to_string_lossy().into_owned(), standards.to_string_lossy().into_owned());
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            crate::io::open_file(&mut app, &template, true).unwrap();
            assert!(!host::is_open(&app, KIND) && app.opening.converting.len() == 1, "the template is converted first");
            finish_conversions(&mut app);
            assert_eq!(host::fields(&app, KIND)["mode"], "open");
            host::confirm(&mut app, KIND).unwrap();
            let st = app.session.doc().unwrap();
            assert!(st.doc.title.starts_with("Untitled"), "a template opens untitled: {}", st.doc.title);
            let w = st.doc.artboards[0].rect.width();
            assert!((w - 100.0 * Unit::Millimeters.points()).abs() < 1e-6, "the model space line at 1:1: {w}");
            crate::io::open_file(&mut app, &standards, true).unwrap();
            assert_eq!(app.opening.converting.len(), 1, "the standards file is converted first");
            finish_conversions(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.session.doc().unwrap().doc.title, "plan.dws");
            // Placed by the user, each is converted first and asks for its options.
            for path in [&template, &standards] {
                crate::place::run_for_user(&mut app, &json!({ "path": path })).unwrap();
                assert!(!host::is_open(&app, KIND), "{path}");
                finish_conversions(&mut app);
                assert_eq!(host::fields(&app, KIND)["mode"], "place", "{path}");
                host::cancel(&app, KIND);
            }
        });
    }

    /// Waits for the DWG conversions under way to finish, then lets [`crate::opening::poll`] hand
    /// them on.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    fn finish_conversions(app: &mut VectorcraftApp) {
        for c in &mut app.opening.converting {
            let (tx, done) = std::sync::mpsc::channel();
            if let Ok(r) = c.done.recv() {
                let _ = tx.send(r);
            }
            c.done = done;
        }
        crate::opening::poll(app);
    }

    /// `plan.dwg`, the [`drawing`] as a DWG file in a folder of `test`'s own → its path.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    fn dwg_file(test: &str) -> (crate::tests_folder::Folder, String) {
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        let dir = crate::tests_folder::Folder::new(test);
        let plan = dir.join("plan.dwg");
        std::fs::write(&plan, &dwg).unwrap();
        let plan = plan.to_string_lossy().into_owned();
        (dir, plan)
    }

    /// While a DWG drawing is converted the idle window keeps coming back to look, so its dialog
    /// opens when the conversion is done without other input.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn the_idle_window_opens_the_dialog_when_the_conversion_is_done() {
        fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> std::time::Duration {
            app.now_override = Some(time);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
                time: Some(time),
                ..Default::default()
            };
            let out = crate::testing::app_frame(app, ctx, raw);
            out.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
        }
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-idle");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            let ctx = app.ui_ctx.clone().expect("the test app has a window");
            frame(&mut app, &ctx, 0.0);
            crate::io::open_file(&mut app, &plan, true).unwrap();
            // The conversion's result is held back, so the drawing is still being converted in the frames below.
            let (tx, done) = std::sync::mpsc::channel();
            let result = std::mem::replace(&mut app.opening.converting[0].done, done).recv().unwrap();
            frame(&mut app, &ctx, 1.0);
            let wait = frame(&mut app, &ctx, 2.0);
            assert!(wait <= std::time::Duration::from_millis(100), "{wait:?}: {:?}", ctx.repaint_causes());
            tx.send(result).unwrap();
            frame(&mut app, &ctx, 2.0 + wait.as_secs_f64());
            assert!(host::is_open(&app, KIND), "the dialog opens in the next frame");
        });
    }

    /// The progress window shows a DWG drawing being converted: Cancel drops it, so its dialog
    /// never opens, and Continue in Background leaves it converting in the status bar only.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_conversion_can_be_cancelled_or_continued_in_the_background() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-cancel");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            assert!(!crate::menus::enabled(&app, "file.cancelOpen"));
            crate::io::open_file(&mut app, &plan, true).unwrap();
            let (tx, done) = std::sync::mpsc::channel();
            let result = std::mem::replace(&mut app.opening.converting[0].done, done).recv().unwrap();
            assert!(crate::menus::enabled(&app, "file.cancelOpen") && crate::menus::enabled(&app, "file.openInBackground"));
            assert!(crate::opening::shown(&app).is_some_and(|s| s.title.contains("plan.dwg")));
            assert_eq!(app.run("file.cancelOpen", json!({})).unwrap()["cancelled"], 1);
            assert!(app.opening.converting.is_empty() && app.ui.status.is_empty(), "{}", app.ui.status);
            assert!(!crate::menus::enabled(&app, "file.cancelOpen"));
            assert!(tx.send(result).is_err(), "nothing waits for the result");
            crate::opening::poll(&mut app);
            assert!(!host::is_open(&app, KIND));
            // Continue in Background.
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert_eq!(app.run("file.openInBackground", json!({})).unwrap()["hidden"], 1);
            assert!(crate::opening::shown(&app).is_none() && !crate::menus::enabled(&app, "file.openInBackground"));
            assert_eq!(app.ui.status, "Converting plan.dwg…");
            finish_conversions(&mut app);
            assert!(host::is_open(&app, KIND));
        });
    }

    /// File › Open of a DWG drawing being converted for Place converts it for opening too.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_being_placed_can_also_be_opened() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-place-open");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert_eq!(app.opening.converting.len(), 2);
            finish_conversions(&mut app);
        });
    }

    /// A DWG drawing placed through its dialog is the drawing the dialog previewed: a file written
    /// over it on disk while the dialog is open is not placed.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn ok_places_the_drawing_the_dialog_previewed() {
        fn placed_size(app: &mut VectorcraftApp) -> (f64, f64) {
            while !app.placing.pending.is_empty() {
                crate::placing::wait(app);
                crate::placing::poll(app);
            }
            let st = app.session.doc().unwrap();
            let mut out: Option<vectorcraft_geom::Rect> = None;
            st.doc.node(st.selection.objects[0]).unwrap().walk(&mut |c| {
                if let Some(b) = c.path_data().and_then(vectorcraft_geom::PathData::bounds) {
                    out = Some(out.map_or(b, |o| o.union(b)));
                }
            });
            let r = out.unwrap();
            (r.width(), r.height())
        }
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-previewed");
        let flatter = String::from_utf8(drawing()).unwrap().replace(" 21\n50\n", " 21\n10\n");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            finish_conversions(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            let previewed = placed_size(&mut app);
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            finish_conversions(&mut app);
            assert_eq!(host::fields(&app, KIND)["mode"], "place");
            std::fs::write(&plan, craft_dwg::dxf_to_dwg_as(flatter.as_bytes(), "AC1018").unwrap()).unwrap();
            let before = app.session.doc().unwrap().selection.objects.clone();
            host::confirm(&mut app, KIND).unwrap();
            let size = placed_size(&mut app);
            assert_ne!(app.session.doc().unwrap().selection.objects, before, "OK places a new object");
            assert_eq!(size, previewed, "OK places the drawing the dialog opened on");
            assert!(app.placing.bytes_next.is_none());
            // Placed again, the file as it is on disk now is read.
            let before = app.session.doc().unwrap().selection.objects.clone();
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "showImportOptions": false })).unwrap();
            let size = placed_size(&mut app);
            assert_ne!(app.session.doc().unwrap().selection.objects, before, "the place adds a new object");
            assert_ne!(size, previewed, "a later place reads the new file");
        });
    }

    /// A DWG drawing converted off the UI thread and placed keeps its conversion until the place
    /// read off the UI thread is done.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_conversion_is_kept_for_the_pending_read() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-pending-hold");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            finish_conversions(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            assert!(app.placing.pending.first().is_some_and(crate::placing::Pending::holds_conversion));
            assert!(app.placing.keep_next.is_none());
            while !app.placing.pending.is_empty() {
                crate::placing::wait(&mut app);
                crate::placing::poll(&mut app);
            }
        });
    }

    /// A DWG drawing placed while it is converted goes in the document it was placed in, which
    /// becomes the active one again, on the layer that was current when Place started and, with
    /// `replace`, in place of the object selected then; it is not placed when that document was
    /// closed or reverted meanwhile, and the status bar says why.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_placed_while_converted_goes_in_its_own_document() {
        fn undo_steps(app: &VectorcraftApp, uid: u64) -> usize {
            app.session.documents().iter().find(|st| st.uid == uid).map_or(0, |st| st.history.undo.len())
        }
        fn placed(app: &mut VectorcraftApp) {
            while !app.placing.pending.is_empty() {
                crate::placing::wait(app);
                crate::placing::poll(app);
            }
        }
        vectorcraft_engine::dwg::allow_in_process();
        let (dir, plan) = dwg_file("dxf-import-dwg-place-doc");
        let saved = dir.join("saved.vectorcraft").to_string_lossy().into_owned();
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let first = app.session.doc().unwrap().uid;
            let bottom = app.session.doc().unwrap().active_layer;
            let ink = vectorcraft_doc::NodeId(app.run("layer.new", json!({})).unwrap()["id"].as_u64().unwrap());
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            // The user makes another layer current, then another document.
            app.session.doc_mut().unwrap().active_layer = bottom;
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let other = app.session.doc().unwrap().uid;
            let (before, other_before) = (undo_steps(&app, first), undo_steps(&app, other));
            finish_conversions(&mut app);
            assert_eq!(app.session.doc().unwrap().uid, first, "the document it was placed in is active again");
            assert_eq!(host::fields(&app, KIND)["mode"], "place");
            host::confirm(&mut app, KIND).unwrap();
            placed(&mut app);
            assert_eq!((undo_steps(&app, first), undo_steps(&app, other)), (before + 1, other_before));
            let st = app.session.doc().unwrap();
            assert_eq!(st.doc.parent_of(st.selection.objects[0]), Some(ink), "on the layer current when Place started");
            assert_eq!(st.active_layer, bottom, "the layer the user made current stays current");
            // Replace: the object selected when Place started is replaced, not the one selected since.
            let rect = |app: &mut VectorcraftApp, x: f64| {
                app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
                app.session.doc().unwrap().selection.objects[0]
            };
            let replaced = rect(&mut app, 10.0);
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            // Meanwhile the user draws on another layer, which stays current.
            app.session.doc_mut().unwrap().active_layer = Some(ink);
            let selected_since = rect(&mut app, 50.0);
            finish_conversions(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            placed(&mut app);
            let st = app.session.doc().unwrap();
            assert!(st.doc.node(replaced).is_none() && st.doc.node(selected_since).is_some(), "{}", app.ui.status);
            assert_eq!(st.active_layer, Some(ink), "the layer the user made current stays current");
            // A selection Replace can't swap is refused at once, and nothing is converted.
            app.run("select.all", json!({})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            assert!(app.opening.converting.is_empty());
            assert!(app.ui.status.contains("select the one object to replace"), "{}", app.ui.status);
            // A Replace that fails keeps the selection the user made since Place started.
            let replaced = rect(&mut app, 90.0);
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            let selected_since = rect(&mut app, 130.0);
            finish_conversions(&mut app);
            set(&app, "layout", json!("No such layout"));
            let undo = undo_steps(&app, first);
            let _ = host::confirm(&mut app, KIND);
            placed(&mut app);
            assert!(app.ui.status.contains("no layout"), "{}", app.ui.status);
            let st = app.session.doc().unwrap();
            assert!(st.doc.node(replaced).is_some(), "the object is not replaced");
            assert_eq!(st.selection.objects, vec![selected_since], "the selection made since Place started is kept");
            assert_eq!(undo_steps(&app, first), undo);
            host::cancel(&app, KIND);
            // A selection made while the drawing is read is kept too.
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            rect(&mut app, 170.0);
            finish_conversions(&mut app);
            set(&app, "layout", json!("No such layout"));
            let _ = host::confirm(&mut app, KIND);
            app.run("select.set", json!({ "ids": [selected_since.0] })).unwrap();
            placed(&mut app);
            assert_eq!(app.session.doc().unwrap().selection.objects, vec![selected_since], "the selection made since OK is kept");
            host::cancel(&app, KIND);
            // Selecting the replacement target again after OK keeps that selection on failure.
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            rect(&mut app, 210.0);
            finish_conversions(&mut app);
            set(&app, "layout", json!("No such layout"));
            let _ = host::confirm(&mut app, KIND);
            app.run("select.set", json!({ "ids": [replaced.0] })).unwrap();
            placed(&mut app);
            assert_eq!(app.session.doc().unwrap().selection.objects, vec![replaced], "the target selected again since OK is kept");
            host::cancel(&app, KIND);
            // Cancel restores the source document's selection while another document stays active.
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            let selected_since = rect(&mut app, 250.0);
            finish_conversions(&mut app);
            set(&app, "layout", json!("No such layout"));
            let _ = host::confirm(&mut app, KIND);
            let other_index = app.session.documents().iter().position(|st| st.uid == other).unwrap();
            let undo = undo_steps(&app, first);
            app.session.set_active(other_index);
            let other_selection = app.session.doc().unwrap().selection.clone();
            assert_eq!(crate::placing::cancel_all(&mut app)["cancelled"], 1);
            assert_eq!(app.session.doc().unwrap().uid, other);
            assert_eq!(app.session.doc().unwrap().selection, other_selection);
            let st = app.session.documents().iter().find(|st| st.uid == first).unwrap();
            assert_eq!(st.selection.objects, vec![selected_since], "Cancel restores the background document's selection");
            assert_eq!(st.history.undo.len(), undo);
            host::cancel(&app, KIND);
            let first_index = app.session.documents().iter().position(|st| st.uid == first).unwrap();
            app.session.set_active(first_index);
            // Closed meanwhile.
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            app.session.execute("file.close", &json!({})).unwrap();
            let other_before = undo_steps(&app, other);
            finish_conversions(&mut app);
            assert!(!host::is_open(&app, KIND));
            assert_eq!(app.ui.status, "Couldn't place plan.dwg: the document it was placed in was closed");
            assert_eq!(undo_steps(&app, other), other_before);
            // Reverted meanwhile.
            app.run("file.saveAs", json!({ "path": saved })).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            app.run("file.revert", json!({"confirmed": true})).unwrap();
            let reverted = undo_steps(&app, other);
            finish_conversions(&mut app);
            assert!(!host::is_open(&app, KIND));
            assert_eq!(app.ui.status, "Couldn't place plan.dwg: the document it was placed in was reverted");
            assert_eq!(undo_steps(&app, other), reverted);
        });
    }

    /// Switching documents while the import dialog is open leaves both documents unchanged.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_cannot_be_placed_after_switching_documents_in_its_dialog() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-place-dialog-switch");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let first = app.session.doc().unwrap().uid;
            let before = app.session.doc().unwrap().history.undo.len();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            finish_conversions(&mut app);
            assert!(host::is_open(&app, KIND));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let other_before = app.session.doc().unwrap().history.undo.len();
            let error = host::confirm(&mut app, KIND).unwrap_err();
            assert!(error.contains("not the active document"), "{error}");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), other_before);
            let first = app.session.documents().iter().find(|st| st.uid == first).unwrap();
            assert_eq!(first.history.undo.len(), before);
        });
    }

    #[test]
    fn placing_a_drawing_asks_then_places_one_group() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let p = json!({"name": "plan.dxf", "dataBase64": vectorcraft_format::base64_encode(&drawing()), "template": false});
        crate::place::run(&mut app, &p).unwrap();
        assert_eq!(host::fields(&app, KIND)["mode"], "place");
        set(&app, "fit", json!(true));
        let undo = app.session.doc().unwrap().history.undo.len();
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        let st = app.session.doc().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        let id = st.selection.objects[0];
        let b = st.doc.node(id).unwrap().geometric_bounds().unwrap();
        assert!((b.width() - 600.0).abs() < 1.0, "fitted to the artboard: {b:?}");
        // Params with dxf options place without asking.
        let mut p = p.clone();
        p["dxf"] = json!({});
        crate::place::run(&mut app, &p).unwrap();
        assert!(!host::is_open(&app, KIND));
    }
}
