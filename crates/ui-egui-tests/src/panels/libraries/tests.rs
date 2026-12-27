use craft::ui::list::ThumbTarget;
use egui::Modifiers;
use serde_json::json;
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel as Harness;
use crate::tests::picks::{answer_dialog, open_dialogs, poll, scripted};

include!("../../../../ui-egui/src/tests/support/panels/libraries/tests.rs");

/// The search field filters items by name, ignoring case; groups show after the ungrouped
/// items, and a search nothing matches says so (#926).
#[test]
fn the_panel_searches_and_shows_groups() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    for (name, color) in [("Ocean Blue", "#0044aa"), ("Sun Yellow", "#ffcc00")] {
        app.run("library.add", json!({"kind": "fillColor", "color": color, "name": name})).unwrap();
    }
    let t = app.run("text.create", json!({"x": 10, "y": 80, "text": "Type"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [t]})).unwrap();
    app.run("library.add", json!({"kind": "charStyle", "name": "Headline"})).unwrap();
    app.run("library.createGroup", json!({"name": "Warm", "items": [{"kind": "fillColor", "item": "Sun Yellow"}]})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    assert!(panel.shows("Headline") && panel.shows("Warm"));
    assert!(panel.rect("Headline").top() < panel.rect("Warm").top(), "groups come after the ungrouped items");
    // "BLUE" finds the blue swatch only: the style and the group without a match are hidden.
    panel.type_into("Search", "BLUE");
    assert!(panel.shows("Ocean Blue") && !panel.shows("Headline") && !panel.shows("Warm"));
    panel.type_into("Search", "yellow");
    assert!(panel.shows("Warm") && !panel.shows("Headline"));
    panel.type_into("Search", "zzz");
    assert!(panel.shows("No results"));
}

#[test]
fn cmyk_library_items_show_ink_values_and_apply_the_stored_color() {
    let mut app = app();
    app.run("file.new", json!({"colorMode": "cmyk"})).unwrap();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    // Original synthetic swatch values from the stock replay. An unnamed drop is keyed by its values.
    let paint = json!({"c": 18, "m": 72, "y": 27, "k": 11});
    let added = app.run("library.add", json!({"kind": "fillColor", "color": paint})).unwrap();
    let key = added["name"].as_str().unwrap();
    app.run("library.add", json!({"kind": "fillColor", "name": "Print Pink", "color": {"c": 24, "m": 64, "y": 20, "k": 9}})).unwrap();
    app.run("library.add", json!({"kind": "fillColor", "name": "Ocean Blue", "color": "#0044aa"})).unwrap();
    let id = art(&mut app, 10.0, None)[0];
    let fill = |panel: &Harness| panel.app().session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint().color();
    let mut panel = Harness::new(app, show);
    panel.frame();

    let ink_values = "C 18% M 72% Y 27% K 11%";
    let tip = format!("{key}, {ink_values}");
    assert!(panel.shows(&tip), "the tile's accessible name includes the stored ink values");
    assert!(panel.painted(&tip).is_empty(), "the tooltip is absent before hovering");
    panel.hover(&tip);
    panel.advance(2.0);
    panel.frame();
    panel.frame();
    assert!(!panel.painted(&tip).is_empty(), "the actual tooltip shows the CMYK components");
    assert!(panel.shows("Print Pink, C 24% M 64% Y 20% K 9%"));
    assert!(panel.shows("Ocean Blue"), "RGB tile keeps its name");

    let cmyk = Color::cmyk(0.18, 0.72, 0.27, 0.11);
    assert_ne!(fill(&panel), Some(cmyk));
    panel.frame_with(vec![egui::Event::PointerGone]);
    panel.frame();
    panel.click(&tip);
    assert_eq!(fill(&panel), Some(cmyk), "the tile still applies the exact stored CMYK color");
    let library = panel.app().run("library.get", json!({})).unwrap();
    assert_eq!(library["colors"][0]["name"], key, "the displayed values do not replace the item key");

    panel.app().ui.libraries_list_view = true;
    panel.frame();
    assert!(!panel.painted(ink_values).is_empty(), "list paints the original ink values");
    assert!(panel.description(key).is_some_and(|text| text.contains(ink_values)), "the list reads the ink values with the name");
    assert!(panel.description("Print Pink").is_some_and(|text| text.contains("C 24% M 64% Y 20% K 9%")));
    assert!(panel.description("Ocean Blue").is_some_and(|text| text.contains("#0044aa")));
}

/// A color theme shows under Color Themes in both views. Its menu and a double click add it to the
/// document's swatches as a color group, a click does not, and without a document the menu's row is
/// disabled. Rename… and Delete act on the library's theme.
#[test]
fn a_color_theme_is_added_to_the_swatches() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    app.run("swatch.newGroup", json!({"name": "Duo", "colors": ["#112233", "#445566"]})).unwrap();
    app.run("library.add", json!({"kind": "colorTheme", "colorGroup": "Duo"})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    let added = |panel: &Harness| {
        let app = panel.app();
        let groups = &app.session.active().unwrap().doc.swatch_groups;
        groups.iter().filter(|g| g.name.starts_with("Duo")).map(|g| (g.name.clone(), g.swatches.len())).collect::<Vec<_>>()
    };
    // A tile is named with its colors.
    let tile = "Duo, R=17 G=34 B=51, R=68 G=85 B=102";
    assert!(panel.shows("Color Themes") && panel.shows(tile));
    panel.click(tile);
    assert!(added(&panel).is_empty(), "a click adds nothing");
    // Away from the click's time, so the next click does not count as its second.
    panel.advance(2.0);
    panel.secondary_click(tile);
    let undo = panel.app().session.active().unwrap().history.undo.len();
    panel.click("Add to Swatches");
    assert_eq!(added(&panel), [("Duo".to_string(), 2)]);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
    for list in [false, true] {
        panel.app().ui.libraries_list_view = list;
        panel.advance(2.0);
        panel.frame();
        let before = added(&panel).len();
        if list {
            panel.click_part("Duo", ThumbTarget::First.part(), Modifiers::NONE);
            assert_eq!(added(&panel).len(), before, "a click on the row's picture adds nothing");
            panel.advance(2.0);
        }
        panel.double_click(if list { "Duo" } else { tile });
        assert_eq!(added(&panel).len(), before + 1, "a double click adds it, list view {list}");
    }
    panel.advance(2.0);
    panel.secondary_click("Duo");
    panel.click("Rename…");
    let (id, name) = last_dialog(&panel.app());
    assert_eq!(name, json!("Duo"));
    answer_dialog(&mut panel.app(), id, &[("name", json!("Pair"))], true);
    for _ in 0..2 {
        panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
    }
    assert!(panel.app().session.active().is_none());
    panel.frame();
    panel.secondary_click("Pair");
    assert!(panel.shows("Add to Swatches") && !panel.enabled("Add to Swatches"), "no document to add to");
    panel.click("Delete");
    assert!(panel.app().session.libraries.all()[0].1.color_themes.is_empty());
}

/// The characters and the first character's size of each type object in the document.
fn type_objects(panel: &Harness) -> Vec<(String, f64)> {
    let app = panel.app();
    let mut found = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found.push((t.plain_text(), t.runs[0].style.size));
        }
    });
    found
}

/// Add Content adds the selected type as text, shown under Text in both views. Its menu places a
/// copy, or the text without its styles, or puts it into the type the Type tool edits, a row that is
/// disabled otherwise. A click places nothing. Rename… and Delete act on the library's item.
#[test]
fn a_text_item_is_added_and_placed_from_the_panel() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let id = sale(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel.click("Add Content");
    panel.click_menu_item("Text");
    assert!(panel.shows("Text") && panel.shows("Sale"));
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    panel.frame();

    let styled = ("Sale".to_string(), 31.0);
    let plain = ("Sale".to_string(), vectorcraft_doc::CharStyle::default().size);
    assert_ne!(styled, plain);
    panel.click("Sale");
    assert!(type_objects(&panel).is_empty(), "a click places nothing");
    panel.advance(2.0);
    panel.secondary_click("Sale");
    assert!(!panel.menu_item_enabled("Place Inline"), "no type is being edited");
    panel.click_menu_item("Place Copy");
    assert_eq!(type_objects(&panel), std::slice::from_ref(&styled));
    panel.advance(2.0);
    panel.secondary_click("Sale");
    panel.click_menu_item("Place Without Styles");
    assert_eq!(type_objects(&panel), [styled, plain]);

    let into = panel.app().run("text.create", json!({"x": 10, "y": 50, "text": "Big "})).unwrap()["id"].as_u64().unwrap();
    {
        let mut app = panel.app();
        app.run("select.set", json!({"ids": [into]})).unwrap();
        app.session.select_tool("type", vectorcraft_engine::ViewInfo::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": into, "anchor": 4, "caret": 4}));
    }
    panel.advance(2.0);
    panel.frame();
    panel.secondary_click("Sale");
    assert!(panel.menu_item_enabled("Place Inline"));
    panel.click_menu_item("Place Inline");
    assert!(type_objects(&panel).iter().any(|(text, _)| text == "Big Sale"), "{:?}", type_objects(&panel));

    panel.advance(2.0);
    panel.secondary_click("Sale");
    panel.click_menu_item("Rename…");
    let (dialog, name) = last_dialog(&panel.app());
    assert_eq!(name, json!("Sale"));
    answer_dialog(&mut panel.app(), dialog, &[("name", json!("Offer"))], true);
    panel.frame();
    panel.secondary_click("Offer");
    panel.click_menu_item("Delete");
    assert!(panel.app().session.libraries.all()[0].1.texts.is_empty());
}

/// Text in the Add Content menu says in the status bar that the item lacks its object's URL.
#[test]
fn adding_type_with_a_url_from_the_panel_says_what_the_item_lacks() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let id = sale(&mut app);
    app.run("attributes.set", json!({"ids": [id.0], "url": "https://example.com/"})).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel.click("Add Content");
    panel.click_menu_item("Text");
    assert_eq!(panel.app().session.libraries.all()[0].1.texts.len(), 1);
    let said = "The text item does not keep its object's attributes (such as a URL or note). Add it as a graphic to keep its look and settings.";
    assert_eq!(panel.app().ui.status, said);
}

/// The panel with library `Brand` holding text item `Sale`, over a new document without type.
fn with_sale() -> Harness {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let id = sale(&mut app);
    app.run("library.add", json!({"kind": "text", "ids": [id.0]})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel
}

/// A double click opens a text item as a document of its own in both views, placing nothing. File ›
/// Save there puts the text back into the library without asking for a file.
#[test]
fn a_double_click_edits_a_text_item_and_save_puts_it_back() {
    for list in [false, true] {
        let mut panel = with_sale();
        panel.app().ui.libraries_list_view = list;
        panel.frame();
        let open = panel.app().session.documents().len();
        panel.double_click("Sale");
        assert_eq!(panel.app().session.documents().len(), open + 1, "list view {list}");
        assert_eq!(front(&panel), ("Sale".to_string(), 1), "the item's own document is in front");
        assert_eq!(type_objects(&panel), [("Sale".to_string(), 31.0)]);

        let id = panel.app().session.active().unwrap().doc.layers[0].children().unwrap()[0].id.0;
        panel.app().run("text.setText", json!({"id": id, "text": "Offer"})).unwrap();
        let picker = scripted(&mut panel.app());
        let r = panel.app().run("file.save", json!({})).unwrap();
        assert_eq!(r["kind"], "text", "{r}");
        assert!(picker.requests().is_empty(), "no save panel");
        assert_eq!(panel.app().ui.status, "Saved Sale to its library");
        assert!(!panel.app().session.active().unwrap().is_dirty());

        // The item placed again has the new text.
        panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
        panel.advance(2.0);
        panel.frame();
        panel.secondary_click("Sale");
        panel.click_menu_item("Place Copy");
        assert_eq!(type_objects(&panel), [("Offer".to_string(), 31.0)]);
    }
}

/// Edit in a text item's menu opens the item once: a second Edit brings its document to the front.
/// It needs no open document.
#[test]
fn a_text_items_menu_edits_it() {
    let mut panel = with_sale();
    let open = panel.app().session.documents().len();
    for _ in 0..2 {
        panel.advance(2.0);
        panel.secondary_click("Sale");
        panel.click_menu_item("Edit");
        assert_eq!(panel.app().session.documents().len(), open + 1);
        assert_eq!(front(&panel), ("Sale".to_string(), 1));
        panel.app().session.set_active(0);
        panel.frame();
    }

    while panel.app().session.active().is_some() {
        panel.app().session.execute("file.close", &json!({})).unwrap();
    }
    panel.advance(2.0);
    panel.frame();
    panel.secondary_click("Sale");
    assert!(!panel.menu_item_enabled("Place Copy") && panel.menu_item_enabled("Edit"));
    panel.click_menu_item("Edit");
    assert_eq!(panel.app().session.documents().len(), 1);
    assert_eq!(front(&panel), ("Sale".to_string(), 1));
}

/// Rename… in the menu of a graphic, a gradient, a pattern and a paragraph style opens the name
/// dialog with the item's name (a graphic's name, not its id), and OK renames that item alone.
#[test]
fn a_graphic_gradient_pattern_and_paragraph_style_rename_from_their_menu() {
    let mut app = app();
    let data = json!({
        "name": "Brand",
        "graphics": [{"id": "graphic-7", "name": "Logo", "width": 10.0, "height": 10.0, "data": ""}],
        "patterns": [{"name": "Checks", "pattern": "Checks", "data": ""}],
        "paraStyles": [{"name": "Body", "attrs": {}}],
    });
    app.run("library.import", json!({"data": data.to_string()})).unwrap();
    let glow = json!({"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]});
    app.run("swatch.new", json!({"name": "Glow", "gradient": glow})).unwrap();
    app.run("library.add", json!({"kind": "fillGradient", "swatch": "Glow"})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    let mut names = ["Glow", "Checks", "Body", "Logo"];
    for (i, new) in ["Dusk", "Tiles", "Text", "Mark"].into_iter().enumerate() {
        let old = std::mem::replace(&mut names[i], new);
        panel.secondary_click(old);
        panel.click("Rename…");
        let (id, name) = last_dialog(&panel.app());
        assert_eq!(name, json!(old), "the dialog opens with the item's name");
        answer_dialog(&mut panel.app(), id, &[("name", json!(new))], true);
        panel.frame();
        let app = panel.app();
        let lib = app.session.libraries.get("Brand").unwrap();
        assert_eq!(lib.items().map(|(.., name)| name).collect::<Vec<_>>(), names);
    }
    assert_eq!(panel.app().session.libraries.get("Brand").unwrap().graphics[0].id, "graphic-7");
}

/// A library longer than the panel scrolls: the wheel over the items brings the last one into view, in the list view
/// and in the thumbnail view, while the footer's New Group stays in view.
#[test]
fn a_long_library_scrolls_with_the_wheel() {
    for list in [false, true] {
        let mut app = app();
        app.run("library.create", json!({"name": "Brand"})).unwrap();
        for i in 0..400 {
            app.run("library.add", json!({"kind": "fillColor", "color": format!("#{:06x}", i * 0x9731), "name": format!("Swatch {i}")})).unwrap();
        }
        app.ui.libraries_list_view = list;
        let mut panel = Harness::new(app, show);
        panel.room(egui::vec2(300.0, 400.0));
        panel.frame();
        panel.frame();
        assert!(panel.in_view("Swatch 0"), "the first item shows (list view {list})");
        assert!(!panel.in_view("Swatch 399"), "the last item starts out of view (list view {list})");
        let at = panel.rect("Swatch 0").center();
        for _ in 0..40 {
            panel.scroll_at(at, -400.0);
        }
        panel.frame();
        assert!(panel.in_view("Swatch 399"), "the wheel scrolls the last item into view (list view {list})");
        assert!(!panel.in_view("Swatch 0"), "the first item scrolls out of view (list view {list})");
        assert!(panel.in_view("New Group"), "the footer stays in view (list view {list})");
    }
}

/// The panel on a library whose one graphic, Logo, is on the first document too.
fn with_logo() -> Harness {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    art(&mut app, 0.0, Some("Logo"));
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel
}

/// The title of the front document and how many objects its first layer holds.
fn front(panel: &Harness) -> (String, usize) {
    let app = panel.app();
    let st = app.session.active().unwrap();
    (st.title(), st.doc.layers[0].children().map_or(0, |c| c.len()))
}

/// The stored art of the library's graphic.
fn logo_data(panel: &Harness) -> String {
    panel.app().session.libraries.get("Brand").unwrap().graphics[0].data.clone()
}

#[test]
fn a_double_click_edits_a_graphic_and_save_puts_it_back() {
    let mut panel = with_logo();
    let before = logo_data(&panel);
    panel.double_click("Logo");
    assert_eq!(panel.app().session.documents().len(), 2);
    assert_eq!(front(&panel), ("Logo".to_string(), 1), "the graphic's own document is in front");
    let first = panel.app().session.documents()[0].doc.clone();
    assert_eq!(first.layers[0].children().unwrap().len(), 1, "nothing is placed in the other document");
    panel.app().run("shape.rectangle", json!({"x": 50, "y": 0, "width": 9, "height": 9})).unwrap();
    // File › Save writes the library: no file is asked for.
    let picker = scripted(&mut panel.app());
    let r = panel.app().run("file.save", json!({})).unwrap();
    assert_eq!(r["kind"], "graphic", "{r}");
    assert!(picker.requests().is_empty(), "no save panel");
    assert_ne!(logo_data(&panel), before);
    assert_eq!(panel.app().ui.status, "Saved Logo to its library");
    assert!(!panel.app().session.active().unwrap().is_dirty());
}

/// The panel's list view with the colors Red, Green and Blue, and the square a click on one fills.
fn color_rows() -> (Harness, NodeId) {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    for (name, color) in [("Red", "#ff0000"), ("Green", "#00ff00"), ("Blue", "#0000ff")] {
        app.run("library.add", json!({"kind": "fillColor", "color": color, "name": name})).unwrap();
    }
    let id = art(&mut app, 10.0, None)[0];
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.ui.libraries_list_view = true;
    let mut panel = Harness::new(app, show);
    panel.frame();
    (panel, id)
}

/// The fill of `id`, in hex.
fn fill_of(panel: &Harness, id: NodeId) -> Option<String> {
    panel.app().session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint().color().map(|c| c.to_hex())
}

/// The keys down at the press decide a click on a row's name and on its picture: one pressed with
/// Ctrl/Cmd or Shift only selects when the key goes up before the button, and a plain one uses the
/// item and selects it alone when the key goes down before the release.
#[test]
fn the_keys_at_the_press_decide_a_click() {
    use craft::ui::contract::Role;

    let selected = |panel: &Harness| ["Red", "Green", "Blue"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    for on_picture in [false, true] {
        let (mut panel, id) = color_rows();
        let before = fill_of(&panel, id);
        let at = |panel: &Harness, name: &str| {
            let picture = panel.part_rect_role(name, Role::LIST_ITEM, ThumbTarget::First.part()).expect("a row has a picture");
            if on_picture { picture.center() } else { panel.rect_role(name, Role::LIST_ITEM).center() }
        };
        for name in ["Red", "Blue"] {
            let row = at(&panel, name);
            panel.click_at_changing(row, Modifiers::COMMAND, Modifiers::NONE);
            panel.frame();
        }
        assert_eq!(selected(&panel), ["Red", "Blue"], "on the picture: {on_picture}");
        assert_eq!(fill_of(&panel, id), before, "none is used, on the picture: {on_picture}");
        let row = at(&panel, "Green");
        panel.click_at_changing(row, Modifiers::NONE, Modifiers::SHIFT);
        panel.frame();
        assert_eq!(selected(&panel), ["Green"], "on the picture: {on_picture}");
        assert_eq!(fill_of(&panel, id), Some("#00ff00".to_string()), "on the picture: {on_picture}");
    }
}

/// In the list view a click on a row's picture is a click on its row: with Ctrl/Cmd or Shift it
/// selects the item, without either it uses it.
#[test]
fn a_click_on_a_rows_picture_selects_or_uses_the_item() {
    let (mut panel, id) = color_rows();
    let selected = |panel: &Harness| ["Red", "Green", "Blue"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    let before = fill_of(&panel, id);
    panel.click_part("Red", ThumbTarget::First.part(), Modifiers::COMMAND);
    panel.click_part("Blue", ThumbTarget::First.part(), Modifiers::SHIFT);
    panel.frame();
    assert_eq!(selected(&panel), ["Red", "Green", "Blue"]);
    panel.click_part("Green", ThumbTarget::First.part(), Modifiers::COMMAND);
    panel.frame();
    assert_eq!(selected(&panel), ["Red", "Blue"]);
    panel.click_part("Blue", ThumbTarget::First.part(), Modifiers::COMMAND | Modifiers::SHIFT);
    panel.frame();
    assert_eq!(selected(&panel), ["Red", "Green", "Blue"], "the range from Green joins Red");
    assert_eq!(fill_of(&panel, id), before, "none is used");
    panel.click_part("Green", ThumbTarget::First.part(), Modifiers::NONE);
    panel.frame();
    assert_eq!(selected(&panel), ["Green"]);
    assert_eq!(fill_of(&panel, id), Some("#00ff00".to_string()));
}

/// Ctrl/Cmd+Shift adds a range to the picks and keeps its anchor, also when the range is the anchor
/// alone or the anchor was not selected: the next Shift-click selects from there.
#[test]
fn a_range_added_to_the_picks_keeps_its_anchor() {
    let selected = |panel: &Harness| ["Red", "Green", "Blue"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    // The Ctrl/Cmd clicks, the last of which leaves Green the anchor (selected, then not), the
    // Ctrl/Cmd+Shift click and what is selected after it.
    type Row<'a> = (&'a [&'a str], &'a str, &'a [&'a str]);
    let rows: [Row<'_>; 2] = [(&["Red", "Green"], "Green", &["Red", "Green"]), (&["Red", "Green", "Green"], "Blue", &["Red", "Green", "Blue"])];
    for (list, on_picture) in [(true, true), (true, false), (false, false)] {
        let case = format!("list: {list}, on the picture: {on_picture}");
        let click = |panel: &mut Harness, name: &str, mods: Modifiers| {
            if on_picture {
                panel.click_part(name, ThumbTarget::First.part(), mods);
            } else {
                panel.click_with(name, mods);
            }
            panel.frame();
        };
        for (toggled, to, added) in rows {
            let (mut panel, _) = color_rows();
            panel.app().ui.libraries_list_view = list;
            panel.frame();
            for name in toggled {
                click(&mut panel, name, Modifiers::COMMAND);
            }
            click(&mut panel, to, Modifiers::COMMAND | Modifiers::SHIFT);
            assert_eq!(selected(&panel), added, "{case}, to {to}");
            click(&mut panel, "Blue", Modifiers::SHIFT);
            assert_eq!(selected(&panel), ["Green", "Blue"], "{case}, to {to}");
        }
    }
}

/// An item that a second Ctrl/Cmd click takes out stays the anchor with nothing left selected: the
/// next Shift-click selects from there. An anchor that a search hides is given up: a Shift-click then
/// selects from the item clicked last and, when that was hidden too, on a row's picture from the
/// first item.
#[test]
fn a_range_starts_at_the_item_last_taken_out() {
    let selected = |panel: &Harness| ["Red", "Green", "Blue"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    // The list view, clicks on the pictures, what is searched for in between and what is selected.
    let cases: [(bool, bool, &str, &[&str]); 4] = [
        (true, true, "", &["Green", "Blue"]),
        (true, false, "", &["Green", "Blue"]),
        (false, false, "", &["Green", "Blue"]),
        (true, true, "blue", &["Red", "Green", "Blue"]),
    ];
    for (list, on_picture, search, want) in cases {
        let case = format!("list: {list}, on the picture: {on_picture}, search {search:?}");
        let (mut panel, _) = color_rows();
        panel.app().ui.libraries_list_view = list;
        panel.frame();
        let click = |panel: &mut Harness, name: &str, mods: Modifiers| {
            if on_picture {
                panel.click_part(name, ThumbTarget::First.part(), mods);
            } else {
                panel.click_with(name, mods);
            }
            panel.frame();
        };
        for _ in 0..2 {
            click(&mut panel, "Green", Modifiers::COMMAND);
        }
        assert!(selected(&panel).is_empty(), "{case}");
        for query in [search, ""] {
            panel.app().ui.library_search = query.to_string();
            panel.frame();
        }
        click(&mut panel, "Blue", Modifiers::SHIFT);
        assert_eq!(selected(&panel), want, "{case}");
    }
    // A search hides the anchor Blue and not Green, which was clicked last: a range starts at Green.
    for on_picture in [true, false] {
        let (mut panel, _) = color_rows();
        panel.click_with("Blue", Modifiers::COMMAND);
        panel.frame();
        panel.click_with("Green", Modifiers::SHIFT);
        panel.frame();
        for query in ["green", ""] {
            panel.app().ui.library_search = query.to_string();
            panel.frame();
        }
        assert_eq!(selected(&panel), ["Green"], "on the picture: {on_picture}");
        if on_picture {
            panel.click_part("Blue", ThumbTarget::First.part(), Modifiers::SHIFT);
        } else {
            panel.click_with("Blue", Modifiers::SHIFT);
        }
        panel.frame();
        assert_eq!(selected(&panel), ["Green", "Blue"], "on the picture: {on_picture}");
    }
}

#[test]
fn save_waits_for_the_open_save_panel_of_a_graphics_document() {
    let mut panel = with_logo();
    let before = logo_data(&panel);
    panel.double_click("Logo");
    panel.app().run("shape.rectangle", json!({"x": 50, "y": 0, "width": 9, "height": 9})).unwrap();
    let picker = scripted(&mut panel.app());
    let _ = panel.app().run("file.saveAs", json!({}));
    assert_eq!(picker.requests().len(), 1);
    // One save of a document runs at a time: Save neither writes the library nor opens a second panel.
    let busy = panel.app().run("file.save", json!({})).unwrap_err();
    assert_eq!(busy, craft::dialogs::save::SAVE_IN_PROGRESS.english);
    assert_eq!(logo_data(&panel), before);
    assert!(panel.app().session.active().unwrap().is_dirty());
    picker.cancel();
    let ctx = panel.app().ui_ctx().clone().expect("a window context");
    poll(&mut panel.app(), &ctx);
    panel.app().run("file.save", json!({})).unwrap();
    assert_ne!(logo_data(&panel), before);
    assert_eq!(picker.requests().len(), 1);
}

#[test]
fn a_graphics_menu_edits_or_places_it() {
    let mut panel = with_logo();
    panel.secondary_click("Logo");
    panel.click("Place");
    assert_eq!(panel.app().session.documents().len(), 1, "Place opens no document");
    assert_eq!(front(&panel).1, 2, "Place adds a copy to the document");
    panel.frame();
    panel.secondary_click("Logo");
    panel.click("Edit");
    assert_eq!(panel.app().session.documents().len(), 2);
    assert_eq!(front(&panel), ("Logo".to_string(), 1));
}
