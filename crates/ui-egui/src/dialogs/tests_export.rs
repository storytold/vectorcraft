//! Export As, driven through the dialog host headlessly.

use std::cell::RefCell;
use std::rc::Rc;

use craft::host::PickRequest;
use craft::ui::dialog::{DialogHost, DialogId, HeldOk};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::tests_picks::Picker;
use crate::{Services, VectorcraftApp};

include!("../tests/support/dialogs/tests_export.rs");

/// The embedded web host must receive a complete extension, even for a long artboard name.
#[test]
fn export_as_single_artboard_keeps_the_extension_on_long_web_names() {
    for board in ["A".repeat(300), "界".repeat(300)] {
        let written = Written::default();
        let w = written.clone();
        let services = Services {
            host_bridge: true,
            download: Some(Box::new(move |name, bytes| {
                w.borrow_mut().push((name.to_string(), bytes.to_vec()));
                Ok(())
            })),
            ..Default::default()
        };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
        app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
        app.run("artboard.setProps", json!({"index": 0, "name": board})).unwrap();
        app.run("file.exportAs", json!({"format": "png", "useArtboards": true, "range": "1"})).unwrap();
        confirm(&mut app);
        assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
        confirm(&mut app);
        let written = written.borrow();
        let [(name, bytes)] = written.as_slice() else { panic!("one PNG download") };
        assert!(name.starts_with("Untitled-1-"), "{name}");
        assert_eq!(crate::io::host_file_name(name).as_deref(), Some(name.as_str()), "the host must not truncate the download name");
        assert!(name.ends_with(".png"), "{name}");
        assert_eq!(rgba(bytes).dimensions(), (60, 40));
    }
}

#[test]
fn inline_raster_batch_checks_the_rows_of_the_new_format_atomically() {
    let (mut app, written) = app(1);
    app.run("prefs.set", json!({"key": "exportAsRasterOptions", "value": true})).unwrap();
    app.run("file.exportAs", json!({"format": "jpg", "useArtboards": true})).unwrap();

    let batch = |app: &VectorcraftApp, last: Value| {
        on_top(app, |host, _, id| {
            super::export_as::set_inline_batch(
                host,
                &json!({"dialog": id.value().to_string(), "fields": [{"field": "format", "value": "png"}, last]}),
            )
            .expect("the inline dialog handled the batch")
        })
        .expect("the dialog is open")
    };
    set(&mut app, "quality", json!(60));
    let before = fields(&app);
    assert!(batch(&app, json!({"field": "quality", "value": 50})).is_err());
    assert_eq!(fields(&app), before, "a rejected batch leaves the prior format and quality intact");

    batch(&app, json!({"field": "interlaced", "value": true})).unwrap();
    assert_eq!(fields(&app)["format"], "png");
    assert_eq!(fields(&app)["interlaced"], true);
    confirm(&mut app);
    assert_eq!(written.borrow()[0].1[28], 1, "the file uses the option set with the format");
}

#[test]
fn inline_raster_batch_retires_a_named_resolution_draft_at_the_same_value() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let (app, _) = app(1);
    // The panel gives the app its own window, so the dialog opens after it.
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("prefs.set", json!({"key": "exportAsRasterOptions", "value": true})).unwrap();
    panel.app().run("file.exportAs", json!({"format": "png", "useArtboards": true})).unwrap();
    panel.frame();
    set(&mut panel.app(), "__otherPpi", json!(true));
    set(&mut panel.app(), "ppi", json!(100.0));
    panel.frame();
    let stored = fields(&panel.app())["ppi"].clone();
    // Whether OK files its answer: a typed text that is not a number holds it back.
    let ok_files = |panel: &crate::tests::panel_harness::Panel| {
        on_top(&panel.app(), |host, ctx, id| {
            host.confirm_by_id(ctx, id);
            matches!(host.held_state(id), Some(HeldOk::Waiting))
        })
        .expect("the dialog is open")
    };
    panel.click_role("Resolution:", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("x");
    assert_eq!(fields(&panel.app())["ppi"], stored, "the typed text leaves the stored resolution as it was");
    assert!(!ok_files(&panel), "the typed text is still a draft");

    on_top(&panel.app(), |host, _, id| {
        super::export_as::set_inline_batch(
            host,
            &json!({"dialog": id.value().to_string(), "fields": [
                {"field": "ppi", "value": stored},
                {"field": "interlaced", "value": true},
            ]}),
        )
        .expect("the inline dialog handled the batch")
        .unwrap();
    })
    .expect("the dialog is open");
    panel.frame();
    assert_eq!(fields(&panel.app())["ppi"], stored);
    assert_eq!(fields(&panel.app())["interlaced"], true);
    assert_eq!(fields(&panel.app())["__otherPpi"], true, "the Other row stays selected");
    assert!(ok_files(&panel), "the batch dropped the draft of the field it named");
}

#[test]
fn cancelling_the_inline_raster_destination_leaves_export_defaults_untouched() {
    let (mut app, written) = app(1);
    app.run("prefs.set", json!({"key": "exportAsRasterOptions", "value": true})).unwrap();
    app.run("file.exportAs", json!({"format": "webp", "useArtboards": true})).unwrap();
    on_save(|_| None);
    confirm(&mut app);
    assert!(written.borrow().is_empty());
    assert!(app.ui.export_as_last.is_none());
    app.run("file.exportAs", json!({"format": "pdf"})).unwrap();
    assert!(try_set(&mut app, "ppi", json!(144)).is_err(), "PDF retains its own options");
}

/// Each format's Export As continues in its options dialog, writes nothing before that dialog's OK, and then
/// writes its files: (case, artboards, Export As params, the options' key, the files, the pages of a PDF, the
/// page size of a PDF of the art's bounds).
#[test]
#[allow(clippy::type_complexity)]
fn a_format_continues_in_its_options_dialog() {
    let cases: [(&str, usize, Value, &str, Vec<&str>, Option<usize>, Option<(f64, f64)>); 3] = [
        (
            "svg with artboards",
            2,
            json!({"format": "svg", "useArtboards": true}),
            "svgOptions",
            vec!["/out/Untitled-1-Artboard-1.svg", "/out/Untitled-1-Artboard-2.svg"],
            None,
            None,
        ),
        ("pdf of the art", 2, json!({"format": "pdf"}), "pdf-export", vec!["/out/Untitled-1.pdf"], Some(1), Some((30.0, 20.0))),
        (
            "pdf of two artboards",
            3,
            json!({"format": "pdf", "useArtboards": true, "range": "2-3"}),
            "pdf-export",
            vec!["/out/Untitled-1.pdf"],
            Some(2),
            None,
        ),
    ];
    for (case, boards, params, options, files, pages, bounds) in cases {
        let (mut app, written) = app(boards);
        app.run("file.exportAs", params).unwrap();
        confirm(&mut app);
        assert_eq!(kind(&app).as_deref(), Some(options), "{case}: its options follow");
        // Save PDF's fields are its settings: the file it writes is its job's.
        let job = app.save_pdf.as_ref().and_then(|o| o.job.as_ref()?.path.clone());
        let path = fields(&app)["path"].as_str().map(str::to_string).or(job);
        assert!(path.is_some_and(|p| p.starts_with("/out/Untitled-1.")), "{case}: {}", fields(&app));
        assert!(written.borrow().is_empty(), "{case}: nothing is written before OK");
        frame(&mut app);
        confirm(&mut app);
        assert!(kind(&app).is_none(), "{case}");
        assert_eq!(names(&written), files, "{case}");
        if let Some(pages) = pages {
            let pdf = vectorcraft_pdf::import(&written.borrow()[0].1).unwrap();
            assert_eq!(pdf.artboards.len(), pages, "{case}: one page each");
            if let Some(size) = bounds {
                let rect = pdf.artboards[0].rect;
                assert_eq!((rect.width().round(), rect.height().round()), size, "{case}: the ellipse's bounds");
            }
        }
    }
}

#[test]
fn export_as_cannot_use_a_destination_selected_after_native_revert() {
    let (mut app, written, picker, _dir) = native_export_as_source();
    app.run("file.exportAs", json!({"format": "png"})).unwrap();
    try_confirm(&mut app).unwrap();
    assert_eq!(picker.requests().len(), 1);
    revert_export_source(&mut app);

    picker.answer_saved("/output/Old.png", None);
    crate::file_asks::poll(&mut app);
    frame(&mut app);
    assert!(kind(&app).is_none(), "the retired pick did not open PNG Options");
    assert!(written.borrow().is_empty());

    app.run("file.exportAs", json!({"format": "png"})).unwrap();
    try_confirm(&mut app).unwrap();
    assert_eq!(picker.requests().len(), 2);
    picker.answer_saved("/output/Fresh.png", None);
    crate::file_asks::poll(&mut app);
    frame(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("pngOptions"));
    try_confirm(&mut app).unwrap();
    assert_eq!(names(&written), ["/output/Fresh.png"]);
}

#[test]
fn export_as_remembers_only_successful_choices_and_resets_the_numbered_range() {
    let (mut app, written) = app(3);
    app.run("file.exportAs", json!({"format":"jpg","useArtboards":true,"range":"2"})).unwrap();
    confirm(&mut app);
    assert!(app.ui.export_as_last.is_none());
    cancel(&mut app);
    assert!(written.borrow().is_empty());

    app.run("file.exportAs", json!({"format":"jpg","useArtboards":true,"range":"2"})).unwrap();
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("jpgOptions"));
    confirm(&mut app);
    assert_eq!(written.borrow().len(), 1);

    app.run("file.exportAs", json!({})).unwrap();
    assert_eq!(fields(&app)["format"], "jpg");
    assert_eq!(fields(&app)["useArtboards"], true);
    assert_eq!(fields(&app)["range"], "1-3");
    cancel(&mut app);

    app.run("file.exportAs", json!({"format":"png","useArtboards":false})).unwrap();
    assert_eq!(fields(&app)["format"], "png");
    assert_eq!(fields(&app)["useArtboards"], false);
    cancel(&mut app);
    assert_eq!(app.ui.export_as_last.as_ref().unwrap().format, "jpg");
}

/// An Export As that asks before it replaces files carries its scope through the answer: SVG Options confirmed meanwhile stay.
#[test]
fn svg_options_confirmed_while_an_export_asks_stay_the_default() {
    use super::export_as::{Scope, scoped};
    for confirmed_meanwhile in [true, false] {
        let (mut app, written) = app(2);
        app.session.prefs.background_export = false;
        app.services.exists = Some(std::sync::Arc::new(|_: &str| true));
        app.ui.svg_options = json!({"decimals": 5});
        let scope = Scope::new(&app, true);
        let params = json!({"path": "/out/Art.svg", "svg": {"decimals": 1, "useArtboards": true, "range": "1-2"}});
        let asked = scoped(&mut app, Some(scope), |app| app.run("file.export.svg", params)).unwrap();
        assert_eq!(asked["pending"], super::confirm::REPLACE_FILES);
        assert!(written.borrow().is_empty());
        if confirmed_meanwhile {
            // What OK of SVG Options opened by another command does.
            app.ui.svg_options_generation += 1;
        }
        confirm(&mut app);
        assert!(!written.borrow().is_empty(), "the answer writes the files");
        assert_eq!(app.ui.svg_options["decimals"], if confirmed_meanwhile { 5 } else { 1 });
    }
}

#[test]
fn an_export_started_while_another_writes_is_the_one_remembered() {
    use super::export_as::{Scope, record_write, remember};
    let (mut app, _) = app(1);
    let (slow, quick) = (Some(Scope::new(&app, true)), Some(Scope::new(&app, false)));
    // The second write runs to its end inside the first one, which it must not wait for.
    let (inner, outer) = record_write(slow, || record_write(quick, || Ok::<_, String>(()))).unwrap();
    let (first, second) = (outer.unwrap(), inner.1.unwrap());
    remember(&mut app, quick, "txt", second);
    remember(&mut app, slow, "svg", first);
    let last = app.ui.export_as_last.as_ref().unwrap();
    assert_eq!((last.format.as_str(), last.use_artboards), ("txt", false));
}
