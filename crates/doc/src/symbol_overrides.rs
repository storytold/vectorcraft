//! Dynamic symbols (Symbol Options › Symbol Type › Dynamic Symbol): an instance of a dynamic
//! symbol keeps appearance changes of its own to objects in the symbol's art, while the art stays
//! the symbol's. Editing the symbol reshapes every instance and each keeps its changes; Reset drops
//! them. The changes are stored on the instance ([`crate::node::NodeExtras::symbol_overrides`]) and
//! applied wherever an instance is drawn or exported ([`dynamic_art`]), and an instance's fill
//! stains the art after them ([`instance_art`]).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use craft_geom::Affine;
use serde::{Deserialize, Serialize};
use vectorcraft_color::{BlendMode, Color, Paint};

use crate::appearance::RASTERIZE;
use crate::pattern::MaskScope;
use crate::swatches::walk_with_masks;
use crate::symbol_nine_slice::shown_symbols;
use crate::{Appearance, AppearanceItem, Document, Effect, ImageMarks, Node, NodeKind, Shared, StrokeLayer};

/// Deepest object an override may name: groups nested this deep in the symbol's art.
pub const MAX_PATH_DEPTH: usize = 64;

/// One instance's appearance changes to one object of its dynamic symbol's art.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SymbolOverride {
    /// The object: child indices (paint order) from the art's root down through its groups; empty
    /// for the root itself.
    #[serde(deserialize_with = "short_path")]
    pub path: Vec<u32>,
    /// The object's (top) fill paint; type takes it as its characters' fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Paint>,
    /// The object's (top) stroke paint; type takes it as its characters' stroke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Paint>,
    /// The object's opacity, 0..1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// The object's blending mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendMode>,
    /// The override is a tint, how far (0..1) `fill` mixes into every solid paint of the object and
    /// the objects in it, as an instance's fill stains its art ([`stain`]), and nothing else. It goes on
    /// before the other overrides, leaves out the objects with a tint of their own, and changes nothing
    /// when `fill` has no color. The object was a nested instance that the override stained, and its
    /// art took its place ([`follow_expanded`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<f32>,
    /// The tint came from the tint around the object, not from a fill given to the object itself, so
    /// it goes when that one is taken back. One of 0 says that the tint around the object did not reach
    /// it ([`Self::keeps_tint_out`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tint_inherited: bool,
}

impl SymbolOverride {
    /// Whether it only keeps the object out of the tint around it, which did not reach the object while
    /// it was a nested instance. It is no change of the object's own, so clearing the object's fill
    /// leaves it. The object can have a tint from a fill of its own beside it.
    pub fn keeps_tint_out(&self) -> bool {
        self.tint_inherited && self.tint.is_some_and(|amount| amount <= 0.0)
    }

    /// Does this override change nothing?
    pub fn is_empty(&self) -> bool {
        self.fill.is_none() && self.stroke.is_none() && self.opacity.is_none() && self.blend.is_none()
    }

    /// Whether it gives the object a fill or stroke. A tint only changes the colors of paints the art
    /// has, so it changes no box.
    pub(crate) fn paints(&self) -> bool {
        self.tint.is_none() && (self.fill.is_some() || self.stroke.is_some())
    }

    /// Put a tint on object `n`, leaving out the objects in it that `kept` names by their paths from
    /// `n`, in order. `plate`: the fill before a separation plate replaced it.
    fn apply_tint(&self, n: &mut Node, plate: Option<&Paint>, kept: &[&[u32]]) {
        let (Some(amount), Some(fill)) = (self.tint.filter(|a| *a > 0.0), &self.fill) else { return };
        let source = plate.filter(|p| p.color().is_some()).unwrap_or(fill);
        tint_node_paint(n, fill, &None, amount, Some(source), kept);
    }

    /// Whether path, compound path, group or layer `n` has a visible fill or stroke with a blend mode
    /// other than Normal, an opacity above 0% and a paint once this override's paints are on it
    /// ([`Self::painted`]). That of a group or layer needs a weight and a shape to paint too
    /// ([`Node::painted_member_shapes`]). The opacity of `n` itself doesn't matter: another override can
    /// change it.
    fn paints_a_blend(&self, n: &Node) -> bool {
        let blends = |i: &AppearanceItem| i.visible() && i.opacity() > 0.0 && i.blend() != BlendMode::Normal;
        let members = n.paints_member_shapes();
        if !(members || matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })) || !n.appearance.items.iter().any(blends) {
            return false;
        }
        let painted = self.painted(n);
        if members {
            return painted.appearance.blends_on_members() && n.painted_member_shapes() > 0;
        }
        painted.appearance.items.iter().any(|i| blends(i) && !i.paint().is_none())
    }

    /// Whether this override paints a character fill or stroke of type `n` that overprints.
    fn paints_overprinting_characters(&self, n: &Node) -> bool {
        let [fills, strokes] = [&self.fill, &self.stroke].map(|p| p.as_ref().is_some_and(|p| !p.is_none()));
        matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| fills && r.style.overprint_fill || strokes && r.style.overprint_stroke))
    }

    /// Whether this override's paints can paint object `n` farther past its shape than its own do: a
    /// stroke on one without a stroke, or a contour gradient that grows farther. `false` for symbol
    /// instances and images, which draw no stroke that an override gives them.
    fn paints_farther(&self, n: &Node) -> bool {
        match &n.kind {
            NodeKind::SymbolInstance { .. } | NodeKind::Image(_) => false,
            NodeKind::Text(t) => {
                let grows = |new: &Option<Paint>, old: &Paint| new.as_ref().is_some_and(|p| p.contour_outset() > old.contour_outset());
                let strokes = self.stroke.as_ref().is_some_and(|p| !p.is_none());
                t.runs
                    .iter()
                    .map(|r| &r.style)
                    .any(|s| strokes && (s.stroke.is_none() || s.stroke_width == 0.0) || grows(&self.stroke, &s.stroke) || grows(&self.fill, &s.fill))
            }
            _ => {
                let painted = self.painted(n);
                let stroke = |a: &Appearance| a.stroke().filter(|s| s.visible && !s.paint.is_none()).map_or(0.0, StrokeLayer::reach);
                // A brush can draw at the full weight of a stroke whose width profile is 0 all along.
                let brush = |a: &Appearance| a.stroke().filter(|s| s.visible && s.brush.is_some()).map_or(0.0, StrokeLayer::brush_weight);
                stroke(&painted.appearance) > stroke(&n.appearance)
                    || brush(&painted.appearance) > brush(&n.appearance)
                    || painted.appearance.fill_outset() > n.appearance.fill_outset()
            }
        }
    }

    /// Returns whether the ordered overrides give `n` paint and leave it drawing at nonzero
    /// opacity. Groups, layers, paths, and compound paths use the resulting appearance. Type
    /// uses the final fill and stroke overrides.
    pub(crate) fn draws_with_overrides(n: &Node, overrides: &[&Self]) -> bool {
        if Self::overridden_opacity(overrides).unwrap_or(n.opacity) <= 0.0
            || !overrides.iter().any(|o| o.paints() && [&o.fill, &o.stroke].into_iter().flatten().any(|p| !p.is_none()))
        {
            return false;
        }
        if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            if !matches!(n.kind, NodeKind::Text(_)) {
                return false;
            }
            let mut ordered = overrides.iter().rev().filter(|o| o.paints());
            let fill = ordered.clone().find_map(|o| o.fill.as_ref());
            let stroke = ordered.find_map(|o| o.stroke.as_ref());
            return [fill, stroke].into_iter().flatten().any(|p| !p.is_none());
        }
        let mut shell = Node::group(n.id, vec![]);
        shell.appearance = n.appearance.clone();
        shell.opacity = n.opacity;
        for o in overrides {
            o.apply(&mut shell, None, None);
        }
        shell.appearance.paints_members()
    }

    /// Returns the last finite opacity from an override without a tint, clamped to the range
    /// from 0 to 1.
    pub(crate) fn overridden_opacity(overrides: &[&Self]) -> Option<f32> {
        overrides.iter().rev().filter(|o| o.tint.is_none()).find_map(|o| o.object_opacity())
    }

    /// Returns the opacity clamped to the range from 0 to 1, or `None` if absent or nonfinite.
    fn object_opacity(&self) -> Option<f32> {
        self.opacity.filter(|o| o.is_finite()).map(|o| o.clamp(0.0, 1.0))
    }

    /// An empty group with the appearance of `n`, an object other than type, as this override paints
    /// it at the widest: a stroke without a weight that it paints is 1 pt wide even when it has a
    /// paint, which another override of the same object can take away before.
    fn painted(&self, n: &Node) -> Node {
        // Only its paint matters, so its outline and members are not copied.
        let mut painted = Node::group(n.id, vec![]);
        painted.appearance = n.appearance.clone();
        if self.stroke.is_some()
            && let Some(s) = painted.appearance.stroke_mut().filter(|s| s.width == 0.0)
        {
            s.paint = Paint::None;
        }
        self.apply(&mut painted, None, None);
        painted
    }

    /// Put this override's changes on object `n`.
    fn apply(&self, n: &mut Node, plate_fill: Option<&Paint>, plate_stroke: Option<&Paint>) {
        if self.tint.is_some() {
            return self.apply_tint(n, plate_fill, &[]);
        }
        if let NodeKind::Text(t) = &mut n.kind {
            self.apply_text(t, plate_fill, plate_stroke);
        } else {
            if let Some(p) = &self.fill {
                crate::open_fills::set_instance_fill(n, p, plate_fill.unwrap_or(p));
                if n.extras().plate_stain.is_some() || (plate_fill.is_some() && matches!(n.kind, NodeKind::SymbolInstance { .. })) {
                    let source = plate_fill.unwrap_or(p);
                    n.extras_mut().plate_stain = source.color().map(|_| Box::new(source.clone()));
                }
            }
            if let Some(p) = &self.stroke {
                // A stroke without paint has no weight; painting it gives it 1 pt.
                if !p.is_none()
                    && let Some(s) = n.appearance.stroke_mut()
                    && s.paint.is_none()
                    && s.width == 0.0
                {
                    s.width = 1.0;
                }
                n.appearance.set_stroke(p.clone());
                crate::open_fills::settle_stroke(&mut n.appearance);
                if let Some(stroke) = n.appearance.stroke_mut() {
                    if stroke.brush.is_some() {
                        stroke.plate_source = plate_stroke.cloned().map(Box::new);
                    } else if let Some(source) = stroke.plate_source.as_deref_mut() {
                        source.clone_from(plate_stroke.unwrap_or(p));
                    }
                }
            }
        }
        if let Some(o) = self.object_opacity() {
            n.opacity = o;
        }
        if let Some(b) = self.blend {
            n.blend = b;
        }
    }

    fn apply_text(&self, t: &mut crate::TextObject, plate_fill: Option<&Paint>, plate_stroke: Option<&Paint>) {
        for r in &mut t.runs {
            if let Some(p) = &self.fill {
                r.style.fill.clone_from(p);
                if let Some(source) = r.style.fill_plate_source.as_deref_mut() {
                    source.clone_from(plate_fill.unwrap_or(p));
                }
            }
            if let Some(p) = &self.stroke {
                // A painted stroke on characters without a weight gets 1 pt, as a path's does.
                if !p.is_none() && r.style.stroke_width == 0.0 {
                    r.style.stroke_width = 1.0;
                }
                r.style.stroke.clone_from(p);
                if let Some(source) = r.style.stroke_plate_source.as_deref_mut() {
                    source.clone_from(plate_stroke.unwrap_or(p));
                }
            }
        }
    }
}

/// Whether symbol instance `inst` gives an object of its symbol's art a fill or stroke with a paint, which can
/// paint what the symbol leaves unpainted. A tint only changes the colors of paints the art has.
pub fn gives_paint(inst: &Node) -> bool {
    let painted = |p: &Option<Paint>| p.as_ref().is_some_and(|p| !p.is_none());
    inst.extras().symbol_overrides.iter().any(|o| o.tint.is_none() && (painted(&o.fill) || painted(&o.stroke)))
}

/// Can Direct Selection change the fill and stroke of `n`, an object of a dynamic symbol's art, for
/// one instance? Paths, compound paths and type can; groups, images and every other object cannot.
pub fn takes_part_paint(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_))
}

/// Can Direct Selection select `n`, an object of a dynamic symbol's art? Whatever takes paint for
/// one instance ([`takes_part_paint`]) and a nested symbol instance, which Replace Symbol replaces
/// for that instance ([`crate::SymbolVariant`]), can.
pub fn selectable_part(n: &Node) -> bool {
    takes_part_paint(n) || matches!(n.kind, NodeKind::SymbolInstance { .. })
}

/// An override's path read from a file: at most [`MAX_PATH_DEPTH`] indices, so a compressed file
/// of one endless path stays small once read.
pub(crate) fn short_path<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u32>, D::Error> {
    struct Path;
    impl<'de> serde::de::Visitor<'de> for Path {
        type Value = Vec<u32>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of child indices")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u32>, A::Error> {
            let mut out = Vec::new();
            while let Some(i) = seq.next_element::<u32>()? {
                if out.len() == MAX_PATH_DEPTH {
                    return Err(serde::de::Error::custom(format!("a symbol override path is deeper than {MAX_PATH_DEPTH}")));
                }
                out.push(i);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(Path)
}

/// The children a path steps through: a group's (clip groups included) or a layer's.
fn groups_children(n: &Node) -> Option<&Vec<Arc<Node>>> {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }).then(|| n.children()).flatten()
}

/// The editing member at the original child index, if it is visible.
fn visible_member(n: &Node, i: u32) -> Option<&Node> {
    let count = groups_children(n)?.len();
    let editing = n.editing_children();
    let i = (i as usize).checked_sub(count - editing.len())?;
    editing.get(i).filter(|c| c.visible).map(Arc::as_ref)
}

/// The ancestors and target of a path through visible editing members.
fn visible_path<'a>(art: &'a Node, path: &[u32]) -> Option<(Vec<&'a Node>, &'a Node)> {
    if path.len() > MAX_PATH_DEPTH {
        return None;
    }
    let mut ancestors = Vec::with_capacity(path.len());
    let mut n = art;
    for &i in path {
        ancestors.push(n);
        n = visible_member(n, i)?;
    }
    Some((ancestors, n))
}

/// The object `path` names in symbol art `art`, if there is one.
pub fn part<'a>(art: &'a Node, path: &[u32]) -> Option<&'a Node> {
    if path.len() > MAX_PATH_DEPTH {
        return None;
    }
    path.iter().try_fold(art, |n, &i| groups_children(n)?.get(i as usize).map(|c| &**c))
}

/// Is the object at `path` in symbol art `art` one that Direct Selection reaches: neither it nor a
/// group or layer around it is hidden, locked or a template? The root's own visibility does not
/// count, since an instance draws the root of its art even when that is hidden ([`root_shown`]).
pub fn reachable_part(art: &Node, path: &[u32]) -> bool {
    let reached = |k: usize| part(art, &path[..k]).is_some_and(|n| (k == 0 || n.visible) && !n.locked && !n.is_template());
    (0..=path.len()).all(reached)
}

/// [`part`], to change (the nodes on the way are copied when shared).
pub(crate) fn part_mut<'a>(art: &'a mut Node, path: &[u32]) -> Option<&'a mut Node> {
    let Some((&i, rest)) = path.split_first() else { return Some(art) };
    if !matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return None;
    }
    let c = art.children_mut()?.get_mut(i as usize)?;
    part_mut(Arc::make_mut(c), rest)
}

/// Put `overrides` on symbol art `art`; an override naming no object of it is left out.
pub fn apply(art: &mut Node, overrides: &[SymbolOverride]) {
    apply_with_plate_paints(art, overrides, &[], &[]);
}

/// How far symbol art `art` with `overrides` on it ([`apply`]) and placed by `xf` reaches past its
/// box, where `reach` measures how far an object reaches past the box of each object in a list, the
/// farthest of them. The reach is measured past what the box of an instance holds: the art as the
/// symbol has it, with the strokes and fills that the overrides paint farther ([`boxed_art`]). An
/// instance's box leaves out the hidden members of the art, which can lie past everything that is
/// drawn, so the reach is also measured without them, and the farthest counts: a hidden object's
/// effects still give room, and a hidden object does not take in the reach of a visible one. The two
/// copies that are compared lose the same members, so a clip group that only one of them draws stays
/// in both. Art whose overrides are all in the box is measured past its own box alone, and so is art
/// with overrides that change only opacities and blend modes, which change no box.
pub fn reach_past_art(art: &Node, overrides: &[SymbolOverride], xf: Affine, reach: impl Fn(&Node, &[&Node]) -> f64) -> f64 {
    let place = |mut art: Node| {
        art.transform(xf, false);
        art
    };
    let mut changed = art.clone();
    apply(&mut changed, overrides);
    let changed = place(changed);
    let Some(boxed) = boxed_art(art, overrides).map(place) else {
        let drawn = crate::symbols::pruned_drawn_art(&changed).map_or(0.0, |drawn| reach(&drawn, &[&drawn]));
        return drawn.max(reach(&changed, &[&changed]));
    };
    let alike = crate::symbols::pruned_alike([&changed, &boxed]).map_or(0.0, |[changed, boxed]| reach(&changed, &[&boxed]));
    alike.max(reach(&changed, &[&boxed]))
}

/// Symbol art `art` with only the paint overrides that the box of an instance with `overrides` holds
/// ([`groups_shown_by_paint`], [`parts_widened_by_paint`]): those of groups and layers, and those that
/// paint another object farther than its own paints do ([`SymbolOverride::paints_farther`]). An
/// instance's box holds the other objects as the symbol paints them, and leaves out a stroke that an
/// override gives a symbol instance in the art. `None` when all the paint overrides are in the box.
fn boxed_art(art: &Node, overrides: &[SymbolOverride]) -> Option<Node> {
    let mut objects: BTreeMap<&[u32], Vec<&SymbolOverride>> = BTreeMap::new();
    for o in overrides.iter().filter(|o| o.paints() && part(art, &o.path).is_some()) {
        objects.entry(&o.path).or_default().push(o);
    }
    let count = objects.len();
    objects.retain(|path, own| part(art, path).is_some_and(|n| groups_children(n).is_some() || own.iter().any(|o| o.paints_farther(n))));
    if objects.len() == count {
        return None;
    }
    let mut boxed = art.clone();
    for (path, own) in objects {
        if let Some(n) = part_mut(&mut boxed, path) {
            own.into_iter().for_each(|o| o.apply(n, None, None));
        }
    }
    Some(boxed)
}

/// [`reach_past_art`] for an instance that scales the strokes of the art by `strokes`
/// ([`Node::art_stroke_scale`]). The box of an instance that scales them is that of the art with the
/// overrides and the scaled strokes, so the reach is measured past that box alone.
pub fn reach_past_scaled_art(art: &Node, overrides: &[SymbolOverride], strokes: f64, xf: Affine, reach: impl Fn(&Node, &[&Node]) -> f64) -> f64 {
    if strokes == 1.0 {
        return reach_past_art(art, overrides, xf, reach);
    }
    reach_past_art(&art_to_measure(art, overrides, strokes), &[], xf, reach)
}

/// A copy of each object of symbol art `art` that `overrides` changes, with that change.
pub fn changed_parts<'a>(art: &'a Node, overrides: &'a [SymbolOverride]) -> impl Iterator<Item = Node> + 'a {
    overrides.iter().filter_map(|o| {
        let mut n = part(art, &o.path)?.clone();
        o.apply(&mut n, None, None);
        Some(n)
    })
}

/// A copy of each object of type in symbol art `art` that passes `wanted` and that `overrides` give a
/// fill or stroke, with all the paints they give it.
pub(crate) fn painted_type<'a>(art: &'a Node, overrides: &'a [SymbolOverride], wanted: fn(&Node) -> bool) -> impl Iterator<Item = Node> + 'a {
    let mut objects: BTreeMap<&[u32], Vec<&SymbolOverride>> = BTreeMap::new();
    for o in overrides.iter().filter(|o| o.paints()) {
        objects.entry(&o.path).or_default().push(o);
    }
    objects.into_iter().filter_map(move |(path, own)| {
        let mut n = part(art, path).filter(|n| matches!(n.kind, NodeKind::Text(_)) && wanted(n))?.clone();
        own.into_iter().for_each(|o| o.apply(&mut n, None, None));
        Some(n)
    })
}

/// The path from the root of `art` to the group whose drawing an override of the object at `path`
/// can turn on: the outermost clip group or clip layer on the way to it, or the object itself when it
/// is a group or layer without a clipping path. `None` for other objects, under a hidden object
/// and when `path` names no object.
fn turned_on_by<'a>(art: &Node, path: &'a [u32]) -> Option<&'a [u32]> {
    let (ancestors, n) = visible_path(art, path)?;
    if let Some(at) = ancestors.iter().position(|n| n.clips()) {
        return Some(&path[..at]);
    }
    groups_children(n).is_some().then_some(path)
}

/// The groups and layers of symbol art `art` that draw only with the paint overrides of instance
/// `inst`, with the overrides on them and their strokes at the weights in the art: clip groups and
/// clip layers left without art to show ([`Node::is_clip_without_art`]) until an override paints
/// their clipping path, and groups and layers whose own appearance an override paints, which then
/// paints along their members. `is_empty_clip` tells whether the clip group or clip layer at a path in
/// `art` is one without art to show. `reserve` sets work aside for each group, as the art has it,
/// before it is copied. `None` when `reserve` gives `None`: the work ran out. `may_copy` is asked
/// before each group in them that has hidden members is copied without them
/// ([`crate::symbols::without_undrawn_members`]).
pub(crate) fn groups_shown_by_paint(
    art: &Node,
    inst: &Node,
    is_empty_clip: impl Fn(&[u32], &Node) -> bool,
    reserve: impl Fn(&Node) -> Option<()>,
    may_copy: &dyn Fn() -> bool,
) -> Option<Vec<Node>> {
    let mut groups: BTreeMap<&[u32], Vec<&SymbolOverride>> = BTreeMap::new();
    for o in inst.extras().symbol_overrides.iter().filter(|o| o.paints()) {
        if let Some(at) = turned_on_by(art, &o.path) {
            groups.entry(at).or_default().push(o);
        }
    }
    let mut shown = Vec::new();
    for (at, overrides) in groups {
        let Some(source) = part(art, at) else { continue };
        // Overrides that only take paint away show nothing.
        let adds_paint = |o: &&SymbolOverride| [&o.fill, &o.stroke].into_iter().flatten().any(|p| !p.is_none());
        if !overrides.iter().any(adds_paint) {
            continue;
        }
        let paints_already = if source.clips() { !is_empty_clip(at, source) } else { source.appearance.paints_members() };
        if paints_already {
            continue;
        }
        reserve(source)?;
        let mut n = source.clone();
        for o in overrides {
            if let Some(changed) = part_mut(&mut n, &o.path[at.len()..]) {
                o.apply(changed, None, None);
            }
        }
        let paints = if source.clips() { !n.is_clip_without_art() } else { n.appearance.paints_members() };
        if paints {
            // The group's own paint draws along the clipping frames in it.
            shown.push(crate::symbols::without_undrawn_members([&n], true, may_copy).map_or(n, |[pruned]| pruned));
        }
    }
    Some(shown)
}

/// The path from the root of `art` to the object that paint on the object at `path` draws past the
/// symbol's own art: the object itself, or for a clipping path, or a piece of one, that clipping path,
/// whose strokes are drawn past the region it clips to. `None` for the other objects of a clip group
/// or clip layer, whose art is cut to that region, for a clip group or clip layer itself, under a
/// hidden object or construction member, and when `path` names no object.
fn widened_by<'a>(art: &Node, path: &'a [u32]) -> Option<&'a [u32]> {
    let (ancestors, target) = visible_path(art, path)?;
    for (at, n) in ancestors.into_iter().enumerate() {
        if n.clips() {
            let clip = u32::try_from(n.clipping_path_index()?).ok()?;
            return (path[at] == clip && visible_member(n, clip)?.strokes_past_clip()).then_some(&path[..=at]);
        }
    }
    (!target.clips()).then_some(path)
}

type ContainerPaint<'a> = (&'a Node, &'a Shared<Appearance>);

struct ContainerPaints<'a> {
    overrides: BTreeMap<&'a [u32], Vec<&'a SymbolOverride>>,
    painted: BTreeMap<&'a [u32], Shared<Appearance>>,
}

impl<'a> ContainerPaints<'a> {
    fn new(overrides: &'a [SymbolOverride]) -> Self {
        let mut by_path: BTreeMap<&[u32], Vec<&SymbolOverride>> = BTreeMap::new();
        for o in overrides.iter().filter(|o| o.paints()) {
            by_path.entry(&o.path).or_default().push(o);
        }
        Self { overrides: by_path, painted: BTreeMap::new() }
    }

    /// The containers along a branch and the appearances with which they paint it.
    fn on_path<'b>(
        &'b mut self,
        ancestors: &'b [&'b Node],
        path: &'b [u32],
        reserve: &impl Fn(&Node) -> Option<()>,
    ) -> Option<impl DoubleEndedIterator<Item = ContainerPaint<'b>> + Clone> {
        for (at, &n) in ancestors.iter().enumerate() {
            if n.clips() {
                continue;
            }
            if let Some((&at, overrides)) = self.overrides.get_key_value(&path[..at])
                && let std::collections::btree_map::Entry::Vacant(entry) = self.painted.entry(at)
            {
                let mut shell = Node::group(n.id, vec![]);
                reserve(&shell)?;
                shell.appearance = n.appearance.clone();
                for o in overrides {
                    o.apply(&mut shell, None, None);
                }
                entry.insert(shell.appearance);
            }
        }
        let painted = &self.painted;
        Some(ancestors.iter().enumerate().map(move |(at, &n)| (n, painted.get(&path[..at]).unwrap_or(&n.appearance))))
    }
}

/// The total reach of the container paint along a branch.
fn container_reach<'a>(containers: impl Iterator<Item = ContainerPaint<'a>>) -> f64 {
    containers.filter(|(n, _)| !n.clips()).map(|(_, appearance)| appearance.outset()).sum()
}

/// Keep the containers that paint the branch and the boundaries where their paint follows a
/// member's visual box. Reserve work for each shell before attaching the branch.
fn wrapped_part<'a>(
    mut part: Node,
    containers: impl DoubleEndedIterator<Item = ContainerPaint<'a>>,
    reserve: &impl Fn(&Node) -> Option<()>,
) -> Option<Node> {
    for (n, appearance) in containers.rev() {
        let clip = n.clips();
        let compound = n.is_compound_shape();
        if !clip && !compound && appearance.outset() == 0.0 {
            continue;
        }
        let mut shell = Node::new(n.id, NodeKind::Group { children: vec![], clip });
        if compound {
            shell.extras_mut().compound_shape = true;
        }
        reserve(&shell)?;
        if !clip {
            shell.appearance = appearance.clone();
        }
        shell.children_mut()?.push(Arc::new(part));
        part = shell;
    }
    Some(part)
}

/// The objects of symbol art `art` that draw without the paint overrides of instance `inst` and paint
/// farther past their shapes with them, with the overrides on them and their strokes at the weights in
/// the art: an object without a stroke that an override strokes, for one. The parts include their
/// painting containers. The groups of [`groups_shown_by_paint`] are left out, unless a container
/// paints around them. `is_empty_clip` and `reserve` are as there. `None` when `reserve` gives `None`.
pub(crate) fn parts_widened_by_paint(
    art: &Node,
    inst: &Node,
    is_empty_clip: impl Fn(&[u32], &Node) -> bool,
    reserve: impl Fn(&Node) -> Option<()>,
) -> Option<Vec<Node>> {
    let mut painted = ContainerPaints::new(&inst.extras().symbol_overrides);
    let mut parts: BTreeMap<&[u32], Vec<&SymbolOverride>> = BTreeMap::new();
    for o in inst.extras().symbol_overrides.iter().filter(|o| o.paints()) {
        if let Some(at) = widened_by(art, &o.path) {
            parts.entry(at).or_default().push(o);
        }
    }
    let mut widened = Vec::new();
    for (at, overrides) in parts {
        let Some((ancestors, source)) = visible_path(art, at) else { continue };
        if !overrides.iter().any(|o| part(source, &o.path[at.len()..]).is_some_and(|n| o.paints_farther(n))) {
            continue;
        }
        let clip = at.split_last().and_then(|(_, holder)| Some((holder, part(art, holder).filter(|n| n.clips())?)));
        let shown_by_paint = match clip {
            Some((at, clip)) => is_empty_clip(at, clip),
            None => groups_children(source).is_some() && !source.appearance.paints_members(),
        };
        let containers = painted.on_path(&ancestors, at, &reserve)?;
        let own = container_reach(containers.clone());
        if shown_by_paint && own == 0.0 {
            continue;
        }
        reserve(source)?;
        let mut n = source.clone();
        // An instance draws the root of its art even when that is hidden.
        n.visible = true;
        for o in overrides {
            if let Some(changed) = part_mut(&mut n, &o.path[at.len()..]) {
                o.apply(changed, None, None);
            }
        }
        let n = crate::symbols::without_hidden_members(&n, true).unwrap_or(n);
        widened.push(if own > 0.0 { wrapped_part(n, containers, &reserve)? } else { n });
    }
    Some(widened)
}

/// The farthest the characters of the type in symbol art can paint past their glyphs once an override
/// strokes them with a solid paint.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TypeReach {
    /// [`crate::TextObject::char_paint_outset_turned`].
    outset: f64,
    /// [`crate::TextObject::char_paint_radius`].
    radius: f64,
    /// The most the type is stretched, at least 1: contour distances grow with it.
    stretch: f64,
}

impl TypeReach {
    /// The reach of the type in `art`, the largest of each kind.
    pub(crate) fn of(art: &Node) -> Self {
        let stroked = SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() };
        let mut most = TypeReach { stretch: 1.0, ..Default::default() };
        art.walk(&mut |n| {
            if !matches!(n.kind, NodeKind::Text(_)) {
                return;
            }
            let mut n = n.clone();
            stroked.apply(&mut n, None, None);
            if let NodeKind::Text(t) = &n.kind {
                most.outset = most.outset.max(t.char_paint_outset_turned());
                most.radius = most.radius.max(t.char_paint_radius(n.projection().as_ref()));
                most.stretch = most.stretch.max(crate::image_quad::max_stretch(t.xf));
            }
        });
        most
    }
}

/// The farthest the paint overrides of instance `inst` can paint past the shapes of symbol art
/// `art`: with strokes and fills, and with the characters of its type, which stretch with the art
/// ([`crate::live::max_char_reach`]). `typed` is the reach of the type in the art. The paint of groups
/// goes round the paint of their members, so their reaches add up. The third number is the weight of
/// the widest brushed stroke that they paint, 0 without one. The last number is the reach of the
/// groups that the overrides paint, which adds to that of the groups in the art.
pub(crate) fn overridden_reach(art: &Node, inst: &Node, typed: TypeReach) -> (f64, f64, f64, f64) {
    let (mut groups, mut objects, mut characters, mut brush) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    for o in inst.extras().symbol_overrides.iter().filter(|o| o.paints()) {
        let Some((_, source)) = visible_path(art, &o.path) else { continue };
        if matches!(source.kind, NodeKind::Text(_)) {
            let contour = [&o.fill, &o.stroke].into_iter().flatten().map(Paint::contour_outset).fold(0.0, f64::max);
            // A contour distance reaches √2 times as far along a diagonal.
            let contour = contour * std::f64::consts::SQRT_2 * typed.stretch;
            objects = objects.max(typed.outset + contour);
            characters = characters.max(typed.radius + contour);
            continue;
        }
        let painted = o.painted(source);
        let own = painted.appearance.outset();
        if let Some(s) = painted.appearance.stroke().filter(|s| s.visible && s.brush.is_some()) {
            brush = brush.max(s.brush_weight());
        }
        if groups_children(source).is_some() {
            groups += own;
        } else {
            objects = objects.max(own);
        }
    }
    (groups + objects, characters, brush, groups)
}

/// The part of a paint that can change the box of an object painted with it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PaintExtent {
    None,
    Solid,
    /// The contour's extent and whether the gradient draws color for mapped symbol art.
    Gradient {
        outset_bits: u64,
        sharp: bool,
        draws_color: bool,
    },
    /// The pattern's name: 9-slice guides place an object whose pattern draws symbol art in one piece.
    Pattern(String),
}

impl PaintExtent {
    /// The [`PaintExtent`] of `paint`.
    pub(crate) fn of(paint: &Paint) -> Self {
        match paint {
            Paint::None => PaintExtent::None,
            Paint::Solid { .. } => PaintExtent::Solid,
            Paint::Gradient(_) => {
                let (outset, sharp) = paint.contour().map_or((0.0, false), |contour| (contour.outset(), contour.is_sharp()));
                PaintExtent::Gradient { outset_bits: outset.to_bits(), sharp, draws_color: crate::coverage::draws_color(paint) }
            }
            Paint::Pattern { pattern, .. } => PaintExtent::Pattern(pattern.clone()),
        }
    }
}

/// What decides which objects [`groups_shown_by_paint`] and [`parts_widened_by_paint`] give for
/// `overrides`, how far they paint and how 9-slice guides place them: for each override of a fill or
/// a stroke, its path and the [`PaintExtent`] of each of the two paints.
pub(crate) type PaintKey = Vec<(Vec<u32>, [Option<PaintExtent>; 2])>;

/// The [`PaintKey`] of `overrides`.
pub(crate) fn paint_key(overrides: &[SymbolOverride]) -> PaintKey {
    let extent = |p: &Option<Paint>| p.as_ref().map(PaintExtent::of);
    overrides.iter().filter(|o| o.paints()).map(|o| (o.path.clone(), [extent(&o.fill), extent(&o.stroke)])).collect()
}

/// The opacity of the root of symbol art `art` in an instance with `overrides`, without a copy of the art.
pub fn root_opacity(art: &Node, overrides: &[SymbolOverride]) -> f32 {
    // As in [`opacity_switches`], the last override counts, and a tint changes no opacity.
    let mut set = overrides.iter().rev().filter(|o| o.path.is_empty() && o.tint.is_none());
    set.find_map(|o| o.opacity.filter(|v| v.is_finite())).map_or(art.opacity, |v| v.clamp(0.0, 1.0))
}

/// The objects of symbol art `art` that `overrides` show or hide by their opacity, by path and in the
/// order of the paths: each one at 0% opacity in the art that gets more, with `true`, and each one with
/// more that gets 0%, with `false`.
pub fn opacity_switches(art: &Node, overrides: &[SymbolOverride]) -> Vec<(Vec<u32>, bool)> {
    // The last override of an object counts, and a tint changes no opacity ([`SymbolOverride::apply`]).
    let set = overrides.iter().filter(|o| o.tint.is_none());
    let last: BTreeMap<&[u32], f32> = set.filter_map(|o| Some((o.path.as_slice(), o.opacity.filter(|v| v.is_finite())?))).collect();
    let switched = last.into_iter().filter_map(|(path, opacity)| {
        let shown = opacity > 0.0;
        let stored = part(art, path)?.opacity > 0.0;
        (shown != stored).then(|| (path.to_vec(), shown))
    });
    switched.collect()
}

/// The objects at 0% opacity in symbol art `art` that `overrides` show, by their opacity. Those in a
/// group that stays or gets transparent are left out.
pub fn revealed_parts<'a>(art: &'a Node, overrides: &[SymbolOverride]) -> Vec<&'a Node> {
    let switched: BTreeMap<_, _> = opacity_switches(art, overrides).into_iter().collect();
    let shows = |path: &[u32]| switched.get(path).copied().unwrap_or_else(|| part(art, path).is_some_and(|n| n.opacity > 0.0));
    let revealed = switched.iter().filter(|(path, shown)| **shown && (0..path.len()).all(|end| shows(&path[..end])));
    revealed.filter_map(|(path, _)| part(art, path)).collect()
}

/// What tells the overrides of two instances apart when the reach of the effects in their art is
/// kept ([`crate::SymbolBoxes::effects_reach`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ReachPaints {
    /// What in the overridden paints can change a box.
    Extents(PaintKey),
    /// Every value the overrides hold, colors and opacities included.
    Values(String),
}

impl ReachPaints {
    /// The key of `overrides`: every value in them when `by_value` is true.
    pub(crate) fn of(overrides: &[SymbolOverride], by_value: bool) -> Self {
        if by_value && !overrides.is_empty() { ReachPaints::Values(format!("{overrides:?}")) } else { ReachPaints::Extents(paint_key(overrides)) }
    }
}

fn apply_with_plate_paints(art: &mut Node, overrides: &[SymbolOverride], plate_fills: &[Option<Paint>], plate_strokes: &[Option<Paint>]) {
    fn plate(paints: &[Option<Paint>], i: usize) -> Option<&Paint> {
        paints.get(i)?.as_ref()
    }
    let named = || overrides.iter().enumerate().filter(|(_, o)| o.path.len() <= MAX_PATH_DEPTH);
    let mut tinted: Vec<&[u32]> = overrides.iter().filter(|o| o.tint.is_some()).map(|o| o.path.as_slice()).collect();
    tinted.sort_unstable();
    for (i, o) in named().filter(|(_, o)| o.tint.is_some()) {
        if let Some(n) = part_mut(art, &o.path) {
            // The paths past the object's own come right after it in order.
            let past = tinted.partition_point(|path| *path <= o.path.as_slice());
            let kept: Vec<&[u32]> = tinted[past..].iter().map_while(|path| path.strip_prefix(o.path.as_slice())).collect();
            o.apply_tint(n, plate(plate_fills, i), &kept);
        }
    }
    for (i, o) in named().filter(|(_, o)| o.tint.is_none()) {
        if let Some(n) = part_mut(art, &o.path) {
            o.apply(n, plate(plate_fills, i), plate(plate_strokes, i));
        }
    }
}

/// Give `look` each tint among `overrides` with a copy of the object of symbol art `art` that it is on.
/// The copy shows only the paints that the tint mixes with: a fill or stroke that another override
/// replaces has no paint, and the objects in it that have a tint of their own are hidden.
pub fn each_tint(art: &Node, overrides: &[SymbolOverride], look: &mut dyn FnMut(&SymbolOverride, &Node)) {
    let named = || overrides.iter().filter(|o| o.path.len() <= MAX_PATH_DEPTH);
    // The objects in an object come before it, so they are hidden when it is looked at.
    let mut tints: Vec<&SymbolOverride> = named().filter(|o| o.tint.is_some()).collect();
    if tints.is_empty() {
        return;
    }
    tints.sort_by(|a, b| b.path.cmp(&a.path));
    let mut art = art.clone();
    for o in named().filter(|o| o.paints()) {
        if let Some(n) = part_mut(&mut art, &o.path) {
            let cleared = |paint: &Option<Paint>| paint.as_ref().map(|_| Paint::None);
            let clears = SymbolOverride { fill: cleared(&o.fill), stroke: cleared(&o.stroke), ..Default::default() };
            clears.apply(n, None, None);
        }
    }
    for same in tints.chunk_by(|a, b| a.path == b.path) {
        if let Some(n) = part_mut(&mut art, &same[0].path) {
            same.iter().for_each(|o| look(o, n));
            n.visible = false;
        }
    }
}

/// The overrides of an instance follow its symbol's art when the art of `inst`, a nested instance at
/// `path` in it, takes the place of `inst`, as Delete Symbol and Expand place it. A fill of that
/// nested instance stained its art, so it becomes a tint of the art, and a fill that stained nothing
/// and a stroke go: on the art they would paint its top fill and stroke. A tint around the nested
/// instance reached only the instance's own fill, so art that fill did not stain is kept out of it
/// ([`SymbolOverride::keeps_tint_out`]), also once a fill that `overrides` gave the instance is cleared.
pub fn follow_expanded(overrides: &mut Vec<SymbolOverride>, path: &[u32], inst: &Node) {
    let holds = |o: &&SymbolOverride| o.tint.is_some() && o.path.len() < path.len() && path.starts_with(&o.path);
    // An object's own tint counts before the one that only keeps it out of the tint around it.
    let around = overrides.iter().filter(holds).max_by_key(|o| (o.path.len(), !o.keeps_tint_out())).cloned();
    if around.is_none() && !overrides.iter().any(|o| o.path == path && (o.fill.is_some() || o.stroke.is_some())) {
        return;
    }
    let own_fill = overrides.iter().any(|o| o.path == path && o.fill.is_some() && !o.tint_inherited);
    let mut shown = inst.clone();
    if let Some(around) = &around {
        around.apply_tint(&mut shown, None, &[]);
    }
    // A Repeater color replaces the paints of the art, stained or not.
    let stained = |n: &Node| stain(n).filter(|_| inst.extras().repeater_color.is_none());
    let left_out = around.is_some() && stained(&shown).is_none();
    for o in overrides.iter_mut().filter(|o| o.path == path) {
        o.apply(&mut shown, None, None);
        (o.fill, o.stroke, o.tint, o.tint_inherited) = (None, None, None, false);
    }
    overrides.retain(|o| !o.is_empty());
    let tint = |fill, amount, tint_inherited| SymbolOverride {
        path: path.to_vec(),
        fill: Some(fill),
        tint: Some(amount),
        tint_inherited,
        ..Default::default()
    };
    if left_out {
        overrides.push(tint(Paint::None, 0.0, true));
    }
    let (fill, amount) = match stained(&shown) {
        Some((_, amount)) => (shown.appearance.fill_paint(), amount),
        // A fill of its own took the stain off.
        None if around.is_some() && !left_out => (Paint::None, 0.0),
        None => return,
    };
    // A tint of 0 keeps art out of the tint around it, and gives nothing to art inside it.
    let tint_inherited = !own_fill && amount > 0.0 && around.is_some_and(|o| o.tint.is_some_and(|t| t > 0.0));
    overrides.push(tint(fill, amount, tint_inherited));
}

/// Symbol art `art` as every instance draws it: its root is visible, whatever the root's own
/// visibility, and the objects inside keep theirs. Art whose root is visible is shared.
pub fn root_shown(art: &Arc<Node>) -> Arc<Node> {
    if art.visible {
        return art.clone();
    }
    let mut a = Node::clone(art);
    a.visible = true;
    Arc::new(a)
}

/// Symbol art `art` as instance `inst` shows it: a copy with a visible root ([`root_shown`]), the
/// instance's overrides applied and its strokes scaled by the instance's
/// [`Node::art_stroke_scale`]. Character strokes are left alone because they already scale with
/// the instance's transform. In the images that Transform effects place of `inst`, the objects in the
/// copy that can place images of their own count those around the instance.
pub fn dynamic_art(art: &Node, inst: &Node) -> Node {
    let mut a = art.clone();
    a.visible = true;
    let extras = inst.extras();
    apply_with_plate_paints(
        &mut a,
        &extras.symbol_overrides,
        extras.plate_override_fills.as_deref().unwrap_or_default(),
        extras.plate_override_strokes.as_deref().unwrap_or_default(),
    );
    let k = inst.art_stroke_scale();
    if k != 1.0 {
        scale_strokes_in(&mut a, k, MaskScope::default());
    }
    count_images_around(&mut a, inst);
    a
}

/// The marks of `n` ([`ImageMarks`]) when it is in images that Transform effects place.
fn images_around(n: &Node) -> Option<&ImageMarks> {
    n.extras().image_marks.as_deref().filter(|marks| marks.images > 0)
}

/// Count the images around `shown_by` for the objects of `art` that can place images of their own.
/// `art` is a copy of the art that `shown_by` shows: that of a symbol for an instance or for type with an
/// inline graphic, or that of the file for a placed document. Without such images, or such objects, `art`
/// stays as it is.
pub fn count_images_around(art: &mut Node, shown_by: &Node) {
    if let Some(around) = images_around(shown_by).filter(|_| holds_image_places(art)) {
        count_images_in(art, around);
    }
}

/// A copy of `art`, the art of an inline graphic of type `n` or of the file that placed document `n` shows,
/// whose objects count the images around `n` ([`count_images_around`]). `None` when there is nothing to
/// count: `n` can then share the art.
pub fn shared_art_in_images(art: &Node, n: &Node) -> Option<Node> {
    let around = images_around(n).filter(|_| holds_image_places(art))?;
    let mut counted = art.clone();
    count_images_in(&mut counted, around);
    Some(counted)
}

/// Count passes that redraw an image without adding another image level.
pub fn count_image_passes(art: &mut Arc<Node>, passes: usize) {
    if passes > 1 && holds_image_places(art) {
        count_images_in(Arc::make_mut(art), &ImageMarks { draws: passes, ..Default::default() });
    }
}

/// Whether `inst` is in images that Transform effects place and either `art` can place images of its
/// own or the instance has a fill or stroke Rasterize effect to pass on. Those effects also use the instance's
/// image counts when attached to paths. Instances with different image counts cannot share the art
/// or its bounds.
pub fn counts_images(art: &Node, inst: &Node) -> bool {
    counts_images_when(inst, || holds_image_places(art))
}

/// [`counts_images`] of art for which `places` returns [`holds_image_places`]. `places` runs only when
/// images are around `inst` and its own fill and stroke pass on no Rasterize effect.
pub fn counts_images_when(inst: &Node, places: impl FnOnce() -> bool) -> bool {
    images_around(inst).is_some() && (has_instance_row_rasterize(inst) || places())
}

/// Does the topmost fill or topmost stroke of `inst` have a visible Rasterize effect to pass on to its art?
/// Each of those rows must be visible and have opacity above zero to pass on its effects.
fn has_instance_row_rasterize(inst: &Node) -> bool {
    inst.appearance.fill().is_some_and(|f| f.visible && f.opacity > 0.0 && has_rasterize(&f.effects))
        || inst.appearance.stroke().is_some_and(|s| s.visible && s.opacity > 0.0 && has_rasterize(&s.effects))
}

/// A list needs a visible Rasterize effect to place images.
fn has_rasterize(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id == RASTERIZE)
}

/// Can `n` place images through its instance art, the art of its inline graphics or placed file, or a visible Rasterize
/// effect on the object, on any fill or stroke, or on the painted frame or path of type
/// ([`Node::type_path_shape`])?
fn places_images(n: &Node) -> bool {
    places_own_images(n)
        || match &n.kind {
            NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => true,
            NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
            _ => false,
        }
}

/// [`places_images`] without the symbol art and the placed file that `n` shows.
fn places_own_images(n: &Node) -> bool {
    let rasterizes = |a: &Appearance| has_rasterize(&a.effects) || a.items.iter().any(|item| has_rasterize(item.effects()));
    // Type in perspective draws no frame.
    let frame = || match &n.kind {
        NodeKind::Text(t) if n.extras().perspective.is_none() => t.type_path_appearance(),
        _ => None,
    };
    rasterizes(&n.appearance) || frame().is_some_and(rasterizes)
}

/// Does `n` hold an object that can place images of its own, in it or in the opacity masks in it: one
/// with a visible Rasterize effect, a symbol instance, a placed document, or type with an inline graphic?
pub fn holds_image_places(n: &Node) -> bool {
    places_images(n)
        || n.extras().mask.as_ref().is_some_and(|m| holds_image_places(&m.art))
        || n.children().is_some_and(|ch| ch.iter().any(|c| holds_image_places(c)))
}

/// [`holds_image_places`] of `art`, whose symbols are those of `doc`: an instance or an inline graphic
/// counts only when its symbol's art holds such an object. A placed document always counts, as its file
/// can be unread.
pub(crate) fn shows_image_places(doc: &Document, art: &Node) -> bool {
    let symbols = doc.symbol_boxes();
    let mut seen = HashSet::new();
    let mut left = vec![art];
    while let Some(art) = left.pop() {
        let mut found = false;
        walk_with_masks(art, &mut |n| found |= places_own_images(n) || matches!(n.kind, NodeKind::PlacedDocument(_)));
        if found {
            return true;
        }
        shown_symbols(art, &mut |name| {
            if seen.insert(name) {
                left.extend(symbols.symbol(name).map(|s| &*s.art));
            }
        });
    }
    false
}

/// Count the images around a symbol instance, a placed document or type with an inline graphic for an
/// object in the art that it shows.
pub fn add_instance_image_marks(n: &mut Node, around: &ImageMarks) {
    let mut extras = n.extras_mut();
    let marks = extras.image_marks.get_or_insert_default();
    marks.draws = marks.draws.max(1).saturating_mul(around.draws.max(1));
    marks.images = marks.images.saturating_add(around.images);
    marks.symbol_images = marks.symbol_images.saturating_add(around.images);
}

/// Add the images of `around` to the marks of each object under `n` that [`places_images`].
fn count_images_in(n: &mut Node, around: &ImageMarks) {
    if places_images(n) {
        add_instance_image_marks(n, around);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        count_images_in(Arc::make_mut(&mut mask.art), around);
    }
    for c in n.children_mut().into_iter().flatten() {
        count_images_in(Arc::make_mut(c), around);
    }
}

/// Whether instance `inst` draws its symbol's art with its strokes scaled
/// ([`Node::art_stroke_scale`] other than 1), so that it cannot share the art as the symbol has it.
pub fn scales_art_strokes(inst: &Node) -> bool {
    inst.art_stroke_scale() != 1.0
}

/// Symbol art `art` with `overrides` on it and its strokes then scaled by `k`, as an instance with
/// those overrides and that [`Node::art_stroke_scale`] shows it, to measure how far its effects
/// reach. The art itself without overrides at a scale of 1.
pub fn art_to_measure<'a>(art: &'a Node, overrides: &[SymbolOverride], k: f64) -> std::borrow::Cow<'a, Node> {
    let mut shown = std::borrow::Cow::Borrowed(art);
    if !overrides.is_empty() {
        apply(shown.to_mut(), overrides);
    }
    if k != 1.0 {
        scale_strokes_in(shown.to_mut(), k, MaskScope::default());
    }
    shown
}

/// Multiply the stroke weights and dash lengths of `n` and of every object in it by `k`, including
/// type path paint and the art of the opacity masks that the instance's transform moves with their
/// objects ([`MaskScope::moves`]); an unlinked mask keeps its place and its weights. Leave character
/// strokes alone because they already scale with the instance's transform. The instances in it
/// multiply their own [`Node::art_stroke_scale`] by `k`. `n` is in the scope `outer`.
fn scale_strokes_in(n: &mut Node, k: f64, outer: MaskScope) {
    let scope = outer.at(n);
    n.appearance.scale_strokes(k);
    n.scale_art_strokes(k);
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(ap) = t.type_path_paint.as_deref_mut()
    {
        ap.scale_strokes(k);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()).filter(|mask| scope.moves(mask)) {
        scale_strokes_in(Arc::make_mut(&mut mask.art), k, scope.mask_art());
    }
    for c in n.children_mut().into_iter().flatten() {
        scale_strokes_in(Arc::make_mut(c), k, scope);
    }
}

thread_local! {
    static TRACK_INKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Retain the source inks of generated paints during `run`, including stains, mesh patches,
/// brush colorization and geometry baking. Attribution travels with each appearance paint, is not saved,
/// and does not change its color or swatch link. Nested scopes and unwinding restore the caller.
pub fn with_source_inks<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            TRACK_INKS.with(|slot| slot.set(self.0));
        }
    }
    let _restore = Restore(TRACK_INKS.with(|slot| slot.replace(true)));
    run()
}

/// Whether [`with_source_inks`] runs.
pub(crate) fn tracks_source_inks() -> bool {
    TRACK_INKS.with(std::cell::Cell::get)
}

/// Allocate attribution only in an export diagnostic scope. Generated copies can share it.
pub fn source_inks(make: impl FnOnce() -> Vec<(Color, Option<String>)>) -> crate::PaintSources {
    TRACK_INKS.with(std::cell::Cell::get).then(|| Arc::new(make()))
}

/// Sources for a solid paint while export diagnostics are active, retaining any earlier
/// attribution. Non-solid paints and ordinary drawing need no additional allocation.
pub fn paint_sources(paint: &Paint, sources: &crate::PaintSources) -> crate::PaintSources {
    if sources.is_some() {
        return sources.clone();
    }
    if TRACK_INKS.with(std::cell::Cell::get)
        && let Paint::Solid { color, swatch, .. } = paint
    {
        return Some(Arc::new(vec![(*color, swatch.clone())]));
    }
    None
}

fn mixed_sources(
    source: &Paint,
    sources: &crate::PaintSources,
    stain: &Paint,
    stain_sources: &crate::PaintSources,
    amount: f32,
) -> crate::PaintSources {
    if !TRACK_INKS.with(std::cell::Cell::get) {
        return None;
    }
    let inks = |paint: &Paint, sources: &crate::PaintSources| {
        sources.as_deref().cloned().unwrap_or_else(|| match paint {
            Paint::Solid { color, swatch, .. } => vec![(*color, swatch.clone())],
            _ => Vec::new(),
        })
    };
    let mut result = inks(stain, stain_sources);
    if amount < 1.0 {
        result.extend(inks(source, sources));
    }
    Some(Arc::new(result))
}

/// Mix every solid paint under `n`, and each point of its gradient meshes, towards `color` by
/// `amount` (0..1): the Symbol Stainer. At 0, the paints keep their swatch links.
pub fn tint_node(n: &mut Node, color: &Color, amount: f32) {
    tint_node_paint(n, &Paint::solid(*color), &None, amount, None, &[]);
}

/// Paint `paint` of a symbol's art under a stain of paint `stain` at `amount` (0..1), which also
/// decides the plates it prints on. A full stain replaces a solid paint with its own paint, swatch link
/// included, so the art prints in the inks of the stain. A partial one mixes the two in the model their
/// colors share, else in display RGB ([`crate::blend::lerp_paint`]). The mix keeps a swatch that both
/// link to and has no link otherwise, so it prints in process inks. Other paints stay as they are.
pub fn stained_paint(paint: &Paint, stain: &Paint, amount: f32) -> Paint {
    match (paint, stain) {
        (Paint::Solid { .. }, Paint::Solid { .. }) if amount >= 1.0 => stain.clone(),
        (Paint::Solid { .. }, Paint::Solid { .. }) => crate::blend::lerp_paint(paint, stain, amount),
        _ => paint.clone(),
    }
}

/// [`tint_node`] with the paint `stain`, whose inks are `stain_sources`. `plate_stain` is what the
/// kept source paints mix towards. Both mix as [`stained_paint`] does. The objects that `kept` names
/// by their paths of child indices from `n`, in order, keep their paints. An amount of 0 changes nothing.
fn tint_node_paint(n: &mut Node, stain: &Paint, stain_sources: &crate::PaintSources, amount: f32, plate_stain: Option<&Paint>, kept: &[&[u32]]) {
    if stain.color().is_none() || amount <= 0.0 {
        return;
    }
    let amount = amount.clamp(0.0, 1.0);
    let mix = |p: &mut Paint, sources: &mut crate::PaintSources| {
        if matches!(p, Paint::Solid { .. }) {
            *sources = mixed_sources(p, sources, stain, stain_sources, amount);
            *p = stained_paint(p, stain, amount);
        }
    };
    let mix_plate = |p: &mut Paint| {
        if let Some(stain) = plate_stain {
            *p = stained_paint(p, stain, amount);
        }
    };
    let mix_items = |items: &mut [AppearanceItem]| {
        for it in items {
            match it {
                AppearanceItem::Fill(f) => {
                    f.plate_source.as_deref_mut().into_iter().for_each(mix_plate);
                    mix(&mut f.paint, &mut f.source_inks);
                    // The paint of a mesh piece no longer has the inks of the corners.
                    f.mesh_inks = None;
                }
                AppearanceItem::Stroke(s) => {
                    s.plate_source.as_deref_mut().into_iter().for_each(mix_plate);
                    mix(&mut s.paint, &mut s.source_inks);
                }
            }
        }
    };
    mix_items(&mut n.appearance.items);
    n.extras_if_any().and_then(|extras| extras.plate_stain.as_deref_mut()).into_iter().for_each(mix_plate);
    match &mut n.kind {
        NodeKind::Text(t) => {
            t.type_path_paint.as_deref_mut().into_iter().for_each(|path| mix_items(&mut path.items));
            for r in &mut t.runs {
                mix(&mut r.style.fill, &mut r.style.fill_source_inks);
                mix(&mut r.style.stroke, &mut r.style.stroke_source_inks);
            }
        }
        NodeKind::Mesh(mesh) => {
            for p in &mut mesh.points {
                let (mut paint, mut sources) = (p.paint(), source_inks(|| p.inks()));
                mix(&mut paint, &mut sources);
                p.set_paint(&paint);
                p.source_inks = sources;
            }
        }
        _ => {}
    }
    if let Some(ch) = n.children_mut() {
        for (i, c) in (0_u32..).zip(ch.iter_mut()) {
            let from = kept.partition_point(|path| path.first() < Some(&i));
            let inside: Vec<&[u32]> = kept[from..].iter().map_while(|path| path.strip_prefix(&[i])).collect();
            if !inside.iter().any(|path| path.is_empty()) {
                tint_node_paint(Arc::make_mut(c), stain, stain_sources, amount, plate_stain, &inside);
            }
        }
    }
}

/// The stain instance `inst` puts on its symbol's art: its visible fill color and that fill's
/// opacity (how far the art mixes towards it). `None` for an unstained instance, including one
/// whose fill has an opacity of 0, so its art keeps its paints and their swatch links.
pub fn stain(inst: &Node) -> Option<(Color, f32)> {
    let f = inst.appearance.fill().filter(|f| f.visible && f.opacity > 0.0)?;
    Some((f.paint.color()?, f.opacity))
}

/// Whether an instance can change any of its definition's paints.
pub fn repaints(inst: &Node) -> bool {
    matches!(inst.kind, NodeKind::SymbolInstance { .. })
        && (inst.extras().symbol_overrides.iter().any(|o| o.fill.is_some() || o.stroke.is_some()) || stain(inst).is_some())
}

/// Whether `n` is an instance whose stain, or the tint of one of its changes, mixes with the paints of
/// its symbol's art and does not cover them. The mix is made of the art's own colors
/// ([`stained_paint`]), so a plate separates the art after it: the amounts of one ink in the two paints
/// do not give the amount in their mix. A partly opaque fill without a color counts too, because an
/// instance around `n` can give it one.
pub fn mixes_paints(n: &Node) -> bool {
    let partly = |amount: f32| amount > 0.0 && amount < 1.0;
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        && (n.appearance.fill().is_some_and(|f| f.visible && partly(f.opacity))
            || n.extras().symbol_overrides.iter().any(|o| o.tint.is_some_and(partly) && o.fill.as_ref().is_some_and(|p| p.color().is_some())))
}

/// Whether `n` is a blend whose steps can stain an instance in part: it holds an instance, and an
/// instance in it repaints its symbol or an object in it has a solid fill. A step that is a copy of an
/// instance takes the fill of the other key, with that fill's opacity.
pub fn blends_a_stain(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Blend { .. }) {
        return false;
    }
    let (mut instance, mut paint) = (false, false);
    n.walk(&mut |c| {
        instance |= matches!(c.kind, NodeKind::SymbolInstance { .. });
        paint |= repaints(c) || c.appearance.fill().is_some_and(|f| f.paint.color().is_some());
    });
    instance && paint
}

/// Keep the paints that symbol instance `n` gives its symbol's art before a separation plate
/// replaces them, for the brushed strokes and color glyphs in that art. In a blend (`blend_key`),
/// other objects keep their fill, which a step between one and an instance mixes into the
/// instance's stain.
pub fn keep_plate_paints(n: &mut Node, blend_key: bool) {
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    // A fill that is too faint to stain mixes too.
    if (instance || blend_key)
        && let Some(fill) = n.appearance.fill().filter(|f| f.paint.color().is_some())
    {
        n.extras_mut().plate_stain = Some(Box::new(fill.paint.clone()));
    }
    if !instance {
        return;
    }
    let mut extras = n.extras_mut();
    if extras.symbol_overrides.iter().any(|o| o.fill.is_some()) {
        let fills = extras.symbol_overrides.iter().map(|o| o.fill.clone()).collect();
        extras.plate_override_fills = Some(fills);
    }
    if extras.symbol_overrides.iter().any(|o| o.stroke.is_some()) {
        let strokes = extras.symbol_overrides.iter().map(|o| o.stroke.clone()).collect();
        extras.plate_override_strokes = Some(strokes);
    }
    // A sampled symbol left in place keeps its Repeater color for the brushed strokes of its art.
    if let Some(color) = extras.repeater_color.clone() {
        extras.plate_repeater_color = Some(color);
    }
}

/// Whether this instance kept source paints for separation.
pub fn keeps_plate_paints(n: &Node) -> bool {
    let extras = n.extras();
    extras.plate_stain.is_some()
        || extras.plate_override_fills.is_some()
        || extras.plate_override_strokes.is_some()
        || extras.plate_repeater_color.is_some()
}

/// Instance `n` with the fill and stroke overrides and Repeater color restored from
/// [`keep_plate_paints`]. Restore the source stain only if the visible fill has its own color.
/// A blend step can carry a kept stain alongside a gradient fill, which does not stain the art.
pub fn with_kept_paints(n: &Node) -> Node {
    let mut own = n.clone();
    let extras = n.extras();
    if let (Some(stain), Some(fill)) = (extras.plate_stain.as_deref(), own.appearance.fill_mut())
        && fill.visible
        && fill.paint.color().is_some()
    {
        fill.paint = stain.clone();
    }
    if extras.plate_override_fills.is_some() || extras.plate_override_strokes.is_some() || extras.plate_repeater_color.is_some() {
        let mut into = own.extras_mut();
        for (change, fill) in into.symbol_overrides.iter_mut().zip(extras.plate_override_fills.iter().flat_map(|s| s.iter())) {
            change.fill.clone_from(fill);
        }
        for (change, stroke) in into.symbol_overrides.iter_mut().zip(extras.plate_override_strokes.iter().flat_map(|s| s.iter())) {
            change.stroke.clone_from(stroke);
        }
        if let Some(color) = &extras.plate_repeater_color {
            into.repeater_color = Some(color.clone());
        }
    }
    own
}

/// A symbol's art for instance `inst`, as the canvas draws it: with the instance's own appearance
/// changes to it ([`dynamic_art`]), stained by the instance's fill ([`stain`], [`stained_paint`]).
/// Generated Repeater colors then replace visible paints, including gradients, as
/// direct copies do.
pub fn instance_art(art: &Node, inst: &Node) -> Node {
    let mut a = dynamic_art(art, inst);
    if let Some((_, amount)) = stain(inst)
        && let Some(fill) = inst.appearance.fill()
    {
        let source_stain = inst.extras().plate_stain.as_deref().filter(|p| p.color().is_some()).unwrap_or(&fill.paint);
        tint_node_paint(&mut a, &fill.paint, &fill.source_inks, amount, Some(source_stain), &[]);
    }
    if let Some(color) = inst.extras().repeater_color.as_deref() {
        // On a print plate, brushed strokes keep the sampled paint from before the plate separated it.
        let plate = inst.extras().plate_repeater_color.as_deref().unwrap_or(color);
        crate::pattern::color_repeat_copy_for_plate(&mut a, color, plate);
    }
    a
}

/// Drop from `effects`, the effects that the group of art standing in for `n` takes from it, the
/// visible Pathfinder effects of a symbol instance. A Pathfinder effect combines the objects of a
/// group or layer and does nothing on an instance, but on that group it would combine the symbol's
/// art. Its hidden Pathfinder effects stay, and so do all the effects of other objects.
pub fn drop_instance_pathfinder(n: &Node, effects: &mut Vec<Effect>) {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        effects.retain(|e| !(e.visible && e.id.starts_with("pathfinder.")));
    }
}

/// The effects of `n` that the group of art standing in for it keeps: not its visible Pathfinder effects
/// ([`drop_instance_pathfinder`]), and for a symbol instance not its visible Vector Bevel effects, which
/// make no facets of an instance and would make them of that group.
pub fn art_effects(n: &Node) -> Vec<Effect> {
    let mut effects = n.appearance.effects.clone();
    drop_instance_pathfinder(n, &mut effects);
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        effects.retain(|e| !(e.visible && e.id == "stylize.vectorBevel"));
    }
    effects
}

/// Whether one of `overrides` makes an object of symbol art `art` blend with the art below the
/// instance: it gives the object a blend mode other than Normal, or it gives a paint to a fill or
/// stroke that has one, or to characters that overprint when these are drawn with Darken
/// (`darkens_characters`). Not for an object that is hidden or in one that is, or in one that isolates.
pub(crate) fn adds_blend(art: &Node, overrides: &[SymbolOverride], darkens_characters: bool) -> bool {
    overrides.iter().any(|o| {
        let blends = o.blend.is_some_and(|b| b != BlendMode::Normal);
        let paints = o.paints() && [&o.fill, &o.stroke].into_iter().flatten().any(|p| !p.is_none());
        if !(blends || paints) || o.path.len() > MAX_PATH_DEPTH {
            return false;
        }
        let mut n = art;
        for &i in &o.path {
            let member = if n.isolate { None } else { groups_children(n).and_then(|members| members.get(i as usize)) };
            let Some(member) = member.filter(|c| c.visible) else { return false };
            n = member;
        }
        blends || (!n.isolate && (o.paints_a_blend(n) || (darkens_characters && o.paints_overprinting_characters(n))))
    })
}

/// Keep the overrides that name an object of `art` (a symbol's new art), dropping the rest.
pub fn retain_parts(overrides: &mut Vec<SymbolOverride>, art: &Node) {
    overrides.retain(|o| part(art, &o.path).is_some());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeId;
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Gradient, GradientPaint};

    #[test]
    fn overridden_opacity_skips_nonfinite_values_and_tints() {
        let valid = SymbolOverride { opacity: Some(0.5), ..Default::default() };
        let nonfinite = SymbolOverride { opacity: Some(f32::NAN), ..Default::default() };
        let tint = SymbolOverride { opacity: Some(0.0), tint: Some(1.0), ..Default::default() };
        assert_eq!(SymbolOverride::overridden_opacity(&[&valid, &nonfinite, &tint]), Some(0.5));
    }

    /// An override of a clip group's clipping path widens what the art shows by the path's stroke,
    /// wherever the path lies; one of the art it clips does not.
    #[test]
    fn an_override_of_a_clipping_path_widens_the_art_wherever_it_lies() {
        let square = |id: u64, paint: Paint| {
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, paint, 4.0)))
        };
        let mut mask = Node::clone(&square(2, Paint::solid(vectorcraft_color::Color::BLACK)));
        mask.set_clipping_path(true);
        let (mask, art) = (Arc::new(mask), square(3, Paint::None));
        for (children, clip) in [(vec![mask.clone(), art.clone()], 0), (vec![art, mask], 1)] {
            let group = Node::new(NodeId(1), NodeKind::Group { children, clip: true });
            assert_eq!(widened_by(&group, &[clip]), Some(&[clip][..]));
            assert_eq!(widened_by(&group, &[1 - clip]), None, "the clipped art");
        }
    }

    /// An instance can turn the art, so the stroke that an override paints on type stretched at a slant
    /// reaches as far as the longest stretch takes it, which is farther than along the axes.
    #[test]
    fn the_reach_of_an_overridden_type_stroke_holds_at_any_turn_of_the_art() {
        let style = crate::CharStyle { stroke_width: 4.0, ..Default::default() };
        let mut t = crate::TextObject::point(craft_geom::Point::ZERO, "Ab", style);
        t.xf = craft_geom::rotate_deg(45.0) * craft_geom::Affine::scale_non_uniform(3.0, 1.0);
        let reach = TypeReach::of(&Node::new(NodeId(1), NodeKind::Text(Box::new(t))));
        // Half of 4 pt, three times as far. Along both axes the stroke reaches less than 5 pt.
        assert!((reach.outset - 6.0).abs() < 1e-9 && (reach.radius - 6.0).abs() < 1e-9, "{reach:?}");
    }

    /// The art of a symbol instance takes its effects without its visible Pathfinder and Vector Bevel
    /// effects, and the art of any other object takes all of them.
    #[test]
    fn the_art_of_an_instance_leaves_out_its_visible_pathfinder_and_bevel_effects() {
        let fx = |id: &str, visible| Effect { id: id.into(), params: serde_json::json!({}), visible };
        let effects = vec![
            fx("pathfinder.add", true),
            fx("stylize.vectorBevel", true),
            fx("stylize.dropShadow", true),
            fx("pathfinder.divide", false),
            fx("stylize.vectorBevel", false),
        ];
        let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        instance.appearance.effects = effects.clone();
        assert_eq!(art_effects(&instance), effects[2..]);
        let mut group = Node::group(NodeId(2), vec![]);
        group.appearance.effects = effects.clone();
        assert_eq!(art_effects(&group), effects);
    }

    #[test]
    fn kept_plate_stain_replaces_a_solid_fill_but_preserves_a_gradient() {
        let mut inst = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let kept_stain = Paint::solid(Color::BLACK);
        inst.extras_mut().plate_stain = Some(Box::new(kept_stain.clone()));

        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        inst.appearance.set_fill(gradient.clone());
        assert_eq!(with_kept_paints(&inst).appearance.fill_paint(), gradient);

        inst.appearance.set_fill(Paint::solid(Color::WHITE));
        assert_eq!(with_kept_paints(&inst).appearance.fill_paint(), kept_stain);
    }

    #[test]
    fn nested_fill_override_updates_the_plate_stain() {
        let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let gray = Paint::solid(Color::gray(0.5));
        let mut inst = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
        inst.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![0], fill: Some(gray.clone()), ..Default::default() });
        inst.extras_mut().plate_override_fills = Some(Box::new([Some(cyan.clone())]));

        for stain in [Some(magenta), None] {
            let mut nested = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY });
            if let Some(stain) = stain {
                nested.appearance.set_fill(stain.clone());
                nested.extras_mut().plate_stain = Some(Box::new(stain));
            }
            let art = Node::group(NodeId(2), vec![Arc::new(nested)]);
            let shown = dynamic_art(&art, &inst);
            let nested = part(&shown, &[0]).unwrap();
            assert_eq!(nested.appearance.fill_paint(), gray);
            assert_eq!(nested.extras().plate_stain.as_deref(), Some(&cyan));
        }
    }

    #[test]
    fn enclosing_stain_updates_nested_brush_plate_stain() {
        let stain = |id, paint, retained, opacity| {
            let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Brush".into(), xf: craft_geom::Affine::IDENTITY });
            n.appearance.set_fill(Paint::solid(paint));
            n.appearance.fill_mut().unwrap().opacity = opacity;
            n.extras_mut().plate_stain = Some(Box::new(Paint::solid(retained)));
            n
        };
        let inner = stain(2, Color::WHITE, Color::BLACK, 1.0);
        let mut stroke = crate::StrokeLayer::new(Paint::solid(Color::WHITE), 1.0);
        stroke.brush = Some("Pen".into());
        stroke.plate_source = Some(Box::new(Paint::solid(Color::BLACK)));
        let mut path = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let mut fill = crate::FillLayer::new(Paint::solid(Color::WHITE));
        fill.plate_source = Some(Box::new(Paint::solid(Color::BLACK)));
        path.appearance.items.extend([AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)]);

        for (opacity, expected) in [(1.0, Color::WHITE), (0.0, Color::BLACK)] {
            let outer = stain(1, Color::WHITE, Color::WHITE, opacity);
            let nested = instance_art(&inner, &outer);
            let art = instance_art(&path, &nested);
            assert_eq!(art.appearance.stroke().unwrap().plate_source.as_deref(), Some(&Paint::solid(expected)));
            assert_eq!(art.appearance.fill().unwrap().plate_source.as_deref(), Some(&Paint::solid(expected)));
        }
        assert_eq!(inner.extras().plate_stain.as_deref(), Some(&Paint::solid(Color::BLACK)));
    }

    fn square(id: u64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()))
    }

    fn art() -> Node {
        let inner = Node::group(NodeId(3), vec![square(4), square(5)]);
        Node::group(NodeId(1), vec![square(2), Arc::new(inner)])
    }

    #[test]
    fn stain_sources_follow_paints_without_changing_or_serializing_them() {
        let mut inst = (*square(90)).clone();
        inst.appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb8(0, 0, 255));
        inst.appearance.fill_mut().unwrap().opacity = 0.5;
        let mut leaf = (*square(91)).clone();
        leaf.appearance.fill_mut().unwrap().paint = Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0));
        let ordinary = instance_art(&leaf, &inst);
        assert!(ordinary.appearance.fill().unwrap().source_inks.is_none());
        let tracked = with_source_inks(|| {
            let nested = with_source_inks(|| instance_art(&leaf, &inst));
            assert!(nested.appearance.fill().unwrap().source_inks.is_some());
            instance_art(&leaf, &inst)
        });
        assert!(tracked.appearance.fill().unwrap().source_inks.as_ref().unwrap().iter().any(|(c, _)| matches!(c, Color::Cmyk { .. })));
        assert_eq!(tracked.appearance.fill_paint(), ordinary.appearance.fill_paint());
        assert_eq!(serde_json::to_value(&*tracked.appearance).unwrap(), serde_json::to_value(&*ordinary.appearance).unwrap());
        assert!(instance_art(&leaf, &inst).appearance.fill().unwrap().source_inks.is_none());
        let failed = std::panic::catch_unwind(|| with_source_inks(|| panic!("end export")));
        assert!(failed.is_err());
        assert!(instance_art(&leaf, &inst).appearance.fill().unwrap().source_inks.is_none());
    }

    /// An instance shows its symbol's art whatever the root's visibility, and a hidden object
    /// inside the art stays hidden. Art whose root is visible is shared, not copied.
    #[test]
    fn an_instance_shows_art_whose_root_is_hidden() {
        let mut hidden = art();
        hidden.visible = false;
        if let Some(first) = hidden.children_mut().and_then(|c| c.first_mut()) {
            Arc::make_mut(first).visible = false;
        }
        let inst = Node::new(NodeId(9), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        let hidden = Arc::new(hidden);
        for shown in [dynamic_art(&hidden, &inst), instance_art(&hidden, &inst), Node::clone(&root_shown(&hidden))] {
            assert!(shown.visible);
            assert_eq!(shown.children().unwrap().iter().map(|c| c.visible).collect::<Vec<_>>(), [false, true]);
        }
        assert!(!hidden.visible, "the symbol's own art is unchanged");
        let visible = Arc::new(art());
        assert!(Arc::ptr_eq(&root_shown(&visible), &visible));
    }

    /// In the images that Transform effects place of an instance, the objects of its art that can place
    /// images of their own count those images, in groups, in opacity masks and in nested instances too.
    /// Those around an instance that is itself in such art add up. Paths and compound paths also count
    /// them when the instance has fill or stroke effects to pass on.
    #[test]
    fn the_objects_of_an_instances_art_count_the_images_around_the_instance() {
        let with_effect = |mut n: Node| {
            n.appearance.effects = vec![Effect { id: RASTERIZE.into(), params: serde_json::json!({}), visible: true }];
            n
        };
        let instance = |id| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        let mut masked = (*square(6)).clone();
        masked.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(with_effect((*square(7)).clone()), true)));
        let inner = Node::group(NodeId(3), vec![Arc::new(with_effect((*square(4)).clone())), Arc::new(instance(5)), Arc::new(masked)]);
        let art = Node::group(NodeId(1), vec![square(2), Arc::new(inner)]);
        let marks = |n: &Node| n.extras().image_marks.as_ref().map(|m| (m.draws, m.images, m.symbol_images));

        let mut around = instance(9);
        assert!(!counts_images(&art, &around), "no image is around it");
        around.extras_mut().image_marks = Some(Box::new(ImageMarks { draws: 5, images: 2, ..Default::default() }));
        assert!(counts_images(&art, &around));
        assert!(!counts_images(&square(2), &around), "a path without effects places no image");
        let shown = instance_art(&art, &around);
        let [plain, group] = &shown.children().unwrap()[..] else { panic!("two members") };
        let [effect, nested, masked] = &group.children().unwrap()[..] else { panic!("three members") };
        let in_mask = &masked.extras().mask.as_ref().unwrap().art;
        assert_eq!([&shown, &**plain, &**group, &**masked].map(marks), [None; 4]);
        assert_eq!([effect, nested, in_mask].map(|n| marks(n)), [Some((5, 2, 2)); 3]);

        let mut nested = Node::clone(nested);
        nested.extras_mut().image_marks.as_mut().unwrap().images += 1;
        let deeper = instance_art(&with_effect((*square(8)).clone()), &nested);
        assert_eq!(marks(&deeper), Some((5, 3, 3)));

        around.appearance.items.push(AppearanceItem::Fill(crate::FillLayer {
            effects: effect.appearance.effects.clone(),
            ..crate::FillLayer::new(Paint::solid(Color::BLACK))
        }));
        assert!(counts_images(&square(2), &around), "a plain path can take the instance's fill effects");
        let shown = instance_art(&art, &around);
        let [plain, group] = &shown.children().unwrap()[..] else { panic!("two members") };
        assert_eq!(marks(plain), None);
        assert_eq!(marks(group), None);

        around.appearance.fill_mut().unwrap().visible = false;
        assert!(!counts_images(&square(2), &around), "a hidden instance fill passes on no effects");
        around.appearance.fill_mut().unwrap().visible = true;

        around.appearance.fill_mut().unwrap().opacity = 0.0;
        assert!(!counts_images(&square(2), &around), "an instance fill at zero opacity passes on no effects");
        around.appearance.fill_mut().unwrap().opacity = 1.0;

        around.appearance.items.push(AppearanceItem::Fill(crate::FillLayer::new(Paint::solid(Color::BLACK))));
        assert!(!counts_images(&square(2), &around), "an instance fill below an effect-free fill passes on no effects");
    }

    /// Type with an inline graphic in the art of an instance counts the images around the instance, and
    /// the art of the graphic counts those around the type. Type that no image is around, and art that
    /// places no image, share the symbol's art.
    #[test]
    fn the_art_of_an_inline_graphic_counts_the_images_around_its_type() {
        let type_with = |runs: Vec<crate::TextRun>| {
            let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "", crate::CharStyle::default());
            text.runs = runs;
            Node::new(NodeId(2), NodeKind::Text(Box::new(text)))
        };
        let graphic = type_with(vec![crate::TextRun::inline(crate::InlineArt::new("S"), crate::CharStyle::default())]);
        let mut image = (*square(4)).clone();
        image.appearance.effects = vec![Effect { id: RASTERIZE.into(), params: serde_json::json!({}), visible: true }];
        let marks = |n: &Node| n.extras().image_marks.as_ref().map(|m| (m.draws, m.images, m.symbol_images));

        let mut around = Node::new(NodeId(9), NodeKind::SymbolInstance { symbol: "T".into(), xf: craft_geom::Affine::IDENTITY });
        around.extras_mut().image_marks = Some(Box::new(ImageMarks { draws: 5, images: 2, ..Default::default() }));
        assert!(!counts_images(&type_with(vec![]), &around), "type without a graphic places no image");
        assert!(counts_images(&graphic, &around));
        let shown = dynamic_art(&graphic, &around);
        assert_eq!(marks(&shown), Some((5, 2, 2)));

        let art = Node::group(NodeId(1), vec![square(3), Arc::new(image)]);
        assert!(shared_art_in_images(&art, &graphic).is_none(), "no image is around the type");
        assert!(shared_art_in_images(&square(3), &shown).is_none(), "a path without effects places no image");
        let mut offset = (*square(5)).clone();
        offset.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 3}), visible: true });
        let offset_art = Node::group(NodeId(6), vec![Arc::new(offset)]);
        assert!(shared_art_in_images(&offset_art, &shown).is_none(), "art with only Offset Path shares the symbol's art");
        let counted = shared_art_in_images(&art, &shown).expect("the graphic places an image in the images around the type");
        let [plain, image] = &counted.children().unwrap()[..] else { panic!("two members") };
        assert_eq!([&counted, &**plain, &**image].map(marks), [None, None, Some((5, 2, 2))]);
    }

    #[test]
    fn paths_name_objects_through_groups_only() {
        let a = art();
        assert_eq!(part(&a, &[]).map(|n| n.id), Some(NodeId(1)));
        assert_eq!(part(&a, &[1, 0]).map(|n| n.id), Some(NodeId(4)));
        assert!(part(&a, &[2]).is_none());
        assert!(part(&a, &[0, 0]).is_none(), "a path has no children");
        assert!(part(&a, &[0; MAX_PATH_DEPTH + 1]).is_none());
    }

    #[test]
    fn overrides_paint_their_object_and_skip_missing_ones() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let o = vec![
            SymbolOverride { path: vec![1, 1], fill: Some(red.clone()), opacity: Some(0.5), ..Default::default() },
            SymbolOverride { path: vec![9], fill: Some(red.clone()), ..Default::default() },
        ];
        let mut a = art();
        apply(&mut a, &o);
        let n = part(&a, &[1, 1]).unwrap();
        assert_eq!(n.appearance.fill_paint(), red);
        assert_eq!(n.opacity, 0.5);
        assert_eq!(part(&a, &[1, 0]).unwrap().appearance.fill_paint(), Paint::solid(Color::WHITE), "its sibling keeps the symbol's look");
        let mut kept = o;
        retain_parts(&mut kept, &a);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn a_stroke_on_type_without_a_weight_gets_one_point() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let black = Paint::solid(Color::BLACK);
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let style = crate::CharStyle {
            fill_plate_source: Some(Box::new(black.clone())),
            stroke_plate_source: Some(Box::new(black.clone())),
            stroke: Paint::None,
            stroke_width: 0.0,
            ..crate::CharStyle::default()
        };
        let text = Node::new(NodeId(2), NodeKind::Text(Box::new(crate::TextObject::point(craft_geom::Point::ZERO, "Hi", style))));
        let mut a = Node::group(NodeId(1), vec![Arc::new(text)]);
        let changes = [SymbolOverride { path: vec![0], fill: Some(red.clone()), stroke: Some(red.clone()), ..Default::default() }];
        apply_with_plate_paints(&mut a, &changes, &[Some(cyan.clone())], &[Some(cyan.clone())]);
        let Some(NodeKind::Text(t)) = part(&a, &[0]).map(|n| &n.kind) else { panic!("type") };
        assert_eq!(t.runs.len(), 1);
        assert!(t.runs.iter().all(|r| r.style.stroke == red && r.style.stroke_width == 1.0), "the stroke draws at 1 pt");
        assert_eq!(t.runs[0].style.fill_plate_source.as_deref(), Some(&cyan));
        assert_eq!(t.runs[0].style.stroke_plate_source.as_deref(), Some(&cyan));

        // A path whose stroke has neither paint nor weight gets 1 pt too.
        let mut ap = Appearance::default_art();
        if let Some(s) = ap.stroke_mut() {
            (s.paint, s.width) = (Paint::None, 0.0);
            s.plate_source = Some(Box::new(black.clone()));
        }
        ap.fill_mut().unwrap().plate_source = Some(Box::new(black));
        let path = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), ap);
        let mut a = Node::group(NodeId(1), vec![Arc::new(path)]);
        apply(&mut a, &changes);
        let ap = &part(&a, &[0]).unwrap().appearance;
        assert_eq!(ap.stroke_width(), 1.0);
        assert_eq!(ap.stroke().unwrap().plate_source.as_deref(), Some(&red));
        assert_eq!(ap.fill().unwrap().plate_source.as_deref(), Some(&red));
    }

    /// A symbol whose art is a group holding a square from 0 to 10 with a 2 pt stroke and type
    /// with 1 pt character strokes, in a document with an instance of it scaled by 4.
    fn stroked_symbol() -> (crate::Document, Node) {
        let mut d = crate::Document::new(200.0, 200.0);
        let square = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0),
        );
        let style = crate::CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..crate::CharStyle::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(craft_geom::Point::ZERO, "Hi", style))));
        let art = Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(text)]);
        d.symbols.push(crate::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::scale(4.0) });
        (d, inst)
    }

    #[test]
    fn an_instance_shows_its_art_with_the_strokes_scaled() {
        let (d, mut inst) = stroked_symbol();
        let art = &d.symbols[0].art;
        let widths = |a: &Node| {
            let NodeKind::Text(t) = &part(a, &[1]).unwrap().kind else { panic!("type") };
            (part(a, &[0]).unwrap().appearance.stroke_width(), t.runs[0].style.stroke_width)
        };
        assert_eq!(widths(&instance_art(art, &inst)), (2.0, 1.0), "an instance without a scale keeps the art's weights");
        assert!(!scales_art_strokes(&inst));
        inst.scale_art_strokes(3.0);
        assert!(scales_art_strokes(&inst));
        assert_eq!(widths(&dynamic_art(art, &inst)), (6.0, 1.0), "path strokes scale and character strokes keep their width");
        assert_eq!(widths(&instance_art(art, &inst)), (6.0, 1.0));
        assert_eq!(widths(art), (2.0, 1.0), "the symbol's art keeps its weights");
    }

    #[test]
    fn a_scale_multiplies_and_clears_at_one() {
        let (_, mut inst) = stroked_symbol();
        inst.scale_art_strokes(2.0);
        inst.scale_art_strokes(1.5);
        assert!((inst.art_stroke_scale() - 3.0).abs() < 1e-12);
        inst.scale_art_strokes(1.0 / 3.0);
        assert_eq!(inst.extras().art_stroke_scale, None, "back to 1 clears it");
        for bad in [0.0, -2.0, f64::NAN, f64::INFINITY] {
            inst.scale_art_strokes(bad);
            assert_eq!(inst.art_stroke_scale(), 1.0, "{bad} leaves it as it is");
        }
        let mut path = Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default());
        path.scale_art_strokes(2.0);
        assert_eq!(path.extras().art_stroke_scale, None, "only instances take it");
    }

    #[test]
    fn scaling_with_symbol_art_strokes_sets_the_scale() {
        let scaled = |sc: crate::Scaling| {
            let (_, mut inst) = stroked_symbol();
            inst.transform(craft_geom::Affine::scale_non_uniform(2.0, 8.0), sc);
            inst.art_stroke_scale()
        };
        let on = crate::Scaling { strokes: true, symbol_art_strokes: true, ..Default::default() };
        assert!((scaled(on) - 4.0).abs() < 1e-12, "by the mean scale, the square root of 16");
        assert_eq!(scaled(crate::Scaling { strokes: true, ..Default::default() }), 1.0, "Scale Strokes alone keeps the art's weights");
        assert_eq!(scaled(crate::Scaling { symbol_art_strokes: true, ..Default::default() }), 1.0, "strokes off keeps them too");
        // A group carries it to the instances in it.
        let (_, inst) = stroked_symbol();
        let mut g = Node::group(NodeId(50), vec![Arc::new(inst)]);
        g.transform(craft_geom::Affine::scale(2.0), on);
        assert_eq!(g.children().unwrap()[0].art_stroke_scale(), 2.0);
    }

    #[test]
    fn a_native_file_keeps_the_scale_and_drops_one_it_cannot_use() {
        let (_, mut inst) = stroked_symbol();
        inst.scale_art_strokes(2.5);
        let json = serde_json::to_string(&inst).unwrap();
        assert_eq!(serde_json::from_str::<Node>(&json).unwrap().art_stroke_scale(), 2.5);
        let (_, plain) = stroked_symbol();
        assert!(!serde_json::to_string(&plain).unwrap().contains("art_stroke_scale"), "an instance without one writes nothing");
        let mut v = serde_json::to_value(&inst).unwrap();
        for bad in [serde_json::json!(-1.0), serde_json::json!(0.0), serde_json::json!(1.0)] {
            v["art_stroke_scale"] = bad.clone();
            assert_eq!(serde_json::from_value::<Node>(v.clone()).unwrap().extras().art_stroke_scale, None, "{bad}");
        }
        let mut path = serde_json::to_value(Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default())).unwrap();
        path["art_stroke_scale"] = serde_json::json!(2.0);
        assert_eq!(serde_json::from_value::<Node>(path).unwrap().extras().art_stroke_scale, None, "a path drops it");
    }

    #[test]
    fn the_visual_box_grows_with_the_scaled_strokes() {
        let (mut d, mut inst) = stroked_symbol();
        // Leave the type out so the square's stroke alone decides the box.
        let square = part(&d.symbols[0].art, &[0]).unwrap().clone();
        d.symbols[0].art = Arc::new(Node::group(NodeId(60), vec![Arc::new(square)]));
        let visual = |d: &crate::Document, n: &Node| n.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let geometric = Rect::new(0.0, 0.0, 40.0, 40.0);
        let kept = visual(&d, &inst);
        assert!((kept.x1 - geometric.x1 - 1.0).abs() < 1e-6, "half the 2 pt stroke past the placed square: {kept:?}");
        inst.scale_art_strokes(4.0);
        let scaled = visual(&d, &inst);
        assert!((scaled.x1 - geometric.x1 - 4.0).abs() < 1e-6, "half the 8 pt stroke: {scaled:?}");
        assert!((scaled.x0 - geometric.x0 + 4.0).abs() < 1e-6, "{scaled:?}");
        let quick = inst.visual_bounds_with(&d.symbol_boxes().quick()).unwrap();
        assert!(quick.contains(craft_geom::Point::new(geometric.x1 + 3.5, 20.0)), "quick boxes take the strokes in too: {quick:?}");
    }

    #[test]
    fn a_type_path_stroke_scales_with_the_art() {
        let (mut d, mut inst) = stroked_symbol();
        let mut t = crate::TextObject::point(craft_geom::Point::ZERO, "Hi", crate::CharStyle::default());
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 3.0)));
        let text = Node::new(NodeId(70), NodeKind::Text(Box::new(t)));
        d.symbols[0].art = Arc::new(Node::group(NodeId(71), vec![Arc::new(text)]));
        inst.scale_art_strokes(2.0);
        let shown = dynamic_art(&d.symbols[0].art, &inst);
        let NodeKind::Text(t) = &part(&shown, &[0]).unwrap().kind else { panic!("type") };
        assert_eq!(t.type_path_paint.as_deref().map(Appearance::stroke_width), Some(6.0));
    }

    /// The strokes in an opacity mask scale where the instance's transform moves the mask: a linked
    /// mask and the unlinked mask of a graph's copy of a design. Another unlinked mask keeps its place
    /// and its strokes, as the transform of an inline graphic leaves it.
    #[test]
    fn strokes_scale_in_the_masks_that_move_with_the_art() {
        let (d, mut inst) = stroked_symbol();
        inst.scale_art_strokes(3.0);
        let square = part(&d.symbols[0].art, &[0]).unwrap();
        for (what, linked, design, want) in [("linked", true, false, 6.0), ("unlinked", false, false, 2.0), ("design copy", false, true, 6.0)] {
            let mut masked = square.clone();
            let mut mask = crate::OpacityMask::new(square.clone(), true);
            mask.linked = linked;
            masked.extras_mut().mask = Some(Box::new(mask));
            masked.extras_mut().graph_design_art = design;
            let mut art = Node::group(NodeId(60), vec![Arc::new(masked)]);
            art.extras_mut().graph = design.then(Box::default);
            let shown = dynamic_art(&art, &inst);
            let shown = part(&shown, &[0]).unwrap();
            let mask = shown.extras().mask.as_deref().unwrap();
            assert_eq!((shown.appearance.stroke_width(), mask.art.appearance.stroke_width()), (6.0, want), "{what}");
            let mut placed = art.clone();
            placed.transform(craft_geom::Affine::scale(3.0), true);
            let placed = part(&placed, &[0]).unwrap().extras().mask.as_deref().unwrap();
            assert_eq!(placed.art.appearance.stroke_width(), want, "{what}, transformed");
        }
    }

    #[test]
    fn an_instance_in_symbol_art_reaches_as_far_as_its_scaled_strokes() {
        let (mut d, mut inner) = stroked_symbol();
        let square = part(&d.symbols[0].art, &[0]).unwrap().clone();
        d.symbols[0].art = Arc::new(Node::group(NodeId(60), vec![Arc::new(square)]));
        inner.scale_art_strokes(5.0);
        d.symbols.push(crate::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(Node::group(NodeId(61), vec![Arc::new(inner)])) });
        let outer = Node::new(NodeId(62), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: craft_geom::Affine::rotate(0.4) });
        let reach = d.symbol_boxes().art("Outer").unwrap().reach;
        assert!((reach - d.symbol_boxes().art("S").unwrap().reach * 5.0).abs() < 1e-9, "{reach}");
        // Quick boxes of a turned instance grow by that reach.
        let quick = outer.visual_bounds_with(&d.symbol_boxes().quick()).unwrap();
        let exact = outer.visual_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(quick.union(exact) == quick, "{quick:?} holds {exact:?}");
    }

    #[test]
    fn brush_room_grows_with_the_scaled_strokes() {
        let (mut d, plain) = stroked_symbol();
        let mut square = part(&d.symbols[0].art, &[0]).unwrap().clone();
        square.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
        d.symbols[0].art = Arc::new(Node::group(NodeId(60), vec![Arc::new(square)]));
        let mut scaled = plain.clone();
        scaled.scale_art_strokes(4.0);
        let visual = |n: &Node| n.visual_bounds_with(&d.symbol_boxes().with_brush_art(crate::symbols::least_brush_reach)).unwrap();
        // 16 × the 2 pt stroke + 8 on each side, and 16 × 8 pt + 8 when the strokes scale by 4.
        let grown = visual(&scaled).width() - visual(&plain).width();
        assert!(grown >= 2.0 * 16.0 * 6.0, "{grown}");
        // An instance of that scaled instance has room for it too.
        d.symbols.push(crate::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(Node::group(NodeId(61), vec![Arc::new(scaled)])) });
        assert_eq!(d.symbol_boxes().brush_width("Outer"), Some(8.0));
    }

    #[test]
    fn measuring_nested_scaled_instances_is_bounded() {
        // Each symbol holds two instances of the one before it, so an instance of the last shows
        // 2^14 squares through 14 levels.
        let (mut d, _) = stroked_symbol();
        let square = part(&d.symbols[0].art, &[0]).unwrap().clone();
        d.symbols[0].art = Arc::new(Node::group(NodeId(60), vec![Arc::new(square)]));
        let mut name = "S".to_string();
        for level in 0..14u64 {
            let place = |x: f64, id: u64| {
                let xf = craft_geom::Affine::translate((x, 0.0));
                Arc::new(Node::new(NodeId(100 + id), NodeKind::SymbolInstance { symbol: name.clone(), xf }))
            };
            let art = Node::group(NodeId(1000 + level), vec![place(0.0, level * 2), place(20.0, level * 2 + 1)]);
            let next = format!("L{level}");
            d.symbols.push(crate::Symbol { dynamic: false, name: next.clone(), art: Arc::new(art) });
            name = next;
        }
        let mut inst = Node::new(NodeId(5000), NodeKind::SymbolInstance { symbol: name, xf: craft_geom::Affine::scale(2.0) });
        inst.scale_art_strokes(2.0);
        let boxes = d.symbol_boxes();
        let visual = inst.visual_bounds_with(&boxes).unwrap();
        assert!(boxes.art_measured() < 1000, "{} measures", boxes.art_measured());
        let geometric = inst.geometric_bounds_with(&boxes).unwrap();
        assert!(visual.union(geometric) == visual && visual.width() > geometric.width(), "{visual:?} {geometric:?}");
    }

    #[test]
    fn a_box_in_a_turned_frame_takes_in_the_scaled_strokes() {
        let (mut d, plain) = stroked_symbol();
        let square = part(&d.symbols[0].art, &[0]).unwrap().clone();
        d.symbols[0].art = Arc::new(Node::group(NodeId(60), vec![Arc::new(square)]));
        d.set_symbol_nine_slice("S", Some(crate::SymbolNineSlice::default()));
        let mut scaled = plain.clone();
        scaled.scale_art_strokes(4.0);
        let frame = craft_geom::Affine::rotate(0.3);
        let measure = |n: &Node| n.transform_bounds_in(&d.symbol_boxes().with_exact_geometry(), frame, true).unwrap();
        let (kept, wide) = (measure(&plain), measure(&scaled));
        assert!(wide.union(kept) == wide && wide.width() > kept.width() + 4.0, "{kept:?} {wide:?}");
    }

    /// The box round what an instance draws in outline stays the same with a tint, a tint of 0 or an
    /// opacity on a stroked object, and grows with a stroke the instance gives an object without one,
    /// also beside a tint.
    #[test]
    fn only_paint_of_its_own_widens_the_outline_box_of_an_instance() {
        let width = |d: &crate::Document, inst: &Node, overrides: &[SymbolOverride]| {
            let mut inst = inst.clone();
            inst.extras_mut().symbol_overrides = overrides.to_vec();
            d.symbol_boxes().unclipped_placement(&inst).unwrap().width()
        };
        let red = Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let tint = SymbolOverride { path: vec![0], fill: red.clone(), tint: Some(1.0), ..Default::default() };
        let kept_out = SymbolOverride { path: vec![0], fill: Some(Paint::None), tint: Some(0.0), tint_inherited: true, ..Default::default() };
        let faded = SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() };
        let (mut d, inst) = stroked_symbol();
        let own = width(&d, &inst, &[]);
        for change in [tint.clone(), kept_out, faded] {
            let found = width(&d, &inst, std::slice::from_ref(&change));
            assert!((found - own).abs() < 1e-9, "{change:?}: {found}, {own} without it");
        }

        let square = part_mut(Arc::make_mut(&mut d.symbols[0].art), &[0]).unwrap();
        square.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let stroke = SymbolOverride { path: vec![0], stroke: red, ..Default::default() };
        let (own, stroked) = (width(&d, &inst, &[]), width(&d, &inst, std::slice::from_ref(&stroke)));
        assert!(stroked > own + 0.5, "{stroked} with a stroke, {own} without");
        let both = width(&d, &inst, &[tint, stroke]);
        assert!((both - stroked).abs() < 1e-9, "{both} with a tint too, {stroked} without");
    }

    /// Something that draws 10 pt past the paint of the art draws 10 pt past the box of an instance that
    /// gives the art a 40 pt stroke, which its box holds. It stays inside the box when the instance
    /// takes that stroke away, since the box still holds it. A stroke that the instance gives a symbol
    /// instance in the art is not in the box, so it counts on top. The box grown by the reach holds
    /// what is drawn each time.
    #[test]
    fn the_reach_past_an_instance_counts_only_paint_that_its_box_leaves_out() {
        let square = |id, stroke| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), stroke, 40.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
        };
        let show = |id, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut nested = show(5, "Unstroked");
        nested.appearance = Appearance::basic(Paint::None, Paint::None, 40.0).into();
        nested.appearance.stroke_mut().unwrap().join = crate::LineJoin::Round;
        let mut d = crate::Document::new(200.0, 200.0);
        for (name, art) in [
            ("Unstroked", square(1, Paint::None)),
            ("Stroked", square(2, Paint::solid(Color::BLACK))),
            ("Nested", Arc::new(Node::group(NodeId(3), vec![Arc::new(nested)]))),
        ] {
            d.symbols.push(crate::Symbol { dynamic: true, name: name.into(), art });
        }
        let boxes = d.symbol_boxes();
        for (name, path, stroke, want) in [
            ("Unstroked", vec![], Paint::solid(Color::BLACK), 10.0),
            ("Stroked", vec![], Paint::None, 0.0),
            ("Nested", vec![0], Paint::solid(Color::BLACK), 30.0),
        ] {
            let mut inst = show(9, name);
            inst.extras_mut().symbol_overrides = vec![SymbolOverride { path, stroke: Some(stroke), ..Default::default() }];
            let art = &d.symbol(name).unwrap().art;
            let drawn = |n: &Node| n.visual_bounds_with(&boxes).unwrap().inflate(10.0, 10.0);
            let past = |shown: &Node, others: &[&Node]| {
                let farthest = |n: &&Node| n.visual_bounds_with(&boxes).unwrap().x0 - drawn(shown).x0;
                others.iter().map(farthest).fold(0.0, f64::max)
            };
            let reach = reach_past_art(art, &inst.extras().symbol_overrides, Affine::IDENTITY, past);
            assert!((reach - want).abs() < 1e-6, "{name}: {reach}, not {want}");
            let room = inst.visual_bounds_with(&boxes).unwrap().inflate(reach + 1e-6, reach + 1e-6);
            assert!(room.contains_rect(drawn(&dynamic_art(art, &inst))), "{name}: {room:?}");
        }
    }

    /// An override of an object nested deeper than [`MAX_PATH_DEPTH`] is not drawn, so its stroke does
    /// not make the reach of the other overrides smaller.
    #[test]
    fn an_override_past_the_path_limit_does_not_change_the_reach_of_another() {
        let square = |id| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 40.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
        };
        let mut d = crate::Document::new(200.0, 200.0);
        d.symbols.push(crate::Symbol { dynamic: false, name: "Square".into(), art: square(1) });
        let mut nested = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        nested.appearance = Appearance::basic(Paint::None, Paint::None, 40.0).into();
        let deep = (0..MAX_PATH_DEPTH).fold(square(3), |n, _| Arc::new(Node::group(NodeId(4), vec![n])));
        let art = Node::group(NodeId(5), vec![Arc::new(nested), deep]);
        let stroke = |path| SymbolOverride { path, stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() };
        let own = stroke(vec![0]);
        let too_deep = stroke([vec![1], vec![0; MAX_PATH_DEPTH]].concat());
        let boxes = d.symbol_boxes();
        let left = |n: &Node| n.visual_bounds_with(&boxes).unwrap().x0;
        let reach = |overrides: &[SymbolOverride]| {
            reach_past_art(&art, overrides, Affine::IDENTITY, |shown, others| others.iter().map(|n| left(n) - left(shown)).fold(0.0, f64::max))
        };
        let alone = reach(std::slice::from_ref(&own));
        assert!(alone > 19.99, "the stroke of the symbol instance is not in the box: {alone}");
        assert!((reach(&[own, too_deep]) - alone).abs() < 1e-6);
    }

    /// A tint colors every solid paint of its object and of the objects in it, leaves out those with a
    /// tint of their own, and goes on before the other overrides, whatever their order. A file keeps it.
    #[test]
    fn a_tint_colors_the_paints_of_an_object_and_leaves_out_kept_ones() {
        let solid = |r, g, b| Paint::solid(Color::rgb(r, g, b));
        let (red, green, blue) = (solid(1.0, 0.0, 0.0), solid(0.0, 1.0, 0.0), solid(0.0, 0.0, 1.0));
        let painted = |id: u64| {
            let mut n = Node::clone(&square(id));
            n.appearance = Appearance::basic(blue.clone(), green.clone(), 2.0).into();
            Arc::new(n)
        };
        let mut art = Node::group(NodeId(1), vec![painted(2), Arc::new(Node::group(NodeId(3), vec![painted(4), painted(5)]))]);
        let overrides = [
            SymbolOverride { path: vec![0], fill: Some(green.clone()), ..Default::default() },
            SymbolOverride { path: vec![], fill: Some(red.clone()), tint: Some(1.0), ..Default::default() },
            SymbolOverride { path: vec![1, 1], fill: Some(Paint::None), tint: Some(0.0), ..Default::default() },
        ];
        assert!(paint_key(&overrides[1..]).is_empty(), "a tint changes no box");
        let read: Vec<SymbolOverride> = serde_json::from_str(&serde_json::to_string(&overrides).unwrap()).unwrap();
        assert_eq!(read, overrides);
        apply(&mut art, &read);
        let paints = |path: &[u32]| {
            let ap = &part(&art, path).unwrap().appearance;
            (ap.fill_paint(), ap.stroke().unwrap().paint.clone())
        };
        assert_eq!(paints(&[0]), (green.clone(), red.clone()), "its own fill goes over the tint");
        assert_eq!(paints(&[1, 0]), (red.clone(), red));
        assert_eq!(paints(&[1, 1]), (blue, green), "the kept object");
    }

    /// A symbol's art of a gradient mesh, whose first point is linked to the swatch `Ink`, beside type in
    /// a frame filled with green.
    fn mesh_and_framed_type() -> Node {
        let bounds = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut mesh = crate::live::GradientMesh::for_path(&bounds, 1, 1, Color::WHITE, crate::live::MeshAppearance::Flat, 0.0).unwrap();
        mesh.points[0].set_paint(&Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 });
        mesh.points[1].opacity = 0.25;
        let mut t = crate::TextObject::point(craft_geom::Point::ZERO, "Hi", crate::CharStyle::default());
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0)));
        let mesh = Node::new(NodeId(2), NodeKind::Mesh(mesh));
        Node::group(NodeId(1), vec![Arc::new(mesh), Arc::new(Node::new(NodeId(3), NodeKind::Text(Box::new(t))))])
    }

    fn shown_mesh(art: &Node) -> &crate::live::GradientMesh {
        let NodeKind::Mesh(mesh) = &part(art, &[0]).unwrap().kind else { panic!("a mesh") };
        mesh
    }

    /// An instance's fill colors each point of a gradient mesh and the paint of a type frame, as it does
    /// the solid paints of other art: a mixed color is not the color of the swatch, and the opacity of a
    /// point stays.
    #[test]
    fn a_stain_colors_gradient_meshes_and_type_frames() {
        let art = mesh_and_framed_type();
        let frame = |art: &Node| {
            let NodeKind::Text(t) = &part(art, &[1]).unwrap().kind else { panic!("type") };
            t.type_path_paint.as_deref().unwrap().fill_paint()
        };
        let mut inst = (*square(90)).clone();
        let blue = Color::rgb(0.0, 0.0, 1.0);
        for (amount, first, other, framed) in
            [(0.5, Color::rgb(0.5, 0.0, 0.5), Color::rgb(0.5, 0.5, 1.0), Color::rgb(0.0, 0.5, 0.5)), (1.0, blue, blue, blue)]
        {
            let fill = inst.appearance.fill_mut().unwrap();
            (fill.paint, fill.opacity) = (Paint::solid(blue), amount);
            let shown = instance_art(&art, &inst);
            let points = &shown_mesh(&shown).points;
            let near = |paint: Paint, want: Color| {
                let Paint::Solid { color, swatch: None, .. } = paint else { return false };
                color.to_rgb().iter().zip(want.to_rgb()).all(|(a, b)| (a - b).abs() < 0.01)
            };
            assert!(near(points[0].paint(), first), "at {amount}: {:?}", points[0]);
            assert!(near(points[1].paint(), other), "at {amount}: {:?}", points[1]);
            assert_eq!(points[1].opacity, 0.25);
            assert!(near(frame(&shown), framed), "at {amount}: {:?}", frame(&shown));
        }
        let nested = SymbolOverride { path: vec![0], fill: Some(Paint::None), tint: Some(0.0), ..Default::default() };
        let tint = SymbolOverride { path: vec![], fill: Some(Paint::solid(blue)), tint: Some(1.0), ..Default::default() };
        let mut kept = art.clone();
        apply(&mut kept, &[tint, nested]);
        assert_eq!(shown_mesh(&kept), shown_mesh(&art), "a mesh with a tint of its own is left out");
        assert_eq!(frame(&kept), Paint::solid(blue));
    }

    /// A full stain in a spot swatch or in black ink puts that paint on the art, on a plate and off it. A
    /// partial one mixes ink amounts, and only two tints of one swatch stay linked to it.
    #[test]
    fn a_stain_decides_the_inks_of_the_art() {
        let linked = |name: &str, tint: f32| Paint::Solid { color: Color::cmyk(0.0, 0.0, tint, 0.0), swatch: Some(name.into()), tint };
        let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        for (art, stain, amount, want) in [
            (cyan.clone(), linked("Gold", 1.0), 1.0, linked("Gold", 1.0)),
            (linked("Gold", 1.0), black.clone(), 1.0, black.clone()),
            (black.clone(), black.clone(), 0.5, black.clone()),
            (cyan.clone(), black, 0.5, Paint::solid(Color::cmyk(0.5, 0.0, 0.0, 0.5))),
            (linked("Gold", 1.0), cyan, 0.5, Paint::solid(Color::cmyk(0.5, 0.0, 0.5, 0.0))),
            (linked("Gold", 1.0), linked("Gold", 0.0), 0.5, linked("Gold", 0.5)),
        ] {
            let mut inst = Node::new(NodeId(90), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            inst.appearance = Appearance::basic(stain.clone(), Paint::None, 0.0).into();
            inst.appearance.fill_mut().unwrap().opacity = amount;
            let mut mark = (*square(1)).clone();
            mark.appearance = Appearance::basic(art.clone(), Paint::None, 0.0).into();
            let mut plate = inst.clone();
            keep_plate_paints(&mut plate, false);
            for inst in [&inst, &plate] {
                assert_eq!(instance_art(&mark, inst).appearance.fill_paint(), want, "{stain:?} at {amount} on {art:?}");
            }
            assert_eq!(mixes_paints(&inst), amount < 1.0);
        }
        let mut tinted = Node::new(NodeId(90), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        assert!(!mixes_paints(&tinted));
        tinted.appearance.items = vec![AppearanceItem::Fill(crate::FillLayer { opacity: 0.5, ..crate::FillLayer::new(Paint::None) })];
        assert!(mixes_paints(&tinted), "an instance around it can color the fill");
        tinted.appearance.items.clear();
        for (tint, mixes) in [(0.0, false), (0.5, true), (1.0, false)] {
            let fill = Some(Paint::solid(Color::BLACK));
            tinted.extras_mut().symbol_overrides = vec![SymbolOverride { fill, tint: Some(tint), ..Default::default() }];
            assert_eq!(mixes_paints(&tinted), mixes, "a tint at {tint}");
        }
    }

    /// The Symbol Stainer at 0 leaves the swatch links of paths and mesh points, and a small amount mixes
    /// them away.
    #[test]
    fn a_stain_of_nothing_keeps_the_swatch_links() {
        let gold = Paint::Solid { color: Color::cmyk(0.0, 0.2, 1.0, 0.0), swatch: Some("Gold".into()), tint: 1.0 };
        let mut art = mesh_and_framed_type();
        let NodeKind::Mesh(mesh) = &mut Arc::make_mut(&mut art.children_mut().unwrap()[0]).kind else { panic!("a mesh") };
        mesh.points[0].set_paint(&gold);
        let mut path = (*square(7)).clone();
        path.appearance = Appearance::basic(gold.clone(), Paint::None, 0.0).into();
        art.children_mut().unwrap().push(Arc::new(path));
        let last = art.children().unwrap().len() - 1;
        for (amount, linked) in [(0.0, true), (0.1, false)] {
            let mut stained = art.clone();
            tint_node(&mut stained, &Color::BLACK, amount);
            let paints = [shown_mesh(&stained).points[0].paint(), stained.children().unwrap()[last].appearance.fill_paint()];
            assert_eq!(paints.map(|paint| paint == gold), [linked; 2], "at {amount}");
        }
    }

    /// A full stain gives the points of a mesh its own swatch. Export diagnostics
    /// know the inks that a stain mixed into the pieces of a mesh.
    #[test]
    fn a_stained_mesh_keeps_the_inks_of_its_stain() {
        let art = mesh_and_framed_type();
        let spot = Paint::Solid { color: Color::rgb(0.0, 0.0, 1.0), swatch: Some("Stain".into()), tint: 1.0 };
        let mut inst = Node::new(NodeId(90), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        inst.appearance = Appearance::basic(spot.clone(), Paint::None, 0.0).into();
        let mut plate = inst.clone();
        keep_plate_paints(&mut plate, false);
        assert_eq!(shown_mesh(&instance_art(&art, &plate)).points[2].paint(), spot);

        inst.appearance.fill_mut().unwrap().opacity = 0.5;
        let pieces = |art: &Node| crate::live::mesh_quad_nodes(shown_mesh(art), 1);
        let names = |pieces: &[Node]| {
            let sources = pieces[0].appearance.fill().unwrap().source_inks.clone();
            sources.map(|inks| inks.iter().filter_map(|(_, name)| name.clone()).collect::<std::collections::BTreeSet<_>>())
        };
        let inks = with_source_inks(|| {
            let stained = pieces(&instance_art(&art, &inst));
            assert!(!stained.is_empty() && stained.iter().all(|n| n.extras().mesh_ink_sources.is_none()));
            // The white corners alone would leave a tint of the ink, which loses nothing.
            let mut mixed = art.clone();
            let NodeKind::Mesh(mesh) = &mut Arc::make_mut(&mut mixed.children_mut().unwrap()[0]).kind else { panic!("a mesh") };
            mesh.points[3].set_paint(&Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
            assert!(pieces(&mixed).iter().any(|n| n.extras().mesh_ink_sources.is_some()));
            names(&stained)
        });
        assert_eq!(inks, Some(["Ink", "Stain"].map(String::from).into()));
        assert_eq!(names(&pieces(&instance_art(&art, &inst))), None, "ordinary drawing keeps no sources");
    }

    #[test]
    fn the_paint_key_distinguishes_clear_and_visible_gradients() {
        let key = |opacity| {
            let mut gradient = Gradient::default();
            for stop in &mut gradient.stops {
                stop.opacity = opacity;
            }
            let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            paint_key(&[SymbolOverride { fill: Some(paint), ..Default::default() }])
        };
        assert_ne!(key(0.0), key(1.0));
        assert_eq!(key(0.5), key(1.0));
    }

    /// Only an override that takes an object to 0% opacity or from it counts, the last one of an
    /// object that has several, as they go on the art.
    #[test]
    fn opacity_switches_name_the_objects_that_overrides_show_or_hide() {
        let mut faded = Node::clone(&square(2));
        faded.opacity = 0.0;
        let art = Node::group(NodeId(1), vec![Arc::new(faded), square(3)]);
        let set = |path: &[u32], opacity: f32| SymbolOverride { path: path.to_vec(), opacity: Some(opacity), ..Default::default() };
        let tint = SymbolOverride { fill: Some(Paint::solid(Color::BLACK)), tint: Some(1.0), ..set(&[0], 1.0) };
        let root_tint = SymbolOverride { path: vec![], ..tint.clone() };
        let cases = [
            (vec![set(&[1], 0.0), set(&[0], 0.5), set(&[], 0.0)], vec![(vec![], false), (vec![0], true), (vec![1], false)]),
            (vec![set(&[0], 0.0), set(&[1], 0.5), set(&[], 1.0)], vec![]),
            (vec![set(&[0], 1.0), set(&[0], -1.0)], vec![]),
            (vec![set(&[0], 0.0), set(&[0], 1.0), set(&[0], f32::NAN)], vec![(vec![0], true)]),
            (vec![tint, set(&[2], 0.0), set(&[1, 0], 0.0)], vec![]),
            (vec![set(&[], 0.25), set(&[], 0.0), set(&[], f32::NAN), root_tint], vec![(vec![], false)]),
        ];
        for (overrides, switched) in cases {
            assert_eq!(opacity_switches(&art, &overrides), switched, "{overrides:?}");
            let mut shown = art.clone();
            apply(&mut shown, &overrides);
            assert_eq!(root_opacity(&art, &overrides).to_bits(), shown.opacity.to_bits(), "{overrides:?}");
            let in_shown = |path: &[u32]| path.is_empty() || shown.opacity > 0.0;
            let revealed = switched.iter().filter(|(path, visible)| *visible && in_shown(path));
            let revealed: Vec<_> = revealed.map(|(path, _)| part(&art, path).unwrap()).collect();
            assert_eq!(revealed_parts(&art, &overrides), revealed, "{overrides:?}");
            for (path, visible) in switched {
                assert_eq!(part(&shown, &path).unwrap().opacity > 0.0, visible, "{path:?} with {overrides:?}");
            }
        }
    }

    #[test]
    fn a_path_deeper_than_the_cap_does_not_read() {
        let deep = format!("{{\"path\":{:?}}}", vec![0; MAX_PATH_DEPTH + 1]);
        assert!(serde_json::from_str::<SymbolOverride>(&deep).is_err());
        let ok: SymbolOverride = serde_json::from_str("{\"path\":[1,0],\"opacity\":0.25}").unwrap();
        assert_eq!(ok, SymbolOverride { path: vec![1, 0], opacity: Some(0.25), ..Default::default() });
    }
}
