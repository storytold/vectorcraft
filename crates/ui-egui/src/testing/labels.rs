//! What a frame painted: its shapes in paint order and its text.

use egui::epaint::Shape;
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

/// An app with one empty 100 × 100 pt document.
pub fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app
}

/// Every string painted by `f` in a headless frame (app fonts installed), one per line. The second
/// of two frames: windows size themselves invisibly in their first.
pub fn painted_text(app: &mut VectorcraftApp, mut f: impl FnMut(&mut VectorcraftApp, &mut egui::Ui)) -> String {
    let ctx = crate::testing::ui_context();
    ctx.run_ui(egui::RawInput::default(), |ui| f(app, ui)).textures_delta.clear();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| f(app, ui));
    out.textures_delta.clear();
    shapes_text(&out)
}

/// Text shapes in paint order, with their composed window transform.
pub fn text_shapes(out: &egui::FullOutput) -> Vec<(&egui::epaint::TextShape, egui::emath::TSTransform)> {
    use egui::emath::TSTransform;

    fn collect<'a>(shape: &'a Shape, transform: TSTransform, out: &mut Vec<(&'a egui::epaint::TextShape, TSTransform)>) {
        match shape {
            Shape::Text(text) => out.push((text, transform)),
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, transform, out)),
            Shape::PaintChunk(shapes) => shapes.iter().for_each(|clipped| {
                collect(&clipped.shape, transform * clipped.transform_after_tessellation, out);
            }),
            _ => {}
        }
    }
    let mut text = Vec::new();
    for clipped in &out.shapes {
        collect(&clipped.shape, clipped.transform_after_tessellation, &mut text);
    }
    text
}

/// Every painted shape other than `Shape::Vec` and `Shape::PaintChunk` (whose members it lists
/// instead), in paint order, with its composed window transform and the clip rectangle it is drawn in.
pub fn painted_shapes(clipped: &[egui::epaint::ClippedShape]) -> Vec<(&Shape, egui::emath::TSTransform, egui::Rect)> {
    use egui::emath::TSTransform;

    fn collect<'a>(shape: &'a Shape, transform: TSTransform, clip: egui::Rect, out: &mut Vec<(&'a Shape, TSTransform, egui::Rect)>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, transform, clip, out)),
            Shape::PaintChunk(shapes) => shapes.iter().for_each(|clipped| {
                collect(&clipped.shape, transform * clipped.transform_after_tessellation, clip.intersect(transform * clipped.clip_rect), out);
            }),
            shape => out.push((shape, transform, clip)),
        }
    }
    let mut shapes = Vec::new();
    for clipped in clipped {
        collect(&clipped.shape, clipped.transform_after_tessellation, clipped.clip_rect, &mut shapes);
    }
    shapes
}

/// [`painted_shapes`] as owned shapes, each moved by its transform.
pub fn flat_painted_shapes(clipped: &[egui::epaint::ClippedShape]) -> Vec<Shape> {
    painted_shapes(clipped)
        .into_iter()
        .map(|(shape, transform, _)| {
            let mut shape = shape.clone();
            shape.transform(transform);
            shape
        })
        .collect()
}

/// Every string a frame painted, one per line.
pub fn shapes_text(out: &egui::FullOutput) -> String {
    let mut text = String::new();
    for (shape, _) in text_shapes(out) {
        text.push_str(shape.galley.text());
        text.push('\n');
    }
    text
}
