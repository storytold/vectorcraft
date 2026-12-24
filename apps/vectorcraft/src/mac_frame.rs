//! macOS: the main window over the desktop while Window › Application Frame is off (#3253).
//!
//! [`vectorcraft_ui_egui::application_frame`] draws the bars and the docked panels with nothing
//! between them. This module makes the window fit that: it covers the screen between the menu bar and
//! the Dock, in front of the document windows and behind the floating panels, without its buttons,
//! background and shadow, and clicks pass through it where nothing is drawn
//! (`NSWindow.ignoresMouseEvents`). While another app is active the window is hidden, and the
//! document windows stay.
//!
//! A timer changes the window between two passes, since AppKit lays the window out again at once, and
//! follows the pointer, whose moves the window does not get while it lets clicks through. The timer
//! runs only while the frame is off or about to change.
//!
//! The window's properties and the timer have no safe API, hence the scoped `unsafe_code` allowance.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSColor, NSEvent, NSNormalWindowLevel, NSScreen, NSView, NSWindow, NSWindowButton, NSWindowCollectionBehavior, NSWindowLevel,
    NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize, NSTimer};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use vectorcraft_ui_egui::VectorcraftApp;
use vectorcraft_ui_egui::application_frame::{Phase, PointerArea};

/// The window's level while it lies over the screen: in front of the document windows (0), behind the
/// floating panels and the menus (`NSFloatingWindowLevel`, 3, and up).
const OVER_DOCUMENTS: NSWindowLevel = 2;

/// Seconds between two looks at the pointer and the window.
const EVERY: f64 = 1.0 / 60.0;

const BUTTONS: [NSWindowButton; 3] = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton];

/// The main window, taken over the screen and back as the Application Frame goes off and on.
#[derive(Default)]
pub struct MacFrame {
    running: Option<Running>,
}

/// The timer and what it shares with the app, from the pass that asks for the frame to go until the
/// window is back.
struct Running {
    shared: Rc<Shared>,
    timer: Retained<NSTimer>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.timer.invalidate();
    }
}

struct Shared {
    window: Retained<NSWindow>,
    ctx: egui::Context,
    /// The app wants the window over the screen, and its last pass was drawn for it.
    wanted: Cell<bool>,
    /// How the window was before it went over the screen; `None` while it is an ordinary window.
    window_look: RefCell<Option<WindowLook>>,
    /// Where the last pass drew something, and the native points of one of its points.
    pointer: RefCell<(PointerArea, f64)>,
    /// A modal dialog is open.
    dialog: Cell<bool>,
    /// A document window has the keys.
    document_has_keys: Cell<bool>,
    /// The window of that dialog, when it has one of its own.
    front: RefCell<Option<Retained<NSWindow>>>,
    /// Clicks pass through the window.
    passes: Cell<bool>,
    /// The pointer left the window without an event for it.
    pointer_left: Cell<bool>,
}

/// What [`Shared::cover`] changes of the window, as it was.
struct WindowLook {
    frame: NSRect,
    min: NSSize,
    max: NSSize,
    level: NSWindowLevel,
    shadow: bool,
    movable: bool,
    opaque: bool,
    background: Retained<NSColor>,
    behavior: NSWindowCollectionBehavior,
}

impl MacFrame {
    /// Follows the app before the main window's pass: whether its frame should go or come back, and
    /// how far the window is.
    pub fn before_pass(&mut self, app: &mut VectorcraftApp, ctx: &egui::Context, frame: &eframe::Frame) {
        let over = self.running.as_ref().is_some_and(|running| running.shared.window_look.borrow().is_some());
        let Some(window) = window_of(frame) else { return };
        let fullscreen = window.styleMask().contains(NSWindowStyleMask::FullScreen);
        let wanted = app.follow_frame(ctx, fullscreen, over);
        if app.frame_phase() == Phase::Framed {
            self.running = None;
            return;
        }
        if self.running.is_none() {
            self.running = Some(Running::start(window, ctx.clone()));
        }
        if !wanted && let Some(running) = &self.running {
            running.shared.wanted.set(false);
        }
    }

    /// Takes what the pass drew.
    pub fn after_pass(&self, app: &VectorcraftApp, ctx: &egui::Context) {
        let Some(Running { shared, .. }) = &self.running else { return };
        *shared.pointer.borrow_mut() = (app.pointer_area().clone(), f64::from(ctx.zoom_factor()));
        shared.dialog.set(app.frame_gives_way());
        shared.document_has_keys.set(app.document_window_has_keys());
        shared.wanted.set(app.wants_frame_off());
    }

    /// Ends the hover of what the pointer was over when clicks began to pass through the window: AppKit
    /// sends the window no event then.
    pub fn raw_input(&self, raw: &mut egui::RawInput) {
        let left = |running: &Running| running.shared.pointer_left.replace(false);
        if raw.viewport_id == egui::ViewportId::ROOT && self.running.as_ref().is_some_and(left) {
            raw.events.push(egui::Event::PointerGone);
        }
    }
}

/// The main window.
fn window_of(frame: &eframe::Frame) -> Option<Retained<NSWindow>> {
    let RawWindowHandle::AppKit(handle) = frame.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: the handle's view is the window's content view, which AppKit keeps alive while the
    // window is open, and eframe hands out the handle only while it is.
    unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window()
}

impl Running {
    fn start(window: Retained<NSWindow>, ctx: egui::Context) -> Running {
        let shared = Rc::new(Shared {
            window,
            ctx,
            wanted: Cell::new(false),
            window_look: RefCell::new(None),
            pointer: RefCell::default(),
            dialog: Cell::new(false),
            document_has_keys: Cell::new(false),
            front: RefCell::new(None),
            passes: Cell::new(false),
            pointer_left: Cell::new(false),
        });
        let ticked = Rc::clone(&shared);
        let block = RcBlock::new(move |_: NonNull<NSTimer>| ticked.tick());
        // SAFETY: the timer is made, fired and invalidated on the main thread, so the block, which is not
        // `Send`, stays there; the common modes are a constant of the run loop.
        let timer = unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(EVERY, true, &block);
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };
        Running { shared, timer }
    }
}

impl Shared {
    fn tick(&self) {
        let over = self.window_look.borrow().is_some();
        if self.window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            return;
        }
        if self.wanted.get() != over {
            if over {
                self.uncover()
            } else {
                self.cover()
            }
            self.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        if self.wanted.get() && !self.window.isMiniaturized() {
            self.follow();
        }
    }

    /// Puts the window over the screen it is on.
    fn cover(&self) {
        let window = &self.window;
        *self.window_look.borrow_mut() = Some(WindowLook {
            frame: window.frame(),
            min: window.contentMinSize(),
            max: window.contentMaxSize(),
            level: window.level(),
            shadow: window.hasShadow(),
            movable: window.isMovable(),
            opaque: window.isOpaque(),
            background: window.backgroundColor(),
            behavior: window.collectionBehavior(),
        });
        window.setCollectionBehavior(without_full_screen(window.collectionBehavior()));
        self.show_buttons(false);
        window.setHasShadow(false);
        window.setMovable(false);
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setLevel(OVER_DOCUMENTS);
    }

    /// Makes the window the ordinary one it was, on the screen it is on when its own is gone.
    fn uncover(&self) {
        let Some(look) = self.window_look.borrow_mut().take() else { return };
        let window = &self.window;
        *self.front.borrow_mut() = None;
        window.setCollectionBehavior(look.behavior);
        window.setContentMinSize(look.min);
        window.setContentMaxSize(look.max);
        window.setLevel(look.level);
        window.setHasShadow(look.shadow);
        window.setMovable(look.movable);
        window.setOpaque(look.opaque);
        window.setBackgroundColor(Some(&look.background));
        window.setAlphaValue(1.0);
        window.setIgnoresMouseEvents(false);
        self.passes.set(false);
        self.show_buttons(true);
        let mtm = window.mtm();
        let screens: Vec<NSRect> = NSScreen::screens(mtm).iter().map(|screen| screen.visibleFrame()).collect();
        let here = window.screen().or_else(|| NSScreen::mainScreen(mtm)).map(|screen| screen.visibleFrame());
        window.setFrame_display(here.map_or(look.frame, |here| on_a_screen(look.frame, &screens, here)), true);
    }

    fn show_buttons(&self, shown: bool) {
        for button in BUTTONS.into_iter().filter_map(|button| self.window.standardWindowButton(button)) {
            button.setHidden(!shown);
        }
    }

    /// Keeps the window at the edges of its screen, shown while the app is active, behind a dialog in
    /// another window, and out of the way of the pointer where it shows nothing.
    fn follow(&self) {
        let window = &self.window;
        let app = NSApplication::sharedApplication(window.mtm());
        // A drag that started in the window, or behind it, ends where it started.
        let pressed = NSEvent::pressedMouseButtons() != 0;
        if !pressed && let Some(screen) = window.screen() {
            self.fill(screen.visibleFrame());
        }
        let active = app.isActive();
        let alpha = if active { 1.0 } else { 0.0 };
        if (window.alphaValue() - alpha).abs() > f64::EPSILON {
            window.setAlphaValue(alpha);
        }
        self.stand_behind_dialog(&app);
        if pressed && active {
            return;
        }
        let (pointer, zoom) = &*self.pointer.borrow();
        let passes = !active || !pointer.takes(in_window(NSEvent::mouseLocation(), window.frame(), *zoom));
        if self.passes.replace(passes) != passes {
            window.setIgnoresMouseEvents(passes);
            if passes {
                self.pointer_left.set(true);
                self.ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }
    }

    /// Gives the window `room`, and no other size, so that its edges do not resize it.
    fn fill(&self, room: NSRect) {
        let window = &self.window;
        if window.frame() == room {
            return;
        }
        window.setContentMinSize(NSSize::new(0.0, 0.0));
        window.setContentMaxSize(NSSize::new(f64::from(f32::MAX), f64::from(f32::MAX)));
        window.setFrame_display(room, true);
        window.setContentMinSize(room.size);
        window.setContentMaxSize(room.size);
    }

    /// Puts the window behind the dialog that got the keys in a window of its own, until it closes. A
    /// click in this window brings it forward, so it goes behind the dialog again.
    fn stand_behind_dialog(&self, app: &NSApplication) {
        let window = &self.window;
        let mut front = self.front.borrow_mut();
        if !self.dialog.get() || front.as_ref().is_some_and(|dialog| !dialog.isVisible()) {
            *front = None;
        }
        // The window that opened the dialog, such as a floating panel, can have the keys for a moment more.
        let key = app.keyWindow().filter(|key| self.dialog.get() && !self.document_has_keys.get() && **key != **window);
        let another = key.is_some() && key != *front;
        if another {
            *front = key;
        }
        let level = level_under(front.as_ref().map(|dialog| dialog.level()));
        let changes = window.level() != level;
        if !changes && !another && (front.is_none() || !window.isKeyWindow()) {
            return;
        }
        if changes {
            window.setLevel(level);
        }
        if let Some(dialog) = front.as_ref() {
            window.orderWindow_relativeTo(NSWindowOrderingMode::Below, dialog.windowNumber());
        }
    }
}

/// The level of the window with a dialog at the level `dialog` in front of it, or with none.
fn level_under(dialog: Option<NSWindowLevel>) -> NSWindowLevel {
    dialog.map_or(OVER_DOCUMENTS, |dialog| dialog.clamp(NSNormalWindowLevel, OVER_DOCUMENTS))
}

/// `behavior` for a window that macOS does not take to full screen.
fn without_full_screen(behavior: NSWindowCollectionBehavior) -> NSWindowCollectionBehavior {
    behavior.difference(NSWindowCollectionBehavior::FullScreenPrimary | NSWindowCollectionBehavior::FullScreenAuxiliary)
        | NSWindowCollectionBehavior::FullScreenNone
}

/// `frame` while it shows on one of `screens`; else its size, at most that of the screen `here`, in the
/// middle of that screen.
fn on_a_screen(frame: NSRect, screens: &[NSRect], here: NSRect) -> NSRect {
    let overlap = |at: f64, length: f64, screen: f64, screen_length: f64| at < screen + screen_length && screen < at + length;
    let shows = |screen: &NSRect| {
        overlap(frame.origin.x, frame.size.width, screen.origin.x, screen.size.width)
            && overlap(frame.origin.y, frame.size.height, screen.origin.y, screen.size.height)
    };
    if screens.iter().any(shows) {
        return frame;
    }
    let size = NSSize::new(frame.size.width.min(here.size.width), frame.size.height.min(here.size.height));
    let (left, bottom) = ((here.size.width - size.width) / 2.0, (here.size.height - size.height) / 2.0);
    NSRect::new(NSPoint::new(here.origin.x + left, here.origin.y + bottom), size)
}

/// The point `at` of the desktop, measured from its bottom left, in the points of a pass at `zoom` in the
/// window at `frame`, measured from its top left.
fn in_window(at: NSPoint, frame: NSRect, zoom: f64) -> egui::Pos2 {
    let (x, y) = (at.x - frame.origin.x, frame.origin.y + frame.size.height - at.y);
    egui::pos2((x / zoom) as f32, (y / zoom) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_desktop_point_is_measured_from_the_top_left_of_the_window_at_its_zoom() {
        // A second display to the right of the main one, 100 points higher.
        let window = NSRect::new(NSPoint::new(1920.0, 100.0), NSSize::new(1000.0, 800.0));
        assert_eq!(in_window(NSPoint::new(1920.0, 900.0), window, 1.0), egui::pos2(0.0, 0.0));
        assert_eq!(in_window(NSPoint::new(2020.0, 700.0), window, 1.0), egui::pos2(100.0, 200.0));
        assert_eq!(in_window(NSPoint::new(2020.0, 700.0), window, 2.0), egui::pos2(50.0, 100.0), "an interface twice as large");
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_window_whose_screen_is_gone_comes_back_on_the_one_it_is_on() {
        let laptop = NSRect::new(NSPoint::new(0.0, 60.0), NSSize::new(1500.0, 900.0));
        let external = NSRect::new(NSPoint::new(1500.0, 0.0), NSSize::new(2500.0, 1400.0));
        let window = NSRect::new(NSPoint::new(1700.0, 100.0), NSSize::new(2000.0, 700.0));
        assert_eq!(on_a_screen(window, &[laptop, external], laptop), window, "its screen is there");
        let back = on_a_screen(window, &[laptop], laptop);
        assert_eq!((back.size.width, back.size.height), (laptop.size.width, window.size.height), "no larger than the screen");
        assert_eq!(back.origin.x, laptop.origin.x);
        assert!(back.origin.y > laptop.origin.y && back.origin.y + back.size.height < laptop.origin.y + laptop.size.height);
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_window_over_the_screen_is_not_taken_to_full_screen() {
        let own = NSWindowCollectionBehavior::FullScreenPrimary | NSWindowCollectionBehavior::Managed;
        let over = without_full_screen(own);
        assert!(over.contains(NSWindowCollectionBehavior::FullScreenNone | NSWindowCollectionBehavior::Managed));
        assert!(!over.contains(NSWindowCollectionBehavior::FullScreenPrimary));
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn the_window_never_stands_above_a_dialog_in_a_window_of_its_own() {
        for dialog in [NSNormalWindowLevel, 3, 8] {
            assert!(level_under(Some(dialog)) <= dialog, "a dialog at level {dialog}");
        }
        assert!(level_under(None) > NSNormalWindowLevel, "without a dialog it is in front of the document windows");
    }
}
