use super::*;
use crate::i18n::LangExt as _;
use crate::tests::panel_harness::Panel;
use craft::keymap::CommandRef;

include!("../../tests/support/panels/align/tests.rs");

#[test]
fn optical_center_menu_toggles_the_general_preference() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let command = "ui.align.opticalCenters";
    let checked = |app: &VectorcraftApp| {
        let mut states = CommandStates::new();
        menu_states(app, &mut states);
        states.get(&CommandRef::new(command)).and_then(|state| state.is_checked())
    };
    assert_eq!(checked(&app), Some(false));
    app.run(command, json!({})).unwrap();
    assert!(app.session.prefs.align_optical_centers);
    assert_eq!(checked(&app), Some(true));
    app.run("prefs.set", json!({"key": "alignOpticalCenters", "value": false})).unwrap();
    assert_eq!(checked(&app), Some(false));
}

/// #2143: with one object and a guide selected, Align to Key Object is on and makes the guide
/// the key; Align then lines the object up on it rather than on the artboard.
#[test]
fn align_to_key_object_makes_a_selected_guide_the_key() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("Align to Key Object");
    {
        let app = panel.app();
        let st = app.session.active().unwrap();
        let key = st.selection.key_guide.map(|k| vectorcraft_engine::cmd::guide_indexes(&st.doc, &[k]));
        assert_eq!(key, Some(vec![0]), "{}", app.ui.status);
        assert_eq!(align_to(&app), AlignTo::Key);
    }
    panel.click("Horizontal Align Left");
    let app = panel.app();
    assert_eq!(left_edge(&app, &a), 120.0, "on the guide, not the artboard: {}", app.ui.status);
    assert_eq!(app.session.active().unwrap().doc.ruler_guides()[0].pos, 120.0);
}

/// A Shift-click that leaves the key object selected on its own lets the key go, and the align
/// buttons of the Control bar and the Properties panel, and then the Align panel's, align that
/// object to the artboard.
#[test]
fn a_lone_object_aligns_to_the_artboard() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 80, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("select.key", json!({"id": b})).unwrap();
    app.run("select.toggle", json!({"id": a})).unwrap();
    let id = vectorcraft_doc::NodeId(b.as_u64().unwrap());
    let bounds = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    // `align_buttons` (the Control bar and the Properties panel).
    let mut buttons = Panel::new(app, align_buttons);
    buttons.click("Horizontal Align Right");
    assert_eq!(bounds(&buttons.app()).x1, 200.0, "the artboard's right edge");
    // The Align panel's Horizontal Align Left.
    let p = with_align_to(&buttons.app(), json!({"horizontal": "left", "bounds": "geometric"}));
    buttons.app().run("object.align", p).unwrap();
    assert_eq!(bounds(&buttons.app()).x0, 0.0, "the artboard's left edge");
}

/// #541: while the selection has a key object Align aligns to it, whatever Align To says;
/// choosing Align to Selection lets the key go.
#[test]
fn a_key_object_makes_align_align_to_it() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 80, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    assert_eq!(align_to(&app), AlignTo::Selection);
    app.run("select.key", json!({"id": b})).unwrap();
    assert_eq!(align_to(&app), AlignTo::Key);
    app.run("select.key", json!({})).unwrap();
    assert_eq!(align_to(&app), AlignTo::Selection, "no key: the choice again");
}

/// With two objects selected and no key object, Align to Key Object makes the topmost one the
/// key, whatever order they were selected in, and Align then aligns to it. A key already set
/// stays the key.
#[test]
fn align_to_key_object_makes_the_topmost_object_the_key() {
    let (app, back, front) = back_and_front();
    let mut panel = Panel::new(app, show);
    panel.click("Align to Key Object");
    let key_object = |panel: &Panel| panel.app().session.active().unwrap().selection.key.map(|k| k.0);
    assert_eq!(key_object(&panel), front.as_u64(), "the front rectangle, selected first");
    panel.app().run("select.set", json!({"ids": [back, front]})).unwrap();
    panel.click("Align to Key Object");
    assert_eq!(key_object(&panel), front.as_u64(), "the front rectangle, selected last");
    assert_eq!(align_to(&panel.app()), AlignTo::Key);
    panel.click("Horizontal Align Left");
    let app = panel.app();
    assert_eq!((left_edge(&app, &back), left_edge(&app, &front)), (80.0, 80.0), "to the key's left edge: {}", app.ui.status);
    drop(app);
    panel.app().run("select.key", json!({"id": back})).unwrap();
    panel.click("Align to Key Object");
    assert_eq!(key_object(&panel), back.as_u64(), "a key already set");
}

/// Align to Key Object stores no Align To choice: once the key object is cleared, by Cancel
/// Key Object, by a click on the key or by another selection, Align To shows the stored
/// choice again.
#[test]
fn align_to_shows_its_choice_again_once_the_key_is_cleared() {
    let (app, back, front) = back_and_front();
    let mut panel = Panel::new(app, show);
    panel.click("Align to Artboard");
    panel.click("Align to Key Object");
    assert_eq!(align_to(&panel.app()), AlignTo::Key);
    panel.app().run("ui.align.cancelKeyObject", json!({})).unwrap();
    assert!(!has_key(&panel.app()));
    assert_eq!(align_to(&panel.app()), AlignTo::Artboard, "Cancel Key Object");
    // The Selection tool's click on the key object runs `select.key {}`.
    panel.click("Align to Key Object");
    assert!(has_key(&panel.app()));
    panel.app().run("select.key", json!({})).unwrap();
    assert_eq!(align_to(&panel.app()), AlignTo::Artboard, "a click on the key");
    panel.click("Align to Key Object");
    assert!(has_key(&panel.app()));
    panel.app().run("select.set", json!({"ids": [back, front]})).unwrap();
    assert_eq!(align_to(&panel.app()), AlignTo::Artboard, "another selection");
}

/// With one object selected, Align to Key Object is disabled: a click sets no key and keeps the
/// Align To choice, and Horizontal Align Left moves the object to the artboard's left edge.
#[test]
fn align_to_key_object_needs_two_selected_objects() {
    let (mut app, _, front) = back_and_front();
    app.run("select.set", json!({"ids": [front]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.enabled("Align to Key Object"), "disabled");
    panel.click("Align to Key Object");
    assert_eq!(panel.app().session.active().unwrap().selection.key, None);
    assert_eq!(align_to(&panel.app()), AlignTo::Selection);
    panel.click("Horizontal Align Left");
    assert_eq!(left_edge(&panel.app(), &front), 0.0, "the artboard's left edge");
}

/// With one object selected the align buttons align it to the artboard, and Align To shows
/// Artboard; with two, it shows the stored choice.
#[test]
fn align_to_shows_artboard_while_one_object_is_selected() {
    let (mut app, _, front) = back_and_front();
    assert_eq!(align_to_checks(&app), [Some(true), Some(false), Some(false)], "two objects");
    app.run("select.set", json!({"ids": [front]})).unwrap();
    assert_eq!(align_to_checks(&app), [Some(false), Some(false), Some(true)], "one object");
    assert_eq!(align_to(&app), AlignTo::Selection, "the stored choice");
}

/// #789: the Control bar's and the Properties panel's align buttons follow Align To too.
#[test]
fn the_other_align_buttons_align_to_the_align_to_choice() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 80, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.ui.align_to = AlignTo::Artboard;
    let mut panel = Panel::new(app, align_buttons);
    panel.click("Horizontal Align Right");
    let app = panel.app();
    let st = app.session.active().unwrap();
    let x1 = |id: &serde_json::Value| st.doc.bounds_of(&[vectorcraft_doc::NodeId(id.as_u64().unwrap())], false).unwrap().x1;
    assert_eq!((x1(&a), x1(&b)), (200.0, 200.0), "both to the artboard's right edge");
}

/// Object → Align lists the Align To choices after its align items, the one the Align panel shows
/// checked, and a click on one chooses it as the panel's button does; its command chooses it too.
#[test]
fn object_align_lists_the_align_to_choices() {
    let (mut app, back, front) = back_and_front();
    let items: Vec<(String, Option<String>)> =
        crate::menus::menu_entries(&app).into_iter().filter(|e| e.path == ["Object", "Align"]).map(|e| (e.label, e.command)).skip(7).collect();
    let expected: Vec<(String, Option<String>)> = ALIGN_TO_ENTRIES.iter().map(|(id, l)| (l.to_string(), Some(id.to_string()))).collect();
    assert_eq!(items, expected, "after the seven align items");
    assert_eq!(align_to_checks(&app), [Some(true), Some(false), Some(false)]);
    object_align(&mut app, "Align to Artboard");
    assert_eq!(app.ui.align_to, AlignTo::Artboard);
    assert_eq!(align_to_checks(&app), [Some(false), Some(false), Some(true)]);
    // Align to Key Object by its command: the topmost selected object becomes the key, and the
    // stored choice stays.
    app.run("align.toKeyObject", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.key.map(|k| k.0), front.as_u64(), "{}", app.ui.status);
    assert_eq!(align_to_checks(&app), [Some(false), Some(true), Some(false)]);
    assert_eq!(app.ui.align_to, AlignTo::Artboard);
    // Align to Selection lets the key go and stores Selection.
    assert_eq!(app.run("align.toSelection", json!({})).unwrap(), json!({"alignTo": "selection"}));
    assert!(!has_key(&app));
    assert_eq!(app.ui.align_to, AlignTo::Selection);
    // One object: Align to Key Object is off and fails, and Align To shows Artboard checked.
    app.run("select.set", json!({"ids": [back]})).unwrap();
    let key_item = crate::menus::menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some("align.toKeyObject")).unwrap();
    assert!(!key_item.enabled, "one object");
    assert_eq!(app.run("align.toKeyObject", json!({})).unwrap_err(), "no key object");
    assert!(!has_key(&app));
    assert_eq!(align_to_checks(&app), [Some(false), Some(false), Some(true)]);
    // Align to Selection with one object stores Selection and returns what the panel shows.
    assert_eq!(app.run("align.toSelection", json!({})).unwrap(), json!({"alignTo": "artboard"}));
    assert_eq!(app.ui.align_to, AlignTo::Selection);
}

/// With the Artboard tool chosen, Align to Key Object is off and fails, and Align to Artboard and
/// Align to Selection store the choice while the selected objects keep their key.
#[test]
fn align_to_commands_with_the_artboard_tool() {
    let (mut app, _, front) = back_and_front();
    app.run("align.toKeyObject", json!({})).unwrap();
    app.select_tool("artboard");
    assert!(has_key(&app), "choosing the Artboard tool keeps the key");
    let key_item = crate::menus::menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some("align.toKeyObject")).unwrap();
    assert!(!key_item.enabled, "the Artboard tool");
    assert_eq!(app.run("align.toKeyObject", json!({})).unwrap_err(), "Align to Key Object isn't available with the Artboard tool");
    assert_eq!(app.run("align.toArtboard", json!({})).unwrap(), json!({"alignTo": "artboard"}));
    assert_eq!(app.ui.align_to, AlignTo::Artboard);
    assert_eq!(align_to_checks(&app), [Some(false), Some(false), Some(true)]);
    assert_eq!(app.run("align.toSelection", json!({})).unwrap(), json!({"alignTo": "selection"}));
    assert_eq!(app.ui.align_to, AlignTo::Selection);
    assert_eq!(align_to_checks(&app), [Some(true), Some(false), Some(false)]);
    assert_eq!(app.session.active().unwrap().selection.key.map(|k| k.0), front.as_u64(), "the key stays");
}

/// Align to Key Object is off and fails when the topmost selected object can't be the key: a group
/// selected with an object inside it.
#[test]
fn align_to_key_object_fails_when_the_topmost_object_cannot_be_the_key() {
    let (mut app, _, front) = back_and_front();
    let group = app.run("object.group", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [group, front]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 2, "the group and its member");
    let key_item = crate::menus::menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some("align.toKeyObject")).unwrap();
    assert!(!key_item.enabled, "the topmost object is inside the group");
    assert!(!can_choose(&app, AlignTo::Key), "the panel's button is off too");
    assert_eq!(app.run("align.toKeyObject", json!({})).unwrap_err(), "no key object");
    assert!(!has_key(&app));
}

/// #1636: with a key anchor, the Align panel shows the key choice chosen and named Align to Key
/// Anchor, its align button moves the other points to the key anchor, which stays, and Align to
/// Selection lets go of it.
#[test]
fn a_key_anchor_is_chosen_named_and_aligned_to() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"d": "M100 40 L200 60 L150 160 Z"})).unwrap()["id"].as_u64().unwrap();
    let xs = |panel: &Panel| -> Vec<f64> {
        let app = panel.app();
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        node.path_data().unwrap().anchors().map(|(_, _, a)| a.p.x).collect()
    };
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    app.run("select.key", json!({"id": id, "anchor": [0, 2]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert_eq!(
        {
            let app = panel.app();
            (align_to(&app), align_to_checks(&app))
        },
        (AlignTo::Key, vec![Some(false), Some(true), Some(false)]),
        "chosen automatically"
    );
    assert!(panel.shows("Align to Key Anchor"));
    panel.click("Horizontal Align Left");
    assert_eq!(xs(&panel), [150.0, 200.0, 150.0], "to the key anchor's x: {}", panel.app().ui.status);
    panel.click("Align to Selection");
    assert!(!has_key(&panel.app()), "Align to Selection lets go of the key anchor");
    assert_eq!(panel.app().ui.align_to, AlignTo::Selection);
}

/// With the Artboard tool chosen, the Align Objects buttons align the selected artboards: to
/// their bounds with Align to Selection, and to the active artboard, which stays in place, with
/// Align to Artboard. Align to Key Object cannot be chosen.
#[test]
fn the_align_buttons_align_the_selected_artboards() {
    let app = selected_artboards();
    let steps = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Align Left");
    assert_eq!(panel_corners(&panel), [(0.0, 0.0), (0.0, 40.0), (0.0, 10.0)], "{}", panel.app().ui.status);
    assert_eq!(last_sent(&panel.app()), ("artboard.align".to_string(), json!("selection"), None));
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1, "one undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.click("Align to Key Object");
    assert!(
        {
            let app = panel.app();
            app.ui.align_to == AlignTo::Selection && !has_key(&app)
        },
        "Align to Key Object is off"
    );
    panel.click("Align to Artboard");
    assert_eq!(panel.app().ui.align_to, AlignTo::Artboard);
    panel.click("Horizontal Align Left");
    assert_eq!(panel_corners(&panel), [(150.0, 0.0), (150.0, 40.0), (150.0, 10.0)], "artboard 1 stays: {}", panel.app().ui.status);
    assert_eq!(last_sent(&panel.app()), ("artboard.align".to_string(), json!("artboard"), None));
}

/// With Align to Selection chosen, two selected artboards are the ends of the distribution
/// already, so the Distribute buttons are off; with Align to Artboard and the active artboard
/// selected, the spacing places the second from it, and they are on.
#[test]
fn the_distribute_buttons_need_three_artboards_without_a_spacing() {
    let mut app = selected_artboards();
    // Making an artboard active selects it alone, so the selection is set after.
    crate::panels::artboards::select(&mut app, 1);
    app.session.set_tool_option("selected", &json!([1, 2]));
    let mut panel = Panel::new(app, show);
    panel.frame();
    let on = |panel: &Panel| ["Horizontal Distribute Left", "Horizontal Distribute Space"].map(|name| panel.enabled(name));
    assert_eq!(on(&panel), [false, false], "Align to Selection: off for two artboards");
    panel.app().ui.align_to = AlignTo::Artboard;
    panel.frame();
    assert_eq!(on(&panel), [true, true], "Align to Artboard: on for two artboards");
    panel.app().ui.align_spacing = 20.0;
    panel.click("Horizontal Distribute Space");
    assert_eq!(panel_corners(&panel), [(0.0, 0.0), (150.0, 40.0), (230.0, 10.0)], "a gap of 20: {}", panel.app().ui.status);
}

/// With Align to Artboard chosen, the spacing is measured from the active artboard, which is
/// always one of the selected ones: selecting artboards 0 and 2 makes artboard 0 active, and
/// Horizontal Distribute Space with 20 keeps it in place.
#[test]
fn the_artboard_spacing_is_measured_from_a_selected_artboard() {
    let mut app = selected_artboards();
    app.session.set_tool_option("selected", &json!([0, 2]));
    assert_eq!((app.session.tool_options()["active"].clone(), artboards_selected(&app)), (json!(0), 2));
    app.ui.align_to = AlignTo::Artboard;
    app.ui.align_spacing = 20.0;
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Distribute Space");
    assert_eq!(last_sent(&panel.app()), ("artboard.distributeSpacing".to_string(), json!("artboard"), Some(json!(20.0))));
    assert_eq!(panel_corners(&panel), [(0.0, 0.0), (150.0, 40.0), (120.0, 10.0)], "a gap of 20 after artboard 0: {}", panel.app().ui.status);
}

/// With the Artboard tool chosen, the Distribute Spacing value can be negative, as
/// `artboard.distributeSpacing` takes it: the artboards then overlap. With another tool its
/// lowest value is 0.
#[test]
fn the_artboard_spacing_can_be_negative() {
    let mut app = selected_artboards();
    assert_eq!(spacing_min(&app), f64::NEG_INFINITY);
    app.ui.align_to = AlignTo::Artboard;
    app.ui.align_spacing = -10.0;
    run_button(&mut app, Button::Spacing("horizontal")).unwrap();
    assert_eq!(artboard_corners(&app), [(60.0, 0.0), (150.0, 40.0), (200.0, 10.0)], "10 pt overlaps: {}", app.ui.status);
    app.select_tool("selection");
    assert_eq!(spacing_min(&app), 0.0);
}

/// A button's shortcut entry is enabled by, and runs, the artboard command with the Artboard tool
/// chosen and the object command with another tool.
#[test]
fn a_button_runs_the_artboard_command_only_with_the_artboard_tool() {
    let mut app = selected_artboards();
    let b = Button::Spacing("horizontal");
    assert_eq!(b.command_now(&app), "artboard.distributeSpacing");
    assert_eq!(artboards_selected(&app), 3);
    app.select_tool("selection");
    assert_eq!(b.command_now(&app), "object.distributeSpacing");
    let before = artboard_corners(&app);
    run_button(&mut app, Button::Align("horizontal", "left")).ok();
    assert_eq!(artboard_corners(&app), before, "with the Selection tool the buttons leave the artboards alone");
}

/// The description of the dimmed command of each button in [`COMMANDS`], which its tooltip and its
/// menu item show.
fn off_reasons(app: &VectorcraftApp, distribute: bool) -> Vec<(&'static str, Option<String>)> {
    COMMANDS
        .iter()
        .filter(|(_, b)| !matches!(b, Button::Push(_)) && matches!(b, Button::Distribute(..) | Button::Spacing(_)) == distribute)
        .map(|(id, _)| {
            let command = CommandRef::new(*id);
            (*id, (!crate::menus::enabled(app, id)).then(|| crate::menus::model::off_reason(app, &command, "Label")))
        })
        .collect()
}

/// Every reason in `reasons` is `why`.
fn all_say(reasons: &[(&'static str, Option<String>)], why: &str) {
    for (id, reason) in reasons {
        assert_eq!(reason.as_deref(), Some(why), "{id}");
    }
}

/// A dimmed Align or Distribute button says why it can't run, as an engine command's menu item
/// does, in the interface language: with no document, that none is open; with nothing selected,
/// that Align needs a selection; with fewer than two objects, that Distribute needs two or more;
/// with the Artboard tool chosen and too few artboards selected, how many it needs.
#[test]
fn a_dimmed_align_or_distribute_button_says_why() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    all_say(&off_reasons(&app, true), "no document open");
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    all_say(&off_reasons(&app, false), "nothing selected");
    all_say(&off_reasons(&app, true), "select at least two objects");
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!((off_reasons(&app, false).len(), off_reasons(&app, true).len()), (11, 8), "the Align buttons, then the Distribute ones");
    assert!(off_reasons(&app, false).iter().all(|(_, r)| r.is_none()), "one object aligns");
    all_say(&off_reasons(&app, true), "select at least two objects");
    // The reason is shown in the interface language.
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
    let german = crate::i18n::msg("select at least two objects");
    let reasons = off_reasons(&app, true);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_ne!(german, "select at least two objects");
    all_say(&reasons, &german);

    let mut app = selected_artboards();
    app.session.set_tool_option("selected", &json!([1, 0]));
    assert!(off_reasons(&app, false).iter().all(|(_, r)| r.is_none()), "two artboards align");
    all_say(&off_reasons(&app, true), "select at least three artboards");
    app.ui.align_to = AlignTo::Artboard;
    assert!(off_reasons(&app, true).iter().all(|(_, r)| r.is_none()), "two artboards distribute to the artboard");
    app.session.set_tool_option("selected", &json!([1]));
    all_say(&off_reasons(&app, true), "select at least two artboards");
}

const OUTSIDE: [&str; 4] =
    ["Horizontal Align Outside Left", "Horizontal Align Outside Right", "Vertical Align Outside Top", "Vertical Align Outside Bottom"];

/// The outside-edge buttons appear in the Align panel and in the align buttons of the Properties panel only while the
/// General preference is on, each pair around its axis's buttons.
#[test]
fn the_outside_edge_buttons_show_with_the_preference() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), align_buttons] {
        let (app, _, _) = back_and_front();
        let mut panel = Panel::new(app, draw);
        assert!(OUTSIDE.iter().all(|name| !panel.shows(name)), "off by default");
        panel.app().run("prefs.set", json!({"key": "alignOutsideEdges", "value": true})).unwrap();
        panel.frame();
        assert!(OUTSIDE.iter().all(|name| panel.shows(name) && panel.enabled(name)), "on with the preference");
        let x = |name: &str| panel.rect(name).center().x;
        assert!(x(OUTSIDE[0]) < x("Horizontal Align Left") && x("Horizontal Align Right") < x(OUTSIDE[1]));
        assert!(x(OUTSIDE[2]) < x("Vertical Align Top") && x("Vertical Align Bottom") < x(OUTSIDE[3]));
        panel.app().run("prefs.set", json!({"key": "alignOutsideEdges", "value": false})).unwrap();
        panel.frame();
        assert!(OUTSIDE.iter().all(|name| !panel.shows(name)), "off again");
    }
}

/// An outside-edge command takes the panel's icon in menus and bars, since the Control bar has no glyph of its own
/// for it.
#[test]
fn an_outside_edge_command_has_its_panel_icon() {
    let icon = crate::panels::command_icon("align.verticalOutsideTop", crate::icons::ToolIcons::Current);
    assert_eq!(icon, Some("dc-al-outside-top"));
}

/// A dimmed Push Together button says what it needs, and its command is an error with the Artboard tool chosen.
#[test]
fn a_dimmed_push_together_button_says_why() {
    let ids = ["align.pushTogetherVertical", "align.pushTogetherHorizontal"];
    let reasons = |app: &VectorcraftApp| ids.map(|id| (id, crate::menus::why_off(app, id).map(|why| why.unwrap_or_default())));
    let (mut app, back, front) = back_and_front();
    all_say_none(&reasons(&app));
    app.run("select.set", json!({"ids": [back]})).unwrap();
    all_say(&reasons(&app), "select at least two objects");
    app.run("select.set", json!({"ids": [back, front]})).unwrap();
    app.run("select.anchors", json!({"id": back, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    all_say(&reasons(&app), "select whole objects, not anchor points");

    let mut app = selected_artboards();
    all_say(&reasons(&app), PUSH_NEEDS_OBJECTS);
    let before = artboard_corners(&app);
    assert_eq!(run_button(&mut app, Button::Push("horizontal")), Err(PUSH_NEEDS_OBJECTS.to_string()));
    assert_eq!(artboard_corners(&app), before);
}

/// No button in `reasons` is dimmed.
fn all_say_none(reasons: &[(&'static str, Option<String>)]) {
    assert!(reasons.iter().all(|(_, why)| why.is_none()), "{reasons:?}");
}

#[test]
fn a_push_together_command_has_its_panel_icon() {
    let icon = |id| crate::panels::command_icon(id, crate::icons::ToolIcons::Current);
    assert_eq!([icon("align.pushTogetherHorizontal"), icon("align.pushTogetherVertical")], [Some("dc-push-h"), Some("dc-push-v")]);
}
