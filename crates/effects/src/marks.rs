//! Effect → Crop Marks: live trim marks in the Registration colour around the object, which follow
//! it as it moves or changes size. The renderer, the exporters ([`crate::bake_document`]) and
//! Expand Appearance draw the object as [`crop_marks_art`].

use std::sync::Arc;

use vectorcraft_doc::Node;
use vectorcraft_doc::marks::{MarkStyle, TrimMarks};

/// The effect id.
pub const CROP_MARKS: &str = "cropMarks";

/// Does `n` carry a visible Crop Marks effect?
pub fn has_crop_marks(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && e.id == CROP_MARKS)
}

/// The art of an object with Crop Marks: a group (with the object's id, name and transparency) of
/// the object itself, without the effect, and the marks around its visual bounds (the last Crop
/// Marks effect's style). `None` without a visible Crop Marks effect.
pub fn crop_marks_art(n: &Node) -> Option<Node> {
    let fx = n.appearance.effects.iter().rev().find(|e| e.visible && e.id == CROP_MARKS)?;
    let style = fx.params.get("style").and_then(|v| v.as_str()).and_then(MarkStyle::parse).unwrap_or_default();
    let bounds = n.visual_bounds()?;
    let marks = TrimMarks::of(style).group(bounds, &mut || n.id);
    let mut object = n.clone();
    object.appearance.effects.retain(|e| e.id != CROP_MARKS);
    // The group takes over the object's identity, hidden state, lock, transparency, mask and link:
    // shown or unlocked again, so are the object and its marks. A layer in it keeps its lock, which
    // the exporters read on layers alone.
    let mut g = Node::group(n.id, vec![]);
    (g.visible, g.locked) = (n.visible, n.locked);
    object.visible = true;
    object.locked &= object.is_layer();
    g.name = object.name.take();
    g.opacity = std::mem::replace(&mut object.opacity, 1.0);
    g.blend = std::mem::take(&mut object.blend);
    g.isolate = std::mem::take(&mut object.isolate);
    g.extras_mut().mask = object.extras_mut().mask.take();
    g.extras_mut().design_mask_link = object.extras_mut().design_mask_link.take();
    // The group of a graph's copy of a design is still that copy, so its mask follows the graph.
    if n.extras().graph_design_art {
        g.extras_mut().graph_design_art = true;
    }
    // The group carries the attributes. The object keeps tool data and slice options so the slice
    // follows the object's bounds without the marks.
    crate::reshape::move_attributes(&mut object, &mut g);
    if g.extras().slice.is_some() {
        object.extras_mut().slice = g.extras_mut().slice.take();
    }
    if let Some(ch) = g.children_mut() {
        *ch = vec![Arc::new(object), Arc::new(marks)];
    }
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, Effect, NodeId, SliceOptions};

    #[test]
    fn the_marks_surround_the_object_and_follow_it() {
        let mut n = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art());
        assert!(crop_marks_art(&n).is_none());
        n.opacity = 0.5;
        n.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({"style": "japanese"}), visible: true });
        let art = crop_marks_art(&n).unwrap();
        assert_eq!((art.id, art.opacity), (NodeId(7), 0.5));
        let [object, marks] = art.children().unwrap().as_slice() else { panic!() };
        assert!(object.appearance.effects.is_empty() && object.opacity == 1.0);
        assert_eq!(marks.children().unwrap().len(), 24, "Japanese marks");
        // Around the stroked bounds (0.5 outside the path), by the marks' reach.
        let reach = TrimMarks::of(MarkStyle::Japanese).reach() + 0.5;
        let b = art.visual_bounds().unwrap();
        assert!((b.x0 + reach).abs() < 2.0 && (b.x1 - 100.0 - reach).abs() < 2.0, "{b:?}");
        // Moved, the marks move along.
        n.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
        let b2 = crop_marks_art(&n).unwrap().visual_bounds().unwrap();
        assert!((b2.x0 - b.x0 - 40.0).abs() < 1e-6);
        // Hidden and locked, the group alone is.
        (n.visible, n.locked) = (false, true);
        let art = crop_marks_art(&n).unwrap();
        let [object, marks] = art.children().unwrap().as_slice() else { panic!() };
        assert_eq!([art.visible, object.visible, marks.visible], [false, true, true]);
        assert_eq!([art.locked, object.locked, marks.locked], [true, false, false]);
    }

    #[test]
    fn crop_marks_group_carries_attributes_and_the_object_keeps_its_slice() {
        let mut n = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art());
        n.edit_attrs(|attrs| {
            attrs.svg_id = Some("art".into());
            attrs.url = "https://example.com/art".into();
        });
        n.extras_mut().slice = Some(Box::new(SliceOptions { name: "art-slice".into(), ..Default::default() }));
        n.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });

        let art = crop_marks_art(&n).unwrap();
        let [object, _] = art.children().unwrap().as_slice() else { panic!() };
        assert_eq!(art.extras().attrs, n.extras().attrs);
        assert!(art.extras().slice.is_none());
        assert_eq!(object.extras().slice, n.extras().slice);
        assert!(object.extras().attrs.is_none());
    }

    /// A locked layer stays locked in the group with its marks.
    #[test]
    fn a_locked_layer_keeps_its_lock_among_its_marks() {
        let square = Node::path(NodeId(8), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art());
        let mut layer = Node::layer(NodeId(7), "Locked", vectorcraft_doc::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = vec![Arc::new(square)];
        layer.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });
        layer.locked = true;
        let art = crop_marks_art(&layer).unwrap();
        let [object, marks] = art.children().unwrap().as_slice() else { panic!() };
        assert!(object.is_layer());
        assert_eq!([art.locked, object.locked, marks.locked], [true, true, false]);
    }

    /// The unlinked mask of a graph's copy of a design moves with the graph when the copy has become
    /// its art with crop marks. The mask of another object, and of a copy outside a graph, stays.
    #[test]
    fn the_unlinked_mask_of_a_design_copy_with_crop_marks_follows_the_graph() {
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        for (in_graph, design) in [(true, true), (true, false), (false, true)] {
            let mut copy = square(1);
            let mut mask = vectorcraft_doc::OpacityMask::new(square(2), true);
            mask.linked = false;
            copy.extras_mut().mask = Some(Box::new(mask));
            copy.extras_mut().graph_design_art = design;
            copy.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });
            let mut graph = Node::group(NodeId(3), vec![Arc::new(crop_marks_art(&copy).unwrap())]);
            graph.extras_mut().graph = in_graph.then(Default::default);
            graph.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
            let mask = graph.children().unwrap()[0].extras().mask.as_deref().unwrap();
            let want = if in_graph && design { 40.0 } else { 0.0 };
            assert_eq!(mask.art.geometric_bounds().unwrap().x0, want, "in a graph: {in_graph}, a design's copy: {design}");
            assert!(!mask.linked, "the mask stays unlinked");
        }
    }
}
