//! OK in the import options of a placed file, when the file's path leads to another file than the one
//! the dialog read: a request confined to read roots places the bytes only of a file inside them.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_testkit::TempDir;
use vectorcraft_testkit::pdf::{PdfPage, pdf};

use super::text_import::test_support as host;
use super::{dxf_import, import_pdf, psd_import};
use crate::VectorcraftApp;

/// The folders `in/a`, `in/b` and `outside`, and `in/linked`, a link to one of them.
struct Folders {
    dir: TempDir,
    /// The read root `in`.
    roots: Arc<AutomationRoots>,
}

impl Folders {
    /// The folders, each with the file `name` holding `bytes`.
    fn new(name: &str, bytes: &[u8]) -> Self {
        let dir = TempDir::new("import-moved-path");
        for folder in ["in/a", "in/b", "outside"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join(name), bytes).unwrap();
        }
        let roots = AutomationRoots::new(&[&dir.join("in")], &[]).unwrap().unwrap();
        Self { dir, roots }
    }

    fn link(&self) -> PathBuf {
        self.dir.join("in").join("linked")
    }

    /// Makes `in/linked` lead to `folder`.
    fn lead_to(&self, folder: &str) {
        lead(&self.link(), &self.dir.join(folder));
    }

    /// The path of the file `name` through the link.
    fn linked(&self, name: &str) -> String {
        self.link().join(name).to_string_lossy().into_owned()
    }
}

/// Makes `link` a link to `target`, in place of the link there.
fn lead(link: &Path, target: &Path) {
    let _ = std::fs::remove_file(link);
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// An app with an empty document that reads files from disk.
fn app() -> VectorcraftApp {
    let mut app = host::app();
    app.services.read = Some(Box::new(|path: &str| std::fs::read(path).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app
}

/// Whether a file was placed in the document of [`app`]: what is placed is selected.
fn placed(app: &VectorcraftApp) -> bool {
    !app.session.doc().unwrap().selection.objects.is_empty()
}

fn two_pages(password: Option<&str>) -> Vec<u8> {
    let page = |width: f64| PdfPage::new(width, 100.0, "0 g 0 0 10 10 re f");
    pdf(&[page(100.0), page(200.0)], password)
}

/// A request's OK is refused when the dialog read a file outside the read root, also once the path leads
/// inside it. It places a file read inside the root whose path leads to another one inside it. A person's
/// OK places either file.
#[test]
fn a_confined_ok_places_only_a_file_read_inside_the_root() {
    let files = [
        (import_pdf::KIND, "a.pdf", two_pages(None)),
        (dxf_import::KIND, "a.dxf", dxf_import::tests::drawing()),
        (psd_import::KIND, "a.psd", psd_import::tests::layered()),
    ];
    for (kind, name, bytes) in files {
        let folders = Folders::new(name, &bytes);
        for (read_from, by_request, places) in [("outside", true, false), ("in/a", true, true), ("outside", false, true)] {
            let case = format!("{kind}: read from {read_from}, by a request: {by_request}");
            folders.lead_to(read_from);
            let mut app = app();
            crate::place::run_for_user(&mut app, &json!({"path": folders.linked(name), "link": false})).unwrap();
            assert!(host::is_open(&app, kind), "{case}");
            folders.lead_to("in/b");
            let r = if by_request { confine(Some(&folders.roots), || host::confirm(&mut app, kind)) } else { host::confirm(&mut app, kind) };
            assert_eq!(placed(&app), places, "{case}");
            assert_eq!(host::is_open(&app, kind), !places, "{case}");
            match r {
                Ok(()) => assert!(places, "{case}"),
                Err(e) => {
                    assert!(e.contains("outside the read root") && e.contains(name), "{case}: {e}");
                    assert!(!e.contains("outside/"), "{case}: the folder the file was in is not named: {e}");
                }
            }
        }
    }
}

/// A locked PDF whose `path` was set to a file outside the read root, and that a person unlocked, is
/// refused to a request once the path leads inside it.
#[test]
fn a_confined_ok_places_no_page_of_a_pdf_unlocked_outside_the_root() {
    let folders = Folders::new("a.pdf", &two_pages(Some("pw")));
    folders.lead_to("outside");
    let mut app = app();
    let first = folders.dir.join("in").join("a").join("a.pdf").to_string_lossy().into_owned();
    crate::place::run_for_user(&mut app, &json!({"path": first, "link": false})).unwrap();
    host::set(&app, import_pdf::KIND, "path", json!(folders.linked("a.pdf")));
    host::set(&app, import_pdf::KIND, "password", json!("pw"));
    let _ = host::confirm(&mut app, import_pdf::KIND);
    assert_eq!(host::fields(&app, import_pdf::KIND)["__locked"], json!(false), "the pages show");
    folders.lead_to("in/b");
    let e = confine(Some(&folders.roots), || host::confirm(&mut app, import_pdf::KIND)).unwrap_err();
    assert!(e.contains("outside the read root"), "{e}");
    assert!(!placed(&app));
}

/// When the path leads to another file by the end of the read, the file the bytes came from isn't known:
/// a request's OK is refused, and a person's OK places them.
#[test]
fn a_confined_ok_is_refused_when_the_path_moved_during_the_read() {
    let folders = Folders::new("a.psd", &psd_import::tests::layered());
    for (by_request, places) in [(true, false), (false, true)] {
        folders.lead_to("in/a");
        let mut app = app();
        let (link, target) = (folders.link(), folders.dir.join("in/b"));
        app.services.read = Some(Box::new(move |path: &str| {
            let bytes = std::fs::read(path).map_err(|e| e.to_string());
            lead(&link, &target);
            bytes
        }));
        crate::place::run_for_user(&mut app, &json!({"path": folders.linked("a.psd"), "link": false})).unwrap();
        assert!(host::is_open(&app, psd_import::KIND));
        let ok = |app: &mut VectorcraftApp| host::confirm(app, psd_import::KIND);
        let r = if by_request { confine(Some(&folders.roots), || ok(&mut app)) } else { ok(&mut app) };
        assert_eq!(placed(&app), places, "by a request: {by_request}: {r:?}");
        assert_eq!(host::is_open(&app, psd_import::KIND), !places, "by a request: {by_request}");
        match r {
            Ok(()) => assert!(places),
            Err(e) => assert!(e.contains("did not give the real path"), "{e}"),
        }
    }
}
