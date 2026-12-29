use vectorcraft_engine::Session;

use super::*;

include!("../../../../ui-egui/src/tests/support/panels/library_panel/tests.rs");

#[test]
fn the_swatch_libraries_footer_button_uses_the_interface_language() {
    use craft::ui::testing::Fixture;

    for (locale, label) in [("en", "Swatch Libraries Menu"), ("de", "Menü „Farbfeldbibliotheken“"), ("ja", "スウォッチライブラリメニュー")]
    {
        let mut app = app();
        app.session.prefs.interface_language = locale.into();
        crate::i18n::set_current(app.ui_language());
        let mut fixture = Fixture::new(move |ui| crate::panels::swatches::show(&mut app, ui));
        fixture.settle();
        assert!(fixture.by_label(label).is_some(), "missing {locale} Swatch Libraries button name: {label}");
        assert_eq!(fixture.by_label("Swatch Libraries Menu").is_some(), locale == "en", "only English shows the English name, in {locale}");
    }
}
