//! Sending a label job to a printer over any [`Port`].
//!
//! The job goes out in pieces of at most [`CHUNK_BYTES`]. A cancel is seen between them, also while
//! the printer takes nothing, until the commands that print begin ([`Job::commit`]). When a part of
//! the job has gone out by then, the printer is sent what makes it drop that part
//! ([`Job::drop_rest`]), so that the next job does not join it. What the printer sends is never
//! read for its meaning: the result says what was sent, and a raw port does not tell whether a
//! label came out.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;

use crate::Job;

/// The most bytes handed to the port at a time.
pub const CHUNK_BYTES: usize = 1000;
/// The writes in a row in which a printer may take nothing before the send fails. With the wait of
/// `device`'s ports this is one minute.
pub const IDLE_WRITES: u32 = 120;
/// As [`IDLE_WRITES`], for what makes the printer drop a canceled job.
pub const IDLE_CANCEL_WRITES: u32 = 10;
/// How long one [`Port::finish`] waits for the printer.
pub const FINISH_WAIT: Duration = Duration::from_millis(100);
/// The waits for the printer to take the end of the job once the window of the send has closed: ten
/// minutes. While the window is open, only the person ends the wait.
pub const CLOSED_WAITS: u32 = 6000;
/// The error when the wait for the printer to drop a canceled job ended without an answer.
const NOT_CONFIRMED: &str = "the printer has not confirmed it";
/// The error when the person stopped waiting before the commands that print went out.
const STOPPED: &str = "waiting was stopped";
/// The error of a printer that stopped taking data.
const NO_PROGRESS: &str = "the printer takes no more data. Check the paper and the cover";

/// A byte pipe to a printer.
pub trait Port {
    /// Writes the start of `bytes` and returns how many bytes were taken: 0 when the printer is not
    /// known to have taken any within the port's wait. After a 0, the same bytes are written again, or
    /// [`Self::settle`] is called.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize>;
    /// Waits, up to the port's wait, for a piece that the last [`Self::write`] left unfinished.
    /// Returns how many bytes of it were taken: `None` while that is not known, and 0 when no piece was
    /// left.
    fn settle(&mut self) -> io::Result<Option<usize>>;
    /// Ends the job at the first call, and waits up to [`FINISH_WAIT`] for the printer to take the
    /// rest of it. `None` while the printer may still be taking it: closing the port then can cut
    /// off the end. Otherwise whether the printer is known to have taken all of it.
    fn finish(&mut self) -> io::Result<Option<bool>>;
}

impl<P: Port + ?Sized> Port for Box<P> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (**self).write(bytes)
    }
    fn settle(&mut self) -> io::Result<Option<usize>> {
        (**self).settle()
    }
    fn finish(&mut self) -> io::Result<Option<bool>> {
        (**self).finish()
    }
}

/// A job that was sent whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sent {
    /// The bytes that the port has taken.
    pub bytes: usize,
    /// Whether a network printer closed its side of the connection after the job, or a serial port has
    /// sent everything out. It does not tell whether a label came out.
    pub confirmed: bool,
}

/// What a send is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// Opening the port.
    #[default]
    Opening,
    /// Writing the job. It can be canceled.
    Sending,
    /// Writing the commands that print, or what drops a canceled job, and closing the port.
    Closing,
}

impl Stage {
    const ALL: [Self; 3] = [Self::Opening, Self::Sending, Self::Closing];

    fn index(self) -> u8 {
        Self::ALL.iter().position(|s| *s == self).map_or(0, |i| i as u8)
    }
}

/// The [`Control::fate`] of a send that can still be canceled.
const OPEN: u8 = 0;
/// The fate of a send that was canceled before the commands that print.
const CANCELED: u8 = 1;
/// The fate of a send that has reached the commands that print.
const COMMITTED: u8 = 2;

/// Shared between a send and the window that shows it: its stage and progress, and the request
/// to cancel it.
#[derive(Debug, Default)]
pub struct Control {
    /// [`OPEN`], [`CANCELED`] or [`COMMITTED`]. The first of a cancel and the commands that print
    /// decides.
    fate: AtomicU8,
    stopped: AtomicBool,
    window_closed: AtomicBool,
    started: AtomicBool,
    stage: AtomicU8,
    sent: AtomicUsize,
    total: AtomicUsize,
}

impl Control {
    /// Asks the send to stop before its next piece. Does nothing once the commands that print have
    /// begun.
    pub fn cancel(&self) {
        self.decide(CANCELED);
    }

    /// Whether a cancel was asked for in time.
    pub fn canceled(&self) -> bool {
        self.fate.load(Ordering::SeqCst) == CANCELED
    }

    /// Makes `fate` the send's, unless another was decided before. Returns whether it is the send's.
    fn decide(&self, fate: u8) -> bool {
        match self.fate.compare_exchange(OPEN, fate, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => true,
            Err(before) => before == fate,
        }
    }

    /// Ends a send in [`Stage::Closing`] without waiting for the printer any longer, which can cut off
    /// the end of the job.
    pub fn stop_waiting(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Says whether the window that shows the send is closed. Nobody can stop the wait then, so it
    /// ends after [`CLOSED_WAITS`].
    pub fn set_window_closed(&self, closed: bool) {
        self.window_closed.store(closed, Ordering::SeqCst);
    }

    /// What the send is doing.
    pub fn stage(&self) -> Stage {
        Stage::ALL.get(usize::from(self.stage.load(Ordering::SeqCst))).copied().unwrap_or_default()
    }

    /// Whether a write of the job was attempted. A write that failed may have delivered bytes that
    /// [`Self::progress`] does not count.
    pub fn started(&self) -> bool {
        self.started.load(Ordering::SeqCst)
    }

    /// The bytes of the job the port has taken, and the job's length.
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
    #[error("could not connect to the printer: {0}")]
    Open(io::Error),
    #[error("could not write to the printer: {0}")]
    Write(io::Error),
    /// As [`Self::Write`], after the printer took a part of the job.
    #[error("could not write to the printer: {0}. Part of the label may have printed. Turn the printer off and on before the next label.")]
    WriteInPart(io::Error),
    #[error("could not close the connection, so the printer may not have received the whole job: {0}")]
    Close(io::Error),
    #[error("sending was canceled")]
    Canceled,
    #[error("sending was canceled, but the printer could not be told to drop the part it received: turn it off and on before the next label ({0})")]
    CanceledInPart(io::Error),
}

/// Opens a port with `open`, sends `job` through it and closes it. `control` belongs to this send
/// alone.
pub fn send<P: Port>(open: impl FnOnce() -> io::Result<P>, job: &Job, control: &Control) -> Result<Sent, SendError> {
    control.started.store(false, Ordering::SeqCst);
    control.sent.store(0, Ordering::SeqCst);
    control.total.store(job.bytes().len(), Ordering::SeqCst);
    control.set_stage(Stage::Opening);
    if control.canceled() {
        return Err(SendError::Canceled);
    }
    let mut port = open().map_err(|e| if control.canceled() { SendError::Canceled } else { SendError::Open(e) })?;
    control.set_stage(Stage::Sending);
    let written = write_job(&mut port, job, control);
    control.set_stage(Stage::Closing);
    match written {
        Ok(()) => Ok(Sent { bytes: job.bytes().len(), confirmed: finish(&mut port, control).map_err(SendError::Close)? }),
        // What makes the printer drop its part was written, and has to arrive.
        Err(SendError::Canceled) if control.progress().0 > 0 => Err(match finish(&mut port, control) {
            Ok(true) => SendError::Canceled,
            Ok(false) => SendError::CanceledInPart(io::Error::other(NOT_CONFIRMED)),
            Err(e) => SendError::CanceledInPart(e),
        }),
        Err(e) => {
            // The connection is broken or nothing went out, so there is no end to wait for.
            let _ = port.finish();
            Err(e)
        }
    }
}

/// Waits for the printer to take the end of what was written. Returns whether it is known to have
/// taken it, which it is not when the wait was stopped.
fn finish<P: Port>(port: &mut P, control: &Control) -> io::Result<bool> {
    let mut waits = 0;
    loop {
        if let Some(confirmed) = port.finish()? {
            return Ok(confirmed);
        }
        waits = if control.window_closed.load(Ordering::SeqCst) { waits + 1 } else { 0 };
        if control.stopped() || waits >= CLOSED_WAITS {
            return Ok(false);
        }
    }
}

/// Writes `job`, or the part of it that went out before it was canceled and what makes the printer
/// drop that part.
fn write_job<P: Port>(port: &mut P, job: &Job, control: &Control) -> Result<(), SendError> {
    let count = |n: usize| {
        control.sent.fetch_add(n, Ordering::SeqCst);
    };
    let go_on = || {
        let go_on = !control.canceled();
        if go_on {
            control.started.store(true, Ordering::SeqCst);
        }
        go_on
    };
    let (cancelable, rest) = job.bytes().split_at_checked(job.commit()).unwrap_or((job.bytes(), Default::default()));
    if write(port, cancelable, IDLE_WRITES, go_on, count).map_err(|e| failed(port, e, control))? && control.decide(COMMITTED) {
        control.set_stage(Stage::Closing);
        return write_end(port, rest, IDLE_WRITES, control, count).map_err(|e| failed(port, e, control));
    }
    control.set_stage(Stage::Closing);
    settle(port, control, count).map_err(SendError::CanceledInPart)?;
    let (sent, _) = control.progress();
    if sent > 0 {
        write_end(port, &job.drop_rest(sent), IDLE_CANCEL_WRITES, control, |_| {}).map_err(SendError::CanceledInPart)?;
    }
    Err(SendError::Canceled)
}

/// The error of a write of the job that failed with `e`. The printer can hold a part of the job when
/// it took one, or when it is not known what became of the last piece.
fn failed<P: Port>(port: &mut P, e: io::Error, control: &Control) -> SendError {
    let settled = matches!(port.settle(), Ok(Some(0)));
    if settled && control.progress().0 == 0 { SendError::Write(e) } else { SendError::WriteInPart(e) }
}

/// Waits for the piece that a canceled write left unfinished, and tells `taken` how much of it went
/// out. What makes the printer drop the job depends on it. Fails when that is still not known after
/// [`IDLE_CANCEL_WRITES`] waits, or when the person stops waiting.
fn settle<P: Port>(port: &mut P, control: &Control, taken: impl Fn(usize)) -> io::Result<()> {
    for _ in 0..IDLE_CANCEL_WRITES {
        if let Some(n) = port.settle()? {
            taken(n);
            return Ok(());
        }
        if control.stopped() {
            return Err(io::Error::other(STOPPED));
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, NO_PROGRESS))
}

/// [`write`]s `bytes`, which end a job, unless the person stops waiting.
fn write_end<P: Port>(port: &mut P, bytes: &[u8], idle_writes: u32, control: &Control, taken: impl Fn(usize)) -> io::Result<()> {
    let left = std::cell::Cell::new(bytes.len());
    let count = |n: usize| {
        left.set(left.get() - n);
        taken(n);
    };
    write(port, bytes, idle_writes, || !control.stopped(), count)?;
    if left.get() == 0 { Ok(()) } else { Err(io::Error::other(STOPPED)) }
}

/// Writes `bytes` while `go_on` says so, asked before each piece, and tells `taken` how much of
/// each piece went out. Returns whether all went out. Fails after `idle_writes` writes in a row
/// that the printer took nothing of.
fn write<P: Port>(port: &mut P, bytes: &[u8], idle_writes: u32, go_on: impl Fn() -> bool, taken: impl Fn(usize)) -> io::Result<bool> {
    let mut rest = bytes;
    let mut idle = 0;
    while !rest.is_empty() {
        if !go_on() {
            return Ok(false);
        }
        let piece = rest.get(..CHUNK_BYTES).unwrap_or(rest);
        match port.write(piece) {
            Ok(0) => {
                idle += 1;
                if idle >= idle_writes {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, NO_PROGRESS));
                }
            }
            Ok(n) => {
                idle = 0;
                let n = n.min(piece.len());
                taken(n);
                rest = rest.get(n..).unwrap_or_default();
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(go_on())
}

#[cfg(test)]
mod tests;
