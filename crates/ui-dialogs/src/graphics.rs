//! What the dialogs and panels of this crate use of the app's `graphics`.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use craft::ui::runtime::{RecordShift, Shift, journal};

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

/// The most drawing owners to keep noted. Past this limit, the next sweep drops every kept drawing with its ID so the
/// IDs of views that never show again do not pile up.
const MOST_DRAWING_OWNERS: usize = 1024;

/// The IDs of components in a context that paint pictures of documents.
#[derive(Clone, Default)]
struct Drawings(HashSet<egui::Id>);

/// Where a context keeps its [`Drawings`].
fn drawings_slot() -> egui::Id {
    egui::Id::unique("document-picture-drawings")
}

/// Notes that the component `shown` paints pictures of a document from a framework store, for [`forget_drawings`]. The
/// body that shows the component calls this each time it runs.
pub fn note_drawing(ctx: &egui::Context, shown: egui::Id) {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Drawings>(drawings_slot()).0.insert(shown);
    });
}

/// Runs [`forget_drawings`] when more than [`MOST_DRAWING_OWNERS`] owners are noted and does nothing otherwise.
/// Call between frames.
pub fn bound_drawings(ctx: &egui::Context) {
    let noted = ctx.data_mut(|data| data.get_temp_mut_or_default::<Drawings>(drawings_slot()).0.len());
    if noted > MOST_DRAWING_OWNERS {
        forget_drawings(ctx);
    }
}

/// Drops the kept drawings of the components noted with [`note_drawing`], so that each is drawn again when it next
/// shows. The kept drawing of a component that is hidden, or that showed another document, holds the pictures it
/// painted also after their store dropped them.
pub fn forget_drawings(ctx: &egui::Context) {
    let drawings = ctx.data_mut(|data| data.remove_temp::<Drawings>(drawings_slot())).unwrap_or_default();
    for shown in drawings.0 {
        craft::ui::runtime::invalidate_owner(ctx, shown);
    }
}

/// Pictures by key. Past `MOST` of them, those that neither this frame nor the one before showed are dropped: a texture
/// that a frame has drawn must live until that frame is on the screen.
///
/// A view shown again from its recording (a `MemoView`) does not ask for its pictures. The recording holds each picture
/// its run showed, so a texture it names lives as long as it does, also after the limit drops the picture here, and each
/// replay counts as showing them. The framework keeps the recording of a view that is gone, so a picture that
/// [`ShownPictures::retain`] drops leaves the recordings too.
pub struct ShownPictures<K, V, const MOST: usize> {
    pictures: HashMap<K, (V, Arc<Shown<V>>)>,
    /// The pictures the limit dropped or another replaced that a recording may still hold.
    left: Vec<Weak<Shown<V>>>,
    /// The last frame that looked for pictures to drop.
    swept: u64,
}

/// What the recordings that show a picture share: the picture, until it is dropped from them, and the last frame that
/// showed it.
struct Shown<V> {
    picture: Mutex<Option<V>>,
    frame: AtomicU64,
}

impl<V> Shown<V> {
    fn mark(&self) {
        self.frame.store(FRAME.with(Cell::get), Ordering::Relaxed);
    }
}

/// A picture as the recording of the view that shows it holds it.
struct Recorded<V>(Arc<Shown<V>>);

impl<V: Send + Sync + 'static> Recorded<V> {
    /// Marks `shown` as shown in this frame, and in each later one that shows the view being recorded again.
    fn show(ctx: &egui::Context, shown: &Arc<Shown<V>>) {
        shown.mark();
        journal(ctx, || Self(Arc::clone(shown)), |_, recorded| recorded.0.mark());
    }
}

impl<V> PartialEq for Recorded<V> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<V> fmt::Debug for Recorded<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Recorded({:p})", Arc::as_ptr(&self.0))
    }
}

/// A picture has no place of its own: it stays as it is where the view moves.
impl<V> Shift for Recorded<V> {
    fn shifted(&self, _: &RecordShift) -> Self {
        Self(Arc::clone(&self.0))
    }

    fn snapped(&self, _: &Self, _: f32) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<K, V, const MOST: usize> Default for ShownPictures<K, V, MOST> {
    fn default() -> Self {
        Self { pictures: HashMap::new(), left: Vec::new(), swept: 0 }
    }
}

impl<K: Eq + Hash, V: Clone + Send + Sync + 'static, const MOST: usize> ShownPictures<K, V, MOST> {
    /// The picture of `key`, which this frame shows, when `current` accepts it. The caller replaces one it refuses.
    pub fn get(&mut self, ctx: &egui::Context, key: &K, current: impl FnOnce(&V) -> bool) -> Option<&V> {
        if let Some((_, shown)) = self.pictures.get(key).filter(|(picture, _)| current(picture)) {
            Recorded::show(ctx, shown);
            self.sweep();
            return self.pictures.get(key).map(|(picture, _)| picture);
        }
        self.sweep();
        None
    }

    /// Keeps the picture of `key`, which this frame shows.
    pub fn insert(&mut self, ctx: &egui::Context, key: K, picture: V) {
        self.sweep();
        let shown = Arc::new(Shown { picture: Mutex::new(Some(picture.clone())), frame: AtomicU64::default() });
        Recorded::show(ctx, &shown);
        if let Some((_, replaced)) = self.pictures.insert(key, (picture, shown)) {
            self.left.retain(|shown| shown.strong_count() > 0);
            self.left.push(Arc::downgrade(&replaced));
        }
    }

    /// Drops the pictures no longer shown when there are too many, looked for once in a frame.
    fn sweep(&mut self) {
        let now = FRAME.with(Cell::get);
        if self.pictures.len() > MOST && self.swept != now {
            self.swept = now;
            let left = &mut self.left;
            self.pictures.retain(|_, (_, shown)| {
                let kept = now.wrapping_sub(shown.frame.load(Ordering::Relaxed)) <= 1;
                if !kept {
                    left.push(Arc::downgrade(shown));
                }
                kept
            });
            left.retain(|shown| shown.strong_count() > 0);
        }
    }

    /// Keeps the pictures that `keep` accepts, and drops the others from the recordings too, also those that only a
    /// recording still holds: no view may show one again. Called before a frame draws.
    pub fn retain(&mut self, mut keep: impl FnMut(&V) -> bool) {
        self.pictures.retain(|_, (picture, shown)| {
            let kept = keep(picture);
            if !kept {
                shown.picture.lock().unwrap_or_else(PoisonError::into_inner).take();
            }
            kept
        });
        self.left.retain(|shown| {
            let Some(shown) = shown.upgrade() else { return false };
            let mut picture = shown.picture.lock().unwrap_or_else(PoisonError::into_inner);
            let kept = picture.as_ref().is_some_and(&mut keep);
            if !kept {
                picture.take();
            }
            kept
        });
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
    static RENDERER: vectorcraft_render::KeptRenderer = vectorcraft_render::KeptRenderer::new();
}

/// `region` of `doc` rendered on white, its longest side `px` pixels, with pure CMYK black as the canvas shows it
/// (artboard thumbnails).
pub fn region_image(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, px: u32) -> egui::ColorImage {
    fitted_region(doc, region, px, &vectorcraft_render::RenderOptions::for_region_preview(true))
}

/// The picture of `region` of `doc` as a sheet prints it, its longest side `px` pixels, with character overprints
/// darkened when drawing a separated plate or a simulated composite. Pure CMYK black has the color of its ink, also
/// when the canvas shows it as RGB black.
pub fn region_image_overprints(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, px: u32, overprints: bool) -> egui::ColorImage {
    let opts = vectorcraft_render::RenderOptions {
        background: Some([255, 255, 255, 255]),
        skip_templates: true,
        overprint_preview: overprints,
        ..Default::default()
    };
    fitted_region(doc, region, px, &opts)
}

/// `region` of `doc` with `opts`, its longest side `px` pixels, without the shapes of template sublayers.
fn fitted_region(doc: &vectorcraft_doc::Document, region: craft_geom::Rect, px: u32, opts: &vectorcraft_render::RenderOptions) -> egui::ColorImage {
    let scale = f64::from(px) / region.width().max(region.height()).max(1.0);
    render_region(&doc.without_template_sublayers(), region, scale, opts)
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

    /// The sweep keeps owners at the limit, counts duplicate IDs once, and drops all owners above the limit.
    #[test]
    fn drawing_owner_sweep_drops_all_only_above_the_limit() {
        let ctx = egui::Context::default();
        let owners: HashSet<_> = (0..MOST_DRAWING_OWNERS).map(egui::Id::unique).collect();
        for &owner in &owners {
            note_drawing(&ctx, owner);
        }
        note_drawing(&ctx, egui::Id::unique(0_usize));

        bound_drawings(&ctx);
        let drawings = ctx.data(|data| data.get_temp::<Drawings>(drawings_slot())).unwrap();
        assert_eq!(drawings.0, owners);

        note_drawing(&ctx, egui::Id::unique(MOST_DRAWING_OWNERS));
        bound_drawings(&ctx);
        assert!(ctx.data(|data| data.get_temp::<Drawings>(drawings_slot())).is_none());
    }

    /// Past the limit, a picture stays while this frame or the one before showed it, also when more than the limit are
    /// shown at once, and goes after that.
    #[test]
    fn a_full_cache_drops_only_pictures_no_longer_shown() {
        let ctx = egui::Context::default();
        let any = |_: &i32| true;
        let mut c = ShownPictures::<i32, i32, 2>::default();
        begin_frame();
        for key in 0..5 {
            c.insert(&ctx, key, key);
        }
        assert_eq!(c.len(), 5, "one frame shows them all");
        begin_frame();
        assert_eq!(c.get(&ctx, &0, any), Some(&0));
        c.insert(&ctx, 5, 5);
        assert_eq!(c.len(), 6, "the frame before showed the others");
        begin_frame();
        assert_eq!(c.get(&ctx, &5, any), Some(&5));
        assert_eq!(c.len(), 2, "a frame that makes no picture drops them too");
        assert_eq!(c.get(&ctx, &0, any), Some(&0));
        c.retain(|picture| *picture == 5);
        assert_eq!((c.len(), c.get(&ctx, &5, any)), (1, Some(&5)));
        c.insert(&ctx, 6, 6);
        c.insert(&ctx, 7, 7);
        begin_frame();
        begin_frame();
        assert_eq!(c.get(&ctx, &8, any), None);
        assert!(c.is_empty(), "a miss drops pictures no longer shown");
    }

    /// A picture that only a recording holds, because another replaced it or the limit dropped it, goes when it is not
    /// kept.
    #[test]
    fn a_picture_only_a_recording_holds_is_dropped() {
        let ctx = egui::Context::default();
        let mut c = ShownPictures::<i32, Arc<i32>, 1>::default();
        begin_frame();
        let mut held = Vec::new();
        let mut show = |c: &mut ShownPictures<i32, Arc<i32>, 1>, key: i32, picture: i32| {
            let picture = Arc::new(picture);
            let weak = Arc::downgrade(&picture);
            c.insert(&ctx, key, picture);
            held.push(Recorded(Arc::clone(&c.pictures[&key].1)));
            weak
        };
        let replaced = show(&mut c, 1, 10);
        let limited = show(&mut c, 1, 11);
        show(&mut c, 2, 20);
        begin_frame();
        begin_frame();
        assert!(c.get(&ctx, &3, |_| true).is_none());
        assert!(c.is_empty());
        assert_eq!([&replaced, &limited].map(Weak::strong_count), [1, 1], "the recordings hold them");
        c.retain(|picture| **picture == 11);
        assert_eq!([&replaced, &limited].map(Weak::strong_count), [0, 1]);
        c.retain(|_| false);
        assert_eq!(limited.strong_count(), 0);
        assert_eq!(held.len(), 3);
    }

    /// A picture the caller refuses is not given and does not count as shown.
    #[test]
    fn a_refused_picture_is_not_shown() {
        let ctx = egui::Context::default();
        let mut c = ShownPictures::<i32, i32, 0>::default();
        begin_frame();
        c.insert(&ctx, 1, 10);
        assert_eq!(c.get(&ctx, &1, |picture| *picture == 11), None);
        begin_frame();
        begin_frame();
        assert_eq!(c.get(&ctx, &1, |picture| *picture == 11), None);
        assert!(c.is_empty(), "no later frame showed it");
    }
}
