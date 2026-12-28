//! The clipping paths of objects that baking leaves as they are because what their effects make does not
//! fit in a limit.
//!
//! A writer draws such an object without its live effects, but it evaluates those of a clipping path to
//! find the region that the path clips to. That would make the copies that did not fit, outside the
//! limit and once for each clip group. So those clipping paths clip without the effects that make copies.

use std::cell::Cell;
use std::collections::HashMap;
use std::slice::from_ref;
use std::sync::Arc;

use vectorcraft_doc::{Document, Effect, Node};

use super::makes_copies;
use crate::reshape::geometry_makes_copies;

thread_local! {
    /// Whether a limit has left art with live effects in it since [`noting_left`] started.
    static LEFT: Cell<bool> = const { Cell::new(false) };
}

/// Notes that a limit left art with live effects in it.
pub(super) fn note_left() {
    LEFT.set(true);
}

/// What `bake` gives, and whether a limit left art with live effects in it ([`note_left`]).
pub(super) fn noting_left<T>(bake: impl FnOnce() -> T) -> (T, bool) {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            LEFT.set(self.0);
        }
    }

    let _restore = Restore(LEFT.replace(false));
    let out = bake();
    (out, LEFT.get())
}

/// Takes the effects that make copies out of the clipping paths in baked document `d`. After a bake that
/// `places` symbols, for a writer that draws the instances left in `d` from their symbols, also out of
/// those in opacity masks, symbols and pattern tiles. Any other bake leaves those to the one after it.
pub(super) fn drop_clip_copies(d: &mut Document, places: bool) {
    let mut clips = Clips { masks: places, seen: HashMap::new() };
    for layer in &mut d.layers {
        clips.settle(layer);
    }
    if !places {
        return;
    }
    // Type that shows a symbol inline keeps its layout.
    let before = d.symbols.iter().any(|s| clips.settled(&s.art, false).is_some()).then(|| d.clone());
    for symbol in &mut d.symbols {
        clips.settle(&mut symbol.art);
    }
    if let Some(before) = before {
        d.keep_inline_sizes_of(&before);
    }
    for tile in d.patterns.iter_mut().flat_map(|p| &mut p.art) {
        clips.settle(tile);
    }
}

/// Removes copying effects from the clipping paths of one piece of art.
pub(super) fn drop_art_clip_copies(n: &Node) -> Option<Node> {
    Clips { masks: false, seen: HashMap::new() }.make(n, false)
}

/// The objects looked into so far, each by its address and whether it is part of a clipping path, with
/// what takes its place. Objects that share art, such as an opacity mask, share its replacement. The
/// objects are held so that no other takes their address.
struct Clips {
    /// Whether to look into opacity masks.
    masks: bool,
    seen: HashMap<(*const Node, bool), Settled>,
}

/// An object looked into, and what takes its place when it changes.
struct Settled {
    _held: Arc<Node>,
    by: Option<Arc<Node>>,
}

impl Clips {
    fn settle(&mut self, n: &mut Arc<Node>) {
        if let Some(settled) = self.settled(n, false) {
            *n = settled;
        }
    }

    /// `n` without the effects that make copies in its clipping paths, or in all of it when it is part of
    /// one (`clipping`). `None` when it has none.
    fn settled(&mut self, n: &Arc<Node>, clipping: bool) -> Option<Arc<Node>> {
        // Most objects hold no others and are not in a clipping path, so they are not noted.
        if !clipping && n.children().is_none_or(Vec::is_empty) && (!self.masks || n.extras().mask.is_none()) {
            return None;
        }
        let key = (Arc::as_ptr(n), clipping);
        if let Some(settled) = self.seen.get(&key) {
            return settled.by.clone();
        }
        let by = self.make(n, clipping).map(Arc::new);
        self.seen.insert(key, Settled { _held: n.clone(), by: by.clone() });
        by
    }

    fn make(&mut self, n: &Node, clipping: bool) -> Option<Node> {
        let mut out = None;
        if clipping && makes_copies(n) {
            let plain = |effects: &mut Vec<Effect>| effects.retain(|e| !geometry_makes_copies(from_ref(e)));
            let appearance = &mut out.get_or_insert_with(|| n.clone()).appearance;
            plain(&mut appearance.effects);
            appearance.items.iter_mut().for_each(|item| plain(item.effects_mut()));
        }
        let clip = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            if let Some(c) = self.settled(c, clipping || Some(i) == clip)
                && let Some(member) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|members| members.get_mut(i))
            {
                *member = c;
            }
        }
        if self.masks
            && let Some(mask) = &n.extras().mask
            && let Some(art) = self.settled(&mask.art, false)
            && let Some(mask) = &mut out.get_or_insert_with(|| n.clone()).extras_mut().mask
        {
            mask.art = art;
        }
        out
    }
}
