use craft::ui::dialog::dialog_id;
use serde_json::json;

use super::*;
use crate::VectorcraftApp;
use crate::tests::{panel_harness::Panel, picks::dialogs};
use craft::ui::contract::Role;
use std::collections::BTreeSet;
use vectorcraft_engine::Session;

fn add_raster(app: &mut VectorcraftApp) -> vectorcraft_doc::NodeId {
    add_raster_row(app, &[[200, 30, 90, 255], [20, 40, 220, 255]])
}

fn add_raster_row(app: &mut VectorcraftApp, rgba: &[[u8; 4]]) -> vectorcraft_doc::NodeId {
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let width = u32::try_from(rgba.len()).unwrap();
    let img = craft_image_codecs::Image::from_raw(
        width,
        1,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        rgba.as_flattened().to_vec(),
    )
    .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    app.session
        .edit("Place", |d, sel| {
            d.images.insert("pic".into(), vectorcraft_doc::ImageBlob::png(png));
            let id = d.alloc_id();
            let im = vectorcraft_doc::ImageObject {
                key: "pic".into(),
                width,
                height: 1,
                xf: Default::default(),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            d.insert(d.default_layer(), 0, vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im))))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap()
}

fn palette(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> &vectorcraft_doc::ImageBlob {
    let st = app.session.doc().unwrap();
    let vectorcraft_doc::NodeKind::Image(im) = &st.doc.node(id).unwrap().kind else { panic!("not an image") };
    &st.doc.images[&im.key]
}

/// The Reduction and Dither menus list their choices in the interface language.
#[test]
fn reductions_and_dithers_show_in_the_interface_language() {
    use crate::i18n::{Lang, LangExt, tr};

    let cs = Lang::from_code("cs").unwrap();
    let english = ["Selective", "Diffusion", "No Dither"];
    let [selective, diffusion, none] = english.map(|name| tr(cs, name));
    assert!(![selective, diffusion, none].iter().any(|name| english.contains(name)), "Czech has rows for the names");
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    add_raster(&mut app);
    app.session.prefs.interface_language = "cs".into();
    crate::i18n::set_current(cs);
    let mut panel = Panel::new(app, dialogs);
    panel.app().run("ui.indexedColorDialog", json!({})).unwrap();
    panel.frame();
    let names = [tl!("Reduction"), tl!("Dither")];
    let chosen = names.map(|name| panel.value_role(name, Role::COMBO_BOX));
    panel.click_role(names[1], Role::COMBO_BOX);
    let listed = panel.shows(none);
    crate::i18n::set_current(Lang::EN);

    assert_eq!(chosen.each_ref().map(Option::as_deref), [Some(selective), Some(diffusion)]);
    assert!(listed, "the Dither menu lists No Dither in Czech");
}

#[test]
fn indexed_color_form_edits_update_the_preview_and_confirmation() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = add_raster_row(&mut app, &[[200, 30, 90, 255], [20, 40, 220, 255], [220, 240, 70, 255]]);
    let original = palette(&app, id).rgba().unwrap().2;
    let undo = app.session.doc().unwrap().history.undo.len();
    let mut panel = Panel::new(app, dialogs);
    let black_and_white = |panel: &mut Panel| {
        panel.click_role("Reduction", Role::COMBO_BOX);
        panel.click("Black & White");
        panel.click_role("Dither", Role::COMBO_BOX);
        panel.click("No Dither");
    };

    panel.app().run("ui.indexedColorDialog", json!({})).unwrap();
    panel.frame();
    panel.click_at(panel.rect_role("Colors", Role::SPIN_BUTTON).center());
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("2");
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    let preview = palette(&panel.app(), id).rgba().unwrap().2;
    assert_eq!(preview.as_chunks::<4>().0.iter().collect::<BTreeSet<_>>().len(), 2);

    black_and_white(&mut panel);
    let preview = palette(&panel.app(), id).rgba().unwrap().2;
    assert_eq!(preview, [0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255]);
    panel.click("Cancel");
    assert_eq!(palette(&panel.app(), id).rgba().unwrap().2, original);
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo);

    panel.app().run("ui.indexedColorDialog", json!({})).unwrap();
    black_and_white(&mut panel);
    panel.click("OK");
    assert_eq!(palette(&panel.app(), id).rgba().unwrap().2, preview);
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo + 1);
}

#[test]
fn commits_the_chosen_palette_as_one_step() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let id = add_raster(&mut app);
    let undo = app.session.doc().unwrap().history.undo.len();
    app.run("ui.indexedColorDialog", json!({})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let host = app.dialogs().unwrap();
    let dialog = host.with(|h| h.open_dialogs().into_iter().next()).expect("the dialog is open").id;
    for (field, value) in [("reduction", "blackWhite"), ("dither", "none")] {
        host.with(|h| h.set_json_field(&ctx, dialog, field, json!(value))).unwrap();
    }
    // OK files the held answer, which the pump applies.
    host.with(|h| h.confirm_by_id(&ctx, dialog));
    crate::dialogs::host::pump(&mut app, &ctx);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    let blob = palette(&app, id);
    assert!(blob.indexed_png());
    assert_eq!(blob.rgba().unwrap().2, [0, 0, 0, 255, 0, 0, 0, 255], "black and white only");
}

#[test]
fn indexed_color_preview_and_ok_leave_the_other_drawings_pixels_unchanged() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let source = add_raster(&mut app);
    open(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let host = app.dialogs().unwrap();
    let id = dialog_id(KIND);
    host.with(|h| h.set_json_field(&ctx, id, "reduction", json!("blackWhite"))).unwrap();
    let other = add_raster(&mut app);
    host.with(|h| h.set_json_field(&ctx, id, "dither", json!("none"))).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(!palette(&app, other).indexed_png(), "the other drawing does not show the preview");
    host.with(|h| h.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(!palette(&app, other).indexed_png(), "the other drawing does not keep the preview");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);

    app.run("document.activate", json!({"index": 0})).unwrap();
    host.with(|h| h.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(palette(&app, source).indexed_png());
}

#[test]
fn indexed_color_preview_and_ok_leave_reloaded_pixels_unchanged() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let dir = vectorcraft_testkit::TempDir::new("indexed-color-image-revert");
    let image = add_raster(&mut app);
    app.run("file.saveAs", json!({"path": dir.join("raster.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [image.0]})).unwrap();
    open(&mut app);
    let st = app.session.active().unwrap();
    let version = (st.uid, st.reverts);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.uid, version.0);
    assert_ne!(st.reverts, version.1);
    let undo = st.history.undo.len();
    app.run("select.set", json!({"ids": [image.0]})).unwrap();
    let before = palette(&app, image).rgba().unwrap().2;

    let id = dialog_id(KIND);
    crate::tests::picks::answer_dialog(
        &mut app,
        id,
        &[("reduction", json!("blackWhite")), ("dither", json!("none")), ("preview", json!(true))],
        false,
    );
    assert_eq!(palette(&app, image).rgba().unwrap().2, before, "old Preview leaves the saved pixels in place");
    crate::tests::picks::answer_dialog(&mut app, id, &[("preview", json!(false))], true);
    assert_eq!(palette(&app, image).rgba().unwrap().2, before, "old OK leaves the saved pixels in place");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}
