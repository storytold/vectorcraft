//! External references of DXF drawings through the commands: found from the drawing's folder (as
//! stored, with Windows separators, or by file name), listed by `document.dxfInfo` with the file
//! found, read from the path `dxf.xrefPaths` gives, and placed as `document.open` reads them.

use std::path::PathBuf;

use serde_json::json;
use vectorcraft_doc::source::Source;

use super::*;

include!("../../tests/support/cmd/fileio/tests_dxfxref.rs");
// Only the test of a path that climbs above the root reads the symbols and the warnings here.
#[cfg(unix)]
include!("../../tests/support/cmd/fileio/tests_dxfxref_read.rs");

#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
#[test]
fn a_preview_keeps_referenced_dwg_conversions_only_within_its_budget() {
    vectorcraft_cad::dwg::allow_in_process();
    let dir = Folder::new("held-budget");
    dir.write("plan.dwg", &craft_dwg::dxf_to_dwg_as(&plan(), "AC1018").unwrap());
    let path = dir.write("host.dxf", &host("plan.dwg"));
    let bytes = std::fs::read(&path).unwrap();
    let o = vectorcraft_cad::ImportOptions::default();
    let (all, held, refused) = dxfimport::import_drawing_held_within(Source::Borrowed(&bytes), &o, Some(&path), usize::MAX).unwrap();
    assert_eq!(refused, None);
    assert_eq!(held.len(), 1, "a conversion within the budget is kept");
    assert_eq!(all.document.symbols.len(), 1);
    let (none, held, _) = dxfimport::import_drawing_held_within(Source::Borrowed(&bytes), &o, Some(&path), 0).unwrap();
    assert!(held.is_empty(), "a conversion past the budget isn't kept");
    assert_eq!(none.document.symbols.len(), 1, "the referenced drawing still comes in");
    // At a scale the canvas can't hold, a preview shows the drawing fitted, with its references.
    let too_large = vectorcraft_cad::ImportOptions { scale: Some(1e-6), ..o.clone() };
    let why = dxfimport::import_drawing(&bytes, &too_large, Some(&path)).unwrap_err();
    let (shown, held, refused) = dxfimport::import_drawing_held_within(Source::Borrowed(&bytes), &too_large, Some(&path), usize::MAX).unwrap();
    assert_eq!(refused, Some(why), "the preview says why an import refuses the scale");
    let fitted = dxfimport::import_drawing(&bytes, &vectorcraft_cad::ImportOptions { fit: true, ..o.clone() }, Some(&path)).unwrap();
    assert_eq!(shown.document.artboards[0].rect, fitted.document.artboards[0].rect);
    assert_eq!(shown.read_xrefs, fitted.read_xrefs);
    assert_eq!((shown.document.symbols.len(), held.len()), (1, 1), "the reference comes in and its one conversion is kept");

    let missing = vectorcraft_cad::ImportOptions { layout: Some("Missing".into()), ..o };
    let why = dxfimport::import_drawing(&bytes, &missing, Some(&path)).unwrap_err();
    assert!(why.contains("no layout `Missing`"), "{why}");
    assert_eq!(dxfimport::import_drawing_held_within(Source::Borrowed(&bytes), &missing, Some(&path), usize::MAX).err(), Some(why));
}

#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
#[test]
fn a_dwg_referenced_twice_is_charged_once_against_the_budget() {
    vectorcraft_cad::dwg::allow_in_process();
    let dir = Folder::new("held-shared");
    // big.dwg converts to more DXF than small.dwg.
    let big = dxf(
        &[],
        &[(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0"), (0, "LINE"), (8, "0"), (10, "0"), (20, "5"), (11, "10"), (21, "5")],
    );
    dir.write("big.dwg", &craft_dwg::dxf_to_dwg_as(&big, "AC1018").unwrap());
    dir.write("small.dwg", &craft_dwg::dxf_to_dwg_as(&plan(), "AC1018").unwrap());
    let block =
        |name: &'static str, file: &'static str| vec![(0, "BLOCK"), (2, name), (70, "4"), (10, "0"), (20, "0"), (3, name), (1, file), (0, "ENDBLK")];
    let mut blocks = block("A", "small.dwg");
    blocks.extend(block("B", "small.dwg"));
    blocks.extend(block("C", "big.dwg"));
    let mut entities = vec![];
    for name in ["A", "B", "C"] {
        entities.extend([(0, "INSERT"), (8, "0"), (2, name), (10, "0"), (20, "0")]);
    }
    let path = dir.write("host.dxf", &dxf(&blocks, &entities));
    let bytes = std::fs::read(&path).unwrap();
    let o = vectorcraft_cad::ImportOptions::default();
    let (_, held, _) = dxfimport::import_drawing_held_within(Source::Borrowed(&bytes), &o, Some(&path), usize::MAX).unwrap();
    let sizes: Vec<usize> = held.iter().map(vectorcraft_cad::dwg::Held::dxf_len).collect();
    let (big_len, small_len) = (sizes.iter().copied().max().unwrap(), sizes.iter().copied().min().unwrap());
    assert!(big_len > small_len, "{sizes:?}");
    let (_, held, _) = dxfimport::import_drawing_held_within(Source::Borrowed(&bytes), &o, Some(&path), big_len + small_len).unwrap();
    let kept: Vec<usize> = held.iter().map(vectorcraft_cad::dwg::Held::dxf_len).collect();
    assert!(kept.contains(&big_len) && kept.contains(&small_len), "both drawings fit when the shared one is charged once: {kept:?}");
}

#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
#[test]
fn conversions_past_the_budget_are_held_one_at_a_time() {
    vectorcraft_cad::dwg::allow_in_process();
    let big = dxf(
        &[],
        &[(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0"), (0, "LINE"), (8, "0"), (10, "0"), (20, "5"), (11, "10"), (21, "5")],
    );
    let (a_dwg, b_dwg) = (craft_dwg::dxf_to_dwg_as(&big, "AC1018").unwrap(), craft_dwg::dxf_to_dwg_as(&plan(), "AC1018").unwrap());
    let a = vectorcraft_cad::dwg::hold(&a_dwg).unwrap();
    let b = vectorcraft_cad::dwg::hold(&b_dwg).unwrap();
    assert!(!a.same(&b));
    let reading = |held: &dxfimport::HeldConversions, h: &vectorcraft_cad::dwg::Held| held.reading.as_ref().is_some_and(|(_, r)| r.same(h));
    let key = |dwg: &[u8]| dxfimport::bytes_key(Source::Borrowed(dwg)).unwrap();
    let mut held = dxfimport::HeldConversions::default();
    held.add(key(&a_dwg), a.clone(), 0);
    assert!(reading(&held, &a));
    held.found(Some(key(&a_dwg)));
    assert!(reading(&held, &a), "the same drawing found again reuses its conversion");
    held.found(Some(key(&b_dwg)));
    assert!(held.reading.is_none(), "the conversion past the budget is let go before another drawing is converted");
    held.add(key(&b_dwg), b.clone(), 0);
    assert!(reading(&held, &b));
    assert!(held.kept.is_empty());
    // A drawing already kept needs no conversion, so the one past the budget stays held.
    let c_dwg = craft_dwg::dxf_to_dwg_as(&dxf(&[], &[(0, "POINT"), (8, "0"), (10, "1"), (20, "1")]), "AC1018").unwrap();
    let c = vectorcraft_cad::dwg::hold(&c_dwg).unwrap();
    assert!(!c.same(&b));
    held.add(key(&c_dwg), c, usize::MAX);
    held.found(Some(key(&c_dwg)));
    assert!(reading(&held, &b), "finding a kept drawing let the conversion past the budget go");
}

/// A referenced file on disk longer than one step compares as its bytes do, up to the last one.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_reference_on_disk_is_compared_with_the_bytes_kept() {
    let dir = Folder::new("compared");
    let step = dxfimport::COMPARE_STEP;
    let bytes: Vec<u8> = (0..step + 5).map(|i| (i % 251) as u8).collect();
    let path = dir.write("plan.dxf", &bytes);
    let file = vectorcraft_doc::source::OpenFile::open(std::path::Path::new(&path)).unwrap();
    let on_disk = Source::File(&file);
    assert!(dxfimport::holds(on_disk, &bytes));
    assert_eq!(dxfimport::bytes_key(on_disk), dxfimport::bytes_key(Source::Borrowed(&bytes)));
    let mut other = bytes.clone();
    *other.last_mut().unwrap() ^= 1;
    assert!(!dxfimport::holds(on_disk, &other));
    assert!(!dxfimport::holds(on_disk, &bytes[..step]));
    assert_ne!(dxfimport::bytes_key(on_disk), dxfimport::bytes_key(Source::Borrowed(&other)));
}

#[test]
fn xref_paths_spelled_with_dot_segments_name_one_file() {
    // A drive-qualified path on Windows is absolute, so it reaches the comparison as given.
    let root = if cfg!(windows) { "C:/tmp" } else { "/tmp" };
    let pair = |other: &str| json!({"xrefPaths": {"Plan": format!("{root}/plan.dxf"), "PLAN": format!("{root}/{other}")}});
    assert!(dxfimport::options("document.open", Some(&pair("./plan.dxf"))).is_ok(), "two spellings of one file were taken as different files");
    assert!(dxfimport::options("document.open", Some(&pair("/plan.dxf"))).is_ok(), "a repeated separator was taken as another file");
    assert!(dxfimport::options("document.open", Some(&pair("x/../plan.dxf"))).is_err(), "a path through another folder was taken as the same file");
    assert!(dxfimport::options("document.open", Some(&pair("plan.dxf/"))).is_err(), "a path naming a folder was taken as the file");
    let share = json!({"xrefPaths": {"Plan": "//server/share/plan.dxf", "PLAN": "//server/./share/plan.dxf"}});
    assert!(dxfimport::options("document.open", Some(&share)).is_err(), "the share of a network path was tidied");
    if cfg!(windows) {
        let verbatim = json!({"xrefPaths": {"Plan": r"\\?\C:\tmp\plan.dxf", "PLAN": r"\\?\C:\tmp\.\plan.dxf"}});
        assert!(dxfimport::options("document.open", Some(&verbatim)).is_err(), "a verbatim path was compared as tidied");
        let unc = json!({"xrefPaths": {"Plan": "//?/UNC/server/share/plan.dxf", "PLAN": "//?/UNC/server/./share/plan.dxf"}});
        assert!(dxfimport::options("document.open", Some(&unc)).is_err(), "a verbatim network path was compared as tidied");
        let share = json!({"xrefPaths": {"Plan": r"\\server\share\plan.dxf", "PLAN": r"\\server\.\share\plan.dxf"}});
        assert!(dxfimport::options("document.open", Some(&share)).is_err(), "a network share named `.` was dropped");
    }
}

#[test]
fn xref_paths_may_not_give_one_reference_two_files() {
    // Reference names match whatever their case, so `Plan` and `PLAN` name the same reference.
    let e = dxfimport::options("document.open", Some(&json!({"xrefPaths": {"Plan": "/a.dxf", "PLAN": "/b.dxf"}})));
    assert!(e.is_err(), "two files for one reference were taken");
    let o = dxfimport::options("document.open", Some(&json!({"xrefPaths": {"Plan": "/a.dxf", "PLAN": "/a.dxf"}}))).unwrap();
    assert_eq!(o.xref_paths.len(), 2);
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
    let len = bytes.len() as u64;
    assert!(matches!(dxfimport::read_xref(&given, None, len), vectorcraft_cad::XrefFile::NotFound));
    let read = dxfimport::read_given_xref(&given, len);
    // It is opened to be read in parts.
    let vectorcraft_cad::XrefFile::Read { path, file: file @ vectorcraft_cad::XrefData::Disk(_) } = read else { panic!("{read:?}") };
    assert_eq!(path, given);
    assert!(dxfimport::holds(file.source(), &bytes));
    assert!(matches!(dxfimport::read_given_xref(&given, len - 1), vectorcraft_cad::XrefFile::TooLarge { path } if path == given));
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
