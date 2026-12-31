use super::*;
use crate::VectorcraftApp;
use craft::behavior::kurbo::Vec2;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use egui::{Ui, vec2};
use serde_json::json;
use vectorcraft_effects::{GRAPHIC_MAX_OFFSET, GRAPHIC_SCALE_RANGE, MAP_ART, SurfaceMap};

#[test]
fn map_art_offers_clear_all_when_maps_exist_without_surfaces() {
    let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let effect = vectorcraft_effects::CLASSIC_REVOLVE;
    let mut data = super::super::three_d::data(&app, Some(effect), &serde_json::Map::new());
    data.surface_error = Some("Revolve profile is too complex".into());
    let mut fields = DialogFields::new();
    assert_eq!(map_art_params(&data, &fields, effect).len(), 1);
    store_map(&mut fields, 1, Some(&map(0.0)));
    let rows = map_art_params(&data, &fields, effect);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].key, "__mapSurfaceError");
    assert_eq!(rows[1].key, "__mapActions");

    data.surface_error = None;
    data.surfaces = Some(Default::default());
    let rows = map_art_params(&data, &fields, effect);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, "__mapActions");
    assert!(map_art_params(&data, &DialogFields::new(), effect).is_empty());
}

fn flat_symbol_picture(x: f64, y: f64) -> std::sync::Arc<egui::ColorImage> {
    use craft::ui::dialog::StackDialog as _;

    use crate::tests::panel_harness::Panel;

    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        app.tick(ui.ctx());
        app.ui(ui);
    }

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400, "colorMode": "rgb"})).unwrap();
    app.run("shape.rectangle", json!({"x": x, "y": y, "width": 60, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#ee0099"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    // An imported symbol may retain arbitrary art coordinates. Local symbol creation
    // normalizes them, so build this original document fixture without normalizing it.
    let shape = app.session.doc().unwrap().selection.objects[0];
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let original = doc.node(shape).expect("the fixture rectangle").clone();
    let art = doc.reid_with_connectors(&original);
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Bounds probe".into(), art: std::sync::Arc::new(art), dynamic: false });
    let bounds = vectorcraft_effects::graphic_bounds(&app.session.doc().unwrap().doc, "Bounds probe").expect("the synthetic symbol has bounds");
    assert_eq!((bounds.x0, bounds.y0, bounds.width(), bounds.height()), (x, y, 60.0, 40.0));
    app.run("path.create", json!({"d": "M100 100L200 100L200 200L100 200Z"})).unwrap();
    let mut panel = Panel::recording(app, draw);
    panel.room(vec2(1440.0, 900.0));
    panel.app().run("effect.dialog", json!({"effect": vectorcraft_effects::CLASSIC_REVOLVE, "item": null})).unwrap();
    panel.frame();
    let ctx = panel.ctx().clone();
    for (key, value) in [(PAGE, json!(MAP_PAGE)), (MAP_SYMBOL, json!("Bounds probe"))] {
        let set = super::super::three_d::with_fields(&mut panel.app(), |dialog| dialog.set_json_field(&ctx, key, value));
        assert!(matches!(set, Some(Ok(()))), "the real Map Art field {key} accepts its fixture: {set:?}");
        panel.frame();
    }
    for _ in 0..3 {
        panel.frame();
    }
    let surface = panel.rect_role("Surface", craft::ui::contract::Role::CANVAS);
    let mut output = panel.take_paint();
    let images: std::collections::HashMap<_, _> =
        output.textures_delta.set.iter().flat_map(|(id, deltas)| deltas.iter().map(move |delta| (*id, delta.image.clone()))).collect();
    output.textures_delta.clear();
    let mut pictures = std::collections::HashMap::new();
    for shape in crate::tests_labels::flat_painted_shapes(&output.shapes) {
        let egui::Shape::Mesh(mesh) = shape else { continue };
        if mesh.texture_id == egui::TextureId::default() || !images.contains_key(&mesh.texture_id) {
            continue;
        }
        let points: Vec<_> = mesh.vertices.iter().map(|vertex| vertex.pos).collect();
        let rect = egui::Rect::from_points(&points);
        if rect.width() > 4.0 && rect.height() > 4.0 && surface.contains_rect(rect) {
            pictures.insert(mesh.texture_id, rect);
        }
    }
    assert_eq!(pictures.len(), 1, "the flat surface paints one symbol picture: {pictures:?}");
    let (texture, rect) = pictures.into_iter().next().expect("the symbol picture");
    assert!(rect.center().distance(surface.center()) < 1.0, "a zero-offset map is centered independently of the symbol's coordinates");
    let egui::ImageData::Color(image) = images[&texture].clone();
    image
}

// Full app frames and the actual uploaded symbol picture distinguish clipping from correct box geometry.
#[test]
fn a_centered_map_symbol_fills_every_quadrant_of_its_preview() {
    let image = flat_symbol_picture(-30.0, -20.0);
    assert_symbol_picture_is_complete(&image);
}

#[test]
fn a_translated_map_symbol_fills_its_preview_without_moving_the_box() {
    let image = flat_symbol_picture(130.0, 80.0);
    assert_symbol_picture_is_complete(&image);
}

fn assert_symbol_picture_is_complete(image: &egui::ColorImage) {
    let [width, height] = image.size;
    assert!(width >= 8 && height >= 8, "the real preview has sampled pixels");
    let samples = [(width / 4, height / 4), (3 * width / 4, height / 4), (width / 4, 3 * height / 4), (3 * width / 4, 3 * height / 4)]
        .map(|(x, y)| image.pixels[y * width + x].to_array());
    assert!(
        samples.iter().all(|[r, g, b, a]| *r > 180 && *g < 60 && *b > 100 && *a > 200),
        "the symbol fills all preview quadrants, rather than being clipped at its original origin: {samples:?}"
    );
}

fn map(rotation: f64) -> SurfaceMap {
    SurfaceMap { surface: 1, symbol: "S".into(), x: 10.0, y: 5.0, scale_x: 200.0, scale_y: 50.0, rotation }
}

#[test]
fn a_flat_view_box_edit_moves_scales_and_turns_the_map_within_its_clamps() {
    let rect = art_rect((20.0, 10.0));
    let m = map(30.0);
    assert_eq!(map_of_box(&map_box(&m, rect), rect, &m), m, "the box and the map are one value");

    let far = map_box(&m, rect).moved(Vec2::new(GRAPHIC_MAX_OFFSET * 4.0, 0.0));
    assert_eq!(map_of_box(&far, rect, &m).x, GRAPHIC_MAX_OFFSET);

    let huge = SurfaceMap { scale_x: GRAPHIC_SCALE_RANGE.1 * 2.0, ..m.clone() };
    assert_eq!(map_of_box(&map_box(&huge, rect), rect, &huge).scale_x, GRAPHIC_SCALE_RANGE.1);

    let turned = map(190.0);
    assert_eq!(map_of_box(&map_box(&turned, rect), rect, &turned).rotation, -170.0, "a turn wraps to ±180");
}

#[test]
fn a_canceled_drag_puts_back_its_own_surfaces_map_and_keeps_the_others_edits() {
    let at_press = json!([{"surface": 2, "symbol": "S"}, {"surface": 1, "symbol": "S", "x": 10.12345}]);
    // The drag's own writes: surface 1 moved, and the whole list written out with every field and sorted.
    let mut dragged = DialogFields::new();
    dragged.set(MAP_ART, FieldValue::Json(at_press.clone()));
    store_map(&mut dragged, 1, Some(&SurfaceMap { x: 20.0, ..map(0.0) }));
    let current = json_field(&dragged, MAP_ART);
    assert_ne!(current, at_press);
    assert_eq!(restored_maps(&current, &at_press, 1, true), at_press, "Escape restores the press snapshot after a drag");

    // Another surface changed while the box was held: only the dragged surface's entry goes back.
    let mut other = dragged.clone();
    store_map(&mut other, 2, Some(&SurfaceMap { surface: 2, ..map(0.0) }));
    let current = json_field(&other, MAP_ART);
    let restored = vectorcraft_effects::surface_maps(&json!({ MAP_ART: restored_maps(&current, &at_press, 1, false) }));
    let of = |surface: usize| restored.iter().find(|m| m.surface == surface).cloned();
    assert_eq!(of(2), Some(SurfaceMap { surface: 2, ..map(0.0) }), "surface 2's later edit stays");
    assert_eq!(of(1).map(|m| m.x), Some(10.12345), "surface 1 is as the press found it");

    let explicit_default = json!([{"surface": 1, "symbol": "S", "x": 20.0}, {"surface": 2, "symbol": "S", "x": 0}]);
    assert_eq!(
        restored_maps(&explicit_default, &at_press, 1, false),
        json!([{"surface": 1, "symbol": "S", "x": 10.12345}, {"surface": 2, "symbol": "S", "x": 0}]),
        "Escape keeps surface 2's explicit default and restores surface 1's entry"
    );

    let at_press_with_transform =
        json!([{"surface": 1, "symbol": "S", "x": 10.12345, "y": -5.5, "scaleX": 123.5, "scaleY": 87.5, "rotation": 17.25}]);
    let changed_symbol = json!([{"surface": 2, "symbol": "S", "x": 0}, {"surface": 1, "symbol": "T", "x": 20.0}]);
    assert_eq!(
        restored_maps(&changed_symbol, &at_press_with_transform, 1, false),
        json!([
            {"surface": 2, "symbol": "S", "x": 0},
            {"surface": 1, "symbol": "T", "x": 10.12345, "y": -5.5, "scaleX": 123.5, "scaleY": 87.5, "rotation": 17.25},
        ]),
        "the new symbol keeps the transform from the press and surface 2 stays first with its original fields"
    );

    // A surface with no map at the press loses the one the drag could not have made.
    let none_then = json!([{"surface": 2, "symbol": "T"}]);
    assert_eq!(restored_maps(&current, &none_then, 1, false).as_array().map(|list| list.len()), Some(1));
}

#[test]
fn map_offsets_keep_the_points_a_document_unit_converts_to() {
    // 10 mm, as the X and Y rows hand it over in points.
    let ten_mm = 10.0 * 72.0 / 25.4;
    let mut fields = DialogFields::new();
    store_map(&mut fields, 1, Some(&map(0.0)));
    assert_eq!(set_map_value(&mut fields, "mapX", json!(ten_mm)), Ok(()));
    assert_eq!(set_map_value(&mut fields, "mapY", json!(-ten_mm)), Ok(()));
    let stored = maps_of(&fields).into_iter().find(|m| m.surface == 1).map(|m| (m.x, m.y));
    assert_eq!(stored, Some((ten_mm, -ten_mm)), "the typed offset is stored unrounded");
    let refusal = set_map_value(&mut fields, "mapX", json!(GRAPHIC_MAX_OFFSET * 2.0)).unwrap_err();
    assert!(refusal.contains(&format!("to {GRAPHIC_MAX_OFFSET}")), "{refusal}");
    assert_eq!(maps_of(&fields).first().map(|m| m.x), Some(ten_mm), "a refused offset leaves the map as it was");
    assert_eq!(set_map_value(&mut fields, "mapX", json!(GRAPHIC_MAX_OFFSET + 1e-9)), Ok(()), "the end converted from another unit");
    assert_eq!(maps_of(&fields).first().map(|m| m.x), Some(GRAPHIC_MAX_OFFSET), "the offset keeps to its bounds");

    // A frame without a box edit leaves those numbers as they are.
    let rect = art_rect((20.0, 10.0));
    let typed = SurfaceMap { x: ten_mm, y: -ten_mm, ..map(0.0) };
    let drawn = map_box(&typed, rect);
    assert_eq!(map_after_edit(&drawn, &drawn, rect, &typed), None);
    let dragged = drawn.moved(Vec2::new(1.0, 0.0));
    assert!(map_after_edit(&dragged, &drawn, rect, &typed).is_some(), "a drag still edits the map");
}
