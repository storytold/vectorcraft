//! The X11 CLIPBOARD selection with every format of a Copy at once (`Owner`, on Linux), and reads of the
//! formats arboard does not read, SVG and PDF among them ([`Reader`]). arboard's X11 backend owns the
//! selection with one format, the text or else the PNG. BSD uses only the reader's type query
//! outside tests.
//!
//! The owner answers `TARGETS`, `TIMESTAMP`, `MULTIPLE` and each type it offers, on a connection
//! and a hidden window of its own, on its own thread. Data larger than one request can carry goes in
//! pieces (`INCR`, ICCCM section 2.7.2). When the app drops the owner while it still holds the
//! selection, it asks the clipboard manager to save the formats (`SAVE_TARGETS` on
//! `CLIPBOARD_MANAGER`) and serves the manager's requests for at most five seconds.

#[cfg(any(target_os = "linux", test))]
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
#[cfg(any(target_os = "linux", test))]
use std::os::unix::net::UnixStream;
#[cfg(any(target_os = "linux", test))]
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
#[cfg(any(target_os = "linux", test))]
use std::sync::{Arc, Condvar, Mutex, PoisonError};
#[cfg(any(target_os = "linux", test))]
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec};
use x11rb::connection::Connection;
#[cfg(any(target_os = "linux", test))]
use x11rb::connection::RequestConnection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, Property, Window, WindowClass};
#[cfg(any(target_os = "linux", test))]
use x11rb::protocol::xproto::{ChangeWindowAttributesAux, PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Timestamp};
use x11rb::rust_connection::RustConnection;
#[cfg(any(target_os = "linux", test))]
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE};

/// How long the owner serves the clipboard manager's requests after asking it to save the formats.
#[cfg(any(target_os = "linux", test))]
const HANDOVER_WAIT: Duration = Duration::from_secs(5);
/// How long a transfer in pieces may go without the app that pastes asking for the next piece.
#[cfg(any(target_os = "linux", test))]
const PIECE_WAIT: Duration = Duration::from_secs(10);
/// The largest piece sent in one request, VectorCraft's own limit: smaller pieces when the server
/// takes smaller requests.
#[cfg(any(target_os = "linux", test))]
const MAX_PIECE: usize = 256 << 10;
/// The most pairs of a `MULTIPLE` request answered (untrusted data).
#[cfg(any(target_os = "linux", test))]
const MAX_PAIRS: usize = 64;
/// The most targets of another owner's `TARGETS` list kept (untrusted data).
const MAX_TARGETS: u32 = 256;
/// The property a reader's conversions arrive in.
const PASTE_PROPERTY: &[u8] = b"VECTORCRAFT_CLIPBOARD";

/// The atoms the owner and the reader use.
#[derive(Clone, Copy, Debug)]
struct Atoms {
    clipboard: Atom,
    targets: Atom,
    #[cfg(any(target_os = "linux", test))]
    timestamp: Atom,
    #[cfg(any(target_os = "linux", test))]
    multiple: Atom,
    incr: Atom,
    #[cfg(any(target_os = "linux", test))]
    atom_pair: Atom,
    #[cfg(any(target_os = "linux", test))]
    manager: Atom,
    #[cfg(any(target_os = "linux", test))]
    save_targets: Atom,
    property: Atom,
}

fn atom(conn: &RustConnection, name: &[u8]) -> Result<Atom, String> {
    let reply = conn.intern_atom(false, name).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
    Ok(reply.atom)
}

impl Atoms {
    fn new(conn: &RustConnection) -> Result<Self, String> {
        Ok(Self {
            clipboard: atom(conn, b"CLIPBOARD")?,
            targets: atom(conn, b"TARGETS")?,
            #[cfg(any(target_os = "linux", test))]
            timestamp: atom(conn, b"TIMESTAMP")?,
            #[cfg(any(target_os = "linux", test))]
            multiple: atom(conn, b"MULTIPLE")?,
            incr: atom(conn, b"INCR")?,
            #[cfg(any(target_os = "linux", test))]
            atom_pair: atom(conn, b"ATOM_PAIR")?,
            #[cfg(any(target_os = "linux", test))]
            manager: atom(conn, b"CLIPBOARD_MANAGER")?,
            #[cfg(any(target_os = "linux", test))]
            save_targets: atom(conn, b"SAVE_TARGETS")?,
            property: atom(conn, PASTE_PROPERTY)?,
        })
    }
}

/// A connection to the display in `DISPLAY`, with its screen's root window.
fn connect() -> Result<(RustConnection, Window, Atoms), String> {
    let (conn, screen) = RustConnection::connect(None).map_err(|e| e.to_string())?;
    let root = conn.setup().roots.get(screen).ok_or("the display has no such screen")?.root;
    let atoms = Atoms::new(&conn)?;
    Ok((conn, root, atoms))
}

/// A hidden window under `root` that receives property changes.
fn hidden_window(conn: &RustConnection, root: Window) -> Result<Window, String> {
    let window = conn.generate_id().map_err(|e| e.to_string())?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        COPY_FROM_PARENT,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .map_err(|e| e.to_string())?;
    Ok(window)
}

/// Waits until one of `fds` can be read, or `until` passes (false); `None` waits without a limit. A
/// wait a signal cuts short goes on.
fn readable(fds: &[BorrowedFd<'_>], until: Option<Instant>) -> std::io::Result<bool> {
    loop {
        let left = until.map(|t| t.saturating_duration_since(Instant::now()));
        let timeout = left.and_then(|d| Timespec::try_from(d).ok());
        let mut polled: Vec<PollFd<'_>> = fds.iter().map(|fd| PollFd::new(fd, PollFlags::IN)).collect();
        match rustix::event::poll(&mut polled, timeout.as_ref()) {
            Ok(n) => return Ok(n > 0),
            Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// The next event on `conn`, waiting until `until` at most; `None` when none comes in time or the
/// connection fails.
fn next_event(conn: &RustConnection, until: Instant) -> Option<Event> {
    loop {
        if let Some(event) = conn.poll_for_event().ok()? {
            return Some(event);
        }
        if Instant::now() >= until || !readable(&[conn.stream().as_fd()], Some(until)).ok()? {
            return None;
        }
    }
}

/// What the owner answers a request for one target with.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    /// The list of targets.
    Targets,
    /// The time the owner took the selection.
    Timestamp,
    /// A list of targets with a property each.
    Multiple,
    /// The data of the offered type at this index, in one property.
    Data(usize),
    /// The data of the offered type at this index, in pieces.
    Incr(usize),
    /// Nothing: the target is not offered.
    Refuse,
}

/// What the owner answers a request for `target` with, when it offers `offered` (the atom of each
/// type with its data's length) and sends at most `piece` bytes in one property.
#[cfg(any(target_os = "linux", test))]
fn reply_for(target: Atom, atoms: &Atoms, offered: &[(Atom, usize)], piece: usize) -> Reply {
    if target == atoms.targets {
        return Reply::Targets;
    }
    if target == atoms.timestamp {
        return Reply::Timestamp;
    }
    if target == atoms.multiple {
        return Reply::Multiple;
    }
    match offered.iter().position(|&(a, _)| a == target) {
        Some(i) if offered[i].1 > piece => Reply::Incr(i),
        Some(i) => Reply::Data(i),
        None => Reply::Refuse,
    }
}

/// Whether server time `a` comes before `b`. The server's millisecond clock wraps after about 49.7
/// days; as the X protocol compares times, the half of the clock's range after `a` is later than it.
#[cfg(any(target_os = "linux", test))]
fn before(a: Timestamp, b: Timestamp) -> bool {
    a != b && b.wrapping_sub(a) < 1 << 31
}

/// One transfer in pieces to an app that pastes.
#[cfg(any(target_os = "linux", test))]
struct Transfer {
    requestor: Window,
    property: Atom,
    target: Atom,
    data: Arc<[u8]>,
    /// The bytes sent so far.
    sent: usize,
    /// The empty piece that ends the transfer has been sent.
    ended: bool,
    /// When the app last asked for a piece.
    asked: Instant,
}

#[cfg(any(target_os = "linux", test))]
impl Transfer {
    /// The next piece, at most `piece` bytes; an empty one after the last, then `None`.
    fn next_piece(&mut self, piece: usize) -> Option<&[u8]> {
        if self.ended {
            return None;
        }
        let start = self.sent;
        let end = start.saturating_add(piece.max(1)).min(self.data.len());
        if start == end {
            self.ended = true;
        }
        self.sent = end;
        self.data.get(start..end)
    }
}

/// The largest piece one property change carries on `conn`: [`MAX_PIECE`], or less than the
/// server's largest request.
#[cfg(any(target_os = "linux", test))]
fn piece_size(conn: &RustConnection) -> usize {
    conn.maximum_request_bytes().saturating_sub(1024).clamp(4096, MAX_PIECE)
}

/// Whether the owner has lost the selection, set once by its thread.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct Lost {
    lost: Mutex<bool>,
    changed: Condvar,
}

#[cfg(any(target_os = "linux", test))]
impl Lost {
    fn set(&self) {
        *self.lost.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    fn get(&self) -> bool {
        *self.lost.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until the selection is lost, `limit` at most; whether it was.
    #[cfg(test)]
    fn wait(&self, limit: Duration) -> bool {
        let lost = self.lost.lock().unwrap_or_else(PoisonError::into_inner);
        *self.changed.wait_timeout_while(lost, limit, |lost| !*lost).unwrap_or_else(PoisonError::into_inner).0
    }
}

/// The CLIPBOARD selection held with a Copy's formats, served on a thread until another app takes
/// it. Dropping it while it still holds the selection hands the formats to the clipboard manager
/// first; otherwise the thread finishes the transfers in pieces already started, on its own.
#[cfg(any(target_os = "linux", test))]
pub(super) struct Owner {
    lost: Arc<Lost>,
    /// Wakes the thread to stop it.
    wake: UnixStream,
    /// The thread's answer to a stop: true when it hands the formats to the clipboard manager.
    handing_over: Receiver<bool>,
    thread: Option<JoinHandle<()>>,
}

#[cfg(any(target_os = "linux", test))]
impl Owner {
    /// Takes the CLIPBOARD selection with `types` (each type's name with its data, best first).
    pub(super) fn take(types: Vec<(&'static str, Arc<[u8]>)>) -> Result<Self, String> {
        Self::take_with(types, None)
    }

    /// [`Self::take`], sending at most `piece` bytes in one property when it is given.
    fn take_with(types: Vec<(&'static str, Arc<[u8]>)>, piece: Option<usize>) -> Result<Self, String> {
        if types.is_empty() {
            return Err("nothing to offer".into());
        }
        let (conn, root, atoms) = connect()?;
        let window = hidden_window(&conn, root)?;
        let mut offered = Vec::with_capacity(types.len());
        for (name, data) in types {
            offered.push((atom(&conn, name.as_bytes())?, data));
        }
        let time = server_time(&conn, window, atoms.property);
        conn.set_selection_owner(window, atoms.clipboard, time).map_err(|e| e.to_string())?;
        let owner = conn.get_selection_owner(atoms.clipboard).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?.owner;
        if owner != window {
            return Err("the X server did not give the clipboard to this app".into());
        }
        let (wake, woken) = UnixStream::pair().map_err(|e| e.to_string())?;
        woken.set_nonblocking(true).map_err(|e| e.to_string())?;
        let lost = Arc::new(Lost::default());
        let piece = piece.unwrap_or_else(|| piece_size(&conn));
        let (tell, handing_over) = sync_channel(1);
        let serving = Serving { conn, window, atoms, time, offered, piece, transfers: vec![], lost: lost.clone(), tell };
        let thread = std::thread::Builder::new().name("x11-clipboard".into()).spawn(move || serving.run(woken)).map_err(|e| e.to_string())?;
        Ok(Self { lost, wake, handing_over, thread: Some(thread) })
    }

    /// Whether the selection still holds this Copy: false once another app took it.
    pub(super) fn holds(&self) -> bool {
        !self.lost.get()
    }

    /// Waits until another app has taken the selection, `limit` at most; whether it has.
    #[cfg(test)]
    pub(super) fn wait_lost(&self, limit: Duration) -> bool {
        self.lost.wait(limit)
    }
}

#[cfg(any(target_os = "linux", test))]
impl Drop for Owner {
    /// Stops the thread. While it hands the formats to the clipboard manager, for at most
    /// [`HANDOVER_WAIT`], this waits for it; a thread that finishes transfers in pieces to apps
    /// that paste is left to end on its own, within [`PIECE_WAIT`] of the last piece asked for.
    fn drop(&mut self) {
        let _ = (&self.wake).write_all(&[1]);
        let detach = matches!(self.handing_over.recv(), Ok(false));
        if let Some(thread) = self.thread.take().filter(|_| !detach) {
            let _ = thread.join();
        }
    }
}

/// The server's time now, read from the property change event of an empty append to `window`'s
/// `property`; `CURRENT_TIME` when the event does not come.
#[cfg(any(target_os = "linux", test))]
fn server_time(conn: &RustConnection, window: Window, property: Atom) -> Timestamp {
    let sent = conn.change_property8(PropMode::APPEND, window, property, AtomEnum::STRING, &[]).is_ok() && conn.flush().is_ok();
    let until = Instant::now() + super::loads::LOAD_WAIT;
    while sent && let Some(event) = next_event(conn, until) {
        if let Event::PropertyNotify(e) = event
            && e.window == window
            && e.atom == property
        {
            return e.time;
        }
    }
    CURRENT_TIME
}

/// The owner's thread: its connection, window and what it offers.
#[cfg(any(target_os = "linux", test))]
struct Serving {
    conn: RustConnection,
    window: Window,
    atoms: Atoms,
    /// When the selection was taken.
    time: Timestamp,
    /// The atom of each offered type with its data.
    offered: Vec<(Atom, Arc<[u8]>)>,
    /// The most bytes one property carries.
    piece: usize,
    transfers: Vec<Transfer>,
    lost: Arc<Lost>,
    /// Answers a stop ([`Owner::handing_over`]).
    tell: SyncSender<bool>,
}

#[cfg(any(target_os = "linux", test))]
impl Serving {
    fn run(mut self, woken: UnixStream) {
        let mut handover: Option<Instant> = None;
        let mut stopped = false;
        loop {
            loop {
                match self.conn.poll_for_event() {
                    Ok(Some(event)) => {
                        if self.handle(event) {
                            return self.finish();
                        }
                    }
                    Ok(None) => break,
                    // The connection to the X server is gone.
                    Err(_) => return self.finish(),
                }
            }
            let _ = self.conn.flush();
            if !stopped && stop_asked(&woken) {
                stopped = true;
                if self.still_owner() && self.ask_manager() {
                    let _ = self.tell.send(true);
                    handover = Some(Instant::now() + HANDOVER_WAIT);
                } else {
                    let _ = self.tell.send(false);
                    // New requests are refused; the transfers started go on.
                    self.lost.set();
                }
            }
            let now = Instant::now();
            self.transfers.retain(|t| now.saturating_duration_since(t.asked) < PIECE_WAIT);
            if self.lost.get() && self.transfers.is_empty() {
                return self.finish();
            }
            if handover.is_some_and(|end| now >= end) {
                return self.finish();
            }
            let piece_due = self.transfers.iter().map(|t| t.asked + PIECE_WAIT).min();
            let until = [piece_due, handover].into_iter().flatten().min();
            let fds = if stopped { vec![self.conn.stream().as_fd()] } else { vec![self.conn.stream().as_fd(), woken.as_fd()] };
            if readable(&fds, until).is_err() {
                return self.finish();
            }
        }
    }

    /// Destroys the window and waits for the server to answer a request sent after it, so the server
    /// has carried out every request sent before, the last piece of a transfer among them, before
    /// the connection closes.
    fn finish(self) {
        self.lost.set();
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.get_input_focus().map(|cookie| cookie.reply());
    }

    /// Whether this window still owns the CLIPBOARD selection, asked of the server.
    fn still_owner(&self) -> bool {
        let owner = self.conn.get_selection_owner(self.atoms.clipboard).ok().and_then(|c| c.reply().ok());
        owner.is_some_and(|o| o.owner == self.window)
    }

    /// Asks the clipboard manager, when one runs, to save the formats. False when none runs.
    fn ask_manager(&self) -> bool {
        let manager = self.conn.get_selection_owner(self.atoms.manager).ok().and_then(|c| c.reply().ok());
        if manager.is_none_or(|m| m.owner == NONE) {
            return false;
        }
        let asked = self.conn.convert_selection(self.window, self.atoms.manager, self.atoms.save_targets, NONE, self.time).is_ok();
        asked && self.conn.flush().is_ok()
    }

    /// Handles `event`; true when the clipboard manager has saved the formats.
    fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::SelectionRequest(e) => self.answer(e),
            Event::SelectionClear(e) if e.selection == self.atoms.clipboard && e.owner == self.window => {
                self.lost.set();
            }
            Event::SelectionNotify(e) if e.requestor == self.window && e.selection == self.atoms.manager => return true,
            Event::PropertyNotify(e) if e.state == Property::DELETE => self.send_next(e.window, e.atom),
            _ => {}
        }
        false
    }

    /// The atom and length of each offered type.
    fn offered_lengths(&self) -> Vec<(Atom, usize)> {
        self.offered.iter().map(|(a, d)| (*a, d.len())).collect()
    }

    /// Answers a request for the selection: the target written to the requestor's property, then
    /// the notice that says where it is, or that it was refused.
    fn answer(&mut self, e: SelectionRequestEvent) {
        // A request made before the selection was taken here is for an earlier owner.
        let early = e.time != CURRENT_TIME && self.time != CURRENT_TIME && before(e.time, self.time);
        let ours = e.selection == self.atoms.clipboard && e.owner == self.window && !self.lost.get() && !early;
        // Clients older than ICCCM 2.0 give no property: the target names it.
        let property = if e.property == NONE { e.target } else { e.property };
        let written = ours && self.write(e.requestor, property, e.target);
        let notice = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: if written { property } else { NONE },
        };
        let _ = self.conn.send_event(false, e.requestor, EventMask::NO_EVENT, notice);
        let _ = self.conn.flush();
    }

    /// Writes `target` to `requestor`'s `property`. False when it is not offered.
    fn write(&mut self, requestor: Window, property: Atom, target: Atom) -> bool {
        match reply_for(target, &self.atoms, &self.offered_lengths(), self.piece) {
            Reply::Targets => {
                let mut list = vec![self.atoms.targets, self.atoms.timestamp, self.atoms.multiple];
                list.extend(self.offered.iter().map(|(a, _)| *a));
                self.conn.change_property32(PropMode::REPLACE, requestor, property, AtomEnum::ATOM, &list).is_ok()
            }
            Reply::Timestamp => self.conn.change_property32(PropMode::REPLACE, requestor, property, AtomEnum::INTEGER, &[self.time]).is_ok(),
            Reply::Multiple => self.write_multiple(requestor, property),
            Reply::Data(i) => {
                let data = &self.offered[i].1;
                self.conn.change_property8(PropMode::REPLACE, requestor, property, target, data).is_ok()
            }
            Reply::Incr(i) => self.start_transfer(requestor, property, target, self.offered[i].1.clone()),
            Reply::Refuse => false,
        }
    }

    /// Answers each pair of a `MULTIPLE` request in `requestor`'s `property`: a refused pair gets
    /// `NONE` for its property.
    fn write_multiple(&mut self, requestor: Window, property: Atom) -> bool {
        let Some(reply) =
            self.conn.get_property(false, requestor, property, self.atoms.atom_pair, 0, (MAX_PAIRS * 2) as u32).ok().and_then(|c| c.reply().ok())
        else {
            return false;
        };
        let Some(values) = reply.value32() else { return false };
        let mut pairs: Vec<u32> = values.collect();
        pairs.truncate(MAX_PAIRS * 2);
        for [target, into] in pairs.as_chunks_mut::<2>().0 {
            // Neither a list inside itself nor a pair with no property.
            if *target == self.atoms.multiple || *into == NONE || !self.write(requestor, *into, *target) {
                *into = NONE;
            }
        }
        self.conn.change_property32(PropMode::REPLACE, requestor, property, self.atoms.atom_pair, &pairs).is_ok()
    }

    /// Starts sending `data` in pieces: the requestor's `property` gets `INCR` with the size, and each
    /// deletion of it asks for the next piece.
    fn start_transfer(&mut self, requestor: Window, property: Atom, target: Atom, data: Arc<[u8]>) -> bool {
        let size = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let watched = self.conn.change_window_attributes(requestor, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE)).is_ok();
        if !watched || self.conn.change_property32(PropMode::REPLACE, requestor, property, self.atoms.incr, &[size]).is_err() {
            return false;
        }
        self.transfers.retain(|t| (t.requestor, t.property) != (requestor, property));
        self.transfers.push(Transfer { requestor, property, target, data, sent: 0, ended: false, asked: Instant::now() });
        true
    }

    /// Sends the next piece of the transfer to `window`'s `property`, which the app that pastes has
    /// just deleted.
    fn send_next(&mut self, window: Window, property: Atom) {
        let Some(i) = self.transfers.iter().position(|t| t.requestor == window && t.property == property) else { return };
        let piece = self.piece;
        let transfer = &mut self.transfers[i];
        transfer.asked = Instant::now();
        let (target, requestor) = (transfer.target, transfer.requestor);
        let Some(bytes) = transfer.next_piece(piece).map(<[u8]>::to_vec) else { return };
        let _ = self.conn.change_property8(PropMode::REPLACE, requestor, property, target, &bytes);
        if bytes.is_empty() {
            self.transfers.remove(i);
            if !self.transfers.iter().any(|t| t.requestor == requestor) {
                let _ = self.conn.change_window_attributes(requestor, &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT));
            }
        }
    }
}

/// Whether the app asked the thread to stop: a byte came, or the other end closed (no byte).
#[cfg(any(target_os = "linux", test))]
fn stop_asked(woken: &UnixStream) -> bool {
    let mut byte = [0u8; 1];
    match (&*woken).read(&mut byte) {
        Ok(0 | 1) => true,
        Ok(_) => false,
        Err(e) => e.kind() != ErrorKind::WouldBlock && e.kind() != ErrorKind::Interrupted,
    }
}

/// A hidden window that one conversion is read into, destroyed with it: pieces an owner still sends
/// for a conversion given up go to a window that no longer exists, not into the next one's property.
struct Conversion<'a> {
    conn: &'a RustConnection,
    window: Window,
}

impl Drop for Conversion<'_> {
    fn drop(&mut self) {
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.flush();
    }
}

/// A conversion that could not start or did not finish within its wait.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unanswered;

/// The bytes of a transfer in pieces, at most `cap` in all: `wait_for_piece` waits for the next
/// piece to arrive and `read_piece` reads it with the bytes still allowed, and an empty piece ends
/// the transfer. `Err` when a piece does not arrive, `Ok(None)` when one can't be read or the data
/// is more than `cap` bytes.
fn read_pieces(
    cap: usize,
    mut wait_for_piece: impl FnMut() -> Option<()>,
    mut read_piece: impl FnMut(usize) -> Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, Unanswered> {
    let mut out = vec![];
    loop {
        wait_for_piece().ok_or(Unanswered)?;
        let Some(piece) = read_piece(cap - out.len()) else { return Ok(None) };
        if piece.is_empty() {
            return Ok(Some(out));
        }
        out.extend_from_slice(&piece);
    }
}

/// A connection that reads the CLIPBOARD selection, each conversion into a property of a hidden
/// window of its own.
pub(super) struct Reader {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
}

impl Reader {
    pub(super) fn connect() -> Option<Self> {
        let (conn, root, atoms) = connect().ok()?;
        Some(Self { conn, root, atoms })
    }

    /// A new hidden window for one conversion.
    fn conversion(&self) -> Option<Conversion<'_>> {
        Some(Conversion { conn: &self.conn, window: hidden_window(&self.conn, self.root).ok()? })
    }

    /// Reads the selection converted to `target`. Returns `None` if the conversion fails, exceeds
    /// `cap` bytes, or does not finish within `wait`.
    #[cfg(any(target_os = "linux", test))]
    fn convert(&self, target: Atom, cap: usize, wait: Duration) -> Option<(Atom, Vec<u8>)> {
        self.convert_answered(target, cap, wait).ok().flatten()
    }

    /// Reads the selection converted to `target`. Returns `Err(Unanswered)` if the conversion
    /// cannot start or if its reply or any piece fails to arrive within `wait`. Returns `Ok(None)`
    /// if the owner refuses, nobody owns the selection, the property read fails, or the data exceeds
    /// `cap` bytes.
    fn convert_answered(&self, target: Atom, cap: usize, wait: Duration) -> Result<Option<(Atom, Vec<u8>)>, Unanswered> {
        let conversion = self.conversion().ok_or(Unanswered)?;
        let window = conversion.window;
        self.conn.convert_selection(window, self.atoms.clipboard, target, self.atoms.property, CURRENT_TIME).map_err(|_| Unanswered)?;
        self.conn.flush().map_err(|_| Unanswered)?;
        let until = Instant::now() + wait;
        loop {
            match next_event(&self.conn, until).ok_or(Unanswered)? {
                Event::SelectionNotify(e) if e.requestor == window && e.selection == self.atoms.clipboard && e.target == target => {
                    if e.property == NONE {
                        return Ok(None);
                    }
                    break;
                }
                _ => {}
            }
        }
        let Some(reply) = self.read_property(window, cap) else { return Ok(None) };
        if reply.0 == self.atoms.incr {
            return self.pieces(window, cap, until).map(|data| data.map(|data| (target, data)));
        }
        Ok(Some(reply))
    }

    /// The property's type and bytes on `window`, deleting it; `None` when it holds more than `cap`
    /// bytes.
    fn read_property(&self, window: Window, cap: usize) -> Option<(Atom, Vec<u8>)> {
        // In 32-bit units, one past what fits, so a larger value shows in `bytes_after`.
        let units = u32::try_from(cap / 4 + 1).unwrap_or(u32::MAX);
        let reply = self.conn.get_property(true, window, self.atoms.property, AtomEnum::ANY, 0, units).ok()?.reply().ok()?;
        (reply.bytes_after == 0 && reply.value.len() <= cap).then_some((reply.type_, reply.value))
    }

    /// Reads the transfer to `window` until an empty piece ends it. Deleting the `INCR` property
    /// requests the first piece, and deleting each piece requests the next. Returns `Err(Unanswered)`
    /// if a piece does not arrive by `until`. Returns `Ok(None)` if a property read fails or the data
    /// exceeds `cap` bytes.
    fn pieces(&self, window: Window, cap: usize, until: Instant) -> Result<Option<Vec<u8>>, Unanswered> {
        read_pieces(
            cap,
            || loop {
                if let Event::PropertyNotify(e) = next_event(&self.conn, until)?
                    && e.window == window
                    && e.atom == self.atoms.property
                    && e.state == Property::NEW_VALUE
                {
                    return Some(());
                }
            },
            |remaining| self.read_property(window, remaining).map(|(_, piece)| piece),
        )
    }

    /// Whether some window owns the CLIPBOARD selection, asked of the server; true when the server
    /// doesn't answer, since an owner may then hold it.
    pub(super) fn owned(&self) -> bool {
        let owner = self.conn.get_selection_owner(self.atoms.clipboard).ok().and_then(|c| c.reply().ok());
        owner.is_none_or(|o| o.owner != NONE)
    }

    /// The names of the targets the selection's owner offers, waiting `wait` at most; `None` when
    /// nobody owns it or the owner does not answer.
    #[cfg(any(target_os = "linux", test))]
    pub(super) fn targets(&self, wait: Duration) -> Option<Vec<String>> {
        self.targets_answered(wait).ok().flatten()
    }

    /// The names of offered targets, distinguishing an owner that does not answer within `wait`, `Err`,
    /// from no owner, an owner that refuses, and a list of more than [`MAX_TARGETS`], `Ok(None)`.
    pub(super) fn targets_answered(&self, wait: Duration) -> Result<Option<Vec<String>>, Unanswered> {
        let Some((_, value)) = self.convert_answered(self.atoms.targets, MAX_TARGETS as usize * 4, wait)? else { return Ok(None) };
        // A 32-bit property arrives in this client's byte order.
        let atoms: Vec<Atom> = value.as_chunks::<4>().0.iter().map(|b| u32::from_ne_bytes(*b)).take(MAX_TARGETS as usize).collect();
        // The name requests go out together; their answers are collected after.
        let cookies: Vec<_> = atoms.into_iter().filter(|&a| a != NONE).filter_map(|a| self.conn.get_atom_name(a).ok()).collect();
        Ok(Some(cookies.into_iter().filter_map(|c| c.reply().ok()).filter_map(|n| String::from_utf8(n.name).ok()).collect()))
    }

    /// The selection as the target named `name`, at most `cap` bytes, waiting `wait` at most for the
    /// whole of it.
    #[cfg(any(target_os = "linux", test))]
    pub(super) fn read(&self, name: &str, cap: usize, wait: Duration) -> Option<Vec<u8>> {
        let target = atom(&self.conn, name.as_bytes()).ok()?;
        self.convert(target, cap, wait).map(|(_, data)| data)
    }
}

/// Held by each test that takes the X server's CLIPBOARD selection, so tests running at once do not
/// take it from each other.
#[cfg(test)]
static SELECTION: Mutex<()> = Mutex::new(());

/// The lock on [`SELECTION`] when an X server is reachable through `DISPLAY`; the tests that need one
/// return early without it (the build host and CI have none; run them under `Xvfb`). The first call
/// opens a connection that stays open while the tests run: an X server resets itself, its atoms
/// included, when its last client disconnects, which made connections between two tests fail.
#[cfg(test)]
pub(super) fn display() -> Option<std::sync::MutexGuard<'static, ()>> {
    static OPEN: std::sync::OnceLock<Option<RustConnection>> = std::sync::OnceLock::new();
    let open = OPEN.get_or_init(|| std::env::var_os("DISPLAY").and_then(|_| RustConnection::connect(None).ok()).map(|(conn, _)| conn));
    if open.is_none() {
        eprintln!("skipped: no X server in DISPLAY");
        return None;
    }
    Some(SELECTION.lock().unwrap_or_else(PoisonError::into_inner))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atoms() -> Atoms {
        Atoms { clipboard: 1, targets: 2, timestamp: 3, multiple: 4, incr: 5, atom_pair: 6, manager: 7, save_targets: 8, property: 9 }
    }

    #[test]
    fn a_stalled_incremental_read_is_unanswered() {
        let mut ready = [()].into_iter();
        assert_eq!(read_pieces(1, || ready.next(), |_| Some(vec![42])), Err(Unanswered));
        assert_eq!(read_pieces(1, || Some(()), |_| None), Ok(None));
        let mut pieces = [vec![42], vec![]].into_iter();
        assert_eq!(read_pieces(1, || Some(()), |_| pieces.next()), Ok(Some(vec![42])));
    }

    #[test]
    fn a_request_gets_the_list_the_time_or_the_data_whole_or_in_pieces() {
        let atoms = atoms();
        let (svg, pdf, png) = (100, 101, 102);
        let offered = [(svg, 10), (pdf, 4096), (png, 4097)];
        assert_eq!(reply_for(atoms.targets, &atoms, &offered, 4096), Reply::Targets);
        assert_eq!(reply_for(atoms.timestamp, &atoms, &offered, 4096), Reply::Timestamp);
        assert_eq!(reply_for(atoms.multiple, &atoms, &offered, 4096), Reply::Multiple);
        assert_eq!(reply_for(svg, &atoms, &offered, 4096), Reply::Data(0));
        // A type that fills one piece goes whole; one byte more goes in pieces.
        assert_eq!(reply_for(pdf, &atoms, &offered, 4096), Reply::Data(1));
        assert_eq!(reply_for(png, &atoms, &offered, 4096), Reply::Incr(2));
        assert_eq!(reply_for(103, &atoms, &offered, 4096), Reply::Refuse);
        assert_eq!(reply_for(atoms.incr, &atoms, &[], 4096), Reply::Refuse);
    }

    #[test]
    fn server_times_compare_across_the_clocks_wrap() {
        assert!(before(1, 2));
        assert!(!before(2, 1));
        assert!(!before(7, 7));
        // A request made just after the clock wrapped comes after a selection taken just before.
        assert!(before(u32::MAX - 5, 3));
        assert!(!before(3, u32::MAX - 5));
    }

    #[test]
    fn a_transfer_sends_its_data_in_pieces_then_an_empty_one() {
        let data: Arc<[u8]> = (0..10u8).collect::<Vec<_>>().into();
        let mut t = Transfer { requestor: 1, property: 2, target: 3, data: data.clone(), sent: 0, ended: false, asked: Instant::now() };
        let mut pieces = vec![];
        while let Some(p) = t.next_piece(4) {
            pieces.push(p.to_vec());
        }
        assert_eq!(pieces, [vec![0, 1, 2, 3], vec![4, 5, 6, 7], vec![8, 9], vec![]]);
        assert_eq!(pieces.concat(), data.to_vec());
        // Data that fills its last piece exactly still ends with an empty piece.
        let mut t = Transfer { requestor: 1, property: 2, target: 3, data: data.clone(), sent: 0, ended: false, asked: Instant::now() };
        assert_eq!(std::iter::from_fn(|| t.next_piece(5).map(<[u8]>::len)).collect::<Vec<_>>(), [5, 5, 0]);
    }

    fn types(list: &[(&'static str, &[u8])]) -> Vec<(&'static str, Arc<[u8]>)> {
        list.iter().map(|&(t, d)| (t, Arc::from(d))).collect()
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn another_app_reads_every_format_of_the_copy() {
        // Skipped without an X server in DISPLAY (the build host and CI have none).
        let Some(_selection) = display() else { return };
        let pdf = b"%PDF-1.7 the page".repeat(40);
        let owner = Owner::take_with(
            types(&[("UTF8_STRING", b"text"), ("image/svg+xml", b"<svg/>"), ("application/pdf", &pdf), ("image/png", b"\x89PNG")]),
            Some(64),
        )
        .unwrap_or_else(|e| panic!("the owner did not start: {e}"));
        let reader = Reader::connect().unwrap_or_else(|| panic!("no reader"));
        let targets = reader.targets(WAIT).unwrap_or_default();
        for t in ["TARGETS", "UTF8_STRING", "image/svg+xml", "application/pdf", "image/png"] {
            assert!(targets.iter().any(|o| o == t), "{t} not in {targets:?}");
        }
        assert_eq!(reader.read("image/svg+xml", 1 << 20, WAIT).as_deref(), Some(&b"<svg/>"[..]));
        // The PDF is larger than one piece of 64 bytes, so it comes in pieces.
        assert_eq!(reader.read("application/pdf", 1 << 20, WAIT), Some(pdf.clone()));
        // A read larger than its cap gets nothing, and the pieces still coming for it do not reach the
        // next read; an unoffered type is refused.
        assert_eq!(reader.read("application/pdf", 100, WAIT), None);
        assert_eq!(reader.read("image/svg+xml", 1 << 20, WAIT).as_deref(), Some(&b"<svg/>"[..]));
        assert_eq!(reader.read("text/html", 1 << 20, WAIT), None);
        assert!(owner.holds());
        // Another app's copy takes the selection.
        let other = Owner::take(types(&[("UTF8_STRING", b"other")])).unwrap_or_else(|e| panic!("the second owner did not start: {e}"));
        assert!(owner.wait_lost(WAIT), "the first copy still holds the clipboard");
        assert!(!owner.holds());
        assert!(other.holds());
        assert_eq!(reader.read("UTF8_STRING", 1 << 20, WAIT).as_deref(), Some(&b"other"[..]));
    }

    #[test]
    fn a_transfer_in_pieces_finishes_after_the_next_copy_takes_the_clipboard() {
        // Skipped without an X server in DISPLAY (the build host and CI have none).
        let Some(_selection) = display() else { return };
        let pdf = b"%PDF-1.7 the page".repeat(40);
        let first = Owner::take_with(types(&[("application/pdf", &pdf)]), Some(64)).unwrap_or_else(|e| panic!("the owner did not start: {e}"));
        let reader = Reader::connect().unwrap_or_else(|| panic!("no reader"));
        // The paste starts: the owner answers with INCR, and reading that asks for the first piece.
        let target = atom(&reader.conn, b"application/pdf").unwrap_or_else(|e| panic!("{e}"));
        let conversion = reader.conversion().unwrap_or_else(|| panic!("no window"));
        let until = Instant::now() + WAIT;
        reader
            .conn
            .convert_selection(conversion.window, reader.atoms.clipboard, target, reader.atoms.property, CURRENT_TIME)
            .unwrap_or_else(|e| panic!("{e}"));
        reader.conn.flush().unwrap_or_else(|e| panic!("{e}"));
        while !matches!(next_event(&reader.conn, until), Some(Event::SelectionNotify(_)) | None) {}
        let started = reader.read_property(conversion.window, 1 << 20).map(|(kind, _)| kind);
        assert_eq!(started, Some(reader.atoms.incr));
        // The next Copy takes the clipboard and the first one is dropped mid-transfer.
        let next = Owner::take(types(&[("UTF8_STRING", b"next")])).unwrap_or_else(|e| panic!("the next owner did not start: {e}"));
        drop(first);
        assert_eq!(reader.pieces(conversion.window, 1 << 20, until), Ok(Some(pdf)));
        drop(next);
    }
}
