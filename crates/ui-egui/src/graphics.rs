//! Losing the graphics device, and the textures uploaded to it (#369).
//!
//! A window can lose its graphics device: a driver reset or a GPU hang on the desktop, the browser
//! dropping the page's WebGPU device or WebGL context. Everything uploaded to it is gone and
//! nothing it draws reaches the screen any more, while the app itself goes on.
//!
//! - The host reports the loss through a [`GraphicsLoss`] (from wgpu's device-lost callback, the
//!   canvas's `webglcontextlost` event), and the app keeps recovery copies of the modified
//!   documents at once ([`VectorcraftApp::graphics_lost`]).
//! - The web host then starts again with new graphics and a new egui context, handing it the same
//!   app. The app notices the new context and makes everything it uploaded to the old one again:
//!   its fonts and theme, the canvas, and every texture cache ([`TexCache`]).
//! - The desktop host can't give the window a new device. egui-wgpu hears of the loss through the
//!   same callback and keeps the lost device's surfaces when the window closes, since releasing a
//!   swapchain that still holds a frame the lost device couldn't present panics in the graphics
//!   driver layer (#6374).

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use craft::theme::ModeChoice;

use crate::VectorcraftApp;

/// Raised by the host when the window's graphics device is lost (from any thread), read on the UI
/// thread. Cheap to clone; the clones share the report.
#[derive(Clone, Default)]
pub struct GraphicsLoss(Arc<Mutex<Option<String>>>);

impl GraphicsLoss {
    /// The graphics device was lost (`why`, for the log): the next frame of `ctx` handles it. A
    /// second report before then adds nothing.
    pub fn report(&self, ctx: &egui::Context, why: impl Into<String>) {
        let why = why.into();
        log::error!("vectorcraft: the graphics device was lost: {why}");
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(why);
        ctx.request_repaint();
    }

    /// The loss reported since the last call, if any.
    pub fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// A number naming egui context `ctx`, the same every call and different from every other
/// context's.
pub(crate) fn context_tag(ctx: &egui::Context) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = egui::Id::unique("vectorcraft-context-tag");
    if let Some(tag) = ctx.data(|d| d.get_temp::<u64>(id)) {
        return tag;
    }
    ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || NEXT.fetch_add(1, Ordering::Relaxed)))
}

thread_local! {
    /// Bumped when the UI moves to a new egui context: [`TexCache`]s made before are emptied.
    static EPOCH: Cell<u64> = const { Cell::new(0) };
}

/// The UI moved to a new egui context: every [`TexCache`] of this thread empties at its next use.
pub(crate) fn forget_textures() {
    EPOCH.with(|e| e.set(e.get().wrapping_add(1)));
}

/// A per-thread cache holding textures (thumbnails, previews, samples). Textures belong to the
/// egui context they were uploaded to, so the cache goes back to `T::default()` when the UI moves
/// to another one ([`forget_textures`]). Used like the `RefCell` it wraps.
#[derive(Default)]
pub(crate) struct TexCache<T> {
    epoch: Cell<u64>,
    value: RefCell<T>,
}

impl<T: Default> TexCache<T> {
    /// Empty the cache if it was filled for another context.
    fn refresh(&self) {
        let now = EPOCH.with(Cell::get);
        if self.epoch.replace(now) != now {
            *self.value.borrow_mut() = T::default();
        }
    }

    pub(crate) fn borrow(&self) -> Ref<'_, T> {
        self.refresh();
        self.value.borrow()
    }

    pub(crate) fn borrow_mut(&self) -> RefMut<'_, T> {
        self.refresh();
        self.value.borrow_mut()
    }
}

impl VectorcraftApp {
    /// The window's graphics device was lost (`why`, from [`GraphicsLoss::take`]): recovery copies
    /// of the modified documents are written now, since the window may never draw again (even
    /// with Data Recovery turned off: they go when the documents are saved or closed) → whether
    /// every modified document has an up-to-date copy (none modified counts, and neither does what
    /// only an open dialog previews).
    pub fn graphics_lost(&mut self, why: &str) -> bool {
        if let Err(e) = self.session.execute("file.recovery.save", &serde_json::json!({})) {
            log::warn!("vectorcraft: no recovery copies after losing the graphics ({why}): {e}");
        }
        self.session.documents().iter().all(vectorcraft_engine::cmd::recovery::nothing_to_lose)
    }

    /// The window, whose graphics device is lost ([`Self::graphics_lost`]), was asked to close. It
    /// can't show the Save Changes question: [`Self::close_decision`] closes it once the files being
    /// written in the background are done, or at once when it is asked again. The modified
    /// documents keep their recovery copies for the next launch.
    pub fn close_without_questions(&mut self) {
        crate::unsaved::close_unseen(self);
    }

    /// Whether the host closes the window now: Quit has nothing left to ask or to wait for, whatever
    /// the status bar shows since.
    pub fn quits(&self) -> bool {
        self.ui.status == "quit" || self.close_waits.quits()
    }

    /// Textures live in one egui context. When the host hands the app a new one (it started again
    /// after losing its graphics), everything uploaded to the old one is made again: the fonts and
    /// theme, the canvas, the place cursor's thumbnails and every [`TexCache`]. The host hands it
    /// the window's context when it creates the app, so the first frame's input has the app's
    /// commands.
    pub fn adopt_context(&mut self, ctx: &egui::Context) {
        let tag = context_tag(ctx);
        self.ui_ctx = Some(ctx.clone());
        if self.context == tag {
            return;
        }
        ctx.add_plugin(crate::menus::model::MenuInputPass);
        // egui follows the system's light or dark mode until it is given one. The root's `EguiStyle::Theme` gives it the
        // interface theme's only where the two differ, so without this a later change of the system's mode would show.
        ctx.set_theme(match crate::theme::root_theme(&self.session.prefs).1 {
            ModeChoice::Light => egui::Theme::Light,
            _ => egui::Theme::Dark,
        });
        if self.context != 0 {
            // These questions belong to the adopted context's dialog host. Its replacement
            // cannot deliver their answers: cancel them before file polling can wait on them.
            // Deferred profile questions have no host yet and still get their turn.
            self.pending_plugin_install = None;
            crate::dialogs::profile_mismatch::cancel_open(self);
            log::info!("vectorcraft: new graphics context: uploading the UI again");
            forget_textures();
            // The IME tracker's pass numbers are per context. A new context starts at pass 0; only
            // an explicit teardown guarantees it cannot look continuous with the old context's
            // last observed pass and reuse its owner/baseline generation.
            self.ime_context.end_viewport(ctx.viewport_id());
            self.canvas.texture = None;
            self.canvas.key = None;
            self.canvas.isolation_frame = None;
        }
        self.context = tag;
    }
}

thread_local! {
    /// The one renderer of the small renders below.
    static RENDERER: RefCell<vectorcraft_render::Renderer> = RefCell::new(vectorcraft_render::Renderer::new());
}

/// `region` of `doc` at `scale` pixels to the point, transparent where nothing paints and without template layers.
pub(crate) fn art_region(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, scale: f64) -> egui::ColorImage {
    let img = RENDERER.with(|r| r.borrow_mut().render_region_words(doc, region, scale, false));
    crate::canvas::color_image_owned(img)
}

/// A small document of `size_pt` points rendered at `scale` pixels per point, transparent where
/// nothing paints. Keeps brush stroke weights visually consistent across tile sizes and HiDPI.
pub(crate) fn scaled_doc_image(
    size_pt: [f64; 2],
    scale: f64,
    build: impl FnOnce(f64, f64) -> Option<vectorcraft_doc::Document>,
) -> Option<egui::ColorImage> {
    let (w, h) = (size_pt[0].max(1.0), size_pt[1].max(1.0));
    let doc = build(w, h)?;
    let img = RENDERER.with(|r| r.borrow_mut().render_region_words(&doc, craft_geom::Rect::new(0.0, 0.0, w, h), scale.max(0.1), false));
    Some(crate::canvas::color_image_owned(img))
}

/// `region` of `doc` rendered on white, its longest side `px` pixels (artboard and page
/// thumbnails).
pub(crate) fn region_image(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, px: u32) -> egui::ColorImage {
    region_image_overprints(doc, region, px, false)
}

/// A region thumbnail with character overprints darkened when drawing a separated plate or a
/// simulated composite.
pub(crate) fn region_image_overprints(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, px: u32, overprints: bool) -> egui::ColorImage {
    let scale = f64::from(px) / region.width().max(region.height()).max(1.0);
    let opts = vectorcraft_render::RenderOptions {
        background: Some([255, 255, 255, 255]),
        skip_templates: true,
        overprint_preview: overprints,
        ..Default::default()
    };
    render_region(&doc.without_template_sublayers(), region, scale, &opts)
}

pub(crate) fn transparent_region(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, scale: f64) -> egui::ColorImage {
    render_region(doc, region, scale, &vectorcraft_render::RenderOptions { background: None, ..Default::default() })
}

fn render_region(
    doc: &vectorcraft_doc::Document,
    region: craft_geom::Rect,
    scale: f64,
    opts: &vectorcraft_render::RenderOptions,
) -> egui::ColorImage {
    let img = RENDERER.with(|r| r.borrow_mut().render_region_with_words(doc, region, scale, opts));
    crate::canvas::color_image_owned(img)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};

    use super::*;
    use crate::Services;

    /// One headless frame of the whole window (800×600) in `ctx`.
    fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
        crate::testing::app_frame(app, ctx, raw);
    }

    /// The name of texture `id` in `ctx`, if `ctx` has it.
    fn texture_name(ctx: &egui::Context, id: egui::TextureId) -> Option<String> {
        ctx.tex_manager().read().meta(id).map(|m| m.name.clone())
    }

    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        app
    }

    /// The picture of an artboard draws a layer's own fill without the shapes of its template
    /// sublayers, as an export does.
    #[test]
    fn a_region_image_leaves_template_sublayers_out_of_a_layers_fill() {
        let page = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        let picture = |template| region_image(&crate::testing::filled_layer_with_sublayer(template), page, 100);
        let template = picture(true);
        assert!(!template.pixels.is_empty(), "the picture has pixels");
        assert!(template.pixels.iter().all(|p| *p == egui::Color32::WHITE), "nothing is drawn of the template");
        assert!(picture(false).pixels.iter().any(|p| *p != egui::Color32::WHITE), "an ordinary sublayer is drawn");
    }

    #[test]
    fn a_loss_is_reported_once_from_any_thread() {
        let (loss, ctx) = (GraphicsLoss::default(), crate::testing::ui_context());
        let (l, c) = (loss.clone(), ctx.clone());
        std::thread::spawn(move || {
            l.report(&c, "Unknown: driver reset");
            l.report(&c, "Destroyed");
        })
        .join()
        .unwrap();
        assert_eq!(loss.take().as_deref(), Some("Unknown: driver reset"), "the first report wins");
        assert_eq!(loss.take(), None, "handled once");
    }

    #[test]
    fn a_tex_cache_empties_when_the_ui_moves_to_a_new_context() {
        thread_local! {
            static CACHE: TexCache<Vec<u32>> = TexCache::default();
        }
        CACHE.with(|c| c.borrow_mut().push(7));
        assert_eq!(CACHE.with(|c| c.borrow().clone()), [7]);
        forget_textures();
        assert!(CACHE.with(|c| c.borrow().is_empty()), "emptied for the new context");
        CACHE.with(|c| c.borrow_mut().push(8));
        assert_eq!(CACHE.with(|c| c.borrow().clone()), [8], "and filled again");
    }

    /// After the graphics are lost, the app uploads its canvas to the new context.
    #[test]
    fn the_app_uploads_everything_again_in_a_new_context() {
        let mut app = app();
        app.canvas.worker_started = true; // render on this thread
        let old = crate::testing::ui_context();
        for _ in 0..3 {
            frame(&mut app, &old);
        }
        let canvas = app.canvas.texture.as_ref().map(egui::TextureHandle::id).expect("the canvas is drawn");
        assert_eq!(texture_name(&old, canvas).as_deref(), Some("canvas"));

        // The host lost its graphics and started again: same app, new context.
        let new = crate::testing::ui_context();
        for _ in 0..3 {
            frame(&mut app, &new);
        }
        let canvas = app.canvas.texture.as_ref().map(egui::TextureHandle::id).expect("the canvas is drawn again");
        assert_eq!(texture_name(&new, canvas).as_deref(), Some("canvas"), "uploaded to the new context");
    }

    /// egui's own style is that of the interface theme, also when the system's mode changes while the app runs.
    #[test]
    fn the_interface_theme_sets_eguis_style_in_either_system_mode() {
        use egui::Theme;

        let mut app = app();
        let ctx = crate::testing::ui_context();
        for (brightness, theme) in [("mediumDark", Theme::Dark), ("light", Theme::Light)] {
            app.session.prefs.ui_brightness = brightness.into();
            for system in [Theme::Dark, Theme::Light] {
                for _ in 0..2 {
                    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
                    let raw = egui::RawInput { screen_rect, system_theme: Some(system), ..Default::default() };
                    crate::testing::app_frame(&mut app, &ctx, raw);
                }
                assert_eq!(ctx.theme(), theme, "{brightness} on a {system:?} system");
            }
        }
    }

    #[test]
    fn losing_the_graphics_keeps_recovery_copies_at_once() {
        let store = Arc::new(MemoryStore::default());
        let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
        assert!(app.graphics_lost("test"), "nothing modified: nothing to lose");
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        app.session.prefs.autosave_recovery = false;
        assert!(app.graphics_lost("test"), "copied even with Data Recovery off");
        assert_eq!(store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count(), 1);
        // The copy holds all the confirmed work while a dialog previews its values.
        app.session.begin_interaction("Move").unwrap();
        app.session.active_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
        app.session.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
        assert!(app.graphics_lost("test"), "a preview is not work to lose");
        // Without a store the work isn't safe.
        assert!(!self::app().graphics_lost("test"));
    }
}
