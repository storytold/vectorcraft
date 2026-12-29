use super::*;
use crate::tests::panel_harness::Panel;
use crate::tests::picks::{answer_dialog, open_dialogs};
use craft::ui::dialog::DialogId;
use egui::{Key, Modifiers};
use vectorcraft_color::Color;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/panels/swatches/tests.rs");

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

/// The colour group Mine's row, holding one swatch.
const MINE: &str = "Mine, 1 preset";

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
