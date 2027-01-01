//! What the dialogs and panels of this crate use of the app's `dialogs::halftone_pictures`.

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
pub const ROWS: u16 = 3;

/// The columns of cells a strip shows, at 0°.
pub const COLUMNS: u16 = 12;

/// The side of a cell, in points of the strip's own document.
const CELL: f64 = 6.0;

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// How many strips this thread has drawn.
    pub static DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a strip shows, and its key in the texture store.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Pattern {
    /// A named style, by its id.
    Style(String),
    /// A dot shape, by its id, turned by whole degrees (0..360).
    Shape(String, u16),
}

impl Pattern {
    /// The strip of the Style choice `id`, with `custom` the strip of Custom; `None` for an id the effect does not know.
    pub fn of_style(id: &str, custom: &Pattern) -> Option<Self> {
        Some(match style(id)? {
            Some(_) => Pattern::Style(id.to_owned()),
            None => custom.clone(),
        })
    }

    /// The strip of the Shape choice `id` at `angle` degrees.
    pub fn of_shape(id: &str, angle: f64) -> Self {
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
    pub fn image(&self, width: u32) -> Option<egui::ColorImage> {
        #[cfg(any(test, feature = "testing"))]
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
        let opts = vectorcraft_render::RenderOptions::for_region_preview(false);
        let img = vectorcraft_render::Renderer::for_pictures().render_region_with(&doc, area, scale, &opts);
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
pub fn angle(fields: &DialogFields) -> f64 {
    fields.number("angle").unwrap_or(45.0)
}

/// Adds its strip to each choice of the Style row `row`.
pub(crate) fn with_styles(row: Param, fields: &DialogFields) -> Param {
    let custom = Pattern::of_shape(fields.text("shape").unwrap_or("circle"), angle(fields));
    row.option_pictures(ThumbAspect::new(COLUMNS, ROWS), move |id, cx, rect| {
        if let Some(pattern) = Pattern::of_style(id, &custom) {
            paint(cx, rect, &pattern);
        }
    })
}

/// Adds its strip to each choice of the Shape row `row`.
pub(crate) fn with_shapes(row: Param, fields: &DialogFields) -> Param {
    let angle = angle(fields);
    row.option_pictures(ThumbAspect::new(COLUMNS, ROWS), move |id, cx, rect| paint(cx, rect, &Pattern::of_shape(id, angle)))
}
