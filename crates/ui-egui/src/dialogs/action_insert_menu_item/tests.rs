use craft::automation::actions::Action;
use craft::menu::Node;
use egui::{Key, Modifiers};

use super::*;
use crate::dialogs::actions::pump;
use crate::dialogs::actions::{Form, Target, open_or_say};
use crate::dialogs::shared_hooks::insertable_rows as build;
use crate::i18n::{Lang, LangExt};
use crate::tests::panel_harness::Panel;
use crate::{VectorcraftApp, menus};
use craft::ui::dialog::dialog_id;
use serde_json::{Value, json};

fn fields(find: &str, command: &str) -> InsertMenuItemFields {
    InsertMenuItemFields { find: find.into(), command: command.into(), ..InsertMenuItemFields::default() }
}

#[test]
fn find_picks_the_one_match_and_notes_none_or_several() {
    let rows = build(Lang::EN, true, &menus::Listed::default());
    let mut f = fields("object group", "");
    find(&rows, &mut f);
    assert_eq!((f.note, f.command.as_str()), (FindNote::Several, ""), "Group and Ungroup both match");
    f.find = "OBJECT.UNGROUP".into();
    find(&rows, &mut f);
    assert_eq!((f.command.as_str(), f.params.clone(), f.note), ("object.ungroup", json!({}), FindNote::Clear));
    f.find = "no such menu item here".into();
    find(&rows, &mut f);
    assert_eq!((f.note, f.command.as_str()), (FindNote::NoMatch, "object.ungroup"), "a failed Find keeps the pick");
}

#[test]
fn insert_menu_item_adds_the_immediate_inscribed_circle_step() {
    use crate::addons::pathtools::{CIRCLE, INSCRIBED_CIRCLE};

    let rows = build(Lang::EN, true, &menus::Listed::default());
    assert!(!rows.iter().any(|row| row.command == CIRCLE));
    let mut values = fields(INSCRIBED_CIRCLE, "");
    find(&rows, &mut values);
    assert_eq!((values.command.as_str(), &values.params, values.note), (INSCRIBED_CIRCLE, &json!({}), FindNote::Clear));

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.ui.actions = Default::default();
    app.ui.actions.push(Action { set: Some("Test".into()), ..Action::new("Circles", Vec::new()) }).unwrap();
    let mut panel = Panel::new(app, |app, ui| app.dialogs().unwrap().with(|host| host.run(ui)));
    let dialog = InsertMenuItemDialog {
        id: dialog_id(KEY),
        target: Target::new(Some((0, 0)), None),
        form: Form::new(values, check),
        rows,
        listed: None,
        key: None,
    };
    open_or_say(&mut *panel.app(), dialog);
    panel.frame();
    panel.frame();
    panel.click(tl!("OK"));
    let mut app = panel.app();
    pump(&mut *app, panel.ctx());
    let steps = &app.ui.actions.action(0).unwrap().steps;
    assert_eq!(steps.len(), 1);
    assert_eq!((steps[0].command.as_str(), &steps[0].params), (INSCRIBED_CIRCLE, &json!({})));
}

/// A refused batch keeps a folder in the params that the request may not read, which the listed fields leave out.
#[test]
fn a_refused_batch_keeps_params_the_request_may_not_read() {
    let folder = crate::tests_folder::Folder::new("insert-menu-item-batch");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&folder], &[]).unwrap();
    let params = json!({"values": {"recoveryFolder": "/outside/root/x"}});
    let mut dialog = InsertMenuItemDialog {
        id: dialog_id(KEY),
        target: Target::new(None, None),
        form: Form::new(InsertMenuItemFields { params: params.clone(), ..fields("", "prefs.set") }, check),
        rows: Vec::new(),
        listed: None,
        key: None,
    };
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        crate::dialogs::batch::refused(&mut dialog, &[("find", json!("x")), ("step", json!("one"))]);
    });
    assert_eq!((dialog.form.values.find.as_str(), &dialog.form.values.params), ("", &params));
}

#[test]
fn arrow_navigation_inserts_the_command_after_the_selected_filtered_result() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.ui.actions = Default::default();
    app.ui.actions.push(Action { set: Some("Test".into()), ..Action::new("View", Vec::new()) }).unwrap();
    let available = build(Lang::EN, true, &menus::Listed::default());
    let fit_params = available.iter().find(|row| row.command == "view.fitArtboard").unwrap().params.clone();
    let rows = [
        ("view.zoomIn", "First command", "first command"),
        ("view.zoomOut", "Second command", "remaining commands"),
        ("view.fitArtboard", "Third command", "remaining commands"),
        ("view.outline", "Fourth command", "remaining commands"),
    ]
    .into_iter()
    .map(|(command, shown, haystack)| Row {
        command: command.into(),
        params: available.iter().find(|row| row.command == command).unwrap().params.clone(),
        shown: shown.into(),
        haystack: haystack.into(),
    })
    .collect();
    let mut panel = Panel::new(app, |app, ui| app.dialogs().unwrap().with(|host| host.run(ui)));
    let dialog = InsertMenuItemDialog {
        id: dialog_id(KEY),
        target: Target::new(Some((0, 0)), None),
        form: Form::new(InsertMenuItemFields::default(), check),
        rows,
        listed: None,
        key: None,
    };
    open_or_say(&mut *panel.app(), dialog);
    panel.frame();
    panel.frame();

    let dialogs = panel.app().dialogs().unwrap();
    let command = || dialogs.with(|host| host.get::<InsertMenuItemDialog>().unwrap().form.values.command.clone());
    panel.click("First command");
    assert_eq!(command(), "view.zoomIn");
    dialogs.with(|host| {
        host.set_json_field(panel.ctx(), dialog_id(KEY), "find", json!("remaining")).unwrap();
        host.set_json_field(panel.ctx(), dialog_id(KEY), "command", json!("view.fitArtboard")).unwrap();
        host.set_json_field(panel.ctx(), dialog_id(KEY), "params", fit_params).unwrap();
    });
    panel.frame();
    assert!(!panel.shows("First command"));
    panel.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(command(), "view.outline");
    panel.click(tl!("OK"));
    let mut app = panel.app();
    pump(&mut *app, panel.ctx());
    let steps = &app.ui.actions.action(0).unwrap().steps;
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].command, "view.outline");
}

/// The list runs from one side of the dialog to the other while Find narrows it to short rows.
#[test]
fn the_list_fills_the_dialog_s_width() {
    use craft::ui::contract::Role;

    let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let mut panel = Panel::new(app, |app, ui| app.dialogs().unwrap().with(|host| host.run(ui)));
    let rows = build(Lang::EN, true, &menus::Listed::default());
    let dialog = InsertMenuItemDialog {
        id: dialog_id(KEY),
        target: Target::new(None, None),
        form: Form::new(InsertMenuItemFields::default(), check),
        rows,
        listed: None,
        key: None,
    };
    open_or_say(&mut *panel.app(), dialog);
    panel.frame();
    panel.frame();
    for find in ["", "view.zoomIn"] {
        panel.app().dialogs().unwrap().with(|host| host.set_json_field(panel.ctx(), dialog_id(KEY), "find", json!(find))).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        let dialog = panel.rect_role("Insert Menu Item", Role::DIALOG);
        let list = panel.rect_role("Menu Items", Role::LIST);
        let (left, right) = (list.left() - dialog.left(), dialog.right() - list.right());
        assert!((left - right).abs() < 1.0, "with {find:?} in Find, {list:?} is inset {left} on the left and {right} on the right of {dialog:?}");
    }
}

/// Every View menu item that the app runs itself is listed, apart from the saved-view slots, the
/// Perspective Grid presets (`ui.` commands, whose items follow the presets in the preferences)
/// and the items that ask for values first.
#[test]
fn every_view_item_the_app_runs_is_listed() {
    let items = menus::insertable_items(true, &menus::Listed::default());
    let view =
        menus::menu_tree_named(true, &menus::Listed::default()).into_iter().find(|(title, _)| *title == "View").map(|(_, nodes)| nodes).unwrap();
    fn walk<'a>(nodes: &'a [Node], out: &mut Vec<(&'a str, &'a str)>) {
        for node in nodes {
            match node {
                Node::Item(item) => out.push((item.label.as_str(), item.command.id.as_str())),
                Node::Submenu { children, .. } => walk(children, out),
                _ => {}
            }
        }
    }
    let mut all = vec![];
    walk(&view, &mut all);
    for (label, id) in all {
        let ui = vectorcraft_engine::find_command(id).is_none() && menus::UI_COMMANDS.iter().any(|c| c.0 == id);
        if ui && !label.ends_with('…') && !id.starts_with("view.goto") && !id.starts_with("ui.") {
            assert!(items.iter().any(|i| i.command == id), "{label} ({id})");
        }
    }
}

/// Rows show their menu path in the UI language, and Find matches the English path, the shown
/// one and the command id.
#[test]
fn rows_show_the_translated_path_and_match_english_shown_text_and_ids() {
    let de = Lang::from_code("de").unwrap();
    let rows = build(de, true, &menus::Listed::default());
    let group = rows.iter().find(|r| r.command == "object.group").unwrap();
    assert_eq!(group.shown, format!("{} › {}", crate::i18n::tr(de, "Object"), crate::i18n::tr(de, "Group")));
    for words in ["object group", group.shown.as_str(), "object.group"] {
        assert!(matches(&rows, words).any(|at| rows[at].command == "object.group"), "{words}");
    }
    let shared = rows.iter().any(|r| rows.iter().any(|o| o.command == r.command && o.params != r.params));
    assert!(shared, "items that share a command are listed apart, by their params");
}

/// A workspace or toolbar that the user saved is listed by its own name in every language, one
/// named like a panel too; the built-in items of the same menus are translated, and Reset
/// names no workspace.
#[test]
fn saved_workspaces_and_toolbars_keep_their_names() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    crate::workspaces::save_as(&mut app.ui, "Layers").unwrap();
    crate::custom_toolbars::create(&mut app, "Swatches").unwrap();
    crate::custom_toolbars::create(&mut app, "Pens…").unwrap();
    let de = Lang::from_code("de").unwrap();
    let tr = |s: &str| crate::i18n::tr(de, s).to_string();
    let rows = build(de, true, &menus::Listed::of(&app));
    let shown = |command: &str, params: Value| rows.iter().find(|r| r.command == command && r.params == params).unwrap().shown.clone();
    let workspaces = format!("{} › {}", tr("Window"), tr("Workspace"));
    assert_ne!(tr("Layers"), "Layers", "the test needs a translated name");
    assert_eq!(shown("window.workspace", json!({"name": "Layers"})), format!("{workspaces} › Layers"));
    assert_eq!(shown("window.workspace", json!({"name": "Painting"})), format!("{workspaces} › {}", tr("Painting")));
    assert_eq!(shown("window.toolbar.custom", json!({"name": "Swatches"})), format!("{} › {} › Swatches", tr("Window"), tr("Toolbars")));
    assert_eq!(shown("window.toolbar.custom", json!({"name": "Pens…"})), format!("{} › {} › Pens…", tr("Window"), tr("Toolbars")));
    assert_eq!(shown("window.panel", json!({"panel": "layers", "toggle": true})), format!("{} › {}", tr("Window"), tr("Layers")));
    let reset = crate::i18n::fmt(&tr("Reset {name}"), &[("name", &tr("Workspace"))]);
    assert_eq!(shown("window.workspace.reset", json!({})), format!("{workspaces} › {reset}"));
}

/// A row has the name its menu gives the item: a command or an effect whose id has its own
/// translation shows that one, not the translation of its English label.
#[test]
fn a_row_shows_the_translation_of_its_own_id() {
    let pt = Lang::from_code("pt-br").unwrap();
    let rows = build(pt, true, &menus::Listed::default());
    for (id, english) in [("livePaint.merge", "Merge"), ("pathfinder.add", "Add")] {
        let own = crate::i18n::tr_id(pt, id, english);
        assert_ne!(own, crate::i18n::tr(pt, english), "{id} has its own translation");
        let row = rows.iter().find(|r| r.command == id || r.params["effect"] == id).unwrap();
        assert!(row.shown.ends_with(&format!(" › {own}")), "{id}: {}", row.shown);
    }
}

/// A proof setup saved while the dialog is open is listed at once, by its file's name in every
/// UI language: the pump builds the rows again when what they were built from changes.
#[test]
fn a_proof_setup_saved_meanwhile_is_listed_by_its_name() {
    use crate::dialogs::proof_setup;
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    let dir = vectorcraft_testkit::TempDir::new("insert-menu-item-proof-setups");
    app.session.attach_proof_setups(dir.join("Proof Setups"));
    proof_setup::refresh_saved(&app);
    proof_setup::wait();
    let de = Lang::from_code("de").unwrap();
    crate::i18n::set_current(de);
    // The installed fonts' scan, which builds the rows again when it ends, is over first.
    vectorcraft_text::FontDb::global().menu_family_list();
    open(&mut app, None, None);
    let listed = |app: &VectorcraftApp| {
        app.dialogs().unwrap().with(|host| {
            let dialog = host.get::<InsertMenuItemDialog>().unwrap();
            dialog.rows().iter().filter(|r| r.command == proof_setup::LOAD).map(|r| r.shown.clone()).collect::<Vec<_>>()
        })
    };
    let before = listed(&app);
    app.run("view.proofSetup.save", json!({"name": "Group", "target": "workingCmyk"})).unwrap();
    proof_setup::refresh_saved(&app);
    proof_setup::wait();
    pump(&mut app, &ctx);
    let after = listed(&app);
    crate::i18n::set_current(Lang::EN);
    assert!(before.is_empty(), "{before:?}");
    let view = crate::i18n::tr(de, "View");
    let menu = crate::i18n::tr(de, "Proof Setup");
    assert_eq!(after, [format!("{view} › {menu} › Group")]);
}
