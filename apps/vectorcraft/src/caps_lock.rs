//! Caps Lock on native Wayland (Linux), where the canvas shows the precise crosshair while it is on.
//!
//! macOS, Windows and an X server answer "is Caps Lock on" at any time. A Wayland compositor tells the
//! locked modifiers (`wl_keyboard.modifiers`, <https://wayland.app/protocols/wayland#wl_keyboard:event:modifiers>)
//! only to the client whose window has the keyboard, on that client's own connection. [`watch`] listens
//! there, and `craft::window::caps_lock`, which the canvas asks once a frame, then answers for the window.

use std::sync::Arc;

use craft::window::{CapsLockWatch, watch_caps_lock};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// Watches the Caps Lock state for the main `window`, and every other window on its connection, until the
/// watch is dropped. An X11 window (XWayland included) is asked from the X server, as without a watch.
/// `None` without a window, and when the compositor can't be reached: Caps Lock then reads as off.
pub fn watch<W>(window: Option<&Arc<W>>) -> Option<CapsLockWatch>
where
    W: HasWindowHandle + HasDisplayHandle + Send + Sync + 'static,
{
    match watch_caps_lock(Arc::clone(window?)) {
        Ok(watch) => Some(watch),
        Err(e) => {
            log::warn!("can't read Caps Lock on this Wayland window: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::ptr::NonNull;
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use craft::host::target::Backend;
    use wayland_client::protocol::wl_compositor::WlCompositor;
    use wayland_client::protocol::wl_registry::{self, WlRegistry};
    use wayland_client::protocol::wl_surface::WlSurface;
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
    use winit::raw_window_handle::{
        DisplayHandle, HandleError, RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle, WindowHandle,
    };

    use super::*;

    /// A compositor in this process, with a `wl_compositor` and one seat that has a keyboard. It handles
    /// requests and sends events only in [`Compositor::turn`].
    mod server {
        use std::os::unix::net::UnixStream;
        use std::sync::Arc;

        use wayland_server::backend::ClientData;
        use wayland_server::protocol::wl_compositor::{self, WlCompositor};
        use wayland_server::protocol::wl_keyboard::{self, WlKeyboard};
        use wayland_server::protocol::wl_seat::{self, Capability, WlSeat};
        use wayland_server::protocol::wl_surface::{self, WlSurface};
        use wayland_server::{Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New};

        #[derive(Default)]
        struct State {
            surface: Option<WlSurface>,
            keyboards: Vec<WlKeyboard>,
        }

        pub(super) struct Compositor {
            display: Display<State>,
            state: State,
        }

        struct Peer;
        impl ClientData for Peer {}

        impl Compositor {
            pub(super) fn new(stream: UnixStream) -> Self {
                let display = Display::<State>::new().expect("the compositor's display");
                let mut handle = display.handle();
                handle.create_global::<State, WlCompositor, ()>(1, ());
                handle.create_global::<State, WlSeat, ()>(5, ());
                handle.insert_client(stream, Arc::new(Peer)).expect("the app connects");
                Self { display, state: State::default() }
            }

            /// Handles the requests that have arrived and sends the events queued so far.
            pub(super) fn turn(&mut self) {
                self.display.dispatch_clients(&mut self.state).expect("the compositor reads the app's requests");
                self.display.flush_clients().expect("the compositor sends its events");
            }

            /// Closes the app's connection.
            pub(super) fn hang_up(&mut self) {
                self.display = Display::new().expect("the compositor's display");
            }

            /// Gives the app's surface the keyboard and tells it the `locked` modifiers.
            pub(super) fn focus(&mut self, locked: u32) {
                let surface = self.state.surface.as_ref().expect("the app has a surface");
                for keyboard in &self.state.keyboards {
                    keyboard.enter(1, surface, Vec::new());
                }
                self.modifiers(locked);
            }

            /// Tells the surface with the keyboard the `locked` modifiers.
            pub(super) fn modifiers(&mut self, locked: u32) {
                assert!(!self.state.keyboards.is_empty(), "the app listens to the seat's keyboard");
                for keyboard in &self.state.keyboards {
                    keyboard.modifiers(1, 0, 0, locked, 0);
                }
            }
        }

        impl GlobalDispatch<WlCompositor, ()> for State {
            fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<WlCompositor>, _: &(), init: &mut DataInit<'_, Self>) {
                init.init(new, ());
            }
        }

        impl GlobalDispatch<WlSeat, ()> for State {
            fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<WlSeat>, _: &(), init: &mut DataInit<'_, Self>) {
                init.init(new, ()).capabilities(Capability::Keyboard);
            }
        }

        impl Dispatch<WlCompositor, ()> for State {
            fn request(
                state: &mut Self,
                _: &Client,
                _: &WlCompositor,
                request: wl_compositor::Request,
                _: &(),
                _: &DisplayHandle,
                init: &mut DataInit<'_, Self>,
            ) {
                if let wl_compositor::Request::CreateSurface { id } = request {
                    state.surface = Some(init.init(id, ()));
                }
            }
        }

        impl Dispatch<WlSeat, ()> for State {
            fn request(
                state: &mut Self,
                _: &Client,
                _: &WlSeat,
                request: wl_seat::Request,
                _: &(),
                _: &DisplayHandle,
                init: &mut DataInit<'_, Self>,
            ) {
                if let wl_seat::Request::GetKeyboard { id } = request {
                    state.keyboards.push(init.init(id, ()));
                }
            }
        }

        impl Dispatch<WlSurface, ()> for State {
            fn request(
                _: &mut Self,
                _: &Client,
                _: &WlSurface,
                _: wl_surface::Request,
                _: &(),
                _: &DisplayHandle,
                _: &mut DataInit<'_, Self>,
            ) {
            }
        }

        impl Dispatch<WlKeyboard, ()> for State {
            fn request(
                _: &mut Self,
                _: &Client,
                _: &WlKeyboard,
                _: wl_keyboard::Request,
                _: &(),
                _: &DisplayHandle,
                _: &mut DataInit<'_, Self>,
            ) {
            }
        }
    }

    use server::Compositor;

    /// The app's window: a surface, and the queue that reads the socket as winit's does.
    struct TestWindow {
        connection: Connection,
        surface: WlSurface,
        queue: Mutex<EventQueue<Windowing>>,
    }

    /// The global name of `wl_compositor`.
    #[derive(Default)]
    struct Windowing(Option<u32>);

    impl Dispatch<WlRegistry, ()> for Windowing {
        fn event(state: &mut Self, _: &WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { name, interface, .. } = event
                && interface == WlCompositor::interface().name
            {
                state.0 = Some(name);
            }
        }
    }

    delegate_noop!(Windowing: ignore WlCompositor);
    delegate_noop!(Windowing: ignore WlSurface);

    impl TestWindow {
        fn open(socket: UnixStream) -> Arc<Self> {
            let connection = Connection::from_socket(socket).expect("the app's connection");
            let mut queue = connection.new_event_queue::<Windowing>();
            let registry = connection.display().get_registry(&queue.handle(), ());
            let mut windowing = Windowing::default();
            queue.roundtrip(&mut windowing).expect("the compositor lists its globals");
            let name = windowing.0.expect("wl_compositor");
            let surface = registry.bind::<WlCompositor, _, _>(name, 1, &queue.handle(), ()).create_surface(&queue.handle(), ());
            Arc::new(Self { connection, surface, queue: Mutex::new(queue) })
        }

        /// Takes in all the compositor has sent, as winit's loop does.
        fn read(&self) {
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            queue.roundtrip(&mut Windowing::default()).expect("the connection is open");
        }
    }

    impl HasWindowHandle for TestWindow {
        #[allow(unsafe_code)]
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let surface = NonNull::new(self.surface.id().as_ptr().cast()).ok_or(HandleError::Unavailable)?;
            // SAFETY: the surface's proxy lives as long as `self`, which the handle borrows.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Wayland(WaylandWindowHandle::new(surface))) })
        }
    }

    impl HasDisplayHandle for TestWindow {
        #[allow(unsafe_code)]
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            let display = NonNull::new(self.connection.backend().display_ptr().cast()).ok_or(HandleError::Unavailable)?;
            // SAFETY: the connection owns the display and lives as long as `self`, which the handle borrows.
            Ok(unsafe { DisplayHandle::borrow_raw(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display))) })
        }
    }

    /// Runs `app`, which waits for the compositor's answers, while `compositor` takes turns. After a
    /// minute it ends the connection, so an `app` that still waits fails instead of hanging the test.
    fn serve<T: Send>(compositor: &mut Compositor, app: impl FnOnce() -> T + Send) -> T {
        std::thread::scope(|scope| {
            let app = scope.spawn(app);
            let deadline = Instant::now() + Duration::from_secs(60);
            while !app.is_finished() {
                if Instant::now() >= deadline {
                    compositor.hang_up();
                    panic!("the app's side waited a minute for the compositor");
                }
                compositor.turn();
                std::thread::yield_now();
            }
            app.join().expect("the app's side ends")
        })
    }

    /// XKB's `Lock` modifier, and `Mod2`, which Num Lock sets.
    const LOCK: u32 = 1 << 1;
    const NUM_LOCK: u32 = 1 << 4;

    /// While the main window is watched, the state the canvas asks for on native Wayland is the one the
    /// compositor reports, and it is off again once the watch is dropped.
    #[test]
    fn the_canvas_reads_caps_lock_from_the_compositor_of_a_wayland_window() {
        let (app, peer) = UnixStream::pair().expect("a socket pair");
        let mut compositor = Compositor::new(peer);
        let (window, watching) = serve(&mut compositor, || {
            let window = TestWindow::open(app);
            let watching = watch(Some(&window));
            window.read();
            (window, watching)
        });
        let mut caps_lock = |change: &dyn Fn(&mut Compositor)| {
            change(&mut compositor);
            serve(&mut compositor, || window.read());
            craft::window::caps_lock(Backend::Wayland)
        };

        assert!(!caps_lock(&|_| {}), "off before the window has the keyboard");
        assert!(caps_lock(&|c| c.focus(LOCK | NUM_LOCK)), "Caps Lock was on when the window got the keyboard");
        assert!(!caps_lock(&|c| c.modifiers(NUM_LOCK)), "Caps Lock turned off, and Num Lock stays on");
        assert!(caps_lock(&|c| c.modifiers(LOCK)), "Caps Lock turned on");
        drop(watching);
        assert!(!craft::window::caps_lock(Backend::Wayland), "no watch, no state");
    }

    /// A compositor that has gone ends the watch, not the app's start.
    #[test]
    fn a_window_whose_compositor_is_gone_starts_without_a_watch() {
        let (app, peer) = UnixStream::pair().expect("a socket pair");
        let mut compositor = Compositor::new(peer);
        let window = serve(&mut compositor, || TestWindow::open(app));
        compositor.hang_up();
        assert!(watch(Some(&window)).is_none());
        assert!(watch::<TestWindow>(None).is_none(), "no window");
    }
}
