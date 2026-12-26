use std::sync::Arc;

use vectorcraft_doc::{Node, comparable_art};

mod tests {
    use super::*;

    #[test]
    fn comparable_art_distinguishes_stale_blend_matches() {
        use vectorcraft_doc::blend::{blend_expand, blend_matches};
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, NodeId, NodeKind};

        let group = |id: u64, x: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0));
            let children = (1..=2).map(|i| Arc::new(Node::path(NodeId(id + i), path.clone(), Appearance::default_art()))).collect();
            Arc::new(Node::group(NodeId(id), children))
        };
        let keys = vec![group(1, 0.0), group(4, 20.0)];
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let mut spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        for contour in &mut spec.matches[0].contours {
            contour.start = (contour.start + 1) % contour.anchors[1];
        }
        assert_eq!(blend_matches(&keys, &spec), spec.matches);

        // The members have identical art but distinct IDs, so swapping them changes match
        // validity while leaving the ID-normalized keys equal.
        let mut edited = keys.clone();
        Arc::make_mut(&mut edited[1]).children_mut().unwrap().swap(0, 1);
        assert_eq!(comparable_art(&keys[1]), comparable_art(&edited[1]));
        assert_eq!(blend_matches(&edited, &spec), blend_matches(&edited, &plain));
        let original_steps = blend_expand(&keys, &spec);
        let edited_steps = blend_expand(&edited, &spec);
        assert_ne!(comparable_art(&original_steps[1]), comparable_art(&edited_steps[1]));

        let original = Node::new(NodeId(7), NodeKind::Blend { children: keys, spec: Box::new(spec.clone()) });
        let edited = Node::new(NodeId(7), NodeKind::Blend { children: edited, spec: Box::new(spec) });
        assert_ne!(comparable_art(&original), comparable_art(&edited));
    }

    #[test]
    fn comparable_art_renumbers_stored_blend_matches() {
        use vectorcraft_doc::{Appearance, BlendSpec, NodeId, NodeKind};

        let art = |offset: u64| {
            let children = [0_u64, 1]
                .into_iter()
                .map(|i| {
                    let x = i as f64 * 20.0;
                    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0));
                    let member = Arc::new(Node::path(NodeId(offset + 2 * i), path, Appearance::default_art()));
                    Arc::new(Node::group(NodeId(offset + 2 * i + 1), vec![member]))
                })
                .collect::<Vec<_>>();
            let mut spec = BlendSpec::default();
            spec.matches = vectorcraft_doc::blend::blend_matches(&children, &spec);
            assert!(!spec.matches[0].members.is_empty());
            Node::new(NodeId(offset + 4), NodeKind::Blend { children, spec: Box::new(spec) })
        };
        let a = art(1);
        let b = art(10);
        assert_ne!(a, b);
        assert_eq!(comparable_art(&a), comparable_art(&b));
        let numbered = comparable_art(&a);
        let NodeKind::Blend { children, spec } = &numbered.kind else { panic!("expected a blend") };
        assert_eq!(spec.matches[0].keys, [children[0].id, children[1].id], "the matches name the renumbered keys");
        assert_eq!(spec.matches, vectorcraft_doc::blend::blend_matches(children, spec));
    }
}
