//! The Retype panel's fonts to download, over a stand-in for the font store: nothing here makes a request.

use std::sync::Arc;

use craft::font_store::Error;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

use super::*;
use crate::font_downloads::{Store, tests::Fake};
use crate::panels::retype::Found;
use crate::tests::panel_harness::Panel;

/// An app with a document, whose downloads go to `store`.
fn app(store: &Arc<Fake>) -> VectorcraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.adopt_context(&crate::testing::ui_context());
    app.font_downloads.set_store(store.clone());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    app
}

/// Two frames' work, with the font list read and the download that runs ended between them.
fn step(app: &mut VectorcraftApp) {
    for _ in 0..2 {
        frame(app);
        app.font_downloads.join();
    }
    frame(app);
}

/// One frame's work outside the panel.
fn frame(app: &mut VectorcraftApp) {
    poll(app);
    let ctx = app.ui_ctx.clone().expect("a window context");
    crate::dialogs::host::pump(app, &ctx);
}

/// An app whose search found `fonts`, listed.
pub(crate) fn listed(store: &Arc<Fake>, fonts: &[(&str, &str)]) -> VectorcraftApp {
    let mut app = app(store);
    app.similar_fonts.has_store = app.font_downloads.access().is_some();
    app.similar_fonts.found = fonts
        .iter()
        .map(|(family, style)| SimilarFont { source: "google/fonts".into(), family: (*family).into(), style: (*style).into(), likeness: 0.876 })
        .collect();
    step(&mut app);
    app
}

fn similar(app: &mut VectorcraftApp) -> Value {
    app.run("retype.list", json!({})).unwrap()["similar"].clone()
}

fn families(list: &Value) -> Vec<&str> {
    list["fonts"].as_array().unwrap().iter().map(|f| f["family"].as_str().unwrap()).collect()
}

fn installed(store: &Fake) -> Vec<(String, Caller)> {
    store.installs()
}

fn ask(app: &mut VectorcraftApp, family: &str, style: &str) -> Result<Value, String> {
    app.run("retype.downloadFont", json!({"family": family, "style": style}))
}

/// Outlined text, selected.
fn select_outlines(app: &mut VectorcraftApp) {
    let id = app.run("text.create", json!({"x": 40, "y": 100, "text": "Find me", "size": 30, "font": "Source Sans 3"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("type.createOutlines", json!({})).unwrap();
}

#[test]
fn a_search_looks_for_fonts_to_download_when_no_font_matches_every_shape() {
    let store = Fake::new(Access::NotChosen);
    let mut app = app(&store);
    select_outlines(&mut app);
    let outlines = app.session.doc().unwrap().selection.objects.clone();
    let r = app.run("retype.find", json!({"installed": false})).unwrap();
    assert_eq!(r["fonts"][0]["matched"], r["shapes"], "the font the text was in matches: {r}");
    assert_eq!(r["similar"]["searching"], false, "{r}");
    // No font has a star of eleven points: away from the words it is none of their shapes, and beside them it is one.
    let words = app.run("retype.scan", json!({})).unwrap()["groups"][0]["areas"][0].clone();
    let mut find_with_star = |cx: f64| {
        let p = json!({"cx": cx, "cy": 90, "radius1": 10, "radius2": 4, "points": 11});
        let star = app.run("shape.star", p).unwrap()["id"].as_u64().unwrap();
        let ids: Vec<u64> = outlines.iter().map(|id| id.0).chain([star]).collect();
        app.run("select.set", json!({"ids": ids})).unwrap();
        app.run("retype.find", json!({"installed": false})).unwrap()
    };
    let r = find_with_star(400.0);
    assert_eq!((&r["fonts"][0]["matched"], &r["similar"]["searching"]), (&r["shapes"], &json!(false)), "{r}");
    let r = find_with_star(words[2].as_f64().unwrap() + 12.0);
    assert_ne!(r["fonts"][0]["matched"], r["shapes"], "{r}");
    assert_eq!(r["similar"]["searching"], true, "{r}");
    step(&mut app);
    assert_eq!(similar(&mut app)["searching"], false);
    // Similar fonts are found by the shapes of Latin letters: none are looked for in Japanese.
    app.run("retype.setScript", json!({"script": "japanese"})).unwrap();
    let r = app.run("retype.find", json!({"installed": false})).unwrap();
    assert_ne!(r["fonts"][0]["matched"], r["shapes"], "{r}");
    assert_eq!((&r["searched"], &r["similar"]["searching"]), (&json!(true), &json!(false)), "{r}");
    assert_eq!((store.access(), installed(&store)), (Access::NotChosen, vec![]));
}

/// A marquee's search compares the shapes its scan numbered, so letters in an image's other ink are among them.
#[test]
fn a_marquee_looks_for_fonts_like_the_shapes_its_scan_numbered() {
    let store = Fake::new(Access::NotChosen);
    let mut app = app(&store);
    select_outlines(&mut app);
    let outlines = app.session.doc().unwrap().selection.objects.clone();
    app.run("retype.find", json!({"installed": false})).unwrap();
    let words = app.run("retype.scan", json!({})).unwrap()["groups"][0]["areas"][0].clone();
    let side = |i: usize| words[i].as_f64().unwrap();
    // A star of eleven points beside the words matches no font, so similar ones are looked for.
    let p = json!({"cx": side(2) + 12.0, "cy": 90, "radius1": 10, "radius2": 4, "points": 11});
    let star = app.run("shape.star", p).unwrap()["id"].as_u64().unwrap();
    let ids: Vec<u64> = outlines.iter().map(|id| id.0).chain([star]).collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    app.run("retype.find", json!({"installed": false})).unwrap();
    let area = [side(0) - 1.0, side(1) - 1.0, side(2) + 40.0, side(3) + 30.0];
    app.run("retype.pick", json!({"area": area, "installed": false})).unwrap();
    let scan = app.run("type.retypeScan", json!({"count": 96, "installed": false, "area": area})).unwrap();
    let members: Vec<usize> = scan["groups"][0]["members"].as_array().unwrap().iter().map(|n| n.as_u64().unwrap() as usize).collect();
    assert!(members.len() > 1, "{scan}");
    let (asked, numbers) = app.similar_fonts.asked.clone().expect("a search of the marquee");
    assert_eq!(asked, Some(craft_geom::Rect::new(area[0], area[1], area[2], area[3])));
    assert_eq!(numbers, members);
}

#[test]
fn nothing_is_looked_for_where_fonts_cannot_be_downloaded() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    select_outlines(&mut app);
    // The last search found no font for these shapes.
    (app.ui.retype.searched, app.ui.retype.shapes) = (true, 6);
    look(&mut app, None, &[]);
    let list = similar(&mut app);
    assert_eq!((&list["searching"], &list["downloadAccess"]), (&json!(false), &json!("")));
}

#[test]
fn the_fonts_found_are_listed_with_where_they_come_from_and_nothing_is_requested() {
    let store = Fake::new(Access::NotChosen);
    let mut app = listed(&store, &[("Fetchme Sans3", "Regular"), ("Not In The List", "Regular"), ("Zz Static", "Bold")]);
    let list = similar(&mut app);
    assert_eq!(families(&list), ["Fetchme Sans3", "Zz Static"], "only fonts the font list has");
    assert_eq!(
        list["fonts"][1],
        json!({
            "family": "Zz Static", "style": "Bold", "likeness": 0.88, "source": "Google Fonts", "license": "Apache-2.0", "size": 1000,
            "state": "offered", "error": null,
        })
    );
    assert_eq!(list["downloadAccess"], "notChosen");
    assert_eq!((store.access(), installed(&store)), (Access::NotChosen, vec![]));
    app.run("retype.reset", json!({})).unwrap();
    assert!(families(&similar(&mut app)).is_empty(), "Reset Retype Panel clears them");
}

/// A changed list can add a built-in offer. Failed rows keep their messages while their offers stay the same.
#[test]
fn a_changed_font_list_is_looked_up_again() {
    use crate::font_downloads::tests::{one_file_family, with_added, with_craft_fonts};
    let store = Fake::new(Access::On);
    let mut app = listed(&store, &[("Craft Only", "Regular"), ("Zz Static", "Bold")]);
    app.similar_fonts.rows[0].state = State::Failed("no answer".into());
    let change = |app: &mut VectorcraftApp, index| {
        store.set_index(index);
        app.font_downloads.list_changed();
    };
    change(&mut app, with_added(&[one_file_family("Craft Only", "craft", 40)]));
    step(&mut app);
    assert_eq!(families(&similar(&mut app)), ["Zz Static"]);
    change(&mut app, with_craft_fonts(&[one_file_family("Craft Only", "craft", 40)]));
    step(&mut app);
    let list = similar(&mut app);
    assert_eq!(families(&list), ["Craft Only", "Zz Static"]);
    assert_eq!((&list["fonts"][0]["source"], &list["fonts"][1]["error"]), (&json!("Craft Fonts"), &json!("no answer")));

    app.similar_fonts.rows[0].state = State::Failed("no answer".into());
    change(&mut app, with_craft_fonts(&[one_file_family("Craft Only", "craft", 41)]));
    step(&mut app);
    let list = similar(&mut app);
    assert_eq!(list["fonts"][0]["state"], "offered");
    assert!(list["fonts"][0]["error"].is_null());

    // The download request still uses the displayed offer when the new list points to a different file.
    change(&mut app, with_craft_fonts(&[one_file_family("Craft Only", "craft", 42)]));
    ask(&mut app, "Craft Only", "Regular").unwrap();
    step(&mut app);
    assert_eq!(similar(&mut app)["error"], font_downloads::OFFER_CHANGED);
    assert!(installed(&store).is_empty());
    app.font_downloads.list_changed();
    step(&mut app);
    assert_eq!(similar(&mut app)["error"], font_downloads::OFFER_CHANGED);
    ask(&mut app, "Craft Only", "Regular").unwrap();
    step(&mut app);
    assert_eq!(installed(&store), [("Craft Only".to_string(), Caller::Agent)]);
}

#[test]
fn a_failed_first_font_list_read_retries_the_search_results_after_a_list_change() {
    use crate::font_downloads::tests::test_index;
    let store = Fake::new(Access::On);
    store.fail_index("Can't read the font list");
    let mut app = listed(&store, &[("Zz Static", "Bold")]);
    let list = similar(&mut app);
    assert_eq!(list["error"], "Can't read the font list");
    assert_eq!(list["searching"], false);
    assert!(families(&list).is_empty());

    store.set_index(test_index());
    app.font_downloads.list_changed();
    step(&mut app);
    let list = similar(&mut app);
    assert_eq!(families(&list), ["Zz Static"]);
    assert!(list["error"].is_null());
}

#[test]
fn a_successful_font_list_read_clears_the_previous_read_error() {
    use crate::font_downloads::tests::test_index;
    let store = Fake::new(Access::On);
    let mut app = listed(&store, &[("Zz Static", "Bold")]);
    assert!(app.similar_fonts.searched);
    assert_eq!(families(&similar(&mut app)), ["Zz Static"]);

    store.fail_index("Can't read the font list");
    app.font_downloads.list_changed();
    step(&mut app);
    assert!(!app.similar_fonts.searched);
    assert_eq!(similar(&mut app)["error"], "Can't read the font list");

    store.set_index(test_index());
    app.font_downloads.list_changed();
    step(&mut app);
    assert!(app.similar_fonts.searched);
    let list = similar(&mut app);
    assert!(list["error"].is_null());
    assert_eq!(families(&list), ["Zz Static"]);
}

/// The list changed and could not be read, and a download then reads it without another change.
#[test]
fn a_download_after_a_failed_refresh_brings_the_offers_up_to_date() {
    use crate::font_downloads::tests::{one_file_family, with_craft_fonts};
    let store = Fake::new(Access::On);
    store.set_index(with_craft_fonts(&[one_file_family("Craft Only", "craft", 40)]));
    let mut app = listed(&store, &[("Craft Only", "Regular")]);
    store.fail_index("Can't read the font list");
    app.font_downloads.list_changed();
    step(&mut app);
    assert_eq!(similar(&mut app)["error"], "Can't read the font list");

    store.set_index(with_craft_fonts(&[one_file_family("Craft Only", "craft", 41)]));
    ask(&mut app, "Craft Only", "Regular").unwrap();
    step(&mut app);
    assert_eq!(similar(&mut app)["error"], font_downloads::OFFER_CHANGED, "the file shown is not the one offered now");
    assert!(installed(&store).is_empty());
    assert!(app.similar_fonts.searched);

    ask(&mut app, "Craft Only", "Regular").unwrap();
    step(&mut app);
    assert_eq!(installed(&store), [("Craft Only".to_string(), Caller::Agent)]);
}

#[test]
fn a_download_that_fails_leaves_an_offer_that_replaced_its_own() {
    use crate::font_downloads::tests::{one_file_family, with_craft_fonts};
    let store = Fake::new(Access::On);
    store.set_index(with_craft_fonts(&[one_file_family("Craft Only", "craft", 40)]));
    store.fail("Craft Only", Error::Download { what: "font.ttf".into(), reasons: vec!["no route to host".into()] });
    let gate = store.gated();
    let mut app = listed(&store, &[("Craft Only", "Regular")]);
    let first = app.similar_fonts.rows[0].offer.clone();
    ask(&mut app, "Craft Only", "Regular").unwrap();
    frame(&mut app);
    app.font_downloads.join_list();
    frame(&mut app);
    gate.wait_for_an_install();

    store.set_index(with_craft_fonts(&[one_file_family("Craft Only", "craft", 41)]));
    app.font_downloads.list_changed();
    frame(&mut app);
    app.font_downloads.join_list();
    frame(&mut app);
    assert!(app.similar_fonts.rows[0].offer != first, "the row offers the new file while the old one downloads");

    gate.go_on();
    step(&mut app);
    let list = similar(&mut app);
    assert_eq!((&list["downloading"], &list["fonts"][0]["state"]), (&json!(false), &json!("offered")));
    assert!(list["fonts"][0]["error"].is_null(), "{list}");
    assert!(app.ui.status.contains("Craft Only Regular"), "the status bar says which download failed: {}", app.ui.status);
}

#[test]
fn a_font_that_is_no_longer_installed_is_offered_again() {
    let store = Fake::new(Access::On);
    let mut app = listed(&store, &[("Zz Static", "Bold")]);
    let row = &mut app.similar_fonts.rows[0];
    assert!(!here(&row.font));
    row.state = State::Installed;
    assert_eq!(similar(&mut app)["fonts"][0]["state"], "installed");
    app.similar_fonts.font_generation = None;

    poll(&mut app);

    assert_eq!(similar(&mut app)["fonts"][0]["state"], "offered");
}

#[test]
fn the_last_download_button_scrolls_into_view_in_a_short_panel() {
    let store = Fake::new(Access::On);
    let fonts = [
        ("Arrival Sans3", "Regular"),
        ("Closing Sans3", "Regular"),
        ("Fetchme Sans3", "Regular"),
        ("Halfway Sans3", "Regular"),
        ("Likable Sans3", "Regular"),
        ("Partial Sans3", "Regular"),
        ("Refused Sans3", "Regular"),
        ("Similar Sans3", "Regular"),
        ("Stylish Sans3", "Bold"),
        ("Zz Static", "Bold"),
    ];
    let mut app = listed(&store, &fonts);
    assert_eq!(families(&similar(&mut app)).len(), fonts.len());
    app.ui.retype.searched = true;
    app.ui.retype.fonts = vec![Found { family: "Source Sans 3".into(), style: "Regular".into(), matched: 1 }];
    let mut panel = Panel::showing(app, |app, ui| crate::dock::panel_body(app, ui, crate::panels::retype::ID));
    panel.exact_window(egui::vec2(320.0, 300.0));
    panel.frame();
    assert!(panel.in_view("Source Sans 3 Regular"));
    let last = "Download Zz Static Bold";
    assert!(!panel.in_view(last));
    panel.focus(last);
    assert!(panel.focused(last));
    assert!(panel.in_view(last), "focusing the last Download button scrolls it into view");
}

#[test]
fn download_access_refreshes_when_the_window_regains_focus_with_the_panel_hidden() {
    let store = Fake::new(Access::On);
    let mut app = listed(&store, &[("Zz Static", "Bold")]);
    let ctx = app.ui_ctx.clone().expect("a window context");
    let focus = |app: &mut VectorcraftApp, focused| {
        let mut out = ctx.run_ui(egui::RawInput { focused, ..Default::default() }, |_| poll(app));
        out.textures_delta.clear();
    };
    focus(&mut app, true);
    assert_eq!(similar(&mut app)["downloadAccess"], "on");

    focus(&mut app, false);
    store.set_access(Access::Off);
    focus(&mut app, false);
    assert_eq!(similar(&mut app)["downloadAccess"], "on");

    focus(&mut app, true);
    assert_eq!(similar(&mut app)["downloadAccess"], "off");
}

#[test]
fn a_command_downloads_a_listed_font_only_once_the_person_allowed_downloads() {
    let store = Fake::new(Access::NotChosen);
    let mut app = listed(&store, &[("Zz Static", "Bold")]);
    for (access, error) in [(Access::NotChosen, font_downloads::ONLY_THE_PERSON), (Access::Off, font_downloads::TURNED_OFF)] {
        store.set_access(access);
        assert_eq!(ask(&mut app, "Zz Static", "Bold").unwrap_err(), error);
        step(&mut app);
        assert_eq!((store.access(), installed(&store)), (access, vec![]));
    }
    store.set_access(Access::On);
    assert!(ask(&mut app, "Zz Variable", "Bold").unwrap_err().contains("Zz Variable Bold"), "in the font list, but not listed here");
    for p in [json!({}), json!({"family": "Zz Static"}), json!({"family": "Zz Static", "style": 700})] {
        assert!(app.run("retype.downloadFont", p.clone()).is_err(), "{p}");
    }
    step(&mut app);
    assert!(installed(&store).is_empty());
    assert_eq!(ask(&mut app, "Zz Static", "Bold").unwrap()["similar"]["downloading"], true);
    step(&mut app);
    assert_eq!(installed(&store), [("Zz Static".to_string(), Caller::Agent)]);
}

#[test]
fn a_command_limited_to_its_folders_downloads_nothing() {
    let store = Fake::new(Access::On);
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[], &[&std::env::temp_dir()]).unwrap();
    let mut app = listed(&store, &[("Zz Static", "Bold")]).with_automation_roots(roots);
    assert!(ask(&mut app, "Zz Static", "Bold").unwrap_err().contains("outside the automation roots"));
    step(&mut app);
    assert!(installed(&store).is_empty());
}

/// The person's click allows downloads, as the panel says above the buttons; the font can then be set on live text.
#[test]
fn a_click_on_download_installs_the_font_and_apply_sets_it() {
    let store = Fake::new(Access::NotChosen);
    let mut app = listed(&store, &[("Similar Sans3", "Regular")]);
    let id = app.run("text.create", json!({"x": 10, "y": 300, "text": "live", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Similar fonts you can download"));
    panel.focus("Download Similar Sans3 Regular");
    assert!(panel.focused("Download Similar Sans3 Regular"));
    panel.click("Download Similar Sans3 Regular");
    assert!(!panel.enabled("Download Similar Sans3 Regular"));
    step(&mut panel.app());
    assert_eq!((store.access(), installed(&store)), (Access::On, vec![("Similar Sans3".to_string(), Caller::User)]));
    assert_eq!(similar(&mut panel.app())["fonts"][0]["state"], "installed");
    panel.frame();
    assert!(!panel.shows("Download Similar Sans3 Regular"));
    assert!(panel.is_live("Similar Sans3 Regular installed"));
    assert!(panel.focused("Apply Similar Sans3 Regular"));
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    let app = panel.app();
    let NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text") };
    assert_eq!(text.first_style().font_family, "Similar Sans3");
}

#[test]
fn downloads_that_are_off_are_turned_on_by_a_button_of_their_own() {
    let store = Fake::new(Access::Off);
    let mut panel = Panel::new(listed(&store, &[("Zz Static", "Bold")]), show);
    assert!(!panel.enabled("Download Zz Static Bold"));
    panel.click("Turn On Font and Language Pack Downloads");
    step(&mut panel.app());
    assert_eq!((store.access(), installed(&store)), (Access::On, vec![]), "turning them on downloads nothing");
    panel.frame();
    assert!(panel.enabled("Download Zz Static Bold"));
}

#[test]
fn a_download_that_fails_says_why_and_can_be_tried_again() {
    let store = Fake::new(Access::On);
    store.fail("Likable Sans3", Error::Download { what: "font.ttf".into(), reasons: vec!["no route to host".into()] });
    let mut app = listed(&store, &[("Likable Sans3", "Regular"), ("Zz Static", "Bold")]);
    ask(&mut app, "Likable Sans3", "Regular").unwrap();
    step(&mut app);
    let row = similar(&mut app)["fonts"][0].clone();
    assert_eq!(row["state"], "failed");
    assert!(row["error"].as_str().unwrap().contains("internet connection"), "{row}");
    ask(&mut app, "Likable Sans3", "Regular").unwrap();
    step(&mut app);
    let row = similar(&mut app)["fonts"][0].clone();
    assert_eq!((&row["state"], &row["error"]), (&json!("installed"), &json!(null)));
    // The file came, but the family still isn't here.
    ask(&mut app, "Zz Static", "Bold").unwrap();
    step(&mut app);
    assert_eq!(similar(&mut app)["fonts"][1]["error"], STYLE_NOT_FOUND);
}

/// The family is here after the first download, but not in the style asked for.
#[test]
fn a_font_whose_style_is_not_here_is_not_called_installed() {
    let store = Fake::new(Access::On);
    let mut app = listed(&store, &[("Stylish Sans3", "Bold")]);
    for downloads in [1, 2] {
        ask(&mut app, "Stylish Sans3", "Bold").unwrap();
        step(&mut app);
        assert!(FontDb::global().has_family("Stylish Sans3"));
        assert_eq!(similar(&mut app)["fonts"][0]["error"], STYLE_NOT_FOUND);
        assert!(app.ui.status.contains(STYLE_NOT_FOUND), "{}", app.ui.status);
        assert_eq!(installed(&store).len(), downloads);
    }
}

#[test]
fn clearing_the_list_keeps_a_download_that_was_asked_for() {
    let store = Fake::new(Access::On);
    let mut app = listed(&store, &[("Zz Static", "Bold")]);
    ask(&mut app, "Zz Static", "Bold").unwrap();
    assert!(installed(&store).is_empty(), "it starts in a later frame");
    let list = app.run("retype.reset", json!({})).unwrap()["similar"].clone();
    assert_eq!((&list["downloading"], &list["downloadAccess"]), (&json!(true), &json!("")), "no search says that downloads are on");
    step(&mut app);
    assert_eq!(installed(&store), [("Zz Static".to_string(), Caller::Agent)]);
}

/// No dialog is open, which stops the Missing Fonts dialog's own downloads.
#[test]
fn a_download_runs_until_it_ends_or_is_stopped() {
    // The font list was released after the lookup and is read again: it may be ready in the first frame, which then
    // starts the download, or only in a later one.
    for list_ready in [false, true] {
        let store = Fake::new(Access::On);
        let gate = store.gated();
        let mut app = listed(&store, &[("Zz Static", "Bold"), ("Zz Variable", "Bold")]);
        ask(&mut app, "Zz Static", "Bold").unwrap();
        if list_ready {
            app.font_downloads.index().unwrap();
            app.font_downloads.join_list();
        }
        frame(&mut app);
        app.font_downloads.join_list();
        frame(&mut app);
        gate.wait_for_an_install();
        frame(&mut app);
        let list = similar(&mut app);
        assert_eq!(
            (&list["downloading"], &list["downloadProgress"]),
            (&json!(true), &json!({"done": 500, "total": 1000})),
            "list ready: {list_ready}"
        );
        assert!(!app.font_downloads.progress().unwrap().stopping);
        assert_eq!(ask(&mut app, "Zz Variable", "Bold").unwrap_err(), font_downloads::BUSY);
        app.run("retype.reset", json!({})).unwrap();
        frame(&mut app);
        assert!(!app.font_downloads.progress().unwrap().stopping, "a cleared list leaves the download running");
        app.run("retype.stopDownload", json!({})).unwrap();
        assert!(app.font_downloads.progress().unwrap().stopping);
        gate.go_on();
        step(&mut app);
        assert_eq!(similar(&mut app)["downloading"], false);
    }
}

#[test]
fn a_search_announces_its_progress_and_the_number_of_fonts_found() {
    let store = Fake::new(Access::On);
    let mut app = app(&store);
    app.similar_fonts.has_store = app.font_downloads.access().is_some();
    let (tx, done) = channel();
    app.similar_fonts.search = Some(Search { token: CancelToken::new(), done });
    let mut panel = Panel::new(app, show);
    let looking = "Looking for similar fonts to download…";
    assert!(panel.is_live(looking));

    let fonts = [("Zz Static", "Bold"), ("Zz Variable", "Bold")]
        .map(|(family, style)| SimilarFont { source: "google/fonts".into(), family: family.into(), style: style.into(), likeness: 0.9 })
        .to_vec();
    tx.send(Ok(SimilarResult { fonts, truncated: true })).unwrap();
    step(&mut panel.app());
    panel.frame();

    assert!(!panel.shows(looking));
    assert!(panel.is_live("2 similar fonts to download were found"));
    assert!(panel.is_live("Shapes past the similar font search limits were not compared."));
    assert_eq!(similar(&mut panel.app())["truncated"], true);
}

#[test]
fn an_empty_search_announces_no_fonts_until_reset() {
    let store = Fake::new(Access::On);
    let mut app = app(&store);
    app.similar_fonts.has_store = app.font_downloads.access().is_some();
    let mut panel = Panel::new(app, show);
    let empty = "No similar fonts to download were found";
    assert!(!panel.shows(empty));

    let (tx, done) = channel();
    tx.send(Ok(SimilarResult { fonts: vec![], truncated: false })).unwrap();
    panel.app().similar_fonts.search = Some(Search { token: CancelToken::new(), done });
    step(&mut panel.app());
    panel.frame();
    assert!(panel.is_live(empty));

    panel.app().run("retype.reset", json!({})).unwrap();
    panel.frame();
    assert!(!panel.shows(empty));
}

#[test]
fn a_search_that_fails_says_why() {
    let store = Fake::new(Access::On);
    let mut app = app(&store);
    app.similar_fonts.has_store = app.font_downloads.access().is_some();
    for (sent, error) in [(true, "no letters to read"), (false, "the search for similar fonts ended unexpectedly")] {
        let (tx, done) = channel();
        if sent {
            tx.send(Err(error.to_string())).unwrap();
        }
        drop(tx);
        app.similar_fonts.search = Some(Search { token: CancelToken::new(), done });
        step(&mut app);
        let list = similar(&mut app);
        assert_eq!((&list["searching"], &list["error"]), (&json!(false), &json!(error)));
    }
    let panel = Panel::new(app, show);
    assert!(panel.shows_assertive_alert("the search for similar fonts ended unexpectedly"));
    assert!(!panel.shows("No similar fonts to download were found"));
}

#[test]
fn a_search_whose_font_matches_every_shape_clears_the_list() {
    let store = Fake::new(Access::On);
    let mut app = listed(&store, &[("Zz Static", "Bold")]);
    select_outlines(&mut app);
    app.ui.retype.fonts = vec![Found { family: "Source Sans 3".into(), style: "Regular".into(), matched: 6 }];
    app.ui.retype.shapes = 6;
    look(&mut app, None, &[]);
    let list = similar(&mut app);
    assert!(families(&list).is_empty(), "a font matches every shape now");
    assert_eq!(list["downloadAccess"], "", "nothing is offered, though downloads are on");
}
