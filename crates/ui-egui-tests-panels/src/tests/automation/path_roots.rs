//! Every command that takes the path of a file or a folder keeps to the automation roots when a
//! control request runs it in the app: the app's own commands, and the engine's as the app runs them.

use vectorcraft_testkit::path_roots::{Folders, PathParam, Sweep, engine_params, path_params};

use super::*;
use crate::panels::actions::tests_support::push_set;

/// The params of the app's commands that the sweep leaves out, with the reason.
const LEFT_OUT: &[(&str, &str, &str)] = &[
    ("file.openWith", "path", "needs an importer plug-in; `open_with_lists_importers_and_opens_a_file_with_one` checks it with one"),
    ("file.showPackage", "folder", "is refused to every control request, as `automation_cannot_hand_files_or_urls_to_other_apps` checks"),
    ("help.discover", "path", "is part of the reply"),
    ("ui.blendOptions", "path", "is an orientation of the blend"),
    ("ui.brushOptions", "path", "is a word of the description, not a param"),
    ("ui.libraryPanel.locate", "path", "goes to the command that loads a library of the panel's kind, which the sweep checks"),
    ("ui.quickActions.add", "path", "is a kind of selection"),
    ("ui.quickActions.reset", "path", "is a kind of selection"),
];

/// An app and the sender of its control requests.
struct Host {
    app: VectorcraftApp,
    tx: std::sync::mpsc::Sender<ControlRequest>,
}

/// An app for `session` that is confined to the roots of `folders`, with a Scripts folder, a
/// workspace and an action set.
fn host(mut session: Session, folders: &Folders) -> Host {
    session.attach_scripts_dir(folders.at("in").into());
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let app = VectorcraftApp::new(session, services).with_control(rx).with_automation_roots(folders.roots.clone());
    let mut app = crate::testing::windowed(app);
    app.run("window.workspace.new", json!({"name": "W"})).unwrap();
    push_set(&mut app, "Set", vec![]);
    Host { app, tx }
}

/// The reply to a request that runs command `id`. A dialog that opens with the path is confirmed,
/// and what the OK answers is the reply: that is when the command opens the file.
fn run(host: &mut Host, _: &Folders, id: &str, params: &Value) -> Result<String, String> {
    let Host { app, tx } = host;
    if id == "ui.pdfSummary.save" {
        app.run("ui.savePdfDialog", json!({})).unwrap();
    }
    app.ui.status.clear();
    let dialogs = open_dialogs(app).len();
    let mut reply = request(app, tx, "engine.execute", json!({"command": id, "params": params}));
    if reply["ok"] == true && open_dialogs(app).len() > dialogs {
        reply = request(app, tx, "ui.dialog.confirm", json!({}));
    }
    let ok = reply["ok"] == true;
    let text = format!("{reply} {}", app.ui.status);
    for _ in 0..4 {
        if open_dialogs(app).is_empty() {
            break;
        }
        request(app, tx, "ui.dialog.cancel", json!({}));
    }
    if ok { Ok(text) } else { Err(text) }
}

/// The calls of the app's commands that ask for more than the path.
fn calls(param: PathParam, p: &str) -> Option<Vec<Value>> {
    let call = match param.id {
        "window.workspace.export" => json!({"name": "W", "path": p}),
        "ui.actionSet.save" => json!({"set": 0, "path": p}),
        _ => return None,
    };
    Some(vec![call])
}

/// Each param of the app's and the engine's commands that names a file or a folder, and each folder
/// preference, refuses every form of a path out of the roots ([`Sweep::problems`]). A command added
/// later is checked too, as in the engine's test of the same name.
#[test]
fn every_path_param_keeps_to_the_automation_roots() {
    let app_commands = || vectorcraft_ui_egui::menus::UI_COMMANDS.iter().map(|c| (c.0, c.3));
    let of_app = path_params(app_commands().filter(|(id, _)| vectorcraft_engine::find_command(id).is_none()));
    assert!(of_app.len() > 30, "only {} params of the app's commands", of_app.len());
    let mut params = engine_params();
    params.extend(of_app);
    let problems = Sweep { params, opens_nothing: LEFT_OUT, start: &host, run: &run, calls: &calls }.problems();
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}
