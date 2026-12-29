//! Artwork dragged between documents that float in OS windows of their own: the whole app's frames, with a stand-in
//! for the window system that gives each window its own events, place and pixel density.
// Clippy's test exemption doesn't cover a `cfg(all(test, …))` module's helpers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use craft::platform::drag_out::{DRAG_FAILED, DragEnd, DragError, DragSource as _, MemoryDragSource};
use craft_geom::Point;
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, ViewportCommand, ViewportId, pos2, vec2};
use vectorcraft_doc::Document;

use super::*;
use crate::panel_docking::native_tests::Harness;
use crate::panel_drag::PanelDrag;

/// A window's place, in its own points, and its display's pixels per point.
type Place = (Rect, f32);

/// Two places on the desktop right of the main window, which ends at 1700 pixels, one above the other.
const RIGHT: Place = (Rect::from_min_max(pos2(1800.0, 100.0), pos2(2300.0, 500.0)), 1.0);
const BELOW: Place = (Rect::from_min_max(pos2(1800.0, 600.0), pos2(2300.0, 1000.0)), 1.0);
/// A place right of the main window on a display with 2 pixels per point: it starts 1800 pixels from the left.
const DENSE: Place = (Rect::from_min_max(pos2(900.0, 50.0), pos2(1400.0, 450.0)), 2.0);

/// A desktop pixel no window of the app is at.
const DESKTOP: Pos2 = pos2(1750.0, 550.0);

/// The centers of the squares of [`windows_at`]: the main window's document's, and every other document's.
const MAIN_SQUARE: Point = Point::new(325.0, 255.0);
const OTHER_SQUARE: Point = Point::new(75.0, 75.0);

/// A 400 × 300 pt document in the main window, the current one, with a 50 pt square at 300, 230, and one for each of
/// `places` after it in an OS window there, with a 50 pt square at 50, 50. The Selection tool is chosen. → the
/// windows, by the index of the document each shows.
fn windows_at(places: &[Place]) -> (Harness, Vec<ViewportId>) {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 300, "y": 230, "width": 50, "height": 50})).unwrap();
    let mut windows = vec![ViewportId::ROOT];
    for &(rect, scale) in places {
        h.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        h.app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 50, "height": 50})).unwrap();
        let window = h.float_document();
        h.place(window, rect, scale);
        h.focus_window(ViewportId::ROOT);
        windows.push(window);
    }
    h.app.select_tool("selection");
    h.app.ui.task_bar = false;
    bring_forward(&mut h, &windows, 0);
    (h, windows)
}

/// Makes document `i` the current one and gives its window the keyboard.
fn bring_forward(h: &mut Harness, windows: &[ViewportId], i: usize) {
    h.app.run("document.activate", json!({"index": i})).unwrap();
    h.focus_window(windows[i]);
    h.frames(3);
    assert_eq!(h.app.session.active_index(), Some(i), "document {i} is the current one");
}

/// The point of window `w` that shows document point `at`, in the points of the OS window it is in.
fn shown_at(h: &Harness, w: Win, at: Point) -> Pos2 {
    let v = view(&h.app, w).unwrap();
    v.canvas(h.app.ui_scaling(), v.rect).to_screen(at)
}

fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers }
}

/// Presses on document point `at` of the current window, shown in the OS window `from`, moves the art under it and
/// carries it to the desktop pixel `to`, where the other windows see it. → that place in `from`'s points.
fn carry(h: &mut Harness, from: ViewportId, at: Point, to: Pos2) -> Pos2 {
    let press = shown_at(h, current(&h.app).unwrap(), at);
    h.events_in(from, vec![Event::PointerMoved(press), button(press, true, Modifiers::NONE)]);
    h.events_in(from, vec![Event::PointerMoved(press + vec2(10.0, 5.0))]);
    assert!(h.app.session.in_interaction(), "the Selection tool moves the art");
    let to = h.point_in(from, to);
    h.events_in(from, vec![Event::PointerMoved(to)]);
    h.frames(2);
    assert!(carries(h), "the drag carries the art off the canvas");
    to
}

/// Whether a drag carries art off its canvas.
fn carries(h: &Harness) -> bool {
    craft::ui::runtime::drag::active::<PanelDrag>(&h.ctx()).is_some_and(|drag| matches!(*drag, PanelDrag::Art { .. }))
}

/// The cursor of the main window in the next frame.
fn main_cursor(h: &mut Harness) -> egui::CursorIcon {
    h.events_in(ViewportId::ROOT, vec![]).platform_output.cursor_icon
}

/// Releases the button at `at` in the OS window `from`. → whether the main window was asked for the keyboard after it.
fn release(h: &mut Harness, from: ViewportId, at: Pos2, modifiers: Modifiers) -> bool {
    let asked = |out: &egui::FullOutput| {
        let root = out.viewport_output.get(&ViewportId::ROOT).map_or(&[][..], |out| &out.commands[..]);
        root.iter().any(|command| matches!(command, ViewportCommand::Focus))
    };
    let mut focus = asked(&h.events_in(from, vec![button(at, false, modifiers)]));
    for _ in 0..3 {
        focus |= asked(&h.events_in(from, vec![]));
    }
    focus
}

/// Every document with how many steps it can undo.
fn documents(h: &Harness) -> Vec<(Arc<Document>, usize)> {
    h.app.session.documents().iter().map(|d| (d.doc.clone(), d.history.undo.len())).collect()
}

/// How many objects document `i` holds.
fn objects(h: &Harness, i: usize) -> usize {
    h.app.session.documents()[i].doc.layers[0].children().map_or(0, Vec::len)
}

/// Asserts that the one object selected in the current document has its center at `at`.
fn assert_selected_at(h: &Harness, at: Point, case: &str) {
    let st = h.app.session.active().unwrap();
    assert_eq!(st.selection.objects.len(), 1, "{case}: one object is selected");
    let center = st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().center();
    assert!((center.x - at.x).abs() < 0.05 && (center.y - at.y).abs() < 0.05, "{case}: the art's center is at {center:?}, not {at:?}");
}

/// Drags the square of document `source` to the middle of document `target`, each in its own OS window at `places`,
/// and checks that the target alone takes a copy there, as one step to undo.
fn drag_copies(places: &[Place], source: usize, target: usize) {
    let case = format!("from document {source} to document {target}");
    let (mut h, windows) = windows_at(places);
    if places.iter().any(|(_, scale)| *scale != 1.0) {
        // Off macOS a window's points are its display's pixels over its scale.
        craft::ui::testing::windows::set_os(&h.ctx(), craft::window::policy::Os::Windows);
    }
    bring_forward(&mut h, &windows, source);
    let before = documents(&h);
    let clipboard = h.app.session.clipboard.clone();
    let middle = Point::new(200.0, 150.0);
    let to = h.pixel_at(windows[target], shown_at(&h, (target, 1), middle));
    let at = carry(&mut h, windows[source], if source == 0 { MAIN_SQUARE } else { OTHER_SQUARE }, to);
    assert_eq!(h.app.session.active_index(), Some(source), "{case}: holding the art over a window does not switch documents");
    if source == 0 {
        assert_eq!(main_cursor(&mut h), egui::CursorIcon::Copy, "{case}: the window the button is held in shows that the art is copied");
    }
    let main_asked = release(&mut h, windows[source], at, Modifiers::NONE);
    assert_eq!(h.app.session.active_index(), Some(target), "{case}: the document that took the art is the current one");
    assert_eq!(main_asked, target == 0, "{case}: the main window takes the keyboard when its document takes the art");
    assert_eq!(objects(&h, target), 2, "{case}: the copy joins the target's square");
    assert_selected_at(&h, middle, &case);
    let after = documents(&h);
    assert_eq!(after[target].1, before[target].1 + 1, "{case}: one step to undo");
    for i in (0..before.len()).filter(|i| *i != target) {
        assert!(after[i] == before[i], "{case}: document {i} stays as it was");
    }
    assert!(h.app.session.clipboard == clipboard, "{case}: the drag leaves the clipboard alone");
    assert!(!h.app.session.tool_busy(), "{case}: the move ended");
    h.app.run("edit.undo", json!({})).unwrap();
    assert!(documents(&h)[target].0 == before[target].0, "{case}: Undo takes the copy out");
}

/// A drag from the main window's document to one in an OS window of its own, back the other way, and from one OS window
/// to another each copy the art to the document under the pointer.
#[test]
fn art_dragged_between_os_windows_is_copied_where_it_is_dropped() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    for (source, target) in [(0, 1), (1, 0), (1, 2), (2, 1)] {
        drag_copies(&[RIGHT, BELOW], source, target);
    }
}

/// Between displays with 1 and 2 pixels per point the art lands under the pointer, in both directions.
#[test]
fn art_dragged_to_a_window_on_a_display_of_another_density_lands_under_the_pointer() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    for (source, target) in [(0, 1), (1, 0)] {
        drag_copies(&[DENSE], source, target);
    }
}

/// A drag to another view of the same document, in an OS window of its own, moves the art there; Alt at the release
/// copies it.
#[test]
fn art_dragged_to_an_os_window_with_a_view_of_its_document_moves_and_alt_copies() {
    for (modifiers, count) in [(Modifiers::NONE, 1), (Modifiers::ALT, 2)] {
        let mut h = Harness::new();
        if !WindowHost::of(&h.ctx()).viewports_available() {
            // Wayland: the windows are inside the main window.
            return;
        }
        let case = format!("released with {modifiers:?}");
        h.app.run("shape.rectangle", json!({"x": 300, "y": 230, "width": 50, "height": 50})).unwrap();
        h.app.run("window.newWindow", json!({})).unwrap();
        let window = h.float_document();
        h.place(window, RIGHT.0, RIGHT.1);
        h.app.select_tool("selection");
        h.app.ui.task_bar = false;
        h.focus_window(ViewportId::ROOT);
        show_window(&mut h.app, (0, 1));
        h.frames(3);
        assert!(floats(&h.app, (0, 2)) && current(&h.app) == Some((0, 1)), "{case}: the main window shows the first view");
        let before = documents(&h);
        let middle = Point::new(150.0, 100.0);
        let to = h.pixel_at(window, shown_at(&h, (0, 2), middle));
        let at = carry(&mut h, ViewportId::ROOT, MAIN_SQUARE, to);
        assert_eq!(main_cursor(&mut h), egui::CursorIcon::Move, "{case}: without Alt the main window shows that the art moves");
        release(&mut h, ViewportId::ROOT, at, modifiers);
        assert_eq!(current(&h.app), Some((0, 2)), "{case}: the view that took the art is the current window");
        assert_eq!(objects(&h, 0), count, "{case}: the objects in the document");
        assert_selected_at(&h, middle, &case);
        assert_eq!(documents(&h)[0].1, before[0].1 + 1, "{case}: one step to undo");
    }
}

/// The desktop pixel at the main window's tab of the first document, which the "Documents" tab strip draws below the
/// title bar and the Control bar.
fn first_tab(h: &mut Harness) -> Pos2 {
    let title = h.app.session.documents()[0].title();
    h.ctx().enable_accesskit();
    let out = h.events_in(ViewportId::ROOT, vec![]);
    let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |update| &update.nodes[..]);
    let strip = nodes
        .iter()
        .find(|(_, node)| node.role() == egui::accesskit::Role::TabList && node.label() == Some("Documents"))
        .and_then(|(_, node)| node.bounds())
        .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
        .expect("the main window has the tab strip");
    let texts: Vec<(String, Pos2)> = crate::tests_labels::text_shapes(&out)
        .into_iter()
        .map(|(text, transform)| (text.galley.text().to_owned(), transform * text.pos))
        .filter(|(text, at)| strip.contains(*at) || text.contains(&title))
        .collect();
    let tab = texts.iter().find(|(text, at)| strip.contains(*at) && text.contains(&title)).map(|(_, at)| *at + vec2(4.0, 4.0));
    assert!(tab.is_some(), "the strip at {strip:?} draws the tab of {title:?}: {texts:?}");
    h.pixel_at(ViewportId::ROOT, tab.unwrap())
}

/// Art held over a document's OS window that lies over the main window's tabs shows no document of a tab behind it, and
/// the document in front takes the art.
#[test]
fn art_held_over_an_os_window_does_not_reach_the_tabs_behind_it() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let (mut h, windows) = windows_at(&[RIGHT, BELOW]);
    // A fourth document hides the first one's canvas in the main window.
    h.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    h.frames(3);
    let to = first_tab(&mut h);
    bring_forward(&mut h, &windows, 1);
    bring_forward(&mut h, &windows, 2);
    let middle = Point::new(200.0, 150.0);
    let min = to - shown_at(&h, (1, 1), middle).to_vec2();
    h.place(windows[1], Rect::from_min_size(min, RIGHT.0.size()), RIGHT.1);
    h.frames(3);
    let before = documents(&h);
    let at = carry(&mut h, windows[2], OTHER_SQUARE, to);
    // A tab in front would show its document once art rested on it for 0.4 s.
    h.frames(12);
    assert_eq!(h.app.session.active_index(), Some(2), "the tab behind the window does not show its document");
    release(&mut h, windows[2], at, Modifiers::NONE);
    assert_eq!(objects(&h, 1), 2, "the document in front takes the copy");
    assert_selected_at(&h, middle, "over the main window's tabs");
    let after = documents(&h);
    for i in [0, 2, 3] {
        assert!(after[i] == before[i], "document {i} stays as it was");
    }
}

/// Art from an OS window that rests on a tab of the main window drops in the document the tab shows, and the main window
/// takes the keyboard from the OS window.
#[test]
fn art_from_an_os_window_drops_in_the_document_of_the_tab_it_rested_on() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let (mut h, windows) = windows_at(&[RIGHT]);
    // A third document hides the first one's canvas in the main window.
    h.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    h.frames(3);
    bring_forward(&mut h, &windows, 1);
    let to = first_tab(&mut h);
    let before = documents(&h);
    carry(&mut h, windows[1], OTHER_SQUARE, to);
    // A tab shows its document once art rested on it for 0.4 s.
    h.frames(12);
    assert_eq!(h.app.session.active_index(), Some(0), "the tab shows its document");
    let middle = Point::new(200.0, 150.0);
    let at = h.point_in(windows[1], h.pixel_at(ViewportId::ROOT, shown_at(&h, (0, 1), middle)));
    h.events_in(windows[1], vec![Event::PointerMoved(at)]);
    h.frames(2);
    assert!(release(&mut h, windows[1], at, Modifiers::NONE), "the main window takes the keyboard with the art");
    assert_eq!(objects(&h, 0), 2, "the copy joins the document's square");
    assert_selected_at(&h, middle, "on the tab's document");
    let after = documents(&h);
    assert_eq!(after[0].1, before[0].1 + 1, "one step to undo");
    assert!(after[1..] == before[1..], "the other documents stay as they were");
}

/// On Windows a floating panel lies behind a document's OS window that came to the front after it: the document takes
/// art dropped over the panel then, and none where the panel lies in front.
#[test]
fn a_panel_behind_a_documents_os_window_on_windows_does_not_keep_art_from_it() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    for panel_in_front in [false, true] {
        let (mut h, windows) = windows_at(&[RIGHT, BELOW]);
        craft::ui::testing::windows::set_os(&h.ctx(), craft::window::policy::Os::Windows);
        let to = h.pixel_at(windows[1], shown_at(&h, (1, 1), Point::new(200.0, 150.0)));
        let panel = h.float("swatches");
        h.place(panel, Rect::from_center_size(to, vec2(80.0, 80.0)), 1.0);
        h.frames(3);
        bring_forward(&mut h, &windows, 1);
        if panel_in_front {
            h.focus_window(panel);
            h.frames(3);
        }
        bring_forward(&mut h, &windows, 2);
        let before = documents(&h);
        let at = carry(&mut h, windows[2], OTHER_SQUARE, to);
        release(&mut h, windows[2], at, Modifiers::NONE);
        if panel_in_front {
            assert!(documents(&h)[1] == before[1], "the panel in front keeps the art from the document");
        } else {
            assert_eq!(objects(&h, 1), 2, "the document in front of the panel takes the art");
        }
    }
}

/// How a drag to an OS window's document ends without a drop.
#[derive(Clone, Copy, Debug)]
enum Ends {
    /// The button goes up between the windows.
    OnNoWindow,
    /// Escape comes before the release.
    AfterEscape,
    /// The tab strip of a third document's window lies over the place.
    UnderAnotherWindow,
    /// The target's window is minimized while the art is held over it.
    OverAMinimizedWindow,
    /// The target's window closes while the art is held over it, and its document goes back under the tabs.
    OverAClosedWindow,
}

/// A drag that ends on no document, or on a window that no longer shows there, changes no document: the art stays
/// where it was, no step is added and the source stays the current document.
#[test]
fn art_released_where_no_document_shows_changes_nothing() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    for ends in [Ends::OnNoWindow, Ends::AfterEscape, Ends::UnderAnotherWindow, Ends::OverAMinimizedWindow, Ends::OverAClosedWindow] {
        let (mut h, windows) = windows_at(&[RIGHT, BELOW]);
        let target = windows[1];
        let mut to = h.pixel_at(target, shown_at(&h, (1, 1), Point::new(200.0, 150.0)));
        match ends {
            Ends::OnNoWindow => to = DESKTOP,
            Ends::UnderAnotherWindow => {
                // The third document's window had the keyboard after the target's, so it is in front of it.
                bring_forward(&mut h, &windows, 1);
                bring_forward(&mut h, &windows, 2);
                bring_forward(&mut h, &windows, 0);
                h.place(windows[2], Rect::from_min_size(to - vec2(400.0, 8.0), vec2(500.0, 400.0)), 1.0);
                h.frames(3);
            }
            _ => {}
        }
        let before = documents(&h);
        let at = carry(&mut h, ViewportId::ROOT, MAIN_SQUARE, to);
        match ends {
            Ends::AfterEscape => {
                let key = Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
                h.events_in(ViewportId::ROOT, vec![key]);
            }
            Ends::OverAMinimizedWindow => {
                h.minimize(target);
                h.frames(2);
            }
            Ends::OverAClosedWindow => {
                h.app.ui.floating.retain(|w| w.uid != h.app.session.documents()[1].uid);
                h.forget(target);
                h.frames(2);
            }
            _ => {}
        }
        release(&mut h, ViewportId::ROOT, at, Modifiers::NONE);
        assert!(documents(&h) == before, "{ends:?}: no document changes");
        assert_eq!(h.app.session.active_index(), Some(0), "{ends:?}: the source stays the current document");
        assert!(!h.app.session.in_interaction(), "{ends:?}: the move ended");
        assert!(!carries(&h), "{ends:?}: the drag ended");
    }
}

/// The stand-in window the drags of [`drag_source`] start from.
struct NoWindow;

impl raw_window_handle::HasWindowHandle for NoWindow {
    fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

/// Gives the app a stand-in for the system's drags. → it, and the windows its drags were asked for from.
fn drag_source(h: &mut Harness) -> (MemoryDragSource, Arc<Mutex<Vec<ViewportId>>>) {
    let (source, windows) = (MemoryDragSource::default(), Arc::new(Mutex::new(vec![])));
    let (mut starts, asked) = (source.clone(), Arc::clone(&windows));
    h.app.services.drag_out = Some(Box::new(move |_, window, drag| {
        asked.lock().unwrap().push(window);
        starts.start(&NoWindow, drag)
    }));
    (source, windows)
}

/// Art held outside the app's windows, from the main window or a document's own, becomes one drag of the system that
/// offers what a Copy of it writes. The move is given up, and the next one works.
#[test]
fn art_held_outside_the_windows_is_dragged_into_another_app() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    for (source, square) in [(0, MAIN_SQUARE), (1, OTHER_SQUARE)] {
        let (mut h, windows) = windows_at(&[RIGHT]);
        bring_forward(&mut h, &windows, source);
        let (system, asked) = drag_source(&mut h);
        let before = documents(&h);
        let clipboard = h.app.session.clipboard.clone();
        let at = carry(&mut h, windows[source], square, DESKTOP);
        assert_eq!(system.started(), 0, "document {source}: the pointer has only just left the windows");
        h.frames(12);
        assert_eq!(system.started(), 1, "document {source}: one drag starts");
        assert_eq!(*asked.lock().unwrap(), [windows[source]], "document {source}: it starts from the window of the press");
        assert!(!carries(&h) && !h.app.session.tool_busy(), "document {source}: the move ended");
        assert!(documents(&h) == before, "document {source}: no document changes");
        assert!(h.app.session.clipboard == clipboard, "document {source}: the clipboard keeps what it held");

        assert!(system.formats().iter().any(|mime| mime == "image/svg+xml"), "document {source}: {:?}", system.formats());
        let st = &h.app.session.documents()[source];
        let ids: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|node| node.id).collect();
        let copy = h.app.session.drag_clip(st.uid, &ids).unwrap().to_private();
        assert!(system.request(crate::sysclip::VECTORCRAFT_CLIP.mime) == Some(copy), "document {source}: the art where it was before the move");

        assert!(system.finish(DragEnd::Dropped));
        release(&mut h, windows[source], at, Modifiers::NONE);
        assert!(documents(&h) == before, "document {source}: the drop leaves the documents alone");
        carry(&mut h, windows[source], square, DESKTOP);
        h.frames(12);
        assert_eq!(system.started(), 2, "document {source}: the next move can leave the windows too");
    }
}

/// The desktop between two windows does not take art on its way to the other, however often it crosses it.
#[test]
fn art_that_crosses_the_desktop_between_windows_stays_in_the_app() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let (mut h, windows) = windows_at(&[RIGHT]);
    let (system, _) = drag_source(&mut h);
    let target = h.pixel_at(windows[1], shown_at(&h, (1, 1), Point::new(200.0, 150.0)));
    let target = h.point_in(ViewportId::ROOT, target);
    let gap = carry(&mut h, ViewportId::ROOT, MAIN_SQUARE, DESKTOP);
    for at in [target, gap, target] {
        h.events_in(ViewportId::ROOT, vec![Event::PointerMoved(at)]);
        // Longer over the window than the drag may stay outside, and shorter over the desktop.
        h.frames(if at == gap { 2 } else { 8 });
    }
    assert!(carries(&h), "the app keeps the drag");
    release(&mut h, ViewportId::ROOT, target, Modifiers::NONE);
    assert_eq!(system.started(), 0);
    assert_eq!(objects(&h, 1), 2, "the other document takes the art");
}

/// Escape ends the move before the system takes it, and input injected by automation starts no drag of the system.
#[test]
fn escape_and_injected_input_start_no_drag_into_another_app() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let (mut h, _) = windows_at(&[]);
    let (system, _) = drag_source(&mut h);
    let at = carry(&mut h, ViewportId::ROOT, MAIN_SQUARE, DESKTOP);
    let key = Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    h.events_in(ViewportId::ROOT, vec![key]);
    h.frames(12);
    assert_eq!(system.started(), 0, "after Escape");
    release(&mut h, ViewportId::ROOT, at, Modifiers::NONE);

    let press = shown_at(&h, current(&h.app).unwrap(), MAIN_SQUARE);
    let ctx = h.ctx();
    let host = WindowHost::of(&ctx);
    let none = craft::keymap::Mods::NONE;
    host.inject_click(ViewportId::ROOT, press, craft::behavior::PointerButton::Primary, 1, none, true);
    host.inject_move(ViewportId::ROOT, press + vec2(10.0, 5.0), none, 0.0);
    host.inject_move(ViewportId::ROOT, h.point_in(ViewportId::ROOT, DESKTOP), none, 0.0);
    h.frames(20);
    assert!(carries(&h), "the injected drag carries the art off the canvas");
    assert_eq!(system.started(), 0, "from injected input");
}

/// Backquote held outside the app's windows turns the move into one of the patterns alone, which no other app takes.
/// Once it is let go, the system takes the art.
#[test]
fn a_move_of_patterns_alone_starts_no_drag_into_another_app() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let (mut h, _) = windows_at(&[]);
    let (system, _) = drag_source(&mut h);
    carry(&mut h, ViewportId::ROOT, MAIN_SQUARE, DESKTOP);
    for (pressed, started) in [(true, 0), (false, 1)] {
        let key = Event::Key { key: egui::Key::Backtick, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        h.events_in(ViewportId::ROOT, vec![key]);
        h.frames(12);
        assert_eq!(system.started(), started, "Backquote held: {pressed}");
    }
}

/// Backquote that goes down in the very frame the system would take the art keeps the move in the app.
#[test]
fn backquote_in_the_frame_the_system_takes_the_art_keeps_the_move() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let carried = || {
        let (mut h, _) = windows_at(&[]);
        let (system, _) = drag_source(&mut h);
        carry(&mut h, ViewportId::ROOT, MAIN_SQUARE, DESKTOP);
        (h, system)
    };
    let (mut h, system) = carried();
    let taken = |_: &usize| {
        h.frames(1);
        system.started() == 1
    };
    let before = (0..12).find(taken).expect("the system takes the art");

    let (mut h, system) = carried();
    h.frames(before);
    assert_eq!(system.started(), 0, "one frame early");
    let key = Event::Key { key: egui::Key::Backtick, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    h.events_in(ViewportId::ROOT, vec![key]);
    assert_eq!(system.started(), 0, "the system takes nothing");
    assert!(h.app.session.in_interaction(), "the move goes on");
}

#[test]
fn a_move_of_patterns_alone_drops_no_art_in_another_documents_window() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let (mut h, windows) = windows_at(&[RIGHT]);
    let before = documents(&h);
    let target = h.pixel_at(windows[1], shown_at(&h, (1, 1), Point::new(200.0, 150.0)));
    let at = carry(&mut h, ViewportId::ROOT, MAIN_SQUARE, target);
    assert_eq!(main_cursor(&mut h), egui::CursorIcon::Copy, "the other window accepts the art before Backquote");
    let key = Event::Key { key: egui::Key::Backtick, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    h.events_in(ViewportId::ROOT, vec![key]);
    release(&mut h, ViewportId::ROOT, at, Modifiers::NONE);

    assert_eq!(objects(&h, 0), 1, "the source keeps its square");
    assert_eq!(objects(&h, 1), 1, "the other document keeps only its own square");
    assert!(documents(&h)[1] == before[1], "the other document is unchanged");
    assert_eq!(h.app.session.active_index(), Some(0), "the source stays current");
    assert!(!carries(&h), "the drag ended");
    assert!(!h.app.session.in_interaction(), "the interaction ended");
}

/// A drag the system refuses changes no document and says why; one it refuses because the button went up says nothing.
#[test]
fn a_refused_drag_into_another_app_leaves_the_art_and_tells_why() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let message = |error: &DragError| DRAG_FAILED.english.replace("{error}", &error.to_string());
    for (error, told) in [(DragError::Busy, true), (DragError::NoPress, false)] {
        let (mut h, _) = windows_at(&[]);
        let (system, asked) = drag_source(&mut h);
        let before = documents(&h);
        system.refuse_next(error.clone());
        let at = carry(&mut h, ViewportId::ROOT, MAIN_SQUARE, DESKTOP);
        h.frames(12);
        assert_eq!(asked.lock().unwrap().len(), 1, "{error:?}: the drag is asked for once");
        assert_eq!(h.app.ui.status == message(&error), told, "{error:?}: {:?}", h.app.ui.status);
        assert!(!carries(&h) && !h.app.session.tool_busy(), "{error:?}: the move ended");
        release(&mut h, ViewportId::ROOT, at, Modifiers::NONE);
        assert!(documents(&h) == before, "{error:?}: no document changes");
    }
}
