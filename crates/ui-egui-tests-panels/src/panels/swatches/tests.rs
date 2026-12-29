use super::*;
use crate::dialogs::swatch_options::KIND;
use crate::tests::panel_harness::Panel;
use crate::tests::picks::{answer_dialog, cancel_dialog, draw_dialogs, open_dialogs};
use craft::ui::dialog::DialogId;
use egui::{Key, Modifiers, Pos2};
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
    assert_eq!(app.ui.swatches_state().selection.items, [SwatchKey::Swatch("Orange 2".into())]);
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
    assert!(app.ui.swatches_state().selection.items.is_empty());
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
    app.ui.swatches_state_mut().selection = Selection::new(vec![group.clone(), SwatchKey::Swatch("Chalk".into())], Some(group.clone()), None);
    app.run("swatch.edit", json!({"name": "Chalk", "newName": "Snow"})).unwrap();
    assert_eq!(app.ui.swatches_state().selection.items, [group, SwatchKey::Swatch("Snow".into())]);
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
    assert!(app.ui.swatches_state().selection.items.is_empty(), "the renamed and deleted swatch leaves the selection");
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
