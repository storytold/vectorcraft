use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;

include!("../../../../../ui-egui/src/tests/support/panels/properties/quick_actions/tests.rs");

/// The More Quick Actions menu leaves out Delete All Slices even when the document contains a slice.
#[test]
fn the_more_menu_leaves_out_commands_that_act_on_the_document() {
    let mut app = new_app();
    let (back, front) = front_rect(&mut app);
    let made = app.run("object.slice.make", json!({})).unwrap();
    assert_eq!(made["ids"], json!([front]));
    app.run("select.set", json!({"ids": [back]})).unwrap();
    let delete_all = "object.slice.deleteAll";
    assert!(crate::menus::enabled(&app, delete_all));

    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    assert!(!more.iter().any(|m| m["command"] == delete_all), "{more:?}");
    assert!(more.iter().any(|m| m["command"] == SEND_TO_BACK), "{more:?}");
}

/// More Quick Actions lists Edit Pattern only when the selected rectangle uses a pattern.
#[test]
fn edit_pattern_needs_a_pattern_in_the_selection() {
    let mut app = new_app();
    let (plain, patterned) = front_rect(&mut app);
    app.run("object.pattern.make", json!({"ids": [plain], "name": "Checks", "edit": false})).unwrap();
    app.run("paint.setFill", json!({"ids": [patterned], "swatch": "Checks"})).unwrap();
    let edit = "object.pattern.edit";
    let lists_edit = |app: &mut VectorcraftApp| app.run(LIST, json!({})).unwrap()["more"].as_array().unwrap().iter().any(|m| m["command"] == edit);
    assert!(lists_edit(&mut app));
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    assert!(!lists_edit(&mut app));
}

/// The More Quick Actions menu offers Smart Punctuation while the selection holds type.
#[test]
fn smart_punctuation_is_listed_for_selected_type() {
    let mut app = new_app();
    let rectangle = rect(&mut app, 20.0);
    let text = app.run("text.create", json!({"x": 50, "y": 200, "text": "Wait..."})).unwrap()["id"].clone();
    let lists_smart_punctuation = |app: &mut VectorcraftApp| {
        let listed = app.run(LIST, json!({})).unwrap();
        listed["more"].as_array().unwrap().iter().any(|m| m["command"] == "type.smartPunctuation")
    };
    app.run("select.set", json!({"ids": [text]})).unwrap();
    assert!(lists_smart_punctuation(&mut app));
    app.run("select.set", json!({"ids": [rectangle]})).unwrap();
    assert!(!lists_smart_punctuation(&mut app));
}

/// The More Quick Actions menu offers Bold, Italic and Other… (Size) for selected type, though with no type selected
/// they set new type.
#[test]
fn bold_italic_and_other_size_are_listed_for_selected_type() {
    let mut app = new_app();
    app.run("text.create", json!({"x": 50, "y": 200, "text": "Type"})).unwrap();
    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    for id in ["type.bold", "type.italic", "type.highlightFontSize"] {
        assert!(more.iter().any(|m| m["command"] == id), "{id}");
    }
}

/// Reset with Warp takes the place of Make with Warp in More Quick Actions for a selected envelope.
#[test]
fn the_more_menu_offers_reset_for_a_selected_envelope() {
    let mut app = new_app();
    front_rect(&mut app);
    app.session.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 20})).unwrap();
    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    assert!(more.iter().any(|m| m["command"] == "object.envelope.resetWithWarp"), "{more:?}");
    assert!(!more.iter().any(|m| m["command"] == "object.envelope.makeWithWarp"), "{more:?}");
}

/// Saved Quick Actions read leniently: an unknown kind, a list that is not one, commands that are not text, repeated
/// commands and the rest of the preferences. A list with no command that reads is left out, and an empty one is kept.
#[test]
fn saved_quick_actions_read_what_they_can() {
    let saved = json!({"quick_actions": {
        "path": ["object.lock", 7, "object.lock", "", SEND_TO_BACK],
        "group": "object.group",
        "shape": ["object.lock"],
        "type": [7, null, ""],
        "blend": [],
    },"recent_fonts": ["Inter"]});
    let read = crate::state::UiState::read_preferences(&serde_json::to_vec(&saved).unwrap()).expect("the preferences read").ui;
    assert_eq!(read.recent_fonts, vec!["Inter".to_string()], "the rest still reads");
    let expected: BTreeMap<String, Vec<String>> =
        [("blend".to_string(), vec![]), ("path".to_string(), vec!["object.lock".to_string(), SEND_TO_BACK.to_string()])].into();
    assert_eq!(read.quick_actions, expected);
}

/// A saved list of 65 distinct commands keeps its first 64 in order.
#[test]
fn saved_quick_actions_keep_the_first_64_commands() {
    let ids: Vec<_> = (0..65).map(|i| format!("command.{i}")).collect();
    let saved = json!({"quick_actions": {"path": ids}});
    let read = crate::state::UiState::read_preferences(&serde_json::to_vec(&saved).unwrap()).expect("the preferences read").ui;
    assert_eq!(read.quick_actions["path"].as_slice(), &ids[..64]);
}

/// The More Quick Actions menu leaves out a command the app runs itself that does not act on the selection: Type ›
/// Show Hidden Characters, a view setting, for selected type, while it lists the Type menu's commands that do.
#[test]
fn the_more_menu_leaves_out_view_settings() {
    let mut app = new_app();
    let text = app.run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    assert!(more.iter().any(|m| m["command"] == "type.createOutlines"), "{more:?}");
    assert!(!more.iter().any(|m| m["command"] == "type.hiddenCharacters"), "{more:?}");
}

/// Edit Points Only is listed for a group whose only path is a guide, while guides are unlocked, and not for type.
#[test]
fn edit_points_only_takes_an_unlocked_guide_path_in_a_group() {
    let edit_points = ["addon.select.editPointsOnly"];
    let mut app = new_app();
    app.run("view.guides.lock", json!({"locked": false})).unwrap();
    let guide = rect(&mut app, 20.0);
    app.run("select.set", json!({"ids": [guide]})).unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    let text = app.run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    assert!(listed_of(&mut app, edit_points).is_empty());
    app.run("select.set", json!({"ids": [guide, text]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    assert_eq!(listed_of(&mut app, edit_points), edit_points);
    app.run("view.guides.lock", json!({"locked": true})).unwrap();
    assert!(listed_of(&mut app, edit_points).is_empty());
}

/// Release All Containers is listed for a plain group on an unlocked artboard and leaves out a Live Paint group selected alone.
#[test]
fn release_all_needs_a_releasable_container() {
    let mut app = new_app();
    let (back, front) = front_rect(&mut app);
    app.run("select.set", json!({"ids": [back, front]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    let release = ["addon.cleanup.releaseAll"];
    assert_eq!(listed_of(&mut app, release), release);

    // Set the artboard lock directly so the overlapping group stays selected.
    let set_lock = |app: &mut VectorcraftApp, locked| {
        let st = app.session.active_mut().unwrap();
        std::sync::Arc::make_mut(&mut st.doc).artboards[0].locked = locked;
        st.revision = st.revision.wrapping_add(1);
    };
    set_lock(&mut app, true);
    assert!(listed_of(&mut app, release).is_empty());
    set_lock(&mut app, false);
    assert_eq!(listed_of(&mut app, release), release);

    let plain = rect(&mut app, 120.0);
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    app.run("livePaint.make", json!({})).unwrap();
    assert!(listed_of(&mut app, release).is_empty());
}

/// More Quick Actions lists Live Paint › Make for a path, Release and Expand for the Live Paint group it makes, and none
/// of them for type, which Live Paint does not take.
#[test]
fn live_paint_rows_follow_the_selection() {
    let live_paint = ["livePaint.make", "livePaint.release", "livePaint.expand"];
    let mut app = new_app();
    front_rect(&mut app);
    assert_eq!(listed_of(&mut app, live_paint), ["livePaint.make"]);
    app.run("livePaint.make", json!({})).unwrap();
    assert_eq!(listed_of(&mut app, live_paint), ["livePaint.release", "livePaint.expand"]);
    let text = app.run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    assert_eq!(listed_of(&mut app, live_paint), [""; 0]);
}

/// Live Paint › Make is listed for a path with segments and omitted for a guide or stray point selected alone.
#[test]
fn live_paint_make_needs_an_outline() {
    let make = ["livePaint.make"];
    let mut app = new_app();
    app.run("view.guides.lock", json!({"locked": false})).unwrap();
    let guide = rect(&mut app, 20.0);
    app.run("select.set", json!({"ids": [guide]})).unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [guide]})).unwrap();
    assert!(listed_of(&mut app, make).is_empty());

    let stray = app.run("path.create", json!({"anchors": [{"x": 80, "y": 20}]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [stray]})).unwrap();
    assert!(listed_of(&mut app, make).is_empty());

    let plain = rect(&mut app, 120.0);
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    assert_eq!(listed_of(&mut app, make), make);
}

/// Match Object and Edit Text are listed while the first selected object is type in perspective, as the commands take it.
#[test]
fn perspective_match_plane_and_edit_text_use_the_first_selected_object() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    let plain = rect(&mut app, 20.0);
    let text = app.run("text.create", json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap()["id"].clone();
    app.run("perspective.attach", json!({"ids": [text], "plane": "right"})).unwrap();

    let commands = ["perspective.plane.matchObject", "perspective.editText"];
    app.run("select.set", json!({"ids": [plain, text]})).unwrap();
    assert!(listed_of(&mut app, commands).is_empty());
    app.run("select.set", json!({"ids": [text, plain]})).unwrap();
    assert_eq!(listed_of(&mut app, commands), commands);
}
