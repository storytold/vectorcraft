//! Headless frames of the Appearance panel's editing depth: effect names open their dialog
//! prefilled, rows drag (Alt copies), several fills/strokes select together, stroke notes, the
//! chip's Shift-click, the thumbnail drag and the Properties fx button.

use craft::ui::dialog::PromptChoice;
use serde_json::{Value, json};

use super::tests_appearance::{
    answer_prompt, app_frame, app_with_rect, cancel_dialog, confirm_dialog, dialog_json, dialog_number, dialog_open, run, set_dialog,
};
use super::*;
use crate::tests::panel_harness::Panel;

include!("../tests/support/panels/tests_effectedit.rs");

#[test]
fn an_effect_name_opens_its_dialog_prefilled_and_ok_edits_it_in_place() {
    let mut app = app_with_rect();
    run(&mut app, "effect.apply", json!({"effect": "distort.roughen", "params": {"size": 9}}));
    let mut panel = Panel::new(app, appearance::show);
    panel.click_role("Roughen", craft::ui::contract::Role::LINK);
    let mut app = panel.app();
    assert!(dialog_open(&app), "the effect's dialog");
    assert_eq!(dialog_number(&mut app, "size"), 9.0);
    // The dialog previews; OK keeps the new value on the same effect as one undo step.
    app_frame(&mut app);
    set_dialog(&mut app, "size", json!(20));
    confirm_dialog(&mut app);
    let fx = effects(&app, None);
    assert_eq!((fx.len(), fx[0].params["size"].clone()), (1, json!(20)));
    assert!(!dialog_open(&app) && app.last_effect.is_none(), "an edit is not a new Last Effect");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(effects(&app, None)[0].params["size"], json!(9));
}

/// The inline editor shows Glass's loaded texture by its size, not as its stored text.
#[test]
fn the_inline_editor_shows_a_loaded_texture_by_its_size() {
    let mut app = app_with_rect();
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::GrayImage::from_fn(5, 3, |x, _| image::Luma([(x * 60) as u8]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let file = json!({"name": "t.png", "dataBase64": vectorcraft_format::base64_encode(&png)});
    run(&mut app, "effect.apply", json!({"effect": "distort.glass", "params": {"textureImage": file}}));
    let stored = effects(&app, None)[0].params["textureImage"].as_str().unwrap().to_string();
    // PLAN: assumed `RowKey::Effect(k)` for the inline editor of object effect `k`
    app.ui.appearance_panel.open.insert(appearance::RowKey::Effect(0));
    let mut panel = Panel::new(app, appearance::show);
    panel.frame();
    assert!(panel.shows("5 × 3 px"));
    assert!(!panel.shows(&stored[..24]), "the stored text isn't shown");
}

#[test]
fn free_distorts_inline_editor_opens_its_dialog_for_the_corners() {
    let mut app = app_with_rect();
    let corners = json!([[0.2, 0.0], [1.0, 0.1], [1.0, 1.0], [0.0, 1.0]]);
    run(&mut app, "effect.apply", json!({"effect": "distort.freeDistort", "params": {"corners": corners}}));
    app.ui.appearance_panel.open.insert(appearance::RowKey::Effect(0));
    let mut panel = Panel::new(app, appearance::show);
    panel.click("Edit…");
    let mut app = panel.app();
    assert!(dialog_open(&app), "Free Distort's dialog");
    assert_eq!(dialog_json(&mut app, "corners"), Some(corners));
}

#[test]
fn choosing_an_applied_effect_asks_to_edit_it_or_add_another() {
    let mut app = app_with_rect();
    run(&mut app, "effect.apply", json!({"effect": "distort.roughen", "item": 0, "params": {"size": 9}}));
    run(&mut app, "appearance.setActiveItem", json!({"index": 0}));
    // The active fill already has it: the question comes first; OK edits the applied one.
    assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), json!({"pending": "effectExists"}));
    answer_prompt(&mut app, PromptChoice::Proceed);
    assert_eq!(dialog_number(&mut app, "size"), 9.0);
    confirm_dialog(&mut app);
    assert_eq!(effects(&app, Some(0)).len(), 1);
    assert!(effects(&app, None).is_empty());
    // "Add New": a fresh dialog with the defaults, which adds a second one.
    app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap();
    answer_prompt(&mut app, PromptChoice::Alternate);
    assert_eq!(dialog_number(&mut app, "size"), 5.0);
    confirm_dialog(&mut app);
    assert_eq!(effects(&app, Some(0)).len(), 2);
    // Another list without it opens the dialog directly.
    assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen", "item": null})).unwrap(), Value::Null);
    assert!(dialog_open(&app));
    cancel_dialog(&mut app);
}
