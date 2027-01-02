//! What the app does when Windows ends the session (a sign-out, a restart, a shutdown) or an installer
//! asks the app to close.
//!
//! Windows sends `WM_QUERYENDSESSION` to each top-level window and then `WM_ENDSESSION` with the
//! outcome, and allows about five seconds for each. The app agrees to the first at once, which is the
//! default answer, and asks nothing. The next frame then starts recovery copies in the background
//! ([`vectorcraft_ui_egui::VectorcraftApp::session_may_end`]). Once the session ends, the process can be stopped as soon as the
//! window has returned from `WM_ENDSESSION`. The window procedure here therefore runs a frame of the
//! app before it returns, and that frame writes the recovery copies
//! ([`vectorcraft_ui_egui::VectorcraftApp::session_ends`]). When the sign-out is canceled, the message says so and the app
//! goes on.
//!
//! Windows calls the window procedure directly for these messages. They are never in the thread's
//! message queue, so a hook on the event loop's messages does not see them.
//!
//! Window procedures have no safe API, hence the scoped `unsafe_code` allowance in `window`.

use super::session_end::{Ends, note};

/// `WM_QUERYENDSESSION` (`winuser.h`): whether the session or the app may end.
const WM_QUERYENDSESSION: u32 = 0x0011;
/// `WM_ENDSESSION` (`winuser.h`): whether the session ends (`wParam`) and why (`lParam`).
const WM_ENDSESSION: u32 = 0x0016;
/// A flag of `lParam`: an installer has to replace a file that the app uses, and only the app closes.
const ENDSESSION_CLOSEAPP: u32 = 0x0000_0001;
/// A flag of `lParam`: the user signs out.
const ENDSESSION_LOGOFF: u32 = 0x8000_0000;

/// What a window message says ends, if it says so.
fn ends(message: u32, wparam: usize, lparam: isize) -> Option<Ends> {
    if message != WM_ENDSESSION || wparam == 0 {
        return None;
    }
    // The flags are the low 32 bits, with or without the sign extended above them.
    let flags = lparam as u32;
    let only_app = flags & ENDSESSION_CLOSEAPP != 0 && flags & ENDSESSION_LOGOFF == 0;
    Some(if only_app { Ends::App } else { Ends::Session })
}

/// Notes what a window message says ends and runs a frame that takes it: with the first of `draws`
/// that leads to one. When none does (the event loop is in the middle of an event), the note stays
/// for the next frame. For a message that only asks, `soon` has a frame run after the answer.
fn received(message: u32, wparam: usize, lparam: isize, soon: &dyn Fn(), draws: [&dyn Fn(); 2]) {
    let note = note();
    if message == WM_QUERYENDSESSION {
        note.ask();
        soon();
        return;
    }
    let Some(ends) = ends(message, wparam, lparam) else { return };
    note.tell(ends);
    for draw in draws {
        if note.waits() {
            draw();
        }
    }
}

#[cfg(windows)]
pub(crate) use window::watch;

#[cfg(windows)]
#[allow(unsafe_code)]
mod window {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{RDW_INTERNALPAINT, RDW_UPDATENOW, RedrawWindow};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_NCDESTROY, WM_PAINT};

    /// Tells this subclass of a window from others with the same procedure, of which there are none.
    const ID: usize = 1;

    /// Watches the app's main window, which this thread created, for the end of the session.
    pub(crate) fn watch(hwnd: HWND) {
        // SAFETY: the window belongs to this thread, and `procedure` is a function of this executable
        // that takes itself off the window when the window is destroyed.
        if !unsafe { SetWindowSubclass(hwnd, Some(procedure), ID, 0) }.as_bool() {
            log::warn!("the end of the Windows session is not watched: unsaved changes keep their last periodic recovery copies");
        }
    }

    unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, id: usize, _: usize) -> LRESULT {
        // Windows puts a paint message in the queue. A minimized or hidden window can get none, and its next frame
        // comes as usual.
        let soon = || {
            // SAFETY: a window of this thread, without a rectangle or a region.
            let _ = unsafe { RedrawWindow(Some(hwnd), None, None, RDW_INTERNALPAINT) };
        };
        let redraw = || {
            // SAFETY: a window of this thread, redrawn as a whole without a rectangle or a region.
            let _ = unsafe { RedrawWindow(Some(hwnd), None, None, RDW_INTERNALPAINT | RDW_UPDATENOW) };
        };
        // A minimized or hidden window is not redrawn, but it runs the app's work of a frame.
        let paint = || {
            // SAFETY: a window of this thread, and `WM_PAINT` has no parameters.
            unsafe { SendMessageW(hwnd, WM_PAINT, None, None) };
        };
        super::received(message, wparam.0, lparam.0, &soon, [&redraw, &paint]);
        if message == WM_NCDESTROY {
            // SAFETY: the window is being destroyed, and this is the subclass `watch` added.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(procedure), id) };
        }
        // SAFETY: the message goes on to the window's other procedures as it was received.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use vectorcraft_ui_egui::VectorcraftApp;

    use super::*;
    use crate::session_end::in_frame;

    /// The sign-out flag as a 64-bit `lParam`, with and without its sign extended.
    const LOGOFF: [isize; 2] = [ENDSESSION_LOGOFF as isize, ENDSESSION_LOGOFF as i32 as isize];

    #[test]
    fn only_the_final_message_ends_the_session_or_the_app() {
        // (message, wParam, lParam, what ends)
        let rows = [
            (WM_QUERYENDSESSION, 0, 0, None),
            (WM_QUERYENDSESSION, 1, LOGOFF[0], None),
            (WM_ENDSESSION, 0, LOGOFF[0], None),
            (WM_ENDSESSION, 1, 0, Some(Ends::Session)),
            (WM_ENDSESSION, 1, LOGOFF[0], Some(Ends::Session)),
            (WM_ENDSESSION, 1, LOGOFF[1], Some(Ends::Session)),
            (WM_ENDSESSION, 1, 0x4000_0000, Some(Ends::Session)),
        ];
        for (message, wparam, lparam, expected) in rows {
            assert_eq!(ends(message, wparam, lparam), expected, "{message:#x} {wparam} {lparam:#x}");
        }
        assert_eq!(ends(WM_ENDSESSION, 1, 1), Some(Ends::App), "an installer's request");
        assert_eq!(ends(WM_ENDSESSION, 1, LOGOFF[0] | 1), Some(Ends::Session), "a sign-out during an installation");
    }

    /// A window that is redrawn runs one frame. One that is not redrawn (minimized) is sent the paint message. When
    /// neither runs a frame, the next frame takes the note.
    #[test]
    fn a_frame_takes_the_note_before_the_message_returns() {
        for (redraws, paints, calls) in [(true, true, [1, 0]), (false, true, [1, 1]), (false, false, [1, 1])] {
            let (count, taken) = ([Cell::new(0), Cell::new(0)], Cell::new(None));
            let draw = |way: usize, runs: bool| {
                count[way].set(count[way].get() + 1);
                if runs {
                    taken.set(note().take());
                }
            };
            received(WM_ENDSESSION, 1, 0, &|| panic!("the frame can't wait"), [&|| draw(0, redraws), &|| draw(1, paints)]);
            let runs = redraws || paints;
            assert_eq!((count.map(Cell::into_inner), taken.get()), (calls, runs.then_some(Ends::Session)), "{redraws} {paints}");
            assert_eq!(note().take(), (!runs).then_some(Ends::Session), "{redraws} {paints}: the next frame");
        }
    }

    /// The frame that runs for the message writes the copy of an unsaved drawing. It closes the window at the end of
    /// the session and leaves it open for an installer. A frame without a message does neither.
    #[test]
    fn the_frame_for_the_message_keeps_a_copy_and_closes_the_window_with_the_session() {
        use serde_json::json;
        use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore as _};
        for (lparam, closes) in [(0, true), (1, false)] {
            let store = std::sync::Arc::new(MemoryStore::default());
            let copies = || store.list().unwrap().iter().filter(|name| name.ends_with(".vectorcraft")).count();
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.session.recovery.set_store(store.clone());
            app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
            app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
            let ctx = egui::Context::default();
            let close_sent = || ctx.viewport(|window| window.commands.contains(&egui::ViewportCommand::Close));
            assert!(!in_frame(&mut app, &ctx), "{lparam}: no message");
            assert_eq!((copies(), close_sent()), (0, false), "{lparam}: no message");

            let (app, closed) = (std::cell::RefCell::new(app), Cell::new(None));
            let frame = || closed.set(Some(in_frame(&mut app.borrow_mut(), &ctx)));
            received(WM_ENDSESSION, 1, lparam, &|| (), [&frame, &frame]);
            assert_eq!((copies(), close_sent(), closed.get()), (1, closes, Some(closes)), "{lparam}");
        }
    }

    /// A store in memory that counts the documents written to it.
    #[derive(Default)]
    struct Counting {
        memory: vectorcraft_engine::cmd::recovery::MemoryStore,
        documents: std::sync::atomic::AtomicUsize,
    }

    impl vectorcraft_engine::cmd::recovery::RecoveryStore for Counting {
        fn list(&self) -> Result<Vec<String>, String> {
            self.memory.list()
        }
        fn read(&self, name: &str) -> Result<Vec<u8>, String> {
            self.memory.read(name)
        }
        fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
            if name.ends_with(".vectorcraft") {
                self.documents.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            self.memory.write(name, bytes)
        }
        fn remove(&self, name: &str) -> Result<(), String> {
            self.memory.remove(name)
        }
        fn location(&self) -> String {
            self.memory.location()
        }
        fn lock(&self, area: &str) -> Result<vectorcraft_engine::cmd::recovery::Lock, String> {
            self.memory.lock(area)
        }
    }

    /// The question whether the session may end runs no frame before it is answered. The next frame starts a copy of the
    /// changed document and closes nothing. The end of the session after it writes that copy no second time, and a
    /// canceled sign-out leaves the app open. Without changes, and with Data Recovery off, the question makes no copy.
    #[test]
    fn the_question_starts_copies_that_the_end_of_the_session_does_not_repeat() {
        use serde_json::json;
        use vectorcraft_ui_egui::recovery;
        for (edited, on, lparam, ends) in
            [(true, true, 0, true), (true, true, 0, false), (true, true, 1, true), (false, true, 0, true), (true, false, 0, false)]
        {
            let case = format!("edited: {edited}, Data Recovery: {on}, {lparam}, ends: {ends}");
            let store = std::sync::Arc::new(Counting::default());
            let written = || store.documents.load(std::sync::atomic::Ordering::SeqCst);
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.session.recovery.set_store(store.clone());
            app.recovery.store_wait = Some(std::time::Duration::from_secs(600));
            app.session.prefs.autosave_recovery = on;
            app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
            if edited {
                app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
            }
            recovery::frame(&mut app, 0.0);
            let ctx = egui::Context::default();
            let asked = Cell::new(0);
            let at_once = Cell::new(0);
            let draws = || at_once.set(at_once.get() + 1);
            received(WM_QUERYENDSESSION, 0, lparam, &|| asked.set(asked.get() + 1), [&draws, &draws]);
            assert_eq!((asked.get(), at_once.get(), written()), (1, 0, 0), "{case}: the question");

            assert!(!in_frame(&mut app, &ctx), "{case}: the frame after the question");
            recovery::frame(&mut app, 1.0);
            let copied = usize::from(edited && on);
            assert_eq!((written(), app.quits()), (copied, false), "{case}: the frame after the question");

            let (app, closed) = (std::cell::RefCell::new(app), Cell::new(None));
            let frame = || closed.set(Some(in_frame(&mut app.borrow_mut(), &ctx)));
            received(WM_ENDSESSION, usize::from(ends), lparam, &|| (), [&frame, &frame]);
            assert_eq!((written(), closed.get()), (copied, ends.then_some(lparam == 0)), "{case}: the outcome");
            recovery::frame(&mut app.borrow_mut(), 2.0);
            assert_eq!(written(), copied, "{case}: a later frame");
        }
    }

    /// The question does not take the place of an end that no frame has taken yet, and the end replaces the question.
    #[test]
    fn the_end_of_the_session_goes_before_the_question() {
        for messages in [[WM_ENDSESSION, WM_QUERYENDSESSION], [WM_QUERYENDSESSION, WM_ENDSESSION]] {
            for message in messages {
                received(message, 1, 0, &|| (), [&|| (), &|| ()]);
            }
            assert_eq!(note().take(), Some(Ends::Session), "{messages:?}");
        }
    }

    #[cfg(windows)]
    #[allow(unsafe_code)]
    mod of_a_window {
        use super::*;
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_PAINT,
        };
        use windows::core::w;

        thread_local! {
            /// What the frames of the test's window took.
            static FRAMES: Cell<Option<Ends>> = const { Cell::new(None) };
        }

        /// The window's own procedure: a paint message runs a frame, as the event loop's does.
        unsafe extern "system" fn frames(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
            if message == WM_PAINT {
                FRAMES.set(note().take());
            }
            // SAFETY: the message goes on as it was received.
            unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
        }

        /// The messages of a canceled sign-out, a sign-out and an installer, sent to a window of this test that is never
        /// shown: the frame has run when the message returns.
        #[test]
        fn the_window_runs_a_frame_before_it_returns_from_the_end_of_the_session() {
            // SAFETY: a system class, and a message-only window that this test destroys.
            let hwnd = unsafe {
                CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 1, 1, Some(HWND_MESSAGE), None, None, None)
            }
            .unwrap();
            // SAFETY: the window is this thread's, and `frames` outlives it.
            assert!(unsafe { SetWindowSubclass(hwnd, Some(frames), 1, 0) }.as_bool());
            watch(hwnd);
            let send = |message: u32, wparam: usize, lparam: isize| {
                // SAFETY: a window of this thread, and messages without pointers.
                let answer = unsafe { SendMessageW(hwnd, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) };
                (answer.0, FRAMES.take())
            };
            assert_eq!(send(WM_QUERYENDSESSION, 0, LOGOFF[0]), (1, None), "the app agrees at once");
            assert_eq!(note().take(), Some(Ends::Asked), "the question waits for the next frame");
            assert_eq!(send(WM_ENDSESSION, 0, LOGOFF[0]), (0, None), "the sign-out is canceled");
            assert_eq!(send(WM_ENDSESSION, 1, LOGOFF[0]), (0, Some(Ends::Session)));
            assert_eq!(send(WM_ENDSESSION, 1, 1), (0, Some(Ends::App)));
            // SAFETY: the window and the subclass added above.
            assert!(unsafe { RemoveWindowSubclass(hwnd, Some(frames), 1) }.as_bool());
            // SAFETY: the window created above, which nothing uses afterward.
            unsafe { DestroyWindow(hwnd) }.unwrap();
        }
    }
}
