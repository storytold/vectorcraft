//! The canvas context menu: right-click selects the object under the pointer and lists what
//! applies to the selection.

use craft::menu::Node;
use egui::Event;
use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, menus};

include!("../../../ui-egui/src/tests/support/tests/contextmenu.rs");

#[test]
fn readable_image_selection_offers_matching_and_conversion() {
    let mut app = app();
    let image =
        craft_image_codecs::Image::from_raw(8, 8, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![0; 8 * 8 * 4])
            .unwrap();
    let png = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    app.run("file.place", json!({"name": "letters.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    assert!(has_command(&app, "ui.retype"));
    assert!(menus::enabled(&app, "type.retype"));
    assert!(menus::enabled(&app, "type.retypeFonts"));
    // A readable image may have no letters. The panel remains available, with no matches.
    let result = app.run("type.retypeFonts", json!({"installed": false})).unwrap();
    assert_eq!(result["fonts"], json!([]));
    assert_eq!(result["shapes"], 0);

    app.run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap();
    assert!(!has_command(&app, "ui.retype"));
    assert!(menus::enabled(&app, "type.retype"));
    assert!(!menus::enabled(&app, "type.retypeFonts"));
}

/// Cmd+Alt+Shift+U is Switch Units by default: pressed, the document goes to the unit after its own in
/// the ruler's menu (wrapping from Feet to Points), and Smart Guides (Cmd+U) stay as they are.
#[test]
fn cmd_alt_shift_u_switches_to_the_next_unit() {
    use vectorcraft_doc::Unit;
    let mut app = app();
    crate::tests_synthetic::key_frame(&mut app, &crate::testing::ui_context(), vec![]);
    assert_eq!(app.run("shortcuts.conflicts", json!({})).unwrap(), json!([]), "no other default has the key");
    fn press(app: &mut VectorcraftApp) {
        let ctx = crate::testing::ui_context();
        crate::tests_synthetic::key_frame(app, &ctx, vec![]);
        let modifiers = egui::Modifiers::COMMAND | egui::Modifiers::ALT | egui::Modifiers::SHIFT;
        let ev = Event::Key { key: egui::Key::U, physical_key: None, pressed: true, repeat: false, modifiers };
        crate::tests_synthetic::key_frame(app, &ctx, vec![ev]);
    }
    let guides = app.ui.view.smart_guides;
    press(&mut app);
    assert_eq!(app.session.general_unit(), Unit::Picas, "Points → Picas");
    assert_eq!(app.ui.view.smart_guides, guides, "Smart Guides stay as they are");
    app.run("document.setUnits", json!({"units": "Feet"})).unwrap();
    press(&mut app);
    assert_eq!(app.session.general_unit(), Unit::Points, "Feet → Points");
}

/// With the Quick Pen, the menu has Delete, which removes the selected anchor points; with another
/// tool it does not.
#[test]
fn the_quick_pen_menu_deletes_the_selected_anchors() {
    let mut app = app();
    let a = rect(&mut app, 0.0, 0.0);
    app.run("select.anchors", json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    assert!(!has(&app, "Delete"), "the Selection tool");
    app.select_tool("quickPen");
    assert!(has(&app, "Delete"), "{:?}", labels(&app));
    let delete = menus::context_entries(&app).into_iter().find(|e| e.label == "Delete").expect("Delete");
    assert_eq!(delete.command.as_deref(), Some("edit.clear"));
    menus::invoke(&mut app, "edit.clear", json!({}));
    let st = app.session.active().unwrap();
    let pd = st.doc.node(a).unwrap().path_data().unwrap().clone();
    assert_eq!(pd.subpaths[0].anchors.len(), 3, "one anchor removed");
    // Nothing selected: no Delete.
    app.run("select.none", json!({})).unwrap();
    assert!(!has(&app, "Delete"));
}

#[test]
fn the_menu_follows_the_selection() {
    let mut app = app();
    let (a, b) = (rect(&mut app, 0.0, 0.0), rect(&mut app, 50.0, 50.0));
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    for label in ["Group", "Make Clipping Mask", "Make Compound Path", "Objects on Path", "Bring to Front", "Move…"] {
        assert!(has(&app, label), "{label} in {:?}", labels(&app));
    }
    assert!(!has(&app, "Join"), "closed rectangles have no ends to join");
    assert!(!has(&app, "Ungroup") && !has(&app, "Isolate Selected Group"));
    app.run("object.group", json!({})).unwrap();
    assert!(has(&app, "Ungroup") && has(&app, "Isolate Selected Group"));
    assert!(!has(&app, "Group") && !has(&app, "Join"));
    // Isolated: a way out.
    app.run("object.isolate", json!({})).unwrap();
    assert!(has_command(&app, "object.exitIsolation"));
    // Agents see the same menu, with submenus as paths.
    let entries = menus::context_entries(&app);
    assert!(entries.iter().any(|e| e.command.as_deref() == Some("object.exitIsolation") && e.enabled));
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let entries = menus::context_entries(&app);
    let front = entries.iter().find(|e| e.command.as_deref() == Some("object.arrange.bringToFront")).unwrap();
    assert_eq!(front.path, ["Arrange"]);
    // No separator leads, trails or doubles up.
    let nodes = menus::context_items(&app);
    assert!(!matches!(nodes.first(), Some(Node::Separator)) && !matches!(nodes.last(), Some(Node::Separator)));
    assert!(nodes.windows(2).all(|w| !matches!(w, [Node::Separator, Node::Separator])));

    app.run("path.create", json!({"d": "M200 0 L250 50"})).unwrap();
    assert!(has(&app, "Join"), "an open path can be closed");
    app.run("path.join", json!({})).unwrap();
    assert!(!has(&app, "Join"), "the joined path is now closed");
}

/// The labels of the context menu's isolation items.
fn isolate_labels(app: &VectorcraftApp) -> Vec<String> {
    labels(app).into_iter().filter(|l| l.starts_with("Isolate Selected")).collect()
}

/// One selected path has Isolate Selected Path, which isolates that path.
#[test]
fn single_path_context_item_enters_isolation() {
    let mut app = app();
    let a = rect(&mut app, 0.0, 0.0);
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    assert_eq!(isolate_labels(&app), ["Isolate Selected Path"]);
    assert!(has_command(&app, "object.isolate"));
    app.run("object.isolate", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().isolation, Some(a), "the path is isolated");
    assert!(has_command(&app, "object.exitIsolation"));
}

/// The isolation item names the kind of the one selected object: a group or a compound path is a
/// group, a path (a group's member too) is a path, and no object or two objects have neither.
#[test]
fn isolation_context_item_follows_selected_kind() {
    let mut app = app();
    let (a, b) = (rect(&mut app, 0.0, 0.0), rect(&mut app, 50.0, 50.0));
    app.run("select.none", json!({})).unwrap();
    assert!(isolate_labels(&app).is_empty(), "nothing selected");
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    assert!(isolate_labels(&app).is_empty(), "two paths");
    app.run("object.compoundPath.make", json!({})).unwrap();
    assert_eq!(isolate_labels(&app), ["Isolate Selected Group"], "a compound path selected whole");
    let compound = app.session.active().unwrap().selection.objects.clone();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [a], "a compound path's member selected on its own");
    assert_eq!(isolate_labels(&app), ["Isolate Selected Path"], "a path in a compound path");
    app.run("select.set", json!({"ids": [compound[0].0]})).unwrap();
    app.run("object.compoundPath.release", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    assert_eq!(isolate_labels(&app), ["Isolate Selected Group"], "a group");
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [a], "a member selected on its own");
    assert_eq!(isolate_labels(&app), ["Isolate Selected Path"], "a path in a group");
    app.run("object.isolate", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().isolation, Some(a), "the member is isolated");
}

/// Neither isolation item shows for an object `object.isolate` refuses, which a selection set by a
/// command can still hold: a hidden or locked object, a path in a locked group, and a guide while
/// guides are locked.
#[test]
fn isolation_context_item_skips_objects_that_cannot_be_isolated() {
    let mut app = app();
    let (a, b) = (rect(&mut app, 0.0, 0.0), rect(&mut app, 50.0, 50.0));
    let set = |app: &mut VectorcraftApp, id: NodeId, f: fn(&mut vectorcraft_doc::Node)| {
        let st = app.session.doc_mut().unwrap();
        f(std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap());
        st.selection.set([id]);
    };
    set(&mut app, a, |n| n.locked = true);
    assert!(isolate_labels(&app).is_empty(), "a locked path");
    set(&mut app, a, |n| {
        n.locked = false;
        n.visible = false;
    });
    assert!(isolate_labels(&app).is_empty(), "a hidden path");
    set(&mut app, a, |n| n.visible = true);
    assert_eq!(isolate_labels(&app), ["Isolate Selected Path"]);
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    let g = app.session.active().unwrap().selection.objects[0];
    set(&mut app, g, |n| n.locked = true);
    assert!(isolate_labels(&app).is_empty(), "a locked group");
    app.session.doc_mut().unwrap().selection.set([a]);
    assert!(isolate_labels(&app).is_empty(), "a path in a locked group");
    set(&mut app, g, |n| n.locked = false);
    app.run("object.ungroup", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("view.guides.lock", json!({})).unwrap();
    assert!(app.session.guides_locked());
    app.session.doc_mut().unwrap().selection.set([a]);
    assert!(isolate_labels(&app).is_empty(), "a guide while guides are locked");
}

/// While a symbol is edited, a path in the symbol's art has Isolate Selected Path, and a path
/// outside it, which a selection set by a command can still hold, has no isolation item.
#[test]
fn isolation_context_item_skips_objects_outside_the_edited_symbol() {
    let mut app = app();
    let outside = rect(&mut app, 0.0, 0.0);
    rect(&mut app, 200.0, 0.0);
    app.run("symbol.new", json!({"name": "Box"})).unwrap();
    app.run("symbol.edit", json!({"name": "Box"})).unwrap();
    assert!(app.session.active().unwrap().doc.symbol_edit.is_some(), "symbol editing mode");
    let inside = rect(&mut app, 100.0, 100.0);
    app.session.doc_mut().unwrap().selection.set([inside]);
    assert_eq!(isolate_labels(&app), ["Isolate Selected Path"], "a path in the symbol's art");
    app.session.doc_mut().unwrap().selection.set([outside]);
    assert!(isolate_labels(&app).is_empty(), "a path outside the symbol's art");
    assert!(app.run("object.isolate", json!({"id": outside.0})).is_err(), "object.isolate refuses it");
}

/// Simplify… and Smooth… are listed while the selection holds a path: a path, a group of paths, a
/// compound path, a path with type, and anchors selected with Direct Selection (whose Remove
/// Anchor Points stays). They are left out with nothing, only type or a group of type selected.
#[test]
fn simplify_and_smooth_follow_the_selections_paths() {
    let mut app = app();
    let (a, b) = (rect(&mut app, 0.0, 0.0), rect(&mut app, 150.0, 0.0));
    let t = NodeId(app.run("text.create", json!({"x": 10, "y": 250, "text": "Type"})).unwrap()["id"].as_u64().unwrap());
    // Both or neither, never one without the other.
    let smooth = |app: &VectorcraftApp| {
        let (simplify, smooth) = (has(app, "Simplify…"), has(app, "Smooth…"));
        assert_eq!(simplify, smooth, "Simplify… and Smooth… follow the same rule: {:?}", labels(app));
        smooth
    };
    app.run("select.none", json!({})).unwrap();
    assert!(!smooth(&app), "nothing selected");
    app.run("select.set", json!({"ids": [t.0]})).unwrap();
    assert!(!smooth(&app), "only type selected");
    let u = NodeId(app.run("text.create", json!({"x": 10, "y": 300, "text": "More"})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [t.0, u.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    assert!(!smooth(&app), "a group of type only");
    app.run("object.ungroup", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    assert!(smooth(&app), "a path");
    app.run("select.set", json!({"ids": [a.0, t.0]})).unwrap();
    assert!(smooth(&app), "a path and type");
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    assert!(smooth(&app), "a group of paths");
    app.run("object.ungroup", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("object.compoundPath.make", json!({})).unwrap();
    assert!(smooth(&app), "a compound path");
    app.run("object.compoundPath.release", json!({})).unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": a.0, "anchors": [[0, 1]]})).unwrap();
    assert!(smooth(&app), "an anchor point direct-selected");
    assert!(has(&app, "Remove Anchor Points"), "the anchor entries stay");
}

/// Selected type has Bullets and Numbering › Apply Bullets in the context menu and the Type menu,
/// which makes its paragraphs a bulleted list; other art has no such item.
#[test]
fn selected_type_has_apply_bullets() {
    let mut app = app();
    let r = rect(&mut app, 0.0, 0.0);
    app.run("select.set", json!({"ids": [r.0]})).unwrap();
    let bullets = |app: &VectorcraftApp| menus::context_entries(app).into_iter().find(|e| e.command.as_deref() == Some("type.applyBullets"));
    assert!(bullets(&app).is_none(), "a rectangle has no paragraphs");
    let t = NodeId(app.run("text.create", json!({"x": 10, "y": 200, "text": "Item"})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [t.0]})).unwrap();
    let e = bullets(&app).expect("Apply Bullets");
    assert_eq!((e.path.as_slice(), e.label.as_str(), e.enabled), (&["Bullets and Numbering".to_string()][..], "Apply Bullets", true));
    let typed = menus::menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some("type.applyBullets")).expect("in the Type menu");
    assert_eq!(typed.path, ["Type", "Bullets and Numbering"]);
    menus::invoke(&mut app, "type.applyBullets", json!({}));
    let Some(NodeKind::Text(text)) = app.session.active().unwrap().doc.node(t).map(|n| &n.kind) else { panic!("text") };
    assert!(text.para_at(0).list.is_some());
}

/// Selected type has Add to Library in the context menu, which adds it to the current library as a text item, making a
/// library when there is none. Other art, alone or selected with type, has no such item, and two type objects that are
/// not one threaded text give the command's message.
#[test]
fn selected_type_has_add_to_library() {
    let mut app = app();
    let r = rect(&mut app, 0.0, 0.0);
    let add = |app: &VectorcraftApp| menus::context_entries(app).into_iter().find(|e| e.command.as_deref() == Some("library.add"));
    app.run("select.set", json!({"ids": [r.0]})).unwrap();
    assert!(add(&app).is_none(), "a rectangle is not text");
    let text = |app: &mut VectorcraftApp, y: f64, text: &str| {
        app.run("text.create", json!({"x": 10, "y": y, "text": text})).unwrap()["id"].as_u64().unwrap()
    };
    let (sale, price) = (text(&mut app, 200.0, "Sale"), text(&mut app, 250.0, "Price"));
    app.run("select.set", json!({"ids": [r.0, sale]})).unwrap();
    assert!(add(&app).is_none(), "type selected with other art");

    app.run("select.set", json!({"ids": [sale]})).unwrap();
    let e = add(&app).expect("Add to Library");
    assert_eq!((e.path.is_empty(), e.label.as_str(), e.enabled), (true, "Add to Library", true));
    assert!(app.session.libraries.current().is_none(), "no library yet");
    menus::invoke(&mut app, "library.add", e.params.clone());
    let current = app.session.libraries.current().expect("a library is made").to_string();
    let names = |app: &VectorcraftApp, id: &str| app.session.libraries.get(id).unwrap().texts.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&app, &current), ["Sale"]);

    let brand = app.run("library.create", json!({"name": "Brand"})).unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(app.session.libraries.current(), Some(brand.as_str()));
    app.run("select.set", json!({"ids": [price]})).unwrap();
    menus::invoke(&mut app, "library.add", e.params.clone());
    assert_eq!(names(&app, &brand), ["Price"], "the current library takes it");
    assert_eq!(names(&app, &current), ["Sale"], "the other library keeps its items");

    app.run("select.set", json!({"ids": [sale, price]})).unwrap();
    let e = add(&app).expect("Add to Library on two type objects");
    let said = app.run("library.add", e.params.clone()).expect_err("two texts are not one item");
    menus::invoke(&mut app, "library.add", e.params);
    assert_eq!(app.ui.status, said, "the status bar shows the command's message");
    assert_eq!(names(&app, &brand), ["Price"]);
}

/// Selected type has Bullets and Numbering › Apply Numbers in the context menu and the Type menu,
/// after Apply Bullets, which makes its paragraphs a numbered list; other art has no such item.
#[test]
fn selected_type_has_apply_numbers() {
    let mut app = app();
    let r = rect(&mut app, 0.0, 0.0);
    app.run("select.set", json!({"ids": [r.0]})).unwrap();
    let numbers = |app: &VectorcraftApp| menus::context_entries(app).into_iter().position(|e| e.command.as_deref() == Some("type.applyNumbers"));
    assert!(numbers(&app).is_none(), "a rectangle has no paragraphs");
    let t = NodeId(app.run("text.create", json!({"x": 10, "y": 200, "text": "Item"})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [t.0]})).unwrap();
    let entries = menus::context_entries(&app);
    let at = numbers(&app).expect("Apply Numbers");
    let e = &entries[at];
    assert_eq!((e.path.as_slice(), e.label.as_str(), e.enabled), (&["Bullets and Numbering".to_string()][..], "Apply Numbers", true));
    assert_eq!(entries.get(at.wrapping_sub(1)).and_then(|e| e.command.as_deref()), Some("type.applyBullets"));
    let typed = menus::menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some("type.applyNumbers")).expect("in the Type menu");
    assert_eq!(typed.path, ["Type", "Bullets and Numbering"]);
    menus::invoke(&mut app, "type.applyNumbers", json!({}));
    let Some(NodeKind::Text(text)) = app.session.active().unwrap().doc.node(t).map(|n| &n.kind) else { panic!("text") };
    assert_eq!(text.para_at(0).list.and_then(|l| l.number), Some(vectorcraft_doc::text::NumberStyle::Arabic));
}

#[test]
fn create_outlines_is_offered_for_a_selected_group_with_nested_text() {
    let mut app = app();
    let a = rect(&mut app, 20.0, 20.0);
    let b = rect(&mut app, 150.0, 20.0);
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    let paths = app.session.active().unwrap().selection.objects[0];
    assert!(!has(&app, "Create Outlines"), "a group of paths has no text to outline");

    let text = app.run("text.create", json!({"x": 180, "y": 175, "text": "Nested"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [paths.0, text]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    let inner = app.session.active().unwrap().selection.objects[0];
    let c = rect(&mut app, 280.0, 20.0);
    app.run("select.set", json!({"ids": [inner.0, c.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    assert!(has(&app, "Create Outlines"), "the selected outer group contains text");
}
