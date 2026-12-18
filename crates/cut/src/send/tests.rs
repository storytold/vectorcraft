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
}

impl Mock {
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
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        assert!(!self.events.contains(&Event::Closed), "written after the port closed");
        if self.fail_write == Some(self.writes().len()) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
        }
        self.events.push(Event::Wrote(bytes.to_vec()));
        if let Some(control) = &self.cancel_after_write {
            control.cancel();
        }
        Ok(())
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
    fn close(&mut self) -> io::Result<()> {
        self.events.push(Event::Closed);
        Ok(())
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
    assert_eq!(sent, bytes.len());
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
    assert_eq!(sent, first.len() + rest.len());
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

fn assert_status_input_error(result: Result<usize, SendError>, cancel: bool) {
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
    assert_eq!(port.writes().len(), 1);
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
