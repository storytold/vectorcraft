//! Language packs (`proof.packs`, `proof.installPack`, `proof.removePack`, #4936): an installed pack
//! spell-checks its language in the documents, an install needs downloads on, and a pack installed
//! in the background reaches the documents once it ends.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};

use crate::packs::{self, Backend, Cancel, Pack};
use crate::*;

/// Tests that set the process-wide packs backend take turns.
fn packs_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Puts the process back to no packs and no background installs when dropped, also when the test
/// panicked: the jobs still running are cancelled and waited for, so none outlives its test. Then
/// it deletes the test's folder. Jobs that still run after two minutes fail the test.
struct Reset(PathBuf);

impl Drop for Reset {
    fn drop(&mut self) {
        let start = std::time::Instant::now();
        while packs::busy() && start.elapsed().as_secs() < 120 {
            for (locale, _, _) in packs::status().installing {
                packs::cancel(&locale);
            }
            packs::cancel("");
            std::thread::yield_now();
        }
        let stuck = packs::busy();
        packs::run_in_background(false);
        packs::set_backend(None);
        let _ = std::fs::remove_dir_all(&self.0);
        // A second panic would end every test of the process.
        if !std::thread::panicking() {
            assert!(!stuck, "waited two minutes for the canceled installs to end");
        }
    }
}

/// A new folder for one test.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-packs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Writes a small Dutch pack into `packs/nl`, laid out as the font store unpacks one.
fn write_dutch_pack(packs: &Path) {
    let dir = packs.join("nl");
    std::fs::create_dir_all(dir.join("LICENCES")).unwrap();
    std::fs::write(dir.join("pack.toml"), "locale = \"nl\"\nname = \"Nederlands (test)\"\nlicence = \"MIT\"\n").unwrap();
    std::fs::write(dir.join("LICENCES").join("COPYING"), "Test licence text.").unwrap();
    std::fs::write(dir.join("spelling.aff"), "SET UTF-8\nTRY esianrtolducgmphbykfvwjzxq\n").unwrap();
    std::fs::write(dir.join("spelling.dic"), "5\nhet\nhuis\nen\nde\nfiets\n").unwrap();
}

/// Writes a small Swedish pack with patterns into `packs/sv`. Its words are made up: VectorCraft has
/// no break points of its own in Swedish, so any it uses come from the pack.
fn write_swedish_pack(packs: &Path) {
    let dir = packs.join("sv");
    std::fs::create_dir_all(dir.join("LICENCES")).unwrap();
    std::fs::write(dir.join("pack.toml"), "locale = \"sv\"\nname = \"Svenska (test)\"\nlicence = \"MIT\"\n").unwrap();
    std::fs::write(dir.join("LICENCES").join("COPYING"), "Test licence text.").unwrap();
    std::fs::write(dir.join("spelling.aff"), "SET UTF-8\n").unwrap();
    std::fs::write(dir.join("spelling.dic"), "1\nhuizenblok\n").unwrap();
    std::fs::write(dir.join("hyphenation.pat"), "hui1zen1blok\n").unwrap();
}

/// A session with a new document holding Dutch point type with one misspelt word, `fietz`.
fn dutch_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Het huis en de fietz"})).unwrap()["id"].clone();
    s.execute("text.setFormat", &json!({"ids": [id], "language": "Dutch"})).unwrap();
    s
}

/// The unknown words a check lists, as (word, lang).
fn unknown(s: &mut Session) -> Vec<(String, String)> {
    let r = s.execute("text.spelling.check", &json!({})).unwrap();
    r["words"].as_array().unwrap().iter().map(|w| (w["word"].as_str().unwrap().into(), w["lang"].as_str().unwrap().into())).collect()
}

fn installed_locales(s: &mut Session) -> Vec<String> {
    let r = s.execute("proof.packs", &json!({})).unwrap();
    r["installed"].as_array().unwrap().iter().map(|p| p["locale"].as_str().unwrap().to_string()).collect()
}

#[test]
fn a_pack_in_the_font_store_checks_its_language_until_it_is_removed() {
    let _turn = packs_lock();
    let root = folder("store");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    let without = unknown(&mut s);
    // A pack another Craft app installed into the shared store.
    let store = packs::font_store_in(root.clone());
    write_dutch_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    assert_eq!(unknown(&mut s), [("fietz".to_string(), "nl".to_string())], "checked in Dutch by the pack");
    assert_eq!(installed_locales(&mut s), ["nl"]);
    let listed = s.execute("proof.packs", &json!({})).unwrap();
    assert_eq!((listed["available"].clone(), listed["downloads"].clone()), (json!(true), json!(false)), "downloads stay off");
    let before = s.doc().unwrap().revision;
    assert_eq!(s.execute("proof.removePack", &json!({"locale": "NL"})).unwrap()["installed"], false);
    assert!(s.doc().unwrap().revision > before, "the document is laid out again");
    assert_eq!(unknown(&mut s), without, "checked as before the pack");
    assert!(installed_locales(&mut s).is_empty());
    assert!(s.execute("proof.removePack", &json!({"locale": "nl"})).is_err(), "no longer installed");
}

/// Swedish area type on screen breaks a line at the pack's point once the pack is installed, and stops
/// once it is removed: a renderer that drew it before draws what a new one does, both times.
#[test]
fn hyphenated_type_is_laid_out_again_when_its_pack_changes() {
    let _turn = packs_lock();
    let root = folder("hyphenation");
    let _reset = Reset(root.clone());
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let made = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Het huizenblok", "size": 24, "area": {"width": 128, "height": 150}}));
    let id = made.unwrap()["id"].clone();
    s.execute("text.setFormat", &json!({"ids": [id], "language": "Swedish", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let region = craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0);
    let fresh = |s: &Session| vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, true).pixels;
    let store = packs::font_store_in(root.clone());
    packs::set_backend(Some(store.clone()));
    let mut kept = vectorcraft_render::Renderer::new();
    let mut drawn = |s: &Session| kept.render_region(&s.doc().unwrap().doc, region, 1.0, true).pixels;
    let without = drawn(&s);
    assert_eq!(without, fresh(&s));
    // A pack another Craft app installed.
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    let hyphenated = drawn(&s);
    assert_ne!(hyphenated, without, "the pack's break is on screen");
    assert_eq!(hyphenated, fresh(&s), "as a new renderer draws it");
    s.execute("proof.removePack", &json!({"locale": "sv"})).unwrap();
    assert_eq!(drawn(&s), without, "the word is whole again");
}

/// The first part of a word at the start of the second frame moves up into the free line at the end
/// of the first when a pack lets the word break, though no frame's own text wraps another way.
/// Without the pack the word is whole again. When laying the document out with the pack failed, the
/// word moves at the next change of the fonts.
#[test]
fn a_word_at_a_frame_boundary_moves_when_its_pack_changes() {
    let _turn = packs_lock();
    let root = folder("thread-boundary");
    let _reset = Reset(root.clone());
    let store = packs::font_store_in(root.clone());
    packs::set_backend(Some(store.clone()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    // One line of 24 pt type fits the first frame, and the whole word fits the second.
    let made = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Het huizenblok", "size": 24, "area": {"width": 128, "height": 40}}));
    let first = made.unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [first], "language": "Swedish", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 128, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het", "huizenblok"], "no pack");
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store.clone()));
    s.poll_language_packs();
    assert_eq!(frames(&s, [first, second]), ["Het huizen", "blok"]);
    s.execute("proof.removePack", &json!({"locale": "sv"})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het", "huizenblok"], "the pack removed");
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    let st = s.doc_mut().unwrap();
    st.measuring_failed(st.doc.clone(), crate::cmd::fonts::generation());
    crate::cmd::fonts::fonts_changed();
    s.poll_fonts();
    assert_eq!(frames(&s, [first, second]), ["Het huizen", "blok"], "after a layout that failed");
}

/// A Sanskrit word breaks between two linked frames with no pack. A pack that lists the word as one
/// that never breaks moves it whole into the second frame, until the pack is removed.
#[test]
fn a_sanskrit_word_moves_between_frames_when_a_pack_lists_it_as_an_exception() {
    use vectorcraft_doc::{CharStyle, TextObject};

    let _turn = packs_lock();
    let root = folder("thread-exception");
    let _reset = Reset(root.clone());
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let store = packs::font_store_in(root.clone());
    packs::set_backend(Some(store.clone()));
    let word = "किकिकिकि";
    let text = format!("Het {word}");
    // The first frame takes one line with half of the word and its hyphen, in whichever font has the letters.
    let width = |text: &str| {
        let style = CharStyle { size: 24.0, ..CharStyle::default() };
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &TextObject::point(craft_geom::Point::ZERO, text, style));
        laid.glyphs.iter().map(|g| g.advance).sum::<f64>()
    };
    let (half, whole) = (width("Het किकि"), width(&text));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    let area = json!({"width": (half + whole) / 2.0, "height": 40});
    let first = s.execute("text.create", &json!({"x": 10, "y": 10, "text": text, "size": 24, "area": area})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [first], "language": "Sanskrit", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": whole, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het किकि", "किकि"], "no pack");
    let dir = store.packs_dir().join("sa");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pack.toml"), "locale = \"sa\"\nname = \"Sanskrit (test)\"\nlicence = \"MIT\"\n").unwrap();
    std::fs::write(dir.join("hyphenation.pat"), format!("\\hyphenation{{{word}}}\nक1ख\n")).unwrap();
    packs::set_backend(Some(store));
    s.poll_language_packs();
    assert_eq!(frames(&s, [first, second]), ["Het", word], "the pack's exception");
    s.execute("proof.removePack", &json!({"locale": "sa"})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het किकि", "किकि"], "the pack removed");
}

/// The text of each of the frames `ids`, without the space at its end.
fn frames(s: &Session, ids: [u64; 2]) -> [String; 2] {
    ids.map(|id| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text().trim().to_string(),
        _ => panic!("not text"),
    })
}

/// A story in two linked frames flows between them again when its pack changes: the pack's break
/// makes room for two more words in the first frame. It is not an edit.
#[test]
fn a_story_in_linked_frames_flows_again_when_its_pack_changes() {
    let _turn = packs_lock();
    let root = folder("threads");
    let _reset = Reset(root.clone());
    let store = packs::font_store_in(root.clone());
    packs::set_backend(Some(store.clone()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    // Two lines of 24 pt type fit the first frame.
    let made =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Het huizenblok en de fiets", "size": 24, "area": {"width": 128, "height": 68}}));
    let first = made.unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [first], "language": "Swedish", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 128, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok", "en de fiets"], "no pack");
    s.doc_mut().unwrap().mark_saved();
    let steps = s.doc().unwrap().history.undo.len();
    // A pack another Craft app installed.
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    s.poll_language_packs();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok en de", "fiets"], "Het huizen-, blok en de");
    s.execute("proof.removePack", &json!({"locale": "sv"})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok", "en de fiets"], "the pack removed");
    let st = s.doc().unwrap();
    assert!(!st.is_dirty(), "a saved document stays saved");
    assert_eq!(st.history.undo.len(), steps, "no undo step");
}

/// Removing a pack while the Type tool types keeps the typing as its own undo step, and the caret
/// follows its text into the second frame: what is typed next goes right after it.
#[test]
fn typing_goes_on_after_the_same_letter_when_a_pack_change_moves_it_to_another_frame() {
    let _turn = packs_lock();
    let root = folder("typing");
    let _reset = Reset(root.clone());
    let store = packs::font_store_in(root.clone());
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    let made =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Het huizenblok en de fiets", "size": 24, "area": {"width": 128, "height": 68}}));
    let first = made.unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [first], "language": "Swedish", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 128, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok en de", "fiets"], "Het huizen-, blok en de");
    s.execute("select.set", &json!({"ids": [first]})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    let caret = "Het huizenblok en".len();
    s.set_tool_option("textSelection", &json!({"editing": first, "anchor": caret, "caret": caret}));
    let steps = s.doc().unwrap().history.undo.len();
    s.tool_text("i", ViewInfo::default()).unwrap();
    assert!(s.typing_in_progress());
    s.execute("proof.removePack", &json!({"locale": "sv"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "the typing is its own undo step");
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok", "eni de fiets"], "the pack removed");
    assert_eq!(s.tool_options()["editing"], second, "the Type tool edits the frame that holds the caret's text");
    s.tool_text("l", ViewInfo::default()).unwrap();
    s.keep_typing().unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok", "enil de fiets"], "typed after the same letter");
}

/// A stand-in for the font store: it lists a Dutch pack and installs it by writing its files.
struct Fake {
    dir: PathBuf,
    downloads: bool,
    /// While set, an install waits until it is cleared.
    hold: AtomicBool,
}

impl Backend for Fake {
    fn packs_dir(&self) -> PathBuf {
        self.dir.clone()
    }

    fn downloads_on(&self) -> bool {
        self.downloads
    }

    fn cached_index(&self) -> Vec<Pack> {
        let nl = Pack {
            locale: "nl".into(),
            name: "Nederlands".into(),
            size: 2,
            licence: "MIT".into(),
            class: "Embeddable".into(),
            spelling: true,
            hyphenation: false,
        };
        vec![nl]
    }

    fn fetch_index(&self, _: &Cancel) -> std::result::Result<Vec<Pack>, String> {
        Ok(self.cached_index())
    }

    fn install(&self, locale: &str, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> std::result::Result<(), String> {
        progress(1, 2);
        while self.hold.load(Ordering::Relaxed) {
            if cancel.is_cancelled() {
                return Err("cancelled".into());
            }
            std::thread::yield_now();
        }
        // The index lists only Dutch, which `packs::install` checks first.
        if locale != "nl" {
            return Err(format!("asked to install {locale}"));
        }
        write_dutch_pack(&self.dir);
        Ok(())
    }

    fn remove(&self, locale: &str) -> std::result::Result<(), String> {
        std::fs::remove_dir_all(self.dir.join(locale)).map_err(|e| e.to_string())
    }
}

fn error(s: &mut Session, id: &str, p: Value) -> String {
    s.execute(id, &p).unwrap_err().to_string()
}

#[test]
fn an_install_needs_downloads_on_and_a_pack_the_index_lists() {
    let _turn = packs_lock();
    let root = folder("fake");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    assert!(error(&mut s, "proof.installPack", json!({"locale": "nl"})).contains("aren't available"), "no store, no packs");
    packs::set_backend(Some(Arc::new(Fake { dir: root.clone(), downloads: false, hold: AtomicBool::new(false) })));
    assert!(error(&mut s, "proof.installPack", json!({"locale": "nl"})).contains("downloading is turned off"));
    assert!(error(&mut s, "proof.packs", json!({"refresh": true})).contains("downloading is turned off"));
    assert!(installed_locales(&mut s).is_empty(), "nothing installed");
    packs::set_backend(Some(Arc::new(Fake { dir: root.clone(), downloads: true, hold: AtomicBool::new(false) })));
    for bad in [json!({}), json!({"locale": ""}), json!({"locale": "../nl"}), json!({"locale": 5})] {
        assert!(s.execute("proof.installPack", &bad).is_err(), "{bad} is refused");
    }
    assert!(!root.exists(), "a refused locale writes nothing");
    assert!(error(&mut s, "proof.installPack", json!({"locale": "fy"})).contains("no Language pack for fy"));
    assert!(s.execute("proof.packs", &json!({})).unwrap()["errors"]["fy"].is_string(), "the failure is reported");
    let before = s.doc().unwrap().revision;
    assert!(error(&mut s, "proof.installPack", json!({"locale": "nl_NL"})).contains("no Language pack for nl-nl"), "nl_NL reads as nl-nl");
    assert_eq!(s.execute("proof.installPack", &json!({"locale": "nl"})).unwrap()["installed"], true);
    assert!(s.doc().unwrap().revision > before, "the document is laid out again");
    assert_eq!(unknown(&mut s), [("fietz".to_string(), "nl".to_string())]);
    let listed = s.execute("proof.packs", &json!({})).unwrap();
    assert_eq!(listed["packs"][0]["installed"], true);
}

#[test]
fn an_install_in_the_background_reaches_the_documents_when_it_ends() {
    let _turn = packs_lock();
    let root = folder("background");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    let without = unknown(&mut s);
    let fake = Arc::new(Fake { dir: root.clone(), downloads: true, hold: AtomicBool::new(true) });
    packs::set_backend(Some(fake.clone()));
    packs::run_in_background(true);
    assert_eq!(s.execute("proof.installPack", &json!({"locale": "nl"})).unwrap()["started"], true);
    assert_eq!(s.execute("proof.installPack", &json!({"locale": "nl"})).unwrap()["started"], true, "asked again, it is the same install");
    let listed = s.execute("proof.packs", &json!({})).unwrap();
    assert_eq!(listed["installing"][0]["locale"], "nl");
    assert!(error(&mut s, "proof.removePack", json!({"locale": "nl"})).contains("still installing"));
    assert_eq!(unknown(&mut s), without, "not used before it is installed");
    let before = s.doc().unwrap().revision;
    fake.hold.store(false, Ordering::Relaxed);
    vectorcraft_testkit::wait_until("the install to end", || !s.poll_language_packs());
    s.poll_language_packs();
    assert!(s.doc().unwrap().revision > before, "the document is laid out again");
    assert_eq!(unknown(&mut s), [("fietz".to_string(), "nl".to_string())]);
}

#[test]
fn a_cancelled_background_install_installs_nothing() {
    let _turn = packs_lock();
    let root = folder("cancel");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    packs::set_backend(Some(Arc::new(Fake { dir: root.clone(), downloads: true, hold: AtomicBool::new(true) })));
    packs::run_in_background(true);
    assert_eq!(s.execute("proof.installPack", &json!({"locale": "nl"})).unwrap()["started"], true);
    packs::cancel("nl");
    vectorcraft_testkit::wait_until("the canceled install to end", || !packs::busy());
    assert!(installed_locales(&mut s).is_empty());
    assert!(s.execute("proof.packs", &json!({})).unwrap()["errors"]["nl"].as_str().unwrap_or_default().contains("cancelled"));
}

/// A caller confined to automation roots lists the packs but can't fetch, install or remove them:
/// the store they are written into is outside its roots.
#[test]
fn a_confined_caller_lists_packs_but_cannot_change_them() {
    let _turn = packs_lock();
    let root = folder("confined");
    let _reset = Reset(root.clone());
    let roots_dir = folder("confined-roots");
    std::fs::create_dir_all(&roots_dir).unwrap();
    let mut s = dutch_session();
    write_dutch_pack(&root);
    packs::set_backend(Some(Arc::new(Fake { dir: root.clone(), downloads: true, hold: AtomicBool::new(false) })));
    let roots = crate::file_access::AutomationRoots::new(&[roots_dir.as_path()], &[roots_dir.as_path()]).unwrap();
    let mut confined = |cmd: &str, p: Value| crate::file_access::confine(roots.as_ref(), || s.execute(cmd, &p)).map_err(|e| e.to_string());
    for (cmd, p) in
        [("proof.installPack", json!({"locale": "nl"})), ("proof.removePack", json!({"locale": "nl"})), ("proof.packs", json!({"refresh": true}))]
    {
        let e = confined(cmd, p).unwrap_err();
        assert!(e.contains("automation path rejected"), "{cmd}: {e}");
    }
    assert_eq!(confined("proof.packs", json!({})).unwrap()["installed"][0]["locale"], "nl", "listing is allowed");
    assert!(root.join("nl").join("pack.toml").exists(), "the pack is still there");
    let _ = std::fs::remove_dir_all(&roots_dir);
}

/// A script's rollback cannot put back what an install writes into the shared font store, so a
/// script cannot run the pack commands.
#[test]
fn a_script_cannot_install_a_pack() {
    let _turn = packs_lock();
    let root = folder("script");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    packs::set_backend(Some(Arc::new(Fake { dir: root.clone(), downloads: true, hold: AtomicBool::new(false) })));
    let e = error(&mut s, "script.run", json!({"source": "vc.run('proof.installPack', {locale: 'nl'});", "name": "t.js"}));
    assert!(e.contains("a script cannot run `proof.installPack`"), "{e}");
    assert!(installed_locales(&mut s).is_empty(), "nothing installed");
    assert_eq!(s.execute("proof.installPack", &json!({"locale": "nl"})).unwrap()["installed"], true, "outside a script it installs");
}

/// A backend that only lists `packs` (the index fetched last), for what the missing-pack bar offers.
struct Listing {
    dir: PathBuf,
    packs: Vec<Pack>,
}

impl Backend for Listing {
    fn packs_dir(&self) -> PathBuf {
        self.dir.clone()
    }

    fn downloads_on(&self) -> bool {
        false
    }

    fn cached_index(&self) -> Vec<Pack> {
        self.packs.clone()
    }

    fn fetch_index(&self, _: &Cancel) -> std::result::Result<Vec<Pack>, String> {
        Err("downloading is off".into())
    }

    fn install(&self, _: &str, _: &Cancel, _: &mut dyn FnMut(u64, u64)) -> std::result::Result<(), String> {
        Err("downloading is off".into())
    }

    fn remove(&self, _: &str) -> std::result::Result<(), String> {
        Ok(())
    }
}

fn pack(locale: &str) -> Pack {
    Pack { locale: locale.into(), name: locale.into(), size: 1, licence: "MIT".into(), class: "Embeddable".into(), spelling: true, hyphenation: true }
}

/// `proof.packs`'s `missing`, as (lang, locale).
fn missing(s: &mut Session) -> Vec<(String, Value)> {
    let r = s.execute("proof.packs", &json!({})).unwrap();
    r["missing"].as_array().unwrap().iter().map(|m| (m["lang"].as_str().unwrap().to_string(), m["locale"].clone())).collect()
}

/// The missing-pack bar offers the languages of the document's type that have no dictionary: a
/// pack the index lists, or, before the index was ever fetched, the language alone; never one the
/// fetched index has no pack for, nor English.
#[test]
fn the_languages_with_no_dictionary_are_offered_their_pack() {
    let _turn = packs_lock();
    let root = folder("missing");
    let _reset = Reset(root.clone());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "The house"})).unwrap();
    // Konkani: no system has a Hunspell dictionary for it, so the check can't depend on the machine.
    let id = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "घर"})).unwrap()["id"].clone();
    s.execute("text.setFormat", &json!({"ids": [id], "language": "Konkani"})).unwrap();
    assert!(missing(&mut s).is_empty(), "no store, nothing to offer");
    let listing = |packs: Vec<Pack>| Some(Arc::new(Listing { dir: root.clone(), packs }) as Arc<dyn Backend>);
    packs::set_backend(listing(vec![]));
    assert_eq!(missing(&mut s), [("kok".to_string(), Value::Null)], "before the first fetch, the language alone");
    packs::set_backend(listing(vec![pack("nl"), pack("kok")]));
    assert_eq!(missing(&mut s), [("kok".to_string(), json!("kok"))], "the pack the index lists");
    packs::set_backend(listing(vec![pack("nl")]));
    assert!(missing(&mut s).is_empty(), "the index has no pack for it");
    packs::set_backend(listing(vec![Pack { spelling: false, ..pack("kok") }]));
    assert!(missing(&mut s).is_empty(), "the index has no dictionary for it");
}

/// `proof.packs` says whether hyphenation needs the missing pack: not in Konkani, whose text breaks
/// between aksharas without one, whether or not the index is fetched.
#[test]
fn a_missing_language_says_whether_hyphenation_needs_its_pack() {
    let _turn = packs_lock();
    let root = folder("missing-hyphenation");
    let _reset = Reset(root.clone());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "घर"})).unwrap()["id"].clone();
    s.execute("text.setFormat", &json!({"ids": [id], "language": "Konkani"})).unwrap();
    for (packs, locale) in [(vec![], Value::Null), (vec![pack("kok")], json!("kok"))] {
        packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs })));
        let listed = s.execute("proof.packs", &json!({})).unwrap();
        assert_eq!(listed["missing"], json!([{"lang": "kok", "locale": locale, "hyphenation": false}]));
    }
}

/// A language only a pack hyphenates needs its pack for that once the index lists one with
/// patterns, not before.
#[test]
fn a_language_only_a_pack_hyphenates_needs_a_listed_pack_with_patterns() {
    let _turn = packs_lock();
    let root = folder("missing-only-by-pack");
    let _reset = Reset(root.clone());
    let index = |packs: Vec<Pack>| packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs })));
    // Codes set aside for private use: no system has a Hunspell dictionary for them, so what is
    // missing can't depend on the machine.
    let needs = || packs::missing_of(["qaa", "qab"]).iter().map(|m| (m.tag.clone(), m.hyphenation)).collect::<Vec<_>>();
    index(vec![]);
    assert_eq!(needs(), [("qaa".to_string(), false), ("qab".to_string(), false)], "no index yet");
    index(vec![pack("qaa"), Pack { hyphenation: false, ..pack("qab") }]);
    assert_eq!(needs(), [("qaa".to_string(), true), ("qab".to_string(), false)], "the pack with patterns");
}

/// Hyphenation needs a pack where the language has no break points of its own and the pack's
/// patterns are read. Before the index is fetched, that is known of German, Polish, Portuguese and
/// Italian in a build without their patterns. It needs none where bundled patterns or rules break
/// the text, or where a pack's patterns aren't read.
#[test]
fn hyphenation_needs_a_pack_only_where_the_pack_gives_it() {
    for tag in ["de", "de-AT", "pl", "pt-BR", "it"] {
        let without = !vectorcraft_text::hyphen::language_has_patterns(Some(tag));
        let both = pack(&tag.to_ascii_lowercase());
        assert!(both.hyphenates(), "{tag}: its patterns are read");
        assert_eq!(packs::needs_pack_to_hyphenate(tag, None), without, "{tag}: no index yet");
        assert_eq!(packs::needs_pack_to_hyphenate(tag, Some(&both)), without, "{tag}");
        let spelling_only = Pack { hyphenation: false, ..both };
        assert!(!spelling_only.hyphenates(), "{tag}: a pack without patterns");
        assert!(!packs::needs_pack_to_hyphenate(tag, Some(&spelling_only)), "{tag}: a pack without patterns");
    }
    for tag in ["sv", "ca", "uk"] {
        assert!(pack(tag).hyphenates(), "{tag}: its patterns are read");
        assert!(packs::needs_pack_to_hyphenate(tag, Some(&pack(tag))), "{tag}");
        assert!(!packs::needs_pack_to_hyphenate(tag, Some(&Pack { hyphenation: false, ..pack(tag) })), "{tag}: a pack without patterns");
        assert!(!packs::needs_pack_to_hyphenate(tag, None), "{tag}: no index yet");
    }
    for (tag, read) in [("hi", false), ("nl", false), ("fr", false), ("kok", false), ("bg", true), ("tr", true), ("ru", true)] {
        assert_eq!(pack(tag).hyphenates(), read, "{tag}: whether its patterns are read");
        assert!(!packs::needs_pack_to_hyphenate(tag, None), "{tag}: no index yet");
        assert!(!packs::needs_pack_to_hyphenate(tag, Some(&pack(tag))), "{tag}");
    }
}

/// A pack is found for a tag's region and variant forms (`sr-Latn-RS` is `sr-latn`'s, `nl-BE`
/// is `nl`'s), not for English.
#[test]
fn a_tag_finds_its_pack_without_its_region() {
    let index = [pack("nl"), pack("sr-latn"), pack("ca-valencia"), pack("pt-pt")];
    let found = |tag: &str| packs::pack_for_tag(tag, &index).map(|p| p.locale.clone());
    assert_eq!(found("nl-BE").as_deref(), Some("nl"));
    assert_eq!(found("sr-Latn-RS").as_deref(), Some("sr-latn"));
    assert_eq!(found("ca-ES-valencia").as_deref(), Some("ca-valencia"));
    assert_eq!(found("pt_PT").as_deref(), Some("pt-pt"));
    assert_eq!(found("en-NL"), None);
    assert_eq!(found("fy"), None);
    // A pack without a dictionary gives way to the language's own.
    let index = [Pack { spelling: false, ..pack("nl-be") }, pack("nl")];
    assert_eq!(packs::pack_for_tag("nl-BE", &index).map(|p| p.locale.as_str()), Some("nl"));
}

/// A pack without a script is found for a tag that names its language's default script, not for one in
/// another script, whose text it can't spell-check. The pack for the script comes first, then the
/// pack for the region, then the pack for the bare language.
#[test]
fn a_tag_in_another_script_does_not_find_the_languages_pack() {
    let index = [pack("ks"), pack("ks-in"), pack("sr"), pack("sa"), pack("de"), pack("de-at")];
    let found = |tag: &str| packs::pack_for_tag(tag, &index).map(|p| p.locale.clone());
    for (tag, locale) in [("ks", "ks"), ("ks-Arab-IN", "ks-in"), ("ks-Arab", "ks"), ("sr-Cyrl", "sr"), ("sa_Deva", "sa"), ("de-Latn-AT", "de")] {
        assert_eq!(found(tag).as_deref(), Some(locale), "{tag}");
    }
    for tag in ["ks-Deva", "ks-Deva-IN", "sr-Latn", "sa-Latn"] {
        assert_eq!(found(tag), None, "{tag}");
    }
    let index = [pack("ks"), pack("ks-deva")];
    assert_eq!(packs::pack_for_tag("ks-Deva-IN", &index).map(|p| p.locale.as_str()), Some("ks-deva"));

    let index = [pack("sa"), pack("sa-in"), pack("sa-deva")];
    assert_eq!(packs::pack_for_tag("sa-Deva-IN", &index[..2]).map(|p| p.locale.as_str()), Some("sa-in"));
    assert_eq!(packs::pack_for_tag("sa-Deva-IN", &index).map(|p| p.locale.as_str()), Some("sa-deva"));

    // A tag without a script finds the pack that names the default one.
    let index = [pack("sr-latn"), pack("sr-cyrl")];
    assert_eq!(packs::pack_for_tag("sr-RS", &index).map(|p| p.locale.as_str()), Some("sr-cyrl"));
}

/// Downloading is turned on in the shared store only by the app for the person's click
/// (`packs::enable_downloads`); a backend that can't (a stand-in) refuses.
#[test]
fn the_persons_click_turns_downloading_on_in_the_shared_store() {
    let _turn = packs_lock();
    let root = folder("consent");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    assert!(packs::enable_downloads().is_err(), "no store");
    packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs: vec![] })));
    assert!(packs::enable_downloads().is_err(), "a backend that can't turn it on");
    packs::set_backend(Some(packs::font_store_in(root.clone())));
    assert_eq!(s.execute("proof.packs", &json!({})).unwrap()["downloads"], false);
    packs::enable_downloads().unwrap();
    assert_eq!(s.execute("proof.packs", &json!({})).unwrap()["downloads"], true, "the store the agent opened sees it on");
}
