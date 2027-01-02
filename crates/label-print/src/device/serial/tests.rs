//! Tests for the thread of a serial port, with a port that does what the test tells it.

use std::io::ErrorKind;
use std::sync::Arc;

use super::*;

/// A limit that no test reaches unless the port hangs.
const LONG: Duration = Duration::from_secs(60);
/// A limit for what the test holds back.
const SHORT: Duration = Duration::from_millis(1);

/// A port that waits in each write, and in the flush, until the test says what comes of it.
struct Gated {
    /// How many bytes the next write takes, or why it fails. A flush takes its answer here too.
    acts: mpsc::Receiver<io::Result<usize>>,
    got: Arc<Mutex<Vec<u8>>>,
    /// Told when the port closes.
    closed: mpsc::Sender<()>,
}

impl io::Write for Gated {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let taken = self.acts.recv().map_err(|_| ErrorKind::BrokenPipe)??.min(bytes.len());
        self.got.lock().unwrap().extend_from_slice(&bytes[..taken]);
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.acts.recv().map_err(|_| ErrorKind::BrokenPipe)?.map(drop)
    }
}

impl Drop for Gated {
    fn drop(&mut self) {
        let _ = self.closed.send(());
    }
}

/// The test's side of a [`Gated`] port.
struct Gate {
    act: mpsc::Sender<io::Result<usize>>,
    got: Arc<Mutex<Vec<u8>>>,
    closed: mpsc::Receiver<()>,
}

fn gated() -> (Gated, Gate) {
    let ((act, acts), (tell, closed), got) = (mpsc::channel(), mpsc::channel(), Arc::default());
    (Gated { acts, got: Arc::clone(&got), closed: tell }, Gate { act, got, closed })
}

/// An open port at `path`, which no other test uses.
fn opened(path: &str) -> (Worker, Gate) {
    let (port, gate) = gated();
    (Worker::open(path, LONG, &|| false, move || Ok(port)).unwrap(), gate)
}

/// The kind of the error that opening `path` once more gives, if it is held.
fn held(path: &str) -> Option<ErrorKind> {
    Worker::open(path, LONG, &|| false, || Err::<io::Sink, _>(ErrorKind::NotFound.into()))
        .err()
        .map(|e| e.kind())
        .filter(|k| *k != ErrorKind::NotFound)
}

#[test]
fn a_write_that_the_system_holds_up_ends_at_the_limit_and_repeats_no_byte() {
    let job: Vec<u8> = (0..3 * PIECE_BYTES).map(|i| (i % 251) as u8).collect();
    let (mut port, gate) = opened("held-up-write");
    assert_eq!(port.settle(SHORT).unwrap(), Some(0), "nothing was written yet");
    assert_eq!(port.write(&job, SHORT).unwrap(), 0);
    assert_eq!(port.write(&job, SHORT).unwrap(), 0, "the same piece is waited for");
    assert_eq!(port.settle(SHORT).unwrap(), None);
    gate.act.send(Ok(10)).unwrap();
    assert_eq!(port.settle(LONG).unwrap(), Some(10));
    assert_eq!(port.settle(SHORT).unwrap(), Some(0), "the piece is settled");
    // A wait of the port itself that ends without a byte is no answer yet.
    for act in [Err(ErrorKind::TimedOut.into()), Err(ErrorKind::WouldBlock.into()), Err(ErrorKind::Interrupted.into()), Ok(0), Ok(usize::MAX)] {
        gate.act.send(act).unwrap();
    }
    assert_eq!(port.write(&job[10..], LONG).unwrap(), PIECE_BYTES);
    assert_eq!(*gate.got.lock().unwrap(), job[..10 + PIECE_BYTES]);
    gate.act.send(Err(ErrorKind::BrokenPipe.into())).unwrap();
    assert_eq!(port.write(&job, LONG).unwrap_err().kind(), ErrorKind::BrokenPipe);
    assert_eq!(port.settle(SHORT).unwrap(), Some(0), "a piece that failed is not waited for");
}

#[test]
fn a_port_is_closed_and_its_path_free_once_the_end_has_gone_out() {
    // With and without a piece that is still on its way when the job ends, and a flush that fails.
    for (path, unfinished, fails) in [("end", false, false), ("end-after-piece", true, false), ("end-fails", false, true)] {
        let (mut port, gate) = opened(path);
        if unfinished {
            assert_eq!(port.write(b"label", SHORT).unwrap(), 0);
        }
        assert!(!port.finish(SHORT).unwrap(), "{path}");
        assert_eq!(held(path), Some(ErrorKind::ResourceBusy), "{path}");
        if unfinished {
            gate.act.send(Ok(5)).unwrap();
        }
        gate.act.send(if fails { Err(ErrorKind::BrokenPipe.into()) } else { Ok(0) }).unwrap();
        let end = port.finish(LONG);
        assert_eq!(end.map_err(|e| e.kind()), if fails { Err(ErrorKind::BrokenPipe) } else { Ok(true) }, "{path}");
        gate.closed.try_recv().expect("the port is closed before the end is told");
        assert_eq!(held(path), None, "{path}");
        assert_eq!(*gate.got.lock().unwrap(), if unfinished { &b"label"[..] } else { b"" }, "{path}");
        assert_eq!(port.write(b"more", SHORT).unwrap_err().kind(), ErrorKind::NotConnected, "{path}");
    }
}

#[test]
fn a_port_that_is_given_up_stays_busy_until_the_system_lets_go_of_it() {
    let (mut port, gate) = opened("given-up");
    assert_eq!(port.write(b"label", SHORT).unwrap(), 0);
    drop(port);
    assert_eq!(held("given-up"), Some(ErrorKind::ResourceBusy));
    gate.act.send(Ok(5)).unwrap();
    gate.closed.recv().expect("the thread closes the port");
    assert_eq!(*gate.got.lock().unwrap(), b"label", "nothing is written after the piece");
}

#[test]
fn opening_ends_at_the_limit_or_with_a_cancel_and_a_late_port_is_closed() {
    for (path, limit, canceled) in [("late", SHORT, false), ("canceled", LONG, true)] {
        let (port, gate) = gated();
        let (let_open, opens) = mpsc::channel::<()>();
        let error = Worker::open(path, limit, &|| canceled, move || {
            let _ = opens.recv();
            Ok(port)
        });
        let error = error.err().expect("the port has not opened");
        assert_eq!(error.kind() == ErrorKind::TimedOut, !canceled, "{path}: {error}");
        assert_eq!(held(path), Some(ErrorKind::ResourceBusy), "{path}");
        let_open.send(()).unwrap();
        gate.closed.recv().expect("the late port is closed");
        assert!(gate.got.lock().unwrap().is_empty(), "{path}");
    }
}

#[test]
fn a_port_that_does_not_open_gives_its_error_and_leaves_the_path_free() {
    for _ in 0..2 {
        let refused = Worker::open("refused", LONG, &|| false, || Err::<io::Sink, _>(ErrorKind::PermissionDenied.into()));
        assert_eq!(refused.err().map(|e| e.kind()), Some(ErrorKind::PermissionDenied));
    }
}
