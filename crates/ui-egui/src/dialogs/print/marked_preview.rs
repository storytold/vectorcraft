//! Compose the writer's printer marks over the picture on the Print dialog's draggable preview sheet.

use std::sync::Arc;

use egui::{ColorImage, Rect, TextureHandle, TextureOptions};
use image::RgbaImage;
use image::imageops::{FilterType, overlay, resize};
use serde_json::Value;
use vectorcraft_doc::{Document, NodeKind};
use vectorcraft_pdf::{MarkSettings, PreviewMarks, PrintSettings};

use super::{ART_PX, DRect, Open, VectorcraftApp, egui_rect};

pub(super) struct Picture {
    document: (u64, u64),
    settings: Value,
    ppd: Option<crate::print::PpdStamp>,
    sheet: usize,
    picture: Option<(Rect, TextureHandle)>,
}

pub(super) fn picture(
    app: &VectorcraftApp,
    open: &mut Open,
    settings: &Value,
    sheet: usize,
    image_box: Rect,
    art: impl FnOnce(&Document) -> ColorImage,
) -> Option<(Rect, TextureHandle)> {
    let st = app.session.active()?;
    let document = (st.uid, st.revision);
    if let Some(cached) = &open.marked
        && cached.document == document
        && cached.settings == *settings
        && cached.ppd == open.ppd_stamp
        && cached.sheet == sheet
    {
        return cached.picture.clone();
    }
    let picture = compose(app, &st.doc, settings, sheet, image_box, art);
    open.marked = Some(Picture { document, settings: settings.clone(), ppd: open.ppd_stamp.clone(), sheet, picture: picture.clone() });
    picture
}

fn compose(
    app: &VectorcraftApp,
    doc: &Document,
    settings: &Value,
    sheet: usize,
    image_box: Rect,
    art: impl FnOnce(&Document) -> ColorImage,
) -> Option<(Rect, TextureHandle)> {
    let marks: MarkSettings = serde_json::from_value(settings["marks"].clone()).ok()?;
    if !vectorcraft_pdf::printer_marks(&marks).any() {
        return None;
    }
    let settings: PrintSettings = serde_json::from_value(settings.clone()).ok()?;
    let marks = vectorcraft_engine::cmd::print::preview_marks(doc, settings, sheet).ok()??;
    let (marks_doc, mark_box) = placed_marks(marks)?;
    let whole = image_box.union(egui_rect(&mark_box));
    let scale = ART_PX as f32 / whole.width().max(whole.height()).max(1.0);
    let pixel_size = |r: Rect| ((r.width() * scale).ceil().max(1.0) as u32, (r.height() * scale).ceil().max(1.0) as u32);
    let (width, height) = pixel_size(whole);
    let mut raster = RgbaImage::new(width, height);
    let mut place = |rect: Rect, pixels| {
        let (w, h) = pixel_size(rect);
        let source = resize(&pixels, w, h, FilterType::Triangle);
        let offset = (rect.min - whole.min) * scale;
        overlay(&mut raster, &source, i64::from(offset.x.round() as u32), i64::from(offset.y.round() as u32));
    };
    place(image_box, rgba(art(doc))?);
    let marks = crate::graphics::transparent_region(&marks_doc, mark_box, f64::from(scale));
    place(egui_rect(&mark_box), rgba(marks)?);
    let image = ColorImage::from_rgba_unmultiplied([width as usize, height as usize], raster.as_raw());
    let texture = app.ui_ctx.as_ref()?.load_texture("print-preview-marks", image, TextureOptions::LINEAR);
    Some((whole, texture))
}

fn placed_marks(marks: PreviewMarks) -> Option<(Document, DRect)> {
    use vectorcraft_doc::LayerColor;

    let mut doc = Document::new(marks.clip.width(), marks.clip.height());
    let layer = doc.alloc_id();
    let mut layer = vectorcraft_doc::Node::layer(layer, "Marks", LayerColor::Preset(0));
    let ink = marks
        .art
        .children()?
        .iter()
        .filter_map(|node| match &node.kind {
            NodeKind::Text(text) => vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text).ink_bounds_in(text.xf),
            _ => node.visual_bounds(),
        })
        .reduce(|a, b| a.union(b))?;
    let mut bounds = None;
    for transform in marks.copies {
        let rect = transform.transform_rect_bbox(ink).intersect(marks.clip);
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            continue;
        }
        let mut art = doc.reid(&marks.art);
        art.transform(transform, false);
        layer.children_mut()?.push(Arc::new(art));
        bounds = Some(bounds.map_or(rect, |previous: DRect| previous.union(rect)));
    }
    doc.layers = vec![Arc::new(layer)];
    Some((doc, bounds?))
}

fn rgba(image: ColorImage) -> Option<RgbaImage> {
    let [width, height] = image.size;
    let bytes = image.pixels.into_iter().flat_map(|color| color.to_srgba_unmultiplied()).collect();
    RgbaImage::from_raw(width as u32, height as u32, bytes)
}
