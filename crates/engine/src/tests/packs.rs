//! Language packs (`proof.packs`, `proof.installPack`, `proof.removePack`, #4936): an installed pack
//! spell-checks its language in the documents, an install needs downloads on, and a pack installed
//! in the background reaches the documents once it ends.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;

use crate::packs::{self, Backend, Cancel, Pack};
use crate::*;

include!("support/packs.rs");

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

#[test]
fn a_pack_in_the_font_store_checks_its_language_until_it_is_removed() {
    if !crate::tests::in_own_process("tests::packs::a_pack_in_the_font_store_checks_its_language_until_it_is_removed") {
        return;
    }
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

/// Writes a small pack into `packs/<locale>` that knows one `word` and has one hyphenation `pattern`.
fn write_pack(packs: &Path, locale: &str, word: &str, pattern: &str) {
    let dir = packs.join(locale);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pack.toml"), format!("locale = \"{locale}\"\nname = \"{locale} (test)\"\nlicence = \"MIT\"\n")).unwrap();
    std::fs::write(dir.join("spelling.aff"), "SET UTF-8\n").unwrap();
    std::fs::write(dir.join("spelling.dic"), format!("1\n{word}\n")).unwrap();
    std::fs::write(dir.join("hyphenation.pat"), format!("{pattern}\n")).unwrap();
}

fn listed_pack(locale: &str) -> Pack {
    Pack { locale: locale.into(), name: locale.into(), size: 1, licence: "MIT".into(), class: "Embeddable".into(), spelling: true, hyphenation: true }
}

/// The pack offered for a tag is the one craft-proof reads the tag from: Brazil's for Portuguese with
/// no region, Portugal's where Portuguese is written as in Portugal, and Switzerland's for the German
/// of Liechtenstein. A pack listed under the tag itself comes first.
#[test]
fn a_tag_finds_the_pack_that_its_spelling_is_read_from() {
    let index = ["de", "de-at", "de-ch", "es", "es-ar", "es-mx", "pt-br", "pt-pt", "sr", "sr-latn"].map(listed_pack);
    let found = |tag: &str| packs::pack_for_tag(tag, &index).map(|p| p.locale.as_str());
    for (tag, locale) in [
        ("pt", "pt-br"),
        ("PT", "pt-br"),
        ("pt-US", "pt-br"),
        ("por", "pt-br"),
        ("pt-BR", "pt-br"),
        ("pt-PT", "pt-pt"),
        ("pt-AO", "pt-pt"),
        ("pt_MZ", "pt-pt"),
        ("por-PT", "pt-pt"),
        ("de", "de"),
        ("de-AT", "de-at"),
        ("de-CH", "de-ch"),
        ("de-LI", "de-ch"),
        ("de-LU", "de"),
        ("deu", "de"),
        ("deu-AT", "de-at"),
        ("de_AT.UTF-8", "de-at"),
        ("deu_AT.UTF-8", "de-at"),
        ("de_AT@euro", "de-at"),
        ("pt@br", "pt-br"),
        ("sr@latin", "sr-latn"),
        ("es-419", "es"),
        ("spa-MX", "es-mx"),
        ("spa-Latn-MX", "es-mx"),
        ("spa_MX.UTF-8", "es-mx"),
        ("es-Latn-MX", "es-mx"),
        ("es-Latn-AR", "es-ar"),
        ("spa-Latn-AR", "es-ar"),
        ("de-Latn-AT", "de-at"),
        ("de-x-at", "de"),
        ("es-UY", "es"),
        ("spa", "es"),
        ("sr-RS", "sr"),
        ("sr-Latn-RS", "sr-latn"),
    ] {
        assert_eq!(found(tag), Some(locale), "{tag}");
    }
    for tag in ["en", "eng", "zxx", "fy", "no", ""] {
        assert_eq!(found(tag), None, "{tag}");
    }
    let own = ["pt", "pt-ao", "pt-br", "pt-pt"].map(listed_pack);
    for (tag, locale) in [("pt", "pt"), ("pt-AO", "pt-ao"), ("pt-BR", "pt-br"), ("pt-PT", "pt-pt")] {
        assert_eq!(packs::pack_for_tag(tag, &own).map(|p| p.locale.as_str()), Some(locale), "{tag}: a pack of its own");
    }
    let script = ["es-latn", "es-mx", "es-uy"].map(listed_pack);
    for (tag, locale) in [("es-Latn-MX", "es-mx"), ("spa-Latn-UY", "es-uy"), ("es-Latn-AR", "es-latn")] {
        assert_eq!(packs::pack_for_tag(tag, &script).map(|p| p.locale.as_str()), Some(locale), "{tag}: the region before the script");
    }
    let variant = ["de", "de-at", "de-latn-1996", "es", "es-ar", "es-latn", "es-latn-tradnl"].map(listed_pack);
    for (tag, locale) in [
        ("es-Latn-AR-tradnl", "es-latn-tradnl"),
        ("spa-Latn-AR-tradnl", "es-latn-tradnl"),
        ("de-Latn-AT-1996", "de-latn-1996"),
        ("es-Latn-AR-abcde", "es-ar"),
        ("es-Latn-AR-u-ca-gregory", "es-ar"),
        ("es-Latn-AR", "es-ar"),
    ] {
        assert_eq!(packs::pack_for_tag(tag, &variant).map(|p| p.locale.as_str()), Some(locale), "{tag}: the variant, the region, the script");
    }
    let three_letter = ["spa-latn", "es-ar"].map(listed_pack);
    for (tag, locale) in [("spa-Latn-AR-tradnl", "es-ar"), ("spa-Latn-AR", "es-ar"), ("spa-Latn", "spa-latn")] {
        assert_eq!(packs::pack_for_tag(tag, &three_letter).map(|p| p.locale.as_str()), Some(locale), "{tag}: the region under either code");
    }
    let portugal_only = [listed_pack("pt-pt")];
    for (tag, locale) in [("pt", Some("pt-pt")), ("por", Some("pt-pt")), ("pt-BR", None)] {
        assert_eq!(packs::pack_for_tag(tag, &portugal_only).map(|p| p.locale.as_str()), locale, "{tag}: Brazil's pack is not listed");
    }
}

/// Spanish under its three-letter code breaks at the points of the pack it is offered, which Spanish
/// under `es` does not read.
#[test]
fn a_three_letter_code_needs_its_pack_to_hyphenate() {
    let mexico = listed_pack("es-mx");
    assert!(packs::needs_pack_to_hyphenate("spa-MX", Some(&mexico)));
    assert!(!packs::needs_pack_to_hyphenate("spa-MX", Some(&Pack { hyphenation: false, ..mexico.clone() })), "a pack without patterns");
    assert!(!packs::needs_pack_to_hyphenate("es-MX", Some(&mexico)), "VectorCraft's own patterns");
}

/// The list of offers holds sixteen. A region of Portuguese that comes after them is still offered when
/// plain Portuguese is among them, which leaves the list for it.
#[test]
fn a_region_of_portuguese_past_the_limit_is_offered_before_plain_portuguese() {
    if !crate::tests::in_own_process("tests::packs::a_region_of_portuguese_past_the_limit_is_offered_before_plain_portuguese") {
        return;
    }
    let root = folder("portuguese-limit");
    let _reset = Reset(root.clone());
    // Private-use codes: no system has a dictionary for them.
    let others: Vec<String> = ('a'..='q').map(|c| format!("qa{c}")).collect();
    let index = others.iter().map(String::as_str).chain(["pt-br", "pt-pt"]).map(listed_pack).collect::<Vec<_>>();
    packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs: index })));
    let offered = |tags: &[&str]| packs::missing_of(tags.iter().copied()).into_iter().map(|m| m.tag).collect::<Vec<_>>();
    // A Hunspell dictionary that the system has serves its language without a pack.
    let without_system = |tag: &'static str| craft_proof::missing_dictionary(Some(tag)).map(|_| tag);
    for count in [15, 17] {
        let others: Vec<&str> = others.iter().take(count).map(String::as_str).collect();
        let offered_with = |last: Option<&'static str>| {
            let tags: Vec<&str> = std::iter::once("pt").chain(others.iter().copied()).chain(last).collect();
            offered(&tags)
        };
        let plain: Vec<&str> = without_system("pt").into_iter().chain(others.iter().copied()).take(16).collect();
        assert_eq!(offered_with(None), plain, "no region after {count} others");
        let room = 16 - usize::from(without_system("pt").is_some());
        for region in ["pt-PT", "pt-BR"] {
            let before = others.iter().copied().take(room);
            let expected = without_system(region).map_or_else(|| plain.clone(), |region| before.chain([region]).take(16).collect());
            assert_eq!(offered_with(Some(region)), expected, "{region} after {count} others");
        }
    }
    // Before the first fetch no pack is known, so each of these tags is an offer of its own.
    packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs: vec![] })));
    let first: Vec<&str> = ["pt", "por"].into_iter().chain(others.iter().take(14).map(String::as_str)).collect();
    let both_regions = offered(&[first.as_slice(), &["pt-PT", "pt-BR"]].concat());
    for region in ["pt-PT", "pt-BR"] {
        assert_eq!(both_regions.iter().any(|tag| tag == region), without_system(region).is_some(), "{region} before the first fetch");
    }
}

/// Type in Portuguese with no region is offered Brazil's pack, once for `pt` and `pt-BR`, and after
/// the pack of a region that other type names. Either installed pack serves it, so nothing more is
/// offered then. With both installed, it is spelled and hyphenated with Brazil's, and type of Angola
/// with Portugal's.
#[test]
fn portuguese_with_no_region_is_offered_and_reads_the_brazilian_pack() {
    use craft_proof::ProofLang;

    if !crate::tests::in_own_process("tests::packs::portuguese_with_no_region_is_offered_and_reads_the_brazilian_pack") {
        return;
    }
    let root = folder("portuguese");
    let _reset = Reset(root.clone());
    let index = ["pt-br", "pt-pt", "qaa"].map(listed_pack);
    let read_packs = || packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs: index.to_vec() })));
    let offered = |tags: &[&str]| {
        let missing = packs::missing_of(tags.iter().copied());
        missing.into_iter().map(|m| (m.tag, m.pack.map(|p| p.locale))).collect::<Vec<_>>()
    };
    // A Hunspell dictionary that the system has serves its language without a pack.
    let without_system = |rows: &[(&str, Option<&str>)]| {
        let missing = rows.iter().filter(|(tag, _)| craft_proof::missing_dictionary(Some(*tag)).is_some());
        missing.map(|(tag, locale)| (tag.to_string(), locale.map(str::to_string))).collect::<Vec<_>>()
    };
    packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs: vec![] })));
    assert_eq!(offered(&["pt", "pt-PT"]), without_system(&[("pt-PT", None), ("pt", None)]), "before the first fetch");
    read_packs();
    assert_eq!(offered(&["pt", "por"]), without_system(&[("pt", Some("pt-br"))]), "no region");
    let both = without_system(&[("pt-PT", Some("pt-pt")), ("pt", Some("pt-br"))]);
    assert_eq!(offered(&["pt", "pt-PT"]), both, "Portugal's pack first");
    for plain in ["pt-x-br", "pt-a-br", "pt-u-br", "pt_US_br", "pt@br", "pt.UTF-8@br"] {
        let portugal_first = without_system(&[("pt-PT", Some("pt-pt")), (plain, Some("pt-br"))]);
        assert_eq!(offered(&[plain, "pt-PT"]), portugal_first, "{plain} does not name Brazil as its region");
    }
    assert_eq!(offered(&["pt", "pt-u-br", "pt-PT"]), both, "an extension does not take the place of pt");
    let in_document_order = without_system(&[("pt-PT", Some("pt-pt")), ("pt-BR", Some("pt-br"))]);
    assert_eq!(offered(&["pt", "pt-PT", "pt-BR"]), in_document_order, "the regions keep the order of the type");
    let spaced = without_system(&[(" pt-PT ", Some("pt-pt")), ("pt", Some("pt-br"))]);
    assert_eq!(offered(&["pt", " pt-PT "]), spaced, "spaces around the tag");
    for brazil in [" pt-BR ", "pt_BR.UTF-8", "pt-Latn-BR", "pt-BR-u-ca-gregory"] {
        let in_place = without_system(&[(brazil, Some("pt-br")), ("pt-PT", Some("pt-pt"))]);
        assert_eq!(offered(&["pt", brazil, "pt-PT"]), in_place, "{brazil} names Brazil");
    }
    let regions = without_system(&[("pt-BR", Some("pt-br")), ("pt-AO", Some("pt-pt"))]);
    assert_eq!(offered(&["pt", "pt-BR", "pt-AO"]), regions, "each pack once");
    let brazil_first = without_system(&[("por-BR", Some("pt-br")), ("pt-PT", Some("pt-pt"))]);
    assert_eq!(offered(&["por-BR", "pt-PT"]), brazil_first, "por-BR names its region");
    // A private-use code: no system has a dictionary for it.
    let in_order = without_system(&[("pt", Some("pt-br")), ("qaa", Some("qaa"))]);
    assert_eq!(offered(&["pt", "qaa"]), in_order, "before another language that comes later");

    write_pack(&root, "pt-pt", "facto", "com1putador");
    read_packs();
    assert!(offered(&["pt"]).is_empty(), "Portugal's pack installed");
    std::fs::remove_dir_all(root.join("pt-pt")).unwrap();
    write_pack(&root, "pt-br", "fato", "comp1utador");
    read_packs();
    assert!(offered(&["pt"]).is_empty(), "Brazil's pack installed");

    write_pack(&root, "pt-pt", "facto", "com1putador");
    read_packs();
    let open = vectorcraft_doc::HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    for (tag, known, other, point) in
        [("pt", "fato", "facto", 4), ("pt-BR", "fato", "facto", 4), ("pt-PT", "facto", "fato", 3), ("pt-AO", "facto", "fato", 3)]
    {
        let marked = |word: &str| craft_proof::check_spelling_in(word, ProofLang::from_tag(Some(tag))).len();
        assert_eq!((marked(known), marked(other)), (0, 1), "{tag}: spelling");
        let points = vectorcraft_text::hyphen::hyphen_points_for_language("computador", &open, Some(tag));
        assert_eq!(points, [point], "{tag}: hyphenation");
    }
}

/// Type that names a region is offered the region's own pack while the installed pack of another one spells
/// it, and is spelled from its own once that is installed. Nothing is offered for type without a region, or
/// where the listed pack of the region would not change the spelling.
#[test]
fn a_region_is_offered_its_own_pack_beside_the_pack_of_another() {
    if !crate::tests::in_own_process("tests::packs::a_region_is_offered_its_own_pack_beside_the_pack_of_another") {
        return;
    }
    let root = folder("own-region");
    let _reset = Reset(root.clone());
    let german_and_romance = ["de", "de-at", "de-ch", "es", "es-ar", "es-cl", "es-mx", "es-ph", "es-us", "it", "it-ch", "pt-br", "pt-pt"];
    let index: Vec<Pack> =
        german_and_romance.into_iter().chain(["sv", "sv-fi", "qaa", "qaa-fi", "qaa-se", "qab", "qab-fi"]).map(listed_pack).collect();
    let install = |locale: &str, word: &str| {
        write_pack(&root, locale, word, "a1b");
        packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs: index.clone() })));
    };
    let remove = |locale: &str| std::fs::remove_dir_all(root.join(locale)).unwrap();
    let offered = |tags: &[&str]| {
        let missing = packs::missing_of(tags.iter().copied());
        missing.into_iter().map(|m| (m.tag, m.pack.map(|p| p.locale))).collect::<Vec<_>>()
    };
    let offer = |tag: &str, locale: &str| (tag.to_string(), Some(locale.to_string()));
    let knows = |word: &str, tag: &str| craft_proof::check_spelling_in(word, craft_proof::ProofLang::from_tag(Some(tag))).is_empty();

    // Private-use codes: no system has a dictionary for them.
    install("qaa-se", "qvorl");
    assert!(knows("qvorl", "qaa-FI") && !knows("qzarl", "qaa-FI"), "spelled from the other region's pack");
    assert_eq!(offered(&["qaa", "qaa-SE", "qaa_FI.UTF-8", "qaa-FI"]), [offer("qaa_FI.UTF-8", "qaa-fi")], "once, and only for the region");
    assert_eq!(offered(&["qaa-NO"]), [offer("qaa-NO", "qaa")], "a region without a pack takes the one of the language");
    let replaces_pack: Vec<bool> = packs::missing_of(["qaa-FI", "qab-FI"]).iter().map(|m| m.replaces_pack).collect();
    assert_eq!(replaces_pack, [true, false], "no pack spells qab-FI");
    install("qaa-fi", "qzarl");
    assert!(knows("qzarl", "qaa-FI") && !knows("qvorl", "qaa-FI"), "spelled from its own pack");
    assert_eq!(offered(&["qaa-FI", "qaa-SE"]), [], "both installed");
    install("qab", "qvorl");
    assert_eq!(offered(&["qab-FI", "qab-NO", "qab"]), [offer("qab-FI", "qab-fi")], "beside the pack of the language alone");

    // Where the system has a dictionary of the region, that one spells the type and nothing is offered.
    for (tag, other, own) in [
        ("pt-PT", "pt-br", "pt-pt"),
        ("pt-AO", "pt-br", "pt-pt"),
        ("pt-BR", "pt-pt", "pt-br"),
        ("de-CH", "de", "de-ch"),
        ("de-DE", "de-ch", "de"),
        ("de-AT", "de-ch", "de-at"),
        ("es-MX", "es", "es-mx"),
        ("es-ES", "es-mx", "es"),
        ("es-AR", "es", "es-ar"),
        ("es-US", "es-ar", "es-us"),
        ("es-PH", "es-mx", "es"),
        ("it-CH", "it", "it-ch"),
        ("sv-SE", "sv-fi", "sv"),
        // The three-letter code names the same packs.
        ("swe-SE", "sv-fi", "sv"),
        ("swe-FI", "sv", "sv-fi"),
    ] {
        install(other, "qvorl");
        let by_other = knows("qvorl", tag);
        let expected: Vec<_> = by_other.then(|| offer(tag, own)).into_iter().collect();
        assert_eq!(offered(&[tag]), expected, "{tag} beside {other}");
        install(own, "qzarl");
        assert_eq!(offered(&[tag]), [], "{tag} with {own} installed");
        assert!(!by_other || (knows("qzarl", tag) && !knows("qvorl", tag)), "{tag} is spelled from {own}");
        remove(other);
        remove(own);
    }
    // A region's own pack, or another Latin American one for Peru, matches better than Germany's `de` or Spain's `es`,
    // which would replace it.
    for (tag, used) in [("de-AT", "de-at"), ("es-CL", "es-cl"), ("es-PH", "es-ph"), ("es-PE", "es-cl")] {
        install(used, "qvorl");
        assert_eq!(offered(&[tag]), [], "{tag} with only {used} installed");
        remove(used);
    }
    // The pack of the region would leave the type spelled from the installed one.
    for (tag, used, own) in [("de-AT", "de", "de-at"), ("es-AR", "es-mx", "es-ar"), ("es-PH", "es", "es-ph")] {
        install(used, "qvorl");
        assert_eq!(offered(&[tag]), [], "{tag} beside {used}");
        let by_used = knows("qvorl", tag);
        install(own, "qzarl");
        assert_eq!(knows("qvorl", tag), by_used, "{tag} beside {used} and {own}");
        remove(used);
        remove(own);
    }
    // Portuguese of no region that writes as Brazil or Portugal does is served by either pack.
    install("pt-pt", "qvorl");
    assert_eq!(offered(&["pt", "pt-US"]), []);
}

/// Swedish area type on screen breaks a line at the pack's point once the pack is installed, and stops
/// once it is removed: a renderer that drew it before draws what a new one does, both times.
#[test]
fn hyphenated_type_is_laid_out_again_when_its_pack_changes() {
    if !crate::tests::in_own_process("tests::packs::hyphenated_type_is_laid_out_again_when_its_pack_changes") {
        return;
    }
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
    if !crate::tests::in_own_process("tests::packs::a_word_at_a_frame_boundary_moves_when_its_pack_changes") {
        return;
    }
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
    let written = s.with_layout_now(|s| frames(s, [first, second]));
    assert_eq!(written, ["Het huizen", "blok"], "a copy laid out to be written after a layout that failed");
    assert_eq!(frames(&s, [first, second]), ["Het", "huizenblok"], "the open document stays as it was");
    s.poll_fonts();
    assert_eq!(frames(&s, [first, second]), ["Het huizen", "blok"], "after a layout that failed");
}

/// A Sanskrit word breaks between two linked frames with no pack. A pack that lists the word as one
/// that never breaks moves it whole into the second frame, until the pack is removed.
#[test]
fn a_sanskrit_word_moves_between_frames_when_a_pack_lists_it_as_an_exception() {
    use vectorcraft_doc::{CharStyle, TextObject};

    if !crate::tests::in_own_process("tests::packs::a_sanskrit_word_moves_between_frames_when_a_pack_lists_it_as_an_exception") {
        return;
    }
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

/// A copy the fonts change under while it is laid out to be written is not marked as laid out in the
/// new ones, so it is laid out again.
#[test]
fn a_copy_the_fonts_change_under_is_not_marked_as_laid_out_in_them() {
    use crate::cmd::fonts::{fonts_changed, generation};

    if !crate::tests::in_own_process("tests::packs::a_copy_the_fonts_change_under_is_not_marked_as_laid_out_in_them") {
        return;
    }
    let mut doc = Arc::new(Document::new(200.0, 200.0));
    Session::lay_out_copy(&mut doc, |doc| {
        Arc::make_mut(doc).title = "laid out".into();
        fonts_changed();
        Ok(None)
    });
    assert_eq!(doc.title, "laid out");
    assert_ne!(doc.type_measured.get(), 0, "it was laid out in the fonts before");
    assert_ne!(doc.type_measured.get(), generation());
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
    if !crate::tests::in_own_process("tests::packs::a_story_in_linked_frames_flows_again_when_its_pack_changes") {
        return;
    }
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
    if !crate::tests::in_own_process("tests::packs::typing_goes_on_after_the_same_letter_when_a_pack_change_moves_it_to_another_frame") {
        return;
    }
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

/// Downloading is turned on in the shared store only by the app for the person's click
/// (`packs::enable_downloads`); a backend that can't (a stand-in) refuses.
#[test]
fn the_persons_click_turns_downloading_on_in_the_shared_store() {
    if !crate::tests::in_own_process("tests::packs::the_persons_click_turns_downloading_on_in_the_shared_store") {
        return;
    }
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
