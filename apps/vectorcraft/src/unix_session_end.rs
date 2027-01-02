//! What the app does when Linux or a BSD ends the session (a sign-out, a restart, a shutdown), when the
//! terminal it was started from closes, and when the X server goes away.
//!
//! The session's manager sends `SIGTERM`, a closed terminal sends `SIGHUP`, and Ctrl+C in the terminal
//! sends `SIGINT`. By default each of them ends the process at once. The handler here writes one byte to
//! a pipe, which is among the few things a handler may do (`signal-safety(7)`). A thread reads the byte,
//! leaves the note that the session ends and asks for a frame, which writes the recovery copies and closes
//! the window (`session_end`).
//!
//! The manager can send `SIGHUP` right after `SIGTERM` (`SendSIGHUP=`, `systemd.kill(5)`), and a closing
//! terminal can send `SIGHUP` twice, so a `SIGHUP` never cuts the copies short. A second Ctrl+C or a
//! second `SIGTERM` ends the app at once, also when its interface does not answer.
//!
//! The signals are not blocked, and a handler does not pass on to another program, so programs that the
//! app starts treat them as usual.
//!
//! Xlib ends the process when the connection to the X server breaks, unless the display has a handler for
//! that (`XSetIOErrorExitHandler(3)`). With the handlers here the event loop ends instead
//! (`linux_stylus`), and eframe closes the app, which writes the recovery copies.
//!
//! Signal handlers and Xlib have no safe API in the app's dependencies, hence the `unsafe_code` allowance.
#![allow(unsafe_code)]

use std::io::Read;
use std::os::fd::IntoRawFd as _;
use std::sync::atomic::{AtomicI32, Ordering};

use super::session_end::{Ends, Note};

const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT];

/// The signals that arrived, each as its [`bit`].
static SEEN: AtomicI32 = AtomicI32::new(0);
/// The end of the pipe that [`received`] writes to. It stays open as long as the process runs.
static PIPE: AtomicI32 = AtomicI32::new(-1);

/// Leaves `note` and then calls `wake`, which asks for a frame, once a signal ends the session. A signal
/// that the app was started to ignore (`nohup`) or that has a handler already stays as it is.
pub(crate) fn watch(note: Note, wake: impl Fn() + Send + 'static) {
    if let Err(e) = start(note, wake) {
        log::warn!("the end of the session is not watched: unsaved changes keep their last periodic recovery copies: {e}");
    }
}

fn start(note: Note, wake: impl Fn() + Send + 'static) -> std::io::Result<()> {
    let (reader, writer) = std::io::pipe()?;
    std::thread::Builder::new().name("session-end".into()).spawn(move || tell(reader, &note, wake))?;
    PIPE.store(writer.into_raw_fd(), Ordering::SeqCst);
    SIGNALS.into_iter().try_for_each(handle)
}

/// Waits for the byte of a signal, leaves `note` and calls `wake`. A pipe that closes without a byte says
/// nothing.
fn tell(mut reader: impl Read, note: &Note, wake: impl Fn()) {
    if reader.read_exact(&mut [0]).is_ok() {
        note.tell(Ends::Session);
        wake();
    }
}

/// Has [`received`] handle `signal`, when the system's default is in force for it.
fn handle(signal: libc::c_int) -> std::io::Result<()> {
    // SAFETY: a `sigaction` of zeros is valid: the default action, no flags and no mask.
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: without a new action the call only writes the current one.
    if unsafe { libc::sigaction(signal, std::ptr::null(), &mut current) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if current.sa_sigaction != libc::SIG_DFL {
        return Ok(());
    }
    // SAFETY: as above.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = received as *const () as libc::sighandler_t;
    // System calls that the signal interrupts on other threads go on.
    action.sa_flags = libc::SA_RESTART;
    // SAFETY: `received` is a function of this program with the signature that the flags ask for, and it
    // only does what a handler may do.
    if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The handler. It runs on any thread, in the middle of anything.
extern "C" fn received(signal: libc::c_int) {
    match SEEN.fetch_or(bit(signal), Ordering::SeqCst) {
        0 => {
            let byte = 0_u8;
            // SAFETY: one byte of this stack, to a pipe that nothing closes. Only the first signal writes,
            // so the pipe has room and the call does not wait.
            unsafe { libc::write(PIPE.load(Ordering::SeqCst), std::ptr::from_ref(&byte).cast(), 1) };
        }
        before if ends_at_once(before, signal) => {
            // SAFETY: both calls are allowed in a handler. The raised signal waits until the handler
            // returns and then ends the process.
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            }
        }
        _ => {}
    }
}

/// The bit of `signal` in [`SEEN`]. Each of [`SIGNALS`] has a number below 31.
const fn bit(signal: libc::c_int) -> i32 {
    1 << signal
}

/// Does `signal`, which arrives after the signals `before` ([`SEEN`]), end the app without its copies?
fn ends_at_once(before: i32, signal: libc::c_int) -> bool {
    signal == libc::SIGINT || (signal == libc::SIGTERM && before & bit(libc::SIGTERM) != 0)
}

#[cfg(target_os = "linux")]
pub(crate) use display::{gone as display_gone, watch as watch_display};

#[cfg(target_os = "linux")]
mod display {
    use std::ffi::{CStr, c_int, c_void};
    use std::sync::atomic::{AtomicBool, Ordering};

    use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

    type OnError = unsafe extern "C" fn(*mut c_void) -> c_int;
    type OnExit = unsafe extern "C" fn(*mut c_void, *mut c_void);
    /// `XSetIOErrorHandler`.
    type SetOnError = unsafe extern "C" fn(Option<OnError>) -> Option<OnError>;
    /// `XSetIOErrorExitHandler`.
    type SetOnExit = unsafe extern "C" fn(*mut c_void, Option<OnExit>, *mut c_void);

    /// Whether the connection to the X server broke.
    static GONE: AtomicBool = AtomicBool::new(false);

    /// Did the connection to the X server break? Its windows can't be drawn or answered any more.
    pub(crate) fn gone() -> bool {
        GONE.load(Ordering::SeqCst)
    }

    unsafe extern "C" fn on_error(_: *mut c_void) -> c_int {
        GONE.store(true, Ordering::SeqCst);
        0
    }

    /// Returns, so Xlib does not end the process.
    unsafe extern "C" fn on_exit(_: *mut c_void, _: *mut c_void) {
        GONE.store(true, Ordering::SeqCst);
    }

    /// Notes when the connection of an X11 event loop breaks ([`gone`]). Other event loops report it themselves.
    pub(crate) fn watch(event_loop: &impl HasDisplayHandle) {
        let Ok(RawDisplayHandle::Xlib(handle)) = event_loop.display_handle().map(|h| h.as_raw()) else { return };
        let Some(display) = handle.display else { return };
        if !set_handlers(display.as_ptr()) {
            log::warn!("the end of the X server is not watched: unsaved changes keep their last periodic recovery copies then");
        }
    }

    /// Sets both handlers → whether this Xlib has them. Xlib calls the first for the broken connection and
    /// then the second, in whose place it ends the process.
    fn set_handlers(display: *mut c_void) -> bool {
        // SAFETY: the name is a C string. winit has loaded the library, which stays loaded.
        let xlib = unsafe { libc::dlopen(c"libX11.so.6".as_ptr(), libc::RTLD_NOW) };
        if xlib.is_null() {
            return false;
        }
        // SAFETY: an open library and a C string.
        let find = |name: &CStr| unsafe { libc::dlsym(xlib, name.as_ptr()) };
        let (set_on_error, set_on_exit) = (find(c"XSetIOErrorHandler"), find(c"XSetIOErrorExitHandler"));
        if set_on_error.is_null() || set_on_exit.is_null() {
            return false;
        }
        // SAFETY: the two functions have these signatures (`XSetErrorHandler(3)`), and `display` is the
        // open display of the event loop. The handlers are functions of this program.
        unsafe {
            std::mem::transmute::<*mut c_void, SetOnError>(set_on_error)(Some(on_error));
            std::mem::transmute::<*mut c_void, SetOnExit>(set_on_exit)(display, Some(on_exit), std::ptr::null_mut());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::channel;

    use serde_json::json;
    use vectorcraft_engine::cmd::recovery::{FolderStore, RecoveryStore as _};
    use vectorcraft_ui_egui::VectorcraftApp;

    use super::*;
    use crate::session_end;

    #[test]
    fn only_a_signal_that_a_person_repeats_ends_the_app_at_once() {
        let (term, hup, int) = (libc::SIGTERM, libc::SIGHUP, libc::SIGINT);
        // (the signals before, the next one, whether the app ends at once)
        let rows: [(&[libc::c_int], _, _); _] = [
            (&[term], hup, false),
            (&[hup], hup, false),
            (&[int], hup, false),
            (&[term, hup], hup, false),
            (&[hup], term, false),
            (&[int], term, false),
            (&[term], term, true),
            (&[hup, term], term, true),
            (&[int], int, true),
            (&[term], int, true),
        ];
        for (before, next, ends) in rows {
            let seen = before.iter().fold(0, |seen, signal| seen | bit(*signal));
            assert_eq!(ends_at_once(seen, next), ends, "{before:?} {next}");
        }
    }

    /// The thread leaves the note before it asks for the frame. Without a byte it does neither.
    #[test]
    fn a_byte_in_the_pipe_leaves_the_note_and_then_asks_for_a_frame() {
        for (bytes, told) in [(&b"\0"[..], Some(Ends::Session)), (&b""[..], None)] {
            let (note, seen) = (Note::default(), std::cell::RefCell::new(vec![]));
            tell(bytes, &note, || seen.borrow_mut().push(note.take()));
            assert_eq!(seen.into_inner(), Vec::from_iter(told.map(Some)), "{bytes:?}");
        }
    }

    /// Set in the copy of the test program that [`start_copy`] starts: what that copy does.
    const COPY: &str = "VECTORCRAFT_TEST_SIGNALS";
    /// The recovery folder of the copy.
    const FOLDER: &str = "VECTORCRAFT_TEST_SIGNALS_FOLDER";

    /// A copy of the test program that runs the test `name` with `does`, once it has printed `ready`.
    fn start_copy(name: &str, does: &str, folder: &std::path::Path) -> (Child, BufReader<std::process::ChildStdout>) {
        let (_, module) = module_path!().split_once("::").unwrap();
        let mut copy = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
            .env(COPY, does)
            .env(FOLDER, folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(copy.stdout.take().unwrap());
        wait_for(&mut lines, "ready");
        (copy, lines)
    }

    /// Reads up to the line `line`.
    fn wait_for(lines: &mut impl std::io::BufRead, line: &str) {
        let mut before = String::new();
        loop {
            let start = before.len();
            assert_ne!(lines.read_line(&mut before).unwrap(), 0, "no line {line:?}: {before}");
            if before[start..].trim_end() == line {
                return;
            }
        }
    }

    fn print_line(line: &str) {
        let mut out = std::io::stdout();
        write!(out, "\n{line}\n").unwrap();
        out.flush().unwrap();
    }

    fn send(copy: &Child, signal: libc::c_int) {
        // SAFETY: the process is a child of this one that was not waited for, so the number is still its own.
        assert_eq!(unsafe { libc::kill(libc::pid_t::try_from(copy.id()).unwrap(), signal) }, 0);
    }

    /// What the copy does in [`a_signal_keeps_a_copy_and_ends_the_app_normally`]: the app with an unsaved drawing,
    /// whose next frame runs when the thread asks for it.
    fn run_app(folder: &str) {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.recovery.set_store(std::sync::Arc::new(FolderStore::new(folder)));
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
        let ctx = egui::Context::default();
        assert!(!session_end::in_frame(&mut app, &ctx), "no signal");
        let (wake, woken) = channel();
        watch(session_end::note(), move || wake.send(()).unwrap());
        print_line("ready");
        woken.recv().unwrap();
        assert!(session_end::in_frame(&mut app, &ctx), "the window closes");
    }

    #[test]
    fn a_signal_keeps_a_copy_and_ends_the_app_normally() {
        if std::env::var_os(COPY).is_some() {
            return run_app(&std::env::var(FOLDER).unwrap());
        }
        for signal in SIGNALS {
            let folder = tempfile::tempdir().unwrap();
            let copies = || FolderStore::new(folder.path()).list().unwrap().into_iter().filter(|name| name.ends_with(".vectorcraft")).count();
            let (copy, mut lines) = start_copy("a_signal_keeps_a_copy_and_ends_the_app_normally", "app", folder.path());
            assert_eq!(copies(), 0, "{signal}");
            send(&copy, signal);
            let mut printed = String::new();
            lines.read_to_string(&mut printed).unwrap();
            let ended = copy.wait_with_output().unwrap().status;
            assert!(ended.success(), "{signal}: {ended} {printed}");
            assert_eq!(copies(), 1, "{signal}");
        }
    }

    /// What the copy does in [`a_second_signal_ends_an_app_that_does_not_answer`]: nothing after the first signal, until
    /// its input closes.
    fn hang(ignores: Option<libc::c_int>) {
        if let Some(signal) = ignores {
            // SAFETY: the process has one test and no handler for the signal.
            unsafe { libc::signal(signal, libc::SIG_IGN) };
        }
        watch(Note::default(), || print_line("told"));
        print_line("ready");
        std::io::stdin().read_to_end(&mut vec![]).unwrap();
    }

    #[test]
    fn a_second_signal_ends_an_app_that_does_not_answer() {
        if let Some(does) = std::env::var_os(COPY) {
            return hang((does == "nohup").then_some(libc::SIGHUP));
        }
        let name = "a_second_signal_ends_an_app_that_does_not_answer";
        let (term, hup, int) = (libc::SIGTERM, libc::SIGHUP, libc::SIGINT);
        // (the first signal, the next one, the signal that ends the app)
        for (first, next, ends) in [(int, int, Some(int)), (term, term, Some(term)), (term, hup, None)] {
            let (mut copy, mut lines) = start_copy(name, "hang", std::path::Path::new(""));
            send(&copy, first);
            wait_for(&mut lines, "told");
            send(&copy, next);
            // Closes the input of the copy, which ends it when the signal did not.
            drop(copy.stdin.take());
            lines.read_to_string(&mut String::new()).unwrap();
            let ended = copy.wait().unwrap();
            assert_eq!((ended.signal(), ended.success()), (ends, ends.is_none()), "{first} {next}");
        }
        // Started to ignore the signal of the terminal: the next signal is the first one that the app is told.
        let (mut copy, mut lines) = start_copy(name, "nohup", std::path::Path::new(""));
        send(&copy, hup);
        send(&copy, term);
        wait_for(&mut lines, "told");
        send(&copy, term);
        drop(copy.stdin.take());
        lines.read_to_string(&mut String::new()).unwrap();
        assert_eq!(copy.wait().unwrap().signal(), Some(term));
    }
}
