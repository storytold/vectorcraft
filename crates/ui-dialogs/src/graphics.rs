//! What the dialogs and panels of this crate use of the app's `graphics`.

use std::cell::{Cell, Ref, RefCell, RefMut};

thread_local! {
    /// Bumped when the UI moves to a new egui context: [`TexCache`]s made before are emptied.
    pub static EPOCH: Cell<u64> = const { Cell::new(0) };
}

/// A per-thread cache holding textures (thumbnails, previews, samples). Textures belong to the
/// egui context they were uploaded to, so the cache goes back to `T::default()` when the UI moves
/// to another one ([`forget_textures`]). Used like the `RefCell` it wraps.
#[derive(Default)]
pub struct TexCache<T> {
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

    /// The value, for reading.
    pub fn borrow(&self) -> Ref<'_, T> {
        self.refresh();
        self.value.borrow()
    }

    /// The value, for writing.
    pub fn borrow_mut(&self) -> RefMut<'_, T> {
        self.refresh();
        self.value.borrow_mut()
    }
}

thread_local! {
    /// The one renderer of the small renders below.
    pub static RENDERER: RefCell<vectorcraft_render::Renderer> = RefCell::new(vectorcraft_render::Renderer::new());
}

/// `region` of `doc` rendered on white, its longest side `px` pixels (artboard and page
/// thumbnails).
pub fn region_image(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, px: u32) -> egui::ColorImage {
    region_image_overprints(doc, region, px, false)
}

/// A region thumbnail with character overprints darkened when drawing a separated plate or a
/// simulated composite.
pub fn region_image_overprints(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, px: u32, overprints: bool) -> egui::ColorImage {
    let scale = f64::from(px) / region.width().max(region.height()).max(1.0);
    let opts = vectorcraft_render::RenderOptions {
        background: Some([255, 255, 255, 255]),
        skip_templates: true,
        overprint_preview: overprints,
        ..Default::default()
    };
    render_region(&doc.without_template_sublayers(), region, scale, &opts)
}

/// `region` of `doc` at `scale` as an image, with `opts`.
pub fn render_region(
    doc: &vectorcraft_doc::Document,
    region: craft_geom::Rect,
    scale: f64,
    opts: &vectorcraft_render::RenderOptions,
) -> egui::ColorImage {
    let img = RENDERER.with(|r| r.borrow_mut().render_region_with_words(doc, region, scale, opts));
    crate::canvas::color_image_owned(img)
}
