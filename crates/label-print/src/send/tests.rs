//! Tests for sending a job through a port that the test controls.

use std::cell::{Cell, RefCell};

use super::*;
use crate::{Gray, Layout, Options, Turn};

/// What the port does at a write, which is given the number of the writes before it: takes at most
/// this many bytes, or fails.
type Act<'a> = Box<dyn Fn(usize) -> io::Result<usize> + 'a>;

struct Mock<'a> {
    act: Act<'a>,
    got: &'a RefCell<Vec<u8>>,
    writes: &'a Cell<usize>,
    closes: Option<bool>,
}

impl Port for Mock<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(bytes.len() <= CHUNK_BYTES, "a piece of {} bytes", bytes.len());
        let taken = (self.act)(self.writes.replace(self.writes.get() + 1))?.min(bytes.len());
        self.got.borrow_mut().extend_from_slice(&bytes[..taken]);
        Ok(taken)
    }

    fn settle(&mut self) -> io::Result<Option<usize>> {
        Ok(Some(0))
    }

    /// Says whether the printer confirmed the job, and fails for `None`.
    fn finish(&mut self) -> io::Result<Option<bool>> {
        self.closes.map(Some).ok_or_else(|| io::ErrorKind::BrokenPipe.into())
    }
}

/// How a send ended, the bytes that the printer got and the number of writes.
struct Ended {
    result: Result<Sent, SendError>,
    got: Vec<u8>,
    writes: usize,
}

/// Sends `job` through a port that does `act` at each write and ends as `closes` says.
fn sent_to(job: &Job, control: &Control, closes: Option<bool>, act: Act<'_>) -> Ended {
    let (got, writes) = (RefCell::default(), Cell::new(0));
    let result = send(|| Ok(Mock { act, got: &got, writes: &writes, closes }), job, control);
    Ended { result, got: got.into_inner(), writes: writes.get() }
}

/// As [`sent_to`], for a printer that confirms the job.
fn sent(job: &Job, control: &Control, act: Act<'_>) -> Ended {
    sent_to(job, control, Some(true), act)
}

/// A job of more than ten pieces: a black label of 50 × 30 mm.
fn label_job() -> Job {
    let layout = Layout { width: 400, length: 240, scale: 1.0 };
    let art = Gray::new(400, 240, vec![0; 400 * 240]).unwrap();
    let options = Options { length_mm: Some(30.0), ..Options::default() };
    let job = crate::job(&crate::picture(&art, &layout, Turn::None, 128), &options).unwrap();
    assert!(job.commit() > 10 * CHUNK_BYTES && job.commit() < job.bytes().len());
    job
}

#[test]
fn a_printer_that_takes_little_or_pauses_gets_the_whole_job_once() {
    let job = label_job();
    let pause = IDLE_WRITES as usize - 1;
    let acts: [(&str, Act<'_>); _] = [
        ("one byte at a time", Box::new(|_| Ok(1))),
        ("all", Box::new(|_| Ok(usize::MAX))),
        ("a pause just shorter than the limit before each piece", Box::new(move |n| Ok(if n % (pause + 1) == pause { 700 } else { 0 }))),
        ("interrupted writes", Box::new(|n| if n % 2 == 0 { Err(io::ErrorKind::Interrupted.into()) } else { Ok(300) })),
    ];
    for (name, act) in acts {
        let control = Control::default();
        let sent = sent(&job, &control, act);
        assert_eq!(sent.result.unwrap(), Sent { bytes: job.bytes().len(), confirmed: true }, "{name}");
        assert_eq!(sent.got, job.bytes(), "{name}");
        assert_eq!(control.progress(), (job.bytes().len(), job.bytes().len()), "{name}");
        assert_eq!((control.stage(), control.started()), (Stage::Closing, true), "{name}");
    }
}

#[test]
fn a_printer_that_stops_taking_data_or_breaks_ends_the_send() {
    let job = label_job();
    let control = Control::default();
    let stuck = sent(&job, &control, Box::new(|n| Ok(if n < 3 { 1000 } else { 0 })));
    let Err(SendError::WriteInPart(e)) = stuck.result else { panic!("{:?}", stuck.result) };
    assert_eq!((e.kind(), e.to_string().as_str()), (io::ErrorKind::TimedOut, NO_PROGRESS));
    assert_eq!(stuck.writes, 3 + IDLE_WRITES as usize);
    assert_eq!(control.progress(), (3000, job.bytes().len()));

    // Breaks before the first byte, in the picture and in the commands that print. Only a printer
    // that holds a part of the job has to be turned off and on.
    for taken in [0, 2, job.commit().div_ceil(CHUNK_BYTES)] {
        let broken = sent(&job, &Control::default(), Box::new(|n| if n < taken { Ok(1000) } else { Err(io::ErrorKind::ConnectionReset.into()) }));
        let error = broken.result.unwrap_err();
        let (SendError::Write(e) | SendError::WriteInPart(e)) = &error else { panic!("{error:?}") };
        assert_eq!(e.kind(), io::ErrorKind::ConnectionReset);
        assert_eq!(error.to_string().contains("Turn the printer off and on"), taken > 0, "{taken}: {error}");
        assert_eq!(broken.got, job.bytes()[..job.commit().min(taken * CHUNK_BYTES)]);
    }

    let unclosed = sent_to(&job, &Control::default(), None, Box::new(|_| Ok(1000)));
    assert!(matches!(unclosed.result, Err(SendError::Close(_))), "{:?}", unclosed.result);
}

#[test]
fn a_printer_that_does_not_confirm_the_job_is_named_in_the_result() {
    let job = label_job();
    let unconfirmed = sent_to(&job, &Control::default(), Some(false), Box::new(|_| Ok(1000)));
    assert_eq!(unconfirmed.result.unwrap(), Sent { bytes: job.bytes().len(), confirmed: false });
}

/// A printer that takes the job at once, and then does at each wait for its end what `at_wait` says.
struct Slow<'a> {
    at_write: &'a dyn Fn(),
    at_wait: &'a dyn Fn(u32) -> Option<bool>,
    waits: &'a Cell<u32>,
}

impl Port for Slow<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (self.at_write)();
        Ok(bytes.len())
    }

    fn settle(&mut self) -> io::Result<Option<usize>> {
        Ok(Some(0))
    }

    fn finish(&mut self) -> io::Result<Option<bool>> {
        self.waits.set(self.waits.get() + 1);
        Ok((self.at_wait)(self.waits.get()))
    }
}

#[test]
fn the_wait_for_the_end_of_the_job_ends_by_the_printer_the_person_or_a_closed_window() {
    let job = label_job();
    let long = 3 * CLOSED_WAITS;
    for canceled in [false, true] {
        let run = |control: &Control, at_wait: &dyn Fn(u32) -> Option<bool>| {
            let waits = Cell::new(0);
            let at_write = || {
                if canceled {
                    control.cancel();
                }
            };
            let result = send(|| Ok(Slow { at_write: &at_write, at_wait, waits: &waits }), &job, control);
            let confirmed = match &result {
                Ok(sent) if !canceled => sent.confirmed,
                Err(SendError::Canceled) if canceled => true,
                Err(SendError::CanceledInPart(_)) if canceled => false,
                other => panic!("canceled: {canceled}: {other:?}"),
            };
            (confirmed, waits.get())
        };
        // No limit holds while the window is open.
        assert_eq!(run(&Control::default(), &|n| (n == long).then_some(true)), (true, long));
        let control = Control::default();
        let stop = |n| {
            if n == long {
                control.stop_waiting();
            }
            None
        };
        assert_eq!(run(&control, &stop), (false, long));
        // The window closes at the tenth wait. It opens again and closes once more, which starts the count again.
        let control = Control::default();
        let closed = |n| {
            if [10, 30, 40].contains(&n) {
                control.set_window_closed(n != 30);
            }
            None
        };
        assert_eq!(run(&control, &closed), (false, 40 + CLOSED_WAITS - 1));
    }
}

#[test]
fn stop_waiting_ends_the_writing_of_the_commands_that_print() {
    let job = label_job();
    let pieces = job.commit().div_ceil(CHUNK_BYTES);
    let control = Control::default();
    let act = |n| {
        if n == pieces {
            control.stop_waiting();
        }
        Ok(if n < pieces { 1000 } else { 0 })
    };
    let stopped = sent(&job, &control, Box::new(act));
    assert!(matches!(stopped.result, Err(SendError::WriteInPart(_))), "{:?}", stopped.result);
    assert_eq!(stopped.writes, pieces + 1);
}

#[test]
fn a_cancel_drops_what_went_out_until_the_printing_commands_begin() {
    let job = label_job();
    // The pieces up to the commands that print: a cancel in the last one still stops the label.
    let pieces = job.commit().div_ceil(CHUNK_BYTES);
    for at in [0, 1, 5, pieces - 1] {
        let control = Control::default();
        let canceled = sent(
            &job,
            &control,
            Box::new(|n| {
                if n == at {
                    control.cancel();
                }
                Ok(1000)
            }),
        );
        assert!(matches!(canceled.result, Err(SendError::Canceled)), "{at}: {:?}", canceled.result);
        let part = job.commit().min((at + 1) * CHUNK_BYTES);
        assert_eq!(canceled.got, [&job.bytes()[..part], &job.drop_rest(part)].concat(), "canceled at write {at}");
        assert_eq!(control.progress().0, part, "what drops the job is not counted as a part of it");
    }
    let control = Control::default();
    let late = sent(
        &job,
        &control,
        Box::new(|n| {
            if n == pieces {
                control.cancel();
            }
            Ok(1000)
        }),
    );
    assert_eq!(late.result.unwrap().bytes, job.bytes().len(), "the label is already told to print");
    assert_eq!(late.got, job.bytes());
    assert!(!control.canceled(), "a cancel that came too late is not reported as one");
}

#[test]
fn a_cancel_before_any_byte_went_out_sends_nothing() {
    let job = label_job();
    let control = Control::default();
    let waiting = sent(
        &job,
        &control,
        Box::new(|_| {
            control.cancel();
            Ok(0)
        }),
    );
    assert!(matches!(waiting.result, Err(SendError::Canceled)), "{:?}", waiting.result);
    assert_eq!((waiting.got.len(), waiting.writes), (0, 1));

    let early = Control::default();
    early.cancel();
    let result = send(|| -> io::Result<Mock<'_>> { panic!("the port is not opened") }, &job, &early);
    assert!(matches!(result, Err(SendError::Canceled)), "{result:?}");

    // A cancel ends the opening, whose error is then no failure. Without one it is.
    for canceled in [true, false] {
        let control = Control::default();
        let open = || -> io::Result<Mock<'_>> {
            if canceled {
                control.cancel();
            }
            Err(io::ErrorKind::TimedOut.into())
        };
        let result = send(open, &job, &control);
        assert_eq!(matches!(result, Err(SendError::Canceled)), canceled, "{result:?}");
        assert_eq!(matches!(result, Err(SendError::Open(_))), !canceled, "{result:?}");
    }
}

/// A port that leaves a piece with the system.
struct Unfinished<'a> {
    /// The write that leaves its piece; those before it take all.
    at: usize,
    at_write: &'a dyn Fn(),
    /// What becomes of the piece when it is asked for this many times.
    becomes: &'a dyn Fn(u32) -> io::Result<Option<usize>>,
    piece: Option<Vec<u8>>,
    writes: usize,
    asked: &'a Cell<u32>,
    got: &'a RefCell<Vec<u8>>,
}

impl Port for Unfinished<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.piece.is_some() {
            return Ok(0);
        }
        self.writes += 1;
        if self.writes == self.at + 1 {
            (self.at_write)();
            self.piece = Some(bytes.to_vec());
            return Ok(0);
        }
        self.got.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn settle(&mut self) -> io::Result<Option<usize>> {
        let Some(piece) = self.piece.take() else { return Ok(Some(0)) };
        self.asked.set(self.asked.get() + 1);
        let taken = (self.becomes)(self.asked.get())?;
        match taken {
            Some(n) => self.got.borrow_mut().extend_from_slice(&piece[..n]),
            None => self.piece = Some(piece),
        }
        Ok(taken)
    }

    fn finish(&mut self) -> io::Result<Option<bool>> {
        Ok(Some(true))
    }
}

#[test]
fn a_cancel_waits_for_the_piece_on_its_way_before_it_drops_the_job() {
    let job = label_job();
    for at in [0, 2] {
        for (name, taken, stops, asks) in [
            ("none of it", Some(Some(0)), false, 3),
            ("a part", Some(Some(300)), false, 3),
            ("a failure", None, false, 3),
            ("no answer", Some(None), false, IDLE_CANCEL_WRITES),
            ("no answer, and the person stops waiting", Some(None), true, 1),
        ] {
            let (control, asked, got) = (Control::default(), Cell::new(0), RefCell::default());
            let becomes = |n| {
                assert_eq!(control.stage(), Stage::Closing, "{name}: the person can stop the wait");
                if stops {
                    control.stop_waiting();
                }
                if n < 3 { Ok(None) } else { taken.ok_or_else(|| io::ErrorKind::BrokenPipe.into()) }
            };
            let port = Unfinished { at, at_write: &|| control.cancel(), becomes: &becomes, piece: None, writes: 0, asked: &asked, got: &got };
            let result = send(|| Ok(port), &job, &control);
            assert_eq!(asked.get(), asks, "{name}, write {at}");
            let before = at * CHUNK_BYTES;
            let Some(Some(taken)) = taken else {
                assert!(matches!(result, Err(SendError::CanceledInPart(_))), "{name}, write {at}: {result:?}");
                assert_eq!(*got.borrow(), job.bytes()[..before], "{name}: nothing follows a piece whose end is not known");
                continue;
            };
            assert!(matches!(result, Err(SendError::Canceled)), "{name}, write {at}: {result:?}");
            let part = before + taken;
            let dropped = if part > 0 { job.drop_rest(part) } else { Vec::new() };
            assert_eq!(*got.borrow(), [&job.bytes()[..part], &dropped].concat(), "{name}, write {at}");
            assert_eq!(control.progress().0, part, "{name}, write {at}");
        }
    }
}

#[test]
fn a_send_that_fails_with_a_piece_on_its_way_says_that_a_part_may_print() {
    let job = label_job();
    let (control, asked, got) = (Control::default(), Cell::new(0), RefCell::default());
    let port = Unfinished { at: 0, at_write: &|| (), becomes: &|_| Ok(None), piece: None, writes: 0, asked: &asked, got: &got };
    let result = send(|| Ok(port), &job, &control);
    assert!(matches!(result, Err(SendError::WriteInPart(_))), "{result:?}");
    assert_eq!(control.progress().0, 0);
}

#[test]
fn a_cancel_that_the_printer_does_not_take_says_so() {
    let job = label_job();
    let control = Control::default();
    let stuck = sent(
        &job,
        &control,
        Box::new(|n| {
            control.cancel();
            Ok(if n == 0 { 1000 } else { 0 })
        }),
    );
    assert!(matches!(stuck.result, Err(SendError::CanceledInPart(_))), "{:?}", stuck.result);
    assert_eq!(stuck.writes, 1 + IDLE_CANCEL_WRITES as usize);

    // The port takes it and cannot send it out. Without a part in the printer there is nothing to drop.
    for taken in [0, 1000] {
        let control = Control::default();
        let act = |_| {
            control.cancel();
            Ok(taken)
        };
        let unclosed = sent_to(&job, &control, None, Box::new(act)).result.unwrap_err();
        assert_eq!(matches!(unclosed, SendError::CanceledInPart(_)), taken > 0, "{taken}: {unclosed:?}");
        assert_eq!(matches!(unclosed, SendError::Canceled), taken == 0, "{taken}: {unclosed:?}");
    }
}
