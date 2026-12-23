//! Color Effects' Vector Halftone: the art sampled as the dots read it ([`sample`], which Object ›
//! Vector Halftone uses too), and the art of an object with the live effect ([`art`]), which the
//! renderer draws, and the exporters and Expand Appearance write, in its place.
//!
//! The art is kept by the object's content and what it reads from the document (its symbols,
//! patterns, fonts and colour settings, as the live cache finds them): drawing, measuring or
//! exporting an object that hasn't changed takes the dots made before instead of sampling it again.

use std::sync::{Arc, Mutex, PoisonError};

use craft_geom::Rect;
use vectorcraft_doc::{Document, LayerColor, Node, NodeId};
use vectorcraft_effects::addons::halftone::{Halftone, Samples, art_outline, dot_nodes, split};

use crate::effects::stroke::{note_lobe_fallback, trim_key, with_lobe_fallback};
use crate::live::Found;
use crate::pattern::{nesting_grays, note_nesting_gray, serves_depth, tile_depth};
use crate::{RenderOptions, Renderer, region_pixels};

/// How many halftone arts are kept, the most recently used first.
const KEPT: usize = 8;

/// A halftone art kept: the object it was made for, what that read from the document, whether its
/// 3D effects were sampled at Low quality ([`RenderOptions::three_d_draft`]), and the art (`None`:
/// the object draws as it is), with the trimming key and whether sampling reported a stroke lobe fallback.
/// Art sampled around the gray of a pattern nested too deep also has the number of pattern tiles it
/// was sampled inside ([`crate::pattern::serves_depth`]).
type Kept = (Node, Found, bool, Option<Node>, u64, bool, Option<u32>);

static CACHE: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    /// How many times this thread sampled art for the live effect.
    pub(crate) static SAMPLED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `nodes` from `doc` drawn over `region` at `scale` pixels per point, as the dots read them: on
/// white as RGBA for a mono screen, as CMYK ink amounts for CMYK screens (`mono` false). `None`
/// when the pixels couldn't be made.
pub fn sample(doc: &Document, nodes: Vec<Node>, region: Rect, scale: f64, mono: bool, invert: bool) -> Option<Samples> {
    sample_drafted(doc, nodes, region, scale, mono, invert, false)
}

/// [`sample`], with the 3D effects' rendered images made at Low quality when `draft` is set.
fn sample_drafted(doc: &Document, nodes: Vec<Node>, region: Rect, scale: f64, mono: bool, invert: bool, draft: bool) -> Option<Samples> {
    let mut tmp = doc.clone();
    let mut layer = Node::layer(NodeId(u64::MAX), "halftone", LayerColor::Preset(0));
    if let Some(ch) = layer.children_mut() {
        *ch = nodes.into_iter().map(Arc::new).collect();
    }
    tmp.layers = vec![Arc::new(layer)];
    let mut r = Renderer::new();
    let (w, h) = region_pixels(region, scale);
    let px = if mono {
        let white = RenderOptions { background: Some([255, 255, 255, 255]), skip_templates: true, three_d_draft: draft, ..Default::default() };
        r.render_region_with(&tmp, region, scale, &white).pixels
    } else {
        r.render_region_inks(&tmp, region, scale, &RenderOptions { skip_templates: true, three_d_draft: draft, ..Default::default() })
    };
    Samples::new(px, (w as usize, h as usize), region, scale, mono, invert)
}

/// The art of `n`, an object with a visible Vector Halftone effect, in `doc`
/// ([`vectorcraft_effects::addons::halftone::halftone_art`]): `n`'s dots as the effect's last
/// visible settings make them from `n` drawn without the effect, over its painted bounds, in a
/// group that takes `n`'s place. `None` without the effect, or when the art has no area or would
/// take too many cells: `n` then draws as it is.
pub fn art(doc: &Document, n: &Node) -> Option<Node> {
    drafted_art(doc, n, false)
}

/// [`art`], with the 3D effects of `n` sampled at Low quality when `draft` is set, as the canvas
/// draws them while a 3D and Materials panel control is dragged.
pub(crate) fn drafted_art(doc: &Document, n: &Node, draft: bool) -> Option<Node> {
    let ht = Halftone::of(n)?;
    // Strict evaluation must see any outline failure in the source. Its dots may omit partial
    // outlines the canvas draws, so they cannot replace the shared result.
    if vectorcraft_effects::requires_complete_outlines() {
        return make(doc, n, &ht, draft);
    }
    let found = Renderer::new().live_found(&doc.symbol_boxes(), &Arc::new(n.clone()));
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let trim = trim_key();
    let depth = tile_depth();
    if let Some(at) = cache.iter().position(|(node, was, drafted, _, key, _, nested_at)| {
        was.0 == found.0 && *drafted == draft && *key == trim && serves_depth(*nested_at, depth) && node == n
    }) {
        let kept = cache.remove(at);
        let art = kept.3.clone();
        if kept.5 {
            note_lobe_fallback();
        }
        note_nesting_gray(kept.6.is_some());
        cache.insert(0, kept);
        return art;
    }
    // Sampling draws other objects that may have the effect: not under the lock.
    drop(cache);
    let stills = crate::pattern::stills_in_draft();
    let grays = nesting_grays();
    let (art, fallback) = with_lobe_fallback(|| make(doc, n, &ht, draft));
    // Dots sampled around a pattern tile kept at stored quality, or grey, are not what later
    // drafts sample: they are not kept.
    if crate::pattern::stills_in_draft() != stills {
        return art;
    }
    let nested_at = (nesting_grays() != grays).then_some(depth);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    cache.insert(0, (n.clone(), found, draft, art.clone(), trim, fallback, nested_at));
    cache.truncate(KEPT);
    art
}

/// [`drafted_art`] made: `n` sampled and its dots built.
fn make(doc: &Document, n: &Node, ht: &Halftone, draft: bool) -> Option<Node> {
    #[cfg(test)]
    SAMPLED.with(|c| c.set(c.get() + 1));
    let (object, mut group) = split(n);
    let bounds = crate::drawn_bounds(doc, &object)?;
    let (region, scale) = ht.plan(bounds)?;
    let outline = if ht.clip { art_outline(std::slice::from_ref(&object)) } else { None };
    let samples = sample_drafted(doc, vec![object], region, scale, ht.mono, ht.invert, draft)?;
    let (layers, _) = ht.layers(&samples, bounds, outline.as_ref());
    if let Some(ch) = group.children_mut() {
        *ch = dot_nodes(layers, ht.mono, &mut || n.id);
    }
    Some(group)
}

#[cfg(test)]
mod tests;
