//! Effect → Effect Gallery: browse raster filters by category, build a stack, and
//! apply it as separate appearance effects in one undo step.
//!
//! Each filter has a thumbnail, and the dialog has its own preview, as the
//! [Filter Gallery](https://helpx.adobe.com/photoshop/desktop/effects-filters/get-started-with-filters/filter-gallery.html)
//! describes. Both are one original picture made for VectorCraft (a tropical bird on a branch), passed
//! through the filter. The thumbnails use each filter's defaults. The preview uses the visible layers of
//! the stack. The canvas preview and the one-undo OK are the same batch: [`pump`] previews it through
//! the dialog's [`LivePreview`] and OK commits it there.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use craft::imaging::ui::filter_gallery::{
    EffectChange, EffectLayer, EffectParameters, EffectStack, FilterCatalog, FilterCategory, FilterGallerySession, FilterIndex, FilterTree,
    GalleryFilter, GalleryThumb, LayerId, SessionField,
};
use craft::theme::Srgba;
use craft::theme::variant::Tone;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, LeastWidth, Props as _, Sampler as _, Show as _, ShowContainer as _};
use craft::ui::dialog::{
    Dialog, DialogId, DialogResult, DialogStack, DrawnColors, FieldRefusal, HeldAnswer, HeldOk, HoldsOk, StackDialog, dialog_id,
};
use craft::ui::display::{Picture, PictureSize};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, ParamKind, set_color_field};
use craft::ui::primitives::textures::{LoadFailure, LoadedPicture, Revision, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::runtime::env::{Env, Label};
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::runtime::requests::ColorRequest;
use craft::ui::runtime::words::CommonWords;
use craft::ui::sections::{DialogRole, FooterButton};
use craft_geom::{Affine, Point};
use egui::{Context, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_doc::Selection;
use vectorcraft_effects::{EffectInfo, PIXEL_EFFECTS, PixelSpace};

use super::effect;
use super::effect_params::{EffectCx, color_numbers, effect_params};
use super::form::json_of;
use super::host::{HeldOptions, open_held_with, preview_canvas};
use super::preview::LivePreview;
use crate::VectorcraftApp;
use crate::file_asks::Owner;

/// The least width most filters run at for a thumbnail, in document points and pixels: twice the gallery's 48 point tile.
/// At the tile's own size many filters' default features hide the picture.
const THUMB_WIDTH: usize = 96;
/// The filters whose texture is about a point across. They run at the thumbnail's own width, since reducing the result
/// would average the texture away.
const FINE: [&str; 3] = ["artistic.filmGrain", "texture.grain", "texture.texturizer"];
/// The width the filters of [`COARSE`] run at, and the widest thumbnail.
const COARSE_WIDTH: usize = 160;
/// The filters whose default features are so large that they hide the picture at [`THUMB_WIDTH`] too.
const COARSE: [&str; 4] = ["sketch.chrome", "sketch.graphicPen", "stylize.glowingEdges", "texture.stainedGlass"];
/// The width over the height of the picture, the preview and the thumbnails.
const PICTURE_ASPECT: (usize, usize) = (10, 7);
/// The gallery's picture: original artwork, large enough for the preview at every common screen density.
const SAMPLE_WEBP: &[u8] = include_bytes!("../../../../assets/effect-gallery-sample.webp");

/// The height of the gallery's picture at `width`, at least one pixel.
fn picture_height(width: usize) -> usize {
    let (wide, high) = PICTURE_ASPECT;
    (width * high / wide).max(1)
}

/// The preview's raster: `width` points wide at the screen's density, one device pixel to a texel, with `px`
/// document points to a pixel so the filters draw the same at every density.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PreviewSample {
    width: usize,
    height: usize,
    px: f64,
}

impl PreviewSample {
    /// A sample `points` wide at `pixels_per_point`; a degenerate width or density gives one pixel.
    fn new(points: f32, pixels_per_point: f32) -> Self {
        let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.0 { pixels_per_point } else { 1.0 };
        let pixels = f64::from(points * ppp);
        let width = if pixels.is_finite() { pixels.round().max(1.0) as usize } else { 1 };
        PreviewSample { width, height: picture_height(width), px: 1.0 / f64::from(ppp) }
    }
}

/// The command the preview and OK run: the whole stack as one undo step.
const COMMAND: &str = "command.batch";
/// The undo step the batch makes.
const LABEL: &str = "Effect Gallery";

/// The dialog's key: its id and the name automation reaches it by.
const KEY: &str = "effectGallery";

/// Raster effect submenus in the gallery (the six raster filter folders it holds).
const CATEGORIES: [(&str, &[&str]); 6] = [
    ("Artistic", &["Effect", "Artistic"]),
    ("Brush Strokes", &["Effect", "Brush Strokes"]),
    ("Distort", &["Effect", "Distort"]),
    ("Sketch", &["Effect", "Sketch"]),
    ("Stylize", &["Effect", "Stylize"]),
    ("Texture", &["Effect", "Texture"]),
];

/// One layer as the engine's batch applies it.
#[derive(Clone)]
struct StackEntry {
    effect: String,
    visible: bool,
    params: Map<String, Value>,
}

/// What the app keeps of the open gallery and the canvas preview it runs.
pub(crate) struct Open {
    id: DialogId,
    opening: Arc<()>,
    source: (u64, u64),
    preview: LivePreview,
    preview_owner: Option<PreviewOwner>,
}

/// The interaction and batch preview last written by this gallery.
struct PreviewOwner {
    selection: Weak<Selection>,
    batch: Option<(String, Value)>,
}

impl Open {
    pub(crate) fn owner(&self) -> (DialogId, u64) {
        (self.id, self.source.0)
    }

    fn check_source(&self, app: &VectorcraftApp) -> Result<(), String> {
        let Some(doc) = app.session.active().filter(|doc| doc.uid == self.source.0) else {
            return Err(tl!("Return to the original drawing to apply these effects").into());
        };
        if doc.reverts != self.source.1 {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
        }
        Ok(())
    }

    fn owns_preview(&self, app: &VectorcraftApp) -> bool {
        app.session.active().filter(|doc| (doc.uid, doc.reverts) == self.source).and_then(|doc| doc.interaction.as_ref()).is_some_and(|interaction| {
            self.preview_owner.as_ref().is_some_and(|owner| {
                owner.selection.upgrade().is_some_and(|selection| Arc::ptr_eq(&selection, &interaction.selection))
                    && owner.batch == interaction.preview
            })
        })
    }

    fn cancel_preview(self, app: &mut VectorcraftApp) {
        if self.owns_preview(app) {
            self.preview.cancel(app);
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

    fn run_preview(&mut self, app: &mut VectorcraftApp, on: bool, batch: &Value) -> Result<(), String> {
        if (on || self.owns_preview(app)) && self.ready_to_edit(app)? {
            let ran = self.preview.run(app, on, LABEL, COMMAND, batch);
            if !on {
                self.preview_owner = None;
            } else if ran.is_some() {
                self.preview_owner = app
                    .session
                    .active()
                    .and_then(|doc| doc.interaction.as_ref())
                    .map(|interaction| PreviewOwner { selection: Arc::downgrade(&interaction.selection), batch: interaction.preview.clone() });
            }
        }
        Ok(())
    }
}

/// Opens the gallery on the current Appearance subject. OK is held: [`commit`] keeps the previewed stack, and a refusal
/// keeps the dialog open with its reason; Cancel takes the canvas preview away.
pub fn open(app: &mut VectorcraftApp, _: &Value) -> Result<Value, String> {
    let Some(doc) = app.session.active().filter(|doc| !doc.selection.subjects().is_empty()) else {
        return Err(tl!("Select artwork to apply effects").into());
    };
    let source = (doc.uid, doc.reverts);
    let dialog = EffectGalleryDialog::new(app);
    let opening = Arc::clone(&dialog.opening);
    let cancelled = Arc::clone(&opening);
    let rollback = move |app: &mut VectorcraftApp| {
        if app.effect_dialogs.gallery.as_ref().is_some_and(|open| Arc::ptr_eq(&cancelled, &open.opening))
            && let Some(open) = app.effect_dialogs.gallery.take()
        {
            open.cancel_preview(app);
        }
    };
    let options = HeldOptions { cancel: Some(Box::new(rollback)), ..HeldOptions::default() };
    let id = open_held_with(app, dialog, commit, options).ok_or("no window")?;
    if let Some(old) = app.effect_dialogs.gallery.take() {
        old.cancel_preview(app);
    }
    app.effect_dialogs.gallery = Some(Open { id, opening, source, preview: LivePreview::default(), preview_owner: None });
    Ok(Value::Null)
}

/// The held OK: keeps the previewed stack as one undo step. A refused batch leaves the gallery and its preview open.
fn commit(app: &mut VectorcraftApp, answer: &GalleryAnswer) -> Result<(), String> {
    let Some(mut open) = app.effect_dialogs.gallery.take() else {
        return Err(tl!("The Effect Gallery is closed").into());
    };
    if !Arc::ptr_eq(&answer.opening, &open.opening) {
        app.effect_dialogs.gallery = Some(open);
        return Err(tl!("The Effect Gallery is closed").into());
    }
    let ready = open
        .check_source(app)
        .and_then(|()| if open.ready_to_edit(app)? { Ok(()) } else { Err(tl!("Finish the current edit before applying the effects").into()) });
    if let Err(why) = ready {
        app.effect_dialogs.gallery = Some(open);
        return Err(why);
    }
    let committed = std::mem::take(&mut open.preview).commit(app, COMMAND, answer.batch.clone()).map(drop);
    if committed.is_err() {
        open.preview_owner = None;
        app.effect_dialogs.gallery = Some(open);
    }
    committed
}

/// Runs the gallery's part of one frame: shows the visible layers on the canvas and starts a Browse press's file
/// dialog. A closed gallery's preview is the held OK's to keep or its cancel's to take away.
pub(crate) fn pump(app: &mut VectorcraftApp, _: &Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let Some(mut open) = app.effect_dialogs.gallery.take() else { return };
    let id = open.id;
    let shown = dialogs.with(|host| {
        host.get_mut_by_id::<EffectGalleryDialog>(id).filter(|dialog| Arc::ptr_eq(&open.opening, &dialog.opening)).map(|dialog| {
            let visible = dialog.entries(true);
            let asked = dialog.asked.take().filter(|asker| dialog.asker_at(asker).is_some()).map(|asker| {
                let number = dialog.next_texture_request;
                dialog.next_texture_request += 1;
                dialog.texturing.push((number, asker));
                (Arc::clone(&dialog.opening), number)
            });
            (dialog.preview_on && !visible.is_empty(), stack_batch_params(&visible), asked)
        })
    });
    let Some((on, batch, asked)) = shown else {
        app.effect_dialogs.gallery = Some(open);
        return;
    };
    if open.check_source(app).is_ok()
        && let Err(why) = open.run_preview(app, on, &batch)
    {
        app.status(why);
    }
    app.effect_dialogs.gallery = Some(open);
    if let Some((opening, number)) = asked {
        ask_texture(app, id, opening, number);
    }
}

/// Load Texture follows the layer within its gallery opening while it keeps the filter that asked.
fn ask_texture(app: &mut VectorcraftApp, id: DialogId, opening: Arc<()>, number: u64) {
    let current = move |app: &VectorcraftApp| {
        let live = app.effect_dialogs.gallery.as_ref().is_some_and(|open| {
            Arc::ptr_eq(&opening, &open.opening) && app.session.documents().iter().any(|doc| (doc.uid, doc.reverts) == open.source)
        });
        live && app.dialogs().is_some_and(|dialogs| {
            dialogs.with(|host| {
                host.get_by_id::<EffectGalleryDialog>(id)
                    .is_some_and(|dialog| Arc::ptr_eq(&opening, &dialog.opening) && dialog.texturing.iter().any(|(waiting, _)| *waiting == number))
            })
        })
    };
    effect::pick_texture_while(app, Owner::Free, current, move |app, _, fields| {
        let Some(dialogs) = app.dialogs() else { return };
        dialogs.with(|host| {
            if let Some(dialog) = host.get_mut_by_id::<EffectGalleryDialog>(id) {
                dialog.answer_texture(number, fields);
            }
        });
    });
}

fn effects_in_category(cat: usize) -> Vec<EffectInfo> {
    let path = CATEGORIES.get(cat).map(|(_, p)| *p).unwrap_or(CATEGORIES[0].1);
    let mut out: Vec<EffectInfo> =
        vectorcraft_effects::effect_catalog().into_iter().filter(|e| e.menu == path && PIXEL_EFFECTS.contains(&e.id)).collect();
    out.sort_by(|a, b| a.label.cmp(b.label));
    out
}

fn default_params(id: &str) -> Map<String, Value> {
    match vectorcraft_effects::effect_info(id).map(|e| e.defaults) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// The raster filters of the gallery: the six folders and each filter's parameters at its defaults.
///
/// Built once when the gallery opens: the framework asks the catalog for every filter whenever it builds an index.
struct Catalog {
    categories: Vec<FilterCategory>,
    filters: Vec<GalleryFilter>,
}

impl Catalog {
    fn new(app: &VectorcraftApp) -> Self {
        let mut categories = Vec::new();
        let mut filters = Vec::new();
        for (at, (name, _)) in CATEGORIES.iter().enumerate() {
            let ids: Vec<&str> = effects_in_category(at).into_iter().map(|e| e.id).collect();
            if ids.is_empty() {
                continue;
            }
            for id in &ids {
                // The rows do not depend on the values: a texture row reads the loaded texture each pass.
                let cx = EffectCx::new(app, id, false);
                filters.push(GalleryFilter::new(*id, Label::from(effect_label(id)), *name, effect_params(&cx, &DialogFields::new())));
            }
            categories.push(FilterCategory::new(*name, Label::from(tl!(name).to_string()), ids.into_iter().map(str::to_owned).collect()));
        }
        Catalog { categories, filters }
    }
}

impl FilterCatalog for Catalog {
    fn categories(&self) -> Vec<FilterCategory> {
        self.categories.clone()
    }

    fn filter(&self, key: &str) -> Option<GalleryFilter> {
        self.filters.iter().find(|filter| filter.key == key).cloned()
    }
}

/// The filter thumbnails: each filter at its defaults over the gallery's picture, rendered as background jobs.
struct Thumbs;

impl ThumbSource<GalleryThumb> for Thumbs {
    fn revision(&self, _: &GalleryThumb, _: &ThumbRequest) -> Revision {
        // The filter at its defaults over the fixed picture never changes.
        Revision::default()
    }

    fn render(&self, key: &GalleryThumb, request: &ThumbRequest) -> ThumbRender {
        let (filter, side) = (key.filter.clone(), request.side);
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Err(LoadFailure::Message("cancelled".to_owned()));
            }
            Ok(LoadedPicture::Image(thumbnail(&filter, side)))
        }))
    }
}

/// The width the filter `id` runs at for a thumbnail `width` pixels wide.
fn filter_width(id: &str, width: usize) -> usize {
    if COARSE.contains(&id) {
        COARSE_WIDTH
    } else if FINE.contains(&id) {
        width
    } else {
        width.max(THUMB_WIDTH)
    }
}

/// The thumbnail of the filter `id`: the whole picture `side` pixels wide, at most [`COARSE_WIDTH`], filtered at
/// [`filter_width`] and reduced.
fn thumbnail(id: &str, side: u32) -> egui::ColorImage {
    let width = (side as usize).clamp(1, COARSE_WIDTH);
    let w = filter_width(id, width);
    let h = picture_height(w);
    let full = filtered(id, &default_params(id), w, h);
    if width == w {
        return color_image(&full, w, h);
    }
    let height = picture_height(width);
    // The pixels are premultiplied, so the clear gaps of a filter do not darken the art beside them.
    let small = image::RgbaImage::from_raw(w as u32, h as u32, full)
        .map(|full| image::imageops::resize(&full, width as u32, height as u32, image::imageops::FilterType::Triangle).into_raw())
        .unwrap_or_default();
    color_image(&small, width, height)
}

/// The layers as the engine's batch takes them, bottom first; with `visible_only` the hidden layers are left out.
/// A layer whose filter the catalog lacks is left out too.
fn entries_of(layers: &[EffectLayer], index: &FilterIndex, visible_only: bool) -> Vec<StackEntry> {
    layers
        .iter()
        .filter(|layer| layer.visible || !visible_only)
        .filter_map(|layer| {
            let filter = index.filter(&layer.filter)?;
            let Value::Object(params) = vectorcraft_effects::upgrade_params(&layer.filter, &Value::Object(json_of(&filter.params, &layer.fields)))
            else {
                return None;
            };
            Some(StackEntry { effect: layer.filter.clone(), visible: layer.visible, params })
        })
        .collect()
}

/// The layer and filter that asked.
type Asker = (LayerId, String);

/// The Effect Gallery on the dialog host: the framework's filter tree, settings and effect-layer stack over one
/// [`FilterGallerySession`], with a preview of the visible layers and OK held for [`commit`].
pub(crate) struct EffectGalleryDialog {
    id: DialogId,
    /// Dialog IDs and layer IDs can both be reused when the gallery opens again.
    opening: Arc<()>,
    open: bool,
    catalog: Catalog,
    index: FilterIndex,
    session: FilterGallerySession,
    selected: usize,
    preview_on: bool,
    /// The batch OK filed; the app commits it and answers.
    held: HeldAnswer<Value>,
    /// A Browse press waiting for the app's file dialog, with the layer and filter that asked.
    asked: Option<Asker>,
    /// Numbered texture requests with their layers and filters. A canceled file dialog may leave an entry here.
    texturing: Vec<(u64, Asker)>,
    /// The number of the next texture request; it never goes back.
    next_texture_request: u64,
    /// A color swatch press waiting for the app's color picker, with the layer and filter that asked.
    color_request: Option<(Asker, ColorRequest)>,
    /// The layer the open color picker answers, and the filter whose color it picks.
    coloring: Option<Asker>,
    /// The canvas the gallery previews on (from [`preview_canvas`]): the wheel still moves its view under the modal
    /// layer.
    canvas: Option<egui::Id>,
    drawn_colors: Option<DrawnColors>,
}

impl EffectGalleryDialog {
    /// A gallery on one layer of the first Artistic filter, previewing.
    fn new(app: &VectorcraftApp) -> Self {
        let catalog = Catalog::new(app);
        let first = catalog.categories.first().and_then(|category| category.filters.first()).cloned().unwrap_or_default();
        let index = FilterIndex::of(&catalog);
        let session = FilterGallerySession::new(&first, &catalog);
        EffectGalleryDialog {
            id: dialog_id(KEY),
            opening: Arc::new(()),
            open: true,
            catalog,
            index,
            session,
            selected: 0,
            preview_on: true,
            held: HeldAnswer::new(),
            asked: None,
            texturing: Vec::new(),
            next_texture_request: 0,
            color_request: None,
            coloring: None,
            canvas: preview_canvas(app),
            drawn_colors: None,
        }
    }

    /// The layers as the batch takes them.
    fn entries(&self, visible_only: bool) -> Vec<StackEntry> {
        entries_of(&self.session.effects, &self.index, visible_only)
    }

    /// Writes the picked texture into the layer that asked while it still has its filter.
    fn answer_texture(&mut self, number: u64, fields: [(&'static str, FieldValue); 2]) {
        let Some(pending) = self.texturing.iter().position(|(waiting, _)| *waiting == number) else { return };
        let (_, asker) = self.texturing.remove(pending);
        let Some(at) = self.asker_at(&asker) else { return };
        let Some(mut values) = self.session.effects.get(at).map(|effect| effect.fields.clone()) else { return };
        for (key, value) in fields {
            values.set(key, value);
        }
        self.apply(EffectChange::with_fields(at, values));
    }

    /// Applies `change` to the stack. A changed stack clears the refusal of the one before it.
    fn apply(&mut self, change: EffectChange) {
        if self.session.apply(change, &self.catalog, &mut self.selected) {
            self.held.clear_refusal();
        }
        // A filter picked again later starts from its defaults, so a layer that lost its filter stops waiting.
        self.coloring = self.coloring.take().filter(|asker| self.asker_at(asker).is_some());
        self.asked = self.asked.take().filter(|asker| self.asker_at(asker).is_some());
        self.color_request = self.color_request.take().filter(|(asker, _)| self.asker_at(asker).is_some());
        let mut texturing = std::mem::take(&mut self.texturing);
        texturing.retain(|(_, asker)| self.asker_at(asker).is_some());
        self.texturing = texturing;
    }

    /// Reads the text of a color parameter of `effect` (`#rrggbb`, `#rgb` or a name) as the color its row shows. Hex text
    /// with alpha, which a row cannot hold, and text that names no color stay as they are.
    fn type_colors(&self, effect: &mut EffectLayer) {
        let Some(filter) = self.index.filter(&effect.filter) else { return };
        for param in filter.params.iter().filter(|param| matches!(param.kind, ParamKind::Color { .. })) {
            let text = effect.fields.text(&param.key).filter(|text| text.trim().trim_start_matches('#').len() != 8);
            if let Some(color) = text.and_then(|text| color_numbers(&json!(text))) {
                effect.fields.set(param.key.clone(), FieldValue::Color(color));
            }
        }
    }

    /// The index of the layer while it still has the filter that asked.
    fn asker_at(&self, (layer, filter): &Asker) -> Option<usize> {
        let at = self.session.position(*layer)?;
        self.session.effects.get(at).is_some_and(|effect| effect.filter == *filter).then_some(at)
    }

    /// The index of the layer the open color picker answers, while its filter still matches.
    fn coloring_at(&self) -> Option<usize> {
        self.asker_at(self.coloring.as_ref()?)
    }

    /// Whether the gallery still takes the color of the picker it opened last: not once the layer that asked was
    /// deleted or took another filter.
    pub(crate) fn takes_color(&self) -> bool {
        self.coloring_at().is_some()
    }
}

/// The stack filed for OK and the opening that supplied it.
#[derive(Clone)]
pub(crate) struct GalleryAnswer {
    opening: Arc<()>,
    batch: Value,
}

impl HoldsOk for EffectGalleryDialog {
    type Answer = GalleryAnswer;

    fn held_ok(self) -> Self {
        self
    }

    fn take_ok(&mut self) -> Option<GalleryAnswer> {
        Some(GalleryAnswer { opening: Arc::clone(&self.opening), batch: self.held.take()? })
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.held.answer(answer);
    }
}

impl StackDialog for EffectGalleryDialog {
    type Result = Value;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    fn drawn_colors(&mut self, drawn: Option<DrawnColors>) {
        self.drawn_colors = drawn;
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<Value>> {
        let words = Env::of(ui).words::<CommonWords>();
        let EffectGalleryDialog { open, index, session, selected, preview_on, held, asked, color_request, canvas, drawn_colors, .. } = self;
        let canvas = *canvas;
        // The app accepted the held OK: this pass closes the dialog with it. A measuring run closes nothing.
        let finish = held.is_accepted() && !craft::ui::runtime::measure::active(ui.ctx());
        // A refusal is cleared once the stack changes, so one still held is for the stack shown.
        let refusal = held.refusal().map(|(reason, _)| reason.clone());
        let current = (*selected).min(session.effects.len().saturating_sub(1));
        let visible = entries_of(&session.effects, index, true);
        let sample = PreviewSample::new(LeastWidth::SideMenu.points(Env::of(ui).tokens.tokens()), ui.ctx().pixels_per_point());
        let key = {
            let mut hasher = DefaultHasher::new();
            serde_json::to_string(&stack_batch_params(&visible)).unwrap_or_default().hash(&mut hasher);
            (sample.width, sample.height).hash(&mut hasher);
            hasher.finish()
        };
        let thumbs = Thumbnails::<GalleryThumb>::in_context(ui.ctx(), "effectGallery.thumbs", ThumbnailOptions::new());
        // The body may run twice in a pass: what it reports is the last run's.
        let mut changes: Vec<EffectChange> = Vec::new();
        let mut picked_layer = None;
        let mut pressed = None;
        let mut picking = None;
        let effects = &session.effects;
        let mut on = *preview_on;
        let buttons = [
            FooterButton::new(words.ok.clone(), DialogRole::Accept).stays_open(true).enabled(!held.is_waiting()),
            FooterButton::new(words.cancel.clone(), DialogRole::Cancel),
        ];
        let dialog = Dialog::new(tl!("Effect Gallery")).opened(Bind::bound(open)).buttons(buttons).close_on_enter(true).footer(|ui, _| {
            Checkbox::new(Bind::bound(&mut on)).label(tl!("Preview")).show(ui);
        });
        let shown = dialog.show(ui, |ui, cx| {
            changes.clear();
            picked_layer = None;
            pressed = None;
            picking = None;
            if finish {
                cx.request_close_as(CloseReason::Activated);
            }
            if let Some(canvas) = canvas {
                cx.keep_view_open(canvas);
            }
            let Some(layer) = effects.get(current) else { return };
            let image = || color_image(&preview_rgba(&visible, sample.width, sample.height, sample.px), sample.width, sample.height);
            // The preview at the start, the category folders in the middle and the settings with the effect layers at
            // the end, as the Filter Gallery page lays them out.
            Stack::new().show(ui, |ui, _| {
                Row::new().show(ui, |ui, _| {
                    Picture::new(tl!("Preview"), key, image).extent(PictureSize::DevicePixels).show(ui);
                    let tree = FilterTree::new(index, &layer.filter, &thumbs, &Thumbs).show(ui);
                    if let Some(filter) = tree.picked {
                        changes.push(EffectChange::set_filter(current, filter));
                    }
                    Stack::new().least_width(LeastWidth::SideMenu).show(ui, |ui, _| {
                        let params = EffectParameters::new(current, layer, index);
                        let params = match drawn_colors.as_ref() {
                            Some(drawn) => params.drawn_colors(drawn),
                            None => params,
                        }
                        .show(ui);
                        changes.extend(params.change);
                        if params.path.is_some() {
                            pressed = Some((layer.id, layer.filter.clone()));
                        }
                        picking = params.pick_color.map(|request| ((layer.id, layer.filter.clone()), request));
                        let stack = EffectStack::new(effects, current, index).show(ui);
                        picked_layer = stack.selected;
                        changes.extend(stack.change);
                    });
                });
                if let Some(reason) = &refusal {
                    Notice::new(Tone::Bad, reason.clone()).layout(NoticeLayout::Inline).show(ui);
                }
            });
        });
        *preview_on = on;
        // A pass applies the changes its own input made; a second pass of the frame reports none.
        if let Some(at) = picked_layer {
            *selected = at;
        }
        if asked.is_none() {
            *asked = pressed;
        }
        // A second pass of the frame has no press: only a request replaces what the first pass asked for.
        if picking.is_some() {
            *color_request = picking;
        }
        let changed = !changes.is_empty();
        for change in changes {
            self.apply(change);
        }
        if changed {
            self.held.clear_refusal();
        }
        // OK files the batch for the app, which commits it before the dialog closes.
        if shown.output.picked == Some(0) && !self.held.is_waiting() {
            self.held.file(stack_batch_params(&self.entries(false)));
        }
        if finish && shown.output.closed == Some(CloseReason::Activated) {
            return Some(self.held.finish().map_or(DialogResult::Cancel, DialogResult::Ok));
        }
        shown.output.closed.map(|_| DialogResult::Cancel)
    }

    /// OK as the button: files the batch and answers none; once the app accepted it, answers it.
    fn confirm(&mut self, _: &Context) -> Option<Value> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        if !self.held.is_waiting() {
            self.held.file(stack_batch_params(&self.entries(false)));
        }
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    /// Takes the swatch press if the layer that asked is still in the stack with the same filter.
    fn take_color_request(&mut self) -> Option<ColorRequest> {
        let (target, request) = self.color_request.take()?;
        self.asker_at(&target)?;
        self.coloring = Some(target);
        Some(request)
    }

    /// Writes the picked color into the layer that asked, wherever it is now. The app asks
    /// [`takes_color`](EffectGalleryDialog::takes_color) first.
    fn answer_color(&mut self, key: &str, color: Srgba) {
        let Some(at) = self.coloring_at() else { return };
        self.coloring = None;
        let Some(effect) = self.session.effects.get(at) else { return };
        let Some(filter) = self.index.filter(&effect.filter) else { return };
        let mut values = effect.fields.clone();
        set_color_field(&filter.params, &mut values, key, color);
        self.apply(EffectChange::with_fields(at, values));
    }

    /// `effects`, `select` (the session's) and `preview`.
    fn json_fields(&self) -> Option<Value> {
        let mut fields = self.session.json_fields(self.selected);
        fields.as_object_mut()?.insert("preview".to_owned(), Value::Bool(self.preview_on));
        Some(fields)
    }

    /// Sets `preview` here and every other field through the session.
    fn set_json_field(&mut self, _: &Context, field: &str, value: Value) -> Result<(), String> {
        if field == "preview" {
            self.preview_on = value.as_bool().ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?;
            return Ok(());
        }
        match self.session.field_change(&self.catalog, self.selected, field, &value)? {
            Some(SessionField::Change(mut change)) => {
                if let EffectChange::Replace { effects, .. } = &mut change {
                    effects.iter_mut().for_each(|effect| self.type_colors(effect));
                }
                self.apply(change);
                self.held.clear_refusal();
            }
            Some(SessionField::Select(at)) => self.selected = at.min(self.session.effects.len().saturating_sub(1)),
            _ => {}
        }
        Ok(())
    }

    fn set_json_fields(&mut self, ctx: &Context, fields: &[(String, Value)]) -> Result<(), String> {
        // Restore the session directly so open pickers keep their layer IDs.
        let session = self.session.clone();
        let selected = self.selected;
        let preview_on = self.preview_on;
        let asked = self.asked.clone();
        let color_request = self.color_request.clone();
        let coloring = self.coloring.clone();
        let texturing = self.texturing.clone();
        let held = self.held.clone();
        for (field, value) in fields {
            if let Err(refusal) = self.set_json_field(ctx, field, value.clone()) {
                self.session = session;
                self.selected = selected;
                self.preview_on = preview_on;
                self.asked = asked;
                self.color_request = color_request;
                self.coloring = coloring;
                self.texturing = texturing;
                self.held = held;
                return Err(refusal);
            }
        }
        Ok(())
    }
}

fn stack_batch_commands(stack: &[StackEntry]) -> Vec<Value> {
    let mut commands = Vec::with_capacity(stack.len() * 2);
    for (i, entry) in stack.iter().enumerate() {
        let params = Value::Object(entry.params.clone());
        commands.push(json!({ "command": "effect.apply", "params": { "effect": entry.effect, "params": params } }));
        if !entry.visible {
            commands.push(json!({ "command": "effect.setParams", "params": { "index": i, "visible": false } }));
        }
    }
    commands
}

fn stack_batch_params(stack: &[StackEntry]) -> Value {
    json!({ "label": LABEL, "commands": stack_batch_commands(stack) })
}

fn effect_label(id: &str) -> String {
    crate::i18n::effect_name(crate::i18n::current(), id).unwrap_or_else(|| id.to_string())
}

/// Where the preview rasters sit: `px` document points per pixel, origin at the top-left.
fn preview_space(w: usize, h: usize, px: f64) -> PixelSpace {
    let (wf, hf) = (w as f64 * px, h as f64 * px);
    PixelSpace {
        to_doc: Affine::scale(px),
        px,
        center: Point::new(wf / 2.0, hf / 2.0),
        size: craft_geom::Vec2::new(wf, hf),
        channels: vectorcraft_effects::pixel::Channels::Rgb,
        line: 1.0,
        extent: 0.5 * wf.hypot(hf),
    }
}

/// The pixels of a WebP picture, or [`plain_drawing`] if it cannot be decoded.
fn decode_sample(webp: &[u8]) -> image::RgbaImage {
    craft_image_codecs::decode_as(craft_image_codecs::Format::WebP, webp)
        .ok()
        .and_then(|img| image::RgbaImage::from_raw(img.width(), img.height(), img.to_rgba8()))
        .unwrap_or_else(plain_drawing)
}

/// A yellow disc on a blue to green gradient, shown when the gallery's picture cannot be decoded.
fn plain_drawing() -> image::RgbaImage {
    let (w, h) = (COARSE_WIDTH as u32, picture_height(COARSE_WIDTH) as u32);
    let radius = h / 4;
    image::RgbaImage::from_fn(w, h, |x, y| {
        let (dx, dy) = (x.abs_diff(w / 2), y.abs_diff(h / 2));
        if dx * dx + dy * dy < radius * radius {
            return image::Rgba([252, 206, 64, 255]);
        }
        let down = (y * 160 / h) as u8;
        image::Rgba([40, 90 + down / 2, 200 - down, 255])
    })
}

/// The gallery's picture, decoded on first use. Every pixel is opaque.
fn sample() -> &'static image::RgbaImage {
    static SAMPLE: OnceLock<image::RgbaImage> = OnceLock::new();
    SAMPLE.get_or_init(|| decode_sample(SAMPLE_WEBP))
}

/// The gallery's picture at the last few sizes asked for, so a settings drag or a folder of thumbnails scales it once.
struct ScaledSample(Mutex<Vec<Scaled>>);

/// The picture's pixels at a width and a height.
type Scaled = ((usize, usize), Arc<[u8]>);

impl ScaledSample {
    /// The sizes kept: the three the thumbnails are filtered at, and the preview's.
    const KEPT: usize = 4;

    const fn new() -> Self {
        ScaledSample(Mutex::new(Vec::new()))
    }

    /// The picture at `w` by `h` pixels, RGBA. The size used longest ago is dropped. The picture is scaled outside the
    /// lock, so the preview does not wait while a thumbnail job scales it; two jobs that miss together both scale it.
    fn at(&self, w: usize, h: usize) -> Arc<[u8]> {
        if let Some(pixels) = self.kept(w, h) {
            return pixels;
        }
        let scaled = image::imageops::resize(sample(), w as u32, h as u32, image::imageops::FilterType::CatmullRom);
        let pixels: Arc<[u8]> = Arc::from(scaled.into_raw());
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|(size, _)| *size != (w, h));
        kept.insert(0, ((w, h), Arc::clone(&pixels)));
        kept.truncate(Self::KEPT);
        pixels
    }

    /// The picture at `w` by `h` pixels if it is kept, which makes it the size used last.
    fn kept(&self, w: usize, h: usize) -> Option<Arc<[u8]>> {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = kept.iter().position(|(size, _)| *size == (w, h))?;
        let entry = kept.remove(at);
        let pixels = Arc::clone(&entry.1);
        kept.insert(0, entry);
        Some(pixels)
    }
}

/// The gallery's picture at `w` by `h` pixels, for a filter to write over.
fn sample_picture(w: usize, h: usize) -> Vec<u8> {
    static SCALED: ScaledSample = ScaledSample::new();
    SCALED.at(w, h).to_vec()
}

/// Run one raster filter on a premultiplied RGBA buffer of `px` document points to a pixel. Leaves it unchanged when
/// `id` is not one of those filters or the buffer is the wrong size.
fn apply_pixel(id: &str, params: &Map<String, Value>, data: &mut [u8], w: usize, h: usize, px: f64) {
    let Some(n) = w.checked_mul(h).and_then(|n| n.checked_mul(4)) else { return };
    if n != data.len() || w == 0 || h == 0 {
        return;
    }
    let effect = vectorcraft_doc::Effect { id: id.to_string(), params: Value::Object(params.clone()), visible: true };
    let Some(vectorcraft_effects::RasterFx::Pixel(fx)) = vectorcraft_effects::raster_effects(std::slice::from_ref(&effect)).into_iter().next() else {
        return;
    };
    fx.apply(data, w, h, &preview_space(w, h, px));
}

/// The picture at one point to a pixel with one filter applied.
fn filtered(id: &str, params: &Map<String, Value>, w: usize, h: usize) -> Vec<u8> {
    let mut data = sample_picture(w, h);
    apply_pixel(id, params, &mut data, w, h, 1.0);
    data
}

/// The picture at `px` document points to a pixel with `layers` applied in order.
fn preview_rgba(layers: &[StackEntry], w: usize, h: usize, px: f64) -> Vec<u8> {
    let mut data = sample_picture(w, h);
    for layer in layers {
        apply_pixel(&layer.effect, &layer.params, &mut data, w, h, px);
    }
    data
}

/// Straight RGBA for egui, from the filters' premultiplied bytes.
fn color_image(data: &[u8], w: usize, h: usize) -> egui::ColorImage {
    let mut pixels = Vec::with_capacity(w.saturating_mul(h));
    let (rows, _) = data.as_chunks::<4>();
    for p in rows {
        let a = u32::from(p[3]);
        let (r, g, b) = if a == 0 {
            (0, 0, 0)
        } else if a == 255 {
            (p[0], p[1], p[2])
        } else {
            let s = |c: u8| ((u32::from(c) * 255 + a / 2) / a).min(255) as u8;
            (s(p[0]), s(p[1]), s(p[2]))
        };
        pixels.push(egui::Color32::from_rgba_unmultiplied(r, g, b, p[3]));
    }
    if pixels.len() != w.saturating_mul(h) {
        return egui::ColorImage::filled([w.max(1), h.max(1)], egui::Color32::TRANSPARENT);
    }
    egui::ColorImage::new([w, h], pixels)
}

#[cfg(test)]
mod tests {
    use craft::ui::dialog::{DialogId, StackDialog as _, dialog_id};
    use serde_json::{Value, json};
    use vectorcraft_doc::NodeId;
    use vectorcraft_engine::Session;

    use super::EffectGalleryDialog;
    use crate::VectorcraftApp;

    /// An app with a window context and a 40 pt square, and the gallery open on it. Returns the square's id.
    fn drawing() -> (VectorcraftApp, egui::Context, u64) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        super::open(&mut app, &json!({})).unwrap();
        (app, ctx, id)
    }

    fn id() -> DialogId {
        dialog_id(super::KEY)
    }

    /// `ui.dialog.set` on the gallery.
    fn set(app: &VectorcraftApp, ctx: &egui::Context, field: &str, value: Value) {
        app.dialogs().unwrap().with(|host| host.set_json_field(ctx, id(), field, value)).unwrap();
    }

    /// The pump of one frame: the canvas preview, the held OK and the file asks.
    fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
        crate::dialogs::host::pump(app, ctx);
    }

    fn effects(app: &VectorcraftApp, node: u64) -> Vec<vectorcraft_doc::Effect> {
        app.session.active().unwrap().doc.node(NodeId(node)).unwrap().appearance.effects.clone()
    }

    #[test]
    fn localized_compact_gallery_pointer_applies_and_cancels() {
        use egui::accesskit::Role;
        use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, TouchPhase, pos2, vec2};

        // The Japanese pass measures OK when the dialog opens and clicks it after other edits.
        crate::testing::wait_for_cjk_fonts();
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let mut preview_heights = Vec::new();
        for language in ["en", "de", "ja"] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.session.prefs.interface_language = language.to_owned();
            let lang = app.ui_language();
            let ctx = app.ui_ctx.clone().unwrap();
            let time = std::cell::Cell::new(0.0);
            let frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
                ctx.enable_accesskit();
                time.set(time.get() + 0.1);
                crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time.get()), screen_rect: Some(viewport), ..Default::default() })
            };
            let locate = |app: &mut VectorcraftApp, label: &str, role: Option<Role>| {
                frame(app, vec![]);
                let nodes = frame(app, vec![]).platform_output.accesskit_update?.nodes;
                let node = nodes.iter().map(|(_, node)| node).find(|node| {
                    let named = node.label() == Some(label)
                        || node.labelled_by().iter().any(|id| nodes.iter().any(|(key, name)| key == id && name.label() == Some(label)));
                    named && role.is_none_or(|role| node.role() == role) && node.bounds().is_some()
                })?;
                let bounds = node.bounds()?;
                Some(Rect::from_min_max(pos2(bounds.x0 as f32, bounds.y0 as f32), pos2(bounds.x1 as f32, bounds.y1 as f32)))
            };
            let click = |app: &mut VectorcraftApp, at: Pos2| {
                assert!(viewport.contains(at), "{language}: pointer target is outside the actual 800 × 500 viewport: {at:?}");
                frame(app, vec![Event::PointerMoved(at)]);
                for pressed in [true, false] {
                    frame(app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
                }
                frame(app, vec![]);
                frame(app, vec![]);
            };
            let reach = |app: &mut VectorcraftApp, name: &str, role: Option<Role>, x: f32| {
                let mut found = None;
                for _ in 0..7 {
                    found = locate(app, name, role);
                    if let Some(rect) = found.filter(|rect| viewport.contains(rect.center())) {
                        return rect;
                    }
                    frame(app, vec![Event::PointerMoved(pos2(x, 310.0))]);
                    frame(
                        app,
                        vec![Event::MouseWheel {
                            unit: MouseWheelUnit::Point,
                            delta: vec2(0.0, -110.0),
                            phase: TouchPhase::Move,
                            modifiers: Modifiers::NONE,
                            source: MouseWheelSource::Unknown,
                        }],
                    );
                }
                panic!("{language}: {name} cannot be reached in the actual viewport: {found:?}");
            };
            let label = |name: &'static str| crate::i18n::tr(lang, name);

            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let node = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            let history = app.session.active().unwrap().history.undo.len();
            frame(&mut app, vec![]);
            assert_eq!(ctx.content_rect(), viewport);
            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            let gallery = locate(&mut app, label("Effect Gallery"), Some(Role::Dialog)).expect("localized Effect Gallery");
            let picture = locate(&mut app, label("Preview"), Some(Role::Image)).expect("localized preview image");
            let ok = locate(&mut app, label("OK"), Some(Role::Button)).expect("localized OK button");
            eprintln!("{language}: window {viewport:?}, Gallery {gallery:?}, picture {picture:?}, OK {ok:?}");
            preview_heights.push((language, picture.height()));
            assert!(app.session.in_interaction(), "{language}: initial live preview is active");

            let cutout_label = crate::i18n::effect_name(lang, "artistic.cutout").unwrap();
            let cutout = reach(&mut app, &cutout_label, None, 330.0);
            click(&mut app, cutout.center());
            assert_eq!(
                effects(&app, node).first().map(|effect| effect.id.as_str()),
                Some("artistic.cutout"),
                "{language}: filter click updates preview"
            );

            let levels_label = label("Levels");
            let levels = if let Some(rect) = locate(&mut app, levels_label, None) {
                rect
            } else {
                let rect = reach(&mut app, "Levels", None, 550.0);
                eprintln!("{language}: generic setting shown as Levels instead of {levels_label}");
                rect
            };
            let preview = reach(&mut app, label("Preview"), Some(Role::CheckBox), 550.0);
            eprintln!("{language}: Cutout {cutout:?}, Levels {levels:?}, Preview checkbox {preview:?}");
            assert!(viewport.contains(levels.center()), "{language}: Levels numeric field is reachable");
            click(&mut app, preview.center());
            assert!(effects(&app, node).is_empty(), "{language}: turning Preview off restores the original");
            click(&mut app, ok.center());
            let applied = effects(&app, node);
            assert_eq!(applied.len(), 1, "{language}: pointer OK applies one effect");
            assert_eq!(applied[0].id, "artistic.cutout");
            assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
            assert!(!app.session.in_interaction());

            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            let cancel = locate(&mut app, label("Cancel"), Some(Role::Button)).expect("localized Cancel button");
            assert!(app.session.in_interaction(), "{language}: reopening starts another preview");
            click(&mut app, cancel.center());
            let after_cancel = effects(&app, node);
            assert_eq!(after_cancel.len(), 1, "{language}: pointer Cancel discards only the second preview");
            assert_eq!(after_cancel[0].id, "artistic.cutout");
            assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
            assert!(!app.session.in_interaction());
        }
        assert!(preview_heights.iter().all(|(_, height)| *height >= 64.0), "the preview is an artwork sample: {preview_heights:?}");
    }

    #[test]
    fn the_narrow_filter_gallery_elides_a_long_word_and_shows_it_on_hover() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::tooltip::DELAY;

        const NAME: &str = "Underpainting";
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        let mut panel = Panel::new(app, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        });
        panel.room(egui::vec2(800.0, 600.0)).frame();
        panel.app().run("ui.effectGalleryDialog", json!({})).unwrap();
        panel.frame();
        panel.frame();

        let start = panel.painted("Cutout").into_iter().next().expect("the Artistic category opens with Cutout");
        let caption = (0..8)
            .find_map(|_| {
                if let Some((rect, _, elided)) = panel.painted_runs(NAME).into_iter().find(|(rect, clip, _)| clip.contains(rect.center())) {
                    assert!(elided, "the gallery cuts the word at the end of the line");
                    return Some(rect);
                }
                panel.scroll_at(start.center(), -90.0);
                None
            })
            .expect("Underpainting can scroll into view in the Artistic grid");

        let whole = |panel: &Panel| panel.painted_runs(NAME).iter().filter(|(_, _, elided)| !elided).count();
        let before = whole(&panel);
        panel.frame_with(vec![egui::Event::PointerMoved(caption.center())]);
        panel.advance(DELAY + 0.1);
        panel.frame();
        panel.frame();
        assert!(whole(&panel) > before, "hovering the elided caption shows the full word");
    }

    /// The bounds of the first accessibility node named `label` (and of `role`, when given), in `window` points, at
    /// `scale` pixels to a point.
    fn bounds(app: &mut VectorcraftApp, window: egui::Rect, scale: f32, label: &str, role: Option<egui::accesskit::Role>) -> Option<egui::Rect> {
        let ctx = app.ui_ctx.clone().unwrap();
        let mut nodes = Vec::new();
        for _ in 0..3 {
            ctx.enable_accesskit();
            let mut input = egui::RawInput { screen_rect: Some(window), ..Default::default() };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(scale);
            nodes = crate::testing::app_frame(app, &ctx, input).platform_output.accesskit_update.map(|update| update.nodes).unwrap_or_default();
        }
        let node = nodes.iter().map(|(_, node)| node).find(|node| {
            let named = node.label() == Some(label)
                || node.labelled_by().iter().any(|id| nodes.iter().any(|(key, name)| key == id && name.label() == Some(label)));
            named && role.is_none_or(|role| node.role() == role) && node.bounds().is_some()
        })?;
        let b = node.bounds()?;
        Some(egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
    }

    /// The preview stands at the start beside the category folders and the settings, side by side, and is larger
    /// than a filter's thumbnail; in a short window the dialog still fits, and at twice the density the preview keeps
    /// its size in points. Brazilian Portuguese has the longest labels of the reported layout.
    #[test]
    fn gallery_layout_puts_preview_folders_and_settings_side_by_side() {
        use egui::accesskit::Role;
        use egui::{Pos2, Rect, vec2};

        let cases = [
            ("en", vec2(1280.0, 800.0), 1.0),
            ("en", vec2(1280.0, 800.0), 2.0),
            ("pt-br", vec2(1280.0, 800.0), 1.0),
            ("pt-br", vec2(900.0, 560.0), 1.0),
        ];
        let mut widths = Vec::new();
        for (language, size, scale) in cases {
            let window = Rect::from_min_size(Pos2::ZERO, size);
            let bounds = |app: &mut VectorcraftApp, label: &str, role| bounds(app, window, scale, label, role);
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.session.prefs.interface_language = language.to_owned();
            let lang = app.ui_language();
            let label = |name: &'static str| crate::i18n::tr(lang, name);
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
            bounds(&mut app, "", None);
            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            let at = format!("{language} at {size:?} scale {scale}");
            let gallery = bounds(&mut app, label("Effect Gallery"), Some(Role::Dialog)).expect("the gallery");
            let preview = bounds(&mut app, label("Preview"), Some(Role::Image)).expect("the preview");
            // A filter of the folder that opens with the gallery; the stack's one layer is another filter.
            let cutout = crate::i18n::effect_name(lang, "artistic.cutout").unwrap();
            let tile = bounds(&mut app, &cutout, None).expect("the Cutout tile");
            // The settings' Filter select is named by the framework's own words, which this check reads in English.
            let filter = bounds(&mut app, "Filter", None);
            assert!(filter.is_some() || language != "en", "{at}: the settings' Filter select");
            let ok = bounds(&mut app, label("OK"), Some(Role::Button)).expect("OK");
            assert_eq!(app.ui_ctx.as_ref().unwrap().pixels_per_point(), scale, "{at}: the window's density");
            if language == "en" {
                widths.push(preview.width());
            }
            eprintln!("{at}: gallery {gallery:?}, preview {preview:?}, tile {tile:?}, filter {filter:?}, OK {ok:?}");
            assert!(window.contains_rect(gallery), "{at}: the gallery fits the window: {gallery:?}");
            assert!(gallery.contains_rect(preview) && gallery.contains_rect(ok), "{at}: the preview and OK are inside the gallery");
            assert!(preview.right() <= tile.left(), "{at}: the folders stand after the preview: {preview:?} {tile:?}");
            assert!(preview.top() < tile.bottom() && tile.top() < preview.bottom(), "{at}: the preview and the folders share a line");
            assert!(preview.width() > 2.0 * tile.width(), "{at}: the preview is larger than a thumbnail: {preview:?} {tile:?}");
            if let Some(filter) = filter {
                assert!(tile.right() <= filter.left(), "{at}: the settings stand after the folders: {tile:?} {filter:?}");
            }
        }
        assert!((widths[0] - widths[1]).abs() <= 1.0, "the preview keeps its size in points at twice the density: {widths:?}");
    }

    /// The preview's raster has a texel per device pixel and draws its filters at document size whatever the
    /// density; a density that is not a positive number counts as one pixel to a point.
    #[test]
    fn preview_sample_follows_the_density() {
        use super::PreviewSample;
        let one = PreviewSample::new(200.0, 1.0);
        let two = PreviewSample::new(200.0, 2.0);
        assert_eq!((two.width, two.height), (2 * one.width, 2 * one.height));
        assert_eq!(two.width as f64 * two.px, one.width as f64 * one.px, "the same document width at both densities");
        assert!(one.height < one.width, "the preview is wider than it is high");
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(PreviewSample::new(200.0, bad), one, "density {bad}");
        }
        let empty = PreviewSample::new(0.0, 1.0);
        assert!(empty.width >= 1 && empty.height >= 1, "{empty:?}");
    }

    /// The thumbnail of `filter` for a request `side` pixels wide, from the job the gallery queues.
    fn thumbnail_of(filter: &str, side: u32) -> egui::ColorImage {
        use craft::ui::primitives::textures::{LoadedPicture, ThumbRender, ThumbRequest, ThumbSource as _};
        let key = craft::imaging::ui::filter_gallery::GalleryThumb::new(filter);
        let ThumbRender::Later(job) = super::Thumbs.render(&key, &ThumbRequest::exact(side as f32, 1.0)) else { panic!("expected a background job") };
        let Ok(LoadedPicture::Image(image)) = job(&craft::host::queue::Cancel::new()) else { panic!("expected the thumbnail") };
        image
    }

    /// The mean brightness step between horizontal neighbors: near zero for a picture blurred away.
    fn detail(image: &egui::ColorImage) -> f64 {
        let gray = |c: egui::Color32| (f64::from(c.r()) + f64::from(c.g()) + f64::from(c.b())) / 3.0;
        let steps: Vec<f64> = image.pixels.chunks(image.size[0]).flat_map(|row| row.windows(2).map(|p| (gray(p[0]) - gray(p[1])).abs())).collect();
        steps.iter().sum::<f64>() / steps.len() as f64
    }

    /// The embedded picture decodes, has the preview's shape and is larger than the preview at twice the density.
    #[test]
    fn the_embedded_picture_decodes_at_the_previews_shape() {
        let picture = super::sample();
        assert_ne!(*picture, super::plain_drawing(), "the picture, not the drawing that stands in for it");
        assert_eq!(picture.height() as usize, super::picture_height(picture.width() as usize));
        let ctx = crate::testing::ui_context();
        let mut points = 0.0;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            use craft::ui::contract::LeastWidth;
            points = LeastWidth::SideMenu.points(craft::ui::runtime::env::Env::of(ui).tokens.tokens());
        });
        out.textures_delta.clear();
        let preview = super::PreviewSample::new(points, 2.0);
        assert!(points > 0.0 && picture.width() as usize >= preview.width, "{} {preview:?}", picture.width());
        let clear = picture.pixels().filter(|p| p[3] != 255).count();
        assert_eq!(clear, 0, "the filters read the pixels as premultiplied");
    }

    /// Bytes that are not a picture, and a picture cut short, give the plain drawing in the same shape.
    #[test]
    fn a_picture_that_cannot_be_decoded_gives_the_plain_drawing() {
        for bytes in [&b"not a picture"[..], &[], &super::SAMPLE_WEBP[..64]] {
            let drawn = super::decode_sample(bytes);
            assert_eq!(drawn, super::plain_drawing(), "{} bytes", bytes.len());
        }
        let plain = super::plain_drawing();
        assert_eq!(plain.height() as usize, super::picture_height(plain.width() as usize));
        assert!(plain.pixels().any(|p| p != plain.get_pixel(0, 0)), "something for a filter to change");
    }

    /// A thumbnail shows the whole picture in its own shape, as wide as asked for up to the widest thumbnail.
    #[test]
    fn thumbnails_keep_the_pictures_shape() {
        for filter in ["texture.stainedGlass", "texture.grain"] {
            for side in [48, 96, 144, 240] {
                let [w, h] = thumbnail_of(filter, side).size;
                assert_eq!(w, (side as usize).min(super::COARSE_WIDTH), "{filter} {side}: {w} by {h}");
                assert_eq!(h, super::picture_height(w), "{filter} {side}: {w} by {h}");
            }
        }
    }

    /// A filter with large features changes the picture and still shows more of it than the filter run at the tile's
    /// own size does.
    #[test]
    fn a_coarse_filters_thumbnail_keeps_detail() {
        let shown = thumbnail_of("sketch.chrome", 48);
        let [w, h] = shown.size;
        assert_ne!(shown, super::color_image(&super::sample_picture(w, h), w, h), "the filter changes the picture");
        let small = super::color_image(&super::filtered("sketch.chrome", &super::default_params("sketch.chrome"), w, h), w, h);
        assert!(detail(&shown) > detail(&small), "{} {}", detail(&shown), detail(&small));
    }

    /// Fine grain is still there in the thumbnail: it is rougher than the picture without the filter.
    #[test]
    fn a_fine_filters_thumbnail_keeps_its_grain() {
        for side in [48, 96] {
            let shown = thumbnail_of("texture.grain", side);
            let [w, h] = shown.size;
            let plain = super::color_image(&super::sample_picture(w, h), w, h);
            assert!(detail(&shown) > 1.1 * detail(&plain), "{side}: {} {}", detail(&shown), detail(&plain));
        }
    }

    /// Asking for a size again scales nothing, and a size is dropped once enough others were asked for.
    #[test]
    fn the_picture_is_scaled_once_for_a_size() {
        use std::sync::Arc;
        let scaled = super::ScaledSample::new();
        let first = scaled.at(20, 14);
        assert_eq!(first.len(), 20 * 14 * 4);
        assert!(Arc::ptr_eq(&first, &scaled.at(20, 14)));
        for n in 1..=super::ScaledSample::KEPT {
            assert_eq!(scaled.at(20 + n, 14).len(), (20 + n) * 14 * 4);
        }
        assert!(!Arc::ptr_eq(&first, &scaled.at(20, 14)), "the oldest size was dropped");
    }

    /// A canceled thumbnail job renders nothing.
    #[test]
    fn a_canceled_thumbnail_job_stops() {
        use craft::ui::primitives::textures::{ThumbRender, ThumbRequest, ThumbSource as _};
        let key = craft::imaging::ui::filter_gallery::GalleryThumb::new("sketch.chrome");
        let ThumbRender::Later(job) = super::Thumbs.render(&key, &ThumbRequest::exact(80.0, 1.0)) else { panic!("expected a background job") };
        let cancel = craft::host::queue::Cancel::new();
        cancel.cancel();
        assert!(job(&cancel).is_err());
    }

    #[test]
    fn stack_preview_is_one_interaction() {
        let (mut app, ctx, node) = drawing();
        set(&app, &ctx, "effects", json!([{ "filter": "artistic.cutout", "visible": true, "params": { "levels": 3 } }]));
        frame(&mut app, &ctx);
        assert!(app.session.in_interaction(), "the stack previews on the canvas");
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id())));
        frame(&mut app, &ctx);
        assert!(!app.session.in_interaction());
        assert!(effects(&app, node).is_empty());
    }

    #[test]
    fn gallery_previews_and_applies_to_a_targeted_layer_without_selected_art() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let layer = app.run("layer.new", json!({"name": "Gallery target"})).unwrap()["id"].as_u64().unwrap();
        let art = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run("object.lock", json!({"ids": [art]})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert!(app.run("ui.effectGalleryDialog", json!({})).is_err());
        app.run("layer.target", json!({"id": layer})).unwrap();
        assert!(app.session.doc().unwrap().selection.objects.is_empty());

        let stack = json!([{ "filter": "artistic.cutout", "visible": true, "params": { "levels": 3 } }]);
        let steps = app.session.doc().unwrap().history.undo.len();
        for confirm in [false, true] {
            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            set(&app, &ctx, "effects", stack.clone());
            frame(&mut app, &ctx);
            assert!(app.session.in_interaction());
            assert_eq!(effects(&app, layer)[0].id, "artistic.cutout");
            assert!(effects(&app, art).is_empty());

            let dialogs = app.dialogs().unwrap();
            if confirm {
                assert!(!dialogs.with(|host| host.confirm_by_id(&ctx, id())));
                frame(&mut app, &ctx);
                assert!(dialogs.with(|host| host.confirm_by_id(&ctx, id())));
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1);
                assert_eq!(effects(&app, layer)[0].id, "artistic.cutout");
                app.run("edit.undo", json!({})).unwrap();
            } else {
                assert!(dialogs.with(|host| host.cancel_by_id(&ctx, id())));
                frame(&mut app, &ctx);
            }
            assert!(!app.session.in_interaction());
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps);
            assert!(effects(&app, layer).is_empty());
            assert!(effects(&app, art).is_empty());
        }
    }

    #[test]
    fn stack_ok_is_one_undo_step() {
        let (mut app, ctx, node) = drawing();
        set(
            &app,
            &ctx,
            "effects",
            json!([
                { "filter": "artistic.cutout", "visible": true, "params": { "levels": 3 } },
                { "filter": "stylize.glowingEdges", "visible": false, "params": { "edgeWidth": 2 } }
            ]),
        );
        frame(&mut app, &ctx);
        let steps = app.session.active().unwrap().history.undo.len();
        // OK is held: the first answer files the batch, the pump commits it, the second closes the dialog.
        let dialogs = app.dialogs().unwrap();
        assert!(!dialogs.with(|host| host.confirm_by_id(&ctx, id())));
        frame(&mut app, &ctx);
        assert!(dialogs.with(|host| host.confirm_by_id(&ctx, id())));
        let applied = effects(&app, node);
        assert_eq!(applied.len(), 2);
        assert_eq!(applied[0].id, "artistic.cutout");
        assert_eq!(applied[0].params.get("levels").and_then(Value::as_i64), Some(3));
        assert_eq!(applied[1].id, "stylize.glowingEdges");
        assert!(!applied[1].visible);
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);
    }

    /// A delayed Load Texture… reply follows its layer when it moves. Deleting the layer, changing its filter, or
    /// closing the gallery drops the reply.
    #[test]
    fn settings_load_texture_answers_into_the_gallery() {
        use vectorcraft_effects::pixel::{TEXTURE_IMAGE, texture};
        let dir = std::env::temp_dir().join(format!("vectorcraft-gallery-texture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("texture.png");
        image::RgbaImage::from_fn(6, 4, |x, y| image::Rgba([(x * 40) as u8, (y * 60) as u8, 90, 255])).save(&path).unwrap();
        let picked = path.to_string_lossy().into_owned();
        let (mut app, ctx, _) = drawing();
        app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
        let picker = crate::tests::picks::scripted(&mut app);
        let loaded_rows = |app: &VectorcraftApp| -> Vec<bool> {
            let fields = app.dialogs().unwrap().with(|host| host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap().json_fields().unwrap());
            fields["effects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|layer| {
                    let params = &layer["params"];
                    params[TEXTURE_IMAGE].as_str().and_then(texture).map(|t| t.size()) == Some((6, 4)) && params["texture"] == json!("loaded")
                })
                .collect()
        };
        let rough_pastels = || {
            let layer = json!({ "filter": "artistic.roughPastels", "visible": true, "params": {} });
            json!([layer, layer])
        };
        // Selects `row`, presses Browse of its Texture row, and lets `meanwhile` change the gallery before the answer.
        let ask = |app: &mut VectorcraftApp, row: usize, meanwhile: &dyn Fn(&mut VectorcraftApp)| {
            set(app, &ctx, "effects", rough_pastels());
            set(app, &ctx, "select", json!(row));
            // The Texture row's Browse press, as the dialog's pass records it.
            app.dialogs().unwrap().with(|host| {
                let dialog = host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap();
                let layer = &dialog.session.effects[dialog.selected];
                dialog.asked = Some((layer.id, layer.filter.clone()));
            });
            frame(app, &ctx);
            meanwhile(app);
            picker.answer(&[picked.as_str()]);
            crate::file_asks::poll(app);
            loaded_rows(app)
        };
        assert_eq!(ask(&mut app, 1, &|_| {}), [false, true], "the selected layer asked");
        assert_eq!(ask(&mut app, 0, &|app| set(app, &ctx, "move", json!({"from": 0, "to": 1}))), [false, true], "the layer that asked moved");
        assert_eq!(ask(&mut app, 1, &|app| set(app, &ctx, "delete", json!(true))), [false], "the layer that asked was deleted");
        assert_eq!(
            ask(&mut app, 1, &|app| set(app, &ctx, "filter", json!("distort.glass"))),
            [false, false],
            "the layer that asked has another filter"
        );
        assert_eq!(
            ask(&mut app, 1, &|app| {
                set(app, &ctx, "filter", json!("distort.glass"));
                set(app, &ctx, "filter", json!("artistic.roughPastels"));
            }),
            [false, false],
            "the layer that asked returned to its original filter"
        );
        let reopen = |app: &mut VectorcraftApp| {
            assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id())));
            frame(app, &ctx);
            super::open(app, &json!({})).unwrap();
        };
        // Both openings start with identical stacks, which gives their corresponding layers the same session-local IDs.
        reopen(&mut app);
        let answers = ask(&mut app, 0, &|app| {
            reopen(app);
            set(app, &ctx, "effects", rough_pastels());
        });
        assert_eq!(answers, [false, false], "a reopened gallery keeps its own textures");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn texture_png(width: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(width, 4, image::Rgba([40, 60, 90, 255]))
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn texture_replies_go_to_their_own_layers() {
        use vectorcraft_effects::pixel::{TEXTURE_IMAGE, texture};

        let (mut app, ctx, _) = drawing();
        let picker = crate::tests::picks::scripted(&mut app);
        let layer = json!({ "filter": "artistic.roughPastels", "visible": true, "params": {} });
        set(&app, &ctx, "effects", json!([layer, layer]));
        let dialogs = app.dialogs().unwrap();
        let ask = |app: &mut VectorcraftApp, row: usize| {
            dialogs.with(|host| {
                let dialog = host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap();
                let layer = &dialog.session.effects[row];
                dialog.asked = Some((layer.id, layer.filter.clone()));
            });
            frame(app, &ctx);
            dialogs.with(|host| host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap().texturing.last().unwrap().0)
        };
        for row in 0..2 {
            ask(&mut app, row);
        }
        assert_eq!(picker.requests().len(), 2);

        let read_fields = || dialogs.with(|host| host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap().json_fields().unwrap());
        let before = read_fields();
        // The newest request is answered first.
        picker.answer_contents(&[("second.png", &texture_png(8))]);
        crate::file_asks::poll(&mut app);
        let after_second = read_fields();
        assert_eq!(after_second["effects"][0], before["effects"][0]);
        let params = &after_second["effects"][1]["params"];
        assert_eq!(params[TEXTURE_IMAGE].as_str().and_then(texture).map(|t| t.size()), Some((8, 4)));
        assert_eq!(params["texture"], "loaded");

        picker.answer_contents(&[("first.png", &texture_png(6))]);
        crate::file_asks::poll(&mut app);

        let fields = read_fields();
        for (row, width) in [6, 8].into_iter().enumerate() {
            let params = &fields["effects"][row]["params"];
            assert_eq!(params[TEXTURE_IMAGE].as_str().and_then(texture).map(|t| t.size()), Some((width, 4)));
            assert_eq!(params["texture"], "loaded");
        }

        set(&app, &ctx, "select", json!(0));
        let first = ask(&mut app, 0);
        set(&app, &ctx, "filter", json!("distort.glass"));
        set(&app, &ctx, "filter", json!("artistic.roughPastels"));
        let second = ask(&mut app, 0);
        dialogs.with(|host| {
            let dialog = host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap();
            let before = dialog.json_fields().unwrap();
            dialog.answer_texture(first, super::effect::texture_fields(&texture_png(6)).unwrap());
            assert_eq!(dialog.json_fields().unwrap(), before);
            dialog.answer_texture(second, super::effect::texture_fields(&texture_png(8)).unwrap());
            let fields = dialog.json_fields().unwrap();
            let params = &fields["effects"][0]["params"];
            assert_eq!(params[TEXTURE_IMAGE].as_str().and_then(texture).map(|t| t.size()), Some((8, 4)));
            assert_eq!(params["texture"], "loaded");
        });
    }

    #[test]
    fn gallery_color_row_draws_the_printable_color_and_keeps_its_value() {
        use crate::tests::panel_harness::{Panel, assert_shown_printable};
        use vectorcraft_color::Color;

        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 700.0));
        let picked = [3.0 / 255.0, 7.0 / 255.0, 250.0 / 255.0];
        {
            let mut app = panel.app();
            super::open(&mut app, &json!({})).unwrap();
            let ctx = app.ui_ctx.as_ref().unwrap();
            set(&app, ctx, "filter", json!("artistic.neonGlow"));
            set(&app, ctx, "params", json!({"color": picked}));
            set(&app, ctx, "preview", json!(false));
        }
        panel.frame();
        panel.frame();
        assert_shown_printable(&mut panel, Color::rgb8(3, 7, 250), 1);

        let app = panel.app();
        let fields = app.dialogs().unwrap().with(|host| host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap().session.effects[0].fields.clone());
        assert_eq!(fields.color("color"), Some(picked));
    }

    /// The gallery over a window, with two Neon Glow layers in their default color and the lower one selected. Returns
    /// the square's id too.
    fn two_neon_glows() -> (crate::tests::panel_harness::Panel, u64) {
        two_neon_glows_in(vectorcraft_color::cms::SRGB)
    }

    /// [`two_neon_glows`] over a drawing in the RGB space `profile`.
    fn two_neon_glows_in(profile: &str) -> (crate::tests::panel_harness::Panel, u64) {
        let app = VectorcraftApp::new(Session::new(), Default::default());
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 700.0));
        let node = open_over_new_drawing(&mut panel, profile);
        (panel, node)
    }

    /// Opens the gallery with two Neon Glow layers over a rectangle of a new drawing in the RGB space `profile`, and gives
    /// the rectangle's id.
    fn open_over_new_drawing(panel: &mut crate::tests::panel_harness::Panel, profile: &str) -> u64 {
        let node = {
            let mut app = panel.app();
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            if profile != vectorcraft_color::cms::SRGB {
                app.run("edit.assignProfile", json!({"rgb": profile})).unwrap();
            }
            let node = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
            super::open(&mut app, &json!({})).unwrap();
            node["id"].as_u64().unwrap()
        };
        set_in(panel, "filter", json!("artistic.neonGlow"));
        set_in(panel, "add", json!(true));
        set_in(panel, "select", json!(0));
        panel.frame();
        node
    }

    /// [`set`] on the gallery of `panel`, then a frame.
    fn set_in(panel: &mut crate::tests::panel_harness::Panel, field: &str, value: Value) {
        let ctx = panel.ctx().clone();
        set(&panel.app(), &ctx, field, value);
        panel.frame();
    }

    /// Presses the settings' color swatch and returns the color picker it opens over the gallery.
    fn press_swatch(panel: &mut crate::tests::panel_harness::Panel) -> DialogId {
        panel.click_role("Color", craft::ui::contract::Role::COLOR_WELL);
        panel.frame();
        let open = crate::tests::picks::open_dialogs(&panel.app());
        open.iter().find(|dialog| dialog.parent == Some(id())).expect("the swatch opens a color picker over the gallery").id
    }

    /// Picks `hex` in the open `picker` and presses its OK.
    fn pick(panel: &mut crate::tests::panel_harness::Panel, picker: DialogId, hex: &str) {
        let ctx = panel.ctx().clone();
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(&ctx, picker, "color", json!(hex))).unwrap();
        assert!(dialogs.with(|host| host.confirm_by_id(&ctx, picker)), "the picker takes OK");
        panel.frame();
    }

    /// The color of each layer, bottom first, as hex; `None` for a layer that holds no color.
    fn layer_colors(panel: &crate::tests::panel_harness::Panel) -> Vec<Option<String>> {
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| {
            let dialog = host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap();
            let color = |effect: &super::EffectLayer| effect.fields.color("color").map(|rgb| super::Srgba::from_rgb_array(rgb).to_hex());
            dialog.session.effects.iter().map(color).collect()
        })
    }

    /// A press of a color swatch in the settings opens the color picker, and its OK colors the selected layer only: the
    /// canvas previews the color, a refusal of the earlier stack is cleared, and the gallery's OK applies it in one
    /// undo step. The picker's Cancel changes nothing.
    #[test]
    fn settings_color_swatch_opens_the_color_picker_and_takes_its_color() {
        let (mut panel, node) = two_neon_glows();
        let ctx = panel.ctx().clone();
        let dialogs = panel.app().dialogs().unwrap();
        let before = layer_colors(&panel);
        assert_eq!(before, [Some("#0000ff".to_owned()), Some("#0000ff".to_owned())]);

        let picker = press_swatch(&mut panel);
        let opened = crate::tests::picks::open_dialogs(&panel.app()).into_iter().find(|dialog| dialog.id == picker).unwrap();
        assert_eq!(opened.fields.unwrap()["color"], "#0000ff");
        dialogs.with(|host| host.set_json_field(&ctx, picker, "color", json!("#204060"))).unwrap();
        assert!(dialogs.with(|host| host.cancel_by_id(&ctx, picker)));
        panel.frame();
        assert_eq!(layer_colors(&panel), before, "Cancel keeps the layer's color");

        dialogs.with(|host| host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap().held.refuse("Refused".into(), Value::Null));
        let picker = press_swatch(&mut panel);
        pick(&mut panel, picker, "#204060");
        assert_eq!(layer_colors(&panel), [Some("#204060".to_owned()), before[1].clone()]);
        assert!(dialogs.with(|host| host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap().held.refusal().is_none()), "the stack changed");
        panel.frame();
        assert_eq!(effects(&panel.app(), node)[0].params["color"], "#204060", "the canvas previews the picked color");

        let steps = panel.app().session.active().unwrap().history.undo.len();
        hold_ok(&panel.app(), &ctx);
        panel.frame();
        panel.frame();
        assert!(crate::tests::picks::open_dialogs(&panel.app()).is_empty(), "OK closes the gallery");
        assert_eq!(effects(&panel.app(), node)[0].params["color"], "#204060");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
    }

    /// A color picker opened over the gallery once its drawing has closed gives a color the RGB numbers of that drawing's
    /// profile, as one opened before did.
    #[test]
    fn the_color_picker_keeps_the_closed_drawings_profile() {
        use craft::ui::contract::Role;
        use vectorcraft_color::{Color, cms};

        if !crate::testing::in_own_process("dialogs::effect_gallery::tests::the_color_picker_keeps_the_closed_drawings_profile") {
            return;
        }
        let (mut panel, _) = two_neon_glows_in(cms::DISPLAY_P3);
        let numbers = |panel: &mut crate::tests::panel_harness::Panel| {
            let picker = press_swatch(panel);
            let (ctx, dialogs) = (panel.ctx().clone(), panel.app().dialogs().unwrap());
            dialogs.with(|host| host.set_json_field(&ctx, picker, "color", json!("#2a7b9d"))).unwrap();
            panel.frame();
            panel.frame();
            let numbers = ["Red", "Green", "Blue"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).expect("an RGB field"));
            dialogs.with(|host| host.cancel_by_id(&ctx, picker));
            panel.frame();
            panel.frame();
            numbers
        };
        let own = numbers(&mut panel);
        assert_ne!(own, ["42", "123", "157"], "the drawing's space gives the color other numbers than sRGB");
        crate::tests::panel_harness::behind_an_srgb_drawing(&mut panel.app(), Color::from_hex("#2a7b9d").unwrap());
        panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
        panel.frame();
        assert_eq!(numbers(&mut panel), own);

        // Opened again over another drawing, the gallery keeps that one's profile, not that of its first drawing.
        let (mut panel, _) = two_neon_glows();
        open_over_new_drawing(&mut panel, cms::DISPLAY_P3);
        panel.app().run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
        panel.frame();
        panel.app().session.execute("file.close", &json!({"index": 1})).unwrap();
        panel.frame();
        assert_eq!(numbers(&mut panel), own, "opened again");
    }

    /// A stack set whole with color text opens the picker at the layer's color. Hex text with alpha stays as it is.
    #[test]
    fn a_hex_color_in_a_replaced_stack_opens_the_picker_at_that_color() {
        let (mut panel, _) = two_neon_glows();
        let layer = |color: &str| json!({"filter": "artistic.neonGlow", "visible": true, "params": {"color": color}});
        set_in(&mut panel, "effects", json!([layer("#204060"), layer("#20406080"), layer("#246")]));
        set_in(&mut panel, "select", json!(0));
        assert_eq!(layer_colors(&panel), [Some("#204060".to_owned()), None, Some("#224466".to_owned())]);

        let picker = press_swatch(&mut panel);
        let opened = crate::tests::picks::open_dialogs(&panel.app()).into_iter().find(|dialog| dialog.id == picker).unwrap();
        assert_eq!(opened.fields.unwrap()["color"], "#204060");
        let dialogs = panel.app().dialogs().unwrap();
        let fields = dialogs.with(|host| host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap().json_fields().unwrap());
        assert_eq!(fields["effects"][1]["params"]["color"], "#20406080");
    }

    #[test]
    fn a_failed_field_batch_keeps_the_color_picker_target() {
        let (mut panel, _) = two_neon_glows();
        let before = layer_colors(&panel);
        let picker = press_swatch(&mut panel);
        let ctx = panel.ctx().clone();
        let dialogs = panel.app().dialogs().unwrap();
        let before_preview = dialogs.with(|host| {
            let dialog = host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap();
            dialog.held.refuse("Refused".into(), json!({"answer": "before"}));
            dialog.preview_on
        });
        let fields = [
            ("filter".to_owned(), json!("artistic.roughPastels")),
            ("select".to_owned(), json!(1)),
            ("preview".to_owned(), json!(!before_preview)),
            ("unknown".to_owned(), json!(true)),
        ];

        let refusal = dialogs.with(|host| host.set_json_fields(&ctx, id(), &fields)).unwrap_err();
        assert_eq!(refusal, "unknown field `unknown`");
        dialogs.with(|host| {
            let dialog = host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap();
            assert_eq!(dialog.selected, 0);
            assert_eq!(dialog.preview_on, before_preview);
            assert!(dialog.held.refusal_blocks());
            let (reason, answer) = dialog.held.refusal().expect("the held refusal survives");
            assert_eq!(reason, &super::Label::from("Refused"));
            assert_eq!(answer, &json!({"answer": "before"}));
        });

        pick(&mut panel, picker, "#204060");
        assert_eq!(layer_colors(&panel), [Some("#204060".to_owned()), before[1].clone()]);
    }

    #[test]
    fn a_failed_field_batch_keeps_the_texture_request() {
        use vectorcraft_effects::pixel::{TEXTURE_IMAGE, texture};

        let (mut app, ctx, _) = drawing();
        let picker = crate::tests::picks::scripted(&mut app);
        let dialogs = app.dialogs().unwrap();
        let browse = || {
            dialogs.with(|host| {
                let dialog = host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap();
                let layer = &dialog.session.effects[dialog.selected];
                dialog.asked = Some((layer.id, layer.filter.clone()));
            });
        };

        set(&app, &ctx, "filter", json!("artistic.roughPastels"));
        let requests = picker.requests().len();
        browse();
        set(&app, &ctx, "filter", json!("distort.glass"));
        frame(&mut app, &ctx);
        assert_eq!(picker.requests().len(), requests);

        set(&app, &ctx, "filter", json!("artistic.roughPastels"));
        browse();
        frame(&mut app, &ctx);
        assert_eq!(picker.requests().len(), requests + 1);
        picker.fail("Could not open the file.");
        crate::file_asks::poll(&mut app);
        assert_eq!(app.ui.status, "Could not open the file.");
        browse();
        frame(&mut app, &ctx);

        let fields = [("filter".to_owned(), json!("distort.glass")), ("unknown".to_owned(), json!(true))];
        let refusal = dialogs.with(|host| host.set_json_fields(&ctx, id(), &fields)).unwrap_err();
        assert_eq!(refusal, "unknown field `unknown`");

        picker.answer_contents(&[("texture.png", &texture_png(6))]);
        crate::file_asks::poll(&mut app);
        let fields = dialogs.with(|host| host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap().json_fields().unwrap());
        let params = &fields["effects"][0]["params"];
        assert_eq!(params[TEXTURE_IMAGE].as_str().and_then(texture).map(|t| t.size()), Some((6, 4)));
        assert_eq!(params["texture"], "loaded");
    }

    #[test]
    fn pending_color_request_requires_the_filter_that_asked() {
        let (app, ctx, _) = drawing();
        app.dialogs().unwrap().with(|host| {
            let dialog = host.get_mut_by_id::<EffectGalleryDialog>(id()).unwrap();
            dialog.set_json_field(&ctx, "filter", json!("artistic.neonGlow")).unwrap();
            let layer = &dialog.session.effects[dialog.selected];
            let target = (layer.id, layer.filter.clone());
            let request = super::ColorRequest::new("color", None);

            dialog.color_request = Some((target.clone(), request.clone()));
            assert_eq!(dialog.take_color_request(), Some(request.clone()));

            dialog.color_request = Some((target, request.clone()));
            dialog.set_json_field(&ctx, "filter", json!("artistic.roughPastels")).unwrap();
            assert!(dialog.take_color_request().is_none());

            // A press before the filter went away and came back asks for nothing, and one before a refused batch still asks.
            dialog.set_json_field(&ctx, "filter", json!("artistic.neonGlow")).unwrap();
            let layer = &dialog.session.effects[dialog.selected];
            let target = (layer.id, layer.filter.clone());
            dialog.asked = Some(target.clone());
            dialog.color_request = Some((target, request.clone()));
            let away = ("filter".to_owned(), json!("artistic.roughPastels"));
            dialog.set_json_fields(&ctx, &[away, ("unknown".to_owned(), json!(true))]).unwrap_err();
            assert!(dialog.asked.is_some() && dialog.color_request.is_some());
            dialog.set_json_field(&ctx, "filter", json!("artistic.roughPastels")).unwrap();
            dialog.set_json_field(&ctx, "filter", json!("artistic.neonGlow")).unwrap();
            assert!(dialog.asked.is_none());
            assert!(dialog.take_color_request().is_none());

            dialog.set_json_field(&ctx, "add", json!(true)).unwrap();
            let layer = &dialog.session.effects[dialog.selected];
            dialog.color_request = Some(((layer.id, layer.filter.clone()), request));
            dialog.set_json_field(&ctx, "delete", json!(true)).unwrap();
            assert!(dialog.take_color_request().is_none());
        });
    }

    /// The picked color follows the layer that asked when it moves while the picker is open. When the layer was deleted
    /// or had another filter meanwhile, `ui.dialog.confirm` refuses the picker, and its OK colors nothing and says why.
    #[test]
    fn a_picked_color_follows_the_layer_that_asked() {
        let picked = Some("#204060".to_owned());
        // The layers' colors and the filter's own color after `edits` under the picker.
        let answer = |edits: &[(&str, Value)], refuses: bool| {
            let (mut panel, _) = two_neon_glows();
            let default = layer_colors(&panel)[1].clone();
            let picker = press_swatch(&mut panel);
            for (field, value) in edits {
                set_in(&mut panel, field, value.clone());
            }
            let changed = "effect layer changed";
            if refuses {
                let picker_color = |panel: &crate::tests::panel_harness::Panel| {
                    crate::tests::picks::open_dialogs(&panel.app())
                        .into_iter()
                        .find(|dialog| dialog.id == picker)
                        .expect("the color picker stays open")
                        .fields
                        .expect("the picker has fields")["color"]
                        .clone()
                };
                let before = picker_color(&panel);
                assert_ne!(before, "#204060");
                let picker_id = picker.value().to_string();
                for (method, params) in [
                    ("ui.dialog.confirm", json!({"dialog": picker_id})),
                    ("ui.dialog.set", json!({"dialog": picker_id, "action": "confirm", "color": "#204060"})),
                ] {
                    let reply = crate::testing::control_reply(&mut panel.app(), method, params);
                    assert_eq!(reply["ok"], false, "{reply}");
                    assert!(reply["error"].as_str().is_some_and(|error| error.contains(changed)), "{reply}");
                    assert_eq!(picker_color(&panel), before);
                }
            }
            pick(&mut panel, picker, "#204060");
            let refused = panel.app().ui.status.contains(changed);
            assert_eq!(refused, refuses, "{}", panel.app().ui.status);
            (layer_colors(&panel), default)
        };
        let filter = |key: &str| ("filter", json!(key));

        let (colors, default) = answer(&[("move", json!({"from": 0, "to": 1})), ("select", json!(0))], false);
        assert_eq!(colors, [default, picked], "the layer that asked moved");
        let (colors, default) = answer(&[("delete", json!(true))], true);
        assert_eq!(colors, [default], "the layer that asked was deleted");
        let (colors, default) = answer(&[filter("artistic.roughPastels")], true);
        assert_eq!(colors, [None, default], "the layer that asked has another filter");
        let (colors, default) = answer(&[filter("artistic.roughPastels"), filter("artistic.neonGlow")], true);
        assert_eq!(colors, [default.clone(), default], "the layer that asked was reset");
    }

    fn ownership_stack(app: &VectorcraftApp, ctx: &egui::Context) {
        set(app, ctx, "effects", json!([{ "filter": "artistic.cutout", "visible": true, "params": { "levels": 3 } }]));
    }

    fn second_drawing(app: &mut VectorcraftApp) -> u64 {
        app.run("file.new", json!({"width": 220, "height": 220})).unwrap();
        app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()
    }

    fn hold_ok(app: &VectorcraftApp, ctx: &egui::Context) {
        assert!(!app.dialogs().unwrap().with(|host| host.confirm_by_id(ctx, id())));
    }

    #[test]
    fn gallery_ownership_preview_resumes_in_the_opening_drawing() {
        let (mut app, ctx, original) = drawing();
        ownership_stack(&app, &ctx);
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].id, "artistic.cutout");
        let other = second_drawing(&mut app);
        frame(&mut app, &ctx);
        assert!(effects(&app, other).is_empty(), "gallery preview reached the other drawing");
        assert!(!app.session.in_interaction());
        app.run("document.activate", json!({"index": 0})).unwrap();
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].id, "artistic.cutout");
    }

    #[test]
    fn gallery_ownership_ok_refuses_the_other_drawing_and_can_retry() {
        let (mut app, ctx, original) = drawing();
        ownership_stack(&app, &ctx);
        hold_ok(&app, &ctx);
        let other = second_drawing(&mut app);
        let history = app.session.active().unwrap().history.undo.len();
        frame(&mut app, &ctx);
        assert!(effects(&app, other).is_empty(), "gallery OK reached the other drawing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history);
        app.run("document.activate", json!({"index": 0})).unwrap();
        let history = app.session.active().unwrap().history.undo.len();
        hold_ok(&app, &ctx);
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].id, "artistic.cutout");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    }

    #[test]
    fn gallery_ownership_cancel_preserves_the_other_drawings_edit() {
        let (mut app, ctx, _) = drawing();
        ownership_stack(&app, &ctx);
        frame(&mut app, &ctx);
        second_drawing(&mut app);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id())));
        frame(&mut app, &ctx);
        assert!(app.session.in_interaction(), "gallery Cancel ended the other drawing's edit");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn gallery_ownership_cancel_preserves_a_replaced_preview_in_the_same_drawing() {
        let (mut app, ctx, _) = drawing();
        ownership_stack(&app, &ctx);
        frame(&mut app, &ctx);
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id())));
        frame(&mut app, &ctx);
        assert!(app.session.in_interaction(), "gallery Cancel ended another preview on the same interaction");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn gallery_ownership_replacement_keeps_its_own_preview_and_answer() {
        let (mut app, ctx, original) = drawing();
        ownership_stack(&app, &ctx);
        frame(&mut app, &ctx);
        super::open(&mut app, &json!({})).unwrap();
        set(&app, &ctx, "effects", json!([{ "filter": "artistic.cutout", "visible": true, "params": { "levels": 5 } }]));
        frame(&mut app, &ctx);
        assert!(app.effect_dialogs.gallery.is_some(), "a replaced gallery's Cancel removed the new opening");
        assert_eq!(effects(&app, original)[0].params["levels"], 5);
        hold_ok(&app, &ctx);
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].params["levels"], 5);
    }

    #[test]
    fn gallery_ownership_ok_refuses_a_reloaded_drawing() {
        let (mut app, ctx, original) = drawing();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let folder = vectorcraft_testkit::TempDir::new("effect-gallery-opening-revert");
        let path = folder.join("drawing.vectorcraft");
        app.run("file.saveAs", json!({"path": path})).unwrap();
        app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 30, "height": 30})).unwrap();
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let source = app.session.active().unwrap();
        let (uid, generation) = (source.uid, source.reverts);
        ownership_stack(&app, &ctx);
        hold_ok(&app, &ctx);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let reloaded = app.session.active().unwrap();
        assert_eq!(reloaded.uid, uid);
        assert_ne!(reloaded.reverts, generation);
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let history = app.session.active().unwrap().history.undo.len();
        frame(&mut app, &ctx);
        assert!(effects(&app, original).is_empty(), "gallery OK reached the reloaded drawing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history);
        super::open(&mut app, &json!({})).unwrap();
        ownership_stack(&app, &ctx);
        hold_ok(&app, &ctx);
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].id, "artistic.cutout");
    }
}
