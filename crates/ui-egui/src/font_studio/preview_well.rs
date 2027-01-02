//! The well at the top of Create Font that shows the sample set in the font, whole and as large as fits.

use craft::ui::contract::Show as _;
use craft::ui::display::{Picture, PictureSize};
use craft::ui::list::ThumbAspect;
use craft::ui::primitives::{
    ContentPainterCx, LoadFailure, LoadedPicture, Priority, Revision, TextureState, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource,
    ThumbnailOptions, Thumbnails, texture_side,
};
use craft::ui::style::{SurfaceKind, UiTokens};
use craft_geom::Affine;
use egui::emath::GuiRounding as _;
use vectorcraft_color::Color;
use vectorcraft_engine::font_sample::SampleArt;

use super::live_preview;

/// The height of the well.
const HEIGHT: f32 = 132.;

/// The height of the well in a narrow window.
const NARROW_HEIGHT: f32 = 96.;

/// The largest size of the sample, in points.
const LARGEST_SAMPLE: f32 = 80.;

/// What a sample with colors of its own is drawn on, as in the PNG proof.
const PAPER: egui::Color32 = egui::Color32::WHITE;

/// The store of the sample's picture. The one Create Font window shows one sample at a time.
const STORE: &str = "create-font-sample";

/// Shows `sample` in the well, or the empty well before there is one. `name` names the picture for a screen reader,
/// together with the sample's text.
pub(super) fn show(ui: &mut egui::Ui, name: &str, sample: Option<&live_preview::Picture>) {
    let width = ui.available_width();
    let height = if width < super::window::NARROW { NARROW_HEIGHT } else { HEIGHT };
    let label = sample.map_or_else(|| name.to_owned(), |sample| format!("{name} {}", sample.lines.join(" ")).trim_end().to_owned());
    let paint = |cx: &ContentPainterCx<'_>, rect: egui::Rect| {
        let style = cx.style_cx();
        let mut well = style.surface(SurfaceKind::Sunken);
        well.radius = UiTokens::corner(style.tokens.shape.radius.surface);
        // Dark colors of a font do not read on a dark theme.
        let on_paper = sample.is_some_and(|sample| sample.art.colored());
        if on_paper {
            well.fill = PAPER;
        }
        let (ctx, room) = (cx.painter.ctx(), rect.shrink(style.tokens.space.pad.regular));
        let picture = sample.and_then(|sample| {
            let ink = if on_paper { egui::Color32::BLACK } else { cx.ink() };
            sample_picture(ctx, room, sample, ink, well.fill)
        });
        if let Some((_, behind)) = &picture {
            well.fill = *behind;
        }
        cx.with_draw(|draw| draw.surface_styled(rect, &well));
        if let Some((state, _)) = &picture {
            pictures(ctx).paint(cx, room.round_to_pixels(ctx.pixels_per_point()), state, &ThumbPaint::default().checker(false));
        }
        if sample.is_none() {
            // The picture of the last drawing does not stand in for the next one's.
            pictures(ctx).retain(ctx, |_| false);
        }
    };
    Picture::painter(label, ThumbAspect::of_size(width, height), paint).extent(PictureSize::Fill).show(ui);
}

/// The pixels of a picture `size` points across and its pixels per point: those of the screen, or the most that keep each side
/// within the largest texture side.
pub(super) fn raster(ctx: &egui::Context, size: egui::Vec2) -> ([u32; 2], f32) {
    let density = crate::canvas::frame_ppp(size, ctx.pixels_per_point(), texture_side(ctx) as usize);
    let pixels = |points: f32| (points * density).round().max(0.) as u32;
    ([pixels(size.x), pixels(size.y)], density)
}

/// A sample at one size, drawn on a job: the last picture stays until the next one is ready.
struct Request {
    sample: live_preview::Picture,
    size: [u32; 2],
    density: f32,
    ink: egui::Color32,
}

impl ThumbSource<egui::Color32> for Request {
    fn revision(&self, _: &egui::Color32, _: &ThumbRequest) -> Revision {
        Revision::of(&(self.sample.serial, self.size, self.density.to_bits(), self.ink.to_array(), crate::panels::color_key()))
    }

    // test-lint: allow ignored-key a `Request` holds the one sample that the well asks it for
    fn render(&self, _: &egui::Color32, _: &ThumbRequest) -> ThumbRender {
        let (art, size, density, ink) = (self.sample.art.clone(), self.size, self.density, self.ink);
        let colors = vectorcraft_color::cms::active();
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Err(LoadFailure::Message("cancelled".to_owned()));
            }
            vectorcraft_color::cms::with_active(colors, || draw(&art, size, density, ink)).map(LoadedPicture::Image).map_err(LoadFailure::Message)
        }))
    }
}

/// The pictures of the well, by the color of the well each was drawn for.
fn pictures(ctx: &egui::Context) -> Thumbnails<egui::Color32> {
    Thumbnails::in_context(ctx, STORE, ThumbnailOptions::new())
}

/// The picture to show in `rect` and the color of the well behind it. `sample` is drawn in `ink` for a well of the color
/// `behind`, once for each sample, size, density, ink and color settings. Until that picture is ready the last one shows on
/// the color it was drawn for, as its ink may not read on `behind`. `None` while there is no picture.
fn sample_picture(
    ctx: &egui::Context,
    rect: egui::Rect,
    sample: &live_preview::Picture,
    ink: egui::Color32,
    behind: egui::Color32,
) -> Option<(TextureState, egui::Color32)> {
    let rect = rect.round_to_pixels(ctx.pixels_per_point());
    let (size, density) = raster(ctx, rect.size());
    if size.contains(&0) {
        return None;
    }
    let source = Request { sample: sample.clone(), size, density, ink };
    let thumbs = pictures(ctx);
    let asked = ThumbRequest::exact(rect.width().max(rect.height()), density);
    let state = thumbs.state(ctx, &source, &behind, &asked, Priority::VISIBLE);
    let key = egui::Id::unique(STORE);
    // A picture for `behind` is newer than the last one of another color, also while it stands in for the next one. One of
    // another color can also land after the well has gone back to `behind`, and would stand in for a much later sample.
    if state.shown().is_some() {
        thumbs.retain(ctx, |kept| *kept == behind);
        ctx.data_mut(|data| data.insert_temp(key, behind));
        return Some((state, behind));
    }
    if matches!(state, TextureState::Failed { .. }) {
        return Some((state, behind));
    }
    // The well itself shows while the first picture is drawn.
    let last = ctx.data(|data| data.get_temp::<egui::Color32>(key)).filter(|last| *last != behind)?;
    let state = thumbs.cache().state(ctx, &last, source.revision(&last, &asked));
    state.shown().is_some().then_some((state, last))
}

/// `art` in `ink` on a transparent picture of `size` pixels with `density` pixels per point.
fn draw(art: &SampleArt, size: [u32; 2], density: f32, ink: egui::Color32) -> Result<egui::ColorImage, String> {
    let [width, height] = size.map(|side| f64::from(side) / f64::from(density));
    let [r, g, b, _] = ink.to_normalized_gamma_f32();
    let doc = art.fit(width, height, f64::from(LARGEST_SAMPLE), Color::from_display_rgb([r, g, b]))?;
    Ok(render(&doc, size, density))
}

/// `doc` on a transparent picture of `size` pixels with `density` pixels per point.
pub(super) fn render(doc: &vectorcraft_doc::Document, [width, height]: [u32; 2], density: f32) -> egui::ColorImage {
    let preview = vectorcraft_render::RenderOptions::for_preview();
    let options = vectorcraft_render::RenderOptions { background: None, artboards: false, ..preview };
    let image = vectorcraft_render::Renderer::for_pictures().render_words(doc, width, height, Affine::scale(f64::from(density)), &options);
    crate::canvas::color_image_owned(image)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft::host::ManualJobs;
    use craft::host::queue::Cancel;
    use craft::ui::contract::Role;
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Document, Node};
    use vectorcraft_engine::font_export::{Features, collect_with_metrics, export};

    use super::super::tests::{settle_preview, studio_with_a_clean_glyph, studio_with_jobs};
    use super::*;
    use crate::tests::panel_harness::Panel;

    const PICTURE: &str = "Font preview A";

    /// `sample` in a font whose letter A is a rectangle.
    fn picture(sample: &str) -> Result<live_preview::Picture, String> {
        let mut doc = Document::new(500., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        // 700 units high on the baseline 800 units from the top, with 20 units on each side.
        let letter = shapes::rectangle(Rect::new(20., 100., 480., 800.));
        let node = Node::path(doc.alloc_id(), letter, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
        let features = Features::default();
        let letters = collect_with_metrics(&doc, "", 800, false, 50, &features, "ttf")?;
        let art = SampleArt::new(&export(&letters, "Proof", "", "ttf")?, sample, &letters, &features)?;
        Ok(live_preview::Picture::new(art, &letters))
    }

    /// The pixels of `sample` drawn in a picture of `size`, row by row.
    fn inked(sample: &str, size: [u32; 2], density: f32, ink: egui::Color32) -> Result<Vec<Vec<egui::Color32>>, String> {
        let image = draw(&picture(sample)?.art, size, density, ink)?;
        assert_eq!(image.size, size.map(|side| side as usize));
        Ok(image.pixels.chunks(image.size[0]).map(<[_]>::to_vec).collect())
    }

    /// The columns and the rows with ink: the first and the last of each.
    fn extent(pixels: &[Vec<egui::Color32>]) -> Option<[usize; 4]> {
        let rows = pixels.iter().enumerate().filter(|(_, row)| row.iter().any(|pixel| pixel.a() > 0)).map(|(y, _)| y);
        let columns = pixels.iter().flat_map(|row| row.iter().enumerate()).filter(|(_, pixel)| pixel.a() > 0).map(|(x, _)| x).collect::<Vec<_>>();
        let (top, bottom) = (rows.clone().min()?, rows.max()?);
        Some([*columns.iter().min()?, *columns.iter().max()?, top, bottom])
    }

    /// A sample of any length is drawn whole, in the middle of the picture and at the density of the screen.
    #[test]
    fn the_sample_is_whole_at_each_length_and_density() -> Result<(), String> {
        for density in [1., 2.] {
            for count in [1, 8, 80] {
                let size = [400, 112].map(|side| side * density as u32);
                let [left, right, top, bottom] = extent(&inked(&"A".repeat(count), size, density, egui::Color32::WHITE)?).ok_or("no ink")?;
                let after = size[0] as usize - 1 - right;
                assert!(left.abs_diff(after) <= 2, "{count} letters at {density}: {left} pixels before and {after} after");
                assert!(bottom > top && bottom < size[1] as usize, "{count} letters at {density}");
                if count == 1 {
                    let letter = f64::from(LARGEST_SAMPLE * density) * 0.7;
                    assert!(((bottom - top + 1) as f64 - letter).abs() <= 2., "a letter of 700 units is {letter} pixels high");
                }
            }
        }
        Ok(())
    }

    /// The letters take the ink of the surface, so they read on a dark and on a light one.
    #[test]
    fn the_letters_take_the_ink() -> Result<(), String> {
        for ink in [egui::Color32::WHITE, egui::Color32::BLACK, egui::Color32::from_rgb(200, 40, 40)] {
            let pixels = inked("A", [200, 112], 1., ink)?;
            let [left, right, top, bottom] = extent(&pixels).ok_or("no ink")?;
            assert_eq!(pixels[usize::midpoint(top, bottom)][usize::midpoint(left, right)], ink);
        }
        Ok(())
    }

    /// The ink of the theme is a color of the display, which a wide working RGB space does not change.
    #[test]
    fn the_ink_is_the_same_in_a_wide_working_space() -> Result<(), String> {
        use vectorcraft_color::cms;

        let ink = egui::Color32::from_rgb(200, 40, 40);
        let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
        let wide = cms::Cms::new(&settings).map_err(|error| error.to_string())?;
        let pixels = cms::with_active(std::sync::Arc::new(wide), || inked("A", [200, 112], 1., ink))?;
        let [left, right, top, bottom] = extent(&pixels).ok_or("no ink")?;
        let shown = pixels[usize::midpoint(top, bottom)][usize::midpoint(left, right)];
        for (channel, wanted) in shown.to_array().into_iter().zip(ink.to_array()) {
            assert!(channel.abs_diff(wanted) <= 1, "{shown:?}");
        }
        Ok(())
    }

    /// A well wider than the largest texture of the display or of the texture store takes fewer pixels per point on both
    /// sides, so the letters keep their shape and the store does not reduce the picture again.
    #[test]
    fn a_picture_past_the_largest_texture_keeps_its_proportions() {
        let ctx = egui::Context::default();
        for most in [2048, 16384] {
            ctx.input_mut(|input| input.max_texture_side = most);
            assert_eq!(raster(&ctx, egui::vec2(1400., 112.)), ([1400, 112], 1.));
            assert_eq!(raster(&ctx, egui::vec2(-1., 112.)).0[0], 0);
            let size = egui::vec2(5000., 112.);
            let ([width, height], density) = raster(&ctx, size);
            assert!(width <= texture_side(&ctx) && density < 1., "{width} pixels at {density}");
            let points = egui::vec2(width as f32, height as f32) / density;
            assert!((points - size).abs().max_elem() < 2., "{points:?} for {size:?}");
        }
    }

    /// The picture is drawn on a job, which a canceled request ends without one.
    #[test]
    fn the_sample_is_drawn_on_a_job() -> Result<(), String> {
        let (size, ink) = ([200, 112], egui::Color32::WHITE);
        let source = Request { sample: picture("A")?, size, density: 1., ink };
        let request = ThumbRequest::exact(200., 1.);
        let job = || match source.render(&PAPER, &request) {
            ThumbRender::Later(job) => job,
            _ => panic!("expected a deferred picture"),
        };
        let Ok(LoadedPicture::Image(image)) = job()(&Cancel::new()) else { panic!("expected the picture") };
        assert_eq!(image.pixels, inked("A", size, 1., ink)?.concat());
        let cancel = Cancel::new();
        cancel.cancel();
        assert!(job()(&cancel).is_err());
        Ok(())
    }

    /// Whether the well shows on [`PAPER`].
    fn on_paper(panel: &mut Panel) -> bool {
        let center = well(panel, PICTURE).center();
        let shapes = panel.clipped_shapes();
        shapes.iter().any(|(_, shape)| matches!(shape, egui::Shape::Rect(rect) if rect.fill == PAPER && rect.rect.contains(center)))
    }

    /// Sets the color `layers` of the font and its sample in it. The job that draws the picture of the sample waits.
    fn set_layers(panel: &mut Panel, jobs: &ManualJobs, layers: &str) {
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.features.layers = layers.into();
            studio.drop_preview();
        }
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        jobs.run_all();
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(jobs.waiting() > 0, "the picture of {layers:?} is asked for");
    }

    /// Draws the picture asked for and shows it.
    fn take_picture(panel: &mut Panel, jobs: &ManualJobs) {
        jobs.run_all();
        panel.frame();
    }

    /// The number of pictures the store holds.
    fn held(panel: &Panel) -> usize {
        pictures(panel.ctx()).cache().statistics(panel.ctx()).entries
    }

    /// A sample with colors of its own shows on paper, where dark ones read in a dark theme too. Others show in the well
    /// of the theme.
    #[test]
    fn a_color_font_shows_on_paper() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = studio_with_jobs(jobs.clone());
        for (layers, colored) in [("", false), ("A=A#000000", true)] {
            set_layers(&mut panel, &jobs, layers);
            take_picture(&mut panel, &jobs);
            assert_eq!(on_paper(&mut panel), colored, "{layers:?}");
        }
    }

    /// The last picture keeps the color it was drawn for until the next picture is ready: the ink of a dark theme does not
    /// read on paper, and black layers do not read in a dark well.
    #[test]
    fn the_last_picture_keeps_the_color_behind_it() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = studio_with_jobs(jobs.clone());
        set_layers(&mut panel, &jobs, "");
        take_picture(&mut panel, &jobs);
        assert_eq!(held(&panel), 1);
        for (layers, before) in [("A=A#000000", false), ("", true)] {
            set_layers(&mut panel, &jobs, layers);
            assert_eq!(on_paper(&mut panel), before, "the picture of the font before {layers:?} is still shown");
            take_picture(&mut panel, &jobs);
            assert_eq!(on_paper(&mut panel), !before, "the picture of {layers:?} is ready");
            assert_eq!(held(&panel), 1, "the picture before {layers:?} is dropped");
        }
    }

    /// The first picture of a font that got color layers shows, also when another one is asked for by the time it is drawn.
    #[test]
    fn a_picture_that_stands_in_for_the_next_shows_on_its_color() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = studio_with_jobs(jobs.clone());
        set_layers(&mut panel, &jobs, "");
        take_picture(&mut panel, &jobs);
        set_layers(&mut panel, &jobs, "A=A#000000");
        jobs.run_all();
        if let Some(shown) = panel.app().ui.font_studio.as_mut().and_then(|studio| studio.live.shown.as_mut()) {
            shown.serial = u64::MAX;
        }
        assert!(on_paper(&mut panel));
        assert!(jobs.waiting() > 0, "the next picture is not drawn yet");
        assert_eq!(held(&panel), 1);
    }

    /// A picture for another color that is drawn after the well went back to the sample before is not kept.
    #[test]
    fn a_picture_that_comes_too_late_is_dropped() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = studio_with_jobs(jobs.clone());
        set_layers(&mut panel, &jobs, "");
        take_picture(&mut panel, &jobs);
        let plain = panel.app().ui.font_studio.as_ref().and_then(|studio| studio.live.shown.clone());
        set_layers(&mut panel, &jobs, "A=A#000000");
        jobs.run_all();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.live.shown = plain;
        }
        assert!(!on_paper(&mut panel));
        assert_eq!(held(&panel), 1);
    }

    fn well(panel: &Panel, name: &str) -> egui::Rect {
        panel.rect_role(name, Role::IMAGE)
    }

    /// The well is above the sample field, which has the same width. The empty well has the same size, so the first
    /// picture does not move the controls under it.
    #[test]
    fn the_well_spans_the_window_above_the_sample() {
        let mut panel = studio_with_a_clean_glyph();
        panel.frame();
        panel.frame();
        let empty = well(&panel, "Font preview");
        settle_preview(&mut panel);
        let shown = well(&panel, PICTURE);
        assert!((empty.size() - shown.size()).abs().max_elem() < 1., "{empty:?}, {shown:?}");
        let sample = panel.rect("Sample");
        let dialog = panel.rect_role("Create Font", Role::DIALOG);
        assert!(dialog.contains_rect(shown) && dialog.contains_rect(sample));
        assert!(shown.bottom() < sample.top() && sample.bottom() < panel.rect_role("Glyphs", Role::TAB).top());
        assert!((shown.left() - sample.left()).abs() < 1. && (shown.right() - sample.right()).abs() < 1., "{shown:?}, {sample:?}");
        assert!(shown.width() > shown.height());
    }

    /// The window measures the well at the size it draws it, so it measures its settings only when they change. egui paints
    /// a warning over a control that a frame both measures and draws.
    #[test]
    fn a_window_at_rest_is_not_measured_again() {
        let mut panel = studio_with_a_clean_glyph();
        settle_preview(&mut panel);
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        let shapes = panel.clipped_shapes();
        assert!(!shapes.is_empty());
        for (_, shape) in shapes {
            let egui::Shape::Text(text) = shape else { continue };
            assert!(!text.galley.text().contains("use of widget ID"), "{} at {:?}", text.galley.text(), text.pos);
        }
    }

    /// A narrow window has a lower well, which stays inside it.
    #[test]
    fn a_narrow_window_has_a_lower_well() {
        let mut panel = studio_with_a_clean_glyph();
        settle_preview(&mut panel);
        let wide = well(&panel, PICTURE);
        assert!(wide.width() >= super::super::window::NARROW, "{wide:?}");
        panel.exact_window(egui::vec2(380., 1600.)).frame();
        panel.frame();
        let narrow = well(&panel, PICTURE);
        assert!(panel.rect_role("Create Font", Role::DIALOG).contains_rect(narrow));
        assert!(narrow.height() < wide.height() && narrow.width() < wide.width(), "{wide:?}, {narrow:?}");
    }

    /// The lines of a sample stand in the same well, and its name reads them in order.
    #[test]
    fn the_name_reads_every_line() {
        let mut panel = studio_with_a_clean_glyph();
        settle_preview(&mut panel);
        let one = well(&panel, PICTURE);
        panel.set_text("Sample", "A\nAA");
        settle_preview(&mut panel);
        let two = well(&panel, "Font preview A AA");
        assert!((two.height() - one.height()).abs() < 1., "{one:?}, {two:?}");
    }
}
