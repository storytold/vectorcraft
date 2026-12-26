//! The script object model's workspace methods: `app.saveWorkspace`, `switchWorkspace`,
//! `deleteWorkspace` and `resetWorkspace`.

use serde_json::{Value, json};

use crate::script::workspaces::{MAX_WORKSPACE_CALLS, ScriptWorkspaces, WorkspaceCall, WorkspaceChange};
use crate::*;

/// Workspaces by name: a name that is not there can be saved, and only one that is there can be
/// chosen or deleted.
struct Names(Vec<String>);

impl ScriptWorkspaces for Names {
    fn change(&mut self, call: WorkspaceCall) -> Option<WorkspaceChange> {
        let at = |n: &String| self.0.iter().position(|x| x == n);
        let id = match &call {
            WorkspaceCall::Save(n) if at(n).is_some() => return None,
            WorkspaceCall::Save(n) => {
                self.0.push(n.clone());
                None
            }
            WorkspaceCall::Switch(n) => Some(self.0[at(n)?].clone()),
            WorkspaceCall::Delete(n) => {
                let i = at(n)?;
                Some(self.0.remove(i))
            }
            WorkspaceCall::Reset => Some("now".into()),
        };
        Some(change(call, id.as_deref()))
    }
}

/// The change of `call`, whose save makes a workspace with its name as its id.
fn change(call: WorkspaceCall, id: Option<&str>) -> WorkspaceChange {
    let new_id = if let WorkspaceCall::Save(name) = &call { Some(name.clone()) } else { None };
    WorkspaceChange { call, id: id.map(str::to_owned), new_id, saved: None }
}

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.script_workspaces = Some(Box::new(Names(vec!["Main".into()])));
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

fn log(s: &mut Session, source: &str) -> Value {
    run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"))["log"].clone()
}

#[test]
fn a_kept_run_hands_over_only_the_changes_it_could_make_in_order() {
    let mut s = Session::new();
    let out = log(
        &mut s,
        "vc.log([app.switchWorkspace('Gone'), app.saveWorkspace('Draft'), app.saveWorkspace('Main'), app.switchWorkspace('Draft'),\
         app.deleteWorkspace('Main'), app.deleteWorkspace('Main'), app.resetWorkspace()]);",
    );
    assert_eq!(out, json!([[false, true, false, true, true, false, true]]));
    let changes = s.take_script_workspace_changes();
    assert_eq!(
        changes,
        [
            change(WorkspaceCall::Save("Draft".into()), None),
            change(WorkspaceCall::Switch("Draft".into()), Some("Draft")),
            change(WorkspaceCall::Delete("Main".into()), Some("Main")),
            change(WorkspaceCall::Reset, Some("now")),
        ]
    );
    // They are handed over once.
    assert!(s.take_script_workspace_changes().is_empty());
}

#[test]
fn a_run_that_fails_hands_over_no_workspace_change() {
    let mut s = Session::new();
    let e = run(&mut s, "app.saveWorkspace('Draft'); throw new Error('stop');").unwrap_err().to_string();
    assert!(e.contains("stop"), "{e}");
    assert!(s.take_script_workspace_changes().is_empty());
}

#[test]
fn a_bad_workspace_name_throws_and_changes_nothing() {
    let mut s = Session::new();
    for method in ["saveWorkspace", "switchWorkspace", "deleteWorkspace"] {
        for (argument, kind) in [("", "TypeError"), ("5", "TypeError"), ("'  '", "Error"), ("new Array(5000).join('a')", "RangeError")] {
            let out = log(&mut s, &format!("try {{ app.{method}({argument}); vc.log('ran'); }} catch (e) {{ vc.log(e.name); }}"));
            assert_eq!(out, json!([kind]), "{method}({argument})");
        }
    }
    assert!(s.take_script_workspace_changes().is_empty());
}

#[test]
fn one_run_calls_the_workspace_methods_a_limited_number_of_times() {
    let mut s = Session::new();
    let source = format!(
        "for (var i = 0; i < {MAX_WORKSPACE_CALLS}; i++) app.switchWorkspace('Gone');\
         try {{ app.resetWorkspace(); vc.log('ran'); }} catch (e) {{ vc.log(e.name); }}"
    );
    assert_eq!(log(&mut s, &source), json!(["RangeError"]));
    assert!(s.take_script_workspace_changes().is_empty());
    // The next run starts its own count.
    assert_eq!(log(&mut s, "vc.log(app.resetWorkspace());"), json!([true]));
}

#[test]
fn a_call_with_a_bad_workspace_name_counts_toward_the_limit() {
    let mut s = Session::new();
    for method in ["saveWorkspace", "switchWorkspace", "deleteWorkspace"] {
        let source = format!(
            "for (var i = 1; i < {MAX_WORKSPACE_CALLS}; i++) try {{ app.{method}(5); }} catch (e) {{}}\
             vc.log(app.resetWorkspace());\
             try {{ app.resetWorkspace(); vc.log('ran'); }} catch (e) {{ vc.log(e.name); }}\
             try {{ app.{method}(5); vc.log('ran'); }} catch (e) {{ vc.log(e.name); }}"
        );
        assert_eq!(log(&mut s, &source), json!([true, "RangeError", "RangeError"]), "{method}");
    }
}

#[test]
fn without_workspaces_each_method_says_so() {
    let mut s = Session::new();
    // The workspaces given to one run are not the next one's.
    log(&mut s, "app.resetWorkspace();");
    s.take_script_workspace_changes();
    for call in ["saveWorkspace('Main')", "switchWorkspace('Main')", "deleteWorkspace('Main')", "resetWorkspace()"] {
        let e = s.execute("script.run", &json!({"source": format!("app.{call};"), "name": "t.js"})).unwrap_err().to_string();
        assert!(e.contains("Workspaces are not available here"), "{call}: {e}");
    }
    assert!(s.take_script_workspace_changes().is_empty());
}
