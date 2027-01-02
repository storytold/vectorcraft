//! Renderers that outlive a call, and letting go of what they keep of closed documents.
//!
//! A [`Renderer`] keeps what it made of the objects it drew, with the objects, for its next frames. One that draws again
//! and again drops that by age. One that draws only now and then, such as a panel's thumbnail renderer, holds the art of
//! a closed document until then. [`release_kept_renderers`] empties those of the calling thread when a document closes.

use std::cell::{RefCell, RefMut};
use std::rc::{Rc, Weak};

use crate::Renderer;

// Not carried: a renderer belongs to the thread that made it.
thread_local! {
    /// The [`KeptRenderer`]s of this thread.
    static KEPT: RefCell<Vec<Weak<RefCell<Renderer>>>> = const { RefCell::new(Vec::new()) };
}

/// A renderer in a `thread_local!`, which [`release_kept_renderers`] reaches. Used like the `RefCell` it wraps.
pub struct KeptRenderer(Rc<RefCell<Renderer>>);

impl KeptRenderer {
    /// A new renderer, released with the others of this thread.
    pub fn new() -> Self {
        let renderer = Rc::new(RefCell::new(Renderer::new()));
        KEPT.with_borrow_mut(|kept| {
            kept.retain(|renderer| renderer.strong_count() > 0);
            kept.push(Rc::downgrade(&renderer));
        });
        Self(renderer)
    }

    /// The renderer, to draw with.
    pub fn borrow_mut(&self) -> RefMut<'_, Renderer> {
        self.0.borrow_mut()
    }
}

impl Default for KeptRenderer {
    fn default() -> Self {
        Self::new()
    }
}

/// [`Renderer::release`] for every [`KeptRenderer`] of this thread. Call it while none of them draws: one that does is
/// left as it is.
pub fn release_kept_renderers() {
    let kept: Vec<_> = KEPT.with_borrow(|kept| kept.iter().filter_map(Weak::upgrade).collect());
    for renderer in kept {
        if let Ok(mut renderer) = renderer.try_borrow_mut() {
            renderer.release();
        }
    }
}

impl Renderer {
    /// Drop everything kept from the documents drawn so far, with the objects and the drawing contexts, and this thread's
    /// pattern tiles. Pattern tiles stay while a tile is being drawn. The next frame makes what it needs again.
    /// The thread count and the statistics of the last frame stay.
    pub fn release(&mut self) {
        *self = Self { threads: self.threads, for_pictures: self.for_pictures, stats: self.stats, ..Self::new() };
        crate::pattern::release();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, Node, OpacityMask};

    use super::*;
    use crate::RenderOptions;

    /// A 200 × 200 pt document with `count` squares that cast a shadow, in one group.
    fn shadowed_squares(count: usize) -> Document {
        let mut d = Document::new(200.0, 200.0);
        add_squares(&mut d, count, 0.0);
        d
    }

    /// Adds a group of `count` such squares to `d`, `left` pt from the left edge.
    fn add_squares(d: &mut Document, count: usize, left: f64) {
        let squares = (0..count)
            .map(|i| {
                let (x, y) = (left + 10.0 + (i % 6) as f64 * 30.0, 10.0 + (i / 6) as f64 * 30.0);
                let square = shapes::rectangle(Rect::new(x, y, x + 15.0, y + 15.0));
                let mut n = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
                n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"blur": 2}), visible: true });
                Arc::new(n)
            })
            .collect();
        let group = Node::group(d.alloc_id(), squares);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
    }

    /// How many of `objects` something still holds.
    fn held(objects: &[std::sync::Weak<Node>]) -> usize {
        objects.iter().filter(|o| o.strong_count() > 0).count()
    }

    /// The layer of `doc`, its group and the squares in it.
    fn weak_objects(doc: &Document) -> Vec<std::sync::Weak<Node>> {
        let layer = &doc.layers[0];
        let group = &layer.children().unwrap()[0];
        group.children().unwrap().iter().chain([layer, group]).map(Arc::downgrade).collect()
    }

    /// The shadows of a group scrolled out of view stay when others are made, so scrolling back does not make them again.
    /// Those of documents no longer drawn go.
    #[test]
    fn shadows_stay_while_scrolled_away_and_go_with_their_objects() {
        let opts = RenderOptions::default();
        let away = Affine::translate((-5000.0, 0.0));
        let mut r = Renderer::new();
        let mut doc = shadowed_squares(12);
        let _ = r.render(&doc, 200, 200, Affine::IDENTITY, &opts);
        let first: Vec<_> = r.shadows.iter().map(|(k, e)| (*k, e.image.clone())).collect();
        assert_eq!(first.len(), 12);
        for _ in 0..8 {
            let _ = r.render(&doc, 200, 200, away, &opts);
        }
        // More shadows than are left unswept, far to the right.
        add_squares(&mut doc, 6, 5000.0);
        let _ = r.render(&doc, 200, 200, away, &opts);
        assert_eq!(r.shadows_kept, 18, "the sweep kept the shadows of every object on the page");
        for (key, image) in &first {
            assert!(r.shadows.get(key).is_some_and(|e| Arc::ptr_eq(&e.image, image)), "a shadow out of view stays");
        }
        // Another document in every frame, as edits make another version of an object.
        for _ in 0..60 {
            let _ = r.render(&shadowed_squares(1), 200, 200, Affine::IDENTITY, &opts);
        }
        assert!(first.iter().all(|(_, image)| Arc::strong_count(image) == 1), "no shadow of the first document stays");
        assert!(r.shadows.len() <= crate::fx::SHADOWS_UNSWEPT, "{} shadows stay", r.shadows.len());
    }

    /// Shadows of deleted objects go even when no new shadows are drawn.
    #[test]
    fn shadows_of_deleted_objects_age_out_without_new_shadows() {
        let mut doc = shadowed_squares(1);
        let mut r = Renderer::new();
        let opts = RenderOptions::default();
        let _ = r.render(&doc, 200, 200, Affine::IDENTITY, &opts);
        assert!(!r.shadows.is_empty());
        let group = doc.layers[0].children().unwrap()[0].id;
        doc.remove(group).unwrap();
        for _ in 0..65 {
            let _ = r.render(&doc, 200, 200, Affine::IDENTITY, &opts);
        }
        assert!(r.shadows.is_empty());
    }

    /// A shadow stays while its object is scrolled out of view.
    #[test]
    fn shadows_of_scrolled_out_objects_survive_a_periodic_sweep() {
        let doc = shadowed_squares(1);
        let mut r = Renderer::new();
        let opts = RenderOptions::default();
        let _ = r.render(&doc, 200, 200, Affine::IDENTITY, &opts);
        let (&key, entry) = r.shadows.iter().next().unwrap();
        let shadow = Arc::downgrade(&entry.image);
        let away = Affine::translate((-5000.0, 0.0));
        for _ in 0..65 {
            let _ = r.render(&doc, 200, 200, away, &opts);
        }
        assert_eq!(r.shadows_kept, 1, "the sweep kept the shadow");
        assert!(shadow.upgrade().is_some_and(|image| r.shadows.get(&key).is_some_and(|entry| Arc::ptr_eq(&entry.image, &image))));
    }

    /// An opacity mask's shadow stays while the group containing its object is scrolled out of view.
    #[test]
    fn shadows_of_scrolled_out_opacity_masks_survive_a_periodic_sweep() {
        let mut doc = Document::new(200.0, 200.0);
        let mut art = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"blur": 2}), visible: true });
        let mask_art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
        let masked = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(10.0, 10.0, 70.0, 70.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        )
        .with_mask(Some(Box::new(OpacityMask::new(mask_art, true))));
        let group = Node::group(doc.alloc_id(), vec![Arc::new(masked)]);
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

        let mut r = Renderer::new();
        let opts = RenderOptions::default();
        let _ = r.render(&doc, 200, 200, Affine::IDENTITY, &opts);
        let (&key, entry) = r.shadows.iter().next().expect("the mask art casts a shadow");
        let shadow = Arc::downgrade(&entry.image);
        let away = Affine::translate((-5000.0, 0.0));
        for _ in 0..65 {
            let _ = r.render(&doc, 200, 200, away, &opts);
        }
        assert_eq!(r.shadows_kept, 1, "the sweep kept the mask's shadow");
        assert!(shadow.upgrade().is_some_and(|image| r.shadows.get(&key).is_some_and(|entry| Arc::ptr_eq(&entry.image, &image))));
    }

    /// A released renderer holds no object of a dropped document, keeps its thread count and draws the same picture again.
    #[test]
    fn a_released_renderer_lets_go_of_a_dropped_document() {
        let doc = shadowed_squares(3);
        let objects = weak_objects(&doc);
        let mut r = Renderer::new();
        r.threads = 0;
        let first = r.render(&doc, 200, 200, Affine::IDENTITY, &RenderOptions::default());
        drop(doc);
        assert!(held(&objects) > 0, "the renderer keeps what it drew");
        r.release();
        assert_eq!((held(&objects), r.threads), (0, 0));
        let again = r.render(&shadowed_squares(3), 200, 200, Affine::IDENTITY, &RenderOptions::default());
        assert!(again.pixels == first.pixels, "the released renderer draws as before");
    }

    /// Every kept renderer of the thread is released, and one that is drawing is left alone.
    #[test]
    fn a_release_reaches_every_kept_renderer_of_the_thread() {
        let kept = [KeptRenderer::new(), KeptRenderer::new()];
        let [first, second] = [&kept[0], &kept[1]].map(|r| {
            let doc = shadowed_squares(2);
            let objects = weak_objects(&doc);
            let _ = r.borrow_mut().render_region(&doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
            objects
        });
        assert!(held(&first) > 0 && held(&second) > 0);
        let drawing = kept[0].borrow_mut();
        release_kept_renderers();
        assert!(held(&first) > 0, "the renderer in use keeps its objects");
        assert_eq!(held(&second), 0, "the other renderer releases its objects");
        drop(drawing);
        release_kept_renderers();
        assert_eq!(held(&first), 0);
    }
}
