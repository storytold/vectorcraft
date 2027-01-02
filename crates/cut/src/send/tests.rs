//! Tests for sending a program through a port, with a port that records what it is given.

use std::collections::VecDeque;

use craft_plotter::gpgl::silhouette::Generation;
use craft_plotter::{Command, Framing};

use super::*;

/// What a [`Mock`] was given or did, in order.
#[derive(Clone, Debug, PartialEq)]
enum Event {
    Wrote(Vec<u8>),
    Read,
    Paused,
    Closed,
}

/// A port that records its events, answers reads from `replies` (nothing when they run out, or
/// `forever` when set), and fails the write `fail_write` (counted from 0).
#[derive(Default)]
struct Mock {
    events: Vec<Event>,
    replies: VecDeque<&'static [u8]>,
    forever: Option<&'static [u8]>,
    fail_write: Option<usize>,
    fail_read: bool,
    fail_discard: bool,
    files: bool,
    /// Cancels this control after its first write.
    cancel_after_write: Option<std::sync::Arc<Control>>,
    /// Cancels this control after its first read.
    cancel_after_read: Option<std::sync::Arc<Control>>,
    /// Cancels this control while the port drops unread input.
    cancel_during_discard: Option<std::sync::Arc<Control>>,
    /// Cancels this control on the given pause, counted from 1.
    cancel_on_pause: Option<(usize, std::sync::Arc<Control>)>,
    /// A reply that arrives after the first read that times out, and waits to be read.
    late: Option<&'static [u8]>,
    /// What has arrived and not been read.
    arrived: Option<&'static [u8]>,
    /// The writes that take nothing before each write that takes bytes.
    idle: usize,
    /// The writes that took nothing since bytes were taken last.
    idled: usize,
    /// The most bytes one write takes, when set.
    takes: Option<usize>,
    /// Once this many bytes were taken, no write takes any more.
    pauses_after: Option<usize>,
    /// The port is at work on the piece it was offered while it takes nothing.
    holding: bool,
    /// The port holds such a piece now.
    held: bool,
    /// The piece it holds.
    piece: Vec<u8>,
    /// Once it is asked what became of that piece, it took nothing of it.
    drops_piece: bool,
    /// What is asked of `control`, and when.
    asks: Vec<(When, Ask)>,
    control: Option<std::sync::Arc<Control>>,
    /// The calls of `finish`.
    polls: usize,
    /// The calls of `finish` that end with no answer yet, before the one that gives `receipt`.
    unanswered: usize,
    /// Given the stage at each call of `finish`.
    stage_of: Option<std::sync::Arc<Control>>,
    /// The stages at the calls of `finish`.
    stages: Vec<Stage>,
    receipt: Option<Receipt>,
}

/// What a [`Mock`] asks of the send's control.
type Ask = fn(&Control);

/// A moment of a [`Mock`], counted from 1.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    /// So many bytes were taken.
    Taken(usize),
    /// So many writes in a row took nothing.
    Idle(usize),
    /// So many calls of `finish`.
    Polled(usize),
}

impl Mock {
    /// A port that does `asks` with `control`.
    fn asking(control: &std::sync::Arc<Control>, asks: &[(When, Ask)]) -> Self {
        Self { asks: asks.to_vec(), control: Some(std::sync::Arc::clone(control)), ..Self::default() }
    }

    fn at(&self, now: When) {
        for (_, ask) in self.asks.iter().filter(|(when, _)| *when == now) {
            ask(self.control.as_ref().unwrap());
        }
    }

    fn answering(replies: &[&'static [u8]]) -> Self {
        Self { replies: replies.iter().copied().collect(), ..Self::default() }
    }

    fn writes(&self) -> Vec<&[u8]> {
        self.events.iter().filter_map(|e| if let Event::Wrote(b) = e { Some(b.as_slice()) } else { None }).collect()
    }

    fn wrote(&self) -> Vec<u8> {
        self.writes().concat()
    }

    fn count(&self, event: &Event) -> usize {
        self.events.iter().filter(|e| *e == event).count()
    }
}

impl Port for &mut Mock {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(!self.events.contains(&Event::Closed), "written after the port closed");
        if self.idled < self.idle || self.pauses_after.is_some_and(|after| self.wrote().len() >= after) {
            self.idled += 1;
            self.held = self.holding;
            self.piece = bytes.to_vec();
            self.at(When::Idle(self.idled));
            return Ok(0);
        }
        self.held = false;
        self.idled = 0;
        if self.fail_write == Some(self.writes().len()) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
        }
        let taken = &bytes[..bytes.len().min(self.takes.unwrap_or(usize::MAX))];
        self.events.push(Event::Wrote(taken.to_vec()));
        if let Some(control) = &self.cancel_after_write {
            control.cancel();
        }
        if !self.asks.is_empty() {
            self.at(When::Taken(self.wrote().len()));
        }
        Ok(taken.len())
    }
    fn holds(&self) -> bool {
        self.held
    }
    fn settle(&mut self) -> io::Result<Option<usize>> {
        if self.drops_piece {
            self.held = false;
        }
        if !self.held {
            return Ok(Some(0));
        }
        let piece = std::mem::take(&mut self.piece);
        let taken = self.write(&piece)?;
        Ok((!self.held).then_some(taken))
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.events.push(Event::Read);
        let reply = self.arrived.take().or_else(|| self.replies.pop_front()).or(self.forever).unwrap_or_default();
        if reply.is_empty() {
            self.arrived = self.late.take();
        }
        buf[..reply.len()].copy_from_slice(reply);
        if let Some(control) = &self.cancel_after_read {
            control.cancel();
        }
        if self.fail_read {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
        }
        Ok(reply.len())
    }
    fn discard_input(&mut self) -> io::Result<()> {
        self.arrived = None;
        if let Some(control) = &self.cancel_during_discard {
            control.cancel();
        }
        if self.fail_discard {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
        }
        Ok(())
    }
    fn answers(&self) -> bool {
        !self.files
    }
    fn pause(&mut self) {
        self.events.push(Event::Paused);
        if let Some((pause, control)) = &self.cancel_on_pause
            && self.count(&Event::Paused) == *pause
        {
            control.cancel();
        }
    }
    fn finish(&mut self) -> io::Result<Option<Receipt>> {
        if let Some(control) = &self.stage_of {
            self.stages.push(control.stage());
        }
        self.polls += 1;
        self.at(When::Polled(self.polls));
        if self.unanswered > 0 {
            self.unanswered -= 1;
            return Ok(None);
        }
        Ok(Some(self.receipt.unwrap_or(Receipt::Written)))
    }
    fn close(&mut self) {
        self.events.push(Event::Closed);
    }
}

/// A program of `n` commands, each `PD<i>,<i>;`, one per line.
fn hpgl(n: usize) -> Program {
    let commands = (0..n).map(|i| Command::Raw(format!("PD{i},{i};"))).collect();
    Program { commands, framing: Framing::Newline, ..Program::default() }
}

/// A Silhouette program of setup, mark search and cut, waiting for the marks after `wait` commands.
fn marked(wait: Option<usize>) -> Program {
    let raw = |s: &str| Command::Raw(s.to_string());
    let commands = vec![raw("FX10,1"), raw("TB123,1,1,1,1"), raw("M10,10"), raw("D20,20")];
    Program { commands, framing: Framing::Etx, registration_wait: wait, ..Program::default() }
}

const INIT: &[u8] = b"\x1b\x04";
const STATUS: &[u8] = b"\x1b\x05";
const READY: &[u8] = b"    0\x03";

#[test]
fn a_stream_language_sends_exactly_the_program_and_then_closes_the_port() {
    let program = hpgl(400);
    let bytes = program.to_stream();
    assert!(bytes.len() > 2 * CHUNK_BYTES, "the program spans several pieces");
    let control = Control::default();
    let mut port = Mock::default();
    let sent = send(|| Ok(&mut port), Language::Hpgl, &program, &control).unwrap();
    assert_eq!(sent, Sent { bytes: bytes.len(), receipt: Receipt::Written });
    assert_eq!(port.wrote(), bytes);
    assert!(port.writes().iter().all(|w| w.len() <= CHUNK_BYTES));
    assert_eq!(port.events.last(), Some(&Event::Closed));
    assert_eq!(port.count(&Event::Closed), 1);
    assert_eq!(port.count(&Event::Read), 0, "an HP-GL stream asks nothing");
    assert_eq!(control.progress(), (bytes.len(), bytes.len()));
}

#[test]
fn a_failed_open_or_write_is_reported_and_a_failed_write_still_closes_the_port() {
    let control = Control::default();
    let opened = send(|| Err::<&mut Mock, _>(io::Error::new(io::ErrorKind::NotFound, "no cutter")), Language::Gpgl, &hpgl(3), &control);
    assert!(matches!(opened, Err(SendError::Open(e)) if e.kind() == io::ErrorKind::NotFound));
    let mut port = Mock { fail_write: Some(1), ..Mock::default() };
    let written = send(|| Ok(&mut port), Language::Gpgl, &hpgl(400), &control);
    assert!(matches!(written, Err(SendError::Write(e)) if e.kind() == io::ErrorKind::BrokenPipe));
    assert_eq!(port.writes().len(), 1);
    assert_eq!(port.events.last(), Some(&Event::Closed));
    assert_eq!(control.progress().0, CHUNK_BYTES);
}

#[test]
fn a_silhouette_job_waits_for_ready_and_for_the_marks_before_each_part() {
    let program = marked(Some(2));
    let (first, rest) = program.split_at_registration();
    let (first, rest) = (craft_plotter::stream(first, Framing::Etx), craft_plotter::stream(rest, Framing::Etx));
    let control = Control::default();
    // Moving, then ready; then nothing (a read that timed out) and the same query's reply, still
    // moving, then the marks found.
    let mut port = Mock::answering(&[b"    1\x03", READY, b"", b"1\x03", READY]);
    let sent = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control).unwrap();
    assert_eq!(sent.bytes, first.len() + rest.len());
    let s = |b: &[u8]| Event::Wrote(b.to_vec());
    #[rustfmt::skip]
    let expected = vec![
        s(INIT),
        s(STATUS), Event::Read, Event::Paused, s(STATUS), Event::Read,
        s(&first),
        s(STATUS), Event::Read, Event::Read, Event::Paused, s(STATUS), Event::Read,
        s(&rest),
        Event::Closed,
    ];
    assert_eq!(port.events, expected);
}

#[test]
fn a_silhouette_job_without_marks_goes_out_in_one_part_once_ready() {
    let program = marked(None);
    let control = Control::default();
    let mut port = Mock::answering(&[READY]);
    send(|| Ok(&mut port), Language::Silhouette(Generation::Legacy), &program, &control).unwrap();
    assert_eq!(port.writes(), [INIT, STATUS, program.to_stream().as_slice()]);
}

#[test]
fn a_status_reply_in_pieces_is_read_whole_before_the_next_query() {
    let program = marked(None);
    let control = Control::default();
    // Each reply arrives in two reads: the padding, then the digit and its ETX.
    let mut port = Mock::answering(&[b"    ", b"1\x03", b"  ", b"  0\x03"]);
    send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control).unwrap();
    let s = |b: &[u8]| Event::Wrote(b.to_vec());
    #[rustfmt::skip]
    let expected = vec![
        s(INIT),
        s(STATUS), Event::Read, Event::Read, Event::Paused,
        s(STATUS), Event::Read, Event::Read,
        s(&program.to_stream()),
        Event::Closed,
    ];
    assert_eq!(port.events, expected);
}

#[test]
fn a_reply_cut_off_by_a_read_that_timed_out_is_read_on_before_the_next_query() {
    let program = marked(None);
    let control = Control::default();
    // The padding, a read that times out, then the rest of the same reply.
    let mut port = Mock::answering(&[b"    ", b"", b"0\x03"]);
    send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control).unwrap();
    let s = |b: &[u8]| Event::Wrote(b.to_vec());
    #[rustfmt::skip]
    let expected = vec![
        s(INIT),
        s(STATUS), Event::Read, Event::Read, Event::Read,
        s(&program.to_stream()),
        Event::Closed,
    ];
    assert_eq!(port.events, expected);
}

#[test]
fn no_status_query_is_sent_while_an_earlier_one_is_unanswered() {
    let program = marked(Some(2));
    let (first, rest) = program.split_at_registration();
    let (first, rest) = (craft_plotter::stream(first, Framing::Etx), craft_plotter::stream(rest, Framing::Etx));
    let control = Control::default();
    // Ready; then, waiting for the marks, the query's read times out and its reply (still moving)
    // arrives after. The next query is sent only once that reply is read, so the Ready it gets is
    // the answer to a query sent after the mark search began.
    let mut port = Mock { late: Some(b"    1\x03"), ..Mock::answering(&[READY, b"", READY]) };
    send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control).unwrap();
    let s = |b: &[u8]| Event::Wrote(b.to_vec());
    #[rustfmt::skip]
    let expected = vec![
        s(INIT),
        s(STATUS), Event::Read,
        s(&first),
        s(STATUS), Event::Read, Event::Read, Event::Paused, s(STATUS), Event::Read,
        s(&rest),
        Event::Closed,
    ];
    assert_eq!(port.events, expected);
}

#[test]
fn a_status_reply_that_fills_the_buffer_without_ending_stops_the_send() {
    let program = marked(None);
    let control = Control::default();
    // As long as the longest reply, with a ready digit in it, and no ETX.
    let mut long = vec![b' '; silhouette::MAX_REPLY_LEN];
    long[silhouette::MAX_REPLY_LEN - 1] = b'0';
    let mut port = Mock::answering(&[long.leak()]);
    let sent = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control);
    assert!(matches!(&sent, Err(SendError::Read(e)) if e.kind() == io::ErrorKind::InvalidData), "{sent:?}");
    assert_eq!(port.writes(), [INIT, STATUS], "no program and no second query");
    assert_eq!(port.events.last(), Some(&Event::Closed));
}

#[test]
fn a_cancel_is_seen_between_the_pieces_of_a_status_reply() {
    let program = marked(None);
    let control = std::sync::Arc::new(Control::default());
    // A reply that keeps arriving a byte at a time.
    let mut port = Mock { forever: Some(b" "), cancel_after_read: Some(std::sync::Arc::clone(&control)), ..Mock::default() };
    let sent = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control);
    assert!(matches!(sent, Err(SendError::Canceled)), "{sent:?}");
    assert_eq!(port.count(&Event::Read), 1, "no read after the cancel");
    assert_eq!(port.events.last(), Some(&Event::Closed));
}

#[test]
fn a_cancel_during_status_input_discard_closes_without_querying() {
    let program = marked(None);
    let control = std::sync::Arc::new(Control::default());
    let mut port = Mock { cancel_during_discard: Some(std::sync::Arc::clone(&control)), ..Mock::default() };
    let sent = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control);
    assert!(matches!(sent, Err(SendError::Canceled)), "{sent:?}");
    assert_eq!(port.writes(), [INIT], "a canceled send must leave the input drain without issuing a new query");
    assert_eq!(port.events.last(), Some(&Event::Closed));
}

#[test]
fn a_cancel_during_status_read_takes_priority_over_a_complete_reply() {
    let program = marked(None);
    let control = std::sync::Arc::new(Control::default());
    let mut port = Mock { cancel_after_read: Some(std::sync::Arc::clone(&control)), ..Mock::answering(&[b"2\x03"]) };
    let sent = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control);
    assert!(matches!(sent, Err(SendError::Canceled)), "{sent:?}");
    assert_eq!(port.writes(), [INIT, STATUS], "cancellation must prevent the program from being sent");
    assert_eq!(port.events.last(), Some(&Event::Closed));
}

#[test]
fn status_input_errors_are_reported_unless_the_send_is_canceled() {
    let program = marked(None);
    for cancel in [false, true] {
        let control = std::sync::Arc::new(Control::default());
        let mut port = Mock { fail_discard: true, cancel_during_discard: cancel.then(|| std::sync::Arc::clone(&control)), ..Mock::default() };
        let result = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control);
        assert_status_input_error(result, cancel);
        assert_eq!(port.writes(), [INIT]);
        assert_eq!(port.events.last(), Some(&Event::Closed));

        let control = std::sync::Arc::new(Control::default());
        let mut port = Mock { fail_read: true, cancel_after_read: cancel.then(|| std::sync::Arc::clone(&control)), ..Mock::default() };
        let result = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &program, &control);
        assert_status_input_error(result, cancel);
        assert_eq!(port.writes(), [INIT, STATUS]);
        assert_eq!(port.events.last(), Some(&Event::Closed));
    }
}

fn assert_status_input_error(result: Result<Sent, SendError>, cancel: bool) {
    if cancel {
        assert!(matches!(result, Err(SendError::Canceled)), "{result:?}");
    } else {
        assert!(matches!(&result, Err(SendError::Read(error)) if error.kind() == io::ErrorKind::BrokenPipe), "{result:?}");
    }
}

#[test]
fn a_silhouette_without_media_or_that_never_gets_ready_sends_no_program() {
    let program = marked(None);
    let control = Control::default();
    let mut port = Mock::answering(&[b"2\x03"]);
    let unloaded = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo3), &program, &control);
    assert!(matches!(unloaded, Err(SendError::NoMedia)), "{unloaded:?}");
    assert_eq!(port.writes(), [INIT, STATUS]);
    assert!(!control.program_write_attempted());
    assert_eq!(port.events.last(), Some(&Event::Closed));
    let mut port = Mock { forever: Some(b"1\x03"), ..Mock::default() };
    let busy = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo3), &program, &control);
    assert!(matches!(busy, Err(SendError::NotReady)), "{busy:?}");
    assert_eq!(port.count(&Event::Read), READY_POLLS as usize);
    assert!(!port.writes().is_empty(), "the busy port must receive INIT");
    assert_eq!(port.writes()[0], INIT);
    assert!(port.writes().iter().all(|w| *w == INIT || *w == STATUS));
}

#[test]
fn a_cancel_during_the_final_status_pause_takes_priority_over_not_ready() {
    let control = std::sync::Arc::new(Control::default());
    let mut port =
        Mock { forever: Some(b"1\x03"), cancel_on_pause: Some((READY_POLLS as usize, std::sync::Arc::clone(&control))), ..Mock::default() };
    let sent = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo3), &marked(None), &control);
    assert!(matches!(sent, Err(SendError::Canceled)), "{sent:?}");
    assert_eq!(port.count(&Event::Paused), READY_POLLS as usize);
    let writes = port.writes();
    assert_eq!(writes.len(), 1 + READY_POLLS as usize);
    assert_eq!(writes[0], INIT);
    assert!(writes[1..].iter().all(|write| *write == STATUS));
    assert_eq!(port.events.last(), Some(&Event::Closed));
}

#[test]
fn a_job_with_marks_needs_a_port_that_answers() {
    let control = Control::default();
    let mut port = Mock { files: true, ..Mock::default() };
    let sent = send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &marked(Some(2)), &control);
    assert!(matches!(sent, Err(SendError::NoReplies)), "{sent:?}");
    assert!(port.writes().is_empty());
    assert!(!control.program_write_attempted());
    // Without marks, a file takes the whole program with no handshake.
    let mut port = Mock { files: true, ..Mock::default() };
    send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &marked(None), &control).unwrap();
    assert_eq!(port.writes(), [marked(None).to_stream().as_slice()]);
    assert!(control.program_write_attempted());
}

#[test]
fn a_cancel_stops_between_pieces_and_closes_the_port() {
    let control = std::sync::Arc::new(Control::default());
    let mut port = Mock { cancel_after_write: Some(std::sync::Arc::clone(&control)), ..Mock::default() };
    let sent = send(|| Ok(&mut port), Language::Hpgl, &hpgl(400), &control);
    assert!(matches!(sent, Err(SendError::Canceled)), "{sent:?}");
    // The first piece, the rest of the command it ended in, and the commands that lift the pen.
    let job = hpgl(400).to_stream();
    let (piece, rest) = job.split_at(CHUNK_BYTES);
    let line_end = rest.iter().position(|b| *b == b'\n').unwrap() + 1;
    assert_eq!(port.writes(), [piece, &rest[..line_end], b"PU;\nSP0;\n".as_slice()]);
    assert_eq!(control.end(), JobEnd::Delivered);
    assert_eq!(port.events.last(), Some(&Event::Closed));
    // Canceled before it starts, nothing is opened.
    let mut opened = false;
    let again = send(
        || {
            opened = true;
            Ok(&mut port)
        },
        Language::Hpgl,
        &hpgl(1),
        &control,
    );
    assert!(matches!(again, Err(SendError::Canceled)));
    assert!(!opened);
}

#[test]
fn a_port_that_takes_nothing_for_a_while_and_then_goes_on_loses_no_byte() {
    let program = hpgl(400);
    let bytes = program.to_stream();
    // Each write is refused far longer than it takes to call the send stalled, and then takes all
    // of the piece or a part of it.
    for (idle, takes) in [(0, Some(7)), (1, None), (STALLED_WRITES as usize * 20, None), (3, Some(333))] {
        let control = Control::default();
        let mut port = Mock { idle, takes, ..Mock::default() };
        let sent = send(|| Ok(&mut port), Language::Hpgl, &program, &control).unwrap();
        assert_eq!(sent.bytes, bytes.len(), "{idle} {takes:?}");
        assert!(port.wrote() == bytes, "{idle} {takes:?}: the bytes arrive once each and in order");
        assert_eq!(control.progress(), (bytes.len(), bytes.len()), "{idle} {takes:?}");
        assert!(!control.stalled(), "{idle} {takes:?}: the cutter took the whole job");
    }
    // The commands before the program wait as well.
    let mut port = Mock { idle: STALLED_WRITES as usize * 20, ..Mock::answering(&[READY]) };
    send(|| Ok(&mut port), Language::Silhouette(Generation::Cameo4), &marked(None), &Control::default()).unwrap();
    assert_eq!(port.writes(), [INIT, STATUS, marked(None).to_stream().as_slice()]);
}

/// Leaves `control` as a [`Control::leave`] [`LEFT_WAIT`] ago would have, and once more now.
fn left_long_ago(control: &Control) {
    control.deadline.set(Instant::now()).expect("not left before");
    control.leave();
}

#[test]
fn a_send_that_was_left_ends_at_its_deadline_while_the_port_takes_data() {
    // The port takes one byte at a time, and the deadline passes while the end of the canceled job goes out.
    let control = std::sync::Arc::new(Control::default());
    let asking = Mock::asking(&control, &[(When::Taken(20), Control::cancel), (When::Taken(21), left_long_ago)]);
    let mut port = Mock { takes: Some(1), ..asking };
    let sent = send(|| Ok(&mut port), Language::Hpgl, &hpgl(400), &control);
    assert!(matches!(sent, Err(SendError::Canceled)), "{sent:?}");
    assert_eq!(port.wrote().len(), 21, "no write after the deadline");
    assert_eq!((control.end(), control.stalled()), (JobEnd::Missing, false));
    assert_eq!(port.events.last(), Some(&Event::Closed));
}

#[test]
fn the_first_leave_sets_the_deadline() {
    let control = Control::default();
    assert!(!control.gives_up());
    control.leave();
    let deadline = *control.deadline.get().unwrap();
    assert!(control.canceled() && !control.gives_up(), "the cutter still has time");
    control.leave();
    assert_eq!(control.deadline.get(), Some(&deadline), "a later call does not extend it");
}

#[test]
fn a_cancel_ends_a_send_whose_port_takes_nothing() {
    for (language, write) in [(Language::Hpgl, 1), (Language::Hpgl, STALLED_WRITES as usize), (Language::Silhouette(Generation::Cameo4), 2)] {
        let control = std::sync::Arc::new(Control::default());
        let mut port = Mock { idle: usize::MAX, ..Mock::asking(&control, &[(When::Idle(write), Control::cancel)]) };
        let sent = send(|| Ok(&mut port), language, &hpgl(400), &control);
        assert!(matches!(sent, Err(SendError::Canceled)), "{language:?} {write}: {sent:?}");
        assert_eq!(port.idled, write, "{language:?}: no write after the cancel");
        assert_eq!(port.events, [Event::Closed], "{language:?} {write}");
        assert_eq!(control.stalled(), write >= STALLED_WRITES as usize, "{language:?} {write}");
        assert_eq!(control.progress().0, 0, "{language:?} {write}");
        assert_eq!((control.end(), control.program_write_attempted()), (JobEnd::NotNeeded, false), "{language:?} {write}: nothing went out");
    }
    // Once a part of the job was taken, the send goes on offering its end, until nobody waits for it.
    for (ask, writes) in [(Control::stop_waiting as Ask, 70), (left_long_ago as Ask, 70)] {
        let control = std::sync::Arc::new(Control::default());
        let asking = Mock::asking(&control, &[(When::Taken(5), Control::cancel), (When::Idle(70), ask)]);
        let mut port = Mock { takes: Some(1), pauses_after: Some(5), ..asking };
        let sent = send(|| Ok(&mut port), Language::Hpgl, &hpgl(400), &control);
        assert!(matches!(sent, Err(SendError::Canceled)), "{sent:?}");
        assert_eq!(port.idled, writes);
        assert_eq!((control.end(), control.stalled()), (JobEnd::Missing, true));
        assert_eq!(port.events.last(), Some(&Event::Closed));
    }
}

/// A program of each way to frame and end a job, short enough to cancel it at every byte.
fn short_programs() -> Vec<(Language, Program)> {
    let program = |commands: &[&str], framing| Program {
        commands: commands.iter().map(|c| Command::Raw(c.to_string())).collect(),
        framing,
        ..Program::default()
    };
    vec![
        (Language::Hpgl, program(&["IN;", "PU0,0;", "PD40,0,40,40;", "PU;", "SP0;"], Framing::Newline)),
        (Language::Dmpl, program(&["A", "U0,0", "D40,0,40,40,0,40", "U0,0", "@"], Framing::Newline)),
        (Language::Gpgl, program(&["M10,10", "D10,50", "D50,50", "M500,0"], Framing::Etx)),
        (Language::Silhouette(Generation::Cameo4), marked(None)),
        (Language::Silhouette(Generation::Cameo4), marked(Some(2))),
        (Language::Camm(crate::Camm::Gx24), program(&["IN;\r", "PU0,0;\r", "PD40,0;\r", "PU;\r", "!PG;\r"], Framing::Newline)),
    ]
}

#[test]
fn a_cancel_after_any_byte_sends_whole_commands_and_the_end_of_the_job() {
    for (language, program) in short_programs() {
        let job = program.to_stream();
        // The queries that go out with a job are counted too.
        for taken in 1..job.len() + 8 {
            let control = std::sync::Arc::new(Control::default());
            let asking = Mock::asking(&control, &[(When::Taken(taken), Control::cancel)]);
            let mut port = Mock { takes: Some(1), replies: [READY, READY].into(), ..asking };
            let sent = send(|| Ok(&mut port), language, &program, &control);
            let case = format!("{language:?} {taken}");
            let mut wrote = String::from_utf8(port.wrote()).unwrap();
            for query in [INIT, STATUS] {
                wrote = wrote.replace(std::str::from_utf8(query).unwrap(), "");
            }
            assert!(!wrote.contains('\x1b'), "{case}: a query that was begun is finished: {wrote:?}");
            let at = control.progress().0;
            if sent.is_ok() {
                assert_eq!(wrote.as_bytes(), job, "{case}: the whole job had gone out");
                continue;
            }
            assert!(matches!(sent, Err(SendError::Canceled)), "{case}: {sent:?}");
            let then = ending(language, &job, at).then;
            assert_eq!(wrote.as_bytes(), [&job[..at], &then].concat(), "{case}");
            assert_eq!(control.end(), if at == 0 { JobEnd::NotNeeded } else { JobEnd::Delivered }, "{case}");
            assert_eq!(port.polls, usize::from(at > 0), "{case}: the end of the job is waited for");
        }
    }
}

#[test]
fn a_cancel_loses_no_byte_of_a_piece_the_port_holds() {
    let job = hpgl(400).to_stream();
    for idle in [1, 2, 3] {
        let control = std::sync::Arc::new(Control::default());
        let asking = Mock::asking(&control, &[(When::Idle(idle), Control::cancel)]);
        let mut port = Mock { idle: 3, holding: true, ..asking };
        let sent = send(|| Ok(&mut port), Language::Hpgl, &hpgl(400), &control);
        assert!(matches!(sent, Err(SendError::Canceled)), "{idle}: {sent:?}");
        let at = control.progress().0;
        assert!((CHUNK_BYTES..CHUNK_BYTES + 20).contains(&at), "{idle}: {at}");
        assert!(port.wrote() == [&job[..at], b"PU;\nSP0;\n"].concat(), "{idle}");
        assert_eq!(control.end(), JobEnd::Delivered, "{idle}");
    }
    // Nobody waits for the piece any more: it may have gone out, so the head may be down.
    let control = std::sync::Arc::new(Control::default());
    let asking = Mock::asking(&control, &[(When::Idle(2), Control::stop_waiting)]);
    let mut port = Mock { idle: usize::MAX, holding: true, ..asking };
    assert!(matches!(send(|| Ok(&mut port), Language::Hpgl, &hpgl(400), &control), Err(SendError::Canceled)));
    assert_eq!((port.idled, control.end()), (2, JobEnd::Missing));
}

#[test]
fn a_canceled_job_does_not_offer_a_piece_again_that_the_port_gave_back() {
    // The first piece is a part of the program, or the initialization that goes out before it.
    for (language, program) in [(Language::Hpgl, hpgl(400)), (Language::Silhouette(Generation::Cameo4), marked(None))] {
        let control = std::sync::Arc::new(Control::default());
        let asking = Mock::asking(&control, &[(When::Idle(1), Control::cancel)]);
        let mut port = Mock { idle: 1, holding: true, drops_piece: true, ..asking };
        let sent = send(|| Ok(&mut port), language, &program, &control);
        assert!(matches!(sent, Err(SendError::Canceled)), "{language:?}: {sent:?}");
        assert_eq!(port.idled, 1, "{language:?}: the piece was offered once");
        assert_eq!(port.wrote(), b"", "{language:?}: no byte goes out after the cancel");
        assert_eq!((control.end(), control.program_write_attempted()), (JobEnd::NotNeeded, false), "{language:?}");
    }
}

#[test]
fn a_cancel_while_the_port_opens_is_no_fault_of_the_port() {
    for canceled in [true, false] {
        let control = Control::default();
        let open = || {
            if canceled {
                control.cancel();
            }
            Err::<&mut Mock, _>(io::ErrorKind::TimedOut.into())
        };
        let sent = send(open, Language::Hpgl, &hpgl(1), &control);
        assert_eq!(matches!(sent, Err(SendError::Canceled)), canceled, "{sent:?}");
        assert_eq!(matches!(sent, Err(SendError::Open(_))), !canceled, "{sent:?}");
        assert_eq!(control.end(), JobEnd::NotNeeded);
    }
}

#[test]
fn a_connection_that_breaks_in_the_job_leaves_its_end_missing() {
    for write in [0, 1] {
        let control = Control::default();
        let mut port = Mock { fail_write: Some(write), ..Mock::default() };
        assert!(matches!(send(|| Ok(&mut port), Language::Hpgl, &hpgl(400), &control), Err(SendError::Write(_))));
        assert_eq!(control.end(), JobEnd::Missing, "{write}");
    }
    // The connection breaks while the end of a canceled job is sent.
    let control = std::sync::Arc::new(Control::default());
    let mut port = Mock { cancel_after_write: Some(std::sync::Arc::clone(&control)), fail_write: Some(2), ..Mock::default() };
    assert!(matches!(send(|| Ok(&mut port), Language::Hpgl, &hpgl(400), &control), Err(SendError::Canceled)));
    assert_eq!(control.end(), JobEnd::Missing);
    let control = Control::default();
    let refused = send(|| Err::<&mut Mock, _>(io::ErrorKind::ConnectionRefused.into()), Language::Hpgl, &hpgl(1), &control);
    assert!(matches!(refused, Err(SendError::Open(_))));
    assert_eq!(control.end(), JobEnd::NotNeeded);
}

#[test]
fn a_send_reports_whether_the_cutter_confirmed_the_job() {
    for receipt in [Receipt::Confirmed, Receipt::Unconfirmed] {
        let control = std::sync::Arc::new(Control::default());
        let mut port = Mock { unanswered: 3, receipt: Some(receipt), stage_of: Some(std::sync::Arc::clone(&control)), ..Mock::default() };
        let sent = send(|| Ok(&mut port), Language::Hpgl, &hpgl(3), &control).unwrap();
        assert_eq!(port.stages, [Stage::Closing, Stage::Confirming, Stage::Confirming, Stage::Confirming]);
        assert_eq!(control.stage(), Stage::Closing);
        assert_eq!(sent, Sent { bytes: hpgl(3).to_stream().len(), receipt });
        assert_eq!(control.end(), JobEnd::NotNeeded, "{receipt:?}: nobody cut the end off");
        assert_eq!(port.unanswered, 0, "{receipt:?}: the send waited for the answer");
        assert_eq!(port.events.last(), Some(&Event::Closed));
    }
    // A cancel after the last byte does not end the wait, which could cut off the end of the job.
    // Stop Waiting does, and so does the limit once nobody watches the send.
    let long = LONG_WAIT_POLLS as usize;
    for (ask, polls) in [(Control::stop_waiting as Ask, long), (left_long_ago as Ask, long)] {
        let control = std::sync::Arc::new(Control::default());
        let asking = Mock::asking(&control, &[(When::Polled(1), Control::cancel), (When::Polled(long), ask)]);
        let mut port = Mock { unanswered: usize::MAX, ..asking };
        let sent = send(|| Ok(&mut port), Language::Hpgl, &hpgl(3), &control).unwrap();
        assert_eq!(sent, Sent { bytes: hpgl(3).to_stream().len(), receipt: Receipt::Unconfirmed });
        assert_eq!(port.polls, polls);
        assert!(control.waits_long());
        assert_eq!(control.end(), JobEnd::Missing, "the commands that lift the head may be lost");
        assert_eq!(port.events.last(), Some(&Event::Closed));
    }
}

#[test]
fn a_cancel_while_the_port_opens_writes_nothing_and_closes_it() {
    let control = Control::default();
    let mut port = Mock::answering(&[READY]);
    let sent = send(
        || {
            control.cancel();
            Ok(&mut port)
        },
        Language::Silhouette(Generation::Cameo4),
        &marked(None),
        &control,
    );
    assert!(matches!(sent, Err(SendError::Canceled)), "{sent:?}");
    assert!(port.writes().is_empty(), "{:?}", port.events);
    assert_eq!(port.events.last(), Some(&Event::Closed));
}

#[test]
fn an_empty_program_is_refused() {
    let mut port = Mock::default();
    let mut opened = false;
    let sent = send(
        || {
            opened = true;
            Ok(&mut port)
        },
        Language::Hpgl,
        &Program::default(),
        &Control::default(),
    );
    assert!(matches!(sent, Err(SendError::Empty)));
    assert!(!opened);
    assert!(port.events.is_empty());
}
