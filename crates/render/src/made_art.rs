//! The room that the art of a frame takes while it is drawn. Live objects and effects can make far
//! more art than the document holds: a blend of blends whose keys have effects with copies.
//!
//! A context holds what is drawn into it until it is rendered. Between two objects outside every
//! open layer, [`Renderer::render_queued`] renders what it holds once that passes [`QUEUE_LIMIT`].
//! The copies of an image that an effect places are rendered in parts the same way
//! ([`Renderer::between_copies`]). A layer that is open around more art than that is drawn again into
//! a context of its own ([`Renderer::layer_content`]). The caches let go of the parts of art made for
//! one drawing once those are drawn ([`Renderer::forget_made`]), and [`RenderOptions::made_art`]
//! limits the work.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathEl, Point, Rect, Shape};
use vectorcraft_doc::Node;
use vectorcraft_doc::live::max_generated;
use vello_cpu::peniko::{self, BlendMode, Compose, Mix};
use vello_cpu::{ImageSource, PaintType, Pixmap, RasterizerSettings, RenderContext, RenderMode};

use crate::effects::render_allowance;
use crate::group::{ClipPath, Content, Region, draw_pixmap};
use crate::{Frame, Renderer, fx};

/// How much a picture of a document (the preview in a file, a thumbnail) draws of the art that live
/// objects and effects make, for [`crate::RenderOptions::made_art`].
pub const PICTURE_ART: u64 = 1 << 24;

/// The most tiles ([`Queued`]) that a context holds before it is rendered.
pub(crate) const QUEUE_LIMIT: u64 = 1 << 21;

/// The tiles that a context may hold for each object of the limit on generated objects
/// ([`max_generated`]). The app's limit allows more than [`QUEUE_LIMIT`].
const OBJECT_TILES: u64 = 32;

/// [`QUEUE_LIMIT`], or less when the limit on generated objects is lowered.
pub(crate) fn queue_limit() -> u64 {
    queue_within(max_generated())
}

/// [`QUEUE_LIMIT`], or less when `objects` objects take less.
fn queue_within(objects: usize) -> u64 {
    QUEUE_LIMIT.min((objects as u64).saturating_mul(OBJECT_TILES))
}

/// What a context holds since it was last rendered.
#[derive(Default)]
pub(crate) struct Queued {
    /// About how many squares of [`TILE`] pixels it holds: those that the edges drawn into it cross
    /// ([`tiles_crossed`]), and those that the pixmaps it paints with cover, but for the largest one.
    /// The pixels of one pixmap painted many times then never fill the context, however large it is.
    /// Its edges count each time.
    tiles: u64,
    /// The addresses of the pixmaps counted. The context holds each until it is rendered, and
    /// holds one that it paints with again only once.
    pixmaps: HashSet<usize>,
    /// The squares that the largest of `pixmaps` covers.
    largest: u64,
}

impl Queued {
    fn add(&mut self, tiles: u64) {
        self.tiles = self.tiles.saturating_add(tiles);
    }

    /// Count the squares that `pm` covers, unless it was counted before.
    fn add_pixmap(&mut self, pm: &Arc<Pixmap>) {
        if self.pixmaps.insert(Arc::as_ptr(pm) as usize) {
            let tiles = tiles_covered(pm.width(), pm.height());
            self.add(tiles.min(self.largest));
            self.largest = self.largest.max(tiles);
        }
    }
}

/// How many squares of [`TILE`] pixels `w` by `h` pixels cover.
fn tiles_covered(w: u16, h: u16) -> u64 {
    u64::from(w) * u64::from(h) / (TILE * TILE) as u64
}

/// How many times [`QUEUE_LIMIT`] a context holds that composites in floating point.
const PRECISE_QUEUES: u64 = 4;

/// The most pixels that layers drawn again in each other keep alive ([`Renderer::layer_content`]):
/// 512 MB. The outermost one can take more.
pub(crate) const APART_PIXELS: u64 = 1 << 27;

/// How the art in the current context can be rendered in parts.
#[derive(Clone, Copy, Default)]
pub(crate) struct Held {
    /// The part of [`Renderer::nested`] that is not a layer open in the context.
    outside: u32,
    /// The settings the context is rendered with, `None` for the frame's.
    settings: Option<RasterizerSettings>,
    /// The tiles in [`Renderer::queued`] past which the open layer is drawn again
    /// ([`Renderer::layer_content`]), `None` when no open layer can be.
    layer_limit: Option<u64>,
    /// Whether that layer passed it.
    layer_full: bool,
    /// Whether the context holds the picture of a layer drawn again.
    pictures: bool,
    /// Whether a filter layer is open in the current context.
    pub(crate) filter_layer: bool,
}

/// What each object of made art counts as besides its paths, in path elements.
const OBJECT_COST: u64 = 16;

/// The most entries that [`Renderer::forget_made`] leaves in the caches of an object's geometry.
const MADE_KEPT: usize = 4096;

/// The side of the squares that a context holds a path's edges in, in pixels.
const TILE: f64 = 4.0;

thread_local! {
    static LEFT_OUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many objects frames drawn on this thread have left out past [`crate::RenderOptions::made_art`]
/// so far. A caller compares the count before and after it draws.
pub fn made_art_left_out() -> u64 {
    LEFT_OUT.get()
}

/// What a frame has counted of the art that live objects and effects make.
///
/// Each object of such art counts once in a frame, whichever way its pixels get there:
///
/// - A draw that the frame repeats starts from the counts before the first one, and leaves the higher
///   ones ([`Renderer::drawing_again`], [`Renderer::raise_made_art`]).
/// - A draw that is thrown away gives back what it counted ([`Renderer::set_made_art`]).
/// - Kept pixels count what drawing them counted. They are used only where the frame has room for the
///   same art ([`Renderer::note_made_admitted`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MadeArt {
    /// How much was drawn ([`Renderer::made_drawn`]).
    pub(crate) drawn: u64,
    /// How many objects were left out ([`made_art_left_out`]).
    pub(crate) left_out: u64,
}

impl MadeArt {
    /// `f` of each count and that of `other`.
    pub(crate) fn zip(self, other: Self, f: impl Fn(u64, u64) -> u64) -> Self {
        Self { drawn: f(self.drawn, other.drawn), left_out: f(self.left_out, other.left_out) }
    }

    /// The higher of each count.
    pub(crate) fn max(self, other: Self) -> Self {
        self.zip(other, u64::max)
    }
}

/// About how many squares of [`TILE`] pixels the edges of `path` cross, drawn through `view` in a
/// context of `w` by `h` pixels.
fn tiles_crossed(path: impl Iterator<Item = PathEl>, view: Affine, (w, h): (u16, u16)) -> u64 {
    let (w, h) = (f64::from(w), f64::from(h));
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    let mut tiles = 0.0;
    for el in path {
        let mut edge = |to: Point| {
            tiles += (to.x - at.x).abs().min(w) / TILE + (to.y - at.y).abs().min(h) / TILE;
            at = to;
        };
        // A curve is no longer than the line through its control points.
        match el {
            PathEl::MoveTo(p) => (start, at) = (view * p, view * p),
            PathEl::LineTo(p) => edge(view * p),
            PathEl::QuadTo(a, p) => [a, p].map(|p| view * p).into_iter().for_each(edge),
            PathEl::CurveTo(a, b, p) => [a, b, p].map(|p| view * p).into_iter().for_each(edge),
            PathEl::ClosePath => edge(start),
        }
        // A context holds at least one square for each element.
        tiles += 1.0;
    }
    tiles as u64
}

impl Renderer {
    /// What the frame has counted so far.
    pub(crate) fn made_art(&self) -> MadeArt {
        MadeArt { drawn: self.made_drawn, left_out: made_art_left_out().wrapping_sub(self.left_out_before) }
    }

    /// Go back to the counts `made`.
    pub(crate) fn set_made_art(&mut self, made: MadeArt) {
        self.made_drawn = made.drawn;
        LEFT_OUT.set(self.left_out_before.wrapping_add(made.left_out));
    }

    /// Raise the counts to those in `made`, of another draw of the same art.
    pub(crate) fn raise_made_art(&mut self, made: MadeArt) {
        let most = self.made_art().max(made);
        self.set_made_art(most);
    }

    /// Count the art in pixels kept from an earlier draw of the same object, which left the counts at
    /// `kept`. It is counted already, except in a draw that starts from the counts before it.
    pub(crate) fn count_kept_made(&mut self, kept: MadeArt) {
        self.note_made_admitted(kept.drawn);
        self.raise_made_art(kept);
    }

    /// Start a frame, which has counted nothing.
    pub(crate) fn start_made_art(&mut self) {
        self.left_out_before = made_art_left_out();
        self.count_made_art_again();
    }

    /// Start counting for an empty context that the frame's art is drawn into. The passes of a frame
    /// drawn in ink planes each count all of the art, so that they leave out the same objects. Gives the
    /// counts of the passes before, for [`Self::raise_made_art`] after this one.
    pub(crate) fn count_made_art_again(&mut self) -> MadeArt {
        let earlier = self.made_art();
        self.set_made_art(MadeArt::default());
        (self.queued, self.held, self.apart_pixels) = (Queued::default(), Held::default(), 0);
        earlier
    }

    /// Run `draw`, which draws again the art drawn since [`Self::made_art`] was `start`: another
    /// pass of a knockout group, another band of an image or its other inks. The art counts once, so
    /// every pass leaves out the same objects.
    pub(crate) fn drawing_again<T>(&mut self, start: MadeArt, draw: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.made_art();
        self.set_made_art(start);
        let out = draw(self);
        self.raise_made_art(before);
        out
    }

    /// A repeated draw shares both made-art and nested-placement admissions.
    /// Earlier siblings keep their visits; each repeated draw retains the visits
    /// of the others so a later sibling cannot take their allowance.
    pub(crate) fn drawing_again_from<T>(
        &mut self,
        start: MadeArt,
        placements: &crate::placed_document::Expansions,
        draw: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let first = self.placed_expanded.snapshot();
        self.placed_expanded.replay_from(placements);
        let result = self.drawing_again(start, draw);
        self.placed_expanded.finish_repeat(&first);
        result
    }

    /// Count `path`, painted once with the paint of `ctx` by the object being drawn into it. `made`: an
    /// effect made it.
    pub(crate) fn count_painted(&mut self, ctx: &RenderContext, view: Affine, path: &BezPath, made: bool) {
        self.queued.add(tiles_crossed(path.iter(), view, (ctx.width(), ctx.height())));
        self.count_pixmap(ctx);
        if made || self.in_made_art {
            self.made_drawn = self.made_drawn.saturating_add(path.elements().len() as u64);
        }
    }

    /// Count the pixmap that `ctx` paints with, if it paints with one that it does not hold yet.
    fn count_pixmap(&mut self, ctx: &RenderContext) {
        if let PaintType::Image(image) = ctx.paint()
            && let ImageSource::Pixmap(pm) = &image.image
        {
            self.queued.add_pixmap(pm);
        }
    }

    /// Count the image that is the paint of `ctx`, painted over `area`, which `place` puts in `ctx`.
    /// Images take no part in the limit on made art.
    pub(crate) fn count_image(&mut self, ctx: &RenderContext, place: Affine, area: &impl Shape) {
        self.queued.add(tiles_crossed(area.path_elements(0.1), place, (ctx.width(), ctx.height())));
        self.count_pixmap(ctx);
    }

    /// Draw the picture `pm` of a group or an effect with its top-left corner at pixel `at`
    /// ([`draw_pixmap`]), and count it.
    pub(crate) fn draw_picture(&mut self, ctx: &mut RenderContext, pm: Arc<Pixmap>, at: (f64, f64)) {
        let rect = Rect::new(0.0, 0.0, f64::from(pm.width()), f64::from(pm.height()));
        draw_pixmap(ctx, pm, at);
        self.count_image(ctx, Affine::translate(at), &rect);
    }

    /// Count `shapes` small shapes that the object being drawn paints.
    pub(crate) fn count_drawn(&mut self, shapes: u64) {
        self.queued.add(shapes);
        if self.in_made_art {
            self.made_drawn = self.made_drawn.saturating_add(shapes);
        }
    }

    /// The settings that the current context is rendered with.
    pub(crate) fn context_raster(&self) -> RasterizerSettings {
        self.held.settings.unwrap_or(self.raster)
    }

    /// The most that the current context holds. With floating-point compositing the picture between
    /// two objects is rounded to 8 bits, so such a context holds more.
    fn most_held(&self) -> u64 {
        match self.context_raster().render_mode {
            RenderMode::OptimizeSpeed => self.queue_limit,
            RenderMode::OptimizeQuality => self.queue_limit.saturating_mul(PRECISE_QUEUES),
        }
    }

    /// Render what `ctx` holds when that is more than [`Self::most_held`]: before an object, outside
    /// every open layer. The pixels are the same with 8-bit compositing. With floating-point
    /// compositing they can differ by the rounding of the picture, so only a context with art that live
    /// objects and effects make is rendered in parts.
    pub(crate) fn render_queued(&mut self, ctx: &mut RenderContext) {
        self.render_held(ctx, self.in_made_art);
    }

    /// Render what `ctx` holds as [`Self::render_queued`] does, between two of the copies that an effect
    /// places of the image it makes of an object. Whether the copies left are drawn: not when the open
    /// layer holds as much as it may ([`Self::layer_is_full`]).
    pub(crate) fn between_copies(&mut self, ctx: &mut RenderContext) -> bool {
        if self.fills_layer(true) {
            return false;
        }
        self.render_held(ctx, true);
        true
    }

    /// [`Self::render_queued`] where `made` tells whether a live object or an effect makes the art.
    fn render_held(&mut self, ctx: &mut RenderContext, made: bool) {
        if self.queued.tiles <= self.most_held() || self.nested > self.held.outside {
            return;
        }
        let exact = self.context_raster().render_mode == RenderMode::OptimizeSpeed;
        if !exact && !made && !self.held.pictures {
            return;
        }
        #[cfg(test)]
        QUEUES_RENDERED.set(QUEUES_RENDERED.get() + 1);
        let (w, h) = (ctx.width(), ctx.height());
        self.flatten(ctx, Region { x: 0, y: 0, w, h });
        self.held.pictures = false;
    }

    /// Whether the open layer that [`Self::layer_content`] draws holds as much art as it may. The rest
    /// of its art is then left out, as the layer is drawn again.
    pub(crate) fn layer_is_full(&mut self) -> bool {
        self.fills_layer(self.in_made_art)
    }

    /// [`Self::layer_is_full`] where `made` tells whether a live object or an effect makes the art.
    fn fills_layer(&mut self, made: bool) -> bool {
        let full = made && self.nested > self.held.outside && self.held.layer_limit.is_some_and(|limit| self.queued.tiles > limit);
        self.held.layer_full |= full;
        self.held.layer_full
    }

    /// Draw with `draw` the content of the layer just opened in `ctx`, which [`Self::nested`] counts.
    /// The context can't be rendered while the layer is open. When live objects and effects make more
    /// than the context may hold, what the layer holds is erased, and the content is drawn again into
    /// a context of its own that is rendered in parts. The layer then gets that picture. The layer
    /// holds its art when image work is limited or a filter reads outside the context
    /// ([`Self::in_filter_layer`]).
    pub(crate) fn layer_content(&mut self, ctx: &mut RenderContext, f: &Frame, draw: &mut Content) {
        if self.held.layer_limit.is_some() || render_allowance::is_active() {
            // An enclosing layer can redraw this one. With an allowance, a discarded draw could
            // cache an image and change what the next draw charges.
            return draw(self, ctx, f);
        }
        // The pixels of a context of its own and of the picture it is rendered over.
        let pixels = 2 * u64::from(ctx.width()) * u64::from(ctx.height());
        if self.apart_pixels > 0 && self.apart_pixels.saturating_add(pixels) > self.apart_limit {
            // Too many layers around this one are drawn again: this one holds all of its art.
            return draw(self, ctx, f);
        }
        let (made, work) = (self.made_art(), self.draw_work());
        let (contours, warnings) = (self.stats.contours(), crate::paint::DrawMark::now());
        self.held.layer_limit = Some(self.queued.tiles.saturating_add(self.most_held()));
        draw(self, ctx, f);
        self.held.layer_limit = None;
        if !std::mem::take(&mut self.held.layer_full) {
            return;
        }
        #[cfg(test)]
        LAYERS_REDRAWN.set(LAYERS_REDRAWN.get() + 1);
        self.set_draw_work(&work);
        self.stats.restore_contours(contours);
        warnings.restore();
        // The clip paths cut each object of the content, so they must not cut its picture again.
        for _ in &self.clip_paths {
            ctx.pop_clip_path();
        }
        let (w, h) = (ctx.width(), ctx.height());
        ctx.set_transform(Affine::IDENTITY);
        ctx.push_layer(None, Some(BlendMode::new(Mix::Normal, Compose::DestOut)), None, None, None);
        ctx.set_paint(peniko::Color::BLACK);
        ctx.fill_rect(&Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
        ctx.pop_layer();
        // Each multithreaded context has threads of its own, so only the outermost layer drawn again
        // gets one.
        let threaded = f.mt && self.held.settings.is_none();
        let mut own = if threaded { f.threaded_context(w, h, self.frame_threads(w, h)) } else { f.offscreen_context(w, h) };
        let (settings, clips) = (self.context_raster(), self.clip_paths.clone());
        self.apart_pixels = self.apart_pixels.saturating_add(pixels);
        let picture = self.drawing_again(made, |r| r.render_own(&mut own, settings, clips, |r, own| draw(r, own, f)));
        drop(own);
        self.apart_pixels = self.apart_pixels.saturating_sub(pixels);
        draw_pixmap(ctx, Arc::new(picture), (0.0, 0.0));
        self.push_clip_paths(ctx);
        self.held.pictures = true;
        self.queued.add(tiles_covered(w, h));
    }

    /// Count the open filter layer while running `draw`. The filter also reads art outside the
    /// context, so the layer keeps its art unless an enclosing layer is drawn again.
    pub(crate) fn in_filter_layer<T>(&mut self, draw: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.held.layer_limit;
        let outer_filter = std::mem::replace(&mut self.held.filter_layer, true);
        self.held.layer_limit = outer.or(Some(u64::MAX));
        self.nested += 1;
        let out = draw(self);
        self.nested -= 1;
        self.held.layer_limit = outer;
        self.held.filter_layer = outer_filter;
        out
    }

    /// What `draw` draws into the empty context `ctx`, which is rendered with `settings`, in parts when
    /// it holds much. Groups in it can't copy their backdrop, as in [`Self::inside_layer`].
    pub(crate) fn render_apart(
        &mut self,
        ctx: &mut RenderContext,
        settings: RasterizerSettings,
        draw: impl FnOnce(&mut Self, &mut RenderContext),
    ) -> Pixmap {
        self.render_own(ctx, settings, vec![], draw)
    }

    /// [`Self::render_apart`] with `clips` cutting each object drawn.
    fn render_own(
        &mut self,
        ctx: &mut RenderContext,
        settings: RasterizerSettings,
        clips: Vec<ClipPath>,
        draw: impl FnOnce(&mut Self, &mut RenderContext),
    ) -> Pixmap {
        let held = Held { outside: self.nested + 1, settings: Some(settings), ..Held::default() };
        let outer = (
            std::mem::replace(&mut self.held, held),
            std::mem::replace(&mut self.clip_paths, clips),
            self.picture.take(),
            std::mem::take(&mut self.queued),
        );
        self.push_clip_paths(ctx);
        self.inside_layer(|r| draw(r, ctx));
        let picture = self.finish(ctx, settings);
        (self.held, self.clip_paths, self.picture, self.queued) = outer;
        picture
    }

    /// Whether the frame leaves `a` out, as it has drawn [`crate::RenderOptions::made_art`] of the
    /// art that live objects and effects make and `a` is or makes more of it.
    pub(crate) fn past_made_art(&mut self, f: &Frame, a: &Node) -> bool {
        if self.leaves_out_made(f, a) {
            self.count_left_out();
            return true;
        }
        if self.below_made_limit(f) {
            self.note_made_admitted(self.made_drawn.saturating_add(1));
        }
        if self.in_made_art {
            self.made_drawn = self.made_drawn.saturating_add(OBJECT_COST);
        }
        false
    }

    /// Whether the frame can draw more of the art that live objects and effects make.
    fn below_made_limit(&self, f: &Frame) -> bool {
        f.opts.made_art.is_none_or(|limit| self.made_drawn < limit)
    }

    /// [`Self::past_made_art`] without counting `a`. The pieces of a mesh-warped image that are drawn
    /// together are admitted together, before the area under them is erased
    /// ([`Self::draw_warp_pieces`]).
    pub(crate) fn leaves_out_made(&self, f: &Frame, a: &Node) -> bool {
        !self.below_made_limit(f)
            && !(self.in_warp_run && a.extras().warp_piece)
            && (self.in_made_art || fx::has_drawn_fx(a) || vectorcraft_doc::live::is_drawn_live(a))
    }

    /// Count an object left out past the limit.
    pub(crate) fn count_left_out(&mut self) {
        self.made_art_omitted = true;
        LEFT_OUT.set(LEFT_OUT.get().wrapping_add(1));
    }

    /// Run `draw`, which draws art that a live object or an effect made.
    pub(crate) fn drawing_made_art<T>(&mut self, draw: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.in_made_art, true);
        let out = draw(self);
        self.in_made_art = outer;
        out
    }

    /// Let go of what the caches keep for `art`, made for this drawing only and drawn, once they hold
    /// more than [`MADE_KEPT`] entries. An entry keeps its object, so the caches would otherwise hold
    /// all the art that the frame makes.
    pub(crate) fn forget_made(&mut self, art: &Arc<Node>) {
        if self.made_strokes > MADE_KEPT {
            // The outlines of art made again in every frame have no owner in their keys.
            self.strokes.retain(|key, _| key.0 != 0);
            self.made_strokes = 0;
        }
        if self.geom.len() > MADE_KEPT || self.blends.len() > MADE_KEPT || self.fx_geom.len() > MADE_KEPT {
            self.forget_geometry(art);
        }
    }

    fn forget_geometry(&mut self, n: &Arc<Node>) {
        let at = Arc::as_ptr(n) as usize;
        self.geom.remove(&crate::renderer::geom_key(n));
        self.blends.remove(&at);
        self.fx_geom.remove(&at);
        for c in n.children().into_iter().flatten() {
            self.forget_geometry(c);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many times [`Renderer::render_queued`] has rendered what a context held on this thread.
    static QUEUES_RENDERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many layers [`Renderer::layer_content`] has drawn again on this thread.
    static LAYERS_REDRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{BlendMode, Color, Paint};
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec, GradientMesh, MeshAppearance};
    use vectorcraft_doc::{Appearance, AppearanceItem, Dash, Document, Effect, Knockout, NodeId, NodeKind, OpacityMask, PatternDef};

    use super::*;
    use crate::lru::FrameCache;
    use crate::{RenderOptions, Rendered};

    fn square(d: &mut Document, at: (f64, f64), side: f64, color: Color) -> Node {
        let rect = Rect::from_origin_size(at, (side, side));
        Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(color), Paint::solid(Color::BLACK), 0.5))
    }

    /// A blend of `steps` steps between two squares, each with `copies` Transform copies.
    fn blend(d: &mut Document, top: f64, steps: u32, copies: u32) -> Node {
        let keys = [(2.0, Color::rgb8(220, 30, 30)), (70.0, Color::rgb8(30, 30, 220))].map(|(x, color)| {
            let mut key = square(d, (x, top), 9.5, color);
            let params = serde_json::json!({"moveH": 1.5, "moveV": 2.5, "copies": copies});
            key.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            Arc::new(key)
        });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(steps), ..Default::default() });
        Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec })
    }

    fn effect(id: &str, params: serde_json::Value) -> Effect {
        Effect { id: id.into(), params, visible: true }
    }

    fn page(art: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
        let mut d = Document::new(100.0, 100.0);
        let nodes = art(&mut d);
        let layer = d.layers[0].id;
        for n in nodes {
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }
        d
    }

    fn translucent_blend(d: &mut Document) -> Vec<Node> {
        vec![square(d, (15.0, 15.0), 60.0, Color::rgb8(40, 200, 90)), Node { opacity: 0.5, ..blend(d, 20.3, 8, 4) }]
    }

    fn draw(r: &mut Renderer, d: &Document, made_art: Option<u64>) -> Rendered {
        r.render(d, 100, 100, Affine::IDENTITY, &RenderOptions { made_art, ..Default::default() })
    }

    /// Rendering what a context holds between objects gives the same pixels: under clip groups, in
    /// groups drawn into a context of their own, in opacity masks, and with art in open layers.
    #[test]
    fn a_context_rendered_between_objects_draws_the_same_pixels() {
        let group = |d: &mut Document, blend_mode, opacity, clip: bool| {
            let mut members = vec![Arc::new(blend(d, 30.3, 6, 3)), Arc::new(square(d, (20.0, 34.0), 30.0, Color::rgb8(40, 200, 90)))];
            if clip {
                let path =
                    Node::path(d.alloc_id(), shapes::ellipse(Rect::new(5.0, 20.0, 80.0, 70.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
                members.insert(0, Arc::new(path));
            }
            Node { blend: blend_mode, opacity, ..Node::new(d.alloc_id(), NodeKind::Group { children: members, clip }) }
        };
        let documents = [
            ("plain", page(|d| vec![blend(d, 5.2, 8, 4), blend(d, 40.0, 8, 4)])),
            ("clip group", page(|d| vec![blend(d, 5.2, 8, 4), group(d, BlendMode::Normal, 1.0, true), blend(d, 60.0, 3, 2)])),
            ("blending group", page(|d| vec![blend(d, 25.2, 8, 4), group(d, BlendMode::Multiply, 1.0, false), blend(d, 45.0, 3, 2)])),
            ("open layer", page(|d| vec![blend(d, 25.2, 8, 4), group(d, BlendMode::Normal, 0.5, false), blend(d, 45.0, 3, 2)])),
            (
                "opacity mask",
                page(|d| {
                    let mask = blend(d, 24.0, 8, 4);
                    let mut masked = square(d, (10.0, 10.0), 70.0, Color::rgb8(200, 120, 0));
                    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
                    vec![blend(d, 5.2, 8, 4), masked]
                }),
            ),
        ];
        for (what, d) in &documents {
            let mut whole = Renderer::new();
            let before = QUEUES_RENDERED.get();
            let expected = draw(&mut whole, d, None);
            assert_eq!(QUEUES_RENDERED.get(), before, "{what}: little art is rendered at once");
            let mut parts = Renderer::new();
            parts.queue_limit = 40;
            let got = draw(&mut parts, d, None);
            assert!(QUEUES_RENDERED.get() > before + 1, "{what}: the context was rendered between objects");
            assert!(got.pixels == expected.pixels, "{what}");
        }
    }

    /// `d` drawn at once and drawn with little room, and how many contexts were rendered between
    /// objects and layers drawn again for the second.
    fn whole_and_in_parts(d: &Document, view: Affine, opts: &RenderOptions) -> ([(Rendered, u64); 2], (usize, usize)) {
        with_workers(d, view, opts, crate::default_threads())
    }

    fn with_workers(d: &Document, view: Affine, opts: &RenderOptions, threads: u16) -> ([(Rendered, u64); 2], (usize, usize)) {
        let render = |queue_limit| {
            let mut r = Renderer::new();
            r.queue_limit = queue_limit;
            r.threads = threads;
            let image = r.render(d, 100, 100, view, opts);
            (image, r.made_drawn)
        };
        let whole = render(QUEUE_LIMIT);
        let before = (QUEUES_RENDERED.get(), LAYERS_REDRAWN.get());
        let parts = render(40);
        ([whole, parts], (QUEUES_RENDERED.get() - before.0, LAYERS_REDRAWN.get() - before.1))
    }

    /// Live art in an open layer is drawn again into a context of its own that is rendered in parts,
    /// with the same pixels, and counts once.
    #[test]
    fn a_layer_open_around_much_live_art_draws_the_same_pixels() {
        let faint = |d: &mut Document, top| Node { opacity: 0.5, ..blend(d, top, 8, 4) };
        let below = |d: &mut Document| square(d, (15.0, 15.0), 60.0, Color::rgb8(40, 200, 90));
        let documents = [
            ("translucent blend", page(translucent_blend)),
            (
                "layer in a layer",
                page(|d| {
                    let members = vec![Arc::new(faint(d, 20.3)), Arc::new(below(d)), Arc::new(faint(d, 45.0))];
                    vec![below(d), Node { opacity: 0.7, ..Node::group(d.alloc_id(), members) }]
                }),
            ),
            (
                // The blending member makes the clip a clip path that cuts each object.
                "clip path",
                page(|d| {
                    let ellipse = shapes::ellipse(Rect::new(5.0, 10.0, 80.0, 50.0));
                    let path = Node::path(d.alloc_id(), ellipse, Appearance::basic(Paint::None, Paint::None, 0.0));
                    let multiplied = Node { blend: BlendMode::Multiply, ..below(d) };
                    let children = vec![Arc::new(path), Arc::new(multiplied), Arc::new(faint(d, 20.3))];
                    vec![below(d), Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })]
                }),
            ),
            (
                "knockout group",
                page(|d| {
                    let members = vec![Arc::new(below(d)), Arc::new(faint(d, 20.3))];
                    vec![Node { knockout: Knockout::On, ..Node::group(d.alloc_id(), members) }]
                }),
            ),
            (
                "knockout blend",
                page(|d| {
                    let keys = [2.0, 70.0].map(|x| Arc::new(Node { opacity: 0.5, ..square(d, (x, 20.3), 20.0, Color::rgb8(220, 30, 30)) }));
                    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(8), ..Default::default() });
                    let steps = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec });
                    vec![below(d), Node { knockout: Knockout::On, ..steps }]
                }),
            ),
        ];
        for (what, d) in &documents {
            for made_art in [None, Some(200)] {
                let threads = [crate::default_threads()];
                let workers: &[u16] = if *what == "layer in a layer" { &[0, 2] } else { &threads };
                for &threads in workers {
                    let ([whole, parts], (rendered, redrawn)) =
                        with_workers(d, Affine::IDENTITY, &RenderOptions { made_art, ..Default::default() }, threads);
                    assert!(rendered > 0 && redrawn > 0, "{what}: {rendered} rendered, {redrawn} drawn again");
                    assert!(parts.0.pixels == whole.0.pixels, "{what}, limit {made_art:?}, workers {threads}");
                    assert_eq!(parts.1, whole.1, "{what}, limit {made_art:?}, workers {threads}");
                }
            }
        }
    }

    #[test]
    fn a_redrawn_layer_reports_the_same_export_warnings() {
        use vectorcraft_doc::{FillLayer, ImageBlob, ImageObject};

        let d = page(|d| {
            let mut raster = square(d, (8.0, 8.0), 20.0, Color::BLACK);
            raster.appearance.effects.push(Effect {
                id: "rasterize".into(),
                params: serde_json::json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400}),
                visible: true,
            });
            d.images.insert("broken".into(), ImageBlob::new("image/png", b"broken layer test image".to_vec()));
            let image = Node::new(
                d.alloc_id(),
                NodeKind::Image(Box::new(ImageObject {
                    key: "broken".into(),
                    width: 10,
                    height: 10,
                    xf: Affine::translate((30.0, 10.0)),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                })),
            );
            // The overlapping fills exceed Halftone's cut budget for the white stroke.
            let mut under = square(d, (24.0, 8.0), 12.0, Color::BLACK);
            under.appearance.stroke_mut().unwrap().paint = Paint::solid(Color::WHITE);
            let mut over = square(d, (28.0, 8.0), 16.0, Color::BLACK);
            over.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(90, 90, 90)))); 4097];
            // The cache keeps both warnings from sampling the art for the dots.
            let mut halftone = Node::group(d.alloc_id(), vec![Arc::new(under), Arc::new(over), Arc::new(image)]);
            halftone.appearance.effects.push(Effect {
                id: crate::effects::addons::halftone::HALFTONE.into(),
                params: serde_json::json!({"frequency": 18}),
                visible: true,
            });
            let children = vec![Arc::new(halftone), Arc::new(raster), Arc::new(blend(d, 30.0, 8, 4))];
            vec![Node { opacity: 0.5, ..Node::group(d.alloc_id(), children) }]
        });
        let opts = RenderOptions { rasterize_bands: true, ..Default::default() };
        let warnings = || [crate::decode_failures(), crate::rasterize_band_fallbacks(), crate::addons::halftone::uncut_strokes()];
        let render = |queue_limit| {
            let mut r = Renderer::new();
            r.threads = 0;
            r.queue_limit = queue_limit;
            let before = warnings();
            let redrawn = LAYERS_REDRAWN.get();
            let budget = fx::RASTERIZE_BUDGET.replace(100.0);
            let _ = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
            fx::RASTERIZE_BUDGET.set(budget);
            let after = warnings();
            let counted: [u64; 3] = std::array::from_fn(|i| after[i] - before[i]);
            (counted, LAYERS_REDRAWN.get() - redrawn)
        };
        let (parts, redrawn) = render(40);
        let (whole, untouched) = render(QUEUE_LIMIT);
        assert_eq!(untouched, 0);
        assert!(redrawn > 0);
        assert!(whole.iter().min() > Some(&0), "{whole:?}");
        assert_eq!(parts, whole);
    }

    #[test]
    fn a_translucent_pattern_brush_in_a_blend_draws_the_same_pixels() {
        use vectorcraft_brush::{Brush, BrushKind, Colorization, PatternBrush};

        let d = page(|d| {
            let side = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(0.0, -2.0, 2.0, 2.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            let brush = Brush {
                name: "Tiles".into(),
                kind: BrushKind::Pattern(PatternBrush { side, colorization: Colorization::None, ..Default::default() }),
            };
            vectorcraft_brush::store(d, std::slice::from_ref(&brush));
            let children = [20.0, 80.0].map(|y| {
                let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
                let stroke = appearance.stroke_mut().unwrap();
                stroke.brush = Some(brush.name.clone());
                stroke.opacity = 0.5;
                let line = shapes::line((10.0, y).into(), (90.0, y).into());
                assert!(vectorcraft_brush::stroke_pieces(d, &brush, &line.to_bezpath(), stroke).len() > 20);
                Arc::new(Node::path(d.alloc_id(), line, appearance))
            });
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(4), ..Default::default() });
            vec![Node::new(d.alloc_id(), NodeKind::Blend { children: children.to_vec(), spec })]
        });
        let ([whole, parts], (rendered, redrawn)) = whole_and_in_parts(&d, Affine::IDENTITY, &RenderOptions::default());
        assert!(rendered > 0 && redrawn > 0);
        assert!(whole.0.pixels.as_chunks::<4>().0.iter().any(|p| (1..255).contains(&p[3])));
        assert!(parts.0.pixels == whole.0.pixels);
    }

    /// Art whose pixels were kept before a layer was drawn again counts in the layer that is shown: the
    /// image of an effect, and the opacity mask that the fill and the stroke of a clipping path share.
    #[test]
    fn kept_pixels_count_their_live_art_in_a_layer_drawn_again() {
        let documents = [
            (
                "effect image",
                page(|d| {
                    let children = vec![Arc::new(blend(d, 5.3, 8, 4))];
                    let mut blurred = Node::group(d.alloc_id(), children);
                    blurred.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 2})));
                    let members = vec![Arc::new(blurred), Arc::new(blend(d, 45.0, 8, 4))];
                    vec![Node { opacity: 0.5, ..Node::group(d.alloc_id(), members) }]
                }),
            ),
            (
                "shared mask",
                page(|d| {
                    let mut path = square(d, (5.0, 5.0), 80.0, Color::rgb8(200, 120, 0));
                    path.extras_mut().mask = Some(Box::new(OpacityMask::new(blend(d, 24.0, 8, 4), false)));
                    let children = vec![Arc::new(path), Arc::new(blend(d, 45.0, 8, 4))];
                    vec![Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })]
                }),
            ),
        ];
        for (what, d) in &documents {
            let render = |queue_limit, made_art| {
                let mut r = Renderer::new();
                r.queue_limit = queue_limit;
                let before = made_art_left_out();
                let image = draw(&mut r, d, made_art);
                (image, r.made_drawn, made_art_left_out() - before)
            };
            let (_, made, _) = render(QUEUE_LIMIT, None);
            for limit in [None, Some(made * 3 / 4), Some(made / 4)] {
                let whole = render(QUEUE_LIMIT, limit);
                let before = LAYERS_REDRAWN.get();
                let parts = render(40, limit);
                assert!(LAYERS_REDRAWN.get() > before || limit.is_some(), "{what}: the layer is drawn again");
                assert_eq!((parts.1, parts.2), (whole.1, whole.2), "{what}, limit {limit:?}");
                assert_eq!(whole.2 > 0, limit.is_some(), "{what}, limit {limit:?}");
                assert!(parts.0.pixels == whole.0.pixels, "{what}, limit {limit:?}");
            }
        }
    }

    /// The image of an effect that an earlier frame made counts the art in it, and is used only where
    /// the frame has room for that art.
    #[test]
    fn an_effect_image_of_an_earlier_frame_counts_its_live_art() {
        for (id, params) in
            [("blur.gaussian", serde_json::json!({"radius": 2})), ("stylize.dropShadow", serde_json::json!({"x": 4, "y": 4, "blur": 2}))]
        {
            let d = page(|d| {
                let children = vec![Arc::new(blend(d, 5.0, 20, 5))];
                let mut group = Node::group(d.alloc_id(), children);
                group.appearance.effects.push(effect(id, params));
                vec![group]
            });
            let mut r = Renderer::new();
            let first = draw(&mut r, &d, None);
            let made = r.made_drawn;
            assert!(made > 0, "{id}");
            assert!(draw(&mut r, &d, None).pixels == first.pixels, "{id}");
            assert_eq!(r.made_drawn, made, "{id}");
            let mut new = Renderer::new();
            let limited = draw(&mut new, &d, Some(made / 2));
            assert!(limited.pixels != first.pixels, "{id}: art is left out");
            assert!(draw(&mut r, &d, Some(made / 2)).pixels == limited.pixels, "{id}");
            assert_eq!(r.made_drawn, new.made_drawn, "{id}");
        }
    }

    /// While interacting, a frame draws an object to compare it with the image kept from the frame
    /// before. When they differ the object is drawn again, and both draws count once.
    #[test]
    fn an_object_drawn_to_be_compared_with_a_kept_image_counts_once() {
        let mut group = NodeId(0);
        let base = page(|d| {
            let children = vec![Arc::new(blend(d, 5.0, 20, 5))];
            let mut n = Node::group(d.alloc_id(), children);
            n.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 2})));
            group = n.id;
            vec![n]
        });
        let mut moved = base.clone();
        moved.node_mut(group).unwrap().transform(Affine::translate((0.4, 0.3)), false);
        let mut r = Renderer::new();
        draw(&mut r, &base, None);
        let limit = r.made_drawn / 2;
        let opts = RenderOptions { interacting: true, made_art: Some(limit), ..Default::default() };
        let render = |r: &mut Renderer| {
            let before = made_art_left_out();
            let image = r.render(&moved, 100, 100, Affine::IDENTITY, &opts);
            (image.pixels, r.made_drawn, made_art_left_out() - before)
        };
        let compared = render(&mut r);
        let new = render(&mut Renderer::new());
        assert!(new.2 > 0);
        assert_eq!((compared.1, compared.2), (new.1, new.2));
        assert!(compared.0 == new.0);
    }

    /// Kept pixels raise the counts to what they were once those pixels were drawn, and no further.
    #[test]
    fn kept_pixels_count_once() {
        let mut r = Renderer::new();
        r.start_made_art();
        let start = MadeArt { drawn: 10, left_out: 1 };
        let kept = MadeArt { drawn: 40, left_out: 3 };
        r.set_made_art(start);
        for _ in 0..2 {
            r.count_kept_made(kept);
            assert_eq!(r.made_art(), kept);
        }
        let later = MadeArt { drawn: 70, left_out: 3 };
        r.set_made_art(later);
        r.count_kept_made(kept);
        assert_eq!(r.made_art(), later);
        // The omissions made up here are not those of a frame.
        r.set_made_art(MadeArt::default());
    }

    /// An object counts exactly when the limit could leave it out.
    #[test]
    fn an_object_whose_effects_draw_nothing_counts_nothing() {
        let made = |visible| {
            let d = page(|d| {
                let mut square = square(d, (60.0, 60.0), 20.0, Color::rgb8(0, 160, 0));
                let stroke = square.appearance.stroke_mut().unwrap();
                stroke.visible = visible;
                stroke.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 4})));
                vec![square]
            });
            let mut r = Renderer::new();
            draw(&mut r, &d, None);
            r.made_drawn
        };
        assert_eq!(made(false), 0);
        assert!(made(true) > 0);
    }

    /// An image-work allowance keeps live art in its original layer.
    #[test]
    fn a_layer_with_an_image_work_allowance_is_drawn_once() {
        use vectorcraft_effects::render_allowance::{Allowance, with_allowance};

        let d = page(translucent_blend);
        let whole = draw(&mut Renderer::new(), &d, None);
        let mut parts = Renderer::new();
        parts.queue_limit = 40;
        let before = LAYERS_REDRAWN.get();
        let allowance = Allowance { images: u32::MAX, pixels: u64::MAX, refused: false };
        let (image, _) = with_allowance(allowance, || draw(&mut parts, &d, None));
        assert_eq!(LAYERS_REDRAWN.get(), before);
        assert!(image.pixels == whole.pixels);
    }

    /// Past the pixels that layers drawn again may keep alive, a layer holds its art.
    #[test]
    fn a_layer_past_the_pixels_kept_alive_holds_its_art() {
        let d = page(|d| {
            let inner = Node { opacity: 0.5, ..blend(d, 20.3, 8, 4) };
            vec![Node { opacity: 0.7, ..Node::group(d.alloc_id(), vec![Arc::new(inner)]) }]
        });
        let expected = draw(&mut Renderer::new(), &d, None);
        for (limit, layers) in [(APART_PIXELS, 2), (1, 1)] {
            let mut r = Renderer::new();
            (r.queue_limit, r.apart_limit) = (40, limit);
            let before = LAYERS_REDRAWN.get();
            let image = draw(&mut r, &d, None);
            assert_eq!(LAYERS_REDRAWN.get() - before, layers, "limit {limit}");
            assert_eq!(r.apart_pixels, 0);
            assert!(image.pixels == expected.pixels, "limit {limit}");
        }
    }

    /// The document's own art stays in its layer, however much it is.
    #[test]
    fn a_layer_of_plain_art_is_drawn_once() {
        let d = page(|d| {
            let members = (0..20).map(|i| Arc::new(square(d, (f64::from(i) * 4.0, 20.0), 15.0, Color::rgb8(200, 0, 0)))).collect();
            vec![Node { opacity: 0.5, ..Node::group(d.alloc_id(), members) }]
        });
        let ([whole, parts], (_, redrawn)) = whole_and_in_parts(&d, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(redrawn, 0);
        assert!(parts.0.pixels == whole.0.pixels);
    }

    /// What an effect draws into an image of its own is rendered in parts.
    #[test]
    fn effect_images_of_much_live_art_draw_the_same_pixels() {
        for (id, params) in [
            ("blur.gaussian", serde_json::json!({"radius": 2})),
            ("stylize.dropShadow", serde_json::json!({"x": 4, "y": 4, "blur": 2})),
            ("stylize.innerGlow", serde_json::json!({"blur": 4})),
        ] {
            let d = page(|d| {
                let children = vec![Arc::new(blend(d, 20.3, 8, 4))];
                let mut group = Node::group(d.alloc_id(), children);
                group.appearance.effects.push(Effect { id: id.into(), params: params.clone(), visible: true });
                vec![group]
            });
            let ([whole, parts], (rendered, _)) = whole_and_in_parts(&d, Affine::IDENTITY, &RenderOptions::default());
            assert!(rendered > 0, "{id}");
            assert!(parts.0.pixels == whole.0.pixels, "{id}");
        }
    }

    /// A frame that composites in floating point renders live art in parts, and each part rounds its
    /// pixels to 8 bits. The document's own art is still composited at once.
    #[test]
    fn a_precise_frame_renders_live_art_in_parts() {
        let opts = RenderOptions { precise: true, ..Default::default() };
        let near = |a: &Rendered, b: &Rendered| a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max();
        for opacity in [1.0, 0.5] {
            let d = page(|d| vec![square(d, (15.0, 15.0), 60.0, Color::rgb8(40, 200, 90)), Node { opacity, ..blend(d, 20.3, 12, 6) }]);
            let ([whole, parts], (rendered, _)) = whole_and_in_parts(&d, Affine::IDENTITY, &opts);
            assert!(rendered > 0, "opacity {opacity}");
            let off = near(&whole.0, &parts.0);
            assert!(off.is_some_and(|off| off <= 2), "opacity {opacity}: {off:?}");
        }
        let plain = page(|d| (0..40).map(|i| square(d, (f64::from(i) * 2.0, 20.3), 15.0, Color::rgb8(200, 0, 0))).collect());
        let ([whole, parts], (rendered, _)) = whole_and_in_parts(&plain, Affine::IDENTITY, &opts);
        assert_eq!(rendered, 0);
        assert!(parts.0.pixels == whole.0.pixels);
    }

    /// A layer picture over the precise frame's queue limit is rendered before the next object.
    #[test]
    fn a_precise_frame_renders_a_layer_picture_before_plain_art() {
        let opts = RenderOptions { precise: true, ..Default::default() };
        let blend_only = page(translucent_blend);
        let (_, (without_squares, _)) = whole_and_in_parts(&blend_only, Affine::IDENTITY, &opts);
        let d = page(|d| {
            let mut art = translucent_blend(d);
            art.extend((0..3).map(|i| square(d, (10.0 + f64::from(i) * 22.0, 82.0), 12.0, Color::rgb8(200, 0, 0))));
            art
        });
        // The 100 by 100 layer picture counts as 625, above the precise limit of 4 * 40.
        let ([whole, parts], (rendered, redrawn)) = whole_and_in_parts(&d, Affine::IDENTITY, &opts);
        assert!(redrawn > 0);
        assert!(rendered > without_squares);
        let off = whole.0.pixels.iter().zip(&parts.0.pixels).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(off.is_some_and(|off| off <= 2), "{off:?}");
    }

    /// The layer of a shadow filter also reads the art outside the frame, so what it holds is not
    /// replaced by a picture of the frame's size.
    #[test]
    fn a_filter_layer_keeps_its_art() {
        let mut r = Renderer::new();
        assert!(r.held.layer_limit.is_none());
        r.in_made_art = true;
        r.nested = 1;
        r.queued.tiles = QUEUE_LIMIT * 100;
        r.in_filter_layer(|r| {
            assert_eq!(r.nested, 2);
            assert_eq!(r.held.layer_limit, Some(u64::MAX));
            assert!(!r.layer_is_full());
        });
        assert_eq!(r.nested, 1);
        assert!(r.held.layer_limit.is_none());
        // An open layer around the filter is still drawn again.
        r.held.layer_limit = Some(QUEUE_LIMIT);
        assert!(r.in_filter_layer(|r| r.layer_is_full()));
    }

    #[test]
    fn a_live_blend_shadow_filter_draws_the_same_pixels_at_the_frame_edge() {
        let d = page(|d| {
            let mut live = blend(d, 20.0, 8, 4);
            live.appearance.effects.push(Effect {
                id: "stylize.dropShadow".into(),
                params: serde_json::json!({"mode": "normal", "opacity": 100, "x": 0, "y": 30, "blur": 8}),
                visible: true,
            });
            vec![live]
        });
        let render = |queue_limit| {
            let mut r = Renderer::new();
            r.threads = 0;
            r.queue_limit = queue_limit;
            let opts = RenderOptions { shadows_only: true, ..Default::default() };
            let budget = fx::SHADOW_PIXEL_BUDGET.replace(64.0);
            let image = r.render(&d, 100, 100, Affine::translate((-12.0, 0.0)), &opts);
            fx::SHADOW_PIXEL_BUDGET.set(budget);
            assert!(r.shadows.is_empty());
            image
        };
        let whole = render(QUEUE_LIMIT);
        let before = (QUEUES_RENDERED.get(), LAYERS_REDRAWN.get());
        let parts = render(40);
        assert_eq!((QUEUES_RENDERED.get(), LAYERS_REDRAWN.get()), before);
        assert!(whole.pixel(0, 55)[3] > 0 && whole.pixel(65, 55)[3] > 0);
        assert!(parts.pixels == whole.pixels);
    }

    #[test]
    fn a_warped_image_shadow_filter_draws_the_same_pixels_at_the_frame_edge() {
        use vectorcraft_doc::live::mesh_warp_image;
        use vectorcraft_doc::{ImageBlob, ImageObject};

        let d = page(|d| {
            let rgba = [255, 0, 0, 128].repeat(16);
            let png = crate::encode::png::encode(&rgba, 4, 4, &Default::default()).unwrap();
            d.images.insert("warp".into(), ImageBlob::png(png));
            let im = ImageObject {
                key: "warp".into(),
                width: 4,
                height: 4,
                xf: Affine::translate((40.0, 12.0)) * Affine::scale_non_uniform(8.0, 6.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
            let mut warp = mesh_warp_image(&image, &im, &|p| craft_geom::Point::new(p.x, p.y + (p.x - 40.0) / 8.0), 1, false, false);
            warp.appearance
                .effects
                .push(effect("stylize.dropShadow", serde_json::json!({"mode": "normal", "opacity": 100, "x": 0, "y": 30, "blur": 4})));
            vec![warp]
        });
        let render = |width| {
            let mut r = Renderer::new();
            r.threads = 0;
            let opts = RenderOptions { background: None, shadows_only: true, ..Default::default() };
            let before = fx::silhouettes();
            let budget = fx::SHADOW_PIXEL_BUDGET.replace(0.0);
            let image = r.render(&d, width, 96, Affine::IDENTITY, &opts);
            fx::SHADOW_PIXEL_BUDGET.set(budget);
            assert!(r.shadows.is_empty());
            assert_eq!(fx::silhouettes() - before, 1, "the filter draws one silhouette with the raster budget disabled");
            image
        };
        let direct = render(64);
        let large = render(96);
        assert!(large.pixel(63, 55)[3] > 0);
        let rows = direct.pixels.as_chunks::<{ 64 * 4 }>().0.iter().zip(large.pixels.as_chunks::<{ 96 * 4 }>().0);
        for (y, (direct_row, large_row)) in rows.enumerate() {
            assert_eq!(direct_row[..], large_row[..64 * 4], "row {y}");
        }
    }

    /// The limit leaves out only the art that live objects and effects make, and what comes after it
    /// in the document is still drawn. The next frame starts over.
    #[test]
    fn art_past_the_limit_is_left_out_and_counted() {
        let d = page(|d| vec![blend(d, 5.0, 20, 5), square(d, (60.0, 60.0), 20.0, Color::rgb8(0, 160, 0))]);
        let plain = page(|d| vec![square(d, (60.0, 60.0), 20.0, Color::rgb8(0, 160, 0))]);
        let mut r = Renderer::new();
        let before = made_art_left_out();
        let all = draw(&mut r, &d, None);
        assert!(draw(&mut r, &d, Some(PICTURE_ART)).pixels == all.pixels);
        assert_eq!(made_art_left_out(), before);

        assert!(draw(&mut r, &d, Some(0)).pixels == draw(&mut Renderer::new(), &plain, None).pixels, "only the document's own art is left");
        assert!(made_art_left_out() > before);
        let some = draw(&mut r, &d, Some(200));
        let painted = |r: &Rendered| r.pixels.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        assert!(painted(&some) < painted(&all) && painted(&some) > painted(&draw(&mut Renderer::new(), &plain, None)));
        assert!(draw(&mut r, &d, None).pixels == all.pixels);
    }

    /// Past the limit, a path whose effects draw nothing still shows its fill.
    #[test]
    fn a_hidden_stroke_effect_does_not_leave_out_the_fill() {
        for (hidden, visible, radius) in [(true, true, 4), (false, false, 4), (false, true, 0)] {
            let d = page(|d| {
                let mut square = square(d, (60.0, 60.0), 20.0, Color::rgb8(0, 160, 0));
                let stroke = square
                    .appearance
                    .items
                    .iter_mut()
                    .find_map(|item| match item {
                        AppearanceItem::Stroke(stroke) => Some(stroke),
                        _ => None,
                    })
                    .unwrap();
                stroke.visible = !hidden;
                stroke.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": radius}), visible });
                vec![blend(d, 5.0, 20, 5), square]
            });
            let mut r = Renderer::new();
            let before = made_art_left_out();
            let image = draw(&mut r, &d, Some(200));
            assert!(made_art_left_out() > before);
            assert_eq!(image.pixel(70, 70), [0, 160, 0, 255]);
        }
    }

    /// A stroke counts the outlines that the context holds for it.
    #[test]
    fn a_dashed_stroke_queues_more_than_a_solid_stroke() {
        let queued = |dash: Option<Dash>| {
            let d = page(|d| {
                let mut path = BezPath::new();
                path.move_to((5.0, 50.0));
                path.line_to((95.0, 50.0));
                let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
                for item in &mut appearance.items {
                    if let AppearanceItem::Stroke(stroke) = item {
                        stroke.dash = dash.clone();
                    }
                }
                vec![Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&path), appearance)]
            });
            let mut r = Renderer::new();
            draw(&mut r, &d, None);
            r.queued.tiles
        };
        let solid = queued(None);
        assert!(solid > 0);
        assert!(queued(Some(Dash { pattern: vec![2.0, 2.0], ..Default::default() })) > solid);
    }

    /// In a CMYK document, the picture is drawn once for each set of inks, and both leave out the same
    /// objects: a pixel has all of its inks or none.
    #[test]
    fn the_ink_passes_leave_out_the_same_art() {
        let cmyk = |c, k| Color::Cmyk { c, m: 0.0, y: 0.0, k };
        let mut d = page(|d| {
            d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
            let keys = [2.0, 80.0].map(|x| {
                let mut key = square(d, (x, 10.0), 5.0, cmyk(1.0, 0.5));
                key.blend = BlendMode::Multiply;
                Arc::new(key)
            });
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(8), ..Default::default() });
            vec![Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec })]
        });
        assert!(Renderer::blends_in_cmyk(&d, &RenderOptions::default()));
        let mut r = Renderer::new();
        let before = made_art_left_out();
        let some = draw(&mut r, &d, Some(100));
        let left_out = made_art_left_out() - before;
        assert!(left_out > 0);
        let all = draw(&mut r, &d, None);
        let shown = some.pixels.as_chunks::<4>().0.iter().zip(all.pixels.as_chunks::<4>().0).filter(|(s, _)| s[3] > 0);
        assert!(shown.clone().count() > 0);
        for (s, a) in shown {
            assert_eq!(s, a);
        }
        // An RGB document is drawn in one pass.
        d.color_mode = vectorcraft_doc::ColorMode::Rgb;
        let before = made_art_left_out();
        draw(&mut Renderer::new(), &d, Some(100));
        assert_eq!(made_art_left_out() - before, left_out, "an object is left out once for all the inks");
    }

    /// An element of a knockout group erases what is below it, then is drawn there. Both passes leave
    /// out the same objects, so what is below shows where the element stops, and the art counts once.
    #[test]
    fn a_knockout_element_past_the_limit_leaves_no_hole() {
        let made = |knockout, limit| {
            let d = page(|d| {
                let below = square(d, (0.0, 0.0), 100.0, Color::rgb8(0, 160, 0));
                let members = vec![Arc::new(below), Arc::new(blend(d, 5.0, 20, 5))];
                vec![Node { knockout, ..Node::group(d.alloc_id(), members) }]
            });
            let mut r = Renderer::new();
            let image = draw(&mut r, &d, limit);
            (image, r.made_drawn)
        };
        let (all, count) = made(Knockout::On, None);
        assert_eq!(count, made(Knockout::Off, None).1);
        let before = made_art_left_out();
        let (some, _) = made(Knockout::On, Some(200));
        let left_out = made_art_left_out() - before;
        assert!(left_out > 0);
        let before = made_art_left_out();
        made(Knockout::Off, Some(200));
        assert_eq!(made_art_left_out() - before, left_out, "both passes leave out the same objects");
        assert!(some.pixels != all.pixels);
        for (x, y) in (10..90).flat_map(|x| (2..40).map(move |y| (x, y))) {
            // The two passes round the coverage of an edge separately.
            let alpha = some.pixel(x, y)[3];
            assert!(alpha >= 250, "alpha {alpha} at {x}, {y}");
        }
    }

    /// A group that blends with what is below it is drawn twice, and its blend counts once.
    #[test]
    fn a_blending_group_counts_its_live_art_once() {
        let made = |mode, limit| {
            let d = page(|d| {
                let members = vec![Arc::new(blend(d, 5.0, 20, 5))];
                vec![square(d, (0.0, 0.0), 100.0, Color::rgb8(0, 160, 0)), Node { blend: mode, ..Node::group(d.alloc_id(), members) }]
            });
            let mut r = Renderer::new();
            let before = made_art_left_out();
            draw(&mut r, &d, limit);
            (r.made_drawn, made_art_left_out() - before)
        };
        let plain = made(BlendMode::Normal, None);
        assert!(plain.0 > 0);
        assert_eq!(made(BlendMode::Multiply, None), plain);
        let limited = made(BlendMode::Normal, Some(200));
        assert!(limited.1 > 0);
        assert_eq!(made(BlendMode::Multiply, Some(200)), limited);
    }

    /// A shadow draws the group's blend for its silhouette, then the group itself is drawn.
    #[test]
    fn a_drop_shadow_counts_its_live_art_once() {
        let made = |id: &str, params| {
            let d = page(|d| {
                let children = vec![Arc::new(blend(d, 5.0, 20, 5))];
                let mut group = Node::group(d.alloc_id(), children);
                group.appearance.effects.push(Effect { id: id.into(), params, visible: true });
                vec![group]
            });
            let mut r = Renderer::new();
            draw(&mut r, &d, None);
            r.made_drawn
        };
        // Gaussian Blur paints the group's content once.
        let once = made("blur.gaussian", serde_json::json!({"radius": 2}));
        assert!(once > 0);
        assert_eq!(made("stylize.dropShadow", serde_json::json!({"x": 4, "y": 4, "blur": 2})), once);
    }

    /// The image of an effect that left out art is made again in the next frame.
    #[test]
    fn an_effect_raster_past_the_limit_is_dropped_before_the_next_frame() {
        let d = page(|d| {
            let children = vec![Arc::new(blend(d, 5.0, 20, 5))];
            let mut group = Node::group(d.alloc_id(), children);
            group.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 2}), visible: true });
            vec![group]
        });
        let mut r = Renderer::new();
        let before = made_art_left_out();
        let some = draw(&mut r, &d, Some(200));
        assert!(made_art_left_out() > before);
        assert!(!r.pixel_fx.is_empty());
        let all = draw(&mut Renderer::new(), &d, None);
        assert!(some.pixels != all.pixels);
        assert!(draw(&mut r, &d, None).pixels == all.pixels);
    }

    /// A gradient mesh counts the pieces it is drawn in.
    #[test]
    fn meshes_count_their_pieces() {
        let d = page(|d| {
            let outline = shapes::rectangle(Rect::new(5.0, 5.0, 45.0, 45.0));
            let mesh = GradientMesh::for_path(&outline, 4, 4, Color::rgb8(200, 0, 0), MeshAppearance::Flat, 0.0).unwrap();
            vec![Node::new(d.alloc_id(), NodeKind::Mesh(mesh))]
        });
        let mut r = Renderer::new();
        draw(&mut r, &d, None);
        assert!(r.queued.tiles > 0);
        assert_eq!(r.made_drawn, 0, "the document holds the mesh");
    }

    /// A tile that left out art is not used where the whole tile is drawn.
    #[test]
    fn a_tile_past_the_limit_is_not_kept() {
        let d = page(|d| {
            let mut def = PatternDef::new("Steps", vec![Arc::new(blend(d, 5.0, 20, 5))]);
            def.tile = Rect::new(0.0, 0.0, 90.0, 30.0);
            d.patterns.push(def);
            let mut n = square(d, (0.0, 0.0), 100.0, Color::BLACK);
            n.appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Steps"), Paint::None, 0.0).into();
            vec![n]
        });
        let before = made_art_left_out();
        let part = draw(&mut Renderer::new(), &d, Some(200));
        let left_out = made_art_left_out();
        assert!(left_out > before);
        draw(&mut Renderer::new(), &d, Some(200));
        assert!(made_art_left_out() > left_out, "the tile is drawn again");
        let whole = draw(&mut Renderer::new(), &d, None);
        assert!(whole.pixels != part.pixels);
        assert!(draw(&mut Renderer::new(), &d, Some(PICTURE_ART)).pixels == whole.pixels);
    }

    /// The caches keep a bounded number of the steps of a blend that is evaluated again each frame.
    #[test]
    fn steps_made_for_one_frame_are_let_go() {
        for knockout in [Knockout::Off, Knockout::On] {
            let d = page(|d| {
                let keys = (0..6)
                    .map(|i| {
                        let mut key = square(d, (f64::from(i) * 15.0, f64::from(i % 2) * 80.0), 2.0, Color::rgb8(200, 0, 0));
                        if knockout == Knockout::On {
                            key.opacity = 0.5;
                        }
                        Arc::new(key)
                    })
                    .collect();
                let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() });
                let inner = Arc::new(Node { knockout, ..Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec }) });
                vec![Node::group(d.alloc_id(), vec![inner])]
            });
            let expected = draw(&mut Renderer::new(), &d, None);
            let mut r = Renderer::new();
            r.live = crate::live::LiveCache::with_budget(0);
            assert!(draw(&mut r, &d, None).pixels == expected.pixels);
            assert!(r.stats.drawn > 5000, "{} drawn", r.stats.drawn);
            assert!(r.geom.len() <= MADE_KEPT + 8, "{} paths", r.geom.len());
            assert!(r.strokes.len() <= MADE_KEPT + 8, "{} strokes", r.strokes.len());
        }
    }

    /// The geometry that effects make in one frame stays within the budget of its cache.
    #[test]
    fn effect_geometry_is_kept_within_a_budget() {
        // Filled only: the copies of an object with a stroke too are drawn as objects of their own.
        let d = page(|d| {
            let mut live = blend(d, 5.0, 30, 10);
            let NodeKind::Blend { children, .. } = &mut live.kind else { panic!("a blend") };
            for key in children {
                Arc::make_mut(key).appearance.items.retain(|item| matches!(item, AppearanceItem::Fill(_)));
            }
            vec![live]
        });
        let mut r = Renderer::new();
        let expected = draw(&mut r, &d, None);
        assert_eq!(r.fx_geom.len(), 32);
        let budget = r.fx_geom.bytes() / 4;
        r.fx_geom = FrameCache::new(budget, 0);
        assert!(draw(&mut r, &d, None).pixels == expected.pixels);
        assert!(r.fx_geom.len() < 32 && r.fx_geom.bytes() <= budget);
        assert!(!r.fx_geom.is_empty());
    }

    /// The copies that a Transform effect places of one image are rendered in parts, and an open layer
    /// around them is drawn again, with the same pixels.
    #[test]
    fn copies_of_one_image_are_rendered_in_parts() {
        let copies = |opacity: f32, rotate: f64| {
            let moves = serde_json::json!({"moveH": 4, "moveV": 3, "rotate": rotate, "copies": 12});
            page(|d| {
                let mut n = square(d, (3.3, 5.2), 30.0, Color::rgb8(200, 120, 0));
                n.opacity = opacity;
                n.appearance.effects.push(effect("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72})));
                n.appearance.effects.push(effect("distort.transform", moves));
                vec![n]
            })
        };
        // The second Transform effect turns its copies off the pixel grid.
        for (opacity, rotate, layers) in [(1.0, 0.0, 0), (1.0, 5.0, 0), (0.5, 0.0, 1)] {
            let what = format!("opacity {opacity}, rotated {rotate}");
            let ([whole, parts], (queues, redrawn)) = whole_and_in_parts(&copies(opacity, rotate), Affine::IDENTITY, &RenderOptions::default());
            assert!(queues >= 4, "{what}: rendered {queues} times");
            assert_eq!(redrawn, layers, "{what}");
            assert!(parts.0.pixels == whole.0.pixels, "{what}");
        }
    }

    /// A context counts the pixels of a pixmap that it paints with again once, and leaves out those of
    /// the largest one.
    #[test]
    fn pixmaps_count_once_but_for_the_largest() {
        let mut r = Renderer::new();
        let mut ctx = crate::single_threaded_context(40, 40);
        let [small, large, other] = [20, 40, 40].map(|side| Arc::new(Pixmap::new(side, side)));
        let mut added = |pm: &Arc<Pixmap>| {
            let before = r.queued.tiles;
            r.draw_picture(&mut ctx, pm.clone(), (0.0, 0.0));
            r.queued.tiles - before
        };
        let [small_edges, small_again] = [added(&small), added(&small)];
        assert_eq!([small_edges, small_again], [25; 2], "the only pixmap adds its four edges and their ends alone");
        let [first, again] = [added(&large), added(&large)];
        assert_eq!(first - again, 25, "the small one is no longer the largest");
        assert_eq!(added(&other) - again, 100, "40 by 40 pixels cover 100 tiles");
    }

    /// Copies of one pixmap fill a context with their edges, and rendering it leaves the same pixels.
    #[test]
    fn one_pixmap_painted_many_times_is_rendered_in_parts() {
        let red = vello_cpu::color::PremulRgba8 { r: 90, g: 0, b: 0, a: 120 };
        let pm = Arc::new(Pixmap::from_parts(vec![red; 400], 20, 20));
        let pixels = |queue_limit| {
            let mut r = Renderer::new();
            r.queue_limit = queue_limit;
            let mut ctx = crate::single_threaded_context(40, 40);
            let before = QUEUES_RENDERED.get();
            for k in 0..20 {
                assert!(r.between_copies(&mut ctx));
                r.draw_picture(&mut ctx, pm.clone(), (f64::from(k), 3.0));
            }
            let rendered = QUEUES_RENDERED.get() - before;
            (rendered, r.flatten(&mut ctx, Region { x: 0, y: 0, w: 40, h: 40 }).data().to_vec())
        };
        let (whole, parts) = (pixels(QUEUE_LIMIT), pixels(40));
        assert_eq!(whole.0, 0);
        assert!(parts.0 >= 2, "rendered {} times", parts.0);
        assert!(whole.1.iter().any(|p| p.a > 0));
        assert!(parts.1 == whole.1);
    }

    /// A lower limit on generated objects lowers what a context holds, and the app's does not.
    #[test]
    fn a_lowered_limit_on_generated_objects_lowers_the_queue() {
        assert_eq!(Renderer::new().queue_limit, QUEUE_LIMIT);
        assert_eq!(queue_within(vectorcraft_doc::live::MAX_GENERATED), QUEUE_LIMIT);
        assert_eq!(queue_within(1000), 32_000);
    }

    #[test]
    fn long_edges_count_the_tiles_they_cross() {
        let line = |to: (f64, f64)| {
            let mut path = BezPath::new();
            path.move_to((0.0, 0.0));
            path.line_to(to);
            path
        };
        let tiles = |path: &BezPath, view| tiles_crossed(path.iter(), view, (400, 200));
        assert_eq!(tiles(&line((0.0, 0.0)), Affine::IDENTITY), 2);
        assert_eq!(tiles(&line((40.0, 80.0)), Affine::IDENTITY), 2 + 10 + 20);
        assert_eq!(tiles(&line((40.0, 80.0)), Affine::scale(2.0)), 2 + 20 + 40);
        // A closed path counts the edge back to its start, and a curve the way to its control points.
        let mut closed = line((40.0, 80.0));
        closed.close_path();
        assert_eq!(tiles(&closed, Affine::IDENTITY), 3 + 2 * (10 + 20));
        let mut curve = BezPath::new();
        curve.move_to((0.0, 0.0));
        curve.curve_to((40.0, 0.0), (40.0, 80.0), (0.0, 0.0));
        assert_eq!(tiles(&curve, Affine::IDENTITY), 2 + 10 + 20 + 10 + 20);
        let mut quad = BezPath::new();
        quad.move_to((0.0, 0.0));
        quad.quad_to((200.0, 0.0), (4.0, 0.0));
        assert_eq!(tiles(&quad, Affine::IDENTITY), 2 + 50 + 49);
        // No more than the context holds.
        assert_eq!(tiles(&line((1e9, 1e9)), Affine::IDENTITY), 2 + 100 + 50);
    }
}
