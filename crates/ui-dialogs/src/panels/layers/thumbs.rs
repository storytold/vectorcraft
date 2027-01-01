use craft::layers::ui::thumbs::{LayerThumb, LayerThumbKind}; // PLAN: assumed path of craft-layers' thumbnail key
use craft::ui::primitives::textures::{LoadFailure, LoadedPicture, Revision, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft_geom::PathData;
use vectorcraft_doc::{ColorMode, NodeKind, TextKind};
use vectorcraft_render::effects::stroke::{trim_key, with_trim_inner_lobes};

use super::model::RowId; // PLAN: assumed document-panels-w7's `RowId::{Node(NodeId), Guide(usize), Spine(NodeId)}`
use super::{Arc, Document, Node, NodeId};

/// Node `id` of `doc`, as the `Arc` its parent holds.
pub fn node_arc(doc: &Document, id: NodeId) -> Option<Arc<Node>> {
    let path = doc.index_path(id)?;
    let (first, rest) = path.split_first()?;
    let mut cur = doc.layers.get(*first)?;
    for &i in rest {
        cur = cur.children()?.get(i)?;
    }
    Some(cur.clone())
}

/// A node of the Links panel's rows: the document and the node, nested ones included.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NodeThumb {
    /// The document's uid.
    pub uid: u64,
    /// The node the row shows.
    pub node: NodeId,
}

/// The name of the store of document `uid`'s [`layer_thumbnails`].
pub fn layer_store(uid: u64) -> (&'static str, u64) {
    ("vc-layer-thumbs", uid)
}

/// The thumbnails of one document's Layers panel, one store for each document: node ids repeat across
/// documents, and a key shared by two would show one document's picture for the other's row.
pub fn layer_thumbnails(ctx: &egui::Context, uid: u64) -> Thumbnails<LayerThumb<RowId>> {
    Thumbnails::in_context(ctx, layer_store(uid), ThumbnailOptions::new())
}

/// The name of the store of the [`link_thumbnails`].
pub const LINK_THUMBS: &str = "vc-link-thumbs";

/// The shared thumbnail store for the Links panel, the Repeater panel's sources, and Font Studio's Add Art dialog.
pub fn link_thumbnails(ctx: &egui::Context) -> Thumbnails<NodeThumb> {
    Thumbnails::in_context(ctx, LINK_THUMBS, ThumbnailOptions::new())
}

/// Remove document `uid`'s [`layer_thumbnails`] and their store, when it closes.
pub fn forget(ctx: &egui::Context, uid: u64) {
    Thumbnails::<LayerThumb<RowId>>::remove(ctx, layer_store(uid));
}

/// Keeps thumbnails of the open documents in `uids` for the Links panel, the Repeater panel's sources, and Font Studio's
/// Add Art dialog.
pub fn retain_open(ctx: &egui::Context, uids: &[u64]) {
    link_thumbnails(ctx).retain(ctx, |key| uids.contains(&key.uid));
}

/// The version of `node`'s picture in `doc`: the node's version
/// ([`crate::panels::node_version`]), the paper it is drawn on, and whether `doc` is a
/// CMYK document, whose nodes are drawn through ink planes, plus what the node draws by name
/// ([`Drawing`]), what pictures show besides the document ([`crate::panels::picture_key`]), stroke
/// trimming, and Document Setup › Don't Fill Open Paths.
fn node_revision(doc: &Document, node: &Arc<Node>, request: &ThumbRequest, paper: Option<[u8; 4]>, drawing: &Drawing) -> Revision {
    let drawn = (doc.color_mode == ColorMode::Cmyk, doc.setup.dont_fill_open_paths);
    let by_name = (drawing.definitions, crate::panels::picture_key());
    Revision::of(&(crate::panels::node_version(node), request.side, paper, drawn, by_name, drawing.trim))
}

/// What the thumbnails of one document's rows are drawn with, found once for a source.
struct Drawing {
    /// The version of the document's symbols, patterns, brushes, images and swatches, which rows draw by name.
    definitions: u64,
    /// The stroke trimming cache key, whose low bit is the render setting.
    trim: u64,
}

impl Drawing {
    fn of(doc: &Arc<Document>) -> Self {
        Self { definitions: crate::panels::definitions(doc), trim: trim_key() }
    }

    /// Whether strokes are trimmed at inner joins.
    fn trims(&self) -> bool {
        self.trim & 1 != 0
    }
}

/// White paper, which the Layers panel's thumbnails show art on, as the Symbols panel's do.
const PAPER: [u8; 4] = [255, 255, 255, 255];

/// What document `st`'s Layers panel thumbnails show art on: white paper, or nothing (`None`, so the
/// panel's checkerboard shows through) while the canvas shows the transparency grid.
pub fn layer_paper(st: &vectorcraft_engine::DocState, default: bool) -> Option<[u8; 4]> {
    (!crate::canvas::shows_transparency_grid(st, default)).then_some(PAPER)
}

/// Where the Layers panel's thumbnails come from: the rows of document `doc`.
pub struct LayerThumbs<'a> {
    ctx: egui::Context,
    frame: u64,
    budget_id: egui::Id,
    doc: &'a Arc<Document>,
    paper: Option<[u8; 4]>,
    drawing: Drawing,
}

/// Limit work started here, even when egui runs more than one pass in a frame. A render already
/// running may go over the limit; subsequent renders use the thumbnail store's existing queue.
const SYNC_THUMB_MS: f64 = 8.0;
const SYNC_THUMB_COUNT: usize = 16;

#[derive(Clone, Copy, Default)]
struct FrameBudget {
    frame: u64,
    spent_ms: f64,
    rendered: usize,
}

// PLAN: the sheet's `tree` field is left out: `RowId` already says which rows have no picture (guides and spines).
impl<'a> LayerThumbs<'a> {
    /// The source of the rows of `doc`, drawn on `paper` ([`layer_paper`]) or over transparency.
    pub fn new(ctx: &egui::Context, doc: &'a Arc<Document>, paper: Option<[u8; 4]>) -> Self {
        let frame = ctx.cumulative_frame_nr();
        let budget_id = egui::Id::unique(("vc-layer-thumb-budget", ctx.viewport_id()));
        Self { ctx: ctx.clone(), frame, budget_id, doc, paper, drawing: Drawing::of(doc) }
    }

    /// The node of the row `key` names, when it has a picture of its own to show.
    fn node(&self, key: &LayerThumb<RowId>) -> Option<Arc<Node>> {
        if key.kind != LayerThumbKind::Pixels {
            return None;
        }
        match &key.layer {
            RowId::Node(id) => node_arc(self.doc, *id),
            _ => None,
        }
    }

    fn with_budget<T>(&self, f: impl FnOnce(&mut FrameBudget) -> T) -> T {
        self.ctx.data_mut(|data| {
            let budget = data.get_temp_mut_or_default::<FrameBudget>(self.budget_id);
            if budget.frame != self.frame {
                *budget = FrameBudget { frame: self.frame, ..FrameBudget::default() };
            }
            f(budget)
        })
    }

    fn render_with_clock(&self, key: &LayerThumb<RowId>, request: &ThumbRequest, now_ms: impl Fn() -> f64) -> ThumbRender {
        let Some(node) = self.node(key) else { return ThumbRender::Blank };
        // The web host runs its queue inline, so use its existing per-pass limit there.
        if cfg!(target_arch = "wasm32") {
            let light = light_row(&node, None, self.doc);
            return render(node, self.doc.clone(), request, light, self.paper, self.drawing.trims());
        }
        let in_budget = self.with_budget(|budget| budget.spent_ms < SYNC_THUMB_MS && budget.rendered < SYNC_THUMB_COUNT);
        let light = in_budget && light_row(&node, None, self.doc);
        let start = light.then(&now_ms);
        let thumbnail = render(node, self.doc.clone(), request, light, self.paper, self.drawing.trims());
        if let Some(start) = start {
            let duration = (now_ms() - start).max(0.0);
            self.with_budget(|budget| {
                budget.spent_ms += duration;
                budget.rendered += 1;
            });
        }
        thumbnail
    }
}

impl ThumbSource<LayerThumb<RowId>> for LayerThumbs<'_> {
    fn revision(&self, key: &LayerThumb<RowId>, request: &ThumbRequest) -> Revision {
        self.node(key).map_or_else(Revision::default, |n| node_revision(self.doc, &n, request, self.paper, &self.drawing))
    }

    fn render(&self, key: &LayerThumb<RowId>, request: &ThumbRequest) -> ThumbRender {
        self.render_with_clock(key, request, craft::platform::clock::monotonic_ms)
    }
}

/// Where the Links panel's thumbnails come from: the nodes of document `doc`, found by `lookup`
/// (nested nodes are not in the document's own tree).
pub struct NodeThumbs<'a, F: Fn(NodeId) -> Option<Arc<Node>>> {
    doc: &'a Arc<Document>,
    lookup: F,
    drawing: Drawing,
}

impl<'a, F: Fn(NodeId) -> Option<Arc<Node>>> NodeThumbs<'a, F> {
    /// The source of the rows of `doc`.
    pub fn new(doc: &'a Arc<Document>, lookup: F) -> Self {
        Self { doc, lookup, drawing: Drawing::of(doc) }
    }
}

impl<F: Fn(NodeId) -> Option<Arc<Node>>> ThumbSource<NodeThumb> for NodeThumbs<'_, F> {
    fn revision(&self, key: &NodeThumb, request: &ThumbRequest) -> Revision {
        (self.lookup)(key.node).map_or_else(Revision::default, |n| node_revision(self.doc, &n, request, None, &self.drawing))
    }

    fn render(&self, key: &NodeThumb, request: &ThumbRequest) -> ThumbRender {
        match (self.lookup)(key.node) {
            Some(n) => {
                let light = light_row(&n, None, self.doc);
                render(n, self.doc.clone(), request, light, None, self.drawing.trims())
            }
            None => ThumbRender::Blank,
        }
    }
}

/// The thumbnail of `node` (of `doc`) for `request`: made here and now when `light`, else as a job
/// for a lane that stops when cancelled, over solid color `paper` when given. A node that draws
/// nothing is `Blank`. Both use the source's stroke trimming setting. Deferred jobs also retain
/// the requesting frame's color settings and pure black.
pub(crate) fn render(node: Arc<Node>, doc: Arc<Document>, request: &ThumbRequest, light: bool, paper: Option<[u8; 4]>, trim: bool) -> ThumbRender {
    let (side, opts) = (request.side, thumb_options());
    if light {
        thread_local! {
            static RENDERER: vectorcraft_render::KeptRenderer = vectorcraft_render::KeptRenderer::new();
        }
        return match with_trim_inner_lobes(trim, || RENDERER.with(|r| render_thumb(&mut r.borrow_mut(), &doc, &node, side, paper, &opts))) {
            Some(img) => ThumbRender::Ready(crate::canvas::color_image_owned(img)),
            None => ThumbRender::Blank,
        };
    }
    let cms = vectorcraft_color::cms::active();
    ThumbRender::Later(Box::new(move |cancel| {
        let cancelled = || LoadFailure::Message("cancelled".to_owned());
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let img = with_trim_inner_lobes(trim, || {
            vectorcraft_color::cms::with_active(cms, || render_thumb(&mut vectorcraft_render::Renderer::new(), &doc, &node, side, paper, &opts))
        });
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        Ok(img.map_or(LoadedPicture::Blank, |img| LoadedPicture::Image(crate::canvas::color_image_owned(img))))
    }))
}

/// A node with more objects than this inside has its first thumbnail made on a lane.
const LIGHT_THUMB_NODES: usize = 200;

/// A node whose paths have more anchors than this in all has its first thumbnail made on a lane.
/// Type's glyphs, mesh points and image pixels count against it too, each as the anchors
/// that take about as long to render: [`GLYPH_ANCHORS`], [`MESH_POINT_ANCHORS`] and
/// [`IMAGE_PIXELS_PER_ANCHOR`].
const LIGHT_THUMB_ANCHORS: usize = 2_000;

/// Anchors one glyph of type counts as.
const GLYPH_ANCHORS: usize = 4;

/// Anchors one point of a gradient mesh counts as.
const MESH_POINT_ANCHORS: usize = 1;

/// Pixels of an image that count as one anchor.
const IMAGE_PIXELS_PER_ANCHOR: usize = 100;

/// The most symbols and placed documents counted inside one another: a node holding them deeper
/// (a symbol whose art holds an instance of itself, for one) has its first thumbnail made on a
/// lane.
const MAX_THUMB_NESTING: usize = 8;

/// The most steps counting a node takes: each object, subpath, text run and symbol looked at is
/// one step, and so is every 64 bytes of a symbol or placed file name looked up. A node that
/// needs more has its thumbnail made on a lane.
const THUMB_COUNT_STEPS: usize = 20_000;

/// How row thumbnails asked for now render: images far smaller than they are sample their mip levels, and pure CMYK
/// black is as the canvas shows it.
pub fn thumb_options() -> vectorcraft_render::RenderOptions {
    vectorcraft_render::RenderOptions { image_mips: true, ..vectorcraft_render::RenderOptions::for_preview() }
}

/// Has `n` at most `nodes` objects inside it, and at most `anchors` anchors in its paths and the
/// paths inside it, the frames of area type and the paths of type on a path included (counting
/// stops at either limit)? With `masks`, the art of the opacity masks that are not disabled, and
/// the objects and anchors inside it, count as well. With `doc` (the document `n` is in), type's
/// glyphs, mesh points and image pixels count as anchors too ([`LIGHT_THUMB_ANCHORS`]), and a
/// symbol instance and a placed document count the objects and anchors of the art they show: the
/// symbol's art in `doc`, and the placed file's art when it has been read (a placed document whose
/// file has not been read, or art nested deeper than [`MAX_THUMB_NESTING`], is not small). A node
/// that takes more than [`THUMB_COUNT_STEPS`] steps to count is not small.
fn small_node(n: &Node, nodes: usize, anchors: usize, masks: bool, doc: Option<&Document>) -> bool {
    weigh(n, nodes, anchors, masks, doc).0
}

/// [`small_node`], and the steps counting took.
fn weigh(n: &Node, nodes: usize, anchors: usize, masks: bool, doc: Option<&Document>) -> (bool, usize) {
    /// What may still be counted.
    struct Left {
        nodes: usize,
        anchors: usize,
        steps: usize,
        masks: bool,
    }
    impl Left {
        /// Count `anchors` more: false past the limit.
        fn take(&mut self, anchors: usize) -> bool {
            match self.anchors.checked_sub(anchors) {
                Some(left) => {
                    self.anchors = left;
                    true
                }
                None => false,
            }
        }
        /// Take `steps` more: false past the limit.
        fn step(&mut self, steps: usize) -> bool {
            match self.steps.checked_sub(steps) {
                Some(left) => {
                    self.steps = left;
                    true
                }
                None => false,
            }
        }
        /// Look up `name`: false past the step limit.
        fn look_up(&mut self, name: &str) -> bool {
            self.step(1 + name.len() / 64)
        }
        /// Count one more object: false past the limit.
        fn object(&mut self) -> bool {
            match self.nodes.checked_sub(1) {
                Some(left) => {
                    self.nodes = left;
                    true
                }
                None => false,
            }
        }
        /// Count the anchors of `p`, a step for each subpath.
        fn path(&mut self, p: &PathData) -> bool {
            p.subpaths.iter().all(|s| self.step(1) && self.take(s.anchors.len()))
        }
    }
    /// Count `art`, drawn in place of an object (`doc` its document), one level deeper.
    fn inside(art: &Node, doc: &Document, left: &mut Left, depth: usize) -> bool {
        depth < MAX_THUMB_NESTING && left.object() && count(art, Some(doc), left, depth + 1)
    }
    /// Count symbol `name` of `doc` (one that doesn't exist draws nothing).
    fn symbol(name: &str, doc: &Document, left: &mut Left, depth: usize) -> bool {
        for s in &doc.symbols {
            if !left.look_up(name) {
                return false;
            }
            if s.name == name {
                return inside(&s.art, doc, left, depth);
            }
        }
        true
    }
    /// Count what `n` draws besides its children.
    fn own(n: &Node, doc: Option<&Document>, left: &mut Left, depth: usize) -> bool {
        let path = match &n.kind {
            NodeKind::Text(t) => match &t.kind {
                TextKind::Area { frame: p } | TextKind::OnPath { path: p, .. } => Some(p),
                TextKind::Point => None,
            },
            _ => n.path_data(),
        };
        if !path.is_none_or(|p| left.path(p)) {
            return false;
        }
        let Some(doc) = doc else { return true };
        match &n.kind {
            // Glyphs are counted only up to one past what the anchors left allow.
            NodeKind::Text(t) => t.runs.iter().all(|r| {
                let glyphs = r.text.chars().take(left.anchors / GLYPH_ANCHORS + 1).count();
                left.step(1)
                    && left.take(glyphs.saturating_mul(GLYPH_ANCHORS))
                    && r.inline.as_ref().is_none_or(|a| symbol(&a.symbol, doc, left, depth))
            }),
            NodeKind::SymbolInstance { symbol: name, .. } => symbol(name, doc, left, depth),
            NodeKind::Mesh(m) => left.take(m.points.len().saturating_mul(MESH_POINT_ANCHORS)),
            NodeKind::Image(im) => left.take((im.width as usize).saturating_mul(im.height as usize) / IMAGE_PIXELS_PER_ANCHOR),
            NodeKind::PlacedDocument(p) => {
                left.look_up(&p.key) && vectorcraft_doc::placed_document::check_kept(p, |art, doc| inside(art, doc, left, depth))
            }
            _ => true,
        }
    }
    fn count(n: &Node, doc: Option<&Document>, left: &mut Left, depth: usize) -> bool {
        if !(left.step(1) && own(n, doc, left, depth)) {
            return false;
        }
        let mask = n.extras().mask.as_deref().filter(|m| left.masks && !m.disabled).map(|m| &m.art);
        // A layer's ruler guides draw nothing in its thumbnail and use no budget.
        n.children().into_iter().flatten().filter(|c| !c.is_ruler_guide()).chain(mask).all(|c| left.object() && count(c, doc, left, depth))
    }
    let mut left = Left { nodes, anchors, steps: THUMB_COUNT_STEPS, masks };
    let small = count(n, doc, &mut left, 0);
    (small, THUMB_COUNT_STEPS - left.steps)
}

/// Is row `n` (an object of `doc`) light enough to make its thumbnail on the UI thread? `quick`:
/// whether its last thumbnail was quick to render, if it has one.
fn light_row(n: &Node, quick: Option<bool>, doc: &Document) -> bool {
    match quick {
        Some(quick) => quick && small_node(n, THUMB_COUNT_STEPS, LIGHT_THUMB_ANCHORS, true, Some(doc)),
        None => small_node(n, LIGHT_THUMB_NODES, LIGHT_THUMB_ANCHORS, true, Some(doc)),
    }
}

/// The thumbnail of `n` (`px` pixels square, over solid color `paper` when given) as `r` renders
/// it with `opts` ([`thumb_options`]), on the UI thread or a lane.
fn render_thumb(
    r: &mut vectorcraft_render::Renderer,
    doc: &Document,
    n: &Node,
    px: u32,
    paper: Option<[u8; 4]>,
    opts: &vectorcraft_render::RenderOptions,
) -> Option<vectorcraft_render::Rendered<Vec<u32>>> {
    r.render_node_thumbnail_words_with(doc, n, px, paper, opts)
}

#[cfg(test)]
mod tests;
