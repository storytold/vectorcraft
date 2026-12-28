//! Every command that takes the path of a file or a folder keeps to the automation roots, for each
//! way to write a path that leads out of them.

use serde_json::Value;
use vectorcraft_testkit::path_roots::{Folders, Sweep, engine_params};

use crate::file_access::confine;
use crate::*;

/// Each param of the command catalog that names a file or a folder, and each folder preference,
/// refuses every form of a path out of the roots ([`Sweep::problems`]). A command added later is
/// in the catalog, so it is checked too. When its path alone does not bring it to the check, this
/// test fails until `vectorcraft_testkit::path_roots` has a call for it, or a reason to leave it out.
#[test]
fn every_path_param_keeps_to_the_automation_roots() {
    // `prefs.set` and `prefs.reset` load the Additional Plug-ins Folder this session names.
    let _folder = super::plugins::PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let run = |s: &mut Session, folders: &Folders, id: &str, params: &Value| {
        confine(folders.roots.as_ref(), || s.execute(id, params)).map(|reply| reply.to_string()).map_err(|e| e.to_string())
    };
    let params = engine_params();
    assert!(params.len() > 100, "only {} params", params.len());
    let sweep = Sweep { params, opens_nothing: &[], start: &|session, _| session, run: &run, calls: &|_, _| None };
    let problems = sweep.problems();
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}
