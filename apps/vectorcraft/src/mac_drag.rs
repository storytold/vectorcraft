//! Drags of art into other apps on macOS: the system's drag starts from the view of the window the press was in, the
//! main window or a document's own.

// Handing the view to craft's drag source needs a raw window handle.
#![allow(unsafe_code)]

use std::ptr::NonNull;

use craft::platform::drag_out::{DragError, DragSource as _, SystemDragSource};
use craft::ui::runtime::windows::WindowHost;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSScreen, NSView};
use objc2_foundation::NSRect;
use raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
use vectorcraft_ui_egui::DragOutFn;

use crate::host_services::Parent;

/// How far, in points, a window's frame may lie from where egui has it: egui's places are rounded to pixels.
const SLACK: f64 = 1.5;

/// The view of one of the app's windows.
struct View(Retained<NSView>);

impl HasWindowHandle for View {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = AppKitWindowHandle::new(NonNull::from(&*self.0).cast());
        // SAFETY: the handle borrows `self`, which keeps the view alive.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(handle)) })
    }
}

/// Starts the system's drags, from `main` where the press was in the main window or its own window is not found.
pub(crate) fn source(main: Parent) -> DragOutFn {
    Box::new(move |ctx, viewport, drag| {
        let drag = drag.decoder(crate::clipboard::decode_png);
        if viewport != egui::ViewportId::ROOT
            && let Some(view) = view_of(ctx, viewport)
        {
            return SystemDragSource.start(&view, drag);
        }
        SystemDragSource.start(main.as_deref().ok_or(DragError::NoWindow)?, drag)
    })
}

/// The view of `viewport`'s window: the shown window that lies where egui has it, the one with the keyboard first.
fn view_of(ctx: &egui::Context, viewport: egui::ViewportId) -> Option<View> {
    let mtm = MainThreadMarker::new()?;
    let outer = WindowHost::of(ctx).facts(viewport)?.outer? * ctx.zoom_factor();
    // AppKit measures up from the bottom of the first screen, egui down from its top.
    let top = NSScreen::screens(mtm).firstObject()?.frame().size.height;
    let windows = NSApplication::sharedApplication(mtm).windows();
    let mut there: Vec<_> = windows.iter().filter(|window| window.isVisible() && lies_at(window.frame(), outer, top)).collect();
    there.sort_by_key(|window| !window.isKeyWindow());
    there.first()?.contentView().map(View)
}

/// Whether the window frame `frame` is at `outer`, in points from the top left corner of the first screen, which is
/// `top` points high.
fn lies_at(frame: NSRect, outer: egui::Rect, top: f64) -> bool {
    let has = [frame.origin.x, top - frame.origin.y - frame.size.height, frame.size.width, frame.size.height];
    let wants = [outer.min.x, outer.min.y, outer.width(), outer.height()].map(f64::from);
    has.iter().zip(wants).all(|(has, wants)| (has - wants).abs() <= SLACK)
}

#[cfg(test)]
mod tests {
    use objc2_foundation::{NSPoint, NSSize};

    use super::*;

    #[test]
    fn a_window_is_found_by_its_place_from_the_top_of_the_first_screen() {
        let frame = NSRect::new(NSPoint::new(200.0, 300.0), NSSize::new(500.0, 400.0));
        let at = |x: f32, y: f32| egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(500.0, 400.0));
        assert!(lies_at(frame, at(200.0, 200.5), 900.0));
        assert!(!lies_at(frame, at(200.0, 300.0), 900.0), "AppKit's y counts from the bottom");
        assert!(!lies_at(frame, at(240.0, 200.0), 900.0));
        // A screen above the first one has places over its top.
        let above = NSRect::new(NSPoint::new(200.0, 1000.0), NSSize::new(500.0, 400.0));
        assert!(lies_at(above, at(200.0, -500.0), 900.0));
    }
}
