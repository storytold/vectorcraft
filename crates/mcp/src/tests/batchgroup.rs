//! The undo group of an atomic `command_batch`, as the app that runs the batch sees it.

use serde_json::{Value, json};

use crate::tools::batch_group::ENDED;
use crate::{Backend, Headless, ToolResult, call_tool};

const BEGIN: &str = "edit.undoGroup.begin";
const END: &str = "edit.undoGroup.end";

/// An app that answers each command as `answer` says. It keeps the commands it was asked to run, with their params.
struct App<F> {
    answer: F,
    asked: Vec<(String, Value)>,
}

impl<F: FnMut(&str, &Value) -> Result<Value, String>> Backend for App<F> {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        assert_eq!(method, "engine.execute");
        let (command, params) = (params["command"].as_str().unwrap().to_owned(), params["params"].clone());
        let reply = (self.answer)(&command, &params);
        self.asked.push((command, params));
        reply
    }
    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "an app".into()
    }
}

/// An atomic batch of one rectangle.
fn steps() -> Value {
    json!({"atomic": true, "label": "Batch", "steps": [{"id": "shape.rectangle", "params": {"x": 1, "y": 1, "width": 5, "height": 5}}]})
}

/// Runs [`steps`] in an app that answers as `answer` says. Gives the reply and what the app was asked.
fn batch(answer: impl FnMut(&str, &Value) -> Result<Value, String>) -> (ToolResult, Vec<(String, Value)>) {
    let mut app = App { answer, asked: Vec::new() };
    let reply = call_tool(&mut app, "command_batch", &steps());
    (reply, app.asked)
}

/// The text of a tool's reply.
fn text(reply: &ToolResult) -> &str {
    reply.content[0]["text"].as_str().unwrap()
}

/// When the app may have begun the group although its reply was lost, the batch ends the group by its owner and runs no
/// step. When the app did not run the begin, or refused it, there is nothing to end.
#[test]
fn a_batch_whose_begin_is_lost_ends_the_group_that_the_app_may_have_opened() {
    for (error, commands) in [
        ("timeout: no reply in 60s", &[BEGIN, END][..]),
        ("timeout: not run", &[BEGIN][..]),
        ("the app is not reachable; `engine.execute`: nothing was sent", &[BEGIN][..]),
        ("invalid parameters for `edit.undoGroup.begin`: `label` must be a non-empty name of at most 200 characters", &[BEGIN][..]),
    ] {
        let (reply, asked) = batch(|command, _| if command == BEGIN { Err(error.into()) } else { Ok(json!({"ended": true})) });
        assert!(reply.is_error && text(&reply).contains(error), "{error}: {}", text(&reply));
        assert_eq!(asked.iter().map(|(command, _)| command.as_str()).collect::<Vec<_>>(), commands, "{error}");
        let (first, last) = (&asked[0].1, &asked[asked.len() - 1].1);
        assert!(first["owner"].is_string(), "{error}: {first}");
        assert_eq!(first["owner"], last["owner"], "{error}");
    }
}

/// When the end that follows a lost begin does not reach the app either, the batch runs no step and its error says that the
/// undo step may still be open.
#[test]
fn a_batch_whose_begin_and_end_are_lost_says_that_its_undo_step_may_be_open() {
    let (reply, asked) = batch(|command, _| Err(if command == BEGIN { "timeout: no reply in 60s" } else { "timeout: not run" }.into()));
    assert!(reply.is_error && text(&reply).contains("may still be open: timeout: no reply in 60s"), "{}", text(&reply));
    assert_eq!(asked.iter().map(|(command, _)| command.as_str()).collect::<Vec<_>>(), [BEGIN, END]);
    assert_eq!(asked[1].1, json!({"owner": asked[0].1["owner"]}));
}

/// The reply of an atomic batch lists the steps whose work goes on in the background, because their edits can come after the
/// batch's undo step ended. So does the handler of a script palette's event that waits in the app, also as a step of a
/// `command.batch`. A batch without such a step has no list, and neither has one that is not atomic.
#[test]
fn an_atomic_batch_lists_the_steps_that_go_on_in_the_background() {
    let event = json!({"palette": 1, "event": "click", "control": 1});
    let waiting = json!({"waiting": true, "merged": false, "waitingEvents": 1});
    let commands = json!([{"command": "edit.copy"}, {"command": "script.palette.event", "params": event}]);
    let nested = json!({"commands": commands});
    // The steps as an earlier step of the batch gave them.
    let referred = json!({"commands": "$0.commands"});
    for (atomic, command, params, result, listed) in [
        (true, "ui.links.update", json!({}), json!({"background": true, "status": "Updating"}), json!([1])),
        (true, "ui.links.update", json!({}), json!({"updated": 1}), Value::Null),
        (false, "ui.links.update", json!({}), json!({"background": true, "status": "Updating"}), Value::Null),
        (true, "script.palette.event", event.clone(), waiting.clone(), json!([1])),
        (true, "script.palette.event", event.clone(), json!({"name": "Tools"}), Value::Null),
        (false, "script.palette.event", event, waiting.clone(), Value::Null),
        (true, "command.batch", nested.clone(), json!({"results": [{}, waiting]}), json!([1])),
        (true, "command.batch", referred, json!({"results": [{}, waiting]}), json!([1])),
        (true, "command.batch", nested, json!({"results": [{}, {"name": "Tools"}]}), Value::Null),
        // The number of events that wait, as the list of the palettes has it.
        (true, "script.palettes", json!({}), json!({"palettes": [], "waiting": 1}), Value::Null),
    ] {
        let case = format!("atomic: {atomic}, {command}: {result}");
        let answer = |asked: &str, _: &Value| match asked {
            BEGIN => Ok(json!({"began": true})),
            _ if asked == command => Ok(result.clone()),
            _ => Ok(json!({"ended": true, "commands": commands})),
        };
        let mut app = App { answer, asked: Vec::new() };
        let steps = json!([{"id": "edit.copy"}, {"id": command, "params": params}, {"id": "edit.copy"}]);
        let reply = call_tool(&mut app, "command_batch", &json!({"atomic": atomic, "steps": steps}));
        let kept: Value = serde_json::from_str(text(&reply)).unwrap();
        assert_eq!((&kept["background"], reply.is_error), (&listed, false), "{case}: {kept}");
    }
}

/// A batch whose end is lost keeps the results of its steps, and its reply says that the undo step may still be open.
#[test]
fn a_batch_keeps_its_results_when_the_end_of_its_undo_group_is_lost() {
    let (reply, asked) = batch(|command, _| match command {
        BEGIN => Ok(json!({"began": true})),
        END => Err("timeout: not run".into()),
        _ => Ok(json!({"id": 7})),
    });
    assert!(reply.is_error, "{}", text(&reply));
    let kept: Value = serde_json::from_str(text(&reply)).unwrap();
    assert_eq!((&kept["completed"], &kept["failed"]), (&json!(1), &json!(0)), "{kept}");
    assert_eq!(kept["results"], json!([{"ok": true, "result": {"id": 7}}]));
    let error = kept["undoGroupError"].as_str().unwrap();
    assert!(error.contains("may still be open: timeout: not run"), "{error}");
    assert_eq!(asked.iter().map(|(command, _)| command.as_str()).collect::<Vec<_>>(), [BEGIN, "shape.rectangle", END]);
    assert_eq!(asked[2].1, json!({"owner": asked[0].1["owner"]}));
}

/// When the app began no group, because one was open already, the batch has none to end. After its steps it asks the app
/// whether the group with the number that it joined is still open, and the reply says so when that one is over. An app that
/// does not number its groups is asked for a group again: when it begins one, the group that the batch's edits joined is over.
#[test]
fn a_batch_that_began_no_undo_group_says_when_the_open_one_ended() {
    let (left_open, ended_again) = (&[BEGIN, "shape.rectangle", BEGIN][..], &[BEGIN, "shape.rectangle", BEGIN, END][..]);
    for (first, second, told, commands) in [
        (json!({"began": false, "joined": 4}), json!({"began": false, "open": true}), false, left_open),
        (json!({"began": false, "joined": 4}), json!({"began": false, "open": false}), true, left_open),
        (json!({"began": false}), json!({"began": false}), false, left_open),
        (json!({"began": false}), json!({"began": true}), true, ended_again),
    ] {
        let number = first["joined"].clone();
        let mut replies = vec![second.clone(), first];
        let (reply, asked) = batch(|command, _| {
            Ok(match command {
                BEGIN => replies.pop().expect("a batch asks twice at most"),
                END => json!({"ended": true}),
                _ => json!({"id": 7}),
            })
        });
        let kept: Value = serde_json::from_str(text(&reply)).unwrap();
        let error = kept["undoGroupError"].as_str().unwrap_or_default();
        assert_eq!((reply.is_error, error.contains("edits joined ended before the batch did")), (told, told), "{second}: {kept}");
        assert_eq!(asked.iter().map(|(command, _)| command.as_str()).collect::<Vec<_>>(), commands, "{second}");
        assert_eq!(asked[2].1["joined"], number, "{second}: the batch asks about the group that it joined");
        if let [_, _, begin, end] = &asked[..] {
            assert_eq!(end.1, json!({"owner": begin.1["owner"]}), "the group that was only asked for ends again");
        }
    }
}

/// When the app does not answer whether the group that the batch's edits joined is still open, the reply keeps the results
/// and says that the group may be over.
#[test]
fn a_batch_that_cannot_ask_about_the_undo_group_it_joined_says_that_it_may_be_over() {
    let (reply, asked) = batch(|command, params| match command {
        BEGIN if params.get("joined").is_some() => Err("timeout: no reply in 60s".into()),
        BEGIN => Ok(json!({"began": false, "joined": 4})),
        _ => Ok(json!({"id": 7})),
    });
    let kept: Value = serde_json::from_str(text(&reply)).unwrap();
    let error = kept["undoGroupError"].as_str().unwrap_or_default();
    assert!(reply.is_error && error.contains("may have ended before the batch did: timeout: no reply in 60s"), "{kept}");
    assert_eq!(kept["results"], json!([{"ok": true, "result": {"id": 7}}]));
    assert_eq!(asked[2..], [(BEGIN.to_owned(), json!({"joined": 4}))]);
}

/// An app that others use while a batch runs: `before` happens right before the batch's rectangle is drawn, and `after` right
/// after it.
struct Shared<B, A> {
    app: Headless,
    before: B,
    after: A,
}

impl<B: FnMut(&mut Headless), A: FnMut(&mut Headless)> Backend for Shared<B, A> {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let rectangle = params["command"] == "shape.rectangle";
        if rectangle {
            (self.before)(&mut self.app);
        }
        let reply = self.app.call(method, params);
        if rectangle {
            (self.after)(&mut self.app);
        }
        reply
    }
    fn has_ui(&self) -> bool {
        self.app.has_ui()
    }
    fn describe(&self) -> String {
        self.app.describe()
    }
}

/// When the user goes to another document and drags a value there while an atomic batch runs, the undo group that the batch
/// joined stays open in its own document, and the reply has no error. When that group ended meanwhile, the reply says so.
#[test]
fn an_atomic_batch_finds_the_undo_group_it_joined_while_another_document_is_active() {
    for ended in [false, true] {
        let mut app = Headless::with_document();
        app.session.execute("file.new", &json!({})).unwrap();
        app.session.set_active(0);
        app.session.execute(BEGIN, &json!({"label": "Mine"})).unwrap();
        let after = |app: &mut Headless| {
            if ended {
                app.session.execute(END, &json!({})).unwrap();
            }
            app.session.set_active(1);
            app.session.begin_undo_group();
        };
        let mut app = Shared { app, before: |_: &mut Headless| (), after };
        let reply = call_tool(&mut app, "command_batch", &steps());
        let kept: Value = serde_json::from_str(text(&reply)).unwrap();
        let error = kept["undoGroupError"].as_str().unwrap_or_default();
        assert_eq!((reply.is_error, error.contains("edits joined ended before the batch did")), (ended, ended), "ended: {ended}: {kept}");
        assert_eq!(kept["completed"], 1, "ended: {ended}: {kept}");
        let groups: Vec<bool> = app.app.session.documents().iter().map(|st| st.undo_group.is_some()).collect();
        assert_eq!(groups, [!ended, true], "ended: {ended}: the group of the batch and the value that is dragged");
    }
}

/// Another client that ends the open undo group while an atomic batch runs splits the batch's edits into two undo steps, also
/// when it begins a group of its own at once: the reply says so. One that joins the open group leaves it open.
#[test]
fn an_atomic_batch_says_when_another_client_replaced_the_undo_group_it_joined() {
    let end = || (END, json!({}));
    for (commands, told) in [
        (vec![], false),
        (vec![(BEGIN, json!({"label": "Ours"}))], false),
        (vec![end()], true),
        (vec![end(), (BEGIN, json!({"label": "Theirs"}))], true),
        (vec![end(), (BEGIN, json!({"owner": "another client"}))], true),
    ] {
        let ran = format!("{commands:?}");
        let before = |app: &mut Headless| {
            for (command, params) in &commands {
                app.call("engine.execute", json!({"command": command, "params": params})).unwrap();
            }
        };
        let mut app = Shared { app: Headless::with_document(), before, after: |_: &mut Headless| () };
        app.app.call("engine.execute", json!({"command": BEGIN, "params": {"label": "Mine"}})).unwrap();
        let reply = call_tool(&mut app, "command_batch", &steps());
        let kept: Value = serde_json::from_str(text(&reply)).unwrap();
        let error = kept["undoGroupError"].as_str().unwrap_or_default();
        assert_eq!((reply.is_error, error.contains("edits joined ended before the batch did")), (told, told), "{ran}: {kept}");
        assert_eq!(kept["completed"], 1, "{ran}: {kept}");
    }
}

/// A step that ends the group that the batch's edits joined, by the name of its owner, ends it on purpose: the batch gives
/// no error.
#[test]
fn a_batch_step_may_end_the_undo_group_that_the_batch_joined() {
    let answer =
        |command: &str, _: &Value| Ok(if command == BEGIN { json!({"began": false, "joined": 4}) } else { json!({"ended": true, "closed": [4]}) });
    let mut app = App { answer, asked: Vec::new() };
    let steps = json!([{"id": END, "params": {"owner": "the first client"}}]);
    let reply = call_tool(&mut app, "command_batch", &json!({"atomic": true, "steps": steps}));
    assert!(!reply.is_error, "{}", text(&reply));
    assert_eq!(app.asked.iter().map(|(command, _)| command.as_str()).collect::<Vec<_>>(), [BEGIN, END]);
}

/// A step that ended the group that the app began for the batch leaves nothing to end: the batch sends no further end, whose
/// failure would say that the step may still be open.
#[test]
fn a_batch_whose_step_ended_its_undo_group_sends_no_other_end() {
    let mut ends = 0;
    let answer = |command: &str, _: &Value| {
        if command == BEGIN {
            return Ok(json!({"began": true, "number": 4}));
        }
        ends += 1;
        if ends == 1 { Ok(json!({"closed": [4]})) } else { Err("timeout: no reply in 60s".into()) }
    };
    let mut app = App { answer, asked: Vec::new() };
    let reply = call_tool(&mut app, "command_batch", &json!({"atomic": true, "steps": [{"id": END, "params": {}}]}));
    assert!(!reply.is_error, "{}", text(&reply));
    assert_eq!(app.asked.iter().map(|(command, _)| command.as_str()).collect::<Vec<_>>(), [BEGIN, END]);
}

/// Beside the step that the batch's edits joined, the app can begin a group for the documents that the batch opens. The
/// batch asks whether it is still open and ends it by its owner, also when a step ended the joined one, and then asks whether
/// the joined one is still open. An end that is lost is told, and so is a group that the app ended before the batch did.
#[test]
fn a_batch_ends_the_undo_group_that_the_app_began_beside_a_step() {
    for (closed, lost, open, error) in [
        (false, false, true, ""),
        (true, false, true, ""),
        (false, true, true, "may still be open"),
        (true, true, true, "may still be open"),
        (false, false, false, ENDED),
        (true, false, false, ENDED),
    ] {
        let case = format!("closed by a step: {closed}, end lost: {lost}, group open: {open}");
        let answer = |command: &str, params: &Value| match command {
            BEGIN if params["joined"] == 4 => Ok(json!({"began": false, "open": true})),
            BEGIN if params["joined"] == 9 => Ok(json!({"began": false, "open": open})),
            BEGIN => Ok(json!({"began": false, "joined": 4, "number": 9})),
            END if params["owner"].is_null() => Ok(json!({"closed": [4]})),
            END if lost => Err("timeout: no reply in 60s".into()),
            _ => Ok(json!({"ended": true, "closed": [9]})),
        };
        let mut app = App { answer, asked: Vec::new() };
        let steps = if closed { json!([{"id": END, "params": {}}]) } else { steps()["steps"].clone() };
        let reply = call_tool(&mut app, "command_batch", &json!({"atomic": true, "steps": steps}));
        let kept: Value = serde_json::from_str(text(&reply)).unwrap();
        let told = kept["undoGroupError"].as_str().unwrap_or_default();
        assert_eq!((reply.is_error, told.contains(error)), (!error.is_empty(), true), "{case}: {kept}");
        let owner = app.asked[0].1["owner"].clone();
        let asked: Vec<_> = app.asked[2..].iter().map(|(command, params)| (command.as_str(), params.clone())).collect();
        let [beside, end, joined] = [(BEGIN, json!({"joined": 9})), (END, json!({ "owner": owner })), (BEGIN, json!({"joined": 4}))];
        let expected = if closed || lost { vec![beside, end] } else { vec![beside, end, joined] };
        assert_eq!(asked, expected, "{case}");
    }
}

/// While the user drags a value, an atomic batch that creates a document makes one undo step there, with the name of the
/// batch. The drag stays open, and its own document gets none of the batch's edits.
#[test]
fn an_atomic_batch_beside_a_drag_is_one_undo_step_in_the_document_it_creates() {
    let mut app = Headless::with_document();
    let before = app.session.documents()[0].history.undo.len();
    let scope = app.session.begin_undo_scope().unwrap();
    let rectangle = steps()["steps"][0].clone();
    let batch = json!({"atomic": true, "label": "Batch", "steps": [{"id": "file.new", "params": {}}, rectangle, rectangle]});
    let reply = call_tool(&mut app, "command_batch", &batch);
    assert!(!reply.is_error, "{}", text(&reply));
    let labels = |app: &Headless, document: usize| -> Vec<String> {
        app.session.documents()[document].history.undo.iter().map(|step| step.label.to_string()).collect()
    };
    assert_eq!(labels(&app, 1), ["Batch"]);
    let open: Vec<bool> = app.session.documents().iter().map(|st| st.undo_group.is_some()).collect();
    assert_eq!(open, [true, false], "the drag goes on, and the batch's group is over");
    app.session.end_undo_scope(scope, false);
    assert_eq!(labels(&app, 0).len(), before, "the drag changed nothing");
}

/// A batch step that ends an undo group after another client ended the one that the batch's edits belong to, the batch's own
/// or one that it joined, ended another group or none: the reply says that the edits are split. A step that ends the group
/// of the batch's edits itself gives no error. Both hold for a step of a `command.batch` too.
#[test]
fn a_batch_step_that_ends_another_undo_group_hides_no_early_end() {
    let theirs = json!({"owner": "another client"});
    for (joins, meanwhile, params, told) in [
        (true, vec![], json!({}), false),
        (true, vec![], json!({"owner": "mine"}), false),
        (true, vec![(END, json!({}))], json!({}), true),
        (true, vec![(END, json!({})), (BEGIN, theirs.clone())], json!({}), true),
        (true, vec![(END, json!({})), (BEGIN, theirs.clone())], theirs.clone(), true),
        (false, vec![], json!({}), false),
        (false, vec![(END, json!({}))], json!({}), true),
        (false, vec![(END, json!({})), (BEGIN, theirs.clone())], json!({}), true),
        (false, vec![(END, json!({})), (BEGIN, theirs.clone())], theirs.clone(), true),
    ] {
        for nested in [false, true] {
            let case = format!("joins: {joins}, {meanwhile:?}, {params}, nested: {nested}");
            let before = |app: &mut Headless| {
                for (command, params) in &meanwhile {
                    app.call("engine.execute", json!({"command": command, "params": params})).unwrap();
                }
            };
            let mut app = Shared { app: Headless::with_document(), before, after: |_: &mut Headless| () };
            if joins {
                app.app.call("engine.execute", json!({"command": BEGIN, "params": {"owner": "mine"}})).unwrap();
            }
            let end = if nested {
                json!({"id": "command.batch", "params": {"commands": [{"command": END, "params": params}]}})
            } else {
                json!({"id": END, "params": params})
            };
            let batch = json!({"atomic": true, "steps": [steps()["steps"][0], end]});
            let reply = call_tool(&mut app, "command_batch", &batch);
            let kept: Value = serde_json::from_str(text(&reply)).unwrap();
            let error = kept["undoGroupError"].as_str().unwrap_or_default();
            let early = if joins { "edits joined ended before the batch did" } else { "ended the batch's undo step before the batch did" };
            assert_eq!((reply.is_error, error.contains(early)), (told, told), "{case}: {kept}");
            assert_eq!(kept["completed"], 2, "{case}: {kept}");
            assert_eq!(app.app.session.undo_group_owner(), None, "{case}: the step ended the group that was open");
        }
    }
}

/// An app whose undo groups take no owner gets a group without one, and the end of that group names none either.
#[test]
fn an_app_that_knows_no_owners_gets_an_undo_group_without_one() {
    let (reply, asked) = batch(|command, params| {
        if params.get("owner").is_some() {
            return Err(format!("invalid parameters for `{command}`: unknown parameter `owner`; the command takes: label"));
        }
        Ok(Value::Null)
    });
    assert!(!reply.is_error, "{}", text(&reply));
    assert!(asked[0].1["owner"].is_string(), "{:?}", asked[0]);
    let rectangle = steps()["steps"][0]["params"].clone();
    let after = [(BEGIN, json!({"label": "Batch"})), ("shape.rectangle", rectangle), (END, json!({}))];
    assert_eq!(asked[1..], after.map(|(command, params)| (command.to_owned(), params)));
}

/// An end without an owner could end another client's group, so none follows a begin without an owner whose reply is lost.
/// The error says that the undo step may be open.
#[test]
fn a_lost_begin_without_an_owner_is_reported_as_open() {
    let (reply, asked) = batch(|command, params| {
        Err(match params.get("owner") {
            Some(_) => format!("invalid parameters for `{command}`: unknown parameter `owner`; the command takes: label"),
            None => "timeout: no reply in 60s".into(),
        })
    });
    assert!(reply.is_error && text(&reply).contains("may still be open: timeout: no reply in 60s"), "{}", text(&reply));
    assert_eq!(asked.iter().map(|(command, _)| command.as_str()).collect::<Vec<_>>(), [BEGIN, BEGIN]);
}

/// When the app ended the group before the batch did, the reply says so, unless a step of the batch ended it: an end that
/// has the number of the batch's group among those of the groups it closed (`closed`).
#[test]
fn a_batch_says_when_the_app_ended_its_undo_group_early() {
    let other = json!({"owner": "someone else"});
    let nested = |command: &str, params: Value| json!({"id": "command.batch", "params": {"commands": [{"command": command, "params": params}]}});
    for (step, closed, told) in [
        (json!({"id": "text.create", "params": {"text": END}}), json!([7]), true),
        (json!({"id": END, "params": other}), json!([]), true),
        (json!({"id": END, "params": other}), json!([9]), true),
        (json!({"id": END}), json!([]), true),
        (json!({"id": END}), json!([9]), true),
        (json!({"id": END}), json!([9, 7]), false),
        (nested(END, other.clone()), json!([9]), true),
        (nested(END, json!({})), json!([]), true),
        (nested(END, json!({})), json!([7]), false),
        (json!({"id": BEGIN}), json!([]), true),
        (nested(BEGIN, json!({})), json!([]), true),
    ] {
        let answer = |command: &str, params: &Value| {
            Ok(match command {
                BEGIN if params.get("owner").is_some() => json!({"began": true, "number": 7}),
                BEGIN => Value::Null,
                // The end of the batch itself, which names the batch's owner, finds no group of that owner.
                END if params.get("owner").is_some() && *params != other => json!({"ended": false}),
                "command.batch" => json!({"results": [{"closed": closed}]}),
                _ => json!({ "closed": closed }),
            })
        };
        let mut app = App { answer, asked: Vec::new() };
        let reply = call_tool(&mut app, "command_batch", &json!({"atomic": true, "steps": [step]}));
        let kept: Value = serde_json::from_str(text(&reply)).unwrap();
        let error = kept["undoGroupError"].as_str().unwrap_or_default();
        assert_eq!((reply.is_error, error.contains(ENDED)), (told, told), "{step}, {closed}: {kept}");
        assert_eq!(kept["completed"], 1, "{step}, {closed}: {kept}");
    }
}

/// A step that gets its command or its owner from the result of an earlier step counts as the same step written out: one
/// that ends the batch's undo group gives no error, and one that names another owner ends no group.
#[test]
fn a_batch_reads_the_end_of_its_undo_group_through_references() {
    for (command, params, told) in
        [("$0.matches.0.name", json!({}), false), (END, json!({"owner": "$0.matches.1.name"}), true), ("$0.matches.1.name", json!({}), true)]
    {
        let answer = |command: &str, params: &Value| {
            Ok(match command {
                BEGIN => json!({"began": true, "number": 7}),
                END => json!({"ended": false}),
                "document.find" => json!({"matches": [{"name": END}, {"name": "someone else"}]}),
                _ => {
                    let others = params["commands"][0]["params"].get("owner").is_some();
                    json!({"results": [{"closed": if others { json!([9]) } else { json!([7]) }}]})
                }
            })
        };
        let mut app = App { answer, asked: Vec::new() };
        let nested = json!({"id": "command.batch", "params": {"commands": [{"command": command, "params": params}]}});
        let steps = json!([{"id": "document.find", "params": {"name": END}}, nested]);
        let reply = call_tool(&mut app, "command_batch", &json!({"atomic": true, "steps": steps}));
        let kept: Value = serde_json::from_str(text(&reply)).unwrap();
        let error = kept["undoGroupError"].as_str().unwrap_or_default();
        assert_eq!((reply.is_error, error.contains(ENDED)), (told, told), "{nested}: {kept}");
        assert_eq!(kept["completed"], 2, "{nested}: {kept}");
    }
}

/// An atomic batch in an undo group that is open already ends only its own group, so the edits in the batch and the ones
/// after it are one undo step.
#[test]
fn an_atomic_batch_leaves_an_open_undo_group_open() {
    let mut app = Headless::with_document();
    let run = |app: &mut Headless, command: &str, params: Value| app.call("engine.execute", json!({"command": command, "params": params})).unwrap();
    let nodes = |app: &Headless| app.session.doc().unwrap().doc.node_count();
    let before = nodes(&app);
    run(&mut app, BEGIN, json!({"label": "Mine"}));
    let reply = call_tool(&mut app, "command_batch", &steps());
    assert!(!reply.is_error, "{}", text(&reply));
    run(&mut app, "shape.ellipse", json!({"x": 20, "y": 1, "width": 5, "height": 5}));
    run(&mut app, END, json!({}));
    assert_eq!(nodes(&app), before + 2);
    assert_eq!(run(&mut app, "edit.undo", json!({}))["undone"], "Mine");
    assert_eq!(nodes(&app), before, "one undo takes back the batch and the ellipse");
}

/// A step that begins an undo group without an owner joins the group of its batch, which the end of the batch closes: an
/// edit after the batch is an undo step of its own.
#[test]
fn an_atomic_batch_ends_the_undo_group_that_its_step_joins() {
    let mut app = Headless::with_document();
    let run = |app: &mut Headless, command: &str, params: Value| app.call("engine.execute", json!({"command": command, "params": params})).unwrap();
    let nodes = |app: &Headless| app.session.doc().unwrap().doc.node_count();
    let before = nodes(&app);
    let rectangle = steps()["steps"][0].clone();
    let batch = json!({"atomic": true, "steps": [rectangle, {"id": BEGIN}, rectangle]});
    let reply = call_tool(&mut app, "command_batch", &batch);
    assert!(!reply.is_error, "{}", text(&reply));
    assert_eq!(app.session.undo_group_owner(), None);
    run(&mut app, "shape.ellipse", json!({"x": 20, "y": 1, "width": 5, "height": 5}));
    assert_eq!(nodes(&app), before + 3);
    run(&mut app, "edit.undo", json!({}));
    assert_eq!(nodes(&app), before + 2, "the ellipse is a step of its own");
    run(&mut app, "edit.undo", json!({}));
    assert_eq!(nodes(&app), before, "the batch is one undo step");
}
