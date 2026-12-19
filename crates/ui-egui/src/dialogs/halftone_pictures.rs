//! The pictures beside the Style and Shape choices of Vector Halftone: a strip of the choice's dots from light
//! to dark, made by the halftone itself ([`Halftone::layers`]) and drawn in the ink of the surface.
//!
//! A named style's strip has the style's shape and angle. A shape's strip is turned by the stored Angle, and Custom's
//! strip has the stored Shape and Angle. The strips show plain mono dots, whatever the dialog's other fields hold.

use craft::ui::list::ThumbAspect;
use craft::ui::patterns::form_dialogs::{DialogFields, Param};
use craft::ui::primitives::ContentPainterCx;
use craft::ui::primitives::textures::{Priority, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::style::DataColor;
use craft_geom::{PathData, Rect};
use serde_json::json;
use vectorcraft_doc::color::Color;
use vectorcraft_doc::{Document, Node, NodeId};
use vectorcraft_effects::addons::halftone::{DotShape, Halftone, Samples, dot_nodes, style};

/// The rows of cells a strip shows.
const ROWS: u16 = 3;
/// The columns of cells a strip shows, at 0°.
const COLUMNS: u16 = 12;
/// The side of a cell, in points of the strip's own document.
const CELL: f64 = 6.0;

#[cfg(test)]
thread_local! {
    /// How many strips this thread has drawn.
    static DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a strip shows, and its key in the texture store.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Pattern {
    /// A named style, by its id.
    Style(String),
    /// A dot shape, by its id, turned by whole degrees (0..360).
    Shape(String, u16),
}

impl Pattern {
    /// The strip of the Style choice `id`, with `custom` the strip of Custom; `None` for an id the effect does not know.
    fn of_style(id: &str, custom: &Pattern) -> Option<Self> {
        Some(match style(id)? {
            Some(_) => Pattern::Style(id.to_owned()),
            None => custom.clone(),
        })
    }

    /// The strip of the Shape choice `id` at `angle` degrees.
    fn of_shape(id: &str, angle: f64) -> Self {
        // A full turn draws the same dots; an angle that is not a number is drawn at 0°.
        Pattern::Shape(id.to_owned(), angle.rem_euclid(360.0).round() as u16 % 360)
    }

    /// The strip's dots from a tone of about 7% at its left edge to about 93% at its right, over [`strip`] and past its
    /// edges; `None` for a shape the effect does not know.
    fn dots(&self) -> Option<Vec<(PathData, Color)>> {
        let mut params = json!({"frequency": 72.0 / CELL, "color": "#ffffff"});
        match self {
            Pattern::Style(id) => params["style"] = json!(id),
            Pattern::Shape(id, angle) => {
                DotShape::parse(id)?;
                params["shape"] = json!(id);
                params["angle"] = json!(angle);
            }
        }
        let halftone = Halftone::from_params(&params);
        // The ramp runs a cell past each end and two past the top and bottom, so no cell of the strip reads the empty
        // space around it.
        let art = strip().inflate(CELL, 2.0 * CELL);
        let (region, scale) = halftone.plan(art)?;
        let (w, h) = vectorcraft_render::region_pixels(region, scale);
        let row: Vec<u8> = (0..w)
            .flat_map(|x| {
                let tone = (region.x0 + (f64::from(x) + 0.5) / scale - art.x0) / art.width();
                let light = ((1.0 - tone.clamp(0.0, 1.0)) * 255.0).round() as u8;
                [light, light, light, 255]
            })
            .collect();
        let samples = Samples::new(row.repeat(h as usize), (w as usize, h as usize), region, scale, true, false)?;
        Some(halftone.layers(&samples, art, None).0)
    }

    /// The strip as a picture `width` pixels wide: white dots on nothing, for a tint to color.
    fn image(&self, width: u32) -> Option<egui::ColorImage> {
        #[cfg(test)]
        DRAWN.set(DRAWN.get() + 1);
        let area = strip();
        let mut doc = Document::new(area.width(), area.height());
        let mut layer = Node::clone(doc.layers.first()?);
        let mut next = layer.id.0;
        let dots = dot_nodes(self.dots()?, true, &mut || {
            next += 1;
            NodeId(next)
        });
        *layer.children_mut()? = dots;
        doc.layers = vec![layer.into()];
        let scale = f64::from(width.max(1)) / area.width();
        let img = vectorcraft_render::Renderer::new().render_region(&doc, area, scale, false);
        let rgba: Vec<u8> = (0..img.height).flat_map(|y| (0..img.width).map(move |x| (x, y))).flat_map(|(x, y)| img.pixel(x, y)).collect();
        Some(egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &rgba))
    }
}

/// The area of a strip in its own document.
fn strip() -> Rect {
    Rect::new(0.0, 0.0, f64::from(COLUMNS) * CELL, f64::from(ROWS) * CELL)
}

/// A strip and its width in pixels. The store keeps one picture per key, and the field and the open list show the same
/// strip at different sizes in one frame, so the size is part of the key.
type StripKey = (Pattern, u32);

/// Makes the strips for the texture store. A key always has the same picture.
struct Strips;

impl ThumbSource<StripKey> for Strips {
    fn revision(&self, key: &StripKey, _: &ThumbRequest) -> Revision {
        Revision::of(key)
    }

    fn render(&self, (pattern, _): &StripKey, request: &ThumbRequest) -> ThumbRender {
        pattern.image(request.side).map_or(ThumbRender::Blank, ThumbRender::Ready)
    }
}

/// Paints `pattern`'s strip in `rect`, made once per size and kept.
fn paint(cx: &ContentPainterCx, rect: egui::Rect, pattern: &Pattern) {
    let ctx = cx.painter.ctx();
    let strips = Thumbnails::<StripKey>::in_context(ctx, "halftone-strips", ThumbnailOptions::new());
    let request = ThumbRequest::exact(rect.width(), cx.pixels_per_point());
    let state = strips.state(ctx, &Strips, &(pattern.clone(), request.side), &request, Priority::VISIBLE);
    strips.paint(cx, rect, &state, &ThumbPaint::default().checker(false).tint(DataColor::new(cx.ink())));
}

/// The stored angle, 45° without one.
fn angle(fields: &DialogFields) -> f64 {
    fields.number("angle").unwrap_or(45.0)
}

/// Adds its strip to each choice of the Style row `row`.
pub(super) fn with_styles(row: Param, fields: &DialogFields) -> Param {
    let custom = Pattern::of_shape(fields.text("shape").unwrap_or("circle"), angle(fields));
    row.option_pictures(ThumbAspect::new(COLUMNS, ROWS), move |id, cx, rect| {
        if let Some(pattern) = Pattern::of_style(id, &custom) {
            paint(cx, rect, &pattern);
        }
    })
}

/// Adds its strip to each choice of the Shape row `row`.
pub(super) fn with_shapes(row: Param, fields: &DialogFields) -> Param {
    let angle = angle(fields);
    row.option_pictures(ThumbAspect::new(COLUMNS, ROWS), move |id, cx, rect| paint(cx, rect, &Pattern::of_shape(id, angle)))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::VectorcraftApp;
    use crate::dialogs::halftone;
    use crate::tests::panel_harness::Panel;

    /// The share of `image` the dots cover between the fractions `from` and `to` of its width.
    fn ink(image: &egui::ColorImage, from: f64, to: f64) -> f64 {
        let width = image.size[0];
        let columns = (width as f64 * from) as usize..(width as f64 * to) as usize;
        let covered: f64 =
            image.pixels.chunks(width).flat_map(|row| row.get(columns.clone()).unwrap_or_default()).map(|p| f64::from(p.a()) / 255.0).sum();
        covered / (columns.len() * image.size[1]) as f64
    }

    fn named(id: &str) -> egui::ColorImage {
        Pattern::Style(id.into()).image(96).expect("a strip")
    }

    /// A strip runs from light at the left to dark at the right, and follows the style's shape and its angle.
    #[test]
    fn strips_run_light_to_dark_and_follow_the_style() {
        let dots = named("gridDots");
        let (light, middle, dark) = (ink(&dots, 0.0, 0.25), ink(&dots, 0.375, 0.625), ink(&dots, 0.75, 1.0));
        assert!(light < middle && middle < dark, "the ink grows to the right: {light}, {middle}, {dark}");
        assert_ne!(dots.pixels, named("gridLines").pixels, "another shape has another strip");
        assert_ne!(dots.pixels, named("gridDotsAngle").pixels, "another angle has another strip");
    }

    /// Custom's strip is the stored Shape at the stored Angle, as the named style of that shape and angle draws it.
    #[test]
    fn custom_shows_the_stored_shape_and_angle() {
        let custom = Pattern::of_style("custom", &Pattern::of_shape("line", 45.0)).expect("Custom has a strip");
        assert_eq!(custom.image(96).expect("a strip").pixels, named("gridLinesAngle").pixels);
        let turned = Pattern::of_shape("line", -45.0);
        assert_ne!(turned.image(96).expect("a strip").pixels, named("gridLinesAngle").pixels, "the strip turns with the angle's sign");
    }

    /// Angles a full turn apart share a strip, an angle that rounds up to a full turn is drawn at 0°, and so is one that
    /// is not a number.
    #[test]
    fn equal_angles_share_a_strip() {
        assert_eq!(Pattern::of_shape("line", 405.0), Pattern::of_shape("line", 45.0));
        for angle in [359.7, f64::NAN, f64::INFINITY] {
            assert_eq!(Pattern::of_shape("line", angle), Pattern::of_shape("line", 0.0), "{angle}");
        }
    }

    /// A style or shape the effect does not know, as a newer file may store, has no strip.
    #[test]
    fn unknown_choices_have_no_strip() {
        assert_eq!(Pattern::of_style("unknown", &Pattern::of_shape("circle", 0.0)), None);
        assert!(Pattern::of_shape("unknown", 0.0).image(96).is_none());
    }

    /// Opens the dialog of `command` over a drawing with one selected ellipse.
    fn open(command: &str, params: Value) -> Panel {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 120, "height": 100})).unwrap();
        app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        crate::menus::invoke(&mut panel.app(), command, params);
        panel.frame();
        panel.frame();
        assert!(panel.shows("Style"), "{command} is open");
        panel
    }

    /// The places `panel`'s next frame paints strips at: the only pictures four times as wide as high.
    fn strips_shown(panel: &mut Panel) -> Vec<egui::Rect> {
        let wide = |r: egui::Rect| r.height() > 0.0 && (r.width() / r.height() - f32::from(COLUMNS) / f32::from(ROWS)).abs() < 0.1;
        panel
            .paint_at(1.0)
            .0
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => Some(mesh.calc_bounds()),
                egui::Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect),
                _ => None,
            })
            .filter(|r| wide(*r))
            .collect()
    }

    /// Both dialogs show a strip on the Style and Shape fields and beside the choices of the open list. Opening the
    /// list changes neither the drawing nor its undo steps, and a later frame draws no strip again.
    #[test]
    fn both_dialogs_show_strips_and_draw_them_once() {
        let live = json!({"effect": vectorcraft_effects::addons::halftone::HALFTONE});
        for (command, params) in [(halftone::CMD, json!({})), ("effect.dialog", live)] {
            let mut panel = open(command, params);
            let on_fields = strips_shown(&mut panel);
            for field in ["Style", "Shape"] {
                let at = panel.rect_role(field, craft::ui::contract::Role::COMBO_BOX);
                assert!(on_fields.iter().any(|r| at.contains_rect(*r)), "{command}: {field} shows its choice's strip: {on_fields:?}");
            }
            let undo = panel.app().session.doc().unwrap().history.undo.len();
            let doc = panel.app().session.doc().unwrap().doc.clone();
            for (field, choices) in [("Style", ["Custom", "Grid Dots Angle"]), ("Shape", ["Circle", "Line"])] {
                panel.click_role(field, craft::ui::contract::Role::COMBO_BOX);
                // The store makes a limited number of pictures in one frame; the next ones make the rest.
                panel.frame();
                panel.frame();
                let shown = strips_shown(&mut panel);
                for choice in choices {
                    let at = panel.rect_role(choice, craft::ui::contract::Role::LIST_BOX_OPTION);
                    assert!(shown.iter().any(|r| at.contains_rect(*r)), "{command}: {choice} shows its strip: {shown:?}");
                }
                let drawn = DRAWN.get();
                assert_eq!(strips_shown(&mut panel), shown, "{command}: the strips of {field} stay");
                assert_eq!(DRAWN.get(), drawn, "{command}: a later frame draws no strip of {field} again");
                panel.key(egui::Key::Escape, egui::Modifiers::NONE);
                panel.frame();
            }
            let app = panel.app();
            let st = app.session.doc().unwrap();
            assert_eq!((&st.doc, st.history.undo.len()), (&doc, undo), "{command}: the lists change nothing");
        }
    }
}
