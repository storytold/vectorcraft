use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::{ControlFlow, Range};
use std::rc::Rc;

use craft_geom::Homography;

use super::envelope::{EnvelopeOptions, PreserveShape, expand_envelope};
use super::mesh::{GradientMesh, MeshPiece};
use super::warp::{map_bent, map_nonlinear, mapped_anchors, nonlinear_anchors};
use super::{
    Affine, Appearance, AppearanceItem, Arc, Color, FillLayer, ImageObject, Node, NodeId, NodeKind, Paint, PathData, Point, Rect, SubPath, Vec2,
};
use crate::brush_room::Reshaping;
use crate::pattern::MaskScope;
use vectorcraft_color::BlendMode;

/// Optional hook that converts nodes the pure evaluation can't map (text) to outlines.
pub type Outliner<'a> = Option<&'a dyn Fn(&Node) -> Option<Node>>;

/// An outliner that receives the number of ancestor levels and whether the node supplies a clip region.
#[derive(Clone, Copy)]
pub struct DepthOutliner<'a> {
    outline: &'a dyn Fn(&Node, usize, bool) -> Option<Node>,
    level: usize,
    clipping: bool,
}

impl<'a> DepthOutliner<'a> {
    pub fn new(outline: &'a dyn Fn(&Node, usize, bool) -> Option<Node>) -> Self {
        Self { outline, level: 0, clipping: false }
    }
}

/// Distort Pattern Fills: the tiles pattern swatch `name` painted with placement `xf` lays over
/// `region`, made of its art as the last argument evaluates it (see
/// [`crate::PatternDef::instances_in_for_warp`]). `None` without such a swatch, and for a fill that
/// needs too many tiles, which stays a pattern fill.
pub type PatternTiles<'a> = &'a dyn Fn(&str, Affine, Rect, TileArt) -> Option<Vec<Node>>;

/// Evaluates an object of a pattern's tile where the pattern stores it: its strokes and geometry
/// effects baked into plain art, which the tile's placement then scales as the canvas does. `None`
/// when the evaluation's budget refuses the art.
pub type TileArt<'a> = &'a dyn Fn(&Node) -> Option<Node>;

/// The art a live object at a drawing level draws with its own effects (see [`Hooks::live_member`]).
pub type LiveMemberHook<'a> = &'a dyn Fn(&Node, usize) -> Option<Node>;

/// A value held while the members of an object are evaluated (see [`Hooks::enter_member`]).
pub type EnterMemberHook<'a> = &'a dyn Fn(&Node) -> Option<Box<dyn std::any::Any>>;

/// A value held while art that does not draw is evaluated (see [`Hooks::enter_hidden`]).
pub type EnterHiddenHook<'a> = &'a dyn Fn() -> Box<dyn std::any::Any>;

/// Whether the outline hooks draw an object on its plane already (see [`Hooks::on_plane`]).
pub type OnPlaneHook<'a> = &'a dyn Fn(&Node, bool) -> bool;

/// What live evaluation asks of the crates above this one (`vectorcraft-effects` supplies them).
#[derive(Clone, Copy, Default)]
pub struct Hooks<'a> {
    /// Type as its glyph outlines, a symbol instance as its art (see [`Outliner`]).
    pub outline: Outliner<'a>,
    /// Type in a clipping path as its glyph outlines alone, without shapes for its painted frame or
    /// path or for its strokes, which are no part of the region (without this hook, `outline`
    /// gives them).
    pub outline_clip: Outliner<'a>,
    /// Outline the node at its drawing depth when evaluating print artwork.
    pub outline_at_depth: Option<DepthOutliner<'a>>,
    /// The art being evaluated supplies clipping geometry, where symbol instances add nothing and
    /// a placed document gives its frame instead of its art.
    pub clipping: bool,
    /// Distort Appearance: a path's strokes and geometry effects baked into filled art, or a
    /// group's or layer's geometry effects, Pathfinder effects, fills and strokes into art its
    /// members make, whose own strokes are baked in turn (`None` when it has none to bake).
    pub appearance: Outliner<'a>,
    /// Distort Appearance for the pieces of type's glyph outlines: their geometry effects baked
    /// as [`Hooks::appearance`] bakes them, their strokes left as strokes, which then paint along
    /// the bent outlines at their own weight (#6644). `None` when a piece has nothing to bake, and
    /// without this hook nothing in type's outlines is baked.
    pub type_appearance: Outliner<'a>,
    /// Distort Appearance for a clipping path of any kind: bake geometry effects into the shape it
    /// clips to, whether or not it paints, and keep a path's fills and strokes.
    pub clip_appearance: Outliner<'a>,
    /// A live object that supplies a clip region in the art that [`expand_deep_hooks`] evaluates, as
    /// a path of that region with the object's own geometry effects and those in its source applied
    /// (`None` when it has none, and its art supplies the region). Groups and layers there that hold
    /// live art are given to it too, for the Pathfinder operations on them.
    pub clip_region: Outliner<'a>,
    /// Expand artwork and bake appearance only for visible envelope output.
    pub visible_appearance_only: bool,
    /// Leave the opacity mask of the live object itself and the masks of the art an envelope bends
    /// out of the evaluation: only the region the art clips to is needed, which they do not change.
    pub without_masks: bool,
    /// The art being evaluated is in a hidden object that [`Self::visible_appearance_only`] still
    /// evaluates for its geometry, such as a hidden clipping path: nothing in it paints.
    #[doc(hidden)]
    pub geometry_only: bool,
    /// Distort Pattern Fills: the tiles a pattern fill lays (see [`PatternTiles`]).
    pub pattern: Option<PatternTiles<'a>>,
    /// In a clipping path and in type's glyph outlines, the `appearance`, `pattern` and `outline_clip`
    /// hooks of painted art, which the linked opacity masks and the pattern tiles in them bend with.
    #[doc(hidden)]
    pub painted_hooks: Option<(Outliner<'a>, Option<PatternTiles<'a>>, Outliner<'a>)>,
    /// The document whose symbols' art counts toward the instance budget of a Repeat of their
    /// instances ([`crate::RepeatSpec::expand`]).
    pub symbols: Option<&'a crate::Document>,
    /// Charge generated nodes, or check cancellation with zero. After refusal, keep returning false.
    pub reserve: Option<&'a dyn Fn(usize) -> bool>,
    /// A clip group whose clipping path is type, as its glyph clip with the type's paint as
    /// separate art, before an envelope maps it (`None` to map the group as it is). Not called in
    /// a clipping path, where the group gives only its region.
    pub separate_clip: Outliner<'a>,
    /// Distort Appearance and Distort Pattern Fills: a clip group with its clipping path as the
    /// region it clips to and what that path paints as separate art, which then bends as other art
    /// does.
    pub separate_clip_paint: Outliner<'a>,
    /// Mark the groups that hold the copies of distorted Repeaters
    /// ([`crate::NodeExtras::repeater_copies`]).
    pub mark_repeater_copies: bool,
    /// Distort Pattern Fills: mark the clip groups that hold the tiles of a pattern fill outside
    /// opacity masks ([`crate::NodeExtras::pattern_tiles`]). A group has no overprint of its own,
    /// so that of an overprinting fill darkens what is under it ([`crate::overprint::darken_overprints`]).
    pub mark_pattern_tiles: bool,
    /// For [`expand_deep_hooks`] and [`expand_deep_mounted_hooks`]: whether the members of the group
    /// around the object knock each other out. Each live object then becomes one element of the group
    /// around it, as the canvas draws it: a blend object's group knocks out where its steps do, and
    /// the group of any other live object does not. `None` keeps the setting of a blend object, and
    /// gives the group of any other live object the one of [`group_knockout`].
    pub in_knockout: Option<bool>,
    /// A placed document's art evaluated in its file's coordinates, then placed.
    pub placed_art: Option<crate::placed_document::FileArtHook<'a>>,
    /// A placed document in the art an envelope bends whose file isn't read, or is shown by its saved
    /// preview, stays a placed document in the bent art instead of giving nothing or the image of
    /// that preview. It has no key, so no file read in the meantime is its file. In clipping paths and
    /// opacity masks it is given as elsewhere.
    pub keep_unread: bool,
    /// How finely distorted images are cut (`None`: [`crate::image_quad::Density::PAGE`]), for art
    /// that is drawn larger or smaller than it is.
    pub density: Option<crate::image_quad::Density>,
    /// An envelope gives each placed document in it as a clip group of its art, clipped to its frame
    /// ([`Node::with_framed_placed_art`]): Expand in a clipping path. Art that a clip group in the
    /// envelope clips adds nothing to the region, so it is given as elsewhere.
    pub frame_placed: bool,
    /// The art being evaluated is what a clip group clips, in Expand of an envelope that supplies a
    /// clipping region: a placed document gives its painted art instead of its frame, and type keeps
    /// its painted frame, also with [`Self::clipping`] set. Where the clip group is in an object that
    /// takes its members as shapes ([`crate::intertwine::MarkRaised`]), a placed document gives the
    /// shapes of its art, and type its glyphs.
    #[doc(hidden)]
    pub clipped_art: bool,
    /// A visible live object inside the art that [`expand_deep_hooks`] evaluates, as the plain art
    /// it draws with effects of its own (`None` when it has none). It is not asked for the object
    /// that call is given, whose effects stay with the caller, nor in a clipping path, nor for the
    /// live objects in the contents of an envelope, which the envelope evaluates as it bends them. It
    /// also gets the drawing level of the object, as [`Hooks::outline_at_depth`] counts it (0 without
    /// that hook).
    pub live_member: Option<LiveMemberHook<'a>>,
    /// Asked about each object that is or holds a live object inside the art that
    /// [`expand_deep_hooks`] evaluates, but not about the object that call is given or one that
    /// [`Self::live_member`] gives as art. What it returns is dropped once the object's members
    /// are evaluated.
    pub enter_member: Option<EnterMemberHook<'a>>,
    /// Does something take the members of this group or layer as shapes, as a compound shape does?
    /// While they are evaluated, the copies of raised members of the Intertwine groups in them are
    /// marked ([`crate::intertwine::MarkRaised`]), also in the contents of an envelope.
    pub takes_shapes: Option<fn(&Node) -> bool>,
    /// Asked when evaluation reaches art that does not draw: an object that draws nothing
    /// ([`Node::draws_nothing`]) outside a clipping path and a compound path, or an opacity mask
    /// that is disabled or masks such an object. What it
    /// returns is dropped once that art is evaluated.
    pub enter_hidden: Option<EnterHiddenHook<'a>>,
    /// Do the outline hooks give the art of this type or symbol instance in perspective as the page
    /// shows it: drawn on its plane ([`Node::projection`]) already, or of an object that draws without
    /// its perspective? The flag is set for art that supplies a clipping region. An envelope draws all
    /// other art on its plane before it bends it, and the art of every object without this hook.
    pub on_plane: Option<OnPlaneHook<'a>>,
    /// A path or compound path in flat art with the fills and strokes that their own effects make
    /// objects of (Transform effects that move patterns or scale strokes among them) as those objects,
    /// before an envelope draws it on its plane. `None` when it stays one object.
    pub item_pieces: Outliner<'a>,
    /// Distort Appearance: the group of [`Self::item_pieces`], drawn on the plane, with the geometry
    /// effects of the object baked into it. `None` when it has none to bake.
    pub piece_group_effects: Outliner<'a>,
    /// The anchors of art that a repeat or blend is about to copy, for a caller that evaluates more
    /// than the live objects in the copies, such as the symbol instances. Without this hook, the live
    /// objects alone are evaluated to count them ([`copy_anchors`]).
    pub copy_anchors: Option<&'a dyn Fn(&Node) -> usize>,
    /// Do the distorted images inside the art that [`expand_deep_hooks`] evaluates stay images, for
    /// a caller that takes shapes from paths and none from images? One that supplies a clipping
    /// region is expanded all the same.
    pub keep_distorted_images: bool,
}

impl Hooks<'_> {
    pub(super) fn child(self) -> Self {
        Self { outline_at_depth: self.outline_at_depth.map(|o| DepthOutliner { level: o.level + 1, ..o }), ..self }
    }

    /// The hooks for art that is part of a clipping path evaluated apart from its container, when
    /// `clipping` is set: type gives only its glyph outlines, clip groups only their region, strokes
    /// and pattern fills stay paint, symbol instances stay, and placed documents give their frames. The
    /// linked opacity masks that bend with that art are evaluated as painted art.
    pub fn in_clipping_path(self, clipping: bool) -> Self {
        if clipping { self.with_clipping(|_| true).keeping_paint() } else { self }
    }

    fn with_clipping(self, clipping: impl FnOnce(bool) -> bool) -> Self {
        let clipping = clipping(self.clipping);
        Self { outline_at_depth: self.outline_at_depth.map(|o| DepthOutliner { clipping, ..o }), clipping, ..self }
    }

    /// The hooks for a member of a container. A clipping path (`is_clip`) and everything in it
    /// supply a region, so strokes stay strokes and pattern fills stay paint there.
    fn member(self, is_clip: bool) -> Self {
        let hooks = self.child().with_clipping(|clipping| clipping || is_clip);
        if is_clip { Self { clipped_art: false, ..hooks.keeping_paint() } } else { hooks }
    }

    /// The hooks of a clipping path in place of those of painted art, which
    /// [`Self::painted_hooks`] keeps for the linked opacity masks in it.
    fn keeping_paint(self) -> Self {
        let painted = (self.appearance, self.pattern, self.outline_clip);
        Self { painted_hooks: self.painted_hooks.or(Some(painted)), appearance: self.clip_appearance, pattern: None, ..self }
    }

    /// The hooks for the art of a linked opacity mask, which is painted art also in a clipping path.
    fn mask_art(self) -> Self {
        Self { mark_pattern_tiles: false, keep_unread: false, keep_distorted_images: false, ..self.child().painted_art() }
    }

    /// The hooks for painted art, in a clipping path too: those that [`Self::painted_hooks`] keeps.
    fn painted_art(self) -> Self {
        let hooks = Self { frame_placed: false, clipped_art: false, ..self.with_clipping(|_| false) };
        let Some((appearance, pattern, outline_clip)) = hooks.painted_hooks else { return hooks };
        Self { appearance, pattern, outline_clip, painted_hooks: None, ..hooks }
    }

    /// Is `n` left unevaluated because it does not draw ([`Self::visible_appearance_only`])? The art
    /// of a template layer in a clipping path does not draw, but it adds to the region.
    pub(super) fn skips(&self, n: &Node) -> bool {
        self.visible_appearance_only && (!n.visible || (n.is_template() && !self.clipping))
    }

    /// What [`Self::enter_hidden`] returns for `n` when it does not draw. A hidden clipping path
    /// still shapes the art it clips.
    fn enter_if_hidden(&self, n: &Node) -> Option<Box<dyn std::any::Any>> {
        (!self.clipping && n.draws_nothing()).then_some(self.enter_hidden).flatten().map(|enter| enter())
    }

    /// Mark the copies of raised members while the members of `n` are evaluated, when
    /// [`Self::takes_shapes`] says so.
    fn mark_raised_in(&self, n: &Node) -> Option<crate::intertwine::MarkRaised> {
        self.takes_shapes.is_some_and(|takes| takes(n)).then(crate::intertwine::MarkRaised::enter)
    }

    /// The hooks for the members of `n`. A hidden contour of a compound path still shapes it.
    fn members_of(self, n: &Node) -> Self {
        if matches!(n.kind, NodeKind::Compound { .. }) { Self { enter_hidden: None, ..self } } else { self }
    }

    fn outline_node(self, n: &Node) -> Option<Node> {
        match self.outline_at_depth {
            Some(o) => (o.outline)(n, o.level, o.clipping),
            None => {
                let region = self.clipping && (!self.clipped_art || crate::intertwine::MarkRaised::on());
                let clip = self.outline_clip.filter(|_| region && matches!(n.kind, NodeKind::Text(_)));
                clip.or(self.outline).and_then(|h| h(n))
            }
        }
    }
}

impl<'a> From<Outliner<'a>> for Hooks<'a> {
    fn from(outline: Outliner<'a>) -> Self {
        Self { outline, ..Default::default() }
    }
}

/// The affine map that best matches `f` near `p` (finite differences with step `eps`).
pub fn affine_near(f: &dyn Fn(Point) -> Point, p: Point, eps: f64) -> Affine {
    let o = f(p);
    let ex = (f(p + Vec2::new(eps, 0.0)) - f(p - Vec2::new(eps, 0.0))) / (2.0 * eps);
    let ey = (f(p + Vec2::new(0.0, eps)) - f(p - Vec2::new(0.0, eps))) / (2.0 * eps);
    let lin = Affine::new([ex.x, ex.y, ey.x, ey.y, 0.0, 0.0]);
    Affine::translate(o.to_vec2()) * lin * Affine::translate(-p.to_vec2())
}

/// The affine map that a gradient placed at `p` in art with the box `art` follows through the projection
/// `h`: the derivative of `h` at `p`. At or past the horizon, where `h` has no place for `p`, it is the
/// derivative at the center of `art`, or at the corner of `art` farthest in front of the horizon when
/// that center is past the horizon too. When all of `art` is past the horizon, the map is the
/// identity and the gradient stays where it is. `art` is called only when `h` has no place for `p`.
pub fn affine_in_front(h: &Homography, p: Point, art: impl FnOnce() -> Option<Rect>) -> Affine {
    let in_art = || {
        let b = art()?;
        h.affine_at(b.center()).or_else(|| {
            let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(Point::from);
            // How far in front of the horizon a point is: `h` divides its place by this.
            let [g, k, l] = h.0[2];
            let depth = |q: Point| g * q.x + k * q.y + l;
            let maps = corners.into_iter().filter_map(|q| Some((depth(q), h.affine_at(q)?)));
            maps.max_by(|(a, _), (b, _)| a.total_cmp(b)).map(|(_, map)| map)
        })
    };
    h.affine_at(p).or_else(in_art).unwrap_or(Affine::IDENTITY)
}

/// How deep hooks may nest art inside art (symbols in symbols, envelopes in envelopes) before
/// the rest is left as it is: a file can make a symbol contain itself.
pub const MAX_HOOK_DEPTH: u32 = 16;

/// The perspective plane that flat art of type or a symbol instance is drawn on before an envelope
/// bends it.
#[derive(Clone, Copy)]
pub(super) struct Plane {
    /// From the flat art to the page, through the planes of the instances around it too.
    map: Homography,
    /// Longest piece a segment of the flat art is cut into before mapping.
    piece: f64,
}

#[cfg(test)]
std::thread_local! {
    /// How many paths planes have cut and mapped on this thread ([`Plane::move_shape`]).
    static CUT_ON_PLANE: Cell<usize> = const { Cell::new(0) };
}

impl Plane {
    /// The plane `own` of an object whose flat art is `art`, inside art on the plane `around`. An
    /// object whose two maps do not make one together keeps its own.
    fn of(own: Homography, art: &Node, around: Option<Self>) -> Self {
        let map = around.and_then(|p| p.map.checked_then_after(&own)).and_then(|map| Homography::from_array(map.to_array())).unwrap_or(own);
        Self { map, piece: art.geometric_bounds().map_or(1.0, |b| (b.width().max(b.height()) / 64.0).max(0.25)) }
    }

    /// Mark `n`, flat art on this plane, as such ([`crate::NodeExtras::flat_of`]), for a group on the page.
    fn mark(&self, n: &mut Node) {
        let map = n.extras().flat_of.as_deref().map_or(self.map, |own| Self::of(*own, n, Some(*self)).map);
        n.extras_mut().flat_of = Some(Box::new(map));
    }

    /// Where the plane has `p`. A point past its horizon stays where it is.
    fn at(&self, p: Point) -> Point {
        self.map.apply(p).unwrap_or(p)
    }

    /// Where the plane has the triangle `t`, whose sides stay straight. `None` with a corner past the
    /// horizon.
    fn triangle(&self, t: [Point; 3]) -> Option<[Point; 3]> {
        let [a, b, c] = t.map(|p| self.map.apply(p));
        Some([a?, b?, c?])
    }

    /// `n` drawn on this plane, without its opacity mask, when it is a path, compound path, gradient
    /// mesh or image. `None` for an object that is drawn by drawing its members or its art. A gradient
    /// that `n` fits to its box fits the box of what it becomes, turned as the plane turns it, so it
    /// goes with the art through effects and envelopes.
    fn draw(&self, n: &Node) -> Option<Node> {
        if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Mesh(_) | NodeKind::Image(_)) {
            return None;
        }
        let mut out = n.clone();
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            out.pin_gradients();
            // Measured at most once, for all the points past the horizon.
            let bounds = std::cell::LazyCell::new(|| n.geometric_bounds());
            out.appearance.warp_gradients(&|p| affine_in_front(&self.map, p, || *bounds));
            out.appearance.refit_gradients_of(&n.appearance);
        }
        self.move_shape(&mut out);
        Some(out)
    }

    /// Draw the shape of `n` on this plane: its path or those of its contours, its points or its corners.
    fn move_shape(&self, n: &mut Node) {
        match &mut n.kind {
            NodeKind::Path { path, live, .. } => {
                #[cfg(test)]
                CUT_ON_PLANE.set(CUT_ON_PLANE.get() + 1);
                *path = map_nonlinear(path, self.piece, |p| self.at(p));
                *live = None;
            }
            NodeKind::Compound { children, .. } => children.iter_mut().for_each(|c| self.move_shape(Arc::make_mut(c))),
            NodeKind::Mesh(m) => m.map(&|p| self.at(p)),
            // An image with a corner past the horizon keeps its place.
            NodeKind::Image(_) => {
                if let Some([Some(a), Some(b), Some(c), Some(d)]) = n.image_corners().map(|q| q.map(|p| self.map.apply(p))) {
                    let _ = n.set_image_corners([a, b, c, d]);
                }
            }
            _ => {}
        }
    }

    /// Draw `n`, a path, a compound path or a group of them, on this plane.
    fn draw_pieces(&self, n: &mut Node) {
        if let Some(drawn) = self.draw(n) {
            *n = drawn;
        } else {
            n.children_mut().into_iter().flatten().for_each(|c| self.draw_pieces(Arc::make_mut(c)));
        }
    }

    /// Clip group `n`, flat art on this plane, as a group on the page: its clipping path, or the pieces
    /// that is made of ([`crate::NodeExtras::clip_pieces`]), drawn on the plane, so that geometry
    /// effects reshape its region and its paint alike, and the art it clips still flat ([`Self::mark`]).
    fn with_drawn_clip(&self, n: &Node) -> Node {
        let clip = n.clipping_path_index();
        let mut out = n.clone();
        for (index, c) in out.children_mut().into_iter().flatten().enumerate() {
            let c = Arc::make_mut(c);
            if clip == Some(index) && Self::draws_clip(c) { self.draw_pieces(c) } else { self.mark(c) }
        }
        out
    }

    /// Does [`Self::with_drawn_clip`] draw `clip`, the clipping path of its group, instead of marking it?
    fn draws_clip(clip: &Node) -> bool {
        matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || clip.extras().clip_pieces
    }

    /// What `n`, a path or compound path, takes from a budget that counts anchors once
    /// [`Self::move_shape`] has cut it: its objects and the anchors of its paths. 0 for other objects,
    /// which have no path to cut.
    fn shape_cost(&self, n: &Node) -> usize {
        match &n.kind {
            NodeKind::Path { path, .. } => nonlinear_anchors(path, self.piece).saturating_add(1),
            NodeKind::Compound { children, .. } => children.iter().map(|c| self.shape_cost(c)).fold(1, usize::saturating_add),
            _ => 0,
        }
    }

    /// [`Self::shape_cost`] of the paths that [`Self::draw_pieces`] makes of `n`, with the groups that
    /// hold them.
    fn piece_cost(&self, n: &Node) -> usize {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            return self.shape_cost(n);
        }
        n.children().map_or(0, |members| members.iter().map(|c| self.piece_cost(c)).fold(1, usize::saturating_add))
    }

    /// [`Self::piece_cost`] of the clipping path that [`Self::with_drawn_clip`] makes for `n`, with the
    /// clip group itself. 0 when it draws none.
    fn clip_cost(&self, n: &Node) -> usize {
        n.clipping_path().filter(|c| Self::draws_clip(c)).map_or(0, |c| self.piece_cost(c).saturating_add(1))
    }
}

/// How an envelope pushes art through its point map.
#[derive(Clone, Copy)]
pub(super) struct Warper<'a> {
    pub(super) f: &'a dyn Fn(Point) -> Point,
    /// Longest piece a segment is cut into before mapping.
    pub(super) piece: f64,
    /// Finite-difference step for the local affine maps gradients follow.
    pub(super) eps: f64,
    /// Rows and columns of the pieces an image is cut into.
    pub(super) cells: usize,
    /// The corners of the triangle that clips the image piece ([`warp_piece_corners`]) whose art is
    /// being mapped, before the bend: an image in it is cut only where it reaches into the box of the
    /// triangle in its pixels. They are where the art is: flat with [`Self::plane`], else on the page.
    /// `None` also when an effect between the clip and the art can show more of it.
    pub(super) shown: Option<[Point; 3]>,
    pub(super) hooks: Hooks<'a>,
    pub(super) options: EnvelopeOptions,
    /// How many hooks the art being mapped came through.
    pub(super) depth: u32,
    /// Are groups marked as type's glyph outlines ([`crate::NodeExtras::type_outlines`]) in the art
    /// being mapped type that live evaluation outlined: the type of the envelope's contents, of a
    /// live object in them, such as an envelope inside the envelope, or of a group or layer whose
    /// appearance [`Hooks::appearance`] baked? Their strokes then paint along the bent outlines at
    /// their own weight (#6644). Groups so marked in the contents as they are, art an earlier
    /// Expand made of type, are plain art.
    pub(super) type_outlines: bool,
    /// Reservations made by the expansion or hook whose result the envelope is mapping.
    pub(super) prepaid: Option<&'a Cell<usize>>,
    /// Retain hidden source geometry without generating its artwork.
    pub(super) hidden: bool,
    /// Which opacity masks bend with the art they mask.
    pub(super) scope: MaskScope,
    /// Does the object being mapped stand for an instance whose symbol was put in
    /// [`BENDING_SYMBOLS`] last? Its opacity mask is the instance's own, not art of the symbol.
    pub(super) stands_for_instance: bool,
    /// What the art being mapped has to do with the tiles of a pattern fill.
    pub(super) tiles: Tiles,
    /// Is the art being mapped a member of a knockout group in the envelope's contents?
    pub(super) knocks_out: bool,
    /// The plane the art being mapped is drawn on first. `None` for art that is on the page.
    pub(super) plane: Option<Plane>,
    /// The plane of the opacity mask of the object being mapped, when the mask bends with it. The mask
    /// of type or a symbol instance is outside the plane of its art.
    pub(super) mask_plane: Option<Plane>,
    /// The plane of the masks of the object's members, when the members are on the page.
    pub(super) member_mask_plane: Option<Plane>,
    /// Is the art being mapped what [`Hooks::appearance`] made of an object? The effects left on its
    /// group, such as a Pathfinder effect that combines the faces of a solid, apply to the bent art.
    pub(super) baked: bool,
}

/// How far Distort Pattern Fills is with the art being mapped: it evaluates a tile's art where the
/// pattern stores it, places the tiles and bends them.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tiles {
    /// The art is not in a tile, or bends as it is evaluated.
    None,
    /// Art of a tile that this places: it is evaluated and not bent ([`Warper::tile_art`]).
    Evaluate(Affine),
    /// The group of [`pattern_art`], whose clip groups hold the tiles.
    Around,
    /// Art of a placed tile, which bends. What its evaluation left live, past [`MAX_HOOK_DEPTH`],
    /// stays live.
    Bend,
}

impl Tiles {
    /// What places the tile whose art is evaluated.
    fn evaluated(self) -> Option<Affine> {
        if let Self::Evaluate(placed) = self { Some(placed) } else { None }
    }

    /// For the opacity mask of an object this is for.
    fn mask(self) -> Self {
        if self == Self::Around { Self::None } else { self }
    }

    /// For member `n` of a container this is for.
    fn member(self, n: &Node) -> Self {
        match self {
            Self::Around if matches!(n.kind, NodeKind::Group { .. }) => Self::Bend,
            Self::Around => Self::None,
            tiles => tiles,
        }
    }
}

impl<'a> Warper<'a> {
    /// Object `art` of a pattern's tile evaluated where the pattern stores it, for tiles placed by
    /// `placed` ([`TileArt`]). Its opacity masks are evaluated with it, unlinked ones included, as
    /// the tile's placement moves them all. Type keeps its strokes as strokes, whose weight the
    /// placement scales, unless it stretches or slants them. In a bounded expansion, and in one of
    /// only what shows ([`Hooks::skips`]), a hidden `art` isn't evaluated, as the hidden members of a
    /// group aren't.
    fn tile_art(&self, art: &Node, placed: Affine) -> Option<Node> {
        let appearance = self.hooks.painted_hooks.map_or(self.hooks.appearance, |(appearance, _, _)| appearance);
        let options = EnvelopeOptions { distort_linear_gradients: false, distort_pattern_fills: false, ..self.options };
        let hooks = Hooks { appearance, ..self.hooks };
        let (scope, tiles) = (MaskScope::TILE, Tiles::Evaluate(placed));
        let hidden = self.hidden || hooks.skips(art) || (hooks.reserve.is_some() && !art.visible);
        // The art is flat where the pattern stores it, on none of the planes of the object it fills.
        let tile = Warper { knocks_out: false, plane: None, mask_plane: None, member_mask_plane: None, ..*self };
        map_node(art, &Warper { shown: None, hooks, options, type_outlines: false, prepaid: None, hidden, scope, tiles, ..tile })
    }

    /// This warper one hook deeper (`None` past [`MAX_HOOK_DEPTH`]).
    fn deeper(&self) -> Option<Self> {
        (self.depth < MAX_HOOK_DEPTH).then_some(Self { depth: self.depth + 1, ..*self })
    }

    /// This warper for art that [`Self::plane`] has drawn on the page, whose members' masks are still
    /// flat, without the flat triangle of [`Self::shown`].
    fn on_page(&self) -> Self {
        Self { plane: None, member_mask_plane: self.plane, shown: None, ..*self }
    }

    /// This warper for art that its hooks skip ([`Hooks::skips`]). A hidden contour retains its effects,
    /// and a hidden clipping path still bakes its geometry effects. The art in a hidden clipping path that
    /// cannot clip stays unevaluated, as in a visible one.
    #[inline(never)]
    fn for_hidden_art(&self) -> Box<Self> {
        let clipping = self.hooks.clipping;
        let hooks = Hooks {
            appearance: self.hooks.appearance.filter(|_| clipping),
            type_appearance: None,
            painted_hooks: None,
            visible_appearance_only: clipping,
            geometry_only: true,
            ..self.hooks
        };
        Box::new(Self { hooks, ..*self })
    }

    /// This warper for a clip group in a clipping path whose placed documents are frames already
    /// ([`Hooks::frame_placed`]).
    #[inline(never)]
    fn for_clipped_region(&self) -> Box<Self> {
        Box::new(Self { hooks: Hooks { frame_placed: false, clipped_art: true, ..self.hooks }, ..*self })
    }

    /// This warper for `n` and the art generated from it, which bends in the scope of `n`.
    #[inline(never)]
    fn inside(&self, n: &Node) -> Box<Self> {
        Box::new(Self { scope: self.scope.at(n), baked: false, ..*self })
    }

    /// This warper for member `c` of `n`, whose members have `hooks`. `clips`: whether `c` is the clipping
    /// path of `n`, when `n` has one.
    #[inline(never)]
    fn for_member(&self, n: &Node, c: &Node, hooks: &Hooks<'a>, clips: Option<bool>) -> Box<Self> {
        let mut hooks = hooks.members_of(n).member(clips == Some(true));
        hooks.clipped_art |= clips == Some(false) && hooks.clipping && crate::intertwine::MarkRaised::on();
        let tiles = self.tiles.member(c);
        // The strokes left in the type outlines of a placed tile are type's: evaluating the
        // tile baked the strokes of outlines that are plain art.
        let type_outlines = self.type_outlines || tiles == Tiles::Bend;
        // The masks in a tile, unlinked ones too, were placed with it and bend with it.
        let scope = if tiles == Tiles::Bend { MaskScope::TILE } else { self.scope };
        // The members of what stands for an instance are art of its symbol.
        Box::new(Self { hooks, tiles, type_outlines, scope, stands_for_instance: false, ..*self })
    }

    /// The hook that bakes the appearance of painted art before it bends: [`Hooks::type_appearance`],
    /// which leaves strokes as strokes, in an envelope that keeps the weight of its strokes
    /// ([`EnvelopeOptions::keep_stroke_weight`]), else [`Hooks::appearance`]. The art of a pattern's
    /// tile, whose strokes scale with the tile, has the latter.
    fn bake_appearance(&self) -> Outliner<'_> {
        let keeps = self.keeps_strokes() && !self.hooks.clipping;
        if keeps { self.hooks.type_appearance.or(self.hooks.appearance) } else { self.hooks.appearance }
    }

    /// Do strokes keep their weight in the art that this bends? Those of a pattern's tile don't.
    fn keeps_strokes(&self) -> bool {
        self.options.keep_stroke_weight && matches!(self.tiles, Tiles::None | Tiles::Around)
    }

    /// Does the clipping path of clip group `n` draw a stroke or pattern fill that bends with the
    /// art? In a clipping path, `n` gives only its region and paints nothing.
    fn clip_paint_bends(&self, n: &Node) -> bool {
        let strokes = self.options.distort_appearance && !self.keeps_strokes() && self.hooks.appearance.is_some();
        let patterns = self.options.patterns() && self.hooks.pattern.is_some();
        if !(strokes || patterns) || self.hooks.clipping || !n.clips() {
            return false;
        }
        let bends = |i: &AppearanceItem| match i {
            AppearanceItem::Fill(f) => patterns && f.visible && matches!(f.paint, Paint::Pattern { .. }),
            AppearanceItem::Stroke(s) => strokes && s.visible && !s.paint.is_none() && s.width > 0.0 && s.brush.is_none(),
        };
        n.clipping_path().filter(|clip| clip.visible).is_some_and(|clip| match &clip.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => clip.appearance.items.iter().any(bends),
            NodeKind::Group { clip: false, .. } if clip.extras().clip_pieces => {
                let mut any = false;
                clip.walk(&mut |piece| any |= piece.appearance.items.iter().any(bends));
                any
            }
            _ => false,
        })
    }

    #[inline(never)]
    fn map_generated(&self, node: &Node, before: usize) -> Option<Node> {
        // Remapping nodes already charged by their producer should use those reservations.
        // Keep that credit local to this output so a later sibling pays for its own work.
        let reserved = before - PlacementBudget::left();
        let prepaid = if PlacementBudget::active() {
            let count = placement_size(node);
            // Hooks without a producer reservation still have to pay for the art they
            // already returned, including when its mapping or a later sibling refuses.
            let uncharged = count.saturating_sub(reserved);
            if !PlacementBudget::charge_generated(uncharged) {
                return None;
            }
            count
        } else {
            0
        };
        let prepaid = Cell::new(prepaid);
        RepeaterWork::generated(node);
        map_node(node, &Warper { prepaid: Some(&prepaid), ..*self })
    }

    /// Map `separated`, clip group `n` with what its clipping path paints as separate art. That art
    /// has copies of the clipping path's opacity mask, and the mask can hold clip groups like `n`, so
    /// the copies count against [`MAX_GENERATED`] before they are mapped. The placement budget pays
    /// for each copy when it is mapped.
    fn map_separated(&self, n: &Node, separated: &Node) -> Option<Node> {
        let copies = separated.count_with_masks().saturating_sub(n.count_with_masks());
        if Generating::charge_unplaced(copies) { map_node(separated, self) } else { None }
    }

    /// Map clip group `n` with the paint of its clipping path as separate art, that path drawn on
    /// [`Self::plane`] first. The inner `None` is a refusal, and the outer one means that
    /// [`Hooks::separate_clip_paint`] keeps the group as it is: all of it is then still flat, and the
    /// effects of the group run before the plane draws it.
    #[inline(never)]
    fn map_clip_paint(&self, n: &Node) -> Option<Option<Node>> {
        if !self.has_plane_room(|plane| plane.clip_cost(n), self.prepaid_left()) {
            return Some(None);
        }
        let drawn = self.plane.map(|plane| (plane.with_drawn_clip(n), self.on_page()));
        let (n, w) = drawn.as_ref().map_or((n, self), |(n, w)| (n, w));
        let separated = w.hooks.separate_clip_paint.and_then(|h| h(n))?;
        Some(w.map_separated(n, &separated))
    }

    /// Reserve `count` of the placement budget, from the prepaid reservations first.
    fn reserve(&self, count: usize) -> bool {
        let prepaid = self.prepaid.map_or(0, |prepaid| {
            let used = prepaid.get().min(count);
            prepaid.set(prepaid.get() - used);
            used
        });
        prepaid == count || PlacementBudget::reserve(count - prepaid)
    }

    /// Is there room for the `cost`, objects and anchors, of the paths that [`Self::plane`] is about to
    /// make, in a placement budget that counts anchors? `reserved` is already paid for. The budget
    /// refuses paths that do not fit before they are made, and takes nothing here: mapping the paths
    /// reserves them.
    fn has_plane_room(&self, cost: impl FnOnce(&Plane) -> usize, reserved: usize) -> bool {
        let Some(plane) = self.plane.as_ref().filter(|_| placement_counts_anchors()) else { return true };
        let fits = cost(plane) <= PlacementBudget::left().saturating_add(reserved);
        if !fits {
            PlacementBudget::refuse();
        }
        fits
    }

    /// What is left of [`Self::prepaid`].
    fn prepaid_left(&self) -> usize {
        self.prepaid.map_or(0, Cell::get)
    }
}

/// `to` (art standing in for `from`: its outlines, its art) with `from`'s name, visibility,
/// transparency, opacity mask, marks of a graph's copy of a design and of a clipping path, and the
/// effects that go on its pieces ([`dress_pieces`]).
fn carry_look(from: &Node, mut to: Node) -> Node {
    to.name = from.name.clone();
    to.visible = from.visible;
    to.opacity = from.opacity;
    to.blend = from.blend;
    to.isolate = from.isolate;
    to.knockout = from.knockout;
    to.knockout_shape = from.knockout_shape;
    to.extras_mut().mask = from.extras().mask.clone();
    to.extras_mut().design_mask_link = from.extras().design_mask_link;
    if from.extras().clip_type_paint {
        to.extras_mut().clip_type_paint = true;
    }
    if from.extras().graph_design_art {
        to.extras_mut().graph_design_art = true;
    }
    if from.is_clipping_path() {
        to.set_clipping_path(true);
    }
    dress_pieces(from, &mut to);
    to
}

/// `art`, what an envelope bends in place of `from`, with the look of `from` ([`carry_look`]) and its
/// attributes ([`Node::stand_in_for`]). When `from` is type and `art` the group of its outlines, it is
/// marked ([`mark_bent_type`]), but not in a clipping path, which clips by flat outlines. Type can also
/// be one path already, with the 3D effects of its own fills and strokes.
fn art_to_bend(from: &Node, art: Node, clipping: bool) -> Node {
    let mut art = carry_look(from, art);
    art.stand_in_for(from);
    let outlines = matches!(from.kind, NodeKind::Text(_)) && matches!(art.kind, NodeKind::Group { .. });
    if outlines && !clipping { mark_bent_type(from, art) } else { art }
}

/// `outlines`, the group of the outlines of type `from`, marked as such, with the outlines that the
/// type's own fills and strokes paint and its painted frame marked too
/// ([`crate::NodeExtras::bent_type`]). The frame comes first, then the outline of the fills and
/// strokes below the characters. That of those above them comes last.
fn mark_bent_type(from: &Node, mut outlines: Node) -> Node {
    let (below, above) = from.appearance.split_contents();
    let own_paint = usize::from(!below.is_empty()) + usize::from(!above.is_empty());
    outlines.extras_mut().bent_type = Some(crate::BentType::Outlines { own_paint });
    let children = outlines.children().map(Vec::as_slice).unwrap_or_default();
    let frame = from.type_path_shape();
    let framed = frame.as_ref().and_then(Node::path_data).is_some_and(|path| children.first().and_then(|c| c.path_data()) == Some(path));
    let paints = |i: usize, items: &[AppearanceItem]| children.get(i).is_some_and(|c| paints_as(c, items));
    let first = Some(usize::from(framed)).filter(|i| paints(*i, below));
    let last = children.len().checked_sub(1).filter(|i| paints(*i, above));
    for (i, c) in outlines.children_mut().into_iter().flatten().enumerate() {
        let mark = if framed && i == 0 {
            crate::BentType::Frame
        } else if first == Some(i) || last == Some(i) {
            crate::BentType::OwnPaint
        } else {
            continue;
        };
        Arc::make_mut(c).extras_mut().bent_type = Some(mark);
    }
    outlines
}

/// Is `piece` a path with the paints of `items`, a type's own fills and strokes? Its gradients can be
/// placed where those of `items` are not.
fn paints_as(piece: &Node, items: &[AppearanceItem]) -> bool {
    let painted = &piece.appearance.items;
    let same = |a: &AppearanceItem, b: &AppearanceItem| {
        let paint = a.paint() == b.paint() || matches!((a.paint(), b.paint()), (Paint::Gradient(_), Paint::Gradient(_)));
        paint && a.is_fill() == b.is_fill() && a.visible() == b.visible() && a.opacity() == b.opacity()
    };
    !items.is_empty() && piece.path_data().is_some() && painted.len() == items.len() && painted.iter().zip(items).all(|(a, b)| same(a, b))
}

/// Give `to`, the group of the flat pieces of `from`, the effects of `from`: all of them with a
/// visible 3D effect on `from` itself, otherwise the ones that go on its art. A Pathfinder effect
/// never combines the flat pieces. With a 3D effect only on a fill or stroke of `from`, each piece
/// that carries it builds faces of its own, and the visible Pathfinder effects of `from` go on
/// those pieces and combine the faces of each.
pub fn dress_pieces(from: &Node, to: &mut Node) {
    to.take_effects_on_pieces(from);
    if from.runs_pathfinder(None) && to.appearance.effects.len() < from.appearance.effects.len() {
        let combining: Vec<crate::Effect> = from.appearance.effects.iter().filter(|e| !e.goes_on_art()).cloned().collect();
        combine_item_faces(to, &combining);
    }
}

/// Put `effects` on each path and compound path in `n` that has a visible 3D effect on a visible
/// fill or stroke. The art of inline graphics and of pattern tiles (clip groups) keeps its own effects.
fn combine_item_faces(n: &mut Node, effects: &[crate::Effect]) {
    if n.clips() || n.extras().inline_art {
        return;
    }
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        if n.runs_pathfinder(None) {
            n.appearance.effects.extend_from_slice(effects);
        }
        return;
    }
    for c in n.children_mut().into_iter().flatten() {
        combine_item_faces(Arc::make_mut(c), effects);
    }
}

/// The plain art of `n`, a live object or placed document that an envelope bends
/// ([`expanded_group_hooks`]), with `n`'s attributes ([`Node::stand_in_for`]) and `n`'s own effects
/// that go on its pieces ([`Node::add_effects_on_pieces`]), which apply as those of type and symbol
/// instances do ([`carry_look`]). They follow the distortion effects that a Repeater's group keeps from its
/// boundary. The crossed box that Outline mode shows for a placed document draws flat, so its 3D
/// effects are left out there ([`crate::placed_document::Crossed`]). In a clipping path they reshape
/// the region it clips to, and the frame that a placed document clips by has them already.
fn expanded_member(n: &Node, hooks: Hooks) -> Node {
    let mut group = expanded_group_hooks(n, hooks);
    let framed = hooks.clipping && matches!(n.kind, NodeKind::PlacedDocument(_));
    if !framed && !n.appearance.effects.is_empty() {
        group.add_effects_on_pieces(n);
        if matches!(n.kind, NodeKind::PlacedDocument(_)) && crate::placed_document::crossed() {
            group.appearance.effects.retain(|e| !e.id.starts_with("threeD."));
        }
    }
    group.stand_in_for(n);
    group
}

/// The marked glyph outlines of type in some art and in the art of the symbols it shows, by the ids
/// of the document they come from. An id names one object only within its own document, so each
/// placed document has its own.
#[derive(Default)]
struct OutlineMarks {
    /// The ids of the groups marked as type's glyph outlines.
    stored: HashSet<NodeId>,
    /// The ids of the type.
    live: HashSet<NodeId>,
    /// The marks in the art of each placed document, by the id of the object that places it.
    placed: HashMap<NodeId, Rc<OutlineMarks>>,
    /// All of these together, when there are placed documents, for the art of an object without an
    /// id, such as a step of a blend: nothing tells which document it came from.
    generated: Option<Rc<OutlineMarks>>,
}

/// A placed document, under the key it has in the document that shows it, and its file's resources.
type InFile<'a> = Option<(&'a crate::PlacedDocument, &'a crate::Document)>;

impl OutlineMarks {
    /// The marks in `n`, art of `doc` or of the file `within` that `doc` shows. `files` has those of
    /// the placed documents read already, by their keys, and none for one that is being read.
    fn of(n: &Node, doc: Option<&crate::Document>, within: InFile, files: &mut HashMap<String, Rc<Self>>) -> Self {
        let mut marks = Self::default();
        marks.add(n, doc, within, &mut HashSet::new(), files);
        marks.stored.retain(|id| !marks.live.contains(id));
        if !marks.placed.is_empty() {
            let mut all = Self { stored: marks.stored.clone(), placed: marks.placed.clone(), ..Self::default() };
            for file in marks.placed.values() {
                all.stored.extend(&file.stored);
                for (id, inner) in &file.placed {
                    all.placed.entry(*id).or_insert_with(|| Rc::clone(inner));
                }
            }
            // An id that is type's in one of them keeps the mark, so that its strokes keep their weight.
            let typed = |id: &NodeId| marks.live.contains(id) || marks.placed.values().any(|file| file.live.contains(id));
            all.stored.retain(|id| !typed(id));
            marks.generated = Some(Rc::new(all));
        }
        marks
    }

    /// Add those in `n` and in the symbols it shows. `seen` has the names of the symbols added.
    fn add(&mut self, n: &Node, doc: Option<&crate::Document>, within: InFile, seen: &mut HashSet<String>, files: &mut HashMap<String, Rc<Self>>) {
        let (mut instances, mut placed) = (vec![], vec![]);
        crate::swatches::walk_with_masks(n, &mut |c| match &c.kind {
            NodeKind::Text(_) => {
                self.live.insert(c.id);
            }
            NodeKind::SymbolInstance { symbol, .. } => instances.push(symbol.clone()),
            NodeKind::PlacedDocument(p) => placed.push((c.id, within.map_or_else(|| (**p).clone(), |(outer, _)| p.within(outer, doc)))),
            _ if c.extras().type_outlines => {
                self.stored.insert(c.id);
            }
            _ => {}
        });
        let symbols = within.map(|(_, file)| file).or(doc);
        for name in instances {
            if let Some(symbol) = symbols.and_then(|d| d.symbols.iter().find(|s| s.name == name))
                && seen.insert(name)
            {
                self.add(&symbol.art, doc, within, seen, files);
            }
        }
        for (id, p) in placed {
            let marks = match files.get(&p.key) {
                Some(marks) => Rc::clone(marks),
                None => {
                    let (Some(read), _) = p.art_read(doc) else { continue };
                    files.insert(p.key.clone(), Rc::default());
                    // Art that the document shows in place of the file's names the document's symbols.
                    let made = doc.and_then(|d| d.baked_placed_art(&p.key)).or_else(|| read.replaced_art());
                    let marks = Rc::new(match made {
                        Some(art) => Self::of(art, doc, None, files),
                        None => Self::of(&read.art, doc, Some((&p, &read.doc)), files),
                    });
                    files.insert(p.key.clone(), Rc::clone(&marks));
                    marks
                }
            };
            if !(marks.is_empty() && marks.live.is_empty()) {
                self.placed.insert(id, marks);
            }
        }
    }

    /// Are there no marked outlines?
    fn is_empty(&self) -> bool {
        self.stored.is_empty() && self.placed.values().all(|file| file.is_empty())
    }

    /// Take the marks off the groups in `art` that had them. `placed` is the id of the object whose
    /// placed document has these marks, when `art` is directly in the group of its art: the root of
    /// the file's art has that id as well.
    fn remove_from(&self, art: &mut Node, placed: Option<NodeId>) {
        let (marks, placed) = match self.placed.get(&art.id) {
            Some(file) if placed != Some(art.id) => (&**file, Some(art.id)),
            _ => (self.generated.as_deref().filter(|_| art.id == NodeId(0)).unwrap_or(self), None),
        };
        if art.extras().type_outlines && marks.stored.contains(&art.id) {
            art.extras_mut().type_outlines = false;
        }
        if let Some(mask) = art.extras_if_any().and_then(|e| e.mask.as_mut()) {
            // The mask of a placed document is art of the document that places it.
            self.remove_from(Arc::make_mut(&mut mask.art), None);
        }
        for c in art.children_mut().into_iter().flatten() {
            marks.remove_from(Arc::make_mut(c), placed);
        }
    }
}

/// Take the mark of type's glyph outlines ([`crate::NodeExtras::type_outlines`]) off the groups in
/// `art`, made of group, layer, symbol instance or placed document `n`, that marked groups in `n`
/// became, or those in the art of the symbols and placed documents it shows: an earlier Expand made
/// those of type. The outlines that making `art` gave live type keep theirs.
fn unmark_stored_outlines(n: &Node, symbols: Option<&crate::Document>, art: &mut Node) {
    let marks = OutlineMarks::of(n, symbols, None, &mut HashMap::new());
    if !marks.is_empty() {
        marks.remove_from(art, None);
    }
}

/// `n` with the knockout that [`group_knockout`] gives it: `n` itself when that is its own.
#[inline(never)]
fn with_group_knockout(n: &Node, enclosing: bool) -> std::borrow::Cow<'_, Node> {
    let knockout = group_knockout(n, enclosing);
    if knockout == n.knockout { std::borrow::Cow::Borrowed(n) } else { std::borrow::Cow::Owned(Node { knockout, ..n.clone() }) }
}

/// An object with the warper that maps it, where they replace those that [`map_node`] got.
type Replaced<'a> = Box<(Node, Warper<'a>)>;

/// Flat art `n` that stands for an instance in perspective ([`crate::NodeExtras::flat_of`]), on the
/// instance's plane. The art made from it is on that plane too, without the mark.
#[inline(never)]
fn on_own_plane<'a>(n: &Node, w: &Warper<'a>) -> Option<Replaced<'a>> {
    let own = n.extras().flat_of.as_deref()?;
    let mut art = n.clone();
    art.extras_mut().flat_of = None;
    Some(Box::new((art, Warper { plane: Some(Plane::of(*own, n, w.plane)), shown: None, ..*w })))
}

/// `n` as [`Warper::plane`] draws it on the page. The plane takes the triangle that clips an image piece
/// along with the image.
#[inline(never)]
fn drawn_on_page<'a>(n: &Node, w: &Warper<'a>) -> Option<Replaced<'a>> {
    let plane = w.plane?;
    let shown = w.shown.and_then(|corners| plane.triangle(corners));
    Some(Box::new((plane.draw(n)?, Warper { shown, ..w.on_page() })))
}

/// Maps the objects that the effects of the fills and strokes of path `n` make of them, on the plane of `n`,
/// as on the page. Goes on when there are none.
#[inline(never)]
fn map_item_pieces(n: &Node, w: &Warper, before: usize) -> ControlFlow<Option<Node>> {
    if let Some(plane) = &w.plane
        && !(w.hidden || w.hooks.clipping || w.hooks.skips(n))
        && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && let Some(d) = w.deeper()
        && let Some(mut pieces) = w.hooks.item_pieces.and_then(|h| h(n))
    {
        let mut d = d;
        // The object's own effects run on what the plane draws, and bend with it.
        if w.options.distort_appearance
            && let Some(bake) = w.hooks.piece_group_effects
        {
            if !w.has_plane_room(|plane| plane.piece_cost(&pieces), before - PlacementBudget::left()) {
                return ControlFlow::Break(None);
            }
            plane.draw_pieces(&mut pieces);
            // The solid that a 3D effect builds comes between the geometry effects around it. Without
            // one, they all reshape the flat pieces.
            let solid = w.hooks.appearance.and_then(|h| h(&pieces));
            pieces = solid.or_else(|| bake(&pieces)).unwrap_or(pieces);
            d = Warper { baked: true, ..d.on_page() };
        }
        let added = pieces.count_with_masks().saturating_sub(n.count_with_masks());
        let _charging = RepeaterCharging::enter(n);
        return ControlFlow::Break(if Generating::charge_unplaced(added) { d.map_generated(&pieces, before) } else { None });
    }
    ControlFlow::Continue(())
}

/// `n` bent by `w`. `None` when a limit refuses it.
///
/// This and [`map_plain_node`] call one another for each level of objects, up to
/// [`crate::depth::MAX_DRAWN_DEPTH`] deep, and the main thread has a stack of 1 MB on Windows. A [`Warper`]
/// takes more than half a KB, so those that these keep are boxed, by functions that are not inlined here, and
/// what only some objects need is made in such functions too.
pub(super) fn map_node(n: &Node, w: &Warper) -> Option<Node> {
    if PlacementBudget::refused() || !w.hooks.reserve.is_none_or(|reserve| reserve(0)) {
        return None;
    }
    let baked = w.baked && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    let w = &*w.inside(n);
    let flat = on_own_plane(n, w);
    let (n, w) = flat.as_deref().map_or((n, w), |(art, w)| (art, w));
    if let ControlFlow::Break(mapped) = map_item_pieces(n, w, PlacementBudget::left()) {
        return mapped;
    }
    // An object is drawn on its plane first, so that its strokes, effects and pattern tiles bake, and
    // the envelope bends it, as the page shows it.
    if !w.has_plane_room(|plane| plane.shape_cost(n), w.prepaid_left()) {
        return None;
    }
    let drawn = drawn_on_page(n, w);
    let (n, w) = drawn.as_deref().map_or((n, w), |(drawn, on_page)| (drawn, on_page));
    if w.hidden {
        return map_plain_node(n, w);
    }
    let settled = with_group_knockout(n, w.knocks_out);
    let n = settled.as_ref();
    // This goes by the address of `n`, so it takes the object that is expanded below.
    let _charging = RepeaterCharging::enter(n);
    let _hidden = w.hooks.enter_if_hidden(n);
    let hidden = if w.hooks.skips(n) { Some(w.for_hidden_art()) } else { None };
    let w = hidden.as_deref().unwrap_or(w);
    // Before the hooks below bake the effects of a group that holds placed documents.
    let framed = if w.hooks.frame_placed { n.with_framed_placed_art() } else { None };
    let n = framed.as_ref().unwrap_or(n);
    // Only the clipping path of a clip group adds to a region, and it gives placed documents as frames.
    let unframed = if w.hooks.frame_placed && n.clips() { Some(w.for_clipped_region()) } else { None };
    let w = unframed.as_deref().unwrap_or(w);
    // The clip outline would replace clipping type with its unpainted glyphs, so its fills,
    // strokes, frame and inline art are kept apart from the region first. A clip group in a
    // clipping path gives only its region, which the separate art would widen.
    if !w.hooks.clipping
        && n.clipping_path().is_some_and(|clip| clip.visible && clip.clips_as_type())
        && let Some(separated) = w.hooks.separate_clip.and_then(|h| h(n))
    {
        return w.map_separated(n, &separated);
    }
    // A bent stroke outline or pattern tile in the clipping path itself would change its region.
    if w.clip_paint_bends(n)
        && let Some(mapped) = w.map_clip_paint(n)
    {
        return mapped;
    }
    if let ControlFlow::Break(mapped) = map_baked_appearance(n, w, baked) {
        return mapped;
    }
    if PlacementBudget::refused() {
        return None;
    }
    if let ControlFlow::Break(mapped) = map_pattern_tiles(n, w) {
        return mapped;
    }
    if PlacementBudget::refused() {
        return None;
    }
    if let ControlFlow::Break(mapped) = map_expanded(n, w) {
        return mapped;
    }
    map_plain_node(n, w)
}

/// Maps `n` with its strokes and geometry effects baked, for Distort Appearance, where they bend with the
/// art. Those of a tile were baked when it was evaluated. `baked`: `n` is art that a hook baked already.
/// Goes on when there is nothing to bake.
#[inline(never)]
fn map_baked_appearance(n: &Node, w: &Warper, baked: bool) -> ControlFlow<Option<Node>> {
    let deeper = w.deeper();
    let before = PlacementBudget::left();
    // A solid whose group keeps geometry effects listed after the 3D effect is not all baked yet.
    let last = if baked { n.appearance.effects.iter().rposition(|e| e.visible && crate::overprint::reshapes_only(&e.id)) } else { None };
    if w.options.distort_appearance
        && (!baked || last.is_some())
        && w.tiles != Tiles::Bend
        && let Some(d) = &deeper
        && let Some(bake) = w.bake_appearance()
    {
        // The hook draws the art of a group on the plane when it makes a solid of it. The other art it
        // makes of a group is flat and marked as the group is. What it makes of a path is on the plane,
        // as the path was above.
        let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        // The effects after those, such as a Pathfinder effect for the faces, stay on the bent art.
        let mut after = vec![];
        let unbaked = last.map(|last| {
            let mut n = n.clone();
            after = n.appearance.effects.split_off(last + 1);
            n
        });
        let n = unbaked.as_ref().unwrap_or(n);
        let effects = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty());
        let flat = w.plane.filter(|_| effects && container).map(|plane| {
            let mut n = n.clone();
            plane.mark(&mut n);
            n
        });
        if let Some(mut o) = bake(flat.as_ref().unwrap_or(n)) {
            o.appearance.effects.append(&mut after);
            if n.extras().clip_type_paint {
                o.extras_mut().clip_type_paint = true;
            }
            if is_live(n) {
                o.stand_in_for(n);
            }
            // The pieces of a path have copies of its own mask. The masks in a solid drawn on the plane
            // are on it already.
            let (plane, member_mask_plane, shown) = if flat.is_some() { (None, None, None) } else { (d.plane, d.mask_plane, d.shown) };
            let d = Warper { plane, member_mask_plane, shown, baked: true, ..*d };
            // Baking a group or layer outlines the type in it, whose strokes keep their own weight
            // (#6644). Outlines already in its members are plain art.
            if !d.type_outlines && container {
                unmark_stored_outlines(n, w.hooks.symbols, &mut o);
                return ControlFlow::Break(Warper { type_outlines: true, ..d }.map_generated(&o, before));
            }
            return ControlFlow::Break(d.map_generated(&o, before));
        }
    }
    ControlFlow::Continue(())
}

/// Maps `n` with the tiles of its pattern fills as art, for Distort Pattern Fills: they bend with the art (not
/// the patterns inside them). Goes on when `n` has none.
#[inline(never)]
fn map_pattern_tiles(n: &Node, w: &Warper) -> ControlFlow<Option<Node>> {
    let before = PlacementBudget::left();
    if w.options.patterns()
        && let Some(d) = &w.deeper()
        && let Some(o) = w.hooks.pattern.and_then(|p| pattern_art(n, p, w.hooks.mark_pattern_tiles, &|art, placed| d.tile_art(art, placed)))
    {
        let options = EnvelopeOptions { distort_pattern_fills: false, ..d.options };
        // The tiles lie over the object on the page, with any masks of their own.
        let inner = Warper { options, tiles: Tiles::Around, member_mask_plane: None, ..*d };
        return ControlFlow::Break(inner.map_generated(&o, before));
    }
    ControlFlow::Continue(())
}

/// Maps the art that `n` stands for: that of a live object, type, a symbol instance or a placed document.
/// Goes on for other objects, and past [`MAX_HOOK_DEPTH`].
fn map_expanded(n: &Node, w: &Warper) -> ControlFlow<Option<Node>> {
    match n.kind {
        _ if w.tiles == Tiles::Bend => ControlFlow::Continue(()),
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
            if w.depth >= MAX_HOOK_DEPTH {
                return ControlFlow::Continue(());
            }
            let before = PlacementBudget::left();
            // Expanded here, so that no warper for the art is on the stack around the live objects in it.
            let art = expanded_member(n, w.hooks);
            ControlFlow::Break(map_live_art(&art, w, before))
        }
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => map_outlined(n, w),
        _ => ControlFlow::Continue(()),
    }
}

/// Maps `art`, what a live object expanded to, for [`map_expanded`]. Type outlined while expanding it stays
/// type under the outer warp.
#[inline(never)]
fn map_live_art(art: &Node, w: &Warper, before: usize) -> Option<Node> {
    Warper { type_outlines: true, ..w.deeper()? }.map_generated(art, before)
}

/// [`map_expanded`] for type, a symbol instance or a placed document.
#[inline(never)]
fn map_outlined(n: &Node, w: &Warper) -> ControlFlow<Option<Node>> {
    let deeper = w.deeper();
    let before = PlacementBudget::left();
    match &n.kind {
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } if !w.hooks.clipping || matches!(n.kind, NodeKind::Text(_)) => {
            if let Some(d) = deeper {
                // An instance of a symbol in that symbol's own art bends without end, so it is left
                // out, as the canvas leaves it out.
                let Some(bending) = BendingSymbol::enter(n, w.hooks.symbols) else {
                    return ControlFlow::Break(Some(Node::group(n.id, vec![])));
                };
                let stands_for_instance = bending.0;
                let Some(mut o) = w.hooks.outline_node(n) else {
                    return ControlFlow::Break(map_plain_node(n, &Warper { stands_for_instance, ..*w }));
                };
                if d.type_outlines && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                    unmark_stored_outlines(n, w.hooks.symbols, &mut o);
                }
                let region = w.hooks.clipping && !w.hooks.clipped_art;
                let own = n.projection().filter(|_| !w.hooks.on_plane.is_some_and(|on_plane| on_plane(n, region)));
                let plane = own.map(|own| Plane::of(own, &o, w.plane)).or(w.plane);
                let type_outlines = d.type_outlines || matches!(n.kind, NodeKind::Text(_));
                let d = Warper { type_outlines, plane, member_mask_plane: None, shown: None, stands_for_instance, ..d };
                return ControlFlow::Break(d.map_generated(&art_to_bend(n, o, w.hooks.clipping), before));
            }
        }
        // Its art is plain, so it warps at this depth.
        NodeKind::PlacedDocument(p) => {
            let hooks = match w.hooks.clipped_art {
                // The shapes of its art, whose strokes add none.
                true if crate::intertwine::MarkRaised::on() => Hooks { clipped_art: false, ..w.hooks.with_clipping(|_| false) },
                true => w.hooks.painted_art(),
                false => w.hooks,
            };
            if hooks.keep_unread && !hooks.clipping && p.is_unread(hooks.symbols) {
                let mut kept = n.clone();
                if let NodeKind::PlacedDocument(p) = &mut kept.kind {
                    p.key.clear();
                }
                return ControlFlow::Break(map_plain_node(&kept, w));
            }
            let mut art = expanded_member(n, hooks);
            if w.type_outlines {
                unmark_stored_outlines(n, hooks.symbols, &mut art);
            }
            return ControlFlow::Break(Warper { hooks, ..*w }.map_generated(&art, before));
        }
        _ => {}
    }
    ControlFlow::Continue(())
}

/// `n` itself through the warp of `w`, whose scope is that of `n`'s own mask and children.
fn map_plain_node(n: &Node, w: &Warper) -> Option<Node> {
    // A warped vector node takes work even if another member later refuses the expansion.
    // Images reserve their mesh pieces separately, and are not cut where nothing bends.
    let in_tile = w.tiles.evaluated();
    if PlacementBudget::refused() || ((in_tile.is_some() || !matches!(&n.kind, NodeKind::Image(_))) && !w.reserve(1)) {
        return None;
    }
    let reserve = |nodes| w.hooks.reserve.is_none_or(|reserve| reserve(nodes));
    if w.hooks.reserve.is_some() {
        let members = if is_live(n) {
            // A live object at the depth limit is retained whole.
            n.children().into_iter().flatten().map(|c| c.count_with_masks()).sum::<usize>()
        } else {
            0
        };
        let kept = n.extras().mask.as_ref().filter(|m| !w.hooks.without_masks && !w.scope.moves(m)).map_or(0, |m| m.art.count_with_masks());
        if !reserve(usize::from(!n.is_ruler_guide()) + members + kept) {
            return None;
        }
    }
    let mut out = n.clone();
    // Distort Linear Gradients: the gradient vectors follow the warp where they sit.
    if w.options.gradients()
        && let Some(b) = n.geometric_bounds()
    {
        out.appearance.warp_linear_gradients(b, &|p| affine_near(w.f, p, w.eps));
    }
    // Art evaluated to measure its region needs no masks once the Repeats in it are expanded.
    if (w.hooks.without_masks || placement_counts_anchors())
        && let Some(extras) = out.extras_if_any()
    {
        extras.mask = None;
    }
    // A linked opacity mask, and any mask of a design's copy in a graph, bends with the object it
    // masks; another unlinked one stays where it is, except in a pattern's tile being evaluated.
    if let Some(m) = out.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| w.scope.moves(m)) {
        m.art = map_mask_art(n, m, w)?;
    }
    match &mut out.kind {
        NodeKind::Path { path, live, .. } => {
            if placement_counts_anchors() && !w.reserve(if in_tile.is_some() { path.anchor_count() } else { mapped_anchors(path, w.piece) }) {
                return None;
            }
            if in_tile.is_none() {
                *path = map_bent(path, w.piece, w.f);
            }
            // Placing the tile stretches the corners of a live shape too, which stay round while
            // the shape is live.
            *live = None;
        }
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => {
            map_members(n, children, w)?;
        }
        NodeKind::Mesh(m) if in_tile.is_none() => {
            m.map(w.f);
            if let Some(extras) = out.extras_if_any() {
                extras.mesh_grid = None;
            }
        }
        NodeKind::Image(im) if !w.hidden && in_tile.is_none() => {
            let im = im.clone();
            let art = warp_image(&out, &im, w);
            return (!PlacementBudget::refused() && reserve(0)).then_some(art);
        }
        _ => {}
    }
    Some(out)
}

/// The art of `m`, the opacity mask of `n`, through the warp of `w`, for [`map_plain_node`].
#[inline(never)]
fn map_mask_art(n: &Node, m: &crate::OpacityMask, w: &Warper) -> Option<Arc<Node>> {
    let hooks = w.hooks.mask_art();
    // A disabled mask, and the mask of an object that paints nothing, keeps its art, which does
    // not show, without generating more of it.
    let hidden = w.hidden || hooks.geometry_only || (m.disabled && hooks.visible_appearance_only);
    let _mask = RepeatersInMask::enter();
    let _hidden = if m.disabled || n.draws_nothing() { hooks.enter_hidden.map(|enter| enter()) } else { None };
    // The mask of an instance can show the instance's symbol again.
    let _outside = w.stands_for_instance.then(OutsideBendingSymbol::enter);
    let visible = m.art.visible;
    let art = if hidden || m.disabled { Arc::clone(&m.art) } else { m.drawn_art() };
    let (scope, plane, tiles) = (w.scope.mask_art(), w.mask_plane, w.tiles.mask());
    let mask =
        Warper { hidden, hooks, scope, shown: None, stands_for_instance: false, tiles, knocks_out: false, plane, member_mask_plane: None, ..*w };
    let mut mapped = map_node(&art, &mask)?;
    mapped.visible = visible;
    Some(Arc::new(mapped))
}

/// The hooks for the members of group, layer or compound path `n`.
///
/// Type's glyph outlines: with Distort Appearance too, their strokes paint along the bent outlines at their
/// own weight, as `.ai` files draw them (#6644). Their pieces are baked by `type_appearance`, which keeps
/// strokes as strokes; their geometry effects, gradients and pattern fills follow the options as a path's do.
/// The group's opacity mask ([`map_mask_art`]) bends as other art does. In a pattern's tile that is stretched
/// or slanted, where no weight fits them, the strokes are baked as a path's are.
#[inline(never)]
fn hooks_in<'a>(n: &Node, w: &Warper<'a>) -> Box<Hooks<'a>> {
    let mut hooks = Box::new(w.hooks);
    if w.type_outlines && n.extras().type_outlines {
        let stretched = w.tiles.evaluated().is_some_and(|placed| crate::stroke_geometry::placed_width_scale(placed).is_none());
        hooks.painted_hooks = hooks.painted_hooks.or(Some((hooks.appearance, hooks.pattern, hooks.outline_clip)));
        if !stretched {
            hooks.appearance = hooks.type_appearance;
        }
    }
    // The contours of a compound clipping path stay paths: baking the compound path applied
    // their effects, and those on their own fills and strokes do not reshape the region.
    if hooks.clipping && matches!(n.kind, NodeKind::Compound { .. }) {
        hooks.appearance = None;
    }
    hooks
}

/// Maps `children`, those of group, layer or compound path `n`, in place, for [`map_plain_node`].
#[inline(never)]
fn map_members(n: &Node, children: &mut [Arc<Node>], w: &Warper) -> Option<()> {
    let hooks = &*hooks_in(n, w);
    let geometry_children = geometry_children(n);
    let clip_at = n.clipping_path_index();
    let mask_plane = w.plane.or(w.member_mask_plane);
    let piece_clip = n.clipping_path().filter(|_| n.extras().warp_piece);
    // An effect on the clip, or on what it clips, can show the image outside the clip.
    let shown = piece_clip.map_or(w.shown, |clip| warp_piece_corners(n).filter(|_| !has_effects(clip)));
    // In a clipping path, a clip group gives only its own clipping path's region, except in an
    // object that takes its members as shapes, which takes the clipped art too.
    let visible_only = hooks.visible_appearance_only || hooks.geometry_only;
    let region_only = visible_only && hooks.clipping && matches!(n.kind, NodeKind::Group { clip: true, .. }) && !crate::intertwine::MarkRaised::on();
    let knocks_out = n.knocks_out(w.knocks_out);
    let _raised = hooks.mark_raised_in(n);
    for (index, c) in children.iter_mut().enumerate() {
        let hidden = w.hidden || (!geometry_children(index) && (region_only || hooks.skips(c) || (hooks.reserve.is_some() && !c.visible)));
        let shown = shown.filter(|_| !has_effects(c));
        let mut member = w.for_member(n, c, hooks, clip_at.map(|clip| clip == index));
        (member.hidden, member.shown, member.knocks_out, member.mask_plane) = (hidden, shown, knocks_out, mask_plane);
        let mut mapped = map_node(c, &member)?;
        mapped.take_shape_mode(c);
        *c = Arc::new(mapped);
    }
    Some(())
}

/// Does `n` have a visible effect, of its own or on one of its fills and strokes?
fn has_effects(n: &Node) -> bool {
    let items = n.appearance.items.iter().map(|i| i.effects());
    items.chain([&n.appearance.effects]).flatten().any(|e| e.visible)
}

/// The affine map taking triangle `s` to triangle `d` (`None` when `s` is degenerate).
fn affine_between(s: [Point; 3], d: [Point; 3]) -> Option<Affine> {
    let basis = |p: [Point; 3]| Affine::new([p[1].x - p[0].x, p[1].y - p[0].y, p[2].x - p[0].x, p[2].y - p[0].y, p[0].x, p[0].y]);
    let bs = basis(s);
    if bs.determinant().abs() < 1e-12 {
        return None;
    }
    let a = basis(d) * bs.inverse();
    a.is_finite().then_some(a)
}

/// Image `n` (`im`) pushed through the envelope's warp as a raster mesh warp ([`mesh_warp_image`]
/// with `w.cells` cells, Preserve Shape Using Transparency and Anti-Alias as the envelope's
/// options say). In a piece of an image that is cut already, only the cells that reach into the
/// piece's clip are made ([`Warper::shown`]).
fn warp_image(n: &Node, im: &ImageObject, w: &Warper) -> Node {
    let k = w.cells.max(1);
    let shown = w.shown.and_then(|shown| cells_in(n, im, k, shown));
    let cost = shown.as_ref().map_or_else(|| mesh_warp_cost(k), |(columns, rows)| columns.len().saturating_mul(rows.len()).saturating_mul(6));
    // An image an inner envelope or a Warp effect already cut into pieces is cut again here, so the
    // pieces count against [`MAX_GENERATED`]. Past it, the image is left out.
    if !Generating::charge(cost) {
        let mut g = n.clone();
        g.kind = NodeKind::Group { children: vec![], clip: false };
        return g;
    }
    let look = (n.extras().pixelated || !w.options.anti_alias, w.options.preserve_shape == PreserveShape::Transparency);
    warp_image_pieces(n, im, w.f, (k, shown), look, None, w.hooks.reserve)
}

/// The columns and the rows of an image's cells that a raster mesh warp makes.
type Cells = (Range<usize>, Range<usize>);

/// The cells of image `n` (`im`), cut into `k`² cells, that reach into the box, in its pixels, of
/// `shown`, a triangle of the page before the warp. `None`, for all of them, when the image's
/// placement or distortion ([`Node::image_map`]) has no inverse or does not reach a corner of `shown`.
fn cells_in(n: &Node, im: &ImageObject, k: usize, shown: [Point; 3]) -> Option<Cells> {
    let [p, q, r] = if n.is_distorted_image() {
        let to_pixels = n.image_map()?.inverse()?;
        let [p, q, r] = shown.map(|p| to_pixels.apply(p));
        [p?, q?, r?]
    } else {
        let det = im.xf.determinant();
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let to_pixels = im.xf.inverse();
        shown.map(|p| to_pixels * p)
    };
    let b = Rect::from_points(p, q).union_pt(r);
    if !b.is_finite() {
        return None;
    }
    let k = k as f64;
    // Rounding must not leave out a cell whose edge lies on the box's.
    let span = |from: f64, to: f64, size: u32| {
        let cell = |v: f64| v * k / f64::from(size.max(1));
        let first = (cell(from) - 1e-6).floor().clamp(0.0, k) as usize;
        first..((cell(to) + 1e-6).ceil().clamp(0.0, k) as usize).max(first)
    };
    Some((span(b.x0, b.x1, im.width), span(b.y0, b.y1, im.height)))
}

/// How many objects [`mesh_warp_image`] makes of one image with `cells` rows and columns: two
/// triangles a cell, three objects each.
pub fn mesh_warp_cost(cells: usize) -> usize {
    let k = cells.max(1);
    k.saturating_mul(k).saturating_mul(6)
}

/// Image `n` (`im`) pushed through point map `f` as a raster mesh warp: its frame cut into
/// `cells`² cells of two triangles, each a clip group showing the image under the affine map
/// that takes the triangle where `f` takes its corners (with `masked`, the image masked by the
/// triangle instead; with `pixelated`, drawn without smoothing). Each piece reaches a little past
/// its edges (at most half a point) so neighbors overlap and no seams show. Each piece keeps the
/// color `n` colorizes a grayscale image with, and `n`'s color mask. The result is a group with `n`'s id, name,
/// transparency, opacity mask, fills and strokes and the effects that go on its art
/// ([`crate::Effect::goes_on_art`]). It is a knockout group and each piece is a
/// [`crate::NodeExtras::warp_piece`], so where pieces overlap only the top one draws and a
/// partly transparent image keeps its own alpha there. More cells than [`MAX_GENERATED`] objects
/// allow make an empty group.
pub fn mesh_warp_image(n: &Node, im: &ImageObject, f: &dyn Fn(Point) -> Point, cells: usize, pixelated: bool, masked: bool) -> Node {
    warp_image_pieces(n, im, f, (cells, None), (pixelated, masked), None, None)
}

/// The corners of the triangle that clips `n`, a piece that [`mesh_warp_image`] cut from an image.
/// The triangle can be below or above the image. `None` for other objects, for a piece masked by its
/// triangle, for one whose clipping path is not a triangle of straight sides, for one that clips more
/// than the image, and for one whose image is distorted itself ([`crate::NodeExtras::image_quad`]).
pub fn warp_piece_corners(n: &Node) -> Option<[Point; 3]> {
    let clip = n.clipping_path()?;
    let image = n.warp_piece_image()?;
    if n.children()?.len() != 2 || image.extras().image_quad.is_some() {
        return None;
    }
    let [triangle] = clip.path_data()?.subpaths.as_slice() else { return None };
    let mut anchors = triangle.anchors.iter();
    let (Some(a), Some(b), Some(c), None) = (anchors.next(), anchors.next(), anchors.next(), anchors.next()) else { return None };
    let straight = [a, b, c].iter().all(|x| x.h_in == x.p && x.h_out == x.p);
    (triangle.closed && straight).then_some([a.p, b.p, c.p])
}

/// Triangle `outline` on the page as fractions of the width and height of image `im`, which `xf` places
/// ([`crate::NodeExtras::warp_outline`]). `None` for another shape and for an image without an area.
fn outline_in_image(im: &ImageObject, xf: Affine, outline: &[Point]) -> Option<[[f32; 2]; 3]> {
    let [a, b, c] = *outline else { return None };
    let inverse = xf.inverse();
    let corners = [a, b, c].map(|p| {
        let p = inverse * p;
        [(p.x / f64::from(im.width)) as f32, (p.y / f64::from(im.height)) as f32]
    });
    corners.as_flattened().iter().all(|v| v.is_finite()).then_some(corners)
}

/// Returns the stored cut triangle in document space using the current placement of `im`.
/// The current clip may differ from this triangle. Returns `None` if the stored cut is missing or
/// its mapped points are nonfinite.
pub fn cut_outline(piece: &Node, im: &ImageObject) -> Option<[Point; 3]> {
    let e = piece.extras();
    let corners = e.warp_outline.filter(|_| e.warp_piece)?;
    let placed = corners.map(|[x, y]| im.xf * Point::new(f64::from(x) * f64::from(im.width), f64::from(y) * f64::from(im.height)));
    placed.iter().all(|p| p.is_finite()).then_some(placed)
}

/// Whether triangle `clipped` is the outline that [`mesh_warp_image`] gives a piece of a cell inside
/// image `im`. The image covers the cell, and the outline can extend past it. The outline of a piece
/// of a distorted image's mesh is matched by [`grown_cell_overlap`].
pub fn is_warp_cell(im: &ImageObject, clipped: [Point; 3]) -> bool {
    /// How far past the image, in pixels, rounding can put a corner.
    const OFF: f64 = 1e-6;
    let inside = |v: f64, size: u32| (-OFF..=f64::from(size) + OFF).contains(&v);
    piece_pixels(im, clipped).is_some_and(|cell| cell.iter().all(|p| inside(p.x, im.width) && inside(p.y, im.height)))
}

/// The least overlap, on the page, that makes triangle `clipped` out of a cell triangle inside image
/// `im`, as [`crate::image_quad::distorted_art`] grows the cells of its mesh about their incenters.
/// `None` when no cell inside the image has its incenter where `clipped` has it. The pieces of
/// one mesh all give the same overlap, also after they were scaled in proportion. A piece whose image
/// was shrunk about the incenter gives a larger one.
pub fn grown_cell_overlap(im: &ImageObject, clipped: [Point; 3]) -> Option<f64> {
    grown_cell(im, clipped).map(|(overlap, _)| overlap)
}

/// [`grown_cell_overlap`] with the corners of the cell triangle, as parts of the width and the height of the
/// image, in the order of `clipped`.
pub fn grown_cell(im: &ImageObject, clipped: [Point; 3]) -> Option<(f64, [Point; 3])> {
    /// How far, in cells, rounding can move a point.
    const OFF: f64 = 1e-4;
    let inverse = im.xf.inverse();
    let at = clipped.map(|p| {
        let p = inverse * p;
        Point::new(p.x / f64::from(im.width), p.y / f64::from(im.height))
    });
    let sides = [0, 1, 2].map(|i: usize| clipped[(i + 1) % 3].distance(clipped[(i + 2) % 3]));
    let perimeter: f64 = sides.iter().sum();
    let incenter = |t: [Point; 3]| t.iter().zip(sides).fold(Vec2::ZERO, |sum, (p, side)| sum + p.to_vec2() * (side / perimeter));
    [[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)], [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0)]].into_iter().find_map(|corners| {
        let corners = corners.map(Point::from);
        let edge = corners[1] - corners[0];
        let size = (at[1] - at[0]).dot(edge) / edge.hypot2();
        let off = [1, 2].map(|i: usize| ((at[i] - at[0]) - (corners[i] - corners[0]) * size).hypot());
        if !(size.is_finite() && size > 0.0 && off.iter().all(|o| *o <= OFF * size)) {
            return None;
        }
        let (center, own) = (incenter(at), incenter(corners));
        let fewest = ((1.0 - OFF) / size).ceil() as usize;
        let cells = (fewest.max(1)..=crate::image_quad::MAX_CELLS).find(|cells| {
            let k = *cells as f64;
            let place = center * k - own;
            let cell = Vec2::new(place.x.round(), place.y.round());
            (place - cell).hypot() <= OFF && (0.0..k).contains(&cell.x) && (0.0..k).contains(&cell.y)
        })?;
        let place = center * cells as f64 - own;
        let cell = corners.map(|corner| ((corner.to_vec2() + Vec2::new(place.x.round(), place.y.round())) / cells as f64).to_point());
        // The part of the outline's size that the growth added, and the outline's incircle and farthest corner.
        let added = (1.0 - 1.0 / (size * cells as f64)).max(0.0);
        let radius = (clipped[1] - clipped[0]).cross(clipped[2] - clipped[0]).abs() / perimeter;
        let center = incenter(clipped);
        let far = clipped.iter().map(|p| (p.to_vec2() - center).hypot()).fold(0.0, f64::max);
        Some((added * radius.max(far / MAX_CORNER_REACH), cell))
    })
}

/// How far the triangle of an image piece can reach past a corner of its cell, as a multiple of how
/// far it reaches past the sides.
pub const MAX_CORNER_REACH: f64 = 8.0;

/// Move piece `n` of an image that [`mesh_warp_image`] cut into cells ([`warp_piece_corners`])
/// through point map `f`, as that function places a piece: the image takes the affine map from the
/// corners of the piece in its pixels to where `f` takes them, so pieces that share a corner still
/// meet there, and the triangle that clips it reaches past them again. With more than 150 cells along
/// each side, a few pieces scaled since they were cut can take the corners of a cell of nearly the
/// same size, because the piece does not tell which it is ([`overlap_misfit`]). A piece whose triangle
/// does not match one of a cell, or that overlaps its neighbors in another way
/// ([`crate::image_quad::distorted_art`]), takes `f` at the triangle's own corners. Other objects, a
/// piece without an area and one that `f` takes out of the finite plane stay as they are.
pub fn move_warp_piece(n: &mut Node, f: &dyn Fn(Point) -> Point) {
    let Some(clipped) = warp_piece_corners(n) else { return };
    // An opened document has the clipping path above the image.
    let clip_above = n.clipping_path_index() == Some(1);
    let Some([below, above]) = n.children_mut().map(Vec::as_mut_slice) else { return };
    let (clip, image) = if clip_above { (above, below) } else { (below, above) };
    let NodeKind::Image(im) = &image.kind else { return };
    let (triangle, xf, cell) = match piece_pixels(im, clipped) {
        Some(pixels) => {
            let to = pixels.map(|p| f(im.xf * p));
            (overlapped_triangle(to), affine_between(pixels, to), true)
        }
        None => {
            let to = clipped.map(f);
            (to, affine_between(clipped, to).map(|m| m * im.xf), false)
        }
    };
    let Some(xf) = xf.filter(|xf| xf.is_finite() && triangle.iter().all(|p| p.is_finite())) else { return };
    // A piece of a cell reaches past it by another part of its size than before.
    let outline = cell.then(|| outline_in_image(im, xf, &triangle));
    if let NodeKind::Path { path, .. } = &mut Arc::make_mut(clip).kind {
        *path = PathData::single(SubPath::polyline(&triangle, true));
    }
    if let NodeKind::Image(im) = &mut Arc::make_mut(image).kind {
        im.xf = xf;
    }
    if let Some(outline) = outline {
        n.extras_mut().warp_outline = outline;
    }
}

/// The corners, in the pixels of `im`, of the piece that triangle `clipped` clips, when it is one of
/// the two triangles that [`mesh_warp_image`] cuts a cell into. [`overlapped_triangle`] moves each
/// corner away from the center of its triangle, and a corner of a thin, sheared piece can move
/// across several cells of the image. It stays on its line through the center under every affine
/// map, so the three lines meet at the center of the piece in the pixels. The size of the piece gives
/// the number of cells to within the overlap, and the center must be that of a cell. With about
/// 50 cells or more along each side, cells of two counts can share a center: 85 and 82 both have one at a
/// third of the width. The overlap then tells them apart ([`overlap_misfit`]). A piece whose overlap
/// cannot be that function's, such as one of a distorted image's mesh ([`grown_triangle`]), has none.
fn piece_pixels(im: &ImageObject, clipped: [Point; 3]) -> Option<[Point; 3]> {
    /// How far, in cells, a corner can be off its line by rounding alone. Cells of two counts whose
    /// centers differ are at least twice this apart, up to the most cells that [`MAX_GENERATED`] allows.
    const OFF: f64 = 1e-4;
    /// How far the corner that moved least can have moved, as a part of its distance from the center.
    /// The overlap is at most 2% of a side, and one corner is at least half the longest side from the
    /// center.
    const GROWN: f64 = 0.04;
    let (width, height) = (f64::from(im.width), f64::from(im.height));
    let inverse = im.xf.inverse();
    let at = clipped.map(|p| {
        let p = inverse * p;
        Point::new(p.x / width, p.y / height)
    });
    let mut best: Option<(f64, [Point; 3])> = None;
    for corners in [[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)], [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0)]] {
        let corners = corners.map(Point::from);
        let center = Point::new((corners[0].x + corners[1].x + corners[2].x) / 3.0, (corners[0].y + corners[1].y + corners[2].y) / 3.0);
        let lines = corners.map(|p| p - center);
        // How far the corners reach from `from` along their lines, 1 at the corners of a cell.
        let reach = |from: Point, at: [Point; 3]| [0, 1, 2].map(|i| (at[i] - from).dot(lines[i]) / lines[i].hypot2());
        // Where the lines of the first two corners meet.
        let met = at[0] + lines[0] * ((at[1] - at[0]).cross(lines[1]) / lines[0].cross(lines[1]));
        let size = reach(met, at).into_iter().fold(f64::INFINITY, f64::min);
        if !(size.is_finite() && size > 0.0) {
            continue;
        }
        let most = ((1.0 + GROWN + OFF) / size).floor() as usize;
        for cells in (((1.0 - OFF) / size).ceil() as usize).max(1)..=most {
            if mesh_warp_cost(cells) > MAX_GENERATED {
                break;
            }
            let k = cells as f64;
            let at = at.map(|p| Point::new(p.x * k, p.y * k));
            // The nearest cell.
            let cell = Vec2::new((met.x * k - center.x).round(), (met.y * k - center.y).round());
            let from = center + cell;
            let off = [0, 1, 2].map(|i| (at[i] - from).cross(lines[i]).abs() / lines[i].hypot()).into_iter().fold(0.0, f64::max);
            let moved = reach(from, at).map(|r| r - 1.0);
            let grown = moved.into_iter().fold(f64::INFINITY, f64::min);
            if off > OFF || !(-OFF..=GROWN + OFF).contains(&grown) {
                continue;
            }
            let pixels = corners.map(|p| Point::new((p.x + cell.x) / k * width, (p.y + cell.y) / k * height));
            let misfit = overlap_misfit(pixels.map(|p| im.xf * p), moved);
            if misfit < best.map_or(f64::INFINITY, |(least, _)| least) {
                best = Some((misfit, pixels));
            }
        }
    }
    best.map(|(_, pixels)| pixels)
}

/// How badly the overlap of a piece fits [`overlapped_triangle`]: less than `FITS` when it fits.
/// `page` is the piece on the page without its overlap, and `moved` is how far each corner moved, as
/// a part of its distance from the center. That function moves the three corners equally far, by 2% of
/// a side or by half a point if that is less. `moved` alone shows the first under every affine map,
/// because the parts are in inverse proportion to the distances from the center. The second shows as
/// equal distances on the page, unless the piece was scaled out of proportion since. A piece that
/// shows neither, or an equilateral one scaled since, takes the smallest overlap, which can be wrong
/// with more than 150 cells along each side.
fn overlap_misfit(page: [Point; 3], moved: [f64; 3]) -> f64 {
    /// The largest misfit that rounding explains.
    const FITS: f64 = 1e-5;
    if moved.iter().any(|m| *m <= 0.0) {
        return f64::INFINITY;
    }
    // The squared distances from the center, and 2% of the longer of the first two sides, where the
    // overlap is 1.
    let [a, b, c] = moved.map(|m| 1.0 / (m * m));
    let full = 0.02 * (2.0 * (a + b) - c).max(2.0 * (b + c) - a).sqrt();
    // No overlap is more than 2% of a side.
    if full < 1.0 - FITS {
        return f64::INFINITY;
    }
    let center = Point::new((page[0].x + page[1].x + page[2].x) / 3.0, (page[0].y + page[1].y + page[2].y) / 3.0);
    let far = [0, 1, 2].map(|i| moved[i] * page[i].distance(center));
    let (least, most) = far.into_iter().fold((f64::INFINITY, 0.0_f64), |(least, most), d| (least.min(d), most.max(d)));
    let overlap = moved.into_iter().fold(0.0, f64::max);
    // The corners of an equilateral piece are equally far in cells of every count. Of these, the one
    // whose overlap is that of a piece of this size on the page fits best, then the smallest overlap.
    let here = (page[0].distance(page[1]).max(page[1].distance(page[2])) * 0.02).min(0.5);
    let rest = if (most / here - 1.0).abs() < FITS { 0.0 } else { overlap.min(1.0) };
    let even = (most - least) / most + 0.1 * FITS * rest;
    let misfit = even.min((1.0 - 1.0 / full).abs());
    if misfit < FITS { misfit } else { 1.0 + overlap }
}

/// Triangle `t` with each corner moved away from its center by 2% of the longer of its first two
/// sides, at most half a point.
fn overlapped_triangle(t: [Point; 3]) -> [Point; 3] {
    let c = Point::new((t[0].x + t[1].x + t[2].x) / 3.0, (t[0].y + t[1].y + t[2].y) / 3.0);
    let grow = (t[0].distance(t[1]).max(t[1].distance(t[2])) * 0.02).min(0.5);
    t.map(|p| {
        let v = p - c;
        let len = v.hypot();
        if len > 1e-12 { p + v * (grow / len) } else { p }
    })
}

/// Spend the shared budget before allocating each surviving triangle and stop on refusal.
pub(crate) fn warp_image_pieces(
    n: &Node,
    im: &ImageObject,
    f: &dyn Fn(Point) -> Point,
    (cells, shown): (usize, Option<Cells>),
    (pixelated, masked): (bool, bool),
    overlap: Option<f64>,
    reserve: Option<&dyn Fn(usize) -> bool>,
) -> Node {
    let k = cells.max(1);
    let mut g = n.clone();
    g.kind = NodeKind::Group { children: vec![], clip: false };
    g.knockout = crate::Knockout::On;
    g.appearance.effects = n.appearance.effects_on_art();
    if let Some(e) = g.extras_if_any() {
        e.colorize = None;
        e.colorize_overprint = false;
        e.colorize_opaque = false;
        e.colorize_clear_on_screen = false;
        e.image_quad = None;
        e.embedded_profile = false;
    }
    if mesh_warp_cost(k) > max_generated() {
        PlacementBudget::refuse();
        return g;
    }
    // A grayscale image's fill color colorizes each piece, overprinting and opaque as the image's
    // does; the group of pieces takes none.
    let (colorize, colorize_overprint, colorize_opaque) = (n.extras().colorize.clone(), n.extras().colorize_overprint, n.extras().colorize_opaque);
    let colorize_clear_on_screen = n.extras().colorize_clear_on_screen;
    // Each piece shows what the image shows: its color mask's masked pixels, and its inks through
    // the profile it shows them through.
    let (color_mask, embedded_profile) = (n.extras().color_mask.clone(), n.extras().embedded_profile);
    let (pw, ph) = (im.width as f64, im.height as f64);
    let at = |i: usize, j: usize| Point::new(pw * i as f64 / k as f64, ph * j as f64 / k as f64);
    // A distorted image's pixels reach the page through its projective map.
    let to_page = n.image_map().filter(|_| n.is_distorted_image());
    let place = |p: Point| to_page.and_then(|m| m.apply(p)).unwrap_or(im.xf * p);
    let (columns, rows) = shown.unwrap_or((0..k, 0..k));
    let mut pieces = if reserve.is_none() { Vec::with_capacity(2 * columns.len() * rows.len()) } else { Vec::new() };
    'rows: for j in rows {
        if reserve.is_some_and(|charge| !charge(0)) {
            break;
        }
        for i in columns.clone() {
            let s = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
            let d = s.map(|p| f(place(p)));
            for t in [[0, 1, 2], [0, 2, 3]] {
                let (st, dt) = (t.map(|v| s[v]), t.map(|v| d[v]));
                let Some(xf) = affine_between(st, dt) else { continue };
                if !reserve.is_none_or(|charge| charge(if masked { 2 } else { 3 })) {
                    break 'rows;
                }
                let tri = match overlap {
                    Some(g) => grown_triangle(dt, g),
                    None => overlapped_triangle(dt).to_vec(),
                };
                let outline = outline_in_image(im, xf, &tri);
                let shape = PathData::single(SubPath::polyline(&tri, true));
                let mut image = Node::new(n.id, NodeKind::Image(Box::new(ImageObject { xf, ..im.clone() })));
                image.extras_mut().pixelated = pixelated;
                image.extras_mut().colorize = colorize.clone();
                image.extras_mut().colorize_overprint = colorize_overprint;
                image.extras_mut().colorize_opaque = colorize_opaque;
                image.extras_mut().colorize_clear_on_screen = colorize_clear_on_screen;
                image.extras_mut().color_mask = color_mask.clone();
                image.extras_mut().embedded_profile = embedded_profile;
                if masked {
                    // Preserve Shape Using Transparency: the triangle is the piece's alpha (a
                    // white opacity mask) instead of its clipping path.
                    let white = Node::path(n.id, shape, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
                    let mut piece = image.with_mask(Some(Box::new(crate::OpacityMask::new(white, true))));
                    piece.extras_mut().warp_piece = true;
                    piece.extras_mut().warp_outline = outline;
                    pieces.push(Arc::new(piece));
                    continue;
                }
                let mut clip = Node::path(n.id, shape, Appearance::default());
                if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                    *clipping = true;
                }
                let mut piece = Node::new(n.id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(image)], clip: true });
                piece.extras_mut().warp_piece = true;
                piece.extras_mut().warp_outline = outline;
                pieces.push(Arc::new(piece));
            }
        }
    }
    g.kind = NodeKind::Group { children: pieces, clip: false };
    g
}

/// Triangle `t` with each side moved `g` outward: `t` scaled about its incenter. A corner moves
/// at most [`MAX_CORNER_REACH`] times `g`, so a very thin triangle's sides move less than `g`.
fn grown_triangle(t: [Point; 3], g: f64) -> Vec<Point> {
    let side = |i: usize| t[(i + 1) % 3].distance(t[(i + 2) % 3]);
    let (a, b, c) = (side(0), side(1), side(2));
    let perimeter = a + b + c;
    let area = ((t[1] - t[0]).cross(t[2] - t[0]) / 2.0).abs();
    if !(perimeter > 1e-12 && area > 0.0 && g.is_finite() && g > 0.0) {
        return t.to_vec();
    }
    let center = Point::new((a * t[0].x + b * t[1].x + c * t[2].x) / perimeter, (a * t[0].y + b * t[1].y + c * t[2].y) / perimeter);
    let r = 2.0 * area / perimeter;
    let far = t.iter().map(|p| p.distance(center)).fold(0.0, f64::max);
    let grow = (g / r).min(MAX_CORNER_REACH * g / far.max(1e-12));
    t.iter().map(|p| center + (*p - center) * (1.0 + grow)).collect()
}

/// Distort Pattern Fills: path or compound path `n` with each visible pattern fill turned into the
/// tiles it paints in a clip group shaped like `n` (with the fill's opacity, blend mode and effects), its
/// other fills and strokes on copies of it, in paint order, under `n`'s transparency and the effects
/// of `n` that go on its pieces ([`dress_pieces`]). `None` without a pattern fill that `tiles`
/// gives tiles for. `mark` marks the clip groups ([`crate::NodeExtras::pattern_tiles`]),
/// those of an outlined text stroke as such too. `tile_art` evaluates an object of a tile that the
/// pattern places as given ([`Warper::tile_art`]).
fn pattern_art(n: &Node, tiles: PatternTiles, mark: bool, tile_art: &dyn Fn(&Node, Affine) -> Option<Node>) -> Option<Node> {
    let (path, rule, _) = crate::blend::node_path(n)?;
    let pattern_fill = |i: &AppearanceItem| matches!(i, AppearanceItem::Fill(f) if f.visible && matches!(f.paint, Paint::Pattern { .. }));
    if !n.appearance.items.iter().any(pattern_fill) {
        return None;
    }
    let bounds = path.bounds()?;
    let def = |i: &AppearanceItem| match i {
        AppearanceItem::Fill(f) if f.visible => match &f.paint {
            Paint::Pattern { pattern: name, xf } => tiles(name, *xf, bounds, &|art| tile_art(art, *xf)).map(|t| (t, f.opacity, f.blend)),
            _ => None,
        },
        _ => None,
    };
    let plain = |items: Vec<AppearanceItem>, outer_group: usize| {
        if !reserve_placement_work(|| {
            let mask_count = n.extras().mask.as_ref().map_or(0, |m| m.art.count_with_masks());
            n.count_with_masks() - mask_count + outer_group
        }) {
            return None;
        }
        let mut p = Node {
            appearance: Appearance { items, ..Default::default() }.into(),
            opacity: 1.0,
            blend: Default::default(),
            isolate: false,
            knockout: Default::default(),
            knockout_shape: false,
            name: None,
            ..n.clone()
        };
        p.extras_mut().mask = None;
        Some(Arc::new(p))
    };
    let mut pieces = vec![];
    let mut rest = vec![];
    for i in &n.appearance.items {
        let tile_art = def(i);
        if PlacementBudget::refused() {
            return None;
        }
        let Some((tiles, opacity, blend)) = tile_art else {
            rest.push(i.clone());
            continue;
        };
        // Each tiled fill adds a clip and its group, and the first adds the outer group.
        if !PlacementBudget::reserve(2 + usize::from(pieces.is_empty())) {
            return None;
        }
        if !rest.is_empty() {
            pieces.push(plain(std::mem::take(&mut rest), 0)?);
        }
        let mut clip = Node::path(n.id, path.clone(), Appearance::default());
        if let NodeKind::Path { clipping, rule: r, .. } = &mut clip.kind {
            (*clipping, *r) = (true, rule);
        }
        let children = std::iter::once(clip).chain(tiles).map(Arc::new).collect();
        let mut g = Node::new(n.id, NodeKind::Group { children, clip: true });
        g.opacity = opacity;
        g.blend = blend;
        g.appearance.effects = i.effects().to_vec();
        if mark {
            if blend == BlendMode::Normal && matches!(i, AppearanceItem::Fill(f) if f.overprint) {
                g.blend = BlendMode::Darken;
            }
            let mut e = g.extras_mut();
            e.pattern_tiles = true;
            e.outlined_text_stroke = n.extras().outlined_text_stroke;
        }
        pieces.push(Arc::new(g));
    }
    if !rest.is_empty() {
        pieces.push(plain(rest, usize::from(pieces.is_empty()))?);
    }
    let mut art = Node { kind: NodeKind::Group { children: pieces, clip: false }, appearance: Appearance::default().into(), ..n.clone() };
    dress_pieces(n, &mut art);
    Some(art)
}

// =====================================================================================
// Expansion
// =====================================================================================

/// Is this one of the live kinds?
pub fn is_live(n: &Node) -> bool {
    matches!(
        n.kind,
        NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
    )
}

/// Is this a live object whose parts never knock each other out, whatever its Knockout Group and
/// the group around it: an envelope, a gradient mesh, a repeat, a placed document or an Intertwine
/// group? The steps of a blend do as its setting says ([`Node::members_knock_out`]).
pub fn draws_as_one_element(n: &Node) -> bool {
    is_live(n) && !matches!(n.kind, NodeKind::Blend { .. })
}

/// The Knockout Group that a group taking the place of live object `n` needs to draw as `n` does.
/// `enclosing` is whether the objects around `n` knock each other out. The parts of an object that
/// [`draws_as_one_element`] never do, so On becomes Off, and so does Neutral when it would take on
/// the setting of a knockout group around it. A blend keeps its setting.
pub fn group_knockout(n: &Node, enclosing: bool) -> crate::Knockout {
    if draws_as_one_element(n) && n.knockout.resolve(enclosing) { crate::Knockout::Off } else { n.knockout }
}

/// Is this drawn and written as evaluated art: a live object ([`is_live`]) or a distorted image
/// ([`Node::image_quad`]), whose art is [`crate::image_quad::distorted_art`]. Effects and
/// container paint treat a distorted image as an image, not as live art.
pub fn is_drawn_live(n: &Node) -> bool {
    is_live(n) || n.is_distorted_image()
}

/// Mesh tessellation as flat-filled paths (no stroke): each patch cut `n`×`n`, its quads joined
/// where the color hardly changes ([`GradientMesh::pieces`]).
pub fn mesh_quad_nodes(m: &GradientMesh, n: usize) -> Vec<Node> {
    mesh_piece_nodes(m, m.pieces(n))
}

/// Turn all the pieces of a mesh into filled paths and carry over their source inks and mesh.
pub fn mesh_piece_nodes(m: &GradientMesh, pieces: Vec<MeshPiece>) -> Vec<Node> {
    let mut cutting = crate::appearance::Cutting::new(m);
    let art = cut_piece_nodes(m, pieces, &mut cutting);
    cutting.finish();
    art
}

/// [`mesh_piece_nodes`] for some of the pieces, those that `cutting` has not seen.
fn cut_piece_nodes(m: &GradientMesh, pieces: Vec<MeshPiece>, cutting: &mut crate::appearance::Cutting) -> Vec<Node> {
    let mut patch = None;
    let mut sources = None;
    let mut corner_inks = None;
    let mut has_linked_ink = false;
    pieces
        .into_iter()
        .map(|q| {
            // Pieces of one patch share attribution, including after envelopes move them.
            if patch != Some(q.patch) {
                let (r, c) = q.patch;
                let corners = [m.idx(r, c), m.idx(r, c + 1), m.idx(r + 1, c), m.idx(r + 1, c + 1)];
                sources = crate::symbol_overrides::source_inks(|| corners.into_iter().flat_map(|i| m.points[i].inks()).collect());
                has_linked_ink = sources.is_some()
                    && corners.into_iter().any(|i| {
                        let point = &m.points[i];
                        point.swatch.is_some() && point.tint > 0.0
                    });
                corner_inks = crate::appearance::kept_corners(|| {
                    corners.map(|i| {
                        let p = &m.points[i];
                        (p.color, p.swatch.clone(), p.tint)
                    })
                });
                patch = Some(q.patch);
            }
            let lost = sources.as_ref().filter(|_| has_linked_ink && matches!(q.paint, Paint::Solid { swatch: None, .. })).cloned();
            let mesh_inks = corner_inks.as_ref().and_then(|corners| crate::MeshInks::new(&q.paint, corners, q.uv)).map(Arc::new);
            let mesh_source = cutting.piece(&q.paint, q.opacity);
            let mut ap = Appearance::default();
            let mut fl = FillLayer::new(q.paint);
            fl.source_inks = sources.clone();
            (fl.mesh_inks, fl.mesh_source) = (mesh_inks, mesh_source);
            fl.opacity = q.opacity;
            ap.items.push(AppearanceItem::Fill(fl));
            let mut node = Node::path(NodeId(0), PathData::single(SubPath::polyline(&q.pts, true)), ap);
            if lost.is_some() {
                node.extras_mut().mesh_ink_sources = lost;
            }
            node
        })
        .collect()
}

/// One level of evaluation of a live object (non-live nodes return themselves). Blend steps and
/// envelope results may still contain live objects (e.g. a blend of two meshes).
pub fn expand_live(n: &Node) -> Vec<Node> {
    expand_live_with(n, None)
}

pub fn expand_live_with(n: &Node, outline: Outliner) -> Vec<Node> {
    expand_live_hooks(n, outline.into())
}

/// [`expand_live_with`] with everything an envelope can ask of the crates above (see [`Hooks`]).
pub fn expand_live_hooks(n: &Node, hooks: Hooks) -> Vec<Node> {
    let _charging = RepeaterCharging::enter(n);
    if let Some(art) = RepeaterWork::charged(n, || expand_live_hooks(n, hooks)) {
        return art;
    }
    let _generating = Generating::enter();
    if !hooks.reserve.is_none_or(|charge| charge(0)) {
        return vec![];
    }
    let left_out = LEFT_OUT.get();
    let art = match &n.kind {
        NodeKind::Envelope { content, kind, fidelity, options, frame, .. } => expand_envelope(content, kind, *fidelity, *options, **frame, hooks),
        _ => expand_other_live(n, hooks),
    };
    // Art refused in a member can leave the whole object out, as in an envelope.
    if art.is_empty() && LEFT_OUT.get() != left_out {
        left_out_since(left_out, n, hooks);
    }
    art
}

/// [`expand_live_hooks`] for any object but an envelope. Not inlined, so that envelopes in one another keep
/// nothing of this on the stack.
#[inline(never)]
fn expand_other_live(n: &Node, hooks: Hooks) -> Vec<Node> {
    let reserve = |nodes| hooks.reserve.is_none_or(|charge| charge(nodes));
    match &n.kind {
        NodeKind::Blend { children, spec } => {
            let mut counted = None;
            if let Some(charge) = hooks.reserve {
                // Counting can turn the keys' strokes, so reserve the keys in both budgets before it.
                let keys_cost = blend_cost(children, &[]);
                if !charge(keys_cost) || !PlacementBudget::reserve(keys_cost) {
                    return vec![];
                }
                let blend = crate::blend::CountedBlend::new(children, spec);
                if !charge(blend_cost(children, &blend.steps).saturating_sub(keys_cost)) {
                    return vec![];
                }
                counted = Some(blend);
            }
            let placing = PlacementBudget::active().then_some(PlacementBudget::reserve as fn(usize) -> bool);
            // All steps together are counted within one budget.
            let left = Cell::new(countable());
            crate::blend::blend_expand_measured(children, spec, counted, placing, false, &|step| copy_anchors(step, hooks, &left)).unwrap_or_default()
        }
        NodeKind::Mesh(m) => {
            const SUBDIVISION: usize = 8;
            if let Some(reserve) = hooks.reserve {
                let mut art = Vec::new();
                let mut cutting = crate::appearance::Cutting::new(m);
                let complete = m.try_piece_patches(SUBDIVISION, reserve, |pieces| art.extend(cut_piece_nodes(m, pieces, &mut cutting)));
                cutting.finish();
                return if complete { art } else { vec![] };
            }
            mesh_quad_nodes(m, SUBDIVISION)
        }
        NodeKind::Repeat(r) => {
            // Both budgets are charged for every copy before any is made.
            let charge = |cost| reserve(cost) && PlacementBudget::reserve(cost);
            let bounded = hooks.reserve.is_some() || PlacementBudget::active();
            let left = Cell::new(countable());
            let mut art = r.expand_measured(hooks.symbols, &|n| copy_anchors(n, hooks, &left), if bounded { Some(&charge) } else { None });
            // The group carrying the boundary's distortion effects takes the Repeater's id, which
            // seeds Random in a Transform effect, as it does once Expand makes it the Repeater.
            if r.distorted()
                && let [group] = art.as_mut_slice()
            {
                group.id = n.id;
                if hooks.mark_repeater_copies {
                    group.extras_mut().repeater_copies = true;
                }
            }
            art
        }
        // A clipping path clips by the frame, whether or not the file can be read. The frame has
        // the object's effects, as a path in the same place has its own.
        NodeKind::PlacedDocument(p) if hooks.clipping => {
            if !reserve(1) {
                return vec![];
            }
            vec![Node::path(n.id, p.frame(), Appearance { effects: n.appearance.effects.clone(), ..Default::default() })]
        }
        NodeKind::PlacedDocument(p) => p.art_in_budget(n, hooks.symbols, hooks.reserve, hooks.placed_art).into_iter().collect(),
        NodeKind::Intertwine { children } if PlacementBudget::active() => {
            crate::intertwine::expand_bounded(children, PlacementBudget::reserve, hooks.reserve).unwrap_or_default()
        }
        NodeKind::Intertwine { children } => crate::intertwine::expand_budgeted(children, hooks.reserve),
        NodeKind::Image(_) if n.is_distorted_image() => {
            let density = hooks.density.unwrap_or(crate::image_quad::Density::PAGE);
            crate::image_quad::distorted_art_budgeted(n, density, hooks.reserve).into_iter().collect()
        }
        _ => vec![n.clone()],
    }
}

/// The most objects that may be evaluated to count the anchors of the copies of one live object
/// ([`copy_anchors`]): what the running budgets have left, as they would refuse copies of more.
fn countable() -> usize {
    let left = GENERATED_LEFT.get().unwrap_or_else(max_generated);
    if PlacementBudget::active() { left.min(PlacementBudget::left()) } else { left }
}

/// The anchors that a copy of `n` holds once the live objects in it are evaluated: type in an
/// envelope, a placed document and a gradient mesh hold none before. The copies that the live objects
/// in it make are left out, as they take room when they are made ([`super::with_copy_room`]).
/// Evaluating `n` to count them spends none of the budgets of the art itself, but the objects that
/// `left` still allows. Art that passes them has no room.
fn copy_anchors(n: &Node, hooks: Hooks, left: &Cell<usize>) -> usize {
    let none = std::collections::HashSet::new();
    if hooks.copy_anchors.is_none() && !subtree_has_drawn_live(n) {
        return super::drawn_anchors(n, &none);
    }
    let count = || match hooks.copy_anchors {
        Some(count) => count(n),
        None => super::drawn_anchors(&expand_deep_hooks(n, Hooks { reserve: None, live_member: None, ..hooks }), &none),
    };
    let refusals = generation_refusals();
    let anchors = super::without_copies(|| {
        without_second_charge(refusals, || {
            let outer = GENERATED_LEFT.replace(Some(left.get()));
            let anchors = count();
            left.set(GENERATED_LEFT.replace(outer).unwrap_or(0));
            note_budget_restored();
            anchors
        })
    });
    if generation_refusals() == refusals { anchors } else { usize::MAX }
}

/// Reserve all key copies and bound the size of each interpolated step, `steps` of them between
/// each pair of keys, before making any.
fn blend_cost(keys: &[Arc<Node>], steps: &[usize]) -> usize {
    let keys_cost = keys.iter().map(|k| k.count_with_masks()).sum::<usize>();
    keys.windows(2)
        .zip(steps)
        .filter(|(_, steps)| **steps != 0)
        .fold(keys_cost, |total, (pair, steps)| total.saturating_add(steps.saturating_mul(blend_step_cost(&pair[0], &pair[1]))))
}

/// Bound the objects held by one step using the same member pairs as interpolation.
fn blend_step_cost(a: &Node, b: &Node) -> usize {
    if let Some(pairs) = crate::blend::member_pairs_of(a, b) {
        return pairs.into_iter().fold(1usize, |total, (a, b)| {
            let cost = match (a, b) {
                (Some(x), Some(y)) => blend_step_cost(x, y),
                // An unmatched member interpolates against its collapsed copy, so it can expand as a
                // pair of itself does (a compound split into one member per contour).
                (Some(n), None) | (None, Some(n)) => blend_step_cost(n, n).max(n.count_with_masks()),
                (None, None) => 0,
            };
            total.saturating_add(cost)
        });
    }
    match (&a.kind, &b.kind) {
        // Compound interpolation can split the contours into individual members.
        (NodeKind::Compound { children: a, .. }, NodeKind::Compound { children: b, .. }) => {
            let contours = |nodes: &[Arc<Node>]| nodes.iter().filter_map(|n| n.path_data()).map(|p| p.subpaths.len()).sum::<usize>();
            1 + contours(a).max(contours(b))
        }
        _ => a.count_with_masks().max(b.count_with_masks()),
    }
}

/// A live object evaluated into a group (keeping the object's id, name and transparency).
pub fn expanded_group(n: &Node, outline: Outliner) -> Node {
    expanded_group_hooks(n, outline.into())
}

/// Like [`expanded_group_hooks`], with a generation budget for placed copies and image warps.
/// Return the group and its object count, or `None` if the budget is exceeded.
pub fn expanded_group_bounded(n: &Node, hooks: Hooks, mut limit: usize) -> Option<(Node, usize)> {
    expanded_group_charged(n, hooks, &mut limit)
}

/// Like [`expanded_group_bounded`], debiting generation reservations even when evaluation
/// refuses the expansion or the caller discards the returned group.
pub fn expanded_group_charged(n: &Node, hooks: Hooks, left: &mut usize) -> Option<(Node, usize)> {
    with_placement_work(left, || {
        let group = expanded_group_hooks(n, hooks);
        let used = group.count_with_masks();
        (group, used)
    })
}

/// Expand a Repeat for editing, keeping source IDs until the caller assigns each copy fresh IDs.
pub fn expanded_repeat_group_charged(n: &Node, doc: &crate::Document, left: &mut usize) -> Option<(Node, usize)> {
    let NodeKind::Repeat(repeat) = &n.kind else { return None };
    with_placement_work(left, || {
        let group = expanded_group_from(n, || repeat.expand_bounded(Some(doc), true, PlacementBudget::reserve).unwrap_or_default());
        let used = group.count_with_masks();
        (group, used)
    })
}

/// [`expanded_repeat_group_charged`] with each copy drawing `drawn` in place of the repeated art:
/// one node for each repeated source ([`crate::RepeatSpec::repeated`]), in the same order. The
/// copies go where the repeated art places them. `None` for another number of nodes too.
pub fn expanded_repeat_group_drawing(n: &Node, doc: &crate::Document, drawn: Vec<Arc<Node>>, left: &mut usize) -> Option<(Node, usize)> {
    let NodeKind::Repeat(repeat) = &n.kind else { return None };
    if drawn.len() != repeat.repeated().len() {
        return None;
    }
    with_placement_work(left, || {
        let group = expanded_group_from(n, || repeat.expand_drawing_bounded(Some(doc), drawn, PlacementBudget::reserve).unwrap_or_default());
        let used = group.count_with_masks();
        (group, used)
    })
}

/// Evaluate placed art with a work limit. Charge the greater of the work reserved by hooks
/// and the caller's count of newly constructed nodes, even when placement is refused.
pub fn with_placement_work<T>(left: &mut usize, build: impl FnOnce() -> (T, usize)) -> Option<(T, usize)> {
    placement_work(left, false, build)
}

/// [`with_placement_work`] for the art that `build` makes of live objects, whose anchors come off
/// `left` beside its objects, those of its opacity masks included.
pub fn with_placement_size(left: &mut usize, build: impl FnOnce() -> Node) -> Option<Node> {
    let made = placement_work(left, true, || {
        let art = build();
        let used = placement_size(&art);
        (art, used)
    });
    made.map(|(art, _)| art)
}

/// [`with_placement_work`], whose limit counts anchors too with `anchors` ([`placement_counts_anchors`]).
fn placement_work<T>(left: &mut usize, anchors: bool, build: impl FnOnce() -> (T, usize)) -> Option<(T, usize)> {
    let limit = *left;
    let _budget = PlacementBudget::enter(limit, anchors);
    let copies_refused = COPY_WORK_LEFT.get().is_some_and(|work| work.refused);
    let (art, used) = build();
    // A copy that is refused in this work refuses this limit, and not the one around it.
    COPY_WORK_LEFT.set(COPY_WORK_LEFT.get().map(|work| CopyWork { refused: copies_refused, ..work }));
    let reserved = limit - PlacementBudget::left();
    if PlacementBudget::refused() {
        *left -= reserved;
        return None;
    }
    *left -= reserved.max(used).min(limit);
    (used <= limit).then_some((art, used))
}

/// The copies that effects make in paths hold at most this many times the objects that a
/// [`with_placement_work_limiting_copies`] may make. An evaluation can make a copy more than once: to
/// measure it, to draw it, and for an effect after it.
const COPY_WORK: usize = 4;

/// What the copies that effects make in paths may hold ([`with_placement_work_limiting_copies`]).
#[derive(Clone, Copy)]
struct CopyWork {
    /// The most subpaths that one path with its copies has.
    path: usize,
    /// The subpaths that all copies may still have.
    left: usize,
    /// Whether a copy exceeds either limit.
    refused: bool,
}

std::thread_local! {
    /// The limit on copies in paths, `None` when none runs. Placement limits inside the one that it
    /// belongs to share it.
    static COPY_WORK_LEFT: std::cell::Cell<Option<CopyWork>> = const { std::cell::Cell::new(None) };
}

/// Puts [`COPY_WORK_LEFT`] back when it is dropped.
struct RestoreCopyWork(Option<CopyWork>);

impl RestoreCopyWork {
    /// Run `work` in place of the limit running here until this is dropped.
    fn replacing(work: Option<CopyWork>) -> Self {
        Self(COPY_WORK_LEFT.replace(work))
    }
}

impl Drop for RestoreCopyWork {
    fn drop(&mut self) {
        COPY_WORK_LEFT.set(self.0);
    }
}

/// [`with_placement_work`] that also limits the copies that effects make in paths, before they are
/// made. They take nothing from `left`, which counts the objects of the result. The art is refused when
/// a path with its copies has more subpaths than `left`, also when a later effect or the outline of a
/// stroke would join them, and when all copies have more than [`COPY_WORK`] times as many.
pub fn with_placement_work_limiting_copies<T>(left: &mut usize, build: impl FnOnce() -> (T, usize)) -> Option<(T, usize)> {
    let _outer = RestoreCopyWork::replacing(Some(CopyWork { path: *left, left: left.saturating_mul(COPY_WORK), refused: false }));
    with_placement_work(left, build)
}

/// `n` with every live object in it replaced by plain geometry ([`expand_deep`]), to measure it.
/// `None` when that makes more than `limit` objects and anchors. An evaluation running on this
/// thread keeps its own budgets and its count of refusals, and its room for copies
/// ([`super::with_copy_room`]) neither limits the measured art nor is taken by it.
pub(crate) fn expanded_for_measuring(n: &Node, outline: Outliner, limit: usize) -> Option<Node> {
    let _copies = RestoreCopyWork::replacing(None);
    let (left, refusals, left_out) = (GENERATED_LEFT.replace(None), GENERATION_REFUSALS.get(), LEFT_OUT.get());
    let budget = PlacementBudget::enter(limit, true);
    let art = super::without_copy_room(|| expand_deep(n, outline));
    let over = PlacementBudget::refused();
    drop(budget);
    GENERATED_LEFT.set(left);
    LEFT_OUT.set(left_out);
    let refused = GENERATION_REFUSALS.replace(refusals) != refusals;
    (!over && !refused).then_some(art)
}

/// [`with_placement_work`] inside a placement limit that may already be running: `build` gets no
/// more than either limit has left, and its work comes out of both. The running limit refuses art
/// from then on only when it was the smaller of the two. It limits the work ([`counts_work`]), what
/// `build` counts in art that is refused included.
pub fn with_inner_placement_work<T>(left: &mut usize, build: impl FnOnce() -> (T, usize)) -> Option<(T, usize)> {
    let outer = PLACEMENT_BUDGET.get();
    let limit = outer.map_or(*left, |work| if work.refused { 0 } else { work.left.min(*left) });
    let mut room = limit;
    let made = with_placement_work(&mut room, || {
        PlacementBudget::count_work();
        let (art, used) = build();
        PlacementBudget::charge_generated(used.saturating_sub(limit - PlacementBudget::left()));
        (art, used)
    });
    let spent = limit - room;
    if outer.is_some() {
        PlacementBudget::reserve(spent);
        if made.is_none() && limit < *left {
            PlacementBudget::refuse();
        }
    }
    *left -= spent;
    made
}

/// What `build` makes while it may reserve at most `room` objects ([`reserve_placement_work`]), or `None`
/// once it asks for more. What it reserves also comes out of a placement limit that is already running,
/// which still takes art after an object room refusal. A copy limit refusal also refuses the running
/// placement limit. A running limit that has refused art, has no more than `room` left, or counts
/// anchors or work ([`counts_work`]) applies alone. In that case this returns `Some(build())`.
pub fn within_placement_room<T>(room: usize, build: impl FnOnce() -> T) -> Option<T> {
    let limit = match PLACEMENT_BUDGET.get() {
        Some(outer) if outer.refused || outer.anchors || outer.work || outer.left <= room => return Some(build()),
        _ => PlacementWork { left: room, refused: false, anchors: false, work: false },
    };
    let budget = PlacementBudget::replace(Some(limit));
    let made = build();
    let (spent, refused) = (room.saturating_sub(PlacementBudget::left()), PlacementBudget::refused());
    drop(budget);
    PlacementBudget::reserve(spent);
    if running_copy_work().is_some_and(|work| work.refused) {
        PlacementBudget::refuse();
    }
    (!refused).then_some(made)
}

/// What `build` makes. Inside a placement limit, the objects that `count` finds in it are charged
/// as far as `build` did not reserve them, and the result is `None` once the limit refuses. They are
/// made by then: those that do not fit take all that the limit has left.
pub fn charging_unreserved<T>(build: impl FnOnce() -> T, count: impl FnOnce(&T) -> usize) -> Option<T> {
    let before = PlacementBudget::left();
    let made = build();
    if !PlacementBudget::active() {
        return Some(made);
    }
    let reserved = before.saturating_sub(PlacementBudget::left());
    PlacementBudget::charge_generated(count(&made).saturating_sub(reserved)).then_some(made)
}

/// [`expanded_group`] with [`Hooks`].
pub fn expanded_group_hooks(n: &Node, hooks: Hooks) -> Node {
    let unmasked;
    let n = if hooks.without_masks && n.extras().mask.is_some() {
        unmasked = n.clone().with_mask(None);
        &unmasked
    } else {
        n
    };
    expanded_group_from(n, || expand_live_hooks(n, hooks))
}

/// [`expanded_group_hooks`] for a clipping path, counted against [`MAX_GENERATED`]. The placement
/// budget pays once for each object: what the evaluation reserved is not charged again. `None`
/// when either limit refuses it.
pub fn expanded_clip_group(n: &Node, hooks: Hooks) -> Option<Node> {
    let before = PlacementBudget::left();
    let art = expanded_group_hooks(n, hooks);
    let fits = !PlacementBudget::active() || {
        let reserved = before - PlacementBudget::left();
        let uncharged = placement_size(&art).saturating_sub(reserved);
        PlacementBudget::charge_generated(uncharged)
    };
    Generating::charge_after_placement(art.count(), fits).then_some(art)
}

fn expanded_group_from(n: &Node, expand: impl FnOnce() -> Vec<Node>) -> Node {
    let _generating = Generating::enter();
    let one_group = matches!(&n.kind, NodeKind::Repeat(r) if r.expands_to_one_group());
    if PlacementBudget::active() {
        let mask = n.extras().mask.as_ref().map_or(0, |m| placement_size(&m.art));
        // A clipped or distorted Repeater's expansion already includes the group that becomes its root.
        if !PlacementBudget::reserve(mask.saturating_add(usize::from(!one_group))) {
            return Node::group(n.id, vec![]);
        }
    }
    expanded_group_with_children(n, expand())
}

/// `n` evaluated into a group of `expanded`, with `n`'s id, name, visibility, lock, transparency
/// and opacity mask, marked as a graph's copy of a design
/// ([`crate::NodeExtras::graph_design_art`]) and as a clipping path when `n` is one. Its effects and
/// other extras are left to the caller. A Repeater that expands
/// to one group ([`crate::RepeatSpec`]'s clip or distortion group) becomes that group, which keeps
/// the boundary's distortion effects it carries. The group has the Knockout Group that
/// [`group_knockout`] gives outside a knockout group.
pub fn expanded_group_with_children(n: &Node, mut expanded: Vec<Node>) -> Node {
    let one_group = |r: &crate::RepeatSpec| r.expands_to_one_group() && (r.distorted() || expanded[0].clips());
    let mut g = if expanded.len() == 1 && matches!(&n.kind, NodeKind::Repeat(r) if one_group(r)) {
        let mut root = expanded.remove(0);
        root.id = n.id;
        root
    } else {
        Node::new(n.id, NodeKind::Group { children: expanded.into_iter().map(Arc::new).collect(), clip: false })
    };
    g.name = n.name.clone();
    g.visible = n.visible;
    g.locked = n.locked;
    g.opacity = n.opacity;
    g.blend = n.blend;
    g.isolate = n.isolate;
    g.knockout = group_knockout(n, false);
    // Knocking out opaque blend steps changes nothing: don't make the outputs work for it.
    if matches!(n.kind, NodeKind::Blend { .. }) && g.knockout == crate::Knockout::On && !crate::blend::knockout_shows(&g) {
        g.knockout = crate::Knockout::Off;
    }
    g.knockout_shape = n.knockout_shape;
    g.extras_mut().mask = n.extras().mask.clone();
    g.extras_mut().design_mask_link = n.extras().design_mask_link;
    if n.extras().graph_design_art {
        g.extras_mut().graph_design_art = true;
    }
    if n.is_clipping_path() {
        g.set_clipping_path(true);
    }
    g
}

/// Blend `n` as a plain group of its keys and steps that draws as `n` does, with its id, look and
/// extras. `charge` takes the objects it makes; `None` when it refuses them. The blend then stays
/// live and is charged when it is drawn, so the limits running here get back what they took for it,
/// unless the placement limit has refused art.
pub fn blend_as_group(n: &Node, charge: &dyn Fn(usize) -> bool) -> Option<Node> {
    let (repeaters, placement) = (RepeaterCharges::now(), PLACEMENT_BUDGET.get());
    let art = expand_live_hooks(n, Hooks { reserve: Some(charge), ..Default::default() });
    if art.is_empty() {
        if !PlacementBudget::refused() {
            repeaters.take_back();
            note_budget_restored();
            PLACEMENT_BUDGET.set(placement);
        }
        return None;
    }
    let mut g = expanded_group_with_children(n, art);
    g.extras = n.extras.clone();
    g.bbox_angle = n.bbox_angle;
    g.take_effects_as_group(n);
    Some(g)
}

/// [`blend_as_group`] for a group that is only compared with other art. The limits of an evaluation
/// running on this thread neither refuse the group nor are charged for it, as in
/// [`expanded_for_measuring`]. `None` when `charge` or the limit on generated objects refuses it.
pub(crate) fn blend_as_group_to_compare(n: &Node, charge: &dyn Fn(usize) -> bool) -> Option<Node> {
    let (left, refusals, left_out) = (GENERATED_LEFT.replace(None), GENERATION_REFUSALS.get(), LEFT_OUT.get());
    let repeaters = RestoreRepeaterWork(REPEATER_WORK.replace(None));
    let placement = PlacementBudget::replace(None);
    let group = super::without_copy_room(|| blend_as_group(n, charge));
    drop((repeaters, placement));
    GENERATED_LEFT.set(left);
    LEFT_OUT.set(left_out);
    let refused = GENERATION_REFUSALS.replace(refusals) != refusals;
    group.filter(|_| !refused)
}

/// Recursively replace every live object in `n` by plain geometry (for exporters).
pub fn expand_deep(n: &Node, outline: Outliner) -> Node {
    expand_deep_hooks(n, outline.into())
}

/// [`expand_deep`] with [`Hooks`]. The objects live art makes here count against one
/// [`MAX_GENERATED`] ([`Generating`]): blends of blends kept their inner blends live, and each
/// copy expanded on its own, so step counts capped one by one multiplied. Past it, live art
/// expands to nothing. The effects of the live objects are left out, except those inside `n` that
/// [`Hooks::live_member`] gives as the art they draw with them, or [`Hooks::clip_region`] as the
/// region they clip to. When `n` itself [`draws_as_one_element`], its group has Knockout Group Off
/// whatever its own setting, so its parts do not knock each other out in a knockout group either.
/// The art of a live object inside `n` has its attributes and its mode in a compound shape
/// ([`Node::stand_in_for`]), and that of a distorted image also has its text wrap options; those of
/// `n` itself are left to the caller.
pub fn expand_deep_hooks(n: &Node, hooks: Hooks) -> Node {
    expand_deep_drawing(n, hooks, false, true)
}

/// Evaluate live art while retaining mounted placements for a writer that draws them in local space.
pub fn expand_deep_mounted_hooks(n: &Node, hooks: Hooks) -> Node {
    expand_deep_drawing(n, hooks, true, true)
}

/// `enclosing` is whether the objects around `n` can knock each other out: true for the object
/// being expanded, as nothing here tells what is around it.
fn expand_deep_drawing(n: &Node, hooks: Hooks, keep_mounted: bool, enclosing: bool) -> Node {
    if hooks.skips(n) {
        return n.clone();
    }
    let _charging = RepeaterCharging::enter(n);
    let _hidden = hooks.enter_if_hidden(n);
    let _generating = Generating::enter();
    if keep_mounted
        && let NodeKind::PlacedDocument(p) = &n.kind
        && hooks.symbols.and_then(|doc| doc.mounted_placement(p)).is_some()
    {
        // The writer charges the artwork when it draws this placement.
        return n.clone();
    }
    let mut out = if is_drawn_live(n) {
        let before = PlacementBudget::left();
        let left_out = LEFT_OUT.get();
        let mut g = {
            let _unfinished = Unfinished::enter();
            expanded_group_hooks(n, Hooks { in_knockout: None, ..hooks })
        };
        let count = g.count();
        // A budget that counts anchors takes only what the expansion did not reserve itself.
        let placed = if placement_counts_anchors() { placement_size(&g).saturating_sub(before - PlacementBudget::left()) } else { count };
        if !Generating::charge_after_placement(count, PlacementBudget::reserve(placed)) {
            left_out_since(left_out, n, hooks);
            let mut empty = Node::new(n.id, NodeKind::Group { children: vec![], clip: false });
            empty.extras_mut().clipping = n.is_clipping_path();
            return empty;
        }
        if let Some(enclosing) = hooks.in_knockout {
            let steps = matches!(n.kind, NodeKind::Blend { .. }) && n.knockout.resolve(enclosing) && crate::blend::knockout_shows(&g);
            g.knockout = if steps { crate::Knockout::On } else { crate::Knockout::Off };
        } else if draws_as_one_element(n) {
            g.knockout = group_knockout(n, enclosing);
        }
        g
    } else {
        n.clone()
    };
    let hooks = Hooks { in_knockout: hooks.in_knockout.map(|enclosing| out.knocks_out(enclosing)), ..hooks };
    let geometry_children = geometry_children(&out);
    let clip_at = out.clipping_path_index();
    let knocks_out = !draws_as_one_element(n) && out.knocks_out(enclosing);
    let _raised = hooks.mark_raised_in(&out);
    if let Some(ch) = out.children_mut() {
        for (index, c) in ch.iter_mut().enumerate() {
            if hooks.reserve.is_some() && !geometry_children(index) && !c.visible {
                continue;
            }
            if !hooks.reserve.is_none_or(|reserve| reserve(0)) {
                break;
            }
            // A distorted image with fills, strokes or effects of its own stays an image: whoever
            // draws the art draws it with them, as it draws a distorted image anywhere else.
            if c.is_distorted_image() && !(c.appearance.items.is_empty() && c.appearance.effects.is_empty()) {
                continue;
            }
            let supplies_region = hooks.clipping || Some(index) == clip_at;
            if hooks.keep_distorted_images && c.is_distorted_image() && !supplies_region {
                continue;
            }
            if subtree_has_drawn_live(c) {
                if draws_as_one_element(c) && c.knockout != group_knockout(c, knocks_out) {
                    Arc::make_mut(c).knockout = group_knockout(c, knocks_out);
                }
                let hooks = hooks.members_of(n).member(Some(index) == clip_at);
                let _hidden = hooks.enter_if_hidden(c);
                // The group of a live object's art does not take the object's own effects, so an
                // object with geometry effects gives its region instead.
                // So does a group whose Pathfinder operation takes such an object.
                let gives_region = is_live(c) || matches!(c.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. });
                let clips_by = hooks.clipping && gives_region && (c.visible || geometry_children(index)) && !hooks.skips(c);
                let region = hooks.clip_region.filter(|_| clips_by).and_then(|h| h(c));
                let mut art = region.or_else(|| live_member_art(c, hooks)).unwrap_or_else(|| {
                    let _entered = hooks.enter_member.and_then(|enter| enter(c));
                    expand_deep_drawing(c, hooks, keep_mounted, knocks_out)
                });
                art.stand_in_for(c);
                if c.is_distorted_image() {
                    let _ = art.take_text_wrap(c);
                }
                *c = Arc::new(art);
            }
        }
    }
    out
}

/// Live object `n`, a clipping path or art in one, evaluated one level with its own effects and its
/// mode in a compound shape, and the placed documents among its art as their frames
/// ([`Node::with_placed_frames`]), with `region_only` those that add to the region alone. Live art
/// without placed documents stays live. Past the limits of [`expanded_clip_group`] it is empty.
pub(crate) fn expanded_with_placed_frames(n: &Node, text: Outliner, region_only: bool) -> Node {
    let _generating = Generating::enter();
    // `text` gives the shapes that type clips to, which are on the plane of type in perspective.
    let hooks = Hooks {
        outline: text,
        on_plane: Some(&|_, _| true),
        clipping: true,
        takes_shapes: Some(crate::intertwine::takes_shapes),
        ..Default::default()
    };
    let Some(mut art) = expanded_clip_group(n, hooks) else {
        return Node::group(n.id, vec![]);
    };
    if let Some(framed) = art.placed_frames_pass(text, region_only) {
        art = framed;
    }
    // The effects of a distorted Repeater's boundary run before its own. A Pathfinder effect acts on
    // the members of a group or layer and leaves a live object as it is, so the group drops it.
    art.appearance.effects.extend(n.appearance.effects.iter().filter(|e| !e.id.starts_with("pathfinder.")).cloned());
    art.set_clipping_path(n.is_clipping_path());
    art.take_shape_mode(n);
    art
}

/// The art [`Hooks::live_member`] gives for `n`, a member of the art being evaluated. The objects
/// that evaluating `n` inside the hook does not charge, such as the copies its effects make, count
/// against [`MAX_GENERATED`] here. Past it, the art is empty.
fn live_member_art(n: &Node, hooks: Hooks) -> Option<Node> {
    if hooks.clipping || !n.visible || !is_live(n) {
        return None;
    }
    let hook = hooks.live_member?;
    let left_out = LEFT_OUT.get();
    let left = GENERATED_LEFT.get().unwrap_or(0);
    let art = hook(n, hooks.outline_at_depth.map_or(0, |o| o.level))?;
    let charged = left.saturating_sub(GENERATED_LEFT.get().unwrap_or(0));
    if !Generating::charge(art.count().saturating_sub(charged)) {
        left_out_since(left_out, n, hooks);
        return Some(Node::new(n.id, NodeKind::Group { children: vec![], clip: false }));
    }
    Some(art)
}

/// Whether the member of `n` at an index supplies geometry to `n` even when hidden: any contour of a
/// compound path, and the clipping path of a clip.
fn geometry_children(n: &Node) -> impl Fn(usize) -> bool + use<> {
    let contours = matches!(n.kind, NodeKind::Compound { .. });
    let clip_at = n.clipping_path_index();
    move |index| contours || Some(index) == clip_at
}

/// Most objects one evaluation of live art (an expansion, an envelope's mapping and everything
/// inside them) may make.
pub const MAX_GENERATED: usize = 4_000_000;

/// The limit in place of [`MAX_GENERATED`] while [`with_max_generated`] runs, in every thread.
#[cfg(feature = "generated-limit")]
static GENERATED_LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(MAX_GENERATED);

/// [`MAX_GENERATED`], or the lower limit that a test runs with (the `generated-limit` feature,
/// dev-dependencies only).
pub fn max_generated() -> usize {
    #[cfg(feature = "generated-limit")]
    return GENERATED_LIMIT.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "generated-limit"))]
    MAX_GENERATED
}

/// What `run` gives when [`max_generated`] is `limit`, or [`MAX_GENERATED`] when that is less. The
/// limit holds for the whole process, as an export can use more threads than this one, so it also
/// changes what the tests beside this one make. A unit test that uses it runs in a process of its own
/// (the `generated-limit` feature, dev-dependencies only).
#[cfg(feature = "generated-limit")]
pub fn with_max_generated<T>(limit: usize, run: impl FnOnce() -> T) -> T {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            GENERATED_LIMIT.store(self.0, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let _restore = Restore(GENERATED_LIMIT.swap(limit.min(MAX_GENERATED), std::sync::atomic::Ordering::Relaxed));
    run()
}

/// Share one budget across a drawn expansion and the live objects it draws later.
pub fn with_generation_budget<T>(limit: usize, run: impl FnOnce() -> T) -> T {
    let _generating = Generating::with_limit(limit);
    run()
}

/// Run within both `left` and the active generation budget, charging both for the objects spent.
pub fn with_inner_generation_budget<T>(left: &mut usize, run: impl FnOnce() -> T) -> T {
    let outer = GENERATED_LEFT.get();
    let limit = outer.map_or(*left, |remaining| remaining.min(*left));
    let unfinished = UNFINISHED_FROM.get();
    if let Some(outer) = outer {
        // Preserve the work already spent on the unfinished object.
        UNFINISHED_FROM.set(unfinished.map(|from| limit + from.saturating_sub(outer)));
    }
    GENERATED_LEFT.set(Some(limit));
    let _budget = InnerGenerationBudget { left, outer, limit, unfinished };
    run()
}

struct InnerGenerationBudget<'a> {
    left: &'a mut usize,
    outer: Option<usize>,
    limit: usize,
    unfinished: Option<usize>,
}

impl Drop for InnerGenerationBudget<'_> {
    fn drop(&mut self) {
        let spent = self.limit.saturating_sub(GENERATED_LEFT.get().unwrap_or(0));
        *self.left -= spent;
        GENERATED_LEFT.set(self.outer.map(|remaining| remaining - spent));
        UNFINISHED_FROM.set(self.unfinished);
    }
}

/// Charge deferred artwork drawn inside a generation budget.
pub fn charge_generated(n: usize) -> bool {
    Generating::charge(n)
}

/// Charge the generation budget and leave placement to the caller that reserves the objects.
/// A generation refusal also ends the placement.
pub fn charge_generated_only(n: usize) -> bool {
    Generating::charge_unplaced(n)
}

std::thread_local! {
    /// What is left of [`MAX_GENERATED`] for the evaluation running on this thread; `None` outside
    /// one.
    static GENERATED_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// What [`GENERATED_LEFT`] was before the live object whose finished art is charged next
    /// ([`Unfinished`]); `None` outside one.
    static UNFINISHED_FROM: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// How often [`Generating::charge`] has refused objects on this thread.
    static GENERATION_REFUSALS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many budgets have started on this thread.
    static BUDGETS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The number of the innermost budget running on this thread ([`budget_running`]).
    static BUDGET: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How often a budget on this thread has got back what was taken from it ([`note_budget_restored`]).
    static BUDGETS_RESTORED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many objects those refusals left out, in the running [`counting_left_out`].
    static LEFT_OUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// What the placed files hold ([`crate::placed_document::held_objects`]), for the running
    /// [`counting_left_out`]; `None` outside one.
    static FILES_HOLD: std::cell::Cell<Option<std::collections::HashMap<String, u64>>> = const { std::cell::Cell::new(None) };
}

/// The number of a budget that is running ([`budget_running`]). It holds the number of the budget
/// around it and gives it back when it is dropped.
struct BudgetNumber(u64);

impl BudgetNumber {
    fn start() -> Self {
        BUDGETS.set(BUDGETS.get().wrapping_add(1));
        Self(BUDGET.replace(BUDGETS.get()))
    }
}

impl Drop for BudgetNumber {
    fn drop(&mut self) {
        BUDGET.set(self.0);
    }
}

/// Count a refusal ([`generation_refusals`]). It leaves out one object until [`left_out_since`] says
/// otherwise.
fn count_refusal() {
    GENERATION_REFUSALS.set(GENERATION_REFUSALS.get().wrapping_add(1));
    LEFT_OUT.set(LEFT_OUT.get().saturating_add(1));
}

/// Count the whole of `n`, evaluated with `hooks`, as left out in place of what was counted since
/// `before`, the [`LEFT_OUT`] when its evaluation started: art refused inside `n` is part of it. In a
/// clipping path a placed document is its frame alone. Outside [`counting_left_out`] the count stays
/// as it is.
fn left_out_since(before: u64, n: &Node, hooks: Hooks) {
    if let Some(mut files) = FILES_HOLD.take() {
        let held = crate::placed_document::held_objects(n, hooks.symbols, hooks.clipping, &mut files);
        LEFT_OUT.set(before.saturating_add(held));
        FILES_HOLD.set(Some(files));
    }
}

/// Run `run` and return its result with how many objects live evaluation left out in it because they
/// did not fit in its budget: 0 when [`generation_refusals`] stays the same. An object that is left out
/// counts with everything it holds, and a placed document with the art of its file as the file has it,
/// so the count does not depend on what baking made of the art. Each copy that is left out counts.
/// Where only a part of an object is left out, as the pieces of a warped image, that is one object.
pub fn counting_left_out<T>(run: impl FnOnce() -> T) -> (T, u64) {
    /// The files and the count around this one, which takes the count of this one too.
    struct Scope(Option<std::collections::HashMap<String, u64>>, u64);

    impl Drop for Scope {
        fn drop(&mut self) {
            FILES_HOLD.set(self.0.take());
            LEFT_OUT.set(self.1.saturating_add(LEFT_OUT.get()));
        }
    }

    let _scope = Scope(FILES_HOLD.replace(Some(std::collections::HashMap::new())), LEFT_OUT.replace(0));
    let out = run();
    (out, LEFT_OUT.get())
}

/// How often live evaluation on this thread has left art out because it would make more objects
/// than its budget takes. A caller compares the count before and after an evaluation to learn
/// whether the art is complete.
pub fn generation_refusals() -> u64 {
    GENERATION_REFUSALS.get()
}

/// The budget that art evaluated on this thread now counts against: a number that differs for each
/// evaluation or placement of live art, and how often a budget has got back what was taken from it.
/// `None` while none is running. A budget keeps its number while others run inside it, so art it has
/// refused stays refused while both stay the same.
pub(crate) fn budget_running() -> Option<(u64, u64)> {
    (GENERATED_LEFT.get().is_some() || PlacementBudget::active()).then(|| (BUDGET.get(), BUDGETS_RESTORED.get()))
}

/// Count a budget that got back what was taken from it ([`budget_running`]).
fn note_budget_restored() {
    BUDGETS_RESTORED.set(BUDGETS_RESTORED.get().wrapping_add(1));
}

/// Count a refusal ([`generation_refusals`]) for kept art that an evaluation left incomplete, or for
/// art that a hook left out for a limit of its own. Takes nothing from the budget.
pub fn note_generation_refusal() {
    count_refusal();
}

/// Set the count back to `refusals`, its [`generation_refusals`] before art that was made again and is
/// complete now.
pub fn forget_generation_refusals(refusals: u64) {
    GENERATION_REFUSALS.set(refusals);
}

/// What is left of the budget around the caller, `None` outside one: for [`restore_generation`].
pub fn generation_left() -> Option<usize> {
    GENERATED_LEFT.get()
}

/// Set the budget around the caller back to `left`, its [`generation_left`] before art that is made
/// again. Every use must be followed by at most one more evaluation of that art.
pub fn restore_generation(left: Option<usize>) {
    note_budget_restored();
    GENERATED_LEFT.set(left);
}

std::thread_local! {
    /// The symbols whose art envelopes are bending on this thread, the outermost first, each with
    /// the address of its document: a live object in that art starts an evaluation of its own, whose
    /// [`Warper::depth`] starts again.
    static BENDING_SYMBOLS: std::cell::RefCell<Vec<(usize, String)>> = const { std::cell::RefCell::new(vec![]) };
}

/// Puts the symbol of an instance in [`BENDING_SYMBOLS`] until it is dropped.
struct BendingSymbol(bool);

impl BendingSymbol {
    /// For `n`, an object whose art is about to bend, with the symbols of `doc`. `None` when `n` is
    /// an instance of a symbol whose art is bending already. For other objects it does nothing.
    fn enter(n: &Node, doc: Option<&crate::Document>) -> Option<Self> {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return Some(Self(false)) };
        let doc = doc.map_or(0, |d| std::ptr::from_ref(d) as usize);
        BENDING_SYMBOLS.with_borrow_mut(|bending| {
            if bending.iter().any(|(of, name)| *of == doc && name == symbol) {
                return None;
            }
            bending.push((doc, symbol.clone()));
            Some(Self(true))
        })
    }
}

impl Drop for BendingSymbol {
    fn drop(&mut self) {
        if self.0 {
            BENDING_SYMBOLS.with_borrow_mut(Vec::pop);
        }
    }
}

/// Takes the symbol put in [`BENDING_SYMBOLS`] last out of it until it is dropped.
struct OutsideBendingSymbol(Option<(usize, String)>);

impl OutsideBendingSymbol {
    fn enter() -> Self {
        Self(BENDING_SYMBOLS.with_borrow_mut(Vec::pop))
    }
}

impl Drop for OutsideBendingSymbol {
    fn drop(&mut self) {
        if let Some(symbol) = self.0.take() {
            BENDING_SYMBOLS.with_borrow_mut(|bending| bending.push(symbol));
        }
    }
}

std::thread_local! {
    static PLACEMENT_BUDGET: std::cell::Cell<Option<PlacementWork>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy)]
struct PlacementWork {
    left: usize,
    refused: bool,
    /// Whether the budget counts the anchors of paths beside the objects ([`placement_size`]).
    anchors: bool,
    /// Whether it limits the work ([`counts_work`]) and not only the objects of the result.
    work: bool,
}

struct PlacementBudget {
    outer: Option<PlacementWork>,
    _number: BudgetNumber,
}

impl PlacementBudget {
    fn enter(limit: usize, anchors: bool) -> Self {
        Self::replace(Some(PlacementWork { left: limit, refused: false, anchors, work: false }))
    }

    /// Run `work` in place of the limit running here until this is dropped.
    fn replace(work: Option<PlacementWork>) -> Self {
        Self { outer: PLACEMENT_BUDGET.replace(work), _number: BudgetNumber::start() }
    }

    fn count_work() {
        if let Some(limit) = PLACEMENT_BUDGET.get() {
            PLACEMENT_BUDGET.set(Some(PlacementWork { work: true, ..limit }));
        }
    }

    fn active() -> bool {
        PLACEMENT_BUDGET.get().is_some()
    }

    fn left() -> usize {
        PLACEMENT_BUDGET.get().map_or(0, |work| work.left)
    }

    fn refused() -> bool {
        PLACEMENT_BUDGET.get().is_some_and(|work| work.refused)
    }

    fn refuse() {
        if let Some(mut work) = PLACEMENT_BUDGET.get() {
            work.refused = true;
            PLACEMENT_BUDGET.set(Some(work));
        }
    }

    /// Debit work a hook already completed, even when its output exceeds the allowance.
    fn charge_generated(count: usize) -> bool {
        let Some(mut work) = PLACEMENT_BUDGET.get() else { return true };
        work.refused |= count > work.left;
        work.left = work.left.saturating_sub(count);
        PLACEMENT_BUDGET.set(Some(work));
        !work.refused
    }

    fn reserve(count: usize) -> bool {
        let Some(mut work) = PLACEMENT_BUDGET.get() else { return true };
        if let Some(left) = work.left.checked_sub(count).filter(|_| !work.refused) {
            work.left = left;
        } else {
            work.refused = true;
        }
        PLACEMENT_BUDGET.set(Some(work));
        !work.refused
    }
}

impl Drop for PlacementBudget {
    fn drop(&mut self) {
        PLACEMENT_BUDGET.set(self.outer);
    }
}

/// Whether the placement budget of this thread counts anchors beside objects.
pub(crate) fn placement_counts_anchors() -> bool {
    PLACEMENT_BUDGET.get().is_some_and(|work| work.anchors)
}

/// What a copy of `n` takes from the placement budget: its objects with those of its opacity masks,
/// and the anchors of its objects ([`Node::own_anchors`]), Intertwine areas and masks' art where the
/// budget counts them ([`placement_counts_anchors`]).
pub(crate) fn placement_size(n: &Node) -> usize {
    fn held_anchors(n: &Node) -> usize {
        let mut anchors = 0usize;
        n.walk(&mut |c| {
            let mask = c.extras().mask.as_ref().map_or(0, |m| held_anchors(&m.art));
            anchors = [c.own_anchors(), crate::intertwine::area_anchors(c), mask].into_iter().fold(anchors, usize::saturating_add);
        });
        anchors
    }
    let anchors = if placement_counts_anchors() { held_anchors(n) } else { 0 };
    n.count_with_masks().saturating_add(anchors)
}

std::thread_local! {
    /// What the distorted Repeaters that live evaluation expands on this thread may still generate
    /// ([`with_distorted_repeater_work`]); `None` outside such a run and while it expands one of them.
    static REPEATER_WORK: std::cell::Cell<Option<RepeaterWork>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy)]
struct RepeaterWork {
    left: usize,
    refused: bool,
    /// Whether the caller leaves an object and everything in it out, so nothing in it is charged.
    left_out: fn(&Node) -> bool,
    around: Around,
}

/// Where the evaluation of a [`with_distorted_repeater_work`] is.
#[derive(Clone, Copy)]
struct Around {
    charging: Charging,
    /// Whether the objects entered next are in a blend, whose steps can show hidden ones, so
    /// [`RepeaterWork::left_out`] does not tell them.
    in_blend: bool,
    /// The object entered last, or the art generated from it ([`RepeaterWork::generated`]), to tell
    /// when that is entered next. Only compared.
    object: *const Node,
}

/// The live objects that a [`with_distorted_repeater_work`] charges.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Charging {
    /// Distorted Repeaters.
    Repeaters,
    /// All of them, in the copies of a distorted Repeater.
    All,
    /// None of them, in an object that is left out or in an opacity mask.
    Nothing,
}

/// Puts [`REPEATER_WORK`] back when it is dropped.
struct RestoreRepeaterWork(Option<RepeaterWork>);

impl Drop for RestoreRepeaterWork {
    fn drop(&mut self) {
        REPEATER_WORK.set(self.0);
    }
}

fn is_distorted_repeater(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(r) if r.distorted())
}

impl RepeaterWork {
    /// `art`, generated from the object entered last, takes its place: entering it keeps what is
    /// charged in that object, also when both are hidden.
    fn generated(art: &Node) {
        if let Some(work) = REPEATER_WORK.get() {
            REPEATER_WORK.set(Some(RepeaterWork { around: Around { object: art, ..work.around }, ..work }));
        }
    }

    /// `expand`, the expansion of live object `n`, charged to the running
    /// [`with_distorted_repeater_work`]. Empty when it does not fit. `None`, with nothing expanded,
    /// for an object that is not charged and outside such a run.
    fn charged(n: &Node, expand: impl FnOnce() -> Vec<Node>) -> Option<Vec<Node>> {
        let work = REPEATER_WORK.get()?;
        let charges = match work.around.charging {
            Charging::Repeaters => is_distorted_repeater(n),
            Charging::All => is_drawn_live(n),
            Charging::Nothing => false,
        };
        if !charges {
            return None;
        }
        if work.refused {
            return Some(vec![]);
        }
        let mut restore = RestoreRepeaterWork(REPEATER_WORK.replace(None));
        let mut left = work.left;
        let art = with_placement_work(&mut left, || {
            let art = expand();
            let used = art.iter().map(Node::count_with_masks).sum();
            (art, used)
        });
        // A placement limit around the evaluation takes the same objects.
        PlacementBudget::charge_generated(work.left - left);
        restore.0 = Some(RepeaterWork { left, refused: art.is_none(), ..work });
        Some(art.map_or_else(Vec::new, |(art, _)| art))
    }
}

/// Whether the steps of a blend can show the members of `n` that are hidden or at 0% opacity: those of
/// a blend with two or more keys, whatever its number of steps, and those of a group or blend that is
/// itself in such a blend (`in_blend`). A blend with one key makes no steps and draws the key as it is.
pub fn shows_hidden_members(n: &Node, in_blend: bool) -> bool {
    match &n.kind {
        NodeKind::Blend { children, .. } => in_blend || children.len() > 1,
        NodeKind::Group { .. } => in_blend,
        _ => false,
    }
}

/// What the running [`with_distorted_repeater_work`] charges for `n` and the objects in it, until it
/// is dropped: holds what was charged around `n`.
struct RepeaterCharging(Option<Around>);

impl RepeaterCharging {
    fn enter(n: &Node) -> Self {
        // An object can be entered again on the way to its own expansion.
        let Some(work) = REPEATER_WORK.get().filter(|work| !std::ptr::eq(work.around.object, n)) else { return Self(None) };
        let around = work.around;
        let charging = if !around.in_blend && (work.left_out)(n) {
            Charging::Nothing
        } else if around.charging == Charging::Repeaters && is_distorted_repeater(n) {
            Charging::All
        } else {
            around.charging
        };
        let in_blend = charging != Charging::Nothing && shows_hidden_members(n, around.in_blend);
        REPEATER_WORK.set(Some(RepeaterWork { around: Around { charging, in_blend, object: n }, ..work }));
        Self(Some(around))
    }
}

/// Until it is dropped, what is evaluated is the art of an opacity mask, whose distorted Repeaters the
/// running [`with_distorted_repeater_work`] does not charge. In the copies of a distorted Repeater it
/// charges the live objects of masks as well.
#[must_use]
pub struct RepeatersInMask {
    _around: RepeaterCharging,
}

impl RepeatersInMask {
    pub fn enter() -> Self {
        let Some(work) = REPEATER_WORK.get() else { return Self { _around: RepeaterCharging(None) } };
        let charging = if work.around.charging == Charging::Repeaters { Charging::Nothing } else { work.around.charging };
        // A blend's steps do not show what is hidden in the mask of a key.
        REPEATER_WORK.set(Some(RepeaterWork { around: Around { charging, in_blend: false, ..work.around }, ..work }));
        Self { _around: RepeaterCharging(Some(work.around)) }
    }
}

impl Drop for RepeaterCharging {
    fn drop(&mut self) {
        if let Some(around) = self.0
            && let Some(work) = REPEATER_WORK.get()
        {
            REPEATER_WORK.set(Some(RepeaterWork { around, ..work }));
        }
    }
}

/// Run `evaluate` with the objects that live evaluation makes for the distorted Repeaters in it, the
/// live objects in their copies included, charged to `left`. Other live objects are not charged, and
/// neither is anything in an object that `left_out` tells, except a key of a blend and what is in a
/// group that is one: the blend's steps can show them. The art of opacity masks is not charged either
/// ([`RepeatersInMask`]). `in_blend`: the object that `evaluate`
/// evaluates is itself such a key or in such a group. `None` when a Repeater does not fit; the ones
/// after it are then not expanded. What was generated until then stays charged.
pub fn with_distorted_repeater_work<T>(left: &mut usize, left_out: fn(&Node) -> bool, in_blend: bool, evaluate: impl FnOnce() -> T) -> Option<T> {
    let around = Around { charging: Charging::Repeaters, in_blend, object: std::ptr::null() };
    let work = RepeaterWork { left: *left, refused: false, left_out, around };
    let _restore = RestoreRepeaterWork(REPEATER_WORK.replace(Some(work)));
    let out = evaluate();
    let work = REPEATER_WORK.get()?;
    *left = work.left;
    (!work.refused).then_some(out)
}

/// What the running [`with_distorted_repeater_work`] had left when this was made ([`Self::now`]), for
/// an evaluation that expands distorted Repeaters only to read their shapes. The Repeaters that stay
/// live in its art are charged when that art is evaluated.
#[derive(Clone, Copy)]
pub struct RepeaterCharges(Option<usize>);

impl RepeaterCharges {
    pub fn now() -> Self {
        Self(REPEATER_WORK.get().map(|work| work.left))
    }

    /// Take back what was charged since. A run that has refused a Repeater keeps its charges.
    pub fn take_back(self) {
        if let Some(left) = self.0
            && let Some(work) = REPEATER_WORK.get().filter(|work| !work.refused)
        {
            REPEATER_WORK.set(Some(RepeaterWork { left, ..work }));
        }
    }

    /// Charge what was charged since `more` times more, for copies of the art made since. False when
    /// that does not fit, which refuses the Repeaters in it.
    fn repeat(self, more: usize) -> bool {
        let (Some(before), Some(work)) = (self.0, REPEATER_WORK.get()) else { return true };
        let left = work.left.checked_sub(before.saturating_sub(work.left).saturating_mul(more)).filter(|_| !work.refused);
        REPEATER_WORK.set(Some(RepeaterWork { left: left.unwrap_or(work.left), refused: left.is_none(), ..work }));
        left.is_some()
    }
}

/// What the placement limit running here ([`with_placement_work`]) had left when this was made
/// ([`Self::now`]), for art that is measured or made another way and not kept.
#[derive(Clone, Copy)]
pub struct PlacementCharges(Option<PlacementWork>);

impl PlacementCharges {
    pub fn now() -> Self {
        Self(PLACEMENT_BUDGET.get())
    }

    /// Take back what the limit was charged since, and its refusal. The limit must be the one that was
    /// running then, and nothing made since may be kept. One on the work ([`counts_work`]) keeps both,
    /// as the work was done.
    pub fn take_back(self) {
        if !counts_work() {
            note_budget_restored();
            PLACEMENT_BUDGET.set(self.0);
        }
    }

    /// [`Self::take_back`] for art that something else than the limit turned down. A limit that has
    /// refused art keeps its charges and its refusal.
    pub fn take_back_unrefused(self) {
        if PlacementBudget::active() && !PlacementBudget::refused() {
            self.take_back();
        }
    }
}

/// Set how many objects the placement limit running here still takes, to put some aside for later art
/// or to give back those of art that was not kept. A limit that has refused art goes on refusing it.
pub fn set_placement_left(left: usize) {
    if let Some(work) = PLACEMENT_BUDGET.get() {
        if left > work.left {
            note_budget_restored();
        }
        PLACEMENT_BUDGET.set(Some(PlacementWork { left, ..work }));
    }
}

/// Reserve the nodes a live-expansion hook will generate before it allocates them.
/// The estimate runs only during bounded placement.
pub fn reserve_placement_work(count: impl FnOnce() -> usize) -> bool {
    !PlacementBudget::active() || (!PlacementBudget::refused() && PlacementBudget::reserve(count()))
}

/// What was left of the budgets before a pattern's art was evaluated for the tiles of a fill.
pub(crate) struct TileWork {
    placement: usize,
    generated: Option<usize>,
    repeaters: RepeaterCharges,
}

impl TileWork {
    /// Before evaluating art of `size` objects for `copies` tiles. `None` when a bounded placement
    /// has no room for them: it is refused with what is left of its allowance.
    pub(crate) fn start(size: impl FnOnce() -> usize, copies: usize) -> Option<Self> {
        if PlacementBudget::active() && !fits_placement_work(size().saturating_mul(copies)) {
            return None;
        }
        Some(Self { placement: PlacementBudget::left(), generated: generation_left(), repeaters: RepeaterCharges::now() })
    }

    /// Reserve `copies` (at least one) of the evaluated art, `size` objects each, before cloning
    /// them. Evaluating the art paid for the first. The live art in the others, distorted Repeaters
    /// ([`with_distorted_repeater_work`]) included, is charged as if each were evaluated. The
    /// `objects` of each copy ([`Node::count`]) are charged with the finished art, so they are not
    /// charged here, and there must be room for them. That leaves out opacity masks, so the `masked`
    /// objects that evaluating added to the masks of each copy are charged.
    pub(crate) fn reserve_copies(self, size: impl Fn() -> usize, objects: usize, masked: usize, copies: usize) -> bool {
        if let (Some(before), Some(left)) = (self.generated, generation_left()) {
            let more = before.saturating_sub(left).saturating_mul(copies.saturating_sub(1)).saturating_add(masked.saturating_mul(copies));
            if more.saturating_add(objects.saturating_mul(copies)) > left {
                PlacementBudget::refuse();
                count_refusal();
                return false;
            }
            GENERATED_LEFT.set(Some(left - more));
        }
        if !self.repeaters.repeat(copies.saturating_sub(1)) {
            return false;
        }
        reserve_placement_work(|| {
            let spent = self.placement.saturating_sub(PlacementBudget::left());
            size().saturating_mul(copies) - spent.min(size())
        })
    }
}

/// Run `attempt`, whose result is dropped when it is `Err`: the placement work, the generated objects,
/// the work of distorted Repeaters ([`with_distorted_repeater_work`]) and the room for copies
/// ([`super::with_copy_room`]) it used, and the refusals it met, are then taken back, so another
/// evaluation has what it had. The copies made in paths ([`reserve_copy_work`]) stay counted: that room is
/// for the work of making them. Only their refusal is taken back.
pub fn undoing_failed_work<T, E>(attempt: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let before = (PLACEMENT_BUDGET.get(), GENERATED_LEFT.get(), GENERATION_REFUSALS.get(), REPEATER_WORK.get(), LEFT_OUT.get());
    let copy_refused = COPY_WORK_LEFT.get().is_some_and(|work| work.refused);
    let copies = super::copies::CopyRoom::now();
    let out = attempt();
    if out.is_err() {
        note_budget_restored();
        PLACEMENT_BUDGET.set(before.0);
        GENERATED_LEFT.set(before.1);
        GENERATION_REFUSALS.set(before.2);
        REPEATER_WORK.set(before.3);
        LEFT_OUT.set(before.4);
        COPY_WORK_LEFT.set(COPY_WORK_LEFT.get().map(|work| CopyWork { refused: copy_refused, ..work }));
        copies.put_back();
    }
    out
}

/// Can the placement running here still reserve `count` nodes ([`reserve_placement_work`])? Nothing is
/// reserved while it can; asking for more than it has left refuses the placement.
pub fn fits_placement_work(count: usize) -> bool {
    if PlacementBudget::active() && count > PlacementBudget::left() {
        PlacementBudget::refuse();
    }
    !PlacementBudget::refused()
}

/// Can the evaluation running here still spend `count` objects ([`MAX_GENERATED`]), and as many again
/// as it has spent on the live object it is making? The pieces an envelope makes of an image are spent
/// when they are made, and once more with the finished art that holds them. Nothing is spent here. The
/// answer `false` counts as a refusal ([`generation_refusals`]), as the caller leaves art out.
pub fn fits_generation(count: usize) -> bool {
    let fits = GENERATED_LEFT.get().is_none_or(|left| {
        let spent = UNFINISHED_FROM.get().map_or(0, |from| from.saturating_sub(left));
        count.saturating_add(spent) <= left
    });
    if !fits {
        PlacementBudget::refuse();
        count_refusal();
    }
    fits
}

/// Has the placement limit or the [`with_distorted_repeater_work`] running here refused some art, so that
/// what is evaluated next can be incomplete ([`without_second_charge`])?
pub(crate) fn budget_refused() -> bool {
    PlacementBudget::refused() || REPEATER_WORK.get().is_some_and(|work| work.refused)
}

/// Run `f`, which evaluates again art that this placement, the live evaluation around it and the
/// running [`with_distorted_repeater_work`] were already charged for, without charging them a second
/// time. `refusals`: [`generation_refusals`] before the first evaluation. When a budget refused some
/// of the art, that evaluation does not bound this one, and `f` runs on what the budgets have left.
pub fn without_second_charge<T>(refusals: u64, f: impl FnOnce() -> T) -> T {
    if budget_refused() || generation_refusals() != refusals {
        return f();
    }
    let _repeaters = RestoreRepeaterWork(REPEATER_WORK.replace(None));
    let _charged = PlacementBudget::replace(None);
    let generated_left = GENERATED_LEFT.replace(None);
    let out = f();
    GENERATED_LEFT.set(generated_left);
    out
}

/// Does the placement limit running here, one of [`with_inner_placement_work`], take all the objects
/// that effects make on the way, those that a later effect takes away again included? The others
/// take the objects of the result.
pub fn counts_work() -> bool {
    work_left().is_some()
}

/// How many objects the placement limit running here has left, when it limits the work
/// ([`counts_work`]).
pub fn work_left() -> Option<usize> {
    PLACEMENT_BUDGET.get().filter(|limit| limit.work).map(|limit| limit.left)
}

/// Reserve `subpaths` for one more copy that an effect makes of a path in the path itself, when the
/// placement limit running here limits the work ([`counts_work`]) or the copies
/// ([`with_placement_work_limiting_copies`]). A copy limit refusal also refuses the placement limit
/// around a smaller object room.
pub fn reserve_copy_work(subpaths: usize) -> bool {
    if counts_work() {
        return PlacementBudget::reserve(subpaths);
    }
    let Some(work) = running_copy_work() else { return true };
    if PlacementBudget::refused() {
        return false;
    }
    let Some(left) = work.left.checked_sub(subpaths) else {
        COPY_WORK_LEFT.set(Some(CopyWork { refused: true, ..work }));
        PlacementBudget::refuse();
        return false;
    };
    COPY_WORK_LEFT.set(Some(CopyWork { left, ..work }));
    true
}

/// The limit on copies in paths of the placement limit running here.
fn running_copy_work() -> Option<CopyWork> {
    COPY_WORK_LEFT.get().filter(|_| PlacementBudget::active() && !counts_work())
}

/// May an effect make copies in a path until it has `subpaths` in all? More than a
/// [`with_placement_work_limiting_copies`] allows makes the placement limit refuse the art, including
/// the limit around a smaller object room.
pub fn fits_copied_path(subpaths: usize) -> bool {
    let Some(work) = running_copy_work().filter(|work| subpaths > work.path) else { return true };
    COPY_WORK_LEFT.set(Some(CopyWork { refused: true, ..work }));
    PlacementBudget::refuse();
    false
}

/// Does the placement limit running here have room for `count` more objects, when it limits the work
/// ([`counts_work`])? Takes nothing from it, and does not make it refuse art.
pub fn has_work_room(count: usize) -> bool {
    !counts_work() || PlacementBudget::left() >= count && !PlacementBudget::refused()
}

/// The objects that the placement limit running here still takes, `usize::MAX` when none runs.
pub(crate) fn placement_left() -> usize {
    if !PlacementBudget::active() {
        return usize::MAX;
    }
    if PlacementBudget::refused() { 0 } else { PlacementBudget::left() }
}

/// The objects that the placement limit running here has not spent, also once it has refused art and
/// takes no more. None when no limit runs.
pub fn placement_unspent() -> usize {
    PlacementBudget::left()
}

/// While it lives, a live object is being made whose finished art is charged afterwards, so what is
/// spent on it is spent twice ([`fits_generation`]). One inside another counts from where the outer
/// one started.
struct Unfinished(Option<usize>);

impl Unfinished {
    fn enter() -> Self {
        let outer = UNFINISHED_FROM.get();
        if outer.is_none() {
            UNFINISHED_FROM.set(GENERATED_LEFT.get());
        }
        Self(outer)
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        UNFINISHED_FROM.set(self.0);
    }
}

/// A live evaluation on this thread. The outermost one starts [`GENERATED_LEFT`] and ends it, and
/// only that one has a number.
struct Generating(Option<BudgetNumber>);

impl Generating {
    fn enter() -> Self {
        Self::with_limit(max_generated())
    }

    fn with_limit(limit: usize) -> Self {
        let outermost = GENERATED_LEFT.get().is_none();
        if outermost {
            GENERATED_LEFT.set(Some(limit.min(max_generated())));
        }
        Self(outermost.then(BudgetNumber::start))
    }

    /// Spend `n` objects; `false` (and nothing left) when there aren't that many.
    fn charge(n: usize) -> bool {
        Self::charge_after_placement(n, PlacementBudget::reserve(n))
    }

    /// [`Self::charge`] for objects the placement budget has taken (`placed`) or refused already.
    fn charge_after_placement(n: usize, placed: bool) -> bool {
        if placed {
            return Self::charge_unplaced(n);
        }
        count_refusal();
        false
    }

    /// [`Self::charge`] without the placement budget, for objects that spend it some other way.
    fn charge_unplaced(n: usize) -> bool {
        let Some(left) = GENERATED_LEFT.get() else { return true };
        GENERATED_LEFT.set(Some(left.saturating_sub(n)));
        if n > left {
            PlacementBudget::refuse();
            count_refusal();
        }
        n <= left
    }
}

impl Drop for Generating {
    fn drop(&mut self) {
        if self.0.is_some() {
            GENERATED_LEFT.set(None);
        }
    }
}

/// Does `n` or any descendant need live evaluation?
pub fn subtree_has_live(n: &Node) -> bool {
    let mut any = false;
    n.walk(&mut |c| any |= is_live(c));
    any
}

/// Does `n` or any descendant draw as evaluated art ([`is_drawn_live`])?
fn subtree_has_drawn_live(n: &Node) -> bool {
    let mut any = false;
    n.walk(&mut |c| any |= is_drawn_live(c));
    any
}

/// Largest paint outset in a subtree (for visual bounds of envelopes, blends and repeats, and the
/// reach of symbol art), character fills and strokes included as type's own visual bounds measure them
/// ([`crate::TextObject::char_paint_outset`]): in an envelope they paint at their own weight
/// around the bent glyphs, past its grid where the glyphs reach its edge (#6644). Strokes on
/// type frames and baselines also count outside perspective, where the type path draws. With
/// `symbols`, the strokes in inline graphics count ([`crate::SymbolBoxes::inline_outset`]), and so do
/// the outsets in the art of the symbols its instances show ([`crate::symbols::ArtBox::reach`]), those
/// only their overrides show included ([`crate::SymbolBoxes::shown_art`]), grown by
/// [`crate::SymbolBoxes::scaled_brush_pad`]. In boxes made
/// by [`crate::SymbolBoxes::without_art_strokes`], the outsets in the art do not count, and the pad
/// does. Those made by [`crate::SymbolBoxes::beside_brush_art`] leave out the miter spikes of brushed
/// strokes. The strokes of a blend's steps count where they reach past those of its keys
/// ([`crate::blend::steps_outset`]). The paint of a group or layer adds to that of the type, compound
/// shapes, clip groups and live objects in it, which it goes round, and not to that of paths, images
/// and symbol instances ([`Node::visual_of_measured_members`]). Unpainted Repeater boundary subtrees
/// and the strokes that a clip group cuts off ([`painted_past_clip`]) are excluded.
pub(crate) fn max_outset(nodes: &[Arc<Node>], symbols: Option<&crate::SymbolBoxes>) -> f64 {
    outset_of(nodes, symbols, Some(false), 0.0, Reshaping::Keeps)
}

/// [`max_outset`] where the nodes, when `turned`, can also be drawn at any angle and smaller: as a
/// Repeat's copies, a symbol's instances, or steps that follow a spine, or measured in a turned frame.
/// The strokes in inline graphics then count by [`crate::SymbolBoxes::inline_reach`].
pub(crate) fn max_outset_turned(nodes: &[Arc<Node>], symbols: Option<&crate::SymbolBoxes>, turned: bool) -> f64 {
    max_outset_reshaped(nodes, symbols, turned, Reshaping::Keeps)
}

/// [`max_outset_turned`] of the contents of an object that does `around` to the corners of brushed art.
pub(crate) fn max_outset_reshaped(nodes: &[Arc<Node>], symbols: Option<&crate::SymbolBoxes>, turned: bool, around: Reshaping) -> f64 {
    outset_of(nodes, symbols, Some(turned), 0.0, around)
}

/// [`max_outset`] of the content of an envelope, which draws its type without the inline graphics and
/// can bend brushed art into corners of any turn.
pub(crate) fn max_outset_enveloped(nodes: &[Arc<Node>], symbols: Option<&crate::SymbolBoxes>) -> f64 {
    outset_of(nodes, symbols, None, 0.0, Reshaping::Makes)
}

/// [`max_outset`], without the strokes in the inline graphics of the type in `nodes` when `turned` is
/// `None`, and otherwise [`max_outset_turned`]. The Repeats and blends in `nodes` that turn their art
/// turn the type in it too. The paint of the groups and layers that `nodes` are in reaches `outer`, and
/// `around` is what the objects around the nodes do to the corners of the brushed art in them.
fn outset_of(nodes: &[Arc<Node>], symbols: Option<&crate::SymbolBoxes>, turned: Option<bool>, outer: f64, around: Reshaping) -> f64 {
    let brush_room = symbols.is_some_and(|s| s.leaves_brush_room());
    let beside_brush_art = symbols.is_some_and(|s| s.measures_beside_brush_art());
    let mut o = 0.0f64;
    for c in nodes {
        let own = if beside_brush_art { c.appearance.outset_beside_brush_art() } else { c.appearance.outset() };
        let (art, turns) = match &c.kind {
            NodeKind::Repeat(r) => (r.repeated(), r.turns_copies()),
            NodeKind::Blend { children, spec } => (children.as_slice(), spec.turns_steps()),
            _ if cuts_off_members(c) => (painted_past_clip(c), false),
            _ => (c.children().map_or(&[][..], |children| children.as_slice()), false),
        };
        let art_turned = turned.map(|turned| turned || turns);
        let art_around = if brush_room && !art.is_empty() { around.max(Reshaping::of(c)) } else { around };
        let container = matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !c.clips();
        if container && !c.is_compound_shape() {
            // Its paint goes along the paths in it, as that of the containers around it does.
            o = o.max(own).max(outset_of(art, symbols, art_turned, outer.max(own), art_around));
            continue;
        }
        let inner = outset_of(art, symbols, art_turned, if container { own } else { 0.0 }, art_around);
        let mut reach = own.max(inner).max(content_outset(c, symbols, turned, around));
        if let NodeKind::Blend { children, .. } = &c.kind {
            let paint = |n: &Arc<Node>| outset_of(std::slice::from_ref(n), symbols, art_turned, 0.0, art_around);
            reach = reach.max(crate::blend::steps_outset(children, inner, &paint));
        }
        if let NodeKind::Repeat(repeat) = &c.kind {
            reach += repeat.outlined_letters_past(symbols);
        }
        o = o.max(match c.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => reach.max(outer),
            NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => reach,
            _ => outer + reach,
        });
    }
    o
}

/// Returns true when a group or layer clips its members to the clipping path. Pathfinder effects that
/// replace the members bypass the clip. Trap keeps the clip in place.
pub(crate) fn cuts_off_members(n: &Node) -> bool {
    n.clips() && !crate::open_fills::replaces_members(n)
}

/// The member of clip group or clipping layer `n` whose strokes can paint past the clip: its clipping
/// path when that paints ([`Node::strokes_past_clip`]), as [`Node::visual_bounds`] measures `n`. The
/// clip cuts off the strokes of the other members.
pub(crate) fn painted_past_clip(n: &Node) -> &[Arc<Node>] {
    n.clipping_path().filter(|clip| clip.strokes_past_clip()).map_or(&[], std::slice::from_ref)
}

/// How far the characters, the type path and the inline graphics of type `n` reach, or the art that
/// symbol instance `n` shows, as [`outset_of`] counts them. 0 for any other object.
fn content_outset(n: &Node, symbols: Option<&crate::SymbolBoxes>, turned: Option<bool>, around: Reshaping) -> f64 {
    match (&n.kind, symbols) {
        (NodeKind::Text(t), _) => {
            let path = if n.extras().perspective.is_none() { t.type_path_outset() } else { 0.0 };
            let inline = match (symbols, turned) {
                (Some(s), Some(true)) => s.inline_reach(t),
                (Some(s), Some(false)) => s.inline_outset(t),
                _ => 0.0,
            };
            // The plane draws outlined strokes, which it can widen ([`Node::char_stroke_outsets`]).
            let plane = if n.projection().is_some() {
                let strokes = n.char_stroke_outsets();
                t.outlined_char_paint_outset().max(strokes.x).max(strokes.y)
            } else {
                0.0
            };
            // The copies of a grid lie as their source does. Other live objects can turn the letters.
            let chars = if turned == Some(false) { t.char_paint_outset() } else { t.char_paint_outset_turned() };
            chars.max(plane).max(path).max(inline)
        }
        (NodeKind::SymbolInstance { symbol, xf }, Some(s)) => {
            let Some(art) = s.art(symbol) else { return 0.0 };
            let reach = if s.art_strokes() {
                let (stretch, k) = (s.placed_stretch(symbol, *xf), n.art_stroke_scale());
                let shown = s.shown_art(n, symbol, true).map_or(0.0, |shown| shown.placed_reach(stretch, k));
                art.placed_reach(stretch, k).max(shown)
            } else {
                0.0
            };
            reach + s.scaled_brush_pad(n, symbol, *xf, || around)
        }
        _ => 0.0,
    }
}

/// How much more room than its keys a blend's steps need for the brushed art of the symbol instances in
/// them: that art can turn more sharply at a step than at either key. The instances that a clip group cuts
/// off ([`painted_past_clip`]) take none.
pub(crate) fn blend_step_room(keys: &[Arc<Node>], symbols: Option<&crate::SymbolBoxes>) -> f64 {
    fn room(n: &Node, s: &crate::SymbolBoxes) -> f64 {
        let art = match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                let pad = |around| s.scaled_brush_pad(n, symbol, *xf, || around);
                return (pad(Reshaping::Makes) - pad(Reshaping::Keeps)).max(0.0);
            }
            NodeKind::Repeat(r) => r.repeated(),
            _ if cuts_off_members(n) => painted_past_clip(n),
            _ => n.children().map_or(&[][..], |children| children.as_slice()),
        };
        art.iter().map(|c| room(c, s)).fold(0.0, f64::max)
    }
    let Some(s) = symbols.filter(|s| s.leaves_brush_room()) else { return 0.0 };
    keys.iter().map(|key| room(key, s)).fold(0.0, f64::max)
}

/// The farthest the character fills and strokes in symbol art `art` can paint past their glyphs in
/// any direction ([`crate::TextObject::char_paint_radius`]), or the strokes in the type's inline
/// graphics, which also scale with it, past their room ([`crate::SymbolBoxes::inline_reach`]). The
/// art of the symbols its instances show counts too, stretched as the instances and the cells of
/// Repeaters place it.
pub(crate) fn max_char_reach(art: &Node, symbols: &crate::SymbolBoxes) -> f64 {
    match &art.kind {
        NodeKind::Text(t) => t.char_paint_radius(art.projection().as_ref()).max(symbols.inline_reach(t)),
        NodeKind::SymbolInstance { symbol, xf } => symbols.art(symbol).map_or(0.0, |own| {
            let shown = symbols.shown_art(art, symbol, true).map_or(0.0, |shown| shown.char_reach);
            own.char_reach.max(shown) * symbols.placed_stretch(symbol, *xf)
        }),
        NodeKind::Repeat(r) => r.reach_of_copies(symbols, |n| max_char_reach(n, symbols)),
        _ if cuts_off_members(art) => painted_past_clip(art).iter().map(|n| max_char_reach(n, symbols)).fold(0.0, f64::max),
        _ => art.children().into_iter().flatten().map(|n| max_char_reach(n, symbols)).fold(0.0, f64::max),
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn generation_only_charge_leaves_placement_room() {
        let mut left = 10;
        let made = with_placement_work(&mut left, || {
            with_generation_budget(10, || {
                assert!(charge_generated_only(6));
                assert_eq!(generation_left(), Some(4));
                assert!(reserve_placement_work(|| 10));
                assert!(!charge_generated_only(5));
            });
            ((), 0)
        });
        assert!(made.is_none());
    }

    /// Art evaluated a second time leaves both budgets as the first evaluation left them.
    #[test]
    fn a_second_evaluation_is_not_charged() {
        let mut left = 8;
        let made = with_placement_work(&mut left, || {
            let made = with_generation_budget(6, || {
                let refusals = generation_refusals();
                assert!(charge_generated(5));
                assert!(without_second_charge(refusals, || charge_generated(5) && reserve_placement_work(|| 5)), "neither budget is charged");
                assert!(charge_generated(1), "what the first evaluation left");
                !charge_generated(1)
            });
            (made, 0)
        });
        assert_eq!(made, None, "the last object is past the generation budget");
        assert_eq!(left, 1, "7 objects were charged");
    }

    /// Art that a budget refused is not made on the second evaluation either.
    #[test]
    fn a_second_evaluation_keeps_to_a_budget_that_refused_the_first() {
        with_generation_budget(6, || {
            let refusals = generation_refusals();
            assert!(!charge_generated(7));
            assert!(!without_second_charge(refusals, || charge_generated(1)), "the generation budget is spent");
        });
        with_placement_work(&mut 1, || {
            let refusals = generation_refusals();
            assert!(!reserve_placement_work(|| 2));
            assert!(!without_second_charge(refusals, || reserve_placement_work(|| 1)), "the placement was refused");
            ((), 0)
        });
    }

    /// Art that is not kept takes nothing from a limit on the objects of the result, also when the
    /// limit refused some of it. A limit on the work keeps what it took, and its refusal.
    #[test]
    fn art_that_is_not_kept_takes_only_from_a_limit_on_the_work() {
        // Makes `tried` objects that are not kept, then five that are.
        let build = |tried: usize| {
            let charges = PlacementCharges::now();
            let fits = reserve_placement_work(|| 3) && reserve_placement_work(|| tried - 3);
            charges.take_back();
            (fits, reserve_placement_work(|| 5))
        };
        for (tried, fits) in [(4, true), (11, false)] {
            let mut left = 10;
            assert_eq!(with_placement_work(&mut left, || (build(tried), 0)), Some(((fits, true), 0)), "{tried} objects not kept");
            assert_eq!(left, 5, "{tried} objects not kept: only the five kept are charged");
        }
        let mut left = 10;
        assert_eq!(with_inner_placement_work(&mut left, || (build(4), 0)), Some(((true, true), 0)));
        assert_eq!(left, 1, "the four objects not kept are charged as well");
        assert!(with_inner_placement_work(&mut 10, || (build(11), 0)).is_none(), "the refusal stays");
    }

    pub(super) fn image_envelope() -> Node {
        let image = Node::new(
            NodeId(1),
            NodeKind::Image(Box::new(ImageObject {
                key: "fixture".into(),
                width: 10,
                height: 10,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        Node::new(
            NodeId(2),
            NodeKind::Envelope {
                content: vec![Arc::new(image)],
                kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 0.0,
                editing: false,
            },
        )
    }

    #[test]
    fn inner_placement_work_comes_out_of_both_limits() {
        // The inner and the outer allowance, what the work reserves, and what each has left.
        let cases = [(5, 10, 3, Some(2), Some(7)), (5, 10, 6, None, Some(10)), (10, 5, 6, None, None)];
        for (inner, outer, work, inner_left, outer_left) in cases {
            let (mut left, mut around) = (inner, outer);
            let mut fits = false;
            let whole = with_placement_work(&mut around, || {
                fits = with_inner_placement_work(&mut left, || (reserve_placement_work(|| work), 0)).is_some();
                ((), 0)
            });
            assert_eq!(fits.then_some(left), inner_left, "{work} objects with {inner} left inside {outer}");
            assert_eq!(whole.is_some().then_some(around), outer_left, "{work} objects with {inner} left inside {outer}: the outer limit");
        }
    }

    #[test]
    fn a_placement_room_comes_out_of_the_limit_around_it() {
        // The room, the allowance around it, what the work reserves, whether the room takes it, and what
        // the allowance has left, or `None` once it refuses the art.
        let cases =
            [(5, 10, 3, true, Some(7)), (5, 10, 6, false, Some(10)), (10, 5, 4, true, Some(1)), (10, 5, 6, true, None), (5, 5, 6, true, None)];
        for (room, outer, work, fits, outer_left) in cases {
            let mut around = outer;
            let whole = with_placement_work(&mut around, || (within_placement_room(room, || reserve_placement_work(|| work)).is_some(), 0));
            let what = format!("{work} objects in a room of {room} inside {outer}");
            assert_eq!(whole, outer_left.map(|_| (fits, 0)), "{what}");
            assert_eq!(whole.map(|_| around), outer_left, "{what}: the allowance");
        }
    }

    #[test]
    fn a_copy_refusal_in_a_placement_room_refuses_the_limit_around_it() {
        type Check = (fn(usize) -> bool, usize);
        let mut left = 10;
        let checks: [Check; 2] = [(reserve_copy_work, 10 * COPY_WORK + 1), (fits_copied_path, 11)];
        for (check, subpaths) in checks {
            let whole = with_placement_work_limiting_copies(&mut left, || {
                assert!(within_placement_room(5, || assert!(!check(subpaths))).is_none());
                ((), 0)
            });
            assert!(whole.is_none());
        }
        let whole = with_placement_work_limiting_copies(&mut left, || {
            let room = within_placement_room(5, || {
                assert!(!reserve_placement_work(|| 6));
                assert!(!reserve_copy_work(10 * COPY_WORK + 1));
            });
            assert!(room.is_none());
            ((), 0)
        });
        assert!(whole.is_some());
        // An inner limit refuses a copy on its own, before a room that makes no copies and inside one.
        let refused_alone = || with_placement_work(&mut 5, || (fits_copied_path(11), 0)).is_none();
        let whole = with_placement_work_limiting_copies(&mut left, || {
            let before = refused_alone();
            let after = within_placement_room(5, || reserve_placement_work(|| 1));
            ((before, after, within_placement_room(4, refused_alone)), 0)
        });
        assert_eq!(whole, Some(((true, Some(true), Some(true)), 0)));
    }

    #[test]
    fn a_placement_room_limits_work_without_a_limit_around_it() {
        assert_eq!([3, 4].map(|work| within_placement_room(3, || reserve_placement_work(|| work))), [Some(true), None]);
        assert!(reserve_placement_work(|| 100), "the room ends with the work");
    }

    /// Work that takes copies in a path as objects is limited by its own limit, not by the room.
    #[test]
    fn a_limit_on_the_work_applies_without_a_placement_room() {
        let mut left = 10;
        let made = with_inner_placement_work(&mut left, || (within_placement_room(3, || reserve_copy_work(4)), 0));
        assert_eq!((made, left), (Some((Some(true), 0)), 6));
    }

    #[test]
    fn unreserved_work_is_charged_once() {
        let mut left = 10;
        let made = with_placement_work(&mut left, || (charging_unreserved(|| reserve_placement_work(|| 3), |_| 5), 0));
        assert_eq!((made, left), (Some((Some(true), 0)), 5), "the two objects past the three reserved are charged");
        let mut left = 4;
        assert!(with_placement_work(&mut left, || (charging_unreserved(|| (), |()| 5), 0)).is_none(), "five objects do not fit in four");
    }

    #[test]
    fn refused_work_that_was_done_comes_out_of_both_limits() {
        // Six objects made without a reservation, past an inner allowance of five.
        let unreserved = || {
            assert!(charging_unreserved(|| (), |()| 6).is_none());
            0
        };
        // The art of two objects that `build` counts, after a reservation that is refused.
        let counted = || {
            assert!(!reserve_placement_work(|| 6));
            2
        };
        let cases: [(&str, &dyn Fn() -> usize, usize, usize); 2] = [("unreserved", &unreserved, 0, 5), ("counted", &counted, 3, 8)];
        for (what, build, inner_left, outer_left) in cases {
            let (mut left, mut around) = (5, 10);
            let whole = with_placement_work(&mut around, || {
                assert!(with_inner_placement_work(&mut left, || ((), build())).is_none(), "{what}: refused");
                ((), 0)
            });
            assert!(whole.is_some(), "{what}: the outer limit goes on");
            assert_eq!((left, around), (inner_left, outer_left), "{what}: what the inner and the outer limit have left");
        }
    }

    #[test]
    fn only_inner_placement_work_counts_copies_in_a_path() {
        let mut left = 10;
        assert!(with_placement_work(&mut left, || (reserve_copy_work(4), 0)).is_some());
        assert_eq!(left, 10, "a limit on the objects of the result");
        assert!(with_inner_placement_work(&mut left, || (reserve_copy_work(4), 0)).is_some());
        assert_eq!(left, 6, "a limit on the work");
    }

    #[test]
    fn a_limit_on_copies_takes_nothing_from_the_objects_of_the_result() {
        let mut left = 10;
        let copies = |times: usize, subpaths: usize| (0..times).filter(|_| reserve_copy_work(subpaths)).count();
        assert_eq!(with_placement_work_limiting_copies(&mut left, || (copies(4, 10), 0)), Some((4, 0)), "four times the objects");
        let mut made = 0;
        let nested = with_placement_work_limiting_copies(&mut left, || {
            // A placement limit inside shares the limit on copies.
            let inner = with_placement_work(&mut 100, || {
                made = copies(6, 10);
                ((), 0)
            });
            (assert!(inner.is_none()), 0)
        });
        assert_eq!((nested.is_some(), made), (true, 4), "the inner limit refuses");
        assert!(with_placement_work_limiting_copies(&mut left, || (copies(5, 10), 0)).is_none(), "past four times the objects");
        assert_eq!(left, 10, "nothing is taken, by refused art either");
        assert!(reserve_copy_work(usize::MAX), "no limit runs any more");
    }

    #[test]
    fn a_path_with_more_copies_than_the_objects_of_the_result_is_refused() {
        let mut left = 10;
        assert_eq!(with_placement_work_limiting_copies(&mut left, || (fits_copied_path(10), 0)), Some((true, 0)));
        assert!(with_placement_work_limiting_copies(&mut left, || (assert!(!fits_copied_path(11)), 0)).is_none());
        assert_eq!(left, 10, "nothing is taken");
        assert_eq!(with_placement_work(&mut left, || (fits_copied_path(11), 0)), Some((true, 0)), "another limit");
    }

    /// A discarded attempt whose path had too many copies does not refuse the art made in its place. The
    /// copies it made stay counted.
    #[test]
    fn a_discarded_attempt_takes_back_the_refusal_of_its_copies() {
        for discarded in [false, true] {
            let mut left = 10;
            let whole = with_placement_work_limiting_copies(&mut left, || {
                let room = within_placement_room(5, || {
                    if discarded {
                        assert_eq!(undoing_failed_work(|| if fits_copied_path(11) { Ok(()) } else { Err(()) }), Err(()));
                    }
                    reserve_placement_work(|| 4)
                });
                (room, 0)
            });
            assert_eq!(whole.map(|(room, _)| room), Some(Some(true)), "discarded: {discarded}");
        }
        let mut left = 10;
        let whole = with_placement_work_limiting_copies(&mut left, || {
            let failed = undoing_failed_work(|| if reserve_copy_work(38) { Err::<(), ()>(()) } else { Ok(()) });
            ((failed, reserve_copy_work(2), reserve_copy_work(1)), 0)
        });
        assert!(whole.is_none(), "41 copies are more than four times ten");
    }

    #[test]
    fn asking_for_work_room_takes_nothing_and_refuses_nothing() {
        let mut left = 10;
        assert!(with_placement_work(&mut left, || (assert!(has_work_room(11)), 0)).is_some(), "a limit on the objects of the result");
        assert!(with_inner_placement_work(&mut left, || (assert!(!has_work_room(11) && has_work_room(10)), 0)).is_some());
        assert_eq!(left, 10, "nothing is taken");
        assert!(with_inner_placement_work(&mut left, || (assert!(!reserve_copy_work(11) && !has_work_room(1)), 0)).is_none());
    }

    #[test]
    fn review_refused_warp_charges_earlier_vectors() {
        let path =
            Arc::new(Node::path(NodeId(3), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let remaining = |paths| {
            let mut warp = image_envelope();
            let NodeKind::Envelope { content, .. } = &mut warp.kind else { panic!("expected an envelope") };
            content.insert(0, Arc::new(Node::group(NodeId(4), vec![path.clone(); paths])));
            let mut left = 32;
            assert!(expanded_group_charged(&warp, Hooks::default(), &mut left).is_none(), "the image mesh must refuse");
            left
        };
        assert!(remaining(12) < remaining(1), "the larger discarded vector warp must spend more generation capacity");
    }

    #[test]
    fn review_unmetered_hook_output_spends_budget_on_refusal() {
        let path =
            Arc::new(Node::path(NodeId(3), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let mut warp = image_envelope();
        let NodeKind::Envelope { content, options, .. } = &mut warp.kind else { panic!("expected an envelope") };
        *content = vec![path.clone()];
        options.distort_appearance = true;
        let appearance = |n: &Node| {
            (n.id == path.id).then(|| {
                let children = (5..17).map(|id| Arc::new(Node::group(NodeId(id), vec![]))).collect();
                Node::group(NodeId(4), children)
            })
        };
        let hooks = Hooks { appearance: Some(&appearance), ..Default::default() };
        let mut left = 8;
        assert!(expanded_group_charged(&warp, hooks, &mut left).is_none());
        assert_eq!(left, 0, "work an unmetered hook already produced spends the remaining allowance");
        let (expanded, count) = expanded_group_bounded(&warp, hooks, 20).unwrap();
        assert_eq!(count, expanded.count_with_masks());
    }

    #[test]
    fn review_warp_generation_refusal_aborts_bounded_placement() {
        let warp = image_envelope();
        let (_, cost) = expanded_group_bounded(&warp, Hooks::default(), 1000).unwrap();
        assert!(cost > 2, "the image produces mesh pieces");
        let _generating = Generating::enter();
        assert!(Generating::charge(MAX_GENERATED - mesh_warp_cost(4) + 1));
        let mut left = 1000;
        assert!(expanded_group_charged(&warp, Hooks::default(), &mut left).is_none(), "missing mesh pieces must refuse the arrangement");
        assert!(left < 1000, "a refused expansion still charges its reservations");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_past_the_horizon_takes_the_map_of_the_art_in_front_of_it() {
        // A point is in front of the horizon where w = 0.19 - x / 100 + y / 100 is above 0.
        let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, 0.01, 0.19]]);
        let at = |x: f64, y: f64| h.affine_at(Point::new(x, y)).expect("in front of the horizon");
        let past = Point::new(150.0, 10.0);
        let place = |p, art| affine_in_front(&h, p, || art);
        assert_eq!(place(Point::new(10.0, 10.0), None), at(10.0, 10.0), "its own derivative in front");
        assert_eq!(place(past, Some(Rect::new(0.0, 40.0, 20.0, 60.0))), at(10.0, 50.0), "the center of the art");
        // The center (55, 35) is past the horizon. (10, 10) has w = 0.19 and (10, 60) has w = 0.69.
        assert_eq!(place(past, Some(Rect::new(10.0, 10.0, 100.0, 60.0))), at(10.0, 60.0), "the corner farthest in front");
        assert_eq!(place(past, Some(Rect::new(100.0, 10.0, 120.0, 20.0))), Affine::IDENTITY, "all of the art is past the horizon");
        assert_eq!(place(past, None), Affine::IDENTITY);
    }

    #[test]
    fn a_gradient_placed_past_the_horizon_of_a_plane_goes_with_its_path() {
        // The horizon is at x = 100, and the map is (x, y) / (1 - x / 100).
        let map = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, 0.0, 1.0]]);
        let mut paint = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::new(vectorcraft_color::GradientKind::Radial, vec![]));
        paint.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(150.0, 10.0), end: Point::new(160.0, 10.0), aspect: 1.0, focal: None });
        let art = craft_geom::shapes::rectangle(Rect::new(40.0, 0.0, 60.0, 20.0));
        let n = Node::path(NodeId(1), art, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
        let drawn = Plane::of(map, &n, None).draw(&n).expect("a path is drawn on the plane");
        let Paint::Gradient(g) = drawn.appearance.fill_paint() else { panic!("a gradient") };
        // At the center (50, 10) the map gives (100, 20), and x grows by 4 and y by 0.4 for each point
        // to the right.
        let start = g.geom.expect("placed").start;
        assert!(start.distance(Point::new(500.0, 60.0)) < 1e-9, "{start:?}");
    }

    fn mesh_fixture() -> Node {
        let color = |_, col, _| (if col == 2 { Color::WHITE } else { Color::BLACK }, 1.0);
        let mesh = GradientMesh::from_grid(&[0.0, 0.5, 1.0], &[0.0, 1.0], &|u, v| Point::new(10.0 * u, 10.0 * v), &color);
        Node::new(NodeId(1), NodeKind::Mesh(mesh))
    }

    /// A repeat that becomes a group never knocks out its copies: On becomes Off, and so does
    /// Neutral in a knockout group, in a plain group and in the contents of an envelope alike. The
    /// groups around it keep their setting. A repeat expanded without what is around it gives a
    /// group with Off, which draws the same in any group.
    #[test]
    fn a_repeat_in_other_art_never_knocks_out_its_copies() {
        use crate::Knockout::{Neutral, Off, On};
        let mark = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        for (own, around, want) in [(On, Off, Off), (Neutral, Off, Neutral), (Off, Off, Off), (On, On, Off), (Neutral, On, Off)] {
            let mut repeat = Node::new(NodeId(2), NodeKind::Repeat(crate::RepeatSpec::grid(vec![Arc::new(mark.clone())], 2.0, 2.0)));
            repeat.knockout = own;
            assert_eq!(expand_deep(&repeat, None).knockout, Off, "a repeat with {own:?} expanded on its own");
            let mut group = Node::group(NodeId(3), vec![Arc::new(repeat)]);
            group.knockout = around;
            let kind = crate::live::EnvelopeKind::Mesh {
                rows: 1,
                cols: 1,
                points: crate::live::grid_points(Rect::new(0.0, 0.0, 40.0, 40.0), 1, 1),
                handles: vec![],
            };
            let envelope = Node::new(
                NodeId(4),
                NodeKind::Envelope {
                    content: vec![Arc::new(group.clone())],
                    kind: Box::new(kind),
                    frame: Box::new(Affine::IDENTITY),
                    options: Default::default(),
                    fidelity: 50.0,
                    editing: false,
                },
            );
            for (what, art) in [("group", group), ("envelope", envelope)] {
                let art = expand_deep(&art, None);
                let mut found = vec![];
                art.walk(&mut |n| {
                    if n.id == NodeId(3) {
                        assert_eq!(n.knockout, around, "{what}: the group keeps its setting");
                        found.push(n.children().unwrap()[0].knockout);
                    }
                });
                assert_eq!(found, [want], "{what}: the repeat has {own:?} in a group with {around:?}");
            }
        }
    }

    /// An attempt that ends in `Err` gives back the objects it charged and its refusals; one that ends in
    /// `Ok` does not.
    #[test]
    fn failed_work_gives_back_what_it_charged() {
        let refusals = generation_refusals();
        with_generation_budget(10, || {
            let failed = undoing_failed_work(|| if charge_generated(8) && !charge_generated(8) { Err(()) } else { Ok(()) });
            assert_eq!(failed, Err(()));
            assert_eq!(generation_refusals(), refusals);
            assert_eq!(undoing_failed_work(|| if charge_generated(8) { Ok(()) } else { Err(()) }), Ok(()), "all ten were given back");
            assert!(!charge_generated(8), "two are left");
        });
        assert_eq!(generation_refusals(), refusals.wrapping_add(1));
    }

    /// The live member hook gets the visible live objects below the evaluated object: not that
    /// object, a hidden one or a clipping path. Each comes with its level below that object.
    #[test]
    fn the_live_member_hook_gets_the_visible_live_objects_below_the_root() {
        let mesh = |id| Arc::new(Node { id: NodeId(id), ..mesh_fixture() });
        let mut hidden = mesh_fixture();
        (hidden.id, hidden.visible) = (NodeId(7), false);
        let clipped = Node::new(NodeId(4), NodeKind::Group { children: vec![mesh(5), mesh(6)], clip: true });
        let root = Node::group(NodeId(2), vec![mesh(3), Arc::new(clipped), Arc::new(hidden)]);
        let asked = std::cell::RefCell::new(vec![]);
        let own = |n: &Node, level: usize| {
            asked.borrow_mut().push((n.id, level));
            (n.id == NodeId(6)).then(|| Node::group(NodeId(60), vec![]))
        };
        let outline = |_: &Node, _: usize, _: bool| None;
        let hooks = Hooks { outline_at_depth: Some(DepthOutliner::new(&outline)), live_member: Some(&own), ..Default::default() };
        let art = expand_deep_hooks(&root, hooks);
        assert_eq!(asked.take(), [(NodeId(3), 1), (NodeId(6), 2)]);
        let member = |n: &Node, i: usize| Arc::clone(&n.children().unwrap()[i]);
        assert_eq!(*member(&member(&art, 1), 1), Node::group(NodeId(60), vec![]), "the hook's art stands for the object");
        assert_eq!(*member(&art, 0), expand_deep_hooks(&mesh(3), hooks), "without art from the hook, the object is evaluated");
        assert!(asked.take().is_empty(), "the evaluated object itself is left to the caller");
    }

    /// The art of a live object in a compound shape keeps the object's shape mode, when the live
    /// member hook gives it, when it is evaluated, and when an envelope around the shape bends it.
    #[test]
    fn evaluated_members_of_a_compound_shape_keep_their_shape_modes() {
        fn modes(n: &Node, out: &mut Vec<crate::ShapeMode>) {
            out.extend(Some(n.extras().shape_mode).filter(|m| *m != crate::ShapeMode::Add));
            for c in n.children().into_iter().flatten() {
                modes(c, out);
            }
        }
        let with_mode = |mut n: Node, id: u64, mode: crate::ShapeMode| {
            n.id = NodeId(id);
            n.extras_mut().shape_mode = mode;
            Arc::new(n)
        };
        let woven = Node::new(NodeId(0), NodeKind::Intertwine { children: vec![Arc::new(mesh_fixture())] });
        let members = vec![with_mode(mesh_fixture(), 3, crate::ShapeMode::Subtract), with_mode(woven, 4, crate::ShapeMode::Exclude)];
        let mut shape = Node::group(NodeId(2), members);
        shape.extras_mut().compound_shape = true;
        let want = [crate::ShapeMode::Subtract, crate::ShapeMode::Exclude];
        let own = |n: &Node, _: usize| (n.id == NodeId(3)).then(|| Node::group(NodeId(60), vec![]));
        let version = crate::live::WARP_NET;
        let warp = crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version };
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(shape.clone())],
            kind: Box::new(warp),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        };
        let root = |n: Node| Node::group(NodeId(1), vec![Arc::new(n)]);
        for (what, n) in [("the shape", root(shape)), ("an envelope around it", root(Node::new(NodeId(5), envelope)))] {
            let mut found = vec![];
            modes(&expand_deep_hooks(&n, Hooks { live_member: Some(&own), ..Default::default() }), &mut found);
            assert_eq!(found, want, "{what}");
        }
    }

    /// The copies of raised members are marked in a group that takes the shapes of its members, and not in
    /// one that does not, also when an envelope bends both.
    #[test]
    fn raised_copies_are_marked_where_a_group_takes_shapes() {
        use craft_geom::shapes::rectangle;
        let square = |id| Node::path(NodeId(id), rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let group_with_raised = |id: u64| {
            let mut back = square(id + 1);
            back.extras_mut().intertwine = Some(Box::new(rectangle(Rect::new(5.0, -5.0, 10.0, 15.0))));
            let woven = Node::new(NodeId(id + 2), NodeKind::Intertwine { children: vec![Arc::new(back), Arc::new(square(id + 3))] });
            Arc::new(Node::group(NodeId(id), vec![Arc::new(woven)]))
        };
        let both = Node::group(NodeId(1), vec![group_with_raised(10), group_with_raised(20)]);
        let version = crate::live::WARP_NET;
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(both.clone())],
            kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        };
        for (what, n) in [("the groups", both), ("an envelope around them", Node::new(NodeId(2), envelope))] {
            let art = expand_deep_hooks(&n, Hooks { takes_shapes: Some(|n| n.id == NodeId(10)), ..Default::default() });
            let mut marks = vec![];
            art.walk(&mut |c| marks.extend(c.clips().then_some(c.extras().raised_copy)));
            assert_eq!(marks, [true, false], "{what}");
        }
    }

    /// What the hidden hook returns is held while Distort Appearance bakes a hidden object, the
    /// visible ones in it, a disabled opacity mask and the mask of a clear clipping path, and not
    /// while it bakes the rest.
    #[test]
    fn the_hidden_hook_holds_its_value_while_art_that_does_not_draw_is_baked() {
        use std::{cell::Cell, rc::Rc};
        struct Entered(Rc<Cell<bool>>, bool);
        impl Drop for Entered {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let square =
            |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let envelope = |id, content: Vec<Node>| {
            Node::new(
                NodeId(id),
                NodeKind::Envelope {
                    content: content.into_iter().map(Arc::new).collect(),
                    kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: EnvelopeOptions { distort_appearance: true, ..Default::default() },
                    fidelity: 0.0,
                    editing: false,
                },
            )
        };
        let hide = |n: Node| Node { visible: false, ..n };
        let mask = |id, disabled| Some(Box::new(crate::OpacityMask { disabled, ..crate::OpacityMask::new(square(id), true) }));
        let (mut masked, mut clip) = (square(2), Node { opacity: 0.0, ..square(5) });
        masked.extras_mut().mask = mask(13, true);
        clip.extras_mut().mask = mask(6, false);
        let clipped = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(7))], clip: true });
        let shown = envelope(1, vec![masked, hide(Node::group(NodeId(8), vec![Arc::new(square(3))])), clipped]);
        let clear = Node { opacity: 0.0, ..square(14) };
        // A hidden contour still shapes its compound path.
        let compound = Node::new(NodeId(15), NodeKind::Compound { children: vec![Arc::new(hide(square(16)))], rule: craft_geom::FillRule::NonZero });
        let shown_too = envelope(17, vec![clear, compound]);
        let hidden_group = hide(Node::group(NodeId(9), vec![Arc::new(envelope(10, vec![square(11)]))]));
        let root = Node::group(NodeId(12), vec![Arc::new(shown), Arc::new(shown_too), Arc::new(hidden_group)]);
        let hidden = Rc::new(Cell::new(false));
        let baked = std::cell::RefCell::new(vec![]);
        let appearance = |n: &Node| {
            baked.borrow_mut().push((n.id.0, hidden.get()));
            None
        };
        let enter = || -> Box<dyn std::any::Any> { Box::new(Entered(Rc::clone(&hidden), hidden.replace(true))) };
        expand_deep_hooks(&root, Hooks { appearance: Some(&appearance), enter_hidden: Some(&enter), ..Default::default() });
        let first = [(2, false), (13, true), (8, true), (3, true), (4, false), (6, true), (7, false)];
        let then = [(14, true), (15, false), (16, false), (11, true)];
        assert_eq!(baked.take(), [&first[..], &then[..]].concat());
        assert!(!hidden.get());
    }

    /// What the enter hook returns for an object is held while the live objects in it are asked
    /// about, and dropped after them.
    #[test]
    fn the_enter_hook_holds_its_value_while_an_objects_members_are_evaluated() {
        use std::{cell::RefCell, rc::Rc};
        struct Entered(Rc<RefCell<Vec<NodeId>>>);
        impl Drop for Entered {
            fn drop(&mut self) {
                self.0.borrow_mut().pop();
            }
        }
        let mesh = |id| Arc::new(Node { id: NodeId(id), ..mesh_fixture() });
        let inner = Node::group(NodeId(4), vec![mesh(5)]);
        let root = Node::group(NodeId(2), vec![Arc::new(Node::group(NodeId(3), vec![Arc::new(inner)])), mesh(6)]);
        let around = Rc::new(RefCell::new(vec![]));
        let asked = RefCell::new(vec![]);
        let own = |n: &Node, _: usize| {
            asked.borrow_mut().push((n.id, around.borrow().clone()));
            None
        };
        let enter = |n: &Node| -> Option<Box<dyn std::any::Any>> {
            around.borrow_mut().push(n.id);
            Some(Box::new(Entered(Rc::clone(&around))))
        };
        expand_deep_hooks(&root, Hooks { live_member: Some(&own), enter_member: Some(&enter), ..Default::default() });
        assert_eq!(asked.take(), [(NodeId(5), vec![NodeId(3), NodeId(4)]), (NodeId(6), vec![])]);
        assert!(around.take().is_empty());
    }

    #[test]
    fn print_mesh_leaves_the_unused_estimate_for_later_art() {
        let node = mesh_fixture();
        let art = expand_live(&node);
        let actual = art.len();
        let upper = 2 * 8_usize.pow(2);
        assert!(actual < upper);
        let budget = upper + actual - 1;
        let remaining = std::cell::Cell::new(budget);
        let reserve = |nodes| {
            remaining.get().checked_sub(nodes).is_some_and(|left| {
                remaining.set(left);
                true
            })
        };
        let hooks = Hooks { reserve: Some(&reserve), ..Default::default() };
        assert_eq!(expand_live_hooks(&node, hooks), art);
        assert_eq!(expand_live_hooks(&node, hooks), art, "a later mesh can use the unused estimate");
        assert_eq!(remaining.get(), budget - 2 * actual);
    }

    #[test]
    fn print_mesh_reserves_each_patch_and_stops_on_cancel_or_refusal() {
        let node = mesh_fixture();
        let ordinary = expand_live(&node);
        let first_charge = std::cell::Cell::new(None);
        let stopped = std::cell::Cell::new(false);
        for cancel in [false, true] {
            first_charge.set(None);
            stopped.set(false);
            let reserve = |nodes| {
                assert!(!stopped.get(), "stop after the first refusal");
                if nodes == 0 {
                    stopped.set(cancel && first_charge.get().is_some());
                    return !stopped.get();
                }
                if first_charge.get().is_none() {
                    first_charge.set(Some(nodes));
                    return nodes < ordinary.len();
                }
                stopped.set(true);
                false
            };
            assert!(expand_live_hooks(&node, Hooks { reserve: Some(&reserve), ..Default::default() }).is_empty());
            assert_eq!(first_charge.get(), Some(1), "the first patch merges into one piece");
            assert!(stopped.get(), "the next patch must encounter cancellation or a refused charge");
        }
        let balance = std::cell::Cell::new(ordinary.len());
        let reserve = |nodes| {
            balance.get().checked_sub(nodes).is_some_and(|left| {
                balance.set(left);
                true
            })
        };
        assert_eq!(expand_live_hooks(&node, Hooks { reserve: Some(&reserve), ..Default::default() }), ordinary);
        assert_eq!(balance.get(), 0);
    }

    #[test]
    fn print_envelope_reserves_image_triangles_before_retaining_them() {
        let image = Node::new(
            NodeId(1),
            NodeKind::Image(Box::new(ImageObject {
                key: "image".into(),
                width: 32,
                height: 32,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        for preserve_shape in [PreserveShape::ClippingMask, PreserveShape::Transparency] {
            let envelope = Node::new(
                NodeId(2),
                NodeKind::Envelope {
                    content: vec![Arc::new(image.clone())],
                    kind: Box::new(crate::EnvelopeKind::Warp {
                        style: "arc".into(),
                        bend: 30.0,
                        h: 0.0,
                        v: 0.0,
                        horizontal: true,
                        version: crate::live::WARP_NET,
                    }),
                    fidelity: 100.0,
                    options: EnvelopeOptions { preserve_shape, ..EnvelopeOptions::NEW },
                    frame: Box::new(Affine::IDENTITY),
                    editing: false,
                },
            );
            let art = expand_live(&envelope);
            let actual = art.iter().map(Node::count_with_masks).sum::<usize>();
            assert!(actual > 100);
            let balance = std::cell::Cell::new(actual);
            let refused = std::cell::Cell::new(None);
            let reserve = |nodes| {
                if refused.get().is_some() {
                    return false;
                }
                if let Some(left) = balance.get().checked_sub(nodes) {
                    balance.set(left);
                    true
                } else {
                    refused.set(Some(nodes));
                    false
                }
            };
            let hooks = Hooks { reserve: Some(&reserve), ..Default::default() };
            assert_eq!(expand_live_hooks(&envelope, hooks), art);
            assert_eq!(balance.get(), 0);
            balance.set(10);
            assert!(expand_live_hooks(&envelope, hooks).is_empty());
            assert_eq!(refused.get(), Some(if preserve_shape == PreserveShape::Transparency { 2 } else { 3 }));
        }
    }

    #[test]
    fn print_envelope_charges_unlinked_masks_only_when_retained() {
        let shape = |id| Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let mut envelope = Node::new(
            NodeId(1),
            NodeKind::Envelope {
                content: vec![shape(2)],
                kind: Box::new(crate::EnvelopeKind::Warp {
                    style: "arc".into(),
                    bend: 30.0,
                    h: 0.0,
                    v: 0.0,
                    horizontal: true,
                    version: crate::live::WARP_NET,
                }),
                fidelity: 50.0,
                options: EnvelopeOptions::NEW,
                frame: Box::new(Affine::IDENTITY),
                editing: false,
            },
        );
        let charge = |envelope: &Node, without_masks| {
            let charged = Cell::new(0);
            let reserve = |nodes| {
                charged.set(charged.get() + nodes);
                true
            };
            let art = expand_live_hooks(envelope, Hooks { reserve: Some(&reserve), without_masks, ..Default::default() });
            assert_eq!(art.len(), 1);
            charged.get()
        };
        let baseline = charge(&envelope, false);
        let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("expected an envelope") };
        let mut mask = crate::OpacityMask::new(Node::group(NodeId(3), vec![shape(4), shape(5), shape(6)]), true);
        mask.linked = false;
        Arc::make_mut(&mut content[0]).extras_mut().mask = Some(Box::new(mask));
        assert_eq!(charge(&envelope, true), baseline);
        assert!(charge(&envelope, false) > baseline);
    }

    #[test]
    fn print_envelope_skips_hidden_direct_content_and_keeps_group_geometry() {
        let shape = |id, size, visible| {
            let mut node = Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art());
            node.visible = visible;
            Arc::new(node)
        };
        let group = Node::group(NodeId(4), vec![shape(1, 10.0, true), shape(2, 20.0, false)]);
        let envelope = Node::new(
            NodeId(5),
            NodeKind::Envelope {
                content: vec![shape(3, 30.0, false), Arc::new(group)],
                kind: Box::new(crate::EnvelopeKind::Warp {
                    style: "arc".into(),
                    bend: 35.0,
                    h: 0.0,
                    v: 0.0,
                    horizontal: true,
                    version: crate::live::WARP_NET,
                }),
                fidelity: 100.0,
                options: EnvelopeOptions::NEW,
                frame: Box::new(Affine::IDENTITY),
                editing: false,
            },
        );
        let ordinary = expand_live(&envelope);
        let actual = expand_live_hooks(&envelope, Hooks { reserve: Some(&|_| true), ..Default::default() });
        assert_eq!(actual, ordinary[1..]);
    }

    /// Nothing in an object that the caller of [`with_distorted_repeater_work`] leaves out is charged,
    /// when that object is expanded directly and when it is in an envelope. In an envelope, a distorted
    /// Repeater costs what it costs on its own, the live objects in its copies included. One in an
    /// opacity mask costs nothing.
    #[test]
    fn distorted_repeaters_left_out_cost_nothing_alone_and_in_an_envelope() {
        let square = |id, side| {
            let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            Arc::new(Node::path(NodeId(id), path, Appearance::default_art()))
        };
        let grid = Node::new(NodeId(1), NodeKind::Repeat(crate::RepeatSpec::grid(vec![square(2, 10.0)], 2.0, 2.0)));
        let mut spec = crate::RepeatSpec::repeater(vec![Arc::new(grid)], square(3, 100.0));
        let crate::RepeatKind::Repeater(layout) = &mut spec.kind else { panic!("a Repeater") };
        layout.distorted = true;
        let effect = crate::Effect { id: "distort.transform".into(), params: Default::default(), visible: true };
        layout.boundary_distortion = Some(Box::new(crate::repeater::BoundaryDistortion { outline: None, effects: vec![effect] }));
        let repeater = Node::new(NodeId(4), NodeKind::Repeat(spec));
        let envelope = |n: Node| {
            Node::new(
                NodeId(5),
                NodeKind::Envelope {
                    content: vec![square(6, 100.0), Arc::new(n)],
                    kind: Box::new(crate::EnvelopeKind::Warp {
                        style: "arc".into(),
                        bend: 35.0,
                        h: 0.0,
                        v: 0.0,
                        horizontal: true,
                        version: crate::live::WARP_NET,
                    }),
                    fidelity: 0.0,
                    options: EnvelopeOptions::NEW,
                    frame: Box::new(Affine::IDENTITY),
                    editing: false,
                },
            )
        };
        let hidden = |n: Node| Node { visible: false, ..n };
        let group = || Node::group(NodeId(7), vec![Arc::new(repeater.clone())]);
        let cost = |expand: &dyn Fn()| {
            let mut left = MAX_GENERATED;
            assert!(with_distorted_repeater_work(&mut left, |n| !n.visible, false, expand).is_some());
            MAX_GENERATED - left
        };
        let alone = cost(&|| drop(expand_deep(&repeater, None)));
        assert!(alone > cost(&|| drop(expand_live(&repeater))), "the live objects in the copies are charged too");
        for n in [envelope(repeater.clone()), envelope(group())] {
            assert_eq!(cost(&|| drop(expand_live(&n))), alone);
        }
        for (what, n) in [
            ("the Repeater", hidden(repeater.clone())),
            ("an envelope around it", hidden(envelope(repeater.clone()))),
            ("the Repeater in an envelope", envelope(hidden(repeater.clone()))),
            ("a group in an envelope", envelope(hidden(group()))),
        ] {
            let mut left = 0;
            let art = with_distorted_repeater_work(&mut left, |n| !n.visible, false, || expand_live(&n));
            assert!(art.is_some_and(|art| art == expand_live(&n)), "{what}: left out, so expanded without a charge");
        }
        // The steps of a blend can show a hidden key, also in a group that is a key. A blend with one
        // key has no steps.
        let lone = |n: Node| Node::new(NodeId(8), NodeKind::Blend { children: vec![Arc::new(n)], spec: Default::default() });
        // Its one step copies the second key, so the first is charged once.
        let blend = |n: Node| {
            let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..Default::default() };
            Node::new(NodeId(8), NodeKind::Blend { children: vec![Arc::new(n), square(11, 10.0)], spec: Box::new(spec) })
        };
        let nested = Node::group(NodeId(9), vec![Arc::new(hidden(repeater.clone()))]);
        for (what, n, charged) in [
            ("a hidden key", blend(hidden(repeater.clone())), true),
            ("a hidden group that is a key", blend(hidden(group())), true),
            ("in a group that is a key", blend(nested), true),
            ("in an envelope that is a key", blend(envelope(hidden(repeater.clone()))), false),
            ("a key of a hidden blend", hidden(blend(hidden(repeater.clone()))), false),
            ("the one key of a blend", lone(hidden(repeater.clone())), false),
            ("a shown one key of a blend", lone(repeater.clone()), true),
        ] {
            assert_eq!(cost(&|| drop(expand_deep(&n, None))), if charged { alone } else { 0 }, "{what}");
        }
        // Also when an envelope bends the art that the key is expanded into.
        let grid = Node::new(NodeId(10), NodeKind::Repeat(crate::RepeatSpec::grid(vec![Arc::new(repeater.clone())], 200.0, 200.0)));
        for (what, key) in [("a Repeater", repeater.clone()), ("a Repeater in a Grid Repeat", grid)] {
            let bent = |key: Node| cost(&|| drop(expand_live(&envelope(blend(key.clone())))));
            let shown = bent(key.clone());
            assert!(shown >= alone, "{what}");
            assert_eq!(bent(hidden(key)), shown, "{what} that is a hidden key in an envelope");
        }
        // The copies in a Grid Repeat, which all have the same id, keep a hidden Repeater left out.
        let source = Arc::new(hidden(repeater.clone()));
        let grid = Node::new(NodeId(10), NodeKind::Repeat(crate::RepeatSpec::grid(vec![source], 200.0, 200.0)));
        assert_eq!(cost(&|| drop(expand_deep(&grid, None))), 0, "hidden in a Grid Repeat");
        // An envelope bends a linked mask with the object, also inside another mask, and leaves an
        // unlinked one as it is. The Repeater in it costs nothing either way.
        let masked = |mut n: Node, art: Node, linked: bool| {
            let mut mask = crate::OpacityMask::new(art, true);
            mask.linked = linked;
            n.extras_mut().mask = Some(Box::new(mask));
            n
        };
        let shape = || (*square(12, 100.0)).clone();
        for linked in [false, true] {
            for (what, art) in [
                ("a Repeater", repeater.clone()),
                ("a hidden key", blend(hidden(repeater.clone()))),
                ("a mask in the mask", masked(shape(), repeater.clone(), true)),
            ] {
                let bent = envelope(masked(shape(), art.clone(), linked));
                assert_eq!(cost(&|| drop(expand_live(&bent))), 0, "{what} in a mask, linked: {linked}");
                // The Repeater after the mask is still charged.
                let pair = envelope(Node::group(NodeId(13), vec![Arc::new(masked(shape(), art, linked)), Arc::new(repeater.clone())]));
                assert_eq!(cost(&|| drop(expand_live(&pair))), alone, "beside {what} in a mask, linked: {linked}");
            }
        }
        // Each tile of a pattern that an envelope bends costs what its Repeater does, though the
        // tile's art is evaluated once.
        let mut pattern = crate::PatternDef::new("Tile", vec![Arc::new(repeater.clone())]);
        pattern.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        let place = || pattern.instances_in_for_warp(Affine::IDENTITY, Rect::new(10.0, 10.0, 290.0, 90.0), true, &|art| Some(expand_deep(art, None)));
        let tiles = place().unwrap().len();
        assert!(tiles > 1, "{tiles} tiles");
        assert_eq!(cost(&|| drop(place())), alone * tiles);
        let mut left = alone * tiles - 1;
        assert!(with_distorted_repeater_work(&mut left, |n| !n.visible, false, place).is_none(), "one object short");
    }

    /// The nodes to draw go where the repeated art is placed, within the limit, and only one for each repeated source.
    #[test]
    fn a_repeat_draws_other_nodes_where_its_art_is_placed() {
        let square =
            |side| Arc::new(Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art()));
        let doc = crate::Document::new(100.0, 100.0);
        let repeat = Node::new(NodeId(3), NodeKind::Repeat(crate::RepeatSpec::grid(vec![square(10.0)], 2.0, 2.0)));
        let drawing = |drawn, mut left| expanded_repeat_group_drawing(&repeat, &doc, drawn, &mut left);
        let corners = |group: &Node| -> Vec<_> {
            let copies = group.children().into_iter().flatten().flat_map(|copy| copy.children().into_iter().flatten());
            copies.filter_map(|art| art.geometric_bounds()).map(|b| (b.x0, b.y0)).collect()
        };
        let (plain, _) = expanded_repeat_group_charged(&repeat, &doc, &mut MAX_GENERATED.clone()).unwrap();
        let (drawn, used) = drawing(vec![square(4.0)], MAX_GENERATED).unwrap();
        assert!(corners(&plain).len() > 1);
        assert_eq!(corners(&drawn), corners(&plain), "a smaller square is not packed closer");
        assert!(drawing(vec![square(4.0)], used - 2).is_none(), "past the limit");
        assert!(drawing(vec![], MAX_GENERATED).is_none(), "no node for the source");
        assert!(drawing(vec![square(4.0), square(4.0)], MAX_GENERATED).is_none(), "two nodes for one source");
    }

    /// An envelope bends the unlinked opacity mask of a graph's copy of a design with the copy, also
    /// when the copy is type that is outlined first, and the bent art is still that copy. The mask
    /// of the same art outside a graph stays.
    #[test]
    fn envelopes_bend_the_unlinked_masks_of_graph_designs() {
        let square = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let outline = |n: &Node| matches!(n.kind, NodeKind::Text(_)).then(|| square(n.id.0));
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::ZERO, "a", crate::CharStyle::default()))));
        for copy in [square(1), text] {
            for in_graph in [true, false] {
                let mut copy = copy.clone();
                let mut mask = crate::OpacityMask::new(square(2), true);
                mask.linked = false;
                copy.extras_mut().mask = Some(Box::new(mask));
                copy.extras_mut().graph_design_art = true;
                let mut graph = Node::group(NodeId(3), vec![Arc::new(copy)]);
                graph.extras_mut().graph = in_graph.then(Default::default);
                let envelope = Node::new(
                    NodeId(5),
                    NodeKind::Envelope {
                        content: vec![Arc::new(graph)],
                        kind: Box::new(crate::EnvelopeKind::Warp {
                            style: "arc".into(),
                            bend: 35.0,
                            h: 0.0,
                            v: 0.0,
                            horizontal: true,
                            version: crate::live::WARP_NET,
                        }),
                        fidelity: 100.0,
                        options: EnvelopeOptions::NEW,
                        frame: Box::new(Affine::IDENTITY),
                        editing: false,
                    },
                );
                let art = Node::group(
                    NodeId(6),
                    expand_live_hooks(&envelope, Hooks { outline: Some(&outline), ..Default::default() }).into_iter().map(Arc::new).collect(),
                );
                let mut seen = 0;
                art.walk(&mut |n| {
                    let Some(mask) = n.extras().mask.as_deref() else { return };
                    seen += 1;
                    assert!(n.extras().graph_design_art, "the bent art is still the copy");
                    assert!(!mask.linked);
                    let still = square(2);
                    assert!(n.path_data() != still.path_data(), "the copy is bent");
                    let want = if in_graph { n.path_data() } else { still.path_data() };
                    assert!(mask.art.path_data() == want, "in a graph: {in_graph}");
                });
                assert_eq!(seen, 1);
            }
        }
    }

    /// An envelope gives no art when one of its members does not fit, nor does a blend when its keys do
    /// not fit, so all of it counts as left out.
    #[test]
    fn an_envelope_or_blend_that_gives_no_art_counts_whole() {
        let square = |id| Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::ZERO, "a", crate::CharStyle::default()))));
        let clip = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(text), square(3)], clip: true });
        let kind = crate::EnvelopeKind::Warp { style: "arc".into(), bend: 35.0, h: 0.0, v: 0.0, horizontal: true, version: crate::live::WARP_NET };
        let envelope = Node::new(
            NodeId(5),
            NodeKind::Envelope {
                content: vec![square(4), Arc::new(clip)],
                kind: Box::new(kind),
                fidelity: 100.0,
                options: EnvelopeOptions::NEW,
                frame: Box::new(Affine::IDENTITY),
                editing: false,
            },
        );
        // What the clipping type paints becomes more objects than there is room for.
        let separate = |_: &Node| Some(Node::group(NodeId(6), vec![square(7); 20]));
        let hooks = Hooks { separate_clip: Some(&separate), ..Default::default() };
        let (art, left_out) = with_generation_budget(5, || counting_left_out(|| expand_live_hooks(&envelope, hooks)));
        assert!(art.is_empty());
        assert_eq!(left_out, 5, "the envelope, its square, and the clip group with its two members");

        // A blend is refused before any of its art is made.
        let blend = Node::new(NodeId(8), NodeKind::Blend { children: vec![square(9), square(10)], spec: Default::default() });
        let hooks = Hooks { reserve: Some(&fits_generation), ..Default::default() };
        let (art, left_out) = with_generation_budget(1, || counting_left_out(|| expand_live_hooks(&blend, hooks)));
        assert!(art.is_empty());
        assert_eq!(left_out, 3, "the blend and its two keys");
    }

    /// A budget that counts anchors reserves, before anything is copied, the anchors of the paths an
    /// expansion clips by: the areas of an Intertwine group and the boundary of a clipped Repeater.
    #[test]
    fn a_budget_that_counts_anchors_reserves_the_paths_that_clip() {
        let rect = |side: f64| craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
        let circle = || craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 30.0, 30.0));
        let path = |id, data: PathData| Arc::new(Node::path(NodeId(id), data, Appearance::default()));
        let outline = |anchors: usize| {
            let at = |i: usize| Point::new(50.0, 50.0) + Vec2::from_angle(i as f64 / anchors as f64 * std::f64::consts::TAU) * 50.0;
            PathData::single(SubPath::polyline(&(0..anchors).map(at).collect::<Vec<_>>(), true))
        };
        let _budget = PlacementBudget::enter(usize::MAX, true);
        let size = |art: Vec<Node>| art.iter().map(placement_size).sum::<usize>();

        let mut raised = (*path(1, rect(10.0))).clone();
        raised.extras_mut().intertwine = Some(Box::new(outline(300)));
        raised.extras_mut().intertwine_tiers = vec![outline(200)];
        let mut hidden = raised.clone();
        hidden.visible = false;
        assert_eq!(placement_size(&raised), 1 + 4 + 500, "a copy of a member holds its areas");
        let reserved = Cell::new(0);
        let charge = |cost| {
            reserved.set(cost);
            true
        };
        let art = crate::intertwine::expand_bounded(&[Arc::new(raised), Arc::new(hidden), path(2, rect(10.0))], charge, None).unwrap();
        // Three members, and two copies in groups that clip to the areas.
        assert_eq!(reserved.get(), 3 * 5 + 2 * (5 + 2) + 500);
        assert_eq!(reserved.get(), size(art));

        let compound = Node::new(NodeId(4), NodeKind::Compound { children: vec![path(5, rect(100.0)), path(6, circle())], rule: Default::default() });
        // Opacity masks on the boundary and on a member of a compound one.
        let masked =
            |n: &Node, anchors: usize| n.clone().with_mask(Some(Box::new(crate::OpacityMask::new((*path(7, outline(anchors))).clone(), true))));
        let member = Arc::new(masked(&path(5, rect(100.0)), 700));
        let masked_compound = Node::new(NodeId(4), NodeKind::Compound { children: vec![member, path(6, circle())], rule: Default::default() });
        // A path with live corners stores its uncut outline too.
        let mut cut = (*path(4, rect(100.0))).clone();
        if let NodeKind::Path { live, .. } = &mut cut.kind {
            *live = Some(Box::new(crate::LiveShape::Path { base: outline(500), radii: vec![], kinds: vec![], radii_relative: false }));
        }
        let cut = Arc::new(cut);
        let cut_compound = Node::new(NodeId(8), NodeKind::Compound { children: vec![cut.clone(), path(6, circle())], rule: Default::default() });
        let boundaries = [
            ("a path", path(4, rect(100.0))),
            ("a compound path", Arc::new(compound)),
            ("a masked path", Arc::new(masked(&path(4, rect(100.0)), 400))),
            ("a masked compound path", Arc::new(masked(&masked_compound, 400))),
            ("a path with live corners", cut),
            ("a compound path with live corners", Arc::new(cut_compound)),
        ];
        for (boundary_kind, boundary) in boundaries {
            for reshaped in [None, Some((outline(300), craft_geom::FillRule::NonZero))] {
                let what = format!("{boundary_kind}, reshaped: {}", reshaped.is_some());
                let mut repeater = crate::RepeatSpec::repeater(vec![path(3, rect(10.0))], boundary.clone());
                let crate::RepeatKind::Repeater(grid) = &mut repeater.kind else { panic!("a Repeater") };
                grid.clipped = true;
                grid.boundary_distortion =
                    reshaped.map(|reshaped| Box::new(crate::repeater::BoundaryDistortion { outline: Some(reshaped), effects: vec![] }));
                reserved.set(0);
                let art = repeater.expand_bounded(None, false, charge).unwrap();
                assert!(!art.is_empty(), "{what}");
                assert_eq!(reserved.get(), size(art), "{what}");
            }
        }
    }

    /// The art an envelope draws for a live object or placed document in it has that object's
    /// effects, after the ones a distorted Repeater's group has from its boundary, also in a clipping
    /// path, where the frame of a placed document has them. A Pathfinder effect, which does nothing on
    /// such an object, stays off the art's group.
    #[test]
    fn envelopes_keep_the_effects_of_the_live_objects_in_them() {
        let square =
            |id, size| Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art()));
        let effect = |id: &str| crate::Effect { id: id.into(), params: Default::default(), visible: true };
        let warp = |content: Node| {
            Node::new(
                NodeId(20),
                NodeKind::Envelope {
                    content: vec![Arc::new(content)],
                    kind: Box::new(crate::EnvelopeKind::Warp {
                        style: "arc".into(),
                        bend: 35.0,
                        h: 0.0,
                        v: 0.0,
                        horizontal: true,
                        version: crate::live::WARP_NET,
                    }),
                    fidelity: 50.0,
                    options: EnvelopeOptions::NEW,
                    frame: Box::new(Affine::IDENTITY),
                    editing: false,
                },
            )
        };
        let mut repeater = crate::RepeatSpec::repeater(vec![square(1, 10.0)], square(2, 100.0));
        let crate::RepeatKind::Repeater(grid) = &mut repeater.kind else { panic!("a Repeater") };
        grid.distorted = true;
        grid.boundary_distortion = Some(Box::new(crate::repeater::BoundaryDistortion { outline: None, effects: vec![effect("distort.twist")] }));
        let placed = crate::PlacedDocument {
            link: crate::LinkInfo::new("/art/unread.vectorcraft"),
            key: "unread".into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let kinds: [(NodeKind, &[&str]); 6] = [
            (NodeKind::Blend { children: vec![square(1, 10.0), square(2, 20.0)], spec: Default::default() }, &[]),
            (warp((*square(1, 10.0)).clone()).kind, &[]),
            (NodeKind::Repeat(crate::RepeatSpec::grid(vec![square(1, 10.0)], 2.0, 2.0)), &[]),
            (NodeKind::Repeat(repeater), &["distort.twist"]),
            (NodeKind::Intertwine { children: vec![square(1, 10.0), square(2, 20.0)] }, &[]),
            (NodeKind::PlacedDocument(Box::new(placed)), &[]),
        ];
        for (kind, boundary) in kinds {
            let mut inner = Node::new(NodeId(10), kind);
            inner.appearance.effects.extend([effect("pathfinder.add"), effect("stylize.dropShadow")]);
            let name = format!("{:?}", inner.kind).chars().take(20).collect::<String>();
            let placed = matches!(inner.kind, NodeKind::PlacedDocument(_));
            let envelope = warp(inner);
            for (clipping, clipped_art) in [(false, false), (true, false), (true, true)] {
                let art = expand_live_hooks(&envelope, Hooks { clipping, clipped_art, ..Default::default() });
                assert_eq!(art.len(), 1, "{name}");
                assert_eq!(art[0].id, NodeId(10), "{name}");
                let ids = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
                let case = format!("{name}, clipping: {clipping}, clipped art: {clipped_art}");
                if placed && clipping && !clipped_art {
                    let [frame] = art[0].children().unwrap().as_slice() else { panic!("{case}: the frame") };
                    assert_eq!(ids(frame), ["pathfinder.add", "stylize.dropShadow"], "{case}");
                    assert!(ids(&art[0]).is_empty(), "{case}: the effects apply once");
                    continue;
                }
                assert_eq!(ids(&art[0]), [boundary, &["stylize.dropShadow"]].concat(), "{case}");
            }
        }
    }

    /// The frame that clips a placed document's art in an expanded clipping path moves as the document
    /// does by a Transform effect with Random on, whose shares come from the document's id.
    #[test]
    fn the_frame_of_expanded_placed_art_takes_the_documents_random_shares() {
        let placed = crate::PlacedDocument {
            link: crate::LinkInfo::new("/art/unread.vectorcraft"),
            key: "unread".into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut n = Node::new(NodeId(10), NodeKind::PlacedDocument(Box::new(placed)));
        let params = serde_json::json!({"moveH": 100.0, "random": true});
        n.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params, visible: true });
        let framed = n.with_framed_placed_art().unwrap();
        let [frame, art] = framed.children().unwrap().as_slice() else { panic!("the frame and the art") };
        assert_eq!((frame.id, art.id), (NodeId(0), NodeId(10)));
        assert_eq!(art.appearance.effects, n.appearance.effects);
        let moved = &frame.appearance.effects[0].params;
        assert_eq!(moved["random"], serde_json::json!(false));
        assert_eq!(moved["moveH"].as_f64(), Some(100.0 * crate::random_transform::share(10, 2)));
    }

    #[test]
    fn pattern_tiles_keep_the_fills_effects_and_are_marked_when_asked() {
        let square = |id, fill| {
            let look = Appearance::basic(fill, Paint::None, 0.0);
            Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
        };
        let tiles = |_: &str, _: Affine, _: Rect, _: TileArt| Some(vec![square(1, Paint::solid(Color::BLACK))]);
        let as_stored = |art: &Node, _: Affine| Some(art.clone());
        for (mark, stroke) in [(false, false), (true, false), (true, true)] {
            let mut n = square(2, crate::pattern::pattern_paint("Tiles"));
            n.extras_mut().outlined_text_stroke = stroke;
            let shadow = crate::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true };
            n.appearance.fill_mut().unwrap().effects.push(shadow.clone());
            let blend = |blend, overprint, mark| {
                let mut n = n.clone();
                let fill = n.appearance.fill_mut().unwrap();
                (fill.blend, fill.overprint) = (blend, overprint);
                pattern_art(&n, &tiles, mark, &as_stored).unwrap().children().unwrap()[0].blend
            };
            assert_eq!(blend(BlendMode::Normal, true, mark), if mark { BlendMode::Darken } else { BlendMode::Normal });
            assert_eq!(blend(BlendMode::Normal, false, mark), BlendMode::Normal);
            assert_eq!(blend(BlendMode::Screen, true, mark), BlendMode::Screen);
            let art = pattern_art(&n, &tiles, mark, &as_stored).unwrap();
            let group = &art.children().unwrap()[0];
            assert!(group.clips() && group.children().unwrap().len() == 2, "the shape and its tile: {group:?}");
            assert_eq!(group.appearance.effects, [shadow], "the fill's shadow falls from its tiles together");
            assert_eq!((group.extras().pattern_tiles, group.extras().outlined_text_stroke), (mark, stroke));
        }
    }

    fn tile_square(id: u64, fill: Paint) -> Node {
        let rect = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        Node::path(NodeId(id), rect, Appearance::basic(fill, Paint::None, 0.0))
    }

    /// An envelope with Distort Appearance and Distort Pattern Fills around a square with a pattern.
    fn patterned_envelope() -> Node {
        let NodeKind::Envelope { kind, frame, .. } = placement_tests::image_envelope().kind else { panic!("expected an envelope") };
        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..EnvelopeOptions::NEW };
        let content = vec![Arc::new(tile_square(3, crate::pattern::pattern_paint("Tiles")))];
        Node::new(NodeId(4), NodeKind::Envelope { content, kind, fidelity: 100.0, options, frame, editing: false })
    }

    /// The appearance of a tile's art is baked when the tile is evaluated, and not again when it bends.
    #[test]
    fn an_envelope_bakes_the_appearance_of_a_tile_once() {
        let square = tile_square(5, Paint::solid(Color::BLACK));
        let tiles = |_: &str, _: Affine, _: Rect, art: TileArt| Some(vec![art(&square)?]);
        let baked = std::cell::Cell::new(0);
        let appearance = |n: &Node| {
            baked.set(baked.get() + u32::from(n.id == NodeId(5)));
            None
        };
        expand_live_hooks(&patterned_envelope(), Hooks { pattern: Some(&tiles), appearance: Some(&appearance), ..Default::default() });
        assert_eq!(baked.get(), 1);
    }

    /// A bounded expansion, and one of only what shows, evaluate the shown art of a pattern's tile and
    /// not the hidden art, which spends nothing.
    #[test]
    fn a_bounded_envelope_does_not_evaluate_the_hidden_art_of_a_tile() {
        let copied = Arc::new(tile_square(1, Paint::solid(Color::BLACK)));
        let repeat = Node::new(NodeId(2), NodeKind::Repeat(crate::RepeatSpec::grid(vec![copied], 2.0, 2.0)));
        let hidden = Node { visible: false, ..repeat.clone() };
        let live = std::cell::RefCell::new(vec![]);
        let tiles = |_: &str, _: Affine, _: Rect, art: TileArt| {
            let art = [art(&repeat)?, art(&hidden)?];
            live.borrow_mut().extend(art.iter().map(is_live));
            Some(vec![])
        };
        let patterned = patterned_envelope();
        let hooks = Hooks { pattern: Some(&tiles), ..Default::default() };
        expand_live_hooks(&patterned, Hooks { reserve: Some(&|_| true), ..hooks });
        assert_eq!(live.take(), [false, true], "bounded");
        expand_live_hooks(&patterned, Hooks { visible_appearance_only: true, ..hooks });
        assert_eq!(live.take(), [false, true], "only what shows");
        expand_live_hooks(&patterned, hooks);
        assert_eq!(live.take(), [false, false], "unbounded");
    }

    #[test]
    fn bent_opacity_mask_pattern_tiles_keep_normal_blend() {
        let square = |id, fill| {
            Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0))
        };
        let tile = square(1, Paint::solid(Color::WHITE));
        let tiles = |_: &str, _: Affine, _: Rect, _: TileArt| Some(vec![tile.clone()]);
        let mut mask = square(2, crate::pattern::pattern_paint("Tiles"));
        mask.appearance.fill_mut().unwrap().overprint = true;
        let content = square(3, Paint::solid(Color::BLACK)).with_mask(Some(Box::new(crate::OpacityMask::new(mask, true))));
        let envelope = Node::new(
            NodeId(4),
            NodeKind::Envelope {
                content: vec![Arc::new(content)],
                kind: Box::new(crate::EnvelopeKind::Warp {
                    style: "arc".into(),
                    bend: 35.0,
                    h: 0.0,
                    v: 0.0,
                    horizontal: true,
                    version: crate::live::WARP_NET,
                }),
                fidelity: 100.0,
                options: EnvelopeOptions { distort_pattern_fills: true, ..EnvelopeOptions::NEW },
                frame: Box::new(Affine::IDENTITY),
                editing: false,
            },
        );
        let art = expand_live_hooks(&envelope, Hooks { pattern: Some(&tiles), mark_pattern_tiles: true, ..Default::default() });
        let mask = &art[0].extras().mask.as_ref().unwrap().art;
        let group = &mask.children().unwrap()[0];
        assert!(group.clips());
        assert_eq!(group.blend, BlendMode::Normal);
        assert!(!group.extras().pattern_tiles);
        assert_ne!(group.children().unwrap()[1].kind, tile.kind, "the mask's tile bends with the art");
    }

    /// A piece of a warped image in flat art shows the same cells of the image in an envelope as the
    /// same piece placed on the page by the affine map of the plane: those that its triangle reaches
    /// into. A plane that distorts the image leaves the same cells.
    #[test]
    fn an_image_piece_on_a_plane_is_cut_where_its_clip_shows_it() {
        let triangle = [(22.0, 12.0), (43.0, 12.0), (43.0, 33.0)].map(Point::from);
        let piece = || {
            let clip = Node::path(NodeId(3), PathData::single(SubPath::polyline(&triangle, true)), Appearance::default());
            let xf = Affine::IDENTITY;
            let image = ImageObject { key: "image".into(), width: 100, height: 100, xf, link: None, placement: Default::default(), pixels: None };
            let image = Node::new(NodeId(4), NodeKind::Image(Box::new(image)));
            let mut piece = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(image)], clip: true });
            piece.extras_mut().warp_piece = true;
            piece
        };
        let on_plane = |mut n: Node, map: Homography| {
            n.extras_mut().flat_of = Some(Box::new(map));
            n
        };
        // The corners and the image placement of each piece that the envelope makes of the image.
        let pieces = |n: Node| {
            // The box of the envelope, the same around each piece.
            let around = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)), Appearance::default());
            let envelope = Node::new(
                NodeId(2),
                NodeKind::Envelope {
                    content: vec![Arc::new(around), Arc::new(n)],
                    kind: Box::new(crate::EnvelopeKind::Warp {
                        style: "arc".into(),
                        bend: 30.0,
                        h: 0.0,
                        v: 0.0,
                        horizontal: true,
                        version: crate::live::WARP_NET,
                    }),
                    fidelity: 50.0,
                    options: EnvelopeOptions::default(),
                    frame: Box::new(Affine::IDENTITY),
                    editing: false,
                },
            );
            let mut pieces = vec![];
            for n in expand_live(&envelope) {
                n.walk(&mut |n| {
                    if let Some(corners) = warp_piece_corners(n)
                        && let Some(NodeKind::Image(im)) = n.warp_piece_image().map(|image| &image.kind)
                    {
                        pieces.push((corners, im.xf));
                    }
                });
            }
            pieces
        };
        // Drawn 1.5 times as large at (60, 40), away from where the piece is flat.
        let placed = {
            let mut n = piece();
            n.transform(Affine::new([1.5, 0.0, 0.0, 1.5, 60.0, 40.0]), false);
            pieces(n)
        };
        // The triangle reaches into 3 columns and 3 rows of the 10 of each, two pieces a cell.
        assert_eq!(placed.len(), 18);
        let map = Homography([[1.5, 0.0, 60.0], [0.0, 1.5, 40.0], [0.0, 0.0, 1.0]]);
        for (what, n) in [("the piece", on_plane(piece(), map)), ("its group", on_plane(Node::group(NodeId(6), vec![Arc::new(piece())]), map))] {
            let drawn = pieces(n);
            assert_eq!(drawn.len(), placed.len(), "{what}");
            for ((corners, xf), (want, want_xf)) in drawn.iter().zip(&placed) {
                for (p, q) in corners.iter().zip(want) {
                    assert!(p.distance(*q) < 1e-6, "{what}: {corners:?}, not {want:?}");
                }
                let off = xf.as_coeffs().iter().zip(want_xf.as_coeffs()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
                assert!(off < 1e-6, "{what}: {xf:?}, not {want_xf:?}");
            }
        }
        // An opened document has the triangle above its image, marked.
        let mut opened = piece();
        let members = opened.children_mut().unwrap();
        Arc::make_mut(&mut members[0]).set_clipping_path(true);
        members.reverse();
        assert_eq!(warp_piece_corners(&opened), Some(triangle));
        let mut with_more = opened.clone();
        let image = with_more.children().unwrap()[0].clone();
        with_more.children_mut().unwrap().insert(0, image);
        assert_eq!(warp_piece_corners(&with_more), None, "a piece that clips two images");
        let mut distorted = opened.clone();
        let image = Arc::make_mut(&mut distorted.children_mut().unwrap()[0]);
        image.set_image_corners([(0.0, 0.0), (100.0, 10.0), (90.0, 100.0), (0.0, 80.0)].map(Point::from)).unwrap();
        assert_eq!(warp_piece_corners(&distorted), None, "a piece whose image is distorted");
        assert_eq!(pieces(on_plane(opened.clone(), map)), pieces(on_plane(piece(), map)), "the triangle above the image");
        let [mut above, mut below] = [opened, piece()];
        for n in [&mut above, &mut below] {
            move_warp_piece(n, &|p| p + Vec2::new(5.0, 7.0));
        }
        let moved = |n: &Node| (warp_piece_corners(n).unwrap(), n.warp_piece_image().unwrap().clone());
        assert_eq!(moved(&above), moved(&below));
        assert_ne!(moved(&above), moved(&piece()));
        // Drawn at x / (1 + x / 100), the triangle's corner at 43 is at 30, where the flat image has other cells.
        let distorted = pieces(on_plane(piece(), Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.01, 0.0, 1.0]])));
        assert_eq!(distorted.len(), 18, "the same cells of an image that the plane distorts");
    }

    /// The anchors that the plane of [`on_a_plane`] gives [`square`], more than it has when flat.
    fn square_on_plane() -> usize {
        let (flat, plane) = (square(1), on_a_plane(Hooks::default(), None).plane.unwrap());
        let anchors = plane.draw(&flat).unwrap().own_anchors();
        assert!(anchors > flat.own_anchors() + 11, "the plane cuts the square's sides");
        anchors
    }

    fn square(id: u64) -> Node {
        Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art())
    }

    /// A warper that leaves the page as it is, for flat art as large as [`square`] on a plane in
    /// perspective.
    fn on_a_plane<'a>(hooks: Hooks<'a>, prepaid: Option<&'a Cell<usize>>) -> Warper<'a> {
        let map = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
        Warper {
            f: &|p| p,
            piece: f64::INFINITY,
            eps: 0.5,
            cells: 4,
            shown: None,
            hooks,
            options: EnvelopeOptions { distort_appearance: true, ..Default::default() },
            depth: 0,
            type_outlines: false,
            prepaid,
            hidden: false,
            scope: MaskScope::default(),
            tiles: Tiles::None,
            knocks_out: false,
            plane: Some(Plane::of(map, &square(1), None)),
            mask_plane: None,
            member_mask_plane: None,
            baked: false,
            stands_for_instance: false,
        }
    }

    /// A budget that counts anchors refuses a path, or the contours of a compound path, whose objects
    /// and anchors on its plane do not all fit, before it takes anything for the object.
    #[test]
    fn a_path_on_a_plane_is_refused_before_it_is_cut() {
        let compound =
            Node::new(NodeId(4), NodeKind::Compound { children: vec![Arc::new(square(2)), Arc::new(square(3))], rule: Default::default() });
        let one = square_on_plane();
        for (what, n, objects, anchors) in [("path", square(1), 1, one), ("compound path", compound, 3, 2 * one)] {
            let map = |room: usize, prepaid: usize| {
                let _budget = PlacementBudget::enter(room, true);
                let prepaid = Cell::new(prepaid);
                let warper = on_a_plane(Hooks::default(), Some(&prepaid));
                CUT_ON_PLANE.set(0);
                let mapped = map_node(&n, &warper);
                (mapped.map(|n| placement_size(&n)), PlacementBudget::left(), CUT_ON_PLANE.get())
            };
            let (size, paths) = (objects + anchors, anchors / one);
            assert_eq!(map(size, 0), (Some(size), 0, paths), "{what}");
            assert_eq!(map(0, size), (Some(size), 0, paths), "{what} paid for by what made it");
            assert_eq!(map(size - 10, 10), (Some(size), 0, paths), "{what} paid for in part");
            assert_eq!(map(anchors, 0), (None, anchors, 0), "{what} with room for its anchors alone");
            assert_eq!(map(0, anchors), (None, 0, 0), "{what} whose anchors alone are paid for");
            assert_eq!(map(size - 1, 0), (None, size - 1, 0), "{what} past the room");
            assert_eq!(map(size - 11, 10), (None, size - 11, 0), "{what} past the room and what is paid for");
        }
    }

    /// The pieces of an object's fills and strokes, and the clipping path whose stroke bends, are cut
    /// and drawn on their plane only when a budget that counts anchors has room for them. The hooks
    /// that take them once they are drawn are not asked otherwise. The art under a marked clipping path
    /// does not count toward that path.
    #[test]
    fn pieces_and_clipping_paths_are_refused_before_a_plane_cuts_them() {
        let asked = Cell::new(0);
        let drawn = |_: &Node| -> Option<Node> {
            asked.set(asked.get() + 1);
            None
        };
        // What makes the pieces has paid for them as they are when flat.
        let pieces = |_: &Node| {
            let made = Node::group(NodeId(5), vec![Arc::new(square(6)), Arc::new(square(7))]);
            PlacementBudget::reserve(placement_size(&made)).then_some(made)
        };
        let baked = |_: &Node| -> Option<Node> { None };
        let of_items = Hooks { item_pieces: Some(&pieces), piece_group_effects: Some(&drawn), ..Default::default() };
        let of_clip = Hooks { appearance: Some(&baked), separate_clip_paint: Some(&drawn), ..Default::default() };
        let clipped = Node::new(NodeId(8), NodeKind::Group { children: vec![Arc::new(square(2)), Arc::new(square(3))], clip: true });
        // A group whose marked clipping path is above art with more anchors.
        let dense =
            Node::new(NodeId(4), NodeKind::Compound { children: (10..20).map(|id| Arc::new(square(id))).collect(), rule: Default::default() });
        let mut clip = square(3);
        clip.set_clipping_path(true);
        let marked = Node::new(NodeId(8), NodeKind::Group { children: vec![Arc::new(dense), Arc::new(clip)], clip: true });
        // One whose clipping path is made of pieces.
        let mut clip = Node::group(NodeId(9), vec![Arc::new(square(6)), Arc::new(square(7))]);
        clip.extras_mut().clip_pieces = true;
        let in_pieces = Node::new(NodeId(8), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(3))], clip: true });
        let one = square_on_plane();
        // The paths with the groups that hold them, and the anchors of the paths.
        let cases = [
            ("pieces", square(1), of_items, 3 + 2 * one),
            ("clip", clipped, of_clip, 2 + one),
            ("marked clip", marked.clone(), of_clip, 2 + one),
            ("clip of pieces", in_pieces, of_clip, 4 + 2 * one),
        ];
        for (what, n, hooks, cost) in cases {
            let asks = |room: usize, counts_anchors: bool| {
                let _budget = PlacementBudget::enter(room, counts_anchors);
                let warper = on_a_plane(hooks, None);
                asked.set(0);
                CUT_ON_PLANE.set(0);
                let mapped = map_node(&n, &warper);
                (asked.get(), mapped.is_none() && PlacementBudget::refused())
            };
            assert_eq!(asks(usize::MAX, true), (1, false), "{what}");
            assert_eq!(asks(cost, true).0, 1, "{what} that just fit");
            assert_eq!(asks(cost - 1, true), (0, true), "{what} past the room");
            assert_eq!(CUT_ON_PLANE.get(), 0, "{what} past the room are not cut");
            assert_eq!(asks(cost - 1, false), (1, false), "{what} in a budget of objects alone");
        }
        // The separate art that the hook gives is mapped as it is on the page, without the plane again.
        let unpainted = |n: &Node| {
            let mut n = n.clone();
            Arc::make_mut(&mut n.children_mut()?[1]).appearance = Appearance::default().into();
            Some(n)
        };
        let separating = Hooks { separate_clip_paint: Some(&unpainted), ..of_clip };
        let mapped = map_node(&marked, &on_a_plane(separating, None)).unwrap();
        let clip: &Node = mapped.clipping_path().unwrap();
        assert!(clip.appearance.items.is_empty(), "the hook's art");
        let on_page = on_a_plane(Hooks::default(), None).plane.unwrap().draw(&square(3)).unwrap();
        let [got, want] = [clip, &on_page].map(|n| n.geometric_bounds().unwrap());
        assert!((got.x1 - want.x1).abs() < 1e-6 && (got.y1 - want.y1).abs() < 1e-6, "{got:?}, not {want:?}");
        // Neither the room nor what is paid for holds the clip group and its clipping path alone.
        for (prepaid, want) in [(10, 1), (9, 0)] {
            let _budget = PlacementBudget::enter(2 + one - 10, true);
            asked.set(0);
            map_node(&marked, &on_a_plane(of_clip, Some(&Cell::new(prepaid))));
            assert_eq!(asked.get(), want, "{prepaid} objects and anchors paid for");
        }
        let art = on_a_plane(Hooks::default(), None).plane.unwrap().with_drawn_clip(&marked);
        let anchors_and_mark = |c: &Arc<Node>| {
            let mut anchors = 0;
            c.walk(&mut |n| anchors += n.own_anchors());
            (anchors, c.extras().flat_of.is_some())
        };
        let drawn = art.children().unwrap().iter().map(anchors_and_mark).collect::<Vec<_>>();
        let flat = 10 * square(2).own_anchors();
        assert_eq!(drawn, [(flat, true), (one, false)], "the marked path is drawn, and the art under it stays flat");
    }

    /// The effects of a clip group whose clipping path keeps its paint run on the flat group, before the
    /// plane draws its members, as for a group whose clipping path paints nothing.
    #[test]
    fn a_clip_group_that_keeps_its_clip_paint_is_baked_flat() {
        let mut group = Node::new(NodeId(8), NodeKind::Group { children: vec![Arc::new(square(2)), Arc::new(square(3))], clip: true });
        let params = serde_json::json!({"moveH": 10.0});
        group.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params, visible: true });
        let [asked, baked] = [const { Cell::new(0) }; 2];
        let kept = |_: &Node| -> Option<Node> {
            asked.set(asked.get() + 1);
            None
        };
        let flat = square(2).own_anchors();
        let bake = |n: &Node| -> Option<Node> {
            if matches!(n.kind, NodeKind::Group { .. }) {
                baked.set(baked.get() + 1);
                assert!(n.extras().flat_of.is_some(), "the group is marked as flat");
                let members = n.children().unwrap().iter().map(|c| (c.own_anchors(), c.extras().flat_of.is_some())).collect::<Vec<_>>();
                assert_eq!(members, [(flat, false), (flat, false)], "neither member is drawn or marked");
            }
            None
        };
        let hooks = Hooks { appearance: Some(&bake), separate_clip_paint: Some(&kept), ..Default::default() };
        let mapped = map_node(&group, &on_a_plane(hooks, None)).unwrap();
        assert_eq!((asked.get(), baked.get()), (1, 1));
        let on_page = on_a_plane(Hooks::default(), None).plane.unwrap().draw(&square(2)).unwrap();
        let want = on_page.geometric_bounds().unwrap();
        let members = mapped.children().unwrap();
        assert_eq!(members.len(), 2);
        for c in members {
            let got = c.geometric_bounds().unwrap();
            assert!((got.x1 - want.x1).abs() < 1e-6 && (got.y1 - want.y1).abs() < 1e-6, "{got:?}, not {want:?}");
        }
    }

    #[test]
    fn repeat_and_blend_charge_before_copying_and_stop_on_refusal() {
        let mut key = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut mask = crate::OpacityMask::new(Node::group(NodeId(2), vec![]), true);
        mask.linked = false;
        let mask_art = Arc::clone(&mask.art);
        key.extras_mut().mask = Some(Box::new(mask));
        let key = Arc::new(key);
        let repeat = NodeKind::Repeat(crate::RepeatSpec::grid(vec![key.clone()], 2.0, 2.0));
        let spec = crate::BlendSpec { spacing: crate::BlendSpacing::Steps(3), ..Default::default() };
        let blend = NodeKind::Blend { children: vec![key.clone(), key], spec: Box::new(spec) };
        for kind in [repeat, blend] {
            let node = Node::new(NodeId(3), kind);
            let generated = expand_live(&node).iter().map(Node::count_with_masks).sum::<usize>();
            let references = Arc::strong_count(&mask_art);
            // Room for one node fewer than it generates is refused, and so is no room at all.
            for room in [generated - 1, 0] {
                let charged = std::cell::Cell::new(0);
                let reserve = |nodes| {
                    assert!(charged.get() <= room, "stop after the first refusal");
                    assert_eq!(Arc::strong_count(&mask_art), references, "reserve before copying the keys or source");
                    charged.set(charged.get() + nodes);
                    charged.get() <= room
                };
                assert!(expand_live_hooks(&node, Hooks { reserve: Some(&reserve), ..Default::default() }).is_empty());
                assert!(charged.get() > room);
            }
        }
    }
}
