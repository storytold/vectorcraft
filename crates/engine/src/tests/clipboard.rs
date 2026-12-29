//! Copy and paste between documents (resources, swatch conflicts) and paste placement (M4.22,
//! M4.23).

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node, NodeKind};

use crate::*;

include!("support/clipboard.rs");

/// A wedge's hidden fill does not set its legend label's color: the fill it shows does.
#[test]
fn a_hidden_wedge_fill_does_not_color_its_label() {
    let mut s = session();
    let csv = ",North,South\nP,1,1";
    let g = id_of(&s.execute("graph.create", &json!({"type": "pie", "x": 50, "y": 50, "width": 200, "height": 200, "csv": csv})).unwrap());
    s.execute("graph.setType", &json!({"id": g.0, "pieLegend": "wedges"})).unwrap();
    let mut n = node(&s, g).clone();
    // A hidden black fill above the light South wedge's fill.
    for c in n.children_mut().unwrap().iter_mut().filter(|c| c.extras().series_index == Some(1)) {
        for w in std::sync::Arc::make_mut(c).children_mut().unwrap().iter_mut() {
            let w = std::sync::Arc::make_mut(w);
            if let Some(vectorcraft_doc::AppearanceItem::Fill(f)) = w.appearance.items.iter().find(|it| it.is_fill()).cloned() {
                let hidden = vectorcraft_doc::FillLayer { paint: Paint::solid(Color::BLACK), visible: false, ..f };
                w.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(hidden));
            }
        }
    }
    crate::cmd::graph::plain_labels(&mut n, &|_| {});
    assert_eq!(south_label(&n), Some(Paint::solid(Color::BLACK)));
}

/// The fill of the label "South" in `n`.
fn south_label(n: &Node) -> Option<Paint> {
    let mut south = None;
    n.walk(&mut |m| {
        if let NodeKind::Text(t) = &m.kind
            && t.plain_text() == "South"
        {
            south = Some(t.first_style().fill.clone());
        }
    });
    south
}

fn pie_with_wedge_labels() -> Node {
    let mut s = session();
    let g = id_of(&s.execute("graph.create", &json!({"type": "pie", "width": 200, "height": 200, "csv": ",North,South\nP,1,1"})).unwrap());
    s.execute("graph.setType", &json!({"id": g.0, "pieLegend": "wedges"})).unwrap();
    node(&s, g).clone()
}

fn set_south_wedge_black(pie: &mut Node) {
    use std::sync::Arc;

    for group in pie.children_mut().unwrap().iter_mut().filter(|c| c.extras().series_index == Some(1)) {
        for wedge in Arc::make_mut(group).children_mut().unwrap() {
            Arc::make_mut(wedge).appearance.set_fill(Paint::solid(Color::BLACK));
        }
    }
}

/// The labels of a pie in an opacity mask that trees share follow its wedges in each tree whose pie changed, also
/// after a tree in which another pie did. The trees whose pie changed go on sharing the mask.
#[test]
fn a_pie_in_a_shared_mask_follows_its_wedges_in_each_tree() {
    use crate::cmd::graph::{RestoredMasks, follow_wedge_shades, wedge_shades};
    use std::sync::Arc;
    use vectorcraft_doc::OpacityMask;

    let mut pie = pie_with_wedge_labels();
    let g = pie.id;
    let was = wedge_shades(&pie)[&(vec![], g)].clone();
    set_south_wedge_black(&mut pie);
    let mut beside = pie.clone();
    beside.id = NodeId(9000);
    let beside_was = [((vec![], beside.id), was.clone())].into();
    let mask = OpacityMask::new(pie, true);
    let tree = |id, children| Node::group(NodeId(id), children).with_mask(Some(Box::new(mask.clone())));
    let mut trees = [tree(9001, vec![Arc::new(beside)]), tree(9002, vec![]), tree(9003, vec![])];
    let mut masks = RestoredMasks::default();
    let second_was = [((vec![trees[1].id], g), was.clone())].into();
    let third_was = [((vec![trees[2].id], g), was)].into();
    for (tree, was) in trees.iter_mut().zip([&beside_was, &second_was, &third_was]) {
        follow_wedge_shades(tree, was, vectorcraft_doc::ColorMode::Rgb, &mut masks);
    }
    let arts = trees.map(|tree| Arc::clone(&tree.extras().mask.as_deref().unwrap().art));
    let [black, white] = [Color::BLACK, Color::WHITE].map(|color| Some(Paint::solid(color)));
    assert_eq!(arts.each_ref().map(|art| south_label(art)), [black, white.clone(), white]);
    assert!(Arc::ptr_eq(&arts[1], &arts[2]));
}

/// A pie beside the masked objects that has the id of the pie in their mask does not hide that pie's change.
#[test]
fn a_pie_in_a_shared_mask_follows_its_wedges_when_a_plain_pie_has_the_same_id() {
    use crate::cmd::graph::{RestoredMasks, follow_wedge_shades, wedge_shades};
    use std::sync::Arc;
    use vectorcraft_doc::OpacityMask;

    let pie = pie_with_wedge_labels();
    assert_eq!(south_label(&pie), Some(Paint::solid(Color::BLACK)));
    let mut plain = pie.clone();
    set_south_wedge_black(&mut plain);
    let mut mask = OpacityMask::new(pie, true);
    let masked = |id| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone()))));
    let mut tree = Node::group(NodeId(9000), vec![masked(9001), Arc::new(plain), masked(9002)]);
    let was = wedge_shades(&tree);

    set_south_wedge_black(Arc::make_mut(&mut mask.art));
    for child in tree.children_mut().unwrap().iter_mut().filter(|child| child.extras().mask.is_some()) {
        Arc::make_mut(child).extras_if_any().unwrap().mask.as_mut().unwrap().art = Arc::clone(&mask.art);
    }
    follow_wedge_shades(&mut tree, &was, vectorcraft_doc::ColorMode::Rgb, &mut RestoredMasks::default());

    let children = tree.children().unwrap();
    let masked_pie = &children[0].extras().mask.as_ref().unwrap().art;
    assert_eq!(south_label(masked_pie), Some(Paint::solid(Color::WHITE)));
}
