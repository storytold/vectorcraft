//! The rows of Edit › Recorded Operations that list what Action Studio recorded in the active document. The menu tree
//! holds only the submenu's fixed rows. The list changes with each recorded command, so its rows are put in the built
//! menus instead of building the tree again.

use craft::menu::{MenuBar, MenuRole, Node};
use serde_json::json;

use super::{PLACEHOLDER, named, plugin_revision, shown_document};
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;
use crate::panels::action_studio::{NOTHING_RECORDED, PLAY_ENTRY, TOGGLE_RECORDING, amounts_key, shown_rows, still_playing};

/// What precedes the name of an entry in a group.
const INDENT: &str = "    ";

/// What the rows are made from: the list's version, `None` with no document open; whether an entry can play; the
/// interface language; the plug-ins, whose effects name entries; and what the distances and angles after the names are
/// written with ([`amounts_key`]).
pub(super) type Key = (Option<u64>, bool, &'static str, u64, u64);

/// The [`Key`] of the rows `app` lists now.
pub(super) fn key(app: &VectorcraftApp) -> Key {
    let list = app.session.active().map(|st| st.action_studio.revision());
    (list, can_play(app), crate::i18n::current().code(), plugin_revision(), amounts_key(app))
}

/// Whether the entries can play: the document is shown, and no playback still runs.
fn can_play(app: &VectorcraftApp) -> bool {
    shown_document(app).is_some() && !still_playing(app)
}

/// The rows above the submenu's fixed rows and the separator after them: the list as the panel shows it, or a row that
/// says it is empty. A group is a row that plays the group, with its entries indented below it while it is expanded in
/// the panel.
pub(super) fn rows(app: &VectorcraftApp) -> Vec<Node> {
    let on = can_play(app);
    let mut rows: Vec<Node> = shown_rows(app)
        .into_iter()
        .map(|(id, name, in_group)| {
            let label = if in_group { format!("{INDENT}{name}") } else { name };
            named(label, PLAY_ENTRY, json!({ "id": id })).enabled(on)
        })
        .collect();
    if rows.is_empty() {
        rows.push(named(tl!(NOTHING_RECORDED), PLACEHOLDER, json!({ "label": NOTHING_RECORDED })).english(NOTHING_RECORDED).enabled(false));
    }
    rows.push(Node::Separator);
    rows
}

/// [`place`] in the Edit menu of `bar`.
pub(super) fn place_in_bar(bar: &mut MenuBar, rows: Vec<Node>) -> Vec<Node> {
    match bar.menus.iter_mut().find(|menu| menu.role == MenuRole::Edit) {
        Some(menu) => place(&mut menu.children, rows),
        None => rows,
    }
}

/// Puts `rows` in the Recorded Operations submenu among the Edit menu's rows `menu`, in place of the ones above its
/// fixed rows, and returns those. `rows` come back when `menu` has no such submenu.
pub(super) fn place(menu: &mut [Node], rows: Vec<Node>) -> Vec<Node> {
    for node in menu {
        if let Node::Submenu { children, .. } = node
            && let Some(at) = children.iter().position(|n| matches!(n, Node::Item(it) if it.command.id == TOGGLE_RECORDING))
        {
            return children.splice(..at, rows).collect();
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use craft::behavior::Selection;
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::CommandState;
    use serde_json::Value;

    use super::*;
    use crate::menus::model::refresh;
    use crate::panel_docking::panel_body_shown;
    use crate::panels::action_studio::{ID, LIMIT, OPEN_PANEL, REPLAY, STILL_PLAYING};
    use crate::panels::actions::PlaybackSpeed;
    use crate::tests::panel_harness::Panel;

    const RESUME: &str = "Resume Recording";
    const LIMIT_ROW: &str = "History Limit…";
    const OPEN_ROW: &str = "Open Action Studio";

    fn run(app: &mut VectorcraftApp, id: &str, params: Value) -> Value {
        app.run(id, params).unwrap_or_else(|why| panic!("{id}: {why}"))
    }

    fn rectangle(app: &mut VectorcraftApp, x: i32) {
        run(app, "shape.rectangle", json!({ "x": x, "y": 10, "width": 20, "height": 20 }));
    }

    /// An app with an empty document that records, and the context its menus are read with.
    fn recording_app() -> (VectorcraftApp, egui::Context) {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        (app, crate::testing::ui_context())
    }

    /// The labels of the submenu's rows above its separator, the same in the bar as built, which the system menu bar
    /// shows, in the in-window bar and in the list automation reads.
    fn listed(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<String> {
        refresh(app, ctx);
        let [built, laid] = [&app.menus.bar, &*app.menus.laid].map(|bar| {
            let edit = bar.menu(MenuRole::Edit).expect("the Edit menu");
            let submenu = edit.children.iter().find_map(|node| match node {
                Node::Submenu { label, children, .. } if label == "Recorded Operations" => Some(children),
                _ => None,
            });
            let mut rows = submenu.expect("the submenu").split(|node| matches!(node, Node::Separator)).map(|rows| {
                rows.iter()
                    .filter_map(|node| match node {
                        Node::Item(item) => Some(item.label.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            });
            let list = rows.next().expect("the list's rows");
            assert_eq!(rows.next().map(|fixed| fixed[1..].to_vec()), Some(vec![LIMIT_ROW.to_string(), OPEN_ROW.to_string()]));
            assert_eq!(rows.next(), None, "one separator");
            list
        });
        assert_eq!(built, laid);
        let entries = crate::menus::menu_entries(app);
        let entries = entries.iter().filter(|e| e.path == ["Edit", "Recorded Operations"]).map(|e| e.label.clone());
        assert_eq!(entries.take(built.len()).collect::<Vec<_>>(), built);
        built
    }

    /// Edit › Replay's label, and why it is dimmed.
    fn replay_row(app: &mut VectorcraftApp, ctx: &egui::Context) -> (String, Option<String>) {
        refresh(app, ctx);
        let label = app.menus.laid.items().into_iter().find(|item| item.command.id == REPLAY).expect("the row").label.clone();
        let on = app.menus.states.get(&CommandRef::new(REPLAY)).is_some_and(CommandState::is_enabled);
        let why = crate::menus::why_off(app, REPLAY);
        assert_eq!(on, why.is_none());
        (label, why.flatten())
    }

    fn undo_steps(app: &VectorcraftApp) -> usize {
        app.session.active().unwrap().history.undo.len()
    }

    fn objects(app: &VectorcraftApp) -> usize {
        app.session.active().unwrap().doc.node_count()
    }

    /// The row plays the entry selected in the panel while the panel shows, and else the entry recorded last. It is
    /// named after that entry, and dimmed with a reason while there is none or it needs a selection there is not.
    #[test]
    fn replay_follows_the_panels_selection() {
        let (mut app, ctx) = recording_app();
        assert_eq!(replay_row(&mut app, &ctx), ("Replay Recorded Operation".into(), Some(NOTHING_RECORDED.into())));
        assert_eq!(app.run(REPLAY, json!({})), Err(NOTHING_RECORDED.to_string()));

        rectangle(&mut app, 10);
        run(&mut app, "object.rotate", json!({ "angle": 30 }));
        let [first, last] = [0, 1].map(|at| app.session.active().unwrap().action_studio.nodes[at].id());
        let (newest, off) = replay_row(&mut app, &ctx);
        assert!(newest.starts_with("Replay ") && newest != "Replay Rectangle", "{newest}");
        assert_eq!(off, None);

        // A selection of a panel that does not show does not count.
        let st = app.session.active().unwrap();
        app.ui.action_studio_ui.doc = Some((st.uid, st.reverts));
        app.ui.action_studio_ui.selection = Selection::single(first);
        app.ui.action_studio_ui.seen = last;
        assert!(!panel_body_shown(&app, ID));
        assert_eq!(replay_row(&mut app, &ctx).0, newest);
        run(&mut app, OPEN_PANEL, json!({}));
        assert!(panel_body_shown(&app, ID), "the submenu's row opens the panel");
        assert_eq!(replay_row(&mut app, &ctx).0, "Replay Rectangle");
        run(&mut app, "window.panel.minimize", json!({ "panel": ID, "minimized": true }));
        assert_eq!(replay_row(&mut app, &ctx).0, newest, "the panel is minimized to its title bar");
        run(&mut app, OPEN_PANEL, json!({}));
        assert_eq!(replay_row(&mut app, &ctx).0, "Replay Rectangle", "the submenu's row expands the panel");
        for command in [REPLAY, TOGGLE_RECORDING, LIMIT, OPEN_PANEL] {
            assert!(app.run(command, json!({ "id": first })).unwrap_err().contains("`id`"), "{command} takes no params");
        }

        run(&mut app, "select.none", json!({}));
        assert_eq!(replay_row(&mut app, &ctx).1, None, "a rectangle needs no selection");
        app.ui.action_studio_ui.selection = Selection::default();
        let (label, off) = replay_row(&mut app, &ctx);
        assert_eq!(label, newest, "nothing is selected in the panel");
        let off = off.expect("nothing is selected to rotate");
        assert!(app.run(REPLAY, json!({})).unwrap_err().contains(&off), "the command fails with the reason the row gives");
        for speed in [PlaybackSpeed::Step, PlaybackSpeed::Pause] {
            app.ui.action_playback.speed = speed;
            assert_eq!(app.run(REPLAY, json!({})), Err(off.clone()));
            assert!(app.ui.action_studio_ui.playing.is_none());
            assert_eq!(app.run(PLAY_ENTRY, json!({ "id": last })), Err(off.clone()));
            assert!(app.ui.action_studio_ui.playing.is_none());
        }

        // The panel selects a new entry when it draws, and the row does not wait for that.
        app.ui.action_studio_ui.selection = Selection::single(first);
        run(&mut app, "shape.ellipse", json!({ "x": 10, "y": 60, "width": 20, "height": 20 }));
        assert_eq!(replay_row(&mut app, &ctx).0, "Replay Ellipse");
    }

    /// Playing from the menu is one undo step, for an entry, a group and a locked entry, and records nothing. An id
    /// that names nothing fails as in the panel.
    #[test]
    fn playing_is_one_undo_step_and_records_nothing() {
        let (mut app, ctx) = recording_app();
        rectangle(&mut app, 10);
        rectangle(&mut app, 40);
        let ids = [0, 1].map(|at| app.session.active().unwrap().action_studio.nodes[at].id());
        run(&mut app, "actionStudio.setLock", json!({ "id": ids[1], "lock": "full" }));
        let list = app.session.active().unwrap().action_studio.revision();
        let plays = |app: &mut VectorcraftApp, command: &str, params: Value, drawn: usize| {
            let before = (undo_steps(app), objects(app));
            run(app, command, params);
            assert_eq!((undo_steps(app), objects(app)), (before.0 + 1, before.1 + drawn), "{command}");
        };
        plays(&mut app, REPLAY, json!({}), 1);
        plays(&mut app, PLAY_ENTRY, json!({ "id": ids[1] }), 1);
        assert_eq!(app.session.active().unwrap().action_studio.revision(), list, "playing records nothing");

        run(&mut app, "actionStudio.setLock", json!({ "id": ids[1], "lock": "none" }));
        let group = run(&mut app, "actionStudio.group", json!({ "id": ids[1], "target": ids[0] }))["group"].clone();
        plays(&mut app, PLAY_ENTRY, json!({ "id": group }), 2);
        assert_eq!(app.session.active().unwrap().action_studio.entry_count(), 2);

        let unknown = app.run(PLAY_ENTRY, json!({ "id": 9999 })).unwrap_err();
        assert_eq!(unknown, app.run("actionStudio.play", json!({ "id": 9999 })).unwrap_err());
        assert!(app.run(PLAY_ENTRY, json!({ "id": "1" })).unwrap_err().contains("`id`"));
        for speed in [PlaybackSpeed::Step, PlaybackSpeed::Pause] {
            app.ui.action_playback.speed = speed;
            assert_eq!(app.run(PLAY_ENTRY, json!({ "id": 9999 })).unwrap_err(), unknown);
            assert!(app.ui.action_studio_ui.playing.is_none());
        }

        // With another speed than Accelerated the entries play one by one, as from the panel.
        app.ui.action_playback.speed = PlaybackSpeed::Step;
        let before = undo_steps(&app);
        run(&mut app, PLAY_ENTRY, json!({ "id": group }));
        assert_eq!(undo_steps(&app), before, "the frames that follow play them");
        let queued = |app: &VectorcraftApp| app.ui.action_studio_ui.playing.as_ref().map(|playing| playing.entries.clone());
        assert_eq!(queued(&app), Some(ids.to_vec()));

        // The rows are dimmed until that playback ends, and playing another entry leaves it as it is.
        assert_eq!(replay_row(&mut app, &ctx).1, Some(STILL_PLAYING.into()));
        let rows_on = |app: &VectorcraftApp| {
            let items = app.menus.laid.items().into_iter();
            items.filter(|item| item.command.id == PLAY_ENTRY).map(|item| item.enabled).collect::<Vec<_>>()
        };
        assert_eq!(rows_on(&app), [false; 3]);
        assert_eq!(app.run(PLAY_ENTRY, json!({ "id": ids[0] })), Err(STILL_PLAYING.to_string()));
        assert_eq!(app.run(REPLAY, json!({})), Err(STILL_PLAYING.to_string()));
        assert_eq!(queued(&app), Some(ids.to_vec()));
        app.ui.action_studio_ui.playing = None;
        assert_eq!(replay_row(&mut app, &ctx).1, None);
        assert_eq!(rows_on(&app), [true; 3]);
    }

    /// The submenu has the panel's rows: a group with its entries below it while it is expanded, renamed entries by
    /// their names, as many as the history limit keeps, and each document's own.
    #[test]
    fn the_submenu_lists_what_the_panel_shows() {
        let (mut app, ctx) = recording_app();
        assert_eq!(listed(&mut app, &ctx), [NOTHING_RECORDED]);
        for x in [10, 40, 70] {
            rectangle(&mut app, x);
        }
        run(&mut app, "actionStudio.rename", json!({ "id": 1, "name": "Undo" }));
        assert_eq!(listed(&mut app, &ctx), ["Undo", "Rectangle", "Rectangle"]);
        let group = run(&mut app, "actionStudio.group", json!({ "id": 2, "target": 1 }))["group"].clone();
        assert_eq!(listed(&mut app, &ctx), ["Group", "    Undo", "    Rectangle", "Rectangle"]);
        run(&mut app, "actionStudio.setCollapsed", json!({ "id": group, "collapsed": true }));
        assert_eq!(listed(&mut app, &ctx), ["Group", "Rectangle"]);
        run(&mut app, "actionStudio.setLimit", json!({ "limit": 1 }));
        assert_eq!(listed(&mut app, &ctx), ["Rectangle"]);

        run(&mut app, "file.new", json!({ "width": 100, "height": 100 }));
        assert_eq!(listed(&mut app, &ctx), [NOTHING_RECORDED], "another document has its own list");
        run(&mut app, "window.previousDocument", json!({}));
        assert_eq!(listed(&mut app, &ctx), ["Rectangle"]);
        // The Home screen covers the document: the rows stay and are dimmed.
        run(&mut app, "app.home", json!({}));
        assert_eq!(listed(&mut app, &ctx), ["Rectangle"]);
        let row = |app: &VectorcraftApp| app.menus.laid.items().into_iter().find(|item| item.command.id == PLAY_ENTRY).map(|item| item.enabled);
        assert_eq!(row(&app), Some(false));
        for id in [REPLAY, TOGGLE_RECORDING, LIMIT] {
            assert!(!app.menus.states.get(&CommandRef::new(id)).is_some_and(CommandState::is_enabled), "{id}");
        }
    }

    /// Both Edit menu labels show move distances. They follow the unit, nudge preferences, and number format
    /// while recording is paused.
    #[test]
    fn a_move_shows_its_distance_in_the_documents_unit() {
        let (app, ctx) = recording_app();
        let mut app = crate::testing::windowed_in(app, &ctx);
        crate::testing::set_number_region(&mut app, &ctx, "en-US");
        rectangle(&mut app, 10);
        run(&mut app, "object.move", json!({ "dx": 72, "dy": 0 }));
        run(&mut app, "object.nudge", json!({ "dx": 0, "dy": -1 }));
        assert_eq!(listed(&mut app, &ctx), ["Rectangle", "Move X +72 pt", "Nudge Y -1 pt"]);
        assert_eq!(replay_row(&mut app, &ctx).0, "Replay Nudge Y -1 pt");
        run(&mut app, "actionStudio.setRecording", json!({ "paused": true }));
        app.session.prefs.keyboard_increment = 36.0;
        assert_eq!(listed(&mut app, &ctx), ["Rectangle", "Move X +72 pt", "Nudge Y -36 pt"]);
        run(&mut app, "document.setUnits", json!({ "units": "in" }));
        assert_eq!(listed(&mut app, &ctx), ["Rectangle", "Move X +1 in", "Nudge Y -0.5 in"]);
        assert_eq!(replay_row(&mut app, &ctx).0, "Replay Nudge Y -0.5 in");
        run(&mut app, "prefs.set", json!({ "key": "constrainAngle", "value": 90 }));
        assert_eq!(listed(&mut app, &ctx), ["Rectangle", "Move X +1 in", "Nudge X -0.5 in"]);
        assert_eq!(replay_row(&mut app, &ctx).0, "Replay Nudge X -0.5 in");
        crate::testing::set_number_region(&mut app, &ctx, "de-DE");
        assert_eq!(listed(&mut app, &ctx), ["Rectangle", "Move X +1 in", "Nudge X -0,5 in"]);
        assert_eq!(replay_row(&mut app, &ctx).0, "Replay Nudge X -0,5 in");
    }

    /// A fill or stroke of none says which of the two it is, in the submenu and in Edit › Replay.
    #[test]
    fn a_paint_of_none_names_its_command() {
        let (mut app, ctx) = recording_app();
        rectangle(&mut app, 10);
        for command in ["paint.setFill", "paint.setStroke"] {
            run(&mut app, command, json!({ "none": true }));
            let label = vectorcraft_engine::find_command(command).expect("the command").label;
            let name = format!("none [{label}]");
            assert_eq!(listed(&mut app, &ctx).last(), Some(&name));
            assert_eq!(replay_row(&mut app, &ctx).0, format!("Replay {name}"));
        }
    }

    /// A renamed matrix transform, effect or paint of none keeps its kind in brackets, after the amount when it has one.
    /// A renamed command of one kind shows no brackets.
    #[test]
    fn a_renamed_entry_keeps_its_kind() {
        let (app, ctx) = recording_app();
        let mut app = crate::testing::windowed_in(app, &ctx);
        crate::testing::set_number_region(&mut app, &ctx, "en-US");
        rectangle(&mut app, 10);
        for (command, params, shown) in [
            ("object.transform", json!({ "matrix": [1, 0, 0, 1, 72, 0] }), "Mine X +72 pt [Move]"),
            ("object.move", json!({ "dx": 72, "dy": 0 }), "Mine X +72 pt"),
            ("effect.apply", json!({ "effect": "stylize.dropShadow" }), "Mine [Drop Shadow]"),
            ("paint.setFill", json!({ "none": true }), "Mine [none]"),
        ] {
            run(&mut app, command, params);
            let id = app.session.active().and_then(|st| st.action_studio.newest_entry()).expect("the entry").id;
            run(&mut app, "actionStudio.rename", json!({ "id": id, "name": "Mine" }));
            assert_eq!(listed(&mut app, &ctx).last().map(String::as_str), Some(shown), "{command}");
            assert_eq!(replay_row(&mut app, &ctx).0, format!("Replay {shown}"), "{command}");
        }
    }

    /// Clicks in the drawn menus: while the list is empty and recording is paused, the submenu says that nothing is
    /// recorded and resumes recording, and later a click on a row plays its entry.
    #[test]
    fn the_drawn_submenu_resumes_recording_and_plays_an_entry() {
        fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
            refresh(app, ui.ctx());
            craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
        }
        let (mut app, _) = recording_app();
        run(&mut app, "actionStudio.setRecording", json!({ "paused": true }));
        let mut menu = Panel::new(app, draw);
        let open = |menu: &mut Panel| {
            menu.click("Edit");
            menu.click("Recorded Operations");
        };
        open(&mut menu);
        assert!(menu.shows(NOTHING_RECORDED) && !menu.menu_item_enabled(NOTHING_RECORDED));
        menu.click_menu_item(RESUME);
        assert!(!menu.app().session.active().unwrap().action_studio.recording_paused);

        rectangle(&mut menu.app(), 10);
        menu.frame();
        open(&mut menu);
        assert!(menu.shows("Pause Recording") && !menu.shows(NOTHING_RECORDED), "{:?}", menu.texts());
        let drawn = objects(&menu.app());
        menu.click_menu_item("Rectangle");
        assert_eq!(objects(&menu.app()), drawn + 1, "the click drew the rectangle again");
        assert_eq!(menu.app().session.active().unwrap().action_studio.entry_count(), 1);

        // An entry named after a command that opens a dialog plays too.
        run(&mut menu.app(), "object.rotate", json!({ "angle": 30 }));
        menu.frame();
        let before = undo_steps(&menu.app());
        open(&mut menu);
        menu.click_menu_item("Rotate 30°");
        assert!(!menu.app().any_dialog_open(), "the row opens no dialog");
        assert_eq!(undo_steps(&menu.app()), before + 1);
    }
}
