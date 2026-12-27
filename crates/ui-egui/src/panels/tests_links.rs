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
    super::links::go_to(&mut h.app(), row["id"].as_u64().unwrap());
    assert_eq!(h.app().ui.status, "The link is inside a symbol, graph design, pattern or opacity mask and has no place on the canvas");
    assert!(selected(&h.app()).is_empty(), "the image in the layers is no longer selected");

    let id = row["id"].as_u64().unwrap();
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
    assert_eq!(tip(json!({"kind": "symbol", "name": "Mark"}), None), "/x/a.png\nSymbols: Mark");
    assert_eq!(tip(json!({"kind": "pattern", "name": "Dots"}), None), "/x/a.png\nPattern: Dots");
    assert_eq!(tip(json!({"kind": "graphDesign", "name": "Bar"}), None), "/x/a.png\nGraph Design: Bar");
    assert_eq!(tip(json!({"kind": "brush", "name": "Leaf", "index": 2}), None), "/x/a.png\nBrushes: Leaf");
    assert_eq!(tip(json!({"kind": "layers", "maskOf": 7}), Some("<Ellipse>")), "/x/a.png\nOpacity Mask: <Ellipse>");
    assert_eq!(tip(json!({"kind": "symbol", "name": "Mark", "maskOf": 7}), None), "/x/a.png\nSymbols: Mark\nOpacity Mask: 7");
    // A row in the layers says only its file.
    let row = json!({"id": 9, "name": "a.png", "status": "ok", "path": "/x/a.png"});
    assert_eq!(super::links::status_tip(&row, None), "/x/a.png");
    // The labels take the UI language's colon (#7991).
    let fr = crate::i18n::Lang::from_code("fr").unwrap();
    crate::i18n::set_current(fr);
    let french = tip(json!({"kind": "symbol", "name": "Mark", "maskOf": 7}), None);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (symbols, mask) = (crate::i18n::tr(fr, "Symbols"), crate::i18n::tr(fr, "Opacity Mask"));
    assert_eq!(french, format!("/x/a.png\n{symbols}\u{a0}: Mark\n{mask}\u{a0}: 7"));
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

#[test]
fn a_long_link_location_fits_the_minimum_width_float() {
    use crate::panel_docking::PANEL_MIN_WIDTH;
    use crate::tests::panel_harness::{Place, floated};

    let folder = Folder::new("location-width");
    let subfolder = folder.0.join("Überlagerung".repeat(5));
    std::fs::create_dir_all(&subfolder).unwrap();
    let path = subfolder.join("Éléments.png");
    std::fs::write(&path, png(30, 20)).unwrap();
    for locale in ["en", "fr", "de"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let placed = app.run("file.place", json!({"path": path, "at": [100, 100]})).unwrap();
        let info = app.run("links.info", json!({"id": placed["ids"][0]})).unwrap();
        let location = info["location"].as_str().unwrap();
        let names = ["Location", location, "Show in Folder"];
        app.services.reveal = Some(Box::new(|_| Ok(())));
        let panel = floated(app, "links", locale, Place::Floating(PANEL_MIN_WIDTH), &names);
        let past = panel.past_named(&names);
        assert!(past.is_empty(), "{locale} location row outside {:?}: {past:?}", panel.body);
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
    crate::io::open_original(&mut app, "/Art/plan.emf").unwrap();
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
fn placement_options_dialog_changes_nothing_when_a_link_it_opened_on_is_deleted() {
    use craft::ui::dialog::HeldOk;

    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-deleted");
    let (mut app, first, second) = two_links(&dir);
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("ui.placementOptionsDialog", json!({})).unwrap();
    let open = open_dialogs(&app);
    app.run("edit.clear", json!({})).unwrap();
    app.run("select.set", json!({"ids": [second]})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    answer_dialog(&mut app, open[0].id, &[("preserve", json!("fit"))], true);
    let refused = app.dialogs().unwrap().with(|h| matches!(h.held_state(open[0].id), Some(HeldOk::Refused(_))));
    assert!(refused, "OK is refused and the dialog stays open");
    assert_eq!(preserve_of(&mut app, second), json!("bounds"), "the selected image keeps its options");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "no undo step");
}

/// Placement Options opened on images whose options differ: OK sets only the fields picked in the dialog, and each
/// image keeps its own values for the others. Bounds, which has nothing to align or clip, keeps each image's alignment
/// and clip, and OK with nothing picked changes nothing.
#[test]
fn placement_options_dialog_keeps_the_options_that_differ() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-mixed");
    let (mut app, first, second) = two_links(&dir);
    app.run("links.placementOptions", json!({"ids": [first], "align": "topLeft"})).unwrap();
    app.run("links.placementOptions", json!({"ids": [second], "align": "bottomRight", "clip": true})).unwrap();
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let undo = steps(&app);
    let answer = |app: &mut VectorcraftApp, fields: &[(&str, serde_json::Value)]| {
        app.run("ui.placementOptionsDialog", json!({"ids": [first, second]})).unwrap();
        let open = open_dialogs(app);
        assert_eq!(open.len(), 1, "the dialog is open");
        let journal = app.session.journal.len();
        answer_dialog(app, open[0].id, fields, true);
        assert!(open_dialogs(app).is_empty(), "OK closes the dialog");
        if fields.is_empty() {
            assert_eq!(app.session.journal.len(), journal, "no command runs, so none is recorded");
        }
        [first, second].map(|id| app.run("links.placementOptions", json!({"ids": [id]})).unwrap()["placement"].clone())
    };

    let own = [json!({"preserve": "fill", "align": "topLeft", "clip": false}), json!({"preserve": "bounds", "align": "bottomRight", "clip": true})];
    assert_eq!(answer(&mut app, &[]), own, "nothing was picked");
    assert_eq!(steps(&app), undo, "nothing to undo");

    let bounds = [json!({"preserve": "bounds", "align": "topLeft", "clip": false}), own[1].clone()];
    assert_eq!(answer(&mut app, &[("preserve", json!("bounds"))]), bounds, "Bounds keeps each alignment and clip");
    assert_eq!(steps(&app), undo + 1, "one undo step");

    app.run("edit.undo", json!({})).unwrap();
    let top = [json!({"preserve": "fill", "align": "top", "clip": false}), json!({"preserve": "bounds", "align": "top", "clip": true})];
    assert_eq!(answer(&mut app, &[("align", json!(1))]), top, "only the alignment was picked");

    app.run("ui.placementOptionsDialog", json!({"ids": [first, second]})).unwrap();
    let fields = json!([{"field": "preserve", "value": "bounds"}, {"field": "align", "value": 0}]);
    let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"fields": fields}));
    assert_eq!(r["ok"], false, "`align` takes no input with Bounds set in the same request: {r}");
}

/// An alignment and a clip picked before Bounds are not saved: the two fields take no input with it.
#[test]
fn placement_options_dialog_with_bounds_keeps_the_alignment_and_the_clip() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-bounds");
    let (mut app, first, _) = two_links(&dir);
    app.run("ui.placementOptionsDialog", json!({"ids": [first]})).unwrap();
    let open = open_dialogs(&app);
    answer_dialog(&mut app, open[0].id, &[("align", json!(0)), ("clip", json!(true)), ("preserve", json!("bounds"))], true);
    let placement = app.run("links.placementOptions", json!({"ids": [first]})).unwrap()["placement"].clone();
    assert_eq!(placement, json!({"preserve": "bounds", "align": "center", "clip": false}));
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

/// An Unembed shortcut asks for a file or folder with the Links panel closed.
#[test]
fn a_key_on_unembed_asks_for_the_file_with_the_panel_closed() {
    use crate::tests::picks::{poll, scripted};
    use craft::host::PickKind;
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let dir = Folder::new("unembed-key");
    let (mut app, linked, embedded) = app(&dir);
    let picker = scripted(&mut app);
    let ctx = crate::testing::ui_context();
    let fired = Fired::new(craft::keymap::CommandRef::new("links.unembed"), FireSource::Key, FirePhase::Press, 0.0);
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    crate::shortcuts::run_fired(&mut app, &ctx, &fired);
    assert_eq!((picker.requests().len(), app.ui.status.as_str()), (0, "select an embedded image to unembed"));
    app.run("select.set", json!({"ids": [embedded]})).unwrap();
    crate::shortcuts::run_fired(&mut app, &ctx, &fired);
    assert_eq!(picker.requests().len(), 1, "{}", app.ui.status);
    assert_eq!(picker.requests()[0].file_name.as_deref(), Some("embedded.png"));
    picker.cancel();
    poll(&mut app, &ctx);

    let path = dir.file("other.png", &png(30, 10));
    let other = app.run("file.place", json!({"path": path, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("select.set", json!({"ids": [embedded, other]})).unwrap();
    crate::shortcuts::run_fired(&mut app, &ctx, &fired);
    assert_eq!(picker.requests().iter().map(|r| r.kind).collect::<Vec<_>>(), [PickKind::Save, PickKind::Folder]);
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

/// With no cached rows, Unembed… uses layer order by default and preserves explicit ID order.
#[test]
fn unembed_names_files_in_the_panels_row_order() {
    use crate::tests::picks::{poll, scripted};
    for explicit_ids in [false, true] {
        let dir = Folder::new("unembed-order");
        let (mut app, _, below) = app(&dir);
        let path = dir.0.join("embedded.png");
        let above = app.run("file.place", json!({"path": path, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
        let out = dir.0.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let picker = scripted(&mut app);
        app.run("select.set", json!({"ids": [below, above]})).unwrap();
        let (params, expected_order) = if explicit_ids { (json!({"ids": [below, above]}), [below, above]) } else { (json!({}), [above, below]) };
        super::links::run(&mut app, "ui.links.unembed", &params).unwrap().unwrap();
        picker.answer(&[out.to_string_lossy().as_ref()]);
        poll(&mut app, &crate::testing::ui_context());
        let plain = out.join("embedded.png");
        let paths = expected_order.map(|id| app.run("links.info", json!({"id": id})).unwrap()["path"].as_str().map(std::path::PathBuf::from));
        assert_eq!(paths[0].as_ref(), Some(&plain), "{params}: {paths:?}");
        assert!(paths[1].as_ref().is_some_and(|path| *path != plain && path.starts_with(&out)), "{params}: {paths:?}");
    }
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
