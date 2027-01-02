//! Compose the writer's printer marks over the picture on the Print dialog's draggable preview sheet.

use std::sync::Arc;

use craft::behavior::{EditEvent, EditEvents};
use egui::epaint::Mesh;
use egui::{Color32, ColorImage, Context, Pos2, Rect, Shape, TextureHandle, TextureOptions, Vec2, ViewportId};
use serde_json::Value;
use vectorcraft_doc::{Document, NodeKind};
use vectorcraft_pdf::{PreviewMarkJob, PreviewMarks, PrintImage};

use super::{ART_PX, ArtKey, CopyGrid, DRect, Open, VectorcraftApp, egui_rect};
use crate::print::{PPD_RETRY, PpdInstant, PpdStamp, ppd_retry_due};

pub(super) struct MarkedTexture {
    art: (Rect, TextureHandle),
    covered_paper: Arc<[Rect]>,
    paper: DRect,
    tile_clip: Option<DRect>,
    marks_doc: Option<Document>,
    ink: DRect,
    raster: Option<(DRect, TextureHandle)>,
    negative: bool,
}

impl MarkedTexture {
    pub(super) fn sheet_image(&self) -> (Rect, TextureHandle) {
        (self.art.0, self.art.1.clone())
    }

    fn raster_for(&mut self, ctx: &Context, offset: Vec2) -> Result<Option<(DRect, TextureHandle)>, ()> {
        let Some(marks_doc) = &self.marks_doc else { return Ok(None) };
        let paper = self.paper - craft_geom::Vec2::new(f64::from(offset.x), f64::from(offset.y));
        let visible = self.ink.intersect(paper);
        if visible.width() <= 0.0 || visible.height() <= 0.0 {
            return Ok(None);
        }
        if let Some((region, _)) = &self.raster
            && region.intersect(visible) == visible
        {
            return Ok(self.raster.clone());
        }

        // Keep a quarter sheet of overscan on each side so small drag updates reuse the raster.
        let x = paper.width() / 4.0;
        let y = paper.height() / 4.0;
        let region = self.ink.intersect(DRect::new(paper.x0 - x, paper.y0 - y, paper.x1 + x, paper.y1 + y));
        let paper_scale = ART_PX / self.paper.width().max(self.paper.height()).max(1.0);
        let max_side = ctx.input(|input| input.max_texture_side) as f64;
        let scale = paper_scale.min(max_side / region.width().max(region.height()));
        let mut marks = crate::graphics::transparent_region(marks_doc, region, scale);
        if marks.pixels.is_empty() {
            return Err(());
        }
        if self.negative {
            invert_colors(&mut marks);
        }
        let texture = ctx.load_texture("print-preview-marks", marks, TextureOptions::LINEAR);
        self.raster = Some((region, texture));
        Ok(self.raster.clone())
    }
}

struct Frame {
    art: TextureHandle,
    paper: Vec2,
    tile_clip: Option<Rect>,
    art_box: Rect,
    covered_paper: Arc<[Rect]>,
    offset: Vec2,
    marks: Option<(Rect, TextureHandle)>,
    negative: bool,
}

impl Frame {
    fn mesh(&self, paper: Rect, tint: Color32) -> Option<Shape> {
        let place = |p: Pos2| paper.min + (p.to_vec2() / self.paper) * paper.size();
        let (rect, texture) = self.marks.as_ref()?;
        let marks = Rect::from_min_max(place(rect.min), place(rect.max));
        let clip = self.tile_clip.map_or(paper, |clip| Rect::from_min_max(place(clip.min), place(clip.max)));
        let visible = paper.intersect(marks).intersect(clip);
        if !visible.is_positive() {
            return None;
        }
        let uv = |p: Pos2| ((p - marks.min) / marks.size()).to_pos2();
        let mut mesh = Mesh::with_texture(texture.id());
        mesh.add_rect_with_uv(visible, Rect::from_min_max(uv(visible.min), uv(visible.max)), tint);
        Some(Shape::mesh(mesh))
    }

    fn paper_without_art(&self, shapes: &[egui::epaint::ClippedShape], ppp: f32) -> Option<(usize, Rect, Color32)> {
        let paper = Rect::from_min_size(Pos2::ZERO, self.paper);
        if self.art_box.intersect(paper).is_positive() {
            return None;
        }
        let mut candidates = shapes.iter().enumerate().filter_map(|(index, clipped)| {
            let Shape::Rect(fill) = &clipped.shape else { return None };
            let rect = fill.rect;
            let scale = rect.size() / self.paper;
            // The opening fade multiplies every channel of the white paper by its opacity.
            let [r, g, b, a] = fill.fill.to_array();
            if a == 0 || [r, g, b] != [a; 3] || !fill.stroke.is_empty() || (scale.x - scale.y).abs() > scale.x * 0.001 {
                return None;
            }
            // The pinned preview always draws the paper outline, even when it omits the art quad.
            // Match its top and right rules, which snap only across the line, after the fill.
            let tolerance = 1.0 / ppp;
            let outlined = shapes[index + 1..]
                .windows(2)
                .take_while(|pair| matches!(pair[0].shape, Shape::LineSegment { .. }) && pair[0].clip_rect == clipped.clip_rect)
                .any(|pair| match (&pair[0].shape, &pair[1].shape) {
                    (Shape::LineSegment { points: [nw, ne], .. }, Shape::LineSegment { points: [top, bottom], .. }) => {
                        nw.x == rect.left()
                            && ne.x == rect.right()
                            && (nw.y - rect.top()).abs() <= tolerance
                            && top.y == rect.top()
                            && bottom.y == rect.bottom()
                            && (top.x - rect.right()).abs() <= tolerance
                    }
                    _ => false,
                });
            outlined.then_some((index, rect, fill.fill))
        });
        let found = candidates.next()?;
        candidates.next().is_none().then_some(found)
    }
}

fn paper_around(paper: Rect, covered: impl IntoIterator<Item = Rect>) -> Vec<Rect> {
    let mut strips = vec![paper];
    for art in covered {
        let mut i = 0;
        while i < strips.len() {
            let covered = strips[i].intersect(art);
            if !covered.is_positive() {
                i += 1;
                continue;
            }
            let rect = strips.swap_remove(i);
            strips.extend(
                [
                    Rect::from_min_max(rect.min, egui::pos2(rect.max.x, covered.min.y)),
                    Rect::from_min_max(egui::pos2(rect.min.x, covered.max.y), rect.max),
                    Rect::from_min_max(egui::pos2(rect.min.x, covered.min.y), egui::pos2(covered.min.x, covered.max.y)),
                    Rect::from_min_max(egui::pos2(covered.max.x, covered.min.y), egui::pos2(rect.max.x, covered.max.y)),
                ]
                .into_iter()
                .filter(|rect| rect.is_positive()),
            );
        }
    }
    strips
}

/// Insert the marks beside the shared preview's paper and art, before its outlines.
/// The art texture identifies the paper fill immediately before it in the pinned widget.
#[derive(Default)]
struct SheetPaint {
    pending: Option<(ViewportId, Frame)>,
    ending: Vec<ViewportId>,
}

impl egui::Plugin for SheetPaint {
    fn debug_name(&self) -> &'static str {
        "VectorCraft print preview"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        // The output hook runs after egui restores the parent viewport. A viewport
        // opened by a later pass-end hook finishes before the enclosing output.
        self.ending.push(ui.ctx().viewport_id());
    }

    fn output_hook(&mut self, _: &Context, output: &mut egui::FullOutput) {
        let Some(viewport) = self.ending.pop() else { return };
        if self.pending.as_ref().map(|(owner, _)| *owner) != Some(viewport) {
            return;
        }
        let Some((_, frame)) = self.pending.take() else { return };
        let art = output.shapes.iter().enumerate().find_map(|(index, clipped)| {
            let Shape::Mesh(mesh) = &clipped.shape else { return None };
            (mesh.texture_id == frame.art.id()).then_some((index, mesh))
        });
        let target = match art {
            Some((index, mesh)) => {
                let Some(paper_index) = index.checked_sub(1) else { return };
                let Shape::Rect(paper) = &output.shapes[paper_index].shape else { return };
                let Some(vertex) = mesh.vertices.first() else { return };
                Some((index, paper_index, paper.rect, vertex.color, Some(mesh.calc_bounds())))
            }
            None => frame.paper_without_art(&output.shapes, output.pixels_per_point).map(|(index, paper, tint)| (index, index, paper, tint, None)),
        };
        if let Some((index, paper_index, paper, tint, art_bounds)) = target {
            if frame.negative
                && let Shape::Rect(paper) = &mut output.shapes[paper_index].shape
            {
                paper.fill = Color32::from_black_alpha(paper.fill.a());
                // During the opening fade, paint the paper only where the raster is transparent.
                if paper.fill.a() < 255
                    && let Some(art) = art_bounds.map(|bounds| bounds.intersect(paper.rect)).filter(|r| r.is_positive())
                {
                    let covered = if frame.covered_paper.is_empty() {
                        vec![art]
                    } else {
                        let scale = paper.rect.size() / frame.paper;
                        frame
                            .covered_paper
                            .iter()
                            .map(|rect| {
                                let rect = rect.translate(frame.offset);
                                Rect::from_min_size(paper.rect.min + rect.min.to_vec2() * scale, rect.size() * scale)
                            })
                            .collect()
                    };
                    output.shapes[paper_index].shape =
                        Shape::Vec(paper_around(paper.rect, covered).into_iter().map(|rect| Shape::rect_filled(rect, 0, paper.fill)).collect());
                }
            }
            if let Some(marks) = frame.mesh(paper, tint) {
                let painted = &mut output.shapes[index].shape;
                *painted = Shape::Vec(vec![std::mem::replace(painted, Shape::Noop), marks]);
            }
        }
    }
}

pub(super) fn prepare_frame(ctx: &Context, open: &mut Open, moves: &EditEvents<Pos2>) {
    // The widget paints before the dialog pump applies a commit, so paint this frame at its final proposal.
    let position = match moves.last() {
        Some(EditEvent::Update { value, .. }) => {
            let position = Some(*value);
            open.drag_position = position;
            position
        }
        Some(EditEvent::Commit { after, .. } | EditEvent::Set { after, .. }) => {
            open.drag_position = None;
            Some(*after)
        }
        Some(EditEvent::Begin { .. } | EditEvent::Cancel { .. }) => {
            open.drag_position = None;
            None
        }
        _ => open.drag_position,
    };
    let Some(cached) = open.marked.as_mut() else { return };
    let Ok(Some(picture)) = &mut cached.result else { return };
    let offset = position.map_or(Vec2::ZERO, |position| position - picture.art.0.min);
    let raster = match picture.raster_for(ctx, offset) {
        Ok(raster) => raster,
        Err(()) => {
            cached.result = Err(PpdInstant::now());
            ctx.request_repaint();
            return;
        }
    };
    if raster.is_none() && !picture.negative {
        return;
    }
    let frame = Frame {
        art: picture.art.1.clone(),
        paper: egui_rect(&picture.paper).size(),
        tile_clip: picture.tile_clip.as_ref().map(egui_rect),
        art_box: picture.art.0.translate(offset),
        covered_paper: picture.covered_paper.clone(),
        offset,
        marks: raster.map(|(region, texture)| (egui_rect(&region).translate(offset), texture)),
        negative: picture.negative,
    };
    if let Some(painter) = ctx.plugin_opt::<SheetPaint>() {
        painter.lock().pending = Some((ctx.viewport_id(), frame));
    }
}

pub(super) struct Picture {
    /// The document, its revision, the stroke trimming key and the fonts ([`vectorcraft_text::layout_inputs`]) for
    /// the prepared print job. The page information is type on a document without type too.
    document: (u64, u64, u64, u64),
    layout: Value,
    ppd: Option<PpdStamp>,
    sheet: usize,
    art_key: Option<ArtKey>,
    job: Option<Arc<PreviewMarkJob>>,
    result: Result<Option<MarkedTexture>, PpdInstant>,
}

/// Whether the current sheet's plain artwork is a fallback for a failed mark render.
pub(super) fn failed(open: &Open) -> bool {
    open.marked.as_ref().is_some_and(|cached| cached.result.is_err())
}

pub(super) fn picture<'a>(
    app: &VectorcraftApp,
    open: &'a mut Open,
    layout: &Value,
    sheet: (usize, Vec2),
    (rect, grid, art_key): (Rect, Option<&CopyGrid>, Option<&ArtKey>),
    clock: impl Fn() -> PpdInstant,
    art: impl FnOnce(&Document) -> ColorImage,
) -> Option<&'a MarkedTexture> {
    let st = app.session.active()?;
    let document = (st.uid, st.revision, super::trim_key(), vectorcraft_text::layout_inputs());
    let now = clock();
    let same_job = open.marked.as_ref().is_some_and(|cached| cached.document == document && cached.layout == *layout && cached.ppd == open.ppd_stamp);
    let reusable = same_job
        && open.marked.as_ref().is_some_and(|cached| {
            cached.sheet == sheet.0 && cached.art_key.as_ref() == art_key && !ppd_retry_due(cached.result.as_ref().err().copied(), now)
        });
    if !reusable {
        let mut previous = open.marked.take();
        let art_texture = previous.as_ref().and_then(|cached| {
            let same_image = cached.layout["settings"]["output"]["image"] == layout["settings"]["output"]["image"];
            if art_key.is_some() && cached.art_key.as_ref() == art_key && same_image && cached.ppd == open.ppd_stamp {
                cached.result.as_ref().ok()?.as_ref().map(|picture| picture.art.1.clone())
            } else {
                None
            }
        });
        let mut job = if same_job { previous.as_mut().and_then(|cached| cached.job.take()) } else { None };
        let result = {
            let doc = super::printed_art(open, st);
            let _reads = doc.use_prepared_placed_reads();
            compose(app, &doc, layout, sheet, (rect, grid), (&mut job, art_texture), art).map_err(|()| clock())
        };
        if result.is_err()
            && let Some(ctx) = &app.ui_ctx
        {
            ctx.request_repaint_after(PPD_RETRY);
        }
        open.marked =
            Some(Picture { document, layout: layout.clone(), ppd: open.ppd_stamp.clone(), sheet: sheet.0, art_key: art_key.cloned(), job, result });
    }
    let cached = open.marked.as_ref()?;
    if reusable && let (Err(failed_at), Some(ctx)) = (&cached.result, &app.ui_ctx) {
        ctx.request_repaint_after(PPD_RETRY.saturating_sub(now.saturating_duration_since(*failed_at)));
    }
    cached.result.as_ref().ok()?.as_ref()
}

fn compose(
    app: &VectorcraftApp,
    doc: &Document,
    layout: &Value,
    sheet: (usize, Vec2),
    (image_box, grid): (Rect, Option<&CopyGrid>),
    (job, retained_art): (&mut Option<Arc<PreviewMarkJob>>, Option<TextureHandle>),
    art: impl FnOnce(&Document) -> ColorImage,
) -> Result<Option<MarkedTexture>, ()> {
    let resolved = vectorcraft_engine::cmd::print::preview_paper_settings(layout).map_err(|_| ())?;
    let negative = resolved.output.image == PrintImage::Negative;
    if job.is_none() && vectorcraft_pdf::printer_marks(&resolved.marks).any() {
        // Print preview includes artboard backgrounds when it measures or omits a sheet.
        let filled = doc.with_artboard_fills(0..doc.artboards.len());
        *job = PreviewMarkJob::new(filled.as_ref().unwrap_or(doc), &resolved).map_err(|_| ())?.map(Arc::new);
    }
    let marks = job.as_ref().and_then(|job| job.sheet(sheet.0));
    let paper = marks.as_ref().map_or_else(|| DRect::new(0.0, 0.0, f64::from(sheet.1.x), f64::from(sheet.1.y)), |marks| marks.paper);
    let tile_clip = marks.as_ref().and_then(|marks| marks.tile_clip);
    let marks = marks.and_then(placed_marks);
    if marks.is_none() && !negative {
        return Ok(None);
    }
    let (marks_doc, ink) = marks.map_or((None, DRect::new(0.0, 0.0, 0.0, 0.0)), |(doc, ink)| (Some(doc), ink));
    let ctx = app.ui_ctx.as_ref().ok_or(())?;
    let texture = match retained_art {
        Some(texture) => texture,
        None => {
            let mut art = art(doc);
            if art.pixels.is_empty() {
                return Err(());
            }
            if negative {
                invert_colors(&mut art);
            }
            if let Some(grid) = grid {
                art = grid.paint(&art);
            }
            ctx.load_texture("print-preview-marked-art", art, TextureOptions::LINEAR)
        }
    };
    let covered_paper = grid.filter(|_| negative).map_or_else(Arc::default, |grid| Arc::from(grid.covered_paper(image_box)));
    let mut picture = MarkedTexture { art: (image_box, texture), covered_paper, paper, tile_clip, marks_doc, ink, raster: None, negative };
    picture.raster_for(ctx, Vec2::ZERO)?;
    // egui takes its pass-end hooks before drawing. Install before the next pass,
    // when the dialog first paints this picture.
    if ctx.plugin_opt::<SheetPaint>().is_none() {
        ctx.add_plugin(SheetPaint::default());
    }
    Ok(Some(picture))
}

/// Inverting unassociated colors and the paper preserves the composite's alpha coverage.
fn invert_colors(image: &mut ColorImage) {
    for color in &mut image.pixels {
        let [r, g, b, a] = color.to_srgba_unmultiplied();
        *color = Color32::from_rgba_unmultiplied(255 - r, 255 - g, 255 - b, a);
    }
}

fn placed_marks(marks: PreviewMarks) -> Option<(Document, DRect)> {
    use vectorcraft_doc::LayerColor;

    let mut doc = Document::new(marks.paper.width(), marks.paper.height());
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
        let rect = transform.transform_rect_bbox(ink);
        // The sheet painter clips non-tiled ink after applying the current drag.
        let rect = marks.tile_clip.map_or(rect, |clip| rect.intersect(clip));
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

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_pdf::PrintSettings;

    use super::super::{HostedPrint, load_preview, marks_warning, print_sheet, rect_of};
    use super::*;

    fn app() -> (VectorcraftApp, Open) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let open = app.print_dialog.open.take().unwrap();
        (app, open)
    }

    fn art(_: &Document) -> ColorImage {
        ColorImage::new([1, 1], vec![egui::Color32::TRANSPARENT])
    }

    #[test]
    fn placement_changes_reuse_pixels_and_sheet_changes_reuse_the_marks_job() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, mut open) = app();
        app.session.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 100, "height": 100})).unwrap();
        let mut settings = json!({"media": "custom", "width": 200, "height": 200, "autoRotate": false, "marks": {"trim": true}});
        let preview = app.session.execute("print.preview", &json!({"settings": settings})).unwrap();
        print_sheet(&mut app, &mut open, &preview, 0, &settings).unwrap();
        let original = open.marked.as_ref().unwrap();
        let original_job = original.job.as_ref().unwrap().clone();
        let original_art = original.result.as_ref().unwrap().as_ref().unwrap().sheet_image();

        settings["placement"] = json!({"x": 12});
        let moved = app.session.execute("print.preview", &json!({"settings": settings})).unwrap();
        print_sheet(&mut app, &mut open, &moved, 0, &settings).unwrap();
        let moved = open.marked.as_ref().unwrap();
        let moved_job = moved.job.as_ref().unwrap().clone();
        let moved_art = moved.result.as_ref().unwrap().as_ref().unwrap().sheet_image();
        assert!(!Arc::ptr_eq(&original_job, &moved_job));
        assert_ne!(original_art.0.min, moved_art.0.min);
        assert_eq!(original_art.1.id(), moved_art.1.id(), "placement leaves the artwork pixels unchanged");

        let preview = app.session.execute("print.preview", &json!({"settings": settings})).unwrap();
        assert_eq!(preview["sheets"].as_array().unwrap().len(), 2);
        print_sheet(&mut app, &mut open, &preview, 1, &settings).unwrap();
        let next = open.marked.as_ref().unwrap();
        assert!(Arc::ptr_eq(next.job.as_ref().unwrap(), &moved_job), "sheet navigation reuses the resolved mark layout");
        assert_ne!(next.result.as_ref().unwrap().as_ref().unwrap().art.1.id(), moved_art.1.id(), "another artboard uses its own pixels");
    }

    #[test]
    fn print_preview_paints_trim_marks_outside_the_art() {
        let (mut app, mut open) = app();
        for enabled in [true, false] {
            let settings = json!({"media": "custom", "width": 200, "height": 200, "autoRotate": false, "marks": {"trim": enabled}});
            let preview = app.session.execute("print.preview", &json!({"settings": settings})).unwrap();
            let trim = egui_rect(&rect_of(&preview["sheets"][0]["trim"]).unwrap());
            let sheet = print_sheet(&mut app, &mut open, &preview, 0, &settings).expect("a sheet preview");
            let (image, texture) = match open.marked.as_ref().unwrap().result.as_ref().unwrap() {
                Some(marked) => {
                    let (region, texture) = marked.raster.as_ref().unwrap();
                    (egui_rect(region), texture.clone())
                }
                None => {
                    let craft::print::ui::SheetContent::Image { image, picture, .. } = sheet.content else { panic!("expected artwork") };
                    assert_eq!(image, trim);
                    (image, open.art.as_ref().filter(|(_, tex)| tex.id() == picture.id).unwrap().1.clone())
                }
            };
            let mut delta = app.ui_ctx.as_ref().unwrap().tex_manager().write().take_delta();
            let texture = delta
                .set
                .iter()
                .find(|(id, _)| **id == texture.id())
                .and_then(|(_, deltas)| deltas.last())
                .expect("the preview uploads the changed picture");
            let egui::ImageData::Color(colors) = texture.image.clone();
            delta.clear();
            let [width, height] = colors.size;
            let dark_outside_trim = colors.pixels.iter().enumerate().any(|(pixel, color)| {
                let x = (pixel % width) as f32 / width as f32;
                let y = (pixel / width) as f32 / height as f32;
                let point = image.min + egui::vec2(x * image.width(), y * image.height());
                !trim.expand(1.0).contains(point) && color.a() > 128 && color.r().max(color.g()).max(color.b()) < 180
            });
            assert_eq!(dark_outside_trim, enabled, "trim marks are visible outside the finished art when selected");
        }
    }

    #[test]
    fn print_preview_paints_and_drags_art_with_every_marked_copy() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, open) = app();
        app.print_dialog.open = Some(open);
        let shape = app.run("shape.rectangle", json!({"x": 35, "y": 35, "width": 30, "height": 30})).unwrap();
        app.run("paint.setFill", json!({"color": "#e00000", "ids": [shape["id"]]})).unwrap();
        let settings = json!({
            "media": "custom", "width": 420, "height": 420, "autoRotate": false,
            "copiesPerSheet": true, "gutter": 10, "marks": {"trim": true}
        });
        let preview = app.session.execute("print.preview", &json!({"settings": settings})).unwrap();
        let copies: Vec<Rect> = preview["sheets"][0]["copies"].as_array().unwrap().iter().map(|r| egui_rect(&rect_of(r).unwrap())).collect();
        assert!(copies.len() > 1);
        app.dialogs().unwrap().with(|host| {
            let print = host.get_mut::<HostedPrint>().unwrap();
            for (field, value) in [
                ("media", "custom".into()),
                ("width", 420.0.into()),
                ("height", 420.0.into()),
                ("gutter", 10.0.into()),
                ("autoRotate", false.into()),
                ("copiesPerSheet", true.into()),
                ("marks.trim", true.into()),
            ] {
                print.set_field(field, value);
            }
        });
        let ctx = app.ui_ctx.clone().unwrap();
        let draw = |app: &mut VectorcraftApp, ui: &mut egui::Ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        };
        let mut first = crate::testing::part_frame_uploads(&mut app, &ctx, Default::default(), draw);
        let mut shown = crate::testing::part_frame_uploads(&mut app, &ctx, Default::default(), draw);
        let picture = current_picture(&app);
        let (image, art_id) = (picture.art.0, picture.art.1.id());
        let marks_id = picture.raster.as_ref().unwrap().1.id();
        let delta = shown
            .textures_delta
            .set
            .get(&art_id)
            .or_else(|| first.textures_delta.set.get(&art_id))
            .and_then(|deltas| deltas.last())
            .expect("the preview uploads its artwork");
        let egui::ImageData::Color(colors) = &delta.image;
        for copy in &copies {
            let uv = (copy.center() - image.min) / image.size();
            assert!((0.0..1.0).contains(&uv.x) && (0.0..1.0).contains(&uv.y), "each marked copy lies in the artwork texture");
            let [width, height] = colors.size;
            let pixel = colors.pixels[(uv.y * height as f32) as usize * width + (uv.x * width as f32) as usize];
            assert!(pixel.r() > 160 && pixel.g() < 50 && pixel.b() < 50, "each marked copy shows the red artwork");
        }
        let (shape_index, art_mesh) = shown
            .shapes
            .iter()
            .enumerate()
            .find_map(|(index, clipped)| {
                let Shape::Vec(layers) = &clipped.shape else { return None };
                let [Shape::Mesh(art), Shape::Mesh(marks)] = layers.as_slice() else { return None };
                (art.texture_id == art_id && marks.texture_id == marks_id).then_some((index, art))
            })
            .expect("the dialog paints the artwork and trim marks together");
        let Shape::Rect(paper) = &shown.shapes[shape_index - 1].shape else { panic!("the paper precedes its artwork") };
        let art_before = art_mesh.calc_bounds();
        let marks_before = painted_marks(&shown, marks_id).unwrap().calc_bounds();
        let start = paper.rect.min + (copies.last().unwrap().center().to_vec2() / egui::vec2(420.0, 420.0)) * paper.rect.size();
        first.textures_delta.clear();
        shown.textures_delta.clear();

        let frame = |app: &mut VectorcraftApp, events| crate::testing::app_frame(app, &ctx, egui::RawInput { events, ..Default::default() });
        frame(&mut app, vec![egui::Event::PointerMoved(start)]);
        frame(&mut app, vec![pointer_button(start, true)]);
        let moved = start + egui::vec2(8.0, -5.0);
        let dragging = frame(&mut app, vec![egui::Event::PointerMoved(moved)]);
        let art_after = dragging
            .shapes
            .iter()
            .find_map(|clipped| {
                let Shape::Vec(layers) = &clipped.shape else { return None };
                let Some(Shape::Mesh(art)) = layers.first() else { return None };
                (art.texture_id == art_id).then(|| art.calc_bounds())
            })
            .expect("dragging a later copy keeps the grid texture");
        let marks_after = painted_marks(&dragging, marks_id).unwrap().calc_bounds();
        let art_move = art_after.min - art_before.min;
        assert!(art_move.length() > 1.0, "drag on a later copy moves the artwork");
        assert!((art_move - (marks_after.min - marks_before.min)).length() < 0.5, "marks move with the pictured copies");
    }

    #[test]
    fn marked_preview_inverts_paper_art_and_marks_for_negative_output() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, open) = app();
        app.print_dialog.open = Some(open);
        let rectangle = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000", "ids": [rectangle["id"]]})).unwrap();
        app.dialogs().unwrap().with(|host| {
            let print = host.get_mut::<HostedPrint>().unwrap();
            print.set_field("media", "custom".into());
            print.set_field("width", 200.0.into());
            print.set_field("height", 200.0.into());
            print.set_field("output.image", "negative".into());
            print.set_field("marks.trim", true.into());
        });
        let ctx = app.ui_ctx.clone().unwrap();
        let draw = |app: &mut VectorcraftApp, ui: &mut egui::Ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        };
        let mut first = crate::testing::part_frame_uploads(&mut app, &ctx, Default::default(), draw);
        let mut shown = crate::testing::part_frame_uploads(&mut app, &ctx, Default::default(), draw);
        let picture = current_picture(&app);
        let art = picture.art.1.id();
        let marks = picture.raster.as_ref().unwrap().1.id();
        let mark_layer = shown.shapes.iter().position(|clipped| {
            matches!(&clipped.shape, Shape::Vec(layers) if matches!(layers.last(), Some(Shape::Mesh(mesh)) if mesh.texture_id == marks))
        }).expect("the dialog paints the marks");
        assert!(negative_paper(&shown, mark_layer), "negative paper is black");
        let pixels = |id| {
            let delta = shown.textures_delta.set.get(&id).or_else(|| first.textures_delta.set.get(&id)).and_then(|deltas| deltas.last()).unwrap();
            let egui::ImageData::Color(colors) = &delta.image;
            &colors.pixels
        };
        assert!(pixels(art).contains(&Color32::BLACK), "white artwork background is inverted");
        assert!(pixels(art).iter().any(|color| color.r() < 20 && color.g() > 235 && color.b() > 235), "red artwork becomes cyan");
        assert!(
            pixels(marks).iter().any(|color| {
                let [red, green, blue, coverage] = color.to_srgba_unmultiplied();
                coverage > 64 && red.min(green).min(blue) > 180
            }),
            "dark trim ink becomes light even at partially covered pixels"
        );
        first.textures_delta.clear();
        shown.textures_delta.clear();
    }

    #[test]
    fn marked_preview_inverts_negative_output_without_marks() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, open) = app();
        app.print_dialog.open = Some(open);
        app.dialogs().unwrap().with(|host| {
            host.get_mut::<HostedPrint>().unwrap().set_field("output.image", "negative".into());
        });
        let ctx = app.ui_ctx.clone().unwrap();
        crate::testing::app_frame(&mut app, &ctx, Default::default());
        let output = crate::testing::app_frame(&mut app, &ctx, Default::default());
        let picture = current_picture(&app);
        assert!(picture.raster.is_none());
        let index = output
            .shapes
            .iter()
            .position(|clipped| matches!(&clipped.shape, Shape::Mesh(mesh) if mesh.texture_id == picture.art.1.id()))
            .expect("the dialog paints negative artwork even with no printer marks");
        assert!(negative_paper(&output, index));
    }

    fn negative_paper(output: &egui::FullOutput, art: usize) -> bool {
        fn dark(shape: &Shape) -> bool {
            matches!(shape, Shape::Rect(paper) if paper.fill.a() > 0 && [paper.fill.r(), paper.fill.g(), paper.fill.b()] == [0; 3])
        }
        let Some(paper) = art.checked_sub(1).and_then(|index| output.shapes.get(index)) else { return false };
        match &paper.shape {
            Shape::Vec(strips) => !strips.is_empty() && strips.iter().all(dark),
            fill => dark(fill),
        }
    }

    #[test]
    fn marked_preview_long_page_info_preserves_artwork_resolution() {
        let (mut app, open) = app();
        app.print_dialog.open = Some(open);
        app.session.execute("file.info", &json!({"title": "Long print title ".repeat(256)})).unwrap();
        app.dialogs().unwrap().with(|host| {
            let print = host.get_mut::<HostedPrint>().unwrap();
            print.set_field("marks.pageInfo", true.into());
        });
        let ctx = app.ui_ctx.clone().unwrap();
        crate::testing::app_frame(&mut app, &ctx, Default::default());
        let output = crate::testing::app_frame(&mut app, &ctx, Default::default());
        let picture = current_picture(&app);
        let (region, mark_texture) = picture.raster.as_ref().unwrap();
        assert!(picture.ink.width() > 4.0 * picture.paper.width(), "the title far exceeds the paper");
        let mark_quad = output
            .shapes
            .iter()
            .find_map(|clipped| {
                let Shape::Vec(shapes) = &clipped.shape else { return None };
                let [Shape::Mesh(art), Shape::Mesh(marks)] = shapes.as_slice() else { return None };
                (art.texture_id == picture.art.1.id() && marks.texture_id == mark_texture.id()).then_some(marks)
            })
            .expect("the dialog paints the artwork and the marks as independent textures");
        assert!(!mark_quad.vertices.is_empty(), "the marks quad has vertices to check for clipping");
        assert!(mark_quad.vertices.iter().all(|vertex| vertex.uv.x < 1.0), "the paper clips the far end of the title");
        let pixels_on_paper = mark_texture.size()[0] as f64 * picture.paper.width() / region.width();
        assert!(pixels_on_paper > ART_PX / 2.0, "on-paper marks have paper-relative detail, got {pixels_on_paper} pixels");
        let marked_size = picture.art.1.size();
        app.dialogs().unwrap().with(|host| {
            host.get_mut::<HostedPrint>().unwrap().set_field("marks.pageInfo", false.into());
        });
        crate::testing::app_frame(&mut app, &ctx, Default::default());
        let plain = &app.print_dialog.open.as_ref().unwrap().art.as_ref().unwrap().1;
        assert_eq!(marked_size, plain.size(), "a long title leaves the artwork resolution intact");
    }

    #[test]
    fn marked_preview_overscan_fits_the_host_texture_limit() {
        let (mut app, mut open) = app();
        app.session.execute("file.info", &json!({"title": "Long print title ".repeat(256)})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let max_side = 1024;
        let input = egui::RawInput { max_texture_side: Some(max_side), ..Default::default() };
        ctx.run_ui(input, |_| {
            let settings = json!({
                "media": "custom", "width": 200, "height": 200,
                "placement": {"origin": "left"}, "marks": {"pageInfo": true}
            });
            let preview = app.session.execute("print.preview", &json!({"settings": settings})).unwrap();
            print_sheet(&mut app, &mut open, &preview, 0, &settings).expect("the marked sheet stays available");
            let picture = open.marked.as_ref().unwrap().result.as_ref().unwrap().as_ref().unwrap();
            let (region, marks) = picture.raster.as_ref().expect("the long title still has a marks raster");
            assert!(region.width() > picture.paper.width(), "the fixture keeps overscan beyond the paper");
            let [width, height] = marks.size();
            assert!(width <= max_side && height <= max_side, "the marks texture fits the host limit");
        })
        .textures_delta
        .clear();
    }

    #[test]
    fn marked_preview_fades_with_paper_when_saved_artwork_is_off_sheet() {
        struct Fade;

        impl egui::Plugin for Fade {
            fn debug_name(&self) -> &'static str {
                "Print preview test opacity"
            }

            fn output_hook(&mut self, _: &Context, output: &mut egui::FullOutput) {
                for clipped in &mut output.shapes {
                    egui::epaint::shape_transform::adjust_colors(&mut clipped.shape, |color| *color = color.gamma_multiply(0.5));
                }
            }
        }

        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, open) = app();
        app.print_dialog.open = Some(open);
        app.dialogs().unwrap().with(|host| {
            let print = host.get_mut::<HostedPrint>().unwrap();
            print.set_field("media", "custom".into());
            print.set_field("width", 200.0.into());
            print.set_field("height", 200.0.into());
            print.set_field("placement.origin", "left".into());
            // Leave the mark band crossing the edge while the artwork is beyond it.
            print.set_field("margin", 0.0.into());
            print.set_field("placement.x", 195.0.into());
            print.set_field("marks.trim", true.into());
        });
        let ctx = app.ui_ctx.clone().unwrap();
        // Apply the painter's fade before the marks hook sees the dialog shapes.
        ctx.add_plugin(Fade);
        crate::testing::app_frame(&mut app, &ctx, Default::default());
        let output = crate::testing::app_frame(&mut app, &ctx, Default::default());
        let picture = current_picture(&app);
        assert!(!picture.art.0.intersect(egui_rect(&picture.paper)).is_positive(), "the saved artwork is entirely beyond the paper");
        let marks_id = picture.raster.as_ref().unwrap().1.id();
        let (paper, marks) = output
            .shapes
            .iter()
            .find_map(|clipped| {
                let Shape::Vec(shapes) = &clipped.shape else { return None };
                let [Shape::Rect(paper), Shape::Mesh(marks)] = shapes.as_slice() else { return None };
                (marks.texture_id == marks_id).then_some((paper, marks))
            })
            .expect("the translucent sheet paints trim marks even without an artwork quad");
        assert!(paper.fill.a() > 0 && paper.fill.a() < u8::MAX, "the fixture gives the paper a partial opacity");
        assert!(marks.calc_bounds().is_positive() && paper.rect.contains_rect(marks.calc_bounds()), "the visible marks stay on the paper");
        assert!(!marks.vertices.is_empty(), "the marks quad has vertices to check for opacity");
        assert!(marks.vertices.iter().all(|vertex| vertex.color == paper.fill), "marks use the same fade as the paper");
    }

    fn current_picture(app: &VectorcraftApp) -> &MarkedTexture {
        app.print_dialog.open.as_ref().unwrap().marked.as_ref().unwrap().result.as_ref().unwrap().as_ref().unwrap()
    }

    fn painted_marks(output: &egui::FullOutput, texture: egui::TextureId) -> Option<&Mesh> {
        output.shapes.iter().find_map(|clipped| {
            let Shape::Vec(layers) = &clipped.shape else { return None };
            let Some(Shape::Mesh(marks)) = layers.last() else { return None };
            (marks.texture_id == texture).then_some(marks.as_ref())
        })
    }

    #[test]
    fn marked_preview_survives_native_preferences_output() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, open) = app();
        app.print_dialog.open = Some(open);
        app.dialogs().unwrap().with(|host| {
            host.get_mut::<HostedPrint>().unwrap().set_field("marks.trim", true.into());
        });
        let ctx = app.ui_ctx.clone().unwrap();
        ctx.set_embed_viewports(false);
        egui::Context::set_immediate_viewport_renderer(|ctx, mut viewport| {
            let id = viewport.ids.this;
            let viewports = [(id, egui::ViewportInfo::default()), (ViewportId::ROOT, egui::ViewportInfo::default())].into_iter().collect();
            let input = egui::RawInput { viewport_id: id, viewports, ..Default::default() };
            ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui)).textures_delta.clear();
        });
        crate::testing::app_frame(&mut app, &ctx, Default::default());
        crate::prefs_dialog::open(&mut app, None);
        let output = crate::testing::app_frame(&mut app, &ctx, Default::default());
        let preferences = crate::prefs_dialog::viewport(&app).expect("Preferences drew in a viewport");
        assert_ne!(preferences, ViewportId::ROOT, "Preferences ran as a native child pass");
        let texture = &current_picture(&app).raster.as_ref().unwrap().1;
        let marks = painted_marks(&output, texture.id()).expect("Print keeps its overlay when the child finishes first");
        assert!(marks.calc_bounds().is_positive(), "Print paints visible marks in the root viewport");
    }

    fn pointer_button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE }
    }

    #[test]
    fn marked_preview_drag_starts_on_artwork_and_can_reveal_marks_past_the_artwork_edge() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, open) = app();
        app.print_dialog.open = Some(open);
        let dir = vectorcraft_testkit::TempDir::new("marks-drag-ppd");
        let path = dir.join("paper.ppd");
        let ppd = "*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[400 500]\"\n";
        std::fs::write(&path, ppd).unwrap();
        app.session.execute("file.info", &json!({"title": "Long print title ".repeat(256)})).unwrap();
        app.dialogs().unwrap().with(|host| {
            let print = host.get_mut::<HostedPrint>().unwrap();
            print.set_field("ppd.path", path.to_string_lossy().into_owned().into());
            print.set_field("marks.pageInfo", true.into());
            print.set_field("marks.trim", true.into());
        });
        let ctx = app.ui_ctx.clone().unwrap();
        let frame = |app: &mut VectorcraftApp, events| crate::testing::app_frame(app, &ctx, egui::RawInput { events, ..Default::default() });
        frame(&mut app, vec![]);
        let shown = frame(&mut app, vec![]);
        let picture = current_picture(&app);
        let art_quad = shown.shapes.iter().position(|clipped| {
            matches!(&clipped.shape, Shape::Vec(layers) if matches!(layers.first(), Some(Shape::Mesh(mesh)) if mesh.texture_id == picture.art.1.id()))
        }).expect("artwork and marks are visible");
        let Shape::Rect(paper) = &shown.shapes[art_quad - 1].shape else { panic!("expected preview paper") };
        let scale = paper.rect.width() / picture.paper.width() as f32;
        let art = Rect::from_min_max(paper.rect.min + picture.art.0.min.to_vec2() * scale, paper.rect.min + picture.art.0.max.to_vec2() * scale);
        let paper_right = paper.rect.right();
        let margin = egui::pos2(paper_right + 2.0, art.center().y);
        let placement = |app: &VectorcraftApp| {
            app.dialogs().unwrap().with(|host| super::super::settings(host.get_mut::<HostedPrint>().unwrap().fields_mut())["placement"].clone())
        };
        let before = placement(&app);
        let moved = margin + egui::vec2(-25.0, 0.0);
        frame(&mut app, vec![egui::Event::PointerMoved(margin)]);
        frame(&mut app, vec![pointer_button(margin, true)]);
        frame(&mut app, vec![egui::Event::PointerMoved(moved)]);
        frame(&mut app, vec![pointer_button(moved, false)]);
        assert_eq!(placement(&app), before, "pressing beside the paper does not start an artwork drag");

        let start = art.center();
        // Put the art just beyond the right edge, with its left trim marks still on the paper.
        let moved = start + egui::vec2(paper_right - art.left() + scale, 0.0);
        frame(&mut app, vec![egui::Event::PointerMoved(start)]);
        frame(&mut app, vec![pointer_button(start, true)]);
        let dragged = frame(&mut app, vec![egui::Event::PointerMoved(moved)]);
        let picture = current_picture(&app);
        let mark_texture = picture.raster.as_ref().unwrap().1.id();
        let art_texture = picture.art.1.id();
        let marks = painted_marks(&dragged, mark_texture).expect("the trim marks remain visible when the artwork leaves the paper");
        let bounds = marks.calc_bounds();
        assert!(bounds.is_positive() && bounds.right() <= paper_right + 0.5, "visible dragged marks stay within the paper edge");
        // Change the watched file without changing its layout or moving the pointer.
        std::fs::write(&path, format!("{ppd}\n")).unwrap();
        frame(&mut app, vec![]);
        let refreshed = frame(&mut app, vec![]);
        let picture = current_picture(&app);
        assert_ne!(picture.art.1.id(), art_texture, "the PPD refresh replaced the artwork texture");
        let marks = painted_marks(&refreshed, picture.raster.as_ref().unwrap().1.id()).expect("the replacement keeps the stationary drag");
        assert_eq!(marks.calc_bounds(), bounds, "marks stay aligned across the refresh");
        frame(&mut app, vec![pointer_button(moved, false)]);
        assert_ne!(placement(&app), before, "dragging from the artwork still commits placement");
    }

    #[test]
    fn marked_preview_cached_failure_rearms_the_remaining_delay() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, mut open) = app();
        let ctx = app.ui_ctx.as_ref().unwrap();
        let delays = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = delays.clone();
        ctx.set_repaint_observer(move |request| observed.lock().unwrap().push(request.delay));
        let pv = app.session.execute("print.preview", &json!({"settings": {"marks": {"trim": true}}})).unwrap();
        let mut bad_layout = pv["layout"].clone();
        bad_layout["settings"] = Value::Null;
        let area = rect_of_art();
        let start = PpdInstant::now();
        assert!(picture(&app, &mut open, &bad_layout, (0, Vec2::ZERO), (area, None, None), || start, art).is_none());
        assert!(delays.lock().unwrap().contains(&PPD_RETRY));
        delays.lock().unwrap().clear();
        assert!(picture(&app, &mut open, &bad_layout, (0, Vec2::ZERO), (area, None, None), || start + PPD_RETRY / 2, art).is_none());
        assert!(delays.lock().unwrap().contains(&(PPD_RETRY / 2)), "an intervening frame keeps the original retry deadline armed");
    }

    #[test]
    fn marked_preview_drag_recovers_after_a_mark_render_failure_and_can_cancel() {
        use craft::behavior::{CancelReason, GestureId, Mixed};

        let (mut app, mut open) = app();
        let ctx = app.ui_ctx.as_ref().unwrap();
        let pv = app.session.execute("print.preview", &json!({"settings": {"marks": {"trim": true}}})).unwrap();
        let area = rect_of_art().translate(egui::vec2(50.0, 50.0));
        let start = PpdInstant::now();
        let mut bad_layout = pv["layout"].clone();
        bad_layout["settings"] = Value::Null;
        assert!(picture(&app, &mut open, &bad_layout, (0, Vec2::ZERO), (area, None, None), || start, art).is_none());
        assert!(failed(&open));

        let gesture = GestureId::new(1);
        let proposed = area.min + egui::vec2(20.0, 10.0);
        let update = [EditEvent::update(gesture, proposed)].into_iter().collect();
        prepare_frame(ctx, &mut open, &update);
        let rebuilt_area = area.translate(egui::vec2(5.0, 0.0));
        assert!(picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (rebuilt_area, None, None), || start, art).is_some());

        let painter = ctx.plugin_opt::<SheetPaint>().unwrap();
        let painted_position = || painter.lock().pending.take().unwrap().1.art_box.min;
        prepare_frame(ctx, &mut open, &EditEvents::new());
        assert_eq!(painted_position(), proposed, "recovered marks use the proposal relative to the rebuilt artwork box");

        let cancel = [EditEvent::cancel(gesture, CancelReason::Escape, Some(Mixed::Same(area.min)))].into_iter().collect();
        prepare_frame(ctx, &mut open, &cancel);
        assert_eq!(painted_position(), rebuilt_area.min);
        prepare_frame(ctx, &mut open, &EditEvents::new());
        assert_eq!(painted_position(), rebuilt_area.min, "cancel clears the proposal for subsequent frames");
    }

    fn rect_of_art() -> Rect {
        Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0))
    }

    #[test]
    fn marked_preview_announces_only_when_fallback_begins() {
        use egui::accesskit::{Live, Role};

        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, mut open) = app();
        let ctx = app.ui_ctx.clone().unwrap();
        let settings = json!({"marks": {"trim": true}});
        app.dialogs().unwrap().with(|host| {
            host.get_mut::<HostedPrint>().unwrap().set_field("marks.trim", true.into());
        });
        let st = app.session.active().unwrap();
        let token = (st.uid, st.revision);
        assert!(load_preview(&mut app, &mut open, &settings, false, token, PpdInstant::now()));
        app.print_dialog.open = Some(open);
        let raw = |time| egui::RawInput { time: Some(time), ..Default::default() };
        crate::testing::app_frame(&mut app, &ctx, raw(0.0));
        let corrupt = |app: &mut VectorcraftApp| {
            let open = app.print_dialog.open.as_mut().unwrap();
            let (_, preview) = open.preview.as_mut().unwrap();
            Arc::make_mut(preview).as_mut().unwrap().0["layout"]["settings"] = Value::Null;
        };
        let announced = |output: egui::FullOutput| {
            output.platform_output.accesskit_update.unwrap().nodes.iter().any(|(_, node)| {
                node.role() == Role::Status && node.live() == Some(Live::Polite) && node.label().is_some_and(|label| label.contains(marks_warning()))
            })
        };
        corrupt(&mut app);
        assert!(announced(crate::testing::app_frame(&mut app, &ctx, raw(1.0))), "the fallback enters the live region");
        assert!(!announced(crate::testing::app_frame(&mut app, &ctx, raw(2.0))), "the notice is not repeated for a continuing failure");
        app.print_dialog.open.as_mut().unwrap().preview = None;
        assert!(!announced(crate::testing::app_frame(&mut app, &ctx, raw(3.0))), "recovery clears the fallback");
        corrupt(&mut app);
        assert!(announced(crate::testing::app_frame(&mut app, &ctx, raw(4.0))), "a later failure is announced again");
    }

    #[test]
    fn marked_preview_keeps_the_ppd_snapshot_after_file_changes() {
        let (mut app, mut open) = app();
        let dir = vectorcraft_testkit::TempDir::new("marks-snapshot");
        let path = dir.join("paper.ppd");
        let ppd = |width| format!("*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[{width} 300]\"\n*ImageableArea A: \"10 20 180 280\"\n");
        std::fs::write(&path, ppd(200)).unwrap();
        let settings = json!({"ppd": {"path": path}, "autoRotate": false, "marks": {"trim": true}});
        let pv = app.session.execute("print.preview", &json!({"settings": settings})).unwrap();
        let trim = egui_rect(&rect_of(&pv["sheets"][0]["trim"]).unwrap());
        let baseline = picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (trim, None, None), PpdInstant::now, art).unwrap().ink;
        assert!(
            egui_rect(&baseline).min.x < trim.min.x && egui_rect(&baseline).max.x > trim.max.x,
            "marks surround the artwork's trim on the resolved paper"
        );
        std::fs::write(&path, ppd(400).replace("180 280", "380 280")).unwrap();
        for remove in [false, true] {
            if remove {
                std::fs::remove_file(&path).unwrap();
            }
            open.marked = None;
            assert_eq!(
                picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (trim, None, None), PpdInstant::now, art).unwrap().ink,
                baseline,
                "marks keep their position on the original preview"
            );
        }
        assert!(
            app.session.execute("print.preview", &json!({"settings": settings})).is_err(),
            "a new preview still reports missing paper descriptions"
        );
    }

    /// Without the art of a preview, a sheet with printer's marks shows the document without the layer of a
    /// symbol that is being edited.
    #[test]
    fn a_marked_sheet_without_a_preview_leaves_out_the_editing_layer() {
        let (mut app, mut open) = app();
        let dot = app.session.execute("shape.ellipse", &json!({"x": 40, "y": 20, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.session.execute("symbol.new", &json!({"name": "Dot", "ids": [dot], "keepArt": true})).unwrap();
        app.session.execute("symbol.edit", &json!({"name": "Dot"})).unwrap();
        let pv = app.session.execute("print.preview", &json!({"settings": {"marks": {"trim": true}}})).unwrap();
        let editing = app.session.active().unwrap().doc.symbol_edit.as_ref().expect("the symbol is still being edited").layer;
        open.preview = None;
        let mut drawn = None;
        let note = |doc: &Document| {
            drawn = Some((doc.layers.len(), doc.node(editing).is_some()));
            art(doc)
        };
        let marked = picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (rect_of_art(), None, None), PpdInstant::now, note);
        assert!(marked.is_some(), "the sheet has marks");
        assert_eq!(drawn, Some((1, false)), "the layer of the page prints, and the editing layer does not");
    }

    #[test]
    fn marked_preview_retries_failures_but_caches_empty_and_successful_results() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let (mut app, mut open) = app();
        let pv = app.session.execute("print.preview", &json!({"settings": {"marks": {"trim": true}}})).unwrap();
        let image = rect_of_art();
        let start = PpdInstant::now();
        let ctx = app.ui_ctx.take();
        assert!(picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (image, None, None), || start, art).is_none());
        assert!(failed(&open));
        app.ui_ctx = ctx;
        assert!(
            picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (image, None, None), || start + PPD_RETRY / 2, art).is_none(),
            "failed renders wait for the bounded retry interval"
        );
        let deadline = || start + PPD_RETRY;
        let first = picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (image, None, None), deadline, art).unwrap().art.1.id();
        let cached =
            picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (image, None, None), deadline, |_| panic!("cached art is not rendered again"))
                .unwrap()
                .art
                .1
                .id();
        assert_eq!(first, cached);
        assert!(!failed(&open));
        let pv = app.session.execute("print.preview", &json!({})).unwrap();
        assert!(
            picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (image, None, None), deadline, |_| panic!("disabled marks need no raster"))
                .is_none()
        );
        assert!(!failed(&open), "disabled marks are a successful empty result");
        assert!(
            picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (image, None, None), deadline, |_| panic!("empty results stay cached"))
                .is_none()
        );
        app.session = Session::new();
        assert!(
            picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (image, None, None), deadline, art).is_none(),
            "closed documents cannot reuse textures"
        );
    }

    /// The page information is type: a font that arrives while the dialog is open has the marks drawn again, also for a
    /// document without type, whose revision stays.
    #[test]
    fn a_font_that_arrives_draws_the_marks_again() {
        use vectorcraft_text::{FontDb, test_fonts};

        let (mut app, mut open) = app();
        let pv = app.session.execute("print.preview", &json!({"settings": {"marks": {"pageInfo": true}}})).unwrap();
        let revision = app.session.active().unwrap().revision;
        let now = PpdInstant::now();
        let mut marks = || {
            picture(&app, &mut open, &pv["layout"], (0, Vec2::ZERO), (rect_of_art(), None, None), || now, art).expect("the sheet has marks");
            open.marked.as_ref().unwrap().job.clone().unwrap()
        };
        let steady = test_fonts::steady_fonts(FontDb::global());
        let first = marks();
        assert!(Arc::ptr_eq(&first, &marks()), "the same fonts draw the marks once");
        drop(steady);

        let names = ("Marks Preview Copy", "Regular", "Version 1.000", "MarksPreviewCopy-Regular");
        assert_eq!(FontDb::global().add_font(test_fonts::named_copy(true, names).unwrap()), 1);
        assert!(!Arc::ptr_eq(&first, &marks()));
        assert_eq!(app.session.active().unwrap().revision, revision);
    }

    #[test]
    fn marked_preview_retains_off_paper_ink_but_clips_tiles() {
        let doc = Document::new(200.0, 200.0);
        let options = json!({"media": "custom", "width": 100, "height": 100, "margin": 5,
            "marks": {"trim": true, "registration": true}});
        let set: PrintSettings = serde_json::from_value(options.clone()).unwrap();
        let marks = vectorcraft_pdf::preview_marks(&doc, &set, 0).unwrap().unwrap();
        let paper = marks.paper;
        let (_, bounds) = placed_marks(marks).unwrap();
        let moved = bounds + craft_geom::Vec2::new(paper.x0 - bounds.x0 + 1.0, 0.0);
        assert!(bounds.x0 < paper.x0 && moved.x0 > paper.x0, "ink beyond the edge can enter the paper during a drag");
        let mut tiled = options;
        tiled["scaling"] = json!("tileImageable");
        let set: PrintSettings = serde_json::from_value(tiled).unwrap();
        let marks = vectorcraft_pdf::preview_marks(&doc, &set, 0).unwrap().unwrap();
        let tile = marks.tile_clip.unwrap();
        assert!(tile.width() < paper.width());
        let mut marks_without_clip = vectorcraft_pdf::preview_marks(&doc, &set, 0).unwrap().unwrap();
        marks_without_clip.tile_clip = None;
        let (_, unclipped) = placed_marks(marks_without_clip).unwrap();
        assert!(unclipped != unclipped.intersect(tile), "the fixture crosses the tile boundary");
        let (_, clipped) = placed_marks(marks).unwrap();
        assert_eq!(clipped, unclipped.intersect(tile));
        let mut marks = vectorcraft_pdf::preview_marks(&doc, &set, 0).unwrap().unwrap();
        marks.copies = vec![craft_geom::Affine::translate(craft_geom::Vec2::new(-1000.0, 0.0))];
        assert!(placed_marks(marks).is_none(), "a fully clipped tile has no mark raster");
    }
}
