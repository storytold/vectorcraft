//! What the app keeps of a document once it has closed ([`crate::closed_memory`]): each test closes the only document
//! open and ticks the app.

use std::sync::{Arc, Weak};

use egui::{Context, Pos2, RawInput, Rect, vec2};
use serde_json::json;
use vectorcraft_doc::{Document, Node};
use vectorcraft_engine::Session;
use vectorcraft_ui_dialogs::panels::symbols;

use crate::VectorcraftApp;

/// An app with a document that holds one square, and the square's id. Panel picture jobs run inline.
fn app_with_a_square() -> (VectorcraftApp, Context, u64) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.host =
        Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(Arc::new(craft::host::InlineJobs)).build());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let square = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    (app, ctx, square)
}

/// `count` frames of the whole window.
fn frames(app: &mut VectorcraftApp, ctx: &Context, count: usize) {
    for _ in 0..count {
        let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))), ..Default::default() };
        let mut out = crate::testing::part_frame_uploads(app, ctx, raw, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
}

/// Floats panel `panel` over the window and draws it.
fn show_panel(app: &mut VectorcraftApp, ctx: &Context, panel: &str) {
    frames(app, ctx, 2);
    app.run("window.panel.float", json!({"panel": panel, "x": 400, "y": 100, "width": 360, "height": 850})).unwrap();
    frames(app, ctx, 10);
}

/// Closes the document. Nothing is released before the next tick.
fn close(app: &mut VectorcraftApp) {
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    assert!(app.session.active().is_none() && app.session.closed_documents().is_empty());
}

/// The open document.
fn doc(app: &VectorcraftApp) -> &Arc<Document> {
    &app.session.active().unwrap().doc
}

/// The top-level objects of the open document.
fn objects(app: &VectorcraftApp) -> Vec<Weak<Node>> {
    doc(app).layers.iter().flat_map(|layer| layer.children().into_iter().flatten()).map(Arc::downgrade).collect()
}

/// How many of `nodes` something still holds.
fn held(nodes: &[Weak<Node>]) -> usize {
    nodes.iter().filter(|node| node.strong_count() > 0).count()
}

/// How many textures have `name` in their name.
fn textures(ctx: &Context, name: &str) -> usize {
    ctx.tex_manager().read().allocated().filter(|(_, meta)| meta.name.contains(name)).count()
}

/// The last document's objects and pattern swatch pictures go with it, although no other document draws over it.
#[test]
fn closing_the_only_document_frees_its_objects_and_pattern_pictures() {
    let (mut app, ctx, square) = app_with_a_square();
    app.session
        .edit("Swatches", |doc, _| {
            doc.swatches.retain(|swatch| swatch.paint.is_none());
            Ok(())
        })
        .unwrap();
    app.run("object.pattern.make", json!({"ids": [square], "name": "Dots", "edit": false})).unwrap();
    show_panel(&mut app, &ctx, "swatches");
    let (objects, art) = (objects(&app), doc(&app).pattern("Dots").expect("the pattern").art.iter().map(Arc::downgrade).collect::<Vec<_>>());
    assert!(!objects.is_empty() && !art.is_empty());
    assert!(textures(&ctx, "pattern-swatch-Dots") > 0, "the panel shows the pattern");

    close(&mut app);
    frames(&mut app, &ctx, 1);
    assert_eq!((held(&objects), held(&art)), (0, 0), "the document's objects and its pattern's art");
    assert_eq!(textures(&ctx, "pattern-swatch-Dots"), 0);
}

/// The asset thumbnails go with their document, also from the recording of an Asset Export panel that is hidden.
#[test]
fn a_close_frees_the_asset_thumbnails_of_a_hidden_panel() {
    for hidden in [false, true] {
        let (mut app, ctx, square) = app_with_a_square();
        app.run("assets.add", json!({"ids": [square]})).unwrap();
        show_panel(&mut app, &ctx, "assetExport");
        assert!(textures(&ctx, "asset-thumb-") > 0, "the panel shows the asset");
        if hidden {
            app.run("window.panel.close", json!({"panel": "assetExport"})).unwrap();
            frames(&mut app, &ctx, 2);
        }

        close(&mut app);
        frames(&mut app, &ctx, 1);
        assert_eq!(textures(&ctx, "asset-thumb-"), 0, "hidden: {hidden}");
    }
}

/// The pictures that a panel paints of a document's styles, layers, bookmarks, symbols and art go with the document, also
/// from the kept drawing of a panel that is hidden.
#[test]
fn a_close_frees_the_pictures_of_panels() {
    let panels = [
        ("graphicStyles", "vc-style-thumbs", None),
        ("layers", "vc-layer-thumbs", None),
        ("history", "vc-history-bookmarks", Some(("history.addBookmark", json!({"name": "Square"})))),
        ("transparency", "vc-mask-thumbs", None),
        ("navigator", "navigator", None),
        ("links", "vc-link-thumbs", Some(("object.rasterize", json!({"ppi": 72})))),
        ("repeater", "vc-link-thumbs", Some(("object.repeater.make", json!({"createMode": "all"})))),
        ("threeD", "symbols", Some(("symbol.new", json!({"name": "Dot"})))),
    ];
    for (panel, store, setup) in panels {
        for hidden in [false, true] {
            let (mut app, ctx, square) = app_with_a_square();
            app.run("select.set", json!({"ids": [square]})).unwrap();
            if let Some((command, params)) = &setup {
                app.run(command, params.clone()).unwrap();
            }
            app.three_d.page = "materials".into();
            show_panel(&mut app, &ctx, panel);
            assert!(textures(&ctx, store) > 0, "the {panel} panel shows its pictures");
            if hidden {
                app.run("window.panel.close", json!({"panel": panel})).unwrap();
                frames(&mut app, &ctx, 2);
                if panel == "graphicStyles" {
                    crate::panels::graphic_styles::retain_open(&ctx, &[]);
                    assert!(textures(&ctx, store) > 0, "the kept drawing holds the style pictures");
                }
            }

            close(&mut app);
            frames(&mut app, &ctx, 1);
            assert_eq!(textures(&ctx, store), 0, "{panel}, hidden: {hidden}");
        }
    }
}

/// The Flattener Preview's snapshot and its picture go with their document.
#[test]
fn a_close_frees_the_flattener_previews_snapshot() {
    let (mut app, ctx, _) = app_with_a_square();
    show_panel(&mut app, &ctx, "flattenerPreview");
    let snapshot = Arc::downgrade(doc(&app));
    assert!(textures(&ctx, "flattener-preview") > 0, "the panel shows its preview");

    close(&mut app);
    app.tick(&ctx);
    assert_eq!(snapshot.strong_count(), 0);
    assert_eq!(textures(&ctx, "flattener-preview"), 0);
}

/// The renderers that panels and dialogs keep let go of the objects they drew.
#[test]
fn a_close_empties_the_kept_renderers() {
    let (mut app, ctx, _) = app_with_a_square();
    app.run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap();
    app.tick(&ctx);
    let objects = objects(&app);
    let page = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
    let _ = vectorcraft_ui_dialogs::graphics::render_region(doc(&app), page, 1.0, &Default::default());

    close(&mut app);
    assert!(held(&objects) > 0, "the renderer keeps what it drew");
    app.tick(&ctx);
    assert_eq!(held(&objects), 0);
}

/// Symbol pictures go with their document, even if the store evicted a picture still held by a hidden panel's recording.
#[test]
fn a_close_drops_the_symbol_pictures() {
    for (hidden, evicted) in [(false, false), (true, false), (true, true)] {
        let (mut app, ctx, _) = app_with_a_square();
        app.run("symbol.new", json!({"name": "Dot"})).unwrap();
        show_panel(&mut app, &ctx, "symbols");
        assert!(textures(&ctx, "symbols") > 0, "the panel shows the symbol");
        if hidden {
            app.run("window.panel.close", json!({"panel": "symbols"})).unwrap();
            frames(&mut app, &ctx, 2);
        }
        if evicted {
            symbols::testing::evict_pictures(&ctx);
            symbols::forget_dropped_symbols(&ctx);
            assert!(textures(&ctx, "symbols") > 0, "the kept drawing still holds the evicted picture");
        }

        close(&mut app);
        frames(&mut app, &ctx, 1);
        assert_eq!(textures(&ctx, "symbols"), 0, "hidden: {hidden}, evicted: {evicted}");
    }
}
