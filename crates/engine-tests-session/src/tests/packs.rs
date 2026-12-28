//! Language packs (`proof.packs`, `proof.installPack`, `proof.removePack`, #4936): an installed pack
//! spell-checks its language in the documents, an install needs downloads on, and a pack installed
//! in the background reaches the documents once it ends.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::packs::{self, Backend, Cancel, Pack};
use crate::*;

include!("../../../engine/src/tests/support/packs.rs");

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
    if !super::in_own_process("tests::packs::an_install_needs_downloads_on_and_a_pack_the_index_lists") {
        return;
    }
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
    if !super::in_own_process("tests::packs::an_install_in_the_background_reaches_the_documents_when_it_ends") {
        return;
    }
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
    if !super::in_own_process("tests::packs::a_cancelled_background_install_installs_nothing") {
        return;
    }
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
    if !super::in_own_process("tests::packs::a_confined_caller_lists_packs_but_cannot_change_them") {
        return;
    }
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
    if !super::in_own_process("tests::packs::a_script_cannot_install_a_pack") {
        return;
    }
    let root = folder("script");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    packs::set_backend(Some(Arc::new(Fake { dir: root.clone(), downloads: true, hold: AtomicBool::new(false) })));
    let e = error(&mut s, "script.run", json!({"source": "vc.run('proof.installPack', {locale: 'nl'});", "name": "t.js"}));
    assert!(e.contains("a script cannot run `proof.installPack`"), "{e}");
    assert!(installed_locales(&mut s).is_empty(), "nothing installed");
    assert_eq!(s.execute("proof.installPack", &json!({"locale": "nl"})).unwrap()["installed"], true, "outside a script it installs");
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
    if !super::in_own_process("tests::packs::the_languages_with_no_dictionary_are_offered_their_pack") {
        return;
    }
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
    if !super::in_own_process("tests::packs::a_missing_language_says_whether_hyphenation_needs_its_pack") {
        return;
    }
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
    if !super::in_own_process("tests::packs::a_language_only_a_pack_hyphenates_needs_a_listed_pack_with_patterns") {
        return;
    }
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
    for tag in ["sv", "ca", "hu"] {
        assert!(pack(tag).hyphenates(), "{tag}: its patterns are read");
        assert!(packs::needs_pack_to_hyphenate(tag, Some(&pack(tag))), "{tag}");
        assert!(!packs::needs_pack_to_hyphenate(tag, Some(&Pack { hyphenation: false, ..pack(tag) })), "{tag}: a pack without patterns");
        assert!(!packs::needs_pack_to_hyphenate(tag, None), "{tag}: no index yet");
    }
    for (tag, read) in [("hi", false), ("nl", false), ("fr", false), ("uk", false), ("kok", false), ("bg", true), ("tr", true), ("ru", true)] {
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
    for (tag, locale) in [("ks", "ks"), ("ks-Arab-IN", "ks-in"), ("ks-Arab", "ks"), ("sr-Cyrl", "sr"), ("sa_Deva", "sa"), ("de-Latn-AT", "de-at")] {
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

    // The script comes after an extended language, which the packs may leave out.
    let index = [pack("zh"), pack("zh-yue"), pack("zh-hans"), pack("zh-hant")];
    for (tag, locale) in [("zh-yue-Hant-HK", "zh-hant"), ("zh-yue-Hans", "zh-hans"), ("zh-yue-HK", "zh-yue")] {
        assert_eq!(packs::pack_for_tag(tag, &index).map(|p| p.locale.as_str()), Some(locale), "{tag}");
    }
    assert_eq!(packs::pack_for_tag("zh-yue-Hant-HK", &index[..3]), None, "no pack for the script");

    // A tag without a script finds the pack that names the default one.
    let index = [pack("sr-latn"), pack("sr-cyrl")];
    assert_eq!(packs::pack_for_tag("sr-RS", &index).map(|p| p.locale.as_str()), Some("sr-cyrl"));
}
