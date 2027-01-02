//! A font file fetched in as many requests as it takes: [`fetch`] asks for the file, and when its
//! bytes stop arriving asks for the rest of it. What arrived stays in the [`Download`] when the
//! fetch fails, so a later one goes on from there. The whole file is checked against its integrity
//! value once it is there, and a file with other bytes is dropped.
//!
//! [`Connection`] makes the requests and keeps the time: the browser's in `fonts`, a scripted one
//! in the tests. [`Waiting`] holds who gets each file that is being fetched.

use std::collections::BTreeMap;

use sha2::{Digest as _, Sha256};

use crate::font_timeout::Limits;

/// The fewest new bytes a request brings for [`fetch`] to ask for the rest at once.
const MIN_GAIN: usize = 64 * 1024;

/// What a server answered, before the bytes.
pub struct Answer {
    pub status: u16,
    /// The `Content-Range` header.
    pub content_range: Option<String>,
    /// Whether the file is sent compressed (`Content-Encoding`), so that a range counts other bytes
    /// than those that arrive.
    pub encoded: bool,
}

/// One request at a time for one file.
pub trait Connection {
    /// Ask for the file, or for the bytes `range` (a `Range` header) names, and give up after
    /// `wait_ms`. A request made before is ended.
    async fn ask(&mut self, range: Option<&str>, wait_ms: i32) -> Result<Answer, String>;
    /// How many bytes of the answer come next ([`Connection::take`]), `None` after the last; gives up
    /// after `wait_ms`.
    async fn next(&mut self, wait_ms: i32) -> Result<Option<usize>, String>;
    /// A copy of the bytes that [`Connection::next`] counted.
    fn take(&mut self) -> Vec<u8>;
    fn now_ms(&self) -> f64;
}

/// The part of a file that has arrived.
pub struct Download {
    /// `sha256-<base64>`, or empty for a file without one.
    integrity: String,
    /// The most bytes the file may have.
    limit: usize,
    /// The most bytes that may arrive for it, in all its requests.
    budget: usize,
    /// How long the file is, when that is known before it is fetched.
    size: Option<usize>,
    /// How long the file is, when the answer for a part of it says so.
    len: Option<usize>,
    bytes: Vec<u8>,
    /// The hash of `bytes`.
    hash: Sha256,
    /// All bytes that arrived, those dropped again included.
    received: usize,
}

impl Download {
    pub fn new(integrity: &str, limit: usize) -> Self {
        Self { integrity: integrity.into(), limit, budget: usize::MAX, size: None, len: None, bytes: Vec::new(), hash: Sha256::new(), received: 0 }
    }

    /// For a file known to be `size` bytes long, which is then also the most it may have.
    pub fn of_size(self, size: usize) -> Self {
        Self { size: Some(size), limit: size, ..self }
    }

    /// With at most `budget` bytes arriving in all the requests made for it.
    pub fn within(self, budget: usize) -> Self {
        Self { budget, ..self }
    }

    /// How many of the file's bytes are there.
    pub fn kept(&self) -> usize {
        self.bytes.len()
    }

    /// All bytes that arrived in the requests made for it.
    pub fn received(&self) -> usize {
        self.received
    }

    fn clear(&mut self) {
        self.len = None;
        self.bytes = Vec::new();
        self.hash = Sha256::new();
    }

    /// Only a file with an integrity value is put together from the answers of several requests: it
    /// shows whether they were of the same file.
    fn can_go_on(&self) -> bool {
        !self.integrity.is_empty()
    }

    /// The `Range` header for the bytes that are missing, `None` for the whole file.
    fn range(&self) -> Option<String> {
        (self.can_go_on() && !self.bytes.is_empty()).then(|| format!("bytes={}-", self.bytes.len()))
    }

    /// Whether the bytes that follow `answer` go after those there. A server may answer a request for
    /// a part with the whole file, which then starts again.
    fn begin(&mut self, answer: &Answer, asked_for_range: bool) -> Result<(), String> {
        match answer.status {
            206 => {
                if asked_for_range
                    && let Some((first, len)) = answer.content_range.as_deref().and_then(first_byte_and_len)
                    && first == self.bytes.len()
                    && !answer.encoded
                {
                    self.len = len;
                    return Ok(());
                }
                Err("the server answered with another part of the file".into())
            }
            200..=299 => {
                self.clear();
                Ok(())
            }
            status => Err(format!("HTTP {status}")),
        }
    }

    /// Add the next `len` bytes, which `take` copies when the file may have them.
    fn add(&mut self, len: usize, take: impl FnOnce() -> Vec<u8>) -> Result<(), String> {
        self.received = self.received.saturating_add(len);
        if len > self.limit.saturating_sub(self.bytes.len()) {
            self.clear();
            return Err(format!("the file is longer than {} bytes", self.limit));
        }
        if self.received > self.budget {
            self.clear();
            return Err(format!("more than {} bytes arrived", self.budget));
        }
        let chunk = take();
        self.hash.update(&chunk);
        self.bytes.extend(chunk);
        Ok(())
    }

    fn matches(&self) -> bool {
        self.integrity.is_empty() || self.integrity == format!("sha256-{}", vectorcraft_format::base64_encode(&self.hash.clone().finalize()))
    }

    /// Whether an answer with `status` that ended without an error left out the end of the file. A
    /// server may give fewer bytes than the range asks for, and a connection that closes can look like
    /// the end of a whole file. A short answer to a request for the whole file is more likely an error
    /// page, so one under [`MIN_GAIN`] bytes is not taken for the start of the file.
    fn ended_early(&self, status: u16) -> bool {
        let kept = self.bytes.len();
        if status == 206 {
            self.len.or(self.size).is_none_or(|len| kept < len)
        } else {
            self.size.is_some_and(|size| (MIN_GAIN..size).contains(&kept))
        }
    }

    /// The file, once its last byte has arrived.
    fn finish(&mut self) -> Result<Vec<u8>, String> {
        let matches = self.matches();
        let bytes = std::mem::take(&mut self.bytes);
        self.clear();
        if matches { Ok(bytes) } else { Err("SHA-256 mismatch".into()) }
    }
}

/// The first byte that a `Content-Range` value (`bytes 5-9/10`) names, and the length of the whole
/// file, which it gives as `*` when it is not known.
fn first_byte_and_len(content_range: &str) -> Option<(usize, Option<usize>)> {
    let (first, rest) = content_range.trim().strip_prefix("bytes")?.trim_start().split_once('-')?;
    let (_, len) = rest.split_once('/')?;
    Some((first.parse().ok()?, len.trim().parse().ok()))
}

/// Fetch the rest of `file` over `connection` within `limits`. A request that ends early, or whose
/// bytes stop arriving, is followed by one for what is missing as long as each brings at least
/// [`MIN_GAIN`] bytes more. An unusable answer to a range request starts the file over once.
pub async fn fetch(file: &mut Download, connection: &mut impl Connection, limits: Limits) -> Result<Vec<u8>, String> {
    let started = connection.now_ms();
    let mut restarted = false;
    loop {
        let before = file.kept();
        let range = file.range();
        let wait_ms = limits.wait_ms(started, connection.now_ms()).ok_or("the download took too long")?;
        let answer = connection.ask(range.as_deref(), wait_ms).await?;
        let asked_for_range = range.is_some();
        if let Err(error) = file.begin(&answer, asked_for_range) {
            let status = answer.status;
            if matches!(status, 206 | 416) || (asked_for_range && (400..=499).contains(&status) && !matches!(status, 408 | 425 | 429)) {
                file.clear();
                if asked_for_range && !restarted && file.received < file.budget && limits.wait_ms(started, connection.now_ms()).is_some() {
                    restarted = true;
                    continue;
                }
            }
            return Err(error);
        }
        let error = match read_answer(file, connection, limits, started).await {
            Ok(()) if file.ended_early(answer.status) => "the answer ended before the file".into(),
            Ok(()) => return file.finish(),
            Err(error) => error,
        };
        // The digest identifies a complete file even when the answer does not establish its length.
        if file.can_go_on() && file.matches() {
            return file.finish();
        }
        let more = file.can_go_on() && file.kept() >= before.saturating_add(MIN_GAIN);
        if !more || limits.wait_ms(started, connection.now_ms()).is_none() {
            return Err(error);
        }
    }
}

/// Read the bytes up to the end of the answer.
async fn read_answer(file: &mut Download, connection: &mut impl Connection, limits: Limits, started: f64) -> Result<(), String> {
    let wait = |now: f64| limits.wait_ms(started, now).ok_or("the download took too long");
    while let Some(len) = connection.next(wait(connection.now_ms())?).await? {
        file.add(len, || connection.take())?;
    }
    Ok(())
}

/// Takes a file, or the reason why its fetch failed.
pub type Arrived = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

/// Who gets the files that are being fetched, by URL. The interface and the documents can need one
/// file at the same time, and one fetch brings it to both.
#[derive(Default)]
pub struct Waiting(BTreeMap<&'static str, Vec<Arrived>>);

impl Waiting {
    /// Have `arrived` take the file at `url` when its fetch ends. Returns whether none is running, so
    /// that the caller has to start one.
    pub fn add(&mut self, url: &'static str, arrived: Arrived) -> bool {
        let waiting = self.0.entry(url).or_default();
        waiting.push(arrived);
        waiting.len() == 1
    }

    /// The fetch of the file at `url` has ended: everyone who waits for the file, in the order they
    /// asked.
    pub fn end(&mut self, url: &str) -> Vec<Arrived> {
        self.0.remove(url).unwrap_or_default()
    }
}

/// Give what a fetch ended with to everyone who waited for it.
pub fn hand_out(result: Result<Vec<u8>, String>, mut waiting: Vec<Arrived>) {
    let Some(last) = waiting.pop() else { return };
    for arrived in waiting {
        arrived(result.clone());
    }
    last(result);
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::task::{Context, Poll, Waker};

    use super::*;
    use crate::font_timeout::STALL_MS;

    /// What the scripted server does next.
    enum Event {
        Answer(u16, Option<String>),
        /// The rest of the compressed file from this byte on.
        EncodedPart(usize),
        /// These bytes of the file, after so many milliseconds.
        Bytes(std::ops::Range<usize>, f64),
        End,
        /// No byte arrives any more: the wait runs out.
        Stall,
        Cut,
    }

    struct Script {
        file: Vec<u8>,
        events: VecDeque<Event>,
        /// The bytes that arrived last.
        chunk: Vec<u8>,
        now: f64,
        asked: Vec<Option<String>>,
    }

    impl Script {
        fn new(file: &[u8], events: impl IntoIterator<Item = Event>) -> Self {
            Self { file: file.to_vec(), events: events.into_iter().collect(), chunk: Vec::new(), now: 0.0, asked: Vec::new() }
        }

        fn wait_out<T>(&mut self, wait_ms: i32) -> Result<T, String> {
            self.now += f64::from(wait_ms);
            Err("stalled".into())
        }
    }

    impl Connection for Script {
        async fn ask(&mut self, range: Option<&str>, wait_ms: i32) -> Result<Answer, String> {
            self.asked.push(range.map(str::to_string));
            match self.events.pop_front() {
                Some(Event::Answer(status, content_range)) => Ok(Answer { status, content_range, encoded: false }),
                Some(Event::EncodedPart(from)) => {
                    Ok(Answer { status: 206, content_range: Some(format!("bytes {from}-{}/{LEN}", LEN - 1)), encoded: true })
                }
                Some(Event::Stall) => self.wait_out(wait_ms),
                _ => Err("no answer".into()),
            }
        }

        async fn next(&mut self, wait_ms: i32) -> Result<Option<usize>, String> {
            match self.events.pop_front() {
                Some(Event::Bytes(_, after)) if after > f64::from(wait_ms) => self.wait_out(wait_ms),
                Some(Event::Bytes(range, after)) => {
                    self.now += after;
                    self.chunk = self.file[range].to_vec();
                    Ok(Some(self.chunk.len()))
                }
                Some(Event::End) => Ok(None),
                Some(Event::Stall) => self.wait_out(wait_ms),
                _ => Err("cut".into()),
            }
        }

        fn take(&mut self) -> Vec<u8> {
            std::mem::take(&mut self.chunk)
        }

        fn now_ms(&self) -> f64 {
            self.now
        }
    }

    /// The scripted connection never waits, so the fetch ends in one poll.
    fn run(file: &mut Download, script: &mut Script, limits: Limits) -> Result<Vec<u8>, String> {
        let fetch = std::pin::pin!(fetch(file, script, limits));
        match fetch.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => result,
            Poll::Pending => panic!("the scripted connection waited"),
        }
    }

    fn font(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    fn integrity(bytes: &[u8]) -> String {
        format!("sha256-{}", vectorcraft_format::base64_encode(&Sha256::digest(bytes)))
    }

    fn whole() -> Event {
        Event::Answer(200, None)
    }

    fn part(from: usize, len: usize) -> Event {
        Event::Answer(206, Some(format!("bytes {from}-{}/{len}", len - 1)))
    }

    const LIMITS: Limits = Limits::within(600_000);
    const LEN: usize = 4 * MIN_GAIN;

    #[test]
    fn a_stalled_download_goes_on_where_it_stopped() {
        let bytes = font(LEN);
        let mut file = Download::new(&integrity(&bytes), LEN);
        let half = LEN / 2;
        let events = [whole(), Event::Bytes(0..half, 10.0), Event::Stall, part(half, LEN), Event::Bytes(half..LEN, 10.0), Event::End];
        let mut script = Script::new(&bytes, events);
        assert_eq!(run(&mut file, &mut script, LIMITS), Ok(bytes));
        assert_eq!(script.asked, [None, Some(format!("bytes={half}-"))]);
        assert_eq!(script.now, 20.0 + f64::from(STALL_MS), "one stall is waited out");
        assert_eq!(file.received(), LEN, "no byte is fetched twice");
    }

    /// A download that stalls again without new bytes fails, long before the time the whole file may
    /// take, and the next fetch asks for the rest.
    #[test]
    fn a_failed_download_keeps_what_arrived_for_the_next_one() {
        let bytes = font(LEN);
        let mut file = Download::new(&integrity(&bytes), LEN);
        let mut stalls = Script::new(&bytes, [whole(), Event::Bytes(0..MIN_GAIN, 0.0), Event::Stall, Event::Stall]);
        assert_eq!(run(&mut file, &mut stalls, LIMITS), Err("stalled".into()));
        assert_eq!((stalls.now, file.kept()), (2.0 * f64::from(STALL_MS), MIN_GAIN));
        let mut offline = Script::new(&bytes, [Event::Cut]);
        assert_eq!(run(&mut file, &mut offline, LIMITS), Err("no answer".into()));
        assert_eq!(offline.asked.len(), 1, "a request that brings nothing is not repeated at once");
        for status in [408, 425, 429, 503] {
            let mut busy = Script::new(&bytes, [Event::Answer(status, None)]);
            assert_eq!(run(&mut file, &mut busy, LIMITS), Err(format!("HTTP {status}")));
            assert_eq!(busy.asked, [Some(format!("bytes={MIN_GAIN}-"))]);
            assert_eq!(file.kept(), MIN_GAIN);
        }
        let mut back = Script::new(&bytes, [part(MIN_GAIN, LEN), Event::Bytes(MIN_GAIN..LEN, 0.0), Event::End]);
        assert_eq!(run(&mut file, &mut back, LIMITS), Ok(bytes));
        assert_eq!(back.asked, [Some(format!("bytes={MIN_GAIN}-"))]);
    }

    /// Bytes that keep arriving are waited for however long the whole takes, up to its own limit.
    #[test]
    fn a_slow_download_is_not_a_stalled_one() {
        let bytes = font(LEN);
        let slow = f64::from(STALL_MS) - 1.0;
        let events = || {
            let parts = (0..4).map(move |i| Event::Bytes(i * MIN_GAIN..(i + 1) * MIN_GAIN, slow));
            std::iter::once(whole()).chain(parts).chain([Event::End])
        };
        let mut file = Download::new(&integrity(&bytes), LEN);
        let mut script = Script::new(&bytes, events());
        assert_eq!(run(&mut file, &mut script, LIMITS), Ok(bytes.clone()));
        assert_eq!(script.asked, [None]);
        let mut file = Download::new(&integrity(&bytes), LEN);
        let mut short = Script::new(&bytes, events());
        let total_ms = 2 * STALL_MS;
        assert_eq!(run(&mut file, &mut short, Limits { total_ms, ..LIMITS }), Err("stalled".into()));
        assert_eq!((short.now, short.asked.len(), file.kept()), (f64::from(total_ms), 1, 2 * MIN_GAIN));
    }

    #[test]
    fn a_server_without_ranges_sends_the_file_again() {
        let bytes = font(LEN);
        let mut file = Download::new(&integrity(&bytes), LEN);
        let events = [whole(), Event::Bytes(0..MIN_GAIN, 0.0), Event::Cut, whole(), Event::Bytes(0..LEN, 0.0), Event::End];
        assert_eq!(run(&mut file, &mut Script::new(&bytes, events), LIMITS), Ok(bytes));
        assert_eq!(file.received(), MIN_GAIN + LEN);
    }

    #[test]
    fn a_server_may_answer_with_a_shorter_part() {
        let bytes = font(LEN);
        let mut file = Download::new(&integrity(&bytes), LEN);
        let step = |i: usize| Event::Bytes(i * MIN_GAIN..(i + 1) * MIN_GAIN, 0.0);
        let events = [whole(), step(0), Event::Cut, part(MIN_GAIN, LEN), step(1), Event::End, part(2 * MIN_GAIN, LEN), step(2), step(3), Event::End];
        let mut script = Script::new(&bytes, events);
        assert_eq!(run(&mut file, &mut script, LIMITS), Ok(bytes));
        assert_eq!(script.asked, [None, Some(format!("bytes={MIN_GAIN}-")), Some(format!("bytes={}-", 2 * MIN_GAIN))]);
    }

    #[test]
    fn a_server_can_send_several_parts_without_a_total() {
        let bytes = font(LEN);
        let mut file = Download::new(&integrity(&bytes), LEN);
        let events = [whole(), Event::Bytes(0..MIN_GAIN, 0.0), Event::Cut].into_iter().chain((1..4).flat_map(|i| {
            let from = i * MIN_GAIN;
            let end = from + MIN_GAIN;
            [Event::Answer(206, Some(format!("bytes {from}-{}/*", end - 1))), Event::Bytes(from..end, 0.0), Event::End]
        }));
        let mut script = Script::new(&bytes, events);
        assert_eq!(run(&mut file, &mut script, LIMITS), Ok(bytes));
        assert_eq!(
            script.asked,
            [None, Some(format!("bytes={MIN_GAIN}-")), Some(format!("bytes={}-", 2 * MIN_GAIN)), Some(format!("bytes={}-", 3 * MIN_GAIN))]
        );
    }

    /// A closed connection can look like the end of the file, whose size shows that more is missing. An
    /// answer of a few bytes is not taken for the start of the file.
    #[test]
    fn a_whole_file_answer_that_ends_early_is_continued() {
        let bytes = font(LEN);
        let half = LEN / 2;
        let mut file = Download::new(&integrity(&bytes), 2 * LEN).of_size(LEN);
        let events = [whole(), Event::Bytes(0..half, 0.0), Event::End, part(half, LEN), Event::Bytes(half..LEN, 0.0), Event::End];
        let mut script = Script::new(&bytes, events);
        assert_eq!(run(&mut file, &mut script, LIMITS), Ok(bytes.clone()));
        assert_eq!(script.asked, [None, Some(format!("bytes={half}-"))]);

        let mut file = Download::new(&integrity(&bytes), 2 * LEN).of_size(LEN);
        let mut page = Script::new(&bytes, [whole(), Event::Bytes(0..MIN_GAIN - 1, 0.0), Event::End]);
        assert!(run(&mut file, &mut page, LIMITS).is_err());
        assert_eq!((file.kept(), page.asked.len()), (0, 1));
    }

    /// The bytes dropped when a server sends the whole file again count toward the budget.
    #[test]
    fn all_requests_for_a_file_share_its_budget() {
        let bytes = font(LEN);
        let fetched = |budget: usize| {
            let mut file = Download::new(&integrity(&bytes), LEN).within(budget);
            let events = [whole(), Event::Bytes(0..MIN_GAIN, 0.0), Event::Cut, whole(), Event::Bytes(0..LEN, 0.0), Event::End];
            run(&mut file, &mut Script::new(&bytes, events), LIMITS).map(|file| file.len())
        };
        let needed = MIN_GAIN + LEN;
        assert_eq!(fetched(needed), Ok(LEN));
        assert_eq!(fetched(needed - 1), Err(format!("more than {} bytes arrived", needed - 1)));
    }

    #[test]
    fn an_unusable_range_answer_restarts_the_file() {
        let bytes = font(LEN);
        let gained = || [whole(), Event::Bytes(0..MIN_GAIN, 0.0), Event::Cut];
        let unusable = [part(0, LEN), Event::Answer(206, None), Event::Answer(403, None), Event::Answer(416, None), Event::EncodedPart(MIN_GAIN)];
        for answer in unusable {
            let mut file = Download::new(&integrity(&bytes), LEN);
            let events = gained().into_iter().chain([answer, whole(), Event::Bytes(0..LEN, 0.0), Event::End]);
            let mut script = Script::new(&bytes, events);
            assert_eq!(run(&mut file, &mut script, LIMITS), Ok(bytes.clone()));
            assert_eq!(script.asked, [None, Some(format!("bytes={MIN_GAIN}-")), None]);
        }

        let mut file = Download::new(&integrity(&bytes), LEN);
        let events = gained().into_iter().chain([Event::Answer(403, None), Event::Answer(403, None)]);
        let mut script = Script::new(&bytes, events);
        assert_eq!(run(&mut file, &mut script, LIMITS), Err("HTTP 403".into()));
        assert_eq!(script.asked, [None, Some(format!("bytes={MIN_GAIN}-")), None]);
        assert_eq!(file.kept(), 0);
    }

    #[test]
    fn a_partial_answer_to_a_whole_file_request_is_refused() {
        let bytes = font(LEN);
        let mut file = Download::new("", LEN);
        let events = [part(0, MIN_GAIN), Event::Bytes(0..MIN_GAIN, 0.0), Event::End];
        let mut script = Script::new(&bytes, events);
        assert_eq!(run(&mut file, &mut script, LIMITS), Err("the server answered with another part of the file".into()));
        assert_eq!(script.asked, [None]);
        assert_eq!(file.received(), 0);
    }

    /// Bytes that fail the integrity or length check are dropped.
    #[test]
    fn other_bytes_are_not_the_file() {
        let bytes = font(LEN);
        let cut = || [whole(), Event::Bytes(0..MIN_GAIN, 0.0), Event::Cut];
        let last = [
            (vec![whole(), Event::Bytes(0..LEN - MIN_GAIN, 0.0), Event::End], "SHA-256 mismatch"),
            (vec![part(MIN_GAIN, LEN), Event::Bytes(0..LEN - MIN_GAIN, 0.0), Event::End], "SHA-256 mismatch"),
            (vec![part(MIN_GAIN, LEN), Event::Bytes(0..LEN, 0.0)], "the file is longer than 262144 bytes"),
        ];
        for (events, error) in last {
            let mut file = Download::new(&integrity(&bytes), LEN);
            let mut script = Script::new(&bytes, cut().into_iter().chain(events));
            assert_eq!(run(&mut file, &mut script, LIMITS), Err(error.into()));
            assert_eq!((file.kept(), script.asked.len()), (0, 2), "{error}");
        }
    }

    #[test]
    fn a_file_that_two_ask_for_is_fetched_once_for_both() {
        let taken = Rc::new(RefCell::new(Vec::new()));
        let taker = |who: &'static str| -> Arrived {
            let taken = taken.clone();
            Box::new(move |result| taken.borrow_mut().push((who, result)))
        };
        let mut waiting = Waiting::default();
        assert!(waiting.add("chinese", taker("interface")));
        assert!(!waiting.add("chinese", taker("documents")), "its fetch is running");
        assert!(waiting.add("tamil", taker("interface")));

        hand_out(Ok(vec![7]), waiting.end("chinese"));
        assert_eq!(taken.take(), [("interface", Ok(vec![7])), ("documents", Ok(vec![7]))]);
        hand_out(Ok(vec![7]), waiting.end("chinese"));
        assert!(taken.borrow().is_empty(), "nobody waits for it");

        assert!(!waiting.add("tamil", taker("documents")), "its own fetch is still running");
        hand_out(Err("HTTP 404".into()), waiting.end("tamil"));
        assert_eq!(taken.take(), [("interface", Err("HTTP 404".into())), ("documents", Err("HTTP 404".into()))]);
        assert!(waiting.add("tamil", taker("documents")), "the next fetch is a new one");
    }

    /// The last byte can arrive without the end of the answer: there is nothing left to ask for.
    #[test]
    fn a_file_that_is_all_there_is_not_asked_for_again() {
        let bytes = font(LEN);
        let mut file = Download::new(&integrity(&bytes), 2 * LEN);
        let mut script = Script::new(&bytes, [whole(), Event::Bytes(0..LEN, 0.0), Event::Cut]);
        assert_eq!(run(&mut file, &mut script, LIMITS), Ok(bytes));
        assert_eq!(script.asked, [None]);
    }

    /// A file without an integrity value may have changed between two requests, so it is not put
    /// together from both.
    #[test]
    fn a_file_without_an_integrity_value_comes_from_one_request() {
        let bytes = font(LEN);
        let mut file = Download::new("", 2 * LEN);
        let mut script = Script::new(&bytes, [whole(), Event::Bytes(0..MIN_GAIN, 0.0), Event::Cut]);
        assert_eq!(run(&mut file, &mut script, LIMITS), Err("cut".into()));
        assert_eq!(script.asked, [None]);
        let mut again = Script::new(&bytes, [whole(), Event::Bytes(0..LEN, 0.0), Event::End]);
        assert_eq!(run(&mut file, &mut again, LIMITS), Ok(bytes));
        assert_eq!(again.asked, [None]);
    }
}
