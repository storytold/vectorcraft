//! The canvas draws what live-effect plug-ins show besides their geometry, over the art, where it
//! draws their effects (`canvas::plugin_overlays`, the art marks): not in Outline view, for hidden
//! objects, in layers whose Preview is off or in hidden templates. The overlays come with the frame
//! that ran the plug-ins: the canvas never runs one to show them.

use egui::{Pos2, vec2};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_plugins::overlay::{FORMAT, Line, Overlay};
use vectorcraft_plugins::wat as tpl;

use crate::VectorcraftApp;

/// The colour of the line [`install_showing`]'s plug-ins show.
const BLUE: [u8; 4] = [10, 20, 250, 255];

/// An app with a new 400 × 300 pt document, whose canvas renders on this thread.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    // A worker's frame would land later than the tests look.
    app.canvas.worker_started = true;
    app
}

/// Installs live-effect plug-in `id`, which keeps the geometry it is given and shows one
/// [`BLUE`] line a pixel wide through (50, 50), (150, 50) and (150, 120).
fn install_showing(app: &mut VectorcraftApp, id: &str) {
    let overlay = Overlay { lines: vec![Line { color: BLUE, width: 0.0, points: vec![[50.0, 50.0], [150.0, 50.0], [150.0, 120.0]] }] };
    let output = json!({"overlay": {"format": FORMAT, "data": vectorcraft_format::base64_encode(&overlay.encode())}});
    let module = wat::parse_str(tpl::returning(&tpl::showing_effect(id), &output.to_string())).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
}

/// The points of each [`BLUE`] line the art marks draw after one canvas frame.
fn drawn(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<Vec<[f32; 2]>> {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
    ctx.run_ui(raw, |ui| crate::canvas::show(app, ui)).textures_delta.clear();
    let Some(view) = app.canvas_view() else { return vec![] };
    let marks = crate::canvas::marks::marks_of(app, &view);
    marks.plugin.iter().flat_map(|o| &o.lines).filter(|l| l.color == BLUE).map(|l| l.points.clone()).collect()
}

/// The canvas draws a live effect's overlay as the plug-in drew it, but not in Outline view nor
/// for a hidden object.
#[test]
fn the_canvas_draws_what_a_live_effect_shows() {
    let mut app = app();
    install_showing(&mut app, "test.ui.overlay");
    let id = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 60, "height": 60})).unwrap()["id"].clone();
    let ctx = crate::testing::ui_context();
    assert!(drawn(&mut app, &ctx).is_empty(), "no effect yet");
    app.run("effect.apply", json!({"effect": "plugin.test.ui.overlay"})).unwrap();
    assert_eq!(drawn(&mut app, &ctx), [vec![[50.0, 50.0], [150.0, 50.0], [150.0, 120.0]]], "the line as the plug-in drew it");
    // Outline view draws no effects, and a hidden object nothing.
    app.run("view.outline", json!({})).unwrap();
    assert!(drawn(&mut app, &ctx).is_empty(), "Outline view");
    app.run("view.outline", json!({})).unwrap();
    assert_eq!(drawn(&mut app, &ctx).len(), 1);
    app.run("object.hide", json!({"ids": [id]})).unwrap();
    assert!(drawn(&mut app, &ctx).is_empty(), "hidden");
    vectorcraft_plugins::registry::remove("test.ui.overlay");
}

/// Installing a live-effect plug-in shows the overlays of objects that have its effect already,
/// with no edit, and removing it takes them away.
#[test]
fn installing_a_plug_in_shows_its_overlays_without_an_edit() {
    const ID: &str = "test.ui.overlay.installed";
    let mut app = app();
    install_showing(&mut app, ID);
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 60, "height": 60})).unwrap();
    app.run("effect.apply", json!({"effect": format!("plugin.{ID}")})).unwrap();
    let ctx = crate::testing::ui_context();
    assert_eq!(drawn(&mut app, &ctx).len(), 1);
    let revision = app.session.active().unwrap().revision;
    assert!(vectorcraft_plugins::registry::remove(ID));
    assert_eq!(drawn(&mut app, &ctx).len(), 0, "removed");
    install_showing(&mut app, ID);
    assert_eq!(drawn(&mut app, &ctx).len(), 1, "installed again");
    assert_eq!(app.session.active().unwrap().revision, revision, "no edit");
    vectorcraft_plugins::registry::remove(ID);
}

/// Overlays show where the canvas draws effects, which Layer Options decide as drawing does: not
/// in a layer whose Preview is off (it draws in outline) nor in a template layer Hide Template
/// hides, and in Outline view in a template layer, which stays in Preview.
#[test]
fn overlays_show_where_the_canvas_draws_effects() {
    let mut app = app();
    install_showing(&mut app, "test.ui.overlay.layers");
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 60, "height": 60})).unwrap();
    app.run("effect.apply", json!({"effect": "plugin.test.ui.overlay.layers"})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id.0;
    let ctx = crate::testing::ui_context();
    assert_eq!(drawn(&mut app, &ctx).len(), 1);
    app.run("layer.setProps", json!({"id": layer, "preview": false})).unwrap();
    assert_eq!(drawn(&mut app, &ctx).len(), 0, "Preview off");
    app.run("layer.setProps", json!({"id": layer, "preview": true, "template": true})).unwrap();
    assert_eq!(drawn(&mut app, &ctx).len(), 1, "a template layer");
    app.run("view.template", json!({})).unwrap();
    assert_eq!(drawn(&mut app, &ctx).len(), 0, "Hide Template");
    app.run("view.template", json!({})).unwrap();
    app.run("view.outline", json!({})).unwrap();
    assert_eq!(drawn(&mut app, &ctx).len(), 1, "a template layer in Outline view");
    app.run("layer.setProps", json!({"id": layer, "template": false})).unwrap();
    assert_eq!(drawn(&mut app, &ctx).len(), 0, "an ordinary layer in Outline view");
    vectorcraft_plugins::registry::remove("test.ui.overlay.layers");
}

/// The overlays of an open document stay when another document closes right after a frame that shows an
/// edit, also when the plug-ins' cache no longer holds their results.
#[test]
fn a_background_close_keeps_the_overlays_of_the_open_document() {
    const ID: &str = "test.ui.overlay.close";
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.canvas.worker_started = true;
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    install_showing(&mut app, ID);
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 60, "height": 60})).unwrap();
    app.run("effect.apply", json!({"effect": format!("plugin.{ID}")})).unwrap();
    let ctx = crate::testing::ui_context();
    app.tick(&ctx);
    assert_eq!(drawn(&mut app, &ctx).len(), 1);
    let mut other = (*app.session.active().unwrap().doc).clone();
    // An edit elsewhere, and the frame that shows it.
    app.run("shape.rectangle", json!({"x": 300, "y": 200, "width": 20, "height": 20})).unwrap();
    app.tick(&ctx);
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
    ctx.run_ui(raw, |ui| crate::canvas::show(&mut app, ui)).textures_delta.clear();
    // The cache starts over past 512 results.
    let (layer, first) = (other.layers[0].id, other.layers[0].children().unwrap()[0].id);
    for i in 1..=600 {
        let mut n = vectorcraft_doc::Node::clone(other.node(first).unwrap());
        n.id = other.alloc_id();
        n.transform(craft_geom::Affine::scale(1.0 + f64::from(i) / 1000.0), false);
        other.insert(Some(layer), 1, n).unwrap();
    }
    let _ = vectorcraft_render::Renderer::new().render(&other, 800, 600, craft_geom::Affine::IDENTITY, &Default::default());
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    for frame in 0..3 {
        app.tick(&ctx);
        assert_eq!(drawn(&mut app, &ctx).len(), 1, "frame {frame} after the close");
    }
    vectorcraft_plugins::registry::remove(ID);
}

/// A heavy document renders on the worker, and the overlays come with the worker's frame, from
/// the runs that rendering made: until it lands, the canvas shows those of the frame it shows.
#[test]
fn a_heavy_documents_overlays_come_with_the_workers_frame() {
    let mut app = app();
    install_showing(&mut app, "test.ui.overlay.worker");
    let fx = json!({"effect": "plugin.test.ui.overlay.worker"});
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 60, "height": 60})).unwrap();
    app.run("effect.apply", fx.clone()).unwrap();
    let ctx = crate::testing::ui_context();
    assert_eq!(drawn(&mut app, &ctx).len(), 1);
    // From here on, frames render on a worker this test drives. The frame shown is so slow that
    // not even the part an edit changes is drawn again here (`canvas::raster::changed_pixels`).
    let (worker, jobs, done) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    (app.canvas.last_ms, app.canvas.from_worker) = (10_000.0, true);
    app.run("shape.rectangle", json!({"x": 140, "y": 40, "width": 60, "height": 60})).unwrap();
    app.run("effect.apply", fx).unwrap();
    assert_eq!(drawn(&mut app, &ctx).len(), 1, "the frame shown is from before the second rectangle");
    let job = jobs.try_recv().expect("the new frame went to the worker");
    let frame = crate::render_worker::render(&mut vectorcraft_render::Renderer::new(), &mut None, job);
    done.send(crate::render_worker::Done { ms: 50.0, ..frame }).unwrap();
    assert_eq!(drawn(&mut app, &ctx).len(), 2, "the worker's frame, with both");
    vectorcraft_plugins::registry::remove("test.ui.overlay.worker");
}
