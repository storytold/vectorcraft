//! The art of placed documents evaluated in the coordinates of their files, in which the art of
//! their symbols is stored: its strokes, effects, pattern tiles and unlinked opacity masks take the
//! placement's scale with the rest of the art, as when the file's art is drawn under the placement.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Vec2};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::placed_document::FileArt;
use vectorcraft_doc::swatches::{node_paints, override_paints, walk_with_masks};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, NodeKind, Scaling, SymbolBoxes, symbol_overrides};

use crate::OutlineHook;
use crate::reshape::{SymbolNodes, instance_as_art};

/// The largest absolute row sum of the placement's linear part bounds effect reach along both
/// document axes. For axis-aligned scales, reflections and quarter turns, it equals the larger axis scale.
pub fn effect_reach(xf: Affine) -> f64 {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    (a.abs() + c.abs()).max(b.abs() + d.abs())
}

/// The largest singular value of the placement's linear part scales effect distances.
fn effect_scale(xf: Affine) -> f64 {
    vectorcraft_doc::image_quad::max_stretch(xf)
}

/// Places the geometry, strokes, pattern tiles and opacity masks of `n` by `xf` and scales its effect
/// distances by `effect_scale` so the bounds cover the effects along both document axes. The symbol
/// instances in `n` scale the strokes in their symbols' art too ([`Node::scale_art_strokes`]).
pub fn place_from_file(n: &mut Node, xf: Affine, effect_scale: f64) {
    use vectorcraft_doc::pattern::place_art;

    let scaling = Scaling { strokes: true, symbol_art_strokes: true, patterns: true, ..Default::default() };
    if effect_scale == 0.0 || !effect_scale.is_finite() || !(1.0 / effect_scale).is_finite() {
        place_art(n, xf, scaling);
        return;
    }
    let with_effects = Scaling { effects: Some(crate::scale_effect), ..scaling };
    if vectorcraft_doc::node::keeps_gradient_fit(xf) {
        place_art(n, xf, with_effects);
    } else {
        place_art(n, Affine::scale(effect_scale), with_effects);
        place_art(n, xf * Affine::scale(1.0 / effect_scale), scaling);
    }
}

/// The art of a placed document that live evaluation reshapes ([`crate::reshape`],
/// [`crate::evaluate_container`]), placed: its members' own geometry effects applied
/// ([`crate::group::members_as_drawn`]) before its symbol instances become the art they draw,
/// including in opacity masks, all at the file's size. The effects of objects around an instance
/// leave its art as the canvas draws it. `outline` supplies art, `nodes`
/// bounds expansion and `shown` names the enclosing symbols. An instance `outline` leaves alone
/// gives [`instance_as_art`]. The caller expands the remaining live art. `None` for
/// art that placing alone draws right: without symbol instances, and without effects or at the
/// file's size.
pub(crate) fn file_art(doc: &Document, file: &FileArt<'_>, outline: OutlineHook, nodes: &SymbolNodes, shown: &[String]) -> Option<Node> {
    let resized = resized(file);
    if !(holds_instance(&file.read.art) || resized && holds_sized_effect(&file.read.art)) {
        return None;
    }
    let host = file.resources(doc);
    let symbols = host.symbol_boxes();
    let drawn = |n: &Node| outline(n).or_else(|| drawn_instance(&symbols, n));
    // The file's art can itself be an object that evaluation replaces.
    let mut art = Node::group(NodeId(0), vec![Arc::new(file.art())]);
    crate::group::members_as_drawn(Some(&host), &mut art);
    members_as_art(&host, &mut art, &drawn, nodes, shown, 0);
    masks_as_art(&host, &mut art, &drawn, nodes, 0);
    file.show_unsliced(&mut art);
    place_from_file(&mut art, file.xf, effect_scale(file.xf));
    art.children_mut()?.pop().map(Arc::unwrap_or_clone)
}

/// The art of a placed document that live evaluation gives as it is, its effects live. They follow
/// the placement: raster effects as they follow a Transform effect, Transform and Twist effects with
/// the art ([`follow_effects`]), and the distances of the other effects by its mean scale. Symbol
/// instances stay live, except those that placing alone would draw differently
/// ([`symbols_to_place`]): with a document, they become their art where [`LiveInstances`] can
/// replace them. `None` for art that placing alone draws right.
pub(crate) fn live_art(doc: Option<&Document>, file: &FileArt<'_>) -> Option<Node> {
    let resized = resized(file);
    let sized = resized && holds_sized_effect(&file.read.art);
    let placed = doc.filter(|_| file.xf != Affine::IDENTITY).map(|doc| (doc, symbols_to_place(file)));
    let placed = placed.filter(|(_, symbols)| !symbols.is_empty());
    if !sized && placed.is_none() {
        return None;
    }
    let art = file.art();
    let mut art = if let Some((doc, symbols)) = placed {
        let prefix = format!("{}{}/", vectorcraft_doc::placed_document::RESOURCE_PREFIX, file.placed.key);
        let symbols = symbols.into_iter().map(|name| format!("{prefix}{name}")).collect();
        // The file's art can itself be an instance.
        let mut root = Node::group(NodeId(0), vec![Arc::new(art)]);
        let host = file.resources(doc);
        LiveInstances { doc: &host, symbols, nodes: SymbolNodes::default() }.outline_in(&mut root, &mut vec![], 0);
        root.children_mut()?.pop().map(Arc::unwrap_or_clone)?
    } else {
        art
    };
    file.show_unsliced(&mut art);
    let scaling = Scaling { strokes: true, symbol_art_strokes: true, patterns: true, effects: Some(scale_for_placement), ..Default::default() };
    vectorcraft_doc::pattern::place_art(&mut art, file.xf, scaling);
    if resized {
        follow_placement(&mut art, file.xf.with_translation(Vec2::ZERO), Later::NONE);
    }
    Some(art)
}

/// The symbols that the art of `file` shows, in the art of other symbols too, whose art depends on
/// more of a placement than its instances carry: their art or that of symbols within them has
/// pattern paints, unlinked opacity masks, or, when [`resized`], effects that have distances, or
/// they have 9-slice guides and the placement scales them. So do the symbols with an instance that
/// puts a pattern paint of its own on their art.
fn symbols_to_place<'d>(file: &FileArt<'d>) -> HashSet<&'d str> {
    fn shown<'d>(n: &'d Node, out: &mut Vec<&'d str>, found: &mut HashSet<&'d str>) {
        walk_with_masks(n, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                out.push(symbol);
                if override_paints(n).any(|p| matches!(p, Paint::Pattern { .. })) {
                    found.insert(symbol);
                }
            }
        });
    }
    let read = file.read;
    let doc = &read.doc;
    let resized = resized(file);
    let mut left = vec![];
    let mut found = HashSet::new();
    shown(&read.art, &mut left, &mut found);
    if left.is_empty() {
        return HashSet::new();
    }
    let sliced = if file.changes_slices() { doc.symbols_with_slices() } else { HashSet::new() };
    let symbols: HashMap<&str, &Node> = doc.symbols.iter().map(|s| (s.name.as_str(), &*s.art)).collect();
    let mut shows: HashMap<&str, Vec<&str>> = HashMap::new();
    while let Some(name) = left.pop() {
        let Some(art) = symbols.get(name).filter(|_| !shows.contains_key(name)) else { continue };
        let mut depends = sliced.contains(name) || resized && holds_sized_effect(art);
        walk_with_masks(art, &mut |n| {
            depends |= n.extras().mask.as_ref().is_some_and(|m| !m.linked && !m.disabled)
                || node_paints(n).chain(override_paints(n)).any(|p| matches!(p, Paint::Pattern { .. }));
        });
        if depends {
            found.insert(name);
        }
        let mut inside = vec![];
        shown(art, &mut inside, &mut found);
        left.extend(&inside);
        shows.insert(name, inside);
    }
    // A symbol that shows one of them depends on the placement too.
    loop {
        let before = found.len();
        for (name, inside) in &shows {
            if inside.iter().any(|s| found.contains(s)) {
                found.insert(*name);
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Gives the instances of `symbols` as the art of `doc`'s symbols, up to `nodes`.
struct LiveInstances<'a> {
    doc: &'a Document,
    symbols: HashSet<String>,
    nodes: SymbolNodes,
}

impl LiveInstances<'_> {
    /// Replaces the instances in `n`, its opacity masks included, by their art with their look and
    /// live effects. Live objects keep the instances in them, clip groups those that clip, and an
    /// instance in perspective or with paint or effects on fills and strokes of its own stays too.
    /// The art keeps the instance's attributes and its shape mode in a compound shape. `shown`
    /// names the enclosing symbols.
    fn outline_in(&self, n: &mut Node, shown: &mut Vec<String>, depth: usize) {
        if depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH || !holds_instance(n) {
            return;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && self.symbols.contains(symbol)
            && shown.len() < vectorcraft_doc::depth::MAX_DEPTH
            && !shown.contains(symbol)
            && self.nodes.left() > 0
            && n.projection().is_none()
            && !n.appearance.items.iter().any(|i| !i.effects().is_empty() || !i.is_fill() && crate::paints(i))
            && let Some(mut art) = crate::live::outline_object(Some(self.doc), n).filter(|art| self.nodes.charge_with_masks(art))
        {
            shown.push(symbol.clone());
            self.outline_in(&mut art, shown, depth + 1);
            shown.pop();
            art = crate::reshape::dressed(art, n);
            art.extras_mut().instance_art = true;
            art.appearance.effects = n.appearance.effects.clone();
            art.extras_mut().shape_mode = n.extras().shape_mode;
            art.extras_mut().attrs = n.extras_mut().attrs.take();
            *n = art;
        } else if !vectorcraft_doc::live::is_live(n) {
            let clip = usize::from(n.clips());
            for c in n.children_mut().into_iter().flatten().skip(clip) {
                if holds_instance(c) {
                    self.outline_in(Arc::make_mut(c), shown, depth + 1);
                }
            }
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| holds_instance(&m.art)) {
            self.outline_in(Arc::make_mut(&mut mask.art), shown, depth + 1);
        }
    }
}

/// Scales the distances of the effects that [`follow_placement`] leaves alone.
fn scale_for_placement(e: &mut Effect, s: f64) {
    if e.id != TRANSFORM {
        crate::reshape::scale_unfollowed(e, s);
    }
}

const TRANSFORM: &str = "distort.transform";

/// How close, relative to their largest coefficient, two linear maps are taken as the same.
const SAME: f64 = 1e-9;

/// What the Transform effects that apply after an effect do to it: the linear part of their maps in
/// the file, and once they follow the placement.
#[derive(Clone, Copy)]
pub(crate) struct Later {
    file: Affine,
    placed: Affine,
}

impl Later {
    pub(crate) const NONE: Self = Self { file: Affine::IDENTITY, placed: Affine::IDENTITY };

    /// These effects after those of `inner`.
    fn after(self, inner: Self) -> Self {
        Self { file: self.file * inner.file, placed: self.placed * inner.placed }
    }

    /// The linear map an effect before them takes to draw, once they have transformed it, as `a`
    /// places what it drew in the file. `a` itself where they follow the placement exactly.
    fn placement(self, a: Affine) -> Affine {
        let det = self.placed.determinant();
        if !(det.is_finite() && det.abs() > 1e-12) {
            return a;
        }
        let c = self.placed.inverse() * a * self.file;
        if same_linear(c, a) { a } else { c }
    }
}

/// Makes the raster, Transform and Twist effects of `effects` follow `a`, the linear part of the
/// placement. `outer` is what the Transform effects of the objects around them do to them.
pub(crate) fn follow_effects(effects: &mut [Effect], a: Affine, outer: Later) {
    // `None` once a Transform effect with copies or random moves holds the effects before it back.
    let mut after = Some(Later::NONE);
    for e in effects.iter_mut().rev() {
        let later = outer.after(after.unwrap_or(Later::NONE));
        let c = later.placement(a);
        if e.id == TRANSFORM {
            let file = crate::raster::transform_step(e);
            follow_transform_effect(e, a, c);
            let step = file.zip(crate::raster::transform_step(e)).map(|(file, placed)| Later { file, placed });
            after = after.zip(step).map(|(after, step)| after.after(step));
        } else if e.id == "distort.twist" {
            if a.determinant() < 0.0 {
                let angle = crate::util::num(&crate::merged_params(&e.id, &e.params), "angle", 10.0);
                set_params(e, [("angle", 0.0 - angle)]);
            }
        } else if c.is_finite() {
            crate::raster::follow_transform(e, c, later.placed);
        }
    }
}

/// Sets the finite numbers of `values` in the parameters of `e`.
fn set_params<const N: usize>(e: &mut Effect, values: [(&str, f64); N]) {
    if !e.params.is_object() {
        e.params = serde_json::json!({});
    }
    for (key, value) in values.into_iter().filter(|(_, v)| v.is_finite()) {
        e.params[key] = serde_json::json!(value);
    }
}

/// Makes Transform effect `e` follow `a`, the linear part of the placement: it scales, turns and
/// reflects the placed art as it did the art of the file ([`Turn::placed`]), about the point that
/// its reference point is placed at, and its move takes `moves`. A random move that turns, and one
/// longer than the effect takes once placed, keep the file's values and take `moves` as their
/// [`crate::distort::MOVE_MAP`]. A move that the file's own map takes past the largest reach
/// follows as the file draws it, except a random one, whose limit then applies once placed.
fn follow_transform_effect(e: &mut Effect, a: Affine, moves: Affine) {
    let p = crate::merged_params(&e.id, &e.params);
    let num = |key, default| crate::util::num(&p, key, default);
    let flag = |key| crate::util::flag(&p, key, false);
    let random = flag("random");
    let mut offset = crate::distort::move_values(&p);
    let mut map = moves;
    // Art placed in a file that is itself placed can have a map already.
    if let Some(inner) = crate::distort::move_map(&p) {
        let drawn = crate::distort::mapped_move(inner, offset);
        if random || drawn.to_point() == inner * offset.to_point() {
            map = moves * inner;
        } else {
            // The file draws the move at the largest reach: the placement takes that move.
            let long = crate::distort::MAX_REACH / crate::distort::MAX_MOVE;
            offset = drawn / long;
            map = moves * Affine::scale(long);
        }
    }
    let to = map * offset.to_point();
    let fits = to.x.abs().max(to.y.abs()) <= crate::distort::MAX_MOVE;
    let [xx, xy, yx, yy, _, _] = map.as_coeffs();
    if fits && (!random || xy == 0.0 && yx == 0.0) {
        set_params(e, [("moveH", to.x), ("moveV", to.y)]);
        if let Some(p) = e.params.as_object_mut() {
            p.remove(crate::distort::MOVE_MAP);
        }
    } else if map.is_finite() {
        // Random takes its shares of the file's values, and the limit on moves is on those too.
        set_params(e, [("moveH", offset.x), ("moveV", offset.y)]);
        e.params[crate::distort::MOVE_MAP] = serde_json::json!([xx, xy, yx, yy]);
    }
    if random && swaps_axes(a) {
        let swapped = !flag(crate::distort::SCALE_SHARES_SWAPPED);
        set_params(e, []);
        e.params[crate::distort::SCALE_SHARES_SWAPPED] = serde_json::json!(swapped);
    }
    let limit = crate::distort::MAX_SCALE;
    let turn = Turn {
        rotate: num("rotate", 0.0),
        scale: [num("scaleH", 100.0).clamp(-limit, limit), num("scaleV", 100.0).clamp(-limit, limit)],
        reflect: [flag("reflectX"), flag("reflectY")],
    };
    let placed = turn.placed(a, random);
    if placed != turn {
        set_params(e, [("rotate", placed.rotate), ("scaleH", placed.scale[0]), ("scaleV", placed.scale[1])]);
        e.params["reflectX"] = serde_json::json!(placed.reflect[0]);
        e.params["reflectY"] = serde_json::json!(placed.reflect[1]);
    }
    // The bounds of the art keep their corners under reflections and quarter turns only.
    if keeps_axes(a) || swaps_axes(a) {
        let at = num("reference", 4.0).clamp(0.0, 8.0) as usize;
        let to = a * Point::new((at % 3) as f64 - 1.0, (at / 3) as f64 - 1.0);
        let near = SAME * largest(a);
        let step = |v: f64| if v.abs() <= near { 1 } else { usize::from(v > 0.0) * 2 };
        let placed = step(to.y) * 3 + step(to.x);
        if placed != at {
            e.params["reference"] = serde_json::json!(placed);
        }
    }
}

/// The turn of a Transform effect in degrees counterclockwise, after its scales in percent and its
/// reflections, each across and down.
#[derive(Clone, Copy, PartialEq)]
struct Turn {
    rotate: f64,
    scale: [f64; 2],
    reflect: [bool; 2],
}

impl Turn {
    fn linear(self) -> Affine {
        let [x, y] = self.signed();
        Affine::rotate(-self.rotate.to_radians()) * Affine::scale_non_uniform(x, y)
    }

    /// The scale factors, negative where the art flips.
    fn signed(self) -> [f64; 2] {
        let factor = |i: usize| self.scale[i] / 100.0 * if self.reflect[i] { -1.0 } else { 1.0 };
        [factor(0), factor(1)]
    }

    /// The turn that does to art placed by `a` what this one does to the art of the file. A placement
    /// that stretches one axis more than the other, or is turned by other than quarter turns, can
    /// need a skew, which a Transform effect does not have: the turn then follows only the
    /// reflection and quarter turn of `a`. So does that of an effect with `random` on, which
    /// applies a share of each value.
    fn placed(self, a: Affine, random: bool) -> Self {
        let mut t = self;
        if a.determinant() < 0.0 {
            t.rotate = 0.0 - t.rotate;
        }
        if swaps_axes(a) {
            t.scale.swap(0, 1);
            t.reflect.swap(0, 1);
        }
        let want = a * self.linear() * a.inverse();
        if random || !want.is_finite() || same_linear(want, t.linear()) {
            return t;
        }
        let [ux, uy, vx, vy, _, _] = want.as_coeffs();
        let (u, v) = (Vec2::new(ux, uy), Vec2::new(vx, vy));
        if u.dot(v).abs() > SAME * (u.hypot2() + v.hypot2()) {
            return t;
        }
        // The longer axis gives the turn: the other may have no length.
        let [x, y] = t.signed();
        let axis = if u.hypot2() >= v.hypot2() { u * x.signum() } else { Vec2::new(v.y, -v.x) * y.signum() };
        let exact = Self {
            rotate: -axis.y.atan2(axis.x).to_degrees(),
            scale: [(u.hypot() * 100.0).copysign(t.scale[0]), (v.hypot() * 100.0).copysign(t.scale[1])],
            reflect: t.reflect,
        };
        let fits = exact.scale.iter().all(|s| s.abs() <= crate::distort::MAX_SCALE);
        if fits && same_linear(want, exact.linear()) { exact } else { t }
    }
}

/// The largest absolute coefficient of the linear part of `a`.
fn largest(a: Affine) -> f64 {
    a.as_coeffs().iter().take(4).fold(0.0, |most: f64, v| most.max(v.abs()))
}

/// Whether the linear parts of `a` and `b` differ by rounding only.
fn same_linear(a: Affine, b: Affine) -> bool {
    let near = SAME * largest(a).max(largest(b));
    a.as_coeffs().iter().zip(b.as_coeffs()).take(4).all(|(x, y)| (x - y).abs() <= near)
}

/// Whether `a` keeps horizontal lines horizontal and vertical lines vertical.
fn keeps_axes(a: Affine) -> bool {
    let [_, b, c, _, _, _] = a.as_coeffs();
    b.abs().max(c.abs()) <= SAME * largest(a)
}

/// Whether `a` makes horizontal lines vertical and vertical lines horizontal.
fn swaps_axes(a: Affine) -> bool {
    let [a0, _, _, d, _, _] = a.as_coeffs();
    a0.abs().max(d.abs()) <= SAME * largest(a)
}

/// Makes the raster, Transform and Twist effects in `n`, its opacity masks included, follow `a`, the
/// linear part of the placement ([`follow_effects`]). `up` is what the Transform effects of the
/// objects around `n` do to its effects.
fn follow_placement(n: &mut Node, a: Affine, up: Later) {
    if !holds_sized_effect(n) {
        return;
    }
    // The appearance is shared until it changes.
    let has_effects = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty());
    let below = if has_effects { follow_look(&mut n.appearance, a, up) } else { up };
    // The type path of type is drawn with its own effects before those of the type.
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(path) = t.type_path_paint.as_deref_mut()
    {
        follow_look(path, a, below);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        follow_placement(Arc::make_mut(&mut mask.art), a, Later::NONE);
    }
    for c in n.children_mut().into_iter().flatten() {
        follow_placement(Arc::make_mut(c), a, below);
    }
}

/// Makes the effects of `look` and of its fills and strokes follow `a` ([`follow_effects`]), and
/// gives what its Transform effects and `up` do to the effects of what is inside the object.
fn follow_look(look: &mut Appearance, a: Affine, up: Later) -> Later {
    let step = |fx: &[Effect]| crate::raster::contents_step(fx).unwrap_or(Affine::IDENTITY);
    let file = step(&look.effects);
    follow_effects(&mut look.effects, a, up);
    let below = up.after(Later { file, placed: step(&look.effects) });
    for item in &mut look.items {
        follow_effects(item.effects_mut(), a, below);
    }
    below
}

/// Whether the placement does more than move the file's art.
fn resized(file: &FileArt<'_>) -> bool {
    file.xf.with_translation(Vec2::ZERO) != Affine::IDENTITY
}

/// Applies the geometry effects of the objects in the opacity masks of `n` before replacing their
/// symbol instances by the art they draw, in the coordinates of the symbols' stored art, so that
/// placing `n` places what the masks show. Takes the objects of symbol and live art it adds,
/// opacity masks included, from `left`, up to the symbol art limit. Replacements stop when the
/// budget runs out or refuses art.
pub fn draw_mask_art(doc: &Document, n: &mut Node, left: &mut u64) {
    if *left == 0 || !masks_change(n) {
        return;
    }
    let symbols = doc.symbol_boxes();
    let nodes = SymbolNodes::with_left(*left);
    let available = nodes.left();
    let drawn = |n: &Node| drawn_instance(&symbols, n);
    masks_as_art(doc, n, &drawn, &nodes, 0);
    *left -= available - nodes.left();
}

/// [`draw_mask_art`] with the instances' art from `outline`, `depth` masks deep.
fn masks_as_art(doc: &Document, n: &mut Node, outline: OutlineHook, nodes: &SymbolNodes, depth: usize) {
    // A symbol whose art is masked by an instance of itself gives masks in masks without end.
    if depth >= vectorcraft_doc::depth::MAX_DEPTH || !masks_change(n) {
        return;
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| !m.disabled) {
        let mut art = Node::group(NodeId(0), vec![mask.art.clone()]);
        crate::group::members_as_drawn(Some(doc), &mut art);
        members_as_art(doc, &mut art, outline, nodes, &[], 0);
        masks_as_art(doc, &mut art, outline, nodes, depth + 1);
        if let Some(art) = art.children_mut().and_then(Vec::pop) {
            mask.art = art;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        if masks_change(c) {
            masks_as_art(doc, Arc::make_mut(c), outline, nodes, depth);
        }
    }
}

/// Replaces the visible symbol instances in `n` by the art they draw, and the visible live objects
/// that hold instances or geometry effects by their evaluated art. Applies the geometry effects of the
/// members of each replacement before recursively replacing its instances, so effects around
/// an instance leave its art as the canvas draws it. `nodes` limits replacements, and `shown` names
/// the enclosing symbols.
fn members_as_art(doc: &Document, n: &mut Node, outline: OutlineHook, nodes: &SymbolNodes, shown: &[String], depth: usize) {
    if nodes.left() == 0 || !n.visible || depth >= vectorcraft_doc::depth::MAX_DEPTH {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        if shown.len() >= vectorcraft_doc::depth::MAX_DEPTH || shown.contains(symbol) {
            return;
        }
        if let Some(mut art) = outline(n).filter(|art| nodes.charge_with_masks(art)) {
            let mut inside = shown.to_vec();
            inside.push(symbol.clone());
            crate::group::members_as_drawn(Some(doc), &mut art);
            members_as_art(doc, &mut art, outline, nodes, &inside, depth + 1);
            art.name = n.name.clone();
            (art.visible, art.opacity, art.blend, art.isolate) = (n.visible, n.opacity, n.blend, n.isolate);
            *n = art;
        }
    } else if vectorcraft_doc::live::is_live(n) {
        if !(holds_instance(n) || holds_geometry(n)) {
            return;
        }
        let mut art = if let Some(art) = crate::reshape::reshape(Some(doc), n, None) {
            art
        } else {
            let mut expanded = crate::live::expanded_live_group(Some(doc), n);
            // A distorted Repeater's boundary effects run before its own effects.
            expanded.appearance.effects.extend(n.appearance.effects.iter().cloned());
            expanded
        };
        // Live evaluation draws instances without the `shown` guard, so charge its art too.
        if art.children().is_some_and(Vec::is_empty) || !nodes.charge_with_masks(&art) {
            return;
        }
        crate::group::members_as_drawn(Some(doc), &mut art);
        members_as_art(doc, &mut art, outline, nodes, shown, depth + 1);
        *n = art;
    } else if let Some(children) = n.children_mut() {
        for c in children.iter_mut().filter(|c| c.visible) {
            members_as_art(doc, Arc::make_mut(c), outline, nodes, shown, depth + 1);
        }
    }
}

/// The art symbol instance `n` draws, with its transparency, opacity mask and raster effects;
/// `None` for other objects and for an instance of a symbol the document doesn't hold.
fn drawn_instance(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let art = symbol_overrides::instance_art(&symbols.symbol(symbol)?.art, n);
    instance_as_art(Some(symbols.document()), n, Some(&art))
}

/// Whether `n` shows a symbol instance, in its opacity masks included.
fn holds_instance(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| found |= matches!(n.kind, NodeKind::SymbolInstance { .. }));
    found
}

/// Whether an enabled opacity mask on a visible object in `n` shows a symbol instance or a geometry
/// effect, which [`draw_mask_art`] replaces by what they draw.
fn masks_change(n: &Node) -> bool {
    n.visible
        && (n.extras().mask.as_ref().is_some_and(|m| !m.disabled && mask_art_changes(&m.art))
            || n.children().into_iter().flatten().any(|c| masks_change(c)))
}

fn mask_art_changes(n: &Node) -> bool {
    n.visible
        && (matches!(n.kind, NodeKind::SymbolInstance { .. })
            || crate::has_geometry(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| crate::has_geometry(i.effects()))
            || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && mask_art_changes(&m.art))
            || n.children().into_iter().flatten().any(|c| mask_art_changes(c)))
}

/// Whether `n` holds a visible geometry effect, on an object or on a fill or stroke, in its opacity
/// masks included.
fn holds_geometry(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| {
        found |= crate::has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| crate::has_geometry(i.effects()));
    });
    found
}

/// Whether `n` holds a visible effect whose distances take the scale of a placement: any but
/// Pathfinder operations and color adjustments.
fn holds_sized_effect(n: &Node) -> bool {
    let sized = |fx: &[Effect]| fx.iter().any(|e| e.visible && !crate::is_pathfinder(&e.id) && !crate::is_adjustment(&e.id));
    let mut found = false;
    let appearance_sized = |ap: &Appearance| sized(&ap.effects) || ap.items.iter().any(|i| sized(i.effects()));
    walk_with_masks(n, &mut |n| {
        found |=
            appearance_sized(&n.appearance) || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(appearance_sized));
    });
    found
}
