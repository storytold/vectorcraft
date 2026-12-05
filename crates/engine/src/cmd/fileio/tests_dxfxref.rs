//! External references of DXF drawings through the commands: found from the drawing's folder (as
//! stored, with Windows separators, or by file name), listed by `document.dxfInfo` with the file
//! found, read from the path `dxf.xrefPaths` gives, and placed as `document.open` reads them.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

/// A fresh folder for one test (removed when dropped).
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vectorcraft-dxfxref-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plans")).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
    fn write(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.file(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dxf(blocks: &[(i32, &str)], entities: &[(i32, &str)]) -> Vec<u8> {
    let mut p: Vec<(i32, &str)> = vec![(0, "SECTION"), (2, "BLOCKS")];
    p.extend_from_slice(blocks);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
    p.extend_from_slice(entities);
    p.extend([(0, "ENDSEC"), (0, "EOF")]);
    p.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
}

/// A drawing inserting external reference `Plan`, which names `stored`.
fn host(stored: &str) -> Vec<u8> {
    let blocks = [(0, "BLOCK"), (2, "Plan"), (70, "4"), (10, "0"), (20, "0"), (3, "Plan"), (1, stored), (0, "ENDBLK")];
    dxf(&blocks, &[(0, "INSERT"), (8, "0"), (2, "Plan"), (10, "0"), (20, "0")])
}

/// A drawing of one line.
fn plan() -> Vec<u8> {
    dxf(&[], &[(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0")])
}

fn symbols(s: &Session) -> Vec<String> {
    s.documents()[s.active_index().unwrap()].doc.symbols.iter().map(|y| y.name.clone()).collect()
}

fn warnings(r: &Value) -> Vec<String> {
    r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

#[test]
fn a_reference_is_found_from_the_drawings_folder_with_windows_separators() {
    let dir = Folder::new("relative");
    dir.write("plans/plan.dxf", &plan());
    let path = dir.write("host.dxf", &host(r"plans\plan.dxf"));
    let info = Session::new().execute("document.dxfInfo", &json!({"path": path})).unwrap();
    let found = PathBuf::from(info["xrefs"][0]["found"].as_str().unwrap());
    assert_eq!(found.canonicalize().unwrap(), PathBuf::from(dir.file("plans/plan.dxf")).canonicalize().unwrap());
    assert_eq!((info["xrefs"][0]["name"].as_str(), info["xrefs"][0]["path"].as_str()), (Some("Plan"), Some(r"plans\plan.dxf")));
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(symbols(&s), ["Plan"], "{r}");
    assert!(warnings(&r).iter().all(|w| !w.contains("external")), "{r}");
}

#[test]
fn a_reference_moved_beside_the_drawing_is_found_by_its_file_name() {
    let dir = Folder::new("byname");
    dir.write("plan.dxf", &plan());
    let path = dir.write("host.dxf", &host(r"C:\projects\old\plan.dxf"));
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(symbols(&s), ["Plan"]);
}

#[test]
#[cfg(unix)]
fn reference_cycles_compare_file_identities_through_symlinked_folders() {
    // Each synthetic drawing has its own line and references the other drawing.
    let drawing = |stored: &str| {
        let blocks = [(0, "BLOCK"), (2, "Plan"), (70, "4"), (10, "0"), (20, "0"), (1, stored), (0, "ENDBLK")];
        let entities =
            [(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0"), (0, "INSERT"), (8, "0"), (2, "Plan"), (10, "0"), (20, "0")];
        dxf(&blocks, &entities)
    };
    for aliased_root in [false, true] {
        let dir = Folder::new(if aliased_root { "cycle-root-alias" } else { "cycle-back-alias" });
        let real = std::fs::canonicalize(&dir.0).unwrap();
        std::os::unix::fs::symlink(&real, dir.0.join("alias")).unwrap();
        let real_host = real.join("host.dxf").to_string_lossy().into_owned();
        let alias_host = real.join("alias/host.dxf").to_string_lossy().into_owned();
        let (opened, back) = if aliased_root { (&alias_host, &real_host) } else { (&real_host, &alias_host) };
        dir.write("host.dxf", &drawing("plans/plan.dxf"));
        dir.write("plans/plan.dxf", &drawing(back));
        let mut s = Session::new();
        let r = s.execute("document.open", &json!({"path": opened})).unwrap();
        assert!(warnings(&r).iter().any(|w| w.contains("naming a drawing that holds them")), "{r}");
        let doc = &s.documents()[s.active_index().unwrap()].doc;
        assert_eq!(symbols(&s), ["Plan"], "the host isn't attached inside its reference");
        assert!(matches!(&doc.symbols[0].art.kind, vectorcraft_doc::NodeKind::Path { .. }), "the reference keeps only its own line");
        let mut paths = 0;
        doc.walk(|n| {
            if matches!(&n.kind, vectorcraft_doc::NodeKind::Path { .. }) {
                paths += 1;
            }
        });
        assert_eq!(paths, 1, "the host's line is drawn once");
    }
}

#[test]
fn a_missing_reference_warns_and_a_given_path_reads_it() {
    let dir = Folder::new("given");
    let moved = dir.write("plans/moved.dxf", &plan());
    let path = dir.write("host.dxf", &host("plan.dxf"));
    let info = Session::new().execute("document.dxfInfo", &json!({"path": path})).unwrap();
    assert_eq!(info["xrefs"], json!([{"name": "Plan", "path": "plan.dxf", "found": null, "checked": true}]), "{info}");
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("`Plan` (plan.dxf) wasn't found")), "{r}");
    assert!(symbols(&s).is_empty());
    let r = s.execute("document.open", &json!({"path": path, "dxf": {"xrefPaths": {"Plan": moved}}})).unwrap();
    assert_eq!(symbols(&s), ["Plan"], "{r}");
}

#[test]
fn xref_paths_must_name_a_reference_and_a_file() {
    let dir = Folder::new("bad");
    let path = dir.write("host.dxf", &host("plan.dxf"));
    for bad in [json!({"Plan": ""}), json!({" ": "/x.dxf"}), json!({"Plan": 3})] {
        let e = Session::new().execute("document.open", &json!({"path": path, "dxf": {"xrefPaths": bad}}));
        assert!(e.is_err(), "{bad}");
    }
}

#[cfg(unix)]
#[test]
fn a_given_path_is_read_even_when_stored_path_policy_refuses_it() {
    let dir = Folder::new("given-above-root");
    let bytes = plan();
    let moved = dir.write("plans/moved.dxf", &bytes);
    // Unix keeps /.. at the root; stored paths may not climb above it.
    let given = format!("/../{}", moved.trim_start_matches('/'));
    assert_eq!(std::fs::read(&given).unwrap(), bytes);
    assert!(document_path(&given, None).is_err());
    assert!(dxfimport::find_xref(&given, None).is_none());
    // Stored in a drawing, the same path is still refused.
    assert_eq!(dxfimport::read_xref(&given, None, bytes.len() as u64), vectorcraft_cad::XrefFile::NotFound);
    let len = bytes.len() as u64;
    assert_eq!(dxfimport::read_given_xref(&given, len), vectorcraft_cad::XrefFile::Read { path: given.clone(), bytes: bytes.clone() });
    assert_eq!(dxfimport::read_given_xref(&given, len - 1), vectorcraft_cad::XrefFile::TooLarge { path: given.clone() });
    let path = dir.write("host.dxf", &host("missing.dxf"));
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path, "dxf": {"xrefPaths": {"Plan": given}}})).unwrap();
    assert_eq!(symbols(&s), ["Plan"], "{r}");
    assert!(warnings(&r).iter().all(|w| !w.contains("external")), "{r}");
}

#[test]
fn references_are_found_from_the_path_read_whatever_the_name() {
    // A place of `{"path": "host.dxf"}` reads under its bare name: the path finds the folder.
    let dir = Folder::new("named");
    dir.write("plan.dxf", &plan());
    let path = dir.write("host.dxf", &host("plan.dxf"));
    let bytes = std::fs::read(&path).unwrap();
    let l = load::load_with("host.dxf", &bytes, &LoadOptions { path: Some(path), ..Default::default() }).unwrap();
    assert_eq!(l.doc.symbols.iter().map(|y| y.name.as_str()).collect::<Vec<_>>(), ["Plan"], "{:?}", l.warnings);
}

#[test]
fn a_relative_given_path_is_taken_from_the_working_folder() {
    let o = dxfimport::options("document.open", Some(&json!({"xrefPaths": {"Plan": "plans/plan.dxf"}}))).unwrap();
    let [(name, path)] = &o.xref_paths[..] else { panic!("{:?}", o.xref_paths) };
    assert_eq!(name, "Plan");
    assert_eq!(PathBuf::from(path), std::env::current_dir().unwrap().join("plans/plan.dxf"));
}

#[test]
fn placing_a_drawing_reads_its_references() {
    let dir = Folder::new("place");
    dir.write("plan.dxf", &plan());
    let path = dir.write("host.dxf", &host("plan.dxf"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.place", &json!({"path": path, "dxf": {}})).unwrap();
    assert_eq!(symbols(&s), ["Plan"]);
}

#[test]
fn a_drawing_with_only_a_missing_reference_names_it_when_it_cannot_be_placed() {
    let dir = Folder::new("place-missing");
    let path = dir.write("host.dxf", &host("plan.dxf"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let e = s.execute("file.place", &json!({"path": path, "dxf": {}})).unwrap_err().to_string();
    assert!(e.contains("has no art to place") && e.contains("`Plan`") && e.contains("wasn't found"), "{e}");
}

#[test]
fn dxf_info_looks_for_as_many_references_as_an_import_and_lists_the_rest_unchecked() {
    let dir = Folder::new("info-cap");
    dir.write("plan.dxf", &plan());
    let count = vectorcraft_cad::MAX_XREF_LOOKUPS + 2;
    let names: Vec<String> = (0..count).map(|i| format!("Ref{i:04}")).collect();
    let mut blocks: Vec<(i32, &str)> = vec![];
    for n in &names {
        blocks.extend([(0, "BLOCK"), (2, n.as_str()), (70, "4"), (10, "0"), (20, "0"), (3, n.as_str()), (1, "plan.dxf"), (0, "ENDBLK")]);
    }
    let path = dir.write("host.dxf", &dxf(&blocks, &[]));
    let info = Session::new().execute("document.dxfInfo", &json!({"path": path})).unwrap();
    let rows = info["xrefs"].as_array().unwrap();
    assert_eq!(rows.len(), count, "every reference is listed");
    let checked = rows.iter().filter(|r| r["checked"] == json!(true)).count();
    assert_eq!(checked, vectorcraft_cad::MAX_XREF_LOOKUPS);
    for r in rows {
        assert_eq!(r["path"], json!("plan.dxf"));
        assert_eq!(r["found"].is_string(), r["checked"] == json!(true), "{r}");
    }
}
