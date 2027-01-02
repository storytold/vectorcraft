//! The Links panel, its menu rows, Link Info, Edit Original / Show in Folder, the Placement Options
//! dialog and the Properties panel's image section, drawn headless.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::i18n::LangExt as _;
use crate::tests::panel_harness::Panel;

include!("../tests/support/panels/tests_links.rs");

#[test]
fn edit_original_checks_each_objects_relative_link_path() {
    use vectorcraft_doc::{LinkInfo, NodeId, NodeKind};

    let dir = Folder::new("edit-original-relative-paths");
    let (mut app, first, _) = app(&dir);
    std::fs::create_dir_all(dir.0.join("a")).unwrap();
    let path = dir.file("a/x.png", &png(30, 20));
    let second = app.run("file.place", json!({"path": path, "at": [50, 50], "link": true})).unwrap()["ids"][0].as_u64().unwrap();
    let st = app.session.doc_mut().unwrap();
    st.path = Some(dir.0.join("drawing.vectorcraft").to_string_lossy().into_owned());
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    for (id, relative) in [(first, "a/x.png"), (second, "b/x.png")] {
        let NodeKind::Image(image) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("not an image") };
        let mut link = LinkInfo::new(r"\\192.0.2.1\share\x.png");
        link.relative = Some(relative.into());
        image.link = Some(link);
    }

    app.run("select.set", json!({"ids": [first]})).unwrap();
    crate::addons::select::link_status::refresh(&mut app, 1.0);
    assert!(crate::place::can_edit_original(&app, first));
    assert!(!crate::place::can_edit_original(&app, second));
}

/// How many nodes of the panel are named `label`.
fn count(h: &Rig, label: &str) -> usize {
    h.query_all_by_label(label).count()
}

/// Runs the panel command `id` with `params` on the app in `h`, then a frame.
fn command(h: &mut Rig, id: &str, params: serde_json::Value) {
    super::links::run(h.state_mut(), id, &params).expect("a panel command").unwrap();
    h.run_steps(2);
}

/// Embed Image and Break Link say in the status bar why Color Settings' policy did not change an
/// image, and so does `links.embed` from a menu, run as a command and as a step of a batch.
#[test]
fn embedding_shows_what_the_color_policy_could_not_change() {
    use image::ImageEncoder as _;
    use vectorcraft_color::cms;
    // An RGB display profile of a version no ICC specification has.
    let mut icc = vec![0u8; 132];
    icc[..4].copy_from_slice(&132u32.to_be_bytes());
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(b"RGB ");
    icc[36..40].copy_from_slice(b"acsp");
    let mut bytes = vec![];
    let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    encoder.set_icc_profile(icc).unwrap();
    image::RgbImage::from_pixel(4, 4, image::Rgb([200, 40, 40])).write_with_encoder(encoder).unwrap();
    let dir = Folder::new("policy-warnings");
    let path = dir.file("tagged.png", &bytes);
    let (mut app, ..) = app(&dir);
    let convert = cms::ColorSettings { rgb_policy: cms::Policy::Convert, ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&convert).unwrap()), || {
        for (embed, line) in [(super::links::embed_images as fn(&mut _, _), "Embedded 1 image. "), (super::links::break_link, "Broke 1 link. ")] {
            let id = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
            embed(&mut app, vec![id]);
            assert!(app.ui.status.starts_with(line) && app.ui.status.contains("RGB profile"), "{}", app.ui.status);
        }
        for way in ["menu", "command", "batch"] {
            let id = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
            app.status("");
            let params = json!({"ids": [id]});
            match way {
                "menu" => crate::menus::invoke(&mut app, "links.embed", params),
                "command" => drop(app.run("links.embed", params).unwrap()),
                _ => drop(app.run("command.batch", json!({"commands": [{"command": "links.embed", "params": params}]})).unwrap()),
            }
            assert!(app.ui.status.contains("RGB profile"), "{way}: {}", app.ui.status);
        }
    });
}

/// Opening the panel on the selected image (the Control bar's Linked File or Embedded label) opens
/// Link Info when it was closed, and sets a Show filter that leaves out the image's row back to
/// Show All; a filter that lists the row stays.
#[test]
fn opening_the_panel_on_the_selected_image_shows_its_row_and_link_info() {
    let dir = Folder::new("show-selected");
    let (app, linked, embedded) = app(&dir);
    let mut h = rig(app);
    h.state_mut().run("select.set", json!({"ids": [linked]})).unwrap();
    command(&mut h, "ui.links.linkInfo", json!({}));
    command(&mut h, "ui.links.show", json!({"show": "embedded"}));
    assert!(!shown(&h, "linked.png") && !shown(&h, "Location"), "the filter hides the row, Link Info is closed");
    h.state_mut().run("window.panel.close", json!({"panel": super::links::ID})).ok();
    let ctx = h.ctx.clone();
    super::links::show_selected_image(h.state_mut(), &ctx);
    h.run_steps(2);
    assert!(crate::panel_docking::visible(h.state(), super::links::ID), "status: {}", h.state().ui.status);
    assert!(shown(&h, "linked.png") && shown(&h, "embedded.png"), "Show All lists every row");
    assert!(shown(&h, "Location") && shown(&h, "300 × 200 px"), "Link Info shows the linked image");
    // An embedded image under Show Embedded keeps the filter.
    h.state_mut().run("select.set", json!({"ids": [embedded]})).unwrap();
    command(&mut h, "ui.links.linkInfo", json!({}));
    command(&mut h, "ui.links.show", json!({"show": "embedded"}));
    super::links::show_selected_image(h.state_mut(), &ctx);
    h.run_steps(2);
    assert!(crate::panel_docking::visible(h.state(), super::links::ID), "an open panel stays open");
    assert!(shown(&h, "embedded.png") && !shown(&h, "linked.png"), "Show Embedded stays");
    assert!(shown(&h, "Effective PPI"), "Link Info shows the embedded image");
}

/// Opening the panel on the selected image draws a list read after the request, so a row that a
/// file change brought into the Show filter since the list was last read is there to scroll to.
#[test]
fn opening_the_panel_on_the_selected_image_reads_the_list_again() {
    let dir = Folder::new("show-selected-fresh");
    let (app, linked, _) = app(&dir);
    let mut h = rig(app);
    // How many nodes name the linked image: its row, and Link Info.
    h.state_mut().run("select.set", json!({"ids": [linked]})).unwrap();
    command(&mut h, "ui.links.show", json!({"show": "missing"}));
    assert_eq!(count(&h, "linked.png"), 1, "Link Info only: nothing is missing yet");
    std::fs::remove_file(dir.0.join("linked.png")).unwrap();
    // Within the time the panel keeps its list before it looks at the files again.
    let ctx = h.ctx.clone();
    super::links::show_selected_image(h.state_mut(), &ctx);
    h.run_steps(2);
    assert_eq!(count(&h, "linked.png"), 2, "the missing image's row and its Link Info are drawn");
}

/// A request to show the selected image applies only in the document it was made in: drawn for
/// another document, the panel keeps its Show filter and drops the request.
#[test]
fn opening_the_panel_on_the_selected_image_leaves_another_document_alone() {
    let dir = Folder::new("show-selected-other-doc");
    let (app, linked, _) = app(&dir);
    let mut h = rig(app);
    h.state_mut().run("select.set", json!({"ids": [linked]})).unwrap();
    command(&mut h, "ui.links.show", json!({"show": "missing"}));
    let ctx = h.ctx.clone();
    super::links::show_selected_image(h.state_mut(), &ctx);
    h.state_mut().run("file.new", json!({"width": 400, "height": 300})).unwrap();
    h.run_steps(2);
    assert!(shown(&h, "Nothing matches the Show filter."), "the other document keeps Show Missing");
    assert_eq!(h.state().ui.links.show, None, "the request is dropped");
}

/// The request to show an image scrolls the list to its row where the panel's container measures the panel first.
#[test]
fn a_measured_panel_scrolls_to_the_requested_image() {
    let dir = Folder::new("show-selected-measured");
    let (mut app, linked, _) = app(&dir);
    for i in 0..40 {
        let path = dir.file(&format!("above-{i}.png"), &png(8 + i, 8));
        app.run("file.place", json!({"path": path, "at": [200, 200]})).unwrap();
    }
    // Link Info names the image too.
    app.ui.links.options.info = false;
    let mut panel = Panel::measured(app, super::links::show);
    panel.exact_window(vec2(280.0, 300.0));
    panel.frame();
    assert!(!panel.shows("linked.png") || !panel.in_view("linked.png"), "the row starts outside the list's view");
    let uid = panel.app().session.active().unwrap().uid;
    panel.app().ui.links.show = Some((uid, linked));
    for _ in 0..4 {
        panel.frame();
    }
    assert!(panel.shows("linked.png") && panel.in_view("linked.png"), "the list scrolls to the image's row");
    assert_eq!(panel.app().ui.links.show, None, "the request is taken");
}

/// A Show filter that hides every image titles the empty panel "No matching images", since the
/// document still holds images; "No images" stays for a document with none.
#[test]
fn a_filter_that_hides_every_image_says_no_matching_images() {
    let dir = Folder::new("empty-filter-title");
    let (app, _, _) = app(&dir);
    let mut h = rig(app);
    command(&mut h, "ui.links.show", json!({"show": "missing"}));
    assert!(shown(&h, "No matching images"), "Show Missing with nothing missing");
    assert!(!shown(&h, "No images"), "the document holds two images");
    command(&mut h, "ui.links.show", json!({"show": "all"}));
    assert!(shown(&h, "linked.png") && !shown(&h, "No matching images"), "Show All lists the rows");
}

/// A frame that fetches nothing keeps the stored rows and Link Info as they are, without a copy; the
/// two-second recheck, another first selected image and an edit each store a new cache.
#[test]
fn frames_that_fetch_nothing_reuse_the_cached_rows() {
    let dir = Folder::new("cache");
    let (app, linked, _) = app(&dir);
    let mut h = rig(app);
    let cache = |h: &Rig| std::sync::Arc::clone(&h.state().ui.links.cache);
    let now = |h: &Rig| h.ctx.input(|i| i.time);
    assert!(shown(&h, "linked.png") && shown(&h, "40 × 20 px"));
    let first = cache(&h);
    h.step();
    assert!(std::sync::Arc::ptr_eq(&first, &cache(&h)), "a frame that fetches nothing stores no new cache");
    assert!(shown(&h, "linked.png") && shown(&h, "40 × 20 px"));
    let start = now(&h);
    #[allow(clippy::while_float, reason = "each step moves the window's clock on")]
    while now(&h) - start <= 2.1 {
        h.step();
    }
    let rechecked = cache(&h);
    assert!(!std::sync::Arc::ptr_eq(&first, &rechecked), "the files are looked at again after two seconds");
    h.state_mut().run("select.set", json!({"ids": [linked]})).unwrap();
    h.step();
    let picked = cache(&h);
    assert!(!std::sync::Arc::ptr_eq(&rechecked, &picked), "Link Info follows the first selected image");
    assert!(shown(&h, "300 × 200 px"));
    h.state_mut().run("edit.clear", json!({"ids": [linked]})).unwrap();
    h.step();
    assert!(!std::sync::Arc::ptr_eq(&picked, &cache(&h)), "an edit lists the rows again");
    assert!(!shown(&h, "linked.png") && shown(&h, "embedded.png"));
}

/// Go To Link without an id selects the picked link and centers it in the view.
#[test]
fn go_to_link_without_an_id_centers_the_selected_link() {
    let dir = Folder::new("go-to-selected-link");
    let (app, linked, _) = app(&dir);
    let mut h = rig(app);
    h.state_mut().run("select.set", json!({"ids": [linked]})).unwrap();
    h.step();
    let app = h.state_mut();
    app.view_mut().unwrap().center = craft_geom::Point::new(200.0, 150.0);
    let reply = app.run("ui.links.goTo", json!({})).unwrap();
    assert_eq!((&reply["id"], &reply["onCanvas"]), (&json!(linked), &json!(true)), "{reply}");
    assert_eq!(app.view().unwrap().center, craft_geom::Point::new(100.0, 100.0));
    assert_eq!(selected(app), [linked]);
}

/// The width and height of image `id` in pixels.
fn pixels(app: &VectorcraftApp, id: u64) -> (u32, u32) {
    match &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Image(image) => (image.width, image.height),
        _ => panic!("object {id} is an image"),
    }
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// Go To Link, Update Link and Embed Image act on the selected link in an app that never drew the panel, and in one
/// whose panel was last drawn before the link was placed.
#[test]
fn link_commands_act_on_a_selected_link_that_the_panel_has_not_drawn() {
    let act = |app: &mut VectorcraftApp, dir: &Folder| {
        let path = dir.file("late.png", &png(60, 20));
        let late = app.run("file.place", json!({"path": path, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
        assert_eq!((selected(app), pixels(app, late)), (vec![late], (60, 20)));

        app.view_mut().unwrap().center = craft_geom::Point::new(10.0, 10.0);
        app.run("ui.links.goTo", json!({})).unwrap();
        assert_eq!(app.view().unwrap().center, craft_geom::Point::new(200.0, 150.0));

        dir.file("late.png", &png(30, 10));
        app.run("ui.links.update", json!({})).unwrap();
        assert_eq!((pixels(app, late), app.ui.status.clone()), ((30, 10), super::links::updated_status(1)));

        app.run("ui.links.embed", json!({})).unwrap();
        assert!(is_embedded(app, late), "{}", app.ui.status);
    };
    for drawn_before in [false, true] {
        let dir = Folder::new("commands-undrawn");
        let (mut app, ..) = app(&dir);
        if drawn_before {
            let mut h = rig(app);
            assert!(shown(&h, "linked.png") && !shown(&h, "late.png"));
            act(h.state_mut(), &dir);
        } else {
            act(&mut app, &dir);
        }
    }
}

/// Update Link reads the changed files of the selected links again in one undo step. Without a changed file it makes
/// no step.
#[test]
fn update_link_reads_only_the_files_that_changed() {
    let dir = Folder::new("update-changed-files");
    let (mut app, linked, _) = app(&dir);
    let other = app.run("file.place", json!({"path": dir.file("other.png", &png(30, 20)), "at": [50, 50]})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("select.set", json!({"ids": [linked, other]})).unwrap();
    let before = undo_steps(&app);
    app.run("ui.links.update", json!({})).unwrap();
    assert_eq!((undo_steps(&app), app.ui.status.clone()), (before, super::links::updated_status(0)));

    dir.file("other.png", &png(20, 10));
    app.run("ui.links.update", json!({})).unwrap();
    assert_eq!((undo_steps(&app), app.ui.status.clone()), (before + 1, super::links::updated_status(1)));
    assert_eq!((pixels(&app, linked), pixels(&app, other)), ((300, 200), (20, 10)));

    // One file is gone and the other one changed.
    std::fs::remove_file(dir.0.join("linked.png")).unwrap();
    dir.file("other.png", &png(40, 30));
    let reply = app.run("ui.links.update", json!({})).unwrap();
    assert_eq!((&reply["updated"], &reply["missing"]), (&json!([other]), &json!([linked])));
    assert_eq!(app.ui.status, super::links::updated_status_missing(1, 1));
    assert_ne!(app.ui.status, super::links::updated_status(1));
}

/// Go To Link, Update Link and Embed Image say why they have no link to act on, and change nothing.
#[test]
fn link_commands_say_why_they_have_no_link_to_act_on() {
    use super::links::{EMBEDDED, HIDDEN, NO_IMAGE, NO_LINK};
    let dir = Folder::new("commands-refused");
    let (mut app, linked, embedded) = app(&dir);
    let shape = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    for (show, ids, go_to, of_files) in [
        ("all", vec![], Some(NO_IMAGE), NO_LINK),
        ("all", vec![shape], Some(NO_IMAGE), NO_LINK),
        // Go To Link takes an embedded image too.
        ("all", vec![embedded], None, EMBEDDED),
        // The Show option leaves out the linked image, whose file is there.
        ("missing", vec![linked], Some(HIDDEN), HIDDEN),
        ("embedded", vec![embedded, linked], None, HIDDEN),
    ] {
        app.run("ui.links.show", json!({"show": show})).unwrap();
        app.run("select.set", json!({"ids": ids})).unwrap();
        let before = undo_steps(&app);
        for command in ["ui.links.update", "ui.links.embed"] {
            assert_eq!(app.run(command, json!({})).unwrap_err(), of_files, "{command}, {show}, {ids:?}");
        }
        assert_eq!(app.run("ui.links.goTo", json!({})).err().as_deref(), go_to, "{show}, {ids:?}");
        assert_eq!(undo_steps(&app), before, "{show}, {ids:?}");
    }
}

/// A command takes the rows that the panel shows. Once the panel has not been drawn for longer than it keeps its rows,
/// the command lists them again.
#[test]
fn link_commands_list_the_rows_again_when_the_drawn_ones_are_old() {
    let dir = Folder::new("commands-old-rows");
    let (mut app, linked, _) = app(&dir);
    app.run("ui.links.show", json!({"show": "missing"})).unwrap();
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    app.view_mut().unwrap().center = craft_geom::Point::new(10.0, 10.0);
    let open = Rc::new(Cell::new(true));
    let is_open = Rc::clone(&open);
    let mut panel = Panel::showing(app, move |app, ui| {
        if is_open.get() {
            super::links::show(app, ui);
        }
    });
    std::fs::remove_file(dir.0.join("linked.png")).unwrap();
    let refused = panel.app().run("ui.links.goTo", json!({})).unwrap_err();
    assert_eq!(refused, super::links::HIDDEN, "the panel shows no missing file yet");

    open.set(false);
    panel.advance(3.0);
    panel.frame();
    panel.app().run("ui.links.goTo", json!({})).unwrap();
    assert_eq!(panel.app().view().unwrap().center, craft_geom::Point::new(100.0, 100.0));
}

/// Copy Info copies the file names of the selected links, or of `ids` in the order given, one per
/// line; it is off with nothing selected, and a bad `ids` leaves the clipboard as it was.
#[test]
fn copy_info_copies_the_file_names_of_the_links() {
    let dir = Folder::new("copy-info");
    let (mut app, linked, embedded) = app(&dir);
    // The selection is the embedded image: its row's name.
    assert!(crate::menus::enabled(&app, "links.copyInfo"));
    let r = app.run("links.copyInfo", json!({})).unwrap();
    assert_eq!(r["names"], json!(["embedded.png"]));
    assert_eq!(app.clipboard_out.take().as_deref(), Some("embedded.png"));
    // Both selected: in the order the list gives them (the top image first).
    app.run("select.set", json!({"ids": [linked, embedded]})).unwrap();
    assert_eq!(app.run("links.copyInfo", json!({})).unwrap()["text"], "embedded.png\nlinked.png");
    assert_eq!(app.clipboard_out.take().as_deref(), Some("embedded.png\nlinked.png"));
    // `ids` in the order given, whatever is selected.
    app.run("select.none", json!({})).unwrap();
    let r = app.run("links.copyInfo", json!({"ids": [linked, embedded]})).unwrap();
    assert_eq!(r["names"], json!(["linked.png", "embedded.png"]));
    assert_eq!(app.clipboard_out.take().as_deref(), Some("linked.png\nembedded.png"));
    // Errors copy nothing.
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    app.run("select.none", json!({})).unwrap();
    for bad in
        [json!({"ids": [linked, rect]}), json!({"ids": [linked, 999_999]}), json!({"ids": "all"}), json!({"ids": [linked, -1]}), json!({"ids": []})]
    {
        assert!(app.run("links.copyInfo", bad.clone()).is_err(), "{bad}");
        assert!(app.clipboard_out.is_none(), "{bad}");
    }
    assert!(!crate::menus::enabled(&app, "links.copyInfo"));
    assert!(app.run("links.copyInfo", json!({})).is_err());
    assert!(app.clipboard_out.is_none());
}

/// A linked image kept only in a symbol's art has a row of its own: a click picks it in the panel
/// (the canvas selection is cleared), Link Info shows it, Ctrl/Cmd-click adds an image in the
/// layers, a change of the canvas selection drops the pick, and Go To clears the selection and
/// says it has no place on the canvas.
#[test]
fn a_link_inside_a_symbol_is_listed_and_picked_in_the_panel() {
    let dir = Folder::new("nested");
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let inside = dir.file("inside.png", &png(30, 20));
    let id = app.run("file.place", json!({"path": inside, "at": [100, 100]})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("symbol.new", json!({"name": "Mark", "ids": [id]})).unwrap();
    app.run("edit.clear", json!({"ids": selected(&app)})).unwrap();
    let outside = dir.file("layer.png", &png(20, 20));
    let layer = app.run("file.place", json!({"path": outside, "at": [300, 100]})).unwrap()["ids"][0].as_u64().unwrap();
    let list = app.run("links.list", json!({})).unwrap();
    let row = list["links"].as_array().unwrap().iter().find(|r| r["name"] == "inside.png").unwrap_or_else(|| panic!("{list}")).clone();
    assert_eq!(row["owner"]["kind"], "symbol", "{list}");
    let mut h = Panel::new(app, super::links::show);
    assert!(h.label_has_value("Dimensions", "20 × 20 px"), "Link Info of the selected image in the layers");
    h.click_with("inside.png", egui::Modifiers::NONE);
    assert!(selected(&h.app()).is_empty(), "the canvas can't select it");
    assert!(h.label_has_value("Dimensions", "30 × 20 px"), "Link Info of the symbol's image");
    // Copy Info without ids copies the row picked in the panel.
    assert!(crate::menus::enabled(&h.app(), "links.copyInfo"));
    assert_eq!(h.app().run("links.copyInfo", json!({})).unwrap()["text"], "inside.png");
    assert_eq!(h.app().clipboard_out.take().as_deref(), Some("inside.png"));
    h.click_with("layer.png", egui::Modifiers::COMMAND);
    assert_eq!(selected(&h.app()), [layer]);
    // Both rows are selected until the canvas selection changes: then the panel's pick goes too. The second click
    // comes after the double-click time, so it is a click of its own.
    h.advance(1.0);
    h.click_with("layer.png", egui::Modifiers::COMMAND);
    assert!(selected(&h.app()).is_empty());
    assert!(h.label_has_value("Dimensions", "30 × 20 px"), "the symbol's image is still picked");
    h.app().run("select.set", json!({"ids": [layer]})).unwrap();
    h.frame();
    assert!(h.label_has_value("Dimensions", "20 × 20 px"));
    h.app().run("select.set", json!({"ids": []})).unwrap();
    h.frame();
    assert!(!h.label_has_value("Dimensions", "30 × 20 px") && !h.label_has_value("Dimensions", "20 × 20 px"), "nothing is picked");
    // Go To clears the selection and says the link has no place on the canvas.
    h.app().run("select.set", json!({"ids": [layer]})).unwrap();
    let id = row["id"].as_u64().unwrap();
    let center = h.app().view().unwrap().center;
    let reply = h.app().run("ui.links.goTo", json!({"id": id})).unwrap();
    assert_eq!(reply, json!({"id": id, "onCanvas": false, "owner": row["owner"]}), "the caller learns it too");
    assert_eq!(h.app().view().unwrap().center, center);
    assert_eq!(h.app().ui.status, "The link is inside a symbol, graph design, pattern or opacity mask and has no place on the canvas");
    assert!(selected(&h.app()).is_empty(), "the image in the layers is no longer selected");

    h.app().run("links.embed", json!({"ids": [id]})).unwrap();
    h.frame();
    h.click_with("inside.png", egui::Modifiers::NONE);
    let picker = crate::tests::picks::scripted(&mut h.app());
    super::links::run(&mut h.app(), "ui.links.unembed", &json!({})).unwrap().unwrap();
    let path = dir.0.join("unembedded.png").to_string_lossy().into_owned();
    picker.answer_saved(&path, None);
    crate::tests::picks::poll(&mut h.app(), &crate::testing::ui_context());
    let info = h.app().run("links.info", json!({"id": id})).unwrap();
    assert_eq!(info["path"], path.as_str(), "{}", h.app().ui.status);
}

/// The tooltip of a row outside the layer tree says where the image is stored, so two rows of the
/// same file in different symbols or masks can be told apart.
#[test]
fn a_nested_rows_tooltip_names_what_holds_it() {
    let tip = |owner: serde_json::Value, mask: Option<&str>| {
        let row = json!({"id": 9, "name": "a.png", "status": "ok", "path": "/x/a.png", "owner": owner});
        super::links::status_tip(&row, mask.map(str::to_string))
    };
    assert_eq!(tip(json!({"kind": "symbol", "name": "Mark"}), None), "Linked: /x/a.png\nSymbols: Mark");
    assert_eq!(tip(json!({"kind": "pattern", "name": "Dots"}), None), "Linked: /x/a.png\nPattern: Dots");
    assert_eq!(tip(json!({"kind": "graphDesign", "name": "Bar"}), None), "Linked: /x/a.png\nGraph Design: Bar");
    assert_eq!(tip(json!({"kind": "brush", "name": "Leaf", "index": 2}), None), "Linked: /x/a.png\nBrushes: Leaf");
    assert_eq!(tip(json!({"kind": "layers", "maskOf": 7}), Some("<Ellipse>")), "Linked: /x/a.png\nOpacity Mask: <Ellipse>");
    assert_eq!(tip(json!({"kind": "symbol", "name": "Mark", "maskOf": 7}), None), "Linked: /x/a.png\nSymbols: Mark\nOpacity Mask: 7");
    // A row in the layers says only that it is linked and its file.
    let row = json!({"id": 9, "name": "a.png", "status": "ok", "path": "/x/a.png"});
    assert_eq!(super::links::status_tip(&row, None), "Linked: /x/a.png");
    // The labels take the UI language's colon (#7991).
    let fr = crate::i18n::Lang::from_code("fr").unwrap();
    crate::i18n::set_current(fr);
    let french = tip(json!({"kind": "symbol", "name": "Mark", "maskOf": 7}), None);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let [linked, symbols, mask] = ["Linked", "Symbols", "Opacity Mask"].map(|word| crate::i18n::tr(fr, word));
    assert_eq!(french, format!("{linked}\u{a0}: /x/a.png\n{symbols}\u{a0}: Mark\n{mask}\u{a0}: 7"));
}

/// The tooltip of an image in the opacity mask of an object inside a symbol names that object,
/// which the panel finds among the objects it collected with the list.
#[test]
fn a_mask_rows_tooltip_names_its_object_inside_a_symbol() {
    let dir = Folder::new("mask-owner");
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    let mask = dir.file("mask.png", &png(20, 20));
    let mask = app.run("file.place", json!({"path": mask, "at": [40, 40]})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("transparency.makeOpacityMask", json!({"ids": [rect, mask]})).unwrap();
    app.run("symbol.new", json!({"name": "Mark", "ids": [rect]})).unwrap();
    app.run("edit.clear", json!({"ids": selected(&app)})).unwrap();
    let list = app.run("links.list", json!({})).unwrap();
    let row = list["links"].as_array().unwrap().iter().find(|r| r["name"] == "mask.png").unwrap_or_else(|| panic!("{list}")).clone();
    assert_eq!(row["owner"]["kind"], "symbol", "{list}");
    let owner = vectorcraft_doc::NodeId(row["owner"]["maskOf"].as_u64().unwrap_or_else(|| panic!("{list}")));
    let doc = app.session.active().unwrap().doc.clone();
    assert!(doc.node(owner).is_none(), "the masked object is outside the layer tree");
    let name = super::layers::shown_name(&app, doc.stored_node(owner).unwrap().0, crate::i18n::current());
    let h = rig(app);
    let found = h.state().ui.links.cache.nested_node(owner.0).map(|n| super::layers::shown_name(h.state(), n, crate::i18n::current()));
    assert_eq!(found.as_deref(), Some(name.as_str()), "the panel collected the masked object with the list");
    let tip = super::links::status_tip(&row, found);
    assert!(tip.contains(&format!("Opacity Mask: {name}")), "{tip}");
}

/// The row of an image in a stored brush's art finds its object for the thumbnail, though that art
/// is set on the document only while a command uses it.
#[test]
fn a_row_in_a_stored_brushs_art_finds_its_object() {
    let dir = Folder::new("brush-art");
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let leaf = dir.file("leaf.png", &png(30, 20));
    let id = app.run("file.place", json!({"path": leaf, "at": [100, 100]})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("brush.new", json!({"type": "scatter", "name": "Leaf", "ids": [id]})).unwrap();
    app.run("edit.clear", json!({"ids": [id]})).unwrap();
    let list = app.run("links.list", json!({})).unwrap();
    let row = list["links"].as_array().unwrap().iter().find(|r| r["name"] == "leaf.png").unwrap_or_else(|| panic!("{list}")).clone();
    assert_eq!(row["owner"]["kind"], "brush", "{list}");
    let row = row["id"].as_u64().unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert!(doc.mounted_art.is_empty(), "the brush's art is not set on the document");
    let found = super::links::stored_objects(doc, [row].into());
    assert_eq!(found.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [row]);
    assert!(matches!(found[0].1.kind, vectorcraft_doc::NodeKind::Image(_)), "{:?}", found[0].1.kind);
}

/// Each row's screen reader description says whether its image is linked, embedded or missing and names the page it
/// shows, and with any of the rows selected, so with its Link Info open, every control has a name and a value.
#[test]
fn rows_tell_a_screen_reader_their_status_and_page() {
    let dir = Folder::new("spoken-rows");
    let (mut app, linked, embedded) = app(&dir);
    let gone = dir.file("gone.png", &png(20, 20));
    let missing = app.run("file.place", json!({"path": gone, "at": [200, 50], "link": true})).unwrap()["ids"][0].as_u64().unwrap();
    std::fs::remove_file(gone).unwrap();
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let vectorcraft_doc::NodeKind::Image(image) = &mut doc.node_mut(vectorcraft_doc::NodeId(linked)).unwrap().kind else { panic!("not an image") };
    image.link.as_mut().unwrap().page = Some(3);

    let mut panel = Panel::new(app, super::links::show);
    for (id, name, says) in
        [(linked, "linked.png", ["Linked", "Page: 3"].as_slice()), (embedded, "embedded.png", &["Embedded"]), (missing, "gone.png", &["Missing"])]
    {
        panel.app().run("select.set", json!({"ids": [id]})).unwrap();
        panel.frame();
        assert!(panel.selected(name) && panel.shows("Dimensions"), "{name}: its row is selected and its Link Info is open");
        let description = panel.description(name).unwrap_or_default();
        assert!(says.iter().all(|part| description.contains(part)), "{name}: {description:?}");
        assert!(panel.unannounced().is_empty(), "{name}: {:?}", panel.unannounced());
    }
}

/// The rows of a linked and an embedded image in the layer tree find their objects, and their
/// thumbnails show the images.
#[test]
fn the_rows_of_images_in_the_layer_tree_have_thumbnails() {
    use craft::ui::primitives::textures::{ThumbRender, ThumbRequest, ThumbSource as _};
    let dir = Folder::new("tree-thumbs");
    let (app, linked, embedded) = app(&dir);
    let h = rig(app);
    let st = h.state().session.active().unwrap();
    let doc = std::sync::Arc::new(st.doc.clone());
    let cache = std::sync::Arc::clone(&h.state().ui.links.cache);
    let thumbs = super::layers::NodeThumbs::new(&doc, |id| cache.row_node(&doc, id));
    let request = ThumbRequest::for_cell(24.0, 1.0);
    for id in [linked, embedded] {
        let node = cache.row_node(&doc, vectorcraft_doc::NodeId(id)).unwrap_or_else(|| panic!("row {id} finds its object"));
        assert!(matches!(node.kind, vectorcraft_doc::NodeKind::Image(_)), "{:?}", node.kind);
        let key = super::layers::NodeThumb { uid: st.uid, node: vectorcraft_doc::NodeId(id) };
        match thumbs.render(&key, &request) {
            ThumbRender::Ready(img) => assert!(img.pixels.iter().any(|p| p.a() > 0), "row {id}'s thumbnail shows the image"),
            ThumbRender::Later(_) => {}
            _ => panic!("row {id}'s thumbnail is blank"),
        }
    }
}

/// #5236: with Preferences › File Handling › Use System Defaults for Edit Original off, Edit
/// Original opens a raster image in the app that made it, PhotoCraft, and falls back to the
/// system's default app when PhotoCraft isn't installed or the file isn't a raster image.
#[test]
fn edit_original_opens_raster_images_in_photocraft_without_system_defaults() {
    /// What each open asked for: (`true` for PhotoCraft, the path).
    type Opened = Rc<RefCell<Vec<(bool, String)>>>;
    let dir = Folder::new("with");
    let (mut app, linked, _) = app(&dir);
    let opened: Opened = Rc::default();
    let installed = Rc::new(Cell::new(true));
    let (o, w, i) = (opened.clone(), opened.clone(), installed.clone());
    app.services.open_file = Some(Box::new(move |p: &str| {
        o.borrow_mut().push((false, p.to_string()));
        Ok(())
    }));
    app.services.open_in_photocraft = Some(Box::new(move |p: &str| {
        if i.get() {
            w.borrow_mut().push((true, p.to_string()));
        }
        Ok(i.get())
    }));
    // On (the default): the system's app.
    let path = app.run("links.editOriginal", json!({"id": linked})).unwrap()["path"].as_str().unwrap().to_string();
    app.run("prefs.set", json!({"key": "editOriginalSystemDefaults", "value": false})).unwrap();
    app.run("links.editOriginal", json!({"id": linked})).unwrap();
    installed.set(false);
    app.run("links.editOriginal", json!({"id": linked})).unwrap();
    installed.set(true);
    // A file that isn't a raster image goes to the system's app.
    crate::io::open_original(&mut app, "links.editOriginal", "/Art/plan.emf").unwrap();
    assert_eq!(*opened.borrow(), [(false, path.clone()), (true, path.clone()), (false, path), (false, "/Art/plan.emf".to_string())]);
    // PhotoCraft failing to open it is said, not hidden behind the system's app.
    app.services.open_in_photocraft = Some(Box::new(|_: &str| Err("PhotoCraft didn't start".to_string())));
    assert!(app.run("links.editOriginal", json!({"id": linked})).is_err());
    assert_eq!(opened.borrow().len(), 4);
}

/// Edit Original hands only regular image and document files to the system's default app.
#[test]
fn edit_original_opens_image_and_document_files_only() {
    let dir = Folder::new("kinds");
    for f in [
        "photo.png",
        "Art.SVG",
        "scan.dib",
        "photo.PDD",
        "photo.JFIF",
        "run.exe",
        "run.bat",
        "photo.png.lnk",
        "page.hta",
        "app.desktop",
        "art.affinity",
        "scan.jpeg2000",
    ] {
        dir.file(f, b"");
    }
    for f in ["Tool.app", "folder.png"] {
        std::fs::create_dir_all(dir.0.join(f)).unwrap();
    }
    let ok = |f: &str| super::links::openable_original(&dir.0.join(f).to_string_lossy()).is_ok();
    assert!(ok("photo.png") && ok("Art.SVG"));
    assert!(ok("scan.dib") && ok("photo.PDD") && ok("photo.JFIF"), "BMP, Photoshop and JPEG files by their other names");
    // A format's id is not one of its extensions.
    for f in [
        "run.exe",
        "run.bat",
        "photo.png.lnk",
        "page.hta",
        "app.desktop",
        "art.affinity",
        "scan.jpeg2000",
        "Tool.app",
        "folder.png",
        "missing.png",
        "",
    ] {
        assert!(!ok(f), "{f}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.0.join("app.desktop"), dir.0.join("link.png")).unwrap();
        assert!(!ok("link.png"), "an image name linking to another kind of file");
        // The command refuses a linked image that became such a link, without opening anything.
        let (mut app, linked, _) = app(&dir);
        let opened: Rc<RefCell<Vec<String>>> = Rc::default();
        let o = opened.clone();
        app.services.open_file = Some(Box::new(move |p: &str| {
            o.borrow_mut().push(p.to_string());
            Ok(())
        }));
        let png = dir.0.join("linked.png");
        std::fs::remove_file(&png).unwrap();
        std::os::unix::fs::symlink(dir.0.join("app.desktop"), &png).unwrap();
        let e = app.run("links.editOriginal", json!({"id": linked})).unwrap_err();
        assert!(e.contains("image and document files only"), "{e}");
        assert!(opened.borrow().is_empty());
    }
}

#[test]
fn placement_options_dialog_sets_the_options() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog");
    let (app, linked, _) = app(&dir);
    let mut app = crate::testing::windowed(app);
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    assert!(crate::menus::enabled(&app, "ui.placementOptionsDialog"));
    app.run("ui.placementOptionsDialog", json!({})).unwrap();
    let open = open_dialogs(&app);
    assert_eq!(open.len(), 1, "the dialog is open");
    // PLAN: assumed `placement_options::ALIGN` names the reference points in the order of the
    // dialog's `align` index (files-w22).
    let align = crate::dialogs::placement_options::ALIGN.iter().position(|a| *a == "bottomRight").unwrap();
    answer_dialog(&mut app, open[0].id, &[("preserve", json!("fit")), ("align", json!(align))], true);
    assert!(open_dialogs(&app).is_empty(), "OK closes the dialog");
    let r = app.run("links.placementOptions", json!({"ids": [linked]})).unwrap();
    assert_eq!(r["placement"], json!({"preserve": "fit", "align": "bottomRight", "clip": false}));
}

/// Placement Options opens for the selected canvas image after a picked symbol image is deleted.
#[test]
fn placement_options_dialog_skips_a_deleted_symbol_image() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-deleted-symbol");
    let (mut app, linked, embedded) = app(&dir);
    app.run("symbol.new", json!({"name": "Mark", "ids": [linked]})).unwrap();
    app.run("edit.clear", json!({"ids": selected(&app)})).unwrap();
    let list = app.run("links.list", json!({})).unwrap();
    let row = list["links"].as_array().unwrap().iter().find(|row| row["owner"]["kind"] == "symbol").unwrap();
    let id = row["id"].as_u64().unwrap();
    let mut panel = Panel::new(app, super::links::show);
    panel.click_with("linked.png", egui::Modifiers::NONE);
    panel.click_with("embedded.png", egui::Modifiers::COMMAND);

    let mut app = panel.app();
    assert_eq!(selected(&app), [embedded]);
    app.run("symbol.delete", json!({"name": "Mark"})).unwrap();
    assert_eq!(selected(&app), [embedded]);
    assert_eq!(super::links::selected_rows_of_app(&app), [embedded], "{id} is gone");
    app.run("ui.placementOptionsDialog", json!({})).unwrap();
    let open = open_dialogs(&app);
    assert_eq!(open.len(), 1, "the dialog is open");
    answer_dialog(&mut app, open[0].id, &[("preserve", json!("fit"))], true);
    assert_eq!(preserve_of(&mut app, embedded), json!("fit"));
}

/// A Links panel with the image of the symbol "Mark" picked and nothing selected on the canvas.
fn app_with_a_symbol_image_picked(dir: &Folder) -> (Panel, u64, u64) {
    let (mut app, linked, embedded) = app(dir);
    app.run("symbol.new", json!({"name": "Mark", "ids": [linked]})).unwrap();
    app.run("edit.clear", json!({"ids": selected(&app)})).unwrap();
    let list = app.run("links.list", json!({})).unwrap();
    let row = list["links"].as_array().unwrap().iter().find(|row| row["owner"]["kind"] == "symbol").unwrap();
    let id = row["id"].as_u64().unwrap();
    let mut panel = Panel::new(app, super::links::show);
    panel.click_with("linked.png", egui::Modifiers::NONE);
    {
        let app = panel.app();
        assert_eq!((selected(&app), super::links::selected_rows_of_app(&app)), (Vec::<u64>::new(), vec![id]));
    }
    (panel, id, embedded)
}

/// With only a picked symbol image that has been deleted, Placement Options and Copy Info have nothing to act on and
/// are dimmed.
#[test]
fn a_deleted_symbol_image_leaves_no_links_row_to_act_on() {
    let dir = Folder::new("deleted-pick");
    let (panel, id, _) = app_with_a_symbol_image_picked(&dir);
    let mut app = panel.app();
    let commands = ["ui.placementOptionsDialog", "links.copyInfo"];
    assert_eq!(commands.map(|id| crate::menus::enabled(&app, id)), [true, true]);
    app.run("symbol.delete", json!({"name": "Mark"})).unwrap();
    assert!(selected(&app).is_empty());
    assert_eq!(commands.map(|id| crate::menus::enabled(&app, id)), [false, false]);
    app.run("edit.undo", json!({})).unwrap();
    assert!(app.run("links.info", json!({"id": id})).is_ok(), "undo restores the symbol image");
    assert!(super::links::selected_rows_of_app(&app).is_empty(), "undo leaves the restored row unpicked");
}

/// Reverting a saved drawing clears a picked symbol image even when the same image is in the saved file.
#[test]
fn reverting_a_document_drops_a_picked_symbol_image() {
    let dir = Folder::new("reverted-pick");
    let (panel, id, embedded) = app_with_a_symbol_image_picked(&dir);
    let mut app = panel.app();
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.0.join("saved.vectorcraft")})).unwrap();
    app.run("layer.setProps", json!({"id": embedded, "name": "Changed"})).unwrap();
    assert_eq!(super::links::selected_rows_of_app(&app), [id]);
    let before = app.session.active().unwrap().reverts;

    app.run("file.revert", json!({"confirmed": true})).unwrap();

    assert_ne!(app.session.active().unwrap().reverts, before);
    assert!(app.run("links.info", json!({"id": id})).is_ok(), "the saved drawing still has the symbol image");
    assert!(super::links::selected_rows_of_app(&app).is_empty());
}

/// A change of the canvas selection drops the picked symbol image while the panel is closed: going back to the earlier
/// selection does not bring it back.
#[test]
fn a_selection_change_drops_a_picked_symbol_image_with_the_panel_closed() {
    let dir = Folder::new("dropped-pick");
    let (panel, _, embedded) = app_with_a_symbol_image_picked(&dir);
    let mut app = panel.app();
    app.run("select.set", json!({"ids": [embedded]})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    assert!(super::links::selected_rows_of_app(&app).is_empty());
    assert!(!crate::menus::enabled(&app, "ui.placementOptionsDialog"));
}

#[test]
fn replace_image_uses_browser_picker_bytes_and_fits_them_in_one_undo_step() {
    use crate::tests::picks::{poll, scripted_browser};
    use craft_geom::Rect;
    use vectorcraft_doc::{NodeId, NodeKind};

    let dir = Folder::new("replace-browser-bytes");
    let (mut app, linked, _) = app(&dir);
    let before = app.session.doc().unwrap().doc.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    let journal = app.session.journal.len();
    let picker = scripted_browser(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let bytes = png(10, 20);

    super::links::replace(&mut app, vec![linked]);
    assert_eq!(picker.requests().len(), 1);
    picker.answer_contents(&[("replacement.png", &bytes)]);
    poll(&mut app, &ctx);

    let state = app.session.doc().unwrap();
    let NodeKind::Image(image) = &state.doc.node(NodeId(linked)).unwrap().kind else { panic!("replacement must keep the image's id") };
    assert_eq!((image.width, image.height), (10, 20));
    assert!(image.link.is_none(), "browser file contents are embedded");
    assert_eq!(state.doc.images[&image.key].bytes.as_slice(), bytes);
    let bounds = image.xf.transform_rect_bbox(Rect::new(0.0, 0.0, 10.0, 20.0));
    assert_eq!((bounds.width(), bounds.height()), (100.0, 200.0), "fit in the old 300 by 200 bounds");
    assert_eq!(state.history.undo.len(), undo + 1);
    assert_eq!(app.session.journal.get(journal).map(|(command, _)| command.as_str()), Some("links.replaceEmbedded"));

    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc, before);
}

#[test]
fn replace_image_with_a_desktop_path_remains_linked() {
    use crate::tests::picks::{poll, scripted};
    use vectorcraft_doc::{NodeId, NodeKind};

    let dir = Folder::new("replace-desktop-path");
    let (mut app, _, embedded) = app(&dir);
    let path = dir.file("replacement.png", &png(10, 20));
    let picker = scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();

    super::links::replace(&mut app, vec![embedded]);
    picker.answer(&[&path]);
    poll(&mut app, &ctx);

    let state = app.session.doc().unwrap();
    let NodeKind::Image(image) = &state.doc.node(NodeId(embedded)).unwrap().kind else { panic!("replacement must keep the image's id") };
    assert_eq!((image.width, image.height), (10, 20));
    assert_eq!(image.link.as_ref().unwrap().path, path);
}

/// The Links panel's Embed and Break Link leave images placed from DCS files out: with a DCS image
/// and a linked image selected, each embeds the linked one and leaves the DCS image linked; with
/// only the DCS image selected, its row menu's Embed Image is unavailable.
#[test]
fn links_panel_leaves_dcs_images_out_of_embed() {
    let dir = Folder::new("dcs-links-panel");
    let placed = Cell::new(0);
    let setup = || {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        placed.set(placed.get() + 1);
        let dcs = dir.file(&format!("plates-{}.eps", placed.get()), &dcs_file());
        let dcs = app.run("file.place", json!({"path": dcs, "at": [50, 50]})).unwrap()["ids"][0].as_u64().unwrap();
        let png = dir.file(&format!("other-{}.png", placed.get()), &png(30, 20));
        let linked = app.run("file.place", json!({"path": png, "at": [200, 50]})).unwrap()["ids"][0].as_u64().unwrap();
        app.run("select.set", json!({"ids": [dcs, linked]})).unwrap();
        (app, dcs, linked)
    };
    for (how, act) in [("Embed", "ui.links.embed"), ("Break Link", "")] {
        let (app, dcs, linked) = setup();
        let mut h = Panel::new(app, super::links::show);
        if act.is_empty() {
            h.click(how);
        } else {
            super::links::run(&mut h.app(), act, &json!({})).expect("a panel command").unwrap();
            h.frame();
        }
        let mut app = h.app();
        assert!(is_embedded(&mut app, linked), "{how}: the linked image is embedded");
        assert!(!is_embedded(&mut app, dcs), "{how}: the DCS image stays linked");
    }
    let (mut app, dcs, _) = setup();
    app.run("select.set", json!({"ids": [dcs]})).unwrap();
    let mut h = Panel::new(app, super::links::show);
    h.secondary_click(&format!("plates-{}.eps", placed.get()));
    assert!(!h.menu_item_enabled("Embed Image"), "one DCS image");
}

/// A file that only the writer finds at the name picked for Unembed… is kept until the replace question's
/// OK, and the image stays embedded until then.
#[test]
fn unembed_asks_about_a_file_that_only_its_writer_finds() {
    use crate::tests::picks::{answer_replace, poll, replace_asked, scripted};

    let dir = Folder::new("unembed-writer");
    let (mut app, _, embedded) = app(&dir);
    let picker = scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    // The file is not there yet when the save panel's answer is checked.
    app.services.exists = Some(std::sync::Arc::new(|_: &str| false));
    let path = dir.file("late.png", b"another program's file");
    for proceed in [false, true] {
        super::links::unembed(&mut app, embedded, "embedded.png").unwrap();
        let status = app.ui.status.clone();
        picker.answer_saved(&path, None);
        poll(&mut app, &ctx);
        assert_eq!(replace_asked(&app).as_deref(), Some("late.png"), "{}", app.ui.status);
        assert_eq!(app.ui.status, status);
        assert!(is_embedded(&mut app, embedded));
        answer_replace(&mut app, proceed);
        assert_eq!(std::fs::read(&path).unwrap() == b"another program's file", !proceed, "{}", app.ui.status);
        assert_eq!(is_embedded(&mut app, embedded), !proceed);
    }
}

/// Unembed… acts on several selected embedded images: it asks for one folder, writes a file for
/// each image there and links each one to its file. Cancellation and picker failure leave both
/// images embedded, and picker failure appears in the status bar.
#[test]
fn unembed_writes_several_images_to_one_picked_folder() {
    let dir = Folder::new("unembed-several");
    let (mut app, _, embedded) = app(&dir);
    let c = dir.file("other.png", &png(30, 10));
    let other = app.run("file.place", json!({"path": c, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    use crate::tests::picks::{poll, scripted};
    assert!(super::links::can_unembed(&app, 1));
    assert!(!super::links::can_unembed(&app, 0));
    let out = dir.0.join("out");
    std::fs::create_dir_all(&out).unwrap();
    // PLAN: assumed `scripted` and `poll` of fl.A20 live in `crate::tests::picks`.
    let picker = scripted(&mut app);
    let ctx = crate::testing::ui_context();
    assert!(super::links::can_unembed(&app, 2));
    // No folder picked: nothing written or linked.
    assert_eq!(super::links::unembed_several(&mut app, vec![embedded, other]).unwrap(), json!({"pending": "fileDialog"}));
    picker.cancel();
    poll(&mut app, &ctx);
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
    assert_eq!(app.run("links.info", json!({"id": embedded})).unwrap()["status"], "embedded");

    let pending = app.run("ui.links.unembed", json!({"ids": [embedded, other]})).unwrap();
    assert_eq!(pending, json!({"pending": "fileDialog"}));
    assert_eq!(picker.requests().last().unwrap().kind, craft::host::PickKind::Folder);
    picker.fail("The folder dialog could not open.");
    poll(&mut app, &ctx);
    assert_eq!(app.ui.status, "The folder dialog could not open.");
    assert!(is_embedded(&mut app, embedded));
    assert!(is_embedded(&mut app, other));

    let picked = out.to_string_lossy().into_owned();
    assert_eq!(super::links::unembed_several(&mut app, vec![embedded, other]).unwrap(), json!({"pending": "fileDialog"}));
    picker.answer(&[picked.as_str()]);
    poll(&mut app, &ctx);
    for (id, name) in [(embedded, "embedded.png"), (other, "other.png")] {
        let info = app.run("links.info", json!({"id": id})).unwrap();
        assert_eq!(info["path"], out.join(name).to_string_lossy().as_ref(), "{info}");
    }
    assert_eq!(app.ui.status, format!("Unembedded 2 images to {picked}"));
}

/// The menu command carries the embedded rows it was built for and acts on those IDs.
#[test]
fn unembed_menu_command_uses_its_ids() {
    use crate::tests::picks::{poll, scripted};
    use craft::ui::menu::PanelRow;
    let dir = Folder::new("unembed-menu-ids");
    let (mut app, linked, embedded) = app(&dir);
    let path = dir.file("other.png", &png(30, 10));
    let other = app.run("file.place", json!({"path": path, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("select.set", json!({"ids": [embedded]})).unwrap();
    let panel = Panel::new(app, super::links::show);
    let mut app = panel.app();
    let command = super::links::menu_rows(&app)
        .into_iter()
        .find_map(|row| match row {
            PanelRow::Command(c) if c.id == "ui.links.unembed" => Some(c),
            _ => None,
        })
        .unwrap();
    assert_eq!(command.params, json!({"ids": [embedded]}));
    let picker = scripted(&mut app);
    app.run("select.set", json!({"ids": [embedded, other]})).unwrap();

    // Show filters apply to both embedded images alike. Keep the menu command's original subset.
    for invalid in [json!(null), json!(embedded), json!([embedded, "not an id"])] {
        let result = app.run(&command.id, json!({"ids": invalid}));
        assert!(result.unwrap_err().contains("`ids` must be an array of object ids"));
    }
    let missing = u64::MAX;
    for (invalid, error) in [
        (json!([]), "select an embedded image to unembed".to_string()),
        (json!([embedded, missing, linked]), format!("object {missing} is not an embedded image")),
        (json!([embedded, linked, missing]), format!("object {linked} is not an embedded image")),
        (json!([embedded, embedded, missing]), format!("embedded image {embedded} is listed more than once")),
    ] {
        assert_eq!(app.run(&command.id, json!({"ids": invalid})).unwrap_err(), error);
    }
    assert!(picker.requests().is_empty());
    app.run(&command.id, command.params).unwrap();
    assert_eq!(picker.requests()[0].kind, craft::host::PickKind::Save);
    let output = dir.0.join("unembedded.png");
    picker.answer_saved(output.to_str().unwrap(), None);
    poll(&mut app, panel.ctx());

    assert!(!is_embedded(&mut app, embedded));
    assert!(is_embedded(&mut app, other));
}

/// In an app that never drew the panel, Unembed… takes the selected images in the order the panel lists them, from the top
/// layer down or as the chosen sort orders them, and given ids in their own order. The first of two images with one file
/// name gets the plain name.
#[test]
fn unembed_names_files_in_the_panels_row_order() {
    use crate::tests::picks::{poll, scripted};
    for (explicit_ids, sort, below_is_first) in [(false, None, false), (false, Some("name"), true), (true, None, true)] {
        let dir = Folder::new("unembed-order");
        let (mut app, _, below) = app(&dir);
        let path = dir.0.join("embedded.png");
        let above = app.run("file.place", json!({"path": path, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
        // Two names with the file name `photo.png`.
        for (id, name) in [(below, "a/photo"), (above, "b/photo")] {
            app.run("layer.setProps", json!({"id": id, "name": name})).unwrap();
        }
        if let Some(sort) = sort {
            app.run("ui.links.sort", json!({"sort": sort})).unwrap();
        }
        let out = dir.0.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let picker = scripted(&mut app);
        app.run("select.set", json!({"ids": [below, above]})).unwrap();
        let params = if explicit_ids { json!({"ids": [below, above]}) } else { json!({}) };
        let expected_order = if below_is_first { [below, above] } else { [above, below] };
        super::links::run(&mut app, "ui.links.unembed", &params).unwrap().unwrap();
        picker.answer(&[out.to_string_lossy().as_ref()]);
        poll(&mut app, &crate::testing::ui_context());
        let plain = out.join("photo.png");
        let paths = expected_order.map(|id| app.run("links.info", json!({"id": id})).unwrap()["path"].as_str().map(std::path::PathBuf::from));
        assert_eq!(paths[0].as_ref(), Some(&plain), "{params}, {sort:?}: {paths:?}");
        assert!(paths[1].as_ref().is_some_and(|path| *path != plain && path.starts_with(&out)), "{params}, {sort:?}: {paths:?}");
    }
}

/// Before a sort is chosen the panel lists the images as `links.list` does without one, in document order.
#[test]
fn the_panel_lists_the_images_before_a_sort_is_chosen() {
    let dir = Folder::new("list-unsorted");
    let (mut app, linked, embedded) = app(&dir);
    let ids = |list: serde_json::Value| list["links"].as_array().unwrap().iter().map(|row| row["id"].as_u64().unwrap()).collect::<Vec<_>>();
    let mut options = super::links::Options::default();
    let shown = ids(app.session.links_view_list(&options.list_params()).unwrap());
    assert_eq!(shown, ids(app.run("links.list", json!({})).unwrap()));
    options.sort = Some("name");
    let sorted = ids(app.session.links_view_list(&options.list_params()).unwrap());
    assert_eq!(sorted, [embedded, linked], "embedded.png comes before linked.png");
    assert_eq!(shown.len(), sorted.len());
}

/// Unembed… gives the plain file name to the first image in the panel's displayed sort order
/// when the selection also includes a linked image hidden by the Show filter.
#[test]
fn unembed_names_files_in_the_panels_cached_sort_order() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("unembed-sorted");
    let (mut app, linked, below) = app(&dir);
    let path = dir.0.join("embedded.png");
    let above = app.run("file.place", json!({"path": path, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    // Name sorting puts the lower image first. Both names produce embedded.png from the stored PNG format.
    app.run("layer.setProps", json!({"id": above, "name": "embedded.z"})).unwrap();
    app.run("select.set", json!({"ids": [above, below, linked]})).unwrap();
    super::links::run(&mut app, "ui.links.sort", &json!({"sort": "name"})).unwrap().unwrap();
    super::links::run(&mut app, "ui.links.show", &json!({"show": "embedded"})).unwrap().unwrap();
    let out = dir.0.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let picker = scripted(&mut app);
    let panel = Panel::new(app, super::links::show);
    let mut app = panel.app();
    super::links::run(&mut app, "ui.links.unembed", &json!({})).unwrap().unwrap();
    picker.answer(&[out.to_string_lossy().as_ref()]);
    poll(&mut app, panel.ctx());
    let plain = out.join("embedded.png");
    let paths = [below, above].map(|id| app.run("links.info", json!({"id": id})).unwrap()["path"].as_str().map(std::path::PathBuf::from));
    assert_eq!(paths[0].as_ref(), Some(&plain), "the first sorted row keeps the name: {paths:?}");
    assert!(paths[1].as_ref().is_some_and(|path| *path != plain && path.starts_with(&out)), "{paths:?}");
}

/// On the web, an embedded image whose pixels are not in the document downloads nothing, and the command fails with
/// the reason.
#[test]
fn unembed_fails_without_downloading_an_image_that_has_no_pixels() {
    let dir = Folder::new("unembed-no-pixels");
    let (mut app, _, embedded) = app(&dir);
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).images.clear();
    let downloaded = Rc::new(Cell::new(false));
    let called = Rc::clone(&downloaded);
    app.services.download = Some(Box::new(move |_, _| {
        called.set(true);
        Ok(())
    }));
    app.run("select.set", json!({"ids": [embedded]})).unwrap();
    let error = app.session.execute("links.unembed", &json!({"id": embedded})).unwrap_err();

    let result = super::links::run(&mut app, "ui.links.unembed", &json!({})).unwrap();

    assert_eq!(result.unwrap_err(), error.to_string());
    assert!(!downloaded.get());
}

/// On the web, Unembed fails when a download can't start. One failed download of several does not stop the others, and
/// the error counts it.
#[test]
fn unembed_fails_when_a_download_cannot_start() {
    let dir = Folder::new("unembed-blocked");
    let (mut app, _, embedded) = app(&dir);
    let path = dir.file("other.png", &png(30, 10));
    let other = app.run("file.place", json!({"path": path, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let names = Rc::clone(&asked);
    app.services.download = Some(Box::new(move |name, _| {
        names.borrow_mut().push(name.to_string());
        if name == "other.png" { Err("downloads are blocked".to_string()) } else { Ok(()) }
    }));
    let duplicate = super::links::run(&mut app, "ui.links.unembed", &json!({"ids": [embedded, embedded]})).unwrap();
    assert_eq!(duplicate.unwrap_err(), format!("embedded image {embedded} is listed more than once"));
    assert!(asked.borrow().is_empty());

    let mut unembed = |ids: &[u64]| {
        app.run("select.set", json!({"ids": ids})).unwrap();
        super::links::run(&mut app, "ui.links.unembed", &json!({})).unwrap()
    };
    assert_eq!(unembed(&[other]).unwrap_err(), "downloads are blocked");
    assert_eq!(unembed(&[other, embedded]).unwrap_err(), "1 of 2 images were not downloaded: downloads are blocked");
    assert_eq!(*asked.borrow(), ["other.png", "other.png", "embedded.png"]);
    assert!(unembed(&[embedded]).unwrap().is_null());
}

/// Unembed says that it can't ask when the app's own file service has a picker but the window has none.
#[test]
fn unembed_fails_when_the_window_has_no_file_service() {
    let dir = Folder::new("unembed-no-window");
    let (mut app, _, embedded) = app(&dir);
    let picker = crate::tests::picks::scripted(&mut app);
    app.ui_ctx = None;
    app.run("select.set", json!({"ids": [embedded]})).unwrap();
    let result = super::links::run(&mut app, "ui.links.unembed", &json!({})).unwrap();
    assert_eq!((result.unwrap_err().as_str(), picker.requests().len()), ("No file picker is available.", 0));
}

/// Unembed needs a save picker for one image and a folder picker for several.
#[test]
fn unembed_requires_a_picker_for_one_or_several_embedded_images() {
    let dir = Folder::new("unembed-no-picker");
    let (mut app, _, embedded) = app(&dir);
    let path = dir.file("other.png", &png(30, 10));
    let other = app.run("file.place", json!({"path": path, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    assert!(!super::links::can_unembed(&app, 2));
    for ids in [vec![embedded], vec![embedded, other]] {
        app.run("select.set", json!({"ids": ids})).unwrap();
        let result = super::links::run(&mut app, "ui.links.unembed", &json!({})).unwrap();
        assert_eq!(result.unwrap_err(), "No file picker is available.");
    }
}

/// The single-image action shared by Properties and the Control bar reports a missing picker.
#[test]
fn image_unembed_action_requires_a_picker() {
    let dir = Folder::new("unembed-action-no-picker");
    let (app, _, embedded) = app(&dir);
    let mut app = crate::testing::windowed(app);
    craft::host::Host::clone(&app.host).install(app.ui_ctx.as_ref().unwrap());
    assert!(!app.files_host().files().can_pick());

    crate::place::LinkAction::Unembed.run(&mut app, embedded, "embedded.png");

    assert_eq!(app.ui.status, "No file picker is available.");
    assert!(is_embedded(&mut app, embedded));
}

/// In the document portal, which takes only the name its save panel answered, Unembed… writes
/// nothing under a name it had to complete (`photo` for a PNG): the panel opens again in the answer's
/// folder suggesting `photo.png`, and its answer is written and linked.
#[test]
fn unembed_asks_again_for_a_name_the_document_portal_did_not_grant() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("unembed-portal");
    let (mut app, _, embedded) = app(&dir);
    let picker = scripted(&mut app);
    let ctx = crate::testing::ui_context();
    let portal = "/run/user/1000/doc/a1b2c3d4";
    assert_eq!(super::links::unembed(&mut app, embedded, "embedded.png").unwrap(), json!({"pending": "fileDialog"}));
    picker.answer_saved(&format!("{portal}/photo"), None);
    poll(&mut app, &ctx);
    assert_eq!(app.run("links.info", json!({"id": embedded})).unwrap()["status"], "embedded", "nothing is written or linked");
    let requests = picker.requests();
    let [_, again] = requests.as_slice() else { panic!("the save panel opens again: {requests:?}") };
    assert_eq!(again.file_name.as_deref(), Some("photo.png"));
    assert_eq!(again.directory.as_deref(), Some(std::path::Path::new(portal)));
    assert!(app.ui.status.contains("photo.png"), "{}", app.ui.status);
    let granted = dir.0.join("photo.png").to_string_lossy().into_owned();
    picker.answer_saved(&granted, None);
    poll(&mut app, &ctx);
    assert_eq!(app.run("links.info", json!({"id": embedded})).unwrap()["path"], granted.as_str());
    assert_eq!(picker.requests().len(), 2, "a granted name is written without asking again");
}

/// A name typed without an extension that becomes the name of a file already there asks before
/// replacing it: Cancel writes and links nothing, and OK does.
#[test]
fn unembed_asks_before_an_added_extension_replaces_a_file() {
    use crate::tests::picks::{answer_replace, poll, replace_asked, scripted};
    let dir = Folder::new("unembed-replace");
    let (mut app, _, embedded) = app(&dir);
    let there = dir.file("photo.png", b"another file");
    app.services.exists = Some(std::sync::Arc::new(|p: &str| std::path::Path::new(p).exists()));
    let picker = scripted(&mut app);
    let ctx = crate::testing::ui_context();
    let typed = dir.0.join("photo").to_string_lossy().into_owned();
    for proceed in [false, true] {
        super::links::unembed(&mut app, embedded, "embedded.png").unwrap();
        picker.answer_saved(&typed, None);
        poll(&mut app, &ctx);
        assert_eq!(replace_asked(&app).as_deref(), Some("photo.png"));
        assert_eq!(std::fs::read(&there).unwrap(), b"another file", "nothing is written before the answer");
        answer_replace(&mut app, proceed);
        let info = app.run("links.info", json!({"id": embedded})).unwrap();
        assert_eq!(info["path"].as_str(), proceed.then_some(there.as_str()), "{}", app.ui.status);
        assert_eq!(std::fs::read(&there).unwrap() == b"another file", !proceed);
    }
}

/// The panel menu's Find in Folder… names the selected linked rows. With Show Missing hiding the selected image it
/// names none, which asks for the missing files, and before the panel has drawn it names the selected linked image.
#[test]
fn find_in_folder_names_the_selected_rows_that_the_panel_shows() {
    use craft::keymap::CommandRef;
    use craft::ui::menu::PanelRow;
    let has_row = |app: &VectorcraftApp, params: serde_json::Value| {
        let key = CommandRef::with_params("ui.findLinksInFolder", params).key();
        super::links::menu_rows(app).iter().any(|row| matches!(row, PanelRow::Command(c) if c.key() == key))
    };
    let dir = Folder::new("find-in-folder-rows");
    let (mut app, linked, _) = app(&dir);
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    assert!(has_row(&app, json!({"ids": [linked]})));
    let mut h = rig(app);
    assert!(has_row(h.state(), json!({"ids": [linked]})));
    command(&mut h, "ui.links.show", json!({"show": "missing"}));
    assert!(has_row(h.state(), json!({"ids": []})));
}

/// The replace question's OK writes nothing when, while it was open, an undo went to other art or the
/// image was replaced by one of another format, whose file has another name.
#[test]
fn unembed_writes_nothing_when_the_image_changes_under_its_replace_question() {
    use crate::tests::picks::{answer_replace, poll, replace_asked, scripted};
    let undo = "Choose the command again after Undo, Redo or a canceled edit.";
    for (name, says) in [("undo", undo), ("format", "The image changed: choose Unembed again")] {
        let dir = Folder::new(&format!("unembed-replace-{name}"));
        let (mut app, _, embedded) = app(&dir);
        let there = dir.file("photo.png", b"another file");
        let jpeg = dir.0.join("replacement.jpg").to_string_lossy().into_owned();
        app.session.execute("document.export", &json!({"format": "jpg", "path": jpeg})).unwrap();
        app.services.exists = Some(std::sync::Arc::new(|p: &str| std::path::Path::new(p).exists()));
        let picker = scripted(&mut app);
        super::links::unembed(&mut app, embedded, "embedded.png").unwrap();
        picker.answer_saved(dir.0.join("photo").to_str().unwrap(), None);
        poll(&mut app, &crate::testing::ui_context());
        assert_eq!(replace_asked(&app).as_deref(), Some("photo.png"), "{name}");
        if name == "undo" {
            app.session.execute("edit.undo", &json!({})).unwrap();
        } else {
            app.session.execute("links.relink", &json!({"ids": [embedded], "path": jpeg})).unwrap();
            app.session.execute("links.embed", &json!({"ids": [embedded]})).unwrap();
        }
        answer_replace(&mut app, true);
        assert_eq!(app.ui.status, says, "{name}");
        assert_eq!(std::fs::read(&there).unwrap(), b"another file", "{name}");
        assert!(!dir.0.join("photo.jpg").exists(), "{name}");
    }
}
