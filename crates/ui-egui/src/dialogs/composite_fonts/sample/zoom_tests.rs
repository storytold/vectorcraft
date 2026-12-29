use craft::ui::contract::Role;
use craft::ui::dialog::dialog_id;
use egui::{Key, Modifiers, vec2};
use vectorcraft_engine::Session;

use super::super::{KIND, open, with_dialog};
use super::*;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;
use egui::Color32;
use serde_json::{Map, Value, json};
use vectorcraft_doc::CompositeFont;

fn opened(width: f32) -> Panel {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(width, 1000.0));
    open(&mut panel.app()).unwrap();
    with_dialog(&panel.app(), |dialog| {
        dialog.fonts = vec![CompositeFont::new("Sample draft", "Source Sans 3", "Regular")];
        dialog.select(0);
    })
    .unwrap();
    panel.frame();
    panel.click("Show Sample");
    panel
}

fn fields(panel: &Panel) -> Map<String, Value> {
    with_dialog(&panel.app(), |dialog| dialog.sample.clone()).expect("the Composite Fonts dialog remains open")
}

/// The sample draws in the text color of the interface theme, as the caption beside it does.
#[test]
fn composite_sample_draws_in_the_theme_text_color() {
    let mut panel = opened(1280.0);
    // Large enough for the strokes to have pixels that no edge softens.
    with_dialog(&panel.app(), |dialog| dialog.sample.insert("zoom".into(), json!(400))).unwrap();
    for brightness in ["light", "mediumDark"] {
        panel.app().session.prefs.ui_brightness = brightness.into();
        let (mut caption, mut drawn) = (None, Vec::new());
        for _ in 0..3 {
            let (shapes, uploads) = panel.paint_at(1.0);
            caption = shapes.iter().find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "Zoom" => Some(
                    text.override_text_color
                        .or_else(|| text.galley.job.sections.first().map(|section| section.format.color))
                        .filter(|color| *color != egui::Color32::PLACEHOLDER)
                        .unwrap_or(text.fallback_color),
                ),
                _ => None,
            });
            drawn.extend(uploads.into_iter().filter(|(id, _)| *id != egui::TextureId::default()).map(|(_, delta)| delta.image));
        }
        let caption = caption.expect("the Zoom caption is painted");
        // The renderer may round a channel differently.
        let near = |pixel: &egui::Color32| pixel.to_array().iter().zip(caption.to_array()).all(|(a, b)| a.abs_diff(b) <= 2);
        let shows = |image: &egui::ImageData| match image {
            egui::ImageData::Color(image) => image.pixels.contains(&Mark::Baseline.color()) && image.pixels.iter().any(near),
        };
        assert!(drawn.iter().any(shows), "{brightness}: no pixel of the sample is {caption:?}");
    }
}

/// The sample is drawn at the pixels it is shown at, so its lines go from edge to edge of the picture and no row of them
/// is lost where a narrow window makes the picture smaller.
#[test]
fn composite_sample_is_drawn_at_the_size_it_shows() {
    let line = Mark::Baseline.color();
    for (width, pixels_per_point) in [(1280.0, 1.0), (420.0, 1.0), (420.0, 2.0)] {
        let mut panel = opened(1280.0);
        let own = panel.rect_role("Sample", Role::IMAGE).width();
        panel.exact_window(vec2(width, 1000.0)).frame();
        panel.frame();
        let narrow = panel.rect_role("Sample", Role::IMAGE).width() < own - 1.0;
        assert_eq!(narrow, width < own, "the sample in a window {width} wide");
        with_dialog(&panel.app(), |dialog| dialog.sample.insert("zoom".into(), json!(200))).unwrap();
        let mut across = Vec::new();
        for _ in 0..3 {
            for (_, delta) in panel.paint_at(pixels_per_point).1 {
                let egui::ImageData::Color(image) = &delta.image;
                across.extend(image.pixels.chunks(image.size[0]).map(|row| row.iter().filter(|p| **p == line).count()));
            }
        }
        let shown = (panel.rect_role("Sample", Role::IMAGE).width() * pixels_per_point).round() as usize;
        // A picture on a shared texture may repeat its edge pixels around it.
        assert!(across.iter().any(|n| n.abs_diff(shown) <= 2), "a line {shown} pixels long at {width} pt: {:?}", across.iter().max());
    }
}

#[test]
fn composite_sample_zoom_escape_restores_the_opening_value() {
    for width in [1024.0, 1280.0] {
        let mut panel = opened(width);
        let before = fields(&panel);
        let (document, undo, revision) = {
            let app = panel.app();
            let st = app.session.active().unwrap();
            (st.doc.clone(), st.history.undo.len(), st.revision)
        };
        assert_eq!(panel.value_role("Zoom", Role::COMBO_BOX).as_deref(), Some("100%"));
        panel.click_role("Zoom", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        assert_ne!(fields(&panel)["zoom"], before["zoom"], "the open popup previews its proposed magnification");
        panel.key(Key::Escape, Modifiers::NONE);
        assert_eq!(fields(&panel), before, "Escape restores the complete sample draft while keeping the parent dialog open");
        assert_eq!(panel.value_role("Zoom", Role::COMBO_BOX).as_deref(), Some("100%"));
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.doc, document);
        assert_eq!(st.history.undo.len(), undo);
        assert_eq!(st.revision, revision);
    }
}

#[test]
fn composite_sample_zoom_accepts_pointer_and_keyboard_choices() {
    let mut panel = opened(1280.0);
    panel.click_role("Zoom", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(fields(&panel)["zoom"], json!(200));
    panel.click_role("Zoom", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(fields(&panel)["zoom"], json!(200), "a later cancellation restores the last accepted choice");
    panel.click_role("Zoom", Role::COMBO_BOX);
    panel.click("400%");
    assert_eq!(fields(&panel)["zoom"], json!(400));
    assert_eq!(panel.value_role("Zoom", Role::COMBO_BOX).as_deref(), Some("400%"));
}

#[test]
fn composite_sample_zoom_preserves_an_automation_edit_during_a_popup() {
    let mut panel = opened(1280.0);
    panel.click_role("Zoom", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(fields(&panel)["zoom"], json!(200));
    {
        let app = panel.app();
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog_id(KIND), "zoom", json!(400))).unwrap();
    }
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(fields(&panel)["zoom"], json!(400), "canceling an older popup must not undo the later automation edit");
    assert_eq!(panel.value_role("Zoom", Role::COMBO_BOX).as_deref(), Some("400%"));
}

/// The sample's image holds the pixels the sample was rendered into, with its lines drawn in.
#[test]
fn the_sample_image_is_handed_over_with_its_lines_drawn_in() {
    let f = CompositeFont::new("Sample draft", "Source Sans 3", "Regular");
    crate::canvas::clear_handed_over();
    let image = image(&f, 100, &[Mark::Baseline], 1.0, Color32::BLACK);
    crate::canvas::assert_handed_over(&image, "the sample");
    let [w, _] = image.size;
    let line = image.pixels.chunks(w).any(|row| row.iter().all(|p| *p == Mark::Baseline.color()));
    assert!(line, "the baseline is drawn across the sample");
}
