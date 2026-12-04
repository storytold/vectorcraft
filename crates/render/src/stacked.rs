//! Colorized images stacked on one pixel grid, such as the 1-bit plates of an indexed separation
//! (one image per ink, each colorized by its ink, all the same size at the same place): which
//! images are drawn under which. [`crate::images::stacked`] draws each so that what is below
//! doesn't show between them where they share a pixel.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use crate::placed_document::LayerMode;
use crate::{Ink, RenderOptions, Renderer, kurbo};

/// An image of a stack: the images of its stack, bottom first, and where it is among them.
#[derive(Clone)]
pub(crate) struct Stack {
    pub members: Arc<[Arc<Node>]>,
    pub at: usize,
}

impl Stack {
    /// The images drawn over this one, bottom first.
    pub(crate) fn above(&self) -> &[Arc<Node>] {
        self.members.get(self.at + 1..).unwrap_or_default()
    }
}

/// The stacks of a document's layers, for the options that decide what is left out of a frame
/// ([`crate::node_checks::left_out`]) and how layers are drawn ([`LayerMode`]).
pub(crate) struct Stacks {
    /// The layers the answer was found for, held weakly: a weak reference keeps the allocation, so
    /// no other art gets one of these addresses while the answer is kept.
    layers: Vec<Weak<Node>>,
    /// The document's images ([`images_state`]): whether an image takes its colorize paint
    /// depends on its pixels. Checked once a frame: with the stamp of the frame that last checked them.
    images: (u64, u64),
    /// Templates and guides left out, the objects drawn hidden, and the layer mode.
    view: (bool, bool, HashSet<NodeId>, LayerMode),
    /// Each stacked image by its address.
    stacks: HashMap<usize, Stack>,
}

/// The pixel grid of an image: its size in pixels and the bits of its placement.
type Grid = (u32, u32, [u64; 6]);

/// An image that can be stacked: its grid, the clipping paths it is drawn through (outermost
/// first), and the image.
type Candidate = (Grid, Vec<Arc<Node>>, Arc<Node>);

/// An image and the clipping paths it is drawn through, outermost first.
type Clipped = (Vec<Arc<Node>>, Arc<Node>);

impl Renderer {
    /// The stack of colorized images image node `n` is drawn in, in frame `f`: the colorized
    /// images on its pixel grid whose layers and groups draw them straight onto the art below (no
    /// clipping, effects, opacity, blending or knockout, and in the frame's layer mode), each drawn
    /// whole, at full opacity, without effects and not overprinting, when there are two or more.
    /// Only while the page of `f`'s document is drawn ([`Self::stacked_page`]): not for one
    /// object drawn alone, a placed document, a copy of `n` (a moved or symbol copy is another
    /// node), in Outline mode or in isolation mode.
    pub(crate) fn stack_of(&mut self, f: &crate::Frame, n: &Node) -> Option<Stack> {
        if self.stacked_page != std::ptr::from_ref(f.doc) as usize
            || f.opts.outline
            || f.opts.isolated.is_some()
            || !matches!(n.kind, NodeKind::Image(_))
        {
            return None;
        }
        let doc = f.doc;
        let (templates, guides) = (f.opts.skip_templates || f.opts.hide_templates, f.opts.skip_templates || f.opts.hide_guides);
        let mode = self.layer_mode(f);
        // Inside a layer drawn in another mode (a template kept in Preview in an Outline view),
        // the layers around are drawn in the frame's mode, not as found here.
        if LayerMode::now().is_some_and(|m| m != mode) {
            return None;
        }
        let stamp = self.stamp;
        let same = |s: &Stacks| {
            s.view.0 == templates
                && s.view.1 == guides
                && s.view.2 == f.opts.hidden
                && s.view.3 == mode
                && s.layers.len() == doc.layers.len()
                && s.layers.iter().zip(&doc.layers).all(|(h, l)| std::ptr::eq(h.as_ptr(), Arc::as_ptr(l)))
        };
        let kept = match &mut self.stacks {
            Some(s) if same(s) && s.images.1 == stamp => true,
            Some(s) if same(s) && s.images.0 == images_state(doc) => {
                s.images.1 = stamp;
                true
            }
            _ => false,
        };
        if !kept {
            let stacks = find(doc, f.opts, mode);
            let view = (templates, guides, f.opts.hidden.clone(), mode);
            let images = (images_state(doc), stamp);
            self.stacks = Some(Stacks { layers: doc.layers.iter().map(Arc::downgrade).collect(), images, view, stacks });
        }
        self.stacks.as_ref()?.stacks.get(&(std::ptr::from_ref(n) as usize)).cloned()
    }
}

/// A hash of `doc`'s images: their keys, the bytes they hold and whether each is a proxy.
fn images_state(doc: &Document) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (key, b) in &doc.images {
        (key, Arc::as_ptr(&b.bytes), b.is_proxy()).hash(&mut h);
    }
    h.finish()
}

/// The stacked images of `doc`'s layers drawn with `opts` in layer mode `mode` (see
/// [`Renderer::stack_of`]), by address.
fn find(doc: &Document, opts: &RenderOptions, mode: LayerMode) -> HashMap<usize, Stack> {
    let mut images: Vec<Candidate> = Vec::new();
    for layer in &doc.layers {
        collect(doc, opts, mode, layer, &mut Vec::new(), &mut images);
    }
    let mut by_grid: HashMap<Grid, Vec<Clipped>> = HashMap::new();
    for (grid, clips, n) in images {
        by_grid.entry(grid).or_default().push((clips, n));
    }
    let mut stacks = HashMap::new();
    // Images on one grid stack when the same clipping paths clip them, compared by outline only
    // for grids with more than one image: clipping paths are found again whenever the layers change.
    let mut outlines: HashMap<usize, Option<u64>> = HashMap::new();
    for on_grid in by_grid.into_values().filter(|m| m.len() > 1) {
        let mut by_clips: Vec<(Option<u64>, Vec<Arc<Node>>)> = Vec::new();
        for (clips, n) in on_grid {
            let key = clips_key(&clips, &mut outlines);
            match by_clips.iter_mut().find(|(k, _)| *k == key) {
                Some((_, members)) => members.push(n),
                None => by_clips.push((key, vec![n])),
            }
        }
        for (_, members) in by_clips.into_iter().filter(|(k, m)| k.is_some() && m.len() > 1) {
            let members: Arc<[Arc<Node>]> = members.into();
            for (at, n) in members.iter().enumerate() {
                stacks.insert(Arc::as_ptr(n) as usize, Stack { members: members.clone(), at });
            }
        }
    }
    stacks
}

/// Add the stackable images in `n` to `out` in the order they are drawn, with their grids; `clips`
/// are the clipping paths around `n`, outermost first.
fn collect(doc: &Document, opts: &RenderOptions, mode: LayerMode, n: &Arc<Node>, clips: &mut Vec<Arc<Node>>, out: &mut Vec<Candidate>) {
    if crate::node_checks::left_out(opts, doc, n)
        || !n.has_default_transparency()
        || !n.appearance.items.is_empty()
        || !n.appearance.effects.is_empty()
        // A layer drawn in another mode than the frame's (Layer Options' Preview, a template).
        || mode.inside(n).is_some()
    {
        return;
    }
    match &n.kind {
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
            for c in children {
                collect(doc, opts, mode, c, clips, out);
            }
        }
        // Images clipped by the same paths cover the same part of their grid, so clipping each
        // clips the stack as a whole (a PDF clips each image of a separation to the page). A
        // clipping path that paints is drawn between them, so it ends the stack.
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
            let Some((clip, rest)) = children.split_first() else { return };
            let paint = clip.clip_paint();
            if paint.fill.is_some() || paint.stroke.is_some() {
                return;
            }
            clips.push(clip.clone());
            for c in rest {
                collect(doc, opts, mode, c, clips, out);
            }
            clips.pop();
        }
        NodeKind::Image(im)
            if !n.is_distorted_image()
                && !n.colorize_overprints()
                && !n.extras().pixelated
                && crate::renderer::image_tint(doc, n, Ink::Display).is_some() =>
        {
            out.push(((im.width, im.height, im.xf.as_coeffs().map(f64::to_bits)), clips.clone(), n.clone()));
        }
        _ => {}
    }
}

/// The key of clipping paths `clips` (outermost first): a hash of their outlines and fill rules,
/// each outline worked out once a search (`outlines`, by the clipping path's address). `None` when
/// one of them clips by no outline.
fn clips_key(clips: &[Arc<Node>], outlines: &mut HashMap<usize, Option<u64>>) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for clip in clips {
        let key = *outlines.entry(Arc::as_ptr(clip) as usize).or_insert_with(|| outline_key(clip));
        key?.hash(&mut h);
    }
    Some(h.finish())
}

/// A hash of the outline and fill rule clipping path `clip` clips by, `None` when it clips by
/// none.
fn outline_key(clip: &Node) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let (path, rule) = crate::effects::clip_outline(clip)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (rule == vectorcraft_geom::FillRule::EvenOdd).hash(&mut h);
    for &el in path.elements() {
        std::mem::discriminant(&el).hash(&mut h);
        let mut put = |p: kurbo::Point| (p.x.to_bits(), p.y.to_bits()).hash(&mut h);
        match el {
            kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => put(p),
            kurbo::PathEl::QuadTo(a, b) => {
                put(a);
                put(b);
            }
            kurbo::PathEl::CurveTo(a, b, c) => {
                put(a);
                put(b);
                put(c);
            }
            kurbo::PathEl::ClosePath => {}
        }
    }
    Some(h.finish())
}
