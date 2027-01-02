//! Tests for reading and writing a GCC cutter's panel, with a port that records what it is given.

use std::collections::VecDeque;

use super::*;
use crate::gcc::BladeOffset;

/// What a [`Mock`] was given or did, in order.
#[derive(Clone, Debug, PartialEq)]
enum Event {
    Wrote(Vec<u8>),
    Discarded,
    Closed,
}

/// A port that answers each query with the reads queued for it in `replies` (one inner list per
/// query, each read bringing one piece), and nothing once they run out. `stale` arrives before the
/// first query and is dropped by a discard.
#[derive(Default)]
struct Mock {
    events: Vec<Event>,
    replies: VecDeque<VecDeque<&'static [u8]>>,
    current: VecDeque<&'static [u8]>,
    stale: Option<&'static [u8]>,
    files: bool,
    reads: usize,
    fail_close: bool,
    cancel_on_discard: Option<std::sync::Arc<Control>>,
    /// Cancels this control during the numbered read.
    cancel_on_read: Option<(usize, std::sync::Arc<Control>)>,
    fail_on_read: Option<usize>,
    /// The writes that still take nothing.
    idle: u32,
    /// Breaks the connection after taking part of the first write, without reporting a count.
    fail_first_write: bool,
    /// What `finish` reports, [`Receipt::Written`] when unset.
    receipt: Option<Receipt>,
}

impl Mock {
    fn answering(replies: &[&[&'static [u8]]]) -> Self {
        Self { replies: replies.iter().map(|r| r.iter().copied().collect()).collect(), ..Self::default() }
    }

    fn wrote(&self) -> Vec<u8> {
        self.events.iter().filter_map(|e| if let Event::Wrote(b) = e { Some(b.clone()) } else { None }).collect::<Vec<_>>().concat()
    }
}

impl Port for &mut Mock {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(!self.events.contains(&Event::Closed), "written after the port closed");
        if self.idle > 0 {
            self.idle -= 1;
            return Ok(0);
        }
        if self.fail_first_write {
            self.events.push(Event::Wrote(bytes[..1].to_vec()));
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the serial connection broke"));
        }
        self.events.push(Event::Wrote(bytes.to_vec()));
        self.current = self.replies.pop_front().unwrap_or_default();
        Ok(bytes.len())
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        if let Some((number, control)) = &self.cancel_on_read
            && self.reads == *number
        {
            control.cancel();
        }
        if self.fail_on_read == Some(self.reads) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "mock read timed out"));
        }
        let piece = match self.stale.take() {
            Some(stale) => stale,
            None => match self.current.pop_front() {
                Some(piece) => piece,
                None => return Ok(0),
            },
        };
        let n = piece.len().min(buf.len());
        buf[..n].copy_from_slice(&piece[..n]);
        Ok(n)
    }
    fn discard_input(&mut self) -> io::Result<()> {
        if let Some(control) = &self.cancel_on_discard {
            control.cancel();
        }
        self.stale = None;
        self.events.push(Event::Discarded);
        Ok(())
    }
    fn answers(&self) -> bool {
        !self.files
    }
    fn pause(&mut self) {}
    fn finish(&mut self) -> io::Result<Option<Receipt>> {
        if self.fail_close { Err(io::Error::other("close failed")) } else { Ok(Some(self.receipt.unwrap_or(Receipt::Written))) }
    }
    fn close(&mut self) {
        self.events.push(Event::Closed);
    }
}

#[test]
fn writing_the_panel_reports_whether_the_cutter_confirmed_the_settings() {
    let settings = PanelSettings { force_g: Some(100), ..PanelSettings::default() };
    for receipt in [Receipt::Written, Receipt::Confirmed, Receipt::Unconfirmed] {
        let mut mock = Mock { receipt: Some(receipt), ..Mock::default() };
        let written = write(|| Ok(&mut mock), Series::JaguarV, &settings, &Control::default());
        assert_eq!(written.unwrap(), receipt);
    }
}

#[test]
fn a_failed_first_panel_write_can_have_delivered_partial_settings() {
    let settings = PanelSettings { force_g: Some(100), ..PanelSettings::default() };
    let mut mock = Mock { fail_first_write: true, ..Mock::default() };
    let result = write(|| Ok(&mut mock), Series::JaguarV, &settings, &Control::default());
    assert!(matches!(&result, Err(PanelError::Partial(error)) if error.kind() == io::ErrorKind::BrokenPipe), "{result:?}");
    assert_eq!(mock.wrote(), gcc::panel_settings(Series::JaguarV, &settings).unwrap()[..1]);
    assert_eq!(mock.events.last(), Some(&Event::Closed));
}

#[test]
fn panel_settings_that_were_begun_are_finished_after_a_cancel() {
    /// Takes one byte at a time, and does `ask` once `at` bytes were taken. Then takes nothing when
    /// `pauses` is set.
    struct Slow<'a> {
        control: &'a Control,
        at: usize,
        ask: fn(&Control),
        pauses: bool,
        wrote: Vec<u8>,
    }
    impl Port for &mut Slow<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.pauses && self.wrote.len() == self.at {
                return Ok(0);
            }
            self.wrote.push(bytes[0]);
            if self.wrote.len() == self.at {
                (self.ask)(self.control);
            }
            Ok(1)
        }
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn finish(&mut self) -> io::Result<Option<Receipt>> {
            Ok(Some(Receipt::Written))
        }
        fn close(&mut self) {}
    }
    let settings = PanelSettings { force_g: Some(100), ..PanelSettings::default() };
    let bytes = gcc::panel_settings(Series::JaguarV, &settings).unwrap();
    for at in 1..=bytes.len() {
        let control = Control::default();
        let mut slow = Slow { control: &control, at, ask: Control::cancel, pauses: false, wrote: Vec::new() };
        assert_eq!(write(|| Ok(&mut slow), Series::JaguarV, &settings, &control).unwrap(), Receipt::Written, "{at}");
        assert_eq!(slow.wrote, bytes, "{at}");
    }
    // Stop Waiting and the limit both end settings that were begun, and say so.
    for ask in [Control::stop_waiting as fn(&Control), |_: &Control| {}] {
        let control = Control::default();
        let mut slow = Slow { control: &control, at: 1, ask, pauses: true, wrote: Vec::new() };
        let stopped = write(|| Ok(&mut slow), Series::JaguarV, &settings, &control).unwrap_err();
        assert!(matches!(&stopped, PanelError::Partial(_)), "{stopped:?}");
        assert!(stopped.to_string().ends_with("The plotter may have received part of the settings."), "{stopped}");
    }
}

#[test]
fn a_cancel_while_the_port_holds_the_panel_settings_waits_to_learn_what_was_taken() {
    /// Holds the bytes of its first `holds` offers and cancels the request. Tells what it took of them
    /// from `settles`, and takes all that is offered after those.
    struct Held<'a> {
        control: &'a Control,
        holds: usize,
        settles: VecDeque<Option<usize>>,
        piece: Option<Vec<u8>>,
        offers: usize,
        wrote: Vec<u8>,
    }
    impl Port for &mut Held<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.offers += 1;
            if self.offers <= self.holds {
                self.piece = Some(bytes.to_vec());
                self.control.cancel();
                return Ok(0);
            }
            self.piece = None;
            self.wrote.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn holds(&self) -> bool {
            self.piece.is_some()
        }
        fn settle(&mut self) -> io::Result<Option<usize>> {
            let told = self.settles.pop_front().unwrap();
            if let Some(taken) = told {
                let piece = self.piece.take().unwrap();
                self.wrote.extend_from_slice(&piece[..taken]);
            }
            Ok(told)
        }
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn finish(&mut self) -> io::Result<Option<Receipt>> {
            Ok(Some(Receipt::Written))
        }
        fn close(&mut self) {}
    }
    let settings = PanelSettings { force_g: Some(100), ..PanelSettings::default() };
    let bytes = gcc::panel_settings(Series::JaguarV, &settings).unwrap();
    // How many offers the port holds, what it tells, and how often it is offered bytes. Once a part was
    // taken, the rest is offered as without a cancel: nothing is settled, also when the port holds it.
    for (holds, settles, offers) in
        [(1, vec![Some(0)], 1), (1, vec![None, Some(0)], 1), (1, vec![Some(1)], 2), (2, vec![Some(1)], 3), (1, vec![None, Some(bytes.len())], 1)]
    {
        let control = Control::default();
        let begun = settles.last().is_some_and(|told| *told != Some(0));
        let mut held = Held { control: &control, holds, settles: settles.clone().into(), piece: None, offers: 0, wrote: Vec::new() };
        let written = write(|| Ok(&mut held), Series::JaguarV, &settings, &control);
        if begun {
            assert_eq!(written.unwrap(), Receipt::Written, "{settles:?}");
            assert_eq!(held.wrote, bytes, "{settles:?}: settings that were begun are finished");
        } else {
            assert!(matches!(&written, Err(PanelError::Canceled)), "{settles:?}: {written:?}");
            assert_eq!(held.wrote, b"", "{settles:?}: no byte goes out after the cancel");
        }
        assert_eq!(held.offers, offers, "{settles:?}");
    }
}

#[test]
fn a_panel_request_fails_when_the_cutter_keeps_taking_nothing() {
    let settings = PanelSettings { force_g: Some(100), ..PanelSettings::default() };
    for (idle, taken) in [(IDLE_WRITES - 1, true), (IDLE_WRITES, false)] {
        let mut mock = Mock { idle, ..Mock::default() };
        let result = write(|| Ok(&mut mock), Series::JaguarV, &settings, &Control::default());
        if taken {
            assert!(result.is_ok(), "{idle}: {result:?}");
            assert_eq!(mock.wrote(), gcc::panel_settings(Series::JaguarV, &settings).unwrap(), "{idle}");
        } else {
            assert!(matches!(&result, Err(PanelError::Write(e)) if e.kind() == io::ErrorKind::TimedOut), "{idle}: {result:?}");
            assert_eq!(mock.events, [Event::Closed], "{idle}");
        }
    }
}

const MODEL: &[u8] = b"0,1,Jaguar V 61\r\n";
const CONDITIONS: &[u8] = b"1,30,95,275,3,1,0,0\r\n";
const MEDIA: &[u8] = b"0,0,40000,24400\r\n";

#[test]
fn reading_asks_for_the_model_the_settings_and_the_media_in_turn() {
    let mut mock = Mock::answering(&[&[MODEL], &[CONDITIONS], &[MEDIA]]);
    let report = read(|| Ok(&mut mock), &Control::default()).unwrap();
    assert_eq!(report.model.as_deref(), Some("Jaguar V 61"));
    assert_eq!(report.conditions.force_g, 95);
    assert_eq!(report.conditions.blade_offset, Some(BladeOffset::Mm0_275));
    assert_eq!(report.media, Some(Media { length_mm: 1000.0, width_mm: 610.0 }));
    assert!(report.unread.is_empty(), "{:?}", report.unread);
    let expected = [
        Event::Discarded,
        Event::Wrote(Query::Model.bytes().to_vec()),
        Event::Discarded,
        Event::Wrote(Query::Conditions.bytes().to_vec()),
        Event::Discarded,
        Event::Wrote(Query::Media.bytes().to_vec()),
        Event::Closed,
    ];
    assert_eq!(mock.events, expected);
}

#[test]
fn a_reply_ends_at_its_lf_and_one_split_across_reads_is_joined() {
    // The settings come in three pieces; nothing past the LF is read as part of the reply.
    let mut mock = Mock::answering(&[&[MODEL], &[b"1,30,1", b"20,500,", b"3,1,0,0\r\nnot this"], &[MEDIA]]);
    let report = read(|| Ok(&mut mock), &Control::default()).unwrap();
    assert_eq!(report.conditions.force_g, 120);
    assert_eq!(report.conditions.blade_offset, Some(BladeOffset::Mm0_5));
    // Three reads for the settings, one each for the others: no read waits after a reply's LF.
    assert_eq!(mock.reads, 5);
}

#[test]
fn bytes_that_arrived_before_a_query_are_not_read_as_its_reply() {
    let mut mock = Mock { stale: Some(b"9,9,Old Name\r\n"), ..Mock::answering(&[&[MODEL], &[CONDITIONS], &[MEDIA]]) };
    let report = read(|| Ok(&mut mock), &Control::default()).unwrap();
    assert_eq!(report.model.as_deref(), Some("Jaguar V 61"));
}

#[test]
fn an_unreadable_model_or_media_is_listed_and_unreadable_settings_are_an_error() {
    let mut mock = Mock::answering(&[&[b"0,1\r\n"], &[CONDITIONS], &[b"0,0,lots,24400\r\n"]]);
    let report = read(|| Ok(&mut mock), &Control::default()).unwrap();
    assert_eq!((report.model, report.media), (None, None));
    assert_eq!(report.unread.len(), 2, "{:?}", report.unread);
    assert!(report.unread[0].starts_with("model name: "), "{:?}", report.unread);
    assert!(report.unread[1].starts_with("media size: "), "{:?}", report.unread);

    let mut bad = Mock::answering(&[&[MODEL], &[b"1,30,heavy,275,3,1,0,0\r\n"]]);
    assert!(matches!(read(|| Ok(&mut bad), &Control::default()), Err(PanelError::Invalid(_))));
    assert_eq!(bad.events.last(), Some(&Event::Closed), "the port is closed after an error");
}

#[test]
fn a_query_with_no_answer_names_the_query() {
    let mut mock = Mock::answering(&[&[MODEL]]);
    let err = read(|| Ok(&mut mock), &Control::default()).unwrap_err();
    assert!(matches!(err, PanelError::NoAnswer("panel settings")), "{err}");
    assert_eq!(err.to_string(), "the cutter did not answer the panel settings query");
}

#[test]
fn a_file_cannot_answer_so_nothing_is_asked() {
    let mut mock = Mock { files: true, ..Mock::default() };
    assert!(matches!(read(|| Ok(&mut mock), &Control::default()), Err(PanelError::NoReplies)));
    assert_eq!(mock.events, [Event::Closed]);
}

#[test]
fn a_cancel_stops_reading_before_the_next_query() {
    let control = std::sync::Arc::new(Control::default());
    let mut mock = Mock { cancel_on_read: Some((1, std::sync::Arc::clone(&control))), ..Mock::answering(&[&[MODEL], &[CONDITIONS], &[MEDIA]]) };
    assert!(matches!(read(|| Ok(&mut mock), &control), Err(PanelError::Canceled)));
    assert_eq!(mock.wrote(), Query::Model.bytes(), "only the first query went out");

    let canceled = Control::default();
    canceled.cancel();
    let mut opened = false;
    let result = read(
        || {
            opened = true;
            Ok(&mut mock)
        },
        &canceled,
    );
    assert!(matches!(result, Err(PanelError::Canceled)));
    assert!(!opened, "a canceled read opens nothing");
}

#[test]
fn cancellation_during_the_final_read_takes_precedence_over_its_result() {
    for (case, media, fail_on_read) in [("complete reply", MEDIA, None), ("no answer", b"", None), ("read error", b"", Some(3))] {
        let control = std::sync::Arc::new(Control::default());
        let mut mock = Mock {
            cancel_on_read: Some((3, std::sync::Arc::clone(&control))),
            fail_on_read,
            ..Mock::answering(&[&[MODEL], &[CONDITIONS], &[media]])
        };
        let result = read(|| Ok(&mut mock), &control);
        assert!(matches!(result, Err(PanelError::Canceled)), "{case}: {result:?}");
        assert_eq!(mock.reads, 3, "{case}: the final media query was read");
        assert_eq!(mock.events.last(), Some(&Event::Closed), "{case}: the port was closed");
    }
}

#[test]
fn writing_sends_the_panel_command_and_refuses_settings_before_opening() {
    let settings = PanelSettings { blade_offset: Some(BladeOffset::Mm0_25), force_g: Some(150), ..PanelSettings::default() };
    let mut mock = Mock::default();
    write(|| Ok(&mut mock), Series::JaguarV, &settings, &Control::default()).unwrap();
    assert_eq!(mock.wrote(), gcc::panel_settings(Series::JaguarV, &settings).unwrap());
    assert_eq!(mock.events.last(), Some(&Event::Closed));

    // 400 g is past the Expert II's 350 g, and no setting at all is nothing to write: neither opens
    // the port.
    for (series, refused) in
        [(Series::ExpertII, PanelSettings { force_g: Some(400), ..PanelSettings::default() }), (Series::RxII, PanelSettings::default())]
    {
        let mut opened = false;
        let result = write(
            || {
                opened = true;
                Ok(&mut mock)
            },
            series,
            &refused,
            &Control::default(),
        );
        assert!(matches!(result, Err(PanelError::Invalid(_))), "{result:?}");
        assert!(!opened);
    }
}

#[test]
fn cancellation_during_open_closes_without_writing() {
    let settings = PanelSettings { force_g: Some(100), ..PanelSettings::default() };
    for fail_close in [false, true] {
        let control = Control::default();
        let mut mock = Mock { fail_close, ..Mock::default() };
        let result = write(
            || {
                control.cancel();
                Ok(&mut mock)
            },
            Series::JaguarV,
            &settings,
            &control,
        );
        assert!(matches!(result, Err(PanelError::Canceled)), "{result:?}");
        assert_eq!(mock.events, [Event::Closed]);
    }
    let mut mock = Mock { fail_close: true, ..Mock::default() };
    assert!(matches!(write(|| Ok(&mut mock), Series::JaguarV, &settings, &Control::default()), Err(PanelError::Close(_))));
    assert!(!mock.wrote().is_empty(), "an active request still writes");
}

#[test]
fn cancellation_during_discard_closes_without_querying() {
    let control = std::sync::Arc::new(Control::default());
    let mut mock = Mock { cancel_on_discard: Some(control.clone()), ..Mock::default() };
    assert!(matches!(read(|| Ok(&mut mock), &control), Err(PanelError::Canceled)));
    assert_eq!(mock.events, [Event::Discarded, Event::Closed]);
}

#[test]
fn unterminated_replies_are_rejected_before_parsing_numeric_prefixes() {
    for prefix in [b"0,0,40000,24".as_slice(), &[b'1'; gcc::MAX_REPLY_LEN]] {
        let mut mock = Mock::answering(&[&[MODEL], &[CONDITIONS], &[prefix]]);
        let result = read(|| Ok(&mut mock), &Control::default());
        assert!(matches!(result, Err(PanelError::Read(ref e)) if e.kind() == io::ErrorKind::InvalidData), "{result:?}");
        assert_eq!(mock.events.last(), Some(&Event::Closed));
    }
}

#[test]
fn media_split_before_its_last_digits_and_a_reply_at_the_limit_are_complete() {
    let mut mock = Mock::answering(&[&[MODEL], &[CONDITIONS], &[b"0,0,40000,24", b"400\r", b"\n"]]);
    let report = read(|| Ok(&mut mock), &Control::default()).unwrap();
    assert_eq!(report.media, Some(Media { length_mm: 1000.0, width_mm: 610.0 }));
    const LIMIT: [u8; gcc::MAX_REPLY_LEN] = {
        let mut bytes = [b'1'; gcc::MAX_REPLY_LEN];
        bytes[gcc::MAX_REPLY_LEN - 1] = b'\n';
        bytes
    };
    let mut mock = Mock::answering(&[&[&LIMIT]]);
    assert_eq!(ask(&mut &mut mock, Query::Media, &Control::default()).unwrap(), LIMIT);
}
