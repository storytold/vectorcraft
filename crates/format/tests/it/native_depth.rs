//! `.vectorcraft` files nested past the limit: what names the objects merged away forgets them.

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_doc::{Appearance, Document, ExportAsset, MAX_DEPTH, Node, NodeId, SavedSelection};
use vectorcraft_format::{load_file, save};

/// A compound shape at the limit is read as one path. Its member is gone from saved selections,
/// assets and variable bindings, which keep the objects that are left.
#[test]
fn a_member_merged_into_a_compound_shape_is_forgotten() {
    let (shape, member, front) = (NodeId(700), NodeId(701), NodeId(702));
    let square = |id, x: f64| Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()));
    let mut art = Node::group(shape, vec![square(member, 0.0), square(front, 5.0)]);
    art.extras_mut().compound_shape = true;
    // The shape is MAX_DEPTH deep: in the layer and the groups around it.
    let art = (0..MAX_DEPTH as u64 - 2).fold(Arc::new(art), |art, i| Arc::new(Node::group(NodeId(100 + i), vec![art])));
    let mut d = Document::new(100.0, 100.0);
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(art);
    d.saved_selections = vec![SavedSelection { name: "Both".into(), objects: vec![member, shape] }].into();
    let asset = |id, nodes| ExportAsset { id, name: format!("Asset {id}"), nodes, format_3d: None };
    d.assets = vec![asset(1, vec![member]), asset(2, vec![shape, member])];
    for id in [member, shape] {
        d.variables.bindings.insert(id, ["shown".to_string()].into());
    }

    let back = load_file(&save(&d, false)).unwrap();
    assert_eq!(back.depth_notes.len(), 1, "{:?}", back.depth_notes);
    let d = back.doc;
    assert!(d.node(member).is_none() && d.node(shape).is_some_and(|n| n.path_data().is_some()));
    assert_eq!(d.saved_selections[0].objects, [shape]);
    assert_eq!(d.assets, [asset(2, vec![shape])]);
    assert_eq!(d.variables.bindings.keys().copied().collect::<Vec<_>>(), [shape]);
}
