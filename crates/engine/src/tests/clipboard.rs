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
    let mut south = None;
    n.walk(&mut |m| {
        if let NodeKind::Text(t) = &m.kind
            && t.plain_text() == "South"
        {
            south = Some(t.first_style().fill.clone());
        }
    });
    assert_eq!(south, Some(Paint::solid(Color::BLACK)));
}
