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

use std::sync::{Arc, Mutex};
use vectorcraft_ui_dialogs::graphics::{EPOCH, render_region};
pub(crate) use vectorcraft_ui_dialogs::graphics::{ShownPictures, TexCache, note_drawing, region_image_overprints};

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

pub(crate) use vectorcraft_ui_dialogs::host::context_tag;

/// The UI moved to a new egui context: every [`TexCache`] of this thread empties at its next use.
pub(crate) fn forget_textures() {
    EPOCH.with(|e| e.set(e.get().wrapping_add(1)));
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

    /// The system ends the session, or only asks the app to close (`closes` is false): it can stop the
    /// process as soon as the host has answered, so recovery copies of the unsaved changes are written
    /// before this returns. At the end of the session the app then closes without a question
    /// ([`Self::quits`]), and the next launch offers the copies. Without unsaved changes it keeps none. A
    /// Shape Builder merge that is still computed is waited for only after the copies are written, when an
    /// SVG Source draft is applied.
    pub fn session_ends(&mut self, closes: bool) {
        crate::unsaved::session_ends(self, closes);
    }

    /// The window closes. When that was not decided here ([`Self::quits`], [`Self::close_decision`]), the display
    /// server went away or the window failed, and an update that is ready waits for the next launch. Recovery copies
    /// of unsaved changes are written as at the end of the session ([`Self::session_ends`]). With nothing unsaved the
    /// copies that are not needed any more go.
    pub fn closes_unasked(&mut self) {
        if self.quits() {
            return;
        }
        if crate::unsaved::any_dirty(self) {
            self.session_ends(true);
        } else if !self.close_waits.window_close_accepted {
            #[cfg(not(target_arch = "wasm32"))]
            self.leave_pending_update();
            if self.background.idle() {
                crate::recovery::forget_all(self);
            }
        }
    }

    /// The system asks whether it may end the session or close the app. Nothing ends yet. The next frame starts
    /// recovery copies in the background of the documents that changed since their last ones, as Data Recovery does
    /// when its interval is over, so that little is left to write when [`Self::session_ends`] follows.
    pub fn session_may_end(&mut self) {
        crate::recovery::round_soon(self);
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
        // In the browser the record of the What's New entries that were seen goes with the old context.
        if self.context != 0 && self.context != tag && crate::whats_new::state_key(self).is_some_and(|(unread, _)| unread == 0) {
            self.ui.first_start = true;
        }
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

/// `region` of `doc` at `scale` pixels to the point, transparent where nothing paints, without template layers and
/// with pure CMYK black as the canvas shows it.
pub(crate) fn art_region(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, scale: f64) -> egui::ColorImage {
    render_region(doc, region, scale, &vectorcraft_render::RenderOptions::for_region_preview(false))
}

/// A small document of `size_pt` points rendered at `scale` pixels per point as [`art_region`] draws it. Keeps
/// brush stroke weights visually consistent across tile sizes and HiDPI.
pub(crate) fn scaled_doc_image(
    size_pt: [f64; 2],
    scale: f64,
    build: impl FnOnce(f64, f64) -> Option<vectorcraft_doc::Document>,
) -> Option<egui::ColorImage> {
    let (w, h) = (size_pt[0].max(1.0), size_pt[1].max(1.0));
    let doc = build(w, h)?;
    Some(art_region(&doc, craft_geom::Rect::new(0.0, 0.0, w, h), scale.max(0.1)))
}

/// Draws `region` of `doc` at `scale` on a transparent background for the marks of a printed sheet.
/// Pure CMYK black uses the color of its ink regardless of Appearance of Black › On Screen.
pub(crate) fn transparent_region(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, scale: f64) -> egui::ColorImage {
    render_region(doc, region, scale, &vectorcraft_render::RenderOptions { background: None, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_ui_dialogs::graphics::region_image;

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
}
