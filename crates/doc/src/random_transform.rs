//! Random in the Transform effect: the share of each value that an object takes, drawn from its id,
//! and the effect with those shares taken, for a copy of the object that has another id.

use std::cell::Cell;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::stored_art::ComparedCopyIds;
use crate::{Appearance, ChangedMasks, Effect, GraphSpec, Node, NodeId, NodeKind, RepeatKind, Shared};

/// The Transform effect's id.
const TRANSFORM: &str = "distort.transform";

/// Largest scale (%) and move (pt) the Transform effect takes.
pub const MAX_SCALE: f64 = 100_000.0;
pub const MAX_MOVE: f64 = 1.0e7;

/// The parameter of a Transform effect in placed art whose horizontal and vertical scales have
/// changed places: with Random on, their shares do too.
pub const SCALE_SHARES_SWAPPED: &str = "scaleSharesSwapped";

/// The parameter of a Transform effect whose values are the ones that Random took in a placed file
/// ([`settle_before_new_ids`]). Placements take its move as that of one with Random on, so that the art
/// looks as it did, until the effect is edited.
pub const RANDOM_SETTLED: &str = "randomSettled";

/// The Transform effect's parameter for the effects listed before it that its reference point
/// depends on: raster effects and the Transform effects between them, as `{id, params, visible}`.
/// The Transform effects among them take the shares of the object too.
pub const RASTER_BEFORE: &str = "_rasterEffects";

/// The number that an effect reads `v` as: a number, the number that text such as `"10 pt"` starts with, or
/// 1 or 0 for `true` or `false`. `None` for any other value, or a number that is not finite.
pub fn read_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let t: String = s.trim().chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')).collect();
            t.parse().ok()
        }
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
    .filter(|v| v.is_finite())
}

/// Parameter `key` of the effect params `p` as a number ([`read_number`]). `None` without a readable one,
/// for which the effect draws with its own default.
pub fn number(p: &Value, key: &str) -> Option<f64> {
    p.get(key).and_then(read_number)
}

/// [`number`], or `default` without a readable one.
pub fn num(p: &Value, key: &str, default: f64) -> f64 {
    number(p, key).unwrap_or(default)
}

/// The switch that an effect reads `v` as: `true` or `false`, or a number, which is on unless it is 0. `None`
/// for any other value.
pub fn read_switch(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_f64().is_some_and(|v| v != 0.0)),
        _ => None,
    }
}

/// Parameter `key` of the effect params `p` as a switch ([`read_switch`]), or `default` without a readable one.
pub fn flag(p: &Value, key: &str, default: bool) -> bool {
    p.get(key).and_then(read_switch).unwrap_or(default)
}

/// How many copies the Transform effect with params `p` makes, at most 1,000. It makes none with its
/// Transform Objects option off.
pub fn copies(p: &Value) -> usize {
    if flag(p, "objects", true) { num(p, "copies", 0.0).clamp(0.0, 1000.0) as usize } else { 0 }
}

/// Deterministic hash noise in [-1, 1] for (seed, a, b, c).
pub fn noise(seed: u64, a: u64, b: u64, c: u64) -> f64 {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ a.wrapping_mul(0xBF58_476D_1CE4_E5B9) ^ b.wrapping_mul(0x94D0_49BB_1331_11EB) ^ c;
    // splitmix64 finaliser
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

/// The share (0..1) that the object of id `seed` takes of value `k` of a Transform effect with Random
/// on: 0 the horizontal and 1 the vertical scale, 2 the horizontal and 3 the vertical move, 4 the
/// angle.
pub fn share(seed: u64, k: u64) -> f64 {
    (noise(seed, k, 0, 0) + 1.0) / 2.0
}

/// Which effects settle, and what they are then.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// The visible effects. They are Transform effects like any other then.
    Shown,
    /// All effects of art that a placement still follows, hidden ones included. They are marked with
    /// [`RANDOM_SETTLED`].
    Placed,
}

/// Whether `e` is a Transform effect in `scope` that takes random shares: with Random on, or storing
/// such an effect ([`RASTER_BEFORE`]).
fn is_random(e: &Effect, scope: Scope) -> bool {
    let stored = |e: &Value| is_stored_transform(e, scope) && e.get("params").is_some_and(|p| flag(p, "random", false));
    (e.visible || scope == Scope::Placed)
        && e.id == TRANSFORM
        && (flag(&e.params, "random", false) || e.params.get(RASTER_BEFORE).and_then(Value::as_array).is_some_and(|list| list.iter().any(stored)))
}

/// Whether `e`, a stored effect, is a Transform effect in `scope`.
fn is_stored_transform(e: &Value, scope: Scope) -> bool {
    e.get("id").and_then(Value::as_str) == Some(TRANSFORM) && (scope == Scope::Placed || e.get("visible") != Some(&Value::Bool(false)))
}

/// Replace the values of a Transform effect with params `p` by the shares of them that the object of
/// id `seed` takes, and turn Random off.
fn settle_params(p: &mut Value, seed: u64, scope: Scope) {
    if !flag(p, "random", false) {
        return;
    }
    let (h, v) = if flag(p, SCALE_SHARES_SWAPPED, false) { (1, 0) } else { (0, 1) };
    let scale = |key: &str, k: u64| 100.0 + (num(p, key, 100.0).clamp(-MAX_SCALE, MAX_SCALE) - 100.0) * share(seed, k);
    let moved = |key: &str, k: u64| num(p, key, 0.0).clamp(-MAX_MOVE, MAX_MOVE) * share(seed, k);
    let values = [
        ("scaleH", scale("scaleH", h)),
        ("scaleV", scale("scaleV", v)),
        ("moveH", moved("moveH", 2)),
        ("moveV", moved("moveV", 3)),
        ("rotate", num(p, "rotate", 0.0) * share(seed, 4)),
    ];
    if let Some(p) = p.as_object_mut() {
        for (key, value) in values {
            p.insert(key.into(), json!(value));
        }
        p.insert("random".into(), json!(false));
        p.remove(SCALE_SHARES_SWAPPED);
        if scope == Scope::Placed {
            p.insert(RANDOM_SETTLED.into(), json!(true));
        }
    }
}

/// [`settle_params`] for the random Transform effects of `effects` ([`is_random`]) and those they
/// store.
fn settle(effects: &mut [Effect], seed: u64, scope: Scope) {
    for e in effects.iter_mut().filter(|e| is_random(e, scope)) {
        settle_params(&mut e.params, seed, scope);
        let stored = e.params.get_mut(RASTER_BEFORE).and_then(Value::as_array_mut);
        for stored in stored.into_iter().flatten().filter(|e| is_stored_transform(e, scope)) {
            if let Some(p) = stored.get_mut("params") {
                settle_params(p, seed, scope);
            }
        }
    }
}

fn is_random_look(look: &Appearance, scope: Scope) -> bool {
    has_random_effect(&look.effects, scope) || look.items.iter().any(|i| has_random_effect(i.effects(), scope))
}

fn has_random_effect(effects: &[Effect], scope: Scope) -> bool {
    effects.iter().any(|e| is_random(e, scope))
}

fn settle_look(look: &mut Appearance, seed: u64, scope: Scope) {
    settle(&mut look.effects, seed, scope);
    for item in &mut look.items {
        settle(item.effects_mut(), seed, scope);
    }
}

/// Give the visible Transform effects of `look`, the appearance of the object of id `seed`, with Random
/// on the values that this object takes, with Random off, so that `look` draws the same on an object
/// with another id.
pub fn settle_appearance(look: &mut Shared<Appearance>, seed: u64) {
    if is_random_look(look, Scope::Shown) {
        settle_look(look, seed, Scope::Shown);
    }
}

/// Whether a visible Transform effect of `n` itself takes random shares by the id of `n`
/// ([`settle_own`]).
pub fn takes_own_shares(n: &Node) -> bool {
    is_random_here(n, Scope::Shown)
}

/// Whether a Transform effect of `n` itself in `scope` takes random shares by the id of `n`: one of the
/// object, of a fill or stroke, of a type path, or of a Repeater's boundary. Those of a fill or stroke
/// of a symbol instance take the ids of the objects in the symbol's art.
fn is_random_here(n: &Node, scope: Scope) -> bool {
    match &n.kind {
        NodeKind::SymbolInstance { .. } => return has_random_effect(&n.appearance.effects, scope),
        NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(|look| is_random_look(look, scope)) => return true,
        NodeKind::Repeat(r) => {
            if let RepeatKind::Repeater(grid) = &r.kind
                && grid.boundary_distortion.as_deref().is_some_and(|d| has_random_effect(&d.effects, scope))
            {
                return true;
            }
        }
        _ => {}
    }
    is_random_look(&n.appearance, scope)
}

/// Whether `n` or an object in it, opacity masks left out, has a visible Transform effect that takes
/// random shares ([`settle_own`]).
fn holds_random(n: &Node) -> bool {
    is_random_here(n, Scope::Shown) || n.children().into_iter().flatten().any(|c| holds_random(c))
}

/// Give the visible Transform effects of `n` itself with Random on the values that the object takes by
/// its id, with Random off, so that `n` draws the same under another id. The effects of a fill or stroke
/// of a symbol instance stay: they take the ids of the objects in the symbol's art.
pub fn settle_own(n: &mut Node) {
    settle_here(n, Scope::Shown);
}

/// [`settle_own`] for the effects in `scope`.
fn settle_here(n: &mut Node, scope: Scope) {
    if !is_random_here(n, scope) {
        return;
    }
    let seed = n.id.0;
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        settle(&mut n.appearance.effects, seed, scope);
        return;
    }
    if is_random_look(&n.appearance, scope) {
        settle_look(&mut n.appearance, seed, scope);
    }
    match &mut n.kind {
        NodeKind::Text(t) => {
            if let Some(path) = t.type_path_paint.as_deref_mut() {
                settle_look(path, seed, scope);
            }
        }
        NodeKind::Repeat(r) => {
            if let RepeatKind::Repeater(grid) = &mut r.kind
                && let Some(distortion) = grid.boundary_distortion.as_deref_mut()
            {
                settle(&mut distortion.effects, seed, scope);
            }
        }
        _ => {}
    }
}

/// `n` after [`settle_own`], when that changes it.
pub(crate) fn settled(n: &Node) -> Option<Node> {
    is_random_here(n, Scope::Shown).then(|| {
        let mut n = n.clone();
        settle_own(&mut n);
        n
    })
}

/// The room for the objects of the blends that become groups ([`settle_deep`]).
#[derive(Clone, Copy)]
pub(crate) struct BlendRoom<'a> {
    /// Takes the objects a blend is about to make, its keys first and then its steps, or refuses them.
    pub(crate) charge: &'a dyn Fn(usize) -> bool,
    /// Takes back what `charge` took for a blend that then stays a blend.
    pub(crate) give_back: &'a dyn Fn(usize),
    /// Whether the blends in hidden objects become groups too.
    pub(crate) hidden: bool,
}

/// All blends stay blends.
const NO_ROOM: BlendRoom<'static> = BlendRoom { charge: &|_| false, give_back: &|_| {}, hidden: false };

impl BlendRoom<'_> {
    /// Blend `n` as the group of its keys and steps. `None` when they do not fit, with nothing taken.
    fn group(&self, n: &Node) -> Option<Node> {
        let taken = Cell::new(0usize);
        let charge = |count: usize| {
            let fits = (self.charge)(count);
            if fits {
                taken.set(taken.get().saturating_add(count));
            }
            fits
        };
        let group = crate::live::blend_as_group(n, &charge);
        if group.is_none() {
            (self.give_back)(taken.get());
        }
        group
    }
}

/// [`settle_own`] for `n` and every object in it, before their ids are taken away. The steps of a
/// blend copy the effects of its keys under id 0, so a blend whose keys take random shares becomes the
/// group of its keys and steps first, each with its own shares; `room` takes the objects that adds,
/// and the keys of a blend it refuses are left as they are. So are, without [`BlendRoom::hidden`],
/// those of a blend in a hidden object, which draws nothing unless it gives a contour or a clipping
/// path its shape, and always the sources of a repeat, whose copies are drawn with id 0.
pub(crate) fn settle_deep(n: &mut Node, room: BlendRoom) {
    settle_in(n, room, None, Scope::Shown);
}

struct Placement<'a> {
    keep_blend: &'a dyn Fn(&Node) -> bool,
    refused: Cell<bool>,
}

fn settle_in(n: &mut Node, room: BlendRoom, placement: Option<&Placement<'_>>, scope: Scope) {
    settle_here(n, scope);
    if matches!(n.kind, NodeKind::Repeat(_)) {
        return;
    }
    if matches!(n.kind, NodeKind::Blend { .. }) {
        if !n.children().into_iter().flatten().any(|key| holds_random(key)) {
            return;
        }
        let group = if placement.is_some_and(|p| (p.keep_blend)(n)) { None } else { room.group(n) };
        let Some(group) = group else {
            if let Some(p) = placement {
                p.refused.set(true);
            }
            return;
        };
        *n = group;
    }
    let compound = matches!(n.kind, NodeKind::Compound { .. });
    let clip = n.clipping_path_index();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        let shapes = room.hidden || c.visible || compound || Some(i) == clip;
        settle_in(Arc::make_mut(c), if shapes { room } else { NO_ROOM }, placement.filter(|_| shapes), scope);
    }
}

/// Give the random Transform effects of the objects in `art`, the art of a placed file whose objects are
/// about to get other ids, the values that the objects take now ([`settle_deep`]), in opacity masks too.
/// Hidden effects get them as well, except on the keys of a blend that stays a blend. The effects are
/// marked with [`RANDOM_SETTLED`], since the art has yet to follow its placement. The blends that become
/// groups for this spend from `remaining`. Returns whether a blend's random keys stayed live because
/// its group could not be made or `keep_blend` kept it live.
pub fn settle_before_new_ids(art: &mut [Arc<Node>], remaining: &mut usize, keep_blend: &dyn Fn(&Node) -> bool) -> bool {
    let left = Cell::new(*remaining);
    let charge = |count: usize| {
        let rest = left.get().checked_sub(count);
        left.set(rest.unwrap_or(left.get()));
        rest.is_some()
    };
    let give_back = |count: usize| left.set(left.get().saturating_add(count));
    let placement = Placement { keep_blend, refused: Cell::new(false) };
    for n in art.iter_mut().filter(|n| contains_random(n, Scope::Placed)) {
        settle_with_masks(Arc::make_mut(n), BlendRoom { charge: &charge, give_back: &give_back, hidden: false }, &placement);
    }
    *remaining = left.get();
    placement.refused.get()
}

/// Give the random Transform effects of the objects in `n` whose ids `picks` takes, those in opacity masks
/// too, the values that the objects take now ([`settle_own`]). The keys of a blend and the sources of a
/// repeat stay: steps and copies are drawn with id 0.
pub fn settle_where(n: &mut Node, picks: &dyn Fn(NodeId) -> bool) {
    if picks(n.id) {
        settle_own(n);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && contains_random(&mask.art, Scope::Shown)
    {
        settle_where(Arc::make_mut(&mut mask.art), picks);
    }
    if matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_)) {
        return;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| contains_random(c, Scope::Shown)) {
        settle_where(Arc::make_mut(c), picks);
    }
}

/// `art` with the random Transform effects of its objects, those in opacity masks too, at the values that the
/// objects take by their ids ([`settle_own`]): definitions that differ only in ids draw the same when this gives
/// the same for both. A blend with a random effect in its keys keeps them, since its steps are drawn with id 0,
/// and becomes a group of the blend and of copies of the keys with their values, which have ids of their own
/// there. The sources of a repeat stay. So do the objects in a graph that `redrawn` takes: they get other ids each
/// time it is drawn.
pub fn settled_to_compare(art: &[Arc<Node>], redrawn: &dyn Fn(&GraphSpec) -> bool) -> Vec<Arc<Node>> {
    let (mut masks, mut keys) = (ChangedMasks::default(), SettledKeys::default());
    art.iter().map(|n| with_own_shares(n, redrawn, &mut masks, Some(&mut keys)).unwrap_or_else(|| n.clone())).collect()
}

/// What [`settled_to_compare`] keeps for the copies of the keys of blends.
#[derive(Default)]
struct SettledKeys {
    /// The opacity masks in keys changed so far.
    masks: ChangedMasks,
    ids: ComparedCopyIds,
}

/// `n` as [`settled_to_compare`] gives it, or `None` when it stays as it is. `masks` has the opacity masks
/// changed so far. Without `keys`, `n` is in a key of a blend, and the keys of the blends in `n` settle in their
/// place.
fn with_own_shares(
    n: &Arc<Node>,
    redrawn: &dyn Fn(&GraphSpec) -> bool,
    masks: &mut ChangedMasks,
    mut keys: Option<&mut SettledKeys>,
) -> Option<Arc<Node>> {
    let mut own = settled(n).map(Arc::new);
    if let Some(mask) = n.extras().mask.as_deref()
        && let Some(art) = masks.changed(&mask.art, |art, masks| with_own_shares(art, redrawn, masks, keys.as_deref_mut()))
        && let Some(mask) = Arc::make_mut(own.get_or_insert_with(|| n.clone())).extras_mut().mask.as_mut()
    {
        mask.art = art;
    }
    if matches!(n.kind, NodeKind::Repeat(_)) || n.extras().graph.as_deref().is_some_and(redrawn) {
        return own;
    }
    if matches!(n.kind, NodeKind::Blend { .. })
        && let Some(SettledKeys { masks, ids }) = keys
    {
        let settled: Vec<_> = n.children().into_iter().flatten().map(|key| with_own_shares(key, redrawn, masks, None)).collect();
        if settled.iter().all(Option::is_none) {
            return own;
        }
        // With ids of their own, what names an object of the blend by its id does not find two of them.
        let keys = settled.into_iter().zip(n.children().into_iter().flatten()).map(|(settled, key)| {
            let mut key = settled.unwrap_or_else(|| key.clone());
            ids.number(&mut key);
            key
        });
        let blend = own.unwrap_or_else(|| n.clone());
        return Some(Arc::new(Node::group(NodeId(0), std::iter::once(blend).chain(keys).collect())));
    }
    for (at, child) in n.children().into_iter().flatten().enumerate() {
        if let Some(changed) = with_own_shares(child, redrawn, masks, keys.as_deref_mut())
            && let Some(child) = Arc::make_mut(own.get_or_insert_with(|| n.clone())).children_mut().and_then(|children| children.get_mut(at))
        {
            *child = changed;
        }
    }
    own
}

/// [`settle_deep`], for hidden effects too, for `n` and for the art of the opacity masks in it, but those
/// in the sources of a repeat: their art has id 0 in the copies. In the steps of a blend it keeps its ids.
fn settle_with_masks(n: &mut Node, room: BlendRoom, placement: &Placement<'_>) {
    settle_in(n, room, Some(placement), Scope::Placed);
    settle_masks(n, room, placement);
}

fn settle_masks(n: &mut Node, room: BlendRoom, placement: &Placement<'_>) {
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && contains_random(&mask.art, Scope::Placed)
    {
        settle_with_masks(Arc::make_mut(&mut mask.art), room, placement);
    }
    if matches!(n.kind, NodeKind::Repeat(_)) {
        return;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| contains_random(c, Scope::Placed)) {
        settle_masks(Arc::make_mut(c), room, placement);
    }
}

/// Whether `n` or an object in it, opacity masks included, has a Transform effect in `scope` that takes
/// random shares.
fn contains_random(n: &Node, scope: Scope) -> bool {
    let mut found = false;
    crate::swatches::walk_with_masks_once(n, &mut std::collections::HashSet::new(), &mut |n| found |= is_random_here(n, scope));
    found
}

/// Give `n` and every object in it, hidden ones too and opacity masks left out, the random values they
/// draw with, so that `n` draws the same once its objects have other ids. A blend whose keys take random
/// shares becomes the group of its keys and steps: the keys take the shares of their ids and the steps
/// those of id 0. The sources of a repeat keep Random on, as its copies are drawn with id 0. `false` when
/// the limit on generated objects refuses such a blend, whose keys then still depend on their ids.
#[must_use]
pub fn settle_for_new_ids(n: &mut Node) -> bool {
    let left = Cell::new(crate::live::generation_left().unwrap_or_else(crate::live::max_generated));
    let settled = Cell::new(true);
    let charge = |count: usize| {
        let Some(rest) = left.get().checked_sub(count) else { return false };
        left.set(rest);
        true
    };
    let give_back = |count: usize| {
        left.set(left.get().saturating_add(count));
        settled.set(false);
    };
    settle_deep(n, BlendRoom { charge: &charge, give_back: &give_back, hidden: true });
    settled.get()
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};

    use super::*;
    use crate::NodeId;

    fn transform(params: Value) -> Effect {
        Effect { id: TRANSFORM.into(), params, visible: true }
    }

    fn square(id: u64, effects: Vec<Effect>) -> Node {
        let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        n.appearance.effects = effects;
        n
    }

    #[test]
    fn a_number_is_read_from_text_and_a_switch_from_a_number() {
        for (value, number_of, on) in [
            (json!(2.5), Some(2.5), true),
            (json!(0), Some(0.0), false),
            (json!(" -10 pt"), Some(-10.0), false),
            (json!("wide"), None, false),
            (json!("1e999"), None, false),
            (json!(true), Some(1.0), true),
            (json!(false), Some(0.0), false),
            (json!(null), None, false),
            (json!([3]), None, false),
        ] {
            let params = json!({"key": value});
            assert_eq!((number(&params, "key"), flag(&params, "key", false)), (number_of, on), "{params}");
            assert_eq!(num(&params, "key", 7.0), number_of.unwrap_or(7.0), "{params}");
        }
        assert_eq!((number(&json!({}), "key"), number(&json!(null), "key")), (None, None));
        assert!(flag(&json!({"key": "off"}), "key", true), "text is no switch");
    }

    /// Text counts as the number it holds, and part of a copy is none.
    #[test]
    fn a_transform_makes_its_whole_copies_with_objects_on() {
        for (params, want) in [
            (json!({"copies": 3}), 3),
            (json!({"copies": "3"}), 3),
            (json!({"copies": 0.5}), 0),
            (json!({"copies": -2}), 0),
            (json!({"copies": 1e9}), 1000),
            (json!({"copies": 3, "objects": false}), 0),
            (json!({}), 0),
        ] {
            assert_eq!(copies(&params), want, "{params}");
        }
    }

    /// Each value becomes the object's share of it, the scales' shares changed over where the effect
    /// says so, and the other parameters stay.
    #[test]
    fn a_settled_transform_holds_the_shares_of_the_object() {
        for swapped in [false, true] {
            let mut n = square(
                7,
                vec![transform(
                    json!({"scaleH": 200, "scaleV": 50, "moveH": 30, "rotate": 90, "copies": 2, "random": true, "scaleSharesSwapped": swapped}),
                )],
            );
            settle_own(&mut n);
            let p = &n.appearance.effects[0].params;
            let (h, v) = if swapped { (1, 0) } else { (0, 1) };
            let want = [
                ("scaleH", 100.0 + 100.0 * share(7, h)),
                ("scaleV", 100.0 - 50.0 * share(7, v)),
                ("moveH", 30.0 * share(7, 2)),
                ("moveV", 0.0),
                ("rotate", 90.0 * share(7, 4)),
                ("copies", 2.0),
            ];
            for (key, want) in want {
                assert!((num(p, key, f64::MAX) - want).abs() < 1e-9, "{key}: {p}");
            }
            assert_eq!((p.get("random"), p.get(SCALE_SHARES_SWAPPED)), (Some(&json!(false)), None));
        }
        assert!((share(7, 0) - share(7, 1)).abs() > 0.01, "the shares differ");
    }

    /// A blend of keys with Random on becomes a group that draws the same whatever ids its objects
    /// have, also in a hidden group. The keys take the shares of their ids and the steps those of id 0.
    /// A blend without Random stays as it is.
    #[test]
    fn a_blend_with_random_keys_draws_the_same_under_other_ids() {
        use crate::{BlendSpacing, BlendSpec};

        let blend = |random: bool| {
            let key = |id, x: f64| {
                let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art());
                n.appearance.effects = vec![transform(json!({"moveH": 30, "random": random}))];
                Arc::new(n)
            };
            let spec = BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() };
            Node::new(NodeId(3), NodeKind::Blend { children: vec![key(4, 0.0), key(5, 90.0)], spec: Box::new(spec) })
        };
        let moves = |art: &[Node]| -> Vec<f64> {
            let settled = art.iter().cloned().map(|mut n| {
                settle_own(&mut n);
                num(&n.appearance.effects[0].params, "moveH", f64::MAX)
            });
            settled.collect()
        };
        let drawn = moves(&crate::live::expand_live(&blend(true)));
        let mut sorted = drawn.clone();
        sorted.sort_by(f64::total_cmp);
        let mut want = [4, 0, 0, 5].map(|id| 30.0 * share(id, 2));
        want.sort_by(f64::total_cmp);
        assert_eq!(sorted, want);
        for visible in [true, false] {
            let mut holder = Node::group(NodeId(2), vec![Arc::new(blend(true))]);
            holder.visible = visible;
            let mut n = Node::group(NodeId(1), vec![Arc::new(holder)]);
            assert!(settle_for_new_ids(&mut n));
            let copy = crate::Document::new(100.0, 100.0).reid(&n);
            let group = &copy.children().unwrap()[0].children().unwrap()[0];
            assert!(matches!(group.kind, NodeKind::Group { clip: false, .. }), "{:?}", group.kind);
            let members: Vec<Node> = group.children().unwrap().iter().map(|c| Node::clone(c)).collect();
            assert!(members.iter().all(|c| c.id != NodeId(0)));
            assert_eq!(moves(&members), drawn, "visible: {visible}");
        }
        let mut plain = blend(false);
        assert!(settle_for_new_ids(&mut plain));
        assert_eq!(plain, blend(false));
    }

    /// The effects a Transform effect stores take the shares too, hidden effects and those without
    /// Random stay.
    #[test]
    fn stored_effects_settle_and_others_stay() {
        let random = json!({"moveH": 30, "random": true});
        let stored =
            json!({"moveV": 5, "_rasterEffects": [{"id": TRANSFORM, "params": random}, {"id": TRANSFORM, "params": random, "visible": false}]});
        let hidden = Effect { visible: false, ..transform(random.clone()) };
        let plain = transform(json!({"moveH": 30}));
        let mut n = square(7, vec![transform(stored), hidden.clone(), plain.clone()]);
        settle_own(&mut n);
        let [first, second, third] = n.appearance.effects.as_slice() else { panic!("three effects") };
        assert_eq!(first.params["moveV"], json!(5), "it has no Random of its own");
        let list = &first.params[RASTER_BEFORE];
        assert_eq!((&list[0]["params"]["random"], &list[1]["params"]), (&json!(false), &random));
        assert!((num(&list[0]["params"], "moveH", 0.0) - 30.0 * share(7, 2)).abs() < 1e-9);
        assert_eq!((second, third), (&hidden, &plain));
        assert!(!holds_random(&n), "a hidden effect takes no shares");
    }

    /// Before art gets new ids, each object in it and in its opacity masks takes the shares of its own
    /// id. A blend with random keys becomes a group when its objects fit the limit.
    #[test]
    fn art_settles_by_its_ids_before_it_gets_new_ones() {
        let random = || vec![transform(json!({"moveH": 30, "random": true}))];
        let moved = |n: &Node| (num(&n.appearance.effects[0].params, "moveH", 0.0), flag(&n.appearance.effects[0].params, "random", true));
        let mut masked = square(8, random());
        masked.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(square(9, random()), true)));
        let spec = crate::BlendSpec { spacing: crate::BlendSpacing::Steps(3), ..Default::default() };
        let mut far = Node::path(NodeId(11), shapes::rectangle(Rect::new(40.0, 0.0, 50.0, 10.0)), Appearance::default());
        far.appearance.effects = random();
        let keys = vec![square(10, random()).into(), far.into()];
        let blend = Node::new(NodeId(12), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        for (limit, keep_blend, blends) in [(100, false, false), (0, false, true), (100, true, true)] {
            let mut art = [Arc::new(Node::group(NodeId(7), vec![masked.clone().into(), blend.clone().into()]))];
            let mut remaining = limit;
            assert_eq!(settle_before_new_ids(&mut art, &mut remaining, &|_| keep_blend), blends);
            assert_eq!(remaining == limit, blends);
            let [n, blended] = art[0].children().unwrap().as_slice() else { panic!("two members") };
            assert_eq!(moved(n), (30.0 * share(8, 2), false));
            assert_eq!(moved(&n.extras().mask.as_ref().unwrap().art), (30.0 * share(9, 2), false));
            assert_eq!(matches!(blended.kind, NodeKind::Blend { .. }), blends, "limit {limit}");
            assert_eq!(contains_random(blended, Scope::Shown), blends, "limit {limit}");
        }
        // The copies of a repeat are drawn with id 0, masks included.
        let spec = crate::RepeatSpec::radial(vec![masked.into()], 3, None);
        let repeat = Arc::new(Node::new(NodeId(13), NodeKind::Repeat(spec)));
        let mut art = [repeat.clone()];
        assert!(!settle_before_new_ids(&mut art, &mut 100, &|_| false));
        assert_eq!(art, [repeat], "the sources of a repeat stay");
    }

    /// The art of a placed file settles its hidden effects too, and marks the settled ones for the
    /// placement. An effect on a fill of a symbol instance takes the ids of the symbol's art, so it stays.
    #[test]
    fn placed_art_settles_hidden_effects_and_marks_them() {
        let random = json!({"moveH": 30, "random": true});
        let hidden = Effect { visible: false, ..transform(random.clone()) };
        let stored = json!({"moveV": 5, "_rasterEffects": [hidden.clone()]});
        let art = Arc::new(square(7, vec![hidden.clone(), transform(stored)]));
        let mut own = Node::clone(&art);
        settle_own(&mut own);
        assert_eq!(own, *art, "outside placed art, hidden effects stay");

        let mut look = Appearance::basic(crate::color::Paint::None, crate::color::Paint::None, 1.0);
        look.items[0].effects_mut().push(transform(random.clone()));
        look.effects.push(transform(random));
        let mut instance = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Bar".into(), xf: craft_geom::Affine::IDENTITY });
        instance.appearance = look.into();
        let on_fill = instance.appearance.items.clone();

        let mut art = [art, Arc::new(instance)];
        assert!(!settle_before_new_ids(&mut art, &mut 0, &|_| false));
        let [n, instance] = &art;
        let [first, second] = n.appearance.effects.as_slice() else { panic!("two effects") };
        let inner = &second.params[RASTER_BEFORE][0]["params"];
        assert!(!first.visible);
        for (p, id) in [(&first.params, 7), (inner, 7), (&instance.appearance.effects[0].params, 8)] {
            assert_eq!((num(p, "moveH", 0.0), &p["random"], &p[RANDOM_SETTLED]), (30.0 * share(id, 2), &json!(false), &json!(true)));
        }
        assert_eq!(second.params.get(RANDOM_SETTLED), None, "it has no Random of its own");
        assert_eq!(instance.appearance.items, on_fill);
    }

    /// Only the objects that are picked settle, in opacity masks too, and the keys of a blend stay.
    #[test]
    fn picked_objects_settle_and_the_keys_of_a_blend_stay() {
        let random = || vec![transform(json!({"moveH": 30, "random": true}))];
        let mut masked = square(8, random());
        masked.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(square(9, random()), true)));
        let keys = vec![square(10, random()).into(), square(11, random()).into()];
        let blend = Arc::new(Node::new(NodeId(12), NodeKind::Blend { children: keys, spec: Box::default() }));
        let mut group = Node::group(NodeId(7), vec![masked.into(), blend.clone()]);
        settle_where(&mut group, &|id| id != NodeId(8));
        let [masked, blended] = group.children().unwrap().as_slice() else { panic!("two members") };
        assert!(is_random_here(masked, Scope::Shown), "object 8 is not picked");
        let mask = &masked.extras().mask.as_ref().unwrap().art;
        assert_eq!(num(&mask.appearance.effects[0].params, "moveH", 0.0), 30.0 * share(9, 2));
        assert_eq!(blended, &blend);
    }

    /// Art to compare holds the values its objects take by their ids. A mask that objects share stays shared, the
    /// keys of a blend are there with Random on and with their values, and the sources of a repeat stay. The
    /// objects of a graph stay when the graph is drawn again.
    #[test]
    fn compared_art_holds_the_values_of_its_objects() {
        let random = |id| square(id, vec![transform(json!({"moveH": 30, "random": true}))]);
        let moved = |n: &Node| (num(&n.appearance.effects[0].params, "moveH", 0.0), flag(&n.appearance.effects[0].params, "random", true));
        let mask = crate::OpacityMask::new(random(9), true);
        let masked = [8, 10].map(|id| Arc::new(random(id).with_mask(Some(Box::new(mask.clone())))));
        let blend = Arc::new(Node::new(NodeId(13), NodeKind::Blend { children: vec![random(11).into(), random(12).into()], spec: Box::default() }));
        let repeat = Arc::new(Node::new(NodeId(15), NodeKind::Repeat(crate::RepeatSpec::radial(vec![random(14).into()], 3, None))));
        let mut graph = Node::group(NodeId(17), vec![random(16).into()]);
        graph.extras_mut().graph = Some(Box::default());
        let children = vec![masked[0].clone(), masked[1].clone(), blend.clone(), repeat.clone(), graph.into()];
        let art = [Arc::new(Node::group(NodeId(7), children))];
        for redrawn in [false, true] {
            let settled = settled_to_compare(&art, &|_| redrawn);
            let [a, b, blended, repeated, graph] = settled[0].children().unwrap().as_slice() else { panic!("five members") };
            let [blended, first, second] = blended.children().unwrap().as_slice() else { panic!("the blend and two keys") };
            assert_eq!([first, second].map(|key| moved(key)), [11, 12].map(|id| (30.0 * share(id, 2), false)));
            assert!(first.id.0 > 17 && second.id.0 > 17 && first.id != second.id, "a link by id finds the key in the blend");
            assert_eq!([a, b].map(|n| moved(n)), [8, 10].map(|id| (30.0 * share(id, 2), false)));
            let [a, b] = [a, b].map(|n| &n.extras().mask.as_ref().unwrap().art);
            assert_eq!(moved(a), (30.0 * share(9, 2), false));
            assert!(Arc::ptr_eq(a, b), "one mask");
            assert_eq!([blended, repeated], [&blend, &repeat]);
            let mark = if redrawn { (30.0, true) } else { (30.0 * share(16, 2), false) };
            assert_eq!(moved(&graph.children().unwrap()[0]), mark);
        }
        let plain = [Arc::new(square(1, vec![]))];
        assert!(Arc::ptr_eq(&settled_to_compare(&plain, &|_| false)[0], &plain[0]));
    }
}
