//! The native menu bar's app side (`menus::native`), tested on every platform with a fake backend:
//! when the app reads the menus again, the Settings pages the Mac layout lists, and the key
//! equivalents the menus hand back.

use std::cell::RefCell;
use std::rc::Rc;

use craft::menu::{Backend, Chord, Dispatch, Event as MenuEvent, Item, MenuBar, MenuRole, NativeMenu, Node, mac_layout};
use egui::{Event, Pos2, Rect, vec2};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::prefscmds::PREF_CATEGORIES;

use crate::{VectorcraftApp, menus};

include!("../tests/support/tests/nativemenu.rs");

/// Settings ▸ lists the Preferences dialog's own pages, General… with ⌘K, and each opens the
/// dialog on its page.
#[test]
fn settings_lists_every_preferences_page() {
    let mut m = Mac::new(true);
    let layout = mac_layout(&m.app.menus.bar, &menus::native::options());
    let app_menu = layout.bar.menus.iter().find(|menu| menu.role == MenuRole::App).expect("the app menu");
    let settings = app_menu
        .children
        .iter()
        .find_map(|n| match n {
            Node::Submenu { label, children, .. } if label == "Settings" => Some(children),
            _ => None,
        })
        .expect("the Settings submenu");
    let pages: Vec<&Item> = settings.iter().filter_map(|n| if let Node::Item(it) = n { Some(it) } else { None }).collect();
    assert_eq!(pages.len(), PREF_CATEGORIES.len());
    assert_eq!((pages[0].label.as_str(), pages[0].shortcut), ("General…", Some(Chord::parse("Cmd+K").unwrap())));
    assert!(pages[1..].iter().all(|it| it.shortcut.is_none()));
    for (it, page) in pages.iter().zip(PREF_CATEGORIES) {
        assert_eq!(
            (it.command.id.as_str(), &it.command.params, it.label.clone()),
            ("edit.preferences", &json!({"category": page}), format!("{page}…"))
        );
    }
    let units = pages.iter().find(|it| it.command.params["category"] == "Units").expect("the Units page").command.clone();
    m.fake.report(MenuEvent::Click(units));
    m.frame(vec![]);
    assert!(crate::prefs_dialog::is_open(&m.app), "a page opens the dialog, not a parameter form");
    assert_eq!(crate::prefs_dialog::page(&m.app), Some("Units"));
}

#[test]
fn native_help_and_app_menus_keep_community_routes_on_home() {
    let mut m = Mac::new(true);
    m.app.run("app.home", json!({})).unwrap();
    m.frame(vec![]);
    assert!(menus::home_showing(&m.app));
    let layout = mac_layout(&m.app.menus.bar, &menus::native::options());
    let help = layout.bar.menus.iter().find(|menu| menu.role == MenuRole::Help).expect("the Help menu");
    for id in ["help.discord", "help.website", "help.appPage", "help.github"] {
        assert!(help.children.iter().any(|row| matches!(row, Node::Item(item) if item.command.id == id)), "{id} is in Help");
    }
    let app = layout.bar.menus.iter().find(|menu| menu.role == MenuRole::App).expect("the app menu");
    assert!(app.children.iter().any(|row| matches!(row, Node::Item(item) if item.command.id == "help.about")));
}

/// While the window shows only an error, Clear in the menu bar leaves the document as it is and Close asks about its
/// changes.
#[test]
fn a_stopped_window_takes_only_the_native_clicks_that_save_or_close() {
    let mut m = Mac::new(true);
    m.app.stop_window("the window failed");
    let selected = |m: &Mac| m.app.session.active().unwrap().selection.objects.len();
    assert_eq!(selected(&m), 1, "the rectangle is selected");
    m.fake.report(MenuEvent::Click("edit.clear".into()));
    m.frame(vec![]);
    m.frame(vec![]);
    assert_eq!(selected(&m), 1, "Clear did not run");
    m.fake.report(MenuEvent::Click("file.close".into()));
    m.frame(vec![]);
    m.frame(vec![]);
    let dialogs = m.app.dialogs().expect("the window has a dialog host");
    assert!(dialogs.with(|host| host.is_open::<craft::ui::dialog::HostedUnsavedChangesDialog>()), "Close asks about the changes");
}

/// The default shortcut of command `id`, as the shortcut editor lists it.
fn default_chord(id: &str) -> Option<Chord> {
    crate::shortcut_editor::default_command_shortcut(id).and_then(crate::keymap::stored::parse_vc)
}

/// The Settings › General… item of `bar`.
fn general(bar: &MenuBar) -> &Item {
    let page = PREF_CATEGORIES[0];
    bar.items().into_iter().find(|it| it.command.id == "edit.preferences" && it.command.params["category"] == page).expect("Settings › General…")
}

/// The menu bar hands every item its command's shortcut, so Save, Open, Undo and Group show their keys and AppKit
/// takes them as key equivalents.
#[test]
fn native_items_carry_their_commands_shortcuts() {
    let m = Mac::new(true);
    let bar = m.fake.last();
    for id in ["file.save", "file.open", "edit.undo", "object.group"] {
        let chord = default_chord(id);
        assert!(chord.is_some(), "{id} has a default shortcut");
        assert_eq!(find(&bar, id).shortcut, chord, "{id}");
    }
}

/// A command bound to another key shows that key in the menu bar, and its old key is no longer the item's.
#[test]
fn a_rebound_command_shows_its_new_key_in_the_menu_bar() {
    let mut m = Mac::new(true);
    let old = default_chord("object.group");
    m.app.run("shortcuts.set", json!({"id": "object.group", "shortcut": "Cmd+Alt+Shift+F8"})).unwrap();
    m.frame(vec![]);
    m.frame(vec![]);
    let shown = find(&m.fake.last(), "object.group").shortcut;
    assert_eq!(shown, Chord::parse("Cmd+Alt+Shift+F8").ok());
    assert_ne!(shown, old);
}

/// Whether the submenu among `nodes`, at any depth, whose first row runs `command` can be opened.
fn submenu_enabled(nodes: &[Node], command: &str) -> Option<bool> {
    nodes.iter().find_map(|node| match node {
        Node::Submenu { children, enabled, .. } => match children.first() {
            Some(Node::Item(it)) if it.command.id == command => Some(*enabled),
            _ => submenu_enabled(children, command),
        },
        _ => None,
    })
}

/// View › Smart Guides › Construction Guide Angles is dimmed in the menu bar while Construction Guides is off, and
/// View › Smart Guides itself still opens.
#[test]
fn the_construction_guide_angles_submenu_is_dimmed_with_its_rows() {
    let mut m = Mac::new(true);
    let shown = |m: &Mac| {
        let bar = m.fake.last();
        ["view.smartGuides.constructionAngles", "view.smartGuides"]
            .map(|first| bar.menus.iter().find_map(|menu| submenu_enabled(&menu.children, first)).unwrap_or_else(|| panic!("no submenu of {first}")))
    };
    let mut set = |on: bool| {
        m.app.run("prefs.set", json!({"key": "constructionGuides", "value": on})).unwrap();
        m.frame(vec![]);
        m.frame(vec![]);
        shown(&m)
    };
    assert_eq!(set(true), [true, true]);
    assert_eq!(set(false), [false, true]);
    assert_eq!(set(true), [true, true]);
}

/// While the Type tool types, a chord given to one of its own commands is not an item's key equivalent, which AppKit
/// would run in place of the tool's command. The item has the chord again once the typing ends. A double press of the
/// chord counts too: AppKit would run the item on both presses.
#[test]
fn an_item_gives_its_key_to_the_type_tools_command_while_typing() {
    for shortcut in ["Cmd+Shift+O", "Cmd+Shift+O Cmd+Shift+O"] {
        item_gives_its_key_while_typing(shortcut);
    }
}

/// Create Outlines has no key equivalent while the Type tool types when `shortcut`, on its chord, is Step Type Spacing
/// Right's.
fn item_gives_its_key_while_typing(shortcut: &str) {
    let mut m = Mac::new(true);
    let chord = default_chord("type.createOutlines");
    assert!(chord.is_some());
    let mut set = craft::keymap::Overrides::new();
    assert!(set.insert("typeEditor.step_right", vec![shortcut.to_string()]));
    m.app.shortcut_overrides = std::sync::Arc::new(set);
    m.frame(vec![]);
    m.frame(vec![]);
    let shown = |m: &Mac| find(&m.fake.last(), "type.createOutlines").shortcut;
    assert_eq!(shown(&m), chord);
    m.app.run("text.create", json!({"x": 50, "y": 50, "text": "Hi"})).unwrap();
    m.app.select_tool("type");
    m.app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    m.app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    assert!(m.app.session.tool_wants_text());
    m.frame(vec![]);
    assert_eq!(shown(&m), None);
    m.app.select_tool("selection");
    assert!(!m.app.session.tool_wants_text());
    m.frame(vec![]);
    assert_eq!(shown(&m), chord);
}

/// Settings › General… carries Preferences' shortcut as the user set it, not the default one.
#[test]
fn settings_general_follows_a_rebound_preferences() {
    let mut m = Mac::new(true);
    let old = default_chord("edit.preferences");
    assert_eq!(general(&m.fake.last()).shortcut, old);
    m.app.run("shortcuts.set", json!({"id": "edit.preferences", "shortcut": "Cmd+Alt+Shift+F8"})).unwrap();
    m.frame(vec![]);
    m.frame(vec![]);
    let shown = general(&m.fake.last()).shortcut;
    assert_eq!(shown, Chord::parse("Cmd+Alt+Shift+F8").ok());
    assert_ne!(shown, old);
}

/// A font used for the first time is in Type › Recent Fonts at the end of the frame that used it.
#[test]
fn a_font_used_first_is_listed_the_same_frame() {
    let mut m = Mac::new(true);
    m.app.ui.recent_fonts = vec!["Font A".into()];
    m.frame(vec![]);
    let lists = |m: &Mac, id: &str| m.fake.last().items().into_iter().any(|it| it.command.id == id);
    assert_eq!(find(&m.fake.last(), "type.recentFont1").label, "Font A");
    assert!(!lists(&m, "type.recentFont2"));
    // The font is used after the frame's menus were built, and the native menu is brought up to date after it.
    m.app.ui.recent_fonts.insert(0, "Font B".into());
    menus::native::sync(&mut m.app, &m.ctx);
    assert!(lists(&m, "type.recentFont2"), "the new row is listed");
    assert_eq!(find(&m.fake.last(), "type.recentFont1").label, "Font B");
}

/// The font menu previews each font it highlights on the selected type, in one interaction: the
/// menus are read as the preview begins and as it ends, and not for the fonts between.
#[test]
fn the_font_menu_preview_reads_the_menus_when_it_ends() {
    use craft::behavior::Preview;

    use crate::font_menu::{apply_preview, end_previews};
    let owner = egui::Id::unique("font-menu-preview-test");
    // The app reads the menus after each step as at the end of a frame.
    let read = |m: &mut Mac, step: &dyn Fn(&mut VectorcraftApp)| {
        let synced = m.fake.synced();
        step(&mut m.app);
        menus::native::sync(&mut m.app, &m.ctx);
        m.fake.synced() - synced
    };
    let (_m, read) = undisturbed(|m| {
        m.app.run("select.none", json!({})).unwrap();
        m.app.run("text.create", json!({"x": 50, "y": 50, "text": "Hi"})).unwrap();
        m.frame(vec![]);
        let shows = |font: &'static str| move |app: &mut VectorcraftApp| apply_preview(app, owner, Preview::Shows(font.into()), None);
        assert_eq!(read(m, &shows("Source Serif 4")), 1, "the menus were read as the preview began");
        let between = read(m, &shows("Source Sans 3")) + read(m, &shows("Inter"));
        let ended = read(m, &|app| end_previews(app, &[owner]));
        (between, ended, !m.app.session.in_interaction())
    });
    let (between, ended, done) = read;
    assert_eq!(between, 0, "the menus weren't read for the fonts after the first");
    assert_eq!(ended, 1, "the menus were read as the preview ended");
    assert!(done);
}

/// Moving or resizing a floating panel's window leaves the menus' state as it was, so the menu bar
/// isn't built again at every step of the drag; hiding a panel changes it, as the Window menu's
/// checks follow which panels show.
#[test]
fn moving_a_floating_panel_leaves_the_menus_as_they_are() {
    // The menus' key also hashes the fonts and plug-ins, which tests running alongside change.
    let fonts = vectorcraft_text::FontDb::global();
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(fonts), vectorcraft_plugins::steady::steady_plugins());
    let mut app = app(true);
    crate::panel_docking::place_floating(&mut app, "layers", Pos2::new(100.0, 100.0), 240.0).unwrap();
    let floated = menus::model::state_key(&app, None);
    crate::panel_docking::place_floating(&mut app, "layers", Pos2::new(160.0, 130.0), 260.0).unwrap();
    assert_eq!(menus::model::state_key(&app, None), floated, "moved and resized");
    crate::toolbar::set_shown(&mut app, false);
    assert_ne!(menus::model::state_key(&app, None), floated, "the toolbar hidden");
}

/// A backend whose host can come and go, as a Linux desktop's menu widget does.
struct HostedFake(Rc<std::cell::Cell<bool>>);

impl Backend for HostedFake {
    fn sync(&mut self, _: &MenuBar) {}
    fn drain(&mut self) -> Vec<MenuEvent> {
        Vec::new()
    }
    fn hosted(&self) -> bool {
        self.0.get()
    }
    fn attach(&mut self, _dispatch: Dispatch) {}
}

/// Without a confirmed host the in-window bar stays and `ui.inspect` reports no native menu bar; it
/// hides while a host shows the menus and comes back when the host leaves.
#[test]
fn the_native_menu_bar_is_reported_only_while_a_host_shows_it() {
    let hosted = Rc::new(std::cell::Cell::new(false));
    let mut app = app(false);
    app.services.native_menu = Some(NativeMenu::new(Box::new(HostedFake(Rc::clone(&hosted)))));
    let ctx = crate::testing::ui_context();
    for (host, expect) in [(false, false), (true, true), (false, false)] {
        hosted.set(host);
        assert_eq!(app.native_menu_hosted(), expect, "host present: {host}");
        assert_eq!(crate::control::inspect(&app, &ctx)["nativeMenuBar"], json!(expect), "host present: {host}");
    }
}

/// At first start the Linux global menu preference is off, and Preferences shows it on Linux only.
#[test]
fn the_linux_global_menu_preference_is_off_at_first_start_and_linux_only() {
    let mut app = app(false);
    assert!(!app.session.prefs.linux_global_menu);
    crate::prefs_dialog::open(&mut app, Some("User Interface"));
    let fields = crate::prefs_dialog::fields(&app).expect("User Interface preferences fields");
    assert_eq!(fields["linuxGlobalMenu"], json!(false));
    let shown = crate::prefs_dialog::switches().any(|(spec, _, _)| spec.key == "linuxGlobalMenu");
    assert_eq!(shown, cfg!(target_os = "linux"));
}

/// Syncing a fake Linux backend lays out VectorCraft's menus with `Target::Linux`: no application
/// menu, Quit last in File, and Preferences in Edit.
#[test]
fn linux_native_menu_syncs_desktop_layout_with_quit_in_file_and_preferences_in_edit() {
    struct LinuxFake(Rc<RefCell<Option<MenuBar>>>);
    impl Backend for LinuxFake {
        fn sync(&mut self, bar: &MenuBar) {
            *self.0.borrow_mut() = Some(bar.clone());
        }
        fn drain(&mut self) -> Vec<MenuEvent> {
            Vec::new()
        }
        fn platform(&self) -> craft::keymap::Platform {
            craft::keymap::Platform::Linux
        }
        fn attach(&mut self, _dispatch: Dispatch) {}
    }

    let synced = Rc::new(RefCell::new(None));
    let mut app = app(false);
    app.services.native_menu = Some(NativeMenu::new(Box::new(LinuxFake(Rc::clone(&synced)))));
    let ctx = crate::testing::ui_context();
    menus::native::sync(&mut app, &ctx);

    let bar = synced.borrow().clone().expect("Linux backend synced a menu bar");
    assert!(bar.menus.iter().all(|menu| menu.role != MenuRole::App), "Linux layout has no application menu");

    let file = bar.menus.iter().find(|menu| menu.role == MenuRole::File).expect("File menu");
    let last_file_item = file
        .children
        .iter()
        .rev()
        .find_map(|node| match node {
            Node::Item(it) => Some(it),
            _ => None,
        })
        .expect("last File item");
    assert_eq!(last_file_item.command.id.as_str(), "app.quit");
    assert_eq!(last_file_item.role, Some(craft::menu::ItemRole::Quit));
    assert_eq!(last_file_item.english.as_deref(), Some("Quit"));

    let edit = bar.menus.iter().find(|menu| menu.role == MenuRole::Edit).expect("Edit menu");
    let prefs_item = edit
        .children
        .iter()
        .find_map(|node| match node {
            Node::Item(it) if it.role == Some(craft::menu::ItemRole::Settings) => Some(it),
            _ => None,
        })
        .expect("Preferences item in Edit");
    assert_eq!(prefs_item.command.id.as_str(), "edit.preferences");
}
