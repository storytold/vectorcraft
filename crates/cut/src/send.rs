//! Sending a cut program to a connected cutter, over any [`Port`].
//!
//! One job goes out per opened port, and the port is closed when the job is sent: some machines,
//! such as Graphtec's CE6000 over USB, run a job only once its port closes. HP-GL and GP-GL
//! programs are written in [`CHUNK_BYTES`] pieces and the port closed. A Silhouette machine is
//! initialized first and asked for its status until it reports ready; a program with registration
//! marks is sent in two parts, with the status asked for again between them until the machine has
//! found the marks ([`craft_plotter::Program::split_at_registration`]).
//!
//! A cancel sends no more of the job and ends it: the command that was begun is finished, and the
//! head is lifted. [`Control::stop_waiting`] closes the connection without that.
//!
//! This is a stopgap until the shared machine layer moves into craft-libs
//! (<https://github.com/storytold/stencilcraft/issues/216>): the craft-libs pin bump that brings it
//! replaces this module and `device`.

use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use craft_plotter::Program;
use craft_plotter::gpgl::silhouette::{self, Status};

use crate::Language;
use crate::ending::{Ending, ending};

/// The most bytes handed to the port at a time.
pub const CHUNK_BYTES: usize = 1000;
/// How long one [`Port::write`] or [`Port::finish`] waits for the cutter before it returns.
pub const PORT_WAIT: Duration = Duration::from_millis(100);
/// The writes in a row that took nothing after which [`Control::stalled`] says so. With
/// [`PORT_WAIT`] this is 5 seconds.
pub const STALLED_WRITES: u32 = 50;
/// The calls of [`Port::finish`] without an answer after which [`Control::waits_long`] says so. With
/// [`PORT_WAIT`] this is 10 seconds.
pub const LONG_WAIT_POLLS: u32 = 100;
/// The time from the first [`Control::leave`] after which the connection is closed.
pub const LEFT_WAIT: Duration = Duration::from_secs(600);
/// The status queries sent while waiting for a machine to report ready, before giving up.
pub const READY_POLLS: u32 = 600;
/// The wait between status queries that the machine answered without being ready.
pub const POLL_PAUSE: Duration = Duration::from_millis(200);

const CANCELED: u8 = 1;
const PROGRAM_WRITE_ATTEMPTED: u8 = 2;
const STOPPED_WAITING: u8 = 4;

/// A byte pipe to a cutter: a USB device, a serial port, a network socket or a file.
pub trait Port {
    /// Writes the start of `bytes` and returns how many bytes were taken: 0 when none were within
    /// about [`PORT_WAIT`]. After a 0 the caller offers the same bytes again, as the port may still
    /// be at work on them. An error means that the connection is broken and may have taken bytes
    /// it did not count.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize>;
    /// Whether the port is still at work on bytes that [`Port::write`] has not counted yet, so that
    /// they may go out.
    fn holds(&self) -> bool {
        false
    }
    /// Waits about [`PORT_WAIT`] at most for the bytes the port [holds](Port::holds), and offers it no
    /// others. Returns how many of the bytes offered last were taken, `None` while that is not known,
    /// and 0 when the port holds none.
    fn settle(&mut self) -> io::Result<Option<usize>> {
        if !self.holds() {
            return Ok(Some(0));
        }
        // A port at work on bytes goes on with them, whatever it is offered.
        self.write(&[]).map(|taken| (taken > 0).then_some(taken))
    }
    /// The network address the port is connected to.
    fn peer(&self) -> Option<IpAddr> {
        None
    }
    /// Reads what arrives within the port's read timeout into `buf`; 0 when nothing came.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    /// Drops what has arrived and not been read, without waiting: bytes that are not a reply to the
    /// status query sent next.
    fn discard_input(&mut self) -> io::Result<()> {
        Ok(())
    }
    /// Whether the other end can answer a status query. A file cannot.
    fn answers(&self) -> bool {
        true
    }
    /// Waits before the next status query.
    fn pause(&mut self) {
        std::thread::sleep(POLL_PAUSE);
    }
    /// Ends the job once every byte of it was taken, waiting about [`PORT_WAIT`] at most. `None` when
    /// the cutter may still tell whether it took the job: the caller then calls it again.
    fn finish(&mut self) -> io::Result<Option<Receipt>>;
    /// Closes the port without waiting for a write still in progress.
    fn close(&mut self);
}

/// What is known, once a job has ended, of the bytes the cutter took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receipt {
    /// The port took every byte, and has no way to tell more.
    Written,
    /// The cutter closed its side of the connection after the end of the job.
    Confirmed,
    /// The cutter did not close its side of the connection, or broke it off.
    Unconfirmed,
}

/// A job whose bytes the connection took. A send also ends this way when the cutter did not confirm the
/// job, which [`Sent::receipt`] tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sent {
    /// The program's length in bytes.
    pub bytes: usize,
    /// What is known of the bytes that arrived. Even [`Receipt::Confirmed`] does not prove that the cutter
    /// carried the job out: a cutter closes its side also when it drops a job.
    pub receipt: Receipt,
}

impl<P: Port + ?Sized> Port for Box<P> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (**self).write(bytes)
    }
    fn holds(&self) -> bool {
        (**self).holds()
    }
    fn settle(&mut self) -> io::Result<Option<usize>> {
        (**self).settle()
    }
    fn peer(&self) -> Option<IpAddr> {
        (**self).peer()
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (**self).read(buf)
    }
    fn discard_input(&mut self) -> io::Result<()> {
        (**self).discard_input()
    }
    fn answers(&self) -> bool {
        (**self).answers()
    }
    fn pause(&mut self) {
        (**self).pause();
    }
    fn finish(&mut self) -> io::Result<Option<Receipt>> {
        (**self).finish()
    }
    fn close(&mut self) {
        (**self).close();
    }
}

/// What a send is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// Opening the port.
    #[default]
    Opening,
    /// Waiting for the machine to report ready.
    Waiting,
    /// Waiting for the machine to find the registration marks.
    FindingMarks,
    /// Writing the program.
    Sending,
    /// Waiting for the cutter to close its side after the whole job.
    Confirming,
    /// Sending the end of a canceled job, and waiting for the cutter to close its side after it.
    Stopping,
    /// Closing the port.
    Closing,
}

impl Stage {
    const ALL: [Self; 7] = [Self::Opening, Self::Waiting, Self::FindingMarks, Self::Sending, Self::Confirming, Self::Stopping, Self::Closing];

    fn index(self) -> u8 {
        Self::ALL.iter().position(|s| *s == self).map_or(0, |i| i as u8)
    }
}

/// Whether a send that did not send its whole job, or stopped waiting for the end of it, left the head
/// lifted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JobEnd {
    /// The whole job went out, or nothing of it.
    #[default]
    NotNeeded,
    /// The cutter's connection took the commands that end the job.
    Delivered,
    /// The commands that end the job did not go out, or may not have arrived.
    Missing,
}

/// Shared between a send and the window that shows it: its stage and progress, and the requests
/// to cancel it and to stop waiting for the cutter.
#[derive(Debug, Default)]
pub struct Control {
    /// Cancellation and authorization of a program write share one atomic transition.
    flags: AtomicU8,
    stage: AtomicU8,
    sent: AtomicUsize,
    total: AtomicUsize,
    /// The writes in a row that took nothing, or the calls of [`Port::finish`] without an answer.
    idle: AtomicU32,
    /// When the send stops waiting for the cutter, set by the first [`Control::leave`].
    deadline: OnceLock<Instant>,
    /// The [`JobEnd`], by its place.
    end: AtomicU8,
    /// The network address the send is connected to.
    peer: Mutex<Option<IpAddr>>,
}

impl Control {
    /// Asks the send to send no more of the job. What was begun is ended, which waits for the cutter.
    /// A job whose bytes have all been taken is not canceled.
    pub fn cancel(&self) {
        self.flags.fetch_or(CANCELED, Ordering::SeqCst);
    }

    /// Cancels the send and closes its connection without waiting for the cutter. What the cutter
    /// has not taken yet can be lost.
    pub fn stop_waiting(&self) {
        self.flags.fetch_or(CANCELED | STOPPED_WAITING, Ordering::SeqCst);
    }

    /// Cancels the send when nobody watches it any more: its connection closes [`LEFT_WAIT`] after the
    /// first call at the latest, also while the cutter still takes data. A later call does not extend that.
    pub fn leave(&self) {
        self.deadline.get_or_init(|| Instant::now() + LEFT_WAIT);
        self.cancel();
    }

    /// Notes that `idle` writes or calls of [`Port::finish`] in a row brought nothing.
    fn waited(&self, idle: u32) {
        self.idle.store(idle, Ordering::SeqCst);
    }

    /// Whether the send waits for the cutter no longer.
    fn gives_up(&self) -> bool {
        self.flags.load(Ordering::SeqCst) & STOPPED_WAITING != 0 || self.deadline.get().is_some_and(|deadline| Instant::now() >= *deadline)
    }

    /// Whether the cutter has left [`Port::finish`] without an answer for [`LONG_WAIT_POLLS`] calls.
    pub fn waits_long(&self) -> bool {
        self.idle.load(Ordering::SeqCst) >= LONG_WAIT_POLLS
    }

    /// How a send that has ended left the job.
    pub fn end(&self) -> JobEnd {
        match self.end.load(Ordering::SeqCst) {
            1 => JobEnd::Delivered,
            2 => JobEnd::Missing,
            _ => JobEnd::NotNeeded,
        }
    }

    fn set_end(&self, end: JobEnd) {
        let place = match end {
            JobEnd::NotNeeded => 0,
            JobEnd::Delivered => 1,
            JobEnd::Missing => 2,
        };
        self.end.store(place, Ordering::SeqCst);
    }

    /// The network address the send is connected to, once it is.
    pub fn peer(&self) -> Option<IpAddr> {
        *self.peer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a cancel was asked for.
    pub fn canceled(&self) -> bool {
        self.flags.load(Ordering::SeqCst) & CANCELED != 0
    }

    /// What the send is doing.
    pub fn stage(&self) -> Stage {
        Stage::ALL.get(usize::from(self.stage.load(Ordering::SeqCst))).copied().unwrap_or_default()
    }

    /// Whether a program write was attempted. A failed write may have delivered bytes even when
    /// progress is zero. The initialization and status commands do not count as program writes.
    pub fn program_write_attempted(&self) -> bool {
        self.flags.load(Ordering::SeqCst) & PROGRAM_WRITE_ATTEMPTED != 0
    }

    /// Records a program write about to start. False when the send was canceled.
    fn begin_program_write(&self) -> bool {
        self.flags.try_update(Ordering::SeqCst, Ordering::SeqCst, |flags| (flags & CANCELED == 0).then_some(flags | PROGRAM_WRITE_ATTEMPTED)).is_ok()
    }

    /// The program bytes written so far, and the program's length. After a write fails or is
    /// canceled, the count is a lower bound: it leaves out the piece that was being written, part of
    /// which the port may have taken.
    pub fn progress(&self) -> (usize, usize) {
        (self.sent.load(Ordering::SeqCst), self.total.load(Ordering::SeqCst))
    }

    /// Whether the cutter has taken nothing for the last [`STALLED_WRITES`] writes.
    pub fn stalled(&self) -> bool {
        self.idle.load(Ordering::SeqCst) >= STALLED_WRITES
    }

    fn set_stage(&self, stage: Stage) {
        self.stage.store(stage.index(), Ordering::SeqCst);
    }
}

/// Why a send stopped.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("could not open the connection: {0}")]
    Open(io::Error),
    #[error("could not write to the cutter: {0}")]
    Write(io::Error),
    #[error("could not read the cutter's status: {0}")]
    Read(io::Error),
    #[error("could not close the connection, so the cutter may not have started the job: {0}")]
    Close(io::Error),
    #[error("the cutter has no media loaded")]
    NoMedia,
    #[error("the cutter did not report ready")]
    NotReady,
    #[error("a job with registration marks needs a connection the cutter can answer on")]
    NoReplies,
    #[error("the program is empty")]
    Empty,
    #[error("sending was canceled")]
    Canceled,
}

/// Opens a port with `open` and sends `program`, written in `language`, through it, then closes
/// it. While the connection is up, the send waits without a limit for a cutter that takes nothing.
pub fn send<P: Port>(open: impl FnOnce() -> io::Result<P>, language: Language, program: &Program, control: &Control) -> Result<Sent, SendError> {
    control.flags.fetch_and(!PROGRAM_WRITE_ATTEMPTED, Ordering::SeqCst);
    control.set_end(JobEnd::NotNeeded);
    if program.commands.is_empty() {
        return Err(SendError::Empty);
    }
    let (first, rest) = program.split_at_registration();
    let parts = [craft_plotter::stream(first, program.framing), craft_plotter::stream(rest, program.framing)];
    control.total.store(parts.iter().map(Vec::len).sum(), Ordering::SeqCst);
    control.sent.store(0, Ordering::SeqCst);
    control.idle.store(0, Ordering::SeqCst);
    control.set_stage(Stage::Opening);
    if control.canceled() {
        return Err(SendError::Canceled);
    }
    // A cancel ends the wait for a port that takes long to open, which is no fault of the port.
    let mut port = open().map_err(|e| if control.canceled() { SendError::Canceled } else { SendError::Open(e) })?;
    *control.peer.lock().unwrap_or_else(PoisonError::into_inner) = port.peer();
    let sent = session(&mut port, language, &parts, control).and_then(|bytes| {
        control.set_stage(Stage::Closing);
        let receipt = finish(&mut port, control, None).map_err(SendError::Close)?;
        Ok(Sent { bytes, receipt })
    });
    match &sent {
        Err(SendError::Canceled) => end_canceled(&mut port, language, &parts, control),
        // The connection broke: where the head is cannot be known.
        Err(SendError::Write(_) | SendError::Read(_) | SendError::Close(_)) if control.program_write_attempted() => {
            control.set_end(JobEnd::Missing);
        }
        // Closing the connection drops what the cutter has not taken of the end.
        Ok(Sent { receipt: Receipt::Unconfirmed, .. }) if control.gives_up() => control.set_end(JobEnd::Missing),
        _ => {}
    }
    control.set_stage(Stage::Closing);
    port.close();
    sent
}

/// Ends a canceled job: sends the rest of the command that was begun and the commands that lift the
/// head, and waits for the cutter as at the end of a whole job.
fn end_canceled<P: Port>(port: &mut P, language: Language, parts: &[Vec<u8>; 2], control: &Control) {
    let (sent, _) = control.progress();
    if !control.program_write_attempted() {
        return;
    }
    if sent == 0 && !port.holds() {
        // A write that was attempted took nothing.
        control.flags.fetch_and(!PROGRAM_WRITE_ATTEMPTED, Ordering::SeqCst);
        return;
    }
    if control.gives_up() {
        control.set_end(JobEnd::Missing);
        return;
    }
    control.set_stage(Stage::Stopping);
    let job = parts.concat();
    let Ending { at, then } = ending(language, &job, sent);
    let rest = job.get(sent..at).unwrap_or_default();
    let taken = |n: usize| {
        control.sent.fetch_add(n, Ordering::SeqCst);
    };
    let ended = !port.holds()
        && write_out(port, rest, control, None, Cancel::Ignored, taken).is_ok()
        && write_out(port, &then, control, None, Cancel::Ignored, |_| {}).is_ok()
        && finish(port, control, None).is_ok_and(|receipt| receipt != Receipt::Unconfirmed);
    control.set_end(if ended { JobEnd::Delivered } else { JobEnd::Missing });
}

/// Waits for what the cutter tells once every byte was taken, for `limit` calls of [`Port::finish`]
/// at most, or without a limit until [`Control::stop_waiting`].
pub(crate) fn finish<P: Port>(port: &mut P, control: &Control, limit: Option<u32>) -> io::Result<Receipt> {
    let mut polls = 0u32;
    control.waited(polls);
    loop {
        if let Some(receipt) = port.finish()? {
            return Ok(receipt);
        }
        polls = polls.saturating_add(1);
        control.waited(polls);
        if control.gives_up() || limit.is_some_and(|limit| polls >= limit) {
            return Ok(Receipt::Unconfirmed);
        }
        if control.stage() != Stage::Stopping {
            control.set_stage(Stage::Confirming);
        }
    }
}

/// Writes `parts` (the program before and after its registration wait) to `port`.
fn session<P: Port>(port: &mut P, language: Language, parts: &[Vec<u8>; 2], control: &Control) -> Result<usize, SendError> {
    let [first, rest] = parts;
    let mut sent = 0;
    // A cancel asked for while the port was opening: nothing has been written yet.
    if control.canceled() {
        return Err(SendError::Canceled);
    }
    if matches!(language, Language::Silhouette(_)) && port.answers() {
        write_out(port, silhouette::INIT.as_bytes(), control, None, Cancel::BeforeFirst, |_| {})?;
        wait_ready(port, control, Stage::Waiting)?;
    }
    if !first.is_empty() {
        if !port.answers() {
            return Err(SendError::NoReplies);
        }
        sent += write(port, first, control)?;
        wait_ready(port, control, Stage::FindingMarks)?;
    }
    sent += write(port, rest, control)?;
    Ok(sent)
}

/// Writes `bytes` of the program and adds them to the progress of `control`.
fn write<P: Port>(port: &mut P, bytes: &[u8], control: &Control) -> Result<usize, SendError> {
    control.set_stage(Stage::Sending);
    let taken = |n: usize| {
        control.sent.fetch_add(n, Ordering::SeqCst);
    };
    write_out(port, bytes, control, None, Cancel::InProgram, taken)?;
    Ok(bytes.len())
}

/// Where a cancel stops [`write_out`]. It never stops it while the port [holds](Port::holds) bytes:
/// whether they went out is known only once the port has answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cancel {
    /// At any byte, as the caller ends the job. Each write counts as a write of the program.
    InProgram,
    /// Before the first byte only: a request that was begun is finished.
    BeforeFirst,
    /// Nowhere: the bytes end a job that was canceled.
    Ignored,
}

/// Why [`write_out`] stopped before the end.
pub(crate) enum Stopped {
    Canceled,
    /// The port returned an error without a count. It may have taken some of the bytes.
    WriteFailed(io::Error),
    /// The idle limit was reached after the port reported taking nothing.
    IdleLimit(io::Error),
}

impl From<Stopped> for SendError {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::Canceled => Self::Canceled,
            Stopped::WriteFailed(e) | Stopped::IdleLimit(e) => Self::Write(e),
        }
    }
}

/// Writes `bytes` in pieces of at most [`CHUNK_BYTES`]. A cancel is looked for before each write,
/// also when the one before it took nothing, and stops the writes where `cancel` says.
/// [`Control::stop_waiting`] stops them anywhere. `taken` is told how many bytes each write took.
/// With `idle_limit`, that many writes in a row that took nothing are an error.
pub(crate) fn write_out<P: Port>(
    port: &mut P,
    bytes: &[u8],
    control: &Control,
    idle_limit: Option<u32>,
    cancel: Cancel,
    taken: impl Fn(usize),
) -> Result<(), Stopped> {
    let mut rest = bytes;
    let mut idle = 0u32;
    while !rest.is_empty() {
        // Whether a cancel stops the writes here.
        let stops = match cancel {
            Cancel::InProgram => true,
            Cancel::BeforeFirst => rest.len() == bytes.len(),
            Cancel::Ignored => false,
        };
        let goes_on = !control.gives_up()
            && (port.holds()
                || match cancel {
                    Cancel::InProgram => control.begin_program_write(),
                    Cancel::BeforeFirst | Cancel::Ignored => !stops || !control.canceled(),
                });
        if !goes_on {
            return Err(Stopped::Canceled);
        }
        let piece = rest.get(..CHUNK_BYTES).unwrap_or(rest);
        // Where a cancel stops the writes, what became of the piece that the port holds is settled before
        // any bytes are offered: the port may have taken nothing of it.
        let taken_now = if stops && control.canceled() && port.holds() { port.settle().map(Option::unwrap_or_default) } else { port.write(piece) };
        let n = taken_now.map_err(Stopped::WriteFailed)?.min(piece.len());
        idle = if n == 0 { idle.saturating_add(1) } else { 0 };
        control.waited(idle);
        if idle_limit.is_some_and(|limit| idle >= limit) {
            return Err(Stopped::IdleLimit(io::Error::new(io::ErrorKind::TimedOut, "the cutter takes no data")));
        }
        taken(n);
        rest = rest.get(n..).unwrap_or_default();
    }
    Ok(())
}

/// Asks a Silhouette machine for its status until it reports ready, reading at most [`READY_POLLS`]
/// times. A query is sent only once the one before it has been answered in full, up to its ETX:
/// the replies carry nothing that names their query, so a reply to an earlier query that arrived
/// late would otherwise be read as the answer to a later one.
fn wait_ready<P: Port>(port: &mut P, control: &Control, stage: Stage) -> Result<(), SendError> {
    control.set_stage(stage);
    let mut reply = [0u8; silhouette::MAX_REPLY_LEN];
    let mut asked = false;
    let mut len = 0;
    for _ in 0..READY_POLLS {
        if control.canceled() {
            return Err(SendError::Canceled);
        }
        if !asked {
            // Bytes that are not a reply to the query sent next.
            let discarded = port.discard_input();
            if control.canceled() {
                return Err(SendError::Canceled);
            }
            discarded.map_err(SendError::Read)?;
            write_out(port, silhouette::STATUS_QUERY.as_bytes(), control, None, Cancel::BeforeFirst, |_| {})?;
            asked = true;
            len = 0;
        }
        len = read_reply(port, &mut reply, len, control)?;
        if !reply.get(..len).is_some_and(|got| got.contains(&craft_plotter::gpgl::ETX)) {
            // A reply as long as the longest one and still not ended is not a status reply: the
            // rest of it may still be arriving, so no other query can be sent.
            if len == reply.len() {
                return Err(SendError::Read(io::Error::new(io::ErrorKind::InvalidData, "the cutter's status reply did not end")));
            }
            // A read that timed out has waited already; the query is still unanswered, and the
            // part of its reply read so far is kept.
            continue;
        }
        asked = false;
        match silhouette::parse_status(reply.get(..len).unwrap_or_default()) {
            Status::Ready => return Ok(()),
            Status::Unloaded => return Err(SendError::NoMedia),
            Status::Moving | Status::Unknown(_) => port.pause(),
        }
    }
    // The final pause has no next poll to observe cancellation.
    if control.canceled() { Err(SendError::Canceled) } else { Err(SendError::NotReady) }
}

/// Reads one reply into `buf` after the `len` bytes of it already read: until its ETX, until `buf`
/// is full, or until a read times out. Returns the length read so far. Checks for cancellation
/// before and after each read.
fn read_reply<P: Port>(port: &mut P, buf: &mut [u8], mut len: usize, control: &Control) -> Result<usize, SendError> {
    while let Some(rest) = buf.get_mut(len..).filter(|rest| !rest.is_empty()) {
        if control.canceled() {
            return Err(SendError::Canceled);
        }
        let read = port.read(rest);
        if control.canceled() {
            return Err(SendError::Canceled);
        }
        let n = read.map_err(SendError::Read)?;
        if n == 0 {
            break;
        }
        len += n;
        if buf.get(..len).is_some_and(|got| got.contains(&craft_plotter::gpgl::ETX)) {
            break;
        }
    }
    Ok(len)
}

#[cfg(test)]
mod tests;
