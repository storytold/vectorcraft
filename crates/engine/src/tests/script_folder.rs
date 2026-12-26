//! The Scripts folder: what a listing holds and leaves out, its order and labels, its limits, the
//! read of a listed script, `script.listInstalled` and the automation read root.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::*;

include!("support/script_folder.rs");

#[test]
fn an_installed_run_reads_its_includes_in_the_folder_its_read_found() {
    let dir = folder("installed-scope");
    let checked = dir.join("Scripts").join("tools");
    let swapped = dir.join("swapped");
    for (folder, x) in [(&checked, 1), (&swapped, 2)] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("draw.jsx"), "").unwrap();
        std::fs::write(folder.join("lib.jsxinc"), format!("var x = {x};")).unwrap();
    }
    // The path now leads through a link to another folder, as after a link was put in place of the
    // folder once the script's text was read.
    let link = dir.join("link");
    link_folder(&swapped, &link);
    let mut s = Session::new();
    let request = script::Request {
        name: "draw.jsx".into(),
        name_given: false,
        file: Some(link.join("draw.jsx").to_string_lossy().into_owned()),
        checked_real: Some(std::fs::canonicalize(checked.join("draw.jsx")).unwrap()),
        source: "#include \"lib.jsxinc\"\nvc.log(x);".into(),
        args: Default::default(),
        fuel: script::DEFAULT_FUEL,
        locale: "en_US".into(),
        answers: Vec::new(),
        module: false,
        actions: Vec::new(),
    };
    s.script_start(request).unwrap();
    assert_eq!(s.script_run_to_end().unwrap()["log"], json!([1]));
    let _ = std::fs::remove_dir_all(dir);
}
