use egui::accesskit::Node;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::{Found, show};
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

include!("../../tests/support/panels/retype/tests.rs");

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
