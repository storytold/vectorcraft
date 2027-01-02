//! Added Fonts… through the dialog host, over a store that only lists and removes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use craft::ui::contract::Role;

use super::*;
use crate::Services;
use crate::kept_fonts::{Answer, KeptFontStore};
use crate::testing::panel_harness::Panel;

/// The fonts of the store. None can be read, so the tests register no font.
#[derive(Default)]
struct Listed {
    fonts: RefCell<Vec<KeptFont>>,
    /// The browser refuses the list.
    refuses: Cell<bool>,
    /// The browser refuses to remove a font.
    refuses_removal: Cell<bool>,
}

impl Listed {
    fn names(&self) -> Vec<String> {
        self.fonts.borrow().iter().map(|font| font.name.clone()).collect()
    }
}

impl KeptFontStore for Listed {
    fn list(&self, done: Answer<Vec<KeptFont>>) {
        done(if self.refuses.get() { Err("no storage".into()) } else { Ok(self.fonts.borrow().clone()) });
    }

    fn read(&self, _: &KeptFont, done: Answer<Option<Vec<u8>>>) {
        done(Ok(None));
    }

    fn write(&self, _: &KeptFont, _: &[u8], done: Answer<()>) {
        done(Err("read only".into()));
    }

    fn remove(&self, digest: &str, done: Answer<()>) {
        if self.refuses_removal.get() {
            return done(Err("read only".into()));
        }
        self.fonts.borrow_mut().retain(|font| font.digest != digest);
        done(Ok(()));
    }

    fn clear(&self, done: Answer<()>) {
        self.fonts.borrow_mut().clear();
        done(Ok(()));
    }

    fn discard_damaged(&self, _: &KeptFont, done: Answer<()>) {
        done(Ok(()));
    }
}

/// A font whose digest is its name.
fn font(name: &str) -> KeptFont {
    KeptFont { digest: name.into(), name: name.into(), size: 2048 }
}

/// The dialog open in the web app, over a store with the fonts `names`.
fn opened(names: &[&str]) -> (Panel, Rc<Listed>) {
    let store = Rc::new(Listed { fonts: RefCell::new(names.iter().map(|name| font(name)).collect()), ..Default::default() });
    let services = Services { download: Some(Box::new(|_, _| Ok(()))), kept_fonts: Some(Rc::clone(&store) as _), ..Default::default() };
    let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    let mut panel = Panel::new(app, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        crate::dialogs::host::pump(app, ui.ctx());
    });
    assert_eq!(panel.app().run(COMMAND, json!({})).unwrap(), Value::Null);
    settle(&mut panel);
    (panel, store)
}

fn settle(panel: &mut Panel) {
    for _ in 0..6 {
        panel.advance(0.1);
        panel.frame();
    }
}

fn fields(panel: &Panel) -> Value {
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.get::<AddedFonts>().unwrap().json_fields().unwrap())
}

#[test]
fn the_selected_font_is_removed_and_then_all_of_them() {
    let (mut panel, store) = opened(&["c.ttc", "a.ttf", "b.otf"]);
    let shown = fields(&panel);
    assert_eq!((&shown["selected"], &shown["state"]), (&Value::Null, &json!("ready")));
    assert_eq!(shown["fonts"][0], json!({"id": "a.ttf", "name": "a.ttf", "size": 2048}), "listed by name");

    panel.click("b.otf");
    settle(&mut panel);
    assert_eq!(fields(&panel)["selected"], "b.otf");
    panel.click_role("Remove", Role::BUTTON);
    settle(&mut panel);
    assert_eq!(store.names(), ["c.ttc", "a.ttf"]);
    assert_eq!(fields(&panel)["selected"], "c.ttc", "the font in its place is selected");

    // Another tab keeps a font that this list does not show.
    store.fonts.borrow_mut().push(font("d.ttf"));
    panel.click_role("Remove All", Role::BUTTON);
    settle(&mut panel);
    assert!(store.names().is_empty(), "{:?}", store.names());
    assert!(panel.shows(tl!("No fonts are kept in this browser.")));
}

#[test]
fn the_list_takes_only_the_id_of_a_listed_font() {
    let (panel, _) = opened(&["a.ttf"]);
    let dialogs = panel.app().dialogs().unwrap();
    let set = |field: &str, value: Value| dialogs.with(|host| host.get_mut::<AddedFonts>().unwrap().set_json_field(panel.ctx(), field, value));
    assert!(set("selected", json!("gone.ttf")).is_err());
    assert!(set("fonts", json!([])).is_err());
    assert_eq!(set("selected", json!("a.ttf")), Ok(()));
    assert_eq!(fields(&panel)["selected"], "a.ttf");
}

#[test]
fn the_dialog_announces_changed_lists_and_failures_once() {
    let (mut panel, store) = opened(&["a.ttf"]);
    panel.take_said();

    store.fonts.borrow_mut().push(font("b.ttf"));
    kept_fonts::refresh(&mut panel.app());
    settle(&mut panel);
    let said = panel.take_said();
    assert!(matches!(said.as_slice(), [message] if message.contains("browser: 2")), "{said:?}");

    kept_fonts::refresh(&mut panel.app());
    settle(&mut panel);
    assert!(panel.take_said().is_empty());

    store.fonts.borrow_mut().clear();
    kept_fonts::refresh(&mut panel.app());
    settle(&mut panel);
    assert_eq!(panel.take_said(), ["No fonts are kept in this browser."]);

    store.refuses.set(true);
    kept_fonts::refresh(&mut panel.app());
    settle(&mut panel);
    assert_eq!(panel.take_said(), ["no storage"]);

    kept_fonts::refresh(&mut panel.app());
    settle(&mut panel);
    assert!(panel.take_said().is_empty());
}

#[test]
fn the_command_removes_fonts_without_the_dialog() {
    let ids = ["a", "b", "c"].map(|digit| digit.repeat(64));
    let store = Rc::new(Listed { fonts: RefCell::new(ids.iter().map(|id| font(id)).collect()), ..Default::default() });
    let services = Services { download: Some(Box::new(|_, _| Ok(()))), kept_fonts: Some(Rc::clone(&store) as _), ..Default::default() };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    for params in [json!({"remove": "a.ttf"}), json!({"remove": null}), json!({"removed": "all"})] {
        assert!(app.run_as_request(COMMAND, params.clone()).is_err(), "{params}");
    }
    assert_eq!(store.names(), ids, "a refused call removes no font");
    let removing = "Removing fonts from this browser…";
    let removed = "Fonts removed from this browser.";
    for (target, refuses, status, remaining) in [
        (ids[1].as_str(), true, "The fonts were not removed from this browser: read only", ids.to_vec()),
        (ids[1].as_str(), false, removed, vec![ids[0].clone(), ids[2].clone()]),
        ("all", false, removed, Vec::new()),
    ] {
        store.refuses_removal.set(refuses);
        let reply = app.run(COMMAND, json!({"remove": target})).unwrap();
        assert_eq!(reply, json!({"background": true, "status": removing}));
        assert_eq!(app.ui.status, removing);
        for _ in 0..3 {
            crate::dialogs::host::pump(&mut app, &ctx);
        }
        assert_eq!(app.ui.status, status);
        assert_eq!(store.names(), remaining);
    }
}

#[test]
fn a_list_the_browser_refuses_is_not_an_empty_one() {
    let (mut panel, store) = opened(&["a.ttf"]);
    store.refuses.set(true);
    panel.app().run(COMMAND, json!({})).unwrap();
    settle(&mut panel);
    let shown = fields(&panel);
    assert_eq!((&shown["state"], &shown["error"]), (&json!("failed"), &json!("no storage")));
    assert!(!panel.shows(tl!("No fonts are kept in this browser.")));
}

#[test]
fn the_desktop_app_has_no_added_fonts() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Services::default());
    assert!(!crate::menus::enabled(&app, COMMAND));
    assert_eq!(app.run(COMMAND, json!({})), Err(tl!("Added fonts are kept in the web app.").to_string()));
}
