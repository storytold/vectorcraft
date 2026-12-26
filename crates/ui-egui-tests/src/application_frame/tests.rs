use egui::{pos2, vec2};
use vectorcraft_engine::Session;

use super::*;

/// A document window let go of under the bars comes out from under them, at the size it has.
#[test]
fn a_document_window_keeps_its_title_bar_between_the_bars() {
    let middle = Rect::from_min_max(pos2(50.0, 40.0), pos2(1000.0, 700.0));
    let size = vec2(500.0, 400.0);
    let settled = |at: Pos2, size: Vec2| DocumentPlace::default().follow(Rect::from_min_size(at, size), false, middle, 1.0);
    let clear = Rect::from_min_size(pos2(200.0, 100.0), size);
    assert_eq!(settled(clear.min, size), clear, "a window that is clear stays");

    let dragged = settled(pos2(200.0, 5.0), size);
    assert_eq!((dragged.min, dragged.size()), (pos2(200.0, middle.top()), size), "it stops below the application bar");
    for at in [pos2(-470.0, 100.0), pos2(990.0, 100.0), pos2(200.0, 695.0)] {
        let kept = settled(at, size);
        let title = Rect::from_min_size(kept.min, vec2(kept.width(), 20.0)).intersect(middle);
        assert!(title.width() > 50.0 && title.height() >= 20.0, "let go at {at:?}: {kept:?}");
        assert_eq!(kept.size(), size);
    }
    let large = settled(pos2(0.0, 0.0), vec2(1600.0, 1200.0));
    assert_eq!((large.top(), large.size()), (middle.top(), vec2(1600.0, 1200.0)), "a window larger than the room keeps its size");
    // The bottom of the second less its height is, rounded, above its top.
    for (top, bottom) in [(40.0, 60.0), (1.1, 3.5)] {
        let narrow = Rect::from_min_max(pos2(300.0, top), pos2(360.0, bottom));
        let kept = DocumentPlace::default().follow(clear, false, narrow, 1.0);
        assert!(kept.top() == narrow.top() && kept.intersects(narrow), "a small screen leaves little room: {kept:?}");
    }
}

/// Zoom fills the room between the bars and follows it, and a second Zoom gives the window its place back.
#[test]
fn a_zoomed_document_window_fills_the_room_between_the_bars() {
    let middle = Rect::from_min_max(pos2(50.0, 40.0), pos2(1000.0, 700.0));
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
    let own = Rect::from_min_size(pos2(200.0, 100.0), vec2(500.0, 400.0));
    let mut place = DocumentPlace::default();
    assert_eq!(place.follow(own, false, middle, 1.0), own);
    assert_eq!(place.follow(screen, true, middle, 1.0), middle);
    assert_eq!(place.follow(middle, false, middle, 1.0), middle, "it stays there");
    let wider = Rect::from_min_max(middle.min, pos2(1300.0, 700.0));
    assert_eq!(place.follow(middle, false, wider, 1.0), wider, "a panel closed beside it");
    assert_eq!(place.follow(screen, true, wider, 1.0), own, "Zoom again");

    assert_eq!(place.follow(screen, true, middle, 1.0), middle);
    let moved = own.translate(vec2(30.0, 60.0));
    assert_eq!(place.follow(moved, false, middle, 1.0), moved, "the user moves it away");
    assert_eq!(place.follow(screen, true, middle, 1.0), middle, "and zooms it from there");
    assert_eq!(place.follow(screen, true, middle, 1.0), moved);
}

/// UI Scaling makes the bars larger. A zoomed document window still fills the room, also when the change moved it.
#[test]
fn a_zoomed_document_window_stays_zoomed_when_ui_scaling_changes() {
    let middle = Rect::from_min_max(pos2(50.0, 40.0), pos2(1000.0, 700.0));
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
    let own = Rect::from_min_size(pos2(200.0, 100.0), vec2(500.0, 400.0));
    let mut place = DocumentPlace::default();
    place.follow(own, false, middle, 1.0);
    place.follow(screen, true, middle, 1.0);
    let smaller = Rect::from_min_max(pos2(75.0, 60.0), pos2(900.0, 650.0));
    let shifted = middle.translate(vec2(25.0, 20.0));
    assert_eq!(place.follow(shifted, false, smaller, 1.5), smaller);
    assert_eq!(place.follow(screen, true, smaller, 1.5), own);
}

/// A window that the OS had zoomed before the frame went off has no known place to go back to.
#[test]
fn a_second_zoom_makes_a_window_smaller_that_was_zoomed_from_the_start() {
    let middle = Rect::from_min_max(pos2(50.0, 40.0), pos2(1000.0, 700.0));
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
    let mut place = DocumentPlace::default();
    assert_eq!(place.follow(screen, true, middle, 1.0), middle);
    let back = place.follow(screen, true, middle, 1.0);
    assert!(middle.contains_rect(back) && back.width() < middle.width() && back.height() < middle.height(), "{back:?}");
}

/// The window draws without its frame before the host moves it, and as a window only once it is back.
#[test]
fn the_phases_follow_where_the_host_has_the_window() {
    let (mut app, ctx) = (VectorcraftApp::new(Session::new(), Default::default()), crate::testing::window_context());
    app.support_frame_off();
    assert!(!app.follow_frame(&ctx, false, false));
    app.ui.application_frame = false;
    assert!(app.follow_frame(&ctx, false, false));
    assert_eq!(app.frame_phase(), Phase::Leaving);
    app.follow_frame(&ctx, false, false);
    assert_eq!(app.frame_phase(), Phase::Leaving, "the host has not moved the window yet");
    app.follow_frame(&ctx, false, true);
    assert_eq!(app.frame_phase(), Phase::Off);
    app.ui.application_frame = true;
    assert!(!app.follow_frame(&ctx, false, true));
    assert_eq!(app.frame_phase(), Phase::Off, "the window still lies over the screen");
    app.follow_frame(&ctx, false, false);
    assert_eq!(app.frame_phase(), Phase::Framed);
}
