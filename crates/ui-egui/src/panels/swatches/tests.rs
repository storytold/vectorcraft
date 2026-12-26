use super::*;
use crate::dialogs::swatch_options::KIND;
use crate::tests::panel_harness::Panel;
use crate::tests::picks::{answer_dialog, cancel_dialog, draw_dialogs, open_dialogs};
use craft::keymap::Mods;
use craft::ui::contract::{DropAt, ReorderMove};
use craft::ui::dialog::DialogId;
use egui::{Key, Modifiers, Pos2};
use vectorcraft_color::Color;
use vectorcraft_engine::Session;

mod context_menu;
mod lookups;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

#[test]
fn localized_swatch_labels_and_search_keep_document_names() {
    use crate::i18n::LangExt as _;

    let app = app();
    let index = index_of(&app);
    let previous = crate::i18n::current();
    let japanese = crate::i18n::Lang::from_code("ja").unwrap();
    crate::i18n::set_current(japanese);
    let labels = localized_labels(&groups(&app, &index, Kind::All, ""));
    let translated = groups(&app, &index, Kind::All, "ホワイト");
    let original = groups(&app, &index, Kind::All, "White");
    let custom_group = localized_name("White", true).to_owned();
    let custom_swatch = localized_name("Brights", false).to_owned();
    let arbitrary_name = localized_name("My Studio Ink", false).to_owned();
    crate::i18n::set_current(previous);
    assert_eq!(labels.get(&SwatchKey::Swatch("White".into())).map(String::as_str), Some("ホワイト"));
    assert_eq!(labels.get(&SwatchKey::Group("Brights".into())).map(String::as_str), Some("ビビッド"));
    assert_eq!(custom_group, "White", "a swatch name does not translate a group");
    assert_eq!(custom_swatch, "Brights", "a group name does not translate a swatch");
    assert_eq!(arbitrary_name, "My Studio Ink");
    for groups in [translated, original] {
        assert!(groups.iter().flat_map(|group| &group.entries).any(|entry| entry.name == "White"));
    }
}

/// One frame of the panel at `time` on the app's window context.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) {
    let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(280.0, 700.0)));
    let mut out = ctx.run_ui(egui::RawInput { time: Some(time), screen_rect, ..Default::default() }, |ui| show(app, ui));
    out.textures_delta.clear();
}

/// The app's window context, which its dialog host lives on.
fn context(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().expect("a window context")
}

fn none() -> Mods {
    Mods::default()
}

fn alt() -> Mods {
    Mods { alt: true, ..Default::default() }
}

fn cmd() -> Mods {
    Mods { cmd: true, ..Default::default() }
}

fn cmd_alt() -> Mods {
    Mods { alt: true, cmd: true, ..Default::default() }
}

fn doc(app: &VectorcraftApp) -> Document {
    app.session.doc().unwrap().doc.as_ref().clone()
}

/// The row `name` is: a colour group or a swatch.
fn key_of(app: &VectorcraftApp, name: &str) -> SwatchKey {
    if doc(app).swatch_groups.iter().any(|g| g.name == name) { SwatchKey::Group(name.into()) } else { SwatchKey::Swatch(name.into()) }
}

/// The rows in panel order, as the browser shows every swatch.
fn shown_rows(app: &VectorcraftApp) -> Vec<SwatchKey> {
    shown_keys(&groups(app, &index_of(app), Kind::All, ""))
}

/// Feeds the browser event `event` to the panel's handler.
fn feed(app: &mut VectorcraftApp, event: PresetEvent<SwatchKey>) {
    let shown = shown_rows(app);
    on_event(app, &shown, event);
}

/// The panel's rows `names` selected, as the browser selects them.
fn select_rows(app: &mut VectorcraftApp, names: &[&str]) {
    let keys: Vec<SwatchKey> = names.iter().map(|n| key_of(app, n)).collect();
    app.ui.swatches_panel.state.selection = Selection::new(keys.clone(), keys.last().cloned(), keys.first().cloned());
}

/// A click on swatch `name` with `mods` held, as the panel reports it (`used`, for the background with Alt).
fn clicked(app: &mut VectorcraftApp, name: &str, mods: Mods) {
    super::apply(app, name, mods.alt);
}

/// A double click on swatch `name`.
fn activated(app: &mut VectorcraftApp, name: &str) {
    let key = key_of(app, name);
    feed(app, PresetEvent::activate(key, none()));
}

/// `drag` released onto row `name` with `mods` held.
fn dropped(app: &mut VectorcraftApp, drag: PanelDrag, name: &str, mods: Mods) {
    let (shown, at) = (shown_rows(app), DropAt::Onto(key_of(app, name)));
    dnd::on_dropped(app, &shown, &at, &drag, mods);
}

/// `drag` released on the list below its last row with `mods` held.
fn dropped_below(app: &mut VectorcraftApp, drag: PanelDrag, mods: Mods) {
    let shown = shown_rows(app);
    let at = DropAt::gap(None, shown.len());
    dnd::on_dropped(app, &shown, &at, &drag, mods);
}

/// The drag the row `name` starts in the active document, carrying rows `names`.
fn rows_drag(app: &VectorcraftApp, name: &str, names: &[&str]) -> PanelDrag {
    let start = dnd::DragStart::of(app.session.active().expect("a document"), index_of(app));
    dnd::drag_of(&start, &key_of(app, name), names.iter().map(|n| n.to_string()).collect())
}

#[test]
fn only_unlinked_process_swatches_can_travel_as_canvas_color() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "Global red", "color": "#ff0000", "global": true})).unwrap();
    app.run("swatch.new", json!({"name": "Spot blue", "color": "#0000ff", "spot": true})).unwrap();
    let tint = app.run("swatch.new", json!({"swatch": "Spot blue", "tint": 40})).unwrap();
    let can_travel = |name| {
        let PanelDrag::Paint { rows: Some(rows), .. } = rows_drag(&app, name, &[name]) else { panic!("a swatch row drag") };
        rows.unlinked_process_color
    };
    assert!(can_travel("Red"));
    for name in ["Global red", "Spot blue", tint["name"].as_str().unwrap(), "[None]", "[Registration]"] {
        assert!(!can_travel(name), "{name}");
    }
}

#[test]
fn a_swatch_row_drag_reorders_only_its_source_document() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::{ListDrag, Role};
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    let mut app = app();
    let source = app.session.active().unwrap().uid;
    let before_source = names_of(&app, None);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let destination = app.session.active().unwrap().uid;
    let before_destination = names_of(&app, None);
    app.run("window.previousDocument", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, source);

    let mut panel = Panel::new(app, show);
    let drag_red = |panel: &mut Panel| {
        let red = "Red, #ed1c24";
        let from = panel.rect(red).center();
        let to = panel.rect("Green, #39b54a").center();
        panel.drag_hold_role(red, Role::LIST_ITEM, to - from);
        let grabbed = drag::active::<ListDrag<SwatchKey>>(panel.ctx()).map(|d| d.grabbed.clone());
        assert_eq!(grabbed, Some(SwatchKey::Swatch("Red".into())));
    };
    drag_red(&mut panel);
    panel.key(Key::F6, Modifiers::COMMAND);
    assert_eq!(panel.app().session.active().unwrap().uid, destination);
    panel.release();
    assert_eq!(names_of(&panel.app(), None), before_destination);

    panel.key(Key::F6, Modifiers::COMMAND);
    assert_eq!(panel.app().session.active().unwrap().uid, source);
    assert_eq!(names_of(&panel.app(), None), before_source);
    drag_red(&mut panel);
    panel.release();
    assert_ne!(names_of(&panel.app(), None), before_source);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(names_of(&panel.app(), None), before_source);
}

/// Swatch rows held across File › Revert move nothing in the restored swatches, and drop nothing on New Swatch or
/// Delete Swatch; the same drag started after the revert still moves them.
#[test]
fn a_swatch_row_drag_held_across_file_revert_moves_nothing() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;

    let mut app = app();
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let folder = vectorcraft_testkit::TempDir::new("swatch-rows-revert");
    let path = folder.join("drawing.vectorcraft");
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    app.run("shape.ellipse", json!({"x": 20, "y": 20, "width": 20, "height": 20})).unwrap();
    let stale = rows_drag(&app, "Red", &["Red"]);
    let before = names_of(&app, None);

    let mut panel = Panel::new(app, show);
    let drag_red = |panel: &mut Panel| {
        let red = "Red, #ed1c24";
        let from = panel.rect(red).center();
        let to = panel.rect("Green, #39b54a").center();
        panel.drag_hold_role(red, Role::LIST_ITEM, to - from);
    };
    drag_red(&mut panel);
    assert!(drag::mark(panel.ctx()).is_some(), "the list takes rows of the current contents");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.frame();
    assert!(drag::mark(panel.ctx()).is_none(), "the list refuses rows of the contents File › Revert replaced");
    panel.release();
    assert_eq!(names_of(&panel.app(), None), before, "the stale rows move nothing");

    let restored = doc(&panel.app());
    let undo = undo_steps(&panel.app());
    for target in [dnd::FooterTarget::New, dnd::FooterTarget::Delete] {
        dnd::on_footer_drop(&mut panel.app(), target, &stale);
        assert_eq!(doc(&panel.app()), restored);
        assert_eq!(undo_steps(&panel.app()), undo);
        assert!(!dialog_open(&panel.app(), crate::dialogs::confirm::KIND));
    }

    drag_red(&mut panel);
    panel.release();
    assert_ne!(names_of(&panel.app(), None), before, "a drag started after the revert still moves the rows");
}

#[test]
fn a_foreign_swatch_row_payload_cannot_move_or_replace_local_swatches() {
    let mut app = app();
    let drag = rows_drag(&app, "Red", &["Red"]);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let before = doc(&app);
    let state = app.session.active().unwrap();
    assert!(!dnd::accepts(&drag, state.uid, state.reverts));
    dropped_below(&mut app, drag.clone(), none());
    dropped(&mut app, drag, "Green", alt());
    assert_eq!(doc(&app).swatches, before.swatches);
}

#[test]
fn the_footer_menu_buttons_report_that_they_open_a_menu() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::PopupKind;

    let panel = Panel::new(app(), show);
    for name in [SwatchLibraries::MENU, "Show Swatch Kinds"] {
        assert_eq!(panel.popup_kind(name), Some(PopupKind::Menu), "{name}");
    }
    for name in ["Delete Swatch", "New Swatch", "New Color Group"] {
        assert_eq!(panel.popup_kind(name), None, "{name}");
    }
}

/// Every footer action is announced as a button named by its label. Swatch Libraries and Show Swatch Kinds also
/// announce a pressed state that follows the panel: Show Swatch Kinds is pressed while a kind other than All shows, and
/// Swatch Libraries while a swatch library panel is open. The other actions announce no pressed state.
#[test]
fn the_footer_buttons_are_buttons_and_only_the_stateful_ones_announce_pressed() {
    use crate::tests::panel_harness::Panel;
    use craft::behavior::Mixed;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut panel = Panel::new(app(), show);
    for name in [SwatchLibraries::MENU, "Show Swatch Kinds", "Swatch Options", "Delete Swatch", "New Swatch", "New Color Group"] {
        assert!(panel.shows_role(name, Role::BUTTON), "{name} is a button");
    }
    for name in ["Swatch Options", "Delete Swatch", "New Swatch", "New Color Group"] {
        assert_eq!(panel.toggled(name), None, "{name} announces no pressed state");
    }
    assert_eq!(panel.toggled("Show Swatch Kinds"), Some(Mixed::Same(false)), "every kind shows");
    assert_eq!(panel.toggled(SwatchLibraries::MENU), Some(Mixed::Same(false)), "no library is open");

    // Space on the focused footer button opens its menu; the footer sits below the harness's room.
    let pick = |panel: &mut Panel, kind: &str| {
        panel.focus("Show Swatch Kinds");
        panel.key(Key::Space, Modifiers::NONE);
        panel.frame();
        panel.click_role(kind, Role::MENU_ITEM_RADIO);
        panel.frame();
    };
    pick(&mut panel, "Show Color Swatches");
    assert_eq!(panel.app().ui.swatches_panel.kind, Kind::Color);
    assert_eq!(panel.toggled("Show Swatch Kinds"), Some(Mixed::Same(true)), "a kind filter is on");
    pick(&mut panel, "Show All Swatches");
    assert_eq!(panel.app().ui.swatches_panel.kind, Kind::All);
    assert_eq!(panel.toggled("Show Swatch Kinds"), Some(Mixed::Same(false)), "the filter is off again");

    let id = library_panel::tests::menu_library_ids::<SwatchLibraries>(&panel.app()).into_iter().next().expect("a swatch library");
    panel.app().run("window.swatchLibrary", json!({"library": id})).unwrap();
    panel.frame();
    assert_eq!(panel.toggled(SwatchLibraries::MENU), Some(Mixed::Same(true)), "a library panel is open");
}

/// The footer reads the panel's selection while the browser holds the panel's model: with one swatch selected, Swatch
/// Options and Delete Swatch are enabled.
#[test]
fn the_footer_acts_on_the_panels_selection() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    select_rows(&mut app, &["Red"]);
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert_eq!(selected(&panel.app()), vec!["Red".to_string()]);
    for name in ["Swatch Options", "Delete Swatch"] {
        assert!(panel.enabled(name), "{name}");
    }
}

/// A click on a color group's folder row selects the group and leaves every swatch in view, the group's own and the
/// rest. Delete Swatch in the footer then asks first, and OK deletes the group with its swatches in one undo step that
/// Undo takes back.
#[test]
fn a_click_on_a_color_group_header_selects_it_for_delete_swatch() {
    use crate::tests::panel_harness::Panel;

    let key = crate::dialogs::confirm::KIND;
    let mut panel = Panel::new(app(), show);
    panel.click("Brights, 5 presets");
    assert_eq!(selected(&panel.app()), ["Brights"], "the header selects its group");
    assert!(panel.shows("Bright Red, #ff1d25"), "the group's swatches stay in view");
    assert!(panel.shows("Red, #ed1c24") && !panel.shows("Back"), "the click opens no folder: the other swatches stay in view");
    assert!(panel.enabled("Delete Swatch"));
    let before = doc(&panel.app());
    let undo = undo_steps(&panel.app());
    panel.click("Delete Swatch");
    assert!(dialog_open(&panel.app(), key), "Delete Swatch asks first");
    assert_eq!(doc(&panel.app()).swatch_groups, before.swatch_groups, "nothing is deleted before OK");
    confirm(&mut panel.app(), key);
    let d = doc(&panel.app());
    assert!(d.swatch_groups.iter().all(|g| g.name != "Brights"), "the group is deleted");
    assert!(d.swatch("Bright Red").is_none(), "with its swatches");
    assert_eq!(undo_steps(&panel.app()), undo + 1, "in one undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    let d = doc(&panel.app());
    assert_eq!((d.swatch_groups, d.swatches), (before.swatch_groups, before.swatches), "Undo restores the group and its swatches");
}

/// By default the swatches of two color groups and the ungrouped swatches show together in grid and list views, and
/// a swatch of each group can be picked without opening anything.
#[test]
fn every_color_group_shows_its_swatches_at_once_by_default() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;

    for view in [View::MediumThumb, View::SmallList] {
        let mut app = app();
        app.ui.swatches_view = view;
        app.run("swatch.newGroup", json!({"name": "Second"})).unwrap();
        app.run("swatch.new", json!({"name": "Second Cyan", "color": "#00ffff", "group": "Second"})).unwrap();
        app.run("swatch.new", json!({"name": "Navy", "color": "#000080", "group": "Second"})).unwrap();
        let mut panel = Panel::new(app, show);
        for row in ["Red, #ed1c24", "Brights, 5 presets", "Bright Red, #ff1d25", "Second, 2 presets", "Second Cyan, #00ffff"] {
            assert!(panel.shows(row), "{view:?}: {row} is in view");
        }
        panel.click("Bright Red, #ff1d25");
        panel.click_with("Second Cyan, #00ffff", Modifiers::COMMAND);
        assert_eq!(selected(&panel.app()), ["Bright Red", "Second Cyan"], "{view:?}: swatches of two groups are picked together");
        assert!(!panel.shows("Back"), "{view:?}");
    }
}

#[test]
fn a_swatch_folder_opens_on_click_or_enter_and_back_restores_the_root() {
    use crate::tests::panel_harness::Panel;
    use egui::{Key, Modifiers};

    for view in [View::MediumThumb, View::SmallList] {
        let mut app = app();
        app.session.prefs.swatch_group_folders = true;
        app.ui.swatches_view = view;
        let before = undo_steps(&app);
        let mut panel = Panel::new(app, show);
        assert!(panel.shows("Red, #ed1c24") && !panel.shows("Bright Red, #ff1d25"));
        if view == View::MediumThumb {
            panel.click("Brights, 5 presets");
        } else {
            panel.focus("Brights, 5 presets");
            panel.key(Key::Enter, Modifiers::NONE);
        }
        assert!(panel.shows("Bright Red, #ff1d25") && !panel.shows("Red, #ed1c24"));
        assert!(panel.focused("Back"), "{view:?}: Back takes keyboard focus");
        panel.key(Key::Space, Modifiers::NONE);
        assert!(panel.shows("Red, #ed1c24") && !panel.shows("Bright Red, #ff1d25"));
        assert!(panel.shows("Brights, 5 presets"), "the root folder is available again");
        assert_eq!(undo_steps(&panel.app()), before, "navigation leaves the document unchanged");
    }
}

/// Small, Medium and Large Thumbnail View draw the swatches at three sizes, each smaller than the next, when the
/// open panel switches between them, and switching back to Small draws the small size again.
#[test]
fn the_three_thumbnail_views_draw_three_swatch_sizes() {
    use crate::tests::panel_harness::Panel;

    let mut panel = Panel::new(app(), show);
    let mut width = |view: View| {
        panel.app().ui.swatches_view = view;
        panel.frame();
        panel.rect("Red, #ed1c24").width()
    };
    let (small, medium, large) = (width(View::SmallThumb), width(View::MediumThumb), width(View::LargeThumb));
    assert!(small < medium, "Small Thumbnail View draws smaller swatches than Medium ({small} and {medium})");
    assert!(medium < large, "Medium Thumbnail View draws smaller swatches than Large ({medium} and {large})");
    assert_eq!(width(View::SmallThumb), small, "switching back to Small Thumbnail View draws the small size again");
}

#[test]
fn a_parked_swatch_popover_follows_rename_and_leaves_a_removed_group() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.session.prefs.swatch_group_folders = true;
    let mut panel = Panel::new(app, |app, ui| super::super::popup_view::show(app, ui, popover));
    panel.click("Brights, 5 presets");
    assert!(panel.shows("Bright Red, #ff1d25"));
    panel.app().run("swatch.renameGroup", json!({"group": "Brights", "name": "Vivid"})).unwrap();
    panel.frame();
    assert!(panel.shows("Back") && panel.shows("Vivid") && panel.shows("Bright Red, #ff1d25"));

    panel.app().run("swatch.delete", json!({"name": "Vivid"})).unwrap();
    panel.app().run("swatch.newGroup", json!({"name": "Vivid"})).unwrap();
    panel.frame();
    assert!(!panel.shows("Back") && panel.shows("Vivid, 0 presets"));
}

/// Dropping an ungrouped swatch onto a color group moves it inside that group in both layouts.
#[test]
fn dropping_an_ungrouped_swatch_onto_a_folder_moves_it_into_that_group() {
    use crate::tests::panel_harness::Panel;

    for folders in [false, true] {
        for view in [View::MediumThumb, View::SmallList] {
            let mut app = app();
            app.session.prefs.swatch_group_folders = folders;
            app.ui.swatches_view = view;
            let mut panel = Panel::new(app, show);
            let undo = undo_steps(&panel.app());
            let before = names_of(&panel.app(), Some("Brights"));
            panel.drag("Red, #ed1c24", "Brights, 5 presets", egui::Modifiers::NONE);
            let mut after = names_of(&panel.app(), Some("Brights"));
            if folders {
                assert_eq!(after.last().map(String::as_str), Some("Red"), "folders, {view:?}");
            }
            let moved =
                after.iter().position(|swatch| swatch == "Red").unwrap_or_else(|| panic!("Red is in Brights with folders {folders}, {view:?}"));
            after.remove(moved);
            assert_eq!(after, before, "the other swatches keep their order with folders {folders}, {view:?}");
            assert!(!names_of(&panel.app(), None).iter().any(|swatch| swatch == "Red"));
            assert_eq!(undo_steps(&panel.app()), undo + 1);
        }
    }
}

/// Turning Open Swatch Color Groups as Folders off while a folder is open closes the folder and shows every color
/// group inline again.
#[test]
fn turning_the_folder_preference_off_closes_an_open_folder() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.session.prefs.swatch_group_folders = true;
    let mut panel = Panel::new(app, show);
    panel.click("Brights, 5 presets");
    assert!(panel.shows("Back") && !panel.shows("Red, #ed1c24"), "the folder opens with the preference on");
    panel.app().session.prefs.swatch_group_folders = false;
    panel.frame();
    assert!(!panel.shows("Back"), "Back goes away");
    assert!(panel.shows("Red, #ed1c24") && panel.shows("Bright Red, #ff1d25"), "the ungrouped and grouped swatches show together");
    assert!(panel.app().ui.swatches_panel.navigation.open.is_none(), "no folder stays open behind the inline list");
}

/// With the preference off, no color group counts as open (New Swatch and a drop below the list use it), and the
/// next pass closes the folder parked for a popover too, so turning the preference on again opens no folder.
#[test]
fn the_folder_preference_off_leaves_no_open_group_anywhere() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.session.prefs.swatch_group_folders = true;
    let st = app.session.active().expect("a document");
    let folder =
        OpenGroup { document: (st.uid, st.reverts), name: "Brights".into(), root_filter: String::new(), root_focus: None, take_focus: false };
    app.ui.swatches_panel.navigation.open = Some(folder.clone());
    app.ui.popup_views.swatches.navigation.open = Some(folder);
    assert_eq!(open_group_name(&app), Some("Brights"), "with the preference on, the open folder counts");
    app.session.prefs.swatch_group_folders = false;
    assert_eq!(open_group_name(&app), None, "with it off, no folder counts as open");

    let mut panel = Panel::new(app, show);
    panel.frame();
    assert!(panel.app().ui.popup_views.swatches.navigation.open.is_none(), "the parked folder closes");
    panel.app().session.prefs.swatch_group_folders = true;
    panel.frame();
    assert!(!panel.shows("Back") && panel.shows("Brights, 5 presets"), "turning it on again opens no folder");
}

/// Delete and Backspace on the keyboard delete what the panel selects after asking, each delete in one undo step: an
/// empty color group picked by its header, then a group with one of its own swatches and an ungrouped swatch. With
/// only None selected, the keys ask nothing.
#[test]
fn the_delete_keys_delete_selected_color_groups_and_swatches_after_asking() {
    use crate::tests::panel_harness::Panel;
    use egui::{Key, Modifiers};

    let key = crate::dialogs::confirm::KIND;
    let mut app = app();
    app.run("swatch.newGroup", json!({"name": "Empty"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("[None], No Color");
    panel.key(Key::Delete, Modifiers::NONE);
    assert!(!dialog_open(&panel.app(), key), "None alone has nothing to delete");

    let undo = undo_steps(&panel.app());
    panel.click("Empty, 0 presets");
    assert_eq!(selected(&panel.app()), ["Empty"], "an empty group's header selects it");
    assert!(panel.enabled("Delete Swatch"));
    panel.key(Key::Delete, Modifiers::NONE);
    assert!(dialog_open(&panel.app(), key), "Delete asks first");
    assert!(doc(&panel.app()).swatch_groups.iter().any(|g| g.name == "Empty"), "nothing is deleted before OK");
    confirm(&mut panel.app(), key);
    assert!(doc(&panel.app()).swatch_groups.iter().all(|g| g.name != "Empty"));
    assert_eq!(undo_steps(&panel.app()), undo + 1, "in one undo step");

    let undo = undo_steps(&panel.app());
    panel.click("Brights, 5 presets");
    panel.click_with("Bright Red, #ff1d25", Modifiers::COMMAND);
    panel.click_with("Red, #ed1c24", Modifiers::COMMAND);
    assert_eq!(selected(&panel.app()), ["Brights", "Bright Red", "Red"]);
    panel.key(Key::Backspace, Modifiers::NONE);
    assert!(dialog_open(&panel.app(), key), "Backspace asks first");
    confirm(&mut panel.app(), key);
    let d = doc(&panel.app());
    assert!(d.swatch_groups.iter().all(|g| g.name != "Brights") && d.swatch("Bright Red").is_none() && d.swatch("Red").is_none());
    assert!(d.swatch("Orange").is_some() && d.swatch_groups.iter().any(|g| g.name == "Grays"), "other rows stay");
    assert_eq!(undo_steps(&panel.app()), undo + 1, "in one undo step");
}

/// The panel menu's Delete Swatch asks before deleting a color group picked by its header, and asks nothing while
/// the selection holds nothing it can delete.
#[test]
fn the_panel_menus_delete_swatch_asks_only_with_rows_to_delete() {
    use crate::tests::panel_harness::Panel;

    let key = crate::dialogs::confirm::KIND;
    let mut panel = Panel::new(app(), show);
    panel.click("[None], No Color");
    panel.app().run("ui.swatches.delete", json!({})).unwrap();
    assert!(!dialog_open(&panel.app(), key), "None alone has nothing to delete");
    panel.click("Brights, 5 presets");
    panel.app().run("ui.swatches.delete", json!({})).unwrap();
    assert!(dialog_open(&panel.app(), key), "a selected color group is deleted after asking");
    confirm(&mut panel.app(), key);
    assert!(doc(&panel.app()).swatch_groups.iter().all(|g| g.name != "Brights"));
}

/// Art `ids` dragged off the canvas.
fn art_drag(app: &VectorcraftApp, ids: Vec<vectorcraft_doc::NodeId>) -> PanelDrag {
    let (document, reverts) = app.session.active().map_or((0, 0), |st| (st.uid, st.reverts));
    PanelDrag::Art { document, reverts, ids }
}

/// The browser's reorder committing `names` before row `before` (a colour group: into it).
fn reorder_before(app: &mut VectorcraftApp, names: &[&str], before: &str) {
    let shown = shown_rows(app);
    let to = shown.iter().filter(|k| !names.contains(&name_of(k))).position(|k| name_of(k) == before).expect("the row is shown");
    let keys: Vec<SwatchKey> = names.iter().map(|n| key_of(app, n)).collect();
    let mv = ReorderMove::new(keys[0].clone(), keys, to, false);
    dnd::on_reorder(app, &shown, &mv);
}

/// The open dialog with `key`, the top one when several are.
fn dialog_id(app: &VectorcraftApp, key: &str) -> Option<DialogId> {
    open_dialogs(app).into_iter().rev().find(|d| d.key.as_deref() == Some(key)).map(|d| d.id)
}

fn dialog_open(app: &VectorcraftApp, key: &str) -> bool {
    dialog_id(app, key).is_some()
}

fn dialog_field(app: &VectorcraftApp, key: &str, field: &str) -> Value {
    open_dialogs(app).into_iter().rev().find(|d| d.key.as_deref() == Some(key)).and_then(|d| d.fields?.get(field).cloned()).unwrap_or(Value::Null)
}

fn set_field(app: &mut VectorcraftApp, key: &str, field: &str, value: Value) {
    let id = dialog_id(app, key).expect("the dialog is open");
    answer_dialog(app, id, &[(field, value)], false);
}

fn confirm(app: &mut VectorcraftApp, key: &str) {
    let id = dialog_id(app, key).expect("the dialog is open");
    answer_dialog(app, id, &[], true);
}

fn cancel(app: &mut VectorcraftApp, key: &str) {
    let id = dialog_id(app, key).expect("the dialog is open");
    cancel_dialog(app, id);
}

/// One frame of the hosted dialogs, which preview live edits.
fn dialog_frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    draw_dialogs(app, ctx);
}

#[test]
fn double_click_opens_swatch_options_and_ok_edits_linked_art() {
    let mut app = app();
    app.run("swatch.edit", json!({"name": "Red", "global": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Red"})).unwrap();
    let ctx = context(&app);
    activated(&mut app, "Red");
    assert_eq!((dialog_field(&app, KIND, "name"), dialog_field(&app, KIND, "mode")), (json!("Red"), json!("rgb")));
    // The dialog previews live on the canvas; OK keeps the edit as one undo step.
    let undo = undo_steps(&app);
    dialog_frame(&mut app, &ctx);
    assert!(app.session.in_interaction(), "Preview runs as an interaction");
    set_field(&mut app, KIND, "color", json!("#00ff00"));
    set_field(&mut app, KIND, "name", json!("Signal"));
    confirm(&mut app, KIND);
    assert!(!dialog_open(&app, KIND) && !app.session.in_interaction());
    let d = doc(&app);
    assert_eq!(d.swatch("Signal").and_then(|w| w.paint.color()).map(|c| c.to_hex()), Some("#00ff00".into()));
    let fill = d.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().appearance.fill_paint();
    assert_eq!(fill, Paint::Solid { color: Color::from_hex("#00ff00").unwrap(), swatch: Some("Signal".into()), tint: 1.0 });
    assert_eq!(undo_steps(&app), undo + 1);
}

#[test]
fn cancel_rolls_the_preview_back() {
    let mut app = app();
    let ctx = context(&app);
    let before = doc(&app);
    app.run("ui.swatchOptions", json!({"name": "Bright Blue"})).unwrap();
    set_field(&mut app, KIND, "color", json!("#000000"));
    dialog_frame(&mut app, &ctx);
    assert_ne!(doc(&app), before, "previewed");
    cancel(&mut app, KIND);
    assert!(!dialog_open(&app, KIND) && !app.session.in_interaction());
    assert_eq!(doc(&app), before);
}

#[test]
fn switching_documents_clears_the_selection() {
    let mut app = app();
    let ctx = context(&app);
    frame(&mut app, &ctx, 0.0);
    select_rows(&mut app, &["White"]);
    frame(&mut app, &ctx, 0.5);
    assert_eq!(selected(&app), ["White"]);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    frame(&mut app, &ctx, 1.0);
    frame(&mut app, &ctx, 1.5);
    assert!(selected(&app).is_empty());
}

/// Red's row, named with its value.
const RED: &str = "Red, #ed1c24";

/// The colour group Mine's row, holding one swatch.
const MINE: &str = "Mine, 1 preset";

/// The app with the colour group Mine, in a list view: groups are renamed in place in the list views.
fn with_group() -> VectorcraftApp {
    let mut app = app();
    app.run("swatch.newGroup", json!({"name": "Mine", "colors": ["#123456"]})).unwrap();
    app.ui.swatches_view = View::SmallList;
    app
}

/// The panel on `app` with the row named `name` clicked, its rename field opened with F2 and `typed` typed into it.
fn renaming(app: VectorcraftApp, name: &str, typed: &str) -> Panel {
    let mut panel = Panel::new(app, show);
    panel.click(name);
    panel.key(Key::F2, Modifiers::NONE);
    panel.type_text(typed);
    assert!(panel.shows_value(typed), "the rename field of {name:?} holds {typed:?}");
    panel
}

/// The colour groups' names.
fn group_names(app: &VectorcraftApp) -> Vec<String> {
    doc(app).swatch_groups.iter().map(|g| g.name.clone()).collect()
}

/// A swatch renamed in place (F2, a name, Enter) takes the new name as one undo step, and the art linked to it follows.
#[test]
fn a_swatch_renamed_in_place_takes_the_new_name_as_one_undo_step() {
    let mut app = app();
    app.run("swatch.edit", json!({"name": "Red", "global": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Red"})).unwrap();
    let mut panel = renaming(app, RED, "Signal");
    let undo = undo_steps(&panel.app());
    panel.key(Key::Enter, Modifiers::NONE);
    let app = panel.app();
    let d = doc(&app);
    assert!(d.swatch("Signal").is_some() && d.swatch("Red").is_none(), "renamed: {}", app.ui.status);
    let fill = d.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().appearance.fill_paint();
    assert!(matches!(fill, Paint::Solid { swatch: Some(s), .. } if s == "Signal"), "the art follows the swatch");
    assert_eq!(undo_steps(&app), undo + 1);
}

/// A colour group renamed in place takes the new name as one undo step.
#[test]
fn a_color_group_renamed_in_place_takes_the_new_name() {
    let mut panel = renaming(with_group(), MINE, "Ours");
    let undo = undo_steps(&panel.app());
    panel.key(Key::Enter, Modifiers::NONE);
    let app = panel.app();
    assert!(group_names(&app).contains(&"Ours".to_string()) && !group_names(&app).contains(&"Mine".to_string()), "{}", app.ui.status);
    assert_eq!(undo_steps(&app), undo + 1);
}

/// Enter on the swatch's own name changes nothing and records no undo step.
#[test]
fn renaming_in_place_to_the_same_name_records_nothing() {
    let mut panel = renaming(app(), RED, "Red");
    let before = doc(&panel.app());
    let undo = undo_steps(&panel.app());
    panel.key(Key::Enter, Modifiers::NONE);
    let app = panel.app();
    assert_eq!(doc(&app), before);
    assert_eq!(undo_steps(&app), undo);
}

#[test]
fn forwarded_blank_and_unchanged_swatches_do_not_record_undo() {
    let mut app = app();
    let before = doc(&app);
    let undo = undo_steps(&app);
    for name in ["", " ", "Red", " Red "] {
        rename_swatch_in_place(&mut app, "Red", name, "Red");
        assert_eq!(doc(&app), before);
        assert_eq!(undo_steps(&app), undo);
    }
}

/// An empty name renames nothing, and neither does a name a swatch already has: swatches and colour groups share one
/// set of names, and the status bar says why.
#[test]
fn an_empty_name_or_one_a_swatch_has_renames_nothing() {
    for typed in [" ", "Red"] {
        let mut panel = renaming(with_group(), MINE, typed);
        let undo = undo_steps(&panel.app());
        panel.key(Key::Enter, Modifiers::NONE);
        let app = panel.app();
        assert!(group_names(&app).contains(&"Mine".to_string()), "{typed:?} renames nothing");
        assert_eq!(undo_steps(&app), undo, "{typed:?} records nothing");
        if typed == "Red" {
            assert!(app.ui.status.contains("already exists"), "the status names the taken name: {}", app.ui.status);
        }
    }
}

#[test]
fn an_inline_group_rename_reports_an_existing_group_name() {
    let mut groups = with_group();
    groups.run("swatch.newGroup", json!({"name": "Team", "colors": ["#654321"]})).unwrap();
    let mut panel = renaming(groups, MINE, "Team");
    let before = group_names(&panel.app());
    let undo = undo_steps(&panel.app());
    panel.key(Key::Enter, Modifiers::NONE);
    let app = panel.app();
    assert_eq!(group_names(&app), before);
    assert_eq!(undo_steps(&app), undo);
    assert!(app.ui.status.contains("already exists"), "the status names the collision: {}", app.ui.status);
}

#[test]
fn an_inline_swatch_rename_follows_the_unique_name_the_engine_uses() {
    let mut panel = renaming(app(), RED, "Orange");
    let undo = undo_steps(&panel.app());
    panel.key(Key::Enter, Modifiers::NONE);
    let app = panel.app();
    let doc = doc(&app);
    assert!(doc.swatch("Red").is_none());
    assert!(doc.swatch("Orange").is_some());
    assert!(doc.swatch("Orange 2").is_some());
    assert_eq!(app.ui.swatches_panel.state.selection.items, [SwatchKey::Swatch("Orange 2".into())]);
    assert_eq!(undo_steps(&app), undo + 1);
}

/// A rename left open in one document does not open in another document that has a swatch of the same name, and Enter
/// there renames nothing.
#[test]
fn a_rename_left_open_does_not_carry_over_to_another_document() {
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("window.previousDocument", json!({})).unwrap();
    let first = app.session.active().unwrap().uid;
    let mut panel = renaming(app, RED, "X");
    assert!(panel.shows_value("X"), "the rename field is open in the first document");
    panel.app().run("window.nextDocument", json!({})).unwrap();
    assert_ne!(panel.app().session.active().unwrap().uid, first, "the second document is active");
    panel.frame();
    panel.type_text("Y");
    panel.key(Key::Enter, Modifiers::NONE);
    let app = panel.app();
    assert_eq!(app.session.documents().len(), 2, "both documents stay open");
    assert!(app.session.documents().iter().all(|st| st.doc.swatch("Red").is_some()), "no swatch is renamed");
}

/// A color swatch clicked in the panel becomes the Color Guide's base color (#3137).
#[test]
fn a_clicked_color_swatch_becomes_the_color_guides_base() {
    let mut app = app();
    app.ui.color_guide_base = Some(Color::WHITE);
    clicked(&mut app, "Red", none());
    assert_eq!(crate::panels::color_guide::base_color(&app).to_hex(), "#ed1c24");
}

/// A clicked spot color swatch, or a tint swatch of one, becomes the Color Guide's base linked to
/// that spot color at the swatch's tint; a process color swatch clears the link.
#[test]
fn a_clicked_spot_color_swatch_becomes_a_linked_color_guide_base() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "Ink", "color": "#0066cc", "spot": true})).unwrap();
    app.run("swatch.new", json!({"swatch": "Ink", "tint": 40})).unwrap();
    let spot = |app: &VectorcraftApp| app.ui.color_guide_spot.as_ref().map(|s| (s.swatch.clone(), (s.tint * 100.0).round()));
    clicked(&mut app, "Ink", none());
    assert_eq!(spot(&app), Some(("Ink".to_string(), 100.0)));
    clicked(&mut app, "Ink 40%", none());
    assert_eq!(spot(&app), Some(("Ink".to_string(), 40.0)), "a tint swatch: its tint of the spot color");
    clicked(&mut app, "Red", none());
    assert_eq!(spot(&app), None, "a process color");
}

/// The hex colors of the stops of the selection's gradient fill, and its stroke's color.
fn stops_and_stroke(app: &VectorcraftApp) -> (Vec<String>, String) {
    let (fill, stroke) = crate::panels::current_paints(app);
    let Paint::Gradient(g) = fill else { panic!("the fill is still a gradient: {fill:?}") };
    (g.gradient.stops.iter().map(|s| s.color.to_hex()).collect(), stroke.color().map(|c| c.to_hex()).unwrap_or_default())
}

#[test]
fn alt_click_recolors_the_selected_gradient_stop() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    app.run("paint.setStroke", json!({"color": "#000000"})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let undo = undo_steps(&app);
    clicked(&mut app, "Red", alt());
    assert_eq!(stops_and_stroke(&app), (vec!["#ffffff".into(), "#ed1c24".into()], "#000000".into()), "the stop, not the stroke");
    assert_eq!(undo_steps(&app), undo + 1, "one undo step");
    assert_eq!(app.session.selected_stop(), Some(1), "the stop stays selected");
    assert!(app.session.fill_active, "the Fill proxy stays in front");
    // With no stop selected, Alt-click paints the inactive proxy.
    app.run("gradient.selectStop", json!({"index": null})).unwrap();
    clicked(&mut app, "Orange", alt());
    let orange = doc(&app).swatch("Orange").and_then(|w| w.paint.color()).unwrap().to_hex();
    assert_eq!(stops_and_stroke(&app), (vec!["#ffffff".into(), "#ed1c24".into()], orange));
}

#[test]
fn alt_click_links_the_selected_stop_to_a_global_swatch() {
    let mut app = app();
    app.run("swatch.edit", json!({"name": "Red", "global": true})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    clicked(&mut app, "Red", alt());
    let Paint::Gradient(g) = crate::panels::current_paints(&app).0 else { panic!("a gradient fill") };
    assert_eq!(g.gradient.stops[0].swatch.as_deref(), Some("Red"), "linked as a drop on the ramp links it");
    app.run("swatch.edit", json!({"name": "Red", "color": "#00ff00"})).unwrap();
    assert_eq!(stops_and_stroke(&app).0, ["#00ff00", "#000000"], "editing the swatch recolors the stop");
}

#[test]
fn alt_click_recolors_the_selected_freeform_point() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    app.run("paint.setStroke", json!({"color": "#000000", "focus": false})).unwrap();
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    app.run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
    clicked(&mut app, "Red", alt());
    let (fill, stroke) = crate::panels::current_paints(&app);
    let Paint::Gradient(g) = fill else { panic!("still a gradient: {fill:?}") };
    assert_eq!(g.freeform.expect("placed points").points[1].color.to_hex(), "#ed1c24");
    assert_eq!(stroke.color().map(|c| c.to_hex()).as_deref(), Some("#000000"), "the stroke keeps its color");
    assert_eq!(app.session.selected_freeform_point(), Some(1), "the point stays selected");
}

#[test]
fn delete_asks_then_removes_the_selection_and_unlinks_art() {
    let mut app = app();
    let confirm_key = crate::dialogs::confirm::KIND;
    app.run("swatch.edit", json!({"name": "Red", "global": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Red"})).unwrap();
    delete(&mut app, vec!["Red".into(), "Brights".into()], false);
    assert!(dialog_open(&app, confirm_key), "delete asks first");
    assert!(doc(&app).swatch("Red").is_some(), "nothing is deleted before OK");
    confirm(&mut app, confirm_key);
    assert!(!dialog_open(&app, confirm_key));
    let d = doc(&app);
    assert!(d.swatch("Red").is_none() && d.swatch("Bright Red").is_none() && d.swatch_groups.iter().all(|g| g.name != "Brights"));
    let fill = d.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().appearance.fill_paint();
    assert_eq!(fill, Paint::solid(Color::from_hex("#ed1c24").unwrap()), "the art keeps its colour, unlinked");
    // Cancel keeps the swatch; Alt-click (now) deletes without asking.
    delete(&mut app, vec!["Orange".into()], false);
    assert!(dialog_open(&app, confirm_key));
    cancel(&mut app, confirm_key);
    assert!(doc(&app).swatch("Orange").is_some());
    delete(&mut app, vec!["Orange".into()], true);
    assert!(!dialog_open(&app, confirm_key) && doc(&app).swatch("Orange").is_none());
    assert_eq!(deletable(&app, &["[None]".into(), REGISTRATION.into(), "Grays".into()]), ["Grays"]);
}

#[test]
fn delete_confirmation_keeps_matching_swatches_in_another_drawing() {
    let mut app = app();
    let key = crate::dialogs::confirm::KIND;
    let source = app.session.active().unwrap().uid;
    delete(&mut app, vec!["Red".into()], false);
    assert!(dialog_open(&app, key));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    assert_ne!(app.session.active().unwrap().uid, source);
    let undo = app.session.active().unwrap().history.undo.len();
    assert!(doc(&app).swatch("Red").is_some());

    confirm(&mut app, key);
    assert!(doc(&app).swatch("Red").is_some(), "the other tab keeps its identically named swatch");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert_eq!(app.ui.status, "This dialog was opened in a different document.");
    assert!(app.session.set_active(0));
    assert!(doc(&app).swatch("Red").is_some(), "the source swatch still needs a fresh confirmation");
}

#[test]
fn delete_confirmation_keeps_the_swatch_restored_by_revert() {
    let mut app = app();
    let key = crate::dialogs::confirm::KIND;
    let file = std::env::temp_dir().join(format!("vectorcraft-swatch-delete-revert-{}.vectorcraft", std::process::id()));
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": file.to_string_lossy()})).unwrap();
    let saved_color = doc(&app).swatch("Red").unwrap().paint.color();
    let st = app.session.active().unwrap();
    let (uid, reverts) = (st.uid, st.reverts);

    app.run("swatch.edit", json!({"name": "Red", "color": "#00ff00"})).unwrap();
    assert_ne!(doc(&app).swatch("Red").unwrap().paint.color(), saved_color);
    delete(&mut app, vec!["Red".into()], false);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let _ = std::fs::remove_file(file);
    let st = app.session.active().unwrap();
    assert_eq!((st.uid, st.reverts), (uid, reverts + 1));
    assert_eq!(doc(&app).swatch("Red").unwrap().paint.color(), saved_color);
    let undo = st.history.undo.len();

    confirm(&mut app, key);
    assert_eq!(doc(&app).swatch("Red").expect("the restored swatch stays").paint.color(), saved_color);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");
}

/// Only None and Registration are reserved: a user swatch or color group whose name starts with
/// `[` can be deleted, the swatch can be edited, and names the document does not hold are left out.
#[test]
fn bracketed_user_swatches_and_groups_can_be_deleted_and_edited() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "[Mine]", "color": "#336699"})).unwrap();
    app.run("swatch.newGroup", json!({"name": "[Team]", "colors": ["#ff0000"]})).unwrap();
    let names = |v: &[&str]| v.iter().map(|n| n.to_string()).collect::<Vec<String>>();
    assert_eq!(deletable(&app, &names(&["[None]", REGISTRATION, "[Mine]", "[Team]", "Gone"])), ["[Mine]", "[Team]"]);
    assert_eq!(actions::editable(&app, &names(&["[Mine]"])).as_deref(), Some("[Mine]"));
    for name in ["[None]", REGISTRATION, "[Team]", "Gone"] {
        assert_eq!(actions::editable(&app, &names(&[name])), None, "{name}");
    }
    let doomed = deletable(&app, &names(&["[Mine]"]));
    delete(&mut app, doomed, false);
    confirm(&mut app, crate::dialogs::confirm::KIND);
    assert!(doc(&app).swatch("[Mine]").is_none());
}

/// One question covers every swatch of a delete of one or several, and OK deletes them all in one undo step.
#[test]
fn deleting_several_swatches_asks_once_for_all_of_them() {
    let mut app = app();
    let key = crate::dialogs::confirm::KIND;
    for count in [1usize, 2, 5, 21] {
        let names: Vec<String> = (1..=count).map(|n| format!("Swatch {count}.{n}")).collect();
        for (n, name) in names.iter().enumerate() {
            app.run("swatch.new", json!({"name": name, "color": format!("#{n:02x}3366")})).unwrap();
        }
        let undo = undo_steps(&app);
        delete(&mut app, names.clone(), false);
        assert_eq!(open_dialogs(&app).iter().filter(|d| d.key.as_deref() == Some(key)).count(), 1, "{count}");
        confirm(&mut app, key);
        let d = doc(&app);
        assert!(names.iter().all(|n| d.swatch(n).is_none()), "{count}");
        assert_eq!(undo_steps(&app), undo + 1, "{count}");
    }
}

#[test]
fn new_swatch_dialog_prefills_the_active_colour_and_saves_into_the_selected_group() {
    let mut app = app();
    let ctx = context(&app);
    let key = crate::dialogs::new_swatch::KIND;
    app.run("paint.setFill", json!({"color": "#ff8000"})).unwrap();
    new_swatch(&mut app, &["Bright Red".into()], cmd());
    // The colour group the swatch goes into is the dialog's own: OK below puts it into Brights.
    assert_eq!(dialog_field(&app, key, "name"), json!("R=255 G=128 B=0"));
    assert_eq!(
        (dialog_field(&app, key, "type"), dialog_field(&app, key, "global")),
        (json!("spot"), json!(true)),
        "Cmd/Ctrl-click makes a spot colour"
    );
    dialog_frame(&mut app, &ctx);
    confirm(&mut app, key);
    let d = doc(&app);
    let w = d.swatch("R=255 G=128 B=0").expect("created");
    assert!(w.spot && d.swatch_group_of(&w.name).is_some_and(|g| d.swatch_groups[g].name == "Brights"));
    // Alt-click saves at once; a gradient takes only a name and stays out of colour groups.
    app.run("paint.setFill", json!({"swatch": "Sunset"})).unwrap();
    new_swatch(&mut app, &["Brights".into()], alt());
    assert!(!dialog_open(&app, key) && doc(&app).swatch("New Gradient Swatch 1").is_some());
    new_swatch(&mut app, &[], none());
    assert_eq!(dialog_field(&app, key, "name"), json!("New Gradient Swatch 2"));
    // A gradient has only its name to set: the dialog keeps its paint for OK.
    assert_eq!((dialog_field(&app, key, "type"), dialog_field(&app, key, "color")), (Value::Null, Value::Null));
    dialog_frame(&mut app, &ctx);
    confirm(&mut app, key);
    assert!(doc(&app).swatch("New Gradient Swatch 2").is_some_and(|w| matches!(w.paint, Paint::Gradient(_))));
}

/// In a CMYK document a swatch made from an RGB fill keeps RGB, as the Color Guide's copies
/// do: Alt-click on New Swatch, the New Swatch dialog, the Fill proxy dropped on the panel and
/// Alt-dropped on a color swatch, and the same for a gradient's stops.
#[test]
fn swatches_made_from_an_rgb_fill_stay_rgb_in_a_cmyk_document() {
    let mut app = app();
    let ctx = context(&app);
    let key = crate::dialogs::new_swatch::KIND;
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    let newest = |app: &VectorcraftApp| app.session.doc().unwrap().doc.swatches.last().map(|w| w.paint.clone()).expect("a swatch");
    let stop_colors = |p: &Paint| match p {
        Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.color).collect::<Vec<_>>(),
        other => panic!("a gradient: {other:?}"),
    };
    let rgb = Color::from_hex("#2a6fb0").unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#2a6fb0", "keepModel": true})).unwrap();
    new_swatch(&mut app, &[], alt());
    assert_eq!(newest(&app), Paint::solid(rgb), "Alt-click on New Swatch");
    new_swatch(&mut app, &[], none());
    dialog_frame(&mut app, &ctx);
    confirm(&mut app, key);
    assert_eq!(newest(&app), Paint::solid(rgb), "the New Swatch dialog");
    dropped(&mut app, PanelDrag::paint(Paint::solid(rgb)), "Red", none());
    assert_eq!(newest(&app), Paint::solid(rgb), "the proxy dropped on the panel: {}", app.ui.status);
    dropped(&mut app, PanelDrag::paint(Paint::solid(rgb)), "Red", alt());
    assert_eq!(doc(&app).swatch("Red").map(|w| w.paint.color()), Some(Some(rgb)), "Alt-dropped on Red");
    // A gradient's RGB stops.
    let stops = json!([{"offset": 0, "color": "#ff8000"}, {"offset": 1, "color": "#2a6fb0"}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}, "keepModel": true})).unwrap();
    let grad = crate::panels::current_paints(&app).0;
    let rgb_stops = vec![Color::from_hex("#ff8000").unwrap(), rgb];
    assert_eq!(stop_colors(&grad), rgb_stops);
    new_swatch(&mut app, &[], alt());
    assert_eq!(stop_colors(&newest(&app)), rgb_stops, "Alt-click on New Swatch");
    new_swatch(&mut app, &[], none());
    dialog_frame(&mut app, &ctx);
    confirm(&mut app, key);
    assert_eq!(stop_colors(&newest(&app)), rgb_stops, "the New Swatch dialog");
    dropped(&mut app, PanelDrag::paint(grad.clone()), "Red", none());
    assert_eq!(stop_colors(&newest(&app)), rgb_stops, "the gradient dropped on the panel");
    dropped(&mut app, PanelDrag::paint(grad), "Ocean", alt());
    let ocean = doc(&app).swatch("Ocean").map(|w| w.paint.clone()).expect("Ocean");
    assert_eq!(stop_colors(&ocean), rgb_stops, "Alt-dropped on Ocean");
}

/// A gradient with a stop linked to a swatch, or a linked solid, dragged from another document onto the panel makes
/// a swatch of the colors it showed there, without taking this document's swatch of the same name.
#[test]
fn a_linked_paint_dropped_from_another_document_keeps_its_colors() {
    let mut app = app();
    let ink = |app: &mut VectorcraftApp, hex: &str| app.run("swatch.new", json!({"name": "Ink", "color": hex, "global": true})).unwrap();
    let red = Color::from_hex("#ff0000").unwrap();
    ink(&mut app, "#ff0000");
    let stops = json!([{"offset": 0, "color": "#ff0000", "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    let grad = crate::panels::current_paints(&app).0;
    let Paint::Gradient(g) = &grad else { panic!("a gradient fill") };
    assert_eq!(g.gradient.stops[0].swatch.as_deref(), Some("Ink"), "the stop is linked");
    let source = app.session.active().map(|st| (st.uid, st.reverts));
    let gradient = PanelDrag::paint_from(grad.clone(), source);
    let solid = PanelDrag::paint_from(Paint::Solid { color: red, swatch: Some("Ink".into()), tint: 1.0 }, source);

    // In its own document the stop stays linked to Ink.
    dropped_below(&mut app, gradient.clone(), none());
    let Paint::Gradient(own) = newest_swatch(&app).paint else { panic!("a gradient swatch: {}", app.ui.status) };
    assert_eq!(own.gradient.stops[0].swatch.as_deref(), Some("Ink"), "a drop in its own document keeps the link");

    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    ink(&mut app, "#0000ff");
    let first_stop = |p: Paint| match p {
        Paint::Gradient(g) => g.gradient.stops[0].clone(),
        other => panic!("a gradient: {other:?}"),
    };
    dropped_below(&mut app, gradient.clone(), none());
    let stop = first_stop(newest_swatch(&app).paint);
    assert_eq!((stop.color.to_hex(), stop.swatch), (red.to_hex(), None), "the new swatch keeps red, unlinked: {}", app.ui.status);

    dropped(&mut app, gradient, "Ocean", alt());
    let stop = first_stop(doc(&app).swatch("Ocean").map(|w| w.paint.clone()).expect("Ocean"));
    assert_eq!((stop.color.to_hex(), stop.swatch), (red.to_hex(), None), "Alt-dropped on Ocean");

    dropped_below(&mut app, solid, none());
    let made = newest_swatch(&app);
    assert_ne!(made.name, "Ink", "a new swatch, not this document's Ink");
    assert_eq!(made.paint.color().map(|c| c.to_hex()), Some(red.to_hex()), "the solid keeps red");
    assert_eq!(doc(&app).swatch("Ink").and_then(|w| w.paint.color()).map(|c| c.to_hex()), Some("#0000ff".to_string()));
}

/// A pattern dragged from the Fill/Stroke proxy of another document onto the panel, or a pattern swatch row held from
/// its panel, adds that document's pattern with its swatch, not a swatch of this document's pattern of the same name;
/// dropped again, it adds nothing; Alt-dropped on this document's pattern swatch, that swatch takes it.
#[test]
fn a_pattern_dropped_from_another_document_brings_its_own_art() {
    let mut app = app();
    let make = |app: &mut VectorcraftApp, color: &str| {
        let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
        app.run("object.pattern.make", json!({"ids": [id], "name": "Checks", "edit": false})).unwrap();
    };
    make(&mut app, "#ff0000");
    let source = app.session.active().map(|st| (st.uid, st.reverts));
    let drag = PanelDrag::paint_from(vectorcraft_doc::pattern::pattern_paint("Checks"), source);
    let row = rows_drag(&app, "Checks", &["Checks"]);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    make(&mut app, "#0000ff");
    // The color of the art of the pattern that swatch `w` paints with.
    let tile = |app: &VectorcraftApp, w: &Swatch| {
        let Paint::Pattern { pattern, .. } = &w.paint else { panic!("a pattern swatch: {w:?}") };
        doc(app).pattern(pattern).unwrap().art[0].appearance.fill_paint().color().unwrap().to_hex()
    };
    dropped_below(&mut app, drag.clone(), none());
    let made = newest_swatch(&app);
    assert_eq!(tile(&app, &made), "#ff0000", "the dragged pattern: {}", app.ui.status);
    let steps = undo_steps(&app);
    dropped_below(&mut app, drag.clone(), none());
    assert_eq!(undo_steps(&app), steps, "the pattern is already there");
    let own = doc(&app).swatch("Checks").cloned().unwrap();
    assert_eq!(tile(&app, &own), "#0000ff");
    dropped(&mut app, drag, "Checks", alt());
    let own = doc(&app).swatch("Checks").cloned().unwrap();
    assert_eq!(tile(&app, &own), "#ff0000", "Alt-dropped on this document's Checks: {}", app.ui.status);
    // The swatch row, in a third document.
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    make(&mut app, "#0000ff");
    dropped_below(&mut app, row.clone(), none());
    let made = newest_swatch(&app);
    assert_eq!(tile(&app, &made), "#ff0000", "the dragged swatch's pattern: {}", app.ui.status);
    dropped(&mut app, row, "Checks", alt());
    let own = doc(&app).swatch("Checks").cloned().unwrap();
    assert_eq!(tile(&app, &own), "#ff0000", "the swatch Alt-dropped on this document's Checks: {}", app.ui.status);
}

/// The panel takes a pattern from the Fill or Stroke box until File › Revert replaces the contents of its document.
#[test]
fn a_pattern_of_reverted_contents_is_not_taken() {
    let drag = PanelDrag::paint_from(vectorcraft_doc::pattern::pattern_paint("Checks"), Some((7, 1)));
    assert!(dnd::accepts(&drag, 7, 1));
    assert!(!dnd::accepts(&drag, 7, 2), "its own document, reverted since");
    assert!(dnd::accepts(&drag, 8, 5), "another document");
}

#[test]
fn new_color_group_dialog_makes_a_group_from_swatches_or_artwork() {
    let mut app = app();
    let ctx = context(&app);
    let key = crate::dialogs::new_color_group::KIND;
    app.run("ui.newColorGroup", json!({"swatches": ["Red", "Sunset"]})).unwrap();
    assert_eq!((dialog_field(&app, key, "name"), dialog_field(&app, key, "from")), (json!("Color Group"), json!("swatches")));
    dialog_frame(&mut app, &ctx);
    confirm(&mut app, key);
    let d = doc(&app);
    let g = d.swatch_groups.iter().find(|g| g.name == "Color Group").expect("group made");
    assert_eq!(g.swatches.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), ["Red"], "gradients stay out");
    // With art selected (and no swatches) it starts from the artwork: its colours become global.
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "color": "#123456"})).unwrap();
    app.run("paint.setStroke", json!({"ids": [id], "none": true})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("ui.newColorGroup", json!({})).unwrap();
    assert_eq!(
        (dialog_field(&app, key, "name"), dialog_field(&app, key, "from"), dialog_field(&app, key, "toGlobal")),
        (json!("Color Group 2"), json!("artwork"), json!(true))
    );
    dialog_frame(&mut app, &ctx);
    confirm(&mut app, key);
    let d = doc(&app);
    let g = d.swatch_groups.iter().find(|g| g.name == "Color Group 2").expect("group made");
    assert_eq!(g.swatches.iter().map(|w| (w.name.as_str(), w.global)).collect::<Vec<_>>(), [("R=18 G=52 B=86", true)]);
    let fill = d.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().appearance.fill_paint();
    assert_eq!(fill, Paint::Solid { color: Color::from_hex("#123456").unwrap(), swatch: Some("R=18 G=52 B=86".into()), tint: 1.0 });
}

fn names_of(app: &VectorcraftApp, group: Option<&str>) -> Vec<String> {
    let d = &app.session.active().unwrap().doc;
    let list = match group {
        Some(g) => &d.swatch_groups.iter().find(|x| x.name == g).unwrap().swatches,
        None => &*d.swatches,
    };
    list.iter().map(|w| w.name.clone()).collect()
}

/// A double click on a pattern swatch opens pattern editing and paints nothing: not the selected
/// art, and not the tile art the editing selects (#7095).
#[test]
fn double_clicking_a_pattern_edits_it_without_painting_its_tile() {
    let mut app = app();
    let tile = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    let art = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [art], "color": "#2050a0"})).unwrap();
    app.run("select.set", json!({"ids": [art]})).unwrap();
    activated(&mut app, "Dots");
    let d = doc(&app);
    let pe = d.pattern_edit.as_ref().expect("the double-click opens pattern editing");
    assert_eq!(pe.pattern, "Dots");
    let fill = d.node(vectorcraft_doc::NodeId(art)).unwrap().appearance.fill_paint();
    assert!(!matches!(fill, Paint::Pattern { .. }), "the art is not painted: {}", app.ui.status);
    for n in d.node(pe.layer).unwrap().children().unwrap() {
        assert!(!matches!(n.appearance.fill_paint(), Paint::Pattern { .. }), "the tile keeps its own fill: {}", app.ui.status);
    }
}

/// While a pattern is edited, a click on its own swatch leaves the selected tile art as it is and
/// says why in the status bar.
#[test]
fn clicking_the_edited_patterns_swatch_does_not_paint_its_tile() {
    let mut app = app();
    let tile = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20})).unwrap();
    let before = doc(&app);
    clicked(&mut app, "Dots", none());
    assert!(app.ui.status.contains("a pattern can't paint its own tile"), "{}", app.ui.status);
    assert_eq!(doc(&app), before, "the tile keeps its paint");
    app.run("object.pattern.done", json!({})).unwrap();
    assert!(doc(&app).pattern_edit.is_none());
}

#[test]
fn reordering_moves_into_groups_as_one_undo_step_each() {
    let mut app = app();
    let undo = undo_steps(&app);
    // Before Red.
    reorder_before(&mut app, &["Amber"], "Red");
    let n = names_of(&app, None);
    assert_eq!(n[n.iter().position(|x| x == "Red").unwrap() - 1], "Amber");
    assert_eq!(undo_steps(&app), undo + 1);
    // Onto a folder: into that group, at its end.
    reorder_before(&mut app, &["Amber"], "Grays");
    assert_eq!(names_of(&app, Some("Grays")).last().map(String::as_str), Some("Amber"));
    assert_eq!(undo_steps(&app), undo + 2);
    // Several rows move together, in panel order; a gradient can't join a group.
    reorder_before(&mut app, &["Orange", "Lime", "Sunset"], "Bright Red");
    assert_eq!(names_of(&app, Some("Brights"))[..3], ["Orange", "Lime", "Bright Red"]);
    assert!(names_of(&app, None).contains(&"Sunset".to_string()));
}

/// Swatches and colour groups released on the footer buttons: New Swatch duplicates the swatches among
/// them, Delete Swatch asks first and deletes them in one undo step.
#[test]
fn drops_on_the_buttons_and_the_panel_run_their_commands() {
    let mut app = app();
    let key = crate::dialogs::confirm::KIND;
    let undo = undo_steps(&app);
    // Delete: asks, Cancel keeps, OK deletes.
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    assert!(dialog_open(&app, key), "Delete asks first");
    cancel(&mut app, key);
    assert!(doc(&app).swatch("Orange").is_some() && undo_steps(&app) == undo, "Cancel keeps it");
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    confirm(&mut app, key);
    assert!(doc(&app).swatch("Orange").is_none());
    assert_eq!(undo_steps(&app), undo + 1, "one undo step");
    app.run("edit.undo", json!({})).unwrap();
    // The dragged selection goes together; None never does.
    let drag = rows_drag(&app, "Lime", &["[None]", "Red", "Lime"]);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    confirm(&mut app, key);
    let d = doc(&app);
    assert!(d.swatch("Red").is_none() && d.swatch("Lime").is_none() && d.swatch("[None]").is_some() && d.swatch("Orange").is_some());
    // None and Registration alone: nothing to delete.
    let before = doc(&app);
    for name in ["[None]", REGISTRATION] {
        let drag = rows_drag(&app, name, &[name]);
        dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
        assert!(!dialog_open(&app, key) && doc(&app) == before, "{name}");
    }
    // New Swatch: copies go after their swatches, as one undo step; reserved rows duplicate nothing.
    let undo = undo_steps(&app);
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
    let n = names_of(&app, None);
    assert_eq!(n.get(n.iter().position(|x| x == "Orange").unwrap() + 1).map(String::as_str), Some("Orange copy"));
    assert_eq!(undo_steps(&app), undo + 1);
    let kept = doc(&app);
    for name in ["[None]", REGISTRATION] {
        let drag = rows_drag(&app, name, &[name]);
        dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
        assert_eq!(doc(&app), kept, "{name}");
    }
}

#[test]
fn footer_drops_ignore_rows_from_another_document() {
    let mut app = app();
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("swatch.new", json!({"name": "Orange", "color": "#ff8000"})).unwrap();
    let before = doc(&app);
    let undo = undo_steps(&app);
    for target in [dnd::FooterTarget::New, dnd::FooterTarget::Delete] {
        dnd::on_footer_drop(&mut app, target, &drag);
        assert_eq!(doc(&app), before);
        assert_eq!(undo_steps(&app), undo);
        assert!(!dialog_open(&app, crate::dialogs::confirm::KIND));
    }
}

/// The document and its undo step count.
fn doc_and_steps(app: &VectorcraftApp) -> (Document, usize) {
    (doc(app), undo_steps(app))
}

/// Delete Swatch acts only on rows the document has held unchanged since the drag started: a swatch
/// deleted and made again under its name while it is dragged, a swatch the newest undo step made
/// that an undo takes back before one of that name is made again, and a swatch deleted and brought
/// back by an undo all ask nothing and are kept, also when the new swatch has the same color. A
/// swatch dragged while an undo takes back a step that left it alone is still deleted after
/// asking, and a drag started in another document deletes nothing.
#[test]
fn delete_swatch_skips_rows_replaced_during_the_drag() {
    let mut app = app();
    let key = crate::dialogs::confirm::KIND;
    // Deleted and made again under its name, with the same color.
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    let orange = doc(&app).swatch("Orange").cloned();
    app.run("swatch.delete", json!({"names": ["Orange"]})).unwrap();
    app.run("swatch.new", json!({"name": "Orange", "color": "#f7931e"})).unwrap();
    let replaced = doc_and_steps(&app);
    assert_eq!(replaced.0.swatch("Orange").cloned(), orange, "the new swatch is the same as the one deleted");
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    assert!(!dialog_open(&app, key), "the new swatch of that name asks nothing");
    assert_eq!(doc_and_steps(&app), replaced, "the new swatch of that name is kept");
    // Made by the newest undo step, undone, and made again.
    let glass = json!({"name": "Sea Glass", "color": "#00a99d"});
    app.run("swatch.new", glass.clone()).unwrap();
    let made = doc(&app).swatch("Sea Glass").cloned();
    let drag = rows_drag(&app, "Sea Glass", &["Sea Glass"]);
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert!(doc(&app).swatch("Sea Glass").is_none(), "the undo takes Sea Glass away");
    app.session.execute("swatch.new", &glass).unwrap();
    let replaced = doc_and_steps(&app);
    assert_eq!(replaced.0.swatch("Sea Glass").cloned(), made, "the new swatch is the same as the one undone");
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    assert!(!dialog_open(&app, key), "the new swatch made after the undo asks nothing");
    assert_eq!(doc_and_steps(&app), replaced, "the new swatch made after the undo is kept");
    // Deleted and brought back by an undo.
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    app.session.execute("swatch.delete", &json!({"names": ["Orange"]})).unwrap();
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc_and_steps(&app), replaced, "the undo brings Orange back");
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    assert!(!dialog_open(&app, key), "a swatch brought back by an undo asks nothing");
    // An undo of a step that left the swatch alone.
    app.run("shape.rectangle", json!({"x": 60, "y": 0, "width": 20, "height": 20})).unwrap();
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    app.run("edit.undo", json!({})).unwrap();
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    assert!(dialog_open(&app, key), "a swatch an undo left alone is deleted after asking");
    cancel(&mut app, key);
    // Dragged from this document, dropped while another document with the same swatches is active.
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let other = doc_and_steps(&app);
    assert!(other.0.swatch("Orange").is_some(), "the other document has Orange");
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    assert!(!dialog_open(&app, key), "the other document asks nothing");
    assert_eq!(doc_and_steps(&app), other, "the other document keeps Orange");
}

/// New Swatch duplicates only rows the document has held unchanged since the drag started: a
/// swatch deleted and made again under its name while it is dragged, a swatch the newest undo step
/// made that an undo takes back before one of that name is made again, and a swatch deleted and
/// brought back by an undo between two passes of the panel are not duplicated. A swatch that stays
/// unchanged is.
#[test]
fn new_swatch_skips_rows_replaced_during_the_drag() {
    let mut app = app();
    // Deleted and made again under its name, with the same color.
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    app.run("swatch.delete", json!({"names": ["Orange"]})).unwrap();
    app.run("swatch.new", json!({"name": "Orange", "color": "#f7931e"})).unwrap();
    let replaced = doc_and_steps(&app);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
    assert!(open_dialogs(&app).is_empty(), "the new swatch of that name opens no dialog");
    assert_eq!(doc_and_steps(&app), replaced, "the new swatch of that name is not duplicated");
    // Made by the newest undo step (a batch), undone, and made again.
    let glass = json!({"name": "Sea Glass", "color": "#00a99d"});
    let steps = json!([{"command": "swatch.new", "params": glass}, {"command": "swatch.move", "params": {"name": "Sea Glass", "to": 2}}]);
    app.run("command.batch", json!({"label": "New Swatch", "commands": steps})).unwrap();
    let drag = rows_drag(&app, "Sea Glass", &["Sea Glass"]);
    app.session.execute("edit.undo", &json!({})).unwrap();
    app.session.execute("swatch.new", &glass).unwrap();
    let replaced = doc_and_steps(&app);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
    assert_eq!(doc_and_steps(&app), replaced, "the new swatch made after the undo is not duplicated");
    // Deleted and brought back by an undo, then an edit that clears the redo steps, each seen by a
    // pass of the panel.
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    let PanelDrag::Paint { rows: Some(rows), .. } = &drag else { panic!("a rows drag") };
    for (id, params) in [
        ("swatch.delete", json!({"names": ["Orange"]})),
        ("edit.undo", json!({})),
        ("shape.rectangle", json!({"x": 60, "y": 0, "width": 20, "height": 20})),
    ] {
        app.run(id, params).unwrap();
        dnd::follow(&mut app, rows);
    }
    let restored = doc_and_steps(&app);
    assert!(restored.0.swatch("Orange").is_some(), "the undo brings Orange back");
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
    assert_eq!(doc_and_steps(&app), restored, "a swatch brought back by an undo is not duplicated");
    // A swatch that stays unchanged is duplicated.
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    app.run("shape.rectangle", json!({"x": 90, "y": 0, "width": 20, "height": 20})).unwrap();
    let undo = undo_steps(&app);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
    assert!(doc(&app).swatch("Orange copy").is_some(), "an unchanged swatch is duplicated");
    assert_eq!(undo_steps(&app), undo + 1);
}

/// A drag started before File › Revert replaced the document duplicates and deletes nothing, also
/// when the reverted document holds the same swatches.
#[test]
fn rows_dragged_before_a_revert_are_left_alone() {
    let mut app = app();
    let key = crate::dialogs::confirm::KIND;
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    let at = app.session.active_index().expect("a document");
    let copy = doc(&app);
    assert!(app.session.replace_document(at, copy));
    let reverted = doc_and_steps(&app);
    assert!(reverted.0.swatch("Orange").is_some(), "the reverted document has Orange");
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
    assert_eq!(doc_and_steps(&app), reverted, "the reverted document's Orange is not duplicated");
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    assert!(!dialog_open(&app, key), "the reverted document asks nothing");
    assert_eq!(doc_and_steps(&app), reverted, "the reverted document keeps Orange");
}

/// The rows of a drag running in the drag session are checked after every command the app runs:
/// a swatch deleted and brought back by an undo, then an edit that clears the redo steps, all with
/// no pass of the panel in between, is neither duplicated by New Swatch nor deleted by Delete
/// Swatch.
#[test]
fn rows_dragged_in_the_session_are_checked_after_every_command() {
    use craft::behavior::keyed;
    use craft::ui::contract::ShowCollection as _;
    use craft::ui::list::{List, ListRow};
    use craft::ui::testing::Fixture;

    let mut app = app();
    let payload = rows_drag(&app, "Orange", &["Orange"]);
    // A list row that starts the drag through the drag session, as a row of the panel does.
    let mut fixture = Fixture::new(move |ui| {
        let payload = payload.clone();
        let _ = List::<u32>::new("Drag source").drag_payload(move |_: &ListDrag<u32>| Some(payload.clone())).show_items(
            ui,
            &keyed(&[0u32], |key: &u32| *key),
            &mut |_, _| ListRow::new("Dragged"),
        );
    });
    fixture.room(vec2(240.0, 120.0));
    fixture.settle();
    app.ui_ctx = Some(fixture.ctx().clone());
    let from = fixture.by_label("Dragged").expect("the drag source").center();
    let key = crate::dialogs::confirm::KIND;
    fixture.drag_at_pausing(from, vec2(0.0, 60.0), |f| {
        let drag = craft::ui::runtime::drag::active::<PanelDrag>(f.ctx()).expect("the rows drag");
        for (id, params) in [
            ("swatch.delete", json!({"names": ["Orange"]})),
            ("edit.undo", json!({})),
            ("shape.rectangle", json!({"x": 60, "y": 0, "width": 20, "height": 20})),
        ] {
            app.run(id, params).unwrap();
        }
        let restored = doc_and_steps(&app);
        assert!(restored.0.swatch("Orange").is_some(), "the undo brings Orange back");
        dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
        assert_eq!(doc_and_steps(&app), restored, "a swatch brought back by an undo is not duplicated");
        dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
        assert!(!dialog_open(&app, key), "a swatch brought back by an undo asks nothing");
        assert_eq!(doc_and_steps(&app), restored, "a swatch brought back by an undo is kept");
    });
}

/// A selected swatch dragged onto New Swatch or Delete Swatch carries the selected swatches that
/// the find field hides, which the browser leaves out of the drag, as a click on Delete Swatch
/// takes them too. The copies are selected in panel order. A grabbed swatch outside the selection
/// carries only itself.
#[test]
fn footer_drops_carry_selected_swatches_that_find_hides() {
    let mut app = app();
    let key = crate::dialogs::confirm::KIND;
    app.ui.swatches_panel.show_find = true;
    app.ui.swatches_panel.state.browser.filter = "Orange".into();
    let order = names_of(&app, None);
    let at = |n: &str| order.iter().position(|x| x == n).unwrap_or_else(|| panic!("no swatch {n}"));
    let mut copies = vec![("Lime", "Lime copy"), ("Orange", "Orange copy")];
    copies.sort_by_key(|(n, _)| at(n));
    let copies: Vec<String> = copies.into_iter().map(|(_, c)| c.to_string()).collect();
    // With Find set to Orange, the browser's drag holds only the selected row it shows.
    let drag = rows_drag(&app, "Orange", &["Orange"]);
    select_rows(&mut app, &["Lime", "Orange"]);
    let undo = undo_steps(&app);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
    let d = doc(&app);
    assert!(d.swatch("Orange copy").is_some() && d.swatch("Lime copy").is_some(), "the hidden selected swatch is duplicated too");
    assert_eq!(selected(&app), copies, "both copies are selected, in panel order");
    assert_eq!(undo_steps(&app), undo + 1, "one undo step for both");
    select_rows(&mut app, &["Lime", "Orange"]);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::Delete, &drag);
    assert!(dialog_open(&app, key), "Delete asks first");
    confirm(&mut app, key);
    let d = doc(&app);
    assert!(d.swatch("Orange").is_none() && d.swatch("Lime").is_none(), "the hidden selected swatch is deleted too");
    // A grabbed swatch outside the selection carries only itself.
    let drag = rows_drag(&app, "Orange copy", &["Orange copy"]);
    select_rows(&mut app, &["Lime copy"]);
    dnd::on_footer_drop(&mut app, dnd::FooterTarget::New, &drag);
    let d = doc(&app);
    assert!(d.swatch("Orange copy copy").is_some() && d.swatch("Lime copy copy").is_none(), "only the grabbed swatch is duplicated");
}

#[test]
fn art_dropped_on_the_panel_becomes_a_pattern_swatch() {
    let mut app = app();
    let id = app.run("shape.star", json!({"cx": 50, "cy": 50, "radius1": 20, "radius2": 9, "points": 5})).unwrap()["id"].as_u64().unwrap();
    let before = doc(&app);
    let drag = art_drag(&app, vec![vectorcraft_doc::NodeId(id)]);
    dropped_below(&mut app, drag, none());
    let patterns = app.run("pattern.list", json!({})).unwrap();
    assert_eq!(patterns["patterns"].as_array().map(Vec::len), Some(1), "{patterns}");
    assert_eq!(patterns["editing"], Value::Null, "no pattern editing mode");
    assert_eq!(doc(&app).node(vectorcraft_doc::NodeId(id)), before.node(vectorcraft_doc::NodeId(id)), "the art stays as it was");
}

#[test]
fn swatches_ignore_artwork_from_another_document_with_the_same_object_id() {
    let mut app = app();
    let shape = json!({"x": 10, "y": 10, "width": 20, "height": 20});
    let source = app.run("shape.rectangle", shape.clone()).unwrap()["id"].as_u64().unwrap();
    let drag = art_drag(&app, vec![vectorcraft_doc::NodeId(source)]);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let local = app.run("shape.rectangle", shape).unwrap()["id"].as_u64().unwrap();
    assert_eq!(source, local);

    dropped_below(&mut app, drag.clone(), none());
    assert!(doc(&app).patterns.is_empty(), "foreign artwork cannot create a pattern");

    let star = app.run("shape.star", json!({"cx": 50, "cy": 50, "radius1": 20, "radius2": 9, "points": 5})).unwrap()["id"].as_u64().unwrap();
    let local_drag = art_drag(&app, vec![vectorcraft_doc::NodeId(star)]);
    dropped_below(&mut app, local_drag, none());
    assert_eq!(doc(&app).patterns.len(), 1, "the same document's artwork can create a pattern");
    let before = doc(&app).patterns[0].clone();
    let name = before.name.clone();
    dropped(&mut app, drag, &name, alt());
    assert_eq!(doc(&app).patterns[0].art, before.art, "foreign artwork cannot replace an existing pattern");
}

/// Art released with Alt held over a pattern swatch becomes that pattern's tile art in one undo
/// step: no pattern or swatch is added and the art stays. With Alt over a color swatch, or without
/// Alt over the pattern swatch, the art becomes a new pattern swatch.
#[test]
fn art_alt_dropped_on_a_pattern_swatch_replaces_its_tile_art() {
    let mut app = app();
    let square = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [square], "name": "Dots", "edit": false})).unwrap();
    let id = app.run("shape.star", json!({"cx": 50, "cy": 50, "radius1": 20, "radius2": 9, "points": 5})).unwrap()["id"].as_u64().unwrap();
    let star = vectorcraft_doc::NodeId(id);
    let count = |app: &mut VectorcraftApp| app.run("pattern.list", json!({})).unwrap()["patterns"].as_array().map(Vec::len);
    let tile_art = |app: &VectorcraftApp| app.session.doc().unwrap().doc.pattern("Dots").map(|p| p.art.clone());
    let (before, undo, star_before) = (tile_art(&app), undo_steps(&app), doc(&app).node(star).cloned());
    let drag = art_drag(&app, vec![star]);
    dropped(&mut app, drag.clone(), "Dots", alt());
    let art = tile_art(&app).expect("Dots stays");
    assert_ne!(Some(&art), before.as_ref(), "{}", app.ui.status);
    assert_eq!(art.len(), 1);
    assert_eq!(Some(&art[0].kind), star_before.as_ref().map(|n| &n.kind), "the star is the tile art");
    assert_eq!(count(&mut app), Some(1), "no new pattern");
    assert_eq!(undo_steps(&app), undo + 1, "one undo step");
    assert_eq!(doc(&app).node(star).cloned(), star_before, "the star stays as it was");
    dropped(&mut app, drag.clone(), "Bright Red", alt());
    assert_eq!(count(&mut app), Some(2), "Alt over a color swatch makes a pattern");
    dropped(&mut app, drag, "Dots", none());
    assert_eq!(count(&mut app), Some(3), "a plain drop on a pattern swatch makes a pattern");
    assert_eq!(tile_art(&app), Some(art), "Dots keeps its tile art");
}

/// A paint from a Fill/Stroke proxy, a Recent Colors chip or the Color panel dropped on a grouped
/// swatch becomes a swatch in that group, in its own colour model, as one undo step that paints no art.
#[test]
fn a_paint_dropped_on_the_panel_becomes_a_swatch() {
    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    let (art, undo) = (fill_of(&app, id), undo_steps(&app));
    let rgb = Color::from_hex("#123456").unwrap();
    dropped(&mut app, PanelDrag::paint(Paint::solid(rgb)), "Bright Red", none());
    assert_eq!(names_of(&app, Some("Brights")).last().map(String::as_str), Some("R=18 G=52 B=86"), "into that group");
    // A recent chip's CMYK colour, onto an ungrouped swatch; the same colour again gets another name.
    let count = doc(&app).swatches_iter().count();
    dropped(&mut app, PanelDrag::paint(Paint::solid(cmyk)), "Red", none());
    let first = newest_swatch(&app);
    assert_eq!(first.paint, Paint::solid(cmyk), "the chip's color, still CMYK");
    dropped(&mut app, PanelDrag::paint(Paint::solid(cmyk)), "Red", none());
    assert_ne!(newest_swatch(&app).name, first.name, "another name");
    assert_eq!(doc(&app).swatches_iter().count(), count + 2);
    assert_eq!(undo_steps(&app), undo + 3, "one undo step each");
    assert_eq!(fill_of(&app, id), art, "the drop paints no art");
}

/// A color Alt-dropped on Registration, which can't be edited, becomes a new swatch and leaves
/// Registration as it is.
#[test]
fn a_color_alt_dropped_on_registration_becomes_a_new_swatch() {
    let mut app = app();
    let (_, cmyk) = art_with_two_recent_colors(&mut app);
    let registration = doc(&app).swatch(REGISTRATION).map(|w| w.paint.clone());
    let count = doc(&app).swatches_iter().count();
    dropped(&mut app, PanelDrag::paint(Paint::solid(cmyk)), REGISTRATION, alt());
    let d = doc(&app);
    assert_eq!(d.swatches_iter().count(), count + 1, "{}", app.ui.status);
    assert_eq!(d.swatches.last().map(|w| w.paint.clone()), Some(Paint::solid(cmyk)));
    assert_eq!(d.swatch(REGISTRATION).map(|w| w.paint.clone()), registration, "Registration is unchanged");
}

/// Of two Recent Colors chips that draw the same color, the one clicked paints the art, in its own model.
#[test]
fn a_recent_color_chip_paints_its_own_color_when_another_chip_draws_the_same() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "color": {"c": 10, "m": 60, "y": 20, "k": 5}, "keepModel": true})).unwrap();
    let cmyk = app.session.recent_colors[0];
    let hex = cmyk.to_hex();
    app.run("paint.setFill", json!({"ids": [id], "color": hex})).unwrap();
    assert_eq!(app.session.recent_colors[..2], [Color::from_hex(&hex).unwrap(), cmyk], "two chips of one drawn color");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click_role("C 10% M 60% Y 20% K 5%", Role::LIST_BOX_OPTION);
    assert_eq!(fill_of(&panel.app(), vectorcraft_doc::NodeId(id)), Some(Paint::solid(cmyk)), "the second chip's CMYK color");
}

/// A secondary click on a Recent Colors chip paints the selection with its color, as a click does.
#[test]
fn a_secondary_click_on_a_recent_color_chip_paints_its_color() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.secondary_click(&chip_name(&cmyk));
    assert_eq!(fill_of(&panel.app(), id), Some(Paint::solid(cmyk)), "the chip's CMYK color");
}

/// A secondary release picks a recent color only when its press began on that same cell.
#[test]
fn recent_colors_reject_secondary_releases_from_elsewhere() {
    use crate::tests::panel_harness::Panel;
    use egui::{Event, Modifiers, PointerButton};

    for same_frame in [false, true] {
        for from_other_cell in [false, true] {
            let mut app = app();
            let (id, cmyk) = art_with_two_recent_colors(&mut app);
            app.run("select.set", json!({"ids": [id.0]})).unwrap();
            let mut panel = Panel::new(app, show);
            let before = fill_of(&panel.app(), id);
            let chip = panel.rect(&chip_name(&cmyk));
            let to = egui::pos2(chip.left() + 0.5, chip.center().y);
            let from = if from_other_cell {
                let other = panel.rect(&chip_name(&panel.app().session.recent_colors[0]));
                egui::pos2(other.right() - 0.5, other.center().y)
            } else {
                egui::pos2(chip.left() - 0.5, chip.center().y)
            };
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            let press = vec![Event::PointerMoved(from), button(from, true)];
            let release = vec![Event::PointerMoved(to), button(to, false)];
            if same_frame {
                panel.frame_with(press.into_iter().chain(release).collect());
            } else {
                panel.frame_with(press);
                panel.frame_with(release);
            }
            panel.frame();
            assert_eq!(fill_of(&panel.app(), id), before, "same frame: {same_frame}, other cell: {from_other_cell}");
            panel.secondary_click(&chip_name(&cmyk));
            assert_eq!(fill_of(&panel.app(), id), Some(Paint::solid(cmyk)), "a later click still picks");
        }
    }
}

/// Losing the pointer or window focus cancels a recent-color press; a later release cannot revive it.
#[test]
fn recent_colors_cancel_interrupted_secondary_presses() {
    use crate::tests::panel_harness::Panel;
    use egui::{Event, Modifiers, PointerButton};

    for cancel in [Event::PointerGone, Event::WindowFocused(false)] {
        let mut app = app();
        let (id, cmyk) = art_with_two_recent_colors(&mut app);
        app.run("select.set", json!({"ids": [id.0]})).unwrap();
        let mut panel = Panel::new(app, show);
        let before = fill_of(&panel.app(), id);
        let at = panel.rect(&chip_name(&cmyk)).center();
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![Event::PointerMoved(at), button(true)]);
        panel.frame_with(vec![cancel.clone()]);
        panel.frame_with(vec![Event::WindowFocused(true), Event::PointerMoved(at), button(false)]);
        panel.frame();
        assert_eq!(fill_of(&panel.app(), id), before, "{cancel:?}");
        panel.secondary_click(&chip_name(&cmyk));
        assert_eq!(fill_of(&panel.app(), id), Some(Paint::solid(cmyk)), "a new click works after {cancel:?}");
    }
}

/// The index remembered on press does not identify a different color after the list changes.
#[test]
fn recent_colors_do_not_pick_a_replacement_cell_on_secondary_release() {
    use crate::tests::panel_harness::Panel;
    use egui::{Event, Modifiers, PointerButton};

    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    let before = fill_of(&panel.app(), id);
    let at = panel.rect(&chip_name(&cmyk)).center();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    panel.frame_with(vec![Event::PointerMoved(at), button(true)]);
    let replacement = Color::rgb(0.0, 1.0, 0.0);
    panel.app().session.recent_colors[1] = replacement;
    panel.frame_with(vec![button(false)]);
    panel.frame();
    assert_eq!(fill_of(&panel.app(), id), before, "the release does not pick the replacement color");
    panel.secondary_click(&chip_name(&replacement));
    assert_eq!(fill_of(&panel.app(), id), Some(Paint::solid(replacement)), "a new click picks the replacement color");
}

/// Recent Colors is shared across documents, but a press in one document cannot paint another on release.
#[test]
fn recent_colors_do_not_carry_a_secondary_press_into_another_document() {
    use crate::tests::panel_harness::Panel;
    use egui::{Event, Modifiers, PointerButton};

    let mut app = app();
    let (first, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let (second, _) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [second.0]})).unwrap();
    assert!(app.session.set_active(0));
    app.run("select.set", json!({"ids": [first.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    let at = panel.rect(&chip_name(&cmyk)).center();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    panel.frame_with(vec![Event::PointerMoved(at), button(true)]);
    assert!(panel.app().session.set_active(1));
    panel.frame();
    let before = fill_of(&panel.app(), second);
    panel.frame_with(vec![button(false)]);
    panel.frame();
    assert_eq!(fill_of(&panel.app(), second), before, "a release in another document changes no paint");
    panel.secondary_click(&chip_name(&cmyk));
    assert_eq!(fill_of(&panel.app(), second), Some(Paint::solid(cmyk)), "a new click in that document picks");
}

/// A press on another layer cannot pick the cell underneath, even if that layer closes before release.
#[test]
fn recent_colors_do_not_pick_through_another_layer() {
    use crate::tests::panel_harness::Panel;
    use egui::{Event, Modifiers, PointerButton};

    const OVERLAY: &str = "recent-color-test-overlay";

    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        show(app, ui);
        if ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::unique(OVERLAY))).unwrap_or(true) {
            egui::Area::new(egui::Id::unique(OVERLAY)).order(egui::Order::Foreground).fixed_pos(egui::Pos2::ZERO).show(ui.ctx(), |ui| {
                ui.allocate_exact_size(egui::vec2(500.0, 500.0), egui::Sense::click());
            });
        }
    });
    let before = fill_of(&panel.app(), id);
    let at = panel.rect(&chip_name(&cmyk)).center();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    panel.frame_with(vec![Event::PointerMoved(at), button(true)]);
    panel.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(OVERLAY), false));
    panel.frame();
    panel.frame_with(vec![button(false)]);
    panel.frame();
    assert_eq!(fill_of(&panel.app(), id), before, "closing the overlay does not transfer its press to the cell");
    panel.secondary_click(&chip_name(&cmyk));
    assert_eq!(fill_of(&panel.app(), id), Some(Paint::solid(cmyk)), "a new click after the overlay closes picks");
}

/// Enabling a row while a button is held does not give it the press made while it was disabled.
#[test]
fn recent_colors_do_not_pick_when_disabled() {
    use crate::tests::panel_harness::Panel;
    use egui::{Event, Modifiers, PointerButton};

    const ENABLED: &str = "recent-color-test-enabled";

    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        let enabled = ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::unique(ENABLED))).unwrap_or(false);
        ui.add_enabled_ui(enabled, |ui| show(app, ui));
    });
    let before = fill_of(&panel.app(), id);
    let at = panel.rect(&chip_name(&cmyk)).center();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    panel.frame_with(vec![Event::PointerMoved(at), button(true)]);
    panel.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(ENABLED), true));
    panel.frame();
    panel.frame_with(vec![button(false)]);
    panel.frame();
    assert_eq!(fill_of(&panel.app(), id), before, "enabling the row does not adopt a disabled press");
    panel.secondary_click(&chip_name(&cmyk));
    assert_eq!(fill_of(&panel.app(), id), Some(Paint::solid(cmyk)), "a new click on the enabled row picks");
}

/// Releasing outside consumes the remembered press, so a stray release on the cell cannot complete it later.
#[test]
fn recent_colors_consume_secondary_presses_released_outside() {
    use crate::tests::panel_harness::Panel;
    use egui::{Event, Modifiers, PointerButton};

    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    let before = fill_of(&panel.app(), id);
    let at = panel.rect(&chip_name(&cmyk)).center();
    let outside = egui::pos2(700.0, 700.0);
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    panel.frame_with(vec![Event::PointerMoved(at), button(at, true)]);
    assert_eq!(fill_of(&panel.app(), id), before, "pressing alone does not pick");
    panel.frame_with(vec![Event::PointerMoved(outside), button(outside, false)]);
    panel.frame_with(vec![Event::PointerMoved(at), button(at, false)]);
    panel.frame();
    assert_eq!(fill_of(&panel.app(), id), before, "the canceled gesture stays canceled");
    panel.frame_with(vec![button(at, true), button(at, false)]);
    panel.frame();
    assert_eq!(fill_of(&panel.app(), id), Some(Paint::solid(cmyk)), "a complete click within one frame picks");
}

/// A measuring pass shares the row's ID and input, but must leave its press for the drawing pass.
#[test]
fn recent_colors_keep_a_secondary_press_through_a_measuring_pass() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        let id = ui.scope_id().with("measured-recent-colors");
        for sizing in [true, false] {
            let builder = egui::UiBuilder::new().scope_id(id);
            let builder = if sizing { builder.sizing_pass().invisible() } else { builder };
            let mut row = ui.new_child(builder);
            if let Some(color) = super::super::recent_colors(app, &mut row, None)
                && !sizing
            {
                super::super::color_guide::choose_base(app, color);
                apply_click(app, &row, json!({"color": color_json(&color)}));
            }
        }
    });
    panel.secondary_click(&chip_name(&cmyk));
    assert_eq!(fill_of(&panel.app(), id), Some(Paint::solid(cmyk)), "measuring does not consume the drawing pass's click");
}

/// Returning to the pressed cell after a drag still does not count as a click.
#[test]
fn recent_colors_do_not_pick_after_a_secondary_drag_returns_to_the_cell() {
    use crate::tests::panel_harness::Panel;
    use egui::{Event, Modifiers, PointerButton};

    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    let before = fill_of(&panel.app(), id);
    let at = panel.rect(&chip_name(&cmyk)).center();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    panel.frame_with(vec![Event::PointerMoved(at), button(true)]);
    panel.frame_with(vec![Event::PointerMoved(at + egui::vec2(100.0, 0.0))]);
    panel.frame_with(vec![Event::PointerMoved(at), button(false)]);
    panel.frame();
    assert_eq!(fill_of(&panel.app(), id), before, "a drag is not a click even if it returns to the cell");
}

/// Recent Colors draws its cells no larger than the panel's swatch tiles, at one size in a wide panel and a narrow one,
/// and a full list wraps inside the panel instead of stretching or growing its cells.
#[test]
fn recent_color_cells_fit_the_swatch_tiles_and_wrap_inside_the_panel() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let (app, recent) = app_with_full_recent_colors();
    let mut panel = Panel::new(app, show);
    let mut sizes = Vec::new();
    for room in [vec2(1100.0, 700.0), vec2(260.0, 700.0)] {
        panel.room(room);
        panel.frame();
        let swatch = panel.rect_role("Green, #39b54a", Role::LIST_ITEM);
        let first = panel.rect_role(&recent[0], Role::LIST_BOX_OPTION);
        let last = panel.rect_role(&recent[recent.len() - 1], Role::LIST_BOX_OPTION);
        let over = first.size() - swatch.size();
        assert!(over.max_elem() <= 0.5, "at {room:?} a recent cell {first:?} is no larger than a swatch tile {swatch:?}");
        assert!((last.size() - first.size()).abs().max_elem() <= 0.5, "at {room:?} every recent cell has one size");
        let row = panel.rect_role("Recent Colors", Role::LIST_BOX);
        assert!(row.max.x <= room.x && last.max.x <= row.max.x + 0.5, "at {room:?} the row {row:?} stays inside the panel");
        sizes.push(first.size());
    }
    assert!((sizes[0] - sizes[1]).abs().max_elem() <= 0.5, "a wide panel does not stretch the cells: {sizes:?}");
    // The narrow panel wraps the list onto more than one line.
    let first = panel.rect_role(&recent[0], Role::LIST_BOX_OPTION);
    let last = panel.rect_role(&recent[recent.len() - 1], Role::LIST_BOX_OPTION);
    assert!(last.min.y >= first.max.y, "the list wraps: first {first:?}, last {last:?}");
}

/// In a Fill/Stroke chip popover, which takes its width from its content, a full Recent Colors list wraps after as
/// many cells as the grid has columns instead of widening the popover to one row of every color.
#[test]
fn recent_colors_wrap_at_the_grid_width_in_the_popover() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let (app, recent) = app_with_full_recent_colors();
    let mut panel = Panel::new(app, popover);
    panel.room(vec2(1600.0, 900.0));
    panel.frame();
    let cell = |i: usize| panel.rect_role(&recent[i], Role::LIST_BOX_OPTION);
    let columns = usize::from(POPOVER_COLUMNS);
    let (first, end, next) = (cell(0), cell(columns - 1), cell(columns));
    assert!((end.center().y - first.center().y).abs() <= 0.5, "the first {columns} cells share a line: {first:?}, {end:?}");
    assert!(next.min.y >= first.max.y, "cell {columns} starts the next line: {next:?} under {first:?}");
    assert!((next.min.x - first.min.x).abs() <= 0.5, "the next line starts under the first cell: {next:?}, {first:?}");
}

/// In the panel and the popover, the Fill/Stroke pair and the view buttons share the first row, the pair at its start
/// and the buttons at its end, with no row of their own above the swatches. The find field, when it shows, stands
/// between them and leaves both in view.
#[test]
fn the_view_buttons_stand_at_the_end_of_the_fill_stroke_row() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for (surface, draw) in [("panel", show as fn(&mut VectorcraftApp, &mut Ui)), ("popover", popover)] {
        for (width, find) in [(220.0, false), (220.0, true), (600.0, false), (600.0, true)] {
            let mut app = app();
            app.ui.swatches_show_recent_colors = false;
            app.ui.swatches_panel.show_find = find;
            let mut panel = Panel::new(app, draw);
            panel.room(vec2(width, 500.0));
            panel.frame();
            let names = crate::panels::proxy_names(panel.ctx());
            let at = format!("{surface}, {width} wide, find field {find}");
            let pair = panel.rect(&names[0]).union(panel.rect(&names[1]));
            let (grid, list) = (panel.rect("Grid View"), panel.rect("List View"));
            let corner = panel.rect(&names[3]);
            assert!(grid.center().y > corner.top() && grid.center().y < pair.bottom(), "{at}: {grid:?} is on the row of {pair:?}");
            assert!(list.center().y > corner.top() && list.center().y < pair.bottom(), "{at}: {list:?} is on the row of {pair:?}");
            assert!(pair.right() < grid.left() && grid.right() <= list.left(), "{at}: the pair leads and the buttons follow");
            let (start, end) = (corner.left().min(pair.left()), width - list.right());
            assert!(start >= 0.0 && end >= 0.0 && (start - end).abs() <= 3.0, "{at}: the row spans the panel, {start} and {end} from its edges");
            let swatches = panel.rect_role("[None], No Color", Role::LIST_ITEM);
            assert!(swatches.top() - pair.bottom() < grid.height(), "{at}: no row between the pair and the swatches: {swatches:?}");
            let mut toolbar = pair.union(corner).union(panel.rect(&names[2])).union(grid).union(list);
            if find {
                let field = panel.rect("Search");
                toolbar = toolbar.union(field);
                assert!(pair.right() <= field.left() && field.right() <= grid.left(), "{at}: the find field {field:?} is between them");
            }
            assert!(swatches.top() >= toolbar.bottom(), "{at}: {swatches:?} starts below the complete toolbar row {toolbar:?}");
        }
    }
}

/// The Fill chip's actual popover sizes itself around the complete toolbar, using its own find field and Recent
/// Colors settings rather than the docked panel's settings.
#[test]
fn the_fill_chip_popover_keeps_the_toolbar_inside_its_bounds() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for (find, recent) in [(false, false), (true, false), (true, true)] {
        let mut app = app();
        let (_, color) = art_with_two_recent_colors(&mut app);
        app.ui.swatches_panel.show_find = !find;
        app.ui.swatches_show_recent_colors = !recent;
        super::super::popup_view::with(&mut app, |app| {
            app.ui.swatches_panel.show_find = find;
            app.ui.swatches_show_recent_colors = recent;
        });
        let mut panel = Panel::new(app, super::super::properties::show);
        panel.click("Fill");
        panel.frame();
        let names = crate::panels::proxy_names(panel.ctx());
        let at = format!("Fill popover, find field {find}, Recent Colors {recent}");
        let bounds = panel.rect_role("Fill", Role::DIALOG);
        let pair = panel.rect_role(&names[0], Role::RADIO_BUTTON).union(panel.rect_role(&names[1], Role::RADIO_BUTTON));
        let corner = panel.rect(&names[3]);
        let (grid, list) = (panel.rect("Grid View"), panel.rect("List View"));
        assert!(grid.center().y > corner.top() && grid.center().y < pair.bottom(), "{at}: Grid View shares the pair's row");
        assert!(list.center().y > corner.top() && list.center().y < pair.bottom(), "{at}: List View shares the pair's row");
        assert!(pair.right() < grid.left() && grid.right() <= list.left(), "{at}: the pair leads and the buttons follow");
        let mut toolbar = pair.union(corner).union(panel.rect(&names[2])).union(grid).union(list);
        assert_eq!(panel.shows("Search"), find, "{at}: the popover uses its own find setting");
        if find {
            let field = panel.rect("Search");
            toolbar = toolbar.union(field);
            assert!(pair.right() <= field.left() && field.right() <= grid.left(), "{at}: the find field stays between the pair and buttons");
        }
        assert!(bounds.contains_rect(toolbar), "{at}: the complete toolbar {toolbar:?} fits inside the rendered popover {bounds:?}");
        assert!(panel.seen_rect_role("Grid View", Role::RADIO_BUTTON).is_some_and(|seen| seen.contains_rect(grid)), "{at}: no clip cuts Grid View");
        assert!(panel.seen_rect_role("List View", Role::RADIO_BUTTON).is_some_and(|seen| seen.contains_rect(list)), "{at}: no clip cuts List View");
        let swatches = panel.rect_role("[None], No Color", Role::LIST_ITEM);
        assert!(swatches.top() >= toolbar.bottom(), "{at}: the swatches start below the complete toolbar");
        assert_eq!(panel.shows_role("Recent Colors", Role::LIST_BOX), recent, "{at}: the popover uses its own Recent Colors setting");
        if recent {
            let chip = panel.rect_role(&chip_name(&color), Role::LIST_BOX_OPTION);
            assert!(chip.top() >= toolbar.bottom() && swatches.top() >= chip.bottom(), "{at}: Recent Colors stands between the toolbar and swatches");
        } else {
            assert!(swatches.top() - pair.bottom() < grid.height(), "{at}: no extra row between the pair and swatches");
        }
    }
}

/// Recent Colors stands between the row of the pair and the view buttons and the swatches, starting where the swatches
/// start.
#[test]
fn recent_colors_stand_between_the_fill_stroke_row_and_the_swatches() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), popover] {
        let mut app = app();
        art_with_two_recent_colors(&mut app);
        let name = chip_name(&app.session.recent_colors[0]);
        let panel = Panel::new(app, draw);
        let names = crate::panels::proxy_names(panel.ctx());
        let (stroke, list) = (panel.rect(&names[1]), panel.rect("List View"));
        let chip = panel.rect_role(&name, Role::LIST_BOX_OPTION);
        let swatch = panel.rect_role("[None], No Color", Role::LIST_ITEM);
        assert!(chip.top() >= stroke.bottom() && chip.top() >= list.bottom(), "{chip:?} is under {stroke:?} and {list:?}");
        assert!(swatch.top() >= chip.bottom(), "{swatch:?} is under {chip:?}");
        assert!((chip.left() - swatch.left()).abs() <= 1.0, "{chip:?} starts in the column of {swatch:?}");
    }
}

/// The pair in the panel's first row works: its wells and Swap button run their commands, a swatch dropped on the
/// well behind paints it, and the view buttons change the view.
#[test]
fn the_pair_and_the_view_buttons_work_in_their_shared_row() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::patterns::presets::PresetView;

    let mut panel = Panel::new(app(), show);
    panel.app().run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    panel.app().run("paint.setStroke", json!({"color": "#0000ff"})).unwrap();
    panel.frame();
    let names = crate::panels::proxy_names(panel.ctx());
    let paints = |panel: &Panel| {
        let app = panel.app();
        (app.session.paint.fill.clone(), app.session.paint.stroke.clone())
    };
    let (fill, stroke) = paints(&panel);
    panel.click(&names[2]);
    assert_eq!(paints(&panel), (stroke, fill), "Swap exchanges the two paints once");
    // Each well's outer corner shows while the other well is in front. Setting the stroke made the stroke active.
    assert!(!panel.app().session.fill_active, "the stroke's well is in front");
    panel.click_at(panel.rect(&names[0]).left_top() + vec2(2.0, 2.0));
    assert!(panel.app().session.fill_active, "a click on the fill's well brings it forward");
    panel.click_at(panel.rect(&names[1]).right_bottom() - vec2(2.0, 2.0));
    assert!(!panel.app().session.fill_active, "a click on the stroke's well brings it forward");
    panel.click_at(panel.rect(&names[0]).left_top() + vec2(2.0, 2.0));
    assert!(panel.app().session.fill_active, "a click on the fill's well brings it forward");
    let corner = panel.rect(&names[1]).right_bottom() - vec2(2.0, 2.0);
    let swatch = panel.rect_role("Green, #39b54a", Role::LIST_ITEM).center();
    panel.drag_between(swatch, corner, egui::Modifiers::NONE);
    let (_, dropped) = paints(&panel);
    assert_eq!(dropped.color().map(|c| c.to_hex()), Some("#39b54a".into()), "the dropped swatch paints the stroke");
    panel.click("List View");
    assert_eq!(panel.app().ui.swatches_panel.state.browser.view, PresetView::List);
    panel.click("Grid View");
    assert_eq!(panel.app().ui.swatches_panel.state.browser.view, PresetView::Grid);
}

/// A Fill well with the keyboard focus keeps it when another document shows: the pair's row is the same for every
/// document, while the swatch rows are each document's own.
#[test]
fn the_focused_fill_well_keeps_the_focus_when_another_document_shows() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let mut panel = Panel::new(app, show);
    let names = crate::panels::proxy_names(panel.ctx());
    // The wells are Tab stops; their pointer sense does not request keyboard focus.
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    assert!(panel.focused_role(&names[0], Role::RADIO_BUTTON), "Tab focuses the active fill's well");
    panel.app().run("document.activate", json!({"index": 0})).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.focused_role(&names[0], Role::RADIO_BUTTON), "the fill's well keeps the focus in the other document");
}

/// The app with a filled rectangle whose fill changed more times than Recent Colors keeps; → it and the recent
/// colors' hex names, newest first.
fn app_with_full_recent_colors() -> (VectorcraftApp, Vec<String>) {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    for i in 0..40u32 {
        app.run("paint.setFill", json!({"ids": [id], "color": format!("#{:02x}40{:02x}", i * 6, 255 - i * 6)})).unwrap();
    }
    let recent: Vec<String> = app.session.recent_colors.iter().map(Color::to_hex).collect();
    assert!(recent.len() > 20, "a long recent list: {}", recent.len());
    (app, recent)
}

/// The name of the Recent Colors chip of `color`: its values in its own model.
fn chip_name(color: &Color) -> String {
    crate::panels::libraries::own_value(color)
}

/// A rectangle filled with a CMYK color and then an RGB one, so Recent Colors holds the RGB color
/// first and the CMYK one second; → its id and the CMYK color.
fn art_with_two_recent_colors(app: &mut VectorcraftApp) -> (vectorcraft_doc::NodeId, Color) {
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "color": {"c": 10, "m": 60, "y": 20, "k": 5}, "keepModel": true})).unwrap();
    app.run("paint.setFill", json!({"ids": [id], "color": "#2050a0"})).unwrap();
    let cmyk = app.session.recent_colors[1];
    assert!(matches!(cmyk, Color::Cmyk { .. }), "the second recent color is CMYK: {cmyk:?}");
    (vectorcraft_doc::NodeId(id), cmyk)
}

/// The fill of art `id`.
fn fill_of(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> Option<Paint> {
    app.session.doc().unwrap().doc.node(id).map(|n| n.appearance.fill_paint())
}

/// The newest ungrouped swatch.
fn newest_swatch(app: &VectorcraftApp) -> Swatch {
    app.session.doc().unwrap().doc.swatches.last().cloned().expect("a swatch")
}

/// How many swatches are spot colors.
fn spot_count(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.swatches_iter().filter(|w| w.spot).count()
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

/// A color Cmd/Ctrl-dropped on the panel becomes a global spot color swatch in the color's own
/// model, in the group it is dropped into, as one undo step that paints no art; without the
/// modifier it stays a process color.
#[test]
fn a_color_cmd_dropped_on_the_panel_becomes_a_spot_swatch() {
    let mut app = app();
    let (id, cmyk) = art_with_two_recent_colors(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let (art, undo) = (fill_of(&app, id), undo_steps(&app));
    let rgb = Color::from_hex("#123456").unwrap();
    dropped(&mut app, PanelDrag::paint(Paint::solid(rgb)), "Bright Red", cmd());
    let d = doc(&app);
    let made = names_of(&app, Some("Brights")).last().and_then(|n| d.swatch(n).cloned()).expect("a swatch");
    assert_eq!((made.paint, made.spot, made.global), (Paint::solid(rgb), true, true), "{}", app.ui.status);
    assert_eq!(undo_steps(&app), undo + 1, "one undo step");
    assert_eq!(fill_of(&app, id), art, "the drop paints no art");
    // A CMYK chip in an RGB document: a CMYK spot color.
    dropped(&mut app, PanelDrag::paint(Paint::solid(cmyk)), "Red", cmd());
    let newest = newest_swatch(&app);
    assert_eq!((newest.paint, newest.spot), (Paint::solid(cmyk), true), "{}", app.ui.status);
    // Without the modifier: a process color.
    let spots = spot_count(&app);
    dropped(&mut app, PanelDrag::paint(Paint::solid(Color::from_hex("#654321").unwrap())), "Red", none());
    let newest = newest_swatch(&app);
    assert_eq!((newest.spot, newest.global, spot_count(&app)), (false, false, spots));
    // An RGB color in a CMYK document stays RGB; the document stays CMYK.
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    dropped(&mut app, PanelDrag::paint(Paint::solid(rgb)), "Red", cmd());
    let newest = newest_swatch(&app);
    assert_eq!((newest.paint, newest.spot), (Paint::solid(rgb), true), "{}", app.ui.status);
    assert_eq!(doc(&app).color_mode, vectorcraft_doc::ColorMode::Cmyk);
    let count = doc(&app).swatches_iter().count();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(doc(&app).swatches_iter().count(), count - 1);
}

/// A color Cmd/Ctrl-dropped away from any row becomes an ungrouped spot color swatch.
#[test]
fn a_color_cmd_dropped_on_empty_list_space_becomes_a_spot_swatch() {
    let mut app = app();
    let count = doc(&app).swatches_iter().count();
    let rgb = Color::from_hex("#123456").unwrap();
    dropped_below(&mut app, PanelDrag::paint(Paint::solid(rgb)), cmd());
    let newest = newest_swatch(&app);
    assert_eq!((newest.paint, newest.spot, newest.global), (Paint::solid(rgb), true, true), "{}", app.ui.status);
    assert_eq!(doc(&app).swatches_iter().count(), count + 1);
}

/// Cmd/Ctrl makes a spot color only of a solid color dragged from elsewhere: a gradient and
/// Registration make no spot color, and swatches dragged within the panel move.
#[test]
fn a_cmd_drop_of_other_paints_or_rows_makes_no_spot_color() {
    let mut app = app();
    let spots = spot_count(&app);
    let count = doc(&app).swatches_iter().count();
    let stops =
        vec![vectorcraft_color::GradientStop::new(0.0, Color::from_hex("#ff0000").unwrap()), vectorcraft_color::GradientStop::new(1.0, Color::WHITE)];
    let grad = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::new(GradientKind::Radial, stops))));
    dropped(&mut app, PanelDrag::paint(grad), "Red", cmd());
    assert!(matches!(newest_swatch(&app).paint, Paint::Gradient(_)), "a gradient swatch: {}", app.ui.status);
    assert_eq!((doc(&app).swatches_iter().count(), spot_count(&app)), (count + 1, spots));
    dropped(&mut app, PanelDrag::paint(Paint::registration()), "Red", cmd());
    assert_eq!(spot_count(&app), spots, "Registration makes no spot color");
    // A swatch dragged with Cmd/Ctrl within the panel moves.
    let count = doc(&app).swatches_iter().count();
    let drag = rows_drag(&app, "Lime", &["Lime"]);
    dropped(&mut app, drag, "Red", cmd());
    let n = names_of(&app, None);
    assert_eq!(n[n.iter().position(|x| x == "Red").unwrap() - 1], "Lime", "{}", app.ui.status);
    assert_eq!((doc(&app).swatches_iter().count(), spot_count(&app)), (count, spots));
}

/// A tint of a global color Cmd/Ctrl-dropped becomes a new spot color of the tinted color, and its
/// base stays as it is. With Alt also held, a color dropped on a solid swatch replaces it; dropped on
/// a tint swatch, which only takes a new name, it becomes a spot color.
#[test]
fn cmd_drops_of_tints_and_with_alt_follow_the_replacement_rule() {
    let mut app = app();
    app.run("swatch.edit", json!({"name": "Orange", "global": true})).unwrap();
    app.run("swatch.new", json!({"swatch": "Orange", "tint": 40})).unwrap();
    let orange = doc(&app).swatch("Orange").cloned();
    let tint = doc(&app).tint_paint("Orange", 0.4).expect("a tint of Orange");
    let shown = tint.color().expect("a color");
    dropped(&mut app, PanelDrag::paint(tint), "Red", cmd());
    let newest = newest_swatch(&app);
    assert_eq!((newest.paint, newest.spot, newest.global), (Paint::solid(shown), true, true), "{}", app.ui.status);
    assert_eq!(doc(&app).swatch("Orange").cloned(), orange, "Orange is unchanged");
    // Cmd/Ctrl and Alt on a solid swatch: it takes the color, and no swatch is added.
    let count = doc(&app).swatches_iter().count();
    let blue = Color::from_hex("#2040c0").unwrap();
    dropped(&mut app, PanelDrag::paint(Paint::solid(blue)), "Red", cmd_alt());
    let red = doc(&app).swatch("Red").cloned().expect("Red");
    assert_eq!((red.paint.color(), red.spot), (Some(blue), false), "{}", app.ui.status);
    assert_eq!(doc(&app).swatches_iter().count(), count);
    // Cmd/Ctrl and Alt on a tint swatch: a new spot color, the tint swatch unchanged.
    let green = Color::from_hex("#20a040").unwrap();
    dropped(&mut app, PanelDrag::paint(Paint::solid(green)), "Orange 40%", cmd_alt());
    let newest = newest_swatch(&app);
    assert_eq!((newest.paint, newest.spot), (Paint::solid(green), true), "{}", app.ui.status);
    assert!(doc(&app).swatch("Orange 40%").is_some_and(|w| w.tint_of().is_some()));
}

/// A tint dragged from Orange keeps the color the drag showed when Orange changes before the drop:
/// Cmd/Ctrl makes a spot color of it, Cmd/Ctrl+Alt on a solid swatch gives it that color, and Alt alone
/// sends the tint as it is, so the swatch takes the tint of Orange as it is at the drop.
#[test]
fn a_dropped_tint_follows_the_captured_color_only_with_cmd() {
    let mut app = app();
    app.run("swatch.edit", json!({"name": "Orange", "global": true})).unwrap();
    app.run("swatch.new", json!({"swatch": "Orange", "tint": 40})).unwrap();
    let tint = doc(&app).tint_paint("Orange", 0.4).expect("a tint of Orange");
    let shown = tint.color().expect("a color");
    app.run("swatch.edit", json!({"name": "Orange", "paint": {"color": "#2040c0"}})).unwrap();
    let now = doc(&app).tint_paint("Orange", 0.4).and_then(|p| p.color()).expect("a tint of Orange");
    assert_ne!(now, shown);
    dropped(&mut app, PanelDrag::paint(tint.clone()), "Red", cmd());
    let newest = newest_swatch(&app);
    assert_eq!((newest.paint, newest.spot), (Paint::solid(shown), true), "{}", app.ui.status);
    dropped(&mut app, PanelDrag::paint(tint.clone()), "Red", cmd_alt());
    assert_eq!(doc(&app).swatch("Red").and_then(|w| w.paint.color()), Some(shown), "{}", app.ui.status);
    dropped(&mut app, PanelDrag::paint(tint), "Red", alt());
    assert_eq!(doc(&app).swatch("Red").and_then(|w| w.paint.color()), Some(now), "{}", app.ui.status);
}

#[test]
fn alt_dropping_a_gradient_on_a_gradient_swatch_replaces_it() {
    let mut app = app();
    let grad = |c: &str| {
        let stops =
            vec![vectorcraft_color::GradientStop::new(0.0, Color::from_hex(c).unwrap()), vectorcraft_color::GradientStop::new(1.0, Color::WHITE)];
        Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::new(GradientKind::Radial, stops))))
    };
    let count = doc(&app).swatches_iter().count();
    dropped(&mut app, PanelDrag::paint(grad("#ff0000")), "Ocean", alt());
    let d = doc(&app);
    let Some(Paint::Gradient(g)) = d.swatch("Ocean").map(|w| &w.paint) else { panic!("Ocean is a gradient") };
    assert_eq!((g.gradient.kind, d.swatches_iter().count()), (GradientKind::Radial, count), "replaced, not added");
    // On a swatch of another kind, it becomes a new swatch.
    dropped(&mut app, PanelDrag::paint(grad("#00ff00")), "Red", alt());
    assert_eq!(doc(&app).swatches_iter().count(), count + 1);
    assert!(doc(&app).swatch("Red").is_some_and(|w| w.paint.color().is_some()));
    // A tint swatch only takes a new name, so a color Alt-dropped on one becomes a new swatch.
    app.run("swatch.edit", json!({"name": "Orange", "global": true})).unwrap();
    app.run("swatch.new", json!({"swatch": "Orange", "tint": 40})).unwrap();
    dropped(&mut app, PanelDrag::paint(Paint::solid(Color::from_hex("#123456").unwrap())), "Orange 40%", alt());
    let d = doc(&app);
    assert_eq!(d.swatches_iter().count(), count + 3, "{}", app.ui.status);
    assert!(d.swatch("Orange 40%").is_some_and(|w| w.tint_of().is_some()));
}

#[test]
fn alt_dragging_a_swatch_onto_another_of_its_kind_replaces_its_color() {
    let mut app = app();
    app.run("swatch.edit", json!({"name": "Orange", "global": true})).unwrap();
    app.run("swatch.new", json!({"swatch": "Orange", "tint": 40})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Orange"})).unwrap();
    let (before, undo) = (names_of(&app, None), undo_steps(&app));
    let red = doc(&app).swatch("Red").and_then(|w| w.paint.color()).unwrap();
    let drag = rows_drag(&app, "Red", &["Red"]);
    dropped(&mut app, drag, "Orange", alt());
    let d = doc(&app);
    let orange = d.swatch("Orange").expect("Orange keeps its name");
    assert_eq!((orange.paint.color(), orange.global), (Some(red), true), "Orange takes Red's color");
    assert_eq!(names_of(&app, None), before, "Red stays and Orange keeps its place");
    assert_eq!(undo_steps(&app), undo + 1);
    let fill = d.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.fill_paint();
    assert_eq!(fill.color(), Some(red), "art linked to Orange takes the new color");
    // A gradient dropped on a color, and a swatch dropped without Alt, move as before.
    let drag = rows_drag(&app, "Sunset", &["Sunset"]);
    dropped(&mut app, drag, "Amber", alt());
    let n = names_of(&app, None);
    assert_eq!(n[n.iter().position(|x| x == "Amber").unwrap() - 1], "Sunset");
    assert!(doc(&app).swatch("Amber").is_some_and(|w| w.paint.color().is_some()));
    let drag = rows_drag(&app, "Lime", &["Lime"]);
    dropped(&mut app, drag, "Red", none());
    let n = names_of(&app, None);
    assert_eq!(n[n.iter().position(|x| x == "Red").unwrap() - 1], "Lime");
    assert_ne!(doc(&app).swatch("Red").and_then(|w| w.paint.color()), doc(&app).swatch("Lime").and_then(|w| w.paint.color()));
    // A tint swatch only takes a new name, so a swatch Alt-dropped on one moves.
    let drag = rows_drag(&app, "Lime", &["Lime"]);
    dropped(&mut app, drag, "Orange 40%", alt());
    let n = names_of(&app, None);
    assert_eq!(n[n.iter().position(|x| x == "Orange 40%").unwrap() - 1], "Lime", "{}", app.ui.status);
    assert_eq!(doc(&app).swatch("Orange 40%").and_then(|w| w.tint_of().map(|(base, _)| base.to_string())).as_deref(), Some("Orange"));
}

#[test]
fn menu_targets_follow_the_panel_selection() {
    let app = app();
    let sel: Vec<String> = ["Red", "Sunset", "Grays", "Orange", "Brights"].map(String::from).to_vec();
    assert_eq!(mergeable(&app, &sel), ["Red", "Orange"], "Merge Swatches takes the selected colours, first kept");
    assert_eq!(selected_group(&app, &sel).as_deref(), Some("Grays"));
    assert_eq!(selected_group(&app, &sel[..2]), None);
}

#[test]
fn kind_filter() {
    let solid = Paint::solid(Color::BLACK);
    let grad = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
    assert!(Kind::All.accepts(&grad, false));
    assert!(Kind::Color.accepts(&solid, false));
    assert!(!Kind::Color.accepts(&grad, false));
    assert!(Kind::Gradient.accepts(&grad, true));
    assert!(Kind::Groups.accepts(&solid, true));
    assert!(!Kind::Groups.accepts(&solid, false));
}

#[test]
fn the_active_tint_or_gradient_swatch_is_highlighted_and_a_tint_edits_its_base() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    assert_eq!(active_swatch(&app).as_deref(), Some("Ink"), "no tint swatch yet: its base");
    app.run("swatch.new", json!({})).unwrap();
    assert_eq!(active_swatch(&app).as_deref(), Some("Ink 40%"));
    let tint = groups(&app, &index_of(&app), Kind::Color, "Ink 40").into_iter().flat_map(|g| g.entries).find(|e| e.name == "Ink 40%").unwrap();
    assert_eq!(tint.kind, SwatchKind::Spot, "a tint swatch shows its base's kind");
    app.run("swatch.new", json!({"name": "Alias", "color": "#112233"})).unwrap();
    app.run("swatch.edit", json!({"name": "Alias", "paint": {"swatch": "Ink"}, "anyKind": true})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink"})).unwrap();
    assert_eq!(active_swatch(&app).as_deref(), Some("Ink"), "a tint swatch at 100% does not stand for its base");
    app.run("paint.setFill", json!({"swatch": "Sunset"})).unwrap();
    assert_eq!(active_swatch(&app).as_deref(), Some("Sunset"), "the applied gradient swatch");
    app.run("ui.swatchOptions", json!({"name": "Ink 40%"})).unwrap();
    assert_eq!(dialog_field(&app, KIND, "name"), json!("Ink"), "a tint swatch opens its base's options");
}

/// Art painted with a pattern highlights that pattern's swatch.
#[test]
fn the_active_pattern_swatch_is_highlighted() {
    let mut app = app();
    let tile = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    let art = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [art]})).unwrap();
    assert_ne!(active_swatch(&app).as_deref(), Some("Dots"), "before the pattern is applied");
    app.run("paint.setFill", json!({"swatch": "Dots"})).unwrap();
    assert_eq!(active_swatch(&app).as_deref(), Some("Dots"));
    let unknown: Paint = serde_json::from_value(json!({"type": "pattern", "pattern": "Stripes"})).unwrap();
    assert_eq!(swatch_of(&doc(&app), &unknown), None, "a pattern no swatch holds");
}

/// Selecting art scrolls the tiles to its swatch, once, and clears the panel's own selection so
/// that swatch is the one highlighted.
#[test]
fn selecting_art_scrolls_to_its_swatch() {
    let mut app = app();
    let colors: Vec<String> = (0..400).map(|i| format!("#{:02x}{:02x}{:02x}", i % 256, (i / 2) % 256, 128)).collect();
    app.run("swatch.new", json!({ "colors": colors })).unwrap();
    app.run("swatch.new", json!({"name": "Last Ink", "color": "#123456", "spot": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Last Ink"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let ctx = context(&app);
    frame(&mut app, &ctx, 0.0);
    frame(&mut app, &ctx, 0.1);
    select_rows(&mut app, &["Red"]);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    for t in [0.2, 0.3, 0.4] {
        frame(&mut app, &ctx, t);
    }
    assert!(selected(&app).is_empty(), "the art's swatch is highlighted");
    // Once: the focus was given in a pass above, so later asks find nothing to scroll to.
    let mut model = std::mem::take(&mut app.ui.swatches_panel);
    assert_eq!(model.focus(&app, Some("Last Ink")), None);
    app.ui.swatches_panel = model;
}

/// The tiles scroll to the selected art's swatch where the panel's container measures the panel first.
#[test]
fn a_measured_panel_scrolls_to_the_arts_swatch() {
    let mut app = app();
    let colors: Vec<String> = (0..400).map(|i| format!("#{:02x}{:02x}{:02x}", i % 256, (i / 2) % 256, 128)).collect();
    app.run("swatch.new", json!({ "colors": colors })).unwrap();
    app.run("swatch.new", json!({"name": "Last Ink", "color": "#123456", "spot": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Last Ink"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("paint.setFill", json!({"swatch": "White"})).unwrap();
    let mut panel = Panel::measured(app, show);
    panel.exact_window(vec2(280.0, 400.0));
    panel.frame();
    let tile = "Last Ink, #123456";
    assert!(!panel.shows(tile) || !panel.in_view(tile), "the swatch starts outside the tiles' view");
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    for _ in 0..4 {
        panel.frame();
    }
    assert!(panel.shows(tile) && panel.in_view(tile), "the tiles scroll to the art's swatch");
    let swatch = panel.rect(tile).center();
    panel.scroll_at(swatch, 2000.0);
    for _ in 0..4 {
        panel.frame();
    }
    assert!(!panel.shows(tile) || !panel.in_view(tile), "scrolling away is kept while the selection stays");
}

#[test]
fn unchanged_art_selection_keeps_the_panels_selection() {
    let mut app = app();
    let first = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    let second = app.run("shape.rectangle", json!({"x": 60, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [first, second.clone()]})).unwrap();
    let mut model = Model::default();
    assert_eq!(model.focus(&app, Some("White")).as_deref(), Some("White"));
    model.set_swatches(vec!["Red".into()]);
    assert!(model.selection_is_current(&app));
    assert_eq!(model.focus(&app, Some("White")), None);
    assert_eq!(model.names(), vec!["Red"]);
    assert_eq!(model.focus(&app, Some("Black")).as_deref(), Some("Black"));
    assert_eq!(model.names(), vec!["Red"]);

    app.run("select.set", json!({"ids": [second]})).unwrap();
    assert!(!model.selection_is_current(&app));
    assert_eq!(model.focus(&app, Some("Black")).as_deref(), Some("Black"));
    assert!(model.names().is_empty());
    assert!(model.selection_is_current(&app));
}

/// Deselecting art keeps its swatch highlighted (not the White new art gets) until the paints for
/// new art change; selecting other art highlights its swatch.
#[test]
fn deselecting_keeps_the_arts_swatch_highlighted() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "Ink 185", "color": "#e4002b", "spot": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Ink 185"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    // New art's paints back to the defaults, as for art that came in with a file.
    app.run("paint.default", json!({})).unwrap();
    // The swatch the panel lights for the active paint, as a pass asks for it.
    let shown = |app: &mut VectorcraftApp| {
        let mut model = std::mem::take(&mut app.ui.swatches_panel);
        let kept = model.kept(app, active_swatch(app));
        app.ui.swatches_panel = model;
        kept
    };
    assert_ne!(shown(&mut app).as_deref(), Some("Ink 185"), "nothing selected yet: new art's paint");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(shown(&mut app).as_deref(), Some("Ink 185"));
    app.run("select.none", json!({})).unwrap();
    assert_eq!(shown(&mut app).as_deref(), Some("Ink 185"), "kept after deselecting");
    assert_eq!(shown(&mut app).as_deref(), Some("Ink 185"), "and on later frames");
    // A colour picked with nothing selected is new art's: its swatch shows.
    app.run("paint.setFill", json!({"swatch": "Black"})).unwrap();
    assert_eq!(shown(&mut app).as_deref(), Some("Black"));
    // Other art selected (a white one) shows its swatch, and keeps it once deselected.
    let white = app.run("shape.rectangle", json!({"x": 60, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [white.clone()], "swatch": "White"})).unwrap();
    app.run("select.set", json!({"ids": [white]})).unwrap();
    assert_eq!(shown(&mut app).as_deref(), Some("White"));
    app.run("select.none", json!({})).unwrap();
    assert_eq!(shown(&mut app).as_deref(), Some("White"));
}

/// A selected image, or text in a colour no swatch has, highlights no swatch (not None); text in
/// a swatch's colour highlights that swatch.
#[test]
fn images_and_unswatched_text_highlight_no_swatch() {
    let mut app = app();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))).into();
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
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "a.png", "dataBase64": data, "link": false})).unwrap();
    assert_eq!(active_swatch(&app), None, "an image: no swatch");
    let text = app.run("text.create", json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    app.run("paint.setFill", json!({"color": "#3a7b5c"})).unwrap();
    assert_eq!(active_swatch(&app), None, "a colour of its own: no swatch");
    app.run("swatch.new", json!({"name": "Moss", "color": "#3a7b5c"})).unwrap();
    assert_eq!(active_swatch(&app).as_deref(), Some("Moss"), "a swatch's colour");
}

#[test]
fn lab_spot_tiles_show_the_colour_the_spot_colors_options_pick() {
    let mut app = app();
    let lab = Color::lab(60.0, 50.0, 20.0);
    app.run("swatch.new", json!({"name": "Ink", "color": lab, "spot": true})).unwrap();
    let tile = |app: &VectorcraftApp| {
        let d = doc(app);
        shown(&d, &index_of(app), d.swatch("Ink").expect("the Ink swatch")).0.color().unwrap()
    };
    assert_eq!(tile(&app), lab);
    app.run("swatch.spotOptions", json!({"useLab": false})).unwrap();
    assert_eq!(tile(&app), app.session.active().unwrap().doc.global_color("Ink").unwrap());
    assert!(matches!(tile(&app), Color::Cmyk { .. }));
}

/// The panel's Color Group Options opens on the selected color group when that group is the whole
/// selection; with nothing selected, a swatch alone, or a swatch or a second group beside the group,
/// it opens nothing and reports the missing group. After OK the group stays selected under its new name.
#[test]
fn color_group_options_opens_on_a_sole_selected_group() {
    let mut app = app();
    let key = crate::dialogs::color_group_options::KIND;
    for sel in [vec![], vec!["Red"], vec!["Brights", "Red"], vec!["Brights", "Grays"]] {
        select_rows(&mut app, &sel);
        assert!(app.run("ui.colorGroupOptions", json!({})).is_err() && !dialog_open(&app, key), "{sel:?}");
    }
    select_rows(&mut app, &["Grays"]);
    app.run("ui.colorGroupOptions", json!({})).unwrap();
    assert_eq!(dialog_field(&app, key, "name"), json!("Grays"));
    set_field(&mut app, key, "name", json!("Neutrals"));
    confirm(&mut app, key);
    assert_eq!(selected(&app), ["Neutrals"]);
    app.run("ui.colorGroupOptions", json!({})).unwrap();
    assert_eq!(dialog_field(&app, key, "name"), json!("Neutrals"));
    cancel(&mut app, key);
    // The command run on its own, and as batch steps, keeps the selection the same way.
    app.run("swatch.renameGroup", json!({"group": "Neutrals", "name": "Stone"})).unwrap();
    assert_eq!(selected(&app), ["Stone"]);
    let steps = json!([
        {"command": "swatch.renameGroup", "params": {"group": "Stone", "name": "Slate"}},
        {"command": "swatch.renameGroup", "params": {"group": "Slate", "name": "Ash"}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(selected(&app), ["Ash"]);
}

/// Color Group Options without a `group` opens on the color group selected alone in the panel; in
/// another document than the one the selection was made in it opens nothing.
#[test]
fn color_group_options_without_a_group_opens_on_the_selected_group() {
    let mut app = app();
    let key = crate::dialogs::color_group_options::KIND;
    // The panel has shown the document, as it has before a click selects a row in it.
    let ctx = context(&app);
    frame(&mut app, &ctx, 0.0);
    select_rows(&mut app, &["Grays"]);
    app.run("ui.colorGroupOptions", json!({})).unwrap();
    assert_eq!(dialog_field(&app, key, "name"), json!("Grays"));
    cancel(&mut app, key);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    frame(&mut app, &ctx, 0.0);
    assert!(app.run("ui.colorGroupOptions", json!({})).is_err() && !dialog_open(&app, key), "another document");
}

/// Renames in a batch move the selection to another group neither after an Ungroup of the
/// selected group nor in another document; a batch step that keeps the groups (Sort by Kind) does
/// not stop the selection from following a rename, and Delete Swatch on the group ends it.
#[test]
fn a_batch_moves_the_selection_only_with_its_group() {
    let mut app = app();
    select_rows(&mut app, &["Brights"]);
    let steps = json!([
        {"command": "swatch.ungroup", "params": {"name": "Brights"}},
        {"command": "swatch.renameGroup", "params": {"group": "Grays", "name": "Brights"}},
        {"command": "swatch.renameGroup", "params": {"group": "Brights", "name": "Vivid"}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert!(selected(&app).is_empty(), "Ungroup ends the selection");
    // A step that keeps the groups, then a rename of the selected group.
    select_rows(&mut app, &["Vivid"]);
    let steps = json!([
        {"command": "swatch.sortByKind", "params": {}},
        {"command": "swatch.renameGroup", "params": {"group": "Vivid", "name": "Bold"}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(selected(&app), ["Bold"]);
    app.run("swatch.delete", json!({"name": "Bold"})).unwrap();
    assert!(selected(&app).is_empty(), "Delete Swatch ends the selection");
    // Brights selected in one new document, renamed in another.
    for _ in 0..2 {
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    }
    app.run("document.activate", json!({"index": 1})).unwrap();
    select_rows(&mut app, &["Brights"]);
    let steps = json!([
        {"command": "document.activate", "params": {"index": 2}},
        {"command": "swatch.renameGroup", "params": {"group": "Brights", "name": "Vivid"}},
        {"command": "document.activate", "params": {"index": 1}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(selected(&app), ["Brights"]);
}

/// Sort by Name keeps the groups, so a rename after it in a batch still moves the selection, and
/// Edit Color Group's `rename` moves it as Color Group Options does, alone or in a batch.
#[test]
fn the_selection_follows_sorting_and_group_edits() {
    let mut app = app();
    select_rows(&mut app, &["Brights"]);
    let steps = json!([
        {"command": "swatch.sortByName", "params": {}},
        {"command": "swatch.renameGroup", "params": {"group": "Brights", "name": "Vivid"}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(selected(&app), ["Vivid"], "Sort by Name");
    app.run("swatch.editGroup", json!({"group": "Vivid", "colors": ["#ff0000"], "rename": "Bold"})).unwrap();
    assert_eq!(selected(&app), ["Bold"], "Edit Color Group");
    let steps = json!([
        {"command": "swatch.editGroup", "params": {"group": "Bold", "colors": ["#00ff00"], "rename": "Loud"}},
        {"command": "swatch.renameGroup", "params": {"group": "Loud", "name": "Calm"}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(selected(&app), ["Calm"], "Edit Color Group in a batch");
}

/// The names `swatches.getSelected()` gives a script for each open document, joined; the active document comes first.
fn script_selection(app: &mut VectorcraftApp) -> Vec<Value> {
    app.session.script_frames = false;
    let source = "for (var i = 0; i < app.documents.length; i++)\
        vc.log(app.documents[i].swatches.getSelected().map(function (s) { return s.name; }).join('|'));";
    app.run("script.run", json!({"source": source, "name": "t.js"})).unwrap()["log"].as_array().unwrap().clone()
}

/// A script reads the swatches selected in the panel, those of a selected color group included; the swatch lit for the
/// current paint alone is not selected, and neither is the selection of a document that is no longer the active one.
#[test]
fn a_script_reads_the_swatches_selected_in_the_panel() {
    let mut app = with_group();
    let ctx = context(&app);
    frame(&mut app, &ctx, 0.0);
    assert_eq!(script_selection(&mut app), [json!("")]);
    let grouped = names_of(&app, Some("Mine"));
    assert_eq!(grouped.len(), 1);
    select_rows(&mut app, &["Mine", "Black", "White"]);
    assert_eq!(script_selection(&mut app), [json!(format!("White|Black|{}", grouped[0]))]);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    assert_eq!(script_selection(&mut app), [json!(""), json!("")], "another document is active");
    // Without a pass of the panel, the selection stays the first document's.
    app.run("swatch.edit", json!({"name": "White", "newName": "Paper"})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(script_selection(&mut app), [json!(format!("White|Black|{}", grouped[0])), json!("")], "a rename in the other document");
}

/// A selected swatch that Undo took out of the document is not selected for a script, also when the script makes a
/// swatch of that name.
#[test]
fn a_script_does_not_read_a_selected_swatch_that_is_gone() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "Fresh", "color": "#336699"})).unwrap();
    select_rows(&mut app, &["Fresh", "White"]);
    assert_eq!(script_selection(&mut app), [json!("White|Fresh")]);
    app.run("edit.undo", json!({})).unwrap();
    let source = "vc.run('swatch.new', {name: 'Fresh', color: '#ff0000'});\
        vc.log(app.activeDocument.swatches.getSelected().map(function (s) { return s.name; }).join('|'));";
    let r = app.run("script.run", json!({"source": source, "name": "t.js"})).unwrap();
    assert_eq!(r["log"], json!(["White"]));
}

/// A script drops the preview of an open Swatch Options dialog, so it reads a selected swatch by the name it has
/// without the preview.
#[test]
fn a_script_reads_a_selected_swatch_whose_new_name_is_previewed() {
    let mut app = app();
    let ctx = context(&app);
    select_rows(&mut app, &["White"]);
    app.run("ui.swatchOptions", json!({"name": "White"})).unwrap();
    set_field(&mut app, KIND, "name", json!("Paper"));
    dialog_frame(&mut app, &ctx);
    assert!(doc(&app).swatch("Paper").is_some(), "the new name is previewed");
    assert_eq!(script_selection(&mut app), [json!("White")]);
}

/// Select All Unused selects swatches of the active document, which a script then reads, also when the last pass of
/// the panel saw another document.
#[test]
fn a_script_reads_the_unused_swatches_selected_without_a_pass_of_the_panel() {
    let mut app = app();
    let ctx = context(&app);
    frame(&mut app, &ctx, 0.0);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("ui.swatches.selectUnused", json!({})).unwrap();
    let unused = app.run("swatch.unused", json!({})).unwrap();
    let unused: Vec<&str> = unused["names"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(unused.contains(&"Red"), "{unused:?}");
    assert_eq!(script_selection(&mut app), [json!(unused.join("|")), json!("")]);
}

/// Select All Unused with no pass of the panel yet selects the swatches of the active document only.
#[test]
fn the_unused_swatches_selected_before_the_first_pass_belong_to_their_document() {
    let mut app = app();
    app.run("ui.swatches.selectUnused", json!({})).unwrap();
    assert!(selected(&app).contains(&"Red".to_string()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    assert_eq!(script_selection(&mut app), [json!(""), json!("")]);
}

/// File › Revert ends the panel's selection, so a swatch made after it with a selected swatch's name is not selected.
#[test]
fn file_revert_ends_the_selection() {
    let mut app = app();
    let ctx = context(&app);
    frame(&mut app, &ctx, 0.0);
    let saved = doc(&app);
    app.run("swatch.new", json!({"name": "Fresh", "color": "#336699"})).unwrap();
    select_rows(&mut app, &["Fresh", "White"]);
    assert_eq!(script_selection(&mut app), [json!("White|Fresh")]);
    let at = app.session.active_index().expect("a document");
    assert!(app.session.replace_document(at, saved));
    app.run("swatch.new", json!({"name": "Fresh", "color": "#ff0000"})).unwrap();
    assert_eq!(script_selection(&mut app), [json!("")]);
    frame(&mut app, &ctx, 0.1);
    assert!(app.ui.swatches_panel.state.selection.items.is_empty());
}

/// A swatch selected in the panel stays selected when a command, Undo or a script renames it, and a script then reads it.
#[test]
fn the_selection_follows_a_renamed_swatch() {
    let mut app = app();
    select_rows(&mut app, &["White"]);
    app.run("swatch.edit", json!({"name": "White", "newName": "Paper"})).unwrap();
    assert_eq!(selected(&app), ["Paper"]);
    assert_eq!(script_selection(&mut app), [json!("Paper")]);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(selected(&app), ["White"]);
    app.session.script_frames = true;
    let source = "app.activeDocument.swatches.getByName('White').name = 'Chalk';";
    app.run("script.run", json!({"source": source, "name": "t.js"})).unwrap();
    for _ in 0..10_000 {
        if !app.session.script_running() {
            break;
        }
        crate::script_runs::poll(&mut app);
    }
    assert_eq!(selected(&app), ["Chalk"]);
    // A selected color group of the swatch's name keeps its own.
    let group = SwatchKey::Group("Chalk".into());
    app.ui.swatches_panel.state.selection = Selection::new(vec![group.clone(), SwatchKey::Swatch("Chalk".into())], Some(group.clone()), None);
    app.run("swatch.edit", json!({"name": "Chalk", "newName": "Snow"})).unwrap();
    assert_eq!(app.ui.swatches_panel.state.selection.items, [group, SwatchKey::Swatch("Snow".into())]);
}

/// The steps of a batch reach the panel's selection in their order: a renamed swatch that a later step deletes leaves
/// it, one whose old name a later step gives to a swatch and deletes stays, and Undo of a deletion does not select the
/// swatch again.
#[test]
fn the_selection_follows_the_renames_and_deletions_of_a_batch_in_order() {
    let mut app = app();
    select_rows(&mut app, &["White"]);
    let steps = json!([
        {"command": "swatch.edit", "params": {"name": "White", "newName": "Paper"}},
        {"command": "swatch.delete", "params": {"name": "Paper"}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert!(app.ui.swatches_panel.state.selection.items.is_empty(), "the renamed and deleted swatch leaves the selection");
    app.run("edit.undo", json!({})).unwrap();
    assert!(doc(&app).swatch("White").is_some());
    assert!(selected(&app).is_empty(), "Undo brings the swatch back unselected");
    select_rows(&mut app, &["Black"]);
    let steps = json!([
        {"command": "swatch.edit", "params": {"name": "Black", "newName": "Coal"}},
        {"command": "swatch.new", "params": {"name": "Black", "color": "#101010"}},
        {"command": "swatch.delete", "params": {"name": "Black"}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(selected(&app), ["Coal"]);
}

/// Colors applied while the panel's Recent Colors row is hidden still join the list, and a saved
/// `swatches_show_recent_colors` that is not true or false reads as on.
#[test]
fn show_recent_colors_keeps_collecting_and_reads_as_on_unless_false() {
    let mut app = app();
    app.ui.swatches_show_recent_colors = false;
    app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
    assert_eq!(app.session.recent_colors.first().map(|c| c.to_hex()).as_deref(), Some("#00ff00"), "colors still join the list");
    let saved = |v: Value| {
        let mut prefs = serde_json::to_value(crate::UiState::default()).unwrap();
        prefs["swatches_show_recent_colors"] = v;
        serde_json::from_value::<crate::UiState>(prefs).unwrap().swatches_show_recent_colors
    };
    assert_eq!((saved(json!(false)), saved(json!(true)), saved(json!("no"))), (false, true, true));
}

/// The footer's Swatch Libraries menu is as wide as the same rows in a swatch library panel's menu: the menu fits its
/// rows.
#[test]
fn the_swatch_libraries_menu_fits_its_rows_like_a_library_panels_menu() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    fn library(app: &mut VectorcraftApp, ui: &mut Ui) {
        let panel = library_panel::last_open(&app.ui).expect("a library panel is open").panel();
        library_panel::show(app, ui, &panel);
    }
    let with_library = || {
        let mut app = app();
        let id = library_panel::tests::menu_library_ids::<SwatchLibraries>(&app).into_iter().next().expect("a swatch library");
        app.run("window.swatchLibrary", json!({"library": id})).unwrap();
        app
    };
    // Space on the focused footer button opens its menu; the Swatches panel's footer sits below the harness's room.
    let open = |panel: &mut Panel| {
        panel.focus("Swatch Libraries Menu");
        panel.key(Key::Space, Modifiers::NONE);
        panel.frame();
    };
    let mut footer = Panel::new(with_library(), show);
    open(&mut footer);
    let footer_menu = footer.rect_role("Swatch Libraries", Role::MENU);
    let mut panel = Panel::new(with_library(), library);
    open(&mut panel);
    let panel_menu = panel.rect_role("Swatch Libraries Menu", Role::MENU);
    assert_eq!(footer_menu.width(), panel_menu.width(), "footer menu {footer_menu:?}, library panel menu {panel_menu:?}");
}

/// Frames that change nothing replay the swatch rows instead of running them again; deleting a swatch and undoing it
/// each run them, the rows show the change, and the frames after replay them again.
#[test]
fn idle_frames_replay_the_swatch_rows() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::testing::{MemoRun, last_frame_memo_runs};
    let runs =
        |panel: &Panel| last_frame_memo_runs(panel.ctx()).iter().filter(|(name, _, run)| name.contains("ListProps") && *run == MemoRun::Ran).count();
    let idle = |panel: &mut Panel, after: &str| {
        panel.frame();
        panel.frame();
        for _ in 0..5 {
            panel.frame();
            assert_eq!(runs(panel), 0, "an idle frame {after} replays the swatch rows");
        }
    };
    let red = "Red, #ed1c24";
    let mut panel = Panel::new(app(), show);
    idle(&mut panel, "of a new document");
    assert!(panel.shows(red), "the rows show Red");
    panel.app().run("swatch.delete", json!({"names": ["Red"]})).unwrap();
    panel.frame();
    assert!(runs(&panel) > 0, "deleting a swatch runs the rows");
    assert!(!panel.shows(red), "and they no longer show it");
    idle(&mut panel, "after a delete");
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.frame();
    assert!(runs(&panel) > 0, "an undo runs the rows");
    assert!(panel.shows(red), "and they show the swatch again");
    idle(&mut panel, "after an undo");
}

/// A pattern swatch's image holds the pixels the swatch was rendered into; a pattern the document
/// lacks has no image.
#[test]
fn a_pattern_swatch_image_is_handed_over_without_a_copy() {
    let mut app = app();
    let square = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [square], "name": "Dots", "edit": false})).unwrap();
    let doc = doc(&app);
    crate::canvas::clear_handed_over();
    let image = pattern_image(&doc, "Dots", 24).expect("the pattern draws");
    assert_eq!(image.size, [24, 24], "the swatch's size");
    crate::canvas::assert_handed_over(&image, "the pattern swatch");
    assert!(pattern_image(&doc, "Missing", 24).is_none(), "no image for a pattern the document lacks");
}

/// A pattern swatch is drawn again when the document's color mode changes, though a Gray fill keeps its color and the
/// pattern keeps its art, since a CMYK document draws the swatch through ink planes.
#[test]
fn a_pattern_swatch_is_drawn_again_when_the_color_mode_changes() {
    use vectorcraft_doc::pattern::PatternDef;
    use vectorcraft_doc::{Appearance, ColorMode, Node, NodeId};
    let mut rgb = Document::new(100.0, 100.0);
    let gray = Node::path(
        NodeId(900),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0),
    );
    let mut def = PatternDef::new("Gray", vec![Arc::new(gray)]);
    def.tile = craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0);
    rgb.patterns.push(def);
    let mut cmyk = rgb.clone();
    cmyk.color_mode = ColorMode::Cmyk;
    let (rgb, cmyk) = (Arc::new(rgb), Arc::new(cmyk));
    let cms = vectorcraft_color::cms::active();
    let (a, b) = (pattern_key(&rgb, &cms, "Gray", 24).expect("a key").0, pattern_key(&cmyk, &cms, "Gray", 24).expect("a key").0);
    assert_eq!(a.1, b.1, "both documents hold the same art");
    assert_ne!(a, b, "the swatch is keyed by the color mode");
    let settings = vectorcraft_color::cms::ColorSettings { cmyk: vectorcraft_color::cms::FOGRA51_CMYK.into(), ..Default::default() };
    let other = Arc::new(vectorcraft_color::cms::Cms::new(&settings).unwrap());
    assert_ne!(pattern_key(&cmyk, &other, "Gray", 24).expect("a key").0, b, "the swatch is keyed by the color settings");
    let center = |d: &Document| pattern_image(d, "Gray", 24).expect("the pattern draws").pixels[12 * 24 + 12];
    assert_ne!(center(&rgb), center(&cmyk), "the CMYK swatch shows the black ink's color");
    assert!(pattern_key(&rgb, &cms, "Missing", 24).is_none(), "no key for a pattern the document lacks");
}

/// In a CMYK document a color swatch's tile, a gradient swatch's and a Recent Colors cell show out-of-gamut colors as
/// their nearest CMYK reproduction, and a change of the CMYK profile repaints them. The swatches and the recent color
/// keep their own colors, and the RGB document shows those.
#[test]
fn a_cmyk_documents_swatches_and_recent_colors_show_printable_colors() {
    use crate::tests::panel_harness::{Panel, assert_shown_printable, previews_of};
    use vectorcraft_color::cms;

    if !crate::testing::in_own_process("panels::swatches::tests::a_cmyk_documents_swatches_and_recent_colors_show_printable_colors") {
        return;
    }
    let (blue, green, magenta) = (Color::rgb8(0, 0, 255), Color::rgb8(0, 255, 0), Color::rgb8(255, 0, 255));
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    app.run("swatch.new", json!({"name": "Vivid Blue", "color": "#0000ff", "keepModel": true})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#00ff00"}]);
    app.run("swatch.new", json!({"name": "Vivid Ramp", "gradient": {"stops": stops}, "keepModel": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff00ff", "keepModel": true})).unwrap();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    let before = doc(&app);
    let mut panel = Panel::new(app, show);
    let shown = [blue, green, magenta].map(|c| assert_shown_printable(&mut panel, c, 1).to_hex());
    assert!(panel.shows(&crate::panels::libraries::own_value(&magenta)), "the recent color is named by its own values");

    panel.app().run("edit.colorSettings", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
    panel.frame();
    let again = [blue, green, magenta].map(|c| assert_shown_printable(&mut panel, c, 1).to_hex());
    assert_ne!(again, shown, "the other profile prints the colors differently");
    assert_eq!(doc(&panel.app()).swatches, before.swatches, "the swatches keep their colors");
    assert_eq!(panel.app().session.recent_colors.first(), Some(&magenta), "the recent color is kept as it is");

    panel.app().run("file.documentColorMode", json!({"mode": "rgb", "convert": false})).unwrap();
    panel.frame();
    for color in [blue, green, magenta] {
        assert_eq!(previews_of(&mut panel, color), 1, "an RGB document shows {color:?} itself");
    }
}

/// A swatch library's tiles show out-of-gamut colors as printable ones while a CMYK document is active. They repaint
/// when the document's color mode or the CMYK profile changes.
#[test]
fn a_library_panels_tiles_show_printable_colors_for_a_cmyk_document() {
    use crate::tests::panel_harness::{Panel, assert_shown_printable, previews_of};

    if !crate::testing::in_own_process("panels::swatches::tests::a_library_panels_tiles_show_printable_colors_for_a_cmyk_document") {
        return;
    }
    let blue = Color::rgb8(0, 0, 255);
    let mut app = app();
    app.run("swatch.new", json!({"name": "Vivid Blue", "color": "#0000ff"})).unwrap();
    let data = app.run("swatch.library.save", json!({"names": ["Vivid Blue"], "name": "Vivid"})).unwrap()["data"].as_str().unwrap().to_owned();
    let id = app.run("swatch.library.load", json!({"data": data, "name": "vivid.vcswatches"})).unwrap()["library"].as_str().unwrap().to_owned();
    app.run("window.swatchLibrary", json!({"library": id})).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        let panel = library_panel::last_open(&app.ui).expect("a library panel is open").panel();
        library_panel::show(app, ui, &panel);
    });
    assert_eq!(previews_of(&mut panel, blue), 1, "an RGB document shows the blue itself");
    panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    panel.frame();
    let before = assert_shown_printable(&mut panel, blue, 1);

    panel.app().run("edit.colorSettings", json!({"cmyk": vectorcraft_color::cms::FOGRA52_CMYK})).unwrap();
    panel.frame();
    let after = assert_shown_printable(&mut panel, blue, 1);
    assert_ne!(after.to_hex(), before.to_hex(), "the other profile prints the blue differently");
}

/// A swatch library's tile of a gradient between two spot inks shows them printed over each other. The inks are the
/// library's own or, for a gradient saved without them, the active document's, and the tile follows a change of those.
#[test]
fn a_library_panels_gradient_tile_shows_its_spot_inks_overprinted() {
    use crate::tests::panel_harness::{Panel, duotone, duotones_overprint};

    let mut app = app();
    Arc::make_mut(&mut app.session.active_mut().unwrap().doc).swatches.extend(duotone("Duotone"));
    let library = |app: &mut VectorcraftApp, name: &str, names: &[&str]| {
        let data = app.run("swatch.library.save", json!({"names": names, "name": name})).unwrap()["data"].as_str().unwrap().to_owned();
        app.run("swatch.library.load", json!({"data": data, "name": format!("{name}.vcswatches")})).unwrap()["library"].clone()
    };
    let with_inks = library(&mut app, "inks", &["Warm", "Ink", "Duotone"]);
    let alone = library(&mut app, "alone", &["Duotone"]);
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.swatches.iter_mut().filter(|w| w.name == "Ink").for_each(|w| (w.global, w.spot) = (false, false));
    let with_process = library(&mut app, "process", &["Warm", "Ink", "Duotone"]);
    // A document without the two inks.
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("window.swatchLibrary", json!({"library": with_inks})).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        let panel = library_panel::last_open(&app.ui).expect("a library panel is open").panel();
        library_panel::show(app, ui, &panel);
    });
    assert_eq!(duotones_overprint(&mut panel), [true], "the library holds both inks");

    panel.app().run("window.swatchLibrary", json!({"library": alone})).unwrap();
    panel.frame();
    assert_eq!(duotones_overprint(&mut panel), [false], "neither the library nor the document holds the inks");

    let set_inks = |panel: &Panel, spot: bool| {
        let mut app = panel.app();
        let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
        doc.swatches.retain(|w| !matches!(w.name.as_str(), "Warm" | "Ink"));
        doc.swatches.extend(duotone("Duotone").into_iter().filter(|w| w.global).map(|w| Swatch { spot, ..w }));
    };
    // A gradient added from either library links to the document's "Ink", not to a process color of that name.
    for library in [alone, with_process] {
        panel.app().run("window.swatchLibrary", json!({"library": library})).unwrap();
        for spot in [true, false] {
            set_inks(&panel, spot);
            panel.frame();
            assert_eq!(duotones_overprint(&mut panel), [spot], "{library}: the document's two swatches are spot inks: {spot}");
        }
    }

    // The library's own inks count before the document's swatches of their names, which are process colors here.
    panel.app().run("window.swatchLibrary", json!({"library": with_inks})).unwrap();
    panel.frame();
    assert_eq!(duotones_overprint(&mut panel), [true], "the library's own inks");
}

/// A library's spot color named like a process plate overprints when adding it gives it a numbered name.
#[test]
fn a_library_panels_gradient_tile_overprints_a_renamed_process_plate_ink() {
    use crate::tests::panel_harness::{Panel, duotone, duotones_overprint};

    let mut app = app();
    let [warm, mut black, mut ramp] = duotone("Duotone");
    black.name = "Black".into();
    if let Paint::Gradient(g) = &mut ramp.paint {
        g.gradient.stops[1].swatch = Some(black.name.clone());
    }
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.swatches.retain(|w| w.name != "Black");
    doc.swatches.extend([warm, black, ramp]);
    let data =
        app.run("swatch.library.save", json!({"names": ["Warm", "Black", "Duotone"], "name": "Inks"})).unwrap()["data"].as_str().unwrap().to_owned();
    let id = app.run("swatch.library.load", json!({"data": data, "name": "inks.vcswatches"})).unwrap()["library"].clone();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.swatches.retain(|w| w.name != "Black");
    app.run("window.swatchLibrary", json!({"library": id})).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        let panel = library_panel::last_open(&app.ui).expect("a library panel is open").panel();
        library_panel::show(app, ui, &panel);
    });
    assert_eq!(duotones_overprint(&mut panel), [false], "Black keeps its process plate name");

    panel.app().run("swatch.new", json!({"name": "Black", "color": "#000000"})).unwrap();
    panel.frame();
    assert_eq!(duotones_overprint(&mut panel), [true], "the spot ink takes a numbered name");

    // The document holds a numbered swatch and nothing named Black.
    let copy = Swatch { name: "Black 2".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true };
    let set_copy = |panel: &Panel, copy: Swatch| {
        let mut app = panel.app();
        let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
        doc.swatches.retain(|w| !w.name.starts_with("Black"));
        doc.swatches.push(copy);
    };
    set_copy(&panel, Swatch { paint: Paint::solid(Color::rgb8(0, 0, 255)), ..copy.clone() });
    panel.frame();
    assert_eq!(duotones_overprint(&mut panel), [false], "a Black 2 of another color is no copy of the library's ink");

    set_copy(&panel, copy);
    panel.frame();
    assert_eq!(duotones_overprint(&mut panel), [true], "the gradient links to the document's copy, Black 2");
    panel.app().run("swatch.library.add", json!({"library": id, "names": ["Duotone"]})).unwrap();
    let added = Arc::clone(&panel.app().session.active().unwrap().doc);
    let Some(Paint::Gradient(g)) = added.swatch("Duotone").map(|w| &w.paint) else { panic!("the gradient is added") };
    let links: Vec<_> = g.gradient.stops.iter().map(|s| s.swatch.as_deref()).collect();
    assert_eq!(links, [Some("Warm"), Some("Black 2")], "the added gradient links where its tile shows");
}

/// A library gradient between "Warm", the library's, and "Warm 2", which the library lacks, shows no overprint when the
/// document's "Warm 2" is its copy of "Warm": added, both ends link to that one ink.
#[test]
fn a_library_panels_gradient_tile_mixes_evenly_between_two_names_of_one_ink() {
    use crate::tests::panel_harness::{Panel, duotone, duotones_overprint};

    let mut app = app();
    let [warm, ink, mut ramp] = duotone("Duotone");
    if let Paint::Gradient(g) = &mut ramp.paint {
        g.gradient.stops[1].swatch = Some("Warm 2".into());
    }
    Arc::make_mut(&mut app.session.active_mut().unwrap().doc).swatches.extend([warm.clone(), ramp]);
    let data = app.run("swatch.library.save", json!({"names": ["Warm", "Duotone"], "name": "Inks"})).unwrap()["data"].as_str().unwrap().to_owned();
    let id = app.run("swatch.library.load", json!({"data": data, "name": "inks.vcswatches"})).unwrap()["library"].clone();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("window.swatchLibrary", json!({"library": id})).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        let panel = library_panel::last_open(&app.ui).expect("a library panel is open").panel();
        library_panel::show(app, ui, &panel);
    });
    for (paint, overprints) in [(ink.paint, true), (warm.paint.clone(), false)] {
        {
            let mut app = panel.app();
            let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
            doc.swatches.retain(|w| w.name != "Warm 2");
            doc.swatches.push(Swatch { name: "Warm 2".into(), paint, ..warm.clone() });
        }
        panel.frame();
        assert_eq!(duotones_overprint(&mut panel), [overprints], "Warm 2 is another ink than the library's Warm: {overprints}");
    }
    panel.app().run("swatch.library.add", json!({"library": id, "names": ["Duotone"]})).unwrap();
    let added = Arc::clone(&panel.app().session.active().unwrap().doc);
    let Some(Paint::Gradient(g)) = added.swatch("Duotone").map(|w| &w.paint) else { panic!("the gradient is added") };
    let links: Vec<_> = g.gradient.stops.iter().map(|s| s.swatch.as_deref()).collect();
    assert_eq!(links, [Some("Warm 2"), Some("Warm 2")], "both ends of the added gradient link to the document's copy");
}

/// The Swatches panel keeps a pattern swatch's image across idle frames and renders it again when the document's
/// color mode changes without converting its colors, which leaves the pattern's art as it was.
#[test]
fn the_panel_renders_a_pattern_swatch_again_after_a_color_mode_change() {
    use crate::tests::panel_harness::Panel;
    let mut app = app();
    let square = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [square], "name": "Dots", "edit": false})).unwrap();
    let art = |app: &VectorcraftApp| doc(app).pattern("Dots").expect("the pattern").art.iter().map(|a| Arc::as_ptr(a) as usize).collect::<Vec<_>>();
    let renders = || PATTERN_RENDERS.with(std::cell::Cell::get);
    let start = renders();
    let mut panel = Panel::new(app, show);
    panel.frame();
    panel.frame();
    let shown = renders();
    assert!(shown > start, "the panel renders the pattern swatch");
    panel.frame();
    assert_eq!(renders(), shown, "an idle frame reuses the swatch image");
    let before = art(&panel.app());
    panel.app().run("file.documentColorMode", json!({"mode": "cmyk", "convert": false})).unwrap();
    assert_eq!(art(&panel.app()), before, "the pattern keeps its art");
    panel.frame();
    panel.frame();
    assert!(renders() > shown, "the swatch is rendered again in the CMYK document");
}

/// The Swatches panel renders a pattern swatch again when a swatch its gradient links to stops being a spot ink, which
/// leaves the pattern's art as it was, and keeps the image when another swatch is added.
#[test]
fn the_panel_renders_a_pattern_swatch_again_after_its_gradients_spot_ink_changes() {
    use crate::tests::panel_harness::duotone;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{Appearance, NodeId};
    let mut app = app();
    let [warm, ink, duo] = duotone("Duotone");
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let tile = Node::path(NodeId(900), square, Appearance::basic(duo.paint, Paint::None, 0.0));
    let d = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    d.patterns.push(PatternDef::new("Fade", vec![Arc::new(tile)]));
    // Few enough swatches that the pattern's tile is in view.
    d.swatches.retain(|w| w.paint.is_none());
    d.swatches.extend([warm, ink, Swatch { name: "Fade".into(), paint: pattern_paint("Fade"), global: false, spot: false }]);

    let art = |app: &VectorcraftApp| Arc::as_ptr(&doc(app).pattern("Fade").expect("the pattern").art[0]) as usize;
    let image = |panel: &Panel| pattern_image(&doc(&panel.app()), "Fade", 24).expect("the pattern draws").pixels;
    let renders = || PATTERN_RENDERS.with(std::cell::Cell::get);
    let start = renders();
    let mut panel = Panel::new(app, show);
    let settle = |panel: &mut Panel| {
        panel.frame();
        panel.frame();
        renders()
    };
    let shown = settle(&mut panel);
    assert!(shown > start, "the panel renders the pattern swatch");
    let before = art(&panel.app());
    let overprinted = image(&panel);

    panel.app().run("swatch.new", json!({"name": "Other", "color": "#00ff00"})).unwrap();
    assert_eq!(settle(&mut panel), shown, "a swatch the pattern does not use leaves its image");

    panel.app().run("swatch.edit", json!({"name": "Ink", "spot": false})).unwrap();
    assert_eq!(art(&panel.app()), before, "the pattern keeps its art");
    assert_ne!(image(&panel), overprinted, "a spot ink and a process color mix evenly");
    assert!(settle(&mut panel) > shown, "the swatch is rendered again once Ink is a process color");
}

/// A pattern swatch's cache key follows the swatches a gradient links to, in the pattern's own art and in a pattern or
/// symbol the art shows, and the definitions of those. A pattern that uses none of them keeps its key, and what the art
/// uses is worked out once for a document version.
#[test]
fn a_pattern_swatch_is_keyed_by_what_its_art_uses() {
    use crate::tests::panel_harness::duotone;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{Appearance, NodeId, NodeKind, Symbol};
    let [warm, ink, duo] = duotone("Duotone");
    let square = |id: u64, fill: Paint| {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        Arc::new(Node::path(NodeId(id), path, Appearance::basic(fill, Paint::None, 0.0)))
    };
    let mut d = Document::new(100.0, 100.0);
    d.swatches.extend([warm, ink]);
    d.symbols.push(Symbol { name: "Badge".into(), art: square(900, duo.paint.clone()), dynamic: false });
    let badge = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
    d.patterns.push(PatternDef::new("Fade", vec![square(902, duo.paint)]));
    d.patterns.push(PatternDef::new("Nested", vec![square(903, pattern_paint("Fade"))]));
    d.patterns.push(PatternDef::new("Badges", vec![Arc::new(badge)]));
    d.patterns.push(PatternDef::new("Plain", vec![square(904, Paint::solid(Color::BLACK))]));

    let cms = vectorcraft_color::cms::active();
    let changed = |other: &Document| -> Vec<&'static str> {
        let (d, other) = (Arc::new(d.clone()), Arc::new(other.clone()));
        let key = |d: &Arc<Document>, name: &str| pattern_key(d, &cms, name, 24).expect("a key").0;
        ["Fade", "Nested", "Badges", "Plain"].into_iter().filter(|&name| key(&d, name) != key(&other, name)).collect()
    };
    assert!(changed(&d.clone()).is_empty(), "the same document gives the same keys");

    let mut process = d.clone();
    process.swatch_mut("Ink").unwrap().spot = false;
    assert_eq!(changed(&process), ["Fade", "Nested", "Badges"], "a swatch that stops being a spot ink");

    let mut spaced = d.clone();
    spaced.patterns.iter_mut().filter(|p| p.name == "Fade").for_each(|p| p.tile = craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
    assert_eq!(changed(&spaced), ["Fade", "Nested"], "a pattern's larger tile");

    let mut redrawn = d.clone();
    redrawn.symbols.iter_mut().filter(|s| s.name == "Badge").for_each(|s| s.art = square(905, Paint::solid(Color::BLACK)));
    assert_eq!(changed(&redrawn), ["Badges"], "a symbol's new art");

    let mut sliced = d.clone();
    sliced.set_symbol_nine_slice("Badge", Some(vectorcraft_doc::SymbolNineSlice::default()));
    assert_eq!(changed(&sliced), ["Badges"], "a symbol's 9-slice guides");

    let mut resized = d.clone();
    resized.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), json!({"Badge": [40.0, 10.0]}));
    assert_eq!(changed(&resized), ["Badges"], "a symbol's natural size");

    let mut version = Arc::new(d);
    let uses = |d: &Arc<Document>| pattern_key(d, &cms, "Fade", 24).expect("a key").1;
    let first = uses(&version);
    assert!(Rc::ptr_eq(&first, &uses(&version)), "worked out once for the version");
    Arc::make_mut(&mut version).swatch_mut("Ink").unwrap().spot = false;
    assert_ne!(uses(&version).deps.key, first.deps.key, "and again for an edited one");
}
