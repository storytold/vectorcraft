//! The thread of a filter that calls commands, with the test in its place: the test sends what the thread sends, and
//! reads the answers that the frames give it.

use vectorcraft_engine::Session;

use super::*;
use crate::testing::picks::{close_shown, show_question};
use crate::tests::plugin_runs::{TRIANGLE, install_calling, state};

/// What the thread has: where it sends its messages, and where the answers to its command calls come.
type Ends = (Sender<FromThread>, Receiver<Answer>);

/// A thread that must send its result by `deadline`.
fn calling(deadline: f64) -> (CallingThread, Ends) {
    let (tx, sent) = channel();
    let (answers, answered) = channel();
    (CallingThread { sent, answers, kept: None, deadline }, (tx, answered))
}

fn call() -> FromThread {
    FromThread::Call { command: "select.all".to_string(), args: json!({}) }
}

fn output() -> FromThread {
    FromThread::Done(Ok(TRIANGLE.as_bytes().to_vec()))
}

fn failed(why: &str) -> FromThread {
    FromThread::Done(Err(why.to_string()))
}

/// An app in which a run of filter `id`, which calls `command`, holds the documents, on a thread that has no deadline.
fn held(id: &str, command: &str) -> (VectorcraftApp, Ends) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    app.run("select.none", json!({})).unwrap();
    install_calling(&mut app, id, command, "{}", TRIANGLE);
    let params = json!({"id": id, "ids": []});
    FilterRun::begin_calls(&mut app.session, "plugin.run", &params).unwrap();
    let (thread, ends) = calling(f64::INFINITY);
    let (who, failed) = ("“Held”".to_string(), "“Held” failed: ".to_string());
    let (command, progress) = ("plugin.run".to_string(), Progress::new());
    push(&mut app, Started { who, failed, plugin: id.to_string(), command, params, progress, backend: Backend::Calling(thread) });
    (app, ends)
}

/// A command call is not made once the thread has sent the end of its run: the run stopped waiting for the answer.
#[test]
fn a_command_call_before_the_end_of_the_run_is_dropped() {
    let (mut thread, (tx, _answered)) = calling(f64::INFINITY);
    assert_eq!(thread.next(Duration::ZERO), None);
    tx.send(call()).unwrap();
    assert_eq!(thread.next(Duration::ZERO), Some(call()));
    tx.send(call()).unwrap();
    tx.send(failed("it trapped")).unwrap();
    assert_eq!(thread.next(Duration::ZERO), Some(failed("it trapped")));
}

/// A thread that stopped failed, unless it had sent its result.
#[test]
fn a_thread_that_stops_without_a_result_failed() {
    for (sent, read) in [(None, failed(THREAD_STOPPED)), (Some(call()), failed(THREAD_STOPPED)), (Some(output()), output())] {
        let (mut thread, (tx, _answered)) = calling(f64::INFINITY);
        if let Some(message) = sent {
            tx.send(message).unwrap();
        }
        drop(tx);
        assert_eq!(thread.next(Duration::ZERO), Some(read));
    }
}

/// A run without a result ends at its deadline, also when a command call of it waits for a dialog to close.
#[test]
fn a_run_without_a_result_ends_at_its_deadline() {
    for (kept, read) in [(None, failed(&past_budget())), (Some(call()), failed(&past_budget())), (Some(output()), output())] {
        let (mut thread, _ends) = calling(0.0);
        thread.kept = kept;
        assert_eq!(thread.next(Duration::ZERO), Some(read));
    }
}

/// A command call fails when no answer comes within the time budget, and when the run was ended. Each says why.
#[test]
fn a_command_call_without_an_answer_fails() {
    let (answers, answered) = channel::<Answer>();
    let unanswered = |why: String| -> Answer { Err(CallFailure { code: CALL_NO_CONTEXT, why }) };
    assert_eq!(answer_within(&answered, Duration::ZERO), unanswered(past_budget()));
    let answer: Answer = Ok(json!({"count": 1}));
    answers.send(answer.clone()).unwrap();
    assert_eq!(answer_within(&answered, Duration::ZERO), answer);
    drop(answers);
    assert_eq!(answer_within(&answered, Duration::MAX), unanswered(EngineError::Cancelled.to_string()));
}

/// While a dialog is open, a command call and an output wait, and the run goes on holding the documents. Once it is
/// closed, the frames make the call and apply the output.
#[test]
fn a_command_call_and_an_output_wait_while_a_dialog_is_open() {
    let (mut app, (tx, answered)) = held("test.ui.calling.dialog", "select.all");
    let selected = |app: &VectorcraftApp| app.session.doc().unwrap().selection.objects.len();
    let steps = app.session.doc().unwrap().history.undo.len();
    let question = show_question(&mut app);
    tx.send(call()).unwrap();
    // The second frame finds the call the first one kept.
    for _ in 0..2 {
        poll(&mut app);
        assert_eq!(selected(&app), 0, "the call waits");
    }
    close_shown(&mut app, question);
    poll(&mut app);
    assert_eq!(selected(&app), 1);
    assert_eq!(answered.try_recv(), Ok(Ok(json!({"count": 1}))));

    let question = show_question(&mut app);
    tx.send(output()).unwrap();
    for _ in 0..2 {
        poll(&mut app);
        assert!(holds_documents(&app), "the output waits: {}", app.ui.status);
    }
    close_shown(&mut app, question);
    poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "{}", app.ui.status);
}

/// A run that drew and then misses its deadline is taken back: the document, its selection and its undo steps are as they
/// were, and the documents are free.
#[test]
fn a_run_past_its_deadline_takes_back_what_it_drew() {
    let (mut app, (tx, answered)) = held("test.ui.calling.late", "shape.rectangle");
    let before = state(&app);
    let args = json!({"x": 40, "y": 40, "width": 5, "height": 5});
    tx.send(FromThread::Call { command: "shape.rectangle".to_string(), args }).unwrap();
    poll(&mut app);
    let drawn = answered.try_recv().unwrap().unwrap()["id"].as_u64().unwrap();
    assert!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(drawn)).is_some());
    let Backend::Calling(thread) = &mut app.plugin_runs.running[0].backend else { panic!("the run is not on a thread") };
    thread.deadline = 0.0;
    poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open());
    assert_eq!(state(&app), before);
    assert_eq!(app.ui.status, format!("“Held” failed: {}", past_budget()));
}

/// A failure and Cancel end the run at once, also while a dialog is open: the documents go back to how they were, and
/// the thread gets no more answers.
#[test]
fn a_failure_and_cancel_free_the_documents_while_a_dialog_is_open() {
    for cancels in [false, true] {
        let (mut app, (tx, answered)) = held("test.ui.calling.ends", "select.all");
        let before = app.session.doc().unwrap().doc.clone();
        show_question(&mut app);
        let status = if cancels {
            assert_eq!(cancel_all(&mut app), json!({"cancelled": 1}));
            EngineError::Cancelled.to_string()
        } else {
            tx.send(failed("it trapped")).unwrap();
            poll(&mut app);
            "“Held” failed: it trapped".to_string()
        };
        assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open(), "{status}");
        assert_eq!(app.ui.status, status);
        assert_eq!(app.session.doc().unwrap().doc, before, "{status}");
        assert_eq!(answered.try_recv(), Err(TryRecvError::Disconnected), "{status}");
    }
}
