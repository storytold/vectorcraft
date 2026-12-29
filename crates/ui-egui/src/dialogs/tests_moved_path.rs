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
    app.services.open_reader = Some(Box::new(crate::testing::open_file));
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

/// A request that sets `path` to the path already shown limits a person's OK to its read root: a file read
/// outside the root is refused, and one read inside it is placed.
#[test]
fn a_request_that_sets_the_same_path_limits_the_ok_to_its_root() {
    for (read_from, places) in [("outside", false), ("in/a", true)] {
        let folders = Folders::new("a.pdf", &two_pages(None));
        folders.lead_to(read_from);
        let mut app = app();
        let path = folders.linked("a.pdf");
        crate::place::run_for_user(&mut app, &json!({"path": path, "link": false})).unwrap();
        folders.lead_to("in/b");
        confine(Some(&folders.roots), || host::set(&app, import_pdf::KIND, "path", json!(path)));
        let r = host::confirm(&mut app, import_pdf::KIND);
        assert_eq!((placed(&app), r.is_ok()), (places, places), "read from {read_from}: {r:?}");
    }
}

/// The bytes count as those of the file that was opened, also when the path leads to another file only while
/// that file is opened. Read by the path alone, the file they came from isn't known. A request's OK is refused
/// for a file opened outside the read root and for an unknown one, and a person's OK places the bytes.
///
/// Linux, Android and Apple systems name the open file itself. Other Unix systems, such as FreeBSD, look its path
/// up again, so there a file whose path leads elsewhere by then is an unknown one.
#[test]
fn a_confined_ok_goes_by_the_file_that_was_opened() {
    let folders = Folders::new("a.psd", &psd_import::tests::layered());
    let (outside, unknown) = (Some("outside the read root"), Some("did not give the real path"));
    let names_open_files = cfg!(any(target_os = "linux", target_os = "android", target_vendor = "apple"));
    let moved_on = |refusal| if names_open_files { refusal } else { unknown };
    // The folder the file is opened in, whether the path still leads there when the open file is named, and why a
    // request's OK is refused.
    let cases = [
        (Some("in/b"), true, None),
        (Some("in/b"), false, moved_on(None)),
        (Some("outside"), true, outside),
        (Some("outside"), false, moved_on(outside)),
        (None, false, unknown),
    ];
    for (opens, still_leads, refusal) in cases {
        for by_request in [true, false] {
            let case = format!("opens in {opens:?}, the path still leads there: {still_leads}, by a request: {by_request}");
            folders.lead_to("in/a");
            let mut app = app();
            let (link, before) = (folders.link(), folders.dir.join("in/a"));
            app.services.open_reader = opens.map(|folder| -> crate::services::OpenReaderFn {
                let during = folders.dir.join(folder);
                Box::new(move |path: &str| {
                    lead(&link, &during);
                    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
                    if still_leads {
                        let opened = crate::OpenedFile::new(file, path);
                        lead(&link, &before);
                        return Ok(opened);
                    }
                    lead(&link, &before);
                    Ok(crate::OpenedFile::new(file, path))
                })
            });
            crate::place::run_for_user(&mut app, &json!({"path": folders.linked("a.psd"), "link": false})).unwrap();
            assert!(host::is_open(&app, psd_import::KIND), "{case}");
            let ok = |app: &mut VectorcraftApp| host::confirm(app, psd_import::KIND);
            let r = if by_request { confine(Some(&folders.roots), || ok(&mut app)) } else { ok(&mut app) };
            let refused = refusal.filter(|_| by_request);
            assert_eq!(placed(&app), refused.is_none(), "{case}: {r:?}");
            assert_eq!(host::is_open(&app, psd_import::KIND), refused.is_some(), "{case}");
            match (r, refused) {
                (Ok(()), None) => {}
                (Err(e), Some(reason)) => assert!(e.contains(reason), "{case}: {e}"),
                (r, _) => panic!("{case}: {r:?}"),
            }
        }
    }
}
