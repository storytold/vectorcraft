use egui::{Pos2, Shape, pos2, vec2};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::*;
use crate::menus::enabled;

include!("../../../ui-egui/src/tests/support/doc_windows/tests.rs");

/// The release and a pointer move can come in one pass. The menu follows the release.
#[test]
fn tab_menu_opens_by_where_the_secondary_button_was_released() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let tab = tab_at(&shapes, &app.session.documents()[0].title());
    let room = pos2(strip(&ctx).right() - 20.0, tab.y);
    let below = pos2(room.x, strip(&ctx).bottom() + 200.0);
    let mut release_then_move = |at: Pos2, to: Pos2| {
        let secondary =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at), secondary(true)]);
        frame(&mut app, &ctx, vec![secondary(false), egui::Event::PointerMoved(to)]);
        frame(&mut app, &ctx, vec![]);
        let shapes = frame(&mut app, &ctx, vec![]);
        shapes.iter().any(|s| matches!(s, Shape::Text(t) if t.galley.text() == "New Document"))
    };

    assert!(!release_then_move(tab, room), "a release on a tab leaves the menu closed");
    assert!(!release_then_move(below, room), "a release below the strip leaves the menu closed");
    assert!(release_then_move(room, tab), "a release beside the tabs opens the menu");
}

/// The menu beside the tabs names the document closed last, and choosing the item reopens it.
#[test]
fn the_menu_beside_the_tabs_reopens_the_document_closed_last() {
    let mut app = app_with(3);
    let title = app.session.documents()[1].title();
    app.run("file.close", json!({"index": 1})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let room = pos2(strip(&ctx).right() - 20.0, tab_at(&shapes, &app.session.documents()[0].title()).y);
    let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(room), button(room, egui::PointerButton::Secondary, true)]);
    frame(&mut app, &ctx, vec![button(room, egui::PointerButton::Secondary, false)]);
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let label = format!("Reopen “{title}”");
    let item = shapes.iter().find_map(|s| match s {
        Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
        _ => None,
    });
    let item = item.expect("the menu names the closed document");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(item), button(item, egui::PointerButton::Primary, true)]);
    frame(&mut app, &ctx, vec![button(item, egui::PointerButton::Primary, false)]);
    assert_eq!(app.session.documents().len(), 3);
    assert_eq!(app.session.documents()[1].title(), title);
    assert_eq!(app.session.active_index(), Some(1));
}

#[test]
fn a_resized_window_fits_its_document_again_unless_it_was_zoomed() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let (before, other) = (app.views[1].zoom, app.views[0].zoom);
    // Document 1's window, in front and holding the canvas, grows from its lower-right corner.
    let window = window_of(&app, &ctx, 1);
    drag(&mut app, &ctx, window.right_bottom() - vec2(2.0, 2.0), window.right_bottom() + vec2(150.0, 100.0));
    assert!(window_of(&app, &ctx, 1).width() > window.width() + 100.0, "the window grew");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1));
    assert!(app.views[1].zoom > before, "the document fits its larger window: {before} → {}", app.views[1].zoom);
    assert_eq!(app.views[0].zoom, other, "the other window keeps its size and its document's zoom");
    // A zoomed view keeps its zoom when its window changes size again.
    app.run("view.zoomIn", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let zoomed = app.views[1].zoom;
    let window = window_of(&app, &ctx, 1);
    drag(&mut app, &ctx, window.right_bottom() - vec2(2.0, 2.0), window.right_bottom() - vec2(100.0, 60.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.views[1].zoom, zoomed, "a zoomed document keeps its zoom");
}

/// The windows keep their size on the screen at every UI Scaling and have another number of interface points: a
/// document that is not current fits the points its window has now, not those of the scaling before, and one that was
/// zoomed keeps its zoom.
#[test]
fn a_document_that_is_not_current_fits_its_window_at_each_ui_scaling() {
    let _host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(3);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window and keep their size in points.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    for i in [0, 1] {
        app.run("window.arrange.floatInWindow", json!({"index": i})).unwrap();
    }
    app.run("document.activate", json!({"index": 2})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    app.views[1].zoom *= 2.0;
    let zoomed = app.views[1].zoom;
    for scaling in [1.5, 0.75, 1.0] {
        app.run("prefs.set", json!({"key": "uiScaling", "value": scaling})).unwrap();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.active_index(), Some(2), "the floating documents are not current");
        let v = app.views[0];
        // Fit Artboard leaves 30 points around the 400 × 300 artboard on the side it fills.
        let room = v.rect.size() - vec2(60.0, 60.0);
        let shown = v.canvas(app.ui_scaling(), v.rect).extent(craft_geom::Rect::new(0.0, 0.0, 400.0, 300.0));
        let filled = (shown.x / room.x).max(shown.y / room.y);
        assert!((filled - 1.0).abs() < 1e-3, "UI Scaling {scaling}: the artboard takes {filled} of the room in {:?}", v.rect);
        assert!((app.views[1].zoom - zoomed).abs() < 1e-6, "UI Scaling {scaling}: the zoomed document keeps its zoom");
    }
}

#[test]
fn tile_brings_floating_documents_back_into_the_grid() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.tile", json!({})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let docs: Vec<usize> = app.pane_rects().iter().map(|(w, _)| w.0).collect();
    assert_eq!(docs, [0, 1], "a floating document leaves the grid; the tabbed ones share it");
    assert_eq!(app.run("window.arrange.tile", json!({})).unwrap(), json!({"tiled": true, "panes": 3, "layout": "grid"}));
    frame(&mut app, &ctx, vec![]);
    let docs: Vec<usize> = app.pane_rects().iter().map(|(w, _)| w.0).collect();
    assert_eq!(docs, [0, 1, 2]);
    assert!(app.ui.floating.is_empty());
}

#[test]
fn a_document_made_current_in_presentation_mode_comes_to_the_front_after_it() {
    for change_during_presentation in [false, true] {
        let mut app = app_with(2);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        // Where the two windows overlap: document 1's title bar, over document 0's body.
        let overlap = app.ui.floating[1].place.min + vec2(60.0, 10.0);
        // Cover both an unchanged current document and one chosen while the windows are hidden.
        if !change_during_presentation {
            app.run("document.activate", json!({"index": 0})).unwrap();
            frame(&mut app, &ctx, vec![]);
        }
        app.run("view.presentation", json!({})).unwrap();
        frame(&mut app, &ctx, vec![]);
        if change_during_presentation {
            app.run("document.activate", json!({"index": 0})).unwrap();
            frame(&mut app, &ctx, vec![]);
        }
        app.run("view.presentation", json!({})).unwrap();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        click(&mut app, &ctx, overlap);
        assert_eq!(
            app.session.active_index(),
            Some(0),
            "document 0's window is in front (changed during presentation: {change_during_presentation})"
        );
    }
}

/// A floating document's tab keeps its close button: a middle click on it, as on a tab under the main strip, closes
/// the window and its document.
#[test]
fn a_floating_documents_tab_closes_its_window() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let title = app.session.documents()[0].title();
    let tab = window_tab_at(&shapes, &title, window_of(&app, &ctx, 0));
    let middle = |pressed| egui::Event::PointerButton { pos: tab, button: egui::PointerButton::Middle, pressed, modifiers: egui::Modifiers::NONE };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(tab), middle(true)]);
    frame(&mut app, &ctx, vec![middle(false)]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.documents().len(), 1, "its document closed");
    assert!(app.ui.floating.is_empty(), "its window closed");
}

/// Turning the Application Frame off and on moves the main window over the screen and back. A document's window stays
/// where it is on the desktop.
#[test]
fn a_document_window_stays_put_while_the_application_frame_goes_and_comes_back() {
    let _host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(1);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    app.support_frame_off();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    let (framed, covering) = (pos2(300.0, 200.0), pos2(0.0, 25.0));
    // The host's report of a pass: where the main window is, in the OS's points, and whether that is over the screen.
    // Returns where the document's window is, in the OS's points.
    let pass = |app: &mut VectorcraftApp, at: Pos2, over: bool| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
        // Measured before the pass, whose UI Scaling can be a new one.
        let main = screen.translate(at.to_vec2()) / ctx.zoom_factor();
        let viewports = std::iter::once((egui::ViewportId::ROOT, main_window(main))).collect();
        let mut raw = egui::RawInput { screen_rect: Some(screen), viewports, ..Default::default() };
        app.raw_input(&ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| {
            app.follow_frame(ui.ctx(), false, over);
        });
        out.textures_delta.clear();
        app.ui.floating.first().map(|w| (w.place * ctx.zoom_factor()).translate(at.to_vec2()))
    };
    let place = pass(&mut app, framed, false);
    assert!(place.is_some());
    app.ui.application_frame = false;
    assert_eq!(pass(&mut app, framed, false), place);
    assert_eq!(pass(&mut app, covering, true), place, "the frame is off");
    // UI Scaling changes the points the places are given in, and moves nothing.
    for scaling in [2.0, 1.0] {
        ctx.set_zoom_factor(scaling);
        assert_eq!(pass(&mut app, covering, true), place, "in the frame that UI Scaling becomes {scaling}");
        assert_eq!(pass(&mut app, covering, true), place, "after it");
    }
    app.ui.application_frame = true;
    assert_eq!(pass(&mut app, framed, false), place, "the frame is back");
}

#[test]
fn a_document_floated_again_after_cascade_opens_where_it_is_asked_to() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.cascade", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.consolidateAllWindows", json!({"index": 1})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let at = pos2(200.0, 300.0);
    app.run("window.arrange.floatInWindow", json!({"index": 1, "at": [at.x, at.y]})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let window = window_of(&app, &ctx, 1);
    assert!((window.min - at).length() < 1.0, "its new window opens at {at:?}: {window:?}");
}

#[test]
fn the_arrange_items_are_enabled_as_the_documents_allow() {
    let ids = [
        "window.arrange.cascade",
        "window.arrange.tile",
        "window.arrange.floatInWindow",
        "window.arrange.floatAllInWindows",
        "window.arrange.consolidateAllWindows",
    ];
    let states = |app: &VectorcraftApp| ids.map(|id| enabled(app, id));
    let mut app = app_with(0);
    assert_eq!(states(&app), [false; 5], "no document");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(states(&app), [false, false, true, true, false], "one tabbed document");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(states(&app), [true, true, true, true, false], "two tabbed documents");
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, false, true, true], "the current document floats, one is tabbed");
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, false, false, true], "every document floats");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, true, true, false], "consolidated");
}

#[test]
fn next_and_previous_document_step_through_the_views() {
    let mut app = app_with(2);
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.newWindow", json!({})).unwrap();
    assert_eq!(app.run("window.nextDocument", json!({})).unwrap(), json!({"index": 1}));
    assert_eq!(app.run("window.nextDocument", json!({})).unwrap(), json!({"index": 0, "view": 1}));
    assert_eq!(app.run("window.nextDocument", json!({})).unwrap(), json!({"index": 0, "view": 2}));
    assert_eq!(current(&app), Some((0, 2)));
    assert_eq!(app.run("window.previousDocument", json!({})).unwrap(), json!({"index": 0, "view": 1}));
    assert_eq!(app.run("window.previousDocument", json!({})).unwrap(), json!({"index": 1}));
}

#[test]
fn a_file_dropped_on_an_inactive_floating_document_window_places_in_that_document() {
    #[derive(Debug)]
    struct DroppedPng(std::path::PathBuf, Vec<u8>);
    impl egui::DroppedFile for DroppedPng {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(self.1.clone())
        }
    }

    let img = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255u8; 16])
        .unwrap();
    let png_bytes = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let ctx = crate::testing::ui_context();
    let mut app = floating_pair(&ctx);
    assert_eq!(app.session.active_index(), Some(0));
    let drop_pos = in_noted(&app, (1, 1), craft_geom::Point::new(150.0, 100.0));

    // OS drag-and-drop onto the inactive floating document window places the PNG in doc 1.
    let dropped: egui::DroppedFileHandle = std::sync::Arc::new(DroppedPng(std::path::PathBuf::from("photo.png"), png_bytes));
    let hovered = vec![egui::HoveredFile { path: Some(std::path::PathBuf::from("photo.png")), mime: "image/png".into() }];
    let raw = |events, hovered_files, dropped_files| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
        events,
        hovered_files,
        dropped_files,
        ..Default::default()
    };
    crate::testing::app_frame(&mut app, &ctx, raw(vec![egui::Event::PointerMoved(drop_pos)], hovered, vec![]));
    crate::testing::app_frame(&mut app, &ctx, raw(vec![egui::Event::PointerMoved(drop_pos)], vec![], vec![dropped]));
    crate::testing::app_frame(&mut app, &ctx, raw(vec![], vec![], vec![]));

    assert_eq!(app.session.documents().len(), 2, "file placed in floating doc, not opened as a new tab");
    assert_eq!(app.session.active_index(), Some(1), "floating document became active");
    assert_eq!(objects(&app, 0), 1, "main document untouched");
    assert_eq!(objects(&app, 1), 2, "image placed in floating document");
}

#[test]
fn a_file_dropped_on_a_native_floating_document_window_places_and_focuses_it() {
    #[derive(Debug)]
    struct DroppedBytes(std::path::PathBuf, Vec<u8>);
    impl egui::DroppedFile for DroppedBytes {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(self.1.clone())
        }
    }

    let host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(2);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(0));

    let child_vp = host.borrow().last.expect("native floating viewport opened");
    let drop_pos = view(&app, (1, 1)).expect("floating window's view was noted").rect.center();

    let img = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255u8; 16])
        .unwrap();
    let png_bytes = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let dropped: egui::DroppedFileHandle = std::sync::Arc::new(DroppedBytes(std::path::PathBuf::from("photo.png"), png_bytes));
    let hovered = vec![egui::HoveredFile { path: Some(std::path::PathBuf::from("photo.png")), mime: "image/png".into() }];

    host.borrow_mut().focused.clear();
    let mut focused = Vec::new();
    let mut step = |app: &mut VectorcraftApp| {
        let out = run_frame(app, &ctx, vec![]);
        for (&vp, vp_out) in &out.viewport_output {
            if vp_out.commands.contains(&egui::ViewportCommand::Focus) {
                focused.push(vp);
            }
        }
    };

    host.borrow_mut().events.push(egui::Event::PointerMoved(drop_pos));
    host.borrow_mut().hovered_files = hovered;
    step(&mut app);

    host.borrow_mut().events.push(egui::Event::PointerMoved(drop_pos));
    host.borrow_mut().hovered_files.clear();
    host.borrow_mut().dropped_files.push(dropped);
    step(&mut app);

    step(&mut app);
    focused.extend(host.borrow().focused.iter().copied());

    assert_eq!(app.session.documents().len(), 2, "canvas drop opens no new document");
    assert_eq!(app.session.active_index(), Some(1), "floating document became active");
    assert_eq!(objects(&app, 0), 0, "main document untouched");
    assert_eq!(objects(&app, 1), 1, "PNG placed in floating document 1");
    assert!(focused.contains(&child_vp), "Focus command sent to child viewport {child_vp:?}: {focused:?}");
}

#[test]
fn an_svg_dropped_off_the_canvas_of_a_native_floating_document_window_opens() {
    #[derive(Debug)]
    struct DroppedBytes(std::path::PathBuf, Vec<u8>);
    impl egui::DroppedFile for DroppedBytes {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(self.1.clone())
        }
    }

    let host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(2);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);

    let tab = host.borrow().tab.expect("floating window drew its tab off the canvas");
    let canvas_rect = view(&app, (1, 1)).expect("floating window's view was noted").rect;
    assert!(!canvas_rect.contains(tab.center()), "drop point is off the floating canvas");

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="red"/></svg>"#;
    let dropped: egui::DroppedFileHandle = std::sync::Arc::new(DroppedBytes(std::path::PathBuf::from("art.svg"), svg.to_vec()));
    let hovered = vec![egui::HoveredFile { path: Some(std::path::PathBuf::from("art.svg")), mime: "image/svg+xml".into() }];

    host.borrow_mut().events.push(egui::Event::PointerMoved(tab.center()));
    host.borrow_mut().hovered_files = hovered;
    frame(&mut app, &ctx, vec![]);

    host.borrow_mut().events.push(egui::Event::PointerMoved(tab.center()));
    host.borrow_mut().hovered_files.clear();
    host.borrow_mut().dropped_files.push(dropped);
    frame(&mut app, &ctx, vec![]);

    frame(&mut app, &ctx, vec![]);

    assert_eq!(app.session.documents().len(), 3, "SVG dropped off the canvas opens as a new document via window_files");
    assert_eq!(app.session.active_index(), Some(2), "the opened SVG document is active");
}
