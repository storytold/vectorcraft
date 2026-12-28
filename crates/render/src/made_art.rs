//! The room that the art of a frame takes while it is drawn. Live objects and effects can make far
//! more art than the document holds: a blend of blends whose keys have effects with copies.
//!
//! A context holds what is drawn into it until it is rendered. Between two objects outside every
//! open layer, [`Renderer::render_queued`] renders what it holds once that passes [`QUEUE_LIMIT`].
//! The caches let go of the parts of art made for one drawing once those are drawn
//! ([`Renderer::forget_made`]), and [`RenderOptions::made_art`] limits the work.

use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathEl, Point};
use vectorcraft_doc::Node;
use vello_cpu::RenderContext;

use crate::group::Region;
use crate::{Frame, Renderer, fx};

/// How much a picture of a document (the preview in a file, a thumbnail) draws of the art that live
/// objects and effects make, for [`crate::RenderOptions::made_art`].
pub const PICTURE_ART: u64 = 1 << 24;

/// The most [`tiles_crossed`] that a context holds before it is rendered.
pub(crate) const QUEUE_LIMIT: u64 = 1 << 21;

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

/// Restore the count after discarding a draw.
pub(crate) fn restore_made_art_left_out(count: u64) {
    LEFT_OUT.set(count);
}

/// About how many squares of [`TILE`] pixels the edges of `path` cross, drawn through `view` in a
/// context of `size` pixels.
fn tiles_crossed(path: &BezPath, view: Affine, (w, h): (u16, u16)) -> u64 {
    let (w, h) = (f64::from(w), f64::from(h));
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    let mut tiles = 0.0;
    for el in path.elements() {
        let mut edge = |to: Point| {
            tiles += (to.x - at.x).abs().min(w) / TILE + (to.y - at.y).abs().min(h) / TILE;
            at = to;
        };
        // A curve is no longer than the line through its control points.
        match *el {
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
    /// Start counting for an empty context that the frame's art is drawn into. The passes of a frame
    /// drawn in ink planes each count all of the art, so that they leave out the same objects.
    pub(crate) fn count_made_art_again(&mut self) {
        (self.queued, self.made_drawn) = (0, 0);
    }

    /// Run `draw`, which draws again the art drawn since [`Self::made_drawn`] was `start`: another
    /// pass of a knockout group, another band of an image or its other inks. The art counts once, so
    /// every pass leaves out the same objects.
    pub(crate) fn drawing_again<T>(&mut self, start: u64, draw: impl FnOnce(&mut Self) -> T) -> T {
        let before = std::mem::replace(&mut self.made_drawn, start);
        let out = draw(self);
        self.made_drawn = self.made_drawn.max(before);
        out
    }

    /// Count `path`, painted once by the object being drawn into `ctx`. `made`: an effect made it.
    pub(crate) fn count_painted(&mut self, ctx: &RenderContext, view: Affine, path: &BezPath, made: bool) {
        self.queued = self.queued.saturating_add(tiles_crossed(path, view, (ctx.width(), ctx.height())));
        if made || self.in_made_art {
            self.made_drawn = self.made_drawn.saturating_add(path.elements().len() as u64);
        }
    }

    /// Count `shapes` small shapes that the object being drawn paints.
    pub(crate) fn count_drawn(&mut self, shapes: u64) {
        self.queued = self.queued.saturating_add(shapes);
        if self.in_made_art {
            self.made_drawn = self.made_drawn.saturating_add(shapes);
        }
    }

    /// Render what `ctx` holds when that is more than [`QUEUE_LIMIT`]: before an object, outside
    /// every open layer. The pixels are the same. A frame that composites in floating point holds
    /// all of its art, as its picture between two objects would be rounded.
    pub(crate) fn render_queued(&mut self, ctx: &mut RenderContext) {
        if self.queued <= self.queue_limit || self.nested > 0 || self.raster.render_mode != vello_cpu::RenderMode::OptimizeSpeed {
            return;
        }
        #[cfg(test)]
        QUEUES_RENDERED.set(QUEUES_RENDERED.get() + 1);
        let (w, h) = (ctx.width(), ctx.height());
        self.flatten(ctx, Region { x: 0, y: 0, w, h });
    }

    /// Whether the frame leaves `a` out, as it has drawn [`crate::RenderOptions::made_art`] of the
    /// art that live objects and effects make and `a` is or makes more of it.
    pub(crate) fn past_made_art(&mut self, f: &Frame, a: &Node) -> bool {
        if f.opts.made_art.is_none_or(|limit| self.made_drawn < limit) {
            if self.in_made_art {
                self.made_drawn = self.made_drawn.saturating_add(OBJECT_COST);
            }
            return false;
        }
        let past = self.in_made_art || fx::has_drawn_fx(a) || vectorcraft_doc::live::is_drawn_live(a);
        if past {
            self.made_art_omitted = true;
            LEFT_OUT.set(LEFT_OUT.get().wrapping_add(1));
        }
        past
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
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{BlendMode, Color, Paint};
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec, GradientMesh, MeshAppearance};
    use vectorcraft_doc::{Appearance, AppearanceItem, Dash, Document, Effect, Knockout, NodeKind, OpacityMask, PatternDef};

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

    fn page(art: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
        let mut d = Document::new(100.0, 100.0);
        let nodes = art(&mut d);
        let layer = d.layers[0].id;
        for n in nodes {
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }
        d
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
            r.queued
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
        let d = page(|d| {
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
        assert!(made_art_left_out() > before);
        let all = draw(&mut r, &d, None);
        let shown = some.pixels.as_chunks::<4>().0.iter().zip(all.pixels.as_chunks::<4>().0).filter(|(s, _)| s[3] > 0);
        assert!(shown.clone().count() > 0);
        for (s, a) in shown {
            assert_eq!(s, a);
        }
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
        assert!(made_art_left_out() > before);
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
        let made = |mode| {
            let d = page(|d| {
                let members = vec![Arc::new(blend(d, 5.0, 20, 5))];
                vec![square(d, (0.0, 0.0), 100.0, Color::rgb8(0, 160, 0)), Node { blend: mode, ..Node::group(d.alloc_id(), members) }]
            });
            let mut r = Renderer::new();
            draw(&mut r, &d, None);
            r.made_drawn
        };
        let plain = made(BlendMode::Normal);
        assert!(plain > 0);
        assert_eq!(made(BlendMode::Multiply), plain);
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
        assert!(r.queued > 0);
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
        let d = page(|d| vec![blend(d, 5.0, 30, 10)]);
        let mut r = Renderer::new();
        let expected = draw(&mut r, &d, None);
        assert_eq!(r.fx_geom.len(), 32);
        let budget = r.fx_geom.bytes() / 4;
        r.fx_geom = FrameCache::new(budget, 0);
        assert!(draw(&mut r, &d, None).pixels == expected.pixels);
        assert!(r.fx_geom.len() < 32 && r.fx_geom.bytes() <= budget);
        assert!(!r.fx_geom.is_empty());
    }

    #[test]
    fn long_edges_count_the_tiles_they_cross() {
        let line = |to: (f64, f64)| {
            let mut path = BezPath::new();
            path.move_to((0.0, 0.0));
            path.line_to(to);
            path
        };
        let tiles = |path: &BezPath, view| tiles_crossed(path, view, (400, 200));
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
