//! Floating panels in OS windows of their own: the whole app's frames, with a stand-in for the
//! window system that runs each native window's frame with its own input.
// Clippy's test exemption doesn't cover a `cfg(all(test, …))` module's helpers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use egui::accesskit::Role;
use egui::{Event, Key, Pos2, Rect, ViewportCommand, ViewportId, pos2, vec2};
use vectorcraft_engine::Session;

use super::*;

include!("../../../ui-egui/src/tests/support/panel_docking/native_tests.rs");

#[derive(Debug)]
struct MockDrop(Vec<u8>);

impl egui::DroppedFile for MockDrop {
    fn path(&self) -> &std::path::Path {
        std::path::Path::new("")
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.clone())
    }
}

/// A floating palette's OS window asks for the tool-window style and stays resizable, at the rect it was floated at,
/// until it docks again.
#[test]
fn floating_palettes_request_tool_window_style_and_keep_their_geometry() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": "swatches", "x": 240, "y": 160, "width": 320, "height": 360})).unwrap();
    h.frames(3);
    let viewport = h.viewport("swatches");
    let rect = {
        let host = h.host.borrow();
        let window = &host.windows[&viewport];
        assert_eq!(window.tool_window, Some(true));
        assert_ne!(window.resizable, Some(false));
        assert_eq!(window.rect, Rect::from_min_size(ORIGIN + vec2(240.0, 160.0), vec2(320.0, 360.0)));
        window.rect
    };
    h.frames(3);
    assert_eq!(h.host.borrow().windows[&viewport].rect, rect);
    h.app.run("window.panel.dock", json!({"panel": "swatches"})).unwrap();
    h.frames(3);
    assert!(layout_of(&h.app.ui).floating.iter().all(|window| !window.panels().any(|panel| panel == "swatches")));
}

/// `ui.screenshot`'s `viewport` aims the capture, and its focus, at the window it names: the main window, a floating
/// panel's OS window by the id of a panel in it, or the Preferences window's. A window that is not open is an error.
#[test]
fn a_screenshot_captures_the_window_its_viewport_names() {
    let shot = |h: &mut Harness, params: serde_json::Value| {
        let (req, _) = craft::automation::ControlRequest::new("ui.screenshot", params);
        crate::control::handle(&mut h.app, &h.ctx, &req)
    };
    let aimed_at = |reply: craft::automation::Reply| match reply {
        craft::automation::Reply::Screenshot { viewport, .. } => viewport,
        craft::automation::Reply::Done(r) => panic!("the capture was refused: {r}"),
        _ => panic!("a screenshot reply"),
    };
    let refused = |reply: craft::automation::Reply| match reply {
        craft::automation::Reply::Done(r) => {
            assert_eq!(r["ok"], false, "{r}");
            r["error"].as_str().unwrap_or_default().to_string()
        }
        _ => panic!("the capture was admitted"),
    };
    let mut h = Harness::new();
    let swatches = h.float("swatches");
    assert_eq!(aimed_at(shot(&mut h, json!({"focus": false}))), ViewportId::ROOT, "the main window by default");
    assert_eq!(aimed_at(shot(&mut h, json!({"viewport": "main", "focus": false}))), ViewportId::ROOT);
    assert_eq!(aimed_at(shot(&mut h, json!({"viewport": "swatches", "focus": false}))), swatches, "the floating panel's window");
    // The focus goes to the window that is captured.
    let asked = |h: &Harness| h.host.borrow().windows[&swatches].focus_requests;
    let before = asked(&h);
    assert_eq!(aimed_at(shot(&mut h, json!({"viewport": "swatches"}))), swatches);
    let full = h.main_frame(vec![]);
    assert_eq!(asked(&h), before + 1, "the panel's window takes the focus");
    let root = full.viewport_output.get(&ViewportId::ROOT).map_or(&[][..], |o| &o.commands[..]);
    assert!(!root.iter().any(|c| matches!(c, ViewportCommand::Focus)), "the main window does not");
    for (params, key) in [
        (json!({"viewport": "layers"}), "layers"),
        (json!({"viewport": "preferences"}), "preferences"),
        (json!({"viewport": "no such window"}), "no such window"),
    ] {
        let error = refused(shot(&mut h, params.clone()));
        assert!(error.contains(&format!("`{key}`")), "{params}: {error}");
    }
    for value in [json!(null), json!(1), json!(false), json!([]), json!({})] {
        assert!(refused(shot(&mut h, json!({"viewport": value}))).contains("`viewport`"), "a name that is not a string");
    }
    crate::prefs_dialog::open(&mut h.app, None);
    h.frames(3);
    let prefs = aimed_at(shot(&mut h, json!({"viewport": "preferences", "focus": false})));
    assert_ne!(prefs, ViewportId::ROOT, "the Preferences window shows in a window of its own");
    assert!(h.host.borrow().windows.get(&prefs).is_some_and(|w| w.frames > 0), "the capture is aimed at the window it drew in");
}

/// `window.panel.float` with a rect moves an OS window the panel already has, in each of the modes
/// (a panel, its group, its column); a missing `x`/`y` or size keeps the window's own.
#[test]
fn an_explicit_float_command_updates_an_existing_native_windows_geometry() {
    for mode in [json!({}), json!({"group": true}), json!({"column": true})] {
        let mut h = Harness::new();
        h.app.run("window.panel.float", json!({"panel": "swatches", "x": 240, "y": 160, "width": 320, "height": 360})).unwrap();
        h.frames(3);
        let viewport = h.viewport("swatches");
        assert_eq!(h.host.borrow().windows[&viewport].rect, Rect::from_min_size(ORIGIN + vec2(240.0, 160.0), vec2(320.0, 360.0)));
        let mut params = json!({"panel": "swatches", "x": 280, "y": 190, "width": 350, "height": 390});
        params.as_object_mut().unwrap().extend(mode.as_object().unwrap().clone());
        h.app.run("window.panel.float", params).unwrap();
        h.frames(3);
        assert_eq!(h.viewport("swatches"), viewport);
        assert_eq!(h.host.borrow().windows[&viewport].rect, Rect::from_min_size(ORIGIN + vec2(280.0, 190.0), vec2(350.0, 390.0)));
        let moved = Rect::from_min_size(pos2(-500.0, 120.0), vec2(380.0, 410.0));
        h.host.borrow_mut().windows.get_mut(&viewport).unwrap().rect = moved;
        h.frames(3);
        let mut params = json!({"panel": "swatches", "width": 400});
        params.as_object_mut().unwrap().extend(mode.as_object().unwrap().clone());
        h.app.run("window.panel.float", params).unwrap();
        h.frames(3);
        let resized = Rect::from_min_size(moved.min, vec2(400.0, moved.height()));
        assert_eq!(h.host.borrow().windows[&viewport].rect, resized);
        let mut params = json!({"panel": "swatches"});
        params.as_object_mut().unwrap().extend(mode.as_object().unwrap().clone());
        h.app.run("window.panel.float", params).unwrap();
        h.frames(3);
        assert_eq!(h.host.borrow().windows[&viewport].rect, resized);
    }
}

/// The stand-in window system keeps the level a `WindowLevel` command gave a window while its builder's level stays the
/// same, so a test sees a window raised above every app's windows. A window that closes and opens again starts at its
/// builder's level.
#[test]
fn the_stand_in_window_system_keeps_the_level_a_command_gave_a_window() {
    let mut h = Harness::new();
    craft::ui::testing::windows::set_os(&h.ctx, craft::host::target::Os::Windows);
    let viewport = h.float("swatches");
    let level = |h: &Harness| h.host.borrow().windows[&viewport].level;
    assert_eq!(level(&h), Some(egui::WindowLevel::Normal), "the window opens at its builder's level");
    h.ctx.send_viewport_cmd_to(viewport, ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
    h.frames(3);
    assert_eq!(level(&h), Some(egui::WindowLevel::AlwaysOnTop), "the command's level stays while the builder's does not change");
    h.app.run("window.panel.dock", json!({"panel": "swatches"})).unwrap();
    h.frames(3);
    let reopened = h.float("swatches");
    let host = h.host.borrow();
    assert_eq!(host.windows[&reopened].level, Some(egui::WindowLevel::Normal), "the reopened window starts at its builder's level");
}

#[test]
fn keys_typed_in_a_native_window_run_the_main_windows_shortcuts() {
    let mut h = Harness::new();
    let viewport = h.float("swatches");
    h.key_in(viewport, Key::P);
    assert_eq!(h.app.session.tool_id(), "pen", "a tool key picks the tool");
    h.key_in(viewport, Key::V);
    assert_eq!(h.app.session.tool_id(), "selection");

    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("select.all", json!({})).unwrap();
    let group = h.app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    h.app.run("object.isolate", json!({"id": group})).unwrap();
    h.frames(2);
    h.key_in(viewport, Key::Escape);
    assert!(h.app.session.active().unwrap().isolation.is_none(), "Escape leaves isolation mode");

    h.app.run("select.all", json!({})).unwrap();
    let before = h.objects();
    h.key_in(viewport, Key::Delete);
    assert!(h.objects() < before, "Delete deletes the selection");
    assert!(h.app.session.active().unwrap().selection.objects.is_empty());
}

/// Enter that commits a field of a floating panel's window, and Escape that cancels one, are the
/// field's: with an object selected and the Selection tool, Enter didn't also open the Move dialog
/// (#4803).
#[test]
fn enter_and_escape_in_a_native_windows_field_stay_in_the_field() {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("select.all", json!({})).unwrap();
    let viewport = h.float("transparency");
    // The window's first text field (Opacity), by the state its text box keeps.
    let ctx = h.ctx.clone();
    let field = ctx
        .viewport_for(viewport, |vp| vp.prev_pass.widgets.layers().flat_map(|(_, w)| w.iter()).map(|w| (w.id, w.rect)).collect::<Vec<_>>())
        .into_iter()
        .find(|(id, _)| egui::TextEdit::load_state(&ctx, *id).is_some())
        .map(|(_, rect)| rect.center())
        .expect("the panel has a text field");
    for key in [Key::Enter, Key::Escape] {
        if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
            window.events.extend([button(field, true), button(field, false)]);
        }
        h.frames(2);
        h.key_in(viewport, key);
        assert!(!h.app.any_dialog_open(), "{key:?} in the field opens no dialog");
        assert_eq!(h.app.session.active().unwrap().selection.objects.len(), 1, "{key:?} in the field keeps the selection");
    }
    // Keys typed with no field editing still reach the main window.
    h.key_in(viewport, Key::Enter);
    assert!(h.app.any_dialog_open(), "Enter outside a field opens the Move dialog");
}

/// A file dropped on a native panel window opens through the same route as one dropped on the app
/// window: the drop's place is unknown, so it is not placed on the canvas.
#[test]
fn a_file_dropped_on_a_native_window_opens() {
    let mut h = Harness::new();
    let viewport = h.float("layers");
    let documents = h.app.session.documents().len();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="10" height="10"/></svg>"#;
    // The OS holds the file over the window first, then drops it.
    if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
        window.hovered.push(egui::HoveredFile::default());
    }
    h.frame(vec![]);
    if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
        window.dropped.push(Arc::new(MockDrop(svg.to_vec())));
    }
    h.frames(4);
    assert_eq!(h.app.session.documents().len(), documents + 1, "the SVG opens as a document");
}

/// A drawing dropped as `drawing.svg`, by its bytes.
#[derive(Debug)]
struct Drawing;

impl egui::DroppedFile for Drawing {
    fn path(&self) -> &std::path::Path {
        std::path::Path::new("drawing.svg")
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="10" height="10"/></svg>"#.to_vec())
    }
}

/// The window system says where a file drag is, and a floating panel over the canvas has its point inside the main
/// window's rect too. A drawing dropped there opens as a document, and the document below stays as it was. The next
/// drawing, dropped on the canvas itself, is placed in the document.
#[test]
fn a_drawing_dropped_on_a_native_window_over_the_canvas_opens() {
    let mut h = Harness::new();
    let viewport = h.float("layers");
    let held = || vec![egui::HoveredFile { path: Some("drawing.svg".into()), mime: String::new() }];
    let window = h.host.borrow().windows[&viewport].rect;
    let on_desktop = window.center();
    let on_canvas = on_desktop - ORIGIN.to_vec2();
    let in_window = (on_desktop - window.min).to_pos2();
    let spot = h.app.drop_spot(Some(on_canvas));
    assert!(matches!(spot, vectorcraft_ui_egui::place::DropSpot::Canvas(_)), "the window lies over the canvas: {spot:?}");

    for dropped in [false, false, false, true] {
        if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
            window.events.push(Event::PointerMoved(in_window));
            if dropped {
                window.dropped.push(Arc::new(Drawing));
            } else {
                window.hovered = held();
            }
        }
        h.frame(vec![Event::PointerMoved(on_canvas)]);
    }
    for _ in 0..3 {
        h.frame(vec![Event::PointerMoved(on_canvas)]);
    }
    let art = |h: &Harness| h.app.session.documents().iter().map(|st| st.doc.selectable_art().len()).collect::<Vec<_>>();
    assert_eq!(art(&h), [0, 1], "the drawing opens as a document of its own");

    h.app.run("window.panel.dock", json!({"panel": "layers"})).unwrap();
    h.frames(3);
    for (hovered_files, dropped_files) in
        [(held(), vec![]), (held(), vec![]), (vec![], vec![Arc::new(Drawing) as egui::DroppedFileHandle]), (vec![], vec![])]
    {
        let (viewports, time) = {
            let mut host = h.host.borrow_mut();
            host.time += 0.05;
            host.main_frames += 1;
            (host.infos(), host.time)
        };
        let input = egui::RawInput {
            time: Some(time),
            events: vec![Event::PointerMoved(on_canvas)],
            screen_rect: Some(SCREEN),
            viewports,
            focused: true,
            hovered_files,
            dropped_files,
            ..Default::default()
        };
        crate::testing::app_frame(&mut h.app, &h.ctx, input);
    }
    assert_eq!(art(&h), [0, 2], "the drawing is placed on the canvas");
}

#[test]
fn canvas_alternates_refresh_an_already_floating_glyphs_panel() {
    use vectorcraft_text::FontDb;
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font};

    let mut h = Harness::new();
    let db = FontDb::global();
    db.add_font(alternates_font(true).expect("the test font builds"));
    db.family_list();
    h.app.session.select_tool("type", Default::default()).unwrap();
    let id = h.app.run("text.create", json!({"x": 120, "y": 80, "text": "xay"})).unwrap()["id"].clone();
    h.app.run("text.setRangeStyle", json!({"id": id, "font": alternates_family(true)})).unwrap();
    h.app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    h.app.session.set_tool_option("select", &json!({"start": 1, "end": 2}));
    let viewport = h.float("glyphs");
    h.host.borrow_mut().focus = ViewportId::ROOT;
    h.frames(10);

    let shows = |h: &Harness, category: &str| h.host.borrow().windows[&viewport].texts.iter().any(|(text, _)| text == category);
    assert!(shows(&h, "Entire Font"), "the already-visible window starts with the full grid");
    h.ctx.enable_accesskit();
    let full = h.main_frame(vec![]);
    let update = full.platform_output.accesskit_update.expect("the canvas reports its accessible controls");
    let bounds = update
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Show all alternates in the Glyphs panel"))
        .and_then(|(_, node)| node.bounds())
        .expect("the selected character offers more alternates on the canvas");
    let arrow = pos2(((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
    h.frame(vec![Event::PointerMoved(arrow)]);
    h.frame(vec![button(arrow, true)]);
    h.frame(vec![button(arrow, false)]);
    h.frames(3);

    assert_eq!(h.viewport("glyphs"), viewport, "the existing floating window stays open");
    assert_eq!(h.app.ui.glyphs_panel.category, "Alternates for Selection", "the canvas button requests alternates");
    assert!(shows(&h, "Alternates for Selection"), "the floating panel paints the requested category");
    assert!(!shows(&h, "Entire Font"), "the previous category is gone without entering the panel");
}

/// With the Selection tool, Select All's keys while the Artboards list has key focus select the art, with one
/// artboard and with several; the list picks no rows of its own.
#[test]
fn select_all_in_a_focused_artboards_list_selects_the_art_with_the_selection_tool() {
    for artboards in [1, 3] {
        let mut h = Harness::new();
        h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
        h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 30, "height": 40})).unwrap();
        for x in (1..artboards).map(|i| i * 500) {
            h.app.run("artboard.new", json!({"x": x, "y": 0, "width": 400, "height": 300})).unwrap();
        }
        h.app.run("select.none", json!({})).unwrap();
        h.app.select_tool("selection");
        let viewport = h.float("artboards");
        h.frames(3);
        let row = h.host.borrow().windows[&viewport].texts.iter().find(|(name, _)| name == "Artboard 1").expect("Artboard 1 row").1.center();
        for events in [vec![Event::PointerMoved(row)], vec![button(row, true)], vec![button(row, false)]] {
            h.host.borrow_mut().windows.get_mut(&viewport).unwrap().events.extend(events);
            h.frame(vec![]);
        }
        assert_eq!(h.app.session.tool_id(), "selection", "{artboards} artboards: a row click keeps the tool");
        assert_eq!(h.app.session.active().unwrap().selection.objects.len(), 0, "{artboards} artboards: no art is selected yet");
        h.host.borrow_mut().focus = viewport;
        let key = Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        h.host.borrow_mut().windows.get_mut(&viewport).unwrap().events.push(key);
        h.frame(vec![]);
        h.frames(2);
        assert_eq!(h.app.session.active().unwrap().selection.objects.len(), 2, "{artboards} artboards: Select All selects the art");
        assert_eq!(crate::panels::artboards::picked(&h.app, artboards), vec![0], "{artboards} artboards: the list picks no rows");
    }
}

/// Art dragged off the canvas onto a panel in an OS window of its own, which lies over the
/// canvas: that panel takes it, and the art stays where it was.
#[test]
fn art_dragged_from_the_canvas_onto_a_native_panel_window_drops_there() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let id = h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    let viewport = h.float("graphicStyles");
    h.host.borrow_mut().focus = ViewportId::ROOT;
    h.frames(2);
    let styles = h.app.session.active().unwrap().doc.graphic_styles.len();
    let art = |h: &Harness| format!("{:?}", h.app.session.active().unwrap().doc.node(id).map(|n| &n.kind));
    let before = art(&h);
    let view = h.app.canvas_view().expect("the canvas was drawn");
    let from = view.to_screen(craft_geom::Point::new(35.0, 30.0));
    // The first style's tile, found by its role and name: the panel takes art dropped onto a style or between styles.
    let first = h.app.session.active().unwrap().doc.graphic_styles[0].name.clone();
    let tile = h.control(viewport, Role::ListItem, &first);
    let to = h.host.borrow().windows[&viewport].rect.min + tile.center().to_vec2() - ORIGIN.to_vec2();
    assert!(view.rect.contains(to), "the window lies over the canvas");
    h.frame(vec![Event::PointerMoved(from), button(from, true)]);
    for k in 1..=8 {
        h.frame(vec![Event::PointerMoved(from + (to - from) * (k as f32 / 8.0))]);
    }
    h.frame(vec![Event::PointerMoved(to), button(to, false)]);
    h.frames(4);
    let st = h.app.session.active().unwrap();
    assert_eq!(st.doc.graphic_styles.len(), styles + 1, "the art became a graphic style");
    assert!(st.interaction.is_none(), "no move is left open");
    assert_eq!(art(&h), before, "the art stays where it was");
}

/// A click on a row of the Appearance panel floating in an OS window of its own gives the panel
/// Delete, as in the main window: the panel removes the highlighted row in its own window, which
/// forwards only the keys its widgets left over, so Edit › Clear doesn't delete the object.
#[test]
fn delete_after_a_row_click_in_a_native_appearance_window_removes_the_row() {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let items = |h: &Harness| {
        h.app.session.active().and_then(|d| d.selection.objects.first().and_then(|id| d.doc.node(*id))).map(|n| n.appearance.items.len())
    };
    assert_eq!(items(&h), Some(2), "a fill and a stroke");
    let viewport = h.float("appearance");
    h.frames(20);
    let fill =
        h.host.borrow().windows.get(&viewport).and_then(|w| w.texts.iter().find(|(t, _)| t == "Fill:").map(|(_, r)| *r)).expect("the Fill row");
    // The row's empty space just right of its label, taken from the label so it holds wherever the swatch sits
    // (the label is a link that opens the Color panel).
    let at = fill.right_center() + vec2(fill.height(), 0.0);
    for (events, pressed) in [(vec![Event::PointerMoved(at)], None), (vec![], Some(true)), (vec![], Some(false))] {
        let mut events = events;
        if let Some(pressed) = pressed {
            events.push(button(at, pressed));
        }
        if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
            window.events.extend(events);
        }
        h.frame(vec![]);
    }
    h.frames(2);
    let before = h.objects();
    h.key_in(viewport, Key::Delete);
    assert_eq!(h.objects(), before, "the object stays");
    assert_eq!(items(&h), Some(1), "the fill row goes");
}

/// Image Trace's eye button pressed and held in a floating panel's OS window: the canvas in the
/// main window renders with the selected traced object listed for its source image (its frame
/// key's `trace_source`) until the button is released in that window, while the main window's
/// own pointer stays up.
#[test]
fn holding_the_eye_button_in_a_floating_image_trace_window_shows_the_source_image() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let id = place_and_trace(&mut h);
    let viewport = h.float("imageTrace");
    h.frames(3);
    let eye = h.control(viewport, Role::Button, "Press and hold to view the source image").center();
    frame_in(&mut h, viewport, vec![Event::PointerMoved(eye)]);
    frame_in(&mut h, viewport, vec![button(eye, true)]);
    for held in 0..3 {
        frame_in(&mut h, viewport, vec![]);
        assert_eq!(h.app.ui.trace_hold_source.as_deref(), Some(&vec![id]), "frame {held} of the hold lists the traced object");
        let key = h.app.canvas.key.as_ref().expect("the canvas was drawn");
        assert_eq!(key.trace_source.as_deref(), Some(&vec![id]), "frame {held} of the hold draws the source image");
    }
    frame_in(&mut h, viewport, vec![button(eye, false)]);
    h.frames(2);
    assert_eq!(h.app.ui.trace_hold_source, None, "the release in the floating window ends the hold");
    assert!(h.app.canvas.key.as_ref().is_some_and(|key| key.trace_source.is_none()), "the canvas shows the object's View again");
}

/// Image Trace's eye button pressed and held in the docked panel, in the main window: the canvas
/// renders with the selected traced object listed for its source image (its frame key's
/// `trace_source`) until the button is released.
#[test]
fn holding_the_eye_button_in_the_docked_image_trace_panel_shows_the_source_image() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let id = place_and_trace(&mut h);
    h.app.run("window.panel.dock", json!({"panel": "imageTrace"})).unwrap();
    h.app.run("window.panel.activate", json!({"panel": "imageTrace"})).unwrap();
    h.frames(3);
    let full = h.main_frame(vec![]);
    let eye = main_node(&full, "Press and hold to view the source image").expect("the docked panel's eye button").center();
    h.main_frame(vec![Event::PointerMoved(eye)]);
    h.main_frame(vec![button(eye, true)]);
    for held in 0..3 {
        h.main_frame(vec![]);
        assert_eq!(h.app.ui.trace_hold_source.as_deref(), Some(&vec![id]), "frame {held} of the hold lists the traced object");
        let key = h.app.canvas.key.as_ref().expect("the canvas was drawn");
        assert_eq!(key.trace_source.as_deref(), Some(&vec![id]), "frame {held} of the hold draws the source image");
    }
    h.main_frame(vec![button(eye, false)]);
    h.frames(2);
    assert_eq!(h.app.ui.trace_hold_source, None, "the release ends the hold");
    assert!(h.app.canvas.key.as_ref().is_some_and(|key| key.trace_source.is_none()), "the canvas shows the object's View again");
}

/// With the documents tiled, the canvas still ends the eye button's hold at the release when the
/// Image Trace panel is not drawn to end it, so a later press does not show the source image.
#[test]
fn a_release_ends_the_image_trace_hold_while_the_documents_are_tiled() {
    let mut h = Harness::new();
    let id = place_and_trace(&mut h);
    h.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(h.app.run("window.arrange.tile", json!({"layout": "2up"})).unwrap()["tiled"], json!(true));
    h.frames(3);
    let at = SCREEN.center();
    h.main_frame(vec![Event::PointerMoved(at), button(at, true)]);
    h.app.ui.trace_hold_source = Some(std::sync::Arc::new(vec![id]));
    h.main_frame(vec![]);
    assert!(h.app.ui.trace_hold_source.is_some(), "held while the button is down");
    h.main_frame(vec![button(at, false)]);
    assert_eq!(h.app.ui.trace_hold_source, None, "the release ends the hold");
}

/// A panel or the Tools rail floated out of the dock opens an OS window that shows, in every built-in workspace,
/// including those whose Contextual Task Bar shows over the canvas.
#[test]
fn a_panel_floated_in_any_built_in_workspace_opens_a_shown_window() {
    for workspace in crate::workspaces::builtins() {
        for panel in ["tools", "properties"] {
            let mut h = Harness::new();
            h.app.run("window.workspace", json!({"name": workspace.name})).unwrap();
            h.frames(3);
            h.app.run("window.panel.float", json!({"panel": panel, "x": 200, "y": 200})).unwrap();
            h.frames(6);
            let viewport = h.viewport(panel);
            let host = h.host.borrow();
            let window = host.windows.get(&viewport).expect("the panel opened an OS window");
            assert!(window.visible, "{}: the {panel} window shows", workspace.name);
        }
    }
}

/// Palette windows hide while the main window shows a popup, which an open flyout is: a built-in workspace opens its
/// panel's flyout, and a panel floated then closes it, so its window shows.
#[test]
fn floating_a_panel_closes_the_open_flyout_that_would_hide_its_window() {
    let mut h = Harness::new();
    h.app.run("window.workspace", json!({"name": "Essentials Classic"})).unwrap();
    h.frames(3);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("color"), "Essentials Classic opens its Color flyout");
    h.app.run("window.panel.float", json!({"panel": "tools", "x": 200, "y": 200})).unwrap();
    h.frames(6);
    assert_eq!(h.app.ui.open_panel, None, "the flyout closed");
    let viewport = h.viewport("tools");
    assert!(h.host.borrow().windows[&viewport].visible, "the tools window shows");
}

/// The options panel of a tool can float already in a window of its own: a double-click on the tool's button closes an
/// open flyout, which draws above the panel windows, and brings the panel's window forward.
#[test]
fn double_clicking_a_tool_brings_its_floating_options_panel_forward() {
    let (tool, panel) = (vectorcraft_tools::addons::corner_tool::ID, crate::addons::pathtools::ID);
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    h.app.run("toolbar.addTool", json!({"tool": tool, "slot": 0, "place": "after"})).unwrap();
    let viewport = h.float(panel);
    h.host.borrow_mut().focus = ViewportId::ROOT;
    h.app.run("window.panel", json!({"panel": "color"})).unwrap();
    h.frames(6);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("color"), "the Color flyout is open");
    let label = vectorcraft_tools::tool_info(tool).map(|tool| tl!(tool.label));
    let update = h.main_frame(vec![]).platform_output.accesskit_update.expect("the rail reports its buttons");
    let bounds = update.nodes.iter().find(|(_, node)| node.toggled().is_some() && node.label() == label).and_then(|(_, node)| node.bounds());
    let at = bounds.map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)).expect("the tool is on the rail");
    let raised = h.host.borrow().windows[&viewport].focus_requests;
    h.frame(vec![Event::PointerMoved(at), button(at, true)]);
    h.frame(vec![button(at, false)]);
    h.frame(vec![button(at, true)]);
    h.frame(vec![button(at, false)]);
    h.frames(6);
    assert_eq!(h.app.ui.open_panel, None, "the flyout closed");
    let host = h.host.borrow();
    assert!(host.windows[&viewport].visible, "the panel's window shows");
    assert!(host.windows[&viewport].focus_requests > raised, "the panel's window comes forward");
}

/// With the Tools panel floating in the window that has the keyboard, the options of a tool in a docked panel give the
/// main window the keyboard, so what the user types reaches the field. While another app has the keyboard, they leave it.
#[test]
fn tool_options_in_a_docked_panel_take_the_keyboard_from_a_floating_tools_panel() {
    for (case, other_app) in [("the Tools window has the keyboard", false), ("another app has it", true)] {
        let mut h = Harness::new();
        h.app.run("window.panel.dock", json!({"panel": crate::addons::pathtools::ID, "anchor": "layers"})).unwrap();
        h.float("tools");
        if other_app {
            h.host.borrow_mut().focus = ViewportId::from_hash_of("a window of another app");
        }
        h.frames(2);
        h.app.run("tool.options", json!({"tool": vectorcraft_tools::addons::corner_tool::ID})).unwrap();
        let asks = |full: egui::FullOutput| full.viewport_output[&ViewportId::ROOT].commands.iter().any(|c| matches!(c, ViewportCommand::Focus));
        let asked: Vec<bool> = (0..4).map(|_| asks(h.main_frame(vec![]))).collect();
        assert_eq!(asked.contains(&true), !other_app, "{case}: {asked:?}");
    }
}

/// A panel opened from the Window menu floats in an OS window that keeps showing while the art on
/// the canvas is selected and moved, and the Selection tool's move ends where it is released.
#[test]
fn a_window_menu_panel_stays_shown_while_art_is_selected_and_moved() {
    for (command, params, panel) in
        [("window.learn", json!({}), crate::panels::learn::ID), ("window.panel", json!({"panel": "imageTrace", "toggle": true}), "imageTrace")]
    {
        let mut h = Harness::new();
        h.app.select_tool("selection");
        h.app.ui.view.smart_guides = false;
        h.app.ui.view.snap_to_point = false;
        h.app.ui.view.snap_to_grid = false;
        h.app.ui.view.snap_to_pixel = false;
        let id = h.app.run("shape.rectangle", json!({"x": 280, "y": 180, "width": 60, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let id = vectorcraft_doc::NodeId(id);
        h.app.run("select.none", json!({})).unwrap();
        h.app.run(command, params).unwrap();
        h.frames(4);
        let viewport = h.viewport(panel);
        let shown = |h: &Harness| h.host.borrow().windows.get(&viewport).is_some_and(|w| w.visible);
        assert!(shown(&h), "{panel}: the window shows");
        let corner = |h: &Harness| {
            let b = h.app.session.active().unwrap().doc.node(id).and_then(|n| n.geometric_bounds()).unwrap();
            (b.min_x(), b.min_y())
        };
        let before = corner(&h);
        let undo = h.app.session.active().unwrap().history.undo.len();
        let view = h.app.canvas_view().expect("the canvas was drawn");
        let from = view.to_screen(craft_geom::Point::new(310.0, 205.0));
        let to = from + vec2(-40.0, 30.0);
        let window = h.host.borrow().windows[&viewport].rect.translate(-ORIGIN.to_vec2());
        assert!(view.rect.contains(from) && view.rect.contains(to), "{panel}: the move stays on the canvas");
        assert!(!window.contains(from) && !window.contains(to), "{panel}: the move stays clear of the window");
        h.frame(vec![Event::PointerMoved(from), button(from, true)]);
        assert!(shown(&h), "{panel}: the window shows with the art selected");
        for k in 1..=6 {
            h.frame(vec![Event::PointerMoved(from + (to - from) * (k as f32 / 6.0))]);
            assert!(shown(&h), "{panel}: the window shows during the move");
        }
        h.frame(vec![Event::PointerMoved(to), button(to, false)]);
        h.frames(3);
        assert!(shown(&h), "{panel}: the window shows after the move");
        let st = h.app.session.active().unwrap();
        assert!(st.interaction.is_none(), "{panel}: no move is left open");
        assert_eq!(st.history.undo.len(), undo + 1, "{panel}: the move is one undo step");
        let (dx, dy) = (view.to_doc(to).x - view.to_doc(from).x, view.to_doc(to).y - view.to_doc(from).y);
        let after = corner(&h);
        assert!(
            (after.0 - before.0 - dx).abs() < 0.01 && (after.1 - before.1 - dy).abs() < 0.01,
            "{panel}: the art stays where it was released: moved by ({}, {}), released at ({dx}, {dy})",
            after.0 - before.0,
            after.1 - before.1
        );
    }
}

/// The Image Map list of a floating Attributes panel stays open while the focus settles after it opens: its popup
/// window has the focus for a frame, no window of the app has it for two, and then the popup window has it again
/// (#14289). A click on Rectangle then sets the object's image map.
#[test]
fn a_native_attributes_windows_image_map_list_stays_open_while_the_focus_settles() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("select.all", json!({})).unwrap();
    let image_map = |h: &Harness| h.app.session.attributes_info().image_map;
    assert_eq!(image_map(&h), Some(vectorcraft_doc::ImageMap::None), "the object starts without an image map");
    let viewport = h.float("attributes");
    h.frames(2);
    let at = h.control(viewport, Role::ComboBox, "Image Map").center();
    let before: Vec<ViewportId> = h.host.borrow().windows.keys().copied().collect();
    frame_in(&mut h, viewport, vec![Event::PointerMoved(at), button(at, true)]);
    frame_in(&mut h, viewport, vec![button(at, false)]);
    h.frames(1);
    let popup = h.host.borrow().windows.iter().find(|(id, w)| !before.contains(id) && w.visible).map(|(id, _)| *id);
    let popup = popup.expect("the Image Map list shows in a popup window");
    for (focus, frames) in [(popup, 1), (ViewportId::from_hash_of("another app"), 2), (popup, 12)] {
        h.host.borrow_mut().focus = focus;
        h.frames(frames);
    }
    let shown = {
        let host = h.host.borrow();
        host.windows[&popup].drawn_in == host.main_frames
    };
    assert!(shown, "the list is still open after the focus settled");
    let rectangle = h.control(popup, Role::ListBoxOption, "Rectangle").center();
    frame_in(&mut h, popup, vec![Event::PointerMoved(rectangle), button(rectangle, true)]);
    frame_in(&mut h, popup, vec![button(rectangle, false)]);
    h.frames(2);
    assert_eq!(image_map(&h), Some(vectorcraft_doc::ImageMap::Rectangle), "the pick sets the object's image map");
}

/// The rect, in the main window, of the topmost node of `full`'s access tree named `name`.
fn main_node(full: &egui::FullOutput, name: &str) -> Option<Rect> {
    let update = full.platform_output.accesskit_update.as_ref()?;
    let rect = |b: egui::accesskit::Rect| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
    let named = update.nodes.iter().filter(|(_, node)| node.label() == Some(name));
    named.filter_map(|(_, node)| node.bounds().map(rect)).min_by(|a, b| a.top().total_cmp(&b.top()))
}

/// A floating Gradient panel under the Select menu stays shown while the menu is open over it: its window gets no
/// `Visible(false)` and draws every frame, and the menu shows in a window of its own that covers the panel's. Escape
/// closes the menu, whose window then draws no more frames, and the panel still shows.
#[test]
fn a_floating_panel_stays_shown_while_a_main_menu_is_open_over_it() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    h.frames(1);
    let full = h.main_frame(vec![]);
    let title = main_node(&full, "Select").expect("the menu bar shows Select");
    let at = title.left_bottom() + vec2(0.0, 8.0);
    h.app.run("window.panel.float", json!({"panel": "gradient", "x": at.x, "y": at.y})).unwrap();
    h.frames(3);
    let panel = h.viewport("gradient");
    let frames_of = |h: &Harness, id: ViewportId| h.host.borrow().windows.get(&id).map_or(0, |w| w.frames);
    let visible = |h: &Harness| h.host.borrow().windows.get(&panel).is_some_and(|w| w.visible && w.hides == 0);
    // One frame of the app: the panel's window is still visible, was never hidden, and drew that frame.
    let shown_next_frame = |h: &mut Harness| {
        let drawn = frames_of(h, panel);
        h.frames(1);
        visible(h) && frames_of(h, panel) > drawn
    };
    assert!(shown_next_frame(&mut h), "the Gradient window shows before the menu opens");
    let before: Vec<ViewportId> = h.host.borrow().windows.keys().copied().collect();
    let click = title.center();
    h.frame(vec![Event::PointerMoved(click), button(click, true)]);
    h.frame(vec![button(click, false)]);
    for frame in 0..4 {
        assert!(shown_next_frame(&mut h), "the Gradient window still shows {frame} frames after the Select menu opened");
    }
    let host = h.host.borrow();
    let panel_rect = host.windows[&panel].rect;
    let lifted =
        host.windows.iter().find(|(id, w)| !before.contains(id) && w.visible && w.title.as_deref().is_some_and(|title| title.starts_with("layer ")));
    let (&menu_id, menu) = lifted.expect("the Select menu shows in a window above the panel's");
    assert!(menu.rect.intersects(panel_rect), "the menu's window covers part of the Gradient window");
    assert!(menu.texts.iter().any(|(text, _)| text == "All"), "the menu's window draws the Select menu's rows");
    drop(host);
    let open_frames = frames_of(&h, menu_id);
    h.frames(1);
    assert!(frames_of(&h, menu_id) > open_frames, "the open menu's window draws every frame");
    h.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    // The menu's window may draw a few more frames while it closes; within six frames it stops.
    let mut stopped = None;
    for frame in 0..6 {
        let drawn = frames_of(&h, menu_id);
        assert!(shown_next_frame(&mut h), "the Gradient window shows {frame} frames after Escape");
        if frames_of(&h, menu_id) == drawn {
            stopped = Some(drawn);
            break;
        }
    }
    let stopped = stopped.expect("Escape closed the menu: its window stops drawing within six frames");
    for frame in 0..3 {
        assert!(shown_next_frame(&mut h), "the Gradient window shows {frame} frames after the menu closed");
    }
    assert_eq!(frames_of(&h, menu_id), stopped, "the closed menu's window draws no more frames");
}

/// A library panel's window that the OS moves in the frame its Next Library button shows another library stays
/// where the OS put it: the button changes the workspace in the dock's pass, and the move lands in a later pass.
#[test]
fn a_native_window_the_os_moves_while_its_panel_shows_the_next_library_stays_put() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let opened = h.app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap();
    let panel = opened["panel"].as_str().expect("the library's panel id").to_string();
    h.frames(3);
    let viewport = h.viewport(&panel);
    let next = h.control(viewport, Role::Button, "Next Library").center();
    for events in [vec![Event::PointerMoved(next)], vec![button(next, true)]] {
        frame_in(&mut h, viewport, events);
    }
    let start = h.host.borrow().windows[&viewport].rect;
    let moved = start.translate(vec2(150.0, 110.0));
    h.host.borrow_mut().windows.get_mut(&viewport).unwrap().rect = moved;
    frame_in(&mut h, viewport, vec![button(next, false)]);
    h.frames(5);
    let shown = h.app.ui.library_panels.iter().map(crate::panels::library_panel::LibraryPanel::panel).find(|p| *p != panel);
    let shown = shown.expect("the panel shows another library");
    assert_eq!(window_viewport(&h.app, &shown), Some(viewport), "the same window holds the next library");
    assert_eq!(h.host.borrow().windows[&viewport].rect, moved, "the window stays where the OS moved it");
    let window = layout_of(&h.app.ui).floating.iter().find(|w| w.contains(&shown)).expect("the next library's window floats");
    let recorded = window.native.as_ref().and_then(|place| place.position());
    assert_eq!(recorded, Some(moved.min.into()), "the workspace records where the OS moved it");
}
