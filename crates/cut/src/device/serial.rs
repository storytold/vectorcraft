//! A serial port whose opening and writes have a time limit.
//!
//! The system can hold up the opening of a serial port, for a paired Bluetooth device that is off,
//! and a write, while the device holds back data. Neither can be stopped from outside. Each port
//! therefore has a thread of its own, which opens it and writes to it, and a [`Worker`] waits for
//! that thread only as long as its caller says. The thread ends, and closes the port, once the
//! system lets go of it. Until then the path takes no other job.

use std::io;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The most bytes handed to the system at a time: about two seconds at the slowest speed taken, so
/// that the system has taken a piece soon after the device goes on.
const PIECE_BYTES: usize = 256;
/// How often a wait asks whether it was canceled.
const CANCEL_WAIT: Duration = Duration::from_millis(50);
/// How long to wait before a piece that the port took nothing of is handed over again.
const RETRY_WAIT: Duration = Duration::from_millis(10);
/// Why a serial port does not open while the system still holds it for another job.
const BUSY: &str = "this serial port is still in use by the job before. Turn the plotter on and make it ready so that it takes the rest, or unplug it, and then send again";
/// Why opening a serial port was given up.
const OPEN_TOO_LONG: &str = "opening the serial port took too long. Check that the plotter is on and near this computer";

/// What the thread of a port does next.
enum Order {
    /// Write this piece once.
    Write(Vec<u8>),
    /// Send out what the system holds queued, and close the port.
    Finish,
}

/// An open serial port, used through its thread.
pub(super) struct Worker {
    /// Taken when the job ends.
    orders: Option<mpsc::Sender<Order>>,
    /// The bytes taken of each piece, and a last answer once the port is closed.
    answers: mpsc::Receiver<io::Result<usize>>,
    /// Whether a piece was handed over whose answer has not come.
    pending: bool,
}

impl Worker {
    /// Opens the port at `path` with `open` on a thread of its own, and waits for it at most `limit`
    /// or until `canceled` says so. A port that opens later is closed at once.
    pub(super) fn open<W: io::Write + 'static>(
        path: &str,
        limit: Duration,
        canceled: &dyn Fn() -> bool,
        open: impl FnOnce() -> io::Result<W> + Send + 'static,
    ) -> io::Result<Self> {
        let held = Held::claim(path)?;
        let (orders, next) = mpsc::channel();
        let (tell, answers) = mpsc::channel();
        std::thread::Builder::new().name("serial-port".into()).spawn(move || {
            let last = serve(open, &next, &tell);
            // The port is closed by now, and its path is free before the last answer comes.
            drop(held);
            // The send may have stopped waiting, and the receiver with it.
            let _ = tell.send(last);
        })?;
        wait(&answers, limit, OPEN_TOO_LONG, canceled)?;
        Ok(Self { orders: Some(orders), answers, pending: false })
    }

    /// Hands over the start of `bytes` and waits at most `limit` for the system to take it. Returns
    /// how many bytes were taken, and 0 when that is not known by then. The system can still take the
    /// piece after a 0, so the next call waits for the same piece and has to be given the same
    /// bytes. Other bytes can follow once [`Self::settle`] has told what became of the piece.
    pub(super) fn write(&mut self, bytes: &[u8], limit: Duration) -> io::Result<usize> {
        let deadline = Instant::now() + limit;
        loop {
            if !self.pending {
                let piece = bytes.get(..PIECE_BYTES).unwrap_or(bytes).to_vec();
                self.orders.as_ref().ok_or_else(super::closed)?.send(Order::Write(piece)).map_err(|_| stopped())?;
                self.pending = true;
            }
            let taken = self.settle(deadline.saturating_duration_since(Instant::now()))?;
            let left = deadline.saturating_duration_since(Instant::now());
            if taken != Some(0) || left.is_zero() {
                return Ok(taken.unwrap_or(0));
            }
            std::thread::sleep(left.min(RETRY_WAIT));
            // A piece handed over now would be on its way when this returns.
            if Instant::now() >= deadline {
                return Ok(0);
            }
        }
    }

    /// Waits at most `limit` for the piece that the last [`Self::write`] left with the system.
    /// Returns how many bytes of it were taken, `None` while that is not known, and 0 when no piece
    /// was left.
    pub(super) fn settle(&mut self, limit: Duration) -> io::Result<Option<usize>> {
        if !self.pending {
            return Ok(Some(0));
        }
        let taken = self.answer(limit);
        self.pending = matches!(taken, Ok(None));
        taken
    }

    /// Ends the job at the first call, and waits at most `limit` until the system has sent
    /// everything out and the port is closed. Returns whether that has happened.
    pub(super) fn finish(&mut self, limit: Duration) -> io::Result<bool> {
        if let Some(orders) = self.orders.take() {
            orders.send(Order::Finish).map_err(|_| stopped())?;
        }
        let deadline = Instant::now() + limit;
        if self.settle(limit)?.is_none() {
            return Ok(false);
        }
        Ok(self.answer(deadline.saturating_duration_since(Instant::now()))?.is_some())
    }

    /// The thread's next answer, or `None` when it does not come within `limit`.
    fn answer(&self, limit: Duration) -> io::Result<Option<usize>> {
        match self.answers.recv_timeout(limit) {
            Ok(answer) => answer.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(stopped()),
        }
    }
}

/// The work of a port's thread: opens the port with `open`, does the orders that come from `next`,
/// and answers each through `tell`. Returns the last answer once the port is closed.
fn serve<W: io::Write>(
    open: impl FnOnce() -> io::Result<W>,
    next: &mpsc::Receiver<Order>,
    tell: &mpsc::Sender<io::Result<usize>>,
) -> io::Result<usize> {
    let mut port = open()?;
    let mut listening = tell.send(Ok(0)).is_ok();
    while listening {
        match next.recv() {
            Ok(Order::Write(piece)) => listening = tell.send(write_once(&mut port, &piece)).is_ok(),
            Ok(Order::Finish) => return port.flush().map(|()| 0),
            Err(mpsc::RecvError) => break,
        }
    }
    Ok(0)
}

/// Writes the start of `piece` and returns how many bytes `port` took: 0 when its own wait ended
/// before it took any.
fn write_once(port: &mut impl io::Write, piece: &[u8]) -> io::Result<usize> {
    loop {
        match port.write(piece) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => return Ok(0),
            other => return other,
        }
    }
}

/// Waits for the first result in `done` at most `limit`; past it, the error is `timeout`. Ends with an
/// error as soon as `canceled` says so.
pub(super) fn wait<T>(done: &mpsc::Receiver<io::Result<T>>, limit: Duration, timeout: &str, canceled: &dyn Fn() -> bool) -> io::Result<T> {
    let deadline = Instant::now() + limit;
    loop {
        if canceled() {
            return Err(io::Error::other("connecting was canceled"));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match done.recv_timeout(left.min(CANCEL_WAIT)) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Disconnected) => return Err(stopped()),
            Err(RecvTimeoutError::Timeout) if left <= CANCEL_WAIT => return Err(io::Error::new(io::ErrorKind::TimedOut, timeout.to_owned())),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// The error of a thread that ended without a result.
fn stopped() -> io::Error {
    io::Error::other("the connection stopped")
}

/// The paths of the serial ports that a thread opens, writes to or closes, also when nobody waits
/// for it any more.
static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Keeps the path of a serial port in [`HELD`].
struct Held(String);

impl Held {
    /// Holds `path`, or fails when it is held.
    fn claim(path: &str) -> io::Result<Self> {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        if held.iter().any(|p| p == path) {
            return Err(io::Error::new(io::ErrorKind::ResourceBusy, BUSY));
        }
        held.push(path.to_owned());
        Ok(Self(path.to_owned()))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        HELD.lock().unwrap_or_else(PoisonError::into_inner).retain(|p| *p != self.0);
    }
}

#[cfg(test)]
mod tests;
