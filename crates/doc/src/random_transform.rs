//! Random in the Transform effect: the share of each value that an object takes, drawn from its id,
//! and the effect with those shares taken, for a copy of the object that has another id.

use std::cell::Cell;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::{Appearance, Effect, Node, NodeKind, RepeatKind, Shared};

/// The Transform effect's id.
const TRANSFORM: &str = "distort.transform";

/// Largest scale (%) and move (pt) the Transform effect takes.
pub const MAX_SCALE: f64 = 100_000.0;
pub const MAX_MOVE: f64 = 1.0e7;

/// The parameter of a Transform effect in placed art whose horizontal and vertical scales have
/// changed places: with Random on, their shares do too.
pub const SCALE_SHARES_SWAPPED: &str = "scaleSharesSwapped";

/// The Transform effect's parameter for the effects listed before it that its reference point
/// depends on: raster effects and the Transform effects between them, as `{id, params, visible}`.
/// The Transform effects among them take the shares of the object too.
pub const RASTER_BEFORE: &str = "_rasterEffects";

/// Number param (also accepts numeric strings such as `"10 pt"`); non-finite → default.
pub fn num(p: &Value, key: &str, default: f64) -> f64 {
    match p.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => {
            let t: String = s.trim().chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')).collect();
            t.parse().ok()
        }
        Some(Value::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
    .filter(|v| v.is_finite())
    .unwrap_or(default)
}

pub fn flag(p: &Value, key: &str, default: bool) -> bool {
    match p.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0),
        _ => default,
    }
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

/// Whether `e` is a visible Transform effect that takes random shares: with Random on, or storing
/// such an effect ([`RASTER_BEFORE`]).
fn is_random(e: &Effect) -> bool {
    let stored = |e: &Value| is_shown_transform(e) && e.get("params").is_some_and(|p| flag(p, "random", false));
    e.visible
        && e.id == TRANSFORM
        && (flag(&e.params, "random", false) || e.params.get(RASTER_BEFORE).and_then(Value::as_array).is_some_and(|list| list.iter().any(stored)))
}

/// Whether `e`, a stored effect, is a visible Transform effect.
fn is_shown_transform(e: &Value) -> bool {
    e.get("id").and_then(Value::as_str) == Some(TRANSFORM) && e.get("visible") != Some(&Value::Bool(false))
}

/// Replace the values of a Transform effect with params `p` by the shares of them that the object of
/// id `seed` takes, and turn Random off.
fn settle_params(p: &mut Value, seed: u64) {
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
    }
}

/// [`settle_params`] for the random Transform effects of `effects` ([`is_random`]) and those they
/// store.
fn settle(effects: &mut [Effect], seed: u64) {
    for e in effects.iter_mut().filter(|e| is_random(e)) {
        settle_params(&mut e.params, seed);
        let stored = e.params.get_mut(RASTER_BEFORE).and_then(Value::as_array_mut);
        for stored in stored.into_iter().flatten().filter(|e| is_shown_transform(e)) {
            if let Some(p) = stored.get_mut("params") {
                settle_params(p, seed);
            }
        }
    }
}

fn is_random_look(look: &Appearance) -> bool {
    look.effects.iter().any(is_random) || look.items.iter().any(|i| i.effects().iter().any(is_random))
}

fn settle_look(look: &mut Appearance, seed: u64) {
    settle(&mut look.effects, seed);
    for item in &mut look.items {
        settle(item.effects_mut(), seed);
    }
}

/// Give the visible Transform effects of `look`, the appearance of the object of id `seed`, with Random
/// on the values that this object takes, with Random off, so that `look` draws the same on an object
/// with another id.
pub fn settle_appearance(look: &mut Shared<Appearance>, seed: u64) {
    if is_random_look(look) {
        settle_look(look, seed);
    }
}

/// Whether a visible Transform effect of `n` itself takes random shares: one of the object, of a fill
/// or stroke, of a type path, or of a Repeater's boundary.
pub(crate) fn is_random_here(n: &Node) -> bool {
    is_random_look(&n.appearance)
        || match &n.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref().is_some_and(is_random_look),
            NodeKind::Repeat(r) => match &r.kind {
                RepeatKind::Repeater(grid) => grid.boundary_distortion.as_deref().is_some_and(|d| d.effects.iter().any(is_random)),
                _ => false,
            },
            _ => false,
        }
}

/// Whether `n` or an object in it, opacity masks left out, has a Transform effect that takes random
/// shares ([`settle_own`]).
fn holds_random(n: &Node) -> bool {
    is_random_here(n) || n.children().into_iter().flatten().any(|c| holds_random(c))
}

/// Give the visible Transform effects of `n` itself with Random on the values that the object takes by
/// its id, with Random off, so that `n` draws the same under another id.
pub fn settle_own(n: &mut Node) {
    if !is_random_here(n) {
        return;
    }
    let seed = n.id.0;
    settle_appearance(&mut n.appearance, seed);
    match &mut n.kind {
        NodeKind::Text(t) => {
            if let Some(path) = t.type_path_paint.as_deref_mut() {
                settle_look(path, seed);
            }
        }
        NodeKind::Repeat(r) => {
            if let RepeatKind::Repeater(grid) = &mut r.kind
                && let Some(distortion) = grid.boundary_distortion.as_deref_mut()
            {
                settle(&mut distortion.effects, seed);
            }
        }
        _ => {}
    }
}

/// `n` after [`settle_own`], when that changes it.
pub(crate) fn settled(n: &Node) -> Option<Node> {
    is_random_here(n).then(|| {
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
    settle_own(n);
    if matches!(n.kind, NodeKind::Repeat(_)) {
        return;
    }
    if matches!(n.kind, NodeKind::Blend { .. }) {
        if !n.children().into_iter().flatten().any(|key| holds_random(key)) {
            return;
        }
        let Some(group) = room.group(n) else { return };
        *n = group;
    }
    let compound = matches!(n.kind, NodeKind::Compound { .. });
    let clip = n.clipping_path_index();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        let shapes = room.hidden || c.visible || compound || Some(i) == clip;
        settle_deep(Arc::make_mut(c), if shapes { room } else { NO_ROOM });
    }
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
}
