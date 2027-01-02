//! Brushes and brushed strokes in opacity masks that objects share, in one another: a search looks at the art of
//! each mask once, and a new brush name leaves the mask shared.

use super::placed_libraries::{brushed, nib, place};
use super::*;
use vectorcraft_doc::shared_mask_art::{read_each, rows, shared_levels};
use vectorcraft_doc::{GraphSpec, ImageObject, PlacementOptions};

#[test]
fn brush_art_in_shared_masks_is_searched_for_what_it_uses() {
    let image = ImageObject {
        key: "art".into(),
        width: 4,
        height: 4,
        xf: Affine::IDENTITY,
        link: None,
        placement: PlacementOptions::default(),
        pixels: None,
    };
    let mut graph = rect_art(10.0, 4.0);
    graph.extras_mut().graph = Some(Box::new(GraphSpec::default()));
    let mut live = rect_art(10.0, 4.0);
    live.appearance.effects = vec![Effect { id: "distort.twist".into(), params: json!({ "angle": 30.0 }), visible: true }];
    let mut hidden = live.clone();
    hidden.appearance.effects[0].visible = false;
    let objects = [
        ("a path", rect_art(10.0, 4.0), [false; 4]),
        ("an image", Node::new(NodeId(0), NodeKind::Image(Box::new(image))), [true, true, false, false]),
        ("a graph", graph, [false, false, true, false]),
        ("an effect", live, [false, false, false, true]),
        ("a hidden effect", hidden, [false; 4]),
        ("a brushed path", brushed(&mut Document::new(1.0, 1.0), "Pen"), [true, false, false, false]),
    ];
    for (object, n, want) in &objects {
        for row in rows(&mut Document::new(1.0, 1.0), n) {
            let art = &row.art;
            let found = [uses_file(art), stored_art::holds_files(art), stored_art::holds_graph(art), reach::can_draw_effects(art)];
            assert_eq!(found, *want, "{object}, {}: uses its file, holds files, holds a graph, draws effects", row.name);
        }
    }
}

/// The strokes in the masks take the name that the brush of the placed file gets in the document, and the objects
/// go on sharing the masks.
#[test]
fn strokes_in_shared_masks_take_the_brush_of_their_placed_file() {
    let mut pen = brushed(&mut Document::new(1.0, 1.0), "Pen");
    pen.appearance.stroke_mut().unwrap().brush_placement = Some(Arc::from("join-shared-masks"));
    for row in rows(&mut Document::new(1.0, 1.0), &pen) {
        let mut doc = Document::new(100.0, 100.0);
        store(&mut doc, &[nib("Pen", 30.0)]);
        place(&mut doc, "join-shared-masks", &[nib("Pen", 10.0)], &["Pen"]);
        doc.layers.push(Arc::new(row.art));
        join_placed_brushes(&mut doc);
        let art = doc.layers.last().unwrap();
        let strokes = read_each(art, |n| brushed_strokes(n).next().map(|s| (s.brush.clone(), s.brush_placement.is_some())));
        assert_eq!(strokes, vec![(Some("Pen 2".to_string()), false); row.copies], "{}", row.name);
        assert_eq!(shared_levels(art), row.shared, "{}", row.name);
    }
}

#[test]
fn a_brush_name_that_only_a_shared_mask_uses_is_in_use() {
    let ribbon = brushed(&mut Document::new(1.0, 1.0), "Ribbon");
    for row in rows(&mut Document::new(1.0, 1.0), &ribbon) {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers.push(Arc::new(row.art));
        assert_eq!(names_in_use(&doc, &[]), HashSet::from(["Ribbon".to_string()]), "{}", row.name);
    }
}
