//! Export As, driven through the dialog host headlessly.

use std::cell::RefCell;
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::host::PickRequest;
use craft::ui::dialog::{DialogHost, DialogId, HeldOk};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::tests_picks::Picker;
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/dialogs/tests_export.rs");

#[test]
fn export_as_png_picks_the_file_then_shows_png_options() {
    let (mut app, written) = app(1);
    for (params, error) in [
        (json!({"exportSelection": "false"}), "`exportSelection` must be true or false"),
        (json!({"scale": "2"}), "`scale` must be a number"),
        (json!({"scale": -1, "ppi": 72}), "scale must be a positive number, not -1"),
        (json!({"ppi": 0}), "ppi must be a positive number, not 0"),
        // 72 times this scale is not a finite number.
        (json!({"scale": 3e306}), "scale is too large for a resolution: 3e306"),
    ] {
        assert_eq!(app.run("file.export.png", params), Err(error.into()));
        answer_saves(&mut app);
        assert_eq!(kind(&app), None, "{error}: no dialog opens");
    }
    app.run("file.export.png", json!({})).unwrap();
    answer_saves(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
    assert_eq!(fields(&app)["path"], "/out/Untitled-1.png");
    assert!(written.borrow().is_empty());
    cancel(&mut app);
    let r = app.run("file.export.png", json!({"path": "/x/a.png", "ppi": 144})).unwrap();
    assert_eq!(r["path"], "/x/a.png");
    assert_eq!(&written.borrow()[0].1[16..20], 120u32.to_be_bytes(), "60 pt at 144 ppi");
}

/// The pixel sizes that PNG Options shows in the accessibility tree.
fn sizes(app: &mut VectorcraftApp) -> Vec<String> {
    super::tests::settle(app);
    let out = super::tests::frame(app, vec![]);
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    nodes.iter().filter_map(|(_, node)| node.label()).filter(|label| label.ends_with(" px")).map(str::to_owned).collect()
}

/// An export makes at most 64 pixels per point, and PNG Options shows the pixel size that it makes, up to the limit and
/// past it.
#[test]
fn png_options_show_the_pixel_size_at_the_limit_of_the_export() {
    for (scale, size) in [(2, "120 × 80 px"), (64, "3840 × 2560 px"), (100, "3840 × 2560 px")] {
        let (mut app, _) = app(1);
        app.run("file.export.png", json!({"scale": scale})).unwrap();
        answer_saves(&mut app);
        assert_eq!(sizes(&mut app), [size], "scale {scale}");
    }
}

/// PNG Options' pixel size is in the window's accessibility tree, and it follows the resolution.
#[test]
fn png_options_name_the_pixel_size_in_the_accessibility_tree() {
    let (mut app, _) = app(1);
    app.run("file.export.png", json!({})).unwrap();
    answer_saves(&mut app);
    let at_72 = sizes(&mut app);
    assert_eq!(at_72, ["60 × 40 px"]);
    set(&mut app, "ppi", json!(144));
    assert_eq!(sizes(&mut app), ["120 × 80 px"]);
    for (field, value) in [("ppi", json!(0.5)), ("ppi", json!("300")), ("background", json!("mauve"))] {
        assert!(try_set(&mut app, field, value.clone()).is_err(), "{field} {value}");
    }
    assert_eq!(sizes(&mut app), ["120 × 80 px"], "a refused value leaves the resolution");
}

/// PNG Options' Resolution and Background Color, and PNG-8 Options' Matte: an entry highlighted with the arrow keys
/// changes no field, Escape closes the list with the dialog open and its fields as they were, and Enter applies the
/// entry.
#[test]
fn a_highlighted_raster_option_applies_only_once_it_is_chosen() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_engine::cmd::fileio::FORMATS;

    use crate::tests::panel_harness::Panel;

    for (id, name) in [("png", "Resolution:"), ("png", "Background Color:"), ("png8", "Matte:")] {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        let format = FORMATS.iter().find(|f| f.id == id).unwrap();
        super::png_options::open(&mut panel.app(), format, json!({"format": id, "path": format!("/out/a.{id}")}));
        panel.frame();
        panel.frame();
        let fields =
            |panel: &Panel| on_top(&panel.app(), |h, _, at| h.open_dialogs().into_iter().find(|d| d.id == at).and_then(|d| d.fields)).flatten();
        let before = fields(&panel);
        assert!(before.is_some(), "{id} options are open");
        panel.click_role(name, Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.frame();
        assert_eq!(fields(&panel), before, "a highlighted {name} entry changes no field");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(fields(&panel), before, "Escape closes the {name} list with the fields as they were");
        panel.click_role(name, Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let after = fields(&panel);
        assert!(after.is_some(), "Enter in the {name} list keeps the dialog open");
        assert_ne!(after, before, "Enter applies the {name} entry");
    }
}

/// In a drawing whose working space is wider than sRGB, the background swatch of PNG Options shows the color that the PNG
/// gets: the one that the dialog opened with, and one picked in its place.
#[test]
fn a_png_gets_the_background_that_its_options_show() {
    use craft::ui::contract::Role;
    use vectorcraft_color::{Color, cms};
    use vectorcraft_engine::cmd::fileio::FORMATS;

    use crate::tests::panel_harness::{Panel, previews_of};

    if !crate::testing::in_own_process("dialogs::tests_export::a_png_gets_the_background_that_its_options_show") {
        return;
    }
    let (mut app, written) = app(1);
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    let format = FORMATS.iter().find(|f| f.id == "png").unwrap();
    let stored = Color::from_hex("#2a7b9d").unwrap();
    assert_ne!(stored.to_rgba8(1.0), [0x2a, 0x7b, 0x9d, 0xff], "the stored numbers are not the numbers of the color on screen");
    for (picked, expected) in [(None, stored), (Some("#336699"), Color::from_display_rgb([0.2, 0.4, 0.6]))] {
        super::png_options::open(&mut panel.app(), format, json!({"format": "png", "path": "/out/a.png", "background": "#2a7b9d"}));
        panel.frame();
        panel.frame();
        if let Some(hex) = picked {
            panel.click_role("Background Color:", Role::COLOR_WELL);
            panel.frame();
            let answered = on_top(&panel.app(), |host, ctx, picker| {
                host.set_json_field(ctx, picker, "color", json!(hex)).unwrap();
                host.confirm_by_id(ctx, picker)
            });
            assert_eq!(answered, Some(true), "the color picker takes OK");
            panel.frame();
            panel.frame();
        }
        assert_eq!(previews_of(&mut panel, expected), 1, "the swatch for the picked color {picked:?}");
        // A held OK files its answer here (`false`): the first frame writes the file, the second closes the dialog.
        on_top(&panel.app(), |host, ctx, id| host.confirm_by_id(ctx, id)).expect("the options dialog is open");
        panel.frame();
        panel.frame();
        let (_, png) = written.borrow_mut().pop().expect("OK writes the PNG");
        assert_eq!(rgba(&png).get_pixel(0, 0).0, expected.to_rgba8(1.0), "the PNG for the picked color {picked:?}");
    }
}

/// OK in the color picker keeps the ink values of a background in PNG Options while it shows the same color, and replaces
/// them with another picked color.
#[test]
fn a_background_keeps_its_inks_until_another_color_is_picked() {
    use craft::ui::contract::Role;
    use vectorcraft_engine::cmd::fileio::FORMATS;

    use crate::tests::panel_harness::Panel;

    let (app, _) = app(1);
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    let format = FORMATS.iter().find(|f| f.id == "png").unwrap();
    let inks = json!({"c": 10, "m": 85, "y": 35, "k": 5});
    super::png_options::open(&mut panel.app(), format, json!({"format": "png", "path": "/out/a.png", "background": inks}));
    panel.frame();
    panel.frame();
    for (picked, expected) in [(None, inks), (Some("#336699"), json!("#336699"))] {
        panel.click_role("Background Color:", Role::COLOR_WELL);
        panel.frame();
        let answered = on_top(&panel.app(), |host, ctx, picker| {
            if let Some(hex) = picked {
                host.set_json_field(ctx, picker, "color", json!(hex)).unwrap();
            }
            host.confirm_by_id(ctx, picker)
        });
        assert_eq!(answered, Some(true), "the color picker takes OK");
        panel.frame();
        panel.frame();
        assert_eq!(fields(&panel.app())["background"], expected, "the picked color {picked:?}");
    }
}

/// Leaving PNG Options' Other resolution on text that is not a number cancels the typing, and the field goes back to
/// the resolution it had before it.
#[test]
fn a_canceled_other_resolution_restores_the_resolution_before_it() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_engine::cmd::fileio::FORMATS;

    use crate::tests::panel_harness::Panel;

    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    let format = FORMATS.iter().find(|f| f.id == "png").unwrap();
    super::png_options::open(&mut panel.app(), format, json!({"format": "png", "path": "/out/a.png"}));
    panel.frame();
    set(&mut panel.app(), "__otherPpi", json!(true));
    set(&mut panel.app(), "ppi", json!(100.0));
    panel.frame();
    let fields = |panel: &Panel| on_top(&panel.app(), |h, _, at| h.open_dialogs().into_iter().find(|d| d.id == at).and_then(|d| d.fields)).flatten();
    let before = fields(&panel);
    assert_eq!(before.as_ref().and_then(|f| f["ppi"].as_f64()), Some(100.0));
    panel.click_role("Resolution:", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("250");
    assert_ne!(fields(&panel), before, "typing proposes a resolution");
    panel.type_text("x");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    assert!(fields(&panel).is_some(), "leaving the field keeps the dialog open");
    assert_eq!(fields(&panel), before, "leaving the field on text that is not a number restores the resolution");
}

/// The role and name of each node of the window's accessibility tree, in a frame drawn once the dialogs have settled.
fn access_names(app: &mut VectorcraftApp) -> Vec<(egui::accesskit::Role, String)> {
    super::tests::settle(app);
    let out = super::tests::frame(app, vec![]);
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    nodes.iter().filter_map(|(_, node)| node.label().map(|label| (node.role(), label.to_owned()))).collect()
}

/// The hints under Export As, DXF Options and EPS Options, the words of the DXF scale row and the HP-GL pen numbers
/// are in the window's accessibility tree, and the HP-GL pen error is announced as an alert.
#[test]
fn export_dialogs_name_their_hints_rows_and_errors_in_the_accessibility_tree() {
    let names = |app: &mut VectorcraftApp| -> Vec<String> { access_names(app).into_iter().map(|(_, name)| name).collect() };
    let (mut app, _) = app(1);
    app.run("file.exportAs", json!({"format": "png", "useArtboards": false})).unwrap();
    let shown = names(&mut app);
    assert!(shown.iter().any(|n| n == "The bounds of the visible art."), "{shown:?}");
    cancel(&mut app);

    crate::menus::invoke(&mut app, "ui.dxfOptionsDialog", json!({}));
    let shown = names(&mut app);
    for word in ["=", "Units"] {
        assert!(shown.iter().any(|n| n == word), "{word} is not named in {shown:?}");
    }
    assert!(shown.iter().any(|n| n.starts_with("Type becomes outlines")), "{shown:?}");
    cancel(&mut app);

    crate::menus::invoke(&mut app, "ui.epsOptionsDialog", json!({}));
    let shown = names(&mut app);
    assert!(shown.iter().any(|n| n.starts_with("Transparency is flattened with the preset.")), "{shown:?}");
    cancel(&mut app);

    app.run("ui.hpglOptionsDialog", json!({})).unwrap();
    set(&mut app, "pens", json!(["#ff0000", "#000000"]));
    // The app writes the reason on the dialog when Pen Table cannot start; the field is read only from outside.
    assert!(try_set(&mut app, "__penError", json!("The pens could not be listed.")).is_err());
    app.dialogs().unwrap().with(|host| {
        let dialog = host.get_mut::<craft::ui::patterns::form_dialogs::HostedParamDialog>().unwrap();
        dialog.set_field("__penError", craft::ui::patterns::form_dialogs::FieldValue::Text("The pens could not be listed.".into()));
    });
    let shown = access_names(&mut app);
    assert!(shown.iter().any(|(_, n)| n == "2"), "the second pen's number is not named in {shown:?}");
    assert!(
        shown.iter().any(|(role, n)| *role == egui::accesskit::Role::Alert && n.contains("The pens could not be listed.")),
        "the pen error is not an alert in {shown:?}"
    );
}

/// File › Export › Export As PNG… exports the artboard in use, not the first (#5502), and each
/// artboard the Artboard tool has selected, one file each.
#[test]
fn export_as_png_exports_the_active_artboard() {
    let (mut app, written) = app(2);
    // The ellipse is on the first artboard; the second is empty.
    let opaque = |bytes: &[u8]| rgba(bytes).pixels().any(|p| p.0[3] > 0);
    app.view_mut().unwrap().artboard = 1;
    app.run("file.export.png", json!({})).unwrap();
    answer_saves(&mut app);
    assert_eq!(fields(&app)["artboard"], json!(1));
    frame(&mut app);
    confirm(&mut app);
    assert!(!opaque(&written.borrow()[0].1), "the second artboard, which is empty");
    app.view_mut().unwrap().artboard = 0;
    app.run("file.export.png", json!({})).unwrap();
    answer_saves(&mut app);
    frame(&mut app);
    confirm(&mut app);
    assert!(opaque(&written.borrow()[1].1), "the first artboard, with the ellipse");
    // A choice given is kept.
    app.run("file.export.png", json!({"useArtboards": false})).unwrap();
    answer_saves(&mut app);
    assert!(fields(&app).get("artboard").is_none_or(Value::is_null));
    cancel(&mut app);
    // Artboards the Artboard tool selected: one file each.
    app.select_tool("artboard");
    app.session.set_tool_option("selected", &json!([0, 1]));
    app.run("file.export.png", json!({})).unwrap();
    answer_saves(&mut app);
    frame(&mut app);
    confirm(&mut app);
    assert_eq!(names(&written)[2..], ["/out/Untitled-1-Artboard-1.png", "/out/Untitled-1-Artboard-2.png"]);
}

#[test]
fn export_as_with_a_range_then_png_options_writes_one_file_per_artboard() {
    let (mut app, written) = app(3);
    app.run("file.exportAs", json!({})).unwrap();
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    assert_eq!(fields(&app)["range"], "1-3");
    frame(&mut app);
    set(&mut app, "useArtboards", json!(true));
    set(&mut app, "all", json!("false"));
    set(&mut app, "range", json!("1, 3"));
    frame(&mut app);
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"), "PNG Options follow");
    assert!(written.borrow().is_empty(), "nothing is written before the options are confirmed");
    let d = fields(&app);
    assert_eq!((&d["path"], &d["range"], &d["background"]), (&json!("/out/Untitled-1.png"), &json!("1, 3"), &json!("transparent")));
    frame(&mut app);
    set(&mut app, "ppi", json!(144));
    set(&mut app, "interlaced", json!(true));
    set(&mut app, "antiAlias", json!("none"));
    frame(&mut app);
    confirm(&mut app);
    assert!(kind(&app).is_none());
    assert_eq!(names(&written), ["/out/Untitled-1-Artboard-1.png", "/out/Untitled-1-Artboard-3.png"]);
    let png = &written.borrow()[0].1;
    assert_eq!(png[28], 1, "interlaced");
    let img = rgba(png);
    assert_eq!(img.dimensions(), (120, 80), "144 ppi");
    assert!(img.pixels().all(|p| p[3] == 0 || p[3] == 255), "no anti-aliasing");
}

/// Export As promises one file named after each chosen artboard, even if the range names only one.
#[test]
fn export_as_single_artboard_suggests_the_artboard_name() {
    let (mut app, written) = app(3);
    app.session.active_mut().unwrap().path = Some("/source/Logo.vectorcraft".into());
    app.run("artboard.setProps", json!({"index": 2, "name": "Hero / Wide"})).unwrap();
    app.run("file.exportAs", json!({"format": "png", "useArtboards": true, "range": "3"})).unwrap();
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
    assert_eq!(fields(&app)["path"], "/out/Logo-Hero---Wide.png");
    assert!(written.borrow().is_empty());
    confirm(&mut app);
    assert_eq!(names(&written), ["/out/Logo-Hero---Wide.png"]);
}

/// All on a one-artboard document uses the same suggestion, but the name remains editable.
#[test]
fn export_as_single_artboard_respects_an_edited_file_name() {
    let (mut app, written) = app_saving(1, |pick| {
        assert_eq!(pick.file_name.as_deref(), Some("Untitled-1-Artboard-1.png"));
        "/out/Custom.png".into()
    });
    app.run("file.exportAs", json!({"format": "png", "useArtboards": true})).unwrap();
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
    assert_eq!(fields(&app)["path"], "/out/Custom.png");
    confirm(&mut app);
    assert_eq!(names(&written), ["/out/Custom.png"]);
}

#[test]
fn export_as_can_apply_its_inline_raster_options_and_keep_format_defaults_separate() {
    let (mut app, written) = app(2);
    app.run("prefs.set", json!({"key": "exportAsRasterOptions", "value": true})).unwrap();
    app.run("file.exportAs", json!({"format": "jpg", "useArtboards": true, "range": "2"})).unwrap();
    assert!(try_set(&mut app, "quality", json!(101)).is_err());
    set(&mut app, "quality", json!(60));
    set(&mut app, "format", json!("png"));
    assert!(try_set(&mut app, "quality", json!(50)).is_err());
    assert_eq!(fields(&app)["background"], "transparent");
    set(&mut app, "ppi", json!(144));
    set(&mut app, "interlaced", json!(true));
    confirm(&mut app);
    assert!(kind(&app).is_none(), "a raster options dialog no longer follows");
    assert_eq!(names(&written), ["/out/Untitled-1-Artboard-2.png"]);
    let png = &written.borrow()[0].1;
    assert_eq!(png[28], 1, "interlaced");
    assert_eq!(rgba(png).dimensions(), (120, 80), "144 ppi");
}

#[test]
fn a_bad_range_keeps_export_as_open() {
    let (mut app, written) = app(2);
    app.run("file.exportAs", json!({"useArtboards": true, "range": "5"})).unwrap();
    // All or Range holds its choice's id.
    assert_eq!(fields(&app)["all"], json!("false"));
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    assert!(written.borrow().is_empty());
}

#[test]
fn export_as_opened_without_a_drawing_does_not_take_a_later_drawing() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    save_panel(&mut app, |_| Some("/out/untitled.png".into()));
    app.run("file.exportAs", json!({"format": "png"})).unwrap();
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    assert_eq!(fields(&app)["format"], "png");

    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let error = try_confirm(&mut app).expect_err("the old Export As draft has no source drawing");
    assert!(error.contains("Open Export As from the drawing"), "{error}");
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    PANEL.with_borrow(|panel| assert!(panel.as_ref().unwrap().picker.requests().is_empty()));
}

#[test]
fn export_as_waits_for_the_drawing_that_opened_it() {
    let (mut app, written) = app(2);
    app.run("file.exportAs", json!({"format": "png", "useArtboards": true, "range": "1"})).unwrap();
    app.run("file.new", json!({ "width": 200, "height": 100 })).unwrap();
    let error = try_confirm(&mut app).expect_err("Export As must refuse the other drawing");
    assert!(error.contains("original drawing"), "{error}");
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    assert_eq!(fields(&app)["range"], "1");
    PANEL.with_borrow(|panel| assert!(panel.as_ref().unwrap().picker.requests().is_empty()));
    app.run("document.activate", json!({ "index": 0 })).unwrap();
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
    confirm(&mut app);
    assert_eq!(written.borrow().len(), 1);
    assert_eq!(&written.borrow()[0].1[16..20], 60u32.to_be_bytes());
}

#[test]
fn png_options_wait_for_the_drawing_that_opened_them() {
    let (mut app, written) = app(1);
    app.run("file.export.png", json!({})).unwrap();
    answer_saves(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
    let draft = fields(&app);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let error = try_confirm(&mut app).expect_err("PNG Options must refuse the other drawing");
    assert!(error.contains("original drawing"), "{error}");
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
    assert_eq!(fields(&app)["path"], draft["path"]);
    assert!(written.borrow().is_empty());

    app.run("document.activate", json!({"index": 0})).unwrap();
    confirm(&mut app);
    let w = written.borrow();
    assert_eq!(w.len(), 1);
    assert_eq!(&w[0].1[16..20], 60u32.to_be_bytes());
}

#[test]
fn old_ids_and_agents_export_directly_with_a_path() {
    let (mut app, written) = app(2);
    let r = app.run("file.export.png", json!({"path": "/x/a.png", "artboard": 1, "ppi": 144})).unwrap();
    assert_eq!(r["path"], "/x/a.png");
    let r = app.run("file.exportAs", json!({"path": "/x/b.webp", "useArtboards": true})).unwrap();
    assert_eq!(r["files"], json!(["/x/b-Artboard-1.webp", "/x/b-Artboard-2.webp"]));
    assert!(kind(&app).is_none());
    assert_eq!(written.borrow().len(), 3);
    assert_eq!(&written.borrow()[0].1[16..20], 120u32.to_be_bytes(), "60 pt at 144 ppi");
    assert!(crate::menus::enabled(&app, "file.exportAs"));
}

#[test]
fn nothing_to_export_keeps_export_as_open_before_the_save_dialog() {
    let (mut app, written) = app(1);
    on_save(|_| panic!("no save dialog without art"));
    app.run("select.all", json!({})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    app.run("file.exportAs", json!({})).unwrap();
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    // With Use Artboards the empty artboard is exported.
    set(&mut app, "useArtboards", json!(true));
    on_save(|p| Some(in_out(p)));
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
    assert!(written.borrow().is_empty());
}

/// Art that a plot leaves out (here at 0% opacity) is nothing to export as HP-GL of the art's
/// bounds, before the save dialog; other formats still export it.
#[test]
fn art_a_plot_leaves_out_keeps_hpgl_export_as_open_before_the_save_dialog() {
    let (mut app, _) = app(1);
    on_save(|_| panic!("no save dialog without art the plot draws"));
    app.run("select.all", json!({})).unwrap();
    app.run("transparency.set", json!({"opacity": 0})).unwrap();
    app.run("file.exportAs", json!({"format": "hpgl"})).unwrap();
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    on_save(|p| Some(in_out(p)));
    set(&mut app, "format", json!("png"));
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
}

/// #546, #550: Export As with Use Artboards and a range writes the chosen artboard alone in every
/// format, each file holding that artboard's art (the ellipse is on artboard 1).
#[test]
fn export_as_writes_only_the_chosen_artboard_in_every_format() {
    for (format, ellipse) in [("svg", "<ellipse"), ("dxf", "HATCH"), ("pdf", ""), ("png", "")] {
        for (range, on) in [("1", true), ("3", false)] {
            let (mut app, written) = app(3);
            app.run("file.exportAs", json!({"format": format})).unwrap();
            set(&mut app, "useArtboards", json!(true));
            set(&mut app, "all", json!("false"));
            set(&mut app, "range", json!(range));
            // Export As, the format's own options, then the file.
            for _ in 0..4 {
                if kind(&app).is_none() {
                    break;
                }
                confirm(&mut app);
            }
            assert!(kind(&app).is_none(), "{format} {range}: every dialog confirmed");
            let expected = if format == "png" { format!("/out/Untitled-1-Artboard-{range}.{format}") } else { format!("/out/Untitled-1.{format}") };
            assert_eq!(names(&written), [expected], "{format} {range}");
            if !ellipse.is_empty() {
                let text = String::from_utf8_lossy(&written.borrow()[0].1).into_owned();
                assert_eq!(text.contains(ellipse), on, "{format} {range}: {text}");
            }
        }
    }
}

#[test]
fn export_as_refuses_an_approval_from_before_native_revert() {
    let (mut app, written, picker, _dir) = native_export_as_source();
    app.run("file.exportAs", json!({"format": "png", "useArtboards": true})).unwrap();
    revert_export_source(&mut app);

    let error = try_confirm(&mut app).expect_err("an old Export As approval must stay in the dialog");
    assert!(error.contains("Reopen this dialog"));
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    assert_eq!(fields(&app)["useArtboards"], true);
    assert!(picker.requests().is_empty(), "the retired draft did not open a save picker");
    assert!(written.borrow().is_empty());
}

#[test]
fn export_as_refuses_artboard_choices_of_the_wrong_type() {
    let (mut app, _) = app(3);
    for (params, reason) in [
        (json!({"useArtboards": "false"}), "`useArtboards` must be true or false"),
        (json!({"useArtboards": true, "range": 2}), "`range` must be a string"),
    ] {
        assert_eq!(app.run("file.exportAs", params), Err(reason.into()));
        assert_eq!(kind(&app), None);
    }
}
