use serde_json::Value;
use vectorcraft_engine::Session;

use super::*;
use crate::tests::picks::{Picker, answer_dialog, open_dialogs, scripted};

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

#[test]
fn the_save_dialog_writes_swatch_exchange_files() {
    let written = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let w = written.clone();
    let services = crate::Services {
        write: Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let picker = scripted(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("ui.saveSwatchLibrary", json!({})).unwrap();
    confirm_save(&mut app, &[("format", json!("ase")), ("name", json!("Brand Kit"))]);
    save_to_tmp(&mut app, &picker);
    let (path, bytes) = written.borrow()[0].clone();
    assert_eq!(path, "/tmp/Brand Kit.ase", "the save panel suggests the name");
    let lib = vectorcraft_color::palette_io::read_bytes(&bytes, "x").unwrap();
    let solid = app.session.doc().unwrap().doc.swatches_iter().filter(|w| w.paint.color().is_some()).count();
    assert_eq!(lib.len(), solid, "every solid color of the document");
    // The web downloads the file under that name.
    let downloads = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let dl = downloads.clone();
    let services = crate::Services {
        download: Some(Box::new(move |name: &str, _: &[u8]| {
            dl.borrow_mut().push(name.to_string());
            Ok(())
        })),
        ..Default::default()
    };
    let mut web = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    web.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    web.run("ui.saveSwatchLibrary", json!({})).unwrap();
    confirm_save(&mut web, &[("format", json!("ase")), ("name", json!(" Brand: Kit. "))]);
    assert_eq!(*downloads.borrow(), ["Brand- Kit.ase"], "the name made safe as a file name, as for User Defined");
}
