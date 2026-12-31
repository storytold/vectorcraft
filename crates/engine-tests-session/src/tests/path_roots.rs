//! Every command that takes the path of a file or a folder keeps to the automation roots, for each
//! way to write a path that leads out of them.

use serde_json::Value;
use vectorcraft_engine::file_access::AutomationRoots;
use vectorcraft_testkit::{
    TempDir,
    fixtures::exec,
    path_roots::{Folders, PathParam, Sweep, engine_params},
};

use super::{json, session};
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
    let sweep = Sweep { params, not_refused: &[], start: &|session, _| session, run: &run, calls: &|_, _| None };
    let problems = sweep.problems();
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}

/// The sweep names a command that is refused at the write root and is not on its list of commands that write.
#[test]
fn the_sweep_reports_a_write_destination_that_is_not_listed() {
    let run = |_: &mut Session, _: &Folders, _: &str, _: &Value| Err("automation path rejected: outside the write root".to_string());
    let params = ["css.export", "file.place"].map(|id| PathParam { id, key: "path", folder: false }).to_vec();
    let sweep = Sweep { params, not_refused: &[], start: &|session, _| session, run: &run, calls: &|_, _| None };
    let unlisted: Vec<String> = sweep.problems().into_iter().filter(|problem| problem.contains("`WRITTEN`")).collect();
    assert_eq!(unlisted.len(), 1, "{unlisted:?}");
    assert!(unlisted[0].starts_with("file.place `path`"), "{unlisted:?}");
}

#[test]
fn relinking_from_a_folder_keeps_to_the_read_root() {
    let dir = TempDir::new("relink-folder");
    let root = dir.join("read");
    let inside = root.join("found");
    let outside = dir.join("outside");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let original = root.join("photo.png");
    let replacement = inside.join("photo.png");
    std::fs::write(&original, tests_links::png(4, 4, [255, 0, 0])).unwrap();
    std::fs::copy(&original, &replacement).unwrap();
    std::fs::copy(&original, outside.join("photo.png")).unwrap();

    let mut s = session();
    let placed = exec(&mut s, "file.place", json!({"path": original, "link": true}));
    std::fs::remove_file(&original).unwrap();
    let links = |s: &mut Session| exec(s, "links.list", json!({}));
    let before = links(&mut s);
    assert_eq!(before["links"][0]["status"], "missing");
    let st = s.doc().unwrap();
    let doc = st.doc.clone();
    let history = format!("{:?}", st.history);

    let roots = AutomationRoots::new(&[&root], &[]).unwrap();
    let e = confine(roots.as_ref(), || s.execute("links.relink", &json!({"folder": outside}))).unwrap_err();
    assert!(e.to_string().contains("outside the read root"), "{e}");
    let st = s.doc().unwrap();
    assert_eq!(st.doc, doc);
    assert_eq!(format!("{:?}", st.history), history);
    assert_eq!(links(&mut s), before);

    #[cfg(unix)]
    {
        let folder = root.join("symlink");
        std::fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(outside.join("photo.png"), folder.join("photo.png")).unwrap();
        let r = confine(roots.as_ref(), || s.execute("links.relink", &json!({"folder": folder}))).unwrap();
        assert_eq!(r, json!({"relinked": [], "notFound": ["photo.png"]}));
        let st = s.doc().unwrap();
        assert_eq!(st.doc, doc);
        assert_eq!(format!("{:?}", st.history), history);
        assert_eq!(links(&mut s), before);
    }

    let r = confine(roots.as_ref(), || s.execute("links.relink", &json!({"folder": inside}))).unwrap();
    assert_eq!(r["relinked"], placed["ids"]);
    let after = links(&mut s);
    assert_eq!(after["links"][0]["status"], "ok");
    assert_eq!(after["links"][0]["path"], json!(replacement));
}
