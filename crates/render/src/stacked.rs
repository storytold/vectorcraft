//! Colorized images stacked on one pixel grid, such as the 1-bit plates of an indexed separation
//! (one image per ink, each colorized by its ink, all the same size at the same place): which
//! images are drawn under which. [`crate::images::stacked`] draws each so that what is below
//! doesn't show between them where they share a pixel.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use vectorcraft_doc::{ColorMode, Document, Node, NodeId, NodeKind};

use crate::images::ImageKey;
use crate::placed_document::LayerMode;
use crate::{Ink, RenderOptions, Renderer, kurbo};

/// The most pixels a frame of a view that draws again reads making stacks' pixels
/// ([`crate::images::stacked`] reads each pixel of each image of a stack) and finding whether
/// stacked images are black and white, once it has read some ([`Renderer::set_stack_budget`]).
pub const STACK_WORK_BUDGET: u64 = 1 << 28;

/// An image of a stack: the images of its stack, bottom first, and where it is among them.
#[derive(Clone)]
pub(crate) struct Stack {
    pub members: Arc<[Arc<Node>]>,
    pub at: usize,
}

impl Stack {
    /// The address of the stack's images, the same for each of them.
    pub(crate) fn id(&self) -> usize {
        Arc::as_ptr(&self.members).cast::<()>() as usize
    }
}

/// What a stack's images draw with, worked out once for the document's images
/// ([`Renderer::stack_memo`]), so a frame looks up each image of the stack once, not once for
/// every image under it.
#[derive(Default)]
pub(crate) struct StackMemo {
    /// The generation of the table CMYK images' inks show through ([`crate::ink::display_lut`])
    /// when one of the images is CMYK: their pixels' keys change with it.
    lut: Option<u64>,
    /// The keys of the images' pixels, bottom first, when all of them are known.
    pub keys: Option<Arc<StackKeys>>,
    /// Whether every image has binary colorized coverage and, when opaque, binary source alpha
    /// ([`crate::images::bilevel`]).
    pub bilevel: Option<bool>,
    /// The stamp of the frame in which finding that was past the frame's budget, 0 for none.
    pub deferred: u64,
}

/// The keys of a stack's pixels, bottom first: each image's source pixels, coverage mode and size, and a
/// hash of the keys of the images above it (never 0, see [`crate::images::ImageKey::stack`]).
pub(crate) struct StackKeys {
    pub own: Vec<(ImageKey, (u16, u16))>,
    pub above: Vec<u64>,
}

impl StackKeys {
    /// Returns the cache key for a colorized member of a stack mip.
    pub(crate) fn mip_key(&self, at: usize, tint: crate::images::Tint, level: u8) -> Option<ImageKey> {
        let ((own, _), above) = (self.own.get(at)?, self.above.get(at)?);
        Some(ImageKey { tint: Some(tint), mip: level, stack: *above, ..own.clone() })
    }

    /// The keys of `own`, bottom first, with the hashes of the keys above each.
    pub(crate) fn new(own: Vec<(ImageKey, (u16, u16))>) -> Self {
        use std::hash::{Hash, Hasher};
        let mut above = vec![0; own.len()];
        let mut h = 0u64;
        for ((key, _), slot) in own.iter().zip(above.iter_mut()).rev() {
            *slot = h.max(1);
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (h, key).hash(&mut hasher);
            h = hasher.finish();
        }
        Self { own, above }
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
    /// Templates and guides left out, the objects drawn hidden, the layer mode, and the document's
    /// color mode, which decides the profile a CMYK image's inks show through.
    view: (bool, bool, HashSet<NodeId>, LayerMode, ColorMode),
    /// Each stacked image by its address.
    stacks: HashMap<usize, Stack>,
    /// What each stack draws with, by its address ([`Stack::id`]), dropped with the stacks when the
    /// document's images change.
    memo: HashMap<usize, StackMemo>,
    /// The frame (its stamp), document and options (their addresses) and layer mode the answer was
    /// last checked for: the other images of that frame use it without checking again.
    checked: Option<(u64, usize, usize, LayerMode)>,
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
        // Checked once a frame: the document and the options don't change while it is drawn.
        let here = (stamp, std::ptr::from_ref(doc) as usize, std::ptr::from_ref(f.opts) as usize, mode);
        #[cfg(test)]
        let validations = &self.stack_validations;
        let same = |s: &Stacks| {
            #[cfg(test)]
            validations.set(validations.get() + 1);
            s.view.0 == templates
                && s.view.1 == guides
                && s.view.2 == f.opts.hidden
                && s.view.3 == mode
                && s.view.4 == doc.color_mode
                && s.layers.len() == doc.layers.len()
                && s.layers.iter().zip(&doc.layers).all(|(h, l)| std::ptr::eq(h.as_ptr(), Arc::as_ptr(l)))
        };
        let kept = match &mut self.stacks {
            Some(s) if s.checked == Some(here) => true,
            Some(s) if same(s) && (s.images.1 == stamp || s.images.0 == images_state(doc)) => {
                s.images.1 = stamp;
                s.checked = Some(here);
                true
            }
            _ => false,
        };
        if !kept {
            let stacks = find(doc, f.opts, mode);
            let view = (templates, guides, f.opts.hidden.clone(), mode, doc.color_mode);
            let images = (images_state(doc), stamp);
            let layers = doc.layers.iter().map(Arc::downgrade).collect();
            self.stacks = Some(Stacks { layers, images, view, stacks, memo: HashMap::new(), checked: Some(here) });
        }
        self.stacks.as_ref()?.stacks.get(&(std::ptr::from_ref(n) as usize)).cloned()
    }

    /// What `stack` draws with, kept with the stacks of the document last drawn
    /// ([`Self::stack_of`]) and so for its images as they are: `None` for a stack not among them.
    /// Forgotten when CMYK images' inks show through another table.
    pub(crate) fn stack_memo(&mut self, stack: &Stack) -> Option<&mut StackMemo> {
        let s = self.stacks.as_mut()?;
        let member = stack.members.get(stack.at)?;
        if !s.stacks.get(&(Arc::as_ptr(member) as usize)).is_some_and(|k| Arc::ptr_eq(&k.members, &stack.members)) {
            return None;
        }
        let memo = s.memo.entry(stack.id()).or_default();
        if let Some(lut) = memo.lut
            && lut != crate::ink::display_lut().1
        {
            *memo = StackMemo::default();
        }
        Some(memo)
    }

    /// The keys of `stack`'s pixels ([`StackKeys`]), from its memo ([`Self::stack_memo`]) when
    /// they were found for the document's images as they are; `None` while one of the images is
    /// still to be decoded. Kept only when every image's pixels are the document's or the image's
    /// own: the pixels of a recolored image ([`Self::adjusted_image`]) are named by this renderer.
    pub(crate) fn stack_keys(&mut self, doc: &Document, stack: &Stack) -> Option<Arc<StackKeys>> {
        if let Some(keys) = self.stack_memo(stack).and_then(|m| m.keys.clone()) {
            return Some(keys);
        }
        let mut own = Vec::with_capacity(stack.members.len());
        let mut kept = true;
        for n in stack.members.iter() {
            let NodeKind::Image(im) = &n.kind else { return None };
            let shown = doc.shown_image(n, im);
            kept &= shown.pixels.is_some() || doc.images.contains_key(&shown.key);
            let (mut key, size) = self.stack_member_key(doc, n, &shown)?;
            // Occlusion depends on source alpha for an opaque member, darkness otherwise.
            key.tint = n.colorize_opaque().then_some(crate::images::Tint::OPAQUE);
            own.push((key, size));
        }
        let cmyk = own.iter().any(|(k, _)| k.luts.0 != 0);
        let keys = Arc::new(StackKeys::new(own));
        if kept && let Some(memo) = self.stack_memo(stack) {
            memo.lut = cmyk.then(|| crate::ink::display_lut().1);
            memo.keys = Some(keys.clone());
        }
        Some(keys)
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
        // Each stack's images in the order they are drawn; the stacks in any order, each its own.
        let mut by_clips: HashMap<Option<u64>, Vec<Arc<Node>>> = HashMap::new();
        for (clips, n) in on_grid {
            by_clips.entry(clips_key(&clips, &mut outlines)).or_default().push(n);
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
            let Some((clip, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
            let paint = clip.clip_paint();
            if paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some() {
                return;
            }
            clips.push(clip.clone());
            for c in rest {
                collect(doc, opts, mode, c, clips, out);
            }
            clips.pop();
        }
        NodeKind::Image(im)
            if !n.is_distorted_image() && !n.colorize_overprints() && crate::renderer::image_tint(doc, n, Ink::Display, None).is_some() =>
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
    (rule == craft_geom::FillRule::EvenOdd).hash(&mut h);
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
