//! Commands that remove, insert or copy many objects, and an Alt-drag that copies them, each walk
//! the document's tree a few times on one layer of 25,000 to 100,000 objects, and objects in two
//! layers and inside a group keep their order and ids. Selecting objects one at a time looks up
//! only the added ones.

use std::sync::Arc;
use std::time::Duration;

use craft_geom::{Rect, shapes};
use serde_json::json;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind};

use crate::*;

include!("support/large_edits.rs");

/// Taking a group of 10,000 squares out of a selection that keeps two squares reads the two
/// squares' paints again instead of taking the group's 10,000 out of them.
#[test]
fn deselecting_a_large_group_reads_the_objects_left() {
    let mut s = session(3, |d, k| match k {
        0 => Node::group(d.alloc_id(), (0..10_000).map(|i| Arc::new(square(d, i + 2))).collect()),
        _ => square(d, k - 1),
    });
    let ids = layer(&s, 0);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.add", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    assert!(selected(&s, &ids));
    let read = || crate::cmd::PAINTS_READ.with(std::cell::Cell::get);
    let before = read();
    s.execute("select.toggle", &json!({"id": ids[0].0})).unwrap();
    assert!(selected(&s, &ids[1..]));
    let fills = read() - before;
    assert!(fills <= 100, "read or took out {fills} fills");
}

/// Taking a group of one square out of a selection that keeps a group of 10,000 squares takes the
/// one square out of the paints instead of reading the 10,000 again.
#[test]
fn deselecting_a_small_group_beside_a_large_one_takes_out_only_its_objects() {
    let mut s = session(2, |d, k| match k {
        0 => Node::group(d.alloc_id(), vec![Arc::new(square(d, 0))]),
        _ => Node::group(d.alloc_id(), (0..10_000).map(|i| Arc::new(square(d, i + 1))).collect()),
    });
    let ids = layer(&s, 0);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.add", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    assert!(selected(&s, &ids));
    let read = || crate::cmd::PAINTS_READ.with(std::cell::Cell::get);
    let before = read();
    s.execute("select.toggle", &json!({"id": ids[0].0})).unwrap();
    assert!(selected(&s, &ids[1..]));
    let fills = read() - before;
    assert!(fills <= 100, "read or took out {fills} fills");
}

/// Taking a type object of 10,000 runs out of a selection that keeps two squares reads the two
/// squares' stroke weights again instead of taking the 10,000 run weights out of them.
#[test]
fn deselecting_type_of_many_runs_reads_the_objects_left() {
    let mut s = session(3, |d, k| match k {
        0 => {
            let style = vectorcraft_doc::CharStyle::default();
            let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(10.0, 40.0), "x", style.clone());
            t.runs = (0..10_000).map(|_| vectorcraft_doc::TextRun::new("x", style.clone())).collect();
            Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
        }
        _ => square(d, k),
    });
    let ids = layer(&s, 0);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.add", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    assert!(selected(&s, &ids));
    let read = || crate::cmd::WEIGHTS_READ.with(std::cell::Cell::get);
    let before = read();
    s.execute("select.toggle", &json!({"id": ids[0].0})).unwrap();
    assert!(selected(&s, &ids[1..]));
    let weights = read() - before;
    assert!(weights <= 100, "read or took out {weights} stroke weights");
}

#[test]
fn toggling_objects_with_selected_characters_reuses_the_stroke_weight_tally() {
    let mut s = session(3, |d, k| match k {
        0 => {
            let style = vectorcraft_doc::CharStyle {
                stroke: vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                stroke_width: 1.0,
                ..Default::default()
            };
            let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(10.0, 15.0), "Text", style);
            Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
        }
        1 => Node::group(d.alloc_id(), (0..128).map(|i| Arc::new(square(d, i))).collect()),
        _ => {
            let mut extra = square(d, k);
            extra.appearance.stroke_mut().unwrap().width = 5.0;
            extra
        }
    });
    let ids = layer(&s, 0);
    s.execute("select.set", &json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
    s.select_tool("type", Default::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": ids[0].0, "anchor": 0, "caret": 1}));
    assert!(s.proxy_text_selection().is_some());
    let paths_read = || crate::cmd::ENCLOSURE_NODES_READ.with(std::cell::Cell::get);
    let weights_read = || crate::cmd::WEIGHTS_READ.with(std::cell::Cell::get);
    let (paths_before, weights_before) = (paths_read(), weights_read());
    for expected in [3.0, 1.0, 3.0, 1.0] {
        s.paint.stroke_width = 3.0;
        s.execute("select.toggle", &json!({"id": ids[2].0})).unwrap();
        assert!(s.proxy_text_selection().is_some());
        assert_eq!(s.paint.stroke_width, expected);
    }
    assert_eq!(paths_read(), paths_before, "toggling one square should not walk the selected group's paths");
    assert_eq!(weights_read() - weights_before, 4, "only the toggled square's weight should be read each time");
}
