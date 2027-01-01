use craft_geom::{Affine, Point, Rect};
use vectorcraft_doc::repeater_template::template_name;

use super::*;

fn spec(session: &Session, id: NodeId) -> &vectorcraft_doc::RepeatSpec {
    let document = &session.doc().unwrap().doc;
    let NodeKind::Repeat(spec) = &document.node(id).unwrap().kind else { panic!("a Repeater") };
    spec
}

fn name(session: &mut Session, id: NodeId, name: &str) {
    session
        .edit("Name template fixture", |doc, _| {
            doc.node_mut(id).unwrap().name = Some(name.into());
            Ok(())
        })
        .unwrap();
}

#[test]
fn shape_repeater_offsets_its_guide_once_per_ring() {
    let mut s = session();
    let (_, source) = shapes(&mut s);
    let center = s.doc().unwrap().doc.node(source).unwrap().geometric_bounds().unwrap().center();
    let id = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "geometry": "shapes", "clipped": false,
                "pathOptions": {"fixedCount": 8},
                "shapeOptions": {"guide": "circle", "radius": 12, "ringSpacing": 10, "rings": 2}
            }),
        )
        .unwrap(),
    );
    let radii = |s: &Session| -> Vec<f64> {
        spec(s, id).transforms(Some(&s.doc().unwrap().doc)).iter().map(|m| (*m * center).distance(Point::new(50.0, 50.0))).collect()
    };
    let before = radii(&s);
    assert_eq!(before.len(), 16);
    assert!(before[..8].iter().all(|r| (*r - 12.0).abs() < 0.1), "{before:?}");
    assert!(before[8..].iter().all(|r| (*r - 22.0).abs() < 0.25), "{before:?}");
    s.execute("object.repeater.options", &json!({"shapeOptions": {"rings": 3}})).unwrap();
    assert_eq!(radii(&s).len(), 24);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(radii(&s), before);
}

#[test]
fn template_repeater_uses_one_matching_source_per_area_and_survives_reopen() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let small = rect(&mut s, 105.0, 0.0, 5.0, 10.0);
    name(&mut s, small, "Tall");
    let square = rect(&mut s, 120.0, 0.0, 10.0, 10.0);
    select(&mut s, &[square]);
    let symbol = id_of(&s.execute("symbol.new", &json!({"name": "Square Tile"})).unwrap());
    s.edit("Edit the symbol's authored art", |doc, _| {
        std::sync::Arc::make_mut(&mut doc.symbols[0].art).transform(Affine::translate((15.0, 18.0)) * Affine::scale_non_uniform(0.25, 1.5), false);
        Ok(())
    })
    .unwrap();
    let unused = rect(&mut s, 135.0, 0.0, 12.0, 8.0);
    name(&mut s, unused, "Unused");
    let left = rect(&mut s, 150.0, 0.0, 8.0, 20.0);
    let right = rect(&mut s, 158.0, 0.0, 12.0, 20.0);
    name(&mut s, left, "Tall");
    name(&mut s, right, "Square Tile");
    let template = id_of(&s.execute("object.group", &json!({"ids": [left.0, right.0]})).unwrap());
    let id = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "ids": [boundary.0, small.0, symbol.0, unused.0, template.0],
                "boundary": boundary.0, "geometry": "template", "templateId": template.0, "clipped": false
            }),
        )
        .unwrap(),
    );
    assert_eq!(info(&mut s)["templateAreas"], 2);
    assert!(s.doc().unwrap().doc.node(template).is_some(), "the authored template remains editable");

    let copies = |s: &Session| -> Vec<(String, Rect)> {
        let document = &s.doc().unwrap().doc;
        let symbols = document.symbol_boxes();
        spec(s, id)
            .expand(Some(document))
            .iter()
            .map(|copy| {
                let children = copy.children().unwrap();
                assert_eq!(children.len(), 1);
                let source = &children[0];
                (template_name(source).unwrap().to_owned(), source.geometric_bounds_with(&symbols).unwrap())
            })
            .collect()
    };
    let placed = copies(&s);
    assert!(placed.iter().any(|(name, _)| name == "Tall") && placed.iter().any(|(name, _)| name == "Square Tile"), "{placed:?}");
    assert!(placed.iter().all(|(name, bounds)| name != "Unused" && Rect::new(0.0, 0.0, 80.0, 40.0).contains(bounds.center())), "{placed:?}");

    for (_, bounds) in placed.iter().filter(|(name, _)| name == "Square Tile") {
        // The right area is four points to the right of the central 20-point tile's center.
        let tile = (bounds.center() - Point::new(44.0, 20.0)) / 20.0;
        assert!((tile.x - tile.x.round()).abs() < 1e-9, "{bounds:?}");
        assert!((tile.y - tile.y.round()).abs() < 1e-9, "{bounds:?}");
        assert!((bounds.height() - 20.0).abs() < 1e-9, "{bounds:?}");
        assert!(bounds.width() < 4.0, "{bounds:?}");
    }
    let doc = &s.doc().unwrap().doc;
    let visible = placed.iter().map(|(_, bounds)| *bounds).reduce(|a, b| a.union(b)).unwrap();
    let bounds = doc.node(id).unwrap().geometric_bounds_with(&doc.symbol_boxes()).unwrap();
    assert!(bounds.inflate(1e-9, 1e-9).contains_rect(visible), "{bounds:?} should enclose {visible:?}");

    let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let mut opened = Session::new();
    opened.execute("document.open", &json!({"name": "template.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    assert_eq!(copies(&opened), placed);
    assert!(s.execute("object.repeater.options", &json!({"templateId": null})).is_err(), "a Template needs its areas");
    assert_eq!(copies(&s), placed, "an incomplete update leaves the layout intact");

    // The area that takes the instance by its symbol's name keeps it when the symbol is renamed.
    let undo = undo_steps(&s);
    s.execute("symbol.options", &json!({"name": "Square Tile", "newName": "Badge"})).unwrap();
    let mut renamed = placed.clone();
    for (name, _) in renamed.iter_mut().filter(|(name, _)| name == "Square Tile") {
        *name = "Badge".into();
    }
    assert_eq!(copies(&s), renamed, "the renamed symbol fills the same places");
    assert_eq!(undo_steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(copies(&s), placed);
}

/// A symbol renamed to the name of an area that another object fills does not move the art of
/// either area.
#[test]
fn a_symbol_renamed_to_another_areas_name_keeps_the_art_of_both_template_areas() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let square = rect(&mut s, 105.0, 0.0, 10.0, 10.0);
    select(&mut s, &[square]);
    let symbol = id_of(&s.execute("symbol.new", &json!({"name": "Tile"})).unwrap());
    let badge = rect(&mut s, 120.0, 0.0, 10.0, 10.0);
    name(&mut s, badge, "Badge");
    let left = rect(&mut s, 150.0, 0.0, 10.0, 20.0);
    name(&mut s, left, "Tile");
    let right = rect(&mut s, 160.0, 0.0, 10.0, 20.0);
    name(&mut s, right, "Badge");
    let template = id_of(&s.execute("object.group", &json!({"ids": [left.0, right.0]})).unwrap());
    // Unclipped: a clipped Repeater expands to one clip group instead of a group per copy.
    let params = json!({
        "ids": [boundary.0, symbol.0, badge.0],
        "boundary": boundary.0, "geometry": "template", "templateId": template.0, "clipped": false
    });
    let id = id_of(&s.execute("object.repeater.make", &params).unwrap());
    // Whether each copy shows the symbol, and where.
    let copies = |s: &Session| -> Vec<(bool, Rect)> {
        let document = &s.doc().unwrap().doc;
        let symbols = document.symbol_boxes();
        let shown = |source: &vectorcraft_doc::Node| matches!(source.kind, NodeKind::SymbolInstance { .. });
        spec(s, id)
            .expand(Some(document))
            .iter()
            .map(|copy| &copy.children().unwrap()[0])
            .map(|source| (shown(source), source.geometric_bounds_with(&symbols).unwrap()))
            .collect()
    };
    let placed = copies(&s);
    assert!(placed.iter().any(|(symbol, _)| *symbol) && placed.iter().any(|(symbol, _)| !symbol), "{placed:?}");
    s.execute("symbol.options", &json!({"name": "Tile", "newName": "Badge"})).unwrap();
    assert_eq!(copies(&s), placed);
}

#[test]
fn a_nested_repeater_cannot_lose_its_templates_only_source() {
    let mut s = session();
    let outer_boundary = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let area = rect(&mut s, 150.0, 0.0, 20.0, 20.0);
    name(&mut s, area, "Tile");
    let template = id_of(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    let inner_boundary = rect(&mut s, 200.0, 0.0, 50.0, 50.0);
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let inner = id_of(&s.execute("object.repeater.make", &json!({"ids": [inner_boundary.0, art.0], "boundary": inner_boundary.0})).unwrap());
    name(&mut s, inner, "Tile");
    // A ring wider than the boundary places no copies.
    let params = json!({
        "ids": [inner.0], "geometry": "shapes", "clipped": false,
        "shapeOptions": {"guide": "circle", "radius": 500, "ringSpacing": 10, "rings": 1}
    });
    s.execute("object.repeater.options", &params).unwrap();
    assert!(spec(&s, inner).expand(Some(&s.doc().unwrap().doc)).is_empty(), "the layout is valid and places nothing by itself");
    let packet = s.execute("object.repeater.geometry.copy", &json!({"id": inner.0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute(
        "object.repeater.make",
        &json!({
            "ids": [outer_boundary.0, inner.0, template.0],
            "boundary": outer_boundary.0, "geometry": "template", "templateId": template.0, "clipped": false
        }),
    )
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    let refused = [
        s.execute("object.repeater.options", &params).is_err(),
        s.execute("object.repeater.geometry.paste", &json!({"id": inner.0, "data": packet})).is_err(),
    ];
    assert_eq!(refused, [true; 2], "options, then paste");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    s.execute("object.repeater.options", &json!({"ids": [inner.0], "spaceX": 5})).unwrap();
}

/// A Template Repeater with one area, named "Tile", and `sources` as its shapes.
fn tile_repeater(s: &mut Session, sources: &[NodeId]) -> NodeId {
    one_area_repeater(s, "Tile", sources)
}

/// A Template Repeater with one area, named `area_name`, and `sources` as its shapes.
fn one_area_repeater(s: &mut Session, area_name: &str, sources: &[NodeId]) -> NodeId {
    turned_area_repeater(s, area_name, sources, 0.0)
}

/// [`one_area_repeater`] with its grid turned by `angle` degrees.
fn turned_area_repeater(s: &mut Session, area_name: &str, sources: &[NodeId], angle: f64) -> NodeId {
    let boundary = rect(s, 0.0, 0.0, 80.0, 40.0);
    let area = rect(s, 150.0, 0.0, 20.0, 20.0);
    name(s, area, area_name);
    let template = id_of(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    let ids: Vec<u64> = sources.iter().chain([&boundary, &template]).map(|id| id.0).collect();
    let params = json!({
        "ids": ids, "boundary": boundary.0, "geometry": "template", "templateId": template.0,
        "clipped": false, "angle": angle
    });
    id_of(&s.execute("object.repeater.make", &params).unwrap())
}

/// Run `command`, which the Template Repeater around its objects refuses, and check that it changes
/// nothing.
fn refused_by_template(s: &mut Session, command: &str, params: &Value) {
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(s);
    let error = s.execute(command, params).unwrap_err().to_string();
    assert!(error.contains("the Template Repeater around these objects"), "{command}: {error}");
    assert_eq!(s.doc().unwrap().doc, before, "{command}");
    assert_eq!(undo_steps(s), steps, "{command}");
}

/// Check that the Template Repeater `outer` refuses `command`, which takes its source `gone` away, until
/// `spare` has the name of its area too.
fn needs_a_spare_source(s: &mut Session, outer: NodeId, [gone, spare]: [NodeId; 2], command: &str, params: &Value) {
    refused_by_template(s, command, params);
    name(s, spare, "Tile");
    s.execute(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(gone).is_none(), "{command}");
    assert!(!spec(s, outer).expand(Some(doc)).is_empty(), "{command}");
}

/// A black square on a white one, as one image.
fn picture(s: &mut Session) -> NodeId {
    let paper = rect(s, 200.0, 0.0, 40.0, 40.0);
    let ink = rect(s, 210.0, 10.0, 20.0, 20.0);
    s.execute("paint.setFill", &json!({"ids": [ink.0], "color": "#000000"})).unwrap();
    select(s, &[paper, ink]);
    id_of(&s.execute("object.rasterize", &json!({"ppi": 72})).unwrap())
}

#[test]
fn wrapping_a_templates_only_source_is_refused() {
    let mut s = session();
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    name(&mut s, art, "Tile");
    let spare = rect(&mut s, 200.0, 0.0, 50.0, 50.0);
    let outer = tile_repeater(&mut s, &[art, spare]);
    let outside = rect(&mut s, 200.0, 100.0, 50.0, 50.0);

    let nested = json!({"ids": [art.0, spare.0], "boundary": spare.0});
    refused_by_template(&mut s, "object.repeater.make", &nested);
    // The new Repeater goes where the outside boundary is, so the source leaves its Repeater.
    refused_by_template(&mut s, "object.repeater.make", &json!({"ids": [art.0, outside.0], "boundary": outside.0}));
    for command in ["object.repeat.grid", "object.repeat.radial", "object.repeat.mirror", "object.group"] {
        refused_by_template(&mut s, command, &json!({"ids": [art.0]}));
    }

    // With another source for the area, the same command makes the nested Repeater.
    let other = id_of(&s.execute("object.repeat.grid", &json!({"ids": [spare.0]})).unwrap());
    name(&mut s, other, "Tile");
    let inner = id_of(&s.execute("object.repeat.grid", &json!({"ids": [art.0]})).unwrap());
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.parent_of(inner), Some(outer));
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn commands_that_take_a_templates_only_source_into_a_new_object_are_refused() {
    let mut s = session();
    let [below, spare] = [60.0, 50.0].map(|side| rect(&mut s, 200.0, 0.0, side, side));
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    name(&mut s, art, "Tile");
    let outer = tile_repeater(&mut s, &[below, spare, art]);

    // The source is the top object, which leaves its place to become the mask or the envelope.
    refused_by_template(&mut s, "transparency.makeOpacityMask", &json!({"ids": [spare.0, art.0]}));
    refused_by_template(&mut s, "transparency.makeOpacityMask", &json!({"ids": [below.0, spare.0, art.0]}));
    refused_by_template(&mut s, "object.envelope.makeWithTopObject", &json!({"ids": [spare.0, art.0]}));
    refused_by_template(&mut s, "layer.collectInNew", &json!({"ids": [art.0]}));
    refused_by_template(&mut s, "livePaint.make", &json!({"ids": [art.0]}));
    let outside = rect(&mut s, 200.0, 100.0, 50.0, 50.0);
    let paint = id_of(&s.execute("livePaint.make", &json!({"ids": [outside.0]})).unwrap());
    for command in ["livePaint.make", "livePaint.merge"] {
        refused_by_template(&mut s, command, &json!({"ids": [paint.0, art.0]}));
    }
    refused_by_template(&mut s, "shaper.scribble", &json!({"ids": [art.0], "points": [[195, 5], [215, 5]]}));
    select(&mut s, &[spare, art]);
    refused_by_template(&mut s, "addon.arrange.groupOverlapping", &json!({}));

    // With another source for the area, the top object becomes the mask.
    name(&mut s, spare, "Tile");
    s.execute("transparency.makeOpacityMask", &json!({"ids": [spare.0, art.0]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(spare).unwrap().extras().mask.is_some());
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

/// The Layers panel does not offer Collect in New Layer for the row `layer.collectInNew` refuses: a
/// Template Repeater's only source. It does once the Repeater has another source, and asking changes
/// nothing.
#[test]
fn collect_in_new_layer_is_not_offered_for_a_templates_only_source() {
    let mut s = session();
    let [spare, art] = [50.0, 10.0].map(|side| rect(&mut s, 200.0, 0.0, side, side));
    name(&mut s, art, "Tile");
    tile_repeater(&mut s, &[spare, art]);
    let before = s.doc().unwrap().doc.clone();
    let offered = |s: &Session, id: NodeId| crate::cmd::can_collect_in_new(s.doc().unwrap(), &[id]);
    assert!(!offered(&s, art));
    assert!(offered(&s, spare), "the shape is not a source");
    assert!(!crate::cmd::can_collect_in_new(s.doc().unwrap(), &[]), "no row");
    assert_eq!(s.doc().unwrap().doc, before);
    refused_by_template(&mut s, "layer.collectInNew", &json!({"ids": [art.0]}));

    name(&mut s, spare, "Tile");
    assert!(offered(&s, art));
    s.execute("layer.collectInNew", &json!({"ids": [art.0]})).unwrap();
}

/// Taking the last original shape out of a Shaper Group removes the group once the edit is done, so
/// the source goes with it.
#[test]
fn taking_the_last_original_of_a_shaper_source_is_refused() {
    let mut s = session();
    let below = rect(&mut s, 200.0, 50.0, 30.0, 30.0);
    let [first, second] = [200.0, 210.0].map(|x| rect(&mut s, x, 0.0, 20.0, 20.0));
    // The scribble starts in the first shape and ends in the second, so it merges them.
    let scribble = json!({"ids": [first.0, second.0], "points": [[205, 10], [225, 10]]});
    let shaper = id_of(&s.execute("shaper.scribble", &scribble).unwrap());
    name(&mut s, shaper, "Tile");
    let outer = tile_repeater(&mut s, &[shaper]);
    let outside = rect(&mut s, 200.0, 100.0, 50.0, 50.0);

    // The group keeps its other original, so it is still a source.
    s.execute("layer.collectInNew", &json!({"ids": [first.0]})).unwrap();
    assert!(s.doc().unwrap().doc.node(shaper).is_some());
    assert!(!spec(&s, outer).expand(Some(&s.doc().unwrap().doc)).is_empty());

    refused_by_template(&mut s, "layer.collectInNew", &json!({"ids": [second.0]}));
    assert!(!crate::cmd::can_collect_in_new(s.doc().unwrap(), &[second]), "nor does the Layers panel offer it");
    refused_by_template(&mut s, "object.group", &json!({"ids": [second.0, outside.0]}));
    // The original is the top object, which leaves its place to become the mask or the envelope.
    refused_by_template(&mut s, "transparency.makeOpacityMask", &json!({"ids": [below.0, second.0]}));
    refused_by_template(&mut s, "object.envelope.makeWithTopObject", &json!({"ids": [below.0, second.0]}));
    refused_by_template(&mut s, "shaper.releaseSource", &json!({"source": second.0}));

    // Moved wholly outside the group's bounds, the original stays in the group, and the reply says why.
    let around = s.doc().unwrap().doc.parent_of(second);
    let moved = s.execute("object.transform", &json!({"ids": [second.0], "matrix": [1, 0, 0, 1, 0, 300], "releaseOutside": true})).unwrap();
    assert!(moved["warning"].as_str().unwrap().contains("the Template Repeater around these objects"), "{moved}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.node(second).unwrap().geometric_bounds().unwrap().y0, 300.0);
    assert_eq!(doc.parent_of(second), around);
    assert!(doc.node(shaper).is_some());
}

#[test]
fn moving_a_templates_only_source_to_a_layer_is_refused() {
    let mut s = session();
    let spare = rect(&mut s, 200.0, 0.0, 50.0, 50.0);
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    name(&mut s, art, "Tile");
    let outer = tile_repeater(&mut s, &[spare, art]);
    let layer = s.doc().unwrap().doc.layers[0].id;

    select(&mut s, &[art]);
    refused_by_template(&mut s, "object.arrange.sendToCurrentLayer", &json!({}));
    refused_by_template(&mut s, "layer.move", &json!({"ids": [art.0], "target": layer.0}));
    refused_by_template(&mut s, "node.move", &json!({"id": art.0, "parent": layer.0}));
    refused_by_template(&mut s, "layer.merge", &json!({"ids": [art.0, layer.0]}));
    assert!(!crate::cmd::rows_taken(&s.doc().unwrap().doc, &[art, layer]).merge, "the panel menu does not offer it");
    let outside = rect(&mut s, 200.0, 100.0, 50.0, 50.0);
    select(&mut s, &[art, outside]);
    refused_by_template(&mut s, "addon.arrange.match", &json!({"stacking": true}));

    // A copy leaves the source where it is, and with another source for the area the move is made.
    s.execute("layer.move", &json!({"ids": [art.0], "target": layer.0, "copy": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(art), Some(outer));
    name(&mut s, spare, "Tile");
    s.execute("node.move", &json!({"id": art.0, "parent": layer.0})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.parent_of(art), Some(layer));
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn releasing_a_templates_only_source_to_layers_is_refused() {
    let mut s = session();
    let spare = rect(&mut s, 200.0, 0.0, 50.0, 50.0);
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let group = id_of(&s.execute("object.group", &json!({"ids": [art.0]})).unwrap());
    name(&mut s, group, "Tile");
    let outer = tile_repeater(&mut s, &[spare, group]);
    for build in [false, true] {
        refused_by_template(&mut s, "layer.releaseToLayers", &json!({"id": group.0, "build": build}));
    }

    // With another source for the area, the group is released.
    name(&mut s, spare, "Tile");
    s.execute("layer.releaseToLayers", &json!({"id": group.0})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(group).is_none());
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn ungrouping_a_templates_only_source_is_refused() {
    let mut s = session();
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let group = id_of(&s.execute("object.group", &json!({"ids": [art.0]})).unwrap());
    name(&mut s, group, "Tile");
    let outer = tile_repeater(&mut s, &[group]);
    select(&mut s, &[group]);
    refused_by_template(&mut s, "object.ungroup", &json!({}));
    refused_by_template(&mut s, "addon.cleanup.deepUngroup", &json!({}));

    // A member with the area's name takes the group's place as the source.
    name(&mut s, art, "Tile");
    s.execute("object.ungroup", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.parent_of(art), Some(outer));
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());

    // Deleting the last source is allowed, and the Repeater then has no copies.
    s.execute("edit.clear", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(art).is_none());
    assert!(spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn a_group_that_a_template_places_is_not_a_needless_group() {
    let mut s = session();
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let inner = id_of(&s.execute("object.group", &json!({"ids": [art.0]})).unwrap());
    let group = id_of(&s.execute("object.group", &json!({"ids": [inner.0]})).unwrap());
    name(&mut s, group, "Tile");
    let outer = tile_repeater(&mut s, &[group]);
    select(&mut s, &[group]);
    let params = json!({"kinds": ["needlessGroups"], "scope": "selection"});
    // The unnamed group inside it is needless.
    assert_eq!(s.execute("addon.cleanup.fix", &params).unwrap()["total"], 1);
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(inner).is_none());
    assert_eq!((doc.parent_of(art), doc.parent_of(group)), (Some(group), Some(outer)));

    // With the area's name on the member, the group around it is needless too.
    name(&mut s, art, "Tile");
    assert_eq!(s.execute("addon.cleanup.fix", &params).unwrap()["total"], 1);
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.parent_of(art), Some(outer));
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

/// A horizontal line has no height on the page, and has one along the axes of a turned Repeater, which
/// can place it.
#[test]
fn a_group_around_a_source_that_a_turned_template_can_place_is_needless() {
    let mut s = session();
    let line = id_of(&s.execute("path.create", &json!({"d": "M200 0 L240 0"})).unwrap());
    let group = id_of(&s.execute("object.group", &json!({"ids": [line.0]})).unwrap());
    name(&mut s, line, "Tile");
    name(&mut s, group, "Tile");
    let outer = turned_area_repeater(&mut s, "Tile", &[group], 45.0);
    select(&mut s, &[group]);
    let params = json!({"kinds": ["needlessGroups"], "scope": "selection"});
    assert_eq!(s.execute("addon.cleanup.fix", &params).unwrap()["total"], 1);
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(group).is_none());
    assert_eq!(doc.parent_of(line), Some(outer));
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

/// Outside the Repeater each group is needless. In it, unwrapping one would change the copies: the
/// Repeater would place one of the clipped shapes by its own box, or a shape it did not place before.
#[test]
fn a_group_whose_unwrapping_changes_a_templates_copies_is_not_needless() {
    let total = |s: &mut Session, group: NodeId, kind: &str| {
        select(s, &[group]);
        s.execute("addon.cleanup.check", &json!({"kinds": [kind], "scope": "selection"})).unwrap()["total"].clone()
    };
    for shapes in [1, 2] {
        let mut s = session();
        let arts: Vec<NodeId> = [200.0, 220.0].iter().take(shapes).map(|x| rect(&mut s, *x, 0.0, 10.0, 10.0)).collect();
        let clip = rect(&mut s, 190.0, -10.0, 50.0, 30.0);
        let members: Vec<NodeId> = arts.iter().copied().chain([clip]).collect();
        select(&mut s, &members);
        let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
        name(&mut s, arts[0], "Tile");
        name(&mut s, group, "Tile");
        assert_eq!(total(&mut s, group, "needlessClipGroups"), 1, "{shapes} clipped");
        tile_repeater(&mut s, &[group]);
        assert_eq!(total(&mut s, group, "needlessClipGroups"), 0, "{shapes} clipped");
    }

    let mut s = session();
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let group = id_of(&s.execute("object.group", &json!({"ids": [art.0]})).unwrap());
    name(&mut s, art, "Tile");
    let source = rect(&mut s, 200.0, 50.0, 20.0, 10.0);
    name(&mut s, source, "Tile");
    assert_eq!(total(&mut s, group, "needlessGroups"), 1);
    tile_repeater(&mut s, &[group, source]);
    assert_eq!(total(&mut s, group, "needlessGroups"), 0);
}

/// Outside a Repeater the unpainted compound path of one path is needless. As the boundary of one it is
/// left out, since the document refuses to remove or replace a boundary.
#[test]
fn cleanup_leaves_out_the_boundary_of_a_repeater() {
    let mut s = session();
    let path = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let compound = s
        .edit("t", |d, _| {
            let id = d.alloc_id();
            let compound = |children| NodeKind::Compound { children, rule: craft_geom::FillRule::NonZero };
            Ok(d.wrap(&[path], |children| vectorcraft_doc::Node::new(id, compound(children)))?)
        })
        .unwrap();
    let total = |s: &mut Session, command: &str, kind: &str| {
        select(s, &[compound]);
        s.execute(command, &json!({"kinds": [kind], "scope": "selection"})).unwrap()["total"].clone()
    };
    for kind in ["unpainted", "needlessCompounds"] {
        assert_eq!(total(&mut s, "addon.cleanup.check", kind), 1, "{kind} outside a Repeater");
    }
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let params = json!({"ids": [compound.0, art.0], "boundary": compound.0});
    let repeater = id_of(&s.execute("object.repeater.make", &params).unwrap());
    for kind in ["unpainted", "needlessCompounds"] {
        for command in ["addon.cleanup.check", "addon.cleanup.fix"] {
            assert_eq!(total(&mut s, command, kind), 0, "{command} {kind}");
        }
    }
    assert_eq!(spec(&s, repeater).boundary().unwrap().id, compound);
}

/// What unwrapping leaves is measured along the Repeater's own axes, as its layout measures it: a
/// level line has no height to place along level axes, and it has one along turned axes.
#[test]
fn a_needless_group_is_told_by_the_repeaters_own_axes() {
    for (angle, to, needless) in [(0.0, (210.0, 0.0), false), (45.0, (210.0, 0.0), true), (0.0, (210.0, 10.0), true)] {
        let mut s = session();
        let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
        name(&mut s, art, "Tile");
        let group = id_of(&s.execute("object.group", &json!({"ids": [art.0]})).unwrap());
        name(&mut s, group, "Tile");
        let outer = tile_repeater(&mut s, &[group]);
        s.edit("Turn the Repeater round a line", |doc, _| {
            let NodeKind::Path { path, .. } = &mut doc.node_mut(art).unwrap().kind else { panic!("a path") };
            *path = craft_geom::shapes::line(Point::new(200.0, 0.0), to.into());
            let NodeKind::Repeat(spec) = &mut doc.node_mut(outer).unwrap().kind else { panic!("a Repeater") };
            let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.angle = angle;
            Ok(())
        })
        .unwrap();
        select(&mut s, &[group]);
        let fixed = s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessGroups"], "scope": "selection"})).unwrap();
        assert_eq!(fixed["total"], u64::from(needless), "a line to {to:?} at {angle} degrees");
        assert_eq!(s.doc().unwrap().doc.parent_of(art), Some(if needless { outer } else { group }));
    }
}

/// A Template Repeater fits a clip group by its clipping path and places all its art, which the one
/// member that has the area's name does not stand in for.
#[test]
fn a_clip_group_that_a_template_places_is_not_needless() {
    for members in [1, 2] {
        for placed in [false, true] {
            let mut s = session();
            let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
            name(&mut s, art, "Tile");
            let beside = rect(&mut s, 212.0, 0.0, 5.0, 5.0);
            let mask = rect(&mut s, 195.0, -5.0, 30.0, 30.0);
            let mut ids = vec![art.0, mask.0];
            ids.extend((members == 2).then_some(beside.0));
            let clip = id_of(&s.execute("object.clippingMask.make", &json!({"ids": ids})).unwrap());
            name(&mut s, clip, "Tile");
            s.edit("Unpaint the clipping path", |doc, _| {
                doc.node_mut(mask).unwrap().appearance.items.clear();
                Ok(())
            })
            .unwrap();
            if placed {
                tile_repeater(&mut s, &[clip]);
            }
            select(&mut s, &[clip]);
            let fixed = s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessClipGroups"], "scope": "selection"})).unwrap();
            assert_eq!(fixed["total"], u64::from(!placed), "{members} members, in a Repeater: {placed}");
            assert_eq!(s.doc().unwrap().doc.node(clip).is_some(), placed, "{members} members, in a Repeater: {placed}");
        }
    }
}

#[test]
fn cleanup_deletes_a_templates_only_source_after_an_ungroup_beside_it() {
    let mut s = session();
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    name(&mut s, art, "Tile");
    let other = rect(&mut s, 200.0, 50.0, 10.0, 10.0);
    let group = id_of(&s.execute("object.group", &json!({"ids": [other.0]})).unwrap());
    let outer = tile_repeater(&mut s, &[art, group]);
    s.edit("t", |d, _| {
        d.node_mut(art).unwrap().opacity = 0.0;
        Ok(())
    })
    .unwrap();
    select(&mut s, &[group]);
    s.execute("object.ungroup", &json!({})).unwrap();
    // The ungroup checked the Repeater, and that check does not reach the next command.
    select(&mut s, &[art]);
    let fixed = s.execute("addon.cleanup.fix", &json!({"kinds": ["zeroOpacity"], "scope": "selection"})).unwrap();
    assert_eq!(fixed["total"], 1);
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(art).is_none());
    assert!(spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn releasing_a_templates_only_source_is_refused() {
    // How many of the two overlapping shapes the source is made from, its name and commands. A Live Paint group
    // keeps its own name, by which it is known.
    let cases = [
        (2, "Tile", "object.compoundPath.make", json!({}), "object.compoundPath.release"),
        (2, "Tile", "object.clippingMask.make", json!({}), "object.clippingMask.release"),
        (2, "Tile", "object.compoundShape.make", json!({}), "object.compoundShape.release"),
        (2, "Tile", "object.intertwine.make", json!({}), "object.intertwine.release"),
        (1, "Tile", "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 40}), "object.envelope.release"),
        (1, "Tile", "object.repeat.grid", json!({}), "object.repeat.release"),
        (1, "Tile", "symbol.new", json!({"name": "Square"}), "symbol.breakLink"),
        (1, "Live Paint", "livePaint.make", json!({}), "livePaint.release"),
        (2, "Tile", "shaper.scribble", json!({"points": [[205, 10], [225, 10]]}), "shaper.release"),
    ];
    for (count, area, make, mut params, release) in cases {
        let mut s = session();
        let spare = rect(&mut s, 200.0, 50.0, 30.0, 30.0);
        let parts = [200.0, 210.0].map(|x| rect(&mut s, x, 0.0, 20.0, 20.0));
        select(&mut s, &parts[..count]);
        if make == "shaper.scribble" {
            params["ids"] = json!(parts.map(|id| id.0));
        }
        let source = id_of(&s.execute(make, &params).unwrap());
        name(&mut s, source, area);
        let outer = one_area_repeater(&mut s, area, &[spare, source]);
        select(&mut s, &[source]);
        refused_by_template(&mut s, release, &json!({}));
        // Expanding these clears the name.
        if matches!(release, "livePaint.release" | "shaper.release") {
            refused_by_template(&mut s, &release.replace("release", "expand"), &json!({}));
        }

        // With another source for the area, the same command takes the object apart.
        name(&mut s, spare, area);
        s.execute(release, &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(source).is_none(), "{release}");
        assert!(!spec(&s, outer).expand(Some(doc)).is_empty(), "{release}");
    }
}

/// An instance without a name of its own is a source by its symbol's name, which its art does not have.
#[test]
fn expanding_or_replacing_the_instance_that_is_a_templates_only_source_is_refused() {
    let mut s = session();
    let other = rect(&mut s, 200.0, 50.0, 20.0, 20.0);
    s.execute("symbol.new", &json!({"ids": [other.0], "name": "Other", "keepArt": true})).unwrap();
    let art = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    select(&mut s, &[art]);
    let instance = id_of(&s.execute("symbol.new", &json!({"name": "Square"})).unwrap());
    let outer = one_area_repeater(&mut s, "Square", &[instance]);
    select(&mut s, &[instance]);
    refused_by_template(&mut s, "symbol.breakLink", &json!({}));
    refused_by_template(&mut s, "symbol.replace", &json!({"name": "Other"}));
    refused_by_template(&mut s, "symbol.delete", &json!({"name": "Square"}));
    refused_by_template(&mut s, "object.expand", &json!({}));
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 3}})).unwrap();
    refused_by_template(&mut s, "effect.expandAppearance", &json!({}));

    // Deleting the instances with the symbol is allowed.
    s.execute("symbol.delete", &json!({"name": "Square", "expandInstances": false})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(instance).is_none());
    assert!(spec(&s, outer).expand(Some(doc)).is_empty());
}

/// The art of the outer symbol is an instance without the area's name, which the same deletion expands into art
/// that has it.
#[test]
fn deleting_nested_symbols_together_keeps_the_source_their_art_makes() {
    let mut s = session();
    let art = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    name(&mut s, art, "Tile");
    let inner = id_of(&s.execute("symbol.new", &json!({"ids": [art.0], "name": "Inner"})).unwrap());
    let instance = id_of(&s.execute("symbol.new", &json!({"ids": [inner.0], "name": "Outer"})).unwrap());
    name(&mut s, instance, "Tile");
    let outer = tile_repeater(&mut s, &[instance]);
    refused_by_template(&mut s, "symbol.delete", &json!({"name": "Outer"}));
    s.execute("symbol.delete", &json!({"names": ["Outer", "Inner"]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.symbols.is_empty() && doc.node(instance).is_none());
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn releasing_an_image_trace_that_is_a_templates_only_source_is_refused() {
    let mut s = session();
    let spare = rect(&mut s, 200.0, 50.0, 30.0, 30.0);
    let image = picture(&mut s);
    select(&mut s, &[image]);
    let trace = id_of(&s.execute("imageTrace.make", &json!({})).unwrap());
    // An Image Trace object keeps its own name, by which it is known.
    let own = s.doc().unwrap().doc.node(trace).unwrap().name.clone().unwrap();
    let outer = one_area_repeater(&mut s, &own, &[spare, trace]);
    refused_by_template(&mut s, "imageTrace.release", &json!({"ids": [trace.0]}));
    refused_by_template(&mut s, "imageTrace.expand", &json!({"ids": [trace.0]}));

    name(&mut s, spare, &own);
    s.execute("imageTrace.release", &json!({"ids": [trace.0]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(trace).is_none());
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

/// What each of these commands puts in an object's place does not have the object's name.
#[test]
fn turning_a_templates_only_source_into_other_objects_is_refused() {
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9'/></svg>";
    // Whether the object is an image, and the command.
    let cases = [
        (false, "object.path.splitIntoGrid", json!({"gutter": 0})),
        (false, "object.flattenTransparency", json!({})),
        (false, "artboard.convertToArtboards", json!({})),
        (false, "addon.pathtools.centerline", json!({})),
        (false, "addon.pathtools.parallelOffset", json!({"distance": 2, "deleteOriginal": true})),
        (false, "shapeBuilder.merge", json!({"points": [[210, 5]]})),
        (true, "imageTrace.makeAndExpand", json!({})),
        (true, "object.createObjectMosaic", json!({"columns": 2, "rows": 2, "deleteRaster": true})),
        (true, "file.place", json!({"replace": true, "name": "a.svg", "dataBase64": vectorcraft_format::base64_encode(svg)})),
    ];
    for (image, command, params) in cases {
        let mut s = session();
        let spare = rect(&mut s, 200.0, 50.0, 30.0, 30.0);
        let source = if image { picture(&mut s) } else { rect(&mut s, 200.0, 0.0, 100.0, 16.0) };
        name(&mut s, source, "Tile");
        // Only see-through art is flattened.
        if command == "object.flattenTransparency" {
            s.execute("transparency.set", &json!({"ids": [source.0], "opacity": 50})).unwrap();
        }
        let outer = tile_repeater(&mut s, &[spare, source]);
        select(&mut s, &[source]);
        needs_a_spare_source(&mut s, outer, [source, spare], command, &params);
    }
}

/// A live tracing has a name of its own and keeps the image that it was made from, hidden, as its first member.
#[test]
fn tracing_a_templates_only_source_is_refused() {
    let mut s = session();
    let spare = rect(&mut s, 200.0, 50.0, 30.0, 30.0);
    let image = picture(&mut s);
    name(&mut s, image, "Tile");
    let outer = tile_repeater(&mut s, &[spare, image]);
    select(&mut s, &[image]);
    refused_by_template(&mut s, "imageTrace.make", &json!({}));

    name(&mut s, spare, "Tile");
    s.execute("imageTrace.make", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let tracing = doc.parent_of(image).and_then(|id| doc.node(id)).unwrap();
    assert_eq!(tracing.name.as_deref(), Some(vectorcraft_doc::TRACE_NAME));
    assert_eq!(doc.parent_of(tracing.id), Some(outer));
    let kept = &tracing.children().unwrap()[0];
    assert_eq!((kept.id, kept.visible), (image, false));
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn the_shape_builder_can_delete_a_templates_only_source() {
    let mut s = session();
    let source = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    name(&mut s, source, "Tile");
    let outer = tile_repeater(&mut s, &[source]);
    select(&mut s, &[source]);
    s.execute("shapeBuilder.merge", &json!({"points": [[210, 10]], "erase": true})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(source).is_none());
    assert!(spec(&s, outer).expand(Some(doc)).is_empty());
}

/// Each of these commands makes one of two objects part of the other, which keeps its own name.
#[test]
fn joining_a_templates_only_source_to_another_object_is_refused() {
    let paths = |lines: [&str; 2]| lines.map(|d| ("path.create", json!({"d": d})));
    let lines = paths(["M200 0 L240 30", "M245 32 L290 60"]);
    // The scrub runs over the end of each line that reaches past the other one.
    let crossing = paths(["M200 30 L260 30", "M240 0 L244 50"]);
    let words =
        |y: i32| [(50, 100, "Left"), (110, y, "Right")].map(|(x, y, text)| ("text.create", json!({"x": x, "y": y, "text": text, "size": 20})));
    let line_join = json!({"x1": 240, "y1": 30, "x2": 245, "y2": 32, "join": true});
    // The two objects, which of them goes, the command, and its parameters apart from the ids.
    let cases = [
        (lines.clone(), 1, "path.join", json!({})),
        (lines.clone(), 1, "path.averageJoin", json!({"to": "corner"})),
        (lines.clone(), 1, "path.joinScrub", json!({"points": [[238, 22], [250, 42]]})),
        (crossing, 1, "path.joinScrub", json!({"points": [[256, 25], [232, 49]]})),
        (lines.clone(), 1, "path.freehand", json!({"points": [[240, 30], [243, 33], [245, 32]]})),
        (lines.clone(), 1, "shape.line", line_join.clone()),
        (lines.clone(), 1, "shape.arc", line_join),
        (lines.clone(), 1, "shape.threePointArc", json!({"start": [240, 30], "through": [242, 28], "end": [245, 32], "join": true})),
        (lines, 0, "addon.cleanup.rejoin", json!({"gap": 6})),
        (words(100), 1, "addon.cleanup.combineText", json!({})),
        (words(130), 1, "addon.cleanup.joinText", json!({})),
    ];
    for (objects, gone, command, mut params) in cases {
        let mut s = session();
        let ids = objects.map(|(make, params)| id_of(&s.execute(make, &params).unwrap()));
        name(&mut s, ids[gone], "Tile");
        let outer = tile_repeater(&mut s, &ids);
        select(&mut s, &ids);
        match command {
            "path.freehand" => {
                params["extend"] = json!({"id": ids[0].0});
                params["connect"] = json!({"id": ids[1].0, "end": "start"});
            }
            "path.join" | "path.averageJoin" | "addon.cleanup.rejoin" | "addon.cleanup.combineText" | "addon.cleanup.joinText" => {
                params["ids"] = json!(ids.map(|id| id.0));
            }
            _ => {}
        }
        needs_a_spare_source(&mut s, outer, [ids[gone], ids[1 - gone]], command, &params);
    }
}

/// These joins make the source a level line, which has no height to place: the subpath that the join does not
/// take, or the source joined to a path outside the Repeater.
#[test]
fn a_join_that_makes_a_templates_only_source_level_is_refused() {
    // The command, the two paths, and which of them is the source.
    let cases = [
        ("path.join", ["M200 0 L240 30", "M245 32 L290 60 M245 80 L290 80"], 1),
        ("path.joinScrub", ["M200 0 L240 3", "M245 -3 L290 0"], 0),
        ("addon.cleanup.rejoin", ["M200 0 L240 0", "M243 2 L290 0"], 1),
    ];
    for (command, paths, source) in cases {
        let mut s = session();
        let spare = rect(&mut s, 200.0, 100.0, 20.0, 20.0);
        let ids = paths.map(|d| id_of(&s.execute("path.create", &json!({ "d": d })).unwrap()));
        name(&mut s, ids[source], "Tile");
        let outer = tile_repeater(&mut s, &[spare, ids[source]]);
        select(&mut s, &ids);
        let both = json!(ids.map(|id| id.0));
        let params = match command {
            "path.join" => json!({"ids": both, "subpaths": [0, 0]}),
            "path.joinScrub" => json!({"points": [[240, 3], [245, -3]]}),
            _ => json!({"ids": both, "gap": 6}),
        };
        refused_by_template(&mut s, command, &params);

        name(&mut s, spare, "Tile");
        s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.node(ids[source]).unwrap().geometric_bounds().unwrap().height(), 0.0, "{command}");
        assert!(!spec(&s, outer).expand(Some(doc)).is_empty(), "{command}");
    }
}

/// The pieces that a path cuts an object into do not have the object's name.
#[test]
fn dividing_a_templates_only_source_is_refused() {
    let mut s = session();
    let spare = rect(&mut s, 200.0, 50.0, 20.0, 20.0);
    let source = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    name(&mut s, source, "Tile");
    let cutter = rect(&mut s, 205.0, -5.0, 5.0, 30.0);
    let outer = tile_repeater(&mut s, &[spare, source, cutter]);
    select(&mut s, &[cutter]);
    needs_a_spare_source(&mut s, outer, [source, spare], "object.path.divideObjectsBelow", &json!({}));
}

#[test]
fn making_a_templates_only_source_the_spine_of_a_blend_is_refused() {
    let mut s = session();
    let keys = [300.0, 360.0].map(|x| rect(&mut s, x, 0.0, 10.0, 10.0).0);
    let blend = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
    let spare = rect(&mut s, 200.0, 50.0, 20.0, 20.0);
    let source = id_of(&s.execute("path.create", &json!({"d": "M200 0 L220 20"})).unwrap());
    name(&mut s, source, "Tile");
    let outer = tile_repeater(&mut s, &[spare, source]);
    select(&mut s, &[blend, source]);
    needs_a_spare_source(&mut s, outer, [source, spare], "object.blend.replaceSpine", &json!({}));
}

#[test]
fn retyping_outlined_letters_that_include_a_templates_only_source_is_refused() {
    let mut s = session();
    let text =
        id_of(&s.execute("text.create", &json!({"x": 40, "y": 200, "text": "ab", "size": 40, "font": "Source Sans 3", "style": "Regular"})).unwrap());
    select(&mut s, &[text]);
    let outlined = s.execute("type.createOutlines", &json!({})).unwrap();
    let group = NodeId(outlined["ids"][0].as_u64().unwrap());
    let [a, b] = &s.doc().unwrap().doc.node(group).unwrap().children().unwrap()[..] else { panic!("two outlined letters") };
    let letters = [a.id, b.id];
    s.execute("object.ungroup", &json!({"ids": [group.0]})).unwrap();
    let spare = rect(&mut s, 200.0, 50.0, 20.0, 20.0);
    name(&mut s, letters[0], "Tile");
    let outer = tile_repeater(&mut s, &[letters[0], letters[1], spare]);
    select(&mut s, &letters);
    needs_a_spare_source(&mut s, outer, [letters[0], spare], "type.retype", &json!({"installed": false}));
    assert!(s.doc().unwrap().doc.node(letters[1]).is_none());
}

#[test]
fn releasing_type_from_its_path_keeps_a_templates_source() {
    let mut s = session();
    // Type on a path is measured by its path: a slanted one has the height that a source needs.
    let path = s.execute("path.create", &json!({"d": "M200 50 L300 80"})).unwrap()["id"].clone();
    let params = json!({"path": path, "mode": "onPath", "text": "Tile", "size": 12, "at": [200, 50]});
    let text = id_of(&s.execute("text.createInPath", &params).unwrap());
    name(&mut s, text, "Tile");
    let outer = tile_repeater(&mut s, &[text]);
    // The path alone has no name.
    refused_by_template(&mut s, "addon.type.releasePath", &json!({"ids": [text.0], "mode": "path"}));

    // The point type stays the same object, with its name.
    s.execute("addon.type.releasePath", &json!({"ids": [text.0], "mode": "both"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.parent_of(text), Some(outer));
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn replacing_a_templates_only_source_with_another_object_is_refused() {
    let mut s = session();
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    name(&mut s, art, "Tile");
    let outer = tile_repeater(&mut s, &[art]);
    let top = rect(&mut s, 200.0, 100.0, 20.0, 20.0);
    select(&mut s, &[art, top]);
    refused_by_template(&mut s, "addon.arrange.replace", &json!({}));

    // A copy of an object with the area's name is a source too.
    name(&mut s, top, "Tile");
    s.execute("addon.arrange.replace", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(art).is_none());
    assert!(!spec(&s, outer).expand(Some(doc)).is_empty());
}

#[test]
fn clipping_a_templates_only_source_in_a_new_group_is_refused() {
    let mut s = session();
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    select(&mut s, &[art]);
    let image = id_of(&s.execute("object.rasterize", &json!({"ppi": 72})).unwrap());
    name(&mut s, image, "Tile");
    tile_repeater(&mut s, &[image]);
    select(&mut s, &[image]);
    refused_by_template(&mut s, "object.maskImage", &json!({}));

    let path = rect(&mut s, 200.0, 100.0, 10.0, 10.0);
    name(&mut s, path, "Tile");
    tile_repeater(&mut s, &[path]);
    select(&mut s, &[path]);
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    refused_by_template(&mut s, "shape.rectangle", &json!({"x": 202, "y": 102, "width": 5, "height": 5}));
}

#[test]
fn grouping_checks_every_template_that_had_a_source() {
    let mut s = session();
    let sources = [0.0, 20.0, 40.0].map(|x| {
        let id = rect(&mut s, 200.0 + x, 0.0, 10.0, 10.0);
        name(&mut s, id, "Tile");
        id
    });
    let [first, second, third] = sources;
    let inner = tile_repeater(&mut s, &[first, second]);
    tile_repeater(&mut s, &[inner, third]);
    // The inner Repeater keeps `second`, and the outer one loses its only source.
    refused_by_template(&mut s, "object.group", &json!({"ids": [first.0, third.0]}));
    // A Repeater that already had no source does not stop the group.
    name(&mut s, third, "Other");
    s.execute("object.group", &json!({"ids": [first.0, third.0]})).unwrap();
}

#[test]
fn a_nested_repeater_that_empties_a_named_source_is_refused() {
    let mut s = session();
    let boundary = rect(&mut s, 200.0, 0.0, 50.0, 50.0);
    let art = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let tile = id_of(&s.execute("object.group", &json!({"ids": [boundary.0, art.0]})).unwrap());
    name(&mut s, tile, "Tile");
    tile_repeater(&mut s, &[tile]);
    // A ring wider than the boundary places no copies, so the named group has nothing to draw.
    let params = json!({
        "ids": [boundary.0, art.0], "boundary": boundary.0, "geometry": "shapes", "clipped": false,
        "shapeOptions": {"guide": "circle", "radius": 500, "ringSpacing": 10, "rings": 1}
    });
    refused_by_template(&mut s, "object.repeater.make", &params);
    let inner = id_of(&s.execute("object.repeater.make", &json!({"ids": [boundary.0, art.0], "boundary": boundary.0})).unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(tile));
}

#[test]
fn template_areas_leave_out_compound_clipping_paths() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let source = rect(&mut s, 105.0, 0.0, 10.0, 10.0);
    name(&mut s, source, "Tile");
    let area = rect(&mut s, 150.0, 0.0, 10.0, 10.0);
    name(&mut s, area, "Tile");
    let outer = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    let inner = rect(&mut s, 220.0, 20.0, 20.0, 20.0);
    let clip = id_of(&s.execute("object.compoundPath.make", &json!({"ids": [outer.0, inner.0]})).unwrap());
    name(&mut s, clip, "Clip");
    // The compound, on top, becomes the group's clipping path.
    let template = id_of(&s.execute("object.clippingMask.make", &json!({"ids": [area.0, clip.0]})).unwrap());
    let document = &s.doc().unwrap().doc;
    let Some(NodeKind::Group { children, clip: true }) = document.node(template).map(|n| &n.kind) else { panic!("a clip group") };
    assert!(children.iter().any(|child| matches!(child.kind, NodeKind::Compound { .. }) && child.is_clipping_path()));
    s.execute(
        "object.repeater.make",
        &json!({
            "ids": [boundary.0, source.0, template.0],
            "boundary": boundary.0, "geometry": "template", "templateId": template.0, "clipped": false
        }),
    )
    .unwrap();
    assert_eq!(info(&mut s)["templateAreas"], 1, "a compound clipping path is not an area, as a plain one is not");
}

#[test]
fn template_uses_actual_symbol_area_dimensions_and_rejects_unplaceable_sources() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let line = id_of(&s.execute("shape.line", &json!({"x1": 105, "y1": 0, "x2": 120, "y2": 0})).unwrap());
    name(&mut s, line, "Symbol Area");
    let source = rect(&mut s, 125.0, 0.0, 10.0, 10.0);
    name(&mut s, source, "Symbol Area");
    let artwork = rect(&mut s, 150.0, 0.0, 10.0, 10.0);
    select(&mut s, &[artwork]);
    let area = id_of(&s.execute("symbol.new", &json!({"name": "Symbol Area"})).unwrap());
    s.edit("Resize the template symbol art", |doc, _| {
        std::sync::Arc::make_mut(&mut doc.symbols[0].art).transform(Affine::scale_non_uniform(0.5, 2.0), false);
        Ok(())
    })
    .unwrap();
    let expected = {
        let doc = &s.doc().unwrap().doc;
        doc.node(area).unwrap().geometric_bounds_with(&doc.symbol_boxes()).unwrap().size()
    };
    let template = id_of(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    let mut params = json!({"geometry": "template", "boundary": boundary.0, "templateId": template.0});
    params["ids"] = json!([boundary.0, line.0, template.0]);
    let before = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &params).is_err());
    assert_eq!(undo_steps(&s), before);
    assert!(s.doc().unwrap().doc.node(line).is_some());

    params["ids"] = json!([boundary.0, source.0, template.0]);
    let id = id_of(&s.execute("object.repeater.make", &params).unwrap());
    let RepeatKind::Repeater(grid) = &spec(&s, id).kind else { panic!("a Repeater") };
    let areas = grid.template.as_ref().unwrap().areas();
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].bounds.size(), expected);
}

#[test]
fn recursion_merges_tiles_by_boundary_tone_before_optional_coloring() {
    let mut s = session();
    let (boundary, source) = shapes(&mut s);
    let gradient = json!({
        "kind": "linear", "start": [0, 50], "end": [100, 50],
        "stops": [{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]
    });
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "gradient": gradient})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [boundary.0, source.0], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [source.0], "color": "#ff00ff"})).unwrap();
    let id = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({"geometry": "recursion", "recursionOptions": {"minSize": 6.25, "maxSize": 50, "tolerance": 0.03}}),
        )
        .unwrap(),
    );
    let RepeatKind::Repeater(grid) = &spec(&s, id).kind else { panic!("a Repeater") };
    assert!(grid.backdrop.sample.is_some(), "geometry alone requests a sample");
    let detailed = info(&mut s)["copies"].as_u64().unwrap();

    s.execute("object.repeater.options", &json!({"recursionOptions": {"tolerance": 1}})).unwrap();
    let merged = info(&mut s)["copies"].as_u64().unwrap();
    assert_eq!(merged, 4);
    assert!(detailed > merged, "an intensity gradient gives smaller tiles");
    let frame = render(&s);
    let left = frame.pixel(25, 25);
    assert!(left[0] > 220 && left[1] < 40 && left[2] > 220, "leave the source color: {left:?}");

    s.execute("object.repeater.options", &json!({"recursionOptions": {"sampleColors": true}})).unwrap();
    let frame = render(&s);
    let (dark, light) = (frame.pixel(25, 25), frame.pixel(75, 25));
    assert!(dark[0] < 110 && light[0] > 170 && dark[3] > 200 && light[3] > 200, "{dark:?}, {light:?}");
    assert_eq!(info(&mut s)["copies"], merged, "coloring leaves placements unchanged");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#ffffff"})).unwrap();
    s.execute("object.repeater.options", &json!({"recursionOptions": {"tolerance": 0.03}})).unwrap();
    assert_eq!(info(&mut s)["copies"], merged, "a live boundary edit refreshes the intensity sample");
}
