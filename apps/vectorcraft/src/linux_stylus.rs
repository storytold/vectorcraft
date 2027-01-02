//! The event loop of the app on Linux and the BSDs.
//!
//! Pen tablets: winit reports barrel buttons as [`winit::event::MouseButton::Other`]
//! (for example `BTN_STYLUS`), and egui-winit drops those before they reach the UI (#3632).
//!
//! The app therefore runs eframe through its own event loop, where eframe logs the error that ends
//! the run and doesn't return it. [`End`] notices that the run ended that way.
//!
//! The loop also ends when the X server goes away (`unix_session_end`).

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use eframe::AppCreator;
use winit::application::ApplicationHandler;
use winit::error::{EventLoopError, OsError};
use winit::event::{DeviceEvent, DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::platform::x11::ActiveEventLoopExtX11 as _;
use winit::window::{Window, WindowId};

use eframe::UserEvent;

use super::unix_session_end::{ask_display_gone, display_gone, watch_display};

/// `BTN_STYLUS` and neighbours (`linux/input-event-codes.h`): pen barrel buttons Wayland passes
/// through the pointer protocol as non-standard mouse buttons.
const BTN_STYLUS: u16 = 0x014b;
const BTN_STYLUS2: u16 = 0x014c;
const BTN_STYLUS3: u16 = 0x014d;

/// Whether the app was told that its window closes ([`eframe::App::on_exit`]).
static APP_CLOSED: AtomicBool = AtomicBool::new(false);

/// The app's window closes: the event loop's end after this is not a failure.
pub fn app_closed() {
    APP_CLOSED.store(true, Ordering::Relaxed);
}

/// eframe ended the event loop because the graphics could not show or draw the window. eframe logged
/// the reason.
#[derive(Debug)]
pub struct WindowFailed;

impl std::fmt::Display for WindowFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the window failed with the error logged before this one")
    }
}

impl std::error::Error for WindowFailed {}

/// How the event loop ended. eframe closes the app before it ends the loop, except when an error
/// ends the run: then it ends the loop first.
#[derive(Default)]
struct End {
    /// Whether the app was still open when eframe ended the loop, once it has.
    window_failed: Option<bool>,
    /// Whether eframe got as far as creating the app, which it does once the graphics have started.
    started: Rc<Cell<bool>>,
    /// Why the app could not be created.
    creation: Rc<RefCell<Option<String>>>,
    /// Why the X server creates no window.
    no_window: Option<OsError>,
}

impl End {
    /// `creator`, noting that it ran and keeping its error for [`Self::result`].
    fn watch<'a>(&self, creator: AppCreator<'a>) -> AppCreator<'a> {
        let (started, creation) = (self.started.clone(), self.creation.clone());
        Box::new(move |cc| {
            started.set(true);
            creator(cc).inspect_err(|e| *creation.borrow_mut() = Some(e.to_string()))
        })
    }

    /// After eframe handled an event: whether the loop is now ending, and whether the app was closed.
    /// True when the run just failed before the app was created: the window system or the graphics
    /// can be the cause.
    fn note(&mut self, ending: bool, app_closed: bool) -> bool {
        if !ending || self.window_failed.is_some() {
            return false;
        }
        self.window_failed = Some(!app_closed);
        !app_closed && !self.started.get()
    }

    /// The result [`eframe::run_native`] would return, with [`WindowFailed`] for the errors of the
    /// graphics, which eframe only logs.
    fn result(self) -> eframe::Result {
        if let Some(why) = self.creation.take() {
            return Err(eframe::Error::AppCreation(why.into()));
        }
        if let Some(why) = self.no_window {
            return Err(eframe::Error::Winit(why));
        }
        if self.window_failed == Some(true) {
            return Err(eframe::Error::AppCreation(Box::new(WindowFailed)));
        }
        Ok(())
    }
}

/// Like [`eframe::run_native`], but turns pen barrel buttons into mouse buttons egui understands.
/// An error of the window's graphics is [`WindowFailed`] in an [`eframe::Error::AppCreation`].
pub fn run_native(app_name: &str, mut native_options: eframe::NativeOptions, app_creator: AppCreator<'_>) -> eframe::Result {
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    if let Some(hook) = native_options.event_loop_builder.take() {
        hook(&mut builder);
    }
    let event_loop = builder.build().map_err(eframe::Error::WinitEventLoop)?;
    let proxy = event_loop.create_proxy();
    watch_display(&event_loop, move || {
        // Any event will do: an idle loop calls [`Forwarder::forward`] only for one. Without a loop there is nothing to wake.
        let _ = proxy.send_event(UserEvent::RequestRepaint { viewport_id: egui::ViewportId::ROOT, when: Instant::now(), cumulative_pass_nr: 0 });
    });
    event_loop.set_control_flow(ControlFlow::Poll);
    let end = End::default();
    let inner = eframe::create_native(app_name, native_options, end.watch(app_creator), &event_loop);
    let mut app = Forwarder { inner, end };
    event_loop.run_app(&mut app).map_err(eframe::Error::WinitEventLoop)?;
    if display_gone() {
        // The same error as for a compositor that went away. The graphics did not fail.
        return Err(eframe::Error::WinitEventLoop(EventLoopError::ExitFailure(1)));
    }
    app.end.result()
}

/// Runs `handle` → whether it panicked while the X server is gone, as `gone` tells: winit panics when some of its
/// requests for a window can't be sent. Any other panic goes on.
fn fails_without_display(handle: impl FnOnce(), gone: impl FnOnce() -> bool) -> bool {
    let Err(panic) = catch_unwind(AssertUnwindSafe(handle)) else { return false };
    if !gone() {
        resume_unwind(panic);
    }
    log::warn!("the X server went away: {}", vectorcraft_engine::guard::panic_message(panic.as_ref()));
    true
}

struct Forwarder<'a> {
    inner: eframe::EframeWinitApplication<'a>,
    end: End,
}

impl<'a> Forwarder<'a> {
    /// Has eframe handle an event. Once the X server is gone, the loop ends instead, and eframe closes the app
    /// ([`ApplicationHandler::exiting`]).
    fn forward(&mut self, event_loop: &ActiveEventLoop, handle: impl FnOnce(&mut eframe::EframeWinitApplication<'a>)) {
        if display_gone() {
            event_loop.exit();
            return;
        }
        let inner = &mut self.inner;
        if fails_without_display(|| handle(inner), || ask_display_gone(event_loop)) {
            event_loop.exit();
            return;
        }
        self.handled(event_loop);
    }

    /// After eframe handled an event: note whether it ended the loop ([`End::note`]). When that was
    /// before the graphics started, a hidden window tells whether the X server creates windows at
    /// all; the graphics failed when it does. On Wayland a new window waits for the compositor, so
    /// none is made there, and the failure counts as one of the graphics.
    fn handled(&mut self, event_loop: &ActiveEventLoop) {
        if self.end.note(event_loop.exiting(), APP_CLOSED.load(Ordering::Relaxed)) && event_loop.is_x11() {
            self.end.no_window = event_loop.create_window(Window::default_attributes().with_visible(false)).err();
        }
    }
}

impl ApplicationHandler<UserEvent> for Forwarder<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.forward(event_loop, |inner| inner.resumed(event_loop));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, window_id: WindowId, event: WindowEvent) {
        self.forward(event_loop, |inner| inner.window_event(event_loop, window_id, map_window_event(event)));
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.forward(event_loop, |inner| inner.new_events(event_loop, cause));
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        self.forward(event_loop, |inner| inner.user_event(event_loop, event));
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, device_id: DeviceId, event: DeviceEvent) {
        self.forward(event_loop, |inner| inner.device_event(event_loop, device_id, event));
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.forward(event_loop, |inner| inner.about_to_wait(event_loop));
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.forward(event_loop, |inner| inner.suspended(event_loop));
    }

    // The loop has ended, and eframe closes an app that is still open.
    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.inner.exiting(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.inner.memory_warning(event_loop);
    }
}

/// Map a tablet button code winit labels `MouseButton::Other` to a standard mouse button.
pub(crate) fn map_tablet_button(code: u16) -> Option<winit::event::MouseButton> {
    use winit::event::MouseButton;
    match code {
        BTN_STYLUS | BTN_STYLUS2 => Some(MouseButton::Right),
        BTN_STYLUS3 => Some(MouseButton::Middle),
        _ => None,
    }
}

fn map_window_event(event: WindowEvent) -> WindowEvent {
    if let WindowEvent::MouseInput { device_id, state, button: winit::event::MouseButton::Other(code), .. } = event
        && let Some(button) = map_tablet_button(code)
    {
        WindowEvent::MouseInput { device_id, state, button }
    } else {
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::event::{ElementState, MouseButton};

    #[test]
    fn stylus_barrel_buttons_become_secondary_clicks() {
        assert_eq!(map_tablet_button(BTN_STYLUS), Some(MouseButton::Right));
        assert_eq!(map_tablet_button(BTN_STYLUS2), Some(MouseButton::Right));
        assert_eq!(map_tablet_button(BTN_STYLUS3), Some(MouseButton::Middle));
        assert_eq!(map_tablet_button(0x110), None);
    }

    #[test]
    fn window_mouse_input_is_remapped_before_eframe() {
        let device_id = winit::event::DeviceId::dummy();
        let press = WindowEvent::MouseInput { device_id, state: ElementState::Pressed, button: MouseButton::Other(BTN_STYLUS) };
        let mapped = map_window_event(press);
        assert!(matches!(mapped, WindowEvent::MouseInput { button: MouseButton::Right, state: ElementState::Pressed, .. }));
        let release = map_window_event(WindowEvent::MouseInput { device_id, state: ElementState::Released, button: MouseButton::Other(BTN_STYLUS2) });
        assert!(matches!(release, WindowEvent::MouseInput { button: MouseButton::Right, state: ElementState::Released, .. }));
    }

    /// Without a graphics driver, eframe ended the loop as the window opened and `run_native`
    /// returned `Ok`: the app ended with exit code 0 and didn't try the software renderer.
    #[test]
    fn a_loop_that_ends_with_the_app_open_is_a_failure_of_the_window() {
        let mut failed = End::default();
        assert!(!failed.note(false, false));
        assert!(failed.note(true, false), "the window system can be the cause");
        // eframe closes the app as the loop ends.
        assert!(!failed.note(true, true));
        let Err(eframe::Error::AppCreation(e)) = failed.result() else { panic!("the failure is not returned") };
        assert!(e.is::<WindowFailed>(), "{e}");
        // Once the app was created, only the graphics can fail this way.
        let mut drawing = End::default();
        drawing.started.set(true);
        assert!(!drawing.note(true, false));
        assert!(matches!(drawing.result(), Err(eframe::Error::AppCreation(e)) if e.is::<WindowFailed>()));
        // A normal quit closes the app first, and events may follow before the loop ends.
        let mut closed = End::default();
        assert!(!closed.note(false, true));
        assert!(!closed.note(true, true));
        if let Err(e) = closed.result() {
            panic!("a normal quit is an error: {e}");
        }
    }

    #[test]
    fn a_panic_ends_the_loop_only_when_the_x_server_is_gone() {
        assert!(!fails_without_display(|| {}, || panic!("asked after an event that was handled")));
        assert!(fails_without_display(|| panic!("no window"), || true));
        let other = catch_unwind(|| fails_without_display(|| panic!("a fault of the app"), || false)).unwrap_err();
        assert_eq!(vectorcraft_engine::guard::panic_message(other.as_ref()), "a fault of the app");
    }

    #[test]
    fn an_app_that_could_not_be_created_keeps_its_own_error() {
        let mut end = End::default();
        *end.creation.borrow_mut() = Some("no fonts".into());
        end.started.set(true);
        assert!(!end.note(true, false));
        let Err(eframe::Error::AppCreation(e)) = end.result() else { panic!("the failure is not returned") };
        assert_eq!(e.to_string(), "no fonts");
        assert!(!e.is::<WindowFailed>(), "a failure of the app counts as one of the window");
    }
}
