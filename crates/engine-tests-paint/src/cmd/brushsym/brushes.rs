use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_engine::cmd::brush_targets;

mod tests {
    use super::*;
    use craft_geom::PathData;
    use vectorcraft_doc::Appearance;

    fn path(d: &mut Document) -> Node {
        Node::path(d.alloc_id(), PathData::default(), Appearance::default())
    }

    fn compound(d: &mut Document, children: Vec<Node>) -> Node {
        Node::new(d.alloc_id(), NodeKind::Compound { children: children.into_iter().map(Arc::new).collect(), rule: Default::default() })
    }

    fn add(d: &mut Document, node: Node) -> NodeId {
        let layer = d.layers.first().map(|l| l.id);
        d.insert(layer, usize::MAX, node).unwrap()
    }

    #[test]
    fn brush_targets_list_each_target_once_in_first_reached_order() {
        let mut d = Document::new(400.0, 300.0);
        let a = path(&mut d);
        let a = add(&mut d, a);
        let mut guide = path(&mut d);
        if let NodeKind::Path { guide: g, .. } = &mut guide.kind {
            *g = true;
        }
        let guide = add(&mut d, guide);
        let mut clip = path(&mut d);
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let clip = add(&mut d, clip);
        // A group holding a path and a compound path of two members.
        let p1 = path(&mut d);
        let p1_id = p1.id;
        let (m1, m2) = (path(&mut d), path(&mut d));
        let m1_id = m1.id;
        let cp1 = compound(&mut d, vec![m1, m2]);
        let cp1_id = cp1.id;
        let group = Node::group(d.alloc_id(), vec![Arc::new(p1), Arc::new(cp1)]);
        let group = add(&mut d, group);
        // A compound path holding a compound path.
        let m3 = path(&mut d);
        let cp3 = compound(&mut d, vec![m3]);
        let cp3_id = cp3.id;
        let cp2 = compound(&mut d, vec![cp3]);
        let cp2 = add(&mut d, cp2);

        // A compound shape holding a group of a path.
        let m4 = path(&mut d);
        let m4_id = m4.id;
        let inner = Node::group(d.alloc_id(), vec![Arc::new(m4)]);
        let mut shape = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
        shape.extras_mut().compound_shape = true;
        let shape = add(&mut d, shape);

        let ids = [cp1_id, a, group, p1_id, a, guide, clip, m1_id, cp2, cp3_id, m4_id, shape, NodeId(u64::MAX)];
        let got = brush_targets(&d, &ids);
        assert_eq!(got, [cp1_id, a, p1_id, cp2, shape], "repeats keep their first place; guides and clipping paths are left out");
        assert!(brush_targets(&d, &[]).is_empty());
        for (id, compound) in [(m1_id, cp1_id), (cp3_id, cp2), (m4_id, shape)] {
            assert_eq!(brush_targets(&d, &[id]), [compound], "an object in a compound stands for the outermost one");
        }

        // Many paths in groups, each group listed with some of its members.
        let (mut ids, mut want) = (vec![], vec![]);
        for _ in 0..50 {
            let members: Vec<Node> = (0..20).map(|_| path(&mut d)).collect();
            let member_ids: Vec<NodeId> = members.iter().map(|m| m.id).collect();
            let g = Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect());
            let g = add(&mut d, g);
            ids.push(member_ids[7]);
            ids.push(g);
            ids.push(member_ids[3]);
            want.push(member_ids[7]);
            want.extend(member_ids.iter().copied().filter(|id| *id != member_ids[7]));
        }
        assert_eq!(brush_targets(&d, &ids), want, "the member given first, then the rest of its group");
    }
}
