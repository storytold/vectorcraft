use std::sync::Arc;

use craft::ui::patterns::form_dialogs::FieldValue;
use vectorcraft_color::cms;

use super::*;

/// Runs `f` with `rgb` as the working RGB space.
fn in_space<R>(rgb: &str, f: impl FnOnce() -> R) -> R {
    let settings = cms::ColorSettings { rgb: rgb.into(), ..Default::default() };
    cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), f)
}

/// The numbers of the hex code `hex`.
fn numbers(hex: &str) -> [f32; 3] {
    Color::from_hex(hex).unwrap().to_rgb_uncalibrated()
}

/// A picked color is stored as its hex code in sRGB, and as the other numbers that show as it in a wider space.
#[test]
fn a_picked_color_is_stored_as_the_color_that_shows_as_it() {
    for hex in ["#ff0000", "#336699", "#2a7b9d"] {
        let picked = numbers(hex);
        in_space(cms::SRGB, || assert_eq!((stored(picked), stored_text(picked)), (json!(hex), hex.to_owned())));
        in_space(cms::DISPLAY_P3, || {
            let value = stored(picked);
            assert_ne!(value, json!(hex));
            assert_eq!(ColorForm::Working.shown(&value), Some(picked), "{value}");
            let text = stored_text(picked);
            assert_ne!(text, hex);
            let nearest = ColorForm::WorkingText.shown(&json!(text)).unwrap();
            let [r, g, b] = [0, 1, 2].map(|channel| (nearest[channel] - picked[channel]).abs() * 255.0);
            assert!(r.max(g).max(b) < 2.5, "{text} shows {nearest:?} for {hex}");
        });
    }
}

/// A stored value shows through the working RGB space, hex text and numbers alike, and a color of another model as it
/// prints or displays.
#[test]
fn a_stored_color_shows_through_the_working_space() {
    let [hex, list] = [json!("#336699"), json!([0.2, 0.4, 0.6])];
    let inks = json!({"c": 0, "m": 100, "y": 100, "k": 0});
    for form in [ColorForm::Working, ColorForm::Command, ColorForm::WorkingText] {
        for space in [cms::SRGB, cms::DISPLAY_P3] {
            in_space(space, || {
                assert_eq!(form.shown(&hex), Some(shown(&Color::rgb8(0x33, 0x66, 0x99))), "{form:?} in {space}");
                assert_eq!(form.shown(&list), form.shown(&hex), "{form:?} in {space}");
                assert_eq!(form.shown(&inks), Some(shown(&Color::cmyk(0.0, 1.0, 1.0, 0.0))), "{form:?} in {space}");
            });
        }
        assert_eq!(in_space(cms::SRGB, || form.shown(&hex)), Some(numbers("#336699")));
        assert_ne!(in_space(cms::DISPLAY_P3, || form.shown(&hex)), Some(numbers("#336699")));
        for unread in [json!("red-ish"), json!([1, 0]), Value::Null] {
            assert_eq!(form.shown(&unread), None, "{form:?}: {unread}");
        }
    }
}

/// A color object with an ink above 1 shows in percent in a command's row, as the command reads it, and not in an
/// effect's. Each reads the fractions that a document stores.
#[test]
fn a_color_object_shows_the_inks_that_its_reader_takes() {
    let half = Color::cmyk(0.5, 0.0, 0.0, 0.0);
    let (percent, fraction) = (json!({"model": "cmyk", "c": 50, "m": 0, "y": 0, "k": 0}), serde_json::to_value(half).unwrap());
    for form in [ColorForm::Command, ColorForm::WorkingText] {
        assert_eq!([&percent, &fraction].map(|inks| form.shown(inks)), [Some(shown(&half)); 2], "{form:?}");
    }
    assert_eq!(ColorForm::Working.shown(&fraction), Some(shown(&half)));
    assert_ne!(ColorForm::Working.shown(&percent), Some(shown(&half)));
}

/// In a wide space, each form stores a picked color as its reader takes it, and shows what it stored as that color. An
/// RGB color keeps its own numbers.
#[test]
fn each_form_stores_a_color_as_its_reader_takes_it() {
    let (hex, picked) = ("#336699", numbers("#336699"));
    let object = serde_json::to_value(Color::rgb8(0x33, 0x66, 0x99)).unwrap();
    in_space(cms::DISPLAY_P3, || {
        assert_eq!(ColorForm::DisplayText.stored(picked), json!(hex));
        assert_eq!(ColorForm::DisplayText.shown(&json!(hex)), Some(picked));
        for form in [ColorForm::WorkingText, ColorForm::Shading] {
            assert_eq!(form.stored(picked), json!(stored_text(picked)), "{form:?}");
        }
        for form in [ColorForm::Working, ColorForm::Command] {
            assert_eq!(form.shown(&form.stored(picked)), Some(picked), "{form:?}");
        }
        let raw = Color::from_hex(hex).unwrap();
        for form in [ColorForm::Working, ColorForm::Command, ColorForm::WorkingText, ColorForm::Shading] {
            assert_eq!(form.of_color(&raw), json!(hex), "{form:?}");
        }
        assert_eq!(ColorForm::DisplayText.of_color(&raw), json!(hex_of(shown(&raw))));
        for form in [ColorForm::Working, ColorForm::Command, ColorForm::WorkingText, ColorForm::DisplayText] {
            assert_eq!(form.shown(&object), Some(shown(&raw)), "{form:?}: a color object holds numbers of the working space");
        }
    });
}

/// The color picker's OK keeps the value of a row that shows the same color: inks, a green outside sRGB, numbers and
/// text. Another color replaces it.
#[test]
fn a_pick_of_the_color_shown_keeps_the_value() {
    in_space(cms::DISPLAY_P3, || {
        for (form, value) in [
            (ColorForm::Command, json!({"c": 10, "m": 85, "y": 35, "k": 5})),
            (ColorForm::Command, json!("#00ff00")),
            (ColorForm::Working, json!([0.2, 0.4, 0.6])),
            (ColorForm::WorkingText, json!("#2a7b9d")),
            (ColorForm::DisplayText, json!("#2a7b9d")),
        ] {
            let [r, g, b] = form.shown(&value).unwrap();
            let same = [r, g, b].map(|v| (v + 0.0005).min(1.0));
            assert_eq!(form.picked(&value, same), value, "{form:?}");
            let other = [1.0 - r, g, b];
            assert_eq!(form.picked(&value, other), form.stored(other), "{form:?}: {value}");
            assert_ne!(form.stored(other), value, "{form:?}");
        }
        assert_eq!(ColorForm::Command.picked(&json!("transparent"), [1.0; 3]), json!("#ffffff"), "no color before");
    });
}

/// An effect of a plug-in holds display colors, also when the plug-in is not installed and when it names a parameter as a
/// 3D effect does.
#[test]
fn the_params_of_a_plug_in_effect_hold_display_colors() {
    let forms = ["stylize.dropShadow", "plugin.gone"].map(ColorForm::of_effect);
    assert_eq!(forms, [ColorForm::Working, ColorForm::DisplayText]);
    let keys = ["color", "lightColor", "shadingCustom"];
    assert_eq!(keys.map(|key| forms[0].of_param(key)), [ColorForm::Working, ColorForm::DisplayText, ColorForm::Shading]);
    assert_eq!(keys.map(|key| forms[1].of_param(key)), [ColorForm::DisplayText; 3]);
}

/// The custom shading color shows white for `#ffffff` and black for short hex, named colors, and null.
#[test]
fn the_custom_shading_color_shows_black_for_values_the_effect_does_not_read() {
    in_space(cms::SRGB, || {
        for value in [json!("#fff"), json!("red"), Value::Null] {
            assert_eq!(ColorForm::Shading.shown(&value), Some([0.0; 3]), "{value}");
        }
        assert_eq!(ColorForm::Shading.shown(&json!("#ffffff")), Some([1.0; 3]));
    });
}

/// A row that draws itself takes the answer to its own request once, and keeps its value when the answer is the color
/// that it showed as it asked.
#[test]
fn a_picked_color_is_taken_once_by_the_row_that_asked() {
    let held = [0.0, 1.0, 0.0];
    let picked = [1.0, 0.0, 0.0];
    let matte = ask_key("matte", Some(held));
    let background = ask_key("background", None);
    let mut fields = DialogFields::from_pairs([
        (matte.clone(), FieldValue::Color(held)),
        (background.clone(), FieldValue::Color(picked)),
        ("matte".to_owned(), FieldValue::Text("#00ff00".into())),
    ]);
    assert_eq!(matte, "__mattePicked#00ff00");
    assert_eq!(asked(&matte), ("matte", Some(held)));
    assert_eq!(asked(&background), ("background", None));
    assert_eq!(asked("color"), ("color", None));
    assert_eq!(asked("__otherPpi"), ("__otherPpi", None));

    assert_eq!(take_picked(&mut fields, "matte"), None);
    assert_eq!(fields.color(&matte), None);
    assert_eq!(fields.text("matte"), Some("#00ff00"));
    assert_eq!(take_picked(&mut fields, "background"), Some(picked));
    assert_eq!(take_picked(&mut fields, "background"), None);
}
