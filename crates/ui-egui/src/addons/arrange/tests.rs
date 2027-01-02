use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../tests/support/addons/arrange/tests.rs");

#[test]
fn add_artboard_guides_does_not_open_without_artboards() {
    let (mut app, _, _) = app();
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).artboards.clear();
    let opened = crate::addons::dialogs::open_from_menu(&mut app, "addon.arrange.artboardGuides");
    assert!(matches!(opened, Some(Err(_))), "{opened:?}");
    assert!(!app.any_dialog_open());
}

/// In a drawing with a wide RGB space, Mark Bounds of Each draws its opening red as it is, and a picked color as the
/// numbers that show as it.
#[test]
fn a_color_picked_for_the_marks_is_stored_in_the_working_space() {
    use craft::ui::patterns::form_dialogs::FieldValue;
    use vectorcraft_color::cms;

    use crate::dialogs::{form, row_color::ColorForm};

    let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        let mut fields = form::fields_of(&super::marks_rows(super::POINTS), &super::marks_opening());
        assert_eq!(super::marks_params(&fields)["color"], "#ff0000");
        let picked = [0.2, 0.4, 0.6];
        fields.set("color", FieldValue::Color(picked));
        let stored = super::marks_params(&fields)["color"].clone();
        assert_ne!(stored, "#336699", "the color picker's numbers are not those of the working space");
        assert_eq!(ColorForm::Command.shown(&stored), Some(picked));
    });
}
