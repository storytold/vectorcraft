//! Pattern swatches, pattern editing mode and Repeat, driven through `Session::execute`.

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

include!("support/pattern.rs");

/// Type in the unlinked mask of a graph's copy of a design has its tiles moved with the graph's, and
/// out of a graph they stay.
#[test]
fn transforms_of_patterns_alone_reach_type_in_the_masks_of_graph_designs() {
    for in_graph in [true, false] {
        let mut s = session();
        make_dots(&mut s);
        let id = patterned_type(&mut s);
        let copy = rect(&mut s, 200.0, 200.0, 50.0, 50.0);
        let before = node(&s, id);
        sel(&mut s, &[copy]);
        let graph = id_of(&s.execute("object.group", &json!({})).unwrap());
        edit_node(&mut s, copy, |n| {
            let mut e = n.extras_mut();
            e.graph_design_art = true;
            e.mask = Some(Box::new(vectorcraft_doc::OpacityMask { linked: false, ..vectorcraft_doc::OpacityMask::new(before.clone(), true) }));
        });
        edit_node(&mut s, graph, |n| n.extras_mut().graph = in_graph.then(Box::default));
        let moves = [(graph, Affine::translate((5.0, 7.0)))];
        crate::cmd::transform_character_tiles(std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc), &moves);
        let m = if in_graph { moves[0].1 } else { Affine::IDENTITY };
        assert_only_tiles_moved(&node(&s, copy).extras().mask.as_ref().unwrap().art, &before, m, &format!("in a graph: {in_graph}"));
    }
}
