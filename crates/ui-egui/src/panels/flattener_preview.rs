//! Window → Flattener Preview: what flattening the document would touch (`flattener.preview`),
//! highlighted in red over a grey preview of the art. Refresh takes a new snapshot of the
//! document; Highlight picks what shows; Overprints, the preset and the options (Show Options in
//! the panel menu) set how it flattens. The preview is a `PreviewPane`: a click zooms in about the
//! point clicked and an Alt-click (Option on macOS) zooms out, a drag pans, Ctrl or Cmd with the
//! wheel zooms, and a double click fits. The zoom row under it zooms from the keyboard.
//!
//! The settings live in `UiState::flattener_preview` (`ui.inspect`); `ui.flattenerPreview` sets
//! them and refreshes. The snapshot, the view and the texture live in [`FlattenerPreviewModel`]
//! on the app.

use std::sync::Arc;

use craft::behavior::CanvasTransform;
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Entry, FieldLayout, LabelScheme, Politeness, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Row;
use craft::ui::menu::PanelRow;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, ParamRows, PreviewPane, PreviewView, PreviewZoom};
use craft::ui::pickers::Select;
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use craft::ui::runtime::env::Env;
use craft::ui::style::{TypeRole, rgba_color};
use craft_geom::{Affine, Rect as DRect};
use egui::load::SizedTexture;
use egui::{Ui, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::cmd::FlattenOptions;
use vectorcraft_engine::cmd::flatten::{FlattenReport, Highlight, Overprints};
use vectorcraft_render::RenderOptions;
use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_trim_inner_lobes};

use super::attributes::side_name;
use crate::VectorcraftApp;
use crate::dialogs::{flatten, form};

/// The panel id (Window → Flattener Preview).
pub const ID: &str = "flattenerPreview";

/// The panel's settings (kept with the UI state).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub highlight: Highlight,
    pub overprints: Overprints,
    /// The preset the options came from.
    pub preset: String,
    pub options: FlattenOptions,
    /// The options show under the preset (panel menu → Show Options).
    pub show_options: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let preset = FlattenOptions::preset_label(FlattenOptions::PRESETS[1]).unwrap_or_default().to_string();
        Self { highlight: Highlight::None, overprints: Overprints::Preserve, preset, options: FlattenOptions::default(), show_options: false }
    }
}

impl Settings {
    /// `flattener.preview` parameters for these settings.
    fn params(&self) -> Value {
        json!({ "options": self.options, "overprints": self.overprints.id() })
    }
}

/// What a Refresh read: the document as it was and the settings.
struct Taken {
    doc_uid: u64,
    revision: u64,
    options: FlattenOptions,
    overprints: Overprints,
    /// The stroke trimming setting used to compute the report.
    trim_inner_stroke_lobes: bool,
}

impl Taken {
    /// Whether a Refresh would read the same now.
    fn is_current(&self, app: &VectorcraftApp) -> bool {
        let set = &app.ui.flattener_preview;
        app.session.active().is_some_and(|st| self.doc_uid == st.uid && self.revision == st.revision)
            && self.options == set.options
            && self.overprints == set.overprints
            && self.trim_inner_stroke_lobes == trims_inner_lobes()
    }
}

/// A Refresh that could not tell what flattening does, as when flattening refuses the art.
struct Refused {
    taken: Taken,
    error: String,
}

/// The document as the last Refresh saw it, and what flattening it would do.
struct Shot {
    doc: Arc<Document>,
    taken: Taken,
    report: FlattenReport,
    /// What the preview shows at its widest: the artboards and the art.
    fit: DRect,
    /// Tells snapshots apart for the texture cache.
    generation: u64,
}

/// The pane's well width over its height.
const ASPECT: f32 = 1.25;

/// The zoom is relative to the fitted picture: 1 is the fit, up to 8×.
fn fitting_view() -> PreviewView {
    PreviewView::fitting().zoom_range(1.0..=8.0)
}

/// The panel's state outside the settings: the last snapshot, its view and its texture.
pub(crate) struct FlattenerPreviewModel {
    shot: Option<Shot>,
    /// The last Refresh, when it failed.
    refused: Option<Refused>,
    /// Counts refreshes, so the texture cache tells snapshots apart.
    generation: u64,
    /// Boxed: it is large, and the app's state can lie on the stack.
    renderer: Option<Box<vectorcraft_render::Renderer>>,
    view: PreviewView,
    drawn: crate::graphics::TexCache<Drawn>,
}

/// Inputs to the preview that can change between document edits.
pub(crate) fn memo_inputs(app: &VectorcraftApp) -> (Settings, u64, PreviewView, bool) {
    let model = &app.flattener_preview;
    (app.ui.flattener_preview.clone(), model.generation, model.view.clone(), trims_inner_lobes())
}

impl Default for FlattenerPreviewModel {
    fn default() -> Self {
        Self { shot: None, refused: None, generation: 0, renderer: None, view: fitting_view(), drawn: Default::default() }
    }
}

impl FlattenerPreviewModel {
    /// Drops the renderer, and the snapshot and its picture when its document is not in `open`, by uid.
    pub(crate) fn release_closed(&mut self, open: &[u64]) {
        self.renderer = None;
        self.refused.take_if(|r| !open.contains(&r.taken.doc_uid));
        self.shot.take_if(|s| !open.contains(&s.taken.doc_uid));
        if self.shot.is_none() {
            *self.drawn.borrow_mut() = Drawn::default();
        }
    }
}

/// The snapshot and render inputs of the preview texture. The texture covers the whole `fit` rect.
type Key = (u64, Highlight, bool, u32, egui::Color32, u64, u64);

/// The preview as drawn: for what, and its texture.
#[derive(Default)]
struct Drawn {
    /// Also which making of the picture this is ([`crate::ink_retry::KeptPicture::tries`]).
    key: Option<(Key, u64)>,
    tex: Option<egui::TextureHandle>,
}

/// Take a new snapshot of the active document and work out what flattening it would do →
/// `flattener.preview`'s answer for the panel's highlight. An error stays with the panel, which
/// keeps an earlier snapshot of the same document only.
pub fn refresh(app: &mut VectorcraftApp) -> Result<Value, String> {
    let set = &app.ui.flattener_preview;
    let st = app.session.doc().map_err(|e| e.to_string())?;
    let taken = Taken {
        doc_uid: st.uid,
        revision: st.revision,
        options: set.options.clone(),
        overprints: set.overprints,
        trim_inner_stroke_lobes: trims_inner_lobes(),
    };
    let (o, report) = match with_trim_inner_lobes(taken.trim_inner_stroke_lobes, || app.session.flattener_report(&set.params())) {
        Ok(report) => report,
        Err(e) => {
            let error = e.to_string();
            let m = &mut app.flattener_preview;
            m.generation += 1;
            m.shot.take_if(|s| s.taken.doc_uid != taken.doc_uid);
            if m.shot.is_none() {
                *m.drawn.borrow_mut() = Drawn::default();
            }
            m.refused = Some(Refused { taken, error: error.clone() });
            return Err(error);
        }
    };
    let mut out = report.to_json(&st.doc, set.highlight);
    out["options"] = serde_json::to_value(&o).unwrap_or_default();
    let mut fit = st.doc.artboards.iter().map(|a| a.rect).reduce(|a, b| a.union(b)).unwrap_or(DRect::new(0.0, 0.0, 612.0, 792.0));
    // The picture draws no template layer.
    if let Some(b) = st.doc.art_bounds_without_template_layers() {
        fit = fit.union(b);
    }
    let fit = fit.inflate(fit.width() * 0.03 + 4.0, fit.height() * 0.03 + 4.0);
    // The picture and the highlighted art are what prints: without template sublayers.
    let doc = match st.doc.without_template_sublayers() {
        std::borrow::Cow::Borrowed(_) => st.doc.clone(),
        std::borrow::Cow::Owned(d) => Arc::new(d),
    };
    let m = &mut app.flattener_preview;
    m.generation += 1;
    if m.shot.as_ref().is_some_and(|s| s.taken.doc_uid != taken.doc_uid) {
        *m.drawn.borrow_mut() = Drawn::default();
    }
    m.shot = Some(Shot { doc, taken, report, fit, generation: m.generation });
    m.refused = None;
    m.view = fitting_view();
    Ok(out)
}

/// `ui.flattenerPreview {highlight?, overprints?, preset?, options?, showOptions?}`: set the panel's
/// settings (a preset loads its options, then `options` adjust them), show the panel and refresh. An
/// unknown setting and one of the wrong type are errors and change nothing.
pub(crate) fn command(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    use crate::menus::{only_params, opt_bool, opt_text};
    only_params(p, &["highlight", "overprints", "preset", "options", "showOptions"])?;
    let mut set = app.ui.flattener_preview.clone();
    if let Some(h) = opt_text(p, "highlight")? {
        set.highlight = Highlight::parse(h).ok_or_else(|| format!("unknown highlight `{h}`"))?;
    }
    if let Some(o) = opt_text(p, "overprints")? {
        set.overprints = Overprints::parse(o).ok_or_else(|| format!("unknown overprints `{o}` (preserve, simulate or discard)"))?;
    }
    if let Some(name) = opt_text(p, "preset")? {
        let preset = app.session.flattener_preset(name).ok_or_else(|| format!("unknown preset `{name}` (see flattener.presets.list)"))?;
        (set.preset, set.options) = (preset.name, preset.options);
    }
    if let Some(o) = p.get("options").filter(|o| !o.is_null()) {
        let over = o.as_object().ok_or("`options` must be an object")?;
        set.options = app.session.flatten_options(&json!({ "options": merged(&set.options, over)? }))?;
    }
    if let Some(b) = opt_bool(p, "showOptions")? {
        set.show_options = b;
    }
    app.ui.flattener_preview = set;
    crate::panel_docking::reveal_panel(app, ID)?;
    refresh(app)
}

/// `base` with the keys of `over` set. A key that names no option is an error.
fn merged(base: &FlattenOptions, over: &Map<String, Value>) -> Result<Value, String> {
    let mut options = serde_json::to_value(base).unwrap_or_default();
    for (key, value) in over {
        let option = options.get_mut(key).ok_or_else(|| format!("unknown option `{key}`"))?;
        *option = value.clone();
    }
    Ok(options)
}

/// Whether the snapshot is behind the document or the settings.
fn stale(app: &VectorcraftApp) -> bool {
    app.session.active().is_some() && app.flattener_preview.shot.as_ref().is_some_and(|s| !s.taken.is_current(app))
}

/// Why the last Refresh failed, until the document or the settings change.
fn refusal(app: &VectorcraftApp) -> Option<&str> {
    app.flattener_preview.refused.as_ref().filter(|r| r.taken.is_current(app)).map(|r| r.error.as_str())
}

/// Whether the options are no preset's: the preset field then reads `[Custom]`.
fn custom(app: &VectorcraftApp) -> bool {
    let set = &app.ui.flattener_preview;
    !app.session.flattener_presets().iter().any(|p| p.name == set.preset && p.options == set.options)
}

/// The Overprints and Preset fields, whose selects start and end at the same edges: beside their labels, or under them in
/// a `compact` panel, where the names of the presets need the whole width.
fn flattening_fields(app: &VectorcraftApp, ui: &mut Ui, set: &mut Settings, compact: bool) {
    let layout = if compact { FieldLayout::Above } else { FieldLayout::Beside };
    FieldGroup::new(tl!("Flattener options")).labels(LabelScheme::Inspector).show(ui, |ui, _| {
        Field::new(side_name(tl!("Overprints:"))).layout(layout).show(ui, |ui, _| {
            let entries = Overprints::ALL.map(|o| Entry::new(o, tl!(o.label())));
            Select::new(tl!("Overprints"), Bind::bound(&mut set.overprints), &entries).sizing(Sizing::FillWidth).show(ui);
        });
        Field::new(side_name(tl!("Preset:"))).layout(layout).show(ui, |ui, _| {
            let names = flatten::preset_names(app);
            let is_custom = custom(app);
            let current = if is_custom { String::new() } else { set.preset.clone() };
            let mut fields = DialogFields::from_pairs([("preset", current.clone())]);
            flatten::preset_picker(ui, &mut fields, "preset", &names, is_custom);
            if !ui.is_sizing_pass()
                && let Some(name) = fields.text("preset").filter(|name| *name != current)
                && let Some(p) = app.session.flattener_preset(name)
            {
                (set.preset, set.options) = (p.name, p.options);
            }
        });
    });
}

/// The panel body.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        super::empty_state(ui, "eye", tl!("No document"), tl!("Open a document to preview its flattening."));
        return;
    }
    let uid = app.session.active().map(|st| st.uid);
    // A document the panel hasn't seen yet gets a snapshot right away. When flattening refuses it,
    // the next try waits until the document or the settings change.
    if app.flattener_preview.shot.as_ref().map(|s| s.taken.doc_uid) != uid
        && refusal(app).is_none()
        && let Err(e) = refresh(app)
    {
        app.status(e);
    }
    // The highlighted art takes the theme's error colour.
    let highlight = rgba_color(Env::of(ui).tokens.tokens().color.status.bad.solid);
    let compact = ui.available_width() < Env::of(ui).tokens.size.plot.width;
    let mut set = app.ui.flattener_preview.clone();
    let mut refresh_now = false;
    Row::new().fill_width().wrap(true).show(ui, |ui, _| {
        refresh_now = Button::new(tl!("Refresh")).tooltip(tl!("Preview the document as it is now")).show(ui).clicked();
        let entries = Highlight::ALL.map(|h| Entry::new(h, tl!(h.label())));
        let picker = Select::new(tl!("Highlight"), Bind::bound(&mut set.highlight), &entries);
        let picker = if compact { picker.sizing(Sizing::FillWidth) } else { picker };
        picker.show(ui);
    });
    flattening_fields(app, ui, &mut set, compact);
    if set.show_options {
        Divider::horizontal().show(ui);
        let params = flatten::option_params(&[], "");
        let mut fields = flatten::option_fields(&set.options);
        let out = ParamRows::new(tl!("Flattener options"), &params, Bind::bound(&mut fields)).show(ui);
        if out.changed
            && let Ok(o) = serde_json::from_value(Value::Object(form::json_of(&params, &fields)))
        {
            set.options = o;
        }
    }
    preview_area(app, ui, highlight, set.highlight, set.overprints);
    if set.highlight != Highlight::None
        && let Some(s) = app.flattener_preview.shot.as_ref()
    {
        let count = s.report.objects(set.highlight).len() + s.report.areas(set.highlight).len();
        let areas = matches!(set.highlight, Highlight::RasterizedRegions | Highlight::AllRasterized);
        let n = count as u64;
        let msg = if areas {
            crate::i18n::tn(n, "{n} area highlighted", "{n} areas highlighted")
        } else {
            crate::i18n::tn(n, "{n} object highlighted", "{n} objects highlighted")
        };
        Text::new(msg).shade(Shade::Muted).show(ui);
    }
    if let Some(warning) = app.flattener_preview.shot.as_ref().and_then(|s| s.report.warning) {
        Notice::new(Tone::Warn, crate::i18n::msg(warning)).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
    if let Some(error) = refusal(app) {
        Notice::new(Tone::Bad, crate::i18n::msg(error)).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
    }
    if stale(app) {
        Text::new(tl!("Changed since the last Refresh.")).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
    }
    if set != app.ui.flattener_preview {
        app.ui.flattener_preview = set;
    }
    if refresh_now && let Err(e) = refresh(app) {
        app.status(e);
    }
}

/// The preview: the whole snapshot rendered once per [`Key`], and again while it lacks a CMYK image
/// for want of memory ([`crate::ink_retry`]), grey under a highlight with the
/// highlighted art in the theme's error colour, in a pane that zooms and pans it.
/// A click zooms in 2× about the point clicked and an Alt-click zooms out 2×, within [`fitting_view`]'s range.
fn preview_area(app: &mut VectorcraftApp, ui: &mut Ui, highlight: egui::Color32, h: Highlight, overprints: Overprints) {
    let FlattenerPreviewModel { shot, renderer, view, drawn, .. } = &mut app.flattener_preview;
    let Some(shot) = shot.as_ref() else { return };
    let w = ui.available_width();
    // A dock resize renders again only when the width crosses a power of two; the picture stays within what the
    // window's textures can hold.
    let most = ui.ctx().input(|i| i.max_texture_side).min(4096) as u32;
    let px = ((w * ui.ctx().pixels_per_point() * 4.0).ceil().max(1.0) as u32).next_power_of_two().min(most);
    let mut drawn = drawn.borrow_mut();
    let Drawn { key, tex } = &mut *drawn;
    let k: Key = (shot.generation, h, overprints == Overprints::Simulate, px, highlight, super::picture_key(), vectorcraft_text::layout_inputs());
    let kept = crate::ink_retry::KeptPicture::new(ui.ctx(), "flattener-preview", (k.0, h.label(), k.2, k.3, k.4, k.5, k.6));
    let k = (k, kept.tries());
    if *key != Some(k) || tex.is_none() {
        let r = renderer.get_or_insert_with(Default::default);
        let img = kept.draw(|| render(r, shot, shot.fit, [px, px], h, overprints, highlight));
        match tex {
            Some(tx) => tx.set(img, egui::TextureOptions::LINEAR),
            None => *tex = Some(ui.ctx().load_texture("flattener-preview", img, egui::TextureOptions::LINEAR)),
        }
        *key = Some(k);
    }
    let Some(tx) = tex else { return };
    // At scale 1 the picture is the fit of the well (width `w`, height `w / ASPECT`), so the zoom reads relative to the fit.
    let s = (f64::from(w) / shot.fit.width()).min(f64::from(w / ASPECT) / shot.fit.height());
    let size = vec2((shot.fit.width() * s) as f32, (shot.fit.height() * s) as f32);
    let pane = PreviewPane::new(tl!("Flattener Preview"), SizedTexture::new(tx.id(), size), view)
        .aspect(ASPECT)
        .click_centres(false)
        .tooltip(tl!("Click to zoom in, Alt-click to zoom out, drag to pan, double-click to fit"));
    let out = if w < Env::of(ui).tokens.size.plot.width {
        let (_, room) = ui.allocate_space(vec2(w, w / ASPECT));
        pane.show_at(ui, room)
    } else {
        pane.show(ui)
    };
    *view = match out.clicked {
        Some(at) => {
            let factor = if craft::ui::runtime::pointer::frame(ui.ctx()).pick_mods.alt { 0.5 } else { 2.0 };
            zoomed_about(&out.shown, at, size, out.response.rect.size(), factor)
        }
        // The view as drawn, so the zoom row steps from what is on screen while the pane fits.
        None => out.view.unwrap_or(out.shown),
    };
    // The zoom row zooms from the keyboard too.
    if let Some(v) = PreviewZoom::new(view).show(ui).view {
        *view = v;
    }
}

/// `shown` zoomed by `factor` within its zoom range, keeping the point `at` of a picture of `picture` points (from its
/// top-left corner) under the pointer, settled in a well of `well` points. A zoom out to the fit or past it returns
/// to the fitting view.
fn zoomed_about(shown: &PreviewView, at: egui::Pos2, picture: egui::Vec2, well: egui::Vec2, factor: f32) -> PreviewView {
    let t = shown.transform;
    let fit = PreviewPane::fit_view(picture, well, &shown.range);
    let scale = (t.scale * factor).min(*shown.range.end());
    let mut next = shown.clone();
    if scale <= fit.scale {
        next.transform = PreviewPane::settled(fit, picture, well);
        next.fit = true;
        return next;
    }
    // Where the point lies from the well's center; the new offset keeps it there at the new zoom.
    let about = (at.to_vec2() - picture / 2.0) * t.scale + t.offset;
    let offset = about - (about - t.offset) * (scale / t.scale);
    next.transform = PreviewPane::settled(CanvasTransform::new(scale, offset), picture, well);
    next.fit = false;
    next
}

/// `visible` of the snapshot at most `px` pixels: in colour (pure CMYK black as the canvas shows it) without a
/// highlight, else in grey with the highlighted art in `color`.
fn render(
    r: &mut vectorcraft_render::Renderer,
    shot: &Shot,
    visible: DRect,
    px: [u32; 2],
    h: Highlight,
    overprints: Overprints,
    color: egui::Color32,
) -> egui::ColorImage {
    let s = (px[0] as f64 / visible.width()).min(px[1] as f64 / visible.height());
    let (w, hh) = ((visible.width() * s).round().max(1.0) as u32, (visible.height() * s).round().max(1.0) as u32);
    let view = Affine::scale(s) * Affine::translate((-visible.x0, -visible.y0));
    let opts = RenderOptions {
        background: Some([255; 4]),
        skip_templates: true,
        overprint_preview: overprints == Overprints::Simulate,
        ..RenderOptions::for_preview()
    };
    with_trim_inner_lobes(shot.taken.trim_inner_stroke_lobes, || {
        let mut img = r.render_words(&shot.doc, w, hh, view, &opts);
        if h != Highlight::None {
            let covered = RenderOptions { skip_templates: true, ..RenderOptions::for_preview() };
            let mask = shot.report.highlight_art(&shot.doc, h).map(|art| r.render(&art, w, hh, view, &covered));
            let red = [color.r(), color.g(), color.b()].map(f32::from);
            let pixels: &mut [u8] = bytemuck::cast_slice_mut(&mut img.pixels);
            for (i, p) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                // A light grey of the art, so the highlight stands out.
                let luma = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                let grey = 96.0 + luma * 0.62;
                let a = mask.as_ref().map_or(0.0, |m| m.pixels[i * 4 + 3] as f32 / 255.0);
                for c in 0..3 {
                    p[c] = (grey + (red[c] - grey) * a).round() as u8;
                }
            }
        }
        crate::canvas::color_image_owned(img)
    })
}

const REFRESH: &str = "ui.flattenerPreview.refresh";
const SHOW_OPTIONS: &str = "ui.flattenerPreview.showOptions";
const FIT_IN_WINDOW: &str = "ui.flattenerPreview.fitInWindow";
const SAVE_PRESET: &str = "ui.flattenerPreview.savePreset";

/// The rows of the panel menu.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    // PLAN: owner hub-w2 registers these four commands in `menus/ui_commands.rs`.
    [REFRESH, SHOW_OPTIONS, FIT_IN_WINDOW, SAVE_PRESET].into_iter().map(|id| PanelRow::Command(CommandRef::new(id))).collect()
}

/// The states of the menu's rows: Refresh needs a document, and the options row names the action it will take.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    states.set(CommandRef::new(REFRESH), CommandState::new().enabled(app.session.active().is_some()).title(tl!("Refresh")));
    let options = if app.ui.flattener_preview.show_options { tl!("Hide Options") } else { tl!("Show Options") };
    states.set(CommandRef::new(SHOW_OPTIONS), CommandState::new().title(options));
    states.set(CommandRef::new(FIT_IN_WINDOW), CommandState::new().title(tl!("Fit in Window")));
    states.set(CommandRef::new(SAVE_PRESET), CommandState::new().title(tl!("Save Transparency Flattener Preset…")));
}

/// Runs a menu row; `None` for an id that is not this panel's.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    let r = match id {
        REFRESH => refresh(app),
        SHOW_OPTIONS => {
            let set = &mut app.ui.flattener_preview;
            set.show_options = !set.show_options;
            Ok(Value::Null)
        }
        FIT_IN_WINDOW => {
            app.flattener_preview.view = fitting_view();
            Ok(Value::Null)
        }
        SAVE_PRESET => {
            // Saved under a new name, then shown in the presets manager to name it.
            app.run("flattener.presets.save", json!({ "options": app.ui.flattener_preview.options })).map(|r| {
                let name = r["name"].as_str().unwrap_or_default().to_string();
                app.ui.flattener_preview.preset = name.clone();
                super::run_or_report(app, "ui.flattenerPresetsDialog", json!({ "selected": name }));
                Value::Null
            })
        }
        _ => return None,
    };
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Point;
    use vectorcraft_engine::Session;

    include!("../tests/support/panels/flattener_preview/tests.rs");

    /// The Highlight menu shows its choices in the interface language, both the chosen one and those it lists.
    #[test]
    fn highlights_show_in_the_interface_language() {
        use crate::i18n::{Lang, LangExt, tr};
        use craft::ui::contract::Role;

        let cs = Lang::from_code("cs").unwrap();
        let english = [Highlight::None, Highlight::TransparentObjects].map(|h| h.label());
        let [none, transparent] = english.map(|name| tr(cs, name));
        assert!(![none, transparent].iter().any(|name| english.contains(name)), "Czech has rows for the names");
        let mut app = app();
        app.session.prefs.interface_language = "cs".into();
        crate::i18n::set_current(cs);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        panel.frame();
        let name = tl!("Highlight");
        let chosen = panel.value_role(name, Role::COMBO_BOX);
        panel.click_role(name, Role::COMBO_BOX);
        let listed = panel.shows(transparent);
        crate::i18n::set_current(Lang::EN);

        assert_eq!(chosen.as_deref(), Some(none));
        assert!(listed, "the menu lists Transparent Objects in Czech");
    }

    /// Two headless frames of the panel (the texture uploads in the first).
    fn frame(app: &mut VectorcraftApp) -> egui::Context {
        let ctx = crate::testing::ui_context();
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(app, ui));
            out.textures_delta.clear();
        }
        ctx
    }

    #[test]
    fn the_options_menu_names_the_next_action() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let state = |app: &VectorcraftApp| {
            let mut states = CommandStates::new();
            menu_states(app, &mut states);
            states.get(&CommandRef::new(SHOW_OPTIONS)).cloned()
        };
        assert_eq!(state(&app), Some(CommandState::new().title(tl!("Show Options"))));
        app.run(SHOW_OPTIONS, json!({})).unwrap();
        assert!(app.ui.flattener_preview.show_options);
        assert_eq!(state(&app), Some(CommandState::new().title(tl!("Hide Options"))));
        app.run(SHOW_OPTIONS, json!({})).unwrap();
        assert!(!app.ui.flattener_preview.show_options);
        assert_eq!(state(&app), Some(CommandState::new().title(tl!("Show Options"))));
    }

    /// The art of the snapshot can hold plug-in effects, so the preview is drawn again when a plug-in is installed or
    /// removed, and not between frames with the same plug-ins.
    #[test]
    fn a_plugin_installed_or_removed_draws_the_preview_again() {
        use vectorcraft_plugins::{registry, steady::steady_plugins, wat as tpl};

        let _steady = steady_plugins();
        let mut app = app();
        let mut drawn = || {
            frame(&mut app);
            let held = app.flattener_preview.drawn.borrow();
            held.key.as_ref().map(|(key, _)| key.5).expect("the preview is drawn")
        };
        let before = drawn();
        assert_eq!(drawn(), before, "the same plug-ins keep the preview");
        let id = "test.ui.flattener.preview";
        let effect = tpl::module(&tpl::manifest(id, "effect", "{}"), tpl::ECHO, "", 1);
        registry::install_bytes(&wat::parse_str(effect).unwrap()).unwrap();
        let installed = drawn();
        assert!(registry::remove(id));
        assert_ne!(installed, before, "a plug-in was installed");
        assert_ne!(drawn(), installed, "the plug-in was removed");
    }

    #[test]
    fn another_drawing_at_the_same_index_and_revision_gets_its_own_preview() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let make_drawing = |app: &mut VectorcraftApp, x| {
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10})).unwrap();
        };
        make_drawing(&mut app, 10);
        frame(&mut app);
        let first = app.session.active().unwrap();
        let (uid, revision, index) = (first.uid, first.revision, app.session.active_index());
        let old_generation = app.flattener_preview.generation;
        let old_art = first.doc.clone();

        app.session.execute("file.close", &json!({"index": 0})).unwrap();
        frame(&mut app);
        make_drawing(&mut app, 70);
        let second = app.session.active().unwrap();
        assert_ne!(second.uid, uid);
        assert_eq!(second.revision, revision);
        assert_eq!(app.session.active_index(), index);
        let expected = second.doc.clone();
        assert_ne!(expected.layers, old_art.layers, "the replacement drawing has different artwork");

        frame(&mut app);
        let shot = app.flattener_preview.shot.as_ref().unwrap();
        assert!(Arc::ptr_eq(&shot.doc, &expected), "the preview snapshots the drawing now open");
        assert!(shot.generation > old_generation);
        assert!(!stale(&app));
    }

    /// The preview leaves template sublayers out of a layer's own fill, as the flattened files do.
    #[test]
    fn the_preview_leaves_template_sublayers_out_of_a_layers_fill() {
        let picture = |template| {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            app.session
                .edit("Art", |d, _| {
                    *d = crate::testing::filled_layer_with_sublayer(template);
                    Ok(())
                })
                .unwrap();
            frame(&mut app);
            let FlattenerPreviewModel { shot, renderer, .. } = &mut app.flattener_preview;
            let r = renderer.get_or_insert_with(Default::default);
            let page = DRect::new(0.0, 0.0, 100.0, 100.0);
            render(r, shot.as_ref().unwrap(), page, [50, 50], Highlight::None, Overprints::Preserve, egui::Color32::RED).pixels
        };
        let template = picture(true);
        assert_eq!(template.len(), 2500);
        assert!(template.iter().all(|p| *p == egui::Color32::WHITE), "the template draws nothing");
        assert!(picture(false).iter().any(|p| *p != egui::Color32::WHITE), "an ordinary sublayer is drawn");
    }

    /// The preview fits the art it draws, not the template layers it leaves out, also in a layer with a
    /// fill.
    #[test]
    fn the_preview_is_fitted_without_template_layers() {
        let fitted = |doc: vectorcraft_doc::Document| {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            app.session
                .edit("Art", |d, _| {
                    *d = doc;
                    Ok(())
                })
                .unwrap();
            refresh(&mut app).unwrap();
            app.flattener_preview.shot.as_ref().unwrap().fit
        };
        assert!(fitted(crate::testing::art_with_far_layers(true)).x1 < 110.0, "the art drawn is on the artboard");
        assert!(fitted(crate::testing::art_with_far_layers(false)).x1 > 900.0, "ordinary layers are measured");
        let filled = |template| fitted(crate::testing::filled_layer_past_the_artboard(template)).x1;
        assert!(filled(true) < 20.0, "the template square is not measured: {}", filled(true));
        assert!(filled(false) > 80.0, "an ordinary sublayer's square is: {}", filled(false));
    }

    #[test]
    fn the_panel_takes_a_snapshot_and_highlights_in_red() {
        let mut app = app();
        frame(&mut app);
        assert!(app.flattener_preview.shot.is_some(), "a first look refreshes");
        assert!(app.flattener_preview.drawn.borrow().tex.is_some(), "the preview is drawn");
        assert!(!crate::panel_docking::visible(&app, ID), "the panel is closed before the command");
        let v = command(&mut app, &json!({"highlight": "allAffected"})).unwrap();
        assert_eq!(v["counts"]["allAffected"], 2);
        assert!(crate::panel_docking::visible(&app, ID), "the command shows the panel");
        let FlattenerPreviewModel { shot, renderer, .. } = &mut app.flattener_preview;
        let shot = shot.as_ref().unwrap();
        let r = renderer.get_or_insert_with(Default::default);
        let fit = DRect::new(0.0, 0.0, 300.0, 200.0);
        assert!(shot.fit.contains(Point::new(300.0, 200.0)));
        // The highlight is red where the art is affected and grey elsewhere.
        let img = render(r, shot, fit, [300, 200], Highlight::AllAffected, Overprints::Preserve, egui::Color32::RED);
        let at = |x: usize, y: usize| img.pixels[y * img.width() + x];
        assert_eq!(at(100, 60), egui::Color32::RED, "inside the transparent rectangle");
        let apart = at(260, 160);
        assert!(apart.r() == apart.g() && apart.g() == apart.b(), "the lone square is grey: {apart:?}");
        // Without a highlight it is in colour.
        let plain = render(r, shot, fit, [300, 200], Highlight::None, Overprints::Preserve, egui::Color32::RED);
        // Inside the rectangle, right of the type under it.
        let blue = plain.pixels[100 * plain.width() + 180];
        assert!(i32::from(blue.b()) > i32::from(blue.r()) + 40, "the blue shows: {blue:?}");
    }

    #[test]
    fn edits_wait_for_refresh_and_settings_drive_the_report() {
        let mut app = app();
        frame(&mut app);
        assert!(!stale(&app));
        app.run("select.all", json!({})).unwrap();
        app.run("transparency.set", json!({"opacity": 100})).unwrap();
        assert!(stale(&app), "an edit waits for Refresh");
        let v = command(&mut app, &json!({"highlight": "transparentObjects"})).unwrap();
        assert_eq!(v["counts"]["transparentObjects"], 0, "an opaque document");
        assert!(!stale(&app), "command refreshes");
        // A preset and options: balance 0 rasterizes; the preset then reads [Custom].
        let v = command(&mut app, &json!({"preset": "low", "options": {"balance": 0}, "showOptions": true})).unwrap();
        assert_eq!((v["options"]["balance"].as_f64(), v["options"]["gradientPpi"].as_f64()), (Some(0.0), Some(150.0)));
        assert!(app.ui.flattener_preview.show_options);
        assert!(custom(&app));
        assert!(command(&mut app, &json!({"highlight": "nope"})).is_err());
        // The settings persist with the UI state.
        let back: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert_eq!(back.flattener_preview, app.ui.flattener_preview);
    }

    /// An unknown setting and one of the wrong type are refused: the panel stays closed and keeps the settings it had.
    #[test]
    fn a_wrong_setting_is_refused() {
        let mut app = app();
        let before = app.ui.flattener_preview.clone();
        for (params, error) in [
            (json!([]), "the params must be an object, not []"),
            (json!({"highlight": 1}), "`highlight` must be a string"),
            (json!({"overprints": true}), "`overprints` must be a string"),
            (json!({"preset": ["low"]}), "`preset` must be a string"),
            (json!({"options": []}), "`options` must be an object"),
            (json!({"options": {"balnce": 90}}), "unknown option `balnce`"),
            (json!({"preset": "low", "options": {"balance": "90"}}), "invalid type: string \"90\", expected f64"),
            (json!({"options": {"balance": 900}}), "balance must be between 0 and 100"),
            (json!({"options": {"lineArtPpi": 0}}), "resolutions must be between 1 and 2400 ppi"),
            (json!({"showOption": true}), "unknown parameter `showOption`; the command takes: highlight, overprints, preset, options, showOptions"),
            (json!({"showOptions": "true"}), "`showOptions` must be true or false"),
        ] {
            assert_eq!(command(&mut app, &params).unwrap_err(), error);
            assert_eq!(app.ui.flattener_preview, before, "{params}");
            assert!(!crate::panel_docking::visible(&app, ID), "{params}");
        }
    }

    /// A snapshot stays current only while its stroke trimming setting matches.
    #[test]
    fn stroke_trimming_changes_wait_for_refresh() {
        let mut app = app();
        with_trim_inner_lobes(false, || {
            refresh(&mut app).unwrap();
            assert!(!stale(&app));
            with_trim_inner_lobes(true, || {
                assert!(stale(&app));
                refresh(&mut app).unwrap();
                assert!(!stale(&app));
            });
            assert!(stale(&app));
        });
    }

    /// The panel exposes its snapshot's outline warning as a status and clears it after a clean refresh.
    #[test]
    fn the_snapshot_announces_its_stroke_outline_warning() {
        use vectorcraft_render::effects::stroke::STROKE_OUTLINE_LOBES;

        with_trim_inner_lobes(true, || {
            let mut panel = crate::tests::panel_harness::Panel::new(app(), show);
            let warning = crate::i18n::msg(STROKE_OUTLINE_LOBES);
            panel.app().flattener_preview.shot.as_mut().unwrap().report.warning = Some(STROKE_OUTLINE_LOBES);
            panel.frame();
            assert!(panel.announces(&warning));

            refresh(&mut panel.app()).unwrap();
            panel.frame();
            assert!(!panel.announces(&warning));
        });
    }

    /// A preview texture follows its snapshot when the active document changes or closes.
    #[test]
    fn preview_textures_stay_with_their_snapshots() {
        let mut app = app();
        let first = app.session.active().unwrap().uid;
        frame(&mut app);
        assert!(app.flattener_preview.drawn.borrow().tex.is_some());

        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let second = app.session.active().unwrap().uid;
        refresh(&mut app).unwrap();
        assert!(app.flattener_preview.drawn.borrow().tex.is_none(), "the first snapshot's texture is gone");

        frame(&mut app);
        app.flattener_preview.release_closed(&[second]);
        assert!(app.flattener_preview.shot.is_some() && app.flattener_preview.drawn.borrow().tex.is_some());
        app.flattener_preview.release_closed(&[first]);
        assert!(app.flattener_preview.shot.is_none() && app.flattener_preview.drawn.borrow().tex.is_none());
    }

    /// A drawing that flattening refuses shows why in place of the drawing before it, and is not
    /// tried again before it changes.
    #[test]
    fn a_refused_drawing_shows_the_reason_until_it_changes() {
        use craft::ui::contract::Role;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Node, WidthProfile};

        let mut panel = crate::tests::panel_harness::Panel::new(app(), show);
        let complex = {
            let mut app = panel.app();
            assert!(app.flattener_preview.shot.is_some() && app.flattener_preview.drawn.borrow().tex.is_some());
            app.ui.flattener_preview.options.strokes_to_outlines = true;
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            let mut outline = craft_geom::BezPath::new();
            for _ in 0..2048 {
                outline.move_to((0.0, 0.0));
                outline.line_to((1.0, 0.0));
                outline.line_to((1.0, 1.0));
            }
            app.session
                .edit("Add a stroke too complex to outline", |d, _| {
                    let id = d.alloc_id();
                    let appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
                    let mut n = Node::path(id, craft_geom::PathData::from_bezpath(&outline), appearance);
                    n.appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
                    let layer = d.layers[0].id;
                    d.insert(Some(layer), 0, n)?;
                    Ok(id)
                })
                .unwrap()
        };
        panel.frame();
        let reason = crate::i18n::msg("Outline Stroke: the stroke is too complex to outline");
        assert!(panel.shows_role(&reason, Role::ALERT));
        assert!(panel.app().flattener_preview.shot.is_none(), "the drawing before it is gone");
        assert!(panel.app().flattener_preview.drawn.borrow().tex.is_none(), "the previous drawing's texture is gone");
        let tries = panel.app().flattener_preview.generation;
        panel.frame();
        assert!(panel.shows_role(&reason, Role::ALERT));
        assert_eq!(panel.app().flattener_preview.generation, tries, "an unchanged drawing is not tried again");

        panel
            .app()
            .session
            .edit("Remove it", |d, _| {
                d.remove(complex)?;
                Ok(())
            })
            .unwrap();
        panel.frame();
        assert!(panel.app().flattener_preview.shot.is_some());
        assert!(!panel.shows_role(&reason, Role::ALERT));
    }

    #[test]
    fn the_compact_flattener_applies_a_preset_and_refreshes_the_snapshot() {
        use craft::ui::contract::Role;

        let mut app = app();
        command(&mut app, &json!({"preset": "high", "options": {"balance": 12}})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        panel.room(vec2(100.0, 520.0)).frame();
        panel.frame();
        panel.click_role("Preset:", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.app().ui.flattener_preview.options.balance, 12.0);
        panel.click_role("Preset:", Role::COMBO_BOX);
        panel.click("High Resolution");
        let expected = FlattenOptions::preset("high").unwrap();
        assert_eq!(panel.app().ui.flattener_preview.options, expected);
        panel.app().run("select.all", json!({})).unwrap();
        panel.app().run("transparency.set", json!({"opacity": 100})).unwrap();
        assert!(stale(&panel.app()), "the live document changed");
        panel.click("Refresh");
        assert!(!stale(&panel.app()), "Refresh takes a new snapshot");
        let well = panel.rect("Flattener Preview");
        panel.click_at(well.center());
        assert!(!panel.app().flattener_preview.view.fit, "the compact preview still zooms");
    }

    /// The panel in a fixture, and the preview pane's bounds.
    fn shown_pane() -> (std::rc::Rc<std::cell::RefCell<VectorcraftApp>>, craft::ui::testing::Fixture, egui::Rect) {
        let app = std::rc::Rc::new(std::cell::RefCell::new(app()));
        let drawn = std::rc::Rc::clone(&app);
        let mut fixture = craft::ui::testing::Fixture::new(move |ui| show(&mut drawn.borrow_mut(), ui));
        fixture.settle();
        let pane = fixture.by_label("Flattener Preview").unwrap_or_else(|| panic!("no preview pane"));
        (app, fixture, pane.rect)
    }

    /// One click at `at` with `modifiers` held, far enough from the last that the two make no double click.
    fn click(fixture: &mut craft::ui::testing::Fixture, at: egui::Pos2, modifiers: egui::Modifiers) {
        fixture.advance(2.0).hold(modifiers).click_at(at).hold(egui::Modifiers::NONE).idle(1);
    }

    fn view(app: &std::rc::Rc<std::cell::RefCell<VectorcraftApp>>) -> PreviewView {
        app.borrow().flattener_preview.view.clone()
    }

    #[test]
    fn a_click_zooms_in_about_the_point_and_an_alt_click_zooms_out() {
        let (app, mut fixture, well) = shown_pane();
        assert!(view(&app).fit);
        let at = well.center() + egui::vec2(well.width() * 0.1, well.height() * 0.1);
        click(&mut fixture, at, egui::Modifiers::NONE);
        let zoomed = view(&app);
        assert!(!zoomed.fit, "a click leaves fit");
        // 1 is about the fit: the picture is sized to the well.
        assert!(zoomed.transform.scale > 1.5, "a click zooms in: {zoomed:?}");
        // The point clicked stays under the pointer: off center, the picture moved away from the well's center.
        assert!(zoomed.transform.offset.x < 0.0 && zoomed.transform.offset.y < 0.0, "{zoomed:?}");
        click(&mut fixture, at, egui::Modifiers::NONE);
        let closer = view(&app);
        assert!(closer.transform.scale > zoomed.transform.scale * 1.9, "a second click zooms in further");
        click(&mut fixture, at, egui::Modifiers::ALT);
        let out = view(&app);
        assert!((out.transform.scale - zoomed.transform.scale).abs() < 1e-3, "an Alt-click zooms back out: {out:?}");
        click(&mut fixture, at, egui::Modifiers::ALT);
        assert!(view(&app).fit, "an Alt-click to the fit returns to fit");
    }

    #[test]
    fn a_click_with_alt_latched_by_the_app_zooms_out() {
        let mut app = app();
        let mut frames = craft::ui::testing::Frames::new();
        let mut pane = None;
        for _ in 0..60 {
            frames.frame(Vec::new(), |ui| show(&mut app, ui));
            let tree = frames.tree();
            pane = tree
                .keys()
                .into_iter()
                .filter(|key| tree.name_of(*key) == Some("Flattener Preview"))
                .filter_map(|key| tree.bounds_of(key))
                .max_by(|a, b| a.area().total_cmp(&b.area()));
            if pane.is_some() {
                break;
            }
        }
        let well = pane.unwrap_or_else(|| panic!("no preview pane"));
        let at = well.center();
        let primary =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let click = |frames: &mut craft::ui::testing::Frames, app: &mut VectorcraftApp| {
            frames.advance(2.0);
            frames.frame(vec![egui::Event::PointerMoved(at), primary(true)], |ui| show(app, ui));
            frames.frame(vec![primary(false)], |ui| show(app, ui));
            frames.idle(1, |ui| show(app, ui));
        };
        click(&mut frames, &mut app);
        assert!(!app.flattener_preview.view.fit, "a click zooms in");
        // Alt held for the user by the app (the Modifier Keys panel), with no Alt key down.
        frames.latched(craft::keymap::Mods { alt: true, ..Default::default() });
        click(&mut frames, &mut app);
        assert!(app.flattener_preview.view.fit, "a click with Alt latched zooms back out to fit");
    }

    #[test]
    fn click_zoom_stays_inside_the_zoom_range() {
        let (app, mut fixture, well) = shown_pane();
        // Alt-click at fit stays at fit.
        click(&mut fixture, well.center(), egui::Modifiers::ALT);
        assert!(view(&app).fit, "no zoom below the fit");
        for _ in 0..6 {
            click(&mut fixture, well.center(), egui::Modifiers::NONE);
        }
        let most = view(&app);
        assert!(most.transform.scale <= *most.range.end(), "no zoom past the range: {most:?}");
        assert!(!most.can_zoom_in(), "clicks reach the most zoom: {most:?}");
    }
}
