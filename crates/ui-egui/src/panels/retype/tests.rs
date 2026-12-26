use egui::accesskit::Node;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

use super::{Found, ID, Size, show};
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

const SCREEN: egui::Rect = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(600.0, 900.0));

fn app() -> VectorcraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    app
}

/// Point text, outlined: the id of the outlines' group.
fn outlined(app: &mut VectorcraftApp, p: Value) -> u64 {
    let id = app.session.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.session.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap()
}

fn select(app: &mut VectorcraftApp, ids: &[u64]) {
    app.session.execute("select.set", &json!({ "ids": ids })).unwrap();
}

/// One frame of `draw` with screen-reader nodes on → the nodes.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>, draw: fn(&mut VectorcraftApp, &mut egui::Ui)) -> Vec<Node> {
    let mut out = ctx.run_ui(egui::RawInput { events, screen_rect: Some(SCREEN), ..Default::default() }, |ui| draw(app, ui));
    out.textures_delta.clear();
    out.platform_output.accesskit_update.map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
}

fn center(nodes: &[Node], name: &str) -> Option<egui::Pos2> {
    let b = nodes.iter().find(|n| n.label().is_some_and(|l| l == name))?.bounds()?;
    Some(egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
}

/// Click the node labeled `name` in the panel.
fn click(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str) {
    frame(app, ctx, vec![], show);
    let at = center(&frame(app, ctx, vec![], show), name).unwrap_or_else(|| panic!("{name} is drawn"));
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(app, ctx, vec![egui::Event::PointerMoved(at), press(true)], show);
    frame(app, ctx, vec![press(false)], show);
}

fn context() -> egui::Context {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    ctx
}

fn families(list: &Value) -> Vec<(String, String)> {
    list["fonts"].as_array().unwrap().iter().map(|f| (f["family"].as_str().unwrap().to_string(), f["style"].as_str().unwrap().to_string())).collect()
}

#[test]
fn matching_font_stars_share_favorites_and_filter_the_results() {
    let mut app = app();
    let live =
        app.session.execute("text.create", &json!({"x": 20, "y": 40, "text": "Live type", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[live]);
    assert!(super::live_text_selected(&app), "the star could otherwise apply a font to selected type");
    app.ui.retype.searched = true;
    app.ui.retype.fonts = vec![
        Found { family: "Inter".into(), style: "Regular".into(), matched: 4 },
        Found { family: "Source Sans 3".into(), style: "Regular".into(), matched: 3 },
    ];
    let ctx = context();
    frame(&mut app, &ctx, vec![], show);
    let nodes = frame(&mut app, &ctx, vec![], show);
    let row = center(&nodes, "Inter Regular").expect("matching Inter row");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(row)], show);
    let before = app.session.active().unwrap().doc.clone();
    click(&mut app, &ctx, "Add to Favorites: Inter");
    assert_eq!(crate::font_menu::picker_settings(&app).favorites, ["Inter"]);
    assert_eq!(app.session.active().unwrap().doc, before, "marking a favorite does not apply the font");
    click(&mut app, &ctx, "Show Favorites");
    let nodes = frame(&mut app, &ctx, vec![], show);
    assert!(center(&nodes, "Inter Regular").is_some());
    assert!(center(&nodes, "Source Sans 3 Regular").is_none());
    click(&mut app, &ctx, "Remove from Favorites: Inter");
    assert!(crate::font_menu::picker_settings(&app).favorites.is_empty());
    click(&mut app, &ctx, "Show Favorites");
    let nodes = frame(&mut app, &ctx, vec![], show);
    assert!(center(&nodes, "Inter Regular").is_some());
    assert!(center(&nodes, "Source Sans 3 Regular").is_some());
    assert_eq!(app.ui.retype.fonts.len(), 2, "filtering keeps the result list");
    assert_eq!(app.session.active().unwrap().doc, before, "favorite changes do not modify the selected type");
}

#[test]
fn find_lists_the_matching_fonts_and_shows_the_panel() {
    let mut app = app();
    let g = outlined(&mut app, json!({"x": 40, "y": 100, "text": "Find me", "size": 30, "font": "Source Sans 3", "style": "Bold"}));
    select(&mut app, &[g]);
    let before = app.session.active().unwrap().doc.clone();
    let r = app.run("retype.find", json!({})).unwrap();
    assert_eq!(r["searched"], json!(true), "{r}");
    assert_eq!(r["shapes"], json!(6));
    // The panel reads the app's shared font database, where other tests load renamed copies of the
    // bundled fonts; a copy ties with its original, so the font is checked among the first rank.
    let fonts = r["fonts"].as_array().unwrap();
    let top = fonts.first().map(|f| f["matched"].clone());
    assert!(fonts.iter().any(|f| f["family"] == json!("Source Sans 3") && f["style"] == json!("Bold") && Some(f["matched"].clone()) == top), "{r}");
    assert!(families(&r).len() <= 10, "ten at first: {r}");
    assert!(crate::panel_docking::showing(&app.ui, ID), "the panel shows");
    assert!(app.session.active().unwrap().doc == before, "the document does not change");
    assert_eq!(app.run("retype.list", json!({})).unwrap(), r);
}

#[test]
fn more_adds_fonts_until_none_is_left() {
    let mut app = app();
    let g = outlined(&mut app, json!({"x": 40, "y": 100, "text": "More", "size": 30}));
    select(&mut app, &[g]);
    // The installed fonts are left out, so the searches compare the same fonts.
    let first = app.run("retype.find", json!({"installed": false})).unwrap();
    // How many fonts match depends on the fonts loaded: ask until none is left.
    let mut last = first.clone();
    for _ in 0..20 {
        if last["more"] == json!(false) {
            break;
        }
        let next = app.run("retype.find", json!({"more": true})).unwrap();
        let added = families(&next).len() - families(&last).len();
        assert!((1..=5).contains(&added), "{added} added: {next}");
        last = next;
    }
    assert_eq!(last["more"], json!(false), "{last}");
    assert_eq!(app.run("retype.find", json!({"more": true})).unwrap(), last, "nothing is left to add");
    // A null more is omitted: a new search lists the first ten again. A font added to the list
    // tells the new search apart from adding more when ten or fewer fonts match.
    app.ui.retype.fonts.push(super::Found { family: "Not Found".into(), style: "Regular".into(), matched: 0 });
    assert_eq!(app.run("retype.find", json!({"more": null, "installed": false})).unwrap(), first);
    // Before any search, more is a first search.
    app.run("retype.reset", json!({})).unwrap();
    assert_eq!(app.run("retype.find", json!({"more": true, "installed": false})).unwrap(), first);
    // A bad installed is the command's error, and leaves the list as it was.
    for p in [json!({"installed": 1}), json!({"more": true, "installed": "yes"})] {
        let e = app.run("retype.find", p.clone()).unwrap_err();
        assert!(e.contains("`installed` must be true, false or null"), "{p}: {e}");
        assert_eq!(app.run("retype.list", json!({})).unwrap(), first, "{p}");
    }
    assert!(app.run("retype.find", json!({"more": "yes"})).is_err());
}

#[test]
fn more_shows_the_next_five_the_search_found_whatever_is_selected_now() {
    let mut app = app();
    let font = |i: usize| super::Found { family: format!("Family {i}"), style: "Regular".into(), matched: 1 };
    app.ui.retype.searched = true;
    app.ui.retype.fonts = (0..10).map(font).collect();
    app.ui.retype.rest = (10..17).map(font).collect();
    // Live type is selected to take a listed font: it holds no shape to compare.
    let t = app.session.execute("text.create", &json!({"x": 10, "y": 300, "text": "live"})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[t]);
    let r = app.run("retype.find", json!({"more": true})).unwrap();
    assert_eq!(families(&r).len(), 15, "{r}");
    assert_eq!(families(&r)[10].0, "Family 10");
    assert_eq!(r["more"], json!(true), "two are left");
    let r = app.run("retype.find", json!({"more": true})).unwrap();
    assert_eq!(families(&r).len(), 17, "{r}");
    assert_eq!(r["more"], json!(false));
    assert_eq!(app.run("retype.find", json!({"more": true})).unwrap(), r, "nothing is left to add");
}

#[test]
fn a_failed_search_leaves_the_list_as_it_was() {
    let mut app = app();
    let g = outlined(&mut app, json!({"x": 40, "y": 100, "text": "Kept", "size": 30}));
    select(&mut app, &[g]);
    let listed = app.run("retype.find", json!({})).unwrap();
    let t = app.session.execute("text.create", &json!({"x": 10, "y": 300, "text": "live"})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[t]);
    assert!(app.run("retype.find", json!({})).is_err(), "live type alone holds no shape");
    assert_eq!(app.run("retype.list", json!({})).unwrap(), listed);
}

#[test]
fn typing_updates_the_preview_without_enter_and_escape_keeps_it() {
    let mut panel = Panel::new(app(), show);
    let label = "Type your text to preview";
    panel.click(label);
    assert!(panel.focused(label));
    panel.type_text("Preview");
    assert_eq!(panel.app().run("retype.list", json!({})).unwrap()["text"], "Preview");
    panel.type_text(" sample");
    assert_eq!(panel.app().run("retype.list", json!({})).unwrap()["text"], "Preview sample");

    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!panel.focused(label));
    assert_eq!(panel.value(label).as_deref(), Some("Preview sample"));
    assert_eq!(panel.app().run("retype.list", json!({})).unwrap()["text"], "Preview sample");
}

#[test]
fn preview_sets_the_size_and_text_and_reset_keeps_them() {
    let mut app = app();
    let r = app.run("retype.preview", json!({"size": "large", "text": "Hamburg"})).unwrap();
    assert_eq!((r["size"].clone(), r["text"].clone()), (json!("large"), json!("Hamburg")));
    assert_eq!(app.ui.retype.size, Size::Large);
    for bad in [json!({"size": "huge"}), json!({"size": 2}), json!({"text": 5}), json!({"text": "x".repeat(101)})] {
        assert!(app.run("retype.preview", bad.clone()).is_err(), "{bad}");
    }
    assert_eq!(app.ui.retype.size, Size::Large, "a bad value changes nothing");
    assert_eq!(app.ui.retype.text, "Hamburg");
    let g = outlined(&mut app, json!({"x": 40, "y": 100, "text": "R", "size": 30}));
    select(&mut app, &[g]);
    app.run("retype.find", json!({})).unwrap();
    let r = app.run("retype.reset", json!({})).unwrap();
    let similar = json!({
        "searching": false, "truncated": false, "fonts": [], "downloadAccess": "", "downloading": false, "downloadProgress": null, "error": null
    });
    assert_eq!(
        r,
        json!({
            "searched": false, "fonts": [], "shapes": 0, "more": false, "truncated": false, "script": "all", "size": "large", "text": "Hamburg",
            "similar": similar
        })
    );
}

#[test]
fn the_script_menu_limits_the_next_search_and_reset_keeps_it() {
    use craft::ui::contract::Role;

    let mut app = app();
    let g = outlined(&mut app, json!({"x": 40, "y": 100, "text": "Script", "size": 30, "font": "Source Sans 3", "style": "Regular"}));
    select(&mut app, &[g]);
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(400.0, 900.0));
    let found = |panel: &mut Panel| panel.app().run("retype.find", json!({"installed": false})).unwrap();
    let all = found(&mut panel);
    assert_eq!(all["script"], json!("all"), "{all}");
    assert!(!families(&all).is_empty(), "{all}");

    // Down from All Scripts to Roman, then to Japanese. The list stays until the next search.
    let pick = |panel: &mut Panel| {
        panel.click_role("Script:", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        panel.app().run("retype.list", json!({})).unwrap()
    };
    let list = pick(&mut panel);
    assert_eq!(list["script"], json!("roman"), "{list}");
    assert_eq!(families(&list), families(&all));
    assert!(!families(&found(&mut panel)).is_empty(), "the letters are Latin");
    let list = pick(&mut panel);
    assert_eq!(list["script"], json!("japanese"), "{list}");
    assert_eq!(super::search_params(&panel.app(), &json!({"installed": false}))["script"], json!("japanese"));
    // The bundled fonts have no kana. Other tests may load fonts that do, so the Latin ones are looked for.
    let japanese = found(&mut panel);
    assert_eq!(japanese["searched"], json!(true), "{japanese}");
    assert!(!families(&japanese).iter().any(|f| f.0 == "Source Sans 3"), "{japanese}");

    assert_eq!(panel.app().run("retype.reset", json!({})).unwrap()["script"], json!("japanese"));
    for bad in [json!({}), json!({"script": null}), json!({"script": "latin"}), json!({"script": 1})] {
        let e = panel.app().run("retype.setScript", bad.clone()).unwrap_err();
        assert!(e.contains("`script` must be all, roman or japanese"), "{bad}: {e}");
        assert_eq!(panel.app().ui.retype.script, super::Script::Japanese, "{bad} changes nothing");
    }
    assert_eq!(panel.app().run("retype.setScript", json!({"script": "all"})).unwrap()["script"], json!("all"));
}

#[test]
fn a_search_that_left_out_shapes_says_so() {
    let mut app = app();
    let top = outlined(&mut app, json!({"x": 40, "y": 100, "text": "A", "size": 40}));
    // B, nested deeper than Retype looks.
    let mut deep = outlined(&mut app, json!({"x": 40, "y": 200, "text": "B", "size": 40}));
    for _ in 0..20 {
        select(&mut app, &[deep]);
        deep = app.session.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    }
    select(&mut app, &[top, deep]);
    let r = app.run("retype.find", json!({})).unwrap();
    assert_eq!((r["shapes"].clone(), r["truncated"].clone()), (json!(1), json!(true)), "{r}");
    assert_eq!(app.run("retype.list", json!({})).unwrap()["truncated"], json!(true), "the list says so");
    // A search that left nothing out, and a reset, clear it.
    select(&mut app, &[top]);
    assert_eq!(app.run("retype.find", json!({})).unwrap()["truncated"], json!(false));
    select(&mut app, &[top, deep]);
    app.run("retype.find", json!({})).unwrap();
    assert_eq!(app.run("retype.reset", json!({})).unwrap()["truncated"], json!(false));
}

#[test]
fn choosing_a_listed_font_sets_it_on_the_selected_live_text() {
    let mut app = app();
    let g = outlined(&mut app, json!({"x": 40, "y": 100, "text": "Serif", "size": 30, "font": "Source Serif 4", "style": "Regular"}));
    select(&mut app, &[g]);
    app.run("retype.find", json!({})).unwrap();
    let t = app.session.execute("text.create", &json!({"x": 10, "y": 300, "text": "live", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[t]);
    let ctx = context();
    click(&mut app, &ctx, "Source Serif 4 Regular");
    let doc = &app.session.active().unwrap().doc;
    let NodeKind::Text(text) = &doc.node(NodeId(t)).unwrap().kind else { panic!("text") };
    assert_eq!(text.first_style().font_family, "Source Serif 4");
    // Live type inside a selected group takes the font too, as with the font menus.
    let inner =
        app.session.execute("text.create", &json!({"x": 10, "y": 350, "text": "grouped", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[inner]);
    let group = app.session.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[group]);
    click(&mut app, &ctx, "Source Serif 4 Regular");
    let doc = &app.session.active().unwrap().doc;
    let NodeKind::Text(text) = &doc.node(NodeId(inner)).unwrap().kind else { panic!("text") };
    assert_eq!(text.first_style().font_family, "Source Serif 4");
    // With no live text selected the rows choose nothing.
    select(&mut app, &[g]);
    let before = app.session.active().unwrap().doc.clone();
    click(&mut app, &ctx, "Source Serif 4 Regular");
    assert!(app.session.active().unwrap().doc == before);
}

/// Live text in Source Sans 3, selected, and a list of two fonts → the app and the text's id.
fn listed_with_live_text() -> (VectorcraftApp, u64) {
    let mut app = app();
    let font = |family: &str, style: &str| super::Found { family: family.into(), style: style.into(), matched: 1 };
    app.ui.retype.searched = true;
    app.ui.retype.fonts = vec![font("Source Sans 3", "Bold"), font("Source Serif 4", "Regular")];
    let t = app.session.execute("text.create", &json!({"x": 10, "y": 300, "text": "live", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[t]);
    (app, t)
}

fn family_of(app: &VectorcraftApp, id: u64) -> String {
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text") };
    text.first_style().font_family.clone()
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

const SERIF: &str = "Source Serif 4 Regular";
const SANS: &str = "Source Sans 3 Bold";

#[test]
fn a_fonts_menu_selects_its_row_without_setting_the_font() {
    use craft::ui::contract::Role;

    let (app, t) = listed_with_live_text();
    let mut panel = Panel::new(app, show);
    let undo = undo_len(&panel.app());
    panel.secondary_click(SERIF);
    assert!(panel.menu_item_enabled("Apply Font"), "live text is selected");
    assert_eq!(family_of(&panel.app(), t), "Source Sans 3", "the secondary click sets no font");
    assert_eq!(undo_len(&panel.app()), undo);
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    panel.frame();
    assert!(!panel.shows_role("Apply Font", Role::MENU_ITEM));
    assert!(panel.selected(SERIF), "the row the menu opened on is selected");
    assert!(!panel.selected(SANS));
    assert_eq!(family_of(&panel.app(), t), "Source Sans 3");
}

#[test]
fn apply_font_sets_the_rows_font_on_the_live_text_in_one_undo_step() {
    let (app, t) = listed_with_live_text();
    let mut panel = Panel::new(app, show);
    let undo = undo_len(&panel.app());
    // A menu opened on another row first, then closed: the menu acts on the row it opened on last.
    panel.secondary_click(SANS);
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    panel.secondary_click(SERIF);
    panel.click_menu_item("Apply Font");
    assert_eq!(family_of(&panel.app(), t), "Source Serif 4", "the font of the row the menu opened on");
    assert_eq!(undo_len(&panel.app()), undo + 1);
}

#[test]
fn apply_font_is_off_without_live_text() {
    let (mut app, t) = listed_with_live_text();
    select(&mut app, &[]);
    let mut panel = Panel::new(app, show);
    panel.secondary_click(SERIF);
    assert!(!panel.menu_item_enabled("Apply Font"));
    assert!(panel.menu_item_enabled("Reset Retype Panel"), "the panel's own items stay on");
    assert_eq!(family_of(&panel.app(), t), "Source Sans 3", "text that is not selected keeps its font");
}

#[test]
fn the_fonts_menu_sets_the_sample_size_and_resets_the_panel() {
    use craft::behavior::Mixed;
    use craft::ui::contract::Role;

    let (app, _) = listed_with_live_text();
    let mut panel = Panel::new(app, show);
    let before = panel.app().ui.retype.size;
    let (other, label) = if before == Size::Large { (Size::Small, "Small") } else { (Size::Large, "Large") };
    panel.secondary_click(SERIF);
    panel.click_role(label, Role::MENU_ITEM_CHECK_BOX);
    assert_eq!(panel.app().ui.retype.size, other, "the size changed to the one chosen");
    panel.secondary_click(SERIF);
    assert_eq!(panel.toggled(label), Some(Mixed::Same(true)), "the size chosen is checked");
    panel.click_menu_item("Reset Retype Panel");
    assert!(!panel.app().ui.retype.searched, "the list is cleared");
    assert_eq!(panel.app().ui.retype.size, other, "the size stays");
}

#[test]
fn keyboard_opens_the_fonts_menu_and_escape_returns_focus() {
    use craft::ui::contract::Role;

    let (app, t) = listed_with_live_text();
    let mut panel = Panel::new(app, show);
    panel.focus(SERIF);
    panel.key(egui::Key::F10, egui::Modifiers::SHIFT);
    panel.frame();
    assert!(panel.menu_item_enabled("Apply Font"));
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    panel.frame();
    assert!(!panel.shows_role("Apply Font", Role::MENU_ITEM));
    assert!(panel.focused(SERIF));
    assert_eq!(family_of(&panel.app(), t), "Source Sans 3", "opening and closing the menu sets no font");
}

#[test]
fn the_fonts_menu_closes_when_the_list_or_the_document_changes() {
    use craft::ui::contract::Role;

    let (app, _) = listed_with_live_text();
    let mut panel = Panel::new(app, show);
    panel.secondary_click(SERIF);
    assert!(panel.shows_role("Apply Font", Role::MENU_ITEM));
    // Another search puts another font in the row's place.
    panel.app().ui.retype.fonts.reverse();
    panel.frame();
    assert!(!panel.shows_role("Apply Font", Role::MENU_ITEM));
    panel.secondary_click(SERIF);
    assert!(panel.shows_role("Apply Font", Role::MENU_ITEM));
    panel.app().run("file.new", json!({"width": 300, "height": 200})).unwrap();
    panel.frame();
    assert!(!panel.shows_role("Apply Font", Role::MENU_ITEM));
}
