use std::cell::Cell;

use super::envelope::{EnvelopeOptions, PreserveShape, expand_envelope};
use super::mesh::{GradientMesh, MeshPiece};
use super::warp::map_nonlinear;
use super::{
    Affine, Appearance, AppearanceItem, Arc, Color, FillLayer, ImageObject, Node, NodeId, NodeKind, Paint, PathData, Point, Rect, SubPath, Vec2,
};
use crate::pattern::MaskScope;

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
/// `region` (see [`crate::PatternDef::instances_in`]); `None` without such a swatch.
pub type PatternTiles<'a> = &'a dyn Fn(&str, Affine, Rect) -> Option<Vec<Node>>;

/// What live evaluation asks of the crates above this one (`vectorcraft-effects` supplies them).
#[derive(Clone, Copy, Default)]
pub struct Hooks<'a> {
    /// Type as its glyph outlines, a symbol instance as its art (see [`Outliner`]).
    pub outline: Outliner<'a>,
    /// Outline the node at its drawing depth when evaluating print artwork.
    pub outline_at_depth: Option<DepthOutliner<'a>>,
    /// The art being evaluated supplies clipping geometry, where symbol instances add nothing.
    pub clipping: bool,
    /// Distort Appearance: a path's strokes and geometry effects baked into filled art (`None`
    /// when it has none to bake).
    pub appearance: Outliner<'a>,
    /// Distort Appearance for the pieces of type's glyph outlines: their geometry effects baked
    /// as [`Hooks::appearance`] bakes them, their strokes left as strokes, which then paint along
    /// the bent outlines at their own weight (#6644). `None` when a piece has nothing to bake, and
    /// without this hook nothing in type's outlines is baked.
    pub type_appearance: Outliner<'a>,
    /// Distort Appearance for a clipping path: bake geometry effects into the shape it clips to,
    /// whether or not it paints, and keep its fills and strokes.
    pub clip_appearance: Outliner<'a>,
    /// Expand artwork and bake appearance only for visible envelope output.
    pub visible_appearance_only: bool,
    /// The art being evaluated is in a hidden object that [`Self::visible_appearance_only`] still
    /// evaluates for its geometry, such as a hidden clipping path: nothing in it paints.
    #[doc(hidden)]
    pub geometry_only: bool,
    /// Distort Pattern Fills: the tiles a pattern fill lays (see [`PatternTiles`]).
    pub pattern: Option<PatternTiles<'a>>,
    /// In a clipping path, the `appearance` and `pattern` hooks of painted art, which the linked
    /// opacity masks in it bend with.
    #[doc(hidden)]
    pub painted_hooks: Option<(Outliner<'a>, Option<PatternTiles<'a>>)>,
    /// The document whose symbols' art counts toward the instance budget of a Repeat of their
    /// instances ([`crate::RepeatSpec::expand`]).
    pub symbols: Option<&'a crate::Document>,
    /// Charge generated nodes, or check cancellation with zero. After refusal, keep returning false.
    pub reserve: Option<&'a dyn Fn(usize) -> bool>,
    /// A clip group whose clipping path is type, as its glyph clip with the type's paint as
    /// separate art, before an envelope maps it (`None` when it has no such clip).
    pub separate_clip: Outliner<'a>,
    /// Mark the groups that hold the copies of distorted Repeaters
    /// ([`crate::NodeExtras::repeater_copies`]).
    pub mark_repeater_copies: bool,
    /// A placed document's art evaluated in its file's coordinates, then placed.
    pub placed_art: Option<crate::placed_document::FileArtHook<'a>>,
}

impl Hooks<'_> {
    pub(super) fn child(self) -> Self {
        Self { outline_at_depth: self.outline_at_depth.map(|o| DepthOutliner { level: o.level + 1, ..o }), ..self }
    }

    fn with_clipping(self, clipping: impl FnOnce(bool) -> bool) -> Self {
        let clipping = clipping(self.clipping);
        Self { outline_at_depth: self.outline_at_depth.map(|o| DepthOutliner { clipping, ..o }), clipping, ..self }
    }

    /// The hooks for a member of a container. A clipping path (`is_clip`) and everything in it
    /// supply a region, so strokes stay strokes and pattern fills stay paint there.
    fn member(self, is_clip: bool) -> Self {
        let hooks = self.child().with_clipping(|clipping| clipping || is_clip);
        if is_clip {
            Self {
                painted_hooks: hooks.painted_hooks.or(Some((hooks.appearance, hooks.pattern))),
                appearance: hooks.clip_appearance,
                pattern: None,
                ..hooks
            }
        } else {
            hooks
        }
    }

    /// The hooks for the art of a linked opacity mask, which is painted art also in a clipping path.
    fn mask_art(self) -> Self {
        let hooks = self.child().with_clipping(|_| false);
        if let Some((appearance, pattern)) = hooks.painted_hooks { Self { appearance, pattern, painted_hooks: None, ..hooks } } else { hooks }
    }

    /// Is `n` left unevaluated because it does not draw ([`Self::visible_appearance_only`])?
    pub(super) fn skips(&self, n: &Node) -> bool {
        self.visible_appearance_only && (!n.visible || n.is_template())
    }

    fn outline_node(self, n: &Node) -> Option<Node> {
        match self.outline_at_depth {
            Some(o) => (o.outline)(n, o.level, o.clipping),
            None => self.outline.and_then(|h| h(n)),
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

/// How deep hooks may nest art inside art (symbols in symbols, envelopes in envelopes) before
/// the rest is left as it is: a file can make a symbol contain itself.
pub const MAX_HOOK_DEPTH: u32 = 16;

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
    pub(super) hooks: Hooks<'a>,
    pub(super) options: EnvelopeOptions,
    /// How many hooks the art being mapped came through.
    pub(super) depth: u32,
    /// Are groups marked as type's glyph outlines ([`crate::NodeExtras::type_outlines`]) in the art
    /// being mapped type that live evaluation outlined: the type of the envelope's contents, or of
    /// a live object in them, such as an envelope inside the envelope? Their strokes then paint
    /// along the bent outlines at their own weight (#6644). Groups so marked in the contents as
    /// they are, art an earlier Expand made of type, are plain art.
    pub(super) type_outlines: bool,
    /// Reservations made by the expansion or hook whose result the envelope is mapping.
    pub(super) prepaid: Option<&'a Cell<usize>>,
    /// Retain hidden source geometry without generating its artwork.
    pub(super) hidden: bool,
    /// Which opacity masks bend with the art they mask.
    pub(super) scope: MaskScope,
}

impl Warper<'_> {
    /// This warper one hook deeper (`None` past [`MAX_HOOK_DEPTH`]).
    fn deeper(&self) -> Option<Self> {
        (self.depth < MAX_HOOK_DEPTH).then_some(Self { depth: self.depth + 1, ..*self })
    }

    fn map_generated(&self, node: &Node, before: usize) -> Option<Node> {
        // Remapping nodes already charged by their producer should use those reservations.
        // Keep that credit local to this output so a later sibling pays for its own work.
        let reserved = before - PlacementBudget::left();
        let prepaid = if PlacementBudget::active() {
            let count = node.count_with_masks();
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

    fn reserve_node(&self) -> bool {
        if let Some(prepaid) = self.prepaid
            && let Some(left) = prepaid.get().checked_sub(1)
        {
            prepaid.set(left);
            true
        } else {
            PlacementBudget::reserve(1)
        }
    }
}

/// `to` (art standing in for `from`: its outlines, its art) with `from`'s name, visibility,
/// transparency, opacity mask, mark of a graph's copy of a design and effects.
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
    if from.extras().graph_design_art {
        to.extras_mut().graph_design_art = true;
    }
    to.appearance.effects = from.appearance.effects.clone();
    to
}

pub(super) fn map_node(n: &Node, w: &Warper) -> Option<Node> {
    if PlacementBudget::refused() || !w.hooks.reserve.is_none_or(|reserve| reserve(0)) {
        return None;
    }
    // The art generated from `n` below bends in the scope of `n`.
    let w = &Warper { scope: w.scope.at(n), ..*w };
    if w.hidden {
        return map_plain_node(n, w);
    }
    let _charging = RepeaterCharging::enter(n);
    // A hidden contour retains its effects, and a hidden clipping path still bakes its geometry effects.
    let hidden;
    let w = if w.hooks.skips(n) {
        hidden = Warper {
            hooks: Hooks {
                appearance: w.hooks.appearance.filter(|_| w.hooks.clipping),
                type_appearance: None,
                painted_hooks: None,
                visible_appearance_only: false,
                geometry_only: true,
                ..w.hooks
            },
            ..*w
        };
        &hidden
    } else {
        w
    };
    // The clip outline would replace clipping type with its unpainted glyphs, so its fills,
    // strokes, frame and inline art are kept apart from the region first.
    if n.clips()
        && n.children().and_then(|c| c.first()).is_some_and(|first| first.visible && matches!(first.kind, NodeKind::Text(_)))
        && let Some(separated) = w.hooks.separate_clip.and_then(|h| h(n))
    {
        return map_node(&separated, w);
    }
    let deeper = w.deeper();
    // Distort Appearance: strokes and geometry effects bend with the art.
    let before = PlacementBudget::left();
    if w.options.distort_appearance
        && let Some(d) = &deeper
        && let Some(o) = w.hooks.appearance.and_then(|h| h(n))
    {
        return d.map_generated(&o, before);
    }
    if PlacementBudget::refused() {
        return None;
    }
    // Distort Pattern Fills: the tiles bend with the art (not the patterns inside them).
    let before = PlacementBudget::left();
    if w.options.patterns()
        && let Some(d) = &deeper
        && let Some(o) = w.hooks.pattern.and_then(|p| pattern_art(n, p))
    {
        let inner = Warper { options: EnvelopeOptions { distort_pattern_fills: false, ..d.options }, ..*d };
        return inner.map_generated(&o, before);
    }
    if PlacementBudget::refused() {
        return None;
    }
    let before = PlacementBudget::left();
    match &n.kind {
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
            if let Some(d) = deeper {
                // Type outlined while expanding this artwork stays type under the outer warp.
                let d = Warper { type_outlines: true, ..d };
                return d.map_generated(&expanded_group_hooks(n, w.hooks), before);
            }
        }
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } if !w.hooks.clipping || matches!(n.kind, NodeKind::Text(_)) => {
            if let Some(d) = deeper
                && let Some(o) = w.hooks.outline_node(n)
            {
                let d = Warper { type_outlines: d.type_outlines || matches!(n.kind, NodeKind::Text(_)), ..d };
                return d.map_generated(&carry_look(n, o), before);
            }
        }
        // Its art is plain, so it warps at this depth.
        NodeKind::PlacedDocument(_) => return w.map_generated(&expanded_group_hooks(n, w.hooks), before),
        _ => {}
    }
    map_plain_node(n, w)
}

/// `n` itself through the warp of `w`, whose scope is that of `n`'s own mask and children.
fn map_plain_node(n: &Node, w: &Warper) -> Option<Node> {
    // A warped vector node takes work even if another member later refuses the expansion.
    // Images reserve their mesh pieces separately.
    if PlacementBudget::refused() || (!matches!(&n.kind, NodeKind::Image(_)) && !w.reserve_node()) {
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
        let kept = n.extras().mask.as_ref().filter(|m| !w.scope.moves(m)).map_or(0, |m| m.art.count_with_masks());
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
    // A linked opacity mask, and any mask of a design's copy in a graph, bends with the object it
    // masks; another unlinked one stays where it is.
    if let Some(m) = out.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| w.scope.moves(m)) {
        let hooks = w.hooks.mask_art();
        // A disabled mask, and the mask of an object that paints nothing, keeps its art, which does
        // not show, without generating more of it.
        let hidden = w.hidden || hooks.geometry_only || (m.disabled && hooks.visible_appearance_only);
        let _mask = RepeatersInMask::enter();
        m.art = Arc::new(map_node(&m.art, &Warper { hidden, hooks, scope: w.scope.mask_art(), ..*w })?);
    }
    match &mut out.kind {
        NodeKind::Path { path, live, .. } => {
            *path = map_nonlinear(path, w.piece, w.f);
            *live = None;
        }
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => {
            // Type's glyph outlines: with Distort Appearance too, their strokes paint along the
            // bent outlines at their own weight, as `.ai` files draw them (#6644). Their pieces are
            // baked by `type_appearance`, which keeps strokes as strokes; their geometry effects,
            // gradients and pattern fills follow the options as a path's do. The group's opacity
            // mask, mapped above, bends as other art does.
            let typed = Warper { hooks: Hooks { appearance: w.hooks.type_appearance, ..w.hooks }, ..*w };
            let w = if w.type_outlines && n.extras().type_outlines { &typed } else { w };
            // The contours of a compound clipping path stay paths: baking the compound path applied
            // their effects, and those on their own fills and strokes do not reshape the region.
            let contours = Warper { hooks: Hooks { appearance: None, ..w.hooks }, ..*w };
            let w = if w.hooks.clipping && matches!(n.kind, NodeKind::Compound { .. }) { &contours } else { w };
            let geometry_children = geometry_children(n);
            let clips = n.clips();
            // In a clipping path, a clip group gives only its first member's region.
            let visible_only = w.hooks.visible_appearance_only || w.hooks.geometry_only;
            let region_only = visible_only && w.hooks.clipping && matches!(n.kind, NodeKind::Group { clip: true, .. });
            for (index, c) in children.iter_mut().enumerate() {
                let hidden =
                    w.hidden || (index >= geometry_children && (region_only || w.hooks.skips(c) || (w.hooks.reserve.is_some() && !c.visible)));
                let hooks = w.hooks.member(index == 0 && clips);
                *c = Arc::new(map_node(c, &Warper { hidden, hooks, ..*w })?);
            }
        }
        NodeKind::Mesh(m) => {
            m.map(w.f);
            if let Some(extras) = out.extras_if_any() {
                extras.mesh_grid = None;
            }
        }
        NodeKind::Image(im) if !w.hidden => {
            let im = im.clone();
            let art = warp_image(&out, &im, w);
            return (!PlacementBudget::refused() && reserve(0)).then_some(art);
        }
        _ => {}
    }
    Some(out)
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
/// options say).
fn warp_image(n: &Node, im: &ImageObject, w: &Warper) -> Node {
    let k = w.cells.max(1);
    // An image an inner envelope already cut into pieces is cut again here, so the pieces count
    // against [`MAX_GENERATED`]. Past it, the image is left out.
    if !Generating::charge(mesh_warp_cost(k)) {
        let mut g = n.clone();
        g.kind = NodeKind::Group { children: vec![], clip: false };
        return g;
    }
    warp_image_pieces(n, im, w.f, k, (!w.options.anti_alias, w.options.preserve_shape == PreserveShape::Transparency), None, w.hooks.reserve)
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
/// transparency, opacity mask and appearance. It is a knockout group and each piece is a
/// [`crate::NodeExtras::warp_piece`], so where pieces overlap only the top one draws and a
/// partly transparent image keeps its own alpha there. More cells than [`MAX_GENERATED`] objects
/// allow make an empty group.
pub fn mesh_warp_image(n: &Node, im: &ImageObject, f: &dyn Fn(Point) -> Point, cells: usize, pixelated: bool, masked: bool) -> Node {
    warp_image_pieces(n, im, f, cells, (pixelated, masked), None, None)
}

/// Spend the shared budget before allocating each surviving triangle and stop on refusal.
pub(crate) fn warp_image_pieces(
    n: &Node,
    im: &ImageObject,
    f: &dyn Fn(Point) -> Point,
    cells: usize,
    (pixelated, masked): (bool, bool),
    overlap: Option<f64>,
    reserve: Option<&dyn Fn(usize) -> bool>,
) -> Node {
    let k = cells.max(1);
    let mut g = n.clone();
    g.kind = NodeKind::Group { children: vec![], clip: false };
    g.knockout = crate::Knockout::On;
    if let Some(e) = g.extras_if_any() {
        e.colorize = None;
        e.colorize_overprint = false;
        e.colorize_opaque = false;
        e.colorize_clear_on_screen = false;
        e.image_quad = None;
        e.embedded_profile = false;
    }
    if mesh_warp_cost(k) > MAX_GENERATED {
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
    let mut pieces = if reserve.is_none() { Vec::with_capacity(2 * k * k) } else { Vec::new() };
    'rows: for j in 0..k {
        if reserve.is_some_and(|charge| !charge(0)) {
            break;
        }
        for i in 0..k {
            let s = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
            let d = s.map(|p| f(place(p)));
            for t in [[0, 1, 2], [0, 2, 3]] {
                let (st, dt) = (t.map(|v| s[v]), t.map(|v| d[v]));
                let Some(xf) = affine_between(st, dt) else { continue };
                if !reserve.is_none_or(|charge| charge(if masked { 2 } else { 3 })) {
                    break 'rows;
                }
                let c = Point::new((dt[0].x + dt[1].x + dt[2].x) / 3.0, (dt[0].y + dt[1].y + dt[2].y) / 3.0);
                let tri: Vec<Point> = match overlap {
                    Some(g) => grown_triangle(dt, g),
                    None => {
                        let grow = (dt[0].distance(dt[1]).max(dt[1].distance(dt[2])) * 0.02).min(0.5);
                        dt.iter()
                            .map(|p| {
                                let v = *p - c;
                                let len = v.hypot();
                                if len > 1e-12 { *p + v * (grow / len) } else { *p }
                            })
                            .collect()
                    }
                };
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
                    pieces.push(Arc::new(piece));
                    continue;
                }
                let mut clip = Node::path(n.id, shape, Appearance::default());
                if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                    *clipping = true;
                }
                let mut piece = Node::new(n.id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(image)], clip: true });
                piece.extras_mut().warp_piece = true;
                pieces.push(Arc::new(piece));
            }
        }
    }
    g.kind = NodeKind::Group { children: pieces, clip: false };
    g
}

/// Triangle `t` with each side moved `g` outward: `t` scaled about its incenter. A corner moves
/// at most 8 `g`, so a very thin triangle's sides move less than `g`.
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
    let grow = (g / r).min(8.0 * g / far.max(1e-12));
    t.iter().map(|p| center + (*p - center) * (1.0 + grow)).collect()
}

/// Distort Pattern Fills: path or compound path `n` with each visible pattern fill turned into the
/// tiles it paints in a clip group shaped like `n` (with the fill's opacity and blend mode), its
/// other fills and strokes on copies of it, in paint order, under `n`'s transparency. `None`
/// without a pattern fill whose definition `pattern` finds.
fn pattern_art(n: &Node, tiles: PatternTiles) -> Option<Node> {
    let (path, rule, _) = crate::blend::node_path(n)?;
    let pattern_fill = |i: &AppearanceItem| matches!(i, AppearanceItem::Fill(f) if f.visible && matches!(f.paint, Paint::Pattern { .. }));
    if !n.appearance.items.iter().any(pattern_fill) {
        return None;
    }
    let bounds = path.bounds()?;
    let def = |i: &AppearanceItem| match i {
        AppearanceItem::Fill(f) if f.visible => match &f.paint {
            Paint::Pattern { pattern: name, xf } => tiles(name, *xf, bounds).map(|t| (t, f.opacity, f.blend)),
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
        pieces.push(Arc::new(g));
    }
    if !rest.is_empty() {
        pieces.push(plain(rest, usize::from(pieces.is_empty()))?);
    }
    Some(Node {
        kind: NodeKind::Group { children: pieces, clip: false },
        appearance: Appearance { effects: n.appearance.effects.clone(), ..Default::default() }.into(),
        ..n.clone()
    })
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

/// Turn the mesh pieces into filled paths and carry over their source inks.
pub fn mesh_piece_nodes(m: &GradientMesh, pieces: Vec<MeshPiece>) -> Vec<Node> {
    let mut patch = None;
    let mut sources = None;
    pieces
        .into_iter()
        .map(|q| {
            // Pieces of one patch share attribution, including after envelopes move them.
            if patch != Some(q.patch) {
                let (r, c) = q.patch;
                sources = crate::symbol_overrides::source_inks(|| {
                    [m.idx(r, c), m.idx(r, c + 1), m.idx(r + 1, c), m.idx(r + 1, c + 1)]
                        .into_iter()
                        .map(|i| {
                            let p = &m.points[i];
                            (p.color, p.swatch.clone().filter(|_| p.tint > 0.0))
                        })
                        .collect()
                });
                patch = Some(q.patch);
            }
            let lost = sources
                .as_ref()
                .filter(|s| matches!(q.paint, Paint::Solid { swatch: None, .. }) && s.iter().any(|(_, name)| name.is_some()))
                .cloned();
            let mut ap = Appearance::default();
            let mut fl = FillLayer::new(q.paint);
            fl.source_inks = sources.clone();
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
    let reserve = |nodes| hooks.reserve.is_none_or(|charge| charge(nodes));
    if !reserve(0) {
        return vec![];
    }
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
            crate::blend::blend_expand_with(children, spec, counted, placing).unwrap_or_default()
        }
        NodeKind::Envelope { content, kind, fidelity, options, frame, .. } => expand_envelope(content, kind, *fidelity, *options, **frame, hooks),
        NodeKind::Mesh(m) => {
            const SUBDIVISION: usize = 8;
            if let Some(reserve) = hooks.reserve {
                let mut art = Vec::new();
                let complete = m.try_piece_patches(SUBDIVISION, reserve, |pieces| art.extend(mesh_piece_nodes(m, pieces)));
                return if complete { art } else { vec![] };
            }
            mesh_quad_nodes(m, SUBDIVISION)
        }
        NodeKind::Repeat(r) => {
            let mut art = if hooks.reserve.is_none() && !PlacementBudget::active() {
                r.expand(hooks.symbols)
            } else {
                // Both budgets are charged for every copy before any source art is cloned.
                r.expand_bounded(hooks.symbols, false, |cost| reserve(cost) && PlacementBudget::reserve(cost)).unwrap_or_default()
            };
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
        NodeKind::PlacedDocument(p) => p.art_in_budget(n, hooks.symbols, hooks.reserve, hooks.placed_art).into_iter().collect(),
        NodeKind::Intertwine { children } if PlacementBudget::active() => {
            crate::intertwine::expand_bounded(children, PlacementBudget::reserve, hooks.reserve).unwrap_or_default()
        }
        NodeKind::Intertwine { children } => crate::intertwine::expand_budgeted(children, hooks.reserve),
        NodeKind::Image(_) if n.is_distorted_image() => {
            crate::image_quad::distorted_art_budgeted(n, crate::image_quad::Density::PAGE, hooks.reserve).into_iter().collect()
        }
        _ => vec![n.clone()],
    }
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
    let limit = *left;
    let _budget = PlacementBudget::enter(limit);
    let (art, used) = build();
    let reserved = limit - PlacementBudget::left();
    if PlacementBudget::refused() {
        *left -= reserved;
        return None;
    }
    *left -= reserved.max(used).min(limit);
    (used <= limit).then_some((art, used))
}

/// [`expanded_group`] with [`Hooks`].
pub fn expanded_group_hooks(n: &Node, hooks: Hooks) -> Node {
    expanded_group_from(n, || expand_live_hooks(n, hooks))
}

fn expanded_group_from(n: &Node, expand: impl FnOnce() -> Vec<Node>) -> Node {
    let _generating = Generating::enter();
    let one_group = matches!(&n.kind, NodeKind::Repeat(r) if r.expands_to_one_group());
    if PlacementBudget::active() {
        let mask = n.extras().mask.as_ref().map_or(0, |m| m.art.count_with_masks());
        // A clipped or distorted Repeater's expansion already includes the group that becomes its root.
        if !PlacementBudget::reserve(mask.saturating_add(usize::from(!one_group))) {
            return Node::group(n.id, vec![]);
        }
    }
    expanded_group_with_children(n, expand())
}

/// `n` evaluated into a group of `expanded`, with `n`'s id, name, visibility, lock, transparency
/// and opacity mask, marked as a graph's copy of a design
/// ([`crate::NodeExtras::graph_design_art`]) when `n` is one. Its effects and other extras are left
/// to the caller. A Repeater that expands
/// to one group ([`crate::RepeatSpec`]'s clip or distortion group) becomes that group, which keeps
/// the boundary's distortion effects it carries.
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
    g.knockout = n.knockout;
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
    g
}

/// Recursively replace every live object in `n` by plain geometry (for exporters).
pub fn expand_deep(n: &Node, outline: Outliner) -> Node {
    expand_deep_hooks(n, outline.into())
}

/// [`expand_deep`] with [`Hooks`]. The objects live art makes here count against one
/// [`MAX_GENERATED`] ([`Generating`]): blends of blends kept their inner blends live, and each
/// copy expanded on its own, so step counts capped one by one multiplied. Past it, live art
/// expands to nothing.
pub fn expand_deep_hooks(n: &Node, hooks: Hooks) -> Node {
    expand_deep_drawing(n, hooks, false)
}

/// Evaluate live art while retaining mounted placements for a writer that draws them in local space.
pub fn expand_deep_mounted_hooks(n: &Node, hooks: Hooks) -> Node {
    expand_deep_drawing(n, hooks, true)
}

fn expand_deep_drawing(n: &Node, hooks: Hooks, keep_mounted: bool) -> Node {
    if hooks.skips(n) {
        return n.clone();
    }
    let _charging = RepeaterCharging::enter(n);
    let _generating = Generating::enter();
    if keep_mounted
        && let NodeKind::PlacedDocument(p) = &n.kind
        && hooks.symbols.and_then(|doc| doc.mounted_placement(p)).is_some()
    {
        // The writer charges the artwork when it draws this placement.
        return n.clone();
    }
    let mut out = if is_drawn_live(n) {
        let g = expanded_group_hooks(n, hooks);
        if !Generating::charge(g.count()) {
            return Node::new(n.id, NodeKind::Group { children: vec![], clip: false });
        }
        g
    } else {
        n.clone()
    };
    let geometry_children = geometry_children(&out);
    let clips = out.clips();
    if let Some(ch) = out.children_mut() {
        for (index, c) in ch.iter_mut().enumerate() {
            if hooks.reserve.is_some() && index >= geometry_children && !c.visible {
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
            if subtree_has_drawn_live(c) {
                let hooks = hooks.member(index == 0 && clips);
                *c = Arc::new(expand_deep_drawing(c, hooks, keep_mounted));
            }
        }
    }
    out
}

/// Hidden contours and clipping paths still supply geometry to their containers.
fn geometry_children(n: &Node) -> usize {
    if matches!(n.kind, NodeKind::Compound { .. }) { usize::MAX } else { usize::from(n.clips()) }
}

/// Most objects one evaluation of live art (an expansion, an envelope's mapping and everything
/// inside them) may make.
pub const MAX_GENERATED: usize = 4_000_000;

/// Share one budget across a drawn expansion and the live objects it draws later.
pub fn with_generation_budget<T>(limit: usize, run: impl FnOnce() -> T) -> T {
    let _generating = Generating::with_limit(limit);
    run()
}

/// Charge deferred artwork drawn inside a generation budget.
pub fn charge_generated(n: usize) -> bool {
    Generating::charge(n)
}

std::thread_local! {
    /// What is left of [`MAX_GENERATED`] for the evaluation running on this thread; `None` outside
    /// one.
    static GENERATED_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// How often [`Generating::charge`] has refused objects on this thread.
    static GENERATION_REFUSALS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How often live evaluation on this thread has left art out because it would make more objects
/// than its budget takes. A caller compares the count before and after an evaluation to learn
/// whether the art is complete.
pub fn generation_refusals() -> u64 {
    GENERATION_REFUSALS.get()
}

std::thread_local! {
    static PLACEMENT_BUDGET: std::cell::Cell<Option<PlacementWork>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy)]
struct PlacementWork {
    left: usize,
    refused: bool,
}

struct PlacementBudget(Option<PlacementWork>);

impl PlacementBudget {
    fn enter(limit: usize) -> Self {
        Self(PLACEMENT_BUDGET.replace(Some(PlacementWork { left: limit, refused: false })))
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
        PLACEMENT_BUDGET.set(self.0);
    }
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
}

/// Reserve the nodes a live-expansion hook will generate before it allocates them.
/// The estimate runs only during bounded placement.
pub fn reserve_placement_work(count: impl FnOnce() -> usize) -> bool {
    !PlacementBudget::active() || (!PlacementBudget::refused() && PlacementBudget::reserve(count()))
}

/// The outermost live evaluation on this thread: it starts [`GENERATED_LEFT`] and ends it.
struct Generating(bool);

impl Generating {
    fn enter() -> Self {
        Self::with_limit(MAX_GENERATED)
    }

    fn with_limit(limit: usize) -> Self {
        let outermost = GENERATED_LEFT.get().is_none();
        if outermost {
            GENERATED_LEFT.set(Some(limit.min(MAX_GENERATED)));
        }
        Self(outermost)
    }

    /// Spend `n` objects; `false` (and nothing left) when there aren't that many.
    fn charge(n: usize) -> bool {
        let fits = PlacementBudget::reserve(n)
            && match GENERATED_LEFT.get() {
                None => true,
                Some(left) => {
                    GENERATED_LEFT.set(Some(left.saturating_sub(n)));
                    if n > left {
                        PlacementBudget::refuse();
                    }
                    n <= left
                }
            };
        if !fits {
            GENERATION_REFUSALS.set(GENERATION_REFUSALS.get().wrapping_add(1));
        }
        fits
    }
}

impl Drop for Generating {
    fn drop(&mut self) {
        if self.0 {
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
/// `symbols`, the outsets in the art of the symbols its instances show count too
/// ([`crate::symbols::ArtBox::reach`]), those only their overrides show included
/// ([`crate::SymbolBoxes::shown_art`]), grown by [`crate::SymbolBoxes::scaled_brush_pad`]. In boxes made
/// by [`crate::SymbolBoxes::without_art_strokes`], the outsets in the art do not count, and the pad
/// does. Unpainted Repeater boundary subtrees are excluded.
pub(crate) fn max_outset(nodes: &[Arc<Node>], symbols: Option<&crate::SymbolBoxes>) -> f64 {
    let mut o = 0.0f64;
    for n in nodes {
        n.walk_art(&mut |c| {
            o = o.max(c.appearance.outset());
            if let NodeKind::Text(t) = &c.kind {
                o = o.max(t.char_paint_outset());
                if c.extras().perspective.is_none() {
                    o = o.max(t.type_path_outset());
                }
            }
            if let (Some(s), NodeKind::SymbolInstance { symbol, xf }) = (symbols, &c.kind)
                && let Some(art) = s.art(symbol)
            {
                let reach = if s.art_strokes() {
                    let (stretch, k) = (s.placed_stretch(symbol, *xf), c.art_stroke_scale());
                    let shown = s.shown_art(c, symbol).map_or(0.0, |shown| shown.placed_reach(stretch, k));
                    art.placed_reach(stretch, k).max(shown)
                } else {
                    0.0
                };
                o = o.max(reach + s.scaled_brush_pad(c, symbol));
            }
        });
    }
    o
}

/// The farthest the character fills and strokes in symbol art `art` can paint past their glyphs in
/// any direction ([`crate::TextObject::char_paint_radius`]), those in the art of the symbols its
/// instances show included, stretched as the instances and the cells of Repeaters place them.
pub(crate) fn max_char_reach(art: &Node, symbols: &crate::SymbolBoxes) -> f64 {
    match &art.kind {
        NodeKind::Text(t) => t.char_paint_radius(art.projection().as_ref()),
        NodeKind::SymbolInstance { symbol, xf } => symbols.art(symbol).map_or(0.0, |own| {
            let shown = symbols.shown_art(art, symbol).map_or(0.0, |shown| shown.char_reach);
            own.char_reach.max(shown) * symbols.placed_stretch(symbol, *xf)
        }),
        NodeKind::Repeat(r) => {
            let reach: Vec<f64> = r.repeated().iter().map(|n| max_char_reach(n, symbols)).collect();
            r.reach_of_copies(symbols, &reach)
        }
        _ => art.children().into_iter().flatten().map(|n| max_char_reach(n, symbols)).fold(0.0, f64::max),
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    fn image_envelope() -> Node {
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

    fn mesh_fixture() -> Node {
        let color = |_, col, _| (if col == 2 { Color::WHITE } else { Color::BLACK }, 1.0);
        let mesh = GradientMesh::from_grid(&[0.0, 0.5, 1.0], &[0.0, 1.0], &|u, v| Point::new(10.0 * u, 10.0 * v), &color);
        Node::new(NodeId(1), NodeKind::Mesh(mesh))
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
