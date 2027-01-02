//! File → Place in the app: the Place dialog, files dropped on the window, the loaded place
//! cursor and the Control bar's image details.

use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use egui::{Pos2, vec2};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_testkit::pdf::{PdfPage, pdf};

use super::picks::{answer_dialog, open_dialogs, poll, scripted};
use crate::VectorcraftApp;
use crate::place::{DropAt, DropSpot, DropTarget};
use crate::tests_folder::Folder;

include!("../../../ui-egui/src/tests/support/tests/place.rs");

/// The keys of the import dialogs the Place flow opens.
const TEXT_IMPORT: &str = "textImport";
const DXF_IMPORT: &str = "dxfImport";
const PDF_IMPORT: &str = "importPdf";

#[derive(Debug)]
struct MockDrop {
    path: std::path::PathBuf,
    bytes: Result<Vec<u8>, String>,
}

impl egui::DroppedFile for MockDrop {
    fn path(&self) -> &std::path::Path {
        &self.path
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        self.bytes.clone()
    }
}

/// Each browser selection places its own bytes, in selection order, with its original name.
#[test]
fn browser_place_keeps_same_named_file_bytes_in_order() {
    let mut app = app();
    let ctx = window(&app);
    let picker = scripted(&mut app);
    let (a, b) = (png(8, 5, 72.0), png(3, 2, 72.0));
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("same.png", &a), ("same.png", &b)]);
    poll(&mut app, &ctx);
    answer(&mut app, &[("link", json!(false)), ("showImportOptions", json!(false))]);
    for size in [(8, 5), (3, 2)] {
        click(&mut app);
        let node = selected_image(&app);
        assert_eq!(node.name.as_deref(), Some("same.png"));
        let NodeKind::Image(image) = node.kind else { panic!("Place selects the raster just placed") };
        assert_eq!((image.width, image.height), size);
    }
}

/// Automation already supplies each file's bytes directly; the same names retain their order too.
#[test]
fn an_automated_place_queue_keeps_same_named_file_bytes_in_order() {
    let mut app = app();
    let (a, b) = (png(8, 5, 72.0), png(3, 2, 72.0));
    app.run(
        "file.place.queue",
        json!({"link": false, "files": [
            {"name": "same.png", "dataBase64": vectorcraft_format::base64_encode(&a)},
            {"name": "same.png", "dataBase64": vectorcraft_format::base64_encode(&b)}
        ]}),
    )
    .unwrap();
    for size in [(8, 5), (3, 2)] {
        click(&mut app);
        let NodeKind::Image(image) = selected_image(&app).kind else { panic!("Place selects the raster just placed") };
        assert_eq!((image.width, image.height), size);
    }
}

/// The loaded place cursor shows its current file's thumbnail beside the pointer on the canvas and, for a load of
/// several files, the files left of the load: `3/3`, `2/3` once one is placed, `1/3` once another is discarded. A load
/// of one file shows no count, and nothing shows off the canvas or once the cursor is empty.
#[test]
fn the_loaded_place_cursor_shows_its_file_and_the_files_left_beside_the_pointer() {
    let mut app = app();
    let ctx = window(&app);
    ctx.enable_accesskit();
    let canvas = laid_out(&mut app, &ctx);
    let pointer = canvas.center();
    let load = |app: &mut VectorcraftApp, names: &[&str]| {
        let data = vectorcraft_format::base64_encode(&png(8, 5, 72.0));
        let files: Vec<Value> = names.iter().map(|name| json!({"name": name, "dataBase64": data})).collect();
        app.run("file.place.queue", json!({"link": false, "files": files})).unwrap();
    };
    // The thumbnails named `name` and the counts (`n/m`) shown on the canvas in one frame with the pointer at `at`.
    let shown = |app: &mut VectorcraftApp, at: Option<Pos2>, name: &str| -> (Vec<egui::Rect>, Vec<(String, egui::Rect)>) {
        let event = at.map_or(egui::Event::PointerGone, egui::Event::PointerMoved);
        let out = crate::testing::app_frame(app, &ctx, raw_input(vec![event], vec![], vec![]));
        let nodes: Vec<(String, egui::accesskit::Role, egui::Rect)> = out
            .platform_output
            .accesskit_update
            .iter()
            .flat_map(|u| u.nodes.iter())
            .filter_map(|(_, n)| {
                let b = n.bounds()?;
                let rect = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                let label = n.label()?.to_string();
                canvas.intersects(rect).then_some((label, n.role(), rect))
            })
            .collect();
        let thumbs: Vec<_> = nodes.iter().filter(|(l, role, _)| l == name && *role == egui::accesskit::Role::Image).map(|n| n.2).collect();
        for thumb in &thumbs {
            assert!(
                crate::tests_labels::painted_shapes(&out.shapes).into_iter().any(|(shape, transform, clip)| {
                    let egui::Shape::Mesh(mesh) = shape else { return false };
                    if mesh.texture_id == egui::TextureId::default() {
                        return false;
                    }
                    let points: Vec<_> = mesh.vertices.iter().map(|vertex| transform * vertex.pos).collect();
                    let painted = egui::Rect::from_points(&points);
                    painted.is_positive() && thumb.contains_rect(painted) && clip.contains_rect(painted) && canvas.contains_rect(painted)
                }),
                "{name}: thumbnail {thumb:?} has a painted image inside its clip and canvas"
            );
        }
        let is_count =
            |l: &str| l.split_once('/').is_some_and(|(a, b)| [a, b].iter().all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())));
        let counts = nodes.into_iter().filter(|(l, ..)| is_count(l)).map(|(l, _, r)| (l, r)).collect();
        (thumbs, counts)
    };
    // Beside the pointer: below and to the right of it, inside the canvas, the count under the thumbnail.
    let beside = |thumbs: &[egui::Rect], counts: &[(String, egui::Rect)], want: Option<&str>| {
        assert_eq!(thumbs.len(), 1, "one thumbnail for {want:?}: {thumbs:?}");
        let thumb = thumbs[0];
        assert!(thumb.min.x >= pointer.x && thumb.min.y >= pointer.y && canvas.contains_rect(thumb), "{thumb:?} beside {pointer:?} in {canvas:?}");
        match want {
            Some(want) => {
                assert_eq!(counts.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), [want]);
                let count = counts[0].1;
                assert!(count.min.y >= thumb.max.y && canvas.contains_rect(count), "{count:?} under {thumb:?}");
            }
            None => assert!(counts.is_empty(), "{counts:?}"),
        }
    };

    load(&mut app, &["first.png", "second.png", "third.png"]);
    let (thumbs, counts) = shown(&mut app, Some(pointer), "first.png");
    beside(&thumbs, &counts, Some("3/3"));
    // At the canvas's bottom-right corner they go above and to the left of the pointer, inside the canvas.
    let corner = canvas.max - vec2(1.0, 1.0);
    let (thumbs, counts) = shown(&mut app, Some(corner), "first.png");
    assert_eq!((thumbs.len(), counts.len()), (1, 1), "{thumbs:?} {counts:?}");
    let both = thumbs[0].union(counts[0].1);
    assert!(canvas.contains_rect(both) && both.max.x < corner.x && both.max.y < corner.y, "{both:?} beside {corner:?} in {canvas:?}");
    // Off the canvas the cursor shows nothing.
    let (thumbs, counts) = shown(&mut app, None, "first.png");
    assert!(thumbs.is_empty() && counts.is_empty(), "{thumbs:?} {counts:?}");
    click(&mut app);
    let (thumbs, counts) = shown(&mut app, Some(pointer), "second.png");
    beside(&thumbs, &counts, Some("2/3"));
    tool_key(&mut app, vectorcraft_tools::ToolKey::Escape);
    let (thumbs, counts) = shown(&mut app, Some(pointer), "third.png");
    beside(&thumbs, &counts, Some("1/3"));
    click(&mut app);
    assert_ne!(app.session.tool_id(), "place", "the last file placed ends the cursor");
    let (thumbs, counts) = shown(&mut app, Some(pointer), "third.png");
    assert!(thumbs.is_empty() && counts.is_empty(), "{thumbs:?} {counts:?}");

    // One file: its thumbnail, no count.
    load(&mut app, &["only.png"]);
    let (thumbs, counts) = shown(&mut app, Some(pointer), "only.png");
    beside(&thumbs, &counts, None);

    click(&mut app);
    assert_ne!(app.session.tool_id(), "place");
    let (thumbs, counts) = shown(&mut app, Some(pointer), "only.png");
    assert!(thumbs.is_empty() && counts.is_empty());
    let undo = undo_steps(&app);
    load(&mut app, &["only.png"]);
    let (thumbs, counts) = shown(&mut app, Some(pointer), "only.png");
    beside(&thumbs, &counts, None);
    assert_eq!(undo_steps(&app), undo, "loading and showing the cursor does not edit the document");

    // A press on the canvas dragged across it keeps the thumbnail, and dragged off the canvas shows nothing.
    let press = egui::Event::PointerButton { pos: pointer, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
    crate::testing::app_frame(&mut app, &ctx, raw_input(vec![egui::Event::PointerMoved(pointer), press], vec![], vec![]));
    let (thumbs, _) = shown(&mut app, Some(pointer + vec2(10.0, 10.0)), "only.png");
    assert_eq!(thumbs.len(), 1, "dragged on the canvas: {thumbs:?}");
    let outside = egui::pos2(pointer.x, canvas.min.y - 4.0);
    assert!(outside.y > 0.0, "{canvas:?} leaves room above it");
    let (thumbs, counts) = shown(&mut app, Some(outside), "only.png");
    assert!(thumbs.is_empty() && counts.is_empty(), "dragged off the canvas: {thumbs:?} {counts:?}");
    assert_eq!(undo_steps(&app), undo, "the held gesture does not add an undo step");
    let release = egui::Event::PointerButton { pos: pointer, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() };
    crate::testing::app_frame(&mut app, &ctx, raw_input(vec![egui::Event::PointerMoved(pointer), release], vec![], vec![]));
    assert_ne!(app.session.tool_id(), "place", "one release finishes the one-file load");
    assert_eq!(undo_steps(&app), undo + 1, "one normal gesture places once");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(undo_steps(&app), undo, "one undo removes the placement");

    let _ = shown(&mut app, Some(pointer), "only.png");
    load(&mut app, &["again-first.png", "again-second.png"]);
    let presented = crate::testing::app_frame(&mut app, &ctx, raw_input(vec![], vec![], vec![]));
    assert!(
        presented
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| { node.label() == Some("again-first.png") && node.role() == egui::accesskit::Role::Image }),
        "the loaded cursor is displayed before the next press"
    );
    assert_eq!(app.session.tool_options()["count"], 2, "displaying the load does not place a file");
    let press = egui::Event::PointerButton { pos: pointer, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
    crate::testing::app_frame(&mut app, &ctx, raw_input(vec![egui::Event::PointerMoved(pointer), press], vec![], vec![]));
    let release = egui::Event::PointerButton { pos: pointer, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() };
    crate::testing::app_frame(&mut app, &ctx, raw_input(vec![release], vec![], vec![]));
    assert_eq!(app.session.tool_options()["count"], 1, "the first press after displaying the load places only one queued file");
    assert_eq!(undo_steps(&app), undo + 1, "the discarded pass does not duplicate the placement");
    let (thumbs, counts) = shown(&mut app, Some(pointer), "again-second.png");
    beside(&thumbs, &counts, Some("1/2"));
}

/// A tiny SVG document.
const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"><path d="M5 5 L45 5 L30 30 Z"/></svg>"#;

/// Where the platform tells where files were dropped, documents, pictures and text go as in the
/// reference app: placed at the pointer on the canvas, opened off it (the tab bar).
#[test]
fn a_drop_with_a_position_places_on_the_canvas_and_opens_off_it() {
    let mut app = app();
    let ctx = window(&app);
    let rect = laid_out(&mut app, &ctx);
    let pos = rect.center() + vec2(60.0, -40.0);
    let want = app.canvas_view().unwrap().to_doc(pos);
    let uid = app.session.active().unwrap().uid;
    for name in ["a.png", "a.svg", "a.ai", "a.vectorcraft"] {
        assert_eq!(
            app.drop_target(name, DropSpot::Canvas(want), true),
            DropTarget::Place(DropAt { doc: uid, reverts: 0, at: want, embed: true }),
            "{name}"
        );
        assert_eq!(app.drop_target(name, DropSpot::Elsewhere, false), DropTarget::Open, "{name} on the tab bar");
    }
}

/// A drop that carries no position (a floating window's): a dropped document opens as a tab of
/// its own, a picture or text is placed in the middle of the view.
#[test]
fn a_drop_without_a_position_opens_documents_and_places_pictures() {
    let mut app = app();
    let ctx = window(&app);
    laid_out(&mut app, &ctx);
    let center = app.view().unwrap().center;
    let uid = app.session.active().unwrap().uid;
    for name in ["a.svg", "a.svgz", "a.pdf", "a.ai", "a.eps", "a.vectorcraft", "a.drawcraft", "a.vctemplate", "a.dxf", "a.emf"] {
        assert_eq!(app.drop_target(name, DropSpot::Unknown, false), DropTarget::Open, "{name}");
    }
    for name in ["a.png", "a.jpg", "a.tiff", "a.webp", "a.txt"] {
        assert_eq!(
            app.drop_target(name, DropSpot::Unknown, false),
            DropTarget::Place(DropAt { doc: uid, reverts: 0, at: center, embed: false }),
            "{name}"
        );
    }
}

#[test]
fn a_dropped_png_is_placed_where_it_was_dropped() {
    let mut app = app();
    let ctx = window(&app);
    let rect = laid_out(&mut app, &ctx);
    let dir = Folder::new("ui-place-png");
    let path = dir.file("drop.png", &png(20, 10, 72.0));
    let pos = rect.center() + vec2(60.0, -40.0);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)], &[&path], false);
    let n = selected_image(&app);
    let want = app.canvas_view().unwrap().to_doc(pos);
    let c = n.geometric_bounds().unwrap().center();
    assert!((c.x - want.x).abs() < 1e-6 && (c.y - want.y).abs() < 1e-6, "{c:?} vs {want:?}");
    assert!(matches!(&n.kind, NodeKind::Image(im) if im.link.as_ref().map(|l| l.path.as_str()) == Some(path.as_str())), "linked by default");
    assert_eq!(app.session.documents().len(), 1, "placed, not opened");
    // Shift embeds.
    frame(&mut app, &ctx, vec![], &[&path], true);
    assert!(matches!(&selected_image(&app).kind, NodeKind::Image(im) if im.link.is_none()));
}

/// A document dropped where the platform gives no position opens as a new tab, not into the open
/// document; the pictures dropped with it are placed in the document that was open, before it
/// opens.
#[test]
fn a_dropped_document_opens_as_a_tab_of_its_own() {
    let mut app = app();
    let ctx = window(&app);
    laid_out(&mut app, &ctx);
    let dir = Folder::new("ui-place-tab");
    let svg = dir.file("dropped.svg", SVG.as_bytes());
    let pic = dir.file("with-it.png", &png(8, 8, 72.0));
    let files = [("dropped.svg", &svg), ("with-it.png", &pic)]
        .map(|(name, path)| (app.drop_target(name, DropSpot::Unknown, false), (name.to_string(), Some(path.clone()), vec![])));
    crate::place::drop_files(&mut app, files.to_vec());
    assert_eq!(app.session.documents().len(), 2, "opened, not placed");
    assert_eq!(app.session.active_index(), Some(1), "the document opened is shown");
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(svg.as_str()));
    assert_eq!((images(&app, 0), images(&app, 1)), (1, 0), "the picture is placed in the document that was open");
    assert_eq!(app.ui.recent_files.first(), Some(&svg));
}

#[test]
fn a_native_svg_drop_uses_file_open_even_with_a_path_only_handle() {
    let dir = Folder::new("ui-place-path-only");
    let path = dir.file("path-only.svg", SVG.as_bytes());
    let mut dropped = app();
    let ctx = window(&dropped);
    laid_out(&mut dropped, &ctx);
    let handle = Arc::new(MockDrop { path: path.clone().into(), bytes: Err("only a path".into()) }) as egui::DroppedFileHandle;
    frame_files(&mut dropped, &ctx, vec![], vec![handle], false);

    let mut opened = app();
    opened.run("file.open", json!({ "path": path })).unwrap();
    let anchors = |app: &VectorcraftApp| {
        let mut count = 0;
        app.session.active().unwrap().doc.walk(|n| {
            if let NodeKind::Path { path, .. } = &n.kind {
                count += path.anchors().count();
            }
        });
        count
    };
    assert_eq!(anchors(&dropped), anchors(&opened), "same editable SVG anchors as File > Open");
    assert!(anchors(&dropped) >= 3, "the imported path has editable anchors");
    assert_eq!(dropped.session.active().unwrap().path, opened.session.active().unwrap().path);
    assert_eq!(dropped.session.active().unwrap().selection.objects.len(), opened.session.active().unwrap().selection.objects.len());
    assert_eq!(dropped.ui.recent_files, opened.ui.recent_files);
}

#[test]
fn an_svg_drop_without_a_path_is_detected_from_its_bytes() {
    let mut app = app();
    let ctx = window(&app);
    let rect = laid_out(&mut app, &ctx);
    let svg = Arc::new(MockDrop { path: Default::default(), bytes: Ok(SVG.as_bytes().to_vec()) }) as egui::DroppedFileHandle;
    frame_files(&mut app, &ctx, vec![], vec![svg], false);
    assert_eq!(app.session.documents().len(), 2, "SVG bytes open as a document, not placed art");
    assert!(app.session.active().unwrap().path.is_none(), "no filesystem path was supplied");

    frame(&mut app, &ctx, vec![], &[], false);
    let image = Arc::new(MockDrop { path: Default::default(), bytes: Ok(png(6, 6, 72.0)) }) as egui::DroppedFileHandle;
    frame_files(&mut app, &ctx, over(rect), vec![image], false);
    assert_eq!(app.session.documents().len(), 2, "an image is placed, not opened");
    assert_eq!(images(&app, 1), 1);
}

#[test]
fn multiple_svg_drops_open_individually() {
    let mut app = app();
    let ctx = window(&app);
    laid_out(&mut app, &ctx);
    let dir = Folder::new("ui-place-several-svg");
    let a = dir.file("first.svg", SVG.as_bytes());
    let b = dir.file("second.svg", SVG.as_bytes());
    frame(&mut app, &ctx, vec![], &[&a, &b], false);
    assert_eq!(app.session.documents().len(), 3);
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(b.as_str()));
    assert_eq!(&app.ui.recent_files[..2], &[b, a]);
}

#[test]
fn unsupported_and_unreadable_drops_leave_the_document_open() {
    let mut app = app();
    let ctx = window(&app);
    let rect = laid_out(&mut app, &ctx);
    let dir = Folder::new("ui-place-unreadable");
    // Over the canvas the first is a place; the SVGs are dropped off it, so they open.
    let invalid = dir.file("not-art.xyz", b"not an image or document");
    frame(&mut app, &ctx, over(rect), &[&invalid], false);
    assert!(app.ui.status.contains("Couldn't place not-art.xyz"), "{}", app.ui.status);

    let invalid_svg = dir.file("broken.svg", b"<svg");
    frame(&mut app, &ctx, off(), &[&invalid_svg], false);
    assert!(app.ui.status.contains("Couldn't open broken.svg"), "{}", app.ui.status);

    let missing = dir.file("unreadable.svg", SVG.as_bytes());
    std::fs::remove_file(&missing).unwrap();
    frame(&mut app, &ctx, vec![], &[&missing], false);
    assert!(app.ui.status.contains("Couldn't open unreadable.svg"), "{}", app.ui.status);
    assert_eq!(app.session.documents().len(), 1);
    assert!(app.ui.recent_files.is_empty(), "failed drops don't enter Open Recent");
}

#[test]
fn files_dropped_with_no_document_open_open_and_are_recent() {
    let mut app = reading();
    let ctx = window(&app);
    let dir = Folder::new("ui-place-no-document");
    let path = dir.file("open-me.png", &png(8, 8, 72.0));
    frame(&mut app, &ctx, vec![], &[], false);
    frame(&mut app, &ctx, vec![], &[&path], false);
    assert_eq!(app.session.documents().len(), 1, "no document: the drop opens");
    assert_eq!(app.ui.recent_files.first(), Some(&path));
}

#[test]
fn a_browser_drop_uses_the_inactive_tiled_canvas_under_the_pointer() {
    let mut app = app();
    let inbox = crate::place::PlaceInbox::default();
    app.services.place_inbox = Some(inbox.clone());
    let ctx = window(&app);
    app.run("file.new", json!({"width": 600, "height": 500})).unwrap();
    app.run("window.arrange.tile", json!({})).unwrap();
    laid_out(&mut app, &ctx);
    assert_eq!(app.session.active_index(), Some(1));

    let (w, _) = app.pane_rects().iter().copied().find(|(w, _)| w.0 == 0).unwrap();
    let view = crate::doc_windows::view(&app, w).unwrap();
    let pos = view.rect.center() + vec2(19.0, -13.0);
    assert!(!app.canvas_view().unwrap().rect.contains(pos));
    let want = view.canvas(app.ui_scaling(), view.rect).to_doc(pos);
    let name = "pane.png";
    let spot = app.drop_spot(Some(pos));
    let (doc, reverts) = (app.session.documents()[0].uid, app.session.documents()[0].reverts);
    let drop = DropAt { doc, reverts, at: want, embed: true };
    assert_eq!(app.drop_target(name, spot, true), DropTarget::Place(drop));
    assert_eq!(app.drop_target("palette.gpl", spot, false), DropTarget::Open);

    inbox.lock().unwrap().push(crate::place::PlaceArrival { name: name.into(), bytes: png(20, 10, 72.0), drop });
    frame(&mut app, &ctx, vec![], &[], false);
    assert_eq!((images(&app, 0), images(&app, 1)), (1, 0));
    let center = selected_image(&app).geometric_bounds().unwrap().center();
    assert!((center.x - want.x).abs() < 1e-6 && (center.y - want.y).abs() < 1e-6, "{center:?} vs {want:?}");
}

#[test]
fn an_os_drop_on_an_inactive_tiled_pane_places_in_that_document() {
    let mut app = app();
    let ctx = window(&app);
    app.run("file.new", json!({"width": 600, "height": 500})).unwrap();
    app.run("window.arrange.tile", json!({})).unwrap();
    laid_out(&mut app, &ctx);
    assert_eq!(app.session.active_index(), Some(1));

    let (w, _) = app.pane_rects().iter().copied().find(|(w, _)| w.0 == 0).unwrap();
    let view = crate::doc_windows::view(&app, w).unwrap();
    let pos = view.rect.center() + vec2(19.0, -13.0);
    assert!(!app.canvas_view().unwrap().rect.contains(pos));
    let want = view.canvas(app.ui_scaling(), view.rect).to_doc(pos);

    let dir = Folder::new("ui-place-inactive-tile");
    let path = dir.file("tile.png", &png(20, 10, 72.0));
    let handle = Arc::new(Dropped(path.clone().into())) as egui::DroppedFileHandle;
    let hovered = vec![egui::HoveredFile { path: Some(path.into()), mime: "image/png".into() }];
    pass(&mut app, &ctx, raw_input(vec![egui::Event::PointerMoved(pos)], hovered, vec![]));
    pass(&mut app, &ctx, raw_input(vec![egui::Event::PointerMoved(pos)], vec![], vec![handle]));
    pass(&mut app, &ctx, raw_input(vec![], vec![], vec![]));

    assert_eq!(app.session.documents().len(), 2, "the dropped PNG does not open a new document");
    assert_eq!(app.session.active_index(), Some(0), "the inactive tile's document becomes active");
    assert_eq!((images(&app, 0), images(&app, 1)), (1, 0), "the image lands in document 0");
    let center = selected_image(&app).geometric_bounds().unwrap().center();
    assert!((center.x - want.x).abs() < 1e-6 && (center.y - want.y).abs() < 1e-6, "{center:?} vs {want:?}");
}

#[test]
fn a_browser_drop_cannot_reach_an_inactive_tile_through_a_floating_window() {
    let mut app = app();
    let ctx = window(&app);
    for _ in 0..2 {
        app.run("file.new", json!({"width": 600, "height": 500})).unwrap();
    }
    app.run("window.arrange.tile", json!({})).unwrap();
    app.run("window.arrange.floatInWindow", json!({"index": 2, "at": [45, 130]})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    laid_out(&mut app, &ctx);
    assert_eq!(app.session.active_index(), Some(1));

    let (tile, _) = app.pane_rects().iter().copied().find(|(w, _)| w.0 == 0).unwrap();
    let tile = crate::doc_windows::view(&app, tile).unwrap().rect;
    let floating = crate::doc_windows::view(&app, (2, app.ui.floating[0].view)).unwrap().rect;
    let overlap = tile.intersect(floating);
    assert!(overlap.is_positive(), "the floating window {floating:?} covers part of the tile {tile:?}");
    let pos = overlap.center();
    assert!(!app.canvas_view().unwrap().rect.contains(pos));
    assert_eq!(app.drop_target("covered.png", app.drop_spot(Some(pos)), false), DropTarget::Open);
}

/// The web reads dropped files asynchronously (#359): a file that arrives after another document
/// became active still lands where it was dropped, and is dropped itself when that document closed.
#[test]
fn a_file_read_after_another_document_became_active_lands_where_it_was_dropped() {
    let mut app = app();
    let inbox = crate::place::PlaceInbox::default();
    app.services.place_inbox = Some(inbox.clone());
    let ctx = window(&app);
    let rect = laid_out(&mut app, &ctx);
    let want = app.canvas_view().unwrap().to_doc(rect.center() + vec2(60.0, -40.0));
    let drop_on_active = |app: &VectorcraftApp| match app.drop_target("late.png", DropSpot::Canvas(want), false) {
        DropTarget::Place(d) => d,
        t => panic!("{t:?}"),
    };
    let arrive = |name: &str, drop| inbox.lock().unwrap().push(crate::place::PlaceArrival { name: name.into(), bytes: png(20, 10, 72.0), drop });
    // Dropped on A; another document opens while the file is read.
    let on_a = drop_on_active(&app);
    app.run("file.new", json!({"width": 600, "height": 500})).unwrap();
    assert_eq!(app.session.active_index(), Some(1));
    arrive("late.png", on_a);
    frame(&mut app, &ctx, vec![], &[], false);
    assert_eq!(app.session.active_index(), Some(0), "the document it was dropped on is active again");
    assert_eq!((images(&app, 0), images(&app, 1)), (1, 0));
    let c = selected_image(&app).geometric_bounds().unwrap().center();
    assert!((c.x - want.x).abs() < 1e-6 && (c.y - want.y).abs() < 1e-6, "where it was dropped: {c:?} vs {want:?}");
    // Dropped on B, which closes before the file arrives: nothing is placed.
    app.run("document.activate", json!({"index": 1})).unwrap();
    let on_b = drop_on_active(&app);
    app.run("file.close", json!({})).unwrap();
    assert_eq!(app.session.documents().len(), 1);
    arrive("orphan.png", on_b);
    frame(&mut app, &ctx, vec![], &[], false);
    assert_eq!(images(&app, 0), 1, "not placed in the document left open");
    assert!(app.ui.status.contains("orphan.png") && app.ui.status.contains("closed"), "{}", app.ui.status);
}

#[test]
fn one_file_places_centred_in_the_view_and_replace_swaps_the_selection() {
    let mut app = app();
    let ctx = window(&app);
    app.view_mut().unwrap().center = craft_geom::Point::new(120.0, 80.0);
    let dir = Folder::new("ui-place-replace");
    place_picked(&mut app, &ctx, &dir.file("one.png", &png(300, 150, 300.0)));
    assert!(flag(&app, "link") && !flag(&app, "__replace"), "Link on; Replace needs one selected object");
    assert_eq!(fields(&app)["__info"][0], "300 × 150 px, 300 ppi, RGB (72 pt × 36 pt)");
    answer(&mut app, &[]);
    assert!(dialog_kind(&app).is_none());
    let first = selected_image(&app);
    assert_eq!(first.geometric_bounds().unwrap().center(), craft_geom::Point::new(120.0, 80.0), "centred in the view");
    // With one object selected, Replace applies.
    place_picked(&mut app, &ctx, &dir.file("two.png", &png(40, 40, 144.0)));
    assert!(flag(&app, "__replace"));
    answer(&mut app, &[("replace", json!(true)), ("link", json!(false))]);
    let second = selected_image(&app);
    assert_eq!(second.name.as_deref(), Some("two.png"));
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 1, "replaced");
    assert!(!app.ui.place_link, "Link is remembered");
}

#[test]
fn the_control_bar_shows_the_image_file_link_colour_mode_and_ppi() {
    use crate::tests_removeanchors::{control_frame, has};
    let mut app = app();
    let ctx = window(&app);
    let dir = Folder::new("ui-place-control-bar");
    let path = dir.file("photo.png", &png(30, 30, 300.0));
    app.run("file.place", json!({"path": path})).unwrap();
    let info = crate::place::selected_image_info(&mut app).cloned().expect("one image is selected");
    assert!(info["link"].as_str().is_some(), "linked");
    let (name, summary) = crate::place::image_summary(&info);
    assert_eq!(name, "photo.png");
    assert!(summary.ends_with("300"), "{summary}");
    assert!(has(&control_frame(&mut app, &ctx, vec![]), "photo.png"), "the bar names the file");
    let v: Value = app.run("file.place", json!({"path": path, "link": false})).unwrap();
    assert_eq!(v["linked"], false);
    let info = crate::place::selected_image_info(&mut app).cloned().expect("one image is selected");
    assert!(info["link"].as_str().is_none(), "embedded");
}

/// The Control bar's label is read from the first selected object each frame, so it follows an
/// edit, Undo, a switch to another document and back, and a selection change.
#[test]
fn the_control_bar_label_follows_edits_undo_documents_and_selection() {
    let mut app = app();
    let dir = Folder::new("ui-place-label");
    let path = dir.file("label.png", &png(30, 30, 72.0));
    app.run("file.place", json!({"path": path})).unwrap();
    let text = |app: &mut VectorcraftApp| crate::tests_labels::painted_text(app, crate::chrome::control_bar);
    assert!(text(&mut app).contains("Linked File"));
    app.run("links.embed", json!({})).unwrap();
    let embedded = text(&mut app);
    assert!(embedded.contains("Embedded") && !embedded.contains("Linked File"), "{embedded}");
    app.run("edit.undo", json!({})).unwrap();
    assert!(text(&mut app).contains("Linked File"));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    assert!(!text(&mut app).contains("Linked File"), "the new document has nothing selected");
    app.session.set_active(0);
    assert!(text(&mut app).contains("Linked File"));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    let rect = text(&mut app);
    assert!(!rect.contains("Linked File") && !rect.contains("Embedded"), "{rect}");
}

/// The Control bar's file name opens the link menu: Replace… puts the picked file in the image's
/// place (an embedded image becomes linked) with the new file's own aspect ratio, fitted inside the
/// old bounds; Placement Options… opens its dialog.
#[test]
fn the_control_bars_file_name_relinks_the_image() {
    use crate::tests_removeanchors::click_control;
    let item = label_at;
    let mut app = app();
    let data = vectorcraft_format::base64_encode(&png(30, 30, 72.0));
    app.run("file.place", json!({"name": "red.png", "dataBase64": data, "link": false})).unwrap();
    let before = selected_image(&app).geometric_bounds().unwrap();
    let ctx = window(&app);
    click_label(&mut app, &ctx, "red.png");
    for s in ["Replace…", "Go To Link", "Edit Original", "Update Link", "Placement Options…"] {
        item(&mut app, &ctx, s);
    }
    let dir = Folder::new("ui-place-relink");
    let other = dir.file("blue.png", &png(60, 30, 72.0));
    let picker = scripted(&mut app);
    let p = item(&mut app, &ctx, "Replace…");
    click_control(&mut app, &ctx, p);
    picker.answer(&[&other]);
    poll(&mut app, &ctx);
    let image = selected_image(&app);
    let NodeKind::Image(im) = &image.kind else { panic!("an image") };
    assert!(im.link.as_ref().is_some_and(|l| l.name() == "blue.png"), "relinked to the picked file");
    let after = image.geometric_bounds().unwrap();
    assert!((after.width() - before.width()).abs() < 1e-6 && (after.height() - before.height() / 2.0).abs() < 1e-6, "2:1, fitted: {after:?}");
    assert!((after.center() - before.center()).hypot() < 1e-6, "centred where the old image was");
    click_label(&mut app, &ctx, "blue.png");
    let p = item(&mut app, &ctx, "Placement Options…");
    click_control(&mut app, &ctx, p);
    poll(&mut app, &ctx);
    assert!(dialog_kind(&app).is_some(), "Placement Options opens");
}

#[test]
fn the_control_bars_mask_clips_the_image_and_selects_the_clipping_path() {
    let mut app = app();
    let data = vectorcraft_format::base64_encode(&png(30, 30, 72.0));
    let img = app.run("file.place", json!({"name": "red.png", "dataBase64": data, "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    let ctx = window(&app);
    click_label(&mut app, &ctx, "Mask");
    let st = app.session.active().unwrap();
    let group = &st.doc.layers[0].children().unwrap()[0];
    assert!(matches!(group.kind, NodeKind::Group { clip: true, .. }));
    let ids: Vec<u64> = group.children().unwrap().iter().map(|c| c.id.0).collect();
    assert_eq!((ids[0], st.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>()), (img, vec![ids[1]]));
}

#[test]
fn a_vectorcraft_document_places_linked_and_edit_original_opens_it() {
    let mut app = app();
    let ctx = window(&app);
    // A one-artboard document with a rectangle.
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    let bytes = vectorcraft_format::save_file(&src.active().unwrap().doc);
    let dir = Folder::new("ui-place-document");
    let path = dir.file("badge.vectorcraft", &bytes);
    place_picked(&mut app, &ctx, &path);
    assert!(flag(&app, "link") && flag(&app, "__documents") && !flag(&app, "__others"), "Link on, for a document");
    answer(&mut app, &[]);
    let st = app.session.active().unwrap();
    let id = st.selection.objects[0];
    let vectorcraft_doc::NodeKind::PlacedDocument(p) = &st.doc.node(id).unwrap().kind else { panic!("not a placed document") };
    assert_eq!(p.link.path, path);
    // Edit Original opens the document in a new tab.
    let tabs = app.session.documents().len();
    app.run("links.editOriginal", json!({})).unwrap();
    assert_eq!(app.session.documents().len(), tabs + 1);
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(path.as_str()));
    // A PNG is an image only; a PNG and a document, both.
    let pic = dir.file("pic.png", &png(10, 10, 72.0));
    place_picked(&mut app, &ctx, &pic);
    assert!(!flag(&app, "__documents") && flag(&app, "__others"));
    dismiss(&mut app);
    place_picked_all(&mut app, &ctx, &[&pic, &path]);
    assert!(flag(&app, "__documents") && flag(&app, "__others"));
}

#[test]
fn the_place_dialog_links_a_pdf_page_and_embeds_it_with_link_off() {
    let mut app = app();
    let ctx = window(&app);
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    let pdf = src.execute("document.serialize", &json!({"format": "pdf", "preserveEditing": false})).unwrap();
    let dir = Folder::new("ui-place-pdf");
    let path = dir.file("flyer.pdf", &vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap());
    // Link on (the default): one locked object, linked to the file.
    place_picked(&mut app, &ctx, &path);
    assert!(flag(&app, "link") && flag(&app, "__documents") && !flag(&app, "__others"), "Link places it as one locked object");
    answer(&mut app, &[]);
    let st = app.session.active().unwrap();
    let vectorcraft_doc::NodeKind::PlacedDocument(p) = &st.doc.node(st.selection.objects[0]).unwrap().kind else { panic!("not a placed document") };
    assert_eq!(p.link.path, path);
    // Link off: the page's art is embedded.
    place_picked(&mut app, &ctx, &path);
    answer(&mut app, &[("link", json!(false))]);
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().kind_label(), "Clip Group");
}

#[test]
fn the_place_dialog_offers_a_postscript_ai_and_an_eps_file_as_a_locked_object() {
    let mut app = app();
    let ctx = window(&app);
    let ps = b"%!PS-Adobe-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n1 0 0 setrgbcolor 10 10 50 50 rectfill\nshowpage\n%%EOF\n";
    let dir = Folder::new("ui-place-postscript");
    for name in ["legacy.ai", "legacy.eps", "legacy.ps"] {
        let path = dir.file(name, ps);
        // With Link, file.place places a .ai saved without PDF compatibility, an EPS file and a
        // PostScript file as one locked placed document.
        let r = app.session.execute("file.place", &json!({"path": path, "link": true})).unwrap();
        assert_eq!(r["linked"], json!(true), "{name}: {r}");
        let st = app.session.active().unwrap();
        assert!(matches!(st.doc.node(st.selection.objects[0]).unwrap().kind, NodeKind::PlacedDocument(_)), "{name}");
        // So the dialog counts it as a document.
        place_picked(&mut app, &ctx, &path);
        assert!(flag(&app, "__documents") && !flag(&app, "__others"), "{name}: {:?}", fields(&app));
        dismiss(&mut app);
    }
    // Where the platform reads part of a file, only the file's start is read to tell.
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = asked.clone();
    app.services.read_head = Some(Box::new(move |p: &str, max: usize| {
        seen.set(max);
        std::fs::read(p).map(|b| b[..b.len().min(max)].to_vec()).map_err(|e| e.to_string())
    }));
    place_picked(&mut app, &ctx, &dir.file("headed.eps", ps));
    assert!(flag(&app, "__documents"));
    assert_eq!(asked.get(), vectorcraft_engine::cmd::place::DCS_HEAD_BYTES + 1);
    dismiss(&mut app);
    // A DCS file is placed as a linked image, from its start alone too: past the start the
    // PostScript goes on longer than what is read.
    let mut dcs = b"%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\n".to_vec();
    dcs.resize(vectorcraft_engine::cmd::place::DCS_HEAD_BYTES + 100, b'\n');
    // The same PostScript behind a binary EPS header (no preview).
    let mut binary = vec![0xC5, 0xD0, 0xD3, 0xC6];
    binary.extend(30u32.to_le_bytes());
    binary.extend((dcs.len() as u32).to_le_bytes());
    binary.resize(30, 0);
    binary.extend(&dcs);
    let files = [("plates.eps", &dcs, true), ("plates.ai", &dcs, true), ("binary.eps", &binary, true), ("binary.eps", &binary, false)];
    for (name, bytes, head) in files {
        if !head {
            app.services.read_head = None;
        }
        place_picked(&mut app, &ctx, &dir.file(name, bytes));
        assert!(!flag(&app, "__documents") && flag(&app, "__others"), "{name}, head {head}: {:?}", fields(&app));
        dismiss(&mut app);
    }
    // A file named .eps that isn't PostScript counts as another file.
    let path = dir.file("notes.eps", b"not PostScript");
    place_picked(&mut app, &ctx, &path);
    assert!(!flag(&app, "__documents") && flag(&app, "__others"), "{:?}", fields(&app));
}

/// Holding Escape with the place cursor loaded discards one file for the press. The repeats discard
/// no more and run no command bound to Escape.
#[test]
fn holding_escape_with_the_place_cursor_loaded_discards_one_file() {
    let mut app = app();
    let ctx = window(&app);
    frame(&mut app, &ctx, vec![], &[], false);
    app.run("shortcuts.set", json!({"id": "select.none", "shortcut": "Escape", "force": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let dir = Folder::new("ui-place-held-escape");
    let paths: Vec<String> = ["held-a.png", "held-b.png", "held-c.png"].iter().map(|name| dir.file(name, &png(10, 10, 72.0))).collect();
    app.run("file.place", json!({"paths": paths})).unwrap();
    answer(&mut app, &[]);
    assert_eq!(app.session.tool_options()["count"], 3);
    let selected = app.session.active().unwrap().selection.objects.clone();
    assert!(!selected.is_empty());
    // The host marks the presses after the first as the held key's repeats.
    let key = |pressed, repeat| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat, modifiers: Default::default() };
    frame(&mut app, &ctx, vec![], &[], false);
    for repeat in 0..4 {
        frame(&mut app, &ctx, vec![key(true, repeat > 0)], &[], false);
        assert_eq!(app.session.tool_options()["count"], 2, "repeat {repeat}: one file is discarded");
        assert_eq!(app.session.active().unwrap().selection.objects, selected, "repeat {repeat}: no command ran");
    }
    frame(&mut app, &ctx, vec![key(false, false)], &[], false);
    frame(&mut app, &ctx, vec![key(true, false)], &[], false);
    assert_eq!(app.session.tool_options()["count"], 1, "a new press discards the next file");
}

/// A command bound to Shift+Escape keeps repeating with the place cursor loaded, and no file is
/// discarded.
#[test]
fn holding_a_chord_bound_to_a_command_repeats_it_with_the_place_cursor_loaded() {
    let mut app = app();
    let ctx = window(&app);
    frame(&mut app, &ctx, vec![], &[], false);
    app.run("shortcuts.set", json!({"id": "view.zoomIn", "shortcut": "Shift+Escape", "force": true})).unwrap();
    let dir = Folder::new("ui-place-held-chord");
    let paths: Vec<String> = ["chord-a.png", "chord-b.png"].iter().map(|name| dir.file(name, &png(10, 10, 72.0))).collect();
    app.run("file.place", json!({"paths": paths})).unwrap();
    answer(&mut app, &[]);
    let modifiers = egui::Modifiers::SHIFT;
    let press = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers };
    frame(&mut app, &ctx, vec![], &[], false);
    let mut zoom = app.view().unwrap().zoom;
    for repeat in 0..3 {
        frame(&mut app, &ctx, vec![press.clone()], &[], true);
        assert!(app.view().unwrap().zoom > zoom, "repeat {repeat}: the command runs");
        assert_eq!(app.session.tool_options()["count"], 2, "repeat {repeat}: no file is discarded");
        zoom = app.view().unwrap().zoom;
    }
}

/// #734: Crop Image shows a crop box on the image instead of cropping to the artboard at once (an
/// image inside the artboard had nothing to cut); Apply crops to the box in one undo step, Cancel
/// leaves the image whole, and both go back to the Selection tool.
#[test]
fn crop_image_shows_a_box_that_apply_crops_to() {
    use vectorcraft_tools::ToolKey;
    let mut app = app();
    let dir = Folder::new("ui-place-crop");
    app.run("file.place", json!({"path": dir.file("crop.png", &png(100, 50, 72.0)), "link": false})).unwrap();
    let whole = selected_image(&app).geometric_bounds().unwrap();
    assert!(crate::menus::enabled(&app, "ui.cropImage"));
    app.run("ui.cropImage", json!({})).unwrap();
    assert_eq!(app.session.tool_id(), "cropImage");
    tool_key(&mut app, ToolKey::Escape);
    assert_eq!(app.session.tool_id(), "selection");
    assert_eq!(selected_image(&app).geometric_bounds(), Some(whole), "Cancel leaves it whole");
    // The box set to the image's left half, as the Control bar's fields set it, then Apply.
    app.run("ui.cropImage", json!({})).unwrap();
    app.run("tool.setOption", json!({"key": "rect", "value": [whole.x0, whole.y0, whole.width() / 2.0, whole.height()]})).unwrap();
    tool_key(&mut app, ToolKey::Enter);
    assert_eq!(app.session.tool_id(), "selection");
    let b = selected_image(&app).geometric_bounds().unwrap();
    assert!(
        (b.x0 - whole.x0).abs() < 1e-6 && (b.width() - whole.width() / 2.0).abs() < 1e-6 && (b.height() - whole.height()).abs() < 1e-6,
        "{b:?} of {whole:?}"
    );
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(selected_image(&app).geometric_bounds(), Some(whole), "one undo step");
    // Without an image selected there's nothing to crop.
    app.run("select.none", json!({})).unwrap();
    assert!(!crate::menus::enabled(&app, "ui.cropImage") && app.run("ui.cropImage", json!({})).is_err());
}

/// With Crop Image in use and room to spare, the Control bar shows the cropping options: the
/// resolution, the box's position and size, and Apply and Cancel.
#[test]
fn the_control_bar_shows_crop_image_s_options_with_apply_and_cancel() {
    use crate::tests_removeanchors::{control_frame, has};
    let mut app = app();
    let dir = Folder::new("ui-place-crop-bar");
    app.run("file.place", json!({"path": dir.file("crop.png", &png(100, 50, 72.0)), "link": false})).unwrap();
    app.run("ui.cropImage", json!({})).unwrap();
    let ctx = window(&app);
    let bar = control_frame(&mut app, &ctx, vec![]);
    for s in ["PPI", "X", "Y", "W", "H", "Apply", "Cancel"] {
        assert!(has(&bar, s), "Crop Image: {s} missing from {:?}", bar.iter().map(|(t, _)| t).collect::<Vec<_>>());
    }
}

/// Crop Image's W field steps by a whole centimeter, and by 0.1 cm with Smaller Steps for X, Y, W and H in Large Units on.
#[test]
fn the_crop_box_steps_by_the_units_own_step_with_the_preference_on() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let dir = Folder::new("ui-place-crop-steps");
    // 200 points, 7.06 cm, wide.
    let path = dir.file("crop.png", &png(200, 200, 72.0));
    for (on, step) in [(false, 1.0), (true, 0.1)] {
        let mut app = app();
        app.run("document.setUnits", json!({"units": "Centimeters"})).unwrap();
        app.run("prefs.set", json!({"key": "transformUnitSteps", "value": on})).unwrap();
        app.run("file.place", json!({"path": path, "link": false})).unwrap();
        app.run("ui.cropImage", json!({})).unwrap();
        let mut bar = super::panel_harness::Panel::new(app, crate::toolbar::control_bar_options);
        bar.room(vec2(1600.0, 200.0));
        bar.type_into("Width", "3");
        bar.click_role("Width", Role::SPIN_BUTTON);
        bar.key(Key::ArrowUp, Modifiers::NONE);
        let width = bar.numeric_role("Width", Role::SPIN_BUTTON).and_then(|n| n.value).unwrap();
        assert!((width - 3.0 - step).abs() < 1e-6, "preference {on}: {width}");
    }
}

/// In a document in picas, a number typed without a unit into Crop Image's W is in points while Numbers Without Units Are
/// Points is on and in picas while it is off.
#[test]
fn the_crop_box_reads_a_bare_number_in_picas_by_the_preference() {
    let dir = Folder::new("ui-place-crop-picas");
    let path = dir.file("crop.png", &png(200, 200, 72.0));
    for (on, points) in [(true, 12.0), (false, 144.0)] {
        let mut app = app();
        app.run("document.setUnits", json!({"units": "Picas"})).unwrap();
        app.run("prefs.set", json!({"key": "numbersWithoutUnitsArePoints", "value": on})).unwrap();
        app.run("file.place", json!({"path": path, "link": false})).unwrap();
        app.run("ui.cropImage", json!({})).unwrap();
        let mut bar = super::panel_harness::Panel::new(app, crate::toolbar::control_bar_options);
        bar.room(vec2(1600.0, 200.0));
        bar.type_into("Width", "12");
        let width = bar.app().session.tool_options()["rect"][2].as_f64().unwrap();
        assert!((width - points).abs() < 1e-6, "preference {on}: {width}");
    }
}

/// With Right-Click W or H to Choose a Unit on, a unit picked for Crop Image's W shows in both size fields, and a number
/// typed next sets the crop box in it.
#[test]
fn the_crop_box_takes_a_unit_picked_for_its_width() {
    use craft::ui::contract::Role;
    let dir = Folder::new("ui-place-crop-unit");
    let mut app = app();
    app.run("prefs.set", json!({"key": "sizeUnitMenu", "value": true})).unwrap();
    app.run("file.place", json!({"path": dir.file("crop.png", &png(144, 72, 72.0)), "link": false})).unwrap();
    app.run("ui.cropImage", json!({})).unwrap();
    let mut bar = super::panel_harness::Panel::new(app, crate::toolbar::control_bar_options);
    bar.room(vec2(1600.0, 200.0));
    bar.secondary_click_role("Width", Role::SPIN_BUTTON);
    bar.click_menu_item("Inches");
    let shown = |bar: &super::panel_harness::Panel, name| bar.numeric_role(name, Role::SPIN_BUTTON).and_then(|n| n.value).unwrap();
    assert!((shown(&bar, "Width") - 2.0).abs() < 1e-6 && (shown(&bar, "Height") - 1.0).abs() < 1e-6);
    bar.type_into("Width", "1.5");
    let width = bar.app().session.tool_options()["rect"][2].as_f64().unwrap();
    assert!((width - 108.0).abs() < 1e-6, "{width}");
}

/// A resolution typed above the image's own is held to it and the status bar shows the range; Escape puts back the
/// resolution an edit began from, and one set from outside during the edit stays; and the status bar shows why an image
/// of less than 1 ppi takes no resolution.
#[test]
fn the_crop_resolution_field_reports_a_value_it_cannot_set() {
    use craft::ui::contract::Role;
    use craft::ui::runtime::env::Env;
    use craft::ui::text::TextWords;
    use egui::{Key, Modifiers};
    let dir = Folder::new("ui-place-crop-ppi");
    let bar_over = |scale: f64, link: bool| {
        let mut app = app();
        app.run("file.place", json!({"path": dir.file("crop.png", &png(10, 5, 72.0)), "link": link})).unwrap();
        app.run("object.scale", json!({"sx": scale})).unwrap();
        app.run("ui.cropImage", json!({})).unwrap();
        let mut bar = super::panel_harness::Panel::new(app, crate::toolbar::control_bar_options);
        bar.room(vec2(1600.0, 200.0));
        bar
    };
    let mut bar = bar_over(100.0, false);
    let ppi = |bar: &super::panel_harness::Panel| bar.app().session.tool_options()["ppi"].clone();
    bar.app().status("");
    bar.type_into("Resolution", "36");
    assert_eq!(ppi(&bar), json!(36.0));
    assert_eq!(bar.app().ui.status, "", "a resolution in the range has no message");
    bar.type_into("Resolution", "500");
    let limit = ppi(&bar).as_f64().unwrap();
    assert!((limit - 72.0).abs() < 1e-6, "{limit}");
    let env = Env::of_root(bar.ctx());
    let number = |value| env.units().number(value, 0..=2);
    let expected = env.words::<TextWords>().range_number.fill(&[("low", &number(1.0)), ("high", &number(72.0))]);
    assert_eq!(bar.app().ui.status, expected);

    // The image's own resolution chosen, then none chosen.
    for before in [json!(limit), Value::Null] {
        bar.app().run("tool.setOption", json!({"key": "ppi", "value": before})).unwrap();
        bar.click_role("Resolution", Role::SPIN_BUTTON);
        bar.key(Key::A, Modifiers::COMMAND);
        bar.type_text("20");
        assert_eq!(ppi(&bar), json!(20.0), "the resolution follows the typing");
        bar.key(Key::Escape, Modifiers::NONE);
        bar.frame();
        assert_eq!(ppi(&bar), before, "Escape puts it back");
    }
    bar.click_role("Resolution", Role::SPIN_BUTTON);
    bar.key(Key::A, Modifiers::COMMAND);
    bar.type_text("20");
    bar.app().run("tool.setOption", json!({"key": "ppi", "value": 50})).unwrap();
    bar.frame();
    assert_eq!(ppi(&bar), json!(50.0), "a resolution set from outside during the edit stays");

    // A linked image of 600 ppi can be cropped to 300 at most.
    let mut bar = bar_over(12.0, true);
    bar.frame();
    let shown = bar.numeric_role("Resolution", Role::SPIN_BUTTON).and_then(|n| n.value).unwrap();
    assert!((shown - 600.0).abs() < 1e-6, "its own resolution shows as it is: {shown}");
    bar.type_into("Resolution", "400");
    assert_eq!(ppi(&bar), json!(300.0));
    let expected = env.words::<TextWords>().range_number.fill(&[("low", &number(1.0)), ("high", &number(300.0))]);
    assert_eq!(bar.app().ui.status, expected);

    // A pixel 144 points wide: half a pixel per inch.
    let mut bar = bar_over(14400.0, false);
    bar.type_into("Resolution", "5");
    assert!(ppi(&bar).is_null());
    assert_eq!(bar.app().ui.status, "`ppi` can't be more than 0.5 for this image");
}

/// A value typed for one image in Crop Image's fields and not entered is dropped when another image is selected.
#[test]
fn an_unfinished_crop_value_does_not_reach_another_image() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let dir = Folder::new("ui-place-crop-other");
    let path = dir.file("crop.png", &png(100, 50, 72.0));
    for (label, option) in [("Resolution", "/ppi"), ("Width", "/rect/2")] {
        let mut app = app();
        let [first, second] = [(); 2].map(|()| {
            app.run("file.place", json!({"path": path, "link": false})).unwrap();
            selected_image(&app).id.0
        });
        app.run("select.set", json!({"ids": [first]})).unwrap();
        app.run("ui.cropImage", json!({})).unwrap();
        let mut bar = super::panel_harness::Panel::new(app, crate::toolbar::control_bar_options);
        bar.room(vec2(1600.0, 200.0));
        bar.click_role(label, Role::SPIN_BUTTON);
        bar.key(Key::A, Modifiers::COMMAND);
        bar.type_text("20+");
        bar.app().run("select.set", json!({"ids": [second]})).unwrap();
        bar.frame();
        bar.type_text("30");
        bar.key(Key::Enter, Modifiers::NONE);
        let app = bar.app();
        assert_eq!(app.session.tool_id(), "cropImage", "{label}");
        let set = app.session.tool_options().pointer(option).and_then(Value::as_f64).expect(label);
        assert!((set - 30.0).abs() < 1e-6, "{label}: the second image takes 30, not 20+30: {set}");
    }
}

/// The PPI list drops its highlighted preset when another image is selected.
#[test]
fn a_highlighted_crop_resolution_does_not_reach_another_image() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let dir = Folder::new("ui-place-crop-ppi-other");
    let path = dir.file("crop.png", &png(100, 50, 300.0));
    let mut app = app();
    let [first, second] = [(); 2].map(|()| {
        app.run("file.place", json!({"path": path, "link": false})).unwrap();
        selected_image(&app).id.0
    });
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("ui.cropImage", json!({})).unwrap();
    let mut bar = super::panel_harness::Panel::new(app, crate::toolbar::control_bar_options);
    bar.room(vec2(1600.0, 200.0));
    bar.click_role("PPI", Role::COMBO_BOX);
    bar.hover("96 ppi");
    assert!(bar.shows_role("96 ppi", Role::LIST_BOX_OPTION), "the PPI list is open");
    bar.app().run("select.set", json!({"ids": [second]})).unwrap();
    bar.frame();
    bar.key(Key::Enter, Modifiers::NONE);
    bar.frame();
    let app = bar.app();
    assert_eq!(app.session.tool_id(), "cropImage");
    assert!(app.session.tool_options().get("ppi").is_none());
}

/// Crop Image's Apply and Object › Rasterize say in the status bar when the image couldn't be
/// decoded, as raster exports do.
#[test]
fn crop_and_rasterize_say_in_the_status_bar_when_an_image_could_not_be_decoded() {
    const WARNING: &str = "an image couldn't be decoded and is missing from the picture";
    // A PNG whose header reads but whose pixel data is cut short.
    let mut app = app();
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png(100, 50, 72.0), json!({}));
    let whole = selected_image(&app).geometric_bounds().unwrap();
    app.run("ui.cropImage", json!({})).unwrap();
    app.run("tool.setOption", json!({"key": "rect", "value": [whole.x0, whole.y0, whole.width() / 2.0, whole.height()]})).unwrap();
    app.status("");
    tool_key(&mut app, vectorcraft_tools::ToolKey::Enter);
    assert_eq!(app.ui.status, WARNING, "Crop Image's Apply");
    // Undo puts the image back as placed; then Rasterize runs on it.
    app.run("edit.undo", json!({})).unwrap();
    app.status("");
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    assert_eq!(app.ui.status, WARNING, "Rasterize");
}

/// One headless frame of the whole window at `time` → how long the app asked to wait before the
/// next one.
fn frame_at(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> std::time::Duration {
    // The app's background work (the link-watch look) runs on host time; drive it with this test's
    // simulated seconds rather than the real monotonic clock, as the window loop would.
    app.now_override = Some(time);
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(time), ..Default::default() };
    let out = crate::testing::app_frame(app, ctx, raw);
    out.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
}

/// The window sits idle for `secs` from `*time` (a frame now, then only the frames the app asks
/// for) or until `done` → whether it was.
fn idle(app: &mut VectorcraftApp, ctx: &egui::Context, time: &mut f64, secs: f64, done: &dyn Fn(&VectorcraftApp) -> bool) -> bool {
    let end = *time + secs;
    loop {
        let wait = frame_at(app, ctx, *time);
        if done(app) {
            return true;
        }
        let next = *time + wait.as_secs_f64().max(1.0 / 60.0);
        if next > end {
            *time = end;
            return false;
        }
        // The look runs on a worker thread, in real time: the clock waits for it to finish, else a
        // busy machine's slow look outlasts the simulated seconds and the test fails at random.
        if app.session.link_scan.is_some() {
            app.session.wait_link_scan();
            continue;
        }
        *time = next;
    }
}

/// The text of the one selected type object.
fn selected_text(app: &VectorcraftApp) -> String {
    let st = app.session.active().unwrap();
    let NodeKind::Text(t) = &st.doc.node(st.selection.objects[0]).unwrap().kind else { panic!("not type") };
    t.plain_text()
}

/// The undo steps of the active document.
fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The first selected object's width.
fn selected_width(app: &VectorcraftApp) -> f64 {
    let st = app.session.active().unwrap();
    st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().width()
}

const NOTES: &[u8] = b"one\r\ntwo\r\n\r\nthree\r\n";

/// A DXF drawing of one 100 × 50 line.
const LINE_DXF: &[u8] = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n100\n21\n50\n0\nENDSEC\n0\nEOF\n";

/// Two pages: 100 × 100 and 300 × 100.
fn two_pages() -> [PdfPage; 2] {
    [PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f"), PdfPage::new(300.0, 100.0, "1 0 0 rg 0 0 30 30 re f")]
}

/// Same-named PDFs keep their own click size when their page options change it.
#[test]
fn browser_place_same_named_pdfs_keep_each_click_at_full_size() {
    let mut app = app();
    let ctx = window(&app);
    let picker = scripted(&mut app);
    let first = pdf(&two_pages(), None);
    let second = pdf(&[PdfPage::new(200.0, 100.0, "0 g 0 0 20 10 re f"), PdfPage::new(400.0, 100.0, "0 g 0 0 40 10 re f")], None);
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("same.pdf", &first), ("same.pdf", &second)]);
    poll(&mut app, &ctx);
    answer(&mut app, &[("link", json!(false)), ("showImportOptions", json!(true))]);
    for (width, center) in [(300.0, 60.0), (400.0, 110.0)] {
        click(&mut app);
        assert_eq!(dialog_kind(&app).as_deref(), Some(PDF_IMPORT));
        answer(&mut app, &[("page", json!(2))]);
        let st = app.session.active().unwrap();
        let bounds = st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap();
        assert_eq!((bounds.width().round(), bounds.center()), (width, craft_geom::Point::new(center, 60.0)));
    }
}

/// A browser HP-GL cursor click keeps native size with import options turned off.
#[test]
fn browser_place_hpgl_click_keeps_native_size_without_import_options() {
    let mut app = app();
    let ctx = window(&app);
    let picker = scripted(&mut app);
    let pages = format!("IN;SP1;{}", "PA0,0;PD10000000,10000000;PU;PG;".repeat(27));
    app.run("file.place", json!({})).unwrap();
    // Two files load the cursor (one file is placed at once).
    picker.answer_contents(&[("pages.plt", pages.as_bytes()), ("line.plt", b"IN;SP1;PA0,0;PD1016,0;PU;")]);
    poll(&mut app, &ctx);
    answer(&mut app, &[("link", json!(false)), ("showImportOptions", json!(false))]);
    assert_eq!(app.session.tool_options()["count"], 2);
    click(&mut app);
    let st = app.session.active().unwrap();
    let group = st.doc.node(st.selection.objects[0]).unwrap();
    let children = group.children().unwrap();
    assert_eq!(children.len(), 25);
    for child in children {
        let b = child.visual_bounds().unwrap();
        assert!((b.width() - 708_661.0).abs() < 2.0, "{b:?}");
        assert!([b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= vectorcraft_doc::MAX_COORD));
    }
    assert!(app.ui.status.contains("don't fit on the canvas"), "{}", app.ui.status);
}

/// A deliberate drag keeps its box even when it equals that source's queued dimensions.
#[test]
fn browser_place_same_named_pdfs_keep_an_exact_size_drag_box() {
    let mut app = app();
    let ctx = window(&app);
    let picker = scripted(&mut app);
    let first = pdf(&two_pages(), None);
    let second = pdf(&[PdfPage::new(200.0, 100.0, "0 g 0 0 20 10 re f"), PdfPage::new(400.0, 100.0, "0 g 0 0 40 10 re f")], None);
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("same.pdf", &first), ("same.pdf", &second)]);
    poll(&mut app, &ctx);
    answer(&mut app, &[("link", json!(false)), ("showImportOptions", json!(true))]);
    cursor_gesture(&mut app, vectorcraft_tools::Mods::default(), (110.0, 110.0));
    assert_eq!(dialog_kind(&app).as_deref(), Some(PDF_IMPORT));
    answer(&mut app, &[("page", json!(2))]);
    let st = app.session.active().unwrap();
    let bounds = st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap();
    assert_eq!((bounds.width().round(), bounds.center()), (100.0, craft_geom::Point::new(60.0, 60.0)));
}

/// A locked PDF must not make a same-named unlocked PDF discard its deliberate drag size.
#[test]
fn browser_place_same_named_pdfs_keep_password_checks_separate() {
    let mut app = app();
    let ctx = window(&app);
    let picker = scripted(&mut app);
    let first = pdf(&two_pages(), None);
    let locked = pdf(&two_pages(), Some("pw"));
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("same.pdf", &first), ("same.pdf", &locked)]);
    poll(&mut app, &ctx);
    answer(&mut app, &[("link", json!(false)), ("showImportOptions", json!(false))]);
    // The unlocked file's 100-by-100 drag is deliberate. It is not the locked file's click.
    cursor_gesture(&mut app, vectorcraft_tools::Mods::default(), (110.0, 110.0));
    assert_eq!(dialog_kind(&app), None);
    assert_eq!(selected_width(&app).round(), 100.0);
    click(&mut app);
    assert!(dialog_kind(&app).is_some(), "the other source still asks for its password");
    answer(&mut app, &[("password", json!("pw"))]);
    assert_eq!(dialog_kind(&app), None);
    assert_eq!(selected_width(&app).round(), 100.0);
}

#[test]
fn show_import_options_is_a_place_option_saved_with_the_preferences() {
    let mut app = app();
    let dir = Folder::new("ui-place-show-import-options");
    let notes = dir.file("notes.txt", NOTES);
    app.run("file.place", json!({"paths": [notes]})).unwrap();
    assert!(flag(&app, "showImportOptions"), "on by default");
    // On: the text file asks for its import options first.
    answer(&mut app, &[]);
    assert_eq!(dialog_kind(&app).as_deref(), Some(TEXT_IMPORT));
    dismiss(&mut app);
    // Off: it is placed at once, and the next Place dialog starts off.
    app.run("file.place", json!({"paths": [notes]})).unwrap();
    answer(&mut app, &[("showImportOptions", json!(false))]);
    assert_eq!(dialog_kind(&app), None);
    assert!(selected_text(&app).contains("three"));
    assert!(!app.ui.place_import_options);
    app.run("file.place", json!({"paths": [notes]})).unwrap();
    assert!(!flag(&app, "showImportOptions"), "remembered");
    // `showImportOptions` given with `paths` sets the dialog's checkbox.
    app.run("file.place", json!({"paths": [notes], "showImportOptions": true})).unwrap();
    assert!(flag(&app, "showImportOptions"));
    // Saved with the preferences; older preferences without it start on.
    let saved = serde_json::to_value(&app.ui).unwrap();
    assert_eq!(saved["place_import_options"], false);
    let old: crate::UiState = serde_json::from_value(json!({"place_link": false})).unwrap();
    assert!(old.place_import_options && old.text_import.is_null());
}

#[test]
fn with_show_import_options_off_a_file_takes_the_options_confirmed_last() {
    let mut app = app();
    let b64 = vectorcraft_format::base64_encode;
    // Nothing confirmed yet: file.place's defaults.
    app.run("file.place", json!({"name": "a.txt", "dataBase64": b64(NOTES), "showImportOptions": false})).unwrap();
    assert_eq!(dialog_kind(&app), None);
    let plain = selected_text(&app);
    // Text Import Options remembers what it confirmed, and the next text file starts from it.
    app.run("file.place", json!({"name": "b.txt", "dataBase64": b64(NOTES)})).unwrap();
    assert_eq!(dialog_kind(&app).as_deref(), Some(TEXT_IMPORT));
    answer(
        &mut app,
        &[("removeLineReturns", json!(true)), ("removeParagraphReturns", json!(true)), ("replaceSpaces", json!(true)), ("spaces", json!(4))],
    );
    assert_eq!(selected_text(&app), "one two\nthree");
    assert_ne!(plain, "one two\nthree");
    app.run("file.place", json!({"name": "c.txt", "dataBase64": b64(NOTES)})).unwrap();
    assert!(flag(&app, "removeLineReturns") && flag(&app, "replaceSpaces"));
    assert_eq!(fields(&app)["spaces"].as_f64(), Some(4.0));
    dismiss(&mut app);
    app.run("file.place", json!({"name": "d.txt", "dataBase64": b64(NOTES), "showImportOptions": false})).unwrap();
    assert_eq!((dialog_kind(&app), selected_text(&app).as_str()), (None, "one two\nthree"));
    // A DXF drawing: placed without asking, with the fit chosen last.
    app.run("file.place", json!({"name": "line.dxf", "dataBase64": b64(LINE_DXF), "showImportOptions": false})).unwrap();
    assert_eq!(dialog_kind(&app), None);
    let unfitted = selected_width(&app);
    app.ui.dxf_import = json!({"fit": true});
    app.run("file.place", json!({"name": "line.dxf", "dataBase64": b64(LINE_DXF), "showImportOptions": false})).unwrap();
    assert_eq!(dialog_kind(&app), None);
    assert!(selected_width(&app) > unfitted + 1.0, "fitted: {} vs {unfitted}", selected_width(&app));
    app.run("file.place", json!({"name": "line.dxf", "dataBase64": b64(LINE_DXF)})).unwrap();
    assert_eq!(dialog_kind(&app).as_deref(), Some(DXF_IMPORT), "on: it asks");
    dismiss(&mut app);
    // A PDF with several pages: its first page, without asking.
    let pages = two_pages();
    let two = pdf(&pages, None);
    app.run("file.place", json!({"name": "two.pdf", "dataBase64": b64(&two), "showImportOptions": false})).unwrap();
    assert_eq!(dialog_kind(&app), None);
    assert!((selected_width(&app) - 100.0).abs() < 0.01, "page 1: {}", selected_width(&app));
    // An encrypted PDF still asks for its password, and then places its first page.
    let locked = pdf(&pages, Some("pw"));
    app.run("file.place", json!({"name": "locked.pdf", "dataBase64": b64(&locked), "showImportOptions": false})).unwrap();
    assert!(dialog_kind(&app).is_some(), "the password dialog");
    answer(&mut app, &[("password", json!("pw"))]);
    assert_eq!(dialog_kind(&app), None, "no page to pick");
    assert!((selected_width(&app) - 100.0).abs() < 0.01, "page 1: {}", selected_width(&app));
    // Given `page`, it asks for the password and places that page.
    app.run("file.place", json!({"name": "locked.pdf", "dataBase64": b64(&locked), "page": 2, "showImportOptions": false})).unwrap();
    answer(&mut app, &[("password", json!("pw"))]);
    assert!((selected_width(&app) - 300.0).abs() < 0.01, "page 2: {}", selected_width(&app));
    // A page past the last one is refused once the file is unlocked, not placed as another page.
    let before = undo_steps(&app);
    app.run("file.place", json!({"name": "locked.pdf", "dataBase64": b64(&locked), "page": 9, "showImportOptions": false})).unwrap();
    answer(&mut app, &[("password", json!("pw"))]);
    assert_eq!(undo_steps(&app), before, "page 9 is not placed");
    dismiss(&mut app);
    // A value that is not true or false is refused, and nothing is placed.
    for bad in [json!("no"), json!(0)] {
        assert!(app.run("file.place", json!({"name": "e.txt", "dataBase64": b64(NOTES), "showImportOptions": bad})).is_err());
    }
    assert_eq!((dialog_kind(&app), undo_steps(&app)), (None, before));
}

#[test]
fn the_place_cursors_files_ask_for_their_import_options_when_show_import_options_is_on() {
    let mut app = app();
    let dir = Folder::new("ui-place-cursor-import-options");
    let a = dir.file("a.png", &png(10, 10, 72.0));
    let notes = dir.file("notes.txt", NOTES);
    // On: a drag over the text file asks for its import options, and OK places it.
    app.run("file.place", json!({"paths": [notes, a]})).unwrap();
    answer(&mut app, &[]);
    assert_eq!(app.session.tool_options()["count"], 2);
    cursor_gesture(&mut app, vectorcraft_tools::Mods::default(), (210.0, 110.0));
    assert_eq!(dialog_kind(&app).as_deref(), Some(TEXT_IMPORT));
    answer(&mut app, &[]);
    assert!(selected_text(&app).contains("three"));
    // A click on a PDF places the page chosen at its own size, centered where the click put the
    // first page; a drag keeps its box.
    let two = dir.file("two.pdf", &pdf(&two_pages(), None));
    app.run("file.place", json!({"paths": [two, a, two]})).unwrap();
    answer(&mut app, &[("link", json!(false))]);
    click(&mut app);
    assert_eq!(dialog_kind(&app).as_deref(), Some(PDF_IMPORT));
    answer(&mut app, &[("page", json!(2))]);
    let st = app.session.active().unwrap();
    let b = st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.width().round(), b.center()), (300.0, craft_geom::Point::new(60.0, 60.0)));
    app.run("file.place", json!({"paths": [two, a]})).unwrap();
    answer(&mut app, &[("link", json!(false))]);
    cursor_gesture(&mut app, vectorcraft_tools::Mods::default(), (60.0, 60.0));
    assert_eq!(dialog_kind(&app).as_deref(), Some(PDF_IMPORT));
    dismiss(&mut app);
    // Off: the cursor's files are placed at once, with the options confirmed last.
    app.run("file.place", json!({"paths": [notes, a]})).unwrap();
    answer(&mut app, &[("showImportOptions", json!(false))]);
    assert_eq!(app.session.tool_options()["count"], 2);
    click(&mut app);
    assert_eq!(dialog_kind(&app), None);
    assert!(selected_text(&app).contains("three"));
    // A cursor loaded by file.place.queue places at once, as before.
    app.run("file.place", json!({"paths": [a, notes]})).unwrap();
    answer(&mut app, &[]);
    app.run("file.place.queue", json!({"paths": [notes, a]})).unwrap();
    click(&mut app);
    assert_eq!(dialog_kind(&app), None);
}

/// A Shift-click of the place cursor asks for the current file's import options however the
/// cursor was loaded; a file without import options, and a Shift-drag, place as before.
#[test]
fn a_shift_click_of_the_place_cursor_asks_for_the_files_import_options() {
    let mut app = app();
    let dir = Folder::new("ui-place-cursor-shift-click");
    let a = dir.file("a.png", &png(10, 10, 72.0));
    let notes = dir.file("notes.txt", NOTES);
    let line = dir.file("line.dxf", LINE_DXF);
    let shift = vectorcraft_tools::Mods { shift: true, ..Default::default() };
    let count = |app: &VectorcraftApp| app.session.tool_options()["count"].as_u64();
    let load = |app: &mut VectorcraftApp, paths: Value, show: bool| {
        app.run("file.place", json!({ "paths": paths })).unwrap();
        answer(app, &[("showImportOptions", json!(show))]);
    };
    // Show Import Options off: a Shift-click on a text file opens Text Import Options, whose OK
    // places it.
    load(&mut app, json!([notes, line, a]), false);
    assert_eq!(count(&app), Some(3));
    cursor_gesture(&mut app, shift, (10.0, 10.0));
    assert_eq!(dialog_kind(&app).as_deref(), Some(TEXT_IMPORT));
    answer(&mut app, &[]);
    assert_eq!(dialog_kind(&app), None);
    assert!(selected_text(&app).contains("three"));
    assert_eq!(count(&app), Some(2), "the cursor goes on to the next file");
    // A DXF drawing opens DXF Import Options.
    cursor_gesture(&mut app, shift, (10.0, 10.0));
    assert_eq!(dialog_kind(&app).as_deref(), Some(DXF_IMPORT));
    dismiss(&mut app);
    // A PNG image has no import options: it is placed.
    let placed = images(&app, 0);
    cursor_gesture(&mut app, shift, (10.0, 10.0));
    assert_eq!((dialog_kind(&app), images(&app, 0)), (None, placed + 1));
    // Show Import Options on: one dialog, not two.
    load(&mut app, json!([notes, a]), true);
    cursor_gesture(&mut app, shift, (10.0, 10.0));
    assert_eq!(dialog_kind(&app).as_deref(), Some(TEXT_IMPORT));
    answer(&mut app, &[]);
    assert_eq!(dialog_kind(&app), None);
    // Off, a Shift-drag places at once, as a drag does.
    load(&mut app, json!([notes, a]), false);
    cursor_gesture(&mut app, shift, (200.0, 10.0));
    assert_eq!(dialog_kind(&app), None);
    assert!(selected_text(&app).contains("three"));
    // A plain click places at once.
    let placed = images(&app, 0);
    click(&mut app);
    assert_eq!((dialog_kind(&app), images(&app, 0)), (None, placed + 1));
    // A cursor loaded by file.place.queue with a `page`: the Shift-click still asks for the page.
    let pages = two_pages();
    let two = dir.file("two.pdf", &pdf(&pages, None));
    app.run("file.place.queue", json!({"paths": [two], "link": false, "page": 2})).unwrap();
    cursor_gesture(&mut app, shift, (10.0, 10.0));
    assert_eq!(dialog_kind(&app).as_deref(), Some(PDF_IMPORT));
    dismiss(&mut app);
    // A one-page PDF opens no dialog, and is placed with the options the cursor was loaded with.
    let one = dir.file("one.pdf", &pdf(&pages[..1], None));
    app.run("file.place.queue", json!({"paths": [one], "link": false, "crop": "bounding"})).unwrap();
    cursor_gesture(&mut app, shift, (10.0, 10.0));
    assert_eq!(dialog_kind(&app), None);
    assert!((selected_width(&app) - 10.0).abs() < 0.01, "the bounding box: {}", selected_width(&app));
}

/// An encrypted PDF in the place cursor asks for its password when clicked, with Show Import
/// Options on or off, and the password's OK places it where the click put it.
#[test]
fn an_encrypted_pdf_in_the_place_cursor_asks_for_its_password_when_clicked() {
    let mut app = app();
    let dir = Folder::new("ui-place-cursor-encrypted-pdf");
    let a = dir.file("a.png", &png(10, 10, 72.0));
    let pages = two_pages();
    let locked = dir.file("locked.pdf", &pdf(&pages, Some("pw")));
    // The click gives the box of the size the cursor holds it at, a letter page.
    let center = craft_geom::Point::new(316.0, 406.0);
    let placed = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        let b = st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap();
        (b.width().round(), b.center())
    };
    for show in [false, true] {
        app.run("file.place", json!({"paths": [locked, a]})).unwrap();
        answer(&mut app, &[("showImportOptions", json!(show)), ("link", json!(false))]);
        assert_eq!(app.session.tool_options()["count"], 2, "kept in the cursor");
        click(&mut app);
        assert!(dialog_kind(&app).is_some(), "the password dialog");
        answer(&mut app, &[("password", json!("pw"))]);
        if show {
            // Unlocked, it asks for the page.
            assert_eq!(dialog_kind(&app).as_deref(), Some(PDF_IMPORT));
            answer(&mut app, &[]);
        }
        assert_eq!((dialog_kind(&app), placed(&app)), (None, (100.0, center)), "Show Import Options {show}");
    }
    // A cursor loaded by file.place.queue asks too, also with a `page`, which it then places.
    app.run("file.place.queue", json!({"paths": [locked, a], "link": false, "page": 2})).unwrap();
    click(&mut app);
    assert!(dialog_kind(&app).is_some(), "the password dialog");
    answer(&mut app, &[("password", json!("pw"))]);
    assert_eq!((dialog_kind(&app), placed(&app).0), (None, 300.0), "page 2");
    // File › Place of it with a `page` and Show Import Options on asks for the password too.
    crate::place::run_for_user(&mut app, &json!({"path": locked, "link": false, "page": 1})).unwrap();
    assert!(dialog_kind(&app).is_some());
    dismiss(&mut app);
    // An encrypted PDF whose name has no PDF extension is still left out of the cursor.
    let misnamed = dir.file("locked.dat", &pdf(&pages, Some("pw")));
    let r = app.run("file.place.queue", json!({"paths": [a, misnamed]})).unwrap();
    assert_eq!((&r["count"], &r["skipped"][0]["name"]), (&json!(1), &json!("locked.dat")), "{r}");
}

/// A cursor loaded again after the Place dialog loaded it with Show Import Options on (a queue set
/// on the Place tool) places its files at once.
#[test]
fn a_place_cursor_loaded_again_no_longer_asks_for_import_options() {
    let mut app = app();
    let dir = Folder::new("ui-place-cursor-reloaded");
    let a = dir.file("a.png", &png(10, 10, 72.0));
    let notes = dir.file("notes.txt", NOTES);
    app.run("file.place", json!({"paths": [notes, a]})).unwrap();
    answer(&mut app, &[]);
    let entries: Vec<Value> = [(&notes, "notes.txt"), (&a, "a.png")]
        .iter()
        .map(|(path, name)| json!({"params": {"path": path}, "name": name, "width": 190, "height": 90}))
        .collect();
    assert_eq!(app.session.tool_id(), "place");
    app.run("tool.setOption", json!({"values": {"queue": {"entries": entries}}})).unwrap();
    click(&mut app);
    assert_eq!(dialog_kind(&app), None);
    assert!(selected_text(&app).contains("three"));
}

/// The import options a click of a cursor loaded within automation roots asks for place within
/// those roots when OK is pressed, by the person at the keyboard too: a file outside them is not
/// read. One inside them is placed.
#[test]
fn the_import_options_a_place_cursor_asks_for_place_within_its_roots() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};
    let mut app = app();
    let dir = Folder::new("ui-place-cursor-ask-roots");
    std::fs::create_dir_all(dir.join("in")).unwrap();
    std::fs::create_dir_all(dir.join("b")).unwrap();
    let a = dir.file("in/a.png", &png(10, 10, 72.0));
    let notes = dir.file("in/notes.txt", NOTES);
    let two = dir.file("in/two.pdf", &pdf(&two_pages(), None));
    let locked = dir.file("in/locked.pdf", &pdf(&two_pages(), Some("pw")));
    let outside_pdf = dir.file("outside.pdf", &pdf(&two_pages(), None));
    let roots = AutomationRoots::new(&[&dir.join("in")], &[]).unwrap();
    let narrower = AutomationRoots::new(&[&dir.join("b")], &[]).unwrap();
    // The cursor loaded within the roots with `file` first, and the first file clicked.
    let ask = |app: &mut VectorcraftApp, file: &str| {
        confine(roots.as_ref(), || {
            app.run("file.place", json!({"paths": [file, a]})).unwrap();
            answer(app, &[("link", json!(false))]);
        });
        assert_eq!(app.session.tool_options()["count"], 2);
        unconfined(|| click(app));
    };
    let before = undo_steps(&app);
    // A caller with roots of its own confirms within those: the file in the cursor's roots but
    // outside the caller's is not placed.
    ask(&mut app, &notes);
    assert_eq!(dialog_kind(&app).as_deref(), Some(TEXT_IMPORT));
    confine(narrower.as_ref(), || answer(&mut app, &[]));
    assert_eq!(undo_steps(&app), before, "outside the caller's roots");
    dismiss(&mut app);
    // The PDF's OK, its file outside the roots: nothing is placed.
    ask(&mut app, &two);
    assert_eq!(dialog_kind(&app).as_deref(), Some(PDF_IMPORT));
    unconfined(|| answer(&mut app, &[("path", json!(outside_pdf))]));
    assert_eq!(undo_steps(&app), before, "the PDF outside the roots");
    dismiss(&mut app);
    // A locked PDF's OK reads no file outside the roots either, and unlocks one inside them.
    ask(&mut app, &locked);
    for (path, still_locked) in [(&outside_pdf, true), (&two, false)] {
        unconfined(|| answer(&mut app, &[("path", json!(path)), ("password", json!("pw"))]));
        assert_eq!(flag(&app, "__locked"), still_locked, "{path}");
    }
    dismiss(&mut app);
    // The text file inside the roots is placed.
    ask(&mut app, &notes);
    unconfined(|| answer(&mut app, &[]));
    assert!(selected_text(&app).contains("three"));
    // Once the cursor is loaded again, the earlier click's import options place nothing.
    let after = undo_steps(&app);
    ask(&mut app, &notes);
    assert_eq!(dialog_kind(&app).as_deref(), Some(TEXT_IMPORT));
    app.run("file.place.queue", json!({"paths": [a]})).unwrap();
    unconfined(|| answer(&mut app, &[]));
    assert_eq!(undo_steps(&app), after);
    dismiss(&mut app);
    // So do those of a click before a queue set on the Place tool, by either caller.
    for caller in [None, Some(roots.as_ref())] {
        ask(&mut app, &notes);
        assert_eq!(dialog_kind(&app).as_deref(), Some(TEXT_IMPORT));
        let entry = json!({"params": {"path": a}, "name": "a.png", "width": 10, "height": 10});
        app.run("tool.setOption", json!({"values": {"queue": {"entries": [entry]}}})).unwrap();
        match caller {
            None => unconfined(|| answer(&mut app, &[])),
            Some(roots) => confine(roots, || answer(&mut app, &[])),
        }
        assert_eq!(undo_steps(&app), after);
        dismiss(&mut app);
    }
}

#[test]
fn a_file_placed_while_idle_follows_its_changes() {
    // The end of the first scan of the installed fonts asks for a frame.
    vectorcraft_text::FontDb::global().wait_for_installed();
    let mut app = app();
    // Every frame renders on this thread, however long it takes: a frame finished by the render
    // worker during the idle frames asks for a repaint.
    app.canvas.worker_started = true;
    app.run("prefs.set", json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let ctx = window(&app);
    let mut time = 0.0;
    idle(&mut app, &ctx, &mut time, 3.0, &|_| false);
    // A look finds the new document without links: no wakes of its own for it.
    assert_eq!(frame_at(&mut app, &ctx, time), std::time::Duration::MAX, "{:?}", ctx.repaint_causes());
    // Half a second later, before the next look is due, a file is placed. The place itself is a
    // frame (as any command); then nothing happens for 3 s.
    time += 0.5;
    let dir = Folder::new("ui-place-idle-watch");
    let path = dir.file("idle-watch.png", &png(40, 30, 72.0));
    app.run("file.place", json!({"path": path})).unwrap();
    let id = app.session.active().unwrap().selection.objects[0];
    idle(&mut app, &ctx, &mut time, 3.0, &|_| false);
    let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
    let changed = png(60, 30, 72.0);
    std::fs::write(&path, &changed).unwrap();
    // The rewritten file is dated 2 s later, however fast it was written.
    let later = std::fs::FileTimes::new().set_modified(stamp + std::time::Duration::from_secs(2));
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_times(later).unwrap();
    let hash = vectorcraft_doc::links::hash_bytes(&changed);
    let updated = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        matches!(&st.doc.node(id).unwrap().kind, NodeKind::Image(im) if im.link.as_ref().and_then(|l| l.hash.as_deref()) == Some(hash.as_str()))
    };
    assert!(idle(&mut app, &ctx, &mut time, 10.0, &updated), "the changed file was never read again");
}

/// A look whose worker ended without stamps is cleared: the app stops asking for a frame every
/// 100 ms, and the next look, on schedule, reads a changed file again.
#[test]
fn a_look_whose_worker_stopped_does_not_stop_later_looks() {
    // The end of the first scan of the installed fonts asks for a frame.
    vectorcraft_text::FontDb::global().wait_for_installed();
    let mut app = app();
    // Every frame renders on this thread: a frame finished by the render worker asks for a repaint.
    app.canvas.worker_started = true;
    app.run("prefs.set", json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let dir = Folder::new("ui-place-stopped-watch");
    let path = dir.file("stopped-watch.png", &png(40, 30, 72.0));
    app.run("file.place", json!({"path": path})).unwrap();
    let id = app.session.active().unwrap().selection.objects[0];
    let ctx = window(&app);
    let mut time = 0.0;
    idle(&mut app, &ctx, &mut time, 3.0, &|_| false);
    // A look that is due starts in this frame and is applied in the next one, at the same time.
    time += 3.0;
    frame_at(&mut app, &ctx, time);
    app.session.wait_link_scan();
    frame_at(&mut app, &ctx, time);
    assert!(app.session.link_scan.is_none());
    let scan = vectorcraft_engine::link_watch::LinkScan::default();
    scan.2.store(true, std::sync::atomic::Ordering::SeqCst);
    app.session.link_scan = Some(scan);
    // Half a second later, before the next look is due.
    time += 0.5;
    let wait = frame_at(&mut app, &ctx, time);
    assert!(app.session.link_scan.is_none(), "the look ended");
    assert!(wait > std::time::Duration::from_millis(100), "{wait:?}: {:?}", ctx.repaint_causes());
    let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
    let changed = png(60, 30, 72.0);
    std::fs::write(&path, &changed).unwrap();
    // The rewritten file is dated 2 s later, however fast it was written.
    let later = std::fs::FileTimes::new().set_modified(stamp + std::time::Duration::from_secs(2));
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_times(later).unwrap();
    let hash = vectorcraft_doc::links::hash_bytes(&changed);
    let updated = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        matches!(&st.doc.node(id).unwrap().kind, NodeKind::Image(im) if im.link.as_ref().and_then(|l| l.hash.as_deref()) == Some(hash.as_str()))
    };
    assert!(idle(&mut app, &ctx, &mut time, 10.0, &updated), "the changed file was never read again");
}

/// While a panel shows in its icon column's flyout, the looks at linked files go on, and Ask When Modified asks about a
/// file changed on disk over the flyout. A look that finishes while another confirmation is open waits for its answer.
#[test]
fn a_changed_link_asks_while_a_panel_shows_in_its_flyout() {
    let mut app = app();
    // Every frame renders on this thread: a frame finished by the render worker asks for a repaint.
    app.canvas.worker_started = true;
    app.run("prefs.set", json!({"key": "updateLinks", "value": "askWhenModified"})).unwrap();
    let dir = Folder::new("ui-place-flyout-watch");
    let path = dir.file("flyout-watch.png", &png(40, 30, 72.0));
    app.run("file.place", json!({"path": path})).unwrap();
    app.now_override = Some(0.0);
    let (mut app, mut frame) = crate::opening::tests::panel_in_flyout(app);
    app.session.wait_link_scan();
    frame(&mut app);
    let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, png(60, 30, 72.0)).unwrap();
    // The rewritten file is dated 2 s later, however fast it was written.
    let later = std::fs::FileTimes::new().set_modified(stamp + std::time::Duration::from_secs(2));
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_times(later).unwrap();
    // The scan finishes before another confirmation opens. Its result must wait for that answer,
    // rather than replacing the confirmation with the linked file's question.
    app.session.start_link_scan();
    app.session.wait_link_scan();
    crate::dialogs::confirm::ask(&mut app, "Keep this question", "", "select.none", json!({}));
    frame(&mut app);
    let (_, _, command) = crate::dialogs::confirm::open_question(&app).expect("the existing confirmation stays open");
    assert_eq!(command, "select.none", "the finished scan must not replace the existing confirmation");
    assert!(app.session.link_scan.is_some(), "the finished scan waits for the confirmation");
    dismiss(&mut app);
    // Half a second of app time a frame, for at most 10 s: a look is due every 2 s.
    let mut asked = None;
    for k in 1..=20 {
        app.now_override = Some(f64::from(k) * 0.5);
        frame(&mut app);
        if app.session.link_scan.is_some() {
            app.session.wait_link_scan();
            frame(&mut app);
        }
        asked = crate::dialogs::confirm::open_question(&app);
        if asked.is_some() {
            break;
        }
    }
    let (_, _, command) = asked.expect("Ask When Modified asks about the changed file");
    assert_eq!(command, "links.update");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");

    // A later change must start its own scan over the flyout, without the explicit start above.
    dismiss(&mut app);
    frame(&mut app);
    frame(&mut app);
    std::fs::write(&path, png(80, 30, 72.0)).unwrap();
    let later = std::fs::FileTimes::new().set_modified(stamp + std::time::Duration::from_secs(4));
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_times(later).unwrap();
    let now = app.now_override.unwrap();
    let mut asked = None;
    for k in 1..=20 {
        app.now_override = Some(now + f64::from(k) * 0.5);
        frame(&mut app);
        if app.session.link_scan.is_some() {
            app.session.wait_link_scan();
            frame(&mut app);
        }
        asked = crate::dialogs::confirm::open_question(&app);
        if asked.is_some() {
            break;
        }
    }
    let (_, _, command) = asked.expect("a new scan asks about the later change");
    assert_eq!(command, "links.update");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
}
