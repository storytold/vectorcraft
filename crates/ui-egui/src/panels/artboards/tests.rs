use super::*;
use craft::behavior::Mixed;
use craft::ui::contract::ReorderMove;
use craft::ui::dialog::StackDialog;
use serde_json::Value;
use std::sync::Arc;
use vectorcraft_engine::Session;

use crate::dialogs::artboard_options::ArtboardOptionsDialog;
use crate::dialogs::rearrange_artboards::RearrangeArtboardsDialog;
use crate::dialogs::rename_artboards;
use crate::i18n::LangExt;

include!("../../tests/support/panels/artboards/tests.rs");

/// The key of every dialog open on the window's host.
fn open_keys(app: &VectorcraftApp) -> Vec<String> {
    app.dialogs().map(|d| d.with(|host| host.open_dialogs().into_iter().filter_map(|o| o.key).collect())).unwrap_or_default()
}

/// A plain selection of `rows` as the list reports it.
fn set_rows(rows: &[usize]) -> PageListEvent {
    PageListEvent::Selection(SelectionChange::Set(rows.to_vec()))
}

/// Whether the panel menu's command `id` is enabled.
fn enabled_state(app: &VectorcraftApp, id: &'static str) -> bool {
    let mut states = CommandStates::new();
    menu_states(app, &mut states);
    states.get(&CommandRef::new(id)).is_some_and(CommandState::is_enabled)
}

#[test]
fn cached_artboard_rows_show_the_guide_label_and_refresh_its_name() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let rows = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        artboard_rows(&st.doc, st.revision)
    };
    let previous = crate::i18n::current();
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert!(rows(&app)[0].color_label.is_none(), "an artboard with No Label has no marker");
    app.run("artboard.setProps", json!({"index": 0, "guideLabel": "Light Blue"})).unwrap();
    let english = rows(&app);
    assert_eq!(english[0].color_label.as_ref().unwrap().name, "Light Blue");
    assert_eq!(english[0].color_label.as_ref().unwrap().rgb, vectorcraft_doc::LAYER_COLORS[0].1);
    assert!(Rc::ptr_eq(&english, &rows(&app)), "ordinary passes keep the cached rows");
    crate::i18n::set_current(crate::i18n::Lang::from_code("ja").unwrap());
    let japanese = rows(&app);
    assert_eq!(japanese[0].color_label.as_ref().unwrap().name, "ライトブルー");
    assert!(!Rc::ptr_eq(&english, &japanese), "changing language refreshes accessible labels");
    crate::i18n::set_current(previous);
    app.run("artboard.setProps", json!({"index": 0, "guideLabel": "#123456"})).unwrap();
    let custom = rows(&app);
    assert_eq!(custom[0].color_label.as_ref().unwrap().rgb, [0x12, 0x34, 0x56]);
    assert_eq!(custom[0].color_label.as_ref().unwrap().name, "#123456");
    app.run("artboard.setProps", json!({"index": 0, "guideLabel": null})).unwrap();
    assert!(rows(&app)[0].color_label.is_none());
}

/// Every event the list reports and every row of the panel menu reaches the artboard commands: the
/// artboard state, the tool, the panel's view state and the undo steps are what each one changes.
#[test]
fn list_events_and_menu_rows_reach_their_commands() {
    // Go and a plain selection make the row active and the only one selected, with any tool.
    for event in [PageListEvent::Go(1), set_rows(&[1])] {
        let mut app = menu_app(3);
        app.select_tool("selection");
        apply(&mut app, vec![event]);
        assert_eq!((selected(&app, 3), picked(&app, 3), app.session.tool_id()), (1, vec![1], "selection"));
    }

    // Several rows, or a toggle, choose the Artboard tool first; the last row of a range is active.
    let mut app = menu_app(4);
    app.select_tool("selection");
    apply(&mut app, vec![set_rows(&[0, 2])]);
    assert_eq!((app.session.tool_id(), picked(&app, 4), selected(&app, 4)), ("artboard", vec![0, 2], 2));
    apply(&mut app, vec![PageListEvent::Selection(SelectionChange::Toggle(3))]);
    assert_eq!((picked(&app, 4), selected(&app, 4)), (vec![0, 2, 3], 3), "Ctrl/Cmd-click adds");
    apply(&mut app, vec![PageListEvent::Selection(SelectionChange::Toggle(0))]);
    assert_eq!((picked(&app, 4), selected(&app, 4)), (vec![2, 3], 2), "and takes out");
    app.select_tool("selection");
    apply(&mut app, vec![PageListEvent::Go(1), PageListEvent::Selection(SelectionChange::Toggle(3))]);
    assert_eq!((app.session.tool_id(), picked(&app, 4)), ("artboard", vec![1, 3]), "a toggle with another tool chooses this one");

    // A name goes to every row the list reports with it, numbered, in one undo step; a blank one changes nothing.
    let steps = undo_steps(&app);
    apply(&mut app, vec![PageListEvent::rename_several(1, vec![1, 3], "  ")]);
    assert_eq!(undo_steps(&app), steps);
    apply(&mut app, vec![PageListEvent::rename_several(1, vec![1, 3], "Page")]);
    assert_eq!(board_names(&app), ["Artboard 1", "Page-1", "Artboard 3", "Page-2"]);
    assert_eq!(undo_steps(&app), steps + 1);

    // A finished move reorders and makes the moved artboard active; a move to where it is changes nothing.
    let mut app = menu_app(3);
    let steps = undo_steps(&app);
    let mv = |to| ReorderMove::new(0, vec![0], to, false);
    apply(&mut app, vec![PageListEvent::Reorder(EditEvent::set(Mixed::Same(mv(0)), mv(0), Arc::from("Move"), None))]);
    assert_eq!(undo_steps(&app), steps);
    apply(&mut app, vec![PageListEvent::Reorder(EditEvent::set(Mixed::Same(mv(0)), mv(1), Arc::from("Move Down"), None))]);
    assert_eq!(
        (board_names(&app), selected(&app, 3), undo_steps(&app)),
        (vec!["Artboard 2".into(), "Artboard 1".into(), "Artboard 3".into()], 1, steps + 1)
    );

    // The lock click locks and unlocks in one undo step each; Delete leaves a locked artboard.
    let mut app = menu_app(3);
    let steps = undo_steps(&app);
    let locked = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.locked).collect::<Vec<_>>();
    apply(&mut app, vec![PageListEvent::lock(1, true)]);
    assert_eq!((locked(&app), undo_steps(&app)), (vec![false, true, false], steps + 1));
    select(&mut app, 1);
    apply(&mut app, vec![PageListEvent::Delete(vec![1])]);
    assert_eq!(board_names(&app).len(), 3, "a locked artboard stays");
    apply(&mut app, vec![PageListEvent::lock(1, false)]);
    assert_eq!((locked(&app), undo_steps(&app)), (vec![false; 3], steps + 2));
    apply(&mut app, vec![PageListEvent::Delete(vec![1])]);
    assert_eq!(board_names(&app), ["Artboard 1", "Artboard 3"]);

    // New adds one and makes it active; a dropped row duplicates its artboard; Alt asks for options first.
    let mut app = menu_app(3);
    apply(&mut app, vec![PageListEvent::new_row(None, false)]);
    assert_eq!((board_names(&app).len(), selected(&app, 4)), (4, 3));
    apply(&mut app, vec![PageListEvent::new_row(Some(0), false)]);
    assert!(board_names(&app).contains(&"Artboard 1 copy".to_string()));
    apply(&mut app, vec![PageListEvent::new_row(None, true)]);
    assert_eq!(board_names(&app).len(), 5, "no artboard is added before OK");
    assert!(is_open::<ArtboardOptionsDialog>(&app));
    cancel_open(&mut app, &crate::testing::ui_context());

    // Options, Fit and Rearrange.
    let mut app = menu_app(3);
    apply(&mut app, vec![PageListEvent::Options(2)]);
    assert_eq!((selected(&app, 3), is_open::<ArtboardOptionsDialog>(&app)), (2, true));
    cancel_open(&mut app, &crate::testing::ui_context());
    apply(&mut app, vec![PageListEvent::Fit(1)]);
    assert_eq!(app.view().unwrap().artboard, 1);
    apply(&mut app, vec![PageListEvent::Rearrange]);
    assert!(is_open::<RearrangeArtboardsDialog>(&app));
    cancel_open(&mut app, &crate::testing::ui_context());

    // The panel menu's rows: Rename asks the list to open a field; another id is not the panel's.
    let mut app = menu_app(3);
    select(&mut app, 2);
    assert!(run(&mut app, "ui.artboards.rename", &json!({})).is_some());
    assert_eq!(app.ui.artboards_ui.rename, Some(2));
    assert!(run(&mut app, "ui.artboards.nothing", &json!({})).is_none());
    assert_eq!(menu_rows(&app).len(), 12);
}

/// With the Artboard tool, a range of rows (Shift-click) selects those artboards and makes the last one
/// active, Ctrl/Cmd-click adds an artboard to the tool's selection or takes it out (#1139), a plain
/// click selects one alone; with another tool, a range or a toggle chooses the Artboard tool first (#5698).
#[test]
fn shift_clicking_rows_selects_several_artboards() {
    let mut app = menu_app(4);
    select(&mut app, 1);
    apply(&mut app, vec![set_rows(&[1, 2, 3])]);
    assert_eq!((picked(&app, 4), selected(&app, 4)), (vec![1, 2, 3], 3));
    apply(&mut app, vec![set_rows(&[1, 2])]);
    assert_eq!((picked(&app, 4), selected(&app, 4)), (vec![1, 2], 2), "the next range from the same row");
    apply(&mut app, vec![set_rows(&[0]), PageListEvent::Go(0)]);
    assert_eq!(picked(&app, 4), [0]);
    apply(&mut app, vec![PageListEvent::Selection(SelectionChange::Toggle(2))]);
    assert_eq!((picked(&app, 4), selected(&app, 4)), (vec![0, 2], 2), "Ctrl/Cmd-click adds Artboard 3");
    apply(&mut app, vec![PageListEvent::Selection(SelectionChange::Toggle(2))]);
    assert_eq!(picked(&app, 4), [0], "and takes it out");
    apply(&mut app, vec![PageListEvent::Selection(SelectionChange::Toggle(0))]);
    assert_eq!(picked(&app, 4), [0], "the only selected artboard stays selected");
    // With another tool, a plain click makes the row's artboard active and keeps the tool.
    app.select_tool("selection");
    apply(&mut app, vec![PageListEvent::Go(2), set_rows(&[2])]);
    assert_eq!((app.session.tool_id(), selected(&app, 4)), ("selection", 2));
    apply(&mut app, vec![set_rows(&[1, 2, 3])]);
    assert_eq!((app.session.tool_id(), picked(&app, 4), selected(&app, 4)), ("artboard", vec![1, 2, 3], 3));
}

/// With artboards 1, 3 and 4 selected with the Artboard tool, the panel menu's Rename opens the name
/// field on the active artboard's row, and the name typed there goes to all three, numbered in panel
/// order, in one undo step. With one artboard selected, Rename gives it the name as typed.
#[test]
fn the_panel_menus_rename_numbers_several_selected_artboards() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    for x in [400, 800, 1200] {
        app.session.execute("artboard.new", &json!({"x": x, "y": 0, "width": 200, "height": 150})).unwrap();
    }
    app.select_tool("artboard");
    select(&mut app, 2);
    app.session.set_tool_option("selected", &json!([2, 0, 3]));
    run(&mut app, "ui.artboards.rename", &json!({})).unwrap().unwrap();
    assert_eq!(app.ui.artboards_ui.rename.take(), Some(2), "the field opens on the active artboard's row");
    apply(&mut app, vec![PageListEvent::rename_several(2, vec![0, 2, 3], "abc")]);
    assert_eq!(board_names(&app), ["abc-1", "Artboard 2", "abc-2", "abc-3"]);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(board_names(&app), ["Artboard 1", "Artboard 2", "Artboard 3", "Artboard 4"], "one undo step");
    // One artboard selected: the name typed replaces its own.
    select(&mut app, 1);
    run(&mut app, "ui.artboards.rename", &json!({})).unwrap().unwrap();
    assert_eq!(app.ui.artboards_ui.rename.take(), Some(1));
    apply(&mut app, vec![PageListEvent::rename(1, "Solo")]);
    assert_eq!(board_names(&app), ["Artboard 1", "Solo", "Artboard 3", "Artboard 4"]);
}

/// Paste run on the session alone (`session.execute`, which leaves the view as it is) with the
/// Artboard tool selects the pasted artboard and leaves the active artboard where it was. The
/// panel menu's Rename then opens the name field on the selected artboard's row and renames
/// that artboard, not the active one.
#[test]
fn the_panel_menus_rename_opens_on_a_selected_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150, "artboards": 2})).unwrap();
    app.select_tool("artboard");
    select(&mut app, 1);
    app.session.execute("edit.copy", &json!({})).unwrap();
    app.session.execute("edit.paste", &json!({})).unwrap();
    assert_eq!((selected(&app, 3), picked(&app, 3)), (1, vec![2]), "Artboard 2 is active, and the pasted Artboard 3 is selected");
    run(&mut app, "ui.artboards.rename", &json!({})).unwrap().unwrap();
    assert_eq!(app.ui.artboards_ui.rename, Some(2), "the field opens on Artboard 3's row");
    apply(&mut app, vec![PageListEvent::rename(2, "Pasted")]);
    assert_eq!(board_names(&app), ["Artboard 1", "Artboard 2", "Pasted"]);
}

/// The panel menu's Artboard Options… and a row's options icon open Artboard Options for the active
/// artboard and for the row's artboard, and leave the tool as it is.
#[test]
fn the_panel_menus_artboard_options_opens_the_active_artboards_options() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    app.session.execute("artboard.new", &json!({"x": 400, "y": 300, "width": 100, "height": 50})).unwrap();
    select(&mut app, 1);
    let tool = app.session.tool_id().to_string();
    let ctx = app.ui_ctx.clone().expect("a window");
    app.run("tool.options", json!({"tool": "artboard"})).unwrap();
    assert!(is_open::<ArtboardOptionsDialog>(&app));
    let fields = dialog_fields(&app);
    assert_eq!((fields["index"].as_f64(), fields["x"].as_f64()), (Some(1.0), Some(400.0)));
    assert_eq!(app.session.tool_id(), tool);
    cancel_open(&mut app, &ctx);
    apply(&mut app, vec![PageListEvent::Options(0)]);
    let fields = dialog_fields(&app);
    assert_eq!((fields["index"].as_f64(), fields["width"].as_f64()), (Some(0.0), Some(200.0)));
    assert_eq!(app.session.tool_id(), tool);
    assert!(enabled_state(&app, "ui.artboards.rename"));
}

/// The panel menu's Convert to Artboards is a plain command that is off with nothing selected; with
/// rectangles selected it turns the geometric bounds of each into a new artboard and removes the
/// rectangles, in one undo step, as Object › Artboards › Convert to Artboards does.
#[test]
fn the_panel_menus_convert_to_artboards_converts_the_selected_objects() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    for x in [10, 60] {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 30})).unwrap();
    }
    let boards = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let first = boards(&app)[0];
    app.session.execute("select.none", &json!({})).unwrap();
    assert!(!enabled_state(&app, "artboard.convertToArtboards"), "off with nothing selected");
    app.session.execute("select.all", &json!({})).unwrap();
    assert!(enabled_state(&app, "artboard.convertToArtboards"));
    crate::menus::invoke(&mut app, "artboard.convertToArtboards", json!({}));
    let rect = craft_geom::Rect::new;
    assert_eq!(boards(&app), [first, rect(10.0, 10.0, 30.0, 40.0), rect(60.0, 10.0, 80.0, 40.0)]);
    let d = app.session.active().unwrap();
    assert_eq!((d.doc.layers[0].children().unwrap().len(), d.selection.objects.len()), (0, 0), "the rectangles are removed");
    app.run("edit.undo", json!({})).unwrap();
    let d = &app.session.active().unwrap().doc;
    assert_eq!((d.artboards.len(), d.layers[0].children().unwrap().len()), (1, 2), "one undo step");
}

#[test]
fn control_bar_name_cancels_typing_and_commits_one_rename() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        assert!(control_bar(app, ui, true, false));
    }

    for commit in [Key::Enter, Key::Tab] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
        app.select_tool("artboard");
        select(&mut app, 1);
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(1000.0, 500.0));
        let original = panel.app().session.active().unwrap().doc.clone();
        let revision = panel.app().session.active().unwrap().revision;
        let undo = undo_steps(&panel.app());
        let name = panel.value_role("Name:", Role::TEXT_INPUT);
        panel.click_role("Name:", Role::TEXT_INPUT);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("Discarded");
        panel.type_text(" draft");
        assert_eq!(panel.value_role("Name:", Role::TEXT_INPUT).as_deref(), Some("Discarded draft"));
        assert_eq!(panel.app().session.active().unwrap().doc, original, "typing only changes the field draft");
        panel.key(Key::Escape, Modifiers::NONE);
        assert_eq!(panel.value_role("Name:", Role::TEXT_INPUT), name);
        assert_eq!(panel.app().session.active().unwrap().doc, original);
        assert_eq!(panel.app().session.active().unwrap().revision, revision);
        assert_eq!(undo_steps(&panel.app()), undo);

        panel.click_role("Name:", Role::TEXT_INPUT);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("Renamed");
        panel.type_text(" board");
        panel.key(commit, Modifiers::NONE);
        {
            let app = panel.app();
            let doc = &app.session.active().unwrap().doc;
            assert_eq!(doc.artboards[1].name, "Renamed board");
            assert_eq!(doc.artboards[0], original.artboards[0]);
            assert_eq!(doc.artboards[2], original.artboards[2]);
            assert_eq!(undo_steps(&app), undo + 1);
        }
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().doc, original);
    }
}

/// The artboards' names in each open document.
fn names_in_every_document(app: &VectorcraftApp) -> Vec<Vec<String>> {
    app.session.documents().iter().map(|st| st.doc.artboards.iter().map(|a| a.name.clone()).collect()).collect()
}

/// A name typed in the Control bar's or Properties' Name field and not yet entered is dropped when another
/// artboard becomes active or moves to the active artboard's number, File Revert replaces the document, or
/// another document becomes active, each time showing an artboard with the same name: Enter then renames nothing. A name typed after the change renames
/// the artboard now shown.
#[test]
fn a_name_typed_before_the_active_artboard_changes_does_not_rename_another_artboard() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    fn bar(app: &mut VectorcraftApp, ui: &mut Ui) {
        assert!(control_bar(app, ui, true, false));
    }
    type Change = fn(&mut VectorcraftApp);
    let changes: [(&str, Change); 4] = [
        ("another artboard became active", |app| select(app, 1)),
        ("another artboard took its number", |app| {
            app.run("artboard.reorder", json!({"index": 1, "to": 0})).unwrap();
        }),
        ("File Revert", |app| {
            let uid = app.session.active().unwrap().uid;
            app.session.document_mut(uid).unwrap().reverts += 1;
        }),
        ("another document became active", |app| {
            app.run("document.activate", json!({"index": 1})).unwrap();
        }),
    ];
    for (field, draw) in [("Name:", bar as fn(&mut VectorcraftApp, &mut Ui)), ("Name", crate::panels::properties::show)] {
        for (change, apply) in changes {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            for _ in 0..2 {
                app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
                for index in 0..2 {
                    app.run("artboard.setProps", json!({"index": index, "name": "Same"})).unwrap();
                }
            }
            app.run("document.activate", json!({"index": 0})).unwrap();
            app.select_tool("artboard");
            select(&mut app, 0);
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(1000.0, 500.0));
            let before = names_in_every_document(&panel.app());
            panel.click_role(field, Role::TEXT_INPUT);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("Typed");
            apply(&mut panel.app());
            panel.frame();
            panel.key(Key::Enter, Modifiers::NONE);
            assert_eq!(names_in_every_document(&panel.app()), before, "{field:?}: a name typed, then {change}, then Enter");

            panel.click_role(field, Role::TEXT_INPUT);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("Typed");
            panel.key(Key::Enter, Modifiers::NONE);
            let app = panel.app();
            let doc = &app.session.active().unwrap().doc;
            assert_eq!(doc.artboards[selected(&app, doc.artboards.len())].name, "Typed", "{field:?}: a name typed after {change}");
            let typed = names_in_every_document(&app).concat().iter().filter(|n| *n == "Typed").count();
            assert_eq!(typed, 1, "{field:?}: a name typed after {change} renames one artboard");
        }
    }
}

/// A row dropped on New Artboard duplicates its artboard with its art (#446), and the copy becomes the
/// active artboard; a plain New adds an empty one.
#[test]
fn dragging_a_row_onto_new_artboard_duplicates_it() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    apply(&mut app, vec![PageListEvent::new_row(Some(0), false)]);
    let d = &app.session.active().unwrap().doc;
    assert_eq!((d.artboards.len(), d.layers[0].children().unwrap().len()), (2, 2), "the artboard and its art");
    assert_eq!(app.view().unwrap().artboard, 1);
    apply(&mut app, vec![PageListEvent::new_row(None, false)]);
    let d = &app.session.active().unwrap().doc;
    assert_eq!((d.artboards.len(), d.layers[0].children().unwrap().len()), (3, 2), "a plain New adds no art");
}

/// The row menu's Rename runs `artboard.rename`, which opens the Rename dialog and renames nothing
/// until OK: on a row of the selection, the dialog takes every selected artboard and OK numbers the name
/// in one undo step; on a row that isn't selected, that row's artboard first becomes the only selected
/// one and the dialog takes it alone, and Cancel keeps its name.
#[test]
fn the_row_menus_rename_opens_the_rename_dialog_for_the_selected_artboards() {
    let mut app = menu_app(4);
    let ctx = app.ui_ctx.clone().expect("a window");
    select(&mut app, 2);
    app.session.set_tool_option("selected", &json!([2, 1]));
    let steps = undo_steps(&app);
    crate::menus::invoke(&mut app, "artboard.rename", json!({}));
    assert!(open_keys(&app).iter().any(|k| k == rename_artboards::CMD), "the Rename dialog");
    let fields = dialog_fields(&app);
    // The artboards are held by the dialog's OK, not a field (document-panels-w11): OK below shows which it took.
    assert_eq!(fields["name"].as_str(), Some(""), "the dialog takes both selected artboards");
    assert_eq!(picked(&app, 4), [1, 2], "the selection stays");
    assert_eq!(board_names(&app), ["Artboard 1", "Artboard 2", "Artboard 3", "Artboard 4"], "nothing is renamed before OK");
    assert_eq!(undo_steps(&app), steps);
    confirm_open(&mut app, &ctx, &[("name", json!("Page"))]);
    assert_eq!(board_names(&app), ["Artboard 1", "Page-1", "Page-2", "Artboard 4"]);
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");

    // The list selects an unpicked row on the secondary press, before the menu's Rename runs.
    apply(&mut app, vec![set_rows(&[3])]);
    crate::menus::invoke(&mut app, "artboard.rename", json!({}));
    let fields = dialog_fields(&app);
    assert_eq!(fields["name"].as_str(), Some("Artboard 4"), "the dialog takes the row's artboard alone");
    assert_eq!((picked(&app, 4), selected(&app, 4)), (vec![3], 3), "the row's artboard is the only one selected");
    cancel_open(&mut app, &ctx);
    assert!(open_keys(&app).is_empty());
    assert_eq!(board_names(&app), ["Artboard 1", "Page-1", "Page-2", "Artboard 4"]);
    assert_eq!(undo_steps(&app), steps + 1, "Cancel records no undo step");
}

/// Without the Artboard tool the row menu's Rename takes the right-clicked row's artboard, which
/// becomes the active one; a locked artboard can be renamed too.
#[test]
fn the_row_menu_renames_the_right_clicked_artboard_with_any_tool() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 100, "height": 50, "units": "Points", "artboards": 3})).unwrap();
    app.session.execute("artboard.setProps", &json!({"index": 2, "locked": true})).unwrap();
    select(&mut app, 0);
    let ctx = app.ui_ctx.clone().expect("a window");
    apply(&mut app, vec![set_rows(&[1])]);
    assert_eq!((app.session.tool_id(), selected(&app, 3)), (app.session.tool_id(), 1), "the right-clicked artboard is active, the tool unchanged");
    apply(&mut app, vec![set_rows(&[2])]);
    crate::menus::invoke(&mut app, "artboard.rename", json!({}));
    let fields = dialog_fields(&app);
    assert_eq!(fields["name"].as_str(), Some("Artboard 3"));
    confirm_open(&mut app, &ctx, &[("name", json!("Back"))]);
    assert_eq!(board_names(&app), ["Artboard 1", "Artboard 2", "Back"], "the locked artboard is renamed");
}

/// The lock click locks and unlocks an artboard, each one undo step, and Delete Artboard leaves a
/// locked artboard.
#[test]
fn the_lock_column_locks_and_unlocks_an_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    app.session.execute("artboard.new", &json!({"x": 400, "y": 0, "width": 200, "height": 150})).unwrap();
    select(&mut app, 1);
    let locked = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.locked).collect::<Vec<_>>();
    apply(&mut app, vec![PageListEvent::lock(1, true)]);
    assert_eq!(locked(&app), [false, true]);
    assert!(deletable(&app, 2).is_empty(), "Delete Artboard leaves it");
    delete_selected(&mut app);
    assert_eq!(app.session.active().unwrap().doc.artboards.len(), 2);
    apply(&mut app, vec![PageListEvent::lock(1, false)]);
    assert_eq!(locked(&app), [false, false]);
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(locked(&app), [false, true], "one undo step");
}

/// A new size for the selected artboards leaves a locked one among them as it is. The
/// artboard the field belongs to stays listed when it is locked, so `artboard.setProps`
/// refuses the change. A name typed for them goes to the locked one too.
#[test]
fn a_new_size_for_the_selected_artboards_leaves_a_locked_one() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    for x in [400, 800] {
        app.session.execute("artboard.new", &json!({"x": x, "y": 0, "width": 200, "height": 150})).unwrap();
    }
    app.select_tool("artboard");
    app.session.set_tool_option("selected", &json!([0, 1, 2]));
    app.session.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    assert_eq!(resized_with(&app, 0), [0, 2]);
    assert_eq!(resized_with(&app, 1), [0, 1, 2], "the field's own artboard stays listed");
    crate::panels::transform::set_artboard(&mut app, 0, 0, [None, None, Some(300.0), None], false);
    let widths = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect.width()).collect::<Vec<_>>();
    assert_eq!(widths, [300.0, 200.0, 300.0]);
    let all = renamed_with(&app, 0);
    assert_eq!(all, [0, 1, 2]);
    rename(&mut app, &all, "abc").unwrap();
    let names = app.session.active().unwrap().doc.artboards.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
    assert_eq!(names, ["abc-1", "abc-2", "abc-3"]);
}

/// New with Alt opens Artboard Options for the new artboard and adds nothing yet: the fields are those
/// a plain New's artboard gets. Cancel adds nothing; OK adds the artboard with the fields in one undo
/// step and makes it the active one.
#[test]
fn alt_clicking_new_artboard_opens_artboard_options_for_the_new_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    app.session.execute("artboard.new", &json!({"x": 400, "y": 300, "width": 100, "height": 50})).unwrap();
    select(&mut app, 0);
    let ctx = app.ui_ctx.clone().expect("a window");
    let count = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.len();
    // Alt: the dialog for Artboard 3, 20 pt right of Artboard 2 and as large; no artboard yet.
    apply(&mut app, vec![PageListEvent::new_row(None, true)]);
    assert!(is_open::<ArtboardOptionsDialog>(&app));
    let fields = dialog_fields(&app);
    assert_eq!(fields["name"].as_str(), Some("Artboard 3"));
    assert_eq!(["x", "y", "width", "height"].map(|k| fields[k].as_f64()), [Some(520.0), Some(300.0), Some(100.0), Some(50.0)]);
    assert_eq!(count(&app), 2, "no artboard is added before OK");
    // A plain New adds the artboard the dialog showed, with no dialog.
    cancel_open(&mut app, &ctx);
    apply(&mut app, vec![PageListEvent::new_row(None, false)]);
    let ab = app.session.active().unwrap().doc.artboards[2].clone();
    assert_eq!((ab.name.as_str(), ab.rect), ("Artboard 3", craft_geom::Rect::new(520.0, 300.0, 620.0, 350.0)));
    assert!(open_keys(&app).is_empty());
    app.run("edit.undo", json!({})).unwrap();
    select(&mut app, 0);
    // Cancel adds nothing.
    apply(&mut app, vec![PageListEvent::new_row(None, true)]);
    cancel_open(&mut app, &ctx);
    assert_eq!((count(&app), app.view().unwrap().artboard), (2, 0));
    // OK adds it with the fields, in one undo step, and makes it the active artboard.
    apply(&mut app, vec![PageListEvent::new_row(None, true)]);
    let undo = app.session.doc().unwrap().history.undo.len();
    confirm_open(&mut app, &ctx, &[("name", json!("Cover")), ("width", json!(300))]);
    let ab = app.session.active().unwrap().doc.artboards[2].clone();
    assert_eq!((ab.name.as_str(), ab.rect), ("Cover", craft_geom::Rect::new(520.0, 300.0, 820.0, 350.0)));
    assert_eq!((app.view().unwrap().artboard, app.session.doc().unwrap().history.undo.len()), (2, undo + 1));
    assert!(open_keys(&app).is_empty());
}

/// The panel menu's Delete Empty Artboards is disabled while every artboard has art, and
/// enabled otherwise; running it deletes the empty ones in one undo step and makes the artboard
/// left active.
#[test]
fn delete_empty_artboards_deletes_the_empty_ones_and_selects_one_left() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 150})).unwrap();
    for x in [400, 800] {
        app.run("artboard.new", json!({"x": x, "y": 0, "width": 200, "height": 150})).unwrap();
    }
    let rect =
        |app: &mut VectorcraftApp, x: f64| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let ids: Vec<Value> = [10.0, 450.0, 850.0].into_iter().map(|x| rect(&mut app, x)).collect();
    assert!(!enabled_state(&app, "ui.artboards.deleteEmpty"), "every artboard has art");
    app.run("select.set", json!({"ids": [ids[0], ids[2]]})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    select(&mut app, 2);
    assert!(enabled_state(&app, "ui.artboards.deleteEmpty"), "two artboards are empty");
    let steps = undo_steps(&app);
    run(&mut app, "ui.artboards.deleteEmpty", &json!({})).unwrap().unwrap();
    assert_eq!(board_names(&app), ["Artboard 2"]);
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");
    assert_eq!(selected(&app, 1), 0, "the artboard left is active");
}

/// Delete Empty Artboards leaves a remaining artboard active, and the dialog entries open their
/// dialogs: Rename, Rearrange, Artboard Options and Export.
#[test]
fn the_artboard_tools_menu_deletes_empty_artboards_and_opens_dialogs() {
    let mut app = menu_app(3);
    let ctx = app.ui_ctx.clone().expect("a window");
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    // PLAN: assumed `crate::dialogs::ExportForScreensDialog` (ex.A8).
    type IsOpen = fn(&VectorcraftApp) -> bool;
    let opened: [(&str, IsOpen); 4] = [
        ("Rename", |app| open_keys(app).iter().any(|k| k == rename_artboards::CMD)),
        ("Rearrange", is_open::<RearrangeArtboardsDialog>),
        ("Artboard Options", is_open::<ArtboardOptionsDialog>),
        ("Export", is_open::<crate::dialogs::ExportForScreensDialog>),
    ];
    for (label, is_shown) in opened {
        choose(&mut app, label);
        assert!(is_shown(&app), "{label}");
        cancel_open(&mut app, &ctx);
    }
    select(&mut app, 2);
    choose(&mut app, "Delete Empty Artboards");
    assert_eq!(board_names(&app), ["Artboard 1"]);
    assert_eq!(selected(&app, 1), 0);
}

/// Transform Again after a copy of artboards selects the new copies for the Artboard tool, and after a move it leaves
/// the tool's selection as it is.
#[test]
fn transform_again_selects_the_artboards_it_copies() {
    let mut app = menu_app(1);
    app.run("artboard.move", json!({"index": 0, "dx": 200, "dy": 0, "copy": true})).unwrap();
    crate::menus::invoke(&mut app, "object.transformAgain", json!({}));
    assert_eq!((board_names(&app).len(), picked(&app, 3)), (3, vec![2]));
    app.run("artboard.move", json!({"index": 0, "dx": 0, "dy": 200})).unwrap();
    crate::menus::invoke(&mut app, "object.transformAgain", json!({}));
    assert_eq!((board_names(&app).len(), picked(&app, 3)), (3, vec![2]));
    assert_eq!(app.session.active().unwrap().doc.artboards[0].rect.y0, 400.0);
}

/// The panel menu's Rearrange… lays out the artboards the Artboard tool has selected, once each and
/// in document order; with another tool nothing is selected by it, so Rearrange… is off and opens
/// nothing, while the other entries still act on the active artboard. The list's Rearrange button
/// stays Rearrange All Artboards.
#[test]
fn the_panels_rearrange_lays_out_only_what_the_artboard_tool_selected() {
    let mut app = menu_app(3);
    let ctx = app.ui_ctx.clone().expect("a window");
    app.session.set_tool_option("selected", &json!([2, 0, 2]));
    assert_eq!(tool_selection(&app, 3), [0, 2]);
    assert!(enabled_state(&app, "ui.artboards.rearrange"));
    run(&mut app, "ui.artboards.rearrange", &Value::Null).unwrap().unwrap();
    assert!(is_open::<RearrangeArtboardsDialog>(&app));
    assert_eq!(dialog_fields(&app)["indices"], json!([0, 2]));
    cancel_open(&mut app, &ctx);
    apply(&mut app, vec![PageListEvent::Rearrange]);
    assert!(is_open::<RearrangeArtboardsDialog>(&app));
    assert!(dialog_fields(&app).get("indices").is_none(), "the list's button lays out every artboard");
    cancel_open(&mut app, &ctx);
    app.select_tool("selection");
    select(&mut app, 1);
    assert_eq!((tool_selection(&app, 3), picked(&app, 3)), (vec![], vec![1]), "another tool");
    assert!(!enabled_state(&app, "ui.artboards.rearrange"));
    run(&mut app, "ui.artboards.rearrange", &Value::Null).unwrap().unwrap();
    assert!(!is_open::<RearrangeArtboardsDialog>(&app));
}

/// A right-click on an artboard that isn't selected selects it alone; on a selected one the selection
/// stays; off every artboard it stays too.
#[test]
fn a_right_click_with_the_artboard_tool_selects_the_artboard_under_the_pointer() {
    use craft_geom::Point;
    let mut app = menu_app(3);
    let doc = &app.session.active().unwrap().doc;
    let (a, c) = (doc.artboards[0].rect.center(), doc.artboards[2].rect.center());
    app.session.set_tool_option("selected", &json!([0, 1]));
    right_click(&mut app, a);
    assert_eq!(app.session.tool_options()["selected"], json!([0, 1]), "a selected artboard keeps the selection");
    right_click(&mut app, Point::new(-500.0, -500.0));
    assert_eq!(app.session.tool_options()["selected"], json!([0, 1]), "off every artboard");
    right_click(&mut app, c);
    assert_eq!(app.session.tool_options()["selected"], json!([2]));
    assert_eq!(app.view().unwrap().artboard, 2);
}

/// Paste from the Artboard tool's menu centers the copied artboards on the right-click's point. With
/// no point it puts them right of the last artboard.
#[test]
fn the_artboard_tools_paste_goes_to_the_right_click() {
    use craft_geom::Point;
    let mut app = menu_app(2);
    app.run("edit.copy", json!({})).unwrap();
    right_click(&mut app, Point::new(-300.0, 700.0));
    choose(&mut app, "Paste");
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.artboards.len(), 3);
    let at = doc.artboards[2].rect.center();
    assert_eq!((at.x, at.y), (-300.0, 700.0));
    app.ui.context_artboards = None;
    choose(&mut app, "Paste");
    let doc = &app.session.active().unwrap().doc;
    let right = doc.artboards.iter().take(3).map(|a| a.rect.x1).fold(f64::MIN, f64::max);
    assert_eq!(doc.artboards[3].rect.x0, right + 20.0);
}

/// While the menu is open it reads what the right-click measured and does not walk the art again:
/// what it measured stands until the document or the selection changes.
#[test]
fn the_open_menu_reads_what_the_right_click_measured() {
    use craft_geom::Point;
    let mut app = menu_app(2);
    right_click(&mut app, Point::new(10.0, 10.0));
    let facts = app.ui.context_artboards.as_mut().unwrap();
    assert!(facts.any_empty && !facts.any_art);
    // Facts that differ from the document show which one the menu reads.
    facts.any_empty = false;
    facts.any_art = true;
    let items = crate::menus::context_items(&app);
    let labels = menu_labels(&items);
    assert!(!labels.contains(&"Delete Empty Artboards") && labels.contains(&"Fit to Artwork Bounds"), "{labels:?}");
    // An edit makes them out of date, and the menu measures again.
    app.session.execute("artboard.setProps", &json!({"index": 1, "name": "Other"})).unwrap();
    let items = crate::menus::context_items(&app);
    let labels = menu_labels(&items);
    assert!(labels.contains(&"Delete Empty Artboards") && !labels.contains(&"Fit to Artwork Bounds"), "{labels:?}");
}

/// Whether Fit to Artwork Bounds has art to fit is kept for a version of the document, not its
/// revision: a document replaced with no revision moved (composite fonts synced as its tab comes
/// to the front) is measured again.
#[test]
fn fit_to_art_is_measured_for_each_version_of_the_document() {
    let mut app = menu_app(2);
    assert!(!super::fit_has_art(&app, &[0, 1]));
    // Art on the first artboard, the revision left as it was.
    let st = app.session.active_mut().unwrap();
    let mut doc = (*st.doc).clone();
    let l = doc.layers[0].id;
    let id = doc.alloc_id();
    let art = vectorcraft_doc::Node::path(
        id,
        craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 20.0, 20.0)),
        vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0),
    );
    doc.insert(Some(l), 0, art).unwrap();
    st.doc = std::sync::Arc::new(doc);
    assert!(super::fit_has_art(&app, &[0, 1]), "measured again");
    assert!(!super::fit_has_art(&app, &[1]), "measured for the artboards asked about");
}
