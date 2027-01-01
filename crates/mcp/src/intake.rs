//! What lets the server hear a client while a call runs: a reader thread that takes lines off the
//! transport, a queue the engine thread works through, and a writer thread that owns the output.
//!
//! The engine runs one command at a time, on the thread that called [`crate::Server::serve`]. The
//! reader never touches the engine. While a call runs it can still
//!
//! - act on [`notifications/cancelled`](https://modelcontextprotocol.io/specification/2025-06-18/basic/utilities/cancellation):
//!   a queued request is dropped, a running one has its [`CancelToken`] raised, and neither gets
//!   a reply;
//! - answer the requests that need no engine (`ping`, the `…/list` methods, `prompts/get`), and
//! - refuse, with a "busy" error that names the running call, a request that would have to wait
//!   behind a call that has already run for [`Server::with_busy_after`](crate::Server::with_busy_after).
//!
//! Requests that arrive sooner than that queue up and run in order, so a client that pipelines a
//! few quick calls sees them answered in order, as before. The queue is bounded: past
//! [`MAX_QUEUED`] lines the reader waits for the engine rather than buffering without bound.

use std::collections::VecDeque;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use vectorcraft_engine::cancel::CancelToken;

use crate::server::{Clock, INVALID_REQUEST, MAX_LINE_BYTES, PARSE_ERROR, SERVER_BUSY, error, error_with, read_line_capped};

/// Most lines waiting for the engine. Past this the reader waits (it still reads nothing else).
pub(crate) const MAX_QUEUED: usize = 64;

/// A line the engine thread has still to run.
pub(crate) enum Job {
    /// A reply that is already known (a parse error, an overlong line), kept in order with the rest.
    Canned(String),
    /// A parsed message: a request, a notification or a batch.
    Message(Message),
}

pub(crate) struct Message {
    pub(crate) value: Value,
    /// The request id as JSON text, for a request; what `notifications/cancelled` names.
    pub(crate) key: Option<String>,
    pub(crate) method: String,
    /// Raised by `notifications/cancelled`, or when the transport closes under the call.
    pub(crate) token: CancelToken,
    /// What the call is, for the "busy" answer: `tools/call command_run document.export`.
    pub(crate) label: String,
}

/// The call the engine thread is running.
struct Running {
    key: Option<String>,
    method: String,
    token: CancelToken,
    label: String,
    /// When it started, on [`Shared`]'s clock.
    since: Duration,
}

#[derive(Default)]
struct State {
    queue: VecDeque<Job>,
    running: Option<Running>,
    /// The transport has no more lines.
    eof: bool,
    /// The output failed: nobody reads replies any more.
    closed: bool,
    /// How often the reader found [`MAX_QUEUED`] lines queued and waited for room.
    #[cfg(test)]
    waits_for_room: usize,
}

/// What the reader and the engine thread share.
pub(crate) struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    /// Whether the client speaks the `2026-07-28` revision, for results answered by the reader.
    pub(crate) modern: Arc<AtomicBool>,
    busy_after: Duration,
    clock: Clock,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A thread that panicked while holding the lock left a queue that is still well formed.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(crate) fn new(modern: Arc<AtomicBool>, busy_after: Duration, clock: Clock) -> Self {
        Self { state: Mutex::new(State::default()), wake: Condvar::new(), modern, busy_after, clock }
    }

    /// The next job, or `None` once the transport is done and the queue empty (or the output
    /// failed). A message counts as running until [`Shared::finished`].
    pub(crate) fn next(&self) -> Option<Job> {
        let mut st = lock(&self.state);
        loop {
            if st.closed {
                return None;
            }
            if let Some(job) = st.queue.pop_front() {
                if let Job::Message(m) = &job {
                    st.running = Some(Running {
                        key: m.key.clone(),
                        method: m.method.clone(),
                        token: m.token.clone(),
                        label: m.label.clone(),
                        since: (self.clock)(),
                    });
                }
                // The reader may be waiting for room.
                self.wake.notify_all();
                return Some(job);
            }
            if st.eof {
                return None;
            }
            st = self.wake.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The running message is done and the engine is free. Called before its reply is sent.
    pub(crate) fn finished(&self) {
        lock(&self.state).running = None;
        self.wake.notify_all();
    }

    /// The output failed: stop the running call and everything queued behind it.
    pub(crate) fn close(&self) {
        let mut st = lock(&self.state);
        st.closed = true;
        if let Some(r) = &st.running {
            r.token.cancel();
        }
        st.queue.clear();
        self.wake.notify_all();
    }

    fn end_of_input(&self) {
        lock(&self.state).eof = true;
        self.wake.notify_all();
    }

    fn is_closed(&self) -> bool {
        lock(&self.state).closed
    }

    /// The running call, once it has run for `busy_after` (so a quick call never makes a
    /// pipelined neighbour fail).
    fn long_running(&self, st: &State) -> Option<Value> {
        let r = st.running.as_ref()?;
        let secs = (self.clock)().saturating_sub(r.since);
        // A long id isn't repeated: every busy reply would carry it twice.
        let key = r.key.as_deref().filter(|k| k.len() <= MAX_ECHOED_ID);
        (secs >= self.busy_after).then(|| json!({"running": r.label, "requestId": key, "seconds": secs.as_secs()}))
    }
}

/// The longest running request id a busy reply repeats (as JSON, quotes included).
const MAX_ECHOED_ID: usize = 256;

/// The id of a request message: `Some` when `msg` is a JSON-RPC 2.0 request with a usable id.
fn request_id(msg: &Value) -> Option<&Value> {
    let o = msg.as_object()?;
    if o.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || !o.get("method")?.is_string() {
        return None;
    }
    o.get("id").filter(|id| id.is_string() || id.is_number())
}

/// A short name for the call, as the "busy" answer shows it.
fn label_of(method: &str, params: &Value) -> String {
    if method != "tools/call" {
        return method.to_string();
    }
    // test-lint: allow ignored-type this is only a label, and `tools/call` refuses a `name` of another type
    let name = params.get("name").and_then(Value::as_str).unwrap_or("?");
    let args = params.get("arguments");
    let which = ["id", "command", "path"].iter().find_map(|k| args?.get(k)?.as_str());
    match which {
        Some(w) => format!("{method} {name} {w}"),
        None => format!("{method} {name}"),
    }
}

/// Marks the end of the input when dropped, so the engine thread stops waiting for lines also when the reader panics.
struct EndOfInput<'a>(&'a Shared);

impl Drop for EndOfInput<'_> {
    fn drop(&mut self) {
        self.0.end_of_input();
    }
}

/// Read lines from `reader` until the end, acting on each as described in the module docs.
pub(crate) fn read_loop(shared: &Shared, out: &SyncSender<String>, mut reader: impl BufRead) -> std::io::Result<()> {
    let _end = EndOfInput(shared);
    let mut buf = Vec::new();
    loop {
        match read_line_capped(&mut reader, &mut buf, MAX_LINE_BYTES) {
            Ok(true) => {}
            Ok(false) => break Ok(()),
            Err(e) => break Err(e),
        }
        if shared.is_closed() {
            break Ok(());
        }
        if buf.len() > MAX_LINE_BYTES {
            // Longer than anything a client can mean: answer the framing violation, skip the
            // rest of the line in bounded chunks, and keep serving what follows.
            let reply = error(Value::Null, INVALID_REQUEST, format!("request line longer than {MAX_LINE_BYTES} bytes")).to_string();
            submit_canned(shared, out, reply);
            let ended = loop {
                match read_line_capped(&mut reader, &mut buf, MAX_LINE_BYTES) {
                    Ok(true) if buf.len() > MAX_LINE_BYTES => {}
                    Ok(true) => break Ok(false),
                    Ok(false) => break Ok(true),
                    Err(e) => break Err(e),
                }
            };
            match ended {
                Ok(false) => continue,
                Ok(true) => break Ok(()),
                Err(e) => break Err(e),
            }
        }
        let line = match std::str::from_utf8(&buf) {
            Ok(l) => l,
            Err(e) => break Err(std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        };
        intake(shared, out, line);
    }
}

/// A reply that is already known: in order behind queued work, or at once when the engine is
/// tied up for long (then nobody can expect order). Like a message, it waits while
/// [`MAX_QUEUED`] lines are queued.
fn submit_canned(shared: &Shared, out: &SyncSender<String>, reply: String) {
    let mut st = lock(&shared.state);
    loop {
        if st.closed {
            return;
        }
        if shared.long_running(&st).is_some() {
            drop(st);
            let _ = out.send(reply);
            return;
        }
        if st.queue.len() < MAX_QUEUED {
            break;
        }
        #[cfg(test)]
        {
            st.waits_for_room += 1;
            shared.wake.notify_all();
        }
        // Wake now and then: the call ahead may turn long-running while the queue is full.
        st = shared.wake.wait_timeout(st, Duration::from_millis(50)).unwrap_or_else(PoisonError::into_inner).0;
    }
    st.queue.push_back(Job::Canned(reply));
    shared.wake.notify_all();
}

fn intake(shared: &Shared, out: &SyncSender<String>, line: &str) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    let value = match serde_json::from_str::<Value>(line) {
        Ok(v) => v,
        Err(e) => return submit_canned(shared, out, error(Value::Null, PARSE_ERROR, format!("parse error: {e}")).to_string()),
    };
    let method = value.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let enveloped = value.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    if enveloped && method == "notifications/cancelled" && value.get("id").is_none() {
        return cancel(shared, value.get("params").unwrap_or(&Value::Null));
    }
    let params = value.get("params").cloned().unwrap_or(Value::Null);
    let id = request_id(&value).cloned();
    let is_batch = value.is_array();
    let token = CancelToken::new();
    let msg = Message { key: id.as_ref().map(Value::to_string), label: label_of(&method, &params), method, token, value };
    let mut st = lock(&shared.state);
    loop {
        if st.closed {
            return;
        }
        let busy = shared.long_running(&st);
        if let Some(busy) = busy {
            if let Some(id) = &id {
                // Engine-free requests are answered here; others are told to retry.
                let reply = match crate::server::stateless_reply(&msg.value, shared.modern.load(Ordering::Relaxed)) {
                    Some(r) => r,
                    None => error_with(id.clone(), SERVER_BUSY, busy_message(&busy), json!({"busy": busy})),
                };
                drop(st);
                let _ = out.send(reply.to_string());
                return;
            }
            if is_batch {
                drop(st);
                let reply = error_with(Value::Null, SERVER_BUSY, busy_message(&busy), json!({"busy": busy}));
                let _ = out.send(reply.to_string());
                return;
            }
        }
        if st.queue.len() < MAX_QUEUED {
            break;
        }
        #[cfg(test)]
        {
            st.waits_for_room += 1;
            shared.wake.notify_all();
        }
        // Wake now and then: the call that fills the queue may be the one that turns it away.
        st = shared.wake.wait_timeout(st, Duration::from_millis(50)).unwrap_or_else(PoisonError::into_inner).0;
    }
    st.queue.push_back(Job::Message(msg));
    shared.wake.notify_all();
}

fn busy_message(busy: &Value) -> String {
    format!(
        "the engine is busy: `{}` has been running for {} s and this request was not run. Retry when it has finished, or cancel it with notifications/cancelled (requestId {})",
        busy["running"].as_str().unwrap_or("a call"),
        busy["seconds"].as_u64().unwrap_or(0),
        busy["requestId"],
    )
}

/// `notifications/cancelled {requestId}`: stop that request if it is still queued or running.
/// An unknown or finished id is ignored, as is a request that can't be cancelled (`initialize`).
fn cancel(shared: &Shared, params: &Value) {
    let Some(id) = params.get("requestId").filter(|id| id.is_string() || id.is_number()) else { return };
    let key = id.to_string();
    let mut st = lock(&shared.state);
    if let Some(r) = st.running.as_ref().filter(|r| r.key.as_deref() == Some(&key) && r.method != "initialize") {
        log::debug!("cancelling running request {key}: {}", r.label);
        r.token.cancel();
        return;
    }
    let at = st.queue.iter().position(|j| matches!(j, Job::Message(m) if m.key.as_deref() == Some(&key) && m.method != "initialize"));
    if let Some(at) = at {
        log::debug!("dropping queued request {key}");
        st.queue.remove(at);
        shared.wake.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;
    use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel, sync_channel};

    use super::*;
    use crate::{Backend, Server};

    #[test]
    fn parse_errors_wait_for_room_in_the_queue() {
        // No call has run past the busy limit, so the replies queue rather than go out at once.
        let shared = Shared::new(Arc::new(AtomicBool::new(false)), Duration::from_secs(60), Arc::new(|| Duration::ZERO));
        let (out, _replies) = std::sync::mpsc::sync_channel(1);
        let lines = 3 * MAX_QUEUED;
        let input = "not json\n".repeat(lines);
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| read_loop(&shared, &out, input.as_bytes()));
            // Nothing takes jobs off the queue yet, so the reader stops at the limit and waits.
            let mut st = lock(&shared.state);
            while st.waits_for_room == 0 && !st.eof {
                st = shared.wake.wait(st).unwrap_or_else(PoisonError::into_inner);
            }
            let queued = st.queue.len();
            assert_eq!(queued, MAX_QUEUED, "the reader waited with {queued} lines queued, not {MAX_QUEUED}");
            drop(st);
            // Once the engine takes jobs, every line is answered with its parse error.
            let mut answered = 0;
            while let Some(job) = shared.next() {
                assert!(matches!(&job, Job::Canned(r) if r.contains("parse error")));
                answered += 1;
            }
            assert_eq!(answered, lines);
            reader.join().unwrap().unwrap();
        });
    }

    /// How long the tests below wait for a call to finish or a reply. It only ends a test whose
    /// call never does.
    const WAIT: Duration = Duration::from_secs(20);

    /// A backend whose calls each take three seconds on the server's clock.
    struct Long {
        secs: Arc<AtomicU64>,
        /// Told when a call has used up its three seconds.
        started: Sender<()>,
        /// Holds each call until the test drops its end.
        go: Receiver<()>,
    }

    impl Backend for Long {
        fn call(&mut self, _method: &str, _params: Value) -> Result<Value, String> {
            self.secs.fetch_add(3, Ordering::SeqCst);
            self.started.send(()).ok();
            self.go.recv().ok();
            Ok(json!({}))
        }

        fn has_ui(&self) -> bool {
            false
        }

        fn describe(&self) -> String {
            "long".into()
        }
    }

    const CANCEL_1: &str = r#"{"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}"#;

    fn call(id: u64) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "doc_inspect", "arguments": {}}})
    }

    /// Waits until the queue is empty and no call counts as running.
    fn wait_until_free(shared: &Shared) {
        let working = |st: &mut State| !st.queue.is_empty() || st.running.is_some();
        let waited = shared.wake.wait_timeout_while(lock(&shared.state), WAIT, working);
        let (st, timeout) = waited.unwrap_or_else(PoisonError::into_inner);
        drop(st);
        assert!(!timeout.timed_out(), "a call still counts as running");
    }

    /// Takes the engine's next reply and checks that it is the result of call `id`.
    fn expect_result(replies: &Receiver<String>, id: u64) {
        let reply: Value = serde_json::from_str(&replies.recv_timeout(WAIT).unwrap()).unwrap();
        assert_eq!(reply["id"], id, "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
    }

    /// The test's ends of the engine thread's channels.
    struct Engine {
        started: Receiver<()>,
        go: Sender<()>,
        /// The engine thread holds each reply until the test takes it.
        replies: Receiver<String>,
    }

    /// Runs `test` next to an engine thread on a [`Long`] backend, with a busy limit of two
    /// seconds.
    fn beside_long_calls(test: impl FnOnce(&Shared, Engine)) {
        let secs = Arc::new(AtomicU64::new(0));
        let read = secs.clone();
        let clock: Clock = Arc::new(move || Duration::from_secs(read.load(Ordering::SeqCst)));
        let shared = &Shared::new(Arc::new(AtomicBool::new(false)), Duration::from_secs(2), clock);
        let (out, replies) = sync_channel(0);
        let (started_tx, started) = channel();
        let (go, go_rx) = channel();
        std::thread::scope(|scope| {
            // The end of the input and of `Engine` lets the engine thread end when `test` panics.
            let _end = EndOfInput(shared);
            scope.spawn(move || {
                let backend = Long { secs, started: started_tx, go: go_rx };
                Server::new(Box::new(backend)).work(shared, &out);
            });
            test(shared, Engine { started, go, replies });
        });
    }

    #[test]
    fn a_long_call_is_finished_before_its_reply_goes_out() {
        beside_long_calls(|shared, engine| {
            // Every call ends by itself.
            drop(engine.go);
            let (out, reader_replies) = sync_channel(1);
            intake(shared, &out, &call(1).to_string());
            // The first reply has not been taken yet.
            wait_until_free(shared);
            // Too late to stop call 1, and call 2 is queued rather than refused.
            intake(shared, &out, CANCEL_1);
            intake(shared, &out, &call(2).to_string());
            assert_eq!(reader_replies.try_recv(), Err(TryRecvError::Empty));
            expect_result(&engine.replies, 1);
            expect_result(&engine.replies, 2);
        });
    }

    #[test]
    fn a_cancelled_long_call_leaves_the_engine_free() {
        beside_long_calls(|shared, engine| {
            let (out, reader_replies) = sync_channel(1);
            intake(shared, &out, &call(1).to_string());
            engine.started.recv_timeout(WAIT).unwrap();
            // Call 1 is past the busy limit when it is cancelled, and then ends.
            intake(shared, &out, CANCEL_1);
            drop(engine.go);
            wait_until_free(shared);
            intake(shared, &out, &call(2).to_string());
            assert_eq!(reader_replies.try_recv(), Err(TryRecvError::Empty));
            // Call 1 gets no reply.
            expect_result(&engine.replies, 2);
        });
    }
}
