//! Missing linked files looked for in a folder on threads of their own (`links.findFiles`), the
//! files found ranked by the size and hash saved with each link, and `links.relink {copy}`, which
//! puts the file in the document's folder without replacing a file there.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::Session;
use crate::cmd::findfiles::{self, Limits, Rules, Visitor};
use crate::cmd::linkfiles::{self, LinkFiles, LinkSearch, Sought};
use crate::tests_links::{RED, png};

include!("support/linkfiles.rs");

/// Reads every file, and waits on reading one until its channel sends or closes.
struct Blocked(Mutex<mpsc::Receiver<()>>);

impl Visitor for Blocked {
    fn wants(&self, _: &str) -> bool {
        true
    }
    fn items(&self, _: &Path) -> Vec<usize> {
        let _ = self.0.lock().unwrap().recv();
        vec![]
    }
}

#[test]
fn stop_ends_only_the_search_it_names() {
    let (_dir, root) = folder("stop");
    std::fs::write(root.join("a.png"), b"png").unwrap();
    let mut s = session_for(&root);
    let (tx, rx) = mpsc::channel();
    let search = findfiles::start(root.clone(), s.search_rules.clone(), Limits::default(), 1, 2, Arc::new(Blocked(Mutex::new(rx)))).unwrap();
    let links = vec![Sought { name: "a.png".into(), path: "/gone/a.png".into(), ids: vec![], size: None, hash: None }];
    let files = Arc::new(LinkFiles::new(links, Arc::default()));
    s.link_search = Some(LinkSearch { id: 7, folder: root.to_string_lossy().into_owned(), doc: None, files, search });
    let until = Instant::now() + WAIT;
    while s.execute("links.findFiles", &json!({})).unwrap()["searched"]["read"] != 1 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
    linkfiles::stop(&mut s, 8);
    assert_eq!(s.execute("links.findFiles", &json!({})).unwrap()["state"], "searching");
    linkfiles::stop(&mut s, 7);
    let r = s.execute("links.findFiles", &json!({})).unwrap();
    assert_eq!((r["state"].as_str(), r["stopped"].as_str(), r["id"].as_u64()), (Some("stopped"), Some("stop"), Some(7)));
    drop(tx);
}

/// An SVG's linked files are read on the importer's own thread (it needs a deep stack): the roots
/// in force on the thread that opens the SVG hold there too.
#[test]
fn an_svg_reads_its_links_within_the_read_root() {
    let (_dir, root) = folder("svg-roots");
    for dir in ["in", "out"] {
        write(&root.join(dir).join("dot.png"), &png(4, 4, RED));
    }
    // What came of an SVG linking to the picture in `dir`: the pictures read, and the warnings.
    let import = |dir: &str| {
        let href = root.join(dir).join("dot.png").to_string_lossy().replace('\\', "/");
        let svg =
            format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><image width=\"4\" height=\"4\" href=\"{href}\"/></svg>");
        let (doc, warnings) = crate::cmd::fileio::import_svg(&svg, None).unwrap();
        (doc.images.len(), warnings)
    };
    let (inside, outside) = (import("in"), import("out"));
    assert_eq!(inside, outside, "both are read with no roots in force");
    let roots = crate::file_access::AutomationRoots::new(&[&root.join("in")], &[]).unwrap();
    crate::file_access::confine(roots.as_ref(), || {
        assert_eq!(import("in"), inside, "inside the read root: read as before");
        assert_ne!(import("out"), outside, "outside the read root: not read");
    });
}
