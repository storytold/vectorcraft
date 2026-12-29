//! Windows: a pen whose tablet driver has Windows Ink turned off. Such a driver sends no pointer
//! messages: it moves the mouse cursor, and the pen's pressure, tilt, rotation, finger wheel and
//! eraser end come only through its Wintab interface
//! (<https://developer-support.wacom.com/hc/en-us/articles/12844630619415-Windows-Ink>). The
//! framework's WinTab reader (`craft::tablet::wintab`) reads them from a system context on the main
//! window, once per frame, and [`Router`] writes them into the pen source that
//! [`crate::windows_stylus`] writes with Windows Ink. Only one of the two writes at a time
//! ([`Route`]).
//!
//! - The context opens at the first frame after a mouse message that Windows did not make from a pen
//!   or a touch, while the app is active and the active tool takes something from a pen
//!   ([`set_used`]). Until then `Wintab32.dll` is not loaded.
//! - A pointer message of a pen closes it: Windows Ink is on, and the pointer messages carry the
//!   readings. While the mouse button is held the reader stays the one it was.
//! - It closes as well when another app becomes the active one and when the tool stops taking
//!   anything from a pen. The app coming back starts the choice afresh, since the user can have
//!   changed the driver's settings.
//! - Without `Wintab32.dll` no context opens, and the library is not looked for again until the app
//!   comes back from another one.
//!
//! The driver moves the cursor for the pen, so a mouse and a pen send the same messages, and a pen
//! resting near the tablet keeps reporting while the mouse draws. Whose press it is is decided by
//! its readings ([`Press`]): a press during which the pen touches the tablet is the pen's, and any
//! other press draws as a mouse does. The touch can be read a little after the press
//! ([`TOUCH_WAIT`]), so beside a resting pen a mouse's stroke starts with that pen's readings, its
//! pressure of 0 included, for as long. The pen's last touches can be read after its release: until
//! its lift, or for as long, they are not the next press's ([`Lift`]). The framework gives all the
//! presses and releases of one frame a single reading, so a press that comes in the same frame as the
//! pen's release has the pen's last touch for that frame. A press that brings the app back opens the
//! context itself: it starts at a pressure of 0 when the press before it was the pen's, and as a
//! mouse's otherwise. As in [`crate::windows_wintab`], a finger wheel at 0 counts as none until the
//! pen has reported another value since it came near or turned over. These rules are VectorCraft's
//! own.
#![cfg_attr(any(not(windows), target_vendor = "win7"), allow(dead_code))]

use std::cell::RefCell;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use craft::behavior::PointerSample;
use craft::ui::runtime::pen::PenSource;

/// `WM_LBUTTONDOWN` and `WM_LBUTTONDBLCLK` (`winuser.h`).
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
/// `MK_LBUTTON` (`winuser.h`): in a mouse message's `wParam`, the left button is down.
const MK_LBUTTON: usize = 0x0001;

/// For how long from its first frame a press waits for the pen's touch, with the pen's last reading
/// above the tablet in the source, and for how long after a release the pen's lift is waited for: a
/// frame can come before the tablet's next report. VectorCraft's own value.
const TOUCH_WAIT: Duration = Duration::from_millis(50);

/// The tablet driver's Wintab context, as [`Router`] uses it.
trait Driver {
    /// Opens the context. False when the driver has no Wintab interface.
    fn open(&mut self) -> bool;
    fn close(&mut self);
    /// The pen's readings since the last call, oldest first; `None` where the pen left.
    fn poll(&mut self) -> Vec<Option<PointerSample>>;
}

/// Which of the two readers writes the pen source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Route {
    /// No pen has shown which since the app became the active one: [`crate::windows_stylus`] writes.
    #[default]
    Unknown,
    /// A pen sent a pointer message: [`crate::windows_stylus`] writes.
    Ink,
    /// The Wintab context is open, and its readings are written.
    Wintab,
}

/// A press of the left mouse button.
#[derive(Clone, Copy, Debug)]
struct Press {
    /// When it began.
    began: Duration,
    /// The pen touched the tablet during it, so it is the pen's.
    contact: bool,
    /// It began while the press before it waited for its lift, so a touch is its own only once
    /// [`Router::lift`] is over.
    after_lift: bool,
    /// When its first frame ran, once it has.
    since: Option<Duration>,
    /// The button is up again.
    released: bool,
}

/// The pen's lift at the end of a press, from the button's release until it is read or for
/// [`TOUCH_WAIT`], and at least through the frame that draws the release: the press's last touches
/// can be read after its release.
#[derive(Clone, Copy, Debug)]
struct Lift {
    /// When the button was released.
    since: Duration,
    /// When the frame that draws the release ran, once it has.
    drawn: Option<Duration>,
    /// The last touch read since the release.
    touch: Option<PointerSample>,
}

#[derive(Debug, Default)]
struct Router {
    route: Route,
    /// The active tool takes something from a pen ([`set_used`]).
    used: bool,
    /// A mouse message came that Windows did not make from a pen or a touch.
    mouse: bool,
    /// One came since the last frame.
    moved: bool,
    /// A pen's pointer message came since the last frame.
    inked: bool,
    /// The driver has no Wintab interface.
    missing: bool,
    /// The last reading had the pen touching the tablet.
    touching: bool,
    /// The lift that a press which ended still waits for.
    lift: Option<Lift>,
    /// The source holds the last reading of a press that ended with its pressure set to 0, for a next
    /// press within the wait for the lift. The pen itself has reported nothing above the tablet since.
    lightened: bool,
    /// The end of the pen (`true` for the eraser end) whose finger wheel has reported a value other
    /// than 0.
    wheel: Option<bool>,
    press: Option<Press>,
    /// The end of the pen (`true` for the eraser end) that made the last press; `None` where a mouse
    /// did.
    last_end: Option<bool>,
    /// The source holds a reading that stands in for the pen's first one ([`Router::frame`]).
    assumed: bool,
}

impl Router {
    /// A mouse message that Windows did not make from a pen or a touch. `now` is the time on the clock
    /// of [`Router::frame`].
    fn mouse_message(&mut self, message: u32, wparam: usize, now: Duration) {
        self.mouse = true;
        self.moved = true;
        if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
            // The pen's touch can be read before its press.
            let after_lift = self.lift.is_some();
            self.press = Some(Press { began: now, contact: self.touching && !after_lift, after_lift, since: None, released: false });
        } else if wparam & MK_LBUTTON == 0
            && let Some(press) = self.press.as_mut().filter(|press| !press.released)
        {
            // The first message without the button is the release; the cursor's moves follow it.
            press.released = true;
            // One that began before the lift of the press before it waits for that lift.
            press.after_lift &= self.lift.is_some();
            if !press.after_lift {
                // A short tap can end before any of its touches has been read.
                let unread = self.route == Route::Wintab && (self.touching || !press.contact);
                self.lift = unread.then_some(Lift { since: now, drawn: None, touch: None });
            }
        }
    }

    /// The main window lost the keyboard focus and has it back ([`refocused`]), and no frame saw it
    /// away, as when it was minimized: the reader is chosen afresh all the same. `touched` is whether
    /// a pen or a finger touched the window since: with a pen's pointer message since the last frame,
    /// that pen has chosen the reader already.
    fn came_back(&mut self, touched: bool) {
        if self.route != Route::Wintab && !(touched && self.inked) {
            self.route = Route::Unknown;
            self.missing = false;
            self.mouse = self.moved;
        }
    }

    /// A pointer message of a pen. Returns whether its readings are to be written, which they are not
    /// during a press that the Wintab context reads.
    fn pen_message(&mut self, driver: &mut dyn Driver, pen: &PenSource) -> bool {
        if self.route == Route::Wintab && self.press.is_some() {
            return false;
        }
        self.stop(driver, pen);
        self.route = Route::Ink;
        self.inked = true;
        true
    }

    /// Closes the context, if it is open, and clears what it wrote.
    fn stop(&mut self, driver: &mut dyn Driver, pen: &PenSource) {
        if self.route == Route::Wintab {
            driver.close();
            pen.set(None);
            self.touching = false;
            self.lift = None;
            self.lightened = false;
            self.wheel = None;
            self.route = Route::Unknown;
        }
    }

    /// Before a frame reads its input: opens or closes the context, and writes its readings. `active`
    /// is whether this app is the active one, and `now` the time on a clock that never goes back.
    fn frame(&mut self, active: bool, now: Duration, driver: &mut dyn Driver, pen: &PenSource) {
        if !active || !self.used {
            self.stop(driver, pen);
        }
        if !active {
            *self = Self { used: self.used, last_end: self.last_end, ..Self::default() };
            return;
        }
        if self.used && self.route == Route::Unknown && self.mouse && !self.missing {
            if driver.open() {
                self.route = Route::Wintab;
                if let (Some(eraser), Some(_)) = (self.last_end, self.press) {
                    // A tap that brought the app back: the pen's first reading comes after it.
                    let mut sample = PointerSample::new(0.0);
                    sample.eraser = eraser;
                    pen.set(Some(sample));
                    self.assumed = true;
                }
            } else {
                self.missing = true;
            }
        }
        if self.route == Route::Wintab {
            self.write(driver.poll(), now, pen);
        }
        self.moved = false;
        self.inked = false;
        self.press = self.press.filter(|press| !press.released);
    }

    /// Writes the context's readings. A press takes them for [`TOUCH_WAIT`], and from the pen's first
    /// touch on. One without a touch then leaves the source empty, so it draws at full pressure as a
    /// mouse does.
    ///
    /// Before a touch, a reading above the tablet is written when the cursor moved with it, or when it
    /// changes what the source says of the pen. The source keeps its readings for the next move, so
    /// those of a pen at rest would gather there and thin the stroke of a mouse.
    fn write(&mut self, readings: Vec<Option<PointerSample>>, now: Duration, pen: &PenSource) {
        if self.assumed && (self.press.is_none() || !readings.is_empty()) {
            self.assumed = false;
            if readings.is_empty() {
                // The press ended without a reading, so no pen made it.
                self.last_end = None;
                pen.set(None);
            }
        }
        let mut contact = self.press.is_some_and(|press| press.contact);
        let waited = self.press.as_mut().is_some_and(|press| now.saturating_sub(*press.since.get_or_insert(now)) >= TOUCH_WAIT);
        for sample in readings {
            let sample = self.with_wheel(sample);
            self.touching = sample.is_some_and(|sample| sample.pressure > 0.0);
            if !self.touching {
                self.lift = None;
                self.lightened = false;
            } else if let Some(lift) = &mut self.lift {
                lift.touch = sample;
                if lift.drawn.is_some() {
                    // The press is drawn, and the source would keep the touch for the next one.
                    continue;
                }
                if self.press.is_some_and(|press| press.after_lift) {
                    // This frame draws the end of the press before as well, with the same reading:
                    // without the touch, that stroke would end at a pressure of 0.
                    pen.set(sample);
                    continue;
                }
            }
            contact |= self.touching && self.press.is_some();
            if contact || self.touching || (!waited && (self.moved || !at_rest(sample, pen.current()))) {
                pen.set(sample);
                self.lightened = false;
            }
        }
        if let Some(mut lift) = self.lift {
            let next = self.press.filter(|press| press.after_lift);
            // The next press began when the wait was over already, so it does not wait for the lift.
            let late = next.is_some_and(|press| press.began.saturating_sub(lift.since) >= TOUCH_WAIT);
            // The frame that draws the release needs the press's last reading, however late it runs. A
            // touch that it read can be the press's last one, and the lift comes a little after it.
            let over = lift.drawn.is_some_and(|drawn| {
                let from = if lift.touch.is_some() { drawn } else { lift.since };
                now.saturating_sub(from) >= TOUCH_WAIT
            });
            lift.drawn.get_or_insert(now);
            // Until the lift, the press starts at a pressure of 0 as beside a resting pen, and not at
            // the one that the press before it ended with.
            if next.is_some()
                && !(over && late)
                && let Some(mut light) = pen.current().filter(|sample| sample.pressure > 0.0)
            {
                light.pressure = 0.0;
                pen.set(Some(light));
                self.lightened = true;
            }
            if over {
                // A driver can end a press at a pressure above 0, and then no lift comes between two
                // presses of the pen: a touch that lasts through the wait is the new press's own.
                if lift.touch.is_some() && next.is_some() {
                    contact = true;
                    pen.set(lift.touch);
                    self.lightened = false;
                } else if lift.touch.is_none() && ((late && self.lightened) || pen.current().is_some_and(|sample| sample.pressure > 0.0)) {
                    // Neither a touch nor the lift came: the pen is gone, and the next press would
                    // start at the pressure this one ended with. A pen that comes back reports above
                    // the tablet before it touches.
                    pen.set(None);
                    self.lightened = false;
                }
                self.touching = lift.touch.is_some();
            }
            self.lift = (!over).then_some(lift);
        }
        // The press that the lightened reading was for has ended, and so has its wait: the pen is gone,
        // and a press that begins now draws as a mouse does.
        if self.lightened && !self.touching && self.lift.is_none() && !self.press.is_some_and(|press| press.after_lift) {
            pen.set(None);
            self.lightened = false;
        }
        if let Some(press) = &mut self.press {
            press.contact = contact;
            if waited && !contact {
                self.last_end = None;
            } else if let Some(sample) = pen.current().filter(|_| contact) {
                self.last_end = Some(sample.eraser);
            }
        }
        if waited && !contact {
            pen.set(None);
            self.lightened = false;
        }
    }

    /// `sample` without a finger wheel that has reported nothing but 0 since the pen came near or
    /// turned over.
    fn with_wheel(&mut self, sample: Option<PointerSample>) -> Option<PointerSample> {
        self.wheel = self.wheel.filter(|end| sample.is_some_and(|sample| sample.eraser == *end));
        let mut sample = sample?;
        if sample.wheel.is_some_and(|wheel| wheel != 0.0) {
            self.wheel = Some(sample.eraser);
        }
        if self.wheel.is_none() {
            sample.wheel = None;
        }
        Some(sample)
    }
}

/// Whether a touch follows the main window's loss of the focus and its return in one frame's `events`
/// (Windows Ink's pen comes as one); `None` without both. A loss alone says little: another window of
/// this app can have taken it.
fn refocused(events: &[egui::Event]) -> Option<bool> {
    let back = events.iter().rposition(|event| *event == egui::Event::WindowFocused(true))?;
    let (before, since) = events.split_at(back);
    before.contains(&egui::Event::WindowFocused(false)).then(|| since.iter().any(|event| matches!(event, egui::Event::Touch { .. })))
}

/// Whether both readings are of a pen that stays above the tablet with the same end down.
fn at_rest(sample: Option<PointerSample>, current: Option<PointerSample>) -> bool {
    matches!((sample, current), (Some(new), Some(old)) if old.pressure == 0.0 && new.eraser == old.eraser)
}

/// The router with the driver and the source it works on.
struct Host {
    router: Router,
    driver: Box<dyn Driver>,
    pen: PenSource,
}

thread_local! {
    /// The UI thread's host, once [`start`] has made it.
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

/// Runs `f` on the thread's host; `None` before [`start`], or while the host is in a driver call.
fn with_host<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|host| host.try_borrow_mut().ok()?.as_mut().map(f))
}

/// The app says whether the active tool takes anything from a pen besides its place.
pub fn set_used(used: bool) {
    with_host(|host| host.router.used = used);
}

/// The time on the clock of the router's waits, which never goes back.
fn now() -> Duration {
    static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);
    CLOCK.elapsed()
}

/// A mouse message that Windows did not make from a pen or a touch, from winit's message hook.
pub fn mouse_message(message: u32, wparam: usize) {
    with_host(|host| host.router.mouse_message(message, wparam, now()));
}

/// A pointer message of a pen, from winit's message hook ([`Router::pen_message`]).
pub fn pen_message() -> bool {
    with_host(|host| host.router.pen_message(host.driver.as_mut(), &host.pen)).unwrap_or(true)
}

/// Whether the Wintab context writes the pen source, so that nothing else may.
pub fn writes() -> bool {
    with_host(|host| host.router.route == Route::Wintab).unwrap_or(false)
}

/// Before each frame reads its input ([`Router::frame`]).
#[cfg(all(windows, not(target_vendor = "win7")))]
pub fn frame(raw: &egui::RawInput) {
    with_host(|host| {
        if let Some(touched) = refocused(&raw.events) {
            host.router.came_back(touched);
        }
        host.router.frame(crate::windows_wintab::is_active(), now(), host.driver.as_mut(), &host.pen);
    });
}

/// Closes the context as the app exits, while the framework's own thread state still exists.
#[cfg(all(windows, not(target_vendor = "win7")))]
pub fn stop() {
    if let Some(mut host) = HOST.with(|host| host.try_borrow_mut().ok()?.take()) {
        host.router.stop(host.driver.as_mut(), &host.pen);
    }
}

/// How soon a frame follows a message of the driver. During a press that is at once, since a pen that
/// only presses harder moves no cursor. Outside one, a pen at rest above the tablet keeps reporting,
/// and only a change of its end or its leaving matters.
fn wake_delay() -> Duration {
    let resting = with_host(|host| host.router.press.is_none()).unwrap_or(false);
    Duration::from_millis(if resting { 100 } else { 0 })
}

/// Reads pens through Wintab for `window` from the next frames on, into [`crate::windows_stylus`]'s
/// source. `ctx` draws a frame after a message of the driver ([`wake_delay`]).
#[cfg(all(windows, not(target_vendor = "win7")))]
pub fn start(window: &crate::host_services::Parent, ctx: &egui::Context) {
    use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    let handle = window.as_ref().and_then(|window| window.window_handle().ok()).map(|handle| handle.as_raw());
    let Some(RawWindowHandle::Win32(handle)) = handle else { return };
    let driver = win::Context { hwnd: handle.hwnd.get(), ctx: ctx.clone(), monitor: None };
    let host = Host { router: Router::default(), driver: Box::new(driver), pen: crate::windows_stylus::start() };
    HOST.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = Some(host);
        }
    });
}

#[cfg(all(windows, not(target_vendor = "win7")))]
mod win {
    use std::cell::RefCell;

    use craft::behavior::PointerSample;
    use craft::tablet::{windows_ink::Monitor, wintab};

    /// The framework's Wintab context on the window `hwnd`.
    pub(super) struct Context {
        pub hwnd: isize,
        pub ctx: egui::Context,
        /// The message hooks that pass the driver's notices on to the open context.
        pub monitor: Option<Monitor>,
    }

    impl super::Driver for Context {
        fn open(&mut self) -> bool {
            let ctx = self.ctx.clone();
            let wake = move || ctx.request_repaint_after(super::wake_delay());
            let options = wintab::Options::new(vectorcraft_ui_egui::os_window::name(), Box::new(wake));
            let opened = Monitor::install().and_then(|monitor| wintab::install(self.hwnd, options).map(|()| monitor));
            match opened {
                Ok(monitor) => {
                    self.monitor = Some(monitor);
                    true
                }
                Err(error) => {
                    log::debug!("Pens are not read through Wintab: {error}");
                    false
                }
            }
        }

        fn close(&mut self) {
            wintab::uninstall();
            self.monitor = None;
        }

        fn poll(&mut self) -> Vec<Option<PointerSample>> {
            let readings = RefCell::new(Vec::new());
            wintab::poll(true, &|sample| readings.borrow_mut().push(sample.map(vectorcraft_ui_egui::stylus::reading)));
            readings.into_inner()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONUP: u32 = 0x0202;

    /// A driver whose queue the test fills.
    #[derive(Default)]
    struct Tablet {
        /// It has no `Wintab32.dll`.
        missing: bool,
        queue: Vec<Option<PointerSample>>,
        open: bool,
        /// How often the app asked for the context.
        asked: usize,
    }

    impl Driver for Tablet {
        fn open(&mut self) -> bool {
            self.asked += 1;
            self.open = !self.missing;
            self.open
        }
        fn close(&mut self) {
            assert!(self.open, "a closed context is not closed again");
            self.open = false;
            self.queue.clear();
        }
        fn poll(&mut self) -> Vec<Option<PointerSample>> {
            assert!(self.open, "only an open context is read");
            std::mem::take(&mut self.queue)
        }
    }

    /// The app with a tool that takes the pen, and a tablet.
    struct Rig {
        router: Router,
        tablet: Tablet,
        pen: PenSource,
        now: Duration,
    }

    impl Rig {
        fn new() -> Self {
            let router = Router { used: true, ..Router::default() };
            Self { router, tablet: Tablet::default(), pen: PenSource::default(), now: Duration::ZERO }
        }

        /// Lets a press's wait for the pen's touch run out.
        fn wait(&mut self) {
            self.now += TOUCH_WAIT;
        }

        /// One whose context a mouse message has opened.
        fn reading() -> Self {
            let mut rig = Self::new();
            rig.moved(false);
            rig.frame(&[]);
            assert!(rig.tablet.open);
            rig
        }

        fn moved(&mut self, held: bool) {
            self.router.mouse_message(WM_MOUSEMOVE, usize::from(held), self.now);
        }

        fn down(&mut self) {
            self.router.mouse_message(WM_LBUTTONDOWN, MK_LBUTTON, self.now);
        }

        fn up(&mut self) {
            self.router.mouse_message(WM_LBUTTONUP, 0, self.now);
        }

        /// A frame before which the driver queued pen readings at `pressures`; returns the pressure the
        /// source then holds, or `None` where a press draws as a mouse does.
        fn frame(&mut self, pressures: &[f32]) -> Option<f32> {
            self.tablet.queue.extend(pressures.iter().map(|p| Some(PointerSample::new(*p))));
            self.frame_as(true)
        }

        fn frame_as(&mut self, active: bool) -> Option<f32> {
            self.router.frame(active, self.now, &mut self.tablet, &self.pen);
            self.pen.current().map(|sample| sample.pressure)
        }

        fn pen_message(&mut self) -> bool {
            self.router.pen_message(&mut self.tablet, &self.pen)
        }
    }

    #[test]
    fn the_context_opens_for_a_tool_that_takes_the_pen_after_a_mouse_message() {
        let mut rig = Rig::new();
        rig.frame(&[]);
        assert_eq!(rig.tablet.asked, 0, "nothing has moved the cursor");
        rig.moved(false);
        rig.router.used = false;
        rig.frame(&[]);
        assert_eq!(rig.tablet.asked, 0, "the tool takes nothing from a pen");
        rig.router.used = true;
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "the pen hovers");
        rig.frame(&[]);
        assert_eq!(rig.tablet.asked, 1, "opened once");
        rig.router.used = false;
        assert_eq!(rig.frame(&[]), None, "the source is cleared with the context");
        assert!(!rig.tablet.open, "another tool closes it");
    }

    #[test]
    fn a_pens_pointer_message_closes_the_context_for_good() {
        let mut rig = Rig::reading();
        rig.frame(&[0.0]);
        assert!(rig.pen_message(), "the pointer message's reading is written");
        assert!(!rig.tablet.open && rig.pen.current().is_none(), "and the context's is gone");
        rig.moved(false);
        rig.frame(&[]);
        assert_eq!(rig.tablet.asked, 1, "a mouse message does not open it again");
        assert_eq!(rig.frame_as(false), None);
        rig.moved(false);
        rig.frame(&[]);
        assert_eq!(rig.tablet.asked, 2, "the app coming back starts afresh");
    }

    #[test]
    fn a_press_keeps_its_reader() {
        let mut rig = Rig::reading();
        rig.down();
        assert_eq!(rig.frame(&[0.4]), Some(0.4));
        assert!(!rig.pen_message(), "a pointer message during the stroke is not written");
        assert_eq!(rig.frame(&[0.6]), Some(0.6), "the context still reads the stroke");
        rig.up();
        rig.frame(&[0.0]);
        assert!(rig.pen_message() && !rig.tablet.open, "after the release it does");
    }

    #[test]
    fn a_stroke_keeps_the_pens_pressure_between_packets() {
        let mut rig = Rig::reading();
        assert_eq!(rig.frame(&[0.0, 0.3]), Some(0.3), "the touch is read before the press");
        rig.down();
        assert_eq!(rig.frame(&[]), Some(0.3), "the press takes it");
        rig.moved(true);
        assert_eq!(rig.frame(&[]), Some(0.3), "a move without a packet keeps it");
        assert_eq!(rig.frame(&[0.5, 0.7]), Some(0.7));
        rig.up();
        assert_eq!(rig.frame(&[]), Some(0.7), "the button is up before the lift is read");
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "the lift");
        assert_eq!(rig.frame(&[]), Some(0.0), "the pen still hovers");
    }

    #[test]
    fn a_resting_pens_readings_do_not_gather_in_the_source() {
        let mut rig = Rig::reading();
        rig.moved(false);
        rig.frame(&[0.0]);
        let mut tilted = PointerSample::new(0.0);
        tilted.tilt = [0.5, 0.0];
        rig.tablet.queue.push(Some(tilted));
        rig.frame(&[]);
        assert_eq!(rig.pen.current().map(|sample| sample.tilt), Some([0.0, 0.0]), "no move came with it");
        rig.tablet.queue.push(Some(tilted));
        rig.moved(false);
        rig.frame(&[]);
        assert_eq!(rig.pen.current().map(|sample| sample.tilt), Some([0.5, 0.0]), "the pen moved");
        rig.down();
        rig.frame(&[]);
        tilted.tilt = [0.0, 0.5];
        rig.tablet.queue.push(Some(tilted));
        rig.frame(&[]);
        assert_eq!(rig.pen.current().map(|sample| sample.tilt), Some([0.5, 0.0]), "nor while a press is held still");
    }

    #[test]
    fn a_touch_read_after_its_press_makes_the_press_the_pens() {
        let mut rig = Rig::reading();
        rig.frame(&[0.0]);
        rig.down();
        assert_eq!(rig.frame(&[]), Some(0.0), "the press starts light, not at full pressure");
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "and waits for the touch");
        assert_eq!(rig.frame(&[0.2]), Some(0.2));
        assert_eq!(rig.frame(&[]), Some(0.2));
    }

    #[test]
    fn a_mouse_draws_at_full_pressure_beside_a_hovering_pen() {
        let mut rig = Rig::reading();
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "the pen rests above the tablet");
        rig.down();
        assert_eq!(rig.frame(&[]), Some(0.0), "the press may be the pen's");
        rig.wait();
        assert_eq!(rig.frame(&[]), None, "no touch came");
        assert_eq!(rig.frame(&[0.0, 0.0]), None, "the resting pen does not thin the rest of the stroke");
        rig.up();
        assert_eq!(rig.frame(&[0.0]), None, "to the release");
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "after it the pen hovers again");
    }

    #[test]
    fn a_mouse_press_after_a_pens_stroke_is_not_the_pens() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        rig.up();
        rig.frame(&[0.0]);
        rig.down();
        assert_eq!(rig.frame(&[]), Some(0.0), "the pen may still touch");
        rig.wait();
        assert_eq!(rig.frame(&[]), None);
    }

    #[test]
    fn a_mouse_press_right_after_a_pens_release_is_not_the_pens() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        rig.up();
        rig.down();
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "the pen's lift, read with the mouse's press");
        rig.wait();
        assert_eq!(rig.frame(&[]), None);
    }

    #[test]
    fn a_mouse_press_after_a_stroke_whose_lift_never_came_draws_as_a_mouse_does() {
        // A stroke of the pen, and no reading after its release.
        let gone = || {
            let mut rig = Rig::reading();
            rig.down();
            rig.frame(&[0.5]);
            rig.up();
            assert_eq!(rig.frame(&[]), Some(0.5), "this frame draws the release");
            rig.wait();
            assert_eq!(rig.frame(&[]), None, "the pen is gone");
            rig
        };
        let mut rig = gone();
        rig.down();
        assert_eq!(rig.frame(&[]), None, "the press does not start at the stroke's pressure");

        let mut rig = gone();
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "the pen comes back above the tablet");
        rig.down();
        assert_eq!(rig.frame(&[]), Some(0.0), "so its press starts light");
        assert_eq!(rig.frame(&[0.4]), Some(0.4));
    }

    #[test]
    fn the_wait_for_a_pens_lift_runs_from_its_release() {
        // The release of a pen's stroke, which no frame has drawn yet.
        let released = || {
            let mut rig = Rig::reading();
            rig.down();
            rig.frame(&[0.5]);
            rig.up();
            rig
        };
        let mut rig = released();
        rig.wait();
        rig.down();
        assert_eq!(rig.frame(&[]), Some(0.0), "this frame draws the stroke's end too");
        assert_eq!(rig.frame(&[]), None, "the wait was over before the press");

        let mut rig = released();
        rig.now += TOUCH_WAIT / 2;
        assert_eq!(rig.frame(&[]), Some(0.5), "this frame draws the release");
        rig.now += TOUCH_WAIT / 2;
        rig.down();
        assert_eq!(rig.frame(&[]), None, "50 ms after the release, not after its frame");

        let mut rig = released();
        assert_eq!(rig.frame(&[]), Some(0.5));
        rig.wait();
        rig.down();
        assert_eq!(rig.frame(&[]), None, "no frame ran as the wait ended");

        let mut rig = released();
        rig.wait();
        assert_eq!(rig.frame(&[]), Some(0.5), "a slow frame still draws the release with the stroke's pressure");
        assert_eq!(rig.frame(&[]), None, "the pen is gone");

        let mut rig = released();
        rig.now += TOUCH_WAIT / 2;
        rig.moved(false);
        assert_eq!(rig.frame(&[]), Some(0.5));
        rig.now += TOUCH_WAIT / 2;
        rig.down();
        assert_eq!(rig.frame(&[]), None, "a move after the release does not start the wait again");
    }

    #[test]
    fn a_press_within_the_wait_for_a_pens_lift_starts_light_for_its_own_wait() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        rig.up();
        rig.frame(&[]);
        rig.now += TOUCH_WAIT / 2;
        rig.down();
        assert_eq!(rig.frame(&[]), Some(0.0));
        rig.now += TOUCH_WAIT / 2;
        assert_eq!(rig.frame(&[]), Some(0.0), "50 ms after the release, the press may still be the pen's");
        assert_eq!(rig.frame(&[0.3]), Some(0.3), "and it is");
    }

    #[test]
    fn a_click_within_the_wait_for_a_pens_lift_leaves_no_reading_behind() {
        // A stroke of the pen, and a press within the wait for its lift.
        let pressed = || {
            let mut rig = Rig::reading();
            rig.down();
            rig.frame(&[0.5]);
            rig.up();
            rig.frame(&[]);
            rig.now += TOUCH_WAIT / 2;
            rig.down();
            assert_eq!(rig.frame(&[]), Some(0.0), "the press starts light");
            rig
        };
        let mut rig = pressed();
        rig.up();
        assert_eq!(rig.frame(&[]), Some(0.0), "this frame draws the click's end");
        rig.wait();
        assert_eq!(rig.frame(&[]), None, "neither a touch nor the lift came");
        rig.down();
        assert_eq!(rig.frame(&[]), None, "the next press draws as a mouse does");

        let mut rig = pressed();
        rig.now += TOUCH_WAIT / 2;
        rig.up();
        assert_eq!(rig.frame(&[]), Some(0.0), "the click ends as the wait does");
        rig.down();
        assert_eq!(rig.frame(&[]), None);

        let mut rig = pressed();
        rig.now += TOUCH_WAIT / 2;
        assert_eq!(rig.frame(&[]), Some(0.0), "the press outlasts the wait");
        rig.up();
        assert_eq!(rig.frame(&[]), Some(0.0));
        rig.wait();
        assert_eq!(rig.frame(&[]), None);

        let mut rig = pressed();
        rig.up();
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "the pen's lift");
        rig.wait();
        assert_eq!(rig.frame(&[]), Some(0.0), "the pen hovers, so its reading stays");
    }

    #[test]
    fn a_strokes_last_touch_read_by_a_slow_frame_waits_for_its_lift() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        rig.up();
        rig.down();
        rig.wait();
        assert_eq!(rig.frame(&[0.4]), Some(0.0), "the stroke's last touch");
        assert_eq!(rig.frame(&[]), Some(0.0), "its lift has not been read yet");
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "the lift");
        rig.wait();
        assert_eq!(rig.frame(&[]), None, "the mouse draws");
    }

    #[test]
    fn a_hovering_pen_keeps_its_reading_after_a_mouses_click() {
        let mut rig = Rig::reading();
        rig.frame(&[0.0]);
        rig.down();
        rig.up();
        rig.frame(&[]);
        rig.wait();
        assert_eq!(rig.frame(&[]), Some(0.0));
    }

    #[test]
    fn a_pens_touches_read_after_its_release_do_not_claim_the_next_press() {
        // A stroke of the pen, and then the mouse's press before the pen's last touches are read.
        let pressed = || {
            let mut rig = Rig::reading();
            rig.down();
            rig.frame(&[0.5]);
            rig.up();
            rig.down();
            assert_eq!(rig.frame(&[]), Some(0.0), "the press starts light, not at the stroke's pressure");
            rig
        };
        let mut rig = pressed();
        assert_eq!(rig.frame(&[0.4]), Some(0.0), "held back, so it does not wait in the source for the mouse's move");
        assert_eq!(rig.frame(&[0.2, 0.0]), Some(0.0), "the lift");
        rig.wait();
        assert_eq!(rig.frame(&[]), None, "the mouse draws");

        let mut rig = pressed();
        rig.wait();
        assert_eq!(rig.frame(&[0.4, 0.2, 0.0]), None, "read by a slow frame");

        let mut rig = pressed();
        rig.wait();
        assert_eq!(rig.frame(&[]), None, "nothing was read since the release");
        assert_eq!(rig.frame(&[0.0]), None, "a lift after the wait");
    }

    #[test]
    fn a_tap_read_after_its_release_does_not_claim_the_next_press() {
        let mut rig = Rig::reading();
        rig.down();
        rig.up();
        rig.down();
        rig.frame(&[]);
        rig.frame(&[0.6, 0.0]);
        rig.wait();
        assert_eq!(rig.frame(&[]), None, "the pen tapped, and the mouse draws");

        let mut rig = Rig::reading();
        rig.down();
        rig.up();
        rig.down();
        rig.frame(&[0.6, 0.0, 0.3]);
        rig.wait();
        assert_eq!(rig.frame(&[]), Some(0.3), "the pen touches again after its lift, so the second press is its own");
    }

    #[test]
    fn a_pens_second_press_keeps_its_pressure_when_no_lift_comes_between_the_two() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        rig.up();
        assert_eq!(rig.frame(&[0.05]), Some(0.05), "the driver ends the press before the pen is off the tablet");
        rig.down();
        assert_eq!(rig.frame(&[0.5]), Some(0.0), "it may be the first press's");
        rig.wait();
        assert_eq!(rig.frame(&[]), Some(0.5), "a touch that lasts is the press's own");
        assert_eq!(rig.frame(&[0.7]), Some(0.7));
        rig.up();
        assert_eq!(rig.frame(&[0.05]), Some(0.05));
        rig.wait();
        rig.frame(&[]);
        rig.down();
        assert_eq!(rig.frame(&[0.6]), Some(0.6), "a press long after the release waits for nothing");
        assert_eq!(rig.frame(&[0.0]), Some(0.0));
        rig.wait();
        assert_eq!(rig.frame(&[]), Some(0.0), "and stays the pen's");
    }

    #[test]
    fn a_pens_second_press_that_ends_between_two_slow_frames_keeps_its_pressure() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        rig.up();
        rig.down();
        rig.frame(&[]);
        rig.wait();
        rig.up();
        assert_eq!(rig.frame(&[0.5, 0.6]), Some(0.6), "its release does not start the wait again");
    }

    #[test]
    fn a_touch_read_long_after_its_press_was_drawn_does_not_wait_for_the_next_move() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        rig.up();
        assert_eq!(rig.frame(&[0.4]), Some(0.4), "this frame draws the release");
        assert_eq!(rig.frame(&[0.3]), Some(0.4), "and nothing is left to draw");
        assert_eq!(rig.frame(&[0.0]), Some(0.0), "the lift");
    }

    #[test]
    fn a_pen_that_touches_after_a_mouses_quick_click_draws_with_its_pressure() {
        let mut rig = Rig::reading();
        rig.down();
        rig.up();
        rig.frame(&[]);
        rig.down();
        rig.frame(&[0.4]);
        rig.wait();
        assert_eq!(rig.frame(&[]), Some(0.4), "the click left no lift to wait for");
    }

    #[test]
    fn the_app_coming_back_without_a_frame_away_chooses_the_reader_afresh() {
        let focused = egui::Event::WindowFocused;
        let touch = egui::Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(1),
            phase: egui::TouchPhase::Start,
            pos: egui::Pos2::ZERO,
            force: None,
        };
        assert_eq!(refocused(&[touch.clone(), focused(false), egui::Event::PointerGone, focused(true)]), Some(false));
        assert_eq!(refocused(&[focused(false), focused(true), touch]), Some(true));
        assert_eq!(refocused(&[focused(false)]), None, "a floating panel can have the focus");
        assert_eq!(refocused(&[focused(true), focused(false)]), None, "it left again");

        let mut rig = Rig::new();
        assert!(rig.pen_message(), "Windows Ink is on");
        rig.moved(false);
        rig.frame(&[]);
        assert_eq!(rig.tablet.asked, 0);
        rig.router.came_back(false);
        rig.frame(&[]);
        assert_eq!(rig.tablet.asked, 0, "the earlier mouse message says nothing about now");
        rig.moved(false);
        rig.frame(&[]);
        assert!(rig.tablet.open, "Windows Ink was turned off meanwhile");
        rig.router.came_back(false);
        assert!(rig.tablet.open && rig.router.route == Route::Wintab, "a pen's pointer message closes it");
    }

    #[test]
    fn a_pens_pointer_message_after_the_app_came_back_keeps_its_reader() {
        let mut rig = Rig::new();
        rig.moved(false);
        assert!(rig.pen_message(), "the pen's press after the focus came back");
        rig.router.came_back(true);
        rig.frame(&[]);
        assert_eq!((rig.tablet.asked, rig.router.route), (0, Route::Ink));
        rig.router.came_back(true);
        assert_eq!(rig.router.route, Route::Unknown, "a finger's touch chooses nothing");

        assert!(rig.pen_message(), "the pen that minimized the window");
        rig.router.came_back(false);
        assert_eq!(rig.router.route, Route::Unknown, "its message came before the focus left");
    }

    #[test]
    fn a_tap_that_brings_the_app_back_starts_light_after_a_pens_press() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        rig.up();
        rig.frame(&[0.0]);
        rig.frame_as(false);
        rig.down();
        assert_eq!(rig.frame(&[]), Some(0.0), "the context opens with the press");
        rig.wait();
        assert_eq!(rig.frame(&[]), None, "it was the mouse");
        rig.up();
        rig.frame(&[]);
        rig.frame_as(false);
        rig.down();
        assert_eq!(rig.frame(&[]), None, "after a mouse's press it starts as a mouse's");
    }

    #[test]
    fn a_tap_that_brings_the_app_back_keeps_the_pens_end_until_it_is_over() {
        let mut rig = Rig::reading();
        let mut eraser = PointerSample::new(0.5);
        eraser.eraser = true;
        rig.down();
        rig.tablet.queue.push(Some(eraser));
        rig.frame(&[]);
        rig.up();
        rig.frame_as(false);
        rig.down();
        rig.up();
        rig.frame(&[]);
        assert!(rig.pen.current().is_some_and(|sample| sample.eraser), "the eraser end made the press before");
        assert_eq!(rig.frame(&[]), None, "a short click without a reading leaves none behind");
    }

    #[test]
    fn a_wheel_at_zero_is_none_until_it_has_moved() {
        let mut rig = Rig::reading();
        let mut read = |wheel: f32, eraser: bool| {
            let mut sample = PointerSample::new(0.5);
            (sample.wheel, sample.eraser) = (Some(wheel), eraser);
            rig.tablet.queue.push(Some(sample));
            rig.frame(&[]);
            rig.pen.current().and_then(|sample| sample.wheel)
        };
        assert_eq!(read(0.0, false), None, "nothing says the wheel was used");
        assert_eq!(read(0.4, false), Some(0.4));
        assert_eq!(read(0.0, false), Some(0.0), "turned back to its end");
        assert_eq!(read(0.0, true), None, "the pen turned over");
    }

    #[test]
    fn the_eraser_end_and_a_pen_that_left_come_through() {
        let mut rig = Rig::reading();
        let mut eraser = PointerSample::new(0.0);
        eraser.eraser = true;
        rig.tablet.queue.push(Some(eraser));
        rig.frame(&[]);
        assert!(rig.pen.current().is_some_and(|sample| sample.eraser), "the pen turned over");
        rig.frame(&[0.0]);
        assert!(rig.pen.current().is_some_and(|sample| !sample.eraser), "and back");
        rig.tablet.queue.push(None);
        assert_eq!(rig.frame(&[]), None, "it left the tablet");
    }

    #[test]
    fn a_missing_driver_is_looked_for_once_until_the_app_comes_back() {
        let mut rig = Rig::new();
        rig.tablet.missing = true;
        for _ in 0..3 {
            rig.moved(false);
            assert_eq!(rig.frame(&[]), None);
        }
        assert_eq!(rig.tablet.asked, 1);
        assert_eq!(rig.router.route, Route::Unknown, "pointer messages are still written");
        rig.frame_as(false);
        rig.moved(false);
        rig.frame(&[]);
        assert_eq!(rig.tablet.asked, 2);
    }

    #[test]
    fn another_app_closes_the_context_and_ends_the_press() {
        let mut rig = Rig::reading();
        rig.down();
        rig.frame(&[0.5]);
        assert_eq!(rig.frame_as(false), None);
        assert!(!rig.tablet.open && rig.router.press.is_none() && rig.router.used);
        rig.frame(&[]);
        assert!(!rig.tablet.open, "it waits for a mouse message");
    }
}
