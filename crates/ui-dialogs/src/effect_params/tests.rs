use std::sync::Arc;

use craft::ui::patterns::form_dialogs::{DialogFields, ParamKind};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use serde_json::{Map, Value, json};
use vectorcraft_color::{Color, cms};

use super::{EffectCx, default_color, effect_params};
use crate::color_context::OwnerProfiles;
use crate::form::{fields_of, json_of};
use crate::row_color::shown;

/// The context of effect `id` in a drawing with `profiles`.
fn cx(id: &str, profiles: OwnerProfiles) -> EffectCx {
    EffectCx {
        id: id.into(),
        lengths: LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0),
        cmyk: false,
        editing: false,
        aspect: 1.0,
        swatches: Vec::new(),
        profiles,
        on_art: None,
    }
}

/// The profiles of a drawing whose working RGB space is Display P3.
fn wide() -> OwnerProfiles {
    let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
    OwnerProfiles::new(Some(Arc::new(cms::Cms::new(&settings).unwrap())))
}

/// A color row starts at the color that the effect's default shows as in the working space of the drawing that the rows
/// belong to, whichever space is active. A default without a color leaves the row without one.
#[test]
fn a_color_row_starts_at_the_color_its_default_shows_as() {
    let cx = cx("stylize.outerGlow", wide());
    let stored = Color::from_hex("#4da6ff").unwrap();
    let expected = wide().scoped(|| shown(&stored));
    assert_ne!(expected, shown(&stored), "the working space changes how the numbers show");
    for default in [json!("#4da6ff"), serde_json::to_value(stored).unwrap()] {
        assert_eq!(default_color(&cx, "color", &default), Some(expected), "{default}");
    }
    assert_eq!(default_color(&cx, "color", &json!("#zz")), None);
}

/// A 3D effect reads the color of its light as a screen color, and its custom shading color in the working space: each row
/// shows what the effect draws, and writes back the text it read. The material and the render settings, which are objects
/// without a color, have no row.
#[test]
fn a_3d_effect_shows_its_light_as_a_screen_color_and_no_row_for_its_material() {
    let stored = Color::from_hex("#4da6ff").unwrap();
    let working = wide().scoped(|| shown(&stored));
    for (effect, key, expected) in
        [(vectorcraft_effects::EXTRUDE, "lightColor", stored.to_rgb_uncalibrated()), (vectorcraft_effects::CLASSIC_EXTRUDE, "shadingCustom", working)]
    {
        let rows = effect_params(&cx(effect, wide()), &DialogFields::new());
        let params: Map<String, Value> = Map::from_iter([(key.to_owned(), json!("#4da6ff"))]);
        let (row, written) = wide().scoped(|| {
            let fields = fields_of(&rows, &params);
            (fields.color(key), json_of(&rows, &fields))
        });
        assert_eq!(row, Some(expected), "{effect}");
        assert!(written[key].is_string(), "{effect} reads {key} as text only: {written:?}");
        if key == "lightColor" {
            assert_eq!(written, params);
        }
        assert!(!rows.iter().any(|row| ["material", "render"].contains(&row.key.as_str())), "{effect}");
    }
}

/// Shift to Color's dialog reads its color with the rows that it has for no values, so the color row shows it.
#[test]
fn shift_to_color_shows_its_color_from_the_start() {
    let cx = cx("adjust.shiftToColor", OwnerProfiles::default());
    let rows = effect_params(&cx, &DialogFields::new());
    assert!(rows.iter().any(|row| row.key == "color" && matches!(row.kind, ParamKind::Color { .. })));
    let params: Map<String, Value> = Map::from_iter([("color".to_owned(), json!("#336699"))]);
    assert_eq!(fields_of(&rows, &params).color("color"), Some([0.2, 0.4, 0.6]));
}
