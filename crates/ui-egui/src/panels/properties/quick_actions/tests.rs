use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel;

/// Send to Back in the Object menu.
const SEND_TO_BACK: &str = "object.arrange.sendToBack";

/// An app with a blank document.
fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// Adds a rectangle at `x` and returns its id.
fn rect(app: &mut VectorcraftApp, x: f64) -> Value {
    app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40})).unwrap()["id"].clone()
}

/// Two rectangles, the one in front selected → (back, front).
fn front_rect(app: &mut VectorcraftApp) -> (Value, Value) {
    let back = rect(app, 20.0);
    let front = rect(app, 40.0);
    app.run("select.set", json!({"ids": [front]})).unwrap();
    (back, front)
}

#[test]
fn unchanged_quick_actions_share_the_list_until_art_changes() {
    let mut app = new_app();
    front_rect(&mut app);
    let first = super::super::shown_quick_actions(&mut app);
    let repeated = super::super::shown_quick_actions(&mut app);
    assert!(std::sync::Arc::ptr_eq(&first, &repeated));
    rect(&mut app, 100.0);
    let changed = super::super::shown_quick_actions(&mut app);
    assert!(!std::sync::Arc::ptr_eq(&first, &changed));
}

/// Fonts loaded or scanned while the selection stays keep the list for a path and for type, and listing it again
/// gives the same actions. A composite font lent to this thread changes the layout inputs here and on no other thread.
#[test]
fn a_font_change_keeps_the_quick_actions_list() {
    let mut app = new_app();
    let path = rect(&mut app, 20.0);
    let text = app.run("text.create", json!({"x": 50, "y": 200, "text": "Type"})).unwrap()["id"].clone();
    for (kind, id) in [("path", path), ("type", text)] {
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let first = super::super::shown_quick_actions(&mut app);
        assert!(!first.is_empty(), "{kind}: the selection offers Quick Actions");
        let font = vectorcraft_doc::CompositeFont::new("Quick Actions Composite", "Source Sans 3", "Regular");
        let inputs = vectorcraft_text::layout_inputs();
        let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(std::slice::from_ref(&font));
        assert_ne!(vectorcraft_text::layout_inputs(), inputs, "{kind}: the lent font changes the layout inputs");
        let kept = super::super::shown_quick_actions(&mut app);
        assert!(std::sync::Arc::ptr_eq(&first, &kept), "{kind}: the list is kept when the fonts change");
        assert_eq!(shown(&mut app), kept.to_vec(), "{kind}: listing again gives the same actions");
    }
}

/// Places a PDF of two rectangles and returns the folder that keeps the link available.
fn place_pdf(app: &mut VectorcraftApp) -> crate::tests_folder::Folder {
    let mut source = new_app();
    front_rect(&mut source);
    let pdf = source.run("document.serialize", json!({"format": "pdf", "preserveEditing": false})).unwrap();
    let dir = crate::tests_folder::Folder::new("quick-action-pdf");
    let path = dir.file("placed.pdf", &vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap());
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.run("file.place", json!({"path": path, "link": true, "page": 1})).unwrap();
    assert!(matches!(&crate::panels::first_selected(app).unwrap().kind, NodeKind::PlacedDocument(_)));
    dir
}

/// The commands of the buttons the panel shows for the selection.
fn ids(app: &mut VectorcraftApp) -> Vec<String> {
    shown(app).into_iter().map(|s| s.id).collect()
}

/// The commands of the default Quick Actions the selection offers.
fn default_ids(app: &mut VectorcraftApp) -> Vec<String> {
    super::super::quick_actions(app).iter().map(|a| a.command.to_string()).collect()
}

/// The UI state after its preferences are saved and read again, as at the next start.
fn restarted(app: &VectorcraftApp) -> crate::state::UiState {
    let bytes = serde_json::to_vec(&app.ui).unwrap();
    crate::state::UiState::read_preferences(&bytes).expect("the preferences read").ui.sanitized()
}

/// The ids of the first layer's objects, back to front.
fn top_paint_order(app: &VectorcraftApp) -> Vec<u64> {
    let st = app.session.active().unwrap();
    st.doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect()
}

/// The More Quick Actions menu lists an Object menu command the selection can run, and a click on it runs it.
#[test]
fn the_more_menu_lists_the_selections_commands_and_runs_one() {
    let mut app = new_app();
    let (back, front) = front_rect(&mut app);
    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    assert!(more.iter().any(|m| m["command"] == SEND_TO_BACK && m["shown"] == false), "{more:?}");
    assert!(!more.iter().any(|m| m["command"] == "object.unlockAll"), "Unlock All does not act on the selection: {more:?}");
    assert!(more.iter().any(|m| m["command"] == "object.lock" && m["shown"] == true), "Lock is shown already: {more:?}");
    let (back_id, front_id) = (back.as_u64().unwrap(), front.as_u64().unwrap());
    assert_eq!(top_paint_order(&app), [back_id, front_id]);
    let mut panel = Panel::new(app, super::super::quick_action_buttons);
    panel.click("More Quick Actions");
    for row in ["Object", "Arrange", "Send to Back"] {
        panel.click_menu_item(row);
        panel.frame();
    }
    assert_eq!(top_paint_order(&panel.app()), [front_id, back_id]);
}

/// Make Clipping Mask is offered only when the front selected root can clip the artwork behind it.
#[test]
fn clipping_mask_quick_action_needs_a_valid_front_object() {
    let mask = "object.clippingMask.make";
    let mut app = new_app();
    let (back, front) = front_rect(&mut app);
    app.run("select.set", json!({"ids": [back, front]})).unwrap();
    app.run(REMOVE, json!({"command": mask})).unwrap();
    assert_eq!(listed_of(&mut app, [mask]), [mask]);

    app.run("select.set", json!({"ids": [front]})).unwrap();
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    let raster = crate::panels::first_selected(&app).unwrap().id.0;
    // Selection order does not determine which object is in front.
    app.run("select.set", json!({"ids": [raster, back]})).unwrap();
    assert!(listed_of(&mut app, [mask]).is_empty());
    let saved = app.ui.quick_actions.clone();
    assert!(app.run(ADD, json!({"command": mask})).is_err());
    assert_eq!(app.ui.quick_actions, saved);

    app.run(SEND_TO_BACK, json!({"ids": [raster]})).unwrap();
    app.run("select.set", json!({"ids": [raster, back]})).unwrap();
    assert_eq!(listed_of(&mut app, [mask]), [mask]);
    app.run(ADD, json!({"command": mask})).unwrap();
    assert!(ids(&mut app).iter().any(|id| id == mask));
    let clipped = app.run(mask, json!({})).unwrap();
    let st = app.session.active().unwrap();
    let group = st.doc.node(vectorcraft_doc::NodeId(clipped["id"].as_u64().unwrap())).unwrap();
    assert_eq!(group.children().unwrap()[0].id.0, back.as_u64().unwrap());
}

/// A front group can mask art only if it contains eligible art and another selected root is outside it.
#[test]
fn clipping_mask_quick_action_checks_group_members_and_selected_roots() {
    let mask = "object.clippingMask.make";
    let mut app = new_app();
    let art = rect(&mut app, 0.0);
    let a = rect(&mut app, 20.0);
    let b = rect(&mut app, 40.0);
    let group = app.run("object.group", json!({"ids": [a, b]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [group, b]})).unwrap();
    assert!(!crate::menus::enabled(&app, mask));
    assert!(!ids(&mut app).iter().any(|id| id == mask));
    app.run("select.set", json!({"ids": [art, group]})).unwrap();
    assert!(ids(&mut app).iter().any(|id| id == mask));
    let result = app.run(mask, json!({})).unwrap();
    let st = app.session.active().unwrap();
    let clip = st.doc.node(vectorcraft_doc::NodeId(result["id"].as_u64().unwrap())).unwrap();
    assert!(clip.children().unwrap()[0].extras().clip_intersect);

    let outside = rect(&mut app, 80.0);
    app.run(SEND_TO_BACK, json!({"ids": [outside]})).unwrap();
    app.run("select.set", json!({"ids": [outside, result["id"]]})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id == mask));
    let err = app.run(mask, json!({})).unwrap_err();
    assert!(err.contains("or plain group"), "{err}");

    let photo = rect(&mut app, 100.0);
    app.run("select.set", json!({"ids": [photo]})).unwrap();
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    let raster = crate::panels::first_selected(&app).unwrap().id.0;
    let path = rect(&mut app, 120.0);
    let mixed = app.run("object.group", json!({"ids": [raster, path]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [outside, mixed]})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id == mask));
    let err = app.run(mask, json!({})).unwrap_err();
    assert!(err.contains("may hold only paths, compound paths and text"), "{err}");
    let empty = app.run("object.newGroup", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [outside, empty]})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id == mask));
    let err = app.run(mask, json!({})).unwrap_err();
    assert!(err.contains("needs a visible path"), "{err}");
}

/// The clipping mask edit commands can find a containing clip group, while Release takes a selected clip group.
#[test]
fn clipping_mask_edit_and_release_actions_require_targets() {
    let release = "object.clippingMask.release";
    let edit = ["object.clippingMask.editContents", "object.clippingMask.editMask"];
    let commands = [release, edit[0], edit[1]];
    let mut app = new_app();
    let (art, mask) = front_rect(&mut app);
    app.run(ADD, json!({"command": release})).unwrap();
    let listed = listed_of(&mut app, commands);
    assert!(listed.is_empty(), "{listed:?}");
    assert!(shown(&mut app).iter().any(|action| action.id == release && !action.enabled));

    let clip = app.run("object.clippingMask.make", json!({"ids": [art, mask]})).unwrap()["id"].clone();
    assert_eq!(listed_of(&mut app, commands), commands);
    app.run(edit[0], json!({})).unwrap();
    assert_eq!(listed_of(&mut app, commands), edit);
    app.run(edit[1], json!({})).unwrap();

    app.run(release, json!({"ids": [clip]})).unwrap();
    assert!(listed_of(&mut app, commands).is_empty());
    let error = app.run(edit[0], json!({})).unwrap_err();
    assert!(error.contains("select a clip group"), "{error}");
}

#[test]
fn clipping_mask_edit_contents_skips_locked_guides() {
    let edit = "object.clippingMask.editContents";
    let edit_mask = "object.clippingMask.editMask";
    let mut app = new_app();
    let (guide, mask) = front_rect(&mut app);
    let clip = app.run("object.clippingMask.make", json!({"ids": [guide, mask]})).unwrap()["id"].clone();
    app.run(edit, json!({})).unwrap();
    app.run("view.guides.make", json!({})).unwrap();

    app.run("view.guides.lock", json!({"locked": false})).unwrap();
    app.run("select.set", json!({"ids": [clip]})).unwrap();
    assert_eq!(listed_of(&mut app, [edit, edit_mask]), [edit, edit_mask]);
    app.run(ADD, json!({"command": edit})).unwrap();
    assert_eq!(app.run(edit, json!({})).unwrap()["count"], 1);
    assert_eq!(crate::panels::first_selected(&app).unwrap().id.0, guide.as_u64().unwrap());

    app.run("view.guides.lock", json!({"locked": true})).unwrap();
    app.run("select.set", json!({"ids": [clip]})).unwrap();
    assert_eq!(listed_of(&mut app, [edit, edit_mask]), [edit_mask]);
    assert!(ids(&mut app).iter().any(|id| id == edit));
    assert!(!crate::menus::enabled(&app, edit));
    assert!(app.run(edit, json!({})).is_err());
    assert_eq!(crate::panels::first_selected(&app).unwrap().id.0, clip.as_u64().unwrap());

    let other = rect(&mut app, 100.0);
    let other_mask = rect(&mut app, 120.0);
    let other_clip = app.run("object.clippingMask.make", json!({"ids": [other, other_mask]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [clip, other_clip]})).unwrap();
    assert_eq!(listed_of(&mut app, [edit]), [edit]);
    assert_eq!(app.run(edit, json!({})).unwrap()["count"], 1);
    assert_eq!(crate::panels::first_selected(&app).unwrap().id.0, other.as_u64().unwrap());
}

#[test]
fn create_outlines_quick_action_requires_compatible_text() {
    let outlines = "type.createOutlines";
    let mut app = new_app();
    let frame = app.run("text.create", json!({"x": 30, "y": 100, "area": {"width": 120, "height": 40}, "text": "Frame"})).unwrap()["id"].clone();
    let frame_id = vectorcraft_doc::NodeId(frame.as_u64().unwrap());
    app.run("select.typePath", json!({"ids": [frame]})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("select.set", json!({"ids": [frame]})).unwrap();
    assert!(ids(&mut app).iter().any(|id| id == outlines));
    app.run(REMOVE, json!({"command": outlines})).unwrap();
    assert_eq!(listed_of(&mut app, [outlines]), [outlines]);
    app.run(ADD, json!({"command": outlines})).unwrap();
    app.run(REMOVE, json!({"command": outlines})).unwrap();

    app.session
        .edit("Attach painted frame", |doc, _| {
            doc.node_mut(frame_id).unwrap().extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
            Ok(())
        })
        .unwrap();
    let saved = app.ui.quick_actions.clone();
    assert!(listed_of(&mut app, [outlines]).is_empty());
    assert!(app.run(ADD, json!({"command": outlines})).is_err());
    assert_eq!(app.ui.quick_actions, saved);
    let plain = app.run("text.create", json!({"x": 40, "y": 180, "text": "Other"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [frame, plain]})).unwrap();
    assert!(listed_of(&mut app, [outlines]).is_empty(), "one incompatible frame blocks the whole selection");
    assert!(app.run(outlines, json!({})).unwrap_err().contains("stored frame paint"));
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    assert_eq!(listed_of(&mut app, [outlines]), [outlines]);
    app.run(ADD, json!({"command": outlines})).unwrap();
    app.run(outlines, json!({})).unwrap();
}

/// Path actions can be re-added for a group containing a path, but cannot be added for a raster image.
#[test]
fn path_quick_actions_need_a_path() {
    let commands = ["object.path.offsetPath", "object.path.simplify"];
    let mut app = new_app();
    let (_, path) = front_rect(&mut app);
    let group = app.run("object.group", json!({"ids": [path]})).unwrap()["id"].clone();
    for command in commands {
        app.run(REMOVE, json!({"command": command})).unwrap();
    }
    assert_eq!(listed_of(&mut app, commands), commands);

    let raster_source = rect(&mut app, 85.0);
    app.run("select.set", json!({"ids": [raster_source]})).unwrap();
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| commands.contains(&id.as_str())));
    assert!(listed_of(&mut app, commands).is_empty());
    let saved = app.ui.quick_actions.clone();
    for command in commands {
        assert!(app.run(ADD, json!({"command": command})).is_err());
    }
    assert_eq!(app.ui.quick_actions, saved);

    app.run("select.set", json!({"ids": [group]})).unwrap();
    for command in commands {
        app.run(ADD, json!({"command": command})).unwrap();
        assert!(app.run(command, json!({})).is_ok(), "{command} runs with a group containing a path");
        app.run("select.set", json!({"ids": [group]})).unwrap();
    }
}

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

/// Attach to Active Plane needs an active plane in More Quick Actions and on a saved button.
#[test]
fn attach_to_active_plane_needs_a_plane() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 450, "y": 380, "width": 60, "height": 60})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    let attach = "perspective.attach";
    let lists_attach =
        |app: &mut VectorcraftApp| app.run(LIST, json!({})).unwrap()["more"].as_array().unwrap().iter().any(|m| m["command"] == attach);
    app.run("perspective.plane.set", json!({"plane": "none"})).unwrap();
    assert!(!lists_attach(&mut app));
    app.run("perspective.plane.set", json!({"plane": "right"})).unwrap();
    assert!(lists_attach(&mut app));
    app.run(ADD, json!({"command": attach})).unwrap();
    assert!(shown(&mut app).iter().any(|action| action.id == attach && action.enabled));
    app.run("perspective.plane.set", json!({"plane": "none"})).unwrap();
    assert!(shown(&mut app).iter().any(|action| action.id == attach && !action.enabled));
}

/// Quick Actions that need whole objects leave out dynamic symbol parts.
#[test]
fn whole_object_actions_leave_out_dynamic_symbol_parts() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    let plain = rect(&mut app, 120.0);
    let (back, front) = front_rect(&mut app);
    app.run("select.set", json!({"ids": [back, front]})).unwrap();
    let instance = app.run("symbol.new", json!({"name": "Sample", "type": "dynamic"})).unwrap()["id"].clone();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    app.run("perspective.plane.set", json!({"plane": "right"})).unwrap();
    let collect = |multiple| items::current_id(&CommandRef::with_params("ui.collectForExport", json!({"multiple": multiple})).key());
    let [single, multiple] = [false, true].map(collect);
    let menu = items::menu_bar_items();
    let item_id = |command: &str| menu.items.iter().find(|item| item.command.id == command).unwrap().id.as_str();
    let commands = ["object.createTrimMarks", "perspective.attach", single.as_str(), multiple.as_str()];
    let added_rows = [
        item_id("addon.cutting.banner"),
        item_id("addon.cleanup.fix"),
        item_id("addon.color.printFixes"),
        item_id("addon.packaging.check"),
        item_id("addon.pathtools.cornerSet"),
    ];

    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    let arrange = ["object.arrange.bringToFront", SEND_TO_BACK, "object.group", "object.ungroup"];
    assert!(listed_of(&mut app, arrange).is_empty());
    assert!(!ids(&mut app).iter().any(|id| arrange.contains(&id.as_str())));
    assert!(app.run(ADD, json!({"command": arrange[0]})).is_err());
    assert!(listed_of(&mut app, commands).is_empty());
    assert!(listed_of(&mut app, added_rows).is_empty());
    for id in added_rows.into_iter().chain(
        [
            "object.createTrimMarks",
            "plugin.applyLastFilter",
            "plugin.lastFilter",
            "addon.cleanup.releaseAll",
            "effect.apply",
            "addon.color.fillToStroke",
            "addon.color.strokeToFill",
            "text.setStyle",
        ]
        .map(item_id),
    ) {
        assert!(!added(&app, id, crate::i18n::current()).unwrap().enabled, "{id}");
    }
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    assert!(ids(&mut app).iter().any(|id| id == arrange[0]));
    assert_eq!(listed_of(&mut app, [SEND_TO_BACK]), [SEND_TO_BACK]);
    assert_eq!(listed_of(&mut app, commands), commands);
    assert_eq!(listed_of(&mut app, added_rows), added_rows);
}

/// An added Print Ink Fixes button requires a CMYK document.
#[test]
fn print_ink_fixes_requires_cmyk() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let menu = items::menu_bar_items();
    let id = &menu.items.iter().find(|item| item.command.id == "addon.color.printFixes").unwrap().id;
    for (mode, enabled) in [("rgb", false), ("cmyk", true)] {
        app.run("file.new", json!({"width": 400, "height": 300, "colorMode": mode})).unwrap();
        assert_eq!(added(&app, id, crate::i18n::current()).unwrap().enabled, enabled, "{mode} with no selection");
        front_rect(&mut app);
        if mode == "rgb" {
            app.run(ADD, json!({"command": id})).unwrap();
        }
        let actions = shown(&mut app);
        assert_eq!(actions.iter().find(|action| action.id == *id).unwrap().enabled, enabled, "{mode} with a rectangle selected");
    }
}

/// Added Make buttons include their submenu titles, while the submenu rows read Make.
#[test]
fn added_make_buttons_include_their_submenu_titles() {
    let mut app = new_app();
    front_rect(&mut app);
    let slice = "object.slice.make";
    let wrap = "object.textWrap.make";
    app.run(ADD, json!({"command": slice})).unwrap();
    app.run(ADD, json!({"command": wrap})).unwrap();
    let listed = app.run(LIST, json!({})).unwrap();
    let actions = listed["actions"].as_array().unwrap();
    assert!(actions.iter().any(|a| a["command"] == slice && a["label"] == "Slice: Make"));
    assert!(actions.iter().any(|a| a["command"] == wrap && a["label"] == "Text Wrap: Make"));
    let more = listed["more"].as_array().unwrap();
    assert!(more.iter().any(|m| m["command"] == slice && m["label"] == "Make"));
    assert!(more.iter().any(|m| m["command"] == wrap && m["label"] == "Make"));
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

/// Insert Inline Symbol is listed only while type is being edited and the document has a symbol.
#[test]
fn inline_symbol_needs_a_text_edit_and_a_symbol() {
    let mut app = new_app();
    let rectangle = rect(&mut app, 20.0);
    app.run("symbol.new", json!({"ids": [rectangle], "name": "Mark"})).unwrap();
    let text = app.run("text.create", json!({"x": 50, "y": 200, "text": "Type"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let inline = "text.insertInline";
    app.run(ADD, json!({"command": inline})).unwrap();
    // Call the listing directly so the command counter stays the same between calls.
    let lists_inline = |app: &mut VectorcraftApp| list(app).unwrap()["more"].as_array().unwrap().iter().any(|row| row["command"] == inline);
    let pinned_enabled = |app: &mut VectorcraftApp| super::super::shown_quick_actions(app).iter().find(|action| action.id == inline).unwrap().enabled;
    assert!(!lists_inline(&mut app));
    assert!(!pinned_enabled(&mut app));

    let edit_text = |app: &mut VectorcraftApp| {
        app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 0, "caret": 0}));
        assert!(crate::panels::character::text_editing(app).is_some());
    };
    edit_text(&mut app);
    assert_eq!((lists_inline(&mut app), pinned_enabled(&mut app)), (true, true), "the menu and the added button");

    let names: Vec<_> = app.session.active().unwrap().doc.symbols.iter().map(|s| s.name.clone()).collect();
    app.run("symbol.delete", json!({"names": names})).unwrap();
    edit_text(&mut app);
    assert!(!lists_inline(&mut app));
}

/// The More Quick Actions menu offers a Size preset while type is selected.
#[test]
fn a_size_preset_is_listed_for_selected_type() {
    let mut app = new_app();
    let text = app.run("text.create", json!({"x": 50, "y": 200, "text": "Type"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();

    let size = items::current_id(&CommandRef::with_params("text.setStyle", json!({"size": 24})).key());
    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    assert!(more.iter().any(|m| m["command"] == size.as_str() && m["addable"] == true), "{more:?}");
}

/// Blend Options counts as one shown action, and adding its Object menu command leaves Quick Actions unchanged.
#[test]
fn blend_options_counts_as_one_action() {
    let mut app = new_app();
    let (back, front) = front_rect(&mut app);
    let blend = app.session.execute("object.blend.make", &json!({"ids": [back, front]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [blend]})).unwrap();

    let menu_id = "object.blend.options";
    let default_id = "ui.blendOptions";
    let listed = app.run(LIST, json!({})).unwrap();
    let rows: Vec<_> = listed["more"].as_array().unwrap().iter().filter(|m| m["command"] == menu_id || m["command"] == default_id).collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["command"], default_id);
    assert_eq!(rows[0]["shown"], true);
    assert_eq!(rows[0]["addable"], false);
    assert!(app.run(ADD, json!({"command": menu_id})).is_err());
    assert!(app.ui.quick_actions.is_empty());
    assert_eq!(app.run(LIST, json!({})).unwrap(), listed);

    app.run(MOVE, json!({"command": menu_id, "by": 1})).unwrap();
    app.run(REMOVE, json!({"command": menu_id})).unwrap();
    let listed = app.run(LIST, json!({})).unwrap();
    let rows = listed["more"].as_array().unwrap();
    assert_eq!(rows[0]["command"], default_id);
    assert_eq!(rows[0]["addable"], true);
    assert!(!rows.iter().skip(1).any(|m| m["command"] == menu_id || m["command"] == default_id));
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

/// Edit Contents changes its label in More Quick Actions and on the pinned button while the contents are edited.
#[test]
fn envelope_edit_labels_follow_the_edit_mode() {
    let mut app = new_app();
    front_rect(&mut app);
    let edit = "object.envelope.editContents";
    // Pin the command for both the path and the envelope, which have separate Quick Actions.
    app.run(ADD, json!({"command": edit})).unwrap();
    app.session.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 20})).unwrap();
    app.run(ADD, json!({"command": edit})).unwrap();
    let check_labels = |app: &mut VectorcraftApp, label: &str| {
        let listed = list(app).unwrap();
        let more = listed["more"].as_array().unwrap();
        assert!(more.iter().any(|row| row["command"] == edit && row["label"] == label), "{more:?}");
        let buttons = super::super::shown_quick_actions(app);
        let button = buttons.iter().find(|action| action.id == edit).unwrap();
        assert_eq!(button.label, format!("Envelope Distort: {label}"));
    };
    check_labels(&mut app, "Edit Contents");
    app.session.execute(edit, &json!({})).unwrap();
    check_labels(&mut app, "Edit Envelope");
}

/// Add to Quick Actions in the More menu puts the command at the end of the Quick Actions, for that kind of selection
/// only, and the preferences keep it.
#[test]
fn an_added_action_shows_and_comes_back_after_a_restart() {
    let mut app = new_app();
    front_rect(&mut app);
    let defaults = default_ids(&mut app);
    let mut panel = Panel::new(app, super::super::quick_action_buttons);
    panel.click("More Quick Actions");
    panel.click_menu_item("Add to Quick Actions");
    panel.frame();
    // The menu's own Object row comes first; the second is the one in Add to Quick Actions.
    panel.click_role_nth("Object", craft::ui::contract::Role::MENU_ITEM, 1);
    panel.frame();
    for row in ["Arrange", "Send to Back"] {
        panel.click_menu_item(row);
        panel.frame();
    }
    assert_eq!(panel.app().ui.quick_actions.get("path").and_then(|l| l.last()).map(String::as_str), Some(SEND_TO_BACK));
    assert!(panel.shows("Arrange: Send to Back"), "the panel shows the added button: {:?}", panel.texts());
    let mut app = new_app();
    app.ui = restarted(&panel.app());
    front_rect(&mut app);
    let mut expected = defaults;
    expected.push(SEND_TO_BACK.to_string());
    assert_eq!(ids(&mut app), expected, "added at the end, kept after a restart");
    assert_eq!(app.run(LIST, json!({})).unwrap()["more"].as_array().unwrap().iter().find(|m| m["command"] == SEND_TO_BACK).unwrap()["shown"], true);
    // Another kind of selection keeps its default Quick Actions.
    let a = rect(&mut app, 100.0);
    let b = rect(&mut app, 200.0);
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id == SEND_TO_BACK));
    assert_eq!(ids(&mut app), default_ids(&mut app));
}

/// A pinned Create Object Mosaic button becomes disabled when a placed PDF replaces the raster image in the selection.
#[test]
fn a_pinned_dialog_button_follows_its_underlying_command() {
    let mut app = new_app();
    front_rect(&mut app);
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    let mosaic = "object.createObjectMosaic";
    assert_eq!(kind(&app), Some("image"));
    assert!(crate::menus::enabled(&app, mosaic));
    app.run(ADD, json!({"command": mosaic})).unwrap();
    let run = shown(&mut app).into_iter().find(|action| action.id == mosaic).unwrap().run;
    assert_eq!(run.id, "ui.paramDialog");
    let ctx = crate::testing::ui_context();
    crate::menus::model::refresh(&mut app, &ctx);
    assert!(app.menus.states.get(&run).is_some_and(CommandState::is_enabled));

    let _pdf = place_pdf(&mut app);
    assert_eq!(kind(&app), Some("image"));
    assert!(!crate::menus::enabled(&app, mosaic));
    assert!(shown(&mut app).iter().any(|action| action.run == run));
    crate::menus::model::refresh(&mut app, &ctx);
    assert!(!app.menus.states.get(&run).unwrap().is_enabled());
}

/// A pinned Make and Expand button is enabled for a raster image and disabled for a placed PDF.
/// Its context menu still opens and removes the dimmed button.
#[test]
fn a_pinned_trace_button_needs_a_trace_target() {
    let mut app = new_app();
    front_rect(&mut app);
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    let run = CommandRef::with_params("imageTrace.makeAndExpand", json!({"preset": "Default"}));
    app.run(ADD, json!({"command": run.key()})).unwrap();
    let mut panel = Panel::new(app, super::super::quick_action_buttons);
    assert!(panel.enabled("Image Trace: Make and Expand"));

    let _pdf = place_pdf(&mut panel.app());
    panel.frame();
    assert!(panel.app().menus.states.get(&run).is_some_and(CommandState::is_enabled));
    let label = "Image Trace: Make and Expand";
    assert!(!panel.enabled(label));
    panel.secondary_click(label);
    panel.click_menu_item("Remove from Quick Actions");
    assert!(!panel.shows(label));
    assert!(!shown(&mut panel.app()).iter().any(|action| action.run == run));
}

/// Object › Image Trace › Make is listed only for an object it can trace. For a raster image it counts as shown, since
/// the Image Trace button runs it, and adding it there leaves the arrangement unchanged.
#[test]
fn image_trace_make_is_listed_only_for_an_image_and_counts_as_the_trace_button() {
    let mut app = new_app();
    front_rect(&mut app);
    let trace = crate::panels::image_trace::trace_run();
    let make = items::current_id(&trace.key());
    let entry = |app: &mut VectorcraftApp| {
        let listed = app.run(LIST, json!({})).unwrap();
        listed["more"].as_array().unwrap().iter().find(|m| m["command"] == make.as_str()).cloned()
    };
    assert_eq!(entry(&mut app), None, "a rectangle is not traced");

    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    assert_eq!(kind(&app), Some("image"));
    let listed = entry(&mut app).expect("Make is listed for an image");
    assert_eq!((&listed["shown"], &listed["addable"]), (&json!(true), &json!(false)), "{listed}");
    assert!(app.run(ADD, json!({"command": &make})).is_err(), "the Image Trace button runs it already");
    assert!(app.ui.quick_actions.is_empty(), "nothing changed");
}

/// The Global Edit control after the Quick Actions runs its command, so the command can't be added as a button.
#[test]
fn global_edit_cannot_be_added_even_when_its_control_is_hidden() {
    let mut app = new_app();
    let (back, front) = front_rect(&mut app);
    app.run(ADD, json!({"command": SEND_TO_BACK})).unwrap();
    let kept = app.ui.quick_actions.clone();
    let command = "select.globalEdit";
    let error = "the Global Edit control already runs `select.globalEdit`";
    assert!(crate::menus::enabled(&app, command));
    assert_eq!(app.run(ADD, json!({"command": command})).unwrap_err(), error);
    assert_eq!(app.ui.quick_actions, kept);

    app.run("select.set", json!({"ids": [back, front]})).unwrap();
    assert!(!crate::menus::enabled(&app, command));
    assert_eq!(app.run(ADD, json!({"command": command})).unwrap_err(), error);
    assert_eq!(app.ui.quick_actions, kept);
}

/// Image Trace hides the Make button added for a placed PDF while a raster image is selected.
#[test]
fn an_added_make_button_is_hidden_when_image_trace_shows() {
    let mut app = new_app();
    front_rect(&mut app);
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    let raster = crate::panels::first_selected(&app).unwrap().id.0;
    let _pdf = place_pdf(&mut app);
    let make = items::current_id(&crate::panels::image_trace::trace_run().key());
    app.run(ADD, json!({"command": &make})).unwrap();
    assert!(ids(&mut app).contains(&make));

    app.run("select.set", json!({"ids": [raster]})).unwrap();
    assert!(trace_button_run(&app).is_some());
    assert!(!ids(&mut app).contains(&make));
    assert!(app.run(REMOVE, json!({"command": &make})).is_err());
    assert!(app.run(MOVE, json!({"command": &make, "by": -1})).is_err());
}

/// A removed default stays removed, also for another object of the same kind and after a restart, and the More menu
/// offers it again; Reset Quick Actions shows the default ones again.
#[test]
fn a_removed_default_stays_removed_until_reset() {
    let mut app = new_app();
    front_rect(&mut app);
    let defaults = default_ids(&mut app);
    assert!(defaults.iter().any(|id| id == "object.lock"));
    let mut panel = Panel::new(app, super::super::quick_action_buttons);
    panel.secondary_click("Lock");
    panel.click_menu_item("Remove from Quick Actions");
    panel.frame();
    assert!(!panel.shows("Lock"));
    let mut app = new_app();
    app.ui = restarted(&panel.app());
    let other = rect(&mut app, 200.0);
    app.run("select.set", json!({"ids": [other]})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id == "object.lock"), "kept for every path and after a restart");
    let listed = app.run(LIST, json!({})).unwrap();
    assert_eq!(listed["changed"], true);
    let lock = listed["more"].as_array().unwrap().iter().find(|m| m["command"] == "object.lock").cloned();
    assert_eq!(lock.map(|m| m["shown"].clone()), Some(json!(false)), "the More menu offers it again");
    assert_eq!(app.run(RESET, json!({})).unwrap(), json!({"kind": "path", "reset": true}));
    assert_eq!(ids(&mut app), defaults);
    assert!(app.ui.quick_actions.is_empty());
    assert_eq!(app.run(RESET, json!({})).unwrap(), json!({"kind": "path", "reset": false}), "nothing left to reset");
}

/// Move Left and Move Right swap a button with the one shown beside it; a move past either end, a bad `by` and a
/// command not shown are errors that leave the arrangement unchanged.
#[test]
fn moves_swap_a_button_with_its_shown_neighbor() {
    let mut app = new_app();
    front_rect(&mut app);
    let before = ids(&mut app);
    let (first, second, last) = (before[0].clone(), before[1].clone(), before[before.len() - 1].clone());
    app.run(MOVE, json!({"command": second, "by": -1})).unwrap();
    let after = ids(&mut app);
    assert_eq!((&after[0], &after[1]), (&second, &first));
    assert_eq!(after.len(), before.len());
    let kept = app.ui.quick_actions.clone();
    for (p, why) in [
        (json!({"command": second, "by": -1}), "first already"),
        (json!({"command": last, "by": 1}), "last already"),
        (json!({"command": first, "by": 2}), "by 2"),
        (json!({"command": first, "by": "left"}), "by text"),
        (json!({"command": first}), "no by"),
        (json!({"command": "object.group", "by": 1}), "not shown for one object"),
    ] {
        assert!(app.run(MOVE, p).is_err(), "{why}");
        assert_eq!(app.ui.quick_actions, kept, "{why}: nothing changed");
    }
    // Moving back gives the default order, which is not kept.
    app.run(MOVE, json!({"command": first, "by": -1})).unwrap();
    assert_eq!(ids(&mut app), before);
    assert!(app.ui.quick_actions.is_empty(), "the default order is not kept");
}

/// Right to left, the buttons run from the right, so Move Left moves the first one a place later.
#[test]
fn move_left_swaps_the_first_two_buttons_in_a_right_to_left_interface() {
    let mut app = new_app();
    front_rect(&mut app);
    app.session.prefs.ui_direction = "rtl".to_owned();
    let label = shown(&mut app)[0].label.clone();
    let mut expected = ids(&mut app);
    expected.swap(0, 1);
    let mut panel = Panel::new(app, super::super::quick_action_buttons);
    panel.secondary_click(&label);
    assert!(panel.menu_item_enabled("Move Left"));
    assert!(!panel.menu_item_enabled("Move Right"));
    panel.click_menu_item("Move Left");
    assert_eq!(ids(&mut panel.app()), expected);
}

/// A move skips the default Quick Actions the selection does not offer: Group, kept between Lock and Simplify, is not
/// shown for one object, so one move swaps Simplify and Lock and keeps Group in its saved slot.
#[test]
fn a_move_skips_quick_actions_the_selection_does_not_offer() {
    let mut app = new_app();
    front_rect(&mut app);
    let (lock, group, simplify) = ("object.lock", "object.group", "object.path.simplify");
    app.ui.quick_actions.insert("path".to_string(), [lock, group, simplify].map(String::from).to_vec());
    assert_eq!(ids(&mut app), [lock, simplify]);
    app.run(MOVE, json!({"command": simplify, "by": -1})).unwrap();
    assert_eq!(ids(&mut app), [simplify, lock]);
    assert_eq!(app.ui.quick_actions["path"], [simplify, group, lock]);
}

/// Calls with an empty selection, invalid input or a duplicate button leave the arrangement unchanged.
#[test]
fn bad_calls_change_nothing() {
    let mut app = new_app();
    for (id, p) in [(ADD, json!({"command": SEND_TO_BACK})), (REMOVE, json!({"command": "object.lock"})), (LIST, json!({})), (RESET, json!({}))] {
        assert_eq!(app.run(id, p).unwrap_err(), NOTHING_SELECTED, "{id}");
    }
    front_rect(&mut app);
    for (id, p, why) in [
        (ADD, json!({"command": "no.such.command"}), "unknown"),
        (ADD, json!({}), "missing"),
        (ADD, json!({"command": 3}), "not text"),
        (ADD, json!({"command": ""}), "empty"),
        (ADD, json!({"command": "object.lock"}), "shown already"),
        (REMOVE, json!({"command": SEND_TO_BACK}), "not shown"),
        (RESET, json!({"kind": "shape"}), "unknown kind"),
        (RESET, json!({"kind": 1}), "kind not text"),
    ] {
        assert!(app.run(id, p).is_err(), "{why}");
        assert!(app.ui.quick_actions.is_empty(), "{why}: nothing changed");
    }
    app.run(ADD, json!({"command": SEND_TO_BACK})).unwrap();
    assert!(app.run(ADD, json!({"command": SEND_TO_BACK})).is_err(), "added twice");
    assert_eq!(app.ui.quick_actions["path"].iter().filter(|id| *id == SEND_TO_BACK).count(), 1);
    assert_eq!(app.run("select.none", json!({})).map(|_| ()), Ok(()));
    let kept = app.ui.quick_actions.clone();
    assert_eq!(app.run(MOVE, json!({"command": SEND_TO_BACK, "by": -1})).unwrap_err(), NOTHING_SELECTED);
    assert_eq!(app.ui.quick_actions, kept);
    // A kind other than the selection's resets by name.
    assert_eq!(app.run(RESET, json!({"kind": "path"})).unwrap(), json!({"kind": "path", "reset": true}));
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

/// A saved button for the snapping presets' read-only Custom row is dropped and can't be added again. The rows that
/// apply a preset stay, and a list that held only the Custom row reads as an empty one.
#[test]
fn a_saved_custom_snapping_preset_is_dropped() {
    const CUSTOM: &str = r#"view.snappingPreset {"preset":"custom"}"#;
    const GRID: &str = r#"view.snappingPreset {"preset":"grid"}"#;
    let saved = json!({"quick_actions": {"path": [GRID, CUSTOM, SEND_TO_BACK], "group": [CUSTOM]}});
    let mut app = new_app();
    app.ui = crate::state::UiState::read_preferences(&serde_json::to_vec(&saved).unwrap()).expect("the preferences read").ui;
    let expected: BTreeMap<String, Vec<String>> =
        [("group".to_string(), vec![]), ("path".to_string(), vec![GRID.to_string(), SEND_TO_BACK.to_string()])].into();
    assert_eq!(app.ui.quick_actions, expected);
    front_rect(&mut app);
    assert!(app.run(ADD, json!({"command": CUSTOM})).is_err());
    assert_eq!(app.ui.quick_actions, expected, "a refused button changes nothing");
}

/// A saved list of 65 distinct commands keeps its first 64 in order.
#[test]
fn saved_quick_actions_keep_the_first_64_commands() {
    let ids: Vec<_> = (0..65).map(|i| format!("command.{i}")).collect();
    let saved = json!({"quick_actions": {"path": ids}});
    let read = crate::state::UiState::read_preferences(&serde_json::to_vec(&saved).unwrap()).expect("the preferences read").ui;
    assert_eq!(read.quick_actions["path"].as_slice(), &ids[..64]);
}

/// The More Quick Actions menu lists Flatten Transparency and Graph Design for a selected path.
#[test]
fn the_more_menu_lists_dialogs_that_act_on_the_selection() {
    let mut app = new_app();
    front_rect(&mut app);
    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    let flatten = more.iter().find(|m| m["command"] == "ui.flattenTransparencyDialog");
    assert_eq!(flatten.map(|m| m["addable"].clone()), Some(json!(true)), "{more:?}");
    assert!(more.iter().any(|m| m["command"] == "graph.design"), "{more:?}");
    app.run(ADD, json!({"command": "ui.flattenTransparencyDialog"})).unwrap();
    assert_eq!(ids(&mut app).last().map(String::as_str), Some("ui.flattenTransparencyDialog"));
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

/// While a kind holds 64 commands, nothing more can be added: the More menu offers no command to add, and adding one is
/// an error that leaves the arrangement unchanged.
#[test]
fn a_full_kind_offers_nothing_to_add() {
    let mut app = new_app();
    front_rect(&mut app);
    let mut kept = super::default_ids(&mut app);
    let mut used: HashSet<_> = kept.iter().cloned().collect();
    used.insert(SEND_TO_BACK.to_string());
    let items = items::menu_bar_items();
    let added = items.items.iter().filter(|item| item.built() && used.insert(item.id.clone()));
    kept.extend(added.take(MAX_ACTIONS - kept.len()).map(|item| item.id.clone()));
    assert_eq!(kept.len(), MAX_ACTIONS);
    app.ui.quick_actions.insert("path".to_string(), kept.clone());

    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    assert!(more.iter().any(|m| m["command"] == SEND_TO_BACK && m["shown"] == false), "{listed}");
    assert!(!more.iter().any(|m| m["addable"] == true), "{listed}");
    assert!(app.run(ADD, json!({"command": SEND_TO_BACK})).unwrap_err().contains("at most 64"));
    assert_eq!(app.ui.quick_actions["path"], kept);
}

/// A default Quick Action the selection does not offer can't be added: Expand Shape, removed for a live rectangle, is
/// not offered for a path that is not a live shape, so adding it there is an error and the More menu dims it.
#[test]
fn a_default_the_selection_does_not_offer_is_not_added() {
    let mut app = new_app();
    let (back, _) = front_rect(&mut app);
    app.run(REMOVE, json!({"command": "object.expandShape"})).unwrap();
    let kept = app.ui.quick_actions.clone();
    app.run("select.set", json!({"ids": [back]})).unwrap();
    app.run("object.expandShape", json!({})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id == "object.expandShape"));
    let err = app.run(ADD, json!({"command": "object.expandShape"})).unwrap_err();
    assert!(err.contains("does not offer"), "{err}");
    assert_eq!(app.ui.quick_actions, kept, "nothing changed");
    let listed = app.run(LIST, json!({})).unwrap();
    let row = listed["more"].as_array().unwrap().iter().find(|m| m["command"] == "object.expandShape").expect("Expand Shape is listed");
    assert_eq!((&row["shown"], &row["addable"]), (&json!(false), &json!(false)), "{row}");
}

/// A command given with params, as `toolbar.addCommand` takes it, is the same button as its plain id: Lock with empty
/// params is shown already.
#[test]
fn a_command_with_params_is_the_same_button() {
    let mut app = new_app();
    front_rect(&mut app);
    assert_eq!(items::current_id("object.lock {}"), "object.lock");
    assert!(app.run(ADD, json!({"command": "object.lock {}"})).is_err(), "Lock is shown already");
    assert!(app.ui.quick_actions.is_empty());
    assert_eq!(ids(&mut app).iter().filter(|id| *id == "object.lock").count(), 1);
}

/// A button saved as a command with params shows by its item's id, and Move and Remove find it by that id.
#[test]
fn a_button_saved_with_params_moves_and_is_removed_by_its_id() {
    let mut app = new_app();
    front_rect(&mut app);
    let mut kept = super::default_ids(&mut app);
    kept.push(format!("{SEND_TO_BACK} {{}}"));
    app.ui.quick_actions.insert("path".to_string(), kept);
    assert_eq!(ids(&mut app).last().map(String::as_str), Some(SEND_TO_BACK));
    app.run(MOVE, json!({"command": SEND_TO_BACK, "by": -1})).unwrap();
    let shown_now = ids(&mut app);
    assert_eq!(shown_now.get(shown_now.len() - 2).map(String::as_str), Some(SEND_TO_BACK));
    app.run(REMOVE, json!({"command": SEND_TO_BACK})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id == SEND_TO_BACK));
    assert!(!app.ui.quick_actions.get("path").is_some_and(|l| l.iter().any(|id| id.starts_with(SEND_TO_BACK))));
}

/// Moving a button away and back gives the default order, also where the saved list spells a default as a command with
/// params, so the kind counts as unchanged again.
#[test]
fn the_default_order_is_not_kept_for_a_default_saved_with_params() {
    let mut app = new_app();
    front_rect(&mut app);
    let kept = super::default_ids(&mut app).into_iter().map(|id| if id == "object.lock" { "object.lock {}".to_string() } else { id });
    let kept: Vec<String> = kept.collect();
    app.ui.quick_actions.insert("path".to_string(), kept);
    let moved = app.run(MOVE, json!({"command": "object.lock", "by": -1})).unwrap();
    assert_eq!(moved["changed"], true);
    let back = app.run(MOVE, json!({"command": "object.lock", "by": 1})).unwrap();
    assert_eq!(back["changed"], false);
    assert!(app.ui.quick_actions.is_empty());
}

/// Params that are not an object are an error, and the arranged Quick Actions stay.
#[test]
fn params_that_are_not_an_object_change_nothing() {
    let mut app = new_app();
    front_rect(&mut app);
    app.run(ADD, json!({"command": SEND_TO_BACK})).unwrap();
    let kept = app.ui.quick_actions.clone();
    for id in [RESET, LIST] {
        assert!(app.run(id, json!([])).unwrap_err().contains("must be an object"), "{id}");
        assert_eq!(app.ui.quick_actions, kept, "{id}");
    }
}

/// A pointer can remove a dimmed button through Edit Quick Actions in the More menu.
#[test]
fn the_more_menus_edit_submenu_removes_a_button() {
    let mut app = new_app();
    front_rect(&mut app);
    let command = "object.clippingMask.release";
    let label = "Clipping Mask: Release";
    app.run(ADD, json!({"command": command})).unwrap();
    let mut panel = Panel::new(app, super::super::quick_action_buttons);
    assert!(!panel.enabled(label));
    panel.click("More Quick Actions");
    for row in ["Edit Quick Actions", label, "Remove from Quick Actions"] {
        panel.click_menu_item(row);
        panel.frame();
    }
    assert!(!panel.shows(label));
    assert!(!ids(&mut panel.app()).iter().any(|id| id == command));
    assert!(panel.app().ui.quick_actions.is_empty(), "the default arrangement was restored");
}

/// Reset Quick Actions in the panel menu is on only while the selection's kind shows changed Quick Actions.
#[test]
fn the_panel_menus_reset_is_on_only_after_a_change() {
    let mut app = new_app();
    front_rect(&mut app);
    let reset_on = |app: &VectorcraftApp| {
        let mut states = CommandStates::default();
        menu_states(app, &mut states);
        states.get(&CommandRef::new(RESET)).is_some_and(CommandState::is_enabled)
    };
    assert!(!reset_on(&app));
    app.run(ADD, json!({"command": SEND_TO_BACK})).unwrap();
    assert!(reset_on(&app));
    app.run(RESET, json!({})).unwrap();
    assert!(!reset_on(&app));
}

/// The commands of `ids` that More Quick Actions lists for the selection.
fn listed_of<'a, const N: usize>(app: &mut VectorcraftApp, ids: [&'a str; N]) -> Vec<&'a str> {
    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    ids.into_iter().filter(|id| more.iter().any(|m| m["command"] == *id)).collect()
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

/// Merge Live Paint removed for a Live Paint group and a path is listed again, while two plain paths list no Merge.
#[test]
fn live_paint_merge_needs_a_live_paint_group() {
    let mut app = new_app();
    let (back, _) = front_rect(&mut app);
    let merge = "livePaint.merge";
    let other = rect(&mut app, 120.0);
    app.run("select.set", json!({"ids": [back, other]})).unwrap();
    assert_eq!(listed_of(&mut app, [merge, "livePaint.release", "livePaint.make"]), ["livePaint.make"]);
    app.run("select.set", json!({"ids": [other]})).unwrap();
    let group = app.run("livePaint.make", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [back, group]})).unwrap();
    app.run(REMOVE, json!({"command": merge})).unwrap();
    assert!(listed_of(&mut app, [merge, "livePaint.release", "livePaint.make"]).contains(&merge));
}

/// More Quick Actions lists Image Trace › Release and Expand for a traced image and not for the image before it.
#[test]
fn image_trace_release_is_listed_for_a_trace() {
    let trace = ["imageTrace.release", "imageTrace.expand", "object.hide"];
    let mut app = new_app();
    front_rect(&mut app);
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    assert_eq!(listed_of(&mut app, trace), ["object.hide"]);
    let made = app.session.execute("imageTrace.make", &json!({"preset": "Default"})).unwrap();
    app.run("select.set", json!({"ids": [made["id"]]})).unwrap();
    assert_eq!(listed_of(&mut app, trace), trace);

    // Release and Expand take the outermost selected objects, so a trace selected with the group around it is no target.
    let outer = app.run("object.group", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [outer, made["id"]]})).unwrap();
    assert_eq!(crate::panels::selection_len(&app), 2);
    assert_eq!(listed_of(&mut app, trace), ["object.hide"]);
    assert!(app.run("imageTrace.release", json!({})).is_err());
}

/// A Live Paint group selected with the group around it is no target for Release and Expand, and neither is a group
/// with one of its own members for Blend › Make: the commands take the outermost selected objects.
#[test]
fn rows_follow_the_outermost_selected_objects() {
    let mut app = new_app();
    let (back, front) = front_rect(&mut app);
    let commands = ["object.blend.make", "livePaint.release", "livePaint.merge"];
    app.run("select.set", json!({"ids": [back, front]})).unwrap();
    assert_eq!(listed_of(&mut app, commands), ["object.blend.make"]);
    app.run("select.set", json!({"ids": [front]})).unwrap();
    let live = app.run("livePaint.make", json!({})).unwrap()["id"].clone();
    assert_eq!(listed_of(&mut app, commands), ["livePaint.release"]);
    app.run("select.set", json!({"ids": [back, live]})).unwrap();
    let outer = app.run("object.group", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [outer, live]})).unwrap();
    assert_eq!(crate::panels::selection_len(&app), 2);
    assert_eq!(listed_of(&mut app, commands), [""; 0]);
    assert!(app.run("livePaint.release", json!({})).is_err());
}

/// Release with Perspective is listed only for a selected object that is attached to a plane.
#[test]
fn release_with_perspective_needs_an_attached_object() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 450, "y": 380, "width": 60, "height": 60})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let release = ["perspective.release", "object.hide", "object.lock"];
    assert_eq!(listed_of(&mut app, release), ["object.hide", "object.lock"]);
    app.run("perspective.attach", json!({"ids": [id], "plane": "right"})).unwrap();
    assert_eq!(listed_of(&mut app, release), release);
    app.run(ADD, json!({"command": "perspective.release"})).unwrap();
    assert!(shown(&mut app).iter().any(|action| action.id == "perspective.release" && action.enabled));
    app.run("perspective.release", json!({})).unwrap();
    assert_eq!(listed_of(&mut app, release), ["object.hide", "object.lock"]);
    assert!(shown(&mut app).iter().any(|action| action.id == "perspective.release" && !action.enabled));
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

/// The Tools submenu of Add to Quick Actions adds a button that chooses the tool, after the defaults, and the
/// preferences keep it for that kind of selection.
#[test]
fn an_added_tool_chooses_the_tool_and_comes_back_after_a_restart() {
    let mut app = new_app();
    front_rect(&mut app);
    let defaults = default_ids(&mut app);
    let mut panel = Panel::new(app, super::super::quick_action_buttons);
    panel.click("More Quick Actions");
    for row in ["Add to Quick Actions", "Tools", "Pen Tool"] {
        panel.click_menu_item(row);
        panel.frame();
    }
    assert_eq!(panel.app().ui.quick_actions.get("path").and_then(|l| l.last()).map(String::as_str), Some("tool:pen"));
    assert!(panel.shows("Pen Tool"), "the panel shows the added button: {:?}", panel.texts());
    panel.click("Pen Tool");
    panel.frame();
    assert_eq!(panel.app().session.tool_id(), "pen");

    let mut app = new_app();
    app.ui = restarted(&panel.app());
    front_rect(&mut app);
    let mut expected = defaults;
    expected.push("tool:pen".to_string());
    assert_eq!(ids(&mut app), expected, "added at the end, kept after a restart");
    let listed = app.run(LIST, json!({})).unwrap();
    let pen = listed["tools"].as_array().unwrap().iter().find(|t| t["command"] == "tool:pen").unwrap().clone();
    assert_eq!((pen["shown"].clone(), pen["addable"].clone()), (json!(true), json!(false)));
    // Another kind of selection keeps its default Quick Actions.
    let a = rect(&mut app, 100.0);
    let b = rect(&mut app, 200.0);
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    assert_eq!(ids(&mut app), default_ids(&mut app));
}

/// `tool.select` with a tool is the same button as `tool:` and the tool's id; a tool shown already, an unknown tool
/// and a tool param that is no tool are refused and change nothing; a tool button moves and goes out as any other.
#[test]
fn tools_are_added_once_by_either_id_and_unknown_tools_are_refused() {
    let mut app = new_app();
    front_rect(&mut app);
    let added = app.run(ADD, json!({"command": "tool.select {\"tool\":\"curvature\"}"})).unwrap();
    assert_eq!(added["actions"].as_array().unwrap().last().unwrap(), &json!({"command": "tool:curvature", "label": "Curvature Tool"}));
    let saved = app.ui.quick_actions.clone();
    for refused in ["tool:curvature", "tool.select {\"tool\":\"curvature\"}", "tool:noSuchTool", "tool.select {\"tool\":\"noSuchTool\"}"] {
        assert!(app.run(ADD, json!({"command": refused})).is_err(), "{refused}");
        assert_eq!(app.ui.quick_actions, saved, "{refused}");
    }
    let listed = app.run(LIST, json!({})).unwrap();
    assert!(listed["tools"].as_array().unwrap().iter().any(|t| t["command"] == "tool:pen" && t["addable"] == true));
    let shown_ids = ids(&mut app);
    let before = shown_ids[shown_ids.len() - 2].clone();
    app.run(MOVE, json!({"command": "tool:curvature", "by": -1})).unwrap();
    let moved = ids(&mut app);
    assert_eq!(moved[moved.len() - 2..], ["tool:curvature".to_string(), before]);
    app.run(REMOVE, json!({"command": "tool.select {\"tool\":\"curvature\"}"})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id.starts_with("tool:")));
}

/// A tool kept in the preferences by the id of a menu item that chooses it (`tool.select` with the tool) is the tool's
/// button: it shows once, is not added again, and moves and goes out by its `tool:` id.
#[test]
fn a_tool_kept_by_its_menu_item_id_is_the_tools_button() {
    let mut app = new_app();
    front_rect(&mut app);
    let mut kept = default_ids(&mut app);
    kept.push("tool.select {\"tool\":\"pen\"}".to_string());
    app.ui.quick_actions.insert("path".to_string(), kept);
    let shown_ids = ids(&mut app);
    assert_eq!(shown_ids.last().map(String::as_str), Some("tool:pen"));
    let saved = app.ui.quick_actions.clone();
    assert!(app.run(ADD, json!({"command": "tool:pen"})).is_err());
    assert_eq!(app.ui.quick_actions, saved);
    app.run(MOVE, json!({"command": "tool:pen", "by": -1})).unwrap();
    let moved = ids(&mut app);
    assert_eq!(moved[moved.len() - 2], "tool:pen");
    app.run(REMOVE, json!({"command": "tool:pen"})).unwrap();
    assert!(!ids(&mut app).iter().any(|id| id == "tool:pen"));
    assert!(!app.ui.quick_actions.get("path").is_some_and(|list| list.iter().any(|id| id.contains("pen"))));
}
