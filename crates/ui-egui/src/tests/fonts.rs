//! The font menus list the installed fonts without asking for them (#36).

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_text::test_fonts::{multilingual_font, steady_fonts};
use vectorcraft_text::{FontDb, system_font_dirs};

use crate::i18n::{Lang, LangExt as _};
use crate::{VectorcraftApp, menus};

#[test]
fn type_font_menu_lists_every_available_family() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    // The app starts the installed fonts' scan, and until it ends Type › Font lists only the
    // loaded fonts (#5483). The scan changes the generation a moment before it counts as done, so
    // a read in between sees the old list under the new generation: wait for it to end first.
    FontDb::global().family_list();
    app.run("file.new", json!({})).unwrap();
    let fonts = |app: &VectorcraftApp| -> Vec<String> {
        menus::menu_entries(app).into_iter().filter(|e| e.path == ["Type", "Font"]).map(|e| e.label).collect()
    };
    let installed = FontDb::with_font_dirs(system_font_dirs());
    installed.load_system_fonts();
    // A test running alongside can add a font (and the installed fonts' scan can end), and the menu
    // is then built again: judge a run in which the fonts held still.
    for _ in 0..20 {
        let generation = FontDb::global().generation();
        let labels = fonts(&app);
        let listed = FontDb::global().menu_family_list();
        // The menu is built every frame, from a list built once.
        let again = fonts(&app);
        if FontDb::global().generation() != generation {
            continue;
        }
        assert_eq!(labels, *listed);
        let missing: Vec<String> = installed.menu_family_list().iter().filter(|f| !labels.contains(f)).cloned().collect();
        assert!(missing.is_empty(), "installed but not in Type › Font: {missing:?}");
        assert_eq!(again, labels);
        return;
    }
    panic!("the fonts kept changing");
}

/// With Show Font Names in English off, Type › Font labels a family named in several languages in
/// the interface language, and is built again when that language changes.
#[test]
fn type_font_menu_names_a_family_in_the_interface_language() {
    let font = multilingual_font(&[
        (0x0409, 1, "Menu Tongues"),
        (0x0409, 2, "Regular"),
        (0x0409, 6, "MenuTongues-Regular"),
        (0x0411, 1, "項目書体"),
        (0x0804, 1, "菜单字体"),
        (0x0404, 1, "選單字體"),
    ]);
    FontDb::global().add_font(font.expect("the test font builds"));
    let _steady = steady_fonts(FontDb::global());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let label = |app: &VectorcraftApp, code: &str| {
        let lang = Lang::all().find(|l| l.code() == code).expect("an offered language");
        crate::i18n::in_language(lang, || {
            menus::menu_entries(app).into_iter().find(|e| e.path == ["Type", "Font"] && e.params == json!({"font": "Menu Tongues"})).map(|e| e.label)
        })
    };
    assert_eq!(label(&app, "ja").as_deref(), Some("Menu Tongues"), "English names are the default");
    app.session.prefs.font_names_in_english = false;
    for (code, expected) in [("ja", "項目書体"), ("zh-hans", "菜单字体"), ("zh-hant", "選單字體")] {
        assert_eq!(label(&app, code).as_deref(), Some(expected), "{code}");
    }
}
