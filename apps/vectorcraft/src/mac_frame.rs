//! macOS: the main window over the desktop while Window › Application Frame is off (#3253).
//!
//! [`vectorcraft_ui_egui::application_frame`] draws the bars and the docked panels with nothing
//! between them. This module makes the window fit that: it covers the screen between the menu bar and
//! the Dock, in front of the document windows and behind the floating panels, without its buttons,
//! background and shadow, and clicks pass through it where nothing is drawn
//! (`NSWindow.ignoresMouseEvents`). While another app is active the window is hidden, and the
//! document windows stay.
//!
//! It keeps the document windows clear of the bars once the user lets go of them ([`DocumentPlace`]), and
//! points Window › Minimize and Window › Zoom at the current document while the bars have the keys.
//!
//! A timer changes the window between two passes, since AppKit lays the window out again at once, and
//! follows the pointer, whose moves the window does not get while it lets clicks through. The timer
//! runs only while the frame is off or about to change.
//!
//! The window's properties and the timer have no safe API, hence the scoped `unsafe_code` allowance.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadOnly, sel};
use objc2_app_kit::{
    NSApplication, NSColor, NSEvent, NSNormalWindowLevel, NSScreen, NSView, NSWindow, NSWindowButton, NSWindowCollectionBehavior, NSWindowLevel,
    NSWindowNumberListOptions, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize, NSTimer};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use vectorcraft_ui_egui::VectorcraftApp;
use vectorcraft_ui_egui::application_frame::{DocumentOsWindow, DocumentPlace, Phase, PointerArea};

/// The window's level while it lies over the screen: in front of the document windows (0), behind the
/// floating panels and the menus (`NSFloatingWindowLevel`, 3, and up).
const OVER_DOCUMENTS: NSWindowLevel = 2;

/// Seconds between two looks at the pointer and the window.
const EVERY: f64 = 1.0 / 60.0;

/// The looks, a tenth of a second, after which a window that has not moved is at rest: the slow first and last
/// steps of Zoom's animation can take two looks each.
const SETTLED: u8 = 6;

const BUTTONS: [NSWindowButton; 3] = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton];

/// The main window, taken over the screen and back as the Application Frame goes off and on.
#[derive(Default)]
pub struct MacFrame {
    running: Option<Running>,
    /// Outlives a full-screen mode, after which the document windows open where they were.
    places: Rc<RefCell<Places>>,
}

/// A document and its view ([`DocumentOsWindow::key`]).
type DocumentKey = (u64, u32);

/// Where [`Shared::place_documents`] left each document's window.
type Places = HashMap<DocumentKey, DocumentPlace>;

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
    /// A dialog is open in a window of its own.
    dialog: Cell<bool>,
    /// The documents that the last pass drew in windows of their own.
    drawn: RefCell<Vec<DocumentOsWindow>>,
    /// The windows found for them.
    documents: RefCell<Vec<Document>>,
    places: Rc<RefCell<Places>>,
    /// Clicks pass through the window.
    passes: Cell<bool>,
    /// The pointer left the window without an event for it.
    pointer_left: Cell<bool>,
}

/// A document's window, by its number: a retained window would outlive its document.
#[derive(Debug)]
struct Document {
    key: DocumentKey,
    number: isize,
    /// Its frame at the last look: a window that still moves, as during Zoom's animation, is left alone.
    seen: Option<NSRect>,
    /// The looks in a row that found it there.
    looks: u8,
}

impl Document {
    /// Whether the window has stood still at `frame` for [`SETTLED`] looks.
    fn stands_still(&mut self, frame: NSRect) -> bool {
        self.looks = if self.seen.replace(frame) == Some(frame) { self.looks.saturating_add(1) } else { 0 };
        self.looks >= SETTLED
    }
}

/// A window of the app on the screen, for [`bars_place`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct Standing {
    number: isize,
    level: NSWindowLevel,
    shows: Shows,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shows {
    /// The main window.
    Bars,
    Document,
    /// A dialog or a floating panel.
    Other,
}

/// What [`Shared::cover`] changes of the window, as it was.
struct WindowLook {
    frame: NSRect,
    minimizes: bool,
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
            self.running = Some(Running::start(window, ctx.clone(), Rc::clone(&self.places)));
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
        *shared.drawn.borrow_mut() = app.document_windows();
        self.places.borrow_mut().retain(|(uid, _), _| app.keeps_document_window(*uid));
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
    fn start(window: Retained<NSWindow>, ctx: egui::Context, places: Rc<RefCell<Places>>) -> Running {
        let shared = Rc::new(Shared {
            window,
            ctx,
            wanted: Cell::new(false),
            window_look: RefCell::new(None),
            pointer: RefCell::default(),
            dialog: Cell::new(false),
            drawn: RefCell::default(),
            documents: RefCell::default(),
            places,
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
        if !self.wanted.get() {
            return;
        }
        if self.window.isMiniaturized() {
            // The bars stay when a command minimizes the main window: the current document goes instead.
            self.window.deminiaturize(None);
            if let Some(document) = self.current_document(&NSApplication::sharedApplication(self.window.mtm())) {
                document.miniaturize(None);
            }
            return;
        }
        self.follow();
    }

    /// Puts the window over the screen it is on.
    fn cover(&self) {
        let window = &self.window;
        *self.window_look.borrow_mut() = Some(WindowLook {
            frame: window.frame(),
            minimizes: window.styleMask().contains(NSWindowStyleMask::Miniaturizable),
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
        self.set_minimizes(false);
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
        self.documents.borrow_mut().clear();
        self.aim_window_menu(&NSApplication::sharedApplication(window.mtm()), None);
        self.set_minimizes(look.minimizes);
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

    /// Whether Window › Minimize can take the window. Changing the style takes the keys from the view that has
    /// them, so it gets them back.
    fn set_minimizes(&self, on: bool) {
        let window = &self.window;
        let responder = window.firstResponder();
        let mut style = window.styleMask();
        style.set(NSWindowStyleMask::Miniaturizable, on);
        window.setStyleMask(style);
        window.makeFirstResponder(responder.as_deref());
    }

    fn show_buttons(&self, shown: bool) {
        for button in BUTTONS.into_iter().filter_map(|button| self.window.standardWindowButton(button)) {
            button.setHidden(!shown);
        }
    }

    /// Keeps the window at the edges of its screen, shown while the app is active, behind a dialog in
    /// another window, and out of the way of the pointer where it shows nothing, and the document windows
    /// clear of it.
    fn follow(&self) {
        let window = &self.window;
        let app = NSApplication::sharedApplication(window.mtm());
        self.find_documents(&app);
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
        if active {
            let document_has_keys = app.keyWindow().is_some_and(|key| self.is_document(key.windowNumber()));
            let document = if document_has_keys || self.dialog.get() { None } else { self.current_document(&app) };
            self.aim_window_menu(&app, document.as_deref());
            if !pressed {
                self.place_documents(&app);
            }
        }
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

    /// Puts the window behind a dialog in a window of its own until it closes, and behind the floating panels
    /// that wait for it. A click in this window brings it forward, so it goes behind them again.
    fn stand_behind_dialog(&self, app: &NSApplication) {
        let window = &self.window;
        let standing = if self.dialog.get() || app.modalWindow().is_some() { self.standing(app) } else { Vec::new() };
        let (level, behind) = bars_place(&standing);
        if stands_there(&standing, window.level(), (level, behind)) {
            return;
        }
        window.setLevel(level);
        if let Some(behind) = behind {
            window.orderWindow_relativeTo(NSWindowOrderingMode::Below, behind);
        }
    }

    /// The app's windows on this desktop space, front to back.
    fn on_screen(&self, app: &NSApplication) -> Vec<Retained<NSWindow>> {
        let numbers = NSWindow::windowNumbersWithOptions(NSWindowNumberListOptions::empty(), self.window.mtm());
        numbers.iter().flatten().filter_map(|number| app.windowWithWindowNumber(number.integerValue())).collect()
    }

    /// What [`Self::on_screen`] shows. A sheet goes with the window it is on.
    fn standing(&self, app: &NSApplication) -> Vec<Standing> {
        let main = self.window.windowNumber();
        let windows = self.on_screen(app).into_iter().filter(|window| !window.isSheet());
        let standing = windows.map(|window| {
            let number = window.windowNumber();
            let shows = match number {
                number if number == main => Shows::Bars,
                number if self.is_document(number) => Shows::Document,
                _ => Shows::Other,
            };
            Standing { number, level: window.level(), shows }
        });
        standing.collect()
    }

    /// Finds the windows of the documents the last pass drew, and forgets the closed ones.
    fn find_documents(&self, app: &NSApplication) {
        let main = self.window.windowNumber();
        let windows = app.windows();
        let others = windows.iter().filter(|window| window.windowNumber() > 0 && window.windowNumber() != main);
        let others: Vec<_> = others.map(|window| (window.windowNumber(), window.title().to_string(), from_top(window.frame()).min)).collect();
        let (corner, zoom) = (from_top(self.window.frame()).min, self.pointer.borrow().1 as f32);
        let on_desktop = |at: egui::Pos2| corner + at.to_vec2() * zoom;
        let renumbered = match_documents(&mut self.documents.borrow_mut(), &self.drawn.borrow(), &others, on_desktop);
        let mut places = self.places.borrow_mut();
        for (old, new) in renumbered {
            if let Some(place) = places.remove(&old) {
                places.insert(new, place);
            }
        }
    }

    fn is_document(&self, number: isize) -> bool {
        self.documents.borrow().iter().any(|document| document.number == number)
    }

    /// The current document's window while it is on the screen.
    fn current_document(&self, app: &NSApplication) -> Option<Retained<NSWindow>> {
        let key = self.drawn.borrow().iter().find(|document| document.current)?.key;
        let number = self.documents.borrow().iter().find(|document| document.key == key)?.number;
        self.on_screen(app).into_iter().find(|window| window.windowNumber() == number)
    }

    /// Makes Window › Minimize and Window › Zoom act on `document`, or on the window with the keys without one.
    fn aim_window_menu(&self, app: &NSApplication, document: Option<&NSWindow>) {
        let Some(menu) = app.windowsMenu() else { return };
        let target: Option<&AnyObject> = document.map(|document| document.as_ref());
        for item in
            menu.itemArray().iter().filter(|item| item.action().is_some_and(|act| act == sel!(performMiniaturize:) || act == sel!(performZoom:)))
        {
            // SAFETY: the item sends its action to an `NSWindow`, which has both; the item does not retain it, and
            // AppKit clears the reference when the window goes.
            unsafe { item.setTarget(target) };
        }
    }

    /// Moves the document windows on this screen that stand still out from under the bars, and has a zoomed one
    /// fill the room between them.
    fn place_documents(&self, app: &NSApplication) {
        let screen = self.window.screen();
        let (middle, zoom) = {
            let (pointer, zoom) = &*self.pointer.borrow();
            (pointer.middle(), *zoom as f32)
        };
        let Some(middle) = middle else { return };
        // AppKit gives a window whole points.
        let middle = (middle * zoom).translate(from_top(self.window.frame()).min.to_vec2()).round();
        let documents: Vec<isize> = self.documents.borrow().iter().map(|document| document.number).collect();
        for number in documents {
            let Some(window) = app.windowWithWindowNumber(number) else { continue };
            let full_screen = window.styleMask().contains(NSWindowStyleMask::FullScreen);
            let here = window.isVisible() && !window.isMiniaturized() && !full_screen && window.screen() == screen;
            let (frame, zoomed) = (window.frame(), window.isZoomed());
            let to = {
                let mut documents = self.documents.borrow_mut();
                let Some(document) = documents.iter_mut().find(|document| document.number == number) else { continue };
                if !document.stands_still(frame) || !here {
                    continue;
                }
                let now = from_top(frame);
                let mut places = self.places.borrow_mut();
                Some(places.entry(document.key).or_default().follow(now, zoomed, middle, zoom)).filter(|to| *to != now)
            };
            // AppKit may run a pass at once, so nothing is borrowed here.
            if let Some(to) = to {
                window.setFrame_display(from_bottom(to), true);
            }
        }
    }
}

/// The level of the window with the bars among `standing`, the app's windows front to back while a dialog is
/// open in a window of its own (none without one), and the window it stands behind. That is the last of the
/// dialogs and floating panels, never a document window. Those above the bars' own level stay in front of them
/// anyway.
fn bars_place(standing: &[Standing]) -> (NSWindowLevel, Option<isize>) {
    let below = |window: &&Standing| window.shows == Shows::Other && (NSNormalWindowLevel..=OVER_DOCUMENTS).contains(&window.level);
    standing.iter().rfind(below).map_or((OVER_DOCUMENTS, None), |last| (last.level, Some(last.number)))
}

/// Finds the window of each of the documents `drawn` among `windows` (number, title and top left corner), and
/// drops the closed ones from `found`. A window stays a document's while its title changes. Of two windows with
/// one title, a document gets the one nearest its place, which `on_desktop` gives. The last view left of a
/// document keeps its window under another key: gives the old and the new keys of those.
fn match_documents(
    found: &mut Vec<Document>,
    drawn: &[DocumentOsWindow],
    windows: &[(isize, String, egui::Pos2)],
    on_desktop: impl Fn(egui::Pos2) -> egui::Pos2,
) -> Vec<(DocumentKey, DocumentKey)> {
    found.retain(|document| windows.iter().any(|(number, ..)| *number == document.number));
    let mut renumbered = Vec::new();
    for document in drawn {
        if found.iter().any(|known| known.key == document.key) {
            continue;
        }
        let left = |known: &&mut Document| known.key.0 == document.key.0 && !drawn.iter().any(|other| other.key == known.key);
        if let Some(known) = found.iter_mut().find(left) {
            renumbered.push((known.key, document.key));
            known.key = document.key;
        }
    }
    for document in drawn {
        if found.iter().any(|known| known.key == document.key) {
            continue;
        }
        let at = on_desktop(document.at);
        let free = windows.iter().filter(|(number, title, _)| *title == document.title && !found.iter().any(|known| known.number == *number));
        if let Some((number, ..)) = free.min_by(|a, b| a.2.distance_sq(at).total_cmp(&b.2.distance_sq(at))) {
            found.push(Document { key: document.key, number: *number, seen: None, looks: 0 });
        }
    }
    renumbered
}

/// Whether the window with the bars, at `level`, is where [`bars_place`] puts it: right behind that window, with
/// no document window between them. While the bars are on another desktop space, they stay as they are.
fn stands_there(standing: &[Standing], level: NSWindowLevel, (to, behind): (NSWindowLevel, Option<isize>)) -> bool {
    let Some(behind) = behind else { return level == to };
    if !standing.iter().any(|window| window.shows == Shows::Bars) {
        return true;
    }
    let rest = standing.iter().skip_while(|window| window.number != behind).skip(1);
    level == to && rest.into_iter().next().is_some_and(|window| window.shows == Shows::Bars)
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

/// `rect` of the desktop, whose y goes up, with y going down from the same origin.
fn from_top(rect: NSRect) -> egui::Rect {
    let top_left = egui::pos2(rect.origin.x as f32, -(rect.origin.y + rect.size.height) as f32);
    egui::Rect::from_min_size(top_left, egui::vec2(rect.size.width as f32, rect.size.height as f32))
}

/// The other way round than [`from_top`].
fn from_bottom(rect: egui::Rect) -> NSRect {
    let size = NSSize::new(rect.width().into(), rect.height().into());
    NSRect::new(NSPoint::new(rect.left().into(), -f64::from(rect.bottom())), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standing(number: isize, level: NSWindowLevel, shows: Shows) -> Standing {
        Standing { number, level, shows }
    }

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
    fn the_bars_never_stand_above_a_dialog_in_a_window_of_its_own() {
        let (bars, document) = (standing(1, OVER_DOCUMENTS, Shows::Bars), standing(2, 0, Shows::Document));
        for level in [0, OVER_DOCUMENTS] {
            let windows = [bars, standing(3, level, Shows::Other), document];
            assert_eq!(bars_place(&windows), (level, Some(3)), "a dialog at level {level}");
        }
        assert_eq!(bars_place(&[standing(3, 8, Shows::Other), bars, document]), (OVER_DOCUMENTS, None), "a dialog above them already");
        assert_eq!(bars_place(&[]), (OVER_DOCUMENTS, None), "no dialog");
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_floating_panel_under_a_dialog_stays_in_front_of_the_bars() {
        let (dialog, panel) = (standing(3, 0, Shows::Other), standing(4, 0, Shows::Other));
        let place = bars_place(&[dialog, panel, standing(1, 0, Shows::Bars)]);
        assert_eq!(place, (0, Some(4)));
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_document_window_is_never_taken_for_a_dialog() {
        let documents = [standing(2, 0, Shows::Document), standing(1, OVER_DOCUMENTS, Shows::Bars), standing(5, 0, Shows::Document)];
        assert_eq!(bars_place(&documents), (OVER_DOCUMENTS, None));
        let with_dialog = [documents[0], standing(3, 0, Shows::Other), documents[2]];
        assert_eq!(bars_place(&with_dialog), (0, Some(3)));
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn the_bars_go_back_right_behind_the_dialog_when_the_order_changes() {
        let (bars, dialog) = (standing(1, 0, Shows::Bars), standing(3, 0, Shows::Other));
        let document = standing(2, 0, Shows::Document);
        let right = |windows: &[Standing], level| stands_there(windows, level, bars_place(windows));
        assert!(right(&[dialog, bars, document], 0));
        assert!(!right(&[bars, dialog, document], 0), "a click brought the bars in front");
        assert!(!right(&[dialog, document, bars], 0), "a document window came between");
        assert!(!right(&[dialog, bars, document], OVER_DOCUMENTS));
        assert!(right(&[], OVER_DOCUMENTS) && !right(&[], 0), "no dialog");
        assert!(right(&[dialog], OVER_DOCUMENTS), "the dialog is on another desktop space than the bars");
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_window_is_measured_from_the_top_and_back() {
        let above = NSRect::new(NSPoint::new(2070.0, 500.0), NSSize::new(600.0, 450.0));
        let below = NSRect::new(NSPoint::new(1920.0, -300.0), NSSize::new(600.0, 200.0));
        assert!(from_top(above).bottom() < from_top(below).top(), "y goes down");
        assert_eq!([above, below].map(|window| from_bottom(from_top(window))), [above, below]);
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn two_documents_with_one_title_keep_their_own_windows() {
        let drawn = |key, title: &str, x| DocumentOsWindow { key, title: title.into(), at: egui::pos2(x, 60.0), current: false };
        let window = |number, title: &str, x| (number, title.to_owned(), egui::pos2(x, 60.0));
        let numbers = |found: &[Document]| found.iter().map(|document| (document.key, document.number)).collect::<Vec<_>>();
        let (first, second) = ((1, 0), (2, 0));
        let mut found = Vec::new();
        let mut look = |drawn: &[DocumentOsWindow], windows: &[(isize, String, egui::Pos2)]| {
            match_documents(&mut found, drawn, windows, |at| at);
            numbers(&found)
        };
        let both = [drawn(first, "logo", 100.0), drawn(second, "logo", 130.0)];
        let own = [(first, 7), (second, 5)];
        assert_eq!(look(&both, &[window(5, "logo", 131.0), window(7, "logo", 100.0), window(9, "Preferences", 100.0)]), own);
        let renamed = [drawn(first, "logo*", 100.0), both[1].clone()];
        assert_eq!(look(&renamed, &[window(7, "logo", 130.0), window(5, "logo", 100.0)]), own, "moved, and before AppKit has the new title");
        assert_eq!(look(&renamed, &[window(5, "logo", 100.0)]), [(second, 5)], "the first one closed");
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_slow_step_of_an_animation_is_not_the_end_of_it() {
        let frame = |width| NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, 400.0));
        let mut document = Document { key: (1, 1), number: 7, seen: None, looks: 0 };
        for width in [500.0, 500.0, 900.0, 1399.0, 1399.0, 1400.0] {
            assert!(!document.stands_still(frame(width)), "at {width}");
        }
        assert!((0..60).any(|_| document.stands_still(frame(1400.0))));
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn the_last_view_of_a_document_keeps_its_window_under_its_new_number() {
        let drawn = |view, title: &str| DocumentOsWindow { key: (4, view), title: title.into(), at: egui::pos2(0.0, 0.0), current: true };
        let window = |number, title: &str| (number, title.to_owned(), egui::pos2(0.0, 0.0));
        let mut found = Vec::new();
        let both = [window(7, "logo:1"), window(5, "logo:2")];
        assert_eq!(match_documents(&mut found, &[drawn(1, "logo:1"), drawn(2, "logo:2")], &both, |at| at), []);
        // Its window has the old title until AppKit gets the new one.
        let moved = match_documents(&mut found, &[drawn(1, "logo")], &both[1..], |at| at);
        assert_eq!(moved, [((4, 2), (4, 1))]);
        assert_eq!(found.iter().map(|document| (document.key, document.number)).collect::<Vec<_>>(), [((4, 1), 5)]);
    }
}
