//! The 3D effects that a plug-in's output makes build again although it gives none of them: those an
//! object keeps while the output changes its shape, those of the groups and layers around changed
//! and new objects, and those a new object takes from the current look. Their work counts toward the
//! limits of the output ([`MappedArt`]) with that of the 3D effects the output gives.

use std::collections::HashSet;

use vectorcraft_color::{GradientKind, GradientPaint, Paint};
use vectorcraft_doc::placed_document::with_previews;
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeId, NodeKind, TextObject};
use vectorcraft_render::effects;

use super::mapped_art::{MappedArt, names};
use crate::cmd::Result;

/// The place of an effect: at an index of the effects of an appearance item, or of the object itself
/// when the item is `None`.
type Place = (Option<usize>, usize);

/// Is `e` a 3D effect that draws?
fn draws_three_d(e: &Effect) -> bool {
    e.visible && effects::is_three_d(&e.id)
}

/// Is `n` a guide path, or a compound path of guide paths?
fn is_guide(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { guide, .. } => *guide,
        NodeKind::Compound { children, .. } => !children.is_empty() && children.iter().all(|c| is_guide(c)),
        _ => false,
    }
}

/// The places of the 3D effects that draw on the visible fills and strokes of `n`.
fn on_items(n: &Node) -> impl Iterator<Item = Place> + '_ {
    let items = n.appearance.items.iter().enumerate().filter(|(_, item)| item.visible());
    items.flat_map(|(i, item)| {
        let own = item.effects().iter().enumerate().filter(|(_, e)| draws_three_d(e));
        own.map(move |(j, _)| (Some(i), j))
    })
}

/// The places of all 3D effects that draw on `n`.
fn on_node(n: &Node) -> Vec<Place> {
    let own = n.appearance.effects.iter().enumerate().filter(|(_, e)| draws_three_d(e));
    own.map(|(j, _)| (None, j)).chain(on_items(n)).collect()
}

/// Do the effects `a` and `b` give an object the same shape: are those that draw the same, raster
/// effects (shadows among them) and color adjustments aside?
fn same_effects(a: &[Effect], b: &[Effect]) -> bool {
    let shapes = |e: &&Effect| e.visible && !effects::is_raster(&e.id) && !effects::is_adjustment(&e.id);
    a.iter().filter(shapes).eq(b.iter().filter(shapes))
}

/// The places of the 3D effects that `n` has kept since it was `was` and that build from another
/// shape now: `reshaped` says that its own shape is another one ([`same_shape`]), and its effects may
/// give it another one before its 3D effect. The object's effects shape its fills and strokes too, so
/// a 3D effect on one of those builds again when any of them differs.
fn kept(was: &Node, n: &Node, reshaped: bool) -> Vec<Place> {
    let (had, has) = (&was.appearance.effects, &n.appearance.effects);
    let same_before = |j: usize, e: &Effect| {
        let k = had.iter().position(|h| h == e).unwrap_or(had.len());
        same_effects(had.get(..k).unwrap_or(had), has.get(..j).unwrap_or(has))
    };
    let own = has.iter().enumerate().filter(|(j, e)| draws_three_d(e) && (reshaped || !same_before(*j, e))).map(|(j, _)| (None, j));
    let again = reshaped || !same_effects(had, has);
    own.chain(on_items(n).filter(|_| again)).collect()
}

/// Gives `paint` the value of `was` when both are solids, both are patterns, or both use the same
/// kind of gradient with the same behavior across Transform copies.
fn uncolor(paint: &mut Paint, was: &Paint) {
    let same_kind = match (&*paint, was) {
        (Paint::Solid { .. }, Paint::Solid { .. }) | (Paint::Pattern { .. }, Paint::Pattern { .. }) => true,
        (Paint::Gradient(a), Paint::Gradient(b)) => {
            let moves_with_copy = |g: &GradientPaint| {
                !g.gradient.stops.is_empty() && g.gradient.kind != GradientKind::Freeform && g.contour().is_none_or(|c| c.distance != 0.0)
            };
            a.gradient.kind == b.gradient.kind && moves_with_copy(a) == moves_with_copy(b)
        }
        _ => false,
    };
    if same_kind {
        paint.clone_from(was);
    }
}

/// Do `a` and `b` have the same outlines after ignoring same-kind paint changes?
fn same_type(a: &TextObject, b: &TextObject) -> bool {
    let mut b = b.clone();
    for (run, was) in b.runs.iter_mut().zip(&a.runs) {
        uncolor(&mut run.style.fill, &was.style.fill);
        uncolor(&mut run.style.stroke, &was.style.stroke);
    }
    *a == b
}

/// Do the fills or strokes `a` and `b` paint the same outline after ignoring same-kind paint changes?
fn same_outline(a: &AppearanceItem, b: &AppearanceItem) -> bool {
    let mut b = b.clone();
    uncolor(b.paint_mut(), a.paint());
    *a == b
}

/// Do `was` and `n`, an object before and after an output, have the same shape for a 3D effect: the
/// same geometry, fills and strokes, and whether the object has any opacity? Live-effect plug-ins
/// receive the actual paints, so same-kind paint changes count when one is visible on the object.
fn same_shape(was: &Node, n: &Node) -> bool {
    if (was.opacity > 0.0) != (n.opacity > 0.0) {
        return false;
    }
    let ignore_color = !effects::has_plugin_effect(was) && !effects::has_plugin_effect(n);
    let geometry = match (&was.kind, &n.kind) {
        (NodeKind::Path { path: a, rule: r, .. }, NodeKind::Path { path: b, rule: s, .. }) => a == b && r == s,
        (NodeKind::Text(a), NodeKind::Text(b)) => a == b || (ignore_color && same_type(a, b)),
        (a, b) => a == b,
    };
    let (a, b) = (&was.appearance.items, &n.appearance.items);
    geometry && (a == b || (ignore_color && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a == b || same_outline(a, b))))
}

/// The 3D effects in `doc` of the groups and layers that object `id` is in in `place`, the same
/// document or the one before. A recoloring starts counting at the first visible live-effect
/// plug-in. Counting stops at the first ancestor already in `seen`.
fn above<'d>(place: &Document, doc: &'d Document, id: NodeId, seen: &mut HashSet<NodeId>, recolored: bool) -> Vec<(&'d Node, Place)> {
    let up = place.ancestry(id).unwrap_or_default().into_iter().rev().skip(1);
    let up = up.skip_while(|up| recolored && !doc.node(*up).is_some_and(effects::has_plugin_effect));
    let groups = up.take_while(|up| seen.insert(*up)).filter_map(|up| doc.node(up));
    groups.flat_map(|g| on_node(g).into_iter().map(move |at| (g, at))).collect()
}

impl MappedArt {
    /// Counts the 3D effects that the output whose resulting objects are `ids` makes build again in
    /// `doc`, the document it was applied to, and that were not counted when they were admitted:
    /// those an object keeps with another shape, and those of the groups and layers around each
    /// object that is new, deleted or changed what they build from. `old` is the document before, with
    /// the objects of it that the output could change or delete. Each effect counts once. An error
    /// when the output takes more than the limits with them ([`MappedArt::within_geometry`],
    /// [`MappedArt::charge`]). An effect that can't be built from its new shape is no error: the
    /// object is drawn without it, as after a command that edits the path.
    pub(crate) fn check_reshaped(&self, old: Option<(&Document, &[NodeId])>, doc: &Document, ids: &[NodeId]) -> Result<()> {
        let mut deleted: HashSet<NodeId> = old.map(|(_, inputs)| inputs.iter().copied().collect()).unwrap_or_default();
        let admitted = self.admitted.borrow();
        let mut again: Vec<(&Node, Place)> = vec![];
        // The groups and layers whose members changed.
        let mut around: HashSet<NodeId> = HashSet::new();
        for &id in ids {
            let Some(n) = doc.node(id) else { continue };
            // Looking up a new object in the old document walks the whole document.
            let was = if deleted.remove(&id) { old.and_then(|(d, _)| d.node(id)) } else { None };
            let guide = is_guide(n);
            let mut recolored = false;
            if let Some(was) = was {
                let reshaped = !same_shape(was, n);
                if !guide && !admitted.contains(&id) {
                    again.extend(kept(was, n, reshaped).into_iter().map(|at| (n, at)));
                }
                if !reshaped && is_guide(was) == guide && same_effects(&was.appearance.effects, &n.appearance.effects) {
                    recolored = was.appearance.items != n.appearance.items
                        || matches!((&was.kind, &n.kind), (NodeKind::Text(a), NodeKind::Text(b)) if a != b);
                    if !recolored {
                        continue;
                    }
                }
            }
            // The groups around an object build nothing from it while it is a guide.
            if guide && was.is_none_or(is_guide) {
                continue;
            }
            again.extend(above(doc, doc, id, &mut around, recolored));
        }
        if let Some((old, inputs)) = old {
            for &id in inputs.iter().filter(|id| deleted.contains(*id)) {
                if old.node(id).is_some_and(is_guide) {
                    continue;
                }
                again.extend(above(old, doc, id, &mut around, false));
            }
        }
        self.build_again(doc, &again)
    }

    /// Counts the 3D effects of `ids`, new objects of the output that took them from the current
    /// look, as [`MappedArt::check_reshaped`] counts the ones objects keep.
    pub(crate) fn check_looks(&self, doc: &Document, ids: &[NodeId]) -> Result<()> {
        let nodes = ids.iter().filter_map(|id| doc.node(*id)).filter(|n| !is_guide(n));
        let again: Vec<(&Node, Place)> = nodes.flat_map(|n| on_node(n).into_iter().map(move |at| (n, at))).collect();
        self.build_again(doc, &again)
    }

    /// Builds the 3D effects `again` of objects of `doc` within what the output has left.
    fn build_again(&self, doc: &Document, again: &[(&Node, Place)]) -> Result<()> {
        if again.is_empty() {
            return Ok(());
        }
        // Reopening a placed document can read its links. Use kept reads and saved previews.
        let mounted = with_previews(|| doc.with_read_resources());
        let within = mounted.as_ref().unwrap_or(doc);
        for &(n, at) in again {
            let (item, index) = at;
            let list = match item {
                Some(i) => n.appearance.items.get(i).map(AppearanceItem::effects),
                None => Some(&n.appearance.effects),
            };
            let Some(e) = list.and_then(|list| list.get(index)) else { continue };
            // A plug-in effect is given the paints, which a Duotone on a fill or stroke links to a swatch of the document.
            let reads = !names(&e.params).is_empty()
                || effects::has_plugin_effect(n)
                || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
            let before = effects::graphics_work();
            let built = self.within_geometry(|| {
                with_previews(|| {
                    // Only the work counts. An effect that cannot build from the shape does not draw.
                    let _ = effects::validate_three_d_at_in(reads.then_some(within), n, &e.id, &e.params, at);
                    Ok(())
                })
            });
            let counted = built.and_then(|()| self.charge(effects::graphics_work().saturating_sub(before)));
            counted.map_err(|why| super::err(vectorcraft_plugins::Error::Output(format!("object {}: {why}", n.id.0))))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_color::{Color, ContourGradient, Gradient, GradientStop};
    use vectorcraft_doc::{Appearance, CharStyle};

    use super::*;

    fn paint(hex: &str) -> Paint {
        Paint::solid(Color::from_hex(hex).unwrap())
    }

    fn triangle(width: f64) -> PathData {
        PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(width, 0.0), Point::new(0.0, 10.0)], true))
    }

    /// Colors do not change the shape of an object, and its path, its stroke's weight and the number
    /// of its paints do.
    #[test]
    fn a_shape_is_the_same_in_other_colors_only() {
        let mut d = Document::new(100.0, 100.0);
        let id = d.alloc_id();
        let drawn = |width: f64, look: Appearance| Node::path(id, triangle(width), look);
        let was = drawn(10.0, Appearance::basic(paint("#ff0000"), paint("#0000ff"), 1.0));
        assert!(same_shape(&was, &drawn(10.0, Appearance::basic(paint("#00ff00"), paint("#ffff00"), 1.0))));
        assert!(!same_shape(&was, &drawn(11.0, Appearance::basic(paint("#ff0000"), paint("#0000ff"), 1.0))), "another path");
        assert!(!same_shape(&was, &drawn(10.0, Appearance::basic(paint("#ff0000"), paint("#0000ff"), 2.0))), "a heavier stroke");
        assert!(!same_shape(&was, &drawn(10.0, Appearance::basic(Paint::None, paint("#0000ff"), 1.0))), "no fill");
    }

    #[test]
    fn repainting_counts_for_a_kept_solid_with_a_visible_plugin() {
        let mut d = Document::new(100.0, 100.0);
        let id = d.alloc_id();
        let drawn = |fill| Node::path(id, triangle(10.0), Appearance::basic(fill, Paint::None, 0.0));
        let mut was = drawn(paint("#ff0000"));
        let mut n = drawn(paint("#00ff00"));
        let plugin = Effect { id: vectorcraft_plugins::effect::effect_id("test.repaint"), params: serde_json::Value::Null, visible: true };
        let solid = effects::new_effect("threeD.extrude", &serde_json::json!({"depth": 20})).unwrap();
        was.appearance.effects.extend([plugin.clone(), solid.clone()]);
        n.appearance.effects.extend([plugin, solid]);
        assert_eq!(kept(&was, &n, !same_shape(&was, &n)), [(None, 1)]);
        was.appearance.effects[0].visible = false;
        n.appearance.effects[0].visible = false;
        assert!(kept(&was, &n, !same_shape(&was, &n)).is_empty());

        let gradient = |kind, hex, distance: Option<f64>| {
            let stops = vec![GradientStop::new(0.0, Color::from_hex(hex).unwrap()), GradientStop::new(1.0, Color::WHITE)];
            let mut paint = GradientPaint::new(Gradient::new(kind, stops));
            paint.contour = distance.map(|distance| ContourGradient { distance, ..Default::default() });
            drawn(Paint::Gradient(Box::new(paint)))
        };
        let linear = gradient(GradientKind::Linear, "#ff0000", None);
        let recolored = gradient(GradientKind::Linear, "#00ff00", None);
        let freeform = gradient(GradientKind::Freeform, "#00ff00", None);
        assert!(same_shape(&linear, &recolored));
        assert!(!same_shape(&linear, &freeform));
        let flat = gradient(GradientKind::Contour, "#00ff00", Some(0.0));
        let contour = gradient(GradientKind::Contour, "#00ff00", Some(10.0));
        assert!(!same_shape(&flat, &contour));
    }

    #[test]
    fn recoloring_counts_from_the_first_ancestor_with_a_visible_plugin() {
        use std::sync::Arc;

        let mut d = Document::new(100.0, 100.0);
        let (id, inner_id, outer_id) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let layer = d.layers[0].id;
        let solid = effects::new_effect("threeD.extrude", &serde_json::json!({"depth": 20})).unwrap();
        let path = Node::path(id, triangle(10.0), Appearance::basic(paint("#ff0000"), Paint::None, 0.0));
        let mut inner = Node::group(inner_id, vec![Arc::new(path)]);
        inner.appearance.effects.push(solid.clone());
        let mut outer = Node::group(outer_id, vec![Arc::new(inner)]);
        outer.appearance.effects.push(Effect {
            id: vectorcraft_plugins::effect::effect_id("test.repaint"),
            params: serde_json::Value::Null,
            visible: true,
        });
        outer.appearance.effects.push(solid.clone());
        d.node_mut(layer).unwrap().appearance.effects.push(solid);
        d.insert(Some(layer), usize::MAX, outer).unwrap();

        let mut seen = HashSet::new();
        let counted = above(&d, &d, id, &mut seen, true);
        assert_eq!(counted.iter().map(|(n, at)| (n.id, *at)).collect::<Vec<_>>(), [(outer_id, (None, 1)), (layer, (None, 0))]);
        let counted = above(&d, &d, id, &mut seen, false);
        assert_eq!(counted.iter().map(|(n, at)| (n.id, *at)).collect::<Vec<_>>(), [(inner_id, (None, 0))]);
    }

    #[test]
    fn only_opacity_changes_across_zero_count_for_a_kept_solid() {
        let mut d = Document::new(100.0, 100.0);
        let mut was = Node::path(d.alloc_id(), triangle(10.0), Appearance::basic(paint("#ff0000"), Paint::None, 0.0));
        was.appearance.effects.push(effects::new_effect("threeD.extrude", &serde_json::json!({"depth": 20})).unwrap());
        let mut n = was.clone();
        n.opacity = 0.5;
        assert!(kept(&was, &n, !same_shape(&was, &n)).is_empty());
        n.opacity = 0.0;
        assert_eq!(kept(&was, &n, !same_shape(&was, &n)), [(None, 0)]);
        assert_eq!(kept(&n, &was, !same_shape(&n, &was)), [(None, 0)]);
    }

    /// Type keeps its shape in other colors, and does not with other text.
    #[test]
    fn type_has_the_same_shape_in_other_colors_only() {
        let mut d = Document::new(100.0, 100.0);
        let id = d.alloc_id();
        let set = |text: &str, hex: &str| {
            let style = CharStyle { fill: paint(hex), ..CharStyle::default() };
            Node::new(id, NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 0.0), text, style))))
        };
        let was = set("Hi", "#ff0000");
        assert!(same_shape(&was, &set("Hi", "#00ff00")));
        assert!(!same_shape(&was, &set("Ho", "#ff0000")));
    }
}
