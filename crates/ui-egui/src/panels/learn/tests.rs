use egui::accesskit::{Node, Role, Toggled};
use serde_json::json;
use vectorcraft_engine::Session;

use super::{ID, Practice, Tab, View, catalog, show, visible};
use crate::VectorcraftApp;
use crate::tests_labels::painted_text;

include!("../../tests/support/panels/learn/tests.rs");

const SCREEN: egui::Rect = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1400.0, 800.0));

/// One frame of `draw` with screen-reader nodes on, given the app's frame input as the hosts give it → the nodes.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>, draw: fn(&mut VectorcraftApp, &mut egui::Ui)) -> Vec<Node> {
    let out = crate::testing::part_frame(app, ctx, egui::RawInput { events, screen_rect: Some(SCREEN), ..Default::default() }, draw);
    out.platform_output.accesskit_update.map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
}

/// The center of the node labeled `name`.
fn center(nodes: &[Node], name: &str) -> Option<egui::Pos2> {
    center_where(nodes, |label| label == name)
}

/// The center of the first node whose label `pick` takes.
fn center_where(nodes: &[Node], pick: impl Fn(&str) -> bool) -> Option<egui::Pos2> {
    let b = nodes.iter().find(|n| n.label().is_some_and(&pick))?.bounds()?;
    Some(egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
}

/// Click the node labeled `name` in the nodes `run` gives for a frame with the events it is passed.
fn click_with(app: &mut VectorcraftApp, name: &str, mut run: impl FnMut(&mut VectorcraftApp, Vec<egui::Event>) -> Vec<Node>) {
    run(app, vec![]);
    let at = center(&run(app, vec![]), name).unwrap_or_else(|| panic!("{name} is drawn"));
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    run(app, vec![egui::Event::PointerMoved(at), press(true)]);
    run(app, vec![press(false)]);
}

/// Click the node labeled `name` in what `draw` draws.
fn click(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str, draw: fn(&mut VectorcraftApp, &mut egui::Ui)) {
    click_with(app, name, |app, events| frame(app, ctx, events, draw));
}

/// One frame of the whole app with `events`: the shell draws the app bar and applies the panels' toggles.
fn shell_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<Node> {
    frame(app, ctx, events, |app, ui| app.ui(ui))
}

/// Hide the panels as Tab does: `window.dock`, applied by one shell frame.
fn hide_panels(app: &mut VectorcraftApp, ctx: &egui::Context) {
    app.run("window.dock", json!({})).unwrap();
    shell_frame(app, ctx, vec![]);
}

fn shown(app: &VectorcraftApp) -> bool {
    crate::panel_docking::showing(&app.ui, ID)
}

/// The command and params of Window › Learn.
fn window_learn(app: &VectorcraftApp) -> (String, serde_json::Value) {
    let entry = crate::menus::menu_entries(app).into_iter().find(|e| e.path == ["Window"] && e.label == "Learn").expect("Window › Learn");
    (entry.command.expect("Window › Learn runs a command"), entry.params)
}

/// Window › Learn shows and hides the panel, as `window.learn` does.
#[test]
fn window_learn_shows_and_hides_the_panel() {
    let mut app = app();
    let (cmd, params) = window_learn(&app);
    app.run(&cmd, params.clone()).unwrap();
    assert!(shown(&app));
    assert_eq!(crate::menus::checked(&app, &cmd, &params), Some(true), "Window › Learn is checked");
    app.run(&cmd, params.clone()).unwrap();
    assert!(!shown(&app));
    assert_eq!(crate::menus::checked(&app, &cmd, &params), Some(false));
    assert_eq!(app.run("window.learn", json!({"show": true})).unwrap(), json!(true));
    assert_eq!(app.run("window.learn", json!({"show": true})).unwrap(), json!(true), "shown stays shown");
    assert_eq!(app.run("window.learn", json!({})).unwrap(), json!(false));
    assert!(app.run("window.learn", json!({"show": "yes"})).is_err());
    assert!(!shown(&app));
}

/// With the dock hidden, Learn as the front panel is not visible: `window.learn` and Window › Learn
/// show the dock instead of closing the panel.
#[test]
fn window_learn_shows_a_hidden_dock() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    let (cmd, params) = window_learn(&app);
    assert_eq!(app.run("window.learn", json!({"show": true})).unwrap(), json!(true));
    hide_panels(&mut app, &ctx);
    assert_eq!(crate::menus::checked(&app, &cmd, &params), Some(false), "Window › Learn is unchecked");
    assert_eq!(app.run("window.learn", json!({"show": false})).unwrap(), json!(false));
    assert!(shown(&app) && !visible(&app), "hiding a panel that cannot be seen changes nothing");
    app.run(&cmd, params).unwrap();
    // The window's shell shows the dock in its next pass, as it hid it.
    shell_frame(&mut app, &ctx, vec![]);
    assert!(visible(&app), "Window › Learn shows the dock");
    // A full screen mode hides the panels: the panel stays the front one and shows when it ends.
    app.ui.screen_mode = 3;
    assert_eq!(app.run("window.learn", json!({})).unwrap(), json!(false));
    assert!(shown(&app));
    app.ui.screen_mode = 0;
    assert_eq!(app.run("window.learn", json!({})).unwrap(), json!(false));
    assert!(!shown(&app));
}

/// `learn.show` opens the panel on a tutorial's steps; `learn.list` lists every tutorial.
#[test]
fn learn_show_opens_a_tutorial_and_learn_list_lists_them() {
    let mut app = app();
    let shown_tutorial = app.run("learn.show", json!({"tutorial": "gradient"})).unwrap();
    assert_eq!(shown_tutorial["skill"], "color");
    assert_eq!(shown_tutorial["steps"].as_array().map(Vec::len), Some(3));
    assert!(shown(&app));
    assert_eq!(app.ui.learn, View { tab: Tab::Skills, skill: Some("color"), tutorial: Some("gradient") });
    let list = app.run("learn.list", json!({})).unwrap();
    let skills = list["skills"].as_array().unwrap();
    assert_eq!(skills.len(), catalog::SKILLS.len());
    let count: usize = skills.iter().map(|s| s["tutorials"].as_array().map_or(0, Vec::len)).sum();
    assert_eq!(count, catalog::SKILLS.iter().map(|s| s.tutorials.len()).sum::<usize>());
    assert_eq!(skills[2]["tutorials"][1], json!({"id": "gradient", "title": "Add a gradient", "steps": 3, "finished": false, "completedSteps": []}));
    assert_eq!((skills[2]["done"].clone(), skills[2]["total"].clone()), (json!(0), json!(3)));
}

/// View more opens the tutorial's sample as a new untitled document beside a modified one, which
/// stays as it was; another tutorial opens another sample, and View more again opens another copy.
#[test]
fn view_more_opens_the_tutorial_s_sample_as_a_new_untitled_document() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    let work = app.session.documents()[0].doc.node_count();
    let (skill, tutorial) = catalog::tutorial("pen-paths").unwrap();
    app.ui.learn = View { tab: Tab::Skills, skill: Some(skill.id), tutorial: Some(tutorial.id) };
    click(&mut app, &ctx, "View more", show);
    let docs = app.session.documents();
    assert_eq!(docs.len(), 2, "{}", app.ui.status);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(docs[0].doc.node_count(), work, "the open document stays as it was");
    assert!(docs[1].path.is_none() && docs[1].title().starts_with("Untitled-"), "{}", docs[1].title());
    let pen = docs[1].doc.node_count();
    assert_eq!(app.ui.learn_practice, Practice { opened: vec!["pen-paths"] });
    assert!(app.ui.learn_progress.is_empty(), "opening a sample marks nothing");

    let r = app.run("learn.openSample", json!({"tutorial": "gradient"})).unwrap();
    assert_eq!(r["tutorial"], "gradient");
    assert_eq!(r["index"], 2);
    assert_eq!(r["title"], json!(app.session.documents()[2].title()));
    assert_ne!(app.session.documents()[2].doc.node_count(), pen, "another tutorial, another sample");
    assert_eq!(app.ui.learn, View { tab: Tab::Skills, skill: Some("color"), tutorial: Some("gradient") });
    app.run("learn.openSample", json!({"tutorial": "gradient"})).unwrap();
    assert_eq!(app.session.documents().len(), 4, "View more again opens another copy");
    assert_eq!(app.ui.learn_practice.opened, ["pen-paths", "gradient"]);
}

/// Finish tutorial shows once the sample is open; finishing shows Next Up with the next
/// tutorial's title, and Next Up shows that tutorial without opening its sample.
#[test]
fn finishing_a_tutorial_offers_next_up_in_its_skill() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    let (skill, tutorial) = catalog::tutorial("pen-paths").unwrap();
    app.ui.learn = View { tab: Tab::Skills, skill: Some(skill.id), tutorial: Some(tutorial.id) };
    let text = painted_text(&mut app, show);
    assert!(text.contains("View more") && !text.contains("Finish tutorial") && !text.contains("Next Up"), "{text}");
    click(&mut app, &ctx, "View more", show);
    let text = painted_text(&mut app, show);
    assert!(text.contains("Finish tutorial") && !text.contains("Next Up"), "{text}");
    click(&mut app, &ctx, "Finish tutorial", show);
    assert_eq!(app.ui.learn_progress.finished, ["pen-paths"]);
    let text = painted_text(&mut app, show);
    assert!(text.contains("Next Up") && text.contains("Draw smooth curves") && !text.contains("Finish tutorial"), "{text}");
    let docs = app.session.documents().len();
    click(&mut app, &ctx, "Next Up", show);
    assert_eq!(app.ui.learn, View { tab: Tab::Skills, skill: Some("draw"), tutorial: Some("smooth-curves") });
    assert_eq!(app.session.documents().len(), docs, "Next Up opens no sample");
    let text = painted_text(&mut app, show);
    assert!(text.contains("View more") && !text.contains("Finish tutorial") && !text.contains("Next Up"), "{text}");
}

/// A skill's last tutorial, finished, says so and offers Back to skills instead of Next Up, even
/// when another skill follows; `learn.next` there is an error.
#[test]
fn the_last_tutorial_of_a_skill_offers_back_to_skills() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    for id in ["add-headline", "outline-type"] {
        app.run("learn.openSample", json!({"tutorial": id})).unwrap();
        assert_eq!(app.run("learn.finish", json!({"tutorial": id})).unwrap(), json!({"tutorial": id, "finished": true, "next": null}));
        let text = painted_text(&mut app, show);
        assert!(text.contains("You finished the last tutorial in this skill.") && !text.contains("Next Up"), "{text}");
        let before = app.ui.learn.clone();
        assert_eq!(app.run("learn.next", json!({"tutorial": id})).unwrap_err(), format!("`{id}` is the last tutorial in its skill"));
        assert_eq!(app.ui.learn, before);
        click(&mut app, &ctx, "Back to skills", show);
        assert_eq!(app.ui.learn, View { tab: Tab::Skills, skill: None, tutorial: None });
    }
}

/// `learn.finish` needs the sample opened, and finishing again keeps one entry; `learn.next` needs
/// the tutorial finished and answers the next tutorial.
#[test]
fn learn_finish_and_learn_next_follow_the_practice() {
    let mut app = app();
    let open = "open the practice sample of `gradient` first (see learn.openSample)";
    assert_eq!(app.run("learn.finish", json!({"tutorial": "gradient"})).unwrap_err(), open);
    assert_eq!(app.run("learn.next", json!({"tutorial": "gradient"})).unwrap_err(), "finish `gradient` first (see learn.finish)");
    assert_eq!(app.ui.learn_practice, Practice::default());
    assert!(app.ui.learn_progress.is_empty());
    app.run("learn.openSample", json!({"tutorial": "gradient"})).unwrap();
    assert_eq!(app.run("learn.next", json!({"tutorial": "gradient"})).unwrap_err(), "finish `gradient` first (see learn.finish)");
    for _ in 0..2 {
        let r = app.run("learn.finish", json!({"tutorial": "gradient"})).unwrap();
        assert_eq!(r, json!({"tutorial": "gradient", "finished": true, "next": "copy-colors"}));
    }
    assert_eq!(app.ui.learn_progress.finished, ["gradient"], "finishing again keeps one entry");
    let r = app.run("learn.next", json!({"tutorial": "gradient"})).unwrap();
    assert_eq!(r, json!({"skill": "color", "tutorial": "copy-colors", "title": "Copy colors from other art"}));
    assert!(shown(&app));
    assert_eq!(app.ui.learn, View { tab: Tab::Skills, skill: Some("color"), tutorial: Some("copy-colors") });
}

/// `learn.skills` shows the panel on the Skills tab with the list of skills and answers what
/// `learn.list` answers. Back to skills and the Quick skill guide card run it: each one also shows
/// a panel that was hidden, as the command does.
#[test]
fn learn_skills_shows_the_list_of_skills() {
    let skills = View { tab: Tab::Skills, skill: None, tutorial: None };
    assert!(crate::menus::UI_COMMANDS.iter().any(|c| c.0 == "learn.skills"), "learn.skills is in the UI command catalog");
    let mut app = app();
    app.run("learn.show", json!({"tutorial": "gradient"})).unwrap();
    app.run("window.learn", json!({"show": false})).unwrap();
    assert!(!shown(&app));
    let list = app.run("learn.list", json!({})).unwrap();
    assert_eq!(app.run("learn.skills", json!({})).unwrap(), list);
    assert_eq!(app.ui.learn, skills);
    assert!(shown(&app));

    // Back to skills, after a skill's last tutorial.
    let mut app = self::app();
    let ctx = app.ui_ctx.clone().expect("a window");
    app.run("learn.openSample", json!({"tutorial": "outline-type"})).unwrap();
    app.run("learn.finish", json!({"tutorial": "outline-type"})).unwrap();
    assert!(!shown(&app));
    click(&mut app, &ctx, "Back to skills", show);
    assert_eq!(app.ui.learn, skills);
    assert!(shown(&app), "Back to skills runs learn.skills");

    // The Quick skill guide card on the For you tab.
    let mut app = self::app();
    let ctx = app.ui_ctx.clone().expect("a window");
    assert!(!shown(&app));
    click(&mut app, &ctx, "Quick skill guide", show);
    assert_eq!(app.ui.learn, skills);
    assert!(shown(&app), "the Quick skill guide card runs learn.skills");
}

/// The practice commands reject a missing, mistyped or unknown tutorial id and change nothing.
#[test]
fn the_practice_commands_reject_a_missing_or_unknown_tutorial() {
    let mut app = app();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    for cmd in ["learn.openSample", "learn.finish", "learn.next"] {
        for (params, error) in [
            (json!({}), "missing `tutorial` (see learn.list)"),
            (json!({"tutorial": null}), "missing `tutorial` (see learn.list)"),
            (json!({"tutorial": 3}), "`tutorial` must be a string"),
            (json!({"tutorial": "nope"}), "unknown tutorial `nope` (see learn.list)"),
        ] {
            assert_eq!(app.run(cmd, params).unwrap_err(), error, "{cmd}");
            assert_eq!(app.ui.learn, View::default());
            assert_eq!(app.ui.learn_practice, Practice::default());
            assert!(app.ui.learn_progress.is_empty());
            assert_eq!(app.session.documents().len(), 1);
            assert!(!shown(&app));
        }
    }
}

/// A missing, mistyped or unknown tutorial id is an error and leaves the panel as it was.
#[test]
fn learn_show_rejects_a_missing_or_unknown_tutorial() {
    let mut app = app();
    let before = app.ui.learn.clone();
    for (params, error) in [
        (json!({}), "missing `tutorial` (see learn.list)"),
        (json!({"tutorial": 3}), "`tutorial` must be a string"),
        (json!({"tutorial": "nope"}), "unknown tutorial `nope` (see learn.list)"),
    ] {
        assert_eq!(app.run("learn.show", params).unwrap_err(), error);
        assert_eq!(app.ui.learn, before);
        assert!(!shown(&app));
    }
}

/// The tab buttons, a skill's row, a tutorial's row and Back run `learn.tab`, `learn.skill`,
/// `learn.show` and `learn.back`: each one also shows a panel that was hidden, as the command does.
#[test]
fn the_tabs_rows_and_back_run_their_commands() {
    for cmd in ["learn.tab", "learn.skill", "learn.back"] {
        assert!(crate::menus::UI_COMMANDS.iter().any(|c| c.0 == cmd), "{cmd} is in the UI command catalog");
    }
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    let (skill, tutorial) = catalog::tutorial("gradient").unwrap();
    let press = |app: &mut VectorcraftApp, name: &str, view: View| {
        app.run("window.learn", json!({"show": false})).unwrap();
        assert!(!shown(app));
        click(app, &ctx, name, show);
        assert_eq!(app.ui.learn, view, "{name}");
        assert!(shown(app), "{name} runs its command: {}", app.ui.status);
    };
    press(&mut app, "Skills", View { tab: Tab::Skills, skill: None, tutorial: None });
    press(&mut app, skill.title, View { tab: Tab::Skills, skill: Some(skill.id), tutorial: None });
    press(&mut app, tutorial.title, View { tab: Tab::Skills, skill: Some(skill.id), tutorial: Some(tutorial.id) });
    press(&mut app, "For you", View { tab: Tab::ForYou, skill: Some(skill.id), tutorial: Some(tutorial.id) });
    press(&mut app, "Skills", View { tab: Tab::Skills, skill: Some(skill.id), tutorial: Some(tutorial.id) });
    press(&mut app, "Back", View { tab: Tab::Skills, skill: Some(skill.id), tutorial: None });
    press(&mut app, "Back", View { tab: Tab::Skills, skill: None, tutorial: None });
}

/// A click on the skill or the tutorial that was opened before, after Back, opens it again.
#[test]
fn a_click_on_the_skill_or_tutorial_opened_before_opens_it_again() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    let (skill, tutorial) = catalog::tutorial("gradient").unwrap();
    let open_skill = View { tab: Tab::Skills, skill: Some(skill.id), tutorial: None };
    let open_tutorial = View { tutorial: Some(tutorial.id), ..open_skill.clone() };
    let skills = View { tab: Tab::Skills, skill: None, tutorial: None };
    for (name, view) in [
        ("Skills", skills.clone()),
        (skill.title, open_skill.clone()),
        (tutorial.title, open_tutorial.clone()),
        ("Back", open_skill.clone()),
        (tutorial.title, open_tutorial.clone()),
        ("Back", open_skill.clone()),
        ("Back", skills.clone()),
        (skill.title, open_skill.clone()),
    ] {
        click(&mut app, &ctx, name, show);
        assert_eq!(app.ui.learn, view, "{name}");
    }
}

/// Enter on the tutorial that was opened before, after Back and Tab into the list, opens it again.
#[test]
fn enter_on_the_tutorial_opened_before_opens_it_again() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    let (_, tutorial) = catalog::tutorial("gradient").unwrap();
    app.run("learn.show", json!({"tutorial": tutorial.id})).unwrap();
    let opened = app.ui.learn.clone();
    let key = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
    click(&mut app, &ctx, "Back", show);
    click(&mut app, &ctx, tutorial.title, show);
    assert_eq!(app.ui.learn, opened, "a click opens it");
    click(&mut app, &ctx, "Back", show);
    let focused = |app: &mut VectorcraftApp, events| {
        let input = egui::RawInput { events, screen_rect: Some(SCREEN), ..Default::default() };
        let update = crate::testing::part_frame(app, &ctx, input, show).platform_output.accesskit_update?;
        update.nodes.into_iter().find(|(id, _)| *id == update.focus).and_then(|(_, n)| n.label().map(str::to_owned))
    };
    let on_row = (0..10).any(|_| focused(&mut app, vec![key(egui::Key::Tab)]).as_deref() == Some(tutorial.title));
    assert!(on_row, "Tab reaches the tutorial's row");
    frame(&mut app, &ctx, vec![key(egui::Key::Enter)], show);
    frame(&mut app, &ctx, vec![], show);
    assert_eq!(app.ui.learn, opened, "Enter opens it");
}

/// `learn.tab` switches tabs and keeps what the Skills tab had open; `learn.skill` opens a skill's
/// tutorials and answers the skill as `learn.list` lists it; `learn.back` goes up one level and
/// keeps the view on the list of skills and on the For you tab.
#[test]
fn learn_tab_skill_and_back_move_the_view() {
    let mut app = app();
    let list = app.run("learn.list", json!({})).unwrap();
    assert_eq!(app.run("learn.skill", json!({"skill": "color"})).unwrap(), list["skills"][2]);
    assert!(shown(&app));
    assert_eq!(app.ui.learn, View { tab: Tab::Skills, skill: Some("color"), tutorial: None });
    app.run("learn.show", json!({"tutorial": "gradient"})).unwrap();
    let view = json!({"tab": "forYou", "skill": "color", "tutorial": "gradient"});
    assert_eq!(app.run("learn.tab", json!({"tab": "forYou"})).unwrap(), view);
    assert_eq!(app.run("learn.back", json!({})).unwrap(), view, "Back on the For you tab keeps the view");
    assert_eq!(app.run("learn.tab", json!({"tab": "skills"})).unwrap(), json!({"tab": "skills", "skill": "color", "tutorial": "gradient"}));
    assert_eq!(app.run("learn.back", json!({})).unwrap(), json!({"tab": "skills", "skill": "color", "tutorial": null}));
    let skills = json!({"tab": "skills", "skill": null, "tutorial": null});
    assert_eq!(app.run("learn.back", json!({})).unwrap(), skills);
    assert_eq!(app.run("learn.back", json!({})).unwrap(), skills, "Back on the list of skills keeps the view");
    app.run("window.learn", json!({"show": false})).unwrap();
    assert_eq!(app.run("learn.back", json!({})).unwrap(), skills);
    assert!(shown(&app), "learn.back shows the panel");
}

/// `learn.tab` and `learn.skill` reject a missing, mistyped or unknown value and change nothing.
#[test]
fn learn_tab_and_learn_skill_reject_a_missing_or_unknown_value() {
    let mut app = app();
    let before = app.ui.learn.clone();
    let skills = catalog::SKILLS.iter().map(|s| s.id).collect::<Vec<_>>().join(", ");
    for (cmd, params, error) in [
        ("learn.tab", json!({}), "missing `tab`".to_string()),
        ("learn.tab", json!({"tab": null}), "missing `tab`".to_string()),
        ("learn.tab", json!({"tab": 1}), "`tab` must be a string".to_string()),
        ("learn.tab", json!({"tab": "Skills"}), "`tab` must be one of forYou, skills".to_string()),
        ("learn.skill", json!({}), "missing `skill`".to_string()),
        ("learn.skill", json!({"skill": ["draw"]}), "`skill` must be a string".to_string()),
        ("learn.skill", json!({"skill": "nope"}), format!("`skill` must be one of {skills}")),
    ] {
        assert_eq!(app.run(cmd, params.clone()).unwrap_err(), error, "{cmd} {params}");
        assert_eq!(app.ui.learn, before);
        assert!(!shown(&app));
    }
}

/// The Pen tutorial's steps, as the panel shows them.
fn pen_paths(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    app.ui.learn = View { tab: Tab::Skills, skill: Some("draw"), tutorial: Some("pen-paths") };
    show(app, ui);
}

/// A step's tool name is a link; a click on it locates that tool without choosing it, and
/// `learn.show` gives the step's text without the link's brackets.
#[test]
fn a_tool_name_in_a_step_is_a_link_that_locates_the_tool() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    let nodes = frame(&mut app, &ctx, vec![], pen_paths);
    let link = nodes.iter().find(|n| n.label().is_some_and(|l| l == "Pen tool")).expect("the Pen tool link");
    assert_eq!(link.role(), egui::accesskit::Role::Link);
    assert_eq!(nodes.iter().filter(|n| n.role() == egui::accesskit::Role::Link).count(), 1, "only the step that names a tool has a link");
    click(&mut app, &ctx, "Pen tool", pen_paths);
    let located = app.ui.learn_locate.as_ref().map(|l| (l.tool, l.target.clone()));
    assert_eq!(located, Some(("pen", super::locate::Target::Tools)), "{}", app.ui.status);
    assert_eq!(app.session.tool_id(), "selection", "the link does not choose the tool");
    let shown_tutorial = app.run("learn.show", json!({"tutorial": "pen-paths"})).unwrap();
    assert_eq!(shown_tutorial["steps"][0], "Choose the Pen tool.");
}

/// A missing, mistyped or unknown tool id is an error and changes nothing.
#[test]
fn learn_locate_tool_rejects_a_missing_or_unknown_tool() {
    let mut app = app();
    // PLAN: assumed `crate::toolbar::set_shown(app: &mut VectorcraftApp, shown: bool)` and `crate::toolbar::shown(ui: &UiState) -> bool` (ch.P4, chrome-w10).
    crate::toolbar::set_shown(&mut app, false);
    for (params, error) in [
        (json!({}), "tool (a tool id) is required"),
        (json!({"tool": null}), "tool (a tool id) is required"),
        (json!({"tool": 3}), "`tool` must be a string"),
        (json!({"tool": "nope"}), "unknown tool `nope`"),
    ] {
        assert_eq!(app.run("learn.locateTool", params).unwrap_err(), error);
        assert!(app.ui.learn_locate.is_none() && !crate::toolbar::shown(&app.ui) && !app.ui.tools_drawer);
    }
}

/// With the toolbars hidden by Presentation Mode or by Tab, nothing can be marked: the reply says
/// so and the screen stays as it is.
#[test]
fn learn_locate_tool_is_unavailable_while_the_toolbars_are_hidden() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    app.ui.screen_mode = 3;
    let reply = app.run("learn.locateTool", json!({"tool": "pen"})).unwrap();
    assert_eq!((reply["location"].as_str(), reply["reason"].is_string()), (Some("unavailable"), true), "{reply}");
    assert!(app.ui.learn_locate.is_none());
    app.ui.screen_mode = 0;
    hide_panels(&mut app, &ctx);
    assert!(!crate::panel_docking::panels_shown(&app));
    let reply = app.run("learn.locateTool", json!({"tool": "pen"})).unwrap();
    assert_eq!(reply["location"], "unavailable", "{reply}");
    assert!(app.ui.learn_locate.is_none() && !crate::panel_docking::panels_shown(&app), "Tab's state stays");
}

/// The screen-reader name of step `i` of the Pen tutorial's check box.
fn pen_step(i: usize) -> String {
    let (_, tutorial) = catalog::tutorial("pen-paths").unwrap();
    format!("{}. {}", i + 1, tutorial.steps[i].plain())
}

/// The check boxes of what `draw` draws, from the top, as (enabled, checked).
fn check_boxes(app: &mut VectorcraftApp, ctx: &egui::Context, draw: fn(&mut VectorcraftApp, &mut egui::Ui)) -> Vec<(bool, bool)> {
    let nodes = frame(app, ctx, vec![], draw);
    let mut boxes: Vec<&Node> = nodes.iter().filter(|n| n.role() == Role::CheckBox).collect();
    boxes.sort_by(|a, b| a.bounds().map_or(0.0, |r| r.y0).total_cmp(&b.bounds().map_or(0.0, |r| r.y0)));
    boxes.iter().map(|n| (!n.is_disabled(), n.toggled() == Some(Toggled::True))).collect()
}

/// Each step has a check box, off until the tutorial's sample is open. A click marks only its own
/// step and a second click clears it; marking every step does not finish the tutorial. A finished
/// tutorial shows every step done, and its check boxes and `learn.markStep` no longer change them.
#[test]
fn a_step_s_check_box_marks_only_that_step() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    assert_eq!(check_boxes(&mut app, &ctx, pen_paths), [(false, false); 3], "off before View more");
    click(&mut app, &ctx, &pen_step(1), pen_paths);
    assert!(app.ui.learn_progress.is_empty(), "a check box that is off changes nothing");
    app.run("learn.openSample", json!({"tutorial": "pen-paths"})).unwrap();
    click(&mut app, &ctx, &pen_step(1), pen_paths);
    assert_eq!(check_boxes(&mut app, &ctx, pen_paths), [(true, false), (true, true), (true, false)], "{}", app.ui.status);
    let list = app.run("learn.list", json!({})).unwrap();
    assert_eq!(list["skills"][1]["tutorials"][0]["completedSteps"], json!([1]));
    assert_eq!(list["skills"][1]["tutorials"][1]["completedSteps"], json!([]), "other tutorials stay as they are");
    click(&mut app, &ctx, &pen_step(1), pen_paths);
    assert!(app.ui.learn_progress.is_empty(), "a second click clears the mark");
    for i in 0..3 {
        click(&mut app, &ctx, &pen_step(i), pen_paths);
    }
    assert_eq!(check_boxes(&mut app, &ctx, pen_paths), [(true, true); 3]);
    assert!(!app.ui.learn_progress.is_finished("pen-paths"), "marking every step does not finish the tutorial");
    assert!(painted_text(&mut app, pen_paths).contains("Finish tutorial"));
    click(&mut app, &ctx, &pen_step(0), pen_paths);
    click(&mut app, &ctx, "Finish tutorial", pen_paths);
    assert_eq!(app.ui.learn_progress.finished, ["pen-paths"]);
    assert!(app.ui.learn_progress.steps.is_empty(), "a finished tutorial keeps no marks of its own");
    assert_eq!(check_boxes(&mut app, &ctx, pen_paths), [(false, true); 3], "Finish marks every step");
    let before = app.ui.learn_progress.clone();
    click(&mut app, &ctx, &pen_step(2), pen_paths);
    let error = app.run("learn.markStep", json!({"tutorial": "pen-paths", "step": 2, "complete": false})).unwrap_err();
    assert_eq!(error, "`pen-paths` is finished (see learn.resetProgress)");
    assert_eq!(app.ui.learn_progress, before);
}

/// Finishing tutorials fills only their own skill's ring and count, once each however often they
/// are finished; the skill's tutorial rows show which are finished; `learn.list` answers the same.
#[test]
fn finishing_tutorials_fills_their_skill_s_ring_and_count() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    for id in ["pen-paths", "smooth-curves"] {
        app.run("learn.openSample", json!({"tutorial": id})).unwrap();
        for _ in 0..2 {
            app.run("learn.finish", json!({"tutorial": id})).unwrap();
        }
    }
    // Every named node as (name, description): a skill row's count is in its description.
    let values = |app: &mut VectorcraftApp, view: View| {
        app.ui.learn = view;
        let nodes = frame(app, &ctx, vec![], show);
        nodes.iter().filter_map(|n| Some((n.label()?.to_string(), n.description().map(str::to_string)))).collect::<Vec<_>>()
    };
    let skills = View { tab: Tab::Skills, skill: None, tutorial: None };
    let rows = values(&mut app, skills.clone());
    for skill in catalog::SKILLS {
        let count = if skill.id == "draw" { "2/3".to_string() } else { format!("0/{}", skill.tutorials.len()) };
        assert!(
            rows.iter().any(|(name, description)| name == skill.title && description.as_deref().is_some_and(|d| d.contains(&count))),
            "{} {count} in {rows:?}",
            skill.id
        );
    }
    let list = app.run("learn.list", json!({})).unwrap();
    let draw = &list["skills"][1];
    assert_eq!((draw["done"].clone(), draw["total"].clone()), (json!(2), json!(3)));
    assert_eq!(draw["tutorials"][1]["finished"], json!(true));
    assert_eq!(draw["tutorials"][1]["completedSteps"], json!([0, 1, 2]));
    assert_eq!(list["skills"][2]["done"], json!(0), "other skills stay at 0");

    let rows = values(&mut app, View { tab: Tab::Skills, skill: Some("draw"), tutorial: None });
    let named = |name: &str| rows.iter().any(|(label, _)| label == name);
    assert!(named("Draw paths with the Pen, Finished"), "{rows:?}");
    assert!(named("Draw smooth curves, Finished"), "{rows:?}");
    assert!(named("Sketch with the Pencil") && !named("Sketch with the Pencil, Finished"), "{rows:?}");

    app.run("learn.openSample", json!({"tutorial": "pencil-sketch"})).unwrap();
    app.run("learn.finish", json!({"tutorial": "pencil-sketch"})).unwrap();
    let rows = values(&mut app, skills);
    assert!(
        rows.iter().any(|(name, description)| name == "Draw and build" && description.as_deref().is_some_and(|d| d.contains("3/3"))),
        "every tutorial finished: {rows:?}"
    );
}

/// `learn.resetProgress` and Reset progress clear every tutorial finished and every step marked;
/// documents, opened samples and the Learn view stay. Reset progress shows only when there is
/// progress.
#[test]
fn reset_progress_clears_only_the_progress() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    let skills = View { tab: Tab::Skills, skill: None, tutorial: None };
    app.ui.learn = skills.clone();
    assert!(!painted_text(&mut app, show).contains("Reset progress"));
    app.run("learn.openSample", json!({"tutorial": "pen-paths"})).unwrap();
    app.run("learn.finish", json!({"tutorial": "pen-paths"})).unwrap();
    app.run("learn.openSample", json!({"tutorial": "gradient"})).unwrap();
    app.run("learn.markStep", json!({"tutorial": "gradient", "step": 1})).unwrap();
    let view = app.ui.learn.clone();
    let docs = app.session.documents().len();
    let reply = app.run("learn.resetProgress", json!({})).unwrap();
    assert!(app.ui.learn_progress.is_empty());
    assert_eq!(reply, app.run("learn.list", json!({})).unwrap());
    assert_eq!(reply["skills"][1]["done"], json!(0));
    assert_eq!((app.ui.learn.clone(), app.session.documents().len()), (view, docs));
    assert_eq!(app.ui.learn_practice.opened, ["pen-paths", "gradient"], "opened samples stay open for practice");

    app.run("learn.finish", json!({"tutorial": "gradient"})).unwrap();
    app.ui.learn = skills.clone();
    assert!(painted_text(&mut app, show).contains("Reset progress"));
    click(&mut app, &ctx, "Reset progress", show);
    assert!(app.ui.learn_progress.is_empty(), "{}", app.ui.status);
    assert_eq!(app.ui.learn, skills);
    assert!(!painted_text(&mut app, show).contains("Reset progress"));
}
