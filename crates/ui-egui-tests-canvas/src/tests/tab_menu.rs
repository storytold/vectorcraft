//! The context menu of a document tab. Its rows act on the tab it was opened on, whichever document is in front, and keep
//! to the document and the window of that tab while other tabs close.

use std::cell::RefCell;
use std::rc::Rc;

use craft::ui::contract::Role;
use egui::{Event, Key, Modifiers, PointerButton, Ui, vec2};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::tests::panel_harness::Panel;
use crate::{VectorcraftApp, chrome, doc_windows};

const CLOSE: &str = "Close";
const OTHERS: &str = "Close Others";
const RIGHT: &str = "Close to the Right";
const CLOSE_ALL: &str = "Close All";
const FLOAT: &str = "Move to New Window";
const DOCK: &str = "Consolidate All to Here";
const REVEAL: &str = "Show in Folder";

/// The rows of the menu on a tab of the main window, from the top.
const ROWS: [&str; 9] = [CLOSE, OTHERS, RIGHT, CLOSE_ALL, FLOAT, DOCK, REVEAL, "New Document", "Open Document"];

/// The paths a file manager was asked to show.
type Shown = Rc<RefCell<Vec<String>>>;

/// What a case does to the app before the menu opens.
type Change = fn(&mut VectorcraftApp);

fn document(app: &mut VectorcraftApp, name: &str) {
    app.run("file.new", json!({"width": 200, "height": 200, "name": name})).unwrap();
}

/// The documents Alpha, Bravo, Charlie and Delta, the last one in front. Bravo has a file, and the file manager notes the
/// paths it is asked to show.
fn four() -> (VectorcraftApp, Shown) {
    let shown = Shown::default();
    let noted = Rc::clone(&shown);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.services.reveal = Some(Box::new(move |path: &str| {
        noted.borrow_mut().push(path.to_owned());
        Ok(())
    }));
    for name in ["Alpha", "Bravo", "Charlie", "Delta"] {
        document(&mut app, name);
        if name == "Bravo" {
            app.session.doc_mut().unwrap().path = Some("/art/Bravo.vectorcraft".into());
        }
    }
    (app, shown)
}

/// A window of 1200 by 800 points that `draw` draws `app` in.
fn window(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Panel {
    let mut p = Panel::new(app, draw);
    p.room(vec2(1200.0, 800.0));
    p.frame();
    p.frame();
    p
}

/// The document area with its tabs, and the floating document windows.
fn documents(app: &mut VectorcraftApp, ui: &mut Ui) {
    app.canvas_area(ui);
    doc_windows::show(app, ui);
}

/// The whole name of the tab whose name starts with `name`: that of the current document goes on with its zoom and mode.
fn tab(p: &Panel, name: &str) -> String {
    let found = p.names().into_iter().find(|tab| tab.starts_with(name) && p.shows_role(tab, Role::TAB));
    found.unwrap_or_else(|| panic!("no tab {name:?} in {:?}", p.names()))
}

/// Opens the menu of the tab whose name starts with `name`, with the secondary button.
fn menu_on(p: &mut Panel, name: &str) {
    let tab = tab(p, name);
    p.secondary_click_role(&tab, Role::TAB);
}

/// Those of `rows` that are dimmed in the open menu.
fn dimmed(p: &Panel, rows: [&'static str; 9]) -> Vec<&'static str> {
    rows.into_iter().filter(|row| !p.menu_item_enabled(row)).collect()
}

/// The first letters of the open documents' names, in tab order, and that of the document in front.
fn open_and_front(p: &Panel) -> (String, Option<char>) {
    let app = p.app();
    let open = app.session.documents().iter().filter_map(|d| d.title().chars().next()).collect();
    (open, app.session.active().and_then(|d| d.title().chars().next()))
}

/// Each row acts on the tab the menu was opened on while another document is in front, and on the Home screen, where no
/// tab is the current one.
#[test]
fn the_rows_act_on_the_tab_the_menu_was_opened_on() {
    for home in [false, true] {
        for (row, open, front) in [
            (CLOSE, "ACD", Some('D')),
            (OTHERS, "B", Some('B')),
            (RIGHT, "AB", Some('B')),
            (CLOSE_ALL, "", None),
            (FLOAT, "ABCD", Some('B')),
            (REVEAL, "ABCD", Some('D')),
        ] {
            let case = format!("{row}, on the Home screen: {home}");
            let (mut app, shown) = four();
            if home {
                app.run("app.home", json!({})).unwrap();
            }
            let mut p = window(app, chrome::doc_tabs);
            menu_on(&mut p, "Bravo");
            p.click_menu_item(row);
            assert_eq!(open_and_front(&p), (open.to_owned(), front), "{case}");
            assert_eq!(p.app().ui.floating.len(), usize::from(row == FLOAT), "{case}");
            let paths: &[&str] = if row == REVEAL { &["/art/Bravo.vectorcraft"] } else { &[] };
            assert_eq!(*shown.borrow(), paths, "{case}");
        }
    }
}

/// The rows stand in one order, and those that have nothing to do for the tab are dimmed.
#[test]
fn rows_that_have_nothing_to_do_are_dimmed() {
    let cases: [(&str, Change, &str, &[&str]); _] = [
        ("a tab between others", |_| {}, "Bravo", &[DOCK]),
        ("a document without a file", |_| {}, "Alpha", &[DOCK, REVEAL]),
        ("the last tab", |_| {}, "Delta", &[RIGHT, DOCK, REVEAL]),
        ("no file manager", |app| app.services.reveal = None, "Bravo", &[DOCK, REVEAL]),
        ("one tab", |app| drop(app.run("file.closeOthers", json!({"index": 1})).unwrap()), "Bravo", &[OTHERS, RIGHT, DOCK]),
        ("a floating window", |app| drop(app.run("window.arrange.floatInWindow", json!({"index": 2})).unwrap()), "Bravo", &[]),
    ];
    for (case, change, name, off) in cases {
        let (mut app, _) = four();
        change(&mut app);
        let mut p = window(app, chrome::doc_tabs);
        menu_on(&mut p, name);
        assert!(ROWS.map(|row| p.menu_item_center(row).y).is_sorted(), "{case}");
        assert_eq!(dimmed(&p, ROWS), off, "{case}");
        if off.is_empty() {
            p.click_menu_item(DOCK);
            assert!(p.app().ui.floating.is_empty(), "{case}");
        }
    }
}

/// The menu keeps to the document of its tab while another one closes under it, and the rows for its tab are dimmed once
/// that has closed.
#[test]
fn an_open_menu_keeps_to_its_document_while_tabs_close() {
    let mut p = window(four().0, chrome::doc_tabs);
    menu_on(&mut p, "Charlie");
    p.app().run("file.close", json!({"index": 0})).unwrap();
    p.frame();
    p.click_menu_item(CLOSE);
    assert_eq!(open_and_front(&p), ("BD".to_owned(), Some('D')));

    let mut p = window(four().0, chrome::doc_tabs);
    menu_on(&mut p, "Bravo");
    p.app().run("file.close", json!({"index": 1})).unwrap();
    p.frame();
    assert_eq!(dimmed(&p, ROWS), [CLOSE, OTHERS, RIGHT, FLOAT, DOCK, REVEAL]);
    p.click_menu_item(CLOSE_ALL);
    assert_eq!(open_and_front(&p), (String::new(), None));
}

/// Each window of a document has a tab of its own. The menu is for one window, also once another one closes and the
/// numbers in the tabs' names change.
#[test]
fn the_menu_is_for_one_window_of_a_document() {
    let windows = || {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        document(&mut app, "Alpha");
        app.sync_views();
        app.views[0].zoom = 2.0;
        app.run("window.newWindow", json!({})).unwrap();
        // The new window is the one in front.
        app.views[0].zoom = 4.0;
        document(&mut app, "Bravo");
        window(app, chrome::doc_tabs)
    };
    let zooms = |p: &Panel| [1, 2].map(|number| doc_windows::view(&p.app(), (0, number)).map(|view| view.zoom));
    for (tab, row, open, zoom) in [("Alpha:1", CLOSE, "AB", 4.0), ("Alpha:2", OTHERS, "A", 4.0), ("Alpha:1", RIGHT, "A", 2.0)] {
        let mut p = windows();
        assert_eq!(zooms(&p), [Some(2.0), Some(4.0)]);
        menu_on(&mut p, tab);
        p.click_menu_item(row);
        assert_eq!((open_and_front(&p).0.as_str(), zooms(&p)), (open, [Some(zoom), None]), "{row} on {tab}");
    }

    let mut p = windows();
    menu_on(&mut p, "Alpha:2");
    // The tab after the last one is the first one.
    for command in ["window.nextDocument", "file.close"] {
        p.app().run(command, json!({})).unwrap();
    }
    p.frame();
    assert_eq!(zooms(&p), [Some(4.0), None]);
    p.click_menu_item(CLOSE);
    assert_eq!(open_and_front(&p), ("B".to_owned(), Some('B')));
}

/// A secondary click on another tab opens the menu for that one, and one beside the tabs the menu that is for none.
#[test]
fn each_place_of_the_strip_opens_its_own_menu() {
    let mut p = window(four().0, chrome::doc_tabs);
    for name in ["Bravo", "Charlie"] {
        p.key(Key::Escape, Modifiers::NONE);
        p.advance(1.0);
        menu_on(&mut p, name);
    }
    p.click_menu_item(OTHERS);
    assert_eq!(open_and_front(&p), ("C".to_owned(), Some('C')));

    p.advance(1.0);
    p.frame();
    let beside = p.rect_role(&tab(&p, "Charlie"), Role::TAB).right_center() + vec2(60.0, 0.0);
    let button = |pressed| Event::PointerButton { pos: beside, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    for events in [vec![Event::PointerMoved(beside)], vec![button(true)], vec![button(false)], vec![]] {
        p.frame_with(events);
    }
    assert!(p.menu_item_enabled(CLOSE) && !p.shows(OTHERS), "{:?}", p.names());
}

/// Shift+F10, and the Menu key where keyboards have one, open the menu of the focused tab, which need not be the current
/// one.
#[test]
fn the_keys_open_the_menu_of_the_focused_tab() {
    // Keyboards for macOS have no Menu key.
    let count = if cfg!(target_os = "macos") { 1 } else { 2 };
    for (key, mods) in [(Key::F10, Modifiers::SHIFT), (Key::Menu, Modifiers::NONE)].into_iter().take(count) {
        let mut p = window(four().0, chrome::doc_tabs);
        let bravo = tab(&p, "Bravo");
        p.focus_role(&bravo, Role::TAB);
        p.key(key, mods);
        p.click_menu_item(OTHERS);
        assert_eq!(open_and_front(&p), ("B".to_owned(), Some('B')), "{key:?}");
    }
}

/// A screen reader opens the menu of a tab that is not the current one, and the current document stays in front.
#[test]
fn a_screen_reader_opens_the_menu_of_any_tab() {
    let mut p = window(four().0, chrome::doc_tabs);
    let bravo = tab(&p, "Bravo");
    assert!(p.offers_context_menu(&bravo));
    p.show_context_menu(&bravo);
    assert_eq!(open_and_front(&p), ("ABCD".to_owned(), Some('D')));
    p.click_menu_item(OTHERS);
    assert_eq!(open_and_front(&p), ("B".to_owned(), Some('B')));
}

/// In a right-to-left interface the tabs after a tab are on its left, and the row's name says so.
#[test]
fn the_row_for_the_tabs_after_it_names_the_side_they_are_on() {
    let (mut app, _) = four();
    app.session.prefs.ui_direction = "rtl".to_owned();
    let mut p = window(app, chrome::doc_tabs);
    menu_on(&mut p, "Bravo");
    assert!(!p.shows(RIGHT), "{:?}", p.names());
    p.click_menu_item("Close to the Left");
    assert_eq!(open_and_front(&p), ("AB".to_owned(), Some('B')));
}

/// The tab that the strip shows a part of, before the button that lists the hidden ones, has the menu too.
#[test]
fn a_partly_shown_tab_has_the_menu() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let names = ["Alpha", "Bravo", "Charlie", "Delta"];
    for name in names {
        document(&mut app, name);
    }
    app.session.set_active(0);
    let mut p = window(app, chrome::doc_tabs);
    let partly = (5_u8..=40).rev().find_map(|step| {
        p.room(vec2(f32::from(step) * 15.0, 800.0));
        p.frame();
        p.frame();
        names.into_iter().find(|name| p.shows_role(name, Role::BUTTON))
    });
    let partly = partly.unwrap_or_else(|| panic!("no width shows a part of a tab: {:?}", p.names()));
    p.secondary_click_role(partly, Role::BUTTON);
    p.click_menu_item(CLOSE);
    let left: String = names.iter().filter(|name| **name != partly).filter_map(|name| name.chars().next()).collect();
    assert_eq!(open_and_front(&p), (left, Some('A')));
}

/// The tab of a floating document window has the menu too. No tabs are after it, and it is in a window of its own already.
#[test]
fn the_tab_of_a_floating_window_has_the_menu() {
    let mut p = window(four().0, documents);
    p.app().run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    p.app().run("document.activate", json!({"index": 3})).unwrap();
    p.frame();
    p.frame();
    menu_on(&mut p, "Bravo");
    let rows = ROWS.map(|row| if row == DOCK { "Consolidate All into Main Window" } else { row });
    assert_eq!(dimmed(&p, rows), [RIGHT, FLOAT]);
    p.click_menu_item(OTHERS);
    assert_eq!(open_and_front(&p), ("B".to_owned(), Some('B')));
    assert_eq!(p.app().ui.floating.len(), 1);
}
