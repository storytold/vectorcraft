//! Missing fonts: listed (`text.missingFonts`), their files found in a folder on threads of their
//! own (`text.findFontFiles`), and copied into a folder without replacing a file there. These tests
//! never set VectorCraft's Fonts folder and never add a font to the process's font database:
//! `tests/font_folder.rs` does both, in a process of its own.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vectorcraft_text::FontMatch;

use crate::Session;
use crate::cmd::findfiles::{self, Limits, Rules, Visitor};
use crate::cmd::fontfiles::{self, FontSearch, MAX_FONT_FILE, Sought, copy_into};

include!("support/fontfiles.rs");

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
    std::fs::write(root.join("a.ttf"), b"font").unwrap();
    let mut s = session_for(&root);
    let (tx, rx) = mpsc::channel();
    let search = findfiles::start(root.clone(), s.search_rules.clone(), Limits::default(), 1, 1, Arc::new(Blocked(Mutex::new(rx)))).unwrap();
    let fonts = vec![Sought { family: "A".into(), style: "Regular".into(), status: FontMatch::Missing }];
    s.font_search = Some(FontSearch { id: 7, folder: root.to_string_lossy().into_owned(), fonts, search });
    let until = Instant::now() + WAIT;
    while s.execute("text.findFontFiles", &json!({})).unwrap()["searched"]["fontFiles"] != 1 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
    fontfiles::stop(&mut s, 8);
    assert_eq!(s.execute("text.findFontFiles", &json!({})).unwrap()["state"], "searching");
    fontfiles::stop(&mut s, 7);
    let r = s.execute("text.findFontFiles", &json!({})).unwrap();
    assert_eq!((r["state"].as_str(), r["stopped"].as_str(), r["id"].as_u64()), (Some("stopped"), Some("stop"), Some(7)));
    drop(tx);
}

#[test]
fn copying_never_replaces_a_file() {
    let (_dir, root) = folder("copy");
    let (src, dest) = (root.join("src"), root.join("dest"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(src.join("a.otf"), b"new font").unwrap();
    std::fs::write(dest.join("a.otf"), b"keep").unwrap();
    let r = copy_into(&[src.join("a.otf")], &dest);
    assert_eq!(r.copied, [(src.join("a.otf"), dest.join("a 2.otf"))]);
    assert_eq!((std::fs::read(dest.join("a.otf")).unwrap(), std::fs::read(dest.join("a 2.otf")).unwrap()), (b"keep".to_vec(), b"new font".to_vec()));
    // The same file again: kept, not copied a third time.
    let r = copy_into(&[src.join("a.otf")], &dest);
    assert_eq!((r.copied.len(), r.kept.clone()), (0, vec![(src.join("a.otf"), dest.join("a 2.otf"))]));
    assert!(!dest.join("a 3.otf").exists());
    // A link of that name, even one to nothing, is neither replaced nor written through.
    #[cfg(unix)]
    {
        std::fs::write(src.join("b.otf"), b"b").unwrap();
        std::os::unix::fs::symlink(root.join("nothing.otf"), dest.join("b.otf")).unwrap();
        let r = copy_into(&[src.join("b.otf")], &dest);
        assert_eq!(r.copied, [(src.join("b.otf"), dest.join("b 2.otf"))]);
        assert!(!root.join("nothing.otf").exists());
    }
    // A name taken in another case: on a file system that ignores case, the copy gets a number.
    std::fs::write(dest.join("C.OTF"), b"other").unwrap();
    std::fs::write(src.join("c.otf"), b"c").unwrap();
    let ignores_case = dest.join("c.otf").exists();
    let r = copy_into(&[src.join("c.otf")], &dest);
    let to = dest.join(if ignores_case { "c 2.otf" } else { "c.otf" });
    assert_eq!((r.copied, std::fs::read(dest.join("C.OTF")).unwrap()), (vec![(src.join("c.otf"), to)], b"other".to_vec()));
    // Every numbered name taken.
    std::fs::write(src.join("d.otf"), b"d").unwrap();
    std::fs::write(dest.join("d.otf"), b"other").unwrap();
    for n in 2..=99 {
        std::fs::write(dest.join(format!("d {n}.otf")), b"other").unwrap();
    }
    let r = copy_into(&[src.join("d.otf")], &dest);
    assert_eq!(r.skipped, [(src.join("d.otf"), "every numbered name for it is taken in the Fonts folder".to_string())]);
    // Too large (a sparse file), a folder, and a file that isn't there.
    let huge = std::fs::File::create(src.join("huge.otf")).unwrap();
    huge.set_len(MAX_FONT_FILE + 1).unwrap();
    std::fs::create_dir_all(src.join("folder.otf")).unwrap();
    let r = copy_into(&[src.join("huge.otf"), src.join("folder.otf"), src.join("none.otf")], &dest);
    let reasons: Vec<&str> = r.skipped.iter().map(|(_, why)| why.as_str()).collect();
    assert_eq!(reasons[..2], ["larger than 256 MB", "not a file"]);
    assert!(r.copied.is_empty() && reasons.len() == 3, "{r:?}");
    assert!(!dest.join("huge.otf").exists() && !dest.join("folder.otf").exists());
}

/// The Fonts folder is made at its own path, also when that is not valid UTF-8, and the fonts are copied there.
#[cfg(target_os = "linux")]
#[test]
fn a_fonts_folder_whose_name_is_not_text_is_made() {
    use std::os::unix::ffi::OsStrExt as _;
    let (_dir, root) = folder("not-text");
    let file = root.join("a.otf");
    std::fs::write(&file, b"font").unwrap();
    let fonts = root.join(std::ffi::OsStr::from_bytes(b"Fonts-\xff"));
    let r = fontfiles::copy_into_own(std::slice::from_ref(&file), &fonts).unwrap();
    assert_eq!((r.copied, r.skipped), (vec![(file, fonts.join("a.otf"))], vec![]));
    assert_eq!(std::fs::read(fonts.join("a.otf")).unwrap(), b"font");
}

/// With read roots, a path inside them is shown whole, also when a name in it is not valid Unicode, and a path
/// outside them is shown as its file name.
#[cfg(any(target_os = "linux", windows))]
#[test]
fn a_path_inside_the_read_roots_is_shown_whole() {
    use std::ffi::OsString;
    let (_dir, root) = folder("shown");
    let (inside, outside) = (root.join("in"), root.join("out"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    #[cfg(unix)]
    let not_text: OsString = std::os::unix::ffi::OsStringExt::from_vec(b"Fonts-\xff".to_vec());
    #[cfg(windows)]
    let not_text: OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
    let roots = crate::file_access::AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    let text = |path: &Path| path.to_string_lossy().into_owned();
    for name in [OsString::from("Fonts"), not_text] {
        let paths = [inside.join(&name), outside.join(&name)];
        let shown = crate::file_access::confine(roots.as_ref(), || paths.each_ref().map(|path| fontfiles::shown(path)));
        assert_eq!(shown, [text(&paths[0]), text(Path::new(&name))]);
    }
}

/// A copy asks the write guard for its own path, as each other write does.
#[test]
fn a_write_guard_keeps_a_font_out_of_the_folder() {
    let (_dir, root) = folder("guarded");
    let (src, dest) = (root.join("src"), root.join("dest"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    for name in ["a.otf", "b.otf"] {
        std::fs::write(src.join(name), name).unwrap();
    }
    let refused = dest.join("a.otf");
    let guard = std::rc::Rc::new(move |path: &Path| if path == refused { Err("this file stays out".to_owned()) } else { Ok(()) });
    let r = crate::file_access::with_write_guard(guard, || copy_into(&[src.join("a.otf"), src.join("b.otf")], &dest));
    assert_eq!(r.skipped, [(src.join("a.otf"), "this file stays out".to_string())]);
    assert_eq!(r.copied, [(src.join("b.otf"), dest.join("b.otf"))]);
    assert!(!dest.join("a.otf").exists());
}

#[test]
fn only_font_files_are_copied() {
    let (_dir, root) = folder("allowed");
    let (src, dest) = (root.join("src"), root.join("dest"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    let names = ["notes.txt", "Script", "web.WOFF2", "font.woff"];
    for name in names {
        std::fs::write(src.join(name), name).unwrap();
    }
    let r = copy_into(&names.map(|n| src.join(n)), &dest);
    let copied: Vec<PathBuf> = r.copied.iter().map(|(from, _)| from.clone()).collect();
    assert_eq!(copied, [src.join("web.WOFF2"), src.join("font.woff")]);
    let not_a_font = |n: &str| (src.join(n), "not a font file".to_string());
    assert_eq!(r.skipped, [not_a_font("notes.txt"), not_a_font("Script")]);
    assert!(!dest.join("notes.txt").exists() && !dest.join("Script").exists());
}

/// A search reads no font file larger than Add Fonts copies, and finds a smaller copy of the font.
#[test]
fn a_search_skips_font_files_too_large_to_add() {
    let (_dir, root) = folder("too-large");
    let (big, small) = (root.join("big").join("Sizeme.otf"), root.join("small").join("Sizeme.otf"));
    let font = vectorcraft_testkit::fonts::renamed("Sizeme Sans 3");
    for path in [&big, &small] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &font).unwrap();
    }
    // One byte past the limit, without writing it: the file system leaves the rest unallocated.
    std::fs::File::options().write(true).open(&big).unwrap().set_len(MAX_FONT_FILE + 1).unwrap();
    let mut s = session_for(&root);
    // A font no file has keeps the search going through every folder.
    s.execute("text.findFontFiles", &json!({"folder": root, "fonts": [{"family": "Sizeme Sans 3"}, {"family": "No Such Sans"}]})).unwrap();
    let r = finished(&mut s);
    assert_eq!(r["fonts"][0]["files"], json!([small]), "{r}");
}

/// The folder `in/pick` with a font file, the folder `out` with another of the same name, and the
/// step that puts a link to `out` in the place of `in/pick`; with the read root `in`.
#[cfg(unix)]
fn swappable(root: &Path) -> (PathBuf, Arc<crate::file_access::AutomationRoots>, impl FnOnce() + 'static) {
    let (inside, pick, outside) = (root.join("in"), root.join("in/pick"), root.join("out"));
    for (dir, family) in [(&pick, "Inside Sans 3"), (&outside, "Outside Sans3")] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("Font.otf"), vectorcraft_testkit::fonts::renamed(family)).unwrap();
    }
    let roots = crate::file_access::AutomationRoots::new(&[&inside], &[]).unwrap().unwrap();
    let file = pick.join("Font.otf");
    let swap = move || {
        std::fs::rename(&pick, inside.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, &pick).unwrap();
    };
    (file, roots, swap)
}

/// A folder swapped for a link to one outside the read roots after a file's path was checked: the
/// file the link leads to is skipped, not copied.
#[cfg(unix)]
#[test]
fn a_file_outside_the_read_roots_is_not_copied_when_its_folder_becomes_a_link() {
    let (_dir, root) = folder("swap-copy");
    let (file, roots, swap) = swappable(&root);
    let dest = root.join("dest");
    std::fs::create_dir_all(&dest).unwrap();
    crate::cmd::openfont::tests::before_next_open(swap);
    let r = crate::file_access::confine(Some(&roots), || copy_into(std::slice::from_ref(&file), &dest));
    assert_eq!(r.skipped, [(file, crate::cmd::openfont::OUTSIDE.to_string())]);
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
}

/// The same swap during a search: a walker thread, which has no scope of its own, reads the file in
/// the scope the search was started in, and doesn't look at the one outside.
#[cfg(unix)]
#[test]
fn a_file_outside_the_read_roots_is_not_searched_when_its_folder_becomes_a_link() {
    let (_dir, root) = folder("swap-search");
    let (file, roots, swap) = swappable(&root);
    let wanted = ["Inside Sans 3", "Outside Sans3"].map(|family| vectorcraft_text::WantedFont {
        family: family.into(),
        style: "Regular".into(),
        installed: None,
    });
    let files = crate::file_access::confine(Some(&roots), || fontfiles::FontFiles::new(&wanted));
    assert_eq!(files.items(&file), [0]);
    crate::cmd::openfont::tests::before_next_open(swap);
    assert!(files.items(&file).is_empty());
}

/// A link or a named pipe put in a font file's place after its path was checked is skipped, and
/// the pipe, which nothing writes to, doesn't hold the copy up.
#[cfg(unix)]
#[test]
fn a_link_or_a_pipe_in_a_font_files_place_is_not_copied() {
    let (_dir, root) = folder("swap-file");
    let (src, dest) = (root.join("src"), root.join("dest"));
    for dir in [&src, &dest] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let other = root.join("Other.otf");
    std::fs::write(&other, b"another file").unwrap();
    for pipe in [false, true] {
        let file = src.join("Font.otf");
        let _ = std::fs::remove_file(&file);
        std::fs::write(&file, b"a font file").unwrap();
        let (path, other) = (file.clone(), other.clone());
        crate::cmd::openfont::tests::before_next_open(move || {
            std::fs::remove_file(&path).unwrap();
            if pipe {
                assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
            } else {
                std::os::unix::fs::symlink(&other, &path).unwrap();
            }
        });
        assert_eq!(copy_into(std::slice::from_ref(&file), &dest).skipped, [(file, fontfiles::NOT_A_FILE.to_string())]);
    }
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
}

/// A suitcase font: a file without an extension or with `.suit`, empty but for the fonts in its
/// resource fork, which only macOS keeps. A search finds it, and Add Fonts copies it with its fork.
#[cfg(target_os = "macos")]
// test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
#[test]
fn suitcase_fonts_are_found_and_copied_with_their_fork() {
    use vectorcraft_testkit::fonts::{renamed, suitcase_fork};
    let (_dir, root) = folder("suitcase");
    let (src, dest) = (root.join("src"), root.join("dest"));
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    let suitcase = |path: &Path, family: &str| {
        let fork = suitcase_fork(&[renamed(family)]);
        std::fs::write(path, b"").unwrap();
        std::fs::write(path.join("..namedfork/rsrc"), &fork).unwrap();
        fork
    };
    let found = src.join("sub/Suitme");
    let fork = suitcase(&found, "Suitme Sans 3");
    // A file without an extension that isn't a suitcase is checked and left out.
    std::fs::write(src.join("README"), b"text").unwrap();
    let mut s = session_for(&root);
    s.execute("text.findFontFiles", &json!({"folder": src, "fonts": [{"family": "Suitme Sans 3"}]})).unwrap();
    let r = finished(&mut s);
    assert_eq!(r["fonts"][0]["files"], json!([found]), "{r}");
    // A suitcase with the `.suit` extension is found too, and a `.suit` file that isn't one is left out.
    let suit = src.join("Suited.SUIT");
    suitcase(&suit, "Suited Sans 3");
    std::fs::write(src.join("Plain.suit"), b"text").unwrap();
    // A font no file has keeps the search going through every folder.
    s.execute("text.findFontFiles", &json!({"folder": src, "fonts": [{"family": "Suited Sans 3"}, {"family": "No Such Sans"}]})).unwrap();
    let r = finished(&mut s);
    assert_eq!((r["fonts"][0]["files"].clone(), r["searched"]["fontFiles"].as_u64()), (json!([suit]), Some(2)), "{r}");
    let r = copy_into(std::slice::from_ref(&found), &dest);
    assert_eq!(r.copied, [(found.clone(), dest.join("Suitme"))]);
    assert!(vectorcraft_text::is_suitcase(&dest.join("Suitme")));
    assert_eq!(std::fs::read(dest.join("Suitme/..namedfork/rsrc")).unwrap(), fork);
    // The same suitcase again is kept; another of that name gets a number.
    assert_eq!(copy_into(std::slice::from_ref(&found), &dest).kept, [(found.clone(), dest.join("Suitme"))]);
    let other = src.join("Suitme");
    suitcase(&other, "Other Sans 33");
    assert_eq!(copy_into(std::slice::from_ref(&other), &dest).copied, [(other.clone(), dest.join("Suitme 2"))]);
    // A suitcase named like a font file keeps its fork too.
    let named = src.join("Suitext.ttf");
    let named_fork = suitcase(&named, "Suitext Sans3");
    assert_eq!(copy_into(std::slice::from_ref(&named), &dest).copied, [(named.clone(), dest.join("Suitext.ttf"))]);
    assert_eq!(std::fs::read(dest.join("Suitext.ttf/..namedfork/rsrc")).unwrap(), named_fork);
    // The font scan reads the copies.
    let db = vectorcraft_text::FontDb::with_font_dirs(vec![dest.clone()]);
    assert_eq!((db.styles("Suitme Sans 3"), db.styles("Other Sans 33")), (vec!["Regular".to_string()], vec!["Regular".to_string()]));
}
