//! Sending a cut program to a connected cutter, over any [`Port`].
//!
//! One job goes out per opened port, and the port is closed when the job is sent: some machines,
//! such as Graphtec's CE6000 over USB, run a job only once its port closes. HP-GL and GP-GL
//! programs are written in [`CHUNK_BYTES`] pieces and the port closed. A Silhouette machine is
//! initialized first and asked for its status until it reports ready; a program with registration
//! marks is sent in two parts, with the status asked for again between them until the machine has
//! found the marks ([`craft_plotter::Program::split_at_registration`]).
//!
//! This is a stopgap until the shared machine layer moves into craft-libs
//! (<https://github.com/storytold/stencilcraft/issues/216>): the craft-libs pin bump that brings it
//! replaces this module and `device`.

use std::io;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;

use craft_plotter::Program;
use craft_plotter::gpgl::silhouette::{self, Status};

use crate::Language;

/// The bytes written at a time; a cancel is seen between them.
pub const CHUNK_BYTES: usize = 1000;
/// The status queries sent while waiting for a machine to report ready, before giving up.
pub const READY_POLLS: u32 = 600;
/// The wait between status queries that the machine answered without being ready.
pub const POLL_PAUSE: Duration = Duration::from_millis(200);

const CANCELED: u8 = 1;
const PROGRAM_WRITE_ATTEMPTED: u8 = 2;

/// A byte pipe to a cutter: a USB device, a serial port, a network socket or a file.
pub trait Port {
    /// Writes all of `bytes`.
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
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
    /// Flushes what is buffered and closes the port.
    fn close(&mut self) -> io::Result<()>;
}

impl<P: Port + ?Sized> Port for Box<P> {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        (**self).write_all(bytes)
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
    fn close(&mut self) -> io::Result<()> {
        (**self).close()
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
    /// Closing the port.
    Closing,
}

impl Stage {
    const ALL: [Self; 5] = [Self::Opening, Self::Waiting, Self::FindingMarks, Self::Sending, Self::Closing];

    fn index(self) -> u8 {
        Self::ALL.iter().position(|s| *s == self).map_or(0, |i| i as u8)
    }
}

/// Shared between a send and the window that shows it: its stage and progress, and the request
/// to cancel it.
#[derive(Debug, Default)]
pub struct Control {
    /// Cancellation and authorization of a program write share one atomic transition.
    flags: AtomicU8,
    stage: AtomicU8,
    sent: AtomicUsize,
    total: AtomicUsize,
}

impl Control {
    /// Asks the send to stop before its next piece or status query.
    pub fn cancel(&self) {
        self.flags.fetch_or(CANCELED, Ordering::SeqCst);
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

    fn begin_program_write(&self) -> Result<(), SendError> {
        self.flags
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |flags| (flags & CANCELED == 0).then_some(flags | PROGRAM_WRITE_ATTEMPTED))
            .map(|_| ())
            .map_err(|_| SendError::Canceled)
    }

    /// The program bytes written so far, and the program's length. After a write fails, the count
    /// is a lower bound: it leaves out the piece whose write failed, part of which the port may
    /// have taken.
    pub fn progress(&self) -> (usize, usize) {
        (self.sent.load(Ordering::SeqCst), self.total.load(Ordering::SeqCst))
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
/// it. The program bytes sent when it succeeds.
pub fn send<P: Port>(open: impl FnOnce() -> io::Result<P>, language: Language, program: &Program, control: &Control) -> Result<usize, SendError> {
    control.flags.fetch_and(!PROGRAM_WRITE_ATTEMPTED, Ordering::SeqCst);
    if program.commands.is_empty() {
        return Err(SendError::Empty);
    }
    let (first, rest) = program.split_at_registration();
    let parts = [craft_plotter::stream(first, program.framing), craft_plotter::stream(rest, program.framing)];
    control.total.store(parts.iter().map(Vec::len).sum(), Ordering::SeqCst);
    control.sent.store(0, Ordering::SeqCst);
    control.set_stage(Stage::Opening);
    if control.canceled() {
        return Err(SendError::Canceled);
    }
    let mut port = open().map_err(SendError::Open)?;
    let sent = session(&mut port, language, &parts, control);
    control.set_stage(Stage::Closing);
    let closed = port.close();
    let sent = sent?;
    closed.map_err(SendError::Close)?;
    Ok(sent)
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
        port.write_all(silhouette::INIT.as_bytes()).map_err(SendError::Write)?;
        wait_ready(port, control, Stage::Waiting)?;
    }
    if !first.is_empty() {
        if !port.answers() {
            return Err(SendError::NoReplies);
        }
        sent += write(port, first, sent, control)?;
        wait_ready(port, control, Stage::FindingMarks)?;
    }
    sent += write(port, rest, sent, control)?;
    Ok(sent)
}

/// Writes `bytes` in [`CHUNK_BYTES`] pieces, counting them on from `before`.
fn write<P: Port>(port: &mut P, bytes: &[u8], before: usize, control: &Control) -> Result<usize, SendError> {
    control.set_stage(Stage::Sending);
    for (i, chunk) in bytes.chunks(CHUNK_BYTES).enumerate() {
        control.begin_program_write()?;
        port.write_all(chunk).map_err(SendError::Write)?;
        control.sent.store(before + i * CHUNK_BYTES + chunk.len(), Ordering::SeqCst);
    }
    Ok(bytes.len())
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
            port.write_all(silhouette::STATUS_QUERY.as_bytes()).map_err(SendError::Write)?;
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
