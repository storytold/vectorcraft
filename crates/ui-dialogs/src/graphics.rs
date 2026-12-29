//! What the dialogs and panels of this crate use of the app's `graphics`.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::hash::Hash;

thread_local! {
    /// Bumped when the UI moves to a new egui context: [`TexCache`]s made before are emptied.
    pub static EPOCH: Cell<u64> = const { Cell::new(0) };
}

/// A per-thread cache holding textures (thumbnails, previews, samples). Textures belong to the
/// egui context they were uploaded to, so the cache goes back to `T::default()` when the UI moves
/// to another one (`forget_textures`). Used like the `RefCell` it wraps.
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
    /// The frame drawn now, for [`ShownPictures`].
    static FRAME: Cell<u64> = const { Cell::new(0) };
}

/// Starts a frame of the interface, for [`ShownPictures`].
pub fn begin_frame() {
    FRAME.with(|f| f.set(f.get().wrapping_add(1)));
}

/// Pictures by key. Past `MOST` of them, those that neither this frame nor the one before showed are dropped: a texture
/// that a frame has drawn must live until that frame is on the screen.
pub struct ShownPictures<K, V, const MOST: usize> {
    /// Each picture, with the last frame that showed it.
    pictures: HashMap<K, (u64, V)>,
    /// The last frame that looked for pictures to drop.
    swept: u64,
}

impl<K, V, const MOST: usize> Default for ShownPictures<K, V, MOST> {
    fn default() -> Self {
        Self { pictures: HashMap::new(), swept: 0 }
    }
}

impl<K: Eq + Hash, V, const MOST: usize> ShownPictures<K, V, MOST> {
    /// The picture of `key`, which this frame shows.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let now = FRAME.with(Cell::get);
        if let Some((shown, _)) = self.pictures.get_mut(key) {
            *shown = now;
        }
        self.sweep(now);
        self.pictures.get(key).map(|(_, picture)| picture)
    }

    /// Keeps the picture of `key`, which this frame shows.
    pub fn insert(&mut self, key: K, picture: V) {
        let now = FRAME.with(Cell::get);
        self.sweep(now);
        self.pictures.insert(key, (now, picture));
    }

    /// Drops the pictures no longer shown when there are too many, looked for once in frame `now`.
    fn sweep(&mut self, now: u64) {
        if self.pictures.len() > MOST && self.swept != now {
            self.swept = now;
            self.pictures.retain(|_, (shown, _)| now.wrapping_sub(*shown) <= 1);
        }
    }

    /// Keeps the pictures that `keep` accepts. Called before a frame draws.
    pub fn retain(&mut self, mut keep: impl FnMut(&V) -> bool) {
        self.pictures.retain(|_, (_, picture)| keep(picture));
    }

    /// How many pictures are kept.
    pub fn len(&self) -> usize {
        self.pictures.len()
    }

    /// Whether no picture is kept.
    pub fn is_empty(&self) -> bool {
        self.pictures.is_empty()
    }
}

thread_local! {
    /// The one renderer of the small renders below.
    pub static RENDERER: vectorcraft_render::KeptRenderer = vectorcraft_render::KeptRenderer::new();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Past the limit, a picture stays while this frame or the one before showed it, also when more than the limit are
    /// shown at once, and goes after that.
    #[test]
    fn a_full_cache_drops_only_pictures_no_longer_shown() {
        let mut c = ShownPictures::<i32, i32, 2>::default();
        begin_frame();
        for key in 0..5 {
            c.insert(key, key);
        }
        assert_eq!(c.len(), 5, "one frame shows them all");
        begin_frame();
        assert_eq!(c.get(&0), Some(&0));
        c.insert(5, 5);
        assert_eq!(c.len(), 6, "the frame before showed the others");
        begin_frame();
        assert_eq!(c.get(&5), Some(&5));
        assert_eq!(c.len(), 2, "a frame that makes no picture drops them too");
        assert_eq!(c.get(&0), Some(&0));
        c.retain(|picture| *picture == 5);
        assert_eq!((c.len(), c.get(&5)), (1, Some(&5)));
        c.insert(6, 6);
        c.insert(7, 7);
        begin_frame();
        begin_frame();
        assert_eq!(c.get(&8), None);
        assert!(c.is_empty(), "a miss drops pictures no longer shown");
    }
}
